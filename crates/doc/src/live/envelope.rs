use super::expand::{Hooks, Outliner, Tiles, Warper, map_node, placement_size, reserve_placement_work};
use super::mesh::{Coons, GradientMesh, MeshPoint, grid_len, grid_points, surface_of};
use super::{Affine, Arc, Color, Deserialize, Node, NodeId, NodeKind, PathData, Point, Rect, Serialize, Vec2, yes};
use crate::pattern::MaskScope;
use crate::symbols::SymbolBoxes;
use craft_geom::Homography;

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// How an envelope distorts its content.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum EnvelopeKind {
    /// One of the 15 warp styles (`arc`, `arcLower`, … — see [`WarpStyle::from_id`]); bend and
    /// distortions in percent (-100..100).
    Warp {
        style: String,
        #[serde(default)]
        bend: f64,
        #[serde(default)]
        h: f64,
        #[serde(default)]
        v: f64,
        #[serde(default = "yes")]
        horizontal: bool,
        /// The map the warp draws with: [`WARP_NET`](super::WARP_NET) for its style's Bézier net,
        /// 0 (as in files from before the version existed) for [`warp_point`](super::warp_point).
        #[serde(default, skip_serializing_if = "is_zero")]
        version: u32,
    },
    /// A `(rows+1)×(cols+1)` grid of points (row-major) the content's bounding box maps onto.
    Mesh {
        rows: u32,
        cols: u32,
        points: Vec<Point>,
        /// Each point's bezier handles (offsets, see [`H_RIGHT`] …), row-major like `points`.
        /// Empty: the smooth (Catmull-Rom) mesh through the points, as before handles existed;
        /// editing the mesh's points or handles on the canvas fills them in.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        handles: Vec<[Vec2; 4]>,
    },
    /// The content's bounding box maps onto the outline of this path.
    TopObject {
        path: PathData,
        /// The anchors (indices into the outline, the path's largest subpath, in its own order)
        /// at the top left, top right, bottom right and bottom left corners, as a saved file gives
        /// them or as the first edit of the outline found them. `None`: the corners are found from
        /// the outline.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        corners: Option<[u32; 4]>,
        /// Valid stored corners follow their anchors even without axes. When corners need to be
        /// found, the axes set their orientation. The axes also preserve how content is spread
        /// along a side with several segments during a shear. An envelope without axes gets them
        /// only when an edit turns it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        axes: Option<CornerAxes>,
    },
}

impl EnvelopeKind {
    /// The kind of a new envelope whose content maps onto the outline of `path` and turns with it.
    /// Corners found on anchors are stored, so that no rounding can move them to others.
    pub fn top_object(path: PathData) -> Self {
        let corners = Coons::top_object_corners(&path, None, None);
        Self::TopObject { path, corners, axes: Some(CornerAxes::PAGE) }
    }

    /// Whether this is a top object without corner axes.
    pub(crate) fn lacks_axes(&self) -> bool {
        matches!(self, Self::TopObject { axes: None, .. })
    }

    /// Give a top object without corner axes the axes along the page where `placement` draws the envelope
    /// ([`CornerAxes::along_page`]). Stored corners stay; without them, the ones found there are stored.
    /// The axes keep how each side shares out the content through a shear, and find the corners again when
    /// an edit removes one of their anchors. A `placement` that flattens or nearly
    /// flattens the envelope ([`usable_frame`]) leaves the kind as it is.
    pub(crate) fn start_axes(&mut self, placement: Affine) {
        let Self::TopObject { path, corners, axes: axes @ None } = self else { return };
        if !usable_frame(placement) {
            return;
        }
        let start = CornerAxes::along_page(placement);
        if corners.is_none() {
            *corners = Coons::top_object_corners(path, None, start.frame());
        }
        *axes = Some(start);
    }
}

/// The axes in which the corners of a top object are found ([`EnvelopeKind::TopObject`]): the turns,
/// reflections and slants of the envelope since they were first found, as the coefficients of a linear
/// map to the document.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CornerAxes([f64; 4]);

impl CornerAxes {
    /// Along the page.
    pub const PAGE: Self = Self([1.0, 0.0, 0.0, 1.0]);

    /// The axes, where an envelope is stored, that `placement` draws along the page. [`Self::PAGE`] when
    /// `placement` has no inverse.
    pub fn along_page(placement: Affine) -> Self {
        Self::PAGE.turned(placement.inverse())
    }

    /// The axes as a map to the document, `None` for those of the page and those of a damaged file.
    pub fn frame(self) -> Option<Affine> {
        let [a, b, c, d] = self.0;
        Some(Affine::new([a, b, c, d, 0.0, 0.0])).filter(|m| self != Self::PAGE && usable_frame(*m))
    }

    /// The axes after transform `a` of the envelope. They keep their scale, so rounding can't shrink
    /// them away. A stretch along the page leaves axes along the page as they are, and an envelope
    /// flattened to a line keeps the axes it had.
    pub(crate) fn turned(self, a: Affine) -> Self {
        if self == Self::PAGE && envelope_frame(a) == Affine::IDENTITY {
            return self;
        }
        let [p, q, r, s] = self.0;
        let [ma, mb, mc, md, _, _] = (a * Affine::new([p, q, r, s, 0.0, 0.0])).as_coeffs();
        let scale = (ma * md - mb * mc).abs().sqrt();
        let axes = [ma, mb, mc, md].map(|v| v / scale);
        if !axes.iter().all(|v| v.is_finite()) {
            return self;
        }
        let turned_back = axes.iter().zip(Self::PAGE.0).all(|(v, w)| (v - w).abs() < 1e-12);
        if turned_back { Self::PAGE } else { Self(axes) }
    }
}

/// Envelope Options → Preserve Shape Using: how a distorted raster keeps the envelope's shape.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PreserveShape {
    #[default]
    ClippingMask,
    Transparency,
}

impl PreserveShape {
    pub fn id(self) -> &'static str {
        match self {
            Self::ClippingMask => "clippingMask",
            Self::Transparency => "transparency",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "clippingMask" => Some(Self::ClippingMask),
            "transparency" => Some(Self::Transparency),
            _ => None,
        }
    }
}

/// Envelope Options besides Fidelity. `Default` is what envelopes saved before these options
/// existed do (their appearance applies after the distortion); new envelopes start from
/// [`EnvelopeOptions::NEW`], as in the reference app.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct EnvelopeOptions {
    /// Rasters: Anti-Alias.
    pub anti_alias: bool,
    /// Rasters: Preserve Shape Using.
    pub preserve_shape: PreserveShape,
    /// Distort Appearance: strokes and live effects are applied before the distortion, so they
    /// bend with the art (off: they apply to the distorted paths). Type's strokes are the exception:
    /// they paint along its distorted glyph outlines at their own weight either way, as `.ai` files
    /// draw them (#6644).
    pub distort_appearance: bool,
    /// Distort Linear Gradients (with Distort Appearance): placed gradients bend with the art.
    pub distort_linear_gradients: bool,
    /// Distort Pattern Fills (with Distort Appearance): pattern tiles bend with the art.
    pub distort_pattern_fills: bool,
    /// With Distort Appearance, how far the box the content maps from reaches past its geometric
    /// bounds at the top, bottom, left and right, as shares of their height and width; when the
    /// height or width is shorter than 1e-6 pt, the margins along that side are shares of the other side
    /// ([`envelope_margin_lengths`]). An envelope
    /// opened from a `.ai` whose saved size includes its strokes has these margins. New envelopes
    /// have none. Leaving Edit Contents measures them again when the strokes reach differently.
    #[serde(skip_serializing_if = "crate::skip::is_default")]
    pub bounds_margin: [f32; 4],
    /// With Distort Appearance, the strokes of paths paint along the distorted paths at their own
    /// weight, as type's do, and geometry effects still bend. The `.ai` reader sets it for an
    /// envelope whose file draws its strokes so. New envelopes have it off.
    #[serde(skip_serializing_if = "crate::skip::is_default")]
    pub keep_stroke_weight: bool,
    /// How far the box that [`Self::bounds_margin`] grows reaches past the content's geometric bounds at
    /// the top, bottom, left and right, along the axes of the envelope's frame. A side past those bounds has
    /// a positive shift in points. A side inside them has a negative shift, a share of
    /// [`envelope_margin_lengths`], so content that is made smaller still has a box; for point-sized content
    /// it is in points. Commands that replace an object in the envelope by art with other bounds set it, so
    /// that the envelope maps from the box it had ([`crate::Document::keep_envelope_sources`]). New
    /// envelopes have none.
    #[serde(skip_serializing_if = "crate::skip::is_default")]
    pub bounds_shift: [f64; 4],
}

impl Default for EnvelopeOptions {
    fn default() -> Self {
        Self {
            anti_alias: true,
            preserve_shape: PreserveShape::ClippingMask,
            distort_appearance: false,
            distort_linear_gradients: false,
            distort_pattern_fills: false,
            bounds_margin: [0.0; 4],
            keep_stroke_weight: false,
            bounds_shift: [0.0; 4],
        }
    }
}

impl EnvelopeOptions {
    /// The options a new envelope gets (the reference app's defaults).
    pub const NEW: Self = Self {
        anti_alias: true,
        preserve_shape: PreserveShape::ClippingMask,
        distort_appearance: true,
        distort_linear_gradients: false,
        distort_pattern_fills: false,
        bounds_margin: [0.0; 4],
        keep_stroke_weight: false,
        bounds_shift: [0.0; 4],
    };
    /// Do gradients bend with the art?
    pub fn gradients(&self) -> bool {
        self.distort_appearance && self.distort_linear_gradients
    }
    /// Do pattern tiles bend with the art?
    pub fn patterns(&self) -> bool {
        self.distort_appearance && self.distort_pattern_fills
    }
    /// The box content with geometric bounds `r` maps from. Margins that aren't finite, are
    /// negative or give a box that isn't finite count as none, and so does a shift that gives a box
    /// that isn't finite or is inside out.
    fn source_box(&self, r: Rect) -> Rect {
        self.with_margins(self.shifted(r))
    }

    /// `r` with the [`Self::bounds_shift`], without the margins.
    fn shifted(&self, r: Rect) -> Rect {
        if self.bounds_shift == [0.0; 4] {
            return r;
        }
        let lengths = envelope_margin_lengths(r).unwrap_or([1.0; 4]);
        let [top, bottom, left, right] = std::array::from_fn(|side| {
            let shift = self.bounds_shift[side];
            if shift < 0.0 { shift * lengths[side] } else { shift }
        });
        let [x0, y0, x1, y1] = [r.x0 - left, r.y0 - top, r.x1 + right, r.y1 + bottom];
        // Rounding can turn a box without a width or height inside out.
        let slack = 1e-9 * [r.width(), r.height(), x1 - x0, y1 - y0].into_iter().fold(0.0, f64::max);
        if ![x0, y0, x1, y1].iter().all(|c| c.is_finite()) || x1 < x0 - slack || y1 < y0 - slack {
            return r;
        }
        Rect::new(x0, y0, x1.max(x0), y1.max(y0))
    }

    /// These options with the [`Self::bounds_shift`] that makes content with geometric bounds `now`
    /// map from `source` and the margins around it. The shift is zero when the two boxes are the same.
    /// Options that map from `source` stay as they are.
    fn mapping_from(self, now: Rect, source: Rect) -> Self {
        let unshifted = Self { bounds_shift: [0.0; 4], ..self };
        if !now.is_finite() || !source.is_finite() {
            return unshifted;
        }
        let source = self.with_lengths_of(now, source);
        let past = |r: Rect| [r.y0 - source.y0, source.y1 - r.y1, r.x0 - source.x0, source.x1 - r.x1];
        let size = [now.width(), now.height(), source.width(), source.height()].into_iter().fold(0.0, f64::max);
        let is_source = |r: Rect| past(r).iter().all(|p| p.abs() <= 1e-9 * size);
        if is_source(now) {
            return unshifted;
        }
        if is_source(self.shifted(now)) {
            return self;
        }
        let (past, lengths) = (past(now), envelope_margin_lengths(now).unwrap_or([1.0; 4]));
        let bounds_shift: [f64; 4] = std::array::from_fn(|side| if past[side] < 0.0 { past[side] / lengths[side] } else { past[side] });
        if bounds_shift.iter().all(|s| s.is_finite()) { Self { bounds_shift, ..self } } else { unshifted }
    }

    /// `source` with the sides of `now` along an axis where `source` has no length, also with the margins,
    /// and `now` has one. The outline of a straight line would have no thickness mapped from the line's box.
    fn with_lengths_of(&self, now: Rect, source: Rect) -> Rect {
        let grown = self.with_margins(source);
        let flat = |mapped: f64, new: f64| mapped < 1e-6 && new >= 1e-6;
        let (x, y) = (flat(grown.width(), now.width()), flat(grown.height(), now.height()));
        let (x0, x1) = if x { (now.x0, now.x1) } else { (source.x0, source.x1) };
        let (y0, y1) = if y { (now.y0, now.y1) } else { (source.y0, source.y1) };
        Rect::new(x0, y0, x1, y1)
    }

    /// These options for an envelope around `content`, which has not moved yet, when its frame `frame` moves to
    /// `composed`. Where the envelope then keeps the page's axes ([`envelope_frame`]), the shifts in points
    /// take the scale. So do the shares of content without a width or height, before the move or after it, whose
    /// length can be the other side's ([`envelope_margin_lengths`]).
    pub(crate) fn moved(self, composed: Affine, content: &[Arc<Node>], frame: Affine) -> Self {
        if self.bounds_shift == [0.0; 4] || envelope_frame(composed) != Affine::IDENTITY {
            return self;
        }
        let [h, _, _, v, _, _] = composed.as_coeffs();
        let scales = [v, v, h, h];
        let to_frame = if usable_frame(frame) { frame.inverse() } else { Affine::IDENTITY };
        let inside = self.bounds_shift.iter().any(|s| *s < 0.0);
        // The lengths that the shares are of, before and after, for content without a width or height.
        let lengths = inside.then(|| content_geometry(content, to_frame)).flatten().and_then(|r| {
            let of = |w: f64, h: f64| envelope_margin_lengths(Rect::new(0.0, 0.0, w, h)).unwrap_or([1.0; 4]);
            let (before, after) = ((r.width(), r.height()), (r.width() * h, r.height() * v));
            let short = |(w, h): (f64, f64)| w < 1e-6 || h < 1e-6;
            (short(before) || short(after)).then(|| (of(before.0, before.1), of(after.0, after.1)))
        });
        let bounds_shift = std::array::from_fn(|side| {
            let shift = self.bounds_shift[side];
            match lengths {
                _ if shift > 0.0 => shift * scales[side],
                Some((before, after)) => shift * before[side] * scales[side] / after[side],
                None => shift,
            }
        });
        Self { bounds_shift, ..self }
    }

    /// `r` with the margins that [`Self::source_box`] counts.
    fn with_margins(&self, r: Rect) -> Rect {
        let [top, bottom, left, right] = self.bounds_margin.map(f64::from);
        if !self.distort_appearance || !self.bounds_margin.iter().all(|m| m.is_finite() && *m >= 0.0) {
            return r;
        }
        let Some([v, _, h, _]) = envelope_margin_lengths(r) else { return r };
        let grown = crate::marks::outset(r, [top * v, bottom * v, left * h, right * h]);
        if grown.is_finite() { grown } else { r }
    }
}

/// The bounds of `content` in the axes of `frame`, with its strokes and geometric, type measured by
/// its glyph outlines (see [`envelope_content_bounds`]). Strokes scale with the frame as
/// [`Node::transform`] scales them.
pub fn envelope_content_boxes(content: &[Arc<Node>], frame: Affine) -> Option<(Rect, Rect)> {
    envelope_content_boxes_with(content, frame, false).or_else(|| envelope_content_boxes_with(content, frame, true))
}

/// [`envelope_content_boxes`] with type that draws nothing given its laid-out box when
/// `blank_type_box` is set and no box when it is not. A caller that measures the members of an
/// envelope's contents one at a time passes `true` only when the whole contents have no box with
/// `false`, so each member is measured as the whole contents measure it.
pub fn envelope_content_boxes_with(content: &[Arc<Node>], frame: Affine, blank_type_box: bool) -> Option<(Rect, Rect)> {
    let frame = if frame.is_finite() && frame.determinant().abs() > 1e-12 { frame } else { Affine::IDENTITY };
    let to_frame = frame.inverse();
    Some((content_set_box(content, true, to_frame, blank_type_box)?, content_set_box(content, false, to_frame, blank_type_box)?))
}

