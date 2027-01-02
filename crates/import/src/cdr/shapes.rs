//! A drawing's objects as VectorCraft art: paths, live rectangles and ellipses, groups, solid and
//! gradient fills, strokes, and the spot colors they and the text use as swatches. Fills of tiles
//! are made in [`super::tiles`] and [`super::vector_tiles`].

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_cdr::Warning;
use craft_cdr::model::{self as cd, Geometry};
use kurbo::{Affine, BezPath, Point, Rect, Shape as _};
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{BlendMode, Color, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint, Swatch};

use super::portion::MemoryCheck;
use super::{as_written, fountain};
use vectorcraft_doc::appearance::{Appearance, AppearanceItem, Dash, FillLayer, LineCap, LineJoin, StrokeLayer};
use vectorcraft_doc::geom::{FillRule, PathData};
use vectorcraft_doc::source::Chunks;
use vectorcraft_doc::swatches::FreeSwatchNames;
use vectorcraft_doc::{Document, Guide, Knockout, LiveShape, Node, NodeId, NodeKind};

/// The most nested groups mapped; the reader holds nesting well below it.
const MAX_DEPTH: usize = 256;
/// The width, in points, of a stroke made from an outline of width 0: the width PDF import gives a
/// line width of 0 (`crates/pdf/src/import/state.rs`).
const HAIRLINE: f64 = 0.25;
/// The widest outline the CDR importer draws, in points.
pub(super) const MAX_OUTLINE_WIDTH: f64 = 1000.0;
/// Stops of editable gradients placed for each chunk of a drawing, master copies included.
const MAX_FOUNTAIN_STOPS: usize = 262_144;

