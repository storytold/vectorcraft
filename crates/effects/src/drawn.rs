//! Whether art draws anything, for the warnings of exporters about the look they leave out.

use craft_geom::BezPath;
use vectorcraft_doc::color::Paint;
use vectorcraft_doc::coverage::gradient_has_positive_opacity;
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeKind, StrokeLayer};

use crate::stroke::without_lobe_fallback;

/// How deep symbols and pattern tiles are followed into one another, as deep as exporters write them.
const MAX_NEST: u32 = 8;
/// The objects [`art_draws`] may look at in one export. Art past them counts as drawing.
pub const MAX_LOOKED_AT: usize = 100_000;

/// The art of a stroke's brush: the pieces it draws along a path, or without a path the art they are
/// made of. `None` for a stroke that draws with its own paint: one without a brush, with a brush
/// that has no art of its own, or with one that the document lacks.
pub type BrushArt<'a> = &'a mut dyn FnMut(Option<&BezPath>, &StrokeLayer) -> Option<Vec<Node>>;

/// Does `n` draw anything in `doc`? Hidden art, guides, fills and strokes without a paint, gradients
/// with only clear stops and brushes that place no art don't, and nor do containers, symbols and
/// live objects that hold only such art. `n` itself counts as visible. Art at 0% opacity counts only
/// when `clear_counts`, for a file that holds it with its opacity. The objects looked at come off
/// `left`, which starts at [`MAX_LOOKED_AT`] and which the calls of one export share.
pub fn art_draws(doc: &Document, n: &Node, clear_counts: bool, left: &mut usize, brush_art: BrushArt<'_>) -> bool {
    without_lobe_fallback(|| Drawn::new(doc, clear_counts, left, brush_art).node(n, true))
}

/// Does `item`, a fill or stroke of `n`, draw anything in `doc`? As [`art_draws`], art at 0% opacity
/// not counted.
pub(crate) fn item_draws(doc: &Document, n: &Node, item: &AppearanceItem, brush_art: BrushArt<'_>) -> bool {
    without_lobe_fallback(|| Drawn::new(doc, false, &mut { MAX_LOOKED_AT }, brush_art).item(n, item))
}

/// The path a brush of path or compound path `n` draws along.
fn item_path(n: &Node) -> Option<BezPath> {
    match &n.kind {
        NodeKind::Path { path, .. } => Some(path.to_bezpath()),
        NodeKind::Compound { children, .. } => {
            let mut path = BezPath::new();
            children.iter().filter_map(|c| c.path_data()).for_each(|p| path.extend(p.to_bezpath()));
            Some(path)
        }
        _ => None,
    }
}

struct Drawn<'a> {
    doc: &'a Document,
    clear_counts: bool,
    brush_art: BrushArt<'a>,
    /// Symbols and pattern tiles being looked at inside one another.
    nest: u32,
    /// Objects left to look at.
    left: &'a mut usize,
    /// Inside a pattern's tile or a live object, which draws its art in other places and sizes. A
    /// brush that places no copy on a path can place one on the path moved or enlarged.
    in_copies: bool,
    /// Inside the art of a brush, whose own brushed strokes are left to its pieces.
    in_brush: bool,
}

impl<'a> Drawn<'a> {
    fn new(doc: &'a Document, clear_counts: bool, left: &'a mut usize, brush_art: BrushArt<'a>) -> Self {
        Self { doc, clear_counts, brush_art, nest: 0, left, in_copies: false, in_brush: false }
    }

    /// Take `count` objects off those left to look at; `false` when there are fewer.
    fn take(&mut self, count: usize) -> bool {
        let left = self.left.checked_sub(count);
        *self.left = left.unwrap_or(0);
        left.is_some()
    }