/// The geometric bounds an envelope around `content` on the page axes maps from: type, alone or
/// in groups and layers, is measured by its glyph outlines, underlines and strikethroughs instead
/// of its laid-out box. Type keeps its laid-out box while nothing is registered with
/// [`set_type_ink`]. Type that draws nothing adds no box while other content has one; when
/// nothing else has a box, it keeps its laid-out box.
pub fn envelope_content_bounds(content: &[Arc<Node>]) -> Option<Rect> {
    content_set_box(content, false, Affine::IDENTITY, false).or_else(|| content_set_box(content, false, Affine::IDENTITY, true))
}

/// The union of the boxes [`content_box`] gives each of `content`.
fn content_set_box(content: &[Arc<Node>], stroked: bool, to: Affine, blank_type_box: bool) -> Option<Rect> {
    content.iter().fold(None, |acc, c| craft_geom::union_opt(acc, content_box(c, stroked, to, blank_type_box)))
}

/// The box of type's glyph outlines, underlines and strikethroughs with its text space mapped by
/// the given transform (outlines mapped point by point) and, for type in perspective, then drawn
/// through its projection and mapped by the second transform. `None` when it draws nothing. Type is
/// laid out above this crate, so the text crate registers one with [`set_type_ink`].
pub type TypeInk = fn(&crate::TextObject, Affine, Option<(Homography, Affine)>) -> Option<Rect>;

/// What [`TypeInk`] maps type's text space by: a transform, and a projection with the transform
/// after it.
type TypeMap = (Affine, Option<(Homography, Affine)>);

static TYPE_INK: std::sync::OnceLock<(TypeInk, crate::hit::LiveInputs)> = std::sync::OnceLock::new();

/// Register how envelopes measure type, and a number that changes whenever what it reads besides
/// the type changes, such as the installed fonts (the first registration stays).
pub fn set_type_ink(f: TypeInk, inputs: crate::hit::LiveInputs) {
    // Already set: the same measure, registered by another session, an import or a renderer.
    let _ = TYPE_INK.set((f, inputs));
}

/// The number registered with [`set_type_ink`] now, `None` while nothing is registered.
pub(crate) fn type_ink_inputs() -> Option<u64> {
    TYPE_INK.get().map(|(_, inputs)| inputs())
}

/// How many entries each table of [`TypeInks`] holds before it is emptied.
const TYPE_INK_KEPT: usize = 1024;

/// `map`, bit for bit, for a table key.
fn map_bits(map: &TypeMap) -> [u64; 21] {
    let mut bits = [0; 21];
    let (m, projection) = map;
    for (b, v) in bits.iter_mut().zip(m.as_coeffs()) {
        *b = v.to_bits();
    }
    if let Some((h, after)) = projection {
        for (b, v) in bits[6..].iter_mut().zip(h.to_array().into_iter().chain(after.as_coeffs())) {
            *b = v.to_bits();
        }
    }
    bits
}

/// A key of [`TypeInks::nodes`]: the object's address, the map its outlines are measured in (an
/// affine map without its move) and the inputs number registered with [`set_type_ink`].
type NodeKey = (usize, [u64; 21], u64);

/// A key of [`TypeInks::content`]: two 64-bit hashes of the type without its transform's move and
/// its layout caches ([`content_hash`]), the map its outlines are measured in, and the inputs number.
type ContentKey = ([u64; 2], [u64; 21], u64);

/// Type measured by [`type_ink`] on one thread, by the map it is measured in and the inputs
/// number: by the object (an unchanged object is found without being read),
/// and by its content (a moved or copied object is found without laying it out again). Neither
/// table keeps a copy of the type.
#[derive(Default)]
struct TypeInks {
    /// By the object's address, with a weak pointer that keeps the address from being reused.
    nodes: std::collections::HashMap<NodeKey, (std::sync::Weak<Node>, Option<Rect>)>,
    /// By the type's content.
    content: std::collections::HashMap<ContentKey, Option<Rect>>,
}

/// Where [`TypeInks::find`] did not find type: its keys in both tables (no content key for type
/// that could not be hashed whole).
struct Missing {
    by_node: NodeKey,
    content: Option<ContentKey>,
}

impl TypeInks {
    /// The kept box of type node `n` (holding `t`) mapped by `map`, or the keys to keep it under
    /// once it is measured.
    fn find(&mut self, n: &Arc<Node>, t: &crate::TextObject, map: &TypeMap, inputs: u64) -> Result<Option<Rect>, Box<Missing>> {
        // While the table holds a weak pointer to `n`'s allocation, no other object can be at that
        // address, and `n` can't be changed in place (`Arc::get_mut` refuses it and `Arc::make_mut`
        // moves it).
        let by_node = (Arc::as_ptr(n) as usize, map_bits(map), inputs);
        if let Some((_, ink)) = self.nodes.get(&by_node) {
            return Ok(*ink);
        }
        // Shrink Text to Fit lays type out by its size on the page, so only a move keeps its layout.
        let [a, b, c, d, _, _] = t.xf.as_coeffs();
        let mut text = t.clone();
        text.xf = Affine::new([a, b, c, d, 0.0, 0.0]);
        text.cached_bounds = None;
        text.cached_baselines.clear();
        text.cached_ink = None;
        text.cached_fit = None;
        let content = content_hash(&text).map(|hash| (hash, by_node.1, inputs));
        match content.and_then(|key| self.content.get(&key)) {
            Some(ink) => {
                let ink = *ink;
                self.keep_node(n, by_node, ink);
                Ok(ink)
            }
            None => Err(Box::new(Missing { by_node, content })),
        }
    }

    /// Keep the box `ink` measured for type node `n` under the keys `missing`.
    fn keep(&mut self, n: &Arc<Node>, missing: Missing, ink: Option<Rect>) {
        if let Some(key) = missing.content {
            if self.content.len() >= TYPE_INK_KEPT {
                self.content.clear();
            }
            self.content.insert(key, ink);
        }
        self.keep_node(n, missing.by_node, ink);
    }

    fn keep_node(&mut self, n: &Arc<Node>, by_node: NodeKey, ink: Option<Rect>) {
        if self.nodes.len() >= TYPE_INK_KEPT {
            self.nodes.retain(|_, (weak, _)| weak.strong_count() > 0);
            if self.nodes.len() >= TYPE_INK_KEPT {
                self.nodes.clear();
            }
        }
        self.nodes.insert(by_node, (Arc::downgrade(n), ink));
    }
}

/// Two independent 64-bit hashes of `text` as saved (the layout caches are not saved), with what
/// layout reads that is not saved: whether its first paragraph continues a thread and the bounds
/// of its inline graphics. `None` when it can't be written whole.
fn content_hash(text: &crate::TextObject) -> Option<[u64; 2]> {
    use std::hash::Hasher;
    /// Feeds what is written to two hashers.
    struct Feed([std::collections::hash_map::DefaultHasher; 2]);
    impl std::io::Write for Feed {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            for h in &mut self.0 {
                h.write(buf);
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut feed = Feed(Default::default());
    // The second hasher starts from another state.
    feed.0[1].write_u8(1);
    serde_json::to_writer(&mut feed, text).ok()?;
    let inline_bounds = text.runs.iter().filter_map(|r| r.inline.as_ref()).map(|i| i.bounds.map(|b| [b.x0, b.y0, b.x1, b.y1].map(f64::to_bits)));
    for h in &mut feed.0 {
        h.write_u8(u8::from(text.first_para_continues));
        h.write_u32(text.first_para_lead.map_or(u32::MAX, u32::from));
        for b in inline_bounds.clone() {
            match b {
                None => h.write_u8(0),
                Some(bits) => {
                    h.write_u8(1);
                    bits.into_iter().for_each(|v| h.write_u64(v));
                }
            }
        }
    }
    let [a, b] = feed.0;
    Some([a.finish(), b.finish()])
}

std::thread_local! {
    /// The type [`type_ink`] measured on this thread.
    static TYPE_INKS: std::cell::RefCell<TypeInks> = std::cell::RefCell::new(TypeInks::default());
}

/// The box of the glyph outlines of type node `n` (holding `t`) with its text space mapped by `m`
/// ([`set_type_ink`]) and, for type in perspective, drawn through `projection` and mapped by its
/// second transform; measured again when `t`, the maps (without a move of `m` when there is no
/// projection) or the registered inputs number change. `None` while nothing is registered.
fn type_ink(n: &Arc<Node>, t: &crate::TextObject, m: Affine, projection: Option<(Homography, Affine)>) -> Option<Option<Rect>> {
    let (f, inputs) = TYPE_INK.get()?;
    let inputs = inputs();
    // Without a projection the type is measured without the move, which is added to the box.
    let [a, b, c, d, e, g] = m.as_coeffs();
    let (map, offset) = match projection {
        None => ((Affine::new([a, b, c, d, 0.0, 0.0]), None), Vec2::new(e, g)),
        Some(p) => ((m, Some(p)), Vec2::ZERO),
    };
    let ink = match TYPE_INKS.with_borrow_mut(|kept| kept.find(n, t, &map, inputs)) {
        Ok(ink) => ink,
        Err(missing) => {
            // Measured outside the borrow: laying type out may measure other type.
            let ink = f(t, map.0, map.1);
            TYPE_INKS.with_borrow_mut(|kept| kept.keep(n, *missing, ink));
            ink
        }
    };
    Some(ink.map(|r| r + offset))
}

/// Add to `typed` the address of `n` and of each group and layer in it that holds type, which
/// [`content_box`] measures by its glyphs; is there type in `n`? A clip group with a live object in
/// its clipping path that clips only in part ([`Node::clips_in_part`]) counts as type, since the
/// shapes that object clips by are evaluated on the page, as an envelope bends them.
fn find_type(n: &Node, typed: &mut std::collections::HashSet<usize>) -> bool {
    let holds = match &n.kind {
        NodeKind::Text(_) => true,
        NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => {
            let by_shapes = n.clipping_path().filter(|c| !c.holds_clip_overlap() && !c.extras().clip_pieces);
            let in_part = by_shapes.is_some_and(|c| c.holds_clip_in_part());
            children.iter().fold(in_part, |holds, c| find_type(c, typed) | holds)
        }
        _ => false,
    };
    if holds {
        typed.insert(n as *const Node as usize);
    }
    holds
}

/// The box of `n` an envelope maps from, in the axes `to` takes the page to: its geometric bounds,
/// or with `stroked` its visual bounds (strokes scaled by `to` as [`Node::transform`] scales them),
/// with type measured by its glyph outlines ([`type_ink`]) instead of its laid-out box, in groups
/// and layers too. Type is laid out as it is on the page, and its outlines are then taken into
/// those axes. A character's strokes reach as far past its glyphs as past the laid-out box. Type
/// that draws nothing has its laid-out box with `blank_type_box`, and no box without it.
fn content_box(n: &Arc<Node>, stroked: bool, to: Affine, blank_type_box: bool) -> Option<Rect> {
    let mut typed = Typed::default();
    find_type(n, &mut typed.holds);
    content_box_in(n, stroked, to, &typed, blank_type_box)
}

/// The geometric [`content_box`] of what `n` draws, with symbol instances measured by their art
/// from `symbols` and without hidden objects. Clipped art keeps the box of its clipping path, to
/// which instances add nothing.
fn drawn_content_box(n: &Arc<Node>, to: Affine, blank_type_box: bool, symbols: &SymbolBoxes) -> Option<Rect> {
    if !n.visible {
        return None;
    }
    match &n.kind {
        NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. } | NodeKind::Intertwine { .. } => {
            n.editing_children().iter().fold(None, |acc, c| craft_geom::union_opt(acc, drawn_content_box(c, to, blank_type_box, symbols)))
        }
        NodeKind::SymbolInstance { .. } | NodeKind::Blend { .. } | NodeKind::Repeat(_) | NodeKind::Envelope { .. } => {
            geometric_with_drawn_envelopes(&moved_into(n, to), symbols)
        }
        _ => content_box(n, false, to, blank_type_box),
    }
}

/// [`Node::geometric_bounds_with`], with the envelopes in groups, blends and repeats measured where
/// they draw the symbol art in them ([`envelope_drawn_bounds`]). Hidden objects count as they do
/// there. The copies of a clipped Repeater have the box of its boundary.
///
/// A Repeat that turns or flips another Repeat in its sources is measured by its placed copies, also
/// in boxes without exact geometry, since the turned Repeat lays its own copies out again along the
/// document's axes ([`crate::pattern::RepeatSpec::turns_nested_repeats`]). Its geometric bounds,
/// which other layouts place it by, stay those of the turned source
/// ([`crate::pattern::RepeatSpec::copies_bounds`]). The copies are measured within a fixed amount of
/// work for each such Repeat ([`SymbolBoxes::measured_apart`]). Past it the bounds are an estimate
/// that holds the copies, except where an envelope in them draws symbol art past its surface.
pub(crate) fn geometric_with_drawn_envelopes(n: &Node, symbols: &SymbolBoxes) -> Option<Rect> {
    // These boxes measure every envelope so, and the copies of a Repeat as they are placed.
    if symbols.measures_drawn_envelopes() {
        return n.geometric(Some(symbols));
    }
    let NodeKind::Repeat(r) = &n.kind else { return geometric_of_sources(n, symbols, false) };
    if symbols.measures_exact_geometry() || r.clips_copies() || !r.turns_nested_repeats(symbols) {
        return geometric_of_sources(n, symbols, false);
    }
    let mut estimate = None;
    if let Some((drawn, ran_out)) = symbols.repeat_measured_apart(r, |apart| geometric_with_drawn_envelopes(n, apart)) {
        estimate = drawn.filter(Rect::is_finite);
        if estimate.is_some() && !ran_out {
            return estimate;
        }
    }
    craft_geom::union_opt(estimate, geometric_of_sources(n, symbols, true))
}

/// [`geometric_with_drawn_envelopes`] with the copies of a Repeat measured by the placed boxes of its
/// sources unless `symbols` measure exactly. The copies of a Template are placed to be measured
/// where they can't hold a Repeat that they lay out again (`laid_out_again`).
fn geometric_of_sources(n: &Node, symbols: &SymbolBoxes, laid_out_again: bool) -> Option<Rect> {
    let measure = |c: &Arc<Node>| geometric_with_drawn_envelopes(c, symbols);
    let union = |nodes: &[Arc<Node>]| nodes.iter().fold(None, |acc, c| craft_geom::union_opt(acc, measure(c)));
    match &n.kind {
        NodeKind::Envelope { content, kind, frame, options, .. } => envelope_drawn_bounds(content, kind, **frame, *options, symbols),
        NodeKind::Layer { clip: false, .. } => {
            n.editing_children().iter().filter(|c| c.visible).fold(None, |acc, c| craft_geom::union_opt(acc, measure(c)))
        }
        NodeKind::Group { clip: false, .. } => union(n.editing_children()),
        NodeKind::Intertwine { children } => union(children),
        NodeKind::Blend { children, spec } => craft_geom::union_opt(union(children), spec.spine.as_ref().and_then(|s| s.bounds())),
        NodeKind::Repeat(r) if !r.clips_copies() && r.repeated().iter().any(|c| holds_enveloped_instances(c)) => {
            // As the copies are measured without envelopes: where each one is drawn for exact
            // geometry and for a Template, and otherwise by the placed boxes of the sources.
            let exact = symbols.measures_exact_geometry();
            let place = exact || r.template_layout() && !laid_out_again;
            let placed = |c: &Arc<Node>, m: Affine| {
                let work = crate::symbols::copy_measurement_cost(c, exact);
                symbols.charge_repeat_measurement(work)?;
                let mut copy = (**c).clone();
                crate::pattern::place_art(&mut copy, m, false);
                Some(geometric_with_drawn_envelopes(&copy, symbols))
            };
            let mut boxes = std::collections::HashMap::new();
            let copies = r.charged_copy_reach(symbols, |sources, m| {
                sources.iter().fold(None, |acc, c| {
                    let drawn = if m != Affine::IDENTITY && place { placed(c, m) } else { None };
                    let drawn = drawn.unwrap_or_else(|| boxes.entry(Arc::as_ptr(c)).or_insert_with(|| measure(c)).map(|b| m.transform_rect_bbox(b)));
                    craft_geom::union_opt(acc, drawn)
                })
            });
            // Without work left, the estimate for the copies takes in how far their nested Grids reach.
            if copies.is_none() || (exact && symbols.geometric_work_limit_hit()) {
                craft_geom::union_opt(copies, n.geometric(Some(symbols)))
            } else {
                copies
            }
        }
        _ => n.geometric(Some(symbols)),
    }
}

/// Whether an envelope in `n`, or `n` itself, holds a symbol instance or the art a command put in place of
/// one ([`EnvelopeOptions::bounds_shift`]), which it can draw past its surface.
pub(crate) fn holds_enveloped_instances(n: &Node) -> bool {
    match &n.kind {
        NodeKind::Envelope { options, .. } if options.bounds_shift != [0.0; 4] => true,
        NodeKind::Envelope { content, .. } if content.iter().any(|c| crate::inline::holds_instances(c)) => true,
        _ => n.children().into_iter().flatten().any(|c| holds_enveloped_instances(c)),
    }
}

/// The objects in an envelope's contents that hold type ([`find_type`]), by address, and the
/// boxes [`content_box_in`] has measured for them with their strokes, so that measuring a
/// container's own strokes along its members ([`container_strokes_in`]) does not measure them
/// again.
#[derive(Default)]
struct Typed {
    holds: std::collections::HashSet<usize>,
    stroked: std::cell::RefCell<std::collections::HashMap<usize, Option<Rect>>>,
}

/// `n` in the axes of `to`, with its strokes scaled as [`Node::transform`] scales them.
fn moved_into(n: &Node, to: Affine) -> std::borrow::Cow<'_, Node> {
    if to == Affine::IDENTITY {
        return std::borrow::Cow::Borrowed(n);
    }
    let mut m = n.clone();
    m.transform(to, true);
    std::borrow::Cow::Owned(m)
}

