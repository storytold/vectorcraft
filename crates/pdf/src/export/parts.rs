//! Whether an object with a blend mode is drawn as a transparency group: the mode applies to the
//! object as a whole, while PDF applies the mode of the graphics state to each painting operation.

use std::sync::Arc;

use vectorcraft_doc::PlacedDocument;
use vectorcraft_doc::symbol_overrides::instance_art;

use super::nodes::opaque_paint;
use super::paint::writes_tiling;
use super::{AppearanceItem, BlendMode, Exporter, GradientKind, Node, NodeKind, Paint, StrokeLayer, TextObject};

/// The most objects looked at to tell whether an object paints once. One that holds more is drawn
/// as a group, and counts as one that overprints.
const MAX_LOOKED_AT: usize = 1 << 16;

/// The most objects inside each other looked at, as [`MAX_LOOKED_AT`]. A symbol can hold itself.
const MAX_DEPTH: usize = 32;

/// The group an object with a blend mode needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Whole {
    /// None: it paints once, so its blend mode can apply to that painting operation.
    No,
    /// A group that keeps the art below out of it, unless a fill or stroke blends with that art.
    Isolated,
    /// A group that starts from the art below: something in it overprints that art.
    Overprints,
    /// None: it is a symbol instance that draws nothing.
    Empty,
}

/// What the parts of an object do to the art below and to each other.
struct Parts {
    /// Something is painted.
    paints: bool,
    /// One blend mode on the graphics state would not blend the parts as one: they are several, or
    /// one has a blend mode of its own.
    several: bool,
    /// A part overprints, or may do in art that is not looked at.
    overprints: bool,
    /// An object held by a symbol instance or a live object has a blend mode of its own.
    blends_inside: bool,
    /// How many more objects may be looked at.
    left: usize,
    /// How many objects are around the one looked at.
    depth: usize,
}

impl Parts {
    /// One more painting operation.
    fn paint(&mut self) {
        self.several |= self.paints;
        self.paints = true;
    }

    /// What `look` adds, apart from what was found before. How it meets the art below counts here
    /// too, but its paints don't.
    fn inside(&mut self, look: impl FnOnce(&mut Self)) -> Self {
        let mut inner = Self { paints: false, several: self.several, overprints: false, blends_inside: false, left: self.left, depth: self.depth };
        look(&mut inner);
        self.left = inner.left;
        self.overprints |= inner.overprints;
        self.blends_inside |= inner.blends_inside;
        inner
    }
}

