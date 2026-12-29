//! Whether an object shows art that no 3D effect builds faces from: an image, at any depth, in the
//! art of its symbols and placed documents too.

use super::{Affine, Node, NodeKind, Rect};
use crate::depth::MAX_DRAWN_DEPTH;
use crate::{Document, PlacedDocument};

/// The most objects looked at for one object, the art of its symbols and placed documents counted at
/// each place. The 3D effects refuse art that takes more steps than this.
const MAX_OBJECTS: usize = 1 << 18;

/// What [`Node::shows_image_in`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ShownImage {
    /// Does the object show art that no 3D effect builds faces from?
    pub shows: bool,
    /// Did the search look in the art of a symbol or a placed document, which can change while the
    /// object stays the same?
    pub looked: bool,
}

/// The place of the art that is looked at.
#[derive(Clone, Copy)]
struct Place<'a> {
    /// The document that the object is in.
    host: &'a Document,
    /// The document that has the symbols of the art.
    symbols: &'a Document,
    /// The placed document whose file the art is in, where the art has the names of that file.
    file: Option<&'a PlacedDocument>,
    /// From the art to the object.
    xf: Affine,
}

#[derive(Default)]
struct Search {
    objects: usize,
    looked: bool,
}

impl Node {
    /// Is this object an image that shows, or does it hold one at any depth? A clipping path around an
    /// image is compared by its box, so an image beside the path but inside its box counts. The art of
    /// symbols and placed documents counts as `doc` shows it, so a file that shows its saved preview is
    /// an image. Art past the limits counts as one: the 3D effects refuse it too. A missing symbol and a
    /// file that is not read yet are left out, and without `doc` all symbols and placed documents are.
    pub(crate) fn shows_image_in(&self, doc: Option<&Document>) -> ShownImage {
        let mut search = Search::default();
        let place = doc.map(|d| Place { host: d, symbols: d, file: None, xf: Affine::IDENTITY });
        let shows = search.shows(self, place, None, 0);
        ShownImage { shows, looked: search.looked }
    }
}

fn has_visible_effects(n: &Node) -> bool {
    n.appearance.effects.iter().any(|e| e.visible)
}

/// The box that the clipping path of `n` shows, moved by `xf`. `None` without a clipping path, and for
/// one of type, with a symbol instance or with effects, whose region is not its own box.
fn clip_box(n: &Node, xf: Affine) -> Option<Rect> {
    use std::ops::ControlFlow::{Break, Continue};
    let path = n.clipping_path()?;
    let unknown = |n: &Node| {
        matches!(n.kind, NodeKind::Text(_) | NodeKind::SymbolInstance { .. })
            || has_visible_effects(n)
            || n.appearance.items.iter().any(|i| i.effects().iter().any(|e| e.visible))
    };
    if path.try_walk(&mut |n| if unknown(n) { Break(()) } else { Continue(()) }).is_break() {
        return None;
    }
    // An empty clipping path shows nothing.
    Some(path.geometric_bounds().map_or(Rect::ZERO, |b| xf.transform_rect_bbox(b)))
}

impl Search {
    /// Does `n` show an image? `shown` is the box that the clipping paths around `n` show together, in
    /// the coordinates of the object. `None` for `place` leaves out symbols and placed documents.
    fn shows(&mut self, n: &Node, place: Option<Place<'_>>, shown: Option<Rect>, depth: usize) -> bool {
        self.objects += 1;
        if self.objects > MAX_OBJECTS || depth > MAX_DRAWN_DEPTH {
            return true;
        }
        // Effects and perspective can move the art into the clip.
        let shown = shown.filter(|_| !has_visible_effects(n) && n.projection().is_none());
        let xf = place.map_or(Affine::IDENTITY, |place| place.xf);
        match &n.kind {
            NodeKind::Image(_) => {
                let inside = |clip: Rect| n.geometric_bounds().is_none_or(|b| xf.transform_rect_bbox(b).intersect(clip).area() > 0.0);
                n.appearance.items.iter().any(|i| i.visible()) || shown.is_none_or(inside)
            }
            NodeKind::SymbolInstance { symbol, xf } => {
                let Some(place) = place else { return false };
                self.looked = true;
                let Some(def) = place.symbols.symbol(symbol) else { return false };
                // 9-slice guides place the parts of the art apart.
                let shown = shown.filter(|_| place.symbols.symbol_nine_slice(symbol).is_none());
                def.art.visible && self.shows(&def.art, Some(Place { xf: place.xf * *xf, ..place }), shown, depth + 1)
            }
            NodeKind::PlacedDocument(p) => place.is_some_and(|place| self.file_shows(p, place, shown, depth)),
            _ => self.members_show(n, place, shown, depth),
        }
    }

    /// [`Self::shows`] of the art of `p`, a placed document at `place`.
    fn file_shows(&mut self, p: &PlacedDocument, place: Place<'_>, shown: Option<Rect>, depth: usize) -> bool {
        // Outline mode shows a crossed box in place of the art.
        if crate::placed_document::crossed() {
            return false;
        }
        self.looked = true;
        let nested = place.file.map(|outer| p.within(outer, Some(place.host)));
        let p = nested.as_ref().unwrap_or(p);
        let Some(read) = p.art_read(Some(place.host)).0 else { return false };
        if read.is_preview() {
            return true;
        }
        let Some(art_xf) = p.art_xf(read.frame) else { return false };
        let xf = place.xf * art_xf;
        // Art given in place of the file's has the names of the host's resources.
        match place.host.baked_placed_art(&p.key).or_else(|| read.replaced_art()) {
            Some(art) => art.visible && self.shows(art, Some(Place { symbols: place.host, file: None, xf, ..place }), shown, depth + 1),
            None => {
                let art = read.shown_art();
                art.visible && self.shows(art, Some(Place { symbols: &read.doc, file: Some(p), xf, ..place }), shown, depth + 1)
            }
        }
    }

    /// Does a visible member of `n` show an image? Its clipping path and compound shapes do not.
    fn members_show(&mut self, n: &Node, place: Option<Place<'_>>, shown: Option<Rect>, depth: usize) -> bool {
        let xf = place.map_or(Affine::IDENTITY, |place| place.xf);
        let index = n.clipping_path_index();
        let shown = clip_box(n, xf).map(|inner| shown.map_or(inner, |outer| inner.intersect(outer))).or(shown);
        n.editing_children()
            .iter()
            .enumerate()
            .filter(|(i, c)| c.visible && !c.is_guide() && index != Some(*i) && !c.is_compound_shape())
            .any(|(_, c)| self.shows(c, place, shown, depth + 1))
    }
}