#[cfg(test)]
thread_local! {
    /// How many swatch names [`Builder::finish_swatches`] has read or looked up on this thread.
    static NAMES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Counts one swatch name read or looked up, for the tests.
fn count_name() {
    #[cfg(test)]
    NAMES.with(|n| n.set(n.get() + 1));
}

/// Maps the objects of a drawing. The totals it allows hold for each of the drawing's chunks.
pub(super) struct Builder {
    /// How many chunks the drawing has.
    pub(super) chunks: Chunks,
    /// Whether mapping the drawing checks the free memory.
    pub(super) checks_memory: bool,
    /// How often the free memory was checked ([`Self::take_room`]).
    pub(super) memory_checks: usize,
    /// Checks the free memory for the bitmaps stored ([`Self::has_memory_for_pixels`]).
    pub(super) pixel_memory: MemoryCheck,
    /// The memory ran out, so what follows is left out and the import fails.
    pub(super) no_memory: bool,
    pub(super) doc: Document,
    /// What mapping left out, as the reader's warning kinds.
    pub(super) notes: Vec<Warning>,
    /// A page side was cut to the longest one ([`super::MAX_PAGE_SIDE`]).
    pub(super) pages_cut: bool,
    /// A page side was made as long as the shortest one ([`super::MIN_PAGE_SIDE`]).
    pub(super) pages_enlarged: bool,
    /// What copies of master art onto the pages may still take ([`super::MAX_MASTER_COPIES`] at
    /// the start).
    pub(super) copies_left: usize,
    /// How many anchors and objects the document may still get ([`super::room::Room::in_chunks`] at
    /// the start).
    pub(super) room: super::room::Room,
    /// Horizontal and vertical guidelines, as guides of the pages' artboards.
    pub(super) guide_list: Vec<Guide>,
    /// Guidelines at other angles, as guide paths.
    pub(super) guide_paths: Vec<Arc<Node>>,
    /// Hidden guidelines, as guides and guide paths of a hidden layer of their own. They take room
    /// ([`Self::room`]) once that layer is made.
    pub(super) hidden_guides: Vec<Guide>,
    pub(super) hidden_paths: Vec<Arc<Node>>,
    /// CMYK color uses read for the document's color mode.
    pub(super) cmyk: u64,
    /// RGB color uses read for the document's color mode.
    pub(super) rgb: u64,
    /// The spot colors used, in the order first seen, with their full-strength color and the tint
    /// of the use it was worked out from (`None`: the file stores no color for it).
    spots: Vec<(String, Color, Option<f32>)>,
    spot_index: HashMap<String, usize>,
    /// Paints of spot colors past [`super::MAX_SPOTS`] became process colors.
    pub(super) spots_cut: bool,
    /// The bitmaps already stored in the document.
    pub(super) bitmaps: super::bitmaps::Stored,
    /// The addresses of the bitmaps stored in any colors.
    pub(super) bitmaps_seen: HashSet<usize>,
    /// How many pixels of 1-bit bitmaps may still be stored again in other colors
    /// ([`super::bitmaps::MAX_RECOLORED_PIXELS`] at the start).
    pub(super) recolored_left: u64,
    /// A bitmap in new colors was left out because its pixels did not fit in `recolored_left`.
    pub(super) recolored_cut: bool,
    /// The pattern swatches already made for fills of tiles.
    pub(super) patterns: super::tiles::Made,
    /// The pattern swatches already made for vector pattern fills.
    pub(super) vector_patterns: super::vector_tiles::Made,
    /// The bounds and outlines of each vector pattern drawing.
    pub(super) pattern_drawings: super::vector_tiles::Drawings,
    /// What the drawings of vector pattern swatches may still take, excluding tile clipping groups
    /// ([`super::vector_tiles::MAX_PATTERN_ART`] at the start).
    pub(super) pattern_art_left: usize,
    /// Scale from drawing points to the current swatch's points, or 1 on a page.
    pub(super) pattern_scale: f64,
    /// How many rectangles the tiles of two-color pictures may still take
    /// ([`super::tiles::MAX_ALL_CELLS`] at the start).
    pub(super) cells_left: usize,
    /// The CMYK or spot colors of a two-color pattern became the RGB pixels of an image.
    pub(super) pattern_inks_lost: bool,
    /// The names the document's swatches and the drawing's spot colors leave free.
    pub(super) names: FreeSwatchNames,
    /// How many bitmaps were left out because they lay past the document's range, did not fit
    /// [`Self::room`] or could not be stored.
    pub(super) bitmaps_left_out: usize,
    /// How many text objects were left out because their matrices placed them nowhere or past the
    /// document's range, or because they did not fit [`Self::room`].
    pub(super) text_left_out: usize,
    /// How many shapes were left out because they had no path, lay past the document's range or did
    /// not fit [`Self::room`], how many groups because they did not fit it, and how many lists of
    /// objects because they were nested past [`MAX_DEPTH`].
    shapes_left_out: usize,
    /// A container was left clipping nothing because its shapes, bitmaps or text were left out.
    pub(super) frames_emptied: bool,
    /// Text stretched or skewed by its matrix carries an outline that keeps its width on the page,
    /// which the type's stroke only approximates.
    pub(super) text_strokes_approximated: bool,
    /// Text with a damaged frame or size was kept as point type or at the default size.
    pub(super) text_repaired: bool,
    /// Text set along a path was kept straight.
    pub(super) text_straightened: bool,
    /// How many subpaths and segments the paths of text may still take
    /// ([`super::text::MAX_TEXT_PATHS`] at the start).
    pub(super) text_paths_left: usize,
    /// The subpaths and segments of the paths text shares, each counted once.
    pub(super) text_path_costs: HashMap<*const Geometry, usize>,
    /// The line heights of the fonts text uses, by family and style, as fractions of the size.
    pub(super) line_heights: HashMap<(String, String), f64>,
    /// An editable fountain was kept without applying an unverified placement field.
    pub(super) fountain_approximated: bool,
    /// Open paths open with their fills hidden.
    pub(super) hides_open_fills: bool,
    /// A fill of an open path was hidden.
    pub(super) open_fills_hidden: bool,
    /// The chains of blends between objects of the drawing.
    pub(super) blends: super::blends::Chains,
    /// The subpath and segment counts of shared blend paths.
    pub(super) blend_path_costs: HashMap<*const cd::BlendPath, usize>,
    /// Work left for key copies, searches along blend paths, and flattened spine points.
    pub(super) blend_copies_left: usize,
    /// A blend went without what [`Self::blend_copies_left`] had no room for.
    pub(super) blend_copies_cut: bool,
    /// A blend has settings that a live blend does not have or only comes near to.
    pub(super) blends_approximated: bool,
    /// The hidden copies of objects that are key objects of a live blend while the objects themselves
    /// show in the blend below or beside the blend.
    pub(super) shared_copies: HashSet<NodeId>,
    /// The copies that show a fill which the object itself hides.
    pub(super) filled_copies: HashSet<NodeId>,
    /// A lock on blend steps was dropped to keep a key editable.
    pub(super) blend_step_locks_lost: bool,
    /// A key object of a live blend has a drop shadow, which its steps take too.
    pub(super) blend_shadows: bool,
    /// The steps of a blend were left out.
    pub(super) blend_steps_lost: bool,
    /// The live shadows of the drawing's objects.
    pub(super) shadows: super::effects::Shadows,
    /// A live shadow that the Drop Shadow effect can't draw, or that did not fit [`Self::room`], was
    /// left out.
    pub(super) shadows_left_out: bool,
    /// A kept shadow's Registration or spot color became process color.
    pub(super) shadow_inks_lost: bool,
    /// The pictures of opacity masks already made.
    pub(super) opacity_pictures: super::effects::OpacityPictures,
    /// The arrowheads made for outlines.
    pub(super) arrows: super::arrows::Made,
    /// An arrowhead is on a stroke thinner than the least weight arrowheads are drawn at.
    pub(super) thin_heads: bool,
    /// Placed copies of a shared CDR paint each take their own editable stops.
    fountain_stops_left: usize,
}

impl Builder {
    /// A builder with the limits of one chunk.
    #[cfg(test)]
    pub(super) fn new() -> Self {
        Self::in_chunks(Chunks::default())
    }

    /// A builder with the import limits for each of a drawing's `chunks`.
    pub(super) fn in_chunks(chunks: Chunks) -> Self {
        let doc = Document::new(1.0, 1.0);
        Builder {
            chunks,
            checks_memory: chunks != Chunks::default(),
            memory_checks: 0,
            pixel_memory: MemoryCheck::default(),
            no_memory: false,
            names: doc.free_swatch_names(),
            doc,
            notes: Vec::new(),
            pages_cut: false,
            pages_enlarged: false,
            copies_left: chunks.count(super::MAX_MASTER_COPIES),
            room: super::room::Room::in_chunks(chunks),
            guide_list: Vec::new(),
            guide_paths: Vec::new(),
            hidden_guides: Vec::new(),
            hidden_paths: Vec::new(),
            cmyk: 0,
            rgb: 0,
            spots: Vec::new(),
            spot_index: HashMap::new(),
            spots_cut: false,
            bitmaps: HashMap::new(),
            bitmaps_seen: HashSet::new(),
            recolored_left: chunks.most(super::bitmaps::MAX_RECOLORED_PIXELS),
            recolored_cut: false,
            patterns: HashMap::new(),
            vector_patterns: HashMap::new(),
            pattern_drawings: HashMap::new(),
            pattern_art_left: chunks.count(super::vector_tiles::MAX_PATTERN_ART),
            pattern_scale: 1.0,
            cells_left: chunks.count(super::tiles::MAX_ALL_CELLS),
            pattern_inks_lost: false,
            bitmaps_left_out: 0,
            text_left_out: 0,
            shapes_left_out: 0,
            frames_emptied: false,
            text_strokes_approximated: false,
            text_repaired: false,
            text_straightened: false,
            text_paths_left: chunks.count(super::text::MAX_TEXT_PATHS),
            text_path_costs: HashMap::new(),
            line_heights: HashMap::new(),
            fountain_approximated: false,
            hides_open_fills: false,
            open_fills_hidden: false,
            blends: super::blends::Chains::new(),
            blend_path_costs: HashMap::new(),
            blend_copies_left: chunks.count(super::blends::MAX_COPIES),
            blend_copies_cut: false,
            blends_approximated: false,
            shared_copies: HashSet::new(),
            filled_copies: HashSet::new(),
            blend_step_locks_lost: false,
            blend_shadows: false,
            blend_steps_lost: false,
            shadows: super::effects::Shadows::new(),
            shadows_left_out: false,
            shadow_inks_lost: false,
            opacity_pictures: super::effects::OpacityPictures::new(),
            arrows: super::arrows::Made::in_chunks(chunks),
            thin_heads: false,
            fountain_stops_left: chunks.count(MAX_FOUNTAIN_STOPS),
        }
    }

    /// Every spot color `d` uses, with its full-strength color taken from its use at the highest
    /// tint: a use at a low tint keeps little of the color, and one at 0% keeps none.
    pub(super) fn learn_spots(&mut self, d: &cd::Drawing) {
        let layers = d.pages.iter().flat_map(|p| &p.layers).chain(&d.master);
        let mut stack: Vec<&cd::Object> = layers.flat_map(|l| &l.objects).collect();
        let mut fountains = HashSet::new();
        let mut drawings = HashSet::new();
        while let Some(o) = stack.pop() {
            match o {
                cd::Object::Shape(s) => {
                    self.learn_shape_spots(s, &mut fountains);
                    stack.extend(pattern_drawing(s, &mut drawings));
                }
                // A bitmap's colors become its pixels, so they add no swatch.
                cd::Object::Image(_) => {}
                cd::Object::Text(t) => {
                    for r in t.paragraphs.iter().flat_map(|p| &p.runs) {
                        for c in r.fill.iter().chain(r.outline.iter().map(|o| &o.color)) {
                            self.learn_spot(c);
                        }
                    }
                }
                cd::Object::Group { objects: kids, .. } => stack.extend(kids),
                cd::Object::Clip { container, objects } => {
                    self.learn_shape_spots(container, &mut fountains);
                    stack.extend(pattern_drawing(container, &mut drawings));
                    stack.extend(objects);
                }
            }
        }
    }

    /// Notes the spot colors of the fill, the outline, the two-color pattern, and the stops of
    /// the fountain fill once, of `s`.
    fn learn_shape_spots(&mut self, s: &cd::Shape, seen: &mut HashSet<*const cd::FountainFill>) {
        let pattern = s.tiles.iter().filter_map(|t| t.mono.as_ref()).flat_map(|m| m.foreground.iter().chain(&m.background));
        for c in s.fill.iter().chain(s.outline.iter().map(|o| &o.color)).chain(pattern) {
            self.learn_spot(c);
        }
        if let Some(fill) = s.fountain.as_ref().filter(|fill| seen.insert(Arc::as_ptr(fill))) {
            for stop in &fill.stops {
                self.learn_spot(&stop.color);
            }
        }
    }

    /// Note spot color `c`, keeping the full-strength color of its use at the highest tint.
    fn learn_spot(&mut self, c: &cd::Color) -> Option<Color> {
        let cd::Color::Spot { name, tint, look } = c else { return None };
        let seen = look.map(|_| *tint);
        let base = look.map_or(Color::BLACK, |[r, g, b]| Color::rgb(r, g, b));
        let Some(&i) = self.spot_index.get(name) else {
            self.spot_index.insert(name.clone(), self.spots.len());
            self.spots.push((name.clone(), base, seen));
            return Some(base);
        };
        let slot = self.spots.get_mut(i)?;
        if seen.is_some() && seen > slot.2 {
            slot.1 = base;
            slot.2 = seen;
        }
        Some(slot.1)
    }

    /// Adds warning `w` once.
    pub(super) fn note(&mut self, w: Warning) {
        if !self.notes.contains(&w) {
            self.notes.push(w);
        }
    }

    /// `objects` (front to back, as the file lists them) bottom to top, mapped by `to_doc`.
    pub(super) fn objects(&mut self, objects: &[cd::Object], to_doc: Affine) -> Vec<Arc<Node>> {
        self.objects_at(objects, to_doc, 0)
    }

    fn objects_at(&mut self, objects: &[cd::Object], to_doc: Affine, depth: usize) -> Vec<Arc<Node>> {
        if self.no_memory {
            return Vec::new();
        }
        if depth > MAX_DEPTH {
            self.shapes_left_out += 1;
            self.note(Warning::TooDeep);
            return Vec::new();
        }
        let mut out = Vec::with_capacity(objects.len());
        // How many nodes `out` had before each object was mapped.
        let mut starts = vec![0; objects.len()];
        for (i, o) in objects.iter().enumerate().rev() {
            // The import fails, so what is made from here on is not used.
            if self.no_memory {
                break;
            }
            if let Some(start) = starts.get_mut(i) {
                *start = out.len();
            }
            if let Some(node) = self.object(o, to_doc, depth) {
                out.push(self.cast_shadows(o, node, to_doc));
            }
            self.join_blend(objects.get(i..).unwrap_or_default(), starts.get(i..).unwrap_or_default(), &mut out, to_doc);
        }
        out
    }

    /// Object `o` of a list nested `depth` deep, mapped by `to_doc`; `None` when it is left out.
    pub(super) fn object(&mut self, o: &cd::Object, to_doc: Affine, depth: usize) -> Option<Arc<Node>> {
        match o {
            cd::Object::Shape(s) => self.shape(s, to_doc, false).map(|n| with_flags(n, s.flags)),
            cd::Object::Image(img) => self.image(img, to_doc).map(|n| with_flags(n, img.flags)),
            cd::Object::Text(t) => self.text(t, to_doc).map(|n| with_flags(n, t.flags)),
            cd::Object::Group { objects: kids, flags } => self.group(kids, to_doc, depth).map(|n| with_flags(n, *flags)),
            cd::Object::Clip { container, objects } => self.clip(container, objects, to_doc, depth),
        }
    }

    /// A clipping group of `objects` whose clipping path keeps the paint of `container`: its fill
    /// behind the clipped objects and its outline over them, unless the outline is behind the fill.
    /// Dropping graded transparency leaves both opaque with Normal blending.
    fn clip(&mut self, container: &cd::Shape, objects: &[cd::Object], to_doc: Affine, depth: usize) -> Option<Arc<Node>> {
        let opaque;
        let container = if container.opacity_mask.is_some() || container.opacity_picture.is_some() {
            self.note(Warning::Lenses);
            opaque = cd::Shape { opacity_mask: None, opacity_picture: None, opacity: 1.0, blend: cd::Blend::Normal, ..container.clone() };
            &opaque
        } else {
            container
        };
        // A clipping path's stroke paints over the clipped objects, so an outline
        // behind the fill becomes a shape of its own below the clipping group, the
        // two in a group of their own.
        let behind = container.outline.as_ref().is_some_and(|o| o.behind_fill);
        let clip = if behind {
            self.grouped(|b| b.shape(&cd::Shape { outline: None, ..container.clone() }, to_doc, true))
        } else {
            self.grouped(|b| b.shape(container, to_doc, true))
        };
        let mut children = vec![clip?];
        let dropped = (self.shapes_left_out, self.bitmaps_left_out, self.text_left_out);
        children.extend(self.objects_at(objects, to_doc, depth + 1));
        if children.len() == 1 && dropped != (self.shapes_left_out, self.bitmaps_left_out, self.text_left_out) {
            self.frames_emptied = true;
        }
        // The outline takes its room after the clipped objects. `container` has no graded
        // transparency here, so its outline takes none.
        let outline = if behind {
            let only = cd::Shape { fill: None, fountain: None, tiles: None, vector_tiles: None, ..container.clone() };
            self.grouped(|b| b.shape(&only, to_doc, false))
        } else {
            None
        };
        let mut group = Node::new(self.doc.alloc_id(), NodeKind::Group { children, clip: true });
        // A see-through container's fill knocks out the outline behind it, so the two
        // parts do not add up their transparency where they overlap; the clipped
        // objects inside still combine as usual.
        let knock = outline.is_some() && (container.opacity < 1.0 || container.blend != cd::Blend::Normal);
        if knock {
            group.knockout = Knockout::Off;
        }
        let group = Arc::new(group);
        // The container's flags hide or lock the whole clipping group.
        let whole = match outline {
            Some(outline) => {
                let children = vec![outline, group];
                let mut pair = Node::new(self.doc.alloc_id(), NodeKind::Group { children, clip: false });
                if knock {
                    pair.knockout = Knockout::On;
                }
                Arc::new(pair)
            }
            None => group,
        };
        Some(with_flags(whole, container.flags))
    }

    /// Makes a group if it has children and fits in the document.
    fn group(&mut self, kids: &[cd::Object], to_doc: Affine, depth: usize) -> Option<Arc<Node>> {
        if kids.is_empty() {
            return None;
        }
        let children = self.grouped(|b| Some(b.objects_at(kids, to_doc, depth + 1)).filter(|children| !children.is_empty()))?;
        Some(Arc::new(Node::new(self.doc.alloc_id(), NodeKind::Group { children, clip: false })))
    }

    /// What `make` gives a group to hold, after taking the room of the group itself, which is given
    /// back when `make` gives nothing. A group without room counts as left out, and nothing is made
    /// for it.
    fn grouped<T>(&mut self, make: impl FnOnce(&mut Self) -> Option<T>) -> Option<T> {
        if !self.take_room(0, 1) {
            self.shapes_left_out += 1;
            return None;
        }
        let made = make(self);
        self.room.objects += usize::from(made.is_none());
        made
    }

    /// Shape `s` placed by `to_doc`; as a clipping path when `clipping`. An open path keeps its fills as
    /// hidden ones when [`Self::hides_open_fills`] is set.
    fn shape(&mut self, s: &cd::Shape, to_doc: Affine, clipping: bool) -> Option<Arc<Node>> {
        let m = to_doc * affine(&s.matrix);
        let (mut path, live) = outline_of(&s.geometry, m)?;
        if path.is_empty() || !in_range(&path) || !self.take_room(path.anchor_count(), 1) {
            self.shapes_left_out += 1;
            self.note(Warning::TooDeep);
            return None;
        }
        // In paint order: an outline behind the fill comes first.
        let mut items = Vec::new();
        if let Some(o) = s.outline.as_ref().filter(|o| o.behind_fill) {
            items.push(AppearanceItem::Stroke(self.arrowed_stroke(o, s, &mut path)));
        }
        let fill = if let Some(f) = &s.fountain {
            let bounds = match &s.geometry {
                Geometry::Path(p) => bez(p).bounding_box(),
                Geometry::Rect { w, h, .. } | Geometry::Ellipse { w, h } => Rect::from_points(Point::ZERO, (*w, *h)),
            };
            self.fountain_paint(f, s.fountain_ends, bounds, m)
        } else {
            s.fill.as_ref().map(|color| self.paint(color))
        };
        let visible = !(self.hides_open_fills && is_open(&path));
        let row = |paint| AppearanceItem::Fill(FillLayer { visible, ..FillLayer::new(paint) });
        items.extend(fill.map(row));
        // A shape filled with tiles has no uniform fill.
        if let Some(t) = &s.tiles {
            let paint = self.tile_fill(t, to_doc, path.control_bounds().unwrap_or_default());
            items.extend(paint.map(row));
        }
        if let Some(t) = &s.vector_tiles {
            let paint = self.vector_tile_fill(t, to_doc, path.control_bounds().unwrap_or_default());
            items.extend(paint.map(row));
        }
        self.open_fills_hidden |= !visible && items.iter().any(AppearanceItem::is_fill);
        if let Some(o) = s.outline.as_ref().filter(|o| !o.behind_fill) {
            items.push(AppearanceItem::Stroke(self.arrowed_stroke(o, s, &mut path)));
        }
        // Without the winding flag, a curve of several subpaths is filled with holes where they
        // overlap: VectorCraft's own choice of rule for it.
        let rule = if s.nonzero { FillRule::NonZero } else { FillRule::EvenOdd };
        // A clipping container's own loda fades only its own fill and outline, so do not attach a
        // mask to the clip path or to the objects it clips (R93).
        let graded = s.opacity_mask.is_some() || s.opacity_picture.is_some();
        let mask = if graded && !clipping { self.graded_transparency(s, &path, &items, m) } else { None };
        let dropped_mask = graded && mask.is_none();
        if dropped_mask {
            self.note(Warning::Lenses);
        }
        let mut n = Node::new(self.doc.alloc_id(), NodeKind::Path { path, rule, live: live.map(Box::new), clipping, guide: false });
        n.appearance = Appearance { items, ..Appearance::default() }.into();
        if let Some(art) = mask {
            n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
        }
        if !dropped_mask {
            n.opacity = if s.opacity.is_finite() { s.opacity.clamp(0.0, 1.0) } else { 1.0 };
            n.blend = blend(s.blend);
        }
        Some(Arc::new(n))
    }

    /// The art of the editable opacity mask for the graded transparency of `s`, covering what `items`
    /// paint on `path`. `None` when it can't be made.
    fn graded_transparency(&mut self, s: &cd::Shape, path: &PathData, items: &[AppearanceItem], m: Affine) -> Option<Node> {
        // The reach of the stroke as drawn: an outline of width 0 is a hairline.
        let reach = items.iter().fold(0.0, |farthest: f64, item| match item {
            AppearanceItem::Stroke(stroke) => farthest.max(stroke.reach()),
            AppearanceItem::Fill(_) => farthest,
        });
        let margin = reach + 1.0;
        let b = path.control_bounds()?.inflate(margin, margin);
        if ![b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite() && v.abs() <= crate::MAX_COORD) {
            return None;
        }
        let mask_path = PathData::from_bezpath(&b.to_path(0.1));
        match (&s.opacity_mask, &s.opacity_picture) {
            (Some(mask), _) => self.opacity_mask_art(mask, &mask_path, m),
            (None, Some(picture)) => self.opacity_picture_art(picture, &mask_path, m),
            (None, None) => None,
        }
    }

    /// A version 13–15 graded transparency as editable mask art (R93, R94): a grayscale mask in the
    /// object's own space, placed by the same page map as the shape. The native opacity mask
    /// reads luminance, so gray ink 0 (white) is opaque and gray ink 1 (black) is transparent.
    fn opacity_mask_art(&mut self, mask: &cd::OpacityMask, mask_path: &PathData, m: Affine) -> Option<Node> {
        let fill = &mask.fill;
        // The placement first: a mask left out for it converts no stops.
        let mut geom = GradientGeom {
            start: Point::new(mask.ends[0].x, mask.ends[0].y),
            end: Point::new(mask.ends[1].x, mask.ends[1].y),
            aspect: 1.0,
            focal: None,
        };
        geom.transform(m, GradientKind::Linear);
        let length = (geom.end - geom.start).hypot();
        if !geom.start.is_finite() || !geom.end.is_finite() || length <= 1e-9 || length > crate::MAX_COORD * 4.0 {
            return None;
        }
        let Some(left) = self.fountain_stops_left.checked_sub(fill.stops.len()) else {
            self.note(Warning::TooDeep);
            return None;
        };
        let raw_midpoint = f32::from(fill.midpoint) / 100.0;
        let midpoint = raw_midpoint.clamp(0.01, 0.99);
        let mut stops = Vec::with_capacity(fill.stops.len());
        for stop in &fill.stops {
            let cd::Color::Gray(ink) = stop.color else { return None };
            if !ink.is_finite() {
                return None;
            }
            let luma = 1.0 - ink.clamp(0.0, 1.0);
            stops.push(GradientStop::new(stop.offset as f32, Color::rgb(luma, luma, luma)));
        }
        if stops.len() == 2 {
            stops[0].midpoint = midpoint;
        }
        if !self.take_room(mask_path.anchor_count(), 1) {
            return None;
        }
        // A mask left out above uses none of the stops and approximates nothing.
        self.fountain_stops_left = left;
        self.fountain_approximated |= midpoint != raw_midpoint || (midpoint != 0.5 && fill.stops.len() != 2);
        let mut paint = GradientPaint::new(Gradient::new(GradientKind::Linear, stops));
        paint.geom = Some(geom);
        paint.angle = geom.angle_deg();
        let mut art = Node::new(
            self.doc.alloc_id(),
            NodeKind::Path { path: mask_path.clone(), rule: FillRule::EvenOdd, live: None, clipping: false, guide: false },
        );
        art.appearance =
            Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(Paint::Gradient(Box::new(paint))))], ..Appearance::default() }.into();
        Some(art)
    }

    fn fountain_paint(&mut self, fill: &cd::FountainFill, ends: Option<[cd::Pt; 2]>, bounds: Rect, to_doc: Affine) -> Option<Paint> {
        let Some((kind, geom, explicit)) = fountain::geometry(fill, ends, bounds, to_doc) else {
            self.note(Warning::UnsupportedFills);
            return None;
        };
        let Some(left) = self.fountain_stops_left.checked_sub(fill.stops.len()) else {
            self.note(Warning::TooDeep);
            return None;
        };
        self.fountain_stops_left = left;
        let radial = kind == GradientKind::Radial;
        let raw_midpoint = f32::from(fill.midpoint) / 100.0;
        let midpoint = raw_midpoint.clamp(0.01, 0.99);
        // Preserve the editable colour stops even for placement fields not reproduced exactly.
        self.fountain_approximated |= (!explicit && ((kind == GradientKind::Linear && fill.angle % 90.0 != 0.0) || fill.edge_offset != 0))
            || midpoint != raw_midpoint
            || (midpoint != 0.5 && fill.stops.len() != 2);
        let mut stops: Vec<_> = fill
            .stops
            .iter()
            .filter_map(|stop| match self.paint(&stop.color) {
                Paint::Solid { color, swatch, tint } => Some(GradientStop {
                    swatch,
                    tint,
                    opacity: stop.opacity,
                    ..GradientStop::new(if radial { (1.0 - stop.offset) as f32 } else { stop.offset as f32 }, color)
                }),
                _ => None,
            })
            .collect();
        // A CDR radial ramp runs from the outer edge to the center, including equal-location
        // stops. The destination stores the ramp from the center to the edge.
        if radial {
            stops.reverse();
        }
        if let [first, _] = stops.as_mut_slice() {
            first.midpoint = if radial { 1.0 - midpoint } else { midpoint };
        }
        let mut paint = GradientPaint::new(Gradient::new(kind, stops));
        paint.geom = Some(geom);
        paint.angle = geom.angle_deg();
        Some(Paint::Gradient(Box::new(paint)))
    }

    /// The stroke of outline `o`, with width and dash lengths in the drawing's points on the
    /// page, scaled by `matrix` when the outline scales with the object and by the uniform scale
    /// of the swatch when drawing one. Callers drawing text convert the lengths to type space.
    pub(super) fn stroke(&mut self, o: &cd::Outline, matrix: &cd::Matrix) -> StrokeLayer {
        let width = (outline_width(o, matrix) * self.pattern_scale).min(MAX_OUTLINE_WIDTH);
        let mut l = StrokeLayer::new(self.paint(&o.color), width);
        l.cap = match o.cap {
            cd::Cap::Butt => LineCap::Butt,
            cd::Cap::Round => LineCap::Round,
            cd::Cap::Square => LineCap::Square,
        };
        l.join = match o.join {
            cd::Join::Miter => LineJoin::Miter,
            cd::Join::Round => LineJoin::Round,
            cd::Join::Bevel => LineJoin::Bevel,
        };
        // Dashes are stored in multiples of the outline's width.
        if !o.dashes.is_empty() && width > 0.0 {
            let pattern: Vec<f64> = o.dashes.iter().map(|d| d * width).collect();
            l.dash = Some(Dash { pattern, offset: 0.0, align_corners: false });
        }
        l.keep_in_range();
        l
    }

    /// Converts color `c` to paint, counts RGB and CMYK uses and records spot colors.
    pub(super) fn paint(&mut self, c: &cd::Color) -> Paint {
        match c {
            cd::Color::Rgb([r, g, b]) => {
                self.rgb += 1;
                Paint::solid(Color::rgb(*r, *g, *b))
            }
            cd::Color::Cmyk([c, m, y, k]) => {
                self.cmyk += 1;
                Paint::solid(Color::cmyk(*c, *m, *y, *k))
            }
            cd::Color::Gray(k) => Paint::solid(Color::Gray { k: *k }),
            cd::Color::Registration => Paint::Solid { color: Color::cmyk(1.0, 1.0, 1.0, 1.0), swatch: Some(REGISTRATION.into()), tint: 1.0 },
            cd::Color::Spot { name, tint, .. } => {
                let base = self.learn_spot(c).unwrap_or(Color::BLACK);
                let tint = tint.clamp(0.0, 1.0);
                let swatch = self.spot_index.get(name).and_then(|&i| self.spots.get(i)).map_or_else(|| name.clone(), |s| s.0.clone());
                Paint::Solid { color: base.tinted(tint), swatch: Some(swatch), tint }
            }
        }
    }

    /// Gives each spot color a swatch name of its own in the new document: a name its swatches,
    /// color groups or Registration already use becomes the first free "name 2", "name 3"…, so
    /// the ink stays a spot color. The drawing's other spot names are kept as they are. Call it
    /// once the document is made and before any paint.
    pub(super) fn name_spots(&mut self) {
        let mut free = self.doc.free_swatch_names();
        let clashes: Vec<bool> = self.spots.iter().map(|s| s.0 == REGISTRATION || self.doc.swatch_name_taken(&s.0)).collect();
        for (s, _) in self.spots.iter().zip(&clashes).filter(|(_, c)| !**c) {
            free.take(&s.0);
        }
        for (s, _) in self.spots.iter_mut().zip(&clashes).filter(|(_, c)| **c) {
            s.0 = free.take(&s.0);
        }
        self.names = free;
    }

    /// The spot colors the drawing used, as global spot swatches; a swatch of the same name the
    /// document already has is kept as it is. The paints of `doc` link to [`super::MAX_SPOTS`] at
    /// most, and those no paint links to come in as far as that leaves room for them.
    pub(super) fn finish_swatches(&mut self, doc: &mut Document) {
        self.spot_index.clear();
        // The names there are, looked up rather than searched for each spot color.
        let mut have: HashSet<String> = doc
            .swatches
            .iter()
            .map(|s| {
                count_name();
                s.name.clone()
            })
            .collect();
        let (linked, cut) = doc.limit_linked_swatches(super::MAX_SPOTS);
        self.spots_cut |= !cut.is_empty();
        let mut room = super::MAX_SPOTS.saturating_sub(linked.len());
        for (name, color, _) in std::mem::take(&mut self.spots) {
            if !linked.contains(&name) {
                if room == 0 {
                    continue;
                }
                room -= 1;
            }
            count_name();
            if have.insert(name.clone()) {
                doc.swatches.push(Swatch { name, paint: Paint::solid(color), global: true, spot: true });
            }
        }
    }

    /// A guideline through `at` (document space) at `angle` degrees counterclockwise, as a guide
    /// path from edge to edge of the page `rect`, so it moves with the page's artboard. A
    /// guideline that misses the page runs through `at` for the page's diagonal each way. A
    /// `hidden` one goes with the hidden guides, without taking room yet.
    pub(super) fn angled_guide(&mut self, at: Point, angle: f64, rect: Rect, hidden: bool) {
        let (s, c) = angle.to_radians().sin_cos();
        // The document's y axis points down.
        let dir = kurbo::Vec2::new(c, -s);
        let (a, b) = match chord(at, dir, rect) {
            Some((t0, t1)) => (at + dir * t0, at + dir * t1),
            None => {
                let d = dir * rect.width().hypot(rect.height()).max(1.0);
                (at - d, at + d)
            }
        };
        let mut bp = BezPath::new();
        bp.move_to(a);
        bp.line_to(b);
        let path = PathData::from_bezpath(&bp);
        if !in_range(&path) {
            self.note(Warning::TooDeep);
            return;
        }
        if !hidden && !self.take_room(path.anchor_count(), 1) {
            return;
        }
        let n = Node::new(self.doc.alloc_id(), NodeKind::Path { path, rule: FillRule::NonZero, live: None, clipping: false, guide: true });
        if hidden { self.hidden_paths.push(Arc::new(n)) } else { self.guide_paths.push(Arc::new(n)) }
    }
}

