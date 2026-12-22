//! Where the members of a large group or layer are, so that a frame looks only at those in view
//! (#1172). To look at a member is to read its node and to find its bounds in [`Renderer::geom`]:
//! comparing its box here with the view takes a small part of that time.

use std::cell::{Cell, OnceCell};
use std::rc::Rc;

use super::nodes::{geom_key, raster_ppi_bits, wide_layer};
use super::{Arc, Frame, Node, NodeKind, Rect, Renderer, SymbolBoxes};
use crate::placed_document::enter_layer;

/// The fewest members of a group or layer that the renderer keeps boxes for ([`Members`]). A frame
/// looks at every member of a smaller one.
pub(crate) const MANY: usize = 64;

/// The box of a member that [`Renderer::skipped`] always leaves out.
const NOWHERE: Rect = Rect { x0: f64::INFINITY, y0: f64::INFINITY, x1: f64::NEG_INFINITY, y1: f64::NEG_INFINITY };

/// The box of a member that every frame looks at.
const EVERYWHERE: Rect = Rect { x0: f64::NEG_INFINITY, y0: f64::NEG_INFINITY, x1: f64::INFINITY, y1: f64::INFINITY };

/// What the renderer keeps about the members of a group or layer with at least [`MANY`], in its
/// entry in [`Renderer::geom`]. It goes with that entry, and once no frame has drawn the group or
/// layer for as long as the entries of its members stay without it.
pub(crate) struct Members {
    /// The frame that made this.
    made: u64,
    /// The last frame that drew the group or layer. The entries of its members share it
    /// ([`crate::GeomEntry::within`]).
    pub(crate) drawn: Rc<Cell<u64>>,
    /// How many shared `drawn` when the members were measured: this and the entries measured with it,
    /// in `geom` and `outline_plain`.
    shared: Cell<usize>,
    /// The box of each member, in stacking order ([`box_of`]).
    boxes: OnceCell<Vec<Rect>>,
    /// [`Node::blends_through`] of the group or layer.
    pub(crate) blends: OnceCell<bool>,
}

impl Members {
    /// Nothing is known yet about the members of a group or layer first drawn in frame `stamp`.
    pub(super) fn new(stamp: u64) -> Self {
        Self { made: stamp, drawn: Rc::new(Cell::new(stamp)), shared: Cell::new(0), boxes: OnceCell::new(), blends: OnceCell::new() }
    }

    /// The box of each member, in stacking order. Empty until they are measured.
    pub(super) fn boxes(&self) -> &[Rect] {
        self.boxes.get().map(Vec::as_slice).unwrap_or_default()
    }

    /// Whether the members are measured and their entries all share [`Self::drawn`]. An edited
    /// version of the group or layer takes over the entries of the members that both versions hold.
    /// When undo brings this version back, a whole frame measures them again, or they would go out
    /// of use. A plain patch does not ([`Renderer::boxed_members`]).
    fn measured(&self) -> bool {
        self.boxes.get().is_some() && Rc::strong_count(&self.drawn) == self.shared.get()
    }
}

/// The members of `n` when it is a group or layer with at least [`MANY`], other than a wide layer,
/// which keeps the boxes of its members another way ([`wide_layer`]).
pub(super) fn many(n: &Node) -> Option<&[Arc<Node>]> {
    match &n.kind {
        NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } if children.len() >= MANY && !wide_layer(n) => Some(children),
        _ => None,
    }
}

/// The box kept for member `c` with cull bounds `b`: in view in every frame that
/// [`Renderer::skipped`] could draw `c` in.
fn box_of(c: &Node, b: Option<Rect>) -> Rect {
    if !c.visible || c.is_ruler_guide() {
        NOWHERE
    } else if c.hidden_by_view(true, true) {
        // A template layer or a guide: the options of the frame say whether it is drawn.
        EVERYWHERE
    } else {
        // Without bounds, only an object with members is drawn.
        b.unwrap_or(if c.is_container() { EVERYWHERE } else { NOWHERE })
    }
}

