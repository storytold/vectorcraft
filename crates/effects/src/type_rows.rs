//! The boxes that the raster effects on type's own fills and strokes start from ([`TypeRows`]). The
//! canvas and Use Preview Bounds both measure those effects with them.

use std::borrow::Cow;
use std::cell::OnceCell;

use craft_geom::{BezPath, Rect};
use vectorcraft_doc::{Appearance, AppearanceItem, Node, NodeKind, SymbolBoxes, TextKind, TextObject};
use vectorcraft_text::FontDb;

use crate::type_reach::{laid_box, paints_beside_letters};

/// Is type `n` drawn as outlines that its geometry effects, those of its fills and strokes, a
/// perspective, a 3D effect or a Pathfinder effect make? Its fills and strokes are measured as art, with
/// their effects.
pub fn reshapes_letters(n: &Node) -> bool {
    crate::has_geometry(&n.appearance.effects)
        || n.projection().is_some()
        || crate::has_item_geometry(n)
        || crate::has_solid(n)
        || n.combines_letters()
}

/// The letters and bars that the own fills and strokes of a type object paint. The effects of a fill or
/// stroke start from them, and not from the type's frame or path or the strokes of its characters.
pub struct TypeRows<'a> {
    n: &'a Node,
    text: Cow<'a, TextObject>,
    /// The box of the glyphs, bars and lines, laid out but for point type that its art estimates too.
    /// `None` when nothing in the type draws.
    letters: Option<Rect>,
    outline: OnceCell<BezPath>,
}

impl<'a> TypeRows<'a> {
    /// The rows of type `n`, with its inline graphics as the document of `symbols` has them. `None` for
    /// any other object, and for type that its effects reshape ([`reshapes_letters`]).
    pub fn of(symbols: &SymbolBoxes, n: &'a Node) -> Option<Self> {
        let NodeKind::Text(t) = &n.kind else { return None };
        if reshapes_letters(n) {
            return None;
        }
        let mut text = symbols.document().inline_resolved(t);
        // The art of point type that is not laid out yet is measured by an estimate, so its fills and
        // strokes are too: an image of the type then has the same pixels with and without their effects.
        let estimated = matches!(text.kind, TextKind::Point) && text.cached_bounds.is_none() && !paints_beside_letters(n);
        let estimate = text.bounds().filter(|_| estimated);
        if text.ink().is_none() && text.runs.iter().any(|r| !r.text.is_empty()) {
            // Blanks have a layout box and draw nothing, so the ink is measured. Type without characters keeps
            // the box, which the effects on its fills are measured by.
            let (layout, ink) = vectorcraft_text::layout_and_ink(FontDb::global(), &text);
            let laid = text.to_mut();
            let bounds = *laid.cached_bounds.get_or_insert(layout.bounds);
            laid.cached_ink = Some((bounds, ink));
        }
        let laid = || estimate.unwrap_or_else(|| text.xf.transform_rect_bbox(laid_box(&text)));
        let letters = (text.ink() != Some(None)).then(laid);
        Some(Self { n, text, letters, outline: OnceCell::new() })
    }

    /// The box of what `item`, a fill or stroke of the type, paints without its raster effects. The
    /// outlines are made only for a stroke or a contour fill that is measured by them. A brushed
    /// stroke is measured by `art`, the box of the type's art, which holds that of the brush. `None` when
    /// nothing in the type draws.
    pub fn painted(&self, item: &AppearanceItem, art: Rect) -> Option<Rect> {
        let letters = self.letters?;
        if matches!(item, AppearanceItem::Stroke(s) if s.brush.is_some()) {
            return Some(art.union(letters));
        }
        let row = Appearance { items: vec![item.clone()], ..Default::default() };
        Some(row.stroked_bounds_by(letters, || self.outline().clone(), |s| s.bounds_on(self.outline(), letters)))
    }

    /// The outline of the letters and bars in document space, as strokes follow it.
    fn outline(&self) -> &BezPath {
        self.outline.get_or_init(|| {
            let db = FontDb::global();
            let layout = vectorcraft_text::layout(db, &self.text);
            let bars = vectorcraft_text::decorations(&layout, db, &self.text);
            let mut paths = crate::whole_type_outline(&layout, &bars, &self.n.appearance.items);
            paths.apply_affine(self.text.xf);
            paths.into_stroke()
        })
    }
}