/// The uncapped width of an outline in drawing points, using a hairline for a missing width.
pub(super) fn outline_width(o: &cd::Outline, matrix: &cd::Matrix) -> f64 {
    // An outline scaled with its shape uses the square root of the matrix's area factor (R50).
    // For unequal axis scales, that width is VectorCraft's own value.
    let width = if o.scale_with {
        let [a, b, c, d, _, _] = matrix.0;
        o.width * (a * d - b * c).abs().sqrt()
    } else {
        o.width
    };
    if width.is_finite() && width > 0.0 { width } else { HAIRLINE }
}

/// Where the line through `at` along the unit vector `dir` crosses `rect`: the distances along
/// it to the two edges it meets, the nearer first. None when it misses `rect` or only touches it
/// at a point.
fn chord(at: Point, dir: kurbo::Vec2, rect: Rect) -> Option<(f64, f64)> {
    let (mut lo, mut hi) = (f64::NEG_INFINITY, f64::INFINITY);
    for (p, d, min, max) in [(at.x, dir.x, rect.x0, rect.x1), (at.y, dir.y, rect.y0, rect.y1)] {
        if d.abs() < 1e-12 {
            if p < min || p > max {
                return None;
            }
        } else {
            let (t0, t1) = ((min - p) / d, (max - p) / d);
            lo = lo.max(t0.min(t1));
            hi = hi.min(t0.max(t1));
        }
    }
    (lo.is_finite() && hi.is_finite() && hi - lo > 1e-9).then_some((lo, hi))
}