impl Exporter<'_> {
    /// The group that `n`, which is no group or layer, needs for its blend mode to apply to it once.
    /// Its opacity makes it a group already, and so does an opacity mask it is drawn through
    /// (`masked`), which does not isolate.
    #[inline(never)]
    pub(super) fn drawn_whole(&self, n: &Node, masked: bool) -> Whole {
        if n.blend == BlendMode::Normal || n.opacity < 1.0 || (masked && !n.isolate) {
            return Whole::No;
        }
        let mut parts = Parts { paints: false, several: false, overprints: false, blends_inside: false, left: MAX_LOOKED_AT, depth: 0 };
        self.object_parts(n, &mut parts);
        match (parts.several, self.overprint && parts.overprints && !parts.blends_inside) {
            (false, _) => Whole::No,
            (true, false) => Whole::Isolated,
            (true, true) => Whole::Overprints,
        }
    }

    /// Adds what `n` paints to `parts`, whatever its own blend mode, opacity and mask.
    fn object_parts(&self, n: &Node, parts: &mut Parts) {
        if parts.left == 0 || parts.depth > MAX_DEPTH {
            (parts.several, parts.overprints) = (true, true);
            return;
        }
        parts.left -= 1;
        parts.depth += 1;
        self.kind_parts(n, parts);
        parts.depth -= 1;
    }

    /// [`Self::object_parts`] within the limits.
    fn kind_parts(&self, n: &Node, parts: &mut Parts) {
        match &n.kind {
            NodeKind::Path { guide: true, .. } | NodeKind::RulerGuide { .. } => {}
            NodeKind::Path { .. } | NodeKind::Compound { .. } => self.row_parts(n, parts),
            NodeKind::Text(t) => {
                let text = parts.inside(|parts| self.text_parts(n, t, parts));
                if text.paints {
                    parts.paint();
                }
                parts.several |= text.several;
            }
            NodeKind::Image(_) if !n.is_distorted_image() => {
                parts.paint();
                parts.overprints |= n.colorize_overprints();
            }
            NodeKind::SymbolInstance { symbol, .. } => self.symbol_parts(symbol, Some(n), parts),
            NodeKind::Group { children, clip: true } | NodeKind::Layer { children, clip: true, .. } => self.clip_parts(children, parts),
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => {
                for c in children {
                    self.member_parts(c, parts);
                }
            }
            NodeKind::PlacedDocument(p) => self.placed_parts(p, parts),
            // Drawn as several objects, or as patches that readers paint one by one.
            _ => {
                parts.several = true;
                parts.overprints |= n.colorize_overprints();
                for c in n.children().into_iter().flatten() {
                    self.member_parts(c, parts);
                }
            }
        }
    }

    /// Adds what the art of the symbol `name` paints to `parts`, as `instance` changes it, if any.
    #[inline(never)]
    fn symbol_parts(&self, name: &str, instance: Option<&Node>, parts: &mut Parts) {
        let Some(symbol) = self.symbols.symbol(name) else { return };
        let changes = |n: &&Node| !n.extras().symbol_overrides.is_empty() || n.extras().repeater_color.is_some();
        match instance.filter(changes) {
            Some(n) => {
                // The art is copied for the instance's changes.
                parts.left = parts.left.saturating_sub(symbol.art.count());
                self.held_parts(&Box::new(instance_art(&symbol.art, n)), parts);
            }
            None => self.held_parts(&symbol.art, parts),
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
        // The art is copied to name its resources as this document does.
        if read.art.count_with_masks() > parts.left {
            (parts.several, parts.overprints) = (true, true);
            return;
        }
        if let Some((art, ..)) = p.mounted_art(self.doc) {
            self.held_parts(&Box::new(art), parts);
        }
    }

    /// Adds what a clip group of `children` paints to `parts`: its clipping path's own paint too.
    #[inline(never)]
    fn clip_parts(&self, children: &[Arc<Node>], parts: &mut Parts) {
        let Some((clip, rest)) = children.split_first() else { return };
        let paint = clip.clip_paint();
        for part in [paint.background, paint.fill, paint.stroke].into_iter().flatten().map(Box::new) {
            self.held_parts(&part, parts);
        }
        for c in rest {
            self.member_parts(c, parts);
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
        let blends = n.blend != BlendMode::Normal;
        parts.several |= blends;
        parts.blends_inside |= blends || (!n.is_container() && !n.isolate && n.blends_through_in(&self.symbols));
        let isolates = n.isolate && n.is_container() && !matches!(n.kind, NodeKind::Compound { .. });
        if isolates || n.opacity < 1.0 || n.extras().mask.as_deref().is_some_and(|m| !m.disabled) {
            // A group already: one painting operation, whatever it holds.
            parts.paint();
            // What a group that doesn't isolate holds meets the art below: that of an opacity mask
            // alone, and that of an opacity with blending inside ([`super::nodes`]'s `transparency`).
            if !isolates && (n.opacity >= 1.0 || (!n.isolate && n.blends_through_in(&self.symbols))) {
                parts.inside(|parts| self.object_parts(n, parts));
            }
            return;
        }
        self.object_parts(n, parts);
    }

    /// Adds the fills and strokes of `n` that paint to `parts`.
    fn row_parts(&self, n: &Node, parts: &mut Parts) {
        for item in &n.appearance.items {
            match item {
                AppearanceItem::Fill(f) if f.visible && !f.paint.is_none() && f.opacity > 0.0 => {
                    parts.paint();
                    self.row_paint_parts(f.opacity, parts, |ex, parts| ex.paint_parts(&f.paint, parts));
                }
                AppearanceItem::Stroke(st) if st.visible && st.opacity > 0.0 => {
                    if !self.stroke_parts(st, parts) {
                        continue;
                    }
                }
                _ => continue,
            }
            parts.several |= item.blend() != BlendMode::Normal;
            parts.overprints |= item.overprint();
        }
    }

    /// Adds stroke `st` to `parts`. False when it paints nothing.
    fn stroke_parts(&self, st: &StrokeLayer, parts: &mut Parts) -> bool {
        if st.paint.is_none() || st.width <= 0.0 {
            return false;
        }
        parts.paint();
        // Brush art, or the slices of a gradient along or across the stroke. A line and its arrowheads
        // are one outline, or a group of their own ([`Self::stroke_path`]).
        self.row_paint_parts(st.opacity, parts, |ex, parts| {
            parts.several |= st.path_gradient().is_some();
            if let Some(brush) = ex.brushes.stroke(ex.doc, st) {
                parts.several = true;
                brush.art().into_iter().for_each(|art| ex.held_parts(art, parts));
            }
            ex.paint_parts(&st.paint, parts);
        });
        true
    }

    /// Adds what `look` finds in the paint of a fill or stroke of `opacity` to `parts`. Below 100% the
    /// writer draws the pieces of the paint in a group of that opacity: one painting operation.
    fn row_paint_parts(&self, opacity: f32, parts: &mut Parts, look: impl FnOnce(&Self, &mut Parts)) {
        if opacity < 1.0 {
            parts.inside(|parts| look(self, parts));
        } else {
            look(self, parts);
        }
    }

    /// Adds what type object `n` (`t`) paints to `parts`: the type path, the fills and strokes of the
    /// object and those of its characters.
    fn text_parts(&self, n: &Node, t: &TextObject, parts: &mut Parts) {
        if let Some(shape) = n.type_path_shape() {
            self.row_parts(&shape, parts);
        }
        self.row_parts(n, parts);
        parts.several |= !t.ruby.is_empty();
        for r in t.runs.iter().filter(|r| r.inline.is_some() || !r.text.trim().is_empty()) {
            let c = &r.style;
            parts.several |= c.underline || c.strikethrough;
            if let Some(graphic) = &r.inline {
                self.symbol_parts(&graphic.symbol, None, parts);
                continue;
            }
            if !c.fill.is_none() {
                parts.paint();
                self.paint_parts(&c.fill, parts);
                parts.overprints |= c.overprint_fill;
            }
            if c.has_stroke() {
                self.stroke_parts(&c.stroke_layer(), parts);
                parts.overprints |= c.overprint_stroke;
            }
        }
        // Color glyphs are art of several layers, or an image each. Only the layout tells which
        // characters have them.
        if !parts.several {
            let (_, layout) = super::text_layout(self.doc, t);
            // An image glyph counts with its run's fill. One in a run without a fill paints by itself.
            if layout.glyphs.iter().any(|g| g.image.is_some() && t.runs.get(g.run).is_none_or(|r| r.style.fill.is_none())) {
                parts.paint();
            }
            parts.several |= layout.glyphs.iter().any(|g| g.colour.is_some() || (g.image.is_some() && layout.glyphs.len() > 1));
        }
    }

    /// Adds the pieces that an area of paint `p` is painted in to `parts`: a diamond gradient is four
    /// linear ones ([`Self::diamond`]; one with translucent stops is an image), and a pattern that
    /// can't be a PDF pattern is the art of its tiles.
    fn paint_parts(&self, p: &Paint, parts: &mut Parts) {
        match p {
            Paint::Gradient(g) => parts.several |= g.gradient.kind == GradientKind::Diamond && opaque_paint(p),
            Paint::Pattern { pattern, xf } => {
                if let Some(def) = self.doc.pattern(pattern).filter(|def| !writes_tiling(def, *xf)) {
                    parts.several = true;
                    for art in &def.art {
                        self.held_parts(art, parts);
                    }
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::Affine;
    use vectorcraft_doc::{Document, NodeId, Symbol};

    use super::*;

    /// The look for what a symbol paints ends when its art holds an instance of itself, and then
    /// assumes that it paints several times and overprints.
    #[test]
    fn a_symbol_that_holds_itself_ends_the_look_for_its_parts() {
        let instance = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Loop".into(), xf: Affine::IDENTITY });
        let mut d = Document::new(100.0, 100.0);
        d.symbols.push(Symbol { dynamic: false, name: "Loop".into(), art: Arc::new(Node::group(NodeId(2), vec![Arc::new(instance.clone())])) });
        let set = crate::PdfSettings::default();
        let mut exporter = Exporter::new(&d, &set);
        exporter.overprint = true;
        let mut blended = instance;
        blended.blend = BlendMode::Multiply;
        assert_eq!(exporter.drawn_whole(&blended, false), Whole::Overprints);
    }
}
