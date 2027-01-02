//! Whether an object with a blend mode is drawn as a transparency group: the mode applies to the
//! object as a whole, while PDF applies the mode of the graphics state to each painting operation.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use craft_geom::{Affine, Vec2};
use vectorcraft_doc::overprint::{DiscardWhite, is_white};
use vectorcraft_doc::placed_document::mounted_source_xf;
use vectorcraft_doc::symbol_overrides::instance_art;
use vectorcraft_doc::{ImageBlob, PlacedDocument, split_clipping_path};

use super::exporter::{address, rects_share_area};
use super::nodes::{character_overprints, opaque_paint};
use super::paint::writes_tiling;
use super::text::break_hyphen;
use super::transparency::draws_members;
use super::{
    AppearanceItem, BlendMode, Exporter, GradientKind, MAX_INLINE_DEPTH, Node, NodeKind, Paint, Rect, Shape, StrokeLayer, TextLayout, TextObject,
};

/// The most objects looked at to tell whether an object paints once. One that holds more is drawn
/// as a group.
const MAX_LOOKED_AT: usize = 1 << 16;

/// The most objects inside each other looked at, as [`MAX_LOOKED_AT`].
const MAX_DEPTH: usize = 32;

/// The group an object needs at full opacity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Whole {
    /// None: nothing in it has to be kept together or apart from the art below.
    No,
    /// A group that keeps the art below out of it, unless blending in it reaches that art.
    Isolated,
    /// A group that starts from the art below: something in it blends with or overprints that art.
    Open,
}

/// What was found of the painting operations of an object.
#[derive(Default)]
struct Parts {
    /// Something is painted.
    paints: bool,
    /// One blend mode on the graphics state would not blend the parts as one: they are several, or
    /// one has a blend mode of its own. The search ends there.
    several: bool,
    /// How many objects were looked at.
    seen: usize,
    /// How many objects are around the one looked at.
    depth: usize,
    /// How many inline graphics are around the object looked at.
    inline_depth: u32,
    /// The symbols opened by instances, by the address of their art. An instance of an open
    /// symbol draws nothing.
    open: Vec<usize>,
    /// The transform used to place enclosing symbol or inline art.
    placement: Option<Affine>,
    /// The source origin of the mounted art being drawn.
    mounted_origin: Vec2,
    /// Discard White Overprint as the document sets it, read when a white overprints.
    discard_white: Option<DiscardWhite>,
}

impl Parts {
    /// One more painting operation.
    fn paint(&mut self) {
        self.several |= self.paints;
        self.paints = true;
    }

    /// Counts `objects` as looked at. False, with several parts taken for granted, past the limit.
    fn spend(&mut self, objects: usize) -> bool {
        self.seen = self.seen.saturating_add(objects);
        self.several |= self.seen > MAX_LOOKED_AT;
        self.seen <= MAX_LOOKED_AT
    }

    /// The transform used to draw an instance or type object.
    fn placed_xf(&self, n: &Node, xf: Affine) -> Affine {
        self.placement.map_or_else(|| mounted_source_xf(n, xf, self.mounted_origin).unwrap_or(xf), |placement| placement * xf)
    }
}

/// Whether `p` is a diamond gradient that may be drawn as four linear ones ([`Exporter::diamond`]). One that is
/// drawn as pixels counts too.
pub(super) fn in_quadrants(p: &Paint) -> bool {
    matches!(p, Paint::Gradient(g) if g.gradient.kind == GradientKind::Diamond) && opaque_paint(p)
}