pub(super) fn affine(m: &cd::Matrix) -> Affine {
    Affine::new(m.0)
}

pub(super) fn blend(b: cd::Blend) -> BlendMode {
    match b {
        cd::Blend::Normal => BlendMode::Normal,
        cd::Blend::Multiply => BlendMode::Multiply,
        cd::Blend::Screen => BlendMode::Screen,
        cd::Blend::Overlay => BlendMode::Overlay,
        cd::Blend::SoftLight => BlendMode::SoftLight,
        cd::Blend::HardLight => BlendMode::HardLight,
        cd::Blend::ColorDodge => BlendMode::ColorDodge,
        cd::Blend::ColorBurn => BlendMode::ColorBurn,
        cd::Blend::Darken => BlendMode::Darken,
        cd::Blend::Lighten => BlendMode::Lighten,
        cd::Blend::Difference => BlendMode::Difference,
        cd::Blend::Exclusion => BlendMode::Exclusion,
        cd::Blend::Hue => BlendMode::Hue,
        cd::Blend::Saturation => BlendMode::Saturation,
        cd::Blend::Color => BlendMode::Color,
        cd::Blend::Luminosity => BlendMode::Luminosity,
    }
}

/// The objects of the vector pattern that fills `s`, the first time `seen` is asked for its drawing:
/// many shapes may show one.
fn pattern_drawing<'a>(s: &'a cd::Shape, seen: &mut HashSet<*const Vec<cd::Object>>) -> &'a [cd::Object] {
    match &s.vector_tiles {
        Some(t) if seen.insert(Arc::as_ptr(&t.objects)) => &t.objects,
        _ => &[],
    }
}