/// [`content_box`], with the objects in `n` that hold type ([`Typed`]).
fn content_box_in(n: &Arc<Node>, stroked: bool, to: Affine, typed: &Typed, blank_type_box: bool) -> Option<Rect> {
    let key = Arc::as_ptr(n) as usize;
    if !typed.holds.contains(&key) {
        let m = moved_into(n, to);
        return if stroked { m.visual_bounds() } else { m.geometric_bounds() };
    }
    if !stroked {
        return typed_box_in(n, false, to, typed, blank_type_box);
    }
    if let Some(b) = typed.stroked.borrow().get(&key) {
        return *b;
    }
    let b = typed_box_in(n, true, to, typed, blank_type_box);
    typed.stroked.borrow_mut().insert(key, b);
    b
}

/// The stroked [`content_box_in`] of what clipping path `n` shapes and paints
/// ([`Node::strokes_past_clip`]). Of a group of a clipping path's pieces, only the members that shape
/// the region count, as hidden ones neither clip nor paint. A clip group, a layer or a live object
/// among them without strokes of its own gives only the region that it clips to. `around` has the
/// strokes of the groups that `n` is in ([`own_strokes`]), which paint along the members that paint
/// strokes themselves ([`Node::paints_strokes_as_piece`]). A group without strokes that clips to where
/// its members overlap gives only that region. Fills are drawn inside the clip, so how far they reach
/// past the shape does not count.
fn painted_clip_box(n: &Arc<Node>, around: &mut Vec<Node>, to: Affine, typed: &Typed, blank_type_box: bool) -> Option<Rect> {
    if !n.has_clip_shapes() {
        return None;
    }
    let paints_strokes = n.paints_strokes_as_piece();
    match &n.kind {
        NodeKind::Group { clip: false, .. } => {
            if !paints_strokes && let Some(overlap) = overlap_box(n, to, typed) {
                return overlap;
            }
            let outer = around.len();
            around.extend(own_strokes(n, to));
            let shown = n.editing_children().iter().filter(|c| c.visible);
            let b = shown.fold(None, |acc, c| craft_geom::union_opt(acc, painted_clip_box(c, around, to, typed, blank_type_box)));
            around.truncate(outer);
            return b;
        }
        NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_) => {}
        _ if paints_strokes => {}
        _ => return overlap_box(n, to, typed).unwrap_or_else(|| region_box(n.clip_sources().unwrap_or_else(|| vec![n]), to, typed, blank_type_box)),
    }
    let b = if fills_past_shape(n) { unclipped_paint_box(n, to, typed, blank_type_box) } else { content_box_in(n, true, to, typed, blank_type_box) };
    if around.is_empty() || !paints_strokes {
        return b;
    }
    let strokes = |s: &Node| container_strokes_in(n, &s.appearance, Some(b), to, typed, blank_type_box);
    around.iter().fold(b, |acc, s| craft_geom::union_opt(acc, strokes(s)))
}

/// Whether a fill of `n` reaches past the shape it paints, as an outward contour gradient does.
fn fills_past_shape(n: &Node) -> bool {
    let type_reaches = matches!(&n.kind, NodeKind::Text(t) if t.char_fill_paint_outset() > 0.0);
    type_reaches || n.appearance.fill_outset() > 0.0
}

/// The box of the region that `n`, a path, compound path or type, clips to and of what it paints outside
/// that region as a clipping path: its strokes and its type path ([`Node::clip_paint`]). Another object,
/// such as a Repeat or an envelope, has its stroked [`content_box`] without its own fills, which holds the
/// strokes of its art.
fn unclipped_paint_box(n: &Arc<Node>, to: Affine, typed: &Typed, blank_type_box: bool) -> Option<Rect> {
    if !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Text(_)) {
        return content_box(&Arc::new(n.only_strokes()), true, to, blank_type_box);
    }
    let region = content_box_in(n, false, to, typed, blank_type_box);
    let paint = n.clip_paint();
    let parts = [paint.background, paint.stroke].into_iter().flatten();
    parts.fold(region, |acc, part| craft_geom::union_opt(acc, content_box(&Arc::new(part), true, to, blank_type_box)))
}

/// An empty group with the appearance of `n`, a group or layer, scaled by `to` as
/// [`Node::transform`] scales it. `None` when no stroke of it paints.
fn own_strokes(n: &Node, to: Affine) -> Option<Node> {
    let mut own = Node::new(n.id, NodeKind::Group { children: Vec::new(), clip: false });
    own.appearance = n.appearance.clone();
    own.transform(to, true);
    let painted = own.appearance.painted_strokes().next().is_some();
    painted.then_some(own)
}

/// The box of the region that `clip` clips to when it clips to where members overlap or holds a group
/// that does ([`Node::holds_clip_overlap`]): `Some(None)` when they do not overlap. `None` for any
/// other object, and for one that holds type, which is measured by the glyphs of all of it
/// ([`region_box`]).
fn overlap_box(clip: &Arc<Node>, to: Affine, typed: &Typed) -> Option<Option<Rect>> {
    let overlap = clip.holds_clip_overlap() && !typed.holds.contains(&(Arc::as_ptr(clip) as usize));
    overlap.then(|| moved_into(clip, to).clip_box(None))
}

/// The box of the region that clipping path `clip` clips to. Type is measured by its glyphs, and a member
/// without type that clips to where its own members overlap by that overlap ([`overlap_box`]). A group with
/// type that clips to an overlap has the box round the regions of all its members. Only the objects that
/// shape the region count, as in [`Node::clip_box`].
fn clip_region_box(clip: &Arc<Node>, to: Affine, typed: &Typed, blank_type_box: bool) -> Option<Rect> {
    if let Some(overlap) = overlap_box(clip, to, typed) {
        return overlap;
    }
    if matches!(clip.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. }) && clip.holds_clip_overlap() {
        return clip.clip_members().fold(None, |acc, c| craft_geom::union_opt(acc, clip_region_box(c, to, typed, blank_type_box)));
    }
    region_box(clip.clip_objects(), to, typed, blank_type_box)
}

/// The box of the region that `objects`, the ones that shape it, make together. A live one that clips
/// only in part counts by the shapes it clips by, which `typed` does not know.
fn region_box(objects: Vec<&Arc<Node>>, to: Affine, typed: &Typed, blank_type_box: bool) -> Option<Rect> {
    objects.into_iter().fold(None, |acc, n| {
        let b = match n.evaluated_clip() {
            Some(shapes) => content_set_box(&shapes.sources, false, to, blank_type_box),
            None => content_box_in(n, false, to, typed, blank_type_box),
        };
        craft_geom::union_opt(acc, b)
    })
}

/// [`content_box_in`] of `n`, which holds type.
fn typed_box_in(n: &Arc<Node>, stroked: bool, to: Affine, typed: &Typed, blank_type_box: bool) -> Option<Rect> {
    let moved = || moved_into(n, to);
    let own = |m: &Node| if stroked { m.visual_bounds() } else { m.geometric_bounds() };
    match &n.kind {
        NodeKind::Text(t) => {
            // Type in perspective: its outlines as its projection draws them.
            let ink = match n.projection() {
                None => type_ink(n, t, to * t.xf, None),
                Some(h) => type_ink(n, t, t.xf, Some((h, to))),
            };
            let ink = match ink {
                Some(Some(ink)) => ink,
                Some(None) if !blank_type_box => return None,
                _ => return own(&moved()),
            };
            if !stroked {
                return Some(ink);
            }
            let m = moved();
            let (Some(v), Some(g)) = (m.visual_bounds(), m.geometric_bounds()) else { return Some(ink) };
            Some(Rect::new(
                ink.x0 - (g.x0 - v.x0).max(0.0),
                ink.y0 - (g.y0 - v.y0).max(0.0),
                ink.x1 + (v.x1 - g.x1).max(0.0),
                ink.y1 + (v.y1 - g.y1).max(0.0),
            ))
        }
        NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => {
            // A clipping path that paints strokes over the clip edge, as in `Node::visual_bounds`.
            let (clip, _) = crate::split_clipping_path(children)?;
            if stroked && clip.strokes_past_clip() {
                return painted_clip_box(clip, &mut Vec::new(), to, typed, blank_type_box);
            }
            clip_region_box(clip, to, typed, blank_type_box)
        }
        NodeKind::Layer { .. } | NodeKind::Group { .. } => {
            let layer = matches!(n.kind, NodeKind::Layer { .. });
            let members = n.editing_children().iter();
            if stroked {
                // The container's own strokes, scaled by `to` as `Node::transform` scales them,
                // measured along its members as in `Node::visual_bounds`.
                let strokes = own_strokes(n, to);
                members.fold(None, |acc, c| {
                    let b = content_box_in(c, true, to, typed, blank_type_box);
                    let own = strokes.as_ref().and_then(|s| container_strokes_in(c, &s.appearance, Some(b), to, typed, blank_type_box));
                    craft_geom::union_opt(craft_geom::union_opt(acc, b), own)
                })
            } else {
                members
                    .filter(|c| c.visible || !layer)
                    .fold(None, |acc, c| craft_geom::union_opt(acc, content_box_in(c, false, to, typed, blank_type_box)))
            }
        }
        _ => own(&moved()),
    }
}

/// The box the strokes of `appearance`, the appearance of a group or layer that holds `n` scaled
/// by `to`, paint along `n` in the axes of `to`, as [`Node::painted_by_container`] measures them;
/// `measured` is the box [`content_box_in`] gives `n` with its strokes, when known. Type, alone or
/// in a clip group, has that box grown by the farthest the strokes can reach
/// ([`crate::Appearance::outset`]); the strokes paint nothing round hidden members and guides.
fn container_strokes_in(
    n: &Arc<Node>,
    appearance: &crate::Appearance,
    measured: Option<Option<Rect>>,
    to: Affine,
    typed: &Typed,
    blank_type_box: bool,
) -> Option<Rect> {
    if !n.visible || n.is_guide() {
        return None;
    }
    if !typed.holds.contains(&(Arc::as_ptr(n) as usize)) {
        if to == Affine::IDENTITY {
            return n.painted_by_container(appearance, None);
        }
        // Moved with its own strokes scaled, as `content_box_in` moves it, for a member measured
        // by its visual box.
        let mut m = (**n).clone();
        m.transform(to, true);
        return m.painted_by_container(appearance, None);
    }
    match &n.kind {
        NodeKind::Group { clip: false, .. } | NodeKind::Layer { clip: false, .. } if !n.is_compound_shape() => n
            .editing_children()
            .iter()
            .fold(None, |acc, c| craft_geom::union_opt(acc, container_strokes_in(c, appearance, None, to, typed, blank_type_box))),
        _ => {
            let o = appearance.outset();
            measured.unwrap_or_else(|| content_box_in(n, true, to, typed, blank_type_box)).map(|b| b.inflate(o, o))
        }
    }
}

/// The lengths the top, bottom, left and right [`EnvelopeOptions::bounds_margin`] of content with
/// geometric bounds `plain` are shares of: its height for the top and bottom and its width for the
/// left and right. A side shorter than 1e-6 pt takes the other side's length, so a stroked straight
/// line along an axis has margins across it. `None` when neither side has a length.
pub fn envelope_margin_lengths(plain: Rect) -> Option<[f64; 4]> {
    let long = |l: f64| l.is_finite() && l >= 1e-6;
    let (h, w) = match (long(plain.height()), long(plain.width())) {
        (true, true) => (plain.height(), plain.width()),
        (false, true) => (plain.width(), plain.width()),
        (true, false) => (plain.height(), plain.height()),
        (false, false) => return None,
    };
    Some([h, h, w, w])
}

/// The [`EnvelopeOptions::bounds_margin`] of content with bounds `stroked` and `plain`, as shares
/// of [`envelope_margin_lengths`]. `None` for content with neither a width nor a height, or for
/// margins an `f32` can't hold.
pub fn envelope_stroke_margin(stroked: Rect, plain: Rect) -> Option<[f32; 4]> {
    let [v, _, h, _] = envelope_margin_lengths(plain)?;
    let margin =
        [(plain.y0 - stroked.y0) / v, (stroked.y1 - plain.y1) / v, (plain.x0 - stroked.x0) / h, (stroked.x1 - plain.x1) / h].map(|m| m as f32);
    margin.iter().all(|m| m.is_finite()).then_some(margin)
}

/// The [`EnvelopeOptions::bounds_margin`] that the strokes of `content` give in the axes of `frame`, zero for
/// content without a width or height. With a [`EnvelopeOptions::bounds_shift`] in `options`, it holds how far
/// the strokes reach past the shifted box.
pub fn stroke_margin(content: &[Arc<Node>], frame: Affine, options: EnvelopeOptions) -> [f32; 4] {
    let Some((stroked, plain)) = envelope_content_boxes(content, frame) else { return [0.0; 4] };
    if options.bounds_shift == [0.0; 4] {
        return envelope_stroke_margin(stroked, plain).unwrap_or_default();
    }
    let source = options.shifted(plain);
    // Art that is past the box itself adds only what its strokes add.
    let past = |r: Rect| [r.x0 - stroked.x0, r.y0 - stroked.y0, stroked.x1 - r.x1, stroked.y1 - r.y1];
    let (over_art, over_box) = (past(plain), past(source));
    let [left, top, right, bottom] = std::array::from_fn(|side| over_art[side].min(over_box[side]).max(0.0));
    let grown = Rect::new(source.x0 - left, source.y0 - top, source.x1 + right, source.y1 + bottom);
    envelope_stroke_margin(grown, source).unwrap_or_default()
}

/// Handle slots of a [`MeshPoint`]: towards the next column, previous column, next row, previous row.
pub const H_RIGHT: usize = 0;

pub const H_LEFT: usize = 1;

pub const H_DOWN: usize = 2;

pub const H_UP: usize = 3;

/// The envelope's point map for content whose bounding box is `src` (page axes).
pub fn envelope_mapper<'a>(kind: &'a EnvelopeKind, src: Rect) -> Box<dyn Fn(Point) -> Point + 'a> {
    let s = surface_of(kind, src, Affine::IDENTITY);
    let (w, h) = (src.width().max(1e-9), src.height().max(1e-9));
    Box::new(move |q: Point| s((q.x - src.x0) / w, (q.y - src.y0) / h))
}

