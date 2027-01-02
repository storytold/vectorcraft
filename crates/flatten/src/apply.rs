use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};

use craft_geom::{CubicBez, ParamCurve, Point, Vec2};
use vectorcraft_brush::{Brush, BrushKind, BrushLookup};
use vectorcraft_color::cms::PROCESS_PLATES;
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
use vectorcraft_doc::coverage;
use vectorcraft_doc::inks::{spot_color, swatch_ink};
use vectorcraft_doc::open_fills::{OpenFill, fills_only_closed, is_part_effect};
use vectorcraft_doc::overprint::{image_row_draws, refuses_colorize};
use vectorcraft_doc::pattern::{place_unlinked_masks, row_has_shape};
use vectorcraft_doc::random_transform::settle_appearance;
use vectorcraft_doc::separated::{InkPlate, MAX_NAME, Separated};
use vectorcraft_doc::{IdMap, LineJoin, StrokeLayer, TextRun, TextWrap, TransformedMasks};
use vectorcraft_engine_art::clip_group;
use vectorcraft_engine_art::type_layout::drawn_runs;
use vectorcraft_render::draws_transparent_bitmap;
pub use vectorcraft_tools::builder::is_live_group;

use super::analysis::{
    Clips, Faces, LiveClipWork, OutlineOutput, OutlinedInPlace, Scratch, TOO_MANY_GRAPHICS, TOO_MANY_LIVE_OBJECTS, TooManyLiveObjects,
    carried_live_art, clear_shape, clip_outline_path, clips_by, clips_nothing_shown, clips_unpainted_art, drop_hidden_art, effects_bounds,
    effects_grid, effects_mix_members, effects_source, enclosing_transparency, finite, flatten_groups, fully_transparent, has_effects,
    holds_graphics, holds_live_type, instance_group_as_drawn, masked, members_beside_clip, outline_text_in_place, outlined_clipping_text,
    outlined_text_as_drawn, overlapping, painted, painted_clipping_piece, painted_clips, reach, region_unpainted, shows_nothing,
    shows_see_through_pixels, shows_transparent_tiles,
};
use super::clear_art::{DrawnDefinitions, drawn_root, draws_nothing, without_clear_art};
use super::compose::{
    BESIDE_PLANE, Builder, CLEAR, Composer, Elem, Fill, Kind, MAX_SHOWN_PAIRS, OUTLINE_CORNERS, PROCESS_PLANE, PlacedRamp, Px, REGISTRATION_PLANE,
    RegionSpots, SPOT_PLANE, SpotInks, WHITE, clip_shown, contours_in_bounds, grown_clip, intersect, overlaps_within, painted_outline, smooth_region,
};
use super::fades::Fades;
use super::files::{Files, Holds, unread_warning};
use super::gradient_inks::{InkNotes, in_one_set, meshes_lose_inks, noting_inks};
use super::options::FlattenOptions;
use super::place::{Below, Carried, Fit, Places};
use super::reach::{ClipReach, MAX_LINES, REACH, beside, meet};
use super::replaced::{ClipArea, FlattenedArt, MAX_PAGE_WORK, ReplacedArt, shown_on};
use super::report::{LayerGroup, flattenable};
use super::underlap::{SharedEdges, alphas, image_underlap, underlap};
use super::{
    Affine, Appearance, AppearanceItem, Arc, BTreeSet, BlendMode, Color, ColorMode, Document, Effect, EngineError, FillLayer, FillRule, ImageBlob,
    ImageObject, Inks, Knockout, MAX_PIXELS, Node, NodeId, NodeKind, Paint, PathData, Rect, Result, Swatch, composite, effects, isolated_doc, leaves,
    node_path, planes_cmyk, po, separate, shape_node, shapes, try_outline_strokes_with_retry, unique_key,
};
use crate::outline::KeptBrushes;
use crate::own_paint::{PAINTED_OVER, PaintScope, before_targets, changes_shapes_in, outlines_add_shapes};
use crate::spots::{self, FlattenedSpots};
use crate::wraps::{carry_wrap, clear_wraps, holds_objects, is_wrap_object, on_copy, pieces_keep, shared_by_wrap_objects, wrapped_units};

mod group;

use group::{Art, FlatGroup, flatten_group};

// ---------- plan ----------

/// What the flattening does, worked out before the document changes.
pub struct Plan {
    pub flat: Vec<Flat>,
    /// Objects without transparency (they stay, but for the outline options), and those at 0% opacity that
    /// keep art knocked out ([`ClearObjects::staying`]).
    pub kept: Vec<NodeId>,
    /// What the outline and overprint options do to each of `kept`, in its order.
    pub work: Vec<Kept>,
    /// The objects with transparency of their own.
    pub transparent: Vec<NodeId>,
    /// The swatches of placed documents' files that the document has none of the name of.
    swatches: Vec<Swatch>,
    output_regions: Option<Vec<Rect>>,
    /// The objects with strokes, on the pages that notes tell of, whose gradient changed its inks when they were
    /// outlined to flatten them.
    stroke_inks: HashMap<NodeId, InkNotes>,
    /// Outlining a stroke that shows on none of those pages changed its inks.
    inks_elsewhere: bool,
}

impl Plan {
    /// Whether it writes art in a kept spot ink in process inks in one of `regions` (`None`: anywhere).
    pub fn mixes_spots(&self, regions: Option<&[Rect]>) -> bool {
        self.flat.iter().flat_map(|f| &f.mixed_spots).any(|path| shows_on(path, regions))
    }

    /// What outlining the strokes of the art it flattens changes about their inks.
    fn flat_inks(&self) -> InkNotes {
        let roots = self.flat.iter().flat_map(|f| &f.roots);
        roots.filter_map(|id| self.stroke_inks.get(id)).fold(InkNotes::default(), |all, inks| all.and(*inks))
    }

    /// Links the paints and image plates that name a swatch of `placed`, the swatches of placed
    /// documents' files, to a swatch of `src` or of [`Self::swatches`]. Where neither can hold a kept
    /// spot ink, its art is in process inks.
    fn link_placed_swatches(&mut self, src: &Document, placed: &std::collections::BTreeMap<String, Swatch>, o: &FlattenOptions) -> Result<()> {
        let mut resolved = std::collections::BTreeMap::new();
        for flat in &mut self.flat {
            for (path, fill) in &mut flat.regions {
                let mut unlinked = false;
                fill.paint.map_links(&mut |_, link, _| {
                    let Some((key, w)) = link.as_ref().and_then(|key| Some((key, placed.get(key)?))) else { return false };
                    let name = resolve_placed_swatch(key, src, placed, &mut self.swatches, &mut resolved);
                    unlinked |= name.is_none() && swatch_ink(w).is_some_and(|_| o.keeps_spots() && !o.converted_spots.contains(key));
                    *link = name;
                    true
                });
                if unlinked {
                    flat.mixed_spots.push(path.clone());
                }
            }
            for FlatImage { area, raster } in &mut flat.images {
                let Some(raster) = raster else { continue };
                let resolve =
                    |key: &str| placed.contains_key(key).then(|| resolve_placed_swatch(key, src, placed, &mut self.swatches, &mut resolved));
                raster.rename_spots(resolve)?;
                if raster.mixed_spots {
                    flat.mixed_spots.push(area.outline());
                }
            }
        }
        Ok(())
    }

    /// Puts the art of each layer of `d` that flattening keeps in the place of the layer, in paint
    /// order: such a layer paints nothing, and the outline and overprint options `o` change the
    /// objects in it one by one. A sublayer that holds the art of a clipping layer
    /// ([`FlattenOptions::clip_layer_groups`]) stays one object.
    pub fn with_art_of_kept_layers(self, d: &Document, o: &FlattenOptions) -> Self {
        let layer = |id: &NodeId| d.node(*id).filter(|n| n.is_layer() && !o.clip_layer_groups.contains(id));
        let art: Vec<NodeId> = self.kept.iter().filter_map(layer).flat_map(|n| n.layer_art(true)).collect();
        self.with_art_for_kept(d, o, &|id| layer(id).is_some(), flattenable(d, art).roots)
    }

    /// Puts the objects of each of `groups` of `d` that flattening keeps in the place of the group, as
    /// [`Self::with_art_of_kept_layers`] does the art of a layer. A group stays one object when `o` can
    /// change more than those objects: its clipping path, or overprints of its own fills and strokes
    /// that show.
    pub(super) fn with_objects_of_kept_groups(mut self, d: &Document, o: &FlattenOptions, groups: &HashMap<NodeId, LayerGroup>) -> Result<Self> {
        let whole = |id: &NodeId| d.node(*id).is_some_and(|g| g.clips() || drops_shown_overprint(d, g, o));
        let gone: HashSet<NodeId> = self.kept.iter().copied().filter(|id| groups.contains_key(id) && !whole(id)).collect();
        let (shown, mut transparent): (Vec<_>, Vec<_>) = self.transparent.iter().copied().partition(|id| gone.contains(id));
        // A group with one child shows transparency through that child, so only the other groups need another planning pass.
        let (single, others): (Vec<_>, Vec<_>) =
            shown.into_iter().partition(|id| d.node(*id).and_then(Node::children).is_some_and(|children| children.len() == 1));
        transparent.extend(single.iter().filter_map(|id| groups.get(id)).flat_map(|g| &g.objects).copied());
        let mut members: Vec<_> =
            others.iter().filter_map(|id| groups.get(id)).flat_map(|g| &g.objects).copied().filter(|id| d.node(*id).is_some()).collect();
        if !members.is_empty() {
            members.sort_by_cached_key(|id| d.index_path(*id));
            transparent.extend(plan(d, &members, o, false, None)?.transparent);
        }
        transparent.sort_by_cached_key(|id| d.index_path(*id));
        self.transparent = transparent;
        let art = self.kept.iter().filter(|id| gone.contains(id)).filter_map(|id| groups.get(id)).flat_map(|g| g.objects.iter().copied()).collect();
        Ok(self.with_art_for_kept(d, o, &|id| gone.contains(id), art))
    }

    /// Puts `art` of `d` in the place of the kept objects that `replaced` accepts.
    fn with_art_for_kept(mut self, d: &Document, o: &FlattenOptions, replaced: &dyn Fn(&NodeId) -> bool, art: Vec<NodeId>) -> Self {
        // Only the planner finds the images that Preserve Overprints keeps, for the objects it was given.
        let opaque = self.work.iter().filter(|k| replaced(&k.id)).flat_map(|k| &k.opaque);
        let key = |id: &NodeId| match &d.node(*id)?.kind {
            NodeKind::Image(im) => Some((*id, im.key.clone())),
            _ => None,
        };
        let overprinting_colorize = opaque.filter_map(key).collect();
        self.kept.retain(|id| !replaced(id));
        self.work.retain(|k| !replaced(&k.id));
        if !art.is_empty() {
            let o = FlattenOptions { overprinting_colorize, ..o.clone() };
            let mut files = Files::new();
            self.work.extend(art.iter().map(|id| Kept::of(d, *id, &o, &mut files)));
            self.kept.extend(art);
            self.kept.sort_by_cached_key(|id| d.index_path(*id));
            self.work.sort_by_cached_key(|k| d.index_path(k.id));
        }
        self
    }
}

/// One group of overlapping objects with transparency and what replaces it.
pub struct Flat {
    /// Its objects in paint order.
    pub roots: Vec<NodeId>,
    /// The one whose place the result takes ([`Places::fit`]).
    place: NodeId,
    /// Its regions and the objects that stay whole, in paint order.
    pub(super) regions: Regions,
    /// Its images, under the regions.
    pub(super) images: Vec<FlatImage>,
    /// The parts of its art that change: regions where transparency or blending shows, those that lose
    /// a spot ink, those that a knockout erases and what the images take in. Left empty by a plan that
    /// renders nothing.
    replaced: Vec<ReplacedArt>,
    /// When the group is one block of type over several lines: its lines, to group the regions by.
    lines: Option<Lines>,
    /// The open paths in it that Document Setup › Don't Fill Open Paths leaves unpainted: they stay
    /// as paths without paint ([`unpainted_paths`]), each with whether it is part of a wrap object
    /// whose options are kept.
    outlines: Vec<(PathData, bool)>,
    /// The outlines of the parts of wrap objects that opaque art covers while other parts show: with
    /// options kept, they are paths without paint that type goes on running around.
    covered: Vec<PathData>,
    /// The text wrap options all the wrap objects among its objects have, which what they become
    /// keeps. `None` when they differ or there are none.
    wrap: Option<TextWrap>,
    /// Where art in a spot ink is composited in process inks.
    mixed_spots: Vec<PathData>,
    /// Whether art underneath shows through the replacement as it does through its objects.
    /// The replacement keeps alpha, and its objects neither read the backdrop nor composite
    /// in a knockout context.
    shows_art_under: bool,
    /// Whether its see-through objects all knock out the art below them only as far as they paint
    /// ([`hides_as_it_paints`]). Opaque objects hide the same art in both ways and do not count.
    by_alpha: bool,
}

/// The visible open paths in `n` (as plain art) that only paint nothing because Don't Fill Open Paths
/// took their fill ([`Appearance::keeps_outline`]), pushed onto `out`, each with whether it is part
/// of a wrap object, as all of them are when `in_wrap`.
fn unpainted_paths(n: &Node, in_wrap: bool, out: &mut Vec<(PathData, bool)>) {
    if !n.visible {
        return;
    }
    let in_wrap = in_wrap || is_wrap_object(n);
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {
            if n.appearance.keeps_outline() {
                let path = crate::outline::node_path(n).map(|(path, _)| path).filter(|path| !path.is_empty());
                out.extend(path.map(|path| (path, in_wrap)));
            }
        }
        _ => n.children().into_iter().flatten().for_each(|c| unpainted_paths(c, in_wrap, out)),
    }
}

/// The objects that replace a group of flattened ones, those of wrap objects apart from the others.
struct Pieces {
    nodes: Vec<Arc<Node>>,
    /// The regions of type over several lines, a list for each line.
    by_line: Vec<Vec<Arc<Node>>>,
}

impl Pieces {
    fn new(lines: Option<&Lines>) -> Self {
        Self { nodes: vec![], by_line: lines.map_or(vec![], |l| vec![vec![]; l.bands.len()]) }
    }

    /// Adds the region `n` of line `line`, over the regions of its line so far.
    fn push_region(&mut self, line: usize, n: Node) {
        self.by_line.get_mut(line).unwrap_or(&mut self.nodes).push(Arc::new(n));
    }

    /// The objects in paint order. Type over several lines gives a group per line.
    fn into_nodes(self, d: &mut Document) -> Vec<Arc<Node>> {
        let Self { mut nodes, mut by_line } = self;
        by_line.retain(|l| !l.is_empty());
        if by_line.len() > 1 {
            nodes.extend(by_line.into_iter().map(|l| Arc::new(Node::group(d.alloc_id(), l))));
        } else {
            nodes.extend(by_line.into_iter().flatten());
        }
        nodes
    }
}

/// The lines of a block of type: document space → its line space, where each line spans a band
/// across the lines (its ascent above the baseline to its descent below).
struct Lines {
    to_lines: Affine,
    bands: Vec<(f64, f64)>,
}

impl Lines {
    /// The lines of `n` when it is type laid out in two lines or more (not on a path).
    fn of(n: &Node) -> Option<Lines> {
        let NodeKind::Text(t) = &n.kind else { return None };
        if t.xf.determinant().abs() < 1e-12 {
            return None;
        }
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        if layout.on_path {
            return None;
        }
        let bands: Vec<(f64, f64)> = layout.lines.iter().filter(|l| l.x1 > l.x0).map(|l| (l.baseline - l.ascent, l.baseline + l.descent)).collect();
        let to_lines = if layout.vertical { layout.line_xf.inverse() * t.xf.inverse() } else { t.xf.inverse() };
        (bands.len() > 1).then_some(Lines { to_lines, bands })
    }

    /// The line nearest to the middle of `path`.
    fn line_of(&self, path: &PathData) -> usize {
        let Some(b) = path.bounds() else { return 0 };
        let y = (self.to_lines * b.center()).y;
        let away = |&(lo, hi): &(f64, f64)| if y < lo { lo - y } else { (y - hi).max(0.0) };
        self.bands.iter().enumerate().min_by(|a, b| away(a.1).total_cmp(&away(b.1))).map_or(0, |(i, _)| i)
    }
}

/// An image of a group.
pub(super) struct FlatImage {
    /// Where it goes.
    pub(super) area: Area,
    /// Its pixels. `None` in a plan that renders nothing, as for the preview, and when the art there
    /// paints no pixel.
    pub(super) raster: Option<Raster>,
}

/// Where an image of a group goes.
pub struct Area {
    rect: Rect,
    ppi: f64,
    /// The complex regions it is clipped to (Clip Complex Regions).
    clip: Option<PathData>,
    /// `clip` is the outline of all the art in the image ([`Builder::silhouette`]).
    outlines_art: bool,
    /// It holds art that connected transparency splits into more regions than the raster/vector balance
    /// allows, or into regions that can't be made. At a balance of 0 it holds all the art of its group.
    pub whole: bool,
    /// Where a gradient or mesh shows in this raster.
    gradients: Vec<ReplacedArt>,
    /// The bounds of the parts of the clip that the art can leave open ([`Builder::leaves_open`]). The
    /// opaque image is clipped to the pixels the art paints when there are any.
    gapped: Vec<PathData>,
    /// The bounds of the art whose gaps the image can cover ([`Builder::silhouette`]), and
    /// [`Self::gapped`] when the outline of its painted pixels has too many corners.
    loose: Vec<PathData>,
    /// The part of this raster's outline on the first region noted for decode failures that counts
    /// one. Without such regions, a decode failure marks the whole outline.
    undecoded: Vec<PathData>,
    /// Rendering the raster counted an image decode failure.
    undecoded_anywhere: bool,
    /// Where the art that the image takes in paints.
    replaced: Vec<ReplacedArt>,
    /// Whether it takes in part of a wrap object whose text wrap options the result keeps
    /// ([`Flat::wrap`]).
    wraps: bool,
}

impl Area {
    /// The area's outline.
    pub fn outline(&self) -> PathData {
        self.clip.clone().unwrap_or_else(|| shapes::rectangle(self.rect))
    }
}

/// Solid or gradient regions: their outlines and paints.
pub type Regions = Vec<(PathData, RegionFill)>;

/// A solid or gradient region's paint.
#[derive(Clone)]
pub struct RegionFill {
    pub(super) paint: Paint,
    pub(super) alpha: f32,
    pub(super) overprint: bool,
    /// The line of type it belongs to ([`Flat::lines`]), or 0.
    pub(super) line: usize,
    /// Whether it is part of a wrap object whose text wrap options the result keeps ([`Flat::wrap`]).
    pub(super) wraps: bool,
    /// Whether the art of the region shows transparency or blending, or loses a spot ink. The region
    /// of opaque art that keeps its look does not.
    pub(super) changes: bool,
    /// Whether it is an opaque object as a whole, which can lie over and under other regions. The others
    /// share no area with each other.
    pub(super) whole: bool,
    /// The inks of the piece of a gradient mesh that shows in it ([`FillLayer::mesh_inks`]).
    pub(super) mesh_inks: Option<Arc<vectorcraft_doc::MeshInks>>,
}

/// A rendered image of complex regions, clipped to them or not.
pub struct Raster {
    pub blob: ImageBlob,
    width: u32,
    height: u32,
    xf: Affine,
    clip: Option<PathData>,
    /// The outline of the pixels the art paints. It replaces `clip` only when `clip` outlines all the
    /// art, has more than [`MAX_GROWN_CONTOURS`] contours, and has at least as many anchors as this
    /// outline. A gapped image can have both outlines. The pixel outline can also clip an ink image.
    /// It is `None` when the pixel outline has too many corners, when it would replace `clip` but is empty
    /// or has more anchors than `clip`, and for an image that needs no pixel outline.
    painted: Option<PathData>,
    /// Whether it holds art in a spot ink as process colors.
    mixed_spots: bool,
}

impl Raster {
    /// Clips the image to what `regions`, which share no area with each other, leave of it. When their
    /// outlines are too complex to cut out, the clip goes back to the planned area without padding.
    fn leave_out(&mut self, area: &Area, regions: &[&PathData]) {
        let image = self.xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(self.width), f64::from(self.height)));
        let covers =
            |path: &PathData| path.bounds().is_some_and(|b| b.intersect(image).area() > 0.0) && covers_part_of(path, FillRule::NonZero, image);
        let over = PathData::new(regions.iter().filter(|path| covers(path)).flat_map(|path| path.subpaths.iter().cloned()).collect());
        if over.is_empty() {
            return;
        }
        let own = self.clip.clone().unwrap_or_else(|| shapes::rectangle(image));
        let op = po::BoolOp::Difference;
        match po::try_boolean(&own, FillRule::NonZero, &over, FillRule::NonZero, op, po::DEFAULT_PRECISION) {
            Ok(rest) if !rest.is_empty() => self.clip = Some(rest),
            Err(_) => self.clip = Some(area.outline()),
            Ok(_) => {}
        }
    }

    /// Names the spot plates of its image, when that has any, as `resolve` says: `None` keeps a
    /// plate's name, and a swatch the document can't take (`Some(None)`) mixes its plate into the
    /// process inks, as a name no spot plate can have does.
    fn rename_spots(&mut self, mut resolve: impl FnMut(&str) -> Option<Option<String>>) -> Result<()> {
        if !self.blob.is_separated() {
            return Ok(());
        }
        let takes = |name: &String| name.len() <= MAX_NAME && !PROCESS_PLATES.contains(&name.as_str());
        let names: Vec<(String, Option<String>)> =
            self.blob.spot_plates().into_iter().filter_map(|(key, _)| resolve(&key).map(|name| (key, name.filter(takes)))).collect();
        if names.is_empty() {
            return Ok(());
        }
        let plates = self.blob.try_separated().map_err(|e| EngineError::Other(e.to_string()))?;
        let Some(image) = plates else { return Ok(()) };
        let mut kept: Vec<InkPlate> = vec![];
        let mut places: HashMap<String, usize> = HashMap::new();
        for plate in image.spots() {
            let name = match names.iter().find(|(key, _)| *key == plate.name) {
                Some((_, Some(name))) => name.clone(),
                Some((_, None)) => {
                    self.mixed_spots = true;
                    continue;
                }
                None => plate.name.clone(),
            };
            // Art of two placed files in one ink is drawn on one plate ([`FlattenedSpots::of`]). Other
            // plates can still take the name of one swatch. Art knocks out the ink under it on both,
            // so a pixel that both print on holds their sum.
            match places.get(&name).and_then(|&at| kept.get_mut(at)) {
                Some(same) => same.data.iter_mut().zip(&plate.data).for_each(|(a, b)| *a = a.saturating_add(*b)),
                None => {
                    places.insert(name.clone(), kept.len());
                    kept.push(InkPlate { name, ..plate.clone() });
                }
            }
        }
        let own = |name: &str| !matches!(names.iter().find(|(key, _)| key == name), Some((_, None)));
        let process = PROCESS_PLATES.iter().map(|ink| {
            let data = image.coverage_as(ink, &own, &|p| p.cmyk);
            InkPlate { name: (*ink).into(), cmyk: [0.0; 4], data }
        });
        let plates = process.chain(kept).collect();
        self.blob = Separated::new(image.width, image.height, plates)
            .and_then(|image| ImageBlob::separated_tiff(&image, None, &[]))
            .ok_or_else(|| EngineError::Other(SEPARATED_IMAGE.into()))?;
        Ok(())
    }
}

/// The error given when an image with spot plates can't be written.
const SEPARATED_IMAGE: &str = "Flatten Transparency: an image with spot plates can't be written";

/// What surrounds a group's image.
#[derive(Default)]
pub struct Around {
    /// What the image is clipped to.
    clip: Option<PathData>,
    /// The opaque image can cover gaps in its art inside `clip`, so it is clipped to the pixels the
    /// art paints too.
    gapped: bool,
    /// `clip` is the outline of all the art in the image ([`Area::outlines_art`]).
    outlines_art: bool,
    /// The edges it shares with the opaque regions over it.
    edges: Option<SharedEdges>,
}

/// The flattening of `roots` with `o`; `render` renders the images (the preview only needs where
/// they go). Fails on cancellation, when a stroke in a group it flattens cannot be outlined and
/// the object reaches an output region (or `regions` is `None`), or when an image can't be encoded.
pub fn plan(src: &Document, roots: &[NodeId], o: &FlattenOptions, render: bool, regions: Option<&[Rect]>) -> Result<Plan> {
    plan_noting(src, roots, o, render, regions, regions, false)
}

/// Plan placed Repeat sources without combining their copies across unselected artwork.
pub fn plan_placed_sources(src: &Document, roots: &[NodeId], o: &FlattenOptions, render: bool) -> Result<Plan> {
    plan_noting(src, roots, o, render, None, None, true)
}

/// [`plan`], with images that couldn't be decoded noted where they are missing on `note_regions`
/// (anywhere when `None`) instead of on the output regions.
fn plan_noting(
    src: &Document,
    roots: &[NodeId],
    o: &FlattenOptions,
    render: bool,
    regions: Option<&[Rect]>,
    note_regions: Option<&[Rect]>,
    preserve_source_order: bool,
) -> Result<Plan> {
    let _brushes = crate::outline::OneBrushLimit::hold();
    // Colorized images Preserve Overprints keeps, found among the objects themselves: art drawn
    // from elsewhere (symbols, placed documents) stays transparency. A white of a converted spot ink is
    // paper white here too.
    let white = vectorcraft_doc::overprint::DiscardWhite::printing(src, |ink| !o.converted_spots.contains(ink));
    let (mut kept_colorize, mut pixels) = (std::collections::HashMap::new(), std::collections::HashMap::new());
    for &id in roots {
        o.overprinting_colorize_of(src, id, &white, &mut pixels, &mut kept_colorize);
    }
    // An image whose plates other art reaching it prints on stays transparency: made opaque, its
    // white pixels would hide that ink.
    if !kept_colorize.is_empty() {
        // Transparency outside the objects being flattened counts too; the images kept are not.
        let source = FlattenOptions { overprinting_colorize: kept_colorize.clone(), ..o.clone() };
        let drawn = without_clear_art(src);
        let transparent = |n: &Node| source.shows_transparency(&drawn, n);
        let painters = super::options::Painters::of(&drawn, o.converts_process, &o.converted_spots, &transparent);
        let mut shared = vec![];
        for id in kept_colorize.keys() {
            vectorcraft_doc::cancel::check()?;
            if src.node(*id).is_none_or(|n| painters.share_plates_with(n)) {
                shared.push(*id);
            }
        }
        for id in shared {
            kept_colorize.remove(&id);
        }
    }
    // A flattened group composited over an object shows the colorized images of that object that
    // reach the group's output as they are, so those images stay transparency too, and the
    // flattening is planned again without them. After a pass that changes the plan, the rasters
    // are rendered only once the plan stops changing.
    let mut draw = render;
    loop {
        // A live object with a stroke that can't be outlined is left for the plan to report.
        let options = FlattenOptions { overprinting_colorize: kept_colorize.clone(), ..o.clone() };
        let (plan, backdrops) =
            effects::keeping_failed_outlines(|| plan_keeping(src, roots, &options, draw, regions, note_regions, preserve_source_order))?;
        let before = kept_colorize.len();
        for (n, extent) in backdrops.iter().filter_map(|(id, extent)| src.node(*id).map(|n| (n, *extent))) {
            n.walk(&mut |c| {
                if reach(c).is_some_and(|r| r.x0 <= extent.x1 && extent.x0 <= r.x1 && r.y0 <= extent.y1 && extent.y0 <= r.y1) {
                    kept_colorize.remove(&c.id);
                }
            });
        }
        let settled = kept_colorize.len() == before;
        if settled && draw == render {
            return Ok(plan);
        }
        draw = render && settled;
    }
}

/// Draw the overprinting art `nodes` of `plate`, a plate of PostScript separations
/// ([`FlattenOptions::plate`]), over the ink it leaves as it is
/// ([`vectorcraft_doc::overprint::darken_uneven_overprints`]). Brushed strokes do so as they are
/// drawn ([`vectorcraft_doc::BrushPlate::drawn`]).
fn darken_plate_nodes<'a>(plate: &Document, nodes: impl Iterator<Item = &'a mut Arc<Node>>) {
    let brushes = BrushLookup::default();
    for n in nodes {
        vectorcraft_doc::overprint::darken_uneven_overprints(n, &plate.images, &|st| brushes.stroke(plate, st).is_some());
    }
}

/// Do brushed strokes of `n`, art of `plate` after [`darken_plate_nodes`], overprint, or the art of
/// its brushes, looked up in `brushes`? They show the ink under them as they are drawn.
fn darkens_as_drawn(plate: &Document, brushes: &BrushLookup, n: &Node) -> bool {
    let overprints = |st: &vectorcraft_doc::StrokeLayer| {
        brushes.stroke(plate, st).is_some_and(|b| st.overprint || b.art().into_iter().any(vectorcraft_doc::overprint::any_overprints))
    };
    let mut found = false;
    n.walk(&mut |n| {
        found |= n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(st) if overprints(st)));
    });
    found
}

/// [`darken_plate_nodes`] for art that is in no document.
fn darkened_nodes(plate: &Document, nodes: Vec<Node>) -> Vec<Node> {
    let mut nodes: Vec<Arc<Node>> = nodes.into_iter().map(Arc::new).collect();
    darken_plate_nodes(plate, nodes.iter_mut());
    nodes.into_iter().map(Arc::unwrap_or_clone).collect()
}

/// `plate` with the overprinting art of its layers, symbols and patterns darkened
/// ([`darken_plate_nodes`]).
fn darkened_plate(plate: &Document) -> Document {
    let mut out = plate.clone();
    let symbols = out.symbols.iter_mut().map(|s| &mut s.art);
    let tiles = out.patterns.iter_mut().flat_map(|p| p.color_roots_mut());
    darken_plate_nodes(plate, out.layers.iter_mut().chain(symbols).chain(tiles));
    out
}

/// Why an object with a geometry effect that could not be applied in full is not flattened.
pub const EFFECT_INCOMPLETE: &str = "Flatten Transparency: a geometry effect could not be applied in full";

/// What `evaluate` gives, and whether a geometry effect in it could not be applied in full, which
/// only counts with [`FlattenOptions::whole_effects`].
fn noting_incomplete<T>(o: &FlattenOptions, evaluate: impl FnOnce() -> T) -> (T, bool) {
    if o.whole_effects { effects::noting_incomplete_effects(evaluate) } else { (evaluate(), false) }
}

/// Which of the objects in the layer of `d`, copies of objects `ids` of `src`, show a geometry effect
/// that [`effects::bake_isolated_document`], given `faces`, could not apply in full, when it left one of
/// them incomplete. Each is baked on its own, and again without its art that does not show
/// ([`drop_hidden_art`]) when that fails. Those that then bake in full lose that art in `d`, whose effects
/// could otherwise take the limits that the rest needs. Those that bake in full alone can still reach a
/// limit that they share: the ones past it count ([`note_past_shared_limit`]).
fn incomplete_roots(d: &mut Document, src: &Document, ids: &[NodeId], faces: &[bool], o: &FlattenOptions) -> Vec<bool> {
    let mut probe = isolated_doc(d, vec![]);
    let mut fails = |n: &Arc<Node>, faces: bool| {
        if let Some(children) = probe.layers.first_mut().and_then(|l| Arc::make_mut(l).children_mut()) {
            *children = vec![n.clone()];
        }
        effects::noting_incomplete_effects(|| effects::bake_isolated_document(&probe, &[faces])).1
    };
    let mut roots: Vec<Arc<Node>> = d.layers.first().and_then(|l| l.children()).cloned().unwrap_or_default();
    let mut incomplete: Vec<bool> = roots
        .iter_mut()
        .zip(ids.iter().zip(faces))
        .map(|(root, (&id, &faces))| {
            // This bake visits clipping children but does not place symbols or bake mask art separately.
            if !effects::needs_bake(root) || !fails(root, faces) {
                return false;
            }
            let mut shown = (**root).clone();
            drop_hidden_art(&mut shown, clear_shape(src, id));
            let shown = Arc::new(shown);
            if fails(&shown, faces) {
                return true;
            }
            *root = shown;
            false
        })
        .collect();
    // A distorted Repeater that does not show takes nothing from the shared limits, and one past them does
    // not count.
    let written = effects::WrittenArt { hidden: true, ..Default::default() };
    for ((root, &id), _) in roots.iter_mut().zip(ids).zip(&incomplete).filter(|(_, incomplete)| !**incomplete) {
        if effects::holds_distorted_repeater(d, root, written) {
            drop_hidden_art(Arc::make_mut(root), clear_shape(src, id));
        }
    }
    let clip_bounds = |id: NodeId| {
        let (region, _) = effects::clip_outline(src.node(id)?.clipping_path()?)?;
        PathData::from_bezpath(&region).bounds()
    };
    let mut known: HashMap<NodeId, Option<Rect>> = HashMap::new();
    let mut clip_bounds = |id: NodeId| *known.entry(id).or_insert_with(|| clip_bounds(id));
    let symbols = d.symbol_boxes();
    let reaches = roots.iter().zip(ids).map(|(root, &id)| {
        let shows = !shows_nothing(src, id, root) || (src.is_visible(id) && clear_shape(src, id).shows());
        let own = craft_geom::union_opt(reach(root), placed_bounds(root, &symbols)).filter(|_| shows)?;
        let clipped = clip_ancestors(src, id).into_iter().try_fold(own, |r, clip| clip_bounds(clip).map(|b| r.intersect(b)))?;
        (clipped.area() > 0.0).then_some(clipped)
    });
    let reaches: Vec<Option<Rect>> = reaches.collect();
    drop(symbols);
    note_past_shared_limit(d, &roots, &reaches, faces, &mut incomplete, o);
    if let Some(children) = d.layers.first_mut().and_then(|l| Arc::make_mut(l).children_mut()) {
        *children = roots;
    }
    incomplete
}

/// The visual bounds of the visible art of `n`, its symbol instances measured by their art in `symbols`.
fn placed_bounds(n: &Node, symbols: &vectorcraft_doc::SymbolBoxes) -> Option<Rect> {
    if !n.visible || n.is_guide() {
        return None;
    }
    match &n.kind {
        NodeKind::Group { children, clip: false } | NodeKind::Layer { children, clip: false, .. } => {
            children.iter().fold(None, |acc, c| craft_geom::union_opt(acc, placed_bounds(c, symbols)))
        }
        _ => n.visual_bounds_with(symbols),
    }
}

/// The symbols that `n` draws, also those in the steps of blends, which show hidden keys. The symbols in
/// opacity masks are left out. `None` when the steps hold more than `left` objects.
fn drawn_symbols(n: &Node, left: &Cell<usize>) -> Option<HashSet<String>> {
    let names = std::cell::RefCell::new(HashSet::new());
    let note = |n: &Node| {
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => names.borrow_mut().extend([symbol.clone()]),
            NodeKind::Text(t) => names.borrow_mut().extend(t.runs.iter().filter_map(|run| Some(run.inline.as_ref()?.symbol.clone()))),
            _ => {}
        }
        false
    };
    if any_shown(n, &note, left) {
        return None;
    }
    Some(names.into_inner())
}

/// Add to `incomplete` those of `roots`, objects of `d` whose effects apply in full on their own, that are
/// past a limit that the objects of one bake share. Objects that show transparency take the limit first,
/// then those that flatten with them ([`flatten_groups`]), since other opaque objects stay, and last those
/// that do not show: `reaches` gives where each shows. Geometry effects are no transparency: baking
/// replaces them with their art.
fn note_past_shared_limit(d: &Document, roots: &[Arc<Node>], reaches: &[Option<Rect>], faces: &[bool], incomplete: &mut [bool], o: &FlattenOptions) {
    fn keep_raster_effects(n: &mut Node) {
        n.appearance.effects.retain(|e| effects::is_raster(&e.id));
        n.appearance.items.iter_mut().for_each(|row| row.effects_mut().retain(|e| effects::is_raster(&e.id)));
        n.children_mut().into_iter().flatten().for_each(|c| keep_raster_effects(Arc::make_mut(c)));
    }
    let symbols_in = |n: &Node| drawn_symbols(n, &Cell::new(MAX_STEP_NODES));
    let shows_transparency = |n: &Node| {
        let mut n = n.clone();
        keep_raster_effects(&mut n);
        o.shows_transparency(d, &n) || o.draws_see_through_image(&n) || shows_transparent_tiles(d, &n, o)
    };
    if incomplete.iter().filter(|incomplete| !**incomplete).count() < 2 {
        return;
    }
    // The symbols whose art shows transparency, that of the symbols in it included. Instances draw the art
    // also when its root is hidden.
    let symbols: Vec<_> = d.symbols.iter().map(|s| (s.name.as_str(), vectorcraft_doc::symbol_overrides::root_shown(&s.art))).collect();
    let holds: Vec<_> = symbols.iter().map(|(name, art)| (*name, symbols_in(art))).collect();
    let mut clear: HashSet<&str> = symbols.iter().filter(|(_, art)| shows_transparency(art)).map(|(name, _)| *name).collect();
    // Art with too many objects in the steps of its blends to look at counts as see-through.
    let any_clear =
        |names: Option<&HashSet<String>>, clear: &HashSet<&str>| names.is_none_or(|names| names.iter().any(|name| clear.contains(name.as_str())));
    loop {
        let before = clear.len();
        for (name, inner) in &holds {
            if any_clear(inner.as_ref(), &clear) {
                clear.insert(*name);
            }
        }
        if clear.len() == before {
            break;
        }
    }
    let shows_clear = |n: &Node| any_clear(symbols_in(n).as_ref(), &clear);
    let see_through = |(n, reach): (&Arc<Node>, &Option<Rect>)| reach.is_some() && (shows_transparency(n) || shows_clear(n));
    let see_through: Vec<bool> = roots.iter().zip(reaches).map(see_through).collect();
    let mut flattened = see_through.clone();
    // A cancelled sweep leaves the order as it is: the plan stops before it is used.
    for g in flatten_groups(reaches, reaches, &see_through, 0.0).unwrap_or_default() {
        if g.iter().any(|&i| see_through[i]) {
            g.into_iter().for_each(|i| flattened[i] = true);
        }
    }
    let mut whole: Vec<usize> = (0..roots.len()).filter(|&i| !incomplete[i]).collect();
    whole.sort_by_key(|&i| (reaches[i].is_none(), !see_through[i], !flattened[i]));
    let faces: Vec<bool> = whole.iter().map(|&i| faces[i]).collect();
    let probe = isolated_doc(d, whole.iter().map(|&i| (*roots[i]).clone()).collect());
    for (i, past_limit) in whole.into_iter().zip(effects::incomplete_in_isolated_document(&probe, &faces)) {
        incomplete[i] = past_limit;
    }
}

/// Bake whole roots first to preserve their share of the bake budget, then restore paint order.
fn bake_whole_roots_first(mut d: Document, faces: &[bool], incomplete: &[bool]) -> Document {
    let Some(children) = d.layers.first_mut().and_then(|l| Arc::make_mut(l).children_mut()) else { return d };
    let mut order: Vec<_> = (0..children.len()).collect();
    order.sort_by_key(|&i| incomplete[i]);
    let faces: Vec<_> = order.iter().map(|&i| faces[i]).collect();
    *children = order.iter().map(|&i| children[i].clone()).collect();
    let mut d = effects::bake_isolated_document(&d, &faces).unwrap_or(d);
    if let Some(children) = d.layers.first_mut().and_then(|l| Arc::make_mut(l).children_mut()) {
        let mut restored: Vec<_> = order.into_iter().zip(std::mem::take(children)).collect();
        restored.sort_unstable_by_key(|&(i, _)| i);
        children.extend(restored.into_iter().map(|(_, child)| child));
    }
    d
}

/// Whether the clipping path of a clip group or clipping layer around object `id` of `src`, which cuts
/// the flat art of the object, has a geometry effect that could not be applied in full. `known` keeps
/// what each path gave, and `paths` which path each clip has.
fn clip_incomplete(src: &Document, id: NodeId, paths: &mut vectorcraft_doc::ClippingPathCache, known: &mut HashMap<NodeId, bool>) -> bool {
    clips_count()
        && src.ancestry(id).unwrap_or_default().windows(2).any(|pair| {
            let Some(clip) = paths.get(src, pair[0]) else { return false };
            // The clipping path itself is not clipped art.
            clip != pair[1]
                && *known.entry(clip).or_insert_with(|| {
                    let Some(clip) = src.node(clip) else { return false };
                    let mut left = vectorcraft_doc::MAX_SYMBOL_NODES;
                    effects::noting_incomplete_effects(|| clip_outline_path(clip, &mut left)).1
                })
        })
}

/// `src` without the fills of open paths that it hides, in the amounts of one ink when `plate`.
fn drawn_document(src: &Document, plate: bool) -> Cow<'_, Document> {
    let drawn = src.with_open_fills_hidden();
    if plate { Cow::Owned(darkened_plate(&drawn)) } else { drawn }
}

/// Counts the effects left incomplete in `d` when its symbols have effects to bake: the bake of `d` leaves
/// its instances as they are, and the images made of them draw those effects.
fn count_effects_in_symbols(d: &Document) {
    if d.symbols.iter().any(|s| effects::needs_bake(&s.art)) {
        effects::count_effects_left_incomplete(d);
    }
}

/// What a bake that lost the spot inks of gradient strokes in the objects `lossy` of `src` changed about the inks
/// of each of `roots`, for the objects that show on `pages` (anywhere when `None`), and whether one of them shows
/// on none. Art that `src` doesn't hold itself, such as that of a pattern, can show in any of the roots.
fn baked_stroke_inks(src: &Document, roots: &[NodeId], lossy: &[NodeId], pages: Option<&[Rect]>) -> (Vec<InkNotes>, bool) {
    let lost = InkNotes { lost: true, shifted: false };
    let (mut inks, mut elsewhere) = (vec![InkNotes::default(); roots.len()], false);
    if lossy.is_empty() {
        return (inks, elsewhere);
    }
    let places: HashMap<NodeId, usize> = roots.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    for id in lossy {
        let Some(n) = src.node(*id) else {
            inks.fill(lost);
            break;
        };
        let around = src.ancestry(*id).unwrap_or_default();
        let Some(noted) = around.iter().find_map(|a| places.get(a)).and_then(|i| inks.get_mut(*i)) else { continue };
        if *noted == lost {
            continue;
        }
        if src.is_visible(*id) && !OutlineOutput::new(pages, src, *id).misses_with_masks(src, n) {
            *noted = lost;
        } else {
            elsewhere = true;
        }
    }
    (inks, elsewhere)
}

/// [`plan_noting`] with `o`'s [`FlattenOptions::overprinting_colorize`] as it is. → the plan, and
/// the objects flattened groups are composited over, each with the area the group's output covers.
fn plan_keeping(
    src: &Document,
    roots: &[NodeId],
    o: &FlattenOptions,
    render: bool,
    regions: Option<&[Rect]>,
    note_regions: Option<&[Rect]>,
    preserve_source_order: bool,
) -> Result<(Plan, Vec<(NodeId, Rect)>)> {
    #[cfg(test)]
    PLANS.with(|n| n.set(n.get() + 1));
    let _source_fonts = vectorcraft_doc::placed_document::PlacedCompositeFonts::enter(!src.composite_fonts.is_empty());
    let _brushes = KeptBrushes::join(false);
    // Art that draws nothing is no transparency, so an object that holds no other stays as it is.
    let mut tmp = isolated_roots(src, roots, o.in_layers);
    DrawnDefinitions::of(src).put(&mut tmp);
    let tmp = tmp.with_open_fills_hidden();
    let mut tmp = crate::plates::with_brush_art(&tmp).into_owned();
    // Effects and envelopes replace the placed documents in them with their files' art, whose
    // colors name the files' swatches and whose strokes name the files' brushes. A spot ink that this
    // document defines in another color is told apart too: it is in process inks in the end, with a warning.
    tmp.separate_all_placed_swatches();
    vectorcraft_brush::scope_placed_brushes(&mut tmp);
    let reads = tmp.nest_placed_reads();
    // Geometry effects first: what is left on the art are raster effects. The planner reads the files of
    // the placed documents that stay and bakes their art itself. The groups and layers around
    // each root, which `tmp` leaves out, choose between the image and the faces of rendered 3D effects.
    let faces: Vec<bool> = roots.iter().filter_map(|id| src.node(*id)).map(|n| effects::has_paths_only_effects_around(src, n)).collect();
    if render && !o.whole_effects {
        count_effects_in_symbols(&tmp);
    }
    // Where only an export reports it, an effect left incomplete is counted: a writer gets the baked art.
    let bake = || effects::counting_incomplete_bakes(|| effects::bake_isolated_document(&tmp, &faces));
    let ((baked, failed), mut lossy) = effects::finding_gradient_meshes(meshes_lose_inks, || noting_incomplete(o, bake));
    // Stop here when canceled: a bake that stopped early is not an effect that failed.
    vectorcraft_doc::cancel::check()?;
    let mut incomplete = vec![false; roots.len()];
    let baked = if failed {
        incomplete = incomplete_roots(&mut tmp, src, roots, &faces, o);
        let (baked, found) = effects::finding_gradient_meshes(meshes_lose_inks, || bake_whole_roots_first(tmp, &faces, &incomplete));
        lossy = found;
        baked
    } else {
        baked.unwrap_or(tmp)
    };
    let (baked_inks, baked_elsewhere) = baked_stroke_inks(src, roots, &lossy, note_regions);
    let placed_swatches = baked.private_placed_swatches().clone();
    // The art of placed files names a converted ink by the private name of its swatch.
    let mut own = o.clone();
    own.converted_spots.extend(placed_swatches.iter().filter(|(_, w)| o.converted_spots.contains(&w.name)).map(|(key, _)| key.clone()));
    let o = &own;
    let art: Vec<Node> = baked.layers[0].children().into_iter().flatten().map(|a| (**a).clone()).collect();
    let mut resources = baked.clone();
    // Mounted resource definitions are not destination swatches. Resolve only definitions
    // linked by output regions, after all placements have been inspected.
    resources.swatches = src.swatches.clone();
    resources.swatch_groups = src.swatch_groups.clone();
    let mut sc = Scratch::new(resources, o.clone());
    sc.alias_swatches = true;
    sc.placed_swatches = placed_swatches;
    sc.painted_clips = painted_clips(src, roots);
    sc.note_regions = note_regions.map(<[Rect]>::to_vec);
    sc.inks_elsewhere = baked_elsewhere;
    let (plain, diagnostics): (Vec<_>, Vec<_>) = art
        .iter()
        .zip(roots)
        .zip(incomplete.iter_mut().zip(baked_inks))
        .map(|((n, &id), (incomplete, baked_inks))| {
            // This bakes the effects in the art of symbols, live objects and placed documents.
            let ((mut plain, failed), inks) =
                noting_inks(|| noting_incomplete(o, || sc.plain_root(n, src, id, Some(OutlineOutput::new(regions, src, id)))));
            *incomplete |= failed;
            // What is made of the objects in a group has their options already.
            if let Some(source) = src.node(id).filter(|s| is_wrap_object(s) || !holds_objects(s)) {
                carry_wrap(source, &mut plain);
            }
            let refused = (std::mem::take(&mut sc.live_refused), std::mem::take(&mut sc.symbols_refused));
            (plain, ((sc.outline_error.take(), inks.and(baked_inks)), refused))
        })
        .unzip();
    let (outlined, refused): (Vec<_>, Vec<_>) = diagnostics.into_iter().unzip();
    let (mut outline_errors, inks): (Vec<_>, Vec<InkNotes>) = outlined.into_iter().unzip();
    let (live_refused, symbols_refused): (Vec<_>, Vec<_>) = refused.into_iter().unzip();
    // From here on, tiles are only looked at: the rasters draw `baked`.
    sc.inspect_patterns();
    drop(reads);
    sc.refresh_image_alpha();
    // The files of all placed documents have been read.
    sc.o.spot_plates = spots::printed_spots(&baked, &sc.placed_swatches, o);
    let o = &sc.o;
    // Each object as its clip groups and clipping layers show it, and whether one of those has a
    // clipping path that makes too many objects to know its region.
    let mut clip_outlines = ClipOutlines::default();
    let budgets = (&mut sc.symbol_nodes_left, &mut sc.unshown_nodes_left);
    let (clipped, clip_refused) = clipped_roots(src, roots, &plain, regions, &mut clip_outlines, budgets);
    let reaches: Vec<Option<Rect>> = plain.iter().zip(&clipped).map(|(n, c)| reach(n).zip(reach(c)).map(|(a, b)| a.intersect(b))).collect();
    for (i, error) in outline_errors.iter_mut().enumerate().filter(|(i, _)| clip_refused[*i]) {
        let shows = |r: Rect| r.area() > 0.0 && shows_in_known_clips(src, roots[i], r, &clip_outlines);
        let on_pages = |r: Rect| regions.map_or_else(|| shows(r), |rs| rs.iter().any(|page| shows(r.intersect(*page))));
        if error.is_none() && !shows_nothing(src, roots[i], &plain[i]) && reaches[i].is_some_and(on_pages) {
            *error = Some(EngineError::Other(TOO_MANY_LIVE_OBJECTS.into()));
        }
    }
    let mut clips = HashMap::new();
    for (i, (error, incomplete)) in outline_errors.iter_mut().zip(&mut incomplete).enumerate() {
        let id = roots[i];
        let shows = || !shows_nothing(src, id, &plain[i]) || (src.is_visible(id) && clear_shape(src, id).shows());
        *incomplete = o.whole_effects && shows() && (*incomplete || clip_incomplete(src, id, &mut clip_outlines.paths, &mut clips));
        if *incomplete && error.is_none() {
            *error = Some(EngineError::Other(EFFECT_INCOMPLETE.into()));
        }
    }
    // Baking the art placed documents show can have added images. Unexpanded live art has unknown transparency.
    let see_through: Vec<bool> = plain
        .iter()
        .zip(live_refused)
        .map(|(n, refused)| refused || o.shows_transparency(&sc.doc, n) || o.draws_see_through_image(n) || shows_transparent_tiles(&sc.doc, n, o))
        .collect();
    let cmyk = src.color_mode == ColorMode::Cmyk;
    // The Flattener Preview's transparent objects include the colorized images kept in their ink.
    let source = FlattenOptions { overprinting_colorize: Default::default(), ..o.clone() };
    let transparent = roots.iter().zip(plain.iter().zip(&see_through)).filter(|(_, (n, t))| **t || source.shows_transparency(&sc.doc, n));
    let stroke_inks = roots.iter().copied().zip(inks).filter(|(_, inks)| *inks != InkNotes::default()).collect();
    let mut out = Plan {
        stroke_inks,
        inks_elsewhere: sc.inks_elsewhere,
        flat: vec![],
        kept: vec![],
        work: vec![],
        transparent: transparent.map(|(id, _)| *id).collect(),
        swatches: vec![],
        output_regions: regions.map(<[Rect]>::to_vec),
    };
    // On a plate, an overprint is no transparency by itself, so art that only overprints stays
    // live. Where it flattens and leaves ink under it as it is, the art under it flattens too.
    let mut joining = see_through.clone();
    let (plain, art, baked) = if o.plate {
        let mut drawn = darkened_plate(&baked);
        drawn.brush_plate = drawn.brush_plate.as_ref().map(vectorcraft_doc::BrushPlate::drawn);
        let plain = darkened_nodes(&baked, plain);
        let brushes = BrushLookup::default();
        // The parts of an overprinting gradient that leave ink are clear now.
        joining
            .iter_mut()
            .zip(&plain)
            .for_each(|(joins, n)| *joins |= reads_backdrop(n) || o.shows_transparency(&baked, n) || darkens_as_drawn(&baked, &brushes, n));
        (plain, darkened_nodes(&baked, art), drawn)
    } else {
        (plain, art, baked)
    };
    let shared_wrap = |g: &[usize]| shared_by_wrap_objects(g.iter().map(|&i| &plain[i]));
    let outlines = |g: &[usize]| {
        let (mut out, keeps_wrap) = (vec![], shared_wrap(g).is_some());
        g.iter().for_each(|&i| unpainted_paths(&plain[i], false, &mut out));
        out.iter_mut().for_each(|(_, wraps)| *wraps &= keeps_wrap);
        out
    };
    // Baking above stopped early when cancelled; each group is a place to stop (a plan changes nothing).
    vectorcraft_doc::cancel::check()?;
    let reads: Vec<bool> = plain.iter().map(reads_backdrop).collect();
    let (groups, mut clear) = groups_around_clear(src, roots, &plain, (&reaches, &reads), &joining, o)?;
    let edited = if o.in_layers { roots.iter().map(|id| src.is_edited_apart(*id)).collect() } else { vec![] };
    let tops = GroupTops { edited, ..GroupTops::new(&groups, &reaches, o)? };
    // The fills of clipping paths go behind the art as the canvas shows them.
    let as_drawn = drawn_document(src, o.plate);
    let several = groups.iter().any(|g| g.len() > 1);
    let queued = if preserve_source_order {
        placed_runs(src, roots, (&reaches, &reads), groups, &mut clear, o)?
    } else {
        groups.into_iter().map(|group| (group, false)).collect()
    };
    let several = several || !clear.staying.is_empty();
    let places = several.then(|| Places::new(src, roots, &reaches, &reads, &clear.staying, o)).transpose()?;
    let mut queue: Vec<_> = queued.into_iter().rev().map(|(g, keep_layer_alpha)| Part { g, keep_layer_alpha, carried: None }).collect();
    // What flattens with one of these stays in its layer: the clip groups that hold the art of
    // clipping layers, and the layers that flatten with transparency of their own.
    let own = |id: &NodeId| o.in_layers && src.node(*id).is_some_and(|n| n.is_layer() && n.shows_own_transparency());
    let layered: Vec<NodeId> = roots.iter().copied().filter(|id| o.clip_layer_groups.contains(id) || own(id)).collect();
    // An export puts no art back in layers.
    let opaque_apart = o.in_layers.then_some(see_through.as_slice());
    let spot_swatches = spot_names(src, &sc.placed_swatches, &o.converted_spots);
    let mut backdrops = vec![];
    // What [`colored_cells`] found for the images looked at, by their bytes.
    let file_colors = std::cell::RefCell::new(HashMap::new());
    // The outlines of the clipping paths around those images, and how many lines the others can have.
    let image_clips = std::cell::RefCell::new((HashMap::new(), MAX_LINES));
    let fading_art = Fades::new(o.ink_images || o.plate);
    let pixels = SeeThroughPixels::default();
    // The sizes of the symbols that the images draw.
    let symbols = baked.symbol_boxes();
    while let Some(Part { g, keep_layer_alpha, carried }) = queue.pop() {
        vectorcraft_doc::cancel::check()?;
        let layer_options;
        let o = if keep_layer_alpha && !o.preserve_alpha {
            layer_options = FlattenOptions { preserve_alpha: true, ..o.clone() };
            &layer_options
        } else {
            o
        };
        // A plate of PostScript separations holds the amounts of one ink, as an ink image does of four.
        let inks = o.ink_images || o.plate;
        let tiled = |i: usize| o.over_white.is_some() && shows_transparent_tiles(&sc.doc, &plain[i], o);
        let see_through_image = |i: usize| o.over_white.is_some() && o.draws_see_through_image(&plain[i]);
        let fades_out = |i: usize| see_through_image(i) || (inks && fades_by_image(&plain[i])) || tiled(i);
        let tiles = g.iter().any(|&i| tiled(i));
        let fading = tiles || g.iter().any(|&i| fades_out(i));
        // Over bare paper the file writes the images as they look.
        let mut painted_under = vec![];
        if fading
            && !tiles
            && g.iter().all(|&i| {
                let around: Vec<&Node> = clip_ancestors(src, roots[i]).into_iter().filter_map(|c| src.node(c)).collect();
                let anywhere = Rect::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY);
                !o.shows_transparency(&sc.doc, &plain[i])
                    && !around.iter().any(|c| clip_paints(c))
                    && around
                        .iter()
                        .try_fold(anywhere, |shown, c| bounds_in_clip(c, shown))
                        .is_none_or(|shown| images_over_paper(&plain[i], src, o, shown, &mut painted_under))
            })
        {
            out.kept.extend(g.iter().map(|&i| roots[i]));
            continue;
        }
        // Where the file writes clear pixels white, the raster is clipped to its art, so that it
        // hides nothing beside that art.
        let clip_art = fading && o.whitens_clear_pixels();
        // A group without a place that keeps the look of all its objects replaces only those that have
        // one, over the others, which are flattened on their own.
        let fit = |g: &[usize]| places.as_ref().map_or(Ok(None), |places| places.fit(g, o.preserve_alpha, &layered));
        let (mut g, under, place) = split_by_place(src, roots, g, &layered, opaque_apart, &|g| tops.crossed(g, &reaches), &fit)?;
        // Of the objects under the group, the document needs only those near it in the backdrop.
        let area = g.iter().filter_map(|&i| reaches[i]).reduce(|a, b| a.union(b)).map(|extent| clip_fill_area(extent, o));
        let in_document = places.as_ref().filter(|_| o.in_layers);
        if let Some(parts) = in_document.map_or(Ok(None), |places| clear.split(places, &g, &under))? {
            Part::queue_split(&mut queue, parts, keep_layer_alpha, carried);
            continue;
        }
        let below = Below { under: &under, carried: carried.as_deref() };
        let near = in_document.map_or_else(|| Ok(under.clone()), |places| area.map_or(Ok(vec![]), |area| places.near(below, area)))?;
        // Composited over white, the group covers what it is drawn over, so it is composited over
        // the fills of the clipping paths around it and the objects under it in the same kind of
        // layer. Composited over nothing, it keeps its alpha and they show through.
        let backdrop = !o.preserve_alpha;
        let on_page = |i: usize| src.in_knockout_page(roots[i]);
        let in_knockout = |i: usize| own_layers(src, roots[i], None).into_iter().fold(on_page(i), |knockout, a| a.knocks_out(knockout));
        let composites_plainly = || !g.iter().any(|&i| reads[i] || in_knockout(i));
        // Whether the art below the objects shows through them, in a knockout group too.
        let shows_below = || g.iter().all(|&i| !reads[i] && (!in_knockout(i) || knocked_out_art_shows(&sc.doc, &plain[i], o, &pixels)));
        // The backdrop does not have all that is between the objects, nor every look around them. Flat
        // art that keeps its opacity shows those.
        let hides_look = || match &places {
            Some(places) if o.in_layers && backdrop && !below.is_empty() && g.iter().any(|&i| see_through[i]) && shows_below() => {
                places.hides_look_of(&g, below, &near)
            }
            _ => Ok(false),
        };
        if hides_look()? {
            Part::queue_under(&mut queue, under, keep_layer_alpha, &carried);
            queue.push(Part { g, keep_layer_alpha: true, carried });
            continue;
        }
        // One piece of flat art hides the art below it in one way: whole, or as far as it paints.
        // Objects that differ flatten apart then, each keeping its opacity over that art. That leaves out
        // blend modes, which need the art they blend with, and a balance that makes images of all art.
        let with_top = |i: usize| {
            let (all, own) = (own_layers(src, roots[i], None), own_layers(src, roots[i], g.last().map(|&t| roots[t])).len());
            all[..all.len() - own].iter().fold(on_page(i), |knockout, a| a.knocks_out(knockout))
        };
        // Whether art below shows through object `i` where that hides it only as far as it paints. Flat art
        // that keeps its opacity can lie over any art of the document.
        let over_art = |i: usize| {
            let on = |r: Rect| near.iter().any(|&u| with_top(u) && reaches[u].is_some_and(|under| under.intersect(r).area() > 0.0));
            !backdrop || reaches[i].is_some_and(on)
        };
        if o.in_layers
            && o.balance > 0.0
            && g.iter().any(|&i| see_through[i])
            && !(backdrop && g.iter().any(|&i| reads[i]))
            && g.iter().any(|&i| over_art(i))
            && let Some(runs) = runs_by_knockout_shape(src, roots, &g, (&plain, &see_through), over_art, backdrop)
        {
            Part::queue_under(&mut queue, under, keep_layer_alpha, &carried);
            Part::queue_split(&mut queue, runs, true, carried);
            continue;
        }
        let shows_art_under = !backdrop && composites_plainly();
        let state = g.last().map(|&i| layer_state(src, roots[i]));
        let top = g.last().map(|&i| roots[i]);
        // A blend mode of a layer or group around the group alone would blend the art under it
        // twice.
        let blends = |i: usize| top.is_some_and(|t| own_layers(src, t, Some(roots[i])).iter().any(|a| a.blend != BlendMode::Normal));
        // Art under an opacity mask, effects or a knockout group is left out: the group can't draw it
        // as those do.
        let drawn_plainly = |i: usize| {
            own_layers(src, roots[i], top).iter().all(|a| !masked(a) && !has_effects(a) && !matches!(a.knockout, vectorcraft_doc::Knockout::On))
        };
        let drawn_under = |i: usize| backdrop && Some(layer_state(src, roots[i])) == state && !blends(i) && drawn_plainly(i);
        // The opaque images at the bottom stay as they are, with an image of the see-through art over
        // them, in a file that can hold both.
        let images = || {
            let opaque = |i: usize| {
                let around = || clip_ancestors(src, roots[i]).into_iter().filter_map(|c| src.node(c));
                !see_through[i] && drawn_under(i) && !knocks_out_around(src, roots[i]) && !reads_backdrop(&plain[i]) && !around().any(clip_paints)
            };
            let image = |i: usize, over: Rect| {
                let [line_art, gradients] = [o.line_art_ppi, o.gradient_ppi].map(|ppi| raster_scale(over, ppi));
                let sharper = o.downsamples_images.filter(|&limits| stays_sharper(line_art * 72.0, limits));
                let takes = |im: &ImageObject, blob: &ImageBlob, area: [Point; 4]| {
                    let pixels = || blob.pixel_size().unwrap_or((im.width, im.height));
                    if sharper.is_some_and(|limits| downsamples_image(im, pixels(), limits)) {
                        return false;
                    }
                    let mut found = file_colors.borrow_mut();
                    let cells = found.entry(Arc::as_ptr(&blob.bytes)).or_insert_with(|| colored_cells(blob, cmyk, o));
                    cells.as_ref().is_some_and(|cells| mostly_colored(cells, area))
                };
                // The image made of the flat art reaches a pixel further, in the largest it can have.
                let px = 1.0 / line_art.min(gradients);
                let r = over.inflate(2.0 * px, 2.0 * px);
                let shows = |clip: &Arc<Node>| {
                    let (known, most_lines) = &mut *image_clips.borrow_mut();
                    let outline = known.entry(clip.id).or_insert_with(|| clip_reach(clip, most_lines));
                    outline.as_ref().is_some_and(|(outline, rule)| outline.surrounds(r, *rule))
                };
                let shown = clip_ancestors(src, roots[i]).into_iter().filter_map(|c| src.node(c)?.clipping_path()).all(shows);
                shown && draws_image_under(&sc.doc, &plain[i], r, &takes)
            };
            images_below(&g, &reaches, opaque, image)
        };
        let stays = (o.keeps_images && below.is_empty() && !preserve_source_order).then(images).unwrap_or_default();
        let (stays, place) = place_after_images(&g, stays, place, &fit)?;
        out.kept.extend(g.iter().take(stays).map(|&i| roots[i]));
        let over = g.iter().filter(|&&i| knocks_out_around(src, roots[i])).map(|&i| (roots[i], &plain[i]));
        let over = hiding_below(&sc.doc, over, o, &pixels);
        let known = std::cell::RefCell::new(HashMap::new());
        let composites = |i: usize| drawn_under(i) && !(o.in_layers && removes(src, roots[i], top, &over, &known));
        let mut behind = in_document.zip(area).zip(g.last()).map_or_else(
            || Ok(near.clone()),
            |((places, area), &top)| places.backdrop((below, &near), &clear.staying, (top, place, area), backdrop.then_some(&composites)),
        )?;
        behind.extend(g.drain(..stays));
        Part::queue_under(&mut queue, under, keep_layer_alpha, &carried);
        // The objects under the group show in the document, and art that is not flattened can lie over
        // them there. The flat art covers only what replaces the group.
        let stays = in_document.map_or(stays, |_| behind.len());
        let composited: Vec<usize> = behind.into_iter().filter(|&i| composites(i)).chain(g.iter().copied()).collect();
        let below = composited.len() - g.len();
        composited_under(below);
        let extent = composited.iter().filter_map(|&i| reaches[i]).reduce(|a, b| a.union(b)).unwrap_or_default();
        let in_groups_around = needs_containers(src, &composited.iter().map(|&i| (roots[i], o.in_layers && reads[i])).collect::<Vec<_>>());
        // [`ClipFills::fills`] of the art last made.
        let clip_fills = std::cell::RefCell::new(vec![]);
        let knockout_page = composited.iter().any(|&i| on_page(i));
        // The art in paint order, and how many of its nodes hold only objects under the group.
        let mut shown = |nodes: &[Node]| -> InContainers {
            let mut behind = ClipFills { seen: HashSet::new(), area: clip_fill_area(extent, o), fills: vec![] };
            if in_groups_around {
                let contained = composited.iter().enumerate().map(|(k, &i)| {
                    let fills = backdrop.then_some(&mut behind);
                    let (art, _) = clipped_by_ancestors(&as_drawn, roots[i], &nodes[i], fills, &mut clip_outlines, &mut sc.symbol_nodes_left);
                    Contained::new(src, roots[i], top, k < below, art)
                });
                let contained = contained.collect();
                *clip_fills.borrow_mut() = behind.fills;
                return in_containers(contained, stays > 0 && !o.in_layers);
            }
            let (mut under, mut out) = (vec![], vec![]);
            for (k, &i) in composited.iter().enumerate() {
                let own = if k < below { own_layers(src, roots[i], top) } else { vec![] };
                let groups: Vec<&Node> = own.into_iter().filter(|a| !draws_as_is(a)).collect();
                // The fills of the clipping paths around such a layer or group are not in it: they go
                // behind it, in those around it.
                for (depth, around) in groups.iter().enumerate() {
                    let before = behind.fills.len();
                    let nothing = Node::group(around.id, vec![]);
                    let (fills, _) =
                        clipped_by_ancestors(&as_drawn, around.id, &nothing, Some(&mut behind), &mut clip_outlines, &mut sc.symbol_nodes_left);
                    if behind.fills.len() > before {
                        under.push((groups[..depth].to_vec(), fills));
                    }
                }
                let (n, _) = clipped_by_ancestors(
                    &as_drawn,
                    roots[i],
                    &nodes[i],
                    backdrop.then_some(&mut behind),
                    &mut clip_outlines,
                    &mut sc.symbol_nodes_left,
                );
                if k < below {
                    under.push((groups, n));
                } else {
                    out.push(n);
                }
            }
            *clip_fills.borrow_mut() = behind.fills;
            let mut all = in_groups(under, 0);
            let first = all.len();
            all.extend(out);
            InContainers { art: all.into_iter().map(Arc::new).collect(), first, staying: vec![] }
        };
        let ids: Vec<NodeId> = g.iter().map(|&i| roots[i]).collect();
        let wrap = shared_wrap(&g);
        let group = g.iter().any(|&i| see_through[i]).then(|| {
            let InContainers { art: plain, first, staying } = shown(&plain);
            // The objects under the group stay where they are, and so do their options.
            let wraps_from = wrap.map(|_| first);
            // The largest pixels the group can be drawn in.
            let px = 1.0 / raster_scale(extent, o.line_art_ppi.min(o.gradient_ppi).max(1.0));
            let grid = effects::PixelGrid { px, line: 72.0 / src.raster_ppi() };
            let spots = o.keeps_registration().then(|| SpotInks {
                doc: &baked,
                placed: &sc.placed_swatches,
                converted: &o.converted_spots,
                converts_all: !o.keeps_spots(),
                images: cmyk && !o.process_images && (o.makes_ink_images(src) || o.clips_opaque_images()),
                separated: o.spot_plates.inks.len(),
                conflicting_plates: o.spot_plates.conflict,
                names: o.spot_plates.inks.iter().map(|ink| ink.name.clone()).collect(),
            });
            let own_reach = || g.iter().filter_map(|&i| reaches[i]).reduce(|a, b| a.union(b));
            let (fills, others) = if o.in_layers { (clip_fills.take(), own_reach()) } else { (vec![], None) };
            let objects = if o.in_layers { staying } else { vec![] };
            let stays = Staying { nodes: usize::from(stays > 0) * first, objects, fills, others };
            let overprints = o.composited_overprints(&baked);
            let group = Art {
                plain: &plain.iter().map(|n| &**n).collect::<Vec<_>>(),
                stays: &stays,
                page_knockout: knockout_page,
                wraps_from,
                spots,
                cmyk,
                grid,
                clip_art,
                spot_swatches: &spot_swatches,
                overprints,
                type_block: matches!(g.as_slice(), [i] if matches!(art[*i].kind, NodeKind::Text(_))),
            };
            flatten_group(group, o).map(|flat| (flat, plain))
        });
        vectorcraft_doc::cancel::check()?;
        let Some((FlatGroup { regions: mut flat_regions, areas, covered: under_opaque, mixed: mixed_spots, erased, whole }, planned)) =
            group.flatten()
        else {
            // Transparent art that its clip groups or clipping layers hide entirely draws nothing:
            // it is removed. A symbol instance left as it is has no bounds of its own to tell that by.
            let hides = |i: usize| see_through[i] && !symbols_refused[i] && reach(&plain[i]).is_some() && reach(&clipped[i]).is_none();
            let (hidden, left): (Vec<usize>, Vec<usize>) = g.iter().partition(|&&i| hides(i));
            if let Some(error) = left.iter().copied().filter(|&i| see_through[i]).find_map(|i| outline_errors[i].take()) {
                return Err(error);
            }
            // The effect could have drawn the art, or the clipping path, where it shows.
            if hidden.iter().any(|&i| incomplete[i]) {
                return Err(EngineError::Other(EFFECT_INCOMPLETE.into()));
            }
            if let Some(&top) = hidden.last() {
                let (outlines, wrap) = (outlines(&hidden), shared_wrap(&hidden));
                let place = hidden.iter().copied().find(|&i| i == place).unwrap_or(top);
                out.flat.push(Flat {
                    roots: hidden.iter().map(|&i| roots[i]).collect(),
                    place: roots[place],
                    regions: vec![],
                    images: vec![],
                    replaced: vec![],
                    lines: None,
                    outlines,
                    covered: vec![],
                    wrap,
                    mixed_spots: vec![],
                    by_alpha: false,
                    shows_art_under,
                });
            }
            out.kept.extend(left.iter().map(|&i| roots[i]));
            continue;
        };
        if let Some(error) = composited.iter().find_map(|&i| outline_errors[i].take()) {
            return Err(error);
        }
        // What the group's output covers inside the clip groups and clipping layers of its
        // objects, where the objects under it show through.
        let covered = flat_regions.iter().filter_map(|(path, _)| path.bounds()).chain(areas.iter().map(|a| a.rect)).reduce(|a, b| a.union(b));
        let clipped_reach = g.iter().filter_map(|&i| reaches[i]).reduce(|a, b| a.union(b));
        let covered = covered.zip(clipped_reach).map(|(a, b)| a.intersect(b));
        backdrops.extend(covered.into_iter().flat_map(|c| composited[..below].iter().map(move |&i| (roots[i], c))));
        let mut images: Vec<FlatImage> = areas.into_iter().map(|area| FlatImage { area, raster: None }).collect();
        if render && !images.is_empty() {
            // Drawn as planned: an image can land outside the clip groups and clipping layers
            // around its art.
            let drawn = DrawnNode::roots(shown(&art).art, &planned, &whole, &baked, &symbols);
            let beside = flat_regions.iter().filter(|(_, fill)| !fill.whole).filter_map(|r| Some((r.0.bounds()?, r))).collect();
            // Anti-alias off gives hard edges to paths and type. An image that fades out past the art under
            // it keeps its fade, and so does a raster effect, live or as the image it was expanded to, also
            // in the tiles of a pattern. An image smooths all its edges if such art can reach its pixels.
            // The fills of clipping paths count when they are drawn as a backdrop.
            let fades = || {
                let mut fades = vec![];
                let counts = |n: &Node, knockout| {
                    (o.over_white.is_some() && (o.draws_see_through_image(n) || shows_transparent_tiles(&sc.doc, n, o)))
                        || fading_art.drawn_by(&sc.doc, n, knockout)
                };
                for &i in &composited {
                    fading_places(&plain[i], EVERYWHERE, in_knockout(i), &counts, &mut fades);
                }
                if backdrop {
                    let fills = clip_fills_around(&as_drawn, composited.iter().map(|&i| roots[i]), &mut clip_outlines.paths);
                    fades.extend(fills.iter().filter(|fill| fading_art.drawn_by(&sc.doc, fill, false)).filter_map(reach));
                }
                fades
            };
            let fades = (!o.anti_alias && g.iter().any(|&i| see_through[i])).then(fades).unwrap_or_default();
            let group = DrawnGroup { doc: with_page_knockout(&baked, knockout_page), drawn, beside, fades };
            for image in &mut images {
                vectorcraft_doc::cancel::check()?;
                image.raster = group.render(&mut image.area, note_regions, o)?;
            }
        }
        // Measured before the regions reach under each other.
        let replaced = if render { changed_parts(erased, &flat_regions, &mut images) } else { vec![] };
        let lines = match g.as_slice() {
            [i] => Lines::of(&art[*i]),
            _ => None,
        };
        // Each line's regions go in a group of their own, one line's group over another's.
        if let Some(lines) = &lines {
            for (path, fill) in &mut flat_regions {
                fill.line = lines.line_of(path);
            }
        }
        if render {
            underlap(&mut flat_regions);
            vectorcraft_doc::cancel::check()?;
        }
        // Text wrap is for the document, not for a file made from it.
        let covered = if o.in_layers { under_opaque } else { vec![] };
        // Such objects knock out the art below them only as far as their opacity goes, and so do those in a
        // knockout group that hide it as they paint.
        let knocked_out = in_knockout(place);
        let shapes_by_alpha = |e: &&Node| e.knockout_shape || (knocked_out && hides_as_it_paints(e));
        let mut clear = g.iter().filter(|&&i| see_through[i]).peekable();
        let by_alpha = clear.peek().is_some() && clear.all(|&i| src.node(roots[i]).is_some_and(|n| elements_of(n).iter().all(shapes_by_alpha)));
        let (place, outlines) = (roots[place], outlines(&g));
        let regions = flat_regions;
        out.flat.push(Flat { roots: ids, place, regions, images, replaced, lines, outlines, covered, wrap, mixed_spots, shows_art_under, by_alpha });
    }
    out.link_placed_swatches(src, &sc.placed_swatches, o)?;
    let mut files = Files::new();
    out.kept.extend(clear.staying.iter().map(|&i| roots[i]));
    out.work = out.kept.iter().map(|id| Kept::of(src, *id, o, &mut files)).collect();
    Ok((out, backdrops))
}

/// Notes in `a` where its image, drawn from the art `drawn` of `baked`, lacks an image that could not be
/// decoded: the part of its outline in the first of `regions` that shows it, or the whole outline
/// without `regions`.
fn note_undecoded(a: &mut Area, baked: &Document, drawn: &[Node], regions: Option<&[Rect]>, o: &FlattenOptions) -> Result<()> {
    a.undecoded_anywhere = true;
    let outline = a.outline();
    let Some(regions) = regions else {
        a.undecoded = vec![outline];
        return Ok(());
    };
    let scale = raster_scale(a.rect, a.ppi);
    for r in regions {
        let part = a.rect.intersect(*r);
        // Check the mask within the raster if the page draw does not detect a decode failure.
        if part.area() <= 0.0
            || (!draws_undecoded(baked, drawn, part, scale, o)?
                && !mask_drops_on(baked, drawn.iter(), part, a.rect, (scale, scale), &undecoded_options(o))?)
        {
            continue;
        }
        let part_outline = shapes::rectangle(part);
        // An outline too complex to intersect counts as covering the page's part.
        let op = po::BoolOp::Intersect;
        let hit = po::try_boolean(&outline, FillRule::NonZero, &part_outline, FillRule::NonZero, op, po::DEFAULT_PRECISION).unwrap_or(part_outline);
        if po::try_area(&hit, FillRule::NonZero).map_or(true, |area| area > 1e-6) {
            a.undecoded.push(hit);
            break;
        }
    }
    Ok(())
}

/// The names of the swatches of `src` and of the files `placed` in it that print a spot ink. Those in
/// `converted` print as process colors.
fn spot_names(src: &Document, placed: &std::collections::BTreeMap<String, Swatch>, converted: &BTreeSet<String>) -> HashSet<String> {
    let prints_ink = |w: &Swatch| w.spot && !converted.contains(&w.name);
    let own = src.swatches_iter().filter(|w| prints_ink(w)).map(|w| w.name.clone());
    let files = placed.iter().filter(|(_, w)| prints_ink(w)).map(|(key, _)| key.clone());
    own.chain(files).chain([vectorcraft_color::swatch::REGISTRATION.to_owned()]).collect()
}

/// An object that the images of a group draw, and those of its members that an image can leave out. A
/// placed document is drawn as one object. So are a symbol instance and a live object, unless the plan keeps
/// part of their art whole ([`opened`]).
struct DrawnNode {
    node: Arc<Node>,
    /// Where it can paint, measured on the art that the plan has for it. An object without known bounds is
    /// in every image.
    bounds: Option<Rect>,
    /// The members of a group or layer without a look of its own.
    members: Option<Vec<Self>>,
}

impl DrawnNode {
    fn unbounded(node: Arc<Node>) -> Self {
        Self { node, bounds: None, members: None }
    }

    /// The objects `drawn` of `doc`, which the plan has as `planned`, without those of `whole`.
    /// `symbols` measures the symbol instances that the plan does not expand.
    fn roots(
        drawn: Vec<Arc<Node>>,
        planned: &[Arc<Node>],
        whole: &HashSet<*const Node>,
        doc: &Document,
        symbols: &vectorcraft_doc::SymbolBoxes<'_>,
    ) -> Vec<Self> {
        if !same_nodes(&drawn, planned) {
            return drawn.into_iter().map(Self::unbounded).collect();
        }
        drawn.iter().zip(planned).filter_map(|(node, plan)| Self::new(node, plan, whole, doc, symbols)).collect()
    }

    /// `None` for an object of `whole`, which the plan paints over the images.
    fn new(
        drawn: &Arc<Node>,
        planned: &Arc<Node>,
        whole: &HashSet<*const Node>,
        doc: &Document,
        symbols: &vectorcraft_doc::SymbolBoxes<'_>,
    ) -> Option<Self> {
        if whole.contains(&Arc::as_ptr(planned)) {
            return None;
        }
        let bounds = if !has_unexpanded_art(planned) {
            reach(planned)
        } else if matches!(drawn.kind, NodeKind::SymbolInstance { .. }) {
            vectorcraft_render::painted_bounds_with(symbols, drawn).filter(finite).map(|b| b.inflate(1.0, 1.0))
        } else {
            None
        };
        let members = |drawn: &Node| Self::members(drawn, planned, whole, doc, symbols);
        let art = opened(doc, drawn, planned, whole).and_then(|art| Some((members(&art)?, Arc::new(art))));
        let (node, members) = match art {
            Some((members, art)) => (art, Some(members)),
            None => (drawn.clone(), members(drawn)),
        };
        Some(Self { node, bounds, members })
    }

    /// The members of a group or layer, its clipping path always among them. `None` when it has a look of
    /// its own, and when `planned` has other members.
    fn members(
        drawn: &Node,
        planned: &Node,
        whole: &HashSet<*const Node>,
        doc: &Document,
        symbols: &vectorcraft_doc::SymbolBoxes<'_>,
    ) -> Option<Vec<Self>> {
        let (children, plain) = match (&drawn.kind, &planned.kind) {
            (NodeKind::Group { children, .. }, NodeKind::Group { children: plain, .. })
            | (NodeKind::Layer { children, .. }, NodeKind::Layer { children: plain, .. }) => (children, plain),
            _ => return None,
        };
        let holds_together = |n: &Node| !n.appearance.items.is_empty() || has_effects(n) || masked(n);
        if holds_together(drawn) || holds_together(planned) || !same_nodes(children, plain) {
            return None;
        }
        let (drawn_clip, planned_clip) = (drawn.clipping_path_index(), planned.clipping_path_index());
        let members = children.iter().zip(plain).enumerate().filter_map(|(i, (child, plan))| {
            if Some(i) == drawn_clip || Some(i) == planned_clip {
                Some(Self::unbounded(child.clone()))
            } else {
                Self::new(child, plan, whole, doc, symbols)
            }
        });
        Some(members.collect())
    }

    /// The object with the members that can paint in `area`. `None` when it can't paint there itself.
    fn in_area(&self, mut area: Rect) -> Option<Arc<Node>> {
        if let Some(bounds) = self.bounds {
            if !meet(bounds, area) {
                return None;
            }
            area = area.intersect(bounds);
        }
        let Some(members) = &self.members else { return Some(self.node.clone()) };
        let kept: Vec<_> = members.iter().filter_map(|m| m.in_area(area)).collect();
        let children = self.node.children()?;
        if kept.len() == children.len() && kept.iter().zip(children).all(|(a, b)| Arc::ptr_eq(a, b)) {
            return Some(self.node.clone());
        }
        let mut node = (*self.node).clone();
        *node.children_mut()? = kept;
        Some(Arc::new(node))
    }
}

/// The art that symbol instance or live object `drawn` of `doc` is drawn with, in one group, when the plan has
/// it as `planned` and keeps part of it whole. `None` for an instance or blend that mixes inks: its art has no
/// ink of its own for the mix.
fn opened(doc: &Document, drawn: &Node, planned: &Node, whole: &HashSet<*const Node>) -> Option<Node> {
    let instance = matches!(drawn.kind, NodeKind::SymbolInstance { .. });
    let live = matches!(drawn.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_));
    if !(instance || live) || !holds_one_of(planned, whole) {
        return None;
    }
    let art = if instance {
        let mixes = vectorcraft_doc::symbol_overrides::mixes_paints(drawn);
        (!mixes).then(|| instance_group_as_drawn(doc, drawn, false)).flatten()?.0
    } else {
        let mixes = effects::keeping_spot_blends(|| effects::keeps_spot_blends(doc, drawn));
        (!mixes).then(|| carried_live_art(doc, drawn, effects::expanded_live_group_for_drawing(Some(doc), drawn), false))?
    };
    Some(Node { knockout: planned.knockout, ..art })
}

/// Whether an object in `n` is one of `whole`.
fn holds_one_of(n: &Node, whole: &HashSet<*const Node>) -> bool {
    n.children().into_iter().flatten().any(|child| whole.contains(&Arc::as_ptr(child)) || holds_one_of(child, whole))
}

/// Whether both lists have the same node IDs in the same order.
fn same_nodes(drawn: &[Arc<Node>], planned: &[Arc<Node>]) -> bool {
    drawn.len() == planned.len() && drawn.iter().zip(planned).all(|(a, b)| a.id == b.id)
}

/// Whether `n` is or holds an object whose own bounds do not tell where it paints, as those of a Repeat
/// do not show its copies.
fn has_unexpanded_art(n: &Node) -> bool {
    matches!(
        n.kind,
        NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Repeat(_)
            | NodeKind::Intertwine { .. }
            | NodeKind::PlacedDocument(_)
            | NodeKind::SymbolInstance { .. }
    ) || n.children().is_some_and(|children| children.iter().any(|child| has_unexpanded_art(child)))
}

/// An area that holds every other one.
const EVERYWHERE: Rect = Rect { x0: f64::NEG_INFINITY, y0: f64::NEG_INFINITY, x1: f64::INFINITY, y1: f64::INFINITY };

/// Adds where each object of `n` that `counts` can paint inside `within`, the area that the containers
/// around it show. An object that is not expanded can paint anywhere in it. Returns whether any art
/// counts, art outside that area included.
fn fading_places(n: &Node, within: Rect, knockout: bool, counts: &impl Fn(&Node, bool) -> bool, out: &mut Vec<Rect>) -> bool {
    let own = if has_unexpanded_art(n) { Some(within) } else { reach(n) };
    let Some(at) = own.filter(|r| meet(*r, within)).map(|r| r.intersect(within)) else { return counts(n, knockout) };
    if let NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } = &n.kind
        && n.visible
        && !n.is_template()
        && (n.opacity > 0.0 || knockout)
        && n.appearance.items.is_empty()
        && !has_effects(n)
        && !masked(n)
    {
        let inside = n.knocks_out(knockout);
        let mut counted = false;
        for child in children {
            counted |= fading_places(child, at, inside, counts, out);
        }
        if counted {
            return true;
        }
    }
    let counted = counts(n, knockout);
    if counted {
        out.push(at);
    }
    counted
}

/// The art that the images of a group are drawn from, and the regions over them.
struct DrawnGroup<'a> {
    doc: Cow<'a, Document>,
    drawn: Vec<DrawnNode>,
    /// The regions that are not whole objects, each with its bounds.
    beside: Vec<(Rect, &'a (PathData, RegionFill))>,
    /// Where art can paint that keeps its fade with Anti-alias off.
    fades: Vec<Rect>,
}

impl DrawnGroup<'_> {
    /// The image that goes in `a`, which then tells what the image lacks and covers. `None` when the art
    /// there paints no pixel. `note_regions` are the output regions that notes tell of.
    fn render(&self, a: &mut Area, note_regions: Option<&[Rect]>, o: &FlattenOptions) -> Result<Option<Raster>> {
        let px = 1.0 / raster_scale(a.rect, a.ppi);
        let reach = a.rect.inflate(REACH + px, REACH + px);
        let near: Vec<&(PathData, RegionFill)> = self.beside.iter().filter(|(b, _)| meet(reach, *b)).map(|(_, r)| *r).collect();
        let edges = SharedEdges::new(a.outline(), &near);
        // The image of a wrap object goes over the regions of other art, which it does not reach under.
        let over: Vec<&(PathData, RegionFill)> = near.into_iter().filter(|(_, fill)| fill.wraps || !a.wraps).collect();
        let failed = vectorcraft_render::decode_failures();
        let (rect, clip) = image_underlap(a.rect, a.clip.clone(), &over, px);
        let pixels = raster_region(rect, raster_scale(rect, a.ppi));
        let see_through: Vec<&PathData> =
            self.beside.iter().filter(|(b, (_, fill))| !fill.opaque() && meet(pixels, *b)).map(|(_, (path, _))| path).collect();
        let clipped = clip.is_some();
        let gapped = clipped && !a.gapped.is_empty();
        let around = Around { clip, gapped, outlines_art: a.outlines_art, edges };
        let drawn = self.drawn_in(pixels);
        let fading_options;
        let o = if self.fades.iter().any(|&b| meet(pixels, b)) {
            fading_options = FlattenOptions { anti_alias: true, ..o.clone() };
            &fading_options
        } else {
            o
        };
        // Pattern tiles and opacity masks are drawn from their live art.
        let (raster, incomplete) = noting_incomplete(o, || render_raster(&self.doc, &drawn, rect, a.ppi, Some(around), o));
        let mut raster = raster?;
        if incomplete {
            return Err(EngineError::Other(EFFECT_INCOMPLETE.into()));
        }
        if vectorcraft_render::decode_failures() > failed {
            note_undecoded(a, &self.doc, &drawn, note_regions, o)?;
        }
        if raster.painted.is_none() {
            a.loose.append(&mut a.gapped);
        } else if gapped || !clipped || raster.clip.is_some() {
            // Pixels that only make a dense clip simpler can still cover gaps smaller than a pixel.
            a.loose.clear();
        }
        if raster.painted.as_ref().is_some_and(PathData::is_empty) {
            a.gradients.clear();
            return Ok(None);
        }
        raster.leave_out(a, &see_through);
        Ok(Some(raster))
    }

    /// The objects that can paint in `area`. The image there then has the spot inks of these alone.
    fn drawn_in(&self, area: Rect) -> Vec<Node> {
        self.drawn.iter().filter_map(|node| node.in_area(area)).map(Arc::unwrap_or_clone).collect()
    }
}

/// The `erased` parts of a group's art, and those that its `regions` and its `images` change
/// ([`Flat::replaced`]).
fn changed_parts(erased: Vec<ReplacedArt>, regions: &Regions, images: &mut [FlatImage]) -> Vec<ReplacedArt> {
    let mut parts = erased;
    let changed = regions.iter().filter(|(_, fill)| fill.changes);
    parts.extend(changed.filter_map(|(path, _)| ReplacedArt::filling(path.clone(), FillRule::NonZero)));
    for FlatImage { area, raster } in images {
        let Some(raster) = raster else { continue };
        let art = std::mem::take(&mut area.replaced);
        parts.extend(match raster.painted.clone() {
            Some(painted) => ClipArea::new(painted, FillRule::NonZero).cut(art),
            None => art,
        });
    }
    parts
}

/// A tree of boxes, each with the number of its run in paint order.
pub(super) struct LayerBounds {
    bounds: Rect,
    first_run: usize,
    last_run: usize,
    children: Option<Box<[Self; 2]>>,
}

impl LayerBounds {
    pub(super) fn build(entries: &mut [(usize, Rect)]) -> Result<Option<Self>> {
        vectorcraft_doc::cancel::check()?;
        let Some(&(first_run, bounds)) = entries.first() else { return Ok(None) };
        if entries.len() == 1 {
            return Ok(Some(Self { bounds, first_run, last_run: first_run, children: None }));
        }

        let bounds = entries.iter().fold(bounds, |bounds, (_, next)| bounds.union(*next));
        let x_axis = bounds.width() >= bounds.height();
        let coordinate = |rect: Rect| if x_axis { rect.center().x } else { rect.center().y };
        let middle = entries.len() / 2;
        entries.select_nth_unstable_by(middle, |a, b| coordinate(a.1).total_cmp(&coordinate(b.1)));
        let (left, right) = entries.split_at_mut(middle);
        let (Some(left), Some(right)) = (Self::build(left)?, Self::build(right)?) else { return Ok(None) };
        let (first_run, last_run) = (left.first_run.min(right.first_run), left.last_run.max(right.last_run));
        Ok(Some(Self { bounds, first_run, last_run, children: Some(Box::new([left, right])) }))
    }

    fn overlaps_earlier(&self, run: usize, extent: Rect) -> Result<bool> {
        if self.first_run >= run || self.bounds.intersect(extent).area() <= 0.0 {
            return Ok(false);
        }
        let Some(children) = &self.children else { return Ok(true) };
        vectorcraft_doc::cancel::check()?;
        Ok(children[0].overlaps_earlier(run, extent)? || children[1].overlaps_earlier(run, extent)?)
    }

    /// The first run in `from..to` that overlaps `extent` and that `stops` holds for, or `to`.
    pub(super) fn first_between(&self, from: usize, to: usize, extent: Rect, stops: &dyn Fn(usize) -> bool) -> Result<usize> {
        run_bounds_seen();
        if self.last_run < from || self.first_run >= to || self.bounds.intersect(extent).area() <= 0.0 {
            return Ok(to);
        }
        let Some(children) = &self.children else { return Ok(if stops(self.first_run) { self.first_run } else { to }) };
        vectorcraft_doc::cancel::check()?;
        // A run found in the half with the earliest one leaves out the later runs of the other.
        let [a, b] = &**children;
        let (early, late) = if a.first_run <= b.first_run { (a, b) } else { (b, a) };
        let to = early.first_between(from, to, extent, stops)?;
        late.first_between(from, to, extent, stops)
    }

    /// The run after the last one in `from..to` that overlaps `extent` and that `stops` holds for, or
    /// `from`.
    pub(super) fn last_between(&self, from: usize, to: usize, extent: Rect, stops: &dyn Fn(usize) -> bool) -> Result<usize> {
        run_bounds_seen();
        if self.last_run < from || self.first_run >= to || self.bounds.intersect(extent).area() <= 0.0 {
            return Ok(from);
        }
        let Some(children) = &self.children else { return Ok(if stops(self.last_run) { self.last_run + 1 } else { from }) };
        vectorcraft_doc::cancel::check()?;
        let [a, b] = &**children;
        let (early, late) = if a.last_run <= b.last_run { (a, b) } else { (b, a) };
        let from = late.last_between(from, to, extent, stops)?;
        early.last_between(from, to, extent, stops)
    }
}

#[cfg(test)]
thread_local! {
    /// How many times [`LayerBounds::first_between`] and [`LayerBounds::last_between`] have looked at
    /// bounds on this thread.
    static RUN_BOUNDS_SEEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Notes a look at the bounds of some runs.
#[cfg(test)]
fn run_bounds_seen() {
    RUN_BOUNDS_SEEN.with(|s| s.set(s.get() + 1));
}

#[cfg(not(test))]
fn run_bounds_seen() {}

#[cfg(test)]
thread_local! {
    /// How many objects plans on this thread have composited under groups of others.
    static COMPOSITED_UNDER: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Notes that a group is composited over `objects` others.
#[cfg(test)]
fn composited_under(objects: usize) {
    COMPOSITED_UNDER.with(|c| c.set(c.get() + objects));
}

#[cfg(not(test))]
fn composited_under(_: usize) {}

/// Whether `n` paints something in a blend mode other than Normal over the art below it, its
/// shadows and outer glows included. Guides and groups or layers that contain only guides paint
/// nothing on their own. The fills and strokes of a group or layer count as those of an object do.
/// A stroke without width counts if it has a visible effect or gains width in the steps to the next or
/// previous key of a blend. The steps that a blend makes from hidden keys and guide paths count with
/// the blend modes they draw with. True too when the steps hold more than [`MAX_STEP_NODES`] objects.
pub(super) fn reads_backdrop(n: &Node) -> bool {
    reads_backdrop_within(n, &Cell::new(MAX_STEP_NODES))
}

/// [`reads_backdrop`] for steps of at most `left` objects.
fn reads_backdrop_within(n: &Node, left: &Cell<usize>) -> bool {
    if !n.visible || n.is_guide() {
        return false;
    }
    let blends = |fx: &[Effect]| {
        let fx = effects::raster_effects(fx);
        let blends = |fx: &effects::RasterFx| fx.is_below() && fx.mode().is_some_and(|m| m != BlendMode::Normal);
        effects::beside_pixels(&fx).iter().any(blends) || effects::inner_glow_over_soft_paint(&fx)
    };
    // The pieces of a compound path don't paint.
    let walks_members = n.children().is_some() && !matches!(n.kind, NodeKind::Compound { .. });
    let paint_blends = || {
        let n = without_empty_strokes(n);
        let blends = |i: &AppearanceItem| i.visible() && !i.paint().is_none() && i.blend() != BlendMode::Normal;
        match n.kind {
            NodeKind::Group { .. } | NodeKind::Layer { .. } => n.appearance.items.iter().any(blends),
            _ => !walks_members && n.blends_through_with(&mut |_| false),
        }
    };
    let blends_here = n.blend != BlendMode::Normal
        || blends(&n.appearance.effects)
        || n.appearance.items.iter().any(|i| effects::draws_effects(n, i) && blends(i.effects()))
        || (!n.isolate && paint_blends());
    (blends_here && holds_visible_objects(n)) || (!n.isolate && walks_members && any_drawn_member(n, |c| reads_backdrop_within(c, left), left))
}

/// Whether art inside and outside group or layer `n` can flatten together. A clipping path that
/// paints keeps the art separate unless it belongs to a clipping layer in `target_clip_layers`.
fn composites_through(n: &Node, target_clip_layers: &HashSet<NodeId>) -> bool {
    if !n.clips() {
        return n.passes_knockout_through();
    }
    if n.is_template() || !n.has_default_transparency() || !n.appearance.items.is_empty() || !n.appearance.effects.is_empty() {
        return false;
    }
    !clip_paints(n) || (n.is_layer() && target_clip_layers.contains(&n.id))
}

/// Whether art over group or layer `n`, which keeps what it holds separate ([`composites_through`]),
/// can be flattened over a copy of the art in it: `n` has only an opacity or isolation, or a clipping
/// path that paints only a fill.
fn shows_under_flat_art(n: &Node) -> bool {
    let plain = !n.is_template()
        && n.blend == BlendMode::Normal
        && !masked(n)
        && !has_effects(n)
        && !matches!(n.knockout, Knockout::On)
        && n.appearance.items.is_empty();
    let paint = n.clipping_path().map(|clip| clip.clip_paint()).unwrap_or_default();
    plain && (!n.clips() || (n.has_default_transparency() && paint.background.is_none() && paint.stroke.is_none()))
}

/// Selected objects next to each other in paint order, in one layer, group or part of one.
struct PlacedRun<'a> {
    objects: &'a [usize],
    /// The kind of its layers, `None` in a knockout group.
    state: Option<LayerState>,
    /// The first of the runs that can flatten together with this one.
    stretch: usize,
    /// The group or layer around it that [`shows_under_flat_art`], 0 without one.
    within: usize,
}

/// The ranges of `runs` that flatten together: those from the first one that a run blends with to it.
/// `by_stretch`: where the runs of each stretch paint. Art in a group or layer that
/// [`shows_under_flat_art`] blends only with art in it, and art above one that holds such art only with
/// art above it.
fn blended_ranges(
    runs: &[PlacedRun<'_>],
    mut by_stretch: HashMap<usize, Vec<(usize, Rect)>>,
    reaches: &[Option<Rect>],
    blending: &[bool],
) -> Result<Vec<std::ops::Range<usize>>> {
    let mut merged: Vec<std::ops::Range<usize>> = vec![];
    // The bounds of the current stretch, once one of its runs blends.
    let mut bounds: Option<(usize, Option<LayerBounds>)> = None;
    // The current group or layer with its first run, whether art in it blends, and the first run above
    // the last one where it does.
    let (mut within, mut opened, mut blends, mut above) = (0, 0, false, 0);
    for (index, run) in runs.iter().enumerate() {
        if run.within != within {
            if std::mem::take(&mut blends) {
                above = index;
            }
            (within, opened) = (run.within, index);
        }
        let floor = if within == 0 { above } else { opened };
        let (mut first, mut start) = (index, index);
        for extent in run.objects.iter().filter(|i| blending[**i]).filter_map(|&i| reaches[i].filter(finite)) {
            blends |= within != 0;
            if bounds.as_ref().is_none_or(|(of, _)| *of != run.stretch) {
                bounds = Some((run.stretch, LayerBounds::build(by_stretch.entry(run.stretch).or_default())?));
            }
            if let Some((_, Some(bounds))) = &bounds {
                first = bounds.first_between(floor, first, extent, &|_| true)?;
            }
        }
        while let Some(last) = merged.pop_if(|last| last.end > first) {
            start = last.start;
        }
        merged.push(start..index + 1);
    }
    Ok(merged)
}

/// Consecutive selected roots can be combined across containers. Unselected artwork in
/// between them must retain its paint order. Art in several layers stays in its layers, but for art
/// that blends with art under it (`blending`): that is flattened with it when the layers of both and
/// of the art in between print, show and are templates alike and no container in between has a look
/// of its own or keeps its clipping path paint separate ([`composites_through`]), except those that art
/// above can be flattened over ([`shows_under_flat_art`]). Each group
/// indicates whether its flat art keeps its opacity over selected art that flattens separately.
pub fn split_placed_source_groups(
    src: &Document,
    roots: &[NodeId],
    reaches: &[Option<Rect>],
    blending: &[bool],
    groups: Vec<Vec<usize>>,
    target_clip_layers: &[NodeId],
) -> Result<Vec<(Vec<usize>, bool)>> {
    // Counts of what comes before a root in paint order. Roots with the same `replacement` flatten
    // together, those with the same `compositing` when one blends with the other, and those with
    // the same `unselected` have no unselected art between them. `entered` counts the outermost groups
    // and layers that show under flat art, and `within` is the number of the one around a root.
    #[derive(Clone, Copy, Default)]
    struct Run {
        replacement: usize,
        compositing: usize,
        unselected: usize,
        entered: usize,
        within: usize,
    }

    let selected: HashMap<_, _> = roots.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let ancestors: HashSet<_> = roots.iter().filter_map(|id| src.ancestry(*id)).flatten().collect();
    let mut runs = vec![Run::default(); roots.len()];
    // `knockout`: whether the group, layer or page around `n` knocks out.
    fn visit(
        n: &Node,
        knockout: bool,
        selected: &HashMap<NodeId, usize>,
        ancestors: &HashSet<NodeId>,
        runs: &mut [Run],
        run: &mut Run,
        target_clip_layers: &HashSet<NodeId>,
    ) {
        if let Some(&index) = selected.get(&n.id) {
            // A layer that flattens as one object keeps its flat art.
            run.replacement += usize::from(n.is_layer());
            runs[index] = *run;
            run.replacement += usize::from(n.is_layer());
        } else if ancestors.contains(&n.id) {
            // Layers have independent printability even if their compositing is neutral.
            // In a knockout group, a clip group is one element that art over it knocks out.
            let apart = !if knockout { n.passes_knockout_through() } else { composites_through(n, target_clip_layers) };
            let shown = apart && !knockout && run.within == 0 && shows_under_flat_art(n);
            let scope = usize::from(apart && !shown);
            let replacement = usize::from(n.is_layer() || apart);
            run.replacement += replacement;
            run.compositing += scope;
            if shown {
                run.entered += 1;
                run.within = run.entered;
            }
            // The clipping path counts with the group or layer that it clips.
            let path = n.clipping_path().map(|clip| clip.id);
            for child in n.children().into_iter().flatten().filter(|c| path != Some(c.id) || ancestors.contains(&c.id)) {
                visit(child, n.knocks_out(knockout), selected, ancestors, runs, run, target_clip_layers);
            }
            run.replacement += replacement;
            run.compositing += scope;
            if shown {
                run.within = 0;
            }
        } else if n.visible && !n.is_ruler_guide() {
            let empty_neutral = n.passes_knockout_through() && n.children().is_some_and(Vec::is_empty);
            run.replacement += usize::from(n.is_layer() || !empty_neutral);
            run.unselected += usize::from(!empty_neutral);
        }
    }
    let target_clip_layers: HashSet<NodeId> = target_clip_layers.iter().copied().collect();
    let mut run = Run::default();
    let on_page = src.layers_in_knockout_page();
    for layer in &src.layers {
        visit(layer, on_page(layer.id), &selected, &ancestors, &mut runs, &mut run, &target_clip_layers);
    }
    let mut split = vec![];
    for group in groups {
        for compatible in group.chunk_by(|a, b| runs[*a].unselected == runs[*b].unselected) {
            if runs[compatible[0]].replacement == runs[compatible[compatible.len() - 1]].replacement {
                split.push((compatible.to_vec(), false));
                continue;
            }
            let mut by_state = HashMap::<_, Vec<_>>::new();
            // The extents of the consecutive runs that can flatten together, by the first of them.
            let mut by_stretch = HashMap::<usize, Vec<_>>::new();
            let mut replacements: Vec<PlacedRun<'_>> = vec![];
            for (index, run) in compatible.chunk_by(|a, b| runs[*a].replacement == runs[*b].replacement).enumerate() {
                vectorcraft_doc::cancel::check()?;
                let top = roots[run[run.len() - 1]];
                let knockout = own_layers(src, top, None).iter().fold(src.in_knockout_page(top), |knockout, n| n.knocks_out(knockout));
                let state = (!knockout).then(|| layer_state(src, top));
                let Run { compositing, within, .. } = runs[run[0]];
                let joins = |last: &&PlacedRun<'_>| last.state == state && runs[last.objects[0]].compositing == compositing;
                let stretch = replacements.last().filter(joins).map_or(index, |last| last.stretch);
                if let Some(state) = state {
                    let extents = run.iter().filter_map(|&i| reaches[i].filter(finite).map(|extent| (index, extent)));
                    by_stretch.entry(stretch).or_default().extend(extents.clone());
                    by_state.entry(state).or_default().extend(extents);
                }
                replacements.push(PlacedRun { objects: run, state, stretch, within });
            }
            let mut indexes = HashMap::with_capacity(by_state.len());
            for (state, mut entries) in by_state {
                if let Some(index) = LayerBounds::build(&mut entries)? {
                    indexes.insert(state, index);
                }
            }
            for range in blended_ranges(&replacements, by_stretch, reaches, blending)? {
                let start = range.start;
                let state = replacements[start].state;
                let run: Vec<usize> = replacements[range].iter().flat_map(|run| run.objects.iter().copied()).collect();
                let mut keep_alpha = false;
                if let Some(bounds) = state.and_then(|state| indexes.get(&state)) {
                    for extent in run.iter().filter_map(|&i| reaches[i].filter(finite)) {
                        if bounds.overlaps_earlier(start, extent)? {
                            keep_alpha = true;
                            break;
                        }
                    }
                }
                split.push((run, keep_alpha));
            }
        }
    }
    split.sort_by_key(|(group, _)| group[0]);
    Ok(split)
}

/// What the outline and overprint options do to one object without transparency, found in one
/// walk of it.
pub struct Kept {
    pub(super) id: NodeId,
    /// Whether the options change it.
    pub changes: bool,
    /// Whether dropping overprints is all that the options do to it.
    only_overprints: bool,
    /// The type the text option outlines and the stroked paths the stroke option outlines, those
    /// that show and are not pieces of a compound path: what the Flattener Preview highlights. A
    /// placed document whose file holds some is listed for it.
    pub(super) shown_text: Vec<NodeId>,
    pub(super) shown_strokes: Vec<NodeId>,
    /// In paint order: the type the text option outlines and the leaf shapes ([`leaves`]) other
    /// than type that the stroke option outlines.
    steps: Vec<Step>,
    /// The outer Repeat objects whose source type must be outlined after placing their copies.
    outline_repeats: Vec<NodeId>,
    /// Whether outlining any of this root's type, or replacing a placed document in it by its art,
    /// can change Repeat placement.
    changes_repeat_source: bool,
    /// The objects with overprints, each with the type or leaf shape that holds it (itself
    /// included) when a step replaces that.
    overprinted: Vec<(NodeId, Option<NodeId>)>,
    /// The colorized images that Preserve Overprints keeps ([`FlattenOptions::overprinting_colorize`]),
    /// which become opaque.
    opaque: Vec<NodeId>,
    /// The placed documents whose files hold what the outline options outline, and the symbol
    /// instances in the art of files already opened that do, each with the opened file it is in.
    linked: Vec<(NodeId, Option<NodeId>)>,
    /// How many placed documents, those in symbol instances included, show art that an outline
    /// option leaves as it is ([`Holds::unread`]), while such an option is on.
    pub unread: usize,
    /// The shown placed documents and symbol instances with symbol instances that an outline option
    /// leaves as they are.
    live: Vec<LiveArt>,
}

/// A placed document, or a symbol instance in the art of an opened one, whose symbol instances keep
/// art that an outline option would outline ([`Holds::live_text`], [`Holds::live_strokes`]).
pub struct LiveArt {
    id: NodeId,
    text: bool,
    strokes: bool,
}

/// One object [`apply`] outlines.
enum Step {
    /// Type; `leaf`: only groups and layers hold it, so its outlines are leaf shapes for the
    /// stroke option.
    Text { id: NodeId, leaf: bool },
    /// A leaf shape other than type.
    Leaf(NodeId),
}

impl Step {
    fn text_id(&self) -> Option<NodeId> {
        match *self {
            Self::Text { id, .. } => Some(id),
            Self::Leaf(_) => None,
        }
    }
}

/// Where [`Kept::visit`] is in the object it walks.
#[derive(Clone, Copy)]
struct At {
    /// Neither the node nor what holds it is hidden, and it is not a piece of a compound path.
    shown: bool,
    /// Only groups and layers hold the node.
    leaf: bool,
    /// The node is in a compound shape, which draws no stroke of its members.
    compound: bool,
    /// The type or leaf shape holding the node that a step replaces.
    holder: Option<NodeId>,
    /// The outer Repeat holding this node, when one is part of the kept object.
    repeat: Option<NodeId>,
    /// Whether the type belongs to artwork that serves as a clipping path.
    clipping: bool,
    /// The innermost opened file whose art holds the node ([`Files`]).
    file: Option<NodeId>,
}

impl Kept {
    /// What the options `o` do to `root` of `d`: nothing when `d` doesn't hold it.
    fn of(d: &Document, root: NodeId, o: &FlattenOptions, files: &mut Files) -> Kept {
        let mut k = Kept {
            id: root,
            changes: false,
            only_overprints: false,
            shown_text: vec![],
            shown_strokes: vec![],
            steps: vec![],
            outline_repeats: vec![],
            changes_repeat_source: false,
            overprinted: vec![],
            opaque: vec![],
            linked: vec![],
            unread: 0,
            live: vec![],
        };
        if let Some(n) = d.node(root) {
            let compound = crate::expand::only_shapes(d, n);
            k.visit(d, n, o, At { shown: true, leaf: true, compound, holder: None, repeat: None, clipping: false, file: None }, files);
        }
        k.only_overprints = !k.changes && !k.overprinted.is_empty();
        k.changes |= k.only_overprints;
        k
    }

    /// Whether what the options change in this object shows: an object that only loses
    /// overprints looks different where one of them shows ([`shows_overprint`]).
    pub(super) fn changes_look(&self, report: &mut OverprintReport<'_>) -> bool {
        if !self.changes || !self.only_overprints {
            return self.changes;
        }
        let d = report.symbols.document();
        let Some(n) = d.node(self.id) else { return false };
        let ancestry = d.ancestry(self.id).unwrap_or_default();
        let mut around = OverprintAround::UNBOUNDED;
        let mut clip = None;
        let (mut opacity, mut knockout) = (1.0_f32, false);
        for pair in ancestry.windows(2) {
            let Some(parent) = d.node(pair[0]) else { continue };
            // The boundary of a Repeater is not drawn.
            if matches!(&parent.kind, NodeKind::Repeat(spec) if spec.boundary().is_some_and(|boundary| boundary.id == pair[1])) {
                return false;
            }
            if !knockout {
                opacity *= parent.opacity;
            }
            knockout = parent.knocks_out(knockout);
            let children = report.children.entry(parent.id).or_insert_with(|| {
                if finite(&around.clip) && reshapes_clip_bounds(parent) && !around.reaches_clip(&report.symbols, &d.with_open_fills_hidden_in(parent))
                {
                    return None;
                }
                Some(around.for_children(parent))
            });
            let Some(children) = children else { return false };
            if clip.is_none() && children.path == Some(pair[1]) {
                clip = d.node(pair[1]);
            }
            around = children.for_child(pair[1]);
        }
        if opacity <= 0.0 {
            return false;
        }
        let left = Cell::new(MAX_STEP_NODES);
        let shows = |n: &Node| shows_overprint(&report.symbols, &d.with_open_fills_hidden_in(n), around, &left);
        if let Some(clip) = clip {
            let paint = clip.clip_paint();
            return paint.fill.iter().chain(paint.stroke.iter()).any(|part| {
                let mut target = None;
                part.walk(&mut |node| {
                    if node.id == self.id {
                        target = Some(node);
                    }
                });
                target.is_some_and(shows)
            });
        }
        shows(n)
    }

    /// Place geometry-dependent repetitions before outlining their source type, and replace the
    /// placed documents that hold what the options outline by their files' art. Nested repeats
    /// receive new IDs when the outer copies are placed, and a file's art can hold repeats, symbol
    /// instances and placed documents of its own, so find the affected IDs again after each round,
    /// using the same bounded expansion for the whole edit. The own fills and strokes of a group around
    /// what is replaced here or outlined later become paths first ([`before_targets`]), so that they do
    /// not paint the new shapes. Where they can't, the outlines the options ask for are made all the same,
    /// and `applied` notes it.
    fn place_outline_sources(
        mut self,
        d: &mut Document,
        o: &FlattenOptions,
        expansion: &mut crate::repeats::RepeatExpansion<'_>,
        files: &mut Files,
        applied: &mut Applied,
    ) -> Result<Self> {
        // Only the original planner knows which images can become opaque without hiding ink.
        // Rediscover the text steps after placing copies, retaining that earlier decision.
        let opaque = std::mem::take(&mut self.opaque);
        while !self.outline_repeats.is_empty() || !self.linked.is_empty() {
            let _fonts = lend_opened_fonts(d, files);
            let next: Vec<NodeId> = if self.outline_repeats.is_empty() {
                self.linked.iter().map(|(id, _)| *id).collect()
            } else {
                self.outline_repeats.iter().copied().filter(|id| changes_shapes_in(d, *id)).collect()
            };
            applied.painted_over |= !before_targets(d, &next, vectorcraft_doc::live::max_generated())?.is_empty();
            // Keep nested repeats live until their own placement is needed. In particular a
            // clipping Repeat must remain a clipping holder for the outline step.
            d.keep_envelope_sources_each(&self.outline_repeats, |d, repeat| expansion.replace(d, repeat, false))?;
            // Placing copies gives the placed documents in them new IDs: they are found again.
            if self.outline_repeats.is_empty() {
                let linked = std::mem::take(&mut self.linked);
                d.keep_envelope_sources(&next, |d| -> Result<()> {
                    for (id, file) in linked {
                        match d.node(id).map(|n| &n.kind) {
                            Some(NodeKind::PlacedDocument(_)) => files.open(d, id, file)?,
                            Some(NodeKind::SymbolInstance { .. }) => files.open_symbol(d, id, o)?,
                            _ => {}
                        }
                    }
                    Ok(())
                })?;
            }
            self = Self::of(d, self.id, o, files);
        }
        let _fonts = lend_opened_fonts(d, files);
        let painted = self.painted_outlines(d, o);
        if !painted.is_empty() {
            applied.painted_over |= !before_targets(d, &painted, vectorcraft_doc::live::max_generated())?.is_empty();
            // The strokes of the groups are paths to outline now.
            self = Self::of(d, self.id, o, files);
        }
        self.opaque = opaque;
        Ok(self)
    }

    /// The shapes and type that the options give other shapes, in a group or layer that paints those with its
    /// own fills or strokes: the ones whose strokes become outlines, type with inline graphics, which
    /// become art, and type whose outlines have more than its letters ([`outlines_add_shapes`]), unless it is in
    /// a clipping path, which clips by the letters alone.
    fn painted_outlines(&self, d: &Document, o: &FlattenOptions) -> Vec<NodeId> {
        let strokes = o.strokes_to_outlines;
        let changes = |step: &Step| match *step {
            Step::Text { id, leaf } => d.node(id).is_some_and(|n| {
                let NodeKind::Text(t) = &n.kind else { return false };
                t.runs.iter().any(|r| r.inline.is_some() || (strokes && leaf && r.style.has_stroke()))
                    || (strokes && leaf && (paints_stroke(&n.appearance) || t.type_path_appearance().is_some_and(paints_stroke)))
                    || (!super::in_clipping_path(d, id) && outlines_add_shapes(n))
            }),
            Step::Leaf(id) => strokes && d.node(id).is_some_and(stroked),
        };
        let id_of = |step: &Step| match *step {
            Step::Text { id, .. } | Step::Leaf(id) => id,
        };
        // Finding what the outlines of type have lays it out, so only the painted type is looked at.
        self.steps.iter().filter(|step| PaintScope::of(d, id_of(step)).is_painted() && changes(step)).map(id_of).collect()
    }

    /// Note placed document `n`, or symbol instance `n` in the art of an opened file, when what it
    /// shows holds what the options `o` outline. `shown`: whether it shows; `repeat`: the Repeat to
    /// place first.
    fn note_linked(&mut self, d: &Document, n: &Node, o: &FlattenOptions, at: At, (shown, repeat): (bool, Option<NodeId>), files: &mut Files) {
        let holds = match &n.kind {
            // Its file was read when the flattening was planned, and can't be read any more.
            NodeKind::PlacedDocument(_) if files.stays(n.id) => Holds { unread: 1, ..Holds::default() },
            NodeKind::PlacedDocument(p) if files.opens(at.file, n.id, &p.key) => files.placed_within(d, p, at.file),
            NodeKind::SymbolInstance { symbol, .. } if at.file.is_some() && !files.stays(n.id) => files.instance(d, n, symbol, at.file),
            _ => return,
        };
        // In a clipping path it clips by its box, which its art would change.
        if holds == Holds::default() || super::in_clipping_path(d, n.id) {
            return;
        }
        self.unread = self.unread.saturating_add(holds.unread);
        let stroked = at.leaf && !at.compound;
        let live_strokes = stroked && holds.live_strokes || o.text_to_outlines && holds.live_strokes_with_text;
        let live = LiveArt { id: n.id, text: o.text_to_outlines && holds.live_text, strokes: o.strokes_to_outlines && live_strokes };
        if shown && (live.text || live.strokes) {
            self.live.push(live);
        }
        let text = o.text_to_outlines && holds.text;
        let strokes = o.strokes_to_outlines && stroked && holds.strokes;
        if !text && !strokes {
            return;
        }
        self.changes = true;
        if shown && text {
            self.shown_text.push(n.id);
        }
        if shown && strokes {
            self.shown_strokes.push(n.id);
        }
        self.linked.push((n.id, at.file));
        // The art can have other bounds than the box of the placed document.
        self.changes_repeat_source = true;
        if let Some(repeat) = repeat
            && self.outline_repeats.last() != Some(&repeat)
        {
            self.outline_repeats.push(repeat);
        }
    }

    /// Note what the options `o` do to `n` and to everything under it.
    fn visit(&mut self, d: &Document, n: &Node, o: &FlattenOptions, at: At, files: &mut Files) {
        kept_seen(n);
        let file = if files.is_opened(n.id) { Some(n.id) } else { at.file };
        let shown = at.shown && n.visible;
        let mut holder = at.holder;
        let clipping = at.clipping || n.is_clipping_path();
        let repeat = if clipping {
            None
        } else {
            at.repeat.or_else(|| {
                matches!(&n.kind, NodeKind::Repeat(spec) if !matches!(spec.kind, vectorcraft_doc::pattern::RepeatKind::Mirror { .. })).then_some(n.id)
            })
        };
        if matches!(n.kind, NodeKind::Text(_)) {
            if o.text_to_outlines {
                self.changes = true;
                if shown {
                    self.shown_text.push(n.id);
                }
                self.steps.push(Step::Text { id: n.id, leaf: at.leaf && !at.compound });
                self.changes_repeat_source |= !clipping;
                if let Some(repeat) = repeat
                    && self.outline_repeats.last() != Some(&repeat)
                {
                    self.outline_repeats.push(repeat);
                }
                holder = Some(n.id);
            }
        } else {
            let strokes = o.strokes_to_outlines && !at.compound;
            if strokes && stroked(n) {
                self.changes = true;
                if shown {
                    self.shown_strokes.push(n.id);
                }
            }
            if strokes && at.leaf && matches!(n.kind, NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. }) {
                self.steps.push(Step::Leaf(n.id));
                holder = Some(n.id);
            }
        }
        if !o.preserve_overprints && overprints(n) {
            self.overprinted.push((n.id, holder));
        }
        if shown && o.is_overprinting_colorize(n) {
            self.changes = true;
            self.opaque.push(n.id);
        }
        if !clipping && (o.text_to_outlines || o.strokes_to_outlines) {
            self.note_linked(d, n, o, at, (shown, repeat), files);
        }
        let Some(children) = n.children() else { return };
        let inside = At {
            shown: shown && !matches!(n.kind, NodeKind::Compound { .. }),
            leaf: at.leaf && matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }),
            compound: at.compound || n.is_compound_shape(),
            holder,
            repeat,
            clipping,
            file,
        };
        for c in children {
            self.visit(d, c, o, inside, files);
        }
    }
}

/// Lend the composite fonts of `d` while the type of files opened in it is measured and outlined:
/// the fonts those files define joined `d` in this edit. Nothing is lent before a file is opened.
fn lend_opened_fonts(d: &Document, files: &Files) -> Option<vectorcraft_text::LentCompositeFonts<'static>> {
    (files.opened() > 0 && !d.composite_fonts.is_empty())
        .then(|| vectorcraft_text::FontDb::global().lend_document_composite_fonts(&d.composite_fonts))
}

/// The outer geometry-dependent Repeat containing a selected source object, if any. A Mirror
/// has a fixed axis.
fn source_repeat(d: &Document, id: NodeId) -> Option<NodeId> {
    let ancestors = d.ancestry(id)?;
    ancestors.into_iter().take_while(|ancestor| *ancestor != id).find(|ancestor| {
        d.node(*ancestor)
            .is_some_and(|n| matches!(&n.kind, NodeKind::Repeat(spec) if !matches!(spec.kind, vectorcraft_doc::pattern::RepeatKind::Mirror { .. })))
    })
}

/// Whether selected source type or placed documents must be placed before planning Flatten
/// Transparency.
pub fn needs_selected_repeat_placement(d: &Document, roots: &[NodeId], o: &FlattenOptions) -> bool {
    (o.text_to_outlines || o.strokes_to_outlines) && roots.iter().any(|id| source_repeat(d, *id).is_some() && source_changes_repeat(d, *id, o))
}

fn source_changes_repeat(d: &Document, id: NodeId, o: &FlattenOptions) -> bool {
    !super::in_clipping_path(d, id) && Kept::of(d, id, o, &mut Files::new()).changes_repeat_source
}

/// Place Repeats holding selected source roots before planning any geometry changes. Selected
/// roots follow their corresponding copies, including roots that do not need type outlines.
/// Unselected siblings stay editable. Nested placements use the same generation budget as
/// the rest of Flatten Transparency. `opened`, the groups of [`open_knockout_groups`], become their
/// copies too.
pub fn place_selected_repeat_sources(
    d: &mut Document,
    mut roots: Vec<NodeId>,
    opened: &mut Vec<NodeId>,
    o: &FlattenOptions,
    expansion: &mut crate::repeats::RepeatExpansion<'_>,
) -> Result<Vec<NodeId>> {
    loop {
        let ancestors: Vec<_> = roots.iter().map(|id| source_repeat(d, *id)).collect();
        let repeats: HashSet<_> = roots
            .iter()
            .zip(&ancestors)
            .filter(|(id, ancestor)| ancestor.is_some() && source_changes_repeat(d, **id, o))
            .filter_map(|(_, id)| *id)
            .collect();
        if repeats.is_empty() {
            roots.sort_by_key(|id| d.index_path(*id));
            return Ok(roots);
        }
        // Repeating a text frame gives it several copies. A thread cannot refer to those
        // independent copies as one frame, so do not silently detach or duplicate its story.
        if d.text_threads.iter().flatten().filter_map(|id| source_repeat(d, *id)).any(|repeat| repeats.contains(&repeat)) {
            return Err(EngineError::Other("Flatten Transparency: unthread the text in this Repeat before outlining its source".into()));
        }
        let mut by_repeat = std::collections::BTreeMap::<NodeId, Vec<NodeId>>::new();
        let mut remaining = vec![];
        for (id, ancestor) in roots.into_iter().zip(ancestors) {
            if let Some(repeat) = ancestor.filter(|repeat| repeats.contains(repeat)) {
                by_repeat.entry(repeat).or_default().push(id);
            } else {
                remaining.push(id);
            }
        }
        let changed: Vec<_> = by_repeat.keys().copied().filter(|id| changes_shapes_in(d, *id)).collect();
        expansion.painted_over |= !before_targets(d, &changed, vectorcraft_doc::live::max_generated())?.is_empty();
        let ids: Vec<_> = by_repeat.keys().copied().collect();
        d.keep_envelope_sources_each(&ids, |d, repeat| -> Result<()> {
            let group = by_repeat.remove(&repeat).unwrap_or_default();
            let held = opened.iter().filter(|id| source_repeat(d, **id) == Some(repeat));
            let mut tracked: HashMap<NodeId, Vec<NodeId>> = group.iter().chain(held).map(|id| (*id, vec![])).collect();
            expansion.replace_tracking(d, repeat, false, &mut tracked)?;
            *opened = opened.iter().flat_map(|id| tracked.remove(id).unwrap_or_else(|| vec![*id])).collect();
            for id in group {
                remaining.extend(tracked.remove(&id).unwrap_or_default());
            }
            Ok(())
        })?;
        roots = remaining;
    }
}

/// `roots` of `src` (`plain`: as plain art; `reaches`: where each can paint, clipped) in the
/// groups that flatten together ([`flatten_groups`]), each in paint order, by their first object.
/// Objects that overlap (as [`overlapping`] groups them) stay in one group when one of them is
/// inside a clip group or clipping layer: [`Places::fit`] then decides where they go. With
/// [`FlattenOptions::in_layers`], the art of an opacity mask or a pattern that is being edited is
/// grouped apart from the art of the page, which it is not drawn with.
pub fn groups(
    src: &Document,
    roots: &[NodeId],
    plain: &[Node],
    reaches: &[Option<Rect>],
    see_through: &[bool],
    o: &FlattenOptions,
) -> Result<Vec<Vec<usize>>> {
    let edited: Vec<bool> = roots.iter().map(|id| o.in_layers && src.is_edited_apart(*id)).collect();
    if !(edited.contains(&true) && edited.contains(&false)) {
        return groups_drawn_together(src, roots, plain, reaches, see_through, o);
    }
    let mut out = vec![];
    for side in [false, true] {
        // An object without a reach joins no other.
        let reaches: Vec<Option<Rect>> = reaches.iter().zip(&edited).map(|(r, e)| r.filter(|_| *e == side)).collect();
        let found = groups_drawn_together(src, roots, plain, &reaches, see_through, o)?;
        out.extend(found.into_iter().filter(|g| g.first().is_some_and(|&i| edited[i] == side)));
    }
    out.sort_by_key(|g| g.first().copied());
    Ok(out)
}

/// [`groups`] of objects that are drawn together, or have no reach.
fn groups_drawn_together(
    src: &Document,
    roots: &[NodeId],
    plain: &[Node],
    reaches: &[Option<Rect>],
    see_through: &[bool],
    o: &FlattenOptions,
) -> Result<Vec<Vec<usize>>> {
    // An image clipped to its regions, or to the pixels its art covers, opaque over white, reaches a
    // pixel past them; a group's image is no larger than the art it overlaps, so its pixels are no
    // wider than this.
    let opaque_edge = o.clips_opaque_images() || o.makes_ink_images(src);
    let ppi = o.line_art_ppi.min(o.gradient_ppi).max(1.0);
    let extent = |ids: &mut dyn Iterator<Item = usize>| ids.filter_map(|i| reaches[i].filter(finite)).reduce(|a, b| a.union(b)).unwrap_or_default();
    // Where the widest such pixel is wider than the margins of two reaches, objects that close
    // overlap too.
    let widest = if opaque_edge { 1.0 / raster_scale(extent(&mut (0..reaches.len())), ppi) } else { 0.0 };
    let grow = ((widest - 2.0) / 2.0).max(0.0);
    let near: Vec<Option<Rect>> = reaches.iter().map(|b| b.map(|b| b.inflate(grow, grow))).collect();
    let mut out = vec![];
    for g in overlapping(if grow > 0.0 { &near } else { reaches })? {
        let clipped = || clips_count() && g.iter().any(|&i| !clip_ancestors(src, roots[i]).is_empty());
        if g.len() < 2 || !g.iter().any(|&i| see_through[i]) || clipped() {
            out.push(g);
            continue;
        }
        let fringe = if opaque_edge { 1.0 / raster_scale(extent(&mut g.iter().copied()), ppi) } else { 0.0 };
        let local = |v: &[Option<Rect>]| g.iter().map(|&i| v[i]).collect::<Vec<_>>();
        let painted: Vec<Option<Rect>> = g.iter().map(|&i| painted(&plain[i])).collect();
        let see: Vec<bool> = g.iter().map(|&i| see_through[i]).collect();
        out.extend(flatten_groups(&local(reaches), &painted, &see, fringe)?.into_iter().map(|l| l.into_iter().map(|k| g[k]).collect::<Vec<_>>()));
    }
    out.sort_by_key(|g| g.first().copied());
    Ok(out)
}

/// The parts of `n` in a knockout group that remove the art below them and paint nothing: those at 0%
/// opacity, unless their opacity defines their knockout shape.
fn clear_elements(n: &Node) -> Vec<&Node> {
    let clear = |e: &Node| e.visible && e.opacity <= 0.0 && !e.knockout_shape;
    match n.children().filter(|_| n.passes_knockout_through()) {
        Some(children) => Node::knockout_elements(children).into_iter().map(|e| &**e).filter(|e| clear(e)).collect(),
        None if clear(n) => vec![n],
        None => vec![],
    }
}

/// The objects a queue entry can replace and the lower parts it can composite over.
struct Part {
    g: Vec<usize>,
    keep_layer_alpha: bool,
    carried: Option<Arc<Carried>>,
}

impl Part {
    /// Queues the objects `under` a part, if any, over the lower parts that are below it.
    fn queue_under(queue: &mut Vec<Self>, under: Vec<usize>, keep_layer_alpha: bool, carried: &Option<Arc<Carried>>) {
        if !under.is_empty() {
            queue.push(Self { g: under, keep_layer_alpha, carried: carried.clone() });
        }
    }

    /// Queues `parts`, in paint order, each over those before it and what was `carried` below them all.
    fn queue_split(queue: &mut Vec<Self>, parts: Vec<Vec<usize>>, keep_layer_alpha: bool, carried: Option<Arc<Carried>>) {
        let objects: Arc<Vec<usize>> = Arc::new(parts.iter().flatten().copied().collect());
        let mut end = 0;
        queue.extend(parts.into_iter().map(|g| {
            let prefix =
                if end == 0 { carried.clone() } else { Some(Arc::new(Carried { objects: Arc::clone(&objects), end, earlier: carried.clone() })) };
            end += g.len();
            Self { g, keep_layer_alpha, carried: prefix }
        }));
    }
}

/// The objects of a plan with clear parts ([`clear_elements`]). Without such an object, art that it
/// removes and that is not in the same flat art would show again, so it stays as it is then.
struct ClearObjects {
    /// Each with where each of its clear parts can paint, in paint order.
    areas: Vec<(usize, Vec<Rect>)>,
    /// Those found to stay so far, in paint order.
    staying: Vec<usize>,
    /// Where the painting elements of groups with clear parts can paint.
    painting: Option<LayerBounds>,
}

impl ClearObjects {
    /// Where the painting elements of groups with clear parts can paint.
    fn painting_bounds(&self, plain: &[Node], reaches: &[Option<Rect>]) -> Result<Option<LayerBounds>> {
        let mut entries = vec![];
        for &(i, _) in &self.areas {
            vectorcraft_doc::cancel::check()?;
            let Some((children, shown)) = plain[i].children().filter(|_| plain[i].passes_knockout_through()).zip(reaches[i]) else { continue };
            let painting = Node::knockout_elements(children).into_iter().filter(|e| e.opacity > 0.0);
            entries.extend(painting.filter_map(|e| reach(e).map(|r| (i, r.intersect(shown)))).filter(|(_, r)| r.area() > 0.0));
        }
        LayerBounds::build(&mut entries)
    }

    /// Whether object `i` has a clear part that `removes` something.
    fn any_part(&self, i: usize, removes: &dyn Fn(Rect) -> Result<bool>) -> Result<bool> {
        let Ok(at) = self.areas.binary_search_by_key(&i, |(i, _)| *i) else { return Ok(false) };
        for &area in &self.areas[at].1 {
            if removes(area)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The parts that `g` and the objects `under` it flatten in, when an object of `g` removes one of
    /// `under`: those between the objects that stay, which are added to [`Self::staying`]. All are in
    /// paint order.
    fn split(&mut self, places: &Places<'_>, g: &[usize], under: &[usize]) -> Result<Option<Vec<Vec<usize>>>> {
        let Some(top) = under.last().filter(|_| !self.areas.is_empty()) else { return Ok(None) };
        let mut lowest = None;
        for &i in g {
            if self.any_part(i, &|area| places.knocks_out_one_of(i, area, top + 1, &|k| under.binary_search(&k).is_ok()))? {
                lowest = Some(i);
                break;
            }
        }
        let Some(mut last) = lowest else { return Ok(None) };
        let mut all = [under, g].concat();
        all.sort_unstable();
        let (mut parts, mut part) = (vec![], vec![]);
        let mut retained: Vec<usize> = vec![];
        for &i in &all {
            let removes = |area: Rect| -> Result<bool> {
                let stays = |k: usize| retained.binary_search(&k).is_ok();
                let flattens = |k: usize| all.binary_search(&k).is_ok() && !stays(k);
                Ok(places.knocks_out_one_of(i, area, last + 1, &flattens)?
                    || places.knocks_out_indexed(i, area, self.painting.as_ref(), last + 1, &stays)?)
            };
            if i == last || (i > last && self.any_part(i, &removes)?) {
                last = i;
                retained.push(i);
                parts.push(std::mem::take(&mut part));
            } else {
                part.push(i);
            }
        }
        parts.push(part);
        parts.retain(|part| !part.is_empty());
        self.staying.extend(retained);
        self.staying.sort_unstable();
        Ok(Some(parts))
    }
}

/// [`split_placed_source_groups`] without the objects of `clear` that remove an object of another run.
/// Those stay, and are added to [`ClearObjects::staying`].
fn placed_runs(
    src: &Document,
    roots: &[NodeId],
    (reaches, reads): (&[Option<Rect>], &[bool]),
    groups: Vec<Vec<usize>>,
    clear: &mut ClearObjects,
    o: &FlattenOptions,
) -> Result<Vec<(Vec<usize>, bool)>> {
    let mut runs = split_placed_source_groups(src, roots, reaches, reads, groups, &o.target_clip_layers)?;
    if clear.areas.is_empty() {
        return Ok(runs);
    }
    let places = Places::new(src, roots, reaches, reads, &clear.staying, o)?;
    let mut run_of: Vec<Option<usize>> = vec![None; roots.len()];
    for (run, (g, _)) in runs.iter().enumerate() {
        g.iter().for_each(|&i| run_of[i] = Some(run));
    }
    let mut staying: Vec<usize> = vec![];
    for &(i, _) in &clear.areas {
        let own = run_of[i];
        let another = |k: usize| run_of[k].is_some() && run_of[k] != own;
        if own.is_some() && clear.any_part(i, &|area| places.knocks_out_one_of(i, area, i, &another))? {
            staying.push(i);
            // Apart from every run.
            run_of[i] = Some(runs.len());
        }
    }
    runs.iter_mut().for_each(|(g, _)| g.retain(|i| staying.binary_search(i).is_err()));
    runs.retain(|(g, _)| !g.is_empty());
    clear.staying.extend(staying);
    clear.staying.sort_unstable();
    Ok(runs)
}

/// [`groups`] without the objects that stay as they are, and [`ClearObjects`]: with
/// [`FlattenOptions::in_layers`], those that remove art that is not flattened or the paint of a clipping
/// path ([`Places::knocks_out_kept`]) stay.
fn groups_around_clear(
    src: &Document,
    roots: &[NodeId],
    plain: &[Node],
    (reaches, reads): (&[Option<Rect>], &[bool]),
    joining: &[bool],
    o: &FlattenOptions,
) -> Result<(Vec<Vec<usize>>, ClearObjects)> {
    let area = |(i, n): (usize, &Node)| {
        let shown = reaches[i]?;
        let areas: Vec<Rect> = clear_elements(n).into_iter().filter_map(|e| reach(e).map(|r| r.intersect(shown))).collect();
        (!areas.is_empty()).then_some((i, areas))
    };
    let areas = if o.in_layers { plain.iter().enumerate().filter_map(area).collect() } else { vec![] };
    let mut clear = ClearObjects { areas, staying: vec![], painting: None };
    if !clear.areas.is_empty() {
        let places = Places::new(src, roots, reaches, reads, &[], o)?;
        clear.painting = clear.painting_bounds(plain, reaches)?;
        for &(i, _) in &clear.areas {
            let end = clear.staying.last().map_or(0, |last| last + 1);
            if clear.any_part(i, &|area| {
                Ok(places.knocks_out_kept(i, area)?
                    || places.knocks_out_indexed(i, area, clear.painting.as_ref(), end, &|k| clear.staying.binary_search(&k).is_ok())?)
            })? {
                clear.staying.push(i);
            }
        }
    }
    let staying = &clear.staying;
    if staying.is_empty() {
        return Ok((groups(src, roots, plain, reaches, joining, o)?, clear));
    }
    let mut left = reaches.to_vec();
    staying.iter().for_each(|&i| left[i] = None);
    let mut groups = groups(src, roots, plain, &left, joining, o)?;
    // Without a reach, each of them is a group of its own.
    groups.retain(|g| !g.iter().any(|i| staying.binary_search(i).is_ok()));
    Ok((groups, clear))
}

/// The clipping paths around the objects of one plan, each looked for once among the members of its
/// clip and evaluated once ([`clip_outline_path`]).
#[derive(Default)]
struct ClipOutlines {
    paths: vectorcraft_doc::ClippingPathCache,
    outlines: HashMap<NodeId, std::result::Result<Option<Arc<Node>>, TooManyLiveObjects>>,
}

/// The fills of the clipping paths around the objects of one group, behind its art.
struct ClipFills {
    /// The clipping paths looked at that have a fill.
    seen: HashSet<NodeId>,
    /// Where the fills are drawn.
    area: Rect,
    /// The clip group made for each fill.
    fills: Vec<Arc<Node>>,
}

/// Where the fills of clipping paths are drawn behind art inside `extent`. In the document, where
/// regions of a fill alone are left out, that takes in the outer pixels of an image of the art.
fn clip_fill_area(extent: Rect, o: &FlattenOptions) -> Rect {
    if !o.in_layers {
        return extent;
    }
    let px = 1.0 / raster_scale(extent, o.line_art_ppi.min(o.gradient_ppi).max(1.0));
    extent.inflate(2.0 * px, 2.0 * px)
}

/// `plain` (object `id` of `src` as plain art) inside a clip group for each clip group and
/// clipping layer around `id`, innermost first, each clipped by that group's or layer's clipping
/// path. `plain` itself when nothing around it clips. With `fills`, the fill of each clipping path
/// not in them yet goes behind the art, inside their area, and is added to them. Also return whether
/// any enclosing clipping path exceeds the live budget.
fn clipped_by_ancestors(
    src: &Document,
    id: NodeId,
    plain: &Node,
    mut fills: Option<&mut ClipFills>,
    outlines: &mut ClipOutlines,
    left: &mut u64,
) -> (Node, bool) {
    let mut out = plain.clone();
    if !clips_count() {
        return (out, false);
    }
    let mut refused = false;
    let ancestry = src.ancestry(id).unwrap_or_default();
    for pair in ancestry.windows(2).rev() {
        let Some(above) = src.node(pair[0]).filter(|n| n.clips()) else { continue };
        let Some(clip) = outlines.paths.get(src, above.id).and_then(|id| src.node(id)) else { continue };
        // The clipping path itself is not clipped art.
        if clip.id == pair[1] {
            continue;
        }
        // Its outline, unpainted: the group or layer around the object still paints the path.
        // Nothing to clip by hides the clipped art, as in the compositor.
        let outline = outlines.outlines.entry(clip.id).or_insert_with(|| clip_outline_path(clip, left));
        let path = match outline {
            Ok(Some(path)) => path,
            Ok(None) => {
                out.visible = false;
                return (out, refused);
            }
            Err(_) => {
                // Keep the possible reach of art whose clipping region is unknown.
                refused = true;
                continue;
            }
        };
        // Each clip group made here marks its clipping path: the fill copied from the clipping
        // path keeps that path's mark, and would clip in its place.
        let mut children = vec![path.clone()];
        // The renderer paints the fill behind the clipped art.
        if let Some(fills) = &mut fills
            && !fills.seen.contains(&clip.id)
            && let Some(fill) = clip.clip_paint().fill
        {
            fills.seen.insert(clip.id);
            let mut area = Node::path(clip.id, shapes::rectangle(fills.area), Appearance::default());
            area.set_clipping_path(true);
            let mut at = Node::group(above.id, vec![Arc::new(area), Arc::new(fill)]);
            at.set_clips(true);
            let at = Arc::new(at);
            fills.fills.push(at.clone());
            children.push(at);
        }
        children.push(Arc::new(out));
        let mut g = Node::group(above.id, children);
        g.set_clips(true);
        out = g;
    }
    (out, refused)
}

/// [`clipped_by_ancestors`] for each of `roots`, whose plain art is `plain`. The clipping paths
/// around art that can show in `regions` come first and take from `left`. Those only around art at
/// 0% opacity that knocks nothing out or outside `regions` take from `unshown_left`. Art that shows
/// nothing needs no region and stays as it is.
fn clipped_roots(
    src: &Document,
    roots: &[NodeId],
    plain: &[Node],
    regions: Option<&[Rect]>,
    outlines: &mut ClipOutlines,
    (left, unshown_left): (&mut u64, &mut u64),
) -> (Vec<Node>, Vec<bool>) {
    let unshown = |n: &Node, id| shows_nothing(src, id, n) || regions.is_some_and(|rs| !OutlineOutput::new(rs, src, id).reaches(|| reach(n)));
    let mut order: Vec<_> = plain.iter().zip(roots).enumerate().map(|(i, (n, &id))| (unshown(n, id), i, n, id)).collect();
    order.sort_by_key(|(unshown, i, ..)| (*unshown, *i));
    let mut clipped: Vec<_> = order
        .into_iter()
        .map(|(unshown, i, n, id)| {
            let left = if unshown { &mut *unshown_left } else { &mut *left };
            (i, if reach(n).is_some() { clipped_by_ancestors(src, id, n, None, outlines, left) } else { (n.clone(), false) })
        })
        .collect();
    clipped.sort_by_key(|(i, _)| *i);
    clipped.into_iter().map(|(_, clipped)| clipped).unzip()
}

/// Whether part of `area`, where object `id` of `src` can paint, lies inside every clipping path
/// around it that `outlines` holds the region of. Only their boxes count when a container around the
/// object is live or has effects, which can draw its art elsewhere.
fn shows_in_known_clips(src: &Document, id: NodeId, area: Rect, outlines: &ClipOutlines) -> bool {
    let ancestry = src.ancestry(id).unwrap_or_default();
    let around = ancestry.get(..ancestry.len().saturating_sub(1)).unwrap_or_default();
    let moved = around.iter().filter_map(|a| src.node(*a)).any(|n| vectorcraft_doc::live::is_live(n) || has_effects(n));
    let mut page = if moved { ClippedPage::under_effects(area) } else { ClippedPage::new(area) };
    for pair in ancestry.windows(2) {
        let Some(clip) = src.node(pair[0]).and_then(Node::clipping_path) else { continue };
        if clip.id != pair[1]
            && let Some(Ok(Some(region))) = outlines.outlines.get(&clip.id)
            && let NodeKind::Path { path, rule, .. } = &region.kind
        {
            page = page.clipped_by(path, *rule);
        }
    }
    !page.is_empty()
}

/// Whether layer or group `n` draws what it holds as it is: opaque, in Normal mode, not isolated.
fn draws_as_is(n: &Node) -> bool {
    n.opacity >= 1.0 && n.blend == BlendMode::Normal && !n.isolate
}

/// `items` (in paint order, each an object and the layers and groups around it, outermost first,
/// that don't draw it as it is) with the objects of each such layer or group in one group with its
/// opacity, blend mode and isolation, from the `depth`th around them on: they then composite
/// together as that layer or group draws them.
fn in_groups(items: Vec<(Vec<&Node>, Node)>, depth: usize) -> Vec<Node> {
    let mut out = vec![];
    let mut items = items.into_iter().peekable();
    while let Some((around, n)) = items.next() {
        let Some(a) = around.get(depth).copied() else {
            out.push(n);
            continue;
        };
        let mut run = vec![(around, n)];
        while let Some(next) = items.next_if(|(around, _)| around.get(depth).is_some_and(|b| b.id == a.id)) {
            run.push(next);
        }
        let mut g = Node::group(a.id, in_groups(run, depth + 1).into_iter().map(Arc::new).collect());
        (g.opacity, g.blend, g.isolate) = (a.opacity, a.blend, a.isolate);
        out.push(g);
    }
    out
}

/// Copies objects `roots` of `src` into an [`isolated_doc`], without the art in them that draws nothing
/// ([`drawn_root`], which also takes `keeps_wraps`). Beside art of a knockout page, sets
/// Knockout Group to Off on neutral roots of an edited opacity mask or pattern only if they have
/// no effective knockout from their enclosing layers or groups.
fn isolated_roots(src: &Document, roots: &[NodeId], keeps_wraps: bool) -> Document {
    let mixed = roots.iter().any(|id| src.in_knockout_page(*id));
    let root = |id: &NodeId| {
        let mut n = drawn_root(src, *id, keeps_wraps)?;
        if mixed && n.knockout == Knockout::Neutral && src.is_edited_apart(*id) && !crate::envelope::in_knockout_group(src, *id) {
            n.knockout = Knockout::Off;
        }
        Some(n)
    };
    isolated_doc(src, roots.iter().filter_map(root).collect())
}

/// `doc` as a page that is a knockout group or not.
fn with_page_knockout(doc: &Document, page_knockout: bool) -> Cow<'_, Document> {
    if doc.page_knockout == page_knockout {
        return Cow::Borrowed(doc);
    }
    let mut doc = doc.clone();
    doc.page_knockout = page_knockout;
    Cow::Owned(doc)
}

/// Whether the page or a layer or group around object `id` of `src` is a knockout group.
fn knocks_out_around(src: &Document, id: NodeId) -> bool {
    src.in_knockout_page(id) || own_layers(src, id, None).iter().any(|a| matches!(a.knockout, Knockout::On))
}

/// The elements that `n` is in a knockout group.
fn elements_of(n: &Node) -> Vec<&Node> {
    match n.children().filter(|_| n.passes_knockout_through()) {
        Some(children) => Node::knockout_elements(children).into_iter().map(|e| &**e).collect(),
        None => vec![n],
    }
}

/// Whether every element that `n` is in a knockout group hides the art below it only as far as it paints
/// ([`hides_as_it_paints`]).
fn elements_hide_as_they_paint(n: &Node) -> bool {
    let elements = elements_of(n);
    !elements.is_empty() && elements.into_iter().all(hides_as_it_paints)
}

/// Whether object `id` of `src`, drawn as `art`, hides the art below it only as far as it paints
/// ([`hides_as_it_paints`]) among the elements of the knockout group that holds the `depth` outermost
/// layers and groups around it. A layer or group below those that is one element hides what is below it as
/// far as the art in it paints.
fn hides_by_alpha(src: &Document, id: NodeId, depth: usize, art: &Node) -> bool {
    match own_layers(src, id, None).into_iter().skip(depth).find(|a| !a.passes_knockout_through()) {
        Some(a) => a.knockout_shape || (a.opacity >= 1.0 && a.blend == BlendMode::Normal && !masked(a) && !reads_backdrop(art)),
        None => elements_hide_as_they_paint(art),
    }
}

/// Whether element `e` of a knockout group hides the art below it only as far as it paints: its opacity
/// and mask define its knockout shape ([`Node::knockout_shape`]), or it has none.
/// A piece of a mesh-warped image hides all inside its outline ([`Node::knocked_out_outline`]).
fn hides_as_it_paints(e: &Node) -> bool {
    e.knockout_shape || (e.opacity >= 1.0 && !masked(e) && e.knocked_out_outline().is_none())
}

/// The images looked at in one plan, by key, each with whether it has see-through pixels.
#[derive(Default)]
struct SeeThroughPixels(std::cell::RefCell<HashMap<String, bool>>);

impl SeeThroughPixels {
    /// Whether `im`, an image of `d` or one with pixels of its own, has see-through pixels.
    fn shown_by(&self, d: &Document, im: &ImageObject) -> bool {
        if let Some(&known) = self.0.borrow().get(&im.key) {
            return known;
        }
        let shows = im.pixels.as_deref().or_else(|| d.images.get(&im.key)).is_some_and(super::analysis::see_through);
        self.0.borrow_mut().insert(im.key.clone(), shows);
        shows
    }
}

/// Whether `n`, plain art of `d`, has see-through paint, blending, effects, masks or images with
/// see-through pixels.
fn shows_through(d: &Document, n: &Node, o: &FlattenOptions, pixels: &SeeThroughPixels) -> bool {
    if o.shows_transparency(d, n) || o.draws_see_through_image(n) || shows_transparent_tiles(d, n, o) {
        return true;
    }
    let mut image = false;
    n.walk(&mut |c| {
        if let NodeKind::Image(im) = &c.kind {
            image = image || (c.visible && (Document::color_mask_of(c).is_some() || pixels.shown_by(d, im)));
        }
    });
    image
}

/// Whether element `e` of a knockout group shows some of the art below it. The other elements hide it
/// whole, however see-through their object opacity and mask make them.
fn element_shows_below(d: &Document, e: &Node, o: &FlattenOptions, pixels: &SeeThroughPixels) -> bool {
    if e.knockout_shape || e.knocked_out_outline().is_some() {
        return e.knockout_shape;
    }
    let mut shape = Node { opacity: 1.0, blend: BlendMode::Normal, ..e.clone() };
    if masked(e) {
        shape.extras_mut().mask = None;
    }
    shows_through(d, &shape, o, pixels)
}

/// Whether the art below `n`, plain art of `d` in a knockout group, shows through all of its elements as
/// far as they are see-through.
fn knocked_out_art_shows(d: &Document, n: &Node, o: &FlattenOptions, pixels: &SeeThroughPixels) -> bool {
    let elements = elements_of(n);
    !elements.is_empty() && elements.iter().all(|e| hides_as_it_paints(e) && element_shows_below(d, e, o, pixels))
}

/// How much of the art below it an object hides in a knockout group.
struct Hiding {
    id: NodeId,
    /// Some art shows through it where it is an element of the group, or its members are.
    as_element: bool,
    /// Some art shows through it where a group or layer around it is the element.
    in_element: bool,
}

/// How much of the art below them `objects` hide, each with its plain art of `d`, for [`removes`]. Only a
/// flattening in the document over a backdrop needs it.
fn hiding_below<'a>(d: &Document, objects: impl Iterator<Item = (NodeId, &'a Node)>, o: &FlattenOptions, pixels: &SeeThroughPixels) -> Vec<Hiding> {
    if !o.in_layers || o.preserve_alpha {
        return vec![];
    }
    let hiding = |(id, n): (NodeId, &Node)| Hiding {
        id,
        as_element: elements_of(n).into_iter().any(|e| element_shows_below(d, e, o, pixels)),
        in_element: shows_through(d, n, o, pixels),
    };
    objects.map(hiding).collect()
}

/// What [`removes`] found for each innermost layer or group, by whether the object is on a knockout page.
type KnownRemovals = std::cell::RefCell<HashMap<(Option<NodeId>, bool), bool>>;

/// Whether the art of the objects `over` object `id` of `src`, the topmost of which is `top`, removes it
/// from under them: a knockout page or group is around them all, and they hide it whole. `known` keeps the
/// answer for each innermost layer or group around both, apart for objects on a knockout page and others.
fn removes(src: &Document, id: NodeId, top: Option<NodeId>, over: &[Hiding], known: &KnownRemovals) -> bool {
    let own = own_layers(src, id, top).len();
    let mut shared = own_layers(src, id, None);
    shared.truncate(shared.len().saturating_sub(own));
    let page = src.in_knockout_page(id);
    let holder = (shared.last().map(|a| a.id), page);
    if let Some(&removes) = known.borrow().get(&holder) {
        return removes;
    }
    let knocks_out = shared.iter().fold(page, |knockout, a| a.knocks_out(knockout));
    let removes = knocks_out && !over.iter().any(|h| shows_below_in(src, h, &shared));
    known.borrow_mut().insert(holder, removes);
    removes
}

/// Whether some art in the knockout group that the innermost of `shared` is or is in, layers and groups of
/// `src` from the outermost on, shows through the object of `h` above it.
fn shows_below_in(src: &Document, h: &Hiding, shared: &[&Node]) -> bool {
    let around = own_layers(src, h.id, None);
    if !shared.iter().enumerate().all(|(depth, a)| around.get(depth).is_some_and(|b| b.id == a.id)) {
        return true;
    }
    let mut own = around.into_iter().skip(shared.len()).skip_while(|a| a.passes_knockout_through());
    // The element hides at full object opacity, but what is in it hides only as far as it paints.
    match own.next() {
        Some(element) => h.in_element || element.knockout_shape || has_effects(element) || own.any(Node::shows_own_transparency),
        None => h.as_element,
    }
}

/// The objects `g`, in paint order, in runs that hide what is below them in the knockout page or group
/// around all of them in one way each: whole, or as far as they paint ([`hides_by_alpha`]). What a layer
/// or group draws as one element stays in one run. Opaque objects hide the same art in both ways, so they
/// join the run below them. `None` when there is one way, when no object that hides as far as it paints is
/// `over_art`, and outside a knockout page or group. `None` too when an object that hides whole can become
/// an image, which hides only as far as it paints. `in_group` leaves out knockout pages.
fn runs_by_knockout_shape(
    src: &Document,
    roots: &[NodeId],
    g: &[usize],
    (plain, see_through): (&[Node], &[bool]),
    over_art: impl Fn(usize) -> bool,
    in_group: bool,
) -> Option<Vec<Vec<usize>>> {
    let top = roots[*g.last()?];
    let shared = g.iter().map(|&i| own_layers(src, roots[i], None).len() - own_layers(src, roots[i], Some(top)).len()).min()?;
    let around = own_layers(src, top, None);
    let around = &around[..shared];
    let knockout = around.iter().fold(src.in_knockout_page(top), |knockout, a| a.knocks_out(knockout));
    if !knockout || in_group && around.iter().all(|a| a.passes_knockout_through()) {
        return None;
    }
    // Each element with its objects and whether it hides as far as it paints, `None` for opaque art.
    let mut elements: Vec<(NodeId, Vec<usize>, Option<bool>)> = vec![];
    for &i in g {
        let own = own_layers(src, roots[i], None).into_iter().skip(shared).find(|a| !a.passes_knockout_through());
        let element = own.map_or(roots[i], |a| a.id);
        let opaque = !see_through[i] && own.is_none_or(|a| a.opacity >= 1.0 && a.blend == BlendMode::Normal && !masked(a));
        let by_alpha = (!opaque).then(|| hides_by_alpha(src, roots[i], shared, &plain[i]));
        match elements.last_mut() {
            Some((id, objects, all)) if *id == element => {
                objects.push(i);
                *all = match (*all, by_alpha) {
                    (Some(a), Some(b)) => Some(a && b),
                    (a, b) => a.or(b),
                };
            }
            _ => elements.push((element, vec![i], by_alpha)),
        }
    }
    let objects_in = |way: bool| elements.iter().filter(move |e| e.2 == Some(way)).flat_map(|e| &e.1);
    if !objects_in(true).any(|&i| over_art(i)) || objects_in(false).any(|&i| can_become_image(&plain[i])) {
        return None;
    }
    let mut runs: Vec<(Vec<usize>, Option<bool>)> = vec![];
    for (_, objects, by_alpha) in elements {
        match runs.last_mut() {
            Some((run, way)) if way.is_none() || by_alpha.is_none() || *way == by_alpha => {
                run.extend(objects);
                *way = way.or(by_alpha);
            }
            _ => runs.push((objects, by_alpha)),
        }
    }
    (runs.len() > 1).then(|| runs.into_iter().map(|(run, _)| run).collect())
}

/// `roots` of `src`, with the objects in a plain group of a knockout layer or group in the place of the
/// group when some see-through ones hide the art below them whole and others only as far as they paint.
/// One piece of flat art hides art in one way, so the plan has to tell those objects apart
/// (`runs_by_knockout_shape`). → the objects to flatten, and the groups that were opened and hold one of
/// them, each before those inside it. A group stays around what replaces its objects, and
/// [`remove_emptied_groups`] removes one that has nothing left. A group that type runs around, or that
/// holds hidden or locked objects, stays one object: the flat art takes its wrap, and the options of the
/// flattening reach the hidden objects.
/// Fails where planning the objects fails.
pub fn open_knockout_groups(src: &Document, roots: Vec<NodeId>, o: &FlattenOptions) -> Result<(Vec<NodeId>, Vec<NodeId>)> {
    // A group whose members are elements of the knockout group around it, and separate objects.
    fn is_plain_group(n: &Node) -> bool {
        matches!(n.kind, NodeKind::Group { .. }) && n.passes_knockout_through() && !is_live_group(n) && !is_wrap_object(n)
    }
    // Whether group `n` can be opened, with its objects and the groups that hold them, itself included.
    fn open<'a>(n: &'a Node, editable: &dyn Fn(NodeId) -> bool, objects: &mut Vec<&'a Node>, groups: &mut Vec<NodeId>) -> bool {
        let (found, place) = (objects.len(), groups.len());
        groups.push(n.id);
        let opens = n.children().into_iter().flatten().filter(|c| !c.is_guide()).all(|c| {
            if !c.visible || !editable(c.id) {
                return false;
            }
            if is_plain_group(c) {
                return open(c, editable, objects, groups);
            }
            objects.push(c);
            true
        });
        if objects.len() == found {
            groups.truncate(place);
        }
        opens
    }
    let editable = src.editable();
    let mut groups = vec![];
    let mut out = Vec::with_capacity(roots.len());
    for id in roots {
        let Some(n) = src.node(id).filter(|n| o.balance > 0.0 && is_plain_group(n)) else {
            out.push(id);
            continue;
        };
        let around = own_layers(src, id, None);
        let knockout = around.iter().fold(src.in_knockout_page(id), |knockout, a| a.knocks_out(knockout));
        let on_page = around.iter().all(|a| a.passes_knockout_through());
        let (mut objects, mut opened) = (vec![], vec![]);
        // Objects of a knockout page flatten apart only where the flat art keeps its opacity.
        let opens = knockout && (o.preserve_alpha || !on_page) && open(n, &editable, &mut objects, &mut opened);
        let in_both_ways = |ids: &HashSet<NodeId>| {
            let ways: HashSet<bool> = objects.iter().filter(|n| ids.contains(&n.id)).map(|n| elements_hide_as_they_paint(n)).collect();
            ways.len() == 2
        };
        let members: Vec<NodeId> = objects.iter().map(|n| n.id).collect();
        // The plan of the objects finds the see-through ones, also by the art of symbols, patterns and brushes.
        let splits = opens
            && in_both_ways(&members.iter().copied().collect())
            && in_both_ways(&plan(src, &members, o, false, None)?.transparent.into_iter().collect());
        if splits {
            out.extend(members);
            groups.append(&mut opened);
        } else {
            out.push(id);
        }
    }
    Ok((out, groups))
}

/// Removes those of `groups` ([`open_knockout_groups`]) from `d` that hold nothing after flattening, when
/// the flat art of their objects went elsewhere.
pub fn remove_emptied_groups(d: &mut Document, groups: &[NodeId]) -> Result<()> {
    for id in groups.iter().rev() {
        if d.node(*id).is_some_and(|n| n.children().is_some_and(|children| children.is_empty())) {
            d.remove(*id)?;
        }
    }
    Ok(())
}

/// Whether flattening can make an image of plain art `n`: it has art other than solid fills and strokes.
fn can_become_image(n: &Node) -> bool {
    if !n.visible || n.is_guide() {
        return false;
    }
    let solid = |i: &AppearanceItem| !i.visible() || i.paint().is_none() || matches!(i.paint(), Paint::Solid { .. });
    matches!(n.kind, NodeKind::Image(_) | NodeKind::Mesh(_))
        || masked(n)
        || has_effects(n)
        || !n.appearance.items.iter().all(solid)
        || n.children().is_some_and(|children| children.iter().any(|c| can_become_image(c)))
}

/// Whether the flat art of `objects` of `src`, in paint order, needs the groups and layers around them
/// ([`in_containers`]): one of them is in a knockout group or on a knockout page, or one that blends with
/// the art below it (`true`) is in an isolated group or layer that does not hold them all.
fn needs_containers(src: &Document, objects: &[(NodeId, bool)]) -> bool {
    let ends = [objects.first(), objects.last()].map(|end| end.map(|(id, _)| *id));
    let isolated = |id: NodeId| ends.iter().any(|end| own_layers(src, id, *end).iter().any(|a| a.isolate));
    objects.iter().any(|&(id, blends)| knocks_out_around(src, id) || (blends && isolated(id)))
}

/// An object that flattens on a knockout page or in a knockout group, and what it is in.
struct Contained<'a> {
    /// The layers and groups around it that draw it apart from the art around them, outermost first, each
    /// with whether the flat art leaves it, so that it is drawn with its opacity and blend mode.
    around: Vec<(&'a Node, bool)>,
    /// The object, in a clip group for each clip group and clipping layer around it
    /// ([`clipped_by_ancestors`]).
    art: Node,
    /// It is under the objects that flatten, and stays.
    under: bool,
}

impl<'a> Contained<'a> {
    /// `art` of object `id` of `src`, `under` the objects that flatten, the topmost of which is `top`.
    fn new(src: &'a Document, id: NodeId, top: Option<NodeId>, under: bool, art: Node) -> Self {
        let all = own_layers(src, id, None);
        let shared = if under { all.len().saturating_sub(own_layers(src, id, top).len()) } else { all.len() };
        let looks = |a: &Node| a.opacity < 1.0 || a.blend != BlendMode::Normal || a.knockout_shape;
        let around = all.into_iter().enumerate().map(|(depth, a)| (a, depth >= shared && looks(a)));
        Self { around: around.filter(|(a, _)| !a.passes_knockout_through()).collect(), art, under }
    }

    /// Take the object out of the clip group that [`clipped_by_ancestors`] made for `a` → what else that
    /// group holds: its clipping path, then the fill behind the art. Empty when there is no such group.
    fn take_clip(&mut self, a: &Node) -> Vec<Arc<Node>> {
        if !self.art.visible || self.art.id != a.id || !self.art.clips() {
            return vec![];
        }
        let mut clip = self.art.children_mut().map(std::mem::take).unwrap_or_default();
        if let Some(art) = clip.pop() {
            self.art = Arc::unwrap_or_clone(art);
        }
        clip
    }
}

/// `items` in paint order, in one group for each layer or group around them, which draws them together
/// and clips them once. They then knock each other out as they do in the document. The objects that stay
/// under the others are apart from them when `apart`. If not, type does not run around those that stay.
fn in_containers(mut items: Vec<Contained<'_>>, apart: bool) -> InContainers {
    let mut staying = vec![];
    if apart {
        let above = items.split_off(items.partition_point(|item| item.under));
        let mut art = nested(items, 0, &mut staying);
        let first = art.len();
        art.extend(nested(above, 0, &mut staying));
        return InContainers { art, first, staying };
    }
    for item in items.iter_mut().filter(|item| item.under) {
        clear_wraps(&mut item.art);
    }
    InContainers { art: nested(items, 0, &mut staying), first: 0, staying }
}

/// What [`in_containers`] returns.
struct InContainers {
    /// The art in paint order.
    art: Vec<Arc<Node>>,
    /// How many of its nodes hold only objects that stay.
    first: usize,
    /// The objects that stay, as they are in the art.
    staying: Vec<Arc<Node>>,
}

/// [`in_containers`] from the `depth`th layer or group around `items` on.
/// Adds the objects that stay to `staying`.
fn nested(items: Vec<Contained<'_>>, depth: usize, staying: &mut Vec<Arc<Node>>) -> Vec<Arc<Node>> {
    let mut out = vec![];
    let mut items = items.into_iter().peekable();
    while let Some(item) = items.next() {
        let Some((a, looks)) = item.around.get(depth).copied() else {
            let art = Arc::new(item.art);
            if item.under {
                staying.push(art.clone());
            }
            out.push(art);
            continue;
        };
        let mut run = vec![item];
        while let Some(next) = items.next_if(|item| item.around.get(depth).is_some_and(|(b, other)| b.id == a.id && *other == looks)) {
            run.push(next);
        }
        let mut children: Vec<Arc<Node>> = vec![];
        for item in &mut run {
            let mut clip = item.take_clip(a).into_iter();
            // The path of a flattened object is last: type can run around it.
            if let Some(path) = clip.next() {
                match children.first_mut() {
                    Some(first) => *first = path,
                    None => children.push(path),
                }
            }
            children.extend(clip);
        }
        let clips = !children.is_empty();
        children.extend(nested(run, depth + 1, staying));
        let mut g = Node::group(a.id, children);
        g.set_clips(clips);
        (g.isolate, g.knockout) = (a.isolate, a.knockout);
        if looks {
            (g.opacity, g.blend, g.knockout_shape) = (a.opacity, a.blend, a.knockout_shape);
        }
        out.push(Arc::new(g));
    }
    out
}

/// The layers and groups around object `id` of `src` that are not also around `other`, outermost
/// first.
fn own_layers(src: &Document, id: NodeId, other: Option<NodeId>) -> Vec<&Node> {
    let mine = src.ancestry(id).unwrap_or_default();
    let theirs = other.and_then(|t| src.ancestry(t)).unwrap_or_default();
    let shared = mine.iter().zip(&theirs).take_while(|(a, b)| a == b).count();
    let own = mine.get(shared..mine.len().saturating_sub(1)).unwrap_or_default();
    own.iter().filter_map(|a| src.node(*a)).collect()
}

/// The clip groups and clipping layers around object `id` of `d`, innermost first.
fn clip_ancestors(d: &Document, id: NodeId) -> Vec<NodeId> {
    let mut a = d.ancestry(id).unwrap_or_default();
    a.pop();
    a.into_iter().rev().filter(|a| d.node(*a).is_some_and(Node::clips)).collect()
}

/// Whether `n` shows an image, itself or inside, that fades by an image as its opacity mask or that
/// of a group around it. The images of raster effects do when they hold ink amounts or keep spot
/// inks: they have no alpha of their own.
fn fades_by_image(n: &Node) -> bool {
    n.visible && ((masked_by_image(n) && shows_image(n)) || n.children().is_some_and(|children| children.iter().any(|c| fades_by_image(c))))
}

/// Whether `n` has an image as its opacity mask.
pub(super) fn masked_by_image(n: &Node) -> bool {
    n.extras().mask.as_ref().is_some_and(|m| !m.disabled && matches!(m.art.kind, NodeKind::Image(_)))
}

/// The fills of the clipping paths around the objects `ids` of `d`, which go behind the clipped art. Each
/// path counts once, and one that is or holds the object does not clip it. `paths` keeps the clipping paths
/// found.
fn clip_fills_around(d: &Document, ids: impl Iterator<Item = NodeId>, paths: &mut vectorcraft_doc::ClippingPathCache) -> Vec<Node> {
    let (mut seen, mut fills) = (HashSet::new(), vec![]);
    for id in ids {
        let around = d.ancestry(id).unwrap_or_default();
        for clip in clip_ancestors(d, id).into_iter().filter_map(|c| paths.get(d, c)) {
            if !around.contains(&clip) && seen.insert(clip) {
                fills.extend(d.node(clip).and_then(|n| n.clip_paint().fill));
            }
        }
    }
    fills
}

/// Whether `n` shows an image, itself or inside.
fn shows_image(n: &Node) -> bool {
    n.visible && (matches!(n.kind, NodeKind::Image(_)) || n.children().is_some_and(|children| children.iter().any(|c| shows_image(c))))
}

/// Whether `n` is a clip group or clipping layer whose clipping path has fills or strokes.
fn clip_paints(n: &Node) -> bool {
    n.clipping_path().is_some_and(|c| {
        let p = c.clip_paint();
        p.background.is_some() || p.fill.is_some() || p.stroke.is_some()
    })
}

/// The part of `shown` inside the bounds of the clipping path of clip group or clipping layer `n`;
/// all of `shown` for other art. `None` when the clipping path has no outline or an empty one, which
/// hides the art it clips.
pub(super) fn bounds_in_clip(n: &Node, shown: Rect) -> Option<Rect> {
    let Some(path) = n.clipping_path() else { return Some(shown) };
    effects::preview::clip_region_box(path).map(|region| region.intersect(shown))
}

/// The bounds of the area inside clipping path `clip`. `None` when it encloses no area, which hides the
/// art it clips. A path too complex to measure counts as one with an area.
fn clip_area_bounds(clip: &Node) -> Option<Rect> {
    let (outline, rule) = effects::clip_outline(clip)?;
    let has_area = match po::try_area(&PathData::from_bezpath(&outline), rule) {
        Ok(area) => area > 1e-6,
        Err(e) => e == po::PathOpsError::TooComplex,
    };
    has_area.then(|| craft_geom::Shape::bounding_box(&outline))
}

/// Whether no image in `n` (plain art of `src`) that [`FlattenOptions::draws_see_through_image`]
/// counts is over other art, neither over `under`, where the art below `n` paints, nor over art in
/// `n`. `shown`: the bounds of the clipping paths around `n`. Where `n` paints inside them is added
/// to `under`. `false` too for art whose paint isn't followed here and for images of neither `src`
/// nor its placed documents, which stand for effects, unless they hold pixels of their own that `o`
/// knows ([`FlattenOptions::knows_made_pixels`]).
fn images_over_paper(n: &Node, src: &Document, o: &FlattenOptions, shown: Rect, under: &mut Vec<Rect>) -> bool {
    if !n.visible || n.is_guide() {
        return true;
    }
    match &n.kind {
        NodeKind::Group { .. } | NodeKind::Layer { .. } => {
            !clip_paints(n)
                && !n.appearance.items.iter().any(effects::draws)
                && bounds_in_clip(n, shown).is_none_or(|shown| members_beside_clip(n).all(|c| images_over_paper(c, src, o, shown, under)))
        }
        NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Mesh(_) => {
            if matches!(n.kind, NodeKind::Mesh(_)) || n.appearance.items.iter().any(effects::draws) {
                under.extend(painted(n).map(|b| b.intersect(shown)));
            }
            true
        }
        NodeKind::Image(im) => {
            let Some(b) = painted(n).map(|b| b.intersect(shown)) else { return true };
            let covers = |u: &Rect| u.x1.min(b.x1) - u.x0.max(b.x0) > 1e-6 && u.y1.min(b.y1) - u.y0.max(b.y0) > 1e-6;
            let placed = im.key.starts_with(vectorcraft_doc::placed_document::RESOURCE_PREFIX);
            let known = placed || src.images.contains_key(&im.key) || o.knows_made_pixels(im);
            let clear = known && !(o.draws_see_through_image(n) && under.iter().any(covers));
            under.push(b);
            clear
        }
        _ => false,
    }
}

/// Whether the layers around object `id` of `d`, itself included when it is a layer, all print, all
/// show, and whether one is a template.
fn layer_state(d: &Document, id: NodeId) -> LayerState {
    let a = d.ancestry(id).unwrap_or_default();
    a.iter().filter_map(|a| d.node(*a)).fold((true, true, false), state_in)
}

/// Whether the layers around an object all print, all show, and whether one is a template.
pub(super) type LayerState = (bool, bool, bool);

/// The state of the layers around an object in `n`, itself included, inside layers of the given state.
pub(super) fn state_in((print, show, template): LayerState, n: &Node) -> LayerState {
    match &n.kind {
        NodeKind::Layer { printable, template: t, .. } => (print && *printable, show && n.visible, template || *t),
        _ => (print, show, template),
    }
}

/// Splits group `g` (indices of `roots` of `src`, in paint order) until the rest of it has a place that
/// keeps the look of all its objects (`fit`, [`Places::fit`]), and until no object is left in it that
/// keeps apart from one of `layered` ([`opaque_and_under`], [`in_layer_and_under`]). → the rest, the
/// objects split off, in paint order, and the object whose place the rest takes. A group that lies
/// around the place of another one (`crossed`) stays whole in the place of its topmost object.
fn split_by_place(
    src: &Document,
    roots: &[NodeId],
    mut g: Vec<usize>,
    layered: &[NodeId],
    see_through: Option<&[bool]>,
    crossed: &dyn Fn(&[usize]) -> Result<bool>,
    fit: &dyn Fn(&[usize]) -> Result<Option<Fit>>,
) -> Result<(Vec<usize>, Vec<usize>, usize)> {
    let mut under = vec![];
    loop {
        let mut place = g.last().copied().unwrap_or_default();
        let mut split = match fit(&g)? {
            Some(Fit::At(at)) => {
                place = at;
                None
            }
            Some(Fit::From(start)) if !crossed(&g)? => {
                let inside = g.split_off(start);
                Some((inside, std::mem::take(&mut g)))
            }
            Some(Fit::Apart(inside, below)) if !crossed(&g)? => Some((inside, below)),
            _ => None,
        };
        if split.is_none() && !layered.is_empty() {
            let opaque = see_through.and_then(|see_through| opaque_and_under(src, roots, &g, layered, see_through));
            split = match opaque {
                Some(opaque) if !crossed(&g)? => Some(opaque),
                _ => in_layer_and_under(src, roots, &g, layered),
            };
        }
        let Some((inside, below)) = split else { return Ok((g, under, place)) };
        if under.is_empty() {
            under = below;
        } else {
            under.extend(below);
            under.sort_unstable();
        }
        g = inside;
    }
}

/// The objects that flatten together with others, by the topmost object of their group.
struct GroupTops {
    /// The topmost objects of these groups, in paint order.
    tops: Vec<usize>,
    /// Where the objects of each group can paint, by the place of its topmost object in `tops`.
    index: Option<LayerBounds>,
    /// Whether each object is art that is edited apart from the page. Art of the page and such art never
    /// lie over each other. Empty when no object is.
    edited: Vec<bool>,
}

impl GroupTops {
    /// Those of `groups` that hold more than one object. None in an export, which puts no art back.
    fn new(groups: &[Vec<usize>], reaches: &[Option<Rect>], o: &FlattenOptions) -> Result<Self> {
        let several = groups.iter().filter(|g| o.in_layers && g.len() > 1);
        let mut together: Vec<(usize, &Vec<usize>)> = several.filter_map(|g| Some((*g.last()?, g))).collect();
        together.sort_unstable_by_key(|(top, _)| *top);
        let of_group = |(place, (_, g)): (usize, &(usize, &Vec<usize>))| g.iter().filter_map(|&i| Some((place, reaches[i]?))).collect::<Vec<_>>();
        let mut entries: Vec<(usize, Rect)> = together.iter().enumerate().flat_map(of_group).collect();
        let index = LayerBounds::build(&mut entries)?;
        Ok(Self { tops: together.into_iter().map(|(top, _)| top).collect(), index, edited: vec![] })
    }

    /// Whether parts of `g`, in paint order, that stay at their own places would lie under another
    /// group that they touch: the topmost object of that group is between two objects of `g`.
    fn crossed(&self, g: &[usize], reaches: &[Option<Rect>]) -> Result<bool> {
        let (Some(index), Some(first), Some(last)) = (&self.index, g.first(), g.last()) else { return Ok(false) };
        let (from, to) = (self.tops.partition_point(|top| top <= first), self.tops.partition_point(|top| top < last));
        if from >= to {
            return Ok(false);
        }
        let drawn_with = |top: usize| self.edited.get(self.tops[top]) == self.edited.get(*first);
        for reach in g.iter().filter_map(|&i| reaches[i]) {
            if index.first_between(from, to, reach, &drawn_with)? < to {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// How many of the `stays` images at the bottom of group `g` stay as they are, and the object whose
/// place the flat art of the others takes: `place`, or one that `fit` finds when `place` is an image that
/// stays. None stay when the others have no place in common.
fn place_after_images(g: &[usize], stays: usize, place: usize, fit: &dyn Fn(&[usize]) -> Result<Option<Fit>>) -> Result<(usize, usize)> {
    let (images, rest) = g.split_at(stays);
    if rest.is_empty() {
        return Ok((0, place));
    }
    if !images.contains(&place) {
        return Ok((stays, place));
    }
    match fit(rest)? {
        Some(Fit::At(at)) if rest.contains(&at) => Ok((stays, at)),
        _ => Ok((0, place)),
    }
}

/// For group `g` (indices of `roots` of `src`, in paint order) that holds one of `groups`, the clip
/// groups that hold the art of clipping layers and the layers that flatten with transparency of
/// their own: the objects from the topmost one down that can be drawn in its layer, and those under
/// them. The latter start at the first object in a layer that prints, shows or is a template where
/// that layer differs, or that a layer or group with opacity, a blend mode, isolation, an opacity
/// mask or effects holds without the topmost object, or the other way round. Only one of `groups`
/// and the objects under one keep apart. With ordinary art on top, those objects do so only where
/// their layers print, show or are templates differently. `None` when there is no such object.
fn in_layer_and_under(src: &Document, roots: &[NodeId], g: &[usize], groups: &[NodeId]) -> Option<(Vec<usize>, Vec<usize>)> {
    let top = roots[*g.last()?];
    let highest = g.iter().rposition(|&i| groups.contains(&roots[i]))?;
    let state = layer_state(src, top);
    let apart = |id: NodeId| layer_state(src, id) != state || ((groups.contains(&top) || groups.contains(&id)) && changed_apart(src, top, id));
    let (under, inside) = g.split_at(g[..=highest].iter().rposition(|&i| apart(roots[i]))? + 1);
    Some((inside.to_vec(), under.to_vec()))
}

/// Whether a layer or group with opacity, a blend mode, isolation, an opacity mask or effects holds
/// one of objects `a` and `b` of `src` without the other.
fn changed_apart(src: &Document, a: NodeId, b: NodeId) -> bool {
    let changes = |n: &Node| !draws_as_is(n) || masked(n) || has_effects(n);
    own_layers(src, a, Some(b)).into_iter().any(changes) || own_layers(src, b, Some(a)).into_iter().any(changes)
}

/// For group `g` (indices of `roots` of `src`, in paint order) that holds one of `groups`
/// ([`in_layer_and_under`]) with opaque objects over all of it and of the see-through art: the
/// opaque objects that stay as they are, which paint the same on their own, and the objects under
/// them. The latter start at the first opaque object in a layer that prints, shows or is a template
/// where the topmost object's differs, or that has opacity or the like where that one has none
/// ([`changed_apart`]), else at the see-through art, when some of it outside `groups` is in such a
/// layer. `None` when there is no such object.
fn opaque_and_under(src: &Document, roots: &[NodeId], g: &[usize], groups: &[NodeId], see_through: &[bool]) -> Option<(Vec<usize>, Vec<usize>)> {
    let top = roots[*g.last()?];
    let state = layer_state(src, top);
    let differs = |i: usize| layer_state(src, roots[i]) != state || changed_apart(src, top, roots[i]);
    let grouped = |i: usize| groups.contains(&roots[i]);
    if !g.iter().any(|&i| grouped(i)) {
        return None;
    }
    let (see, opaque) = g.split_at(g.iter().rposition(|&i| see_through[i] || grouped(i))? + 1);
    let under = match opaque.iter().rposition(|&i| differs(i)) {
        Some(k) => see.len() + k + 1,
        None if !opaque.is_empty() && see.iter().any(|&i| see_through[i] && !grouped(i) && differs(i)) => see.len(),
        None => return None,
    };
    let (under, inside) = g.split_at(under);
    Some((inside.to_vec(), under.to_vec()))
}

/// The outline and the fill rule of clipping path `clip`, whose lines are taken from `most_lines`.
/// `None` when it takes more or has none.
fn clip_reach(clip: &Node, most_lines: &mut usize) -> Option<(ClipReach, FillRule)> {
    let (outline, rule) = effects::clip_outline(clip)?;
    Some((ClipReach::new(&PathData::from_bezpath(&outline), most_lines)?, rule))
}

/// Whether `n` shows one accepted image across `r`, including through clips.
/// Passes the covered area to `takes` in normalized image coordinates.
fn draws_image_under(doc: &Document, n: &Node, r: Rect, takes: &dyn Fn(&ImageObject, &ImageBlob, [Point; 4]) -> bool) -> bool {
    if !n.visible || masked(n) || has_effects(n) || clip_paints(n) {
        return false;
    }
    let NodeKind::Image(im) = &n.kind else {
        let mut drawn = n.children().into_iter().flatten().filter(|c| c.visible && !c.is_clipping_path());
        let (Some(only), None) = (drawn.next(), drawn.next()) else { return false };
        let holds = |clip: &Arc<Node>| clip_reach(clip, &mut MAX_LINES.clone()).is_some_and(|(outline, rule)| outline.surrounds(r, rule));
        return n.clipping_path().is_none_or(holds) && draws_image_under(doc, only, r, takes);
    };
    if Document::color_mask_of(n).is_some() || vectorcraft_doc::overprint::is_colorized_image(n) || im.xf.determinant() == 0.0 {
        return false;
    }
    let (pixels, to_pixels) = (Rect::new(0.0, 0.0, f64::from(im.width), f64::from(im.height)), im.xf.inverse());
    let corners = rect_quad(r).map(|p| to_pixels * p);
    let units = corners.map(|p| Point::new(p.x / pixels.width(), p.y / pixels.height()));
    corners.iter().all(|p| pixels.contains(*p)) && doc.image_blob(im).is_some_and(|blob| takes(im, blob, units))
}

/// The corners of `r` in perimeter order.
fn rect_quad(r: Rect) -> [Point; 4] {
    [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(Point::from)
}

/// Whether a file that writes images with more than `above` pixels per inch at `to` has fewer pixels
/// of image `im`, which has `pixels`, at its placed size.
fn downsamples_image(im: &ImageObject, pixels: (u32, u32), (to, above): (f64, f64)) -> bool {
    let [a, b, c, d, ..] = im.xf.as_coeffs();
    let placed = [f64::from(im.width) * a.hypot(b), f64::from(im.height) * c.hypot(d)];
    let sides = [(f64::from(pixels.0), placed[0]), (f64::from(pixels.1), placed[1])].map(|(px, size)| (px, px * 72.0 / size));
    sides.iter().any(|&(_, ppi)| ppi.is_finite() && ppi > above)
        && sides.iter().any(|&(px, ppi)| ppi.is_finite() && ppi > to && (px * to / ppi).round().max(1.0) < px)
}

/// Whether a file that writes images with more than `above` pixels per inch at `to` leaves one with
/// `ppi` as it is, sharper than one beside it that it writes at `to`.
fn stays_sharper(ppi: f64, (to, above): (f64, f64)) -> bool {
    ppi > to && ppi <= above
}

/// The number of grid cells along each axis.
const COLOR_CELLS: u32 = 64;
/// The number of grid crossings per row.
const COLOR_STRIDE: usize = COLOR_CELLS as usize + 1;

/// Whether at least half the samples inside the normalized quadrilateral have color.
/// Uses the nearest samples when the quadrilateral contains none.
fn mostly_colored(cells: &[bool], area: [Point; 4]) -> bool {
    let bounds = Rect::from_points(area[0], area[2]).union(Rect::from_points(area[1], area[3]));
    let side = f64::from(COLOR_CELLS);
    let span = |a: f64, b: f64| (a * side).floor() as u32..=((b * side).ceil() as u32).min(COLOR_CELLS);
    let cols = span(bounds.x0, bounds.x1);
    let samples = span(bounds.y0, bounds.y1)
        .flat_map(|y| cols.clone().map(move |x| (Point::new(f64::from(x) / side, f64::from(y) / side), y as usize * COLOR_STRIDE + x as usize)));
    let edges = std::array::from_fn::<_, 4, _>(|i| (area[i], area[(i + 1) % 4]));
    let sign = (area[1] - area[0]).cross(area[2] - area[1]).signum();
    let inside = |p| edges.iter().all(|&(a, b)| sign * (b - a).cross(p - a) >= 0.0);
    let colored = |i| cells.get(i) == Some(&true);
    let (met, colors) = samples.clone().filter(|&(p, _)| inside(p)).fold((0, 0), |(met, colors), (_, i)| (met + 1, colors + usize::from(colored(i))));
    if met > 0 {
        return 2 * colors >= met;
    }
    let mut nearest = f64::INFINITY;
    let (mut met, mut colors) = (0, 0);
    for (p, i) in samples {
        let distance = edges.iter().map(|&(a, b)| beside(p, a, b)).fold(f64::INFINITY, f64::min);
        if distance < nearest {
            nearest = distance;
            (met, colors) = (0, 0);
        }
        if distance == nearest {
            met += 1;
            colors += usize::from(colored(i));
        }
    }
    met > 0 && 2 * colors >= met
}

/// Whether the file writes `blob` in the same colors as an image made of flat art that shows it, in a
/// document in CMYK with `cmyk`. The image has no spot plates and no profile of its own but the
/// document's CMYK profile, unless the file converts the images that carry it
/// ([`FlattenOptions::converts_profiled_images`]), or sRGB where the file has no RGB images
/// ([`FlattenOptions::separates_images`]) and the active RGB space is sRGB too. Returns row-major color
/// flags at the grid crossings for compatible images. The PDF writer can write gray RGB images with
/// black ink alone.
fn colored_cells(blob: &ImageBlob, cmyk: bool, o: &FlattenOptions) -> Option<Vec<bool>> {
    /// How far apart the channels of a cell with a color are.
    const COLORED: u8 = 4;
    if blob.is_separated() || blob.is_psd_separated() {
        return None;
    }
    let space = vectorcraft_color::cms::active();
    if blob.is_cmyk() {
        let own = |icc: Vec<u8>| {
            !o.converts_profiled_images && space.cmyk_icc_bytes().is_ok_and(|working| vectorcraft_color::cms::same_cmyk_profile(&icc, &working))
        };
        // Ink amounts are written as they are, in gray too.
        let inks = || vec![true; COLOR_STRIDE * COLOR_STRIDE];
        return (cmyk && blob.icc_of_cmyk_image().is_none_or(own)).then(inks);
    }
    if cmyk && !o.separates_images {
        return None;
    }
    let (cells, icc, _) = blob.grid_samples_rgb8_with_profile(COLOR_CELLS, COLOR_CELLS)?;
    let srgb = |icc: &[u8]| space.rgb_is_srgb() && !vectorcraft_doc::source_icc::SampleProfile::resolve(Some(icc), true).needs_conversion();
    let colored = |&[r, g, b, _]: &[u8; 4]| r.max(g).max(b) - r.min(g).min(b) >= COLORED;
    icc.is_none_or(|icc| o.separates_images && srgb(&icc)).then(|| cells.iter().map(colored).collect())
}

/// How many objects of group `g` (indices of `reaches`, in paint order) can stay as they are under the
/// flat art of the others: those up to an image that the others reach half of at most, with only
/// `opaque` ones among them. `image` tells whether an object is an image to keep under art in an area.
/// Zero when there is none.
fn images_below(g: &[usize], reaches: &[Option<Rect>], opaque: impl Fn(usize) -> bool, image: impl Fn(usize, Rect) -> bool) -> usize {
    let opaque = g.iter().take_while(|&&i| opaque(i)).count();
    // Where the objects from each one on reach.
    let mut over = vec![None; g.len() + 1];
    for (k, &i) in g.iter().enumerate().rev() {
        over[k] = craft_geom::union_opt(over[k + 1], reaches[i]);
    }
    let shows = |k: usize| {
        let (Some(shown), Some(over)) = (reaches[g[k]], over[k + 1]) else { return false };
        over.area() <= shown.area() / 2.0 && image(g[k], over)
    };
    (0..opaque).rev().find(|&k| shows(k)).map_or(0, |k| k + 1)
}

/// The art that [`flatten_group`] composites and that stays in the output under what replaces the rest.
struct Staying {
    /// How many nodes hold only such art, from the bottom up.
    nodes: usize,
    /// The objects of it that are in the groups and layers of the others ([`InContainers::staying`]).
    objects: Vec<Arc<Node>>,
    /// The fills of clipping paths behind the other objects ([`ClipFills::fills`]).
    fills: Vec<Arc<Node>>,
    /// Where the other objects can paint, when an image of them covers no more than that.
    others: Option<Rect>,
}

/// Whether flat art covers the region that shapes `sources` of `b` cover (ascending): one of them
/// `leaves` something in the output and does not stay (`kept`), or is `erasing` the fill of a clipping
/// path below it.
fn replaces(b: &Builder<'_>, (kept, leaves, erasing): (&[bool], &[bool], &[bool]), sources: &[usize]) -> bool {
    let shown = |i: usize| !(clips_count() && b.hidden(i, sources));
    let mut over_fill = false;
    sources.iter().any(|&i| {
        let replaces = !kept[i] && (leaves[i] || (erasing[i] && over_fill)) && shown(i);
        over_fill |= b.clip_fill[i] && leaves[i] && shown(i);
        replaces
    })
}

#[cfg(any(test, feature = "test-access"))]
thread_local! {
    /// Groups flattened on this thread build all of their regions ([`with_every_region`]).
    static EVERY_REGION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether groups build all of their regions, past the balance's limit too.
#[cfg(any(test, feature = "test-access"))]
fn every_region() -> bool {
    EVERY_REGION.with(std::cell::Cell::get)
}

#[cfg(not(any(test, feature = "test-access")))]
fn every_region() -> bool {
    false
}

/// `f` with every group it flattens building all of its regions, past the balance's limit too.
#[cfg(any(test, feature = "test-access"))]
pub fn with_every_region<T>(f: impl FnOnce() -> T) -> T {
    EVERY_REGION.with(|e| e.set(true));
    let out = f();
    EVERY_REGION.with(|e| e.set(false));
    out
}

#[cfg(any(test, feature = "test-access"))]
thread_local! {
    /// Groups flattened on this thread rasterize art where its clip group or clipping layer hides
    /// it too ([`with_clips_ignored`]).
    static CLIPS_IGNORED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a region outside the clipping path of a clip group or clipping layer leaves out the
/// art it hides there.
#[cfg(any(test, feature = "test-access"))]
pub(super) fn clips_count() -> bool {
    !CLIPS_IGNORED.with(std::cell::Cell::get)
}

#[cfg(not(any(test, feature = "test-access")))]
pub(super) fn clips_count() -> bool {
    true
}

/// `f` with every group it flattens rasterizing art where its clip group or clipping layer hides
/// it too.
#[cfg(any(test, feature = "test-access"))]
pub fn with_clips_ignored<T>(f: impl FnOnce() -> T) -> T {
    CLIPS_IGNORED.with(|e| e.set(true));
    let out = f();
    CLIPS_IGNORED.with(|e| e.set(false));
    out
}

/// Whether painting the region that `sources` cover with `paint` changes more than its objects: its
/// art shows transparency or blending, a knockout erases some of it, or `paint` loses a spot ink of the
/// fills that show.
fn changes_look(b: &Builder<'_>, elems: &[Elem], sources: &[usize], paint: &Paint) -> bool {
    b.shown_fills(elems, sources).is_none_or(|fills| fills.blended || fills.erased || fills.spots > usize::from(b.is_spot(paint)))
}

/// What a region becomes.
enum Filled {
    /// A region of this paint.
    Paint(RegionFill),
    /// A region of this paint, in process colors though a kept spot ink paints it.
    Mixed(RegionFill),
    /// Nothing paints it.
    Nothing,
    /// It is rasterized.
    Complex,
}

/// Whether shape `i` of `b` counts in the region covered by `sources`: art outside the clipping path
/// of its clip group draws nothing there. The compositor leaves out clipped solid fills itself.
fn shown_in(b: &Builder<'_>, i: usize, sources: &[usize]) -> bool {
    b.kinds[i] == Kind::Vector || !(clips_count() && b.hidden(i, sources))
}

/// What the region `path` of the art `elems` of `b`, covered by `sources`, becomes. `leaves`: per
/// shape, whether its art leaves something in the output.
fn region_filled(b: &Builder<'_>, elems: &[Elem], leaves: &[bool], sources: &[usize], path: &PathData, o: &FlattenOptions) -> Filled {
    let unflat: Vec<usize> = sources.iter().copied().filter(|&i| b.kinds[i] != Kind::Vector && shown_in(b, i, sources)).collect();
    match unflat.as_slice() {
        [] => region_fill(elems, sources, b.spots.as_ref(), o, b.cmyk),
        // Only art without opacity is there, beside art that its clip group hides.
        _ if !sources.iter().any(|&i| leaves[i] && !(clips_count() && b.hidden(i, sources))) => Filled::Nothing,
        // The one gradient there composites with constant art: its colors make a gradient.
        [i] if smooth_region(elems, sources) => {
            b.ramps[*i].as_deref().map_or(Filled::Complex, |g| ramp_fill(elems, sources, path, g, b.spots.as_ref(), o, b.cmyk))
        }
        _ => Filled::Complex,
    }
}

/// What the region `c` composites.
struct Composited {
    /// In a CMYK document, its inks.
    inks: Option<[f32; 4]>,
    /// The composited pixel, in display RGB.
    px: Px,
    /// In a CMYK document, the composited K plane ([`Fill::planes`]).
    k: Option<f32>,
    /// Whether the art paints the region.
    painted: bool,
}

/// What the region `c` composites (CMYK in a `cmyk` document). With Preserve Alpha it stays over
/// nothing, else it goes over white.
fn region_color<'a>(c: &mut Composer<'a>, elems: &'a [Elem], o: &FlattenOptions, cmyk: bool) -> Composited {
    c.plane = 0;
    let alone = c.eval(elems, CLEAR);
    let px = on_page(alone, o);
    let rgb = [px[0], px[1], px[2]];
    // The K plane composites the same way.
    let k = cmyk.then(|| {
        c.plane = 1;
        on_page(c.eval(elems, CLEAR), o)[0]
    });
    Composited { inks: k.map(|k| planes_cmyk(rgb, k)), px, k, painted: alone[3] >= 0.5 / 255.0 }
}

/// The art's pixel `p` over white, or as it is with Preserve Alpha. The white goes under the
/// finished art, as under the renderer's: blend modes read only the art.
fn on_page(p: Px, o: &FlattenOptions) -> Px {
    if o.preserve_alpha { p } else { composite(BlendMode::Normal, WHITE, p) }
}

/// Less ink than this rounds to none.
const NO_INK: f32 = 0.5 / 255.0;

/// What a region whose spot inks are kept prints.
struct Printed {
    /// Its process inks without the spot inks: C, M, Y and K in a CMYK document, else how much
    /// display R, G and B they take from white, and 0.
    process: [f32; 4],
    /// Per spot ink there, its place in [`SpotInks::names`] and its amount: the inks of its art, then
    /// the plates that only its Registration prints on ([`RegionSpots::others`]).
    spots: Vec<(usize, f32)>,
    /// How much Registration it prints, on every plate.
    registration: f32,
    /// The most that it prints of any ink without that Registration.
    beside: f32,
}

impl Printed {
    /// What the region `c` composites on the plates of `spots`, each plate by itself as
    /// [`region_color`] composites the colors.
    fn of<'a>(c: &mut Composer<'a>, elems: &'a [Elem], spots: &RegionSpots, o: &FlattenOptions, cmyk: bool) -> Self {
        let mut plane = |plane: usize| {
            c.plane = plane;
            let [x, y, z, _] = on_page(c.eval(elems, CLEAR), o);
            [x, y, z]
        };
        let color = plane(PROCESS_PLANE);
        let k = if cmyk { plane(PROCESS_PLANE + 1)[0] } else { 1.0 };
        let mut ink = |at: usize| (1.0 - plane(at)[0]).clamp(0.0, 1.0);
        let (registration, beside) = if spots.registration { (ink(REGISTRATION_PLANE), ink(BESIDE_PLANE)) } else { (0.0, 1.0) };
        let own = spots.inks.iter().map(|&spot| (spot, ink(SPOT_PLANE + spot)));
        let spots = own.chain(spots.others.iter().map(|&spot| (spot, registration))).collect();
        Printed { process: planes_cmyk(color, k), spots, registration, beside }
    }

    /// Whether it prints Registration and no other ink.
    fn is_registration(&self) -> bool {
        self.registration >= NO_INK && self.beside < NO_INK
    }
}

/// The spot tint `amount` of swatch `name`, whose ink is `ink`.
fn spot_tint(name: &str, ink: Color, amount: f32) -> Paint {
    Paint::Solid { color: ink.tinted(amount), swatch: Some(name.to_owned()), tint: amount }
}

/// A stop at `offset` that prints `amount` of the ink of swatch `name` over the process inks
/// `process`, and shows `color`.
fn mixed_stop(offset: f32, name: &str, amount: f32, process: [f32; 4], color: Color) -> GradientStop {
    GradientStop { swatch: Some(name.to_owned()), tint: amount, plates: Some(process), ..GradientStop::new(offset, color) }
}

/// The display color `rgb` of flat art as `o` writes it: gray ink on a plate, else working RGB.
fn flat_color(rgb: [f32; 3], o: &FlattenOptions) -> Color {
    if o.plate { Color::from_display_rgb_in(rgb, vectorcraft_color::cms::Model::Gray) } else { Color::from_display_rgb(rgb) }
}

/// The flat color of a region covered by `sources` (CMYK in a `cmyk` document), with the kept
/// `spots`.
fn region_fill(elems: &[Elem], sources: &[usize], spots: Option<&SpotInks>, o: &FlattenOptions, cmyk: bool) -> Filled {
    let mut c = Composer::new(sources);
    let got = region_color(&mut c, elems, o, cmyk);
    if c.unsampled {
        return Filled::Complex;
    }
    if !got.painted {
        return Filled::Nothing;
    }
    flat_fill(&mut c, elems, &got, spots, o, cmyk)
}

/// The paint of a region of one color, `got`, which `c` composited: the paint on top where it shows
/// as it is, a tint of Registration where that prints alone, a tint of the one spot ink that prints
/// there, with the process inks it mixes with in a CMYK document, or the color in process inks. The
/// gradient caller handles its own overprint.
fn flat_fill<'a>(c: &mut Composer<'a>, elems: &'a [Elem], got: &Composited, spots: Option<&SpotInks>, o: &FlattenOptions, cmyk: bool) -> Filled {
    let px = got.px;
    let rgb = [px[0], px[1], px[2]];
    let fill = |paint, overprint| RegionFill { paint, alpha: px[3], overprint, line: 0, wraps: false, changes: false, whole: false, mesh_inks: None };
    let used = spots.and_then(|spots| Some((spots, RegionSpots::of(elems, c.sources, spots)?)));
    let printed = used.as_ref().filter(|(_, used)| used.by_plate).map(|(_, used)| Printed::of(c, elems, used, o, cmyk));
    // A paint showing as it is keeps its colour (spot, process, swatch) and overprint.
    let near = |a: &[f32], b: &[f32]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3);
    let same = |f: &Fill| {
        px[3] >= 1.0 - 1e-4
            && near(&f.planes[0], &rgb)
            && got.k.is_none_or(|k| near(&f.planes[1][..1], &[k]))
            && printed.as_ref().is_none_or(|p| {
                near(&f.solid_process(cmyk), &p.process)
                    && near(&[f.solid_registration()], &[p.registration])
                    && p.spots.iter().all(|&(ink, amount)| near(&[f.solid_tint(ink)], &[amount]))
            })
    };
    // A piece of a gradient mesh keeps the inks it mixes where each plate shows that they print. Those
    // of a placed file have names of its own there, which only paints are linked by afterward.
    let mesh_inks = c
        .top
        .and_then(|f| f.mesh_inks.as_ref())
        .filter(|_| used.is_some())
        .map(|inks| printed.is_some() && !used.as_ref().is_some_and(|(spots, _)| inks.links(|name| spots.placed.contains_key(name))));
    if let Some(f) = c.top
        && matches!(f.paint, Paint::Solid { .. })
        && mesh_inks.unwrap_or(o.preserve_overprints)
        && same(f)
    {
        let mesh_inks = f.mesh_inks.clone().filter(|_| mesh_inks.is_some());
        return Filled::Paint(RegionFill { mesh_inks, ..fill(f.paint.clone(), o.preserve_overprints && f.overprint) });
    }
    let color = got.inks.map_or_else(|| flat_color(rgb, o), |[c, m, y, k]| Color::cmyk(c, m, y, k));
    let process = fill(Paint::solid(color), false);
    let Some((spots, used)) = used else { return Filled::Paint(process) };
    let Some(printed) = printed else {
        return if used.has_plates() || (spots.conflicting_plates && used.registration) { Filled::Mixed(process) } else { Filled::Paint(process) };
    };
    if printed.is_registration() {
        return Filled::Paint(fill(Paint::Solid { color, swatch: Some(REGISTRATION.to_owned()), tint: printed.registration }, false));
    }
    let kept = |fill| if spots.conflicting_plates && printed.registration >= NO_INK { Filled::Mixed(fill) } else { Filled::Paint(fill) };
    let Printed { process: under, spots: amounts, .. } = printed;
    let mut inked = amounts.iter().copied().filter(|(_, amount)| *amount >= NO_INK);
    let Some((ink, amount)) = inked.next() else { return kept(process) };
    if inked.next().is_some() {
        // Whether `f` prints a spot ink and the region shows all of it: a see-through object prints less.
        let whole = |f: &Fill| {
            let mut own = amounts.iter().map(|&(ink, amount)| (f.solid_tint(ink), amount)).filter(|(tint, _)| *tint >= NO_INK).peekable();
            own.peek().is_some() && own.all(|(tint, amount)| near(&[tint], &[amount]))
        };
        return match c.top {
            // Only an image can hold more than one spot ink.
            _ if spots.images => Filled::Complex,
            // An overprinting spot paint stays in its own ink where the inks can't print together. Over
            // Registration it would leave that off every other plate, the process plates included.
            Some(f) if f.keeps_its_ink() && whole(f) && printed.registration < NO_INK => Filled::Paint(fill(f.paint.clone(), f.overprint)),
            _ => Filled::Mixed(process),
        };
    }
    let name = &spots.names[ink];
    let Some(solid) = spots.color(name) else { return Filled::Mixed(process) };
    if under.iter().all(|v| *v < NO_INK) {
        return kept(fill(spot_tint(name, solid, amount), false));
    }
    if !cmyk || o.process_mixes {
        return Filled::Mixed(process);
    }
    // Only a gradient's stop prints process inks with a spot ink.
    let stops = [0.0, 1.0].map(|at| mixed_stop(at, name, amount, under, color)).to_vec();
    let paint = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
    kept(fill(Paint::Gradient(Box::new(paint)), false))
}

/// Most stops a region's gradient ([`ramp_fill`]) gets.
const RAMP_STOPS: usize = 256;

/// How far (in 0..1, per color channel and alpha) a region's gradient may stray from the colors
/// the art composites.
const RAMP_TOLERANCE: f32 = 1.0 / 255.0;

/// Halvings of a span between two stops of a region's gradient, at most.
const RAMP_DEPTH: u32 = 12;

/// A color of a region's gradient: its channels (display R, G, B and 0, or C, M, Y and K), then
/// with kept spot inks those of the process inks alone, the amount of its art's spot inks
/// ([`INK_AMOUNT`]) and that of Registration ([`REGISTRATION_AMOUNT`]), and its alpha.
type RampColor = [f32; 11];

/// The place of the amount of spot ink in a [`RampColor`].
const INK_AMOUNT: usize = 8;

/// The place of the amount of Registration in a [`RampColor`].
const REGISTRATION_AMOUNT: usize = 9;

/// The most that a region's gradient prints of its inks.
#[derive(Default)]
struct MostInk {
    /// Each spot ink's, in the order of [`Printed::spots`].
    spots: Vec<f32>,
    /// Registration's.
    registration: f32,
    /// That of any ink without Registration.
    beside: f32,
}

impl MostInk {
    /// Counts what `printed` prints where the gradient's alpha is `alpha`.
    fn add(&mut self, printed: &Printed, alpha: f32) {
        for (most, (_, amount)) in self.spots.iter_mut().zip(&printed.spots) {
            *most = most.max(amount * alpha);
        }
        self.registration = self.registration.max(printed.registration * alpha);
        self.beside = self.beside.max(printed.beside * alpha);
    }
}

/// The swatch that the stops of a region's gradient link to.
enum StopInk<'a> {
    /// None: they are in process inks.
    Process,
    /// None, though a spot ink prints there.
    Lost,
    /// Only an image can hold the spot inks.
    Image,
    Registration,
    /// The one spot ink that prints there, by its swatch and color, and the place of its amount in a
    /// [`RampColor`].
    Tint(&'a str, Color, usize),
    /// The same of an ink that process inks print with.
    Mixed(&'a str, usize),
}

impl<'a> StopInk<'a> {
    /// The swatch for a gradient that prints `most` of the inks of `used`, `alone` without process ink.
    fn of(spots: &'a SpotInks<'_>, used: &RegionSpots, most: &MostInk, alone: bool, mixes: bool) -> Self {
        if !used.by_plate {
            return if used.has_plates() { StopInk::Lost } else { StopInk::Process };
        }
        if most.registration >= NO_INK && most.beside < NO_INK {
            return StopInk::Registration;
        }
        let own = used.inks.iter().map(|ink| (*ink, INK_AMOUNT));
        let inks = own.chain(used.others.iter().map(|ink| (*ink, REGISTRATION_AMOUNT)));
        let mut inked = inks.zip(&most.spots).filter(|(_, most)| **most >= NO_INK).map(|(ink, _)| ink);
        match (inked.next(), inked.next()) {
            (None, _) => StopInk::Process,
            (Some((ink, amount)), None) if alone || mixes => {
                let name = &spots.names[ink];
                match spots.color(name) {
                    Some(color) if alone => StopInk::Tint(name, color, amount),
                    Some(_) => StopInk::Mixed(name, amount),
                    None => StopInk::Lost,
                }
            }
            (Some(_), Some(_)) if spots.images => StopInk::Image,
            _ => StopInk::Lost,
        }
    }

    /// The stop at `offset` for color `c`, which shows as `color`.
    fn stop(&self, offset: f32, c: &RampColor, color: Color) -> GradientStop {
        match self {
            StopInk::Registration => {
                GradientStop { swatch: Some(REGISTRATION.to_owned()), tint: c[REGISTRATION_AMOUNT], ..GradientStop::new(offset, color) }
            }
            StopInk::Tint(name, solid, amount) => {
                GradientStop { swatch: Some((*name).to_owned()), tint: c[*amount], ..GradientStop::new(offset, solid.tinted(c[*amount])) }
            }
            StopInk::Mixed(name, amount) => mixed_stop(offset, name, c[*amount], [c[4], c[5], c[6], c[7]], color),
            StopInk::Process | StopInk::Lost | StopInk::Image => GradientStop::new(offset, color),
        }
    }
}

/// The region covered by `sources` where `g` (placed in the document) is the only art without a
/// flat color: `g`'s geometry with stops of the colors the art composites at each place along
/// it (CMYK in a `cmyk` document), where the colors between those stops stay within
/// [`RAMP_TOLERANCE`] of the art's with at most [`RAMP_STOPS`] stops. Rasterized where they don't.
/// Where one of the kept `spots` prints, the stops are its tints, with the process inks it mixes
/// with in a CMYK document. Where Registration prints alone, they are its tints.
fn ramp_fill(
    elems: &[Elem],
    sources: &[usize],
    path: &PathData,
    placed: &PlacedRamp,
    spots: Option<&SpotInks>,
    o: &FlattenOptions,
    cmyk: bool,
) -> Filled {
    let g = &placed.paint;
    let Some(places) = &placed.places else { return Filled::Complex };
    let used = spots.and_then(|spots| Some((spots, RegionSpots::of(elems, sources, spots)?)));
    let plates = used.as_ref().map_or(0, |(_, used)| used.inks.len() + used.others.len());
    let mut most = MostInk { spots: vec![0.0; plates], ..Default::default() };
    let mut failed = false;
    let mut painted = false;
    let mut first_sample = None;
    let mut first_inks: Option<Vec<(usize, f32)>> = None;
    let mut constant = true;
    let mut overprint = o.preserve_overprints;
    let mut at = |t: f32| -> RampColor {
        let mut c = Composer::new(sources);
        c.along = Some(t);
        let got = region_color(&mut c, elems, o, cmyk);
        failed |= c.unsampled;
        painted |= got.painted;
        // Keep overprint only while every sampled color and alpha still equals the top
        // source gradient. Composed colors already include the paint underneath them.
        overprint &= c.top.is_some_and(|f| f.overprint && f.unchanged_at(t, &got.px, got.k));
        let alpha = got.px[3].min(1.0);
        let mut sample: RampColor = [0.0; 11];
        sample[..4].copy_from_slice(&got.inks.unwrap_or([got.px[0], got.px[1], got.px[2], 0.0]));
        if let Some((_, used)) = used.as_ref().filter(|(_, used)| used.by_plate) {
            let printed = Printed::of(&mut c, elems, used, o, cmyk);
            sample[4..8].copy_from_slice(&printed.process);
            sample[INK_AMOUNT] = printed.spots.iter().take(used.inks.len()).map(|(_, amount)| amount).sum();
            sample[REGISTRATION_AMOUNT] = printed.registration;
            most.add(&printed, alpha);
            // Inks of one color can trade places under a color and a sum that stay the same.
            let first = first_inks.get_or_insert_with(|| printed.spots.clone());
            constant &= first.iter().zip(&printed.spots).all(|((_, a), (_, b))| (a - b).abs() <= RAMP_TOLERANCE);
        }
        sample[10] = alpha;
        constant &= near_ramp(first_sample.get_or_insert(sample), &sample);
        sample
    };
    // The places of its expanded stops (as the renderer mixes them) split the gradient into spans
    // the colors change smoothly over; at a place two stops share, the color jumps, so each span
    // starts just past its first place. A place that is not a number leaves the region rasterized.
    // Before the first place the gradient shows its first stop, which stops sharing place 0 hide
    // from the first span.
    let mut stops: Vec<(f32, RampColor)> = vec![(0.0, at(0.0))];
    for w in places.windows(2) {
        let (t0, t1) = (w[0], w[1]);
        let first = at(t0 + (t1 - t0) * 1e-5);
        let last = at(t1);
        if !append_span(&mut at, (t0, first), (t1, last), &mut stops) {
            return Filled::Complex;
        }
    }
    // Smooth output formats pad with the first and last nonzero spans. A different outer
    // hard-stop color cannot be represented by that padding, so keep this region rasterized.
    if !near_ramp(&at(0.0), &at(1e-5 * places[1])) || !near_ramp(&at(2.0), &at(1.0)) {
        return Filled::Complex;
    }
    // Past the last place it shows its last stop, which stops sharing place 1 hide from the last
    // span.
    let after = at(2.0);
    if stops.last().is_none_or(|(_, c)| !near_ramp(c, &after)) {
        stops.push((1.0, after));
    }
    if stops.len() > RAMP_STOPS || failed {
        return Filled::Complex;
    }
    if !painted || stops.iter().all(|(_, c)| c[10] < NO_INK) {
        return Filled::Nothing;
    }
    // Art over the gradient that hides it leaves one color.
    if constant {
        let mut c = Composer::new(sources);
        c.along = Some(0.0);
        let got = region_color(&mut c, elems, o, cmyk);
        return match flat_fill(&mut c, elems, &got, spots, o, cmyk) {
            Filled::Paint(f) => Filled::Paint(RegionFill { overprint: f.overprint || overprint, ..f }),
            Filled::Mixed(f) => Filled::Mixed(RegionFill { overprint: f.overprint || overprint, ..f }),
            other => other,
        };
    }
    let alone = stops.iter().all(|(_, c)| c[4..8].iter().all(|v| *v * c[10] < NO_INK));
    let mixes = cmyk && !o.process_mixes;
    let ink = used.as_ref().map_or(StopInk::Process, |(spots, used)| StopInk::of(spots, used, &most, alone, mixes));
    if matches!(ink, StopInk::Image) {
        return Filled::Complex;
    }
    let missed_registration =
        used.as_ref().is_some_and(|(spots, used)| spots.conflicting_plates && used.registration && (!used.by_plate || most.registration >= NO_INK));
    let mixed = matches!(ink, StopInk::Lost) || (missed_registration && !matches!(ink, StopInk::Registration));
    let color = |[a, b, c, d, ..]: RampColor| if cmyk { Color::cmyk(a, b, c, d) } else { flat_color([a, b, c], o) };
    let stop = |(t, c): (f32, RampColor)| GradientStop { opacity: c[10], ..ink.stop(t, &c, color(c)) };
    let stops = stops.into_iter().map(stop).collect();
    let gradient = Gradient { stops, spread: g.gradient.spread, repeats: g.gradient.repeats, ..Gradient::new(g.gradient.kind, vec![]) };
    let paint = GradientPaint { geom: g.geom, angle: g.angle, shape: g.shape, ..GradientPaint::new(gradient) };
    if paint.gradient.is_spread() && !path.bounds().is_some_and(|b| spread_fits(&paint, b)) {
        return Filled::Complex;
    }
    let paint = Paint::Gradient(Box::new(paint));
    let fill = RegionFill { paint, alpha: 1.0, overprint, line: 0, wraps: false, changes: false, whole: false, mesh_inks: None };
    if mixed { Filled::Mixed(fill) } else { Filled::Paint(fill) }
}

/// Whether a file can hold gradient `paint` over `bounds`. Writers unroll spread gradients over the
/// region bounds. Refuse both truncated runs and stop-budget reduction: either would change a fit
/// already accepted at our tolerance.
pub(super) fn spread_fits(paint: &vectorcraft_color::GradientPaint, bounds: Rect) -> bool {
    !paint.gradient.is_spread()
        || paint
            .gradient
            .padded_over(&paint.resolve(bounds), bounds)
            .is_some_and(|padded| !padded.capped && padded.gradient.stops.len() >= paint.gradient.stops.len() * padded.runs)
}

/// Fit the span using the endpoint retained in the output, retrying the source jump if needed.
fn append_span<const N: usize>(
    at: &mut impl FnMut(f32) -> [f32; N],
    (t0, first): (f32, [f32; N]),
    (t1, last): (f32, [f32; N]),
    stops: &mut Vec<(f32, [f32; N])>,
) -> bool {
    let retained = stops.last().filter(|(t, c)| *t == t0 && near_ramp(c, &first)).map(|(_, c)| *c);
    let start = retained.unwrap_or_else(|| {
        stops.push((t0, first));
        first
    });
    let checkpoint = stops.len();
    if !split(at, (t0, start), (t1, last), 0, stops) {
        // A retained endpoint must pass the check used for the emitted span. If it cannot,
        // keep the source jump and retry without the failed fit's intermediate stops.
        stops.truncate(checkpoint);
        if retained.is_none() || start == first {
            return false;
        }
        stops.push((t0, first));
        if !split(at, (t0, first), (t1, last), 0, stops) {
            return false;
        }
    }
    stops.push((t1, last));
    // Exact constant spans need only their outer boundaries, regardless of source stop count.
    while stops.len() >= 3 {
        let n = stops.len();
        if stops[n - 3].1 != last || stops[n - 2].1 != last {
            break;
        }
        stops.remove(n - 2);
    }
    stops.len() <= RAMP_STOPS
}

/// Whether colors `a` and `b` of a region's gradient (their channels, then their alpha) look and
/// print alike: their alphas, and their channels as much as each shows (times its alpha), within
/// [`RAMP_TOLERANCE`].
fn near_ramp<const N: usize>(a: &[f32; N], b: &[f32; N]) -> bool {
    let (alpha, other) = (a[N - 1], b[N - 1]);
    (alpha - other).abs() <= RAMP_TOLERANCE && a.iter().zip(b).take(N - 1).all(|(a, b)| (a * alpha - b * other).abs() <= RAMP_TOLERANCE)
}

/// Adds to `stops` (in order) the stops between `(t0, c0)` and `(t1, c1)` that keep the colors
/// in between, which `at` gives, within [`RAMP_TOLERANCE`] of the straight mix of the two: none
/// when the mix is close enough, else the halfway stop and those on either side of it. `false`
/// when [`RAMP_DEPTH`] halvings or [`RAMP_STOPS`] stops don't get close enough.
fn split<const N: usize>(
    at: &mut impl FnMut(f32) -> [f32; N],
    (t0, c0): (f32, [f32; N]),
    (t1, c1): (f32, [f32; N]),
    depth: u32,
    stops: &mut Vec<(f32, [f32; N])>,
) -> bool {
    // Mixed as the renderer mixes a gradient's stops: color and alpha each on its own.
    let mix = |u: f32| -> [f32; N] { std::array::from_fn(|i| c0[i] + (c1[i] - c0[i]) * u) };
    let off = |u: f32, c: &[f32; N]| !near_ramp(&mix(u), c);
    let half = at((t0 + t1) / 2.0);
    if !off(0.5, &half) && !off(0.25, &at(t0 + (t1 - t0) * 0.25)) && !off(0.75, &at(t0 + (t1 - t0) * 0.75)) {
        return true;
    }
    if depth >= RAMP_DEPTH || stops.len() >= RAMP_STOPS {
        return false;
    }
    let m = ((t0 + t1) / 2.0, half);
    split(at, (t0, c0), m, depth + 1, stops) && {
        stops.push(m);
        split(at, m, (t1, c1), depth + 1, stops)
    }
}

/// `art` rendered over `rect` at `ppi`: over white with the white the art doesn't cover taken out
/// again, or over nothing with Preserve Alpha. The image and its clip reach a pixel further, except that
/// the outline of the painted pixels can clip art with many contours ([`Raster::painted`]). The pixels on the edges it shares with the regions over it lose the paper that shows between the
/// objects that meet there ([`SharedPixels::mend`](super::underlap::SharedPixels::mend)). An opaque image in a CMYK document holds the art's ink
/// amounts (a CMYK TIFF), so its CMYK colours keep their numbers (#2160). So does one
/// of [`FlattenOptions::ink_images`], clipped to the pixels the art covers; other images are PNGs.
/// Fails on cancellation, when the image can't be encoded, or when live objects and effects make more
/// of the art than [`RASTER_ART`]. The image holds the Rasterize band
/// fallbacks drawn while it was made ([`vectorcraft_render::give_band_fallbacks`]).
pub fn render_raster(doc: &Document, art: &[Node], rect: Rect, ppi: f64, around: Option<Around>, o: &FlattenOptions) -> Result<Raster> {
    let around = around.unwrap_or_default();
    if !vectorcraft_render::tracks_band_fallback_images() {
        return draw_raster(doc, art, rect, ppi, around, o);
    }
    let (given, before) = (vectorcraft_render::band_fallbacks_given(), vectorcraft_render::rasterize_band_fallbacks());
    let raster = draw_raster(doc, art, rect, ppi, around, o)?;
    let drawn = vectorcraft_render::rasterize_band_fallbacks().wrapping_sub(before);
    if drawn > 0 {
        let inside = vectorcraft_render::band_fallbacks_given().wrapping_sub(given);
        vectorcraft_render::give_band_fallbacks(drawn.wrapping_sub(inside), [&raster.blob.bytes]);
    }
    Ok(raster)
}

/// [`render_raster`] without noting its Rasterize band fallbacks.
fn draw_raster(doc: &Document, art: &[Node], rect: Rect, ppi: f64, around: Around, o: &FlattenOptions) -> Result<Raster> {
    let (clip, gapped) = (around.clip.clone(), around.gapped);
    let dense_anchors = clip.as_ref().filter(|c| around.outlines_art && c.subpaths.len() > MAX_GROWN_CONTOURS).map(PathData::anchor_count);
    let left_out = vectorcraft_render::made_art_left_out();
    let (mut raster, coverage_bands) = draw_image(doc, art, rect, ppi, around, o)?;
    // The painted pixels of all the art lie in its outline, so the simpler of the two clips the image. Parts
    // smaller than a pixel that run in opposite directions can cancel out, and then the art paints no pixel.
    let replaces_clip = |painted: &PathData| dense_anchors.is_some_and(|anchors| (1..=anchors).contains(&painted.anchor_count()));
    if gapped {
        raster.painted = painted_pixels(doc, art, rect, ppi, coverage_bands, OUTLINE_CORNERS, o)?;
    } else if let Some(anchors) = dense_anchors
        && raster.painted.is_none()
    {
        raster.painted = painted_pixels(doc, art, rect, ppi, coverage_bands, OUTLINE_CORNERS.min(anchors), o)?.filter(replaces_clip);
    }
    // Checked after the pixels are traced, which draws the art again.
    if vectorcraft_render::made_art_left_out() != left_out {
        return Err(EngineError::Other(TOO_MANY_LIVE_OBJECTS.into()));
    }
    if !raster.painted.as_ref().is_some_and(replaces_clip) {
        raster.clip = clip.map(|c| grown_clip(c, 1.0 / raster_scale(rect, ppi), po::Join::Miter));
        vectorcraft_doc::cancel::check()?;
    }
    Ok(raster)
}

/// The most contours that the outline of all the art in an image can have to clip the image. With more,
/// such as the faces of a 3D object, the outline of the painted pixels clips it in place of that one unless
/// it has more anchors.
const MAX_GROWN_CONTOURS: usize = 1 << 11;

/// The area an image of `rect` covers at `scale` pixels per point: a pixel further on each side, in
/// whole pixels.
fn raster_region(rect: Rect, scale: f64) -> Rect {
    let px = 1.0 / scale;
    let rect = rect.inflate(px, px);
    Rect::new(rect.x0, rect.y0, rect.x0 + (rect.width() * scale).ceil().max(1.0) / scale, rect.y0 + (rect.height() * scale).ceil().max(1.0) / scale)
}

/// The bounds of the pixels that the art can paint in `r`, within what the image is clipped to: all
/// but the clear pixel that [`raster_region`] adds on each side.
fn raster_bounds(r: &Raster) -> Rect {
    let pixels = Rect::new(1.0, 1.0, f64::from(r.width.saturating_sub(1)), f64::from(r.height.saturating_sub(1)));
    let image = r.xf.transform_rect_bbox(pixels);
    [&r.painted, &r.clip].into_iter().flatten().filter_map(PathData::bounds).fold(image, |b, clip| b.intersect(clip))
}

/// Traces the outline of the pixels `art` paints in its image of `rect` at `ppi` ([`painted_outline`]).
/// Returns `None` when the outline has more than `corner_limit` corners. `coverage_bands` is how
/// [`draw_image`] drew that image. Fails on cancellation.
fn painted_pixels(
    doc: &Document,
    art: &[Node],
    rect: Rect,
    ppi: f64,
    coverage_bands: bool,
    corner_limit: usize,
    o: &FlattenOptions,
) -> Result<Option<PathData>> {
    let scale = raster_scale(rect, ppi);
    let region = raster_region(rect, scale);
    let tmp = isolated_doc(doc, art.to_vec());
    let opts = vectorcraft_render::RenderOptions { background: None, coverage_bands, ..undecoded_options(o) };
    let img = vectorcraft_render::Renderer::for_pictures().render_region_with(&tmp, region, scale, &opts);
    vectorcraft_doc::cancel::check()?;
    let width = img.width as usize;
    let mask: Vec<bool> = img.pixels.as_chunks::<4>().0.iter().map(|p| p[3] > 0).collect();
    drop(img);
    let outline = painted_outline(&mask, width, region.origin(), 1.0 / scale, corner_limit);
    vectorcraft_doc::cancel::check()?;
    Ok(outline)
}

/// The art of an image as its spot plates are made from it.
struct Inked<'a> {
    doc: Cow<'a, Document>,
    /// The art of `doc` in one group. Its placed documents are replaced by the art of their files when a
    /// spot ink could not have a plate otherwise.
    art: Node,
    spots: FlattenedSpots,
    /// The Registration that misses a plate ([`FlattenedSpots::for_plates`]).
    missed_registration: FlattenedSpots,
}

impl<'a> Inked<'a> {
    /// The art `art` of `doc` for its image of `region`, drawn at `scale` pixels per point and clipped to
    /// `clip`.
    fn of(doc: &'a Document, art: &[Node], o: &FlattenOptions, (region, clip): (Rect, Option<&PathData>), scale: f64) -> Self {
        let overprints = o.composited_overprints(doc);
        let holds_plates = !o.process_images && (o.makes_ink_images(doc) || o.no_transparency.is_some());
        let mut printing = |d: &Document, art: &Node, spots: &mut spots::Spots, most: usize| {
            spots.overprints = overprints.clone();
            if !holds_plates {
                // An image without plates only notes whether an ink prints in it, as [`prints_spots`] tells.
                return printed_inks(d, art, spots, (region, clip), (scale.min(2.0), true), 1).ok();
            }
            // The image is clipped a pixel further out.
            let clip = clip.map(|c| grown_clip(c.clone(), 1.0 / scale, po::Join::Miter));
            printed_inks(d, art, spots, (region, clip.as_ref()), (scale, false), most).ok()
        };
        let art = Node::group(NodeId(0), art.iter().cloned().map(Arc::new).collect());
        let mut inked = Self { doc: Cow::Borrowed(doc), art, spots: FlattenedSpots::None, missed_registration: FlattenedSpots::None };
        if !o.keeps_spots() {
            return inked;
        }
        inked.find(o, &mut printing);
        let mixed = |inked: &Self| [&inked.spots, &inked.missed_registration].into_iter().any(|spots| matches!(spots, FlattenedSpots::Mixed));
        // A plate can't recolor what a placed document shows.
        if mixed(&inked)
            && let Some((opened, art)) = spots::opened::with_placed_art(doc, &inked.art)
        {
            (inked.doc, inked.art) = (Cow::Owned(opened), art);
            inked.find(o, &mut printing);
        }
        inked
    }

    fn find(&mut self, o: &FlattenOptions, printing: &mut spots::PrintingInks<'_>) {
        (self.spots, self.missed_registration) = FlattenedSpots::where_printing(&self.doc, &self.art, &o.converted_spots, &o.spot_plates, printing);
    }
}

/// [`draw_raster`] without the clip and without the outline of the painted pixels of a gapped image or one with
/// a dense clip, and whether the art was drawn with [`vectorcraft_render::RenderOptions::coverage_bands`].
fn draw_image(doc: &Document, art: &[Node], rect: Rect, ppi: f64, around: Around, o: &FlattenOptions) -> Result<(Raster, bool)> {
    let scale = raster_scale(rect, ppi);
    let shown = around.clip;
    let region = raster_region(rect, scale);
    let xf = Affine::translate(region.origin().to_vec2()) * Affine::scale(1.0 / scale);
    let tmp = isolated_doc(doc, art.to_vec());
    let mut r = vectorcraft_render::Renderer::for_pictures();
    let no_alpha = o.no_transparency.is_some() && shown.is_some() && !o.preserve_alpha;
    let ink_amounts = o.makes_ink_images(doc);
    let overprints = o.composited_overprints(doc);
    let opts = vectorcraft_render::RenderOptions {
        background: (!o.preserve_alpha).then_some([255; 4]),
        skip_templates: true,
        rasterize_bands: true,
        // An image that leaves the inks below its art holds them.
        overprint_preview: overprints.is_some(),
        made_art: Some(raster_art()),
        ..Default::default()
    };
    // The pixels on edges shared with regions.
    let shared = around.edges.and_then(|e| e.pixels(region, scale));
    // Mends them in `image`, a draw of the art on `paper`, by how much the art hides there. `bands` is
    // the image's `coverage_bands`, and `fell_back` whether a Rasterize image left its bands in it.
    let mend = |r: &mut vectorcraft_render::Renderer, image: &mut [u8], paper: u8, bands: bool, fell_back: bool| -> Result<()> {
        let Some(shared) = &shared else { return Ok(()) };
        let over_nothing = vectorcraft_render::RenderOptions { background: None, coverage_bands: bands, ..opts.clone() };
        // A draw of the shared area alone can have enough of the band allowance left for an image that
        // fell back in the whole region, so the whole region is drawn again then.
        let alpha: Vec<u8> = if fell_back {
            shared.alpha_in(&r.render_region_with(&tmp, region, scale, &over_nothing).pixels)
        } else {
            alphas(&r.render_region_with(&tmp, shared.area, scale, &over_nothing).pixels).collect()
        };
        vectorcraft_doc::cancel::check()?;
        shared.mend(image, paper, &alpha);
        Ok(())
    };
    let paper = if o.preserve_alpha { 0 } else { 255 };
    let fallbacks = vectorcraft_render::rasterize_band_fallbacks;
    let (width, height) = vectorcraft_render::region_pixels(region, scale);
    // The spot inks the art keeps, and the art with its process inks alone, for an ink image that
    // can hold their plates.
    let Inked { doc: inked, art: whole, spots, missed_registration } = Inked::of(doc, art, o, (region, shown.as_ref()), scale);
    let (spots, missed_registration) = (spots.overprinting(overprints.clone()), missed_registration.overprinting(overprints));
    // A canceled job leaves plates of images unread.
    vectorcraft_doc::cancel::check()?;
    // Whether ink that belongs on a spot plate shows in an image without that plate. One with the
    // plates of `kept` still goes without that of `missed_registration`.
    let mixed_spots = |keeps_plates: bool| -> Result<bool> {
        let prints = |spots: &FlattenedSpots| prints_spots(&inked, &whole, spots, region, shown.as_ref(), scale);
        Ok(prints(&missed_registration)? || (!keeps_plates && prints(&spots)?))
    };
    let kept = match &spots {
        FlattenedSpots::Kept(s)
            if !o.process_images
                && s.inks().all(|ink| ink.len() <= MAX_NAME)
                && Separated::fits(width, height, s.inks().count() + PROCESS_PLATES.len()) =>
        {
            Some(s)
        }
        _ => None,
    };
    let process = kept.map(|s| {
        let (d, art) = s.process(&inked, &whole);
        isolated_doc(&d, vec![art])
    });
    // The plates of the kept spot inks that print there, by how much `cover`, premultiplied
    // coverage, hides each pixel when the image has hard edges.
    let plates = |r: &mut vectorcraft_render::Renderer, bands: bool, cover: Option<&[u8]>| -> Result<Vec<InkPlate>> {
        let Some(spots) = kept else { return Ok(vec![]) };
        let cms = vectorcraft_color::cms::active();
        let opts = vectorcraft_render::RenderOptions { background: Some([255; 4]), coverage_bands: bands, ..opts.clone() };
        let mut plates = vec![];
        for ink in spots.inks() {
            // The document lacks the swatches of placed files that this art does not draw.
            let job = || o.spot_plates.inks.iter().find(|plate| plate.name == ink).map(|plate| plate.color);
            let Some(color) = spot_color(&inked, ink).or_else(job) else { continue };
            let (d, art) = spots.plate(&inked, &whole, ink);
            let before = fallbacks();
            let mut plate =
                vectorcraft_render::Renderer::for_pictures().render_region_with(&isolated_doc(&d, vec![art]), region, scale, &opts).pixels;
            vectorcraft_doc::cancel::check()?;
            mend(r, &mut plate, 255, bands, fallbacks() != before)?;
            let mut data = spots::coverage(&plate);
            if let Some(cover) = cover.filter(|_| !o.anti_alias) {
                for (v, k) in data.iter_mut().zip(alphas(cover)) {
                    *v = whole_pixel(*v, k);
                }
            }
            if data.iter().any(|v| *v > 0) {
                plates.push(InkPlate { name: ink.to_owned(), cmyk: cms.to_cmyk(&color, cms.settings().intent), data });
            }
        }
        Ok(plates)
    };
    if no_alpha && doc.color_mode == ColorMode::Cmyk {
        // Drawn as inks over the paper: as screen colours, the file would separate them again,
        // and a CMYK colour comes back with other inks (K moves into C, M and Y).
        let before = fallbacks();
        let mut inks = match &process {
            Some(process) => vectorcraft_render::Renderer::for_pictures().render_region_inks(process, region, scale, &opts),
            None => r.render_region_inks(&tmp, region, scale, &opts),
        };
        vectorcraft_doc::cancel::check()?;
        mend(&mut r, &mut inks, 0, false, fallbacks() != before)?;
        let plates = plates(&mut r, false, None)?;
        // Past the size of a CMYK image: drawn in screen colours, below.
        if let Some(blob) = Inks::new(width, height, inks).and_then(|i| ink_image(i, plates)) {
            let mixed_spots = mixed_spots(kept.is_some())?;
            return Ok((Raster { blob, width, height, xf, clip: None, painted: None, mixed_spots }, false));
        }
    }
    // The drawing stops early when cancelled, so each check below comes before its image is used.
    let before = fallbacks();
    let (img, coverage_bands) = if no_alpha {
        // Without transparency the clip alone shapes the image: it is opaque, over white (its
        // edge pixels too).
        let mut img = r.render_region_with(&tmp, region, scale, &opts);
        vectorcraft_doc::cancel::check()?;
        mend(&mut r, &mut img.pixels, paper, false, fallbacks() != before)?;
        for p in img.pixels.as_chunks_mut::<4>().0 {
            p[3] = 255;
        }
        (img, false)
    } else if !o.preserve_alpha || !o.anti_alias {
        // The art's coverage: drawn opaque, so only its own edges (and soft effects) are partial.
        let _lent = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&doc.composite_fonts);
        let (coverage_doc, coverage_opacity) = coverage_document(doc, art);
        #[cfg(test)]
        COVERAGE_HOOK.with(|hook| {
            if let Some(hook) = hook.borrow_mut().take() {
                hook();
            }
        });
        #[cfg(test)]
        note_draw("coverage");
        let (mut cover, coverage_bands) = r.render_region_coverage(&coverage_doc, region, scale, &opts, coverage_opacity);
        vectorcraft_doc::cancel::check()?;
        if let Some(shared) = &shared {
            let alpha = shared.alpha_in(&cover.pixels);
            shared.mend(&mut cover.pixels, 0, &alpha);
        }
        let art_opts = vectorcraft_render::RenderOptions { coverage_bands, ..opts.clone() };
        // The outline that an image of ink amounts is clipped to, made before the inks are drawn.
        // Without one, for pixels scattered too far, the art is drawn in screen colors, below, which
        // the output notes ([`OutputNotes::lost_inks`]).
        let painted = if ink_amounts {
            let covered: Vec<bool> = alphas(&cover.pixels).map(|k| if o.anti_alias { k > 0 } else { k >= 128 }).collect();
            let painted = painted_outline(&covered, cover.width as usize, region.origin(), 1.0 / scale, OUTLINE_CORNERS);
            vectorcraft_doc::cancel::check()?;
            painted
        } else {
            None
        };
        if let Some(painted) = painted {
            // The file writes the image over the paper, so it is opaque here, in the inks the art
            // puts down, and clipped to the pixels the art covers.
            #[cfg(test)]
            note_draw("inks");
            let mut inks = match &process {
                Some(process) => vectorcraft_render::Renderer::for_pictures().render_region_inks(process, region, scale, &art_opts),
                None => r.render_region_inks(&tmp, region, scale, &art_opts),
            };
            vectorcraft_doc::cancel::check()?;
            mend(&mut r, &mut inks, 0, coverage_bands, fallbacks() != before)?;
            if !o.anti_alias {
                // A pixel is the art's whole color or none of it.
                for (px, k) in inks.as_chunks_mut::<4>().0.iter_mut().zip(alphas(&cover.pixels)) {
                    *px = px.map(|v| whole_pixel(v, k));
                }
            }
            let plates = plates(&mut r, coverage_bands, Some(&cover.pixels))?;
            // A CMYK image that can't be written is drawn in screen colors too.
            if let Some(blob) = Inks::new(width, height, inks).and_then(|i| ink_image(i, plates)) {
                let mixed_spots = mixed_spots(kept.is_some())?;
                return Ok((Raster { blob, width, height, xf, clip: None, painted: Some(painted), mixed_spots }, coverage_bands));
            }
        }
        #[cfg(test)]
        note_draw("colors");
        let mut img = r.render_region_with(&tmp, region, scale, &art_opts);
        vectorcraft_doc::cancel::check()?;
        mend(&mut r, &mut img.pixels, paper, coverage_bands, fallbacks() != before)?;
        for (px, c) in img.pixels.as_chunks_mut::<4>().0.iter_mut().zip(cover.pixels.as_chunks::<4>().0) {
            let k = c[3];
            let k2 = if o.anti_alias || k == 0 || k == 255 {
                k
            } else if k >= 128 {
                255
            } else {
                0
            };
            if o.preserve_alpha {
                let f = k2 as f32 / k.max(1) as f32;
                for v in px.iter_mut() {
                    *v = (*v as f32 * f).round().min(255.0) as u8;
                }
            } else {
                let white = 255 - k2;
                for v in &mut px[..3] {
                    *v = v.saturating_sub(white).min(k2);
                }
                px[3] = k2;
            }
        }
        (img, coverage_bands)
    } else {
        let mut img = r.render_region_with(&tmp, region, scale, &opts);
        vectorcraft_doc::cancel::check()?;
        mend(&mut r, &mut img.pixels, paper, false, fallbacks() != before)?;
        (img, false)
    };
    // The PNG is written with fast compression: the exports that flatten (EPS, PDF 1.3) decode it
    // again right away.
    let raw = craft_image_codecs::Image::from_raw(
        img.width,
        img.height,
        craft_image_codecs::ChannelLayout::Rgba,
        craft_image_codecs::SampleType::U8,
        img.to_straight(),
    )
    .map_err(|e| EngineError::Other(format!("Flatten Transparency: {e}")))?;
    let opts = craft_image_codecs::EncodeOptions { png_compression: craft_image_codecs::PngCompression::Fast, ..Default::default() };
    let png = craft_image_codecs::encode(&raw, craft_image_codecs::Format::Png, &opts)
        .map_err(|e| EngineError::Other(format!("Flatten Transparency: {e}")))?;
    let mixed_spots = mixed_spots(false)?;
    let raster = Raster { blob: ImageBlob::new("image/png", png), width: img.width, height: img.height, xf, clip: None, painted: None, mixed_spots };
    Ok((raster, coverage_bands))
}

/// Ink amount `v` of a pixel of an image with hard edges that the art hides `k` of: the art's whole
/// color or none of it.
fn whole_pixel(v: u8, k: u8) -> u8 {
    if k >= 128 { ((u32::from(v) * 255 + u32::from(k) / 2) / u32::from(k)).min(255) as u8 } else { 0 }
}

/// The CMYK image of process inks `inks`, with the spot plates `plates` when there are any. `None`
/// when it can't be written.
fn ink_image(inks: Inks, plates: Vec<InkPlate>) -> Option<ImageBlob> {
    if plates.is_empty() {
        return inks.into_cmyk_tiff(None, None);
    }
    let process = PROCESS_PLATES.iter().enumerate().map(|(i, name)| {
        let data = inks.data.as_chunks::<4>().0.iter().map(|px| px[i]).collect();
        InkPlate { name: (*name).into(), cmyk: [0.0; 4], data }
    });
    let image = Separated::new(inks.width, inks.height, process.chain(plates).collect())?;
    ImageBlob::separated_tiff(&image, None, &[])
}

/// Whether one of the spot inks `spots` of `art`, art of `doc`, prints in the part of `region` that
/// `clip` shows; always for inks that can't be told apart. It is drawn at `scale` pixels per point,
/// two at most, with smooth edges, which show hairlines thinner than a pixel. Fails on cancellation.
fn prints_spots(doc: &Document, art: &Node, spots: &FlattenedSpots, region: Rect, clip: Option<&PathData>, scale: f64) -> Result<bool> {
    let spots = match spots {
        FlattenedSpots::None => return Ok(false),
        FlattenedSpots::Mixed => return Ok(true),
        FlattenedSpots::Kept(spots) | FlattenedSpots::Process(spots) => spots,
    };
    Ok(!printed_inks(doc, art, spots, (region, clip), (scale.min(2.0), true), 1)?.is_empty())
}

/// The first `most` of the inks of `spots` that print in the part of `region` that `clip` shows, drawn at
/// `scale` pixels per point with smooth edges. With `closer`, the pixels on the edge of the clip are drawn
/// again to tell whether the ink in them shows. Without, it counts.
fn printed_inks(
    doc: &Document,
    art: &Node,
    spots: &spots::Spots,
    (region, clip): (Rect, Option<&PathData>),
    (scale, closer): (f64, bool),
    most: usize,
) -> Result<Vec<String>> {
    let draw = |d: &Document, art: Node, region: Rect, scale: f64, anti_alias: vectorcraft_render::AntiAlias| {
        let opts = vectorcraft_render::RenderOptions {
            background: Some([255; 4]),
            skip_templates: true,
            anti_alias,
            // As the image is drawn, where an ink under an overprint stays.
            overprint_preview: spots.overprints(),
            made_art: Some(raster_art()),
            ..Default::default()
        };
        // These pixels are not written, so a Rasterize effect that falls back in them is not counted.
        let drawn = vectorcraft_render::without_rasterize_band_fallbacks(|| {
            vectorcraft_render::Renderer::for_pictures().render_region_with(&isolated_doc(d, vec![art]), region, scale, &opts)
        });
        vectorcraft_doc::cancel::check().map(|()| (spots::coverage(&drawn.pixels), drawn.width.max(1) as usize))
    };
    let shown = match clip {
        Some(clip) => {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let (shown, _) = draw(doc, Node::path(NodeId(0), clip.clone(), look), region, scale, Default::default())?;
            Some((clip, shown))
        }
        None => None,
    };
    let prints = |ink: &str| -> Result<bool> {
        let (mut d, plate) = spots.plate(doc, art, ink);
        let (inked, width) = draw(&d, plate.clone(), region, scale, Default::default())?;
        let Some((clip, shown)) = &shown else { return Ok(inked.iter().any(|v| *v > 0)) };
        let least = if closer { 255 } else { 1 };
        let prints = inked.iter().zip(shown).any(|(ink, clip)| *ink > 0 && *clip >= least);
        if prints || !closer {
            return Ok(prints);
        }
        // A pixel on the clip's edge can hold art beside the clip only. Those pixels are drawn again,
        // larger and with hard edges, which the clip and the art beside it share.
        let clipped = clip_group(&mut d, (*clip).clone(), FillRule::NonZero, plate);
        // The pixels to draw again in each tile that has some: the first and the last column and row.
        let mut tiles = std::collections::BTreeMap::<(usize, usize), [usize; 4]>::new();
        for (i, _) in inked.iter().zip(shown).enumerate().filter(|(_, (ink, clip))| **ink > 0 && **clip > 0) {
            let (x, y) = (i % width, i / width);
            let [x0, y0, x1, y1] = tiles.entry((y / EDGE_TILE, x / EDGE_TILE)).or_insert([x, y, x, y]);
            (*x0, *y0, *x1, *y1) = ((*x0).min(x), (*y0).min(y), (*x1).max(x), (*y1).max(y));
        }
        for [x0, y0, x1, y1] in tiles.into_values() {
            let at = |x: usize, y: usize| region.origin() + craft_geom::Vec2::new(x as f64, y as f64) / scale;
            let part = Rect::from_points(at(x0, y0), at(x1 + 1, y1 + 1));
            let (inked, _) = draw(&d, clipped.clone(), part, scale * EDGE_ZOOM, vectorcraft_render::AntiAlias::None)?;
            if inked.iter().any(|v| *v > 0) {
                return Ok(true);
            }
        }
        Ok(false)
    };
    let mut found = vec![];
    for ink in spots.inks() {
        if found.len() == most {
            break;
        }
        if prints(ink)? {
            found.push(ink.to_owned());
        }
    }
    Ok(found)
}

/// How many times larger [`prints_spots`] draws the pixels on the edge of a clip. Ink that shows there
/// in less than one of the smaller pixels can go unnoticed.
const EDGE_ZOOM: f64 = 8.0;
/// The most of the pixels on the edge of a clip that it draws in a row and in a column at once. Small,
/// as few pixels of a tile lie on a slanted edge.
const EDGE_TILE: usize = 64;

/// Whether drawing `part` at the flattening raster's scale counts an image decode failure.
fn draws_undecoded(doc: &Document, art: &[Node], part: Rect, scale: f64, o: &FlattenOptions) -> Result<bool> {
    let tmp = isolated_doc(doc, art.to_vec());
    let mut renderer = vectorcraft_render::Renderer::for_pictures();
    let failed = vectorcraft_render::decode_failures();
    renderer.render_region_with(&tmp, part, scale, &undecoded_options(o));
    vectorcraft_doc::cancel::check()?;
    Ok(vectorcraft_render::decode_failures() > failed)
}

fn undecoded_options(o: &FlattenOptions) -> vectorcraft_render::RenderOptions {
    vectorcraft_render::RenderOptions {
        background: (!o.preserve_alpha).then_some([255; 4]),
        skip_templates: true,
        rasterize_bands: true,
        made_art: Some(raster_art()),
        ..Default::default()
    }
}

/// How much of the art that live objects and effects make a flattened image shows
/// ([`vectorcraft_render::RenderOptions::made_art`]). Art that makes more is refused.
const RASTER_ART: u64 = 1 << 25;

#[cfg(not(test))]
fn raster_art() -> u64 {
    RASTER_ART
}

#[cfg(test)]
thread_local! {
    /// What [`raster_art`] gives on this thread.
    static RASTER_ART_LIMIT: Cell<u64> = const { Cell::new(RASTER_ART) };
}

#[cfg(test)]
fn raster_art() -> u64 {
    RASTER_ART_LIMIT.get()
}

/// Pixels per point of an image of `rect` at `ppi`: lower when the image would be larger than
/// [`MAX_PIXELS`], or have a side longer than the renderer draws (the image grows by a pixel on
/// each side and is rounded up to whole pixels).
pub fn raster_scale(rect: Rect, ppi: f64) -> f64 {
    let scale = (ppi / 72.0).min((MAX_PIXELS / (rect.width() * rect.height()).max(1.0)).sqrt());
    scale.min((f64::from(vectorcraft_render::MAX_RASTER_SIDE) - 4.0) / rect.width().max(rect.height()).max(1.0))
}

/// The placed documents and symbol instances of `n`, art of `doc`, whose art shows transparency
/// replaced by that art, for [`opaque`].
pub fn expand_see_through(doc: &Document, scratch: &mut Option<Scratch>, n: &mut Node) {
    expand_coverage(doc, scratch, n, (false, false, Faces::default()));
}

/// [`expand_see_through`], with `clipping` set for art in the clipping path of a clip group or
/// clipping layer, whose type becomes the region it clips to. Type that is itself the clipping path
/// paints apart from that region, as [`Scratch::plain`] separates it. [`opaque`] leaves art at 0%
/// opacity as it is, so nothing in it is expanded. `faces`: what the objects around `n` make of 3D
/// effects in it.
fn expand_coverage(doc: &Document, scratch: &mut Option<Scratch>, n: &mut Node, (preserve_strokes, clipping, faces): (bool, bool, Faces)) {
    if !n.visible || (n.opacity <= 0.0 && !clipping) {
        return;
    }
    if clipping && holds_live_type(n) {
        let sc = scratch.get_or_insert_with(|| Scratch::new(doc.clone(), FlattenOptions::default()));
        match sc.live_clip_region(n) {
            Ok(Some(region)) => {
                *n = region;
                return;
            }
            Ok(None) => {}
            // The live object clips as the renderer evaluates it.
            Err(TooManyLiveObjects) => return,
        }
    }
    if !clipping && let Some(group) = effects::separate_type_clip(n) {
        *n = group;
    }
    // Each placement supplies its fonts while exposing the art that opaque() must reach.
    // Live parents keep control of when their strokes and effects are evaluated.
    let faces = faces.inside(n);
    let group = match &n.kind {
        NodeKind::Text(_) => {
            let graphics = !clipping && holds_graphics(n);
            if let Some(outline) = if clipping { outlined_clipping_text(doc, n) } else { outlined_text_as_drawn(doc, n, faces.any()) } {
                *n = outline;
                // Inline graphics whose art passes a limit are symbol instances in the outlines.
                if graphics {
                    expand_coverage(doc, scratch, n, (preserve_strokes, false, faces));
                }
            }
            return;
        }
        // In a clipping path a placed document clips by its frame and an instance adds nothing.
        // Neither shows its art there.
        NodeKind::PlacedDocument(_) | NodeKind::SymbolInstance { .. } if clipping => return,
        NodeKind::PlacedDocument(_) | NodeKind::SymbolInstance { .. } => {
            let sc = scratch.get_or_insert_with(|| Scratch::new(doc.clone(), FlattenOptions::default()));
            Some(sc.prepared_art_under(n, preserve_strokes, faces))
        }
        _ => {
            let preserve_strokes = preserve_strokes || vectorcraft_doc::live::is_drawn_live(n);
            let _shapes = effects::TypeOnOnePath::in_members_of(n);
            let clip_at = n.clipping_path_index();
            // Only the clipping path of a clip group in a clipping path gives its region.
            let region_only = clipping && matches!(n.kind, NodeKind::Group { clip: true, .. });
            for (i, c) in n.children_mut().into_iter().flatten().enumerate() {
                let clip = clip_at == Some(i);
                if region_only && !clip {
                    continue;
                }
                expand_coverage(doc, scratch, Arc::make_mut(c), (preserve_strokes || clip, clipping || clip, faces));
            }
            return;
        }
    };
    let Some(g) = group else { return };
    if g.shows_transparency() || scratch.as_ref().is_some_and(|sc| shows_transparent_tiles(&sc.doc, &g, &sc.o)) {
        *n = g;
    }
}

/// Whether the renderer draws a transparent Bitmap Rasterize among the object-level effects of `n`:
/// in the effects each copy of a Transform effect carries, or in those that paint around all of them
/// ([`effects::outer_effects`]). Such a Rasterize clears every pixel whose art is less than half
/// opaque.
fn bitmap_on_object(n: &Node) -> bool {
    let stack = &n.appearance.effects;
    if stack.is_empty() {
        return false;
    }
    let outer = effects::outer_effects(n);
    let inner = &stack[..stack.len() - outer.len()];
    draws_transparent_bitmap(outer) || draws_transparent_bitmap(inner)
}

/// Whether a visible live-effect plug-in among `effects` declares `appearanceOutput`. The pieces
/// such a plug-in returns may carry effects of their own, a transparent Bitmap among them.
fn may_return_bitmap(effects: &[vectorcraft_doc::Effect]) -> bool {
    effects.iter().any(|e| e.visible && vectorcraft_plugins::effect::plugin_id(&e.id).is_some_and(vectorcraft_plugins::effect::returns_looks))
}

/// Whether node `n` itself draws a transparent Bitmap, or may: on the object, on one of its fills
/// or strokes, on the paint of its type on a path, or on a piece one of their live-effect plug-ins
/// returns ([`may_return_bitmap`]).
fn draws_bitmap_itself(n: &Node) -> bool {
    let draws = |ap: &Appearance| {
        may_return_bitmap(&ap.effects) || ap.items.iter().any(|item| draws_transparent_bitmap(item.effects()) || may_return_bitmap(item.effects()))
    };
    if bitmap_on_object(n) || draws(&n.appearance) {
        return true;
    }
    matches!(&n.kind, NodeKind::Text(t) if t.type_path_paint.as_deref().is_some_and(|ap| draws_transparent_bitmap(&ap.effects) || draws(ap)))
}

/// The resources whose art [`reaches_transparent_bitmap`] has already walked, and what their brushes
/// can paint.
#[derive(Default)]
struct BitmapReach {
    /// One of the brushes can paint see-through art ([`can_paint_see_through`]).
    see_through_brush: bool,
    all_resources: bool,
    patterns: HashSet<String>,
    symbols: HashSet<String>,
    brushes: HashSet<(Option<Arc<str>>, String)>,
    placements: HashSet<String>,
}

/// Whether a live effect can introduce resource references in its painted output.
fn can_paint_new_resources(n: &Node) -> bool {
    effects::has_painted_plugin_effect(n)
        || matches!(&n.kind, NodeKind::Text(t) if t.type_path_paint.as_deref().is_some_and(|ap| {
            ap.effects.iter().chain(ap.items.iter().flat_map(AppearanceItem::effects)).any(|e| {
                e.visible && vectorcraft_plugins::effect::plugin_id(&e.id).is_some_and(vectorcraft_plugins::effect::paints_output)
            })
        }))
}

/// Collect the pattern paints, stroke brushes and graphic symbols used by an appearance.
fn bitmap_appearance_resources<'a>(
    doc: &Document,
    appearance: &'a Appearance,
    lookup: &BrushLookup,
    seen: &mut BitmapReach,
    patterns: &mut Vec<&'a str>,
    symbols: &mut Vec<String>,
    brushes: &mut Vec<Arc<Brush>>,
) {
    symbols.extend(effects::appearance_graphic_symbols(appearance));
    for item in &appearance.items {
        if let Paint::Pattern { pattern, .. } = item.paint() {
            patterns.push(pattern);
        }
        if let AppearanceItem::Stroke(s) = item
            && let Some(name) = &s.brush
            && seen.brushes.insert((s.brush_placement.clone(), name.clone()))
        {
            brushes.extend(lookup.stroke(doc, s));
        }
    }
}

/// Whether only the renderer can draw the coverage of `art` of `doc`: the art draws a transparent
/// Bitmap ([`reaches_transparent_bitmap`]), or a stroke in it names a brush that can paint
/// see-through art, which [`opaque`] does not reach.
fn needs_rendered_coverage(doc: &Document, art: &[Node]) -> bool {
    let mut seen = BitmapReach::default();
    reaches_transparent_bitmap(doc, doc, "", art.iter(), &mut seen, &BrushLookup::default()) || seen.see_through_brush
}

/// [`reaches_transparent_bitmap`] for `art` of `doc`.
#[cfg(test)]
fn uses_transparent_bitmap(doc: &Document, art: &[Node]) -> bool {
    reaches_transparent_bitmap(doc, doc, "", art.iter(), &mut BitmapReach::default(), &BrushLookup::default())
}

/// Walk a batch of art, collecting referenced brushes and placements for later traversal.
fn walk_bitmap_nodes<'a>(
    doc: &'a Document,
    namespace: &str,
    roots: impl Iterator<Item = &'a Node>,
    seen: &mut BitmapReach,
    lookup: &BrushLookup,
    brushes: &mut Vec<Arc<Brush>>,
    placements: &mut Vec<vectorcraft_doc::PlacedDocument>,
) -> bool {
    let mut pending: Vec<&'a Node> = roots.collect();
    while let Some(n) = pending.pop() {
        if draws_bitmap_itself(n) {
            return true;
        }
        if !seen.all_resources && can_paint_new_resources(n) {
            seen.all_resources = true;
            for p in &doc.patterns {
                if seen.patterns.insert(p.name.clone()) {
                    pending.extend(p.art.iter().map(Arc::as_ref));
                }
            }
            for s in &doc.symbols {
                if seen.symbols.insert(s.name.clone()) {
                    pending.push(&s.art);
                }
            }
            for b in vectorcraft_brush::library(doc) {
                if seen.brushes.insert((None, b.name.clone())) {
                    brushes.push(Arc::new(b));
                }
            }
            for (key, library) in vectorcraft_brush::mounted_libraries(doc) {
                let key: Arc<str> = key.into();
                for (name, b) in library {
                    if seen.brushes.insert((Some(key.clone()), name)) {
                        brushes.push(Arc::new(b));
                    }
                }
            }
        }
        let mut patterns: Vec<&'a str> = Vec::new();
        let mut symbols = Vec::new();
        bitmap_appearance_resources(doc, &n.appearance, lookup, seen, &mut patterns, &mut symbols, brushes);
        let mut paint = |p: &'a Paint| {
            if let Paint::Pattern { pattern, .. } = p {
                patterns.push(pattern);
            }
        };
        n.extras().symbol_overrides.iter().flat_map(|o| [&o.fill, &o.stroke]).flatten().for_each(&mut paint);
        match &n.kind {
            NodeKind::Text(t) => {
                for r in &t.runs {
                    paint(&r.style.fill);
                    paint(&r.style.stroke);
                    symbols.extend(r.inline.as_ref().map(|inline| inline.symbol.clone()));
                }
                if let Some(ap) = t.type_path_paint.as_deref() {
                    bitmap_appearance_resources(doc, ap, lookup, seen, &mut patterns, &mut symbols, brushes);
                }
            }
            NodeKind::SymbolInstance { symbol, .. } => symbols.push(symbol.clone()),
            NodeKind::PlacedDocument(pl) if seen.placements.insert(format!("{namespace}{}", pl.key)) => {
                let mut placement = pl.as_ref().clone();
                placement.key = format!("{namespace}{}", pl.key);
                placements.push(placement);
            }
            _ => {}
        }
        for name in patterns {
            if seen.patterns.insert(name.to_owned())
                && let Some(p) = doc.pattern(name)
            {
                pending.extend(p.art.iter().map(Arc::as_ref));
            }
        }
        for name in symbols {
            if let Some(s) = doc.symbols.iter().find(|s| s.name == name)
                && seen.symbols.insert(name)
            {
                pending.push(&s.art);
            }
        }
        if let Some(mask) = &n.extras().mask {
            pending.push(&mask.art);
        }
        pending.extend(n.children().into_iter().flatten().map(Arc::as_ref));
    }
    false
}

/// Whether `roots`, art of `doc`, draws a transparent Bitmap, in itself or in the pattern tiles,
/// symbols, brushes and placed documents it uses, each followed through its own art. A painted
/// plug-in can reference any resource in its document. `top` holds the files of placed documents,
/// with their local placement keys qualified by `namespace`. When it returns `false`, `seen` tells
/// whether any of those brushes can paint see-through art.
fn reaches_transparent_bitmap<'a>(
    top: &Document,
    doc: &'a Document,
    namespace: &str,
    roots: impl Iterator<Item = &'a Node>,
    seen: &mut BitmapReach,
    lookup: &BrushLookup,
) -> bool {
    let mut brushes = Vec::new();
    let mut placements = Vec::new();
    if walk_bitmap_nodes(doc, namespace, roots, seen, lookup, &mut brushes, &mut placements) {
        return true;
    }
    // Keep each brush alive while its art is on the node worklist.
    while let Some(brush) = brushes.pop() {
        seen.see_through_brush = seen.see_through_brush || can_paint_see_through(doc, &FlattenOptions::default(), &brush);
        if walk_bitmap_nodes(doc, namespace, brush.art().into_iter(), seen, lookup, &mut brushes, &mut placements) {
            return true;
        }
    }
    // A placed document draws from its own file: its art uses that file's resources.
    for placement in placements {
        let Some(source) = top.mounted_placement(&placement) else { continue };
        let namespace = top.placed_prefix(&placement.key);
        let mut inner = BitmapReach { placements: std::mem::take(&mut seen.placements), ..Default::default() };
        let found =
            reaches_transparent_bitmap(top, &source.doc, &namespace, std::iter::once(source.art.as_ref()), &mut inner, &BrushLookup::default());
        seen.placements = inner.placements;
        seen.see_through_brush |= inner.see_through_brush;
        if found {
            return true;
        }
    }
    false
}

/// The document for the coverage draw and whether opacity is normalized while rendering it.
pub fn coverage_document(doc: &Document, art: &[Node]) -> (Document, bool) {
    if needs_rendered_coverage(doc, art) {
        return (isolated_doc(doc, art.to_vec()), true);
    }
    let mut coverage_doc = doc.clone();
    let mut scratch = None;
    let mut cover: Vec<Node> = art
        .iter()
        .map(|n| {
            let mut c = n.clone();
            expand_see_through(doc, &mut scratch, &mut c);
            c
        })
        .collect();
    if let Some(sc) = scratch {
        // Art past the object limit stays live, where `opaque` does not reach the art inside it.
        if sc.effects_follow_axes || sc.live_refused || sc.symbols_refused {
            return (isolated_doc(doc, art.to_vec()), true);
        }
        // Take prepared resources once, after all roots have shared the expansion budget.
        coverage_doc.images = sc.doc.images;
        coverage_doc.patterns = sc.doc.patterns;
    }
    if !coverage_doc.patterns.is_empty() {
        // Retained tiles are resources, outside the root walk above. Prepare their art
        // before removing opacity, including symbols and placements inside each tile.
        let mut sc = Scratch::new(coverage_doc, FlattenOptions::default());
        sc.prepare_patterns();
        if sc.effects_follow_axes {
            return (isolated_doc(doc, art.to_vec()), true);
        }
        coverage_doc = sc.doc;
    }
    // Expanded placements can expose effects and brushes in art that belongs to another document.
    if needs_rendered_coverage(&coverage_doc, &cover) {
        return (isolated_doc(doc, art.to_vec()), true);
    }
    // A tile can paint both the drawing and its opacity masks. The renderer normalizes
    // coverage for the drawing but disables it for masks, keeping their actual luminance.
    // Baking the tile opaque into the document would also change its mask use.
    if !coverage_doc.patterns.is_empty() {
        let mut has_mask = false;
        for root in &cover {
            vectorcraft_doc::swatches::walk_with_masks(root, &mut |n| has_mask |= masked(n));
        }
        coverage_doc.visit_stored(|n, _| has_mask |= masked(n));
        if has_mask {
            return (isolated_doc(doc, art.to_vec()), true);
        }
    }
    for n in &mut cover {
        opaque(n);
    }
    for n in coverage_doc.patterns.iter_mut().flat_map(|p| p.color_roots_mut()) {
        opaque(Arc::make_mut(n));
    }
    (isolated_doc(&coverage_doc, cover), false)
}

/// Remove partial opacity for coverage. Fully transparent art stays invisible; a gradient or
/// mesh that draws has all its stops or points normalized together, including zero-valued ones.
pub fn opaque(n: &mut Node) {
    if !n.visible || n.opacity <= 0.0 {
        return;
    }
    (n.opacity, n.blend) = coverage::composite(n.opacity, n.blend);
    if let NodeKind::Mesh(mesh) = &mut n.kind {
        coverage::normalize_mesh(mesh);
    }
    for item in &mut n.appearance.items {
        coverage::normalize_item(item);
    }
    if let Some(ch) = n.children_mut() {
        for c in ch {
            opaque(Arc::make_mut(c));
        }
    }
}

/// Whether `doc` has pattern fills whose image tiles need transparency flattening with `o`
/// ([`expand_transparent_tile_images`]).
pub fn has_transparent_tile_images(doc: &Document, o: &FlattenOptions) -> bool {
    let empty = BTreeSet::new();
    let keys = o.see_through_keys().unwrap_or(&empty);
    let colorize = |d: &Document, n: &Node| o.counts_colorize(d, n);
    !doc.patterns.is_empty() && crate::expand::has_transparent_image_patterns(doc, keys, &colorize)
}

/// Whether `doc`, whose pattern fills are expanded already ([`expand_transparent_tile_images`]), still
/// draws one with transparency that `o` flattens in its tiles
/// ([`keeps_transparent_tiles`](crate::expand::keeps_transparent_tiles)). The EPS and PostScript writers,
/// which [`FlattenOptions::over_white`] is for, draw a fill of too many or too detailed tiles in one paint
/// with a warning, so such a fill does not count for them. They write the tiles of one that is too detailed
/// as a whole when those on one of `pages` fit.
pub fn unexpanded_tiles_show_transparency(doc: &Document, o: &FlattenOptions, pages: &[Rect]) -> bool {
    use crate::expand::{TilesWritten, keeps_transparent_tiles};

    let empty = BTreeSet::new();
    let keys = o.see_through_keys().unwrap_or(&empty);
    let colorize = |d: &Document, n: &Node| o.counts_colorize(d, n);
    let written = if o.over_white.is_some() { TilesWritten::WithinLimits(pages) } else { TilesWritten::All };
    let keeps = |l: &Arc<Node>| keeps_transparent_tiles(doc, l, keys, &colorize, written);
    !doc.patterns.is_empty() && doc.layers.iter().any(keeps)
}

/// Whether the pattern tiles, placed documents, symbols and brushes that `doc` draws show transparency
/// that `o` flattens. Its pattern fills are expanded already ([`expand_transparent_tile_images`]). The
/// tiles of a fill that the EPS and PostScript writers draw in one paint do not count, whatever they hold
/// ([`unexpanded_tiles_show_transparency`]).
pub fn drawn_art_shows_transparency(doc: &Document, o: &FlattenOptions, pages: &[Rect]) -> bool {
    let shows = |d: &Document| placed_art_shows_transparency(d, o) || symbol_art_shows_transparency(d, o) || brush_art_shows_transparency(d, o);
    if unexpanded_tiles_show_transparency(doc, o, pages) {
        return true;
    }
    if o.over_white.is_none() || doc.patterns.is_empty() {
        return shows(doc);
    }
    crate::expand::shows_past_one_paint_fills(doc, pages, &shows)
}

/// A document whose pattern fills with image tiles that need transparency flattening are expanded.
pub struct ExpandedTiles {
    pub doc: Document,
    /// The groups that hold the tiles, each in the place of a filled shape.
    tiles: HashSet<NodeId>,
}

/// Expand pattern fills whose image tiles need transparency flattening.
pub(super) fn expand_transparent_tile_images(doc: &Document, o: &FlattenOptions) -> Result<Option<Document>> {
    Ok(expand_tiles_noting(doc, o)?.map(|expanded| expanded.doc))
}

/// [`expand_transparent_tile_images`], with the groups that hold the tiles. The art that draws nothing is
/// left out ([`without_clear_art`]), so it takes none of the copies that one layer can make.
pub fn expand_tiles_noting(doc: &Document, o: &FlattenOptions) -> Result<Option<ExpandedTiles>> {
    let _brushes = crate::outline::OneBrushLimit::hold();
    if !has_transparent_tile_images(doc, o) {
        return Ok(None);
    }
    let drawn = without_clear_art(doc);
    if matches!(&drawn, Cow::Owned(d) if !has_transparent_tile_images(d, o)) {
        return Ok(None);
    }
    let empty = BTreeSet::new();
    let keys = o.see_through_keys().unwrap_or(&empty);
    let colorize = |d: &Document, n: &Node| o.counts_colorize(d, n);
    let mut d = drawn.into_owned();
    // A file without transparency flattens a layer at 0% opacity when it knocks out art below it, in a
    // knockout page (`draws_unseen`).
    let knocks = d.layers_in_knockout_page();
    let draws = |l: &Node| l.visible && !draws_nothing(l, o.no_transparency.is_some() && knocks(l.id));
    let shown = d.layers.iter().filter(|l| draws(l) && !matches!(l.kind, NodeKind::Layer { template: true, .. }));
    let layers: Vec<NodeId> = shown.map(|l| l.id).collect();
    let (mut changed, mut tiles) = (0, HashSet::new());
    let budget = vectorcraft_doc::live::max_generated();
    let _brushes = KeptBrushes::join(true);
    for id in layers {
        changed += on_copy(|| crate::expand::expand_transparent_image_patterns_noting(&mut d, id, keys, &colorize, budget, &mut tiles))?;
    }
    Ok((changed > 0).then_some(ExpandedTiles { doc: d, tiles }))
}

/// `doc` with everything it draws flattened with `o`, as formats without transparency (EPS)
/// write it: every visible object of the visible layers, locked ones too (a clipping layer's
/// clipping path stays). Pattern tile images with opacity, blending or a colorize paint that
/// `o` counts ([`FlattenOptions::counts_colorize`]) are expanded; see-through tile pixels are
/// expanded when `o.no_transparency` or `o.over_white` counts them. `None` when nothing changes.
/// Also returns notes on rasterized gradients and decode failures across the whole document, and decode
/// failures, flattened art, the inks of outlined strokes and art left live on `pages` (anywhere when `pages`
/// is `None`).
/// When supplied, `art` records the geometry behind the flattening note for later sheet layouts.
pub fn flatten_document_noting_undecoded(
    doc: &Document,
    o: &FlattenOptions,
    pages: Option<&[Rect]>,
    art: Option<&mut FlattenedArt>,
) -> Result<(Option<Document>, OutputNotes)> {
    let _brushes = crate::outline::OneBrushLimit::hold();
    let expanded = expand_tiles_noting(doc, o)?;
    let mut notes = OutputNotes::default();
    let none = HashSet::new();
    let (source, tiles) = expanded.as_ref().map_or((doc, &none), |e| (&e.doc, &e.tiles));
    let flat = flatten_expanded_with(source, tiles, o, &mut notes, None, pages, art)?;
    Ok((flat.or(expanded.map(|e| e.doc)), notes))
}

/// The document of [`flatten_document_noting_undecoded`].
#[cfg(any(test, feature = "test-access"))]
pub fn flatten_document(doc: &Document, o: &FlattenOptions) -> Result<Option<Document>> {
    flatten_document_noting(doc, o).map(|(d, _)| d)
}

/// [`flatten_document`], and whether a gradient or mesh went into an image.
#[cfg(any(test, feature = "test-access"))]
pub(crate) fn flatten_document_noting(doc: &Document, o: &FlattenOptions) -> Result<(Option<Document>, bool)> {
    let expanded = expand_transparent_tile_images(doc, o)?;
    let (flat, gradients) = flatten_expanded_noting(expanded.as_ref().unwrap_or(doc), o)?;
    Ok((flat.or(expanded), gradients))
}

/// Notes on flattening, including decode failures and depth limits on and off the output pages, and
/// on the art the outline options leave as it is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OutputNotes {
    /// Art that shows transparency was flattened, on the output pages or off them. Type, strokes and
    /// overprints that changed do not count, and neither do opaque parts of the art that keep their
    /// look and art that draws nothing. A pattern fill that is expanded for the images in its tile
    /// counts.
    pub flattened: bool,
    /// Some of the art that [`Self::flattened`] counts is on the output pages.
    pub flattened_on_pages: bool,
    /// A gradient or mesh went into an image.
    pub gradients: bool,
    /// The outline of an opaque image can cover gaps in its art.
    pub covers_gaps: bool,
    /// Spot art went into process inks when flattened with transparency.
    pub spots: bool,
    /// Outlining gradient strokes lost their spot inks ([`InkNotes::lost`]).
    pub stroke_inks_lost: bool,
    /// The colors beside a spot ink look different in an outlined stroke ([`InkNotes::shifted`]).
    pub shifted: bool,
    /// Outlining gradient strokes lost their spot inks or made colors look different, on the output pages or off
    /// them.
    pub stroke_inks_anywhere: bool,
    /// An image in the art couldn't be decoded and is missing from an image.
    pub undecoded: bool,
    /// An image in the art couldn't be decoded and is missing from an image, wherever that image is.
    pub undecoded_anywhere: bool,
    /// What was done to art that nested too deep in the placed files whose art replaced them, each
    /// once ([`Applied::nested`]).
    pub nested: Vec<String>,
    /// A file's art nested too deep, even if the file does not draw on the output pages.
    pub nested_anywhere: bool,
    /// Convert All Text to Outlines leaves type in a placed document's symbol instance.
    pub live_text: bool,
    /// Convert All Strokes to Outlines leaves strokes in a placed document's symbol instance.
    pub live_strokes: bool,
    /// Such type or strokes are left, wherever the instance is.
    pub live_anywhere: bool,
    /// Clipping type that shows on the output pages stays type.
    unoutlined_clipping_text: bool,
    /// Where the images are that were to hold ink amounts ([`FlattenOptions::ink_images`]) and are
    /// in RGB, on and off the output pages: their painted pixels have too many corners to clip to,
    /// or they are past the size of a CMYK image.
    pub(crate) lost_inks: Vec<Rect>,
}

impl OutputNotes {
    /// The warning when an image of [`Self::lost_inks`] is on one of `pages` (`None`: anywhere).
    pub fn lost_inks_warning(&self, pages: Option<&[Rect]>) -> Option<&'static str> {
        // By its bounds: an outline this detailed can be too complex to intersect with a page.
        let shows = |r: &Rect| pages.is_none_or(|ps| ps.iter().any(|p| r.intersect(*p).area() > 0.0));
        self.lost_inks.iter().any(shows).then_some(super::INKS_IN_RGB)
    }

    /// The warning when clipping type that shows on the output stays type.
    pub fn clipping_text_warning(&self) -> Option<&'static str> {
        self.unoutlined_clipping_text.then_some(UNOUTLINED_CLIPPING_TEXT)
    }

    /// Note the objects `live` of `d` that show on one of `regions` (anywhere when `None`).
    fn note_live(&mut self, d: &Document, live: &[LiveArt], regions: Option<&[Rect]>) {
        self.live_anywhere = !live.is_empty();
        for art in live {
            // Objects of the same kind as those noted already need no page check.
            if (art.text && !self.live_text || art.strokes && !self.live_strokes) && live_art_shows(d, art.id, regions) {
                self.live_text |= art.text;
                self.live_strokes |= art.strokes;
            }
        }
    }
}

/// Whether object `id` of `d` can show on one of `regions` (anywhere when `None`). In a live object
/// such as a Repeat, that object is checked: it draws its members in other places too. The check
/// takes the bounds of the whole object, also where the instance in it shows on another page.
fn live_art_shows(d: &Document, id: NodeId, regions: Option<&[Rect]>) -> bool {
    let Some(regions) = regions else { return true };
    let ancestry = d.ancestry(id).unwrap_or_default();
    let live = ancestry.into_iter().find(|a| d.node(*a).is_some_and(vectorcraft_doc::live::is_live));
    let drawn = live.unwrap_or(id);
    d.node(drawn).is_some_and(|n| !OutlineOutput::new(regions, d, drawn).misses(d, n))
}

/// The part of a page that the clipping around an object leaves visible.
#[derive(Clone)]
pub(super) struct ClippedPage {
    bounds: Rect,
    /// The outline of that part within `bounds`; `None` when it fills them.
    outline: Option<Arc<PathData>>,
    /// A container around the object has effects ([`Self::under_effects`]), so only `bounds` count.
    effects: bool,
}

impl ClippedPage {
    pub(super) fn new(bounds: Rect) -> Self {
        Self { bounds, outline: None, effects: false }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.bounds.area() <= 0.0
    }

    /// The bounds of the part, `None` when it is empty.
    pub(super) fn shown_bounds(&self) -> Option<Rect> {
        if self.is_empty() {
            return None;
        }
        let Some(outline) = &self.outline else { return Some(self.bounds) };
        let bounds = outline.bounds()?.intersect(self.bounds);
        (bounds.area() > 0.0).then_some(bounds)
    }

    fn within(&self, bounds: Rect) -> Self {
        Self { bounds: self.bounds.intersect(bounds), ..self.clone() }
    }

    /// `source` ([`effects_source`]), where art can lie that a container with effects paints on
    /// this part of the page. Effects can paint outside the clipping paths inside the container
    /// and carry its art into the clipping paths around it.
    fn under_effects(source: Rect) -> Self {
        Self { bounds: source, outline: None, effects: true }
    }

    /// Clipped by `path`. Effects use its bounds, and complex paths can leave a conservative outline.
    pub(super) fn clipped_by(&self, path: &PathData, rule: FillRule) -> Self {
        let mut clip = self.within(path.bounds().unwrap_or(Rect::ZERO));
        if self.effects || clip.is_empty() {
            return clip;
        }
        let whole = shapes::rectangle(clip.bounds);
        let visible = clip.outline.as_deref().unwrap_or(&whole);
        let Ok(hit) = intersect((visible, FillRule::NonZero), (path, rule), po::DEFAULT_PRECISION) else {
            if !complex_covers_part_of(path, rule, clip.bounds) {
                clip.bounds = Rect::ZERO;
            } else if let Some(inside) = clip_shown(visible, path, rule) {
                // Clipping by contours can include gaps in `path` while preserving holes in `visible`.
                clip.bounds = clip.bounds.intersect(inside.bounds().unwrap_or(Rect::ZERO));
                clip.outline = Some(Arc::new(inside));
            }
            return clip;
        };
        // A part whose area cannot be told counts as visible.
        let area = po::try_area(&hit, FillRule::NonZero).unwrap_or(f64::INFINITY);
        if area <= 1e-6 {
            clip.bounds = Rect::ZERO;
        } else if clip.outline.is_some() || area < clip.bounds.area() - 1e-6 {
            clip.outline = Some(Arc::new(hit));
        }
        clip
    }

    /// Whether part of `bounds` is visible.
    fn shows(&self, bounds: Rect) -> bool {
        let part = self.bounds.intersect(bounds);
        part.area() > 0.0 && self.outline.as_deref().is_none_or(|outline| covers_part_of(outline, FillRule::NonZero, part))
    }
}

/// Whether visible art on `page` has an active opacity mask with a decode failure.
/// The outlines of the clipping paths around the masked object, its bounds and the mask's own
/// clipping determine whether it reaches the page. The probe covers the mask art's painted
/// bounds within the masked object's render bounds and the original raster, using the raster's
/// horizontal and vertical scales.
/// Image-bearing paints, brushes and effects can also cause a mask to fail.
pub fn mask_drops_on<'a>(
    doc: &Document,
    art: impl Iterator<Item = &'a Node>,
    page: Rect,
    raster: Rect,
    scale: (f64, f64),
    opts: &vectorcraft_render::RenderOptions,
) -> Result<bool> {
    use std::ops::ControlFlow::{Break, Continue};

    fn walk_visible<B>(
        n: &Node,
        clip: &ClippedPage,
        (symbols, font_doc, placed_xf): (&vectorcraft_doc::SymbolBoxes, &Document, Affine),
        (skip_templates, mut grid): (bool, effects::PixelGrid),
        f: &mut impl FnMut(&Node, &ClippedPage, &Document) -> std::ops::ControlFlow<B>,
        expand: &mut impl FnMut(&Node, &ClippedPage, Affine) -> std::ops::ControlFlow<B, Option<Node>>,
        (depth, placed_depth, inline_depth): (usize, usize, u32),
    ) -> std::ops::ControlFlow<B> {
        if !n.visible || (skip_templates && n.is_template()) || clip.is_empty() || depth >= vectorcraft_doc::depth::MAX_DRAWN_DEPTH {
            return Continue(());
        }
        f(n, clip, font_doc)?;
        let mut clip = clip.clone();
        if let Some(mask) = n.extras().mask.as_ref().filter(|m| !m.disabled && m.clip && !m.invert)
            && let Some(bounds) = vectorcraft_render::painted_bounds_with(symbols, &mask.art).filter(finite)
        {
            clip = clip.within(bounds);
        }
        if clip.is_empty() {
            return Continue(());
        }
        if has_effects(n) {
            let bounds = n.visual_bounds_with(symbols).filter(finite);
            let bounds = bounds.map(|bounds| (bounds, effects_bounds(symbols, n, bounds)));
            clip = ClippedPage::under_effects(bounds.map_or(clip.bounds, |bounds| effects_source(n, clip.bounds, bounds, grid)));
            if let Some((_, whole)) = bounds {
                grid = effects_grid(&effects::raster_effects_of(&n.appearance.effects, n.id.0), whole, grid);
            }
        }
        let placed = matches!(n.kind, NodeKind::PlacedDocument(_));
        let inline = matches!(n.kind, NodeKind::Text(_));
        if (placed && placed_depth >= vectorcraft_doc::placed_document::MAX_DEPTH) || (inline && inline_depth >= vectorcraft_doc::MAX_INLINE_DEPTH) {
            return Continue(());
        }
        if let Some(art) = expand(n, &clip, placed_xf)? {
            let read = match &n.kind {
                NodeKind::PlacedDocument(p) => p.art_read(Some(symbols.document())).0,
                _ => None,
            };
            let _lent = read.as_ref().map(|read| vectorcraft_text::FontDb::global().lend_document_composite_fonts(&read.doc.composite_fonts));
            let font_doc = read.as_ref().map_or(font_doc, |read| read.doc.as_ref());
            // Expanded art carries the placement. The symbol definitions it refers to stay in the
            // placed file's coordinates, so their unlinked masks are moved when they are expanded.
            let placed_xf = match (&n.kind, read.as_ref()) {
                (NodeKind::PlacedDocument(p), Some(read)) => p.art_xf(read.frame).unwrap_or(placed_xf),
                _ => placed_xf,
            };
            let depths = (depth + 1, placed_depth + usize::from(placed), inline_depth + u32::from(inline));
            return walk_visible(&art, &clip, (symbols, font_doc, placed_xf), (skip_templates, grid), f, expand, depths);
        }
        // A compound paints its combined path with the compound's own appearance and mask.
        if evaluates_children(n) || matches!(n.kind, NodeKind::Compound { .. }) {
            return Continue(());
        }
        let members = n.children().map_or(&[][..], Vec::as_slice);
        let mut children = members.iter().chain(&[]);
        if n.clips() {
            let Some((path, clipped)) = vectorcraft_doc::split_clipping_path(members) else { return Continue(()) };
            children = clipped;
            // The clipping path can paint outside its own outline.
            walk_visible(path, &clip, (symbols, font_doc, placed_xf), (skip_templates, grid), f, expand, (depth + 1, placed_depth, inline_depth))?;
            let Some((outline, rule)) = effects::clip_outline(path) else { return Continue(()) };
            clip = clip.clipped_by(&PathData::from_bezpath(&outline), rule);
        }
        if clip.is_empty() {
            return Continue(());
        }
        for child in children {
            walk_visible(child, &clip, (symbols, font_doc, placed_xf), (skip_templates, grid), f, expand, (depth + 1, placed_depth, inline_depth))?;
        }
        Continue(())
    }

    fn appearance_may_draw_image(appearance: &Appearance) -> bool {
        appearance
            .items
            .iter()
            .any(|i| matches!(i.paint(), Paint::Pattern { .. }) || matches!(i, AppearanceItem::Stroke(s) if s.visible && s.brush.is_some()))
            || !effects::appearance_graphic_symbols(appearance).is_empty()
    }

    // Moves the masks of `n` that did not move with it.
    fn place_masks(n: &mut Node, xf: Affine) -> Result<()> {
        place_unlinked_masks(n, xf, true, &mut TransformedMasks::stopping_when_canceled());
        vectorcraft_doc::cancel::check()?;
        Ok(())
    }

    fn may_draw_image(root: &Node) -> bool {
        matches!(root.kind, NodeKind::Image(_) | NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_))
            || appearance_may_draw_image(&root.appearance)
            || effects::has_painted_plugin_effect(root)
            || matches!(&root.kind, NodeKind::Text(t) if t.runs.iter().any(|r| {
                r.inline.is_some() || matches!(r.style.fill, Paint::Pattern { .. }) || matches!(r.style.stroke, Paint::Pattern { .. })
            }))
            || root.type_path_shape().is_some_and(|path| may_draw_image(&path))
            || root.extras().mask.as_ref().is_some_and(|m| !m.disabled && may_draw_image(&m.art))
            || root.children().into_iter().flatten().any(|child| child.visible && may_draw_image(child))
    }

    fn has_image_mask<'a>(
        symbols: &vectorcraft_doc::SymbolBoxes<'a>,
        def: &'a vectorcraft_doc::Symbol,
        cache: &mut HashMap<&'a str, bool>,
    ) -> Result<bool> {
        vectorcraft_doc::cancel::check()?;
        if let Some(&has_mask) = cache.get(def.name.as_str()) {
            return Ok(has_mask);
        }
        // Visit each definition once, including definitions without masks and cyclic references.
        let mut visited = HashSet::from([def.name.as_str()]);
        let mut pending = vec![def.art.as_ref()];
        while let Some(n) = pending.pop() {
            vectorcraft_doc::cancel::check()?;
            if n.extras().mask.as_ref().is_some_and(|m| !m.disabled && may_draw_image(&m.art)) || matches!(n.kind, NodeKind::PlacedDocument(_)) {
                cache.insert(def.name.as_str(), true);
                return Ok(true);
            }
            for symbol in referenced_symbols(n).filter(|symbol| visited.insert(*symbol)) {
                match cache.get(symbol) {
                    Some(true) => {
                        cache.insert(def.name.as_str(), true);
                        return Ok(true);
                    }
                    Some(false) => {}
                    None => {
                        if let Some(nested) = symbols.symbol(symbol) {
                            pending.push(nested.art.as_ref());
                        }
                    }
                }
            }
            pending.extend(n.children().into_iter().flatten().map(Arc::as_ref));
        }
        // Every reachable definition was checked, so each is known to contain no image mask.
        cache.extend(visited.into_iter().map(|name| (name, false)));
        Ok(false)
    }

    fn referenced_symbols(n: &Node) -> impl Iterator<Item = &str> {
        let instance = match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => Some(symbol.as_str()),
            _ => None,
        };
        let runs = match &n.kind {
            NodeKind::Text(t) => t.runs.as_slice(),
            _ => &[],
        };
        instance.into_iter().chain(runs.iter().filter_map(|r| r.inline.as_ref().map(|i| i.symbol.as_str())))
    }

    fn evaluates_children(n: &Node) -> bool {
        matches!(n.kind, NodeKind::Repeat(_) | NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Intertwine { .. })
            || (matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) && effects::has_pathfinder(n))
    }

    fn children_have_image_mask<'a>(n: &Node, symbols: &vectorcraft_doc::SymbolBoxes<'a>, cache: &mut HashMap<&'a str, bool>) -> Result<bool> {
        nodes_have_image_mask(n.children().into_iter().flatten().map(Arc::as_ref), symbols, cache)
    }

    fn nodes_have_image_mask<'a, 'b>(
        nodes: impl Iterator<Item = &'b Node>,
        symbols: &vectorcraft_doc::SymbolBoxes<'a>,
        cache: &mut HashMap<&'a str, bool>,
    ) -> Result<bool> {
        let mut pending: Vec<_> = nodes.collect();
        while let Some(child) = pending.pop() {
            vectorcraft_doc::cancel::check()?;
            if child.extras().mask.as_ref().is_some_and(|m| !m.disabled && may_draw_image(&m.art))
                || matches!(child.kind, NodeKind::PlacedDocument(_))
            {
                return Ok(true);
            }
            for symbol in referenced_symbols(child) {
                if let Some(def) = symbols.symbol(symbol)
                    && has_image_mask(symbols, def, cache)?
                {
                    return Ok(true);
                }
            }
            pending.extend(child.children().into_iter().flatten().map(Arc::as_ref));
        }
        Ok(false)
    }

    // Mount the resources used by placed artwork under their private names.
    vectorcraft_doc::cancel::check()?;
    // Name the brush owners in mounted resources, expanded art and rendered copies.
    let _brushes = vectorcraft_doc::placed_document::BrushOwners::name();
    let mounted = doc.with_bitmap_placed_art().0;
    let doc = mounted.as_ref();
    vectorcraft_doc::cancel::check()?;
    let probe = |art: Arc<Node>, bounds: Rect, font_doc: &Document| -> std::ops::ControlFlow<Result<bool>> {
        let mut tmp = doc.clone();
        tmp.composite_fonts = font_doc.composite_fonts.clone();
        let mut layer = Node::layer(NodeId(u64::MAX), "mask", vectorcraft_doc::LayerColor::Preset(0));
        if let Some(children) = layer.children_mut() {
            children.push(art);
        }
        tmp.layers = vec![Arc::new(layer)];
        let scale = (scale.0.min(raster_scale(bounds, scale.0 * 72.0)), scale.1.min(raster_scale(bounds, scale.1 * 72.0)));
        let width = (bounds.width() * scale.0).ceil().max(1.0) as u32;
        let height = (bounds.height() * scale.1).ceil().max(1.0) as u32;
        let view = Affine::scale_non_uniform(scale.0, scale.1) * Affine::translate((-bounds.x0, -bounds.y0));
        let mut renderer = vectorcraft_render::Renderer::new();
        let failed = vectorcraft_render::decode_failures();
        renderer.render(&tmp, width, height, view, opts);
        if let Err(e) = vectorcraft_doc::cancel::check() {
            return Break(Err(e.into()));
        }
        if vectorcraft_render::decode_failures() > failed { Break(Ok(true)) } else { Continue(()) }
    };

    let symbols = doc.symbol_boxes();
    let mut image_masks = HashMap::new();
    let mut expanded_nodes = 0_u64;
    let mut expand = |n: &Node, clip: &ClippedPage, placed_xf: Affine| -> std::ops::ControlFlow<Result<bool>, Option<Node>> {
        if let NodeKind::PlacedDocument(p) = &n.kind {
            if !craft_geom::union_opt(reach(n), n.visual_bounds_with(&symbols)).is_some_and(|b| clip.shows(b)) {
                return Continue(None);
            }
            if let Err(e) = vectorcraft_doc::cancel::check() {
                return Break(Err(e.into()));
            }
            let (Some(read), _) = p.art_read(Some(doc)) else { return Continue(None) };
            match nodes_have_image_mask(std::iter::once(read.art.as_ref()), &read.doc.symbol_boxes(), &mut HashMap::new()) {
                Ok(false) => return Continue(None),
                Err(e) => return Break(Err(e)),
                Ok(true) => {}
            }
            let mut left = usize::try_from(vectorcraft_doc::MAX_SYMBOL_NODES.saturating_sub(expanded_nodes)).unwrap_or(usize::MAX);
            if left == 0 {
                return Continue(None);
            }
            let before = left;
            // Use the same placed artwork and resource names as flattening coverage.
            let reserve = |count| vectorcraft_doc::live::reserve_placement_work(|| count);
            let hooks = vectorcraft_doc::live::Hooks { symbols: Some(doc), reserve: Some(&reserve), ..Default::default() };
            let placed = vectorcraft_doc::live::expanded_group_charged(n, hooks, &mut left);
            expanded_nodes += (before - left) as u64;
            if let Err(e) = vectorcraft_doc::cancel::check() {
                return Break(Err(e.into()));
            }
            let Some((art, _)) = placed else { return Continue(None) };
            return match children_have_image_mask(&art, &symbols, &mut image_masks) {
                Ok(true) => Continue(Some(art)),
                Ok(false) => Continue(None),
                Err(e) => Break(Err(e)),
            };
        }
        if let NodeKind::Text(t) = &n.kind {
            let mut masked = HashSet::new();
            for symbol in referenced_symbols(n) {
                if let Some(def) = symbols.symbol(symbol) {
                    match has_image_mask(&symbols, def, &mut image_masks) {
                        Ok(true) => {
                            masked.insert(symbol);
                        }
                        Ok(false) => {}
                        Err(e) => return Break(Err(e)),
                    }
                }
            }
            if masked.is_empty()
                || expanded_nodes >= vectorcraft_doc::MAX_SYMBOL_NODES
                || !craft_geom::union_opt(reach(n), n.visual_bounds_with(&symbols)).is_some_and(|b| clip.shows(b))
            {
                return Continue(None);
            }
            let resolved = doc.inline_resolved(t);
            let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &resolved);
            if let Err(e) = vectorcraft_doc::cancel::check() {
                return Break(Err(e.into()));
            }
            let mut children = Vec::new();
            for inline in &layout.inlines {
                if let Err(e) = vectorcraft_doc::cancel::check() {
                    return Break(Err(e.into()));
                }
                let Some(run) = resolved.runs.get(inline.run).and_then(|r| r.inline.as_ref()) else { continue };
                if !masked.contains(run.symbol.as_str()) {
                    continue;
                }
                let Some(def) = symbols.symbol(&run.symbol) else { continue };
                let count = def.art.count_with_masks() as u64;
                if expanded_nodes.saturating_add(count) > vectorcraft_doc::MAX_SYMBOL_NODES {
                    break;
                }
                // Inline artwork follows the glyph placement, including stroke scaling.
                let mut art = (*def.art).clone();
                doc.inline_placement(&run.symbol, resolved.xf * inline.xf).place(&mut art);
                if placed_xf != Affine::IDENTITY
                    && let Err(e) = place_masks(&mut art, placed_xf)
                {
                    return Break(Err(e));
                }
                art.visible = true;
                expanded_nodes += count;
                children.push(Arc::new(art));
            }
            return Continue(Some(Node::group(n.id, children)));
        }
        if evaluates_children(n) {
            match children_have_image_mask(n, &symbols, &mut image_masks) {
                Ok(false) => return Continue(None),
                Err(e) => return Break(Err(e)),
                Ok(true) => {}
            }
            if !craft_geom::union_opt(reach(n), n.visual_bounds_with(&symbols)).is_some_and(|b| clip.shows(b)) {
                return Continue(None);
            }
            if let Err(e) = vectorcraft_doc::cancel::check() {
                return Break(Err(e.into()));
            }
            let mut left = usize::try_from(vectorcraft_doc::MAX_SYMBOL_NODES.saturating_sub(expanded_nodes)).unwrap_or(usize::MAX);
            if left == 0 {
                return Continue(None);
            }
            let before = left;
            let placed = vectorcraft_doc::live::with_placement_work(&mut left, || {
                let hook = |c: &Node| effects::outline_object(Some(doc), c);
                let children = effects::pathfinder_children(Some(doc), n, Some(&hook))
                    .unwrap_or_else(|| effects::expand_live_for_drawing(Some(doc), n).into_iter().map(Arc::new).collect());
                let art = Node::group(n.id, children);
                let count = art.count_with_masks();
                (art, count)
            });
            expanded_nodes += (before - left) as u64;
            if let Err(e) = vectorcraft_doc::cancel::check() {
                return Break(Err(e.into()));
            }
            return Continue(placed.map(|(art, _)| art));
        }
        let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return Continue(None) };
        if let Err(e) = vectorcraft_doc::cancel::check() {
            return Break(Err(e.into()));
        }
        if !craft_geom::union_opt(reach(n), n.visual_bounds_with(&symbols)).is_some_and(|b| clip.shows(b)) {
            return Continue(None);
        }
        let Some(def) = symbols.symbol(symbol) else { return Continue(None) };
        match has_image_mask(&symbols, def, &mut image_masks) {
            Ok(false) => return Continue(None),
            Err(e) => return Break(Err(e)),
            Ok(true) => {}
        }
        // Place symbol art with its overrides, masks and clipping groups in document coordinates.
        let count = def.art.count_with_masks() as u64;
        if expanded_nodes.saturating_add(count) > vectorcraft_doc::MAX_SYMBOL_NODES {
            return Continue(None);
        }
        let mut placed = vectorcraft_render::instance_art(&def.art, n);
        let placed = if let Some(map) = doc.symbol_slice_map(symbol, *xf) {
            let most = map.most_placed(&placed, doc);
            vectorcraft_doc::charge_symbol_art(&mut expanded_nodes, most, || {
                let art = map.place(&placed, doc);
                let count = art.count_with_masks() as u64;
                (art, count)
            })
        } else {
            vectorcraft_doc::charge_symbol_art(&mut expanded_nodes, count, || {
                placed.transform(*xf, false);
                (placed, count)
            })
        };
        if let Err(e) = vectorcraft_doc::cancel::check() {
            return Break(Err(e.into()));
        }
        let Some(mut art) = placed else { return Continue(None) };
        // Inside a placed file, the unlinked masks of the definition are drawn with the placement.
        if placed_xf != Affine::IDENTITY
            && let Err(e) = place_masks(&mut art, placed_xf)
        {
            return Break(Err(e));
        }
        // The placed root draws regardless of the definition root's visibility.
        art.visible = true;
        Continue(Some(art))
    };
    let mut check_mask = |n: &Node, clip: &ClippedPage, font_doc: &Document| {
        let Some(mask) = n.extras().mask.as_ref().filter(|m| !m.disabled && may_draw_image(&m.art)) else { return Continue(()) };
        let mask_bounds = vectorcraft_render::painted_bounds_with(&symbols, &mask.art).filter(finite);
        let Some(node_bounds) = craft_geom::union_opt(reach(n), n.visual_bounds_with(&symbols)).filter(|b| {
            let shown = mask_bounds.filter(|_| mask.clip && !mask.invert).map_or(*b, |bounds| b.intersect(bounds));
            clip.shows(shown)
        }) else {
            return Continue(());
        };
        if let Err(e) = vectorcraft_doc::cancel::check() {
            return Break(Err(e.into()));
        }
        let Some(bounds) = mask_bounds else {
            return Continue(());
        };
        if !(scale.0.is_finite() && scale.0 > 0.0 && scale.1.is_finite() && scale.1 > 0.0) {
            return Break(Ok(true));
        }
        // The renderer evaluates the mask in an offscreen context sized to the object,
        // with a two-pixel margin for antialiasing and bounds rounded to raster pixels.
        let node_bounds = vectorcraft_render::painted_bounds_with(&symbols, n).filter(finite).unwrap_or(node_bounds);
        let view = Affine::scale_non_uniform(scale.0, scale.1) * Affine::translate((-raster.x0, -raster.y0));
        let pixels = view.transform_rect_bbox(node_bounds).inflate(2.0, 2.0);
        let pixels = Rect::new(pixels.x0.floor(), pixels.y0.floor(), pixels.x1.ceil(), pixels.y1.ceil());
        let bounds = bounds.intersect(view.inverse().transform_rect_bbox(pixels)).intersect(raster);
        if bounds.area() <= 0.0 {
            return Continue(());
        }
        // Mask art uses document coordinates and its root draws regardless of visibility.
        let mut mask_art = Arc::clone(&mask.art);
        if !mask_art.visible {
            Arc::make_mut(&mut mask_art).visible = true;
        }
        probe(mask_art, bounds, font_doc)
    };
    let shown = ClippedPage::new(raster.intersect(page));
    let grid = effects::PixelGrid { px: 1.0 / scale.0.min(scale.1), line: 72.0 / doc.raster_ppi() };
    for root in art {
        let found =
            walk_visible(root, &shown, (&symbols, doc, Affine::IDENTITY), (opts.skip_templates, grid), &mut check_mask, &mut expand, (0, 0, 0));
        if let Break(result) = found {
            return result;
        }
    }
    Ok(false)
}

/// Whole-document flattening with outline failures and the gradient and page-specific undecoded-image notes
/// restricted to output pages.
pub fn flatten_document_noting_in(doc: &Document, o: &FlattenOptions, regions: &[Rect]) -> Result<(Option<Document>, OutputNotes)> {
    let _brushes = crate::outline::OneBrushLimit::hold();
    let expanded = expand_tiles_noting(doc, o)?;
    let (flat, notes) = flatten_source_noting_in(doc, expanded.as_ref(), o, regions)?;
    Ok((flat.or(expanded.map(|e| e.doc)), notes))
}

fn has_layer_container_transparency(n: &Node) -> bool {
    !n.has_default_transparency() || n.children().into_iter().flatten().any(|c| c.is_layer() && has_layer_container_transparency(c))
}

/// Whether the art that the placed documents of `doc` show has transparency that `o` flattens.
pub fn placed_art_shows_transparency(doc: &Document, o: &FlattenOptions) -> bool {
    let doc = crate::plates::with_brush_art(doc);
    if !doc.has_placed() {
        return false;
    }
    // The files are looked up by their key alone below: in what this document mounts here.
    let _reads = doc.nest_placed_reads();
    inspected_art_shows_transparency(doc.with_placed_art().into_owned(), o)
}

/// Whether strokes of `doc` show transparency that `o` flattens because of the brushes they are
/// painted with. The art of the document is inspected only when a stroke in it names a brush that
/// can paint see-through art. `false` for a document that holds placed documents:
/// [`placed_art_shows_transparency`] inspects its own strokes with them.
pub fn brush_art_shows_transparency(doc: &Document, o: &FlattenOptions) -> bool {
    let doc = crate::plates::with_brush_art(doc);
    !doc.has_placed() && names_see_through_brush(&doc, o) && inspected_art_shows_transparency(doc.into_owned(), o)
}

/// Whether the art of the layers of `doc`, as it is painted, has transparency that `o` flattens.
fn inspected_art_shows_transparency(doc: Document, o: &FlattenOptions) -> bool {
    let _brushes = KeptBrushes::join(true);
    let layers = doc.layers.clone();
    layers_show_transparency(&mut Scratch::new(doc, o.clone()), &layers)
}

/// Whether `layers`, inspected in `sc`, show transparency that its options flatten. Art past the object
/// limit counts: it stays as it is, with the transparency inside it unseen.
pub fn layers_show_transparency(sc: &mut Scratch, layers: &[Arc<Node>]) -> bool {
    let plain: Vec<Node> = layers.iter().map(|l| sc.inspected_art(l)).collect();
    if sc.live_refused || sc.symbols_refused {
        return true;
    }
    sc.inspect_patterns();
    sc.refresh_image_alpha();
    plain
        .iter()
        .any(|plain| sc.o.shows_transparency(&sc.doc, plain) || sc.o.draws_see_through_image(plain) || shows_transparent_tiles(&sc.doc, plain, &sc.o))
}

/// Whether a stroke stored in `doc`, one in symbols, pattern tiles and opacity masks included,
/// names a brush that can paint see-through art ([`can_paint_see_through`]). A stroke with no paint
/// of its own counts: an instance of a dynamic symbol can give it one.
fn names_see_through_brush(doc: &Document, o: &FlattenOptions) -> bool {
    let (lookup, mut seen, mut found) = (BrushLookup::default(), HashSet::new(), false);
    doc.visit_stored(|n, _| {
        for item in stored_items(n) {
            if !found
                && let AppearanceItem::Stroke(s) = item
                && let Some(name) = &s.brush
                && seen.insert((&s.brush_placement, name))
            {
                found = lookup.stroke(doc, s).is_some_and(|b| can_paint_see_through(doc, o, &b));
            }
        }
    });
    found
}

/// The fills and strokes of `n`, and those of the frame or path of type.
pub(super) fn stored_items(n: &Node) -> impl Iterator<Item = &AppearanceItem> {
    let type_path = match &n.kind {
        NodeKind::Text(t) => t.type_path_paint.as_deref(),
        _ => None,
    };
    n.appearance.items.iter().chain(type_path.into_iter().flat_map(|a| &a.items))
}

/// Whether `brush` of `doc` can paint art with transparency that `o` flattens. Symbols, patterns and
/// brushes that its art names, and documents placed in its art, count without a look at what they
/// draw. The paint of the stroke is not considered.
fn can_paint_see_through(doc: &Document, o: &FlattenOptions, brush: &Brush) -> bool {
    match &brush.kind {
        BrushKind::Calligraphic(_) => false,
        // The strands have opacities of their own, even at 100%.
        BrushKind::Bristle(_) => true,
        BrushKind::Scatter(_) | BrushKind::Art(_) | BrushKind::Pattern(_) => brush.art().into_iter().any(|art| {
            let mut named = false;
            art.walk(&mut |n| named |= draws_other_art(n));
            // The canvas draws the art of a brush even when its root is hidden.
            let shown = Node { visible: true, ..art.clone() };
            named || o.shows_transparency(doc, &shown) || o.draws_see_through_image(&shown)
        }),
    }
}

/// Whether visible symbols or pattern tiles in `doc` draw art with transparency that `o`
/// flattens, including instances nested in that art. Each instance is checked with its appearance
/// overrides, stain and Repeater color applied. Unmodified symbol art is checked once per symbol.
/// The first definition of each name is found through a shared name index. A visible effect that
/// draws a symbol already counts as transparency of the object it is on.
pub fn symbol_art_shows_transparency(doc: &Document, o: &FlattenOptions) -> bool {
    if doc.symbols.is_empty() && doc.patterns.is_empty() {
        return false;
    }
    let mut scan = SymbolScan::new(doc, o, vectorcraft_doc::MAX_SYMBOL_NODES);
    if doc.layers.iter().any(|l| scan.draws_transparent_symbol(l)) {
        return true;
    }
    // Walk only pattern tiles reached by the artwork or its symbol definitions. The same
    // symbol scan, memoized definitions and shared node budget apply inside those tiles.
    // Newly encountered pattern references are queued, including nested patterns.
    if scan.patterns_pending.is_empty() && scan.brushes_pending.is_empty() {
        return false;
    }
    let mut patterns = HashMap::new();
    for pattern in &doc.patterns {
        patterns.entry(pattern.name.as_str()).or_insert(pattern);
    }
    // Tiles and brush artwork are drawn through a placement that is not known here.
    scan.geometry_known = false;
    let mut inspected = HashSet::new();
    loop {
        if let Some(name) = scan.patterns_pending.pop() {
            let direct = scan.patterns_direct.contains(&name);
            if !inspected.insert((name.clone(), direct)) {
                continue;
            }
            let Some(pattern) = patterns.get(name.as_str()) else { continue };
            if scan.inspect_pattern(&name, &pattern.art, direct) {
                return true;
            }
        } else if let Some((brush, closed)) = scan.brushes_pending.pop() {
            let art = match &brush.kind {
                vectorcraft_brush::BrushKind::Pattern(p) if closed => {
                    std::iter::once(&p.side).chain([&p.outer_corner, &p.inner_corner].into_iter().flatten()).collect()
                }
                _ => brush.art(),
            };
            scan.pattern_scope = true;
            for art in art {
                let count = art.count_with_masks() as u64;
                if count > scan.nodes_left {
                    return true;
                }
                scan.nodes_left -= count;
                if scan.draws_transparent_symbol(art) {
                    return true;
                }
            }
            scan.pattern_scope = false;
        } else {
            break;
        }
    }

    // Some prepared tile artwork (such as an outlined brush stroke) is transparent even
    // when its stored symbol or stroke is opaque. Keep the existing preparation for this
    // check, but remove unreachable tiles before any of their art can be expanded.
    if scan.patterns_direct.is_empty() && scan.patterns_prepared.is_empty() {
        return false;
    }
    let mut reachable = doc.clone();
    reachable.patterns.retain(|p| scan.patterns_seen.contains(&p.name));
    if !reachable.patterns.iter().any(|p| scan.needs_prepared_pattern(&p.name)) {
        return false;
    }
    let mut scratch = Scratch::new(reachable, o.clone());
    scratch.inspect_patterns();
    scratch.refresh_image_alpha();
    scratch
        .doc
        .patterns
        .iter()
        .filter(|p| scan.needs_prepared_pattern(&p.name))
        .flat_map(|p| &p.art)
        .any(|tile| scratch.o.shows_transparency(&scratch.doc, tile) || scratch.o.draws_see_through_image(tile))
}

/// The state of one [`symbol_art_shows_transparency`] scan.
struct SymbolScan<'a> {
    doc: &'a Document,
    inline_bounds: vectorcraft_doc::InlineBounds<'a>,
    /// The definitions, looked up by name.
    symbols: vectorcraft_doc::SymbolBoxes<'a>,
    o: &'a FlattenOptions,
    /// Results for unmodified symbol art, by symbol name.
    as_defined: HashMap<(String, bool), bool>,
    /// Whether this artwork is examined in the geometry in which it is painted.
    geometry_known: bool,
    /// Pattern tiles encountered in the visible artwork and its symbol definitions.
    patterns_seen: HashSet<String>,
    /// References that the ordinary path/compound fill expansion does not reach.
    patterns_direct: HashSet<String>,
    /// Tiles containing symbol or brush art whose prepared appearance needs checking.
    patterns_prepared: HashSet<String>,
    patterns_pending: Vec<String>,
    /// The current tile and whether nested fills share its unexpanded use.
    current_pattern: Option<String>,
    pattern_scope: bool,
    brushes: BrushLookup,
    brushes_seen: HashSet<(String, Option<Arc<str>>, bool)>,
    brushes_pending: Vec<(Arc<Brush>, bool)>,
    /// The enclosing symbols, to avoid recursive expansion and limit nesting depth.
    path: Vec<String>,
    /// How much more art the scan inspects on cache misses; art past it counts as possibly
    /// transparent.
    nodes_left: u64,
    /// The shallowest index in `path` whose symbol the current check left out, as a recursive
    /// instance or past the nesting limit (index 0); `usize::MAX` when it left out nothing. A
    /// result that left out an enclosing symbol depends on the path and is not cached.
    cut: usize,
}

impl<'a> SymbolScan<'a> {
    fn new(doc: &'a Document, o: &'a FlattenOptions, nodes_left: u64) -> Self {
        Self {
            doc,
            inline_bounds: doc.inline_bounds(),
            symbols: doc.symbol_boxes(),
            o,
            as_defined: HashMap::new(),
            geometry_known: true,
            patterns_seen: HashSet::new(),
            patterns_direct: HashSet::new(),
            patterns_prepared: HashSet::new(),
            patterns_pending: vec![],
            current_pattern: None,
            pattern_scope: false,
            brushes: BrushLookup::default(),
            brushes_seen: HashSet::new(),
            brushes_pending: vec![],
            path: vec![],
            nodes_left,
            cut: usize::MAX,
        }
    }

    fn collect_pattern(&mut self, paint: &Paint, direct: bool) {
        if let Paint::Pattern { pattern, .. } = paint {
            let first = self.patterns_seen.insert(pattern.clone());
            let newly_direct = direct && self.patterns_direct.insert(pattern.clone());
            if first || newly_direct {
                self.patterns_pending.push(pattern.clone());
            }
        }
    }

    fn inspect_pattern(&mut self, name: &str, art: &[Arc<Node>], direct: bool) -> bool {
        self.current_pattern = Some(name.to_owned());
        self.pattern_scope = direct;
        let shows = art.iter().any(|tile| {
            (direct && (self.o.shows_transparency(self.doc, tile) || self.o.draws_see_through_image(tile))) || self.draws_transparent_symbol(tile)
        });
        self.current_pattern = None;
        self.pattern_scope = false;
        shows
    }

    fn mark_prepared_pattern(&mut self) {
        if let Some(name) = &self.current_pattern {
            self.patterns_prepared.insert(name.clone());
        }
    }

    fn needs_prepared_pattern(&self, name: &str) -> bool {
        self.patterns_direct.contains(name) || self.patterns_prepared.contains(name)
    }

    fn collect_node_patterns(&mut self, n: &Node, painted_clip: bool) {
        if !self.doc.patterns.is_empty() {
            for item in &n.appearance.items {
                if !item.visible() || item.paint().is_none() || matches!(item, AppearanceItem::Stroke(s) if s.width <= 0.0) {
                    continue;
                }
                // Ordinary path and compound fills already had their tile expansion pass.
                // Discover symbols inside those tiles, without treating their raw art as a
                // fresh reason to expand them again. Clips, strokes and other uses do not
                // have that pass, nor do symbol or brush definitions.
                let ordinary_fill = matches!(item, AppearanceItem::Fill(_))
                    && matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
                    && !painted_clip
                    && !n.is_clipping_path()
                    && self.path.is_empty()
                    && !self.pattern_scope;
                self.collect_pattern(item.paint(), !ordinary_fill);
                if let AppearanceItem::Stroke(s) = item
                    && let Some(name) = &s.brush
                    && let Some(brush) = self.brushes.stroke(self.doc, s)
                {
                    // Only skip end tiles when the stroke follows known closed geometry.
                    // Effects can change that geometry, so their tiles remain conservative.
                    let closed = self.geometry_known
                        && matches!(&brush.kind, vectorcraft_brush::BrushKind::Pattern(p) if p.start.is_some() || p.end.is_some())
                        && n.extras().mounted_stroke_path.is_none()
                        && n.appearance.effects.is_empty()
                        && item.effects().is_empty()
                        && s.dash.is_none()
                        && matches!(&n.kind, NodeKind::Path { path, .. } if !path.subpaths.is_empty() && path.subpaths.iter().all(|sub| sub.closed))
                        && n.stroke_path().is_some_and(|path| !vectorcraft_brush::pattern_has_open_tracks(&path));
                    self.mark_prepared_pattern();
                    if self.brushes_seen.insert((name.clone(), s.brush_placement.clone(), closed)) {
                        self.brushes_pending.push((brush, closed));
                    }
                }
            }
            if let NodeKind::Text(t) = &n.kind {
                for run in &t.runs {
                    if run.text.is_empty() || run.inline.is_some() {
                        continue;
                    }
                    self.collect_pattern(&run.style.fill, true);
                    if run.style.stroke_width > 0.0 {
                        self.collect_pattern(&run.style.stroke, true);
                    }
                }
            }
        }
    }

    /// [`symbol_art_shows_transparency`] for visible instances in `n` and their symbol art.
    fn draws_transparent_symbol(&mut self, n: &Node) -> bool {
        self.draws_transparent_symbol_at(n, false)
    }

    /// [`Self::draws_transparent_symbol`] for what clipping path `clip` paints ([`Node::clip_paint`]).
    /// A clip group, a symbol instance or a live object paints nothing as a clipping path.
    fn clip_draws_transparent_symbol(&mut self, clip: &Node) -> bool {
        let paint = clip.clip_paint();
        [paint.background, paint.fill, paint.stroke].iter().flatten().any(|part| self.draws_transparent_symbol_at(part, true))
    }

    fn draws_transparent_symbol_at(&mut self, n: &Node, painted_clip: bool) -> bool {
        if !n.visible || matches!(n.kind, NodeKind::Layer { template: true, .. } | NodeKind::Path { guide: true, .. }) {
            return false;
        }
        self.collect_node_patterns(n, painted_clip);
        // A compound paints its combined geometry with its own appearance, not its members' paints.
        if matches!(n.kind, NodeKind::Compound { .. }) {
            return false;
        }
        if self.path.len() >= vectorcraft_doc::depth::MAX_DRAWN_DEPTH {
            self.cut = 0;
            return false;
        }
        if let NodeKind::Text(t) = &n.kind {
            if n.type_path_shape().is_some_and(|shape| self.draws_transparent_symbol_at(&shape, true)) {
                return true;
            }
            if t.runs.iter().any(|run| run.inline.is_some()) {
                let resolved = self.inline_bounds.resolve(t);
                let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &resolved);
                for placed in &layout.inlines {
                    let Some(inline) = resolved.runs.get(placed.run).and_then(|run| run.inline.as_ref()) else { continue };
                    let xf = resolved.xf * placed.xf * self.doc.symbol_natural_xf(&inline.symbol);
                    let instance = Node::new(n.id, NodeKind::SymbolInstance { symbol: inline.symbol.clone(), xf });
                    let known = std::mem::replace(&mut self.geometry_known, false);
                    let shows = self.draws_transparent_symbol(&instance);
                    self.geometry_known = known;
                    if shows {
                        return true;
                    }
                }
            }
        }
        // A Repeater does not paint its boundary.
        if let NodeKind::Repeat(r) = &n.kind {
            return r.repeated().iter().any(|c| self.draws_transparent_symbol(c));
        }
        // The steps of a blend draw the instances and patterns of its hidden keys. Their objects count
        // toward the limit, since a step can hold another blend.
        if let NodeKind::Blend { children, spec } = &n.kind
            && vectorcraft_doc::blend::any_blend_step_from_hidden(children, spec, |step| {
                let count = step.count_with_masks() as u64;
                let fits = count <= self.nodes_left;
                self.nodes_left = self.nodes_left.saturating_sub(count);
                if !fits {
                    return true;
                }
                // The tile expansion pass does not see generated steps.
                let scope = std::mem::replace(&mut self.pattern_scope, true);
                let shows = self.draws_transparent_symbol_at(&step, painted_clip);
                self.pattern_scope = scope;
                shows
            })
        {
            return true;
        }
        let NodeKind::SymbolInstance { symbol: name, xf } = &n.kind else {
            let clip_at = n.clipping_path_index();
            // The pieces of a clipping path are painted like the path.
            return n.children().into_iter().flatten().enumerate().any(|(i, c)| {
                if clip_at == Some(i) { self.clip_draws_transparent_symbol(c) } else { self.draws_transparent_symbol_at(c, painted_clip) }
            });
        };
        let Some(s) = self.symbols.symbol(name) else { return false };
        self.mark_prepared_pattern();
        if let Some(at) = self.path.iter().position(|p| p == name) {
            self.cut = self.cut.min(at);
            return false;
        }
        let changed =
            !n.extras().symbol_overrides.is_empty() || vectorcraft_doc::symbol_overrides::stain(n).is_some() || n.extras().repeater_color.is_some();
        let known = self.geometry_known && *xf == Affine::IDENTITY && self.doc.symbol_nine_slice(name).is_none();
        let key = (name.clone(), known);
        if !changed && let Some(&shows) = self.as_defined.get(&key) {
            return shows;
        }
        if self.nodes_left == 0 {
            return true;
        }
        let count = s.art.count_with_masks() as u64;
        let fits = count <= self.nodes_left;
        self.nodes_left = self.nodes_left.saturating_sub(count);
        if !fits {
            return true;
        }
        // An instance draws the definition root regardless of its visibility.
        let mut drawn = if changed {
            Some(vectorcraft_render::instance_art(&s.art, n))
        } else if !s.art.visible {
            Some((*s.art).clone())
        } else {
            None
        };
        if let Some(art) = &mut drawn {
            art.visible = true;
        }
        let art = drawn.as_ref().unwrap_or(&s.art);
        let at = self.path.len();
        let outer_cut = std::mem::replace(&mut self.cut, usize::MAX);
        let outer_known = std::mem::replace(&mut self.geometry_known, known);
        self.path.push(name.clone());
        let shows = self.o.shows_transparency(self.doc, art) || self.o.draws_see_through_image(art) || self.draws_transparent_symbol(art);
        self.path.pop();
        self.geometry_known = outer_known;
        if !changed && self.cut >= at {
            self.as_defined.insert(key, shows);
        }
        self.cut = self.cut.min(outer_cut);
        shows
    }
}

/// [`flatten_document`] for `doc` whose pattern tile images were expanded already
/// ([`expand_transparent_tile_images`]).
#[cfg(any(test, feature = "test-access"))]
pub fn flatten_expanded(doc: &Document, o: &FlattenOptions) -> Result<Option<Document>> {
    flatten_expanded_noting(doc, o).map(|(d, _)| d)
}

/// The flattened document, and whether a gradient or mesh went into an image.
#[cfg(any(test, feature = "test-access"))]
pub(crate) fn flatten_expanded_noting(doc: &Document, o: &FlattenOptions) -> Result<(Option<Document>, bool)> {
    let mut notes = OutputNotes::default();
    let flat = flatten_expanded_with(doc, &HashSet::new(), o, &mut notes, None, None, None)?;
    Ok((flat, notes.gradients))
}

/// Whole-document flattening with outline failures and the flattened-art, gradient, live-art and
/// page-specific undecoded-image notes limited to output pages.
pub fn flatten_expanded_noting_in(doc: &Document, o: &FlattenOptions, regions: &[Rect]) -> Result<(Option<Document>, OutputNotes)> {
    flatten_source_noting_in(doc, None, o, regions)
}

/// [`flatten_expanded_noting_in`] of `doc`, or of the document its pattern tiles were `expanded`
/// into.
pub fn flatten_source_noting_in(
    doc: &Document,
    expanded: Option<&ExpandedTiles>,
    o: &FlattenOptions,
    regions: &[Rect],
) -> Result<(Option<Document>, OutputNotes)> {
    let mut notes = OutputNotes::default();
    let none = HashSet::new();
    let (doc, tiles) = expanded.map_or((doc, &none), |e| (&e.doc, &e.tiles));
    let flat = flatten_expanded_with(doc, tiles, o, &mut notes, Some(regions), Some(regions), None)?;
    Ok((flat, notes))
}

/// Whether `path` covers part of one of `regions` (`None`: anywhere).
fn shows_on(path: &PathData, regions: Option<&[Rect]>) -> bool {
    let meets = |r: &Rect| path.bounds().is_some_and(|b| b.intersect(*r).area() > 0.0);
    regions.is_none_or(|rs| rs.iter().any(|r| meets(r) && covers_part_of(path, FillRule::NonZero, *r)))
}

/// Whether `path` covers part of `rect`, which its bounds meet. An outline whose contours there are
/// too complex to intersect counts as covering it when one of its edges enters the rectangle.
fn covers_part_of(path: &PathData, rule: FillRule, rect: Rect) -> bool {
    let region = shapes::rectangle(rect);
    let Ok(hit) = intersect((path, rule), (&region, FillRule::NonZero), po::DEFAULT_PRECISION) else {
        return complex_covers_part_of(path, rule, rect);
    };
    po::try_area(&hit, FillRule::NonZero).map_or(true, |area| area > 1e-6)
}

/// The most parts of a rectangle that [`covers_in_parts`] looks at.
const MAX_PARTS: usize = 64;

/// [`covers_part_of`] for a path that is too complex to intersect with `rect`.
fn complex_covers_part_of(path: &PathData, rule: FillRule, rect: Rect) -> bool {
    if let Some(covers) = fills_evenly(path, rule, rect) {
        return covers;
    }
    // Contours outside the rectangle do not affect winding inside it.
    contours_in_bounds(path, rect).is_none_or(|near| covers_in_parts(near, rule, rect, (MAX_SHOWN_PAIRS, MAX_PARTS)))
}

/// Whether `path` covers part of `rect`. A path with more than `pairs` pairs of overlapping edges
/// ([`overlaps_within`]) is looked at in one half of the rectangle and then in the other, each with the
/// contours that reach it, so that art that shows is found without all of its crossings. One part whose
/// contours all reach both of its halves, either way, is looked at whole, as contours that cancel each
/// other can. The path counts as covering the rectangle when there is another such part or more than
/// `parts`.
fn covers_in_parts(path: PathData, rule: FillRule, rect: Rect, (pairs, parts): (usize, usize)) -> bool {
    let mut left = vec![(rect, path)];
    let (mut covered, mut took_whole) = (0.0, false);
    for _ in 0..parts {
        let Some((rect, path)) = left.pop() else { return false };
        if path.is_empty() {
            continue;
        }
        if overlaps_within(&path, pairs).is_none() {
            let middle = rect.center();
            let across = [Rect { x1: middle.x, ..rect }, Rect { x0: middle.x, ..rect }];
            let down = [Rect { y1: middle.y, ..rect }, Rect { y0: middle.y, ..rect }];
            // The longer sides are halved unless every contour reaches both halves.
            let ways = if rect.width() > rect.height() { [across, down] } else { [down, across] };
            let mut near = ways.into_iter().map(|halves| halves.map(|half| (half, contours_in_bounds(&path, half))));
            if let Some(halves) = near.find(|halves| halves.iter().any(|(_, near)| near.is_some())) {
                left.extend(halves.map(|(half, near)| (half, near.unwrap_or_else(|| path.clone()))));
                continue;
            }
            if took_whole {
                return true;
            }
            took_whole = true;
        }
        let hit = intersect((&path, rule), (&shapes::rectangle(rect), FillRule::NonZero), po::DEFAULT_PRECISION);
        covered += hit.and_then(|hit| po::try_area(&hit, FillRule::NonZero)).unwrap_or(f64::INFINITY);
        if covered > 1e-6 {
            return true;
        }
    }
    !left.is_empty()
}

/// How many times a curve is halved to tell whether it enters a rectangle.
const ENTRY_HALVINGS: u32 = 8;

/// Whether `path` fills all of `rect` (true) or none of it (false), as it does when no edge of it
/// enters the rectangle. `None` when an edge does, or runs too close to one side to tell.
fn fills_evenly(path: &PathData, rule: FillRule, rect: Rect) -> Option<bool> {
    let inner = rect.inflate(-1e-6, -1e-6);
    if inner.width() <= 0.0 || inner.height() <= 0.0 {
        return None;
    }
    for subpath in &path.subpaths {
        let edges = (0..subpath.segment_count()).map(|i| subpath.segment(i));
        // A fill closes an open contour with a straight line.
        let ends = subpath.anchors.last().zip(subpath.anchors.first()).filter(|_| !subpath.closed);
        let closing = ends.map(|(last, first)| CubicBez::new(last.p, last.p, first.p, first.p));
        if edges.chain(closing).any(|edge| enters(edge, inner, ENTRY_HALVINGS)) {
            return None;
        }
    }
    Some(craft_geom::hit::fill_contains(&path.to_bezpath(), rule, inner.center()))
}

/// Whether `curve` can enter `rect`, halving it up to `halvings` times to tell. A curve with a
/// coordinate that isn't finite counts.
fn enters(curve: CubicBez, rect: Rect, halvings: u32) -> bool {
    let points = [curve.p0, curve.p1, curve.p2, curve.p3];
    if points.iter().any(|p| !p.is_finite()) || rect.contains(curve.p0) || rect.contains(curve.p3) {
        return true;
    }
    let corners = [(rect.x0, rect.y0), (rect.x1, rect.y0), (rect.x1, rect.y1), (rect.x0, rect.y1)].map(Point::from);
    // The curve stays inside the hull of its points: a direction in which the hull and the rectangle
    // do not overlap keeps the two apart.
    let apart = |normal: Vec2| {
        let span = |points: [Point; 4]| {
            let at = points.map(|p| p.to_vec2().dot(normal));
            (at.into_iter().fold(f64::INFINITY, f64::min), at.into_iter().fold(f64::NEG_INFINITY, f64::max))
        };
        let ((lo, hi), (from, to)) = (span(points), span(corners));
        normal != Vec2::ZERO && (hi <= from || to <= lo)
    };
    let along = curve.p3 - curve.p0;
    let normals = [Vec2::new(1.0, 0.0), Vec2::new(0.0, 1.0), Vec2::new(-along.y, along.x)];
    if normals.into_iter().any(apart) {
        return false;
    }
    let Some(halvings) = halvings.checked_sub(1) else { return true };
    let (first, second) = curve.subdivide();
    enters(first, rect, halvings) || enters(second, rect, halvings)
}

/// The most pairs of an image and an object that [`keeps_images_over_paper`] compares.
const PAPER_CHECKS: usize = if cfg!(test) { 8 } else { 1 << 24 };

/// Returns whether the only see-through art of `doc` is images over bare paper, which the file writes
/// as they look ([`images_over_paper`]), so that a plan would keep every object. This check skips
/// planning, which outlines every stroke. It returns `false` for art whose paint is known only once
/// it is planned: art with geometry effects, live art and type, brush strokes, see-through pattern
/// tiles, and on a plate overprints and blend modes, which show the ink under them. It also returns
/// `false` when the images and the art under them make more than [`PAPER_CHECKS`] pairs. Only the
/// planner classifies images that hold their own pixels or whose keys `o.over_white` has not looked
/// at, so this check returns `false` for them. `pages` are the output pages.
fn keeps_images_over_paper(doc: &Document, o: &FlattenOptions, pages: &[Rect]) -> bool {
    use std::ops::ControlFlow;

    let Some(over_white) = &o.over_white else { return false };
    if o.no_transparency.is_some() {
        return false;
    }
    let (mut images, mut objects) = (0_usize, 0_usize);
    for l in &doc.layers {
        let found = l.try_walk(&mut |n| {
            match &n.kind {
                NodeKind::Image(im) => {
                    // A color mask can show an image of another key.
                    if im.pixels.is_some() || ![&im.key, &doc.shown_image(n, im).key].into_iter().all(|key| over_white.looked_at(key)) {
                        return ControlFlow::Break(());
                    }
                    images += 1;
                }
                NodeKind::Layer { .. } | NodeKind::Group { .. } | NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Mesh(_) => {}
                // Live art, clipping paths included.
                _ => return ControlFlow::Break(()),
            }
            objects += 1;
            ControlFlow::Continue(())
        });
        if found.is_break() {
            return false;
        }
    }
    if images.saturating_mul(objects) > PAPER_CHECKS {
        return false;
    }
    let brushed = |l: &Node| {
        let mut found = false;
        vectorcraft_doc::swatches::walk_with_masks(l, &mut |n| {
            found |= stored_items(n).any(|i| matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some()));
        });
        found
    };
    let plain = |l: &Node| {
        !has_layer_container_transparency(l)
            && !o.shows_transparency(doc, l)
            && !effects::needs_bake(l)
            && !brushed(l)
            && !shows_transparent_tiles(doc, l, o)
            && !(o.plate && (vectorcraft_doc::overprint::any_overprints(l) || reads_backdrop(l)))
    };
    let anywhere = Rect::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY);
    let mut under = vec![];
    doc.layers.iter().filter(|l| l.visible).all(|l| plain(l) && images_over_paper(l, doc, o, anywhere, &mut under))
        && !drawn_art_shows_transparency(doc, o, pages)
}

/// Returns whether output may need to flatten transparency in `doc` with `o`. The check includes pattern fills
/// that can be expanded and counts see-through images even when they could be kept over paper.
pub fn document_shows_transparency(doc: &Document, o: &FlattenOptions, pages: &[Rect]) -> bool {
    let _brushes = crate::outline::OneBrushLimit::hold();
    let doc = doc.without_template_layers_for_output();
    let drawn = without_clear_art(&doc);
    has_transparent_tile_images(&drawn, o) || expanded_art_shows_transparency(&drawn, o, pages)
}

/// Returns whether art whose pattern fills have already been expanded may need transparency flattening.
fn expanded_art_shows_transparency(doc: &Document, o: &FlattenOptions, pages: &[Rect]) -> bool {
    doc.layers
        .iter()
        .any(|l| (o.no_transparency.is_some() && has_layer_container_transparency(l)) || o.shows_transparency(doc, l) || o.draws_see_through_image(l))
        || drawn_art_shows_transparency(doc, o, pages)
}

/// The flattening of `doc`, with outline failures and the gradient and gap notes limited to `regions`
/// and the page-specific notes on flattened art, on undecoded images, on the inks of outlined strokes, on live
/// art and on art nested too deep limited to `note_regions` (each anywhere when `None`). The groups `tiles` of `doc` hold the
/// pattern tiles that replaced the filled shapes of the source ([`ExpandedTiles`]) and count as
/// flattened art. `art` takes all of that art.
fn flatten_expanded_with(
    doc: &Document,
    tiles: &HashSet<NodeId>,
    o: &FlattenOptions,
    notes: &mut OutputNotes,
    regions: Option<&[Rect]>,
    note_regions: Option<&[Rect]>,
    art: Option<&mut FlattenedArt>,
) -> Result<Option<Document>> {
    let _brushes = crate::outline::OneBrushLimit::hold();
    // Template layers are not written, but regions made from one and the objects around it would be.
    // The symbol boxes that place other art stay, since the flattened document is written.
    let doc = &*doc.without_template_layers_for_output();
    // Art that draws nothing leaves the art below it as it is, and the file does without it.
    let drawn = without_clear_art(doc);
    let left_out = matches!(&drawn, Cow::Owned(_));
    let doc = &*drawn;
    let mut changed_art = FlattenedArt::default();
    changed_art.add_objects(doc, tiles, o);
    let note_flattened = |notes: &mut OutputNotes, changed: FlattenedArt| {
        notes.flattened_on_pages = changed.shows_on(note_regions);
        notes.flattened = notes.flattened_on_pages || changed.shows_on(None);
        if let Some(art) = art {
            *art = changed;
        }
    };
    let outlining = o.text_to_outlines || o.strokes_to_outlines || !o.preserve_overprints;
    let needs_flatten = outlining || expanded_art_shows_transparency(doc, o, note_regions.unwrap_or_default());
    if !needs_flatten {
        note_flattened(notes, changed_art);
        return Ok(left_out.then(|| doc.clone()));
    }
    if !outlining && keeps_images_over_paper(doc, o, note_regions.unwrap_or_default()) {
        vectorcraft_doc::cancel::check()?;
        note_flattened(notes, changed_art);
        return Ok(left_out.then(|| doc.clone()));
    }
    let mut d = doc.clone();
    let changed = normalize_layer_transparency(&mut d, o) || left_out;
    let mut roots = vec![];
    // The art of a layer at 0% opacity does not draw, so it covers nothing.
    for l in d.layers.iter().filter(|l| l.visible && l.opacity > 0.0 && !matches!(l.kind, NodeKind::Layer { template: true, .. })) {
        let members = l.children_over_clipping_path().skip(usize::from(l.clipping_path().is_some()));
        roots.extend(members.filter(|c| c.visible && !c.is_guide()).map(|c| c.id));
    }
    // The clipping path of a layer is not among those objects, and flat art in a layer above can cover
    // what it paints. That paint then moves into a group with the art it clips.
    let clip_layers = d.layers.iter().filter(|l| l.visible && l.clips() && l.opacity > 0.0).map(|l| l.id).collect();
    let o = &FlattenOptions { target_clip_layers: clip_layers, ..o.clone() };
    let covered = flattened_clip_layers(&d, &o.target_clip_layers, &roots, o, regions)?;
    if !covered.is_empty() {
        (roots, _) = group_clip_layers(&mut d, roots, &covered);
    }
    let mut plan = plan_noting(&d, &roots, o, true, regions, note_regions, false)?;
    changed_art.extend(plan.flat.iter_mut().flat_map(|f| std::mem::take(&mut f.replaced)));
    let recolored = plan.work.iter().flat_map(|k| &k.opaque).copied().collect();
    changed_art.add_objects(&d, &recolored, o);
    note_flattened(notes, changed_art);
    let images = || plan.flat.iter().flat_map(|f| &f.images);
    let areas = || images().map(|image| &image.area);
    notes.gradients = areas().any(|a| shown_on(&a.gradients, regions, MAX_PAGE_WORK));
    notes.covers_gaps = areas().flat_map(|a| &a.loose).any(|path| shows_on(path, regions));
    notes.spots = plan.mixes_spots(regions);
    notes.undecoded = areas().flat_map(|a| &a.undecoded).any(|path| shows_on(path, note_regions));
    notes.undecoded_anywhere = areas().any(|a| a.undecoded_anywhere);
    if o.makes_ink_images(&d) {
        let rasters = images().filter_map(|image| image.raster.as_ref());
        notes.lost_inks = rasters.filter(|r| r.blob.mime == "image/png").map(raster_bounds).collect();
    }
    if plan.flat.is_empty() && !plan.work.iter().any(|k| k.changes) {
        let live: Vec<_> = plan.work.into_iter().flat_map(|k| k.live).collect();
        notes.note_live(&d, &live, note_regions);
        if changed && o.no_transparency.is_some() {
            for l in &mut d.layers {
                sanitize_container_transparency(Arc::make_mut(l));
            }
            return Ok(Some(d));
        }
        return Ok(left_out.then(|| doc.clone()));
    }
    let mut applied = Applied { pages: note_regions.map(<[Rect]>::to_vec), ..Applied::default() };
    apply(&mut d, &mut vectorcraft_doc::Selection::default(), plan, o, &mut HashSet::new(), &mut applied)?;
    notes.note_live(&d, &applied.live, note_regions);
    notes.live_anywhere |= !applied.unoutlined_clipping_text.is_empty();
    notes.unoutlined_clipping_text = applied.unoutlined_clipping_text.iter().any(|id| live_art_shows(&d, *id, note_regions));
    notes.stroke_inks_lost = applied.inks.lost;
    notes.shifted = applied.inks.shifted;
    notes.stroke_inks_anywhere = applied.inks_elsewhere || applied.inks != InkNotes::default();
    notes.nested = applied.nested;
    notes.nested_anywhere = applied.nested_anywhere;
    if o.no_transparency.is_some() {
        for l in &mut d.layers {
            sanitize_container_transparency(Arc::make_mut(l));
        }
    }
    Ok(Some(d))
}

/// Move layer clipping paint or container transparency that needs flattening into groups, and the
/// art of each visible layer with fills or strokes of its own into groups that they paint
/// ([`painted_apart`]).
fn normalize_layer_transparency(d: &mut Document, o: &FlattenOptions) -> bool {
    let brushes = BrushLookup::default();
    let mut changed = false;
    let knocks = d.layers_in_knockout_page();
    let mut layers = std::mem::take(&mut d.layers);
    for l in &mut layers {
        if o.no_transparency.is_some() {
            if draws_unseen(l, knocks(l.id)) {
                leave_out_unseen_art(Arc::make_mut(l));
                changed = true;
                continue;
            }
        } else {
            // A layer at 0% opacity stays as it is, fills and clipping paint too: its art is not flattened.
            if l.opacity <= 0.0 {
                continue;
            }
            if knocks_out_nothing(l) {
                Arc::make_mut(l).knockout = Knockout::Off;
            }
        }
        changed |= normalize_node_transparency(d, Arc::make_mut(l), o, &brushes, true);
    }
    d.layers = layers;
    changed
}

/// Whether `l`, a layer at the top of the document, is visible at 0% opacity and its art changes nothing:
/// in a knockout page (`in_knockout_page`) that art still removes what is below it ([`draws_nothing`]).
fn draws_unseen(l: &Node, in_knockout_page: bool) -> bool {
    l.visible && !l.is_template() && draws_nothing(l, in_knockout_page)
}

/// Take the art of `l`, a layer that [`draws_unseen`] or a sublayer at 0% opacity, out of it, with its
/// transparency, fills, strokes and clipping. A file without transparency can't hold that art, and
/// flattened with the art below, it would make flat art of that too. Ruler guides and hidden objects stay.
pub(super) fn leave_out_unseen_art(l: &mut Node) {
    if let Some(children) = l.children_mut() {
        children.retain(|c| c.is_ruler_guide() || !c.visible);
    }
    l.set_clips(false);
    clear_transparency(l);
}

/// Whether the own fills and strokes of layer `n` paint: art that only they paint can lie under a
/// see-through object, so the layer's art moves into groups that they paint
/// ([`normalize_own_transparency`]).
pub(super) fn paints_its_art(n: &Node) -> bool {
    n.visible && !n.is_template() && n.appearance.items.iter().any(effects::draws)
}

/// Whether Knockout Group of layer `n` is on and does not change its art. A flattening turns it off: art
/// that is flattened over a knockout group is drawn without the art of that group.
pub(super) fn knocks_out_nothing(n: &Node) -> bool {
    n.knockout == Knockout::On && !setting_changes_art(n)
}

/// Whether the look of layer `n` moves into a group that is flattened as one object. In a file
/// without transparency ([`FlattenOptions::no_transparency`]) it does for any look that isn't the
/// default. Otherwise it does for a layer at the top of the document (`top`) that draws and shows
/// transparency of its own, has effects, or whose Isolate Blending or Knockout Group can change
/// how its art looks ([`setting_changes_art`]): the objects flattened are those directly in such
/// layers, so a sublayer is flattened with its own look already.
pub(super) fn flattens_own_look(n: &Node, o: &FlattenOptions, top: bool) -> bool {
    if o.no_transparency.is_some() {
        return !n.has_default_transparency() || n.shows_own_transparency();
    }
    let draws = n.visible && n.opacity > 0.0 && !n.is_template();
    top && draws && (n.shows_own_transparency() || setting_changes_art(n))
}

/// Whether Isolate Blending or Knockout Group of layer `n` can change how its art looks: something in
/// the layer blends with the art below, or shows transparency. Art kept elsewhere
/// ([`draws_other_art`]) can do so unseen. The see-through pixels of an image show the objects below
/// it in a knockout group too, so an image alone does not count, but a piece of a warped image removes
/// what is below all of its outline ([`Node::knockout_outline`]). Guides, and groups and layers that
/// hold only guides, do not count, but the steps that a blend makes from hidden keys and guides do:
/// they draw with the opacity and blend modes of the keys. Strokes without width count if they have a
/// visible effect or gain width in the steps to the next or previous key of a blend. The fills and
/// strokes of the layer itself count as art in it.
fn setting_changes_art(n: &Node) -> bool {
    if !n.isolate && n.knockout != Knockout::On {
        return false;
    }
    // The art and the paint of the layer without its settings, opacity, mask and effects.
    let mut art = Node::group(n.id, n.children().cloned().unwrap_or_default());
    art.appearance = n.appearance.clone();
    art.appearance.effects.clear();
    let left = Cell::new(MAX_STEP_NODES);
    let holds = |counts: &dyn Fn(&Node) -> bool| any_shown(&art, &|m| counts(m) && holds_visible_objects(m), &left);
    (n.isolate && (reads_backdrop_within(&art, &left) || holds(&draws_other_art)))
        || (n.knockout == Knockout::On
            && holds(&|m| without_empty_strokes(m).shows_own_transparency() || m.knockout_outline().is_some() || draws_other_art(m)))
}

/// Whether the steps of a blend in `n` draw art that `counts` accepts from objects that its keys hide
/// ([`vectorcraft_doc::blend::blend_steps_from_hidden`]). True too when the steps hold more than
/// [`MAX_STEP_NODES`] objects: the steps of blends inside others multiply.
pub(super) fn hidden_keys_draw(n: &Node, counts: &dyn Fn(&Node) -> bool) -> bool {
    fn draws(n: &Node, counts: &dyn Fn(&Node) -> bool, left: &mut usize) -> bool {
        if !n.visible || matches!(n.kind, NodeKind::Compound { .. }) {
            return false;
        }
        if let NodeKind::Blend { children, spec } = &n.kind
            && vectorcraft_doc::blend::any_blend_step_from_hidden(children, spec, |step| {
                let count = step.count_with_masks();
                let fits = count <= *left;
                *left = left.saturating_sub(count);
                !fits || counts(&step) || draws(&step, counts, left)
            })
        {
            return true;
        }
        let clip_at = n.clipping_path_index();
        n.children().into_iter().flatten().enumerate().any(|(i, c)| {
            if clip_at != Some(i) {
                return draws(c, counts, left);
            }
            // Only a group of clipping path pieces can paint a blend as part of the clip paint.
            if !matches!(c.kind, NodeKind::Group { clip: false, .. }) || !c.extras().clip_pieces {
                return false;
            }
            let paint = c.clip_paint();
            paint.fill.iter().chain(paint.stroke.iter()).any(|part| draws(part, counts, left))
        })
    }
    let mut left = MAX_STEP_NODES;
    draws(n, counts, &mut left)
}

/// Most objects that [`hidden_keys_draw`], [`reads_backdrop`], [`setting_changes_art`],
/// [`shows_overprint`] and [`crate::spots`] look at in the steps of blends.
pub(super) const MAX_STEP_NODES: usize = 1_000_000;

/// Whether `counts` holds for `n` or an object it draws. The walk skips compound path members and
/// skips hidden objects and guides except where a step of a blend draws them. True too when the steps
/// hold more than `left` objects ([`any_drawn_member`]).
fn any_shown(n: &Node, counts: &dyn Fn(&Node) -> bool, left: &Cell<usize>) -> bool {
    n.visible
        && !n.is_guide()
        && (counts(n) || (!matches!(n.kind, NodeKind::Compound { .. }) && any_drawn_member(n, |c| any_shown(c, counts, left), left)))
}

/// Whether `counts` holds for a member of `n`. The hidden objects and guides in the keys of a blend, and
/// the painted strokes without width in them, count as the steps draw them: a step can give such a stroke
/// a width, and can take its other settings from the other key. The boundary of a Repeater does not draw.
/// True too when the steps hold more than `left` objects.
pub(super) fn any_drawn_member(n: &Node, counts: impl Fn(&Node) -> bool, left: &Cell<usize>) -> bool {
    /// Whether `holds` accepts a stroke of `key` or of a member of a group. A step copies the blends in its
    /// keys as they are, and those look at their own keys.
    fn has_stroke(key: &Node, holds: fn(&vectorcraft_doc::StrokeLayer) -> bool) -> bool {
        key.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if holds(s)))
            || matches!(&key.kind, NodeKind::Group { children, .. } if children.iter().any(|child| has_stroke(child, holds)))
    }

    let (keys, spec) = match &n.kind {
        NodeKind::Blend { children, spec } => (children, spec),
        NodeKind::Repeat(repeat) => return repeat.repeated().iter().any(|source| counts(source)),
        _ => return n.children().into_iter().flatten().any(|member| counts(member)),
    };
    // Matched rows can borrow width from a hidden stroke or, for a pattern, an unpainted stroke.
    let gives_width = keys.iter().any(|key| has_stroke(key, |s| s.width > 0.0));
    let gains_width = |key: &&Arc<Node>| has_stroke(key, |s| s.width <= 0.0 && s.visible && !s.paint.is_none());
    let gaining: HashSet<*const Node> = keys.iter().filter(|_| gives_width).filter(gains_width).map(Arc::as_ptr).collect();
    keys.iter().any(|key| counts(key))
        || vectorcraft_doc::blend::any_blend_step_from_undrawn(
            keys,
            spec,
            |m| !m.visible || m.is_guide() || gaining.contains(&std::ptr::from_ref(m)),
            |_| false,
            |step| {
                let count = step.count_with_masks();
                let fits = count <= left.get();
                left.set(left.get().saturating_sub(count));
                !fits || counts(&step)
            },
        )
}

/// Whether object `n` draws art kept elsewhere: that of a symbol (in type too, as an inline graphic), a
/// placed file, a brush or a pattern. The fills and strokes of characters and of the frame or path
/// of type count. Hidden fills and strokes, and strokes without a width, do not.
fn draws_other_art(n: &Node) -> bool {
    let pattern = |p: &Paint| matches!(p, Paint::Pattern { .. });
    matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::PlacedDocument(_))
        || stored_items(n).filter(|i| effects::paints(i)).any(|i| pattern(i.paint()) || matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some()))
        || matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| {
            r.inline.is_some() || pattern(&r.style.fill) || (r.style.stroke_width > 0.0 && pattern(&r.style.stroke))
        }))
        || n.extras().colorize.as_deref().is_some_and(pattern)
}

/// Whether `n` is a visible object or holds one: an empty layer or group and a guide draw nothing.
/// Compound paths, blends, envelopes and repeats draw art made from the objects in them, which can
/// show when those are hidden or guides.
pub(super) fn holds_visible_objects(n: &Node) -> bool {
    fn has_object(n: &Node) -> bool {
        n.children().is_none_or(|members| members.iter().any(|c| has_object(c)))
    }

    if !n.visible || n.is_guide() {
        return false;
    }
    match &n.kind {
        NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } | NodeKind::Intertwine { children } => {
            children.iter().any(|c| holds_visible_objects(c))
        }
        _ => has_object(n),
    }
}

pub(super) fn clear_transparency(n: &mut Node) {
    n.opacity = 1.0;
    n.blend = BlendMode::Normal;
    n.isolate = false;
    n.knockout = Knockout::Neutral;
    n.knockout_shape = false;
    n.extras_mut().mask = None;
    n.appearance = Appearance::default().into();
}

/// Whether what clipping path `clip` paints ([`Node::clip_paint`]) has a pattern in its appearance
/// items or characters' fills or strokes, a stroke with a brush that can paint see-through art
/// ([`can_paint_see_through`]), or transparency of its own ([`baked_art_shows_transparency`]).
fn clip_paint_may_flatten(d: &Document, clip: &Node, o: &FlattenOptions, brushes: &BrushLookup) -> bool {
    let may = |item: &AppearanceItem| {
        item.visible()
            && match item {
                AppearanceItem::Stroke(s) if s.width <= 0.0 || s.paint.is_none() => false,
                AppearanceItem::Stroke(s) if brushes.stroke(d, s).is_some_and(|b| can_paint_see_through(d, o, &b)) => true,
                _ => matches!(item.paint(), Paint::Pattern { .. }),
            }
    };
    let paint = clip.clip_paint();
    [paint.background, paint.fill, paint.stroke].into_iter().flatten().any(|mut part| {
        remove_empty_strokes(&mut part);
        let mut found = false;
        part.walk(&mut |n| {
            found = found
                || (n.visible
                    && (n.appearance.items.iter().any(may)
                        || matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| {
                            matches!(r.style.fill, Paint::Pattern { .. })
                                || (r.style.stroke_width > 0.0 && matches!(r.style.stroke, Paint::Pattern { .. }))
                        }))));
        });
        found || baked_art_shows_transparency(d, &part, o)
    })
}

/// Borrows `n` or copies it without nonpositive-width strokes that have no visible effect.
/// The filter includes the type path appearance and leaves child nodes alone.
fn without_empty_strokes(n: &Node) -> Cow<'_, Node> {
    let draws = |i: &AppearanceItem| effects::draws_effects(n, i) && i.effects().iter().any(|e| e.visible);
    let empty = |i: &AppearanceItem| matches!(i, AppearanceItem::Stroke(s) if s.width <= 0.0) && !draws(i);
    if !stored_items(n).any(empty) {
        return Cow::Borrowed(n);
    }
    let remove = |a: &mut Appearance| {
        for i in (0..a.items.len()).rev() {
            if empty(&a.items[i]) {
                a.remove_item(i);
            }
        }
    };
    let mut copy = n.clone();
    remove(&mut copy.appearance);
    if let NodeKind::Text(t) = &mut copy.kind
        && let Some(a) = t.type_path_paint.as_deref_mut()
    {
        remove(a);
    }
    Cow::Owned(copy)
}

/// Remove the strokes of `n` and of the art in it that have no width and no effects. They paint
/// nothing, but their opacity counts as transparency.
fn remove_empty_strokes(n: &mut Node) {
    for i in (0..n.appearance.items.len()).rev() {
        if matches!(&n.appearance.items[i], AppearanceItem::Stroke(s) if s.width <= 0.0 && s.effects.is_empty()) {
            n.appearance.remove_item(i);
        }
    }
    for c in n.children_mut().into_iter().flatten() {
        remove_empty_strokes(Arc::make_mut(c));
    }
}

/// Whether `n`, art of `d`, still shows transparency that `o` flattens once the effects that become
/// plain art when the flattening is planned are applied. Those count as transparency while they
/// are live.
fn baked_art_shows_transparency(d: &Document, n: &Node, o: &FlattenOptions) -> bool {
    if !o.shows_transparency(d, n) || !effects::needs_bake(n) {
        return o.shows_transparency(d, n);
    }
    effects::bake_document(&isolated_doc(d, vec![n.clone()]))
        .is_none_or(|baked| baked.layers.iter().any(|l| o.shows_transparency(&baked, l) || shows_see_through_pixels(l, o)))
}

/// `art`, the members of layer `n` of `d`, in the sets that the fills and strokes of `n` can paint one
/// by one with the same look: objects that they paint over each other are in one set, each set in
/// paint order. A see-through object then flattens only its own set. All of `art` in one set when
/// `n` clips or has transparency or effects, paints more than flat colors, or holds a visible object
/// whose reach is not known. Isolated blending and a knockout group act where members overlap, so
/// they allow several sets, but not in a file without transparency
/// ([`FlattenOptions::no_transparency`]).
fn painted_apart(d: &Document, n: &Node, o: &FlattenOptions, art: Vec<Arc<Node>>) -> Vec<Vec<Arc<Node>>> {
    let flat = |i: &AppearanceItem| !effects::paints(i) || matches!(i.paint(), Paint::Solid { .. });
    let whole = n.shows_own_transparency() || (o.no_transparency.is_some() && !n.has_default_transparency());
    if art.len() < 2 || n.clips() || whole || !n.appearance.items.iter().all(flat) {
        return vec![art];
    }
    let symbols = d.symbol_boxes();
    let mut boxes = Vec::with_capacity(art.len());
    for c in &art {
        let mut painted = Node::group(n.id, vec![c.clone()]);
        painted.appearance = n.appearance.clone();
        let b = vectorcraft_render::painted_bounds_with(&symbols, &painted).filter(finite).map(|b| b.inflate(1.0, 1.0));
        if b.is_none() && holds_visible_objects(c) {
            return vec![art];
        }
        boxes.push(b);
    }
    // Only cancelling fails, which stops the plan that follows as well.
    let Ok(sets) = overlapping(&boxes) else { return vec![art] };
    sets.iter().map(|set| set.iter().map(|&i| art[i].clone()).collect()).collect()
}

/// [`normalize_layer_transparency`] of `n` and the layers in it; `top`: `n` is a layer at the top of
/// the document.
fn normalize_node_transparency(d: &mut Document, n: &mut Node, o: &FlattenOptions, brushes: &BrushLookup, top: bool) -> bool {
    let mut changed = false;
    if let Some(children) = n.children_mut() {
        for c in children.iter_mut() {
            if c.is_layer() {
                changed |= normalize_node_transparency(d, Arc::make_mut(c), o, brushes, false);
            }
        }
    }
    changed | normalize_own_transparency(d, n, o, brushes, top)
}

/// [`normalize_node_transparency`] of `n` alone: the layers in it stay as they are.
pub(super) fn normalize_own_transparency(d: &mut Document, n: &mut Node, o: &FlattenOptions, brushes: &BrushLookup, top: bool) -> bool {
    let mut changed = false;
    let is_layer = n.is_layer();
    let clip_at = n.clipping_path_index();

    // The clipping path of a layer is not among the objects flattened, so paint of it that can need
    // flattening, such as a pattern or a see-through stroke, moves into a group with the art it clips.
    let clips_with_paint =
        n.visible && !n.is_template() && n.clipping_path().is_some_and(|clip| clip.visible && clip_paint_may_flatten(d, clip, o, brushes));
    let has_transparency = flattens_own_look(n, o, top);

    // So do the fills and strokes of a layer: art that only they paint can lie under a see-through
    // object of the layer or of one above it, and flat regions hold only what is flattened.
    if is_layer && (has_transparency || clips_with_paint || paints_its_art(n)) {
        let children = n.children().map_or(&[][..], Vec::as_slice);
        // The box of a layer leaves out hidden objects and that of a group does not, so they stay beside
        // the groups: gradients and effects then keep the box they had.
        let (art, beside): (Vec<_>, Vec<_>) =
            children.iter().enumerate().partition(|(i, c)| !c.is_ruler_guide() && (c.visible || clip_at == Some(*i)));
        let owned = |members: Vec<(usize, &Arc<Node>)>| members.into_iter().map(|(_, c)| c.clone()).collect::<Vec<_>>();
        let (art, beside) = (owned(art), owned(beside));

        if art.is_empty() {
            clear_transparency(n);
            n.set_clips(false);
            changed |= has_transparency;
        } else {
            let sets = painted_apart(d, n, o, art);
            let mask = n.extras_mut().mask.take();
            // The random effects of the layer take their shares from its id, which the groups do not have.
            settle_appearance(&mut n.appearance, n.id.0);
            let mut new_children = Vec::with_capacity(sets.len() + beside.len());
            for art in sets {
                let mut g = Node::group(d.alloc_id(), art);
                if clip_at.is_some() {
                    g.set_clips(true);
                }
                g.opacity = n.opacity;
                g.blend = n.blend;
                g.isolate = n.isolate;
                g.knockout = n.knockout;
                g.knockout_shape = n.knockout_shape;
                g.appearance = n.appearance.clone();
                g.extras_mut().mask = mask.clone();
                new_children.push(Arc::new(g));
            }

            n.set_clips(false);
            clear_transparency(n);

            new_children.extend(beside);
            if let Some(ch) = n.children_mut() {
                *ch = new_children;
            }
            changed |= has_transparency;
        }
    } else if is_layer && !n.visible && o.no_transparency.is_some() {
        clear_transparency(n);
    }

    changed
}

/// Group `id` of `art` with the clipping, transparency and appearance of layer `n`, which `n` loses.
fn group_with_look_of(n: &mut Node, id: NodeId, art: Vec<Arc<Node>>) -> Node {
    let mut g = Node::group(id, art);
    g.set_clips(n.clips());
    g.opacity = n.opacity;
    g.blend = n.blend;
    g.isolate = n.isolate;
    g.knockout = n.knockout;
    g.knockout_shape = n.knockout_shape;
    g.appearance = n.appearance.clone();
    g.extras_mut().mask = n.extras_mut().mask.take();
    n.set_clips(false);
    clear_transparency(n);
    g
}

/// Put the art of each layer that `plan` flattens as one object in a group in that layer
/// ([`group_layer_art`]), for the flat art to take the group's place. It takes the place of a
/// sublayer that holds the art of a clipping layer ([`FlattenOptions::clip_layer_groups`]) itself.
pub fn group_flattened_layers(d: &mut Document, plan: &mut Plan, o: &FlattenOptions) -> Result<()> {
    for f in &mut plan.flat {
        for root in f.roots.iter_mut().filter(|root| !o.clip_layer_groups.contains(root)) {
            if d.node(*root).is_some_and(Node::is_layer) {
                let group = group_layer_art(d, *root)?;
                if f.place == *root {
                    f.place = group;
                }
                *root = group;
            }
        }
    }
    Ok(())
}

/// Put the visible art of layer `id` in one group with the layer's clipping, transparency and
/// appearance, which the layer loses. → the group. The guides in the layer and in its sublayers and
/// groups stay in the layer. Hidden art goes above the group, in hidden sublayers that keep the
/// layer's look ([`take_hidden`]).
fn group_layer_art(d: &mut Document, id: NodeId) -> Result<NodeId> {
    let mut layer = d.node(id).cloned().ok_or(EngineError::NoNode(id))?;
    let mut guides = vec![];
    let hidden = take_hidden(d, &mut layer, false, &mut guides).into_iter().map(|mut h| {
        h.visible = false;
        Arc::new(h)
    });
    // Ruler guides are the last children of a layer.
    guides.sort_by_key(|g| g.is_ruler_guide());
    let art = layer.children_mut().map(std::mem::take).unwrap_or_default();
    let g = group_with_look_of(&mut layer, d.alloc_id(), art);
    let group = g.id;
    if let Some(ch) = layer.children_mut() {
        *ch = [Arc::new(g)].into_iter().chain(hidden).chain(guides).collect();
    }
    *d.node_mut(id).ok_or(EngineError::NoNode(id))? = layer;
    Ok(group)
}

/// Take the hidden objects of `layer`, a layer or group, and of its visible sublayers and groups out
/// of it, those of a group that is its clipping path too, and their guides into `guides`. Live
/// objects ([`is_live_group`]) keep all their parts. → a copy of the layer that holds the hidden
/// objects alone, with an unpainted copy of the clipping path of a clipping layer or clip group;
/// nothing without hidden objects. The fills and strokes of a layer paint the region of its clipping
/// path, and of those of the clip groups in it, which the flat art already shows: a copy that clips
/// has none, and the clip groups in a layer that has some, or that is in one that has some
/// (`painted`), go in a second copy without them.
fn take_hidden(d: &mut Document, layer: &mut Node, painted: bool, guides: &mut Vec<Arc<Node>>) -> Vec<Node> {
    let clip_at = layer.clipping_path_index();
    let clips = clip_at.is_some();
    let painted = !clips && (painted || !layer.appearance.items.is_empty());
    // The clipping path with its hidden objects and guides: a guide in a group that clips to where
    // its members overlap leaves nothing to clip by.
    let clipping_path = layer.clipping_path().cloned();
    let children = layer.children_mut().map(std::mem::take).unwrap_or_default();
    let (mut shown, mut hidden, mut clipped) = (vec![], vec![], vec![]);
    for (i, mut c) in children.into_iter().enumerate() {
        let clipping = clip_at == Some(i);
        if !clipping && c.is_guide() {
            guides.push(c);
        } else if !clipping && !c.visible {
            hidden.push(c);
        } else {
            if c.is_layer() || (matches!(c.kind, NodeKind::Group { .. }) && !is_live_group(&c)) {
                for mut copy in take_hidden(d, Arc::make_mut(&mut c), painted, guides) {
                    if clipping {
                        copy.set_clipping_path(false);
                        copy.extras_mut().clip_intersect = false;
                    }
                    let to = if painted && shows_clip(&copy) { &mut clipped } else { &mut hidden };
                    to.push(Arc::new(copy));
                }
            }
            shown.push(c);
        }
    }
    let mut copies = vec![];
    for (mut members, paints) in [(hidden, !clips), (clipped, false)] {
        if members.is_empty() {
            continue;
        }
        // The layer holds nothing here.
        let mut copy = d.reid(layer);
        settle_appearance(&mut copy.appearance, layer.id.0);
        if let Some(clip) = &clipping_path {
            // Nothing to clip by hides the clipped art, as in the compositor.
            let (path, fill_rule) =
                effects::clip_outline(clip).map_or((PathData::default(), FillRule::NonZero), |(path, rule)| (PathData::from_bezpath(&path), rule));
            let mut clip = shape_node(d, path, None);
            if let NodeKind::Path { rule, .. } | NodeKind::Compound { rule, .. } = &mut clip.kind {
                *rule = fill_rule;
            }
            clip.set_clipping_path(true);
            members.push(Arc::new(clip));
        }
        if !paints {
            copy.appearance.items.clear();
            copy.appearance.contents_index = None;
        }
        if let Some(ch) = copy.children_mut() {
            *ch = members;
        }
        copies.push(copy);
    }
    if let Some(ch) = layer.children_mut() {
        *ch = shown;
    }
    copies
}

/// Those of `layers`, clipping layers of `d`, whose clipping path paints something with transparency
/// that `o` flattens, in the tiles of its patterns and the art of its brushes too, less those inside
/// another one. `layers` are in paint order. Fails as [`plan`] does on `regions`.
pub fn see_through_clip_layers(d: &Document, layers: &[NodeId], o: &FlattenOptions, regions: Option<&[Rect]>) -> Result<Vec<NodeId>> {
    let brushes = BrushLookup::default();
    let mut out = vec![];
    for &id in layers {
        let Some(clip) = d.node(id).and_then(Node::clipping_path) else { continue };
        // A layer in one of `out` is flattened with it.
        if d.ancestry(id).is_some_and(|a| a.iter().any(|a| out.contains(a))) || !clip_paint_may_flatten(d, clip, o, &brushes) {
            continue;
        }
        // A pattern or brush counted there can still be opaque: the plan of the path alone tells.
        let mut alone = Node::group(id, vec![clip.clone()]);
        alone.set_clips(true);
        let mut alone = isolated_doc(d, vec![alone]);
        // A failed outline is ignored where the layers around the path hide it, as in the full plan.
        let (opacity, knockout) = enclosing_transparency(d, clip.id);
        for l in &mut alone.layers {
            let l = Arc::make_mut(l);
            l.opacity = opacity;
            l.knockout = if knockout { Knockout::On } else { Knockout::Off };
        }
        if !effects::stroke::without_lobe_fallback(|| plan(&alone, &[id], o, false, regions))?.transparent.is_empty() {
            out.push(id);
        }
    }
    Ok(out)
}

/// Whether solid paint `p`, in any color model and with or without a swatch, shows as white in 8 bits per
/// channel, the depth that the luminance of an opacity mask is taken at.
fn shows_white(p: &Paint) -> bool {
    p.color().is_some_and(|c| c.to_rgb().iter().all(|v| *v >= 254.5 / 255.0))
}

/// Whether an enabled solid white rectangular mask leaves full coverage.
/// With Clip on, the rectangle must cover the element's reach.
fn mask_leaves_full_coverage(mask: &vectorcraft_doc::OpacityMask, reach: Rect) -> bool {
    let art = &mask.art;
    if mask.disabled || mask.invert || !art.visible || !art.has_default_transparency() || !art.appearance.effects.is_empty() {
        return false;
    }
    let mut items =
        art.appearance.items.iter().filter(|i| {
            i.visible() && (!i.paint().is_none() || !i.effects().is_empty() || matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some()))
        });
    let Some(AppearanceItem::Fill(fill)) = items.next() else { return false };
    if items.next().is_some() || !(fill.opacity >= 1.0 && fill.blend == BlendMode::Normal && fill.effects.is_empty() && shows_white(&fill.paint)) {
        return false;
    }
    let NodeKind::Path { path, live: None, guide: false, .. } = &art.kind else { return false };
    let [outline] = path.subpaths.as_slice() else { return false };
    let anchors = outline.anchors.to_vec();
    let [a, b, c, d] = anchors.as_slice() else { return false };
    let bounds = Rect::from_points(a.p, c.p);
    outline.closed
        && finite(&bounds)
        && bounds.area() > 0.0
        && (0..4).all(|i| outline.segment_is_line(i))
        && ((b.p == Point::new(a.p.x, c.p.y) && d.p == Point::new(c.p.x, a.p.y))
            || (d.p == Point::new(a.p.x, c.p.y) && b.p == Point::new(c.p.x, a.p.y)))
        && (!mask.clip || (finite(&reach) && bounds.union(reach) == bounds))
}

/// Whether art at 0% opacity or with a mask that can hide it in clipping layer `id` of `d` knocks out the fill
/// that the clipping path of the layer paints behind it. Nothing flat takes the place of such art where it
/// is clear, so that fill would show there. The frame of clipping type is not knocked out.
fn clear_art_erases_clip_paint(d: &Document, id: NodeId) -> bool {
    let Some((layer, clip)) = d.node(id).and_then(|layer| Some((layer, layer.clipping_path()?))) else { return false };
    let around = own_layers(d, id, None).into_iter().fold(d.in_knockout_page(id), |knockout, a| a.knocks_out(knockout));
    if !layer.knocks_out(around) || clip.clip_paint().fill.is_none() {
        return false;
    }
    let shows = |r: Rect| bounds_in_clip(layer, r).is_some_and(|r| r.area() > 0.0);
    let members = layer.children().into_iter().flatten().filter(|c| c.visible && c.id != clip.id && !c.is_guide());
    let erases = |e: &Node| {
        let bounds = reach(e);
        let hides = |m: &vectorcraft_doc::OpacityMask| !m.disabled && !bounds.is_some_and(|r| mask_leaves_full_coverage(m, r));
        let clear = e.opacity <= 0.0 || e.extras().mask.as_deref().is_some_and(hides);
        e.visible && !e.knockout_shape && clear && bounds.is_none_or(shows)
    };
    members.flat_map(|c| elements_of(c)).any(erases)
}

/// Those of `layers`, clipping layers of `d`, that flatten with the paint of their clipping path when
/// `roots` flatten: the ones [`see_through_clip_layers`] finds, those with clear art that knocks out that
/// paint in a file ([`clear_art_erases_clip_paint`]), and those whose paint the flat art of
/// see-through objects above them would cover, or would cover flat art of objects drawn over it
/// ([`CoveredClips::changed_by_flat_art`]), less those inside another one. `layers` and `roots` are in
/// paint order. Copies of a Repeat whose selected sources are placed before they flatten
/// ([`place_selected_repeat_sources`]) count where they go. Fails as [`plan`] does on `regions`.
pub fn flattened_clip_layers(d: &Document, layers: &[NodeId], roots: &[NodeId], o: &FlattenOptions, regions: Option<&[Rect]>) -> Result<Vec<NodeId>> {
    if layers.is_empty() {
        return Ok(vec![]);
    }
    let painted: Vec<_> = layers.iter().copied().filter(|id| d.node(*id).is_some_and(clip_paints)).collect();
    let mut found: HashSet<NodeId> = see_through_clip_layers(d, layers, o, regions)?.into_iter().collect();
    // In the document the clear art stays as it is instead ([`ClearObjects`]).
    found.extend(painted.iter().copied().filter(|id| !o.in_layers && clear_art_erases_clip_paint(d, *id)));
    let inside = |d: &Document, id: NodeId, found: &HashSet<NodeId>| d.ancestry(id).is_some_and(|a| a.iter().any(|a| *a != id && found.contains(a)));
    let mut placed = None;
    const MAX_ROUNDS: usize = 4;
    for round in 1..=MAX_ROUNDS {
        let others: Vec<_> = painted.iter().copied().filter(|id| !found.contains(id) && !inside(d, *id, &found)).collect();
        if others.is_empty() {
            break;
        }
        // The Repeats in a found layer become part of its flat art and are not placed.
        let outside: Vec<_> = roots.iter().copied().filter(|id| !inside(d, *id, &found)).collect();
        // A Repeat is placed where it is in the paint order, so only layers under a root count.
        let top = outside.last().and_then(|id| d.index_path(*id)).unwrap_or_default();
        let under = others.iter().filter_map(|id| d.index_path(*id)).any(|layer| is_above(&top, &layer));
        let places = under && needs_selected_repeat_placement(d, &outside, o);
        if places && placed.is_none() {
            placed = with_placed_sources(d, &outside, o)?;
        }
        let (art, mut objects, sources_placed) = match placed.as_ref().filter(|_| places) {
            Some((art, copies)) => (art, copies.iter().copied().filter(|id| !inside(art, *id, &found)).collect(), true),
            None => (d, outside, false),
        };
        // Each found layer counts as one object, including the paint of its clipping path.
        objects.extend(found.iter().copied().filter(|id| !inside(d, *id, &found)));
        objects.sort_by_cached_key(|id| art.index_path(*id));
        let covered = covered_clip_layers(art, &others, &objects, o, sources_placed)?;
        if covered.is_empty() {
            break;
        }
        // Selected art between placed copies and the art under them does not keep the two apart, so the
        // plan of placed sources needs all the objects.
        if !sources_placed {
            let joined: HashSet<_> = covered.iter().flat_map(|c| c.objects.iter().map(|&(id, _)| id)).collect();
            objects.retain(|id| joined.contains(id));
        }
        let plan = effects::stroke::without_lobe_fallback(|| {
            if sources_placed { plan_placed_sources(art, &objects, o, false) } else { plan(art, &objects, o, false, regions) }
        })?;
        if !add_clip_layers_under_flat_art(art, &plan.flat, &covered, round == MAX_ROUNDS, &mut found)? {
            break;
        }
    }
    Ok(layers.iter().copied().filter(|id| found.contains(id) && !inside(d, *id, &found)).collect())
}

/// A copy of `d` with the Repeats that hold selected sources in `roots` placed, and the objects that
/// `roots` become there. `None` when a Repeat can't be placed: flattening reports the error if it
/// still has to place it. Fails only when canceled.
fn with_placed_sources(d: &Document, roots: &[NodeId], o: &FlattenOptions) -> Result<Option<(Document, Vec<NodeId>)>> {
    let mut art = d.clone();
    let mut linked = HashSet::new();
    let mut expansion = crate::repeats::RepeatExpansion::new(&mut linked);
    let copies = effects::stroke::without_lobe_fallback(|| place_selected_repeat_sources(&mut art, roots.to_vec(), &mut vec![], o, &mut expansion));
    vectorcraft_doc::cancel::check()?;
    Ok(copies.ok().map(|copies| (art, copies)))
}

/// Adds clipping layers whose paint `flat` covers and reports whether any join.
fn add_clip_layers_under_flat_art(
    d: &Document,
    flat: &[Flat],
    covered: &[CoveredClips],
    whole_components: bool,
    found: &mut HashSet<NodeId>,
) -> Result<bool> {
    let before = found.len();
    let layers = covered.iter().flat_map(|c| c.layers.iter().map(|l| l.id));
    let paths = d.index_paths(flat.iter().flat_map(|f| f.roots.iter().copied()).chain(layers));
    let mut by_root: HashMap<NodeId, Vec<usize>> = HashMap::new();
    for (i, f) in flat.iter().enumerate() {
        for &root in &f.roots {
            by_root.entry(root).or_default().push(i);
        }
    }
    let mut clips = EnclosingClips { outlines: ClipOutlines::default(), left: vectorcraft_doc::MAX_SYMBOL_NODES };
    for c in covered {
        let mut seen = HashSet::new();
        let local = c.objects.iter().filter_map(|(id, _)| by_root.get(id)).flatten().filter(|&&i| seen.insert(i)).map(|&i| &flat[i]);
        let hits = effects::stroke::without_lobe_fallback(|| c.changed_by_flat_art(d, local, &paths, &mut clips))?;
        // The last round takes the remaining layers in each component with a hit.
        if whole_components && !hits.is_empty() {
            found.extend(c.layers.iter().map(|l| l.id));
        } else {
            found.extend(hits);
        }
        vectorcraft_doc::cancel::check()?;
    }
    Ok(found.len() > before)
}

/// Clipping layers and the objects in their overlapping component, in paint order, each with where it
/// can paint.
struct CoveredClips {
    layers: Vec<CoveredClip>,
    objects: Vec<(NodeId, Option<Rect>)>,
}

/// A clipping layer whose clipping path paints under other objects.
struct CoveredClip {
    id: NodeId,
    shown: Rect,
    /// Flat art above the layer has the paint of the clipping path in it.
    drawn_above: bool,
}

/// Areas that an object paints, each with its fill rule.
type PaintPaths = Vec<(PathData, FillRule)>;

/// The clipping paths around the objects of one plan, which its checks share.
struct EnclosingClips {
    outlines: ClipOutlines,
    /// How many live objects the clipping paths may still make.
    left: u64,
}

impl CoveredClips {
    /// The layers whose clipping path looks different once `flat` takes the place of its objects
    /// ([`Flat::place`]): the paint of the path is under flat art above the layer that does not show it as
    /// before ([`Flat::shows_art_under`]) or that holds art from under it, or the paint goes over objects
    /// that flat art below the layer holds and that were drawn over that paint. `paths` has the index
    /// path of each layer and of each root of `flat`. Fails when canceled.
    fn changed_by_flat_art<'a>(
        &self,
        d: &Document,
        flat: impl Iterator<Item = &'a Flat>,
        paths: &IdMap<Vec<usize>>,
        clips: &mut EnclosingClips,
    ) -> Result<Vec<NodeId>> {
        let flat: Vec<_> = flat.filter_map(|f| Some((f, paths.get(&f.place)?))).collect();
        let boxes: HashMap<NodeId, Option<Rect>> = self.objects.iter().copied().collect();
        let mut hit = vec![];
        for l in &self.layers {
            let Some(layer) = paths.get(&l.id) else { continue };
            let paint = d.node(l.id).and_then(Node::clipping_path).map(|c| c.clip_paint()).unwrap_or_default();
            let paints_behind = paint.background.is_some() || paint.fill.is_some();
            // The strokes of the path are over the art in the layer, its fills and type frame under it.
            let over_paint = |id: NodeId| paths.get(&id).is_some_and(|p| if p.starts_with(layer) { paints_behind } else { p > layer });
            let flat = flat.iter().filter_map(|&(f, place)| {
                if is_above(place, layer) {
                    let all_above = || f.roots.iter().all(|id| paths.get(id).is_some_and(|p| is_above(p, layer)));
                    return (!l.drawn_above && !(f.shows_art_under && all_above())).then_some((f, None));
                }
                if place.starts_with(layer) {
                    return None;
                }
                let over = f.roots.iter().filter(|id| over_paint(**id));
                Some((f, Some(over.filter_map(|id| Some((*id, boxes.get(id).copied()??))).collect())))
            });
            if clip_paint_meets_flat_art(d, l, flat, clips)? {
                hit.push(l.id);
            }
        }
        Ok(hit)
    }
}

/// Objects, each with where it can paint.
type Placed = Vec<(NodeId, Rect)>;

/// Whether flat art overlaps the paint of a layer's clipping path, and with objects, whether one of them
/// does too. Fails when canceled.
fn clip_paint_meets_flat_art<'a>(
    d: &Document,
    layer: &CoveredClip,
    flat: impl Iterator<Item = (&'a Flat, Option<Placed>)>,
    clips: &mut EnclosingClips,
) -> Result<bool> {
    let shown = layer.shown;
    let mut paint = None;
    let mut hits = |path: &PathData, rule: FillRule, margin: f64| {
        path.bounds().is_some_and(|b| b.inflate(margin, margin).intersect(shown).area() > 0.0)
            && paint
                .get_or_insert_with(|| clip_paint_paths(d, layer.id))
                .as_ref()
                .is_none_or(|painted| filled_path_overlaps(path, rule, margin, painted))
    };
    for (f, objects) in flat {
        // An image paints up to a pixel past its art.
        let image_margin = 1.0 + f.images.iter().map(|FlatImage { area, .. }| 1.0 / raster_scale(area.rect, area.ppi)).fold(0.0, f64::max);
        let mut meets = objects.is_none();
        for (id, b) in objects.into_iter().flatten() {
            vectorcraft_doc::cancel::check()?;
            if hits(&shapes::rectangle(b.intersect(shown)), FillRule::NonZero, image_margin)
                && object_paint_paths(d, id, clips).is_none_or(|paint| paint.iter().any(|(path, rule)| hits(path, *rule, image_margin)))
            {
                meets = true;
                break;
            }
        }
        if !meets {
            continue;
        }
        for (path, _) in &f.regions {
            vectorcraft_doc::cancel::check()?;
            if hits(path, FillRule::NonZero, 1.0) {
                return Ok(true);
            }
        }
        for FlatImage { area, .. } in &f.images {
            vectorcraft_doc::cancel::check()?;
            let margin = 1.0 + 1.0 / raster_scale(area.rect, area.ppi);
            if hits(&area.outline(), FillRule::NonZero, margin) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// The fill and stroke areas of a clipping path, or no estimate when its paint needs baking.
fn clip_paint_paths(d: &Document, layer: NodeId) -> Option<Vec<(PathData, FillRule)>> {
    if d.ancestry(layer)?.into_iter().filter_map(|id| d.node(id)).any(|n| vectorcraft_doc::live::is_live(n) || has_effects(n)) {
        return None;
    }
    let clip = d.node(layer)?.clipping_path()?;
    path_paint(clip, clip.clip_paint().fill.is_some())
}

/// The fill and stroke areas of object `id` inside its enclosing clips. `None` for objects other
/// than paths, and for paint that needs baking. A refused clip or failed intersection keeps the area.
fn object_paint_paths(d: &Document, id: NodeId, clips: &mut EnclosingClips) -> Option<PaintPaths> {
    if d.ancestry(id)?.into_iter().filter_map(|id| d.node(id)).any(|n| vectorcraft_doc::live::is_live(n) || has_effects(n)) {
        return None;
    }
    let n = d.node(id)?;
    let mut paint = path_paint(n, n.appearance.items.iter().any(|i| matches!(i, AppearanceItem::Fill(_)) && i.visible() && !i.paint().is_none()))?;
    for ancestor in clip_ancestors(d, id) {
        let Some(clip) = clips.outlines.paths.get(d, ancestor).and_then(|id| d.node(id)) else { return Some(vec![]) };
        let outline = clips.outlines.outlines.entry(clip.id).or_insert_with(|| clip_outline_path(clip, &mut clips.left));
        let (outline, clip_rule) = match outline {
            Ok(Some(outline)) => node_path(outline)?,
            Ok(None) => return Some(vec![]),
            Err(_) => continue,
        };
        paint.retain_mut(|(path, rule)| {
            if let Ok(hit) = po::try_boolean_checked(path, *rule, &outline, clip_rule, po::BoolOp::Intersect, po::DEFAULT_PRECISION) {
                *path = hit;
                *rule = FillRule::NonZero;
            }
            !path.is_empty()
        });
    }
    Some(paint)
}

/// The areas of the strokes of path `n`, and with `filled` of its fill. `None` for other objects, and
/// for paint that needs baking.
fn path_paint(n: &Node, filled: bool) -> Option<Vec<(PathData, FillRule)>> {
    if !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
        || has_effects(n)
        || n.children().is_some_and(|children| children.iter().any(|c| !matches!(c.kind, NodeKind::Path { .. }) || has_effects(c)))
        || n.appearance.items.iter().any(|i| {
            i.visible()
                && (matches!(i.paint(), Paint::Pattern { .. })
                    || i.paint().contour_outset() > 0.0
                    || matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some()))
        })
    {
        return None;
    }
    let (path, rule) = node_path(n)?;
    let mut paint = Vec::new();
    for stroke in n.appearance.painted_strokes().filter(|s| s.width > 0.0) {
        paint.push((effects::stroke::written_region(&path, rule, stroke)?, FillRule::NonZero));
    }
    if filled {
        paint.push((path, rule));
    }
    Some(paint)
}

/// Tests a filled path and a band around its boundary for overlap with the clip paint.
fn filled_path_overlaps(path: &PathData, rule: FillRule, margin: f64, paint: &[(PathData, FillRule)]) -> bool {
    let overlaps = |p: &PathData, rule: FillRule| {
        paint.iter().any(|(clip, clip_rule)| {
            !po::try_boolean_checked(p, rule, clip, *clip_rule, po::BoolOp::Intersect, po::DEFAULT_PRECISION).is_ok_and(|hit| hit.is_empty())
        })
    };
    if overlaps(path, rule) {
        return true;
    }
    // Close the contours as a fill does, and allow for antialiasing and outline precision.
    let boundary = PathData::new(path.subpaths.iter().map(|s| s.closed_for_fill()).collect());
    let mut band = StrokeLayer::new(Paint::solid(Color::BLACK), 2.0 * (margin + 0.01));
    band.join = LineJoin::Round;
    effects::stroke::written_region(&boundary, FillRule::NonZero, &band).is_none_or(|band| overlaps(&band, FillRule::NonZero))
}

/// Whether the object at index path `object` is above everything in the layer at `layer`.
fn is_above(object: &[usize], layer: &[usize]) -> bool {
    object > layer && !object.starts_with(layer)
}

/// Those of `layers`, clipping layers of `d`, whose clipping path paints something that flat art of
/// `roots`, objects of `d` in paint order, could cover, or that could cover that flat art. Flat art takes
/// the place of one of the objects that overlap ([`Flat::place`]), so a layer counts when one of the
/// objects that overlap it, or that overlap those, is above it. When `sources_placed` is false, a layer
/// whose clipping path paints only fills is skipped if all such objects overlap art in the layer and
/// none are below it. The plan draws the fills behind that art ([`clipped_by_ancestors`]), without the
/// layer's own fills, strokes and effects, so a layer that has some is not skipped. When
/// `sources_placed` is true, art above can flatten apart from art in the layer
/// ([`split_placed_source_groups`]) and then has no fill in it. Fails only when canceled.
fn covered_clip_layers(d: &Document, layers: &[NodeId], roots: &[NodeId], o: &FlattenOptions, sources_placed: bool) -> Result<Vec<CoveredClips>> {
    let clip = |l: &Node| l.clipping_path().cloned();
    let top = roots.last().and_then(|id| d.index_path(*id));
    let painted_layers: Vec<&Node> = layers
        .iter()
        .filter(|id| top.as_deref().zip(d.index_path(**id)).is_some_and(|(top, l)| is_above(top, &l)))
        .filter_map(|id| d.node(*id))
        .filter(|l| l.visible && !l.is_template() && clip(l).is_some_and(|c| c.visible && crate::placed::clip_paints(&c)))
        .collect();
    if painted_layers.is_empty() {
        return Ok(vec![]);
    }
    let paths = d.index_paths(roots.iter().copied().chain(painted_layers.iter().map(|l| l.id)));
    let path = |id: NodeId| paths.get(&id).map_or(&[][..], Vec::as_slice);
    let symbols = d.symbol_boxes();
    let drawn = |n: &Node| vectorcraft_render::painted_bounds_with(&symbols, n);
    // Art shows only inside the clip groups and clipping layers around it.
    let mut clip_boxes: HashMap<NodeId, Option<Rect>> = HashMap::new();
    let mut in_clips = |id: NodeId, bounds: Option<Rect>| {
        clip_ancestors(d, id).into_iter().fold(bounds, |bounds, c| {
            let shown = *clip_boxes.entry(c).or_insert_with(|| d.node(c).and_then(drawn));
            bounds.zip(shown).map(|(a, b)| a.intersect(b))
        })
    };
    let mut boxes: Vec<Option<Rect>> = roots.iter().map(|id| in_clips(*id, d.node(*id).and_then(drawn))).collect();
    boxes.extend(painted_layers.iter().map(|l| in_clips(l.id, drawn(l))));
    // The margins of [`groups`]: 1 pt for antialiasing, and half of the largest pixel by which an
    // image can reach past its art.
    let extent = boxes.iter().flatten().copied().filter(finite).reduce(|a, b| a.union(b)).unwrap_or_default();
    let ppi = o.line_art_ppi.min(o.gradient_ppi).max(1.0);
    let margin = 1.0 + if o.clips_opaque_images() { 0.5 / raster_scale(extent, ppi) } else { 0.0 };
    boxes.iter_mut().flatten().for_each(|b| *b = b.inflate(margin, margin));
    // Which roots overlap each other, without the paint of the clipping paths between them.
    let art: Vec<Option<Rect>> = roots.iter().map(|id| in_clips(*id, d.node(*id).and_then(painted))).collect();
    let mut set_of: Vec<usize> = (0..roots.len()).map(|i| roots.len() + i).collect();
    for (k, set) in overlapping(&art)?.iter().enumerate() {
        set.iter().for_each(|&i| set_of[i] = k);
    }
    // Art that blends or knocks out above the layer composites with its fills on their own when the flat
    // art keeps its opacity.
    let composites = |id: &NodeId| {
        let knocks_out = || own_layers(d, *id, None).into_iter().fold(d.in_knockout_page(*id), |knockout, a| a.knocks_out(knockout));
        o.preserve_alpha && (d.node(*id).is_some_and(reads_backdrop) || knocks_out())
    };
    let composites: Vec<bool> = roots.iter().map(composites).collect();
    let fills_drawn = |l: &Node, members: &[usize]| {
        if sources_placed || has_effects(l) || l.appearance.items.iter().any(effects::paints) {
            return false;
        }
        if members.iter().any(|&i| composites[i] && is_above(path(roots[i]), path(l.id))) {
            return false;
        }
        let paint = clip(l).map(|c| c.clip_paint()).unwrap_or_default();
        let held: HashSet<usize> = members.iter().filter(|&&i| path(roots[i]).starts_with(path(l.id))).map(|&i| set_of[i]).collect();
        paint.background.is_none()
            && paint.stroke.is_none()
            && members.iter().all(|&i| !is_above(path(roots[i]), path(l.id)) || held.contains(&set_of[i]))
    };
    let mut out = vec![];
    for set in overlapping(&boxes)? {
        // The layers come after the roots.
        let (members, under) = set.split_at(set.partition_point(|&i| i < roots.len()));
        let Some(&top) = members.last() else { continue };
        let under = under.iter().filter_map(|&i| Some((painted_layers.get(i - roots.len())?, boxes[i]?)));
        // Flat art can go below the layer only when one of its objects is there.
        let object_below = |l: &CoveredClip| members.first().is_some_and(|&i| path(roots[i]) < path(l.id));
        let covered = under.filter(|(l, _)| is_above(path(roots[top]), path(l.id)));
        let covered = covered.map(|(l, shown)| CoveredClip { id: l.id, shown, drawn_above: fills_drawn(l, members) });
        let layers: Vec<CoveredClip> = covered.filter(|l| !l.drawn_above || object_below(l)).collect();
        if !layers.is_empty() {
            out.push(CoveredClips { layers, objects: members.iter().map(|&i| (roots[i], boxes[i])).collect() });
        }
    }
    Ok(out)
}

/// Move the visible art of each of `layers`, clipping layers of `d`, into a clip group with the
/// clipping path of the layer, so that what the path paints is flattened with that art. The fills,
/// strokes and effects of the layer move to that group, which they paint as they did the layer: random
/// effects have the shares that the layer takes by its id ([`settle_appearance`]). Hidden objects and
/// paths made into guides, which are not flattened, go into a clip group of their own above it
/// ([`take_unflattened`]), with the layer's effects. A clipping sublayer stands in for a clip group
/// that would hold layers. Ruler guides stay in the layer. → `roots` with each clip group in place of
/// the objects of its layer, in paint order, and each clip group with its layer. The ids of the new
/// objects depend on `d` and `layers` alone.
pub fn group_clip_layers(d: &mut Document, roots: Vec<NodeId>, layers: &[NodeId]) -> (Vec<NodeId>, Vec<(NodeId, NodeId)>) {
    let mut groups = vec![];
    for &id in layers {
        let Some(mut layer) = d.node(id).cloned() else { continue };
        settle_appearance(&mut layer.appearance, id.0);
        let unflattened = take_unflattened(d, &mut layer, false, false);
        let (guides, art): (Vec<_>, Vec<_>) =
            layer.children_mut().map(std::mem::take).unwrap_or_default().into_iter().partition(|c| c.is_ruler_guide());
        let clip_group = |id: NodeId, members: Vec<Arc<Node>>| {
            let mut n = if members.iter().any(|c| c.is_layer()) { Node::new(id, layer.kind.clone()) } else { Node::group(id, vec![]) };
            if n.is_layer() {
                n.name = layer.name.clone();
            }
            if let Some(children) = n.children_mut() {
                *children = members;
            }
            n.set_clips(true);
            Arc::new(n)
        };
        let mut group = clip_group(d.alloc_id(), art);
        let shown = Arc::make_mut(&mut group);
        shown.knockout = layer.knockout;
        shown.appearance = layer.appearance.clone();
        groups.push((group.id, id));
        let mut children = vec![group];
        if !unflattened.is_empty() {
            let mut group = clip_group(d.alloc_id(), unflattened);
            let rest = Arc::make_mut(&mut group);
            rest.appearance = layer.appearance.clone();
            rest.appearance.items.clear();
            rest.appearance.contents_index = None;
            children.push(group);
        }
        children.extend(guides);
        if let Some(l) = d.node_mut(id) {
            l.set_clips(false);
            l.appearance = Default::default();
            if let Some(c) = l.children_mut() {
                *c = children;
            }
        }
    }
    // The art of each layer is in its clip group, and the guide paths of the layer are not flattened.
    let outside = |id: &NodeId| d.ancestry(*id).is_some_and(|a| !a.iter().any(|a| layers.contains(a)));
    let mut roots: Vec<NodeId> = roots.into_iter().filter(outside).chain(groups.iter().map(|(group, _)| *group)).collect();
    roots.sort_by_cached_key(|id| d.index_path(*id));
    (roots, groups)
}

/// Whether `n`, a member of what [`take_unflattened`] takes, clips or shows a sublayer or group that
/// does. A hidden object draws nothing, so what it holds does not count.
fn shows_clip(n: &Node) -> bool {
    n.visible && (n.clips() || (n.is_container() && n.children().into_iter().flatten().any(|c| shows_clip(c))))
}

/// Take the hidden objects and the paths made into guides, which would leave no flat art, out of
/// `layer`, a layer or group of `d`, and out of its visible sublayers and groups → them, those of a
/// sublayer or group in a copy of it. Live objects ([`is_live_group`]) keep all their parts. What
/// clips the objects taken goes on top of them: the unpainted outline of the clipping path of a
/// clipping layer or clip group. Clipping paths and ruler guides stay.
///
/// Where fills or strokes of a sublayer or group paint its members, or those of one around it do
/// (`painted` for the members of `layer`), the members whose clipping paths show ([`shows_clip`]) go
/// apart from the others, without these fills and strokes, which would paint the outlines of the
/// clipping paths with nothing else shown. Each run of members in paint order has a copy of the
/// sublayer or group, with its opacity, blend mode, mask and effects. A sublayer or group with an
/// opacity, blend mode or mask has one copy for all runs instead, and its fills and strokes are on a
/// group around each run that they paint. It keeps a copy for each run when a sublayer or group
/// around it paints them too, when it has effects, or when the runs would nest too deep.
///
/// The effects and fitted gradients of a sublayer or group measure its members, and the box of a group
/// counts hidden objects and guide paths. Where that box is measured (`measured` for the box of
/// `layer`), each object taken that counts in it leaves a copy of itself, which draws nothing.
fn take_unflattened(d: &mut Document, layer: &mut Node, painted: bool, measured: bool) -> Vec<Arc<Node>> {
    let painted = painted && !layer.clips();
    let clip = layer.clipping_path().cloned();
    // The clipping path alone is the box of what clips.
    let measured = clip.is_none() && measured;
    let (mut kept, mut unflattened) = (vec![], vec![]);
    for mut c in layer.children_mut().map(std::mem::take).unwrap_or_default() {
        if (!c.visible || c.is_guide()) && !c.is_ruler_guide() && clip.as_ref().is_none_or(|clip| clip.id != c.id) {
            // The box of a layer leaves out hidden objects.
            if measured && (c.visible || !layer.is_layer()) {
                kept.push(Arc::new(d.reid(&c)));
            }
            unflattened.push(c);
            continue;
        }
        if c.visible && (c.is_layer() || (matches!(c.kind, NodeKind::Group { .. }) && !is_live_group(&c))) {
            let inner = Arc::make_mut(&mut c);
            // Its gradients keep the place they have on all of its art, and its random effects the shares
            // they take from its id.
            let mut look = effects::pinned_container_appearance(d, inner).map_or_else(|| inner.appearance.clone(), Into::into);
            settle_appearance(&mut look, inner.id.0);
            let paints = painted || look.items.iter().any(effects::draws);
            let measures = measured || effects_mix_members(inner) || inner.appearance.has_unplaced_gradient();
            let members = take_unflattened(d, inner, paints, measures);
            if !members.is_empty() {
                let shown = inner.children_mut().map(std::mem::take).unwrap_or_default();
                let mut runs: Vec<Vec<Arc<Node>>> = if paints && !inner.clips() {
                    members.chunk_by(|a, b| shows_clip(a) == shows_clip(b)).map(<[_]>::to_vec).collect()
                } else {
                    vec![members]
                };
                // One copy composites all runs together. Its fills and strokes move into it, to a group
                // around each run they paint. Effects can draw differently without the paint next to
                // them: Pathfinder leaves it out, and copies of Transform stack with it.
                if runs.len() > 1 && !painted && !inner.has_default_transparency() && !inner.appearance.effects.iter().any(|e| e.visible) {
                    use vectorcraft_doc::depth::{DrawnHeights, MAX_DEPTH, MAX_DRAWN_DEPTH};

                    let mut members = vec![];
                    for run in &runs {
                        if run.iter().any(|c| shows_clip(c)) {
                            members.extend(run.iter().cloned());
                            continue;
                        }
                        let id = d.alloc_id();
                        let mut part = if run.iter().any(|c| c.is_layer()) { Node::new(id, inner.kind.clone()) } else { Node::group(id, vec![]) };
                        if part.is_layer() {
                            part.name = inner.name.clone();
                        }
                        part.appearance.items = look.items.clone();
                        part.appearance.contents_index = look.contents_index;
                        if let Some(children) = part.children_mut() {
                            *children = run.clone();
                        }
                        members.push(Arc::new(part));
                    }
                    // `members` are two levels deeper than `inner`: in the clip group that
                    // [`group_clip_layers`] adds and in the copy.
                    let depth = d.ancestry(inner.id).map_or(0, |a| a.len()) + 2;
                    let (nested, drawn) = (DrawnHeights::default(), DrawnHeights::of(d));
                    if members.iter().all(|m| nested.deepest(m, depth) <= MAX_DEPTH && drawn.deepest(m, depth) <= MAX_DRAWN_DEPTH) {
                        runs = vec![members];
                    }
                }
                for members in runs {
                    let mut copy = d.reid(inner);
                    // A copy of the clipping path of `layer` does not clip: the outline added last does.
                    copy.set_clipping_path(false);
                    if let Some(children) = copy.children_mut() {
                        *children = members;
                    }
                    copy.appearance = look.clone();
                    if shows_clip(&copy) {
                        copy.appearance.items.clear();
                        copy.appearance.contents_index = None;
                    }
                    unflattened.push(Arc::new(copy));
                }
                if let Some(children) = inner.children_mut() {
                    *children = shown;
                }
            }
        }
        kept.push(c);
    }
    if let Some(children) = layer.children_mut() {
        *children = kept;
    }
    if let Some(clip) = clip.filter(|_| !unflattened.is_empty()) {
        // Nothing to clip by hides the clipped art, as in the compositor.
        let (outline, rule) =
            effects::clip_outline(&clip).map_or((PathData::default(), FillRule::NonZero), |(path, rule)| (PathData::from_bezpath(&path), rule));
        let mut path = Node::path(d.alloc_id(), outline, Appearance::default());
        if let NodeKind::Path { rule: r, .. } = &mut path.kind {
            *r = rule;
        }
        path.set_clipping_path(true);
        unflattened.push(Arc::new(path));
    }
    unflattened
}

/// Remove the transparency that the groups and layers in `n`, itself included, still have after
/// flattening. The fills and strokes of a visible one stay when they show none.
fn sanitize_container_transparency(n: &mut Node) {
    // Compound paths own their paint, even though they have children.
    if matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) {
        let appearance = n.visible.then(|| n.appearance.clone());
        clear_transparency(n);
        if let Some(appearance) = appearance {
            n.appearance = appearance;
            if n.shows_own_transparency() {
                n.appearance = Appearance::default().into();
            }
        }
    }
    for c in n.children_mut().into_iter().flatten() {
        sanitize_container_transparency(Arc::make_mut(c));
    }
}

// ---------- apply ----------

/// What applying a plan leaves for the command to report or finish.
#[derive(Default)]
pub struct Applied {
    /// How many placed documents, those in symbol instances included, still hold art that an outline
    /// option leaves as it is ([`Kept::unread`]) once the files are opened: one placed document can
    /// hold several.
    pub unread: usize,
    /// The objects with symbol instances that stay once the files are opened ([`Kept::live`]).
    pub live: Vec<LiveArt>,
    /// Targeted clipping type that keeps its paint as live type.
    pub unoutlined_clipping_text: Vec<NodeId>,
    /// The paths made of [`Flat::covered`], which are there only for type to run around.
    pub covered: HashSet<NodeId>,
    /// Whether the own fill or stroke of a group paints shapes made for the outline options, as it can't
    /// become paths.
    pub painted_over: bool,
    /// Whether a limit on work or outlines removes text wrap options from the new art.
    pub wrap_dropped: bool,
    /// What outlining the strokes with a gradient along or across them changed about its inks.
    pub inks: InkNotes,
    /// Outlining a stroke that shows on none of [`Self::pages`] changed its inks.
    pub(super) inks_elsewhere: bool,
    /// What was done to art of the opened files that nested too deep, each once.
    pub(super) nested: Vec<String>,
    /// A file's art nested too deep, even if the file does not draw on the pages.
    pub(super) nested_anywhere: bool,
    /// The pages `inks` and `nested` tell of (`None`: art anywhere).
    pub(super) pages: Option<Vec<Rect>>,
}

impl Applied {
    /// The warnings for the files that an outline option looks into, for the clipping type that it leaves as
    /// type, for the paint of a group around the outlines, and for the inks of outlined strokes.
    pub fn left_warnings(self) -> Vec<String> {
        let clipping_text = (!self.unoutlined_clipping_text.is_empty()).then(|| UNOUTLINED_CLIPPING_TEXT.to_owned());
        let painted_over = self.painted_over.then(|| PAINTED_OVER.to_owned());
        self.nested
            .into_iter()
            .chain(unread_warning(self.unread))
            .chain(clipping_text)
            .chain(painted_over)
            .chain(self.inks.warnings().map(str::to_owned))
            .collect()
    }
}

pub fn apply(
    d: &mut Document,
    sel: &mut vectorcraft_doc::Selection,
    plan: Plan,
    o: &FlattenOptions,
    placed: &mut HashSet<NodeId>,
    applied: &mut Applied,
) -> Result<(Vec<NodeId>, usize, usize, Vec<NodeId>)> {
    let mut expansion = crate::repeats::RepeatExpansion::new(placed);
    let (ids, vector, rasterized) = apply_with_repeat_placement(d, sel, plan, o, &mut expansion, applied)?;
    Ok((ids, vector, rasterized, expansion.into_linked()))
}

/// A path without paint.
fn unpainted(d: &mut Document, path: PathData, open: OpenFill) -> Node {
    let mut n = shape_node(d, path, None);
    n.appearance.items = vec![AppearanceItem::Fill(FillLayer { open, ..FillLayer::new(Paint::None) })];
    n
}

/// The group of `pieces`, what `sources` become, those of wrap objects over the others. It has the
/// text wrap options `wrap` of the wrap objects when it holds nothing else; next to other pieces,
/// theirs are in a group of their own that has them, over the paths [`Flat::covered`]. When the
/// pieces and those paths together cannot keep the options ([`pieces_keep`]), nothing has any, and
/// the paths are left out. `applied` takes the ids of the paths, or that the options were lost.
fn joined(d: &mut Document, pieces: [Pieces; 2], covered: Vec<PathData>, wrap: Option<TextWrap>, sources: &[NodeId], applied: &mut Applied) -> Node {
    let [mut children, wrapped] = pieces.map(|p| p.into_nodes(d));
    let source_units = wrap.map_or(0, |_| wrapped_units(sources.iter().filter_map(|r| d.node(*r))));
    let (mut all, mut outlines): (Vec<Arc<Node>>, usize) = (vec![], 0);
    if wrap.is_some() && !wrapped.is_empty() {
        all.extend(covered.into_iter().map(|path| Arc::new(unpainted(d, path, OpenFill::Kept))));
        outlines = all.len();
        all.extend(wrapped.iter().cloned());
    }
    let wrap = wrap.filter(|w| !all.is_empty() && pieces_keep(*w, &all, source_units));
    if wrap.is_none() {
        // Without options, `all` has pieces only when they are too much for the ones there were.
        applied.wrap_dropped |= !all.is_empty();
        children.extend(wrapped);
        return Node::group(d.alloc_id(), children);
    }
    applied.covered.extend(all.iter().take(outlines).map(|n| n.id));
    let mut around = Node::group(d.alloc_id(), all);
    around.extras_mut().wrap = wrap;
    if children.is_empty() {
        return around;
    }
    children.push(Arc::new(around));
    Node::group(d.alloc_id(), children)
}

/// Put `plan` in `d`. `applied` takes what is left to report ([`Applied`]). The envelopes around the art
/// that changes keep the boxes they map from: flat art and outlined strokes and type have other bounds.
pub fn apply_with_repeat_placement(
    d: &mut Document,
    sel: &mut vectorcraft_doc::Selection,
    plan: Plan,
    o: &FlattenOptions,
    expansion: &mut crate::repeats::RepeatExpansion<'_>,
    applied: &mut Applied,
) -> Result<(Vec<NodeId>, usize, usize)> {
    let outlined = plan.work.iter().filter(|k| k.changes).map(|k| k.id);
    let changed: Vec<NodeId> = plan.flat.iter().flat_map(|f| f.roots.iter().copied()).chain(outlined).collect();
    d.keep_envelope_sources(&changed, |d| put_plan(d, sel, plan, o, expansion, applied))
}

/// [`apply_with_repeat_placement`] without keeping the boxes of the envelopes around the art.
fn put_plan(
    d: &mut Document,
    sel: &mut vectorcraft_doc::Selection,
    plan: Plan,
    o: &FlattenOptions,
    expansion: &mut crate::repeats::RepeatExpansion<'_>,
    applied: &mut Applied,
) -> Result<(Vec<NodeId>, usize, usize)> {
    applied.painted_over |= expansion.painted_over;
    applied.inks = applied.inks.and(plan.flat_inks());
    applied.inks_elsewhere |= plan.inks_elsewhere;
    let (mut vector, mut rasterized) = (0, 0);
    let (mut ids, mut flat) = (vec![], vec![]);
    // The groups replace their objects in one pass at the end. When an object is listed twice or
    // lies inside another listed one, each group replaces its objects as it is made instead.
    let one_pass = separate(d, &plan.flat.iter().flat_map(|f| f.roots.iter().copied()).collect::<Vec<_>>());
    // A sublayer that becomes flat art gives its ruler guides to the layer that held it.
    let guides = held_guides(d, plan.flat.iter().flat_map(|f| f.roots.iter().copied()));
    lend_swatches(d, &plan);
    for f in plan.flat {
        // Art that is hidden entirely or paints nothing is removed.
        if f.regions.is_empty() && f.images.iter().all(|image| image.raster.is_none()) && f.outlines.is_empty() {
            if one_pass {
                flat.extend(f.roots.iter().map(|r| (*r, vec![])));
            } else {
                for r in &f.roots {
                    d.remove(*r)?;
                }
            }
            continue;
        }
        // Type runs around the pieces of wrap objects, the second ones.
        let mut pieces = [Pieces::new(f.lines.as_ref()), Pieces::new(f.lines.as_ref())];
        for (path, wraps) in f.outlines {
            // The mark belongs only in a document made for output.
            let open = if d.hides_open_fills() { OpenFill::Outline { colored: true } } else { OpenFill::Kept };
            pieces[usize::from(wraps)].nodes.push(Arc::new(unpainted(d, path, open)));
        }
        // An image goes under the regions, reaching past its own ([`image_underlap`]): their edges
        // then fall on matching pixels instead of on what is behind the group.
        for FlatImage { area, raster } in f.images {
            let Some(raster) = raster else { continue };
            pieces[usize::from(area.wraps)].nodes.push(Arc::new(raster_node(d, raster)));
            rasterized += 1;
        }
        for (path, fill) in f.regions {
            let (line, wraps) = (fill.line, fill.wraps);
            let mut n = shape_node(d, path, None);
            if let Some(inks) = &fill.mesh_inks {
                // A writer that can't print the inks of the piece warns about them.
                n.extras_mut().mesh_ink_sources = inks.sources();
            }
            n.appearance = Appearance {
                items: vec![AppearanceItem::Fill(FillLayer { overprint: fill.overprint, mesh_inks: fill.mesh_inks, ..FillLayer::new(fill.paint) })],
                ..Appearance::default()
            }
            .into();
            n.opacity = fill.alpha.min(1.0);
            n.knockout_shape = f.by_alpha && n.opacity < 1.0;
            pieces[usize::from(wraps)].push_region(line, n);
            vector += 1;
        }
        let g = joined(d, pieces, f.covered, f.wrap, &f.roots, applied);
        ids.push(g.id);
        if one_pass {
            // The group replaces the object whose place it takes, and the other objects are removed.
            flat.extend(f.roots.iter().filter(|r| **r != f.place).map(|r| (*r, vec![])));
            flat.push((f.place, vec![g]));
        } else {
            let (par, idx, _) = d.position(f.place).ok_or(EngineError::NoNode(f.place))?;
            d.insert(par, idx + 1, g)?;
            for r in &f.roots {
                d.remove(*r)?;
            }
        }
    }
    if !flat.is_empty() {
        d.insert_beside(flat, true)?;
    }
    for (layer, guide) in guides {
        d.insert(Some(layer), usize::MAX, guide)?;
    }
    let mut brushes = if o.strokes_to_outlines { vectorcraft_brush::library(d) } else { vec![] };
    // Grid, Radial and Repeater place copies using their source geometry. Outlining their
    // live type changes the geometry the copies depend on. Place affected copies first,
    // with one bounded expansion for the entire edit; a Mirror uses a fixed axis instead.
    let mut files = Files::new();
    files.pages.clone_from(&applied.pages);
    applied.unread = 0;
    applied.live.clear();
    applied.unoutlined_clipping_text.clear();
    let mut live_clips = LiveClipWork::for_output(plan.output_regions.clone());
    let mut outlined_text: HashSet<_> = plan.work.iter().flat_map(|k| k.steps.iter().filter_map(Step::text_id)).collect();
    for k in plan.work {
        let opened = files.opened();
        let mut k = k.place_outline_sources(d, o, expansion, &mut files, applied)?;
        applied.unread = applied.unread.saturating_add(k.unread);
        applied.live.append(&mut k.live);
        if o.strokes_to_outlines && files.opened() > opened {
            // The files' brushes joined the document's.
            brushes = vectorcraft_brush::library(d);
        }
        let _fonts = lend_opened_fonts(d, &files);
        outlined_text.extend(k.steps.iter().filter_map(Step::text_id));
        let enveloped = type_in_held_envelopes(d, &k);
        let options = (o, plan.output_regions.as_deref());
        ids.push(d.keep_envelope_sources(&enveloped, |d| outline_kept(d, &brushes, k, options, &mut live_clips, &outlined_text, applied))?);
    }
    applied.inks = applied.inks.and(files.inks);
    applied.inks_elsewhere |= files.inks_elsewhere;
    applied.nested_anywhere = files.nested_anywhere;
    applied.nested = files.into_nested();
    // One object of a live object in a clipping path can take the place of them all.
    ids.retain(|id| d.node(*id).is_some());
    ids.sort_by_key(|id| d.index_path(*id));
    sel.set(ids.iter().copied());
    Ok((ids, vector, rasterized))
}

/// The type that [`outline_kept`] outlines in the object of `k`, when an envelope in that object can hold it: the
/// outlines can have other bounds than the glyphs, as those of area type with a painted frame do. Leaf shapes are
/// in groups and layers alone.
fn type_in_held_envelopes(d: &Document, k: &Kept) -> Vec<NodeId> {
    let mut held = false;
    if let Some(n) = d.node(k.id) {
        n.walk(&mut |c| held |= matches!(c.kind, NodeKind::Envelope { .. }));
    }
    if held { k.steps.iter().filter_map(Step::text_id).collect() } else { vec![] }
}

/// Resolve dependencies before comparing definitions with the destination. An explicit work
/// stack bounds traversal to the source definitions, including cycles, without recursive calls.
fn resolve_placed_swatch(
    key: &str,
    src: &Document,
    placed: &std::collections::BTreeMap<String, Swatch>,
    chosen: &mut Vec<Swatch>,
    resolved: &mut std::collections::BTreeMap<String, Option<String>>,
) -> Option<String> {
    if let Some(name) = resolved.get(key) {
        return name.clone();
    }
    // Where each name is in `chosen`. A place that `truncate` dropped can hold another name later.
    let mut places: std::collections::HashMap<String, usize> = chosen.iter().enumerate().map(|(i, w)| (w.name.clone(), i)).collect();
    let mut work = vec![(key.to_owned(), None)];
    let mut added = vec![];
    while let Some((key, checkpoint)) = work.pop() {
        let Some((chosen_len, added_len)) = checkpoint else {
            if resolved.contains_key(&key) {
                continue;
            }
            // A back edge keeps its cached color without retaining a cyclic link.
            resolved.insert(key.clone(), None);
            added.push(key.clone());
            if let Some(w) = placed.get(&key) {
                work.push((key, Some((chosen.len(), added.len()))));
                let mut paint = w.paint.clone();
                paint.map_links(&mut |_, link, _| {
                    if let Some(dependency) = link.as_ref().filter(|name| placed.contains_key(*name)) {
                        work.push((dependency.clone(), None));
                    }
                    false
                });
            }
            continue;
        };
        let Some(mut w) = placed.get(&key).cloned() else { continue };
        w.paint.map_links(&mut |_, link, _| {
            if let Some(target) = link.as_ref().and_then(|name| resolved.get(name)) {
                *link = target.clone();
                true
            } else {
                false
            }
        });
        let existing = src.swatch(&w.name).or_else(|| chosen.get(*places.get(&w.name)?).filter(|ours| ours.name == w.name));
        let name = if existing.is_some_and(|ours| ours != &w) {
            // Nothing retained reaches newly discovered dependencies through this rejected
            // definition. They must not decide conflicts for later output regions.
            chosen.truncate(chosen_len);
            for dependency in added.drain(added_len..) {
                resolved.remove(&dependency);
            }
            None
        } else {
            let name = w.name.clone();
            if existing.is_none() {
                places.insert(name.clone(), chosen.len());
                chosen.push(w);
            }
            Some(name)
        };
        resolved.insert(key, name);
    }
    resolved.get(key).cloned().flatten()
}

/// Adds to `d` the swatches of `plan` that its regions' colors link to, and those that these link
/// to in turn.
fn lend_swatches(d: &mut Document, plan: &Plan) {
    if plan.swatches.is_empty() {
        return;
    }
    // The image plates of a spot ink name its swatch too.
    let rasters = plan.flat.iter().flat_map(|f| &f.images).filter_map(|image| image.raster.as_ref());
    let plates = rasters.flat_map(|r| r.blob.spot_plates());
    let mut linked: BTreeSet<String> = plates.map(|(name, _)| name).collect();
    let mut paints: Vec<Paint> = plan.flat.iter().flat_map(|f| &f.regions).map(|(_, f)| f.paint.clone()).collect();
    paints.extend(plan.swatches.iter().filter(|w| linked.contains(&w.name)).map(|w| w.paint.clone()));
    while let Some(mut paint) = paints.pop() {
        paint.map_links(&mut |_, link, _| {
            if let Some(name) = link
                && linked.insert(name.clone())
                && let Some(w) = plan.swatches.iter().find(|w| w.name == *name)
            {
                paints.push(w.paint.clone());
            }
            false
        });
    }
    d.swatches.extend(plan.swatches.iter().filter(|w| linked.contains(&w.name)).cloned());
}

/// The ruler guides of each of `roots` that is a sublayer (in its sublayers too), with the layer
/// that holds it, in order. Other objects hold none. Each root, and each child of it and of its
/// sublayers, is looked at once.
pub fn held_guides(d: &Document, roots: impl IntoIterator<Item = NodeId>) -> Vec<(NodeId, Node)> {
    let mut out = vec![];
    for id in roots {
        let (Some(n), Some(parent)) = (d.node(id), d.parent_of(id)) else { continue };
        guide_seen(n);
        if n.is_layer() {
            guides_of(n, parent, &mut out);
        }
    }
    out
}

/// Push each ruler guide of `layer` and of its sublayers onto `out` in paint order, with `parent`.
fn guides_of(layer: &Node, parent: NodeId, out: &mut Vec<(NodeId, Node)>) {
    for c in layer.children().into_iter().flatten() {
        guide_seen(c);
        if c.is_ruler_guide() {
            out.push((parent, Node::clone(c)));
        } else if c.is_layer() {
            guides_of(c, parent, out);
        }
    }
}

#[cfg(any(test, feature = "test-access"))]
thread_local! {
    /// The nodes that [`held_guides`] has looked at on this thread, in order.
    pub static GUIDES_SEEN:std::cell::RefCell<Vec<NodeId>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Note that [`held_guides`] looked at `n`.
#[cfg(any(test, feature = "test-access"))]
fn guide_seen(n: &Node) {
    GUIDES_SEEN.with(|s| s.borrow_mut().push(n.id));
}

#[cfg(not(any(test, feature = "test-access")))]
fn guide_seen(_: &Node) {}

#[cfg(any(test, feature = "test-access"))]
thread_local! {
    /// The nodes that [`Kept::of`] has looked at on this thread, in order.
    pub static KEPT_SEEN:std::cell::RefCell<Vec<NodeId>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Note that [`Kept::of`] looked at `n`.
#[cfg(any(test, feature = "test-access"))]
fn kept_seen(n: &Node) {
    KEPT_SEEN.with(|s| s.borrow_mut().push(n.id));
}

#[cfg(not(any(test, feature = "test-access")))]
fn kept_seen(_: &Node) {}

/// An image of `r` (in a clip group when it is clipped).
fn raster_node(d: &mut Document, r: Raster) -> Node {
    let key = unique_key(d, "flattened");
    d.images.insert(key.clone(), r.blob);
    let image = Node::new(
        d.alloc_id(),
        NodeKind::Image(Box::new(ImageObject {
            key,
            width: r.width,
            height: r.height,
            xf: r.xf,
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    let image = match r.painted {
        Some(painted) => vectorcraft_engine_art::clip_group(d, painted, FillRule::NonZero, image),
        None => image,
    };
    let Some(path) = r.clip else { return image };
    vectorcraft_engine_art::clip_group(d, path, FillRule::NonZero, image)
}

/// Do what [`Kept`] `k` found to its object of `d` (`brushes`: the document's brushes, for the
/// stroke option): its type outlined, then the strokes of its leaf shapes, the outlines of its
/// type included, then its overprints dropped and the colorized images Preserve Overprints keeps
/// made opaque. Type that is a clipping path clips as it did, its fills and strokes art of its group
/// ([`outline_text_in_place`], with the work `live_clips` left by the objects before it). Returns the
/// id now standing for the object. `outlined_text` is all the type that the option outlines, and
/// `applied` takes the clipping type that stays editable.
fn outline_kept(
    d: &mut Document,
    brushes: &[vectorcraft_brush::Brush],
    k: Kept,
    (o, regions): (&FlattenOptions, Option<&[Rect]>),
    live_clips: &mut LiveClipWork,
    outlined_text: &HashSet<NodeId>,
    applied: &mut Applied,
) -> Result<NodeId> {
    let mut root = k.id;
    let mut reported = HashSet::new();
    let mut replaced = HashSet::new();
    // Groups and layers whose own fills and strokes a clip group in them took, by id.
    let mut moved = HashMap::new();
    let dropping = !o.preserve_overprints;
    // Each replacement loses its overprints before it goes in: no new object is looked up.
    let finish = |new: &mut Node| {
        if dropping {
            drop_overprints(new);
        }
    };
    // The leaf shapes of each outlined type that only groups and layers hold, by step.
    let mut outlined: Vec<Vec<Node>> = Vec::with_capacity(k.steps.len());
    for step in &k.steps {
        let mut lv = vec![];
        if let Step::Text { id, leaf } = *step {
            let out = outline_kept_text(d, id, (o, regions), live_clips, &|id| outlined_text.contains(&id), &finish)?;
            if out.is_none() && d.is_visible(id) && painted_clipping_piece(d, id) && reported.insert(id) {
                applied.unoutlined_clipping_text.push(id);
            }
            if let Some(out) = out {
                applied.wrap_dropped |= out.wrap_dropped;
                applied.unoutlined_clipping_text.extend(
                    out.painted
                        .iter()
                        .filter_map(|n| (matches!(n.kind, NodeKind::Text(_)) && d.is_visible(n.id) && reported.insert(n.id)).then_some(n.id)),
                );
                if leaf && o.strokes_to_outlines {
                    out.painted.iter().for_each(|n| leaves(n, &mut lv));
                }
                replaced.insert(id);
                moved.extend(out.moved);
                // The object was that type, or is in the live object replaced with it.
                if d.node(root).is_none() {
                    root = out.id;
                }
            }
        }
        outlined.push(lv);
    }
    let mut put = |d: &mut Document, old: NodeId, mut new: Node, root: &mut NodeId| -> Result<()> {
        finish(&mut new);
        let nid = new.id;
        d.mark_clipping_replacement(&[old], &mut new);
        *d.node_mut(old).ok_or(EngineError::NoNode(old))? = new;
        replaced.insert(old);
        if old == *root {
            *root = nid;
        }
        Ok(())
    };
    if o.strokes_to_outlines {
        for (step, lv) in k.steps.iter().zip(outlined) {
            let shapes = match *step {
                Step::Leaf(id) => d.node(id).cloned().into_iter().collect(),
                Step::Text { .. } => lv,
            };
            for l in shapes.iter().filter(|l| !matches!(l.kind, NodeKind::Text(_))) {
                let ((outlined, incomplete), inks) =
                    noting_inks(|| noting_incomplete(o, || in_one_set(|| try_outline_strokes_with_retry(d, brushes, l))));
                let outlined = match outlined {
                    // The outlines take the place of the shape and its geometry effects.
                    Ok((Some(_), _)) if incomplete && region_unpainted(d, l.id) => continue,
                    Ok((Some(_), _)) if incomplete => Err(EngineError::Other(EFFECT_INCOMPLETE.into())),
                    outlined => outlined,
                };
                match outlined {
                    Ok((Some(mut new), _)) => {
                        applied.wrap_dropped |= new.take_text_wrap(l);
                        // An output tells only of strokes that it shows. A command changes them all.
                        let all = applied.inks.and(inks);
                        if all != applied.inks {
                            let pages = applied.pages.as_deref();
                            if pages.is_none() || (d.is_visible(l.id) && !OutlineOutput::new(pages, d, l.id).misses_with_masks(d, l)) {
                                applied.inks = all;
                            } else {
                                applied.inks_elsewhere = true;
                            }
                        }
                        put(d, l.id, new, &mut root)?;
                    }
                    Err(error) if d.is_visible(l.id) && !region_unpainted(d, l.id) && !OutlineOutput::new(regions, d, l.id).misses(d, l) => {
                        return Err(error);
                    }
                    // A shape that is hidden, at 0% opacity where nothing paints it, clipped out or outside the
                    // output keeps strokes that cannot be outlined.
                    Ok((None, _)) | Err(_) => {}
                }
            }
        }
    }
    if dropping {
        for (id, holder) in k.overprinted {
            if holder.is_some_and(|h| replaced.contains(&h)) {
                continue;
            }
            if let Some(n) = d.node_mut(moved.get(&id).copied().unwrap_or(id)) {
                drop_own_overprints(n);
            }
        }
    }
    for id in k.opaque {
        if let Some(n) = d.node_mut(id) {
            // The canvas keeps drawing its white pixels clear without Overprint Preview.
            let mut e = n.extras_mut();
            (e.colorize_opaque, e.colorize_clear_on_screen) = (true, true);
        }
    }
    Ok(root)
}

/// Whether an effect of type `id` of `d`, which clips as `clips` tells, that could not be applied in full
/// counts when the type becomes outlines. `used`: it shows, or clips what does.
fn kept_effects_count(d: &Document, id: NodeId, clips: Clips, o: &FlattenOptions, used: bool) -> bool {
    // A hidden clipping path still clips, but not the hidden objects in one, so its effects count
    // where the group or layer it clips shows.
    let clips_shown = |holder: NodeId| {
        let clips_or_shows = |pair: &[NodeId]| {
            let clip = d.node(pair[0]).and_then(Node::clipping_path);
            clip.is_some_and(|clip| clip.id == pair[1]) || d.node(pair[1]).is_some_and(|n| n.visible)
        };
        d.is_visible(holder)
            && (o.strokes_to_outlines || !region_unpainted(d, holder))
            && d.ancestry(id).unwrap_or_default().windows(2).all(clips_or_shows)
    };
    let paints = || d.is_visible(id) && !fully_transparent(d, id) && d.node(id).is_some_and(effects::clip_paints);
    match clips {
        Clips::Holder(holder) => (used || paints()) && clips_shown(holder),
        Clips::Part { holder, .. } => (used || (painted_clipping_piece(d, id) && paints())) && clips_shown(holder),
        Clips::Nothing => used && d.is_visible(id) && !region_unpainted(d, id),
    }
}

/// Outline one kept text object and report live art that exceeds the limits for conversion, and effects
/// that could not be applied in full.
fn outline_kept_text(
    d: &mut Document,
    id: NodeId,
    (o, regions): (&FlattenOptions, Option<&[Rect]>),
    live_clips: &mut LiveClipWork,
    outlined: &dyn Fn(NodeId) -> bool,
    finish: &dyn Fn(&mut Node),
) -> Result<Option<OutlinedInPlace>> {
    let clips = clips_by(d, id);
    // Type on a perspective plane, and type or a live object that holds it that becomes the region
    // it clips to, lose their effects.
    let bakes = d.node(id).is_some_and(|n| {
        n.projection().is_some()
            || match clips {
                Clips::Part { live: Some(_), .. } => true,
                Clips::Part { live: None, .. } | Clips::Holder(_) => effects::needs_bake(n),
                Clips::Nothing => false,
            }
    });
    // The inline graphics of other type stay instances of their symbols, which keep an effect that
    // could not be applied in full.
    let keeps_effects = !bakes && d.node(id).is_some_and(holds_graphics);
    // One that clips for a group or layer at 0% opacity counts when strokes become outlines.
    let used = !clips_nothing_shown(d, id) && (o.strokes_to_outlines || !clips_unpainted_art(d, id));
    let shows = used && d.is_visible(id);
    let counts = kept_effects_count(d, id, clips, o, used);
    let before = (o.whole_effects && bakes && !counts).then(|| d.clone());
    let graphics_show = regions.is_none() && d.node(id).is_some_and(holds_graphics) && live_clips.shows(d, id);
    let (out, incomplete) = noting_incomplete(o, || outline_text_in_place(d, id, live_clips, outlined, finish));
    // Output draws such type live.
    if regions.is_none() && out.as_ref().is_ok_and(|out| live_clips.graphics_stay(d, id, graphics_show, out.as_ref())) {
        return Err(EngineError::Other(TOO_MANY_GRAPHICS.into()));
    }
    if incomplete && !keeps_effects {
        if counts {
            return Err(EngineError::Other(EFFECT_INCOMPLETE.into()));
        }
        // Type that does not show stays type, with its effects.
        if let Some(before) = before {
            *d = before;
            return Ok(None);
        }
    }
    match out {
        Ok(out) => Ok(out),
        // For output, the plan has reported each of these objects that shows on a page.
        Err(TooManyLiveObjects) if regions.is_none() && shows => Err(EngineError::Other(TOO_MANY_LIVE_OBJECTS.into())),
        // One that is hidden, clips nothing that shows or is outside the output stays live, its
        // type included.
        Err(TooManyLiveObjects) => Ok(None),
    }
}

pub(super) const UNOUTLINED_CLIPPING_TEXT: &str = "Some clipping type could not be converted to outlines.";

/// Whether `n` is a path with a visible stroke (outlining turns it into a fill).
pub fn stroked(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. }) && paints_stroke(&n.appearance)
}

/// Whether `appearance` has a visible stroke with a paint and a weight.
pub(super) fn paints_stroke(appearance: &Appearance) -> bool {
    appearance.items.iter().any(|i| matches!(i, AppearanceItem::Stroke(s) if s.visible && !s.paint.is_none() && s.width > 0.0))
}

/// Drop the overprints of `n` itself.
fn drop_own_overprints(n: &mut Node) {
    if overprints(n) {
        for i in &mut n.appearance.items {
            *i.overprint_mut() = false;
        }
        if let NodeKind::Text(t) = &mut n.kind {
            for r in &mut t.runs {
                (r.style.overprint_fill, r.style.overprint_stroke) = (false, false);
            }
            for i in t.type_path_paint.as_deref_mut().into_iter().flat_map(|frame| &mut frame.items) {
                *i.overprint_mut() = false;
            }
        }
        // An image keeps the flag after its color is removed, and a later color would overprint.
        if n.extras().colorize_overprint {
            n.extras_mut().colorize_overprint = false;
        }
    }
}

/// Whether `n` itself has an overprint, one that shows or not.
fn overprints(n: &Node) -> bool {
    n.appearance.items.iter().any(AppearanceItem::overprint)
        || n.extras().colorize_overprint
        || matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(|r| r.style.overprint_fill || r.style.overprint_stroke)
            || t.type_path_paint.as_deref().is_some_and(|frame| frame.items.iter().any(AppearanceItem::overprint)))
}

/// Whether `o` drops an overprint of `n` itself that shows ([`shows_own_overprint`]).
pub(super) fn drops_shown_overprint(d: &Document, n: &Node, o: &FlattenOptions) -> bool {
    !o.preserve_overprints && shows_own_overprint(d, n, false)
}

/// A fill needs an area in the subpaths it paints, unless a shape-changing effect can give it one.
fn overprint_row_has_shape(n: &Node, row: &AppearanceItem, reshaped: bool) -> bool {
    if !row.is_fill() {
        return row_has_shape(n, row, reshaped, &|_| true);
    }
    let has_open = |path: &PathData| path.subpaths.iter().any(|sp| !sp.closed);
    let omit_open =
        fills_only_closed(row) && n.path_data().into_iter().chain(n.children().into_iter().flatten().filter_map(|c| c.path_data())).any(has_open);
    let keeps_shape = |e: &Effect| e.visible && !changes_shape(e);
    let mut shape = Cow::Borrowed(n);
    let mut item = Cow::Borrowed(row);
    if omit_open {
        let close = |path: &mut PathData| path.subpaths.retain(|sp| sp.closed);
        match &mut shape.to_mut().kind {
            NodeKind::Path { path, .. } => close(path),
            NodeKind::Compound { children, .. } => {
                for child in children.iter_mut().filter(|c| c.path_data().is_some_and(has_open)) {
                    if let NodeKind::Path { path, .. } = &mut Arc::make_mut(child).kind {
                        close(path);
                    }
                }
            }
            _ => {}
        }
    }
    if n.appearance.effects.iter().any(keeps_shape) {
        shape.to_mut().appearance.effects.retain(|e| !keeps_shape(e));
    }
    if row.effects().iter().any(keeps_shape) {
        item.to_mut().effects_mut().retain(|e| !keeps_shape(e));
    }
    row_has_shape(&shape, &item, reshaped, &|_| true)
}

/// Whether an overprint of `n` itself ([`overprints`]) can change how `n` looks: the fill or stroke is
/// visible, has a paint and an opacity above 0, and reaches art. The own fills and strokes of a group or
/// layer paint its member shapes after Pathfinder and geometry effects, and those of a live compound shape
/// paint its Boolean result when available. The fills and strokes of an image need a shape of their own
/// ([`image_row_draws`]). Those of symbol instances and of other live objects are not drawn. A fill needs a
/// shape with an area ([`row_has_shape`]), but a straight line can gain one where something around `n`
/// draws it in another shape (`reshaped`).
fn shows_own_overprint(d: &Document, n: &Node, reshaped: bool) -> bool {
    let shows = |i: &AppearanceItem| i.overprint() && effects::paints(i) && i.opacity() > 0.0;
    let mut rows = n.appearance.items.iter().filter(|i| shows(i));
    match &n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => rows.any(|i| overprint_row_has_shape(n, i, reshaped)),
        NodeKind::Text(t) => {
            // The path or frame that holds the type has fills and strokes of its own. The effects of the type
            // reshape it too, and `type_path_shape` gives it without them.
            let reshaped = reshaped || n.appearance.effects.iter().any(|e| e.visible && changes_shape(e));
            let frame = n.type_path_shape();
            if frame.is_some_and(|frame| frame.appearance.items.iter().any(|i| shows(i) && overprint_row_has_shape(&frame, i, reshaped))) {
                return true;
            }
            let own = rows.next().is_some();
            let characters = |r: &TextRun| {
                let s = &r.style;
                (s.overprint_fill && !s.fill.is_none()) || (s.overprint_stroke && s.has_stroke())
            };
            // Spaces and the characters that do not fit draw nothing.
            (own || t.runs.iter().any(characters)) && drawn_runs(d, t).into_iter().any(|run| own || t.runs.get(run).is_some_and(characters))
        }
        NodeKind::Image(_) => (n.colorize_overprints() && !refuses_colorize(n, &d.images)) || rows.any(image_row_draws),
        NodeKind::Group { .. } | NodeKind::Layer { .. } => {
            if rows.clone().next().is_none() {
                return false;
            }
            let solid = effects::has_solid(n) || effects::has_revolve(n);
            let geometry = !solid && (effects::has_pathfinder(n) || effects::has_geometry(&n.appearance.effects));
            let art = geometry.then(|| effects::evaluate_container(Some(d), n)).flatten();
            let art = art.as_ref().unwrap_or(n);
            // The clipping path hides the container's own paint too.
            if art.clips() && art.clipping_path().and_then(|clip| clip_area_bounds(clip)).is_none() {
                return false;
            }
            if solid {
                return true;
            }
            let outlined = |c: &Node| effects::outline_object(Some(d), c);
            if n.is_compound_shape()
                && let Some(path) = effects::compound_shape_area(Some(d), n, Some(&outlined))
            {
                let shape = Node::path(n.id, path, Appearance::default());
                return rows.any(|i| overprint_row_has_shape(&shape, i, reshaped));
            }
            effects::member_shapes(Some(d), art).into_iter().any(|(path, rule)| {
                let kind = NodeKind::Path { path, rule, live: None, clipping: false, guide: false };
                let shape = Node::new(n.id, kind);
                rows.clone().any(|i| overprint_row_has_shape(&shape, i, reshaped))
            })
        }
        _ => false,
    }
}

fn changes_shape(e: &Effect) -> bool {
    effects::is_three_d(&e.id) || effects::is_geometry(&e.id) && e.id != "distort.transform" && !is_part_effect(&e.id)
}

/// Whether what `n` holds is drawn in another shape: by an effect of `n`, or because `n` is a blend, an
/// envelope or another shape-changing live object. Repeats and Transform preserve their members' shapes.
fn reshapes_members(n: &Node) -> bool {
    !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. } | NodeKind::Repeat(_))
        || effects::has_pathfinder(n)
        || n.appearance.effects.iter().any(|e| e.visible && changes_shape(e))
}

/// Whether `n` draws what it holds in another shape or place, so that only the bounds of all of `n` tell
/// what a clipping path around it hides. This includes repeats, which move copies of their members.
fn reshapes_clip_bounds(n: &Node) -> bool {
    n.children().is_some() && (matches!(n.kind, NodeKind::Repeat(_)) || reshapes_members(n) || effects::has_geometry(&n.appearance.effects))
}

/// Symbol bounds and the clipping state of each ancestor container encountered in one report.
pub(super) struct OverprintReport<'a> {
    symbols: vectorcraft_doc::SymbolBoxes<'a>,
    /// `None` when the container's painted bounds miss its enclosing clip.
    children: HashMap<NodeId, Option<OverprintChildren>>,
}

impl<'a> OverprintReport<'a> {
    pub(super) fn new(d: &'a Document) -> Self {
        Self { symbols: d.symbol_boxes(), children: HashMap::new() }
    }
}

struct OverprintChildren {
    path: Option<NodeId>,
    on_path: OverprintAround,
    members: OverprintAround,
}

impl OverprintChildren {
    fn for_child(&self, child: NodeId) -> OverprintAround {
        if self.path == Some(child) { self.on_path } else { self.members }
    }
}

/// What the groups, layers and live objects around an object do to its art ([`shows_overprint`]).
#[derive(Clone, Copy)]
struct OverprintAround {
    /// One of them draws it in another shape ([`reshapes_members`]).
    reshaped: bool,
    /// The bounds of the clipping paths in the object's space ([`clip_area_bounds`]), unbounded when none
    /// apply and empty when one encloses no area.
    clip: Rect,
}

impl OverprintAround {
    const UNBOUNDED: Self = Self { reshaped: false, clip: Rect::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY) };

    /// Whether the painted bounds reach the clip within one point, or the bounds are unknown.
    fn reaches_clip(self, symbols: &vectorcraft_doc::SymbolBoxes<'_>, n: &Node) -> bool {
        !finite(&self.clip)
            || self.clip.area() > 0.0
                && vectorcraft_render::painted_bounds_with(symbols, n)
                    .is_none_or(|b| !finite(&b) || b.inflate(1.0, 1.0).intersect(self.clip).area() > 0.0)
    }

    /// What is around each member of `n`. Repeats and geometry effects discard enclosing clip bounds.
    /// The container's own clipping path clips its other members unless their shapes change.
    fn for_children(self, n: &Node) -> OverprintChildren {
        let reshaped = self.reshaped || reshapes_members(n);
        let clip = if reshaped || matches!(n.kind, NodeKind::Repeat(_)) || effects::has_geometry(&n.appearance.effects) {
            Self::UNBOUNDED.clip
        } else {
            self.clip
        };
        let on_path = Self { reshaped, clip };
        let path = n.clipping_path();
        let inside = |path: &Arc<Node>| clip_area_bounds(path).map_or(Rect::ZERO, |b| b.intersect(clip));
        let members = Self { clip: path.filter(|_| !reshaped).map_or(clip, inside), ..on_path };
        OverprintChildren { path: path.map(|c| c.id), on_path, members }
    }
}

/// Whether an overprint of `n`, with `around` around it, or of an object it draws shows
/// ([`shows_own_overprint`]). Clipping compares the clipping path's bounds with the object's bounds,
/// or with the whole container's bounds when it reshapes or moves its members. A hidden key of a blend
/// counts where a step draws it. True too when the steps of blends that hold an overprint hold more than
/// `left` objects ([`any_drawn_member`]).
fn shows_overprint(symbols: &vectorcraft_doc::SymbolBoxes<'_>, n: &Node, around: OverprintAround, left: &Cell<usize>) -> bool {
    if !n.visible || n.is_guide() || n.opacity <= 0.0 {
        return false;
    }
    let pathfinder = effects::has_pathfinder(n);
    if pathfinder || matches!(n.kind, NodeKind::Blend { .. }) {
        let mut found = false;
        n.walk(&mut |m| found |= overprints(m));
        if !found {
            return false;
        }
    }
    let d = symbols.document();
    let own = shows_own_overprint(d, n, around.reshaped);
    let reshapes = reshapes_clip_bounds(n);
    let reaches = (own || reshapes) && around.reaches_clip(symbols, n);
    if reshapes && !reaches {
        return false;
    }
    if own && reaches {
        return true;
    }
    // A Pathfinder effect paints with the paint its result keeps.
    let art = pathfinder.then(|| effects::evaluate_container(Some(d), n)).flatten();
    let n = art.as_ref().unwrap_or(n);
    let children = around.for_children(n);
    let outlined = |c: &Node| effects::outline_object(Some(d), c);
    !matches!(n.kind, NodeKind::Compound { .. })
        && any_drawn_member(
            n,
            |c| {
                let around = children.for_child(c.id);
                if children.path == Some(c.id) {
                    let paint = c.clip_paint();
                    paint.fill.iter().chain(paint.stroke.iter()).any(|part| shows_overprint(symbols, part, around, left))
                } else {
                    shows_overprint(symbols, c, around, left)
                }
            },
            left,
        )
        && (!n.is_compound_shape() || effects::compound_shape_area(Some(d), n, Some(&outlined)).is_none())
}

/// Drop the overprints of `n` and of everything under it.
pub fn drop_overprints(n: &mut Node) {
    drop_own_overprints(n);
    if let Some(ch) = n.children_mut() {
        for c in ch {
            drop_overprints(Arc::make_mut(c));
        }
    }
}

#[cfg(test)]
thread_local! {
    static COVERAGE_HOOK: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    /// What [`draw_image`] drew of art with coverage, in order.
    static DRAWS: std::cell::RefCell<Vec<&'static str>> = const { std::cell::RefCell::new(Vec::new()) };
    /// How many times [`plan_keeping`] has planned on this thread.
    static PLANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn note_draw(what: &'static str) {
    DRAWS.with(|draws| draws.borrow_mut().push(what));
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use vectorcraft_doc::{PatternDef, Symbol};

    use super::*;

    #[test]
    fn clear_art_erases_clip_paint_only_if_it_makes_a_hole() {
        let element = Rect::new(20.0, 20.0, 40.0, 40.0);
        let partial = Rect::new(25.0, 25.0, 35.0, 35.0);
        let full = element.inflate(2.0, 2.0);
        let white = Paint::solid(Color::WHITE);
        let swatch = Paint::Solid { color: Color::WHITE, swatch: Some("Paper".into()), tint: 0.5 };
        for (knockout, opacity, mask, erases) in [
            (true, 0.0, None, true),
            (true, 1.0, Some((partial, true, white.clone())), true),
            (true, 1.0, Some((partial, false, white.clone())), false),
            (true, 1.0, Some((full, true, white)), false),
            (true, 1.0, Some((full, true, Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0)))), false),
            (true, 1.0, Some((full, true, Paint::solid(Color::gray(0.0)))), false),
            (true, 1.0, Some((full, true, swatch)), false),
            (true, 1.0, Some((full, true, Paint::solid(Color::gray(0.1)))), true),
            (true, 1.0, Some((full, true, Paint::solid(Color::cmyk(0.0, 0.0, 0.5, 0.0)))), true),
            (false, 0.0, None, false),
        ] {
            let mut d = Document::new(100.0, 100.0);
            d.page_knockout = knockout;
            let mut square = |bounds, paint| Node::path(d.alloc_id(), shapes::rectangle(bounds), Appearance::basic(paint, Paint::None, 0.0));
            let mut clip = square(Rect::new(0.0, 0.0, 60.0, 60.0), Paint::solid(Color::BLACK));
            clip.set_clipping_path(true);
            let mut art = square(element, Paint::solid(Color::BLACK));
            art.opacity = opacity;
            if let Some((bounds, mask_clip, paint)) = mask.clone() {
                art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(square(bounds, paint), mask_clip)));
            }
            let layer = Arc::make_mut(&mut d.layers[0]);
            let id = layer.id;
            *layer.children_mut().unwrap() = vec![Arc::new(clip), Arc::new(art)];
            layer.set_clips(true);

            assert_eq!(clear_art_erases_clip_paint(&d, id), erases, "{knockout}, {opacity}, {mask:?}");
        }
    }

    /// A see-through region in the last padded column of an image paints only as a vector there.
    #[test]
    fn a_coarse_image_leaves_out_see_through_regions_in_its_padding() {
        let mut d = Document::new(120.0, 80.0);
        let mut rectangle =
            |bounds, color| Node::path(d.alloc_id(), shapes::rectangle(bounds), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
        let faded = Rect::new(10.0, 20.0, 51.0, 40.0);
        let mut art = rectangle(faded, Color::BLACK);
        let mask = rectangle(faded.inflate(2.0, 2.0), Color::gray(0.5));
        art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
        let beside = Rect::new(faded.x1 + 5.5, 5.0, 80.0, 55.0);
        let mut veil = rectangle(beside, Color::BLACK);
        veil.opacity = 0.5;
        // Keep the planned width at 41 pt, inside the antialiasing margin of the masked art.
        let art = clip_group(&mut d, shapes::rectangle(faded), FillRule::NonZero, art);
        let group = Node::group(d.alloc_id(), vec![Arc::new(art), Arc::new(veil)]);
        let layer = d.layers[0].id;
        let id = d.insert(Some(layer), 0, group).unwrap();
        let o = FlattenOptions { line_art_ppi: 18.0, gradient_ppi: 18.0, preserve_alpha: true, clip_complex_regions: false, ..Default::default() };

        let planned = plan(&d, &[id], &o, true, None).unwrap();

        let [flat] = planned.flat.as_slice() else { panic!("expected one flat group") };
        let [image] = flat.images.as_slice() else { panic!("expected one image") };
        assert!(flat.regions.iter().any(|(_, fill)| !fill.opaque()));
        let clip = image.raster.as_ref().unwrap().clip.as_ref().unwrap();
        assert!((clip.bounds().unwrap().x1 - beside.x0).abs() < 1e-3);
    }

    /// In a knockout group, the art below shows through an image with see-through pixels or a color mask,
    /// not through an opaque one. A piece of a mesh-warped image hides all inside its outline, unless its
    /// opacity and mask define its knockout shape.
    #[test]
    fn see_through_images_show_the_art_below_them_in_a_knockout_group() {
        let d = Document::new(100.0, 100.0);
        let image = |key: &str, alpha: u8| {
            let mut bytes = std::io::Cursor::new(vec![]);
            image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 0, alpha])).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
            let pixels = Some(Arc::new(ImageBlob::png(bytes.into_inner())));
            let (link, placement) = (None, Default::default());
            let image = ImageObject { key: key.into(), width: 2, height: 2, xf: Affine::IDENTITY, link, placement, pixels };
            Node::new(NodeId(1), NodeKind::Image(Box::new(image)))
        };
        let mut color_masked = image("opaque", 255);
        color_masked.extras_mut().color_mask = Some(Box::new(serde_json::from_value(json!({"key": "masked", "from": "opaque"})).unwrap()));
        let mut masked = image("see-through", 128);
        let white = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
        let outline = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 2.0, 2.0)), white);
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(outline, true)));
        let mut piece = masked.clone();
        piece.extras_mut().warp_piece = true;
        let mut shaped = piece.clone();
        shaped.knockout_shape = true;

        let (o, pixels) = (FlattenOptions::default(), SeeThroughPixels::default());
        // Whether some art shows through each, and whether it hides only as far as it paints too.
        for (case, n, shows, shows_as_far_as_see_through) in [
            ("opaque", image("opaque", 255), false, false),
            ("see-through", image("see-through", 128), true, true),
            ("color mask", color_masked, true, true),
            ("opacity mask", masked, true, false),
            ("warped piece", piece, false, false),
            ("warped piece with a knockout shape", shaped, true, true),
        ] {
            assert_eq!(element_shows_below(&d, &n, &o, &pixels), shows, "{case}");
            assert_eq!(knocked_out_art_shows(&d, &n, &o, &pixels), shows_as_far_as_see_through, "{case}");
        }
    }

    /// The boundary of a filled open path runs straight between its ends. Clip paint near the straight
    /// closing edge overlaps the boundary band, while paint on the curve made by the end handles misses it.
    #[test]
    fn end_handles_do_not_bend_the_boundary_of_a_filled_open_path() {
        let corner = [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)].map(Point::from);
        let mut path = PathData::single(craft_geom::SubPath::polyline(&corner, false));
        path.subpaths[0].anchors[0].h_in = Point::new(-80.0, 90.0);
        path.subpaths[0].anchors[2].h_out = Point::new(10.0, 190.0);
        let paint = |x: f64, y: f64| [(shapes::rectangle(Rect::new(x - 5.0, y - 5.0, x + 5.0, y + 5.0)), FillRule::NonZero)];
        // The middle of the curve is at (-13.75, 117.5).
        assert!(!filled_path_overlaps(&path, FillRule::NonZero, 0.5, &paint(-13.75, 117.5)));
        // The whole box has y > x. Its nearest corner (50, 50.25) is about 0.18 pt from the closing edge.
        let paint = paint(45.0, 55.25);
        let (clip, rule) = &paint[0];
        assert!(po::try_boolean_checked(&path, FillRule::NonZero, clip, *rule, po::BoolOp::Intersect, po::DEFAULT_PRECISION).unwrap().is_empty());
        assert!(filled_path_overlaps(&path, FillRule::NonZero, 0.5, &paint));
    }

    /// The flat art does not take the place of an image that stays. When the other objects have no place
    /// in common, the image flattens with them.
    #[test]
    fn kept_images_leave_a_place_for_the_flat_art() {
        let g = [2, 4, 6];
        let at = |rest: &[usize]| {
            assert_eq!(rest, &[4, 6]);
            Ok(Some(Fit::At(6)))
        };
        let apart = |rest: &[usize]| Ok(Some(Fit::Apart(vec![rest[1]], vec![rest[0]])));
        let unused = |_: &[usize]| -> Result<Option<Fit>> { panic!("the place needs no fit") };
        assert_eq!(place_after_images(&g, 1, 2, &at).unwrap(), (1, 6));
        assert_eq!(place_after_images(&g, 1, 2, &apart).unwrap(), (0, 2));
        assert_eq!(place_after_images(&g, 1, 4, &unused).unwrap(), (1, 4));
        assert_eq!(place_after_images(&g, g.len(), 2, &unused).unwrap(), (0, 2));
    }

    /// Groups of a knockout page and of an opacity mask that is being edited, copied apart from their
    /// layers, take the knockout of the page only where they had it.
    #[test]
    fn copies_of_edited_mask_art_take_no_knockout_from_the_page() {
        let mut d = Document::new(100.0, 100.0);
        d.page_knockout = true;
        let page = d.layers[0].id;
        let mask = d.add_layer(Some("Mask"));
        let [on_page, in_mask] = [page, mask].map(|layer| {
            let group = Node::group(d.alloc_id(), vec![]);
            d.insert(Some(layer), 0, group).unwrap()
        });
        d.mask_edit = Some(vectorcraft_doc::MaskEdit { object: on_page, layer: mask });
        for (mask_knockout, roots, page_knockout, groups) in [
            (Knockout::Neutral, vec![on_page], true, vec![Knockout::Neutral]),
            (Knockout::Neutral, vec![in_mask], false, vec![Knockout::Neutral]),
            (Knockout::Neutral, vec![on_page, in_mask], true, vec![Knockout::Neutral, Knockout::Off]),
            (Knockout::On, vec![on_page, in_mask], true, vec![Knockout::Neutral, Knockout::Neutral]),
        ] {
            d.node_mut(mask).unwrap().knockout = mask_knockout;
            let copy = isolated_roots(&d, &roots, true);
            let found: Vec<Knockout> = copy.layers[0].children().unwrap().iter().map(|n| n.knockout).collect();
            assert_eq!((copy.page_knockout, found), (page_knockout, groups), "{mask_knockout:?}, {roots:?}");
        }
    }

    /// For a file without transparency, a layer at 0% opacity in a knockout page keeps its art, which
    /// removes what is below it. The layer of an opacity mask that is being edited is not in that page and
    /// loses its art.
    #[test]
    fn an_unseen_edited_mask_layer_loses_its_art_on_a_knockout_page() {
        let mut d = Document::new(100.0, 100.0);
        d.page_knockout = true;
        let page = d.layers[0].id;
        let mask = d.add_layer(Some("Mask"));
        let [object, _] = [page, mask].map(|layer| {
            let path = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)), Appearance::default_art());
            let id = d.insert(Some(layer), 0, path).unwrap();
            d.node_mut(layer).unwrap().opacity = 0.0;
            id
        });
        d.mask_edit = Some(vectorcraft_doc::MaskEdit { object, layer: mask });
        let o = FlattenOptions { no_transparency: Some(BTreeSet::new()), ..Default::default() };
        assert!(normalize_layer_transparency(&mut d, &o));
        let paths = |layer: NodeId| {
            let mut found = 0;
            d.node(layer).unwrap().walk(&mut |n| found += usize::from(n.path_data().is_some()));
            found
        };
        assert_eq!((paths(page), paths(mask)), (1, 0));
    }

    /// Two equal distorted Repeaters of `d`, and the number of generated objects that one of them takes.
    fn distorted_repeaters(d: &mut Document) -> ([Node; 2], usize) {
        use vectorcraft_doc::{RepeatKind, RepeatSpec, repeater::BoundaryDistortion};

        let mut square = |side| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, side, side)), Appearance::default_art()));
        let mut spec = RepeatSpec::repeater(vec![square(10.0)], square(30.0));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.clipped = false;
        grid.distorted = true;
        let effect = Effect { id: "distort.transform".into(), params: json!({"moveH": 20}), visible: true };
        grid.boundary_distortion = Some(Box::new(BoundaryDistortion { outline: None, effects: vec![effect] }));
        let mut first = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
        // A geometry effect of its own, which is no transparency.
        first.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 1}), visible: true });
        let second = d.reid(&first);
        // The least room in which one of them applies in full. It holds the baked art, and what making it
        // takes besides.
        let alone = isolated_doc(d, vec![second.clone()]);
        let fits = |limit: &usize| effects::with_repeater_allowance(*limit, || effects::incomplete_in_isolated_document(&alone, &[false])) == [false];
        let art = effects::bake_art(d, &second).unwrap().count_with_masks();
        let cost = (art..4 * art).find(fits).expect("room for one of them");
        ([first, second], cost)
    }

    /// Of objects that share the room for one distorted Repeater, only the Repeater past it is incomplete.
    /// One that shows transparency takes the room before an opaque one under it.
    #[test]
    fn only_the_objects_past_a_shared_limit_are_incomplete() {
        for (see_through, expected) in [(false, [false, true, false]), (true, [true, false, false])] {
            let mut d = Document::new(100.0, 100.0);
            let ([first, mut second], cost) = distorted_repeaters(&mut d);
            second.opacity = if see_through { 0.5 } else { 1.0 };
            let mut path = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(60.0, 60.0, 80.0, 80.0)), Appearance::default_art());
            path.opacity = 0.5;
            path.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 5, "copies": 1}), visible: true });
            let roots = [first, second, path].map(Arc::new);

            let mut incomplete = [false; 3];
            let reaches = roots.each_ref().map(|n| reach(n));
            let note = || note_past_shared_limit(&d, &roots, &reaches, &[false; 3], &mut incomplete, &FlattenOptions::default());
            effects::with_repeater_allowance(cost, note);
            assert_eq!(incomplete, expected, "see-through: {see_through}");
        }
    }

    /// An object that shows transparency only in a symbol whose art has a hidden root, which instances draw,
    /// takes the room for one distorted Repeater before an opaque object under it. So does one that shows it
    /// in a symbol inside such art.
    #[test]
    fn see_through_symbols_with_a_hidden_root_take_the_shared_limit_first() {
        let instance = |d: &mut Document, symbol: &str| {
            Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY }))
        };
        for (opacity, nested, expected) in [(1.0, false, [false, true]), (0.5, false, [true, false]), (0.5, true, [true, false])] {
            let mut d = Document::new(100.0, 100.0);
            let ([first, second], cost) = distorted_repeaters(&mut d);
            let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(60.0, 60.0, 80.0, 80.0)), Appearance::default_art());
            (art.visible, art.opacity) = (nested, opacity);
            d.symbols.push(Symbol { name: "Art".into(), art: Arc::new(art), dynamic: false });
            if nested {
                let member = instance(&mut d, "Art");
                let mut outer = Node::group(d.alloc_id(), vec![member]);
                outer.visible = false;
                d.symbols.push(Symbol { name: "Outer".into(), art: Arc::new(outer), dynamic: false });
            }
            let shown = instance(&mut d, if nested { "Outer" } else { "Art" });
            let group = Node::group(d.alloc_id(), vec![Arc::new(second), shown]);
            let roots = [first, group].map(Arc::new);

            let mut incomplete = [false; 2];
            let reaches = roots.each_ref().map(|n| reach(n));
            let note = || note_past_shared_limit(&d, &roots, &reaches, &[false; 2], &mut incomplete, &FlattenOptions::default());
            effects::with_repeater_allowance(cost, note);
            assert_eq!(incomplete, expected, "opacity: {opacity}, nested: {nested}");
        }
    }

    /// An object whose only transparency is in the symbol of a hidden blend key takes the room for one
    /// distorted Repeater before an opaque object under it when the step of the blend copies that key. It does
    /// not when the step copies the other key, nor when the hidden instance is in a group.
    #[test]
    fn see_through_symbols_of_hidden_blend_keys_take_the_shared_limit_first() {
        // The symbol and the visibility of each key. The one step copies the second.
        let (hidden_clear, solid) = (("Clear", false), ("Solid", true));
        for (what, blended, keys, expected) in [
            ("opaque hidden keys", true, [("Solid", false); 2], [false, true]),
            ("see-through hidden keys", true, [hidden_clear; 2], [true, false]),
            ("a step of the hidden key", true, [solid, hidden_clear], [true, false]),
            ("a step of the opaque key", true, [hidden_clear, solid], [false, true]),
            ("a group", false, [solid, hidden_clear], [false, true]),
        ] {
            let mut d = Document::new(100.0, 100.0);
            let ([first, second], cost) = distorted_repeaters(&mut d);
            for (name, opacity) in [("Clear", 0.5), ("Solid", 1.0)] {
                let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(60.0, 60.0, 80.0, 80.0)), Appearance::default_art());
                art.opacity = opacity;
                d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
            }
            let children = keys.map(|(symbol, visible)| {
                let kind = NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY };
                let mut key = Node::new(d.alloc_id(), kind);
                key.visible = visible;
                Arc::new(key)
            });
            let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), no_spine: true, ..Default::default() };
            let kind = if blended {
                NodeKind::Blend { children: children.to_vec(), spec: Box::new(spec) }
            } else {
                NodeKind::Group { children: children.to_vec(), clip: false }
            };
            let holder = Node::new(d.alloc_id(), kind);
            let group = Node::group(d.alloc_id(), vec![Arc::new(second), Arc::new(holder)]);
            let roots = [first, group].map(Arc::new);

            let mut incomplete = [false; 2];
            let reaches = roots.each_ref().map(|n| reach(n));
            let note = || note_past_shared_limit(&d, &roots, &reaches, &[false; 2], &mut incomplete, &FlattenOptions::default());
            effects::with_repeater_allowance(cost, note);
            assert_eq!(incomplete, expected, "{what}");
        }
    }

    /// Two blends in a group share the limit on the objects in their steps. Past it, the symbols are unknown.
    #[test]
    fn symbols_of_hidden_blend_keys_are_unknown_past_the_limit_on_step_objects() {
        let blend = |id: u64, symbol: &str| {
            let key = |id| {
                let mut key = Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
                key.visible = false;
                Arc::new(key)
            };
            let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), no_spine: true, ..Default::default() };
            Arc::new(Node::new(NodeId(id), NodeKind::Blend { children: vec![key(id + 1), key(id + 2)], spec: Box::new(spec) }))
        };
        let group = Node::group(NodeId(1), vec![blend(10, "First"), blend(20, "Second")]);
        let both = HashSet::from(["First", "Second"].map(String::from));
        assert_eq!(drawn_symbols(&group, &Cell::new(2)), Some(both));
        assert_eq!(drawn_symbols(&group, &Cell::new(1)), None);
    }

    /// A symbol instance is measured by its placed art, and a hidden member of a group is left out.
    #[test]
    fn placed_bounds_hold_the_visible_art_of_symbols() {
        let mut d = Document::new(100.0, 100.0);
        let mut square = |x: f64| Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 40.0, 40.0)), Appearance::default());
        let (art, mut hidden) = (square(0.0), square(500.0));
        hidden.visible = false;
        d.symbols.push(Symbol { name: "S".into(), art: Arc::new(art), dynamic: false });
        let xf = Affine::translate((100.0, 0.0));
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf });
        let group = Node::group(d.alloc_id(), vec![Arc::new(instance), Arc::new(hidden)]);
        assert_eq!(placed_bounds(&group, &d.symbol_boxes()), Some(Rect::new(100.0, 0.0, 140.0, 40.0)));
    }

    /// Of two distorted Repeaters with room for one, the one whose effects apply in full is baked, also
    /// when it is above the other. The objects keep their order.
    #[test]
    fn whole_roots_get_the_repeater_budget_before_incomplete_roots() {
        let mut d = Document::new(100.0, 100.0);
        let ([first, second], cost) = distorted_repeaters(&mut d);
        let (first_id, second_id) = (first.id, second.id);
        let tmp = isolated_doc(&d, vec![first, second]);

        let baked = effects::with_repeater_allowance(cost, || bake_whole_roots_first(tmp, &[false, false], &[true, false]));
        let children = baked.layers[0].children().unwrap();
        assert_eq!(children.iter().map(|c| c.id).collect::<Vec<_>>(), [first_id, second_id]);
        assert!(matches!(children[0].kind, NodeKind::Repeat(_)));
        assert!(matches!(children[1].kind, NodeKind::Group { .. }));
    }

    /// A brush counts as able to paint see-through art when type in its art has a brush on its frame or
    /// type path, as when the brush is on the type itself.
    #[test]
    fn brush_art_with_a_brush_on_its_type_frame_can_paint_see_through() {
        let d = Document::new(10.0, 10.0);
        for (brushed, on_frame) in [(false, true), (true, true), (true, false)] {
            let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
            look.stroke_mut().unwrap().brush = brushed.then(|| "Pale".into());
            let mut text = vectorcraft_doc::TextObject::point((0.0, 0.0).into(), "H", Default::default());
            text.type_path_paint = on_frame.then(|| Box::new(look.clone()));
            let mut art = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
            if !on_frame {
                art.appearance = look.into();
            }
            let kind = BrushKind::Scatter(vectorcraft_brush::Scatter { art, ..Default::default() });
            let brush = Brush { name: "Outer".into(), kind };
            assert_eq!(can_paint_see_through(&d, &FlattenOptions::default(), &brush), brushed, "brushed {brushed}, on the frame {on_frame}");
        }
    }

    /// Isolate Blending and Knockout Group of a layer count when an object in it draws art kept
    /// elsewhere, which can be see-through or blend. An opaque object and an image do not count. A
    /// piece of a warped image counts for Knockout Group. Blend steps can draw hidden keys, guides,
    /// and strokes that gain width. Hidden fills and strokes, empty strokes without visible
    /// effects, and the stored appearance of compound path members do not count.
    #[test]
    fn a_layers_settings_count_with_art_from_a_symbol_pattern_or_brush() {
        let pattern = || Paint::Pattern { pattern: "Tile".into(), xf: Default::default() };
        let square = |look| Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
        let text = |change: &dyn Fn(&mut vectorcraft_doc::TextObject)| {
            let mut t = vectorcraft_doc::TextObject::point((0.0, 0.0).into(), "H", Default::default());
            change(&mut t);
            Node::new(NodeId(1), NodeKind::Text(Box::new(t)))
        };
        let mut brushed = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        brushed.stroke_mut().unwrap().brush = Some("Dots".into());
        let image =
            ImageObject { key: "photo".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let image = Node::new(NodeId(1), NodeKind::Image(Box::new(image)));
        let clip = square(Appearance::basic(Paint::None, Paint::None, 0.0));
        let mut piece = Node::group(NodeId(4), vec![Arc::new(clip), Arc::new(image.clone())]);
        piece.set_clips(true);
        piece.extras_mut().warp_piece = true;
        let mut hidden_fill = Appearance::basic(pattern(), Paint::None, 0.0);
        hidden_fill.fill_mut().unwrap().visible = false;
        let mut hidden_brush = brushed.clone();
        hidden_brush.stroke_mut().unwrap().visible = false;
        let blending = |guide_path: bool| {
            let mut n = square(Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            n.blend = BlendMode::Multiply;
            let NodeKind::Path { guide, .. } = &mut n.kind else { panic!("a path") };
            *guide = guide_path;
            n
        };
        let mut guides = Node::group(NodeId(5), vec![Arc::new(blending(true))]);
        guides.blend = BlendMode::Multiply;
        let mut compound = Node::new(NodeId(6), NodeKind::Compound { children: vec![Arc::new(blending(true))], rule: FillRule::NonZero });
        compound.blend = BlendMode::Multiply;
        let mut empty_compound = Node::new(NodeId(7), NodeKind::Compound { children: vec![], rule: FillRule::NonZero });
        empty_compound.blend = BlendMode::Multiply;
        // A blend shows its steps between hidden keys too.
        let mut key = blending(false);
        key.visible = false;
        let steps = NodeKind::Blend { children: vec![Arc::new(key.clone()), Arc::new(key)], spec: Default::default() };
        let mut hidden_keys = Node::new(NodeId(8), steps);
        let normal_with_hidden_keys = hidden_keys.clone();
        hidden_keys.blend = BlendMode::Multiply;
        let empty_group = Arc::new(Node::group(NodeId(9), vec![]));
        let mut empty_blend = Node::new(NodeId(10), NodeKind::Blend { children: vec![empty_group], spec: Default::default() });
        empty_blend.blend = BlendMode::Multiply;
        let guide_keys = NodeKind::Blend { children: vec![Arc::new(blending(true)), Arc::new(blending(true))], spec: Default::default() };
        let normal_with_guide_keys = Node::new(NodeId(11), guide_keys);
        let stroke = |width| Appearance::basic(Paint::None, Paint::solid(Color::BLACK), width);
        let multiply = |width| {
            let mut look = stroke(width);
            look.stroke_mut().unwrap().blend = BlendMode::Multiply;
            look
        };
        let mut faint = stroke(0.0);
        faint.stroke_mut().unwrap().opacity = 0.5;
        let mut with_effect = multiply(0.0);
        with_effect.stroke_mut().unwrap().effects.push(Effect { id: "rasterize".into(), params: json!({"background": "white"}), visible: true });
        let mut thin_brush = brushed.clone();
        thin_brush.stroke_mut().unwrap().width = 0.0;
        // The one step takes the blend mode and the brush of the second key.
        let one_step = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
        let blend = |left, right| {
            let children = vec![Arc::new(left), Arc::new(right)];
            Node::new(NodeId(12), NodeKind::Blend { children, spec: Box::new(one_step.clone()) })
        };
        // The steps nearest to a key take its blend mode.
        let three_steps = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(3), ..Default::default() };
        let three_keys = |looks: [Appearance; 3]| {
            let children = looks.map(|look| Arc::new(square(look))).to_vec();
            Node::new(NodeId(12), NodeKind::Blend { children, spec: Box::new(three_steps.clone()) })
        };
        let two_members = |a, b| Node::group(NodeId(13), vec![Arc::new(square(a)), Arc::new(square(b))]);
        let mut unpainted = stroke(1.0);
        unpainted.stroke_mut().unwrap().paint = Paint::None;
        let mut thin_pattern = stroke(0.0);
        thin_pattern.stroke_mut().unwrap().paint = pattern();
        // The first of three steps still has the pattern.
        let pattern_steps = |other: Appearance| {
            let mut n = blend(square(thin_pattern.clone()), square(other));
            if let NodeKind::Blend { spec, .. } = &mut n.kind {
                spec.spacing = vectorcraft_doc::BlendSpacing::Steps(3);
            }
            n
        };
        // One more fill, without paint, so that the rows of the keys do not match.
        let another_fill = |mut look: Appearance| {
            look.items.insert(0, AppearanceItem::Fill(FillLayer::new(Paint::None)));
            look
        };
        // The row of the wide stroke is not that of the Multiply stroke.
        let two_strokes = |lower: Appearance, upper: Appearance| {
            let mut look = lower;
            look.items.extend(upper.items.iter().filter(|i| !i.is_fill()).cloned());
            look
        };
        let group_key = |look| Node::group(NodeId(13), vec![Arc::new(square(look))]);
        let compound_path = |member| Node::new(NodeId(14), NodeKind::Compound { children: vec![Arc::new(member)], rule: FillRule::NonZero });
        let mut faint_member = square(Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        faint_member.opacity = 0.5;
        let mut patterned_compound = compound_path(square(Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)));
        patterned_compound.appearance.set_fill(pattern());
        // Whether Isolate Blending and Knockout Group count.
        let cases = [
            ("a plain square", square(Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)), (false, false)),
            ("plain type", text(&|_| ()), (false, false)),
            ("an image", image, (false, false)),
            ("a piece of a warped image", piece, (false, true)),
            ("a symbol", Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Affine::IDENTITY }), (true, true)),
            ("a pattern", square(Appearance::basic(pattern(), Paint::None, 0.0)), (true, true)),
            ("a brush", square(brushed.clone()), (true, true)),
            ("a hidden pattern", square(hidden_fill), (false, false)),
            ("a hidden brush", square(hidden_brush.clone()), (false, false)),
            ("a hidden brush on a type path", text(&|t| t.type_path_paint = Some(Box::new(hidden_brush.clone()))), (false, false)),
            ("a blending square", blending(false), (true, true)),
            ("a blending guide", blending(true), (false, false)),
            ("a blending group of guides", guides, (false, false)),
            ("a blending compound path of guides", compound, (true, true)),
            ("a blending compound path without pieces", empty_compound, (false, false)),
            ("a blending blend with hidden keys", hidden_keys, (true, true)),
            ("a blending blend containing an empty group", empty_blend, (false, false)),
            ("a Normal blend with hidden Multiply keys", normal_with_hidden_keys, (true, true)),
            ("a Normal blend with Multiply guide keys", normal_with_guide_keys, (true, true)),
            ("a brush on a type path", text(&|t| t.type_path_paint = Some(Box::new(brushed.clone()))), (true, true)),
            ("characters with a pattern", text(&|t| t.runs[0].style.fill = pattern()), (true, true)),
            ("an inline graphic", text(&|t| t.runs[0].inline = Some(vectorcraft_doc::InlineArt::new("Dot"))), (true, true)),
            ("a zero-width Multiply stroke", square(multiply(0.0)), (false, false)),
            ("a zero-width stroke at half opacity", square(faint), (false, false)),
            ("a Multiply stroke with width", square(multiply(1.0)), (true, true)),
            (
                "a zero-width Multiply stroke on a type path",
                text(&|t| {
                    t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 24.0)) };
                    t.type_path_paint = Some(Box::new(multiply(0.0)));
                }),
                (false, false),
            ),
            (
                "a Multiply stroke with width on a type path",
                text(&|t| {
                    t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 24.0)) };
                    t.type_path_paint = Some(Box::new(multiply(1.0)));
                }),
                (true, true),
            ),
            ("a zero-width Multiply stroke with a visible effect", square(with_effect), (true, true)),
            ("a blend with two zero-width Multiply strokes", blend(square(multiply(0.0)), square(multiply(0.0))), (false, false)),
            ("a blend with two zero-width brush strokes", blend(square(thin_brush.clone()), square(thin_brush.clone())), (false, false)),
            (
                "a wide stroke two keys from a zero-width Multiply stroke",
                three_keys([multiply(0.0), Appearance::default(), stroke(10.0)]),
                (false, false),
            ),
            (
                "a wide stroke in the key after a zero-width Multiply stroke",
                three_keys([multiply(0.0), stroke(10.0), Appearance::default()]),
                (true, true),
            ),
            (
                "a wide stroke in the key before a zero-width Multiply stroke",
                three_keys([Appearance::default(), stroke(10.0), multiply(0.0)]),
                (true, true),
            ),
            (
                "a wide stroke in another row than a zero-width Multiply stroke",
                blend(square(two_strokes(multiply(0.0), stroke(0.0))), square(two_strokes(stroke(0.0), stroke(10.0)))),
                (false, false),
            ),
            (
                "a wide stroke without paint beside a zero-width Multiply stroke",
                blend(square(multiply(0.0)), square(unpainted.clone())),
                (false, false),
            ),
            ("a wide stroke without paint beside a zero-width pattern stroke", pattern_steps(unpainted.clone()), (true, true)),
            (
                "a wide stroke without paint beside a zero-width pattern stroke, in rows that differ",
                pattern_steps(another_fill(unpainted)),
                (false, false),
            ),
            (
                "a wide stroke with paint beside a zero-width pattern stroke, in rows that differ",
                pattern_steps(another_fill(stroke(1.0))),
                (true, true),
            ),
            (
                "a wide stroke in another member than a zero-width brush stroke",
                blend(two_members(thin_brush.clone(), stroke(0.0)), two_members(stroke(0.0), stroke(10.0))),
                (false, false),
            ),
            (
                "a zero-width brush stroke on a path that blends with a group with a wide stroke",
                blend(group_key(stroke(10.0)), square(thin_brush.clone())),
                (true, true),
            ),
            ("a zero-width Multiply stroke that a step draws", blend(square(stroke(1.0)), square(multiply(0.0))), (true, true)),
            ("a zero-width Multiply stroke that no step draws", blend(square(multiply(0.0)), square(stroke(1.0))), (false, false)),
            ("a zero-width brush stroke that a step draws", blend(square(stroke(1.0)), square(thin_brush.clone())), (true, true)),
            ("a zero-width brush stroke that no step draws", blend(square(thin_brush.clone()), square(stroke(1.0))), (false, false)),
            ("a zero-width brush stroke in a group that a step draws", blend(group_key(stroke(1.0)), group_key(thin_brush.clone())), (true, true)),
            ("a zero-width brush stroke in a group that no step draws", blend(group_key(thin_brush), group_key(stroke(1.0))), (false, false)),
            ("a compound path with a patterned member", compound_path(square(Appearance::basic(pattern(), Paint::None, 0.0))), (false, false)),
            ("a compound path with a member at half opacity", compound_path(faint_member), (false, false)),
            ("a compound path with its own pattern", patterned_compound, (true, true)),
        ];
        for (what, art, (isolated, knocked_out)) in cases {
            // Art in a group counts too.
            let group = Node::group(NodeId(2), vec![Arc::new(art)]);
            let mut layer = Node::layer(NodeId(3), "Art", vectorcraft_doc::LayerColor::Preset(0));
            layer.children_mut().unwrap().push(Arc::new(group));
            assert!(!setting_changes_art(&layer), "{what} in a layer without settings");
            layer.isolate = true;
            assert_eq!(setting_changes_art(&layer), isolated, "{what} in a layer with Isolate Blending");
            (layer.isolate, layer.knockout) = (false, Knockout::On);
            assert_eq!(setting_changes_art(&layer), knocked_out, "{what} in a layer with Knockout Group");
            layer.isolate = true;
            Arc::make_mut(&mut layer.children_mut().unwrap()[0]).visible = false;
            assert!(!setting_changes_art(&layer), "{what} in a hidden group");
        }
    }

    /// The fills and strokes of a layer, and those of a group in it, count for its Isolate Blending and
    /// Knockout Group where they paint art of the layer: a blend mode counts for both, see-through paint
    /// for Knockout Group, and a pattern for both. See-through paint counts also when it paints a single
    /// object, which looks the same with and without Knockout Group.
    #[test]
    fn a_layers_settings_count_with_fills_and_strokes_of_layers_and_groups() {
        let square = Node::path(
            NodeId(1),
            shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let stroke = |change: &dyn Fn(&mut vectorcraft_doc::StrokeLayer)| {
            let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
            change(look.stroke_mut().unwrap());
            look
        };
        let tile = Paint::Pattern { pattern: "Tile".into(), xf: Default::default() };
        let cases = [
            ("an opaque stroke", stroke(&|_| ()), (false, false)),
            ("a see-through stroke", stroke(&|s| s.opacity = 0.5), (false, true)),
            ("a Multiply stroke", stroke(&|s| s.blend = BlendMode::Multiply), (true, true)),
            ("a hidden Multiply stroke", stroke(&|s| (s.blend, s.visible) = (BlendMode::Multiply, false)), (false, false)),
            ("a zero-width Multiply stroke", stroke(&|s| (s.blend, s.width) = (BlendMode::Multiply, 0.0)), (false, false)),
            ("a pattern stroke", stroke(&|s| s.paint = tile.clone()), (true, true)),
        ];
        for (what, look, (isolated, knocked_out)) in cases {
            for on_layer in [true, false] {
                let mut group = Node::group(NodeId(2), vec![Arc::new(square.clone())]);
                let mut layer = Node::layer(NodeId(3), "Art", vectorcraft_doc::LayerColor::Preset(0));
                let painted = if on_layer { &mut layer } else { &mut group };
                painted.appearance = look.clone().into();
                layer.children_mut().unwrap().push(Arc::new(group));
                assert!(!setting_changes_art(&layer), "{what} without settings, on the layer {on_layer}");
                layer.isolate = true;
                assert_eq!(setting_changes_art(&layer), isolated, "{what} with Isolate Blending, on the layer {on_layer}");
                (layer.isolate, layer.knockout) = (false, Knockout::On);
                assert_eq!(setting_changes_art(&layer), knocked_out, "{what} with Knockout Group, on the layer {on_layer}");
                layer.isolate = true;
                layer.children_mut().unwrap().clear();
                assert!(!setting_changes_art(&layer), "{what} without art, on the layer {on_layer}");
            }
        }
    }

    /// An image with see-through pixels counts when it is a hidden key of a blend, whose steps draw it,
    /// and not when it is hidden outside a blend or the only key.
    #[test]
    fn a_see_through_image_in_a_hidden_blend_key_counts() {
        let image =
            ImageObject { key: "photo".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let mut hidden = Node::new(NodeId(1), NodeKind::Image(Box::new(image)));
        hidden.visible = false;
        let hidden = Arc::new(hidden);
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
        let blend = |children| Node::new(NodeId(2), NodeKind::Blend { children, spec: Box::new(spec.clone()) });
        let o = FlattenOptions { no_transparency: Some(BTreeSet::from(["photo".to_owned()])), ..Default::default() };
        assert!(o.draws_see_through_image(&blend(vec![hidden.clone(), hidden.clone()])));
        assert!(!o.draws_see_through_image(&blend(vec![hidden.clone()])));
        assert!(!o.draws_see_through_image(&Node::group(NodeId(2), vec![hidden.clone(), hidden])));
    }

    /// The blend mode of a hidden key counts for the settings of a layer when the step of a blend copies
    /// that key, and not when the step copies the other key: the key in a group, or in a blend that is
    /// itself a key, counts the same way. A step between a group and a group that clips copies the nearer
    /// key, and the one in the middle copies the second.
    #[test]
    fn a_layers_settings_count_with_the_hidden_blend_key_that_a_step_draws() {
        let square = |id| {
            Node::path(
                NodeId(id),
                shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
                Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
            )
        };
        let mut multiply = square(2);
        multiply.blend = BlendMode::Multiply;
        let mut hidden = Node::group(NodeId(1), vec![Arc::new(multiply)]);
        hidden.visible = false;
        let mut clip = Node::group(NodeId(3), vec![Arc::new(square(4)), Arc::new(square(5))]);
        clip.set_clips(true);
        let (hidden, clip) = (Arc::new(hidden), Arc::new(clip));
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
        let blend = |id, children| Node::new(NodeId(id), NodeKind::Blend { children, spec: Box::new(spec.clone()) });
        for (keys, want) in [([hidden.clone(), clip.clone()], false), ([clip, hidden], true)] {
            let inner = blend(6, keys.to_vec());
            let mut key = Node::group(NodeId(7), vec![Arc::new(inner.clone())]);
            key.visible = false;
            let key = Arc::new(key);
            for (what, art) in [("a blend", inner), ("a blend in a hidden key", blend(8, vec![key.clone(), key]))] {
                assert_eq!(reads_backdrop(&art), want, "{what} over the art below it");
                let mut layer = Node::layer(NodeId(9), "Art", vectorcraft_doc::LayerColor::Preset(0));
                layer.children_mut().unwrap().push(Arc::new(art));
                layer.isolate = true;
                assert_eq!(setting_changes_art(&layer), want, "{what} with Isolate Blending");
                (layer.isolate, layer.knockout) = (false, Knockout::On);
                assert_eq!(setting_changes_art(&layer), want, "{what} with Knockout Group");
            }
        }
    }

    /// A blend mode and an opacity count for the settings of a layer on the art that a Repeater copies, and not
    /// on its boundary, which does not draw.
    #[test]
    fn a_layers_settings_count_the_copied_art_of_a_repeater_and_not_its_boundary() {
        let square = |id, side, (blend, opacity)| {
            let path = shapes::rectangle(Rect::new(0.0, 0.0, side, side));
            let mut n = Node::path(NodeId(id), path, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            (n.blend, n.opacity) = (blend, opacity);
            Arc::new(n)
        };
        let (plain, multiply, faint) = ((BlendMode::Normal, 1.0), (BlendMode::Multiply, 1.0), (BlendMode::Normal, 0.5));
        let cases = [
            ("a Multiply boundary", plain, multiply, (false, false)),
            ("a boundary at half opacity", plain, faint, (false, false)),
            ("copies that Multiply", multiply, plain, (true, true)),
            ("copies at half opacity", faint, plain, (false, true)),
        ];
        for (what, copied, boundary, (blends, knocked_out)) in cases {
            let spec = vectorcraft_doc::RepeatSpec::repeater(vec![square(1, 10.0, copied)], square(2, 30.0, boundary));
            let repeater = Node::new(NodeId(3), NodeKind::Repeat(spec));
            assert_eq!(reads_backdrop(&repeater), blends, "{what} over the art below it");
            let mut layer = Node::layer(NodeId(4), "Art", vectorcraft_doc::LayerColor::Preset(0));
            layer.children_mut().unwrap().push(Arc::new(repeater));
            layer.isolate = true;
            assert_eq!(setting_changes_art(&layer), blends, "{what} with Isolate Blending");
            (layer.isolate, layer.knockout) = (false, Knockout::On);
            assert_eq!(setting_changes_art(&layer), knocked_out, "{what} with Knockout Group");
        }
    }

    /// The fill of a type frame has an overprint of its own. It shows where the frame has a paint and an
    /// area, and flattening without Preserve Overprints drops it whether it shows or not.
    #[test]
    fn flattening_drops_the_overprint_of_a_type_frame() {
        let d = Document::new(100.0, 100.0);
        let drops = FlattenOptions { preserve_overprints: false, ..FlattenOptions::default() };
        let frame_of = |n: &Node| match &n.kind {
            NodeKind::Text(t) => t.type_path_paint.as_deref().and_then(Appearance::fill).map(|fill| fill.overprint),
            _ => None,
        };
        let effect = |id: &str, visible| vec![Effect { id: id.into(), params: serde_json::json!({}), visible }];
        for (what, paint, height, effects, overprint, shown) in [
            ("a painted frame", Paint::solid(Color::BLACK), 50.0, vec![], true, true),
            ("a frame that knocks out", Paint::solid(Color::BLACK), 50.0, vec![], false, false),
            ("a frame without a paint", Paint::None, 50.0, vec![], true, false),
            ("a frame without an area", Paint::solid(Color::BLACK), 0.0, vec![], true, false),
            ("such a frame that an effect of the type reshapes", Paint::solid(Color::BLACK), 0.0, effect("distort.roughen", true), true, true),
            ("such a frame with a hidden effect", Paint::solid(Color::BLACK), 0.0, effect("distort.roughen", false), true, false),
            ("such a frame with a shadow", Paint::solid(Color::BLACK), 0.0, effect("stylize.dropShadow", true), true, false),
        ] {
            let mut look = Appearance::basic(paint, Paint::None, 0.0);
            look.fill_mut().unwrap().overprint = overprint;
            let mut text = vectorcraft_doc::TextObject::point((0.0, 0.0).into(), "", Default::default());
            text.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 100.0, height)) };
            text.type_path_paint = Some(Box::new(look));
            let mut n = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
            n.appearance.effects = effects;
            assert_eq!(drops_shown_overprint(&d, &n, &drops), shown, "{what}: the preview marks it");
            assert_eq!(overprints(&n), overprint, "{what}");
            drop_overprints(&mut n);
            assert_eq!(frame_of(&n), Some(false), "{what}: the flag is dropped");
        }
    }

    /// The overprint of a hidden key shows when the step of a blend draws that key, and counts too when the
    /// steps hold more objects than the walk looks at. A blend without an overprint never counts.
    #[test]
    fn an_overprint_of_a_hidden_blend_key_shows_where_a_step_draws_it() {
        let d = Document::new(10.0, 10.0);
        let symbols = d.symbol_boxes();
        let square = |id, overprint| {
            let mut look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            look.fill_mut().unwrap().overprint = overprint;
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look))
        };
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
        for overprint in [true, false] {
            let mut hidden = Node::group(NodeId(1), vec![square(2, overprint)]);
            hidden.visible = false;
            let mut clip = Node::group(NodeId(3), vec![square(4, false), square(5, false)]);
            clip.set_clips(true);
            let (hidden, clip) = (Arc::new(hidden), Arc::new(clip));
            // The one step copies the second key.
            for (children, drawn) in [(vec![hidden.clone(), clip.clone()], false), (vec![clip, hidden], true)] {
                let blend = Node::new(NodeId(6), NodeKind::Blend { children, spec: Box::new(spec.clone()) });
                let shows = |left| shows_overprint(&symbols, &blend, OverprintAround::UNBOUNDED, &Cell::new(left));
                assert_eq!(shows(MAX_STEP_NODES), overprint && drawn, "overprint {overprint}, drawn {drawn}");
                assert_eq!(shows(0), overprint, "past the limit: overprint {overprint}, drawn {drawn}");
            }
        }
    }

    /// The overprint of a stroke without width shows when a step of a blend gives that stroke a width, and
    /// not when the step takes the overprint setting of the other key.
    #[test]
    fn an_overprint_of_a_blend_key_without_stroke_width_shows_where_a_step_draws_it() {
        let d = Document::new(10.0, 10.0);
        let symbols = d.symbol_boxes();
        let square = |id, width, overprint| {
            let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), width);
            look.stroke_mut().unwrap().overprint = overprint;
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look))
        };
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
        let (thin, wide) = (square(1, 0.0, true), square(2, 4.0, false));
        // The one step takes the overprint setting of the second key.
        for (children, drawn) in [
            (vec![thin.clone(), wide.clone()], false),
            (vec![wide.clone(), thin.clone()], true),
            (vec![thin.clone(), thin.clone()], false),
            (vec![square(3, 4.0, true), wide], true),
        ] {
            let keys: Vec<u64> = children.iter().map(|key| key.id.0).collect();
            let blend = Node::new(NodeId(6), NodeKind::Blend { children, spec: Box::new(spec.clone()) });
            let shows = shows_overprint(&symbols, &blend, OverprintAround::UNBOUNDED, &Cell::new(MAX_STEP_NODES));
            assert_eq!(shows, drawn, "keys {keys:?}");
        }
    }

    /// A blend whose keys are blends looks at steps of its own only for strokes that its steps can change:
    /// a stroke without width in a key of an inner blend counts in the steps of that blend.
    #[test]
    fn a_blend_of_blends_looks_at_the_strokes_without_width_once() {
        let square = |id, width| {
            let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), width);
            Arc::new(Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look))
        };
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
        let blend = |id, children| Arc::new(Node::new(NodeId(id), NodeKind::Blend { children, spec: Box::new(spec.clone()) }));
        let inner = |id| blend(id, vec![square(id + 1, 0.0), square(id + 2, 4.0)]);
        let outer = blend(1, vec![inner(10), inner(20)]);
        let left = Cell::new(2);
        assert!(!reads_backdrop_within(&outer, &left), "nothing in it blends");
        assert_eq!(left.get(), 0, "one step of each inner blend");
    }

    /// A see-through member of a hidden key counts when the step of a blend copies that key, and not when
    /// the step copies the other key. A step between a group and a group that clips copies the nearer
    /// key, and the one in the middle copies the second.
    #[test]
    fn a_hidden_see_through_key_that_no_step_draws_does_not_count() {
        let square = |id| {
            Node::path(
                NodeId(id),
                shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
                Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
            )
        };
        let mut faded = square(2);
        faded.opacity = 0.5;
        let mut hidden = Node::group(NodeId(1), vec![Arc::new(faded)]);
        hidden.visible = false;
        let mut clip = Node::group(NodeId(3), vec![Arc::new(square(4)), Arc::new(square(5))]);
        clip.set_clips(true);
        let (hidden, clip) = (Arc::new(hidden), Arc::new(clip));
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
        let shows = |children| {
            let blend = Node::new(NodeId(6), NodeKind::Blend { children, spec: Box::new(spec.clone()) });
            FlattenOptions::default().shows_transparency(&Document::new(10.0, 10.0), &blend)
        };
        assert!(!shows(vec![hidden.clone(), clip.clone()]), "the step copies the opaque key");
        assert!(shows(vec![clip.clone(), hidden.clone()]), "the step copies the see-through key");
        // The step of a hidden blend holds a copy of a blend in it, whose own step counts the same way.
        for (inner, want) in [(vec![hidden.clone(), clip.clone()], false), (vec![clip, hidden], true)] {
            let nested = NodeKind::Blend { children: inner, spec: Box::new(spec.clone()) };
            let mut key = Node::group(NodeId(7), vec![Arc::new(Node::new(NodeId(8), nested))]);
            key.visible = false;
            let key = Arc::new(key);
            assert_eq!(shows(vec![key.clone(), key]), want, "a blend in a hidden key");
        }

        let hidden_square = |id| {
            let mut key = square(id);
            key.visible = false;
            key.opacity = 0.5;
            Arc::new(key)
        };
        let children = vec![hidden_square(9), hidden_square(10)];
        let blend = Arc::new(Node::new(NodeId(11), NodeKind::Blend { children, spec: Box::new(spec) }));
        let opaque = Arc::new(square(12));
        let mut group = Node::group(NodeId(13), vec![blend, opaque]);
        group.set_clips(true);
        let options = FlattenOptions::default();
        let doc = Document::new(10.0, 10.0);
        assert!(!options.shows_transparency(&doc, &group), "the blend clips the opaque square");
        group.children_mut().unwrap().swap(0, 1);
        assert!(options.shows_transparency(&doc, &group), "the square clips the see-through blend");
    }

    #[test]
    fn symbol_transparency_scan_limits_modified_instances() {
        // Each level's art is a group of four instances: five nodes.
        for (levels, budget) in [(1, 128), (1, 4), (12, 128)] {
            let mut d = Document::new(10.0, 10.0);
            let leaf = Node::path(
                d.alloc_id(),
                shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
                Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
            );
            d.symbols.push(Symbol { name: "S0".into(), art: Arc::new(leaf), dynamic: false });
            let instance = |d: &mut Document, level| {
                let mut n = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: format!("S{level}"), xf: Default::default() });
                n.appearance.set_fill(Paint::solid(Color::BLACK));
                n
            };
            for level in 1..=levels {
                let children = (0..4).map(|_| Arc::new(instance(&mut d, level - 1))).collect();
                let art = Node::group(d.alloc_id(), children);
                d.symbols.push(Symbol { name: format!("S{level}"), art: Arc::new(art), dynamic: false });
            }
            let root = instance(&mut d, levels);
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, root).unwrap();
            let o = FlattenOptions::default();
            // A smaller budget exercises the limit across sibling instances with little work.
            let mut scan = SymbolScan::new(&d, &o, budget);
            let shows = scan.draws_transparent_symbol(&d.layers[0]);
            match (levels, budget) {
                (1, 128) => {
                    assert!(!shows);
                    assert!(!symbol_art_shows_transparency(&d, &o));
                    assert!(scan.nodes_left > 0);
                }
                (1, _) => {
                    assert!(shows, "symbol art larger than the budget may be transparent");
                    assert_eq!(scan.nodes_left, 0);
                }
                _ => {
                    assert!(shows, "the remaining symbol art may be transparent");
                    assert_eq!(scan.nodes_left, 0);
                }
            }
        }
    }

    #[test]
    fn flatten_preflight_finds_transparency_in_symbols_painted_by_pattern_tiles() {
        let region = Rect::new(0.0, 0.0, 20.0, 20.0);
        let mut d = Document::new(region.width(), region.height());
        let mut tile_art = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        tile_art.opacity = 0.5;
        d.symbols.push(Symbol { name: "Tile art".into(), art: Arc::new(tile_art), dynamic: false });
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Tile art".into(), xf: Affine::IDENTITY });
        let mut tile = PatternDef::new("Tile", vec![Arc::new(instance)]);
        // The instance's placeholder bounds are larger than the art. Use the art's actual
        // five-point tile so the clipping path's fill and stroke both paint translucent pixels.
        tile.tile = Rect::new(0.0, 0.0, 5.0, 5.0);
        d.patterns.push(tile);
        let options = FlattenOptions::default();
        assert!(!symbol_art_shows_transparency(&d, &options), "an unused pattern does not count");

        let painted = Node::path(
            d.alloc_id(),
            shapes::rectangle(region),
            Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY }, Paint::None, 0.0),
        );
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, painted).unwrap();
        assert!(symbol_art_shows_transparency(&d, &options), "visible patterned art paints the translucent symbol");
        assert!(flatten_document(&d, &options).unwrap().is_some(), "the flattened export changes the transparent pattern");
        Arc::make_mut(&mut d.symbols[0].art).opacity = 1.0;
        assert!(!symbol_art_shows_transparency(&d, &options), "an opaque symbol tile does not need flattening");
        Arc::make_mut(&mut d.symbols[0].art).opacity = 0.5;
        let patterned = Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().remove(0);
        d.symbols.push(Symbol { name: "Patterned shape".into(), art: patterned, dynamic: false });
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Patterned shape".into(), xf: Affine::IDENTITY });
        d.insert(Some(layer), 0, instance).unwrap();
        assert!(symbol_art_shows_transparency(&d, &options), "pattern fills in visible symbol definitions also count");
        assert!(flatten_document(&d, &options).unwrap().is_some(), "the patterned symbol triggers export flattening");

        let mut clip = (*d.symbols[1].art).clone();
        clip.id = d.alloc_id();
        clip.set_clipping_path(true);
        // The smaller clipped object leaves part of the clipping path's own pattern fill exposed.
        let opaque = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 25.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let clipped = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(opaque)], clip: true });
        *Arc::make_mut(&mut d.layers[0]).children_mut().unwrap() = vec![Arc::new(clipped)];
        assert!(symbol_art_shows_transparency(&d, &options), "a clipping path's exposed pattern fill paints the translucent symbol");
        let options = FlattenOptions { preserve_alpha: true, ..options };
        let check_clip = |d: &Document, case: &str| {
            let flat = flatten_document(d, &options).unwrap().expect("the painted clipping path needs flattening");
            assert!(!symbol_art_shows_transparency(&flat, &options), "the output no longer paints the transparent pattern");
            let mut renderer = vectorcraft_render::Renderer::new();
            let output = Rect::new(0.0, 0.0, 20.0, 25.0);
            let before = renderer.render_region(d, output, 1.0, false);
            let after = renderer.render_region(&flat, output, 1.0, false);
            let (x, y) = (10..20)
                .flat_map(|x| (0..20).map(move |y| (x, y)))
                .find(|&(x, y)| (1..255).contains(&before.pixel(x, y)[3]))
                .unwrap_or_else(|| panic!("{case}: the exposed pattern paints a translucent pixel"));
            assert!(after.pixel(x, y)[3].abs_diff(before.pixel(x, y)[3]) <= 2, "{case}: the translucent pattern survives flattening");
            assert_eq!(before.pixel(3, 10)[3], 255, "{case}: the child paints inside the clip");
            assert_eq!(after.pixel(3, 10), before.pixel(3, 10), "{case}: the visible child paint survives flattening");
            assert_eq!(after.pixel(3, 22)[3], 0, "{case}: the clip still hides paint outside its outline");
        };
        check_clip(&d, "group clip fill with symbol tile");
        let mut layer_only = d.clone();
        let layer = Arc::make_mut(&mut layer_only.layers[0]);
        let children = layer.children_mut().unwrap();
        *children = children[0].children().unwrap().clone();
        layer.set_clips(true);
        check_clip(&layer_only, "layer clip fill with symbol tile");
        layer_only.patterns[0].art = vec![layer_only.symbols[0].art.clone()];
        layer_only.symbols.clear();
        check_clip(&layer_only, "layer clip fill with direct tile art");
        let clip = Arc::make_mut(&mut Arc::make_mut(&mut layer_only.layers[0]).children_mut().unwrap()[0]);
        clip.set_clipping_path(false);
        clip.appearance = Appearance::basic(Paint::None, Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY }, 4.0).into();
        check_clip(&layer_only, "layer clip stroke with direct tile art");
        let group = Arc::make_mut(&mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0]);
        let clip = Arc::make_mut(&mut group.children_mut().unwrap()[0]);
        clip.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
        assert!(!symbol_art_shows_transparency(&d, &options), "an unpainted clipping path does not count");
    }

    #[test]
    fn pattern_preflight_finds_instance_and_group_transparency_on_opaque_symbol_tiles() {
        let region = Rect::new(0.0, 0.0, 20.0, 20.0);
        let mut d = Document::new(region.width(), region.height());
        let tile_art = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        d.symbols.push(Symbol { name: "Opaque tile art".into(), art: Arc::new(tile_art), dynamic: false });
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Opaque tile art".into(), xf: Affine::IDENTITY });
        let mut tile = PatternDef::new("Tile", vec![Arc::new(instance.clone())]);
        tile.tile = Rect::new(0.0, 0.0, 5.0, 5.0);
        d.patterns.push(tile);
        let options = FlattenOptions::default();

        Arc::make_mut(&mut d.patterns[0].art[0]).opacity = 0.5;
        assert!(!symbol_art_shows_transparency(&d, &options), "an unused translucent instance tile counts for nothing");

        let painted = Node::path(
            d.alloc_id(),
            shapes::rectangle(region),
            Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY }, Paint::None, 0.0),
        );
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, painted).unwrap();
        assert!(symbol_art_shows_transparency(&d, &options), "opacity on the tile instance needs flattening");
        assert!(flatten_document(&d, &options).unwrap().is_some(), "the visible translucent instance changes the flattened output");

        let mut blended_instance = instance.clone();
        blended_instance.blend = BlendMode::Multiply;
        let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(instance.clone())], clip: false });
        let mut translucent_group = group.clone();
        translucent_group.opacity = 0.5;
        let mut blended_group = group.clone();
        blended_group.blend = BlendMode::Multiply;
        for (case, art, expected) in [
            ("instance blending", blended_instance, true),
            ("opaque instance", instance, false),
            ("group opacity", translucent_group, true),
            ("group blending", blended_group, true),
            ("opaque group", group, false),
        ] {
            d.patterns[0].art[0] = Arc::new(art);
            assert_eq!(symbol_art_shows_transparency(&d, &options), expected, "{case}");
            assert_eq!(flatten_document(&d, &options).unwrap().is_some(), expected, "{case}: flattening changes the drawing");
        }
    }

    #[test]
    fn pattern_preflight_checks_fills_on_generated_blend_steps() {
        let mut doc = Document::new(30.0, 20.0);
        let mut tile = Node::path(
            doc.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        tile.opacity = 0.5;
        doc.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));

        let paint = Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY };
        let children = [0.0, 10.0]
            .into_iter()
            .map(|x| {
                let rect = Rect::new(x, 0.0, x + 10.0, 10.0);
                let mut key = Node::path(doc.alloc_id(), shapes::rectangle(rect), Appearance::basic(paint.clone(), Paint::None, 0.0));
                key.visible = false;
                Arc::new(key)
            })
            .collect();
        let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
        let blend = Node::new(doc.alloc_id(), NodeKind::Blend { children, spec: Box::new(spec) });
        doc.insert(Some(doc.layers[0].id), 0, blend).unwrap();

        let options = FlattenOptions::default();
        assert!(symbol_art_shows_transparency(&doc, &options));
        Arc::make_mut(&mut doc.patterns[0].art[0]).opacity = 1.0;
        assert!(!symbol_art_shows_transparency(&doc, &options));
    }

    #[test]
    fn pattern_preflight_distinguishes_ordinary_fills_and_painted_clips() {
        let region = Rect::new(0.0, 0.0, 20.0, 20.0);
        let mut d = Document::new(region.width(), region.height());
        let mut tile_art = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        tile_art.opacity = 0.5;
        d.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile_art)]));
        let paint = Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY };
        let ordinary = Node::path(d.alloc_id(), shapes::rectangle(region), Appearance::basic(paint.clone(), Paint::None, 0.0));
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, ordinary).unwrap();
        let options = FlattenOptions::default();
        assert!(!symbol_art_shows_transparency(&d, &options), "ordinary fills already have their expansion pass");

        let mut clip = Node::path(d.alloc_id(), shapes::rectangle(region), Appearance::basic(paint, Paint::None, 0.0));
        clip.set_clipping_path(true);
        let opaque = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 25.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(opaque)], clip: true });
        d.insert(Some(layer), 1, group).unwrap();
        assert!(symbol_art_shows_transparency(&d, &options), "a painted clip sharing the ordinary fill's tile still counts");
        Arc::make_mut(&mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[1]).visible = false;
        assert!(!symbol_art_shows_transparency(&d, &options), "the hidden clip no longer paints the tile");
    }

    #[test]
    fn symbol_pattern_preflight_checks_translucent_brush_art() {
        use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization};

        let region = Rect::new(0.0, 0.0, 20.0, 20.0);
        let mut d = Document::new(region.width(), region.height());
        let mut tip = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, -2.0, 10.0, 2.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        tip.opacity = 0.5;
        let brush = Brush {
            name: "Translucent tip".into(),
            kind: BrushKind::Art(ArtBrush { art: tip, width: 25.0, colorization: Colorization::None, ..Default::default() }),
        };
        vectorcraft_brush::store(&mut d, std::slice::from_ref(&brush));
        let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
        appearance.stroke_mut().unwrap().brush = Some("Translucent tip".into());
        let art = Node::path(d.alloc_id(), shapes::line((3.0, 3.0).into(), (17.0, 3.0).into()), appearance);
        d.symbols.push(Symbol { name: "Brushed art".into(), art: Arc::new(art), dynamic: false });
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Brushed art".into(), xf: Affine::IDENTITY });
        d.patterns.push(PatternDef::new("Brushed tile", vec![Arc::new(instance)]));
        let painted = Node::path(
            d.alloc_id(),
            shapes::rectangle(region),
            Appearance::basic(Paint::Pattern { pattern: "Brushed tile".into(), xf: Affine::IDENTITY }, Paint::None, 0.0),
        );
        d.insert(Some(d.layers[0].id), 0, painted).unwrap();
        assert!(symbol_art_shows_transparency(&d, &FlattenOptions::default()), "the brushed tile paints partially transparent artwork");

        let mut inner = Node::path(d.alloc_id(), shapes::rectangle(region), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        inner.opacity = 0.5;
        d.symbols.push(Symbol { name: "Inner art".into(), art: Arc::new(inner), dynamic: false });
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Inner art".into(), xf: Affine::IDENTITY });
        d.patterns.push(PatternDef::new("Inner tile", vec![Arc::new(instance)]));
        let mut brush = brush;
        let BrushKind::Art(art) = &mut brush.kind else { panic!("art brush fixture") };
        art.art.opacity = 1.0;
        art.art.appearance = Appearance::basic(Paint::Pattern { pattern: "Inner tile".into(), xf: Affine::IDENTITY }, Paint::None, 0.0).into();
        vectorcraft_brush::store(&mut d, &[brush]);
        assert!(symbol_art_shows_transparency(&d, &FlattenOptions::default()), "pattern paint from a brush tip reaches a translucent symbol");
        Arc::make_mut(&mut d.symbols[1].art).opacity = 1.0;
        assert!(!symbol_art_shows_transparency(&d, &FlattenOptions::default()), "opaque brush pattern art does not need flattening");
    }

    #[test]
    fn symbol_pattern_preflight_follows_visible_paints_only() {
        use vectorcraft_doc::{CharStyle, TextObject};
        let area = Rect::new(0.0, 0.0, 20.0, 20.0);
        let mut d = Document::new(20.0, 20.0);
        let mut tile = Node::path(d.alloc_id(), shapes::rectangle(area), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        tile.opacity = 0.5;
        d.symbols.push(Symbol { name: "Tile art".into(), art: Arc::new(tile), dynamic: false });
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Tile art".into(), xf: Affine::IDENTITY });
        d.patterns.push(PatternDef::new("Tile", vec![Arc::new(instance)]));
        let paint = Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY };
        let path = Node::path(d.alloc_id(), shapes::rectangle(area), Appearance::basic(paint.clone(), Paint::None, 0.0));
        let mut compound = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(path)], rule: FillRule::NonZero });
        compound.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        let id = compound.id;
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, compound).unwrap();
        let options = FlattenOptions::default();
        assert!(!symbol_art_shows_transparency(&d, &options), "compound members supply geometry, not pattern paint");
        d.node_mut(id).unwrap().appearance = Appearance::basic(Paint::solid(Color::BLACK), paint.clone(), 0.0).into();
        assert!(!symbol_art_shows_transparency(&d, &options), "a zero-width stroke paints nothing");
        let style = CharStyle { fill: paint, ..Default::default() };
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(2.0, 15.0), "A", style))));
        let text_id = text.id;
        d.insert(Some(layer), 1, text).unwrap();
        assert!(symbol_art_shows_transparency(&d, &options), "a text run paints its pattern without an appearance item");
        let NodeKind::Text(t) = &mut d.node_mut(text_id).unwrap().kind else { panic!("text") };
        let paint = t.runs[0].style.fill.clone();
        t.runs[0].style = CharStyle::default();
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(area) };
        t.type_path_paint = Some(Box::new(Appearance::basic(paint, Paint::None, 0.0)));
        assert!(symbol_art_shows_transparency(&d, &options), "the painted type path counts too");
        let NodeKind::Text(t) = &mut d.node_mut(text_id).unwrap().kind else { panic!("text") };
        t.type_path_paint = None;
        t.kind = vectorcraft_doc::TextKind::Point;
        t.runs = vec![vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Tile art"), CharStyle::default())];
        assert!(symbol_art_shows_transparency(&d, &options), "an inline symbol draws its translucent definition");
        let NodeKind::Text(t) = &mut d.node_mut(text_id).unwrap().kind else { panic!("text") };
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 16.0)) };
        t.runs.insert(0, vectorcraft_doc::TextRun::new("A\n", CharStyle::default()));
        let NodeKind::Text(t) = &d.node(text_id).unwrap().kind else { panic!("text") };
        let resolved = d.inline_resolved(t);
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &resolved);
        assert!(layout.overflow && layout.inlines.is_empty(), "the inline belongs to overset text");
        assert!(!symbol_art_shows_transparency(&d, &options), "overset inlines do not paint");
    }

    #[test]
    fn symbol_pattern_preflight_ignores_unused_brush_end_tiles() {
        use vectorcraft_brush::{BrushKind, PatternBrush};
        let area = Rect::new(0.0, 0.0, 60.0, 60.0);
        let mut d = Document::new(60.0, 60.0);
        let mut art = Node::path(d.alloc_id(), shapes::rectangle(area), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        art.opacity = 0.5;
        d.symbols.push(Symbol { name: "Tile art".into(), art: Arc::new(art), dynamic: false });
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Tile art".into(), xf: Affine::IDENTITY });
        d.patterns.push(PatternDef::new("Tile", vec![Arc::new(instance)]));
        let tip = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)),
            Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY }, Paint::None, 0.0),
        );
        let brush = Brush { name: "Ends".into(), kind: BrushKind::Pattern(PatternBrush { start: Some(tip), ..Default::default() }) };
        vectorcraft_brush::store(&mut d, &[brush]);
        let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
        appearance.stroke_mut().unwrap().brush = Some("Ends".into());
        let path = Node::path(d.alloc_id(), shapes::rectangle(area), appearance.clone());
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, path).unwrap();
        let options = FlattenOptions::default();
        assert!(!symbol_art_shows_transparency(&d, &options), "closed paths do not draw start tiles");
        let definition = Node::path(d.alloc_id(), shapes::rectangle(area), appearance.clone());
        d.symbols.push(Symbol { name: "Brushed".into(), art: Arc::new(definition), dynamic: false });
        let identity = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Brushed".into(), xf: Affine::IDENTITY });
        d.insert(Some(layer), 1, identity).unwrap();
        assert!(!symbol_art_shows_transparency(&d, &options), "identity symbol placements retain the closed-track check");
        let placed = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Brushed".into(), xf: Affine::scale_non_uniform(1.0, 0.5) });
        let placed_id = placed.id;
        d.insert(Some(layer), 2, placed).unwrap();
        assert!(symbol_art_shows_transparency(&d, &options), "unplaced definition geometry cannot establish closure of transformed tracks");
        d.node_mut(placed_id).unwrap().visible = false;
        let mut two_points = shapes::line((0.0, 10.0).into(), (60.0, 10.0).into());
        two_points.subpaths[0].closed = true;
        let degenerate = Node::path(d.alloc_id(), two_points, appearance.clone());
        let degenerate_id = degenerate.id;
        d.insert(Some(layer), 1, degenerate).unwrap();
        assert!(symbol_art_shows_transparency(&d, &options), "a closed two-point path still has an open brush track");
        d.node_mut(degenerate_id).unwrap().visible = false;
        let path = Node::path(d.alloc_id(), shapes::line((0.0, 20.0).into(), (60.0, 20.0).into()), appearance);
        d.insert(Some(layer), 2, path).unwrap();
        assert!(symbol_art_shows_transparency(&d, &options), "open paths still consult start tiles");
    }

    #[test]
    fn symbol_transparency_scan_draws_hidden_definition_root() {
        let mut d = Document::new(10.0, 10.0);
        let mut art = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        art.visible = false;
        art.opacity = 0.5;
        d.symbols.push(Symbol { name: "S".into(), art: Arc::new(art), dynamic: false });
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: Default::default() });
        let id = instance.id;
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, instance).unwrap();
        let o = FlattenOptions::default();
        assert!(symbol_art_shows_transparency(&d, &o), "a hidden symbol root is drawn by its instances");

        d.node_mut(id).unwrap().visible = false;
        assert!(!symbol_art_shows_transparency(&d, &o), "a hidden instance does not draw symbol art");
    }

    #[test]
    fn symbol_transparency_scan_does_not_cache_art_a_cycle_left_out() {
        // "A" draws "B" and a half-opaque rectangle; "B" draws "A". The first instance of "A" makes
        // the rectangle opaque, so its check leaves "A" out of "B"; the plain instance of "B" then
        // draws "A" with its half-opaque rectangle.
        let mut d = Document::new(10.0, 10.0);
        let instance =
            |d: &mut Document, name: &str| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Default::default() });
        let mut rect = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        rect.opacity = 0.5;
        let a = Node::group(d.alloc_id(), vec![Arc::new(instance(&mut d, "B")), Arc::new(rect)]);
        let b = Node::group(d.alloc_id(), vec![Arc::new(instance(&mut d, "A"))]);
        d.symbols.push(Symbol { name: "A".into(), art: Arc::new(a), dynamic: true });
        d.symbols.push(Symbol { name: "B".into(), art: Arc::new(b), dynamic: false });
        let mut opaque = instance(&mut d, "A");
        opaque.extras_mut().symbol_overrides = vec![vectorcraft_doc::SymbolOverride { path: vec![1], opacity: Some(1.0), ..Default::default() }];
        let plain = instance(&mut d, "B");
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, opaque).unwrap();
        d.insert(Some(layer), 1, plain).unwrap();
        let o = FlattenOptions::default();
        let mut scan = SymbolScan::new(&d, &o, vectorcraft_doc::MAX_SYMBOL_NODES);
        assert!(!scan.draws_transparent_symbol(&d.layers[0].children().unwrap()[0]), "the changed instance draws opaque art");
        assert!(symbol_art_shows_transparency(&d, &o), "the instance of B draws A's half-opaque rectangle");
    }

    #[test]
    fn flatten_swatch_dependencies_respect_other_retained_sources() {
        let source = Document::new(10.0, 10.0);
        let base = |color| Swatch { name: "Base".into(), paint: Paint::solid(color), global: true, spot: true };
        let tint = |key: &str| Swatch {
            name: "Tint".into(),
            paint: Paint::Solid { color: Color::BLACK, swatch: Some(key.into()), tint: 0.5 },
            global: true,
            spot: false,
        };
        for same in [false, true] {
            let placed = std::collections::BTreeMap::from([
                ("a/base".into(), base(Color::BLACK)),
                ("b/base".into(), base(if same { Color::BLACK } else { Color::WHITE })),
                ("a/tint".into(), tint("a/base")),
                ("b/tint".into(), tint("b/base")),
                ("rejected/tint".into(), tint("rejected/hidden")),
                ("rejected/hidden".into(), Swatch { name: "Hidden".into(), ..base(Color::BLACK) }),
                ("retained/hidden".into(), Swatch { name: "Hidden".into(), ..base(Color::WHITE) }),
            ]);
            let mut chosen = vec![];
            let mut resolved = Default::default();
            assert_eq!(resolve_placed_swatch("a/tint", &source, &placed, &mut chosen, &mut resolved).as_deref(), Some("Tint"));
            assert_eq!(resolve_placed_swatch("b/tint", &source, &placed, &mut chosen, &mut resolved).as_deref(), same.then_some("Tint"));
            assert!(resolve_placed_swatch("rejected/tint", &source, &placed, &mut chosen, &mut resolved).is_none());
            assert_eq!(chosen.len(), 2, "a second source cannot displace retained definitions");
            assert_eq!(chosen.iter().find(|w| w.name == "Base"), Some(&base(Color::BLACK)));
            assert_eq!(chosen.iter().find(|w| w.name == "Tint"), Some(&tint("Base")));
            assert_eq!(resolve_placed_swatch("retained/hidden", &source, &placed, &mut chosen, &mut resolved).as_deref(), Some("Hidden"));
            assert_eq!(chosen.iter().find(|w| w.name == "Hidden").map(|w| &w.paint), Some(&Paint::solid(Color::WHITE)));
            assert_eq!(resolve_placed_swatch("a/tint", &source, &placed, &mut chosen, &mut resolved).as_deref(), Some("Tint"));
        }
    }

    #[test]
    fn flatten_coverage_preserves_zero_paint_and_normalizes_partial_paint() {
        use vectorcraft_color::freeform::{Freeform, FreeformPoint};
        use vectorcraft_color::{Gradient, GradientKind, GradientPaint};
        let d = Document::new(100.0, 100.0);
        let rect = Rect::new(10.0, 10.0, 90.0, 90.0);
        for kind in ["node", "fill", "stroke", "stops", "freeform", "mesh", "empty freeform", "hidden"] {
            for partial in [false, true] {
                let opacity = if partial { 0.25 } else { 0.0 };
                let mut n = Node::path(NodeId(900), shapes::rectangle(rect), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
                let mut at = (50, 50);
                match kind {
                    "node" => n.opacity = opacity,
                    "hidden" => {
                        n.visible = false;
                        n.opacity = opacity;
                    }
                    "fill" => {
                        if let AppearanceItem::Fill(f) = &mut n.appearance.items[0] {
                            f.opacity = opacity;
                        }
                    }
                    "stroke" => {
                        n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 20.0).into();
                        n.appearance.stroke_mut().unwrap().opacity = opacity;
                        at = (50, 10);
                    }
                    "mesh" => {
                        let mut points: Vec<_> = vectorcraft_doc::live::grid_points(rect, 1, 1)
                            .into_iter()
                            .map(|p| vectorcraft_doc::MeshPoint::new(p, Color::BLACK, opacity, Default::default()))
                            .collect();
                        points[0].opacity = 0.0;
                        n.kind = NodeKind::Mesh(vectorcraft_doc::GradientMesh { rows: 1, cols: 1, points });
                        n.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
                    }
                    _ => {
                        let mut g = GradientPaint::new(Gradient::default());
                        for stop in &mut g.gradient.stops {
                            stop.color = Color::BLACK;
                            stop.opacity = opacity;
                        }
                        if kind == "stops" {
                            g.gradient.stops[0].opacity = 0.0;
                        } else {
                            g.gradient.kind = GradientKind::Freeform;
                            g.freeform = Some(Freeform::default());
                            if kind == "freeform" {
                                for stop in &mut g.gradient.stops {
                                    stop.opacity = 0.0;
                                }
                                g.freeform.as_mut().unwrap().points = vec![
                                    FreeformPoint {
                                        at: craft_geom::Point::new(20.0, 50.0),
                                        color: Color::BLACK,
                                        opacity: 0.0,
                                        spread: 1.0,
                                        selection_tag: 0,
                                    },
                                    FreeformPoint {
                                        at: craft_geom::Point::new(80.0, 50.0),
                                        color: Color::BLACK,
                                        opacity,
                                        spread: 1.0,
                                        selection_tag: 0,
                                    },
                                ];
                            }
                        }
                        n.appearance = Appearance::basic(Paint::Gradient(Box::new(g)), Paint::None, 0.0).into();
                    }
                }
                opaque(&mut n);
                let image =
                    vectorcraft_render::Renderer::new().render_region(&isolated_doc(&d, vec![n]), Rect::new(0.0, 0.0, 100.0, 100.0), 1.0, false);
                assert_eq!(image.pixel(at.0, at.1)[3], if partial && kind != "hidden" { 255 } else { 0 }, "{kind}, partial {partial}");
            }
        }
    }

    #[test]
    fn flatten_coverage_cancellation_rejects_partial_raster() {
        use vectorcraft_doc::cancel::{CancelToken, scope};
        let d = Document::new(10.0, 10.0);
        let mut n = Node::path(
            NodeId(900),
            shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        n.opacity = 0.25;
        for cancel in [false, true] {
            let token = CancelToken::new();
            if cancel {
                let token = token.clone();
                COVERAGE_HOOK.with(|hook| *hook.borrow_mut() = Some(Box::new(move || token.cancel())));
            }
            let result = scope(&token, None, || {
                render_raster(
                    &d,
                    std::slice::from_ref(&n),
                    Rect::new(0.0, 0.0, 10.0, 10.0),
                    72.0,
                    None,
                    &FlattenOptions { preserve_alpha: true, anti_alias: false, ..Default::default() },
                )
            });
            assert_eq!(result.is_err(), cancel);
            if let Err(error) = result {
                assert!(error.to_string().contains("cancelled"));
            }
        }
        assert!(render_raster(&d, &[n], Rect::new(0.0, 0.0, 10.0, 10.0), 72.0, None, &Default::default()).is_ok());
    }

    /// An image of live art that makes more than [`RASTER_ART`] is refused, whichever way the image is
    /// drawn. The same limit leaves the document's own art alone.
    #[test]
    fn an_image_of_live_art_past_the_limit_is_refused() {
        use vectorcraft_doc::live::{BlendSpacing, BlendSpec};
        use vectorcraft_doc::{Appearance, Effect};

        struct Restore;
        impl Drop for Restore {
            fn drop(&mut self) {
                RASTER_ART_LIMIT.set(RASTER_ART);
            }
        }

        let d = Document::new(100.0, 100.0);
        let region = Rect::new(0.0, 0.0, 100.0, 40.0);
        let square = |id: u64, x: f64| {
            Node::path(
                NodeId(id),
                shapes::rectangle(Rect::new(x, 10.0, x + 10.0, 20.0)),
                Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
            )
        };
        let keys = [(1, 0.0), (2, 80.0)].map(|(id, x)| {
            let mut key = square(id, x);
            let copies = Effect { id: "distort.transform".into(), params: json!({"moveV": 1, "copies": 8}), visible: true };
            key.appearance.effects.push(copies);
            Arc::new(key)
        });
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(10), ..Default::default() });
        let live = Node { opacity: 0.5, ..Node::new(NodeId(3), NodeKind::Blend { children: keys.to_vec(), spec }) };
        let plain = Node { opacity: 0.5, ..square(4, 40.0) };
        let _restore = Restore;
        for preserve_alpha in [false, true] {
            let o = FlattenOptions { preserve_alpha, ..Default::default() };
            let draw = |n: &Node| render_raster(&d, std::slice::from_ref(n), region, 72.0, None, &o).map(|_| ());
            RASTER_ART_LIMIT.set(RASTER_ART);
            draw(&live).unwrap();
            RASTER_ART_LIMIT.set(100);
            assert_eq!(draw(&live).unwrap_err().to_string(), TOO_MANY_LIVE_OBJECTS, "preserve alpha: {preserve_alpha}");
            draw(&plain).unwrap();
        }
    }

    /// Raster coverage and plain art keep the region of a clipping path that holds a placed document
    /// and a symbol instance, both with see-through art: the placed document clips by its frame,
    /// not by its smaller art, and the instance adds nothing. The clipped placed document becomes
    /// its art.
    #[test]
    fn flatten_coverage_clips_by_the_frame_of_a_placed_document() {
        use craft_geom::shapes::rectangle;
        use vectorcraft_doc::{Appearance, PlacedDocument};

        let square = |id: u64, r: Rect| Node { opacity: 0.5, ..Node::path(NodeId(id), rectangle(r), Appearance::default_art()) };
        let placed = |id: u64| {
            let p = PlacedDocument {
                link: vectorcraft_doc::LinkInfo::new("/art/small.vectorcraft"),
                key: "flatten-clip-frame-small-art".into(),
                bounding: false,
                page_box: Default::default(),
                width: 40.0,
                height: 20.0,
                xf: Affine::translate((50.0, 0.0)),
                placement: Default::default(),
            };
            let art = Node::group(NodeId(0), vec![Arc::new(square(1, Rect::new(5.0, 5.0, 15.0, 15.0)))]);
            vectorcraft_doc::placed_document::prime(&p, Default::default(), (Document::new(40.0, 20.0), art, Rect::new(0.0, 0.0, 40.0, 20.0)));
            Arc::new(Node::new(NodeId(id), NodeKind::PlacedDocument(Box::new(p))))
        };
        let mut doc = Document::new(300.0, 300.0);
        doc.images.insert("flatten-clip-frame-small-art".into(), vectorcraft_doc::ImageBlob::new("application/json", vec![]));
        doc.symbols.push(Symbol { name: "Far".into(), art: Arc::new(square(20, Rect::new(200.0, 200.0, 250.0, 250.0))), dynamic: false });
        let instance = Node::new(NodeId(904), NodeKind::SymbolInstance { symbol: "Far".into(), xf: Affine::IDENTITY });
        let clip = Node::group(NodeId(901), vec![Arc::new(square(902, Rect::new(0.0, 0.0, 10.0, 10.0))), placed(903), Arc::new(instance)]);
        let mut masked = Node::group(NodeId(900), vec![Arc::new(clip), placed(905)]);
        masked.set_clips(true);

        let region = |n: &Node| craft_geom::Shape::bounding_box(&effects::clip_outline(n).unwrap().0);
        let want = Rect::new(0.0, 0.0, 90.0, 20.0);
        assert_eq!(region(&masked), want, "the canvas");
        let mut covered = masked.clone();
        expand_see_through(&doc, &mut None, &mut covered);
        let plain = Scratch::new(doc.clone(), Default::default()).plain(&masked);
        // The square of the clipped placed document has a 1 pt stroke. Coverage keeps it as a stroke,
        // which geometric bounds leave out, and plain art has its outline.
        let drawn = Rect::new(55.0, 5.0, 65.0, 15.0);
        for (what, art, bounds) in [("coverage", covered, drawn), ("plain art", plain, drawn.inflate(0.5, 0.5))] {
            let got = region(&art);
            let near = [got.x0 - want.x0, got.y0 - want.y0, got.x1 - want.x1, got.y1 - want.y1].iter().all(|d| d.abs() < 1e-6);
            assert!(near, "{what}: {got:?}, clipped to {want:?}");
            let shown = art.children().unwrap()[1].geometric_bounds();
            assert_eq!(shown, Some(bounds), "{what}: the clipped placed document shows its art");
        }
    }

    /// Raster coverage and plain art hold the art of type's inline graphics. Plain art keeps a graphic
    /// past the object limit as an instance of its symbol.
    #[test]
    fn flatten_places_the_art_of_inline_graphics() {
        let mut d = Document::new(60.0, 60.0);
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let mut art = Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        art.opacity = 0.5;
        d.symbols.push(Symbol { name: "Half".into(), art: Arc::new(art), dynamic: false });
        let mut t = vectorcraft_doc::TextObject::point((10.0, 40.0).into(), "A", Default::default());
        t.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Half"), Default::default()));
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        let count = |art: &Node| {
            let (mut instances, mut half) = (0, 0);
            art.walk(&mut |n| {
                instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. }));
                half += usize::from(matches!(n.kind, NodeKind::Path { .. }) && n.opacity == 0.5);
            });
            (instances, half)
        };
        let mut covered = text.clone();
        expand_see_through(&d, &mut None, &mut covered);
        assert_eq!(count(&covered), (0, 1), "coverage");
        let mut sc = Scratch::new(d.clone(), Default::default());
        assert_eq!(count(&sc.plain(&text)), (0, 1), "plain art");
        sc.symbol_nodes_left = 0;
        assert_eq!(count(&sc.plain(&text)), (1, 0), "past the limit");
    }

    #[test]
    fn flatten_reports_painted_clipping_type_copies_that_stay_live() {
        use vectorcraft_doc::{CharStyle, InlineArt, PerspectiveAttachment, TextObject, TextRun};

        let mut d = Document::new(100.0, 100.0);
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0));
        let art = Arc::new(Node::path(d.alloc_id(), square, Appearance::default_art()));
        d.symbols.push(Symbol { name: "Square".into(), art: art.clone(), dynamic: false });
        let style = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 1.0, ..Default::default() };
        let mut text = TextObject::point((10.0, 30.0).into(), "A", style);
        text.runs.push(TextRun::inline(InlineArt::new("Square"), Default::default()));
        let mut text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        let projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.002, 0.0, 1.0]);
        text.extras_mut().perspective = Some(Box::new(PerspectiveAttachment { projection, ..Default::default() }));
        text.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"rotate": 30}), visible: true });
        let text_id = text.id;
        let mut mask = Node::group(d.alloc_id(), vec![Arc::new(text)]);
        mask.extras_mut().clip_pieces = true;
        let clipped = Arc::new(d.reid(&art));
        let mut holder = Node::group(d.alloc_id(), vec![Arc::new(mask), clipped]);
        holder.set_clips(true);
        let holder_id = holder.id;
        d.insert(Some(d.layers[0].id), usize::MAX, holder).unwrap();

        let options = FlattenOptions { text_to_outlines: true, ..Default::default() };
        let kept = Kept::of(&d, holder_id, &options, &mut Files::new());
        let mut work = LiveClipWork::default();
        work.set_graphics_budget([0, 0]);
        let mut applied = Applied::default();
        outline_kept(&mut d, &[], kept, (&options, Some(&[])), &mut work, &HashSet::from([text_id]), &mut applied).unwrap();
        let reported = applied.unoutlined_clipping_text;

        assert!(d.node(text_id).is_none());
        let mut live = HashSet::new();
        d.walk(|n| {
            if matches!(n.kind, NodeKind::Text(_)) {
                live.insert(n.id);
            }
        });
        assert_eq!(live.len(), 2);
        assert_eq!(reported.len(), live.len());
        assert_eq!(reported.into_iter().collect::<HashSet<_>>(), live);
    }

    #[test]
    fn flatten_refuses_when_a_later_clipping_frame_exceeds_the_graphics_budget() {
        use vectorcraft_doc::{CharStyle, InlineArt, PerspectiveAttachment, TextObject, TextRun};

        let mut d = Document::new(100.0, 100.0);
        let square = shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 80.0));
        let art = Arc::new(Node::path(d.alloc_id(), square, Appearance::default_art()));
        d.symbols.push(Symbol { name: "Square".into(), art: art.clone(), dynamic: false });
        let style = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 1.0, ..Default::default() };
        let first = TextObject::point((10.0, 30.0).into(), "A", style.clone());
        let first = Node::new(d.alloc_id(), NodeKind::Text(Box::new(first)));
        let mut second = TextObject::point((10.0, 60.0).into(), "B", style);
        second.runs.push(TextRun::inline(InlineArt::new("Square"), Default::default()));
        let mut second = Node::new(d.alloc_id(), NodeKind::Text(Box::new(second)));
        let projection = Some([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.002, 0.0, 1.0]);
        second.extras_mut().perspective = Some(Box::new(PerspectiveAttachment { projection, ..Default::default() }));
        second.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"rotate": 30}), visible: true });
        let frames = [first.id, second.id];
        let targeted = HashSet::from(frames);
        let mut mask = Node::group(d.alloc_id(), vec![Arc::new(first), Arc::new(second)]);
        mask.extras_mut().clip_pieces = true;
        let clipped = Arc::new(d.reid(&art));
        let mut holder = Node::group(d.alloc_id(), vec![Arc::new(mask), clipped]);
        holder.set_clips(true);
        let holder_id = holder.id;
        d.insert(Some(d.layers[0].id), usize::MAX, holder).unwrap();

        let options = FlattenOptions { text_to_outlines: true, ..Default::default() };
        let kept = Kept::of(&d, holder_id, &options, &mut Files::new());
        assert!(kept.steps.iter().filter_map(Step::text_id).eq(frames));
        let mut work = LiveClipWork::default();
        work.set_graphics_budget([0, 0]);
        let error = outline_kept(&mut d, &[], kept, (&options, None), &mut work, &targeted, &mut Applied::default()).unwrap_err();

        assert!(matches!(error, EngineError::Other(message) if message == TOO_MANY_GRAPHICS));
    }

    #[test]
    fn flatten_coverage_keeps_the_paint_a_transparent_bitmap_rasterize_cuts_off() {
        use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};

        let region = Rect::new(0.0, 0.0, 20.0, 10.0);
        let stripe = Rect::new(5.0, 0.0, 15.0, 10.0);
        let black = |rect: Rect, fill_opacity: f32| {
            let mut n = Node::path(NodeId(900), shapes::rectangle(rect), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            if let AppearanceItem::Fill(f) = &mut n.appearance.items[0] {
                f.opacity = fill_opacity;
            }
            n
        };
        for ppi in [72.0, 2400.0] {
            let bitmap = vectorcraft_doc::Effect {
                id: "rasterize".into(),
                params: json!({"colorModel": "bitmap", "background": "transparent", "useDocumentResolution": false, "resolution": ppi}),
                visible: true,
            };
            let mut document = bitmap.clone();
            document.params["colorModel"] = json!("document");
            // `cleared`: the live Bitmap clears the stripe; else the stripe shows black at 40%.
            for (place, cleared) in [
                ("object", true),
                ("fill", true),
                ("group", true),
                ("symbol", true),
                ("pattern", true),
                ("pattern tile", true),
                ("object opacity", false),
                // The renderer does not draw a Bitmap that comes before the last 16 Rasterize effects.
                ("undrawn", false),
            ] {
                let mut d = Document::new(20.0, 10.0);
                let mut n = black(stripe, if place == "object opacity" { 1.0 } else { 0.4 });
                match place {
                    "object" | "object opacity" => n.appearance.effects.push(bitmap.clone()),
                    "fill" => n.appearance.items[0].effects_mut().push(bitmap.clone()),
                    "group" => {
                        n = Node::group(NodeId(901), vec![Arc::new(n)]);
                        n.appearance.effects.push(bitmap.clone());
                    }
                    "symbol" => {
                        n.appearance.effects.push(bitmap.clone());
                        d.symbols.push(vectorcraft_doc::Symbol { name: "Stripe".into(), art: Arc::new(n), dynamic: false });
                        n = Node::new(NodeId(901), NodeKind::SymbolInstance { symbol: "Stripe".into(), xf: Default::default() });
                    }
                    "pattern" | "pattern tile" => {
                        let mut tile = black(Rect::new(0.0, 0.0, 5.0, 5.0), 0.4);
                        n = black(stripe, 1.0);
                        n.appearance.items[0] =
                            AppearanceItem::Fill(FillLayer::new(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() }));
                        if place == "pattern" {
                            n.appearance.effects.push(bitmap.clone());
                        } else {
                            tile.appearance.effects.push(bitmap.clone());
                        }
                        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(tile)]));
                    }
                    _ => {
                        n.appearance.effects.push(bitmap.clone());
                        n.appearance.effects.extend(std::iter::repeat_n(document.clone(), 16));
                    }
                }
                if place == "object opacity" {
                    n.opacity = 0.4;
                }
                for preserve_alpha in [false, true] {
                    let o = FlattenOptions { preserve_alpha, anti_alias: !preserve_alpha, ..Default::default() };
                    let r = render_raster(&d, std::slice::from_ref(&n), region, 72.0, None, &o).unwrap();
                    let png = image::load_from_memory_with_format(&r.blob.bytes, image::ImageFormat::Png).unwrap().to_rgba8();
                    // The image reaches a pixel past the region on each side.
                    let p = png.get_pixel(11, 6).0;
                    let at = format!("{place} at {ppi} ppi, Preserve Alpha {preserve_alpha}");
                    if cleared {
                        assert_eq!(p[3], 0, "{at}: the live effect clears the stripe, so the flattened image is clear there");
                    } else if preserve_alpha {
                        assert!(p[0] <= 2 && p[3].abs_diff(102) <= 2, "{at}: the stripe keeps its 40% black, got {p:?}");
                    } else {
                        assert!(p[3] == 255 && p[0].abs_diff(153) <= 2, "{at}: the stripe's 40% black flattens over white, got {p:?}");
                    }
                }
            }

            let mut white = Node::path(NodeId(901), shapes::rectangle(stripe), Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
            white.appearance.fill_mut().unwrap().opacity = 0.1;
            let mut group = Node::group(NodeId(902), vec![Arc::new(black(stripe, 1.0)), Arc::new(white)]);
            group.appearance.effects.push(bitmap.clone());
            let d = Document::new(20.0, 10.0);
            let o = FlattenOptions { preserve_alpha: false, anti_alias: true, ..Default::default() };
            let r = render_raster(&d, &[group], region, 72.0, None, &o).unwrap();
            let png = image::load_from_memory_with_format(&r.blob.bytes, image::ImageFormat::Png).unwrap().to_rgba8();
            let p = png.get_pixel(11, 6).0;
            assert!(p[3] == 255 && p[0] <= 2, "{ppi} ppi: the Bitmap draws the stripe as opaque black, got {p:?}");

            let flatten = |doc: &Document, art: &[Node]| {
                let r = render_raster(doc, art, region, 72.0, None, &o).unwrap();
                image::load_from_memory_with_format(&r.blob.bytes, image::ImageFormat::Png).unwrap().to_rgba8()
            };
            let mut cutout = black(stripe, 0.4);
            cutout.appearance.effects.push(bitmap.clone());
            let mut edge = black(Rect::new(2.0, 4.75, 18.0, 8.0), 1.0);
            edge.id = NodeId(901);
            let png = flatten(&d, &[cutout, edge]);
            let p = png.get_pixel(11, 5).0;
            let neighbor = png.get_pixel(4, 5).0;
            assert!(
                p[3] > 0 && p[3] < 255 && p[3].abs_diff(neighbor[3]) <= 2 && p[0] < 128,
                "{ppi} ppi: the edge stays partially covered and black, got {p:?}"
            );

            let mut mask_doc = Document::new(20.0, 10.0);
            let mut tile = black(Rect::new(0.0, 0.0, 5.0, 5.0), 0.4);
            tile.id = NodeId(901);
            mask_doc.patterns.push(PatternDef::new("Mask tile", vec![Arc::new(tile)]));
            let mut mask = Node::path(
                NodeId(902),
                shapes::rectangle(stripe),
                Appearance::basic(Paint::Pattern { pattern: "Mask tile".into(), xf: Default::default() }, Paint::None, 0.0),
            );
            mask.appearance.effects.push(bitmap.clone());
            let masked = black(region, 1.0).with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, false))));
            let p = flatten(&mask_doc, std::slice::from_ref(&masked)).get_pixel(11, 6).0;
            assert!(p[3] == 255 && p[0] <= 2, "{ppi} ppi: the cleared Bitmap in the mask reveals the object, got {p:?}");
            let options = FlattenOptions { preserve_alpha: true, anti_alias: false, ..Default::default() };
            let p = coverage_png(&mask_doc, &[masked], region, &options).get_pixel(11, 6).0;
            assert!(p[3] == 255 && p[0] <= 2, "{ppi} ppi: the patterned mask reveals black with Preserve Alpha, got {p:?}");

            if ppi == 2400.0 {
                // The padded image exceeds the Rasterize band limit and draws at output resolution.
                let mut fallback = bitmap.clone();
                fallback.params["addAround"] = json!(200.0);
                let mut rasterized = black(stripe, 0.4);
                rasterized.appearance.effects.push(fallback.clone());
                let p = flatten(&d, std::slice::from_ref(&rasterized)).get_pixel(11, 6).0;
                assert!(p[3] == 255 && p[0].abs_diff(153) <= 2, "the surviving Bitmap pixel flattens over white, got {p:?}");

                let mut edge = black(Rect::new(5.0, 4.75, 15.0, 10.0), 1.0);
                let reference = flatten(&d, std::slice::from_ref(&edge)).get_pixel(11, 5).0;
                edge.appearance.effects.push(fallback);
                let p = flatten(&d, &[edge]).get_pixel(11, 5).0;
                assert!(
                    p[3] > 0 && p[3] < 255 && p[3].abs_diff(reference[3]) <= 2 && p[0] < 128,
                    "the Bitmap edge stays partially covered and black, got {p:?}"
                );

                rasterized.id = NodeId(901);
                let masked = black(region, 1.0).with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(rasterized, false))));
                let p = flatten(&d, &[masked]).get_pixel(11, 6).0;
                assert!(p[3].abs_diff(153) <= 2 && p[0] <= 2, "the mask keeps the Bitmap's partial alpha, got {p:?}");
            }

            let clear_stop = |t| GradientStop { opacity: 0.0, ..GradientStop::new(t, Color::BLACK) };
            let gradient = Gradient::new(GradientKind::Linear, vec![clear_stop(0.0), clear_stop(0.5), GradientStop::new(1.0, Color::BLACK)]);
            let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
            let gradient = Node::path(NodeId(901), shapes::rectangle(Rect::new(8.0, 0.0, 20.0, 10.0)), Appearance::basic(paint, Paint::None, 0.0));
            let mut stripe = black(Rect::new(0.0, 0.0, 5.0, 10.0), 0.4);
            stripe.appearance.effects.push(bitmap);
            let mut d = Document::new(20.0, 10.0);
            d.patterns.push(PatternDef::new("Unused cutout", vec![Arc::new(stripe.clone())]));
            let art = [gradient, stripe];
            for (count, place) in [(1, "unused tile"), (2, "neighboring object")] {
                let o = FlattenOptions { preserve_alpha: false, anti_alias: true, ..Default::default() };
                let r = render_raster(&d, &art[..count], region, 72.0, None, &o).unwrap();
                let png = image::load_from_memory_with_format(&r.blob.bytes, image::ImageFormat::Png).unwrap().to_rgba8();
                assert_eq!(png.get_pixel(11, 6).0, [255; 4], "{place} at {ppi} ppi: the transparent gradient span flattens to white");
                assert_eq!(png.get_pixel(3, 6).0[3], 0, "{place} at {ppi} ppi: the stripe is clear");
            }
        }
    }

    /// The Bitmap coverage uses the resized symbol's fixed-width corners and edges.
    #[test]
    fn flatten_coverage_keeps_nine_slice_geometry_in_a_bitmap() {
        let region = Rect::new(0.0, 0.0, 32.0, 10.0);
        let mut doc = Document::new(region.width(), region.height());
        let art = [Rect::new(0.0, 0.0, 2.0, 8.0), Rect::new(8.0, 0.0, 10.0, 8.0)]
            .map(|rect| {
                let appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
                Arc::new(Node::path(doc.alloc_id(), shapes::rectangle(rect), appearance))
            })
            .to_vec();
        let symbol = Node::group(doc.alloc_id(), art);
        doc.symbols.push(Symbol { name: "Panel".into(), art: Arc::new(symbol), dynamic: false });
        doc.set_symbol_nine_slice("Panel", Some(Default::default()));
        doc.unknown.insert(vectorcraft_doc::SYMBOL_SIZES.into(), json!({"Panel": [30.0, 20.0]}));
        let resized = NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::scale_non_uniform(3.0, 1.0) };
        let instance = Node::new(doc.alloc_id(), resized);
        let mut wrapper = Node::group(doc.alloc_id(), vec![Arc::new(instance)]);
        for ppi in [72.0, 2400.0] {
            wrapper.appearance.effects = vec![transparent_bitmap_for_coverage(ppi)];
            let mut renderer = vectorcraft_render::Renderer::new();
            let live = renderer.render_region(&isolated_doc(&doc, vec![wrapper.clone()]), region, 1.0, false);
            assert_eq!(live.pixel(2, 4)[3], 255, "the natural size gives the edge enough width to cover this pixel");
            assert_eq!(live.pixel(4, 4)[3], 0, "the gap is clear where affine scaling would extend the edge");
            let png = flatten_coverage_png(&doc, std::slice::from_ref(&wrapper), region);
            for x in [2, 4] {
                assert_eq!(png.get_pixel(x + 1, 5).0[3], live.pixel(x, 4)[3], "the flattened edge matches the live render at x={x}");
            }
        }
    }

    /// A pattern shared by brushed strokes uses its real opacity inside a Bitmap and full coverage outside it.
    #[test]
    fn flatten_coverage_follows_patterns_painted_by_brush_art() {
        use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization};

        let region = Rect::new(0.0, 0.0, 24.0, 14.0);
        let mut doc = Document::new(region.width(), region.height());
        let mut tile = Node::path(
            doc.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        tile.appearance.fill_mut().unwrap().opacity = 0.4;
        let mut neighbor = tile.clone();
        neighbor.id = doc.alloc_id();
        doc.patterns.push(PatternDef::new("Black tile", vec![Arc::new(tile)]));
        let tip = Node::path(
            doc.alloc_id(),
            shapes::rectangle(Rect::new(0.0, -2.0, 10.0, 2.0)),
            Appearance::basic(Paint::Pattern { pattern: "Black tile".into(), xf: Affine::IDENTITY }, Paint::None, 0.0),
        );
        // The four-point stroke and quarter-width tip produce separate four-point-high marks.
        let kind = BrushKind::Art(ArtBrush { art: tip, width: 25.0, colorization: Colorization::None, ..Default::default() });
        let mut brush = Brush { name: "Patterned tip".into(), kind };
        let mut appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 4.0);
        appearance.stroke_mut().unwrap().brush = Some(brush.name.clone());
        let outside = Node::path(doc.alloc_id(), shapes::line((8.0, 4.0).into(), (22.0, 4.0).into()), appearance.clone());
        let inside = Node::path(doc.alloc_id(), shapes::line((8.0, 10.0).into(), (22.0, 10.0).into()), appearance);
        let mut wrapped = Node::group(doc.alloc_id(), vec![Arc::new(inside)]);
        for ppi in [72.0, 2400.0] {
            let bitmap = transparent_bitmap_for_coverage(ppi);
            neighbor.appearance.effects = vec![bitmap.clone()];
            wrapped.appearance.effects = vec![bitmap.clone()];
            vectorcraft_brush::store(&mut doc, std::slice::from_ref(&brush));

            let png = flatten_coverage_png(&doc, &[neighbor.clone(), outside.clone(), wrapped.clone()], region);
            let p = png.get_pixel(14, 4).0;
            assert!(p[3] == 255 && p[0].abs_diff(153) <= 2, "{ppi} ppi: the brushed mark flattens opaque over white, got {p:?}");
            assert_eq!(png.get_pixel(14, 12).0[3], 0, "{ppi} ppi: the Bitmap clears the translucent pattern in the brush mark");

            brush.art_mut()[0].appearance.effects.push(bitmap);
            vectorcraft_brush::store(&mut doc, std::slice::from_ref(&brush));
            let png = flatten_coverage_png(&doc, std::slice::from_ref(&outside), region);
            assert_eq!(png.get_pixel(14, 4).0[3], 0, "{ppi} ppi: the Bitmap in the brush tip clears its mark");
            brush.art_mut()[0].appearance.effects.clear();
        }
    }

    /// The strands of a Bristle brush have opacities of their own; a Calligraphic brush paints opaque marks.
    #[test]
    fn flatten_coverage_is_rendered_for_bristle_brushes() {
        use vectorcraft_brush::{Brush, BrushKind};

        for (kind, rendered) in [(BrushKind::Bristle(Default::default()), true), (BrushKind::Calligraphic(Default::default()), false)] {
            let mut doc = Document::new(100.0, 50.0);
            vectorcraft_brush::store(&mut doc, &[Brush { name: "Tip".into(), kind }]);
            let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
            look.stroke_mut().unwrap().brush = Some("Tip".into());
            let line = Node::path(doc.alloc_id(), shapes::line((10.0, 25.0).into(), (90.0, 25.0).into()), look);
            assert_eq!(coverage_document(&doc, &[line]).1, rendered, "the renderer normalizes the brush's opacity: {rendered}");
        }
    }

    /// Check that a stroke with a scatter brush covers as much when `tip`, given the opacity of its
    /// art, makes art at 40% as when it makes opaque art, in an image without alpha. The document can
    /// hold more art, which is drawn with the stroke.
    fn assert_brush_art_covers_fully(case: &str, tip: &dyn Fn(f32) -> (Document, Node, Vec<Node>)) {
        use vectorcraft_brush::{Brush, BrushKind, Scatter};

        let cover = |opacity| {
            let (mut doc, art, mut drawn) = tip(opacity);
            vectorcraft_brush::store(&mut doc, &[Brush { name: "Tip".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
            let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
            look.stroke_mut().unwrap().brush = Some("Tip".into());
            drawn.push(Node::path(doc.alloc_id(), shapes::line((50.0, 50.0).into(), (150.0, 50.0).into()), look));
            let doc = crate::plates::with_brush_art(&doc).with_placed_art().into_owned();
            flatten_coverage_png(&doc, &drawn, Rect::new(0.0, 0.0, 200.0, 100.0))
        };
        let (pale, opaque) = (cover(0.4), cover(1.0));
        // More than the 1 pt line that the stroke draws without its brush.
        let covered = opaque.pixels().filter(|p| p.0[3] == 255).count();
        assert!(covered > 1000, "{case}: the brush paints its art, {covered} pixels covered");
        let differs = pale.enumerate_pixels().find(|(x, y, p)| p.0[3].abs_diff(opaque.get_pixel(*x, *y).0[3]) > 2);
        assert_eq!(differs, None, "{case}: the see-through brush art covers its area fully");
    }

    /// The opacity of a symbol in brush art leaves the coverage when a hidden object or an opacity
    /// mask, which draw apart from the brush, use the same symbol.
    #[test]
    fn flatten_coverage_normalizes_brush_symbols_that_hidden_or_mask_art_shares() {
        for masked in [false, true] {
            assert_brush_art_covers_fully(if masked { "opacity mask" } else { "hidden object" }, &|opacity| {
                let mut doc = Document::new(200.0, 100.0);
                let square = |doc: &mut Document, x| {
                    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
                    Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + 40.0, 40.0)), look)
                };
                let mut art = square(&mut doc, 0.0);
                art.opacity = opacity;
                doc.symbols.push(Symbol { name: "Dot".into(), art: Arc::new(art), dynamic: false });
                let mut instance = || Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Dot".into(), xf: Default::default() });
                let (tip, mut other) = (instance(), instance());
                if masked {
                    // Outside the image.
                    other = square(&mut doc, 300.0).with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(other, false))));
                } else {
                    other.visible = false;
                }
                (doc, tip, vec![other])
            });
        }
    }

    /// The opacity of brush art leaves the coverage when the root of that art is hidden: the canvas
    /// draws it all the same.
    #[test]
    fn flatten_coverage_normalizes_brush_art_with_a_hidden_root() {
        assert_brush_art_covers_fully("hidden root", &|opacity| {
            let mut doc = Document::new(200.0, 100.0);
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let mut art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), look);
            art.opacity = opacity;
            let mut tip = Node::group(doc.alloc_id(), vec![Arc::new(art)]);
            tip.visible = false;
            (doc, tip, vec![])
        });
    }

    /// A plug-in can paint with a translucent pattern beside a Bitmap that clears its own input.
    #[test]
    fn flatten_coverage_normalizes_patterns_painted_by_live_plugins() {
        const ID: &str = "test.flatten.coverage.painted-pattern";
        let region = Rect::new(0.0, 0.0, 20.0, 10.0);
        let painted = Rect::new(10.0, 0.0, 20.0, 10.0);
        let pattern = Paint::Pattern { pattern: "Ink".into(), xf: Affine::IDENTITY };
        let output = json!({"objects": [{"path": shapes::rectangle(painted), "fills": [pattern]}]}).to_string();
        let manifest = format!(r#"{{"id":"{ID}","name":"Test {ID}","version":"1","kind":"effect","api":3,"paintOutput":true,"params":{{}}}}"#);
        let module = wat::parse_str(vectorcraft_plugins::wat::returning(&manifest, &output)).unwrap();
        vectorcraft_plugins::registry::install_bytes(&module).unwrap();
        let plugins = vectorcraft_plugins::steady::steady_plugins();

        let mut doc = Document::new(region.width(), region.height());
        let appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut tile = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), appearance.clone());
        tile.appearance.fill_mut().unwrap().opacity = 0.4;
        doc.patterns.push(PatternDef::new("Ink", vec![Arc::new(tile)]));
        let mut plugin = Node::path(doc.alloc_id(), shapes::rectangle(painted), appearance.clone());
        plugin.appearance.effects.push(vectorcraft_doc::Effect { id: format!("plugin.{ID}"), params: json!({}), visible: true });
        let mut bitmap = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), appearance);
        bitmap.appearance.fill_mut().unwrap().opacity = 0.4;

        let pixels = [72.0, 2400.0].map(|ppi| {
            bitmap.appearance.effects = vec![transparent_bitmap_for_coverage(ppi)];
            let png = flatten_coverage_png(&doc, &[bitmap.clone(), plugin.clone()], region);
            (ppi, png.get_pixel(5, 5).0, png.get_pixel(15, 5).0)
        });
        Arc::make_mut(&mut doc.patterns[0].art[0]).appearance.effects.push(transparent_bitmap_for_coverage(72.0));
        let plugin_bitmap = uses_transparent_bitmap(&doc, std::slice::from_ref(&plugin));
        drop(plugins);
        assert!(vectorcraft_plugins::registry::remove(ID));
        assert!(plugin_bitmap, "the plug-in can paint with a pattern whose tile draws a transparent Bitmap");
        for (ppi, cleared, painted) in pixels {
            assert_eq!(cleared[3], 0, "{ppi} ppi: the Bitmap clears its translucent fill");
            assert!(painted[3] == 255 && painted[0].abs_diff(153) <= 2, "{ppi} ppi: the plug-in pattern flattens opaque over white, got {painted:?}");
        }
    }

    /// A plug-in that declares `appearanceOutput` can return a piece with a transparent Bitmap of its own.
    #[test]
    fn flatten_coverage_keeps_bitmaps_on_pieces_returned_by_live_plugins() {
        let region = Rect::new(0.0, 0.0, 20.0, 10.0);
        let mut doc = Document::new(region.width(), region.height());
        let mut plugin = Node::path(doc.alloc_id(), shapes::rectangle(region), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        plugin.appearance.fill_mut().unwrap().opacity = 0.4;

        let mut results = Vec::new();
        for ppi in [72.0, 2400.0] {
            let id = format!("test.flatten.coverage.piece-bitmap-{ppi}");
            // The piece keeps the translucent fill it was given.
            let output = json!({"objects": [{"path": shapes::rectangle(region), "effects": [transparent_bitmap_for_coverage(ppi)]}]}).to_string();
            let manifest = format!(
                r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"effect","api":3,"paintOutput":true,"appearanceOutput":true,"params":{{}}}}"#
            );
            let module = wat::parse_str(vectorcraft_plugins::wat::returning(&manifest, &output)).unwrap();
            vectorcraft_plugins::registry::install_bytes(&module).unwrap();
            let plugins = vectorcraft_plugins::steady::steady_plugins();
            plugin.appearance.effects = vec![vectorcraft_doc::Effect { id: format!("plugin.{id}"), params: json!({}), visible: true }];
            let live = vectorcraft_render::Renderer::new().render_region(&isolated_doc(&doc, vec![plugin.clone()]), region, 1.0, false);
            let detected = uses_transparent_bitmap(&doc, std::slice::from_ref(&plugin));
            let png = flatten_coverage_png(&doc, std::slice::from_ref(&plugin), region);
            drop(plugins);
            assert!(vectorcraft_plugins::registry::remove(&id));
            results.push((ppi, live.pixel(10, 5), detected, png.get_pixel(11, 6).0));
        }
        for (ppi, live, detected, flattened) in results {
            assert_eq!(live[3], 0, "{ppi} ppi: the live Bitmap on the returned piece clears its translucent fill");
            assert_eq!(flattened[3], 0, "{ppi} ppi: the flattened pixel stays clear where the live Bitmap is clear, got {flattened:?}");
            assert!(detected, "{ppi} ppi: the plug-in can return a piece that draws a transparent Bitmap");
        }
    }

    /// A visible plug-in on the path paint of type on a path may supply its own Bitmap.
    #[test]
    fn flatten_detects_bitmap_pieces_in_type_path_paint() {
        use vectorcraft_doc::{CharStyle, TextKind, TextObject};

        let region = Rect::new(0.0, 0.0, 20.0, 10.0);
        let mut doc = Document::new(region.width(), region.height());
        let id = "test.flatten.coverage.type-path-bitmap";
        let output = json!({"objects": [{"path": shapes::rectangle(region), "effects": [transparent_bitmap_for_coverage(72.0)]}]}).to_string();
        let manifest = format!(
            r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"effect","api":3,"paintOutput":true,"appearanceOutput":true,"params":{{}}}}"#
        );
        let module = wat::parse_str(vectorcraft_plugins::wat::returning(&manifest, &output)).unwrap();
        vectorcraft_plugins::registry::install_bytes(&module).unwrap();
        let plugins = vectorcraft_plugins::steady::steady_plugins();

        let mut detected = Vec::new();
        for on_row in [false, true] {
            for visible in [false, true] {
                let effect = vectorcraft_doc::Effect { id: format!("plugin.{id}"), params: json!({}), visible };
                let mut paint = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
                paint.fill_mut().unwrap().opacity = 0.4;
                if on_row {
                    paint.fill_mut().unwrap().effects.push(effect);
                } else {
                    paint.effects.push(effect);
                }
                let mut text = TextObject::point(craft_geom::Point::ZERO, "", CharStyle::default());
                text.kind = TextKind::OnPath { path: shapes::rectangle(region), start: 0.0, end: None };
                text.type_path_paint = Some(Box::new(paint));
                let node = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
                detected.push(uses_transparent_bitmap(&doc, &[node]));
            }
        }
        drop(plugins);
        assert!(vectorcraft_plugins::registry::remove(id));
        assert_eq!(detected, vec![false, true, false, true]);
    }

    /// A Bitmap drawn on the fallback grid takes its cutoff from a live Bitmap inside it.
    #[test]
    fn flatten_coverage_keeps_nested_bitmap_pixels_on_the_fallback_grid() {
        let region = Rect::new(0.0, 0.0, 20.0, 10.0);
        let stripe = Rect::new(5.0, 0.0, 15.0, 10.0);
        let mut doc = Document::new(region.width(), region.height());
        let mut path = |color| Node::path(doc.alloc_id(), shapes::rectangle(stripe), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
        let black = path(Color::BLACK);
        let mut white = path(Color::WHITE);
        white.appearance.fill_mut().unwrap().opacity = 0.1;
        let mut inner = Node::group(doc.alloc_id(), vec![Arc::new(black), Arc::new(white)]);
        let outer_id = doc.alloc_id();
        let mut outer_bitmap = transparent_bitmap_for_coverage(2400.0);
        outer_bitmap.params["addAround"] = json!(200.0);

        for ppi in [72.0, 2400.0] {
            inner.appearance.effects = vec![transparent_bitmap_for_coverage(ppi)];
            let mut outer = Node::group(outer_id, vec![Arc::new(inner.clone())]);
            outer.appearance.effects.push(outer_bitmap.clone());
            let png = flatten_coverage_png(&doc, &[outer], region);
            let p = png.get_pixel(11, 6).0;
            assert!(p[3] == 255 && p[0] <= 2, "{ppi} ppi: both Bitmaps keep the black pixel, got {p:?}");
        }
    }

    /// A blur spreads the kept stripe's coverage into the cleared stripe.
    #[test]
    fn flatten_coverage_blurs_only_pixels_kept_by_the_bitmap() {
        let region = Rect::new(0.0, 0.0, 40.0, 24.0);
        let mut doc = Document::new(region.width(), region.height());
        let mut stripe = |left, right| {
            Node::path(
                doc.alloc_id(),
                shapes::rectangle(Rect::new(left, 2.0, right, 22.0)),
                Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
            )
        };
        let mut translucent = stripe(4.0, 20.0);
        translucent.appearance.fill_mut().unwrap().opacity = 0.4;
        let opaque = stripe(20.0, 36.0);
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(translucent), Arc::new(opaque)]);
        let bitmap = transparent_bitmap_for_coverage(72.0);
        let blur = vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: json!({"radius": 6}), visible: true };
        let live_options = FlattenOptions { preserve_alpha: true, anti_alias: true, ..Default::default() };

        let rasterize = vectorcraft_doc::Effect { id: "rasterize".into(), params: json!({"background": "transparent"}), visible: true };
        for mut effects in [vec![], vec![rasterize], vec![bitmap.clone()]] {
            effects.extend([bitmap.clone(), blur.clone()]);
            group.appearance.effects = effects;
            let art = std::slice::from_ref(&group);
            let live = coverage_png(&doc, art, region, &live_options);
            let flat = flatten_coverage_png(&doc, art, region);
            // The raster is padded by one pixel. Read the blur in the cleared stripe.
            let y = 13;
            assert_eq!(live.get_pixel(10, y).0[3], 0);
            assert!((1..254).contains(&live.get_pixel(19, y).0[3]));
            for x in 10..=20 {
                let alpha = live.get_pixel(x, y).0[3];
                let pixel = flat.get_pixel(x, y).0;
                assert!(pixel[3].abs_diff(alpha) <= 2, "column {x}: live alpha {alpha}, flattened pixel {pixel:?}");
            }
        }
    }

    /// A transparent Bitmap Rasterize at the given resolution.
    fn transparent_bitmap_for_coverage(ppi: f64) -> vectorcraft_doc::Effect {
        vectorcraft_doc::Effect {
            id: "rasterize".into(),
            params: json!({"colorModel": "bitmap", "background": "transparent", "useDocumentResolution": false, "resolution": ppi}),
            visible: true,
        }
    }

    /// Flatten without preserving alpha and decode the padded raster.
    fn flatten_coverage_png(doc: &Document, art: &[Node], region: Rect) -> image::RgbaImage {
        let options = FlattenOptions { preserve_alpha: false, anti_alias: true, ..Default::default() };
        coverage_png(doc, art, region, &options)
    }

    /// Decode the padded raster of the art flattened with the given options.
    fn coverage_png(doc: &Document, art: &[Node], region: Rect, options: &FlattenOptions) -> image::RgbaImage {
        let raster = render_raster(doc, art, region, 72.0, None, options).unwrap();
        image::load_from_memory_with_format(&raster.blob.bytes, image::ImageFormat::Png).unwrap().to_rgba8()
    }

    #[test]
    fn flatten_coverage_preserves_pattern_opacity_in_a_mask() {
        let region = Rect::new(0.0, 0.0, 20.0, 10.0);
        let mut doc = Document::new(region.width(), region.height());
        let mut tile = Node::path(
            doc.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        tile.opacity = 0.4;
        doc.patterns.push(PatternDef::new("Shared", vec![Arc::new(tile)]));
        let paint = Paint::Pattern { pattern: "Shared".into(), xf: Affine::IDENTITY };
        let mask = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(paint.clone(), Paint::None, 0.0));
        let masked_art = Node::path(
            doc.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        )
        .with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, false))));
        let ordinary = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(10.0, 0.0, 20.0, 10.0)), Appearance::basic(paint, Paint::None, 0.0));
        let png = flatten_coverage_png(&doc, &[masked_art, ordinary], region);
        let masked = png.get_pixel(6, 6).0;
        assert!(masked[3] > 0 && masked[3] < 255, "the mask keeps its actual partial luminance: {masked:?}");
        assert_eq!(png.get_pixel(16, 6).0[3], 255, "ordinary use of the same pattern draws full coverage");
    }

    #[test]
    fn flatten_coverage_keeps_live_appearance_inside_symbols() {
        let mut d = Document::new(60.0, 30.0);
        let children = [10.0, 40.0]
            .map(|x| {
                let mut n = Node::path(
                    d.alloc_id(),
                    shapes::rectangle(Rect::new(x, 10.0, x + 10.0, 20.0)),
                    Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
                );
                n.opacity = 0.25;
                Arc::new(n)
            })
            .to_vec();
        let mut live = Node::new(d.alloc_id(), NodeKind::Blend { children, spec: Default::default() });
        live.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 8.0).into();
        live.opacity = 0.5;
        let mut expected = live.clone();
        opaque(&mut expected);
        d.symbols.push(vectorcraft_doc::Symbol { name: "Live".into(), art: Arc::new(live), dynamic: false });
        let mut actual = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Live".into(), xf: Default::default() });
        expand_see_through(&d, &mut None, &mut actual);
        opaque(&mut actual);
        let mut renderer = vectorcraft_render::Renderer::new();
        let region = Rect::new(0.0, 0.0, 60.0, 30.0);
        let want = renderer.render_region(&isolated_doc(&d, vec![expected]), region, 1.0, false);
        let got = renderer.render_region(&isolated_doc(&d, vec![actual]), region, 1.0, false);
        assert!(got.pixels == want.pixels, "coverage keeps the live object's own painted area");
    }

    #[test]
    fn flatten_coverage_keeps_envelope_appearance_inside_symbols() {
        use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};

        for distort in [false, true] {
            for outer_symbol in [false, true] {
                let mut d = Document::new(80.0, 60.0);
                let mut shape = Node::path(
                    d.alloc_id(),
                    shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 40.0)),
                    Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 8.0),
                );
                shape.opacity = 0.25;
                let envelope = |id, content| {
                    Node::new(
                        id,
                        NodeKind::Envelope {
                            content: vec![Arc::new(content)],
                            kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 60.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
                            fidelity: 50.0,
                            editing: false,
                            options: EnvelopeOptions { distort_appearance: distort, ..Default::default() },
                            frame: Box::default(),
                        },
                    )
                };
                let mut expected = envelope(d.alloc_id(), shape.clone());
                opaque(&mut expected);
                let art = if outer_symbol { envelope(d.alloc_id(), shape) } else { shape };
                d.symbols.push(vectorcraft_doc::Symbol { name: "Envelope".into(), art: Arc::new(art), dynamic: false });
                let symbol = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Envelope".into(), xf: Default::default() });
                let mut actual = if outer_symbol { symbol } else { envelope(d.alloc_id(), symbol) };
                expand_see_through(&d, &mut None, &mut actual);
                opaque(&mut actual);
                let mut renderer = vectorcraft_render::Renderer::new();
                let region = Rect::new(0.0, 0.0, 80.0, 60.0);
                let want = renderer.render_region(&isolated_doc(&d, vec![expected]), region, 1.0, false);
                let got = renderer.render_region(&isolated_doc(&d, vec![actual]), region, 1.0, false);
                assert!(got.pixels == want.pixels, "coverage keeps stroke distortion: {distort}, outer symbol: {outer_symbol}");
            }
        }
    }

    #[test]
    fn flatten_coverage_keeps_clip_geometry_independent_of_its_stroke() {
        for wrapped in [false, true] {
            for compound in [false, true] {
                for brushed in [false, true] {
                    let mut d = Document::new(30.0, 30.0);
                    let mut gradient = vectorcraft_color::Gradient::default();
                    for stop in &mut gradient.stops {
                        stop.opacity = 0.0;
                    }
                    let stroke = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(gradient)));
                    let mut look = Appearance::basic(Paint::None, stroke, 20.0);
                    if brushed {
                        look.stroke_mut().unwrap().brush = Some("Ignored clip brush".into());
                    }
                    let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0)), look.clone());
                    if compound {
                        clip = Node::new(d.alloc_id(), NodeKind::Compound { children: vec![Arc::new(clip)], rule: FillRule::NonZero });
                        clip.appearance = look.into();
                    }
                    clip.opacity = 0.25;
                    let mut paint = Node::path(
                        d.alloc_id(),
                        shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 30.0)),
                        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
                    );
                    paint.opacity = 0.25;
                    let art = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(paint)], clip: true });
                    let mut expected = art.clone();
                    opaque(&mut expected);
                    let mut actual = if wrapped {
                        d.symbols.push(vectorcraft_doc::Symbol { name: "Clip".into(), art: Arc::new(art), dynamic: false });
                        Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Clip".into(), xf: Default::default() })
                    } else {
                        art
                    };
                    expand_see_through(&d, &mut None, &mut actual);
                    opaque(&mut actual);
                    let mut renderer = vectorcraft_render::Renderer::new();
                    let region = Rect::new(0.0, 0.0, 30.0, 30.0);
                    let want = renderer.render_region(&isolated_doc(&d, vec![expected]), region, 1.0, false);
                    let got = renderer.render_region(&isolated_doc(&d, vec![actual]), region, 1.0, false);
                    assert_eq!(want.pixel(15, 15)[3], 255);
                    assert_eq!(want.pixel(5, 15)[3], 0);
                    assert!(
                        got.pixels == want.pixels,
                        "clip stroke must not enlarge the clip: wrapped {wrapped}, compound {compound}, brushed {brushed}"
                    );
                }
            }
        }
    }

    #[test]
    fn flatten_coverage_constructs_one_lazy_scratch_for_all_instances() {
        use super::super::analysis::SCRATCH_CONSTRUCTIONS;

        let mut d = Document::new(10.0, 10.0);
        let mut shape = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        shape.opacity = 0.5;
        d.symbols.push(vectorcraft_doc::Symbol { name: "Leaf".into(), art: Arc::new(shape.clone()), dynamic: false });
        let render = |art: &[Node]| {
            let before = SCRATCH_CONSTRUCTIONS.with(std::cell::Cell::get);
            render_raster(&d, art, Rect::new(0.0, 0.0, 10.0, 10.0), 72.0, None, &FlattenOptions::default()).unwrap();
            SCRATCH_CONSTRUCTIONS.with(std::cell::Cell::get) - before
        };
        assert_eq!(render(&[shape]), 0, "ordinary art does not construct a scratch");
        let instances: Vec<_> =
            (0..4).map(|_| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Leaf".into(), xf: Default::default() })).collect();
        // Exercise roots and children together in the same coverage pass.
        let group = Node::group(d.alloc_id(), instances[1..].iter().cloned().map(Arc::new).collect());
        let before = SCRATCH_CONSTRUCTIONS.with(std::cell::Cell::get);
        render_raster(&d, &[instances[0].clone(), group], Rect::new(0.0, 0.0, 10.0, 10.0), 72.0, None, &FlattenOptions::default()).unwrap();
        assert_eq!(SCRATCH_CONSTRUCTIONS.with(std::cell::Cell::get) - before, 1, "all instances share one scratch");
    }

    /// The coverage of a rendered 3D member in the art of a nested symbol is its image, also in a
    /// repeat, and its shaded faces in a compound shape, as the plan converts them.
    #[test]
    fn flatten_coverage_draws_rendered_members_in_symbols_as_the_plan_does() {
        use serde_json::json;
        use vectorcraft_doc::{Effect, RepeatSpec, Symbol};

        for (holder, image) in [("group", true), ("repeat", true), ("compound shape", false)] {
            let mut d = Document::new(200.0, 200.0);
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let mut solid = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(50.0, 50.0, 100.0, 100.0)), look);
            let params = json!({"depth": 60, "position": "isometricTop", "render": {"mode": "rendered", "quality": "low"}});
            solid.appearance.effects.push(Effect { id: "threeD.extrude".into(), params, visible: true });
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(solid)]);
            group.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveV": 5}), visible: true });
            d.symbols.push(Symbol { name: "Solid".into(), art: Arc::new(group), dynamic: false });
            let mut shown = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Solid".into(), xf: Default::default() });
            shown.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 10}), visible: true });
            // Only art that shows transparency is expanded.
            shown.opacity = 0.5;
            let shown = vec![Arc::new(shown)];
            let mut root = match holder {
                "repeat" => Node::new(d.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(shown, 100.0, 100.0))),
                _ => Node::group(d.alloc_id(), shown),
            };
            root.extras_mut().compound_shape = holder == "compound shape";
            let plain = Scratch::new(d.clone(), Default::default()).plain(&root);

            expand_see_through(&d, &mut None, &mut root);

            for (what, art) in [("coverage", &root), ("plan", &plain)] {
                let (mut images, mut paths) = (0, 0);
                art.walk(&mut |n| {
                    images += usize::from(matches!(n.kind, NodeKind::Image(_)));
                    paths += usize::from(matches!(n.kind, NodeKind::Path { .. }));
                });
                // A repeat in the plan is its copies.
                assert_eq!((images > 0, paths > 0), (image, !image), "{what} in a {holder}");
            }
        }
    }

    /// A 3D object in Rendered mode over a path counts as transparent by the pixels around it in its
    /// image, on its own and in a group, where the file has no transparency. An image with a white
    /// background is opaque, and see-through pixels do not count without that option.
    #[test]
    fn flatten_counts_the_see_through_pixels_of_a_rendered_3d_object() {
        for (background, option, grouped, counts) in [
            ("transparent", true, false, true),
            ("transparent", true, true, true),
            ("white", true, false, false),
            ("transparent", false, false, false),
        ] {
            let what = format!("{background} background, option {option}, grouped {grouped}");
            let mut d = Document::new(200.0, 200.0);
            let filled = |d: &mut Document, r: Rect, color| {
                Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(color), Paint::None, 0.0))
            };
            let below = filled(&mut d, Rect::new(0.0, 0.0, 200.0, 200.0), Color::rgb(0.9, 0.2, 0.1));
            let mut solid = filled(&mut d, Rect::new(50.0, 50.0, 100.0, 100.0), Color::rgb(0.0, 0.3, 0.9));
            let render = json!({"mode": "rendered", "quality": "low", "background": background});
            let params = json!({"depth": 60, "position": "isometricTop", "render": render});
            solid.appearance.effects.push(vectorcraft_doc::Effect { id: "threeD.extrude".into(), params, visible: true });
            if grouped {
                solid = Node::group(d.alloc_id(), vec![Arc::new(solid)]);
            }
            let roots = [below.id, solid.id];
            let layer = d.layers[0].id;
            for (i, n) in [below, solid].into_iter().enumerate() {
                d.insert(Some(layer), i, n).unwrap();
            }
            let o = FlattenOptions { no_transparency: option.then(BTreeSet::new), ..Default::default() };

            let plan = plan(&d, &roots, &o, false, None).unwrap();

            assert_eq!(plan.transparent, if counts { vec![roots[1]] } else { vec![] }, "{what}");
            let flattened: Vec<_> = plan.flat.iter().map(|f| f.roots.clone()).collect();
            assert_eq!(flattened, if counts { vec![roots.to_vec()] } else { vec![] }, "{what}");
        }
    }

    /// Where the file writes see-through pixels over white, a 3D object in Rendered mode is flattened with
    /// the path below it for those pixels of its image. Over bare paper, or with a white background, it
    /// stays.
    #[test]
    fn flatten_counts_the_pixels_of_a_rendered_3d_object_that_a_file_writes_over_white() {
        use crate::options::OverWhite;

        for (background, covers, flattens) in [("transparent", true, true), ("transparent", false, false), ("white", true, false)] {
            let mut d = Document::new(200.0, 200.0);
            let filled = |d: &mut Document, r: Rect, color| {
                Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(color), Paint::None, 0.0))
            };
            let mut solid = filled(&mut d, Rect::new(50.0, 50.0, 100.0, 100.0), Color::rgb(0.0, 0.3, 0.9));
            let render = json!({"mode": "rendered", "quality": "low", "background": background});
            let params = json!({"depth": 60, "position": "isometricTop", "render": render});
            solid.appearance.effects.push(vectorcraft_doc::Effect { id: "threeD.extrude".into(), params, visible: true });
            let mut art = vec![solid];
            if covers {
                art.insert(0, filled(&mut d, Rect::new(0.0, 0.0, 200.0, 200.0), Color::rgb(0.9, 0.2, 0.1)));
            }
            let roots: Vec<NodeId> = art.iter().map(|n| n.id).collect();
            let layer = d.layers[0].id;
            for (i, n) in art.into_iter().enumerate() {
                d.insert(Some(layer), i, n).unwrap();
            }
            let o = FlattenOptions { over_white: Some(OverWhite::of(&d, false).unwrap()), ..Default::default() };

            let plan = plan(&d, &roots, &o, false, None).unwrap();

            let flattened: Vec<_> = plan.flat.iter().map(|f| f.roots.clone()).collect();
            assert_eq!(flattened, if flattens { vec![roots] } else { vec![] }, "{background} background, over a path {covers}");
        }
    }

    /// The strokes of a placed file read its brush once for a whole plan, however many of them use it.
    #[test]
    fn a_plan_reads_the_brush_of_a_placed_file_once_for_all_its_strokes() {
        use crate::outline::FILE_BRUSH_READS;
        use vectorcraft_doc::{LinkInfo, PlacedDocument};

        let reads_for = |strokes: usize| {
            let mut source = Document::new(100.0, 20.0);
            let mut pen = vectorcraft_brush::library(&source).into_iter().find(|b| b.name == "3 pt. Round").unwrap();
            pen.name = "Pen".into();
            vectorcraft_brush::store(&mut source, &[pen]);
            let art = (0..strokes).map(|_| {
                let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
                look.stroke_mut().unwrap().brush = Some("Pen".into());
                Arc::new(Node::path(source.alloc_id(), shapes::line((10.0, 10.0).into(), (90.0, 10.0).into()), look))
            });
            let art = Node::group(NodeId(0), art.collect());
            let placed = PlacedDocument {
                link: LinkInfo::new("strokes.vectorcraft"),
                key: format!("plan-brush-reads-{strokes}"),
                bounding: false,
                page_box: Default::default(),
                width: 100.0,
                height: 20.0,
                xf: Default::default(),
                placement: Default::default(),
            };
            let mut d = Document::new(100.0, 20.0);
            let blob = ImageBlob::new("application/json", placed.key.as_bytes().to_vec());
            vectorcraft_doc::placed_document::prime(&placed, blob.bytes.clone(), (source, art, Rect::new(0.0, 0.0, 100.0, 20.0)));
            d.images.insert(placed.key.clone(), blob);
            let node = Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(placed)));
            let id = node.id;
            d.insert(Some(d.layers[0].id), 0, node).unwrap();
            FILE_BRUSH_READS.with(|count| count.set(0));
            plan(&d, &[id], &FlattenOptions::default(), false, None).unwrap();
            FILE_BRUSH_READS.with(Cell::get)
        };

        let (few, many) = (reads_for(2), reads_for(6));

        assert!(few > 0, "the plan draws the strokes with the file's brush");
        assert_eq!(many, few);
    }

    /// A layer whose clipping path paints a 3D object in Rendered mode is flattened for the see-through
    /// pixels of its image where the file has no transparency, whether or not the path is marked as a
    /// clipping path. With a white background, or without that option, it is not.
    #[test]
    fn a_clipping_layer_counts_the_see_through_pixels_of_a_rendered_clipping_path() {
        for (background, option, counts) in [("transparent", true, true), ("white", true, false), ("transparent", false, false)] {
            for marked in [false, true] {
                let mut d = Document::new(200.0, 200.0);
                let filled = |d: &mut Document, r: Rect| {
                    Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
                };
                let mut clip = filled(&mut d, Rect::new(50.0, 50.0, 100.0, 100.0));
                clip.set_clipping_path(marked);
                let render = json!({"mode": "rendered", "quality": "low", "background": background});
                let params = json!({"depth": 60, "position": "isometricTop", "render": render});
                clip.appearance.effects.push(vectorcraft_doc::Effect { id: "threeD.extrude".into(), params, visible: true });
                let art = filled(&mut d, Rect::new(60.0, 60.0, 80.0, 80.0));
                let layer = Arc::make_mut(&mut d.layers[0]);
                *layer.children_mut().unwrap() = vec![Arc::new(clip), Arc::new(art)];
                layer.set_clips(true);
                let layer = layer.id;
                let o = FlattenOptions { no_transparency: option.then(BTreeSet::new), ..Default::default() };

                let layers = see_through_clip_layers(&d, &[layer], &o, None).unwrap();

                assert_eq!(layers, if counts { vec![layer] } else { vec![] }, "{background} background, option {option}, marked {marked}");
            }
        }
    }

    /// An object with a rendered 3D effect, a group with a Transform around one and an instance of a symbol
    /// that holds that group are flattened as an image. On a layer with an effect that reshapes paths
    /// only, they are flattened as the shaded faces, as without Rendered mode, also in a clip group. The
    /// objects of one plan each follow their own layer. Where the canvas runs that effect before the 3D
    /// effect, they stay an image: on a layer with a fill of its own, in a group with one, as the object
    /// of a symbol, in the symbol of an instance without a geometry effect and as a clipping path.
    #[test]
    fn flattening_draws_rendered_3d_effects_as_the_layer_around_them_does() {
        use serde_json::json;
        use vectorcraft_doc::{Effect, Symbol};

        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        let offset = || effect("path.offsetPath", json!({"offset": 2}));
        // `what` in a layer with Offset Path and in one without.
        let doc_with = |what: &str, layer_paints: bool, rendered: bool| {
            let mut d = Document::new(400.0, 200.0);
            let first = d.layers[0].id;
            let second = d.alloc_id();
            d.layers.push(Arc::new(Node::layer(second, "plain", vectorcraft_doc::LayerColor::Preset(1))));
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let layer = d.node_mut(first).unwrap();
            if layer_paints {
                layer.appearance = look.clone().into();
            }
            layer.appearance.effects.push(offset());
            let mut params = json!({"depth": 60, "position": "isometricTop"});
            if rendered {
                params["render"] = json!({"mode": "rendered", "quality": "low"});
            }
            let mut ids = vec![];
            for (layer, x) in [(first, 50.0), (second, 250.0)] {
                let mut art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 50.0, x + 50.0, 100.0)), look.clone());
                art.appearance.effects.push(effect("threeD.extrude", params.clone()));
                if what == "group" || what.ends_with("of a group") {
                    art = Node::group(d.alloc_id(), vec![Arc::new(art)]);
                    art.appearance.effects.push(effect("distort.transform", json!({"moveV": 5})));
                }
                if what.starts_with("painted group") {
                    art = Node::group(d.alloc_id(), vec![Arc::new(art)]);
                    art.appearance = look.clone().into();
                }
                if what.starts_with("clip group") {
                    let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x - 30.0, 10.0, x + 90.0, 150.0)), Appearance::default());
                    clip.set_clipping_path(true);
                    if what == "clip group with crop marks" {
                        clip.appearance.effects.push(effect(effects::CROP_MARKS, json!({})));
                    } else if what == "clip group with a 3D clipping path" {
                        clip = Node::path(clip.id, shapes::rectangle(Rect::new(x, 50.0, x + 50.0, 100.0)), look.clone());
                        clip.set_clipping_path(true);
                        clip.appearance.effects.push(effect("threeD.extrude", params.clone()));
                    }
                    art = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(art)]);
                    art.set_clips(true);
                }
                if what.contains("instance") {
                    let name = format!("Solid {x}");
                    d.symbols.push(Symbol { name: name.clone(), art: Arc::new(art), dynamic: false });
                    art = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name, xf: Default::default() });
                    art.appearance.effects.push(if what.starts_with("adjusted") {
                        effect("adjust.brightnessContrast", json!({"brightness": 20}))
                    } else {
                        effect("distort.transform", json!({"moveH": 10}))
                    });
                }
                art.opacity = 0.5;
                ids.push(art.id);
                d.insert(Some(layer), 0, art).unwrap();
            }
            (d, ids)
        };
        // Line art stays vector art, and an image is rasterized.
        let o = FlattenOptions::preset("high").unwrap();
        let parts = |what: &str, layer_paints: bool, rendered: bool| -> Vec<(bool, usize)> {
            let (d, ids) = doc_with(what, layer_paints, rendered);
            let p = plan(&d, &ids, &o, false, None).unwrap();
            let of = |id: &NodeId| p.flat.iter().find(|f| f.roots == [*id]).unwrap_or_else(|| panic!("{what} is flattened on its own"));
            ids.iter().map(of).map(|f| (!f.images.is_empty(), f.regions.len())).collect()
        };
        for what in ["object", "group", "instance of a group"] {
            let shaded = parts(what, false, false);
            assert!(shaded.iter().all(|(raster, regions)| !raster && *regions > 0), "{what}: {shaded:?}");
            assert_eq!(parts(what, false, true), [shaded[0], (true, 0)], "{what}");
        }
        for (what, layer_paints, image) in [
            ("clip group", false, false),
            ("clip group with crop marks", false, false),
            ("object", true, true),
            ("painted group", false, true),
            ("painted group of a group", false, true),
            ("instance of an object", false, true),
            ("adjusted instance of a group", false, true),
            ("clip group with a 3D clipping path", false, true),
        ] {
            let rasters: Vec<bool> = parts(what, layer_paints, true).iter().map(|(raster, _)| *raster).collect();
            assert_eq!(rasters, [image, true], "{what}, on a layer that paints: {layer_paints}");
        }
    }

    #[test]
    fn flatten_coverage_keeps_clipping_live_type_past_the_object_limit() {
        use vectorcraft_doc::live::with_generation_budget;
        use vectorcraft_doc::{CharStyle, TextObject};

        let mut d = Document::new(40.0, 40.0);
        let square = |d: &mut Document, r: Rect| {
            Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
        };
        let text = TextObject::point(craft_geom::Point::new(2.0, 15.0), "A", CharStyle::default());
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        let key = square(&mut d, Rect::new(20.0, 20.0, 24.0, 24.0));
        let live = Node::new(d.alloc_id(), NodeKind::Blend { children: vec![Arc::new(text), Arc::new(key)], spec: Default::default() });
        let shown = square(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0));
        let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(live), Arc::new(shown)], clip: true });

        let mut whole = group.clone();
        expand_see_through(&d, &mut None, &mut whole);
        assert!(matches!(whole.children().unwrap()[0].kind, NodeKind::Path { .. }), "the live object becomes its region");

        let mut limited = group;
        with_generation_budget(1, || expand_see_through(&d, &mut None, &mut limited));
        assert!(holds_live_type(&limited.children().unwrap()[0]), "the type is not outlined inside the live object");
    }

    #[test]
    fn flatten_refuses_art_that_a_live_clip_around_it_past_the_object_limit_clips() {
        use vectorcraft_doc::live::with_generation_budget;

        let mut d = Document::new(40.0, 40.0);
        let square = |d: &mut Document, r: Rect| {
            Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
        };
        let keys = [0.0, 20.0].map(|x| Arc::new(square(&mut d, Rect::new(x, 0.0, x + 20.0, 40.0))));
        let clip = Node::new(d.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec: Default::default() });
        let mut shown = square(&mut d, Rect::new(5.0, 5.0, 35.0, 35.0));
        shown.opacity = 0.5;
        let id = shown.id;
        let clip_id = clip.id;
        let other = Node { id: d.alloc_id(), ..shown.clone() };
        let roots = [id, other.id];
        let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(shown), Arc::new(other)], clip: true });
        let group_id = group.id;
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, group).unwrap();
        let o = FlattenOptions::default();

        assert_eq!(plan(&d, &roots, &o, false, None).unwrap().flat.len(), 1);

        let mut left = vectorcraft_doc::MAX_SYMBOL_NODES;
        let mut outlines = ClipOutlines::default();
        let (_, refused) = clipped_by_ancestors(&d, id, d.node(id).unwrap(), None, &mut outlines, &mut left);
        assert!(!refused && left < vectorcraft_doc::MAX_SYMBOL_NODES);
        assert!(outlines.outlines[&clip_id].as_ref().unwrap().is_some());
        // Even with no work left, every root uses the first root's evaluated outline.
        left = 0;
        for root in roots {
            let (_, refused) = clipped_by_ancestors(&d, root, d.node(root).unwrap(), None, &mut outlines, &mut left);
            assert!(!refused);
        }
        assert_eq!(outlines.outlines.len(), 1);

        outlines.outlines.clear();
        let (_, refused) = clipped_by_ancestors(&d, id, d.node(id).unwrap(), None, &mut outlines, &mut left);
        assert!(refused);
        left = vectorcraft_doc::MAX_SYMBOL_NODES;
        let (_, refused) = clipped_by_ancestors(&d, roots[1], d.node(roots[1]).unwrap(), None, &mut outlines, &mut left);
        assert!(refused, "the refusal is also cached");
        assert_eq!(left, vectorcraft_doc::MAX_SYMBOL_NODES);

        left = 0;
        assert!(clip_outline_path(d.node(id).unwrap(), &mut left).unwrap().is_some());
        assert_eq!(left, 0);

        let limited = |regions: Option<&[Rect]>| with_generation_budget(1, || plan(&d, &[id], &o, false, regions).map(|_| ()));
        assert_eq!(limited(None).unwrap_err().to_string(), TOO_MANY_LIVE_OBJECTS);
        assert_eq!(limited(Some(&[Rect::new(0.0, 0.0, 40.0, 40.0)])).unwrap_err().to_string(), TOO_MANY_LIVE_OBJECTS);
        limited(Some(&[Rect::new(100.0, 100.0, 140.0, 140.0)])).unwrap();

        d.node_mut(id).unwrap().opacity = 0.0;
        with_generation_budget(1, || plan(&d, &[id], &o, false, None).map(|_| ())).unwrap();

        // An opaque group that holds only art at 0% opacity shows nothing either.
        let art = d.node(id).unwrap().clone();
        let member = Node { id: d.alloc_id(), ..art.clone() };
        *d.node_mut(id).unwrap() = Node::group(id, vec![Arc::new(member)]);
        with_generation_budget(1, || plan(&d, &[id], &o, false, None).map(|_| ())).unwrap();
        *d.node_mut(id).unwrap() = art;

        d.node_mut(id).unwrap().opacity = 0.5;
        let group = d.remove(group_id).unwrap();
        let outer_clip = square(&mut d, Rect::new(100.0, 100.0, 140.0, 140.0));
        let outer = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(outer_clip), group], clip: true });
        d.insert(Some(layer), 0, outer).unwrap();
        with_generation_budget(1, || plan(&d, &[id], &o, false, None).map(|_| ())).unwrap();
    }

    /// Art in the hole of a clipping path outside a live one past the object limit does not show, so
    /// it gives no error. Art that reaches the filled part does, and so does art that an effect or a
    /// repeat between the two clipping paths can draw there.
    #[test]
    fn flatten_leaves_art_in_the_hole_of_an_outer_clip_around_a_refused_live_clip() {
        use vectorcraft_doc::live::with_generation_budget;

        let none = || Appearance::basic(Paint::None, Paint::None, 0.0);
        for (hole, between, refuses) in [
            (Rect::new(2.0, 2.0, 38.0, 38.0), "nothing", false),
            (Rect::new(2.0, 2.0, 38.0, 38.0), "effect", true),
            (Rect::new(2.0, 2.0, 38.0, 38.0), "repeat", true),
            (Rect::new(2.0, 2.0, 20.0, 38.0), "nothing", true),
        ] {
            let mut d = Document::new(40.0, 40.0);
            let square = |d: &mut Document, r: Rect| {
                Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
            };
            let keys = [0.0, 20.0].map(|x| Arc::new(square(&mut d, Rect::new(x, 0.0, x + 20.0, 40.0))));
            let live = Node::new(d.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec: Default::default() });
            let mut art = square(&mut d, Rect::new(5.0, 5.0, 35.0, 35.0));
            art.opacity = 0.5;
            let id = art.id;
            let mut inner = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(live), Arc::new(art)], clip: true });
            if between == "effect" {
                let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 30}), visible: true };
                inner.appearance.effects.push(effect);
            } else if between == "repeat" {
                let spec = vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(inner)], 0.0, 0.0);
                inner = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
            }
            let mut ring = shapes::rectangle(Rect::new(-10.0, -10.0, 50.0, 50.0));
            ring.subpaths.extend(shapes::rectangle(hole).subpaths);
            let mut clip = Node::path(d.alloc_id(), ring, none());
            if let NodeKind::Path { rule, .. } = &mut clip.kind {
                *rule = FillRule::EvenOdd;
            }
            let outer = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(inner)], clip: true });
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, outer).unwrap();

            let limited = with_generation_budget(1, || plan(&d, &[id], &FlattenOptions::default(), false, None).map(|_| ()));
            let error = limited.err().map(|e| e.to_string());
            assert_eq!(error.as_deref(), refuses.then_some(TOO_MANY_LIVE_OBJECTS), "hole {hole:?}, {between} between");
        }
    }

    /// The live clipping paths around art at 0% opacity and around art off the page do not take the
    /// budget that the clipping path of painted art needs, whichever comes first.
    #[test]
    fn unpainted_art_leaves_the_clip_budget_to_painted_art() {
        let mut d = Document::new(40.0, 40.0);
        let layer = d.layers[0].id;
        let square = |d: &mut Document, r: Rect| {
            Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
        };
        let roots = [(0.0, 0.0), (0.5, 100.0), (0.5, 0.0)].map(|(opacity, left)| {
            let keys = [left, left + 20.0].map(|x| Arc::new(square(&mut d, Rect::new(x, 0.0, x + 20.0, 40.0))));
            let clip = Node::new(d.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec: Default::default() });
            let mut art = square(&mut d, Rect::new(left + 5.0, 5.0, left + 35.0, 35.0));
            art.opacity = opacity;
            let id = art.id;
            let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
            d.insert(Some(layer), 0, group).unwrap();
            id
        });
        let plain = roots.map(|id| d.node(id).unwrap().clone());

        let mut left = vectorcraft_doc::MAX_SYMBOL_NODES;
        let (clipped, refused) = clipped_by_ancestors(&d, roots[2], &plain[2], None, &mut ClipOutlines::default(), &mut left);
        assert!(!refused);
        let one = vectorcraft_doc::MAX_SYMBOL_NODES - left;
        assert!(one > 0, "a live clipping path spends the budget");

        let page = [Rect::new(0.0, 0.0, 40.0, 40.0)];
        let (mut left, mut unshown_left) = (one, 0);
        let (all, refused) = clipped_roots(&d, &roots, &plain, Some(&page), &mut ClipOutlines::default(), (&mut left, &mut unshown_left));
        assert_eq!(refused, [true, true, false], "the budget for one clipping path goes to the painted art");
        assert_eq!(all[2], clipped);
        assert_eq!(all[..2], plain[..2], "the results keep the order of the roots");

        let (mut left, mut unshown_left) = (one, vectorcraft_doc::MAX_SYMBOL_NODES);
        let (_, refused) = clipped_roots(&d, &roots, &plain, Some(&page), &mut ClipOutlines::default(), (&mut left, &mut unshown_left));
        assert_eq!(refused, [false; 3], "the others have a budget of their own");

        // An effect around the art can bring it onto the page.
        let mut moved = d.clone();
        let group = moved.parent_of(roots[1]).unwrap();
        let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": -100}), visible: true };
        moved.node_mut(group).unwrap().appearance.effects.push(effect);
        let (mut left, mut unshown_left) = (vectorcraft_doc::MAX_SYMBOL_NODES, 0);
        let budgets = (&mut left, &mut unshown_left);
        let (_, refused) = clipped_roots(&moved, &roots[1..2], &plain[1..2], Some(&page), &mut ClipOutlines::default(), budgets);
        assert_eq!(refused, [false], "it takes from the budget of the art that shows");

        let hidden = Node { visible: false, ..plain[2].clone() };
        let (mut left, mut unshown_left) = (one, one);
        let budgets = (&mut left, &mut unshown_left);
        let (_, refused) = clipped_roots(&d, &roots[2..], &[hidden], None, &mut ClipOutlines::default(), budgets);
        assert_eq!((refused, left, unshown_left), (vec![false], one, one), "a hidden object needs no region");

        // An opaque group shows nothing when all its art is at 0% opacity.
        let art = Node { opacity: 0.0, ..plain[2].clone() };
        let group = Node::group(roots[2], vec![Arc::new(art)]);
        let (mut left, mut unshown_left) = (one, one);
        let budgets = (&mut left, &mut unshown_left);
        let (_, refused) = clipped_roots(&d, &roots[2..], &[group], None, &mut ClipOutlines::default(), budgets);
        assert_eq!((refused, left, unshown_left), (vec![false], one, 0), "it takes from the budget of the art that cannot show");
    }

    /// The scan for opaque art expands nothing in art at 0% opacity, nor the art that a clip group
    /// in a clipping path clips.
    #[test]
    fn flatten_coverage_leaves_the_object_limit_to_the_art_it_needs() {
        use vectorcraft_doc::{CharStyle, TextObject};

        let mut d = Document::new(40.0, 40.0);
        let square = |d: &mut Document, r: Rect| {
            Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
        };
        let text = TextObject::point(craft_geom::Point::new(2.0, 15.0), "A", CharStyle::default());
        let text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        let key = square(&mut d, Rect::new(20.0, 20.0, 24.0, 24.0));
        let live = Node::new(d.alloc_id(), NodeKind::Blend { children: vec![Arc::new(text), Arc::new(key)], spec: Default::default() });
        let shown = square(&mut d, Rect::new(0.0, 0.0, 40.0, 40.0));
        let clip_group = |d: &mut Document, clip: &Node, art: &Node| {
            Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip.clone()), Arc::new(art.clone())], clip: true })
        };
        let needed = clip_group(&mut d, &live, &shown);
        let transparent = Node { opacity: 0.0, ..needed.clone() };
        let nested = clip_group(&mut d, &shown, &live);
        let nested = clip_group(&mut d, &nested, &shown);

        for (art, spends) in [(needed, true), (transparent, false), (nested, false)] {
            let mut scratch = Some(Scratch::new(d.clone(), FlattenOptions::default()));
            let mut covered = art.clone();
            expand_see_through(&d, &mut scratch, &mut covered);
            let left = scratch.unwrap().symbol_nodes_left;
            assert_eq!((left < vectorcraft_doc::MAX_SYMBOL_NODES, covered != art), (spends, spends));
        }
    }

    #[test]
    fn placed_source_flattening_keeps_alpha_over_an_independent_selected_layer() {
        let mut doc = Document::new(100.0, 100.0);
        let bottom = doc.default_layer().unwrap();
        doc.add_layer(None);
        let top = doc.add_layer(None);
        let backdrop = doc.alloc_id();
        let source = doc.alloc_id();
        let make_rect = |id, bounds, color| Node::path(id, shapes::rectangle(bounds), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
        let below = make_rect(backdrop, Rect::new(0.0, 0.0, 40.0, 40.0), Color::rgb(0.0, 0.0, 1.0));
        let mut above = make_rect(source, Rect::new(20.0, 0.0, 60.0, 40.0), Color::rgb(1.0, 0.0, 0.0));
        above.opacity = 0.5;
        doc.insert(Some(bottom), 0, below).unwrap();
        doc.insert(Some(top), 0, above).unwrap();

        let roots = [backdrop, source];
        let planned = plan_placed_sources(&doc, &roots, &FlattenOptions::default(), false).unwrap();
        assert_eq!(planned.kept, vec![backdrop]);
        assert_eq!(planned.flat.len(), 1);
        let flat = &planned.flat[0];
        assert_eq!(flat.roots, vec![source]);
        assert_eq!(flat.regions.len(), 1);
        assert!((flat.regions[0].1.alpha - 0.5).abs() < 1e-5);

        doc.node_mut(source).unwrap().opacity = 0.0;
        let hidden = plan_placed_sources(&doc, &roots, &FlattenOptions::default(), false).unwrap();
        assert!(!hidden.flat.iter().any(|flat| !flat.regions.is_empty() || !flat.images.is_empty()));
    }

    /// Art over selected art that a clip group or a see-through group in the same layer holds flattens
    /// with it only when the group draws that art as it is, but for a clipping path without paint. It
    /// keeps its opacity over the art of the other groups, and is opaque over art that is not selected
    /// and where it knocks out the art under it.
    #[test]
    fn placed_source_flattening_keeps_alpha_over_art_in_a_group() {
        for (case, together, alpha) in [
            ("clip group", true, 1.0),
            ("clip group with a fill", false, 0.5),
            ("clip group with a stroke", false, 0.5),
            ("clip group in a knockout layer", false, 1.0),
            ("clip group on a knockout page", false, 1.0),
            ("see-through group", false, 0.5),
            ("art between", false, 1.0),
        ] {
            let mut doc = Document::new(100.0, 100.0);
            let layer = doc.default_layer().unwrap();
            doc.page_knockout = case == "clip group on a knockout page";
            if case == "clip group in a knockout layer" {
                doc.node_mut(layer).unwrap().knockout = Knockout::On;
            }
            let look = |rgb: [f32; 3]| Appearance::basic(Paint::solid(Color::rgb(rgb[0], rgb[1], rgb[2])), Paint::None, 0.0);
            let make_rect = |id, x: f64, look| Node::path(id, shapes::rectangle(Rect::new(x, 0.0, x + 40.0, 40.0)), look);
            let (clip, below, between, above) = (doc.alloc_id(), doc.alloc_id(), doc.alloc_id(), doc.alloc_id());
            let mut members = vec![Arc::new(make_rect(below, 0.0, look([0.0, 0.0, 1.0])))];
            if case.starts_with("clip") {
                let paint = match case {
                    "clip group with a fill" => look([0.0, 1.0, 0.0]),
                    "clip group with a stroke" => Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0),
                    _ => Appearance::default(),
                };
                members.insert(0, Arc::new(make_rect(clip, 0.0, paint)));
            }
            let mut group = Node::group(doc.alloc_id(), members);
            group.set_clips(case.starts_with("clip"));
            if case == "see-through group" {
                group.opacity = 0.5;
            }
            let mut art = vec![group];
            if case == "art between" {
                art.push(make_rect(between, 10.0, look([0.0, 1.0, 0.0])));
            }
            let mut top = make_rect(above, 20.0, look([1.0, 0.0, 0.0]));
            top.opacity = 0.5;
            art.push(top);
            for (i, n) in art.into_iter().enumerate() {
                doc.insert(Some(layer), i, n).unwrap();
            }

            let planned = plan_placed_sources(&doc, &[below, above], &FlattenOptions::default(), false).unwrap();
            let roots: Vec<_> = planned.flat.iter().map(|f| f.roots.clone()).collect();
            assert_eq!(roots, [if together { vec![below, above] } else { vec![above] }], "{case}");
            let alphas: Vec<f32> = planned.flat[0].regions.iter().map(|(_, fill)| fill.alpha).collect();
            assert!(!alphas.is_empty(), "{case}");
            for a in alphas {
                assert!((a - alpha).abs() < 1e-5, "{case}: {a}");
            }
        }
    }

    /// Art that multiplies over selected art in a group with opacity, or in a clip group whose path has a
    /// fill, is opaque and has the color that the two give. The art in the group with opacity stays
    /// there, and the art in the clip group flattens with the art above. Art that multiplies in the group
    /// itself flattens apart from art below the group.
    #[test]
    fn placed_source_flattening_blends_over_art_in_a_group() {
        for (case, inside, colors) in [
            ("see-through group", false, vec![[128, 0, 0], [255, 0, 0]]),
            ("clip group with a fill", false, vec![[0, 0, 0], [255, 0, 0]]),
            ("see-through group", true, vec![]),
        ] {
            let mut doc = Document::new(100.0, 100.0);
            let layer = doc.default_layer().unwrap();
            let look = |rgb: [f32; 3]| Appearance::basic(Paint::solid(Color::rgb(rgb[0], rgb[1], rgb[2])), Paint::None, 0.0);
            let make_rect = |id, x: f64, look| Node::path(id, shapes::rectangle(Rect::new(x, 0.0, x + 40.0, 40.0)), look);
            let (clip, below, above) = (doc.alloc_id(), doc.alloc_id(), doc.alloc_id());
            let below_art = make_rect(below, 0.0, look([0.0, 0.0, 1.0]));
            let mut above_art = make_rect(above, 20.0, look([1.0, 0.0, 0.0]));
            above_art.blend = BlendMode::Multiply;
            let (held, beside) = if inside { (above_art, below_art) } else { (below_art, above_art) };
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(held)]);
            if case == "see-through group" {
                group.opacity = 0.5;
            } else {
                group.children_mut().unwrap().insert(0, Arc::new(make_rect(clip, 0.0, look([0.0, 1.0, 0.0]))));
                group.set_clips(true);
            }
            let art = if inside { [beside, group] } else { [group, beside] };
            for (i, n) in art.into_iter().enumerate() {
                doc.insert(Some(layer), i, n).unwrap();
            }

            let planned = plan_placed_sources(&doc, &[below, above], &FlattenOptions::default(), false).unwrap();
            assert_eq!(planned.flat.len(), 1, "{case}, inside {inside}");
            let flat = &planned.flat[0];
            let (together, kept) = if case == "see-through group" { (vec![above], vec![below]) } else { (vec![below, above], vec![]) };
            assert_eq!(flat.roots, together, "{case}, inside {inside}");
            assert_eq!(planned.kept, kept, "{case}, inside {inside}");
            let mut seen = vec![];
            for (_, fill) in &flat.regions {
                let Paint::Solid { color, .. } = &fill.paint else { panic!("{case}: a solid fill") };
                assert!(inside || (fill.alpha - 1.0).abs() < 1e-5, "{case}: {}", fill.alpha);
                let [r, g, b, _] = color.to_rgba8(1.0);
                seen.push([r, g, b]);
            }
            for color in colors {
                let near = |c: &[u8; 3]| c.iter().zip(color).all(|(a, b)| a.abs_diff(b) <= 1);
                assert!(seen.iter().any(near), "{case}: {color:?} in {seen:?}");
            }
        }
    }

    /// The place of a group of many objects takes a few looks at bounds for each of them, with other art
    /// between them.
    #[test]
    fn the_place_of_many_objects_takes_few_looks_at_bounds() {
        const OBJECTS: usize = 128;
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.default_layer().unwrap();
        let mut roots = vec![];
        for i in 0..OBJECTS {
            for x in [0.0, 60.0] {
                let id = doc.alloc_id();
                let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
                let at = doc.node(layer).unwrap().children().unwrap().len();
                doc.insert(Some(layer), at, Node::path(id, shapes::rectangle(Rect::new(x, 0.0, x + 30.0, 30.0)), look)).unwrap();
                if x == 0.0 {
                    roots.push(id);
                }
            }
            assert_eq!(roots.len(), i + 1);
        }
        let reaches = [Some(Rect::new(0.0, 0.0, 30.0, 30.0)); OBJECTS];
        let o = FlattenOptions { in_layers: true, ..FlattenOptions::default() };
        let places = Places::new(&doc, &roots, &reaches, &[false; OBJECTS], &[], &o).unwrap();
        RUN_BOUNDS_SEEN.with(|s| s.set(0));
        let all: Vec<usize> = (0..OBJECTS).collect();
        let fit = places.fit(&all, false, &[]).unwrap();
        let seen = RUN_BOUNDS_SEEN.with(std::cell::Cell::take);
        assert!(matches!(fit, Some(Fit::At(place)) if place == OBJECTS - 1), "all go in the place of the topmost object");
        assert!((1..=OBJECTS * 4).contains(&seen), "looked at bounds {seen} times");
    }

    /// Overlapping objects in groups with opacity split off one at a time, also with art in a filled clip
    /// group below them all. Each split takes a look at bounds or two, not one for each object left.
    #[test]
    fn splitting_objects_off_one_at_a_time_takes_few_looks_at_bounds() {
        const OBJECTS: usize = 128;
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.default_layer().unwrap();
        let (left, right) = (Rect::new(0.0, 0.0, 30.0, 30.0), Rect::new(60.0, 0.0, 90.0, 30.0));
        let look = || Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut roots = vec![];
        for i in 0..OBJECTS {
            let bounds = if i == 0 { right } else { left };
            let art = Node::path(doc.alloc_id(), shapes::rectangle(bounds), look());
            roots.push(art.id);
            let mut group = Node::group(doc.alloc_id(), vec![Arc::new(art)]);
            if i == 0 {
                let clip = Node::path(doc.alloc_id(), shapes::rectangle(bounds), look());
                group.children_mut().unwrap().insert(0, Arc::new(clip));
                group.set_clips(true);
            } else {
                group.opacity = 0.5;
            }
            doc.insert(Some(layer), i, group).unwrap();
        }
        let mut reaches = [Some(left); OBJECTS];
        reaches[0] = Some(right);
        let places = Places::new(&doc, &roots, &reaches, &[false; OBJECTS], &[], &FlattenOptions::default()).unwrap();
        let all: Vec<usize> = (0..OBJECTS).collect();
        RUN_BOUNDS_SEEN.with(|s| s.set(0));
        for top in (1..OBJECTS).rev() {
            let Some(Fit::From(start)) = places.fit(&all[..=top], false, &[]).unwrap() else { panic!("object {top} splits off") };
            assert_eq!(start, top);
        }
        let seen = RUN_BOUNDS_SEEN.with(std::cell::Cell::take);
        assert!((1..=OBJECTS * 2).contains(&seen), "looked at bounds {seen} times");
    }

    /// See-through objects in a row that each overlap the next one, with art that is not flattened over
    /// both between them, flatten one at a time. Each is composited over the one it overlaps and not over
    /// all of those below it.
    #[test]
    fn flat_art_is_composited_over_the_objects_near_it() {
        const OBJECTS: usize = 64;
        let mut doc = Document::new(2000.0, 100.0);
        let layer = doc.default_layer().unwrap();
        let mut roots = vec![];
        for i in 0..OBJECTS {
            let x = 20.0 * i as f64;
            for (width, opacity) in [(10.0, 1.0), (30.0, 0.5)] {
                let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
                let mut art = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(x, 0.0, x + width, 30.0)), look);
                art.opacity = opacity;
                if opacity < 1.0 {
                    roots.push(art.id);
                }
                let at = doc.node(layer).unwrap().children().unwrap().len();
                doc.insert(Some(layer), at, art).unwrap();
            }
        }
        let o = FlattenOptions { in_layers: true, preserve_alpha: false, ..FlattenOptions::default() };
        COMPOSITED_UNDER.with(|c| c.set(0));
        let planned = plan(&doc, &roots, &o, false, None).unwrap();
        assert_eq!(COMPOSITED_UNDER.with(std::cell::Cell::take), OBJECTS - 1);
        let mut flat: Vec<Vec<NodeId>> = planned.flat.iter().map(|f| f.roots.clone()).collect();
        flat.sort_by_key(|ids| roots.iter().position(|id| ids.contains(id)));
        assert_eq!(flat, roots.iter().map(|id| vec![*id]).collect::<Vec<_>>());
    }

    /// Whether another group's topmost object lies between two objects of a group, and touches the group,
    /// is found with a few looks at bounds for each group of many.
    #[test]
    fn groups_that_cross_are_found_in_few_looks_at_bounds() {
        const PAIRS: usize = 256;
        // Objects i and PAIRS + i flatten together, below each other and apart from the other pairs. The
        // last pair reaches over the one before it.
        let reach = |i: usize| {
            let x = 40.0 * (i % PAIRS) as f64;
            Rect::new(if i == 2 * PAIRS - 1 { x - 40.0 } else { x }, 0.0, x + 30.0, 30.0)
        };
        let reaches: Vec<Option<Rect>> = (0..2 * PAIRS).map(|i| Some(reach(i))).collect();
        let groups: Vec<Vec<usize>> = (0..PAIRS).map(|i| vec![i, PAIRS + i]).collect();
        let tops = GroupTops::new(&groups, &reaches, &FlattenOptions { in_layers: true, ..FlattenOptions::default() }).unwrap();
        RUN_BOUNDS_SEEN.with(|s| s.set(0));
        let crossed: Vec<usize> = (0..PAIRS).filter(|&i| tops.crossed(&groups[i], &reaches).unwrap()).collect();
        assert_eq!(crossed, vec![PAIRS - 1]);
        let seen = RUN_BOUNDS_SEEN.with(std::cell::Cell::take);
        assert!((1..=PAIRS * 64).contains(&seen), "looked at bounds {seen} times");
    }

    #[test]
    fn placed_source_flattening_keeps_overlapping_layers_apart() {
        let mut doc = Document::new(100.0, 100.0);
        let bottom = doc.default_layer().unwrap();
        let top = doc.add_layer(None);
        for (layer, x) in [(bottom, 0.0), (top, 20.0)] {
            let id = doc.alloc_id();
            let look = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
            doc.insert(Some(layer), 0, Node::path(id, shapes::rectangle(Rect::new(x, 0.0, x + 40.0, 40.0)), look)).unwrap();
            doc.node_mut(layer).unwrap().opacity = 0.5;
        }
        let planned = plan_placed_sources(&doc, &[bottom, top], &FlattenOptions::default(), false).unwrap();
        let roots: Vec<_> = planned.flat.iter().map(|f| f.roots.clone()).collect();
        assert_eq!(roots, [vec![bottom], vec![top]], "each layer keeps its own flat art");
    }

    /// Placed art at 0% opacity in a knockout group flattens with the placed art that it removes. It stays
    /// when art that is not flattened comes between the two, also where that art is beside them.
    #[test]
    fn placed_clear_art_stays_over_art_of_another_run() {
        for between in [false, true] {
            let mut doc = Document::new(100.0, 100.0);
            let layer = doc.default_layer().unwrap();
            let mut art = |rect: Rect, opacity: f32| {
                let look = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0);
                let mut art = Node::path(doc.alloc_id(), shapes::rectangle(rect), look);
                art.opacity = opacity;
                art
            };
            let below = art(Rect::new(0.0, 0.0, 40.0, 40.0), 1.0);
            let beside = art(Rect::new(70.0, 70.0, 90.0, 90.0), 1.0);
            let clear = art(Rect::new(20.0, 0.0, 60.0, 40.0), 0.0);
            let (ids, clear_id) = ([below.id, clear.id], clear.id);
            let children = [Some(below), between.then_some(beside), Some(clear)].into_iter().flatten().map(Arc::new).collect();
            let mut group = Node::group(doc.alloc_id(), children);
            group.knockout = Knockout::On;
            doc.insert(Some(layer), 0, group).unwrap();
            let o = FlattenOptions { in_layers: true, ..FlattenOptions::default() };
            let planned = plan_placed_sources(&doc, &ids, &o, false).unwrap();
            let flattens = planned.flat.iter().any(|f| f.roots.contains(&clear_id));
            assert_eq!((flattens, planned.kept.contains(&clear_id)), (!between, between), "art between: {between}");
        }
    }

    /// Art that blends with art of a lower layer, through its own or its layer's blend mode or its
    /// shadow's, is flattened with it, and with the art in the layers between them. It stays apart
    /// from art it doesn't overlap and from art in a layer that doesn't print.
    #[test]
    fn placed_source_flattening_blends_across_layers() {
        // Red and blue squares from `x`, each in a layer of its own, bottom first.
        let layers = |xs: &[f64]| {
            let mut doc = Document::new(200.0, 100.0);
            let mut out = vec![];
            for (i, &x) in xs.iter().enumerate() {
                let layer = if i == 0 { doc.default_layer().unwrap() } else { doc.add_layer(None) };
                let (id, color) = (doc.alloc_id(), if i % 2 == 0 { Color::rgb(0.0, 0.0, 1.0) } else { Color::rgb(1.0, 0.0, 0.0) });
                let look = Appearance::basic(Paint::solid(color), Paint::None, 0.0);
                doc.insert(Some(layer), 0, Node::path(id, shapes::rectangle(Rect::new(x, 0.0, x + 40.0, 40.0)), look)).unwrap();
                out.push((layer, id));
            }
            (doc, out)
        };
        let flat = |doc: &Document, roots: &[NodeId]| -> Vec<Vec<NodeId>> {
            let planned = plan_placed_sources(doc, roots, &FlattenOptions::default(), false).unwrap();
            planned.flat.iter().map(|f| f.roots.clone()).collect()
        };

        let (mut doc, ids) = layers(&[0.0, 20.0]);
        let [(lower, below), (upper, above)] = ids[..] else { panic!("two layers") };
        for layer in [lower, upper] {
            doc.node_mut(layer).unwrap().blend = BlendMode::Multiply;
        }
        let planned = plan_placed_sources(&doc, &[lower, upper], &FlattenOptions::default(), false).unwrap();
        assert_eq!(planned.flat.len(), 1, "the layers flatten together");
        assert_eq!(planned.flat[0].roots, [lower, upper]);
        let overlap = planned.flat[0].regions.iter().find(|(path, _)| path.bounds().is_some_and(|b| b.contains(craft_geom::Point::new(30.0, 20.0))));
        let (_, fill) = overlap.expect("a region where the squares overlap");
        assert!(matches!(&fill.paint, Paint::Solid { color, .. } if color.to_rgba8(1.0)[..3] == [0, 0, 0]), "red over blue in Multiply is black");

        for layer in [lower, upper] {
            doc.node_mut(layer).unwrap().blend = BlendMode::Normal;
        }
        doc.node_mut(above).unwrap().blend = BlendMode::Multiply;
        assert_eq!(flat(&doc, &[below, above]), [vec![below, above]], "the blend mode of an object");
        let NodeKind::Layer { printable, .. } = &mut doc.node_mut(lower).unwrap().kind else { panic!("a layer") };
        *printable = false;
        assert_eq!(flat(&doc, &[below, above]), [vec![above]], "the lower layer doesn't print");

        let (mut doc, ids) = layers(&[0.0, 20.0]);
        let [(_, below), (_, above)] = ids[..] else { panic!("two layers") };
        let shadow = Effect { id: "stylize.dropShadow".into(), params: json!({"mode": "multiply"}), visible: true };
        doc.node_mut(above).unwrap().appearance.effects.push(shadow.clone());
        assert_eq!(flat(&doc, &[below, above]), [vec![below, above]], "the blend mode of a shadow");

        let blur = Effect { id: "blur.gaussian".into(), params: json!({"radius": 4}), visible: true };
        let glow = Effect { id: "stylize.innerGlow".into(), params: json!({"mode": "multiply", "opacity": 75}), visible: true };
        for (case, stack, want) in [
            ("blur then glow", vec![blur.clone(), glow], vec![below, above]),
            ("shadow then blur", vec![shadow.clone(), blur.clone()], vec![above]),
            ("blur then shadow", vec![blur, shadow], vec![below, above]),
        ] {
            doc.node_mut(above).unwrap().appearance.effects = stack;
            assert_eq!(flat(&doc, &[below, above]), [want], "{case}");
        }

        // The top square overlaps the bottom one alone, under a layer that doesn't print.
        let (mut doc, ids) = layers(&[0.0, 10.0, 45.0, -20.0]);
        for (_, id) in &ids {
            doc.node_mut(*id).unwrap().opacity = 0.5;
        }
        doc.node_mut(ids[3].1).unwrap().blend = BlendMode::Multiply;
        let NodeKind::Layer { printable, .. } = &mut doc.node_mut(ids[1].0).unwrap().kind else { panic!("a layer") };
        *printable = false;
        let ids: Vec<NodeId> = ids.into_iter().map(|(_, id)| id).collect();
        assert_eq!(flat(&doc, &ids), ids.iter().map(|id| vec![*id]).collect::<Vec<_>>(), "each square stays in its layer");

        // The third square overlaps the bottom one, but not the one between them.
        let (mut doc, ids) = layers(&[0.0, 30.0, -20.0, 100.0]);
        for (_, id) in &ids {
            doc.node_mut(*id).unwrap().opacity = 0.5;
        }
        let ids: Vec<NodeId> = ids.into_iter().map(|(_, id)| id).collect();
        doc.node_mut(ids[2]).unwrap().blend = BlendMode::Multiply;
        assert_eq!(flat(&doc, &ids), [ids[..3].to_vec(), vec![ids[3]]], "the art between them too, and no art elsewhere");
    }

    /// Overlapping blending layers that differ in Print from the one below stay apart, and those
    /// that print alike flatten together, looking at the bounds of few runs for each of them.
    #[test]
    fn placed_source_flattening_looks_at_few_runs_for_each_layer() {
        const LAYERS: usize = 64;
        for (alike, most) in [(false, LAYERS), (true, LAYERS * 16)] {
            let mut doc = Document::new(100.0, 100.0);
            let mut roots = vec![];
            for i in 0..LAYERS {
                let layer = if i == 0 { doc.default_layer().unwrap() } else { doc.add_layer(None) };
                let id = doc.alloc_id();
                let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
                doc.insert(Some(layer), 0, Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), look)).unwrap();
                let NodeKind::Layer { printable, .. } = &mut doc.node_mut(layer).unwrap().kind else { panic!("a layer") };
                *printable = alike || i % 2 == 0;
                roots.push(id);
            }
            let reaches = [Some(Rect::new(0.0, 0.0, 40.0, 40.0)); LAYERS];
            let all: Vec<usize> = (0..LAYERS).collect();
            RUN_BOUNDS_SEEN.with(|s| s.set(0));
            let split = split_placed_source_groups(&doc, &roots, &reaches, &[true; LAYERS], vec![all.clone()], &[]).unwrap();
            let seen = RUN_BOUNDS_SEEN.with(std::cell::Cell::take);
            let groups: Vec<Vec<usize>> = split.into_iter().map(|(group, _)| group).collect();
            assert_eq!(groups, if alike { vec![all] } else { all.into_iter().map(|i| vec![i]).collect() }, "alike: {alike}");
            assert!(seen <= most, "alike: {alike}: looked at bounds {seen} times");
        }
    }

    /// Where an object of an image meets one of its color that an opaque region is painted for,
    /// inside a pixel, the pixel holds that color and no paper: in an image over white, in one with
    /// Preserve Alpha and in the inks of a CMYK document, for a file without transparency and for
    /// print.
    #[test]
    fn an_image_holds_no_paper_on_the_edge_it_shares_with_a_region() {
        let (left, right) = (shapes::rectangle(Rect::new(0.0, 0.0, 50.3, 20.0)), shapes::rectangle(Rect::new(50.3, 0.0, 80.0, 20.0)));
        let opaque = FlattenOptions { no_transparency: Some(Default::default()), ..Default::default() };
        let alpha = FlattenOptions { preserve_alpha: true, ..Default::default() };
        let printed = FlattenOptions { ink_images: true, ..Default::default() };
        let modes = [("over white", false, FlattenOptions::default()), ("alpha", false, alpha), ("inks", true, opaque), ("printed", true, printed)];
        // Without and with a see-through object over both, whose coverage hides the edge.
        for ((what, cmyk, o), over) in modes.iter().flat_map(|mode| [(mode, false), (mode, true)]) {
            let cmyk = *cmyk;
            let mut d = Document::new(100.0, 20.0);
            d.color_mode = if cmyk { ColorMode::Cmyk } else { ColorMode::Rgb };
            let color = if cmyk { Color::cmyk(0.0, 0.0, 0.0, 1.0) } else { Color::rgb8(0, 60, 120) };
            let whole = shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 20.0));
            let art: Vec<Node> = [&left, &right]
                .into_iter()
                .chain(over.then_some(&whole))
                .map(|path| {
                    let mut n = Node::path(d.alloc_id(), path.clone(), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
                    n.opacity = 0.5;
                    n
                })
                .collect();
            let fill = RegionFill {
                paint: Paint::solid(Color::BLACK),
                alpha: 1.0,
                overprint: false,
                line: 0,
                wraps: false,
                changes: false,
                whole: false,
                mesh_inks: None,
            };
            let regions = vec![(right.clone(), fill)];
            // The pixels from x 48 to 51 in the middle row: the image reaches a pixel past its area.
            let row = |edges: Option<SharedEdges>| -> Vec<[u8; 4]> {
                let around = Around { clip: Some(left.clone()), edges, ..Default::default() };
                let r = render_raster(&d, &art, Rect::new(0.0, 0.0, 51.3, 20.0), 72.0, Some(around), o).unwrap();
                let pixels = match r.blob.cmyk() {
                    Some(inks) => inks.data,
                    None => image::load_from_memory_with_format(&r.blob.bytes, image::ImageFormat::Png).unwrap().to_rgba8().into_raw(),
                };
                let start = 10 * r.width as usize + 49;
                pixels.as_chunks::<4>().0[start..start + 3].to_vec()
            };
            let mended = row(SharedEdges::new(left.clone(), &regions));
            let differ = |a: [u8; 4], b: [u8; 4]| a.iter().zip(b).map(|(a, b)| a.abs_diff(b)).max().unwrap();
            assert_eq!(mended[0], mended[1], "{what}");
            assert!(differ(mended[2], mended[0]) <= 2, "{what}: {mended:?}");
            // Drawn from the art alone, the pixel both objects antialias differs.
            let drawn = row(None);
            assert_eq!(drawn[..2], mended[..2], "{what}");
            assert!(differ(drawn[2], drawn[0]) > 4, "{what}: {drawn:?}");
        }
    }

    /// 1,100 bars across and 1,100 down in one path, half a point apart: 4,840,000 pairs of their edges
    /// can cross, more than a boolean takes. A small square lies to the right of them.
    fn bars_too_complex_to_intersect() -> PathData {
        let bar = |i: u32| {
            let at = f64::from(i) * 0.5;
            let across = shapes::rectangle(Rect::new(0.0, at, 550.0, at + 0.25));
            across.subpaths.into_iter().chain(shapes::rectangle(Rect::new(at, 0.0, at + 0.25, 550.0)).subpaths)
        };
        let mut bars = PathData::new((0..1100).flat_map(bar).collect());
        bars.subpaths.extend(shapes::rectangle(Rect::new(740.0, 300.0, 750.0, 310.0)).subpaths);
        bars
    }

    /// The group of the objects `plain` in an RGB document, under which `stays` stays. `names` are the
    /// swatches with a spot ink.
    fn group_of<'a>(plain: &'a [&'a Node], stays: &'a Staying, names: &'a HashSet<String>) -> Art<'a> {
        Art {
            plain,
            stays,
            page_knockout: false,
            wraps_from: None,
            spots: None,
            cmyk: false,
            grid: Default::default(),
            clip_art: false,
            spot_swatches: names,
            overprints: None,
            type_block: false,
        }
    }

    /// See-through art whose regions can't be made becomes an image of its own box. Opaque art apart from
    /// it stays whole, and so does a gradient over it, which the image does not take in. The page under it
    /// keeps its outline around the box, and the image shows the rest of the page. A group that takes more
    /// work to divide than it may is one image.
    #[test]
    fn art_too_complex_for_regions_leaves_the_art_apart_from_it_whole() {
        let mut d = Document::new(1000.0, 600.0);
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let bars = bars_too_complex_to_intersect();
        let bounds = bars.bounds().unwrap();
        let opaque = [
            bounds.inflate(10.0, 10.0),
            Rect::new(800.0, 0.0, 850.0, 50.0),
            Rect::new(825.0, 25.0, 875.0, 75.0),
            Rect::new(100.0, 100.0, 200.0, 200.0),
        ];
        let [page, lower, upper, mut sign] = opaque.map(|r| Node::path(d.alloc_id(), shapes::rectangle(r), look.clone()));
        let gradient = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(Default::default())));
        sign.appearance = Appearance::basic(gradient, Paint::None, 0.0).into();
        let mut bars = Node::path(d.alloc_id(), bars, look);
        bars.opacity = 0.5;
        let (plain, names) = ([&page, &lower, &upper, &bars, &sign], HashSet::new());
        let stays = Staying { nodes: 0, objects: vec![], fills: vec![], others: None };
        for balance in [75.0, 100.0] {
            let o = FlattenOptions { balance, clip_complex_regions: false, ..Default::default() };
            let flat = flatten_group(group_of(&plain, &stays, &names), &o).unwrap();
            let whole: Vec<_> = flat.regions.iter().map(|(path, fill)| (path.bounds().map(|b| b.round()), path.subpaths.len(), fill.whole)).collect();
            // The page has a hole for the image.
            let outlines = [(opaque[0], 2), (opaque[1], 1), (opaque[2], 1), (opaque[3], 1)];
            assert_eq!(whole, outlines.map(|(r, count)| (Some(r), count, true)), "balance {balance}");
            let [area] = flat.areas.as_slice() else { panic!("balance {balance}: {} images", flat.areas.len()) };
            assert_eq!((area.rect, area.whole, area.gradients.len()), (bounds, true, 0), "balance {balance}");
            let whole = HashSet::from([&lower, &upper, &sign].map(std::ptr::from_ref));
            assert_eq!(flat.whole, whole, "balance {balance}: the objects that the image leaves out");

            let flat = group::flatten_group_within(group_of(&plain, &stays, &names), &o, 0).unwrap();
            let [area] = flat.areas.as_slice() else { panic!("balance {balance}: {} images", flat.areas.len()) };
            let holds = opaque.map(|r| area.rect.contains_rect(r));
            assert_eq!((flat.regions.len(), holds), (0, [true; 4]), "balance {balance}");
        }
    }

    /// The opaque path that surrounds a boxed image only contributes a replacement note inside it.
    #[test]
    fn a_boxed_image_notes_only_the_part_of_a_path_it_replaces() {
        let mut d = Document::new(1000.0, 600.0);
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let page = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 1000.0, 600.0)), look.clone());
        let mut bars = Node::path(d.alloc_id(), bars_too_complex_to_intersect(), look);
        bars.opacity = 0.5;
        let (plain, names) = ([&page, &bars], HashSet::new());
        let stays = Staying { nodes: 0, objects: vec![], fills: vec![], others: None };
        let o = FlattenOptions { clip_complex_regions: false, ..Default::default() };
        let flat = flatten_group(group_of(&plain, &stays, &names), &o).unwrap();
        let [area] = flat.areas.as_slice() else { panic!("{} images", flat.areas.len()) };
        assert!(area.whole);
        let changed = |page| shown_on(&area.replaced, Some(&[page]), MAX_PAGE_WORK);
        assert!(changed(Rect::new(10.0, 10.0, 20.0, 20.0)));
        assert!(!changed(Rect::new(800.0, 10.0, 900.0, 100.0)));
    }

    /// When the outline beside an image cannot be subtracted, the image loses its padding there.
    #[test]
    fn an_image_loses_its_padding_when_subtraction_is_refused() {
        let bars = bars_too_complex_to_intersect();
        let area = Area::of(Rect::new(750.0, 300.0, 760.0, 310.0), 72.0);
        let padded = area.rect.inflate(1.0, 1.0);
        let own = shapes::rectangle(padded);
        assert!(covers_part_of(&bars, FillRule::NonZero, padded));
        assert!(po::try_boolean(&own, FillRule::NonZero, &bars, FillRule::NonZero, po::BoolOp::Difference, po::DEFAULT_PRECISION).is_err());
        let mut raster = Raster {
            blob: ImageBlob::new("image/png", vec![]),
            width: 12,
            height: 12,
            xf: Affine::translate((padded.x0, padded.y0)),
            clip: Some(own),
            painted: None,
            mixed_spots: false,
        };

        raster.leave_out(&area, &[&bars]);

        assert_eq!(raster.clip, Some(area.outline()));
    }

    /// When the box of see-through art whose regions can't be made can't be cut out of the art under it
    /// either, one image shows all of the group.
    #[test]
    fn art_over_an_outline_too_complex_to_cut_is_in_one_image_with_it() {
        let mut d = Document::new(1000.0, 600.0);
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let bars = bars_too_complex_to_intersect();
        let all = [bars.bounds().unwrap(), Rect::new(800.0, 0.0, 850.0, 50.0)];
        let under = Node::path(d.alloc_id(), bars.clone(), look.clone());
        let beside = Node::path(d.alloc_id(), shapes::rectangle(all[1]), look.clone());
        let mut over = Node::path(d.alloc_id(), bars, look);
        over.opacity = 0.5;
        let (plain, names) = ([&under, &beside, &over], HashSet::new());
        let stays = Staying { nodes: 0, objects: vec![], fills: vec![], others: None };

        let flat = flatten_group(group_of(&plain, &stays, &names), &FlattenOptions::default()).unwrap();

        let [area] = flat.areas.as_slice() else { panic!("{} images", flat.areas.len()) };
        assert_eq!(all.map(|r| area.rect.contains_rect(r)), [true; 2], "{:?}", area.rect);
        assert_eq!((flat.regions.len(), flat.whole.len()), (0, 0), "the image leaves out no object");
    }

    /// Two images of a group are one when they would overlap in whole pixels at the resolution that lets
    /// both have no more pixels than one image can. Each of these has 64 million at 72 ppi.
    #[test]
    fn images_that_come_too_near_for_their_resolution_are_one() {
        for (gap, count) in [(5.0, 1), (20.0, 2)] {
            let mut d = Document::new(16_100.0, 8_000.0);
            let [left, right] = [0.0, 8_000.0 + gap].map(|x| {
                let bounds = shapes::rectangle(Rect::new(x, 0.0, x + 8_000.0, 8_000.0));
                let filled = |id, color| Node::path(id, bounds.clone(), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
                let mut art = filled(d.alloc_id(), Color::BLACK);
                art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(filled(d.alloc_id(), Color::gray(0.5)), true)));
                art
            });
            let (plain, names) = ([&left, &right], HashSet::new());
            let stays = Staying { nodes: 0, objects: vec![], fills: vec![], others: None };
            let flat = flatten_group(group_of(&plain, &stays, &names), &FlattenOptions::default()).unwrap();
            assert_eq!((flat.areas.len(), flat.regions.len()), (count, 0), "{gap} pt apart");
        }
    }

    /// Two masked paths that draw at line-art resolution stay in separate images across a wide gap.
    #[test]
    fn masked_images_use_line_art_resolution_when_joining() {
        let [left, right] = [(1, 0.0), (3, 140.0)].map(|(id, x)| {
            let path = shapes::rectangle(Rect::new(x, 0.0, x + 40.0, 40.0));
            let filled = |id, color| Node::path(NodeId(id), path.clone(), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
            let mut art = filled(id, Color::BLACK);
            art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(filled(id + 1, Color::gray(0.5)), true)));
            art
        });
        let (plain, names) = ([&left, &right], HashSet::new());
        let stays = Staying { nodes: 0, objects: vec![], fills: vec![], others: None };
        let o = FlattenOptions { line_art_ppi: 144.0, gradient_ppi: 1.0, ..Default::default() };

        let flat = flatten_group(group_of(&plain, &stays, &names), &o).unwrap();

        assert_eq!((flat.areas.len(), flat.regions.len()), (2, 0));
        assert_eq!(flat.areas.iter().map(|a| a.ppi).collect::<Vec<_>>(), [144.0; 2]);
    }

    /// Each separated copy of a masked Grid Repeat paints in its own flattened image.
    #[test]
    fn grid_repeat_copies_paint_in_images_away_from_the_source() {
        use vectorcraft_doc::{RepeatKind, RepeatSpec};

        let mut d = Document::new(200.0, 60.0);
        let bounds = Rect::new(10.0, 10.0, 50.0, 50.0);
        let filled = |id, color| Node::path(id, shapes::rectangle(bounds), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
        let mut tile = filled(d.alloc_id(), Color::BLACK);
        let mask = filled(d.alloc_id(), Color::gray(0.5));
        tile.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
        let mut spec = RepeatSpec::grid(vec![Arc::new(tile)], 100.0, 0.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("expected a grid") };
        (*rows, *cols) = (1, 2);
        let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
        let source = reach(&repeat).unwrap();
        let layer = d.layers[0].id;
        let id = d.insert(Some(layer), 0, repeat).unwrap();
        let o = FlattenOptions { preserve_alpha: true, line_art_ppi: 72.0, gradient_ppi: 72.0, ..Default::default() };

        let planned = plan(&d, &[id], &o, true, None).unwrap();

        let [flat] = planned.flat.as_slice() else { panic!("expected one flat group") };
        assert_eq!(flat.images.len(), 2);
        let mut at_source = 0;
        for image in &flat.images {
            at_source += usize::from(meet(source, image.area.rect));
            let raster = image.raster.as_ref().expect("each copy paints");
            let (.., pixels) = raster.blob.rgba().unwrap();
            let most = pixels.as_chunks::<4>().0.iter().map(|p| p[3]).max().unwrap_or(0);
            assert!(most > 0, "the copy at {:?} paints", image.area.rect);
        }
        assert_eq!(at_source, 1);
    }

    /// The names of the spot plates of `raster`.
    fn plate_names(raster: &Raster) -> BTreeSet<String> {
        raster.blob.spot_plates().into_iter().map(|(name, _)| name).collect()
    }

    /// An image has a plate for each spot ink in it, also when the images of its group have more spot inks
    /// together than one image can hold, and when one symbol instance has all of them.
    #[test]
    fn each_image_of_a_group_has_plates_for_its_own_spot_inks() {
        let mut d = Document::new(400.0, 100.0);
        d.color_mode = ColorMode::Cmyk;
        let black = Color::cmyk(0.0, 0.0, 0.0, 1.0);
        let mut art = vec![(Rect::new(0.0, 0.0, 400.0, 60.0), Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.1)), 1.0)];
        for i in 0..30_u32 {
            let (name, color) = (format!("Ink {i}"), Color::cmyk(0.0, 0.5, 0.5, 0.0));
            let start = if i < 15 { 10.0 } else { 150.0 };
            let x = start + 8.0 * f64::from(i);
            art.push((Rect::new(x, 10.0, x + 8.0, 40.0), spot_tint(&name, color, 1.0), 1.0));
            d.swatches.push(Swatch { name, paint: Paint::solid(color), global: true, spot: true });
        }
        art.extend([10.0, 270.0].map(|x| (Rect::new(x, 10.0, x + 120.0, 40.0), Paint::solid(black), 0.5)));
        let art: Vec<_> = art
            .into_iter()
            .map(|(bounds, paint, opacity)| {
                let mut n = Node::path(d.alloc_id(), shapes::rectangle(bounds), Appearance::basic(paint, Paint::None, 0.0));
                n.opacity = opacity;
                n
            })
            .collect();
        // At this balance, art in two regions becomes an image.
        let o = FlattenOptions { balance: 1.0, line_art_ppi: 72.0, ink_images: true, ..Default::default() };
        let inks = |range: std::ops::Range<u32>| range.map(|i| format!("Ink {i}")).collect::<BTreeSet<_>>();

        for kind in ["objects", "a group", "a symbol"] {
            let mut d = d.clone();
            let layer = d.layers[0].id;
            let group = Node::group(d.alloc_id(), art.iter().cloned().map(Arc::new).collect());
            let roots = match kind {
                "objects" => art.clone(),
                "a group" => vec![group],
                _ => {
                    d.symbols.push(Symbol { name: "Inks".into(), art: Arc::new(group), dynamic: false });
                    vec![Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Inks".into(), xf: Affine::IDENTITY })]
                }
            };
            let ids: Vec<_> = roots.into_iter().map(|n| d.insert(Some(layer), usize::MAX, n).unwrap()).collect();

            let planned = plan(&d, &ids, &o, true, None).unwrap();

            let rasters = planned.flat.iter().flat_map(|f| &f.images).filter_map(|image| image.raster.as_ref());
            let mut plates: Vec<BTreeSet<String>> = rasters.map(plate_names).collect();
            plates.sort();
            assert_eq!(plates, [inks(0..15), inks(15..30)], "{kind}");
        }
    }

    /// The rectangle `bounds` in `tint` of a new spot ink `name` of `d`.
    fn in_new_ink(d: &mut Document, name: &str, tint: f32, bounds: Rect) -> Arc<Node> {
        let color = Color::cmyk(0.0, 0.5, 0.5, 0.0);
        d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true });
        let look = Appearance::basic(spot_tint(name, color, tint), Paint::None, 0.0);
        Arc::new(Node::path(d.alloc_id(), shapes::rectangle(bounds), look))
    }

    /// An image of a part of an object with many spot inks has a plate for each ink that prints there, those
    /// under art that overprints among them. Inks beside its clipping path don't count. One where more
    /// print than it holds, or whose object has more than are looked for, has none and notes it. One where
    /// none prints has nothing to note.
    #[test]
    fn an_image_counts_only_the_spot_inks_that_print_in_it() {
        for (strips, all, covered, clipped, keeps) in [
            (0_u32, 30_u32, false, false, true),
            (1, 30, false, false, true),
            (28, 30, false, false, true),
            (28, 30, true, false, true),
            (28, 30, false, true, true),
            (29, 30, false, false, false),
            (29, 30, false, true, false),
            (1, 128, false, false, true),
            (1, 129, false, false, false),
        ] {
            let mut d = Document::new(8.0 * f64::from(all), 20.0);
            d.color_mode = ColorMode::Cmyk;
            let mut members = vec![];
            for i in 0..all {
                let x = 8.0 * f64::from(i);
                members.push(in_new_ink(&mut d, &format!("Ink {i}"), 1.0, Rect::new(x, 0.0, x + 8.0, 20.0)));
            }
            if covered {
                let look = Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Paint::None, 0.0);
                let mut over = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 240.0, 20.0)), look);
                over.appearance.fill_mut().unwrap().overprint = true;
                members.push(Arc::new(over));
            }
            let art = Node::group(d.alloc_id(), members);
            let o = FlattenOptions { ink_images: true, prints_overprints: true, ..Default::default() };
            // The image reaches a pixel of 1 pt past its area, up to 1 pt before the next strip.
            let shown = Rect::new(-10.0, 0.0, 8.0 * f64::from(strips) - 2.0, 20.0);
            let (area, around) = if clipped {
                let around = Around { clip: Some(shapes::rectangle(shown)), ..Default::default() };
                (Rect::new(-10.0, 0.0, 8.0 * f64::from(all), 20.0), Some(around))
            } else {
                (shown, None)
            };

            let raster = render_raster(&d, &[art], area, 72.0, around, &o).unwrap();

            let expected: BTreeSet<String> = if keeps { (0..strips).map(|i| format!("Ink {i}")).collect() } else { BTreeSet::new() };
            let case = format!("{strips} strips of {all}, covered: {covered}, clipped: {clipped}");
            assert_eq!((plate_names(&raster), raster.mixed_spots), (expected, !keeps), "{case}");
        }
    }

    /// An image without spot plates notes an ink that shows inside its clipping path, also when the first
    /// of more inks than an image holds lies only in the pixel around that path.
    #[test]
    fn an_image_without_plates_notes_the_inks_inside_its_clip() {
        let mut d = Document::new(240.0, 20.0);
        d.color_mode = ColorMode::Cmyk;
        let strips = (0..30_u32).map(|i| {
            let x = 8.0 * f64::from(i);
            in_new_ink(&mut d, &format!("Ink {i}"), 1.0, Rect::new(x, 0.0, x + 8.0, 20.0))
        });
        let strips = strips.collect();
        let art = [Node::group(d.alloc_id(), strips)];
        let o = FlattenOptions { ink_images: true, process_images: true, ..Default::default() };
        // The first strip ends at 8, and the last one at 240.
        for (from, to, notes) in [(8.5, 14.0, true), (242.0, 250.0, false)] {
            let area = Rect::new(from, 0.0, to, 20.0);
            let around = Around { clip: Some(shapes::rectangle(area)), ..Default::default() };
            let raster = render_raster(&d, &art, area, 72.0, Some(around), &o).unwrap();
            assert_eq!((plate_names(&raster), raster.mixed_spots), (BTreeSet::new(), notes), "from {from} to {to}");
        }
    }

    /// A faint mark as large as one pixel of a fine image has a plate there, also when the object has more
    /// spot inks beside the image than one image holds.
    #[test]
    fn a_fine_image_keeps_the_plate_of_a_faint_mark() {
        let mut d = Document::new(300.0, 20.0);
        d.color_mode = ColorMode::Cmyk;
        let mut members = vec![in_new_ink(&mut d, "Faint", 0.02, Rect::new(1.0, 1.0, 1.125, 1.125))];
        for i in 0..29_u32 {
            let x = 20.0 + 8.0 * f64::from(i);
            members.push(in_new_ink(&mut d, &format!("Ink {i}"), 1.0, Rect::new(x, 0.0, x + 8.0, 20.0)));
        }
        let art = Node::group(d.alloc_id(), members);
        let o = FlattenOptions { ink_images: true, ..Default::default() };

        // Eight pixels a point.
        let raster = render_raster(&d, &[art], Rect::new(0.0, 0.0, 2.0, 2.0), 576.0, None, &o).unwrap();

        assert_eq!((plate_names(&raster), raster.mixed_spots), (BTreeSet::from(["Faint".to_owned()]), false));
    }

    /// A symbol instance that the plan leaves as it is is drawn only in the images that it can paint in,
    /// alone and in a group.
    #[test]
    fn images_leave_out_a_symbol_instance_beside_them() {
        let mut d = Document::new(300.0, 100.0);
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), look);
        d.symbols.push(Symbol { name: "Square".into(), art: Arc::new(art), dynamic: false });
        let xf = Affine::translate((100.0, 0.0));
        let instance = Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf }));
        let group = Arc::new(Node::group(d.alloc_id(), vec![instance.clone()]));
        let symbols = d.symbol_boxes();
        for (case, root) in [("alone", instance), ("in a group", group)] {
            let drawn = DrawnNode::roots(vec![root.clone()], &[root], &HashSet::new(), &d, &symbols);
            let holds_instance = |x: f64| {
                let mut found = false;
                for n in drawn.iter().filter_map(|n| n.in_area(Rect::new(x, 0.0, x + 30.0, 40.0))) {
                    n.walk(&mut |n| found |= matches!(n.kind, NodeKind::SymbolInstance { .. }));
                }
                found
            };
            assert_eq!([0.0, 50.0, 100.0, 130.0, 160.0].map(holds_instance), [false, false, true, true, false], "{case}");
        }
    }

    /// Opaque objects that meet along a clipping path make regions, so the soft edge along it shows once.
    /// They also do when the image of see-through art whose regions can't be made covers part of one.
    #[test]
    fn art_that_meets_along_a_clipping_path_makes_regions_beside_complex_art() {
        let mut d = Document::new(1000.0, 600.0);
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut bars = Node::path(d.alloc_id(), bars_too_complex_to_intersect(), look.clone());
        bars.opacity = 0.5;
        // The bars end at 750.
        let pair = [Rect::new(700.0, 20.0, 950.0, 60.0), Rect::new(850.0, 40.0, 950.0, 80.0)];
        let pair = pair.map(|r| Arc::new(Node::path(d.alloc_id(), shapes::rectangle(r), look.clone())));
        let pair = Node::group(d.alloc_id(), pair.to_vec());
        let clipped = clip_group(&mut d, shapes::rectangle(Rect::new(650.0, 0.0, 900.0, 100.0)), FillRule::NonZero, pair);
        let (plain, names) = ([&clipped, &bars], HashSet::new());
        let stays = Staying { nodes: 0, objects: vec![], fills: vec![], others: None };
        let o = FlattenOptions { clip_complex_regions: false, ..Default::default() };

        let flat = flatten_group(group_of(&plain, &stays, &names), &o).unwrap();

        let mut rows: Vec<_> = flat.regions.iter().filter_map(|(path, fill)| Some((path.bounds()?.round(), fill.whole))).collect();
        rows.sort_by(|(a, _), (b, _)| a.y0.total_cmp(&b.y0));
        // The lower object, where both lie, and the rest of the upper one.
        let parts = [Rect::new(750.0, 20.0, 900.0, 60.0), Rect::new(850.0, 40.0, 900.0, 60.0), Rect::new(850.0, 60.0, 900.0, 80.0)];
        assert_eq!(rows, parts.map(|r| (r, false)));
        assert_eq!(flat.areas.len(), 1, "the image of the bars");
    }

    /// When the paths touching along a clip cannot make regions together, they stay whole and a
    /// separate see-through square still makes a region.
    #[test]
    fn retrying_without_shared_clip_edges_keeps_separate_regions() {
        let mut d = Document::new(1000.0, 600.0);
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let bars = |down| {
            let subpaths = (0..1100).flat_map(|i| {
                let at = f64::from(i) * 0.5;
                let rect = if down { Rect::new(at, 0.0, at + 0.25, 550.0) } else { Rect::new(0.0, at, 550.0, at + 0.25) };
                shapes::rectangle(rect).subpaths
            });
            PathData::new(subpaths.collect())
        };
        let pair = [false, true].map(|down| Arc::new(Node::path(d.alloc_id(), bars(down), look.clone())));
        let whole = HashSet::from(pair.each_ref().map(Arc::as_ptr));
        let group = Node::group(d.alloc_id(), pair.into());
        let clip = shapes::rectangle(Rect::new(0.0, 0.0, 549.9, 549.9));
        let clipped = clip_group(&mut d, clip, FillRule::NonZero, group);
        let square = Rect::new(800.0, 100.0, 850.0, 150.0);
        let mut veil = Node::path(d.alloc_id(), shapes::rectangle(square), look);
        veil.opacity = 0.5;
        let (plain, names) = ([&clipped, &veil], HashSet::new());
        let stays = Staying { nodes: 0, objects: vec![], fills: vec![], others: None };
        let o = FlattenOptions { preserve_alpha: true, clip_complex_regions: false, ..Default::default() };

        let flat = flatten_group(group_of(&plain, &stays, &names), &o).unwrap();

        assert_eq!(flat.whole.intersection(&whole).count(), 2, "both paths with bars stay whole");
        assert!(flat.areas.is_empty());
        let regions: Vec<_> = flat.regions.iter().filter(|(_, fill)| !fill.whole).filter_map(|(path, _)| path.bounds()).collect();
        assert_eq!(regions, [square]);
    }

    /// A coarse image elsewhere in the group does not extend a nearby fine image into the clipping paint.
    #[test]
    fn each_image_meets_clip_paint_at_its_own_resolution() {
        let mut d = Document::new(400.0, 200.0);
        let layer = d.layers[0].id;
        let paint = Rect::new(12.0, 0.0, 20.0, 10.0);
        let clip = Node::path(d.alloc_id(), shapes::rectangle(paint), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        d.insert(Some(layer), 0, clip).unwrap();
        d.node_mut(layer).unwrap().set_clips(true);
        let layer = CoveredClip { id: layer, shown: paint, drawn_above: false };
        let fine = Rect::new(0.0, 0.0, 10.0, 10.0);
        let coarse = Rect::new(200.0, 0.0, 300.0, 100.0);
        let image = |rect, ppi| FlatImage { area: Area::of(rect, ppi), raster: None };
        let mut flat = Flat {
            roots: vec![],
            place: layer.id,
            regions: vec![],
            images: vec![image(fine, 288.0), image(coarse, 18.0)],
            replaced: vec![],
            lines: None,
            outlines: vec![],
            covered: vec![],
            wrap: None,
            mixed_spots: vec![],
            by_alpha: false,
            shows_art_under: true,
        };
        let meets = |flat: &Flat| {
            let mut clips = EnclosingClips { outlines: ClipOutlines::default(), left: vectorcraft_doc::MAX_SYMBOL_NODES };
            clip_paint_meets_flat_art(&d, &layer, std::iter::once((flat, None)), &mut clips).unwrap()
        };
        assert!(!meets(&flat));
        flat.images[0].area.ppi = 36.0;
        assert!(meets(&flat));
    }

    /// A region that an opaque object partly covers stays under it, also when a clipping path that comes
    /// later reaches around both and shows its own art elsewhere.
    #[test]
    fn a_clipping_path_around_other_art_leaves_regions_in_their_place() {
        let mut d = Document::new(600.0, 400.0);
        let bounds = [
            Rect::new(0.0, 0.0, 400.0, 400.0),
            Rect::new(0.0, 0.0, 100.0, 100.0),
            Rect::new(50.0, 0.0, 150.0, 100.0),
            Rect::new(300.0, 300.0, 350.0, 350.0),
            Rect::new(500.0, 0.0, 550.0, 50.0),
        ];
        let mut filled = |r: Rect, color: Color, opacity: f32| {
            let mut n = Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
            n.opacity = opacity;
            n
        };
        let page = filled(bounds[0], Color::WHITE, 1.0);
        let veil = filled(bounds[1], Color::BLACK, 0.5);
        let card = filled(bounds[2], Color::BLACK, 1.0);
        let inside = filled(bounds[3], Color::BLACK, 0.5);
        let apart = filled(bounds[4], Color::BLACK, 1.0);
        let clipped = clip_group(&mut d, shapes::rectangle(bounds[0]), FillRule::NonZero, inside);
        let (plain, names) = ([&page, &veil, &card, &clipped, &apart], HashSet::new());
        let stays = Staying { nodes: 0, objects: vec![], fills: vec![], others: None };

        let flat = flatten_group(group_of(&plain, &stays, &names), &FlattenOptions::default()).unwrap();

        let order: Vec<_> = flat.regions.iter().map(|(path, _)| path.bounds().map(|b| b.round())).collect();
        assert_eq!(order, bounds.map(Some));
        assert_eq!(flat.whole, HashSet::from([&card, &apart].map(std::ptr::from_ref)), "the objects that stay whole");
    }

    /// A flattening that is canceled while the first of two images of a group is drawn draws no other one
    /// and makes no plan.
    #[test]
    fn a_flattening_canceled_at_its_first_image_makes_no_plan() {
        use vectorcraft_doc::OpacityMask;
        use vectorcraft_doc::cancel::{CancelToken, scope};
        let mut d = Document::new(200.0, 100.0);
        let mut filled =
            |r: Rect, color: Color| Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
        let band = filled(Rect::new(0.0, 0.0, 200.0, 50.0), Color::WHITE);
        let [left, right] = [10.0, 150.0].map(|x| {
            let r = Rect::new(x, 10.0, x + 20.0, 30.0);
            let (mut n, mask) = (filled(r, Color::BLACK), filled(r, Color::gray(0.5)));
            n.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
            n
        });
        let layer = d.layers[0].id;
        let ids = [band, left, right].map(|n| d.insert(Some(layer), usize::MAX, n).unwrap());
        for cancels in [false, true] {
            let token = CancelToken::new();
            if cancels {
                let token = token.clone();
                COVERAGE_HOOK.with(|hook| *hook.borrow_mut() = Some(Box::new(move || token.cancel())));
            }
            DRAWS.take();
            let made = scope(&token, None, || plan(&d, &ids, &FlattenOptions::default(), true, None));
            let drawn = DRAWS.take().into_iter().filter(|draw| *draw == "coverage").count();
            match made {
                Ok(plan) => {
                    let images: Vec<bool> = plan.flat.iter().flat_map(|f| &f.images).map(|image| image.raster.is_some()).collect();
                    assert_eq!((cancels, drawn, images), (false, 2, vec![true, true]));
                }
                Err(error) => {
                    assert_eq!((cancels, drawn), (true, 1), "{error}");
                    assert!(matches!(error, EngineError::Cancelled), "{error}");
                }
            }
        }
    }

    /// The fallback clip outlines all the art only when none of the art stays below the image.
    #[test]
    fn complex_art_clip_outlines_all_art_only_when_none_stays() {
        let mut d = Document::new(800.0, 600.0);
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let bars = bars_too_complex_to_intersect();
        let bounds = bars.bounds();
        let mut bars = Node::path(d.alloc_id(), bars, look.clone());
        bars.opacity = 0.5;
        let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(745.0, 300.0, 760.0, 310.0)), look);
        let o = FlattenOptions { balance: 100.0, ..Default::default() };
        let art = [&square, &bars];
        for (plain, nodes, outlines_art) in [(&art[1..], 0, true), (&art[..], 1, false)] {
            let stays = Staying { nodes, objects: vec![], fills: vec![], others: None };
            let names = HashSet::new();
            let flat = flatten_group(Art { clip_art: true, ..group_of(plain, &stays, &names) }, &o).unwrap();
            let [area] = flat.areas.as_slice() else { panic!("{nodes} staying nodes: {} images", flat.areas.len()) };
            assert_eq!(area.clip.as_ref().and_then(PathData::bounds), bounds, "{nodes} staying nodes");
            assert_eq!(area.outlines_art, outlines_art, "{nodes} staying nodes");
        }
    }

    /// Art too complex to intersect covers the parts of the region that its contours reach.
    #[test]
    fn art_too_complex_to_intersect_covers_what_its_contours_reach() {
        let bars = bars_too_complex_to_intersect();
        let page = Rect::new(0.0, 0.0, 600.0, 600.0);
        let between = Rect::new(600.0, 100.0, 700.0, 200.0);
        for (area, covered) in [(page, true), (Rect::new(10.0, 10.0, 30.0, 30.0), true), (between, false)] {
            assert_eq!(covers_part_of(&bars, FillRule::NonZero, area), covered, "{area:?}");
            assert_eq!(shows_on(&bars, Some(&[area])), covered, "{area:?}");
        }
        let art = ReplacedArt::filling(bars, FillRule::NonZero).unwrap();
        let region = |rect| ClipArea::new(shapes::rectangle(rect), FillRule::NonZero);
        let part = region(page).cut(vec![art.clone()]);
        assert!(shown_on(&part, Some(&[Rect::new(10.0, 10.0, 10.2, 10.2)]), usize::MAX));
        assert!(!shown_on(&part, Some(&[Rect::new(10.3, 10.3, 10.45, 10.45)]), usize::MAX));
        assert!(!shown_on(&part, Some(&[Rect::new(740.0, 300.0, 750.0, 310.0)]), usize::MAX));
        // Two small clipping contours, each in a gap between the bars, show nothing.
        let mut gaps = shapes::rectangle(Rect::new(10.3, 10.3, 10.45, 10.45));
        gaps.subpaths.extend(shapes::rectangle(Rect::new(20.3, 20.3, 20.45, 20.45)).subpaths);
        assert!(!shown_on(&ClipArea::new(gaps, FillRule::NonZero).cut(vec![art.clone()]), None, usize::MAX));
        assert!(!shown_on(&region(Rect::new(0.0, 560.0, 550.0, 600.0)).cut(vec![art]), None, usize::MAX));
    }

    /// Bars drawn twice cancel under the even-odd rule and cover nothing, which halving the rectangle
    /// tells part by part. A small square beside them covers a part of it.
    #[test]
    fn a_complex_path_covers_a_rectangle_by_what_its_halves_show() {
        let rule = FillRule::EvenOdd;
        let page = Rect::new(0.0, 0.0, 64.0, 64.0);
        let bar = |i: u32| {
            let at = f64::from(i) * 4.0;
            let bars = [Rect::new(0.0, at, 60.0, at + 1.0), Rect::new(at, 0.0, at + 1.0, 60.0)];
            [bars, bars].concat().into_iter().flat_map(|r| shapes::rectangle(r).subpaths)
        };
        let twice = PathData::new((0..15).flat_map(bar).collect());
        assert!(overlaps_within(&twice, 600).is_none());
        assert!(!covers_in_parts(twice.clone(), rule, page, (600, MAX_PARTS)));
        // Too few parts to look at all of it: the path counts.
        assert!(covers_in_parts(twice.clone(), rule, page, (600, 4)));
        for at in [Point::new(62.0, 62.0), Point::new(2.0, 2.0)] {
            let mut path = twice.clone();
            path.subpaths.extend(shapes::rectangle(Rect::from_center_size(at, (1.0, 1.0))).subpaths);
            assert!(covers_in_parts(path, rule, page, (600, MAX_PARTS)), "{at:?}");
        }
        // Halving leaves out none of the contours of a stack, which cancel. A second stack counts.
        let stack = |x: f64| (0..20).flat_map(move |_| shapes::rectangle(Rect::new(x, 8.0, x + 16.0, 56.0)).subpaths);
        assert!(overlaps_within(&PathData::new(stack(8.0).collect()), 600).is_none());
        assert!(!covers_in_parts(PathData::new(stack(8.0).collect()), rule, page, (600, MAX_PARTS)));
        assert!(covers_in_parts(PathData::new(stack(8.0).chain(stack(40.0)).collect()), rule, page, (600, MAX_PARTS)));
    }

    /// See-through gradient art too complex to divide becomes an image, and the flattening notes that a
    /// gradient went into one on the pages it reaches.
    #[test]
    fn an_image_of_gradient_art_too_complex_to_intersect_is_noted() {
        let mut d = Document::new(800.0, 600.0);
        let gradient = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(Default::default())));
        let mut bars = Node::path(d.alloc_id(), bars_too_complex_to_intersect(), Appearance::basic(gradient, Paint::None, 0.0));
        bars.opacity = 0.5;
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, bars).unwrap();
        let o = FlattenOptions { line_art_ppi: 72.0, gradient_ppi: 72.0, ..Default::default() };
        for (page, noted) in [(Rect::new(0.0, 0.0, 600.0, 600.0), true), (Rect::new(600.0, 100.0, 700.0, 200.0), false)] {
            let (flat, notes) = flatten_expanded_noting_in(&d, &o, &[page]).unwrap();
            assert!(flat.is_some(), "{page:?}");
            assert_eq!(notes.gradients, noted, "{page:?}");
        }
    }

    /// Art on two sides of a clipping path that is too complex to intersect with does not show in it, though
    /// the box around the art reaches over that path. Art on the path does.
    #[test]
    fn art_beside_a_clipping_path_too_complex_to_intersect_does_not_show() {
        let bars = bars_too_complex_to_intersect();
        let b = bars.bounds().unwrap();
        let beside = Rect::new(b.x1 + 10.0, b.y1 + 10.0, b.x1 + 50.0, b.y1 + 50.0);
        for (first, shows) in [(Rect::new(b.x0 - 50.0, b.y0 - 50.0, b.x0 - 10.0, b.y0 - 10.0), false), (b, true)] {
            let mut art = shapes::rectangle(first);
            art.subpaths.extend(shapes::rectangle(beside).subpaths);
            let page = ClippedPage::new(b.inflate(100.0, 100.0)).clipped_by(&art, FillRule::NonZero);
            assert_eq!(!page.clipped_by(&bars, FillRule::NonZero).is_empty(), shows, "{first:?}");
        }
    }

    /// A clipping path too complex to intersect with hides an island of the art that it does not reach,
    /// and a hole in the rest of the art stays open.
    #[test]
    fn a_complex_clip_tightens_shown_bounds_and_preserves_a_hole() {
        let bars = bars_too_complex_to_intersect();
        let ring = Rect::new(735.0, 295.0, 755.0, 315.0);
        let hole = Rect::new(742.0, 302.0, 748.0, 308.0);
        let island = Rect::new(600.0, 300.0, 610.0, 310.0);
        let mut art = shapes::rectangle(ring);
        art.subpaths.extend(shapes::rectangle(hole).subpaths);
        art.subpaths.extend(shapes::rectangle(island).subpaths);
        let clipped = ClippedPage::new(art.bounds().unwrap()).clipped_by(&art, FillRule::EvenOdd).clipped_by(&bars, FillRule::NonZero);
        let bounds = clipped.shown_bounds().unwrap();
        assert!(bounds.x0 > island.x1);
        assert!(bounds.x1 < ring.x1);
        let right_half = Rect::new(f64::midpoint(bounds.x0, bounds.x1), bounds.y0, bounds.x1, bounds.y1);
        assert_eq!(clipped.within(right_half).shown_bounds(), Some(right_half));
        assert!(!clipped.shows(hole));
    }

    /// A rectangular clip that reaches only the separate square tightens the bounds to that square.
    #[test]
    fn a_rectangular_clip_tightens_shown_bounds_of_complex_art() {
        let art = ReplacedArt::filling(bars_too_complex_to_intersect(), FillRule::NonZero).unwrap();
        let clip = ClipArea::new(shapes::rectangle(Rect::new(551.0, 0.0, 800.0, 550.0)), FillRule::NonZero);
        let shown = clip.cut(vec![art]);
        let bounds = shown[0].shown_bounds().unwrap();
        for (at, want) in [(bounds.x0, 740.0), (bounds.y0, 300.0), (bounds.x1, 750.0), (bounds.y1, 310.0)] {
            assert!((at - want).abs() <= 0.01, "{bounds:?}");
        }
    }

    /// The hole of a gradient ring beside bars too complex to intersect with holds no gradient, so a page
    /// in the hole gets no note. A page on the ring does.
    #[test]
    fn a_page_in_the_hole_of_complex_gradient_art_has_no_gradient_note() {
        let mut d = Document::new(800.0, 600.0);
        let gradient = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(Default::default())));
        let mut path = bars_too_complex_to_intersect();
        for rect in [Rect::new(600.0, 100.0, 700.0, 200.0), Rect::new(620.0, 120.0, 680.0, 180.0)] {
            path.subpaths.extend(shapes::rectangle(rect).subpaths);
        }
        let mut art = Node::path(d.alloc_id(), path, Appearance::basic(gradient, Paint::None, 0.0));
        art.opacity = 0.5;
        let NodeKind::Path { rule, .. } = &mut art.kind else { panic!("expected a path") };
        *rule = FillRule::EvenOdd;
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, art).unwrap();
        let plain = FlattenOptions { line_art_ppi: 72.0, gradient_ppi: 72.0, ..Default::default() };
        // Without transparency in the file, the opaque image is clipped to the outline of the art.
        let opaque = FlattenOptions { no_transparency: Some(Default::default()), clip_complex_regions: true, preserve_alpha: false, ..plain.clone() };
        assert!(opaque.clips_opaque_images());
        for (what, o) in [("plain", plain), ("opaque", opaque)] {
            for (page, noted) in [(Rect::new(630.0, 130.0, 670.0, 170.0), false), (Rect::new(602.0, 102.0, 618.0, 198.0), true)] {
                let (flat, notes) = flatten_expanded_noting_in(&d, &o, &[page]).unwrap();
                assert!(flat.is_some(), "{what}, {page:?}");
                assert_eq!(notes.gradients, noted, "{what}, {page:?}");
            }
        }
    }

    /// A file keeps a clipping layer whose stroked clipping path no flat art covers: the flat art goes
    /// under the layer and holds violet art of a layer above, clipped to a square away from the stroke.
    /// With that square over the stroke, the clipping layer flattens.
    #[test]
    fn a_file_keeps_a_clipping_layer_whose_paint_no_flat_art_covers() {
        use vectorcraft_doc::LayerColor;

        for (x, keeps) in [(150.0, true), (115.0, false)] {
            let mut d = Document::new(200.0, 200.0);
            let mut rect = |r: Rect, look: Appearance, opacity: f32| {
                let mut n = Node::path(d.alloc_id(), shapes::rectangle(r), look);
                n.opacity = opacity;
                n
            };
            let fill = |r, g, b| Appearance::basic(Paint::solid(Color::rgb8(r, g, b)), Paint::None, 0.0);
            let green = rect(Rect::new(100.0, 60.0, 160.0, 100.0), fill(0, 192, 0), 0.5);
            let stroke = Appearance::basic(Paint::None, Paint::solid(Color::rgb8(255, 0, 0)), 20.0);
            let mut path = rect(Rect::new(40.0, 40.0, 120.0, 120.0), stroke, 1.0);
            path.set_clipping_path(true);
            let blue = rect(Rect::new(0.0, 0.0, 60.0, 200.0), fill(0, 0, 255), 1.0);
            let mut square = rect(Rect::new(x, 60.0, 190.0, 100.0), Appearance::default(), 1.0);
            square.set_clipping_path(true);
            let violet = rect(Rect::new(0.0, 0.0, 200.0, 200.0), fill(128, 0, 255), 0.5);
            let mut layers = vec![];
            for children in [vec![green], vec![path, blue], vec![square, violet]] {
                let mut layer = Node::layer(d.alloc_id(), "Layer", LayerColor::Preset(1));
                *layer.children_mut().unwrap() = children.into_iter().map(Arc::new).collect();
                layers.push(layer);
            }
            layers[1..].iter_mut().for_each(|l| l.set_clips(true));
            let (id, members) = (layers[1].id, layers[1].children().cloned());
            d.layers = layers.into_iter().map(Arc::new).collect();
            for no_transparency in [None, Some(Default::default())] {
                let what = format!("{x}, no transparency {}", no_transparency.is_some());
                let o = FlattenOptions { no_transparency, ..Default::default() };
                let (flat, _) = flatten_expanded_noting_in(&d, &o, &[Rect::new(0.0, 0.0, 200.0, 200.0)]).unwrap();
                let flat = flat.unwrap();
                let layer = flat.node(id).unwrap();
                assert_eq!(layer.clips(), keeps, "{what}");
                assert_eq!(layer.children().cloned() == members, keeps, "{what}");
            }
        }
    }

    /// Printing keeps a see-through image over bare paper and the art over it without a plan of the page.
    /// It plans the page when an image lies over other art, holds its own pixels, has or shows an
    /// unchecked key, or has a live clipping path. It also plans when the pair budget runs out, a stroke
    /// has a brush, or a plate has an overprint. The image over other art flattens.
    #[test]
    fn see_through_images_over_bare_paper_print_without_a_plan() {
        use crate::options::OverWhite;

        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        let png = |alpha| {
            let mut bytes = std::io::Cursor::new(vec![]);
            image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 0, alpha])).write_to(&mut bytes, image::ImageFormat::Png).unwrap();
            ImageBlob::png(bytes.into_inner())
        };
        // `second` is the key of another image beside the square, drawn in a way that needs a plan.
        for (what, image_on_top, second, squares, brush, plate, overprint, plans, flattens) in [
            ("under the square", false, None, 1, None, false, false, 0, Some(false)),
            ("on a plate", false, None, 1, None, true, false, 0, Some(false)),
            ("over the square", true, None, 1, None, false, false, 1, Some(true)),
            ("with a brush", false, None, 1, Some("Pen".to_owned()), false, false, 1, Some(false)),
            ("with an overprint on a plate", false, None, 1, None, true, true, 1, None),
            ("with its own pixels", false, Some("opaque"), 1, None, false, false, 1, None),
            ("with an unchecked image", false, Some("late"), 1, None, false, false, 1, Some(false)),
            ("with an unchecked color mask", false, Some("masked"), 1, None, false, false, 1, None),
            ("in a live clipping path", false, Some("soft"), 1, None, false, false, 1, None),
            ("over the pair budget", false, None, PAPER_CHECKS, None, false, false, 1, Some(false)),
        ] {
            let mut d = Document::new(100.0, 100.0);
            for (key, alpha) in [("soft", 128), ("opaque", 255), ("masked", 255)] {
                d.images.insert(key.into(), png(alpha));
            }
            let (link, placement, pixels) = (None, Default::default(), None);
            let image = ImageObject { key: "soft".into(), width: 2, height: 2, xf: Affine::scale(20.0), link, placement, pixels };
            let mut look = Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0);
            let stroke = look.stroke_mut().unwrap();
            (stroke.brush, stroke.overprint) = (brush, overprint);
            let layer = d.layers[0].id;
            for i in 0..squares {
                let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), look.clone());
                d.insert(Some(layer), i, square).unwrap();
            }
            let soft = Node::new(d.alloc_id(), NodeKind::Image(Box::new(image.clone())));
            d.insert(Some(layer), usize::from(image_on_top), soft).unwrap();
            let o = FlattenOptions { over_white: Some(OverWhite::of(&d, false).unwrap()), plate, ..Default::default() };
            d.images.insert("late".into(), png(128));
            if let Some(key) = second {
                let pixels = (key == "opaque").then(|| Arc::new(png(128)));
                let second = ImageObject { key: key.into(), xf: Affine::translate((45.0, 0.0)) * image.xf, pixels, ..image };
                let mut second = Node::new(d.alloc_id(), NodeKind::Image(Box::new(second)));
                if key == "masked" {
                    let mask = json!({"key": "late", "from": key});
                    second.extras_mut().color_mask = Some(Box::new(serde_json::from_value(mask).unwrap()));
                }
                if key == "soft" {
                    let clip = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Any".into(), xf: Affine::IDENTITY });
                    let children = vec![Arc::new(clip), Arc::new(second)];
                    second = Node::new(d.alloc_id(), NodeKind::Group { children, clip: true });
                }
                d.insert(Some(layer), 0, second).unwrap();
            }
            let before = PLANS.with(std::cell::Cell::get);

            let (flat, notes) = flatten_expanded_noting_in(&d, &o, &[page]).unwrap();

            assert_eq!(PLANS.with(std::cell::Cell::get) - before, plans, "{what}");
            if let Some(flattens) = flattens {
                assert_eq!((flat.is_some(), notes.flattened), (flattens, flattens), "{what}");
            }
        }
    }

    /// The outline of the painted pixels clips an image whose art has more contours than its clip can
    /// have. It leaves the gap in the art open. The outline of the art clips an image with fewer, and a
    /// clip that does not outline all the art stays.
    #[test]
    fn an_image_of_art_with_many_contours_is_clipped_to_its_pixels() {
        let row = |y: u32, columns: u32| {
            (0..columns).flat_map(move |x| {
                let (x, y) = (f64::from(x), f64::from(y));
                shapes::rectangle(Rect::new(x, y, x + 1.0, y + 1.0)).subpaths
            })
        };
        for (columns, outlines_art, by_pixels) in [(10, true, false), (60, true, true), (60, false, false)] {
            // Two blocks of squares with 10 pt between them.
            let squares = (0..50).filter(|y| !(20..30).contains(y)).flat_map(|y| row(y, columns));
            let path = PathData::new(squares.collect());
            assert_eq!(path.subpaths.len() > MAX_GROWN_CONTOURS, columns == 60);
            let mut d = Document::new(100.0, 100.0);
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let art = Node::path(d.alloc_id(), path.clone(), look);
            let rect = path.bounds().unwrap();
            let around = Around { clip: Some(path), outlines_art, ..Default::default() };

            let r = render_raster(&d, &[art], rect, 72.0, Some(around), &FlattenOptions::default()).unwrap();

            assert_eq!((r.clip.is_none(), r.painted.is_some()), (by_pixels, by_pixels), "{columns} columns");
            let outline = r.clip.or(r.painted).unwrap().to_bezpath();
            let clips_in = |y: f64| craft_geom::Shape::winding(&outline, Point::new(5.5, y)) != 0;
            assert_eq!([10.5, 25.5, 40.5].map(clips_in), [true, false, true], "{columns} columns");
        }
    }

    /// The vector clip stays when its triangles have fewer anchors than their stair-stepped pixels.
    #[test]
    fn a_dense_clip_stays_when_the_pixel_outline_has_more_corners() {
        let triangles = (0..46).flat_map(|y| {
            (0..46).map(move |x| {
                let (x, y) = (f64::from(x) * 10.0, f64::from(y) * 10.0);
                let points = [Point::new(x, y), Point::new(x + 6.0, y), Point::new(x, y + 6.0)];
                craft_geom::SubPath::polyline(&points, true)
            })
        });
        let path = PathData::new(triangles.take(MAX_GROWN_CONTOURS + 1).collect());
        let rect = path.bounds().unwrap();
        let mut d = Document::new(rect.width(), rect.height());
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let art = Node::path(d.alloc_id(), path.clone(), look);
        let around = Around { clip: Some(path), outlines_art: true, ..Default::default() };

        let r = render_raster(&d, &[art], rect, 72.0, Some(around), &FlattenOptions::default()).unwrap();

        assert!(r.painted.is_none());
        let clip = r.clip.unwrap().to_bezpath();
        let clips_in = |x: f64, y: f64| craft_geom::Shape::winding(&clip, Point::new(x, y)) != 0;
        assert_eq!([clips_in(1.0, 1.0), clips_in(8.5, 8.5)], [true, false], "in a triangle and between four");
    }

    /// The bars across and down run in opposite directions, which cancel out in each pixel. The art then
    /// paints no pixel, and its image keeps the clip.
    #[test]
    fn a_dense_clip_stays_when_the_art_paints_no_pixel() {
        let bars = (0..1100).flat_map(|i| {
            let at = f64::from(i) * 0.5;
            let mut down = shapes::rectangle(Rect::new(at, 0.0, at + 0.25, 550.0));
            down.reverse();
            shapes::rectangle(Rect::new(0.0, at, 550.0, at + 0.25)).subpaths.into_iter().chain(down.subpaths)
        });
        let path = PathData::new(bars.collect());
        assert!(path.subpaths.len() > MAX_GROWN_CONTOURS);
        let rect = path.bounds().unwrap();
        let mut d = Document::new(rect.width(), rect.height());
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let art = Node::path(d.alloc_id(), path.clone(), look);
        let around = Around { clip: Some(path), outlines_art: true, ..Default::default() };

        let r = render_raster(&d, &[art], rect, 72.0, Some(around), &FlattenOptions::default()).unwrap();

        assert_eq!((r.painted.is_none(), r.clip.is_some()), (true, true));
    }

    /// Two plates that take the name of one swatch become one plate with the ink of both.
    #[test]
    fn plates_of_one_ink_add_up_to_one_plate() {
        let plate = |name: &str, data: &[u8]| InkPlate { name: name.into(), cmyk: [0.0, 1.0, 0.0, 0.0], data: data.to_vec() };
        let mut plates: Vec<InkPlate> = PROCESS_PLATES.iter().map(|ink| plate(ink, &[0, 0])).collect();
        plates.extend([plate("first", &[100, 200]), plate("second", &[80, 100])]);
        let blob = ImageBlob::separated_tiff(&Separated::new(2, 1, plates).unwrap(), None, &[]).unwrap();
        let mut raster = Raster { blob, width: 2, height: 1, xf: Affine::IDENTITY, clip: None, painted: None, mixed_spots: false };
        raster.rename_spots(|_| Some(Some("Gold".into()))).unwrap();
        let image = raster.blob.separated().unwrap();
        assert_eq!(image.spots().map(|p| (p.name.as_str(), p.data.as_slice())).collect::<Vec<_>>(), [("Gold", &[180u8, 255][..])]);
        assert!(!raster.mixed_spots);
    }

    /// A line in a spot ink that is much thinner than a pixel is found, so the warning on it is given.
    #[test]
    fn a_hairline_in_a_spot_ink_prints_that_ink() {
        let mut d = Document::new(40.0, 20.0);
        let color = Color::cmyk(0.0, 1.0, 0.0, 0.0);
        d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(color), global: true, spot: true });
        let look = Appearance::basic(spot_tint("Gold", color, 1.0), Paint::None, 0.0);
        let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.2, 5.0, 10.4, 15.0)), look);
        let spots = FlattenedSpots::of(&d, &art, &BTreeSet::new());
        // The clip can hold it, start in its pixel, end beside it, share an edge inside a pixel with
        // it, or be as thin.
        let clips = [
            (None, true),
            (Some(Rect::new(2.0, 2.0, 30.0, 18.0)), true),
            (Some(Rect::new(10.1, 2.0, 30.0, 18.0)), true),
            (Some(Rect::new(20.0, 2.0, 30.0, 18.0)), false),
            (Some(Rect::new(10.4, 2.0, 30.0, 18.0)), false),
            (Some(Rect::new(10.2, 5.0, 10.4, 15.0)), true),
        ];
        for (clip, prints) in clips {
            let path = clip.map(shapes::rectangle);
            assert_eq!(prints_spots(&d, &art, &spots, Rect::new(0.0, 0.0, 40.0, 20.0), path.as_ref(), 1.0).unwrap(), prints, "{clip:?}");
        }
    }

    /// An image notes the Registration that a plate goes without, as placed files define its ink
    /// differently, only where that Registration shows.
    #[test]
    fn an_image_misses_only_registration_that_shows() {
        let look = |paint| Appearance::basic(paint, Paint::None, 0.0);
        for (mode, right, missed) in
            [(ColorMode::Cmyk, 35.0, false), (ColorMode::Cmyk, 20.0, true), (ColorMode::Rgb, 35.0, false), (ColorMode::Rgb, 20.0, true)]
        {
            let mut d = Document::new(40.0, 20.0);
            d.color_mode = mode;
            let marks = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 5.0, 30.0, 15.0)), look(Paint::registration()));
            let cover = shapes::rectangle(Rect::new(5.0, 2.0, right, 18.0));
            let cover = Node::path(d.alloc_id(), cover, look(Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0))));
            let spot_plates = spots::SpotPlates { inks: vec![], conflict: true };
            let o = FlattenOptions { ink_images: true, unprinted_plates: Some(Default::default()), spot_plates, ..Default::default() };
            let raster = render_raster(&d, &[marks, cover], Rect::new(0.0, 0.0, 40.0, 20.0), 72.0, None, &o).unwrap();
            assert_eq!(raster.mixed_spots, missed, "{mode:?}, covered up to {right}");
        }
    }

    /// The image that a CMYK document prints with is opaque, in the inks of its art,
    /// and clipped to the pixels the art covers: without anti-aliasing, those it covers at least half
    /// of, at the art's whole color. In an RGB document, and with Preserve Alpha, it is a PNG with
    /// the art's transparency.
    #[test]
    fn an_image_for_print_holds_the_inks_of_the_pixels_its_art_covers() {
        let raster = |mode: ColorMode, anti_alias: bool, preserve_alpha: bool| {
            let mut d = Document::new(40.0, 20.0);
            d.color_mode = mode;
            let look = Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Paint::None, 0.0);
            // It covers 0.7 of the pixels at x 10 and 0.3 of those at x 30.
            let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.3, 5.0, 30.3, 15.0)), look);
            let o = FlattenOptions { ink_images: true, anti_alias, preserve_alpha, ..Default::default() };
            render_raster(&d, &[art], Rect::new(0.0, 0.0, 40.0, 20.0), 72.0, None, &o).unwrap()
        };
        for (anti_alias, right, edge) in [(true, 31.0, 179u8), (false, 30.0, 255)] {
            let r = raster(ColorMode::Cmyk, anti_alias, false);
            assert_eq!(r.painted.as_ref().and_then(PathData::bounds), Some(Rect::new(10.0, 5.0, right, 15.0)), "anti-alias {anti_alias}");
            let inks = r.blob.cmyk().unwrap();
            // The image reaches a pixel past its area.
            let at = |x: u32| inks.data.as_chunks::<4>().0[(11 * inks.width + x + 1) as usize];
            assert_eq!((at(5), at(20), at(35)), ([0; 4], [0, 0, 0, 255], [0; 4]), "anti-alias {anti_alias}");
            assert!(at(10)[..3] == [0; 3] && at(10)[3].abs_diff(edge) <= 2, "anti-alias {anti_alias}: {:?}", at(10));
        }
        for (mode, preserve_alpha) in [(ColorMode::Rgb, false), (ColorMode::Cmyk, true)] {
            let r = raster(mode, true, preserve_alpha);
            assert!(r.painted.is_none() && r.blob.mime == "image/png" && r.blob.has_transparency(), "{mode:?}, alpha {preserve_alpha}");
        }
    }

    /// The art of an image for print is drawn once after its coverage: as ink amounts when the pixels it
    /// covers have an outline to clip to. 160,000 separate squares have too many corners for one, so
    /// their image is drawn in screen colors, with the coverage that was drawn for the outline.
    #[test]
    fn the_inks_of_art_with_too_many_corners_to_clip_to_are_not_drawn() {
        for (rows, second) in [(10u32, "inks"), (400, "colors")] {
            let mut d = Document::new(800.0, 800.0);
            d.color_mode = ColorMode::Cmyk;
            let square = |i: u32| Rect::from_origin_size((f64::from(i % rows) * 2.0, f64::from(i / rows) * 2.0), (1.0, 1.0));
            let squares = PathData::new((0..rows * rows).flat_map(|i| shapes::rectangle(square(i)).subpaths).collect());
            let look = Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Paint::None, 0.0);
            let art = Node::path(d.alloc_id(), squares, look);
            let o = FlattenOptions { ink_images: true, ..Default::default() };
            DRAWS.take();
            let r = render_raster(&d, &[art], Rect::new(0.0, 0.0, 800.0, 800.0), 72.0, None, &o).unwrap();
            assert_eq!(DRAWS.take(), ["coverage", second], "{rows} rows");
            assert_eq!((r.blob.is_cmyk(), r.painted.is_some()), (second == "inks", second == "inks"), "{rows} rows");
            if second == "colors" {
                let (width, _, pixels) = r.blob.rgba().unwrap();
                // The image reaches a pixel past its area.
                let alpha = |x: u32| pixels[((width + x + 1) * 4 + 3) as usize];
                assert_eq!((alpha(0), alpha(1), alpha(2)), (255, 0, 255), "a square, a gap and a square");
            }
        }
    }

    /// A PDF export keeps an image that see-through art covers a small part of, in a clip group too, and
    /// draws only that part again. It looks the same. An image that is mostly covered, one that the art
    /// reaches past the edge or the clipping path of, one with opacity and one for other output become
    /// part of the flat art.
    #[test]
    fn an_export_keeps_the_image_beside_the_see_through_art() {
        const PAGE: Rect = Rect::new(0.0, 0.0, 100.0, 100.0);
        let small = Rect::new(20.0, 60.0, 70.0, 80.0);
        let most = Rect::new(5.0, 5.0, 95.0, 95.0);
        let near = Rect::new(20.0, 60.0, 95.0, 80.0);
        // `ppi`: the resolution of a file that keeps images.
        for (what, over, opacity, clip, ppi, kept) in [
            ("an image", small, 1.0, None, Some(72.0), true),
            ("a clipped image", small, 1.0, Some(PAGE), Some(72.0), true),
            ("a mostly covered image", most, 1.0, None, Some(72.0), false),
            ("an image with art past its edge", Rect::new(70.0, 60.0, 110.0, 80.0), 1.0, None, Some(72.0), false),
            ("an image with art past its clipping path", small, 1.0, Some(Rect::new(0.0, 0.0, 60.0, 100.0)), Some(72.0), false),
            ("an image with large pixels over it that reach past its edge", near, 1.0, None, Some(18.0), false),
            ("a see-through image", small, 0.5, None, Some(72.0), false),
            ("an image for other output", small, 1.0, None, None, false),
        ] {
            for balance in [0.0, FlattenOptions::default().balance] {
                let mut d = Document::new(100.0, 100.0);
                let pixels = image::RgbaImage::from_fn(10, 10, |x, y| image::Rgba([20 * x as u8, 20 * y as u8, 90, 255]));
                let mut png = std::io::Cursor::new(vec![]);
                pixels.write_to(&mut png, image::ImageFormat::Png).unwrap();
                d.images.insert("photo".into(), ImageBlob::png(png.into_inner()));
                let photo = ImageObject {
                    key: "photo".into(),
                    width: 10,
                    height: 10,
                    xf: Affine::scale(10.0),
                    link: None,
                    placement: Default::default(),
                    pixels: None,
                };
                let mut photo = Node::new(d.alloc_id(), NodeKind::Image(Box::new(photo)));
                photo.opacity = opacity;
                if let Some(clip) = clip {
                    photo = clip_group(&mut d, shapes::rectangle(clip), FillRule::NonZero, photo);
                }
                let look = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
                let mut panel = Node::path(d.alloc_id(), shapes::rectangle(over), look);
                panel.opacity = 0.5;
                let layer = d.layers[0].id;
                let ids = [photo, panel].map(|n| d.insert(Some(layer), usize::MAX, n).unwrap());
                let (keeps_images, ppi) = (ppi.is_some(), ppi.unwrap_or(72.0));
                let o = FlattenOptions { balance, keeps_images, line_art_ppi: ppi, gradient_ppi: ppi, ..Default::default() };

                let planned = plan(&d, &ids, &o, true, None).unwrap();

                let what = format!("{what}, balance {balance}");
                assert_eq!(planned.kept.contains(&ids[0]), kept, "{what}");
                let [flat] = planned.flat.as_slice() else { panic!("{what}: {} flat groups", planned.flat.len()) };
                assert_eq!(flat.roots.contains(&ids[0]), !kept, "{what}");
                if !kept {
                    continue;
                }
                let [FlatImage { raster: Some(raster), .. }] = flat.images.as_slice() else { panic!("{what}: {} images", flat.images.len()) };
                let size = (f64::from(raster.width), f64::from(raster.height));
                assert!((50.0..=54.0).contains(&size.0) && (20.0..=24.0).contains(&size.1), "{what}: {size:?} pixels");
                assert!(flat.regions.is_empty(), "{what}: nothing is drawn beside the panel");
                let shown = flatten_document(&d, &o).unwrap().unwrap();
                let mut renderer = vectorcraft_render::Renderer::new();
                let (before, after) = (renderer.render_region(&d, PAGE, 1.0, false), renderer.render_region(&shown, PAGE, 1.0, false));
                for (x, y) in [(3, 3), (45, 70), (22, 62), (68, 78), (45, 55), (85, 70)] {
                    let (a, b) = (before.pixel(x, y), after.pixel(x, y));
                    assert!(a.iter().zip(&b).all(|(a, b)| a.abs_diff(*b) <= 2), "{what} at {x}, {y}: {a:?} became {b:?}");
                }
            }
        }
    }

    #[test]
    fn an_export_flattens_a_downsampled_image_when_the_flat_art_stays_sharper() {
        let mut d = Document::new(100.0, 100.0);
        let pixels = image::RgbaImage::from_pixel(400, 100, image::Rgba([200, 40, 90, 255]));
        let mut png = std::io::Cursor::new(vec![]);
        pixels.write_to(&mut png, image::ImageFormat::Png).unwrap();
        d.images.insert("photo".into(), ImageBlob::png(png.into_inner()));
        // The rotated image has 288 ppi along its first axis and 72 ppi along its second.
        let photo = ImageObject {
            key: "photo".into(),
            width: 400,
            height: 100,
            xf: Affine::new([0.0, 0.25, -1.0, 0.0, 100.0, 0.0]),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let photo = Node::new(d.alloc_id(), NodeKind::Image(Box::new(photo)));
        let look = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
        let mut panel = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 60.0, 70.0, 80.0)), look);
        panel.opacity = 0.5;
        let layer = d.layers[0].id;
        let ids = [photo, panel].map(|n| d.insert(Some(layer), usize::MAX, n).unwrap());

        for (above, line_art_ppi, gradient_ppi, kept) in
            [(288.0, 144.0, 144.0, true), (200.0, 144.0, 72.0, false), (200.0, 72.0, 144.0, true), (120.0, 144.0, 144.0, true)]
        {
            let o = FlattenOptions { keeps_images: true, line_art_ppi, gradient_ppi, downsamples_images: Some((72.0, above)), ..Default::default() };
            let planned = plan(&d, &ids, &o, true, None).unwrap();
            let [flat] = planned.flat.as_slice() else { panic!("{} flat groups", planned.flat.len()) };
            assert_eq!(planned.kept.contains(&ids[0]), kept, "above {above} ppi, line art {line_art_ppi} ppi, gradients {gradient_ppi} ppi");
            assert_eq!(flat.roots.contains(&ids[0]), !kept, "above {above} ppi, line art {line_art_ppi} ppi, gradients {gradient_ppi} ppi");
        }
    }

    #[test]
    fn a_rotated_photo_stays_when_its_covered_area_has_color() {
        let xf = Affine::translate((100.0, 100.0)) * Affine::rotate(std::f64::consts::FRAC_PI_4) * Affine::translate((-64.0, -64.0));
        for colored_inside in [false, true] {
            let mut d = Document::new(200.0, 200.0);
            let pixels = image::RgbaImage::from_fn(128, 128, |x, y| {
                let p = xf * Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
                let in_band = (91.0..=109.0).contains(&p.y);
                image::Rgba(if in_band == colored_inside { [200, 40, 90, 255] } else { [90, 90, 90, 255] })
            });
            let mut png = std::io::Cursor::new(vec![]);
            pixels.write_to(&mut png, image::ImageFormat::Png).unwrap();
            d.images.insert("photo".into(), ImageBlob::png(png.into_inner()));
            let photo = ImageObject { key: "photo".into(), width: 128, height: 128, xf, link: None, placement: Default::default(), pixels: None };
            let photo = Node::new(d.alloc_id(), NodeKind::Image(Box::new(photo)));
            let look = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
            let mut panel = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(65.0, 95.0, 135.0, 105.0)), look);
            panel.opacity = 0.5;
            let layer = d.layers[0].id;
            let ids = [photo, panel].map(|n| d.insert(Some(layer), usize::MAX, n).unwrap());
            let o = FlattenOptions { keeps_images: true, line_art_ppi: 72.0, gradient_ppi: 72.0, ..Default::default() };

            let planned = plan(&d, &ids, &o, true, None).unwrap();

            assert_eq!(planned.kept.contains(&ids[0]), colored_inside);
        }
    }

    /// Dots outside the clipping path around them do not cut the art under them into regions.
    #[test]
    fn clipped_away_art_does_not_cut_the_art_under_it() {
        let mut d = Document::new(100.0, 100.0);
        let fill = |color| Appearance::basic(Paint::solid(color), Paint::None, 0.0);
        let back = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), fill(Color::BLACK));
        let dots = (0..25).map(|i| {
            let (x, y) = (20.0 * f64::from(i % 5) + 5.0, 20.0 * f64::from(i / 5) + 5.0);
            let mut dot = Node::path(d.alloc_id(), shapes::ellipse(Rect::new(x, y, x + 10.0, y + 10.0)), fill(Color::WHITE));
            dot.opacity = 0.5;
            Arc::new(dot)
        });
        let dots = dots.collect();
        let dots = Node::group(d.alloc_id(), dots);
        // One dot shows.
        let dots = clip_group(&mut d, shapes::rectangle(Rect::new(0.0, 0.0, 18.0, 18.0)), FillRule::NonZero, dots);
        let layer = d.layers[0].id;
        let ids = [back, dots].map(|n| d.insert(Some(layer), usize::MAX, n).unwrap());

        let planned = plan(&d, &ids, &FlattenOptions::default(), true, None).unwrap();

        let [flat] = planned.flat.as_slice() else { panic!("{} flat groups", planned.flat.len()) };
        let subpaths: usize = flat.regions.iter().map(|(path, _)| path.subpaths.len()).sum();
        // The background outside the clipping path and inside it, and the dot that shows.
        assert_eq!((flat.regions.len(), flat.images.len()), (3, 0));
        assert_eq!(subpaths, 4, "the hole around the dot is an outline too");
    }

    #[test]
    fn an_image_stays_sharper_between_the_two_resolutions() {
        let sharper = [60.0, 72.0, 300.0, 450.0, 1200.0].map(|ppi| stays_sharper(ppi, (72.0, 450.0)));
        assert_eq!(sharper, [false, false, true, true, false]);
    }

    /// An area is colored when at least half its samples have color.
    #[test]
    fn an_area_of_an_image_is_colored_by_the_cells_it_meets() {
        // The left half has a color.
        let cells: Vec<bool> = (0..COLOR_STRIDE * COLOR_STRIDE).map(|i| i % COLOR_STRIDE < COLOR_STRIDE / 2).collect();
        let colored = |x0: f64, x1: f64| mostly_colored(&cells, rect_quad(Rect::new(x0, 0.3, x1, 0.9)));
        assert!(colored(0.1, 0.2) && colored(0.25, 0.74) && colored(0.002, 0.003));
        assert!(!colored(0.6, 0.7) && !colored(0.4, 0.9) && !colored(0.997, 0.998));
        assert!(!mostly_colored(&[], rect_quad(Rect::new(0.0, 0.0, 1.0, 1.0))));
    }

    #[test]
    fn image_color_samples_align_near_the_right_and_bottom_edges() {
        let pixels =
            image::RgbaImage::from_fn(128, 128, |x, y| image::Rgba(if x >= 112 && y >= 96 { [200, 40, 90, 255] } else { [90, 90, 90, 255] }));
        let mut png = std::io::Cursor::new(vec![]);
        pixels.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let cells = colored_cells(&ImageBlob::png(png.into_inner()), false, &FlattenOptions::default()).unwrap();

        assert!(mostly_colored(&cells, rect_quad(Rect::new(0.95, 0.95, 1.0, 1.0))));
        assert!(!mostly_colored(&cells, rect_quad(Rect::new(0.80, 0.95, 0.85, 1.0))));
    }

    /// An image can stay beside an image made of the art over it only where the file writes both in the
    /// same colors: not with another color model, with a profile of its own that is converted, or as
    /// gray in black ink.
    #[test]
    fn an_image_stays_only_in_the_colors_of_the_flat_art() {
        use image::ImageEncoder;
        use vectorcraft_color::cms::{DISPLAY_P3, FOGRA52_CMYK, SRGB, icc_bytes};

        let rgb = |pixel: [u8; 3], profile: Option<&str>| {
            let mut png = vec![];
            let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
            if let Some(name) = profile {
                encoder.set_icc_profile(icc_bytes(name).unwrap().to_vec()).unwrap();
            }
            encoder.write_image(&pixel.repeat(16), 4, 4, image::ExtendedColorType::Rgb8).unwrap();
            ImageBlob::png(png)
        };
        let inks = Inks::new(1, 1, vec![200, 30, 0, 10]).unwrap();
        let own = vectorcraft_color::cms::active().cmyk_icc_bytes().unwrap();
        let other = icc_bytes(FOGRA52_CMYK).unwrap();
        let cmyk = |icc: Option<&[u8]>| ImageBlob::cmyk_tiff_with_icc(&inks, icc).unwrap();
        let color = [200, 40, 90];
        // Whether each stays in an RGB file, in a file in CMYK of an RGB document, in a CMYK document
        // whose file has RGB images, in one whose file has none and in one whose file converts the
        // images with the document's CMYK profile.
        for (what, blob, stays) in [
            ("RGB", rgb(color, None), [true, true, false, true, false]),
            ("tagged sRGB", rgb(color, Some(SRGB)), [false, true, false, true, false]),
            ("another RGB profile", rgb(color, Some(DISPLAY_P3)), [false; 5]),
            ("gray in RGB", rgb([90; 3], None), [false; 5]),
            ("nearly gray in RGB", rgb([90, 91, 90], None), [false; 5]),
            ("CMYK", cmyk(None), [false, false, true, true, true]),
            ("the document's CMYK profile", cmyk(Some(&own)), [false, false, true, true, false]),
            ("another CMYK profile", cmyk(Some(&other)), [false; 5]),
        ] {
            let files = [(false, false, false), (false, true, false), (true, false, false), (true, true, false), (true, false, true)];
            let found = files.map(|(cmyk, separates_images, converts_profiled_images)| {
                let o = FlattenOptions { separates_images, converts_profiled_images, ..Default::default() };
                let cells = colored_cells(&blob, cmyk, &o);
                cells.is_some_and(|cells| mostly_colored(&cells, rect_quad(Rect::new(0.2, 0.2, 0.3, 0.3))))
            });
            assert_eq!(found, stays, "{what}");
        }
    }

    /// With Anti-alias off, an image that fades by an image as its opacity mask still fades, as one
    /// with its own alpha does. A path with such a mask gets hard edges.
    #[test]
    fn only_an_image_fades_by_an_image_mask_without_anti_aliasing() {
        let modes = [(ColorMode::Cmyk, true), (ColorMode::Rgb, true), (ColorMode::Cmyk, false), (ColorMode::Rgb, false)];
        for ((mode, ink_images), fades) in modes.into_iter().flat_map(|m| [(m, true), (m, false)]) {
            let mut d = Document::new(100.0, 20.0);
            d.color_mode = mode;
            // An image over the whole page.
            let placed = |d: &mut Document, key: &str, blob: ImageBlob, (width, height): (u32, u32)| {
                d.images.insert(key.into(), blob);
                let xf = Affine::scale_non_uniform(100.0 / f64::from(width), 20.0 / f64::from(height));
                let object = ImageObject { key: key.into(), width, height, xf, link: None, placement: Default::default(), pixels: None };
                Node::new(d.alloc_id(), NodeKind::Image(Box::new(object)))
            };
            let mut mask = std::io::Cursor::new(vec![]);
            let steps = image::GrayImage::from_raw(4, 1, vec![255, 170, 85, 0]).unwrap();
            steps.write_to(&mut mask, image::ImageFormat::Png).unwrap();
            let mask = placed(&mut d, "mask", ImageBlob::png(mask.into_inner()), (4, 1));
            let mut art = if fades {
                let inks = Inks::new(1, 1, vec![0, 0, 0, 255]).unwrap();
                placed(&mut d, "art", ImageBlob::cmyk_tiff(&inks).unwrap(), (1, 1))
            } else {
                let look = Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Paint::None, 0.0);
                Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 20.0)), look)
            };
            art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
            let layer = d.layers[0].id;
            let id = d.insert(Some(layer), 0, art).unwrap();
            let o = FlattenOptions { ink_images, anti_alias: false, ..Default::default() };
            let p = plan(&d, &[id], &o, true, None).unwrap();
            let blob = &p.flat[0].images[0].raster.as_ref().unwrap().blob;
            let what = format!("{mode:?}, print {ink_images}, image {fades}");
            // How much of each pixel the art covers.
            let pixels = match blob.cmyk() {
                Some(inks) => inks.data,
                None => image::load_from_memory_with_format(&blob.bytes, image::ImageFormat::Png).unwrap().to_rgba8().into_raw(),
            };
            let covers: Vec<u8> = pixels.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
            assert_eq!(blob.is_cmyk(), ink_images && mode == ColorMode::Cmyk, "{what}");
            assert!(covers.iter().any(|k| *k >= 250) && covers.iter().any(|k| *k <= 5), "{what}: art and paper");
            assert_eq!(covers.iter().any(|k| (30..=225).contains(k)), fades, "{what}");
        }
    }

    /// With Anti-alias off, an opaque image whose Color Mask fades some of its pixels keeps that fade
    /// where Flatten Transparency makes an image of it.
    #[test]
    fn a_soft_color_mask_fades_without_anti_aliasing() {
        for masked in [true, false] {
            let mut d = Document::new(100.0, 20.0);
            for (key, alpha) in [("art", [255; 4]), ("masked", [255, 170, 85, 0])] {
                let mut png = std::io::Cursor::new(vec![]);
                let pixels = alpha.into_iter().flat_map(|a| [40, 40, 40, a]).collect();
                image::RgbaImage::from_raw(4, 1, pixels).unwrap().write_to(&mut png, image::ImageFormat::Png).unwrap();
                d.images.insert(key.into(), ImageBlob::png(png.into_inner()));
            }
            let xf = Affine::scale_non_uniform(20.0, 10.0);
            let object = ImageObject { key: "art".into(), width: 4, height: 1, xf, link: None, placement: Default::default(), pixels: None };
            let mut art = Node::new(d.alloc_id(), NodeKind::Image(Box::new(object)));
            if masked {
                let mask = json!({"key": "masked", "from": "art", "softness": 50});
                art.extras_mut().color_mask = Some(Box::new(serde_json::from_value(mask).unwrap()));
            }
            art.opacity = 0.5;
            let layer = d.layers[0].id;
            let id = d.insert(Some(layer), 0, art).unwrap();
            let o = FlattenOptions { anti_alias: false, ..Default::default() };
            let p = plan(&d, &[id], &o, true, None).unwrap();
            let (.., pixels) = p.flat[0].images[0].raster.as_ref().unwrap().blob.rgba().unwrap();
            let fades = pixels.as_chunks::<4>().0.iter().any(|p| (30..=225).contains(&p[3]));
            assert_eq!(fades, masked);
        }
    }

    /// EPS export and Flatten Transparency flatten raster effects while they are live. A feathered edge
    /// fades there with Anti-alias off too, on an object, on its fill and in a group. A hidden Feather
    /// and a color adjustment leave the hard edges that the setting asks for.
    #[test]
    fn a_live_raster_effect_fades_without_anti_aliasing() {
        let (feather, adjust) = ("stylize.feather", "adjust.brightnessContrast");
        for (at, effect, visible, ink_images, fades) in [
            ("object", feather, true, true, true),
            ("fill", feather, true, true, true),
            ("group", feather, true, true, true),
            ("object", feather, false, true, false),
            ("object", adjust, true, true, false),
            ("object", feather, true, false, true),
            ("object", feather, false, false, false),
            ("object", adjust, true, false, false),
        ] {
            let what = format!("{effect} on {at}, visible {visible}, print {ink_images}");
            let mut d = Document::new(60.0, 50.0);
            let look = |color: Color| Appearance::basic(Paint::solid(color), Paint::None, 0.0);
            let square = shapes::rectangle(Rect::new(10.3, 5.0, 50.3, 45.0));
            let mut art = Node::path(d.alloc_id(), square, look(Color::BLACK));
            let effect = Effect { id: effect.into(), params: json!({"radius": 4}), visible };
            if at == "fill" {
                art.appearance.items[0].effects_mut().push(effect);
            } else {
                art.appearance.effects.push(effect);
            }
            if at == "group" {
                art = Node::group(d.alloc_id(), vec![Arc::new(art)]);
            }
            // A mask that shows all of the art makes an image of it, with or without the effect.
            let page = shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 50.0));
            let mask = Node::path(d.alloc_id(), page, look(Color::rgb(1.0, 1.0, 1.0)));
            art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
            let layer = d.layers[0].id;
            let id = d.insert(Some(layer), 0, art).unwrap();
            let o = FlattenOptions { ink_images, anti_alias: false, ..Default::default() };
            let p = plan(&d, &[id], &o, true, None).unwrap();
            let (.., pixels) = p.flat[0].images[0].raster.as_ref().unwrap().blob.rgba().unwrap();
            let covers: Vec<u8> = pixels.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
            assert!(covers.iter().any(|k| *k >= 250) && covers.iter().any(|k| *k <= 5), "{what}: art and paper");
            assert_eq!(covers.iter().any(|k| (30..=225).contains(k)), fades, "{what}");
        }
    }

    /// A clipping path that Offset Path shrinks to nothing hides its art, also where that art covers the
    /// origin of the page.
    #[test]
    fn a_clipping_path_shrunk_to_nothing_shows_no_art_at_the_origin() {
        let mut d = Document::new(100.0, 100.0);
        let page = Rect::new(-50.0, -50.0, 50.0, 50.0);
        for (inset, shows) in [(2.0, true), (20.0, false)] {
            // Art whose paint is not followed counts as over paper only when nothing of it shows.
            let art = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Any".into(), xf: Affine::IDENTITY });
            // A 20 pt square around the origin that Offset Path moves in.
            let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)), Appearance::default());
            clip.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": -inset}), visible: true });
            let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
            assert_eq!(bounds_in_clip(&group, page).is_some(), shows, "inset by {inset}");
            assert_eq!(images_over_paper(&group, &d, &FlattenOptions::default(), page, &mut vec![]), !shows, "inset by {inset}");
        }
    }
}

#[cfg(test)]
mod ramp_tests {
    use super::*;

    #[test]
    fn spread_ramps_reject_unrepresentable_placements_and_empty_output_paths() {
        use vectorcraft_color::{Gradient, GradientGeom, GradientPaint, GradientSpread};
        for (invalid, empty) in [(false, false), (true, false), (false, true)] {
            let path = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 20.0));
            let mut paint = GradientPaint::new(Gradient { spread: GradientSpread::Repeat, ..Gradient::default() });
            paint.geom = Some(GradientGeom {
                start: craft_geom::Point::new(if invalid { f64::NAN } else { 0.0 }, 0.0),
                end: craft_geom::Point::new(100.0, 0.0),
                aspect: 1.0,
                focal: None,
            });
            let appearance = Appearance::basic(Paint::Gradient(Box::new(paint)), Paint::None, 0.0);
            let mut n = Node::path(NodeId(1), path.clone(), appearance);
            n.opacity = 0.5;
            let mut builder = Builder::default();
            let elem = builder.elem(&n).unwrap();
            let output = if empty { PathData::default() } else { path };
            let filled = ramp_fill(&[elem], &[0], &output, builder.ramps[0].as_deref().unwrap(), None, &FlattenOptions::default(), false);
            assert_eq!(matches!(filled, Filled::Complex), invalid || empty);
        }
    }

    /// Under a working RGB space other than sRGB, a flattened region shows the colors it shows in
    /// sRGB for art that shows the same colors, filled flat and with a gradient.
    #[test]
    fn flattened_colors_show_the_same_under_a_wide_working_space() {
        use vectorcraft_color::cms::{self, Cms, ColorSettings};
        use vectorcraft_color::{Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop};
        let settings = |rgb: &str| std::sync::Arc::new(Cms::new(&ColorSettings { rgb: rgb.into(), ..Default::default() }).unwrap());
        let (srgb, wide) = (settings(cms::SRGB), settings(cms::PROPHOTO_RGB));
        let (a, b) = (Color::rgb(0.5, 0.3, 0.4), Color::rgb(0.2, 0.35, 0.3));
        let [sa, sb] = cms::with_active(wide.clone(), || [a, b].map(|c| c.to_rgb())).map(|[r, g, b]| Color::rgb(r, g, b));
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 20.0));
        // What the half-opaque region shows at five places along it.
        let shown = |a: Color, b: Color, ramp: bool| {
            let stops = vec![GradientStop::new(0.0, a), GradientStop::new(1.0, b)];
            let mut paint = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
            let (start, end) = (craft_geom::Point::new(0.0, 0.0), craft_geom::Point::new(100.0, 0.0));
            paint.geom = Some(GradientGeom { start, end, aspect: 1.0, focal: None });
            let paint = if ramp { Paint::Gradient(Box::new(paint)) } else { Paint::solid(a) };
            let mut n = Node::path(NodeId(1), path.clone(), Appearance::basic(paint, Paint::None, 0.0));
            n.opacity = 0.5;
            let mut builder = Builder::default();
            let elem = builder.elem(&n).unwrap();
            let options = FlattenOptions::default();
            let filled = if ramp {
                ramp_fill(&[elem], &[0], &path, builder.ramps[0].as_deref().unwrap(), None, &options, false)
            } else {
                region_fill(&[elem], &[0], None, &options, false)
            };
            let Filled::Paint(fill) = filled else { panic!("a painted region") };
            [0.0, 0.25, 0.5, 0.75, 1.0].map(|t| match &fill.paint {
                Paint::Gradient(g) => g.gradient.sample(t).0.to_rgb(),
                p => p.color().unwrap().to_rgb(),
            })
        };
        for ramp in [false, true] {
            let want = cms::with_active(srgb.clone(), || shown(sa, sb, ramp));
            let got = cms::with_active(wide.clone(), || shown(a, b, ramp));
            for (g, w) in got.iter().zip(&want) {
                assert!((0..3).all(|i| (g[i] - w[i]).abs() < 2.0 / 255.0), "gradient {ramp}: {g:?}, not {w:?}");
            }
        }
    }

    #[test]
    fn ramp_fit_rejects_invalid_boundaries_and_omits_unpainted_regions() {
        let mut placed = PlacedRamp { paint: vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default()), places: None };
        let options = FlattenOptions::default();
        assert!(matches!(ramp_fill(&[], &[], &PathData::default(), &placed, None, &options, false), Filled::Complex));
        placed.places = Some(vec![0.0, 1.0]);
        assert!(matches!(ramp_fill(&[], &[], &PathData::default(), &placed, None, &options, false), Filled::Nothing));
    }

    #[test]
    fn ramp_split_accepts_a_smooth_span_and_rejects_exhausted_fits() {
        let mut stops = vec![];
        let mut linear = |t| [t, 0.0, 0.0, 0.0, 1.0];
        assert!(split(&mut linear, (0.0, [0.0, 0.0, 0.0, 0.0, 1.0]), (1.0, [1.0, 0.0, 0.0, 0.0, 1.0]), 0, &mut stops));
        assert!(stops.is_empty());
        let mut discontinuity = |t| [if t < 0.3 { 0.0 } else { 1.0 }, 0.0, 0.0, 0.0, 1.0];
        assert!(!split(&mut discontinuity, (0.0, [0.0, 0.0, 0.0, 0.0, 1.0]), (1.0, [1.0, 0.0, 0.0, 0.0, 1.0]), 0, &mut stops));
        let mut curved = |t: f32| [t * t, 0.0, 0.0, 0.0, 1.0];
        stops = vec![(0.0, [0.0; 5]); RAMP_STOPS];
        assert!(!split(&mut curved, (0.0, [0.0, 0.0, 0.0, 0.0, 1.0]), (1.0, [1.0, 0.0, 0.0, 0.0, 1.0]), 0, &mut stops));
    }
    #[test]
    fn ramp_span_retries_a_source_jump_and_respects_the_output_budget() {
        let color = |red| [red, 1.0, 1.0, 0.0, 1.0];
        let first = color(0.4964);
        let last = color(0.5);
        // The source endpoints fit each quarter sample, but the nearby retained endpoint needs
        // more subdivisions than the remaining budget. Keeping the jump fits in that budget.
        let mut at = |t: f32| {
            color(
                0.4964
                    + 0.0036 * t
                    + if t == 0.5 {
                        0.0038
                    } else if t == 0.25 || t == 0.75 {
                        -0.0038
                    } else {
                        0.0
                    },
            )
        };
        let mut stops = vec![(0.0, color(0.5)); RAMP_STOPS - 2];
        assert!(append_span(&mut at, (0.0, first), (1.0, last), &mut stops));
        assert!(stops.len() <= RAMP_STOPS);
        assert!(stops.iter().any(|&(t, c)| t == 0.0 && c == first), "the source jump is retained");
        let mut full = vec![(0.0, color(0.5)); RAMP_STOPS];
        assert!(!append_span(&mut at, (0.0, first), (1.0, last), &mut full));
    }
}
