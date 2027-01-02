//! Copy: a [`Clipboard`] as a craft-objects payload.

use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{Affine, PathData, Point, Rect};
use craft_objects::model::{
    self as co, Align, Arrowhead, ArrowheadShape, Arrowheads, Cap, ClipMode, Colour, ColourSpace, Fallback, Generator, GradientShape, Group,
    ImageLink, Join, NodeId as CoId, NodeKind as CoKind, Profile, ProfileId, Solid, Source, Stop, Stroke, SubPath, SwatchId,
};
use craft_objects::{Payload, model::Paint as CoPaint};
use serde_json::json;
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, Paint, Swatch, cms};
use vectorcraft_doc::appearance::{AppearanceItem, LineCap, LineJoin, StrokeAlign, StrokeGradientMode, StrokeLayer};
use vectorcraft_doc::inks::{self, SpotInks};
use vectorcraft_doc::swatches::{node_paints, node_paints_mut};
use vectorcraft_doc::text::TypeStyles;
use vectorcraft_doc::{Appearance, ColorMode, Document, ImageBlob, ImageObject, Knockout, Node, NodeKind, Scaling};
use vectorcraft_render::effects;

use super::super::{Clipboard, SymbolOptions, id_above};
use super::budget::{NoRoom, SymbolBudget, paint_weight, weight};
use super::images::ImageFiles;
use super::text;
use crate::cmd::expand::{NOTHING_TO_EXPAND, expand_painting};
use crate::cmd::flatten::{draws_faces, instance_group, with_three_d_art};
use crate::{EngineError, Session};

/// Most pixels a side of a rendered fallback, and the scale (pixels a point) it is rendered at
/// when that fits.
const FALLBACK_SIDE: f64 = 4096.0;
const FALLBACK_SCALE: f64 = 2.0;
/// The smallest scale the PNG encoder renders at.
const MIN_FALLBACK_SCALE: f64 = 0.01;
/// The most distorted images that a fallback holds as images of their own. The fallback of an object
/// with more is a PNG of the whole object.
const MAX_DISTORTED_IMAGES: usize = 16;
/// The most stops a copy adds to its gradients. An object whose gradients need more gets a fallback.
const MAX_ADDED_STOPS: usize = 1 << 19;

#[cfg(test)]
thread_local! {
    /// [`fallback_side`] on this thread.
    static SIDE_LIMIT: std::cell::Cell<f64> = const { std::cell::Cell::new(FALLBACK_SIDE) };
}

/// [`FALLBACK_SIDE`], or the lower limit that a test sets.
fn fallback_side() -> f64 {
    #[cfg(test)]
    return SIDE_LIMIT.get();
    #[cfg(not(test))]
    FALLBACK_SIDE
}

/// Run `f` with rendered fallbacks of at most `side` pixels a side on this thread.
#[cfg(test)]
pub(super) fn with_fallback_side<R>(side: f64, f: impl FnOnce() -> R) -> R {
    struct Restore(f64);
    impl Drop for Restore {
        fn drop(&mut self) {
            SIDE_LIMIT.set(self.0);
        }
    }
    let _restore = Restore(SIDE_LIMIT.replace(side));
    f()
}

/// The features of VectorCraft objects the format's core can't carry. A node that has one lists
/// it in `requires`; no reader knows these names, so every reader draws the node's fallback.
pub(super) mod needs {
    pub const EFFECTS: &str = "vectorcraft_effects";
    pub const OPACITY_MASK: &str = "vectorcraft_opacity_mask";
    pub const PAINT_BLEND: &str = "vectorcraft_paint_blend";
    pub const PAINT_ORDER: &str = "vectorcraft_paint_order";
    pub const CONTAINER_PAINT: &str = "vectorcraft_container_paint";
    pub const PATTERN: &str = "vectorcraft_pattern";
    pub const FREEFORM_GRADIENT: &str = "vectorcraft_freeform_gradient";
    pub const CONTOUR_GRADIENT: &str = "vectorcraft_contour_gradient";
    pub const CONIC_GRADIENT: &str = "vectorcraft_conic_gradient";
    pub const DIAMOND_GRADIENT: &str = "vectorcraft_diamond_gradient";
    pub const GRADIENT_SPREAD: &str = "vectorcraft_gradient_spread";
    pub const GRADIENT_METHOD: &str = "vectorcraft_gradient_method";
    pub const GRADIENT_MIDPOINTS: &str = "vectorcraft_gradient_midpoints";
    pub const STROKE_GRADIENT: &str = "vectorcraft_stroke_gradient";
    pub const BRUSH: &str = "vectorcraft_brush";
    pub const WIDTH_PROFILE: &str = "vectorcraft_width_profile";
    pub const DASH_CORNERS: &str = "vectorcraft_dash_corners";
    pub const ARROWHEAD_SHAPE: &str = "vectorcraft_arrowhead_shape";
    pub const ARROWHEAD_TIP: &str = "vectorcraft_arrowhead_tip";
    pub const ARROWHEAD_SUBPATH: &str = "vectorcraft_arrowhead_subpath";
    pub const LIVE_OBJECT: &str = "vectorcraft_live_object";
    pub const TEXT: &str = "vectorcraft_text";
    pub const VERTICAL_TEXT: &str = "vectorcraft_vertical_text";
    pub const CHAR_ROTATION: &str = "vectorcraft_char_rotation";
    pub const EAST_ASIAN_TYPE: &str = "vectorcraft_east_asian_type";
    pub const MIDDLE_EASTERN_TYPE: &str = "vectorcraft_middle_eastern_type";
    pub const RUBY: &str = "vectorcraft_ruby";
    pub const TEXT_LAYOUT: &str = "vectorcraft_text_layout";
    pub const LISTS: &str = "vectorcraft_lists";
    pub const INLINE_ART: &str = "vectorcraft_inline_art";
    pub const GLYPH_ALTERNATE: &str = "vectorcraft_glyph_alternate";
    pub const FONT_HEIGHT: &str = "vectorcraft_font_height";
    pub const FILE_FONTS: &str = "vectorcraft_file_fonts";
    pub const CHAR_STROKE_STYLE: &str = "vectorcraft_char_stroke_style";
    pub const AREA_TYPE_OPTIONS: &str = "vectorcraft_area_type_options";
    pub const PATH_TYPE_OPTIONS: &str = "vectorcraft_path_type_options";
    pub const TEXT_WRAP: &str = "vectorcraft_text_wrap";
    pub const TYPE_PATH_PAINT: &str = "vectorcraft_type_path_paint";
    pub const IMAGE_PIXELS: &str = "vectorcraft_image_pixels";
    pub const IMAGE_COLORIZE: &str = "vectorcraft_image_colorize";
    pub const IMAGE_COLOR_MASK: &str = "vectorcraft_image_color_mask";
    pub const IMAGE_DISTORT: &str = "vectorcraft_image_distort";
    pub const IMAGE_PIXELATED: &str = "vectorcraft_image_pixelated";
    pub const CLIP_PAINT: &str = "vectorcraft_clip_paint";
    pub const CLIP_OVERLAP: &str = "vectorcraft_clip_overlap";
    pub const PERSPECTIVE: &str = "vectorcraft_perspective";
}

/// How a node is converted: with its own fallback where the core loses something, or for a
/// fallback, where losing anything fails the conversion.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Mode {
    Full,
    Core,
}

/// What a [`Writer`] holds before it writes nodes that it may drop ([`Writer::mark`]).
pub(super) struct Mark {
    images: usize,
    stored_image_bytes: usize,
    swatches: usize,
    /// The swatches of [`Writer::doc`].
    resource_swatches: usize,
    /// The room for symbol art ([`SymbolBudget::left`]).
    room: u64,
    stop_room: usize,
}

pub(super) struct Writer<'a> {
    pub(super) clip: &'a Clipboard,
    /// The objects' resources (swatches, symbols, patterns, images, brushes) as a document. Its swatches
    /// are those of the objects, those of the Normal styles that their text styles lie over, and then
    /// those of the placed files that fallbacks show the art of ([`adopt_swatches`]).
    pub(super) doc: Document,
    /// The objects' text styles, over the Normal ones they were copied with.
    pub(super) styles: TypeStyles,
    /// The payload, without the files of its images ([`Self::images`]) until all is written.
    pub(super) payload: Payload,
    /// The files of the payload's images. Their ids follow those of the profiles, the only files in
    /// [`Self::payload`] until then.
    pub(super) images: ImageFiles,
    next_id: u32,
    text_frames: HashMap<vectorcraft_doc::NodeId, (co::NodeId, co::StoryId)>,
    /// The bytes of [`Self::images`], or more than any limit once a file did not fit.
    stored_image_bytes: usize,
    offer_limit: usize,
    swatches: HashMap<String, Option<SwatchId>>,
    /// The profiles RGB and CMYK colours are given in; `None` for sRGB, or for objects from
    /// outside an open document.
    profiles: [Option<ProfileId>; 2],
    /// A session Object › Expand runs in for vector fallbacks, made on first use.
    session: Option<Session>,
    /// Is the node being written a clipping path or in one? Type there is written with its flat
    /// outlines, which the canvas clips to, and a node there with features the core can't carry has
    /// the region the canvas clips to as its fallback ([`Self::clip_fallback`]). The art a clip
    /// group clips is not in a clipping path, even when that clip group is one.
    pub(super) clipping: bool,
    /// The symbols whose art the node being written is in. An instance of one of them has no end to
    /// its art, so it is written as its fallback.
    showing: Vec<String>,
    /// The symbol art that the copy may still make. An instance that shows more is written as a PNG.
    pub(super) symbols: SymbolBudget,
    /// How many more stops the copy may add to match the document's gradient colors
    /// ([`Self::as_mixed`]). An object whose gradients need more gets a fallback.
    pub(super) stop_room: usize,
    /// The copy goes without this format because its fallbacks draw too much symbol art.
    left_out: bool,
    /// The requirements of the objects written without a fallback. The fallback of an object that holds
    /// them has to show what they lack, or the copy goes without this format.
    missing: Vec<&'static str>,
}

