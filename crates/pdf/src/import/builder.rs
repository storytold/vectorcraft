use super::actual_text::ActualGlyph;
use super::cid::{CidText, FontInfo, comparable, font_chars, identify_glyph, matching_face, replacement, unify_radical};
use super::entry::{
    AI_VIEW, CLIPS_LEFT_OUT, CONFLICTING_GLYPHS_NOTE, GLYPHS_PARTED, MAX_NESTED, OVERPRINT_UNREAD, OVERPRINT_ZERO_MODE, PATTERN_REUSE,
    RESHAPED_TEXT_NOTE, TEXT_LINE_OUTLINES, TEXT_OUTLINES, TOO_MANY_OBJECTS, UNMATCHED_GLYPHS_NOTE, UNNAMED_CHARACTERS_NOTE, UNSORTED,
    WITHHELD_ART_PRINTS, max_objects,
};
use super::reshaped;
use super::state::{
    Builder, Frame, FrameKind, GlyphRun, GlyphText, HeldStroke, KeptGlyphs, MixedClip, PatternReading, Saved, TextElement, WithheldArt, bounds,
    gray_png, grouped, may_overlap, mean_scale, opacity_in_range, paints, round3, stroke_layer, touches, type_stroke,
};
use super::{
    Affine, Appearance, AppearanceItem, Arc, BezPath, BfString, BlendMode, CacheKey, Color, Colors, Families, FillLayer, FillRule, FunctionBudget,
    FunctionPaint, HashMap, HashSet, ImageBlob, ImageObject, Knockout, Look, MaskSpec, MaskType, Native, Node, NodeId, NodeKind, OpacityMask, Paint,
    PathData, PathDrawMode, Pattern, PatternDef, Placement, Rect, Scan, Shape, SoftMask, StrokeProps, TextAs, TextKnockout, TextLine, TextOverprint,
    TilingPattern, Upright, Walked, clipped, contains, extend_clip, fold_stop_opacity, function_paint, gradient_shape, gray_backdrop, hides_backdrop,
    is_rectangle, luminance, mask_spec, mesh_shading, shading_gradient,
};
use crate::import_fonts::program_facts;
use crate::import_scan::MAX_NESTING;
use crate::import_text::{in_reading_order, outlines_glyph};
use crate::import_transfer::{TRANSFER_NOTE, Transfer, blends};
use vectorcraft_doc::stroke_geometry::stretched::{LINE_OUTLINE, shown_scale};
use vectorcraft_text::FileFontInfo;

/// The most lines of type kept for a text-showing operator's stroke pass ([`Builder::park_text`]):
/// beyond them the oldest is finished, and strokes over its glyphs come in as type of their own.
/// They are the lines its fill pass finished, besides the open one: a `TJ` over up to 65 lines is
/// filled and stroked, one over more is a filled object and a stroked one for each part. The
/// pass's first stroke goes over a glyph finished so, which can match a glyph kept (a `TJ` that
/// draws it again where it began): a first stroke that may go over one of them is type of its own
/// too, and ends the pass ([`Builder::hold_stroke`]).
const MAX_PARKED: usize = 64;

/// The most strokes of a stroke pass held to be matched to the glyphs they go over
/// ([`Builder::hold_stroke`]): beyond them, those held are matched to the last glyphs filled one
/// after another that they go over, with as many glyphs filled from there on as strokes held
/// ([`Builder::replayed`]), and the pass goes on from there. The reader tells no operator's
/// start, so the last such run is taken: the operator's fill pass is the one right before its
/// stroke pass. An operator that fills the same run of more than this many glyphs twice at the
/// same places may have its first strokes matched to its second copy; such a pass is matched as
/// well as it can be, not exactly.
const MAX_HELD: usize = 4096;

/// The most glyphs [`Builder::replayed`] compares to the strokes held, for bounded work on
/// hostile input: beyond them, each stroke goes over the first glyph it may go over after the one
/// the stroke before it goes over.
const MAX_REPLAY_WORK: usize = 1 << 20;

/// The most objects that the masks in a mask's own art hold for the mask to be copied for each element
/// of a knockout group ([`Builder::knockout_elements`]). The art of such masks is shared, so in a
/// hostile file it can be read as many more objects than were made, a multiple at every level.
const MAX_MASKS_IN_MASK: usize = 4096;