impl Exporter<'_> {
    /// The group that `n` needs at full opacity. `masked`: an opacity mask is opened for it, which makes
    /// it a group that does not isolate. `knockout`: its members knock each other out. A PDF 1.3 file has
    /// no transparency groups: a group or layer that isolates blending is written without one where
    /// nothing in it blends with or overprints what is below it.
    #[inline(never)]
    pub(super) fn object_group(&self, n: &Node, masked: bool, knockout: bool) -> Whole {
        if draws_members(n) {
            if self.pdf13 && n.isolate && n.blend == BlendMode::Normal && !self.mixes_below(&Node { isolate: false, ..n.clone() }) {
                return Whole::No;
            }
            return if n.isolate || n.blend != BlendMode::Normal || knockout { Whole::Isolated } else { Whole::No };
        }
        if self.isolates_paints(n) {
            return Whole::Isolated;
        }
        let grouped = n.opacity < 1.0 || (masked && !n.isolate);
        if n.blend == BlendMode::Normal || grouped || !self.holds_groups() || !self.paints_in_parts(n) {
            return Whole::No;
        }
        let mixes = || {
            let mut open = n.clone();
            (open.blend, open.visible) = (BlendMode::Normal, true);
            self.mixes_below(&open)
        };
        if !n.isolate && mixes() { Whole::Open } else { Whole::Isolated }
    }

    /// Whether one blend mode on the graphics state would blend the paints of `n`, which has no members of
    /// its own, one by one or lose the mode of one of them.
    fn paints_in_parts(&self, n: &Node) -> bool {
        // A reader can leave out a transparency group in which nothing is painted.
        if let NodeKind::SymbolInstance { symbol, xf } = &n.kind
            && !self.has_room_for(n, symbol, *xf)
        {
            return false;
        }
        let mut parts =
            Parts { open: self.open_symbols.clone(), inline_depth: self.inline_depth, mounted_origin: self.mounted_origin, ..Default::default() };
        self.object_parts(n, &mut parts);
        parts.several
    }

    /// Adds what `n` paints to `parts`, whatever its own blend mode, opacity and mask.
    fn object_parts(&self, n: &Node, parts: &mut Parts) {
        if parts.several || !parts.spend(1) {
            return;
        }
        if parts.depth > MAX_DEPTH {
            parts.several = true;
            return;
        }
        parts.depth += 1;
        self.kind_parts(n, parts);
        parts.depth -= 1;
    }

    /// [`Self::object_parts`] within the limits.
    fn kind_parts(&self, n: &Node, parts: &mut Parts) {
        match &n.kind {
            NodeKind::Path { guide: true, .. } | NodeKind::RulerGuide { .. } => {}
            NodeKind::Path { .. } | NodeKind::Compound { .. } => self.row_parts(n, parts),
            NodeKind::Text(t) => self.text_parts(n, t, parts),
            NodeKind::Image(im) if !n.is_distorted_image() => {
                parts.paint();
                // Its process image and an image for each spot ink.
                parts.several |= self.doc.image_blob(&self.doc.shown_image(n, im)).is_some_and(ImageBlob::is_psd_separated);
            }
            NodeKind::SymbolInstance { symbol, xf } => self.symbol_parts(symbol, parts.placed_xf(n, *xf), Some(n), parts),
            NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => self.clip_parts(children, parts),
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                for c in children {
                    self.member_parts(c, parts);
                    if parts.several {
                        break;
                    }
                }
            }
            NodeKind::PlacedDocument(p) => self.placed_parts(p, parts),
            // Drawn as several objects, or as patches that readers paint one by one.
            _ => parts.several = true,
        }
    }

    /// Adds what symbol `name` paints at `xf`, as `instance` changes it. An inline graphic has
    /// no instance and places the definition directly.
    #[inline(never)]
    fn symbol_parts(&self, name: &str, xf: Affine, instance: Option<&Node>, parts: &mut Parts) {
        let Some(symbol) = self.symbols.symbol(name) else { return };
        let art = address(&symbol.art);
        let opens_symbol = instance.is_some();
        if opens_symbol && parts.open.contains(&art) {
            return;
        }
        if opens_symbol {
            parts.open.push(art);
        }
        let placement = parts.placement.replace(xf);
        // A slice map can turn one paint into several clipped copies.
        let sliced = opens_symbol && self.doc.symbol_slice_map(name, xf).is_some();
        let painted_before = sliced && std::mem::take(&mut parts.paints);
        // An instance can take paints and blend modes away and add them.
        let changes = |n: &&Node| {
            !n.extras().symbol_overrides.is_empty() || n.extras().repeater_color.is_some() || vectorcraft_doc::symbol_overrides::stain(n).is_some()
        };
        match instance.filter(changes) {
            Some(n) => {
                if parts.spend(symbol.art.count()) {
                    self.held_parts(&Box::new(instance_art(&symbol.art, n)), parts);
                }
            }
            None => self.held_parts(&symbol.art, parts),
        }
        parts.several |= sliced && parts.paints;
        if painted_before {
            parts.paint();
        }
        parts.placement = placement;
        if opens_symbol {
            parts.open.pop();
        }
    }

    /// Adds what the art of placed document `p` paints to `parts`. One that isn't mounted is
    /// expanded when it is drawn, and can be several objects.
    #[inline(never)]
    fn placed_parts(&self, p: &PlacedDocument, parts: &mut Parts) {
        let Some(read) = self.doc.mounted_placement(p) else {
            parts.several = true;
            return;
        };
        // The stored count can stop the search before walking the baked art to count its masks.
        let cost = self
            .doc
            .baked_placed_count(&p.key)
            .filter(|cost| *cost > MAX_LOOKED_AT.saturating_sub(parts.seen))
            .unwrap_or_else(|| self.doc.baked_placed_art(&p.key).unwrap_or_else(|| read.shown_art()).count_with_masks());
        if parts.spend(cost)
            && let Some((art, _, origin)) = p.mounted_art(self.doc)
        {
            let placement = parts.placement.take();
            let outer_origin = std::mem::replace(&mut parts.mounted_origin, origin);
            self.member_parts(&Box::new(art), parts);
            parts.mounted_origin = outer_origin;
            parts.placement = placement;
        }
    }

    /// Adds what a clip group of `children` paints to `parts`: its clipping path's own paint too.
    #[inline(never)]
    fn clip_parts(&self, children: &[Arc<Node>], parts: &mut Parts) {
        let Some((clip, rest)) = split_clipping_path(children) else { return };
        let paint = clip.clip_paint();
        for part in [paint.background, paint.fill, paint.stroke].into_iter().flatten().map(Box::new) {
            self.held_parts(&part, parts);
            if parts.several {
                return;
            }
        }
        for c in rest {
            self.member_parts(c, parts);
            if parts.several {
                break;
            }
        }
    }

    /// [`Self::held_parts`] of a member that may be hidden.
    fn member_parts(&self, n: &Node, parts: &mut Parts) {
        if n.visible {
            self.held_parts(n, parts);
        }
    }

    /// Adds what `n`, held by the object looked at, paints to `parts`. A blend mode of its own would
    /// take the place of the object's.
    fn held_parts(&self, n: &Node, parts: &mut Parts) {
        parts.several |= n.blend != BlendMode::Normal;
        if n.opacity < 1.0 || self.held_in_group(n) {
            // A group already: one painting operation, whatever it holds.
            parts.paint();
        } else {
            self.object_parts(n, parts);
        }
    }

    /// Whether a held object is grouped by its mask or isolation.
    fn held_in_group(&self, n: &Node) -> bool {
        let mask = n.extras().mask.as_deref().filter(|m| !m.disabled);
        if let Some(m) = mask {
            // The pieces of a distorted image can share the image with its mask already in it.
            return !self.can_mask_distorted_image(n, m) || self.isolates_paints(n);
        }
        n.isolate && draws_members(n)
    }

    /// Adds the fills and strokes of `n` that paint to `parts`.
    fn row_parts(&self, n: &Node, parts: &mut Parts) {
        for item in n.appearance.items.iter().filter(|i| self.item_shows(i)) {
            match item {
                AppearanceItem::Fill(f) => {
                    parts.paint();
                    self.paint_parts(&f.paint, f.opacity, parts);
                }
                AppearanceItem::Stroke(st) => self.stroke_parts(st, parts),
            }
            // Print preparation records simulated overprint here as Darken.
            parts.several |= item.blend() != BlendMode::Normal;
        }
    }

    /// Adds stroke `st`, which paints, to `parts`.
    fn stroke_parts(&self, st: &StrokeLayer, parts: &mut Parts) {
        parts.paint();
        // Brush art, or the slices of a gradient along or across the stroke, which an opacity makes a
        // group. A line and its arrowheads are one outline, or a group ([`Self::stroke_path`]).
        let brushed = self.brushes.stroke(self.doc, st).is_some();
        parts.several |= st.opacity >= 1.0 && (st.path_gradient().is_some() || brushed);
        // A plate can apply Darken to the brush art outside the stroke's opacity group.
        parts.several |= brushed && st.overprint && st.blend == BlendMode::Normal && self.brush_plate.is_some_and(|plate| !plate.replaces_ink());
        self.paint_parts(&st.paint, st.opacity, parts);
    }

    /// Adds the pieces that an area of paint `p` at `opacity` is painted in to `parts`: a diamond gradient
    /// is four linear ones ([`Self::diamond`]; one with translucent stops is an image), and a pattern that
    /// can't be a PDF pattern is the art of its tiles or one paint. Below full opacity, the pieces
    /// form a group and a stand-in paint drops its own blend mode.
    fn paint_parts(&self, p: &Paint, opacity: f32, parts: &mut Parts) {
        if !parts.several && opacity >= 1.0 {
            parts.several = match p {
                Paint::Pattern { pattern, xf } => self.pattern_has_parts(pattern, *xf, parts),
                _ => in_quadrants(p),
            };
        }
    }

    /// Whether an opaque fill or stroke of pattern `name` at `xf` paints tile instances or uses
    /// the blend mode of its stand-in paint ([`Self::one_paint_pattern`]).
    fn pattern_has_parts(&self, name: &str, xf: Affine, parts: &mut Parts) -> bool {
        let Some(def) = self.doc.pattern(name) else { return false };
        let tiling = writes_tiling(def, xf);
        if def.nests_too_deep(xf, self.pattern_depth) || (tiling && self.may_be_one_paint(def)) {
            return !parts.spend(def.stand_in_work())
                || def
                    .stand_in_paint(self.brush_plate.is_some(), &|st| self.brushes.stroke(self.doc, st).is_some())
                    .is_some_and(|found| !found.paint.is_none() && found.blend != BlendMode::Normal);
        }
        !tiling
    }

    /// Adds what type object `n` (`t`) paints to `parts`: the type path, the fills and strokes of the
    /// object and those of its characters.
    fn text_parts(&self, n: &Node, t: &TextObject, parts: &mut Parts) {
        if let Some(shape) = n.type_path_shape() {
            self.row_parts(&shape, parts);
        }
        self.row_parts(n, parts);
        // Color glyphs and inline graphics can have a blend mode of their own, as characters that darken have.
        parts.several |= !t.ruby.is_empty() || t.runs.iter().any(|r| r.style.outlines_darken);
        for r in &t.runs {
            if run_paints(r) {
                self.character_parts(&r.style, r.style.underline || r.style.strikethrough, parts);
            }
        }
        // Only the layout tells which characters are color glyphs and where the lines are.
        if !parts.several {
            let (text, layout) = super::text_layout(self.doc, t);
            self.marker_parts(&text, &layout, parts);
            self.inline_parts(n, &text, &layout, parts);
            self.glyph_parts(&text, &layout, parts);
        }
    }

    /// Adds the fill and stroke of a run's characters or list marker.
    fn character_parts(&self, c: &vectorcraft_doc::CharStyle, barred: bool, parts: &mut Parts) {
        if self.paint_shows(&c.fill, c.fill_opacity) {
            parts.paint();
            parts.several |= barred || self.character_darkens(c.overprint_fill, &c.fill, parts);
            self.paint_parts(&c.fill, c.fill_opacity, parts);
        }
        if c.has_stroke() {
            self.stroke_parts(&c.stroke_layer(), parts);
            parts.several |= self.paint_shows(&c.stroke, c.stroke_opacity) && self.character_darkens(c.overprint_stroke, &c.stroke, parts);
        }
    }

    /// Counts list marker paints for runs whose character paints have yet to be counted.
    fn marker_parts(&self, t: &TextObject, layout: &TextLayout, parts: &mut Parts) {
        let mut checked = HashSet::new();
        for run in marker_runs(layout) {
            if let Some(r) = t.runs.get(run)
                && checked.insert(run)
                && !run_paints(r)
            {
                self.character_parts(&r.style, false, parts);
                if parts.several {
                    return;
                }
            }
        }
    }

    /// Counts color glyphs and overlapping text pieces in addition to the run paints.
    fn glyph_parts(&self, t: &TextObject, layout: &TextLayout, parts: &mut Parts) {
        // An image glyph counts with its run's fill, or paints by itself when that fill shows nothing.
        let unfilled = |run: usize| t.runs.get(run).is_none_or(|r| !self.paint_shows(&r.style.fill, r.style.fill_opacity));
        if layout.glyphs.iter().any(|g| g.image.is_some() && unfilled(g.run)) {
            parts.paint();
        }
        parts.several |= layout.glyphs.iter().any(|g| g.colour.is_some() || (g.image.is_some() && layout.glyphs.len() > 1)) || pieces_overlap(layout);
    }

    /// Whether a character paint draws with its own Darken blend mode.
    fn character_darkens(&self, overprints: bool, paint: &Paint, parts: &mut Parts) -> bool {
        self.darken_overprints
            && character_overprints(overprints, paint, self.brush_plate.is_some(), |paint| {
                is_white(paint) && parts.discard_white.get_or_insert_with(|| DiscardWhite::of(self.doc)).discards(paint)
            })
    }

    /// Counts inline graphics at the transforms used to draw their art.
    fn inline_parts(&self, n: &Node, text: &TextObject, layout: &TextLayout, parts: &mut Parts) {
        if parts.inline_depth >= MAX_INLINE_DEPTH {
            return;
        }
        parts.inline_depth += 1;
        let xf = parts.placed_xf(n, text.xf);
        for ig in &layout.inlines {
            let Some(art) = text.runs.get(ig.run).and_then(|r| r.inline.as_ref()) else { continue };
            let placement = self.doc.inline_placement(&art.symbol, xf * ig.xf);
            self.symbol_parts(&art.symbol, placement.xf, None, parts);
            if parts.several {
                break;
            }
        }
        parts.inline_depth -= 1;
    }
}