impl<'a> Writer<'a> {
    pub(super) fn new(clip: &'a Clipboard, offer_limit: usize) -> Self {
        let generator = Generator { app: "VectorCraft".into(), version: env!("CARGO_PKG_VERSION").into() };
        // Colors convert through [`Self::color_spaces`], not through the profiles assigned to it.
        let mut doc = clip.shown_document();
        doc.color_profiles = Default::default();
        // Without the swatches of a new document: a placed file's ink can have the name of one ("White").
        doc.swatches = clip.swatches.iter().chain(&clip.normal_type.swatches).cloned().collect::<Vec<_>>().into();
        doc.swatch_groups = Default::default();
        // Expanded fallbacks hold their effects as images: at most as fine as [`Self::rendered`]'s.
        doc.raster_effects_ppi = doc.raster_effects_ppi.min(FALLBACK_SCALE * 72.0);
        let mut w = Self {
            clip,
            doc,
            styles: text::type_styles(clip),
            payload: Payload::new(generator),
            images: ImageFiles::default(),
            next_id: 0,
            text_frames: HashMap::new(),
            stored_image_bytes: 0,
            offer_limit,
            swatches: HashMap::new(),
            profiles: [None, None],
            session: None,
            clipping: false,
            showing: Vec::new(),
            symbols: SymbolBudget::default(),
            stop_room: MAX_ADDED_STOPS,
            left_out: false,
            missing: Vec::new(),
        };
        if let Some([rgb, cmyk]) = &clip.source_profiles {
            w.profiles = [w.profile(rgb), w.profile(cmyk)];
        }
        w
    }

    /// The color spaces the payload's colors are in, which the art's colors convert through while
    /// it is written, whatever document is active then: the profiles the objects were copied with,
    /// and sRGB for RGB without a profile in the payload.
    pub(super) fn color_spaces(&self) -> Arc<cms::Cms> {
        let [rgb, cmyk] = self.clip.source_profiles.as_ref().map_or([None, None], |p| p.each_ref().map(|name| Some(name.as_str())));
        cms::for_document(rgb.filter(|_| self.profiles[0].is_some()).or(Some(cms::SRGB)), cmyk)
    }