/// Catmull-Rom tangents of a `(rows+1)×(cols+1)` point grid (row-major) as mesh handles, a third
/// of the tangent towards each neighbour (past the borders the grid goes on straight): the curves
/// an envelope mesh without handles of its own runs along between its points.
pub fn smooth_handles(rows: u32, cols: u32, points: &[Point]) -> Vec<[Vec2; 4]> {
    let (rows, cols) = (rows as usize, cols as usize);
    let at = |r: usize, c: usize| points.get(r * (cols + 1) + c).copied().unwrap_or_default();
    let tangent = |prev: Option<Point>, p: Point, next: Option<Point>| match (prev, next) {
        (Some(a), Some(b)) => (b - a) / 2.0,
        (None, Some(b)) => b - p,
        (Some(a), None) => p - a,
        (None, None) => Vec2::ZERO,
    };
    let mut out = Vec::with_capacity(points.len());
    for r in 0..=rows {
        for c in 0..=cols {
            let p = at(r, c);
            let du = tangent(c.checked_sub(1).map(|c| at(r, c)), p, (c < cols).then(|| at(r, c + 1))) / 3.0;
            let dv = tangent(r.checked_sub(1).map(|r| at(r, c)), p, (r < rows).then(|| at(r + 1, c))) / 3.0;
            // Handles pointing out of the grid are unused: they stay at the point.
            let keep = |inside: bool, d: Vec2| if inside { d } else { Vec2::ZERO };
            let mut h = [Vec2::ZERO; 4];
            (h[H_RIGHT], h[H_LEFT], h[H_DOWN], h[H_UP]) = (keep(c < cols, du), keep(c > 0, -du), keep(r < rows, dv), keep(r > 0, -dv));
            out.push(h);
        }
    }
    out
}

/// Whether `count` points form a nonempty mesh envelope grid of `rows` by `cols` patches.
pub fn valid_envelope_grid_size(rows: u32, cols: u32, count: usize) -> bool {
    rows != 0 && cols != 0 && grid_len(rows, cols) == Some(count)
}

/// A mesh envelope's grid (`rows`×`cols` patches, `points` and their `handles`; without handles
/// the smooth ones, see [`smooth_handles`]) as a gradient mesh with black points: what the
/// canvas draws and the Mesh tool and Direct Selection edit. `None` for a malformed grid.
pub fn envelope_grid(rows: u32, cols: u32, points: &[Point], handles: &[[Vec2; 4]]) -> Option<GradientMesh> {
    if !valid_envelope_grid_size(rows, cols, points.len()) {
        return None;
    }
    let smooth;
    let handles = if handles.len() == points.len() {
        handles
    } else {
        smooth = smooth_handles(rows, cols, points);
        &smooth
    };
    let points = points.iter().zip(handles).map(|(p, h)| MeshPoint::new(*p, Color::BLACK, 1.0, *h)).collect();
    Some(GradientMesh { rows, cols, points })
}

/// The point of mesh `m` at (u, v) over the whole mesh (each patch an equal share; past the edges
/// the outer patches go on).
pub(super) fn mesh_at(m: &GradientMesh, u: f64, v: f64) -> Point {
    let (rows, cols) = (m.rows.max(1) as i64, m.cols.max(1) as i64);
    let (su, sv) = (u * cols as f64, v * rows as f64);
    let (c, r) = ((su.floor() as i64).clamp(0, cols - 1), (sv.floor() as i64).clamp(0, rows - 1));
    m.eval(r as usize, c as usize, su - c as f64, sv - r as f64)
}

/// The envelope `id` is, or the innermost one it sits in.
pub fn envelope_of(doc: &crate::Document, id: NodeId) -> Option<&Node> {
    doc.ancestry(id)?.into_iter().rev().find_map(|a| doc.node(a).filter(|n| matches!(n.kind, NodeKind::Envelope { .. })))
}

/// What a selected envelope shows on the canvas: its mesh lines (a warp's surface on its
/// [`warp_grid`], a mesh envelope's own grid) or its top object's outline, and for a warp or mesh
/// envelope the grid to edit (its points and handles; none while its contents are edited). A top
/// object's outline is edited by its own anchors ([`super::envelope_outline`]).
pub fn envelope_overlay(n: &Node) -> Option<(PathData, Option<GradientMesh>)> {
    let NodeKind::Envelope { kind, editing, .. } = &n.kind else { return None };
    let points = |grid: GradientMesh| (!*editing).then_some(grid);
    match &**kind {
        EnvelopeKind::Mesh { rows, cols, points: at, handles } => {
            let grid = envelope_grid(*rows, *cols, at, handles)?;
            Some((grid.lines(), points(grid)))
        }
        EnvelopeKind::Warp { .. } => match warp_grid(n) {
            Some(grid) => Some((grid.lines(), points(grid))),
            None => Some((EnvelopeMap::of(n)?.surface_mesh(4, 4, Color::BLACK).lines(), None)),
        },
        EnvelopeKind::TopObject { path, .. } => Some((path.clone(), None)),
    }
}

/// The grid sizes [`warp_grid`] tries, in order: patches per row and per column.
const WARP_GRIDS: [u32; 3] = [4, 8, 16];

/// How far a [`warp_grid`] may draw from the warp it replaces, as a share of the diagonal of the
/// warp's bounds.
const WARP_GRID_TOLERANCE: f64 = 1e-3;

/// The grid a warp envelope's points and handles are edited on: its surface sampled on the first
/// of 4×4, 8×8 and 16×16 patches whose curves draw within [`WARP_GRID_TOLERANCE`] of the warp, with
/// handles along it, as a gradient mesh with black points. Editing a point makes the envelope a
/// mesh envelope with this grid. `None` for other nodes, for content with no bounds, and for a warp
/// that no such grid follows closely enough or whose grid isn't finite.
/// Built again only when the envelope's content objects, warp, frame or options change, or what
/// type is measured with ([`set_type_ink`]).
pub fn warp_grid(n: &Node) -> Option<GradientMesh> {
    let NodeKind::Envelope { content, kind, frame, options, .. } = &n.kind else { return None };
    if !matches!(**kind, EnvelopeKind::Warp { .. }) {
        return None;
    }
    // `None` until a measure is registered, so a grid kept before then is built again after.
    let inputs = TYPE_INK.get().map(|(_, inputs)| inputs());
    let key: Vec<usize> = content.iter().map(|c| Arc::as_ptr(c) as usize).collect();
    let same = |k: &KeptGrid| k.kind == **kind && k.frame == **frame && k.options == *options && k.inputs == inputs;
    if let Some(grid) = WARP_GRIDS_KEPT.with_borrow(|kept| kept.get(&key).filter(|k| same(k)).map(|k| k.grid.clone())) {
        return grid;
    }
    let grid = build_warp_grid(n);
    WARP_GRIDS_KEPT.with_borrow_mut(|kept| {
        if kept.len() >= WARP_GRID_KEPT {
            // Entries for content that no longer exists go first, then one entry at a time.
            kept.retain(|_, k| k.content.iter().all(|c| c.strong_count() > 0));
            if kept.len() >= WARP_GRID_KEPT
                && let Some(any) = kept.keys().next().cloned()
            {
                kept.remove(&any);
            }
        }
        // The weak pointers keep the content's addresses from being reused while the entry is kept.
        let kept_content = content.iter().map(Arc::downgrade).collect();
        kept.insert(key, KeptGrid { content: kept_content, kind: (**kind).clone(), frame: **frame, options: *options, inputs, grid: grid.clone() });
    });
    grid
}

/// A grid [`warp_grid`] built, with what it was built from.
struct KeptGrid {
    content: Vec<std::sync::Weak<Node>>,
    kind: EnvelopeKind,
    frame: Affine,
    options: EnvelopeOptions,
    inputs: Option<u64>,
    grid: Option<GradientMesh>,
}

/// How many grids [`warp_grid`] keeps on one thread.
const WARP_GRID_KEPT: usize = 1024;

std::thread_local! {
    /// The grids [`warp_grid`] built on this thread, by the addresses of their envelopes' content.
    static WARP_GRIDS_KEPT: std::cell::RefCell<std::collections::HashMap<Vec<usize>, KeptGrid>> = Default::default();
}

/// [`warp_grid`], built from scratch.
fn build_warp_grid(n: &Node) -> Option<GradientMesh> {
    let map = EnvelopeMap::of(n)?;
    let bounds = map.bounds()?;
    let tol = bounds.width().hypot(bounds.height()) * WARP_GRID_TOLERANCE;
    if !tol.is_finite() {
        return None;
    }
    WARP_GRIDS.into_iter().find_map(|k| {
        let m = map.surface_mesh(k, k, Color::BLACK);
        let finite = m.points.iter().all(|q| q.p.is_finite() && q.handles.iter().all(|h| h.is_finite()));
        // Each patch is checked at its corners, the middles of its sides and its middle.
        let steps = 2 * k as usize;
        let at = |i: usize| i as f64 / steps as f64;
        let fits = || (0..=steps).all(|j| (0..=steps).all(|i| mesh_at(&m, at(i), at(j)).distance(map.at(at(i), at(j))) <= tol));
        (finite && fits()).then_some(m)
    })
}

/// The frame an envelope keeps after transform `m` (its frame so far composed with the
/// transform): identity when its axes are square to the page and unflipped.
pub fn envelope_frame(m: Affine) -> Affine {
    let [a, b, c, d, _, _] = m.as_coeffs();
    if b.abs() < 1e-12 && c.abs() < 1e-12 && a > 0.0 && d > 0.0 { Affine::IDENTITY } else { m }
}

fn usable_frame(frame: Affine) -> bool {
    frame.is_finite() && frame.determinant().abs() > 1e-12
}

/// An envelope's point map: content placed in the envelope's own frame maps, by its bounds there,
/// onto the unit square and from there onto the envelope's surface ([`surface_of`]).
pub struct EnvelopeMap<'a> {
    src: Rect,
    frame: Affine,
    to_frame: Affine,
    surface: Box<dyn Fn(f64, f64) -> Point + 'a>,
}

impl<'a> EnvelopeMap<'a> {
    /// The map of an envelope of `kind` around `content` with `frame` and `options`, from the
    /// content's bounds with type measured by its glyph outlines ([`envelope_content_bounds`]).
    /// `None` when the content has no bounds.
    pub fn new(content: &[Arc<Node>], kind: &'a EnvelopeKind, frame: Affine, options: EnvelopeOptions) -> Option<Self> {
        Self::new_with(kind, frame, options, |to| content_geometry(content, to))
    }

    fn new_with(kind: &'a EnvelopeKind, frame: Affine, options: EnvelopeOptions, measure: impl FnOnce(Affine) -> Option<Rect>) -> Option<Self> {
        let frame = if usable_frame(frame) { frame } else { Affine::IDENTITY };
        let to_frame = frame.inverse();
        let src = options.source_box(measure(to_frame)?);
        Some(Self { src, frame, to_frame, surface: surface_of(kind, src, frame) })
    }

    /// The map of envelope node `n` (`None` for other nodes).
    pub fn of(n: &'a Node) -> Option<Self> {
        match &n.kind {
            NodeKind::Envelope { content, kind, frame, options, .. } => Self::new(content, kind, **frame, *options),
            _ => None,
        }
    }

    /// The content's bounds in the envelope's frame.
    pub fn src(&self) -> Rect {
        self.src
    }

    /// The surface point at (u, v) ∈ [0,1]².
    pub fn at(&self, u: f64, v: f64) -> Point {
        (self.surface)(u, v)
    }

    /// Where the envelope puts document point `p`.
    pub fn map(&self, p: Point) -> Point {
        let q = self.to_frame * p;
        let (w, h) = (self.src.width().max(1e-9), self.src.height().max(1e-9));
        self.at((q.x - self.src.x0) / w, (q.y - self.src.y0) / h)
    }

    /// A flat `(rows+1)×(cols+1)` grid over the content, in the envelope's frame (row-major).
    pub fn grid(&self, rows: u32, cols: u32) -> Vec<Point> {
        grid_points(self.src, rows, cols).into_iter().map(|p| self.frame * p).collect()
    }

    /// The surface sampled on a `rows`×`cols` grid as a mesh whose handles follow it and whose
    /// points are `color`: Release gives it back as the envelope's shape, Reset with Mesh starts
    /// from it.
    pub fn surface_mesh(&self, rows: u32, cols: u32, color: Color) -> GradientMesh {
        GradientMesh::from_surface(rows, cols, &|u, v| self.at(u, v), &|_, _| color)
    }

    /// The surface's bounds (sampled; a mesh's points and a top object's path bound it exactly).
    fn bounds(&self) -> Option<Rect> {
        self.bounds_in(Affine::IDENTITY)
    }

    fn bounds_in(&self, transform: Affine) -> Option<Rect> {
        let places = steps(0.0, 1.0, SURFACE_STEPS);
        self.sampled(&places, &places, transform)
    }

    /// The bounds of the surface points at each of `us` across and `vs` down, mapped by `transform`.
    fn sampled(&self, us: &[f64], vs: &[f64], transform: Affine) -> Option<Rect> {
        let mut r: Option<Rect> = None;
        for v in vs {
            for u in us {
                let q = transform * self.at(*u, *v);
                r = Some(r.map_or(Rect::from_points(q, q), |r| r.union_pt(q)));
            }
        }
        r
    }

    /// Where the envelope, of `kind`, draws a part of its content, without strokes. `part` gives the
    /// part's box in the axes that the given transform takes the page to. `None` when the part has no
    /// box or the bounds are not finite.
    pub(crate) fn part_bounds(&self, kind: &EnvelopeKind, part: impl FnOnce(Affine) -> Option<Rect>) -> Option<Rect> {
        self.bounds_of(part(self.to_frame)?, kind)
    }

    /// Where the envelope, of `kind`, puts box `art` of its frame, which can reach past the box the
    /// envelope maps from: a box that holds the surface there ([`super::mesh::surface_extent`]), or
    /// for a warp that is not a Bézier patch the box its samples give ([`Self::peaks`]). `None` when
    /// the bounds are not finite.
    fn bounds_of(&self, art: Rect, kind: &EnvelopeKind) -> Option<Rect> {
        let src = self.src;
        let [across, down] = [(art.x0, art.x1, src.x0, src.width()), (art.y0, art.y1, src.y0, src.height())]
            .map(|(a, b, at, side)| [a, b].map(|x| (x - at) / side.max(1e-9)));
        super::mesh::surface_extent(kind, src, self.frame, across, down).or_else(|| self.peaks(across, down)).filter(|r| r.is_finite())
    }

    /// The bounds of the surface over `across` and `down`, sampled as finely as the surface itself is
    /// (up to eight times its size), and then ever more finely round the outermost sample on each
    /// side.
    fn peaks(&self, across: [f64; 2], down: [f64; 2]) -> Option<Rect> {
        /// How many times the samples round an outermost one are taken again, each time over a
        /// quarter of the length.
        const ROUNDS: usize = 8;
        let even = |[from, to]: [f64; 2]| steps(from, to, ((to - from).clamp(1.0, 8.0) * SURFACE_STEPS as f64).ceil() as usize);
        let (us, vs) = (even(across), even(down));
        let step = |[from, to]: [f64; 2], places: &[f64]| (to - from) / (places.len() - 1) as f64;
        let steps_apart = (step(across, &us), step(down, &vs));
        // The samples as (u, v, point).
        let samples = |us: &[f64], vs: &[f64]| -> Vec<(f64, f64, Point)> {
            vs.iter().flat_map(|v| us.iter().map(|u| (*u, *v, self.at(*u, *v)))).filter(|(_, _, p)| p.is_finite()).collect()
        };
        let first = samples(&us, &vs);
        let mut bounds = self.sampled(&us, &vs, Affine::IDENTITY)?;
        for toward in [Vec2::new(1.0, 0.0), Vec2::new(-1.0, 0.0), Vec2::new(0.0, 1.0), Vec2::new(0.0, -1.0)] {
            let farthest = |samples: &[(f64, f64, Point)]| {
                samples.iter().copied().max_by(|a, b| a.2.to_vec2().dot(toward).total_cmp(&b.2.to_vec2().dot(toward)))
            };
            let ((mut u, mut v, _), mut reach) = (farthest(&first)?, steps_apart);
            for _ in 0..ROUNDS {
                let round = |at: f64, reach: f64, [from, to]: [f64; 2]| steps((at - reach).max(from), (at + reach).min(to), 8);
                let (near_u, near_v, p) = farthest(&samples(&round(u, reach.0, across), &round(v, reach.1, down)))?;
                (u, v) = (near_u, near_v);
                bounds = bounds.union_pt(p);
                reach = (reach.0 / 4.0, reach.1 / 4.0);
            }
        }
        Some(bounds)
    }
}

/// How many steps a side of an envelope's surface is sampled in to measure it.
const SURFACE_STEPS: usize = 16;

/// The places from `from` to `to` in `n` even steps.
fn steps(from: f64, to: f64, n: usize) -> Vec<f64> {
    (0..=n).map(|i| from + (to - from) * (i as f64 / n as f64)).collect()
}

/// Evaluate an envelope of `kind` around `content` on the page axes with the options envelopes
/// had before Envelope Options (see [`expand_live_hooks`] for an envelope node).
pub fn envelope_expand(content: &[Arc<Node>], kind: &EnvelopeKind, fidelity: f64, outline: Outliner) -> Vec<Node> {
    expand_envelope(content, kind, fidelity, EnvelopeOptions::default(), Affine::IDENTITY, outline.into())
}

