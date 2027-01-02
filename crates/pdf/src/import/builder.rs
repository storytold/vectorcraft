use super::actual_text::{ActualGlyph, ActualLetter};
use super::art_size::{ArtSize, Placed};
use super::brackets::{as_drawn, turned_brackets};
use super::cid::{
    CidText, FaceMatch, FontInfo, MAX_UNSURE_GLYPHS, comparable, font_chars, identify_glyph, matching_face, nearer_face, other_versions, replacement,
    unify_radical,
};
use super::entry::{
    AI_VIEW, ALPHA_KEY, CLIPS_LEFT_OUT, CONFLICTING_GLYPHS_NOTE, GLYPHS_PARTED, GROUP_BLENDS_APART, GROUP_SHOWS_BELOW, GROUP_TAKEN_APART,
    HIDDEN_ART_MOVED, LAYERS_CLIPPED_TOGETHER, MASK_HIDES_BELOW, MASK_SHARED, MASKS_SHOW_BELOW, MAX_NESTED, OBJECT_MEMORY, OUTLINE_MEMORY,
    OUTLINED_TEXT_NOTE, OVERLAPPING_GLYPHS_NOTE, OVERPRINT_UNREAD, OVERPRINT_ZERO_MODE, RESHAPED_TEXT_NOTE, SHAPE_HIDES_BELOW,
    SPAN_LETTERS_SHOW_BELOW, SPAN_OUTLINES_OVER_LETTERS, SPAN_STROKES_OVER_FILLS, STROKES_KNOCK_OUT, TEXT_LINE_OUTLINES, TEXT_OUTLINES,
    TOO_MANY_OBJECTS, UNMATCHED_GLYPHS_NOTE, UNNAMED_CHARACTERS_NOTE, UNSORTED, UNTOLD_OVERLAPS_NOTE, WITHHELD_ART_PRINTS, max_objects,
};
use super::layer_clips::{Part, SharedClip};
use super::overlap::{MAX_OVERLAP_WORK, outlines_cover_later_glyphs, paint_over_each_other, paint_over_without_strokes, strokes_cover_later_glyphs};
use super::pattern_readings::CellArt;
use super::reshaped;
use super::state::{
    Builder, Cover, Frame, FrameKind, GlyphRun, GlyphText, HeldStroke, KeptGlyphs, MaskCopy, MixedClip, OfText, Painted, Saved, Shows, TextElement,
    WholeClip, bounds, gray_png, grouped, may_overlap, mean_scale, opacity_in_range, stroke_layer, touches, type_stroke,
};
use super::{
    Affine, Appearance, AppearanceItem, Arc, BezPath, BfString, BlendMode, BottomCover, CacheKey, CellBlends, Color, Colors, Families, FillLayer,
    FillRule, FunctionBudget, FunctionPaint, HashMap, HashSet, ImageBlob, ImageObject, Knockout, Look, LumaData, MaskSpec, MaskType, Node, NodeId,
    NodeKind, OpacityMask, Paint, PathData, PathDrawMode, Pattern, PatternDef, Placement, Rect, Scan, Shape, SoftMask, StrokeProps, TextAs, TextLine,
    TextOverprint, TilingPattern, Upright, Walked, background_paint, box_clip, cell_blend, clipped, contains, extend_clip, fold_stop_opacity,
    function_paint, gradient_shape, gray_backdrop, hides_backdrop, holds_blending_cell, is_black_and_white, is_rectangle, luminance, mask_spec,
    mesh_shading, note_added_stops, outside_band, shading_gradient,
};
use crate::import_color::weighing;
use crate::import_fonts::{FileProgram, program_facts};
use crate::import_forms::{DrawnForm, FormSearch, draws_forms};
use crate::import_reach::GlyphInk;
use crate::import_scan::MAX_NESTING;
use crate::import_text::{ApartLine, LineFacts, LineStrokes, StrokeOver, outlines_glyph, same_opacity};
use crate::import_transfer::{TRANSFER_NOTE, Transfer, blends};
use vectorcraft_doc::TextObject;
use vectorcraft_doc::coarse_images::NEAREST_SIZE;
use vectorcraft_doc::source::{Chunks, Room};
use vectorcraft_doc::stroke_geometry::stretched::{LINE_OUTLINE, MAX_OUTLINED, MEAN_WEIGHTS, MEAN_WEIGHTS_MEMORY};
use vectorcraft_text::FileFontInfo;

/// The most lines of type kept for a text-showing operator's stroke pass ([`Builder::park_text`]):
/// beyond them the oldest is finished, and strokes over its glyphs come in as type of their own.
/// They are the lines its fill pass finished, besides the open one: a `TJ` over up to 65 lines is
/// filled and stroked, one over more is a filled object and a stroked one for each part. The
/// pass's first stroke goes over a glyph finished so, and a later glyph of the operator can be the same
/// at the same place (a `TJ` that draws it again where it began): a first stroke that may go over one of
/// those finished is type of its own too, and ends the pass ([`Builder::hold_stroke`]).
const MAX_PARKED: usize = 64;

/// The most strokes of a stroke pass held to be matched to the glyphs they go over
/// ([`Builder::hold_stroke`]): beyond them, those held are matched, and the pass goes on from there.
/// Strokes of an operator that fills its glyphs too go over those in order. Others are matched to the
/// last glyphs filled one after another that they go over, with as many glyphs filled from there on as
/// strokes held ([`Builder::replayed`]). Glyphs that one operator fills twice at the same places and
/// another one strokes, more than this many, may have the first strokes on the second copy: they are
/// matched as well as they can be, not exactly.
const MAX_HELD: usize = 4096;

/// The most glyphs [`Builder::replayed`] compares to the strokes held, for bounded work on
/// hostile input: beyond them, each stroke goes over the first glyph it may go over after the one
/// the stroke before it goes over.
const MAX_REPLAY_WORK: usize = 1 << 20;

/// The most objects that the masks in a mask's own art hold for the mask to be copied, such as for each
/// element of a knockout group ([`Builder::knockout_elements`]). The art of such masks is shared, so in a
/// hostile file it can be read as many more objects than were made, a multiple at every level.
const MAX_MASKS_IN_MASK: usize = 4096;

/// The most anchors that the copies of clipping paths made in one import hold together
/// ([`Builder::clip_elements`], [`Builder::pop_clip`]): a clip of a million anchors is copied once, and
/// one of a hundred some ten thousand times.
const MAX_CLIP_COPY_ANCHORS: usize = 1 << 20;

/// The most points ([`points_of`]) that the copies of soft masks made in one import hold together
/// ([`Builder::fresh_mask`]). Beyond them objects are drawn through the art read, not a copy of it. The
/// copies made to mask objects that overlap one by one ([`Builder::flush_split`]) have as many of their own.
const MAX_MASK_COPY_POINTS: usize = 1 << 20;

/// How many points take the memory of about one object, for the points of the paths drawn and of the clips
/// round art ([`objects_of_points`]), and those that mask art used by several objects does not share
/// with its copies ([`MaskCopy::unshared`]).
const POINTS_PER_OBJECT: usize = 16;

/// The most corners of opaque polygons read in one import to tell whether they hide art
/// ([`Builder::shows_below`]): beyond them they hide none.
const MAX_COVER_CORNERS: usize = 1 << 24;

/// The most open frames looked through in one import for the art below a group
/// ([`Builder::art_below`]): without enough left for all that are open, there may be some everywhere.
const MAX_BELOW_FRAMES: usize = 1 << 20;

/// The most glyphs, and other objects, measured or compared in one import to find what a glyph drawn over
/// others replaces ([`Builder::replaced_from`]), for bounded work on hostile input: past it a warning tells
/// that the glyph may show them.
const MAX_REPLACED_LOOKS: usize = 1 << 20;

/// How many points of a path are measured for one of the looks of [`MAX_REPLACED_LOOKS`].
const POINTS_A_LOOK: usize = 64;

fn is_colour_face(face: &vectorcraft_text::FontFace) -> bool {
    use skrifa::Tag;
    use skrifa::raw::TableProvider;
    let Ok(font) = skrifa::FontRef::from_index(face.metadata_data(), face.face_index()) else {
        return false;
    };
    font.colr().is_ok()
        || font.table_data(Tag::new(b"SVG ")).is_some()
        || font.table_data(Tag::new(b"CBDT")).is_some()
        || font.table_data(Tag::new(b"sbix")).is_some()
}

impl<'p> Builder<'p> {
    /// Draw type in the fonts the file embeds (the default) or not ([`crate::ImportOptions::embedded_fonts`]).
    pub(super) fn with_embedded_fonts(mut self, on: bool) -> Self {
        self.embedded_fonts = on;
        self
    }

    pub(super) fn new(next: u64, colors: Colors<'p>, text_as: TextAs, route: bool) -> Self {
        Self {
            colors,
            next,
            first: next,
            room: None,
            most_objects: max_objects().saturating_add(max_objects() / 4),
            most_outlined: MAX_OUTLINED,
            outline_room: Room::new(MAX_OUTLINED, OUTLINE_MEMORY),
            stack: vec![],
            root_groups: vec![],
            drawn: vec![],
            shared_clips: vec![],
            blend: BlendMode::Normal,
            page: Rect::ZERO,
            page_boxes: vec![],
            view: Rect::ZERO,
            seen: Rect::ZERO,
            crop_box: Rect::ZERO,
            clips: vec![],
            clip_pair: Default::default(),
            shared_pages: false,
            fits_art: false,
            shown: Default::default(),
            glyphs: KeptGlyphs::default(),
            type3_run: None,
            type3_sizes: Default::default(),
            text: None,
            text_glyphs: vec![],
            parked: vec![],
            held: vec![],
            lost: None,
            fill_pass: Default::default(),
            text_as,
            embedded_fonts: true,
            strokes_in_range: true,
            actual: Default::default(),
            images: HashMap::new(),
            image_keys: HashMap::new(),
            raster_scales: HashMap::new(),
            cmyk_keys: HashSet::new(),
            jpeg_keys: HashSet::new(),
            intent_cmyk: None,
            written_here: false,
            pdf_a_here: false,
            layer_begins: false,
            separation_paints: HashMap::new(),
            mixed_raster_declines: HashSet::new(),
            fill_overprint: (false, 0),
            fill_stroke_blends: vec![],
            opaque: HashSet::new(),
            warnings: vec![],
            fonts: HashMap::new(),
            font_names: HashMap::new(),
            families: None,
            installed_families: None,
            missing_fonts: vec![],
            file_glyphs: crate::import_fonts::FileFontGlyphs::default(),
            carried: reshaped::CarriedType::default(),
            file_fonts: HashMap::new(),
            cid_text: HashMap::new(),
            font_chars: HashMap::new(),
            matched: HashMap::new(),
            undecided: HashMap::new(),
            identified: HashMap::new(),
            forms: FormSearch::new(),
            settled: HashMap::new(),
            cells_moved: false,
            again: false,
            versions: HashMap::new(),
            mask: None,
            masked: Default::default(),
            gray_masks: HashSet::new(),
            mask_copies: HashMap::new(),
            masks: HashMap::new(),
            mapped_images: Default::default(),
            transfers_left: crate::import_transfer::MAX_READS,
            patterns: vec![],
            pattern_keys: HashMap::new(),
            cell_blends: HashMap::new(),
            opaque_cells: HashSet::new(),
            function_paints: HashMap::new(),
            function_budget: FunctionBudget::new(),
            objects_left: max_objects(),
            objects_apart: 0,
            clip_anchors_left: MAX_CLIP_COPY_ANCHORS,
            mask_points_left: MAX_MASK_COPY_POINTS,
            split_objects_left: max_objects() / 4,
            split_points_left: MAX_MASK_COPY_POINTS,
            cover_corners_left: MAX_COVER_CORNERS,
            below_frames_left: MAX_BELOW_FRAMES,
            overlap_work_left: MAX_OVERLAP_WORK,
            line_pairs_left: crate::import_reach::MAX_LINE_PAIRS,
            replaced_looks_left: MAX_REPLACED_LOOKS,
            span_art: HashMap::new(),
            open_groups: Default::default(),
            plain_groups: HashMap::new(),
            stencil_masks: HashSet::new(),
            alpha_is_shape: false,
            alpha_shapes: HashSet::new(),
            whole_blends: HashSet::new(),
            scan: Scan::default(),
            scans_repeatable: true,
            tag_at: 0,
            paint_at: 0,
            aligned: true,
            route,
            unsure: false,
            marked: vec![],
            mixed: HashMap::new(),
            whole_clips: HashMap::new(),
            nested: 0,
            image_scope: None,
            white_images: false,
            keeps_cells: false,
            last_fill: None,
            lines: HashMap::new(),
            pages: Default::default(),
            line_outlines: true,
            outlined: 0,
            art_size: ArtSize::default(),
            outlined_lines: HashMap::new(),
        }
    }

    /// Whether this is the first reading of the pages and repeating the work it spent fits within the import's
    /// budgets.
    pub(super) fn can_read_again(&self) -> bool {
        !self.again
            && self.scans_repeatable
            && self.function_budget.can_read_again()
            && self.mapped_images.can_read_again()
            && self.transfers_left >= crate::import_transfer::MAX_READS.div_ceil(2)
            && self.clip_anchors_left >= MAX_CLIP_COPY_ANCHORS.div_ceil(2)
            && self.mask_points_left.min(self.split_points_left) >= MAX_MASK_COPY_POINTS.div_ceil(2)
            && self.cover_corners_left >= MAX_COVER_CORNERS.div_ceil(2)
            && self.below_frames_left >= MAX_BELOW_FRAMES.div_ceil(2)
            && self.line_pairs_left >= crate::import_reach::MAX_LINE_PAIRS.div_ceil(2)
            && self.outlined <= self.most_outlined / 2
    }

    /// The id of the next object. Without memory for more objects than one chunk of the file may make,
    /// nothing more is added to the art ([`Self::out_of_memory`]).
    pub(super) fn id(&mut self) -> NodeId {
        let id = NodeId(self.next);
        self.next += 1;
        self.out_of_memory();
        id
    }

    /// Allocates an ID for an optional group of finished art and spends one object on success.
    /// Returns `None` if the group cannot fit, preserving the import's memory and object budgets.
    pub(super) fn group_id(&mut self) -> Option<NodeId> {
        (self.take_objects(1) == 1).then(|| self.id())
    }

    /// Reserves up to `wanted` optional objects, returning zero if the reservation exceeds available memory.
    pub(super) fn take_objects(&mut self, wanted: usize) -> usize {
        let count = wanted.min(self.objects_left);
        if count == 0 {
            return 0;
        }
        let before = (self.room, self.objects_left, self.split_objects_left);
        if self.out_of_memory_for(count) {
            (self.room, self.objects_left, self.split_objects_left) = before;
            return 0;
        }
        self.objects_left -= count;
        count
    }

    /// Checks the memory for the objects past those of one chunk: the ones made, or the ones counted against
    /// the import's objects where those are more, as the uses of a mask that share its art are copies of it in
    /// the document ([`Self::fresh_mask`]). Whether the memory ran out, so that some of the art is missing.
    pub(super) fn out_of_memory(&mut self) -> bool {
        self.out_of_memory_for(0)
    }

    /// Checks the memory for `objects` more objects before making them.
    fn out_of_memory_for(&mut self, objects: usize) -> bool {
        let Some(room) = &mut self.room else { return false };
        let made = usize::try_from(self.next.saturating_sub(self.first)).unwrap_or(usize::MAX);
        let left = self.objects_left.saturating_add(self.split_objects_left);
        let full = room.check(made.max(self.most_objects.saturating_sub(left)).saturating_add(objects)).is_err();
        if full {
            (self.objects_left, self.split_objects_left) = (0, 0);
        }
        full
    }

    /// Checks whether another outline may be made and whether there is memory for its `points`.
    pub(super) fn outlines_fit(&mut self, points: usize) -> Result<(), &'static str> {
        if self.outlined >= self.most_outlined {
            return Err(MEAN_WEIGHTS);
        }
        if self.most_outlined > MAX_OUTLINED {
            self.outline_room.check(self.outlined.saturating_add(points)).map_err(|_| MEAN_WEIGHTS_MEMORY)?;
        }
        Ok(())
    }

    /// Allows the import the objects and the outlines of lines of one chunk for each of the file's `chunks`.
    pub(super) fn in_chunks(mut self, chunks: Chunks) -> Self {
        self.most_outlined = chunks.count(MAX_OUTLINED);
        self.objects_left = chunks.count(max_objects());
        self.split_objects_left = self.objects_left / 4;
        self.most_objects = self.objects_left.saturating_add(self.split_objects_left);
        self.room = (chunks != Chunks::default()).then(|| Room::new(max_objects(), OBJECT_MEMORY));
        self
    }

    /// Makes a deep copy of `node` with fresh ids after [`Self::fresh_mask`] checks memory for the whole copy.
    fn reid(&mut self, node: &Node) -> Option<Node> {
        // Each copy counts against the import's objects.
        self.objects_left = self.objects_left.saturating_sub(1);
        let id = self.id();
        if self.room.as_ref().is_some_and(Room::is_full) {
            return None;
        }
        let mut n = node.clone();
        n.id = id;
        if let Some(ch) = n.children_mut() {
            let old = std::mem::take(ch);
            *ch = old.iter().map(|c| self.reid(c).map(Arc::new)).collect::<Option<Vec<_>>>()?;
        }
        if let Some(m) = n.extras_if_any().and_then(|e| e.mask.clone()) {
            n.extras_mut().mask = Some(Box::new(self.copied_mask(*m)?));
        }
        Some(n)
    }

    /// Copies the art of `m` with fresh ids if there is memory for it.
    fn copied_mask(&mut self, mut m: OpacityMask) -> Option<OpacityMask> {
        m.art = Arc::new(self.reid(&m.art)?);
        Some(m)
    }

    /// Gives the art of `m` fresh ids so that a mask read once can mask several objects. When
    /// [`MAX_MASK_COPY_POINTS`] is spent, the mask shares its art until the document gives each object
    /// a fresh id ([`vectorcraft_doc::Document::fix_next_id`]). The objects and their [`MaskCopy::unshared`]
    /// points count toward the object budget. Returns `None` when memory runs out.
    fn fresh_mask(&mut self, m: OpacityMask) -> Option<OpacityMask> {
        if self.out_of_memory() {
            return None;
        }
        let copy = self.mask_copy(&m);
        let Some(left) = self.mask_points_left.checked_sub(copy.points) else {
            let objects = copy.objects_of_shared();
            if self.out_of_memory_for(objects) {
                return None;
            }
            self.objects_left = self.objects_left.saturating_sub(objects);
            return Some(m);
        };
        if self.out_of_memory_for(copy.objects) {
            return None;
        }
        self.mask_points_left = left;
        self.copied_mask(m)
    }

    /// How many of the import's objects so many uses of a mask take ([`Self::fresh_mask`]), one copied as
    /// `copy`: those there are points left for are copies.
    fn objects_of_uses(&self, copy: MaskCopy, uses: usize) -> usize {
        let copies = self.mask_points_left.checked_div(copy.points).map_or(uses, |room| room.min(uses));
        let shared = copy.objects_of_shared().saturating_mul(uses - copies);
        copy.objects.saturating_mul(copies).saturating_add(shared)
    }

    /// What a copy of `m` holds, counted once for its art.
    fn mask_copy(&mut self, m: &OpacityMask) -> MaskCopy {
        if let Some(copy) = self.mask_copies.get(&m.art.id) {
            return *copy;
        }
        let copy = MaskCopy::of(&m.art, &self.mask_copies);
        self.mask_copies.insert(m.art.id, copy);
        copy
    }

    pub(super) fn warn(&mut self, w: &str) {
        if !self.warnings.iter().any(|x| x == w) {
            self.warnings.push(w.to_string());
        }
    }

    /// The next page draws on `artboard` and shows in its crop box `shown`; `ai_boxes`: its boxes
    /// there when it is a page of a `.ai`. Gives the area the interpreter is to draw. The art of a
    /// `.ai` past the artboard opens (#646), so its area is wider: the interpreter leaves out a clip
    /// that covers all it draws, and one just larger than the artboard still cuts that art (#14127).
    pub(super) fn place_page(&mut self, artboard: Rect, shown: Rect, ai_boxes: Option<[Rect; 4]>) -> Rect {
        self.page = artboard;
        self.clips.clear();
        self.view = if ai_boxes.is_some() { artboard.inflate(AI_VIEW, AI_VIEW) } else { artboard };
        self.seen = self.view.union(shown);
        self.crop_box = shown;
        self.page_boxes = ai_boxes.map(Vec::from).unwrap_or_default();
        self.view
    }

    pub(super) fn begin_page(&mut self, scan: Scan<'p>) {
        self.scans_repeatable &= scan.form_content <= crate::import_scan::form_content_limit() / 2;
        self.stack = vec![Frame::new(FrameKind::Root)];
        self.root_groups.clear();
        self.layer_begins = false;
        self.open_groups = Default::default();
        self.plain_groups.clear();
        self.whole_clips.clear();
        self.alpha_is_shape = false;
        self.alpha_shapes.clear();
        self.whole_blends.clear();
        self.blend = BlendMode::Normal;
        self.fill_overprint = (false, 0);
        self.fill_stroke_blends.clear();
        self.shown = Default::default();
        self.glyphs = KeptGlyphs::default();
        self.type3_run = None;
        self.text = None;
        self.text_glyphs.clear();
        self.parked.clear();
        self.held.clear();
        self.lost = None;
        self.fill_pass.clear();
        self.mask = None;
        self.masked = Default::default();
        self.marked.clear();
        self.actual = Default::default();
        (self.scan, self.tag_at, self.aligned, self.paint_at) = (scan, 0, true, 0);
        if self.scan.incomplete_indexed_images {
            self.warn(crate::import_image::INCOMPLETE_INDEXED);
        }
        if self.scan.external_data {
            self.warn(crate::import_image::EXTERNAL_DATA);
        }
        if self.scan.unbound_type3_mixed_images {
            self.warn("mixed DeviceN plates in Type 3 glyph images could not be preserved");
        }
        if self.scan.overprints && self.scan.zero_mode {
            self.warn(OVERPRINT_ZERO_MODE);
        }
    }

    /// Whether the path the interpreter draws now (a fill or a stroke, each counted) overprints. It
    /// takes the path's turn in the page's walk.
    pub(super) fn path_overprint(&mut self) -> bool {
        if self.nested > 0 {
            return false;
        }
        self.paint_at += 1;
        self.scan.overprints && self.scan.paints.get(self.paint_at - 1).copied().unwrap_or(false)
    }

    /// Whether the image the interpreter draws now, colorized by `paint`, overprints: its fill
    /// overprint, as the interpreter reported it for this image. Off in a nested reading, as for
    /// paths. A process color (one without a swatch) overprinting in mode 0 is reported as paths
    /// are ([`OVERPRINT_ZERO_MODE`]).
    pub(super) fn image_overprint(&mut self, paint: &Paint) -> bool {
        let (on, mode) = self.fill_overprint;
        if !on || self.nested > 0 {
            return false;
        }
        if mode == 0 && matches!(paint, Paint::Solid { swatch: None, .. }) {
            self.warn(OVERPRINT_ZERO_MODE);
        }
        true
    }

    /// What the interpreter draws now, as the page's walk counts it: the path whose turn comes
    /// next, or the `text` before it. `None` in a nested reading, which the walk doesn't follow.
    pub(super) fn walked(&self, text: bool) -> Option<Walked> {
        (self.nested == 0).then_some(if text { Walked::Text(self.paint_at) } else { Walked::Path(self.paint_at) })
    }

    /// Whether the glyph the interpreter draws now (its fill, or its `stroke`) overprints.
    pub(super) fn glyph_overprint(&mut self, stroke: bool) -> bool {
        if self.nested > 0 || !self.scan.overprints {
            return false;
        }
        match self.scan.texts.get(self.paint_at) {
            Some(TextOverprint::All { fill, stroke: s }) => *if stroke { s } else { fill },
            Some(TextOverprint::Mixed) => {
                self.warn(super::note_kind::TEXT_OVERPRINT_UNREAD);
                false
            }
            _ => false,
        }
    }

    /// The page's art, split by optional content group (in the order they first paint). `drawn` keeps the
    /// order of the art of several groups.
    pub(super) fn end_page(&mut self) -> Vec<(Option<usize>, Vec<Arc<Node>>)> {
        let mut children = self.close_frames();
        // The interpreter drew another number of paths than the file was read to paint: which
        // of them overprint can't be trusted. An image's overprint comes from the interpreter
        // itself, so it stays.
        if self.scan.overprints && self.paint_at != self.scan.paints.len() {
            children.iter_mut().for_each(vectorcraft_doc::overprint::clear_paint_overprints);
            self.clear_spacing_overprints(&children);
            self.warn(OVERPRINT_UNREAD);
        }
        let groups = std::mem::take(&mut self.root_groups);
        let mut parts: Vec<(Option<usize>, Vec<Arc<Node>>)> = vec![];
        // Thousands of groups: find each one's part by index.
        let mut at: HashMap<Option<usize>, usize> = HashMap::new();
        self.drawn.clear();
        for (n, g) in children.into_iter().zip(groups.into_iter().chain(std::iter::repeat(None))) {
            self.drawn.push((g, n.id));
            let i = *at.entry(g).or_insert_with(|| {
                parts.push((g, vec![]));
                parts.len() - 1
            });
            if let Some((_, v)) = parts.get_mut(i) {
                v.push(n);
            }
        }
        if parts.len() < 2 {
            self.drawn.clear();
        }
        parts
    }

    /// The lines of type in `nodes` knock out in the runs that they are spaced again from too
    /// ([`LineFacts::respace`]).
    fn clear_spacing_overprints(&mut self, nodes: &[Arc<Node>]) {
        let mut left: Vec<&Arc<Node>> = nodes.iter().collect();
        while let Some(n) = left.pop() {
            left.extend(n.children().into_iter().flatten());
            let Some(spacing) = self.lines.get_mut(&n.id).and_then(|facts| facts.respace.as_deref_mut()) else { continue };
            for r in &mut spacing.runs {
                (r.style.overprint_fill, r.style.overprint_stroke) = (false, false);
            }
        }
    }

    /// Finish the open runs and frames → the root frame's children.
    fn close_frames(&mut self) -> Vec<Arc<Node>> {
        self.flush();
        while self.stack.len() > 1 {
            self.pop_frame();
        }
        self.stack.pop().map(|f| f.children).unwrap_or_default()
    }

    /// The group art drawn now belongs to (the innermost marked as one).
    pub(super) fn current_group(&self) -> Option<usize> {
        self.marked.last().and_then(|(_, current)| *current)
    }

    /// The open clip or form goes to the layer of `group`, the first optional content group in it
    /// whose art is drawn: on a layer that is off, the art drawn in it would be hidden.
    pub(super) fn claim_frame(&mut self, group: Option<usize>) {
        let group = group.filter(|g| !self.scan.undrawn.contains(g));
        if self.stack.len() > 1
            && let Some(f) = self.stack.last_mut()
        {
            f.group = f.group.or(group);
        }
    }

    /// The layer that art drawn in no optional content group goes to when the clip or form round it
    /// ends: that of `group`, the frame's own, or the current one, so that it keeps its place among
    /// the art there. Not one that is hidden or doesn't print, which would hide it or leave it out
    /// of prints: then it stays outside the groups.
    fn shown_group(&self, group: Option<usize>) -> Option<usize> {
        group.or_else(|| self.current_group()).filter(|g| self.shows(Some(*g)) == Shows::Printed)
    }

    /// Where the art drawn in `group` shows, by its layer. Art whose layer can't be told goes to a
    /// hidden one.
    fn shows(&self, group: Option<usize>) -> Shows {
        match group {
            Some(g) if g == UNSORTED || self.scan.hidden.contains(&g) => Shows::Nowhere,
            Some(g) if self.scan.withheld.contains(&g) => Shows::OnScreen,
            _ => Shows::Printed,
        }
    }

    /// The group that a clip or form kept as one object goes to: `group`, its own, else
    /// [`Self::shown_group`]. `drawn`: the group each object in it was drawn in. When `group` or one
    /// of them is on a layer that is hidden or doesn't print, it goes to the first of the layers of
    /// its art that shows most, so that art still shows and prints.
    fn frame_group(&self, group: Option<usize>, drawn: &[Option<usize>]) -> Option<usize> {
        let rest = self.shown_group(group);
        if drawn.iter().chain([&group]).all(|g| self.shows(*g) == Shows::Printed) {
            return group.or(rest);
        }
        drawn.iter().copied().min_by_key(|g| (self.shows(*g), g.is_none())).flatten().or(rest)
    }

    /// Whether `art`, each drawn in its group of `drawn`, is on layers that don't all show alike
    /// ([`Self::shows`]), also inside its groups of [`Self::mixed`].
    fn is_mixed(&self, art: &[Arc<Node>], drawn: &[Option<usize>]) -> bool {
        drawn.windows(2).any(|g| self.shows(g[0]) != self.shows(g[1])) || art.iter().any(|n| self.mixed.contains_key(&n.id))
    }

    /// Note the clip group `n`, or one of [`Self::plain_groups`], whose art was drawn in the groups
    /// `drawn`, when its art is mixed ([`Self::is_mixed`]): [`Self::split_mixed`] takes a clip group
    /// apart if it reaches the page.
    fn note_mixed(&mut self, n: &mut Node, drawn: Vec<Option<usize>>) {
        let art = art_of(n);
        if !self.is_mixed(art, &drawn) {
            return;
        }
        let depth = art.iter().filter_map(|c| self.mixed.get(&c.id)).map(|m| m.depth + 1).max().unwrap_or_default();
        if depth > MAX_NESTING {
            self.keep_whole(art, &drawn);
            return;
        }
        let nested = art.iter().filter_map(|c| self.mixed.get(&c.id)).flat_map(|m| m.ways.iter().copied());
        let mut ways: Vec<Shows> = drawn.iter().map(|g| self.shows(*g)).chain(nested).collect();
        ways.sort_unstable();
        ways.dedup();
        self.mixed.insert(n.id, MixedClip { drawn, depth, ways });
    }

    /// Keep `art`, each drawn in its group of `drawn`, in one object on the layer of
    /// [`Self::frame_group`], when it is mixed ([`Self::is_mixed`]): its art on hidden layers is
    /// hidden, also inside its groups of [`Self::mixed`]. The import warns about that art, and about
    /// art that prints there but not on its own layer.
    fn keep_whole(&mut self, art: &mut [Arc<Node>], drawn: &[Option<usize>]) {
        if !self.is_mixed(art, drawn) {
            return;
        }
        let shows: Vec<Shows> = drawn.iter().map(|g| self.shows(*g)).collect();
        for (n, _) in art.iter_mut().zip(&shows).filter(|(_, s)| **s == Shows::Nowhere) {
            Arc::make_mut(n).visible = false;
        }
        if shows.contains(&Shows::Printed) && shows.contains(&Shows::OnScreen) {
            self.warn(WITHHELD_ART_PRINTS);
        }
        if shows.contains(&Shows::Nowhere) && shows.iter().any(|s| *s != Shows::Nowhere) {
            self.warn(HIDDEN_ART_MOVED);
        }
        for n in art {
            if let Some(m) = self.mixed.remove(&n.id) {
                self.keep_whole(art_of(Arc::make_mut(n)), &m.drawn);
            }
        }
    }

    /// `n`, drawn in `group`, or when it is a clip group that [`Self::note_mixed`] noted, a clip
    /// group for each way its art shows ([`Self::shows`]), in the order each is first drawn. Each
    /// comes with the group whose layer it goes to. Any other group noted stays one object.
    fn split_mixed(&mut self, mut n: Arc<Node>, group: Option<usize>) -> Vec<(Arc<Node>, Option<usize>)> {
        let Some(MixedClip { drawn, ways, .. }) = self.mixed.remove(&n.id) else { return vec![(n, group)] };
        // The most groups there can be after the first.
        let more = ways.len().saturating_sub(1);
        let path = if let NodeKind::Group { children, clip: true } = &n.kind { children.first() } else { None };
        let anchors = path.map(|path| path.path_data().map_or(0, PathData::anchor_count));
        // The groups after the first are ones the file doesn't draw, so each counts as two objects, the
        // group and its copy of the clipping path, and the anchors of that copy count.
        let left = anchors.and_then(|anchors| {
            let anchors = self.clip_anchors_left.checked_sub(anchors.checked_mul(more)?)?;
            Some((self.objects_left.checked_sub(2 * more)?, anchors))
        });
        let Some(left) = left else {
            self.keep_whole(art_of(Arc::make_mut(&mut n)), &drawn);
            return vec![(n, group)];
        };
        (self.objects_left, self.clip_anchors_left) = left;
        let mut first = Arc::unwrap_or_clone(n);
        let mut art = first.children_mut().map(std::mem::take).unwrap_or_default().into_iter();
        let Some(clip) = art.next() else { return vec![] };
        let mut parts: Vec<(Shows, Option<usize>, Vec<Arc<Node>>)> = vec![];
        for (child, g) in art.zip(drawn) {
            for (child, g) in self.split_mixed(child, g) {
                let shows = self.shows(g);
                match parts.iter_mut().find(|(s, ..)| *s == shows) {
                    Some((.., art)) => art.push(child),
                    None => parts.push((shows, if self.shows(group) == shows { group } else { g }, vec![child])),
                }
            }
        }
        let unused = (more + 1).saturating_sub(parts.len());
        self.objects_left += 2 * unused;
        self.clip_anchors_left += unused * anchors.unwrap_or_default();
        let mut split = Vec::with_capacity(parts.len());
        for (i, (_, group, art)) in parts.into_iter().enumerate() {
            let (mut n, mut clip) = (first.clone(), clip.clone());
            if i > 0 {
                n.id = self.id();
                Arc::make_mut(&mut clip).id = self.id();
            }
            if let Some(children) = n.children_mut() {
                *children = std::iter::once(clip).chain(art).collect();
            }
            split.push((Arc::new(n), group));
        }
        split
    }

    /// Add `n` to the open frame; `group`: the optional content group it was drawn in, if it
    /// knows one (else the current one).
    fn emit(&mut self, n: Arc<Node>, group: Option<usize>) {
        self.emit_in(n, group.or_else(|| self.current_group()));
    }

    /// Add `n`, drawn in `group` (`None`: outside every optional content group), to the open frame.
    fn emit_in(&mut self, n: Arc<Node>, group: Option<usize>) {
        if self.stack.len() == 1 {
            let split = self.split_mixed(n, group);
            let Some(f) = self.stack.last_mut() else { return };
            for (n, g) in split {
                f.children.push(n);
                self.root_groups.push(g);
            }
            return;
        }
        let Some(f) = self.stack.last_mut() else { return };
        f.children.push(n);
        // A frame's art goes where its first art was drawn (a clip can end in a later group).
        f.child_groups.push(group);
        f.group = f.group.or(group);
    }

    /// Add `n`, drawn now, to the art, after the glyphs kept as outlines before it: left out (with a
    /// warning) once the import's objects are spent ([`TOO_MANY_OBJECTS`]). A group is one painted object
    /// too, such as a gradient cut at its ends, the patches of a mesh or glyphs that replace each other.
    /// The opacity mask of an image or of an image mask is one object more, and without room for both
    /// neither is added. `n` takes the blend mode of the graphics state, and its art has none.
    pub(super) fn push_node(&mut self, mut n: Node) {
        self.write_glyphs();
        let objects = 1 + usize::from(n.extras().mask.is_some());
        let Some(left) = self.objects_left.checked_sub(objects) else {
            self.lines.remove(&n.id);
            self.pages.round_strokes.remove(&n.id);
            self.warn(TOO_MANY_OBJECTS);
            return;
        };
        self.objects_left = left;
        if self.blend != BlendMode::Normal {
            n.blend = self.blend;
        }
        self.note_alpha_shape(n.id);
        if self.mask.is_some() {
            self.push_masked(n);
        } else {
            self.emit(Arc::new(n), None);
        }
    }

    /// Keep the object `id`, drawn now, as one of [`Self::alpha_shapes`] if it is one.
    fn note_alpha_shape(&mut self, id: NodeId) {
        if self.alpha_is_shape && self.open_groups.in_knockout() {
            self.alpha_shapes.insert(id);
        }
    }

    /// Add `n` to the art drawn through the soft mask of the graphics state, which applies to each object
    /// on its own (ISO 32000-1, 11.6.4.3 and 11.6.5): an object shows what a see-through one drawn over it
    /// leaves. Objects apart from each other look the same with one mask on their group, and so do all of
    /// them under a mask that is only black and white. An object that may paint over an earlier one under
    /// another mask starts a run of its own instead, which takes a copy of the mask. The type right before it
    /// that may be one element with it goes along: it lies over none of the others.
    fn push_masked(&mut self, n: Node) {
        if let Some(copy) = self.gray_mask() {
            let boxes = self.masked.unmeasured().iter().filter_map(|n| Some((self.reach(n)?, self.of_text(n)))).collect();
            self.masked.measure(boxes);
            let text = self.of_text(&n);
            if self.reach(&n).is_some_and(|r| self.masked.meets(r, text)) {
                if self.has_split_room(copy.objects.saturating_add(1), copy.points) {
                    let art = &self.masked.art;
                    let at = art.len() - art.iter().rev().take_while(|n| self.of_text(n).may_be_with(text)).count();
                    let along = self.masked.art.split_off(at);
                    self.flush_split();
                    self.masked.art = along;
                } else {
                    self.warn(MASK_SHARED);
                }
            }
        }
        self.masked.art.push(Arc::new(n));
    }

    /// What a copy of the soft mask of the graphics state holds, when what it masks can show what is below
    /// it at part of its strength. `None`: there is no such mask, or the art of a type 3 glyph is read,
    /// which is one object.
    fn gray_mask(&self) -> Option<MaskCopy> {
        match self.next_mask()?.as_ref() {
            MaskSpec::Mask(m) if !self.in_type3_glyph() && self.gray_masks.contains(&m.art.id) => self.mask_copies.get(&m.art.id).copied(),
            _ => None,
        }
    }

    /// Is the art of a type 3 glyph read?
    fn in_type3_glyph(&self) -> bool {
        matches!(self.image_scope, Some(crate::import_scan::ImageScope::Type3(_)))
    }

    /// The text object of `n`.
    fn of_text(&self, n: &Node) -> OfText {
        let Some(line) = self.lines.get(&n.id) else { return OfText::No };
        match (line.knockout_object, line.apart) {
            (Some(object), _) => OfText::Object(object),
            (None, Some(apart)) => OfText::Apart(apart),
            (None, None) => OfText::Untold,
        }
    }

    /// Do a fill and a stroke of one path, drawn by an operator each in one blend mode, each have it in the
    /// object they join in? Straight in a knockout group the stroke replaces the fill, and the object has
    /// the mode: the operator that does both is such a group too (ISO 32000-1, 11.7.4.4). So it has further
    /// in a knockout group, where only the mode of an element reaches the art below, in a type 3 glyph, which
    /// is one object, in the cell of a pattern, whose mode goes to what the pattern paints
    /// ([`shared_cell_blend`]), and in a file this app wrote, which draws an object with the mode so.
    pub(super) fn blends_rows(&self) -> bool {
        let in_cell = matches!(self.image_scope, Some(crate::import_scan::ImageScope::Pattern(_)));
        !(self.open_groups.in_knockout() || self.written_here || in_cell || self.in_type3_glyph())
    }

    /// Is there room for so many more objects and points that are made only to mask objects that overlap
    /// one by one? They have limits of their own, so they take nothing from the art the file still draws.
    fn has_split_room(&self, objects: usize, points: usize) -> bool {
        objects <= self.split_objects_left && points <= self.split_points_left
    }

    /// Does the soft mask of the graphics state apply to a fill and a stroke of one path one after the
    /// other, so that it shows? Gives the objects and points it takes to keep the stroke apart: the stroke,
    /// and for a mask that is not one opacity a copy of it and a group ([`Self::flush_split`]). Straight in
    /// a knockout group the stroke replaces the fill either way, a type 3 glyph is one object, and the
    /// stroke can join the fill under an opaque mask or one that is only black and white.
    fn stroke_split(&self) -> Option<(usize, usize)> {
        if self.open_groups.draws_elements() || self.in_type3_glyph() {
            return None;
        }
        match self.mask.as_deref()? {
            MaskSpec::Opacity(a) => (*a < 0.999).then_some((1, 0)),
            MaskSpec::Mask(_) => self.gray_mask().map(|copy| (copy.objects.saturating_add(2), copy.points)),
        }
    }

    /// Does a stroke drawn over the fill of its own path by an operator of its own stay an object of its
    /// own, as the soft mask of the graphics state applies to the two one after the other
    /// ([`Self::stroke_split`])? One the import has no room to mask alone joins the fill.
    pub(super) fn masks_stroke_apart(&self) -> bool {
        self.stroke_split().is_some_and(|(objects, points)| self.has_split_room(objects, points))
    }

    /// The object of a stroke kept apart from its fill ([`Self::masks_stroke_apart`]), pushed next, counts
    /// with the copies made to mask objects one by one and not with the art of the file.
    pub(super) fn count_split_stroke(&mut self) {
        if let Some(left) = self.split_objects_left.checked_sub(1) {
            self.split_objects_left = left;
            self.objects_left = self.objects_left.saturating_add(1);
        }
    }

    /// A stroke joined the fill of its path: warns when only the limits of the import kept it from a mask
    /// of its own ([`Self::masks_stroke_apart`]).
    pub(super) fn warn_shared_mask(&mut self) {
        if self.stroke_split().is_some() {
            self.warn(MASK_SHARED);
        }
    }

    /// Keeps the soft mask `spec`, read now, as one that is not only black and white if it is one.
    fn note_gray(&mut self, spec: &MaskSpec) {
        if let MaskSpec::Mask(m) = spec
            && !is_black_and_white(&m.art)
        {
            self.gray_masks.insert(m.art.id);
            self.mask_copy(m);
        }
    }

    /// Finish the open glyph runs, type 3 runs and the art drawn through the current soft mask.
    pub(super) fn flush(&mut self) {
        self.flush_type3();
        self.flush_text();
        self.flush_masked();
    }

    /// Finish the open Type 3 font text run as a named group `<g>`.
    pub(super) fn flush_type3(&mut self) {
        if let Some(run) = self.type3_run.take()
            && !run.nodes.is_empty()
        {
            let Some(left) = self.objects_left.checked_sub(1) else {
                self.warn(super::entry::TOO_MANY_OBJECTS);
                return;
            };
            self.objects_left = left;
            let mut g = Node::group(self.id(), run.nodes);
            g.name = Some("<g>".to_string());
            self.emit(Arc::new(g), run.group);
        }
    }

    /// Add nodes from an interpreted Type 3 glyph to the current Type 3 run. Straight in a knockout
    /// group, the art of one glyph is one element, and goes in a group of [`Self::plain_groups`] when
    /// its objects may show through each other.
    pub(super) fn push_type3_nodes(&mut self, mut nodes: Vec<Arc<Node>>) {
        if nodes.is_empty() {
            return;
        }
        if self.open_groups.draws_elements()
            && self.shows_through_itself(&nodes)
            && let Some(left) = self.objects_left.checked_sub(1)
        {
            self.objects_left = left;
            open_blended_glyphs(&mut nodes);
            let mut glyph = Node::group(self.id(), nodes);
            glyph.knockout = Knockout::Off;
            self.plain_groups.insert(glyph.id, vec![None; glyph.children().map_or(0, Vec::len)]);
            nodes = vec![Arc::new(glyph)];
        }
        let group = self.current_group();
        if let Some(run) = &mut self.type3_run {
            if run.group != group {
                self.flush_type3();
                self.type3_run = Some(super::state::Type3Run { nodes, group });
            } else {
                run.nodes.extend(nodes);
            }
        } else {
            self.type3_run = Some(super::state::Type3Run { nodes, group });
        }
    }

    /// Add the art `nodes` of a Type 3 glyph of a span with replacement text, read when the glyph was
    /// drawn, over the type and the art before it.
    pub(super) fn place_type3_art(&mut self, nodes: Vec<Arc<Node>>) {
        self.finish_text();
        self.flush_masked();
        self.push_type3_nodes(nodes);
    }

    /// The art that glyph `t3` of a Type 3 font draws in `paint`. `transforms`: those of the page and of
    /// the glyph. `None` when nested too deeply.
    pub(super) fn type3_art<'a>(
        &mut self,
        t3: &craft::pdf::interpret::font::Type3Glyph<'a>,
        [transform, glyph_transform]: [Affine; 2],
        paint: &craft::pdf::interpret::Paint<'a>,
    ) -> Option<Vec<Arc<Node>>> {
        let scope = Some(crate::import_scan::ImageScope::Type3(craft::pdf::interpret::CacheKey::cache_key(t3)));
        self.nested(self.page, self.next_blend(), scope, |b| t3.interpret(b, transform, glyph_transform, paint))
    }

    /// [`Self::flush_masked`] where only an overlap ends the run ([`Self::push_masked`]): the copy of the
    /// mask counts against the limits of such copies ([`Self::has_split_room`]), and so does the group that
    /// the run may need.
    fn flush_split(&mut self) {
        self.split_objects_left = self.split_objects_left.saturating_sub(1);
        self.swap_split_limits();
        self.flush_masked();
        self.swap_split_limits();
    }

    fn swap_split_limits(&mut self) {
        std::mem::swap(&mut self.objects_left, &mut self.split_objects_left);
        std::mem::swap(&mut self.mask_points_left, &mut self.split_points_left);
    }

    /// The art drawn through the graphics state's soft mask since the last run of it ended
    /// ([`Self::push_masked`]), as one masked object.
    fn flush_masked(&mut self) {
        let art = std::mem::take(&mut self.masked).art;
        if art.is_empty() {
            return;
        }
        let Some(spec) = self.mask.clone() else {
            art.into_iter().for_each(|n| self.emit(n, None));
            return;
        };
        match spec.as_ref() {
            // Each object is drawn through the mask on its own.
            MaskSpec::Opacity(a) => {
                for mut n in art {
                    Arc::make_mut(&mut n).opacity *= a;
                    self.emit(n, None);
                }
            }
            MaskSpec::Mask(m) => {
                let Some(m) = self.fresh_mask(m.clone()) else { return };
                let node = match <[Arc<Node>; 1]>::try_from(art) {
                    Ok([one]) if one.extras().mask.is_none() => self.masked_object(Arc::unwrap_or_clone(one), m),
                    Ok([one]) => self.masked_group(vec![one], m),
                    Err(all) => self.masked_group(all, m),
                };
                self.note_alpha_shape(node.id);
                self.emit(Arc::new(node), None);
            }
        }
    }

    /// `one` drawn through `mask`, when the mask is only the opacity of its gradient's stops
    /// ([`fold_stop_opacity`]): it covers all of `one`, so its own shape hides none of it. Not over other art
    /// of a knockout group: the opacity of a stop lessens what the object knocks out, and its opacity mask
    /// does not. The color settings that weigh the mask's inks are noted only where the mask folds.
    fn stop_opacity(&mut self, one: &Node, mask: &OpacityMask) -> Option<Node> {
        // Whether the mask folds doesn't depend on the color settings that weigh its inks.
        let folded = fold_stop_opacity(one, mask)?;
        // The clips still open cut `one` too.
        let clips = self.stack.iter().rev().filter_map(|f| match &f.kind {
            FrameKind::Clip(clip, _) => Some(&**clip),
            _ => None,
        });
        if !super::cover::covers(&mask.art, one, clips.take(MAX_NESTED as usize), self.page, &self.page_boxes) {
            return None;
        }
        if self.is_over_art(one) {
            return None;
        }
        match self.colors.mask_inks(&mask.art, &self.images) {
            Some(inks) => weighing(Some(inks), || fold_stop_opacity(one, mask)),
            None => Some(folded),
        }
    }

    /// The object `n` drawn through `mask`. A mask that is a gradient's opacity goes into its stops
    /// ([`Self::stop_opacity`]).
    fn masked_object(&mut self, n: Node, mask: OpacityMask) -> Node {
        match self.stop_opacity(&n, &mask) {
            Some(mut folded) => {
                note_added_stops(&n, &mut folded, &mut self.colors);
                folded
            }
            None => n.with_mask(Some(Box::new(mask))),
        }
    }

    /// May `n`, drawn now, be over other art of the knockout groups open now?
    fn is_over_art(&mut self, n: &Node) -> bool {
        self.open_groups.in_knockout() && self.reach(n).is_some_and(|r| self.art_below().meets(r))
    }

    /// A group with `mask` of the objects `art` drawn through it. Straight in a knockout group each of them
    /// is an element, so the group is a knockout group of these where art below them may show, and an
    /// object alone in it leaves it its opacity.
    fn masked_group(&mut self, mut art: Vec<Arc<Node>>, mask: OpacityMask) -> Node {
        let (mut opacity, mut knockout) = (1.0, Knockout::Neutral);
        if self.open_groups.draws_elements() {
            if art.len() == 1 {
                opacity = take_lone_opacity(&mut art);
            } else if self.lets_art_show(&art) {
                self.keep_mixed_blends(&art, None, None);
                art = self.knockout_elements(art, 0);
                knockout = Knockout::On;
            }
        }
        let mut g = Node::group(self.id(), art);
        (g.opacity, g.knockout) = (opacity, knockout);
        g.extras_mut().mask = Some(Box::new(mask));
        g
    }

    /// May an object of `art`, drawn now, show an earlier one of it or other art of the knockout groups
    /// open now?
    fn lets_art_show(&mut self, art: &[Arc<Node>]) -> bool {
        if self.shows_through_itself(art) {
            return true;
        }
        let (below, mut shows) = (self.art_below(), false);
        self.painted_objects(art, None, 0, &mut |n, r| shows = shows || (below.meets(r) && !hides_all_below(n)));
        shows
    }

    /// Charges the points of a path, leaving one object for the path itself. If a nonzero charge
    /// would leave no room for the path, warns and returns `false` without spending anything.
    pub(super) fn charge(&mut self, objects: usize) -> bool {
        self.charge_beside(objects, 0)
    }

    /// [`Self::charge`] that leaves room for `others` too, the objects that wait to be pushed.
    fn charge_beside(&mut self, objects: usize, others: usize) -> bool {
        if objects > 0 && self.objects_left < objects.saturating_add(others).saturating_add(1) {
            self.warn(TOO_MANY_OBJECTS);
            return false;
        }
        self.objects_left -= objects;
        true
    }

    /// Frees `objects` that were counted for art the import doesn't keep, unless the memory ran out: then
    /// nothing more comes in.
    pub(super) fn give_back(&mut self, objects: usize) {
        if !self.room.as_ref().is_some_and(Room::is_full) {
            self.objects_left = self.objects_left.saturating_add(objects);
        }
    }

    /// [`Self::push_node`] for the path `n` that the file draws, whose points count too.
    pub(super) fn push_path(&mut self, n: Node) {
        if self.charge(objects_of_path(&n)) {
            self.push_node(n);
        }
    }

    /// The frame of a clip to `path`, whose points count toward the import's objects unless it ends with
    /// no art in it ([`Self::pop_clip`]). Without room for them the frame has no clip, and its art is left
    /// out ([`Self::leave_out_unclipped`]).
    pub(super) fn clip_frame(&mut self, path: &BezPath, rule: FillRule) -> Frame {
        let clip = self.clip_node(path, rule);
        let Some(left) = self.objects_left.checked_sub(objects_of_path(&clip)) else {
            return Frame { no_room: Some(self.free_or_apart()), ..Frame::new(FrameKind::Skip) };
        };
        self.objects_left = left;
        Frame::new(FrameKind::Clip(Box::new(clip), self.current_group()))
    }

    /// How many of the import's objects are left or went to art that is kept apart ([`Self::objects_apart`]).
    /// Only the art of the open frames makes it less.
    fn free_or_apart(&self) -> usize {
        self.objects_left.saturating_add(self.objects_apart)
    }

    /// Leaves out the art of the frame `f`, which ends, with a warning, when there was no room for the clip
    /// round it. All that the art took is free again, unless the memory ran out. Soft masks, the cells of
    /// patterns and letters that wait stay counted.
    fn leave_out_unclipped(&mut self, f: &mut Frame) {
        let Some(before) = f.no_room else { return };
        self.give_back(before.saturating_sub(self.free_or_apart()));
        if f.children.is_empty() {
            return;
        }
        for n in f.children.drain(..) {
            // What is told of its lines goes too, as nothing counts it now.
            n.walk(&mut |n| {
                self.lines.remove(&n.id);
                self.outlined_lines.remove(&n.id);
                self.pages.round_strokes.remove(&n.id);
            });
        }
        f.child_groups.clear();
        self.warn(TOO_MANY_OBJECTS);
    }

    /// A clip path node.
    pub(super) fn clip_node(&mut self, path: &BezPath, rule: FillRule) -> Node {
        let mut clip = Node::new(self.id(), NodeKind::Path { path: PathData::from_bezpath(path), rule, live: None, clipping: true, guide: false });
        clip.name = Some("<Clipping Path>".into());
        clip
    }

    /// How many objects the open frame holds.
    pub(super) fn frame_len(&self) -> usize {
        self.stack.last().map_or(0, |f| f.children.len())
    }

    /// Does it show whether a group of `children` with `opacity` is isolated: is there blending or
    /// overprinting inside?
    fn isolation_shows(&self, children: &[Arc<Node>], opacity: f32) -> bool {
        // This app writes the opacity of an object as an isolated group round it. The cell of a see-through
        // object then blends with nothing below the object. An opaque group is one that isolates its art.
        let own_opacity = self.written_here && matches!(children, [only] if !only.is_container() && (opacity < 1.0 || only.opacity < 1.0));
        Node::children_blend(children, &mut |c| c.blends_through())
            || (!own_opacity && holds_blending_cell(children, &self.cell_blends))
            || children_overprint(children)
    }

    /// The object `only` of a group with the opacity, blend mode and mask of the group. In an isolated
    /// group its fill or stroke blends or overprints, inside an object that isolates it
    /// ([`isolates_inside`]).
    fn folded(&mut self, only: &Node, opacity: f32, blend: BlendMode, mask: Option<OpacityMask>, isolate: bool) -> Node {
        let mut only = only.clone();
        if isolate {
            let inside = std::mem::replace(&mut only.blend, BlendMode::Normal);
            for item in only.appearance.items.iter_mut().filter(|_| inside != BlendMode::Normal) {
                match item {
                    AppearanceItem::Fill(f) => f.blend = inside,
                    AppearanceItem::Stroke(st) => st.blend = inside,
                }
            }
            only.isolate = true;
        }
        only.opacity *= opacity;
        if blend != BlendMode::Normal {
            only.blend = blend;
        }
        match mask {
            Some(m) => self.through_group_mask(only, m),
            None => only,
        }
    }

    /// The object `n`, all the art of a group, drawn through a copy of `mask`, the mask of the group. One with
    /// a mask of its own gets one mask that is both ([`Self::both_masks`]).
    fn through_group_mask(&mut self, mut n: Node, mask: OpacityMask) -> Node {
        let Some(mask) = self.fresh_mask(mask) else { return n };
        let own = n.extras_if_any().and_then(|e| e.mask.take());
        match own {
            None => self.masked_object(n, mask),
            Some(own) => n.with_mask(Some(Box::new(self.both_masks(*own, mask)))),
        }
    }

    /// Of `own`, the mask of an object, and `of_group`, that of the group round it: is `own` the one whose
    /// art is drawn through the other to make one mask that is both ([`Self::both_masks`])? It is one that
    /// hides all that is outside its art ([`hides_outside`]), and where both do, the one that nests less
    /// deep then. `None`: neither does, or the mask would nest deeper than the two do and may be deeper than
    /// a document can nest, where it would be left out ([`vectorcraft_doc::Document::limit_depth`]). Half of
    /// that depth is left to the layers and the groups that the object goes in.
    fn own_mask_holds(&mut self, own: &OpacityMask, of_group: &OpacityMask) -> Option<bool> {
        let [own_depth, group_depth] = [own, of_group].map(|m| self.mask_copy(m).depth);
        // Art with a mask already goes in a group.
        let depth = |m: &OpacityMask, art: usize, other: usize| {
            let art = art + usize::from(m.art.extras().mask.is_some());
            hides_outside(m).then_some(art.max(other + 1))
        };
        let (in_own, in_group) = (depth(own, own_depth, group_depth), depth(of_group, group_depth, own_depth));
        let own_holds = in_own.is_some_and(|a| in_group.is_none_or(|b| a <= b));
        let both = if own_holds { in_own } else { in_group }?;
        let apart = group_depth.max(own_depth + 1);
        (both <= apart || self.stack.len() + both <= vectorcraft_doc::MAX_DEPTH / 2).then_some(own_holds)
    }

    /// One mask that lets through what `own` lets through of `of_group`: the art of one of them drawn through
    /// the other ([`Self::own_mask_holds`]).
    fn both_masks(&mut self, own: OpacityMask, of_group: OpacityMask) -> OpacityMask {
        let own_holds = self.own_mask_holds(&own, &of_group).unwrap_or_else(|| hides_outside(&own));
        let (mut mask, other) = if own_holds { (own, of_group) } else { (of_group, own) };
        let mut art = if mask.art.extras().mask.is_some() {
            Node::group(self.id(), vec![mask.art])
        } else {
            // The id it has may tell what a copy of it holds without the other mask ([`Self::mask_copy`]).
            let mut art = Arc::unwrap_or_clone(mask.art);
            art.id = self.id();
            art
        };
        art.extras_mut().mask = Some(Box::new(other));
        mask.art = Arc::new(art);
        mask
    }

    /// Does [`Self::both_masks`] put the art of the mask it makes of the two in a group, one more object?
    fn both_masks_in_group(&mut self, own: &OpacityMask, of_group: &OpacityMask) -> bool {
        let own_holds = self.own_mask_holds(own, of_group).unwrap_or_else(|| hides_outside(own));
        let mask = if own_holds { own } else { of_group };
        mask.art.extras().mask.is_some()
    }

    /// Can the object `only` of a group take `mask`, the mask of the group? One with a mask of its own does in
    /// a knockout group, where that mask would lessen what the group knocks out (ISO 32000-1, 11.4.6 and
    /// 11.6.4.3), unless it is one of [`Self::stencil_masks`], which bounds the shape. It stays in the
    /// group when the two can't be one mask ([`Self::own_mask_holds`]), and when its fills and strokes show
    /// through each other.
    fn takes_mask(&mut self, only: &Node, mask: Option<&OpacityMask>) -> bool {
        let Some((mask, own)) = mask.zip(only.extras().mask.as_deref()) else { return true };
        self.open_groups.in_knockout() && self.joins_masks(only, own, mask)
    }

    /// Can `own`, the mask of the object `n`, and `mask`, that of the group round it, be one mask of `n`
    /// ([`Self::takes_mask`])?
    fn joins_masks(&mut self, n: &Node, own: &OpacityMask, mask: &OpacityMask) -> bool {
        !self.stencil_masks.contains(&own.art.id) && !paints_show_through(n) && self.own_mask_holds(own, mask).is_some()
    }

    /// Which of `art`, the elements of a knockout group with the blend mode `blend` and the soft mask
    /// `mask`, take a mask that is both theirs and that of the group when they leave it
    /// ([`Self::elements_of`]). One that keeps its blend mode apart from that of the group (`isolate`: the
    /// group has none for it) keeps its mask too, and all do where one may show an earlier one.
    fn masks_joined(&mut self, art: &[Arc<Node>], mask: Option<&OpacityMask>, blend: BlendMode, isolate: bool) -> Vec<bool> {
        let Some(mask) = mask.filter(|_| art.iter().any(|c| self.has_soft_mask(c)) && !self.shows_through_itself(art)) else {
            return vec![false; art.len()];
        };
        let joins = |c: &Arc<Node>| {
            let own = c.extras().mask.as_deref().filter(|_| isolate || blend == BlendMode::Normal || c.blend == BlendMode::Normal);
            own.is_some_and(|own| self.joins_masks(c, own, mask))
        };
        art.iter().map(joins).collect()
    }

    /// Warns when a form that ends now keeps its transparency round a lone object with a soft mask, over other
    /// art of its knockout group: in the form the mask lessens what the form knocks out. `parted`: may the
    /// form knock out once the forms round it end? The knockout group round it then takes it apart, unless
    /// it has a mask (`masked`) or it and the object both blend ([`Self::elements_of`]). An isolated form
    /// (`isolate`) has no blend mode inside that counts there.
    fn note_masks_apart(&mut self, children: &[Arc<Node>], masked: bool, isolate: bool, parted: bool) {
        if let [only] = clip_chain(children).1
            && self.has_soft_mask(only)
            && (masked || !parted || (!isolate && only.blend != BlendMode::Normal))
            && self.paints_over_art(children)
        {
            self.warn(MASKS_SHOW_BELOW);
        }
    }

    /// Warns when a form that knocks out and has a transparency of its own keeps a soft mask inside, over
    /// other art of the knockout group round it. `children`: the elements of the form, within the clips
    /// `within`. One with a soft mask can leave the form unless the form has a `mask` that can't be one with
    /// that of the element ([`Self::masks_joined`]) or the form and the element both blend
    /// ([`Self::elements_of`]). A mask further inside an element stays there.
    fn note_knockout_form_masks(
        &mut self,
        children: &[Arc<Node>],
        within: Option<Rect>,
        mask: Option<&OpacityMask>,
        isolate: bool,
        blend: BlendMode,
    ) {
        let mut kept = vec![];
        // The knockout group right round the form takes it apart.
        let joined = self.masks_joined(children, mask.filter(|_| self.open_groups.draws_elements()), blend, isolate);
        for (n, joined) in children.iter().zip(joined) {
            if !self.has_soft_mask(n) {
                self.masked_inside(n, within, 0, &mut kept);
            } else if (mask.is_some() && !joined) || (!isolate && blend != BlendMode::Normal && n.blend != BlendMode::Normal) {
                self.painted_areas(n, within, &mut kept);
            }
        }
        // Without such a mask there is no look at the art below, which [`MAX_BELOW_FRAMES`] limits.
        if kept.is_empty() {
            return;
        }
        let below = self.art_below();
        if kept.iter().any(|r| below.meets(*r)) {
            self.warn(MASKS_SHOW_BELOW);
        }
    }

    /// Adds where the objects with a soft mask inside `n` paint to `out`. `within`: the clips round `n`.
    /// `depth`: the groups it is in.
    fn masked_inside(&self, n: &Node, within: Option<Rect>, depth: usize, out: &mut Vec<Rect>) {
        let Some(children) = n.children().filter(|_| depth < vectorcraft_doc::MAX_DEPTH) else { return };
        let within = clip_bounds(n, within);
        for c in children {
            if self.has_soft_mask(c) {
                self.painted_areas(c, within, out);
            } else {
                self.masked_inside(c, within, depth + 1, out);
            }
        }
    }

    /// Adds where `n`, or each object in it when it is a group, paints within the clips `within` to `out`.
    fn painted_areas(&self, n: &Arc<Node>, within: Option<Rect>, out: &mut Vec<Rect>) {
        self.any_painted_object(std::slice::from_ref(n), within, 0, true, &mut |_, r| {
            out.push(r);
            false
        });
    }

    /// May an object of `art`, drawn now, or one in a group of it, be over other art of the knockout groups
    /// open now?
    fn paints_over_art(&mut self, art: &[Arc<Node>]) -> bool {
        let below = self.art_below();
        self.any_painted_object(art, None, 0, true, &mut |_, r| below.meets(r))
    }

    /// Can the object `only` of a group take what the group has ([`Self::folded`]): its blend mode,
    /// isolation (`isolate`) and `mask`? Keep both blend modes of a non-isolated group and its child.
    fn takes_group(&mut self, only: &Arc<Node>, blend: BlendMode, isolate: bool, mask: Option<&OpacityMask>) -> bool {
        let both_blend = !isolate && blend != BlendMode::Normal && only.blend != BlendMode::Normal;
        (!only.is_container() || (blend == BlendMode::Normal && self.open_groups.draws_elements() && blended_shading(only)))
            && (!isolate || isolates_inside(only, &self.cell_blends))
            && !both_blend
            && self.takes_mask(only, mask)
    }

    /// Would a transparency that a form ending now has round its only object `only` change what the art of a
    /// knockout group shows below it? Straight in a knockout group it would, and further in one when `only`
    /// has a soft mask: left on it in the form, the mask lessens what the forms round it knock out.
    fn form_shows_below(&self, only: &Node) -> bool {
        self.open_groups.draws_elements() || (self.open_groups.in_knockout() && self.has_soft_mask(only))
    }

    /// Can the group `only`, all the art of a form in a knockout group, take the transparency of the form
    /// ([`Self::merged`]): its opacity and `mask`, and its blend mode (`blends`) and isolation (`isolates`) if
    /// it has them? It can when it has a knockout flag or a soft mask of its own, and has no blend mode
    /// where the form's would replace it. A clip group with a soft mask is one too, such as a gradient cut
    /// at its ends. In a form that isolates, a blend mode of `only` has nothing to blend with. A blend mode
    /// of the form stays off a group with a mask, which is drawn in Normal mode in a knockout group.
    fn takes_form(&mut self, only: &Node, blends: bool, isolates: bool, mask: Option<&OpacityMask>) -> bool {
        let NodeKind::Group { clip, .. } = only.kind else { return false };
        self.form_shows_below(only)
            && (self.has_soft_mask(only) || (!clip && only.knockout != Knockout::Neutral))
            && (only.blend == BlendMode::Normal || !(blends || isolates))
            && (only.extras().mask.is_none() || !blends)
            && self.takes_mask(only, mask)
    }

    /// The group `only` of a form with the opacity, blend mode, mask and isolation of the form
    /// ([`Self::takes_form`]). It stays one element of the knockout group: its objects do not knock each
    /// other out unless it is a knockout group.
    fn merged(&mut self, only: &Node, opacity: f32, blend: BlendMode, mask: Option<OpacityMask>, isolate: bool) -> Node {
        let mut only = only.clone();
        only.opacity *= opacity;
        only.isolate |= isolate;
        if blend != BlendMode::Normal {
            only.blend = blend;
        }
        if only.knockout == Knockout::Neutral {
            only.knockout = Knockout::Off;
        }
        match mask {
            Some(m) => self.through_group_mask(only, m),
            None => only,
        }
    }

    /// Does an object that is all of `art`, in the clips of a form in a knockout group, take the blend mode,
    /// isolation (`isolate`) and `mask` of the form in the clips, as it does without them? One with
    /// a blend mode that the form's would replace does not, nor one whose fills and strokes show through
    /// each other: as an element of the knockout group they would not ([`lift_opacity`]). The import says
    /// so when other art is below the clipped object ([`GROUP_SHOWS_BELOW`]), unless the object takes the
    /// form's opacity anyway (`reaches_in`) and hides that art, or the art shows in the file too
    /// ([`Self::alpha_shapes`]).
    fn folds_in_clips(
        &mut self,
        children: &[Arc<Node>],
        art: &[Arc<Node>],
        blend: BlendMode,
        isolate: bool,
        mask: Option<&OpacityMask>,
        reaches_in: bool,
    ) -> bool {
        let [only] = art else { return false };
        if !self.form_shows_below(only) || only.is_container() {
            return false;
        }
        if !isolate && children.first().is_some_and(|n| Arc::ptr_eq(n, only)) && self.takes_group(only, blend, isolate, mask) {
            // With no clip round it, it takes them all, and hides the art below it.
            return false;
        }
        if paints_show_through(only) {
            let hides = || {
                let mut element = Arc::clone(only);
                let n = Arc::make_mut(&mut element);
                lift_opacity(n);
                (n.opacity, n.blend) = (1.0, BlendMode::Normal);
                hides_all_below(&element)
            };
            let shape = self.alpha_shapes.contains(&only.id);
            if !shape && !(reaches_in && hides()) && children.iter().any(|n| self.is_over_art(n)) {
                self.warn(GROUP_SHOWS_BELOW);
            }
            return false;
        }
        (isolate || blend == BlendMode::Normal || only.blend == BlendMode::Normal) && self.takes_group(only, blend, isolate, mask)
    }

    /// Is something of `n`, or of an object in it, less than opaque: an opacity, a gradient stop or a soft
    /// mask? A mask that bounds the shape of what is painted (ISO 32000-1, 8.9.6) counts as opaque. Art
    /// deeper than a document can nest counts as see-through. `depth`: the objects `n` is in.
    fn is_see_through(&self, n: &Node, depth: usize) -> bool {
        let faint = |p: &Paint| matches!(p, Paint::Gradient(g) if g.gradient.stops.iter().any(|s| s.opacity < 0.999));
        n.visible
            && (n.opacity < 0.999
                || self.has_soft_mask(n)
                || n.appearance.items.iter().any(|i| i.opacity() < 0.999 || faint(i.paint()))
                || n.children().is_some_and(|c| depth >= vectorcraft_doc::MAX_DEPTH || c.iter().any(|c| self.is_see_through(c, depth + 1))))
    }

    /// Does `n` have an opacity mask that is not one of [`Self::stencil_masks`]?
    fn has_soft_mask(&self, n: &Node) -> bool {
        n.extras().mask.as_ref().is_some_and(|m| !self.stencil_masks.contains(&m.art.id))
    }

    /// The art below that may show through the see-through art `children` of a form that ends now straight
    /// in a knockout group ([`Self::shows_below`]). `None`: none does.
    fn shown_below(&mut self, children: &[Arc<Node>]) -> Option<Painted> {
        let within = children.iter().filter_map(|n| self.reach(n)).reduce(|a, b| a.union(b))?;
        let below = self.art_below();
        let mut corners_left = self.cover_corners_left;
        let shows = self.shows_below(clip_chain(children).1, &[], within, &below, &mut corners_left);
        self.cover_corners_left = corners_left;
        shows.then_some(below)
    }

    /// Does an object of `art`, painting within `within`, show an earlier one of it, or its own fill
    /// through its stroke? The import says so ([`GROUP_SHOWS_BELOW`]): the document has no shape of a group
    /// apart from its opacity, so the art below the group of `art` shows too. It shows in the file as well
    /// where each object that does not hide it is one of [`Self::alpha_shapes`].
    fn overlaps_itself(&mut self, art: &[Arc<Node>], within: Option<Rect>) -> bool {
        let (mut earlier, mut overlap, mut differs) = (Painted::default(), false, false);
        self.painted_objects(art, within, 0, &mut |n, r| {
            overlap = overlap || paints_show_through(n) || (earlier.meets(r) && !hides_all_below(n));
            differs = differs || !(self.alpha_shapes.contains(&n.id) || hides_all_below(n));
            earlier.add(r);
        });
        if overlap && differs {
            self.warn(GROUP_SHOWS_BELOW);
        }
        overlap
    }

    /// Does the form with the art `children`, which has a transparency of its own and does not knock out,
    /// draw the same as a knockout group? In a knockout group its objects can then replace the art below
    /// them one by one, where the form would let that art show through its see-through objects. It does
    /// when its objects do not show through each other ([`Self::overlaps_itself`]).
    fn replaces_one_by_one(&mut self, children: &[Arc<Node>]) -> bool {
        let (_, art) = clip_chain(children);
        self.open_groups.draws_elements()
            && several(art, &self.stencil_masks)
            && art.iter().any(|n| self.is_see_through(n, 0))
            && self.shown_below(children).is_some()
            // The clips round the art cut what its objects show of each other.
            && !self.overlaps_itself(children, None)
    }

    /// Makes knockout groups of the groups in the form with the art `children` that hold see-through art
    /// and do not knock out, where they draw the same as one ([`Self::knock_out_groups`]). The form ends
    /// now, straight in a knockout group, and art below it in that group may show through it. Is there one?
    fn knock_out_inner_groups(&mut self, children: &mut [Arc<Node>]) -> bool {
        if !self.open_groups.draws_elements() || !self.holds_see_through_group(children, 0) {
            return false;
        }
        self.shown_below(children).is_some_and(|below| self.knock_out_groups(children, &below, &mut below.clone(), None, 0))
    }

    /// Is there a group among `art`, or in the clip groups and plain neutral groups of it, that does not
    /// knock out and holds see-through art? `depth`: the groups `art` is in.
    fn holds_see_through_group(&self, art: &[Arc<Node>], depth: usize) -> bool {
        depth < vectorcraft_doc::MAX_DEPTH
            && art.iter().any(|n| {
                let Some(inner) = n.children() else { return false };
                if composites_art(n) {
                    inner.iter().any(|c| self.is_see_through(c, 0))
                } else {
                    leaves_art_apart(n) && self.holds_see_through_group(inner, depth + 1)
                }
            })
    }

    /// [`Self::knock_out_inner_groups`] for the groups among `art`, and those in them, innermost first:
    /// the objects of each are elements of it. One stays as it is where no art of `below` shows through
    /// it, and where its objects show through each other ([`Self::overlaps_itself`]). `within`: the clips
    /// round `art`. `depth`: the groups it is in. `drawn`: `below` and the art of the form before `art`, to
    /// which `art` is added. The clipping path of a clip group paints nothing and is not added.
    fn knock_out_groups(&mut self, art: &mut [Arc<Node>], below: &Painted, drawn: &mut Painted, within: Option<Rect>, depth: usize) -> bool {
        if depth >= vectorcraft_doc::MAX_DEPTH {
            return false;
        }
        let mut any = false;
        for n in art.iter_mut().filter(|n| !n.is_clipping_path()) {
            let shows = composites_art(n) && self.group_shows_below(n, below, within);
            if !shows && !leaves_art_apart(n) {
                self.painted_objects(std::slice::from_ref(n), within, 0, &mut |_, r| drawn.add(r));
                continue;
            }
            let earlier = shows.then(|| drawn.clone());
            // The first child of a clip group is its clip.
            let clip = n.children().and_then(|c| c.first()).filter(|c| matches!(c.kind, NodeKind::Path { clipping: true, .. }));
            let clip = clip.and_then(|c| c.geometric_bounds());
            let inside = clip.map(|r| within.map_or(r, |w| w.intersect(r))).or(within);
            let Some(mut inner) = Arc::make_mut(n).children_mut().map(std::mem::take) else { continue };
            any |= self.knock_out_groups(&mut inner, below, drawn, inside, depth + 1);
            let knocks_out = shows && !self.overlaps_itself(&inner, inside);
            if knocks_out {
                self.keep_mixed_blends(&inner, inside, earlier);
                inner = self.knocked_out_art(n.id, inner);
                any = true;
            }
            let group = Arc::make_mut(n);
            if let Some(children) = group.children_mut() {
                *children = inner;
            }
            if knocks_out {
                group.knockout = Knockout::On;
            }
        }
        any
    }

    /// Does the group `n`, within the clips `within`, hold see-through art through which art of `below`
    /// may show ([`Self::shows_below`])?
    fn group_shows_below(&mut self, n: &Node, below: &Painted, within: Option<Rect>) -> bool {
        let art = n.children().map_or(&[][..], Vec::as_slice);
        let Some(r) = self.reach(n).filter(|_| art.iter().any(|c| self.is_see_through(c, 0))) else { return false };
        let r = within.map_or(r, |w| w.intersect(r));
        let mut corners_left = self.cover_corners_left;
        let shows = below.meets(r) && self.shows_below(art, self.layers_in(n), r, below, &mut corners_left);
        self.cover_corners_left = corners_left;
        shows
    }

    /// The group that each object of `n` was drawn in, when `n` is one of [`Self::plain_groups`].
    fn layers_in(&self, n: &Node) -> &[Option<usize>] {
        self.plain_groups.get(&n.id).map_or(&[][..], Vec::as_slice)
    }

    /// The elements that `art`, all that is in the group `id`, makes when that group knocks out from now
    /// on ([`Self::knockout_elements`]). It composites them together, so it can't be split by layer: they
    /// go to the first layer of its art that shows most.
    fn knocked_out_art(&mut self, id: NodeId, mut art: Vec<Arc<Node>>) -> Vec<Arc<Node>> {
        if let Some(mixed) = self.mixed.remove(&id) {
            self.keep_whole(&mut art, &mixed.drawn);
        }
        let art = self.knockout_elements(art, 0);
        if let Some(drawn) = self.plain_groups.remove(&id) {
            let group = drawn.into_iter().min_by_key(|g| self.shows(*g)).flatten();
            self.plain_groups.insert(id, vec![group; art.len()]);
        }
        art
    }

    pub(super) fn pop_frame(&mut self) {
        if self.stack.len() <= 1 {
            return;
        }
        let Some(mut f) = self.stack.pop() else { return };
        self.leave_out_unclipped(&mut f);
        let group = f.group;
        // Where art that no group marks goes, on its own or as the frame.
        let rest = self.shown_group(group);
        let whole = self.frame_group(group, &f.child_groups);
        let lone = f.is_one_group();
        // Is the art that goes on that of one group, and how much is in the frame round it before that?
        let (mut from_group, around) = (lone && !matches!(f.kind, FrameKind::Group { .. }), self.frame_len());
        let node = match f.kind {
            FrameKind::Root => None,
            FrameKind::Skip => {
                grouped(f.children, f.child_groups, rest).for_each(|(c, g)| self.emit_in(c, g));
                None
            }
            FrameKind::Repeated(clip) => {
                if f.children.is_empty() {
                    let around = self.frame_len();
                    self.clip_pair.ends_empty(&clip.0, clip.1, around);
                }
                grouped(f.children, f.child_groups, rest).for_each(|(c, g)| self.emit_in(c, g));
                None
            }
            FrameKind::Covering(clip) => {
                // As if its tags were in the frame round it, which the reopen check follows.
                self.claim_frame(group);
                self.pop_covering(&clip.0, clip.1, f.children, f.child_groups);
                None
            }
            FrameKind::Clip(clip, opened) => {
                let area = clip.path_data().map(|p| p.to_bezpath()).filter(is_rectangle).map(|p| p.bounding_box().inflate(0.01, 0.01));
                let noop = area.is_some_and(|r| {
                    if self.pages.round_strokes.is_empty() {
                        return bounds(&f.children).is_some_and(|b| contains(r, b));
                    }
                    !f.children.is_empty()
                        && f.children
                            .iter()
                            .all(|n| crate::import_lines::page_art_bounds(n, &self.pages.round_strokes).is_some_and(|b| contains(r, b)))
                });
                let art = grouped(f.children, f.child_groups, rest);
                if noop {
                    // A rectangle around all of its art (a form's box) clips nothing.
                    art.for_each(|(c, g)| self.emit_in(c, g));
                } else {
                    self.pop_clip(*clip, art.collect(), whole, opened);
                }
                None
            }
            FrameKind::Group { opacity, blend, mask, isolate, knockout } => {
                self.open_groups.pop();
                let (mut children, mut child_groups) = (f.children, f.child_groups);
                // A group alone in a knockout group has nothing to knock out.
                let knockout = knockout && !self.open_lone_group(&mut children, &mut child_groups);
                // A constant alpha mask is opacity (of a group that isn't isolated).
                let (opacity, mask) = match mask.as_deref() {
                    Some(MaskSpec::Opacity(a)) => (opacity * a, None),
                    Some(MaskSpec::Mask(m)) => (opacity, Some(m.clone())),
                    None => (opacity, None),
                };
                // The glyphs of a Type 3 font alone in a knockout group knock each other out. When it has
                // nothing of its own and is drawn straight in another one, they do that as elements of the
                // outer one.
                let own = opacity < 0.999 || blend != BlendMode::Normal || mask.is_some() || isolate;
                // Neither has one whose art shows the same without the group that is alone in it.
                let knockout = knockout && (own || !lone);
                let alpha = (opacity < 0.999 || mask.is_some()) && self.open_groups.in_knockout();
                let shaped = alpha && self.form_is_shape(&mut children, f.alpha_is_shape);
                let (_, art) = clip_chain(&children);
                let outer = knockout && !own && self.open_groups.draws_elements() && art.len() == 1 && several(art, &self.stencil_masks);
                let knockout = knockout && !outer;
                // Knockout only shows with several objects.
                let isolate = isolate && self.isolation_shows(&children, opacity);
                // In a knockout group, a form with a transparency of its own round nothing but another
                // group is that group with both: an opacity or a mask left on the group in it would lessen
                // what the element knocks out.
                let composited = opacity < 0.999 || blend != BlendMode::Normal || mask.is_some() || isolate;
                if composited || (knockout && several(clip_chain(&children).1, &self.stencil_masks)) {
                    // The group composites its art together, so it can't be split by layer. Before its art
                    // changes places, while each object has its group.
                    self.keep_whole(&mut children, &child_groups);
                    for n in &children {
                        self.whole_clips.remove(&n.id);
                    }
                }
                let inner = !knockout && self.knock_out_inner_groups(&mut children);
                let (depth, art) = clip_chain(&children);
                let merges = composited && matches!(art, [only] if self.takes_form(only, blend != BlendMode::Normal, isolate, mask.as_ref()));
                // The opacity of the form goes to an object that blends in a clip, as it does without the
                // clip: left on a group round the clip, it keeps the object from the art below.
                let reaches_in = composited
                    && blend == BlendMode::Normal
                    && !isolate
                    && mask.is_none()
                    && self.open_groups.draws_elements()
                    && matches!(art, [only] if only.blend != BlendMode::Normal && (!only.is_container() || blended_shading(only)));
                let folds = composited && self.folds_in_clips(&children, art, blend, isolate, mask.as_ref(), reaches_in);
                // Round nothing but a group that knocks out now, the form knocks out too when it can't be
                // that group: the elements of the group are its own.
                let lone = inner && composited && !merges && art.len() == 1;
                let knockout = knockout || lone || (composited && self.replaces_one_by_one(&children));
                // A clip round all of a knockout group's art (its form's box) goes round the group: the
                // art in the clip is the group's elements.
                let clips = if merges || reaches_in || folds {
                    unwrap_clips(&mut children, depth)
                } else if knockout {
                    take_clips(&mut children, &self.stencil_masks)
                } else {
                    vec![]
                };
                let knockout = knockout && (lone || several(&children, &self.stencil_masks));
                let within = clips.iter().fold(None, |within, clip| clip_bounds(clip, within));
                if knockout {
                    self.keep_groups(&children);
                    self.keep_mixed_blends(&children, within, None);
                    children = self.knockout_elements(children, 0);
                }
                if knockout && composited {
                    self.note_knockout_form_masks(&children, within, mask.as_ref(), isolate, blend);
                }
                let plain = opacity >= 0.999 && blend == BlendMode::Normal && mask.is_none() && !isolate && !knockout;
                let node = if children.is_empty() {
                    None
                } else if plain && !outer && self.open_groups.draws_elements() && self.shows_through_itself(&children) {
                    // One element of the knockout group round it.
                    open_blended_glyphs(&mut children);
                    let mut g = Node::group(self.id(), children);
                    g.knockout = Knockout::Off;
                    let drawn: Vec<_> = child_groups.into_iter().map(|g| g.or(rest)).collect();
                    self.note_mixed(&mut g, drawn.clone());
                    self.plain_groups.insert(g.id, drawn);
                    Some(g)
                } else if plain {
                    from_group = !outer;
                    grouped(children, child_groups, rest).for_each(|(c, g)| self.emit_apart(c, g));
                    None
                } else if let [only] = children.as_slice()
                    && !knockout
                    && self.takes_group(only, blend, isolate, mask.as_ref())
                {
                    // A single object in a group: fold opacity, blend and mask into the object. In a
                    // knockout group that goes for a blended gradient or mesh in a clip group or a group
                    // of patches too: left in this group, it does not blend with the art below.
                    Some(self.folded(only, opacity, blend, mask, isolate))
                } else if merges && let [only] = children.as_slice() {
                    Some(self.merged(only, opacity, blend, mask, isolate))
                } else if let [only] = children.as_slice()
                    && matches!(only.kind, NodeKind::Group { clip: false, .. })
                    && only.knockout == Knockout::On
                    && only.opacity >= 0.999
                    && only.blend == BlendMode::Normal
                    && !only.isolate
                    && only.extras().mask.is_none()
                    && mask.is_none()
                    && !knockout
                {
                    // A knockout group drawn in a form that carries its opacity, blend mode or
                    // isolation: one knockout group with them.
                    let mut only = (**only).clone();
                    (only.opacity, only.blend, only.isolate) = (opacity, blend, isolate);
                    Some(only)
                } else {
                    let off = !knockout && self.open_groups.in_knockout();
                    let mut inside = 1.0;
                    if off {
                        // Further in, a form can still become a knockout group ([`Self::knock_out_groups`]).
                        self.note_masks_apart(&children, mask.is_some(), isolate, !self.open_groups.draws_elements());
                        open_blended_glyphs(&mut children);
                        // On the group, an opacity that is part of a shape would lessen nothing.
                        if !self.is_lone_shape(&children) {
                            inside = take_lone_opacity(&mut children);
                        }
                    }
                    let mut g = Node::group(self.id(), children);
                    (g.opacity, g.blend, g.isolate) = (opacity * inside, blend, isolate);
                    if knockout {
                        g.knockout = Knockout::On;
                    } else if off {
                        g.knockout = Knockout::Off;
                    }
                    g.extras_mut().mask = mask.and_then(|m| self.fresh_mask(m)).map(Box::new);
                    Some(g)
                };
                self.alpha_shapes.extend(node.as_ref().filter(|_| shaped).map(|n| n.id));
                clips.into_iter().rev().fold(node, |inner, mut clip| {
                    clip.children_mut()?.push(Arc::new(inner?));
                    Some(clip)
                })
            }
        };
        if let Some(n) = node {
            self.emit_in(Arc::new(n), whole);
        } else if from_group
            && around == 0
            && let Some(f) = self.stack.last_mut()
        {
            f.from_group = Some(f.children.len());
        }
    }

    /// `art`, each drawn in its group of `drawn`, in a clip group of the clip path node `clip`, or,
    /// for a gradient filling the clip, one path, so tools such as the Shape Builder see the shape,
    /// not its box (#1304).
    fn clip_group(&mut self, clip: Node, art: Vec<Arc<Node>>, drawn: Vec<Option<usize>>) -> Node {
        if let Some(shape) = gradient_shape(&clip, &art) {
            return shape;
        }
        let mut children = vec![Arc::new(clip)];
        children.extend(art);
        let mut n = Node::new(self.id(), NodeKind::Group { children, clip: true });
        self.note_mixed(&mut n, drawn);
        n
    }

    /// The art `art` of a clip to `clip`, each object with the optional content group it was drawn in,
    /// in a clip group for each run of objects of one group: a clip can go round several layers, and
    /// each keeps its art (ISO 32000-1, 8.5.4 and 8.11.3.2). Every one but the last takes a copy of the
    /// clip path.
    ///
    /// A transparency group that composites its art together is one object, on one layer, so the art of
    /// a clip in it stays in one clip group, on the layer of `whole`, unless that group turns out to add
    /// nothing ([`Self::emit_apart`]). So does the art that shows when there is no room for the copies, on
    /// the first of its layers that shows most; [`Self::split_mixed`] still parts it by what prints when
    /// there is room for that. Art on hidden layers then goes on without its clip.
    ///
    /// A clip that starts in the group `opened` and cuts art of another one goes to
    /// [`Self::shared_clips`], unless its art is composited together or shares a clip group.
    fn pop_clip(&mut self, clip: Node, art: Vec<(Arc<Node>, Option<usize>)>, whole: Option<usize>, opened: Option<usize>) {
        if art.is_empty() {
            self.give_back(objects_of_path(&clip));
            return;
        }
        let copies = art.chunk_by(|(_, a), (_, b)| a == b).count().saturating_sub(1);
        let is_whole = self.open_groups.is_whole();
        // How deep the clip groups of [`Self::whole_clips`] nest in this one, which is one of them round a
        // group of [`Self::plain_groups`] too: that can open in the clip ([`Self::open_lone_group`]).
        let inside = |(n, _): &(Arc<Node>, _)| match self.whole_clips.get(&n.id) {
            Some(inner) => Some(inner.depth + 1),
            None => self.plain_groups.contains_key(&n.id).then_some(0),
        };
        let nested = art.iter().filter_map(inside).max();
        let elsewhere = art.iter().any(|(_, g)| *g != opened);
        if is_whole && (elsewhere || copies > 0 || nested.is_some()) {
            let drawn: Vec<_> = art.iter().map(|(_, g)| *g).collect();
            let group = if copies > 0 { whole } else { drawn.first().copied().flatten() };
            let node = self.clipped_art(clip, art);
            let depth = nested.unwrap_or_default();
            if depth <= MAX_NESTING {
                self.whole_clips.insert(node.id, WholeClip { drawn, opened, depth });
            }
            self.emit_in(node, group);
            return;
        }
        // The file doesn't draw the copies, so each counts as two objects, the clip group and its path.
        let objects = copies.saturating_mul(2);
        let anchors = copies.saturating_mul(clip.path_data().map_or(0, PathData::anchor_count));
        if objects > self.objects_left || anchors > self.clip_anchors_left {
            self.warn(LAYERS_CLIPPED_TOGETHER);
            let (hidden, shown): (Vec<_>, Vec<_>) = art.into_iter().partition(|(_, g)| self.shows(*g) == Shows::Nowhere);
            hidden.into_iter().for_each(|(n, g)| self.emit_in(n, g));
            if let Some(group) = shown.iter().map(|(_, g)| *g).min_by_key(|g| self.shows(*g)) {
                let node = self.clipped_art(clip, shown);
                self.emit_in(node, group);
            } else {
                self.give_back(objects_of_path(&clip));
            }
            return;
        }
        self.objects_left -= objects;
        self.clip_anchors_left -= anchors;
        let shared = !is_whole && elsewhere;
        let (clip_id, mut parts) = (clip.id, vec![]);
        let mut art = art.into_iter().peekable();
        for (i, mut clip) in std::iter::repeat_n(clip, copies + 1).enumerate() {
            let Some((first, group)) = art.next() else { break };
            let mut run = vec![(first, group)];
            while let Some(next) = art.next_if(|(_, g)| *g == group) {
                run.push(next);
            }
            if i > 0 {
                clip.id = self.id();
            }
            let only = if let [(only, _)] = run.as_slice() { Some(Arc::clone(only)) } else { None };
            let node = self.clipped_art(clip, run);
            if shared {
                parts.push(Part::new(&node, group, only.as_deref()));
            }
            self.emit_in(node, group);
        }
        if shared {
            let closed = self.current_group();
            self.shared_clips.push(SharedClip { opened, closed, clip: clip_id, art: parts });
        }
    }

    /// Add `n`, drawn in `group`, to the open frame as the group round it goes and leaves its art. A clip
    /// group that stayed whole for that group ([`Self::whole_clips`]) is cut again as one outside it is
    /// ([`Self::pop_clip`]), and so are those in it: the art of each layer goes to that layer.
    fn emit_apart(&mut self, n: Arc<Node>, group: Option<usize>) {
        let noted = if self.open_groups.is_whole() { None } else { self.whole_clips.remove(&n.id) };
        let as_noted = |clip: &WholeClip| {
            let NodeKind::Group { children, clip: true } = &n.kind else { return false };
            children.len() == clip.drawn.len() + 1 && n.has_default_transparency()
        };
        let Some(WholeClip { drawn, opened, .. }) = noted.filter(as_noted) else {
            self.emit_in(n, group);
            return;
        };
        self.mixed.remove(&n.id);
        let mut art = Arc::unwrap_or_clone(n).children_mut().map(std::mem::take).unwrap_or_default().into_iter();
        let Some(clip) = art.next() else { return };
        self.stack.push(Frame::new(FrameKind::Clip(Box::new(Arc::unwrap_or_clone(clip)), opened)));
        for (n, group) in art.zip(drawn) {
            self.emit_apart(n, group);
        }
        self.pop_frame();
    }

    /// `art`, each object with the group it was drawn in, in one [`Self::clip_group`] of `clip`.
    fn clipped_art(&mut self, clip: Node, art: Vec<(Arc<Node>, Option<usize>)>) -> Arc<Node> {
        let (art, drawn) = art.into_iter().unzip();
        Arc::new(self.clip_group(clip, art, drawn))
    }

    /// The art `children` of a clip `path` of a `.ai` page that covers the artboard, each drawn in
    /// its group of `groups`. Art the clip doesn't cut goes on as it is. Art it cuts goes into a
    /// clip group, objects drawn one after another in one group together: such a clip can go round
    /// several layers, and each keeps its art.
    fn pop_covering(&mut self, path: &BezPath, rule: FillRule, mut children: Vec<Arc<Node>>, groups: Vec<Option<usize>>) {
        // The elements of a knockout group knock each other out, so each stays one element.
        let frame = self.stack.iter().rev().find(|f| !matches!(f.kind, FrameKind::Covering(_) | FrameKind::Repeated(_) | FrameKind::Skip));
        let apart = frame.is_some_and(|f| matches!(f.kind, FrameKind::Group { knockout: true, .. }));
        let on_page = self.nested == 0 && frame.is_some_and(|f| matches!(f.kind, FrameKind::Root));
        if self.nested > 0 {
            // A soft mask is read by its fills that cover the page, so those stay paths.
            children.iter_mut().for_each(|n| trim_cover(n, path));
        }
        let mut cut: Vec<bool> = children.iter().map(|n| self.cuts(path, n)).collect();
        // Lines of type next to each other can be one paragraph, and outlines stroked next to them
        // their stroke, so they stay together.
        let of_type = |n: &Arc<Node>| {
            let items = &n.appearance.items;
            let stroked = !items.is_empty() && items.iter().all(|i| matches!(i, AppearanceItem::Stroke(_)));
            matches!(n.kind, NodeKind::Text(_)) || stroked || self.outlined_lines.contains_key(&n.id)
        };
        let joins = |a: usize, b: usize| groups.get(a) == groups.get(b) && [a, b].iter().all(|i| children.get(*i).is_some_and(of_type));
        for i in 1..cut.len() {
            cut[i] |= cut[i - 1] && joins(i - 1, i);
        }
        for i in (1..cut.len()).rev() {
            cut[i - 1] |= cut[i] && joins(i - 1, i);
        }
        let rest = self.shown_group(None);
        let mut art = children.into_iter().zip(groups).zip(cut).peekable();
        while let Some(((first, group), cut)) = art.next() {
            if !cut {
                self.emit_in(first, group.or(rest));
                continue;
            }
            let mut run = vec![first];
            while !apart && let Some(((n, _), _)) = art.next_if(|((_, g), cut)| *cut && *g == group) {
                run.push(n);
            }
            let mut outline = path.clone();
            if self.shared_pages && on_page {
                // Another artboard's art ([`Self::shared_pages`]): in the clip group it would stay.
                // A group the file draws stays whole.
                run.retain(|n| self.reach(n).is_none_or(|b| touches(b, self.page)));
                if self.only_unpainted_lines(&run) {
                    continue;
                }
            }
            // The artboards are laid out by the clip's box, or take it as their own: it stops
            // where its art does. Type can be laid out wider than the glyphs the file draws.
            if (self.shared_pages || self.fits_art)
                && self.nested == 0
                && is_rectangle(path)
                && let Some(art) = run.iter().flat_map(|n| [self.reach(n), n.visual_bounds()]).flatten().reduce(|a, b| a.union(b))
            {
                // Round art wholly past the clip, an empty box on the clip's edge.
                let (clip, at) = (path.bounding_box(), |v: f64, low: f64, high: f64| v.max(low).min(high));
                let (x0, x1) = (at(art.x0, clip.x0, clip.x1), at(art.x1, clip.x0, clip.x1));
                let (y0, y1) = (at(art.y0, clip.y0, clip.y1), at(art.y1, clip.y0, clip.y1));
                outline = Rect::new(x0, y0, x1, y1).to_path(0.1);
            }
            // Nested clips make groups the file doesn't draw, so they count as objects too.
            let Some(left) = self.objects_left.checked_sub(1) else {
                self.warn(CLIPS_LEFT_OUT);
                run.into_iter().for_each(|n| self.emit_in(n, group.or(rest)));
                continue;
            };
            self.objects_left = left;
            let clip = self.clip_node(&outline, rule);
            let drawn = vec![group; run.len()];
            let node = self.clip_group(clip, run, drawn);
            self.emit_in(Arc::new(node), group.or(rest));
        }
    }

    /// How far `n` paints. A line of type is measured by the glyphs the file draws, which its own
    /// bounds only estimate, and by how far its strokes reach round them, also in a group.
    pub(super) fn reach(&self, n: &Node) -> Option<Rect> {
        if let NodeKind::Group { children, clip: false } = &n.kind {
            return children.iter().filter_map(|c| self.reach(c)).reduce(|a, b| a.union(b));
        }
        let shown = n.visual_bounds();
        let ink = self.lines.get(&n.id).and_then(|l| l.ink.iter().copied().reduce(|a, b| a.union(b)));
        let shown = if let Some(ink) = ink {
            let (dx, dy) = shown.zip(n.geometric_bounds()).map_or((0.0, 0.0), |(v, g)| (g.x0 - v.x0, g.y0 - v.y0));
            Some(ink.inflate(dx.max(0.0), dy.max(0.0)))
        } else {
            shown
        };
        craft_geom::union_opt(shown, crate::import_lines::pending_round_bounds(n, &self.pages.round_strokes, shown))
    }

    /// Does `n` paint past `page`? Type whose box reaches past it is measured by what it paints where that
    /// is known ([`LineFacts::painted`]), also in groups: the box has room round the letters.
    pub(super) fn paints_past(&self, page: Rect, n: &Node) -> bool {
        if let NodeKind::Group { children, clip: false } = &n.kind {
            return children.iter().any(|c| self.paints_past(page, c));
        }
        let past = |r: Rect| !contains(page, r);
        crate::import_lines::page_art_bounds(n, &self.pages.round_strokes).is_some_and(past)
            && self.lines.get(&n.id).and_then(|line| line.painted).is_none_or(past)
    }

    /// Does `n` show on `artboard`, or touch it? Type is measured by what it paints where that is known
    /// ([`LineFacts::painted`]), also in groups, and art without bounds counts as shown.
    pub(super) fn shows_on(&self, artboard: Rect, n: &Node) -> bool {
        if let NodeKind::Group { children, clip: false } = &n.kind {
            return children.is_empty() || children.iter().any(|c| self.shows_on(artboard, c));
        }
        let on = |r| touches(r, artboard);
        crate::import_lines::page_art_bounds(n, &self.pages.round_strokes).is_none_or(on)
            && self.lines.get(&n.id).and_then(|line| line.painted).is_none_or(on)
    }

    /// The box of what a line of type paints ([`LineFacts::painted`]): `glyphs`, its painted glyphs with
    /// their strokes, and `ink`, the ink of all its glyphs, including invisible glyphs (text rendering
    /// mode 3). A glyph whose stroke cannot reach past the page's crop box is measured by how far it
    /// may reach. `None` for stroked type that `xf` slants, whose characters' pen leans with them,
    /// unless the object has the stroke with the file's round pen (`round_stroke`).
    fn painted_box(&self, xf: Affine, glyphs: &[GlyphRun], ink: &[Rect], round_stroke: Option<Rect>) -> Option<Rect> {
        if round_stroke.is_none() && crate::import_lines::slants(xf) && glyphs.iter().any(|glyph| glyph.stroke.is_some()) {
            return None;
        }
        let painted = |glyph: &GlyphRun| {
            let reach = glyph.reach();
            if contains(self.crop_box, reach) { reach } else { glyph.painted_box() }
        };
        glyphs.iter().map(painted).chain(ink.iter().copied()).reduce(|a, b| a.union(b))
    }

    /// Does a clip to `path`, a polygon covering the artboard, cut some of `n`? Art without bounds
    /// shows nothing to cut.
    fn cuts(&self, path: &BezPath, n: &Node) -> bool {
        self.reach(n).is_some_and(|b| !craft_geom::hit::polygon_covers_rect(path, b, 0.01))
    }

    /// Write the glyphs kept as outlines so far. Anything else written does this first
    /// ([`Self::push_node`]), and so does the end of the text ([`Self::flush_text`]).
    ///
    /// Text knockout, on unless the file turns it off, makes the glyphs of a text object one
    /// element: where two overlap the later one replaces the earlier one, and the two do not
    /// composite. One path of all the glyphs next to each other that are drawn alike paints so.
    /// Several such paths that show what is below them and may overlap go in a knockout group.
    fn write_glyphs(&mut self) {
        for e in std::mem::take(&mut self.glyphs).elements {
            let object = e.object();
            let TextElement { runs, line, .. } = e;
            let masked_apart = line && self.mask.is_some();
            if masked_apart {
                self.flush_masked();
            }
            let Some(runs) = self.replace_below(runs, object) else { continue };
            let object = object.filter(|_| runs.iter().any(|r| r.text.spanned));
            // The group counts as an object too. Without room for it all, the paths are cut off at
            // the most objects as any others are.
            if runs.iter().any(|r| self.composites(r.opacity)) && may_overlap(&runs) && self.objects_left > runs.len() {
                self.push_knockout(runs, object);
                if masked_apart {
                    self.flush_masked();
                }
                continue;
            }
            for r in runs {
                let first = !r.text.replaces;
                let Some(n) = self.outline_node(r) else { continue };
                self.span_art.extend(object.map(|object| (n.id, (object, first))));
                self.push_node(n);
                if masked_apart {
                    self.flush_masked();
                }
            }
        }
    }

    /// Groups see-through redraws with earlier glyphs from the same text object so only the last
    /// drawing shows at each point (ISO 32000-1, 9.3.8). Warns when a replaced glyph may show through
    /// and returns the runs when it cannot form a group with earlier art.
    fn replace_below(&mut self, runs: Vec<GlyphRun>, object: Option<usize>) -> Option<Vec<GlyphRun>> {
        // In a knockout group of the file each object replaces what is below it.
        if !runs.iter().any(|r| r.text.replaces && self.shows_through(r.opacity)) || self.open_groups.draws_elements() {
            return Some(runs);
        }
        let Some(reach) = runs.iter().map(GlyphRun::reach).reduce(|a, b| a.union(b)) else { return Some(runs) };
        let (from, complete) = object.map_or((None, false), |object| self.replaced_from(object, reach));
        let Some((object, from)) = object.zip(from) else {
            if !complete || !self.batch_has_replaced(&runs) {
                self.warn(SPAN_LETTERS_SHOW_BELOW);
            }
            return Some(runs);
        };
        if self.objects_left <= runs.len() {
            self.warn(SPAN_LETTERS_SHOW_BELOW);
            return Some(runs);
        }
        if !complete {
            self.warn(SPAN_LETTERS_SHOW_BELOW);
        }
        let mut first = false;
        let nodes: Vec<Node> = runs
            .into_iter()
            .filter_map(|r| {
                let replaces = r.text.replaces;
                let n = self.outline_node(r)?;
                first |= !replaces;
                Some(n)
            })
            .collect();
        if !nodes.is_empty() {
            self.knock_out_from(from, object, nodes, first);
        }
        None
    }

    /// How far the see-through strokes `glyphs` of a finished line of type reach where they replace fills
    /// of their text object ([`GlyphText::replaces`]) on a line finished before them. `None` where no such
    /// fill may show through them, and in a knockout group of the file.
    fn replaced_fills(&self, glyphs: &[GlyphRun], opacity: f32) -> Option<Rect> {
        let replaces = |g: &&GlyphRun| g.text.replaces && !g.path.elements().is_empty();
        if !self.shows_through(opacity) || self.open_groups.draws_elements() || glyphs.iter().any(|g| g.stroke.is_none()) {
            return None;
        }
        glyphs.iter().filter(replaces).map(GlyphRun::reach).reduce(|a, b| a.union(b))
    }

    /// Adds the type `n`, whose strokes replace the fills below them within `reach`
    /// ([`Self::replaced_fills`]), in one knockout group with the art of its text object there. Warns when
    /// some of the fills may show through it, and adds it on its own when it can't go in such a group or the
    /// line right before it takes its stroke ([`crate::import_lines::takes_stroke`]).
    fn push_replacing_line(&mut self, n: Node, reach: Rect) {
        self.write_glyphs();
        let last = self.stack.last().and_then(|f| f.children.last()).filter(|_| self.blend == BlendMode::Normal && self.mask.is_none());
        if last.is_some_and(|below| crate::import_lines::takes_stroke(below, &n, &self.lines)) {
            self.push_node(n);
            return;
        }
        let object = self.lines.get(&n.id).and_then(|line| line.knockout_object);
        let (from, complete) = object.map_or((None, false), |object| self.replaced_from(object, reach));
        // The group is an object too.
        let group = object.zip(from).filter(|_| self.objects_left > 1);
        if group.is_none() || !complete {
            self.warn(SPAN_LETTERS_SHOW_BELOW);
        }
        match group {
            Some((object, from)) => self.knock_out_from(from, object, vec![n], false),
            None => self.push_node(n),
        }
    }

    /// Adds `nodes`, drawn now, in one knockout group with the art from the one at `from` on, all of the
    /// text object `object` ([`Self::replaced_from`]). `first`: is a first drawing of a glyph among them?
    fn knock_out_from(&mut self, from: usize, object: usize, mut nodes: Vec<Node>, first: bool) {
        self.objects_left = self.objects_left.saturating_sub(nodes.len());
        let (mut elements, first_below) = self.take_replaced(from, object);
        for n in &mut nodes {
            lift_opacity(n);
            if self.blend != BlendMode::Normal {
                n.blend = self.blend;
            }
        }
        elements.extend(nodes.into_iter().map(Arc::new));
        let mut g = Node::group(self.id(), elements);
        g.knockout = Knockout::On;
        self.objects_left = self.objects_left.saturating_sub(1);
        self.span_art.insert(g.id, (object, first || first_below));
        // Each member keeps its blend mode. The search only joins unmasked art.
        self.emit(Arc::new(g), None);
    }

    /// Does each redraw among `runs` touch an earlier run that the span drew first at its place, which may be
    /// the one it replaces? `false` too when that takes more looks than are left.
    fn batch_has_replaced(&mut self, runs: &[GlyphRun]) -> bool {
        let mut first = Vec::with_capacity(runs.len());
        for run in runs {
            let reach = run.reach();
            if !run.text.replaces {
                first.push(reach);
                continue;
            }
            let Some(left) = self.replaced_looks_left.checked_sub(first.len()) else {
                self.replaced_looks_left = 0;
                return false;
            };
            self.replaced_looks_left = left;
            if !first.iter().any(|&before| touches(before, reach)) {
                return false;
            }
        }
        true
    }

    /// Takes the knockout group members and records whether they include type or a first drawing.
    fn take_replaced(&mut self, from: usize, object: usize) -> (Vec<Arc<Node>>, bool) {
        let mut elements: Vec<Arc<Node>> = vec![];
        let mut first = false;
        for mut n in self.take_children(from) {
            let art = self.span_art.remove(&n.id);
            first |= art.is_some_and(|(_, first)| first) || self.lines.get(&n.id).and_then(|line| line.knockout_object) == Some(object);
            let node = Arc::make_mut(&mut n);
            let (opacity, blend) = (node.opacity, node.blend);
            match node.children_mut().filter(|_| art.is_some()) {
                // Move the members into the new group and apply their old group's opacity and blend mode.
                Some(art) => {
                    self.objects_left = self.objects_left.saturating_add(1);
                    if opacity < 1.0 || blend != BlendMode::Normal {
                        for e in art.iter_mut().map(Arc::make_mut) {
                            e.opacity *= opacity;
                            if blend != BlendMode::Normal {
                                e.blend = blend;
                            }
                        }
                    }
                    if elements.is_empty() {
                        elements = std::mem::take(art);
                    } else {
                        elements.append(art);
                    }
                }
                None => {
                    lift_opacity(node);
                    elements.push(n);
                }
            }
        }
        (elements, first)
    }

    /// Returns the lowest index from which all objects can join the knockout group, and whether the
    /// search was complete. A match must include type or a first drawing of a glyph. The search is
    /// incomplete if it hits its limit or stops at overlapping art that may contain a replaced glyph.
    fn replaced_from(&mut self, object: usize, reach: Rect) -> (Option<usize>, bool) {
        let Some(frame) = self.stack.last().filter(|_| self.mask.is_none()) else { return (None, false) };
        let groups = if self.stack.len() == 1 { &self.root_groups } else { &frame.child_groups };
        let group = self.current_group();
        let mut looks_left = self.replaced_looks_left;
        let mut from = None;
        let mut complete = true;
        let mut first = false;
        for (i, n) in frame.children.iter().enumerate().rev() {
            let own = self.span_art.get(&n.id).copied();
            let line = self.lines.get(&n.id);
            let known_object = own.map(|(object, _)| object).or_else(|| line?.knockout_object);
            let of_object = known_object == Some(object);
            let unknown_line = line.is_some() && known_object.is_none();
            let masked = n.extras().mask.is_some();
            if !of_object && !unknown_line && !masked {
                break;
            }
            let joins = of_object && !masked && groups.get(i) == Some(&group);
            if !self.charge_reach(n, &mut looks_left) {
                complete = false;
                break;
            }
            let below = self.reach(n).is_some_and(|r| touches(r, reach));
            if !joins {
                complete = !below;
                break;
            }
            if below {
                from = Some(i);
                first |= line.is_some() || own.is_some_and(|(_, first)| first);
            }
        }
        self.replaced_looks_left = looks_left;
        (from, complete && (from.is_none() || first))
    }

    /// Takes the work of [`Self::reach`] for `n` off the looks `left`: one for each object at any depth in it,
    /// each glyph of its type and each [`POINTS_A_LOOK`] points of its paths. `false`, and none are left, when
    /// there aren't enough.
    fn charge_reach(&self, n: &Node, left: &mut usize) -> bool {
        let mut open = vec![n];
        while let Some(n) = open.pop() {
            if *left == 0 {
                return false;
            }
            let glyphs = self.lines.get(&n.id).map_or(0, |line| line.ink.len());
            let points = n.path_data().map_or(0, PathData::anchor_count);
            let looks = 1usize.saturating_add(glyphs).saturating_add(points / POINTS_A_LOOK);
            let Some(rest) = left.checked_sub(looks) else {
                *left = 0;
                return false;
            };
            *left = rest;
            open.extend(n.children().into_iter().flatten().map(|child| &**child));
        }
        true
    }

    /// Takes the objects from the one at `from` on out of the open frame.
    fn take_children(&mut self, from: usize) -> Vec<Arc<Node>> {
        let root = self.stack.len() == 1;
        let Some(f) = self.stack.last_mut() else { return vec![] };
        f.measured = f.measured.min(from);
        if root {
            self.root_groups.truncate(from);
        } else {
            f.child_groups.truncate(from);
        }
        f.children.split_off(from.min(f.children.len()))
    }

    /// The elements of a knockout group whose art is `children`: the contents of a knockout group
    /// among them take its place when their opacities differ ([`Self::push_knockout`]) or one of them
    /// has a blend mode, and so do those of a clip group ([`Self::clip_elements`]). They replace each
    /// other either way, an opacity within an element lessens what it knocks out ([`lift_opacity`]), and
    /// a blend mode within one does not reach the art below this group. An opacity that all of them have
    /// goes to their group instead. `depth`: the clip groups of the knockout group that `children` are
    /// in.
    ///
    /// The contents of a plain neutral group, such as the glyphs of a Type 3 font, are elements too. In
    /// no clip group the renderer draws them so, and the group keeps them. In one, the neutral group
    /// knocks out as a knockout group does, and its contents count as those of one. Such groups are the
    /// glyphs of a Type 3 font, nested no deeper than the readings of glyphs ([`MAX_NESTED`]), and the
    /// patches of a shading, which hold no group.
    ///
    /// Glyphs with a blend mode that are all the art of a knockout group are elements of this one
    /// ([`blended_glyphs`]). In a clip group they take the place of their neutral group, so that the clip
    /// group takes the blend mode.
    ///
    /// The objects of a group of [`Self::plain_groups`] take its place, so that they replace the art
    /// below them, and each other too, which the import says ([`GROUP_TAKEN_APART`]).
    ///
    /// Hidden art knocks out nothing, so it stays as it is.
    fn knockout_elements(&mut self, children: Vec<Arc<Node>>, depth: usize) -> Vec<Arc<Node>> {
        let mut out = Vec::with_capacity(children.len());
        for n in children {
            if !n.visible {
                out.push(n);
                continue;
            }
            let mut n = self.stencil_element(n);
            if matches!(n.kind, NodeKind::Group { clip: true, .. }) {
                self.clip_elements(n, depth, &mut out);
                continue;
            }
            if self.plain_groups.remove(&n.id).is_some() {
                let art = Arc::make_mut(&mut n).children_mut().map(std::mem::take).unwrap_or_default();
                // Objects with their opacity in their shape show through each other as elements too, but one
                // with a blend mode does not blend with the others.
                if !art.iter().all(|c| self.alpha_shapes.contains(&c.id) && c.blend == BlendMode::Normal) {
                    self.warn(GROUP_TAKEN_APART);
                }
                out.extend(self.knockout_elements(art, depth));
                continue;
            }
            if let Some(glyphs) = blended_glyphs(&n) {
                n = glyphs;
            }
            lift_opacity(Arc::make_mut(&mut n));
            let neutral = n.passes_knockout_through();
            if neutral && let Some(art) = Arc::make_mut(&mut n).children_mut() {
                *art = self.knockout_elements(std::mem::take(art), depth);
                if depth == 0 {
                    out.push(n);
                    continue;
                }
                if art.iter().any(|c| c.blend != BlendMode::Normal) {
                    out.append(art);
                    continue;
                }
            }
            let knocks_out = neutral || (n.knockout == Knockout::On && matches!(n.kind, NodeKind::Group { clip: false, .. }));
            // From an isolated group no blend mode reaches the art below, nor from an element with a mask.
            let blends = !n.isolate && n.extras().mask.is_none();
            if knocks_out {
                let group = Arc::make_mut(&mut n);
                if let Some(art) = group.children_mut() {
                    if !neutral && art.iter().any(|c| holds_opacity(c) || (blends && holds_blend(c))) {
                        *art = open_neutral_groups(std::mem::take(art));
                    }
                    let shared = take_shared_opacity(art);
                    group.opacity *= shared;
                }
            }
            let elements = if knocks_out { self.elements_of(&n) } else { None };
            match elements {
                Some(elements) => out.extend(elements),
                None => out.push(n),
            }
        }
        out
    }

    /// The elements that the contents of `n`, a knockout group in another one, make of the outer one when
    /// their opacities differ, one of them has a blend mode, or one has a soft mask and `n` has none or one
    /// that can be one mask with it ([`Self::masks_joined`]). Each takes the opacity, the blend mode and a
    /// copy of the soft mask of `n`. An object has one blend mode and one mask, so any other one of its own
    /// that `n` has too stays on it, in a group that has those of `n`.
    /// Nothing below an isolated group reaches its contents, which isolate instead. `None`: `n` stays one
    /// element if it is one of [`Self::whole_blends`], if there is no room for the copies and those groups,
    /// or if one with a mask would be in such a group and one may show an earlier one: in the group its mask
    /// would show what it knocks out.
    fn elements_of(&mut self, n: &Node) -> Option<Vec<Arc<Node>>> {
        if self.whole_blends.contains(&n.id) {
            return None;
        }
        let art = n.children().map_or(&[][..], Vec::as_slice);
        let mask = n.extras().mask.as_deref();
        let joined = self.masks_joined(art, mask, n.blend, n.isolate);
        let keeps_own = |c: &Arc<Node>, joined: bool| {
            (!n.isolate && n.blend != BlendMode::Normal && c.blend != BlendMode::Normal) || (mask.is_some() && c.extras().mask.is_some() && !joined)
        };
        let own: Vec<bool> = art.iter().zip(&joined).map(|(c, joined)| keeps_own(c, *joined)).collect();
        let groups = own.iter().filter(|own| **own).count();
        let differ = art.first().is_some_and(|a| art.iter().any(|c| c.opacity != a.opacity));
        let blends = !n.isolate && mask.is_none() && art.iter().any(|c| c.blend != BlendMode::Normal);
        // In the group, a mask of an object lessens what the group knocks out.
        let masked = n.knockout == Knockout::On && (joined.contains(&true) || (mask.is_none() && art.iter().any(|c| self.has_soft_mask(c))));
        if !differ && !masked && (!blends || groups > 0) {
            return None;
        }
        if art.iter().zip(&own).any(|(c, own)| *own && c.extras().mask.is_some()) && self.shows_through_itself(art) {
            return None;
        }
        // Each element takes a copy of the mask, whose objects count as the import's do, and so do those
        // of the masks in its art ([`Self::reid`] takes them all off). A mask with too many of those is
        // never copied ([`MaskCopy::of`]).
        let copies = mask.map_or(0, |m| match self.mask_copy(m) {
            copy if copy.points == usize::MAX => usize::MAX,
            copy => self.objects_of_uses(copy, art.len()),
        });
        // Two masks in one can take a group too.
        let both = |c: &&Arc<Node>| c.extras().mask.as_deref().zip(mask).is_some_and(|(own, mask)| self.both_masks_in_group(own, mask));
        let groups = groups + art.iter().zip(&joined).filter_map(|(c, joined)| joined.then_some(c)).filter(both).count();
        let elements = (copies != usize::MAX && copies.saturating_add(groups) <= self.objects_left).then(|| {
            self.objects_left -= groups;
            art.iter().zip(own).map(|(object, keeps_own)| self.element_of(n, object, keeps_own)).collect::<Option<Vec<_>>>()
        });
        let elements = elements.flatten();
        if elements.is_none() && joined.contains(&true) {
            self.warn(MASKS_SHOW_BELOW);
        }
        if elements.is_some() && self.mixes_shapes(n) {
            self.warn(GROUP_BLENDS_APART);
        }
        elements
    }

    /// The element that `object` of the knockout group `n` makes of the one round it, with what `n` has
    /// ([`Self::elements_of`]): in a group of its own where it `keeps_own` blend mode or mask. `None`: there
    /// is no room for a copy of the mask.
    fn element_of(&mut self, n: &Node, object: &Arc<Node>, keeps_own: bool) -> Option<Arc<Node>> {
        let mut c = Node::clone(object);
        if keeps_own {
            let opacity = std::mem::replace(&mut c.opacity, 1.0);
            c = Node::group(self.id(), vec![Arc::new(c)]);
            (c.opacity, c.knockout) = (opacity, Knockout::On);
        }
        c.opacity *= n.opacity;
        if n.isolate || n.blend != BlendMode::Normal {
            c.blend = n.blend;
        }
        if let Some(m) = n.extras().mask.as_deref() {
            let copy = self.fresh_mask(m.clone())?;
            let mask = match c.extras_if_any().and_then(|e| e.mask.take()) {
                Some(own) => self.both_masks(*own, copy),
                None => copy,
            };
            c.extras_mut().mask = Some(Box::new(mask));
        }
        c.isolate |= n.isolate;
        if !n.passes_knockout_through() && c.passes_knockout_through() {
            // All in it is opaque ([`open_neutral_groups`]), so it draws the same as one element,
            // which the knockout groups round this one do not look into again.
            c.knockout = Knockout::On;
        }
        Some(Arc::new(c))
    }

    /// The element of a knockout group that `n` makes when its opacity and its soft mask are part of its
    /// shape ([`Self::alpha_shapes`]); any other object, and one that is opaque, as it is. An element leaves
    /// the art below it where its shape is less than 1 (ISO 32000-1, 11.4.6 and 11.6.4.3), and in the
    /// document an opacity within an element does that where the element's own does not ([`lift_opacity`]).
    /// So the object goes in a group that does not knock out, one more object, and the group takes its blend
    /// mode. Without room for the group, the object stays as it is, with a warning.
    fn shape_element(&mut self, mut n: Arc<Node>) -> Arc<Node> {
        if !self.alpha_shapes.contains(&n.id) || !self.is_see_through(&n, 0) {
            return n;
        }
        let Some(left) = self.objects_left.checked_sub(1) else {
            self.warn(SHAPE_HIDES_BELOW);
            return n;
        };
        self.objects_left = left;
        let blend = if n.blend == BlendMode::Normal { n.blend } else { std::mem::replace(&mut Arc::make_mut(&mut n).blend, BlendMode::Normal) };
        let mut g = Node::group(self.id(), vec![n]);
        (g.blend, g.knockout) = (blend, Knockout::Off);
        Arc::new(g)
    }

    /// Is one of [`Self::alpha_shapes`] all of `art`, in the clip groups round it ([`clip_chain`])?
    fn is_lone_shape(&self, art: &[Arc<Node>]) -> bool {
        matches!(clip_chain(art).1, [only] if self.alpha_shapes.contains(&only.id))
    }

    /// Is a form of the art `children`, which has an opacity or a mask in a knockout group, one of
    /// [`Self::alpha_shapes`]? With alpha as shape (`alpha_is_shape`), the opacity and the mask of the form are
    /// part of its shape. The document tells those apart from an opacity inside the form only when every
    /// see-through object in it has its opacity and its mask in its shape too ([`Self::is_only_shape`]). An
    /// object with them in its shape stays apart from a form with an opacity or a mask that are not
    /// ([`Self::shape_lone`]). An opaque one may take them, and is no longer one of [`Self::alpha_shapes`].
    fn form_is_shape(&mut self, children: &mut [Arc<Node>], alpha_is_shape: bool) -> bool {
        if alpha_is_shape {
            return children.iter().all(|n| self.is_only_shape(n, 0));
        }
        if self.is_lone_shape(children) {
            self.shape_lone(children);
            if let [only] = clip_chain(children).1 {
                self.alpha_shapes.remove(&only.id);
            }
        }
        false
    }

    /// Is `n` opaque, or see-through only by objects of [`Self::alpha_shapes`]? `depth`: the objects `n` is in.
    fn is_only_shape(&self, n: &Node, depth: usize) -> bool {
        let plain = n.opacity >= 0.999 && n.extras().mask.is_none() && n.appearance.items.is_empty();
        !n.visible
            || self.alpha_shapes.contains(&n.id)
            || match n.children() {
                Some(art) if plain && depth < vectorcraft_doc::MAX_DEPTH => art.iter().all(|c| self.is_only_shape(c, depth + 1)),
                _ => !self.is_see_through(n, depth),
            }
    }

    /// Puts the one object that is all of `art`, in the clip groups round it ([`clip_chain`]), in the group
    /// that [`Self::shape_element`] gives it.
    fn shape_lone(&mut self, art: &mut [Arc<Node>]) {
        let mut inner = art;
        for _ in 0..clip_chain(inner).0 {
            // The first child of a clip group is its clip.
            let Some(next) = inner.first_mut().and_then(|n| Arc::make_mut(n).children_mut()).and_then(|c| c.get_mut(1..)) else { return };
            inner = next;
        }
        if let [only] = inner {
            *only = self.shape_element(Arc::clone(only));
        }
    }

    /// The element of a knockout group that `n` makes when it is an area filled with a pattern through
    /// an image mask ([`Self::fill_stencil`]) or an image with a color key, an explicit mask or a soft mask
    /// under `/AIS` ([`Self::placed_image_mask`]); any other object as it is. Such a mask bounds the shape of
    /// what is painted (ISO 32000-1, 8.9.6, 11.4.6 and 11.6.4.3), and an object's own opacity mask does not
    /// lessen what it knocks out. So the area goes in a group that does not knock out, one more object, and
    /// the group takes its opacity and blend mode. A group with a soft mask round one such area is that
    /// group already. Without room for the object, the area stays as it is, with a warning.
    fn stencil_element(&mut self, n: Arc<Node>) -> Arc<Node> {
        let mut n = self.shape_element(n);
        // Leaves the area opaque, and gives the opacity and the blend mode it had.
        let take = |area: &mut Node| {
            lift_opacity(area);
            if let Some(filled) = area.children_mut() {
                filled.iter_mut().for_each(|c| lift_opacity(Arc::make_mut(c)));
                // The clipping path of a clip group comes first, and has no opacity.
                let from = usize::from(filled.first().is_some_and(|c| matches!(c.kind, NodeKind::Path { clipping: true, .. })));
                let art = &mut filled[from..];
                // A gradient that stops at its ends is in a clip group of its own in the shading's box.
                area.opacity *= take_shared_opacity(art) * take_lone_opacity(art);
            }
            (std::mem::replace(&mut area.opacity, 1.0), std::mem::replace(&mut area.blend, BlendMode::Normal))
        };
        if stencil(&n, &self.stencil_masks) {
            let Some(left) = self.objects_left.checked_sub(1) else {
                self.warn(MASK_HIDES_BELOW);
                return n;
            };
            self.objects_left = left;
            let (opacity, blend) = take(Arc::make_mut(&mut n));
            let mut g = Node::group(self.id(), vec![n]);
            (g.opacity, g.blend, g.knockout) = (opacity, blend, Knockout::Off);
            return Arc::new(g);
        }
        let masked = n.extras().mask.is_some() && n.blend == BlendMode::Normal && matches!(n.kind, NodeKind::Group { clip: false, .. });
        if masked && matches!(n.children().map(Vec::as_slice), Some([only]) if stencil(only, &self.stencil_masks)) {
            let g = Arc::make_mut(&mut n);
            let isolate = g.isolate;
            if let Some([only]) = g.children_mut().map(Vec::as_mut_slice) {
                let only = Arc::make_mut(only);
                let (opacity, mut blend) = take(only);
                if isolate {
                    // The area has nothing outside its group to blend with.
                    std::mem::swap(&mut only.blend, &mut blend);
                }
                g.opacity *= opacity;
                (g.blend, g.knockout) = (blend, Knockout::Off);
            }
        }
        n
    }

    /// Adds the elements of a knockout group that the art of the clip group `n` in it makes to `out`.
    /// A clip bounds the shape of each object drawn in it and makes no element of its own (ISO
    /// 32000-1, 8.5.4). So objects next to each other of one opacity and blend mode go in one clip
    /// group, which takes both, and an object with a soft mask goes in one of its own, which takes the
    /// mask too. Each clip group after the first copies the clipping path. Its two objects and its
    /// anchors count before they are made. Without room for all the copies, or with transparency of its
    /// own, the clip group stays whole and takes the opacity that all of its art has. `depth`: the clip
    /// groups `n` is in. One in more than a document can nest stays as it is.
    fn clip_elements(&mut self, mut n: Arc<Node>, depth: usize, out: &mut Vec<Arc<Node>>) {
        let plain = n.has_default_transparency();
        let path = n.children().and_then(|c| c.first()).filter(|_| depth < vectorcraft_doc::MAX_DEPTH).cloned();
        let node = Arc::make_mut(&mut n);
        let Some((path, children)) = path.zip(node.children_mut()) else {
            out.push(n);
            return;
        };
        let mut art = self.knockout_elements(children.split_off(1), depth + 1);
        let alike =
            |a: &Arc<Node>, b: &Arc<Node>| a.opacity == b.opacity && a.blend == b.blend && a.extras().mask.is_none() && b.extras().mask.is_none();
        let runs: Vec<usize> = art.chunk_by(alike).map(<[_]>::len).collect();
        let copies = runs.len().saturating_sub(1);
        let anchors = copies.saturating_mul(path.path_data().map_or(0, PathData::anchor_count));
        let objects = copies.saturating_mul(2);
        if !plain || objects > self.objects_left || anchors > self.clip_anchors_left {
            let shared = take_shared_opacity(&mut art);
            children.extend(art);
            node.opacity *= shared;
            out.push(n);
            return;
        }
        self.objects_left -= objects;
        self.clip_anchors_left -= anchors;
        let mut art = art.into_iter();
        for (i, len) in runs.into_iter().enumerate() {
            let (id, path) = if i == 0 {
                (n.id, path.clone())
            } else {
                let mut copy = Node::clone(&path);
                copy.id = self.id();
                (self.id(), Arc::new(copy))
            };
            out.push(Arc::new(clip_element(id, path, art.by_ref().take(len).collect(), &self.stencil_masks)));
        }
    }

    /// Opens the group of [`Self::plain_groups`] that is all the art `children` of a knockout group, in
    /// the clip groups round it: its objects take its place there, and in `child_groups` if no clip
    /// group is round it. `false`: there is no such group.
    fn open_lone_group(&mut self, children: &mut Vec<Arc<Node>>, child_groups: &mut Vec<Option<usize>>) -> bool {
        let (depth, art) = clip_chain(children);
        let [only] = art else { return false };
        let id = only.id;
        let Some(groups) = self.plain_groups.remove(&id) else { return false };
        let mixed = self.mixed.remove(&id);
        let mut at = children;
        let mut clip = None;
        for _ in 0..depth {
            clip = at.last().map(|c| c.id);
            let Some(inner) = at.last_mut().and_then(|c| Arc::make_mut(c).children_mut()) else { return false };
            at = inner;
        }
        let art = at.pop().and_then(|mut g| Arc::make_mut(&mut g).children_mut().map(std::mem::take));
        at.extend(art.unwrap_or_default());
        if depth == 0 {
            *child_groups = groups;
        } else {
            if let Some(mixed) = mixed
                && let Some(clip) = clip.and_then(|id| self.mixed.get_mut(&id))
            {
                clip.drawn = mixed.drawn;
            }
            if let Some(clip) = clip.and_then(|id| self.whole_clips.get_mut(&id)) {
                clip.drawn = groups;
            }
        }
        true
    }

    /// Gives `each` the objects of `art`, those in clip groups and of the glyphs of a Type 3 font one by
    /// one, and how far each paints within the clips and `within`, bottom first. A clip group with
    /// transparency of its own, a group in more of them than a document can nest and the patches of a
    /// shading count as one object. Hidden art paints nothing. `depth`: the groups `art` is in.
    pub(super) fn painted_objects(&self, art: &[Arc<Node>], within: Option<Rect>, depth: usize, each: &mut dyn FnMut(&Arc<Node>, Rect)) {
        self.any_painted_object(art, within, depth, false, &mut |n, r| {
            each(n, r);
            false
        });
    }

    /// Stops at the first object for which `test` returns true. With `open_groups`, looks inside non-clip
    /// groups even if they have transparency of their own. Shading patches stay together.
    fn any_painted_object(
        &self,
        art: &[Arc<Node>],
        within: Option<Rect>,
        depth: usize,
        open_groups: bool,
        test: &mut dyn FnMut(&Arc<Node>, Rect) -> bool,
    ) -> bool {
        let cut = |r: Rect| within.map_or(r, |w| w.intersect(r));
        for n in art.iter().filter(|n| n.visible) {
            let found = if let NodeKind::Group { children, clip: true } = &n.kind
                && let Some((path, art)) = children.split_first()
                && n.has_default_transparency()
                && depth < vectorcraft_doc::MAX_DEPTH
            {
                self.any_painted_object(art, path.geometric_bounds().map(cut).or(within), depth + 1, open_groups, test)
            } else if (n.passes_knockout_through() || (open_groups && matches!(n.kind, NodeKind::Group { clip: false, .. })))
                && depth < vectorcraft_doc::MAX_DEPTH
                && let Some(art) = n.children()
                && !art.iter().any(|c| matches!(c.kind, NodeKind::Mesh(_)))
            {
                self.any_painted_object(art, within, depth + 1, open_groups, test)
            } else {
                self.reach(n).filter(|r| within.is_none_or(|w| w.overlaps(*r))).is_some_and(|r| test(n, cut(r)))
            };
            if found {
                return true;
            }
        }
        false
    }

    /// May an object of `art` show an earlier one of it?
    fn shows_through_itself(&self, art: &[Arc<Node>]) -> bool {
        let (mut below, mut shows) = (Painted::default(), false);
        self.painted_objects(art, None, 0, &mut |n, r| {
            shows = shows || (below.meets(r) && !hides_all_below(n));
            below.add(r);
        });
        shows
    }

    /// May art as far as `below` show through an object of `art`, the art of a group, painting within
    /// `within`? Not where an object on its own hides it, or one of up to 64 small opaque polygons
    /// ([`Cover`]) under the object in the group. `corners_left`: how many corners of those may be read,
    /// less what this reads. Once they are spent, the polygons hide nothing. Objects that are hidden, or
    /// on hidden layers, neither show nor hide any. `drawn`: the group each object was drawn in, as far
    /// as it is known.
    fn shows_below(&self, art: &[Arc<Node>], drawn: &[Option<usize>], within: Rect, below: &Painted, corners_left: &mut usize) -> bool {
        let mut covers: Vec<Cover> = vec![];
        for (i, n) in art.iter().enumerate() {
            if !n.visible || drawn.get(i).is_some_and(|g| self.shows(*g) == Shows::Nowhere) {
                continue;
            }
            let mut shows = false;
            self.painted_objects(std::slice::from_ref(n), Some(within), 0, &mut |n, r| {
                let mut hidden = || {
                    covers.iter().any(|c| {
                        let left = corners_left.checked_sub(c.corners());
                        *corners_left = left.unwrap_or(0);
                        left.is_some() && c.hides(r)
                    })
                };
                shows = shows || (below.meets(r) && !hides_all_below(n) && !hidden());
            });
            if shows {
                return true;
            }
            if let NodeKind::Path { path, .. } = &n.kind
                && covers.len() < 64
                && n.appearance.fill().is_some_and(|f| f.visible)
                && hides_all_below(n)
            {
                covers.extend(Cover::new(path));
            }
        }
        false
    }

    /// Where the art paints that the knockout groups open now hold so far as elements. The art of a
    /// group among them that does not knock out is what art over it in that group shows. Art on a hidden
    /// layer paints nothing. Everywhere,
    /// when more frames are open than may still be looked through ([`MAX_BELOW_FRAMES`]).
    fn art_below(&mut self) -> Painted {
        let mut below = Painted::default();
        if !self.open_groups.in_knockout() {
            return below;
        }
        let everywhere = Rect::new(f64::MIN, f64::MIN, f64::MAX, f64::MAX);
        let Some(left) = self.below_frames_left.checked_sub(self.stack.len()) else {
            below.add(everywhere);
            return below;
        };
        self.below_frames_left = left;
        let knocks_out = |f: &Frame| matches!(f.kind, FrameKind::Group { knockout: true, .. });
        let Some(first) = self.stack.iter().position(knocks_out).filter(|_| !self.open_groups.read_in_knockout()) else {
            // In a glyph's art, whose reading does not have the frames of the knockout group round it.
            below.add(everywhere);
            return below;
        };
        let mut elements = true;
        for i in first..self.stack.len() {
            if let FrameKind::Group { knockout, .. } = self.stack[i].kind {
                elements = knockout;
            }
            if !elements {
                continue;
            }
            let mut painted = std::mem::take(&mut self.stack[i].painted);
            let f = &self.stack[i];
            // Each slice is skipped before the zip, which would step through every measured child.
            let groups = f.child_groups.iter().skip(f.measured).copied().chain(std::iter::repeat(None));
            for (n, _) in f.children.iter().skip(f.measured).zip(groups).filter(|(_, g)| self.shows(*g) != Shows::Nowhere) {
                self.painted_objects(std::slice::from_ref(n), None, 0, &mut |_, r| painted.add(r));
            }
            below.extend(&painted);
            let f = &mut self.stack[i];
            (f.painted, f.measured) = (painted, f.children.len());
        }
        below
    }

    /// Is a group of [`Self::plain_groups`] among `art`, or in the clip groups and the glyphs of Type 3
    /// fonts of it? `depth`: the groups `art` is in.
    fn holds_plain_group(&self, art: &[Arc<Node>], depth: usize) -> bool {
        art.iter().any(|n| match &n.kind {
            NodeKind::Group { children, clip } if *clip || n.passes_knockout_through() => {
                depth < vectorcraft_doc::MAX_DEPTH && self.holds_plain_group(children, depth + 1)
            }
            _ => self.plain_groups.contains_key(&n.id),
        })
    }

    /// Keeps the groups of [`Self::plain_groups`] among the art `children` of a knockout group that let
    /// no art of it show, nor of the knockout groups round it ([`Self::shows_below`]): each is one
    /// element, whose objects show through each other.
    fn keep_groups(&mut self, children: &[Arc<Node>]) {
        // The groups can be those of a knockout group round this one.
        if self.plain_groups.is_empty() || !self.holds_plain_group(children, 0) {
            return;
        }
        let (mut below, mut kept) = (self.art_below(), vec![]);
        let mut corners_left = self.cover_corners_left;
        self.painted_objects(children, None, 0, &mut |n, r| {
            let art = n.children().map_or(&[][..], Vec::as_slice);
            if self.plain_groups.contains_key(&n.id) && !(below.meets(r) && self.shows_below(art, self.layers_in(n), r, &below, &mut corners_left)) {
                kept.push(n.id);
            }
            below.add(r);
        });
        self.cover_corners_left = corners_left;
        for id in kept {
            self.plain_groups.remove(&id);
        }
    }

    /// Notes the groups among the art `children` of a knockout group that stay one element for their blend
    /// mode ([`Self::whole_blends`]): the groups that [mix their objects](Self::mixes_shapes) and that are
    /// over no art of it, nor of the knockout groups round it. `within`: the form's clips. `below`: that art,
    /// up to `children`. `None`: that of the groups open now ([`Self::art_below`]). The others are taken
    /// apart, so that they hide the art below them.
    fn keep_mixed_blends(&mut self, children: &[Arc<Node>], within: Option<Rect>, below: Option<Painted>) {
        if !self.any_element(children, within, 0, &mut |n, _| self.mixes_shapes(n)) {
            return;
        }
        let (mut below, mut kept) = (below.unwrap_or_else(|| self.art_below()), vec![]);
        self.any_element(children, within, 0, &mut |n, r| {
            if !below.meets(r) && self.mixes_shapes(n) {
                kept.push(n.id);
            }
            below.add(r);
            false
        });
        self.whole_blends.extend(kept);
    }

    /// [`Self::any_painted_object`] for the elements of a knockout group with the art `art`: the objects of
    /// each group of [`Self::plain_groups`] take its place ([`Self::knockout_elements`]). `depth`: the groups
    /// of those that `art` is in.
    fn any_element(&self, art: &[Arc<Node>], within: Option<Rect>, depth: usize, test: &mut dyn FnMut(&Arc<Node>, Rect) -> bool) -> bool {
        self.any_painted_object(art, within, 0, false, &mut |n, r| match n.children() {
            Some(inner) if depth < vectorcraft_doc::MAX_DEPTH && self.plain_groups.contains_key(&n.id) => {
                self.any_element(inner, Some(r), depth + 1, test)
            }
            _ => test(n, r),
        })
    }

    /// Does the knockout group `n` show at one point a mix of two of its objects that its blend mode blends
    /// another way than one after the other? A mask that bounds the shape of an object
    /// ([`Self::stencil_element`]) can leave part of an earlier one at each point (ISO 32000-1, 11.4.6).
    fn mixes_shapes(&self, n: &Node) -> bool {
        if n.knockout != Knockout::On || blends_mixes_alike(n.blend) {
            return false;
        }
        let mut below = Painted::default();
        self.any_painted_object(n.children().map_or(&[][..], Vec::as_slice), None, 0, false, &mut |c, r| {
            let mixes = below.meets(r) && contains_stencil_element(c, &self.stencil_masks, &self.alpha_shapes, 0);
            below.add(r);
            mixes
        })
    }

    /// The path that glyphs `run` are kept as. `None` when their stroke's line paints nothing
    /// ([`Self::line_node`]).
    fn outline_node(&mut self, run: GlyphRun) -> Option<Node> {
        let mut n = match &run.stroke {
            None => {
                let mut f = FillLayer::new(run.paint);
                (f.opacity, f.overprint) = (run.opacity, run.overprint);
                let ap = Appearance { items: vec![AppearanceItem::Fill(f)], ..Default::default() };
                Node::path(self.id(), PathData::from_bezpath(&run.path), ap)
            }
            Some(p) => self.line_node(&run.path, run.ctm, p, (run.paint, run.opacity, run.overprint))?,
        };
        let of_line = n.name.as_deref() == Some(LINE_OUTLINE);
        n.name = Some(if of_line { TEXT_LINE_OUTLINES } else { TEXT_OUTLINES }.into());
        Some(n)
    }

    /// Is art drawn now at `opacity` see-through, blended, or under any soft mask?
    pub(super) fn composites(&self, opacity: f32) -> bool {
        opacity < 0.999 || self.next_mask().is_some() || self.next_blend() != BlendMode::Normal
    }

    /// Does art drawn now at `opacity` show what is below it? A soft mask that is only black and white, or
    /// opaque, does not make it do so.
    pub(super) fn shows_through(&self, opacity: f32) -> bool {
        opacity < 0.999 || self.next_blend() != BlendMode::Normal || self.mask_shows_below()
    }

    /// Warn when a see-through Type 3 glyph shown by `text` at `opacity`, in a span with replacement
    /// text, is over one that it [replaces](GlyphText::replaces): the type of that one doesn't tell its text
    /// object, so the two go in no knockout group. `see_through`: its art shows what is below it.
    pub(super) fn note_type3_over(&mut self, text: GlyphText, opacity: f32, see_through: bool) {
        if text.replaces && (see_through || self.shows_through(opacity)) && !self.open_groups.draws_elements() {
            self.warn(SPAN_LETTERS_SHOW_BELOW);
        }
    }

    /// Can the soft mask show art at part of its strength? This includes partial constant opacity and
    /// spatial masks identified by [`Self::gray_mask`].
    fn mask_shows_below(&self) -> bool {
        match self.next_mask().map(Arc::as_ref) {
            Some(MaskSpec::Opacity(a)) => *a > 0.0 && *a < 0.999,
            Some(MaskSpec::Mask(_)) => self.gray_mask().is_some(),
            None => false,
        }
    }

    /// The text-showing operator of a glyph drawn now. With text knockout off, a glyph kept as an
    /// outline gets its own element when its fill or stroke is see-through, blended, or under any soft
    /// mask. The glyph's fill and stroke share that element.
    pub(super) fn glyph_text(&self) -> GlyphText {
        let Some(&(show, operator, object)) = self.shown.open.last() else { return GlyphText::default() };
        let least = [show.fill, show.stroke].into_iter().flatten().reduce(f32::min);
        let blended = self.next_blend() != BlendMode::Normal || self.mask_shows_below();
        let hidden = matches!(self.next_mask().map(Arc::as_ref), Some(MaskSpec::Opacity(a)) if *a <= 0.0);
        let see_through = !hidden && least.is_some_and(|opacity| opacity < 0.999 || blended);
        GlyphText {
            operator,
            object: show.knockout.then_some(object),
            apart: !show.knockout && least.is_some_and(|opacity| self.composites(opacity)),
            see_through,
            stroke_alone: see_through && !blended && show.fill.is_none_or(|opacity| opacity >= 0.999),
            fill_stroke: show.fill.is_some() && show.stroke.is_some(),
            spanned: false,
            replaces: false,
        }
    }

    /// Finish the open line of type ([`Self::end_text`]) and the outlines it was kept as before
    /// something else is drawn: a path, an image, a Type 3 glyph's art, or a change of blend mode
    /// or soft mask. Nothing is drawn between a text-showing operator's fill pass and its stroke
    /// pass, so no stroke drawn after this goes over a glyph finished before it either: the glyphs
    /// of lines finished before their stroke pass could end are forgotten ([`Self::park_text`]).
    pub(super) fn flush_text(&mut self) {
        self.finish_text();
        self.actual.end_pass();
    }

    /// [`Self::flush_text`] before art of the open span itself, whose glyphs are still compared with
    /// those drawn after it.
    fn finish_text(&mut self) {
        self.end_text();
        self.write_glyphs();
        self.lost = None;
        self.fill_pass.clear();
    }

    /// Finish the open line of type, after the lines parked before it ([`Self::park_text`]). A
    /// line kept as outlines instead ([`reshaped`]) is left open, for an outline drawn next to join
    /// and for a stroke pass over it. This runs as the next line starts, and in the middle of a
    /// fill pass when one of its glyphs is kept as an outline: the glyphs of lines finished past
    /// the most kept before it are not forgotten here, as they are by [`Self::flush_text`].
    pub(super) fn end_text(&mut self) {
        self.settle_strokes();
        self.release_parked(usize::MAX);
        // A path in a span, or its next glyph on another line, ends a line whose characters its
        // glyphs may not have drawn yet: the file doesn't draw them here.
        self.note_undrawn();
        let glyphs = std::mem::take(&mut self.text_glyphs);
        if let Some(line) = self.text.take() {
            self.end_line(line, glyphs);
        }
    }

    /// Finish the first `n` parked lines ([`Self::park_text`]), in the order they were drawn.
    pub(super) fn release_parked(&mut self, n: usize) {
        let n = n.min(self.parked.len());
        if n == 0 {
            return;
        }
        let lines: Vec<_> = self.parked.drain(..n).collect();
        for (line, glyphs) in lines {
            self.end_line(line, glyphs);
        }
        self.glyphs.close();
    }

    /// The open line ends where glyph drawn next starts another. The reader fills every glyph of
    /// a text-showing operator before it strokes them (fill and stroke rendering): a line that a
    /// stroke may still be drawn over is parked instead of finished, so that the operator's
    /// stroke pass still finds the glyphs it filled when its kerning started a new line part way
    /// through (#8543). Any other line, or with `park` false, is finished with the lines parked
    /// before it.
    ///
    /// Parked lines are finished, oldest first, when the stroke pass goes past them (a stroke is
    /// drawn over a later line or the open one: [`Self::settle_strokes`]; or over none of them:
    /// [`Self::end_fills`]), when anything else ends the open line ([`Self::end_text`]), and
    /// beyond [`MAX_PARKED`] lines: the glyphs of those are kept for the stroke after them
    /// ([`Self::hold_stroke`]). A line finished here keeps them too ([`Self::end_text`]): the
    /// next line starting draws nothing else, and after a glyph kept as an outline there is no
    /// open line, so the operator's next glyph comes here in the middle of its fill pass.
    pub(super) fn park_text(&mut self, park: bool) {
        match self.text.take() {
            Some(line) if park && line.awaits_stroke() => {
                let glyphs = std::mem::take(&mut self.text_glyphs);
                self.parked.push((line, glyphs));
                let over = self.parked.len().saturating_sub(MAX_PARKED);
                if over > 0 {
                    let lost = self.lost.get_or_insert_default();
                    for (line, _) in self.parked.iter().take(over) {
                        lost.add(line);
                    }
                }
                self.release_parked(over);
            }
            line => {
                self.text = line;
                self.end_text();
                self.glyphs.close();
            }
        }
    }

    /// A boundary of stroke passes: no stroke drawn from now on goes over a glyph filled before
    /// it. The strokes held are matched ([`Self::settle_strokes`]), the parked lines finished, and
    /// the open line's glyphs filled so far closed to strokes ([`TextLine::end_fills`]). A stroke
    /// that goes over no glyph filled (stroked type of its own) is one: a stroke pass replays the
    /// glyphs its operator filled last, so a stroke after it isn't part of a pass over glyphs
    /// filled before it, and stroking those would draw it under the type of its own. The start
    /// and end of an ActualText span are too: a span's glyphs are stroked within it (#8543).
    pub(super) fn end_fills(&mut self) {
        self.lost = None;
        self.settle_strokes();
        self.release_parked(usize::MAX);
        if let Some(line) = &mut self.text {
            line.end_fills();
        }
    }

    /// The parked line at `slot` ([`Self::park_text`]), or the open line at the slot after them.
    fn line_at(&self, slot: usize) -> Option<&TextLine> {
        match self.parked.get(slot) {
            Some((line, _)) => Some(line),
            None if slot == self.parked.len() => self.text.as_ref(),
            None => None,
        }
    }

    /// The glyph filled right after the one at `at` (a line's slot and its index among the line's
    /// filled glyphs, as [`Self::next_fill`]): the next on its line, else the first of the line
    /// after it.
    fn after_fill(&self, (slot, i): (usize, usize)) -> (usize, usize) {
        match self.line_at(slot) {
            Some(line) if i.saturating_add(1) < line.filled_len() => (slot, i.saturating_add(1)),
            _ => (slot.saturating_add(1), 0),
        }
    }

    /// The first glyph filled after `after` that stroke `h` may go over
    /// ([`TextLine::next_filled`]), as its line's slot ([`Self::line_at`]) and its index among
    /// the line's filled glyphs: the lines in the order they were drawn, each line's glyphs in
    /// the order they were filled. From the first glyph with no `after`.
    fn next_fill(&self, after: Option<(usize, usize)>, h: &HeldStroke) -> Option<(usize, usize)> {
        let first = after.map_or(0, |(slot, _)| slot);
        (first..=self.parked.len()).find_map(|slot| {
            let from = match after {
                Some((s, i)) if s == slot => i.saturating_add(1),
                _ => 0,
            };
            let i = self.line_at(slot)?.next_filled(from, h.over())?;
            Some((slot, i))
        })
    }

    /// The last glyph filled before `before` that stroke `h` may go over ([`Self::next_fill`]).
    /// From the last glyph with no `before`.
    fn last_fill(&self, before: Option<(usize, usize)>, h: &HeldStroke) -> Option<(usize, usize)> {
        let last = before.map_or(self.parked.len(), |(slot, _)| slot);
        (0..=last).rev().find_map(|slot| {
            let until = match before {
                Some((s, i)) if s == slot => i,
                _ => usize::MAX,
            };
            let i = self.line_at(slot)?.last_filled(until, h.over())?;
            Some((slot, i))
        })
    }

    /// Hold stroke `h`, over a glyph filled on the open line or a parked one, until its stroke
    /// pass ends ([`Self::settle_strokes`]). `false`: no glyph filled after those the strokes
    /// held go over is one it may go over (the strokes held are matched first, and if it may go
    /// over none then, it isn't held either: it goes over the line as it stands).
    ///
    /// The reader fills all the glyphs of a text-showing operator, then strokes the same glyphs
    /// in the same order (fill and stroke rendering, #8015), so each stroke goes over the first glyph
    /// of its operator that it may go over after the one before it, also where the `TJ` draws the
    /// same glyph at the same place twice (its kerning goes back). Which glyph a stroke without an
    /// operator ([`StrokeOver::operator`]) goes over is only told once the pass has ended: it is
    /// matched by its font, place and text alone (#8543).
    ///
    /// The first stroke after lines were finished beyond [`MAX_PARKED`] ([`Self::park_text`])
    /// that may go over a glyph of theirs may be the start of their stroke pass, which no longer
    /// finds its first glyphs: it ends the pass ([`Self::end_fills`]) and is type of its own, as
    /// are the pass's strokes after it. Any other first stroke there is matched as ever: no
    /// stroke pass is due over those lines once another stroke is drawn.
    pub(super) fn hold_stroke(&mut self, mut h: HeldStroke) -> bool {
        if self.lost.take().is_some_and(|lost| lost.may_stroke(h.over())) {
            self.end_fills();
            return false;
        }
        if self.held.len() >= MAX_HELD {
            self.settle(false);
        }
        let mut first = self.next_fill(self.held.last().map(|l| l.first), &h);
        if first.is_none() && !self.held.is_empty() {
            self.settle_strokes();
            first = self.next_fill(None, &h);
        }
        let Some(first) = first else { return false };
        h.first = first;
        self.held.push(h);
        true
    }

    /// Match the strokes held ([`Self::hold_stroke`]) to the glyphs they go over, now that their
    /// stroke pass has ended, and stroke them. A stroke whose operator fills its glyphs too goes over
    /// the glyph found as it was held. The others stroke the glyphs filled last, in the order they
    /// were filled: each goes over the last glyph it may go over that is filled before the one the
    /// stroke after it goes over. So the glyphs of a word filled twice at the same place and then
    /// stroked are those filled last (#8015, #8543). Glyphs of a span that
    /// wait for its end are placed first ([`Self::place_span`]): something else is drawn after them.
    pub(super) fn settle_strokes(&mut self) {
        self.place_span();
        self.settle(true);
    }

    /// The glyphs the strokes `held` go over when they are the start of a stroke pass that goes
    /// on after them ([`MAX_HELD`]): the last glyphs filled one right after another that they
    /// may go over, in order, with at least as many glyphs filled from the first of them on as
    /// there are strokes held. The pass replays its operator's fill pass, the glyphs filled
    /// last, one right after another, right before the pass, so the strokes don't go over a
    /// glyph filled before those, nor skip one. For strokes without an operator
    /// ([`StrokeOver::operator`]), whichever operator filled the glyphs: one before it that filled
    /// the same glyphs at the same places stays unstroked, as the first glyphs of the pass are the
    /// last such run the pass still has room for. `None` when there are none, or beyond
    /// [`MAX_REPLAY_WORK`].
    fn replayed(&self, held: &[HeldStroke]) -> Option<Vec<(usize, usize)>> {
        let (head, rest) = held.split_first()?;
        let mut work = 0usize;
        // The glyphs filled from `at` on, up to as many as there are strokes held, each line
        // looked at counted as work.
        let left = |(slot, i): (usize, usize), work: &mut usize| {
            let mut n = 0usize;
            for s in slot..=self.parked.len() {
                if n >= held.len() {
                    break;
                }
                *work = work.saturating_add(1);
                if let Some(line) = self.line_at(s) {
                    n = n.saturating_add(line.filled_len().saturating_sub(if s == slot { i } else { 0 }));
                }
            }
            n.min(held.len())
        };
        let mut start = self.last_fill(None, head);
        while let Some(first) = start {
            start = self.last_fill(Some(first), head);
            work = work.saturating_add(1);
            // Too few glyphs filled after it for the strokes held: not where the pass starts.
            let short = left(first, &mut work) < held.len();
            if work > MAX_REPLAY_WORK {
                return None;
            }
            if short {
                continue;
            }
            let mut places = Vec::with_capacity(held.len());
            places.push(first);
            let mut at = first;
            for h in rest {
                work = work.saturating_add(1);
                if work > MAX_REPLAY_WORK {
                    return None;
                }
                at = self.after_fill(at);
                if !self.line_at(at.0).is_some_and(|line| line.fills_at(at.1, h.over())) {
                    break;
                }
                places.push(at);
            }
            if places.len() == held.len() {
                return Some(places);
            }
        }
        None
    }

    /// [`Self::settle_strokes`], each stroke without an operator ([`StrokeOver::operator`]) matched to
    /// the last glyph it may go over (`last`), or, when too many are held ([`Self::hold_stroke`]), as
    /// the start of a pass that goes on ([`Self::replayed`]).
    fn settle(&mut self, last: bool) {
        if self.held.is_empty() {
            return;
        }
        let held = std::mem::take(&mut self.held);
        let mut places = vec![];
        if last {
            let mut before = None;
            for h in held.iter().rev() {
                let found = if h.operator.is_some() { Some(h.first) } else { self.last_fill(before, h) };
                let Some(p) = found else { break };
                places.push(p);
                before = Some(p);
            }
            places.reverse();
        } else if held.iter().all(|h| h.operator.is_none())
            && let Some(p) = self.replayed(&held)
        {
            places = p;
        }
        // Each held stroke goes over the first glyph it may go over after the one before it
        // does ([`Self::hold_stroke`]), so the last ones are found too: this is only a guard.
        if places.len() != held.len() {
            places = held.iter().map(|h| h.first).collect();
        }
        // The slots of the parked lines finished so far, which the later places count in.
        let mut finished = 0usize;
        for (h, (slot, index)) in held.into_iter().zip(places) {
            let slot = slot.saturating_sub(finished);
            let parked = self.parked.len();
            // The lines before the one stroked are past the stroke pass: they are finished.
            self.release_parked(slot);
            finished = finished.saturating_add(slot.min(parked));
            let target = match self.parked.first_mut() {
                Some((line, glyphs)) if slot < parked => Some((line, glyphs)),
                _ => self.text.as_mut().map(|line| (line, &mut self.text_glyphs)),
            };
            if let Some((line, glyphs)) = target
                && line.stroke_filled_at(index, h.opacity, h.stroke, h.overprint)
            {
                if h.actual.is_some() {
                    let ink = || h.glyph.as_ref().map(GlyphRun::ink);
                    let own = h.glyph.as_ref().and_then(|_| line.note_span_stroke(index, glyphs.len()));
                    let apart = h.apart && h.glyph.is_some();
                    if apart {
                        line.strokes_apart.push(glyphs.len());
                    }
                    if apart || own.zip(h.glyph.as_ref()).is_some_and(|(own, g)| unlike(glyphs, own, g)) {
                        line.note_ink_over(ink);
                    } else {
                        line.note_stroke(h.opacity, ink);
                    }
                } else if let Some(g) = &h.glyph {
                    line.note_raised(g.reach(), || g.ink(), &mut self.line_pairs_left);
                } else {
                    line.note_blank_stroke();
                }
                // Its outline goes with the line's, in case the line comes in as outlines.
                glyphs.extend(h.glyph);
            }
        }
    }

    /// Finish `line` of type, whose `glyphs` are its outlines ([`Self::keep_glyph`]), which it may
    /// be kept as ([`Self::end_text`]). The strokes over glyphs of an ActualText span that its type
    /// would draw another way come in over it as outlines ([`unlike`]), and so do those that no type shows
    /// ([`TextLine::strokes_apart`]), also where the line has no text.
    fn end_line(&mut self, mut line: TextLine, glyphs: Vec<GlyphRun>) {
        let held = std::mem::take(&mut line.held);
        let line_file_font = line.file_font;
        let line_conflict = line.file_conflict;
        let line_type3 = line.has_type3;
        let measured = line.outlines_draw_text();
        let over_fill = line.over_fill;
        let textless = line.textless;
        let can_outline = !glyphs.is_empty() && !line_type3;
        // Type the file names itself (ActualText) is in reading order as it stands.
        let checked = can_outline && line.mapped();
        // A line with a glyph the file's font can't keep (another glyph for the same character)
        // is kept as outlines too, so each glyph draws as the file does. That holds for a line
        // whose painted glyphs are all blank too (a space under ActualText naming a letter): its
        // outlines draw nothing, as the file does, where its type would draw the letter.
        let blank = (line.ink.is_empty() || (line.has_actual_text() && !line.has_painted_ink)) && glyphs.is_empty() && !line_type3;
        let conflict = line_conflict && (can_outline || blank);
        let programs = std::mem::take(&mut line.programs);
        let unlike_type = |&(at, own): &(usize, Option<usize>)| glyphs.get(at).is_some_and(|g| unlike(&glyphs, own, g));
        let mut over: Vec<usize> = line.strokes_by_type().filter(unlike_type).map(|(at, _)| at).collect();
        over.append(&mut line.strokes_apart);
        over.sort_unstable();
        let strokes = line.split_strokes();
        // Only type of a text object with text knockout on is compared by it.
        let compared = glyphs.first().is_some_and(|g| g.text.object.is_some());
        if let Some((mut t, opacity, mut facts)) = line.finish_told(compared) {
            let as_drawn = facts.as_drawn.take();
            // The warning names why: the glyph conflict, else type that reshapes as it is set.
            let note = if conflict {
                Some(CONFLICTING_GLYPHS_NOTE)
            } else if checked && reshaped::reshapes(&t.plain_text()) {
                match self.reshaped_line(&t, as_drawn, &mut facts, !strokes.is_empty()) {
                    Some(read) => {
                        t = read;
                        None
                    }
                    None => Some(RESHAPED_TEXT_NOTE),
                }
            } else {
                None
            };
            let note = note.or_else(|| if can_outline { self.overlaps_note(&glyphs, over_fill, opacity, &strokes) } else { None });
            self.license_text_line(programs, note);
            if let Some(note) = note {
                self.outline_line(glyphs, note);
            } else {
                // Told by its glyphs: other operators may have begun since then.
                if let (Some(first), Some(last)) = (glyphs.first(), glyphs.last()) {
                    facts.knockout_object = first.text.object.filter(|&object| glyphs.iter().all(|g| g.text.object == Some(object)));
                    facts.apart = apart_line(&glyphs, !strokes.is_empty());
                    facts.fill_stroke = glyphs.iter().all(|g| g.text.fill_stroke).then_some((first.text.operator, last.text.operator));
                    let mut strokes = glyphs.iter().filter(|g| g.stroke.is_some()).peekable();
                    facts.strokes_own_fills = strokes.peek().is_some() && strokes.all(|g| g.text.fill_stroke);
                }
                let round_stroke =
                    if opacity >= 0.999 && crate::import_lines::round_stroke(&t, &facts).is_some() && round_strokes_clear_of_later_fills(&glyphs) {
                        glyphs
                            .iter()
                            .filter(|glyph| glyph.stroke.is_some() && !glyph.path.elements().is_empty())
                            .map(|glyph| glyph.ink().bounds())
                            .reduce(|a, b| a.union(b))
                    } else {
                        None
                    };
                let replaced = self.replaced_fills(&glyphs, opacity);
                facts.painted = measured.then(|| self.painted_box(t.xf, &glyphs, &facts.ink, round_stroke)).flatten();
                self.push_line(t, opacity, facts, strokes, (round_stroke, replaced));
                if !over.is_empty() {
                    self.note_covering_outlines(&glyphs, &over);
                    self.outline_line(glyphs_at(glyphs, &over), OUTLINED_TEXT_NOTE);
                }
            }
        } else if can_outline && textless {
            self.outline_line(glyphs, OUTLINED_TEXT_NOTE);
        } else if can_outline && (line_conflict || line_file_font) {
            // No text of its own: in a kept font, the rest of a span whose replacement went to an
            // earlier line (#13142). Type can't draw its glyphs, so they come in as outlines.
            self.outline_line(glyphs, CONFLICTING_GLYPHS_NOTE);
        } else if !over.is_empty() {
            self.outline_line(glyphs_at(glyphs, &over), OUTLINED_TEXT_NOTE);
        }
        // The strokes of its glyphs' outlines, right after it ([`import_lines`] makes them its stroke).
        for n in held {
            self.push_node(n);
        }
    }

    /// Count the programs of live type. A reshaped line can also become type on a second reading
    /// with the fonts kept on the first.
    fn license_text_line(&mut self, programs: HashSet<FileProgram>, note: Option<&str>) {
        if matches!(note, None | Some(RESHAPED_TEXT_NOTE)) {
            self.file_glyphs.license_line(programs);
        }
    }

    /// Return a warning when the `glyphs` of a line need outlines to show through each other
    /// where they overlap. With text knockout off each glyph composites with those below it,
    /// and with it on with those of other text objects (ISO 32000-1, 9.3.8). In a knockout group
    /// of the file each replaces them instead.
    /// Strokes over outlined fills (`over_fill`, [`TextLine::over_fill`]) that share their element
    /// use the last outlined line's warning, or the overlap warning if none is available.
    /// Otherwise, strokes of an operator that also fills with text knockout off stay type and
    /// warn when they overlap or the overlap check is inconclusive. Outlining those strokes
    /// alone would show each glyph's own fill through its stroke. The overlap check for fills
    /// runs when their line ends.
    /// A line of ActualText spans keeps its replacement text and warns when its glyphs overlap only through
    /// `strokes` (see [`TextLine::split_strokes`]) or the first overlap check is inconclusive.
    /// So does one whose glyphs knock each other out, at `opacity`, when those strokes cover later
    /// glyphs ([`Self::note_covering_strokes`]).
    fn overlaps_note(&mut self, glyphs: &[GlyphRun], over_fill: bool, opacity: f32, strokes: &LineStrokes) -> Option<&'static str> {
        if !glyphs.iter().any(|g| g.text.see_through) {
            return None;
        }
        if self.open_groups.draws_elements() {
            self.note_covering_strokes(glyphs, opacity, strokes, true);
            return None;
        }
        let kept = &self.glyphs;
        let with_kept_fill = |g: &GlyphRun| kept.filled_apart(g).or_else(|| kept.filled(g)).is_some();
        if over_fill && !kept.elements.is_empty() && glyphs.iter().any(with_kept_fill) {
            return Some(kept.outline_note.unwrap_or(OVERLAPPING_GLYPHS_NOTE));
        }
        // The glyphs of one text object are one element with text knockout on.
        let object = glyphs.first()?.text.object;
        if object.is_some() && glyphs.iter().all(|g| g.text.object == object) {
            self.note_covering_strokes(glyphs, opacity, strokes, false);
            return None;
        }
        let with_fills = over_fill && glyphs.iter().any(|g| g.text.apart && g.text.fill_stroke);
        let note = match paint_over_each_other(glyphs, with_fills, &mut self.overlap_work_left) {
            Some(false) => {
                self.note_covering_strokes(glyphs, opacity, strokes, false);
                return None;
            }
            Some(true) => OVERLAPPING_GLYPHS_NOTE,
            None => UNTOLD_OVERLAPS_NOTE,
        };
        if with_fills {
            self.warn(STROKES_KNOCK_OUT);
            return None;
        }
        let opacities = strokes.opacities();
        if !opacities.is_empty() && paint_over_without_strokes(glyphs, opacities, &mut self.overlap_work_left) == Some(false) {
            self.warn(SPAN_STROKES_OVER_FILLS);
            return None;
        }
        Some(note)
    }

    /// Warn when `strokes`, which come off a line of ActualText spans at `opacity`
    /// ([`TextLine::split_strokes`]), are over `glyphs` of the line that cover them in the file, or when
    /// that can't be told. The glyphs of one text object are one element with text knockout on, in which
    /// a later glyph replaces the earlier ones where it paints (ISO 32000-1, 9.3.8): a see-through stroke
    /// of an earlier glyph shows nothing under a later one. The line stays type with its replacement text
    /// all the same, which is VectorCraft's own rule. `in_group`: in a knockout group of the file.
    fn note_covering_strokes(&mut self, glyphs: &[GlyphRun], opacity: f32, strokes: &LineStrokes, in_group: bool) {
        let opacities = strokes.opacities();
        if opacities.is_empty() || self.warnings.iter().any(|w| w == SPAN_STROKES_OVER_FILLS) {
            return;
        }
        if strokes_cover_later_glyphs(glyphs, opacity, opacities, in_group, &mut self.overlap_work_left) != Some(false) {
            self.warn(SPAN_STROKES_OVER_FILLS);
        }
    }

    /// Warn when the strokes at `over` among the `glyphs` of a line of ActualText spans, which come in over
    /// its type as outlines, are over glyphs of the line that cover them in the file, or when that can't be
    /// told. The line keeps its replacement text whole, which is VectorCraft's own rule.
    fn note_covering_outlines(&mut self, glyphs: &[GlyphRun], over: &[usize]) {
        if self.warnings.iter().any(|w| w == SPAN_OUTLINES_OVER_LETTERS) {
            return;
        }
        if outlines_cover_later_glyphs(glyphs, over, &mut self.overlap_work_left) != Some(false) {
            self.warn(SPAN_OUTLINES_OVER_LETTERS);
        }
    }

    /// Keep glyph `g`, drawn now with text knockout off, as an outline of its own, which no glyph after it
    /// joins. The stroke of an operator that fills too goes in one element with the fill of its glyph: the
    /// two are a knockout group whatever the text knockout (ISO 32000-1, 11.7.4.4).
    fn outline_apart(&mut self, g: GlyphRun) {
        if !g.text.fill_stroke {
            self.push_apart(g);
            return;
        }
        let has_room = self.glyphs.has_room(&g, true, self.objects_left);
        match self.glyphs.filled_apart(&g) {
            Some(at) if has_room => self.glyphs.stroke_apart(at, g),
            _ => {
                if !has_room && self.objects_left > 0 {
                    self.warn(GLYPHS_PARTED);
                }
                self.start_glyphs(g, true);
            }
        }
        self.glyphs.close();
    }

    /// Whether a stroke over an earlier ActualText span of the open line, which comes in as an object
    /// over that line ([`TextLine::split_strokes`]), would be over the glyph `drawn` next too if it
    /// went on the line: the file has the glyph on top, so it starts another line.
    pub(super) fn under_strokes(&mut self, drawn: impl FnOnce() -> Option<GlyphRun>) -> bool {
        let Some(line) = self.text.as_mut().filter(|line| line.has_strokes_over()) else { return false };
        drawn().is_some_and(|glyph| line.covers(glyph.reach(), || glyph.ink(), &mut self.line_pairs_left))
    }

    /// [`Self::under_strokes`] for the glyph of a Type 3 font with cache key `key`, which `on_page` maps to
    /// the page, if it was read ([`Type3Sizes::read_ink`](super::type3_size::Type3Sizes::read_ink)).
    pub(super) fn type3_under_strokes(&mut self, key: u128, on_page: Affine) -> bool {
        let Some(line) = self.text.as_mut().filter(|line| line.has_strokes_over()) else { return false };
        let Some((reach, outline)) = self.type3_sizes.ink(key, on_page) else { return false };
        line.covers(reach, || GlyphInk::new(reach, outline.map(|path| on_page * path)), &mut self.line_pairs_left)
    }

    /// Type `t` of a finished line, which told `facts`, comes in at `opacity`, and the lines of
    /// `strokes` over it ([`TextLine::split_strokes`]), which are of its text object and operators.
    /// `round_stroke`: the area of its round strokes. `replaced`: that of the strokes that replace fills of
    /// an earlier line ([`Self::replaced_fills`]).
    fn push_line(
        &mut self,
        t: TextObject,
        opacity: f32,
        facts: LineFacts,
        strokes: LineStrokes,
        (round_stroke, replaced): (Option<Rect>, Option<Rect>),
    ) {
        let LineFacts { painted, knockout_object, apart, fill_stroke, strokes_own_fills, .. } = facts;
        let line = self.id();
        if let Some(bounds) = round_stroke {
            self.pages.round_strokes.insert(line, bounds);
        }
        let over = strokes.finish(&t, &facts).into_iter().map(|(t, opacity, told)| {
            let facts = LineFacts { painted, knockout_object, apart, fill_stroke, strokes_own_fills, as_drawn: None, over: Some(line), ..told };
            (t, opacity, facts)
        });
        for (t, opacity, mut facts) in std::iter::once((t, opacity, facts)).chain(over) {
            facts.lost_forms |= !draws_forms(&t, &std::mem::take(&mut facts.unchecked_forms));
            let id = if facts.over.is_some() { self.id() } else { line };
            let mut n = Node::new(id, NodeKind::Text(Box::new(t)));
            n.opacity = opacity;
            self.lines.insert(n.id, facts);
            match replaced.filter(|_| id == line) {
                Some(reach) => self.push_replacing_line(n, reach),
                None => self.push_node(n),
            }
        }
    }

    /// Write glyph outline `g` as a path that no other glyph joins, under a soft mask of its own.
    fn push_apart(&mut self, g: GlyphRun) {
        self.write_glyphs();
        self.flush_masked();
        if let Some(n) = self.outline_node(g) {
            self.push_node(n);
            self.flush_masked();
        }
    }

    /// Keep glyph `g`, drawn now, as an outline. It goes in one element with the glyphs kept before
    /// it when it is of their text object, when it is drawn as the last of them is and nothing below it
    /// shows, or when it strokes one that its operator filled.
    pub(super) fn outline_glyph(&mut self, g: GlyphRun) {
        if g.path.elements().is_empty() {
            return;
        }
        if g.text.apart {
            self.outline_apart(g);
            return;
        }
        let composites = self.composites(g.opacity);
        if self.glyphs.continues(&g, composites) || self.glyphs.same_object(&g) {
            self.join_glyphs(g, composites);
        } else if let Some(at) = self.glyphs.filled(&g).filter(|_| composites) {
            self.glyphs.merge_from(at);
            self.join_glyphs(g, composites);
        } else {
            self.write_glyphs();
            self.start_glyphs(g, false);
        }
    }

    /// Glyph `g`, of a `line` of type or not, starts an element of the glyphs kept as outlines. Those
    /// kept so far are written first when there is no room for it with them ([`KeptGlyphs::has_room`]),
    /// and it is left out once the import's objects are spent.
    fn start_glyphs(&mut self, g: GlyphRun, line: bool) {
        if !self.glyphs.has_room(&g, true, self.objects_left) {
            self.write_glyphs();
        }
        if self.objects_left == 0 {
            self.warn(TOO_MANY_OBJECTS);
            return;
        }
        self.glyphs.start(g, line);
    }

    /// Glyph `g` goes into the last element of the glyphs kept as outlines ([`KeptGlyphs::join`]), or
    /// starts one ([`Self::start_glyphs`]) when there is no room for it with them.
    fn join_glyphs(&mut self, g: GlyphRun, composites: bool) {
        let Some(line) = self.glyphs.elements.last().map(|e| e.line) else {
            self.start_glyphs(g, true);
            return;
        };
        let apart = !self.glyphs.shares_path(&g, composites);
        if self.glyphs.has_room(&g, apart, self.objects_left) {
            self.glyphs.join(g, composites);
        } else {
            self.write_glyphs();
            // With no objects left, `g` is left out instead.
            if composites && self.objects_left > 0 {
                self.warn(GLYPHS_PARTED);
            }
            self.start_glyphs(g, line);
        }
    }

    /// Keep the `glyphs` of a line of type as outlines, one element of the page for each text object
    /// they belong to. Record `note` for matching strokes and add it to the warnings. A line that
    /// strokes glyphs kept before it can share their element.
    fn outline_line(&mut self, glyphs: Vec<GlyphRun>, note: &'static str) {
        let mut started = false;
        for g in glyphs {
            if g.text.apart {
                self.outline_apart(g);
                started = false;
                continue;
            }
            let composites = self.composites(g.opacity);
            // Those of another text object are of another element, but in a path that hides what is below.
            started &= self.glyphs.continues(&g, composites) || self.glyphs.same_object(&g);
            if !std::mem::replace(&mut started, true) {
                let Some(at) = self.glyphs.filled(&g).filter(|_| composites) else {
                    self.start_glyphs(g, true);
                    continue;
                };
                self.glyphs.merge_from(at);
            }
            self.join_glyphs(g, composites);
        }
        self.glyphs.outline_note = Some(note);
        self.warn(note);
    }

    /// Emit the glyph outlines `runs` as one knockout group: at each point only the last of them
    /// shows. The group takes the blend mode and soft mask they are all drawn with, and the opacity
    /// they share: in a knockout group of the file, that makes it one element ([`lift_opacity`]).
    /// Opacities that differ (those of fills and strokes set apart, or changed within a text object)
    /// stay with the paths. A path left alone, the others' lines painting nothing, needs no group.
    /// `object`: the text object they are of, in a span with replacement text ([`Self::span_art`]).
    fn push_knockout(&mut self, runs: Vec<GlyphRun>, object: Option<usize>) {
        let shared = shared_opacity(&runs);
        let nodes: Vec<(Node, bool)> = runs
            .into_iter()
            .filter_map(|r| {
                let first = !r.text.replaces;
                self.outline_node(r).map(|n| (n, first))
            })
            .collect();
        if nodes.len() < 2 {
            for (n, first) in nodes {
                self.span_art.extend(object.map(|object| (n.id, (object, first))));
                self.push_node(n);
            }
            return;
        }
        self.objects_left = self.objects_left.saturating_sub(nodes.len());
        let mut paths = Vec::with_capacity(nodes.len());
        let mut first = false;
        for (mut n, first_run) in nodes {
            first |= first_run;
            lift_opacity(&mut n);
            if shared.is_some() {
                n.opacity = 1.0;
            }
            paths.push(Arc::new(n));
        }
        let mut g = Node::group(self.id(), paths);
        (g.knockout, g.blend, g.opacity) = (Knockout::On, self.blend, shared.unwrap_or(1.0));
        self.span_art.extend(object.map(|object| (g.id, (object, first))));
        self.push_node(g);
    }

    /// A stroke of the outline of the glyph just drawn, in the glyph's own paint, while every glyph
    /// before it on the open line was stroked so too, is held with the line instead of ending it
    /// (an editor writes type on a path glyph by glyph, each followed by the stroke added to the
    /// type). `false`: it isn't one. `true` also covers a stroke left out because there is no room
    /// for its points. `walked`: the path in the page's walk.
    pub(super) fn hold_glyph_stroke(
        &mut self,
        path: &BezPath,
        transform: Affine,
        paint: &craft::pdf::interpret::Paint<'_>,
        draw_mode: &PathDrawMode,
        walked: Option<Walked>,
    ) -> bool {
        let PathDrawMode::Stroke(props) = draw_mode else { return false };
        if self.mask.is_some() || self.blend != BlendMode::Normal || matches!(paint, craft::pdf::interpret::Paint::Pattern(_)) {
            return false;
        }
        let (p, opacity) = self.paint(paint, true, walked);
        let Some(line) = &self.text else { return false };
        let (Some(ink), Some(area)) = (line.ink.last(), line.ink_areas.last()) else { return false };
        if line.held.len() + 1 != line.ink.len() || opacity < 0.999 || !line.last_fill().is_some_and(|f| *f == p) {
            return false;
        }
        let mut bp = path.clone();
        bp.apply_affine(transform);
        if !outlines_glyph(&bp, *ink, area) {
            return false;
        }
        // Every painted path takes its turn in the scan's overprint list, a held one too.
        let overprint = self.path_overprint();
        // The type and the strokes held before this one are pushed first, the line as one object.
        let waiting = self.open_type_objects().saturating_sub(self.text_glyphs.len().saturating_sub(1));
        if !self.charge_beside(objects_of_points(path.elements().len()), waiting) {
            return true;
        }
        // Its line may paint nothing (a gap of its dashes), but the type is stroked all the same.
        let n = self.line_node(&bp, transform, props, (p.clone(), opacity, overprint)).unwrap_or_else(|| {
            let mean = mean_scale(transform);
            let mut st = stroke_layer(p, opacity, props, (mean, mean), self.strokes_in_range);
            st.overprint = overprint;
            self.unpainted_line(bp, st)
        });
        if let Some(line) = &mut self.text {
            line.held.push(n);
        }
        true
    }

    /// Convert a hayro paint to a VectorCraft paint and opacity (`stroke`: for a stroke; `walked`:
    /// what it paints in the page's walk, which names its ink).
    pub(super) fn paint(&mut self, p: &craft::pdf::interpret::Paint<'_>, stroke: bool, walked: Option<Walked>) -> (Paint, f32) {
        let pattern = matches!(p, craft::pdf::interpret::Paint::Pattern(_));
        let inks = walked.and_then(|w| self.scan.ink(w, stroke, pattern));
        match p {
            craft::pdf::interpret::Paint::Color(c) => {
                let [.., a] = c.to_rgba().components();
                (self.colors.solid(c, inks).paint(), a)
            }
            craft::pdf::interpret::Paint::Pattern(pat) => match pat.as_ref() {
                Pattern::Shading(sp) => {
                    // The ink names outlive the walk's borrow of `self`.
                    let inks = inks.map(<[String]>::to_vec);
                    let opacity = opacity_in_range(sp.opacity);
                    match self.function_shading(sp, inks.as_deref()) {
                        Some(paint) => (paint, opacity),
                        None => match shading_gradient(sp, &mut self.colors, inks.as_deref()) {
                            Some((g, _)) => (Paint::Gradient(Box::new(g)), opacity),
                            None => {
                                self.warn("shadings that can't be read as a gradient or gradient mesh (such as very large meshes) are imported as a flat grey");
                                (Paint::solid(Color::rgb(0.5, 0.5, 0.5)), opacity)
                            }
                        },
                    }
                }
                Pattern::Tiling(t) => {
                    let paint = self.tiling(t, stroke, false).map_or_else(
                        || {
                            self.warn("tiling patterns nested too deeply are imported as a flat grey");
                            Paint::solid(Color::rgb(0.5, 0.5, 0.5))
                        },
                        |(paint, _)| paint,
                    );
                    (paint, opacity_in_range(t.opacity))
                }
            },
        }
    }

    /// [`Self::paint`] for a path of its own, and the blend mode that the cell of its tiling pattern gives
    /// it, or Normal. A cell blends with what is below the path (ISO 32000-1, 11.6.7), and the tile of a
    /// swatch is drawn apart from it, so a blend mode that all of the cell has goes to the path. In a
    /// blend mode of the graphics state or of an open group, which replaces that of an object alone in the
    /// group, the cell keeps its own. So it does in a mask whose art is recolored
    /// ([`Builder::keeps_cells`]) and in a file this app wrote, whose swatches open as they were.
    pub(super) fn path_paint(&mut self, p: &craft::pdf::interpret::Paint<'_>, stroke: bool, walked: Option<Walked>) -> (Paint, f32, BlendMode) {
        if self.blend == BlendMode::Normal
            && !self.written_here
            && !self.keeps_cells
            && let craft::pdf::interpret::Paint::Pattern(pattern) = p
            && let Pattern::Tiling(t) = pattern.as_ref()
            && !self.stack.iter().any(|f| matches!(f.kind, FrameKind::Group { blend, .. } if blend != BlendMode::Normal))
            && let Some((paint, blend)) = self.tiling(t, stroke, true)
        {
            return (paint, opacity_in_range(t.opacity), blend);
        }
        let (paint, opacity) = self.paint(p, stroke, walked);
        (paint, opacity, BlendMode::Normal)
    }

    /// Read a soft mask, pattern cell or type 3 glyph (`read`) on its own: its art, in the
    /// coordinates `page` has. `None` when nested too deeply. The open type, the glyphs kept as
    /// outlines and the art drawn through the soft mask of the graphics state go on after it: a cell is
    /// read for the paint of each object drawn in its pattern, until it is known. Before a type 3 glyph,
    /// which draws on the page, that art ends.
    pub(super) fn nested(
        &mut self,
        page: Rect,
        blend: BlendMode,
        scope: Option<crate::import_scan::ImageScope>,
        read: impl FnOnce(&mut Self),
    ) -> Option<Vec<Arc<Node>>> {
        if self.nested >= MAX_NESTED {
            return None;
        }
        // The art of a type 3 glyph goes in the open group, after the changes that wait. That of a mask or a
        // cell does not.
        let glyph = matches!(scope, Some(crate::import_scan::ImageScope::Type3(_)));
        let (objects_left, apart) = (self.objects_left, self.objects_apart);
        let open_groups = if glyph { self.next_groups().inside() } else { Default::default() };
        let read_as_shape = self.next_alpha_is_shape();
        let outer_type3 = self.type3_run.take();
        let open_type = self.take_type();
        if glyph {
            self.flush_masked();
        }
        let saved = Saved {
            stack: std::mem::replace(&mut self.stack, vec![Frame::new(FrameKind::Root)]),
            root_groups: std::mem::take(&mut self.root_groups),
            blend: std::mem::replace(&mut self.blend, blend),
            mask: self.mask.take(),
            masked: std::mem::take(&mut self.masked),
            page: std::mem::replace(&mut self.page, page),
            type3_run: outer_type3,
            clip_pair: std::mem::take(&mut self.clip_pair),
            open_groups: std::mem::replace(&mut self.open_groups, open_groups),
            last_fill: if glyph { None } else { self.last_fill.take() },
        };
        let outer_scope = std::mem::replace(&mut self.image_scope, scope);
        let text_object = self.shown.object;
        let alpha_is_shape = std::mem::replace(&mut self.alpha_is_shape, read_as_shape);
        self.nested += 1;
        read(self);
        let art = self.close_frames();
        self.give_back_type(open_type);
        self.nested -= 1;
        self.shown.object = text_object;
        self.alpha_is_shape = alpha_is_shape;
        self.image_scope = outer_scope;
        (self.stack, self.root_groups, self.blend, self.mask, self.page, self.type3_run, self.clip_pair) =
            (saved.stack, saved.root_groups, saved.blend, saved.mask, saved.page, saved.type3_run, saved.clip_pair);
        self.open_groups = saved.open_groups;
        self.masked = saved.masked;
        // A stroke in a pattern still finds the fill drawn before its cell was read.
        if !glyph {
            self.last_fill = saved.last_fill;
            // What was read in it is among its objects.
            self.objects_apart = apart.saturating_add(objects_left.saturating_sub(self.objects_left));
        }
        Some(art)
    }

    /// What soft mask `m` does (read once per mask and placement).
    pub(super) fn soft_mask(&mut self, m: &SoftMask<'_>) -> Arc<MaskSpec> {
        let key = m.cache_key();
        if let Some((s, size)) = self.masks.get(&key)
            && size.fits(&self.art_size)
        {
            self.art_size.add(size, Affine::IDENTITY);
            return s.clone();
        }
        let page = self.page;
        let alpha = m.mask_type() == MaskType::Alpha;
        let mut transfer: Option<Transfer> = None;
        let inverted = m.transfer_function().is_some_and(|tf| {
            let read = Transfer::read(&mut self.transfers_left, |values| tf.apply_to(values));
            let inverts = read.inverts();
            transfer = Some(read);
            inverts
        });
        let recolored = alpha || transfer.as_ref().is_some_and(|t| !t.inverts() && !t.is_identity());
        let saved = (std::mem::replace(&mut self.white_images, alpha), std::mem::replace(&mut self.keeps_cells, recolored));
        let mut around = None;
        let scope = (!alpha).then(|| crate::import_scan::ImageScope::Mask(m.id()));
        let art = self.nested(page, BlendMode::Normal, scope, |b| {
            // The lines drawn before the mask, finished or kept aside by now, are none of its art.
            let size = b.art_size.unread();
            around = Some(std::mem::replace(&mut b.art_size, size));
            m.interpret(b);
        });
        let size = self.leave_size(around, Affine::IDENTITY);
        (self.white_images, self.keeps_cells) = saved;
        let spec = match art {
            Some(mut art) => {
                // A cover the file blends is art, not the Clip option: what is above may blend with it.
                // So is one that isolates its blending.
                let blended = art.first().is_some_and(|n| n.blend != BlendMode::Normal || n.isolate);
                unblend_bottom(&mut art);
                let backdrop = luminance(&crate::import_color::backdrop_color(&m.background_color()));
                let gray = gray_backdrop(m);
                // Its ink counts as painted, as in the check that adopts the profile alone.
                self.colors.icc_cmyk |= gray.is_some() && crate::import_color::paints_icc_cmyk(&m.background_color());
                if let Some(color) = gray.filter(|_| !hides_backdrop(&art, self.seen)) {
                    // Blending in the mask's art doesn't reach its backdrop.
                    if Node::children_blend(&art, &mut |n| n.blends_through()) || holds_blending_cell(&art, &self.cell_blends) {
                        let mut g = Node::group(self.id(), art);
                        g.isolate = true;
                        art = vec![Arc::new(g)];
                    }
                    let fill = Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(color)))], ..Default::default() };
                    art.insert(0, Arc::new(Node::path(self.id(), PathData::from_bezpath(&self.seen.to_path(0.1)), fill)));
                }
                let id = self.id();
                let bottom = if blended {
                    BottomCover::Art
                } else if self.written_here {
                    BottomCover::Backdrop
                } else {
                    BottomCover::Told(&self.cell_blends)
                };
                mask_spec(art, bottom, alpha, backdrop, inverted, page, |all| Node::group(id, all))
            }
            None => {
                self.warn(super::note_kind::DEEP_MASKS);
                transfer = None;
                MaskSpec::Opacity(1.0)
            }
        };
        let spec = Arc::new(match transfer {
            Some(t) => self.transferred(t, spec),
            None => spec,
        });
        self.note_gray(&spec);
        self.masks.insert(key, (spec.clone(), size));
        spec
    }

    /// What a soft mask that acts as `spec` does with its transfer function `t`: changes the colors
    /// of the mask's art and what is outside the art. `spec` inverts the mask for one that inverts.
    fn transferred(&mut self, mut t: Transfer, spec: MaskSpec) -> MaskSpec {
        if t.is_rough() {
            self.warn(TRANSFER_NOTE);
        }
        if let Some(opacity) = t.constant() {
            return MaskSpec::Opacity(opacity);
        }
        let mut m = match spec {
            MaskSpec::Opacity(a) => return MaskSpec::Opacity(t.at(a)),
            MaskSpec::Mask(m) => m,
        };
        if t.inverts() || t.is_identity() {
            return MaskSpec::Mask(m);
        }
        if blends(&m.art) {
            self.warn(TRANSFER_NOTE);
            m.invert ^= t.at(0.0) > t.at(1.0);
            return MaskSpec::Mask(m);
        }
        if std::mem::take(&mut m.invert) {
            t = t.of_inverted();
        }
        let inks = self.colors.mask_inks(&m.art, &self.images);
        if !weighing(inks, || t.apply(&mut m, &mut self.images, &mut self.mapped_images)) {
            self.warn(TRANSFER_NOTE);
        }
        let outside = t.at(if m.clip { 0.0 } else { 1.0 });
        m.clip = outside < 0.5;
        // Clip is black or white, within an 8-bit level: a gray outside the art is a rectangle.
        if (0.005..=0.995).contains(&outside) {
            let fill =
                Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::gray(1.0 - outside))))], ..Default::default() };
            let area = PathData::from_bezpath(&self.seen.to_path(0.1));
            let children = vec![Arc::new(Node::path(self.id(), area, fill)), m.art];
            m.art = Arc::new(Node::group(self.id(), children));
        }
        MaskSpec::Mask(m)
    }

    /// Function-based shading `sp` (painting with `inks`) as a paint, read the first time it is
    /// used and within the import's budget of function evaluations; `None` for other shadings.
    fn function_shading(&mut self, sp: &craft::pdf::interpret::pattern::ShadingPattern, inks: Option<&[String]>) -> Option<Paint> {
        let key = (sp.cache_key(), inks.map(<[String]>::to_vec));
        if let Some(paint) = self.function_paints.get(&key) {
            return Some(paint.clone());
        }
        let paint = match function_paint(sp, &mut self.colors, inks, &self.function_budget)? {
            FunctionPaint::Gradient(g) => Paint::Gradient(g),
            FunctionPaint::Average(c) => {
                self.warn(
                    "function-based shadings that aren't read as a gradient (their colour changes in two directions, they need too many stops, or the file has too many to read) are imported as their average colour",
                );
                Paint::solid(c)
            }
            FunctionPaint::Unread => {
                self.warn("function-based shadings that can't be read (their function or domain is invalid, or the file has too many to read) are imported as a flat grey");
                Paint::solid(Color::rgb(0.5, 0.5, 0.5))
            }
        };
        self.function_paints.insert(key, paint.clone());
        Some(paint)
    }

    /// Tiling pattern `t` as a pattern swatch's paint (the swatch made the first time), and the blend mode
    /// of the object it paints. When the object can take a blend mode (`lifts`), it gets the one that all
    /// of the cell has ([`shared_cell_blend`]), and the swatch's art has none. Else that is Normal.
    fn tiling(&mut self, t: &TilingPattern<'_>, stroke: bool, lifts: bool) -> Option<(Paint, BlendMode)> {
        // Inside an alpha mask only what the cell paints counts: a white swatch of its own, as uses
        // outside the mask keep the colours.
        let white = self.white_images;
        let key = (t.cache_key(), stroke, white);
        let tile = Rect::from_origin_size(t.bbox.origin(), (t.x_step.abs().max(1e-3) as f64, t.y_step.abs().max(1e-3) as f64));
        let xf = t.matrix * Affine::translate(tile.origin().to_vec2());
        let size = self.art_size.of_cell(t.matrix);
        if let Some((made, nearest)) = self.pattern_keys.get(&key).and_then(|readings| readings.known(&size, lifts, t.is_coloured())) {
            self.art_size.add(&made.size, t.matrix);
            let paint = (Paint::Pattern { pattern: made.name.clone(), xf }, made.art.object_blend());
            self.warn_nearest_size(nearest);
            return Some(paint);
        }
        // Outside an alpha mask the swatch's art keeps its colours, also in a mask whose art is
        // recoloured: patterns in it can give their blend modes to the objects they paint.
        let keeps_cells = self.keeps_cells;
        self.keeps_cells &= white;
        let mut around = None;
        let scope = crate::import_scan::ImageScope::Pattern(t.cache_key());
        let seen = std::mem::replace(&mut self.seen, t.bbox);
        let art = self.nested(Rect::ZERO, BlendMode::Normal, Some(scope), |b| {
            // What was drawn before the pattern is finished by now, for its own size, or kept aside
            // until the size is its own again.
            around = Some(std::mem::replace(&mut b.art_size, size));
            // A cell whose content can't be decoded is empty.
            let _ = t.interpret(b, Affine::IDENTITY, stroke);
        });
        self.seen = seen;
        self.keeps_cells = keeps_cells;
        let size = self.leave_size(around, t.matrix);
        let mut art = art?;
        if white {
            art.iter_mut().for_each(|n| vectorcraft_doc::node::whiten(Arc::make_mut(n)));
        }
        let cell = CellArt::of(&art, shared_cell_blend(&art, t.bbox, tile), lifts);
        let object = cell.object_blend();
        if let Some(made) = self.pattern_keys.entry(key).or_default().again(&cell, &size) {
            return Some((Paint::Pattern { pattern: made.name.clone(), xf }, object));
        }
        if cell.is_lifted() {
            unblend_cell(&mut art);
        }
        let name = self.colors.take_pattern_name(self.patterns.len() + 1);
        if let Some(found) = cell_blend(&art, &self.cell_blends) {
            self.cell_blends.insert(name.clone(), found);
        }
        if self.opaque_art(&art) {
            self.opaque_cells.insert(name.clone());
        }
        let mut def = PatternDef::new(&name, art);
        def.tile = tile;
        self.patterns.push(def);
        self.pattern_keys.entry(key).or_default().add(cell, name.clone(), size);
        Some((Paint::Pattern { pattern: name, xf }, object))
    }

    /// Warns when the cell came from the nearest size.
    fn warn_nearest_size(&mut self, nearest: bool) {
        if nearest {
            self.warn(NEAREST_SIZE);
        }
    }

    /// Does each object of `art` hide what is below it wherever it paints? `false` also when that is not
    /// told here: only paths in opaque colors and gradients and images without alpha, in groups and clips
    /// or not, are looked into.
    pub(super) fn opaque_art(&self, art: &[Arc<Node>]) -> bool {
        art.iter().all(|n| match &n.kind {
            // The first child of a clip group is its clip.
            NodeKind::Group { children, clip } => {
                n.has_default_transparency() && self.opaque_art(children.get(usize::from(*clip)..).unwrap_or_default())
            }
            // The white of an image that a color colorizes lets what is below show, unless the image is opaque.
            NodeKind::Image(i) => {
                n.has_default_transparency()
                    && (n.extras().colorize.is_none() || n.extras().colorize_opaque)
                    && !n.colorize_overprints()
                    && self.images.get(&i.key).is_some_and(|blob| crate::images::is_alpha_free(&blob.bytes))
            }
            _ => hides_all_below(n),
        })
    }

    /// Image `st` of one ink (`w` × `h` pixels) as the paint of its ink at 100 % (a spot swatch, a
    /// process plate or Registration, found by its colour space) and its tints as gray pixels
    /// ([`crate::import_image::tint_gray`]). `None` for another image, an ink whose colour can't
    /// be told, or tints that can't be read (with a warning): the image opens in RGB. The ink is
    /// only marked used once the tints are read.
    pub(super) fn separation_image(
        &mut self,
        st: &craft::pdf::syntax::object::Stream<'_>,
        cs: Option<&craft::pdf::syntax::object::Object<'_>>,
        w: u32,
        h: u32,
    ) -> Option<(Paint, Vec<u8>)> {
        let space = self.colors.array_space(&crate::import_image::one_ink_space(st, cs)?)?;
        let gray = crate::import_image::tint_gray(st, cs, w, h).map_err(|why| self.warn(why)).ok()?;
        Some((self.colors.native(space, &[1.0])?.paint(), gray))
    }

    /// Place a DeviceN image that mixes spot inks with other colorants as one native separated TIFF,
    /// a plate per ink in source order ([`crate::import_color::Colors::defined_raster_inks`] and
    /// [`crate::import_color::Colors::mixed_raster_inks`] say which images it keeps). `false` when
    /// the image's space doesn't mix a spot ink with other colorants, and, with a warning, when
    /// such an image can't be kept that way: the caller then draws its alternate appearance. A
    /// drawing context that can't keep it (overprint, blending, opacity, masks, groups) is decided
    /// apart from a plain one, so the same image drawn plainly elsewhere still keeps its plates.
    /// Returns `true` when cancellation stops the raster so the caller skips its fallback.
    pub(super) fn draw_mixed_raster(
        &mut self,
        key: u128,
        r: &craft::pdf::interpret::RasterImage<'_>,
        transform: Affine,
        space: Option<&craft::pdf::syntax::object::Object<'_>>,
    ) -> bool {
        use crate::import_image::{has_mask, ink_amounts, mixed_ink_pixels, mixed_ink_samples, mixed_ink_space};
        use vectorcraft_doc::cmyk::reserved;
        use vectorcraft_doc::separated::Separated;

        let key = key ^ 0xf183_5fd4_52cf_a495_d59b_ea39_86e3_1c79;
        let mkey = key ^ ALPHA_KEY;
        // The interpreter wraps each draw in a group for the image's fill opacity and blend.
        // Check that group and any enclosing transparency groups before consulting the cache.
        let plain = self.nested == 0
            // The overprint mode only matters while overprint is on.
            && !self.fill_overprint.0
            && self.blend == BlendMode::Normal
            && self.mask.is_none()
            && self.stack.iter().all(|f| match &f.kind {
                FrameKind::Group { opacity, blend, mask, isolate, knockout } => {
                    *opacity == 1.0 && *blend == BlendMode::Normal && mask.is_none() && !isolate && !knockout
                }
                _ => true,
            });
        let color_override = self.scan.cmyk_defaults.get(&r.stream().dict().obj_id()) != Some(&false);
        // Transfer functions change the alternate appearance, not the ink amounts.
        let plain = plain && !color_override && !self.scan.has_transfer_images;
        let (w, h) = (r.width(), r.height());
        if plain && let Some(&(sx, sy)) = self.raster_scales.get(&key) {
            let xf = transform * Affine::scale_non_uniform(f64::from(sx), f64::from(sy));
            let mask = self.placed_image_mask(mkey, r, xf);
            let hard = self.raster_is_hard(r, xf);
            self.add_image_masked(key, || None, Placed { xf, hard }, mask, None, false);
            return true;
        }
        if self.mixed_raster_declines.contains(&(key, plain)) {
            return false;
        }
        let Some((space, names)) = mixed_ink_space(space) else { return false };
        let read = (|| {
            if color_override {
                return Err(
                    "mixed DeviceN images with unsupported ink definitions, tint transforms, or color overrides use their alternate appearance",
                );
            }
            if !plain {
                return Err(crate::import_scan::MIXED_NESTED_IMAGE);
            }
            let bad_samples = "mixed DeviceN images with unsupported or unreadable samples or masks use their alternate appearance";
            let unsupported =
                "mixed DeviceN images with unsupported ink definitions, tint transforms, or color overrides use their alternate appearance";
            let unread = "mixed DeviceN images whose separated image could not be stored use their alternate appearance";
            let defined = if r.default_color_space().is_none() { self.colors.defined_raster_inks(&space, &names) } else { None };
            let (inks, samples, alpha, scales) = match defined {
                // Its mask, of any kind, is read once its plates are kept.
                Some(inks) => {
                    let (decoded, samples) = ink_amounts(r.stream(), names.len(), w, h).ok_or(bad_samples)?;
                    inks.shows_mix(&decoded, &samples).then_some(()).ok_or(unsupported)?;
                    (inks, samples, None, (1.0, 1.0))
                }
                None => {
                    let pixels = mixed_ink_pixels(r, names.len()).ok_or(bad_samples)?;
                    let inks = self.colors.mixed_raster_inks(&space, &names).ok_or(unsupported)?;
                    let img = mixed_ink_samples(r, &names, pixels).ok_or(bad_samples)?;
                    inks.shows(&img.samples).then_some(()).ok_or(unsupported)?;
                    (inks, img.samples, img.alpha, img.scale_factors)
                }
            };
            let any_mask = inks.defined() && has_mask(r.stream());
            let crate::import_color::RasterInks { mut plates, spots, .. } = inks;
            for (i, plate) in plates.iter_mut().enumerate() {
                plate.data = reserved(samples.len() / names.len()).map_err(|_| unread)?;
                plate.data.extend(samples.iter().skip(i).step_by(names.len()));
            }
            drop(samples);
            let separated = Separated::new(w, h, plates).ok_or(unread)?;
            if vectorcraft_doc::cancel::is_cancelled() {
                return Ok(None);
            }
            let blob = ImageBlob::separated_tiff(&separated, None, &[]).ok_or(unread)?;
            let alpha = match alpha {
                Some(a) if a.data.iter().any(|&v| v != 255) => {
                    Some(ImageBlob::new("image/png", super::state::gray_png(a.data, a.width, a.height).ok_or(unread)?))
                }
                _ => None,
            };
            Ok(Some((blob, alpha, any_mask, spots, scales)))
        })();
        let (blob, alpha, any_mask, spots, (sx, sy)) = match read {
            Ok(Some(image)) => image,
            Ok(None) => return true,
            Err(_) if vectorcraft_doc::cancel::is_cancelled() => return true,
            Err(why) => {
                self.mixed_raster_declines.insert((key, plain));
                self.warn(why);
                return false;
            }
        };
        if let Some(alpha) = alpha {
            let k = alpha.content_key();
            self.images.insert(k.clone(), alpha);
            self.image_keys.insert(mkey, (k, w, h));
        }
        let xf = transform * Affine::scale_non_uniform(f64::from(sx), f64::from(sy));
        let mask = if any_mask {
            // When it can't be decoded for its mask it is left out, with a warning, as a CMYK image is.
            let Ok(mask) = self.alpha_mask(key, r, xf) else { return true };
            mask
        } else {
            self.placed_image_mask(mkey, r, xf)
        };
        for (source, name, color) in spots {
            self.colors.mark_raster_ink(&source, &name, color);
        }
        let hard = self.raster_is_hard(r, xf);
        self.add_image_masked(key, || Some((blob, w, h)), Placed { xf, hard }, mask, None, false);
        self.raster_scales.insert(key, (sx, sy));
        true
    }

    pub(super) fn add_image(&mut self, key: u128, make: impl FnOnce() -> Option<(ImageBlob, u32, u32)>, placed: Placed) {
        self.add_image_masked(key, make, placed, None, None, false);
    }

    /// This returns the image's alpha (its soft mask, stencil mask or color key, at its own resolution)
    /// as a grayscale image over the image's pixels (`transform`). `Ok(None)` means the decoded alpha is
    /// opaque. `Err(())` means the image or mask could not be decoded or stored.
    pub(super) fn alpha_mask(&mut self, key: u128, r: &craft::pdf::interpret::RasterImage<'_>, transform: Affine) -> Result<Option<OpacityMask>, ()> {
        let mkey = key ^ ALPHA_KEY;
        if self.opaque.contains(&mkey) {
            return Ok(None);
        }
        if !self.image_keys.contains_key(&mkey) {
            let mut alpha = None;
            r.with_rgba(|_, a| alpha = Some(a), None);
            let alpha = alpha.ok_or_else(|| self.warn(super::note_kind::IMAGE_SKIPPED))?;
            self.keep_alpha(mkey, alpha)?;
        }
        Ok(self.placed_image_mask(mkey, r, transform))
    }

    /// The opacity mask that [`Self::keep_alpha`] kept with key `mkey`, over the pixels of the image `r`
    /// (`transform`), with hard pixels where the file draws them so ([`Self::mask_is_hard`]). One that bounds
    /// what the image paints ([`crate::import_image::mask_is_shape`]) goes in [`Self::stencil_masks`]. `None`:
    /// the alpha is opaque.
    pub(super) fn placed_image_mask(&mut self, mkey: u128, r: &craft::pdf::interpret::RasterImage<'_>, transform: Affine) -> Option<OpacityMask> {
        let hard = self.mask_is_hard(r, transform);
        let mask = self.placed_alpha_mask(mkey, r.width(), r.height(), Placed { xf: transform, hard })?;
        if crate::import_image::mask_is_shape(r) {
            self.stencil_masks.insert(mask.art.id);
        }
        Some(mask)
    }

    /// Keeps the decoded `alpha` of an image as a grayscale image of key `mkey`, which
    /// [`Self::placed_alpha_mask`] places, or notes that it is opaque. One kept already is not encoded
    /// again. `Err(())` means that it could not be stored.
    pub(super) fn keep_alpha(&mut self, mkey: u128, alpha: Option<LumaData>) -> Result<(), ()> {
        if self.image_keys.contains_key(&mkey) {
            return Ok(());
        }
        let Some(a) = alpha.filter(|a| a.data.iter().any(|v| *v < 255)) else {
            self.opaque.insert(mkey);
            return Ok(());
        };
        let png = gray_png(a.data, a.width, a.height).ok_or_else(|| self.warn(super::note_kind::IMAGE_SKIPPED))?;
        let blob = ImageBlob::new("image/png", png);
        let k = blob.content_key();
        self.images.insert(k.clone(), blob);
        self.image_keys.insert(mkey, (k, a.width, a.height));
        Ok(())
    }

    /// The opacity mask that [`Self::keep_alpha`] kept with key `mkey`, over an image of `w` × `h` pixels,
    /// which are `placed` on the page. `None`: the alpha is opaque.
    pub(super) fn placed_alpha_mask(&mut self, mkey: u128, w: u32, h: u32, placed: Placed) -> Option<OpacityMask> {
        let (k, mw, mh) = self.image_keys.get(&mkey).cloned()?;
        let xf = placed.xf * Affine::scale_non_uniform(f64::from(w) / f64::from(mw.max(1)), f64::from(h) / f64::from(mh.max(1)));
        Some(OpacityMask::new(self.image_object(k, (mw, mh), Placed { xf, ..placed }), true))
    }

    /// The image of `w` × `h` pixels stored under `key` as an object, `placed` on the page.
    fn image_object(&mut self, key: String, (width, height): (u32, u32), placed: Placed) -> Node {
        let image = ImageObject { key, width, height, xf: placed.xf, link: None, placement: Default::default(), pixels: None };
        let mut n = Node::new(self.id(), NodeKind::Image(Box::new(image)));
        if placed.hard {
            n.extras_mut().pixelated = true;
        }
        n
    }

    /// An image of key `key` (its blob made by `make` the first time), `placed` on the page, with opacity
    /// mask `mask` and the solid paint that colorizes it (`colorize`, for a grayscale image), which
    /// overprints when the interpreter says the image does ([`Self::image_overprint`]). With
    /// `opaque` the colorized image is opaque ([`vectorcraft_doc::NodeExtras::colorize_opaque`]), as
    /// an image in one ink is; without it, its white pixels are clear, as a stencil mask's are.
    pub(super) fn add_image_masked(
        &mut self,
        key: u128,
        make: impl FnOnce() -> Option<(ImageBlob, u32, u32)>,
        placed: Placed,
        mask: Option<OpacityMask>,
        colorize: Option<Paint>,
        opaque: bool,
    ) {
        let opaque = opaque && colorize.is_some();
        let overprint = colorize.as_ref().is_some_and(|p| self.image_overprint(p));
        let Some(mut n) = self.image_node(key, make, placed) else { return };
        n.extras_mut().mask = mask.map(Box::new);
        n.extras_mut().colorize = colorize.map(Box::new);
        n.extras_mut().colorize_overprint = overprint;
        n.extras_mut().colorize_opaque = opaque;
        self.push_node(n);
    }

    /// The image of key `key` (its blob made by `make` the first time), `placed` on the page. `None`,
    /// with a warning, when it can't be made.
    fn image_node(&mut self, key: u128, make: impl FnOnce() -> Option<(ImageBlob, u32, u32)>, placed: Placed) -> Option<Node> {
        let (k, w, h) = if let Some(v) = self.image_keys.get(&key).cloned() {
            v
        } else {
            let Some((blob, w, h)) = make() else {
                self.warn(super::note_kind::IMAGE_SKIPPED);
                return None;
            };
            // Content keys: placing this page into another document merges its images safely.
            let k = blob.content_key();
            self.images.insert(k.clone(), blob);
            self.image_keys.insert(key, (k.clone(), w, h));
            (k, w, h)
        };
        Some(self.image_object(k, (w, h), placed))
    }

    /// An image mask painted with a pattern: `area`, the image's outline on the page, filled with
    /// `paint`, a pattern swatch, or a gradient or gradient meshes in the shading's box and over its
    /// background ([`Self::shaded`]). Its opacity mask is the image mask as one painted white comes in
    /// (`key`, `gray` and `placed` as for [`Self::add_image_masked`]), so the two show the same pixels and share
    /// the image. `gray` is black where the mask paints: one that paints all of its area needs no opacity
    /// mask, and one that paints nothing leaves no object. In a nested reading it keeps the opacity mask: in
    /// a soft mask, [`fold_stop_opacity`] takes a gradient without one to cover what it masks.
    pub(super) fn fill_stencil(
        &mut self,
        key: u128,
        (gray, w, h): (Vec<u8>, u32, u32),
        paint: &craft::pdf::interpret::Paint<'_>,
        area: &BezPath,
        placed: Placed,
    ) {
        if gray.iter().all(|v| *v == u8::MAX) {
            return;
        }
        let mask = if self.nested == 0 && gray.iter().all(|v| *v == 0) {
            None
        } else {
            let Some(mut art) = self.image_node(key, || gray_png(gray, w, h).map(|png| (ImageBlob::new("image/png", png), w, h)), placed) else {
                return;
            };
            art.extras_mut().colorize = Some(Box::new(Paint::solid(Color::WHITE)));
            self.stencil_masks.insert(art.id);
            Some(OpacityMask::new(art, true))
        };
        let shading = match paint {
            craft::pdf::interpret::Paint::Pattern(p) => match p.as_ref() {
                Pattern::Shading(sp) => Some(sp),
                Pattern::Tiling(_) => None,
            },
            craft::pdf::interpret::Paint::Color(_) => None,
        };
        let boxed = shading.and_then(|sp| box_clip(sp, area.bounding_box()));
        // The walk doesn't count images: the inks are found by their color space.
        let content = if let Some(sp) = shading
            && let Some(meshes) = mesh_shading(sp, &mut self.colors, None)
        {
            let under = self.stencil_background(sp, area);
            let opacity = opacity_in_range(sp.opacity);
            let (opacity, both) = if under.is_some() { (1.0, opacity) } else { (opacity, 1.0) };
            // Without an opacity mask, a turned image's own outline bounds the mesh, not its box.
            let art = self.mesh_art(meshes, area, opacity, mask.is_none() && !is_rectangle(area));
            self.shaded(art, None, boxed.as_ref(), under.map(|n| (n, both)))
        } else {
            let (paint, opacity, blend) = self.path_paint(paint, false, None);
            // A gradient that doesn't extend past its ends paints only between them, over its background.
            let band = shading.and_then(|sp| extend_clip(sp, area.bounding_box()));
            let under = shading.filter(|_| band.is_some()).and_then(|sp| self.stencil_background(sp, area));
            let (opacity, both) = if under.is_some() { (1.0, opacity) } else { (opacity, 1.0) };
            let mut filled = self.stencil_area(area, paint, opacity);
            filled.blend = blend;
            self.shaded(Some(filled), band.as_ref(), boxed.as_ref(), under.map(|n| (n, both)))
        };
        if let Some(mut n) = content {
            n.extras_mut().mask = mask.map(Box::new);
            self.push_node(n);
        }
    }

    /// The outline `area` of an image mask filled with `paint`, which overprints when the interpreter says
    /// the image does ([`Self::image_overprint`]).
    fn stencil_area(&mut self, area: &BezPath, paint: Paint, opacity: f32) -> Node {
        let overprint = self.image_overprint(&paint);
        let mut fill = FillLayer::new(paint);
        (fill.opacity, fill.overprint) = (opacity, overprint);
        let look = Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() };
        Node::path(self.id(), PathData::from_bezpath(area), look)
    }

    /// [`Self::stencil_area`] in the background of `sp`, the shading that paints the image mask. `None`: it
    /// has none.
    fn stencil_background(&mut self, sp: &craft::pdf::interpret::pattern::ShadingPattern, area: &BezPath) -> Option<Node> {
        let paint = background_paint(sp, &mut self.colors, None)?;
        Some(self.stencil_area(area, paint, 1.0))
    }

    /// Mesh shadings filling `region` (document space): gradient meshes, clipped to the region
    /// when they reach past it, or always (`clip`: a stroke's outline, which a mesh can lie
    /// within the box of without filling it).
    pub(super) fn mesh_art(&mut self, meshes: Vec<vectorcraft_doc::live::GradientMesh>, region: &BezPath, opacity: f32, clip: bool) -> Option<Node> {
        let nodes: Vec<Arc<Node>> = meshes.into_iter().map(|m| Arc::new(Node::new(self.id(), NodeKind::Mesh(m)))).collect();
        let art = bounds(&nodes)?;
        let mut content = match <[Arc<Node>; 1]>::try_from(nodes) {
            Ok([one]) => Arc::unwrap_or_clone(one),
            Err(all) => Node::group(self.id(), all),
        };
        content.opacity *= opacity;
        if clip || !contains(region.bounding_box().inflate(0.5, 0.5), art) {
            let clip = self.clip_node(region, FillRule::NonZero);
            content = clipped(clip, content, self.id());
        }
        Some(content)
    }

    /// The object of `art`, painted with a shading: clipped to `band` (even-odd) where the shading stops at
    /// its ends, over `under`, the same shape in the shading's background, and both clipped to
    /// `boxed`, the shading's box. The background and the art are one paint: the opacity given
    /// with `under` (left out of both) applies to them together. `None`: it paints nothing.
    fn shaded(&mut self, art: Option<Node>, band: Option<&BezPath>, boxed: Option<&BezPath>, under: Option<(Node, f32)>) -> Option<Node> {
        let wrap = |b: &mut Self, path: Option<&BezPath>, rule: FillRule, n: Node| match path {
            Some(path) => {
                let clip = b.clip_node(path, rule);
                clipped(clip, n, b.id())
            }
            None => n,
        };
        let art = art.map(|art| wrap(self, band, FillRule::EvenOdd, art));
        let node = match under {
            Some((under, opacity)) => {
                let under = self.beside_band(under, band);
                let mut both = Node::group(self.id(), std::iter::once(under).chain(art).map(Arc::new).collect());
                both.opacity = opacity;
                both
            }
            None => art?,
        };
        Some(wrap(self, boxed, FillRule::NonZero, node))
    }

    /// The background `under` of a shading that paints in `band` ([`Self::shaded`]), clipped to the rest of
    /// its shape if it overprints. Where the shading paints, it replaces its background in all the inks of its
    /// color space (ISO 32000-1, 8.7.4.3 and 11.6.7). An overprinting gradient prints only the inks of its
    /// stops, so the other inks of a background below it would print there too.
    fn beside_band(&mut self, under: Node, band: Option<&BezPath>) -> Node {
        let overprints = under.appearance.items.iter().any(AppearanceItem::overprint);
        let band = band.filter(|band| overprints && !band.elements().is_empty());
        let Some((band, area)) = band.zip(under.visual_bounds()) else { return under };
        let clip = self.clip_node(&outside_band(area.inflate(1.0, 1.0), band), FillRule::EvenOdd);
        clipped(clip, under, self.id())
    }

    /// Add the object that [`Self::shaded`] makes. The `points` counted for the art
    /// ([`Self::charge`]) are free again when it paints nothing, or when the cell of its pattern left no
    /// room for it.
    pub(super) fn push_shaded(
        &mut self,
        art: Option<Node>,
        band: Option<&BezPath>,
        boxed: Option<&BezPath>,
        under: Option<(Node, f32)>,
        points: usize,
    ) {
        let Some(node) = self.shaded(art, band, boxed, under) else { return self.give_back(points) };
        let no_room = self.objects_left == 0;
        self.push_node(node);
        if no_room {
            self.give_back(points);
        }
    }

    /// The character of glyph `glyph` of font `key` that no mapping names, found by its outline in
    /// the installed face of the font's name ([`identify_glyph`]); cached per glyph.
    fn identified_char(&mut self, key: u128, glyph: u32, o: &craft::pdf::interpret::font::OutlineGlyph) -> Option<char> {
        if let Some(c) = self.identified.get(&(key, glyph)) {
            return *c;
        }
        let c = self.font_name(key, o).face.and_then(|f| identify_glyph(&f, &o.outline()));
        self.identified.insert((key, glyph), c);
        c
    }

    /// The form that glyph `o` of font `key` draws `text` in, when a feature of the installed face that
    /// draws the font gives it. Until the glyphs of the font tell that face, it can be each of the versions that
    /// draw the glyphs before, or else the face of the font's name or another version of it
    /// ([`other_versions`]).
    fn glyph_form(&mut self, key: u128, o: &craft::pdf::interpret::font::OutlineGlyph, text: &str) -> Option<Arc<DrawnForm>> {
        if !DrawnForm::may_be_of(text) {
            return None;
        }
        let glyph = (key, o.glyph_id().to_u32());
        if let Some(face) = self.matched.get(&key) {
            return self.forms.find(glyph, face.as_ref()?, text, || o.outline());
        }
        if let Some(told) = self.undecided.get(&key).filter(|told| !told.versions.is_empty()) {
            return told.versions.iter().find_map(|version| self.forms.find(glyph, version, text, || o.outline()));
        }
        let face = self.font_name(key, o).face?;
        let find = |face: &Arc<vectorcraft_text::FontFace>| self.forms.find(glyph, face, text, || o.outline());
        find(&face).or_else(|| other_versions(&face).find_map(|version| find(&version)))
    }

    /// The characters `text` of glyph `o` of font `key` as the glyph draws them ([`as_drawn`]), if it is
    /// `level` on its line. A bracket drawn in its own form for vertical type keeps its character:
    /// that form points up or down.
    fn drawn_text(&mut self, key: u128, o: &craft::pdf::interpret::font::OutlineGlyph, text: String, level: bool) -> String {
        let drawn = as_drawn(text.clone(), || level.then(|| o.outline()));
        let keeps = drawn != text && self.glyph_form(key, o, &text).is_some_and(|form| form.is_vertical());
        if keeps { text } else { drawn }
    }

    /// The installed face for the type in font `key`, whose name is that of `face`, as far as the glyphs up to
    /// `o` tell it. `o` draws `text`, and `upright` tells whether it is set in a column. `None` when no face of
    /// the family draws the font.
    fn told_face(
        &mut self,
        key: u128,
        o: &craft::pdf::interpret::font::OutlineGlyph,
        face: &Arc<vectorcraft_text::FontFace>,
        text: &str,
        upright: bool,
    ) -> Option<Arc<vectorcraft_text::FontFace>> {
        let glyph = (key, o.glyph_id().to_u32());
        let so_far = self.face_so_far(key, face);
        let told = self.undecided.get(&key);
        if told.is_some_and(|told| told.compared.contains(&glyph.1)) {
            return Some(so_far);
        }
        let style_told = told.is_some_and(|told| told.style_told);
        if let Some(c) = comparable(text, upright).filter(|_| !style_told) {
            return self.match_face(glyph, &so_far, c, &o.outline());
        }
        let version = self.narrow_versions(glyph, &so_far, text, &o.outline()).unwrap_or(so_far);
        if self.undecided.get(&key).is_some_and(|told| told.style_told && told.versions.len() == 1) {
            self.undecided.remove(&key);
            self.matched.insert(key, Some(version.clone()));
        }
        Some(version)
    }

    /// The face that the glyphs of font `key` took so far, or `face`, the one of its name.
    fn face_so_far(&self, key: u128, face: &Arc<vectorcraft_text::FontFace>) -> Arc<vectorcraft_text::FontFace> {
        self.undecided.get(&key).and_then(|told| told.versions.first()).unwrap_or(face).clone()
    }

    /// Keeps of the versions of `face` that drew the glyphs of font `key` so far those that draw `text` with
    /// `outline`, the one of its glyph `glyph`, by default or in a form. Gives the first of them, `face` before
    /// the others. `None` when none does, which leaves them as they are.
    fn narrow_versions(
        &mut self,
        (key, glyph): (u128, u32),
        face: &Arc<vectorcraft_text::FontFace>,
        text: &str,
        outline: &BezPath,
    ) -> Option<Arc<vectorcraft_text::FontFace>> {
        let told = self.undecided.entry(key).or_default();
        told.compared.insert(glyph);
        let draws = |version: &Arc<vectorcraft_text::FontFace>| {
            DrawnForm::is_usual(version, text, outline) || self.forms.find((key, glyph), version, text, || outline.clone()).is_some()
        };
        let mut drawing: Vec<_> = if told.versions.is_empty() {
            std::iter::once(face.clone()).chain(other_versions(face)).filter(draws).collect()
        } else {
            told.versions.iter().filter(|version| draws(version)).cloned().collect()
        };
        drawing.sort_by_key(|version| version.id() != face.id());
        let first = drawing.first()?.clone();
        told.versions = drawing;
        Some(first)
    }

    /// The installed face that draws the PDF glyph `glyph` for `c` in font `key`, whose type is in `face` so far
    /// ([`matching_face`]); `None` when none does. It is kept for the font once a glyph tells it. Where several
    /// versions of it draw the glyph, a later one can still tell another of them. After [`MAX_UNSURE_GLYPHS`]
    /// that told nothing it is the one nearest to any of them.
    fn match_face(
        &mut self,
        (key, glyph): (u128, u32),
        face: &Arc<vectorcraft_text::FontFace>,
        c: char,
        outline: &BezPath,
    ) -> Option<Arc<vectorcraft_text::FontFace>> {
        let text = c.to_string();
        let in_form = |face: &Arc<vectorcraft_text::FontFace>| self.forms.find((key, glyph), face, &text, || outline.clone()).is_some();
        let matched = match matching_face(face, c, outline, in_form) {
            FaceMatch::Face(found) => {
                if !found.style.eq_ignore_ascii_case(&face.style) {
                    self.undecided.remove(&key);
                }
                let version = self.narrow_versions((key, glyph), &found, &text, outline);
                match self.undecided.get_mut(&key) {
                    Some(told) if version.is_some() && told.versions.len() > 1 => {
                        told.style_told = true;
                        return version;
                    }
                    _ => version.or(Some(found)),
                }
            }
            FaceMatch::Blank => return Some(face.clone()),
            FaceMatch::Unlike => None,
            FaceMatch::Unsure(off, near) => {
                let told = self.undecided.entry(key).or_default();
                told.unsure += 1;
                told.nearest = nearer_face(told.nearest.take(), (off, near));
                if told.unsure < MAX_UNSURE_GLYPHS {
                    return Some(face.clone());
                }
                told.nearest.as_ref().map(|(_, face)| face.clone())
            }
        };
        self.undecided.remove(&key);
        self.matched.insert(key, matched.clone());
        matched
    }

    /// The type in the font of `look` is set in `face` from the glyph on that is being read. Where the glyphs
    /// before it took another face, those in the open and parked lines and in the open span take this one too,
    /// each in the form that it gives them. Their places stay. When `face` gives a glyph before it another cell in
    /// a column than the one it was placed by, or only one of the two faces gives it a cell, the pages are to be
    /// read again ([`Self::faces_to_read_with`]).
    fn settle_face(&mut self, look: &Look, face: &Arc<vectorcraft_text::FontFace>) {
        if self.settled.get(&look.font).is_some_and(|before| before.id() == face.id()) {
            return;
        }
        if self.settled.insert(look.font, face.clone()).is_none() {
            return;
        }
        let take_form = |form: &mut Arc<DrawnForm>| {
            if form.font() == look.font {
                self.forms.take_face(form, face);
            }
        };
        for line in self.parked.iter_mut().map(|(line, _)| line).chain(&mut self.text) {
            line.take_face(look, take_form);
        }
        self.actual.take_face(look, take_form);
        self.cells_moved |= self.forms.is_moved_by(look.font, face);
    }

    /// Notes the `form` that a glyph, by its font and its id, draws `text` in, if the glyph is placed `by_form`:
    /// one that the file sets vertically is placed by the metrics of the file. Only for a font whose face a later
    /// glyph can still tell. `outline` gives the glyph's outline.
    fn note_placed(&self, glyph: (u128, u32), text: &str, form: Option<&Arc<DrawnForm>>, by_form: bool, outline: impl FnOnce() -> BezPath) {
        if by_form && self.undecided.contains_key(&glyph.0) {
            self.forms.note_placed(glyph, text, form, outline);
        }
    }

    /// The face of the type in each embedded font, to read the pages again with them. `None` when each
    /// glyph was placed as that face has it in a column ([`Self::settle_face`]), or when the budgets of the
    /// import leave no room for it.
    pub(super) fn faces_to_read_with(&mut self) -> Option<HashMap<u128, Arc<vectorcraft_text::FontFace>>> {
        if !self.cells_moved || !self.can_read_again() {
            return None;
        }
        let mut faces = std::mem::take(&mut self.settled);
        // A font that came in as outlines after all is told by its glyphs again.
        faces.retain(|font, _| !matches!(self.matched.get(font), Some(None)));
        Some(faces)
    }

    /// The family and style of font `key` (drawing glyph `o`): the installed face of its PostScript
    /// name, else the available family its name reads as; whether it is available.
    fn font_name(&mut self, key: u128, o: &craft::pdf::interpret::font::OutlineGlyph) -> FontInfo {
        if let Some(n) = self.font_names.get(&key) {
            return n.clone();
        }
        let data = o.font_data();
        let name = self.fonts.get(&key).map(|f| f.name.clone()).or_else(|| data.as_ref().and_then(|d| d.postscript_name.clone()));
        let (weight, italic) = data.as_ref().map_or((None, false), |d| (d.weight, d.is_italic));
        let ps = name.as_deref().map(|n| crate::import_scan::without_subset_tag(n).to_string());
        let embedded = self.fonts.get(&key).map_or_else(|| data.as_ref().is_none_or(|d| d.embedded), |f| f.embedded);
        let db = vectorcraft_text::FontDb::global();
        let installed = ps.as_deref().and_then(|ps| db.find_postscript(ps)).filter(|face| !embedded || !db.is_document_face(face.id()));
        let n = match (installed, name) {
            (Some(face), _) => FontInfo { family: face.family.clone(), style: face.style.clone(), face: Some(face) },
            (None, Some(name)) => {
                let families = if embedded {
                    self.installed_families.get_or_insert_with(Families::installed)
                } else {
                    self.families.get_or_insert_with(Families::available)
                };
                let (family, style, found) = families.resolve(&name, weight, italic);
                if !found && !family.is_empty() && !self.missing_fonts.contains(&family) {
                    self.missing_fonts.push(family.clone());
                }
                FontInfo { family, style, face: None }
            }
            (None, None) => {
                let d = vectorcraft_doc::CharStyle::default();
                FontInfo { family: d.font_family, style: d.font_style, face: None }
            }
        };
        self.font_names.insert(key, n.clone());
        n
    }

    /// Glyph `o` of the open line of type, placed by `m` and drawn with `drawn` (its paint, and its
    /// stroke, drawn under the matrix `ctm`, when it is stroked), as the outline it is kept as if
    /// the line is ([`Self::end_text`]). Nothing for a glyph that shows nothing.
    pub(super) fn keep_glyph(
        &mut self,
        o: &craft::pdf::interpret::font::OutlineGlyph,
        m: Affine,
        drawn: Option<(Paint, Option<StrokeProps>)>,
        opacity: f32,
        ctm: Affine,
        overprint: bool,
    ) {
        self.text_glyphs.extend(glyph_run(o, m, drawn, opacity, ctm, overprint, self.glyph_text()));
    }

    fn type3_font_name(&mut self, key: u128) -> FontInfo {
        if let Some(n) = self.font_names.get(&key) {
            return n.clone();
        }
        let name = self.fonts.get(&key).map(|f| f.name.clone());
        let ps = name.as_deref().map(|n| match n.split_once('+') {
            Some((tag, rest)) if tag.len() == 6 && tag.chars().all(|c| c.is_ascii_uppercase()) => rest.to_string(),
            _ => n.to_string(),
        });
        let db = vectorcraft_text::FontDb::global();
        let installed = ps.as_deref().and_then(|ps| db.find_postscript(ps)).filter(|face| !db.is_document_face(face.id()));
        let n = match (installed, name) {
            (Some(face), _) => FontInfo { family: face.family.clone(), style: face.style.clone(), face: Some(face) },
            (None, Some(name)) => {
                let families = self.installed_families.get_or_insert_with(Families::installed);
                let (family, style, found) = families.resolve(&name, None, false);
                if !found && !family.is_empty() && !self.missing_fonts.contains(&family) {
                    self.missing_fonts.push(family.clone());
                }
                let face = db.face(&family, &style).filter(|face| !db.is_document_face(face.id()));
                FontInfo { family, style, face }
            }
            (None, None) => {
                let d = vectorcraft_doc::CharStyle::default();
                FontInfo { family: d.font_family, style: d.font_style, face: None }
            }
        };
        self.font_names.insert(key, n.clone());
        n
    }

    /// Type 3 glyph as live type: added to the line being gathered if it has a ToUnicode mapping.
    /// `false` in a span whose ActualText is empty, as for [`Self::type_glyph`]. `transforms`: those of
    /// the page and of the glyph.
    pub(super) fn type_type3_glyph<'a>(
        &mut self,
        t3: &craft::pdf::interpret::font::Type3Glyph<'a>,
        transforms: [Affine; 2],
        drawn_in: Option<&craft::pdf::interpret::Paint<'a>>,
        stroke: Option<&StrokeProps>,
        overprint: bool,
    ) -> bool {
        if self.text_as != TextAs::Text || self.nested > 0 || self.actual.textless() {
            return false;
        }
        let t3_key = craft::pdf::interpret::CacheKey::cache_key(t3);
        let Some(&(font_key, has_to_unicode)) = self.scan.type3_cache_map.get(&t3_key) else {
            return false;
        };
        let (is_type3, to_unicode, is_colour) = match self.fonts.get(&font_key) {
            Some(f) => (f.is_type3, has_to_unicode || f.to_unicode, f.is_colour),
            None => (true, has_to_unicode, false),
        };
        let authored = self.actual.active();
        if !is_type3 || (!to_unicode && !authored) || is_colour {
            return false;
        }
        let unicode = t3.as_unicode().filter(|u| !super::cid::replacement(u));
        if !authored && unicode.is_none() {
            return false;
        }
        let text: String = match unicode {
            Some(BfString::Char(c)) => c.to_string(),
            Some(BfString::String(s)) => s,
            None => String::new(),
        };
        let [ctm, glyph_transform] = transforms;
        let Some(at) = Placement::of(ctm * glyph_transform) else { return false };
        if !authored && (text.is_empty() || text.chars().any(|c| c.is_control())) {
            return false;
        }
        let width = t3.advance_width().filter(|w| w.is_finite());
        let advance = width.map_or(at.size * 0.5, |w| w as f64 / 1000.0 * at.size * at.h_scale / 100.0);
        let info = self.type3_font_name(font_key);
        if info.face.as_ref().is_some_and(|f| is_colour_face(f)) {
            return false;
        }
        // Invisible text shows no letters to match: a scan's text layer can draw a plain box for each.
        let size = if drawn_in.is_some() { self.type3_sizes.size(font_key, &info, at.size) } else { at.size };
        let at = Placement { size, ..at };
        if !(at.size > 0.01 && at.size < 1e5) {
            return false;
        }
        let (paint, opacity) = match drawn_in {
            Some(p) => {
                let (paint, opacity) = self.paint(p, stroke.is_some(), self.walked(true));
                (Some(paint), opacity)
            }
            None => (None, 1.0),
        };
        let stroke = stroke.zip(paint.clone()).map(|(p, paint)| type_stroke(paint, p, ctm));
        let look = Look {
            font: font_key,
            family: info.family,
            style: info.style,
            version: None,
            size: at.size,
            h_scale: at.h_scale,
            overprint_fill: stroke.is_none() && overprint,
            overprint_stroke: stroke.is_some() && overprint,
            fill: if stroke.is_none() { paint } else { None },
            stroke,
        };
        let over = drawn_in.filter(|_| self.reads_type3_ink()).map(|paint| {
            self.type3_sizes.read_ink(t3, paint);
            ctm * glyph_transform
        });
        if authored {
            let mut letter = ActualLetter { own: text, key: t3_key, art: vec![], reach: None, over, see_through: false, objects: 0 };
            if let Some(paint) = drawn_in
                && !self.read_letter_again(&mut letter, t3, &at, transforms, paint, (&look, opacity))
            {
                return true;
            }
            self.actual_type3_glyph(font_key, at, look, opacity, advance, letter);
            return true;
        }
        let text = visual_glyph_text(text);
        let shown = self.glyph_text();
        let operator = shown.fill_stroke.then_some(shown.operator);
        let place = |line: &mut TextLine| {
            line.operator = operator;
            !line.over_fill && line.push(&look, at, opacity, advance, &text)
        };
        self.settle_strokes();
        self.glyphs.close();
        self.flush_type3();
        if let (Some(s), Some(line)) = (&look.stroke, &mut self.text)
            && look.fill.is_none()
            && line.stroke_filled(StrokeOver { font: font_key, at, opacity, text: &text, actual: None, operator }, s.clone(), overprint)
        {
            return true;
        }
        let covered = over.is_some_and(|on_page| self.type3_under_strokes(t3_key, on_page));
        if covered || !self.text.as_mut().is_some_and(place) {
            self.flush_text();
            let mut line = TextLine::new(at, opacity);
            place(&mut line);
            self.text = Some(line);
        }
        if let Some(line) = &mut self.text {
            line.has_type3 = true;
        }
        true
    }

    /// Glyph `o` as type: added to the line being gathered (or starting one). `false`: it keeps
    /// its outline (no Unicode text, mirrored, not type mode, or in a span whose ActualText is
    /// empty). No `paint`: invisible text,
    /// type with neither fill nor stroke. It is placed by `m`, its `stroke` by `ctm` alone.
    pub(super) fn type_glyph(
        &mut self,
        o: &craft::pdf::interpret::font::OutlineGlyph,
        m: Affine,
        ctm: Affine,
        paint: Option<&craft::pdf::interpret::Paint<'_>>,
        stroke: Option<&StrokeProps>,
        overprint: bool,
    ) -> bool {
        if self.text_as != TextAs::Text || self.nested > 0 || self.actual.textless() {
            return false;
        }
        let authored = self.actual.active();
        let key = o.font_cache_key();
        let glyph = o.glyph_id().to_u32();
        let (unicode, from_cid) = match o.as_unicode().filter(|u| !replacement(u)) {
            Some(u) => (Some(u), false),
            // No mapping, or one to U+FFFD (#708): the font program may still name the character.
            None => {
                let cid = self.cid_text.entry(key).or_insert_with(|| o.font_data().and_then(|d| CidText::of(d.data.as_ref().as_ref())).map(Arc::new));
                match cid.as_ref().and_then(|c| c.unicode(glyph)) {
                    Some(u) => (Some(u), true),
                    None => {
                        let chars = self
                            .font_chars
                            .entry(key)
                            .or_insert_with(|| o.font_data().and_then(|d| font_chars(d.data.as_ref().as_ref())).map(Arc::new));
                        let named = chars.as_ref().and_then(|m| m.get(&glyph)).copied();
                        // Still unnamed: the installed font may draw the same outline (#811).
                        (named.or_else(|| self.identified_char(key, glyph, o)).map(BfString::Char), false)
                    }
                }
            }
        };
        let text: String = match unicode {
            Some(BfString::Char(c)) => c.to_string(),
            Some(BfString::String(s)) => s,
            None if authored => String::new(),
            None => {
                // Invisible text isn't kept as outlines: the caller says it was left out.
                if paint.is_some() && o.as_unicode().is_some_and(|u| replacement(&u)) {
                    let name = self.font_name(key, o).family;
                    self.warn(&format!("text in {name} {UNNAMED_CHARACTERS_NOTE}"));
                }
                return false;
            }
        };
        // Adobe's CID tables map some ideographs to their look-alike Kangxi radicals.
        let text: String = if from_cid { text.chars().map(unify_radical).collect() } else { text };
        let Some(at) = Placement::of(m) else { return false };
        if !authored && (text.is_empty() || text.chars().any(|c| c.is_control())) {
            return false;
        }
        let width = o.advance_width().filter(|w| w.is_finite());
        // Set vertically (WMode 1): no horizontal advance. Not in a font the file says is written
        // horizontally: there a glyph without an advance is a mark over the letter before it (a
        // vowel sign, an anusvara), which stays on its line (#5235).
        let horizontal = self.fonts.get(&key).is_some_and(|f| f.vertical.is_none());
        let upright = !horizontal && width.is_some_and(|w| w.abs() <= 1.0);
        // Inside a span with replacement text, the glyph keeps the character of the file's map, to compare the two.
        let text = self.drawn_text(key, o, text, !authored && !upright);
        let mut info = self.font_name(key, o);
        // A font the file doesn't carry is drawn with a stand-in: its glyphs can't tell which
        // style of the installed family it is, so the name decides.
        let embedded = self.fonts.get(&key).map_or_else(|| o.font_data().is_none_or(|d| d.embedded), |f| f.embedded);
        if let Some(face) = &info.face
            && embedded
        {
            let decided = match self.matched.get(&key) {
                Some(m) => m.clone(),
                // A glyph that shows nothing (invisible text) decides nothing.
                None if paint.is_none() => Some(self.face_so_far(key, face)),
                None => self.told_face(key, o, face, &text, upright),
            };
            // Invisible text shows no glyphs that could differ: it keeps the face of its name.
            let Some(f) = decided.or_else(|| paint.is_none().then(|| face.clone())) else {
                self.warn(UNMATCHED_GLYPHS_NOTE);
                return false;
            };
            info = FontInfo { family: f.family.clone(), style: f.style.clone(), face: Some(f) };
        }
        // A version of the family and style that the two alone don't resolve to: the type names it.
        let named = |f: &Arc<vectorcraft_text::FontFace>| {
            let db = vectorcraft_text::FontDb::global();
            let default = db.face(&f.family, &f.style).filter(|face| !embedded || !db.is_document_face(face.id()))?;
            (default.version != f.version).then(|| f.version.clone())
        };
        let version = info.face.as_ref().and_then(|face| {
            let (of, version) = self.versions.entry(key).or_insert_with(|| (face.id(), named(face)));
            if *of != face.id() {
                (*of, *version) = (face.id(), named(face));
            }
            version.clone()
        });
        let told = info.face.take().filter(|_| embedded);
        let form = told.as_ref().filter(|_| paint.is_some()).and_then(|face| self.forms.find((key, glyph), face, &text, || o.outline()));
        let (paint, opacity) = match paint {
            Some(p) => {
                let (paint, opacity) = self.paint(p, stroke.is_some(), self.walked(true));
                (Some(paint), opacity)
            }
            None => (None, 1.0),
        };
        // What the glyph is drawn with as an outline, should its line be kept so.
        let drawn = paint.clone().map(|p| (p, stroke.cloned()));
        let stroke = stroke.zip(paint.clone()).map(|(p, paint)| type_stroke(paint, p, ctm));
        let look = Look {
            font: key,
            family: info.family,
            style: info.style,
            version,
            size: at.size,
            h_scale: at.h_scale,
            overprint_fill: stroke.is_none() && overprint,
            overprint_stroke: stroke.is_some() && overprint,
            fill: if stroke.is_none() { paint } else { None },
            stroke,
        };
        if let Some(face) = &told {
            self.settle_face(&look, face);
            self.note_placed((key, glyph), &text, form.as_ref(), !upright && drawn.is_some(), || o.outline());
        }
        if authored {
            let stroke = drawn.and_then(|(_, stroke)| stroke);
            self.actual_glyph(o, m, at, look, opacity, ActualGlyph { own: text, stroke, ctm, overprint, upright, form });
            return true;
        }
        let advance = width.map_or(at.size * 0.5, |w| w as f64 / 1000.0 * at.size * at.h_scale / 100.0);
        // A glyph set vertically is drawn from its origin, which the file puts the position
        // vector's vx (from the font's `W2`, else half its width from `W` or `DW`) to the left of
        // the column's centre (ISO 32000-1 §9.7.4.3); vertical type centres each glyph on the
        // column. Half an em only for a full-width glyph (#722).
        let vx = upright.then(|| self.fonts.get(&key).and_then(|f| f.vertical.as_ref()).map_or(500.0, |v| v.centre(glyph)));
        // A glyph in a vertical form can belong to a column even when the file uses horizontal advances.
        let top =
            vx.map(|vx| Upright { top: m * kurbo::Point::new(vx, 880.0), advance: None }).or_else(|| form.as_ref()?.upright(m, at.size, advance));
        // A horizontal line is gathered in visual order and put back in logical order as a whole:
        // a ligature's characters (lam-alef, lam-lam-heh) go in visual order too (#6072).
        // A font kept with the document shapes them in logical order.
        let logical = text.clone();
        let text = if top.is_none() { visual_glyph_text(text) } else { text };
        let shown = self.glyph_text();
        let operator = shown.fill_stroke.then_some(shown.operator);
        let place = |line: &mut TextLine| {
            line.operator = operator;
            match top {
                Some(top) => line.push_upright(&look, at, opacity, top, &text),
                None => line.push(&look, at, opacity, advance, &text),
            }
        };
        let stroking = look.fill.is_none() && look.stroke.is_some();
        // A see-through stroke, or one over a see-through fill, goes on a line of such strokes
        // alone: [`import_lines`] makes one object of it and the line filled below it.
        let over_fill = stroking && self.fill_pass.stroke(operator, key, at, opacity, &text);
        let separate_pass = over_fill && operator.is_some();
        if look.fill.is_some() {
            self.fill_pass.fill(operator, key, at, opacity, &text);
        }
        // A stroke over a glyph filled before it, on the open line or one the same operator's
        // kerning finished: matched once its stroke pass ends.
        if let Some(s) = &look.stroke
            && stroking
            && !separate_pass
        {
            let glyph = glyph_run(o, m, drawn.clone(), opacity, ctm, overprint, shown);
            let (text, stroke) = (text.clone(), s.clone());
            let h = HeldStroke { font: key, at, opacity, text, stroke, overprint, glyph, actual: None, operator, apart: false, first: (0, 0) };
            if self.hold_stroke(h) {
                return true;
            }
        }
        self.settle_strokes();
        self.glyphs.close();
        // A stroke over the glyph just filled (fill and stroke rendering).
        if let (Some(s), Some(line)) = (&look.stroke, &mut self.text)
            && stroking
            && !separate_pass
            && line.stroke_filled(StrokeOver { font: key, at, opacity, text: &text, actual: None, operator }, s.clone(), overprint)
        {
            // Kept as outlines like the glyphs filled only (below), upright ones too: a vertical
            // line with a glyph its kept font can't hold comes in as all its outlines.
            self.keep_glyph(o, m, drawn, opacity, ctm, overprint);
            return true;
        }
        // Stroked type of its own ends the stroke pass of the glyphs filled before it.
        if stroking {
            self.end_fills();
        }
        let covered = self.under_strokes(|| glyph_run(o, m, drawn.clone(), opacity, ctm, overprint, GlyphText::default()));
        if !self.text.as_mut().is_some_and(|line| !covered && line.over_fill == over_fill && place(line)) {
            self.park_text(!stroking);
            let mut line = TextLine::new(at, opacity);
            line.over_fill = over_fill;
            place(&mut line);
            self.text = Some(line);
        }
        let outline = o.outline();
        // A font the file carries for a family that isn't available: the glyph goes into the font
        // kept with the document, which draws the line as the file does ([`crate::import_fonts`]).
        if let Some(program) = self.file_font(key, o, &look) {
            // A glyph set vertically has no horizontal width: its column's, twice its center.
            let advance = match vx {
                Some(vx) => 2.0 * vx,
                None => width.map_or(500.0, f64::from),
            };
            let kept = self.file_glyphs.gather_or_match(program, &logical, &outline, advance);
            if let Some(line) = &mut self.text {
                line.note_file_glyph(program, &outline, !kept);
                if kept && top.is_none() {
                    line.remember_file_glyph_text(logical);
                }
            }
        }
        // Its ink: a stroke the file draws as outlines of the glyphs is told by it.
        let mut ink = outline;
        let painted = drawn.is_some();
        self.keep_glyph(o, m, drawn, opacity, ctm, overprint);
        if let Some(line) = &mut self.text
            && !ink.elements().is_empty()
        {
            ink.apply_affine(m);
            line.add_ink(&ink);
            line.has_painted_ink |= painted;
            line.note_form(form);
        }
        true
    }

    /// The font among the glyphs gathered for fonts kept with the document that glyphs of font
    /// `key` (drawn with `look`) go into, with the program's license flags: when the file carries
    /// the font's program, no installed face has its PostScript name, and its family and style
    /// aren't available as named. Decided once per font.
    pub(super) fn file_font(&mut self, key: u128, o: &craft::pdf::interpret::font::OutlineGlyph, look: &Look) -> Option<FileProgram> {
        if let Some(f) = self.file_fonts.get(&key) {
            return *f;
        }
        let program = self.keeps_file_font(key, o, look).then(|| {
            let data = o.font_data();
            let (fs_type, metrics) = data.as_ref().map_or((None, None), |d| program_facts(d.data.as_ref().as_ref(), d.index));
            let name = self.fonts.get(&key).map(|f| f.name.clone()).or_else(|| data.and_then(|d| d.postscript_name)).unwrap_or_default();
            // A subset's six-letter tag.
            let postscript = match name.split_once('+') {
                Some((tag, rest)) if tag.len() == 6 && tag.chars().all(|c| c.is_ascii_uppercase()) => rest.to_string(),
                _ => name,
            };
            let (ascent, descent) = metrics.unwrap_or_default();
            let info = || FileFontInfo { family: look.family.clone(), style: look.style.clone(), postscript, ascent, descent, fs_type };
            FileProgram { font: self.file_glyphs.font(&look.family, &look.style, info), fs_type }
        });
        self.file_fonts.insert(key, program);
        program
    }

    /// Whether the font qualifies to be kept with the document.
    pub(super) fn keeps_file_font(&self, key: u128, o: &craft::pdf::interpret::font::OutlineGlyph, look: &Look) -> bool {
        self.embedded_fonts
            && self.fonts.get(&key).is_some_and(|f| f.embedded)
            && o.font_data().is_none_or(|d| d.embedded)
            && !look.family.trim().is_empty()
            && self.font_names.get(&key).is_none_or(|info| info.face.is_none())
            && !vectorcraft_text::FontDb::global().overrides_file_font(&look.family, &look.style)
    }
}

/// The line of type with these `glyphs` as [`LineFacts::apart`]. `split`: some of its strokes come off it.
fn apart_line(glyphs: &[GlyphRun], split: bool) -> Option<ApartLine> {
    let (first, last) = (glyphs.first()?.text.operator, glyphs.last()?.text.operator);
    let mut operators = HashMap::new();
    for glyph in glyphs {
        if glyph.text.object.is_some() {
            return None;
        }
        if glyph.text.fill_stroke {
            let (fills, strokes) = operators.entry(glyph.text.operator).or_insert((false, false));
            *fills |= glyph.stroke.is_none();
            *strokes |= glyph.stroke.is_some();
        }
    }
    let parted = operators.values().any(|&(fills, strokes)| fills != strokes || (strokes && split));
    Some(ApartLine { first, last, parted })
}

/// Is `stroke`, over a glyph of an ActualText span, unlike the one on the text of the glyph's part, which
/// is at index `own` of `glyphs` ([`TextLine::strokes_by_type`])? It is when that text has none.
fn unlike(glyphs: &[GlyphRun], own: Option<usize>, stroke: &GlyphRun) -> bool {
    // Compare round pens in document space.
    let line = |g: &GlyphRun| g.stroke.as_ref().map(|pen| type_stroke(g.paint.clone(), pen, g.ctm)).filter(|s| s.round_pen);
    let alike = |own: &GlyphRun| {
        same_opacity(own.opacity, stroke.opacity) && own.overprint == stroke.overprint && line(own).zip(line(stroke)).is_some_and(|(a, b)| a == b)
    };
    !own.and_then(|own| glyphs.get(own)).is_some_and(|own| own.draws_as(stroke) || alike(own))
}

/// Moving the character strokes above the fills is safe when no later text show paints over
/// an earlier stroke. Keep the overlap work bounded on very long lines of type.
fn round_strokes_clear_of_later_fills(glyphs: &[GlyphRun]) -> bool {
    let Some(first) = glyphs.first() else { return true };
    if glyphs.iter().all(|glyph| glyph.text.operator == first.text.operator) || glyphs.iter().all(|glyph| glyph.stroke.is_some()) {
        return true;
    }
    if glyphs.len() > 256 {
        return false;
    }
    let fills: Vec<_> = glyphs.iter().filter(|g| g.stroke.is_none()).map(|g| (g.text.operator, g.ink().bounds())).collect();
    glyphs.iter().filter(|g| g.stroke.is_some()).all(|g| {
        let ink = g.ink().bounds();
        fills.iter().all(|&(operator, fill)| operator <= g.text.operator || !fill.overlaps(ink))
    })
}

/// Those of `glyphs` whose indices are in `at`, which is sorted.
fn glyphs_at(glyphs: Vec<GlyphRun>, at: &[usize]) -> Vec<GlyphRun> {
    glyphs.into_iter().enumerate().filter(|(i, _)| at.binary_search(i).is_ok()).map(|(_, g)| g).collect()
}

/// Glyph `o` placed by `m` and drawn with `drawn` as the outline it is kept as
/// ([`Builder::keep_glyph`]). Nothing for a glyph that shows nothing.
pub(super) fn glyph_run(
    o: &craft::pdf::interpret::font::OutlineGlyph,
    m: Affine,
    drawn: Option<(Paint, Option<StrokeProps>)>,
    opacity: f32,
    ctm: Affine,
    overprint: bool,
    text: GlyphText,
) -> Option<GlyphRun> {
    let (paint, stroke) = drawn?;
    let mut path = o.outline();
    if path.elements().is_empty() {
        return None;
    }
    path.apply_affine(m);
    Some(GlyphRun { path, paint, opacity, stroke, ctm, overprint, text })
}

/// The characters of one glyph in the order they are drawn: a PDF names a ligature's characters
/// in logical order (lam then alef for لا), while a horizontal line of type is gathered glyph by
/// glyph in visual order and only then put back in logical order. Right-to-left characters are
/// turned round here, and their brackets mirrored, so that putting the line back restores them.
pub(super) fn visual_glyph_text(text: String) -> String {
    if text.chars().nth(1).is_none() {
        return text;
    }
    let Some((order, _)) = vectorcraft_text::logical_order(&text) else { return text };
    let chars = turned_brackets(&text);
    order.iter().filter_map(|&i| chars.get(i)).collect()
}

/// Makes a rectangle `n` with solid fills alone that covers all of the clip `clip` the clip's own
/// shape, which draws the same there.
fn trim_cover(n: &mut Arc<Node>, clip: &BezPath) {
    let filled = n.appearance.items.iter().all(|i| matches!(i, AppearanceItem::Fill(f) if matches!(f.paint, Paint::Solid { .. })));
    let covers = n.path_data().map(|p| p.to_bezpath()).is_some_and(|p| is_rectangle(&p) && contains(p.bounding_box(), clip.bounding_box()));
    if filled
        && covers
        && let Some(path) = Arc::make_mut(n).path_data_mut()
    {
        *path = PathData::from_bezpath(clip);
    }
}

/// How many gradient stops `p` holds.
pub(super) fn paint_stops(p: &Paint) -> usize {
    if let Paint::Gradient(g) = p { g.gradient.stops.len() } else { 0 }
}

/// How many objects the `points` count for in addition to the path itself. These are the path elements
/// of a drawn path or the anchors of a clip or path node.
pub(super) fn objects_of_points(points: usize) -> usize {
    points / POINTS_PER_OBJECT
}

/// [`objects_of_points`] for the anchors of the path `n`.
fn objects_of_path(n: &Node) -> usize {
    objects_of_points(n.path_data().map_or(0, PathData::anchor_count))
}

/// How many anchors, points of a mesh, stops of gradients and bytes of type `n` holds, without the
/// objects in it, and how many of them a copy of `n` does not share with it ([`MaskCopy::unshared`]). The
/// pixels of an image are shared by its copies.
fn points_of(n: &Node) -> (usize, usize) {
    let (own, unshared) = match &n.kind {
        // The copies of a path share its anchors, in chunks of 256, until one of them changes.
        NodeKind::Path { path, .. } => {
            let anchors = path.anchor_count();
            (anchors, path.subpaths.len().saturating_add(anchors / 256))
        }
        NodeKind::Mesh(m) => (m.points.len(), m.points.len()),
        NodeKind::Text(t) => {
            let held: usize = t.runs.iter().map(|r| r.text.len() + paint_stops(&r.style.fill) + paint_stops(&r.style.stroke)).sum();
            (held, held)
        }
        _ => (0, 0),
    };
    let painted = n.appearance.items.iter().map(|i| paint_stops(i.paint())).sum::<usize>();
    let colorized = n.extras().colorize.as_deref().map_or(0, paint_stops);
    (own.saturating_add(painted).saturating_add(colorized), unshared.saturating_add(colorized))
}

impl MaskCopy {
    /// What a copy of the mask art `art` holds. A mask in it that several objects use is among `counted`,
    /// so it is not looked through again for each of them. Art with more than [`MAX_MASKS_IN_MASK`] objects
    /// in the masks in it gets `usize::MAX` points: there is never room to copy it.
    fn of(art: &Node, counted: &HashMap<NodeId, MaskCopy>) -> Self {
        let mut copy = Self { objects: 0, points: 0, unshared: 0, depth: 0 };
        let mut in_masks = 0usize;
        // Each object still to be looked at, whether it is of a mask in `art`, and how deep it is.
        let mut left = vec![(art, false, 1usize)];
        while let Some((n, inside, depth)) = left.pop() {
            let (points, unshared) = points_of(n);
            copy.add(Self { objects: 1, points, unshared, depth });
            in_masks = in_masks.saturating_add(usize::from(inside));
            if let Some(m) = n.extras().mask.as_deref() {
                match counted.get(&m.art.id) {
                    Some(known) => {
                        copy.add(Self { depth: depth.saturating_add(known.depth), ..*known });
                        in_masks = in_masks.saturating_add(known.objects);
                    }
                    None => left.push((&*m.art, true, depth + 1)),
                }
            }
            left.extend(n.children().into_iter().flatten().map(|c| (&**c, inside, depth + 1)));
        }
        if in_masks > MAX_MASKS_IN_MASK {
            copy.points = usize::MAX;
        }
        copy
    }

    /// How many objects a use of the art without a copy counts as ([`Builder::fresh_mask`]).
    fn objects_of_shared(self) -> usize {
        self.objects.saturating_add(self.unshared / POINTS_PER_OBJECT)
    }

    fn add(&mut self, other: Self) {
        self.objects = self.objects.saturating_add(other.objects);
        self.points = self.points.saturating_add(other.points);
        self.unshared = self.unshared.saturating_add(other.unshared);
        self.depth = self.depth.max(other.depth);
    }
}

/// The opacity all of `runs` are drawn at. `None`: they differ.
fn shared_opacity(runs: &[GlyphRun]) -> Option<f32> {
    runs.first().map(|r| r.opacity).filter(|o| runs.iter().all(|r| r.opacity == *o))
}

/// The art of the group `n`: what it holds, without the clip path of a clip group.
fn art_of(n: &mut Node) -> &mut [Arc<Node>] {
    let from = usize::from(matches!(n.kind, NodeKind::Group { clip: true, .. }));
    n.children_mut().and_then(|c| c.get_mut(from..)).unwrap_or_default()
}

/// Moves the opacity that all the fills and strokes of `n` share to the object. An element of a PDF
/// knockout group knocks out all of the area it paints, whatever its constant alpha (ISO 32000-1,
/// 11.6.4.4), unless `/AIS` makes that alpha a shape: such an object is in a group of its own by then
/// ([`Builder::shape_element`]). An object's opacity does not lessen what it knocks out, and that of its
/// fills, strokes and contents does. Different opacities stay where they are, and so do those of a path that
/// isolates its blending: it was drawn in a group of its own ([`isolates_inside`]), where its fill shows
/// through its stroke.
fn lift_opacity(n: &mut Node) {
    if n.isolate && n.appearance.items.len() > 1 {
        return;
    }
    let mut opacities = n.appearance.items.iter().map(AppearanceItem::opacity);
    let Some(opacity) = opacities.next().filter(|o| *o < 1.0) else { return };
    if !opacities.all(|o| o == opacity) {
        return;
    }
    for item in &mut n.appearance.items {
        match item {
            AppearanceItem::Fill(f) => f.opacity = 1.0,
            AppearanceItem::Stroke(st) => st.opacity = 1.0,
        }
    }
    n.opacity *= opacity;
}

/// Takes the opacity below 1 that all the objects of `art` have off them, for the group they are in
/// ([`lift_opacity`]). 1: they have none. Hidden art doesn't count, and keeps its opacity as far as the
/// group's lets it.
fn take_shared_opacity(art: &mut [Arc<Node>]) -> f32 {
    let mut opacities = art.iter().filter(|c| c.visible).map(|c| c.opacity);
    let Some(shared) = opacities.next().filter(|o| *o < 1.0 && opacities.all(|c| c == *o)) else { return 1.0 };
    for c in art.iter_mut().map(Arc::make_mut) {
        c.opacity = if c.visible || shared <= 0.0 { 1.0 } else { (c.opacity / shared).min(1.0) };
    }
    shared
}

/// Takes the opacity of the one object that is all of `art`, in the clip groups round it
/// ([`clip_chain`]), off it, for the group they are in ([`lift_opacity`]). 1: there is no such object.
fn take_lone_opacity(art: &mut [Arc<Node>]) -> f32 {
    let (depth, objects) = clip_chain(art);
    if objects.len() != 1 {
        return 1.0;
    }
    let mut inner = art;
    for _ in 0..depth {
        // The first child of a clip group is its clip.
        let Some(next) = inner.first_mut().and_then(|n| Arc::make_mut(n).children_mut()).and_then(|c| c.get_mut(1..)) else { return 1.0 };
        inner = next;
    }
    let Some(only) = inner.first_mut().map(Arc::make_mut) else { return 1.0 };
    if !paints_show_through(only) {
        lift_opacity(only);
    }
    std::mem::replace(&mut only.opacity, 1.0)
}

/// Does `blend` give a mix of two colors over a backdrop the same mix of what it gives each of them? Its
/// result is then linear in the source color (ISO 32000-1, 11.3.5).
fn blends_mixes_alike(blend: BlendMode) -> bool {
    matches!(blend, BlendMode::Normal | BlendMode::Multiply | BlendMode::Screen | BlendMode::Overlay | BlendMode::Exclusion)
}

/// Does `n` have several fills and strokes that are all see-through? In a group that does not knock out
/// they show through each other, which an opacity of the object in their place would not draw.
fn paints_show_through(n: &Node) -> bool {
    n.appearance.items.len() > 1 && !n.appearance.items.iter().any(|i| i.opacity() >= 1.0)
}

/// Does `n` have an opacity below 1, or an object in it if it is a plain neutral group?
fn holds_opacity(n: &Arc<Node>) -> bool {
    n.opacity < 1.0 || (n.passes_knockout_through() && n.children().is_some_and(|c| c.iter().any(holds_opacity)))
}

/// Does `n` have a blend mode, or an object in it if it is a plain neutral group?
fn holds_blend(n: &Arc<Node>) -> bool {
    n.blend != BlendMode::Normal || (n.passes_knockout_through() && n.children().is_some_and(|c| c.iter().any(holds_blend)))
}

/// The art `art` of a knockout group with the plain neutral groups in it as elements: one whose objects
/// all have the same opacity, no blend mode and no mask takes the opacity, and the objects of any other
/// one take its place.
fn open_neutral_groups(art: Vec<Arc<Node>>) -> Vec<Arc<Node>> {
    let mut out = Vec::with_capacity(art.len());
    for mut n in art {
        // The objects of a hidden one would show in its place.
        if n.visible
            && n.passes_knockout_through()
            && let Some(children) = Arc::make_mut(&mut n).children_mut()
        {
            let mut inner = open_neutral_groups(std::mem::take(children));
            let opacity = inner.first().map_or(1.0, |c| c.opacity);
            if !inner.iter().all(|c| c.opacity == opacity && c.blend == BlendMode::Normal && c.extras().mask.is_none()) {
                out.extend(inner);
                continue;
            }
            let shared = take_shared_opacity(&mut inner);
            *children = inner;
            Arc::make_mut(&mut n).opacity = shared;
        }
        out.push(n);
    }
    out
}

/// The plain neutral group with a blend mode in it, such as the glyphs of a Type 3 font, that is all the
/// art of the knockout group `n` with nothing else of its own. From `n`, the blend mode does not reach the
/// art below a knockout group round it. `None` for a hidden `n`, in whose place the group would show.
fn blended_glyphs(n: &Node) -> Option<Arc<Node>> {
    let plain =
        n.visible && n.knockout == Knockout::On && !n.isolate && n.opacity >= 0.999 && n.blend == BlendMode::Normal && n.extras().mask.is_none();
    let NodeKind::Group { children, clip: false } = &n.kind else { return None };
    let [only] = children.as_slice() else { return None };
    (plain && only.passes_knockout_through() && only.blends_through()).then(|| only.clone())
}

/// Puts [`blended_glyphs`] in place of their knockout groups among the art `children` of a group that does
/// not knock out, in a knockout group: from a group in it, their blend modes do not reach its other art.
/// They then show through each other. Alone in it they stay a knockout group.
fn open_blended_glyphs(children: &mut [Arc<Node>]) {
    fn open(children: &mut [Arc<Node>], depth: usize) {
        for n in children {
            if let Some(glyphs) = blended_glyphs(n) {
                *n = glyphs;
            } else if (matches!(n.kind, NodeKind::Group { clip: true, .. }) || n.passes_knockout_through())
                && depth < vectorcraft_doc::MAX_DEPTH
                && let Some(art) = Arc::make_mut(n).children_mut()
            {
                open(art, depth + 1);
            }
        }
    }
    let mut art = clip_chain(children).1;
    while let [only] = art
        && only.passes_knockout_through()
        && let Some(inner) = only.children()
    {
        art = clip_chain(inner).1;
    }
    if art.len() > 1 {
        open(children, 0);
    }
}

/// Are there two objects or more in `art`? Those of a plain neutral group alone in it count, such as the
/// glyphs of a Type 3 font. The opaque patches of one shading have nothing to knock out. Neither do
/// glyphs with a mask, whose knockout shapes would leave the mask out: such a glyph would also take away
/// the art under what its mask hides. A mask of `stencils` is in the shape ([`Builder::stencil_element`]).
fn several(art: &[Arc<Node>], stencils: &HashSet<NodeId>) -> bool {
    let patch = |n: &Arc<Node>| matches!(n.kind, NodeKind::Mesh(_)) && n.has_default_transparency();
    match art {
        [] => false,
        [only] => {
            let apart = |c: &Vec<Arc<Node>>| several(c, stencils) && !c.iter().all(patch) && !c.iter().any(|n| holds_mask(n, stencils));
            only.passes_knockout_through() && only.children().is_some_and(apart)
        }
        _ => true,
    }
}

/// Does `n`, or an object in it, have an opacity mask that is not one of `stencils`?
fn holds_mask(n: &Arc<Node>, stencils: &HashSet<NodeId>) -> bool {
    n.extras().mask.as_ref().is_some_and(|m| !stencils.contains(&m.art.id)) || n.children().is_some_and(|c| c.iter().any(|c| holds_mask(c, stencils)))
}

fn stencil(n: &Node, masks: &HashSet<NodeId>) -> bool {
    n.extras().mask.as_ref().is_some_and(|m| masks.contains(&m.art.id))
}

/// Does `n` wrap a stencil-masked object, or a see-through one of `shapes` ([`Builder::shape_element`]),
/// possibly inside retained clip groups?
fn contains_stencil_element(n: &Node, stencils: &HashSet<NodeId>, shapes: &HashSet<NodeId>, depth: usize) -> bool {
    if let NodeKind::Group { children, clip: true } = &n.kind {
        return depth < vectorcraft_doc::MAX_DEPTH
            && children
                .iter()
                .skip(1)
                .filter(|c| c.visible)
                .any(|c| stencil(c, stencils) || contains_stencil_element(c, stencils, shapes, depth + 1));
    }
    let shape = |only: &Node| n.knockout == Knockout::Off && shapes.contains(&only.id);
    matches!(n.children().map(Vec::as_slice), Some([only]) if stencil(only, stencils) || shape(only))
}

/// The clip group `id` of `path` round `art`, one element of a knockout group. It takes the opacity and
/// the blend mode that all of `art` has, and the soft mask of an object alone in it. On the objects in
/// it, an opacity and a mask lessen what the clip group knocks out, and a blend mode does not reach the
/// art below the knockout group. An object keeps a mask of `stencils`, such as a color key, which leaves
/// parts of an image unpainted (ISO 32000-1, 8.9.6).
fn clip_element(id: NodeId, path: Arc<Node>, mut art: Vec<Arc<Node>>, stencils: &HashSet<NodeId>) -> Node {
    let (opacity, blend) = art.first().map_or((1.0, BlendMode::Normal), |c| (c.opacity, c.blend));
    let mut mask = None;
    for c in art.iter_mut().map(Arc::make_mut) {
        (c.opacity, c.blend) = (1.0, BlendMode::Normal);
        if c.extras().mask.as_ref().is_some_and(|m| !stencils.contains(&m.art.id)) {
            mask = c.extras_mut().mask.take();
        }
    }
    art.insert(0, path);
    let mut n = Node::new(id, NodeKind::Group { children: art, clip: true });
    (n.opacity, n.blend) = (opacity, blend);
    n.with_mask(mask)
}

/// How many clip groups there are, each alone in the one before it, from the first, which is alone in
/// `children`, and the art in the last one. Without such clip groups that is `children`.
fn clip_chain(children: &[Arc<Node>]) -> (usize, &[Arc<Node>]) {
    let (mut depth, mut art) = (0usize, children);
    while let [only] = art
        && let NodeKind::Group { children: inner, clip: true } = &only.kind
        && only.has_default_transparency()
        && let Some((_, rest)) = inner.split_first()
    {
        (art, depth) = (rest, depth + 1);
    }
    (depth, art)
}

/// Takes the clip groups round all of the art of `children` ([`clip_chain`]) off it, when they hold two
/// objects or more ([`several`]), and leaves that art in `children`. Gives them outermost first, each
/// with its clipping path alone.
fn take_clips(children: &mut Vec<Arc<Node>>, stencils: &HashSet<NodeId>) -> Vec<Node> {
    let (depth, art) = clip_chain(children);
    if several(art, stencils) { unwrap_clips(children, depth) } else { vec![] }
}

/// Takes the first `depth` clip groups of [`clip_chain`] off the art of `children`, as [`take_clips`]
/// gives them.
fn unwrap_clips(children: &mut Vec<Arc<Node>>, depth: usize) -> Vec<Node> {
    let mut clips = Vec::with_capacity(depth);
    for _ in 0..depth {
        let Some(mut clip) = children.pop().map(Arc::unwrap_or_clone) else { break };
        if let Some(inner) = clip.children_mut().filter(|c| !c.is_empty()) {
            *children = inner.split_off(1);
        }
        clips.push(clip);
    }
    clips
}

/// Gives the bottom object of `art`, the art of a soft mask, and of each group that is at its bottom the
/// Normal blend mode, and so the bottom fill or stroke of a path there ([`isolates_inside`]): they have
/// nothing below them to blend with, as blending in the art doesn't reach the backdrop of the mask.
fn unblend_bottom(art: &mut [Arc<Node>]) {
    let Some(bottom) = art.first_mut() else { return };
    let n = Arc::make_mut(bottom);
    n.blend = BlendMode::Normal;
    // Below its stroke, which blends with it, is the fill ([`Builder::blends_rows`]).
    if matches!(n.kind, NodeKind::Path { .. }) {
        match n.appearance.items.first_mut() {
            Some(AppearanceItem::Fill(f)) => f.blend = BlendMode::Normal,
            Some(AppearanceItem::Stroke(st)) => st.blend = BlendMode::Normal,
            None => {}
        }
    }
    if let NodeKind::Group { children, clip } = &mut n.kind {
        // The first child of a clip group is its clip.
        unblend_bottom(children.get_mut(usize::from(*clip)..).unwrap_or_default());
    }
}

/// The blend mode that all of `art`, the art of a pattern's cell with the bounding box `bbox`, has, in the
/// clips round it: drawing the cell apart and blending its picture with that mode is then the same as
/// drawing it on what is below. Normal when it has none, when its objects may overlap, which blends them
/// with each other, when it reaches past its `tile` onto the next one, and for more objects than are
/// compared here.
fn shared_cell_blend(art: &[Arc<Node>], bbox: Rect, tile: Rect) -> BlendMode {
    const COMPARED: usize = 16;
    let (_, inner) = clip_chain(art);
    let Some(blend) = inner.first().map(|n| n.blend).filter(|b| *b != BlendMode::Normal) else { return BlendMode::Normal };
    let within = || bounds(art).is_some_and(|b| contains(tile.inflate(0.01, 0.01), b.intersect(bbox)));
    if inner.len() > COMPARED || inner.iter().any(|n| n.blend != blend) || !within() {
        return BlendMode::Normal;
    }
    let boxes: Vec<Rect> = inner.iter().filter_map(|n| n.visual_bounds()).collect();
    let apart = boxes.iter().enumerate().all(|(i, a)| boxes.iter().skip(i + 1).all(|b| a.intersect(*b).area() <= 0.0));
    if apart { blend } else { BlendMode::Normal }
}

/// Gives the objects of [`shared_cell_blend`] in `art` the Normal blend mode.
fn unblend_cell(art: &mut [Arc<Node>]) {
    let (depth, _) = clip_chain(art);
    let mut inner = art;
    for _ in 0..depth {
        // The first child of a clip group is its clip.
        let Some(next) = inner.first_mut().and_then(|n| Arc::make_mut(n).children_mut()).and_then(|c| c.get_mut(1..)) else { return };
        inner = next;
    }
    inner.iter_mut().for_each(|n| Arc::make_mut(n).blend = BlendMode::Normal);
}

/// Is `n`, in a knockout group, the clip group of a gradient or a mesh, or the group of the patches of a
/// mesh, with a blend mode ([`Builder::push_node`])? The groups of the file in a knockout group have a
/// knockout flag of their own.
fn blended_shading(n: &Node) -> bool {
    n.blend != BlendMode::Normal && n.knockout == Knockout::Neutral && matches!(n.kind, NodeKind::Group { .. })
}

/// Is `n` a group that does not knock out and draws its art as one object, with a knockout flag or a
/// transparency of its own? Not the group of a shading.
fn composites_art(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Group { children, clip: false } if !children.iter().any(|c| matches!(c.kind, NodeKind::Mesh(_))))
        && n.knockout != Knockout::On
        && !n.passes_knockout_through()
        && !blended_shading(n)
}

/// The clips `within` with the clip of `n`, when `n` is a clip group.
fn clip_bounds(n: &Node, within: Option<Rect>) -> Option<Rect> {
    // The first child of a clip group is its clip.
    let clip = n.children().and_then(|c| c.first()).filter(|c| matches!(c.kind, NodeKind::Path { clipping: true, .. }));
    clip.and_then(|c| c.geometric_bounds()).map(|r| within.map_or(r, |w| w.intersect(r))).or(within)
}

/// Is `n` a clip group or a plain neutral group, whose objects are drawn as those of the group round it?
fn leaves_art_apart(n: &Node) -> bool {
    n.passes_knockout_through() || (matches!(n.kind, NodeKind::Group { clip: true, .. }) && n.has_default_transparency())
}

/// Does `m` hide all that is outside its art? Its art drawn through another mask then masks as both do
/// ([`Builder::both_masks`]).
fn hides_outside(m: &OpacityMask) -> bool {
    m.clip && !m.invert && !m.disabled
}

/// Does `n` hide everything below it wherever it paints? `false` also when that is not told here: only
/// a path in opaque colors and gradients is looked into.
fn hides_all_below(n: &Arc<Node>) -> bool {
    let opaque = |p: &Paint| match p {
        Paint::Solid { .. } => true,
        Paint::Gradient(g) => g.gradient.stops.iter().all(|s| s.opacity >= 0.999),
        _ => false,
    };
    matches!(n.kind, NodeKind::Path { .. })
        && n.has_default_transparency()
        && !children_overprint(std::slice::from_ref(n))
        && n.appearance.items.iter().all(|i| i.opacity() >= 0.999 && i.blend() == BlendMode::Normal && opaque(i.paint()))
}

/// Whether the path `n`, alone in an isolated group, draws the same without the group when it isolates
/// blending and its fills and strokes take its blend mode: one in Normal whose own fills and strokes
/// overprint, blend ([`Builder::blends_rows`]) or are painted with one of `cells`, or one with a single
/// fill or stroke. A fill and a stroke that take the blend mode would also blend with each other. A path
/// that isolates already keeps the blend mode of its fill apart from its own.
fn isolates_inside(n: &Arc<Node>, cells: &CellBlends) -> bool {
    let alone = std::slice::from_ref(n);
    matches!(n.kind, NodeKind::Path { .. })
        && if n.blend == BlendMode::Normal {
            n.blends_through() || holds_blending_cell(alone, cells) || children_overprint(alone)
        } else {
            !n.isolate && n.appearance.items.len() == 1
        }
}

/// Whether a colorized image among `children` overprints, or a visible fill or stroke, characters'
/// too, directly or through children, of an object that doesn't isolate. In an isolated group an
/// overprinting object is drawn on the group's empty backdrop, so it covers the inks of the art
/// below the group that it does not paint; without isolation it leaves them.
fn children_overprint(children: &[Arc<Node>]) -> bool {
    children.iter().any(|c| {
        let inside = || {
            c.appearance.items.iter().any(|i| i.visible() && i.overprint())
                || matches!(&c.kind, NodeKind::Text(t) if t.runs.iter().any(|r| r.style.overprint_fill || r.style.overprint_stroke))
                || c.children().is_some_and(|ch| children_overprint(ch))
        };
        c.visible && (c.colorize_overprints() || (!c.isolate && inside()))
    })
}

#[cfg(test)]
mod tests {
    use super::super::entry::TEST_MAX_KEPT_LENGTH;
    use super::super::state::rgba_png;
    use super::*;
    use crate::import_forms::TEST_MAX_FORM_SEARCHES;
    use vectorcraft_testkit::pdf::{PdfPage, pdf_with};

    #[test]
    fn unsure_glyphs_keep_the_nearest_face_seen() {
        let nearest = (0..MAX_UNSURE_GLYPHS).fold(None, |best, glyph| {
            let deviation = if glyph == 1 { 0.25 } else { 0.5 };
            nearer_face(best, (deviation, glyph))
        });
        assert_eq!(nearest.map(|(_, glyph)| glyph), Some(1));
    }

    #[test]
    fn blank_glyphs_do_not_settle_the_face_or_use_its_comparison_budget() {
        let db = vectorcraft_text::FontDb::global();
        let face = db.face(vectorcraft_text::FALLBACK_FAMILY, "Regular").unwrap();
        let space = face.glyph_for(' ');
        assert_ne!(space, 0);
        assert!(db.outline(&face, space).elements().is_empty());
        with_builder(16, usize::MAX, |b| {
            let blank = BezPath::new();
            for _ in 0..MAX_UNSURE_GLYPHS {
                let used = b.match_face((1, 1), &face, ' ', &blank).expect("the named face stays in use");
                assert_eq!(used.id(), face.id());
                assert!(!b.matched.contains_key(&1), "a blank glyph settled the style");
                assert_eq!(b.undecided.get(&1).map_or(0, |told| told.unsure), 0);
            }
            let scale = 1000.0 / face.units_per_em();
            let ink = Affine::scale_non_uniform(scale, -scale) * db.outline(&face, face.glyph_for('H')).as_ref().clone();
            assert!(!ink.elements().is_empty());
            b.match_face((1, 2), &face, 'H', &ink).expect("the letter matches");
            assert_eq!(b.matched.get(&1).and_then(Option::as_ref).map(|f| f.id()), Some(face.id()));
        });
    }

    /// Matching a glyph's form identifies its face and caches the form for setting its character.
    #[test]
    fn the_form_that_tells_a_face_is_looked_for_once() {
        let db = vectorcraft_text::FontDb::global();
        let face = db.face("Source Sans 3", "Regular").unwrap();
        let figure = face.feature_glyphs(&[face.glyph_for('1')]).glyphs.into_iter().find(|g| g.features == [(*b"onum", 1)]).unwrap();
        let scale = 1000.0 / face.units_per_em();
        let ink = Affine::scale_non_uniform(scale, -scale) * db.outline(&face, figure.gid).as_ref().clone();
        let old = TEST_MAX_FORM_SEARCHES.replace(1);
        let (used, form, cut_short) = with_builder(16, usize::MAX, |b| {
            let used = b.match_face((1, 5), &face, '1', &ink).map(|face| face.id());
            let form = b.forms.find((1, 5), &face, "1", || panic!("the face match caches the form"));
            (used, form.is_some(), b.forms.is_cut_short())
        });
        TEST_MAX_FORM_SEARCHES.set(old);
        assert_eq!((used, form, cut_short), (Some(face.id()), true, false));
    }

    /// A line with a character that may be drawn out of reading order is compared with the forms of default
    /// features when it comes in: the font draws its contextual `a` before a `b`, and not before a space.
    #[test]
    fn a_line_is_checked_for_default_forms_when_it_comes_in() {
        use vectorcraft_text::test_fonts::{SUBSTITUTIONS_IN_TEXT_FAMILY, substitutions_in_text_font};
        let db = vectorcraft_text::FontDb::global();
        db.add_font(substitutions_in_text_font().expect("the test font builds"));
        let face = db.face(SUBSTITUTIONS_IN_TEXT_FAMILY, "Regular").expect("the test face");
        let scale = 1000.0 / face.units_per_em();
        let ink = Affine::scale_non_uniform(scale, -scale) * db.outline(&face, face.glyph_for('C')).as_ref().clone();
        let look = Look {
            font: 1,
            family: SUBSTITUTIONS_IN_TEXT_FAMILY.into(),
            style: "Regular".into(),
            version: None,
            size: 20.0,
            h_scale: 100.0,
            fill: Some(Paint::solid(Color::BLACK)),
            stroke: None,
            overprint_fill: false,
            overprint_stroke: false,
        };
        let at = |i: usize| Placement::of(Affine::translate((10.0 * i as f64, 50.0)) * Affine::scale_non_uniform(0.02, -0.02)).unwrap();
        for (text, lost) in [("ab \u{0915}\u{093F}", false), ("a \u{0915}\u{093F}", true)] {
            let told: Vec<(bool, usize)> = with_builder(16, usize::MAX, |b| {
                let form = b.forms.find((1, 5), &face, "a", || ink.clone());
                assert!(form.is_some(), "the contextual form of a");
                let mut line = TextLine::new(at(0), 1.0);
                for (i, c) in text.chars().enumerate() {
                    assert!(line.push(&look, at(i), 1.0, 10.0, &c.to_string()), "{c} of {text}");
                    if c == 'a' {
                        line.note_form(form.clone());
                    }
                }
                b.end_line(line, vec![]);
                b.lines.values().map(|facts| (facts.lost_forms, facts.unchecked_forms.len())).collect()
            });
            assert_eq!(told, [(lost, 0)], "{text:?}");
        }
    }

    /// What `f` gives of a builder that has begun a page, with `objects` left and at most `length`
    /// path elements of glyph outlines kept.
    fn with_builder<T>(objects: usize, length: usize, f: impl FnOnce(&mut Builder<'_>) -> T) -> T {
        let file = pdf_with(&[PdfPage::new(100.0, 100.0, "")], &[], None);
        let pdf = craft::pdf::syntax::Pdf::new(Arc::new(file)).unwrap();
        let mut b = Builder::new(1, Colors::new(&pdf, vec![]), TextAs::Outlines, false);
        b.begin_page(Scan::default());
        b.objects_left = objects;
        let old = TEST_MAX_KEPT_LENGTH.replace(length);
        let out = f(&mut b);
        TEST_MAX_KEPT_LENGTH.set(old);
        out
    }

    #[test]
    fn an_optional_group_only_spends_an_object_if_it_fits() {
        use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

        with_builder(16, usize::MAX, |b| {
            b.split_objects_left = 4;
            let (objects, split_objects) = (b.objects_left, b.split_objects_left);
            b.most_objects = objects + split_objects;
            b.room = Some(Room::new(1, OBJECT_MEMORY));
            b.id();

            with_free(Some(SPARE_MEMORY), None, || {
                assert!(b.group_id().is_none());
                assert_eq!((b.objects_left, b.split_objects_left), (objects, split_objects));
                assert!(!b.out_of_memory());
            });
            with_free(Some(SPARE_MEMORY + OBJECT_MEMORY), None, || {
                assert!(b.group_id().is_some());
                assert_eq!((b.objects_left, b.split_objects_left), (objects - 1, split_objects));
            });
        });

        for (objects, room_for, taken) in [(16, 1, 0), (16, 3, 3), (2, 2, 2)] {
            with_builder(objects, usize::MAX, |b| {
                let split_objects = 4;
                b.split_objects_left = split_objects;
                b.most_objects = objects + split_objects;
                b.room = Some(Room::new(1, OBJECT_MEMORY));
                b.id();
                with_free(Some(SPARE_MEMORY + room_for * OBJECT_MEMORY), None, || {
                    assert_eq!(b.take_objects(3), taken);
                    assert_eq!((b.objects_left, b.split_objects_left), (objects - taken, split_objects));
                    assert!(!b.out_of_memory());
                });
            });
        }
    }

    /// A soft mask needs memory for its whole copy before any of its objects get fresh ids.
    #[test]
    fn a_mask_copy_checks_memory_for_all_its_objects() {
        use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

        for (free, copied) in [(OBJECT_MEMORY, false), (2 * OBJECT_MEMORY, true)] {
            with_builder(16, usize::MAX, |b| {
                b.most_objects = b.objects_left + b.split_objects_left;
                b.room = Some(Room::new(4, OBJECT_MEMORY));
                let mut child = Node::group(b.id(), vec![]);
                child.extras_mut().mask = Some(Box::new(OpacityMask::new(Node::group(b.id(), vec![]), true)));
                let mask = OpacityMask::new(Node::group(b.id(), vec![Arc::new(child)]), true);
                let next = b.next;
                with_free(Some(SPARE_MEMORY + free), None, || {
                    let copy = b.fresh_mask(mask.clone());
                    assert_eq!(copy.is_some(), copied);
                    if let Some(copy) = copy {
                        assert!(!Arc::ptr_eq(&copy.art, &mask.art));
                        assert_eq!(b.next - next, 3);
                    } else {
                        assert_eq!(b.next, next);
                        assert!(b.out_of_memory());
                        assert!(b.fresh_mask(mask).is_none());
                    }
                });
            });
        }
    }

    /// One stretched line can cross a chunk's outline limit only where there is room for its outline.
    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn an_outline_that_crosses_the_first_chunk_needs_memory() {
        use super::super::stretched::DrawnLine;
        use vectorcraft_doc::source::with_free;

        let mut path = BezPath::new();
        path.move_to((10.0, 15.0));
        path.line_to((15.0, 75.0));
        path.line_to((20.0, 15.0));
        let ctm = Affine::scale_non_uniform(1.0, 3.0);
        let stroke = StrokeProps { line_width: 1.0, ..StrokeProps::default() };
        for (chunks, free, note) in [(1, 0, None), (2, 0, Some(MEAN_WEIGHTS_MEMORY)), (2, 1 << 40, None)] {
            with_builder(16, usize::MAX, |b| {
                b.most_outlined = Chunks::of(chunks, 1).count(MAX_OUTLINED);
                b.outlined = MAX_OUTLINED - 1;
                let drawn = with_free(Some(free), None, || b.draw_line(&path, ctm, &stroke));
                if note.is_none() {
                    assert!(matches!(drawn, DrawnLine::Outline(outline) if outline.elements().len() > 1));
                } else {
                    let mean = super::super::state::mean_scale(ctm);
                    assert!(matches!(drawn, DrawnLine::Stroke((weight, dashes)) if (weight, dashes) == (mean, mean)));
                }
                assert_eq!(b.warnings, note.map(String::from).into_iter().collect::<Vec<_>>());
            });
        }
    }

    /// Each copy of a soft mask takes its points off those left, whatever ends the run of objects drawn
    /// through it. The runs that only an overlap ends have points of their own. Without enough of those,
    /// objects that overlap share a mask. Without enough of the others, a run is drawn through the art read,
    /// not a copy of it.
    #[test]
    fn the_copies_of_a_soft_mask_stay_within_the_points_left() {
        let square = |b: &mut Builder<'_>, gray: f32| {
            let mut ap = Appearance::default();
            ap.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(gray, gray, gray)))));
            Node::path(b.id(), PathData::from_bezpath(&Rect::new(0.0, 0.0, 50.0, 50.0).to_path(0.1)), ap)
        };
        // Three squares, over each other or with a run of its own each (`ends`), with room for so many whole
        // copies of the mask, less so many points, for the runs that an overlap ends (`split`) and for the
        // others (`own`): how many masks there are, how many of them are copies, how many whole copies there
        // is still room for of each kind, and whether the import warns.
        let drawn = |split: (usize, usize), own: (usize, usize), ends: bool| {
            with_builder(usize::MAX, usize::MAX, |b| {
                let art = square(b, 0.5);
                let (read, (points, _)) = (art.id, points_of(&art));
                assert_eq!(points, art.path_data().map_or(0, PathData::anchor_count));
                let spec = MaskSpec::Mask(OpacityMask::new(art, true));
                b.note_gray(&spec);
                b.mask = Some(Arc::new(spec));
                b.split_points_left = split.0 * points - split.1;
                b.mask_points_left = own.0 * points - own.1;
                for _ in 0..3 {
                    let n = square(b, 0.0);
                    b.push_masked(n);
                    if ends {
                        b.flush_masked();
                    }
                }
                b.flush_masked();
                let ids: Vec<NodeId> = b.stack[0].children.iter().filter_map(|n| Some(n.extras().mask.as_ref()?.art.id)).collect();
                let copied = ids.iter().filter(|id| **id != read).count();
                let left = (b.split_points_left / points, b.mask_points_left / points);
                (ids.len(), copied, left, b.warnings.iter().any(|w| w == MASK_SHARED))
            })
        };
        assert_eq!(drawn((2, 0), (1, 0), false), (3, 3, (0, 0), false));
        assert_eq!(drawn((2, 1), (1, 0), false), (2, 2, (0, 0), true));
        assert_eq!(drawn((1, 1), (1, 0), false), (1, 1, (0, 0), true));
        assert_eq!(drawn((2, 0), (1, 1), false), (3, 2, (0, 0), false));
        assert_eq!(drawn((2, 0), (3, 0), true), (3, 3, (2, 0), false));
        assert_eq!(drawn((2, 0), (3, 1), true), (3, 2, (2, 0), false));
        assert_eq!(drawn((2, 0), (1, 1), true), (3, 0, (2, 0), false));
    }

    /// The art of a mask with no room left for a copy counts as all the objects it is copied as when the
    /// document gives each an id of its own, those of the masks in it included, and as more for what such a
    /// copy does not share.
    #[test]
    fn mask_art_used_without_a_copy_counts_as_what_it_becomes() {
        // How many of the import's objects a use of the mask art that `art` makes takes.
        let taken = |art: &dyn Fn(&mut Builder<'_>) -> Node| {
            with_builder(100_000, usize::MAX, |b| {
                let art = art(b);
                let id = art.id;
                b.mask_points_left = 0;
                let used = b.fresh_mask(OpacityMask::new(art, true)).unwrap();
                assert_eq!(used.art.id, id, "not a copy");
                100_000 - b.objects_left
            })
        };
        let square =
            |b: &mut Builder<'_>| Node::path(b.id(), PathData::from_bezpath(&Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1)), Appearance::default());
        let text = |b: &mut Builder<'_>, letters: usize| {
            let line = vectorcraft_doc::TextObject::point(kurbo::Point::ZERO, &"a".repeat(letters), Default::default());
            Node::new(b.id(), NodeKind::Text(Box::new(line)))
        };
        assert_eq!(taken(&square), 1);
        assert_eq!(taken(&|b| text(b, 10 * POINTS_PER_OBJECT)), 1 + 10);
        // More objects in the mask of the art than are counted for a copy.
        let nested = 2 * MAX_MASKS_IN_MASK;
        let holds_mask = |b: &mut Builder<'_>| {
            let inner: Vec<_> = (0..nested).map(|_| Arc::new(Node::group(b.id(), vec![]))).collect();
            let mut art = Node::group(b.id(), vec![]);
            art.extras_mut().mask = Some(Box::new(OpacityMask::new(Node::group(b.id(), inner), true)));
            art
        };
        assert_eq!(taken(&holds_mask), 2 + nested);
        // Two objects of the art use one mask art, of an object and ten objects' worth of type.
        let shares_mask = |b: &mut Builder<'_>| {
            b.mask_points_left = 0;
            let read = OpacityMask::new(text(b, 10 * POINTS_PER_OBJECT), true);
            let masked = |b: &mut Builder<'_>| {
                let mut n = Node::group(b.id(), vec![]);
                n.extras_mut().mask = Some(Box::new(b.fresh_mask(read.clone()).unwrap()));
                Arc::new(n)
            };
            let children = vec![masked(b), masked(b)];
            b.objects_left = 100_000;
            Node::group(b.id(), children)
        };
        assert_eq!(taken(&shares_mask), 1 + 2 * (1 + 1 + 10));
    }

    /// The points of what a copy of a soft mask holds: the masks in its art count, and so do stops of gradients
    /// and type.
    #[test]
    fn a_copy_of_a_soft_mask_holds_the_points_of_all_its_art() {
        with_builder(100, usize::MAX, |b| {
            let path = PathData::from_bezpath(&Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1));
            let anchors = path.anchor_count();
            let gradient = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(Default::default())));
            let mut masked = Node::path(b.id(), path.clone(), Appearance::basic(gradient, Paint::None, 1.0));
            masked.extras_mut().mask = Some(Box::new(OpacityMask::new(Node::path(b.id(), path, Appearance::default()), true)));
            let text = Node::new(b.id(), NodeKind::Text(Box::new(vectorcraft_doc::TextObject::point(kurbo::Point::ZERO, "abc", Default::default()))));
            let art = Node::group(b.id(), vec![Arc::new(masked), Arc::new(text)]);
            let copy = MaskCopy::of(&art, &HashMap::new());
            assert_eq!((copy.objects, copy.points), (4, 2 * anchors + 2 + 3));
            // The two subpaths and the three letters.
            assert_eq!(copy.unshared, 2 + 3);
            // Two objects share a mask counted before, which holds just as many objects as a copy may.
            let mut counted = HashMap::new();
            let read = Arc::new(Node::group(b.id(), vec![]));
            counted.insert(read.id, MaskCopy { objects: MAX_MASKS_IN_MASK, points: 1, unshared: 0, depth: 1 });
            let masked = |id: NodeId| {
                let mut n = Node::group(id, vec![]);
                n.extras_mut().mask = Some(Box::new(OpacityMask { art: Arc::clone(&read), ..OpacityMask::new(Node::group(id, vec![]), true) }));
                Arc::new(n)
            };
            let once = MaskCopy::of(&masked(b.id()), &counted);
            assert_eq!((once.objects, once.points), (1 + MAX_MASKS_IN_MASK, 1));
            let children = vec![masked(b.id()), masked(b.id())];
            let twice = MaskCopy::of(&Node::group(b.id(), children), &counted);
            assert_eq!((twice.objects, twice.points), (3 + 2 * MAX_MASKS_IN_MASK, usize::MAX));
        });
    }

    /// A run of masked objects keeps a box for each of the first ones. The last box holds all the others and
    /// what is between them, and no text object.
    #[test]
    fn a_run_of_masked_objects_keeps_so_many_boxes() {
        use super::super::state::MaskedRun;
        let square = |i: usize| Rect::from_origin_size((20.0 * i as f64, 0.0), (10.0, 10.0));
        let gap = |i: usize| Rect::from_origin_size((20.0 * i as f64 + 12.0, 0.0), (5.0, 5.0));
        let (most, text) = (MaskedRun::MAX_BOXES, OfText::Object(0));
        let mut run = MaskedRun::default();
        run.measure((0..most).map(|i| (square(i), text)).collect());
        assert!(run.meets(square(most - 1), OfText::No) && !run.meets(square(most - 1), text));
        assert!(!run.meets(square(most), OfText::No) && !run.meets(gap(most - 1), OfText::No));
        run.measure(vec![(square(most), text)]);
        assert!(!run.meets(square(most), text));
        run.measure(vec![(square(most + 1), OfText::No)]);
        assert!(run.meets(gap(most - 1), text) && run.meets(square(most + 1), OfText::No));
        assert!(!run.meets(gap(most - 2), OfText::No) && !run.meets(square(0), text));
    }

    /// The half-opaque square glyph number `i`, apart from the others and of their text object, in
    /// red or blue, filled or stroked.
    fn glyph(i: u32, red: bool, stroke: bool) -> GlyphRun {
        let x = f64::from(i) * 20.0;
        GlyphRun {
            path: Rect::new(x, 0.0, x + 10.0, 10.0).to_path(0.1),
            paint: Paint::solid(if red { Color::rgb(1.0, 0.0, 0.0) } else { Color::rgb(0.0, 0.0, 1.0) }),
            opacity: 0.5,
            stroke: stroke.then(StrokeProps::default),
            ctm: Affine::IDENTITY,
            overprint: false,
            text: GlyphText { object: Some(0), fill_stroke: true, ..GlyphText::default() },
        }
    }

    /// A stroke is unlike the one on its part's text under a matrix that stretches lines the other way, though
    /// the two are as wide in the mean.
    #[test]
    fn a_stroke_stretched_another_way_is_unlike_the_one_on_the_text() {
        let [along, across] = [[2.0, 0.0, 0.0, 0.5, 0.0, 0.0], [0.5, 0.0, 0.0, 2.0, 0.0, 0.0]].map(|m| {
            let pen = StrokeProps { line_width: 1.0, ..StrokeProps::default() };
            GlyphRun { stroke: Some(pen), ctm: Affine::new(m), ..glyph(0, true, true) }
        });
        let on_text = [along];
        assert!(!unlike(&on_text, Some(0), &on_text[0]));
        assert!(unlike(&on_text, Some(0), &across));
        assert!(unlike(&on_text, None, &on_text[0]), "the text of the part has no stroke");
    }

    /// How many paths each element kept holds, how many objects are written, and whether the import
    /// says it left some out.
    fn state(b: &Builder<'_>) -> (Vec<usize>, usize, bool) {
        let kept = b.glyphs.elements.iter().map(|e| e.runs.len()).collect();
        (kept, b.stack.first().map_or(0, |f| f.children.len()), b.warnings.iter().any(|w| w == TOO_MANY_OBJECTS))
    }

    /// The paths of glyphs kept are at most the import's objects left. The glyph past them, which
    /// needs a path of its own, has those kept written, and it and all after it are left out.
    #[test]
    fn the_paths_of_glyphs_kept_stay_within_the_objects_left() {
        with_builder(4, usize::MAX, |b| {
            for i in 0..4 {
                b.outline_glyph(glyph(i, i % 2 == 0, false));
            }
            assert_eq!(state(b), (vec![4], 0, false), "as many paths as objects");
            b.outline_glyph(glyph(4, false, false));
            assert_eq!(state(b), (vec![4], 0, false), "drawn as the last: in its path");
            for i in 5..20 {
                b.outline_glyph(glyph(i, i % 2 == 1, false));
                assert_eq!(state(b), (vec![], 4, true), "glyph {i}");
            }
        });
        // Lines of type, an element each.
        with_builder(4, usize::MAX, |b| {
            for i in 0..4 {
                b.outline_line(vec![glyph(i, true, false)], RESHAPED_TEXT_NOTE);
            }
            assert_eq!(state(b), (vec![1; 4], 0, false));
            for i in 4..20 {
                b.outline_line(vec![glyph(i, true, false), glyph(i, false, false)], RESHAPED_TEXT_NOTE);
                assert_eq!(state(b), (vec![], 4, true), "line {i}");
            }
        });
    }

    /// The search for a glyph that a later one replaces counts each object it measures, at any depth in a
    /// group, and the points of long paths. Without enough looks left it stops, and none are left.
    #[test]
    fn the_search_for_a_replaced_glyph_counts_objects_at_any_depth() {
        // A path of so many squares in five groups, one in the other: whether the search was complete, and
        // how many of the `looks` are left.
        let searched = |squares: usize, looks: usize| {
            with_builder(usize::MAX, usize::MAX, |b| {
                let mut path = BezPath::new();
                for _ in 0..squares {
                    path.extend(Rect::new(0.0, 0.0, 5.0, 5.0).to_path(0.1));
                }
                let mut n = Node::path(b.id(), PathData::from_bezpath(&path), Appearance::default());
                for _ in 0..5 {
                    n = Node::group(b.id(), vec![Arc::new(n)]);
                }
                b.span_art.insert(n.id, (1, true));
                b.replaced_looks_left = looks;
                b.stack.last_mut().unwrap().children.push(Arc::new(n));
                let (from, complete) = b.replaced_from(1, Rect::new(50.0, 50.0, 60.0, 60.0));
                assert_eq!(from, None, "the glyph is clear of the art");
                (complete, b.replaced_looks_left)
            })
        };
        assert_eq!(searched(1, 10), (true, 4), "five groups and a path");
        assert_eq!(searched(1, 6), (true, 0));
        assert_eq!(searched(1, 5), (false, 0));
        assert_eq!(searched(32, 10), (true, 2), "and two more for 128 points");
    }

    /// The strokes of an operator make one element of the lines it filled, whose paths still count: the
    /// path of the strokes needs an object too.
    #[test]
    fn the_strokes_of_glyphs_kept_count_with_the_lines_they_join() {
        let filled_and_stroked = |objects: usize| {
            with_builder(objects, usize::MAX, |b| {
                for stroke in [false, true] {
                    for i in 0..3 {
                        b.outline_line(vec![glyph(i, true, stroke)], RESHAPED_TEXT_NOTE);
                    }
                }
                state(b)
            })
        };
        assert_eq!(filled_and_stroked(4), (vec![4], 0, false), "the fills of three lines, and the strokes");
        assert_eq!(filled_and_stroked(3), (vec![], 3, true));
    }

    /// Glyphs kept go on after a nested reading, which has only the objects their paths leave.
    #[test]
    fn a_nested_reading_leaves_the_glyphs_kept_their_objects() {
        with_builder(4, usize::MAX, |b| {
            let alternate = |b: &mut Builder<'_>, glyphs: std::ops::Range<u32>| glyphs.for_each(|i| b.outline_glyph(glyph(i, i % 2 == 0, false)));
            alternate(b, 0..3);
            let art = b.nested(Rect::ZERO, BlendMode::Normal, None, |b| alternate(b, 0..5)).unwrap();
            assert_eq!(art.len(), 1);
            assert_eq!(state(b), (vec![3], 0, true));
            b.flush();
            assert_eq!(state(b), (vec![], 3, true));
        });
    }

    /// The groups in a type 3 glyph drawn in a knockout group are in that group too. Those in the art of
    /// a mask or a pattern cell are not.
    #[test]
    fn a_nested_reading_is_in_the_open_knockout_group_when_it_reads_a_glyph() {
        use crate::import_scan::ImageScope;
        with_builder(4, usize::MAX, |b| {
            let inside = |b: &mut Builder<'_>, scope| {
                let mut seen = None;
                b.nested(Rect::ZERO, BlendMode::Normal, scope, |b| seen = Some((b.open_groups.in_knockout(), b.open_groups.draws_elements())));
                seen
            };
            assert_eq!(inside(b, Some(ImageScope::Type3(1))), Some((false, false)));
            b.open_groups.push();
            b.open_groups.set_knockout();
            assert_eq!(inside(b, Some(ImageScope::Type3(1))), Some((true, false)));
            assert_eq!(inside(b, Some(ImageScope::Pattern(1))), Some((false, false)));
            assert_eq!(inside(b, None), Some((false, false)));
            assert!(b.open_groups.draws_elements(), "as before the readings");
        });
    }

    /// A line still open, or kept back for its strokes, can come in as a path for each of its glyphs: a
    /// nested reading leaves an object for each.
    #[test]
    fn a_nested_reading_leaves_a_line_the_objects_of_its_outlines() {
        for parked in [false, true] {
            with_builder(4, usize::MAX, |b| {
                let at = Placement::of(Affine::scale_non_uniform(0.01, -0.01)).unwrap();
                let mut line = TextLine::new(at, 0.5);
                line.file_conflict = true;
                let glyphs: Vec<_> = (0..3).map(|i| glyph(i, i % 2 == 0, false)).collect();
                if parked {
                    b.parked.push((line, glyphs));
                } else {
                    (b.text, b.text_glyphs) = (Some(line), glyphs);
                }
                let cell = |b: &mut Builder<'_>| (0..5).for_each(|i| b.outline_glyph(glyph(i, i % 2 == 0, false)));
                assert_eq!(b.nested(Rect::ZERO, BlendMode::Normal, None, cell).unwrap().len(), 1, "parked: {parked}");
                b.flush();
                assert_eq!(state(b), (vec![], 3, true), "parked: {parked}");
            });
        }
    }

    /// The fills and strokes of a masked group that become elements of the file's knockout group each
    /// take a copy of the mask, and the objects of the masks in its own art count with each copy.
    /// Without room for the copies, or with too many such objects, the group keeps its one mask.
    #[test]
    fn the_copies_of_a_mask_count_the_masks_in_its_art() {
        // `nested`: how many objects the mask of the mask's art holds.
        let elements = |nested: usize, objects: usize| {
            with_builder(objects, usize::MAX, |b| {
                let mut square = |opacity: f32| {
                    let mut n = Node::path(b.id(), PathData::from_bezpath(&Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1)), Appearance::default());
                    n.opacity = opacity;
                    n
                };
                let (fill, stroke, mut outer) = (square(0.5), square(0.25), square(1.0));
                let inner: Vec<_> = (1..nested).map(|_| Arc::new(square(1.0))).collect();
                if nested > 0 {
                    outer.extras_mut().mask = Some(Box::new(OpacityMask::new(Node::group(b.id(), inner), true)));
                }
                let mut group = Node::group(b.id(), vec![Arc::new(fill), Arc::new(stroke)]);
                group.knockout = Knockout::On;
                group.extras_mut().mask = Some(Box::new(OpacityMask::new(outer, true)));
                (b.knockout_elements(vec![Arc::new(group)], 0).len(), b.objects_left)
            })
        };
        assert_eq!(elements(0, 2), (2, 0), "two copies of one object");
        assert_eq!(elements(0, 1), (1, 1), "no room for the second");
        assert_eq!(elements(3, 8), (2, 0), "two copies of one object and the three of its mask");
        assert_eq!(elements(3, 7), (1, 7), "no room for the second");
        assert_eq!(elements(MAX_MASKS_IN_MASK, 10_000), (2, 10_000 - 2 * (1 + MAX_MASKS_IN_MASK)));
        assert_eq!(elements(MAX_MASKS_IN_MASK + 1, 10_000), (1, 10_000), "too many in the mask's mask");
    }

    /// Art whose layer can't be told is hidden in one transparency group with art outside the
    /// layers, which shows on the page's own layer.
    #[test]
    fn art_that_cannot_be_sorted_is_hidden_beside_art_outside_the_layers() {
        with_builder(9, usize::MAX, |b| {
            let kind = FrameKind::Group { opacity: 0.5, blend: BlendMode::Normal, mask: None, isolate: false, knockout: false };
            b.stack.push(Frame::new(kind));
            for (i, group) in [(0, Some(UNSORTED)), (1, None)] {
                let n = b.outline_node(glyph(i, true, false)).unwrap();
                b.emit_in(Arc::new(n), group);
            }
            b.pop_frame();
            assert_eq!(b.root_groups, [None]);
            let art = b.stack[0].children[0].children().unwrap();
            assert_eq!(art.iter().map(|n| n.visible).collect::<Vec<_>>(), [false, true]);
        });
    }

    /// A hidden clip group, knockout group or group of [`Builder::plain_groups`] in a knockout group
    /// stays as it is: its art does not take its place, where it would show.
    #[test]
    fn a_hidden_group_stays_whole_and_hidden_in_a_knockout_group() {
        with_builder(9, usize::MAX, |b| {
            let clip = clip_group(b, &[(0.5, BlendMode::Normal), (0.25, BlendMode::Normal)]);
            let art = clip.children().unwrap()[1..].to_vec();
            let mut knockout = Node::group(b.id(), art.clone());
            knockout.knockout = Knockout::On;
            let mut plain = Node::group(b.id(), art);
            plain.knockout = Knockout::Off;
            b.plain_groups.insert(plain.id, vec![None; 2]);
            for mut n in [clip, knockout, plain] {
                n.visible = false;
                let elements = b.knockout_elements(vec![Arc::new(n.clone())], 0);
                assert_eq!(elements.iter().map(|e| (e.id, e.visible)).collect::<Vec<_>>(), [(n.id, false)]);
            }
        });
    }

    /// The objects of a hidden neutral group, such as the glyphs of a Type 3 font on a hidden layer,
    /// stay in it and hidden in a knockout group: right in it, and in a hidden group in a visible one.
    #[test]
    fn the_objects_of_a_hidden_neutral_group_stay_hidden_in_a_knockout_group() {
        with_builder(9, usize::MAX, |b| {
            let art = [0.5, 0.25].map(|opacity| {
                let mut n = b.outline_node(glyph(0, true, false)).unwrap();
                n.opacity = opacity;
                Arc::new(n)
            });
            let mut glyphs = Node::group(b.id(), art.to_vec());
            glyphs.visible = false;
            let glyphs = Arc::new(glyphs);
            let round = Arc::new(Node::group(b.id(), vec![glyphs.clone()]));
            for hidden in [glyphs, round] {
                let mut beside = b.outline_node(glyph(1, true, false)).unwrap();
                beside.opacity = 1.0;
                let mut g = Node::group(b.id(), vec![hidden, Arc::new(beside)]);
                (g.knockout, g.opacity) = (Knockout::On, 0.5);
                let elements = b.knockout_elements(vec![Arc::new(g)], 0);
                // How many objects of an element show, each with the groups round it.
                fn showing(n: &Node) -> usize {
                    if !n.visible { 0 } else { n.children().map_or(1, |c| c.iter().map(|c| showing(c)).sum()) }
                }
                // The object beside it is the only one that shows, so the group stays one element.
                let shown: Vec<_> = elements.iter().map(|n| (n.opacity, showing(n))).collect();
                assert_eq!(shown, [(0.5, 1)]);
            }
        });
    }

    /// Hidden art doesn't keep the opacity that the visible art of a group shares from the group, and
    /// visible art of another opacity does.
    #[test]
    fn hidden_art_does_not_keep_a_shared_opacity_from_its_group() {
        with_builder(9, usize::MAX, |b| {
            for (visible, group, left) in [(false, 0.5, [1.0, 1.0]), (true, 1.0, [1.0, 0.5])] {
                let n = clip_group(b, &[(1.0, BlendMode::Normal), (0.5, BlendMode::Normal)]);
                let mut art = n.children().unwrap()[1..].to_vec();
                Arc::make_mut(&mut art[0]).visible = visible;
                let shared = take_shared_opacity(&mut art);
                assert_eq!((shared, [art[0].opacity, art[1].opacity]), (group, left), "visible: {visible}");
            }
        });
    }

    /// A group of [`Builder::plain_groups`] alone in a clip of a knockout group opens there, and the clip
    /// group then splits by the layers of the group's objects when it reaches the page.
    #[test]
    fn a_clip_round_a_lone_group_splits_by_the_layers_of_its_art() {
        with_builder(9, usize::MAX, |b| {
            let mut clip = clip_group(b, &[(0.5, BlendMode::Normal), (0.25, BlendMode::Normal)]);
            let drawn = vec![Some(UNSORTED), None];
            let mut group = Node::group(b.id(), clip.children_mut().unwrap().split_off(1));
            b.note_mixed(&mut group, drawn.clone());
            b.plain_groups.insert(group.id, drawn);
            clip.children_mut().unwrap().push(Arc::new(group));
            b.note_mixed(&mut clip, vec![None]);
            let mut children = vec![Arc::new(clip)];
            assert!(b.open_lone_group(&mut children, &mut vec![None]));
            let split = b.split_mixed(children.remove(0), None);
            let found: Vec<_> = split.iter().map(|(n, g)| (*g, n.children().unwrap().len(), n.children().unwrap()[1].opacity)).collect();
            assert_eq!(found, [(Some(UNSORTED), 2, 0.5), (None, 2, 0.25)]);
        });
    }

    /// A clip group splits by the layers of its art while there is room for the clip groups that this adds:
    /// two objects and the anchors of the clipping path for each. The art is hidden, in no layer and, as a
    /// third object, in a layer that doesn't print.
    #[test]
    fn the_copies_of_a_clip_split_by_layer_stay_within_the_objects_and_anchors_left() {
        let cases = [(2, 3, 4, 2, (1, 1)), (2, 1, 4, 1, (1, 4)), (2, 2, 2, 1, (2, 2)), (3, 4, 6, 3, (0, 0)), (3, 3, 6, 1, (3, 6))];
        for (art, objects, anchors, groups, left) in cases {
            with_builder(objects, usize::MAX, |b| {
                b.scan.withheld.insert(7);
                b.clip_anchors_left = anchors;
                let mut clip = clip_group(b, &vec![(1.0, BlendMode::Normal); art]);
                b.note_mixed(&mut clip, [Some(UNSORTED), None, Some(7)][..art].to_vec());
                let split = b.split_mixed(Arc::new(clip), None);
                let hidden = split.iter().flat_map(|(n, _)| n.children().unwrap()).filter(|n| !n.visible).count();
                let found = (split.len(), hidden, (b.objects_left, b.clip_anchors_left));
                assert_eq!(found, (groups, usize::from(groups == 1), left), "{art} in the clip, {objects} objects, {anchors} anchors");
            });
        }
    }

    /// The elements that take the art read of a mask, for want of points for a copy, count it as more
    /// objects than a copy has. The group keeps its one mask when those are too many.
    #[test]
    fn the_uses_of_a_mask_without_a_copy_count_before_a_group_is_taken_apart() {
        // A mask of type as long as ten objects, for two elements, with room for `copies` copies.
        let elements = |copies: usize, objects: usize| {
            with_builder(objects, usize::MAX, |b| {
                let letters = 10 * POINTS_PER_OBJECT;
                let line = vectorcraft_doc::TextObject::point(kurbo::Point::ZERO, &"a".repeat(letters), Default::default());
                let art = Node::new(b.id(), NodeKind::Text(Box::new(line)));
                b.mask_points_left = copies * letters;
                let children = [0.5, 0.25].map(|opacity| {
                    let mut n = Node::path(b.id(), PathData::from_bezpath(&Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1)), Appearance::default());
                    n.opacity = opacity;
                    Arc::new(n)
                });
                let mut group = Node::group(b.id(), children.to_vec());
                group.knockout = Knockout::On;
                group.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
                (b.knockout_elements(vec![Arc::new(group)], 0).len(), b.objects_left)
            })
        };
        assert_eq!(elements(2, 2), (2, 0), "two copies");
        assert_eq!(elements(1, 1 + 11), (2, 0), "a copy and the art read");
        assert_eq!(elements(1, 1 + 10), (1, 11), "no room for the art read");
        assert_eq!(elements(0, 2 * 11 - 1), (1, 21), "no room for the second use");
    }

    /// A clip group of a triangle round rectangles, each with an opacity and a blend mode of `art`.
    fn clip_group(b: &mut Builder<'_>, art: &[(f32, BlendMode)]) -> Node {
        let mut triangle = BezPath::new();
        triangle.move_to((0.0, 0.0));
        triangle.line_to((100.0, 0.0));
        triangle.line_to((50.0, 100.0));
        triangle.close_path();
        let mut children = vec![Arc::new(b.clip_node(&triangle, FillRule::NonZero))];
        for (opacity, blend) in art {
            let mut n = Node::path(b.id(), PathData::from_bezpath(&Rect::new(20.0, 0.0, 90.0, 40.0).to_path(0.1)), Appearance::default());
            (n.opacity, n.blend) = (*opacity, *blend);
            children.push(Arc::new(n));
        }
        Node::new(b.id(), NodeKind::Group { children, clip: true })
    }

    /// The clip groups that `f` makes elements of a knockout group from, as the opacity, the blend mode
    /// and the number of objects of each, with `objects` and `anchors` left, and what is left after it.
    fn clip_elements(objects: usize, anchors: usize, f: impl FnOnce(&mut Builder<'_>) -> Node) -> (Vec<(f32, BlendMode, usize)>, usize, usize) {
        with_builder(objects, usize::MAX, |b| {
            b.clip_anchors_left = anchors;
            let n = f(b);
            let elements = b.knockout_elements(vec![Arc::new(n)], 0);
            let mut ids = HashSet::new();
            for e in &elements {
                e.walk(&mut |n| assert!(ids.insert(n.id), "{:?} twice", n.id));
            }
            let elements = elements.iter().map(|n| (n.opacity, n.blend, n.children().map_or(0, |c| c.len() - 1))).collect();
            (elements, b.objects_left, b.clip_anchors_left)
        })
    }

    /// The objects in a clip group of a knockout group that differ in opacity or blend mode go in a clip
    /// group each, as long as there is room for all the copies of the clip: two objects and the anchors
    /// of the clipping path for each. One short of either, the clip group stays whole and nothing counts.
    #[test]
    fn the_copies_of_a_clip_stay_within_the_objects_and_anchors_left() {
        const NORMAL: BlendMode = BlendMode::Normal;
        let art: Vec<_> = (0..1000).map(|i| (if i % 2 == 0 { 0.5 } else { 0.25 }, NORMAL)).collect();
        let of = |objects, anchors| clip_elements(objects, anchors, |b| clip_group(b, &art));
        let apart: Vec<_> = art.iter().map(|(opacity, blend)| (*opacity, *blend, 1)).collect();
        assert_eq!(of(2 * 999, 3 * 999), (apart, 0, 0));
        assert_eq!(of(2 * 999 - 1, 3 * 999), (vec![(1.0, NORMAL, 1000)], 2 * 999 - 1, 3 * 999));
        assert_eq!(of(2 * 999, 3 * 999 - 1), (vec![(1.0, NORMAL, 1000)], 2 * 999, 3 * 999 - 1));
        // Objects of one opacity are one element, with no copy.
        let alike = |b: &mut Builder<'_>| clip_group(b, &[(0.5, NORMAL); 1000]);
        assert_eq!(clip_elements(0, 0, alike), (vec![(0.5, NORMAL, 1000)], 0, 0));
        // The clip group stays whole with the opacities where they were.
        with_builder(1, usize::MAX, |b| {
            let n = clip_group(b, &[(0.5, NORMAL), (0.25, NORMAL)]);
            assert_eq!(b.knockout_elements(vec![Arc::new(n.clone())], 0), [Arc::new(n)]);
        });
    }

    /// A clip group that stays whole takes the opacity its art shares, so that it knocks out all of the
    /// area its art paints: one with no room for copies, and one with transparency of its own.
    #[test]
    fn a_clip_group_left_whole_in_a_knockout_group_takes_the_opacity_of_its_art() {
        const NORMAL: BlendMode = BlendMode::Normal;
        let blended = |b: &mut Builder<'_>| clip_group(b, &[(0.5, BlendMode::Multiply), (0.5, NORMAL)]);
        assert_eq!(clip_elements(1, 100, blended), (vec![(0.5, NORMAL, 2)], 1, 100));
        let own = |b: &mut Builder<'_>| {
            let mut n = clip_group(b, &[(0.5, NORMAL)]);
            n.opacity = 0.5;
            n
        };
        assert_eq!(clip_elements(0, 0, own), (vec![(0.25, NORMAL, 1)], 0, 0));
    }

    /// The clip group of a masked object takes its mask, also the soft mask of an image. A mask that bounds
    /// the shape of an image stays on it when there is no room for a group round the image: the clip group
    /// hides nothing where such a mask leaves out parts.
    #[test]
    fn an_image_in_a_clip_of_a_knockout_group_keeps_a_mask_that_bounds_its_shape() {
        let masks = |shape: bool| {
            with_builder(0, usize::MAX, |b| {
                let mut n = clip_group(b, &[(0.5, BlendMode::Normal)]);
                b.image_keys.insert(1, ("mask".into(), 1, 1));
                let mask = b.placed_alpha_mask(1, 1, 1, Placed { xf: Affine::IDENTITY, hard: false }).unwrap();
                assert!(matches!(mask.art.kind, NodeKind::Image(_)));
                if shape {
                    b.stencil_masks.insert(mask.art.id);
                }
                let object = Arc::make_mut(n.children_mut().unwrap().last_mut().unwrap());
                object.extras_mut().mask = Some(Box::new(mask));
                let elements = b.knockout_elements(vec![Arc::new(n)], 0);
                let [element] = elements.as_slice() else { panic!("{elements:?}") };
                assert_eq!(element.opacity, 0.5);
                [element, &element.children().unwrap()[1]].map(|n| n.extras().mask.is_some())
            })
        };
        assert_eq!((masks(false), masks(true)), ([true, false], [false, true]));
    }

    /// Clip groups in more clip groups than a document can nest are not looked into.
    #[test]
    fn clips_nested_past_the_depth_of_a_document_stay_as_they_are() {
        let nested = |depth: usize| {
            with_builder(100, usize::MAX, |b| {
                let mut n = clip_group(b, &[(0.5, BlendMode::Normal), (0.25, BlendMode::Normal)]);
                for _ in 0..depth {
                    let mut outer = clip_group(b, &[]);
                    outer.children_mut().unwrap().push(Arc::new(n));
                    n = outer;
                }
                b.objects_left = usize::MAX;
                b.knockout_elements(vec![Arc::new(n)], 0).len()
            })
        };
        assert_eq!(nested(vectorcraft_doc::MAX_DEPTH - 1), 2);
        assert_eq!(nested(vectorcraft_doc::MAX_DEPTH), 1);
    }

    /// Clip groups in each other count the copies of both clips, and a blend mode sets objects of one
    /// opacity apart.
    #[test]
    fn nested_clips_and_blend_modes_in_a_knockout_group_are_elements() {
        const NORMAL: BlendMode = BlendMode::Normal;
        let nested = |b: &mut Builder<'_>| {
            let inner = clip_group(b, &[(0.5, NORMAL), (0.25, NORMAL)]);
            let mut outer = clip_group(b, &[(1.0, NORMAL)]);
            outer.children_mut().unwrap().push(Arc::new(inner));
            outer
        };
        let all = vec![(1.0, NORMAL, 1), (0.5, NORMAL, 1), (0.25, NORMAL, 1)];
        assert_eq!(clip_elements(6, 9, nested), (all, 0, 0), "one copy of the inner clip, and two of the outer one");
        // Room for the inner clip's copy alone.
        assert_eq!(clip_elements(5, 9, nested), (vec![(1.0, NORMAL, 3)], 3, 6));
        let blended = |b: &mut Builder<'_>| clip_group(b, &[(0.5, BlendMode::Multiply), (0.5, NORMAL), (0.5, NORMAL)]);
        assert_eq!(clip_elements(2, 3, blended), (vec![(0.5, BlendMode::Multiply, 1), (0.5, NORMAL, 2)], 0, 0));
    }

    /// The opacity that all the contents of a group in a clip share goes to the group, and from it to the
    /// clip group, when the group knocks out: as a knockout group, isolated or not, or as a neutral one,
    /// such as the glyphs of a Type 3 font. The contents of a neutral one that differ are elements. A
    /// group that does not knock out keeps the opacities.
    #[test]
    fn the_opacity_shared_in_a_group_in_a_clip_of_a_knockout_group_goes_to_the_clip_group() {
        const NORMAL: BlendMode = BlendMode::Normal;
        let of = |knockout: Knockout, isolate: bool, opacities: [f32; 2]| {
            clip_elements(2, 3, |b| {
                let art = opacities.map(|o| {
                    // As the reader gives them: the opacity on the fill.
                    let mut fill = FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
                    fill.opacity = o;
                    let mut ap = Appearance::default();
                    ap.items.push(AppearanceItem::Fill(fill));
                    let mut n = Node::path(b.id(), PathData::from_bezpath(&Rect::new(20.0, 0.0, 90.0, 40.0).to_path(0.1)), ap);
                    if knockout != Knockout::Neutral {
                        lift_opacity(&mut n);
                    }
                    Arc::new(n)
                });
                let mut group = Node::group(b.id(), art.to_vec());
                (group.knockout, group.isolate) = (knockout, isolate);
                let mut clip = clip_group(b, &[]);
                clip.children_mut().unwrap().push(Arc::new(group));
                clip
            })
        };
        for (knockout, isolate) in [(Knockout::On, false), (Knockout::On, true), (Knockout::Neutral, false)] {
            assert_eq!(of(knockout, isolate, [0.5, 0.5]), (vec![(0.5, NORMAL, 1)], 2, 3), "{knockout:?}, {isolate}");
        }
        for knockout in [Knockout::On, Knockout::Neutral] {
            assert_eq!(of(knockout, false, [0.5, 0.25]), (vec![(0.5, NORMAL, 1), (0.25, NORMAL, 1)], 0, 0), "{knockout:?}");
        }
        assert_eq!(of(Knockout::Off, false, [0.5, 0.5]), (vec![(1.0, NORMAL, 1)], 2, 3));
    }

    /// The neutral group of a Type 3 font's glyphs in a knockout group, in no clip, stays and its objects
    /// take the opacities of their fills. In a knockout group in that one, the glyphs count as elements of
    /// the inner group: it takes the opacity that all its art has, and gives its elements to the outer one
    /// when their opacities differ. A group of glyphs of one opacity is one of these, and takes the opacity.
    #[test]
    fn the_glyphs_of_a_type3_font_are_elements_of_a_knockout_group() {
        // The groups of glyphs in a knockout group, by the opacities of their fills, `inner` in a knockout
        // group of their own. Of each element: how it knocks out, its opacity in percent, and its objects,
        // those of a group in it one level down, by their opacities and those of their fills.
        type Element = (Knockout, u32, Vec<(u32, u32)>);
        let of = |inner: bool, groups: &[&[f32]]| -> Vec<Element> {
            with_builder(100, usize::MAX, |b| {
                let mut art = vec![];
                for opacities in groups {
                    let mut glyphs = vec![];
                    for o in *opacities {
                        let mut fill = FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
                        fill.opacity = *o;
                        let mut ap = Appearance::default();
                        ap.items.push(AppearanceItem::Fill(fill));
                        glyphs.push(Arc::new(Node::path(b.id(), PathData::from_bezpath(&Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1)), ap)));
                    }
                    art.push(Arc::new(Node::group(b.id(), glyphs)));
                }
                let mut elements = b.knockout_elements(art, 0);
                if inner {
                    let mut group = Node::group(b.id(), elements);
                    group.knockout = Knockout::On;
                    elements = b.knockout_elements(vec![Arc::new(group)], 0);
                }
                let percent = |o: f32| (o * 100.0).round() as u32;
                let fill = |n: &Node| n.appearance.fill().map_or(100, |f| percent(f.opacity));
                elements
                    .iter()
                    .map(|e| {
                        let mut objects = vec![];
                        e.walk(&mut |n| {
                            if !n.is_container() {
                                objects.push((percent(n.opacity), fill(n)));
                            }
                        });
                        (e.knockout, percent(e.opacity), objects)
                    })
                    .collect()
            })
        };
        let (neutral, on) = (Knockout::Neutral, Knockout::On);
        assert_eq!(of(false, &[&[0.5, 0.25]]), [(neutral, 100, vec![(50, 100), (25, 100)])]);
        assert_eq!(of(true, &[&[0.5, 0.5]]), [(on, 50, vec![(100, 100); 2])], "one opacity");
        assert_eq!(of(true, &[&[0.5, 0.25]]), [(neutral, 50, vec![(50, 100)]), (neutral, 25, vec![(25, 100)])], "the glyphs apart");
        let apart = [(neutral, 50, vec![(100, 100); 2]), (neutral, 25, vec![(100, 100); 2])];
        assert_eq!(of(true, &[&[0.5, 0.5], &[0.25, 0.25]]), apart, "two groups of one opacity each");
        // Opaque glyphs become one element that the knockout groups round it do not look into.
        assert_eq!(of(true, &[&[1.0, 1.0], &[0.5]]), [(on, 100, vec![(100, 100); 2]), (neutral, 50, vec![(100, 100)])]);
        assert_eq!(of(true, &[&[1.0, 1.0], &[1.0]]), [(on, 100, vec![(100, 100); 3])], "nothing to move");
    }

    /// Blended glyphs alone in a knockout group come out of it in a group that does not knock out, beside
    /// other art of it, in its clips and in its glyphs. Alone there, or with an opacity, they stay in it.
    #[test]
    fn blended_glyphs_come_out_of_a_knockout_group_beside_other_art() {
        // How many knockout groups are left in `beside` and a knockout group of `opacity` and `blend` glyphs,
        // all in a group as `round` makes it.
        let left = |beside: usize, opacity: f32, blend: BlendMode, round: &dyn Fn(&mut Builder<'_>, Vec<Arc<Node>>) -> Node| {
            with_builder(100, usize::MAX, |b| {
                let square = |b: &mut Builder<'_>, blend: BlendMode| {
                    let mut n = Node::path(b.id(), PathData::from_bezpath(&Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1)), Appearance::default());
                    n.blend = blend;
                    Arc::new(n)
                };
                let mut art: Vec<_> = (0..beside).map(|_| square(b, BlendMode::Normal)).collect();
                let glyphs = vec![square(b, blend), square(b, blend)];
                let glyphs = Node::group(b.id(), glyphs);
                let mut group = Node::group(b.id(), vec![Arc::new(glyphs)]);
                (group.knockout, group.opacity) = (Knockout::On, opacity);
                art.push(Arc::new(group));
                let mut children = [Arc::new(round(b, art))];
                open_blended_glyphs(&mut children);
                let mut on = 0;
                children[0].walk(&mut |n| on += usize::from(n.knockout == Knockout::On));
                on
            })
        };
        let clip = |b: &mut Builder<'_>, art: Vec<Arc<Node>>| {
            let mut clip = clip_group(b, &[]);
            clip.children_mut().unwrap().extend(art);
            clip
        };
        let glyph = |b: &mut Builder<'_>, art: Vec<Arc<Node>>| Node::group(b.id(), art);
        for round in [&clip as &dyn Fn(&mut Builder<'_>, Vec<Arc<Node>>) -> Node, &glyph] {
            assert_eq!(left(1, 1.0, BlendMode::Multiply, round), 0);
            assert_eq!(left(0, 1.0, BlendMode::Multiply, round), 1, "alone");
            assert_eq!(left(1, 0.5, BlendMode::Multiply, round), 1, "an opacity");
            assert_eq!(left(1, 1.0, BlendMode::Normal, round), 1, "no blend mode");
        }
    }

    /// Glyphs in glyphs are looked into as deep as they are nested, each once.
    #[test]
    fn neutral_groups_in_each_other_count_by_their_objects() {
        with_builder(100, usize::MAX, |b| {
            let square = |b: &mut Builder<'_>, opacity: f32| {
                let mut n = Node::path(b.id(), PathData::from_bezpath(&Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1)), Appearance::default());
                n.opacity = opacity;
                Arc::new(n)
            };
            let [a, c] = [0.5, 0.25].map(|o| square(b, o));
            let mut art = vec![a.clone()];
            for _ in 0..MAX_NESTED {
                art = vec![Arc::new(Node::group(b.id(), art))];
            }
            let (none, stencils) = (HashSet::new(), HashSet::from([a.id]));
            let several = |art: &[Arc<Node>]| several(art, &none);
            assert!(!several(&art), "one object, however deep");
            assert!(holds_opacity(&art[0]));
            assert_eq!(open_neutral_groups(art.clone())[0].opacity, 0.5);
            let two = vec![Arc::new(Node::group(b.id(), vec![a.clone(), c.clone()]))];
            assert!(several(&two));
            assert_eq!(open_neutral_groups(two), [a.clone(), c.clone()]);
            let mut masked = Node::clone(&c);
            masked.extras_mut().mask = Some(Box::new(OpacityMask::new(Node::clone(&a), true)));
            let masked = [Arc::new(Node::group(b.id(), vec![a, Arc::new(masked)]))];
            assert!(!several(&masked), "a glyph with a mask");
            assert!(super::several(&masked, &stencils), "a glyph with an image mask");
            assert!(!several(&[]));
            // The patches of one shading, opaque or not.
            let patches = |b: &mut Builder<'_>, opacity: f32| {
                let patch =
                    vectorcraft_doc::live::GradientMesh::from_surface(1, 1, &|u, v| kurbo::Point::new(u, v), &|_, _| Color::rgb(1.0, 0.0, 0.0));
                let art = [1.0, opacity].map(|o| {
                    let mut n = Node::new(b.id(), NodeKind::Mesh(patch.clone()));
                    n.opacity = o;
                    Arc::new(n)
                });
                [Arc::new(Node::group(b.id(), art.to_vec()))]
            };
            assert_eq!([1.0, 0.5].map(|o| several(&patches(b, o))), [false, true]);
        });
    }

    /// An image, or the area of an image mask, takes one of the objects left and its opacity mask another.
    /// With room for one of the two only, neither is added.
    #[test]
    fn an_object_and_its_opacity_mask_count_before_they_are_added() {
        for (objects, added, left) in [(3, 1, 1), (2, 1, 0), (1, 0, 1)] {
            with_builder(objects, usize::MAX, |b| {
                let mut square = || Node::path(b.id(), PathData::from_bezpath(&Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1)), Appearance::default());
                let (area, mask) = (square(), square());
                b.push_node(area.with_mask(Some(Box::new(OpacityMask::new(mask, true)))));
                assert_eq!((b.stack[0].children.len(), b.objects_left), (added, left), "{objects}");
                assert_eq!(b.warnings.iter().any(|w| w == TOO_MANY_OBJECTS), added == 0, "{objects}");
            });
        }
    }

    /// A path pushed with its points takes an object for each [`POINTS_PER_OBJECT`] of them and one for
    /// itself. Without room for them it is left out, with a warning.
    #[test]
    fn a_path_pushed_with_its_points_counts_them() {
        for (objects, added, left) in [(4, 1, 1), (3, 1, 0), (2, 0, 2), (1, 0, 1)] {
            with_builder(objects, usize::MAX, |b| {
                let mut path = BezPath::new();
                path.move_to((0.0, 0.0));
                (1..2 * POINTS_PER_OBJECT).for_each(|i| path.line_to((i as f64, (i % 2) as f64)));
                let n = Node::path(b.id(), PathData::from_bezpath(&path), Appearance::default());
                b.push_path(n);
                assert_eq!((b.stack[0].children.len(), b.objects_left), (added, left), "{objects}");
                assert_eq!(b.warnings.iter().any(|w| w == TOO_MANY_OBJECTS), added == 0, "{objects}");
            });
        }
    }

    /// An open zigzag whose points count as `objects` besides the path itself.
    fn zigzag(objects: usize) -> BezPath {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        (1..=objects * POINTS_PER_OBJECT).for_each(|i| path.line_to((i as f64, (i % 2) as f64)));
        path
    }

    /// A line that paints nothing gives back the objects of its points, unless it is kept for the glyph it
    /// goes along: then they count, also when they are charged only now.
    #[test]
    fn an_unpainted_line_counts_its_points_only_on_a_glyph() {
        for (on_glyph, points, added, left) in [(true, (6, 0), 1, 8), (true, (0, 6), 1, 2), (false, (6, 0), 0, 15)] {
            with_builder(10, usize::MAX, |b| {
                let line = zigzag(6);
                let glyph = Node::path(b.id(), PathData::from_bezpath(&line), Appearance::default());
                if on_glyph {
                    let (ink, ink_areas) = (vec![line.bounding_box()], vec![crate::import_text::OutlineArea::of(&line)]);
                    b.lines.insert(glyph.id, LineFacts { ink, ink_areas, ..LineFacts::default() });
                }
                b.push_node(glyph);
                b.push_unpainted_line(line, vectorcraft_doc::StrokeLayer::new(Paint::None, 1.0), BlendMode::Normal, points);
                assert_eq!((b.stack[0].children.len(), b.objects_left), (1 + added, left), "{on_glyph} {points:?}");
            });
        }
    }

    /// Without room for its copies, a clip round nothing but art of hidden layers goes, and gives back the
    /// objects of its points.
    #[test]
    fn a_clip_dropped_from_hidden_art_gives_back_its_points() {
        with_builder(1, usize::MAX, |b| {
            b.scan.hidden.extend([1, 2]);
            let clip = b.clip_node(&zigzag(6), FillRule::NonZero);
            let art = [1, 2].map(|group| (Arc::new(Node::path(b.id(), PathData::from_bezpath(&zigzag(1)), Appearance::default())), Some(group)));
            b.pop_clip(clip, Vec::from(art), None, None);
            assert_eq!((b.stack[0].children.len(), b.objects_left), (2, 7));
        });
    }

    /// Art left out with its clip gives its objects back, but not once the memory for them ran out. What is
    /// told of the lines in it goes with it.
    #[test]
    fn art_left_out_with_its_clip_leaves_nothing_behind() {
        use vectorcraft_doc::source::{SPARE_MEMORY, with_free};

        let mut clip = BezPath::new();
        clip.move_to((0.0, 0.0));
        (1..=6 * POINTS_PER_OBJECT).for_each(|i| clip.line_to((i as f64, (i % 2) as f64)));
        for (full, left) in [(false, 5), (true, 0)] {
            with_builder(5, usize::MAX, |b| {
                let frame = b.clip_frame(&clip, FillRule::NonZero);
                b.stack.push(frame);
                let n = Node::path(b.id(), PathData::from_bezpath(&clip), Appearance::default());
                b.lines.insert(n.id, LineFacts::default());
                b.outlined_lines.insert(n.id, (clip.clone(), vectorcraft_doc::StrokeLayer::new(Paint::None, 1.0)));
                b.pages.round_strokes.insert(n.id, Rect::ZERO);
                let group = Node::group(b.id(), vec![Arc::new(n)]);
                b.push_node(group);
                assert_eq!(b.objects_left, 4);
                if full {
                    b.most_objects = usize::MAX;
                    b.room = Some(Room::new(1, OBJECT_MEMORY));
                    assert!(with_free(Some(SPARE_MEMORY), None, || b.out_of_memory()));
                }
                b.pop_frame();
                assert_eq!((b.stack[0].children.len(), b.objects_left), (0, left), "{full}");
                assert_eq!((b.lines.len(), b.outlined_lines.len(), b.pages.round_strokes.len()), (0, 0, 0), "{full}");
            });
        }
    }

    /// An object with a mask of its own takes the mask of the group round it in a knockout group only. The
    /// art of one that hides what is outside it goes through the other, in a group when it has a mask
    /// already. When neither hides that, or the object's own mask bounds its shape, the group keeps its mask.
    #[test]
    fn an_object_takes_a_second_mask_when_one_of_them_hides_what_is_outside_it() {
        with_builder(100, usize::MAX, |b| {
            let square = |b: &mut Builder<'_>| {
                Node::path(b.id(), PathData::from_bezpath(&Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1)), Appearance::default())
            };
            let hides = OpacityMask::new(square(b), true);
            let shows = OpacityMask::new(square(b), false);
            let inverts = OpacityMask { invert: true, ..OpacityMask::new(square(b), true) };
            let object = |b: &mut Builder<'_>, own: &OpacityMask| square(b).with_mask(Some(Box::new(own.clone())));
            let first = object(b, &hides);
            assert!(!b.takes_mask(&first, Some(&shows)), "in no knockout group");
            b.open_groups.push();
            b.open_groups.set_knockout();
            for (own, of_group, takes) in
                [(&hides, &hides, true), (&hides, &shows, true), (&inverts, &hides, true), (&shows, &shows, false), (&inverts, &shows, false)]
            {
                let n = object(b, own);
                assert_eq!(b.takes_mask(&n, Some(of_group)), takes, "{own:?} in {of_group:?}");
                assert!(b.takes_mask(&n, None));
            }
            // Each blend mode stays when both have one.
            let mut blended = object(b, &hides);
            blended.blend = BlendMode::Multiply;
            let blended = Arc::new(blended);
            assert!(b.takes_group(&blended, BlendMode::Normal, false, Some(&shows)));
            assert!(!b.takes_group(&blended, BlendMode::Screen, false, Some(&shows)));

            // The mask of a group as deep as a document can nest does not get deeper.
            let deep = |b: &mut Builder<'_>, clip: bool| {
                let art = (1..vectorcraft_doc::MAX_DEPTH).fold(square(b), |art, _| Node::group(b.id(), vec![Arc::new(art)]));
                OpacityMask::new(art, clip)
            };
            let (deep_hides, deep_shows) = (deep(b, true), deep(b, false));
            assert_eq!(b.mask_copy(&deep_hides).depth, vectorcraft_doc::MAX_DEPTH);
            assert_eq!(b.own_mask_holds(&hides, &deep_hides), Some(false));
            assert_eq!(b.own_mask_holds(&hides, &deep_shows), None);

            b.stencil_masks.insert(hides.art.id);
            assert!(!b.takes_mask(&first, Some(&shows)), "a mask that bounds the shape");

            // Whichever of the two hides what is outside it holds the other.
            for (a, c) in [(&hides, &shows), (&shows, &hides), (&inverts, &hides)] {
                let both = b.both_masks(a.clone(), c.clone());
                let other = if a.art.id == hides.art.id { c } else { a };
                assert_eq!((both.clip, both.invert, both.art.children().is_none()), (true, false, true));
                assert_eq!(both.art.extras().mask.as_deref(), Some(other));
                let third = b.both_masks(both.clone(), shows.clone());
                assert_eq!(third.art.children().map(Vec::as_slice), Some(std::slice::from_ref(&both.art)));
                assert_eq!(third.art.extras().mask.as_deref(), Some(&shows));
            }
        });
    }

    /// A see-through object with alpha as shape becomes a group in a knockout group, which takes its blend mode
    /// and not its opacity, and counts as one object. Without room for that object it stays as it is, with a
    /// warning, and so does, without one, an object with alpha as opacity or an opaque one.
    #[test]
    fn a_see_through_shape_is_a_group_in_a_knockout_group() {
        with_builder(1, usize::MAX, |b| {
            let square = |b: &mut Builder<'_>, opacity: f32| {
                let path = PathData::from_bezpath(&Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1));
                let mut n = Node::path(b.id(), path, Appearance::default());
                (n.opacity, n.blend) = (opacity, BlendMode::Multiply);
                Arc::new(n)
            };
            let (shape, opaque, other) = (square(b, 0.5), square(b, 1.0), square(b, 0.5));
            b.alpha_shapes.extend([shape.id, opaque.id]);
            for n in [&opaque, &other] {
                assert_eq!(b.knockout_elements(vec![n.clone()], 0), std::slice::from_ref(n));
            }
            assert_eq!((b.objects_left, b.warnings.len()), (1, 0));
            let elements = b.knockout_elements(vec![shape.clone()], 0);
            let [group] = elements.as_slice() else { panic!("one element: {elements:?}") };
            assert_eq!((group.opacity, group.blend, group.knockout), (1.0, BlendMode::Multiply, Knockout::Off));
            let inside: Vec<_> = group.children().unwrap().iter().map(|n| (n.id, n.opacity, n.blend)).collect();
            assert_eq!(inside, [(shape.id, 0.5, BlendMode::Normal)]);
            assert_eq!((b.objects_left, b.warnings.len()), (0, 0));
            assert_eq!(b.knockout_elements(vec![shape.clone()], 0), std::slice::from_ref(&shape), "no room");
            assert_eq!(b.warnings, [SHAPE_HIDES_BELOW]);
        });
    }

    /// An area with an image mask becomes a group in a knockout group, which takes its opacity and blend
    /// mode and counts as one object. Without room for that object the area stays as it is, and so does
    /// one whose mask is not an image mask. An area in a group with a soft mask adds no object.
    #[test]
    fn an_area_with_an_image_mask_is_a_group_in_a_knockout_group() {
        with_builder(1, usize::MAX, |b| {
            let square = |b: &mut Builder<'_>| {
                Node::path(b.id(), PathData::from_bezpath(&Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1)), Appearance::default())
            };
            let mut area = square(b);
            (area.opacity, area.blend) = (0.5, BlendMode::Multiply);
            area.extras_mut().mask = Some(Box::new(OpacityMask::new(square(b), true)));
            let mask = area.extras().mask.as_ref().map(|m| m.art.id).unwrap();
            let area = Arc::new(area);
            assert_eq!(b.knockout_elements(vec![area.clone()], 0), std::slice::from_ref(&area), "a soft mask");
            b.stencil_masks.insert(mask);
            let elements = b.knockout_elements(vec![area.clone()], 0);
            let [group] = elements.as_slice() else { panic!("one element: {elements:?}") };
            assert_eq!((group.opacity, group.blend, group.knockout), (0.5, BlendMode::Multiply, Knockout::Off));
            assert!(group.extras().mask.is_none());
            let inside = group.children().unwrap();
            assert_eq!(inside.iter().map(|n| (n.id, n.opacity, n.blend)).collect::<Vec<_>>(), [(area.id, 1.0, BlendMode::Normal)]);
            assert_eq!(inside[0].extras().mask, area.extras().mask);
            assert_eq!((b.objects_left, b.warnings.len()), (0, 0));
            assert_eq!(b.knockout_elements(vec![area.clone()], 0), std::slice::from_ref(&area), "no room");
            assert_eq!(b.warnings, [MASK_HIDES_BELOW]);
            // The blend mode stays in an isolated group.
            for (isolate, blend, inside) in [(false, BlendMode::Multiply, BlendMode::Normal), (true, BlendMode::Normal, BlendMode::Multiply)] {
                let mut round = Node::group(b.id(), vec![area.clone()]);
                round.isolate = isolate;
                round.extras_mut().mask = Some(Box::new(OpacityMask::new(square(b), true)));
                let elements = b.knockout_elements(vec![Arc::new(round)], 0);
                let [group] = elements.as_slice() else { panic!("one element: {elements:?}") };
                assert_eq!((group.opacity, group.blend, group.knockout), (0.5, blend, Knockout::Off));
                let area = &group.children().unwrap()[0];
                assert_eq!((area.opacity, area.blend), (1.0, inside));
            }
        });
    }

    /// An image hides what is below it when it has no alpha. One that a color colorizes does only when it
    /// is opaque, as its white is clear otherwise, and when it does not overprint.
    #[test]
    fn an_image_in_a_cell_is_opaque_when_all_of_it_hides_what_is_below() {
        with_builder(usize::MAX, usize::MAX, |b| {
            let placed = Placed { xf: Affine::IDENTITY, hard: false };
            let mut image =
                |key: u128, png: Option<Vec<u8>>| b.image_node(key, || png.map(|png| (ImageBlob::new("image/png", png), 1, 1)), placed).unwrap();
            let plain = image(1, gray_png(vec![128], 1, 1));
            let clear = image(2, rgba_png(vec![0, 0, 0, 128], 1, 1));
            let colorized = |opaque: bool, overprint: bool| {
                let mut n = plain.clone();
                n.extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0))));
                n.extras_mut().colorize_opaque = opaque;
                n.extras_mut().colorize_overprint = overprint;
                n
            };
            for (case, n, want) in [
                ("no alpha", plain.clone(), true),
                ("alpha", clear, false),
                ("a clear white", colorized(false, false), false),
                ("an opaque white", colorized(true, false), true),
                ("an overprinted color", colorized(true, true), false),
            ] {
                assert_eq!(b.opaque_art(&[Arc::new(n)]), want, "{case}");
            }
        });
    }

    /// The path of the polygon of `corners`.
    fn polygon(corners: &[(f64, f64)]) -> PathData {
        let mut path = BezPath::new();
        for (i, p) in corners.iter().enumerate() {
            if i == 0 { path.move_to(*p) } else { path.line_to(*p) }
        }
        path.close_path();
        PathData::from_bezpath(&path)
    }

    /// The polygon of `n` corners on a circle round `x`, 50 of the radius 100.
    fn round_polygon(n: u32, x: f64) -> PathData {
        let corners: Vec<_> = (0..n).map(|i| (std::f64::consts::TAU * f64::from(i) / f64::from(n)).sin_cos()).collect();
        polygon(&corners.iter().map(|(sin, cos)| (x + 100.0 * cos, 50.0 + 100.0 * sin)).collect::<Vec<_>>())
    }

    /// Only one convex polygon of few anchors is kept to tell what it hides, and it hides what is all in
    /// it, whichever way it runs.
    #[test]
    fn a_cover_is_one_convex_polygon_of_few_anchors() {
        let r = Rect::new(20.0, 20.0, 80.0, 80.0);
        let hides = |path: &PathData| Cover::new(path).map(|c| c.hides(r));
        let mut square = vec![(20.0, 20.0), (80.0, 20.0), (80.0, 80.0), (20.0, 80.0)];
        assert_eq!(hides(&polygon(&square)), Some(true));
        square.reverse();
        assert_eq!(hides(&polygon(&square)), Some(true), "the other way round");
        assert_eq!(hides(&polygon(&[(20.0, 20.0), (79.0, 20.0), (79.0, 80.0), (20.0, 80.0)])), Some(false), "too narrow");
        assert_eq!(hides(&polygon(&[(50.0, 20.0), (80.0, 50.0), (50.0, 80.0), (20.0, 50.0)])), Some(false), "in its corners alone");
        assert_eq!(hides(&polygon(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (50.0, 40.0), (0.0, 100.0)])), None, "a notch");
        assert_eq!(hides(&PathData::from_bezpath(&kurbo::Circle::new((50.0, 50.0), 100.0).to_path(0.1))), None, "curves");
        let two = [polygon(&square), polygon(&square)].into_iter().flat_map(|p| p.subpaths).collect();
        assert_eq!(hides(&PathData::new(two)), None, "two outlines");
        assert_eq!(hides(&PathData::new(vec![])), None);
        let most = u32::try_from(Cover::MAX_ANCHORS).unwrap();
        assert_eq!([most, most + 1].map(|n| hides(&round_polygon(n, 50.0))), [Some(true), None]);
    }

    /// The objects over opaque polygons read a bounded number of their corners: none of polygons with
    /// many anchors, and no more in one import than there may be. A rectangle under the objects still
    /// hides the art below them, until the corners are spent.
    #[test]
    fn the_corners_read_to_tell_what_opaque_polygons_hide_are_limited() {
        // Whether art shows through `objects` see-through squares on a white one, drawn over 63 polygons
        // of `anchors` beside them, and how many of the corners `left` are read.
        let shows = |anchors: u32, objects: usize, left: usize| {
            with_builder(1000, usize::MAX, |b| {
                let mut path = |path: PathData, opacity: f32| {
                    let mut ap = Appearance::default();
                    ap.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(1.0, 1.0, 1.0)))));
                    let mut n = Node::path(b.id(), path, ap);
                    n.opacity = opacity;
                    Arc::new(n)
                };
                let mut art: Vec<_> = (0..63).map(|_| path(round_polygon(anchors, 1000.0), 1.0)).collect();
                art.push(path(polygon(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)]), 1.0));
                art.extend((0..objects).map(|_| path(polygon(&[(10.0, 10.0), (20.0, 10.0), (20.0, 20.0), (10.0, 20.0)]), 0.5)));
                let everywhere = Rect::new(-5000.0, -5000.0, 5000.0, 5000.0);
                let mut below = Painted::default();
                below.add(everywhere);
                let mut after = left;
                (b.shows_below(&art, &[], everywhere, &below, &mut after), left - after)
            })
        };
        let few = u32::try_from(Cover::MAX_ANCHORS).unwrap();
        for objects in [2, 200] {
            // Of the rectangle alone.
            assert_eq!(shows(1000, objects, MAX_COVER_CORNERS), (false, 4 * objects));
            assert_eq!(shows(few, objects, MAX_COVER_CORNERS), (false, (63 * Cover::MAX_ANCHORS + 4) * objects));
            assert_eq!(shows(1000, objects, 7), (true, 7), "one object, and none of the second");
        }
        assert_eq!(shows(1000, 2, 8), (false, 8));
    }

    /// An opaque rectangle on a hidden layer hides none of the art below a group, and one that shows does.
    #[test]
    fn a_rectangle_on_a_hidden_layer_hides_no_art_below_a_group() {
        with_builder(100, usize::MAX, |b| {
            let mut square = |r: Rect, opacity: f32| {
                let mut n = Node::path(b.id(), PathData::from_bezpath(&r.to_path(0.1)), Appearance::default());
                n.appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)))));
                n.opacity = opacity;
                Arc::new(n)
            };
            let everywhere = Rect::new(0.0, 0.0, 100.0, 100.0);
            let art = vec![square(everywhere, 1.0), square(Rect::new(10.0, 10.0, 20.0, 20.0), 0.5)];
            let backdrops = [square(everywhere, 1.0), square(everywhere, 1.0)];
            let group = Node::group(b.id(), art);
            let mut below = Painted::default();
            below.add(everywhere);
            // The layers of the rectangle and of the see-through square over it, and whether art below shows.
            let hidden = Some(UNSORTED);
            for (layers, shows) in [([None, None], false), ([hidden, None], true), ([hidden, hidden], false)] {
                b.plain_groups.insert(group.id, layers.to_vec());
                let mut left = MAX_COVER_CORNERS;
                assert_eq!(b.shows_below(group.children().unwrap(), b.layers_in(&group), everywhere, &below, &mut left), shows, "{layers:?}");
            }
            // Art on a hidden layer in the knockout group round it is not below the group either.
            b.open_groups.push();
            b.open_groups.set_knockout();
            b.stack.push(Frame::new(FrameKind::Group { opacity: 1.0, blend: BlendMode::Normal, mask: None, isolate: false, knockout: true }));
            b.below_frames_left = 10;
            for (backdrop, (layer, painted)) in backdrops.into_iter().zip([(hidden, false), (None, true)]) {
                let frame = b.stack.last_mut().unwrap();
                frame.children.push(backdrop);
                frame.child_groups.push(layer);
                assert_eq!(b.art_below().meets(everywhere), painted, "{layer:?}");
            }
        });
    }

    /// A hidden opaque rectangle hides nothing under a see-through object of its group, and a visible one
    /// does.
    #[test]
    fn a_hidden_object_does_not_cover_the_art_below_its_group() {
        with_builder(100, usize::MAX, |b| {
            for visible in [true, false] {
                let mut path = |r: Rect, opacity: f32, visible: bool| {
                    let mut n = Node::path(b.id(), PathData::from_bezpath(&r.to_path(0.1)), Appearance::default());
                    n.appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)))));
                    (n.opacity, n.visible) = (opacity, visible);
                    Arc::new(n)
                };
                let art = vec![path(Rect::new(0.0, 0.0, 100.0, 100.0), 1.0, visible), path(Rect::new(10.0, 10.0, 20.0, 20.0), 0.5, true)];
                let group = Node::group(b.id(), art);
                let everywhere = Rect::new(-500.0, -500.0, 500.0, 500.0);
                // Art below the see-through square alone.
                let mut below = Painted::default();
                below.add(Rect::new(12.0, 12.0, 18.0, 18.0));
                let mut corners = MAX_COVER_CORNERS;
                // An opaque object hides the art below it by itself.
                assert_eq!(b.shows_below(group.children().unwrap(), &[], everywhere, &below, &mut corners), !visible, "visible: {visible}");
            }
        });
    }

    /// Clip groups nested deeper than groups can be stay whole on the page, with a warning, as they come
    /// out of a group that composited nothing. Up to that they are split by layer.
    #[test]
    fn clip_groups_nested_too_deep_to_split_stay_whole() {
        let warns = |levels: usize| {
            with_builder(1000, usize::MAX, |b| {
                b.scan.withheld.insert(7);
                let mut clip = clip_group(b, &[(1.0, BlendMode::Normal), (1.0, BlendMode::Normal)]);
                b.note_mixed(&mut clip, vec![Some(7), None]);
                for _ in 1..levels {
                    let mut outer = clip_group(b, &[]);
                    outer.children_mut().unwrap().push(Arc::new(clip));
                    b.note_mixed(&mut outer, vec![None]);
                    clip = outer;
                }
                let split = b.split_mixed(Arc::new(clip), None);
                (split.len(), b.warnings.iter().any(|w| w == WITHHELD_ART_PRINTS))
            })
        };
        assert_eq!(warns(MAX_NESTING + 1), (2, false));
        assert_eq!(warns(MAX_NESTING + 2), (1, true));
    }

    /// The art of several optional content groups in one clip goes in a clip group for each run of
    /// objects of one group, as long as there is room for the copies of the clip: two objects and the
    /// anchors of the clip each. Without the room, or in a group that composites its art together, the
    /// art that shows shares one clip group. Without the room, art of a hidden group stays in its group.
    #[test]
    fn a_clip_is_copied_for_the_art_of_each_layer_within_the_limits() {
        // For each object made: its optional content group, and how many objects its clip cuts.
        let cut = |objects: usize, anchors: usize, whole: bool| {
            with_builder(objects, usize::MAX, |b| {
                b.scan.hidden.insert(1);
                b.clip_anchors_left = anchors;
                b.open_groups.push();
                if whole {
                    b.open_groups.set_whole();
                    let kind = FrameKind::Group { opacity: 0.5, blend: BlendMode::Normal, mask: None, isolate: false, knockout: false };
                    b.stack.push(Frame::new(kind));
                }
                let mut triangle = BezPath::new();
                triangle.move_to((0.0, 0.0));
                triangle.line_to((100.0, 0.0));
                triangle.line_to((50.0, 100.0));
                triangle.close_path();
                let clip = b.clip_node(&triangle, FillRule::NonZero);
                let art = [Some(0), Some(0), Some(1), Some(0), None].map(|group| {
                    let square = PathData::from_bezpath(&Rect::new(20.0, 0.0, 90.0, 40.0).to_path(0.1));
                    (Arc::new(Node::path(b.id(), square, Appearance::default())), group)
                });
                b.pop_clip(clip, Vec::from(art), Some(0), Some(0));
                let mut ids = HashSet::new();
                let frame = b.stack.last().unwrap();
                for n in &frame.children {
                    n.walk(&mut |n| assert!(ids.insert(n.id), "{:?} twice", n.id));
                }
                let groups = if whole { &frame.child_groups } else { &b.root_groups };
                let made: Vec<_> = groups.iter().copied().zip(frame.children.iter().map(|n| n.children().map(|c| c.len() - 1))).collect();
                (made, b.objects_left, b.clip_anchors_left, b.warnings.iter().any(|w| w == LAYERS_CLIPPED_TOGETHER))
            })
        };
        let apart = vec![(Some(0), Some(2)), (Some(1), Some(1)), (Some(0), Some(1)), (None, Some(1))];
        assert_eq!(cut(6, 9, false), (apart, 0, 0, false), "three copies of the clip");
        let together = vec![(Some(1), None), (Some(0), Some(4))];
        assert_eq!(cut(5, 9, false), (together.clone(), 5, 9, true), "no room for the objects");
        assert_eq!(cut(6, 8, false), (together, 6, 8, true), "no room for the anchors");
        assert_eq!(cut(6, 9, true), (vec![(Some(0), Some(5))], 6, 9, false), "one object in a group kept whole");
    }

    /// Whether a group open now composites its art together, which holds until the outermost such group
    /// ends.
    #[test]
    fn a_group_that_composites_together_holds_the_groups_in_it() {
        let mut groups = super::super::state::OpenGroups::default();
        groups.push();
        assert!(!groups.is_whole());
        groups.push();
        groups.set_whole();
        groups.push();
        groups.set_knockout();
        groups.pop();
        assert!(groups.is_whole(), "in the outer one");
        groups.pop();
        assert!(!groups.is_whole());
        groups.set_knockout();
        assert!(groups.is_whole(), "a knockout group");
        groups.pop();
        assert!(!groups.is_whole());
    }

    /// The open frames looked through for the art below the groups of an import are limited: past the
    /// limit art may be below a group anywhere, so that its objects become elements of the knockout
    /// group.
    #[test]
    fn the_frames_looked_through_for_the_art_below_a_group_are_limited() {
        with_builder(100, usize::MAX, |b| {
            let square = |b: &mut Builder<'_>, r: Rect| {
                let mut n = Node::path(b.id(), PathData::from_bezpath(&r.to_path(0.1)), Appearance::default());
                n.appearance.items.push(AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)))));
                n.opacity = 0.5;
                Arc::new(n)
            };
            let (near, far) = (Rect::new(0.0, 0.0, 10.0, 10.0), Rect::new(50.0, 50.0, 60.0, 60.0));
            b.open_groups.push();
            b.open_groups.set_knockout();
            let knockout = FrameKind::Group { opacity: 1.0, blend: BlendMode::Normal, mask: None, isolate: false, knockout: true };
            let mut frame = Frame::new(knockout);
            frame.children.push(square(b, near));
            b.stack.push(frame);
            b.stack.extend((0..98).map(|_| Frame::new(FrameKind::Skip)));
            assert_eq!(b.stack.len(), 100);
            b.below_frames_left = 250;
            let mut look = || {
                let below = b.art_below();
                (below.meets(near), below.meets(far), b.below_frames_left)
            };
            assert_eq!([look(), look(), look(), look()], [(true, false, 150), (true, false, 50), (true, true, 50), (true, true, 50)]);
            // In a glyph drawn in a knockout group, whose art is not in the glyph's frames, art may be
            // anywhere below a knockout group of the glyph.
            let page = std::mem::take(&mut b.open_groups);
            for (in_glyph, anywhere) in [(false, false), (true, true)] {
                b.open_groups = if in_glyph { page.inside() } else { Default::default() };
                b.open_groups.push();
                b.open_groups.set_knockout();
                b.below_frames_left = 100;
                assert_eq!((b.art_below().meets(far), b.below_frames_left), (anywhere, 0));
            }
            b.open_groups = page;
            // The two squares of a group with no art below them stay one element while there is room.
            for (left, whole) in [(100, true), (99, false)] {
                b.below_frames_left = left;
                let art = vec![square(b, far), square(b, far)];
                let mut group = Node::group(b.id(), art);
                group.knockout = Knockout::Off;
                b.plain_groups.insert(group.id, vec![None; 2]);
                // Art with no such group in it needs no look.
                let other = square(b, far);
                b.keep_groups(&[other]);
                assert_eq!((b.plain_groups.len(), b.below_frames_left), (1, left));
                let mut clip = clip_group(b, &[]);
                clip.children_mut().unwrap().push(Arc::new(group));
                b.keep_groups(&[Arc::new(clip)]);
                assert_eq!((b.plain_groups.is_empty(), b.below_frames_left), (whole, left % 100), "{left}");
            }
        });
    }

    /// Glyphs drawn alike share a path only up to the length of outlines kept: past it they go on in
    /// another one, and none is left out. See-through ones may then show through each other, which the
    /// import says.
    #[test]
    fn the_outlines_of_glyphs_kept_stay_within_their_length() {
        let one = glyph(0, true, false).path.elements().len();
        let drawn = |length: usize, glyphs: u32, opacity: f32| {
            with_builder(100, length, |b| {
                for i in 0..glyphs {
                    b.outline_glyph(GlyphRun { opacity, ..glyph(i, true, false) });
                }
                (state(b), b.warnings.iter().any(|w| w == GLYPHS_PARTED))
            })
        };
        for opacity in [0.5, 1.0] {
            let parted = opacity < 1.0;
            assert_eq!(drawn(3 * one, 3, opacity), ((vec![1], 0, false), false));
            assert_eq!(drawn(3 * one, 4, opacity), ((vec![1], 1, false), parted));
            assert_eq!(drawn(3 * one - 1, 3, opacity), ((vec![1], 1, false), parted));
            assert_eq!(drawn(1, 2, opacity), ((vec![1], 1, false), parted), "a glyph longer than that alone");
        }
    }
}