    /// The clipboard's objects, or what a Copy says when it goes without this format.
    pub(super) fn payload(mut self) -> Result<Payload, &'static str> {
        let origin = self.clip.source_artboard.map_or(Point::ZERO, |r| r.origin());
        let to_page = Affine::translate(-origin.to_vec2());
        // Document ids are only unique within a process.
        self.payload.source = self
            .clip
            .source_doc
            .zip(super::super::process_tag())
            .map(|(uid, tag)| Source { document_uid: format!("{tag:016x}-{uid}"), page_id: String::new() });
        self.payload.page = self.clip.source_artboard.map(|r| r.size());
        let mut roots = Vec::new();
        let mut bounds: Option<Rect> = None;
        // As [`Self::doc`] holds them: the payload keeps no links of the variants of a symbol.
        let clip = self.clip.with_template_names();
        let mut masks = vectorcraft_doc::TransformedMasks::default();
        for n in &clip.nodes {
            let mut n = n.clone();
            if origin != Point::ZERO {
                n.transform_with(to_page, false, &mut masks);
            }
            if let Some(b) = n.geometric_bounds() {
                bounds = Some(bounds.map_or(b, |a| a.union(b)));
            }
            roots.extend(self.node(&n, false, Mode::Full, &mut Vec::new()));
            if self.over_offer_limit() {
                return Err(super::TOO_MUCH_FOR_OBJECTS);
            }
            if !self.missing.is_empty() {
                return Err(super::NO_FALLBACK_FOR_OBJECTS);
            }
        }
        self.join_text_threads(&mut roots);
        self.payload.bounds = bounds;
        self.payload.nodes = roots;
        for file in self.images.into_files() {
            self.payload.add_asset(file.mime, file.bytes);
        }
        Ok(self.payload)
    }

    /// What the writer holds now, for [`Self::drop_since`].
    pub(super) fn mark(&self) -> Mark {
        Mark {
            images: self.images.len(),
            stored_image_bytes: self.stored_image_bytes,
            swatches: self.payload.swatches.len(),
            resource_swatches: self.doc.swatches.len(),
            room: self.symbols.left(),
            stop_room: self.stop_room,
        }
    }

    /// Drop what the nodes written in [`Mode::Core`] since `mark` added to the payload, when the payload
    /// goes without those nodes: the images and swatches that no node had before, with the swatches that
    /// their placed files brought to [`Self::doc`]. The room for symbol
    /// art is given back too, and counts with the fallbacks ([`SymbolBudget::give_back`]). Nodes of the
    /// core kinds add no stories, fonts or text styles. Their ids are not used again.
    pub(super) fn drop_since(&mut self, mark: Mark) {
        self.images.truncate(mark.images);
        self.stored_image_bytes = mark.stored_image_bytes;
        for swatch in self.payload.swatches.drain(mark.swatches..) {
            self.swatches.remove(&swatch.name);
        }
        if self.doc.swatches.len() > mark.resource_swatches {
            for swatch in self.doc.swatches.drain(mark.resource_swatches..) {
                self.doc.tint_sources.remove(&swatch.name);
            }
        }
        self.symbols.give_back(mark.room);
        self.stop_room = mark.stop_room;
    }

    fn over_offer_limit(&self) -> bool {
        self.left_out || self.stored_image_bytes > self.offer_limit
    }

    /// Count a fallback of `n` ([`SymbolBudget::fallback`]), a PNG when `drawn`. Without room for it
    /// the format is left out of the copy, as it is with too many image bytes.
    fn count_fallback(&mut self, n: &Node, drawn: bool) -> Option<()> {
        let inside = !self.showing.is_empty();
        self.left_out |= self.symbols.fallback(&self.doc, n, drawn, inside).is_err();
        (!self.left_out).then_some(())
    }

    /// PNG and JPEG members are stored verbatim in the bundle. Count their bytes only when
    /// [`Self::images`] adds a new file, since equal images are stored once.
    fn store_image(&mut self, mime: String, bytes: Vec<u8>) -> Option<co::AssetId> {
        let len = bytes.len();
        if self.over_offer_limit() || len > self.offer_limit {
            self.stored_image_bytes = usize::MAX;
            return None;
        }
        let (at, new) = self.images.add(mime, bytes);
        if new {
            self.stored_image_bytes = self.stored_image_bytes.saturating_add(len);
        }
        let id = u32::try_from(self.payload.assets.len().saturating_add(at)).ok()?;
        (!self.over_offer_limit()).then_some(co::AssetId(id))
    }

    fn join_text_threads(&mut self, roots: &mut [co::Node]) {
        if self.clip.text_threads.is_empty() {
            return;
        }
        let mut supported = std::collections::HashSet::new();
        editable_text_nodes(roots, &mut supported);
        let mut joined = HashMap::new();
        for thread in &self.clip.text_threads {
            if thread.len() < 2 {
                continue;
            }
            let Some(frames) = thread.iter().map(|id| self.text_frames.get(id).copied()).collect::<Option<Vec<_>>>() else { continue };
            if frames.iter().any(|(id, _)| !supported.contains(id)) {
                continue;
            }
            let Some(story) = text::thread_story(self, thread) else { continue };
            let first = frames[0].1;
            self.payload.stories[first.0 as usize] = co::Story { frames: frames.iter().map(|(id, _)| *id).collect(), ..story };
            for (_, old) in frames.into_iter().skip(1) {
                joined.insert(old, first);
            }
        }
        if joined.is_empty() {
            return;
        }
        let mut ids = Vec::new();
        let mut stories = Vec::new();
        for (index, story) in std::mem::take(&mut self.payload.stories).into_iter().enumerate() {
            let old = co::StoryId(index as u32);
            ids.push(co::StoryId(stories.len() as u32));
            if !joined.contains_key(&old) {
                stories.push(story);
            }
        }
        self.payload.stories = stories;
        remap_stories(roots, &joined, &ids);
    }

    pub(super) fn id(&mut self) -> CoId {
        self.next_id += 1;
        CoId(self.next_id)
    }

    /// `n` as a node. Returns `None` for guides or when the copy has run out of room. In
    /// [`Mode::Full`] a node with a fallback lists its requirements and those of the members that have
    /// none. The requirements of a node that draws something and has no fallback pass to the enclosing
    /// node.
    /// In [`Mode::Core`] features the core can't carry go to `lost`.
    pub(super) fn node(&mut self, n: &Node, knockout: bool, mode: Mode, lost: &mut Vec<&'static str>) -> Option<co::Node> {
        if self.over_offer_limit() {
            return None;
        }
        // Type in a clipping path is written, fallback included, without its perspective.
        let flat;
        let n = if self.clipping && matches!(n.kind, NodeKind::Text(_)) && n.extras().perspective.is_some() {
            let mut c = n.clone();
            c.extras_mut().perspective = None;
            flat = c;
            &flat
        } else {
            n
        };
        let mut own = Vec::new();
        let outer = std::mem::take(&mut self.missing);
        let kind = self.kind(n, knockout, mode, &mut own);
        let inner = std::mem::replace(&mut self.missing, outer);
        let Some(kind) = kind else {
            self.missing.extend(inner);
            return None;
        };
        let mut node = co::Node::new(self.id(), kind);
        node.name = n.name.clone().unwrap_or_default();
        node.visible = n.visible;
        node.locked = n.locked;
        node.opacity = f64::from(n.opacity);
        node.blend = blend(n.blend);
        match (&n.kind, &node.kind) {
            (NodeKind::Image(img), CoKind::Image(asset)) => node.transform = Some(img.xf * asset_scale(img, asset)),
            (NodeKind::Text(t), CoKind::Text(text)) => {
                node.transform = Some(t.xf);
                if let Some(story) = self.payload.stories.get_mut(text.story.0 as usize) {
                    story.frames.push(node.id);
                }
            }
            _ => {}
        }
        if n.extras().mask.as_ref().is_some_and(|m| !m.disabled) {
            own.push(needs::OPACITY_MASK);
        }
        if n.appearance.effects.iter().any(|e| e.visible) {
            own.push(needs::EFFECTS);
        }
        if n.has_end_arrow_before_last() {
            own.push(needs::ARROWHEAD_SUBPATH);
        }
        let text = matches!(node.kind, CoKind::Text(_));
        let missing_inner = mode == Mode::Full && !inner.is_empty() && (n.clips() || !own.is_empty());
        if missing_inner {
            own.extend(inner);
        } else {
            self.missing.extend(inner);
        }
        own.sort_unstable();
        own.dedup();
        // A reader may fall back an entire story if any frame needs an unsupported feature.
        if matches!(mode, Mode::Full)
            && own.is_empty()
            && !self.clip.text_threads.is_empty()
            && let CoKind::Text(text) = &node.kind
        {
            self.text_frames.insert(n.id, (node.id, text.story));
        }
        match mode {
            Mode::Core => lost.append(&mut own),
            Mode::Full if self.clipping && !own.is_empty() => {
                node.fallback = self.clip_fallback(n, node.transform);
            }
            // Type and symbol instances on a perspective plane show as they are drawn there.
            Mode::Full if n.projection().is_some() && (text || !own.is_empty()) => {
                node.fallback = self.on_plane_fallback(n, node.transform, &own);
            }
            // Every text node carries its look for readers without editable text.
            Mode::Full if text => {
                node.fallback = own_space(n, node.transform).and_then(|(local, unit)| text::fallback(self, &local, &own, unit));
            }
            Mode::Full if !own.is_empty() => {
                node.fallback = own_space(n, node.transform).and_then(|(local, unit)| self.fallback(&local, unit));
            }
            Mode::Full => {}
        }
        if node.fallback.is_some() {
            node.requires = own.into_iter().map(String::from).collect();
        } else if mode == Mode::Full && !own.is_empty() && !self.clipping && !self.over_offer_limit() {
            // The format has no requirements without a fallback, so nothing in it would say what the
            // node lacks. A group's own fills and strokes show only on members they can paint.
            let shows = missing_inner || own.iter().any(|f| *f != needs::CONTAINER_PAINT) || may_paint(n);
            if shows && self.draws(&unshown(n)) {
                self.missing.extend(own);
            }
        }
        Some(node)
    }

    fn kind(&mut self, n: &Node, knockout: bool, mode: Mode, own: &mut Vec<&'static str>) -> Option<CoKind> {
        let bounds = n.geometric_bounds();
        Some(match &n.kind {
            // The many pieces of a warped image share one fallback.
            NodeKind::Group { .. } if !self.clipping && is_warped_image(n) => {
                own.push(needs::IMAGE_DISTORT);
                CoKind::Group(Group::default())
            }
            // A compound shape clips to the area its members make.
            NodeKind::Group { .. } if self.clipping && n.is_compound_shape() => {
                let (outline, rule) = effects::clip_outline(n).unwrap_or_default();
                let subpaths = SubPath::from_geom(&PathData::from_bezpath(&outline));
                CoKind::Path(co::Path { subpaths, fill_rule: rule.into(), fills: Vec::new(), strokes: Vec::new() })
            }
            NodeKind::Layer { children, clip, .. } | NodeKind::Group { children, clip } => {
                let knockout = n.knockout == Knockout::On || (knockout && n.knockout == Knockout::Neutral);
                if n.appearance.items.iter().any(effects::paints) {
                    own.push(needs::CONTAINER_PAINT);
                }
                // It draws the area its members make, not the members.
                if n.is_compound_shape() {
                    own.push(needs::LIVE_OBJECT);
                    return Some(CoKind::Group(Group::default()));
                }
                CoKind::Group(self.group(children, *clip, n.isolate, knockout, mode, own))
            }
            NodeKind::Path { guide: true, .. } | NodeKind::RulerGuide { .. } => return None,
            NodeKind::Path { path, rule, .. } => {
                let (fills, strokes) = self.appearance(&n.appearance, bounds, own);
                CoKind::Path(co::Path { subpaths: SubPath::from_geom(path), fill_rule: (*rule).into(), fills, strokes })
            }
            NodeKind::Compound { children, rule } => {
                // It clips by its paths as their own effects reshape them.
                if self.clipping && children.iter().any(|c| c.appearance.effects.iter().any(|e| e.visible)) {
                    own.push(needs::EFFECTS);
                }
                let subpaths = children
                    .iter()
                    .filter_map(|c| match &c.kind {
                        NodeKind::Path { path, guide: false, .. } => Some(SubPath::from_geom(path)),
                        _ => None,
                    })
                    .flatten()
                    .collect();
                let (fills, strokes) = self.appearance(&n.appearance, bounds, own);
                CoKind::Path(co::Path { subpaths, fill_rule: (*rule).into(), fills, strokes })
            }
            NodeKind::Image(img) => {
                if n.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none()) {
                    own.push(needs::CONTAINER_PAINT);
                }
                let e = n.extras();
                for (on, name) in [
                    (e.colorize.is_some(), needs::IMAGE_COLORIZE),
                    (e.color_mask.is_some(), needs::IMAGE_COLOR_MASK),
                    (e.image_quad.is_some(), needs::IMAGE_DISTORT),
                    (e.pixelated, needs::IMAGE_PIXELATED),
                ] {
                    if on {
                        own.push(name);
                    }
                }
                // [`Self::doc`] has the color mode of the document the objects were copied from.
                let embedded = vectorcraft_render::shows_embedded_profile(&self.doc, n);
                match self.image(img, embedded) {
                    Some(kind) => kind,
                    None => {
                        own.push(needs::IMAGE_PIXELS);
                        CoKind::Group(Group::default())
                    }
                }
            }
            NodeKind::Text(t) => return text::to_objects(self, n, t, mode, own),
            NodeKind::SymbolInstance { symbol, .. } => {
                if self.showing.contains(symbol) {
                    own.push(needs::LIVE_OBJECT);
                    return Some(CoKind::Group(Group::default()));
                }
                // Other apps have no symbols: the instance is the art it shows, on its perspective
                // plane when it has one.
                let projected = n.projection().is_some();
                let mut shown = shown_art(&mut self.symbols, &self.doc, n, projected);
                if projected && matches!(shown, Ok(None)) {
                    own.push(needs::PERSPECTIVE);
                    shown = shown_art(&mut self.symbols, &self.doc, n, false);
                }
                let art = match shown {
                    Ok(Some(art)) => art,
                    Ok(None) => return Some(CoKind::Group(Group::default())),
                    Err(NoRoom) => {
                        own.push(needs::LIVE_OBJECT);
                        return Some(CoKind::Group(Group::default()));
                    }
                };
                self.showing.push(symbol.clone());
                let node = self.node(&art, knockout, mode, own);
                self.showing.pop();
                return Some(CoKind::Group(Group { children: vec![node?], ..Group::default() }));
            }
            NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Mesh(_)
            | NodeKind::Repeat(_)
            | NodeKind::PlacedDocument(_)
            | NodeKind::Intertwine { .. } => {
                own.push(needs::LIVE_OBJECT);
                CoKind::Group(Group::default())
            }
        })
    }

    fn group(&mut self, children: &[Arc<Node>], clip: bool, isolate: bool, knockout: bool, mode: Mode, own: &mut Vec<&'static str>) -> Group {
        // A clip group whose clipping path draws nothing on the page clips nothing away.
        let split = vectorcraft_doc::split_clipping_path(children)
            .filter(|(c, _)| clip && !matches!(c.kind, NodeKind::Path { guide: true, .. } | NodeKind::RulerGuide { .. }));
        let clip_path = split.as_ref().map(|(c, _)| *c);
        // The format keeps the clipping path first, under the art it clips.
        let members: Vec<&Arc<Node>> = match split {
            Some((path, clipped)) => std::iter::once(path).chain(clipped).collect(),
            None => children.iter().collect(),
        };
        let mut out = Vec::new();
        for (i, c) in members.into_iter().enumerate() {
            let mut lost = Vec::new();
            let around = self.clipping;
            if clip_path.is_some() {
                self.clipping = i == 0;
            }
            out.extend(self.node(c, knockout, mode, &mut lost));
            self.clipping = around;
            own.extend(lost);
        }
        if let Some(c) = clip_path {
            // The core never draws the clipping path, and clips to the union of a group's members.
            let paint = c.clip_paint();
            if paint.background.is_some() || paint.fill.is_some() || paint.stroke.is_some() {
                own.push(needs::CLIP_PAINT);
            }
            if c.holds_clip_overlap() {
                own.push(needs::CLIP_OVERLAP);
            }
        }
        let clip = clip_path.is_some();
        Group { children: out, clip: if clip { ClipMode::Outline } else { ClipMode::None }, isolate, knockout }
    }

    /// The image's pixels as an asset: PNG and JPEG as stored, with the type that the bytes have when
    /// the image is labeled as the other one, other encodings as PNG, and a linked
    /// image whose file can't be read as its preview. The image's size is the asset's.
    /// `embedded` as in [`repng`].
    fn image(&mut self, img: &vectorcraft_doc::ImageObject, embedded: bool) -> Option<CoKind> {
        let blob = img.pixels.clone().or_else(|| self.doc.images.get(&img.key).map(|b| Arc::new(b.clone())))?;
        let stored = match (blob.mime.as_str(), &blob.proxy) {
            (_, Some(proxy)) if blob.bytes.is_empty() => Some(proxy.as_slice()),
            ("image/png" | "image/jpeg", _) => Some(blob.bytes.as_slice()),
            _ => None,
        }
        .and_then(|bytes| match image::guess_format(bytes) {
            Ok(image::ImageFormat::Png) => Some(("image/png", bytes)),
            Ok(image::ImageFormat::Jpeg) => Some(("image/jpeg", bytes)),
            _ => None,
        });
        let dimensions = |bytes: &[u8]| vectorcraft_doc::cmyk::image_reader(bytes)?.into_dimensions().ok();
        let (mime, bytes, (w, h)) = if let Some((mime, bytes)) = stored {
            let size = dimensions(bytes)?;
            if bytes.len() > self.offer_limit {
                self.stored_image_bytes = usize::MAX;
                return None;
            }
            (mime.to_string(), bytes.to_vec(), size)
        } else {
            let bytes = repng(&blob, embedded)?;
            let size = dimensions(&bytes)?;
            ("image/png".to_string(), bytes, size)
        };
        let asset = self.store_image(mime, bytes)?;
        let mut image = co::Image::new(asset, w, h);
        image.link = img.link.as_ref().map(|l| ImageLink { uri: file_uri(&l.path) });
        Some(CoKind::Image(image))
    }

    /// The fills and strokes of `a`, in its order where the core can keep it (fills below
    /// strokes). Gradients fitted to the object get the place VectorCraft draws them at.
    pub(super) fn appearance(&mut self, a: &Appearance, bounds: Option<Rect>, own: &mut Vec<&'static str>) -> (Vec<CoPaint>, Vec<Stroke>) {
        let pinned;
        let a = match bounds {
            Some(b) if a.has_unplaced_gradient() => {
                let mut p = a.clone();
                p.pin_gradients(b);
                pinned = p;
                &pinned
            }
            _ => a,
        };
        let (mut fills, mut strokes) = (Vec::new(), Vec::new());
        for item in a.items.iter().filter(|i| i.visible() && !i.paint().is_none()) {
            if item.blend() != BlendMode::Normal {
                own.push(needs::PAINT_BLEND);
            }
            if item.effects().iter().any(|e| e.visible) {
                own.push(needs::EFFECTS);
            }
            match item {
                AppearanceItem::Fill(f) => {
                    if !strokes.is_empty() {
                        own.push(needs::PAINT_ORDER);
                    }
                    fills.push(self.paint(&f.paint, f.opacity, bounds, own));
                }
                AppearanceItem::Stroke(s) => strokes.push(self.stroke(s, bounds, own)),
            }
        }
        (fills, strokes)
    }

    fn stroke(&mut self, s: &StrokeLayer, bounds: Option<Rect>, own: &mut Vec<&'static str>) -> Stroke {
        if s.brush.is_some() {
            own.push(needs::BRUSH);
        }
        if s.profile.is_some() {
            own.push(needs::WIDTH_PROFILE);
        }
        if matches!(s.paint, Paint::Gradient(_)) && s.gradient_mode != StrokeGradientMode::Within {
            own.push(needs::STROKE_GRADIENT);
        }
        let mut st = Stroke::new(self.paint(&s.paint, s.opacity, bounds, own), s.width);
        st.cap = match s.cap {
            LineCap::Butt => Cap::Butt,
            LineCap::Round => Cap::Round,
            LineCap::Square => Cap::Square,
        };
        st.join = match s.join {
            LineJoin::Miter => Join::Miter,
            LineJoin::Round => Join::Round,
            LineJoin::Bevel => Join::Bevel,
        };
        st.miter = s.miter_limit;
        st.align = match s.align {
            StrokeAlign::Center => Align::Centre,
            StrokeAlign::Inside => Align::Inside,
            StrokeAlign::Outside => Align::Outside,
        };
        if let Some(d) = s.dash.as_ref().filter(|d| d.is_dashed()) {
            st.dash = d.pattern.clone();
            st.dash_offset = d.offset;
            if d.align_corners {
                own.push(needs::DASH_CORNERS);
            }
        }
        let mut head = |a: &Option<vectorcraft_doc::appearance::Arrowhead>, scale: f64| {
            let a = a.as_ref()?;
            let Some(shape) = arrowhead(a) else {
                own.push(needs::ARROWHEAD_SHAPE);
                return None;
            };
            Some(Arrowhead { shape, scale: scale / 100.0 * ARROWHEAD_WIDTHS })
        };
        st.arrowheads = Arrowheads { start: head(&s.start_arrow, s.arrow_scale.0), end: head(&s.end_arrow, s.arrow_scale.1) };
        if (s.start_arrow.is_some() || s.end_arrow.is_some()) && s.arrow_align == vectorcraft_doc::appearance::ArrowAlign::Tip {
            own.push(needs::ARROWHEAD_TIP);
        }
        st
    }

    /// `p` painted at `opacity` (a fill's or stroke's, which the paint's own opacity carries).
    pub(super) fn paint(&mut self, p: &Paint, opacity: f32, bounds: Option<Rect>, own: &mut Vec<&'static str>) -> CoPaint {
        let opacity = f64::from(opacity);
        match p {
            Paint::None => CoPaint::None,
            Paint::Solid { color, swatch, tint } => {
                let linked = swatch.as_deref().and_then(|s| self.swatch(s));
                let entry = linked.and_then(|id| self.payload.swatches.get(usize::try_from(id.0).ok()?));
                let spot = entry.filter(|w| w.spot).map(|w| w.name.clone());
                let mut colour = self.colour(color);
                colour.spot = spot;
                CoPaint::Solid(Solid { colour, opacity, swatch: linked, tint: linked.map(|_| f64::from(*tint)) })
            }
            Paint::Gradient(g) => self.gradient(g, opacity, bounds, own),
            Paint::Pattern { .. } => {
                own.push(needs::PATTERN);
                CoPaint::None
            }
        }
    }

    fn gradient(&mut self, g: &GradientPaint, opacity: f64, bounds: Option<Rect>, own: &mut Vec<&'static str>) -> CoPaint {
        let gr = &g.gradient;
        let shape = match gr.kind {
            GradientKind::Linear => GradientShape::Linear,
            GradientKind::Radial => GradientShape::Radial,
            GradientKind::Freeform => {
                own.push(needs::FREEFORM_GRADIENT);
                return CoPaint::None;
            }
            // Its colours follow the distance from the outline, which no gradient shape of the
            // format draws: the fallback carries it.
            GradientKind::Contour => {
                own.push(needs::CONTOUR_GRADIENT);
                return CoPaint::None;
            }
            GradientKind::Conic => {
                own.push(needs::CONIC_GRADIENT);
                GradientShape::Linear
            }
            GradientKind::Diamond => {
                own.push(needs::DIAMOND_GRADIENT);
                GradientShape::Radial
            }
        };
        let mixed = self.as_mixed(gr);
        if let Some(mixed) = &mixed {
            let Some(room) = self.stop_room.checked_sub(mixed.stops.len().saturating_sub(gr.stops.len())) else {
                own.push(needs::GRADIENT_METHOD);
                return CoPaint::None;
            };
            self.stop_room = room;
        }
        let gr = mixed.as_ref().unwrap_or(gr);
        if !gr.spread.is_pad() {
            own.push(needs::GRADIENT_SPREAD);
        }
        if !gr.method.is_classic() {
            own.push(needs::GRADIENT_METHOD);
        }
        if !gr.painted_midpoints().is_straight() {
            own.push(needs::GRADIENT_MIDPOINTS);
        }
        // Stops of different models mix in display RGB.
        let model = one_model(gr).unwrap_or(cms::Model::Rgb);
        let stops = gr
            .stops
            .iter()
            .map(|s| Stop {
                offset: f64::from(s.offset),
                colour: self.colour(&s.color.in_model_separated(model)),
                opacity: f64::from(s.opacity) * opacity,
                midpoint: f64::from(s.midpoint),
            })
            .collect();
        let geom = g.resolve(bounds.unwrap_or_default());
        let mut out = co::Gradient { shape, stops, start: geom.start, end: geom.end, focal: geom.focal, ..co::Gradient::default() };
        // A radial's extent is an ellipse: its circle squashed across the vector.
        if shape == GradientShape::Radial && (geom.aspect - 1.0).abs() > 1e-9 {
            let squash = geom.radial_squash();
            out.transform = Some(squash);
            out.focal = geom.focal.map(|f| squash.inverse() * f);
        }
        out.swatch = g.swatch.as_deref().and_then(|s| self.swatch(s));
        CoPaint::Gradient(out)
    }

    /// `g` with stops that the format mixes as the canvas mixes `g`, which has no inks and one color
    /// space for all stops: two spot inks side by side are printed over each other
    /// ([`SpotInks::mixed`]), and in a CMYK document stops of different models are separated into inks
    /// ([`Gradient::in_inks`]). `None` when `g` stays as it is.
    fn as_mixed(&self, g: &Gradient) -> Option<Gradient> {
        let cmyk = self.doc.color_mode == ColorMode::Cmyk;
        let held = |name: &str| self.doc.swatches.iter().find(|s| s.name == name);
        let ink = |name: &str| held(name).and_then(inks::swatch_ink).map(|c| self.doc.linked_color(c, true));
        let mixed = if g.mixes_inks() { SpotInks::among(g, cmyk, ink).and_then(|inks| inks.mixed(g)) } else { None };
        let shown = mixed.as_ref().unwrap_or(g);
        let separated = if cmyk && one_model(shown).is_none() { shown.in_inks(Color::inks) } else { None };
        separated.or(mixed)
    }

    fn colour(&self, c: &Color) -> Colour {
        let (space, components, profile) = match *c {
            Color::Rgb { r, g, b } => (ColourSpace::Rgb, vec![r, g, b], self.profiles[0]),
            Color::Cmyk { c, m, y, k } => (ColourSpace::Cmyk, vec![c, m, y, k], self.profiles[1]),
            // VectorCraft's gray is ink (0 white); the format's is lightness (0 black).
            Color::Gray { k } => (ColourSpace::Gray, vec![1.0 - k], None),
            Color::Lab { l, a, b } => (ColourSpace::Lab, vec![l, a, b], None),
        };
        Colour { space, components: components.into_iter().map(f64::from).collect(), profile, spot: None }
    }

    /// The swatch table's entry for the swatch `name` of [`Self::doc`], added on first use; `None`
    /// for a swatch it doesn't have (the built-in [Registration]), and for one whose gradient has no
    /// room for its stops: the paints that use it are written without the link.
    fn swatch(&mut self, name: &str) -> Option<SwatchId> {
        if let Some(id) = self.swatches.get(name) {
            return *id;
        }
        let Some(sw) = self.doc.swatches.iter().find(|s| s.name == name).cloned() else {
            self.swatches.insert(name.to_string(), None);
            return None;
        };
        let id = SwatchId(u32::try_from(self.payload.swatches.len()).unwrap_or(u32::MAX));
        // Placed first, so a tint swatch's link back to its base finds it.
        self.swatches.insert(name.to_string(), Some(id));
        self.payload.swatches.push(co::Swatch { name: sw.name.clone(), global: sw.global, spot: sw.spot, ..co::Swatch::default() });
        // A swatch's paint has no place on the page; what it can't carry its users' fallbacks show.
        let mut lost = Vec::new();
        let mut paint = self.paint(&sw.paint, 1.0, None, &mut lost);
        // Without room for its stops, [`Self::gradient`] gives no paint and adds no other swatch.
        if matches!(paint, CoPaint::None) && lost.contains(&needs::GRADIENT_METHOD) {
            self.payload.swatches.pop();
            self.swatches.remove(name);
            return None;
        }
        if let CoPaint::Solid(s) = &mut paint {
            if sw.spot {
                s.colour.spot = Some(sw.name.clone());
            }
            if s.swatch == Some(id) {
                s.swatch = None;
                s.tint = None;
            }
        }
        if let Some(entry) = usize::try_from(id.0).ok().and_then(|i| self.payload.swatches.get_mut(i)) {
            entry.paint = paint;
        }
        Some(id)
    }

    /// The profile table's entry for colour profile `name`; `None` for sRGB, which RGB without
    /// a profile is, and for a profile the colour settings no longer have.
    fn profile(&mut self, name: &str) -> Option<ProfileId> {
        if name == cms::SRGB || name == cms::GRAY {
            return None;
        }
        let bytes = cms::icc_bytes(name).ok()?;
        let id = ProfileId(u32::try_from(self.payload.profiles.len()).ok()?);
        let asset = Some(self.payload.add_asset("application/vnd.iccprofile", bytes.to_vec()));
        self.payload.profiles.push(Profile { name: name.to_string(), icc_hash: icc_hash(&bytes), bytes: asset });
        Some(id)
    }

    /// The fallback of `n`, drawn without its own opacity, blending and visibility, which the
    /// node keeps: the objects Object › Expand makes of it when the core carries them, with an image
    /// of each distorted image as drawn ([`Self::draw_distorted_images`]), else a PNG. `unit`: the
    /// points one unit of `n`'s space covers on the page.
    pub(super) fn fallback(&mut self, n: &Node, unit: f64) -> Option<Fallback> {
        if self.over_offer_limit() {
            return None;
        }
        let plain = unshown(n);
        let mark = self.mark();
        if let Some((mut expanded, clip)) = self.expanded(&plain)
            && self.draw_distorted_images(&mut expanded, unit, clip.as_ref()).is_some()
        {
            let mut lost = Vec::new();
            let nodes: Vec<co::Node> = expanded.iter().filter_map(|e| self.node(e, false, Mode::Core, &mut lost)).collect();
            if lost.is_empty() && !nodes.is_empty() {
                return Some(Fallback::Nodes(nodes));
            }
        }
        self.drop_since(mark);
        self.rendered(plain, unit)
    }

    /// The fallback of `n`, a clipping path or an object in one, in the space `transform` (the
    /// node's) places it in: the region the canvas clips to, as a path without paint. Object ›
    /// Expand and a PNG hold what `n` paints instead, which is usually nothing. The path is empty
    /// when `n` clips to nothing, so the art it clips stays hidden. `None` when `transform`
    /// collapses the node.
    fn clip_fallback(&mut self, n: &Node, transform: Option<Affine>) -> Option<Fallback> {
        let to_local = match transform {
            Some(xf) if invertible(xf) => xf.inverse(),
            Some(_) => return None,
            None => Affine::IDENTITY,
        };
        let (outline, rule) = vectorcraft_render::effects::clip_outline(n).unwrap_or_default();
        let subpaths = SubPath::from_geom(&PathData::from_bezpath(&outline).transformed(to_local));
        let path = co::Path { subpaths, fill_rule: rule.into(), fills: Vec::new(), strokes: Vec::new() };
        Some(Fallback::Nodes(vec![co::Node::new(self.id(), CoKind::Path(path))]))
    }

    /// The fallback of type or a symbol instance `n` on a perspective plane, in the space
    /// `transform` (the node's) places it in: the members of the outlines or art drawn on the plane
    /// ([`on_plane`]) when `n` has no effects or opacity mask of its own (`own`), the projected
    /// art is complete, and the core carries every member as it is, with an image of each distorted
    /// image as drawn ([`Self::draw_distorted_images`]). Otherwise use a PNG of `n` as drawn, or, when
    /// the PNG cannot be made, what Object › Expand makes of the node.
    fn on_plane_fallback(&mut self, n: &Node, transform: Option<Affine>, own: &[&'static str]) -> Option<Fallback> {
        let to_local = match transform {
            Some(xf) if invertible(xf) => xf.inverse(),
            Some(_) => return None,
            None => Affine::IDENTITY,
        };
        let plain = !own.iter().any(|f| [needs::EFFECTS, needs::OPACITY_MASK].contains(f));
        // A symbol instance left in the art (a missing symbol, or one that holds an instance of
        // itself) was not drawn on the plane.
        let unresolved = |art: &Node| {
            let mut found = false;
            art.walk(&mut |c| found |= matches!(c.kind, NodeKind::SymbolInstance { .. }));
            found
        };
        let mark = self.mark();
        if let Some(mut drawn) = plain.then(|| self.on_plane(n)).flatten().filter(|d| !unresolved(d))
            && self.draw_distorted_images(std::slice::from_mut(&mut drawn), 1.0, None).is_some()
            && let Some((local, _)) = own_space(&drawn, transform)
        {
            let mut lost = Vec::new();
            let nodes: Vec<co::Node> = local.children().into_iter().flatten().filter_map(|c| self.node(c, false, Mode::Core, &mut lost)).collect();
            if lost.is_empty() && !nodes.is_empty() {
                return Some(Fallback::Nodes(nodes));
            }
        }
        self.drop_since(mark);
        // Drawn on the page, then placed in the node's space.
        match self.rendered(unshown(n), 1.0) {
            Some(Fallback::Image { asset, transform }) => Some(Fallback::Image { asset, transform: to_local * transform }),
            Some(other) => Some(other),
            None if matches!(n.kind, NodeKind::Text(_)) => own_space(n, transform).and_then(|(local, unit)| text::fallback(self, &local, own, unit)),
            None => own_space(n, transform).and_then(|(local, unit)| self.fallback(&local, unit)),
        }
    }

    /// Type or a symbol instance `n` drawn on its perspective plane ([`on_plane`]); `None` also when
    /// the copy has no room for the symbol art in it.
    pub(super) fn on_plane(&mut self, n: &Node) -> Option<Node> {
        n.projection()?;
        if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
            return self.symbols.instance(&self.doc, n, || on_plane(&self.doc, n)).ok()?;
        }
        self.symbols.graphics(&self.doc, n, || on_plane(&self.doc, n)).ok()?
    }

    /// `n` as Object › Expand leaves it (symbols, blends, repeats, effects, strokes and type
    /// expanded); `None` when it can't expand, or when the copy has no room for the symbol art in it.
    /// The fills and strokes that groups have of their own, which Expand keeps in an object without
    /// effects, are art among their members ([`paint_groups`]), also in the art that Expand takes out of
    /// symbol instances, blends, repeats and placed documents ([`expand_painting`]). The symbol
    /// instances that Expand leaves are the art they show ([`draw_instances`]). The images of an object
    /// that holds a distorted one retain their pixels. When there are distorted images, the returned
    /// clipboard supplies the resources of the document Expand ran in. [`Self::doc`] gets the swatches
    /// of the placed files that the art links to ([`adopt_swatches`]).
    fn expanded(&mut self, n: &Node) -> Option<(Vec<Node>, Option<Clipboard>)> {
        self.count_fallback(n, false)?;
        let shows = self.symbols.room_for(&self.doc, n).ok()? > 0;
        let placed = holds_placed_document(n);
        let mut doc = self.doc.clone();
        let mut layer = Node::layer(id_above(std::slice::from_ref(n), 0), "Fallback", vectorcraft_doc::LayerColor::Preset(0));
        layer.children_mut()?.push(Arc::new(n.clone()));
        doc.layers = vec![Arc::new(layer)];
        doc.fix_next_id();
        // Before Expand: a group's own fills paint the paths of its members, not the outlines of their
        // strokes or the art of symbol instances, which Expand puts in their place. The groups that
        // Expand takes out of symbols, blends, repeats and placed documents get the same (`paint`).
        let room = self.symbols.left();
        let mut n = n.clone();
        let painted = paint_groups(&mut n, &doc, &mut self.symbols);
        // Outside symbol art, only what Expand adds to `n` counts.
        let own = if self.showing.is_empty() { weight(&self.doc, &n) } else { room.saturating_sub(self.symbols.left()) };
        if painted {
            // The art has the ids of its groups.
            effects::fresh_ids(&mut doc, &mut n, &mut std::collections::HashSet::new());
            let layer = Arc::make_mut(doc.layers.first_mut()?);
            *layer.children_mut()?.first_mut()? = Arc::new(n.clone());
        }
        let s = self.session.get_or_insert_with(Session::new);
        let index = s.add_document(doc, None);
        let out = (|| {
            s.execute("select.set", &json!({ "ids": [n.id.0] })).ok()?;
            let mut made = 0_u64;
            let mut paint = |doc: &mut Document, id: vectorcraft_doc::NodeId| {
                let left = self.symbols.left();
                let out = paint_groups_in(doc, id, &mut self.symbols);
                made = made.saturating_add(left.saturating_sub(self.symbols.left()));
                out
            };
            match s.execute_with("object.expand", &json!({ "fill": false }), |s, _, p| expand_painting(s, p, &mut paint)) {
                Ok(_) => {}
                // The fills and strokes of groups were all there was to expand.
                Err(EngineError::Other(message)) if painted && message == NOTHING_TO_EXPAND => {}
                Err(_) => return None,
            }
            let st = s.doc().ok()?;
            let mut nodes: Vec<Node> = st.doc.layers.first()?.children()?.iter().map(|c| (**c).clone()).collect();
            // `shows` also covers placed documents in the art of symbol instances.
            if shows || placed || !self.showing.is_empty() {
                // The instances that Expand leaves count when their art is made.
                let objects = nodes.iter().fold(0_u64, |sum, n| sum.saturating_add(weight(&st.doc, n)));
                self.symbols.spend(objects.saturating_sub(own).saturating_sub(made)).ok()?;
            }
            // Expand adds the symbols of a placed document, and another one can have others by the
            // same names.
            if st.doc.symbols.len() != self.doc.symbols.len() {
                self.symbols.forget_symbols();
            }
            let mut distorted = false;
            for n in &mut nodes {
                if holds_instance(n) {
                    draw_instances(n, &st.doc, &mut Vec::new(), &mut self.symbols).ok()?;
                }
                if mixes_inks(n) {
                    mix_inks(n, &st.doc, &mut self.stop_room)?;
                }
                if distorted_images(n) > 0 {
                    distorted = true;
                    hold_pixels(n, &st.doc);
                }
            }
            let clip = distorted.then(|| {
                let mut clip = self.clip.with_document(&st.doc);
                clip.nodes.clear();
                clip.images = st.doc.images.clone();
                clip.symbol_options = clip.symbols.iter().map(|s| (s.name.clone(), SymbolOptions::of(&st.doc, &s.name))).collect();
                clip.symbol_variants.extend(st.doc.symbol_variants());
                clip
            });
            adopt_swatches(&mut self.doc, &st.doc, &mut self.swatches);
            Some((nodes, clip))
        })();
        if s.doc().is_ok_and(|st| st.doc.symbols.len() != self.doc.symbols.len()) {
            self.symbols.forget_symbols();
        }
        s.close_document(index);
        out
    }

    /// A PNG of `n` as its fallback, at up to [`FALLBACK_SCALE`] pixels a point on the page
    /// (`unit`: the points one unit of `n`'s space covers), or at [`MIN_FALLBACK_SCALE`] where that is
    /// finer. It covers all the node draws, its brush art and the reach of its effects included.
    /// `None` when that is too large for a PNG.
    fn rendered(&mut self, n: Node, unit: f64) -> Option<Fallback> {
        if self.over_offer_limit() {
            return None;
        }
        self.count_fallback(&n, true)?;
        let b = vectorcraft_render::drawn_bounds_with_brush_art(&self.doc, &n).filter(|b| b.width() > 0.0 && b.height() > 0.0)?;
        let scale = (FALLBACK_SCALE * unit).max(MIN_FALLBACK_SCALE).min(fallback_side() / b.width().max(b.height()));
        if scale < MIN_FALLBACK_SCALE {
            return None;
        }
        let (png, _, xf) = Self::picture(self.clip, n, b, scale)?;
        let asset = self.store_image("image/png".into(), png)?;
        Some(Fallback::Image { asset, transform: xf })
    }

    /// Whether `n` draws anything, brush art included.
    fn draws(&self, n: &Node) -> bool {
        vectorcraft_render::drawn_bounds_with_brush_art(&self.doc, n).is_some_and(|b| b.width() > 0.0 && b.height() > 0.0)
    }

    /// A PNG of `n` over `b` at `scale` pixels a unit, drawn with the resources in `clip`, its size
    /// in pixels, and the map from them to `n`'s space.
    fn picture(clip: &Clipboard, n: Node, b: Rect, scale: f64) -> Option<(Vec<u8>, (u32, u32), Affine)> {
        let one = Clipboard { nodes: vec![n], ..clip.clone() };
        let (png, w, h, _) = one.png_over(b, scale).ok()?;
        Some((png, (w, h), Affine::new([b.width() / f64::from(w), 0.0, 0.0, b.height() / f64::from(h), b.x0, b.y0])))
    }

    /// Replace each distorted image in `art`, which the core has to carry as a whole, with an image of
    /// it as drawn, at [`FALLBACK_SCALE`] pixels a point on the page (`unit`: the points one unit of the
    /// art's space covers): the core places an image by its transform alone. An image in a clipping
    /// path stays. Measure and draw with the resources in `clip`, or the writer's clipboard when
    /// it is absent. Returns `None` when the core cannot carry the rest of `art`, `art` holds more than
    /// [`MAX_DISTORTED_IMAGES`] of them, one cannot be drawn at that scale, or together they exceed
    /// the pixel or payload limits. They must also fit the symbol fallback budget.
    pub(super) fn draw_distorted_images(&mut self, art: &mut [Node], unit: f64, clip: Option<&Clipboard>) -> Option<()> {
        let count = art.iter().map(distorted_images).sum::<usize>();
        if count == 0 || count > MAX_DISTORTED_IMAGES {
            return (count == 0).then_some(());
        }
        let scale = FALLBACK_SCALE * unit;
        if scale < MIN_FALLBACK_SCALE {
            return None;
        }
        // Every image is measured before the first one is drawn.
        let side = fallback_side();
        let mut pixels = side * side;
        let mut bounds = std::collections::VecDeque::new();
        let mut rest = art.to_vec();
        let resources = clip.map(Clipboard::to_document);
        let doc = resources.as_ref().unwrap_or(&self.doc);
        for n in &mut rest {
            each_distorted_image(n, &mut |n| {
                let b = vectorcraft_render::drawn_bounds_with_brush_art(doc, &unshown(n)).filter(|b| b.width() > 0.0 && b.height() > 0.0)?;
                pixels -= b.area() * scale * scale;
                if b.width().max(b.height()) * scale > side || pixels < 0.0 {
                    return None;
                }
                bounds.push_back(b);
                *n = Node::group(n.id, Vec::new());
                Some(())
            })?;
        }
        let stored = self.stored_image_bytes.checked_add(self.core_image_bytes(&rest)?)?;
        let mut bytes = self.offer_limit.checked_sub(stored)?;
        let mut keys = std::collections::HashSet::with_capacity(count);
        let clip = clip.unwrap_or(self.clip);
        let inside = !self.showing.is_empty();
        let doc = resources.as_ref().unwrap_or(&self.doc);
        // The supplied clipboard can define different symbols with the same names.
        if resources.is_some() {
            self.symbols.forget_symbols();
        }
        let mut draw = |n: &mut Node| {
            let b = bounds.pop_front()?;
            self.symbols.fallback(doc, n, true, inside).ok()?;
            let (png, (width, height), xf) = Self::picture(clip, unshown(n), b, scale)?;
            let blob = ImageBlob::png(png);
            let key = blob.content_key();
            if keys.insert(key.clone()) && !self.images.contains("image/png", &blob.bytes) {
                bytes = bytes.checked_sub(blob.bytes.len())?;
            }
            let image = ImageObject { key, width, height, xf, link: None, placement: Default::default(), pixels: Some(Arc::new(blob)) };
            let mut drawn = Node::new(n.id, NodeKind::Image(Box::new(image)));
            drawn.name = n.name.take();
            (drawn.visible, drawn.locked, drawn.opacity, drawn.blend) = (n.visible, n.locked, n.opacity, n.blend);
            *n = drawn;
            Some(())
        };
        let drawn = art.iter_mut().try_for_each(|n| each_distorted_image(n, &mut draw));
        if resources.is_some() {
            self.symbols.forget_symbols();
        }
        drawn
    }

    /// The bytes of the images that writing `art` in [`Mode::Core`] would add to the payload; `None` when
    /// the core cannot carry all of `art`, or when the payload would pass the offer limit with them. The
    /// payload stays as it is.
    pub(super) fn core_image_bytes(&mut self, art: &[Node]) -> Option<usize> {
        let mark = self.mark();
        let mut lost = Vec::new();
        for n in art {
            self.node(n, false, Mode::Core, &mut lost);
        }
        let carried = lost.is_empty() && !self.over_offer_limit();
        let added = self.stored_image_bytes.saturating_sub(mark.stored_image_bytes);
        self.drop_since(mark);
        carried.then_some(added)
    }
}