/// An envelope's content pushed through its map: Fidelity sets how finely curves are cut (and
/// into how many pieces images are), the options what bends with the art. Type bends without a frame
/// that only its Crop Marks draw.
pub(super) fn expand_envelope(
    content: &[Arc<Node>],
    kind: &EnvelopeKind,
    fidelity: f64,
    options: EnvelopeOptions,
    frame: Affine,
    hooks: Hooks,
) -> Vec<Node> {
    let _frames = crate::marks::MarkedFramesLeftOut::enter();
    // Keep the source bounds and each group's geometry intact. Only skip hidden direct content.
    let members = content.iter().filter(|c| hooks.reserve.is_none() || c.visible);
    let Some(map) = EnvelopeMap::new(content, kind, frame, options) else {
        if !reserve_placement_work(|| members.clone().map(|n| placement_size(n)).fold(0, usize::saturating_add)) {
            return vec![];
        }
        return members
            .map(|c| hooks.reserve.is_none_or(|reserve| reserve(c.count_with_masks())).then(|| (**c).clone()))
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default();
    };
    let f = |p: Point| map.map(p);
    let mut w = content_warper(&f, map.src(), fidelity, options, hooks);
    // Envelopes nest, so what is on the stack here counts for each: one boxed warper for all members, and a
    // loop rather than an iterator's functions.
    let mut mapped = vec![];
    for c in members {
        w.hidden = hooks.skips(c);
        let Some(member) = map_node(c, &w) else { return vec![] };
        mapped.push(member);
    }
    mapped
}

/// The warper that bends the contents of an envelope by `f`. `src` is the box they bend from.
#[inline(never)]
fn content_warper<'a>(f: &'a dyn Fn(Point) -> Point, src: Rect, fidelity: f64, options: EnvelopeOptions, hooks: Hooks<'a>) -> Box<Warper<'a>> {
    let fid = if fidelity.is_finite() { fidelity.clamp(0.0, 100.0) / 100.0 } else { 0.5 };
    Box::new(Warper {
        f,
        piece: src.width().hypot(src.height()).max(1e-6) / (8.0 + fid * 56.0),
        eps: (src.width().max(src.height()) * 0.05).max(0.5),
        cells: (4.0 + fid * 12.0).round() as usize,
        shown: None,
        hooks: hooks.child(),
        options,
        depth: 0,
        type_outlines: false,
        prepaid: None,
        hidden: false,
        scope: MaskScope::default(),
        tiles: Tiles::None,
        knocks_out: false,
        plane: None,
        mask_plane: None,
        member_mask_plane: None,
        baked: false,
        stands_for_instance: false,
    })
}

/// Geometric content measurement with the envelope's glyph and blank-type rules.
pub(crate) fn envelope_content_geometry(node: &Arc<Node>, to: Affine, blank: bool) -> Option<Rect> {
    content_box(node, false, to, blank)
}

/// The box without strokes of object `n` in an envelope's content, in the axes `to` takes the page
/// to, with type measured by its glyph outlines and symbol instances by their art from `symbols`.
pub(crate) fn envelope_part_box(n: &Arc<Node>, to: Affine, symbols: &SymbolBoxes) -> Option<Rect> {
    drawn_content_box(n, to, false, symbols).or_else(|| content_box(n, false, to, true))
}

/// Envelope bounds: a mesh's points, a top object's path, the warp's surface (sampled).
pub fn envelope_bounds(content: &[Arc<Node>], kind: &EnvelopeKind, frame: Affine, options: EnvelopeOptions) -> Option<Rect> {
    envelope_bounds_with(content, kind, frame, options, Affine::IDENTITY, content_geometry)
}

/// The geometric box an envelope around `content` maps from, before its margins, in the axes `to`
/// takes the page to ([`envelope_content_bounds`]).
fn content_geometry(content: &[Arc<Node>], to: Affine) -> Option<Rect> {
    content_set_box(content, false, to, false).or_else(|| content_set_box(content, false, to, true))
}

/// The box, in the axes `to` takes the page to, of the images that the Image Trace objects in `content` keep
/// ([`Node::trace_source`]).
fn traced_images_box(content: &[Arc<Node>], to: Affine) -> Option<Rect> {
    content.iter().fold(None, |acc, n| {
        let b = match n.trace_source() {
            Some(image) => moved_into(image, to).geometric_bounds(),
            None => n.children().and_then(|members| traced_images_box(members, to)),
        };
        craft_geom::union_opt(acc, b)
    })
}

/// The options of envelope `n` and its content's geometric bounds in its frame; `None` for other nodes
/// and for content without bounds. Content without bounds that holds tracings without paths is measured by
/// their images ([`traced_images_box`]), so a box is known for the next trace and for Release.
fn measured_options(n: &Node) -> Option<(EnvelopeOptions, Rect)> {
    let NodeKind::Envelope { content, frame, options, .. } = &n.kind else { return None };
    let to_frame = if usable_frame(**frame) { frame.inverse() } else { Affine::IDENTITY };
    let plain = content_geometry(content, to_frame).or_else(|| traced_images_box(content, to_frame))?;
    Some((*options, plain))
}

/// The source box and Edit Contents margin state before replacing an envelope's content.
#[derive(Clone, Copy, Debug)]
pub struct EnvelopeSource {
    /// The box the envelope maps from, in its frame and without its margins.
    pub bounds: Rect,
    /// Whether the strokes reach as far as they did when Edit Contents began.
    pub edit_margin: bool,
}

/// The source of envelope `n`, or `None` for other nodes and for content without bounds.
pub fn envelope_source(n: &Node) -> Option<EnvelopeSource> {
    let (options, plain) = measured_options(n)?;
    let edit_margin = n.extras().envelope_edit_margin.is_some_and(|margin| Some(margin) == measured_stroke_margin(n, options));
    Some(EnvelopeSource { bounds: options.shifted(plain), edit_margin })
}

/// The margins that the strokes in envelope `n` give with `options` ([`stroke_margin`]).
fn measured_stroke_margin(n: &Node, options: EnvelopeOptions) -> Option<[f32; 4]> {
    let NodeKind::Envelope { content, frame, .. } = &n.kind else { return None };
    Some(stroke_margin(content, **frame, options))
}

/// The options and the Edit Contents margins with which envelope `n` maps its content from `source`, or
/// `None` when it has them. An envelope whose new content has no bounds gets no
/// [`EnvelopeOptions::bounds_shift`]: there is nothing that the shift is measured from.
fn kept_options(n: &Node, source: EnvelopeSource) -> Option<(EnvelopeOptions, Option<[f32; 4]>)> {
    let NodeKind::Envelope { options, .. } = &n.kind else { return None };
    let began = n.extras().envelope_edit_margin;
    let Some((options, plain)) = measured_options(n) else {
        let unshifted = EnvelopeOptions { bounds_shift: [0.0; 4], ..*options };
        return (unshifted != *options).then_some((unshifted, began));
    };
    let kept = options.mapping_from(plain, source.bounds);
    let margin = if source.edit_margin { measured_stroke_margin(n, kept) } else { began };
    ((kept, margin) != (options, began)).then_some((kept, margin))
}

/// Make envelope `n` map its content, which was replaced, from the box `source` that it mapped the
/// earlier content from ([`envelope_source`]). Strokes that reached as far as when Edit Contents began
/// count as unchanged. Other nodes stay as they are.
pub fn keep_envelope_source(n: &mut Node, source: Option<EnvelopeSource>) {
    let Some((kept, margin)) = source.and_then(|source| kept_options(n, source)) else { return };
    if let NodeKind::Envelope { options, .. } = &mut n.kind {
        *options = kept;
    }
    if n.extras().envelope_edit_margin != margin {
        n.extras_mut().envelope_edit_margin = margin;
    }
}

impl crate::Document {
    /// Run `edit`, which replaces objects `ids` by art that looks the same, and make the envelopes around
    /// them map from the boxes they mapped from before. An envelope maps from the bounds of its content,
    /// and the art can have other bounds than the object: a symbol instance counts as a square of a
    /// fixed size, a turned Repeat as more than its copies, a placed document as its page, and an object
    /// with strokes or effects as its shape without them.
    ///
    /// The envelopes in the objects `ids` are left to `edit`, which can move them or make copies of them:
    /// it calls [`keep_envelope_source`] where it changes what they hold. Objects in the art of opacity
    /// masks, symbols, graph designs and patterns ([`crate::Document::stored_node`]) count too.
    pub fn keep_envelope_sources<T>(&mut self, ids: &[NodeId], edit: impl FnOnce(&mut Self) -> T) -> T {
        let replaced: std::collections::HashSet<NodeId> = ids.iter().copied().collect();
        // One object has its path in the index.
        let paths: crate::IdMap<Vec<usize>> =
            if let [id] = ids { self.index_path(*id).map(|path| (*id, path)).into_iter().collect() } else { self.index_paths(ids.iter().copied()) };
        let mut looked_at = std::collections::HashSet::new();
        let mut found = vec![];
        for path in paths.values() {
            let around = self.ancestry_at(path).unwrap_or_default();
            for (depth, id) in around.into_iter().take_while(|id| !replaced.contains(id)).enumerate() {
                if looked_at.insert(id)
                    && let Some(source) = self.node(id).and_then(envelope_source)
                {
                    found.push((depth, id, source));
                }
            }
        }
        let outside: std::collections::HashSet<NodeId> = replaced.into_iter().filter(|id| !paths.contains_key(id)).collect();
        let around = self.stored_envelopes_around(outside);
        let mut stored: Vec<_> = around.into_iter().filter_map(|(depth, n)| Some((depth, n.id, envelope_source(n)?))).collect();
        let made = edit(self);
        // The bounds of an envelope follow the box it maps from, so those inside come first.
        found.sort_by_key(|(depth, ..)| std::cmp::Reverse(*depth));
        for (_, id, source) in found {
            if self.node(id).is_some_and(|n| kept_options(n, source).is_some())
                && let Some(n) = self.node_mut(id)
            {
                keep_envelope_source(n, Some(source));
            }
        }
        stored.sort_by_key(|(depth, ..)| std::cmp::Reverse(*depth));
        for (_, id, source) in stored {
            if self.stored_node(id).is_some_and(|(n, _)| kept_options(n, source).is_some())
                && let Some(n) = self.stored_node_mut(id)
            {
                keep_envelope_source(n, Some(source));
            }
        }
        made
    }

    /// Run each replacement in order, keeping the surrounding envelope boxes once for the batch.
    /// A target inside another target also keeps the envelopes around its own edit, since the batch
    /// skips envelopes inside the outer target. Only targets in the layers are looked at for that: a target in
    /// the art of a mask or a definition that is inside another one there does not keep the envelopes between them.
    pub fn keep_envelope_sources_each<E>(&mut self, ids: &[NodeId], mut edit: impl FnMut(&mut Self, NodeId) -> Result<(), E>) -> Result<(), E> {
        let paths = self.index_paths(ids.iter().copied());
        let nested: std::collections::HashSet<_> = paths
            .iter()
            .filter_map(|(&id, path)| {
                let ancestors = self.ancestry_at(path)?;
                ancestors.iter().any(|a| *a != id && paths.contains_key(a)).then_some(id)
            })
            .collect();
        self.keep_envelope_sources(ids, |d| {
            ids.iter().copied().try_for_each(|id| if nested.contains(&id) { d.keep_envelope_sources(&[id], |d| edit(d, id)) } else { edit(d, id) })
        })
    }
}

/// The bounds an envelope draws in, without strokes, with the symbol instances in the content
/// measured by their art from `symbols`. The envelope maps an instance from the square that stands
/// for a symbol ([`Node::geometric_bounds`]), so art past the square is drawn past the surface
/// ([`envelope_bounds`]), as is art that a command put in place of an instance
/// ([`EnvelopeOptions::bounds_shift`]): the bounds are then those of the content's own box as the envelope maps
/// it, and of the surface when some of the content is on it. Content inside the box the envelope
/// maps from has the surface's bounds. Hidden content is part of the box the envelope maps from, but
/// is not drawn past the surface.
pub(crate) fn envelope_drawn_bounds(
    content: &[Arc<Node>],
    kind: &EnvelopeKind,
    frame: Affine,
    options: EnvelopeOptions,
    symbols: &SymbolBoxes,
) -> Option<Rect> {
    let surface = envelope_bounds(content, kind, frame, options);
    let past_the_surface = || {
        let reaches_past = |c: &Node| c.visible && (crate::inline::holds_instances(c) || holds_enveloped_instances(c));
        if options.bounds_shift == [0.0; 4] && !content.iter().any(|c| reaches_past(c)) {
            return None;
        }
        let to_frame = if usable_frame(frame) { frame.inverse() } else { Affine::IDENTITY };
        let measure = |blank| content.iter().fold(None, |acc, c| craft_geom::union_opt(acc, drawn_content_box(c, to_frame, blank, symbols)));
        let art = measure(false).or_else(|| measure(true)).filter(Rect::is_finite)?;
        // The surface is only made for art that reaches past the box it maps from.
        let src = options.source_box(content_geometry(content, to_frame)?);
        let slack = 1e-6 * src.width().max(src.height()).max(1.0);
        if src.inflate(slack, slack).contains_rect(art) {
            return None;
        }
        let mapped = EnvelopeMap::new_with(kind, frame, options, |to| content_geometry(content, to))?.bounds_of(art, kind)?;
        let on_the_surface = art.x0 < src.x1 && src.x0 < art.x1 && art.y0 < src.y1 && src.y0 < art.y1;
        if on_the_surface { craft_geom::union_opt(surface, Some(mapped)) } else { Some(mapped) }
    };
    past_the_surface().or(surface)
}

