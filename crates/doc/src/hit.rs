//! Hit testing over the document tree.

use std::borrow::Cow;
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::ControlFlow;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use craft_geom::hit::{fill_contains, stroke_contains};
use craft_geom::kurbo::{CubicBez, Line, ParamCurve, ParamCurveNearest, PathEl, Shape};
use craft_geom::{Affine, BezPath, FillRule, PathData, PathSeg, Point, Rect};
use vectorcraft_color::BlendMode;

use crate::coverage::{mesh_shows_below, paint_shows_below};
use crate::node::ClipArea;
use crate::{
    Appearance, AppearanceItem, Document, FillLayer, ImageBlob, ImageObject, InlinePlacement, Node, NodeId, NodeKind, StrokeAlign, StrokeLayer,
    SymbolBoxes,
};

mod corner_axes;
mod drawn;
pub use drawn::{
    HeldKeys, drawn_as_stored, drawn_document, drawn_object, drawn_transforms, held_by_placing_blends, outermost, placed_within, transform_each_key,
};
use drawn::{lineage, places_keys};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitKind {
    Fill,
    Stroke,
    /// Hit a path outline in outline mode, or an unfilled path's edge.
    Outline,
    Bounds,
}

/// The result of a hit test: the leaf that was hit and its ancestry (layer first).
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub leaf: NodeId,
    pub ancestry: Vec<NodeId>,
    pub kind: HitKind,
    /// The innermost envelope in the ancestry whose contents are being edited (Edit Contents):
    /// its content, not the envelope, is the object clicked.
    pub contents_of: Option<NodeId>,
    /// How many entries at the start of `ancestry` are layers (the layer and its sublayers).
    pub layers: usize,
}

impl Hit {
    /// The object the Selection tool selects: the child of the layer (the outermost group).
    /// Inside isolation mode (`scope`), the child of the isolated container instead.
    pub fn top_object(&self, scope: Option<NodeId>) -> NodeId {
        // A single object isolated: it is the only object.
        if scope == Some(self.leaf) {
            return self.leaf;
        }
        // The innermost of the isolated container and an envelope whose contents are edited.
        let at = |s: Option<NodeId>| s.and_then(|s| self.ancestry.iter().position(|x| *x == s));
        if let Some(i) = at(scope).max(at(self.contents_of)) {
            return self.ancestry.get(i + 1).copied().unwrap_or(self.leaf);
        }
        // Skip layers and sublayers: they are not objects.
        self.ancestry.get(self.layers.max(1)).copied().unwrap_or(self.leaf)
    }
}

/// Options for hit testing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HitOptions {
    /// The isolated construction container, whose retained Shaper sources are hittable.
    pub scope: Option<NodeId>,
    /// Tolerance in document units (screen tolerance / zoom).
    pub tol: f64,
    /// Outline mode: only outlines are hittable.
    pub outline: bool,
    /// "Object Selection by Path Only" preference.
    pub path_only: bool,
    /// Select blends and envelopes on their evaluated artwork.
    pub painted_live_art_only: bool,
    /// Find painted fills, passing over strokes, outlines and object bounds.
    pub fill_only: bool,
    /// For [`hit_test_covering_art`], skip zero-opacity objects and fill rows. Include the frames
    /// of images whose pixels can be shown ([`set_image_decodes`]), by their geometry. The art of
    /// a template layer counts as painted, as the canvas draws it, whatever the Preview option of
    /// that layer or of a layer around it.
    pub painted_coverage: bool,
    /// For [`hit_test_hiding_art`], with [`Self::fill_only`]: also find type and placed documents by
    /// their boxes, and pass over objects and fill rows that show what lies below them: an opacity
    /// below 100%, a blend mode other than Normal, or an opacity mask. Fills with a gradient and
    /// gradient meshes that have a stop or a point below 100% opacity are passed over too.
    pub hides_below: bool,
    /// With [`Self::hides_below`], the hit tests set this inside an element that erases what lies
    /// below it in a knockout group: a blend mode there does not show what lies below. Callers leave
    /// it off.
    pub erases_below: bool,
    /// Omit template layers from the point hit walk when the view hides them.
    pub hide_templates: bool,
    /// "Type Object Selection by Path Only" preference: type is picked on its type path only
    /// (point type's baseline, area type's frame, type on a path's path), not anywhere in its
    /// bounds.
    pub type_path_only: bool,
    /// Guide objects (paths made into guides) are not hittable: View › Guides › Lock Guides is
    /// on or the guides are hidden.
    pub skip_guides: bool,
    /// The selection tools: a clip group's clipping path is hit on its outline, within the
    /// tolerance, before the art it clips, so that the mask can be reached where the art covers
    /// its edge. Off for the tools that act on what is drawn (sampling, type, gradients…);
    /// [`hit_test_visible`] never does it.
    pub clip_outlines: bool,
    /// The Type tool: area type is hit anywhere inside its frame, where a click places the caret.
    /// Off, the empty part of the frame (away from its edge and its lines of type) takes no
    /// clicks, so they reach the art behind (#7274).
    pub area_type_interior: bool,
    /// The point hit tests ([`hit_test`], [`hit_test_visible`] and [`hit_test_visible_skipping`])
    /// hit the art on a layer whose Preview is off as painted, not in outline.
    pub ignore_layer_preview: bool,
    /// The selection tools: where a click hits nothing else, a closed path or compound path with
    /// no fill is hit inside its closed subpaths, the topmost first, as a filled one is. Off with
    /// [`Self::path_only`] and in outline. Clipping paths and guides are still hit on their
    /// outline only. [`hit_test`] and [`objects_at`] try every other object first.
    pub unfilled_interiors: bool,
}

impl Default for HitOptions {
    fn default() -> Self {
        Self {
            tol: 3.0,
            outline: false,
            path_only: false,
            painted_live_art_only: false,
            fill_only: false,
            painted_coverage: false,
            hides_below: false,
            erases_below: false,
            hide_templates: false,
            type_path_only: false,
            skip_guides: false,
            clip_outlines: false,
            area_type_interior: false,
            ignore_layer_preview: false,
            unfilled_interiors: false,
            scope: None,
        }
    }
}

impl HitOptions {
    fn reaches_visible(self, n: &Node, editable_only: bool) -> bool {
        let paints = if self.hides_below {
            AroundHidden::counts(n.id) || self.paints_over(n.opacity, n.blend) && !has_active_mask(n)
        } else {
            !self.painted_coverage || n.opacity > 0.0
        };
        n.visible && paints && !(editable_only && n.locked) && !((editable_only || self.hide_templates) && n.is_template())
    }

    fn hits_fill(self, appearance: &crate::Appearance) -> bool {
        if self.hides_below {
            return appearance.items.iter().any(|i| self.hides_with(i));
        }
        if self.painted_coverage { appearance.has_drawn_fill() } else { appearance.has_visible_fill() }
    }

    /// Is `item` a fill that hides what lies below it, as [`Self::hides_below`] says?
    fn hides_with(self, item: &AppearanceItem) -> bool {
        let solid = |f: &FillLayer| f.visible && !f.paint.is_none() && self.paints_over(f.opacity, f.blend);
        matches!(item, AppearanceItem::Fill(f) if solid(f) && !paint_shows_below(&f.paint))
    }

    /// Can an own fill of a group or layer with this appearance hide what lies below it, as
    /// [`Self::hides_below`] says? A fill that paints and has a visible effect can also where its own
    /// look shows what lies below: a live-effect plug-in can give the pieces it returns a paint, an
    /// opacity and a blend mode of their own, so only its drawn shapes ([`image_paint`]) tell.
    fn own_fill_may_hide(self, appearance: &crate::Appearance) -> bool {
        let repaints = |f: &FillLayer| f.visible && !f.paint.is_none() && f.effects.iter().any(|e| e.visible);
        appearance.items.iter().any(|i| self.hides_with(i) || matches!(i, AppearanceItem::Fill(f) if repaints(f)))
    }

    /// Does an object or a fill with this opacity and blend mode hide what lies below it? In an
    /// element that erases by its coverage ([`Self::erases_below`]) the blend mode does not count.
    fn paints_over(self, opacity: f32, blend: BlendMode) -> bool {
        opacity >= 1.0 && (self.erases_below || blend == BlendMode::Normal)
    }

    /// These options for `n` and what it holds: in outline below a layer whose Preview is off, unless
    /// [`Self::ignore_layer_preview`] is set. With [`Self::painted_coverage`] a template layer is
    /// painted, as the canvas draws it, also in a layer drawn in outline. In an element that erases
    /// what lies below it, with [`Self::erases_below`].
    fn inside(self, n: &Node) -> Self {
        let painted = self.painted_coverage && n.is_template();
        let outline = !painted && (self.outline || !self.ignore_layer_preview && previews_off(n));
        Self { outline, erases_below: self.erases_below || self.hides_below && AroundHidden::erases(n.id), ..self }
    }
}

/// Does `n` have an opacity mask that is not disabled? Not the one that cuts a piece of a mesh-warped
/// image, which only gives the piece its outline ([`Node::knockout_outline`]). A piece that a clipping
/// path cuts, a group, has only a mask that was added to it.
fn has_active_mask(n: &Node) -> bool {
    let cuts_piece = || matches!(n.kind, NodeKind::Image(_)) && n.knockout_outline().is_some();
    n.extras().mask.as_deref().is_some_and(|m| !m.disabled) && !cuts_piece()
}

/// Whether the pixels of an image can be decoded, as far as is known: true until a decode has failed.
/// The hit tests run while the pointer moves, so it decodes nothing itself. Images are decoded above
/// this crate, so the engine registers one with [`set_image_decodes`].
pub type ImageDecodes = fn(&ImageBlob) -> bool;

/// A number that changes whenever an [`ImageDecodes`] can answer differently.
pub type ImageDecodesRevision = fn() -> u64;

static IMAGE_DECODES: OnceLock<(ImageDecodes, ImageDecodesRevision)> = OnceLock::new();

/// Register how the hit tests tell that an image's pixels can be decoded, and the number that changes
/// with its answers (the first registration stays).
pub fn set_image_decodes(f: ImageDecodes, revision: ImageDecodesRevision) {
    // Already set: the same engine, registered by another session.
    let _ = IMAGE_DECODES.set((f, revision));
}

/// The registered [`ImageDecodesRevision`] now, 0 while nothing is registered. What
/// [`hit_test_covering_art`] and [`hit_test_hiding_art`] find can change with it.
pub fn image_decodes_revision() -> u64 {
    IMAGE_DECODES.get().map_or(0, |(_, revision)| revision())
}

/// Does image `im` of node `n` in `doc` cover `p` with its pixels? By its frame, for a piece of a
/// mesh-warped image that a mask cuts also by its outline ([`Node::knockout_outline`]). Not when the
/// pixels are missing or were found not to decode: the canvas then draws a translucent box that shows
/// what lies below.
fn image_covers(doc: &Document, n: &Node, im: &ImageObject, p: Point) -> bool {
    n.image_frame().is_some_and(|frame| fill_contains(&frame, FillRule::NonZero, p))
        && n.knockout_outline().and_then(|o| o.path_data()).is_none_or(|o| fill_contains(&o.to_bezpath(), FillRule::NonZero, p))
        && shows_pixels(doc, n, im)
}

/// Are the pixels that image `im` of node `n` shows in `doc` there, and can they be decoded as far as
/// is known ([`ImageDecodes`])?
fn shows_pixels(doc: &Document, n: &Node, im: &ImageObject) -> bool {
    let shown = doc.shown_image(n, im);
    doc.image_blob(&shown).is_some_and(|blob| IMAGE_DECODES.get().is_none_or(|(decodes, _)| decodes(blob)))
}

/// The shapes that an image's own fills and strokes paint, or the fills and strokes of the art of a
/// symbol instance whose own fill or stroke has a geometry effect, or the shapes of its members that
/// the own fills of a group or layer paint: each once with the topmost of the fills without effects,
/// and once with each fill that has effects, as these draw it. Each shape has its fill rule and the
/// fill or stroke that paints it (none for fills and strokes that paint nothing). Effects are evaluated
/// above this crate, so the engine registers one with [`set_image_paint`]. It looks up swatches and
/// patterns in the document it is given.
pub type ImagePaint = fn(Option<&Document>, &Node) -> Vec<(BezPath, FillRule, AppearanceItem)>;

static IMAGE_PAINT: OnceLock<ImagePaint> = OnceLock::new();

/// Register how the shapes of an image's own fills and strokes are found (the first registration
/// stays).
pub fn set_image_paint(f: ImagePaint) {
    // Already set: the same engine, registered by another session.
    let _ = IMAGE_PAINT.set(f);
}

/// Places the art of an inline graphic's symbol. `None` leaves the graphic out.
pub type PlaceInline<'a> = &'a dyn Fn(&Node, InlinePlacement) -> Option<Arc<Node>>;

/// Converts text into its painted glyph paths, with the inline graphics that [`PlaceInline`] places.
/// Text shaping and outlining are supplied by the effects crate.
pub type TextOutline = fn(&SymbolBoxes<'_>, &Node, &dyn Fn(usize) -> bool, PlaceInline<'_>) -> Option<Node>;

static TEXT_OUTLINE: OnceLock<TextOutline> = OnceLock::new();

/// Register the text outliner used to test type where it paints.
pub fn set_text_outline(f: TextOutline) {
    let _ = TEXT_OUTLINE.set(f);
}

/// The boxes of the letters of area type or type on a path with their strokes and outward contour
/// fills, in its text space, between which the canvas is blank. Type is laid out above this crate, so
/// the engine registers one with [`set_letter_boxes`].
pub type LetterBoxes = fn(&crate::TextObject) -> Vec<Rect>;

static LETTER_BOXES: OnceLock<LetterBoxes> = OnceLock::new();

/// Register how the letters of type are boxed, for clicks and marquees on those that stand out of
/// the frame of area type or away from the path of type on a path (the first registration stays).
pub fn set_letter_boxes(f: LetterBoxes) {
    // Already set: the same engine, registered by another session.
    let _ = LETTER_BOXES.set(f);
}

/// Adds the geometry and raster effects of a symbol instance's active fill and stroke to the fills
/// and strokes that paint in the art it is given, the instance's art in the symbol's coordinates,
/// as the canvas adds them to the art it draws. Every object keeps its place in the art, so the
/// child indices of [`symbol_part_at`] still lead to it. Effects are evaluated above this crate, so
/// the engine registers one with [`set_instance_row_art`].
pub type InstanceRowArt = fn(Option<&Document>, &Node, &mut Node);

static INSTANCE_ROW_ART: OnceLock<InstanceRowArt> = OnceLock::new();

/// Register how a symbol instance's art takes the effects of the instance's fill and stroke, for
/// Direct Selection's parts (the first registration stays).
pub fn set_instance_row_art(f: InstanceRowArt) {
    // Already set: the same engine, registered by another session.
    let _ = INSTANCE_ROW_ART.set(f);
}

/// Does a symbol instance's active fill or stroke carry a visible geometry effect, which the art it
/// places takes on each of its fills and strokes ([`set_instance_row_art`])? Effects are classified
/// above this crate, so the engine registers one with [`set_instance_reshapes`].
pub type InstanceReshapes = fn(&Node) -> bool;

static INSTANCE_RESHAPES: OnceLock<InstanceReshapes> = OnceLock::new();

/// Register how Direct Selection tells whether a symbol instance's fill or stroke effects reshape
/// its art (the first registration stays).
pub fn set_instance_reshapes(f: InstanceReshapes) {
    // Already set: the same engine, registered by another session.
    let _ = INSTANCE_RESHAPES.set(f);
}

/// Does a live object have a visible geometry effect of its own, which reshapes the art it makes from
/// its sources? Effects are classified above this crate, so the engine registers one with
/// [`set_live_reshapes`].
pub type LiveReshapes = fn(&Node) -> bool;

static LIVE_RESHAPES: OnceLock<LiveReshapes> = OnceLock::new();

/// Register how clicks and marquees tell whether a live object's own effects reshape its art (the
/// first registration stays).
pub fn set_live_reshapes(f: LiveReshapes) {
    // Already set: the same engine, registered by another session.
    let _ = LIVE_RESHAPES.set(f);
}

/// Is an effect id that of an installed plug-in effect, or of one that is missing, that changes shapes
/// and returns no paint of its own? Plug-ins are registered above this crate, so the engine registers
/// one with [`set_plugin_reshapes`].
pub type PluginReshapes = fn(&str) -> bool;

static PLUGIN_RESHAPES: OnceLock<PluginReshapes> = OnceLock::new();

/// Register how plug-in effects that only change shapes are told from those that paint (the first
/// registration stays).
pub fn set_plugin_reshapes(f: PluginReshapes) {
    // Already set: the same engine, registered by another session.
    let _ = PLUGIN_RESHAPES.set(f);
}

/// Is `id` that of a plug-in effect that only changes shapes ([`PluginReshapes`])? `false` for a built-in
/// effect and while nothing is registered.
pub(crate) fn plugin_reshapes(id: &str) -> bool {
    id.starts_with("plugin.") && PLUGIN_RESHAPES.get().is_some_and(|reshapes| reshapes(id))
}

/// The shapes that [`ImagePaint`] gives for one object.
type Painted = Vec<(BezPath, FillRule, AppearanceItem)>;

/// The shapes that the image or symbol instance `n` paints with its geometry effects, or that the own
/// fills of group or layer `n` paint ([`set_image_paint`]), none while nothing is
/// registered. The shapes of a group or layer of `doc`, or of a symbol instance of
/// `doc` with an effect on a fill or stroke, are kept on this thread ([`PAINT_KEPT`]) and measured
/// again when `n`, a symbol of `doc` or its 9-slice guides or natural size, a pattern of `doc`,
/// its swatches or color groups, or the
/// [`LiveInputs`] have changed since, and on every call while `n` or the document's symbols or
/// patterns hold a placed document, or the symbols ([`symbols_hold_images`]) or a live object in `n`
/// ([`live_objects_hold_images`]) hold an image.
pub(crate) fn image_paint(doc: Option<&Document>, n: &Node) -> Rc<Painted> {
    let Some(f) = IMAGE_PAINT.get() else { return Rc::default() };
    let keeps = match n.kind {
        NodeKind::SymbolInstance { .. } => n.appearance.items.iter().any(|i| !i.effects().is_empty()),
        NodeKind::Group { .. } | NodeKind::Layer { .. } => true,
        _ => false,
    };
    let Some(d) = doc.filter(|_| keeps) else {
        return Rc::new(f(doc, n));
    };
    let inputs = live_inputs();
    if let Some(painted) = kept(&PAINTED, d, n, inputs) {
        return painted;
    }
    #[cfg(test)]
    PAINT_EVALUATED.with(|c| c.set(c.get() + 1));
    let painted = Rc::new(f(doc, n));
    if !symbols_hold_images(d) && !live_objects_hold_images(n) {
        let size = painted.iter().fold(0usize, |s, (bp, _, _)| s.saturating_add(1 + bp.elements().len()));
        keep(&PAINTED, d, n, inputs, &painted, size, PAINT_KEPT);
    }
    painted
}

/// Does the art of a symbol of `doc` hold an image? The shapes its fills and strokes paint can
/// follow its pixels, which change when its file is read again, so [`image_paint`] does not keep
/// the shapes of an instance then.
fn symbols_hold_images(doc: &Document) -> bool {
    let mut image = false;
    doc.symbols.iter().for_each(|s| s.art.walk(&mut |c| image |= matches!(c.kind, NodeKind::Image(_))));
    image
}

/// Does `n` hold a live object, such as a blend, an envelope or a repeat, with an image in it? The
/// outline of an image in its art can follow the image's pixels, as [`symbols_hold_images`] says.
/// An image outside a live object adds no shape to a group or layer.
fn live_objects_hold_images(n: &Node) -> bool {
    let mut image = false;
    n.walk(&mut |live| {
        if !image && crate::live::is_live(live) {
            live.walk(&mut |c| image |= matches!(c.kind, NodeKind::Image(_)));
        }
    });
    image
}

/// How many objects' shapes [`image_paint`] keeps on each thread: every click and every
/// hover measures each instance whose fill or stroke has a geometry effect, and the pens measure
/// each group and layer with a fill of its own at the end of a path.
const PAINT_KEPT: usize = 64;

// Not carried: a cache, which costs only time where it is empty.
thread_local! {
    /// The shapes [`image_paint`] keeps, the latest first.
    static PAINTED: RefCell<Vec<Evaluated<Painted>>> = const { RefCell::new(Vec::new()) };
}

#[cfg(test)]
thread_local! {
    /// How many symbol instances [`image_paint`] measured on this thread.
    static PAINT_EVALUATED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// One level of evaluation of a live object in a document, as the canvas draws it: type in an
/// envelope as its distorted glyph outlines, symbol instances as their art. Effects are evaluated
/// above this crate, so the engine registers one with [`set_live_art`]. It reads the object, the
/// document's symbols and patterns, and what [`LiveInputs`] stands for, and nothing else.
pub type LiveArt = fn(Option<&Document>, &Node) -> Vec<Node>;

/// A number that changes whenever something outside the document that [`LiveArt`] reads changes,
/// such as the installed fonts or the plug-ins.
pub type LiveInputs = fn() -> u64;

static LIVE_ART: OnceLock<(LiveArt, LiveInputs)> = OnceLock::new();

/// Register how a live object's art is evaluated for clicks, and the number that changes with what
/// else it reads (the first registration stays).
pub fn set_live_art(f: LiveArt, inputs: LiveInputs) {
    // Already set: the same engine, registered by another session.
    let _ = LIVE_ART.set((f, inputs));
}

/// The registered [`LiveInputs`] now, 0 while nothing is registered.
pub fn live_inputs() -> u64 {
    LIVE_ART.get().map_or(0, |(_, inputs)| inputs())
}

/// Hit a stroke's trimmed outline. Returns `None` when trimming is off or leaves out no lobe.
pub type TrimmedStrokeHit = fn(&StrokeLayer, &BezPath, FillRule, Point, f64) -> Option<bool>;

/// Probe a trimmed outline along a segment. Returns `None` when the untrimmed tester should decide.
pub type TrimmedStrokeHitSegment = fn(&StrokeLayer, &BezPath, FillRule, Line) -> Option<bool>;

/// The registered trimmed stroke hit testers and the check whether trimming is active on the calling
/// thread.
type TrimmedStrokeHitters = (TrimmedStrokeHit, TrimmedStrokeHitSegment, fn() -> bool, CurveMayHaveInnerLobe);

/// Whether a cubic could have an inner lobe at the given half width.
pub type CurveMayHaveInnerLobe = fn(craft_geom::kurbo::CubicBez, f64) -> bool;

/// The trimmed stroke hit testers and whether trimming is active on the calling thread.
static TRIMMED_STROKE_HIT: OnceLock<TrimmedStrokeHitters> = OnceLock::new();

/// Register the trimmed stroke hit testers and their quick checks (the first registration stays).
pub fn set_trimmed_stroke_hit(hit: TrimmedStrokeHit, segment: TrimmedStrokeHitSegment, active: fn() -> bool, may_trim: CurveMayHaveInnerLobe) {
    let _ = TRIMMED_STROKE_HIT.set((hit, segment, active, may_trim));
}

/// Hit the painted stroke, using the trimmed outline when it leaves out a lobe.
/// A stroke naming a brush, found or not, keeps its whole hit area.
pub fn painted_stroke_hit(st: &StrokeLayer, bp: &BezPath, rule: FillRule, p: Point, tol: f64) -> bool {
    // Trimming only takes paint away, so the trimmed outline is measured only where the whole
    // stroke paints.
    st.hits(bp, rule, p, tol)
        && TRIMMED_STROKE_HIT
            .get()
            .filter(|(_, _, active, _)| active() && st.brush.is_none())
            .and_then(|(hit, _, _, _)| hit(st, bp, rule, p, tol))
            .unwrap_or(true)
}

/// Probe the painted stroke along a segment, using the trimmed outline when it leaves out a lobe.
pub(crate) fn painted_stroke_hit_segment(st: &StrokeLayer, bp: &BezPath, rule: FillRule, a: Point, b: Point) -> bool {
    st.hits_segment(bp, rule, a, b)
        && TRIMMED_STROKE_HIT
            .get()
            .filter(|(_, _, active, _)| active() && st.brush.is_none())
            .and_then(|(_, hit, _, _)| hit(st, bp, rule, Line::new(a, b)))
            .unwrap_or(true)
}

/// An object evaluated by [`live_art`] or [`image_paint`] on this thread: the object, its
/// document's symbols (by name and art), patterns, swatches and color groups, the document data
/// that symbols' 9-slice guides and natural sizes are kept in, the image files the evaluation can
/// read ([`images_read`]), and the [`LiveInputs`] as they were, the result and its size.
struct Evaluated<T> {
    node: Node,
    symbols: Vec<(String, Arc<Node>)>,
    patterns: Vec<crate::PatternDef>,
    swatches: crate::Shared<Vec<vectorcraft_color::Swatch>>,
    swatch_groups: crate::Shared<Vec<vectorcraft_color::SwatchGroup>>,
    unknown: crate::Shared<serde_json::Map<String, serde_json::Value>>,
    images: Vec<ImageRead>,
    inputs: u64,
    art: Rc<T>,
    size: usize,
}

/// An image file in [`Document::images`] that an evaluation can read, as it was then: its key, its
/// bytes and its preview (`None` for one the document does not hold). They are held weakly, so that
/// a kept evaluation keeps no pixels, and while it is kept no other file can take their addresses.
struct ImageRead {
    key: String,
    bytes: Option<std::sync::Weak<Vec<u8>>>,
    preview: Option<std::sync::Weak<Vec<u8>>>,
}

impl ImageRead {
    fn of(doc: &Document, key: &str) -> Self {
        let blob = doc.images.get(key);
        let preview = blob.and_then(|b| b.proxy.as_ref());
        Self { key: key.to_owned(), bytes: blob.map(|b| Arc::downgrade(&b.bytes)), preview: preview.map(Arc::downgrade) }
    }

    /// Does `doc` hold the same file under the key?
    fn is_in(&self, doc: &Document) -> bool {
        let blob = doc.images.get(&self.key);
        let same = |was: &Option<std::sync::Weak<Vec<u8>>>, now: Option<&Arc<Vec<u8>>>| was.as_ref().map(|w| w.as_ptr()) == now.map(Arc::as_ptr);
        same(&self.bytes, blob.map(|b| &b.bytes)) && same(&self.preview, blob.and_then(|b| b.proxy.as_ref()))
    }
}

/// The image files that evaluating `n` in `doc` can read, each once: those of the images and placed
/// documents in `n`, in the art of the symbols it shows at any depth, and, when a live object can
/// bend the tiles of its patterns, in the patterns of `doc`. The outline of an image follows its
/// pixels, so the evaluation changes with the file.
fn images_read(doc: &Document, n: &Node) -> Vec<ImageRead> {
    let symbols = doc.symbol_boxes();
    let (mut keys, mut shown) = (BTreeSet::new(), HashSet::new());
    let mut patterns_read = false;
    let mut pending = vec![n];
    while let Some(art) = pending.pop() {
        let mut live = false;
        let mut names = Vec::new();
        art.walk(&mut |c| {
            live |= crate::live::is_live(c);
            match &c.kind {
                NodeKind::Image(im) => {
                    keys.insert(im.key.as_str());
                }
                NodeKind::PlacedDocument(p) => {
                    keys.insert(p.key.as_str());
                }
                NodeKind::SymbolInstance { symbol, .. } => names.push(symbol.as_str()),
                NodeKind::Text(t) => names.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|i| i.symbol.as_str())),
                _ => {}
            }
        });
        for name in names {
            if shown.insert(name)
                && let Some(s) = symbols.symbol(name)
            {
                pending.push(&s.art);
            }
        }
        if live && !patterns_read {
            patterns_read = true;
            pending.extend(doc.patterns.iter().flat_map(|p| p.art.iter().map(|a| &**a)));
        }
    }
    keys.into_iter().map(|key| ImageRead::of(doc, key)).collect()
}

/// The evaluations kept on this thread in one store, the latest first.
type Store<T> = std::thread::LocalKey<RefCell<Vec<Evaluated<T>>>>;

/// The evaluation of `n` in `doc` with inputs `inputs` that `store` keeps, moved to the front.
fn kept<T>(store: &'static Store<T>, doc: &Document, n: &Node, inputs: u64) -> Option<Rc<T>> {
    store.with_borrow_mut(|kept| {
        let i = kept.iter().position(|e| e.is_of(doc, n, inputs))?;
        let e = kept.remove(i);
        let art = e.art.clone();
        kept.insert(0, e);
        Some(art)
    })
}

/// Keep `art`, of size `size`, the evaluation of `n` in `doc` with inputs `inputs`, at the front
/// of `store`, which keeps `most` evaluations whose sizes add up to [`LIVE_KEPT_SIZE`] at most.
/// Nothing is kept when `art` alone is larger, or when `n` or the document's symbols or patterns
/// hold a placed document ([`holds_placed`]).
fn keep<T>(store: &'static Store<T>, doc: &Document, n: &Node, inputs: u64, art: &Rc<T>, size: usize, most: usize) {
    if size > LIVE_KEPT_SIZE || holds_placed(doc, n) {
        return;
    }
    let e = Evaluated::new(doc, n, inputs, art, size);
    store.with_borrow_mut(|kept| {
        kept.insert(0, e);
        kept.truncate(most);
        let mut total = 0usize;
        kept.retain(|e| {
            total = total.saturating_add(e.size);
            total <= LIVE_KEPT_SIZE
        });
    });
}

impl<T> Evaluated<T> {
    /// `art`, of size `size`, the evaluation of `n` in `doc` with inputs `inputs`, as they are now.
    fn new(doc: &Document, n: &Node, inputs: u64, art: &Rc<T>, size: usize) -> Self {
        Self {
            node: n.clone(),
            symbols: doc.symbols.iter().map(|s| (s.name.clone(), s.art.clone())).collect(),
            patterns: doc.patterns.clone(),
            swatches: doc.swatches.clone(),
            swatch_groups: doc.swatch_groups.clone(),
            unknown: doc.unknown.clone(),
            images: images_read(doc, n),
            inputs,
            art: art.clone(),
            size,
        }
    }

    /// Is this the evaluation of `n` in `doc`, with inputs `inputs`, as they are now?
    fn is_of(&self, doc: &Document, n: &Node, inputs: u64) -> bool {
        self.inputs == inputs
            && self.symbols.len() == doc.symbols.len()
            && self.symbols.iter().zip(&doc.symbols).all(|((name, art), s)| *name == s.name && Arc::ptr_eq(art, &s.art))
            && self.node == *n
            && self.patterns == doc.patterns
            && self.swatches == doc.swatches
            && self.swatch_groups == doc.swatch_groups
            && self.unknown == doc.unknown
            && self.images.iter().all(|i| i.is_in(doc))
    }
}

/// How many evaluations [`live_art`] keeps on each thread: the pointer moving in a blend's or an
/// envelope's stroke band hits it again and again, and an envelope can hold a blend.
const LIVE_KEPT: usize = 4;

/// Most size the evaluations [`live_art`] keeps on one thread add up to ([`art_size`]), and the
/// shapes [`image_paint`] keeps (each shape and its path elements). Art larger than this is not
/// kept. [`Node::evaluated_clip`] keeps as much of its own.
pub(crate) const LIVE_KEPT_SIZE: usize = 250_000;

/// The size of `art` for [`LIVE_KEPT_SIZE`]: its objects and the anchors they store
/// ([`Node::own_anchors`]).
pub(crate) fn art_size(art: &[Node]) -> usize {
    let mut size = 0usize;
    for n in art {
        n.walk(&mut |c| size = size.saturating_add(1 + c.own_anchors()));
    }
    size
}

/// Does `n`, or the art of a symbol or a pattern of `doc`, hold a placed document? Its art changes
/// when the file is read, so [`live_art`] does not keep an evaluation of `n`.
fn holds_placed(doc: &Document, n: &Node) -> bool {
    let mut placed = false;
    let mut find = |c: &Node| placed |= matches!(c.kind, NodeKind::PlacedDocument(_));
    n.walk(&mut find);
    doc.symbols.iter().for_each(|s| s.art.walk(&mut find));
    doc.patterns.iter().flat_map(|p| &p.art).for_each(|a| a.walk(&mut find));
    placed
}

// Not carried: a cache, which costs only time where it is empty.
thread_local! {
    /// The evaluations [`live_art`] keeps, the latest first.
    static EVALUATED: RefCell<Vec<Evaluated<Vec<Node>>>> = const { RefCell::new(Vec::new()) };
    /// The evaluations from sources without the effects that Outline view leaves out.
    static EVALUATED_OUTLINE: RefCell<Vec<Evaluated<Vec<Node>>>> = const { RefCell::new(Vec::new()) };
}

/// A copy of live object `n` whose members, at every depth, are without their own effects (on the
/// object, its fills and strokes and its type path's paint), as Outline view evaluates the sources
/// of a live object. `n` keeps its own, and a template layer, which draws in Preview, keeps its
/// members'. `None` when no member has any.
fn outline_live_source(n: &Node) -> Option<Node> {
    fn has(ap: &crate::Appearance) -> bool {
        !ap.effects.is_empty() || ap.items.iter().any(|i| !i.effects().is_empty())
    }
    fn clear(ap: &mut crate::Appearance) {
        ap.effects.clear();
        for item in &mut ap.items {
            item.effects_mut().clear();
        }
    }
    fn without_own(n: &Node) -> Option<Node> {
        let on_type = matches!(&n.kind, NodeKind::Text(t) if t.type_path_paint.as_deref().is_some_and(has));
        if !has(&n.appearance) && !on_type {
            return None;
        }
        let mut plain = n.clone();
        clear(&mut plain.appearance);
        if let NodeKind::Text(t) = &mut plain.kind
            && let Some(ap) = t.type_path_paint.as_deref_mut()
        {
            clear(ap);
        }
        Some(plain)
    }
    let children = n.children()?;
    let mut changed = false;
    let plain: Vec<_> = children
        .iter()
        .map(|c| {
            if c.is_template() {
                return c.clone();
            }
            let inner = outline_live_source(c);
            match without_own(inner.as_ref().unwrap_or(c)).or(inner) {
                Some(p) => {
                    changed = true;
                    Arc::new(p)
                }
                None => c.clone(),
            }
        })
        .collect();
    if !changed {
        return None;
    }
    let mut copy = n.clone();
    if let Some(members) = copy.children_mut() {
        *members = plain;
    }
    Some(copy)
}

/// Mark pre-existing converted outlines before evaluation. The evaluator copies
/// the node extras with the art, so even identical generated glyph groups keep
/// their distinct provenance. In a generated source, already classified live
/// glyphs inherit their retention from the enclosing evaluation.
fn mark_source_outlines(n: &Node, inherited: bool) -> Option<Node> {
    if matches!(n.kind, NodeKind::Text(_) | NodeKind::SymbolInstance { .. }) {
        return None;
    }
    let mut copy = None;
    if n.extras().type_outlines && !n.extras().converted_type && !(inherited && keeps_masks(n)) {
        let mut marked = n.clone();
        marked.extras_mut().converted_type = true;
        copy = Some(marked);
    }
    for (i, child) in n.children().into_iter().flatten().enumerate() {
        if let Some(marked) = mark_source_outlines(child, inherited)
            && let Some(children) = copy.get_or_insert_with(|| n.clone()).children_mut()
        {
            children[i] = Arc::new(marked);
        }
    }
    copy
}

/// Mark converted groups in the definitions a live evaluation can read. A copy of
/// the document preserves the original symbol definitions and their cache keys.
fn outline_live_document(doc: &Document, source: &Node) -> Option<Document> {
    let symbols = doc.symbol_boxes();
    let mut pending = vec![source];
    let mut seen = HashSet::new();
    let mut marked = HashMap::new();
    let mut left = crate::MAX_SYMBOL_NODES;
    while let Some(n) = pending.pop() {
        if left == 0 {
            break;
        }
        left -= 1;
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            if seen.insert(symbol.as_str())
                && let Some(s) = symbols.symbol(symbol)
            {
                let size = walk_size(&s.art);
                if size > left {
                    break;
                }
                if let Some(art) = mark_source_outlines(&s.art, false) {
                    marked.insert(s.name.as_str(), Arc::new(art));
                }
                pending.push(&s.art);
            }
        } else if let Some(children) = n.children() {
            pending.extend(children.iter().map(Arc::as_ref));
        }
    }
    if marked.is_empty() {
        return None;
    }
    let mut copy = doc.clone();
    for s in &mut copy.symbols {
        if let Some(art) = marked.remove(s.name.as_str()) {
            // test-lint: allow lost-symbol-size the marks on the art do not change its box
            s.art = art;
        }
    }
    Some(copy)
}

/// The art live object `n` of `doc` draws ([`set_live_art`]); [`crate::live::expand_live`] while
/// nothing is registered. The art is evaluated again when `n`, a symbol of `doc` or its 9-slice
/// guides or natural size, a pattern of `doc`, its swatches or color groups, or the
/// [`LiveInputs`] have changed since, and on every
/// click while it or the document's symbols or patterns hold a placed document ([`holds_placed`]).
fn live_art(doc: &Document, n: &Node, outline: bool) -> Rc<Vec<Node>> {
    let inputs = live_inputs();
    let store = if outline { &EVALUATED_OUTLINE } else { &EVALUATED };
    let marked = outline.then(|| mark_source_outlines(n, true)).flatten();
    let n = marked.as_ref().unwrap_or(n);
    if let Some(art) = kept(store, doc, n, inputs) {
        return art;
    }
    #[cfg(test)]
    LIVE_EVALUATED.with(|c| c.set(c.get() + 1));
    let plain = outline.then(|| outline_live_source(n)).flatten();
    let source = plain.as_ref().unwrap_or(n);
    let marked_doc = outline.then(|| outline_live_document(doc, source)).flatten();
    let evaluation_doc = marked_doc.as_ref().unwrap_or(doc);
    let art = Rc::new(match &source.kind {
        NodeKind::Repeat(r) => r.expand(Some(evaluation_doc)),
        _ => LIVE_ART.get().map_or_else(|| crate::live::expand_live(source), |(f, _)| f(Some(evaluation_doc), source)),
    });
    keep(store, doc, n, inputs, &art, art_size(&art), LIVE_KEPT);
    art
}

#[cfg(test)]
thread_local! {
    /// How many live objects [`live_art`] evaluated on this thread.
    static LIVE_EVALUATED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The art an object draws in Preview with the geometry effects in it applied, at every depth, as
/// plain art whose objects keep the ids of the objects they are drawn from: `None` when no geometry
/// effect in it changes what it draws. Effects are evaluated above this crate, so the engine
/// registers one with [`set_drawn_art`].
pub type DrawnArt = fn(&SymbolBoxes<'_>, &Node) -> Option<Node>;

static DRAWN_ART: OnceLock<DrawnArt> = OnceLock::new();

/// Register how the art an object draws with its geometry effects is found, for clicks and
/// marquees (the first registration stays).
pub fn set_drawn_art(f: DrawnArt) {
    // Already set: the same engine, registered by another session.
    let _ = DRAWN_ART.set(f);
}

/// What is known of the art an object draws ([`DrawnArt`]) without that art, so that clicks and
/// marquees away from it pass over the object.
#[derive(Clone, Copy)]
struct DrawnBox {
    /// The box round everything the art can paint, `None` when it paints nothing.
    reach: Option<Rect>,
    /// A box that holds every point where a click or a marquee can hit the art, also on outlines
    /// that nothing paints. `None` when none is known.
    within: Option<Rect>,
    /// Whether there is art, and for a clip group or layer, whether it holds the art it clips
    /// ([`holds_clipped_art`]) or is what a Pathfinder effect makes of it ([`combines_mask`]).
    shown: bool,
}

impl DrawnBox {
    /// The box of `art`, what `n` draws.
    fn of(symbols: &SymbolBoxes, n: &Node, art: &[Node]) -> Self {
        let reach = art.iter().fold(None, |acc, a| craft_geom::union_opt(acc, a.reach_bounds_with(symbols)));
        let within = reach.and_then(|reach| hit_box(symbols, art, reach));
        Self { reach, within, shown: !art.is_empty() && (!n.clips() || combines_mask(n) || holds_clipped_art(n, art)) }
    }

    /// Is `n` hit by its drawn art, and not by its own geometry ([`drawn_art`])?
    fn shows(&self, n: &Node) -> bool {
        self.shown && (self.reach.is_some() || !live_reshaped(n))
    }
}

/// `reach`, the box round what `art` can paint, grown to hold every object in it at its own place, which
/// is hit also where nothing paints it: guides, paths without a fill or stroke, and what clips, a path or
/// another object. `None` when the art can be hit past such a box: it holds a layer whose Preview is off
/// ([`draws_outlined`]), inline graphics that lie outside their type
/// ([`SymbolBoxes::shows_turned_repeats_inline`]) or an envelope in Edit Contents.
fn hit_box(symbols: &SymbolBoxes, art: &[Node], reach: Rect) -> Option<Rect> {
    let (mut all, mut edited) = (reach, false);
    for a in art {
        if draws_outlined(a, symbols) || symbols.shows_turned_repeats_inline(a, Affine::IDENTITY) {
            return None;
        }
        a.walk(&mut |c| {
            edited |= edits_contents(c);
            let own = match &c.kind {
                NodeKind::Path { path, .. } => path.control_bounds(),
                // Their members are walked one by one.
                NodeKind::Compound { .. } | NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Intertwine { .. } => None,
                _ => c.reach_bounds_with(symbols),
            };
            all = own.into_iter().chain(guide_clip_box(c, symbols)).fold(all, |all, b| all.union(b));
        });
    }
    (!edited).then_some(all)
}

/// The [`DrawnBox`] of an object, with what its art was found from. Its size is that of the object.
struct KeptBox {
    of: Evaluated<DrawnBox>,
    /// The state of the placed documents' art ([`crate::placed_document::art_state`]) when the object
    /// or the document's symbols or patterns hold one ([`holds_placed`]).
    placed: Option<(u64, bool, bool)>,
    /// With [`Self::placed`], what the caller it was evaluated for may read
    /// ([`crate::placed_document::caller_scope`]).
    scope: Option<Arc<dyn crate::placed_document::ReadScope>>,
}

/// How many objects' [`DrawnBox`]es are kept on each thread. Every pointer move measures every object
/// with effects that it passes, so the boxes of all of a document's objects with effects are kept,
/// not only the latest few as with live objects.
const DRAWN_KEPT: usize = 4096;

/// Most size the objects whose [`DrawnBox`]es are kept add up to ([`art_size`]), leaving out the last
/// one kept. A kept box holds its object as it was measured, which shares its members and anchors
/// with the document until either changes.
const DRAWN_SOURCES_KEPT: usize = 8 * LIVE_KEPT_SIZE;

/// An object whose drawn art is kept ([`drawn_key`]): the placement it is tested in ([`Placement`]) and its
/// id. The art of a symbol has the same ids in every instance.
type DrawnKey = (u64, NodeId);

// Not carried: a hit test sets them and reads them, on one thread.
thread_local! {
    /// The placement of the art being tested: 0 in the document itself ([`Placement`]).
    static PLACEMENT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    /// The objects without an id of their own in the copy being tested ([`Placement::copy`]), by their
    /// address, with their position in it.
    static COPY_PARTS: RefCell<HashMap<*const Node, usize>> = RefCell::default();
}

/// The key that the drawn art of `n` is kept under. The objects that a live object draws all have the id 0,
/// so in a copy the key also holds the position of the object in it.
fn drawn_key(n: &Node) -> DrawnKey {
    let part = if n.id == NodeId(0) { COPY_PARTS.with_borrow(|parts| parts.get(&std::ptr::from_ref(n)).copied()) } else { None };
    (part.map_or_else(|| PLACEMENT.get(), Placement::key), n.id)
}

/// While a guard lives, the art tested is that of one instance of a symbol or one copy of a live object,
/// inside the placement around it, and the drawn art of its objects is kept apart from that of the same
/// objects placed elsewhere ([`DrawnKey`]). The key comes from the ids and the positions of what places the
/// art, so an instance keeps it while it moves.
struct Placement {
    was: u64,
    parts: HashMap<*const Node, usize>,
}

impl Placement {
    /// The key of the placement that `part` makes inside the one being tested.
    fn key(part: impl Hash) -> u64 {
        let mut hasher = DefaultHasher::new();
        (PLACEMENT.get(), part).hash(&mut hasher);
        hasher.finish()
    }

    fn enter(key: u64) -> Self {
        Self::enter_copy(key, HashMap::new())
    }

    fn enter_copy(key: u64, parts: HashMap<*const Node, usize>) -> Self {
        Self { was: PLACEMENT.replace(key), parts: COPY_PARTS.replace(parts) }
    }

    /// The guard for `copy`, the one at `index` of the copies that live object `source` draws.
    fn copy(source: &Node, index: usize, copy: &Node) -> Self {
        let mut parts = HashMap::new();
        if holds_keyed(copy) {
            copy.walk(&mut |c| {
                if c.id == NodeId(0) {
                    let position = parts.len();
                    parts.insert(std::ptr::from_ref(c), position);
                }
            });
        }
        Self::enter_copy(Self::key((drawn_key(source), index)), parts)
    }

    /// The guard for the painted path of type `n` ([`Node::type_path_shape`]), which has the id of `n`,
    /// when that does not tell it from the paths of other type.
    fn type_path(n: &Node) -> Option<Self> {
        (n.id == NodeId(0)).then(|| Self::enter(Self::key(drawn_key(n))))
    }
}

impl Drop for Placement {
    fn drop(&mut self) {
        PLACEMENT.set(self.was);
        COPY_PARTS.set(std::mem::take(&mut self.parts));
    }
}

/// The boxes of the drawn art of the objects measured on a thread, and the latest of that art. Art is
/// let go before its box is: an object away from the pointer needs only the box.
#[derive(Default)]
struct DrawnStore {
    boxes: HashMap<DrawnKey, KeptBox>,
    /// The sum of the sizes of the objects in `boxes`.
    sources: usize,
    /// The art of objects in `boxes` (none, or one object each) and its size ([`art_size`]).
    art: HashMap<DrawnKey, (Rc<Vec<Node>>, usize)>,
    /// The sum of the sizes in `art`. Without the last art kept, it is [`LIVE_KEPT_SIZE`] at most.
    size: usize,
}

impl DrawnStore {
    /// Keep `kept` as the box of object `id`, and `art` as its art. Other boxes and other art make
    /// room for them first. The art of an object that alone is larger than [`LIVE_KEPT_SIZE`] stays
    /// until the next art is kept. The art of instances and copies ([`Placement`]) goes before that of the
    /// document's own objects, which a repeat with many copies would push out otherwise.
    fn keep(&mut self, id: DrawnKey, kept: KeptBox, art: Rc<Vec<Node>>) {
        self.remove(id);
        while self.boxes.len() >= DRAWN_KEPT || self.sources > DRAWN_SOURCES_KEPT {
            let Some(other) = Self::to_drop(&self.boxes) else { break };
            self.remove(other);
        }
        while self.size > LIVE_KEPT_SIZE {
            let Some(other) = Self::to_drop(&self.art) else { break };
            self.let_art_go(other);
        }
        let size = art_size(&art);
        self.size = self.size.saturating_add(size);
        self.art.insert(id, (art, size));
        self.sources = self.sources.saturating_add(kept.of.size);
        self.boxes.insert(id, kept);
    }

    /// The entry of `kept` that makes room for another one: one of an instance or a copy if there is one.
    fn to_drop<T>(kept: &HashMap<DrawnKey, T>) -> Option<DrawnKey> {
        kept.keys().find(|(placement, _)| *placement != 0).or_else(|| kept.keys().next()).copied()
    }

    /// Let the box and the art of object `id` go.
    fn remove(&mut self, id: DrawnKey) {
        self.let_art_go(id);
        if let Some(old) = self.boxes.remove(&id) {
            self.sources = self.sources.saturating_sub(old.of.size);
        }
    }

    /// Let the art of object `id` go. Its box stays.
    fn let_art_go(&mut self, id: DrawnKey) {
        if let Some((_, size)) = self.art.remove(&id) {
            self.size = self.size.saturating_sub(size);
        }
    }
}

// Not carried: a cache, and the switch of the hit test that leaves it out.
thread_local! {
    /// The boxes and the art that [`drawn`] and [`drawn_art`] keep, by object.
    static DRAWN: RefCell<DrawnStore> = RefCell::default();
    /// Whether [`drawn`] gives nothing: set while drawn art is tested ([`DrawnOff`]).
    static DRAWN_OFF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
thread_local! {
    /// How many objects' drawn art [`evaluate_drawn`] evaluated on this thread.
    static DRAWN_EVALUATED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many times [`has_own_effects`] read an object's effects on this thread.
    static OWN_EFFECTS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// While a guard lives, [`drawn`] gives nothing: the art being tested already has every geometry
/// effect in it applied, and is tested as it is.
struct DrawnOff {
    was: bool,
}

impl DrawnOff {
    fn set() -> Self {
        Self { was: DRAWN_OFF.replace(true) }
    }
}

impl Drop for DrawnOff {
    fn drop(&mut self) {
        DRAWN_OFF.set(self.was);
    }
}

// Not carried: a hit test sets it and reads it, on one thread.
thread_local! {
    /// Whether a clipping path is being tested ([`InMask`]).
    static IN_MASK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// While a guard lives, a clipping path is tested: it is not hit inside by its interior alone
/// ([`takes_interior`]).
struct InMask {
    was: bool,
}

impl InMask {
    fn set() -> Self {
        Self { was: IN_MASK.replace(true) }
    }
}

impl Drop for InMask {
    fn drop(&mut self) {
        IN_MASK.set(self.was);
    }
}

// Not carried: a hit test sets it and reads it, on one thread.
thread_local! {
    /// While an [`InteriorProbe`] lives, whether a leaf tested without
    /// [`HitOptions::unfilled_interiors`] would have been hit inside an unfilled closed path with
    /// it; `None` outside a probe.
    static INTERIOR_SEEN: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// While a guard lives, the leaves tested without [`HitOptions::unfilled_interiors`] note whether
/// they would be hit inside an unfilled closed path with it ([`unfilled_inside`]). A walk that hits
/// nothing then looks inside the unfilled closed paths with a second walk only when one of them
/// holds the point.
struct InteriorProbe {
    was: Option<bool>,
}

impl InteriorProbe {
    /// A probe when `wanted`, the walk that follows a miss looking inside unfilled closed paths.
    /// Otherwise the guard leaves things as they are, and no leaf measures an interior for it.
    fn open(wanted: bool) -> Self {
        Self { was: if wanted { INTERIOR_SEEN.replace(Some(false)) } else { INTERIOR_SEEN.get() } }
    }

    /// Did a leaf tested since [`Self::open`] have an unfilled closed path holding the point?
    fn seen(&self) -> bool {
        INTERIOR_SEEN.get() == Some(true)
    }
}

impl Drop for InteriorProbe {
    fn drop(&mut self) {
        // A probe opened inside another passes what it saw on to it.
        let seen = INTERIOR_SEEN.get() == Some(true);
        INTERIOR_SEEN.set(self.was.map(|was| was || seen));
    }
}

/// The hit inside path or compound path `n`'s closed subpaths, which have no visible fill, when
/// `n` takes one there ([`takes_interior`]) and `contains` says they hold the point. Without
/// [`HitOptions::unfilled_interiors`], under an [`InteriorProbe`], notes whether `n` would take
/// one with it, and hits nothing.
fn unfilled_inside(n: &Node, opt: HitOptions, contains: impl FnOnce() -> bool) -> Option<HitKind> {
    if takes_interior(n, opt) {
        return contains().then_some(HitKind::Fill);
    }
    if INTERIOR_SEEN.get() == Some(false) && takes_interior(n, HitOptions { unfilled_interiors: true, ..opt }) {
        #[cfg(test)]
        INTERIORS_PROBED.with(|c| c.set(c.get() + 1));
        if contains() {
            INTERIOR_SEEN.set(Some(true));
        }
    }
    None
}

#[cfg(test)]
thread_local! {
    /// How many interiors [`unfilled_inside`] measured for an [`InteriorProbe`] on this thread.
    static INTERIORS_PROBED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `f()`, with `mask` under a [`DrawnOff`] guard: the clipping path of a clip group or of a
/// clipping layer is clicked and touched by its own geometry, whatever its geometry effects do to
/// the region it clips to. It is also under an [`InMask`] guard.
fn plain<T>(mask: bool, f: impl FnOnce() -> T) -> T {
    let _off = mask.then(DrawnOff::set);
    let _mask = mask.then(InMask::set);
    f()
}

/// Can geometry effects change what object `n` draws where clicks and marquees test it? Not while
/// nothing is registered ([`set_drawn_art`]), while a [`DrawnOff`] guard lives, for objects whose art
/// is not evaluated ([`evaluates`]), and when nothing in `n`, nor the art of a symbol an instance in
/// it shows, has a visible effect ([`draws_effects`]).
fn may_be_reshaped(symbols: &SymbolBoxes, n: &Node) -> bool {
    DRAWN_ART.get().is_some() && !DRAWN_OFF.get() && evaluates(n) && draws_effects(symbols, n)
}

/// Can `n` be or hold an object whose drawn art is kept under a key ([`drawn_key`]), or whose key those of
/// other objects are made from: one with a visible effect, a compound shape, a symbol instance, or type with
/// a painted path?
fn holds_keyed(n: &Node) -> bool {
    let keyed = |c: &Node| match &c.kind {
        NodeKind::SymbolInstance { .. } => true,
        NodeKind::Text(t) if t.type_path_paint.is_some() => true,
        _ => c.is_compound_shape() || has_own_effects(c),
    };
    DRAWN_ART.get().is_some()
        && !DRAWN_OFF.get()
        && n.try_walk(&mut |c| if keyed(c) { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }).is_break()
}

/// The box of the art object `n` draws with the geometry effects in it applied ([`set_drawn_art`]),
/// `None` when they can't change what it draws ([`may_be_reshaped`]). The box is kept, also once the
/// art is let go ([`DrawnStore`]). The art is evaluated again when `n`, a symbol of the document or its
/// 9-slice guides or natural size, its patterns, swatches or color groups, an image file it can read
/// ([`images_read`]), or the [`LiveInputs`] have changed since, or, while it holds a placed document
/// ([`holds_placed`]), when a file was read or let go ([`crate::placed_document::art_state`]) or the
/// caller may read other files than the one it was evaluated for
/// ([`crate::placed_document::caller_scope`]).
fn drawn(symbols: &SymbolBoxes, n: &Node) -> Option<DrawnBox> {
    if !may_be_reshaped(symbols, n) {
        return None;
    }
    drawn_box(symbols, n)
}

/// The cached box of evaluated art, or the box found by evaluating it.
fn drawn_box(symbols: &SymbolBoxes, n: &Node) -> Option<DrawnBox> {
    kept_drawn(symbols, n).map(|(_, b)| b).or_else(|| evaluate_drawn(symbols, n).map(|(_, b)| b))
}

/// The art compound shape `n` draws in Preview, its area painted by its own fills and strokes and
/// with any geometry effects in it applied, evaluated and kept as [`drawn`] says. Returns `None`
/// in Outline mode, for other objects, while `n` or one of its direct members is isolated, when
/// no evaluator is registered, or while a [`DrawnOff`] guard lives.
fn compound_area(symbols: &SymbolBoxes, n: &Node, opt: HitOptions) -> Option<Rc<Vec<Node>>> {
    if opt.outline || !n.is_compound_shape() || DRAWN_OFF.get() || edits_inside(n, opt.scope) {
        return None;
    }
    kept_drawn(symbols, n).and_then(|(art, _)| art).or_else(|| evaluate_drawn(symbols, n).map(|(art, _)| art))
}

/// What is kept of the art `n` draws, while it is as it was: its box, and the art itself unless it was
/// let go.
fn kept_drawn(symbols: &SymbolBoxes, n: &Node) -> Option<(Option<Rc<Vec<Node>>>, DrawnBox)> {
    let (doc, key) = (symbols.document(), drawn_key(n));
    DRAWN.with_borrow(|store| {
        let kept = store.boxes.get(&key)?;
        let same_caller = || kept.scope.as_ref().is_none_or(|scope| scope.same_here());
        let same_files = kept.placed.is_none() || (kept.placed == crate::placed_document::art_state(doc) && same_caller());
        let current = same_files && kept.of.is_of(doc, n, live_inputs());
        current.then(|| (store.art.get(&key).map(|(art, _)| art.clone()), *kept.of.art))
    })
}

/// What the registered [`DrawnArt`] gives `n`, evaluated now, and its box. Both are kept
/// ([`DrawnStore::keep`]).
fn evaluate_drawn(symbols: &SymbolBoxes, n: &Node) -> Option<(Rc<Vec<Node>>, DrawnBox)> {
    let f = DRAWN_ART.get()?;
    let doc = symbols.document();
    let inputs = live_inputs();
    let state = crate::placed_document::art_state(doc);
    #[cfg(test)]
    DRAWN_EVALUATED.with(|c| c.set(c.get() + 1));
    let mut art = f(symbols, n);
    if let Some(art) = &mut art {
        drop_unpainted_mask_pieces(n, art);
    }
    let art = Rc::new(art.into_iter().collect::<Vec<_>>());
    let found = DrawnBox::of(symbols, n, &art);
    // Art read from an output document's own reads is not kept.
    let holds_placed = holds_placed(doc, n);
    if !holds_placed || state.is_some() {
        let placed = state.filter(|_| holds_placed);
        let scope = placed.and_then(|_| crate::placed_document::caller_scope());
        let of = Evaluated::new(doc, n, inputs, &Rc::new(found), art_size(std::slice::from_ref(n)));
        DRAWN.with_borrow_mut(|store| store.keep(drawn_key(n), KeptBox { of, placed, scope }, art.clone()));
    }
    Some((art, found))
}

/// Is `n` a clipping layer with a visible Pathfinder operation that combines the clipping path with
/// the layer's other members? A clip group's own Pathfinder effect does not run, so the group goes
/// on clipping, and so does a layer while nothing is registered that evaluates its art
/// ([`set_drawn_art`]).
fn combines_mask(n: &Node) -> bool {
    n.is_layer() && n.clips() && DRAWN_ART.get().is_some() && crate::open_fills::replaces_members(n)
}

/// Leaves out of `art`, the art object `n` draws, the pieces without paint that a Pathfinder effect
/// makes of the clipping path of a clipping layer in `n` or of `n` itself ([`combines_mask`]). Such
/// a piece neither shows nor clips, so no click or marquee takes it. Pieces that show stay: those of
/// a sublayer whose Preview is off, in outline, and those covered by a single shape painted by a
/// group or layer that holds the clipping path, including the combining layer. The bounds must
/// fit within 0.01 pt of what the shape paints, and four points along every outline segment must lie
/// within 0.01 pt of the painted shape's outline, of a stroke that draws on it, or of its area when
/// its fill draws. A dashed stroke counts as a solid one.
fn drop_unpainted_mask_pieces(n: &Node, art: &mut Node) {
    const SLOP: f64 = 0.01;

    // Each clipping path object shares the painted ancestors of the clipping path.
    fn find(n: &Node, ancestors: &mut Vec<NodeId>, masks: &mut HashMap<NodeId, Rc<Vec<NodeId>>>) {
        let (NodeKind::Group { children, .. } | NodeKind::Layer { children, .. }) = &n.kind else { return };
        let paints = n.appearance.paints_members();
        if paints {
            ancestors.push(n.id);
        }
        if combines_mask(n)
            && let Some(mask) = n.clipping_path()
        {
            let painters = Rc::new(ancestors.clone());
            mask.walk(&mut |c| {
                masks.insert(c.id, Rc::clone(&painters));
            });
        }
        for child in children.iter().filter(|c| !previews_off(c)) {
            find(child, ancestors, masks);
        }
        if paints {
            ancestors.pop();
        }
    }
    fn drop_in(art: &mut Node, gone: &impl Fn(&Node) -> bool) {
        // A clipping path in the art still clips there.
        let clip = art.clipping_path_index();
        let (NodeKind::Group { children, .. } | NodeKind::Layer { children, .. }) = &mut art.kind else { return };
        let mut places = 0..;
        children.retain(|c| places.next() == clip || !gone(c));
        for c in children.iter_mut().filter(|c| matches!(c.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && !c.is_compound_shape()) {
            drop_in(Arc::make_mut(c), gone);
        }
    }
    fn is_shape(c: &Node) -> bool {
        matches!(c.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. })
    }
    // Shapes painted by a group or layer's own fills and strokes share its id, which they are listed by.
    fn collect_painted(c: &Node, painters: &HashSet<NodeId>, painted: &mut HashMap<NodeId, Vec<(Rect, Node)>>) {
        if !c.visible || c.opacity <= 0.0 {
            return;
        }
        if is_shape(c)
            && painters.contains(&c.id)
            && c.appearance.paints_members()
            && let Some(bounds) = c.geometric_bounds()
        {
            let mut shape = c.clone();
            shape.appearance.items.retain(|i| match i {
                AppearanceItem::Fill(_) => true,
                AppearanceItem::Stroke(s) => s.visible && !s.paint.is_none() && s.width > 0.0 && s.opacity > 0.0,
            });
            for item in &mut shape.appearance.items {
                if let AppearanceItem::Stroke(s) = item {
                    s.dash = None;
                }
            }
            let reach = shape.appearance.outset() + SLOP;
            painted.entry(c.id).or_default().push((bounds.inflate(reach, reach), shape));
        }
        for child in c.children().into_iter().flatten() {
            collect_painted(child, painters, painted);
        }
    }
    let mut masks = HashMap::new();
    find(n, &mut Vec::new(), &mut masks);
    if masks.is_empty() {
        return;
    }
    let painters: HashSet<_> = masks.values().flat_map(|ids| ids.iter().copied()).collect();
    let mut painted = HashMap::new();
    if !painters.is_empty() {
        collect_painted(art, &painters, &mut painted);
    }
    let covered = |c: &Node, b: Rect, painters: &[NodeId]| {
        let outline = OnceCell::new();
        let near = painters.iter().filter_map(|id| painted.get(id)).flatten();
        near.filter(|(a, _)| a.x0 <= b.x0 && a.y0 <= b.y0 && b.x1 <= a.x1 && b.y1 <= a.y1).any(|(_, shape)| {
            let (NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. }) = &shape.kind else { return false };
            let (Some(piece), Some(paint)) = (outline.get_or_init(|| c.stroke_path()), shape.stroke_path()) else { return false };
            let look = &shape.appearance;
            let contains = |p| {
                (look.has_drawn_fill() && fill_contains(&paint, *rule, p))
                    || stroke_contains(&paint, 0.0, SLOP, p)
                    || look.stroke_hit(&paint, *rule, p, SLOP)
            };
            piece.segments().all(|seg| [0.0, 0.25, 0.5, 0.75].into_iter().all(|t| contains(seg.eval(t))))
        })
    };
    let shows = |c: &Node, painters: &[NodeId]| {
        c.appearance.paints_members() || (!painted.is_empty() && c.geometric_bounds().is_some_and(|b| covered(c, b, painters)))
    };
    drop_in(art, &|c| is_shape(c) && masks.get(&c.id).is_some_and(|painters| !shows(c, painters)));
}

/// Is `n` an object whose art [`drawn`] evaluates: a path or compound path, an Intertwine group with
/// effects of its own, another live object that its own geometry effects reshape ([`live_reshaped`]),
/// or a group or layer with effects or fills and strokes of its own, which paint its members as their
/// effects draw them?
fn evaluates(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Path { guide, .. } => !guide,
        NodeKind::Compound { .. } => true,
        NodeKind::Text(_) => has_own_effects(n) && n.type_path_shape().is_some(),
        NodeKind::Group { .. } | NodeKind::Layer { .. } => !n.appearance.items.is_empty() || has_own_effects(n),
        NodeKind::Intertwine { .. } => has_own_effects(n),
        _ => live_reshaped(n),
    }
}

/// Is `n` a blend, envelope, repeat, mesh or placed document that a visible geometry effect of its
/// own reshapes ([`set_live_reshapes`])? Not an envelope in Edit Contents, whose content is hit where
/// it is stored.
fn live_reshaped(n: &Node) -> bool {
    let live = match &n.kind {
        NodeKind::Blend { .. } | NodeKind::Repeat(_) | NodeKind::Mesh(_) | NodeKind::PlacedDocument(_) => true,
        NodeKind::Envelope { editing, .. } => !editing,
        _ => false,
    };
    live && LIVE_RESHAPES.get().is_some_and(|reshapes| reshapes(n))
}

/// The art path or compound path `n` draws with its geometry effects ([`drawn`]) in Preview, or
/// group, layer or live object `n` with geometry effects of its own, or group or layer `n` with
/// fills and strokes of its own: `None` in outline (`outline`, where the canvas draws no effects),
/// for other objects, and when no geometry effect changes what it draws. Also `None` for a clip group
/// or layer whose art holds only its clipping path and that path's strokes, not the art it clips: its
/// members are then tested one by one. A clipping layer whose Pathfinder effect combines its
/// clipping path with its members ([`combines_mask`]) is hit where that result is drawn, whichever
/// members it leaves. A blend, envelope, repeat, mesh or placed document whose art
/// paints nothing, such as a placed document whose file is not read, gives `None` too, and stays
/// selectable at its own place.
fn drawn_art(symbols: &SymbolBoxes, n: &Node, outline: bool) -> Option<Rc<Vec<Node>>> {
    drawn_art_near(symbols, n, outline, |_| true)
}

/// [`drawn_art`] for a click or a marquee that can hit only art whose box ([`DrawnBox::within`]) `near`
/// takes: for other art, which it misses, no objects, without evaluating the art again when only its
/// box is kept. A clip group or layer gives its art wherever it is, since a click also finds its
/// clipping path at its own place.
fn drawn_art_near(symbols: &SymbolBoxes, n: &Node, outline: bool, near: impl Fn(Rect) -> bool) -> Option<Rc<Vec<Node>>> {
    if outline || !may_be_reshaped(symbols, n) {
        return None;
    }
    let (art, found) = match kept_drawn(symbols, n) {
        Some((_, found)) if !found.shows(n) => return None,
        Some((_, DrawnBox { within: Some(within), .. })) if !n.clips() && !near(within) => return Some(Rc::default()),
        Some((Some(art), found)) => (art, found),
        _ => evaluate_drawn(symbols, n)?,
    };
    found.shows(n).then_some(art)
}

/// Whether [`drawn_art`] gives `n` its art, without evaluating it again when only its box is kept.
fn draws_art(symbols: &SymbolBoxes, n: &Node, outline: bool) -> bool {
    !outline && drawn(symbols, n).is_some_and(|found| found.shows(n))
}

/// Does isolation mode (`scope`) edit the sources of `n`, a live object that its own geometry effects
/// reshape? Then they are clicked and touched where they are stored, as in one without such effects.
fn edits_sources(n: &Node, scope: Option<NodeId>) -> bool {
    edits_inside(n, scope) && live_reshaped(n)
}

/// Does a click at `p` land on live object `id` of `doc` as it is without geometry effects of its own,
/// where the grid of a gradient mesh or an envelope is shown and edited? `None` for an object that no
/// such effects reshape on the canvas: any other object, and every object in Outline view or on a layer
/// whose Preview is off.
pub fn hits_without_own_effects(doc: &Document, id: NodeId, p: Point, opt: HitOptions) -> Option<bool> {
    let (n, opt) = shown_reshaped(doc, id, opt)?;
    // The selection tools in isolation mode within a clip group take what its mask hides too.
    let clips = |holder: &Node| !(opt.clip_outlines && edits_inside(holder, opt.scope));
    if !AncestorClips::as_drawn_where(doc, id, opt, clips).contains_inclusive(p) {
        return Some(false);
    }
    let _walk = ArtWalk::open();
    let _off = DrawnOff::set();
    Some(hit_leaf(n, drawn_transform(doc, id).inverse() * p, opt, &doc.kept_symbol_boxes()).is_some())
}

/// Is `id` a live object of `doc` that geometry effects of its own reshape on the canvas, for which
/// [`hits_without_own_effects`] gives an answer? No point is tested.
pub fn own_effects_reshape(doc: &Document, id: NodeId, opt: HitOptions) -> bool {
    shown_reshaped(doc, id, opt).is_some()
}

/// Live object `id` of `doc`, when it is visible, geometry effects of its own reshape it and it does not
/// show in outline, with the options that the objects around it give `opt` ([`path_options`]).
fn shown_reshaped(doc: &Document, id: NodeId, opt: HitOptions) -> Option<(&Node, HitOptions)> {
    let n = doc.node(id).filter(|n| n.visible && live_reshaped(n))?;
    let chain = doc.ancestry(id)?;
    let nodes: Vec<&Node> = chain.iter().filter_map(|a| doc.node(*a)).collect();
    Some((n, path_options(&nodes, &chain, opt).filter(|o| !o.outline)?))
}

/// Blend `n` with its keys where it draws them ([`placed_keys`]), or `None` when they are tested in
/// `n` itself: no key moves, or its own geometry effects reshape it and each key is found in the art
/// they draw ([`drawn_art`]), other than while isolation mode edits the keys ([`edits_sources`]).
fn moved_keys(symbols: &SymbolBoxes, n: &Node, opt: HitOptions) -> Option<Rc<Node>> {
    if !edits_sources(n, opt.scope) && draws_art(symbols, n, opt.outline) { None } else { placed_keys(n) }
}

/// Does a visible Transform effect of `n` make copies, as one does unless its Transform Objects option is
/// off? The box round the art `n` then draws takes in the empty space between the copies, so clicks and
/// marquees test the art itself.
fn draws_copies(n: &Node) -> bool {
    n.appearance.effects.iter().any(|e| e.visible && e.id == "distort.transform" && crate::random_transform::copies(&e.params) > 0)
}

/// Does `art`, the drawn art of clip group or layer `n`, hold any of the objects `n` clips (its
/// members other than the clipping path), or does `n` clip none?
fn holds_clipped_art(n: &Node, art: &[Node]) -> bool {
    let clipped: HashSet<NodeId> =
        n.children().and_then(|c| crate::split_clipping_path(c)).into_iter().flat_map(|(_, rest)| rest).map(|c| c.id).collect();
    if clipped.is_empty() {
        return true;
    }
    let mut found = false;
    for a in art {
        a.walk(&mut |c| found |= clipped.contains(&c.id));
    }
    found
}

/// `base`, a box round what `n` paints without its geometry effects, grown to hold the art they
/// draw ([`effects_reach`]). `None` when `base` is.
fn drawn_reach(symbols: &SymbolBoxes, n: &Node, base: Option<Rect>) -> Option<Rect> {
    let base = base?;
    Some(effects_reach(symbols, n).map_or(base, |r| base.union(r)))
}

/// The box round the art that the geometry effects in `n` draw: that of its own art ([`drawn`])
/// when it is evaluated ([`evaluates`]), else the union of its members' in a group, layer or
/// Intertwine group, and the box round the keys, steps or copies of a blend, repeat or envelope
/// with effects in it ([`live_reach`]). `None` when
/// no geometry effect changes what it draws, and while a [`DrawnOff`] guard lives. Type also
/// includes the reach of the geometry effects on its frame or path paint. Type masks include
/// the effects on their painted letters.
fn effects_reach(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    if DRAWN_OFF.get() {
        return None;
    }
    if n.is_clipping_path()
        && n.clips_as_type()
        && DRAWN_ART.get().is_some()
        && draws_effects(symbols, n)
        && let Some(reach) = drawn_box(symbols, n).and_then(|found| found.reach)
    {
        return Some(reach);
    }
    if evaluates(n) {
        let reach = drawn(symbols, n).and_then(|found| found.reach);
        // Raster-only text effects leave its frame's geometry effects to the path traversal.
        if reach.is_some() || !matches!(n.kind, NodeKind::Text(_)) {
            return reach;
        }
    }
    if let Some(shape) = n.type_path_shape() {
        let _placed = Placement::type_path(n);
        return effects_reach(symbols, &shape);
    }
    match &n.kind {
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } | NodeKind::Intertwine { children } => {
            children.iter().fold(None, |acc, c| craft_geom::union_opt(acc, effects_reach(symbols, c)))
        }
        NodeKind::Blend { .. } | NodeKind::Repeat(_) | NodeKind::Envelope { .. } => live_reach(symbols, n),
        _ => None,
    }
}

/// The box round the evaluated art of blend, repeat or envelope `n` ([`live_art`]) and, in a blend,
/// its keys where it draws them ([`placed_keys`]), each with the art its geometry effects draw
/// ([`cull_reach`]). `None`, without evaluating `n`, when no geometry effect changes what the objects
/// it is made of draw. The boxes of the latest [`LIVE_REACH_KEPT`] objects are kept, and measured
/// again when what [`live_art`] reads has changed.
fn live_reach(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    if !n.children().into_iter().flatten().any(|c| effects_reach(symbols, c).is_some()) {
        return None;
    }
    let (doc, inputs) = (symbols.document(), live_inputs());
    if let Some(reach) = kept(&LIVE_REACH, doc, n, inputs) {
        return *reach;
    }
    let union = |acc, c: &Node| craft_geom::union_opt(acc, cull_reach(c, symbols));
    let mut reach = live_art(doc, n, false).iter().fold(None, union);
    if matches!(n.kind, NodeKind::Blend { .. }) {
        let placed = placed_keys(n);
        reach = placed.as_deref().unwrap_or(n).children().into_iter().flatten().fold(reach, |acc, c| union(acc, c));
    }
    keep(&LIVE_REACH, doc, n, inputs, &Rc::new(reach), art_size(std::slice::from_ref(n)), LIVE_REACH_KEPT);
    reach
}

/// How many boxes [`live_reach`] keeps on each thread: every pointer move measures every blend,
/// repeat and envelope with geometry effects in it that it passes.
const LIVE_REACH_KEPT: usize = 256;

// Not carried: a cache, which costs only time where it is empty.
thread_local! {
    /// The boxes [`live_reach`] keeps, the latest first.
    static LIVE_REACH: RefCell<Vec<Evaluated<Option<Rect>>>> = const { RefCell::new(Vec::new()) };
}

/// Topmost editable object under `p`.
pub fn hit_test(doc: &Document, p: Point, opt: HitOptions) -> Option<Hit> {
    hit_test_skipping(doc, p, opt, &|_| false, true)
}

/// [`hit_test`] passing over the nodes `skip` names, and their contents.
pub fn hit_test_passing(doc: &Document, p: Point, opt: HitOptions, skip: &dyn Fn(NodeId) -> bool) -> Option<Hit> {
    hit_test_skipping(doc, p, opt, skip, true)
}

/// Topmost editable object under `p`, and whether the hit came only from the optional
/// unfilled-interior pass. The first result is otherwise the same as [`hit_test`].
pub fn hit_test_with_unfilled_interior_origin(doc: &Document, p: Point, opt: HitOptions) -> (Option<Hit>, bool) {
    hit_test_skipping_with_unfilled_interior_origin(doc, p, opt, &|_| false, true)
}

/// [`hit_test`] without [`HitOptions::unfilled_interiors`], and whether it hit nothing but passed an
/// unfilled closed path holding `p`. Only then can a hit test with that option hit something, and
/// [`hit_test_in_unfilled_interiors`] finds it with the second walk alone.
pub fn hit_test_noting_unfilled_interiors(doc: &Document, p: Point, opt: HitOptions) -> (Option<Hit>, bool) {
    hit_test_walk_noting_interiors(doc, p, HitOptions { unfilled_interiors: true, ..opt }, &|_| false, true)
}

/// The second walk of a hit test with [`HitOptions::unfilled_interiors`], after
/// [`hit_test_noting_unfilled_interiors`] passed an unfilled closed path holding `p`. It tests each
/// object over that path again, its strokes as well as its interior: a compound shape's members are
/// reached only once its unfilled area counts as hit.
pub fn hit_test_in_unfilled_interiors(doc: &Document, p: Point, opt: HitOptions) -> Option<Hit> {
    hit_test_walk(doc, p, HitOptions { unfilled_interiors: true, ..opt }, &|_| false, true)
}

/// Visibility of source anchors in the active view, sharing clip geometry and a work budget
/// across the candidates for one hover.
pub struct SourceAnchorVisibility<'d> {
    symbols: crate::symbols::KeptBoxes<'d>,
    opt: HitOptions,
    budget: usize,
    clips: HashMap<(*const Node, bool), PreparedAnchorClip>,
}

impl<'d> SourceAnchorVisibility<'d> {
    pub fn new(doc: &'d Document, opt: HitOptions, budget: usize) -> Self {
        Self { symbols: doc.kept_symbol_boxes(), opt, budget, clips: HashMap::new() }
    }

    /// Whether this anchor remains visible at its source position.
    pub fn shows(&mut self, id: NodeId, anchor: Point) -> bool {
        if self.budget == 0 {
            return false;
        }
        let doc = self.symbols.document();
        let Some(chain) = doc.ancestry(id) else { return false };
        let first = self.opt.scope.and_then(|scope| chain.iter().position(|id| *id == scope)).unwrap_or(0);
        let Some(source) = chain[first..].iter().map(|id| doc.node(*id)).collect::<Option<Vec<_>>>() else { return false };
        SourceAnchor { symbols: &self.symbols, at: anchor, budget: &mut self.budget, clips: &mut self.clips }.in_source(&source, self.opt)
    }
}

struct PreparedAnchorClip {
    // Keep the key's address allocated even if the drawn-art cache evicts its mask.
    _mask: Arc<Node>,
    clip: PreparedClip,
    elements: usize,
}

struct SourceAnchor<'s, 'd> {
    symbols: &'s SymbolBoxes<'d>,
    at: Point,
    budget: &'s mut usize,
    clips: &'s mut HashMap<(*const Node, bool), PreparedAnchorClip>,
}

impl SourceAnchor<'_, '_> {
    fn inside_clip(&mut self, mask: &Arc<Node>, outline: bool) -> bool {
        if *self.budget == 0 {
            return false;
        }
        let prepared = self.clips.entry((Arc::as_ptr(mask), outline)).or_insert_with(|| {
            let clip = PreparedClip::in_document(self.symbols.document(), mask, outline);
            let mut elements = 0;
            clip.area.each_shapes(&mut |part| elements += part.regions.iter().map(|(path, _)| path.elements().len()).sum::<usize>());
            PreparedAnchorClip { _mask: Arc::clone(mask), clip, elements: elements.max(1) }
        });
        // Finish the current check even if this complex mask uses the remaining budget.
        *self.budget = self.budget.saturating_sub(prepared.elements);
        prepared.clip.contains_inclusive(self.at)
    }

    fn in_source(&mut self, source: &[&Node], mut opt: HitOptions) -> bool {
        if *self.budget == 0 {
            return false;
        }
        let mut kept = MaskChain(Vec::new());
        for (i, &n) in source.iter().enumerate() {
            opt.outline |= !opt.ignore_layer_preview && opt.scope != Some(n.id) && previews_off(n);
            kept.0.push(MasksKept::enter(n, opt.ignore_layer_preview));
            if n.clips() && opt.clip_outlines && edits_inside(n, opt.scope) || edits_sources(n, opt.scope) {
                continue;
            }
            let rest = &source[i + 1..];
            let art = if n.is_compound_shape() { compound_area(self.symbols, n, opt) } else { drawn_art(self.symbols, n, opt.outline) };
            if let Some(art) = art {
                // Boolean results and reshaped compound paths collect their operands' geometry.
                let owns_art = rest.is_empty() || n.is_compound_shape() || matches!(n.kind, NodeKind::Compound { .. });
                return art.iter().any(|part| self.in_drawn(part, rest, opt, owns_art));
            }
            if let Some(next) = rest.first()
                && let Some(mask) = n.clipping_path()
                && mask.id != next.id
                && (!opt.outline || MASKS_KEPT.get() || TEMPLATE_MASKS.get())
                && !self.inside_clip(mask, mask_outline(opt.outline))
            {
                return false;
            }
        }
        true
    }

    fn in_drawn(&mut self, n: &Node, mut source: &[&Node], mut opt: HitOptions, mut owns_art: bool) -> bool {
        if *self.budget == 0 {
            return false;
        }
        *self.budget -= 1;
        if !n.visible {
            return false;
        }
        if let Some(i) = source.iter().position(|original| original.id == n.id) {
            source = &source[i..];
            let original = source[0];
            // A partly evaluated container can share a whole subtree with the source.
            // Only resume effect checks on the candidate's original ancestry.
            // The drawn cache can also reuse art from an equal source with different Arcs.
            if std::ptr::eq(n, original) || n == original {
                return self.in_source(source, opt);
            }
            owns_art |= source.len() == 1
                || matches!(original.kind, NodeKind::Compound { .. })
                || original.is_compound_shape() && !n.is_compound_shape() && !opt.outline && !edits_inside(original, opt.scope);
        } else if self.symbols.document().node(n.id).is_some_and(|original| std::ptr::eq(n, original)) {
            return false;
        }
        opt.outline |= !opt.ignore_layer_preview && opt.scope != Some(n.id) && previews_off(n);
        let _kept = MasksKept::enter(n, opt.ignore_layer_preview);
        if owns_art && let Some(path) = n.anchor_path() {
            for (_, _, a) in path.anchors().take(*self.budget) {
                *self.budget -= 1;
                if a.p == self.at {
                    return true;
                }
            }
        }
        let Some(children) = n.children() else { return false };
        let clip_at = n.clipping_path_index();
        for (i, child) in children.iter().enumerate() {
            if *self.budget == 0 {
                break;
            }
            if self.in_drawn(child, source, opt, owns_art) {
                // The mask itself is exempt. For clipped art, use this copy's region
                // so effects on the clip group can move the boundary with its contents.
                return clip_at.is_none_or(|k| k == i)
                    || opt.outline && !(MASKS_KEPT.get() || TEMPLATE_MASKS.get())
                    || opt.clip_outlines && edits_inside(n, opt.scope)
                    || clip_at.and_then(|k| children.get(k)).is_some_and(|mask| self.inside_clip(mask, mask_outline(opt.outline)));
            }
        }
        false
    }
}

/// Topmost editable painted fill under `p`, even when a stroke is in front of it.
pub fn hit_test_fill(doc: &Document, p: Point, opt: HitOptions) -> Option<Hit> {
    if opt.outline || opt.path_only {
        return None;
    }
    hit_test(doc, p, HitOptions { fill_only: true, clip_outlines: false, unfilled_interiors: false, ..opt })
}

/// Topmost visible art for read-only sampling, including locked objects and art outside the
/// editing scope. Template layers participate unless [`HitOptions::hide_templates`] is set.
pub fn hit_test_visible(doc: &Document, p: Point, opt: HitOptions) -> Option<Hit> {
    hit_test_skipping(doc, p, opt, &|_| false, false)
}

/// Topmost visible painted fill or image frame at `p`, for checking whether artwork covers a point.
/// Locked artwork participates regardless of the path-only selection preferences.
/// Image frames and their painted fills both count as coverage, the frame only while the image's
/// pixels can be shown.
pub fn hit_test_covering_art(doc: &Document, p: Point, opt: HitOptions) -> Option<Hit> {
    if opt.outline {
        return None;
    }
    let opt = HitOptions {
        path_only: false,
        type_path_only: false,
        fill_only: true,
        painted_coverage: true,
        clip_outlines: false,
        unfilled_interiors: false,
        ..opt
    };
    hit_test_visible(doc, p, opt)
}

/// Topmost visible art at `p` that would hide object `hidden` below it there, passing over the nodes
/// `skip` names (and their contents): as [`hit_test_covering_art`], and type and placed documents by
/// their boxes, type also by the boxes of the letters that stand out of its frame or away from its
/// path. Locked artwork participates. An image counts by its frame, whatever the alpha of its
/// pixels, but not without pixels to show. A gradient fill with a stop or a point below 100% opacity
/// does not count anywhere, and neither does a gradient mesh with such a point. Nor does other art that
/// shows what is below it: an object, a container or a fill with an opacity below 100% or a blend mode
/// other than Normal, and an object or a container with an opacity mask. The opacity, blend mode and
/// mask of a container that holds `hidden` too do not count, since the two fade together, nor do
/// those of an element that knocks `hidden` out of a knockout group. In such an element only opacities
/// and masks count, not blend modes. An image that its layer dims participates: it is drawn under
/// white, which hides as much. So does a template layer, also with its Preview off, unless
/// [`HitOptions::hide_templates`] is set. `None` in outline, which hides nothing.
pub fn hit_test_hiding_art(doc: &Document, hidden: NodeId, p: Point, opt: HitOptions, skip: &dyn Fn(NodeId) -> bool) -> Option<Hit> {
    if opt.outline {
        return None;
    }
    let _around = AroundHidden::of(doc, hidden, None);
    hit_test_visible_skipping(doc, p, hiding(opt), skip)
}

/// `opt` for finding the art that hides what lies below it.
fn hiding(opt: HitOptions) -> HitOptions {
    HitOptions {
        // Art near a point does not cover it.
        tol: 0.0,
        path_only: false,
        type_path_only: false,
        fill_only: true,
        painted_coverage: true,
        hides_below: true,
        clip_outlines: false,
        unfilled_interiors: false,
        ..opt
    }
}

/// Does `id`, a leaf that [`hit_test_hiding_art`] found at another point or for another object, hide
/// object `hidden` below it at `p` too, by the same rules? Looks at that leaf and the containers that
/// hold it only. False also where one of them draws its art reshaped, which takes
/// [`hit_test_hiding_art`] to tell.
pub fn still_hides(doc: &Document, id: NodeId, hidden: NodeId, p: Point, opt: HitOptions) -> bool {
    if opt.outline {
        return false;
    }
    let drawn = doc.with_open_fills_hidden();
    let doc: &Document = &drawn;
    let (Some(nodes), Some(shown)) = (lineage(doc, id), drawn_object(doc, id)) else { return false };
    let symbols = doc.kept_symbol_boxes();
    let holders = nodes.split_last().map_or(&[][..], |(_, holders)| holders);
    if holders.iter().any(|n| n.is_compound_shape() || draws_art(&symbols, n, false)) {
        return false;
    }
    let _around = AroundHidden::of(doc, hidden, Some(&nodes));
    let mut hiding = hiding(opt);
    for n in &nodes {
        if !hiding.reaches_visible(n, false) {
            return false;
        }
        hiding = hiding.inside(n);
    }
    let _walk = ArtWalk::open();
    hit_leaf(&shown, p, hiding, &symbols).is_some() && ancestor_clips_contain(doc, id, p, opt)
}

// Not carried: a hit test sets it and reads it, on one thread.
thread_local! {
    /// The objects whose own opacity, blend mode and mask do not count ([`AroundHidden`]), each with
    /// whether it erases the hidden object instead of holding it.
    static AROUND_HIDDEN: RefCell<HashMap<NodeId, bool>> = RefCell::default();
}

/// While a guard lives, these count as hiding one object whatever their own opacity, blend mode and
/// mask ([`HitOptions::hides_below`]):
/// - the containers that hold the object: art in them that covers it is drawn over it before they
///   fade or blend the two together;
/// - the elements of each knockout group that holds the object ([`Node::knockout_elements`]), and of
///   a knockout page: each erases what the elements below it drew before it is drawn itself. An
///   element whose opacity and mask define its knockout shape erases only as far as these show it.
///   Inside such an element blend modes do not count ([`HitOptions::erases_below`]).
struct AroundHidden {
    was: HashMap<NodeId, bool>,
}

impl AroundHidden {
    /// The guard for `hidden`, looking for its cover among all art, or among `only`: one object with
    /// the containers that hold it, outermost first.
    fn of(doc: &Document, hidden: NodeId, only: Option<&[&Node]>) -> Self {
        let mut ids = HashMap::new();
        // `depth`: how many containers hold `children`.
        let mut knock_out = |children: &[Arc<Node>], depth: usize| {
            let erases = |c: &Node| !c.knockout_shape || c.opacity >= 1.0 && !has_active_mask(c);
            match only {
                Some(chain) => {
                    ids.extend(chain.iter().skip(depth).find(|c| !c.passes_knockout_through()).filter(|c| erases(c)).map(|c| (c.id, true)));
                }
                None => ids.extend(Node::knockout_elements(children).into_iter().filter(|c| erases(c)).map(|c| (c.id, true))),
            }
        };
        let nodes = lineage(doc, hidden).unwrap_or_default();
        let holders = nodes.split_last().map_or(&[][..], |(_, holders)| holders);
        let mut knockout = doc.in_knockout_page(hidden);
        // Art that is edited apart from the page erases nothing on it.
        if knockout {
            let edited = doc.layers_edited_apart();
            let apart = |l: &Node| edited.contains(&Some(l.id));
            match only {
                Some(chain) if !chain.first().is_some_and(|l| apart(l)) => knock_out(&[], 0),
                Some(_) => {}
                None => doc.layers.split(|l| apart(l)).for_each(|layers| knock_out(layers, 0)),
            }
        }
        for (i, n) in holders.iter().enumerate() {
            if only.is_some_and(|chain| chain.get(i).is_none_or(|c| c.id != n.id)) {
                break;
            }
            knockout = n.knocks_out(knockout);
            if knockout && let Some(children) = n.children() {
                knock_out(children, i + 1);
            }
        }
        // The element that holds the object too does not erase it.
        ids.extend(holders.iter().map(|n| (n.id, false)));
        Self { was: AROUND_HIDDEN.replace(ids) }
    }

    fn counts(id: NodeId) -> bool {
        AROUND_HIDDEN.with_borrow(|ids| ids.contains_key(&id))
    }

    /// Is `id` a container that holds the hidden object?
    fn holds(id: NodeId) -> bool {
        AROUND_HIDDEN.with_borrow(|ids| ids.get(&id) == Some(&false))
    }

    /// Is `id` an element that erases the hidden object?
    fn erases(id: NodeId) -> bool {
        AROUND_HIDDEN.with_borrow(|ids| ids.get(&id).copied().unwrap_or_default())
    }
}

impl Drop for AroundHidden {
    fn drop(&mut self) {
        AROUND_HIDDEN.replace(std::mem::take(&mut self.was));
    }
}

/// Would a click at `p` hit path or compound path `id` if no other object lay above it? What
/// [`hit_test`] finds passing over every object but `id` and the containers that hold it.
pub fn click_reaches(doc: &Document, id: NodeId, p: Point, opt: HitOptions) -> bool {
    let Some(chain) = doc.ancestry(id) else { return false };
    hit_test_skipping(doc, p, opt, &|other| !chain.contains(&other), true).is_some_and(|h| h.leaf == id)
}

/// [`hit_test_visible`] passing over the nodes `skip` names (and their contents): what lies below
/// them at `p`. A skipped clipping path still clips.
pub fn hit_test_visible_skipping(doc: &Document, p: Point, opt: HitOptions, skip: &dyn Fn(NodeId) -> bool) -> Option<Hit> {
    hit_test_skipping(doc, p, opt, skip, false)
}

/// The object of `selected` (topmost first) whose own art lies under `p` where a clipping mask
/// hides it: a clip group (or a layer with a clipping mask) holding it doesn't clip to `p`. A
/// click there hits nothing ([`hit_test`]), so the selection tools grab the selection by that
/// art instead of starting a marquee: an image in a mask, picked in the Layers panel, can be
/// dragged by its hidden part, whose frame shows while it is selected. An object that a click
/// can't hit anyway doesn't count: hidden, locked, a template, a guide while guides are locked
/// or hidden, in a Shaper group's part a click can't reach, outside the isolated container
/// (`opt.scope`) or on a locked artboard. In Outline view, and on a layer whose Preview is off,
/// no mask hides it: the canvas draws it whole there, and a click hits it
/// ([`click_reaches_clipped`]).
pub fn selected_hidden_at(doc: &Document, p: Point, opt: HitOptions, selected: &[NodeId]) -> Option<NodeId> {
    let mut clips = crate::ClippingPathCache::default();
    let _walk = ArtWalk::open();
    let drawn = doc.with_open_fills_hidden();
    let doc: &Document = &drawn;
    // The locks first: they copy the kept art boxes that `symbols` takes, and `symbols` keeps theirs.
    let locks = doc.locked_artboards_kept();
    let symbols = doc.kept_symbol_boxes().keeping(&locks.symbols);
    selected.iter().rev().copied().find(|&id| {
        let Some(chain) = doc.ancestry(id) else { return false };
        let stored: Vec<&Node> = chain.iter().filter_map(|a| doc.node(*a)).collect();
        // Only a container around it can hide it by its mask.
        if !stored.iter().rev().skip(1).any(|n| n.clips()) {
            return false;
        }
        // Inside a blend's key, where the blend draws it.
        let placed = placed_chain(&stored);
        let nodes: Vec<&Node> = placed.iter().map(|(n, _)| n.as_ref()).collect();
        if nodes.len() != chain.len()
            || nodes.iter().any(|n| !n.visible || n.locked || n.is_template())
            || opt.scope.is_some_and(|s| !chain.contains(&s))
            || locks.holds_id(id)
        {
            return false;
        }
        let start = opt;
        // Hidden by a mask: one of the containers around it clips, and not to `p`. A container is
        // in outline from the first layer with Preview off down to it, as a click going down to it
        // is ([`path_options`]), and then hides nothing ([`click_reaches_clipped`]).
        let below = start.scope.and_then(|s| chain.iter().position(|a| *a == s)).map_or(0, |i| i + 1);
        let masked = nodes.iter().enumerate().rev().skip(1).any(|(k, n)| {
            let outline = start.outline || !start.ignore_layer_preview && nodes.get(below..=k).is_some_and(|ns| ns.iter().any(|n| previews_off(n)));
            let clip = clips.child_of(n).filter(|_| outline || !combines_mask(n));
            clip.is_some_and(|clip| clip.id != id && !click_reaches_clipped(doc, clip, p, outline))
        });
        // Art no mask hides doesn't count, so how a click reaches it is not looked up.
        if !masked {
            return false;
        }
        // How a click reaches it, if one does.
        let Some(opt) = path_options(&nodes, &chain, start) else { return false };
        // A click may reach it there ([`may_hit`]: not a guide while guides are locked or
        // hidden, nor a Shaper group's hidden part), and its own art is what a click would hit
        // in it: a group's hidden, locked or masked contents don't count.
        let [.., parent, n] = nodes.as_slice() else { return false };
        let reachable =
            parent.children().and_then(|c| c.iter().position(|c| c.id == id)).is_some_and(|i| may_hit(parent, i, n, p, opt, &symbols, true));
        reachable && object_hit(n, p, opt, &symbols, true)
    })
}

/// The options a click goes down `nodes` (an object's ancestry, `chain`, the layer first) with, as
/// [`hit_test`] goes: from the isolated container (`opt.scope`), else from the layer, in outline
/// below a layer whose Preview is off. `None` when a Shaper group's part it can't reach lies on
/// the way ([`shaper_hides`]).
fn path_options(nodes: &[&Node], chain: &[NodeId], opt: HitOptions) -> Option<HitOptions> {
    #[cfg(test)]
    PATHS_CHECKED.with(|c| c.set(c.get() + 1));
    let scope_at = opt.scope.and_then(|s| chain.iter().position(|a| *a == s));
    let child_index = |parent: &Node, child: &Node| parent.children().and_then(|c| c.iter().position(|c| c.id == child.id));
    let hidden = nodes.windows(2).skip(scope_at.unwrap_or(0)).any(|w| match w {
        [parent, child] => child_index(parent, child).is_some_and(|i| shaper_hides(parent, i, opt.scope)),
        _ => false,
    });
    if hidden {
        return None;
    }
    // The isolated container's own Preview doesn't count: a click starts inside it.
    let below = scope_at.map_or(0, |i| i + 1);
    let outline = !opt.ignore_layer_preview && nodes.iter().skip(below).any(|n| previews_off(n));
    Some(if outline { HitOptions { outline: true, ..opt } } else { opt })
}

#[cfg(test)]
thread_local! {
    /// How many objects' ancestries [`path_options`] went down on this thread.
    static PATHS_CHECKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The objects under `p` that [`Hit::top_object`] picks in `scope` (isolation mode), topmost
/// first: what clicks there select, one below the other (Cmd/Ctrl-click selects behind).
pub fn objects_at(doc: &Document, p: Point, opt: HitOptions, scope: Option<NodeId>) -> Vec<NodeId> {
    let _walk = ArtWalk::open();
    let drawn = doc.with_open_fills_hidden();
    let doc: &Document = &drawn;
    let opt = HitOptions { scope: scope.or(opt.scope), ..opt };
    // Normally one hit test per *object* suffices: layers and sublayers aren't selectable,
    // while a group (including a clipping group) is selected as one object. Repeatedly
    // searching the full tree for each hit made a stack of n overlapping paths O(n^2).
    // Isolation and Edit Contents change where selection groups begin; keep the original
    // traversal for those cases rather than change their Select Behind semantics.
    // Malformed files may contain non-layer roots; let the general traversal handle them.
    if opt.scope.is_some() || doc.layers.iter().any(|l| !l.is_layer()) {
        return objects_at_repeated(doc, p, opt, scope);
    }
    let mut tops = Vec::new();
    let mut seen = HashSet::new();
    // The locks first: they copy the kept art boxes that `symbols` takes, and `symbols` keeps theirs.
    let locks = doc.locked_artboards_kept();
    let symbols = doc.kept_symbol_boxes().keeping(&locks.symbols);
    // As [`hit_test`] does: the objects hit by what they paint first, then those hit only inside
    // an unfilled closed path ([`HitOptions::unfilled_interiors`]), when the first pass passes one
    // holding `p` ([`InteriorProbe`]).
    let painted = HitOptions { unfilled_interiors: false, ..opt };
    let interiors = opt.unfilled_interiors && !opt.path_only && !opt.outline;
    let mut probe = Some(InteriorProbe::open(interiors));
    'passes: for pass in [Some(painted), interiors.then_some(opt)].into_iter().flatten() {
        if pass.unfilled_interiors && !probe.take().is_some_and(|probe| probe.seen()) {
            break;
        }
        for layer in doc.layers.iter().rev() {
            if !layer.visible || layer.locked || layer.is_template() || doc.pattern_edit.as_ref().is_some_and(|e| e.layer != layer.id) {
                continue;
            }
            if !objects_at_layer(layer, p, pass, &symbols, &mut tops, &mut seen) {
                // An envelope in Edit Contents may expose objects *within* a top-level group.
                // The repeated traversal handles that mixed hierarchy precisely. The objects found
                // so far lie above the envelope and stay first; the repeated traversal finds the
                // rest with what is left of the limit of symbol art to walk.
                tops = objects_at_repeated_after(doc, p, opt, scope, tops);
                break 'passes;
            }
        }
    }
    // The objects on a locked artboard can't be selected, as `hit_test_skipping` passes over them.
    if !locks.is_empty() {
        tops.retain(|id| !doc.node(*id).is_some_and(|n| locks.holds(n)));
    }
    tops
}

/// One traversal through a layer and its sublayers. Each selectable object's subtree is
/// inspected once (only until its first hit). `false` asks the caller to use the general
/// algorithm for an envelope whose contents are currently being edited. Symbol instances are
/// measured by their art ([`Node::geometric_bounds_with`]).
fn objects_at_layer(layer: &Node, p: Point, opt: HitOptions, symbols: &SymbolBoxes, tops: &mut Vec<NodeId>, seen: &mut HashSet<NodeId>) -> bool {
    let Some(children) = layer.children() else { return true };
    let opt = if !opt.ignore_layer_preview && previews_off(layer) { HitOptions { outline: true, ..opt } } else { opt };
    // A layer whose own geometry effects reshape its art is hit where that art is drawn, which the
    // general traversal finds ([`hit_children`]).
    if draws_art(symbols, layer, opt.outline) {
        return false;
    }
    let clip_at = layer.clipping_path_index();
    if let Some(k) = clip_at
        && let Some(clip) = children.get(k)
    {
        // As the hit test does: the clipping mask's outline first, then only inside the mask
        // ([`click_reaches_clipped`]).
        let editable = |c: &Node| opt.reaches_visible(c, true);
        if may_hit(layer, k, clip, p, opt, symbols, true)
            && clip_outline_hit(clip, p, opt, symbols, true, &editable).is_some()
            && seen.insert(clip.id)
        {
            tops.push(clip.id);
        }
        if !click_reaches_clipped(symbols.document(), clip, p, opt.outline) {
            return true;
        }
        // Then its strokes, drawn over the art.
        if may_hit(layer, k, clip, p, opt, symbols, true)
            && clip_stroke_hit(clip, p, opt, symbols, &editable, &mut |_| true).is_some()
            && seen.insert(clip.id)
        {
            tops.push(clip.id);
        }
    }
    for (i, c) in top_down(children, clip_at) {
        if !may_hit(layer, i, c, p, opt, symbols, true) || seen.contains(&c.id) {
            continue;
        }
        if c.is_layer() {
            if !objects_at_layer(c, p, opt, symbols, tops, seen) {
                return false;
            }
            continue;
        }
        // Editing an envelope selects its contents rather than the containing object. Even
        // when nested in a group, the old traversal may select both a member and the group.
        if c.is_container() {
            let mut editing = false;
            c.walk(&mut |n| editing |= edits_contents(n));
            if editing {
                return false;
            }
        }
        let skip = |id| seen.contains(&id);
        let mut chain = Vec::new();
        let hit = plain(Some(i) == clip_at, || match &c.kind {
            NodeKind::Group { .. } | NodeKind::Intertwine { .. } => hit_children(c, p, opt, symbols, &skip, &mut chain, true).is_some(),
            NodeKind::Blend { .. } => {
                let placed = moved_keys(symbols, c, opt);
                hit_children(placed.as_deref().unwrap_or(c), p, opt, symbols, &skip, &mut chain, true).is_some()
                    || hit_leaf(c, p, opt, symbols).is_some()
            }
            _ => hit_leaf(c, p, opt, symbols).is_some(),
        });
        if hit && seen.insert(c.id) {
            tops.push(c.id);
        }
    }
    true
}

/// The general selection order also handles isolation and nested Edit Contents.
fn objects_at_repeated(doc: &Document, p: Point, opt: HitOptions, scope: Option<NodeId>) -> Vec<NodeId> {
    objects_at_repeated_after(doc, p, opt, scope, vec![])
}

/// [`objects_at_repeated`] after `tops`, the topmost objects under `p` already found.
fn objects_at_repeated_after(doc: &Document, p: Point, opt: HitOptions, scope: Option<NodeId>, mut tops: Vec<NodeId>) -> Vec<NodeId> {
    // Each round leaves out the objects found so far (and everything inside them). `found` holds
    // the same ids as `tops`, which keeps their order.
    let mut found: HashSet<NodeId> = tops.iter().copied().collect();
    while let Some(top) = hit_test_skipping(doc, p, opt, &|id| found.contains(&id), true).map(|h| h.top_object(scope)) {
        if !found.insert(top) {
            break;
        }
        tops.push(top);
    }
    tops
}

/// The most hits [`leaves_at`] lists.
pub const MAX_LEAVES_AT: usize = 256;

/// Returns up to [`MAX_LEAVES_AT`] hits under `p` for Select Behind, including individual members
/// of groups and compound shapes. The single traversal keeps hits in stacking order, including
/// unfilled interiors when enabled. When a container clips or draws its art with geometry effects,
/// repeated hit tests find the remaining hits. In isolation mode (`opt.scope`), the search stays
/// inside the isolated group or object.
pub fn leaves_at(doc: &Document, p: Point, opt: HitOptions) -> Vec<Hit> {
    let _walk = ArtWalk::open();
    let drawn = doc.with_open_fills_hidden();
    let doc: &Document = &drawn;
    // A clipping mask, or a group drawn with its own geometry effects, hits by rules the single
    // traversal leaves to the hit test: the repeated hit test finds the rest, after the hits found
    // above them, which the art walked for them already counted against.
    leaves_at_once(doc, p, opt).unwrap_or_else(|above| leaves_at_repeated_after(doc, p, opt, above))
}

/// [`leaves_at`] by repeated hit tests, each passing over the objects found before it.
#[cfg(test)]
fn leaves_at_repeated(doc: &Document, p: Point, opt: HitOptions) -> Vec<Hit> {
    leaves_at_repeated_after(doc, p, opt, vec![])
}

/// [`leaves_at`] by repeated hit tests after `hits`, the topmost hits already found.
fn leaves_at_repeated_after(doc: &Document, p: Point, opt: HitOptions, mut hits: Vec<Hit>) -> Vec<Hit> {
    let mut found: HashSet<NodeId> = hits.iter().map(|h| h.leaf).collect();
    while hits.len() < MAX_LEAVES_AT
        && let Some(h) = hit_test_skipping(doc, p, opt, &|id| found.contains(&id), true)
    {
        if !found.insert(h.leaf) {
            break;
        }
        hits.push(h);
    }
    hits
}

/// Finds [`leaves_at`] hits in stacking order in one traversal of the document. Returns `Err`
/// with the hits found above the first container that clips or draws its art with its own
/// geometry effects ([`leaves_in`]).
fn leaves_at_once(doc: &Document, p: Point, opt: HitOptions) -> Result<Vec<Hit>, Vec<Hit>> {
    let finish = |mut h: Hit| {
        h.contents_of = h.ancestry.iter().rev().copied().find(|a| doc.node(*a).is_some_and(edits_contents));
        h.layers = h.ancestry.iter().take_while(|a| doc.node(**a).is_some_and(Node::is_layer)).count();
        h
    };
    let locks = doc.locked_artboards_kept();
    let on_locked = |id: NodeId| {
        !locks.is_empty() && doc.parent_of(id).and_then(|l| doc.node(l)).is_some_and(Node::is_layer) && doc.node(id).is_some_and(|n| locks.holds(n))
    };
    let symbols = doc.kept_symbol_boxes().keeping(&locks.symbols);
    let mut hits = Vec::new();
    if let Some(scope) = opt.scope
        && let Some(isolated) = doc.node(scope)
        && let Some(mut chain) = doc.ancestry(scope)
    {
        if !doc.is_editable_with(&locks, scope) {
            return Ok(hits);
        }
        // Inside a blend's key, or a blend itself, where the blend draws its keys.
        let whole = if isolated.is_container() {
            let Some(isolated) = placed_node(doc, scope) else { return Ok(hits) };
            let _art_only = LiveArtOnly::for_isolated(&isolated, opt);
            leaves_in(&isolated, p, opt, &symbols, &on_locked, &mut chain, &mut hits)
        } else {
            // A single object isolated: only it hits, among its siblings.
            chain.pop();
            let Some(parent) = chain.last().and_then(|id| placed_node(doc, *id)) else { return Ok(hits) };
            leaves_in(&parent, p, opt, &symbols, &|id| id != scope || on_locked(id), &mut chain, &mut hits)
        };
        let hits = hits.into_iter().map(finish).collect();
        return if whole { Ok(hits) } else { Err(hits) };
    }
    let mut chain = Vec::new();
    for layer in doc.layers.iter().rev() {
        if !layer.visible || layer.locked || layer.is_template() || doc.pattern_edit.as_ref().is_some_and(|e| e.layer != layer.id) {
            continue;
        }
        chain.push(layer.id);
        let opt = if !opt.ignore_layer_preview && previews_off(layer) { HitOptions { outline: true, ..opt } } else { opt };
        if !leaves_in(layer, p, opt, &symbols, &on_locked, &mut chain, &mut hits) {
            return Err(hits.into_iter().map(finish).collect());
        }
        chain.pop();
        if hits.len() >= MAX_LEAVES_AT {
            break;
        }
    }
    Ok(hits.into_iter().map(finish).collect())
}

/// Adds editable hits under `p` in `parent` in stacking order up to [`MAX_LEAVES_AT`].
/// A compound shape contributes member hits within its area, or a hit on the shape itself
/// where no member hits. Returns `false` when `parent` or a container it visits clips or draws
/// its art with its own geometry effects.
fn leaves_in(
    parent: &Node,
    p: Point,
    opt: HitOptions,
    symbols: &SymbolBoxes,
    skip: &dyn Fn(NodeId) -> bool,
    chain: &mut Vec<NodeId>,
    hits: &mut Vec<Hit>,
) -> bool {
    let Some(children) = parent.children() else { return true };
    if parent.clips() || !edits_sources(parent, opt.scope) && draws_art(symbols, parent, opt.outline) {
        return false;
    }
    let area = compound_area(symbols, parent, opt);
    if area.as_deref().is_some_and(|art| !area_hits(art, p, opt, symbols)) {
        return true;
    }
    let before = hits.len();
    for i in hit_order(parent, children, p) {
        if hits.len() >= MAX_LEAVES_AT {
            return true;
        }
        let Some(c) = children.get(i) else { continue };
        if !may_hit(parent, i, c, p, opt, symbols, true) || skip(c.id) {
            continue;
        }
        chain.push(c.id);
        let leaf = |hits: &mut Vec<Hit>, chain: &[NodeId]| {
            if let Some(kind) = hit_leaf(c, p, opt, symbols) {
                hits.push(Hit { leaf: c.id, ancestry: chain.to_vec(), kind, contents_of: None, layers: 1 });
            }
        };
        let whole = match &c.kind {
            NodeKind::Layer { preview: false, .. } if !opt.ignore_layer_preview => {
                leaves_in(c, p, HitOptions { outline: true, ..opt }, symbols, skip, chain, hits)
            }
            NodeKind::Layer { .. } | NodeKind::Group { .. } | NodeKind::Intertwine { .. } | NodeKind::Envelope { editing: true, .. } => {
                leaves_in(c, p, opt, symbols, skip, chain, hits)
            }
            // A blend's key objects first, where it draws them ([`moved_keys`]); its steps hit
            // as the blend.
            NodeKind::Blend { .. } => {
                let placed = moved_keys(symbols, c, opt);
                let whole = {
                    let _art_only = LiveArtOnly::set(opt);
                    leaves_in(placed.as_deref().unwrap_or(c), p, opt, symbols, skip, chain, hits)
                };
                if whole && hits.len() < MAX_LEAVES_AT {
                    leaf(hits, chain);
                }
                whole
            }
            _ => {
                leaf(hits, chain);
                true
            }
        };
        chain.pop();
        if !whole {
            return false;
        }
    }
    if hits.len() == before
        && hits.len() < MAX_LEAVES_AT
        && let Some(art) = area.as_deref()
        && !skip(parent.id)
        && let Some(kind) = area_fallback_hit(parent, art, p, opt, symbols, true)
    {
        hits.push(Hit { leaf: parent.id, ancestry: chain.clone(), kind, contents_of: None, layers: 1 });
    }
    true
}

/// The most objects [`locked_objects_at`] lists.
pub const MAX_LOCKED_AT: usize = 20;

/// The locked objects under `p`, topmost first, at most [`MAX_LOCKED_AT`]: each object whose own
/// lock is on and that a click at `p` would hit if it were not locked. A locked group is listed,
/// not what it holds. Hidden objects and everything on hidden, locked and template layers are left
/// out. While a pattern is edited only its tile layer is searched, and in isolation mode
/// (`opt.scope`) only what is inside the isolated group or object.
pub fn locked_objects_at(doc: &Document, p: Point, opt: HitOptions) -> Vec<NodeId> {
    let _walk = ArtWalk::open();
    let drawn = doc.with_open_fills_hidden();
    let doc: &Document = &drawn;
    let symbols = doc.kept_symbol_boxes();
    let mut out = Vec::new();
    if let Some(scope) = opt.scope
        && let Some(isolated) = doc.node(scope)
    {
        // Inside a blend's key, or a blend itself, where the blend draws its keys.
        let Some(placed) = placed_node(doc, scope) else { return out };
        if isolated.is_container() {
            let _art_only = LiveArtOnly::for_isolated(&placed, opt);
            locked_children(&placed, p, opt, &symbols, &mut out);
        } else if isolated.visible && isolated.locked && locked_hit(&placed, p, opt, &symbols) {
            out.push(isolated.id);
        }
        return out;
    }
    for layer in doc.layers.iter().rev() {
        if !layer.visible || layer.locked || layer.is_template() || doc.pattern_edit.as_ref().is_some_and(|e| e.layer != layer.id) {
            continue;
        }
        let opt = if !opt.ignore_layer_preview && previews_off(layer) { HitOptions { outline: true, ..opt } } else { opt };
        locked_children(layer, p, opt, &symbols, &mut out);
    }
    out
}

/// [`locked_objects_at`] through the children of `parent`, front first: a locked child is tested
/// whole, and an unlocked layer, group, blend or envelope in Edit Contents is searched inside.
fn locked_children(parent: &Node, p: Point, opt: HitOptions, symbols: &SymbolBoxes, out: &mut Vec<NodeId>) {
    if out.len() >= MAX_LOCKED_AT {
        return;
    }
    let Some(children) = parent.children() else { return };
    // A group, layer or live object whose own geometry effects reshape what it holds: the locked
    // objects drawn under `p` ([`drawn_hit`]).
    if !(parent.clips() && edits_inside(parent, opt.scope) || edits_sources(parent, opt.scope))
        && let Some(art) = drawn_art_near(symbols, parent, opt.outline, |b| b.inflate(opt.tol, opt.tol).contains(p))
    {
        let _off = DrawnOff::set();
        let mut list = |id: NodeId, _: HitKind| {
            if let Some(locked) = locked_member(parent, id, opt)
                && !out.contains(&locked)
            {
                out.push(locked);
            }
            out.len() >= MAX_LOCKED_AT
        };
        art.iter().rev().any(|a| art_hit(a, p, opt, symbols, &mut list));
        return;
    }
    let clip_at = parent.clipping_path_index();
    if let Some(k) = clip_at
        && !edits_inside(parent, opt.scope)
        && let Some(clip) = children.get(k).filter(|clip| !click_reaches_clipped(symbols.document(), clip, p, opt.outline))
    {
        if may_hit(parent, k, clip, p, opt, symbols, false) {
            locked_clip_hits(parent, clip, p, opt, symbols, out);
        }
        return;
    }
    if compound_area(symbols, parent, opt).as_deref().is_some_and(|art| !area_hits(art, p, opt, symbols)) {
        return;
    }
    // A locked clipping path where its strokes are drawn over the art it clips.
    let shown = |c: &Node| opt.reaches_visible(c, false);
    let clip_first = clip_at.filter(|&k| {
        children.get(k).is_some_and(|c| {
            c.locked && may_hit(parent, k, c, p, opt, symbols, false) && clip_stroke_hit(c, p, opt, symbols, &shown, &mut |_| true).is_some()
        })
    });
    if let Some(clip) = clip_first.and_then(|k| children.get(k)) {
        out.push(clip.id);
    }
    for i in hit_order(parent, children, p).filter(|i| clip_first != Some(*i)) {
        if out.len() >= MAX_LOCKED_AT {
            return;
        }
        let Some(c) = children.get(i) else { continue };
        if !may_hit(parent, i, c, p, opt, symbols, false) || c.is_layer() && (c.locked || c.is_template()) {
            continue;
        }
        if c.locked {
            if plain(Some(i) == clip_at, || locked_hit(c, p, opt, symbols)) {
                out.push(c.id);
            }
            continue;
        }
        match &c.kind {
            NodeKind::Layer { preview: false, .. } if !opt.ignore_layer_preview => {
                locked_children(c, p, HitOptions { outline: true, ..opt }, symbols, out)
            }
            NodeKind::Blend { .. } => {
                let _art_only = LiveArtOnly::set(opt);
                locked_children(moved_keys(symbols, c, opt).as_deref().unwrap_or(c), p, opt, symbols, out);
            }
            NodeKind::Layer { .. } | NodeKind::Group { .. } | NodeKind::Intertwine { .. } | NodeKind::Envelope { editing: true, .. } => {
                locked_children(c, p, opt, symbols, out)
            }
            _ => {}
        }
    }
}

/// List locked hits outside the clipping region, starting with paint and then type paths.
fn locked_clip_hits(parent: &Node, clip: &Node, p: Point, opt: HitOptions, symbols: &SymbolBoxes, out: &mut Vec<NodeId>) {
    let shown = |c: &Node| opt.reaches_visible(c, false);
    let mut list = |id, _| {
        if let Some(locked) = locked_member(parent, id, opt)
            && !out.contains(&locked)
        {
            out.push(locked);
        }
        out.len() >= MAX_LOCKED_AT
    };
    if clip_background_hit(clip, p, opt, symbols, false, &shown, &mut list).is_none() {
        let _ = type_in_clip(clip, &shown, &mut |n, t| (on_type_path(n, t, p, opt.tol) && list(n.id, HitKind::Outline)).then_some(HitKind::Outline));
    }
}

/// Would a click at `p` hit the locked object `n` if it were not locked?
fn locked_hit(n: &Node, p: Point, opt: HitOptions, symbols: &SymbolBoxes) -> bool {
    object_hit(n, p, opt, symbols, false)
}

/// Would a click at `p` hit the object `n`, wherever it is? A container is hit by its contents as
/// [`hit_test`] tries them (its own clipping mask, and with `editable_only` none of its hidden,
/// locked or template contents).
fn object_hit(n: &Node, p: Point, opt: HitOptions, symbols: &SymbolBoxes, editable_only: bool) -> bool {
    let inside = |n: &Node| hit_children(n, p, opt, symbols, &|_| false, &mut Vec::new(), editable_only).is_some();
    match &n.kind {
        NodeKind::Group { .. } | NodeKind::Intertwine { .. } | NodeKind::Envelope { editing: true, .. } => inside(n),
        NodeKind::Blend { .. } => {
            let key_hit = {
                let _art_only = LiveArtOnly::set(opt);
                inside(moved_keys(symbols, n, opt).as_deref().unwrap_or(n))
            };
            key_hit || hit_leaf(n, p, opt, symbols).is_some()
        }
        _ => hit_leaf(n, p, opt, symbols).is_some(),
    }
}

/// How many blends with their keys placed [`placed_keys`] keeps on each thread: the pointer
/// moving over a blend tests its keys again and again.
const PLACED_KEPT: usize = 4;

/// A blend with its keys where it draws them ([`placed_blend`]).
struct PlacedBlend {
    /// The blend with its keys placed, `None` when no key moves.
    node: Option<Rc<Node>>,
    /// The transform of each key from where it is stored to where it is drawn, in key order.
    transforms: Vec<craft_geom::Affine>,
}

// Not carried: a cache, which costs only time where it is empty.
thread_local! {
    /// The blends [`placed_blend`] keeps, the latest first: each as stored, with its placed keys
    /// and transforms and the size the entry counts against [`LIVE_KEPT_SIZE`].
    static PLACED: RefCell<Vec<(Node, Rc<PlacedBlend>, usize)>> = const { RefCell::new(Vec::new()) };
}

/// Blend `n` with its keys where it draws them, for testing clicks on the keys: a stored spine,
/// or Align to Path, moves and turns each key from where it is stored
/// ([`crate::blend::blend_key_transforms`], as [`crate::blend::blend_expand`] places them). The
/// keys keep their ids, so Direct and Group Selection still pick them. `None` when no key moves,
/// and for objects other than blends. Test the blend's own art (`hit_leaf`) on `n`, not on this
/// copy. The placement is kept as `placed_blend` says. A copy's keys are placed already: do not
/// place them again.
pub fn placed_keys(n: &Node) -> Option<Rc<Node>> {
    placed_blend(n)?.node.clone()
}

/// Blend `n` with its keys placed and the transform of each key ([`PlacedBlend`]): `None` for
/// objects other than blends and for a blend with neither a spine nor Align to Path, whose keys
/// stay where they are stored. The last [`PLACED_KEPT`] blends placed are kept until they change,
/// as long as they and their placed copies add up to [`LIVE_KEPT_SIZE`] at most ([`art_size`]).
fn placed_blend(n: &Node) -> Option<Rc<PlacedBlend>> {
    let NodeKind::Blend { children, spec } = &n.kind else { return None };
    if !places_keys(n) {
        return None;
    }
    let kept = PLACED.with_borrow_mut(|kept| {
        let i = kept.iter().position(|(stored, ..)| stored == n)?;
        let e = kept.remove(i);
        let placed = e.1.clone();
        kept.insert(0, e);
        Some(placed)
    });
    if let Some(placed) = kept {
        return Some(placed);
    }
    let transforms = crate::blend::blend_key_transforms(children, spec);
    let placed = (!transforms.iter().all(|m| *m == craft_geom::Affine::IDENTITY)).then(|| {
        let mut placed = n.clone();
        if let NodeKind::Blend { children, spec } = &mut placed.kind {
            if spec.turns_steps() {
                spec.stored_keys.clone_from(children);
            }
            for (key, &m) in children.iter_mut().zip(&transforms) {
                if m != craft_geom::Affine::IDENTITY {
                    Arc::make_mut(key).transform(m, false);
                }
            }
        }
        Rc::new(placed)
    });
    let placed = Rc::new(PlacedBlend { node: placed, transforms });
    // The blend as stored and its placed copy, keys and spine.
    let size = art_size(std::slice::from_ref(n)).saturating_mul(2);
    if size <= LIVE_KEPT_SIZE {
        PLACED.with_borrow_mut(|kept| {
            while kept.len() >= PLACED_KEPT || kept.iter().map(|e| e.2).sum::<usize>().saturating_add(size) > LIVE_KEPT_SIZE {
                kept.pop();
            }
            kept.insert(0, (n.clone(), placed.clone(), size));
        });
    }
    Some(placed)
}

/// `nodes`, an object's ancestry with the outermost first, with each node inside a blend's key
/// where the blend draws it. Each blend carries the placement of its own keys separately.
fn placed_chain<'a>(nodes: &[&'a Node]) -> Vec<(Cow<'a, Node>, Option<Rc<PlacedBlend>>)> {
    let child = |parent: &Node, n: &'a Node| -> Cow<'a, Node> {
        parent.children().and_then(|c| c.iter().find(|c| c.id == n.id)).map_or(Cow::Borrowed(n), |c| Cow::Owned((**c).clone()))
    };
    let mut out: Vec<(Cow<'a, Node>, Option<Rc<PlacedBlend>>)> = Vec::with_capacity(nodes.len());
    for n in nodes {
        let parent = out.last();
        let blend = parent.and_then(|(_, placement)| placement.as_ref()).and_then(|placement| placement.node.as_deref());
        let here = match (blend, parent) {
            (Some(parent), _) => child(parent, n),
            (None, Some((Cow::Owned(parent), _))) => child(parent, n),
            _ => Cow::Borrowed(*n),
        };
        let placement = placed_blend(&here);
        out.push((here, placement));
    }
    out
}

/// Object `id` of `doc` where it is drawn inside a blend's key, with its own keys placed when it
/// is a blend ([`placed_keys`], [`placed_chain`]): where a hit test that starts at it, as in
/// isolation mode, looks for what it holds. `None` for an id `doc` does not hold.
fn placed_node(doc: &Document, id: NodeId) -> Option<Cow<'_, Node>> {
    let nodes = doc.ancestry(id)?.iter().map(|a| doc.node(*a)).collect::<Option<Vec<&Node>>>()?;
    let (last, placement) = placed_chain(&nodes).pop()?;
    let placed = placement.as_ref().and_then(|placement| placement.node.as_deref());
    Some(placed.map_or(last, |placed| Cow::Owned(placed.clone())))
}

/// The transform of a key in the blend's current placement.
fn placed_key_transform(blend: &Node, placement: &PlacedBlend, key: NodeId) -> Option<craft_geom::Affine> {
    let NodeKind::Blend { children, .. } = &blend.kind else { return None };
    let index = children.iter().position(|c| c.id == key)?;
    placement.transforms.get(index).copied()
}

/// The transform from the stored coordinates of object `id` in `doc` to its drawn position
/// after blend key placement. Returns the identity for a missing object or one unaffected by
/// blend placement. A nested blend places its keys from where the outer blend draws them.
pub fn drawn_transform(doc: &Document, id: NodeId) -> craft_geom::Affine {
    lineage(doc, id).map_or(craft_geom::Affine::IDENTITY, |nodes| lineage_transform(&nodes))
}

/// [`drawn_transform`] of the last of `nodes`, an object and the containers that hold it, outermost
/// first. For an object in the art of an opacity mask they start at the art, and the transform is
/// the one inside it.
pub fn lineage_transform(nodes: &[&Node]) -> craft_geom::Affine {
    if !nodes.iter().any(|n| places_keys(n)) {
        return craft_geom::Affine::IDENTITY;
    }
    chain_transform(&placed_chain(nodes))
}

/// The transform from where the last object of a [`placed_chain`] is stored to where it is drawn.
fn chain_transform(placed: &[(Cow<'_, Node>, Option<Rc<PlacedBlend>>)]) -> craft_geom::Affine {
    let mut m = craft_geom::Affine::IDENTITY;
    for pair in placed.windows(2) {
        let [(outer, placement), (key, _)] = pair else { continue };
        if let Some(placement) = placement
            && let Some(t) = placed_key_transform(outer, placement, key.id)
        {
            m = t * m;
        }
    }
    m
}

/// [`drawn_transform`] of each key of blend `id` in `doc`, with the key's id, from one placement
/// of the blend for all of them. Empty for a missing object and for objects other than blends.
pub fn drawn_key_transforms(doc: &Document, id: NodeId) -> Vec<(NodeId, craft_geom::Affine)> {
    let Some(nodes) = lineage(doc, id) else { return vec![] };
    let mut placed = placed_chain(&nodes);
    let outer = chain_transform(&placed);
    let Some((blend, placement)) = placed.pop() else { return vec![] };
    let NodeKind::Blend { children, .. } = &blend.kind else { return vec![] };
    let turn = |i: usize| placement.as_ref().and_then(|p| p.transforms.get(i).copied()).unwrap_or(craft_geom::Affine::IDENTITY);
    children.iter().enumerate().map(|(i, key)| (key.id, turn(i) * outer)).collect()
}

/// Gives `f` the objects of `doc` that `reads` accepts as stored, depth first in paint order: each
/// as stored, then where the blends that hold it draw it, with the transform between the two
/// ([`drawn_transform`]). A blend comes with its own keys as stored; they follow it where it draws
/// them. With `scope` (isolation mode) only that object and what it holds are visited, and none when
/// `doc` does not hold it. A Shaper Group's original shapes, its first child, are left out unless
/// `scope` is that child or inside it. A walk places each blend once, and only when it holds an
/// object `reads` accepts, so it costs less than [`drawn_object`] for each of many objects.
pub fn walk_drawn<'a>(
    doc: &'a Document,
    scope: Option<NodeId>,
    reads: impl Fn(&Node) -> bool,
    mut f: impl FnMut(&'a Node, &Node, craft_geom::Affine),
) {
    fn shown(n: &Node) -> impl Iterator<Item = &Arc<Node>> {
        n.children().into_iter().flatten().skip(usize::from(n.extras().shaper.is_some()))
    }
    fn holds(n: &Node, reads: &impl Fn(&Node) -> bool) -> bool {
        shown(n).any(|c| reads(c) || holds(c, reads))
    }
    fn walk<'a>(
        n: &'a Node,
        drawn: &Node,
        m: craft_geom::Affine,
        reads: &impl Fn(&Node) -> bool,
        f: &mut impl FnMut(&'a Node, &Node, craft_geom::Affine),
    ) {
        if reads(n) {
            f(n, drawn, m);
        }
        if places_keys(n) && !holds(n, reads) {
            return;
        }
        let placement = placed_blend(drawn);
        let placed = placement.as_ref().and_then(|placement| placement.node.as_deref()).unwrap_or(drawn);
        for (i, (child, here)) in shown(n).zip(shown(placed)).enumerate() {
            let turn = placement.as_ref().and_then(|placement| placement.transforms.get(i));
            walk(child, here, turn.map_or(m, |t| *t * m), reads, f);
        }
    }
    let Some(id) = scope else {
        for l in &doc.layers {
            walk(l, l, craft_geom::Affine::IDENTITY, &reads, &mut f);
        }
        return;
    };
    let Some(nodes) = lineage(doc, id) else { return };
    let Some((node, holders)) = nodes.split_last() else { return };
    if !holders.iter().any(|n| places_keys(n)) {
        walk(node, node, craft_geom::Affine::IDENTITY, &reads, &mut f);
    } else if reads(node) || holds(node, &reads) {
        let placed = placed_chain(&nodes);
        if let Some((here, _)) = placed.last() {
            walk(node, here, chain_transform(&placed), &reads, &mut f);
        }
    }
}

/// [`compound_part_at`] for object `id` of `doc` hit at `p` where it is drawn: inside a blend's
/// key that the blend moves, `p` is taken back to where the key is stored first
/// ([`drawn_transform`]). Returns `None` if `id` does not name a compound path or no part is under `p`.
pub fn compound_part_hit(doc: &Document, id: NodeId, p: Point, tol: f64) -> Option<NodeId> {
    let n = doc.node(id)?;
    if !matches!(n.kind, NodeKind::Compound { .. }) {
        return None;
    }
    let m = drawn_transform(doc, id);
    let p = if m == craft_geom::Affine::IDENTITY { p } else { m.inverse() * p };
    compound_part_at(n, p, tol)
}

/// [`hit_test`] passing over the nodes `skip` names (and their contents), and with
/// `editable_only` over the objects of layers and sublayers on a locked artboard, and over all of
/// an isolated group on one ([`crate::LockedArtboards::holds`]). Symbol instances are measured by their art
/// ([`Node::geometric_bounds_with`]), and are also hit outside that box where their art paints.
/// With [`HitOptions::unfilled_interiors`], a second walk looks inside the unfilled closed paths
/// only when the first, without it, hits nothing and passes an unfilled closed path holding `p`
/// ([`InteriorProbe`]).
fn hit_test_skipping(doc: &Document, p: Point, opt: HitOptions, skip: &dyn Fn(NodeId) -> bool, editable_only: bool) -> Option<Hit> {
    hit_test_skipping_with_unfilled_interior_origin(doc, p, opt, skip, editable_only).0
}

/// The hit and whether it came from the optional interior-only pass. Keeping both passes here
/// preserves `InteriorProbe`'s bounded discovery walk and avoids repeating a full hit test.
fn hit_test_skipping_with_unfilled_interior_origin(
    doc: &Document,
    p: Point,
    opt: HitOptions,
    skip: &dyn Fn(NodeId) -> bool,
    editable_only: bool,
) -> (Option<Hit>, bool) {
    let drawn = doc.with_open_fills_hidden();
    let doc: &Document = &drawn;
    let (painted, passed_interior) = hit_test_walk_noting_interiors(doc, p, opt, skip, editable_only);
    if !passed_interior {
        return (painted, false);
    }
    let interior = hit_test_walk(doc, p, opt, skip, editable_only);
    let found_interior = interior.is_some();
    (interior, found_interior)
}

/// The walk of [`hit_test_skipping`] that does not look inside unfilled closed paths, and whether it
/// hit nothing but passed one holding `p` that `opt` would hit inside ([`InteriorProbe`]).
fn hit_test_walk_noting_interiors(
    doc: &Document,
    p: Point,
    opt: HitOptions,
    skip: &dyn Fn(NodeId) -> bool,
    editable_only: bool,
) -> (Option<Hit>, bool) {
    let wanted = opt.unfilled_interiors && !opt.path_only && !opt.outline;
    let probe = InteriorProbe::open(wanted);
    let painted = hit_test_walk(doc, p, HitOptions { unfilled_interiors: false, ..opt }, skip, editable_only);
    let passed_interior = wanted && painted.is_none() && probe.seen();
    (painted, passed_interior)
}

/// One walk of [`hit_test_skipping`], with `opt` as given.
fn hit_test_walk(doc: &Document, p: Point, opt: HitOptions, skip: &dyn Fn(NodeId) -> bool, editable_only: bool) -> Option<Hit> {
    let _walk = ArtWalk::open();
    let drawn = doc.with_open_fills_hidden();
    let doc: &Document = &drawn;
    let finish = |mut h: Hit| {
        h.contents_of = h.ancestry.iter().rev().copied().find(|a| doc.node(*a).is_some_and(edits_contents));
        h.layers = h.ancestry.iter().take_while(|a| doc.node(**a).is_some_and(Node::is_layer)).count();
        h
    };
    let locks = doc.locked_artboards_kept();
    let on_locked = |id: NodeId| {
        editable_only
            && !locks.is_empty()
            && doc.parent_of(id).and_then(|l| doc.node(l)).is_some_and(Node::is_layer)
            && doc.node(id).is_some_and(|n| locks.holds(n))
    };
    let skip = &|id| skip(id) || on_locked(id);
    // `locks` copies the kept art boxes that `symbols` takes, and `symbols` keeps theirs.
    let symbols = doc.kept_symbol_boxes().keeping(&locks.symbols);
    // Isolation mode: only what is inside the isolated container hits. The art around it is
    // locked, and clicks pass through it (#833).
    if editable_only
        && let Some(scope) = opt.scope
        && let Some(isolated) = doc.node(scope)
        && let Some(mut chain) = doc.ancestry(scope)
    {
        // Isolated before its artboard, or its layer or a group around it, was locked or hidden:
        // nothing in it hits (#5309).
        if !doc.is_editable_with(&locks, scope) {
            return None;
        }
        // Inside a blend's key, or a blend itself, where the blend draws its keys.
        if isolated.is_container() {
            let isolated = placed_node(doc, scope)?;
            let _art_only = LiveArtOnly::for_isolated(&isolated, opt);
            return hit_children(&isolated, p, opt, &symbols, skip, &mut chain, editable_only).map(finish);
        }
        // A single object isolated (a path, an image…): only it hits, among its siblings.
        chain.pop();
        let parent = placed_node(doc, *chain.last()?)?;
        return hit_children(&parent, p, opt, &symbols, &|id| id != scope || skip(id), &mut chain, editable_only).map(finish);
    }
    let mut chain = Vec::new();
    for layer in doc.layers.iter().rev() {
        if !opt.reaches_visible(layer, editable_only) {
            continue;
        }
        // Pattern editing mode: only the tile art is editable.
        if editable_only && doc.pattern_edit.as_ref().is_some_and(|e| e.layer != layer.id) {
            continue;
        }
        chain.push(layer.id);
        let opt = opt.inside(layer);
        if let Some(h) = hit_children(layer, p, opt, &symbols, skip, &mut chain, editable_only) {
            return Some(finish(h));
        }
        chain.pop();
    }
    None
}

/// Is `n` an envelope whose contents are being edited (they hit, not the envelope)?
fn edits_contents(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Envelope { editing: true, .. })
}

// Not carried: a hit test sets them and reads them, on one thread.
thread_local! {
    /// Whether the art being tested keeps its masks in Outline view ([`MasksKept`]).
    static MASKS_KEPT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static TEMPLATE_MASKS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The live text ids of each source whose evaluated art is being tested in Outline view.
    static OUTLINE_TYPE_IDS: RefCell<Vec<HashSet<NodeId>>> = const { RefCell::new(Vec::new()) };
}

/// Keeps a source's live text ids in scope while its evaluated art is tested.
struct OutlineTypeIds;

impl OutlineTypeIds {
    fn enter(source: &Node, symbols: &SymbolBoxes) -> Self {
        let mut live = HashSet::new();
        let mut outlined_in_symbols = HashSet::new();
        let mut seen = HashSet::new();
        let mut pending: Vec<(&[Arc<Node>], bool)> = Vec::new();
        // A root instance's definition is the source itself; only instances
        // encountered inside that source introduce a foreign symbol.
        let mut n = source;
        if let NodeKind::SymbolInstance { symbol, .. } = &source.kind
            && let Some(s) = symbols.symbol(symbol)
        {
            if !ArtWalk::take(1) {
                OUTLINE_TYPE_IDS.with_borrow_mut(|stack| stack.push(live));
                return Self;
            }
            seen.insert(s.name.as_str());
            n = &s.art;
        }
        let mut in_symbol = false;
        loop {
            if !ArtWalk::take(1) {
                break;
            }
            match &n.kind {
                NodeKind::Text(_) => {
                    live.insert(n.id);
                }
                NodeKind::SymbolInstance { symbol, .. } => {
                    if let Some(s) = symbols.symbol(symbol)
                        && seen.insert(s.name.as_str())
                    {
                        pending.push((std::slice::from_ref(&s.art), true));
                    }
                }
                _ => {
                    if in_symbol && n.extras().type_outlines {
                        outlined_in_symbols.insert(n.id);
                    }
                    if let Some(children) = n.children() {
                        pending.push((children, in_symbol));
                    }
                }
            }
            // Keep the pending siblings on the heap as symbol definitions can form long chains.
            let Some((next, rest, inside)) =
                std::iter::from_fn(|| pending.pop()).find_map(|(nodes, inside)| nodes.split_first().map(|(next, rest)| (next, rest, inside)))
            else {
                break;
            };
            if !rest.is_empty() {
                pending.push((rest, inside));
            }
            (n, in_symbol) = (next, inside);
        }
        // Match the renderer's fallback for converted type in nested symbols.
        // Converted groups in the source itself carry their mark through evaluation.
        live.retain(|id| !outlined_in_symbols.contains(id));
        OUTLINE_TYPE_IDS.with_borrow_mut(|stack| stack.push(live));
        Self
    }
}

impl Drop for OutlineTypeIds {
    fn drop(&mut self) {
        OUTLINE_TYPE_IDS.with_borrow_mut(|stack| {
            stack.pop();
        });
    }
}

/// While a guard lives, the art being tested keeps its masks in Outline view, as the canvas draws
/// it there: a template layer, which Outline view draws in Preview, and the glyph outlines of live
/// type, whose color glyphs still clip their filled layers by their clip boxes.
struct MasksKept {
    was: bool,
    template: bool,
}

impl MasksKept {
    /// Inherit glyph retention and update the template state for this node.
    fn enter(n: &Node, ignore_layer_preview: bool) -> Self {
        let template = TEMPLATE_MASKS.get();
        if n.is_template() {
            TEMPLATE_MASKS.set(true);
        } else if !ignore_layer_preview && previews_off(n) {
            TEMPLATE_MASKS.set(false);
        }
        let was = MASKS_KEPT.get();
        if keeps_masks(n) {
            MASKS_KEPT.set(true);
        }
        Self { was, template }
    }

    /// No mask is kept, as in a layer whose Preview is off.
    fn none() -> Self {
        Self { was: MASKS_KEPT.replace(false), template: TEMPLATE_MASKS.replace(false) }
    }
}

impl Drop for MasksKept {
    fn drop(&mut self) {
        MASKS_KEPT.set(self.was);
        TEMPLATE_MASKS.set(self.template);
    }
}

// Restore the nested state from the innermost node outward.
struct MaskChain(Vec<MasksKept>);

impl Drop for MaskChain {
    fn drop(&mut self) {
        while self.0.pop().is_some() {}
    }
}

/// Does `n` retain live glyph masks in Outline view? A group of
/// live type's glyph outlines in evaluated art (marked as type's outlines, not as converted type,
/// and sharing its id with live text in the source).
fn keeps_masks(n: &Node) -> bool {
    if n.is_layer() {
        return false;
    }
    let extras = n.extras();
    extras.type_outlines && !extras.converted_type && OUTLINE_TYPE_IDS.with_borrow(|stack| stack.iter().any(|ids| ids.contains(&n.id)))
}

/// Can a click at `p` reach the art clipped by `clip`, the clipping path of a clip group or of a
/// layer with a clipping mask in `doc`? Outline view (`outline`) draws that art whole, outside the clipping
/// path too, so a click reaches it anywhere there, except where the art keeps its masks
/// ([`MasksKept`]). Elsewhere only inside the clipping path ([`clip_contains`]).
fn click_reaches_clipped(doc: &Document, clip: &Node, p: Point, outline: bool) -> bool {
    outline && !(MASKS_KEPT.get() || TEMPLATE_MASKS.get()) || clip_contains(doc, clip, p, mask_outline(outline))
}

/// Does a clipping path in art tested in outline (`outline`) clip by its plain shapes, without its
/// live effects? Not in a template layer, which Outline view draws in Preview.
fn mask_outline(outline: bool) -> bool {
    outline && !TEMPLATE_MASKS.get()
}

/// Is `p` inside the computed clipping region ([`shown_region`]), or the area of the plain shapes?
/// Outline mode ignores live effects and uses the plain shapes ([`clip_plain_area`]).
fn clip_contains(doc: &Document, clip: &Node, p: Point, outline: bool) -> bool {
    PreparedClip::in_document(doc, clip, outline).contains(p)
}

/// A clipping region prepared once for several candidate points: a computed region, or the
/// area of the plain shapes.
pub(crate) struct PreparedClip {
    area: ClipArea<PreparedClipPart>,
}

/// Filled shapes of a clipping region, which count together: a place in any of them is inside.
struct PreparedClipPart {
    regions: Vec<(BezPath, FillRule)>,
    boundaries: std::sync::OnceLock<Vec<ClipBoundary>>,
}

/// One filled area of a clipping region by its boundary.
struct ClipBoundary {
    rule: FillRule,
    /// The segments of its contours, open ones closed as the fill closes them, each with the box round its
    /// control points.
    segments: Vec<(Rect, PathSeg)>,
    /// The box round all of them; None without any.
    bounds: Option<Rect>,
    /// Level bands of equal height over `bounds`, the topmost first, each with the segments that reach
    /// within [`Self::NEAR`] of it, so that a mask with many segments is not searched whole.
    bands: Vec<Vec<usize>>,
    /// The segments that reach more than [`Self::FEW`] bands, which are in none of them.
    tall: Vec<usize>,
}

impl ClipBoundary {
    /// Wider than what [`point_on_effective_boundary`] looks at round a point.
    const NEAR: f64 = 0.1;

    /// How many bands are searched one by one at most.
    const FEW: usize = 8;

    fn new(path: &BezPath, rule: FillRule) -> Self {
        let segments: Vec<_> = close_open_subpaths(path).segments().map(|seg| (control_box(&seg), seg)).collect();
        let bounds = segments.iter().map(|(b, _)| *b).reduce(|a, b| a.union(b));
        let bands = vec![vec![]; (segments.len() / 8).clamp(1, 256)];
        let mut boundary = Self { rule, segments, bounds, bands, tall: vec![] };
        for i in 0..boundary.segments.len() {
            let b = boundary.segments[i].0;
            let over = boundary.bands_over(b.y0 - Self::NEAR, b.y1 + Self::NEAR);
            if over.end() - over.start() >= Self::FEW {
                boundary.tall.push(i);
            } else {
                over.for_each(|band| boundary.bands[band].push(i));
            }
        }
        boundary
    }

    /// The bands between the levels `from` and `to`, the nearest band for a level outside all of them.
    fn bands_over(&self, from: f64, to: f64) -> std::ops::RangeInclusive<usize> {
        let (top, height) = self.bounds.map_or((0.0, 0.0), |b| (b.y0, b.height()));
        let last = self.bands.len() - 1;
        let band = |y: f64| (((y - top) / height * self.bands.len() as f64) as usize).min(last);
        band(from)..=band(to)
    }

    /// The segments whose boxes meet `r`, in order along the boundary.
    fn segments_in(&self, r: Rect) -> impl Iterator<Item = &PathSeg> {
        let over = self.bands_over(r.y0, r.y1);
        let meets = |i: &usize| boxes_meet(self.segments[*i].0, r);
        let mut near: Vec<usize> = if over.end() - over.start() >= Self::FEW {
            (0..self.segments.len()).filter(meets).collect()
        } else {
            self.bands[over].iter().flatten().chain(&self.tall).copied().filter(meets).collect()
        };
        near.sort_unstable();
        near.dedup();
        near.into_iter().map(|i| &self.segments[i].1)
    }

    /// Uses the same winding as fill containment on the closed path.
    fn fills(&self, p: Point) -> bool {
        let Some(bounds) = self.bounds else { return false };
        // Allow for rounding when kurbo splits a segment at its extrema.
        let pad = 32.0 * f64::EPSILON * bounds.y0.abs().max(bounds.y1.abs()).max(p.y.abs());
        let level = Rect::new(bounds.x0, p.y - pad, bounds.x1, p.y + pad);
        let winding = BezPath::from_path_segments(self.segments_in(level).copied()).winding(p);
        match self.rule {
            FillRule::NonZero => winding != 0,
            FillRule::EvenOdd => winding % 2 != 0,
        }
    }

    /// Is `p` in the filled area ([`fill_contains`]) or on its effective boundary
    /// ([`point_on_effective_boundary`])? Only the segments level with `p` and not right of it are measured:
    /// no other one winds round `p` or passes through it.
    fn shows(&self, p: Point) -> bool {
        let near = |b: Rect| b.inflate(Self::NEAR, Self::NEAR);
        let Some(bounds) = self.bounds.map(near).filter(|b| b.contains(p)) else { return false };
        let level: Vec<PathSeg> = self.segments_in(near(Rect::new(bounds.x0, p.y, p.x, p.y))).copied().collect();
        let winding: i32 = level.iter().map(|seg| exact_segment_winding(*seg, p)).sum();
        let filled = match self.rule {
            FillRule::NonZero => winding != 0,
            FillRule::EvenOdd => winding % 2 != 0,
        };
        filled || point_on_effective_boundary(self.rule, &level, p)
    }
}

impl PreparedClip {
    /// `clip` outside a document uses its registered region in Preview and falls back to plain shapes.
    pub(crate) fn new(clip: &Node, outline: bool) -> Self {
        Self::of_region(clip, (!outline).then(|| clip_region(clip)).flatten())
    }

    /// `clip` as `doc` draws it, its type counting by its letters ([`shown_region`]), or by its plain
    /// shapes with `outline`.
    fn in_document(doc: &Document, clip: &Node, outline: bool) -> Self {
        Self::of_region(clip, (!outline).then(|| shown_region(doc, clip)).flatten())
    }

    /// [`Self::new`] with type clipping by the region `outlines` gives after its inline bounds are
    /// resolved, or by its plain shapes in Outline view.
    fn by_type_outlines(doc: &Document, clip: &Arc<Node>, outline: bool, outlines: TypeRegion) -> Self {
        if outline {
            return Self::of_region(clip, None);
        }
        let resolved = doc.inline_resolved_art(clip);
        let clip = resolved.as_deref().unwrap_or(clip);
        Self::of_region(clip, clip_region(clip).or_else(|| type_region(clip, outlines)))
    }

    /// [`Self::by_type_outlines`] with the region and the document of `types`, or [`Self::new`] without.
    pub(crate) fn with_types(clip: &Arc<Node>, outline: bool, types: Option<TypeSource>) -> Self {
        match types {
            Some((doc, outlines)) => Self::by_type_outlines(doc, clip, outline, outlines),
            None => Self::new(clip, outline),
        }
    }

    /// The computed `region` of `clip`, or without one the area of its plain shapes.
    fn of_region(clip: &Node, region: Option<Rc<Option<(BezPath, FillRule)>>>) -> Self {
        #[cfg(test)]
        CLIP_WORK.with(|c| {
            let (prepared, tested) = c.get();
            c.set((prepared + 1, tested));
        });
        let area = match region {
            Some(region) => ClipArea::Shapes(region.as_ref().as_slice().to_vec()),
            None => clip_plain_area(clip),
        };
        Self { area: area.map(&mut |regions| PreparedClipPart { regions, boundaries: Default::default() }) }
    }

    pub(crate) fn contains(&self, p: Point) -> bool {
        #[cfg(test)]
        Self::count_tested();
        self.area.holds(&|part| part.contains(p))
    }

    #[cfg(test)]
    fn count_tested() {
        CLIP_WORK.with(|c| {
            let (prepared, tested) = c.get();
            c.set((prepared, tested + 1));
        });
    }

    /// Include effective fill boundaries for anchor visibility, without the picking tolerance.
    /// Canceled contours and degenerate paths expose no anchors. Close open subpaths just as
    /// fill containment does, and prepare the boundary geometry once for all candidates. Every
    /// member of an overlap must contain the point inclusively; an empty clip contains nothing.
    pub(crate) fn contains_inclusive(&self, p: Point) -> bool {
        #[cfg(test)]
        Self::count_tested();
        self.area.holds(&|part| part.contains_inclusive(p))
    }

    /// Does the box round what this shows meet `r`?
    fn may_show(&self, r: Rect) -> bool {
        self.area.holds(&|part| part.may_show(r))
    }

    /// The stretches of `seg` that lie in this clipping region, as [`PreparedClipPart::visible_ranges`]
    /// gives them.
    fn visible_ranges(&self, seg: &PathSeg, include_boundary: bool) -> Vec<(f64, f64)> {
        fn of(area: &ClipArea<PreparedClipPart>, seg: &PathSeg, include_boundary: bool) -> Vec<(f64, f64)> {
            match area {
                ClipArea::Shapes(part) => part.visible_ranges(seg, include_boundary),
                ClipArea::Union(areas) => joined_ranges(areas.iter().flat_map(|area| of(area, seg, include_boundary)).collect(), PARAM_TIE),
                ClipArea::Overlap(areas) => {
                    let Some((first, others)) = areas.split_first() else { return vec![] };
                    let mut shown = of(first, seg, include_boundary);
                    for area in others {
                        if shown.is_empty() {
                            break;
                        }
                        shown = overlaps(&shown, &of(area, seg, include_boundary));
                    }
                    shown
                }
            }
        }
        of(&self.area, seg, include_boundary)
    }
}

/// The union of `ranges`, ascending and apart from each other. Ranges no further apart than `gap` are
/// one.
fn joined_ranges(mut ranges: Vec<(f64, f64)>, gap: f64) -> Vec<(f64, f64)> {
    ranges.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut joined: Vec<(f64, f64)> = vec![];
    for (a, b) in ranges {
        match joined.last_mut().filter(|last| a <= last.1 + gap) {
            Some(last) => last.1 = last.1.max(b),
            None => joined.push((a, b)),
        }
    }
    joined
}

impl PreparedClipPart {
    fn contains(&self, p: Point) -> bool {
        self.regions.iter().any(|(bp, rule)| fill_contains(bp, *rule, p))
    }

    fn contains_inclusive(&self, p: Point) -> bool {
        self.boundaries().iter().any(|boundary| boundary.shows(p))
    }

    /// The filled areas by their boundaries, in their order.
    fn boundaries(&self) -> &[ClipBoundary] {
        self.boundaries.get_or_init(|| self.regions.iter().map(|(path, rule)| ClipBoundary::new(path, *rule)).collect())
    }

    /// Does the box round any of the filled areas meet `r`?
    fn may_show(&self, r: Rect) -> bool {
        self.boundaries().iter().filter_map(|b| b.bounds).any(|b| boxes_meet(b, r))
    }

    /// The ranges of `seg` in the filled areas, including their effective boundaries when
    /// `include_boundary` is true.
    fn visible_ranges(&self, seg: &PathSeg, include_boundary: bool) -> Vec<(f64, f64)> {
        let reach = control_box(seg).inflate(1e-6, 1e-6);
        let mut shown: Vec<(f64, f64)> = vec![];
        for boundary in self.boundaries() {
            if !boundary.bounds.is_some_and(|b| boxes_meet(b, reach)) {
                continue;
            }
            let mut at = vec![0.0, 1.0];
            for edge in boundary.segments_in(reach) {
                boundary_meetings(seg, edge, &mut at);
            }
            at.retain(|t| (0.0..=1.0).contains(t));
            at.sort_by(f64::total_cmp);
            at.dedup_by(|b, a| *b - *a <= PARAM_TIE);
            // The last stretch reaches the end, also when a meeting lies right beside it.
            if let Some(last) = at.last_mut() {
                *last = 1.0;
            }
            let stretches = at.iter().zip(at.iter().skip(1)).map(|(a, b)| (*a, *b));
            shown.extend(stretches.filter(|(a, b)| {
                let p = seg.eval(0.5 * (a + b));
                if include_boundary { boundary.shows(p) } else { boundary.fills(p) }
            }));
        }
        joined_ranges(shown, PARAM_TIE)
    }
}

/// Meetings of a segment with a clipping boundary closer than this, in its parameter, are one.
const PARAM_TIE: f64 = 1e-9;

/// The box round the control points of `seg`, which holds it.
fn control_box(seg: &PathSeg) -> Rect {
    match seg {
        PathSeg::Line(l) => Rect::from_points(l.p0, l.p1),
        PathSeg::Quad(q) => Rect::from_points(q.p0, q.p1).union_pt(q.p2),
        PathSeg::Cubic(c) => cubic_control_box(c),
    }
}

/// The box round the control points of `c`.
fn cubic_control_box(c: &CubicBez) -> Rect {
    Rect::from_points(c.p0, c.p1).union_pt(c.p2).union_pt(c.p3)
}

/// Do `a` and `b` share a point, their edges included? A box without width or height still does.
fn boxes_meet(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
}

/// Add to `at` the parameters of `seg` where it meets `edge`, a segment of a clipping boundary: where
/// they cross or touch, and where a stretch along which they run together begins and ends.
fn boundary_meetings(seg: &PathSeg, edge: &PathSeg, at: &mut Vec<f64>) {
    /// How far two segments that run together may be apart (document units).
    const TOGETHER: f64 = 1e-6;
    let onto = |on: &PathSeg, p: Point| {
        let near = on.nearest(p, 1e-9);
        (near.distance_sq <= TOGETHER * TOGETHER).then_some(near.t)
    };
    // Two cubics that do not run together meet at nine points at most, so eleven shared points tell.
    let along = |a: &PathSeg, b: &PathSeg| (5..=15).all(|i| onto(b, a.eval(f64::from(i) / 20.0)).is_some());
    match (seg, edge) {
        (PathSeg::Line(_), PathSeg::Line(l)) => at.extend(seg.intersect_line(*l).iter().map(|x| x.segment_t)),
        _ if along(seg, edge) || along(edge, seg) => {}
        // Not `intersect_line` for a curve and a line either: its cubic solver loses its precision on a
        // curve converted from a quadratic one.
        _ => {
            // Pieces that run straight within this count as lines: 0.000001 pt beside a line and 0.0001 pt
            // for two curves, which may run close together over many pieces. More for large segments, so
            // that those are not halved without end.
            let one_line = matches!((seg, edge), (PathSeg::Line(_), _) | (_, PathSeg::Line(_)));
            let size = control_box(seg).union(control_box(edge)).size();
            let straight = (1e-9 * size.width.max(size.height)).max(if one_line { 1e-6 } else { 1e-4 });
            // A line as a curve that is drawn evenly, so that it is not halved and keeps its parameter.
            let curve = |s: &PathSeg| match s {
                PathSeg::Line(l) => CubicBez::new(l.p0, l.p0.lerp(l.p1, 1.0 / 3.0), l.p0.lerp(l.p1, 2.0 / 3.0), l.p1),
                _ => s.to_cubic(),
            };
            curve_crossings(&curve(seg), &curve(edge), (0.0, 1.0), (CROSSING_SPLITS, straight), at);
        }
    }
    at.extend([edge.start(), edge.end()].into_iter().filter_map(|p| onto(seg, p)));
}

/// How often [`curve_crossings`] halves the two curves together at most.
const CROSSING_SPLITS: u32 = 48;

/// Add to `at` where along `a` it crosses `b`, `a` being the stretch from `t0` to `t1` of the curve the
/// parameters are for. The curves are halved while they may meet ([`lie_apart`]), at most `splits` times,
/// down to pieces that run straight within `straight`.
fn curve_crossings(a: &CubicBez, b: &CubicBez, (t0, t1): (f64, f64), (splits, straight): (u32, f64), at: &mut Vec<f64>) {
    #[cfg(test)]
    CROSSING_WORK.with(|c| c.set(c.get() + 1));
    if !boxes_meet(cubic_control_box(a), cubic_control_box(b)) || lie_apart(a, b) || lie_apart(b, a) {
        return;
    }
    // How far the control points are from where those of an evenly drawn line would be.
    let strays = |c: &CubicBez| c.p1.distance(c.p0.lerp(c.p3, 1.0 / 3.0)).max(c.p2.distance(c.p0.lerp(c.p3, 2.0 / 3.0)));
    let (off_a, off_b) = (strays(a), strays(b));
    let halved = (splits.saturating_sub(1), straight);
    if splits == 0 || off_a.max(off_b) <= straight {
        let (da, db, between) = (a.p3 - a.p0, b.p3 - b.p0, b.p0 - a.p0);
        let det = da.cross(db);
        // Parallel pieces give no finite place.
        let (s, u) = (between.cross(db) / det, between.cross(da) / det);
        let on = -1e-6..=1.0 + 1e-6;
        if on.contains(&s) && on.contains(&u) {
            at.push(t0 + (t1 - t0) * s.clamp(0.0, 1.0));
        }
    } else if off_a >= off_b {
        let ((first, second), middle) = (a.subdivide(), 0.5 * (t0 + t1));
        curve_crossings(&first, b, (t0, middle), halved, at);
        curve_crossings(&second, b, (middle, t1), halved, at);
    } else {
        let (first, second) = b.subdivide();
        curve_crossings(a, &first, (t0, t1), halved, at);
        curve_crossings(a, &second, (t0, t1), halved, at);
    }
}

/// Do all control points of `a` lie on one side of those of `b`, seen across the line from the start of
/// `b` to its end? The two then share no point, also where the boxes round them meet, as those round a
/// slanted line and a curve beside it do. False when `b` ends where it starts.
fn lie_apart(a: &CubicBez, b: &CubicBez) -> bool {
    let across = |c: &CubicBez| {
        let sides = [c.p0, c.p1, c.p2, c.p3].map(|p| (b.p3 - b.p0).cross(p - b.p0));
        sides.into_iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), side| (lo.min(side), hi.max(side)))
    };
    let (of_a, of_b) = (across(a), across(b));
    of_a.0 > of_b.1 || of_a.1 < of_b.0
}

/// Where the ranges `a` and `b`, each ascending and apart from each other, overlap by more than a point.
fn overlaps(a: &[(f64, f64)], b: &[(f64, f64)]) -> Vec<(f64, f64)> {
    ranges_in_both(a, b, PARAM_TIE)
}

/// Where the ranges `a` and `b`, each ascending and apart from each other, share a stretch longer than
/// `least`. Below zero, `least` also takes two that end that close to each other, as the point there.
fn ranges_in_both(a: &[(f64, f64)], b: &[(f64, f64)], least: f64) -> Vec<(f64, f64)> {
    let (mut i, mut j) = (0, 0);
    let mut both = vec![];
    while let (Some(x), Some(y)) = (a.get(i), b.get(j)) {
        let (from, to) = (x.0.max(y.0), x.1.min(y.1));
        if to - from > least {
            both.push((from.min(to), to));
        }
        if x.1 < y.1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    both
}

#[cfg(test)]
thread_local! {
    pub(crate) static CLIP_WORK: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((0, 0)) };
    /// How many pairs of pieces [`curve_crossings`] looked at.
    static CROSSING_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether this object's internal geometry is displayed in outline, including layer Preview
/// below the isolation scope, following the same rules as hit testing.
pub fn object_outline(doc: &Document, id: NodeId, opt: HitOptions) -> bool {
    opt.outline || !opt.ignore_layer_preview && doc.node(id).is_some_and(|n| below_preview_off(doc, n, opt.scope))
}

/// The range of a segment's parameter from its start to its end ([`AncestorClips::shown_ranges`]).
pub const WHOLE_SEGMENT: (f64, f64) = (0.0, 1.0);

/// Clipping ancestors prepared once for a query over several document-coordinate points.
/// The clipping path itself is exempt from its parent's mask. Layer Preview and isolation
/// follow the same outline rules as hit testing. An unknown id has no clipping ancestors.
/// The default has none and shows everything.
#[derive(Default)]
pub struct AncestorClips(Vec<PreparedClip>);

impl AncestorClips {
    pub fn new(doc: &Document, id: NodeId, opt: HitOptions) -> Self {
        let chain = doc.ancestry(id).unwrap_or_default();
        let nodes: Vec<&Node> = chain.iter().filter_map(|id| doc.node(*id)).collect();
        Self::of_lineage_where(doc, &nodes, opt, |_| true)
    }

    /// [`Self::new`] with type clipping by the region `outlines` gives from the mask with its inline
    /// bounds resolved. A mask that already has a region of its own, such as a live effect gives, keeps
    /// it. Art that Outline view tests by its plain shapes keeps the type frame.
    pub fn by_type_outlines(doc: &Document, id: NodeId, opt: HitOptions, outlines: TypeRegion) -> Self {
        let chain = doc.ancestry(id).unwrap_or_default();
        let nodes: Vec<&Node> = chain.iter().filter_map(|id| doc.node(*id)).collect();
        Self::prepared(&nodes, opt, |_| true, |mask, outline| PreparedClip::by_type_outlines(doc, mask, outline, outlines))
    }

    /// The clipping ancestors of `id`, each where the blends around it draw it.
    pub fn as_drawn(doc: &Document, id: NodeId, opt: HitOptions) -> Self {
        Self::as_drawn_where(doc, id, opt, |_| true)
    }

    /// [`Self::as_drawn`] with only the masks of the containers that `counts` holds for.
    pub fn as_drawn_where(doc: &Document, id: NodeId, opt: HitOptions, counts: impl Fn(&Node) -> bool) -> Self {
        let nodes = lineage(doc, id).unwrap_or_default();
        let holders = nodes.split_last().map_or(&[][..], |(_, holders)| holders);
        if !holders.iter().any(|n| n.clips() && counts(n)) {
            Self::default()
        } else if holders.iter().any(|n| places_keys(n)) {
            let placed = placed_chain(&nodes);
            let shown: Vec<_> = placed.iter().map(|(node, _)| node.as_ref()).collect();
            Self::of_lineage_where(doc, &shown, opt, counts)
        } else {
            Self::of_lineage_where(doc, &nodes, opt, counts)
        }
    }

    /// The clipping ancestors of the last of `nodes`, an object and the containers that hold it, the
    /// layer first. With the nodes inside a blend's key where the blend draws them ([`placed_keys`]),
    /// the masks are there too. In Preview, a registered clip region can supply the mask. For type
    /// outside a document, the frame is the fallback.
    pub fn of_lineage(nodes: &[&Node], opt: HitOptions) -> Self {
        Self::prepared(nodes, opt, |_| true, |mask, outline| PreparedClip::new(mask, outline))
    }

    /// [`Self::of_lineage`] for nodes that `doc` holds, where clipping type counts by its letters as clicks
    /// count it ([`set_type_region`]), with only the masks of the containers that `counts` holds for.
    pub fn of_lineage_where(doc: &Document, nodes: &[&Node], opt: HitOptions, counts: impl Fn(&Node) -> bool) -> Self {
        Self::prepared(nodes, opt, counts, |mask, outline| PreparedClip::in_document(doc, mask, outline))
    }

    /// [`Self::of_lineage_where`] with each mask prepared by `prepare`, which is told whether Outline
    /// view tests the mask by its plain shapes ([`mask_outline`]).
    fn prepared(nodes: &[&Node], opt: HitOptions, counts: impl Fn(&Node) -> bool, prepare: impl Fn(&Arc<Node>, bool) -> PreparedClip) -> Self {
        let below = opt.scope.and_then(|s| nodes.iter().position(|n| n.id == s)).map_or(0, |i| i + 1);
        let mut kept = MaskChain(Vec::new());
        let clips = nodes
            .windows(2)
            .enumerate()
            .filter_map(|(k, pair)| {
                let parent = pair[0];
                kept.0.push(MasksKept::enter(parent, opt.ignore_layer_preview));
                let outline = opt.outline || !opt.ignore_layer_preview && nodes.get(below..=k).is_some_and(|ns| ns.iter().any(|n| previews_off(n)));
                let mask = parent.clipping_path()?;
                (mask.id != pair[1].id && counts(parent) && (!outline || MASKS_KEPT.get() || TEMPLATE_MASKS.get()))
                    .then(|| prepare(mask, mask_outline(outline)))
            })
            .collect();
        Self(clips)
    }

    pub fn contains(&self, p: Point) -> bool {
        self.0.iter().all(|clip| clip.contains(p))
    }

    /// Whether no container clips the object.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether anything in `r` may show: false when the box round some mask does not reach it.
    pub fn may_show(&self, r: Rect) -> bool {
        self.0.iter().all(|clip| clip.may_show(r))
    }

    /// The visible pieces of the document-space path segment `seg` inside every ancestor mask, in order
    /// along it. Uses the same filled regions and boundary rules as path selection: a piece along the edge
    /// of a mask shows. A segment that shows whole comes back unchanged, and one that only touches a mask
    /// gives nothing.
    pub fn clip_segment(&self, seg: PathSeg) -> Vec<PathSeg> {
        let shown = self.shown_ranges(&seg);
        if shown == [WHOLE_SEGMENT] {
            return vec![seg];
        }
        shown.into_iter().map(|(from, to)| seg.subsegment(from..to)).collect()
    }

    /// The pieces of `seg` that [`Self::clip_segment`] gives, as ranges of the segment's parameter:
    /// [`WHOLE_SEGMENT`] alone when all of it shows.
    pub fn shown_ranges(&self, seg: &PathSeg) -> Vec<(f64, f64)> {
        self.ranges(seg, true)
    }

    /// The parameter ranges of `seg` inside the filled areas of every mask, using the same point
    /// rule as [`Self::contains`].
    pub fn filled_ranges(&self, seg: &PathSeg) -> Vec<(f64, f64)> {
        self.ranges(seg, false)
    }

    /// Intersects the ranges that each mask shows along `seg`.
    fn ranges(&self, seg: &PathSeg, include_boundary: bool) -> Vec<(f64, f64)> {
        if self.0.is_empty() {
            return vec![WHOLE_SEGMENT];
        }
        if !seg.is_finite() {
            return vec![];
        }
        let mut shown = vec![WHOLE_SEGMENT];
        for clip in &self.0 {
            shown = overlaps(&shown, &clip.visible_ranges(seg, include_boundary));
            if shown.is_empty() {
                break;
            }
        }
        shown
    }

    /// Whether an anchor is visible, including the effective boundaries of every mask.
    pub fn contains_inclusive(&self, p: Point) -> bool {
        self.0.iter().all(|clip| clip.contains_inclusive(p))
    }
}

/// Whether the clipping ancestors of `id` permit a point in document coordinates.
pub fn ancestor_clips_contain(doc: &Document, id: NodeId, p: Point, opt: HitOptions) -> bool {
    AncestorClips::as_drawn(doc, id, opt).contains(p)
}

/// Whether the clipping ancestors of `id` show an anchor of it drawn at `p`, one on the edge of a
/// mask included ([`AncestorClips::contains_inclusive`]).
pub fn ancestor_clips_show_anchor(doc: &Document, id: NodeId, p: Point, opt: HitOptions) -> bool {
    AncestorClips::as_drawn(doc, id, opt).contains_inclusive(p)
}

/// The region of a clip group's clipping path as the canvas clips by it, with the live geometry
/// and Pathfinder effects and the compound shapes of the clipping path and of what it clips by
/// applied, as one path and fill rule (`Some(None)` when nothing is left to clip by). `None` when
/// nothing in the clipping path has a live geometry effect, a Pathfinder operation or member overlap
/// to evaluate: the area of its plain shapes ([`clip_plain_area`]) is the region then. Geometry is
/// evaluated above this crate, so the engine registers it with [`set_clip_region`].
pub type ClipRegion = fn(&Node) -> Option<Option<(BezPath, FillRule)>>;

static CLIP_REGION: OnceLock<ClipRegion> = OnceLock::new();

/// Register how the region of a clipping path with live effects or member overlap is found
/// (the first registration stays).
pub fn set_clip_region(f: ClipRegion) {
    // Already set: the same engine, registered by another session.
    let _ = CLIP_REGION.set(f);
}

static TYPE_REGION: OnceLock<TypeRegion> = OnceLock::new();

/// Register how the region of a clipping path that holds type is found from its glyph outlines
/// (the first registration stays). Without one, clipping type counts by its frame.
pub fn set_type_region(f: TypeRegion) {
    // Already set: the same engine, registered by another session.
    let _ = TYPE_REGION.set(f);
}

/// What the regions of clipping paths with live effects depend on outside the document: the
/// registered [`LiveInputs`] now, and whether a [`ClipRegion`] is registered.
pub(crate) fn clip_region_inputs() -> (u64, bool) {
    (live_inputs(), CLIP_REGION.get().is_some())
}

/// Does contributing clipping geometry have a visible effect of its own or on a fill or stroke?
/// Hidden group members and the artwork of nested clip groups do not contribute. A live object
/// counts when the art it evaluates to can hold one ([`Node::live_clip_has_effects`]).
fn has_effects(clip: &Node) -> bool {
    any_clipping(clip, has_own_effects)
}

/// Does `test` hold for `clip` or an object it clips by? Stops at the first one it holds for.
fn any_clipping(clip: &Node, test: impl Fn(&Node) -> bool) -> bool {
    let mut nodes = vec![clip];
    while let Some(n) = nodes.pop() {
        if test(n) {
            return true;
        }
        match &n.kind {
            NodeKind::Group { clip: true, .. } => nodes.extend(n.clipping_path().map(|c| c.as_ref())),
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                nodes.extend(children.iter().skip(usize::from(n.extras().shaper.is_some())).filter(|c| c.visible).map(|c| c.as_ref()));
            }
            NodeKind::Compound { children, .. } => nodes.extend(children.iter().map(|c| c.as_ref())),
            _ if crate::live::is_live(n) && n.live_clip_has_effects(&|c| c.is_compound_shape() || has_own_effects(c)) => return true,
            _ => {}
        }
    }
    false
}

/// Does the region `clip` clips to need the registered [`ClipRegion`]: a live effect in it
/// ([`has_effects`]), a compound shape, or members whose overlap it clips to
/// ([`Node::holds_clip_overlap`]), which take booleans to measure?
fn needs_region(clip: &Node) -> bool {
    clip.holds_clip_overlap() || any_clipping(clip, |n| n.is_compound_shape() || has_own_effects(n))
}

/// Does `n`, anything it holds, or the art of a symbol an instance in it shows have a visible
/// effect? Only then can the registered [`DrawnArt`] find a geometry effect in it. The walk starts
/// at `n`, so its own effects are read once, here, and it ends at the first object with an effect.
fn draws_effects(symbols: &SymbolBoxes, n: &Node) -> bool {
    n.try_walk(&mut |c| {
        let has = has_own_effects(c) || matches!(&c.kind, NodeKind::SymbolInstance { symbol, .. } if symbols.has_effects(symbol));
        if has { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
    })
    .is_break()
}

/// Does `n` itself have a visible effect, of its own or on one of its own fills or strokes?
fn has_own_effects(n: &Node) -> bool {
    #[cfg(test)]
    OWN_EFFECTS_READ.with(|c| c.set(c.get() + 1));
    let visible = |e: &crate::Effect| e.visible;
    n.appearance.effects.iter().any(visible) || n.appearance.items.iter().any(|i| i.effects().iter().any(visible))
}

/// A clipping path's region evaluated by [`clip_region`] on this thread: the clipping path and the
/// [`LiveInputs`] as they were, the region (`None` without geometry effects), the refusal when its
/// art was too large to evaluate whole ([`crate::live::generation_refusals`]) and the number of its
/// path elements.
struct EvaluatedClip {
    clip: Node,
    /// What gave the region of a clipping path that holds type ([`type_region`]).
    outlines: Option<TypeRegion>,
    inputs: u64,
    region: Option<Rc<Option<(BezPath, FillRule)>>>,
    refused: Option<Refused>,
    size: usize,
}

/// The budget of the evaluation around a refused one ([`crate::live::budget_running`]), `None` when
/// the art was refused on its own.
#[derive(Clone, Copy)]
struct Refused(Option<(u64, u64)>);

impl Refused {
    fn now() -> Self {
        Self(crate::live::budget_running())
    }

    /// Would the art be refused again now?
    fn holds(self) -> bool {
        self.0.is_none() || self.0 == crate::live::budget_running()
    }
}

/// How many regions [`kept_region`] keeps on each thread: every click and every hover over a clip
/// group whose clipping path has live effects or holds type asks for its region, and a marquee asks for
/// those of all the clip groups at each move.
const CLIPS_KEPT: usize = 128;

// Not carried: a cache, which costs only time where it is empty.
thread_local! {
    /// The regions [`clip_region`] keeps, the latest first.
    static CLIPS: RefCell<Vec<EvaluatedClip>> = const { RefCell::new(Vec::new()) };
}

#[cfg(test)]
thread_local! {
    /// How many regions [`clip_region`] evaluated on this thread.
    static CLIPS_EVALUATED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The region clipping path `clip` clips to with its live geometry effects applied, or with its
/// members' overlap measured ([`Node::clips_by_overlap`]) ([`set_clip_region`]), or `None` when it
/// has neither or nothing is registered; the area of its plain shapes ([`clip_plain_area`]) is the region
/// then. The region is evaluated again when `clip` or the [`LiveInputs`] have changed since. One kept
/// from an evaluation that was refused some art counts as a refusal each time it is given. One refused
/// inside another evaluation is given again only there, as the art may fit once that evaluation ends.
fn clip_region(clip: &Node) -> Option<Rc<Option<(BezPath, FillRule)>>> {
    let f = CLIP_REGION.get()?;
    if !needs_region(clip) {
        return None;
    }
    kept_region(clip, None, f)
}

/// The region of a clipping path that holds type, with the type clipping by its glyph outlines, or
/// `None` when nothing is left to clip by. Glyph outlines need the font engine, above this crate.
pub type TypeRegion = fn(&Node) -> Option<(BezPath, FillRule)>;

/// The document whose symbols give the inline graphics in clipping type their bounds, with what gives
/// the region that the type clips to.
pub type TypeSource<'a> = (&'a Document, TypeRegion);

/// Does `n` hold type at any depth, or is it type?
fn holds_type(n: &Node) -> bool {
    n.try_walk(&mut |n| if matches!(n.kind, NodeKind::Text(_)) { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }).is_break()
}

/// The region `outlines` gives for clipping path `clip` when `clip` clips by type, or `None` when it
/// clips by no type. Kept as [`clip_region`] keeps its regions.
fn type_region(clip: &Node, outlines: TypeRegion) -> Option<Rc<Option<(BezPath, FillRule)>>> {
    if !holds_type(clip) {
        return None;
    }
    kept_region(clip, Some(outlines), |clip| {
        let clips_by_type = std::cell::Cell::new(false);
        clip.clip_area(Some(&|_| {
            clips_by_type.set(true);
            None
        }));
        clips_by_type.get().then(|| outlines(clip))
    })
}

/// The region clipping path `clip`, drawn in `doc`, clips to in Preview, with the inline graphics in its
/// type measured from the symbols of `doc`: the one its live effects or its members' overlap give it
/// ([`clip_region`]), else for a clipping path that holds type the one the registered [`TypeRegion`]
/// gives ([`set_type_region`]). `None` when it has neither: the area of its plain shapes
/// ([`clip_plain_area`]) is the region then.
fn shown_region(doc: &Document, clip: &Node) -> Option<Rc<Option<(BezPath, FillRule)>>> {
    let holds_inline = clip.try_walk(&mut |n| match &n.kind {
        NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some()) => ControlFlow::Break(()),
        _ => ControlFlow::Continue(()),
    });
    let resolved = holds_inline.is_break().then(|| doc.inline_resolved_art(&Arc::new(clip.clone()))).flatten();
    let clip = resolved.as_deref().unwrap_or(clip);
    clip_region(clip).or_else(|| type_region(clip, *TYPE_REGION.get()?))
}

/// The region `evaluate` gives for `clip`, from the regions kept on this thread when it is there: with
/// `outlines` the one that [`type_region`] gets from it, else that of [`clip_region`].
fn kept_region(
    clip: &Node,
    outlines: Option<TypeRegion>,
    evaluate: impl Fn(&Node) -> Option<Option<(BezPath, FillRule)>>,
) -> Option<Rc<Option<(BezPath, FillRule)>>> {
    let inputs = live_inputs();
    let same_source = |e: &EvaluatedClip| match (e.outlines, outlines) {
        (Some(a), Some(b)) => std::ptr::fn_addr_eq(a, b),
        (a, b) => a.is_none() && b.is_none(),
    };
    let kept = CLIPS.with_borrow_mut(|kept| {
        let i = kept.iter().position(|e| e.inputs == inputs && same_source(e) && e.clip == *clip)?;
        let e = kept.remove(i);
        if !e.refused.is_none_or(Refused::holds) {
            return None;
        }
        let found = (e.region.clone(), e.refused.is_some());
        kept.insert(0, e);
        Some(found)
    });
    if let Some((region, refused)) = kept {
        if refused {
            crate::live::note_generation_refusal();
        }
        return region;
    }
    #[cfg(test)]
    CLIPS_EVALUATED.with(|c| c.set(c.get() + 1));
    let refusals = crate::live::generation_refusals();
    // The region is kept, so it is whole also where the room for copies is limited.
    let region = crate::live::without_copy_room(|| evaluate(clip)).map(Rc::new);
    let refused = crate::live::generation_refusals() != refusals;
    let elements = region.as_deref().and_then(Option::as_ref).map_or(0, |(bp, _)| bp.elements().len());
    let size = elements.saturating_add(art_size(std::slice::from_ref(clip)));
    if size <= LIVE_KEPT_SIZE {
        let e = EvaluatedClip { clip: clip.clone(), outlines, inputs, region: region.clone(), refused: refused.then(Refused::now), size };
        CLIPS.with_borrow_mut(|kept| {
            kept.insert(0, e);
            kept.truncate(CLIPS_KEPT);
            let mut total = 0usize;
            kept.retain(|e| {
                total = total.saturating_add(e.size);
                total <= LIVE_KEPT_SIZE
            });
        });
    }
    region
}

/// The box of a clipping path's region found by [`reshaped_clip_box`]: the clipping path and the
/// [`LiveInputs`] as they were, the box, the refusal when the region's art was too large to evaluate
/// whole and the [`art_size`] of the clipping path.
struct ClipBox {
    clip: Node,
    inputs: u64,
    rect: Option<Rect>,
    refused: Option<Refused>,
    size: usize,
}

/// How many boxes [`reshaped_clip_box`] keeps on each thread. Every pointer move measures every clip
/// group it passes, so the boxes of all of a document's clip groups with live effects are kept, not
/// only the latest few as with the regions.
const CLIP_BOXES_KEPT: usize = 4096;

// Not carried: a cache, which costs only time where it is empty.
thread_local! {
    /// The boxes [`reshaped_clip_box`] keeps, by clipping path, and the sum of their sizes.
    static CLIP_BOXES: RefCell<(HashMap<NodeId, ClipBox>, usize)> = RefCell::new((HashMap::new(), 0));
}

/// The box of the region `clip` clips to with its live geometry effects applied or its members'
/// overlap measured ([`clip_region`]), `None` when it has neither or no region. The box is kept
/// until `clip` or the [`LiveInputs`] change. When the boxes kept are full, a new box replaces as
/// many others as it needs room for, so the pointer moving over more clip groups than fit still
/// finds most of their boxes. The box of a refused region counts as a refusal each time, as in
/// [`clip_region`].
pub(crate) fn reshaped_clip_box(clip: &Node) -> Option<Rect> {
    use craft_geom::kurbo::Shape;
    CLIP_REGION.get()?;
    if !needs_region(clip) {
        return None;
    }
    let inputs = live_inputs();
    let kept = CLIP_BOXES.with_borrow(|(boxes, _)| {
        let b = boxes.get(&clip.id).filter(|b| b.inputs == inputs && b.refused.is_none_or(Refused::holds) && b.clip == *clip)?;
        Some((b.rect, b.refused.is_some()))
    });
    if let Some((rect, refused)) = kept {
        if refused {
            crate::live::note_generation_refusal();
        }
        return rect;
    }
    let refusals = crate::live::generation_refusals();
    let rect = clip_region(clip).and_then(|r| r.as_ref().as_ref().filter(|(bp, _)| !bp.elements().is_empty()).map(|(bp, _)| bp.bounding_box()));
    let refused = crate::live::generation_refusals() != refusals;
    let size = art_size(std::slice::from_ref(clip));
    if size <= LIVE_KEPT_SIZE {
        CLIP_BOXES.with_borrow_mut(|(boxes, total)| {
            if let Some(old) = boxes.remove(&clip.id) {
                *total = total.saturating_sub(old.size);
            }
            while boxes.len() >= CLIP_BOXES_KEPT || total.saturating_add(size) > LIVE_KEPT_SIZE {
                let Some(other) = boxes.keys().next().copied() else { break };
                if let Some(old) = boxes.remove(&other) {
                    *total = total.saturating_sub(old.size);
                }
            }
            boxes.insert(clip.id, ClipBox { clip: clip.clone(), inputs, rect, refused: refused.then(Refused::now), size });
            *total = total.saturating_add(size);
        });
    }
    rect
}

/// The box of the overlap of the visible members of `clip`, a group that clips by that overlap or
/// holds one that does ([`Node::holds_clip_overlap`]), measured with the registered [`ClipRegion`]:
/// `Some(None)` when the members do not overlap. `None` when no region is registered or `clip` has a
/// live effect, whose region is not its plain geometry.
pub(crate) fn overlap_clip_box(clip: &Node) -> Option<Option<Rect>> {
    measures_clip_overlap(clip).then(|| reshaped_clip_box(clip))
}

/// Is the box of the region of `clip` ([`Node::clip_box`]) that of the overlaps in it
/// ([`Node::holds_clip_overlap`])? Not when no [`ClipRegion`] is registered or `clip` has a live effect.
pub fn measures_clip_overlap(clip: &Node) -> bool {
    CLIP_REGION.get().is_some() && clip.holds_clip_overlap() && !has_effects(clip)
}

/// The regions `clip` clips to by its plain shapes ([`Node::clip_shapes`]), without its live
/// effects. Text counts by its frame: glyph outlines need the font engine, above this crate. A
/// group that clips by its members' overlap ([`Node::clips_by_overlap`]) clips to only the part of
/// these that [`clip_plain_area`] gives.
pub fn clip_regions(clip: &Node) -> Vec<(craft_geom::BezPath, craft_geom::FillRule)> {
    clip.clip_shapes(Some(&text_frame))
}

/// The area `clip` clips to by its plain shapes ([`Node::clip_area`]), without its live effects. Text
/// counts by its frame, as in [`clip_regions`].
pub fn clip_plain_area(clip: &Node) -> ClipArea {
    clip.clip_area(Some(&text_frame))
}

/// Text as a path of its frame, for the plain shapes of a clipping path.
fn text_frame(n: &Node) -> Option<Node> {
    let b = n.geometric_bounds()?;
    Some(Node::path(n.id, craft_geom::shapes::rectangle(b), Default::default()))
}

/// Can a click at `p` hit `c`, the child `i` of `parent`, or something inside it? Not when it is
/// hidden, when it can't be edited (`editable_only`), when it is the part of a Shaper group that
/// isn't shown, or when `p` is outside its reach.
fn may_hit(parent: &Node, i: usize, c: &Node, p: Point, opt: HitOptions, symbols: &SymbolBoxes, editable_only: bool) -> bool {
    if !may_reach(parent, i, c, opt, editable_only) {
        return false;
    }
    // (An envelope's content sits where it was, not where the envelope draws it.)
    edits_contents(c)
        || c.extras().shaper.is_some() && source_of(c, opt.scope)
        || click_reach(c, symbols, opt).is_none_or(|b| b.inflate(opt.tol, opt.tol).contains(p))
        || inlines_pass_reach(c, opt, symbols)
}

/// Most symbol admission classifications retained per thread.
const SYMBOL_OUTLINE_KEPT: usize = 256;

// Classification depends only on the definition's own tree. Any nested
// instance requires conservative placement, regardless of its current definition.
// Weak identities invalidate on copy-on-write edits without retaining old art.
// Not carried: a cache, which costs only time where it is empty.
thread_local! {
    static SYMBOL_OUTLINE_REACH: RefCell<Vec<(std::sync::Weak<Node>, bool)>> = const { RefCell::new(Vec::new()) };
}

fn symbol_extends_outline(source: &Arc<Node>) -> Option<bool> {
    if let Some(extended) = SYMBOL_OUTLINE_REACH.with_borrow_mut(|cache| {
        let i = cache.iter().position(|(art, _)| std::ptr::eq(art.as_ptr(), Arc::as_ptr(source)))?;
        let entry = cache.remove(i);
        let extended = entry.1;
        cache.insert(0, entry);
        Some(extended)
    }) {
        return Some(extended);
    }
    let mut extended = false;
    let mut left = crate::MAX_SYMBOL_NODES;
    let complete = source
        .try_walk(&mut |n| {
            if left == 0 || !ArtWalk::take(1) {
                return ControlFlow::Break(());
            }
            left -= 1;
            extended |= n.clips()
                || matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::Repeat(_) | NodeKind::Blend { .. } | NodeKind::Envelope { .. });
            ControlFlow::Continue(())
        })
        .is_continue();
    if !complete {
        return None;
    }
    SYMBOL_OUTLINE_REACH.with_borrow_mut(|cache| {
        cache.insert(0, (Arc::downgrade(source), extended));
        cache.truncate(SYMBOL_OUTLINE_KEPT);
    });
    Some(extended)
}

/// [`cull_reach`], except where a click is tested in outline (`opt`, and below a layer whose
/// Preview is off): there groups and layers reach as far as their art, including art past a
/// clipping path ([`click_reaches_clipped`]). Blends and envelopes whose sources hold a mask are
/// measured from their evaluated art. Outline reach leaves out geometry effects ([`plain_reach`]).
/// A layer in Preview also reaches as far as its sublayers do, which may draw in outline, and other
/// art in Preview as far as the layers of symbols in it do ([`with_outlined`]). Art that keeps its
/// masks ([`MasksKept`]) reaches as [`cull_reach`] measures it.
fn click_reach(c: &Node, symbols: &SymbolBoxes, opt: HitOptions) -> Option<Rect> {
    let opt = opt.inside(c);
    let _kept = MasksKept::enter(c, opt.ignore_layer_preview);
    if opt.outline && MASKS_KEPT.get() {
        return cull_reach(c, symbols);
    }
    if opt.outline && TEMPLATE_MASKS.get() && (!c.is_layer() || c.clips()) {
        return with_outlined(c, symbols, opt, cull_reach(c, symbols));
    }
    let members = |children: &[Arc<Node>]| children.iter().fold(None, |acc, m| craft_geom::union_opt(acc, click_reach(m, symbols, opt)));
    // Live art is evaluated only when its sources hold a mask that Outline view draws past;
    // otherwise its plain box holds what it draws.
    let evaluated = || {
        if !holds_mask(c, symbols) {
            return plain_reach(c, symbols);
        }
        live_art(symbols.document(), c, true).iter().fold(None, |acc, n| craft_geom::union_opt(acc, click_reach(n, symbols, opt)))
    };
    match &c.kind {
        NodeKind::Layer { children, clip, .. } | NodeKind::Group { children, clip } if opt.outline => {
            // A Shaper group's original shapes are not drawn.
            let skip = usize::from(!*clip && c.extras().shaper.is_some());
            let o = c.appearance.outset();
            members(children.get(skip..).unwrap_or_default()).map(|b| b.inflate(o, o))
        }
        NodeKind::Intertwine { children } if opt.outline => members(children),
        // Direct Selection also tests the blend's keys at their source positions.
        NodeKind::Blend { children, .. } if opt.outline => craft_geom::union_opt(members(children), evaluated()),
        NodeKind::Envelope { content, editing: true, .. } if opt.outline => members(content),
        NodeKind::Envelope { .. } if opt.outline => evaluated(),
        // As [`cull_reach`] measures it, from the members' own reach (which holds the art their
        // geometry effects draw), in one pass.
        NodeKind::Layer { children, clip: false, .. } => {
            let o = c.appearance.outset();
            let base = members(children).map(|b| b.inflate(o, o));
            if evaluates(c) { drawn_reach(symbols, c, base) } else { base }
        }
        NodeKind::Repeat(r) if opt.outline => {
            let plain = outline_live_source(c);
            let r = match plain.as_ref().map(|n| &n.kind) {
                Some(NodeKind::Repeat(r)) => r,
                _ => r,
            };
            r.unclipped_copy_reach(symbols, |nodes, m| {
                nodes.iter().fold(None, |acc, n| {
                    let b = if m == craft_geom::Affine::IDENTITY {
                        click_reach(n, symbols, opt)
                    } else {
                        let rebuilds = n
                            .try_walk(&mut |part| {
                                if matches!(
                                    part.kind,
                                    NodeKind::Repeat(_) | NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::SymbolInstance { .. }
                                ) {
                                    ControlFlow::Break(())
                                } else {
                                    ControlFlow::Continue(())
                                }
                            })
                            .is_break();
                        if rebuilds {
                            let mut placed = (**n).clone();
                            crate::pattern::place_art(&mut placed, m, false);
                            click_reach(&placed, symbols, opt)
                        } else {
                            click_reach(n, symbols, opt).map(|b| m.transform_rect_bbox(b))
                        }
                    };
                    craft_geom::union_opt(acc, b)
                })
            })
        }
        NodeKind::SymbolInstance { symbol, xf } if opt.outline && symbols.places_art(symbol) => {
            let source = symbols.symbol_art(symbol)?;
            let base = plain_reach(c, symbols);
            // An interrupted measurement must not cull art using its clipped box.
            let unknown = || Some(Rect::new(-f64::MAX, -f64::MAX, f64::MAX, f64::MAX));
            match symbol_extends_outline(source) {
                None => return unknown(),
                Some(false) => return base,
                Some(true) => {}
            }
            // Plain art is bounded without placing it, which leaves the allowance to the
            // instances the click is on.
            if let Some(b) = symbols.unclipped_placement(c) {
                return craft_geom::union_opt(base, Some(b));
            }
            // The same placement and allowance as the symbol part walk. In particular, a
            // transformed nested Grid lays out along the document axes after placement.
            if symbols.slice_map(symbol, *xf).is_some() {
                // A part can cross cells which the original clipped group does not reach.
                // Its per-part placement below decides the hit within the existing limit.
                return unknown();
            }
            let placed = symbols.outline_placement(c, opt.ignore_layer_preview, || {
                ArtWalk::measuring(|| {
                    let size = walk_size(source);
                    if size > crate::MAX_SYMBOL_NODES || !ArtWalk::take(size) {
                        return None;
                    }
                    let art = InstanceArt::of(symbols.document(), c)?;
                    let _placed = Placement::enter(art.placement);
                    let reach = click_reach(&art.place(&art.art, None)?, symbols, opt);
                    (!ArtWalk::used_up()).then_some(reach)
                })
            });
            let Some(placed) = placed else { return unknown() };
            craft_geom::union_opt(base, placed)
        }
        _ if opt.outline => plain_reach(c, symbols),
        _ => {
            let reach = with_outlined(c, symbols, opt, cull_reach(c, symbols));
            if opt.clip_outlines && !opt.skip_guides { craft_geom::union_opt(reach, guide_clip_box(c, symbols)) } else { reach }
        }
    }
}

/// The box of the guide that `n` is clipped by when `n` is a clip group or a layer with a clipping
/// mask whose clipping path is a guide, or the boxes of such guides in the art that symbol instance
/// `n` shows when that art has no bounds. A guide clips to nothing, so these have no box of their
/// own, but the selection tools pick them by the guide's edge ([`HitOptions::clip_outlines`]).
fn guide_clip_box(n: &Node, symbols: &SymbolBoxes) -> Option<Rect> {
    fn in_art(n: &Node) -> Option<Rect> {
        let children = n.children()?;
        if n.clips() {
            return n.clipping_path().filter(|c| matches!(c.kind, NodeKind::Path { guide: true, .. }))?.geometric_bounds();
        }
        children.iter().fold(None, |acc, c| craft_geom::union_opt(acc, in_art(c)))
    }
    match &n.kind {
        NodeKind::SymbolInstance { symbol, xf } if symbols.places_art(symbol) && symbols.art(symbol).is_none() => {
            let guides = in_art(symbols.symbol_art(symbol)?)?;
            Some(symbols.slice_map(symbol, *xf).map_or_else(|| xf.transform_rect_bbox(guides), |m| m.placement_bounds(guides)))
        }
        _ if n.clips() => in_art(n),
        _ => None,
    }
}

/// `base`, how far `n` reaches in Preview, grown by the reach in outline of art that holds a layer
/// whose Preview is off ([`draws_outlined`]): that layer shows its art past the clipping paths in
/// it. What a clipping path of `n` itself hides stays hidden, and with
/// [`HitOptions::ignore_layer_preview`] no layer counts.
fn with_outlined(n: &Node, symbols: &SymbolBoxes, opt: HitOptions, base: Option<Rect>) -> Option<Rect> {
    if opt.ignore_layer_preview || n.clips() || !draws_outlined(n, symbols) {
        return base;
    }
    let _none = MasksKept::none();
    craft_geom::union_opt(base, click_reach(n, symbols, HitOptions { outline: true, ..opt }))
}

/// Does `n` hold a layer whose Preview is off, itself or in the art of a symbol it shows? Template
/// layers draw in Preview.
fn draws_outlined(n: &Node, symbols: &SymbolBoxes) -> bool {
    if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_) | NodeKind::Image(_)) {
        return false;
    }
    n.try_walk(&mut |m| {
        let outlined = match &m.kind {
            NodeKind::SymbolInstance { symbol, .. } => symbols.outlines_a_layer(symbol),
            _ => previews_off(m) && !m.is_template(),
        };
        if outlined { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
    })
    .is_break()
}

/// Can a click hit `c`, the child `i` of `parent`, or something inside it, wherever it is? Not
/// when it is hidden, when it can't be edited (`editable_only`), when it is a ruler guide or a
/// guide while guides are locked or hidden, or when it is the part of a Shaper group that isn't
/// shown.
fn may_reach(parent: &Node, i: usize, c: &Node, opt: HitOptions, editable_only: bool) -> bool {
    if shaper_hides(parent, i, opt.scope) {
        return false;
    }
    if !opt.reaches_visible(c, editable_only) {
        return false;
    }
    // A ruler guide is picked by the guide commands, never by an object hit test.
    !(c.is_ruler_guide() || opt.skip_guides && matches!(c.kind, NodeKind::Path { guide: true, .. }))
}

/// A box round everything `c` can paint, for culling clicks: [`Node::reach_bounds_with`], except
/// that paths and compound paths are measured by their control points ([`PathData::control_bounds`],
/// which hold the curves) instead of along their curves, which a compound path of thousands of
/// members takes milliseconds to do on every click and hover. The box only rules points out, and it
/// is at least as large, so the same objects are hit. It also holds the art that the geometry
/// effects in `c` draw ([`drawn_reach`]), wherever they move it.
///
/// [`PathData::control_bounds`]: craft_geom::PathData::control_bounds
fn cull_reach(c: &Node, symbols: &SymbolBoxes) -> Option<Rect> {
    drawn_reach(symbols, c, plain_reach(c, symbols))
}

/// Do the sources of live object `n` hold a clip group or a layer with a clipping mask at any depth,
/// or a symbol instance whose art may draw past its box in outline ([`symbol_extends_outline`])?
fn holds_mask(n: &Node, symbols: &SymbolBoxes) -> bool {
    let extends = |m: &Node| match &m.kind {
        NodeKind::SymbolInstance { symbol, .. } => symbols.symbol_art(symbol).is_some_and(|art| symbol_extends_outline(art) != Some(false)),
        _ => m.clips() || holds_mask(m, symbols),
    };
    n.children().is_some_and(|c| c.iter().any(|m| extends(m)))
}

/// [`cull_reach`] without the art that geometry effects draw.
fn plain_reach(c: &Node, symbols: &SymbolBoxes) -> Option<Rect> {
    let control = match &c.kind {
        NodeKind::Path { path, .. } => path.control_bounds(),
        NodeKind::Compound { children, .. } if children.iter().all(|m| m.path_data().is_some()) => {
            children.iter().filter_map(|m| m.path_data().and_then(craft_geom::PathData::control_bounds)).reduce(|a, b| a.union(b))
        }
        _ => return c.reach_bounds_with(symbols),
    };
    let o = c.appearance.outset();
    control.map(|b| b.inflate(o, o))
}

/// The members of compound path `children` that a click at `p` within `tol` can touch, as one
/// path: those whose control points' box, grown by `tol`, holds `p` (edges included). A member
/// outside that box is farther than `tol` from `p` and winds zero times round it, so this path's
/// outline and fill answer a click as the whole compound path's do, without assembling it.
fn compound_members_near(children: &[std::sync::Arc<Node>], p: Point, tol: f64) -> craft_geom::BezPath {
    let near = |b: Rect| b.x0 - tol <= p.x && p.x <= b.x1 + tol && b.y0 - tol <= p.y && p.y <= b.y1 + tol;
    let mut bp = craft_geom::BezPath::new();
    for pd in children.iter().filter_map(|m| m.path_data()) {
        if pd.control_bounds().is_some_and(near) {
            bp.extend(pd.to_bezpath());
        }
    }
    bp
}

/// Is the first child of `n` the isolated container `scope`?
fn source_of(n: &Node, scope: Option<NodeId>) -> bool {
    n.children().and_then(|children| children.first()).is_some_and(|source| Some(source.id) == scope)
}

/// Do clicks and marquees skip the child `i` of `parent` with `scope` isolated? For a Shaper
/// Group that is its original shapes (its first child), or, in Construction mode, when they are
/// isolated, the art the group shows.
pub fn shaper_hides(parent: &Node, i: usize, scope: Option<NodeId>) -> bool {
    parent.extras().shaper.is_some() && (i == 0) != source_of(parent, scope)
}

/// Whether a Shaper ancestor hides an object, starting at the isolation root when it contains
/// the object. For objects outside that scope, check the whole ancestry.
pub fn shaper_hides_object(doc: &Document, object: NodeId, scope: Option<NodeId>) -> bool {
    doc.ancestry(object).is_some_and(|chain| {
        let start = scope.and_then(|id| chain.iter().position(|ancestor| *ancestor == id)).unwrap_or(0);
        chain.windows(2).skip(start).any(|pair| {
            doc.node(pair[0]).is_some_and(|parent| {
                let index = usize::from(parent.children().and_then(|children| children.first()).is_none_or(|source| source.id != pair[1]));
                shaper_hides(parent, index, scope)
            })
        })
    })
}

/// A press on the outline of clipping path `clip` in `doc` (a path or a compound path), within the
/// tolerance. For type, or a group that holds some, a press on a type path ([`on_type_path`]) where the
/// letters hide the art it clips: where they show that art, the type is hit after it. `admits` says
/// whether a click may hit an object inside `clip`.
fn clip_outline(doc: &Document, clip: &Node, p: Point, opt: HitOptions, admits: &dyn Fn(&Node) -> bool) -> Option<ClipPress> {
    let bp = match &clip.kind {
        NodeKind::Text(_) | NodeKind::Group { clip: false, .. } => {
            let press = type_in_clip(clip, admits, &mut |n, t| on_type_path(n, t, p, opt.tol).then_some(HitKind::Outline))?;
            return (!click_reaches_clipped(doc, clip, p, opt.outline)).then_some(press);
        }
        NodeKind::Path { path, .. } => path.to_bezpath(),
        NodeKind::Compound { .. } => clip.stroke_path()?,
        _ => return None,
    };
    stroke_contains(&bp, 0.0, opt.tol, p).then_some((HitKind::Outline, vec![]))
}

/// What a press on a clipping path hits, and the way from the clipping path down to the piece hit, as
/// [`clip_stroke_hit`] gives it: empty when the clipping path itself is hit.
type ClipPress = (HitKind, Vec<(usize, NodeId)>);

/// The hit and the way from clipping path `clip` to the type in it, the topmost first, that `test`
/// hits. The way is empty when `clip` itself is that type, and `admits` says whether a click may hit
/// an object inside `clip`.
fn type_in_clip(
    clip: &Node,
    admits: &dyn Fn(&Node) -> bool,
    test: &mut dyn FnMut(&Node, &crate::TextObject) -> Option<HitKind>,
) -> Option<ClipPress> {
    fn walk(
        n: &Node,
        admits: &dyn Fn(&Node) -> bool,
        test: &mut dyn FnMut(&Node, &crate::TextObject) -> Option<HitKind>,
        steps: &mut Vec<(usize, NodeId)>,
    ) -> Option<HitKind> {
        match &n.kind {
            NodeKind::Text(t) => test(n, t),
            NodeKind::Group { children, clip: false } => children.iter().enumerate().rev().find_map(|(i, c)| {
                if !c.visible || !admits(c) {
                    return None;
                }
                steps.push((i, c.id));
                let found = walk(c, admits, test, steps);
                if found.is_none() {
                    steps.pop();
                }
                found
            }),
            _ => None,
        }
    }
    let mut steps = vec![];
    let kind = walk(clip, admits, test, &mut steps)?;
    Some((kind, steps))
}

/// What a click of the Type tool ([`HitOptions::area_type_interior`]) at `p` hits of the type in clipping
/// path `clip` where the letters hide the art it clips: among its characters, or in the frame of area
/// type. `admits` says whether a click may hit an object inside `clip`.
fn clip_type_press(clip: &Node, p: Point, opt: HitOptions, symbols: &SymbolBoxes, admits: &dyn Fn(&Node) -> bool) -> Option<ClipPress> {
    if !opt.area_type_interior || opt.type_path_only || !holds_type(clip) || click_reaches_clipped(symbols.document(), clip, p, opt.outline) {
        return None;
    }
    plain(true, || type_in_clip(clip, admits, &mut |n, _| hit_leaf(n, p, opt, symbols)))
}

/// A press on what clipping type paints outside its letters ([`clip_background_hit`]), or for selection
/// tools ([`HitOptions::clip_outlines`]) on the outline of `clip`, a clipping path, within the tolerance:
/// it is hit before the art it clips. There Direct Selection takes its segments, and the
/// Selection tool the clip group. The reference app reshapes a clipping path with Direct Selection
/// (<https://helpx.adobe.com/illustrator/desktop/manage-objects/edit-objects/edit-clipping-masks.html>);
/// without this, art drawn over the path's edge is hit first and its segments can't be dragged.
/// The caller checks that a click may hit the clipping path ([`may_hit`]: visible, editable, within
/// reach), and `admits` says whether one may hit an object inside it.
fn clip_outline_hit(
    clip: &Node,
    p: Point,
    opt: HitOptions,
    symbols: &SymbolBoxes,
    editable_only: bool,
    admits: &dyn Fn(&Node) -> bool,
) -> Option<ClipPress> {
    clip_background_hit(clip, p, opt, symbols, editable_only, admits, &mut |_, _| true)
        .or_else(|| (opt.clip_outlines && editable_only).then(|| clip_outline(symbols.document(), clip, p, opt, admits)).flatten())
}

/// What type mask `clip` paints outside its own glyph clip but inside ancestor clips: the strokes of
/// its letters and paths, front first, then the paint of its frame. A frame that only its Crop Marks
/// draw is not hit, as for type that does not clip ([`hit_type_or_placed_document`]). `admits` says
/// whether a click may hit an object inside `clip`, and `take` is given the id and kind of each hit
/// until it takes one.
fn clip_background_hit(
    clip: &Node,
    p: Point,
    opt: HitOptions,
    symbols: &SymbolBoxes,
    editable_only: bool,
    admits: &dyn Fn(&Node) -> bool,
    take: &mut dyn FnMut(NodeId, HitKind) -> bool,
) -> Option<ClipPress> {
    if opt.fill_only && !opt.hides_below || opt.outline || !clip.clips_as_type() || clip_contains(symbols.document(), clip, p, false) {
        return None;
    }
    let _frames = crate::marks::MarkedFramesLeftOut::enter();
    if !opt.fill_only
        && let Some(steps) = clip_background_stroke(clip, p, opt, symbols, admits, take)
    {
        return Some((HitKind::Stroke, steps));
    }
    (!opt.type_path_only
        && clip.clip_paint().background.is_some_and(|background| object_hit(&background, p, opt, symbols, editable_only))
        && take(clip.id, HitKind::Bounds))
    .then(|| (HitKind::Bounds, vec![]))
}

/// The way to the front stroke of type mask `clip` at `p`, for [`clip_background_hit`]. With
/// [`HitOptions::type_path_only`], the strokes of its letters are left out.
fn clip_background_stroke(
    clip: &Node,
    p: Point,
    opt: HitOptions,
    symbols: &SymbolBoxes,
    admits: &dyn Fn(&Node) -> bool,
    take: &mut dyn FnMut(NodeId, HitKind) -> bool,
) -> Option<Vec<(usize, NodeId)>> {
    let mut type_ids = HashSet::new();
    if opt.type_path_only {
        if matches!(clip.kind, NodeKind::Text(_)) {
            return None;
        }
        // Evaluated strokes can be paths with the source type's id.
        clip.walk(&mut |n| {
            if matches!(n.kind, NodeKind::Text(_)) {
                type_ids.insert(n.id);
            }
        });
    }
    let admits = |n: &Node| admits(n) && !type_ids.contains(&n.id);
    let point = ClipStrokePoint { p, tol: opt.tol, with_type: true, stroke_art: false };
    let mut steps = vec![];
    let mut take_stroke = |id| take(id, HitKind::Stroke);
    clip_stroke_in(clip, point, symbols, &admits, &mut take_stroke, &mut steps).then_some(steps)
}

/// A press on a stroke that `clip`, the clipping path of a clip group or clipping layer, paints. Its
/// strokes are drawn over the art it clips ([`Node::clip_paint`]), so they are hit before that art,
/// while its fill, drawn behind the art, is hit after it ([`top_down`]). For a path, a compound path
/// or the pieces a clipping path's fills and strokes draw; type is hit after the art, and its strokes
/// outside its letters by [`clip_background_hit`]. The strokes are tested where the geometry effects of
/// `clip` and of its strokes draw them ([`drawn_art`]). The caller checks that a click may hit `clip`.
///
/// Gives the way from `clip` down to the piece hit, the index and the id of each object on it: empty
/// when `clip` itself is hit. `admits` says whether a click may hit an object inside `clip`, and
/// `take` is given the id of each object hit, front first, until it takes one.
fn clip_stroke_hit(
    clip: &Node,
    p: Point,
    opt: HitOptions,
    symbols: &SymbolBoxes,
    admits: &dyn Fn(&Node) -> bool,
    take: &mut dyn FnMut(NodeId) -> bool,
) -> Option<Vec<(usize, NodeId)>> {
    let paints = match &clip.kind {
        NodeKind::Path { guide, .. } => !guide && clip.appearance.has_drawn_stroke(),
        NodeKind::Compound { .. } => clip.appearance.has_drawn_stroke(),
        NodeKind::Group { clip: false, .. } => clip.extras().clip_pieces,
        _ => false,
    };
    if !paints || opt.fill_only || opt.outline {
        return None;
    }
    let mut steps = vec![];
    let point = ClipStrokePoint { p, tol: opt.tol, with_type: false, stroke_art: false };
    clip_stroke_in(clip, point, symbols, admits, take, &mut steps).then_some(steps)
}

/// A click and its tolerance, with type strokes included outside the clipping region.
#[derive(Clone, Copy)]
struct ClipStrokePoint {
    p: Point,
    tol: f64,
    with_type: bool,
    /// Evaluated art made from the stroke part alone can paint with filled shapes.
    stroke_art: bool,
}

/// Walk the mask's strokes front first, keeping the path to the piece that `take` accepts.
fn clip_stroke_in(
    n: &Node,
    point: ClipStrokePoint,
    symbols: &SymbolBoxes,
    admits: &dyn Fn(&Node) -> bool,
    take: &mut dyn FnMut(NodeId) -> bool,
    steps: &mut Vec<(usize, NodeId)>,
) -> bool {
    if !n.visible || n.opacity <= 0.0 {
        return false;
    }
    if point.with_type && matches!(n.kind, NodeKind::Text(_)) {
        return paints_type_clip_stroke(n, point, symbols, admits) && take(n.id);
    }
    if point.with_type && n.extras().clip_pieces {
        if evaluates(n)
            && let Some(strokes) = n.clip_paint().stroke
            && let Some(art) = drawn_art(symbols, &strokes, false)
        {
            return drawn_clip_strokes(n, &art, point, symbols, admits, take, steps);
        }
    } else if let Some(art) = drawn_art(symbols, n, false) {
        return art.iter().any(|a| admits(a) && paints_stroke_at(a, point, admits)) && take(n.id);
    }
    if let NodeKind::Group { children, clip: false } = &n.kind {
        return children.iter().enumerate().rev().any(|(i, c)| {
            steps.push((i, c.id));
            let hit = admits(c) && clip_stroke_in(c, point, symbols, admits, take, steps);
            if !hit {
                steps.pop();
            }
            hit
        });
    }
    paints_stroke_at(n, point, admits) && take(n.id)
}

/// Walk evaluated stroke pieces and return the path to the accepted piece in the source mask.
fn drawn_clip_strokes(
    mask: &Node,
    art: &[Node],
    point: ClipStrokePoint,
    symbols: &SymbolBoxes,
    admits: &dyn Fn(&Node) -> bool,
    take: &mut dyn FnMut(NodeId) -> bool,
    steps: &mut Vec<(usize, NodeId)>,
) -> bool {
    let _off = DrawnOff::set();
    let point = ClipStrokePoint { stroke_art: true, ..point };
    let mut take_source = |id| {
        let mut path = vec![];
        if id != mask.id && (!path_to(mask, id, &mut path) || !path.iter().all(|(_, _, c)| admits(c))) {
            return false;
        }
        if !take(id) {
            return false;
        }
        steps.extend(path.into_iter().map(|(_, i, c)| (i, c.id)));
        true
    };
    art.iter().rev().any(|a| clip_stroke_in(a, point, symbols, admits, &mut take_source, &mut vec![]))
}

/// Test the paint of a type mask's stroke part, with its own and its items' geometry effects.
fn paints_type_clip_stroke(n: &Node, point: ClipStrokePoint, symbols: &SymbolBoxes, admits: &dyn Fn(&Node) -> bool) -> bool {
    let Some(strokes) = n.strokes_as_clip().then(|| n.clip_paint().stroke).flatten() else { return false };
    if let Some(art) = own_effects_art(&strokes, symbols, false) {
        return paints_stroke_at(&art, ClipStrokePoint { stroke_art: true, ..point }, admits);
    }
    painted_letters(&strokes, symbols).is_some_and(|art| paints_stroke_at(&art, ClipStrokePoint { stroke_art: false, ..point }, admits))
}

/// Test actual stroke paint on a path, compound path or group. Filled outlines of character
/// strokes count too, as do fills that come from evaluating the stroke part.
fn paints_stroke_at(n: &Node, point: ClipStrokePoint, admits: &dyn Fn(&Node) -> bool) -> bool {
    if !n.visible || n.opacity <= 0.0 {
        return false;
    }
    if let NodeKind::Group { children, clip: false } = &n.kind {
        return children.iter().any(|c| admits(c) && paints_stroke_at(c, point, admits));
    }
    let ClipStrokePoint { p, tol, with_type, stroke_art } = point;
    let stroke_fill = (stroke_art || with_type && n.extras().outlined_text_stroke) && n.appearance.has_drawn_fill();
    if !stroke_fill && !n.appearance.has_drawn_stroke() {
        return false;
    }
    let (bp, rule) = match &n.kind {
        NodeKind::Path { path, rule, guide: false, .. } => (path.to_bezpath(), *rule),
        NodeKind::Compound { rule, .. } => match n.stroke_path() {
            Some(bp) => (bp, *rule),
            None => return false,
        },
        _ => return false,
    };
    stroke_fill && (fill_contains(&bp, rule, p) || stroke_contains(&bp, 0.0, tol, p))
        || n.appearance.painted_strokes().any(|s| s.width > 0.0 && s.opacity > 0.0 && painted_stroke_hit(s, &bp, rule, p, tol))
}

/// Does isolation mode (`scope`) edit what `parent` holds: is `parent` the isolated container, or
/// the parent of the single object isolated? Then the selection tools hit the art that the
/// clipping mask of `parent` hides, and the Unlock submenu lists it (#3748). The reference
/// app's help says that the parts outside a clipping mask can still be edited
/// (<https://helpx.adobe.com/illustrator/desktop/manage-objects/edit-objects/edit-clipping-masks.html>).
fn edits_inside(parent: &Node, scope: Option<NodeId>) -> bool {
    scope.is_some_and(|s| s == parent.id || parent.children().is_some_and(|c| c.iter().any(|c| c.id == s)))
}

/// How a click in [`hit_children`] tests a clipping path: `editable_only` leaves out locked objects, and
/// `admits` says whether the click may hit an object inside the clipping path.
struct ClipClick<'a, 'd> {
    symbols: &'a SymbolBoxes<'d>,
    editable_only: bool,
    admits: &'a dyn Fn(&Node) -> bool,
}

/// What a click at `p` hits of `clip`, the clipping path of `parent` and its child `k`, before the art it
/// clips. `art` is the art of `parent` where its own geometry effects draw it.
fn child_clip_press(
    parent: &Node,
    k: usize,
    clip: &Node,
    art: Option<&[Node]>,
    p: Point,
    opt: HitOptions,
    click: &ClipClick<'_, '_>,
) -> Option<ClipPress> {
    let ClipClick { symbols, editable_only, admits } = *click;
    let doc = symbols.document();
    let drawn_clip = art.and_then(|drawn| drawn.first()).and_then(|a| a.clipping_path());
    if opt.area_type_interior
        && may_hit(parent, k, clip, p, opt, symbols, editable_only)
        && drawn_clip.is_none_or(|mask| !click_reaches_clipped(doc, mask, p, opt.outline))
        && let Some(press) = clip_type_press(clip, p, opt, symbols, admits)
    {
        return Some(press);
    }
    // The clipping mask's outline first, where it is drawn. Drawn art that does not clip as a
    // whole has the outlines of the clipping groups in it tested with it ([`art_hit`]).
    if art.is_some() {
        let takes = opt.clip_outlines && editable_only && may_reach(parent, k, clip, opt, editable_only);
        let drawn_clip = drawn_clip.filter(|_| takes)?;
        // Drawn art stands for the whole clipping path.
        return clip_outline(doc, drawn_clip, p, opt, admits).map(|(kind, _)| (kind, vec![]));
    }
    if !may_hit(parent, k, clip, p, opt, symbols, editable_only) {
        return None;
    }
    clip_outline_hit(clip, p, opt, symbols, editable_only, admits)
}

/// The hit for a press on clipping path `clip`, whose container `chain` leads to.
fn clip_press_hit(clip: &Node, (kind, steps): ClipPress, chain: &mut Vec<NodeId>) -> Hit {
    chain.push(clip.id);
    chain.extend(steps.iter().map(|(_, id)| *id));
    let leaf = steps.last().map_or(clip.id, |(_, id)| *id);
    Hit { leaf, ancestry: chain.clone(), kind, contents_of: None, layers: 1 }
}

fn hit_children(
    parent: &Node,
    p: Point,
    opt: HitOptions,
    symbols: &SymbolBoxes,
    skip: &dyn Fn(NodeId) -> bool,
    chain: &mut Vec<NodeId>,
    editable_only: bool,
) -> Option<Hit> {
    let children = parent.children()?;
    let clip_at = parent.clipping_path_index();
    let clip = clip_at.and_then(|k| children.get(k).map(|c| (k, c)));
    // A template layer keeps its masks in Outline view ([`MasksKept`]).
    let _kept = MasksKept::enter(parent, opt.ignore_layer_preview);
    // The selection tools in isolation mode within a clip group (or a layer with a clipping mask)
    // hit what it holds outside its clipping mask too.
    let edited = clip.is_some() && opt.clip_outlines && editable_only && edits_inside(parent, opt.scope);
    // A group, layer or live object whose own geometry effects reshape what it holds hits where that
    // art is drawn.
    let near = |b: Rect| b.inflate(opt.tol, opt.tol).contains(p);
    let art = if edited || edits_sources(parent, opt.scope) { None } else { drawn_art_near(symbols, parent, opt.outline, near) };
    let admits = |c: &Node| opt.reaches_visible(c, editable_only) && !skip(c.id);
    let click = ClipClick { symbols, editable_only, admits: &admits };
    if let Some((k, clip)) = clip.filter(|(_, clip)| !skip(clip.id))
        && let Some(press) = child_clip_press(parent, k, clip, art.as_deref().map(Vec::as_slice), p, opt, &click)
    {
        return Some(clip_press_hit(clip, press, chain));
    }
    if let Some(art) = art {
        return drawn_hit(parent, &art, p, opt, symbols, skip, chain, editable_only);
    }
    // Elsewhere a clip group (or a layer with a clipping mask) only hits inside it, except in
    // Outline view, which draws its art whole ([`click_reaches_clipped`]).
    if let Some((_, clip)) = clip
        && !edited
        && !click_reaches_clipped(symbols.document(), clip, p, opt.outline)
    {
        return None;
    }
    // The clipping mask's strokes, drawn over the art it clips.
    if let Some((k, clip)) = clip
        && !skip(clip.id)
        && may_hit(parent, k, clip, p, opt, symbols, editable_only)
        && let Some(steps) = clip_stroke_hit(clip, p, opt, symbols, &admits, &mut |_| true)
    {
        return Some(clip_press_hit(clip, (HitKind::Stroke, steps), chain));
    }
    let area = compound_area(symbols, parent, opt);
    if area.as_deref().is_some_and(|art| !area_hits(art, p, opt, symbols)) {
        return None;
    }
    for i in hit_order(parent, children, p) {
        let Some(c) = children.get(i) else { continue };
        if !may_hit(parent, i, c, p, opt, symbols, editable_only) || skip(c.id) {
            continue;
        }
        chain.push(c.id);
        // A sublayer whose Preview is off is clicked in outline, like an outline view.
        let opt = opt.inside(c);
        let hit = plain(Some(i) == clip_at, || match &c.kind {
            NodeKind::Layer { .. } | NodeKind::Group { .. } | NodeKind::Intertwine { .. } => {
                hit_children(c, p, opt, symbols, skip, chain, editable_only)
            }
            // Edit Contents: the envelope's content hits, undistorted.
            NodeKind::Envelope { editing: true, .. } => hit_children(c, p, opt, symbols, skip, chain, editable_only),
            // A blend's key objects first, where it draws them ([`moved_keys`]): Direct and
            // Group Selection pick them. Its steps hit as the blend.
            NodeKind::Blend { .. } => {
                let key_hit = {
                    let _art_only = LiveArtOnly::set(opt);
                    hit_children(moved_keys(symbols, c, opt).as_deref().unwrap_or(c), p, opt, symbols, skip, chain, editable_only)
                };
                key_hit.or_else(|| {
                    hit_leaf(c, p, opt, symbols).map(|kind| Hit { leaf: c.id, ancestry: chain.clone(), kind, contents_of: None, layers: 1 })
                })
            }
            _ => hit_leaf(c, p, opt, symbols).map(|kind| Hit { leaf: c.id, ancestry: chain.clone(), kind, contents_of: None, layers: 1 }),
        });
        if hit.is_some() {
            return hit;
        }
        chain.pop();
    }
    if let Some(kind) = own_fill_hit(parent, p, opt, symbols)
        && own_fill_counts(parent, skip)
    {
        return Some(Hit { leaf: parent.id, ancestry: chain.clone(), kind, contents_of: None, layers: 1 });
    }
    let art = area.as_deref().filter(|_| !skip(parent.id))?;
    let kind = area_fallback_hit(parent, art, p, opt, symbols, editable_only)?;
    Some(Hit { leaf: parent.id, ancestry: chain.clone(), kind, contents_of: None, layers: 1 })
}

/// With [`HitOptions::hides_below`], what a click at `p` hits of the own fills of `n`, a group or
/// layer, which paint the shapes of its members whatever those members paint ([`image_paint`]).
/// `None` for other objects, for a compound shape, whose area its fills paint ([`compound_area`]),
/// for a Shaper group, and for a container that holds the object looked at ([`AroundHidden`]). The
/// fills without effects paint the same shapes, so one that hides what is below it
/// ([`HitOptions::hides_with`]) does so in each of them. A fill with effects hides by its own shapes,
/// in a clip group or a clipping layer only inside its clipping path.
fn own_fill_hit(n: &Node, p: Point, opt: HitOptions, symbols: &SymbolBoxes) -> Option<HitKind> {
    let container = matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && !n.is_compound_shape() && n.extras().shaper.is_none();
    if !opt.hides_below || opt.outline || opt.path_only || !container || !opt.own_fill_may_hide(&n.appearance) || AroundHidden::holds(n.id) {
        return None;
    }
    let plain_hides = n.appearance.items.iter().any(|i| i.effects().is_empty() && opt.hides_with(i));
    let hides = |item: &AppearanceItem| if item.effects().is_empty() { plain_hides } else { opt.hides_with(item) };
    let painted = image_paint(Some(symbols.document()), n);
    let shown = || n.clipping_path().is_none_or(|clip| click_reaches_clipped(symbols.document(), clip, p, false));
    (painted.iter().any(|(bp, rule, item)| hides(item) && fill_contains(bp, *rule, p)) && shown()).then_some(HitKind::Fill)
}

/// Can art with the id of group or layer `n`, its own fills or the area it draws its members as, hide
/// the object looked at ([`AroundHidden`])? Not when `n` holds that object, or one that `skip` passes
/// over, whose shape it paints too.
fn own_fill_counts(n: &Node, skip: &dyn Fn(NodeId) -> bool) -> bool {
    !AroundHidden::holds(n.id) && n.try_walk(&mut |c| if skip(c.id) { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }).is_continue()
}

/// Tests whether `p` lies on or inside the evaluated compound area. With Path Only the whole area,
/// filled or not, admits clicks on member paths; otherwise an unfilled area admits them only with
/// [`HitOptions::unfilled_interiors`].
fn area_hits(art: &[Node], p: Point, opt: HitOptions, symbols: &SymbolBoxes) -> bool {
    let gate = HitOptions { path_only: false, unfilled_interiors: opt.unfilled_interiors || opt.path_only, ..opt };
    area_hit(art, p, gate, symbols).is_some()
}

/// Returns the shape's own hit where no member hits. Members skipped by Select Behind can still
/// prevent a hit on the shape itself.
fn area_fallback_hit(parent: &Node, art: &[Node], p: Point, opt: HitOptions, symbols: &SymbolBoxes, editable_only: bool) -> Option<HitKind> {
    let kind = area_hit(art, p, opt, symbols)?;
    let member_under = parent
        .children()?
        .iter()
        .enumerate()
        .any(|(i, c)| may_hit(parent, i, c, p, opt, symbols, editable_only) && object_hit(c, p, opt, symbols, editable_only));
    (!member_under).then_some(kind)
}

/// What a click at `p` hits in `art`, the art compound shape [`compound_area`] gives: the kind of
/// the topmost hit, whichever object of the art it is on. `None` when it hits none of it.
fn area_hit(art: &[Node], p: Point, opt: HitOptions, symbols: &SymbolBoxes) -> Option<HitKind> {
    let _off = DrawnOff::set();
    let mut kind = None;
    art.iter().rev().any(|a| {
        art_hit(a, p, opt, symbols, &mut |_, k| {
            kind = Some(k);
            true
        })
    });
    kind
}

/// What a click at `p` hits in `art`, the art that group or layer `parent` draws with its own
/// geometry effects ([`drawn_art`]): the member of `parent` that the topmost object of the art hit
/// there is drawn from, found by its id, at the depth [`hit_children`] gives it, or `parent` itself,
/// when it is not a layer, for art of its own (its own fills and strokes). Where that member can't be hit (hidden, locked,
/// skipped, a guide, a Shaper group's part that isn't shown), the click goes on to the art below.
#[allow(clippy::too_many_arguments)]
fn drawn_hit(
    parent: &Node,
    art: &[Node],
    p: Point,
    opt: HitOptions,
    symbols: &SymbolBoxes,
    skip: &dyn Fn(NodeId) -> bool,
    chain: &mut Vec<NodeId>,
    editable_only: bool,
) -> Option<Hit> {
    let _off = DrawnOff::set();
    let mut found = None;
    let mut accept = |id: NodeId, kind: HitKind| {
        found = member_chain(parent, id, opt, skip, editable_only).map(|path| (path, kind));
        found.is_some()
    };
    if !art.iter().rev().any(|a| art_hit(a, p, opt, symbols, &mut accept)) {
        return None;
    }
    let (path, kind) = found?;
    let leaf = path.last().copied().unwrap_or(parent.id);
    chain.extend(path);
    Some(Hit { leaf, ancestry: chain.clone(), kind, contents_of: None, layers: 1 })
}

/// The ids from a child of `parent` down to its member `id`, when a click may hit each of them
/// ([`may_reach`], and not passed over by `skip`); empty when `id` is `parent` itself, `parent` is
/// not a layer and `skip` does not pass over it. `None` otherwise, and when `id` is not in `parent`.
fn member_chain(parent: &Node, id: NodeId, opt: HitOptions, skip: &dyn Fn(NodeId) -> bool, editable_only: bool) -> Option<Vec<NodeId>> {
    // A layer's own fills and strokes are not an object to select, but its fills hide what is below.
    if id == parent.id {
        let counts = if opt.hides_below { own_fill_counts(parent, skip) } else { !skip(id) && !parent.is_layer() };
        return counts.then(Vec::new);
    }
    let mut steps = vec![];
    if !path_to(parent, id, &mut steps) {
        return None;
    }
    // Each step with the options of the containers around it, as [`art_hit`] goes down.
    let mut opt = opt;
    let reachable = steps.iter().all(|(n, i, c)| {
        let reaches = may_reach(n, *i, c, opt, editable_only) && !skip(c.id);
        opt = opt.inside(c);
        reaches
    });
    // The own fills of a group or layer in it.
    let container = steps.last().map(|(_, _, c)| *c).filter(|c| matches!(c.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }));
    if opt.hides_below && container.is_some_and(|c| !own_fill_counts(c, skip)) {
        return None;
    }
    reachable.then(|| steps.iter().map(|(_, _, c)| c.id).collect())
}

/// Each container from `n` down to its member `id`, with the index and the child it holds on the
/// way, into `path`. `false` when `id` is not in `n`.
fn path_to<'a>(n: &'a Node, id: NodeId, path: &mut Vec<(&'a Node, usize, &'a Node)>) -> bool {
    for (i, c) in n.children().into_iter().flatten().enumerate() {
        path.push((n, i, c));
        if c.id == id || path_to(c, id, path) {
            return true;
        }
        path.pop();
    }
    false
}

/// The locked object [`locked_objects_at`] lists for member `id` of `parent`: the outermost object
/// with its own lock on, from a child of `parent` down to `id`, when a click may reach each of them
/// ([`may_reach`] with locked objects counted) and none is a locked or template layer, as
/// [`locked_children`] goes down. `None` otherwise.
fn locked_member(parent: &Node, id: NodeId, opt: HitOptions) -> Option<NodeId> {
    let mut steps = vec![];
    if !path_to(parent, id, &mut steps) {
        return None;
    }
    for (n, i, c) in steps {
        if !may_reach(n, i, c, opt, false) || c.is_layer() && (c.locked || c.is_template()) {
            return None;
        }
        if c.locked {
            return Some(c.id);
        }
    }
    None
}

/// Does a click at `p` hit an object of `art` (the art [`drawn_art`] gives) that `accept` takes? The
/// objects are tried front first, the members of an Intertwine group in the order they are drawn at
/// `p` ([`hit_order`]), and `accept` is given the id and the hit kind of each object hit until it
/// takes one. The art of a symbol instance ([`crate::NodeExtras::drawn_instance`]) is one object with
/// the instance's id.
fn art_hit(n: &Node, p: Point, opt: HitOptions, symbols: &SymbolBoxes, accept: &mut dyn FnMut(NodeId, HitKind) -> bool) -> bool {
    if n.extras().drawn_instance {
        let opt = HitOptions { clip_outlines: false, ..opt };
        return pieces_hit(n, p, opt, symbols, &mut |_, kind| accept(n.id, kind));
    }
    pieces_hit(n, p, opt, symbols, accept)
}

/// [`art_hit`] with `accept` given the ids that the objects in `n` have, also in the art of an instance.
fn pieces_hit(n: &Node, p: Point, opt: HitOptions, symbols: &SymbolBoxes, accept: &mut dyn FnMut(NodeId, HitKind) -> bool) -> bool {
    if !opt.reaches_visible(n, false) {
        return false;
    }
    // In Outline view (here, also on a layer whose Preview is off) a clip group's art reaches past
    // its clipping path ([`click_reach`]). A layer with Preview off is clicked in outline, as
    // [`hit_children`] clicks it.
    let opt = opt.inside(n);
    let reach = if opt.outline { click_reach(n, symbols, opt) } else { with_outlined(n, symbols, opt, n.reach_bounds_with(symbols)) };
    if !edits_contents(n)
        && n.extras().shaper.is_none()
        && reach.is_some_and(|b| !b.inflate(opt.tol, opt.tol).contains(p))
        && !inlines_pass_reach(n, opt, symbols)
    {
        return false;
    }
    match &n.kind {
        NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } | NodeKind::Intertwine { children } => {
            let _kept = MasksKept::enter(n, opt.ignore_layer_preview);
            if let Some(clip) = n.clipping_path() {
                // The selection tools take a clipping path on its outline before the art it clips,
                // as [`hit_children`] does.
                let shown = |c: &Node| opt.reaches_visible(c, false);
                if shown(clip)
                    && let Some((kind, steps)) = clip_type_press(clip, p, opt, symbols, &shown)
                    && accept(steps.last().map_or(clip.id, |(_, id)| *id), kind)
                {
                    return true;
                }
                // A piece of the clipping path first, then the path it stands for.
                let accept_press = |(kind, steps): ClipPress| steps.last().is_some_and(|(_, id)| accept(*id, kind)) || accept(clip.id, kind);
                if opt.clip_outlines && clip.visible && clip_outline(symbols.document(), clip, p, opt, &shown).is_some_and(accept_press) {
                    return true;
                }
                let mut accept_paint = |id, kind| accept(id, kind) || id != clip.id && accept(clip.id, kind);
                if clip_background_hit(clip, p, opt, symbols, false, &shown, &mut accept_paint).is_some() {
                    return true;
                }
                if !click_reaches_clipped(symbols.document(), clip, p, opt.outline) {
                    return false;
                }
                // A piece that effects made of the clipping path stands for that path.
                let mut take = |id: NodeId| accept(id, HitKind::Stroke) || id != clip.id && accept(clip.id, HitKind::Stroke);
                if shown(clip) && clip_stroke_hit(clip, p, opt, symbols, &shown, &mut take).is_some() {
                    return true;
                }
            }
            let clip = n.clipping_path_index();
            hit_order(n, children, p).any(|i| {
                let _mask = (Some(i) == clip).then(InMask::set);
                // A group with the id of the group or layer drawn holds one of its own fills, at that
                // fill's opacity, which counts also where that of the group or layer does not.
                let shows = |c: &Node| opt.hides_below && c.id == n.id && !opt.paints_over(c.opacity, c.blend);
                children.get(i).is_some_and(|c| !shaper_hides(n, i, None) && !shows(c) && art_hit(c, p, opt, symbols, accept))
            }) || own_fill_hit(n, p, opt, symbols).is_some_and(|kind| accept(n.id, kind))
        }
        _ => hit_leaf(n, p, opt, symbols).is_some_and(|kind| accept(n.id, kind)),
    }
}

/// The order a click at `p` tries the children of `parent` in, front first: their stacking order
/// from the top, except that in an Intertwine group the members are tried in the order they are
/// drawn at `p`, from the top ([`crate::intertwine::tier_at`]), and that a clip group's or clipping
/// layer's clipping path is tried last, wherever it sits, as its fill is drawn behind the art (its
/// strokes, drawn over the art, are tried before: [`clip_stroke_hit`]).
fn hit_order<'a>(parent: &Node, children: &'a [std::sync::Arc<Node>], p: Point) -> impl Iterator<Item = usize> + 'a {
    let mut order: Vec<usize> = top_down(children, parent.clipping_path_index()).map(|(i, _)| i).collect();
    if matches!(parent.kind, NodeKind::Intertwine { .. }) {
        let tier = |i: usize| children.get(i).map_or(0, |c| crate::intertwine::tier_at(c, p));
        order.sort_by_cached_key(|i| std::cmp::Reverse((tier(*i), *i)));
    }
    order.into_iter()
}

/// `children` with their indices from the top, as clicks try them: `clip`, a clip group's or
/// clipping layer's clipping path, last, wherever it sits, as its fill is drawn behind the art.
/// Clicks try its strokes before `children` ([`clip_stroke_hit`]).
fn top_down(children: &[std::sync::Arc<Node>], clip: Option<usize>) -> impl Iterator<Item = (usize, &std::sync::Arc<Node>)> {
    let clip = clip.and_then(|k| children.get(k).map(|c| (k, c)));
    children.iter().enumerate().rev().filter(move |(i, _)| clip.is_none_or(|(k, _)| k != *i)).chain(clip)
}

/// A click on the strokes of a path or compound path `n` along `bp`: what any visible stroke
/// paints there (arrowheads, alignment, width profile, projecting caps, miter spikes), else its
/// outline within the tolerance. Outline mode hits the outline only.
fn hit_stroke(n: &Node, bp: &craft_geom::BezPath, rule: craft_geom::FillRule, p: Point, opt: HitOptions) -> Option<HitKind> {
    if opt.fill_only {
        return None;
    }
    if !opt.outline && n.appearance.stroke_hit(bp, rule, p, opt.tol) {
        return Some(HitKind::Stroke);
    }
    stroke_contains(bp, 0.0, opt.tol, p).then_some(HitKind::Outline)
}

/// Check the body without assembling a `BezPath`. Near an end or joint, the caller uses the
/// full stroke check for non-round caps or joins: Butt and Bevel can reject a radial body hit,
/// while Miter and Square can extend beyond it.
fn near_path_body(path: &PathData, p: Point, radius: f64, decoration_reach: f64) -> Option<(bool, bool)> {
    if !radius.is_finite() || radius < 0.0 || !decoration_reach.is_finite() || decoration_reach < 0.0 {
        return None;
    }
    let radius_sq = radius * radius;
    let decoration_sq = decoration_reach * decoration_reach;
    let mut near_decoration = false;
    for sp in &path.subpaths {
        // A closed lone anchor has no segment, and a cap can draw a dot on it: the full check
        // decides a click near it.
        if sp.closed
            && sp.segment_count() == 0
            && let Some(a) = sp.anchors.first()
            && (a.p - p).hypot2() <= radius_sq.max(decoration_sq)
        {
            near_decoration = true;
        }
        for i in 0..sp.segment_count() {
            let c = sp.segment(i);
            if decoration_reach > 0.0 && !near_decoration && ([c.p0, c.p3].iter().any(|q| (*q - p).hypot2() <= decoration_sq)) {
                near_decoration = true;
            }
            let controls = [c.p0, c.p1, c.p2, c.p3];
            if controls.iter().all(|q| q.x < p.x - radius)
                || controls.iter().all(|q| q.x > p.x + radius)
                || controls.iter().all(|q| q.y < p.y - radius)
                || controls.iter().all(|q| q.y > p.y + radius)
            {
                continue;
            }
            let seg = if sp.segment_is_line(i) { PathSeg::Line(craft_geom::kurbo::Line::new(c.p0, c.p3)) } else { PathSeg::Cubic(c) };
            if seg.nearest(p, 1e-9).distance_sq <= radius_sq {
                if craft_geom::bez::has_length(&seg) {
                    return Some((true, near_decoration));
                }
                // A zero-length segment can still hit as an outline, though a painted stroke
                // needs a segment with direction. Let the existing check decide its hit kind.
                near_decoration = true;
            }
        }
    }
    Some((false, near_decoration))
}

#[cfg(test)]
thread_local! {
    /// How many objects [`hit_leaf`] tested on this thread.
    static LEAVES_TESTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What a click at `p` hits on leaf object `n`: its outline, strokes and fills, its frame or its
/// bounds, by kind. Raster effects (drop shadows, glows, blurs) do not take clicks: the area they
/// paint beyond the object is left out here and in [`cull_reach`], so a click there reaches the
/// object under it. Except in outline, a path or compound path with geometry effects, or a live object
/// with geometry effects of its own, is hit by the art they draw ([`drawn_art`]), its own geometry
/// only where that art lies.
fn hit_leaf(n: &Node, p: Point, opt: HitOptions, symbols: &SymbolBoxes) -> Option<HitKind> {
    if opt.fill_only && (opt.path_only || opt.outline || n.is_guide()) {
        return None;
    }
    hit_leaf_at(n, p, opt, symbols).filter(|kind| !opt.fill_only || *kind == HitKind::Fill || opt.hides_below && *kind == HitKind::Bounds)
}

/// Whether `p` hits the trimmed outline of `s` on `path`, for a stroke whose whole outline `p` hits.
/// `None` when trimming is off on this thread or no curved segment of `path` can have an inner lobe;
/// the curvature is checked on the subpaths before the full stroke is assembled.
fn trimmed_path_stroke_hit(path: &PathData, s: &StrokeLayer, rule: FillRule, p: Point, tol: f64) -> Option<bool> {
    let (trimmed_hit, _, active, may_trim) = TRIMMED_STROKE_HIT.get()?;
    let curved = || path.subpaths.iter().any(|sp| (0..sp.segment_count()).any(|i| !sp.segment_is_line(i) && may_trim(sp.segment(i), s.width / 2.0)));
    if !active() || !curved() {
        return None;
    }
    trimmed_hit(s, &path.to_bezpath(), rule, p, tol)
}

/// What a click at `p` hits in `art`, the art leaf object `n` draws with its geometry effects
/// ([`drawn_art`]). As without such effects, that of a placed document is hit anywhere in its box, and
/// so is that of a blend or an envelope with the default options; with
/// [`HitOptions::painted_live_art_only`] the latter two are hit where they paint and count toward the
/// [`ArtWalk`] limit.
fn drawn_leaf_hit(n: &Node, art: &[Node], p: Point, opt: HitOptions, symbols: &SymbolBoxes) -> Option<HitKind> {
    let _off = DrawnOff::set();
    let by_box = match &n.kind {
        NodeKind::PlacedDocument(_) => true,
        NodeKind::Blend { .. } | NodeKind::Envelope { .. } => !opt.painted_live_art_only && !opt.fill_only && !opt.path_only,
        NodeKind::Mesh(m) if opt.hides_below && mesh_shows_below(m) => return None,
        NodeKind::Mesh(_) if opt.path_only => return on_painted_edge(art, p, opt, symbols).then_some(HitKind::Outline),
        _ => false,
    } && !draws_copies(n);
    if by_box && art.iter().any(|a| a.geometric_bounds_with(symbols).is_some_and(|b| b.inflate(opt.tol, opt.tol).contains(p))) {
        return Some(HitKind::Bounds);
    }
    let painted = opt.painted_live_art_only && matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. });
    let _charge = painted.then(ArtWalk::charge);
    let _art_only = if painted { LiveArtOnly::set(opt) } else { None };
    art.iter().rev().find_map(|a| hit_any(a, p, opt, symbols))
}

/// Is `p` within the tolerance of the edge of the area that `art`, the drawn art of a mesh, paints as a
/// whole: on the art, with a point off it the tolerance away, or beside the nearest point of an edge, a
/// corner or a crossing of two edges that lies within the tolerance? The art is made of adjoining pieces,
/// whose shared edges are not an outline of the mesh. Nor is a gap narrower than a seam, so a narrow
/// notch between two pieces counts from where it is wider.
fn on_painted_edge(art: &[Node], p: Point, opt: HitOptions, symbols: &SymbolBoxes) -> bool {
    let on = |p: Point, tol: f64| art.iter().any(|a| hit_any(a, p, HitOptions { path_only: false, tol, ..opt }, symbols).is_some());
    // `steps` points around `q`.
    let around = |q: Point, radius: f64, steps: u32| {
        (0..steps).map(move |i| q + craft_geom::Vec2::from_angle(f64::from(i) * std::f64::consts::TAU / f64::from(steps)) * radius)
    };
    // How far off a piece still counts as on it, which closes the seams between the pieces, also with
    // no tolerance.
    let seam = (opt.tol * 0.1).max(1e-4);
    if !on(p, opt.tol) {
        return false;
    }
    if around(p, opt.tol, 8).any(|q| !on(q, seam)) {
        return true;
    }
    // The points above miss an edge that only just comes within the tolerance. Past the nearest point of
    // such an edge the art ends, both right there and farther than a seam: right past a shared edge the
    // next piece goes on, also where the outline is close behind it, and past a seam the art does.
    let beside = 2.0 * seam;
    let half = opt.tol + beside;
    let pieces = painted_pieces(art, seam, |reach| reach.inflate(half, half).contains(p));
    // The pieces in each cell of a grid over the points tested below, so that many small pieces do not
    // each look at all the others. A piece over many cells is in `wide` instead.
    let side = pieces.len().isqrt().clamp(1, 64);
    let cell = |at: f64, middle: f64| (((at - middle) / half + 1.0) / 2.0 * side as f64).clamp(0.0, (side - 1) as f64) as usize;
    let mut cells: Vec<Vec<usize>> = vec![vec![]; side * side];
    let mut wide = vec![];
    for (i, (_, _, reach)) in pieces.iter().enumerate() {
        let (x0, x1, y0, y1) = (cell(reach.x0, p.x), cell(reach.x1, p.x), cell(reach.y0, p.y), cell(reach.y1, p.y));
        if (x1 - x0 + 1) * (y1 - y0 + 1) > 16 {
            wide.push(i);
            continue;
        }
        for y in y0..=y1 {
            for x in x0..=x1 {
                cells[y * side + x].push(i);
            }
        }
    }
    // The piece last found under a point is tried first: it mostly covers the next point too, where many
    // copies lie on each other.
    let last = std::cell::Cell::new(0);
    let painted = |q: Point, seam: f64| {
        let covers = |i: usize| {
            pieces.get(i).is_some_and(|(bp, rule, reach)| reach.contains(q) && (fill_contains(bp, *rule, q) || stroke_contains(bp, 0.0, seam, q)))
        };
        let found = || wide.iter().chain(&cells[cell(q.y, p.y) * side + cell(q.x, p.x)]).copied().find(|i| covers(*i));
        covers(last.get()) || found().inspect(|i| last.set(*i)).is_some()
    };
    let close_radius = 2e-4;
    let ends_at = |q: Point, steps: u32| {
        let mut past = around(q, close_radius, steps).zip(around(q, beside, steps));
        past.any(|(close, far)| !painted(close, 1e-4) && !painted(far, seam))
    };
    let mut edges: Vec<(PathSeg, Rect)> = vec![];
    for seg in pieces.iter().flat_map(|(bp, ..)| bp.segments()) {
        let near = seg.nearest(p, 1e-9);
        if near.distance_sq.sqrt() > opt.tol {
            continue;
        }
        if ends_at(seg.eval(near.t), 16) {
            return true;
        }
        edges.push((seg, control_box(&seg)));
    }
    if edges.is_empty() {
        return false;
    }
    // Where pieces overlap, each can cover the nearest point of the other's edge. The part of an edge that
    // is outline then starts at a corner or where another edge crosses it, and that can be the point of the
    // outline nearest to `p`.
    let within = |q: Point| (q - p).hypot() <= opt.tol;
    // Many directions find a notch however it is turned. Few, with a small margin, rule out most covered points.
    let outline_at = |q: Point| within(q) && around(q, close_radius, 16).any(|close| !painted(close, 1e-5)) && ends_at(q, 128);
    edges.iter().any(|(seg, _)| outline_at(seg.start()))
        || any_crossing(edges, outline_at)
        // A narrow notch is no wider than a seam at its corner, but can be the tolerance away from `p`.
        || around(p, opt.tol, 360).any(|q| !painted(q, seam) && !on(q, seam))
}

/// How many pairs of edges [`any_crossing`] looks for crossings in.
const MAX_CROSSED_EDGES: usize = 4096;

/// How many pairs that can't cross [`any_crossing`] passes over in the time it looks at one that can.
const PASSED_PER_CROSSED: usize = 64;

/// Returns true if `found` accepts a crossing away from both segment ends. The search sorts `edges`
/// by their boxes and removes adjacent copies of the same segment in either direction. It checks up to
/// [`MAX_CROSSED_EDGES`] pairs from left to right. It counts [`PASSED_PER_CROSSED`] pairs as one if
/// they lie apart ([`lie_apart`]), run parallel as lines, or are lines that share an end.
fn any_crossing(mut edges: Vec<(PathSeg, Rect)>, found: impl Fn(Point) -> bool) -> bool {
    /// A crossing this near an end of an edge is that end (document units).
    const AT_END: f64 = 1e-6;
    // Lines this far from the same direction, as the sine of the angle between them, run side by side.
    const PARALLEL: f64 = 1e-9;
    let no_crossing = |a: &Line, b: &Line| {
        let (along_a, along_b) = (a.p1 - a.p0, b.p1 - b.p0);
        a.p0 == b.p0 || a.p0 == b.p1 || a.p1 == b.p0 || a.p1 == b.p1 || along_a.cross(along_b).abs() <= PARALLEL * along_a.hypot() * along_b.hypot()
    };
    edges.sort_by(|(_, a), (_, b)| {
        a.x0.total_cmp(&b.x0).then_with(|| a.y0.total_cmp(&b.y0)).then_with(|| a.x1.total_cmp(&b.x1)).then_with(|| a.y1.total_cmp(&b.y1))
    });
    edges.dedup_by(|(a, _), (b, _)| *a == *b || *a == b.reverse());
    let mut left = MAX_CROSSED_EDGES * PASSED_PER_CROSSED;
    let mut at = vec![];
    for (i, (a, a_box)) in edges.iter().enumerate() {
        for (b, b_box) in edges.iter().skip(i + 1).take_while(|(_, b_box)| b_box.x0 <= a_box.x1) {
            let apart = !boxes_meet(*a_box, *b_box)
                || matches!((a, b), (PathSeg::Line(a), PathSeg::Line(b)) if no_crossing(a, b))
                || lie_apart(&a.to_cubic(), &b.to_cubic())
                || lie_apart(&b.to_cubic(), &a.to_cubic());
            let Some(rest) = left.checked_sub(if apart { 1 } else { PASSED_PER_CROSSED }) else { return false };
            left = rest;
            if apart {
                continue;
            }
            at.clear();
            boundary_meetings(a, b, &mut at);
            let away = |q: &Point| [a.start(), a.end(), b.start(), b.end()].iter().all(|e| (*e - *q).hypot() > AT_END);
            if at.iter().map(|t| a.eval(*t)).filter(away).any(&found) {
                return true;
            }
        }
    }
    false
}

/// The filled paths and compound paths in `art`, with their subpaths closed, each with its fill rule
/// and its box grown by `margin`. Only those whose grown box `near` accepts are kept.
fn painted_pieces(art: &[Node], margin: f64, near: impl Fn(Rect) -> bool) -> Vec<(BezPath, FillRule, Rect)> {
    let mut pieces = Vec::new();
    for a in art {
        a.walk(&mut |n| {
            let (bp, rule) = match &n.kind {
                NodeKind::Path { path, rule, .. } => (path.to_bezpath(), *rule),
                NodeKind::Compound { children, rule } => (crate::node::presized_bezpath(children.iter().filter_map(|c| c.path_data())), *rule),
                _ => return,
            };
            if !n.visible || !n.appearance.has_visible_fill() || bp.elements().is_empty() {
                return;
            }
            let bp = close_open_subpaths(&bp).into_owned();
            let reach = bp.bounding_box().inflate(margin, margin);
            if near(reach) {
                pieces.push((bp, rule, reach));
            }
        });
    }
    pieces
}

/// Does the line `segs` (in `bounds`) cross the edge of the area that `art`, the drawn art of a mesh,
/// paints as a whole, touch it or run along it? As in [`on_painted_edge`], the edges that adjoining pieces
/// share do not count: a segment crosses the edge where it is painted in one part and not in another.
fn crosses_painted_edge(art: &[Node], segs: &[(Point, Point)], bounds: Rect) -> bool {
    /// How near the edge a segment touches it (document units).
    const TOUCH: f64 = 1e-3;
    let pieces = painted_pieces(art, 2.0 * TOUCH, |reach| segs_meet_box(segs, bounds, reach));
    // Is the line from `a` to `b` painted all along, or nowhere? `None` when it is painted in part.
    let painted = |a: Point, b: Point| {
        let mut spans: Vec<(f64, f64)> = pieces
            .iter()
            .filter(|(_, _, reach)| reach.contains(a) || cut_segment(a, b, *reach).is_some())
            .flat_map(|(bp, rule, _)| painted_spans(bp, *rule, a, b))
            .collect();
        spans.sort_by(|x, y| x.0.total_cmp(&y.0));
        // Closes the seams between the pieces.
        let slack = 0.1 * TOUCH / (b - a).hypot();
        let mut end = 0.0_f64;
        for &(from, to) in &spans {
            if from > end + slack {
                return None;
            }
            end = end.max(to);
        }
        if spans.is_empty() { Some(false) } else { (end >= 1.0 - slack).then_some(true) }
    };
    // A little past both ends of each segment and to both sides of it, so that one that ends on the edge
    // or runs along it counts.
    segs.iter().any(|&(a, b)| {
        let along = if a == b { craft_geom::Vec2::new(TOUCH, 0.0) } else { (b - a).normalize() * TOUCH };
        let side = craft_geom::Vec2::new(-along.y, along.x);
        let left = painted(a - along + side, b + along + side);
        left.is_none() || left != painted(a - along - side, b + along - side)
    })
}

/// The parts of the line from `a` to `b` inside `bp`, whose subpaths are closed, by `rule`: where each
/// starts and ends, from 0 at `a` to 1 at `b`.
fn painted_spans(bp: &BezPath, rule: FillRule, a: Point, b: Point) -> Vec<(f64, f64)> {
    let line = Line::new(a, b);
    let mut cuts = vec![0.0, 1.0];
    if a != b {
        cuts.extend(bp.segments().flat_map(|seg| seg.intersect_line(line)).map(|x| x.line_t).filter(|t| *t > 0.0 && *t < 1.0));
    }
    cuts.sort_by(f64::total_cmp);
    let parts = cuts.windows(2).map(|w| (w[0], w[1]));
    parts.filter(|&(from, to)| to > from && fill_contains(bp, rule, line.eval((from + to) / 2.0))).collect()
}

fn hit_leaf_at(n: &Node, p: Point, opt: HitOptions, symbols: &SymbolBoxes) -> Option<HitKind> {
    #[cfg(test)]
    LEAVES_TESTED.with(|c| c.set(c.get() + 1));
    // A path, compound path or live object whose geometry effects reshape it is hit where its art is
    // drawn, and not where its own geometry no longer paints.
    let near = |b: Rect| b.inflate(opt.tol, opt.tol).contains(p);
    if let Some(art) = drawn_art_near(symbols, n, opt.outline || opt.type_path_only && matches!(n.kind, NodeKind::Text(_)), near) {
        return drawn_leaf_hit(n, &art, p, opt, symbols);
    }
    match &n.kind {
        NodeKind::Path { path, rule, .. } => {
            let has_fill = opt.hits_fill(&n.appearance);
            if opt.fill_only {
                return (has_fill && fill_contains(&path.to_bezpath(), *rule, p)).then_some(HitKind::Fill);
            }
            let interior = !has_fill && path.subpaths.iter().any(|sp| sp.closed);
            let inside = || interior.then(|| unfilled_inside(n, opt, || fill_contains(&closed_subpaths_at([path], p), *rule, p))).flatten();
            if opt.outline
                && let Some((hit, needs_full_check)) = near_path_body(path, p, opt.tol, 0.0)
            {
                if hit {
                    return Some(HitKind::Outline);
                }
                if !needs_full_check {
                    return None;
                }
            }
            let mut strokes = n.appearance.painted_strokes();
            if !opt.outline
                && !has_fill
                && let Some(s) = strokes.next()
                && strokes.next().is_none()
                && s.align == StrokeAlign::Center
                && s.width.is_finite()
                && s.width > 0.0
                && s.dash.as_ref().is_none_or(|d| !d.is_dashed())
                && s.profile.is_none()
                && s.start_arrow.is_none()
                && s.end_arrow.is_none()
                && s.brush.is_none()
                && let Some((hit, false)) = near_path_body(
                    path,
                    p,
                    s.width / 2.0 + opt.tol,
                    if s.join != crate::LineJoin::Round || s.cap != crate::LineCap::Round { s.reach() + opt.tol } else { 0.0 },
                )
            {
                let hit = hit && trimmed_path_stroke_hit(path, s, *rule, p, opt.tol).unwrap_or(true);
                return if hit { Some(HitKind::Stroke) } else { inside() };
            }
            let bp = path.to_bezpath();
            if let Some(k) = hit_stroke(n, &bp, *rule, p, opt) {
                return Some(k);
            }
            // Nonuniform text placement outlines a character stroke into a filled path.
            // That temporary artwork still represents a stroke for Path Only selection.
            if ArtOnly::on() && n.extras().outlined_text_stroke && !opt.outline && has_fill && fill_contains(&bp, *rule, p) {
                return Some(HitKind::Stroke);
            }
            if !opt.outline && !opt.path_only && has_fill && fill_contains(&bp, *rule, p) {
                return Some(HitKind::Fill);
            }
            inside()
        }
        NodeKind::Compound { children, rule } => {
            // Painted strokes follow the whole compound path (alignment, dashes, width profiles):
            // they are measured along all of it, as before.
            if !opt.fill_only && !opt.outline && n.appearance.painted_strokes().next().is_some() {
                let bp = n.stroke_path()?;
                if n.appearance.stroke_hit(&bp, *rule, p, opt.tol) {
                    return Some(HitKind::Stroke);
                }
            }
            // The outline and the fill only need the members near `p`. (Measured without
            // `stroke_contains`'s box check: the box of the members near `p` is smaller than the
            // whole path's, and its far edges would turn away points exactly `tol` away.)
            let near = compound_members_near(children, p, opt.tol);
            if !opt.fill_only && craft_geom::hit::distance_to_outline(&near, p) <= opt.tol {
                return Some(HitKind::Outline);
            }
            if opt.hits_fill(&n.appearance) {
                return (!opt.outline && !opt.path_only && fill_contains(&near, *rule, p)).then_some(HitKind::Fill);
            }
            let closed = || closed_subpaths_at(children.iter().filter_map(|m| m.path_data()), p);
            unfilled_inside(n, opt, || fill_contains(&closed(), *rule, p))
        }
        // The type path lies within the bounds: they rule out the rest before it is measured.
        NodeKind::Text(t) if opt.type_path_only => {
            n.geometric_bounds().filter(|b| b.inflate(opt.tol, opt.tol).contains(p))?;
            on_type_path(n, t, p, opt.tol).then_some(HitKind::Outline)
        }
        // An image is hit within its frame (on the frame's edge only with Selection by Path Only,
        // #3291, and in outline mode where the frame is all that is drawn, #6437), and where its
        // own fills and strokes paint ([`image_paint`]) except in outline mode.
        NodeKind::Image(im) => {
            if opt.fill_only {
                if opt.painted_coverage && image_covers(symbols.document(), n, im, p) {
                    return Some(HitKind::Fill);
                }
                return hit_painted(n, p, opt, symbols);
            }
            // The frame joins the image's corners ([`Node::image_frame`]); a plain image is picked
            // inside by its bounds, without building it.
            if opt.path_only || (opt.outline && !symbols.document().setup.outline_images) {
                if n.image_frame().is_some_and(|frame| stroke_contains(&frame, 0.0, opt.tol, p)) {
                    return Some(HitKind::Outline);
                }
            } else if let Some(frame) = n.is_distorted_image().then(|| n.image_frame()).flatten() {
                if fill_contains(&frame, FillRule::NonZero, p) || stroke_contains(&frame, 0.0, opt.tol, p) {
                    return Some(HitKind::Bounds);
                }
            } else if n.geometric_bounds_with(symbols).is_some_and(|b| b.inflate(opt.tol, opt.tol).contains(p)) {
                return Some(HitKind::Bounds);
            }
            if opt.outline {
                return None;
            }
            hit_painted(n, p, opt, symbols)
        }
        NodeKind::Text(_) | NodeKind::PlacedDocument(_) => hit_type_or_placed_document(n, p, opt, symbols),
        // A symbol instance is hit within its bounds, and outside them where its art paints
        // ([`instance_art_hit`]) or where the geometry effects of its active fill or stroke reshape
        // the art it draws ([`image_paint`]) except in outline mode. In the art of another instance
        // walked outside that instance's bounds, it is hit only where its own art paints
        // ([`ArtOnly`]). An instance that shows nothing because guides clip its art is hit by the
        // selection tools on the edge of such a guide, as such a clip group is outside symbols.
        NodeKind::SymbolInstance { .. } if opt.painted_coverage => hit_instance_coverage(n, p, opt, symbols),
        NodeKind::SymbolInstance { .. } => {
            if !opt.fill_only && !ArtOnly::on() {
                let near = |b: Rect| b.inflate(opt.tol, opt.tol).contains(p);
                if n.geometric_bounds_with(symbols).is_some_and(near) {
                    return Some(HitKind::Bounds);
                }
                if opt.clip_outlines
                    && !opt.skip_guides
                    && guide_clip_box(n, symbols).is_some_and(near)
                    && symbol_part_at(symbols.document(), n, p, opt).is_some()
                {
                    return Some(HitKind::Outline);
                }
            }
            instance_art_hit(n, p, opt, symbols).or_else(|| if opt.outline { None } else { hit_painted(n, p, opt, symbols) })
        }
        // A blend or an envelope is hit within its bounds, and outside them where its evaluated
        // art paints: a blend's keys and steps on a spine can reach past the keys and the spine,
        // and the strokes of an envelope's distorted contents past its bounds.
        NodeKind::Blend { .. } | NodeKind::Envelope { .. } => {
            if !opt.painted_live_art_only
                && !opt.fill_only
                && !opt.path_only
                && !opt.outline
                && n.geometric_bounds_with(symbols).is_some_and(|b| b.inflate(opt.tol, opt.tol).contains(p))
            {
                return Some(HitKind::Bounds);
            }
            let _charge = opt.painted_live_art_only.then(ArtWalk::charge);
            let _art_only = LiveArtOnly::set(opt);
            hit_live_art(n, &live_art(symbols.document(), n, opt.outline), p, opt, symbols)
        }
        NodeKind::Repeat(_) if opt.outline => hit_live_art(n, &live_art(symbols.document(), n, true), p, opt, symbols),
        NodeKind::Repeat(r) => hit_live_art(n, &r.expand(Some(symbols.document())), p, opt, symbols),
        NodeKind::Mesh(m) if opt.hides_below && mesh_shows_below(m) => None,
        NodeKind::Mesh(m) => {
            let bp = m.outline().to_bezpath();
            if !opt.fill_only && stroke_contains(&bp, 0.0, opt.tol, p) {
                return Some(HitKind::Outline);
            }
            // Outline mode draws the mesh lines, not the colours between them (#6437).
            if opt.outline {
                return stroke_contains(&m.lines().to_bezpath(), 0.0, opt.tol, p).then_some(HitKind::Outline);
            }
            (!opt.path_only && fill_contains(&bp, craft_geom::FillRule::NonZero, p)).then_some(HitKind::Fill)
        }
        // A group or layer that [`still_hides`] asks about hides by its own fills.
        _ => own_fill_hit(n, p, opt, symbols),
    }
}

/// What a click at `p` hits of `n`, type or a placed document: the painted path of area type or type
/// on a path, then its bounds, then the letters that stand out of the frame or away from the path
/// ([`on_letters`]). Type is hit only where its characters and inline graphics paint while
/// [`LiveArtOnly`] is on.
fn hit_type_or_placed_document(n: &Node, p: Point, opt: HitOptions, symbols: &SymbolBoxes) -> Option<HitKind> {
    if !opt.outline
        && let Some(shape) = n.type_path_shape()
        && (shape.appearance.has_visible_fill() || shape.appearance.painted_strokes().next().is_some())
    {
        // The type path uses the same effect-aware tests as other painted paths.
        let _placed = Placement::type_path(n);
        if let Some(hit) = hit_leaf(&shape, p, HitOptions { unfilled_interiors: false, ..opt }, symbols) {
            return Some(hit);
        }
    }
    if LiveArtOnly::on() && !opt.outline && matches!(n.kind, NodeKind::Text(_)) {
        return hit_outlined_type(n, p, opt, symbols, true);
    }
    if !n.geometric_bounds_with(symbols).is_some_and(|b| b.inflate(opt.tol, opt.tol).contains(p)) {
        let NodeKind::Text(t) = &n.kind else { return None };
        // In a symbol's art, the characters, their strokes and the strokes in inline graphics can
        // paint beyond the text's box. Test what is painted there rather than accepting the whole
        // reach box.
        // Where type counts by its boxes ([`HitOptions::hides_below`]), its letters do so there too.
        if ArtOnly::on() && !opt.hides_below {
            if opt.outline || opt.fill_only || n.projection().is_some() {
                return None;
            }
            // The letters' boxes hold the room of the inline graphics.
            let inlines = symbols.inline_outset(t) > 0.0 || on_letters(n, t, p, opt.tol);
            let outlined = inlines || t.char_stroke_reach() > 0.0;
            return if outlined { hit_outlined_type(n, p, opt, symbols, inlines) } else { None };
        }
        return (on_letters(n, t, p, opt.tol) || on_letter_spike(n, t, p, opt, symbols)).then_some(HitKind::Bounds);
    }
    match &n.kind {
        NodeKind::Text(t) if matches!(t.kind, crate::TextKind::Point) => within_point_type(n, t, p, opt.tol).then_some(HitKind::Bounds),
        NodeKind::Text(t) => {
            if in_area_type_art(n, t, p, opt).unwrap_or(true)
                || on_letter_spike(n, t, p, opt, symbols)
                || opt.hides_below && on_letters(n, t, p, opt.tol)
            {
                return Some(HitKind::Bounds);
            }
            // In a symbol's art, the ink past the laid-out lines is hit where it paints, as above.
            (ArtOnly::on() && !opt.outline && !opt.fill_only && (symbols.inline_outset(t) > 0.0 || on_letters(n, t, p, opt.tol)))
                .then(|| hit_outlined_type(n, p, opt, symbols, true))
                .flatten()
        }
        _ => Some(HitKind::Bounds),
    }
}

/// What a click at `p` hits of type `n` outlined ([`set_text_outline`]), with `inlines` also of the
/// art of its inline graphics, nested as deep as the canvas draws them
/// ([`crate::MAX_INLINE_DEPTH`]). The outlines and the copies of that art take their objects from
/// the [`ArtWalk`] limit; a graphic that cannot reach `p` is not copied and takes none.
fn hit_outlined_type(n: &Node, p: Point, opt: HitOptions, symbols: &SymbolBoxes, inlines: bool) -> Option<HitKind> {
    let outline = TEXT_OUTLINE.get()?;
    let depth = InlineDepth::enter();
    let inlines = inlines && depth.around < crate::MAX_INLINE_DEPTH;
    let place = |art: &Node, placement: InlinePlacement| {
        if !inlines || ArtWalk::used_up() || !placed_may_reach(art, placement, p, opt, symbols) || !ArtWalk::take(walk_size(art)) {
            return None;
        }
        let mut placed = art.clone();
        placed.visible = true;
        placement.place(&mut placed);
        Some(Arc::new(placed))
    };
    let art = outline(symbols, n, &|count| ArtWalk::take(count as u64), &place)?;
    hit_any(&art, p, HitOptions { unfilled_interiors: false, ..opt }, symbols)
}

/// Can a click at `p` hit symbol art `art` that an inline graphic places? The box of its reach is
/// grown by the farthest its strokes and effects go past its own geometry once placed: strokes scale
/// by [`InlinePlacement::stroke_scale`], whatever the transform stretches the art by, and a
/// transform that shrinks the art keeps the distances of its effects. That box does not hold the
/// copies of a Repeat that the transform lays out again ([`SymbolBoxes::lays_out_repeats_again`]) or
/// of one in an inline graphic of the art's own type ([`SymbolBoxes::shows_turned_repeats_inline`]),
/// which is taken to reach any point.
fn placed_may_reach(art: &Node, placement: InlinePlacement, p: Point, opt: HitOptions, symbols: &SymbolBoxes) -> bool {
    placed_may_meet(art, placement, opt, symbols, |b| b.contains(p))
}

/// [`placed_may_reach`], with `meets` asked whether what is tested meets that box.
fn placed_may_meet(art: &Node, placement: InlinePlacement, opt: HitOptions, symbols: &SymbolBoxes, meets: impl Fn(Rect) -> bool) -> bool {
    let InlinePlacement { xf, stroke_scale } = placement;
    let Some(reach) = click_reach(art, symbols, opt) else { return true };
    let past = art.geometric_bounds_with(symbols).map_or(reach.width().max(reach.height()), |b| {
        [b.x0 - reach.x0, b.y0 - reach.y0, reach.x1 - b.x1, reach.y1 - b.y1].into_iter().fold(0.0, f64::max)
    });
    let [a, b, c, d, ..] = xf.as_coeffs();
    let grow = past * a.hypot(b).hypot(c.hypot(d)).max(stroke_scale).max(1.0) + opt.tol;
    meets(xf.transform_rect_bbox(reach).inflate(grow, grow))
        || symbols.lays_out_repeats_again(art, xf)
        || symbols.shows_turned_repeats_inline(art, xf)
}

/// Can the inline graphics of type in `n` paint outside the box of `n`'s reach, where they take
/// clicks while [`LiveArtOnly`] is on ([`SymbolBoxes::shows_turned_repeats_inline`])?
fn inlines_pass_reach(n: &Node, opt: HitOptions, symbols: &SymbolBoxes) -> bool {
    LiveArtOnly::on() && !opt.outline && symbols.shows_turned_repeats_inline(n, Affine::IDENTITY)
}

// Not carried: a hit test sets it and reads it, on one thread.
thread_local! {
    /// How many outlined type objects are being tested, one inside another ([`InlineDepth`]).
    static INLINE_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// While a guard lives, the outlines of a type object are tested ([`hit_outlined_type`]): type met
/// then is in the art of its inline graphics.
struct InlineDepth {
    /// How many type objects were being tested around this one.
    around: u32,
}

impl InlineDepth {
    fn enter() -> Self {
        let around = INLINE_DEPTH.get();
        INLINE_DEPTH.set(around + 1);
        Self { around }
    }
}

impl Drop for InlineDepth {
    fn drop(&mut self) {
        INLINE_DEPTH.set(self.around);
    }
}

/// Is path or compound path `n`, which has no visible fill, hit inside its closed subpaths
/// ([`HitOptions::unfilled_interiors`])? Not a clipping path ([`InMask`]), a guide, or the art of a
/// blend or an envelope hit only where it paints ([`LiveArtOnly`]).
fn takes_interior(n: &Node, opt: HitOptions) -> bool {
    opt.unfilled_interiors
        && !LiveArtOnly::on()
        && !opt.outline
        && !opt.path_only
        && !IN_MASK.get()
        && !matches!(n.kind, NodeKind::Path { clipping: true, .. } | NodeKind::Path { guide: true, .. })
}

/// The closed subpaths of `paths` whose control points' box holds `p`, as one path. A path outside
/// that box winds zero times round `p`, so this path's fill holds `p` as all the closed subpaths'
/// fill does. Open subpaths are left out: they bound no area.
fn closed_subpaths_at<'a>(paths: impl IntoIterator<Item = &'a PathData>, p: Point) -> BezPath {
    let holds = |b: Rect| b.x0 <= p.x && p.x <= b.x1 && b.y0 <= p.y && p.y <= b.y1;
    let mut bp = BezPath::new();
    for pd in paths.into_iter().filter(|pd| pd.control_bounds().is_some_and(holds)) {
        for sp in pd.subpaths.iter().filter(|sp| sp.closed) {
            sp.to_bezpath_into(&mut bp);
        }
    }
    bp
}

/// What a click at `p` hits among the shapes that the fills and strokes of `n` (an image or a
/// symbol instance) paint with their geometry effects ([`image_paint`]), the frontmost first: a
/// stroke along its shape, a fill inside it except with Selection by Path Only.
fn hit_painted(n: &Node, p: Point, opt: HitOptions, symbols: &SymbolBoxes) -> Option<HitKind> {
    painted_hit(&image_paint(Some(symbols.document()), n), p, opt)
}

/// What a click at `p` hits among `painted`, the shapes [`image_paint`] gives, as [`hit_painted`]
/// tests them.
fn painted_hit(painted: &Painted, p: Point, opt: HitOptions) -> Option<HitKind> {
    painted.iter().rev().find_map(|(bp, rule, item)| match item {
        AppearanceItem::Stroke(s) => (!opt.fill_only && painted_stroke_hit(s, bp, *rule, p, opt.tol)).then_some(HitKind::Stroke),
        AppearanceItem::Fill(f) => {
            let paints = (!opt.painted_coverage || f.opacity > 0.0) && (!opt.hides_below || opt.paints_over(f.opacity, f.blend));
            let shows_below = opt.hides_below && paint_shows_below(&f.paint);
            (!opt.path_only && paints && !shows_below && fill_contains(bp, *rule, p)).then_some(HitKind::Fill)
        }
    })
}

/// Is `n` a symbol instance whose active fill or stroke has a visible geometry effect, which
/// reshapes the art it draws ([`set_instance_reshapes`])? This holds whatever that art is, clip
/// groups and type included. Callers ask [`own_effects_art`] first, which takes an instance whose
/// own effects change what it draws; an instance whose own effects add only pixels (a drop shadow)
/// is tested here. Never with `outline`, where the canvas draws no effects, nor while a
/// [`DrawnOff`] guard lives, nor while nothing is registered.
fn reshapes_instance_art(n: &Node, outline: bool) -> bool {
    !outline
        && !DRAWN_OFF.get()
        && matches!(n.kind, NodeKind::SymbolInstance { .. })
        && n.appearance.items.iter().any(|i| !i.effects().is_empty())
        && INSTANCE_RESHAPES.get().is_some_and(|f| f(n))
}

/// How many objects `n` holds with its opacity masks' art ([`Node::count_with_masks`]), what
/// testing or outlining it takes from the [`ArtWalk`] limit.
fn walk_size(n: &Node) -> u64 {
    u64::try_from(n.count_with_masks()).unwrap_or(u64::MAX)
}

/// The art that symbol instance `n` draws with a visible effect of its own, the effects of its
/// fills and strokes and those of its symbol's art all applied, or that type `n` draws with the
/// visible effects of its own and of its fills and strokes, as outlined paths ([`set_drawn_art`]).
/// `None` for other objects, with `outline`, where the canvas draws no effects, for an instance or
/// type without such an effect, while a [`DrawnOff`] guard lives, and when no geometry effect
/// changes what it draws. Evaluating the art is work that walking it does not count, so the art
/// takes its objects from the [`ArtWalk`] limit of the click or outline under way, and the walk of
/// it takes them again. Once the limit is used up, the result is `Some` of an empty group, which
/// hits and outlines nothing, and no more art is evaluated.
fn own_effects_art(n: &Node, symbols: &SymbolBoxes, outline: bool) -> Option<Node> {
    let has = match n.kind {
        NodeKind::SymbolInstance { .. } => n.appearance.effects.iter().any(|e| e.visible),
        NodeKind::Text(_) => has_own_effects(n),
        _ => false,
    };
    if outline || DRAWN_OFF.get() || !has || DRAWN_ART.get().is_none() {
        return None;
    }
    let nothing = || Some(Node::group(n.id, vec![]));
    if ArtWalk::used_up() {
        return nothing();
    }
    let art = DRAWN_ART.get()?(symbols, n)?;
    if !ArtWalk::take(walk_size(&art)) {
        return nothing();
    }
    Some(art)
}

/// Is `p` within `tol` of the type path of `t` (in `n`), what "Type Object Selection by Path
/// Only" picks type by: its baselines ([`crate::TextObject::baselines`]), area type's frame and
/// type on a path's path, drawn through `n`'s perspective projection if it has one.
fn on_type_path(n: &Node, t: &crate::TextObject, p: Point, tol: f64) -> bool {
    use crate::TextKind;
    use craft_geom::kurbo::ParamCurveNearest;
    let h = n.projection();
    let project = |q: Point| h.as_ref().and_then(|h| h.apply(q)).unwrap_or(q);
    // A homography keeps straight lines straight: a baseline's ends are enough.
    let near = |(a, b): (Point, Point)| craft_geom::Line::new(project(t.xf * a), project(t.xf * b)).nearest(p, 1e-9).distance_sq <= tol * tol;
    if t.baselines().any(near) {
        return true;
    }
    let (TextKind::Area { frame: path } | TextKind::OnPath { path, .. }) = &t.kind else { return false };
    let mut path = path.transformed(t.xf);
    if h.is_some() {
        let piece = path.bounds().map_or(1.0, |b| (b.width().max(b.height()) / 64.0).max(0.25));
        path = crate::live::map_nonlinear(&path, piece, project);
    }
    stroke_contains(&path.to_bezpath(), 0.0, tol, p)
}

/// Point type takes hits inside the transformed text box and within the document-space
/// tolerance of its edges. The page-bounds check in `hit_leaf` has already passed.
fn within_point_type(n: &Node, t: &crate::TextObject, p: Point, tol: f64) -> bool {
    let [a, b, c, d, ..] = t.xf.as_coeffs();
    let determinant = t.xf.determinant();
    if ((b == 0.0 && c == 0.0) || (a == 0.0 && d == 0.0)) || determinant == 0.0 || n.projection().is_some() {
        return true;
    }
    let bounds = t.local_bounds();
    if bounds.contains(t.xf.inverse() * p) {
        return true;
    }
    let corners =
        [Point::new(bounds.x0, bounds.y0), Point::new(bounds.x1, bounds.y0), Point::new(bounds.x1, bounds.y1), Point::new(bounds.x0, bounds.y1)]
            .map(|point| t.xf * point);
    corners.into_iter().zip(corners.into_iter().cycle().skip(1)).any(|(a, b)| Line::new(a, b).nearest(p, 1e-9).distance_sq <= tol * tol)
}

/// Is `p` on area type `t` (in `n`) where it is drawn: within tolerance of its frame's edge or inside
/// its laid-out lines ([`crate::TextObject::cached_bounds`], with the characters' strokes)? The
/// Type tool also takes clicks inside the transformed frame. `None` leaves picking to the bounds
/// for other type, perspective type, or unset layout when the Type tool is not picking the frame.
fn in_area_type_art(n: &Node, t: &crate::TextObject, p: Point, opt: HitOptions) -> Option<bool> {
    let crate::TextKind::Area { frame } = &t.kind else { return None };
    if n.projection().is_some() {
        return None;
    }
    let frame = frame.transformed(t.xf).to_bezpath();
    if opt.area_type_interior && fill_contains(&frame, FillRule::NonZero, p) || stroke_contains(&frame, 0.0, opt.tol, p) {
        return Some(true);
    }
    let Some(lines) = t.cached_bounds else { return opt.area_type_interior.then_some(false) };
    // No lines (empty type): only the frame's edge.
    if lines.width() <= 0.0 && lines.height() <= 0.0 {
        return Some(false);
    }
    Some(in_type_box(t, stroked_type_box(t, lines), p, opt.tol) || !ArtOnly::on() && on_letters(n, t, p, opt.tol))
}

/// Box `b` in the text space of `t`, grown by the widest of the characters' strokes. Its corners
/// stay square, as a mitered stroke paints them.
fn stroked_type_box(t: &crate::TextObject, b: Rect) -> Rect {
    let o = t.char_stroke_outset_local();
    b.inflate(o, o)
}

/// The box around all the letters of area type or type on a path `t`
/// ([`crate::TextObject::letters_box`]), with the characters' strokes and outward contour fills.
fn letters_box(t: &crate::TextObject) -> Option<Rect> {
    let o = t.char_paint_outset_local();
    t.letters_box().map(|b| b.inflate(o, o))
}

/// The boxes of the letters of area type or type on a path `t`, each with its own strokes and
/// outward contour fill ([`set_letter_boxes`]), or without the hook the one box around them all
/// ([`letters_box`]).
fn letter_boxes(t: &crate::TextObject) -> Vec<Rect> {
    LETTER_BOXES.get().map_or_else(|| letters_box(t).into_iter().collect(), |boxes| boxes(t))
}

/// Is `p` on the letters of area type or type on a path `t` (in `n`), which can stand out of the
/// frame or away from the path: inside one of their boxes ([`letter_boxes`]) or within `tol` of it?
/// Never for point type, whose bounds hold its letters, or for type in perspective, which is hit
/// within its bounds.
fn on_letters(n: &Node, t: &crate::TextObject, p: Point, tol: f64) -> bool {
    letters_meet(n, t, 0.0, |b| in_type_box(t, b, p, tol))
}

/// Does `meets` hold for one of the boxes of the letters of `t` (in `n`), grown by `past` in its text
/// space? It is asked about the box around them all first.
fn letters_meet(n: &Node, t: &crate::TextObject, past: f64, meets: impl Fn(Rect) -> bool) -> bool {
    n.projection().is_none()
        && letters_box(t).is_some_and(|b| meets(b.inflate(past, past)))
        && letter_boxes(t).into_iter().any(|b| meets(b.inflate(past, past)))
}

/// Does `meets` hold for one of those boxes grown by as far as the miter spikes and cap corners of
/// the character strokes can reach past them ([`crate::TextObject::char_stroke_spike_local`])? Most
/// of that area is blank, so what paints there is then tested on the outlined letters.
fn letter_spikes_meet(n: &Node, t: &crate::TextObject, meets: impl Fn(Rect) -> bool) -> bool {
    let spike = t.char_stroke_spike_local();
    spike > 0.0 && letters_meet(n, t, spike, meets)
}

/// Is `p` on a miter spike or a cap corner of the character strokes of area type or type on a path
/// `t` (in `n`) that reaches past the boxes [`on_letters`] tests? Not in outline, which draws no
/// strokes.
fn on_letter_spike(n: &Node, t: &crate::TextObject, p: Point, opt: HitOptions, symbols: &SymbolBoxes) -> bool {
    !opt.outline
        && !opt.fill_only
        && letter_spikes_meet(n, t, |b| in_type_box(t, b, p, opt.tol))
        && outlined_strokes(n, t, symbols)
            .is_some_and(|art| hit_any(&art, p, HitOptions { path_only: false, unfilled_interiors: false, ..opt }, symbols).is_some())
}

/// The character strokes alone of type `t` (in `n`) as outlined paths ([`set_text_outline`]), without
/// the letters' fills, the paint of its frame or path, and its inline graphics. Uneven placement makes
/// filled paths of the strokes. The latest few are kept on this thread ([`Evaluated`]), as a pointer
/// near the letters asks for them at each move.
fn outlined_strokes(n: &Node, t: &crate::TextObject, symbols: &SymbolBoxes) -> Option<Rc<Node>> {
    // Not carried: a cache, which costs only time where it is empty.
    thread_local! {
        static OUTLINED: RefCell<Vec<Evaluated<Node>>> = const { RefCell::new(Vec::new()) };
    }
    let (doc, inputs) = (symbols.document(), live_inputs());
    if let Some(art) = kept(&OUTLINED, doc, n, inputs) {
        return Some(art);
    }
    let mut strokes = t.clone();
    strokes.type_path_paint = None;
    for run in &mut strokes.runs {
        run.style.fill = vectorcraft_color::Paint::None;
    }
    let art = Rc::new(painted_letters(&Node::new(n.id, NodeKind::Text(Box::new(strokes))), symbols)?);
    keep(&OUTLINED, doc, n, inputs, &art, art_size(std::slice::from_ref(&*art)), LIVE_KEPT);
    Some(art)
}

/// Box `b` in the text space of `t`, where the document places it. An uneven scale or a shear
/// stretches it, with the strokes in it, as it does the type.
fn placed_type_box(t: &crate::TextObject, b: Rect) -> BezPath {
    use craft_geom::kurbo::Shape;
    let mut placed = b.to_path(0.1);
    placed.apply_affine(t.xf);
    placed
}

/// Is `p` inside `b`, a box in the text space of `t`, where the document places it
/// ([`placed_type_box`]), or within `tol` of its edge?
fn in_type_box(t: &crate::TextObject, b: Rect, p: Point, tol: f64) -> bool {
    let placed = placed_type_box(t, b);
    fill_contains(&placed, FillRule::NonZero, p) || stroke_contains(&placed, 0.0, tol, p)
}

/// Does `probe` touch the letters of area type or type on a path `t` (in `n`), which can stand out
/// of the frame or away from the path, where [`on_letters`] finds them?
fn letters_touch(n: &Node, t: &crate::TextObject, probe: &Probe) -> bool {
    letters_meet(n, t, 0.0, |b| letter_box_touches(t, b, probe))
}

/// [`type_box_touches`] for a box of letters, after the quick test of its upright box.
fn letter_box_touches(t: &crate::TextObject, b: Rect, probe: &Probe) -> bool {
    probe.meets_box(t.xf.transform_rect_bbox(b)) && type_box_touches(t, b, probe)
}

/// Does `probe` meet the box of the letters of `t` (in `n`), or the laid-out lines of point type,
/// grown by as far as the strokes in its inline graphics paint past their room
/// ([`SymbolBoxes::inline_outset`])? Never without such strokes, or for type in perspective.
fn inline_strokes_meet(n: &Node, t: &crate::TextObject, symbols: &SymbolBoxes, probe: &Probe) -> bool {
    let past = symbols.inline_outset(t);
    if past <= 0.0 || n.projection().is_some() {
        return false;
    }
    let b = if matches!(t.kind, crate::TextKind::Point) { Some(t.local_bounds()) } else { letters_box(t) };
    b.is_some_and(|b| probe.meets_reach(t.xf.transform_rect_bbox(b).inflate(past, past)))
}

/// Does `probe` touch type `n` outlined with its inline graphics, where [`hit_outlined_type`] hits
/// them? The same limits hold. `touches` tests the outlined art.
fn outlined_type_touches(n: &Node, symbols: &SymbolBoxes, probe: &Probe, touches: impl Fn(&Node) -> bool) -> bool {
    let Some(outline) = TEXT_OUTLINE.get() else { return false };
    let depth = InlineDepth::enter();
    let inlines = depth.around < crate::MAX_INLINE_DEPTH;
    let opt = HitOptions { tol: 0.0, ..Default::default() };
    let place = |art: &Node, placement: InlinePlacement| {
        let meets = inlines && !ArtWalk::used_up() && placed_may_meet(art, placement, opt, symbols, |b| probe.meets_reach(b));
        if !meets || !ArtWalk::take(walk_size(art)) {
            return None;
        }
        let mut placed = art.clone();
        placed.visible = true;
        placement.place(&mut placed);
        Some(Arc::new(placed))
    };
    outline(symbols, n, &|count| ArtWalk::take(count as u64), &place).is_some_and(|art| touches(&art))
}

/// Type `n` as its painted glyph paths ([`set_text_outline`]), without its inline graphics. They
/// take their objects from the [`ArtWalk`] limit.
fn painted_letters(n: &Node, symbols: &SymbolBoxes) -> Option<Node> {
    TEXT_OUTLINE.get()?(symbols, n, &|count| ArtWalk::take(count as u64), &|_, _| None)
}

/// Does `probe` touch `b`, a box in the text space of `t`, where the document places it
/// ([`placed_type_box`])?
fn type_box_touches(t: &crate::TextObject, b: Rect, probe: &Probe) -> bool {
    shape_touches(&placed_type_box(t, b), Some(FillRule::NonZero), StrokeTest::None, probe)
}

/// Hit anywhere in an evaluated subtree (groups recurse; leaves use [`hit_leaf`]). In symbol art
/// placed by [`FindPart`], each object visited takes one object of the [`ArtWalk`] limit, and
/// nothing more is tested once the limit is used up.
fn hit_any(n: &Node, p: Point, opt: HitOptions, symbols: &SymbolBoxes) -> Option<HitKind> {
    if !opt.reaches_visible(n, false) || ArtWalk::charged() && !ArtWalk::take(1) {
        return None;
    }
    let opt = opt.inside(n);
    // As in [`may_hit`], skip art whose reach does not hold `p` before testing its outline or fill.
    let reach = || {
        if opt.outline { click_reach(n, symbols, opt) } else { with_outlined(n, symbols, opt, drawn_reach(symbols, n, n.reach_bounds_with(symbols))) }
    };
    if !edits_contents(n)
        && n.extras().shaper.is_none()
        && reach().is_some_and(|b| !b.inflate(opt.tol, opt.tol).contains(p))
        && !inlines_pass_reach(n, opt, symbols)
    {
        return None;
    }
    // A group or Intertwine group whose own geometry effects reshape its members hits where that art
    // is drawn.
    if matches!(n.kind, NodeKind::Group { .. } | NodeKind::Intertwine { .. })
        && let Some(art) = drawn_art(symbols, n, opt.outline)
    {
        let _off = DrawnOff::set();
        return art.iter().rev().find_map(|a| hit_any(a, p, opt, symbols));
    }
    match &n.kind {
        // A frame background paints outside its own glyph clip, as in hit_children.
        NodeKind::Group { children, clip } | NodeKind::Layer { children, clip, .. } => {
            let _kept = MasksKept::enter(n, opt.ignore_layer_preview);
            let clip_at = if *clip { crate::clipping_path_in(children) } else { None };
            if let Some(c) = clip_at.and_then(|k| children.get(k)) {
                let shown = |c: &Node| opt.reaches_visible(c, false);
                if shown(c)
                    && let Some((kind, _)) = clip_type_press(c, p, opt, symbols, &shown)
                {
                    return Some(kind);
                }
                if let Some((kind, _)) = clip_background_hit(c, p, opt, symbols, false, &shown, &mut |_, _| true) {
                    return Some(kind);
                }
                if !click_reaches_clipped(symbols.document(), c, p, opt.outline) {
                    return None;
                }
                if shown(c) && clip_stroke_hit(c, p, opt, symbols, &shown, &mut |_| true).is_some() {
                    return Some(HitKind::Stroke);
                }
            }
            let member = top_down(children, clip_at).find_map(|(i, c)| plain(Some(i) == clip_at, || hit_any(c, p, opt, symbols)));
            member.or_else(|| own_fill_hit(n, p, opt, symbols))
        }
        // An intertwine group hits by its members, as on the canvas.
        NodeKind::Intertwine { children } => children.iter().rev().find_map(|c| hit_any(c, p, opt, symbols)),
        _ => hit_leaf(n, p, opt, symbols),
    }
}

/// What a click hits in `art`, evaluated from `source`. In Outline view the source's live text
/// ids tell which glyph outlines keep their clip boxes.
fn hit_live_art(source: &Node, art: &[Node], p: Point, opt: HitOptions, symbols: &SymbolBoxes) -> Option<HitKind> {
    let _type_ids = opt.outline.then(|| OutlineTypeIds::enter(source, symbols));
    art.iter().enumerate().find_map(|(i, g)| {
        let _placed = Placement::copy(source, i, g);
        hit_any(g, p, opt, symbols)
    })
}

/// The art of a symbol instance with its own appearance changes, in the symbol's coordinates, and
/// how the canvas places each object of it: through the symbol's 9-slice guides when the instance
/// is scaled by them ([`Document::place_symbol_art`]), otherwise by the instance's transform.
struct InstanceArt<'a> {
    art: Node,
    map: Option<crate::NineSliceMap>,
    xf: craft_geom::Affine,
    /// Quick boxes, which measure the instances in the art as it is placed through the guides.
    boxes: SymbolBoxes<'a>,
    /// The key its objects are tested under ([`Placement`]).
    placement: u64,
}

impl<'a> InstanceArt<'a> {
    /// The art of symbol instance `inst`. `None` for anything else, a missing symbol, or art that
    /// placing through the guides could make more than [`crate::MAX_SYMBOL_NODES`] objects of,
    /// which [`Document::place_symbol_art`] does not place and the canvas does not draw.
    fn of(doc: &'a Document, inst: &Node) -> Option<Self> {
        let NodeKind::SymbolInstance { symbol, xf } = &inst.kind else { return None };
        let boxes = doc.symbol_boxes().quick();
        let art = crate::symbol_overrides::dynamic_art(boxes.symbol_art(symbol)?, inst);
        let map = boxes.slice_map(symbol, *xf);
        if map.as_ref().is_some_and(|m| m.most_placed_with(&art, &boxes) > crate::MAX_SYMBOL_NODES) {
            return None;
        }
        Some(Self { art, map, xf: *xf, boxes, placement: Placement::key(drawn_key(inst)) })
    }

    /// [`Self::of`] with the effects of the instance's active fill and stroke added to the fills and
    /// strokes in the art ([`set_instance_row_art`]), so that each object of it is tested and
    /// outlined where the canvas draws it. Not with `outline`, where the canvas draws no effects.
    fn drawn(doc: &'a Document, inst: &Node, outline: bool) -> Option<Self> {
        let mut art = Self::of(doc, inst)?;
        #[cfg(test)]
        ARTS_WALKED.with(|c| c.set(c.get() + 1));
        if !outline && let Some(f) = INSTANCE_ROW_ART.get() {
            f(Some(doc), inst, &mut art.art);
        }
        Some(art)
    }

    /// [`Self::drawn`] for symbol instance `inst` in the art of another instance, outside Outline.
    /// Copying the art and adding the effects to it is work that walking it does not count, so the
    /// art takes as many objects as placing it makes ([`Self::size`]) from the [`ArtWalk`] limit of
    /// the click or outline under way before it is copied, as the marquee takes the art it places,
    /// and the walk of it takes its objects again. `None` once fewer are left.
    fn nested(doc: &'a Document, inst: &Node) -> Option<Self> {
        if ArtWalk::used_up() {
            return None;
        }
        let NodeKind::SymbolInstance { symbol, xf } = &inst.kind else { return None };
        let boxes = doc.symbol_boxes().quick();
        let source = boxes.symbol_art(symbol)?;
        let size = match boxes.slice_map(symbol, *xf) {
            Some(m) => m.most_placed_with(source, &boxes),
            None => walk_size(source),
        };
        if !ArtWalk::take(size) {
            return None;
        }
        Self::drawn(doc, inst, false)
    }

    /// The map that the objects inside group or layer `n` are moved by as one piece: `whole`, the
    /// map of an object around `n` that is moved as one piece, or else the map of the 9-slice cell
    /// `n` lies in ([`crate::NineSliceMap::one_cell`]). `None` when `n` is placed through the guides
    /// object by object.
    fn whole(&self, n: &Node, whole: Option<craft_geom::Affine>) -> Option<craft_geom::Affine> {
        whole.or_else(|| self.map.as_ref()?.one_cell_with(n, &self.boxes))
    }

    /// How many objects placing the whole art makes: the objects of the art with their opacity
    /// masks' art ([`Node::count_with_masks`]), or, through the guides, the most that
    /// [`crate::NineSliceMap::most_placed_with`] counts.
    fn size(&self) -> u64 {
        self.map
            .as_ref()
            .map_or_else(|| u64::try_from(self.art.count_with_masks()).unwrap_or(u64::MAX), |m| m.most_placed_with(&self.art, &self.boxes))
    }

    /// Object `n` of the art placed on the canvas as it is drawn, clip groups included: moved by
    /// `whole` when an object around it is moved as one piece ([`Self::whole`]). `None` when
    /// placing it through the guides could make more than [`crate::MAX_SYMBOL_NODES`] objects, as
    /// [`Document::place_symbol_art`] refuses it.
    fn place(&self, n: &Node, whole: Option<craft_geom::Affine>) -> Option<Node> {
        self.place_part(n, whole, false)
    }

    /// [`Self::place`] for object `n`, with `clips` when it is, or lies in, the clipping path of a
    /// clip group or clipping layer of the art ([`crate::NineSliceMap::place_part`]).
    fn place_part(&self, n: &Node, whole: Option<craft_geom::Affine>, clips: bool) -> Option<Node> {
        match (&self.map, whole) {
            (_, Some(a)) => Some(moved(n, a)),
            (Some(m), None) => (m.most_part(n, clips, &self.boxes) <= crate::MAX_SYMBOL_NODES).then(|| m.place_part(n, clips, &self.boxes)),
            (None, None) => Some(moved(n, self.xf)),
        }
    }

    /// Object `n` of the art placed on the canvas without clip groups
    /// ([`crate::NineSliceMap::place_unclipped`]), as [`Self::place`] places it and within the
    /// same limit ([`Document::place_symbol_art_unclipped`]).
    fn place_unclipped(&self, n: &Node, whole: Option<craft_geom::Affine>) -> Option<Node> {
        match (&self.map, whole) {
            (_, Some(a)) => Some(moved(n, a)),
            (Some(m), None) => {
                let m = m.unclipped();
                (m.most_placed_with(n, &self.boxes) <= crate::MAX_SYMBOL_NODES).then(|| m.place_with(n, &self.boxes))
            }
            (None, None) => Some(moved(n, self.xf)),
        }
    }
}

/// `n` transformed by `xf`, its strokes at their own weight.
fn moved(n: &Node, xf: craft_geom::Affine) -> Node {
    let mut out = n.clone();
    out.transform(xf, false);
    out
}

/// The object of symbol instance `inst`'s art under `p`, for Direct Selection on a dynamic symbol's
/// instance: its path of child indices from the art's root ([`crate::symbol_overrides::part`]), the
/// topmost object hit inside the art's groups. With [`HitOptions::clip_outlines`], a press on the
/// outline of the clipping path of a clip group or a clipping layer picks that path before the art
/// it clips, as [`hit_test`] does outside symbols. Hidden, locked and template objects are passed
/// over, as [`hit_test`] passes over them when it looks for editable objects, and so are a Shaper
/// group's original shapes, which the canvas does not draw, and guide paths with
/// [`HitOptions::skip_guides`]. Nothing is picked in art that placing through the symbol's 9-slice
/// guides could make more than [`crate::MAX_SYMBOL_NODES`] objects of, which the canvas does not
/// draw. Art in a layer of the symbol whose Preview is off, and the art of an instance below such a
/// layer, is tested in outline ([`HitOptions::outline`]), as the canvas draws it. Elsewhere each
/// object is tested where the geometry effects of the instance's active fill and stroke draw it
/// ([`InstanceArt::drawn`]), and not where its own shape no longer paints. Live objects in the art
/// (blends, envelopes, repeats) are tested without those effects. `None` when `inst` is not a
/// symbol instance or no editable object of its art is under `p`.
pub fn symbol_part_at(doc: &Document, inst: &Node, p: Point, opt: HitOptions) -> Option<Vec<u32>> {
    let walk = ArtWalk::open();
    let drawn = doc.with_open_fills_hidden();
    let doc: &Document = &drawn;
    let outline = opt.outline || below_preview_off(doc, inst, opt.scope);
    let art = InstanceArt::drawn(doc, inst, outline)?;
    let symbols = doc.kept_symbol_boxes();
    let pick = |opt: HitOptions| {
        let mut path = vec![];
        let find = FindPart { art: &art, p, opt, symbols: &symbols, whole_instance: false, drawn: true };
        find.find(&art.art, &mut path, None, outline, false).map(|_| path)
    };
    // As [`hit_test`] does: inside an unfilled closed path only where nothing else is hit, and only
    // when the first walk passes one holding `p` ([`InteriorProbe`]).
    let probe = InteriorProbe::open(opt.unfilled_interiors && !opt.path_only && !outline);
    pick(HitOptions { unfilled_interiors: false, ..opt }).or_else(|| {
        if !opt.unfilled_interiors || opt.path_only || outline || !probe.seen() {
            return None;
        }
        drop(probe);
        walk.restart();
        pick(opt)
    })
}

/// The walk of a symbol instance's placed art that [`symbol_part_at`] and [`instance_art_hit`] make.
struct FindPart<'a> {
    art: &'a InstanceArt<'a>,
    p: Point,
    opt: HitOptions,
    symbols: &'a SymbolBoxes<'a>,
    /// For [`instance_art_hit`]: locked objects and shown templates count, as the canvas draws
    /// them, and clipping paths are not picked by their outline.
    whole_instance: bool,
    /// For [`symbol_part_at`] and [`drawn_instance_hit`]: the art carries the effects of the
    /// instance's active fill and stroke ([`InstanceArt::drawn`]).
    drawn: bool,
}

impl FindPart<'_> {
    /// What a click at `p` hits on object `n` of the art, placed. [`hit_any`] takes `n` and each
    /// object it visits inside `n` from the [`ArtWalk`] limit. In drawn art, a symbol instance with
    /// geometry effects of its own, and type whose own effects or fill and stroke effects (its own,
    /// or those the outer instance adds) reshape it, are hit only where the art they draw is
    /// ([`own_effects_art`]), and an instance whose fill or stroke has geometry effects that reshape
    /// its art (its own, or those the outer instance passes on) only where its art is drawn with
    /// them ([`drawn_instance_hit`]); not anywhere in their bounds. With Type Object Selection by
    /// Path Only ([`HitOptions::type_path_only`]), type is still picked by its type path.
    /// `clips`: `n` is, or lies in, a clipping path of the art.
    fn hit(&self, n: &Node, whole: Option<craft_geom::Affine>, opt: HitOptions, clips: bool) -> Option<HitKind> {
        let placed = self.art.place_part(n, whole, clips)?;
        let _charged = ArtWalk::charge();
        // Type Object Selection by Path Only picks type by its type path, whatever its effects draw.
        let type_path = opt.type_path_only && matches!(placed.kind, NodeKind::Text(_));
        if self.drawn && !type_path {
            if let Some(art) = own_effects_art(&placed, self.symbols, opt.outline) {
                let _off = DrawnOff::set();
                let _art_only = ArtOnly::set();
                return hit_any(&art, self.p, opt, self.symbols);
            }
            if reshapes_instance_art(&placed, opt.outline) {
                return drawn_instance_hit(&placed, self.p, opt, self.symbols);
            }
        }
        hit_any(&placed, self.p, opt, self.symbols)
    }

    fn skips_guide(&self, n: &Node) -> bool {
        self.opt.skip_guides && matches!(n.kind, NodeKind::Path { guide: true, .. })
    }

    /// What the click hits of `clip`, the placed copy of clipping path `mask`, before the art it clips:
    /// editable type ([`clip_type_press`]), then paint and outline hits in the order of [`clip_outline_hit`].
    /// `admits` says whether a click may hit an object inside it.
    fn mask_press(&self, mask: &Node, clip: &Node, opt: HitOptions, admits: &dyn Fn(&Node) -> bool) -> Option<ClipPress> {
        if !mask.visible || mask.locked && !self.whole_instance {
            return None;
        }
        let outlines = !self.whole_instance && self.opt.clip_outlines && !self.skips_guide(mask);
        clip_type_press(clip, self.p, opt, self.symbols, admits)
            .or_else(|| clip_outline_hit(clip, self.p, HitOptions { clip_outlines: outlines, ..opt }, self.symbols, !self.whole_instance, admits))
    }

    /// What a click at `p` hits on object `n` of the art, with `path` the child indices that lead
    /// to what it hits. `outline`: the view is in Outline, or a layer around `n` has Preview off.
    /// `clips`: `n` is, or lies in, a clipping path of the art.
    fn find(&self, n: &Node, path: &mut Vec<u32>, whole: Option<craft_geom::Affine>, outline: bool, clips: bool) -> Option<HitKind> {
        if !self.opt.reaches_visible(n, !self.whole_instance) || self.skips_guide(n) || ArtWalk::used_up() {
            return None;
        }
        let _placed = Placement::enter(self.art.placement);
        let opt = HitOptions { outline, ..self.opt }.inside(n);
        let outline = opt.outline;
        let (NodeKind::Group { children, .. } | NodeKind::Layer { children, .. }) = &n.kind else { return self.hit(n, whole, opt, clips) };
        if path.len() >= crate::symbol_overrides::MAX_PATH_DEPTH {
            return self.hit(n, whole, opt, clips);
        }
        if !ArtWalk::take(1) {
            return None;
        }
        // A template layer in the art keeps its masks in Outline view ([`MasksKept`]).
        let _kept = MasksKept::enter(n, opt.ignore_layer_preview);
        let whole = self.art.whole(n, whole);
        let clip_at = n.clipping_path_index();
        if let Some(k) = clip_at
            && let Some(mask) = children.get(k)
        {
            let clip = self.art.place_unclipped(mask, whole)?;
            let admits = |c: &Node| self.opt.reaches_visible(c, !self.whole_instance);
            if let Some((kind, steps)) = self.mask_press(mask, &clip, opt, &admits) {
                path.extend(std::iter::once(k).chain(steps.iter().map(|(i, _)| *i)).filter_map(|i| u32::try_from(i).ok()));
                return Some(kind);
            }
            if !click_reaches_clipped(self.symbols.document(), &clip, self.p, outline) {
                return None;
            }
            if admits(mask)
                && !self.skips_guide(mask)
                && let Some(steps) = clip_stroke_hit(&clip, self.p, opt, self.symbols, &admits, &mut |_| true)
            {
                path.extend(std::iter::once(k).chain(steps.iter().map(|(i, _)| *i)).filter_map(|i| u32::try_from(i).ok()));
                return Some(HitKind::Stroke);
            }
        }
        for (i, c) in top_down(children, clip_at) {
            // A Shaper group's original shapes are not drawn; symbol art has no isolation scope.
            if shaper_hides(n, i, None) {
                continue;
            }
            let is_clip = Some(i) == clip_at;
            let Ok(i) = u32::try_from(i) else { continue };
            path.push(i);
            if let Some(kind) = plain(is_clip, || self.find(c, path, whole, outline, clips || is_clip)) {
                return Some(kind);
            }
            path.pop();
        }
        if !opt.hides_below || outline || !opt.own_fill_may_hide(&n.appearance) {
            return None;
        }
        // Where its own geometry effects draw the fill, as in [`hit_any`].
        let placed = self.art.place(n, whole)?;
        if let Some(art) = drawn_art(self.symbols, &placed, false) {
            let _off = DrawnOff::set();
            return art.iter().rev().find_map(|a| hit_any(a, self.p, opt, self.symbols));
        }
        own_fill_hit(&placed, self.p, opt, self.symbols)
    }
}

/// What a click at `p` hits of symbol instance `n`'s art where the canvas draws it: its
/// outlines in Outline view, and in Preview its strokes, the letters that stand out of the frames or
/// away from the paths of its type, and the art that the live geometry effects of a clipping path in
/// it show past the art's box. `None` for an instance of a missing symbol, of a
/// symbol that holds an instance of itself or nests too deep ([`SymbolBoxes::art`]), and of art past
/// the 9-slice object limit ([`InstanceArt::of`]), when `p` is outside the instance's reach
/// ([`Node::reach_bounds_with`], with the layers of its art whose Preview is off: [`with_outlined`])
/// in Preview and its art cannot paint past it ([`inlines_pass_reach`]), and once the click has
/// visited as many objects of symbol art as [`ArtWalk`] allows.
fn instance_art_hit(n: &Node, p: Point, opt: HitOptions, symbols: &SymbolBoxes) -> Option<HitKind> {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
    let in_reach = || {
        with_outlined(n, symbols, opt, n.reach_bounds_with(symbols)).is_some_and(|b| b.inflate(opt.tol, opt.tol).contains(p))
            || inlines_pass_reach(n, opt, symbols)
    };
    let shows = || symbols.art(symbol).is_some() || symbols.outlines_a_layer(symbol);
    if !symbols.places_art(symbol) || !opt.outline && !(shows() && in_reach()) {
        return None;
    }
    let _walk = ArtWalk::open();
    if ArtWalk::used_up() {
        return None;
    }
    let art = if opt.outline {
        let source = symbols.symbol_art(symbol)?;
        let NodeKind::SymbolInstance { xf, .. } = &n.kind else { return None };
        let size = symbols.slice_map(symbol, *xf).map_or_else(|| walk_size(source), |m| m.most_placed_with(source, symbols));
        if !ArtWalk::take(size) {
            return None;
        }
        InstanceArt::of(symbols.document(), n)?
    } else {
        InstanceArt::of(symbols.document(), n)?
    };
    #[cfg(test)]
    ARTS_WALKED.with(|c| c.set(c.get() + 1));
    let opt = HitOptions { clip_outlines: false, ..opt };
    let _art_only = ArtOnly::set();
    FindPart { art: &art, p, opt, symbols, whole_instance: true, drawn: false }.find(&art.art, &mut vec![], None, opt.outline, false)
}

/// Coverage keeps the symbol hierarchy so its members inherit opacity and visibility. The walk
/// leaves live objects in the art without the instance's fill and stroke effects, so the shapes
/// [`image_paint`] draws are tested next. Those shapes carry neither visibility nor object
/// opacity, so a hit on them counts only when no object in the art, or in the art of a symbol it
/// places, is hidden, has zero opacity or, with [`HitOptions::hides_below`], shows what is below it
/// ([`instance_hides_art`]).
fn hit_instance_coverage(n: &Node, p: Point, opt: HitOptions, symbols: &SymbolBoxes) -> Option<HitKind> {
    let walked = if reshapes_instance_art(n, opt.outline) { drawn_instance_hit(n, p, opt, symbols) } else { instance_art_hit(n, p, opt, symbols) };
    walked.or_else(|| {
        let kind = if opt.outline { None } else { hit_painted(n, p, opt, symbols) }?;
        let mut left = COVERAGE_SCAN_LIMIT;
        (!instance_hides_art(n, opt, symbols, &mut Vec::new(), &mut left)).then_some(kind)
    })
}

/// How many objects of symbol art [`instance_hides_art`] looks at before it gives up and answers
/// that the art may hide something.
const COVERAGE_SCAN_LIMIT: usize = 4096;

/// Does the art symbol instance `n` shows, with `n`'s overrides, hold a hidden or fully
/// transparent object, at any depth of the symbols placed in it, or with
/// [`HitOptions::hides_below`] one that shows what is below it? `branch` holds the symbols of the
/// instances around `n`, so a symbol that places itself is not looked into again. Each object
/// looked at takes one of `left`; once none are left, the answer is yes. A missing symbol holds
/// none.
fn instance_hides_art(n: &Node, opt: HitOptions, symbols: &SymbolBoxes, branch: &mut Vec<String>, left: &mut usize) -> bool {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return false };
    if branch.contains(symbol) {
        return false;
    }
    let Some(art) = symbols.symbol_art(symbol) else { return false };
    let art = crate::symbol_overrides::dynamic_art(art, n);
    branch.push(symbol.clone());
    let hides = art
        .try_walk(&mut |c| {
            let Some(rest) = left.checked_sub(1) else { return ControlFlow::Break(()) };
            *left = rest;
            let shows_below = opt.hides_below && !opt.reaches_visible(c, false);
            if !c.visible || c.opacity <= 0.0 || shows_below || instance_hides_art(c, opt, symbols, branch, left) {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        })
        .is_break();
    branch.pop();
    hides
}

/// What a click at `p` hits of symbol instance `n`, an object of another instance's drawn art,
/// where the canvas draws `n`'s art with the geometry effects of `n`'s active fill and stroke
/// ([`InstanceArt::drawn`]): each object of that art where it is drawn, paths, images and type
/// alike, and not anywhere in `n`'s box. Locked objects and shown templates count, as in
/// [`instance_art_hit`]. `None` for an instance of a missing symbol, of a symbol that holds an
/// instance of itself or nests too deep ([`SymbolBoxes::art`]), of art past the 9-slice object
/// limit ([`InstanceArt::of`]), and once the click has visited as many objects of symbol art as
/// [`ArtWalk`] allows.
fn drawn_instance_hit(n: &Node, p: Point, opt: HitOptions, symbols: &SymbolBoxes) -> Option<HitKind> {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return None };
    if symbols.art(symbol).is_none() || ArtWalk::used_up() {
        return None;
    }
    let art = InstanceArt::nested(symbols.document(), n)?;
    let opt = HitOptions { clip_outlines: false, ..opt };
    let _art_only = ArtOnly::set();
    FindPart { art: &art, p, opt, symbols, whole_instance: true, drawn: true }.find(&art.art, &mut vec![], None, false, false)
}

// Not carried: a hit test sets it and reads it, on one thread.
thread_local! {
    /// Whether a symbol instance's art is being walked outside the instance's box ([`ArtOnly`]).
    static ART_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// While a guard lives, a symbol instance is hit ([`hit_leaf`]) and touched by a marquee
/// ([`marquee_with`]) only where its own art is, by the same rule at every level, and not anywhere
/// in its box. [`instance_art_hit`] and the marquee's walk of an instance's art hold one: they walk
/// the art outside the instance's box, where the box of an instance nested in the art can reach
/// past it over empty space.
struct ArtOnly {
    was: bool,
}

impl ArtOnly {
    fn set() -> Self {
        Self { was: ART_ONLY.replace(true) }
    }

    fn on() -> bool {
        ART_ONLY.get()
    }
}

impl Drop for ArtOnly {
    fn drop(&mut self) {
        ART_ONLY.set(self.was);
    }
}

// Not carried: a hit test sets it and reads it, on one thread.
thread_local! {
    /// Whether the keys or the art of a blend or an envelope are being tested where they paint
    /// ([`LiveArtOnly`]).
    static LIVE_ART_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The [`ArtOnly`] guard for the keys of a blend and the art of a blend or an envelope with
/// [`HitOptions::painted_live_art_only`]. While it lives, type is also hit only where its characters
/// and inline graphics paint, and an unfilled path is not hit by its interior.
struct LiveArtOnly {
    _art_only: ArtOnly,
    was: bool,
}

impl LiveArtOnly {
    /// The guard, or `None` without the option.
    fn set(opt: HitOptions) -> Option<Self> {
        opt.painted_live_art_only.then(|| Self { _art_only: ArtOnly::set(), was: LIVE_ART_ONLY.replace(true) })
    }

    /// [`Self::set`] for what isolated container `n` holds, when it is a blend.
    fn for_isolated(n: &Node, opt: HitOptions) -> Option<Self> {
        matches!(n.kind, NodeKind::Blend { .. }).then(|| Self::set(opt)).flatten()
    }

    fn on() -> bool {
        LIVE_ART_ONLY.get()
    }
}

impl Drop for LiveArtOnly {
    fn drop(&mut self) {
        LIVE_ART_ONLY.set(self.was);
    }
}

// Not carried: a hit test sets them and reads them, on one thread.
thread_local! {
    /// How many more objects the click or marquee may visit under the art walk limit
    /// ([`ArtWalk`]), or `None` outside one.
    static ART_WALK_LEFT: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    /// How many more objects it may place to measure reaches ([`ArtWalk::measuring`]), or `None`
    /// outside a walk and while measuring.
    static ART_REACH_LEFT: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    /// Whether [`hit_any`] is testing symbol art that [`FindPart`] placed ([`ArtWalk::charge`]).
    static ART_WALK_CHARGED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
thread_local! {
    /// The number of objects [`ArtWalk::open`] allows on this thread in place of
    /// [`crate::MAX_SYMBOL_NODES`].
    static ART_WALK_LIMIT: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    /// How many symbol instances' art clicks and marquees walked on this thread.
    static ARTS_WALKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The objects of symbol art that one click or one marquee may visit: [`crate::MAX_SYMBOL_NODES`]
/// in all, the art of the instances nested in that art included, at every level. The first
/// [`ArtWalk::open`] of a click or a marquee sets the limit, and the walks opened while its guard
/// lives share it. Outline scans for live text ids also share this limit. Once the limit is used
/// up, an instance is no longer hit or touched outside its box; inside its box it still is.
struct ArtWalk {
    outermost: bool,
}

impl ArtWalk {
    fn open() -> Self {
        let walk = Self { outermost: ART_WALK_LEFT.get().is_none() };
        walk.restart();
        walk
    }

    /// For the outermost guard, sets what is left back to the whole limit.
    fn restart(&self) {
        if self.outermost {
            #[cfg(test)]
            let limit = ART_WALK_LIMIT.get().unwrap_or(crate::MAX_SYMBOL_NODES);
            #[cfg(not(test))]
            let limit = crate::MAX_SYMBOL_NODES;
            ART_WALK_LEFT.set(Some(limit));
            ART_REACH_LEFT.set(Some(crate::MAX_SYMBOL_NODES));
        }
    }

    /// Runs `measure`, which places symbol art only to find how far it reaches, with an allowance
    /// of its own: [`crate::MAX_SYMBOL_NODES`] objects in all for the click or marquee. Measuring
    /// instances far from it then leaves the limit to the art under it.
    fn measuring<R>(measure: impl FnOnce() -> R) -> R {
        // Already measuring, or no walk under way.
        let Some(left) = ART_REACH_LEFT.take() else { return measure() };
        let walk = ART_WALK_LEFT.replace(Some(left));
        let measured = measure();
        ART_REACH_LEFT.set(ART_WALK_LEFT.replace(walk));
        measured
    }

    /// Is nothing left?
    fn used_up() -> bool {
        ART_WALK_LEFT.get() == Some(0)
    }

    /// Takes `n` objects from what is left. `false` when fewer are left, and nothing is left after.
    fn take(n: u64) -> bool {
        let Some(left) = ART_WALK_LEFT.get() else { return true };
        let rest = left.checked_sub(n);
        ART_WALK_LEFT.set(Some(rest.unwrap_or(0)));
        rest.is_some()
    }

    /// While the guard lives, each object [`hit_any`] visits takes one object from what is left:
    /// [`FindPart`] holds one while it tests a placed object of symbol art, so that the members of an
    /// Intertwine group, and the objects of groups nested deeper than
    /// [`crate::symbol_overrides::MAX_PATH_DEPTH`], count toward the limit.
    fn charge() -> ArtWalkCharge {
        ArtWalkCharge { was: ART_WALK_CHARGED.replace(true) }
    }

    /// Does [`hit_any`] take the objects it visits from what is left ([`Self::charge`])?
    fn charged() -> bool {
        ART_WALK_CHARGED.get()
    }
}

impl Drop for ArtWalk {
    fn drop(&mut self) {
        if self.outermost {
            ART_WALK_LEFT.set(None);
            ART_REACH_LEFT.set(None);
        }
    }
}

/// The guard of [`ArtWalk::charge`].
struct ArtWalkCharge {
    was: bool,
}

impl Drop for ArtWalkCharge {
    fn drop(&mut self) {
        ART_WALK_CHARGED.set(self.was);
    }
}

/// Is `n` below a layer whose Preview is off, so that the canvas draws it in outline? As for clicks
/// ([`path_options`]), the Preview of the isolated container `scope` and of the layers around it
/// does not count.
fn below_preview_off(doc: &Document, n: &Node, scope: Option<NodeId>) -> bool {
    let Some(chain) = doc.ancestry(n.id) else { return false };
    let below = scope.and_then(|s| chain.iter().position(|a| *a == s)).map_or(0, |i| i + 1);
    chain.iter().skip(below).any(|a| doc.node(*a).is_some_and(previews_off))
}

/// The outlines of the object at `path` in symbol instance `inst`'s art (see [`symbol_part_at`]),
/// placed on the canvas as it is drawn: its paths' outlines, and the bounds of objects without a
/// path. Inside a clip group (an object drawn once in each 9-slice cell it reaches is one clip
/// group per cell) they are cut to the bounds of the group's clip path, which is not outlined. An
/// object inside a clip group or a clipping layer of the art, other than its clipping path, is cut
/// to the bounds of that clipping path as well, which contain the region where [`symbol_part_at`]
/// picks it: the bounds of the region its live geometry effects or its letters give it
/// ([`shown_region`]) when it has any.
/// `None` for art past the 9-slice object limit that [`symbol_part_at`] applies.
pub fn symbol_part_outline(doc: &Document, inst: &Node, path: &[u32]) -> Option<BezPath> {
    symbol_part_outline_in_view(doc, inst, path, HitOptions::default())
}

/// [`symbol_part_outline`] in the view the canvas shows, for the clicks of `opt`: in Outline view
/// ([`HitOptions::outline`]) and below a layer whose Preview is off, in the art or around the
/// instance (the isolated container [`HitOptions::scope`] and the layers around it apart), the
/// outlines are not cut by clipping paths, as the canvas draws the clipped art whole there and
/// [`symbol_part_at`] picks it there; in a template layer they are cut as in Preview
/// ([`MasksKept`]). The outline is empty when the effects of a clipping path around the object
/// leave no region. Elsewhere the outlines follow the geometry effects of the instance's
/// active fill and stroke, as [`symbol_part_at`] does. Outlining visits at most as many objects of
/// symbol art as one click does ([`ArtWalk`]), the art of the instances nested in the part included,
/// and leaves out what is past that limit.
pub fn symbol_part_outline_in_view(doc: &Document, inst: &Node, path: &[u32], opt: HitOptions) -> Option<BezPath> {
    let _walk = ArtWalk::open();
    let mut outline = opt.outline || below_preview_off(doc, inst, opt.scope);
    let art = InstanceArt::drawn(doc, inst, outline)?;
    let part = crate::symbol_overrides::part(&art.art, path)?;
    let symbols = doc.kept_symbol_boxes();
    let mut out = BezPath::new();
    let mut limit = None;
    let mut whole = None;
    let mut n = &art.art;
    // Whether the part is a clipping path, and whether it is or lies in one.
    let (mut mask, mut clips) = (false, false);
    // A template layer in the art keeps its masks in Outline view, for the part and what it holds.
    let mut kept = MaskChain(Vec::new());
    for &i in path {
        let i = usize::try_from(i).ok()?;
        let children = n.children()?;
        whole = art.whole(n, whole);
        outline |= !opt.ignore_layer_preview && previews_off(n);
        kept.0.push(MasksKept::enter(n, opt.ignore_layer_preview));
        if let Some(k) = n.clipping_path_index()
            && i != k
            && let Some(clip) = children.get(k)
        {
            let Some(within) = limit_within(doc, &art.place_unclipped(clip, whole)?, limit, outline) else { return Some(out) };
            limit = within;
        }
        mask = n.clipping_path_index() == Some(i);
        clips |= mask;
        n = children.get(i)?;
    }
    // A clipping path is picked by its own geometry ([`FindPart::find`]), and outlined so.
    let placed = art.place_part(part, whole, clips)?;
    let _placed = Placement::enter(art.placement);
    plain(mask, || outline_within(&placed, &symbols, limit, outline, &mut out));
    Some(out)
}

/// `limit` cut to the box that the art clipped by `clip` is drawn in: the bounds of the region the
/// live geometry effects of `clip` or the letters of its type give it ([`shown_region`]), or the box of
/// its plain shapes ([`Node::clip_box`]) when it has neither. `limit` itself with `outline`, where the
/// canvas draws that art whole and a click reaches it outside `clip` ([`click_reaches_clipped`]).
/// `None` when none of that art is drawn: `clip` has no region, or the box is outside `limit`.
fn limit_within(doc: &Document, clip: &Node, limit: Option<Rect>, outline: bool) -> Option<Option<Rect>> {
    use craft_geom::kurbo::Shape;
    if outline && !(MASKS_KEPT.get() || TEMPLATE_MASKS.get()) {
        return Some(limit);
    }
    let region = if mask_outline(outline) { None } else { shown_region(doc, clip) };
    let bounds = match region.as_deref() {
        Some(Some((bp, _))) if !bp.elements().is_empty() => bp.bounding_box(),
        Some(_) => return None,
        None => clip.clip_box(None)?,
    };
    meet(Some(bounds), limit).map(Some)
}

/// [`symbol_part_outline_in_view`] for placed object `n`, cut to `limit` when there is one. A path
/// or compound path whose geometry effects reshape it is outlined as the art they draw
/// ([`drawn_art`]), a symbol instance with geometry effects of its own and type whose effects
/// reshape it as the art they draw ([`own_effects_art`]), and a symbol instance whose fill or
/// stroke effects reshape its art as that art drawn with them ([`InstanceArt::drawn`]), as
/// [`FindPart`] tests them, except with `outline` and while a [`DrawnOff`] guard lives. Each object
/// visited takes one object of the [`ArtWalk`] limit, and nothing more is outlined once the limit
/// is used up. A hidden object and what it holds are not outlined, as [`FindPart`] passes over them.
fn outline_within(n: &Node, symbols: &SymbolBoxes, limit: Option<Rect>, outline: bool, out: &mut BezPath) {
    use craft_geom::kurbo::Shape;
    if !n.visible || !ArtWalk::take(1) {
        return;
    }
    if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        && let Some(art) = drawn_art(symbols, n, outline)
    {
        let _off = DrawnOff::set();
        art.iter().for_each(|a| outline_within(a, symbols, limit, outline, out));
        return;
    }
    if let Some(art) = own_effects_art(n, symbols, outline) {
        let _off = DrawnOff::set();
        outline_within(&art, symbols, limit, outline, out);
        return;
    }
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
        && reshapes_instance_art(n, outline)
    {
        if symbols.art(symbol).is_some()
            && let Some(art) = InstanceArt::nested(symbols.document(), n)
            && let Some(placed) = art.place(&art.art, None)
        {
            let _placed = Placement::enter(art.placement);
            outline_within(&placed, symbols, limit, outline, out);
        }
        return;
    }
    if let Some(pd) = n.path_data() {
        match limit {
            Some(r) => push_cut(out, &pd.to_bezpath(), r),
            None => out.extend(pd.to_bezpath()),
        }
    } else if n.children().is_none()
        && let Some(b) = n.geometric_bounds()
        && let Some(b) = meet(Some(b), limit)
    {
        out.extend(b.to_path(0.1));
    }
    // An image is also outlined where its own fills and strokes paint with their effects, as
    // [`hit_leaf`] picks it there ([`image_paint`]).
    if !outline && matches!(n.kind, NodeKind::Image(_)) {
        for (bp, ..) in image_paint(Some(symbols.document()), n).iter() {
            match limit {
                Some(r) => push_cut(out, bp, r),
                None => out.extend(bp.iter()),
            }
        }
    }
    let Some(children) = n.children() else { return };
    let outline = outline || previews_off(n);
    // A template layer keeps its masks in Outline view ([`MasksKept`]).
    let _kept = MasksKept::enter(n, false);
    if n.clips()
        && let Some((clip, rest)) = crate::split_clipping_path(children)
    {
        let Some(inner) = limit_within(symbols.document(), clip, limit, outline) else { return };
        rest.for_each(|c| outline_within(c, symbols, inner, outline, out));
        return;
    }
    children.iter().for_each(|c| outline_within(c, symbols, limit, outline, out));
}

/// The overlap of `a` and `b` (`a` alone without `b`), `None` when they do not overlap.
fn meet(a: Option<Rect>, b: Option<Rect>) -> Option<Rect> {
    let a = a?;
    let Some(b) = b else { return Some(a) };
    let r = Rect::new(a.x0.max(b.x0), a.y0.max(b.y0), a.x1.min(b.x1), a.y1.min(b.y1));
    (r.x0 <= r.x1 && r.y0 <= r.y1).then_some(r)
}

/// The parts of path `p`, flattened to lines, that lie inside `r`, appended to `out`.
fn push_cut(out: &mut BezPath, p: &BezPath, r: Rect) {
    use craft_geom::kurbo::PathEl;
    let (mut at, mut start, mut last) = (Point::ZERO, Point::ZERO, None::<Point>);
    let mut previous = None;
    let elements = p.iter().map(|el| {
        use PathEl::{CurveTo, LineTo, QuadTo};

        let from = previous;
        previous = el.end_point();
        // A curve and its chord both stay in the control box.
        match (from, el) {
            (Some(a), QuadTo(b, c)) if !boxes_meet(probe_control_box(Rect::from_points(a, b).union_pt(c)), r) => LineTo(c),
            (Some(a), CurveTo(b, c, d)) if !boxes_meet(probe_control_box(cubic_control_box(&CubicBez::new(a, b, c, d))), r) => LineTo(d),
            _ => el,
        }
    });
    craft_geom::kurbo::flatten(elements, 0.1, |el| {
        let to = match el {
            PathEl::MoveTo(q) => {
                (at, start, last) = (q, q, None);
                return;
            }
            PathEl::LineTo(q) => q,
            PathEl::ClosePath => start,
            _ => return,
        };
        if let Some((a, b)) = cut_segment(at, to, r) {
            if last != Some(a) {
                out.move_to(a);
            }
            out.line_to(b);
            last = Some(b);
        }
        at = to;
    });
}

/// The part of segment `a` to `b` inside `r`, `None` when none of it is.
fn cut_segment(a: Point, b: Point, r: Rect) -> Option<(Point, Point)> {
    let d = b - a;
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    for (p, q) in [(-d.x, a.x - r.x0), (d.x, r.x1 - a.x), (-d.y, a.y - r.y0), (d.y, r.y1 - a.y)] {
        if p.abs() < 1e-12 {
            if q < 0.0 {
                return None;
            }
        } else if p < 0.0 {
            t0 = t0.max(q / p);
        } else {
            t1 = t1.min(q / p);
        }
    }
    (t0 <= t1).then(|| (a + d * t0, a + d * t1))
}

/// The path of compound path `n` under `p`, for the Group Selection tool: the one whose outline is
/// within `tol`, else the innermost one whose area holds `p` (a hole inside an outer shape, an
/// island inside a hole). `None` when `n` isn't a compound path or no part is under `p`.
pub fn compound_part_at(n: &Node, p: Point, tol: f64) -> Option<NodeId> {
    let NodeKind::Compound { children, rule } = &n.kind else { return None };
    let parts: Vec<_> = children.iter().rev().filter_map(|c| c.path_data().map(|pd| (c.id, pd.to_bezpath(), pd.bounds()))).collect();
    if let Some((id, ..)) = parts.iter().find(|(_, bp, _)| stroke_contains(bp, 0.0, tol, p)) {
        return Some(*id);
    }
    // The innermost by the size of its box.
    let size = |b: &Option<Rect>| b.map_or(f64::INFINITY, |b| b.area());
    parts.iter().filter(|(_, bp, _)| fill_contains(bp, *rule, p)).min_by(|a, b| size(&a.2).total_cmp(&size(&b.2))).map(|(id, ..)| *id)
}

/// Objects (children of layers, or of `scope` in isolation mode) touched by a marquee rect, leaving
/// out those on a locked artboard ([`crate::LockedArtboards::holds_id`]). Symbol instances are measured
/// by their art ([`Node::geometric_bounds_with`]), and outside that box, except in outline, they are
/// touched where the live geometry effects of a clipping path in their art show it, or where the
/// geometry effects of their active fill or stroke reshape the art. Images are also touched, except
/// in outline, where their own fills and strokes paint outside their box, and area type and type on
/// a path where their letters stand out of it. The art of a clip group or of a layer with a
/// clipping mask counts only when the marquee meets the region its clipping path clips to, and then
/// only within that region's bounds. In isolation mode the clipping mask of the isolated container,
/// or of the parent of the single object isolated, does not limit the marquee, as it does not limit
/// the selection tools' clicks. Except in outline, a path or compound path with geometry effects, and
/// the members of a group or layer with geometry effects of its own, are touched where the art those
/// effects draw lies ([`set_drawn_art`]), as clicks hit them.
pub fn marquee(doc: &Document, r: Rect, scope: Option<NodeId>, leaves: bool) -> Vec<NodeId> {
    marquee_with(
        doc,
        Probe::Rect(r),
        scope,
        leaves,
        Rules { painted_rects: false, whole_compounds: false, skip_guides: false, ignore_fills: false, type_path_only: false },
        false,
    )
}

/// [`marquee`] in the view the canvas shows: with `outline` (Outline view), and below a layer
/// whose Preview is off, ordinary masks do not restrict the drawn contours, as
/// the clicks of [`HitOptions::outline`] do. With `skip_guides` (Lock Guides is on or the guides
/// are hidden, as [`HitOptions::skip_guides`]), the paths made into guides are not touched, at the
/// top or inside a group, so a group is not taken for a guide in it (#8538).
pub fn marquee_in_view(doc: &Document, r: Rect, scope: Option<NodeId>, leaves: bool, outline: bool, skip_guides: bool) -> Vec<NodeId> {
    marquee_with(
        doc,
        Probe::Rect(r),
        scope,
        leaves,
        Rules { painted_rects: false, whole_compounds: false, skip_guides, ignore_fills: false, type_path_only: false },
        outline,
    )
}

/// Candidates for whole-object enclosure by a loop bounded by `r`. Eligibility and group
/// traversal follow [`marquee_in_view`]; compounds contribute the complete path they paint.
pub fn enclosure_candidates(doc: &Document, r: Rect, scope: Option<NodeId>, outline: bool, skip_guides: bool) -> Vec<NodeId> {
    marquee_with(
        doc,
        Probe::Rect(r),
        scope,
        true,
        Rules { painted_rects: false, whole_compounds: true, skip_guides, ignore_fills: false, type_path_only: false },
        outline,
    )
}

/// Options for [`touched_by_path`].
#[derive(Clone, Copy, Debug, Default)]
pub struct PathTouchOptions {
    /// Isolation scope (same as [`HitOptions::scope`]).
    pub scope: Option<NodeId>,
    /// Outline view mode (same as [`HitOptions::outline`]).
    pub outline: bool,
    /// Leave out guide paths (same as [`HitOptions::skip_guides`]).
    pub skip_guides: bool,
    /// Ignore filled interiors when selecting (outline and painted strokes remain selectable).
    pub ignore_fills: bool,
    /// Type Object Selection by Path Only (same as [`HitOptions::type_path_only`]).
    pub type_path_only: bool,
}

/// Individual leaf objects touched along the polyline `points` under [`PathTouchOptions`].
/// Paths and compounds count where the polyline crosses their outline or painted stroke, and
/// their painted fill unless `opt.outline` or `opt.ignore_fills` is set; text, images, meshes,
/// and symbol instances follow painted/bounds hit rules under `opt.scope` (isolation), layers,
/// clipping masks, `opt.skip_guides`, `opt.ignore_fills`, and `opt.type_path_only`.
pub fn touched_by_path(doc: &Document, points: &[Point], opt: PathTouchOptions) -> Vec<NodeId> {
    let Some(probe) = Probe::from_path(points) else { return Vec::new() };
    marquee_with(
        doc,
        probe,
        opt.scope,
        true,
        Rules {
            painted_rects: false,
            whole_compounds: true,
            skip_guides: opt.skip_guides,
            ignore_fills: opt.ignore_fills,
            type_path_only: opt.type_path_only,
        },
        opt.outline,
    )
}

/// Individual leaf objects reached by the filled, closed even-odd loop `points`. Retains the
/// loop's region and every ancestor clipping constraint through the final object test.
/// Visibility, isolation and guide eligibility follow [`touched_by_path`].
pub fn touched_by_loop(doc: &Document, points: &[Point], opt: PathTouchOptions) -> Vec<NodeId> {
    let Some(&first) = points.first().filter(|_| points.len() >= 3) else { return Vec::new() };
    let mut path = BezPath::new();
    path.move_to(first);
    for &p in &points[1..] {
        path.line_to(p);
    }
    path.close_path();
    let bounds = path.bounding_box();
    let Some(probe) = probe_in_regions(&[(path, FillRule::EvenOdd)], &Probe::Rect(bounds)) else { return Vec::new() };
    marquee_with(
        doc,
        probe,
        opt.scope,
        true,
        Rules {
            painted_rects: false,
            whole_compounds: true,
            skip_guides: opt.skip_guides,
            ignore_fills: opt.ignore_fills,
            type_path_only: opt.type_path_only,
        },
        opt.outline,
    )
}

/// The area of a clipping path, prepared for the marquees that meet it.
type ProbeArea = ClipArea<Vec<ProbeRegion>>;

/// A box tree that prunes distant segments and contours.
struct ProbeIndex<T> {
    bounds: Rect,
    node: ProbeIndexNode<T>,
}

enum ProbeIndexNode<T> {
    Leaves(Vec<(Rect, T)>),
    Branch(Box<ProbeIndex<T>>, Box<ProbeIndex<T>>),
}

impl<T> ProbeIndex<T> {
    fn new(mut entries: Vec<(Rect, T)>) -> Option<Self> {
        let bounds = entries.iter().map(|(b, _)| *b).reduce(|a, b| a.union(b))?;
        let node = if entries.len() <= 8 {
            ProbeIndexNode::Leaves(entries)
        } else {
            let mid = entries.len() / 2;
            let level = |b: Rect| if bounds.width() >= bounds.height() { b.center().x } else { b.center().y };
            entries.select_nth_unstable_by(mid, |(a, _), (b, _)| level(*a).total_cmp(&level(*b)));
            let right = entries.split_off(mid);
            ProbeIndexNode::Branch(Box::new(Self::new(entries)?), Box::new(Self::new(right)?))
        };
        Some(Self { bounds, node })
    }

    fn visit<'a>(&'a self, rect: Rect, take: &mut impl FnMut(&'a T)) {
        #[cfg(test)]
        tests::MARQUEE_REGION_WORK.set(tests::MARQUEE_REGION_WORK.get() + 1);
        if !boxes_meet(rect, self.bounds) {
            return;
        }
        match &self.node {
            ProbeIndexNode::Leaves(entries) => {
                for (b, value) in entries {
                    #[cfg(test)]
                    tests::MARQUEE_REGION_WORK.set(tests::MARQUEE_REGION_WORK.get() + 1);
                    if boxes_meet(rect, *b) {
                        take(value);
                    }
                }
            }
            ProbeIndexNode::Branch(left, right) => {
                left.visit(rect, take);
                right.visit(rect, take);
            }
        }
    }
}

/// One clipping region of a marquee, with its segments and closed contours near the marquee in indexes.
struct ProbeRegion {
    bounds: Rect,
    rule: FillRule,
    has_segments: bool,
    segments: Option<ProbeIndex<(usize, PathSeg)>>,
    contours: Option<ProbeIndex<(usize, ProbeContour)>>,
    winding_corrections: Option<ProbeIndex<WindingCorrection>>,
}

/// A closed contour of a [`ProbeRegion`], with an index of its edges when it has many.
struct ProbeContour {
    path: BezPath,
    edges: Option<ProbeIndex<PathSeg>>,
}

/// The line winding calculation can round the end of a segment away from its shared vertex.
struct WindingCorrection {
    right: f64,
    high: f64,
    delta: i32,
}

/// `bounds`, grown by the rounding error of its coordinates.
fn probe_control_box(bounds: Rect) -> Rect {
    let pad = 32.0 * f64::EPSILON * [bounds.x0, bounds.x1, bounds.y0, bounds.y1].into_iter().map(f64::abs).fold(0.0, f64::max);
    bounds.inflate(pad, pad)
}

/// The correction for line `seg` of a contour that ends at `right`, with the levels it counts at, when
/// its end rounds away from the shared vertex.
fn line_winding_correction(seg: PathSeg, right: f64) -> Option<(Rect, WindingCorrection)> {
    let PathSeg::Line(line) = seg else { return None };
    let end = line.p1.y;
    let rounded = line.eval(1.0).y;
    if end == rounded {
        return None;
    }
    let rect = Rect::from_points((0.0, end), (0.0, rounded));
    let delta = if rounded < end { 1 } else { -1 };
    Some((rect, WindingCorrection { right, high: rect.y1, delta }))
}

impl ProbeContour {
    fn winding(&self, p: Point, exact: bool) -> i32 {
        let Some(edges) = &self.edges else {
            #[cfg(test)]
            tests::MARQUEE_REGION_WORK.set(tests::MARQUEE_REGION_WORK.get() + self.path.elements().len());
            return if exact { self.path.segments().map(|s| exact_segment_winding(s, p)).sum() } else { self.path.winding(p) };
        };
        let level = Rect::new(edges.bounds.x0, p.y, p.x, p.y);
        let mut winding = 0;
        edges.visit(level, &mut |&seg| {
            winding += if exact { exact_segment_winding(seg, p) } else { BezPath::from_path_segments(std::iter::once(seg)).winding(p) };
        });
        winding
    }
}

impl ProbeRegion {
    fn new(bp: &BezPath, rule: FillRule, rect: Rect) -> Self {
        let closed = close_open_subpaths(bp);
        let bounds = closed.bounding_box();
        let has_segments = closed.segments().next().is_some();
        let reach = probe_control_box(rect.inflate(2.0 * BOUNDARY_STEP + 1e-6, 2.0 * BOUNDARY_STEP + 1e-6));
        let segments = ProbeIndex::new(
            closed
                .segments()
                .enumerate()
                .filter_map(|(i, seg)| {
                    let b = probe_control_box(seg.bounding_box().inflate(1e-6, 1e-6));
                    boxes_meet(b, reach).then_some((b, (i, seg)))
                })
                .collect(),
        );
        let mut corrections = Vec::new();
        let contours = ProbeIndex::new(
            closed.subpaths().enumerate().filter_map(|(i, elements)| prepare_probe_contour(i, elements, reach, &mut corrections)).collect(),
        );
        Self { bounds, rule, has_segments, segments, contours, winding_corrections: ProbeIndex::new(corrections) }
    }

    /// Adds to `cut` the parts of the region's contours that lie inside `rect`, in path order.
    fn push_edges(&self, cut: &mut BezPath, rect: Rect) {
        let Some(contours) = &self.contours else { return };
        let mut near = Vec::new();
        contours.visit(rect, &mut |(i, contour)| near.push((*i, &contour.path)));
        near.sort_unstable_by_key(|(i, _)| *i);
        for (_, path) in near {
            push_cut(cut, path, rect);
        }
    }

    /// A closed contour outside its control box winds zero times around the point, apart from line
    /// endpoints rounded during the non-exact winding calculation.
    fn fills(&self, p: Point, exact: bool) -> bool {
        let mut winding = 0;
        if let Some(contours) = &self.contours {
            contours.visit(Rect::from_points(p, p), &mut |(_, contour)| winding += contour.winding(p, exact));
        }
        if !exact && let Some(corrections) = &self.winding_corrections {
            let level = Point::new(0.0, p.y);
            corrections.visit(Rect::from_points(level, level), &mut |c| {
                if p.x > c.right && p.y < c.high {
                    winding += c.delta;
                }
            });
        }
        match self.rule {
            FillRule::NonZero => winding != 0,
            FillRule::EvenOdd => winding % 2 != 0,
        }
    }

    fn contains(&self, p: Point) -> bool {
        self.bounds.inflate(1e-6, 1e-6).contains(p) && (self.fills(p, false) || self.on_boundary(p))
    }

    fn on_boundary(&self, p: Point) -> bool {
        let Some(segments) = &self.segments else { return false };
        let reach = 2.0 * BOUNDARY_STEP + 1e-6;
        let mut near = Vec::new();
        segments.visit(Rect::from_points(p, p).inflate(reach, reach), &mut |entry| near.push(*entry));
        near.sort_unstable_by_key(|(i, _)| *i);
        effective_boundary(near.into_iter().map(|(_, seg)| seg), p, |sample| self.fills(sample, true))
    }
}

/// Contour `i` of a region with its box, or `None` when it does not meet `reach`. Its line corrections
/// for points to the right of it go to `corrections`.
fn prepare_probe_contour(
    i: usize,
    elements: &[craft_geom::kurbo::PathEl],
    reach: Rect,
    corrections: &mut Vec<(Rect, WindingCorrection)>,
) -> Option<(Rect, (usize, ProbeContour))> {
    let segments = || craft_geom::kurbo::segments(elements.iter().copied());
    let bounds =
        segments().map(|s| control_box(&s)).reduce(|a, b| a.union(b)).or_else(|| elements.first()?.end_point().map(|p| Rect::from_points(p, p)))?;
    let bounds = probe_control_box(bounds);
    if reach.x1 > bounds.x1 && reach.y0 <= bounds.y1 && bounds.y0 <= reach.y1 {
        corrections.extend(segments().filter_map(|s| line_winding_correction(s, bounds.x1)));
    }
    if !boxes_meet(bounds, reach) {
        return None;
    }
    let edges = if elements.len() > 32 { ProbeIndex::new(segments().map(|s| (probe_control_box(control_box(&s)), s)).collect()) } else { None };
    Some((bounds, (i, ProbeContour { path: BezPath::from_vec(elements.to_vec()), edges })))
}

/// What a marquee or drag path probes: an axis-aligned rectangle ([`Probe::Rect`]), or a list of
/// line segments clipped to the active clipping regions ([`Probe::Path`]). Rectangles under a
/// mask retain its filled constraints ([`Probe::ClippedRect`]) until testing individual objects.
#[derive(Clone)]
enum Probe {
    Rect(Rect),
    /// A rectangular area retaining every clipping constraint, each the area of one clipping path.
    ClippedRect {
        rect: Rect,
        parts: Rc<Vec<Rc<ProbeArea>>>,
        /// Query boundary clipped once, shared across objects and clones of this probe.
        boundary: Rc<OnceCell<Option<Probe>>>,
    },
    Path {
        segs: Rc<[(Point, Point)]>,
        bounds: Rect,
    },
}

impl Probe {
    fn from_path(pts: &[Point]) -> Option<Self> {
        let &first = pts.first()?;
        let (segs, bounds) = if pts.len() == 1 {
            (vec![(first, first)], Rect::from_points(first, first))
        } else {
            let mut bounds = Rect::from_points(first, first);
            let mut segs = Vec::with_capacity(pts.len() - 1);
            for w in pts.windows(2) {
                bounds = bounds.union_pt(w[1]);
                segs.push((w[0], w[1]));
            }
            (segs, bounds)
        };
        Some(Self::Path { segs: Rc::from(segs), bounds })
    }

    fn meets_box(&self, b: Rect) -> bool {
        match self {
            Self::Rect(r) => {
                let crosses = (b.width() == 0.0 || b.height() == 0.0) && b.x0 <= r.x1 && r.x0 <= b.x1 && b.y0 <= r.y1 && r.y0 <= b.y1;
                b.intersect(*r).area() > 0.0 || r.contains(b.origin()) || crosses
            }
            Self::ClippedRect { rect, parts, .. } => {
                if !Self::Rect(*rect).meets_box(b) {
                    return false;
                }
                let shared = Rect::new(rect.x0.max(b.x0), rect.y0.max(b.y0), rect.x1.min(b.x1), rect.y1.min(b.y1));
                // A frame edge in every region, or a region edge in the frame, witnesses
                // their common area, including a region wholly enclosed by the frame.
                constrained_segments(&shared.to_path(0.1), shared, parts).is_some() || self.clipped_boundary().is_some_and(|p| p.meets_box(b))
            }
            Self::Path { segs, bounds } => segs_meet_box(segs, *bounds, b),
        }
    }

    /// The marquee and mask edges inside every constraint. A new constraint gets a new cache.
    fn clipped_boundary(&self) -> Option<&Probe> {
        let Self::ClippedRect { rect, parts, boundary } = self else { return None };
        boundary
            .get_or_init(|| {
                #[cfg(test)]
                tests::MARQUEE_BOUNDARY_BUILDS.set(tests::MARQUEE_BOUNDARY_BUILDS.get() + 1);
                let mut cut = BezPath::new();
                push_cut(&mut cut, &rect.to_path(0.1), *rect);
                let mut add = |regions: &Vec<ProbeRegion>| regions.iter().for_each(|region| region.push_edges(&mut cut, *rect));
                parts.iter().for_each(|area| area.each_shapes(&mut add));
                constrain_cut(&cut, *rect, parts)
            })
            .as_ref()
    }

    fn meets_reach(&self, b: Rect) -> bool {
        match self {
            Self::Rect(r) | Self::ClippedRect { rect: r, .. } => b.x0 <= r.x1 && r.x0 <= b.x1 && b.y0 <= r.y1 && r.y0 <= b.y1,
            Self::Path { segs, bounds } => segs_meet_box(segs, *bounds, b),
        }
    }

    /// Can the probe touch drawn art that `within` holds ([`DrawnBox::within`])? The margin is wider than
    /// the distance at which a loop's segments touch an edge ([`crosses_painted_edge`]).
    fn meets_drawn(&self, within: Rect) -> bool {
        self.meets_reach(within.inflate(1e-2, 1e-2))
    }

    fn touches_outline_path(&self, path: &PathData) -> bool {
        match self {
            Self::Rect(r) => craft_geom::hit::intersects_rect(path, *r),
            Self::ClippedRect { rect, parts, .. } => constrained_segments(&path.to_bezpath(), *rect, parts).is_some(),
            Self::Path { segs, bounds } => path_touches_bezpath(&path.to_bezpath(), None, StrokeTest::None, segs, *bounds),
        }
    }
}

#[derive(Clone, Copy)]
enum StrokeTest<'a> {
    None,
    Appearance(&'a Appearance, FillRule),
    Layer(&'a StrokeLayer, FillRule),
}

impl<'a> StrokeTest<'a> {
    fn reach(self) -> f64 {
        match self {
            Self::None => 0.0,
            Self::Appearance(ap, _) => ap.painted_strokes().map(|s| s.reach()).fold(0.0_f64, f64::max),
            Self::Layer(st, _) => {
                if st.width.is_finite() && st.width > 0.0 {
                    st.reach()
                } else {
                    0.0
                }
            }
        }
    }

    fn hits_segment(self, bp: &BezPath, a: Point, b: Point) -> bool {
        match self {
            Self::None => false,
            Self::Appearance(ap, rule) => ap.stroke_hit_segment(bp, rule, a, b),
            Self::Layer(st, rule) => painted_stroke_hit_segment(st, bp, rule, a, b),
        }
    }
}

/// `bp` with every open subpath closed, as a fill draws it.
pub(crate) fn close_open_subpaths(bp: &BezPath) -> Cow<'_, BezPath> {
    let mut open = false;
    let mut needs = false;
    for el in bp.elements() {
        match el {
            PathEl::MoveTo(_) => {
                needs |= open;
                open = true;
            }
            PathEl::ClosePath => open = false,
            _ => {}
        }
    }
    if !(needs || open) {
        return Cow::Borrowed(bp);
    }
    let mut out = BezPath::new();
    let mut open = false;
    for &el in bp.elements() {
        match el {
            PathEl::MoveTo(_) => {
                if open {
                    out.close_path();
                }
                open = true;
            }
            PathEl::ClosePath => open = false,
            _ => {}
        }
        out.push(el);
    }
    if open {
        out.close_path();
    }
    Cow::Owned(out)
}

fn segs_meet_box(segs: &[(Point, Point)], bounds: Rect, b: Rect) -> bool {
    if b.x1 < bounds.x0 || bounds.x1 < b.x0 || b.y1 < bounds.y0 || bounds.y1 < b.y0 {
        return false;
    }
    segs.iter().any(|&(sa, sb)| cut_segment(sa, sb, b).is_some())
}

fn seg_touches_line(seg: PathSeg, a: Point, b: Point) -> bool {
    let bb = seg.bounding_box().inflate(1e-6, 1e-6);
    if !bb.contains(a) && cut_segment(a, b, bb).is_none() {
        return false;
    }
    if a == b {
        return seg.nearest(a, 1e-9).distance_sq <= 1e-12;
    }
    let line = Line::new(a, b);
    if seg.intersect_line(line).iter().any(|x| (-1e-9..=1.0 + 1e-9).contains(&x.line_t) && (-1e-9..=1.0 + 1e-9).contains(&x.segment_t)) {
        return true;
    }
    // Handles collinear overlap in both directions and endpoints lying directly on the other segment.
    seg.nearest(a, 1e-9).distance_sq <= 1e-12
        || seg.nearest(b, 1e-9).distance_sq <= 1e-12
        || line.nearest(seg.start(), 1e-9).distance_sq <= 1e-12
        || line.nearest(seg.end(), 1e-9).distance_sq <= 1e-12
}

fn path_bounds_with_dots(bp: &BezPath) -> Option<Rect> {
    let mut out: Option<Rect> = (bp.segments().next().is_some()).then(|| bp.bounding_box());
    for el in bp.elements() {
        if let PathEl::MoveTo(p) = *el {
            out = Some(out.map_or_else(|| Rect::from_points(p, p), |r| r.union_pt(p)));
        }
    }
    out
}

fn path_touches_bezpath(bp: &BezPath, fill: Option<FillRule>, stroke: StrokeTest<'_>, probe_segs: &[(Point, Point)], probe_bounds: Rect) -> bool {
    let reach = stroke.reach();
    let Some(base_box) = path_bounds_with_dots(bp) else { return false };
    let hit_box = if reach.is_finite() { base_box.inflate(reach + 1e-6, reach + 1e-6) } else { base_box };
    if reach.is_finite() && !segs_meet_box(probe_segs, probe_bounds, hit_box) {
        return false;
    }
    let outline_bp = if fill.is_some() { close_open_subpaths(bp) } else { Cow::Borrowed(bp) };
    let segs: Vec<PathSeg> = outline_bp.segments().collect();
    let has_stroke = reach > 0.0;
    for &(sa, sb) in probe_segs {
        if reach.is_finite() && cut_segment(sa, sb, hit_box).is_none() {
            continue;
        }
        if segs.iter().any(|&seg| seg_touches_line(seg, sa, sb)) {
            return true;
        }
        if let Some(rule) = fill
            && (fill_contains(&outline_bp, rule, sa) || (sb != sa && fill_contains(&outline_bp, rule, sb)))
        {
            return true;
        }
        if has_stroke && stroke.hits_segment(bp, sa, sb) {
            return true;
        }
    }
    false
}

/// Does a marquee touch the visible fill or stroke of a type path, using the path paint tests?
fn type_path_touches(n: &Node, symbols: &SymbolBoxes, probe: &Probe, ignore_fills: bool) -> bool {
    let Some(shape) = n.type_path_shape() else { return false };
    let _placed = Placement::type_path(n);
    painted_path_touches(&shape, symbols, probe, ignore_fills)
}

fn painted_path_touches(shape: &Node, symbols: &SymbolBoxes, probe: &Probe, ignore_fills: bool) -> bool {
    if let Some(art) = drawn_art(symbols, shape, false) {
        let _off = DrawnOff::set();
        return art.iter().any(|a| a.visible && painted_path_touches(a, symbols, probe, ignore_fills));
    }
    if !matches!(shape.kind, NodeKind::Compound { .. })
        && let Some(children) = shape.children()
    {
        return children.iter().any(|c| c.visible && painted_path_touches(c, symbols, probe, ignore_fills));
    }
    let Some(bp) = shape.stroke_path() else { return false };
    let ap = &shape.appearance;
    let rule = match shape.kind {
        NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. } => rule,
        _ => return false,
    };
    let fill = (!ignore_fills && ap.has_visible_fill()).then_some(rule);
    if fill.is_none() && ap.painted_strokes().next().is_none() {
        return false;
    }
    shape_touches(&bp, fill, StrokeTest::Appearance(ap, rule), probe)
}

/// Does `probe` touch the outline `bp`, its inside by the rule `fill`, or `stroke` along it?
fn shape_touches(bp: &BezPath, fill: Option<FillRule>, stroke: StrokeTest<'_>, probe: &Probe) -> bool {
    match probe {
        Probe::Path { segs, bounds } => path_touches_bezpath(bp, fill, stroke, segs, *bounds),
        Probe::ClippedRect { rect, parts, .. } => {
            constrained_segments(bp, *rect, parts).is_some_and(|p| shape_touches(bp, fill, stroke, &p))
                || probe.clipped_boundary().is_some_and(|p| shape_touches(bp, fill, stroke, p))
        }
        Probe::Rect(r) => {
            let corners = [r.origin(), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1), r.origin()];
            let segs: Vec<_> = corners.windows(2).map(|w| (w[0], w[1])).collect();
            bp.segments().any(|seg| r.contains(seg.start())) || path_touches_bezpath(bp, fill, stroke, &segs, *r)
        }
    }
}

/// Does `probe` (`Rect` or `ClippedRect`) touch the type path of `t` (its baselines, area frame,
/// or on-path curve), including when the probe wholly encloses or intersects it?
fn probe_touches_type_path(n: &Node, t: &crate::TextObject, probe: &Probe) -> bool {
    let h = n.projection();
    let project = |q: Point| h.as_ref().and_then(|h| h.apply(q)).unwrap_or(q);
    let touches_point = |q: Point| match probe {
        Probe::Rect(r) => r.contains(q),
        Probe::ClippedRect { rect, parts, .. } => rect.contains(q) && areas_contain(parts, q),
        Probe::Path { segs, bounds } => {
            segs_meet_box(segs, *bounds, Rect::from_points(q, q))
                && segs.iter().any(|&(sa, sb)| seg_touches_line(PathSeg::Line(Line::new(q, q)), sa, sb))
        }
    };
    let mut baselines = PathData::default();
    let mut has_baseline = false;
    for (a, b) in t.baselines() {
        let (pa, pb) = (project(t.xf * a), project(t.xf * b));
        if pa == pb {
            if touches_point(pa) {
                return true;
            }
        } else {
            has_baseline = true;
            baselines
                .subpaths
                .push(craft_geom::SubPath { anchors: vec![craft_geom::Anchor::corner(pa), craft_geom::Anchor::corner(pb)].into(), closed: false });
        }
    }
    if has_baseline && probe.touches_outline_path(&baselines) {
        return true;
    }
    let (crate::TextKind::Area { frame: path } | crate::TextKind::OnPath { path, .. }) = &t.kind else {
        return false;
    };
    let mut path = path.transformed(t.xf);
    if h.is_some() {
        let piece = path.bounds().map_or(1.0, |b| (b.width().max(b.height()) / 64.0).max(0.25));
        path = crate::live::map_nonlinear(&path, piece, project);
    }
    probe.touches_outline_path(&path) || path.subpaths.iter().filter(|sp| sp.anchors.len() == 1).any(|sp| touches_point(sp.anchors[0].p))
}

/// Does a path probe touch text object `t` (in `n`), following [`hit_leaf`] (`type_path_only`
/// picks baselines/frame/type-path; otherwise area type skips the empty part of its frame)? The
/// letters that stand out of a frame or away from a path are tested by [`letters_touch`].
fn path_touches_text(n: &Node, t: &crate::TextObject, s: &SymbolBoxes, probe: &Probe, rules: Rules) -> bool {
    let Probe::Path { segs, bounds } = probe else { return false };
    let bounds = *bounds;
    if !n.geometric_bounds_with(s).is_some_and(|b| segs_meet_box(segs, bounds, b)) {
        return false;
    }
    if rules.type_path_only {
        let h = n.projection();
        let project = |q: Point| h.as_ref().and_then(|h| h.apply(q)).unwrap_or(q);
        for (a, b) in t.baselines() {
            let seg = PathSeg::Line(Line::new(project(t.xf * a), project(t.xf * b)));
            if segs.iter().any(|&(sa, sb)| seg_touches_line(seg, sa, sb)) {
                return true;
            }
        }
        let (crate::TextKind::Area { frame: path } | crate::TextKind::OnPath { path, .. }) = &t.kind else {
            return false;
        };
        let mut path = path.transformed(t.xf);
        if h.is_some() {
            let piece = path.bounds().map_or(1.0, |b| (b.width().max(b.height()) / 64.0).max(0.25));
            path = crate::live::map_nonlinear(&path, piece, project);
        }
        return path_touches_bezpath(&path.to_bezpath(), None, StrokeTest::None, segs, bounds);
    }
    if let crate::TextKind::Area { frame } = &t.kind
        && n.projection().is_none()
    {
        let frame_bp = frame.transformed(t.xf).to_bezpath();
        if path_touches_bezpath(&frame_bp, None, StrokeTest::None, segs, bounds) {
            return true;
        }
        let Some(lines) = t.cached_bounds else {
            return true;
        };
        if lines.width() <= 0.0 && lines.height() <= 0.0 {
            return false;
        }
        return type_box_touches(t, stroked_type_box(t, lines), probe);
    }
    true
}

/// Where along `line` the regions of `area` cover it, as ranges of its parameter, ascending and apart
/// from each other. A place where the line only touches the area is a range without a length.
fn probed_ranges(area: &ClipArea<Vec<&ProbeRegion>>, line: Line) -> Vec<(f64, f64)> {
    match area {
        ClipArea::Shapes(regions) => {
            let mut ranges = vec![];
            for region in regions {
                if cut_segment(line.p0, line.p1, region.bounds.inflate(1e-6, 1e-6)).is_some() {
                    region.clip_line(line, &mut ranges);
                }
            }
            joined_ranges(ranges, 0.0)
        }
        ClipArea::Union(areas) => joined_ranges(areas.iter().flat_map(|area| probed_ranges(area, line)).collect(), 0.0),
        ClipArea::Overlap(areas) => {
            let Some((first, others)) = areas.split_first() else { return vec![] };
            let mut shown = probed_ranges(first, line);
            for area in others {
                if shown.is_empty() {
                    break;
                }
                shown = common_ranges(&shown, &probed_ranges(area, line), line);
            }
            shown
        }
    }
}

/// Where the ranges `a` and `b` of the parameter of `line`, each ascending and apart from each other,
/// share a stretch or a point. Gaps smaller than the crossing tolerance count as point contacts.
/// The tolerance scales with the line's endpoint coordinates, is capped at 1e-6 document units,
/// and is divided by the line length and limited to `PARAM_TIE` in parameter space.
fn common_ranges(a: &[(f64, f64)], b: &[(f64, f64)], line: Line) -> Vec<(f64, f64)> {
    let size = [line.p0.x, line.p0.y, line.p1.x, line.p1.y].into_iter().fold(1.0, |size: f64, v| size.max(v.abs()));
    let tie = PARAM_TIE.min((1e-12 * size).min(1e-6) / line.p0.distance(line.p1));
    joined_ranges(ranges_in_both(a, b, -tie), 0.0)
}

/// Clips `probe_segs` to `area` (each region closed as `fill_contains` fills it), returning `None` when
/// no segment meets it.
fn clip_probe_to_area(probe_segs: &[(Point, Point)], probe_bounds: Rect, area: &ProbeArea) -> Option<Probe> {
    let near = |region: &&ProbeRegion| region.has_segments && boxes_meet(region.bounds.inflate(1e-6, 1e-6), probe_bounds);
    let probed = area.borrowed().map(&mut |regions| regions.iter().filter(near).collect::<Vec<_>>());
    if !probed.holds(&|regions| !regions.is_empty()) {
        return None;
    }
    let mut clipped: Vec<(Point, Point)> = Vec::new();
    for &(sa, sb) in probe_segs {
        if sa == sb {
            if probed.holds(&|regions| regions.iter().any(|region| region.contains(sa))) {
                clipped.push((sa, sa));
            }
            continue;
        }
        let line = Line::new(sa, sb);
        clipped.extend(probed_ranges(&probed, line).into_iter().map(|(t0, t1)| (line.eval(t0), line.eval(t1))));
    }
    let &(first_a, first_b) = clipped.first()?;
    let bounds = clipped.iter().skip(1).fold(Rect::from_points(first_a, first_b), |r, &(a, b)| r.union_pt(a).union_pt(b));
    Some(Probe::Path { segs: Rc::from(clipped), bounds })
}

impl ProbeRegion {
    /// Adds to `intervals` the parts of `line` inside the filled region or on its boundary.
    fn clip_line(&self, line: Line, intervals: &mut Vec<(f64, f64)>) {
        let mut touches = Vec::new();
        if let Some(segments) = &self.segments {
            // The rounded differences in cut_segment can accept a box just past the line's ends.
            let rect = probe_control_box(Rect::from_points(line.p0, line.p1));
            segments.visit(rect, &mut |(_, seg)| {
                if cut_segment(line.p0, line.p1, seg.bounding_box().inflate(1e-6, 1e-6)).is_some() {
                    probe_edge_contacts(line, *seg, &mut touches);
                }
            });
        }
        probe_line_intervals(line, touches, |p| self.fills(p, false), |p| self.on_boundary(p), intervals);
    }
}

/// Adds the filled spans and effective boundary contacts along a probe line.
fn probe_line_intervals(
    line: Line,
    mut touches: Vec<f64>,
    fills: impl Fn(Point) -> bool,
    on_boundary: impl Fn(Point) -> bool,
    intervals: &mut Vec<(f64, f64)>,
) {
    touches.sort_by(f64::total_cmp);
    touches.dedup();
    let mut ts = touches.clone();
    ts.extend([0.0, 1.0]);
    ts.sort_by(f64::total_cmp);
    let before = intervals.len();
    for (&t0, &t1) in ts.iter().zip(ts.iter().skip(1)) {
        if t1 <= t0 {
            continue;
        }
        let mid = line.eval(0.5 * (t0 + t1));
        if fills(mid) || on_boundary(mid) {
            intervals.push((t0, t1));
        }
    }
    let inside = intervals.get(before..).unwrap_or_default();
    let isolated: Vec<_> = touches
        .into_iter()
        .filter(|&t| {
            let preceding = inside.partition_point(|&(_, end)| end < t);
            inside.get(preceding).is_none_or(|&(start, _)| start > t) && on_boundary(line.eval(t))
        })
        .map(|t| (t, t))
        .collect();
    intervals.extend(isolated);
}

/// Adds to `touches` where along `line` it meets `seg` or passes through one of its ends.
fn probe_edge_contacts(line: Line, seg: PathSeg, touches: &mut Vec<f64>) {
    for x in seg.intersect_line(line) {
        if (-1e-9..=1.0 + 1e-9).contains(&x.line_t) && (-1e-9..=1.0 + 1e-9).contains(&x.segment_t) {
            touches.push(x.line_t.clamp(0.0, 1.0));
        }
    }
    for end_pt in [seg.start(), seg.end()] {
        let nr = line.nearest(end_pt, 1e-9);
        let end_tol = 1e-12 * end_pt.x.abs().max(end_pt.y.abs()).max(1.0);
        if nr.distance_sq <= end_tol * end_tol {
            touches.push(nr.t.clamp(0.0, 1.0));
        }
    }
}

/// Winding contribution of a `y`-monotonic subsegment using bisection for curves so elevated
/// quadratics (`c3 ≈ 1e-14`) do not suffer cubic-solver cancellation near cusps.
fn exact_winding_sub(sub: PathSeg, p: Point) -> i32 {
    let start = sub.start();
    let end = sub.end();
    let sign = if end.y > start.y {
        if p.y < start.y || p.y >= end.y {
            return 0;
        }
        -1
    } else if end.y < start.y {
        if p.y < end.y || p.y >= start.y {
            return 0;
        }
        1
    } else {
        return 0;
    };
    let (min_x, max_x) = match sub {
        PathSeg::Line(l) => (l.p0.x.min(l.p1.x), l.p0.x.max(l.p1.x)),
        PathSeg::Quad(q) => (q.p0.x.min(q.p1.x).min(q.p2.x), q.p0.x.max(q.p1.x).max(q.p2.x)),
        PathSeg::Cubic(c) => (c.p0.x.min(c.p1.x).min(c.p2.x).min(c.p3.x), c.p0.x.max(c.p1.x).max(c.p2.x).max(c.p3.x)),
    };
    if p.x < min_x {
        return 0;
    }
    if p.x >= max_x {
        return sign;
    }
    match sub {
        PathSeg::Line(_) => {
            let a = end.y - start.y;
            let b = start.x - end.x;
            let c = a * start.x + b * start.y;
            if (a * p.x + b * p.y - c) * f64::from(sign) <= 0.0 { sign } else { 0 }
        }
        PathSeg::Quad(_) | PathSeg::Cubic(_) => {
            let increasing = end.y > start.y;
            let (mut lo, mut hi) = (0.0_f64, 1.0_f64);
            for _ in 0..54 {
                let mid = 0.5 * (lo + hi);
                if (sub.eval(mid).y < p.y) == increasing {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            if p.x >= sub.eval(0.5 * (lo + hi)).x { sign } else { 0 }
        }
    }
}

/// Winding contribution of a segment along the ray to the left of `p`.
/// Uses monotonic intervals to avoid cancellation in nearly quadratic cubics.
pub fn exact_segment_winding(seg: PathSeg, p: Point) -> i32 {
    // A line is already monotonic. Evaluating it at t = 1 can round away
    // a small endpoint offset that decides whether the ray crosses it.
    if matches!(seg, PathSeg::Line(_)) {
        return exact_winding_sub(seg, p);
    }
    craft_geom::kurbo::ParamCurveExtrema::extrema_ranges(&seg).into_iter().map(|range| exact_winding_sub(seg.subsegment(range), p)).sum()
}

fn exact_fill_contains(segs: &[PathSeg], rule: FillRule, p: Point) -> bool {
    let w: i32 = segs.iter().map(|&seg| exact_segment_winding(seg, p)).sum();
    match rule {
        FillRule::NonZero => w != 0,
        FillRule::EvenOdd => w % 2 != 0,
    }
}

/// Sample a branch leaving `p` along `s` at Euclidean distance `<= r_safe` from `p`.
fn sample_branch_at_radius(s: PathSeg, u: f64, forward: bool, p: Point, r_safe: f64) -> Option<(f64, Point)> {
    match s {
        PathSeg::Line(l) => {
            let end = if forward { l.p1 } else { l.p0 };
            let v = end - p;
            let len = v.hypot();
            if len <= 1e-12 {
                return None;
            }
            Some((v.y.atan2(v.x), p + v * (r_safe.min(len) / len)))
        }
        PathSeg::Quad(_) | PathSeg::Cubic(_) => {
            let target_u = if forward { 1.0 } else { 0.0 };
            let max_du = (target_u - u).abs();
            if max_du <= 1e-9 {
                return None;
            }
            let sign = if forward { 1.0 } else { -1.0 };
            let mut hi = max_du;
            let mut exits = (s.eval(u + sign * hi) - p).hypot() > r_safe;
            if !exits {
                let mut best_du = max_du;
                let mut best_d = (s.eval(u + sign * max_du) - p).hypot();
                for frac in [0.25_f64, 0.5, 0.75] {
                    let du = max_du * frac;
                    let d = (s.eval(u + sign * du) - p).hypot();
                    if d > r_safe {
                        hi = du;
                        exits = true;
                        break;
                    }
                    if d > best_d {
                        best_d = d;
                        best_du = du;
                    }
                }
                if !exits {
                    hi = best_du;
                }
            }
            let mut lo = 0.0_f64;
            if exits {
                for _ in 0..48 {
                    let mid = 0.5 * (lo + hi);
                    if (s.eval(u + sign * mid) - p).hypot() > r_safe {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                    if hi - lo <= 1e-12 {
                        break;
                    }
                }
            } else {
                lo = hi;
            }
            let pt = s.eval(u + sign * lo);
            let v = pt - p;
            (v.hypot2() > 1e-28).then(|| (v.y.atan2(v.x), pt))
        }
    }
}

struct IncidentNeighborhood {
    incident: Vec<(PathSeg, f64, f64)>,
    d_min: f64,
    r_safe: f64,
}

/// Collect segments incident to `p` and clamp `r_safe` below half the distance to any separate
/// nearby contour so local samples never step across an adjacent gap.
fn nearby_incident_segments(segs: impl Iterator<Item = PathSeg>, p: Point, max_step: f64) -> Option<IncidentNeighborhood> {
    let mut nearby: Vec<(PathSeg, f64, f64)> = Vec::new();
    let mut d_min = f64::INFINITY;
    for s in segs {
        if !s.bounding_box().inflate(2.0 * max_step + 1e-6, 2.0 * max_step + 1e-6).contains(p) {
            continue;
        }
        let nr = s.nearest(p, 1e-12);
        let d = nr.distance_sq.sqrt();
        d_min = d_min.min(d);
        nearby.push((s, nr.t.clamp(0.0, 1.0), d));
    }
    let contact_tol = 1e-12 * p.x.abs().max(p.y.abs()).max(1.0);
    if d_min > contact_tol {
        return None;
    }
    let incident_tol = (4.0 * d_min).max(1e-15);
    let mut r_safe = max_step;
    let mut incident: Vec<(PathSeg, f64, f64)> = Vec::new();
    for (s, u, d) in nearby {
        if d <= incident_tol {
            incident.push((s, u, d));
        } else if d > 0.0 {
            r_safe = r_safe.min(0.5 * d);
        }
    }
    (!incident.is_empty() && r_safe > 0.0).then_some(IncidentNeighborhood { incident, d_min, r_safe })
}

/// Returns `true` when `p` lies on a contour of `segs` and at least one immediately adjacent angular
/// sector around `p` is filled under `rule` (without stepping across any other contour).
fn point_on_effective_boundary(rule: FillRule, segs: &[PathSeg], p: Point) -> bool {
    effective_boundary(segs.iter().copied(), p, |sample| exact_fill_contains(segs, rule, sample))
}

/// The farthest from a point that [`effective_boundary`] looks round it.
const BOUNDARY_STEP: f64 = 1e-2;

/// [`point_on_effective_boundary`] for contour segments `segs` near `p`, where `fills` says whether the
/// region fills a point.
fn effective_boundary(segs: impl Iterator<Item = PathSeg>, p: Point, fills: impl Fn(Point) -> bool) -> bool {
    let Some(near) = nearby_incident_segments(segs, p, BOUNDARY_STEP) else {
        return false;
    };
    let branches = boundary_branches(&near, p);
    if branches.is_empty() {
        return false;
    }
    if let [(a, _)] = branches.as_slice() {
        let angles = [a + std::f64::consts::FRAC_PI_2, a - std::f64::consts::FRAC_PI_2, a + std::f64::consts::PI];
        return angles.into_iter().any(|angle| boundary_ray_fills(&near, p, angle, &fills));
    }

    // Check chord midpoints between adjacent branches (line or curve) inside the clear disc
    // B(p, r_safe), handling narrow line-curve and asymmetric curve-curve cusps.
    let pairs = branches.iter().zip(branches.iter().cycle().skip(1));
    pairs.clone().any(|(&(angle, _), &(next, _))| {
        let gap = if next > angle { next - angle } else { next + std::f64::consts::TAU - angle };
        boundary_ray_fills(&near, p, angle + 0.5 * gap, &fills)
    }) || pairs.into_iter().any(|(&(angle, q0), &(next, q1))| {
        let gap = if next > angle { next - angle } else { next + std::f64::consts::TAU - angle };
        gap < std::f64::consts::FRAC_PI_2 && boundary_chord_fills(&near, q0, q1, &fills)
    })
}

/// The angle and the point, on the clear circle round `p`, of each branch that leaves `p`, by angle.
fn boundary_branches(near: &IncidentNeighborhood, p: Point) -> Vec<(f64, Point)> {
    let mut branches = Vec::new();
    for &(s, u, _) in &near.incident {
        if u < 1.0 - 1e-9
            && let Some(b) = sample_branch_at_radius(s, u, true, p, near.r_safe)
        {
            branches.push(b);
        }
        if u > 1e-9
            && let Some(b) = sample_branch_at_radius(s, u, false, p, near.r_safe)
        {
            branches.push(b);
        }
    }
    branches.sort_by(|a, b| a.0.total_cmp(&b.0));
    branches.dedup_by(|a, b| (a.0 - b.0).abs() <= 1e-12);
    if let [first, _, ..] = branches.as_slice()
        && (first.0 + std::f64::consts::TAU - branches.last().map_or(0.0, |b| b.0)).abs() <= 1e-12
    {
        branches.pop();
    }
    branches
}

/// Is the region filled next to `p` toward `angle`, before the first branch that way?
fn boundary_ray_fills(near: &IncidentNeighborhood, p: Point, angle: f64, fills: &impl Fn(Point) -> bool) -> bool {
    let dir = craft_geom::Vec2::new(angle.cos(), angle.sin());
    let ray = Line::new(p, p + dir * near.r_safe);
    let mut min_t: Option<f64> = None;
    for &(s, _, d_s) in &near.incident {
        let min_t_eps = if near.d_min == 0.0 && d_s > 0.0 { 0.0 } else { (2.0 * near.d_min / near.r_safe).max(1e-15) };
        for x in s.intersect_line(ray) {
            if x.line_t > min_t_eps && x.line_t <= 1.0 && (-1e-9..=1.0 + 1e-9).contains(&x.segment_t) {
                min_t = Some(min_t.map_or(x.line_t, |m| m.min(x.line_t)));
            }
        }
    }
    let sample_t = min_t.map_or(0.5, |mt| 0.5 * mt);
    let sample = p + dir * (near.r_safe * sample_t);
    sample != p && fills(sample)
}

/// Is the region filled halfway between branch points `q0` and `q1`, with no branch between them?
fn boundary_chord_fills(near: &IncidentNeighborhood, q0: Point, q1: Point, fills: &impl Fn(Point) -> bool) -> bool {
    if (q1 - q0).hypot2() <= 1e-28 {
        return false;
    }
    let chord = Line::new(q0, q1);
    let clear = !near.incident.iter().any(|&(s, _, _)| {
        s.intersect_line(chord).iter().any(|x| x.line_t > 1e-3 && x.line_t < 1.0 - 1e-3 && (-1e-9..=1.0 + 1e-9).contains(&x.segment_t))
    });
    clear && fills(q0.lerp(q1, 0.5))
}

/// What a marquee ([`marquee_with`]) takes, besides where it is: whether a compound path is
/// touched by every path it paints (`whole_compounds`, for an enclosing loop's candidates),
/// whether the paths made into guides are left out (`skip_guides`: Lock Guides is on or the
/// guides are hidden, [`HitOptions::skip_guides`] for the marquee), and whether path-probe
/// selection ignores filled interiors (`ignore_fills`).
#[derive(Clone, Copy)]
struct Rules {
    /// Outlined text keeps painted frame interiors selectable by rectangle, as live text does.
    painted_rects: bool,
    whole_compounds: bool,
    skip_guides: bool,
    ignore_fills: bool,
    type_path_only: bool,
}

impl Rules {
    /// Is `n` a path made into a guide that the marquee leaves out?
    fn skips(self, n: &Node) -> bool {
        self.skip_guides && matches!(n.kind, NodeKind::Path { guide: true, .. })
    }
}

/// Is `n` a layer whose Preview is off (its art is drawn and clicked in outline)?
fn previews_off(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Layer { preview: false, .. })
}

fn marquee_with(doc: &Document, probe: Probe, scope: Option<NodeId>, leaves: bool, rules: Rules, outline: bool) -> Vec<NodeId> {
    let _walk = ArtWalk::open();
    let drawn = doc.with_open_fills_hidden();
    let doc: &Document = &drawn;
    let mut out = Vec::new();
    // The locks first: they copy the kept art boxes that `symbols` takes, and `symbols` keeps theirs.
    let locks = doc.locked_artboards_kept();
    let symbols = doc.kept_symbol_boxes().keeping(&locks.symbols);
    // The objects the marquee may touch ([`Top`]).
    let tops: Vec<Top<'_>> = match scope.and_then(|s| doc.node(s)) {
        // Isolated art whose layer, or a group around it, was locked or hidden afterwards: the
        // marquee touches none of it, as clicks don't (#5309).
        Some(s) if !doc.is_editable(s.id) => vec![],
        Some(s) => match s.children() {
            Some(c) => {
                // In an isolated clip group or live object, its members by their own geometry, as
                // clicks take them ([`edits_inside`], [`edits_sources`]).
                let drawn =
                    if s.clips() || edits_sources(s, scope) { None } else { touched_in_art(s, &symbols, &probe, rules, outline || previews_off(s)) };
                c.iter()
                    .enumerate()
                    .filter(|(i, c)| !c.is_ruler_guide() && !shaper_hides(s, *i, scope))
                    .map(|(_, c)| (c, Some(probe.clone()), outline, None, drawn.clone()))
                    .collect()
            }
            // A single object isolated: only it.
            None => doc
                .parent_of(s.id)
                .and_then(|p| doc.node(p))
                .and_then(|p| p.children())
                .into_iter()
                .flat_map(|c| c.iter().filter(|c| c.id == s.id).map(|c| (c, Some(probe.clone()), outline, None, None)))
                .collect(),
        },
        // The objects of the layers, looking through sublayers (hidden, locked and template ones
        // are left out).
        None => doc
            .layers
            .iter()
            .filter(|l| l.visible && !l.locked && !l.is_template() && doc.pattern_edit.as_ref().is_none_or(|e| e.layer == l.id))
            .flat_map(|l| layer_objects(l, &symbols, &probe, outline, rules, None))
            .collect(),
    };
    /// The objects of layer `l`, each with the part of `probe` that the clipping masks of `l` and of
    /// the sublayers it is in leave, whether it is in outline, and for the clipping mask of `l`,
    /// `probe` for its edge test. The clipping mask itself counts by its own geometry under the
    /// outer masks alone. In a layer whose own geometry effects reshape its art, each object
    /// comes with the objects that art touches ([`touched_in_art`]), `drawn` when a layer around
    /// `l` has such effects.
    fn layer_objects<'a>(
        l: &'a Node,
        s: &SymbolBoxes,
        probe: &Probe,
        outline: bool,
        rules: Rules,
        drawn: Option<Rc<HashSet<NodeId>>>,
    ) -> Vec<Top<'a>> {
        let mut out = vec![];
        let outline = outline || previews_off(l);
        let drawn = drawn.or_else(|| touched_in_art(l, s, probe, rules, outline));
        let inner = probe_in_view_parent(s, l, probe, outline);
        let clip_at = l.clipping_path_index();
        for (i, c) in l.children().into_iter().flatten().enumerate() {
            if c.is_layer() {
                if let Some(inner) = if drawn.is_some() { Some(probe.clone()) } else { inner.clone() }
                    && c.visible
                    && !c.locked
                    && !c.is_template()
                {
                    out.extend(layer_objects(c, s, &inner, outline, rules, drawn.clone()));
                }
            } else if !c.is_ruler_guide() {
                if drawn.is_some() {
                    out.push((c, Some(probe.clone()), outline, None, drawn.clone()));
                } else if Some(i) == clip_at {
                    out.push((c, Some(probe.clone()), outline, Some(probe.clone()), None));
                } else if inner.is_some() {
                    out.push((c, inner.clone(), outline, None, None));
                }
            }
        }
        out
    }
    /// The ids of the objects of the art that group or layer `n` draws with its own geometry
    /// effects ([`drawn_art`]) that `probe` touches, as [`collect_leaves`] collects them.
    /// `None` in outline and when it has no such effects.
    fn touched_in_art(n: &Node, s: &SymbolBoxes, probe: &Probe, rules: Rules, outline: bool) -> Option<Rc<HashSet<NodeId>>> {
        let art = drawn_art_near(s, n, outline, |b| probe.meets_drawn(b))?;
        let _off = DrawnOff::set();
        let mut ids = vec![];
        for a in art.iter().filter(|a| a.visible) {
            collect_leaves(a, s, probe, None, rules, false, &mut ids);
        }
        Some(Rc::new(ids.into_iter().collect()))
    }
    /// The objects inside `n` that a marquee collects ([`collect_leaves`]) whose ids are in
    /// `drawn` ([`touched_in_art`]), into `out`: leaves, and groups whose own fills and strokes
    /// the art paints there.
    fn collect_drawn(n: &Node, drawn: &HashSet<NodeId>, scope: Option<NodeId>, out: &mut Vec<NodeId>) {
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            if !c.visible || c.locked || shaper_hides(n, i, scope) {
                continue;
            }
            if is_leaf(c) {
                if drawn.contains(&c.id) {
                    out.push(c.id);
                }
            } else {
                if drawn.contains(&c.id) && !c.is_layer() {
                    out.push(c.id);
                }
                collect_drawn(c, drawn, scope, out);
            }
        }
    }
    /// Does `probe` touch `clip`, the clipping path of a clip group or of a layer with a
    /// clipping mask, on the edge of the region its live effects give it ([`clip_region`]), where
    /// the clip shows? Never in outline, nor without live effects: its own geometry counts then.
    fn clip_edge_touches(clip: &Node, probe: &Probe, outline: bool) -> bool {
        if outline {
            return false;
        }
        clip_region(clip).is_some_and(|region| {
            region.as_ref().as_ref().is_some_and(|(bp, _)| {
                // The edge of the region is its outline with each open subpath closed, as `fill_contains` fills it.
                let mut edge = PathData::from_bezpath(bp);
                edge.subpaths.iter_mut().for_each(|sp| sp.closed = true);
                probe.touches_outline_path(&edge)
            })
        })
    }
    /// Is `n` collected whole by [`collect_leaves`], not by its members?
    fn is_leaf(n: &Node) -> bool {
        !matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. } | NodeKind::Intertwine { .. })
    }
    /// Does `probe` touch `art`, the art that `n` draws with its geometry effects ([`drawn_art`])? A
    /// blend, an envelope, a mesh and a placed document, which are touched by their own box without
    /// such effects, are touched by the box round that art too.
    fn drawn_art_touches(n: &Node, art: &[Node], s: &SymbolBoxes, probe: &Probe, rules: Rules) -> bool {
        let _off = DrawnOff::set();
        if rules.ignore_fills
            && matches!(n.kind, NodeKind::Mesh(_))
            && let Probe::Path { segs, bounds } = probe
        {
            return crosses_painted_edge(art, segs, *bounds);
        }
        let boxed = match &n.kind {
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::PlacedDocument(_) => true,
            NodeKind::Mesh(_) => !matches!(probe, Probe::Path { .. }),
            _ => false,
        };
        // Under a mask, a placed document is touched where its art paints: a turned page does not
        // fill the corners of its box.
        let turned = matches!((&n.kind, probe), (NodeKind::PlacedDocument(_), Probe::ClippedRect { .. }));
        let by_box = boxed && !turned && !draws_copies(n);
        let painted = matches!(n.kind, NodeKind::Text(_)) || boxed && !by_box;
        let rules = Rules { painted_rects: rules.painted_rects || painted, ..rules };
        art.iter().any(|a| a.visible && (by_box && box_touches(a, s, probe) || touches(a, s, probe, None, rules, false)))
    }
    /// Does `probe` touch `n`? It skips the children of a Shaper Group that clicks skip
    /// ([`shaper_hides`]). An Intertwine group is touched by its members, and a repeat is touched
    /// by the copies it draws, as clicks hit them. Objects of every other kind except paths,
    /// compound paths, layers and groups are touched by their box, and an image or a symbol
    /// instance also where its fills and strokes paint outside it ([`painted_touches`]). Type is
    /// also touched on the letters that stand out of its box ([`letters_touch`]), except with Type
    /// Object Selection by Path Only. A clipping
    /// path is touched by its own geometry under outer masks alone, and on the edge of its region
    /// ([`clip_edge_touches`]).
    fn touches(n: &Node, s: &SymbolBoxes, probe: &Probe, scope: Option<NodeId>, rules: Rules, outline: bool) -> bool {
        let _kept = MasksKept::enter(n, false);
        // Locked or hidden guides are not touched ([`Rules::skips`]).
        if rules.skips(n) {
            return false;
        }
        // A path or compound path whose geometry effects reshape it, or a group, layer or live object
        // whose own geometry effects reshape its art, is touched where that art is drawn ([`drawn_art`]).
        let own_place = outline || previews_off(n) || rules.type_path_only && matches!(n.kind, NodeKind::Text(_));
        if let Some(art) = drawn_art_near(s, n, own_place, |b| probe.meets_drawn(b)) {
            return drawn_art_touches(n, &art, s, probe, rules);
        }
        if let Probe::ClippedRect { rect, parts, .. } = probe
            && matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        {
            // Reject off-marquee art before computing any shared mask edges. Reach includes strokes.
            if !n.reach_bounds_with(s).is_some_and(|b| probe.meets_reach(b.inflate(1e-6, 1e-6))) {
                return false;
            }
            if rules.painted_rects && !outline {
                return painted_path_touches(n, s, probe, rules.ignore_fills);
            }
            // Rectangular probes select path contours, including isolated anchors, under every mask.
            // Other objects keep their frame, painted-item and instance-art selection rules.
            let anchor_touches = |path: &PathData| path.anchors().any(|(_, _, a)| rect.contains(a.p) && areas_contain(parts, a.p));
            let anchors_touch = match &n.kind {
                NodeKind::Path { path, .. } => anchor_touches(path),
                NodeKind::Compound { children, .. } => children
                    .iter()
                    .filter(|c| !rules.skips(c) && (rules.whole_compounds || c.visible))
                    .filter_map(|c| c.path_data())
                    .any(anchor_touches),
                _ => false,
            };
            if anchors_touch {
                return true;
            }
            let edges = match &n.kind {
                NodeKind::Path { path, .. } => vec![path.to_bezpath()],
                NodeKind::Compound { children, .. } => {
                    vec![crate::node::presized_bezpath(children.iter().filter(|c| !rules.skips(c)).filter_map(|c| c.path_data()))]
                }
                _ => vec![],
            };
            let rules = Rules { ignore_fills: true, ..rules };
            return edges.iter().any(|bp| constrained_segments(bp, *rect, parts).is_some_and(|p| touches(n, s, &p, scope, rules, true)))
                || probe.clipped_boundary().is_some_and(|p| touches(n, s, p, scope, rules, true));
        }
        match &n.kind {
            NodeKind::Path { path, rule, .. } => match probe {
                Probe::Rect(_) if rules.painted_rects && !outline => painted_path_touches(n, s, probe, rules.ignore_fills),
                Probe::Rect(r) | Probe::ClippedRect { rect: r, .. } => craft_geom::hit::intersects_rect(path, *r),
                Probe::Path { segs, bounds } => {
                    if !n.reach_bounds_with(s).is_some_and(|b| probe.meets_reach(b.inflate(1e-6, 1e-6))) {
                        return false;
                    }
                    let bp = path.to_bezpath();
                    let fill = (!outline && !rules.ignore_fills && n.appearance.has_visible_fill()).then_some(*rule);
                    let stroke = if outline { StrokeTest::None } else { StrokeTest::Appearance(&n.appearance, *rule) };
                    path_touches_bezpath(&bp, fill, stroke, segs, *bounds)
                }
            },
            NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } | NodeKind::Intertwine { children } => {
                let outline = outline || previews_off(n);
                let inner = probe_in_view_parent(s, n, probe, outline);
                let clip_at = n.clipping_path_index();
                children.iter().enumerate().any(|(i, c)| {
                    c.visible
                        && !shaper_hides(n, i, scope)
                        && if Some(i) == clip_at {
                            let mask_outline = outline || matches!(probe, Probe::Path { .. });
                            plain(true, || touches(c, s, probe, scope, rules, mask_outline)) || clip_edge_touches(c, probe, outline)
                        } else {
                            inner.as_ref().is_some_and(|p| touches(c, s, p, scope, rules, outline))
                        }
                })
            }
            NodeKind::Compound { .. } if rules.painted_rects && !outline && matches!(probe, Probe::Rect(_)) => {
                painted_path_touches(n, s, probe, rules.ignore_fills)
            }
            NodeKind::Compound { children, rule } if rules.whole_compounds => match probe {
                // Guide contours left out ([`Rules::skips`]) don't make the compound a candidate.
                Probe::Rect(r) | Probe::ClippedRect { rect: r, .. } => {
                    children.iter().filter(|c| !rules.skips(c)).filter_map(|c| c.path_data()).any(|path| craft_geom::hit::intersects_rect(path, *r))
                }
                Probe::Path { segs, bounds } => {
                    if !n.reach_bounds_with(s).is_some_and(|b| probe.meets_reach(b.inflate(1e-6, 1e-6))) {
                        return false;
                    }
                    let bp = crate::node::presized_bezpath(children.iter().filter(|c| !rules.skips(c)).filter_map(|c| c.path_data()));
                    if bp.elements().is_empty() {
                        return false;
                    }
                    let fill = (!outline && !rules.ignore_fills && n.appearance.has_visible_fill()).then_some(*rule);
                    let stroke = if outline { StrokeTest::None } else { StrokeTest::Appearance(&n.appearance, *rule) };
                    path_touches_bezpath(&bp, fill, stroke, segs, *bounds)
                }
            },
            NodeKind::Compound { children, .. } => children.iter().any(|c| c.visible && touches(c, s, probe, scope, rules, outline)),
            NodeKind::Repeat(spec) => {
                if outline {
                    let art = live_art(s.document(), n, true);
                    let _ids = OutlineTypeIds::enter(n, s);
                    art.iter().any(|copy| touches(copy, s, probe, scope, rules, true))
                } else {
                    spec.expand(Some(s.document())).iter().enumerate().any(|(i, copy)| {
                        let _placed = Placement::copy(n, i, copy);
                        touches(copy, s, probe, scope, rules, false)
                    })
                }
            }
            // A symbol instance is touched by its box, and outside it where the live geometry
            // effects of a clipping path in its art show the art, where letters in its art paint
            // outside their frames or away from their paths, or where the geometry effects of
            // its active fill or stroke reshape the art ([`painted_touches`]). In the art of another
            // instance walked outside that instance's box, it is touched only by its own art
            // ([`ArtOnly`]) and those shapes.
            NodeKind::SymbolInstance { .. } => {
                !ArtOnly::on() && box_touches(n, s, probe)
                    || instance_art_touches(n, s, probe, rules, outline)
                    || !outline && painted_touches(n, s, probe, rules.ignore_fills)
            }
            // An image is touched by its frame (exact quad on path probes; outline-only when
            // ignoring fill areas or in Outline mode with Show Images in Outline Mode off), and
            // outside it where its own fills and strokes paint.
            NodeKind::Image(_) => {
                let frame_hit = match probe {
                    Probe::Rect(_) | Probe::ClippedRect { .. } => box_touches(n, s, probe),
                    Probe::Path { segs, bounds } => {
                        if let Some(frame) = n.image_frame() {
                            let fill = (!rules.ignore_fills && !(outline && !s.document().setup.outline_images)).then_some(FillRule::NonZero);
                            path_touches_bezpath(&frame, fill, StrokeTest::None, segs, *bounds)
                        } else {
                            box_touches(n, s, probe)
                        }
                    }
                };
                frame_hit || !outline && painted_touches(n, s, probe, rules.ignore_fills)
            }
            // Retain the exact placed frame alongside every loop and clipping constraint.
            NodeKind::PlacedDocument(p) if matches!(probe, Probe::ClippedRect { .. }) => {
                let corners = p.corners();
                let mut frame = BezPath::new();
                frame.move_to(corners[0]);
                for &corner in &corners[1..] {
                    frame.line_to(corner);
                }
                frame.close_path();
                probe_in_regions(&[(frame, FillRule::NonZero)], probe).is_some_and(|p| p.clipped_boundary().is_some())
            }
            NodeKind::Text(t) => {
                !outline && !rules.type_path_only && type_path_touches(n, s, probe, rules.ignore_fills)
                    || match probe {
                        Probe::Rect(_) | Probe::ClippedRect { .. } if rules.type_path_only => probe_touches_type_path(n, t, probe),
                        Probe::Rect(_) | Probe::ClippedRect { .. } => box_touches(n, s, probe),
                        Probe::Path { .. } => path_touches_text(n, t, s, probe, rules),
                    }
                    || !rules.type_path_only && {
                        let painted = Rules { painted_rects: true, ..rules };
                        let in_art = || outlined_type_touches(n, s, probe, |art| touches(art, s, probe, None, painted, false));
                        // In a symbol's art outside the instance's box, where the letters paint, as
                        // clicks hit them there.
                        letters_touch(n, t, probe)
                            && (!ArtOnly::on() || !outline && in_art())
                            // Past those boxes, on the strokes in its inline graphics.
                            || ArtOnly::on() && !outline && inline_strokes_meet(n, t, s, probe) && in_art()
                            // Past the letters' boxes, on the miter spikes of their strokes, some of
                            // which are outlined as fills.
                            || !outline
                                && letter_spikes_meet(n, t, |b| letter_box_touches(t, b, probe))
                                && outlined_strokes(n, t, s)
                                    .is_some_and(|art| touches(&art, s, probe, None, Rules { ignore_fills: false, ..painted }, false))
                    }
            }
            NodeKind::Mesh(m) => match probe {
                Probe::Path { segs, bounds } => {
                    let bp = m.outline().to_bezpath();
                    if outline {
                        path_touches_bezpath(&bp, None, StrokeTest::None, segs, *bounds)
                            || path_touches_bezpath(&m.lines().to_bezpath(), None, StrokeTest::None, segs, *bounds)
                    } else {
                        let fill = (!rules.ignore_fills).then_some(FillRule::NonZero);
                        path_touches_bezpath(&bp, fill, StrokeTest::None, segs, *bounds)
                    }
                }
                Probe::Rect(_) | Probe::ClippedRect { .. } => box_touches(n, s, probe),
            },
            // A blend or an envelope is touched by its box, and in outline also where its evaluated
            // art draws past the clipping paths in its sources. In Preview only the layers of
            // symbols in that art whose Preview is off draw so. A blend with letters that stand out
            // of its type is touched by its keys and steps, as clicks hit them.
            NodeKind::Blend { .. } | NodeKind::Envelope { editing: false, .. } => {
                box_touches(n, s, probe)
                    || matches!(n.kind, NodeKind::Blend { .. })
                        && n.letters_past_bounds(Some(s)) > 0.0
                        && n.reach_bounds_with(s).is_some_and(|b| probe.meets_reach(b))
                        && {
                            let art = live_art(s.document(), n, outline);
                            let _ids = outline.then(|| OutlineTypeIds::enter(n, s));
                            art.iter().enumerate().filter(|(_, a)| a.visible).any(|(i, a)| {
                                let _placed = Placement::copy(n, i, a);
                                touches(a, s, probe, None, rules, outline)
                            })
                        }
                    || !mask_outline(outline) && outlined_touches(n, s, probe, rules)
                    || mask_outline(outline) && holds_mask(n, s) && {
                        let art = live_art(s.document(), n, true);
                        let _ids = OutlineTypeIds::enter(n, s);
                        art.iter().any(|a| a.visible && touches(a, s, probe, None, rules, true))
                    }
            }
            _ => box_touches(n, s, probe),
        }
    }
    /// Does `probe` touch the shapes that the fills and strokes of image or symbol
    /// instance `n` paint ([`image_paint`]), where clicks hit them ([`hit_painted`])? Only when
    /// `probe` meets the reach of `n` ([`Node::reach_bounds_with`]).
    fn painted_touches(n: &Node, s: &SymbolBoxes, probe: &Probe, ignore_fills: bool) -> bool {
        n.reach_bounds_with(s).is_some_and(|b| probe.meets_reach(b))
            && image_paint(Some(s.document()), n).iter().any(|(bp, rule, item)| match probe {
                Probe::Rect(r) => craft_geom::hit::intersects_rect(&PathData::from_bezpath(bp), *r),
                Probe::ClippedRect { .. } => probe.touches_outline_path(&PathData::from_bezpath(bp)),
                Probe::Path { segs, bounds } => match item {
                    AppearanceItem::Fill(_) => !ignore_fills && path_touches_bezpath(bp, Some(*rule), StrokeTest::None, segs, *bounds),
                    AppearanceItem::Stroke(st) => st.width > 0.0 && path_touches_bezpath(bp, None, StrokeTest::Layer(st, *rule), segs, *bounds),
                },
            })
    }
    /// Does `probe` touch the box of `n`? A box with no width or no height (an instance of
    /// a symbol that draws a straight line) is touched where the probe crosses it.
    fn box_touches(n: &Node, s: &SymbolBoxes, probe: &Probe) -> bool {
        n.geometric_bounds_with(s).is_some_and(|b| probe.meets_box(b))
    }
    /// Does `probe` touch the art of symbol instance `n` placed as the canvas draws it, as
    /// it touches a group of that art? Only for art whose clipping paths have live geometry effects
    /// ([`SymbolBoxes::art`]), for art with letters that can paint outside the frames or away from
    /// the paths of their type ([`SymbolBoxes::letters_leave`]), or for any art while [`ArtOnly`] is
    /// on, and only when `probe` meets the instance's reach ([`Node::reach_bounds_with`],
    /// [`with_outlined`]): elsewhere the art lies within the instance's box, except in layers whose
    /// Preview is off, which are then touched alone ([`outlined_touches`]). Not once the marquee has
    /// placed as many objects of symbol art as [`ArtWalk`] allows.
    fn instance_art_touches(n: &Node, s: &SymbolBoxes, probe: &Probe, rules: Rules, outline: bool) -> bool {
        let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return false };
        if !s.places_art(symbol) {
            return false;
        }
        let whole = outline || s.art(symbol).is_some_and(|a| a.reshaped.is_some() || ArtOnly::on()) || s.letters_leave(n);
        if !whole && !s.outlines_a_layer(symbol) {
            return false;
        }
        let opt = HitOptions { outline, ..HitOptions::default() };
        let reach = if outline { click_reach(n, s, opt) } else { with_outlined(n, s, opt, n.reach_bounds_with(s)) };
        if !reach.is_some_and(|b| probe.meets_reach(b)) {
            return false;
        }
        let _walk = ArtWalk::open();
        if ArtWalk::used_up() {
            return false;
        }
        if outline {
            let Some(source) = s.symbol_art(symbol) else { return false };
            let NodeKind::SymbolInstance { xf, .. } = &n.kind else { return false };
            let size = s.slice_map(symbol, *xf).map_or_else(|| walk_size(source), |m| m.most_placed_with(source, s));
            if !ArtWalk::take(size) {
                return false;
            }
        }
        let Some(art) = InstanceArt::of(s.document(), n) else { return false };
        if !outline && !ArtWalk::take(art.size()) {
            return false;
        }
        #[cfg(test)]
        ARTS_WALKED.with(|c| c.set(c.get() + 1));
        let Some(placed) = art.place(&art.art, None).filter(|placed| placed.visible) else { return false };
        let _placed = Placement::enter(art.placement);
        if !whole {
            return outlined_touches(&placed, s, probe, rules);
        }
        let _art_only = ArtOnly::set();
        touches(&placed, s, probe, None, rules, outline)
    }
    /// Does `probe` touch the art of a layer in `n` whose Preview is off, where no clipping path
    /// around that layer hides it? `n` is placed symbol art in Preview. The art beside the layer
    /// is left out: the instance's box holds it.
    fn outlined_touches(n: &Node, s: &SymbolBoxes, probe: &Probe, rules: Rules) -> bool {
        match &n.kind {
            NodeKind::Layer { .. } if previews_off(n) && !n.is_template() => {
                let _art_only = ArtOnly::set();
                touches(n, s, probe, None, rules, true)
            }
            NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } | NodeKind::Intertwine { children } => {
                let _kept = MasksKept::enter(n, false);
                let Some(inner) = probe_in_view_parent(s, n, probe, false) else { return false };
                let clip_at = n.clipping_path_index();
                children
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| Some(*i) != clip_at)
                    .any(|(i, c)| c.visible && !shaper_hides(n, i, None) && outlined_touches(c, s, &inner, rules))
            }
            NodeKind::SymbolInstance { .. } => instance_art_touches(n, s, probe, rules, false),
            NodeKind::Repeat(_) | NodeKind::Blend { .. } | NodeKind::Envelope { editing: false, .. } => {
                draws_outlined(n, s) && live_art(s.document(), n, false).iter().any(|a| a.visible && outlined_touches(a, s, probe, rules))
            }
            _ => false,
        }
    }
    fn collect_leaves(n: &Node, s: &SymbolBoxes, probe: &Probe, scope: Option<NodeId>, rules: Rules, outline: bool, out: &mut Vec<NodeId>) {
        let _kept = MasksKept::enter(n, false);
        match &n.kind {
            // The art of a symbol instance is one object with the instance's id, as [`art_hit`] takes it.
            NodeKind::Group { .. } if n.extras().drawn_instance => {
                if touches(n, s, probe, scope, rules, outline) {
                    out.push(n.id);
                }
            }
            NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } | NodeKind::Intertwine { children } => {
                let outline = outline || previews_off(n);
                // The members that the art its own geometry effects draw touches, and a group whose
                // own fills and strokes that art paints, as clicks hit it ([`member_chain`]).
                if let Some(drawn) = touched_in_art(n, s, probe, rules, outline) {
                    if drawn.contains(&n.id) && !n.is_layer() {
                        out.push(n.id);
                    }
                    collect_drawn(n, &drawn, scope, out);
                    return;
                }
                let inner = probe_in_view_parent(s, n, probe, outline);
                let clip_at = n.clipping_path_index();
                for (i, c) in children.iter().enumerate() {
                    if !c.visible || c.locked || shaper_hides(n, i, scope) {
                        continue;
                    }
                    if Some(i) == clip_at {
                        let before = out.len();
                        let mask_outline = outline || matches!(probe, Probe::Path { .. });
                        // The mask's own contours remain editable under outer masks alone.
                        plain(true, || collect_leaves(c, s, probe, scope, rules, mask_outline, out));
                        if out.len() == before && is_leaf(c) && clip_edge_touches(c, probe, outline) {
                            out.push(c.id);
                        }
                    } else if let Some(ref p) = inner {
                        collect_leaves(c, s, p, scope, rules, outline, out);
                    }
                }
            }
            _ => {
                if touches(n, s, probe, scope, rules, outline) {
                    out.push(n.id);
                }
            }
        }
    }
    for (t, probe, outline, edge, drawn) in tops {
        if !t.visible || t.locked || locks.holds_id(t.id) {
            continue;
        }
        // In a layer or isolated container whose own geometry effects reshape its art: by what
        // that art touches.
        if let Some(drawn) = drawn {
            if !leaves {
                let mut touched = false;
                t.walk(&mut |n| touched |= drawn.contains(&n.id));
                if touched {
                    out.push(t.id);
                }
            } else {
                // A leaf, or a group whose own fills and strokes the art paints, and its members.
                if drawn.contains(&t.id) && !t.is_layer() {
                    out.push(t.id);
                }
                if !is_leaf(t) {
                    collect_drawn(t, &drawn, scope, &mut out);
                }
            }
            continue;
        }
        // A layer's clipping mask counts by its own geometry ([`plain`]).
        let _mask = edge.is_some().then(DrawnOff::set);
        let mask_outline = outline || (edge.is_some() && matches!(probe, Some(Probe::Path { .. })));
        if leaves {
            let before = out.len();
            if let Some(ref p) = probe {
                collect_leaves(t, &symbols, p, scope, rules, mask_outline, &mut out);
            }
            if edge.as_ref().is_some_and(|e| out.len() == before && is_leaf(t) && clip_edge_touches(t, e, outline)) {
                out.push(t.id);
            }
        } else if probe.as_ref().is_some_and(|p| touches(t, &symbols, p, scope, rules, mask_outline))
            || edge.as_ref().is_some_and(|e| clip_edge_touches(t, e, outline))
        {
            out.push(t.id);
        }
    }
    out
}

/// An object a marquee may touch ([`marquee_with`]): the object, the part of the probe in which
/// it can be touched (`None` when nowhere), whether it is in outline, and for the clipping mask of a
/// layer, the probe whose edge test it also takes (`clip_edge_touches`), and in a layer or an
/// isolated container whose own geometry effects reshape its art, the ids of the objects of that art
/// the probe touches (`touched_in_art`).
type Top<'a> = (&'a std::sync::Arc<Node>, Option<Probe>, bool, Option<Probe>, Option<Rc<HashSet<NodeId>>>);

/// The part of a marquee `r` in which it can touch the children of `parent`. For a clip group or a
/// layer with a clipping mask, this is the bounding rectangle of [`probe_in_plain_clip`] for the plain
/// shapes of its clipping path; otherwise it is all of `r`. The returned rectangle is only a
/// broad restriction: it does not preserve holes or the common region of overlapping members.
pub fn marquee_in(parent: &Node, r: Rect) -> Option<Rect> {
    let Some(clip) = parent.clipping_path() else { return Some(r) };
    match probe_in_plain_clip(clip, &Probe::Rect(r)) {
        Some(Probe::Rect(inner)) | Some(Probe::ClippedRect { rect: inner, .. }) => Some(inner),
        _ => None,
    }
}

/// Restrict a view-aware probe only by masks that the view draws.
fn probe_in_view_parent(symbols: &SymbolBoxes, parent: &Node, probe: &Probe, outline: bool) -> Option<Probe> {
    if outline && !(MASKS_KEPT.get() || TEMPLATE_MASKS.get()) && !keeps_masks(parent) && !parent.is_template() {
        Some(probe.clone())
    } else {
        match parent.clipping_path() {
            Some(clip) => probe_in_clip(symbols, clip, probe, mask_outline(outline) && !parent.is_template()),
            None => Some(probe.clone()),
        }
    }
}

/// The part of `probe` in which it can touch the art that `clip` clips (the clipping path of
/// a clip group or of a layer with a clipping mask), or `None` when `probe` meets none of
/// those regions: the region its live effects, its members' overlap or its letters give it
/// ([`shown_region`]), else, and with `outline`, its plain shapes ([`probe_in_plain_clip`]).
fn probe_in_clip(symbols: &SymbolBoxes, clip: &Node, probe: &Probe, outline: bool) -> Option<Probe> {
    // A probe away from the type is ruled out before its letters are outlined.
    let away = || clip.reach_bounds_with(symbols).is_some_and(|b| !probe.meets_reach(b.inflate(1e-6, 1e-6)));
    if !outline && holds_type(clip) && !needs_region(clip) && away() && clip_reach_covers_letters(clip) {
        return None;
    }
    match (!outline).then(|| shown_region(symbols.document(), clip)).flatten() {
        Some(region) => probe_in_regions(region.as_ref().as_slice(), probe),
        None => probe_in_plain_clip(clip, probe),
    }
}

/// Does the reach box include the measured ink of every clipping text object?
fn clip_reach_covers_letters(clip: &Node) -> bool {
    !any_clipping(clip, |n| match &n.kind {
        NodeKind::Text(t) => {
            if n.projection().is_some() || t.runs.iter().any(|r| r.inline.is_some()) {
                return true;
            }
            match t.ink() {
                None => true,
                Some(None) => false,
                Some(Some(ink)) if matches!(t.kind, crate::TextKind::Point) => !t.local_bounds().contains_rect(ink),
                Some(Some(_)) => t.letters_box().is_none(),
            }
        }
        NodeKind::Group { clip: true, .. } | NodeKind::Layer { clip: true, .. } => true,
        _ => crate::live::is_live(n),
    })
}

/// The part of `probe` inside the area of the plain shapes of `clip` ([`clip_plain_area`]).
fn probe_in_plain_clip(clip: &Node, probe: &Probe) -> Option<Probe> {
    let area = clip_plain_area(clip);
    probe_in_area(area.borrowed().map(&mut |shapes| shapes.as_slice()), probe)
}

/// The flattened edges of `bp` inside the rectangle and every clipping constraint.
fn constrained_segments(bp: &BezPath, rect: Rect, parts: &[Rc<ProbeArea>]) -> Option<Probe> {
    let mut cut = BezPath::new();
    push_cut(&mut cut, bp, rect);
    constrain_cut(&cut, rect, parts)
}

fn constrain_cut(cut: &BezPath, rect: Rect, parts: &[Rc<ProbeArea>]) -> Option<Probe> {
    let segs: Vec<_> = cut.segments().map(|s| (s.start(), s.end())).collect();
    if segs.is_empty() {
        return None;
    }
    parts.iter().try_fold(Probe::Path { segs: Rc::from(segs), bounds: rect }, |p, area| {
        let Probe::Path { segs, bounds } = p else { return None };
        clip_probe_to_area(&segs, bounds, area)
    })
}

/// Is `p` in every one of `areas`, or on an effective fill boundary of their regions?
fn areas_contain(areas: &[Rc<ProbeArea>], p: Point) -> bool {
    areas.iter().all(|area| area.holds(&|regions| regions.iter().any(|region| region.contains(p))))
}

/// The part of `probe` inside `regions`, or `None` when it meets none of them.
fn probe_in_regions(regions: &[(BezPath, FillRule)], probe: &Probe) -> Option<Probe> {
    probe_in_area(ClipArea::Shapes(regions), probe)
}

/// The part of `probe` inside `area`, or `None` when it does not meet it.
fn probe_in_area(area: ClipArea<&[(BezPath, FillRule)]>, probe: &Probe) -> Option<Probe> {
    match probe {
        Probe::Rect(r) | Probe::ClippedRect { rect: r, .. } => {
            let rect = rect_in_area(&area, *r)?;
            let mut parts = match probe {
                Probe::ClippedRect { parts, .. } => parts.clone(),
                _ => Rc::new(vec![]),
            };
            let regions = area.map(&mut |shapes| shapes.iter().map(|(bp, rule)| ProbeRegion::new(bp, *rule, *r)).collect());
            Rc::make_mut(&mut parts).push(Rc::new(regions));
            Some(Probe::ClippedRect { rect, parts, boundary: Rc::new(OnceCell::new()) })
        }
        Probe::Path { segs, bounds } => {
            let reach = bounds.inflate(1e-6, 1e-6);
            let near = |(bp, _): &&(BezPath, FillRule)| boxes_meet(bp.bounding_box(), reach);
            let prepared = area.map(&mut |shapes| shapes.iter().filter(near).map(|(bp, rule)| ProbeRegion::new(bp, *rule, *bounds)).collect());
            clip_probe_to_area(segs, *bounds, &prepared)
        }
    }
}

/// The part of `r` in the box round `area`, or `None` when `r` does not meet the area. The members of an
/// overlap are tested one after the other, so `r` can meet all of them where they do not overlap.
fn rect_in_area(area: &ClipArea<&[(BezPath, FillRule)]>, r: Rect) -> Option<Rect> {
    // The edge of a region is its outline with each open subpath closed, as `fill_contains` fills it.
    let meets = |(bp, rule): &(BezPath, FillRule)| {
        let mut edge = PathData::from_bezpath(bp);
        edge.subpaths.iter_mut().for_each(|sp| sp.closed = true);
        fill_contains(bp, *rule, r.center()) || craft_geom::hit::intersects_rect(&edge, r)
    };
    match area {
        ClipArea::Shapes(shapes) if !shapes.iter().any(meets) => None,
        ClipArea::Shapes(shapes) => shapes.iter().map(|(bp, _)| bp.bounding_box()).reduce(|a, b| a.union(b)).map(|b| r.intersect(b)),
        ClipArea::Union(areas) => areas.iter().filter_map(|area| rect_in_area(area, r)).reduce(|a, b| a.union(b)),
        ClipArea::Overlap(areas) if areas.is_empty() => None,
        ClipArea::Overlap(areas) => areas.iter().try_fold(r, |r, area| rect_in_area(area, r)),
    }
}

#[cfg(test)]
mod tests;