/// What `n`, a piece that a Warp effect or the drawing of a distorted image cut from an image, shows:
/// itself, or the lowest object its clip group clips, below or above the clipping path. A piece with
/// more art over that object is still a piece: it can knock out its whole outline, which the core cannot
/// carry. `None` for other objects and for a clip group that clips nothing.
fn piece_art(n: &Node) -> Option<&Node> {
    if !n.extras().warp_piece {
        return None;
    }
    match &n.kind {
        NodeKind::Image(_) => Some(n),
        NodeKind::Group { children, clip: true } => {
            let (_, mut clipped) = vectorcraft_doc::split_clipping_path(children)?;
            clipped.next().map(|c| &**c)
        }
        _ => None,
    }
}

/// Whether `n` is the art that draws a distorted image ([`vectorcraft_doc::image_quad::distorted_art`]),
/// into which Expand cuts one under an effect: pieces of the image that a path with its four corners
/// clips from below or above them, in a group of its own or not.
fn is_cut_image(n: &Node) -> bool {
    let NodeKind::Group { children, clip } = &n.kind else { return false };
    match (&children[..], clip) {
        ([only], false) => is_cut_image(only),
        ([below, above], true) => {
            let (edge, mesh) = if n.clipping_path_index() == Some(1) { (above, below) } else { (below, above) };
            let corners = edge.path_data().is_some_and(|p| matches!(&p.subpaths[..], [sub] if sub.closed && sub.anchors.len() == 4));
            let NodeKind::Group { children: pieces, clip: false } = &mesh.kind else { return false };
            corners && !pieces.is_empty() && pieces.iter().all(|c| c.warp_piece_image().is_some())
        }
        _ => false,
    }
}