/// Envelope geometry with the caller's content measurement context.
pub(crate) fn envelope_bounds_with(
    content: &[Arc<Node>],
    kind: &EnvelopeKind,
    frame: Affine,
    options: EnvelopeOptions,
    transform: Affine,
    measure: impl FnOnce(&[Arc<Node>], Affine) -> Option<Rect>,
) -> Option<Rect> {
    use craft_geom::kurbo::Shape;
    match kind {
        EnvelopeKind::Mesh { rows, cols, points, handles } if !handles.is_empty() => {
            Some((transform * envelope_grid(*rows, *cols, points, handles)?.outline().to_bezpath()).bounding_box())
        }
        EnvelopeKind::Mesh { points, .. } => {
            let first = *points.first()?;
            Some(points.iter().fold(Rect::from_points(transform * first, transform * first), |r, p| r.union_pt(transform * *p)))
        }
        EnvelopeKind::TopObject { path, .. } => {
            if transform == Affine::IDENTITY {
                return path.bounds();
            }
            let mut path = path.clone();
            path.transform(transform);
            path.bounds()
        }
        EnvelopeKind::Warp { .. } => {
            if transform != Affine::IDENTITY {
                let composed = transform * frame;
                let moved_frame = envelope_frame(composed);
                // A reset or invalid frame remeasures live content on the transformed page
                // axes. In particular, a Grid Repeat still uses its spacing on those axes.
                if moved_frame != composed || !usable_frame(frame) || !usable_frame(composed) {
                    return EnvelopeMap::new_with(kind, moved_frame, options.moved(composed, content, frame), |to| measure(content, to * transform))?
                        .bounds();
                }
            }
            EnvelopeMap::new_with(kind, frame, options, |to| measure(content, to))?.bounds_in(transform)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CharStyle, TextObject};

    #[test]
    fn review_top_object_bounds_include_lone_anchors() {
        let mut path = craft_geom::shapes::rectangle(Rect::new(10.0, 15.0, 150.0, 55.0));
        path.subpaths.push(craft_geom::SubPath::polyline(&[Point::new(350.0, 225.0)], false));
        let kind = EnvelopeKind::TopObject { path: path.clone(), corners: None, axes: None };
        for to in [Affine::IDENTITY, Affine::rotate(0.3)] {
            let actual = envelope_bounds_with(&[], &kind, Affine::IDENTITY, EnvelopeOptions::default(), to, |_, _| None).unwrap();
            let point = to * Point::new(350.0, 225.0);
            assert!(actual.x1 >= point.x && actual.y1 >= point.y, "{actual:?} excludes {point:?}");
        }
    }

    /// Look `n` up in `kept`, measuring it (and counting the measures) when it isn't there.
    fn look_up(kept: &mut TypeInks, n: &Arc<Node>, linear: Affine, measured: &mut usize) -> Option<Rect> {
        let NodeKind::Text(t) = &n.kind else { panic!("type") };
        match kept.find(n, t, &(linear, None), 0) {
            Ok(ink) => ink,
            Err(missing) => {
                *measured += 1;
                let ink = Some(Rect::new(0.0, 0.0, *measured as f64, 1.0));
                kept.keep(n, *missing, ink);
                ink
            }
        }
    }

    fn type_node(i: usize, text: &str) -> Arc<Node> {
        let t = TextObject::point(Point::new(i as f64 * 10.0, 0.0), text, CharStyle::default());
        Arc::new(Node::new(NodeId(i as u64), NodeKind::Text(Box::new(t))))
    }

    /// Many type objects are each measured once however often they are looked up; a moved or copied
    /// object is found by its content, and a changed one or another transform is measured again.
    #[test]
    fn measured_type_is_kept_for_many_objects() {
        let mut kept = TypeInks::default();
        let mut measured = 0;
        let nodes: Vec<_> = (0..200).map(|i| type_node(i, &format!("Type {i}"))).collect();
        for _ in 0..5 {
            for n in &nodes {
                look_up(&mut kept, n, Affine::IDENTITY, &mut measured);
            }
        }
        assert_eq!(measured, 200);
        let mut moved = (*nodes[7]).clone();
        moved.transform(Affine::translate((300.0, 40.0)), true);
        let moved = Arc::new(moved);
        assert_eq!(look_up(&mut kept, &moved, Affine::IDENTITY, &mut measured), look_up(&mut kept, &nodes[7], Affine::IDENTITY, &mut measured));
        assert_eq!(measured, 200, "a moved object is found by its content");
        let changed = type_node(7, "Changed");
        look_up(&mut kept, &changed, Affine::IDENTITY, &mut measured);
        assert_eq!(measured, 201, "a changed object is measured again");
        look_up(&mut kept, &nodes[7], Affine::rotate(0.5), &mut measured);
        assert_eq!(measured, 202, "another transform is measured again");
    }

    /// Type that differs only in what layout reads but files don't save (a first paragraph that
    /// continues a thread, the resolved bounds of an inline graphic) is measured again.
    #[test]
    fn type_that_differs_in_what_is_not_saved_is_measured_again() {
        let mut kept = TypeInks::default();
        let mut measured = 0;
        let mut t = TextObject::point(Point::ZERO, "Type", CharStyle::default());
        t.runs.push(crate::TextRun::new("", CharStyle::default()));
        t.runs[1].inline = Some(crate::InlineArt { symbol: "S".into(), scale: 1.0, baseline_shift: 0.0, bounds: None });
        let node = |t: &TextObject| Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(t.clone()))));
        look_up(&mut kept, &node(&t), Affine::IDENTITY, &mut measured);
        look_up(&mut kept, &node(&t), Affine::IDENTITY, &mut measured);
        assert_eq!(measured, 1, "a copy is found by its content");
        t.first_para_continues = true;
        look_up(&mut kept, &node(&t), Affine::IDENTITY, &mut measured);
        assert_eq!(measured, 2, "a first paragraph that continues a thread");
        if let Some(inline) = &mut t.runs[1].inline {
            inline.bounds = Some(Rect::new(0.0, 0.0, 10.0, 20.0));
        }
        look_up(&mut kept, &node(&t), Affine::IDENTITY, &mut measured);
        assert_eq!(measured, 3, "an inline graphic's bounds");
    }

    /// A stroked group of type in a scaled frame reaches past its members by its own strokes scaled
    /// with the frame, as the group moved into the frame does; deeply nested groups are measured in
    /// one walk each.
    #[test]
    fn a_stroked_group_of_type_is_measured_with_its_strokes_in_the_frame() {
        let text = type_node(1, "Group");
        let mut group = Node::group(NodeId(2), vec![text.clone()]);
        group.appearance = crate::Appearance::basic(vectorcraft_color::Paint::None, vectorcraft_color::Paint::solid(Color::BLACK), 4.0).into();
        let group = Arc::new(group);
        let to = Affine::scale(2.0);
        let mut moved = (*group).clone();
        moved.transform(to, true);
        let want = moved.visual_of_members(std::iter::once(content_box(&text, true, to, true)));
        assert!(want.is_some());
        assert_eq!(content_box(&group, true, to, true), want);
        let mut nested = group;
        for i in 0..300 {
            nested = Arc::new(Node::group(NodeId(10 + i), vec![nested]));
        }
        assert!(content_box(&nested, false, Affine::IDENTITY, true).is_some());
    }

    /// A clip group is measured with the character strokes of its clipping type, also when a group of
    /// type that paints as a clipping path holds that type. Hidden type in that group adds nothing.
    #[test]
    fn a_clip_group_is_measured_with_the_strokes_of_its_painted_clipping_type() {
        let mut stroked = (*type_node(1, "Clip")).clone();
        let NodeKind::Text(t) = &mut stroked.kind else { panic!("type") };
        (t.runs[0].style.stroke, t.runs[0].style.stroke_width) = (vectorcraft_color::Paint::solid(Color::BLACK), 20.0);
        let mut hidden = stroked.clone();
        hidden.id = NodeId(2);
        hidden.visible = false;
        hidden.transform(Affine::translate((500.0, 0.0)), true);
        let mut pieces = Node::group(NodeId(3), vec![Arc::new(stroked.clone()), Arc::new(hidden)]);
        pieces.extras_mut().clip_pieces = true;
        let clipped = |clip: Node| Arc::new(Node::new(NodeId(4), NodeKind::Group { children: vec![Arc::new(clip)], clip: true }));
        // A clip group in the clipping path gives only the region of its own clipping type.
        let mut region =
            Node::group(NodeId(5), vec![Arc::new(Node::new(NodeId(6), NodeKind::Group { children: vec![Arc::new(stroked.clone())], clip: true }))]);
        region.extras_mut().clip_pieces = true;
        // So does a layer in the clipping path.
        let mut layer = Node::layer(NodeId(7), "Layer", crate::LayerColor::Preset(0));
        *layer.children_mut().expect("a layer has members") = vec![Arc::new(stroked.clone())];
        let mut layered = Node::group(NodeId(8), vec![Arc::new(layer)]);
        layered.extras_mut().clip_pieces = true;
        // The strokes of the group itself paint along the type that shows and has strokes.
        let border = crate::Appearance::basic(vectorcraft_color::Paint::None, vectorcraft_color::Paint::solid(Color::BLACK), 10.0);
        let mut bordered = pieces.clone();
        bordered.appearance = border.clone().into();
        let mut plain_type = Node::group(NodeId(9), vec![type_node(1, "Clip")]);
        plain_type.extras_mut().clip_pieces = true;
        plain_type.appearance = border.clone().into();
        let (one, group, region) = (clipped(stroked), clipped(pieces), clipped(region));
        let (layered, bordered, plain_type) = (clipped(layered), clipped(bordered), clipped(plain_type));
        let measure = |n: &Arc<Node>, strokes| content_box(n, strokes, Affine::IDENTITY, true).expect("the type has a box");
        assert_eq!(measure(&region, true), measure(&region, false));
        assert_eq!(measure(&layered, true), measure(&layered, false));
        assert_eq!(measure(&plain_type, true), measure(&plain_type, false), "a clipping path without character strokes paints none past the clip");
        assert_eq!(measure(&bordered, true), measure(&one, true).inflate(border.outset(), border.outset()));
        let (plain, want) = (measure(&one, false), measure(&one, true));
        assert!(want.x0 < plain.x0 && want.x1 > plain.x1, "the strokes widen the box: {want:?} from {plain:?}");
        assert_eq!(measure(&group, true), want);
    }

    /// A clip group among the pieces of a clipping path widens the box of an envelope's type only by
    /// where its own members overlap, and by nothing where they do not. So does a group that clips to that
    /// overlap itself, and so they do where the strokes of the type are left out, and where the pieces clip
    /// to where they overlap each other, which is measured by the box round all of them.
    #[test]
    fn a_nested_overlap_beside_painted_clipping_type_is_measured_by_the_overlap() {
        let mut stroked = (*type_node(1, "Clip")).clone();
        let NodeKind::Text(t) = &mut stroked.kind else { panic!("type") };
        (t.runs[0].style.stroke, t.runs[0].style.stroke_width) = (vectorcraft_color::Paint::solid(Color::BLACK), 20.0);
        let clipped = |id, clip: Node| Arc::new(Node::new(NodeId(id), NodeKind::Group { children: vec![Arc::new(clip)], clip: true }));
        let pieces = |members, strokes, by_overlap| {
            let mut pieces = Node::group(NodeId(3), members);
            pieces.extras_mut().clip_pieces = true;
            pieces.extras_mut().clip_intersect = by_overlap;
            content_box(&clipped(4, pieces), strokes, Affine::IDENTITY, true).expect("the type has a box")
        };
        let square = |id, x: f64| {
            let r = Rect::new(x, 1000.0, x + 100.0, 1100.0);
            Arc::new(Node::path(NodeId(id), craft_geom::shapes::rectangle(r), crate::Appearance::default()))
        };
        let beside = |x, in_clip_group, strokes, by_overlap| {
            let mut overlap = Node::group(NodeId(5), vec![square(6, 1000.0), square(7, x)]);
            overlap.extras_mut().clip_intersect = true;
            // With an effect of its own, the box is that of the plain shapes, whatever region is registered.
            overlap.appearance.effects.push(crate::Effect { id: "test.plain".into(), params: serde_json::json!({}), visible: true });
            let overlap = if in_clip_group { clipped(8, overlap) } else { Arc::new(overlap) };
            pieces(vec![Arc::new(stroked.clone()), overlap], strokes, by_overlap)
        };
        for (strokes, by_overlap) in [(true, false), (false, false), (true, true), (false, true)] {
            let alone = pieces(vec![Arc::new(stroked.clone())], strokes, by_overlap);
            assert!(alone.x1 < 1000.0 && alone.y1 < 1000.0, "{alone:?}");
            for in_clip_group in [true, false] {
                let measured = [1040.0, 1500.0].map(|x| beside(x, in_clip_group, strokes, by_overlap));
                let want = [alone.union(Rect::new(1040.0, 1000.0, 1100.0, 1100.0)), alone];
                assert_eq!(measured, want, "in a clip group: {in_clip_group}, with strokes: {strokes}, pieces by overlap: {by_overlap}");
            }
        }
    }

    /// The fills of the pieces of a clipping path are drawn inside the clip, so a contour gradient that
    /// reaches past a piece does not widen the box. Its strokes do.
    #[test]
    fn a_contour_fill_of_a_clipping_piece_adds_nothing_to_the_box_of_its_type() {
        use vectorcraft_color::{ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, Paint};
        let mut contour = GradientPaint::new(Gradient { kind: GradientKind::Contour, ..Default::default() });
        contour.contour = Some(ContourGradient { distance: 20.0, direction: ContourDirection::Outward, ..Default::default() });
        let (contour, black) = (Paint::Gradient(Box::new(contour)), Paint::solid(Color::BLACK));
        let typed = |fill: &Paint, stroke: &Paint, x: f64| {
            let mut n = (*type_node(1, "Clip")).clone();
            let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
            (t.runs[0].style.fill, t.runs[0].style.stroke, t.runs[0].style.stroke_width) = (fill.clone(), stroke.clone(), 10.0);
            n.transform(Affine::translate((x, 0.0)), true);
            n
        };
        let square = |fill: &Paint, stroke: &Paint| {
            let path = craft_geom::shapes::rectangle(Rect::new(500.0, 0.0, 600.0, 100.0));
            Node::path(NodeId(2), path, crate::Appearance::basic(fill.clone(), stroke.clone(), 10.0))
        };
        let with = |piece: Node| {
            let mut pieces = Node::group(NodeId(3), vec![Arc::new(typed(&black, &black, 0.0)), Arc::new(piece)]);
            pieces.extras_mut().clip_pieces = true;
            let clipped = Node::new(NodeId(4), NodeKind::Group { children: vec![Arc::new(pieces)], clip: true });
            content_box(&Arc::new(clipped), true, Affine::IDENTITY, true).expect("the type has a box")
        };
        for stroke in [&Paint::None, &black] {
            for (what, filled, plain) in
                [("type", typed(&contour, stroke, 500.0), typed(&black, stroke, 500.0)), ("a path", square(&contour, stroke), square(&black, stroke))]
            {
                let fills = |n: &Node| n.visual_bounds().expect("the piece has a box").width();
                assert!(fills(&filled) > fills(&plain), "{what}: the contour reaches past it");
                assert_eq!(with(filled), with(plain), "{what}, with a stroke: {}", !stroke.is_none());
            }
        }
        // A live piece keeps the strokes of the art that it holds.
        let art = || vec![Arc::new(square(&Paint::None, &black))];
        let envelope = NodeKind::Envelope {
            content: art(),
            kind: Box::new(EnvelopeKind::top_object(craft_geom::shapes::rectangle(Rect::new(500.0, 0.0, 600.0, 100.0)))),
            fidelity: 50.0,
            editing: false,
            options: EnvelopeOptions::default(),
            frame: Box::new(Affine::IDENTITY),
        };
        for (what, kind) in [("a Repeat", NodeKind::Repeat(crate::RepeatSpec::grid(art(), 20.0, 20.0))), ("an envelope", envelope)] {
            let piece = |fill: &Paint| {
                let mut n = Node::new(NodeId(5), kind.clone());
                n.appearance = crate::Appearance::basic(fill.clone(), black.clone(), 10.0).into();
                n
            };
            let (filled, plain) = (piece(&contour), piece(&black));
            let right = |b: Option<Rect>| b.expect("the piece has a box").x1;
            let painted = right(plain.visual_bounds());
            assert!(painted > right(plain.geometric_bounds()), "{what}: the strokes of its art reach past it");
            assert_eq!(with(filled).x1, painted, "{what} with a contour fill");
            assert_eq!(with(plain).x1, painted, "{what} with a plain fill");
        }
    }

    /// A group of type and a square with its own 10 pt miter-joined stroke reaches 5 pt past the
    /// square in a scaled frame, as the group moved into the frame does ([`Node::visual_bounds`]),
    /// not the 50 pt a miter spike could reach. Round a clip group they reach that far past its
    /// box, with the clipping path's own stroke scaled into the frame, and in nested groups too.
    #[test]
    fn a_groups_own_miter_stroke_is_measured_along_its_members_with_type() {
        let paint = |fill, stroke, w| crate::Appearance::basic(fill, stroke, w);
        let path = |id, r: Rect| {
            let square = craft_geom::shapes::rectangle(r);
            Arc::new(Node::path(NodeId(id), square, paint(vectorcraft_color::Paint::solid(Color::BLACK), vectorcraft_color::Paint::None, 0.0)))
        };
        let text = type_node(1, "Type");
        let mut group = Node::group(NodeId(2), vec![text, path(3, Rect::new(100.0, 100.0, 200.0, 200.0))]);
        group.appearance = paint(vectorcraft_color::Paint::None, vectorcraft_color::Paint::solid(Color::BLACK), 10.0).into();
        assert_eq!(group.appearance.outset(), 50.0, "a 10 pt miter-joined stroke can reach 50 pt");
        let group = Arc::new(group);
        let to = Affine::scale(0.5);
        let mut moved = (*group).clone();
        moved.transform(to, true);
        let want = moved.visual_bounds();
        // The square's lower right corner, 100 pt in the frame, with half the 5 pt scaled stroke.
        assert_eq!(want.map(|b| (b.x1, b.y1)), Some((102.5, 102.5)));
        assert_eq!(content_box(&group, true, to, true), want);
        // A clip group whose clipping path has a 40 pt stroke, which the group's own strokes grow
        // by their reach, measured with that stroke scaled into the frame.
        let mut clip = (*path(5, Rect::new(300.0, 300.0, 400.0, 400.0))).clone();
        clip.appearance = paint(vectorcraft_color::Paint::None, vectorcraft_color::Paint::solid(Color::BLACK), 40.0).into();
        let clipped =
            Node::new(NodeId(4), NodeKind::Group { children: vec![Arc::new(clip), path(6, Rect::new(320.0, 320.0, 380.0, 380.0))], clip: true });
        let mut group = Node::group(NodeId(2), vec![type_node(1, "Type"), Arc::new(clipped)]);
        group.appearance = paint(vectorcraft_color::Paint::None, vectorcraft_color::Paint::solid(Color::BLACK), 10.0).into();
        let group = Arc::new(group);
        let mut moved = (*group).clone();
        moved.transform(to, true);
        let want = moved.visual_bounds();
        // 200 pt in the frame, with half the 20 pt scaled clip stroke and the 25 pt scaled reach.
        assert_eq!(want.map(|b| (b.x1, b.y1)), Some((235.0, 235.0)));
        assert_eq!(content_box(&group, true, to, true), want);
        // Stroked groups of type nested in plain groups, each measured once.
        let mut nested = group;
        for i in 0..50 {
            let plain = Arc::new(Node::group(NodeId(100 + 2 * i), vec![nested]));
            let mut stroked = Node::group(NodeId(101 + 2 * i), vec![type_node(1, "Type"), plain]);
            stroked.appearance = paint(vectorcraft_color::Paint::None, vectorcraft_color::Paint::solid(Color::BLACK), 10.0).into();
            nested = Arc::new(stroked);
        }
        let mut moved = (*nested).clone();
        moved.transform(to, true);
        assert_eq!(content_box(&nested, true, to, true), moved.visual_bounds());
    }

    /// A document with a symbol "Art" that is a rectangle at `art` without strokes.
    fn doc_with_symbol(art: Rect) -> crate::Document {
        let mut doc = crate::Document::new(100.0, 100.0);
        let path = Node::path(NodeId(1), craft_geom::shapes::rectangle(art), crate::Appearance::default());
        doc.symbols.push(crate::Symbol { dynamic: false, name: "Art".into(), art: Arc::new(path) });
        doc
    }

    /// A mesh envelope of one row of `cols` columns with `points` around `content`.
    fn mesh_node(cols: u32, points: Vec<Point>, content: Vec<Arc<Node>>) -> Node {
        let kind = Box::new(EnvelopeKind::Mesh { rows: 1, cols, points, handles: vec![] });
        let (options, frame) = (EnvelopeOptions::NEW, Box::new(Affine::IDENTITY));
        Node::new(NodeId(3), NodeKind::Envelope { content, kind, fidelity: 50.0, editing: false, options, frame })
    }

    /// An instance of the symbol of [`doc_with_symbol`] where the symbol has its art.
    fn art_instance() -> Node {
        Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY })
    }

    /// An envelope maps a symbol instance from the 20 pt square round the origin, here onto a mesh
    /// twice as large at 0..40. Art past that square is measured where the mesh draws it, with the
    /// mesh when part of it is in the square. Art in the square and hidden art leave the bounds to
    /// the mesh. An envelope around that one, which bends nothing, measures the same. The geometric
    /// bounds are the mesh, whatever the art.
    #[test]
    fn symbol_art_past_its_square_is_measured_where_an_envelope_draws_it() {
        let points = [(0.0, 0.0), (40.0, 0.0), (0.0, 40.0), (40.0, 40.0)].map(|(x, y)| Point::new(x, y)).to_vec();
        let surface = Rect::new(0.0, 0.0, 40.0, 40.0);
        let past = Rect::new(20.0, 25.0, 40.0, 45.0);
        for (art, visible, want) in [
            (past, true, Rect::new(60.0, 70.0, 100.0, 110.0)),
            (past, false, surface),
            (Rect::new(0.0, 0.0, 5.0, 5.0), true, surface),
            (Rect::new(0.0, 0.0, 20.0, 5.0), true, Rect::new(0.0, 0.0, 60.0, 40.0)),
        ] {
            let doc = doc_with_symbol(art);
            let mut instance = art_instance();
            instance.visible = visible;
            let mut members = vec![Arc::new(instance)];
            if !visible {
                // A path in the square is drawn without the instance.
                let path = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0));
                members.push(Arc::new(Node::path(NodeId(5), path, crate::Appearance::default())));
            }
            let envelope = mesh_node(1, points.clone(), vec![Arc::new(Node::group(NodeId(4), members))]);
            let nested = mesh_node(1, points.clone(), vec![Arc::new(envelope.clone())]);
            for (what, n) in [("one envelope", envelope), ("nested envelopes", nested)] {
                let got = n.visual_bounds_with(&doc.symbol_boxes()).unwrap();
                let off = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
                assert!(off.iter().all(|d| d.abs() < 1e-6), "{what}, art at {art:?}, visible {visible}: {got:?}, not {want:?}");
                assert_eq!(n.geometric_bounds_with(&doc.symbol_boxes()), Some(surface), "{what}, art at {art:?}");
            }
        }
    }

    /// The visual box of an instance takes in symbol art that an envelope in its symbol draws past the
    /// surface: moved, scaled and in a nested symbol, in boxes that measure exactly too.
    #[test]
    fn an_instance_is_measured_where_an_envelope_in_its_symbol_draws_symbol_art() {
        let points = [(0.0, 0.0), (40.0, 0.0), (0.0, 40.0), (40.0, 40.0)].map(|(x, y)| Point::new(x, y)).to_vec();
        let mut doc = doc_with_symbol(Rect::new(20.0, 25.0, 40.0, 45.0));
        let instance = |symbol: &str, xf| Node::new(NodeId(6), NodeKind::SymbolInstance { symbol: symbol.into(), xf });
        // The surface is 0..40 each way, and the envelope draws the art at (60, 70) to (100, 110).
        let envelope = mesh_node(1, points, vec![Arc::new(art_instance())]);
        for (name, art) in [("Bent", envelope), ("Outer", instance("Bent", Affine::translate((0.0, 100.0))))] {
            doc.symbols.push(crate::Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        }
        for (what, n, want) in [
            ("moved", instance("Bent", Affine::translate((200.0, 0.0))), Rect::new(200.0, 0.0, 300.0, 110.0)),
            ("scaled", instance("Bent", Affine::scale(2.0)), Rect::new(0.0, 0.0, 200.0, 220.0)),
            ("nested", instance("Outer", Affine::translate((200.0, 0.0))), Rect::new(200.0, 100.0, 300.0, 210.0)),
        ] {
            for (boxes, symbols) in [("plain", doc.symbol_boxes()), ("exact", doc.symbol_boxes().with_exact_geometry())] {
                let got = n.visual_bounds_with(&symbols).unwrap();
                let off = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
                assert!(off.iter().all(|d| d.abs() < 1e-6), "{what}, {boxes} boxes: {got:?}, not {want:?}");
            }
        }
    }

    /// Art to fit a pattern tile to is measured where an envelope draws the symbol art it bends: on its
    /// own, in a group, a blend and a Repeat, and in the art of a symbol or of a symbol nested in one,
    /// moved, turned, in perspective and bent by another envelope.
    #[test]
    fn fitted_art_is_measured_where_an_envelope_draws_symbol_art() {
        let points = [(0.0, 0.0), (40.0, 0.0), (0.0, 40.0), (40.0, 40.0)].map(|(x, y)| Point::new(x, y)).to_vec();
        let mut doc = doc_with_symbol(Rect::new(20.0, 25.0, 40.0, 45.0));
        let envelope = mesh_node(1, points.clone(), vec![Arc::new(art_instance())]);
        let instance = |symbol: &str, xf| Node::new(NodeId(6), NodeKind::SymbolInstance { symbol: symbol.into(), xf });
        for (name, art) in [("Bent", envelope.clone()), ("Outer", instance("Bent", Affine::translate((0.0, 100.0))))] {
            doc.symbols.push(crate::Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        }
        let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0));
        let square = Arc::new(Node::path(NodeId(5), square, crate::Appearance::default()));
        let members = vec![square, Arc::new(envelope.clone())];
        let blend = NodeKind::Blend { children: members.clone(), spec: Box::default() };
        let around = mesh_node(1, points, vec![Arc::new(instance("Bent", Affine::IDENTITY))]);
        // Two copies side by side, as far apart as the surface is wide.
        let mut grid = crate::pattern::RepeatSpec::grid(vec![Arc::new(envelope.clone())], 0.0, 0.0);
        let crate::pattern::RepeatKind::Grid { rows, cols, .. } = &mut grid.kind else { panic!("a grid") };
        (*rows, *cols) = (1, 2);
        // A projection that doubles the art.
        let mut projected = instance("Bent", Affine::IDENTITY);
        let projection = Some([2.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 1.0]);
        projected.extras_mut().perspective = Some(Box::new(crate::PerspectiveAttachment { projection, ..Default::default() }));
        for (what, n, want) in [
            ("an envelope", envelope, Rect::new(60.0, 70.0, 100.0, 110.0)),
            ("a group", Node::group(NodeId(4), members), Rect::new(0.0, 0.0, 100.0, 110.0)),
            ("a blend", Node::new(NodeId(4), blend), Rect::new(0.0, 0.0, 100.0, 110.0)),
            ("a Repeat", Node::new(NodeId(4), NodeKind::Repeat(grid)), Rect::new(60.0, 70.0, 140.0, 110.0)),
            ("a symbol", instance("Bent", Affine::translate((200.0, 0.0))), Rect::new(260.0, 70.0, 300.0, 110.0)),
            ("a turned symbol", instance("Bent", Affine::rotate(std::f64::consts::FRAC_PI_2)), Rect::new(-110.0, 60.0, -70.0, 100.0)),
            ("a nested symbol", instance("Outer", Affine::translate((200.0, 0.0))), Rect::new(260.0, 170.0, 300.0, 210.0)),
            ("a symbol in perspective", projected, Rect::new(120.0, 140.0, 200.0, 220.0)),
            ("an envelope around a symbol", around, Rect::new(140.0, 160.0, 220.0, 240.0)),
        ] {
            let got = crate::live::nodes_bounds_with(&[Arc::new(n)], &doc).unwrap();
            let off = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
            assert!(off.iter().all(|d| d.abs() < 1e-6), "{what}: {got:?}, not {want:?}");
        }
    }

    /// Art that takes the place of an instance is measured where the envelope draws it too, also in an envelope
    /// around that one, in a group and in a Repeat.
    #[test]
    fn art_in_place_of_an_instance_is_measured_where_an_envelope_draws_it() {
        let points = [(0.0, 0.0), (40.0, 0.0), (0.0, 40.0), (40.0, 40.0)].map(|(x, y)| Point::new(x, y)).to_vec();
        let doc = doc_with_symbol(Rect::new(20.0, 25.0, 40.0, 45.0));
        let instances = mesh_node(1, points, vec![Arc::new(art_instance())]);
        let mut art = instances.clone();
        art.children_mut().unwrap()[0] = doc.symbols[0].art.clone();
        keep_envelope_source(&mut art, envelope_source(&instances));
        for (what, wrap) in [
            ("an envelope", (|n| n) as fn(Node) -> Node),
            ("an envelope around it", |n| {
                let corners = [(0.0, 0.0), (40.0, 0.0), (0.0, 40.0), (40.0, 40.0)].map(|(x, y)| Point::new(x, y));
                mesh_node(1, corners.to_vec(), vec![Arc::new(n)])
            }),
            ("a group", |n| Node::group(NodeId(4), vec![Arc::new(n)])),
            ("a Repeat", |n| Node::new(NodeId(4), NodeKind::Repeat(crate::pattern::RepeatSpec::grid(vec![Arc::new(n)], 0.0, 0.0)))),
        ] {
            let measured = |n: &Node| crate::live::nodes_bounds_with(&[Arc::new(wrap(n.clone()))], &doc).unwrap();
            let (got, want) = (measured(&art), measured(&instances));
            assert!(want.x1 > 90.0 && want.y1 > 90.0, "{what}: {want:?} reaches past the surface");
            let off = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
            assert!(off.iter().all(|d| d.abs() < 1e-6), "{what}: {got:?}, not {want:?}");
        }
    }

    /// The bottom side of a top object has a tip 20 pt long and 2 pt wide. Art that reaches half its
    /// height below the square follows the tip down.
    #[test]
    fn symbol_art_past_its_square_is_measured_at_the_tips_of_a_top_object() {
        let outline = [(0.0, 0.0), (40.0, 0.0), (40.0, 40.0), (22.0, 40.0), (21.0, 60.0), (20.0, 40.0), (0.0, 40.0)];
        let outline = outline.map(|(x, y)| Point::new(x, y));
        let path = PathData { subpaths: vec![craft_geom::SubPath::polyline(&outline, true)] };
        let mut envelope = mesh_node(1, vec![], vec![Arc::new(art_instance())]);
        let NodeKind::Envelope { kind, .. } = &mut envelope.kind else { panic!("an envelope") };
        **kind = EnvelopeKind::TopObject { path, corners: Some([0, 1, 2, 6]), axes: None };
        let doc = doc_with_symbol(Rect::new(-10.0, -10.0, 10.0, 20.0));
        let got = envelope.visual_bounds_with(&doc.symbol_boxes()).unwrap();
        assert!((got.y1 - 90.0).abs() < 1e-6, "{got:?}");
    }

    /// One line next to the middle of a mesh is pulled up 100 pt. Art below the square follows the
    /// line up, however many lines the mesh has.
    #[test]
    fn symbol_art_past_its_square_is_measured_at_the_lines_of_a_mesh() {
        for cols in [40, 4000] {
            let pulled = |c| if c == cols / 2 + 1 { 100.0 } else { 0.0 };
            let points = (0..=1).flat_map(|r| (0..=cols).map(move |c| Point::new(f64::from(c), f64::from(r * 20) - pulled(c))));
            let envelope = mesh_node(cols, points.collect(), vec![Arc::new(art_instance())]);
            let doc = doc_with_symbol(Rect::new(-10.0, 20.0, 10.0, 30.0));
            let got = envelope.visual_bounds_with(&doc.symbol_boxes()).unwrap();
            assert!((got.y0 + 70.0).abs() < 1e-6, "{cols} columns: {got:?}");
        }
    }

    /// The rows of a mesh rise to a peak a third of the way across. Art below the square is
    /// measured up to that peak.
    #[test]
    fn symbol_art_past_its_square_is_measured_at_the_peak_of_a_curved_mesh() {
        let points = [(0.0, 0.0), (40.0, 0.0), (0.0, 40.0), (40.0, 40.0)].map(|(x, y)| Point::new(x, y)).to_vec();
        let third = 40.0 / 3.0;
        let sides = [Vec2::new(third, -200.0), Vec2::new(-third, 0.0), Vec2::new(0.0, third), Vec2::new(0.0, -third)];
        let mut envelope = mesh_node(1, points, vec![Arc::new(art_instance())]);
        let NodeKind::Envelope { kind, .. } = &mut envelope.kind else { panic!("an envelope") };
        let EnvelopeKind::Mesh { handles, .. } = &mut **kind else { panic!("a mesh") };
        *handles = vec![sides; 4];
        let doc = doc_with_symbol(Rect::new(-10.0, 20.0, 10.0, 30.0));
        let got = envelope.visual_bounds_with(&doc.symbol_boxes()).unwrap();
        // The mesh puts (u, v) of the square at y = 40 v - 600 u (1 - u)², and the art starts at v = 1.5.
        let peak = 60.0 - 800.0 / 9.0;
        assert!((peak - 0.01..=peak + 1e-9).contains(&got.y0), "{got:?}, not {peak}");
    }

    /// A warp that draws with the point map of files from before the Bézier nets is measured up to
    /// its peak too.
    #[test]
    fn symbol_art_past_its_square_is_measured_at_the_peak_of_an_old_warp() {
        let mut envelope = mesh_node(1, vec![], vec![Arc::new(art_instance())]);
        let NodeKind::Envelope { kind, .. } = &mut envelope.kind else { panic!("an envelope") };
        **kind = EnvelopeKind::Warp { style: "flag".into(), bend: 100.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
        let doc = doc_with_symbol(Rect::new(-10.0, 20.0, 7.0, 30.0));
        let got = envelope.visual_bounds_with(&doc.symbol_boxes()).unwrap();
        // The flag moves the art down by half the square's half height at x = 5.
        assert!((got.y1 - 35.0).abs() < 1e-6, "{got:?}");
    }

    /// An envelope of symbol art inside a blend, or a Repeat, that an outer envelope holds and bends
    /// nothing of is measured where it draws the art, as it is without the outer envelope. A clipped
    /// Repeater keeps the box of its boundary. The geometric bounds are those of the surfaces.
    #[test]
    fn symbol_art_past_its_square_is_measured_in_blends_and_repeats() {
        use crate::pattern::{RepeatKind, RepeatSpec};
        let corners = |w: f64, h: f64| [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)].map(|(x, y)| Point::new(x, y)).to_vec();
        let doc = doc_with_symbol(Rect::new(20.0, 25.0, 40.0, 45.0));
        // Its surface is 0..40 each way, and it draws the art at (60, 70) to (100, 110).
        let inner = Arc::new(mesh_node(1, corners(40.0, 40.0), vec![Arc::new(art_instance())]));
        let blend = |hidden: bool| {
            let mut second = (*inner).clone();
            second.transform(Affine::translate((10.0, 0.0)), true);
            second.visible = !hidden;
            NodeKind::Blend { children: vec![inner.clone(), Arc::new(second)], spec: Default::default() }
        };
        let grid = |flip: bool| {
            let mut repeat = RepeatSpec::grid(vec![inner.clone()], 0.0, 0.0);
            let RepeatKind::Grid { rows, cols, flip_cols, .. } = &mut repeat.kind else { panic!("a grid") };
            (*rows, *cols, *flip_cols) = (1, 2, flip);
            NodeKind::Repeat(repeat)
        };
        let clipped = || {
            let boundary = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0));
            let boundary = Arc::new(Node::path(NodeId(7), boundary, crate::Appearance::default()));
            let mut repeat = RepeatSpec::repeater(vec![inner.clone()], boundary);
            let RepeatKind::Repeater(grid) = &mut repeat.kind else { panic!("a Repeater") };
            grid.clipped = true;
            NodeKind::Repeat(repeat)
        };
        for (what, kind, surface, want) in [
            ("a blend", blend(false), (50.0, 40.0), Rect::new(60.0, 70.0, 110.0, 110.0)),
            // The steps next to a hidden key are drawn.
            ("a blend with a hidden key", blend(true), (50.0, 40.0), Rect::new(60.0, 70.0, 110.0, 110.0)),
            ("a grid", grid(false), (80.0, 40.0), Rect::new(60.0, 70.0, 140.0, 110.0)),
            // The second copy is flipped about x = 20 and moved 40 pt.
            ("a grid that flips columns", grid(true), (80.0, 40.0), Rect::new(-20.0, 70.0, 100.0, 110.0)),
            ("a clipped Repeater", clipped(), (100.0, 100.0), Rect::new(0.0, 0.0, 100.0, 100.0)),
        ] {
            let live = Node::new(NodeId(8), kind);
            let (w, h) = surface;
            let outer = mesh_node(1, corners(w, h), vec![Arc::new(Node::group(NodeId(9), vec![Arc::new(live.clone())]))]);
            for (place, n) in [("alone", live), ("in an envelope", outer)] {
                let got = n.visual_bounds_with(&doc.symbol_boxes()).unwrap();
                let off = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
                assert!(off.iter().all(|d| d.abs() < 1e-6), "{what} {place}: {got:?}, not {want:?}");
                assert_eq!(n.geometric_bounds_with(&doc.symbol_boxes()), Some(Rect::new(0.0, 0.0, w, h)), "{what} {place}");
            }
        }
    }

    /// The reflected copy of a Grid lays its tiles out to the right again, so its enveloped symbol art
    /// is drawn to the right of the reflected box of the Grid.
    #[test]
    fn symbol_art_past_its_square_is_measured_in_a_reflected_grid() {
        use crate::pattern::{RepeatKind, RepeatSpec};
        let doc = doc_with_symbol(Rect::new(20.0, 25.0, 40.0, 45.0));
        let points = [(0.0, 0.0), (40.0, 0.0), (0.0, 40.0), (40.0, 40.0)].map(|(x, y)| Point::new(x, y)).to_vec();
        // Its surface is 0..40 each way, and it draws the art at (60, 70) to (100, 110).
        let inner = Arc::new(mesh_node(1, points, vec![Arc::new(art_instance())]));
        let mirror = |tiles: u32, flip: bool, axis: f64| {
            let mut grid = RepeatSpec::grid(vec![inner.clone()], 0.0, 0.0);
            let RepeatKind::Grid { rows, cols, flip_cols, .. } = &mut grid.kind else { panic!("a grid") };
            (*rows, *cols, *flip_cols) = (1, tiles, flip);
            let grid = Arc::new(Node::new(NodeId(8), NodeKind::Repeat(grid)));
            let kind = RepeatKind::Mirror { angle: 90.0, center: Point::new(axis, 20.0) };
            Node::new(NodeId(9), NodeKind::Repeat(RepeatSpec { kind, source: vec![grid] }))
        };
        for (what, n, want) in [
            // The Grid draws the art in 60..140 across. Reflected about x = 100, its first tile draws
            // it in 100..140 and the next one, 40 pt to the right, in 140..180.
            ("two tiles", mirror(2, false, 100.0), Rect::new(60.0, 70.0, 180.0, 110.0)),
            // The Grid draws the art in -20..180 across. Reflected about x = 200, its last tile has its
            // surface at 480..520 and is flipped, so it draws the art in 540..580.
            ("four tiles, every second one flipped", mirror(4, true, 200.0), Rect::new(-20.0, 70.0, 580.0, 110.0)),
        ] {
            for (how, symbols) in [("quick", doc.symbol_boxes()), ("exact", doc.symbol_boxes().with_exact_geometry())] {
                let got = geometric_with_drawn_envelopes(&n, &symbols).unwrap();
                let off = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
                assert!(off.iter().all(|d| d.abs() < 1e-6), "{what}, {how}: {got:?}, not {want:?}");
            }
        }
    }

    /// Exact geometry measures the turned copies of a Repeat where they are drawn, also when one of
    /// its sources is an envelope of symbol art: a diagonal line keeps its own extent at each angle.
    #[test]
    fn turned_copies_next_to_an_envelope_are_measured_exactly() {
        let doc = doc_with_symbol(Rect::new(-10.0, -10.0, 10.0, 10.0));
        let line = PathData { subpaths: vec![craft_geom::SubPath::polyline(&[Point::ZERO, Point::new(100.0, 100.0)], false)] };
        let line = Arc::new(Node::path(NodeId(5), line, crate::Appearance::default()));
        // The envelope lies round the middle of the line, inside the extent of every copy.
        let points = [(45.0, 45.0), (55.0, 45.0), (45.0, 55.0), (55.0, 55.0)].map(|(x, y)| Point::new(x, y)).to_vec();
        let envelope = Arc::new(mesh_node(1, points, vec![Arc::new(art_instance())]));
        let repeat = |source| Node::new(NodeId(8), NodeKind::Repeat(crate::pattern::RepeatSpec::radial(source, 3, Some(100.0))));
        let symbols = doc.symbol_boxes().with_exact_geometry();
        let want = repeat(vec![line.clone()]).geometric_bounds_with(&symbols).unwrap();
        let got = geometric_with_drawn_envelopes(&repeat(vec![line, envelope]), &symbols).unwrap();
        let off = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1];
        assert!(off.iter().all(|d| d.abs() < 1e-6), "{got:?}, not {want:?}");
    }

    /// A warp envelope of `style` at `bend` with map `version` around a 200×100 rectangle at
    /// (100, 50).
    fn warp_node(style: &str, bend: f64, h: f64, version: u32) -> Node {
        let rect = craft_geom::shapes::rectangle(Rect::new(100.0, 50.0, 300.0, 150.0));
        let content = Arc::new(Node::path(NodeId(1), rect, crate::Appearance::default_art()));
        let kind = EnvelopeKind::Warp { style: style.into(), bend, h, v: 0.0, horizontal: true, version };
        Node::new(
            NodeId(2),
            NodeKind::Envelope {
                content: vec![content],
                kind: Box::new(kind),
                fidelity: 50.0,
                editing: false,
                options: EnvelopeOptions::NEW,
                frame: Box::new(Affine::IDENTITY),
            },
        )
    }

    const STYLES: [&str; 15] = [
        "arc",
        "arcLower",
        "arcUpper",
        "arch",
        "bulge",
        "shellLower",
        "shellUpper",
        "flag",
        "wave",
        "fish",
        "rise",
        "fisheye",
        "inflate",
        "squeeze",
        "twist",
    ];

    /// Every warp style's Bézier net has a grid to edit: its points lie on the warp, and the grid
    /// draws within a thousandth of the warp's diagonal of it, between the grid lines too. The
    /// overlay shows that grid's lines and points.
    #[test]
    fn every_warp_style_has_a_grid_that_keeps_its_shape() {
        for style in STYLES {
            for (bend, h) in [(50.0, 0.0), (100.0, 0.0), (-100.0, 60.0)] {
                let n = warp_node(style, bend, h, crate::live::WARP_NET);
                let grid = warp_grid(&n).unwrap_or_else(|| panic!("{style} {bend} {h}: no grid"));
                assert!(WARP_GRIDS.contains(&grid.rows) && grid.rows == grid.cols, "{style}: {}×{}", grid.rows, grid.cols);
                let map = EnvelopeMap::of(&n).unwrap();
                let b = map.bounds().unwrap();
                let tol = b.width().hypot(b.height()) * 1e-3;
                let k = grid.cols as usize;
                for (i, q) in grid.points.iter().enumerate() {
                    let want = map.at((i % (k + 1)) as f64 / k as f64, (i / (k + 1)) as f64 / k as f64);
                    assert!(q.p.distance(want) < 1e-9, "{style}: point {i} at {:?}, the warp at {want:?}", q.p);
                }
                for j in 0..=20 {
                    for i in 0..=20 {
                        let (u, v) = (i as f64 / 20.0, j as f64 / 20.0);
                        let off = mesh_at(&grid, u, v).distance(map.at(u, v));
                        assert!(off <= tol, "{style} {bend} {h}: {off} off at ({u}, {v})");
                    }
                }
                let (lines, shown) = envelope_overlay(&n).unwrap();
                assert_eq!(shown.as_ref(), Some(&grid), "{style}");
                assert_eq!(lines, grid.lines(), "{style}");
            }
        }
    }

    /// A kept warp grid is built again when the content, the warp, the frame or the options change,
    /// and is the grid built from scratch otherwise.
    #[test]
    fn a_kept_warp_grid_follows_changes() {
        let n = warp_node("arc", 50.0, 0.0, crate::live::WARP_NET);
        let first = warp_grid(&n);
        assert!(first.is_some());
        assert_eq!(warp_grid(&n), first);
        assert_eq!(build_warp_grid(&n), first);
        let changed = |f: &dyn Fn(&mut Node)| {
            let mut m = n.clone();
            f(&mut m);
            let grid = warp_grid(&m);
            assert_eq!(grid, build_warp_grid(&m));
            assert_ne!(grid, first);
        };
        changed(&|m| {
            if let NodeKind::Envelope { content, .. } = &mut m.kind {
                Arc::make_mut(&mut content[0]).transform(Affine::translate((40.0, 0.0)), true);
            }
        });
        changed(&|m| {
            if let NodeKind::Envelope { kind, .. } = &mut m.kind
                && let EnvelopeKind::Warp { bend, .. } = &mut **kind
            {
                *bend = -30.0;
            }
        });
        changed(&|m| {
            if let NodeKind::Envelope { frame, .. } = &mut m.kind {
                **frame = Affine::rotate(0.3);
            }
        });
        changed(&|m| {
            if let NodeKind::Envelope { options, .. } = &mut m.kind {
                options.bounds_margin = [0.1; 4];
            }
        });
        changed(&|m| {
            if let NodeKind::Envelope { options, .. } = &mut m.kind {
                options.bounds_shift = [-0.1, 0.0, 10.0, 0.0];
            }
        });
    }

    /// Content whose box is moved inward maps from the scaled box also when a scale leaves it without a height or
    /// width, or gives it one: the shares then are of other lengths ([`envelope_margin_lengths`]).
    #[test]
    fn an_inward_shift_follows_a_scale_that_ends_or_starts_a_side() {
        let content = |w: f64, h: f64| {
            let line = craft_geom::SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(w, h)], false);
            [Arc::new(Node::path(NodeId(1), PathData::single(line), crate::Appearance::default_art()))]
        };
        for ((w, h), bounds_shift, (x, y)) in [
            ((100.0, 1.0), [-0.25, 0.0, 0.0, 0.0], (1.0, 1e-7)),
            ((100.0, 1e-5), [-0.25, -0.25, 10.0, 10.0], (0.05, 0.05)),
            ((1e-5, 100.0), [10.0, 10.0, -0.25, -0.25], (0.05, 0.05)),
            ((100.0, 1.0), [-0.25, 0.0, 5.0, 0.0], (2.0, 3.0)),
            ((100.0, 5e-7), [-2e-9, 0.0, 0.0, 0.0], (1.0, 1e4)),
        ] {
            let options = EnvelopeOptions { bounds_shift, distort_appearance: false, ..EnvelopeOptions::NEW };
            let scale = Affine::scale_non_uniform(x, y);
            let before = options.source_box(Rect::new(0.0, 0.0, w, h));
            let after = options.moved(scale, &content(w, h), Affine::IDENTITY).source_box(Rect::new(0.0, 0.0, w * x, h * y));
            let want = scale.transform_rect_bbox(before);
            let off = [(after.x0, want.x0), (after.y0, want.y0), (after.x1, want.x1), (after.y1, want.y1)].map(|(a, b)| (a - b).abs());
            assert_eq!(off.map(|off| off <= 1e-9 * w.max(h)), [true; 4], "{w} x {h} scaled by {x} x {y}: {after:?}, not {want:?}");
            assert_ne!(before, Rect::new(0.0, 0.0, w, h), "the shift moves the box");
        }
    }

    /// The table of kept warp grids stays bounded: full of envelopes that still exist, it drops one
    /// entry at a time instead of emptying, and it drops the entries of envelopes that are gone
    /// first.
    #[test]
    fn the_kept_warp_grids_stay_bounded() {
        let nodes: Vec<Node> = (0..WARP_GRID_KEPT + 10).map(|i| warp_node("arc", (i % 100) as f64, 0.0, crate::live::WARP_NET)).collect();
        for n in &nodes {
            assert!(warp_grid(n).is_some());
        }
        assert_eq!(WARP_GRIDS_KEPT.with_borrow(|kept| kept.len()), WARP_GRID_KEPT);
        // Once the envelopes are gone, their entries are the ones dropped.
        drop(nodes);
        assert!(warp_grid(&warp_node("arc", 10.0, 0.0, crate::live::WARP_NET)).is_some());
        assert_eq!(WARP_GRIDS_KEPT.with_borrow(|kept| kept.len()), 1);
    }

    /// A warp drawn by the old point map that no grid of up to 16×16 patches follows closely
    /// enough, content without bounds and other envelopes have no warp grid; the overlay still
    /// draws the old warp's lines. While an envelope's contents are edited, it shows no points.
    #[test]
    fn a_warp_no_grid_follows_has_no_grid_to_edit() {
        let n = warp_node("fisheye", 100.0, 0.0, 0);
        assert!(warp_grid(&n).is_none());
        let (lines, grid) = envelope_overlay(&n).unwrap();
        assert!(grid.is_none());
        assert!(lines.anchor_count() > 0);
        // The same style on its Bézier net has one.
        assert!(warp_grid(&warp_node("fisheye", 100.0, 0.0, crate::live::WARP_NET)).is_some());
        let mut empty = warp_node("arc", 50.0, 0.0, crate::live::WARP_NET);
        if let NodeKind::Envelope { content, .. } = &mut empty.kind {
            content.clear();
        }
        assert!(warp_grid(&empty).is_none());
        let mut mesh = warp_node("arc", 50.0, 0.0, crate::live::WARP_NET);
        if let NodeKind::Envelope { kind, .. } = &mut mesh.kind {
            **kind = EnvelopeKind::Mesh { rows: 1, cols: 1, points: grid_points(Rect::new(0.0, 0.0, 1.0, 1.0), 1, 1), handles: vec![] };
        }
        assert!(warp_grid(&mesh).is_none());
        // While the contents are edited, a warp's and a mesh envelope's lines show without points.
        for mut n in [warp_node("arc", 50.0, 0.0, crate::live::WARP_NET), mesh] {
            if let NodeKind::Envelope { editing, .. } = &mut n.kind {
                *editing = true;
            }
            let (lines, grid) = envelope_overlay(&n).unwrap();
            assert!(grid.is_none() && lines.anchor_count() > 0);
        }
    }

    /// A table that fills up is emptied instead of growing, and what is looked up after that is
    /// measured again.
    #[test]
    fn the_tables_stay_bounded() {
        let mut kept = TypeInks::default();
        let mut measured = 0;
        let nodes: Vec<_> = (0..TYPE_INK_KEPT + 10).map(|i| type_node(i, &format!("Type {i}"))).collect();
        for n in &nodes {
            look_up(&mut kept, n, Affine::IDENTITY, &mut measured);
        }
        assert!(kept.content.len() <= TYPE_INK_KEPT && kept.nodes.len() <= TYPE_INK_KEPT, "{} {}", kept.content.len(), kept.nodes.len());
        assert_eq!(measured, TYPE_INK_KEPT + 10);
    }
}