/// The run that paints each list marker of `layout` that shows: that of its paragraph's first character,
/// which can be an inline graphic.
pub(super) fn marker_runs(layout: &TextLayout) -> impl Iterator<Item = usize> {
    layout.markers.iter().filter_map(|marker| {
        let glyphs = layout.glyphs.get(marker.glyphs.clone())?;
        glyphs.iter().find(|g| !g.off_path && !g.outline.elements().is_empty()).map(|g| g.run)
    })
}

/// Whether a run has characters, tabs that can draw leaders, or decorations that can paint without a list marker.
pub(super) fn run_paints(r: &vectorcraft_doc::TextRun) -> bool {
    r.inline.is_none() && (!r.text.trim().is_empty() || r.text.contains('\t') || r.style.underline || r.style.strikethrough)
}

/// Whether the boxes of two pieces that the text of `layout` is written in overlap. The letters of a line
/// are one piece while they have the same font, size and angle. List markers and line-break hyphens
/// are written separately. Missing glyphs and inserted glyphs such as kashidas share one outline per run.
fn pieces_overlap(layout: &TextLayout) -> bool {
    let mut pieces: Vec<Rect> = vec![];
    let mut outlines: HashMap<usize, Rect> = HashMap::new();
    let mut last = None;
    for (i, g) in layout.glyphs.iter().enumerate().filter(|(_, g)| !g.off_path && !g.outline.elements().is_empty()) {
        let marker = if g.len == 0 { layout.marker_of(i).map(|m| m.glyphs.start) } else { None };
        let hyphen = marker.is_none() && break_hyphen(g).is_some();
        let ink = g.outline.bounding_box();
        if g.gid == 0 || (g.len == 0 && marker.is_none() && !hyphen) {
            outlines.entry(g.run).and_modify(|drawn| *drawn = drawn.union(ink)).or_insert(ink);
            continue;
        }
        let [a, b, c, d, ..] = g.xf.as_coeffs();
        let piece = Some((g.run, g.line, g.font_id, [a, b, c, d], marker));
        match pieces.last_mut() {
            Some(drawn) if !hyphen && last == piece => *drawn = drawn.union(ink),
            _ => pieces.push(ink),
        }
        last = if hyphen { None } else { piece };
    }
    pieces.extend(outlines.into_values());
    boxes_overlap(pieces)
}