/// Whether `n` is a group of only the pieces that a Warp effect cut from an image, where one is a
/// distorted image or the art that draws one ([`is_cut_image`]).
fn is_warped_image(n: &Node) -> bool {
    let NodeKind::Group { children, clip: false } = &n.kind else { return false };
    let distorted = |art: &Node| art.is_distorted_image() || is_cut_image(art);
    children.iter().all(|c| piece_art(c).is_some_and(|art| matches!(art.kind, NodeKind::Image(_)) || is_cut_image(art)))
        && children.iter().any(|c| piece_art(c).is_some_and(distorted))
}

/// Whether `n` is a distorted image, the art that draws one ([`is_cut_image`]), or a group that
/// [`is_warped_image`].
fn is_distorted(n: &Node) -> bool {
    n.is_distorted_image() || is_cut_image(n) || is_warped_image(n)
}

/// How many objects [`each_distorted_image`] visits in `n`.
fn distorted_images(n: &Node) -> usize {
    if is_distorted(n) {
        return 1;
    }
    painted_members(n).map(|c| distorted_images(c)).sum()
}

/// The members of `n` without its clipping path.
fn painted_members(n: &Node) -> impl Iterator<Item = &Arc<Node>> {
    n.children_over_clipping_path().skip(usize::from(n.clips()))
}