    fn node(&mut self, n: &Node, force: bool) -> bool {
        if n.is_ruler_guide() || n.is_template() || !(force || n.visible) || self.is_clear(n.opacity) {
            return false;
        }
        // Some raster effects paint without art.
        if !self.take(1) || crate::raster_effects_draw(self.doc, n, false, &mut |_, _| None) {
            return true;
        }
        // A group's or layer's own fills and strokes paint the shapes of its members, unpainted ones too.
        if crate::group::has_own_paint(n)
            && n.children().into_iter().flatten().any(|c| c.visible)
            && n.appearance.items.iter().any(|i| self.item(n, i))
        {
            return true;
        }
        match &n.kind {
            NodeKind::Layer { children, clip, .. } | NodeKind::Group { children, clip } => match children.split_first() {
                // A clipping path draws only its own fills and strokes.
                Some((first, rest)) if *clip => {
                    let paint = first.clip_paint();
                    [&paint.background, &paint.fill, &paint.stroke].into_iter().flatten().any(|p| self.node(p, false))
                        || rest.iter().any(|c| self.node(c, false))
                }
                _ => children.iter().any(|c| self.node(c, false)),
            },
            NodeKind::Path { guide: true, .. } | NodeKind::RulerGuide { .. } => false,
            NodeKind::Path { path, .. } => !path.is_empty() && n.appearance.items.iter().any(|i| self.item(n, i)),
            NodeKind::Compound { children, .. } => {
                children.iter().any(|c| c.path_data().is_some_and(|p| !p.is_empty())) && n.appearance.items.iter().any(|i| self.item(n, i))
            }
            NodeKind::Text(_) => crate::outline_text(n).is_some_and(|o| self.node(&o, true)),
            NodeKind::Image(_) => true,
            NodeKind::SymbolInstance { symbol, xf } => {
                let doc = self.doc;
                let Some(sym) = doc.symbols.iter().find(|s| &s.name == symbol) else { return false };
                // The instance's own art is a copy, so it is counted before it is made.
                if !self.take(sym.art.count_with_masks()) {
                    return true;
                }
                self.nested(|d| {
                    let art = vectorcraft_doc::symbol_overrides::instance_art(&sym.art, n);
                    // As placed: a brush can place a copy on a path that the instance enlarges.
                    doc.place_symbol_art_unclipped(symbol, &art, *xf).is_some_and(|placed| d.node(&placed, true))
                })
            }
            // What live objects are made of, not their art, which can be much more.
            NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Mesh(_)
            | NodeKind::Repeat(_)
            | NodeKind::PlacedDocument(_)
            | NodeKind::Intertwine { .. } => {
                let outer = std::mem::replace(&mut self.in_copies, true);
                let draws = n.children().is_none_or(|children| children.iter().any(|c| self.node(c, false)));
                self.in_copies = outer;
                draws
            }
        }
    }

    /// Does `item`, a fill or stroke of `n`, draw?
    fn item(&mut self, n: &Node, item: &AppearanceItem) -> bool {
        if !crate::paints(item) || self.is_clear(item.opacity()) {
            return false;
        }
        if let AppearanceItem::Stroke(st) = item
            && st.brush.is_some()
        {
            if self.in_brush {
                return true;
            }
            if let Some(art) = (self.brush_art)(None, st) {
                return self.brush_draws(n, st, &art);
            }
        }
        match item.paint() {
            Paint::Gradient(g) => g.gradient.stops.is_empty() || gradient_has_positive_opacity(g),
            Paint::Pattern { pattern, .. } => {
                let doc = self.doc;
                doc.pattern(pattern).is_none_or(|def| {
                    let outer = std::mem::replace(&mut self.in_copies, true);
                    let draws = self.nested(|d| def.art.iter().any(|a| d.node(a, true)));
                    self.in_copies = outer;
                    draws
                })
            }
            _ => true,
        }
    }

    /// Does the brush of `st`, a stroke of `n`, draw any of its art `art`? The pieces are made only
    /// when the art they are made of draws. On type the brush counts as placing it.
    fn brush_draws(&mut self, n: &Node, st: &StrokeLayer, art: &[Node]) -> bool {
        self.in_brush = true;
        let draws = art.iter().any(|a| self.node(a, true));
        self.in_brush = false;
        if !draws {
            return false;
        }
        let Some(pieces) = item_path(n).and_then(|path| (self.brush_art)(Some(&path), st)) else { return true };
        if pieces.is_empty() {
            return self.in_copies;
        }
        pieces.iter().any(|piece| self.node(piece, true))
    }

    /// `look` one level deeper; `false` where exporters stop following symbols and tiles.
    fn nested(&mut self, look: impl FnOnce(&mut Self) -> bool) -> bool {
        if self.nest >= MAX_NEST {
            return false;
        }
        self.nest += 1;
        let draws = look(self);
        self.nest -= 1;
        draws
    }

    fn is_clear(&self, opacity: f32) -> bool {
        !self.clear_counts && opacity <= 0.0
    }
}