/// `n` hidden or locked as `flags` say; left as it is when they say neither.
pub(super) fn with_flags(mut n: Arc<Node>, flags: cd::Flags) -> Arc<Node> {
    if flags.hidden || flags.locked {
        let m = Arc::make_mut(&mut n);
        m.visible &= !flags.hidden;
        m.locked |= flags.locked;
    }
    n
}

pub(super) fn bez(p: &cd::Path) -> BezPath {
    let pt = |q: cd::Pt| Point::new(q.x, q.y);
    let mut bp = BezPath::new();
    for s in &p.subpaths {
        bp.move_to(pt(s.start));
        for seg in &s.segments {
            match *seg {
                cd::Segment::Line(e) => bp.line_to(pt(e)),
                cd::Segment::Cubic(a, b, e) => bp.curve_to(pt(a), pt(b), pt(e)),
            }
        }
        if s.closed {
            bp.close_path();
        }
    }
    bp
}

/// Whether `path` is open: none of its subpaths is closed.
pub(super) fn is_open(path: &PathData) -> bool {
    !path.subpaths.iter().any(|sub| sub.closed)
}

/// The path of `geometry` placed by `m`, with the live shape it stays; `None` for a rectangle whose
/// sides are not numbers.
pub(super) fn outline_of(geometry: &Geometry, m: Affine) -> Option<(PathData, Option<LiveShape>)> {
    match geometry {
        Geometry::Path(p) => Some((PathData::from_bezpath(&(m * bez(p))), None)),
        Geometry::Rect { w, h, radii } => live_rect(*w, *h, *radii, m),
        Geometry::Ellipse { w, h } => {
            let (x0, y0) = (w.min(0.0), h.min(0.0));
            let live = LiveShape::Ellipse { w: w.abs(), h: h.abs(), pie: (0.0, 360.0), xf: m * Affine::translate((x0, y0)), anchors: 4 };
            Some((live.to_path(), Some(live)))
        }
    }
}

/// A rectangle from the origin to (`w`, `h`) with `radii` counterclockwise from its corner at
/// (`w`, 0), placed by `m`, as a live rectangle: each radius stays on the corner it belongs to,
/// whichever way `w` and `h` point.
fn live_rect(w: f64, h: f64, radii: [f64; 4], m: Affine) -> Option<(PathData, Option<LiveShape>)> {
    if !(w.is_finite() && h.is_finite()) {
        return None;
    }
    let (x0, y1, ww, hh) = (w.min(0.0), h.max(0.0), w.abs(), h.abs());
    // The live shape's own space has its origin at the top-left and y pointing down.
    let to_file = Affine::translate((x0, y1)) * Affine::FLIP_Y;
    let corners = [(w, 0.0), (w, h), (0.0, h), (0.0, 0.0)];
    let mut live_radii = [0.0; 4];
    for ((px, py), r) in corners.into_iter().zip(radii) {
        let (lx, ly) = (px - x0, y1 - py);
        let right = lx > ww / 2.0;
        let bottom = ly > hh / 2.0;
        let i = match (right, bottom) {
            (false, false) => 0,
            (true, false) => 1,
            (true, true) => 2,
            (false, true) => 3,
        };
        if let Some(slot) = live_radii.get_mut(i) {
            *slot = if r.is_finite() { r.max(0.0) } else { 0.0 };
        }
    }
    let mut live = LiveShape::Rectangle { w: ww, h: hh, radii: live_radii, kinds: Default::default(), radii_relative: false, xf: m * to_file };
    live.fold_scale();
    Some((live.to_path(), Some(live)))
}

/// Whether every control point of `path` is finite and within `MAX_COORD` of the origin.
pub(super) fn in_range(path: &PathData) -> bool {
    path.control_bounds().is_some_and(bounds_in_range)
}

/// Whether every edge of `r` is finite and within `MAX_COORD` of the origin.
fn bounds_in_range(r: Rect) -> bool {
    [r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.is_finite() && v.abs() <= crate::MAX_COORD)
}