/// Run `f` on each object in `n` that [`is_distorted`], until it returns `None`. Clipping paths and
/// masks are left out.
fn each_distorted_image(n: &mut Node, f: &mut impl FnMut(&mut Node) -> Option<()>) -> Option<()> {
    if is_distorted(n) {
        return f(n);
    }
    let clip = n.clipping_path_index();
    for (_, c) in n.children_mut().into_iter().flatten().enumerate().filter(|(i, c)| Some(*i) != clip && distorted_images(c) > 0) {
        each_distorted_image(Arc::make_mut(c), f)?;
    }
    Some(())
}

/// Whether `n` is a symbol instance or holds one. Clipping paths and masks are left out.
fn holds_instance(n: &Node) -> bool {
    matches!(n.kind, NodeKind::SymbolInstance { .. }) || painted_members(n).any(|c| holds_instance(c))
}

/// Whether `n` or any of its descendants, including mask art, is a placed document.
fn holds_placed_document(n: &Node) -> bool {
    matches!(n.kind, NodeKind::PlacedDocument(_))
        || n.extras().mask.as_ref().is_some_and(|mask| holds_placed_document(&mask.art))
        || n.children().into_iter().flatten().any(|c| holds_placed_document(c))
}

/// Replace each symbol instance in `n`, and in the art of those, with a group of the art it shows
/// ([`shown_art`]), which keeps the instance's transparency, mask and effects: [`Writer::kind`] writes
/// both the same way, and the images in a group can be found and drawn. Clipping paths, masks, an
/// instance that is not complete on its perspective plane and one of the symbols `showing`, whose
/// art `n` is in, stay. The fills and strokes that groups in that art have of their own are art too
/// ([`paint_groups`]), and so is what the effects of its objects draw ([`draw_effects`]). Fails without
/// room for the art in `symbols`, before that of the instances is made.
pub(super) fn draw_instances(n: &mut Node, doc: &Document, showing: &mut Vec<String>, symbols: &mut SymbolBudget) -> Result<(), NoRoom> {
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
        if showing.contains(symbol) {
            return Ok(());
        }
        if let Some(mut art) = shown_art(symbols, doc, n, n.projection().is_some())? {
            paint_groups(&mut art, doc, symbols);
            if holds_instance(&art) {
                showing.push(symbol.clone());
                let drawn = draw_instances(&mut art, doc, showing, symbols);
                showing.pop();
                drawn?;
            }
            draw_effects(&mut art, doc, symbols)?;
            // The art has the instance's own fills and strokes.
            n.appearance.items.clear();
            n.kind = NodeKind::Group { children: vec![Arc::new(art)], clip: false };
        }
        return Ok(());
    }
    let clip = n.clipping_path_index();
    for (_, c) in n.children_mut().into_iter().flatten().enumerate().filter(|(i, c)| Some(*i) != clip && holds_instance(c)) {
        draw_instances(Arc::make_mut(c), doc, showing, symbols)?;
    }
    Ok(())
}