fn is_colour_face(face: &vectorcraft_text::FontFace) -> bool {
    use skrifa::Tag;
    use skrifa::raw::TableProvider;
    let Ok(font) = skrifa::FontRef::new(face.file_data()) else {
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
            stack: vec![],
            root_groups: vec![],
            blend: BlendMode::Normal,
            page: Rect::ZERO,
            page_boxes: vec![],
            view: Rect::ZERO,
            seen: Rect::ZERO,
            clips: vec![],
            clip_pair: Default::default(),
            shared_pages: false,
            fits_art: false,
            glyphs: KeptGlyphs::default(),
            type3_run: None,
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
            separation_paints: HashMap::new(),
            mixed_raster_declines: HashSet::new(),
            fill_overprint: (false, 0),
            opaque: HashSet::new(),
            warnings: vec![],
            fonts: HashMap::new(),
            font_names: HashMap::new(),
            families: None,
            installed_families: None,
            missing_fonts: vec![],
            file_glyphs: crate::import_fonts::FileFontGlyphs::default(),
            file_fonts: HashMap::new(),
            cid_text: HashMap::new(),
            font_chars: HashMap::new(),
            matched: HashMap::new(),
            identified: HashMap::new(),
            versions: HashMap::new(),
            mask: None,
            masked: vec![],
            masks: HashMap::new(),
            mapped_images: Default::default(),
            transfers_left: crate::import_transfer::MAX_READS,
            patterns: vec![],
            pattern_keys: HashMap::new(),
            function_paints: HashMap::new(),
            function_budget: FunctionBudget::new(),
            objects_left: max_objects(),
            scan: Scan::default(),
            tag_at: 0,
            paint_at: 0,
            aligned: true,
            route,
            unsure: false,
            marked: vec![],
            mixed: HashMap::new(),
            nested: 0,
            image_scope: None,
            white_images: false,
            last_fill: None,
            lines: HashMap::new(),
            pages: Default::default(),
            line_outlines: true,
            outlined: 0,
            enlarged: 1.0,
            sized: false,
            outlined_lines: HashMap::new(),
        }
    }

    pub(super) fn id(&mut self) -> NodeId {
        let id = NodeId(self.next);
        self.next += 1;
        id
    }

    /// A deep copy of `node` with fresh ids.
    fn reid(&mut self, node: &Node) -> Node {
        // Each copy counts against the import's objects: once they are spent nothing more is
        // drawn through a mask, so the copying stops too.
        self.objects_left = self.objects_left.saturating_sub(1);
        let mut n = node.clone();
        n.id = self.id();
        if let Some(ch) = n.children_mut() {
            let old = std::mem::take(ch);
            *ch = old.iter().map(|c| Arc::new(self.reid(c))).collect();
        }
        if let Some(m) = n.extras_if_any().and_then(|e| e.mask.clone()) {
            n.extras_mut().mask = Some(Box::new(self.fresh_mask(*m)));
        }
        n
    }

    /// `m` with fresh ids for its art: a mask read once can mask several objects.
    fn fresh_mask(&mut self, mut m: OpacityMask) -> OpacityMask {
        m.art = Arc::new(self.reid(&m.art));
        m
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
        self.page_boxes = ai_boxes.map(Vec::from).unwrap_or_default();
        self.view
    }

    pub(super) fn begin_page(&mut self, scan: Scan<'p>) {
        self.stack = vec![Frame::new(FrameKind::Root)];
        self.root_groups.clear();
        self.blend = BlendMode::Normal;
        self.fill_overprint = (false, 0);
        self.glyphs = KeptGlyphs::default();
        self.type3_run = None;
        self.text = None;
        self.text_glyphs.clear();
        self.parked.clear();
        self.held.clear();
        self.lost = None;
        self.fill_pass.clear();
        self.mask = None;
        self.masked.clear();
        self.marked.clear();
        self.actual = Default::default();
        (self.scan, self.tag_at, self.aligned, self.paint_at) = (scan, 0, true, 0);
        if self.scan.incomplete_indexed_images {
            self.warn(crate::import_image::INCOMPLETE_INDEXED);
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
                self.warn("some text is set to overprint in a way that can't be read: it knocks out");
                false
            }
            _ => false,
        }
    }

    /// The page's art, split by optional content group (in the order they first paint).
    pub(super) fn end_page(&mut self) -> Vec<(Option<usize>, Vec<Arc<Node>>)> {
        let mut children = self.close_frames();
        // The interpreter drew another number of paths than the file was read to paint: which
        // of them overprint can't be trusted. An image's overprint comes from the interpreter
        // itself, so it stays.
        if self.scan.overprints && self.paint_at != self.scan.paints.len() {
            children.iter_mut().for_each(vectorcraft_doc::overprint::clear_paint_overprints);
            self.warn(OVERPRINT_UNREAD);
        }
        let groups = std::mem::take(&mut self.root_groups);
        let mut parts: Vec<(Option<usize>, Vec<Arc<Node>>)> = vec![];
        // Thousands of groups: find each one's part by index.
        let mut at: HashMap<Option<usize>, usize> = HashMap::new();
        for (n, g) in children.into_iter().zip(groups.into_iter().chain(std::iter::repeat(None))) {
            let i = *at.entry(g).or_insert_with(|| {
                parts.push((g, vec![]));
                parts.len() - 1
            });
            if let Some((_, v)) = parts.get_mut(i) {
                v.push(n);
            }
        }
        parts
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
        group.or_else(|| self.current_group()).filter(|g| !self.withheld(Some(*g)))
    }

    /// Whether the layer of `group` is hidden or doesn't print.
    fn withheld(&self, group: Option<usize>) -> bool {
        group.is_some_and(|g| g == UNSORTED || self.scan.withheld.contains(&g))
    }

    /// Whether the layer of `group` shows but doesn't print.
    fn shows_only(&self, group: Option<usize>) -> bool {
        group.is_some_and(|g| self.scan.withheld.contains(&g) && !self.scan.hidden.contains(&g))
    }

    /// The group that art drawn in the groups `drawn`, all on layers that are hidden or don't print,
    /// goes to as one object: a visible one if there is one, so that its art still shows.
    fn withheld_group(&self, drawn: &[Option<usize>]) -> Option<usize> {
        drawn.iter().copied().find(|g| self.shows_only(*g)).or_else(|| drawn.first().copied()).flatten()
    }

    /// Hide each of `art`, drawn in its group of `drawn`, whose layer is hidden: the object they are
    /// in goes to a visible layer.
    fn hide_hidden(&self, art: &mut [Arc<Node>], drawn: &[Option<usize>]) {
        for (n, g) in art.iter_mut().zip(drawn) {
            if g.is_some_and(|g| g == UNSORTED || self.scan.hidden.contains(&g)) {
                Arc::make_mut(n).visible = false;
            }
        }
    }

    /// The group that a clip or form kept as one object goes to: `group`, its own, else
    /// [`Self::shown_group`]. `drawn`: the group each object in it was drawn in. When some of them
    /// are on layers that are hidden or don't print, or `group` is such a layer, it goes where its
    /// other art goes, so that art still shows and prints.
    fn frame_group(&self, group: Option<usize>, drawn: &[Option<usize>]) -> Option<usize> {
        let rest = self.shown_group(group);
        if !self.withheld(group) && !drawn.iter().any(|g| self.withheld(*g)) {
            return group.or(rest);
        }
        if drawn.iter().all(|g| self.withheld(*g)) {
            return self.withheld_group(drawn);
        }
        drawn.iter().copied().find(|g| g.is_some() && !self.withheld(*g)).flatten().or(rest)
    }

    /// [`Self::hide_hidden`] when `art` goes to a visible layer that doesn't print
    /// ([`Self::withheld_group`]).
    fn hide_beside(&self, art: &mut [Arc<Node>], drawn: &[Option<usize>]) {
        if drawn.iter().any(|g| self.shows_only(*g)) {
            self.hide_hidden(art, drawn);
        }
    }

    /// `art`, each drawn in its group of `drawn`, stays in one transparency group, which composites
    /// it together and so can't be split by layer.
    fn settle_group(&mut self, art: &mut [Arc<Node>], drawn: &[Option<usize>]) {
        if self.is_mixed(art, drawn) {
            self.keep_whole(art, drawn);
        } else {
            self.hide_beside(art, drawn);
        }
    }

    /// Whether `art`, each drawn in its group of `drawn`, is partly on layers that are hidden or
    /// don't print, and partly not, also inside its clip groups.
    fn is_mixed(&self, art: &[Arc<Node>], drawn: &[Option<usize>]) -> bool {
        let apart = drawn.iter().filter(|g| self.withheld(**g)).count();
        (apart > 0 && apart < drawn.len()) || art.iter().any(|n| self.mixed.contains_key(&n.id))
    }

    /// Note the clip group `n`, whose art was drawn in the groups `drawn`, when its art is mixed
    /// ([`Self::is_mixed`]): [`Self::split_mixed`] takes it apart if it reaches the page.
    fn note_mixed(&mut self, n: &mut Node, drawn: Vec<Option<usize>>) {
        let NodeKind::Group { children, clip: true } = &mut n.kind else { return };
        let [_, art @ ..] = children.as_mut_slice() else { return };
        if !self.is_mixed(art, &drawn) {
            self.hide_beside(art, &drawn);
            return;
        }
        let depth = art.iter().filter_map(|c| self.mixed.get(&c.id)).map(|m| m.depth + 1).max().unwrap_or_default();
        if depth > MAX_NESTING {
            self.keep_whole(art, &drawn);
            return;
        }
        self.mixed.insert(n.id, MixedClip { drawn, depth });
    }

    /// Keep `art`, each drawn in its group of `drawn`, in one object on a layer that shows and
    /// prints: its art on hidden layers is hidden, also inside its clip groups, and art on layers
    /// that don't print is warned about.
    fn keep_whole(&mut self, art: &mut [Arc<Node>], drawn: &[Option<usize>]) {
        self.hide_hidden(art, drawn);
        if drawn.iter().any(|g| self.shows_only(*g)) {
            self.warn(WITHHELD_ART_PRINTS);
        }
        for n in art {
            if let Some(m) = self.mixed.remove(&n.id)
                && let Some([_, art @ ..]) = Arc::make_mut(n).children_mut().map(Vec::as_mut_slice)
            {
                self.keep_whole(art, &m.drawn);
            }
        }
    }

    /// Split the clip group `n` that [`Self::note_mixed`] noted in two, one for each layer: its art
    /// on layers that show and print, and the rest. Anything else stays as it is.
    fn split_mixed(&mut self, mut n: Arc<Node>) -> (Arc<Node>, Option<WithheldArt>) {
        let Some(MixedClip { drawn, .. }) = self.mixed.remove(&n.id) else { return (n, None) };
        // The second group is one the file doesn't draw, so it counts as an object too.
        let Some(left) = self.objects_left.checked_sub(1) else {
            if let Some([_, art @ ..]) = Arc::make_mut(&mut n).children_mut().map(Vec::as_mut_slice) {
                self.keep_whole(art, &drawn);
            }
            return (n, None);
        };
        self.objects_left = left;
        let mut shown = Arc::unwrap_or_clone(n);
        let mut art = shown.children_mut().map(std::mem::take).unwrap_or_default().into_iter();
        let clip = art.next();
        let (mut kept, mut apart, mut groups) = (vec![], vec![], vec![]);
        let mut first = None;
        for (child, g) in art.zip(drawn) {
            if self.withheld(g) {
                first.get_or_insert(true);
                groups.push(g);
                apart.push(child);
                continue;
            }
            let (child, inner) = self.split_mixed(child);
            first.get_or_insert(inner.as_ref().is_some_and(|w| w.first));
            kept.push(child);
            if let Some(w) = inner {
                groups.push(w.group);
                apart.push(w.art);
            }
        }
        let group = self.withheld_group(&groups);
        self.hide_beside(&mut apart, &groups);
        let withheld = (!apart.is_empty()).then(|| {
            let mut other = shown.clone();
            other.id = self.id();
            let again = clip.as_deref().cloned().map(|mut c| {
                c.id = self.id();
                Arc::new(c)
            });
            if let Some(children) = other.children_mut() {
                *children = again.into_iter().chain(apart).collect();
            }
            WithheldArt { art: Arc::new(other), group, first: first.unwrap_or_default() }
        });
        if let Some(children) = shown.children_mut() {
            *children = clip.into_iter().chain(kept).collect();
        }
        (Arc::new(shown), withheld)
    }

    /// Add `n` to the open frame; `group`: the optional content group it was drawn in, if it
    /// knows one (else the current one).
    fn emit(&mut self, n: Arc<Node>, group: Option<usize>) {
        self.emit_in(n, group.or_else(|| self.current_group()));
    }

    /// Add `n`, drawn in `group` (`None`: outside every optional content group), to the open frame.
    fn emit_in(&mut self, n: Arc<Node>, group: Option<usize>) {
        if self.stack.len() == 1 {
            let (n, withheld) = self.split_mixed(n);
            let (below, above) = match withheld {
                Some(w) if w.first => (Some((w.art, w.group)), None),
                w => (None, w.map(|w| (w.art, w.group))),
            };
            let Some(f) = self.stack.last_mut() else { return };
            for (n, g) in below.into_iter().chain([(n, group)]).chain(above) {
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
    /// warning) once the import's objects are spent ([`TOO_MANY_OBJECTS`]).
    pub(super) fn push_node(&mut self, mut n: Node) {
        self.write_glyphs();
        let Some(left) = self.objects_left.checked_sub(1) else {
            self.lines.remove(&n.id);
            self.warn(TOO_MANY_OBJECTS);
            return;
        };
        self.objects_left = left;
        if self.blend != BlendMode::Normal && !n.is_container() {
            n.blend = self.blend;
        }
        if self.mask.is_some() {
            self.masked.push(Arc::new(n));
        } else {
            self.emit(Arc::new(n), None);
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

    /// Add nodes from an interpreted Type 3 glyph to the current Type 3 run.
    pub(super) fn push_type3_nodes(&mut self, nodes: Vec<Arc<Node>>) {
        if nodes.is_empty() {
            return;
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

    /// The art drawn through the graphics state's soft mask so far, as one masked object.
    fn flush_masked(&mut self) {
        if self.masked.is_empty() {
            return;
        }
        let art = std::mem::take(&mut self.masked);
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
                let m = self.fresh_mask(m.clone());
                let node = match <[Arc<Node>; 1]>::try_from(art) {
                    Ok([one]) if one.extras().mask.is_none() => {
                        fold_stop_opacity(&one, &m).unwrap_or_else(|| Arc::unwrap_or_clone(one).with_mask(Some(Box::new(m))))
                    }
                    Ok([one]) => {
                        let mut g = Node::group(self.id(), vec![one]);
                        g.extras_mut().mask = Some(Box::new(m));
                        g
                    }
                    Err(all) => {
                        let mut g = Node::group(self.id(), all);
                        g.extras_mut().mask = Some(Box::new(m));
                        g
                    }
                };
                self.emit(Arc::new(node), None);
            }
        }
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

    pub(super) fn pop_frame(&mut self) {
        if self.stack.len() <= 1 {
            return;
        }
        let Some(f) = self.stack.pop() else { return };
        let group = f.group;
        // Where art that no group marks goes, on its own or as the frame.
        let rest = self.shown_group(group);
        let whole = self.frame_group(group, &f.child_groups);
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
            FrameKind::Clip(clip) => {
                let noop = clip.path_data().map(|p| p.to_bezpath()).filter(is_rectangle).map(|p| p.bounding_box().inflate(0.01, 0.01));
                if f.children.is_empty() {
                    None
                } else if noop.is_some_and(|r| bounds(&f.children).is_some_and(|b| contains(r, b))) {
                    // A rectangle around all of its art (a form's box) clips nothing.
                    grouped(f.children, f.child_groups, rest).for_each(|(c, g)| self.emit_in(c, g));
                    None
                } else {
                    Some(self.clip_group(*clip, f.children, f.child_groups))
                }
            }
            FrameKind::Group { opacity, blend, mask, isolate, knockout } => {
                let mut children = f.children;
                // A constant alpha mask is opacity (of a group that isn't isolated).
                let (opacity, mask) = match mask.as_deref() {
                    Some(MaskSpec::Opacity(a)) => (opacity * a, None),
                    Some(MaskSpec::Mask(m)) => (opacity, Some(m.clone())),
                    None => (opacity, None),
                };
                // Isolation only shows with blending or overprinting inside; knockout with several
                // objects.
                let isolate = isolate && (Node::children_blend(&children, &mut |c| c.blends_through()) || children_overprint(&children));
                let knockout = knockout && children.len() > 1;
                if knockout {
                    // Before its elements change places, while each has its group.
                    self.settle_group(&mut children, &f.child_groups);
                    children = self.knockout_elements(children);
                    children.iter_mut().for_each(|c| lift_opacity(Arc::make_mut(c)));
                }
                let plain = opacity >= 0.999 && blend == BlendMode::Normal && mask.is_none() && !isolate && !knockout;
                if children.is_empty() {
                    None
                } else if plain {
                    grouped(children, f.child_groups, rest).for_each(|(c, g)| self.emit_in(c, g));
                    None
                } else if let [only] = children.as_slice()
                    && !only.is_container()
                    && !isolate
                    && !knockout
                    && (mask.is_none() || only.extras().mask.is_none())
                {
                    // A single object in a group: fold opacity, blend and mask into the object.
                    let mut only = (**only).clone();
                    only.opacity *= opacity;
                    if blend != BlendMode::Normal {
                        only.blend = blend;
                    }
                    if let Some(m) = mask {
                        let m = self.fresh_mask(m);
                        only = fold_stop_opacity(&only, &m).unwrap_or_else(|| only.with_mask(Some(Box::new(m))));
                    }
                    Some(only)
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
                    if !knockout {
                        self.settle_group(&mut children, &f.child_groups);
                    }
                    let mut g = Node::group(self.id(), children);
                    (g.opacity, g.blend, g.isolate) = (opacity, blend, isolate);
                    if knockout {
                        g.knockout = Knockout::On;
                    }
                    g.extras_mut().mask = mask.map(|m| Box::new(self.fresh_mask(m)));
                    Some(g)
                }
            }
        };
        if let Some(n) = node {
            self.emit_in(Arc::new(n), whole);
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
    fn reach(&self, n: &Node) -> Option<Rect> {
        if let NodeKind::Group { children, clip: false } = &n.kind {
            return children.iter().filter_map(|c| self.reach(c)).reduce(|a, b| a.union(b));
        }
        let shown = n.visual_bounds();
        let Some(ink) = self.lines.get(&n.id).and_then(|l| l.ink.iter().copied().reduce(|a, b| a.union(b))) else { return shown };
        let (dx, dy) = shown.zip(n.geometric_bounds()).map_or((0.0, 0.0), |(v, g)| (g.x0 - v.x0, g.y0 - v.y0));
        Some(ink.inflate(dx.max(0.0), dy.max(0.0)))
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
        for TextElement { runs, line, .. } in std::mem::take(&mut self.glyphs).elements {
            let masked_apart = line && self.mask.is_some();
            if masked_apart {
                self.flush_masked();
            }
            // The group counts as an object too. Without room for it all, the paths are cut off at
            // the most objects as any others are.
            if runs.iter().any(|r| self.composites(r.opacity)) && may_overlap(&runs) && self.objects_left > runs.len() {
                self.push_knockout(runs);
                if masked_apart {
                    self.flush_masked();
                }
                continue;
            }
            for r in runs {
                let Some(n) = self.outline_node(r) else { continue };
                self.push_node(n);
                if masked_apart {
                    self.flush_masked();
                }
            }
        }
    }

    /// The elements of a knockout group whose art is `children`: the contents of a knockout group
    /// among them take its place when their opacities differ ([`Self::push_knockout`]). They
    /// replace each other either way, and an opacity within a group lessens what the group knocks
    /// out ([`lift_opacity`]).
    fn knockout_elements(&mut self, children: Vec<Arc<Node>>) -> Vec<Arc<Node>> {
        let mut out = Vec::with_capacity(children.len());
        for n in children {
            let mask = n.extras().mask.as_deref();
            let art = match &n.kind {
                NodeKind::Group { children: art, clip: false } if n.knockout == Knockout::On && !n.isolate => art.as_slice(),
                _ => &[],
            };
            let differ = art.first().is_some_and(|a| art.iter().any(|c| c.opacity != a.opacity));
            let free =
                |c: &Arc<Node>| (n.blend == BlendMode::Normal || c.blend == BlendMode::Normal) && (mask.is_none() || c.extras().mask.is_none());
            if !differ || !art.iter().all(free) {
                out.push(n);
                continue;
            }
            // Each element takes a copy of the mask, whose objects count as the import's do, and so
            // do those of the masks in its art ([`Self::reid`] takes them all off).
            let room = mask.is_none_or(|m| {
                objects_of_masks_in(&m.art).is_some_and(|nested| m.art.count().saturating_add(nested).saturating_mul(art.len()) <= self.objects_left)
            });
            if !room {
                out.push(n);
                continue;
            }
            for c in art {
                let mut c = Node::clone(c);
                c.visible &= n.visible;
                c.opacity *= n.opacity;
                if n.blend != BlendMode::Normal {
                    c.blend = n.blend;
                }
                if let Some(m) = mask {
                    c.extras_mut().mask = Some(Box::new(self.fresh_mask(m.clone())));
                }
                out.push(Arc::new(c));
            }
        }
        out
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

    /// Does art drawn now at `opacity` show what is below it: see-through, blended or masked?
    fn composites(&self, opacity: f32) -> bool {
        opacity < 0.999 || self.mask.is_some() || self.blend != BlendMode::Normal
    }

    /// What the page's walk tells of the text of a glyph drawn now at `opacity`. Text knockout is on
    /// when nothing below the glyph shows, where it makes no difference, and in a nested reading,
    /// which the walk doesn't follow: a stroke over a filled glyph is taken there as its operator's.
    pub(super) fn glyph_text(&self, opacity: f32) -> GlyphText {
        if self.nested > 0 {
            return GlyphText { fill_stroke: true, ..GlyphText::default() };
        }
        let text = self.scan.see_through_text(self.paint_at);
        if !self.composites(opacity) {
            // A see-through glyph of its text object can replace it.
            return GlyphText { object: text.with_opaque.then_some(self.paint_at), ..GlyphText::default() };
        }
        GlyphText { knockout: text.knockout, object: text.one_object.then_some(self.paint_at), fill_stroke: text.fill_stroke && !text.stroke_only }
    }

    /// Does a glyph kept as an outline with `knockout` composite with those it overlaps? One whose
    /// text knockout can't be told doesn't, with a warning.
    fn composites_apart(&mut self, knockout: TextKnockout) -> bool {
        if knockout == TextKnockout::Mixed {
            self.warn("some see-through text has text knockout turned off in a way that can't be read: its glyphs do not show through each other");
        }
        knockout == TextKnockout::Off
    }

    /// Finish the open line of type ([`Self::end_text`]) and the outlines it was kept as before
    /// something else is drawn: a path, an image, a Type 3 glyph's art, or a change of blend mode
    /// or soft mask. Nothing is drawn between a text-showing operator's fill pass and its stroke
    /// pass, so no stroke drawn after this goes over a glyph finished before it either: the glyphs
    /// of lines finished before their stroke pass could end are forgotten ([`Self::park_text`]).
    pub(super) fn flush_text(&mut self) {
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
            let i = self.line_at(slot)?.next_filled(from, h.font, h.at, h.opacity, &h.text, h.actual)?;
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
            let i = self.line_at(slot)?.last_filled(until, h.font, h.at, h.opacity, &h.text, h.actual)?;
            Some((slot, i))
        })
    }

    /// Hold stroke `h`, over a glyph filled on the open line or a parked one, until its stroke
    /// pass ends ([`Self::settle_strokes`]). `false`: no glyph filled after those the strokes
    /// held go over is one it may go over (the strokes held are matched first, and if it may go
    /// over none then, it isn't held either: it goes over the line as it stands).
    ///
    /// The reader fills all the glyphs of a text-showing operator, then strokes the same glyphs
    /// in the same order (fill and stroke rendering, #8015). Which glyph a stroke goes over is
    /// only told once the pass has ended: a `TJ` can draw the same glyph at the same place twice
    /// (its kerning goes back), and an operator can fill and stroke a glyph where one filled
    /// before it stands, which the device can't tell from a glyph the operator filled (#8543).
    ///
    /// The first stroke after lines were finished beyond [`MAX_PARKED`] ([`Self::park_text`])
    /// that may go over a glyph of theirs may be the start of their stroke pass, which no longer
    /// finds its first glyphs: it ends the pass ([`Self::end_fills`]) and is type of its own, as
    /// are the pass's strokes after it. Any other first stroke there is matched as ever: no
    /// stroke pass is due over those lines once another stroke is drawn.
    pub(super) fn hold_stroke(&mut self, mut h: HeldStroke) -> bool {
        if self.lost.take().is_some_and(|lost| lost.may_stroke(h.font, h.at, h.opacity, &h.text, h.actual)) {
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
    /// stroke pass has ended, and stroke them. The pass strokes the glyphs filled last, in the
    /// order they were filled: each stroke goes over the last glyph it may go over that is filled
    /// before the one the stroke after it goes over. So a `TJ` that draws a glyph twice at the
    /// same place strokes each where it filled it, and a glyph filled and stroked where one
    /// filled before it stands strokes the one filled last (#8015, #8543). Glyphs of a span that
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
    /// glyph filled before those, nor skip one. The device isn't told where an operator starts:
    /// an operator before it that filled the same glyphs at the same places stays unstroked, as
    /// the first glyphs of the pass are the last such run the pass still has room for. `None`
    /// when there are none, or beyond [`MAX_REPLAY_WORK`].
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
                if !self.line_at(at.0).is_some_and(|line| line.fills_at(at.1, h.font, h.at, h.opacity, &h.text, h.actual)) {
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

    /// [`Self::settle_strokes`], each stroke matched to the last glyph it may go over (`last`),
    /// or, when too many are held ([`Self::hold_stroke`]), as the start of a pass that goes on
    /// ([`Self::replayed`]).
    fn settle(&mut self, last: bool) {
        if self.held.is_empty() {
            return;
        }
        let held = std::mem::take(&mut self.held);
        let mut places = vec![];
        if last {
            let mut before = None;
            for h in held.iter().rev() {
                let Some(p) = self.last_fill(before, h) else { break };
                places.push(p);
                before = Some(p);
            }
            places.reverse();
        } else if let Some(p) = self.replayed(&held) {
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
                && line.stroke_filled_at(index, h.stroke, h.overprint)
            {
                // Its outline goes with the line's, in case the line comes in as outlines.
                glyphs.extend(h.glyph);
            }
        }
    }

    /// Finish `line` of type, whose `glyphs` are its outlines ([`Self::keep_glyph`]), which it may
    /// be kept as ([`Self::end_text`]).
    fn end_line(&mut self, mut line: TextLine, glyphs: Vec<GlyphRun>) {
        let held = std::mem::take(&mut line.held);
        let line_file_font = line.file_font;
        let line_conflict = line.file_conflict;
        let line_type3 = line.has_type3;
        let can_outline = !glyphs.is_empty() && !line_type3;
        // Type the file names itself (ActualText) is in reading order as it stands.
        let checked = can_outline && line.mapped();
        // A line with a glyph the file's font can't keep (another glyph for the same character)
        // is kept as outlines too, so each glyph draws as the file does. That holds for a line
        // whose painted glyphs are all blank too (a space under ActualText naming a letter): its
        // outlines draw nothing, as the file does, where its type would draw the letter.
        let blank = (line.ink.is_empty() || (line.has_actual_text() && !line.has_painted_ink)) && glyphs.is_empty() && !line_type3;
        let conflict = line_conflict && (can_outline || blank);
        if let Some((mut t, opacity, mut facts)) = line.finish() {
            let as_drawn = facts.as_drawn.take();
            // The warning names why: the glyph conflict, else type that reshapes as it is set.
            let note = if conflict {
                Some(CONFLICTING_GLYPHS_NOTE)
            } else if checked && reshaped::reshapes(&t.plain_text()) && !reshaped::draws_as(&t, &facts.ink) {
                // The characters may be the text's in another order: the one the glyphs are read in.
                match as_drawn.and_then(|s| in_reading_order(&t, *s)).filter(|read| reshaped::draws_as(read, &facts.ink)) {
                    Some(read) => {
                        t = read;
                        None
                    }
                    None => Some(RESHAPED_TEXT_NOTE),
                }
            } else {
                None
            };
            if let Some(note) = note {
                self.outline_line(glyphs, note);
            } else {
                let mut n = Node::new(self.id(), NodeKind::Text(Box::new(t)));
                n.opacity = opacity;
                self.lines.insert(n.id, facts);
                self.push_node(n);
            }
        } else if can_outline && (line_conflict || line_file_font) {
            // No text of its own: in a kept font, the rest of a span whose replacement went to an
            // earlier line (#13142). Type can't draw its glyphs, so they come in as outlines.
            self.outline_line(glyphs, CONFLICTING_GLYPHS_NOTE);
        }
        // The strokes of its glyphs' outlines, right after it ([`import_lines`] makes them its stroke).
        for n in held {
            self.push_node(n);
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
    /// it when it is drawn as the last of them is, when it is of their text object, or when it
    /// strokes one of them.
    pub(super) fn outline_glyph(&mut self, g: GlyphRun) {
        if g.path.elements().is_empty() {
            return;
        }
        if self.composites_apart(g.text.knockout) {
            self.push_apart(g);
            return;
        }
        let composites = self.composites(g.opacity);
        if self.glyphs.continues(&g) || self.glyphs.same_object(&g) {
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

    /// Keep the `glyphs` of a line of type as outlines, one element of the page, and add `note` to
    /// the warnings. A line that strokes glyphs kept before it, which the reader filled in the same
    /// operator, is one element with them.
    fn outline_line(&mut self, glyphs: Vec<GlyphRun>, note: &str) {
        let mut started = false;
        for g in glyphs {
            if self.composites_apart(g.text.knockout) {
                self.push_apart(g);
                started = false;
                continue;
            }
            let composites = self.composites(g.opacity);
            if !std::mem::replace(&mut started, true) {
                let Some(at) = self.glyphs.filled(&g).filter(|_| composites) else {
                    self.start_glyphs(g, true);
                    continue;
                };
                self.glyphs.merge_from(at);
            }
            self.join_glyphs(g, composites);
        }
        self.warn(note);
    }

    /// Emit the glyph outlines `runs` as one knockout group: at each point only the last of them
    /// shows. The group takes the blend mode and soft mask they are all drawn with, and the opacity
    /// they share: in a knockout group of the file, that makes it one element ([`lift_opacity`]).
    /// Opacities that differ (those of fills and strokes set apart, or changed within a text object)
    /// stay with the paths. A path left alone, the others' lines painting nothing, needs no group.
    fn push_knockout(&mut self, runs: Vec<GlyphRun>) {
        let shared = shared_opacity(&runs);
        let nodes: Vec<Node> = runs.into_iter().filter_map(|r| self.outline_node(r)).collect();
        if nodes.len() < 2 {
            nodes.into_iter().for_each(|n| self.push_node(n));
            return;
        }
        self.objects_left = self.objects_left.saturating_sub(nodes.len());
        let mut paths = Vec::with_capacity(nodes.len());
        for mut n in nodes {
            lift_opacity(&mut n);
            if shared.is_some() {
                n.opacity = 1.0;
            }
            paths.push(Arc::new(n));
        }
        let mut g = Node::group(self.id(), paths);
        (g.knockout, g.blend, g.opacity) = (Knockout::On, self.blend, shared.unwrap_or(1.0));
        self.push_node(g);
    }

    /// A stroke of the outline of the glyph just drawn, in the glyph's own paint, while every glyph
    /// before it on the open line was stroked so too, is held with the line instead of ending it
    /// (an editor writes type on a path glyph by glyph, each followed by the stroke added to the
    /// type). `false`: it isn't one. `walked`: the path in the page's walk.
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
                let [r, g, b, a] = c.to_rgba().components();
                let paint = self.colors.solid(c, inks).map_or_else(|| Paint::solid(Color::rgb(round3(r), round3(g), round3(b))), Native::paint);
                (paint, a)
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
                    let paint = self.tiling(t, stroke).unwrap_or_else(|| {
                        self.warn("tiling patterns nested too deeply are imported as a flat grey");
                        Paint::solid(Color::rgb(0.5, 0.5, 0.5))
                    });
                    (paint, opacity_in_range(t.opacity))
                }
            },
        }
    }

    /// Read a soft mask, pattern cell or type 3 glyph (`read`) on its own: its art, in the
    /// coordinates `page` has. `None` when nested too deeply. The open type and the glyphs kept as
    /// outlines go on after it: a cell is read for the paint of each glyph drawn in its pattern.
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
        let outer_type3 = self.type3_run.take();
        let open_type = self.take_type();
        self.flush_masked();
        let saved = Saved {
            stack: std::mem::replace(&mut self.stack, vec![Frame::new(FrameKind::Root)]),
            root_groups: std::mem::take(&mut self.root_groups),
            blend: std::mem::replace(&mut self.blend, blend),
            mask: self.mask.take(),
            page: std::mem::replace(&mut self.page, page),
            type3_run: outer_type3,
            clip_pair: std::mem::take(&mut self.clip_pair),
        };
        let outer_scope = std::mem::replace(&mut self.image_scope, scope);
        self.nested += 1;
        read(self);
        let art = self.close_frames();
        self.give_back_type(open_type);
        self.nested -= 1;
        self.image_scope = outer_scope;
        (self.stack, self.root_groups, self.blend, self.mask, self.page, self.type3_run, self.clip_pair) =
            (saved.stack, saved.root_groups, saved.blend, saved.mask, saved.page, saved.type3_run, saved.clip_pair);
        Some(art)
    }

    /// What soft mask `m` does (read once per mask and placement).
    pub(super) fn soft_mask(&mut self, m: &SoftMask<'_>) -> Arc<MaskSpec> {
        let key = m.cache_key();
        if let Some((s, size)) = self.masks.get(&key)
            && size.is_none_or(|size| size == self.enlarged)
        {
            self.sized |= size.is_some();
            return s.clone();
        }
        let page = self.page;
        let mut sized_around = false;
        let saved = std::mem::replace(&mut self.white_images, m.mask_type() == MaskType::Alpha);
        let scope = (m.mask_type() == MaskType::Luminosity).then(|| crate::import_scan::ImageScope::Mask(m.id()));
        let art = self.nested(page, BlendMode::Normal, scope, |b| {
            // The lines drawn before the mask, finished or kept aside by now, are none of its art.
            sized_around = std::mem::take(&mut b.sized);
            m.interpret(b);
        });
        self.white_images = saved;
        let mut transfer = None;
        let spec = match art {
            Some(mut art) => {
                let backdrop = luminance(&crate::import_color::backdrop_color(&m.background_color()));
                let gray = gray_backdrop(m);
                // Its ink counts as painted, as in the check that adopts the profile alone.
                self.colors.icc_cmyk |= gray.is_some() && crate::import_color::paints_icc_cmyk(&m.background_color());
                if let Some(color) = gray.filter(|_| !hides_backdrop(&art, self.seen)) {
                    // Blending in the mask's art doesn't reach its backdrop.
                    if Node::children_blend(&art, &mut |n| n.blends_through()) {
                        let mut g = Node::group(self.id(), art);
                        g.isolate = true;
                        art = vec![Arc::new(g)];
                    }
                    let fill = Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(color)))], ..Default::default() };
                    art.insert(0, Arc::new(Node::path(self.id(), PathData::from_bezpath(&self.seen.to_path(0.1)), fill)));
                }
                let inverted = m.transfer_function().is_some_and(|tf| {
                    let read = Transfer::read(&mut self.transfers_left, |values| tf.apply_to(values));
                    let inverts = read.inverts();
                    transfer = Some(read);
                    inverts
                });
                let id = self.id();
                mask_spec(art, m.mask_type() == MaskType::Alpha, backdrop, inverted, page, |all| Node::group(id, all))
            }
            None => {
                self.warn("soft masks nested too deeply were left out (content drawn unmasked)");
                MaskSpec::Opacity(1.0)
            }
        };
        let spec = Arc::new(match transfer {
            Some(t) => self.transferred(t, spec),
            None => spec,
        });
        let size = self.sized.then_some(self.enlarged);
        self.sized |= sized_around;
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
        if !t.apply(&mut m, &mut self.images, &mut self.mapped_images) {
            self.warn(TRANSFER_NOTE);
        }
        let outside = t.at(if m.clip { 0.0 } else { 1.0 });
        m.clip = outside < 0.5;
        // Clip is black or white, within an 8-bit level: a gray outside the art is a rectangle.
        if (0.005..=0.995).contains(&outside) {
            let fill =
                Appearance { items: vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::gray(1.0 - outside))))], ..Default::default() };
            let area = PathData::from_bezpath(&self.view.union(self.page).to_path(0.1));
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

    /// Tiling pattern `t` as a pattern swatch's paint (the swatch made the first time).
    fn tiling(&mut self, t: &TilingPattern<'_>, stroke: bool) -> Option<Paint> {
        let key = (t.cache_key(), stroke);
        let tile = Rect::from_origin_size(t.bbox.origin(), (t.x_step.abs().max(1e-3) as f64, t.y_step.abs().max(1e-3) as f64));
        let xf = t.matrix * Affine::translate(tile.origin().to_vec2());
        let enlarged = self.enlarged;
        let shown = shown_scale(enlarged, t.matrix);
        // An uncoloured pattern draws in the current colour: read it again unless it always
        // drew the same at this size.
        let mut seen = self.pattern_keys.get(&key).into_iter().flatten().filter(|r| r.fits(shown));
        if let (Some(made), None) = (seen.next(), seen.next())
            && made.times >= PATTERN_REUSE
        {
            self.sized |= made.size.is_some();
            return Some(Paint::Pattern { pattern: made.name.clone(), xf });
        }
        // A swatch is shared with uses outside an alpha mask, and pattern paints keep their
        // colours there: its images are read as they are.
        let white = std::mem::take(&mut self.white_images);
        let mut sized_around = false;
        let scope = crate::import_scan::ImageScope::Pattern(t.cache_key());
        let seen = std::mem::replace(&mut self.seen, t.bbox);
        let art = self.nested(Rect::ZERO, BlendMode::Normal, Some(scope), |b| {
            // What was drawn before the pattern is finished by now, for its own size, or kept aside
            // until the size is its own again.
            b.enlarged = shown;
            sized_around = std::mem::take(&mut b.sized);
            // A cell whose content can't be decoded is empty.
            let _ = t.interpret(b, Affine::IDENTITY, stroke);
        });
        self.seen = seen;
        self.white_images = white;
        self.enlarged = enlarged;
        let size = self.sized.then_some(shown);
        self.sized |= sized_around;
        let art = art?;
        let sig = paints(&art);
        let readings = self.pattern_keys.entry(key).or_default();
        let name = match readings.iter_mut().find(|r| r.paints == sig && r.fits(shown)) {
            Some(made) => {
                made.times = made.times.saturating_add(1);
                made.name.clone()
            }
            None => {
                let name = self.colors.take_pattern_name(self.patterns.len() + 1);
                let mut def = PatternDef::new(&name, art);
                def.tile = tile;
                self.patterns.push(def);
                readings.push(PatternReading { paints: sig, name: name.clone(), size, times: 1 });
                name
            }
        };
        Some(Paint::Pattern { pattern: name, xf })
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
    /// a plate per ink in source order ([`crate::import_color::Colors::mixed_raster_inks`] says
    /// which images it keeps). `false` when the image's space doesn't mix a spot ink with
    /// other colorants, and, with a warning, when such an image can't be kept that way: the caller
    /// then draws its alternate appearance. A drawing context
    /// that can't keep it (overprint, blending, opacity, masks, groups) is decided apart from
    /// a plain one, so the same image drawn plainly elsewhere still keeps its plates.
    pub(super) fn draw_mixed_raster(
        &mut self,
        key: u128,
        r: &craft::pdf::interpret::RasterImage<'_>,
        transform: Affine,
        space: Option<&craft::pdf::syntax::object::Object<'_>>,
    ) -> bool {
        use crate::import_image::{mixed_ink_pixels, mixed_ink_samples, mixed_ink_space};
        use vectorcraft_doc::separated::Separated;

        let key = key ^ 0xf183_5fd4_52cf_a495_d59b_ea39_86e3_1c79;
        let mkey = key ^ 0x5_3a5c;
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
        let plain = plain && !color_override;
        let (w, h) = (r.width(), r.height());
        if plain && let Some(&(sx, sy)) = self.raster_scales.get(&key) {
            let xf = transform * Affine::scale_non_uniform(f64::from(sx), f64::from(sy));
            let mask = self.placed_alpha_mask(mkey, w, h, xf);
            self.add_image_masked(key, || None, xf, mask, None, false);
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
                return Err("mixed DeviceN images with unsupported graphics state use their alternate appearance");
            }
            let bad_samples = "mixed DeviceN images with unsupported or unreadable samples or masks use their alternate appearance";
            let pixels = mixed_ink_pixels(r, names.len()).ok_or(bad_samples)?;
            let unsupported =
                "mixed DeviceN images with unsupported ink definitions, tint transforms, or color overrides use their alternate appearance";
            let inks = self.colors.mixed_raster_inks(&space, &names).ok_or(unsupported)?;
            let img = mixed_ink_samples(r, &names, pixels).ok_or(bad_samples)?;
            if !inks.shows(&img.samples) {
                return Err(unsupported);
            }
            let crate::import_color::RasterInks { mut plates, spots, .. } = inks;
            for plate in &mut plates {
                plate.data.reserve_exact(pixels);
            }
            for px in img.samples.chunks_exact(names.len()) {
                for (plate, &v) in plates.iter_mut().zip(px) {
                    plate.data.push(v);
                }
            }
            let unread = "mixed DeviceN images whose separated image could not be stored use their alternate appearance";
            let separated = Separated::new(w, h, plates).ok_or(unread)?;
            let blob = ImageBlob::separated_tiff(&separated, None, &[]).ok_or(unread)?;
            let alpha = match img.alpha {
                Some(a) if a.data.iter().any(|&v| v != 255) => {
                    Some(ImageBlob::new("image/png", super::state::gray_png(a.data, a.width, a.height).ok_or(unread)?))
                }
                _ => None,
            };
            Ok((blob, alpha, spots, img.scale_factors))
        })();
        let (blob, alpha, spots, (sx, sy)) = match read {
            Ok(image) => image,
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
        let mask = self.placed_alpha_mask(mkey, w, h, xf);
        for (source, name, color) in spots {
            self.colors.mark_raster_ink(&source, &name, color);
        }
        self.add_image_masked(key, || Some((blob, w, h)), xf, mask, None, false);
        self.raster_scales.insert(key, (sx, sy));
        true
    }

    pub(super) fn add_image(&mut self, key: u128, make: impl FnOnce() -> Option<(ImageBlob, u32, u32)>, xf: Affine) {
        self.add_image_masked(key, make, xf, None, None, false);
    }

    /// This returns the image's alpha (its soft mask, stencil mask or color key, at its own resolution)
    /// as a grayscale image over the image's `w` × `h` pixels (`transform`). `Ok(None)` means the
    /// decoded alpha is opaque. `Err(())` means the image or mask could not be decoded or stored.
    pub(super) fn alpha_mask(
        &mut self,
        key: u128,
        r: &craft::pdf::interpret::RasterImage<'_>,
        w: u32,
        h: u32,
        transform: Affine,
    ) -> Result<Option<OpacityMask>, ()> {
        let mkey = key ^ 0x5_3a5c;
        if self.opaque.contains(&mkey) {
            return Ok(None);
        }
        if !self.image_keys.contains_key(&mkey) {
            let mut alpha = None;
            r.with_rgba(|_, a| alpha = Some(a), None);
            let alpha = alpha.ok_or_else(|| self.warn("an image could not be decoded and was skipped"))?;
            let Some(a) = alpha.filter(|a| a.data.iter().any(|v| *v < 255)) else {
                self.opaque.insert(mkey);
                return Ok(None);
            };
            let png = craft_image_codecs::Image::from_raw(
                a.width,
                a.height,
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U8,
                a.data,
            )
            .ok()
            .and_then(|raw| super::state::png(&raw))
            .ok_or_else(|| self.warn("an image could not be decoded and was skipped"))?;
            let blob = ImageBlob::new("image/png", png);
            let k = blob.content_key();
            self.images.insert(k.clone(), blob);
            self.image_keys.insert(mkey, (k, a.width, a.height));
        }
        Ok(self.placed_alpha_mask(mkey, w, h, transform))
    }

    fn placed_alpha_mask(&mut self, mkey: u128, w: u32, h: u32, transform: Affine) -> Option<OpacityMask> {
        let (k, mw, mh) = self.image_keys.get(&mkey).cloned()?;
        let xf = transform * Affine::scale_non_uniform(f64::from(w) / f64::from(mw.max(1)), f64::from(h) / f64::from(mh.max(1)));
        let art = Node::new(
            self.id(),
            NodeKind::Image(Box::new(ImageObject { key: k, width: mw, height: mh, xf, link: None, placement: Default::default(), pixels: None })),
        );
        Some(OpacityMask::new(art, true))
    }

    /// An image of key `key` (its blob made by `make` the first time), placed by `xf`, with opacity
    /// mask `mask` and the solid paint that colorizes it (`colorize`, for a grayscale image), which
    /// overprints when the interpreter says the image does ([`Self::image_overprint`]). With
    /// `opaque` the colorized image is opaque ([`vectorcraft_doc::NodeExtras::colorize_opaque`]), as
    /// an image in one ink is; without it, its white pixels are clear, as a stencil mask's are.
    pub(super) fn add_image_masked(
        &mut self,
        key: u128,
        make: impl FnOnce() -> Option<(ImageBlob, u32, u32)>,
        xf: Affine,
        mask: Option<OpacityMask>,
        colorize: Option<Paint>,
        opaque: bool,
    ) {
        let opaque = opaque && colorize.is_some();
        let overprint = colorize.as_ref().is_some_and(|p| self.image_overprint(p));
        let Some(mut n) = self.image_node(key, make, xf) else { return };
        n.extras_mut().mask = mask.map(Box::new);
        n.extras_mut().colorize = colorize.map(Box::new);
        n.extras_mut().colorize_overprint = overprint;
        n.extras_mut().colorize_opaque = opaque;
        self.push_node(n);
    }

    /// The image of key `key` (its blob made by `make` the first time), placed by `xf`. `None`,
    /// with a warning, when it can't be made.
    fn image_node(&mut self, key: u128, make: impl FnOnce() -> Option<(ImageBlob, u32, u32)>, xf: Affine) -> Option<Node> {
        let (k, w, h) = if let Some(v) = self.image_keys.get(&key).cloned() {
            v
        } else {
            let Some((blob, w, h)) = make() else {
                self.warn("an image could not be decoded and was skipped");
                return None;
            };
            // Content keys: placing this page into another document merges its images safely.
            let k = blob.content_key();
            self.images.insert(k.clone(), blob);
            self.image_keys.insert(key, (k.clone(), w, h));
            (k, w, h)
        };
        let id = self.id();
        Some(Node::new(
            id,
            NodeKind::Image(Box::new(ImageObject { key: k, width: w, height: h, xf, link: None, placement: Default::default(), pixels: None })),
        ))
    }

    /// An image mask painted with a pattern: `area`, the image's outline on the page, filled with
    /// `paint`, a gradient, gradient meshes or a pattern swatch. Its opacity mask is the image mask
    /// as one painted white comes in (`key`, `gray` and `xf` as for [`Self::add_image_masked`]), so
    /// the two show the same pixels and share the image. `gray` is black where the mask paints:
    /// one that paints all of its area needs no opacity mask, and one that paints nothing leaves
    /// no object. In a nested reading it keeps the opacity mask: in a soft mask, [`fold_stop_opacity`] takes a
    /// gradient without one to cover what it masks.
    pub(super) fn fill_stencil(
        &mut self,
        key: u128,
        (gray, w, h): (Vec<u8>, u32, u32),
        paint: &craft::pdf::interpret::Paint<'_>,
        area: &BezPath,
        xf: Affine,
    ) {
        if gray.iter().all(|v| *v == u8::MAX) {
            return;
        }
        let mask = if self.nested == 0 && gray.iter().all(|v| *v == 0) {
            None
        } else {
            let Some(mut art) = self.image_node(key, || gray_png(gray, w, h).map(|png| (ImageBlob::new("image/png", png), w, h)), xf) else {
                return;
            };
            art.extras_mut().colorize = Some(Box::new(Paint::solid(Color::WHITE)));
            Some(OpacityMask::new(art, true))
        };
        let shading = match paint {
            craft::pdf::interpret::Paint::Pattern(p) => match p.as_ref() {
                Pattern::Shading(sp) => Some(sp),
                Pattern::Tiling(_) => None,
            },
            craft::pdf::interpret::Paint::Color(_) => None,
        };
        // The walk doesn't count images: the inks are found by their color space.
        let content = if let Some(sp) = shading
            && let Some(meshes) = mesh_shading(sp, &mut self.colors, None)
        {
            // Without an opacity mask, a turned image's own outline bounds the mesh, not its box.
            self.mesh_art(meshes, area, sp.opacity, mask.is_none() && !is_rectangle(area))
        } else {
            let (paint, opacity) = self.paint(paint, false, None);
            let overprint = self.image_overprint(&paint);
            let mut fill = FillLayer::new(paint);
            (fill.opacity, fill.overprint) = (opacity, overprint);
            let look = Appearance { items: vec![AppearanceItem::Fill(fill)], ..Default::default() };
            let filled = Node::path(self.id(), PathData::from_bezpath(area), look);
            // A gradient that doesn't extend past its ends paints only between them.
            Some(match shading.and_then(|sp| extend_clip(sp, area.bounding_box())) {
                Some(band) => {
                    let clip = self.clip_node(&band, FillRule::EvenOdd);
                    clipped(clip, filled, self.id())
                }
                None => filled,
            })
        };
        if let Some(mut n) = content {
            n.extras_mut().mask = mask.map(Box::new);
            self.push_node(n);
        }
    }

    /// Mesh shadings filling `region` (document space): gradient meshes, clipped to the region
    /// when they reach past it, or always (`clip`: a stroke's outline, which a mesh can lie
    /// within the box of without filling it).
    pub(super) fn draw_meshes(&mut self, meshes: Vec<vectorcraft_doc::live::GradientMesh>, region: &BezPath, opacity: f32, clip: bool) {
        if let Some(art) = self.mesh_art(meshes, region, opacity, clip) {
            self.push_node(art);
        }
    }

    /// The object [`Self::draw_meshes`] adds; `None` without meshes.
    fn mesh_art(&mut self, meshes: Vec<vectorcraft_doc::live::GradientMesh>, region: &BezPath, opacity: f32, clip: bool) -> Option<Node> {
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

    /// The family and style of font `key` (drawing glyph `o`): the installed face of its PostScript
    /// name, else the available family its name reads as; whether it is available.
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
        if let Some(g) = glyph_run(o, m, drawn, opacity, ctm, overprint, self.glyph_text(opacity)) {
            self.text_glyphs.push(g);
        }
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
    /// `false` in a span whose ActualText is empty, as for [`Self::type_glyph`].
    pub(super) fn type_type3_glyph(
        &mut self,
        t3: &craft::pdf::interpret::font::Type3Glyph<'_>,
        m: Affine,
        ctm: Affine,
        paint: Option<&craft::pdf::interpret::Paint<'_>>,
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
        let Some(at) = Placement::of(m) else { return false };
        if !authored && (text.is_empty() || text.chars().any(|c| c.is_control())) {
            return false;
        }
        let width = t3.advance_width().filter(|w| w.is_finite());
        let advance = width.map_or(at.size * 0.5, |w| w as f64 / 1000.0 * at.size * at.h_scale / 100.0);
        let info = self.type3_font_name(font_key);
        if info.face.as_ref().is_some_and(|f| is_colour_face(f)) {
            return false;
        }
        let (paint, opacity) = match paint {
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
        if authored {
            self.actual_type3_glyph(font_key, at, look, opacity, advance, text);
            return true;
        }
        let text = visual_glyph_text(text);
        let place = |line: &mut TextLine| !line.over_fill && line.push(&look, at, opacity, advance, &text);
        self.settle_strokes();
        self.glyphs.close();
        self.flush_type3();
        if let (Some(s), Some(line)) = (&look.stroke, &mut self.text)
            && look.fill.is_none()
            && line.stroke_filled(font_key, at, opacity, &text, s.clone(), overprint)
        {
            return true;
        }
        if !self.text.as_mut().is_some_and(place) {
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
        let mut info = self.font_name(key, o);
        // A font the file doesn't carry is drawn with a stand-in: its glyphs can't tell which
        // style of the installed family it is, so the name decides.
        let embedded = self.fonts.get(&key).map_or_else(|| o.font_data().is_none_or(|d| d.embedded), |f| f.embedded);
        if let Some(face) = &info.face
            && embedded
        {
            let decided = match self.matched.get(&key) {
                Some(m) => m.clone(),
                // A glyph that can't be compared (several characters, a vertical form) or that
                // shows nothing (invisible text) decides nothing: it takes the face of its name
                // until one that can be compared does.
                None if paint.is_none() || comparable(&text, upright).is_none() => Some(face.clone()),
                None => {
                    let m = matching_face(face, &text, o, upright);
                    self.matched.insert(key, m.clone());
                    m
                }
            };
            // Invisible text shows no glyphs that could differ: it keeps the face of its name.
            let Some(f) = decided.or_else(|| paint.is_none().then(|| face.clone())) else {
                self.warn(UNMATCHED_GLYPHS_NOTE);
                return false;
            };
            info = FontInfo { family: f.family.clone(), style: f.style.clone(), face: Some(f) };
        }
        // A version of the family and style that the two alone don't resolve to: the type names it.
        // Kept per font once its face is decided (until then each glyph asks).
        let named = |f: &Option<Arc<vectorcraft_text::FontFace>>| {
            let f = f.as_ref()?;
            let db = vectorcraft_text::FontDb::global();
            let default = db.face(&f.family, &f.style).filter(|face| !embedded || !db.is_document_face(face.id()))?;
            (default.version != f.version).then(|| f.version.clone())
        };
        let version = match self.versions.get(&key) {
            Some(v) => v.clone(),
            None if self.matched.contains_key(&key) => self.versions.entry(key).or_insert_with(|| named(&info.face)).clone(),
            None => named(&info.face),
        };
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
        if authored {
            let stroke = drawn.and_then(|(_, stroke)| stroke);
            self.actual_glyph(o, m, at, look, opacity, ActualGlyph { own: text, stroke, ctm, overprint, upright });
            return true;
        }
        let advance = width.map_or(at.size * 0.5, |w| w as f64 / 1000.0 * at.size * at.h_scale / 100.0);
        // A glyph set vertically is drawn from its origin, which the file puts the position
        // vector's vx (from the font's `W2`, else half its width from `W` or `DW`) to the left of
        // the column's centre (ISO 32000-1 §9.7.4.3); vertical type centres each glyph on the
        // column. Half an em only for a full-width glyph (#722).
        let vx = upright.then(|| self.fonts.get(&key).and_then(|f| f.vertical.as_ref()).map_or(500.0, |v| v.centre(glyph)));
        let top = vx.map(|vx| m * kurbo::Point::new(vx, 880.0));
        // A horizontal line is gathered in visual order and put back in logical order as a whole:
        // a ligature's characters (lam-alef, lam-lam-heh) go in visual order too (#6072).
        // A font kept with the document shapes them in logical order.
        let logical = text.clone();
        let text = if top.is_none() { visual_glyph_text(text) } else { text };
        let place = |line: &mut TextLine| match top {
            Some(top) => line.push_upright(&look, at, opacity, Upright { top }, &text),
            None => line.push(&look, at, opacity, advance, &text),
        };
        let stroking = look.fill.is_none() && look.stroke.is_some();
        // A see-through stroke, or one over a see-through fill, goes on a line of such strokes
        // alone: [`import_lines`] makes one object of it and the line filled below it.
        let over_fill = stroking && self.fill_pass.stroke(key, at, opacity, &text);
        if look.fill.is_some() {
            self.fill_pass.fill(key, at, opacity, &text);
        }
        // A stroke over a glyph filled before it, on the open line or one the same operator's
        // kerning finished: matched once its stroke pass ends.
        if let Some(s) = &look.stroke
            && stroking
        {
            let glyph = glyph_run(o, m, drawn.clone(), opacity, ctm, overprint, self.glyph_text(opacity));
            let h = HeldStroke { font: key, at, opacity, text: text.clone(), stroke: s.clone(), overprint, glyph, actual: false, first: (0, 0) };
            if self.hold_stroke(h) {
                return true;
            }
        }
        self.settle_strokes();
        self.glyphs.close();
        // A stroke over the glyph just filled (fill and stroke rendering).
        if let (Some(s), Some(line)) = (&look.stroke, &mut self.text)
            && stroking
            && line.stroke_filled(key, at, opacity, &text, s.clone(), overprint)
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
        if !self.text.as_mut().is_some_and(|line| line.over_fill == over_fill && place(line)) {
            self.park_text(!stroking);
            let mut line = TextLine::new(at, opacity);
            line.over_fill = over_fill;
            place(&mut line);
            self.text = Some(line);
        }
        let outline = o.outline();
        // A font the file carries for a family that isn't available: the glyph goes into the font
        // kept with the document, which draws the line as the file does ([`crate::import_fonts`]).
        if let Some(font) = self.file_font(key, o, &look) {
            // A glyph set vertically has no horizontal width: its column's, twice its center.
            let advance = match vx {
                Some(vx) => 2.0 * vx,
                None => width.map_or(500.0, f64::from),
            };
            let kept = self.file_glyphs.gather_or_match(font, &logical, &outline, advance);
            if let Some(line) = &mut self.text {
                line.file_font = true;
                line.file_conflict |= !kept;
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
        }
        true
    }

    /// The font among the glyphs gathered for fonts kept with the document that glyphs of font
    /// `key` (drawn with `look`) go into: when the file carries the font's program, no installed
    /// face has its PostScript name, and its family and style aren't available as named. Decided
    /// once per font.
    pub(super) fn file_font(&mut self, key: u128, o: &craft::pdf::interpret::font::OutlineGlyph, look: &Look) -> Option<usize> {
        if let Some(f) = self.file_fonts.get(&key) {
            return *f;
        }
        // Not the interpreter's stand-in for a font the file doesn't carry.
        let carried = self.embedded_fonts && self.fonts.get(&key).is_some_and(|f| f.embedded) && o.font_data().is_none_or(|d| d.embedded);
        let font = (carried && !look.family.trim().is_empty() && {
            let db = vectorcraft_text::FontDb::global();
            let installed = self.font_names.get(&key).is_some_and(|info| info.face.is_some());
            !installed && !db.overrides_file_font(&look.family, &look.style)
        })
        .then(|| {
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
            self.file_glyphs.font(&look.family, &look.style, info)
        });
        self.file_fonts.insert(key, font);
        font
    }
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
/// turned round here so that putting the line back restores them.
fn visual_glyph_text(text: String) -> String {
    if text.chars().nth(1).is_none() {
        return text;
    }
    let Some((order, _)) = vectorcraft_text::logical_order(&text) else { return text };
    let chars: Vec<char> = text.chars().collect();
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

/// How many objects the masks in the art `art` of a mask hold, with the masks in theirs. `None`: more
/// than [`MAX_MASKS_IN_MASK`], where counting stops.
fn objects_of_masks_in(art: &Node) -> Option<usize> {
    let mut masks = 0usize;
    // Each object still to be looked at, and whether it is of a mask in `art`.
    let mut left = vec![(art, false)];
    while let Some((n, inside)) = left.pop() {
        let mask = n.extras().mask.as_deref().map(|m| &*m.art);
        let children = n.children().map_or(&[][..], Vec::as_slice);
        masks = masks.saturating_add(usize::from(mask.is_some())).saturating_add(if inside { children.len() } else { 0 });
        if masks > MAX_MASKS_IN_MASK {
            return None;
        }
        left.extend(mask.map(|m| (m, true)));
        left.extend(children.iter().map(|c| (&**c, inside)));
    }
    Some(masks)
}

/// The opacity all of `runs` are drawn at. `None`: they differ.
fn shared_opacity(runs: &[GlyphRun]) -> Option<f32> {
    runs.first().map(|r| r.opacity).filter(|o| runs.iter().all(|r| r.opacity == *o))
}

/// Moves the opacity that all the fills and strokes of `n`, or all the art in a clip group, share to
/// the object. An element of a PDF knockout group knocks out all of the area it paints, whatever its
/// constant alpha (ISO 32000-1, 11.6.4.4; the reader does not report `/AIS`). An object's opacity does
/// not lessen what it knocks out, and that of its fills, strokes and contents does. Different opacities
/// stay where they are.
fn lift_opacity(n: &mut Node) {
    fn shared(mut opacities: impl Iterator<Item = f32>) -> Option<f32> {
        let first = opacities.next().filter(|o| *o < 1.0)?;
        opacities.all(|o| o == first).then_some(first)
    }
    if let NodeKind::Group { children, clip: true } = &mut n.kind {
        let Some((_, art)) = children.split_first_mut() else { return };
        art.iter_mut().for_each(|c| lift_opacity(Arc::make_mut(c)));
        if let Some(opacity) = shared(art.iter().map(|c| c.opacity)) {
            art.iter_mut().for_each(|c| Arc::make_mut(c).opacity = 1.0);
            n.opacity *= opacity;
        }
    } else if let Some(opacity) = shared(n.appearance.items.iter().map(AppearanceItem::opacity)) {
        for item in &mut n.appearance.items {
            match item {
                AppearanceItem::Fill(f) => f.opacity = 1.0,
                AppearanceItem::Stroke(st) => st.opacity = 1.0,
            }
        }
        n.opacity *= opacity;
    }
}

/// Whether a visible fill or stroke among `children` overprints, characters' and colorized
/// images' too, directly or through children that don't isolate. In an isolated group an
/// overprinting object is drawn on the group's empty backdrop, so it covers the inks of the art
/// below the group that it does not paint; without isolation it leaves them.
fn children_overprint(children: &[Arc<Node>]) -> bool {
    children.iter().any(|c| {
        c.visible
            && (c.colorize_overprints()
                || c.appearance.items.iter().any(|i| i.visible() && i.overprint())
                || matches!(&c.kind, NodeKind::Text(t) if t.runs.iter().any(|r| r.style.overprint_fill || r.style.overprint_stroke))
                || (!c.isolate && c.children().is_some_and(|ch| children_overprint(ch))))
    })
}

#[cfg(test)]
mod tests {
    use super::super::entry::TEST_MAX_KEPT_LENGTH;
    use super::*;
    use vectorcraft_testkit::pdf::{PdfPage, pdf_with};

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
                (b.knockout_elements(vec![Arc::new(group)]).len(), b.objects_left)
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

    /// The elements of a hidden knockout group stay hidden when they take its place in another one.
    #[test]
    fn the_elements_of_a_hidden_knockout_group_stay_hidden() {
        with_builder(9, usize::MAX, |b| {
            let art = [0.5, 0.25].map(|opacity| {
                let mut n = b.outline_node(glyph(0, true, false)).unwrap();
                n.opacity = opacity;
                Arc::new(n)
            });
            let mut g = Node::group(b.id(), art.to_vec());
            (g.knockout, g.visible) = (Knockout::On, false);
            let elements = b.knockout_elements(vec![Arc::new(g)]);
            assert_eq!(elements.iter().map(|n| (n.opacity, n.visible)).collect::<Vec<_>>(), [(0.5, false), (0.25, false)]);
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