impl Renderer {
    /// What is kept about the members of `n`, a group or layer being drawn. `None` when it has few or
    /// is a wide layer ([`many`]), and when nothing has measured `n` ([`Renderer::geom`]), as with art
    /// that is drawn without being measured, such as the art of a symbol.
    pub(crate) fn members_of(&mut self, n: &Node) -> Option<Rc<Members>> {
        many(n)?;
        let stamp = self.stamp;
        let e = self.geom.get_mut(&geom_key(n)).filter(|e| std::ptr::eq(Arc::as_ptr(&e.node), n))?;
        let members = e.members.get_or_insert_with(|| Rc::new(Members::new(stamp)));
        members.drawn.set(stamp);
        Some(members.clone())
    }

    /// [`Self::members_of`] with the boxes of the members. Those that were not measured with `n`
    /// (the members of a clip group) are measured by a later frame than the first that draws it:
    /// an edit in every frame makes a new `n` each time, which is not worth another pass over its
    /// members. A plain patch measures none: the measure reads members that the frame leaves out
    /// ([`crate::node_checks::left_out`]), and one of those that needs 3D art would reject a patch
    /// that draws without it. The next whole frame measures them; until then a frame looks at each.
    /// When undo brings back a version of `n` that has its boxes, a plain patch culls by them
    /// without the measure that takes the entries of its members back ([`Members::measured`]):
    /// those of the members out of view go out of use, and a later patch that measures one of them
    /// again is rejected when it needs 3D art.
    /// `None` as well when `n` was measured at another raster effects resolution than frame `f`
    /// draws at ([`crate::GeomEntry::raster_ppi`]): art that is drawn without being measured, such as
    /// the art of an opacity mask, can have been measured before, in another document.
    pub(super) fn boxed_members(&mut self, f: &Frame, n: &Node) -> Option<Rc<Members>> {
        let children = many(n)?;
        // The boxes are those of the resolution `n` was measured at, as its bounds are.
        let raster_ppi = raster_ppi_bits(f.symbols);
        self.geom.get(&geom_key(n)).filter(|e| e.raster_ppi == raster_ppi)?;
        let members = self.members_of(n)?;
        if members.made < self.stamp && !members.measured() && f.patch.is_none() {
            self.measure_members(f.symbols, children, None, &members, None);
        }
        Some(members)
    }

    /// The cull bounds of the `children` of a large group or layer together: of those that are
    /// visible and of `source`, the hidden source image of an Image Trace object. The box of each is
    /// kept in `members`. `None` when `patch` is rejected.
    pub(super) fn measure_members(
        &mut self,
        symbols: &SymbolBoxes,
        children: &[Arc<Node>],
        source: Option<&Arc<Node>>,
        members: &Members,
        patch: Option<&Frame<'_>>,
    ) -> Option<Option<Rect>> {
        let mut all: Option<Rect> = None;
        let mut boxes = Vec::with_capacity(children.len());
        for c in children {
            #[cfg(test)]
            crate::node_checks::LOOKED_AT.set(crate::node_checks::LOOKED_AT.get() + 1);
            let mut b = None;
            if c.visible || source.is_some_and(|s| Arc::ptr_eq(s, c)) {
                let _mode = enter_layer(c);
                b = self.bounds_with_patch(symbols, c, patch, Some(&members.drawn));
                all = craft_geom::union_opt(all, b);
                if patch.is_some_and(Frame::patch_rejected) {
                    return None;
                }
            }
            boxes.push(box_of(c, b));
        }
        members.boxes.get_or_init(|| boxes);
        members.shared.set(Rc::strong_count(&members.drawn));
        Some(all)
    }

    /// Whether frame `f` looks at the member of a large group or layer with box `b`. A member out of
    /// view counts as culled, even one left out by its id ([`crate::node_checks::left_out`]), which
    /// [`Self::skipped`] does not count.
    pub(super) fn looks_at(&mut self, f: &Frame, b: &Rect) -> bool {
        let in_view = f.in_view(*b);
        self.stats.culled += usize::from(!in_view && *b != NOWHERE);
        in_view
    }
}