/// Make what the live geometry effects of the objects in `art`, art of a symbol of `doc`, draw into plain
/// art, which Object › Expand did not see: a member with a 3D effect in Rendered mode becomes its image,
/// with its pixels. What that adds counts against `symbols`, and this fails without room for it. Art
/// that still holds a symbol instance stays.
fn draw_effects(art: &mut Node, doc: &Document, symbols: &mut SymbolBudget) -> Result<(), NoRoom> {
    if !effects::needs_bake(art) || holds_instance(art) {
        return Ok(());
    }
    // Baking adds the images it makes to the document.
    let mut baked = doc.clone();
    let Some(mut drawn) = effects::bake_art(&mut baked, art) else { return Ok(()) };
    symbols.spend(weight(&baked, &drawn).saturating_sub(weight(doc, art)))?;
    hold_pixels(&mut drawn, &baked);
    *art = drawn;
    Ok(())
}

/// Make the fills and strokes that the groups and layers in `n`, art of `doc`, have of their own into
/// art among their members, where the canvas draws them ([`effects::evaluate_container`]), and the
/// compound shapes among them into their areas. That art counts against `symbols`. A group stays as it
/// is, with the groups in it, whose fills would be members to paint, when there is no room for the art,
/// or when one of its own fills or strokes has an effect. So does one with effects of its own: Object ›
/// Expand makes them and all it holds into art. Clipping paths and masks stay. Returns whether
/// anything changed.
pub(super) fn paint_groups(n: &mut Node, doc: &Document, symbols: &mut SymbolBudget) -> bool {
    paint_groups_noting(n, doc, symbols, &mut false)
}

/// [`paint_groups`], which sets `no_room` when there is no room for the art of a group.
fn paint_groups_noting(n: &mut Node, doc: &Document, symbols: &mut SymbolBudget, no_room: &mut bool) -> bool {
    if !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) || !n.appearance.effects.is_empty() {
        return false;
    }
    let mut painted = false;
    let compound = n.is_compound_shape();
    let items = n.appearance.items.iter().filter(|i| effects::paints(i)).count();
    if items > 0 || compound {
        if n.appearance.items.iter().any(|i| i.effects().iter().any(|e| e.visible)) {
            return false;
        }
        // Outer groups first: the shapes that a group paints are those of its members, without the
        // art of the groups in it.
        let faces = draws_faces(n);
        // The area of a compound shape is one more object.
        let makes = items.saturating_add(usize::from(compound));
        let cost = paint_weight(makes, &with_three_d_art(faces, || effects::member_shapes(Some(doc), n)));
        if cost > symbols.left() {
            *no_room = true;
            return false;
        }
        let Some(art) = with_three_d_art(faces, || effects::evaluate_container(Some(doc), n)) else { return false };
        // The area of a compound shape can have more anchor points than its members.
        let grown = weight(doc, &art).saturating_sub(weight(doc, n));
        if symbols.spend(cost.max(grown)).is_err() {
            *no_room = true;
            return false;
        }
        *n = art;
        painted = true;
    }
    let clip = n.clipping_path_index();
    for (_, c) in n.children_mut().into_iter().flatten().enumerate().filter(|(i, _)| Some(*i) != clip) {
        if matches!(c.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
            painted |= paint_groups_noting(Arc::make_mut(c), doc, symbols, no_room);
        }
    }
    painted
}

/// [`paint_groups`] on object `id` of `doc`, for [`expand_painting`]. Fails when `symbols` has no room for
/// the art of one of its groups.
fn paint_groups_in(doc: &mut Document, id: vectorcraft_doc::NodeId, symbols: &mut SymbolBudget) -> crate::Result<()> {
    let mut n = doc.node(id).ok_or(EngineError::NoNode(id))?.clone();
    let mut no_room = false;
    let painted = paint_groups_noting(&mut n, doc, symbols, &mut no_room);
    if no_room {
        return Err(EngineError::Other("Copy: no room for the paths that the groups in the art paint".into()));
    }
    if painted {
        // The art has the ids of its groups.
        effects::fresh_ids(doc, &mut n, &mut std::collections::HashSet::new());
        *doc.node_mut(id).ok_or(EngineError::NoNode(id))? = n;
    }
    Ok(())
}

/// The color model that the stops of `g` share; `None` when they have different ones, or without stops.
fn one_model(g: &Gradient) -> Option<cms::Model> {
    let mut models = g.stops.iter().map(|s| s.color.model());
    let first = models.next()?;
    models.all(|m| m == first).then_some(first)
}

/// Whether `n` or one of its members has a gradient that can mix inks ([`Gradient::mixes_inks`]). Masks
/// are left out.
fn mixes_inks(n: &Node) -> bool {
    node_paints(n).any(|p| matches!(p, Paint::Gradient(g) if g.gradient.mixes_inks())) || n.children().into_iter().flatten().any(|c| mixes_inks(c))
}

/// Give the gradients of `n` and its members the stops that show the spot inks of `doc` printed over
/// each other ([`inks::shown_gradient`]): the swatches of a placed document are in the document that
/// Expand ran in, not in the clipboard. Masks stay, since the canvas mixes their inks in display
/// colors. The added stops are taken from `room`, and this fails without room for them.
fn mix_inks(n: &mut Node, doc: &Document, room: &mut usize) -> Option<()> {
    for p in node_paints_mut(n) {
        if let Paint::Gradient(g) = p
            && let Some(shown) = inks::shown_gradient(doc, &g.gradient)
        {
            *room = room.checked_sub(shown.stops.len().saturating_sub(g.gradient.stops.len()))?;
            g.gradient = shown;
        }
    }
    n.children_mut().into_iter().flatten().try_for_each(|c| mix_inks(Arc::make_mut(c), doc, room))
}

/// Give each image in `n`, its masks included, the pixels that `doc` has for it.
fn hold_pixels(n: &mut Node, doc: &Document) {
    if let NodeKind::Image(im) = &mut n.kind
        && im.pixels.is_none()
    {
        im.pixels = doc.images.get(&im.key).cloned().map(Arc::new);
    }
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_deref_mut()) {
        hold_pixels(Arc::make_mut(&mut mask.art), doc);
    }
    for c in n.children_mut().into_iter().flatten() {
        hold_pixels(Arc::make_mut(c), doc);
    }
}

/// Collect text that survives resolving every container's requirements in a core reader.
fn editable_text_nodes(nodes: &[co::Node], supported: &mut std::collections::HashSet<CoId>) {
    for node in nodes.iter().filter(|node| node.requires.is_empty()) {
        match &node.kind {
            CoKind::Text(_) => {
                supported.insert(node.id);
            }
            CoKind::Group(group) => editable_text_nodes(&group.children, supported),
            _ => {}
        }
    }
}