/// Whether every one of `objects`, the curves and groups of curves a `.cmx` file is written with, is
/// [`in_range`] where `to_doc`, the place of their page, maps what the file holds of it, as
/// [`Builder::objects`] needs it to keep them.
pub(super) fn all_written_in_range(objects: &[cd::Object], to_doc: Affine) -> bool {
    objects.iter().all(|o| match o {
        cd::Object::Shape(s) => outline_of(&s.geometry, affine(&s.matrix)).and_then(|(path, _)| path.control_bounds()).is_none_or(|r| {
            let written = Rect::new(as_written(r.x0), as_written(r.y0), as_written(r.x1), as_written(r.y1));
            bounds_in_range(to_doc.transform_rect_bbox(written))
        }),
        cd::Object::Group { objects, .. } | cd::Object::Clip { objects, .. } => all_written_in_range(objects, to_doc),
        cd::Object::Image(_) | cd::Object::Text(_) => true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A named spot color takes its full-strength color from its use at the highest tint, wherever
    /// that use comes in the drawing: a use at 0% stores only white.
    #[test]
    fn a_spot_color_keeps_its_color_from_its_strongest_use() {
        let red = [1.0, 0.0, 0.0];
        let shape = |tint: f32, look: [f32; 3]| {
            cd::Object::Shape(Box::new(cd::Shape::new(
                Geometry::Rect { w: 10.0, h: 10.0, radii: [0.0; 4] },
                cd::Matrix::IDENTITY,
                Some(cd::Color::Spot { name: "Red ink".into(), tint, look: Some(look) }),
                None,
            )))
        };
        for objects in [vec![shape(0.0, [1.0; 3]), shape(1.0, red)], vec![shape(1.0, red), shape(0.0, [1.0; 3])]] {
            let layer = cd::Layer { name: "L".into(), kind: cd::LayerKind::Drawing, flags: cd::Flags::default(), objects, guides: vec![] };
            let d = cd::Drawing {
                version: 1300,
                page_size: None,
                pages: vec![cd::Page { size: None, layers: vec![layer] }],
                master: vec![],
                guides: vec![],
                warnings: vec![],
                left_out: Default::default(),
                open_curves_filled: None,
            };
            let doc = Builder::new().document(&d);
            let swatch = doc.swatches.iter().find(|s| s.name == "Red ink").unwrap();
            assert_eq!(swatch.paint, Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
            let layer = doc.layers.first().unwrap().children().unwrap();
            let full = layer.iter().find_map(|n| match n.appearance.items.first() {
                Some(AppearanceItem::Fill(f)) => match &f.paint {
                    Paint::Solid { color, tint, .. } if *tint == 1.0 => Some(*color),
                    _ => None,
                },
                _ => None,
            });
            assert_eq!(full, Some(Color::rgb(1.0, 0.0, 0.0)));
        }
    }

    /// A spot color named like one of a new document's process swatches gets a numbered name that
    /// no other spot color of the drawing uses, and its paint names that spot swatch.
    #[test]
    fn a_spot_color_named_like_a_default_swatch_stays_a_spot_color() {
        let shape = |name: &str| {
            cd::Object::Shape(Box::new(cd::Shape::new(
                Geometry::Rect { w: 10.0, h: 10.0, radii: [0.0; 4] },
                cd::Matrix::IDENTITY,
                Some(cd::Color::Spot { name: name.into(), tint: 1.0, look: Some([0.0; 3]) }),
                None,
            )))
        };
        let layer = cd::Layer {
            name: "L".into(),
            kind: cd::LayerKind::Drawing,
            flags: cd::Flags::default(),
            objects: vec![shape("Black"), shape("Black 2")],
            guides: vec![],
        };
        let d = cd::Drawing {
            version: 1300,
            page_size: None,
            pages: vec![cd::Page { size: None, layers: vec![layer] }],
            master: vec![],
            guides: vec![],
            warnings: vec![],
            left_out: Default::default(),
            open_curves_filled: None,
        };
        assert!(Document::new(612.0, 792.0).swatches.iter().any(|s| s.name == "Black" && !s.spot));
        let doc = Builder::new().document(&d);
        let layer = doc.layers.first().unwrap().children().unwrap();
        let mut names: Vec<String> = layer
            .iter()
            .filter_map(|n| match n.appearance.items.first() {
                Some(AppearanceItem::Fill(f)) => match &f.paint {
                    Paint::Solid { swatch: Some(name), .. } => Some(name.clone()),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        names.sort();
        assert_eq!(names, ["Black 2", "Black 3"]);
        for name in &names {
            let swatch = doc.swatches.iter().find(|s| &s.name == name).unwrap();
            assert!(swatch.spot && swatch.global, "{name}: {swatch:?}");
        }
    }

    /// A drawing with a rectangle filled with each of `fills`, front to back.
    fn filled(fills: impl IntoIterator<Item = cd::Color>) -> cd::Drawing {
        let rect = |c| {
            cd::Object::Shape(Box::new(cd::Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radii: [0.0; 4] }, cd::Matrix::IDENTITY, Some(c), None)))
        };
        let objects = fills.into_iter().map(rect).collect();
        let layer = cd::Layer { name: "L".into(), kind: cd::LayerKind::Drawing, flags: cd::Flags::default(), objects, guides: vec![] };
        cd::Drawing {
            version: 1300,
            page_size: None,
            pages: vec![cd::Page { size: None, layers: vec![layer] }],
            master: vec![],
            guides: vec![],
            warnings: vec![],
            left_out: Default::default(),
            open_curves_filled: None,
        }
    }

    fn ink(i: usize, tint: f32) -> cd::Color {
        cd::Color::Spot { name: format!("Ink {i}"), tint, look: Some([1.0, 0.0, 0.0]) }
    }

    /// A path without a closed subpath, a container among them, keeps its fill as a hidden one when
    /// the drawing doesn't show the fills of open curves, and when it doesn't say, except in a `.cmx`
    /// file. A path that also has a closed subpath shows its fill.
    #[test]
    fn open_paths_show_their_fills_as_the_drawing_says() {
        let pt = |x, y| cd::Pt { x, y };
        let sub = |closed| cd::SubPath {
            start: pt(0.0, 0.0),
            segments: [(40.0, 0.0), (40.0, 40.0)].map(|(x, y)| cd::Segment::Line(pt(x, y))).into(),
            closed,
        };
        let shape = |closed: &[bool]| {
            let path = cd::Path { subpaths: closed.iter().map(|&closed| sub(closed)).collect() };
            cd::Shape::new(Geometry::Path(path), cd::Matrix::IDENTITY, Some(cd::Color::Gray(0.5)), None)
        };
        let tiled = cd::Shape { fill: None, tiles: Some(super::super::tiles::tests::tiles()), ..shape(&[false]) };
        let patterned = cd::Shape { fill: None, vector_tiles: Some(super::super::vector_tiles::tests::tiles()), ..shape(&[false]) };
        let fountain = cd::Shape { fill: None, fountain: Some(crate::tests_cdr::two_color_fountain()), ..shape(&[false]) };
        for (version, setting, open) in [(1500, Some(false), false), (1500, Some(true), true), (900, None, false), (0, None, true)] {
            let mut d = filled([]);
            (d.version, d.open_curves_filled) = (version, setting);
            d.pages[0].layers[0].objects = vec![
                cd::Object::Shape(Box::new(shape(&[false, false]))),
                cd::Object::Shape(Box::new(tiled.clone())),
                cd::Object::Shape(Box::new(patterned.clone())),
                cd::Object::Shape(Box::new(fountain.clone())),
                cd::Object::Clip { container: Box::new(shape(&[false])), objects: vec![] },
                cd::Object::Shape(Box::new(shape(&[true]))),
                cd::Object::Shape(Box::new(shape(&[false, true]))),
            ];
            let mut b = Builder::new();
            let doc = b.document(&d);
            let mut fills = Vec::new();
            doc.walk(|n| {
                if n.path_data().is_some() {
                    let [AppearanceItem::Fill(fill)] = n.appearance.items.as_slice() else { panic!("{:?}", n.appearance.items) };
                    assert!(!fill.paint.is_none(), "{version}");
                    fills.push(fill);
                }
            });
            // The layer holds the objects bottom to top.
            let shown: Vec<_> = fills.iter().map(|fill| fill.visible).collect();
            assert_eq!(shown, [true, true, open, open, open, open, open], "{version} {setting:?}");
            let Paint::Gradient(gradient) = &fills[3].paint else { panic!("{:?}", fills[3].paint) };
            let [start, end] = gradient.gradient.stops.as_slice() else { panic!("{:?}", gradient.gradient.stops) };
            assert!(start.offset < end.offset && start.color != end.color && gradient.geom.is_some(), "{version} {setting:?}");
            assert_eq!(b.open_fills_hidden, !open, "{version} {setting:?}");
        }
    }

    /// Adding the spot swatches reads the name of each swatch of the document and of each spot
    /// color once.
    #[test]
    fn each_swatch_name_is_read_once_to_add_the_spot_colors() {
        const SPOTS: usize = 300;
        let before = NAMES.with(std::cell::Cell::get);
        let doc = Builder::new().document(&filled((0..SPOTS).map(|i| ink(i, 1.0))));
        let read = NAMES.with(std::cell::Cell::get) - before;
        assert_eq!(doc.swatches.iter().filter(|s| s.spot).count(), SPOTS);
        assert_eq!(read, doc.swatches.len());
    }

    /// Past the limit on spot colors a use keeps the color it shows, with no swatch, and the
    /// document opens with a warning; the uses of the colors kept still link to their swatches.
    #[test]
    fn spot_colors_past_the_limit_open_as_process_colors() {
        let max = super::super::MAX_SPOTS;
        let links = |spots: usize| {
            let d = filled((0..spots).map(|i| ink(i, 0.5)));
            let (doc, warnings, _) = super::super::build(
                &d,
                (&[], &[]),
                super::super::Portion::default(),
                super::super::note,
                (super::super::PAGES_CUT, super::super::PAGES_ENLARGED),
                super::super::BITMAPS_CUT,
                None,
            )
            .unwrap();
            let names: HashSet<&str> = doc.swatches.iter().filter(|s| s.spot).map(|s| s.name.as_str()).collect();
            let layer = doc.layers.first().unwrap().children().unwrap();
            let mut plain = 0;
            for n in layer {
                let [AppearanceItem::Fill(f)] = n.appearance.items.as_slice() else { panic!("{:?}", n.appearance.items) };
                match &f.paint {
                    Paint::Solid { swatch: Some(name), tint, .. } => {
                        assert!(names.contains(name.as_str()), "{name}");
                        assert_eq!(*tint, 0.5);
                    }
                    p => {
                        assert_eq!(*p, Paint::solid(Color::rgb(1.0, 0.0, 0.0).tinted(0.5)));
                        plain += 1;
                    }
                }
            }
            (names.len(), plain, warnings.iter().any(|w| w == super::super::SPOTS_CUT))
        };
        assert_eq!(links(max), (max, 0, false));
        assert_eq!(links(max + 2), (max, 2, true));
    }

    /// Spot colors that no paint of the document links to, as those of pages left out, take no
    /// room from the ones that art uses, and come in as far as there is room left.
    #[test]
    fn spot_colors_without_a_paint_leave_room_for_the_others() {
        let max = super::super::MAX_SPOTS;
        let last = format!("Ink {max}");
        let mut b = Builder::new();
        // Paints made and then left out of the document, as those of a pattern that opens as an image.
        for i in 0..max {
            b.paint(&ink(i, 1.0));
        }
        let doc = b.document(&filled([ink(max, 1.0)]));
        let node = &doc.layers.first().unwrap().children().unwrap()[0];
        let [AppearanceItem::Fill(f)] = node.appearance.items.as_slice() else { panic!("{:?}", node.appearance.items) };
        assert_eq!(f.paint, Paint::Solid { color: Color::rgb(1.0, 0.0, 0.0), swatch: Some(last.clone()), tint: 1.0 });
        assert!(!b.spots_cut);
        let spots: Vec<&str> = doc.swatches.iter().filter(|s| s.spot).map(|s| s.name.as_str()).collect();
        assert_eq!((spots.len(), spots.last().copied()), (max, Some(last.as_str())));
    }

    /// Copies of master art onto the pages take from the budget by their objects, subpaths and
    /// segments: a curve of 300 segments costs 302 each time it is copied.
    #[test]
    fn master_copies_count_their_path_segments() {
        let segments = (1..=300).map(|i| cd::Segment::Line(cd::Pt { x: f64::from(i), y: 0.0 })).collect();
        let curve = cd::Object::Shape(Box::new(cd::Shape::new(
            Geometry::Path(cd::Path { subpaths: vec![cd::SubPath { start: cd::Pt { x: 0.0, y: 0.0 }, segments, closed: false }] }),
            cd::Matrix::IDENTITY,
            None,
            None,
        )));
        let master = cd::Layer { name: "M".into(), kind: cd::LayerKind::Drawing, flags: cd::Flags::default(), objects: vec![curve], guides: vec![] };
        let d = cd::Drawing {
            version: 1300,
            page_size: None,
            pages: (0..10).map(|_| cd::Page { size: None, layers: vec![] }).collect(),
            master: vec![master],
            guides: vec![],
            warnings: vec![],
            left_out: Default::default(),
            open_curves_filled: None,
        };
        let mut b = Builder::new();
        b.copies_left = 1000;
        let doc = b.document(&d);
        let copies = doc.layers.first().and_then(|l| l.children()).map_or(0, |c| c.len());
        assert_eq!(copies, 3, "1,000 holds three copies of 302");
        assert!(b.notes.contains(&Warning::TooDeep));
    }

    /// Copies of master art take from the budget by the dashes of their outlines too: a rectangle
    /// whose outline has 299 dashes costs 300 each time it is copied.
    #[test]
    fn master_copies_count_their_dashes() {
        let outline = cd::Outline {
            width: 1.0,
            color: cd::Color::Gray(1.0),
            cap: cd::Cap::Butt,
            join: cd::Join::Miter,
            dashes: vec![1.0; 299],
            behind_fill: false,
            scale_with: false,
        };
        let rect = cd::Object::Shape(Box::new(cd::Shape::new(
            Geometry::Rect { w: 10.0, h: 10.0, radii: [0.0; 4] },
            cd::Matrix::IDENTITY,
            None,
            Some(outline),
        )));
        let master = cd::Layer { name: "M".into(), kind: cd::LayerKind::Drawing, flags: cd::Flags::default(), objects: vec![rect], guides: vec![] };
        let d = cd::Drawing {
            version: 1300,
            page_size: None,
            pages: (0..10).map(|_| cd::Page { size: None, layers: vec![] }).collect(),
            master: vec![master],
            guides: vec![],
            warnings: vec![],
            left_out: Default::default(),
            open_curves_filled: None,
        };
        let mut b = Builder::new();
        b.copies_left = 1000;
        let doc = b.document(&d);
        let copies = doc.layers.first().and_then(|l| l.children()).map_or(0, |c| c.len());
        assert_eq!(copies, 3, "1,000 holds three copies of 300");
        assert!(b.notes.contains(&Warning::TooDeep));
    }

    /// An outline scaled with the shape takes the square root of the matrix's area factor on its
    /// width and dashes; another outline keeps its stored width under the same matrix.
    #[test]
    fn outlines_scaled_with_the_shape_scale_their_width_and_dashes() {
        // A matrix that scales by 2 and 8 and skews: area factor 2 * 8 - 3 * 0 = 16, mean scale 4.
        let matrix = cd::Matrix([2.0, 0.0, 3.0, 8.0, 5.0, 5.0]);
        for (scale_with, width, dashes) in [(true, 6.0, [12.0, 6.0]), (false, 1.5, [3.0, 1.5])] {
            let outline = cd::Outline {
                width: 1.5,
                color: cd::Color::Gray(1.0),
                cap: cd::Cap::Butt,
                join: cd::Join::Miter,
                dashes: vec![2.0, 1.0],
                behind_fill: false,
                scale_with,
            };
            let rect = cd::Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radii: [0.0; 4] }, matrix, None, Some(outline));
            let mut b = Builder::new();
            let Some(node) = b.shape(&rect, Affine::IDENTITY, false) else { panic!("{scale_with}: no shape") };
            let [AppearanceItem::Stroke(s)] = node.appearance.items.as_slice() else { panic!("{scale_with}: {:?}", node.appearance.items) };
            assert!((s.width - width).abs() < 1e-9, "{scale_with}: {}", s.width);
            let pattern = s.dash.as_ref().map(|d| d.pattern.clone());
            assert_eq!(pattern, Some(dashes.to_vec()), "{scale_with}");
        }
    }

    /// A shape's opacity, blend mode and fill rule reach its path; a shape without them is opaque,
    /// normal and filled even-odd.
    #[test]
    fn opacity_blend_and_fill_rule_reach_the_path() {
        let square = Geometry::Rect { w: 10.0, h: 10.0, radii: [0.0; 4] };
        let plain = cd::Shape::new(square.clone(), cd::Matrix::IDENTITY, Some(cd::Color::Gray(1.0)), None);
        let seen = cd::Shape { nonzero: true, opacity: 0.25, blend: cd::Blend::Multiply, ..plain.clone() };
        let mut b = Builder::new();
        for (s, opacity, blend, nonzero) in [(&plain, 1.0, BlendMode::Normal, false), (&seen, 0.25, BlendMode::Multiply, true)] {
            let Some(n) = b.shape(s, Affine::IDENTITY, false) else { panic!("no shape") };
            let NodeKind::Path { rule, .. } = &n.kind else { panic!("{:?}", n.kind) };
            assert_eq!((n.opacity, n.blend, *rule == FillRule::NonZero), (opacity, blend, nonzero));
        }
        let wild = cd::Shape { opacity: f32::NAN, ..plain };
        assert_eq!(b.shape(&wild, Affine::IDENTITY, false).map(|n| n.opacity), Some(1.0));
    }

    /// Ruler guides go on the top shown layer, or on a layer of their own when every layer is
    /// hidden; hidden guidelines go on a hidden layer of their own.
    #[test]
    fn ruler_guides_stay_off_hidden_layers() {
        let square = || cd::Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radii: [0.0; 4] }, cd::Matrix::IDENTITY, None, None);
        let hidden = cd::Flags { hidden: true, locked: false };
        let layer = |name: &str, flags: cd::Flags| cd::Layer {
            name: name.into(),
            kind: cd::LayerKind::Drawing,
            flags,
            objects: vec![cd::Object::Shape(Box::new(square()))],
            guides: vec![],
        };
        let guides_of = |layers: Vec<cd::Layer>, hidden: bool| {
            let d = cd::Drawing {
                version: 1300,
                page_size: None,
                pages: vec![cd::Page { size: None, layers }],
                master: vec![],
                guides: vec![cd::Guideline { at: cd::Pt { x: 0.0, y: 0.0 }, angle: 90.0, hidden }],
                warnings: vec![],
                left_out: Default::default(),
                open_curves_filled: None,
            };
            let doc = Builder::new().document(&d);
            doc.layers
                .iter()
                .map(|l| {
                    let n = l.children().map_or(0, |k| k.iter().filter(|n| matches!(n.kind, NodeKind::RulerGuide { .. })).count());
                    (l.name.clone().unwrap_or_default(), l.visible, n)
                })
                .collect::<Vec<_>>()
        };
        // Front to back: "Top" hidden over "Base" shown.
        let got = guides_of(vec![layer("Top", hidden), layer("Base", cd::Flags::default())], false);
        assert_eq!(got, [("Base".to_string(), true, 1), ("Top".to_string(), false, 0)]);
        let got = guides_of(vec![layer("Only", hidden)], false);
        assert_eq!(got, [("Only".to_string(), false, 0), ("Guides".to_string(), true, 1)]);
        let got = guides_of(vec![layer("Base", cd::Flags::default())], true);
        assert_eq!(got, [("Base".to_string(), true, 0), ("Hidden guides".to_string(), false, 1)]);
        // At the layer limit an angled guideline's path goes on the top shown layer.
        let mut layers: Vec<cd::Layer> = (0..super::super::MAX_LAYERS).map(|i| layer(&format!("L{i}"), cd::Flags::default())).collect();
        layers[0].flags = hidden;
        let d = cd::Drawing {
            version: 1300,
            page_size: None,
            pages: vec![cd::Page { size: None, layers }],
            master: vec![],
            guides: vec![cd::Guideline { at: cd::Pt { x: 0.0, y: 0.0 }, angle: 45.0, hidden: false }],
            warnings: vec![],
            left_out: Default::default(),
            open_curves_filled: None,
        };
        let mut b = Builder::new();
        let doc = b.document(&d);
        let with_path: Vec<(bool, bool)> = doc
            .layers
            .iter()
            .rev()
            .take(2)
            .map(|l| (l.visible, l.children().is_some_and(|k| k.iter().any(|n| matches!(n.kind, NodeKind::Path { guide: true, .. })))))
            .collect();
        assert_eq!(with_path, [(false, false), (true, true)]);
        assert!(!b.notes.contains(&Warning::TooDeep));
        // With every layer hidden as well, the guides go on the top layer with the limit warning.
        let mut d = d;
        for l in &mut d.pages[0].layers {
            l.flags = hidden;
        }
        d.guides.push(cd::Guideline { at: cd::Pt { x: 0.0, y: 0.0 }, angle: 90.0, hidden: false });
        let mut b = Builder::new();
        let doc = b.document(&d);
        assert!(doc.layers.iter().all(|l| !l.visible));
        assert!(b.notes.contains(&Warning::TooDeep), "{:?}", b.notes);
    }

    /// A see-through container whose outline is behind its fill knocks the outline out under its
    /// fill, and its clipping group keeps its own objects combining as usual; an opaque one leaves
    /// the pair a plain group.
    #[test]
    fn a_see_through_container_with_its_outline_behind_knocks_it_out() {
        let outline = cd::Outline {
            width: 4.0,
            color: cd::Color::Gray(1.0),
            cap: cd::Cap::Butt,
            join: cd::Join::Miter,
            dashes: vec![],
            behind_fill: true,
            scale_with: false,
        };
        let square = || cd::Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radii: [0.0; 4] }, cd::Matrix::IDENTITY, Some(cd::Color::Gray(0.5)), None);
        for (opacity, knockout, inner) in [(1.0, Knockout::Neutral, Knockout::Neutral), (0.5, Knockout::On, Knockout::Off)] {
            let container = Box::new(cd::Shape { opacity, outline: Some(outline.clone()), ..square() });
            let clip = cd::Object::Clip { container, objects: vec![cd::Object::Shape(Box::new(square()))] };
            let nodes = Builder::new().objects(&[clip], Affine::IDENTITY);
            let [pair] = nodes.as_slice() else { panic!("{nodes:?}") };
            let NodeKind::Group { children, clip: false } = &pair.kind else { panic!("{:?}", pair.kind) };
            assert_eq!(pair.knockout, knockout, "{opacity}");
            let clipping = children.iter().find(|n| matches!(n.kind, NodeKind::Group { clip: true, .. }));
            assert_eq!(clipping.map(|n| n.knockout), Some(inner), "{opacity}");
        }
    }

    /// A hidden or locked shape, group or clipping container gives its node those states. A layer
    /// is hidden or locked when every drawing layer merged into it is; otherwise only the art of
    /// the hidden or locked drawing layer is.
    #[test]
    fn hidden_and_locked_flags_reach_the_nodes() {
        let square = || cd::Shape::new(Geometry::Rect { w: 10.0, h: 10.0, radii: [0.0; 4] }, cd::Matrix::IDENTITY, Some(cd::Color::Gray(1.0)), None);
        let hidden = cd::Flags { hidden: true, locked: false };
        let locked = cd::Flags { hidden: false, locked: true };
        let objects = vec![
            cd::Object::Shape(Box::new(cd::Shape { flags: hidden, ..square() })),
            cd::Object::Group { objects: vec![cd::Object::Shape(Box::new(square()))], flags: locked },
            cd::Object::Clip { container: Box::new(cd::Shape { flags: hidden, ..square() }), objects: vec![cd::Object::Shape(Box::new(square()))] },
        ];
        let layer =
            |flags: cd::Flags, objects: Vec<cd::Object>| cd::Layer { name: "L".into(), kind: cd::LayerKind::Drawing, flags, objects, guides: vec![] };
        let drawing = |pages: Vec<Vec<cd::Layer>>| cd::Drawing {
            version: 1300,
            page_size: None,
            pages: pages.into_iter().map(|layers| cd::Page { size: None, layers }).collect(),
            master: vec![],
            guides: vec![],
            warnings: vec![],
            left_out: Default::default(),
            open_curves_filled: None,
        };
        let doc = Builder::new().document(&drawing(vec![vec![layer(cd::Flags::default(), objects)]]));
        let kids = doc.layers[0].children().unwrap();
        // Bottom to top: the clipping group, the group, the shape.
        let states: Vec<(bool, bool)> = kids.iter().map(|n| (n.visible, n.locked)).collect();
        assert_eq!(states, [(false, false), (true, true), (false, false)]);
        assert!(doc.layers[0].visible && !doc.layers[0].locked);
        // One name on two pages: hidden on the first only, then on both.
        let one = || vec![cd::Object::Shape(Box::new(square()))];
        let doc = Builder::new().document(&drawing(vec![vec![layer(hidden, one())], vec![layer(cd::Flags::default(), one())]]));
        assert_eq!(doc.layers.len(), 1);
        assert!(doc.layers[0].visible);
        let states: Vec<bool> = doc.layers[0].children().unwrap().iter().map(|n| n.visible).collect();
        assert_eq!(states, [false, true]);
        let doc = Builder::new().document(&drawing(vec![vec![layer(cd::Flags { hidden: true, locked: true }, one())], vec![layer(hidden, one())]]));
        assert!(!doc.layers[0].visible && !doc.layers[0].locked);
        let states: Vec<(bool, bool)> = doc.layers[0].children().unwrap().iter().map(|n| (n.visible, n.locked)).collect();
        assert_eq!(states, [(true, true), (true, false)]);
    }

    /// A corner rounded in the file stays on the same corner of the page, however the rectangle's
    /// size points.
    #[test]
    fn rectangle_radii_stay_on_their_corners() {
        // Only the corner at (w, 0) rounded; the page flips y as the document does.
        for (w, h) in [(100.0, 50.0), (-100.0, 50.0), (100.0, -50.0), (-100.0, -50.0)] {
            let (path, _) = live_rect(w, h, [10.0, 0.0, 0.0, 0.0], Affine::FLIP_Y).unwrap();
            let rounded = Point::new(w, -0.0);
            let bp = path.to_bezpath();
            // No anchor sits on the rounded corner itself; the other three corners are anchors.
            let anchors: Vec<Point> = bp.elements().iter().filter_map(|e| e.end_point()).collect();
            assert!(!anchors.iter().any(|p| (*p - rounded).hypot() < 1e-6), "{w} {h}: {anchors:?}");
            for c in [Point::new(w, -h), Point::new(0.0, -h), Point::new(0.0, 0.0)] {
                assert!(anchors.iter().any(|p| (*p - c).hypot() < 1e-6), "{w} {h}: {c:?} not in {anchors:?}");
            }
        }
    }
}