/// Whether two of `boxes` overlap, also taken for granted after [`MAX_LOOKED_AT`] comparisons.
fn boxes_overlap(mut boxes: Vec<Rect>) -> bool {
    boxes.sort_by(|a, b| a.y0.total_cmp(&b.y0));
    let mut compared = 0;
    let mut overlap = |a: &Rect, b: &Rect| {
        compared += 1;
        compared > MAX_LOOKED_AT || rects_share_area(*a, *b)
    };
    boxes.iter().enumerate().any(|(i, a)| boxes.iter().skip(i + 1).take_while(|b| b.y0 < a.y1).any(|b| overlap(a, b)))
}

#[cfg(test)]
mod tests {
    use craft_geom::{Point, shapes};
    use vectorcraft_color::{Color, GradientPaint};
    use vectorcraft_doc::text::{Bullet, ParaList};
    use vectorcraft_doc::{
        Appearance, BrushPlate, CharStyle, Document, ImageObject, InlineArt, LinkInfo, NodeId, OpacityMask, Symbol, SymbolNineSlice, SymbolOverride,
        TextRun,
    };

    use super::*;

    fn instance(name: &str) -> Node {
        Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY })
    }

    fn square() -> Node {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look)
    }

    /// The group that a Multiply instance of the symbol "Art" needs, whose art is `art`, when the page may
    /// draw `limit` symbol objects.
    fn group_of(art: Vec<Node>, limit: u64) -> Whole {
        let mut d = Document::new(100.0, 100.0);
        let art = Node::group(NodeId(3), art.into_iter().map(Arc::new).collect());
        d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(art) });
        let set = crate::PdfSettings::default();
        let mut exporter = Exporter::new(&d, &set);
        exporter.symbol_limit = limit;
        exporter.object_group(&Node { blend: BlendMode::Multiply, ..instance("Art") }, false, false)
    }

    /// An instance inside its own symbol draws nothing, so the look for what a symbol paints ends there.
    #[test]
    fn a_symbol_that_holds_itself_paints_its_other_objects_only() {
        let limit = vectorcraft_doc::MAX_SYMBOL_NODES;
        assert_eq!(group_of(vec![instance("Art")], limit), Whole::No);
        assert_eq!(group_of(vec![square(), instance("Art")], limit), Whole::No);
        assert_eq!(group_of(vec![square(), instance("Art"), square()], limit), Whole::Isolated);
    }

    /// An instance that the page has no room for draws nothing, and a reader can leave out an empty group.
    #[test]
    fn an_instance_past_the_symbol_limit_opens_no_group() {
        // The group and its two squares.
        assert_eq!([2, 3].map(|limit| group_of(vec![square(), square()], limit)), [Whole::No, Whole::Isolated]);
    }

    #[test]
    fn a_symbol_override_changes_whether_the_instance_needs_a_group() {
        let fill = Paint::solid(Color::BLACK);
        for (stored, override_paint, expected) in
            [(Paint::None, fill.clone(), [Whole::No, Whole::Isolated]), (fill.clone(), Paint::None, [Whole::Isolated, Whole::No])]
        {
            let mut d = Document::new(100.0, 100.0);
            let mut art = square();
            art.appearance = Appearance::basic(fill.clone(), stored, 1.0).into();
            d.symbols.push(Symbol { dynamic: true, name: "Art".into(), art: Arc::new(art) });
            let set = crate::PdfSettings::default();
            let ex = Exporter::new(&d, &set);
            let mut n = Node { blend: BlendMode::Multiply, ..instance("Art") };
            let original = ex.object_group(&n, false, false);
            n.extras_mut().symbol_overrides.push(SymbolOverride { stroke: Some(override_paint), ..Default::default() });
            assert_eq!([original, ex.object_group(&n, false, false)], expected);
        }
    }

    /// A stain can make white type keep its overprint, which blends inside the instance.
    #[test]
    fn a_symbol_stain_can_keep_a_character_overprint() {
        let mut d = Document::new(100.0, 100.0);
        d.setup.discard_white_overprint = true;
        let style = CharStyle { fill: Paint::solid(Color::WHITE), overprint_fill: true, ..Default::default() };
        let t = TextObject::point(Point::new(20.0, 40.0), "A", style);
        let art = Node::new(NodeId(2), NodeKind::Text(Box::new(t)));
        d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(art) });
        let set = crate::PdfSettings::default();
        let mut ex = Exporter::new(&d, &set);
        ex.darken_overprints = true;
        let mut n = Node { blend: BlendMode::Multiply, ..instance("Art") };
        assert_eq!(ex.object_group(&n, false, false), Whole::No);
        n.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0).into();
        assert_eq!(ex.object_group(&n, false, false), Whole::Open);
    }

    #[test]
    fn a_distorted_image_with_a_pixel_mask_still_paints_in_pieces() {
        let mut d = Document::new(100.0, 100.0);
        let inks = vectorcraft_doc::cmyk::Inks::new(2, 2, [0u8, 102, 255, 0].repeat(4)).unwrap();
        d.images.insert("image".into(), ImageBlob::cmyk_tiff(&inks).unwrap());
        let mut png = vec![];
        image::GrayImage::from_pixel(2, 2, image::Luma([128])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        d.images.insert("mask".into(), ImageBlob::png(png));
        let image = |id, key: &str| {
            let im = ImageObject {
                key: key.into(),
                width: 2,
                height: 2,
                xf: Affine::scale(10.0),
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            let mut n = Node::new(NodeId(id), NodeKind::Image(Box::new(im)));
            n.set_image_corners([Point::ORIGIN, Point::new(20.0, 0.0), Point::new(16.0, 20.0), Point::new(0.0, 20.0)]).unwrap();
            assert!(n.is_distorted_image());
            n
        };
        let masked = image(4, "image").with_mask(Some(Box::new(OpacityMask::new(image(5, "mask"), true))));
        let cases = [
            ("Pixel mask", masked.clone()),
            ("Translucent", Node { opacity: 0.5, ..masked.clone() }),
            ("Separate mask", masked.with_mask(Some(Box::new(OpacityMask::new(square(), true))))),
        ];
        for (name, art) in cases {
            d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        }
        let set = crate::PdfSettings::default();
        let ex = Exporter::new(&d, &set);
        let group = |name| ex.object_group(&Node { blend: BlendMode::Multiply, ..instance(name) }, false, false);
        assert_eq!(["Pixel mask", "Translucent", "Separate mask"].map(group), [Whole::Isolated, Whole::No, Whole::No]);
    }

    #[test]
    fn a_translucent_brush_stroke_keeps_its_blend_on_a_simulated_plate() {
        use vectorcraft_brush::{ArtBrush, Brush, BrushKind, store};

        let mut d = Document::new(100.0, 100.0);
        store(&mut d, &[Brush { name: "Art".into(), kind: BrushKind::Art(ArtBrush { art: square(), ..Default::default() }) }]);
        d.brush_plate = Some(BrushPlate::new(|_| {}, None));
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        let st = look.stroke_mut().unwrap();
        st.opacity = 0.5;
        st.brush = Some("Art".into());
        let mut n = Node::path(NodeId(1), shapes::line(Point::new(10.0, 20.0), Point::new(40.0, 20.0)), look);
        n.blend = BlendMode::Multiply;
        let set = crate::PdfSettings::default();
        let mut ex = Exporter::new(&d, &set);
        assert!(ex.brushes.stroke(&d, n.appearance.stroke().unwrap()).is_some());
        assert_eq!(ex.object_group(&n, false, false), Whole::No);
        n.appearance.stroke_mut().unwrap().overprint = true;
        assert_ne!(ex.object_group(&n, false, false), Whole::No);
        ex.brush_plate = None;
        assert_eq!(ex.object_group(&n, false, false), Whole::No);
    }

    /// The stand-in for a pattern nested too deep can keep the blend mode of its tile art.
    #[test]
    fn a_nested_pattern_stand_in_keeps_its_own_blend() {
        let mut d = Document::new(100.0, 100.0);
        for (name, blend) in [("Screen", BlendMode::Screen), ("Normal", BlendMode::Normal)] {
            let mut art = square();
            art.appearance.fill_mut().unwrap().blend = blend;
            d.patterns.push(vectorcraft_doc::PatternDef::new(name, vec![Arc::new(art)]));
        }
        let set = crate::PdfSettings::default();
        let mut ex = Exporter::new(&d, &set);
        ex.pattern_depth = vectorcraft_doc::pattern::MAX_TILE_DEPTH;
        let group = |name: &str| {
            let mut n = Node { blend: BlendMode::Multiply, ..square() };
            n.appearance.fill_mut().unwrap().paint = Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY };
            ex.object_group(&n, false, false)
        };
        assert_eq!(["Screen", "Normal"].map(group), [Whole::Open, Whole::No]);
    }

    /// A pattern whose art crosses many of its tiles may be written as its stand-in, which keeps the
    /// blend mode of the art.
    #[test]
    fn a_pattern_that_may_be_one_paint_keeps_its_own_blend() {
        let mut d = Document::new(100.0, 100.0);
        for (name, side, blend) in [("Wide", 0.1, BlendMode::Screen), ("Normal", 0.1, BlendMode::Normal), ("Near", 10.0, BlendMode::Screen)] {
            let mut art = square();
            art.appearance.fill_mut().unwrap().blend = blend;
            let tile = Rect::new(0.0, 0.0, side, side);
            d.patterns.push(vectorcraft_doc::PatternDef { tile, ..vectorcraft_doc::PatternDef::new(name, vec![Arc::new(art)]) });
        }
        let set = crate::PdfSettings::default();
        let ex = Exporter::new(&d, &set);
        let group = |name: &str| {
            let mut n = Node { blend: BlendMode::Multiply, ..square() };
            n.appearance.fill_mut().unwrap().paint = Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY };
            ex.object_group(&n, false, false)
        };
        assert_eq!(["Wide", "Normal", "Near"].map(group), [Whole::Open, Whole::No, Whole::No]);
    }

    #[test]
    fn a_marker_counts_the_paints_of_a_run_of_spaces() {
        let d = Document::new(100.0, 100.0);
        let set = crate::PdfSettings::default();
        let ex = Exporter::new(&d, &set);
        let group = |text, stroke| {
            let style = CharStyle { stroke, stroke_width: 1.0, ..Default::default() };
            let mut t = TextObject::point(Point::new(20.0, 40.0), text, style);
            t.para.list = Some(ParaList::bulleted(Bullet::Dot));
            t.para.left_indent = 18.0;
            t.para.first_line_indent = -18.0;
            let (_, layout) = super::super::text_layout(&d, &t);
            assert_eq!(layout.markers.len(), 1);
            let n = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
            ex.object_group(&Node { blend: BlendMode::Multiply, ..n }, false, false)
        };
        assert_eq!(group("   ", Paint::solid(Color::BLACK)), Whole::Isolated);
        assert_eq!(group("   ", Paint::None), Whole::No);
        assert_eq!(group("A", Paint::None), Whole::No);
    }

    /// The run of an inline graphic paints the list marker of the paragraph that it starts, and nothing
    /// else, so its overprint counts only with a marker.
    #[test]
    fn an_overprinting_marker_before_an_inline_graphic_is_kept_apart() {
        let mut d = Document::new(100.0, 100.0);
        d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(square()) });
        let set = crate::PdfSettings::default();
        let mut ex = Exporter::new(&d, &set);
        ex.overprint = true;
        let groups = [false, true].map(|listed| {
            let style = CharStyle { overprint_fill: true, ..Default::default() };
            let mut t = TextObject::point(Point::new(20.0, 40.0), "", CharStyle::default());
            t.runs = vec![TextRun::inline(InlineArt::new("Art"), style)];
            t.para.list = listed.then(|| ParaList::bulleted(Bullet::Dot));
            let n = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
            ex.object_group(&Node { isolate: true, ..n }, false, false)
        });
        assert_eq!(groups, [Whole::No, Whole::Isolated]);
    }

    /// A run of spaces without decorations or a list marker has no paint to overprint.
    #[test]
    fn overprinting_spaces_without_a_marker_need_no_group() {
        let d = Document::new(100.0, 100.0);
        let set = crate::PdfSettings::default();
        let mut ex = Exporter::new(&d, &set);
        ex.overprint = true;
        let group = |text: &str| {
            let mut t = TextObject::point(Point::new(20.0, 40.0), "A", CharStyle::default());
            t.runs.push(TextRun::new(text, CharStyle { overprint_fill: true, ..Default::default() }));
            let n = Node { isolate: true, ..Node::new(NodeId(1), NodeKind::Text(Box::new(t))) };
            ex.object_group(&n, false, false)
        };
        assert_eq!(group("   "), Whole::No);
        assert_eq!(group("\t"), Whole::Isolated);
    }

    #[test]
    fn an_inline_graphic_can_draw_the_art_of_an_open_symbol() {
        let mut d = Document::new(100.0, 100.0);
        let art = Arc::new(square());
        d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: art.clone() });
        let set = crate::PdfSettings::default();
        let mut ex = Exporter::new(&d, &set);
        ex.open_symbols.push(address(&art));
        let mut t = TextObject::point(Point::new(20.0, 40.0), "A", CharStyle::default());
        t.runs.push(TextRun::inline(InlineArt::new("Art"), CharStyle::default()));
        let (_, layout) = super::super::text_layout(&d, &t);
        assert_eq!(layout.inlines.len(), 1);
        let n = Node { blend: BlendMode::Multiply, ..Node::new(NodeId(1), NodeKind::Text(Box::new(t))) };
        assert_eq!(ex.object_group(&n, false, false), Whole::Isolated);
        ex.inline_depth = MAX_INLINE_DEPTH;
        assert_eq!(ex.object_group(&n, false, false), Whole::No);
    }

    /// A gradient that crosses slice guides draws in separate clips, including inside another symbol.
    #[test]
    fn sliced_symbol_art_paints_in_parts() {
        let mut d = Document::new(100.0, 100.0);
        let mut art = square();
        art.appearance.fill_mut().unwrap().paint = Paint::Gradient(Box::new(GradientPaint::new(Default::default())));
        d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(art) });
        d.set_symbol_nine_slice("Art", Some(SymbolNineSlice::default()));
        d.symbols.push(Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(instance("Art")) });
        let xf = Affine::scale(2.0);
        assert!(d.symbol_slice_map("Art", xf).is_some());
        let set = crate::PdfSettings::default();
        let ex = Exporter::new(&d, &set);
        let group = |name: &str, xf| {
            let n = Node::new(NodeId(3), NodeKind::SymbolInstance { symbol: name.into(), xf });
            ex.object_group(&Node { blend: BlendMode::Multiply, ..n }, false, false)
        };
        assert_eq!([group("Art", Affine::IDENTITY), group("Art", xf), group("Outer", xf)], [Whole::No, Whole::Isolated, Whole::Isolated]);

        // The graphic places its root directly. Only the instance inside Outer uses the guides.
        let inline = |name: &str| {
            let mut t = TextObject::point(Point::ORIGIN, "", CharStyle::default());
            t.xf = xf;
            t.runs = vec![TextRun::inline(InlineArt::new(name), CharStyle { size: 10.0, ..Default::default() })];
            let n = Node::new(NodeId(4), NodeKind::Text(Box::new(t)));
            ex.object_group(&Node { blend: BlendMode::Multiply, ..n }, false, false)
        };
        assert_eq!(["Art", "Outer"].map(inline), [Whole::No, Whole::Isolated]);
    }

    /// A simulated overprint keeps its Darken mode inside the open group of blending type.
    #[test]
    fn simulated_character_overprints_keep_their_own_blend() {
        let mut d = Document::new(100.0, 100.0);
        d.setup.discard_white_overprint = true;
        let set = crate::PdfSettings::default();
        let mut ex = Exporter::new(&d, &set);
        ex.overprint = false;
        let group = |ex: &Exporter<'_>, color, stroke, isolate| {
            let paint = Paint::solid(color);
            let style = if stroke {
                CharStyle { fill: Paint::None, stroke: paint, stroke_width: 1.0, overprint_stroke: true, ..Default::default() }
            } else {
                CharStyle { fill: paint, overprint_fill: true, ..Default::default() }
            };
            let t = TextObject::point(Point::new(20.0, 40.0), "A", style);
            let n = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
            ex.object_group(&Node { blend: BlendMode::Screen, isolate, ..n }, false, false)
        };
        assert_eq!(group(&ex, Color::BLACK, false, false), Whole::No);
        ex.darken_overprints = true;
        for stroke in [false, true] {
            assert_eq!(group(&ex, Color::BLACK, stroke, false), Whole::Open);
            assert_eq!(group(&ex, Color::BLACK, stroke, true), Whole::Isolated);
            assert_eq!(group(&ex, Color::gray(0.0), stroke, false), Whole::No);
        }
    }

    fn placement(key: &str) -> PlacedDocument {
        PlacedDocument {
            link: LinkInfo::new(format!("{key}.vectorcraft")),
            key: key.into(),
            bounding: false,
            page_box: Default::default(),
            width: 100.0,
            height: 100.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        }
    }

    #[test]
    fn an_unmounted_placed_document_needs_a_group_to_blend() {
        let d = Document::new(100.0, 100.0);
        let set = crate::PdfSettings::default();
        let ex = Exporter::new(&d, &set);
        let p = placement("parts-unmounted");
        assert!(d.mounted_placement(&p).is_none());
        let n = Node::new(NodeId(1), NodeKind::PlacedDocument(Box::new(p)));
        assert_ne!(ex.object_group(&Node { blend: BlendMode::Multiply, ..n }, false, false), Whole::No);
    }

    /// Baked art that exceeds the search limit is counted before its members are visited.
    #[test]
    fn the_placed_art_budget_counts_the_baked_copy() {
        let p = placement("parts-baked");
        let mut d = Document::new(100.0, 100.0);
        let blob = ImageBlob::new("application/json", b"parts-baked".to_vec());
        let frame = Rect::new(0.0, 0.0, 100.0, 100.0);
        vectorcraft_doc::placed_document::prime(&p, blob.bytes.clone(), (d.clone(), square(), frame));
        d.images.insert(p.key.clone(), blob);
        let id = d.alloc_id();
        d.insert(Some(d.layers[0].id), 0, Node::new(id, NodeKind::PlacedDocument(Box::new(p.clone())))).unwrap();
        let mut d = d.with_placed_art().into_owned();
        let set = crate::PdfSettings::default();
        let count = |d: &Document| {
            let mut parts = Parts::default();
            Exporter::new(d, &set).placed_parts(&p, &mut parts);
            (parts.paints, parts.several)
        };
        assert_eq!(count(&d), (true, false));
        let hidden = Arc::new(Node { visible: false, ..square() });
        let mut children: Vec<_> = std::iter::repeat_n(hidden, MAX_LOOKED_AT).collect();
        children.push(Arc::new(square()));
        d.bake_placed_art(&p.key, Node::group(NodeId(3), children));
        assert_eq!(count(&d), (false, true));
    }

    /// A list marker, a line-break hyphen and a fallback outline can each overlap text on the same line.
    #[test]
    fn markers_and_break_hyphens_are_separate_text_pieces() {
        let d = Document::new(100.0, 100.0);
        let t = TextObject::point(Point::ORIGIN, "A-", CharStyle::default());
        let mut layout = Arc::unwrap_or_clone(super::super::text_layout(&d, &t).1);
        assert_eq!(layout.glyphs.len(), 2);
        let letter = layout.glyphs[0].clone();
        assert!(!letter.outline.elements().is_empty());
        layout.glyphs[1].outline = letter.outline;
        layout.glyphs[1].xf = letter.xf;
        assert!(!pieces_overlap(&layout));

        layout.glyphs[1].len = 0;
        assert!(break_hyphen(&layout.glyphs[1]).is_some());
        assert!(pieces_overlap(&layout));

        layout.glyphs[1].gid = letter.gid;
        assert!(break_hyphen(&layout.glyphs[1]).is_none());
        assert!(pieces_overlap(&layout));

        layout.glyphs[1].len = letter.len;
        layout.glyphs[1].gid = 0;
        assert!(pieces_overlap(&layout));
        layout.glyphs[0].gid = 0;
        assert!(!pieces_overlap(&layout));

        layout.glyphs[0].gid = letter.gid;
        layout.glyphs[1].len = 0;
        layout.glyphs[1].gid = letter.gid;
        let tab = vectorcraft_text::PositionedGlyph { outline: Default::default(), gid: 0, ..layout.glyphs[1].clone() };
        layout.glyphs.push(tab);
        layout.markers.push(vectorcraft_text::ListMarker { glyphs: 1..3, tab: 2, text: "A".into() });
        assert!(pieces_overlap(&layout));
    }

    /// Boxes side by side do not overlap, unless they are too many to compare them all.
    #[test]
    fn boxes_past_the_limit_of_comparisons_overlap() {
        let row = |count: u32| (0..count).map(|i| Rect::new(f64::from(i), 0.0, f64::from(i) + 1.0, 1.0)).collect();
        assert_eq!([10, 1000].map(|count| boxes_overlap(row(count))), [false, true]);
        assert!(boxes_overlap(vec![Rect::new(0.0, 0.0, 5.0, 1.0), Rect::new(9.0, 0.0, 10.0, 9.0), Rect::new(0.0, 0.5, 5.0, 2.0)]));
    }

    /// Objects inside each other past [`MAX_DEPTH`], or more than [`MAX_LOOKED_AT`], are taken for several.
    #[test]
    fn art_past_the_limits_of_the_look_is_a_group() {
        let nested = |depth: usize| (0..depth).fold(square(), |n, _| Node::group(NodeId(4), vec![Arc::new(n)]));
        let limit = vectorcraft_doc::MAX_SYMBOL_NODES;
        assert_eq!([4, MAX_DEPTH + 1].map(|depth| group_of(vec![nested(depth)], limit)), [Whole::No, Whole::Isolated]);
        let empty = || Node { appearance: Appearance::default().into(), ..square() };
        assert_eq!([4, MAX_LOOKED_AT + 1].map(|count| group_of(vec![empty(); count], limit)), [Whole::No, Whole::Isolated]);
    }
}