fn remap_stories(nodes: &mut [co::Node], joined: &HashMap<co::StoryId, co::StoryId>, ids: &[co::StoryId]) {
    for node in nodes {
        match &mut node.kind {
            CoKind::Text(text) => text.story = ids[joined.get(&text.story).copied().unwrap_or(text.story).0 as usize],
            CoKind::Group(group) => remap_stories(&mut group.children, joined, ids),
            _ => {}
        }
    }
}

/// `n` in the space of a node `transform` places on the page, its strokes and effects scaled with
/// it, and the points one unit of that space covers; `None` when `transform` collapses the node.
pub(super) fn own_space(n: &Node, transform: Option<Affine>) -> Option<(Node, f64)> {
    let Some(xf) = transform else { return Some((n.clone(), 1.0)) };
    if !invertible(xf) {
        return None;
    }
    let mut local = n.clone();
    local.transform(
        xf.inverse(),
        Scaling { strokes: true, effects: Some(vectorcraft_render::effects::scale_effect), patterns: true, ..Scaling::default() },
    );
    Some((local, xf.determinant().abs().sqrt()))
}

/// Type or a symbol instance `n` of `doc` on a perspective plane, without its own effects, as the
/// exporters draw it there ([`vectorcraft_render::effects::reshape_with_complete_inlines`]):
/// its outlines, with its inline graphics, or its art projected onto the plane. A member with a 3D
/// effect in Rendered mode gives its image ([`with_three_d_art`]). The node keeps its effects (and
/// lists them in its `requires`) as it does for flat type and instances. A group with `n`'s
/// transparency and opacity mask. Returns `None` off a plane, for a missing symbol instance, or when
/// a placement limit leaves inline artwork out.
pub(super) fn on_plane(doc: &Document, n: &Node) -> Option<Node> {
    n.projection()?;
    let art = match &n.kind {
        NodeKind::SymbolInstance { symbol, .. } => {
            Some(doc.symbols.iter().find(|s| &s.name == symbol).map(|s| vectorcraft_render::instance_art(&s.art, n))?)
        }
        _ => None,
    };
    let mut plain = n.clone();
    plain.appearance.effects.clear();
    // Without its effects, nothing reshapes the paths of the art drawn here.
    with_three_d_art(false, || vectorcraft_render::effects::reshape_with_complete_inlines(Some(doc), &plain, art.as_ref()))
}

/// The art that symbol instance `n` of `doc` shows, on its perspective plane ([`on_plane`]) with
/// `projected`, without the name, visibility, transparency, mask and effects of `n`, which the object
/// that holds the art carries. Fails when `symbols` has no room for all that `n` shows.
fn shown_art(symbols: &mut SymbolBudget, doc: &Document, n: &Node, projected: bool) -> Result<Option<Node>, NoRoom> {
    let make = || if projected { on_plane(doc, n) } else { with_three_d_art(draws_faces(n), || instance_group(doc, n)) };
    let Some(mut art) = symbols.instance(doc, n, make)? else { return Ok(None) };
    art.name = None;
    art.visible = true;
    art.opacity = 1.0;
    art.blend = BlendMode::Normal;
    art.appearance.effects.clear();
    art.extras_mut().mask = None;
    Ok(Some(art))
}

/// Whether the fills and strokes that `n` has of its own may paint something. Those of a group paint the
/// shapes of its members, and no symbol instance or image ([`effects::member_shapes`]). A compound shape or
/// live object that holds an instance counts as a shape: the instance's art is not made here.
fn may_paint(n: &Node) -> bool {
    // As `member_shapes` does, leave out what is in a hidden group and what a clip group clips: only its
    // clipping path is a shape.
    fn unknown(n: &Node) -> bool {
        if n.is_compound_shape() || vectorcraft_doc::live::is_live(n) {
            return holds_instance(n);
        }
        !n.clips() && n.children().into_iter().flatten().any(|c| c.visible && unknown(c))
    }
    if !n.appearance.items.iter().any(|i| effects::paints(i) && (i.opacity() > 0.0 || !i.effects().is_empty())) {
        return false;
    }
    n.children().is_none() || unknown(n) || !effects::member_shapes(None, n).is_empty()
}

/// Gives `doc`, a copy's resources, the color and gradient swatches that `expanded` has besides: Expand
/// ran in a copy of `doc` and took them, under names that `doc` doesn't use, from the placed files whose
/// art it made. The art of the next placed file is compared with them, so it shares those it defines
/// alike. `written` has the entries of the names looked up so far, and forgets that it had none for one
/// of these.
fn adopt_swatches(doc: &mut Document, expanded: &Document, written: &mut HashMap<String, Option<SwatchId>>) {
    if expanded.swatches.len() <= doc.swatches.len() {
        return;
    }
    let held: std::collections::HashSet<&str> = doc.swatches.iter().map(|w| w.name.as_str()).collect();
    let new = |w: &&Swatch| !matches!(w.paint, Paint::Pattern { .. }) && !held.contains(w.name.as_str());
    let added: Vec<Swatch> = expanded.swatches.iter().filter(new).cloned().collect();
    for w in &added {
        if let Some(source) = expanded.tint_sources.get(&w.name) {
            doc.tint_sources.insert(w.name.clone(), *source);
        }
        if written.get(&w.name).is_some_and(Option::is_none) {
            written.remove(&w.name);
        }
    }
    doc.swatches.extend(added);
}

/// `n` without its own opacity, blending, visibility and lock, which the node of a fallback keeps.
fn unshown(n: &Node) -> Node {
    let mut plain = n.clone();
    plain.opacity = 1.0;
    plain.blend = BlendMode::Normal;
    plain.visible = true;
    plain.locked = false;
    plain
}

pub(super) fn invertible(xf: Affine) -> bool {
    let d = xf.determinant();
    d.is_finite() && d.abs() > 1e-12 && xf.as_coeffs().iter().all(|v| v.is_finite())
}

/// The map from the pixels of image `asset` to those of VectorCraft image `img`: the asset may be
/// a linked image's smaller preview.
fn asset_scale(img: &vectorcraft_doc::ImageObject, asset: &co::Image) -> Affine {
    let ratio = |of: u32, to: u32| if of == 0 || to == 0 || of == to { 1.0 } else { f64::from(of) / f64::from(to) };
    Affine::scale_non_uniform(ratio(img.width, asset.width), ratio(img.height, asset.height))
}

/// The width of VectorCraft's arrowheads at 100 % in stroke widths (four units of the head's
/// weight); a craft-objects arrowhead at scale 1 is one stroke width wide.
pub(super) const ARROWHEAD_WIDTHS: f64 = 4.0;

/// The shared shape VectorCraft's arrowhead `a` draws; `None` for one the shared list lacks.
fn arrowhead(a: &vectorcraft_doc::appearance::Arrowhead) -> Option<ArrowheadShape> {
    use vectorcraft_doc::appearance::Arrowhead as A;
    Some(match a {
        A::Triangle => ArrowheadShape::Triangle,
        A::LineArrow => ArrowheadShape::OpenArrow,
        A::Barbed => ArrowheadShape::Barbed,
        A::Circle => ArrowheadShape::Circle,
        A::CircleOpen => ArrowheadShape::CircleOpen,
        A::Square => ArrowheadShape::Square,
        A::SquareOpen => ArrowheadShape::SquareOpen,
        A::Bar => ArrowheadShape::Bar,
        _ => return None,
    })
}

pub(super) fn blend(b: BlendMode) -> co::BlendMode {
    use co::BlendMode as B;
    match b {
        BlendMode::Normal => B::Normal,
        BlendMode::Darken => B::Darken,
        BlendMode::Multiply => B::Multiply,
        BlendMode::ColorBurn => B::ColorBurn,
        BlendMode::Lighten => B::Lighten,
        BlendMode::Screen => B::Screen,
        BlendMode::ColorDodge => B::ColorDodge,
        BlendMode::Overlay => B::Overlay,
        BlendMode::SoftLight => B::SoftLight,
        BlendMode::HardLight => B::HardLight,
        BlendMode::Difference => B::Difference,
        BlendMode::Exclusion => B::Exclusion,
        BlendMode::Hue => B::Hue,
        BlendMode::Saturation => B::Saturation,
        BlendMode::Color => B::Color,
        BlendMode::Luminosity => B::Luminosity,
    }
}

/// An image VectorCraft keeps in an encoding other than PNG and JPEG, as a PNG; a CMYK one in the
/// colors the canvas shows, through the profile it embeds with `embedded`. `None` when there isn't
/// enough memory for its inks.
fn repng(blob: &vectorcraft_doc::ImageBlob, embedded: bool) -> Option<Vec<u8>> {
    let (w, h, rgba) = vectorcraft_render::cmyk_rgba(blob, embedded).ok()?.or_else(|| blob.rgba())?;
    let img = image::RgbaImage::from_raw(w, h, rgba)?;
    let mut png = Vec::new();
    img.write_with_encoder(image::codecs::png::PngEncoder::new(&mut png)).ok()?;
    Some(png)
}

/// A file path as a `file:` URI.
pub(super) fn file_uri(path: &str) -> String {
    let path = path.replace('\\', "/");
    let mut uri = String::from(if path.starts_with('/') { "file://" } else { "file:///" });
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~:".contains(&b) {
            uri.push(char::from(b));
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri
}

/// An ICC profile's ID as 32 lowercase hex digits: the header's, or the MD5 the ICC
/// specification defines when the header leaves it zero (over the profile with its flags,
/// rendering intent and profile ID fields zeroed).
pub(super) fn icc_hash(bytes: &[u8]) -> String {
    use md5::Digest;
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    if let Some(id) = bytes.get(84..100).filter(|id| id.iter().any(|b| *b != 0)) {
        return hex(id);
    }
    let mut zeroed = bytes.to_vec();
    for range in [44..48, 64..68, 84..100] {
        if let Some(field) = zeroed.get_mut(range) {
            field.fill(0);
        }
    }
    hex(&md5::Md5::digest(&zeroed))
}
