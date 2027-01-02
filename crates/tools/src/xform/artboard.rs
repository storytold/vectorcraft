//! Artboard tool (Shift+O).
//!
//! Click an object to create an artboard fitted to its visible bounds, unless an artboard already
//! has those bounds (then a press without modifiers is on that artboard, at any zoom, even under a
//! later artboard that overlaps it or just outside its edge: a click selects it and a drag moves
//! it, unless it is locked); drag still moves the
//! containing artboard or draws one on the pasteboard. The second click of a double-click on an
//! object does not fit another artboard, and that double-click does not open Artboard Options.
//! Double-click an empty part of an artboard to open Artboard Options. Click an empty
//! part of an artboard to make it active (dashed bounds, 8 handles and its name); Shift-click adds
//! artboards to the selection or takes them out (dashed bounds), and a drag or Delete then acts on
//! all of them (#1139). Shift-drag inside an artboard draws a new artboard there, and Shift-drag on
//! the pasteboard is a marquee: the artboards it touches leave the selection or join it. Drag inside
//! moves it (with its artwork when the `moveArt` option is on; Alt moves a copy and
//! leaves the artboard where it was; Shift held once the drag is under way keeps the move or copy
//! to the level, upright or 45° line, counted from General › Constrain Angle), drag a handle resizes it, or
//! press without modifiers anywhere along the active artboard's edge and drag, as from that side's
//! handle (another artboard under the pointer takes the press instead, unless the active one lies on
//! top of it, and a click there does what it does beside the edge)
//! (Shift proportional, Alt from centre; with the `scaleArt` option on, Scale Artwork with Artboard,
//! always proportional, and the art on it scales with it, as a move takes it), drag on the pasteboard draws a new artboard, Delete removes
//! the active one (Copy, Cut and Paste take it with its art: `artboard.copy`), the arrow keys move the
//! selected artboards by the keyboard increment (Shift ten times as far; with their artwork when
//! `moveArt` is on) and Escape returns to
//! the Selection tool (during a drag it only cancels the drag). Moving and resizing snap like drawing
//! does: to whole pixels, to the grid, or with Smart Guides to other artboards, their bleed and
//! objects (never to the dragged artboard or the art moving or scaling with it); the artboard's own bleed edges
//! snap too. A new artboard's corners snap as drawn points do ([`DrawSnap`]). A locked artboard (the
//! Artboards panel's lock column) is selected by a click, but a drag or an arrow key doesn't move it
//! or copy it, it shows no handles, and Delete leaves it.
//!
//! While one artboard is selected and nothing is being dragged, a button with a plus sits just
//! outside the middle of each of its edges where an artboard of the same size fits on that side
//! ([`vectorcraft_doc::Document::room_beside_artboard`]: within the canvas, 20 pt away, overlapping
//! no other artboard). Clicking one adds an empty artboard there (`artboard.new {beside, side}`);
//! Alt-clicking duplicates the artboard with its art there (`artboard.duplicate {index, side}`),
//! except on a locked artboard, where an Alt-click does nothing. Each is one undo step, and the new
//! artboard becomes the active one. Resting the pointer on a button shows a tooltip that says what a
//! click does there and, on an unlocked artboard, what an Alt-click does.

use craft_geom::{Affine, Point, Rect, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::{ArtboardSide, NodeId, OrientedBox};

use super::{BLUE, polygon, rect_corners};
use crate::bbox::{Handle, hit_handle, move_delta, scale_for_drag, slide_along};
use crate::guides::{DrawSnap, Leave, PIXEL_ALIGNED, PointSnap, ShownTargets, Targets};
use crate::select::{past_box, past_mark};
use crate::{Action, Cursor, Mods, Overlay, PixelOp, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

#[derive(Clone, Copy, Debug)]
enum Drag {
    /// `rect` is the artboard as it was when the drag started: during the drag the document
    /// already shows the preview, so it can't be read back from there. `copy`: the last drag
    /// event showed a copy ([`ToolContext::drag_copies`]; the step under way is a duplicate).
    Move {
        index: usize,
        /// Several artboards move together (the selected ones, `index` among them).
        many: bool,
        start: Point,
        rect: Rect,
        bounds: Rect,
        began: bool,
        copy: bool,
    },
    /// `grab` is the handle's offset from the pointer, so the handle itself follows and snaps.
    Resize {
        index: usize,
        handle: Handle,
        rect: Rect,
        grab: Vec2,
        /// The press was on the edge away from the handles.
        edge: Option<EdgePress>,
        began: bool,
    },
    Create {
        start: Point,
        cur: Point,
        /// The pointer before snapping: the size label shows beside it.
        raw: Point,
        /// A Shift-press inside an artboard (its index and the pressed point): released without
        /// being dragged, it toggles that artboard.
        toggle: Option<(usize, Point)>,
    },
    Marquee {
        start: Point,
        cur: Point,
    },
}

/// A press on the active artboard's edge away from its handles. It resizes the artboard once the
/// pointer has moved across the edge; until then it can still end as a click.
#[derive(Clone, Copy, Debug)]
struct EdgePress {
    start: Point,
    /// The artboard under the press, `None` on the pasteboard: what a click there selects.
    board: Option<usize>,
}

impl EdgePress {
    /// Has the pointer, now at `p`, moved at least `tol` across the edge that `handle` drags?
    /// Moving along the edge doesn't resize the artboard.
    fn pulled(&self, handle: Handle, p: Point, tol: f64) -> bool {
        let d = p - self.start;
        (if handle.axes().0 { d.x } else { d.y }).abs() >= tol
    }
}

pub struct ArtboardTool {
    /// Index of the active artboard.
    pub active: usize,
    /// The other selected artboards (Shift-click), in order.
    pub others: Vec<usize>,
    /// Move artwork with the artboard.
    pub move_art: bool,
    /// Scale artwork with the artboard: a resize takes the art on it along, and keeps the
    /// artboard's proportions.
    pub scale_art: bool,
    drag: Option<Drag>,
    /// The pressed object can be fitted on release; a drag, modifier or cancellation takes over.
    click_art: Option<(Point, Rect)>,
    /// Artwork whose bounds selected the pressed board, even when normal ownership differs.
    matched_art: Option<NodeId>,
    preview: Option<Rect>,
    /// Smart Guide targets, gathered when a move or resize starts.
    targets: Option<ShownTargets>,
    /// The targets for an Alt-drag copy: the original artboard and its art stay where they are.
    copy_targets: Option<ShownTargets>,
    /// Smart Guides shown while dragging.
    guides: Vec<Overlay>,
    /// Smart Guides for the corners of a new artboard.
    draw: DrawSnap,
    /// The canvas sets this on the second click of a double-click, so that release does not fit
    /// a second artboard before [`PointerKind::DoubleClick`] arrives.
    suppress_fit: bool,
    /// The canvas supplies the board under a name for the next press only.
    name_press: Option<usize>,
}

impl Default for ArtboardTool {
    fn default() -> Self {
        Self {
            active: 0,
            others: vec![],
            move_art: true,
            scale_art: false,
            drag: None,
            click_art: None,
            matched_art: None,
            preview: None,
            targets: None,
            copy_targets: None,
            guides: vec![],
            draw: DrawSnap::default(),
            suppress_fit: false,
            name_press: None,
        }
    }
}

fn rect_json(index: usize, r: Rect) -> Value {
    json!({ "index": index, "x": r.x0, "y": r.y0, "width": r.width(), "height": r.height() })
}

impl ArtboardTool {
    fn active_rect(&self, cx: &ToolContext) -> Option<Rect> {
        cx.doc.artboards.get(self.active).map(|a| a.rect)
    }

    /// The active artboard's rectangle when it can be resized: it isn't locked.
    fn resizable_rect(&self, cx: &ToolContext) -> Option<Rect> {
        cx.doc.artboards.get(self.active).filter(|a| !a.locked).map(|a| a.rect)
    }

    /// The artboards a drag from artboard `index` moves: with `many`, the selected ones that
    /// aren't locked, else `index`; none when `index` is locked.
    fn movable(&self, cx: &ToolContext, index: usize, many: bool) -> Vec<usize> {
        let unlocked = |i: &usize| cx.doc.artboards.get(*i).is_some_and(|a| !a.locked);
        if !unlocked(&index) {
            return vec![];
        }
        if many { self.selected(cx).into_iter().filter(unlocked).collect() } else { vec![index] }
    }

    /// The selected artboards that are still in the document: the active one and the others,
    /// in order.
    fn selected(&self, cx: &ToolContext) -> Vec<usize> {
        let mut all: Vec<usize> = std::iter::once(self.active).chain(self.others.iter().copied()).filter(|i| *i < cx.doc.artboards.len()).collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    /// Shift-click on artboard `i`: into the selection, active, or out of it (another becomes
    /// active).
    fn toggle(&mut self, cx: &ToolContext, i: usize) {
        let mut sel = self.selected(cx);
        if let Some(at) = sel.iter().position(|j| *j == i) {
            if sel.len() > 1 {
                sel.remove(at);
                self.active = if i == self.active { sel.first().copied().unwrap_or(0) } else { self.active };
            }
        } else {
            sel.push(i);
            self.active = i;
        }
        self.others = sel.into_iter().filter(|j| *j != self.active).collect();
    }

    /// A Shift-drag marquee `r`: the artboards it touches leave the selection when they are in
    /// it and join it otherwise, the last one joining becoming active. One artboard always stays
    /// selected.
    fn toggle_touched(&mut self, cx: &ToolContext, r: Rect) {
        let touched: Vec<usize> = cx
            .doc
            .artboards
            .iter()
            .enumerate()
            .filter(|(_, a)| r.x0 <= a.rect.x1 && a.rect.x0 <= r.x1 && r.y0 <= a.rect.y1 && a.rect.y0 <= r.y1)
            .map(|(i, _)| i)
            .collect();
        let sel = self.selected(cx);
        // Both input lists are in ascending artboard order.
        let added: Vec<usize> = touched.iter().copied().filter(|i| sel.binary_search(i).is_err()).collect();
        let kept: Vec<usize> = sel.into_iter().filter(|i| touched.binary_search(i).is_err()).chain(added.iter().copied()).collect();
        let Some(&first) = kept.first() else { return };
        self.active = match added.last() {
            Some(i) => *i,
            None if kept.contains(&self.active) => self.active,
            None => first,
        };
        self.others = kept.into_iter().filter(|j| *j != self.active).collect();
    }

    /// Gather Smart Guide targets before the first preview. A move or resize excludes the artboards in
    /// `moving` and the art they carry. An Alt-drag copy keeps the originals as targets.
    fn begin_snapping(&mut self, cx: &ToolContext, index: usize, moving: &[usize], art_moves: bool, is_move: bool) {
        self.guides.clear();
        self.targets = cx.smart_guides.then(|| {
            let mut art: Vec<_> =
                if art_moves { moving.iter().flat_map(|&i| cx.doc.art_moving_with(i, cx.move_locked_with_artboard)).collect() } else { vec![] };
            if art_moves && is_move {
                art.extend(self.matched_art.filter(|id| {
                    cx.doc
                        .ancestry(*id)
                        .is_some_and(|a| a.iter().all(|id| cx.doc.node(*id).is_some_and(|n| n.rides_with_artboard(cx.move_locked_with_artboard))))
                        && (cx.move_locked_with_artboard || !cx.doc.locked_artboards_except(index).holds_id(*id))
                }));
            }
            // Managed marks follow their recorded owner, even when another board contains or
            // matches them. Keep stationary marks as targets and exclude marks carried outside
            // the owner's bounds, using the owner's lock protection. Resizes instead scale
            // geometrically collected art, regardless of marks ownership.
            if art_moves && is_move {
                let owners = cx.doc.screen_print_marks_owners();
                art.retain(|id| {
                    let owner = cx.doc.ancestry(*id).and_then(|a| a.into_iter().find_map(|id| owners.get(&id)));
                    !owner.is_some_and(|owner| cx.doc.artboards.iter().any(|a| a.id == *owner))
                });
                for (id, owner) in owners {
                    let owner = cx.doc.artboards.iter().position(|a| a.id == owner);
                    let Some(owner) = owner else { continue };
                    if moving.contains(&owner)
                        && cx
                            .doc
                            .ancestry(id)
                            .is_some_and(|a| a.iter().all(|id| cx.doc.node(*id).is_some_and(|n| n.rides_with_artboard(cx.move_locked_with_artboard))))
                        && (cx.move_locked_with_artboard || !cx.doc.locked_artboards_except(owner).holds_id(id))
                    {
                        art.push(id);
                    }
                }
            }
            ShownTargets::new(Targets::for_artboards(cx.snap_art(), moving, &art).styled(cx).with_whole_slices(cx))
        });
        // A copy leaves every artboard, and the slices' clip box, where it is.
        self.copy_targets =
            cx.smart_guides.then(|| ShownTargets::new(Targets::for_artboards(cx.snap_art(), &[], &[]).styled(cx).with_all_slices(cx)));
    }

    /// Snap a dragged handle: to whole pixels (Snap to Pixel's While Scaling option), the grid, or
    /// Smart Guides (in that order, as when drawing). With Smart Guides the bleed edge `bleed`
    /// beyond the handle may snap instead.
    fn snap_handle(&mut self, cx: &ToolContext, p: Point, bleed: Vec2) -> Point {
        self.guides.clear();
        if cx.snaps_to_pixel(PixelOp::Scaling) {
            return Point::new(p.x.round(), p.y.round());
        }
        if cx.snap_to_grid {
            return cx.snap_grid_point(p);
        }
        let Some(t) = self.targets.as_ref().filter(|_| cx.smart_guides) else { return p };
        let t = t.of(cx);
        let offsets: &[Vec2] = if bleed == Vec2::ZERO { &[] } else { &[bleed] };
        let (q, ov) = t.snap_point_with(p, offsets, cx.snap_tol());
        self.guides = ov;
        q
    }

    /// With Smart Guides on, the guides of an artboard (or an Alt-drag `copy`) that Snap to Pixel
    /// has moved to `moved`: the lines on whole pixels that its edges, its centre or its bleed's
    /// line up with.
    fn pixel_guides(&self, cx: &ToolContext, moved: Rect, copy: bool) -> Vec<Overlay> {
        let targets = if copy { &self.copy_targets } else { &self.targets };
        let Some(t) = targets.as_ref().filter(|_| cx.smart_guides) else { return vec![] };
        let t = t.of(cx).on_pixels();
        if cx.doc.setup.has_bleed() {
            t.snap_rects(&[moved, cx.doc.setup.bleed_rect(moved)], PIXEL_ALIGNED).1
        } else {
            t.snap_rect(moved, PIXEL_ALIGNED).1
        }
    }

    /// Snap a move (or an Alt-drag `copy`) of `rect` by `d`: its top-left to whole pixels (Snap to
    /// Pixel's While Moving option) or the grid, or any of its edges and centre to Smart Guides.
    /// Returns the snapped delta.
    fn snap_move(&mut self, cx: &ToolContext, rect: Rect, d: Vec2, copy: bool) -> Vec2 {
        self.guides.clear();
        let tl = Point::new(rect.x0, rect.y0);
        if cx.snaps_to_pixel(PixelOp::Moving) {
            let d = Vec2::new((tl.x + d.x).round() - tl.x, (tl.y + d.y).round() - tl.y);
            self.guides = self.pixel_guides(cx, rect + d, copy);
            return d;
        }
        if cx.snap_to_grid {
            return cx.snap_grid_point(tl + d) - tl;
        }
        let targets = if copy { &self.copy_targets } else { &self.targets };
        let Some(t) = targets.as_ref().filter(|_| cx.smart_guides) else { return d };
        let t = t.of(cx);
        let moved = rect + d;
        let (adj, ov) = if cx.doc.setup.has_bleed() {
            t.snap_rects(&[moved, cx.doc.setup.bleed_rect(moved)], cx.snap_tol())
        } else {
            t.snap_rect(moved, cx.snap_tol())
        };
        self.guides = ov;
        d + adj
    }

    /// [`Self::snap_move`] for a move Shift keeps to its line (through the press, along `d`):
    /// every snap slides the move along that line. Whole pixels and the grid slide it by the
    /// shorter of the ways that put its top-left on a whole pixel or a gridline on either axis
    /// ([`slide_along`]). In proximity mode, grid candidates qualify by axis distance first.
    /// Smart Guides slide it until an edge or the centre lines up
    /// ([`Targets::snap_rects_along`]). A move of zero length does not snap.
    fn snap_move_along(&mut self, cx: &ToolContext, rect: Rect, d: Vec2, copy: bool) -> Vec2 {
        self.guides.clear();
        let len = d.hypot();
        if !len.is_finite() || len <= 1e-9 {
            return d;
        }
        let u = d / len;
        let tl = Point::new(rect.x0, rect.y0) + d;
        if cx.snaps_to_pixel(PixelOp::Moving) {
            let d = d + u * slide_along(Vec2::new(tl.x.round() - tl.x, tl.y.round() - tl.y), u);
            self.guides = self.pixel_guides(cx, rect + d, copy);
            return d;
        }
        if cx.snap_to_grid {
            let pull = craft_geom::snap::snap_point_to_grid(tl, cx.grid_step()) - tl;
            return d + u * cx.grid_adjustment_along(pull, u);
        }
        let targets = if copy { &self.copy_targets } else { &self.targets };
        let Some(t) = targets.as_ref().filter(|_| cx.smart_guides) else { return d };
        let t = t.of(cx);
        let moved = rect + d;
        let (adj, ov) = if cx.doc.setup.has_bleed() {
            t.snap_rects_along(&[moved, cx.doc.setup.bleed_rect(moved)], u, cx.snap_tol())
        } else {
            t.snap_rects_along(&[moved], u, cx.snap_tol())
        };
        self.guides = ov;
        d + adj
    }

    /// A press on the edge released without resizing is a click on the artboard under it, which
    /// selects just that one unless it is selected already.
    fn click_edge(&mut self) {
        if let Some(Drag::Resize { edge: Some(EdgePress { board: Some(i), .. }), began: false, .. }) = self.drag
            && i != self.active
            && !self.others.contains(&i)
        {
            self.others.clear();
            self.active = i;
        }
    }

    fn end_drag(&mut self) {
        // On the pasteboard, a press on the edge that didn't resize leaves only the active artboard
        // selected, as any other press there does, also when it is canceled.
        if let Some(Drag::Resize { edge: Some(EdgePress { board: None, .. }), began: false, .. }) = self.drag {
            self.others.clear();
        }
        self.drag = None;
        self.click_art = None;
        self.matched_art = None;
        self.preview = None;
        self.targets = None;
        self.copy_targets = None;
        self.guides.clear();
        self.draw.clear();
    }
}

/// An artboard's shortest side (as `artboard.setProps` keeps it).
const MIN_SIDE: f64 = 1.0;

/// Snap the resize `scale` of the artboard `bounds` onto the Smart Guides targets, which pull within
/// their distance in document units: its own edges, or, with none of them in line, those of its
/// bleed. Returns the scale and the guides.
fn snap_resize(
    cx: &ToolContext,
    (targets, tol): (&Targets, f64),
    bounds: &OrientedBox,
    handle: Handle,
    scale: Affine,
    proportional: bool,
    from_center: bool,
) -> (Affine, Vec<Overlay>) {
    let (snapped, guides, hit) = targets.snap_scale_edges_hit(bounds, None, handle, scale, proportional, from_center, tol);
    if !hit && cx.doc.setup.has_bleed() {
        let bleed = Some((cx.doc.setup.bleed_rect(bounds.rect), true));
        return targets.snap_scale_edges(bounds, bleed, handle, scale, proportional, from_center, tol);
    }
    (snapped, guides)
}

fn rect_params(r: Rect) -> Value {
    json!({ "x": r.x0, "y": r.y0, "width": r.width(), "height": r.height() })
}

fn create_artboard(r: Rect) -> Vec<Action> {
    vec![Action::Exec("artboard.new".into(), rect_params(r)), Action::Notify("created".into())]
}

/// How near (screen pixels) each edge of an object's bounds must be to an artboard's for a click
/// on the object to count as a click on that artboard.
const SAME_AS_ARTBOARD_PX: f64 = 1.0;

/// The object under the pointer within the isolation scope, and the finite bounds an artboard fits it
/// to ([`ToolContext::fit_bounds`]).
/// Read-only discovery includes locked art for targeting
/// existing boards; fitting uses editable art only.
fn object_art(cx: &ToolContext, p: Point, read_only: bool) -> Option<(NodeId, Rect)> {
    let hit = if read_only {
        vectorcraft_doc::hit::hit_test_visible(cx.doc, p, cx.hit_options())
    } else {
        vectorcraft_doc::hit::hit_test(cx.doc, p, cx.hit_options())
    };
    let hit = hit?;
    if cx.isolation.is_some_and(|scope| hit.leaf != scope && !hit.ancestry.contains(&scope)) {
        return None;
    }
    let id = hit.top_object(cx.isolation);
    let bounds = cx.fit_bounds.map_or_else(|| cx.doc.bounds_of(&[id], true), |fit| fit(id));
    bounds.filter(|r| [r.x0, r.y0, r.x1, r.y1].iter().all(|n| n.is_finite())).map(|r| (id, r))
}

/// What a plain press on art under `p` stands for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ArtPress {
    /// Released as a click, it fits a new artboard to these bounds.
    Fit(Rect),
    /// An artboard already has the bounds a click would fit, or the art's visual bounds without its
    /// brush art and effects (each edge within [`SAME_AS_ARTBOARD_PX`]), as an opened PDF page's art
    /// does: the press is on that artboard (the topmost such one), which a click selects and a drag
    /// moves (unless it is locked), instead of a second artboard on top of it. Handles and add
    /// buttons still take the press first.
    Board(usize, NodeId),
}

/// Target an existing board using visible art, including locked art. If none matches, retain
/// editable-only discovery for fitting or targeting art beneath a locked object.
fn art_press(cx: &ToolContext, p: Point) -> Option<ArtPress> {
    let same = cx.tol(SAME_AS_ARTBOARD_PX);
    let matches = |a: Rect, r: Rect| [(a.x0, r.x0), (a.y0, r.y0), (a.x1, r.x1), (a.y1, r.y1)].iter().all(|(u, v)| (u - v).abs() <= same);
    // An artboard the art fills also matches when brush art or an effect reaches past its edges.
    let board_for = |id: NodeId, r: Rect| {
        let filled = cx.doc.bounds_of(&[id], true);
        cx.doc.artboards.iter().rposition(|a| matches(a.rect, r) || filled.is_some_and(|f| matches(a.rect, f)))
    };
    if let Some((id, r)) = object_art(cx, p, true)
        && let Some(i) = board_for(id, r)
    {
        return Some(ArtPress::Board(i, id));
    }
    object_art(cx, p, false).and_then(|(id, r)| {
        board_for(id, r).map(|i| ArtPress::Board(i, id)).or_else(|| (r.width() >= MIN_SIDE && r.height() >= MIN_SIDE).then_some(ArtPress::Fit(r)))
    })
}

/// The side handle whose edge of `r` passes within `tol` of `p`. Inside a narrow artboard the edges
/// reach only a third of the way across, so the middle still moves it.
fn hit_edge(r: Rect, p: Point, tol: f64) -> Option<Handle> {
    let (across, down) = ((r.x0..=r.x1).contains(&p.x), (r.y0..=r.y1).contains(&p.y));
    // Each side with whether `p` is level with it, how far outside it `p` is, and the depth of `r` behind it.
    [
        (Handle::Top, across, r.y0 - p.y, r.height()),
        (Handle::Right, down, p.x - r.x1, r.width()),
        (Handle::Bottom, across, p.y - r.y1, r.height()),
        (Handle::Left, down, r.x0 - p.x, r.width()),
    ]
    .into_iter()
    .filter(|&(_, level, out, depth)| level && out <= tol && -out <= tol.min(depth / 3.0))
    .min_by(|a, b| a.2.abs().total_cmp(&b.2.abs()))
    .map(|(handle, ..)| handle)
}

/// `r` grown about `anchor` until both sides are at least [`MIN_SIDE`], by one factor, so a
/// proportional resize keeps its proportions where the command would lengthen only the short side.
fn keep_min_side(r: Rect, anchor: Point) -> Rect {
    let short = r.width().min(r.height());
    if short >= MIN_SIDE || short <= 0.0 || !short.is_finite() {
        return r;
    }
    let k = MIN_SIDE / short;
    (Affine::translate(anchor.to_vec2()) * Affine::scale(k) * Affine::translate(-anchor.to_vec2())).transform_rect_bbox(r)
}

/// `r` with each side at least [`MIN_SIDE`], as `artboard.setProps` lengthens a shorter one: from the
/// top left.
fn lengthen_short_sides(r: Rect) -> Rect {
    let end = |start: f64, end: f64| if end - start < MIN_SIDE { start + MIN_SIDE } else { end };
    Rect::new(r.x0, r.y0, end(r.x0, r.x1), end(r.y0, r.y1))
}

fn rect_contains_inclusive(r: Rect, p: Point) -> bool {
    p.x >= r.x0 && p.x <= r.x1 && p.y >= r.y0 && p.y <= r.y1
}

fn clamp_move_delta(bounds: Rect, mut d: Vec2, da: Rect, preserve_direction: bool) -> Vec2 {
    let x_inside = bounds.x0 >= da.x0 - 1e-4 && bounds.x1 <= da.x1 + 1e-4;
    let y_inside = bounds.y0 >= da.y0 - 1e-4 && bounds.y1 <= da.y1 + 1e-4;
    if preserve_direction {
        let mut t = 1.0_f64;
        if x_inside {
            if bounds.x0 + d.x < da.x0 && d.x < 0.0 {
                t = t.min((da.x0 - bounds.x0) / d.x);
            } else if bounds.x1 + d.x > da.x1 && d.x > 0.0 {
                t = t.min((da.x1 - bounds.x1) / d.x);
            }
        }
        if y_inside {
            if bounds.y0 + d.y < da.y0 && d.y < 0.0 {
                t = t.min((da.y0 - bounds.y0) / d.y);
            } else if bounds.y1 + d.y > da.y1 && d.y > 0.0 {
                t = t.min((da.y1 - bounds.y1) / d.y);
            }
        }
        return d * t.clamp(0.0, 1.0);
    }
    if x_inside {
        let min_dx = da.x0 - bounds.x0;
        let max_dx = da.x1 - bounds.x1;
        if min_dx <= max_dx {
            d.x = d.x.clamp(min_dx, max_dx);
        }
    }
    if y_inside {
        let min_dy = da.y0 - bounds.y0;
        let max_dy = da.y1 - bounds.y1;
        if min_dy <= max_dy {
            d.y = d.y.clamp(min_dy, max_dy);
        }
    }
    d
}

/// Clamp `cur` to `da` along the segment from `start` to `cur` so diagonal snapping keeps its
/// angle instead of collapsing onto an edge.
fn clamp_point_from(start: Point, cur: Point, da: Rect) -> Point {
    let mut t = 1.0_f64;
    let dx = cur.x - start.x;
    let dy = cur.y - start.y;
    if cur.x < da.x0 && dx < 0.0 {
        t = t.min((da.x0 - start.x) / dx);
    } else if cur.x > da.x1 && dx > 0.0 {
        t = t.min((da.x1 - start.x) / dx);
    }
    if cur.y < da.y0 && dy < 0.0 {
        t = t.min((da.y0 - start.y) / dy);
    } else if cur.y > da.y1 && dy > 0.0 {
        t = t.min((da.y1 - start.y) / dy);
    }
    let t = t.clamp(0.0, 1.0);
    Point::new((start.x + dx * t).clamp(da.x0, da.x1), (start.y + dy * t).clamp(da.y0, da.y1))
}

/// Clamp a resized artboard rectangle `nr` to the drawing area `da` about the fixed anchor without
/// moving the fixed edge or collapsing outside/straddling artboards to zero width or height.
fn clamp_resize_to_drawing_area(rect: Rect, mut nr: Rect, handle: Handle, from_center: bool, proportional: bool, da: Rect) -> Rect {
    let anchor = if from_center { rect.center() } else { handle.opposite().pos(rect) };
    let (ax, ay) = handle.axes();
    let check_x = ax || proportional;
    let check_y = ay || proportional;

    let mut max_sx = 1.0_f64;
    if check_x {
        if nr.x0 < da.x0 && anchor.x > da.x0 && (rect.x0 >= da.x0 || nr.x0 < rect.x0) {
            max_sx = max_sx.min((anchor.x - da.x0) / (anchor.x - nr.x0));
        }
        if nr.x1 > da.x1 && anchor.x < da.x1 && (rect.x1 <= da.x1 || nr.x1 > rect.x1) {
            max_sx = max_sx.min((da.x1 - anchor.x) / (nr.x1 - anchor.x));
        }
    }
    let mut max_sy = 1.0_f64;
    if check_y {
        if nr.y0 < da.y0 && anchor.y > da.y0 && (rect.y0 >= da.y0 || nr.y0 < rect.y0) {
            max_sy = max_sy.min((anchor.y - da.y0) / (anchor.y - nr.y0));
        }
        if nr.y1 > da.y1 && anchor.y < da.y1 && (rect.y1 <= da.y1 || nr.y1 > rect.y1) {
            max_sy = max_sy.min((da.y1 - anchor.y) / (nr.y1 - anchor.y));
        }
    }

    if proportional {
        let min_side = nr.width().min(nr.height());
        let min_k = if min_side > 0.0 { (MIN_SIDE / min_side).min(1.0) } else { 1.0 };
        let k = max_sx.min(max_sy).max(min_k).min(1.0);
        if k < 1.0 {
            nr = (Affine::translate(anchor.to_vec2()) * Affine::scale(k) * Affine::translate(-anchor.to_vec2())).transform_rect_bbox(nr);
        }
    } else {
        if max_sx < 1.0 {
            let min_sx = if nr.width() > 0.0 { (MIN_SIDE / nr.width()).min(1.0) } else { 1.0 };
            let sx = max_sx.max(min_sx).min(1.0);
            nr = (Affine::translate(anchor.to_vec2()) * Affine::scale_non_uniform(sx, 1.0) * Affine::translate(-anchor.to_vec2()))
                .transform_rect_bbox(nr);
        }
        if max_sy < 1.0 {
            let min_sy = if nr.height() > 0.0 { (MIN_SIDE / nr.height()).min(1.0) } else { 1.0 };
            let sy = max_sy.max(min_sy).min(1.0);
            nr = (Affine::translate(anchor.to_vec2()) * Affine::scale_non_uniform(1.0, sy) * Affine::translate(-anchor.to_vec2()))
                .transform_rect_bbox(nr);
        }
    }
    nr
}

/// Where the bleed edge lies beyond a handle, along the axes the handle moves.
fn bleed_offset(cx: &ToolContext, rect: Rect, handle: Handle) -> Vec2 {
    let d = handle.pos(cx.doc.setup.bleed_rect(rect)) - handle.pos(rect);
    let (ax, ay) = handle.axes();
    Vec2::new(if ax { d.x } else { 0.0 }, if ay { d.y } else { 0.0 })
}

/// How far outside the middle of an edge its add button sits, in screen pixels: past the handle
/// on that edge.
const EDGE_BUTTON_OFFSET: f64 = 18.0;
/// The add button's radius in screen pixels: a press this near its center takes it.
const EDGE_BUTTON_RADIUS: f64 = 7.0;
/// The add button's tooltip ([`Overlay::HoverText`]), an English UI string the UI translates.
pub const EDGE_BUTTON_TIP: &str = "Click to add an artboard on this side; Alt-click to duplicate this artboard with its art";
/// The add button's tooltip on a locked artboard, where an Alt-click does nothing.
pub const EDGE_BUTTON_TIP_LOCKED: &str = "Click to add an artboard on this side";

impl ArtboardTool {
    /// The add buttons on the active artboard's edges, each with its side and center: shown while
    /// it is the only one selected and nothing is being dragged, and only on the sides with room
    /// for an artboard of the same size ([`vectorcraft_doc::Document::room_beside_artboard`]).
    fn edge_buttons(&self, cx: &ToolContext) -> Vec<(ArtboardSide, Point)> {
        let Some(r) = self.active_rect(cx) else { return vec![] };
        if self.drag.is_some() || self.selected(cx).len() != 1 {
            return vec![];
        }
        let off = cx.tol(EDGE_BUTTON_OFFSET);
        let c = r.center();
        ArtboardSide::ALL
            .into_iter()
            .filter(|side| cx.doc.room_beside_artboard(self.active, *side).is_some())
            .map(|side| {
                let at = match side {
                    ArtboardSide::Left => Point::new(r.x0 - off, c.y),
                    ArtboardSide::Right => Point::new(r.x1 + off, c.y),
                    ArtboardSide::Top => Point::new(c.x, r.y0 - off),
                    ArtboardSide::Bottom => Point::new(c.x, r.y1 + off),
                };
                (side, at)
            })
            .collect()
    }

    /// A press at `p` with `m` on art ([`art_press`]), without modifiers: keeps the click that fits
    /// a new artboard to the art on release, or returns the artboard that already has its bounds.
    /// Fitting matches Fit to Selected Art, and does not stretch zero-sized art to the artboard
    /// command's minimum side or pass non-finite bounds to it ([`object_art`]).
    fn press_on_art(&mut self, cx: &ToolContext, p: Point, m: Mods) -> Option<usize> {
        if m != Mods::default() {
            return None;
        }
        match art_press(cx, p)? {
            ArtPress::Fit(r) => {
                self.click_art = Some((p, r));
                None
            }
            ArtPress::Board(i, id) => {
                // Managed members travel through their whole group with its recorded owner.
                self.matched_art = cx.doc.screen_print_marks_owner(id).is_none().then_some(id);
                Some(i)
            }
        }
    }

    /// What a press at `p` with `m` resizes the active artboard by: its rectangle, the handle that
    /// follows the pointer, and whether the press is on the edge away from the handles. The edge
    /// takes a press without modifiers unless another artboard is there, under the pointer or by its
    /// art ([`art_press`]); one the active artboard lies on top of ([`Self::lies_on`]) doesn't count.
    fn resize_at(&self, cx: &ToolContext, p: Point, m: Mods) -> Option<(Rect, Handle, bool)> {
        let r = self.resizable_rect(cx)?;
        let tol = cx.tol(5.0);
        if let Some(handle) = hit_handle(r, p, tol) {
            return Some((r, handle, false));
        }
        let handle = hit_edge(r, p, tol).filter(|_| m == Mods::default())?;
        let matched = match art_press(cx, p) {
            Some(ArtPress::Board(i, _)) => Some(i),
            _ => None,
        };
        let taken = [matched, cx.doc.artboard_at(p)].into_iter().flatten().any(|i| i != self.active && !self.lies_on(cx, i));
        (!taken).then_some((r, handle, true))
    }

    /// Does the active artboard lie on top of artboard `i`, covering some of it? One that only
    /// touches artboard `i` doesn't.
    fn lies_on(&self, cx: &ToolContext, i: usize) -> bool {
        let (Some(r), Some(under)) = (self.active_rect(cx), cx.doc.artboards.get(i).map(|a| a.rect)) else { return false };
        i < self.active && r.intersect(under).area() > 0.0
    }

    /// Start the resize a press at `p` with `m` stands for ([`Self::resize_at`]), if any. A press on
    /// the edge keeps what a click there does ([`Self::press_on_art`]).
    fn press_resize(&mut self, cx: &ToolContext, p: Point, m: Mods) -> bool {
        let Some((rect, handle, on_edge)) = self.resize_at(cx, p, m) else { return false };
        let edge = on_edge.then(|| {
            let board = self.press_on_art(cx, p, m).or_else(|| cx.doc.artboard_at(p));
            EdgePress { start: p, board }
        });
        self.drag = Some(Drag::Resize { index: self.active, handle, rect, grab: handle.pos(rect) - p, edge, began: false });
        true
    }

    /// The add button under `p`, if any.
    fn edge_button_at(&self, cx: &ToolContext, p: Point) -> Option<ArtboardSide> {
        self.edge_buttons(cx).into_iter().find(|(_, at)| at.distance(p) <= cx.tol(EDGE_BUTTON_RADIUS)).map(|(side, _)| side)
    }

    /// What a press at `p` with `m` on an add button does, `None` off the buttons: an empty artboard
    /// of the same size on that side, or with Alt a copy of the artboard and its art there; the new
    /// one becomes active. An Alt-click on a locked artboard's button does nothing: the tool doesn't
    /// copy a locked artboard.
    fn press_add_button(&self, cx: &ToolContext, p: Point, m: Mods) -> Option<Vec<Action>> {
        let side = self.edge_button_at(cx, p)?;
        let index = self.active;
        if m.alt && cx.doc.artboards.get(index).is_some_and(|a| a.locked) {
            return Some(vec![]);
        }
        let (id, v) = if m.alt {
            ("artboard.duplicate", json!({ "index": index, "side": side.name(), "art": true }))
        } else {
            ("artboard.new", json!({ "beside": index, "side": side.name() }))
        };
        Some(vec![Action::Exec(id.into(), v), Action::Notify("created".into())])
    }

    /// A resize by `handle` came to `scaled`, and the artboard's smallest size makes it `landed`: keep
    /// only the guides that hold there, the lines and gridline marks an edge of the artboard or of its
    /// bleed lies on, with their "align" label moved along with `handle`, and the label of a point on
    /// the edges that `handle` moves.
    fn keep_guides_on(&mut self, cx: &ToolContext, handle: Handle, scaled: Rect, landed: Rect) {
        if scaled == landed {
            return;
        }
        let bleed = cx.doc.setup.bleed_rect(landed);
        let on = |edges: [f64; 4], at: f64, slack: f64| edges.into_iter().any(|edge| (at - edge).abs() <= slack);
        let on_x = |x, slack| (scaled.x0, scaled.x1) == (landed.x0, landed.x1) || on([landed.x0, landed.x1, bleed.x0, bleed.x1], x, slack);
        let on_y = |y, slack| (scaled.y0, scaled.y1) == (landed.y0, landed.y1) || on([landed.y0, landed.y1, bleed.y0, bleed.y1], y, slack);
        let line = |a: &Point, b: &Point, slack| if a.x == b.x { on_x(a.x, slack) } else { on_y(a.y, slack) };
        let (moves_x, moves_y) = handle.axes();
        let shift = handle.pos(landed) - handle.pos(scaled);
        let lined_up = self.guides.iter().any(|guide| matches!(guide, Overlay::Line { a, b, .. } if line(a, b, PIXEL_ALIGNED)));
        self.guides.retain_mut(|guide| match guide {
            Overlay::GridSnapGuide { a, b, .. } => line(a, b, cx.grid_step() * 1e-8),
            Overlay::Line { a, b, .. } => line(a, b, PIXEL_ALIGNED),
            Overlay::Label { p, text, .. } if text == "align" => {
                *p += shift;
                lined_up
            }
            Overlay::Label { p, .. } => (!moves_x || on_x(p.x, PIXEL_ALIGNED)) && (!moves_y || on_y(p.y, PIXEL_ALIGNED)),
            _ => false,
        });
    }

    /// Starts a move drag on artboard `i`, computing the union bounds of all movable selected artboards.
    fn start_move_drag(&mut self, cx: &ToolContext, i: usize, p: Point, rect: Rect) {
        if !self.selected(cx).contains(&i) {
            // A plain click on an artboard that isn't selected selects just it; on a
            // selected one, the selection stays, so the drag moves them all.
            self.others.clear();
            self.active = i;
        }
        let many = self.selected(cx).len() > 1 && self.selected(cx).contains(&i);
        let moving = self.movable(cx, i, many);
        let bounds = moving.iter().filter_map(|&idx| cx.doc.artboards.get(idx)).fold(rect, |acc, other| acc.union(other.rect));
        self.drag = Some(Drag::Move { index: i, many, start: p, rect, bounds, began: false, copy: false });
    }

    /// Snap a press on the drawing area and keep the snapped point on it.
    fn create_start(&mut self, cx: &ToolContext, p: Point) -> Option<Point> {
        if cx.doc.canvas.is_infinite() {
            return Some(self.draw.press(cx, p, &[], None));
        }
        let da = cx.doc.drawing_area();
        rect_contains_inclusive(da, p).then(|| clamp_point_from(p, self.draw.press(cx, p, &[], None), da))
    }

    fn start_create_drag(&mut self, cx: &ToolContext, p: Point) {
        self.others.clear();
        if let Some(start) = self.create_start(cx, p) {
            self.drag = Some(Drag::Create { start, cur: start, raw: p, toggle: None });
        }
    }

    /// Keep the dragged corner on the drawing area. A press outside leaves the drag at its start.
    fn create_corner(&mut self, cx: &ToolContext, start: Point, p: Point) -> Point {
        let leave = Leave::diagonal(start, false);
        if cx.doc.canvas.is_infinite() {
            return self.draw.drag(cx, p, Some(&leave));
        }
        let da = cx.doc.drawing_area();
        if !rect_contains_inclusive(da, start) {
            return start;
        }
        let cur = self.draw.drag(cx, clamp_point_from(start, p, da), Some(&leave));
        clamp_point_from(start, cur, da)
    }

    fn pointer_down(&mut self, cx: &ToolContext, p: Point, m: Mods) -> Vec<Action> {
        self.click_art = None;
        self.matched_art = None;
        if let Some(i) = self.name_press.take() {
            if let Some(board) = cx.doc.artboards.get(i).filter(|board| !board.locked) {
                self.start_move_drag(cx, i, p, board.rect);
            }
            return vec![];
        }
        if let Some(actions) = self.press_add_button(cx, p, m) {
            return actions;
        }
        if self.press_resize(cx, p, m) {
            return vec![];
        }
        let art_board = self.press_on_art(cx, p, m);
        if m.shift {
            // Shift-drag inside an artboard draws a new one there, and a Shift-click
            // toggles the artboard on release. Outside the drawing area the drag draws
            // nothing. Shift-drag outside every artboard is a marquee: the artboards it
            // touches toggle on release.
            match cx.doc.artboard_at(p) {
                Some(i) => {
                    let start = self.create_start(cx, p).unwrap_or(p);
                    self.drag = Some(Drag::Create { start, cur: start, raw: p, toggle: Some((i, p)) });
                }
                None => self.drag = Some(Drag::Marquee { start: p, cur: p }),
            }
            return vec![];
        }
        if let Some(i) = art_board.or_else(|| cx.doc.artboard_at(p))
            && let Some(a) = cx.doc.artboards.get(i)
        {
            self.start_move_drag(cx, i, p, a.rect);
        } else {
            self.start_create_drag(cx, p);
        }
        vec![]
    }
}

/// The grid's snapping step (gridline spacing over subdivisions), as `guides::snap_draw` uses.
impl Tool for ArtboardTool {
    fn id(&self) -> &'static str {
        "artboard"
    }

    fn busy(&self) -> bool {
        self.drag.is_some()
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        // Artboards go to the grid whenever it is on: snap targets take priority only for artwork
        // and ruler guides.
        let cx = &ToolContext { prefer_snap_targets_over_grid: false, ..*cx };
        let p = ev.pos;
        let m = ev.mods;
        // Set by the canvas on the second click of a double-click, and only for the release that
        // follows. Any other event drops it, so a later single click still fits.
        let skip_fit = ev.kind == PointerKind::Up && self.suppress_fit;
        self.suppress_fit = false;
        if ev.kind == PointerKind::Drag && self.click_art.is_some_and(|(start, _)| m != Mods::default() || p.distance(start) >= cx.tol(3.0)) {
            self.click_art = None;
        }
        match (ev.kind, self.drag) {
            (PointerKind::Down, _) => self.pointer_down(cx, p, m),
            (PointerKind::Drag, Some(Drag::Move { index, many, start, rect, bounds, began, copy: copied })) => {
                let mut out = vec![];
                let copy = cx.drag_copies(m.alt, copied);
                let label = if copy { "Duplicate Artboard" } else { "Move Artboard" };
                let moving = self.movable(cx, index, many);
                if !began {
                    // A locked artboard doesn't move, and nor is it copied by an Alt-drag.
                    if p.distance(start) < cx.tol(3.0) || moving.is_empty() {
                        return out;
                    }
                    out.push(Action::Begin(label.into()));
                    self.begin_snapping(cx, index, &moving, self.move_art, true);
                } else if copy != copied {
                    // Alt pressed or released mid-drag: start over as a copy or a move.
                    out.push(Action::Cancel);
                    out.push(Action::Begin(label.into()));
                }
                self.drag = Some(Drag::Move { index, many, start, rect, bounds, began: true, copy });
                // Shift held once the drag is under way keeps the move (or copy) to the level,
                // upright or 45° line, as a Selection tool move does (#8580); a Shift-press draws
                // or selects instead.
                let d = move_delta(start, p, m.shift, cx.constrain_angle);
                let d = if m.shift { self.snap_move_along(cx, rect, d, copy) } else { self.snap_move(cx, rect, d, copy) };
                let d = if cx.doc.canvas.is_infinite() { d } else { clamp_move_delta(bounds, d, cx.doc.drawing_area(), m.shift) };
                self.preview = Some(rect + d);
                let mut v = json!({ "index": index, "dx": d.x, "dy": d.y, "moveArt": self.move_art, "copy": copy });
                if !copy
                    && self.move_art
                    && let Some(id) = self.matched_art
                {
                    v["matchedArt"] = json!(id.0);
                }
                if many {
                    v["indices"] = json!(moving);
                }
                out.push(Action::Preview("artboard.move".into(), v));
                out
            }
            (PointerKind::Drag, Some(Drag::Resize { index, handle, rect, grab, edge, began })) => {
                let mut out = vec![];
                if !began {
                    if edge.is_some_and(|edge| !edge.pulled(handle, p, cx.tol(3.0))) {
                        return out;
                    }
                    out.push(Action::Begin("Resize Artboard".into()));
                    self.begin_snapping(cx, index, &[index], self.scale_art, false);
                }
                self.drag = Some(Drag::Resize { index, handle, rect, grab, edge, began: true });
                let proportional = m.shift || self.scale_art;
                let scale = if proportional && handle.is_corner() {
                    let scale = scale_for_drag(rect, handle, p + grab, proportional, m.alt);
                    let bounds = OrientedBox { rect, angle: 0.0 };
                    self.guides.clear();
                    if cx.snaps_to_pixel(PixelOp::Scaling) || cx.snap_to_grid {
                        let snap = PointSnap::scaling_without_slices(cx, Targets::default);
                        let (scale, guides) = snap.snap_scale(cx, &bounds, handle, scale, proportional, m.alt);
                        self.guides = guides;
                        scale
                    } else if cx.smart_guides
                        && let Some(t) = &self.targets
                    {
                        let (snapped, guides) = snap_resize(cx, (t.of(cx), cx.snap_tol()), &bounds, handle, scale, proportional, m.alt);
                        self.guides = guides;
                        snapped
                    } else {
                        scale
                    }
                } else {
                    let h = self.snap_handle(cx, p + grab, bleed_offset(cx, rect, handle));
                    scale_for_drag(rect, handle, h, proportional, m.alt)
                };
                let scaled = scale.transform_rect_bbox(rect);
                let mut nr = scaled;
                if proportional {
                    let origin = if m.alt { rect.center() } else { handle.opposite().pos(rect) };
                    nr = keep_min_side(nr, origin);
                }
                nr = lengthen_short_sides(nr);
                if !cx.doc.canvas.is_infinite() {
                    let da = cx.doc.drawing_area();
                    nr = clamp_resize_to_drawing_area(rect, nr, handle, m.alt, proportional, da);
                }
                // The guides of a size on whole pixels.
                if cx.snaps_to_pixel(PixelOp::Scaling) {
                    let guides = self.targets.as_ref().filter(|_| cx.smart_guides).map(|t| {
                        let bounds = OrientedBox { rect, angle: 0.0 };
                        snap_resize(cx, (&t.of(cx).on_pixels(), PIXEL_ALIGNED), &bounds, handle, scale, proportional, m.alt).1
                    });
                    self.guides = guides.unwrap_or_default();
                }
                self.keep_guides_on(cx, handle, scaled, nr);
                self.preview = Some(nr);
                let mut v = rect_json(index, nr);
                if self.scale_art {
                    v["scaleArt"] = json!(true);
                }
                out.push(Action::Preview("artboard.setProps".into(), v));
                out
            }
            (PointerKind::Drag, Some(Drag::Create { start, toggle, .. })) => {
                let cur = self.create_corner(cx, start, p);
                self.drag = Some(Drag::Create { start, cur, raw: p, toggle });
                vec![]
            }
            (PointerKind::Drag, Some(Drag::Marquee { start, .. })) => {
                self.drag = Some(Drag::Marquee { start, cur: p });
                vec![]
            }
            (PointerKind::Up, Some(d)) => {
                let click_art = self.click_art;
                self.click_edge();
                self.end_drag();
                if m == Mods::default()
                    && !skip_fit
                    && let Some((start, r)) = click_art
                    && p.distance(start) < cx.tol(3.0)
                {
                    return create_artboard(r);
                }
                match d {
                    Drag::Move { index, began: true, copy, many, .. } => {
                        // The copies, last in the previewed document, become the selection (the
                        // last one active).
                        if copy {
                            let n = cx.doc.artboards.len();
                            let k = if many { self.movable(cx, index, many).len().min(n) } else { 1 };
                            self.active = n.saturating_sub(1);
                            self.others = (n.saturating_sub(k)..n.saturating_sub(1)).collect();
                        }
                        vec![Action::Commit]
                    }
                    Drag::Resize { began: true, .. } => vec![Action::Commit],
                    Drag::Create { toggle: Some((i, at)), .. } if p.distance(at) < cx.tol(5.0) => {
                        self.toggle(cx, i);
                        vec![]
                    }
                    Drag::Marquee { start, .. } => {
                        let r = Rect::from_points(start, p);
                        if r.width() >= cx.tol(3.0) || r.height() >= cx.tol(3.0) {
                            self.toggle_touched(cx, r);
                        }
                        vec![]
                    }
                    Drag::Create { start, cur, .. } => {
                        let r = Rect::from_points(start, cur);
                        if r.width() < cx.tol(3.0) || r.height() < cx.tol(3.0) {
                            return vec![];
                        }
                        create_artboard(r)
                    }
                    _ => vec![],
                }
            }
            (PointerKind::DoubleClick, _) => {
                self.end_drag();
                // The first click fitted a board or targeted an existing one. Use the same
                // decision here so art too thin to fit still opens Artboard Options.
                let on_handle = self.active_rect(cx).and_then(|r| hit_handle(r, p, cx.tol(5.0))).is_some();
                if m == Mods::default() && !on_handle && art_press(cx, p).is_some() {
                    return vec![];
                }
                match cx.doc.artboards.get(self.active) {
                    Some(a) => {
                        let mut v = rect_json(self.active, a.rect);
                        v["name"] = json!(a.name);
                        v["showCenterMark"] = json!(a.show_center_mark);
                        v["showCrossHairs"] = json!(a.show_cross_hairs);
                        v["showVideoSafeAreas"] = json!(a.show_video_safe_areas);
                        v["videoRulerPixelAspectRatio"] = json!(a.video_ruler_pixel_aspect_ratio);
                        vec![Action::Dialog("artboardOptions".into(), v)]
                    }
                    None => vec![],
                }
            }
            _ => vec![],
        }
    }

    /// Escape owns the request to return to Selection (or cancel an active drag), so the UI
    /// applies the tool's request instead of falling through to its general Escape behaviour.
    /// Delete/Backspace belong to the artboards even when deletion is protected or a drag is
    /// active: falling through to Clear would delete selected artwork instead. So do the arrows:
    /// they nudge the artboards, never the selected art on its own (#2103).
    fn claims_key(&self, _cx: &ToolContext, key: ToolKey) -> bool {
        matches!(key, ToolKey::Escape | ToolKey::Delete | ToolKey::Backspace | ToolKey::Left | ToolKey::Right | ToolKey::Up | ToolKey::Down)
    }

    fn key(&mut self, cx: &ToolContext, key: ToolKey, mods: Mods) -> Vec<Action> {
        match key {
            ToolKey::Delete | ToolKey::Backspace => {
                // A locked artboard isn't deleted.
                let mut sel: Vec<usize> = self.selected(cx).into_iter().filter(|i| cx.doc.artboards.get(*i).is_some_and(|a| !a.locked)).collect();
                if self.drag.is_some() || cx.doc.artboards.len() <= 1 || self.active >= cx.doc.artboards.len() || sel.is_empty() {
                    return vec![];
                }
                // With every artboard selected, keep the first one in the current order.
                if sel.len() == cx.doc.artboards.len() {
                    sel.retain(|i| *i != 0);
                }
                self.active = sel.first().copied().unwrap_or(0).saturating_sub(1);
                self.others.clear();
                let params = match sel.as_slice() {
                    [i] => json!({ "index": i }),
                    _ => json!({ "indices": sel }),
                };
                vec![Action::Exec("artboard.delete".into(), params)]
            }
            ToolKey::Escape => {
                // During any drag (a move, a resize, a new artboard or a marquee) Escape only
                // cancels the gesture; the next one leaves the tool.
                let dragging = self.drag.is_some();
                let previewed = matches!(self.drag, Some(Drag::Move { began: true, .. } | Drag::Resize { began: true, .. }));
                self.end_drag();
                if previewed {
                    vec![Action::Cancel]
                } else if dragging {
                    vec![]
                } else {
                    vec![Action::SwitchTool("selection".into())]
                }
            }
            ToolKey::Left | ToolKey::Right | ToolKey::Up | ToolKey::Down => {
                // The selected artboards that aren't locked move by the keyboard increment (Shift:
                // ten times as far, as object.nudge moves art), with their art when Move Artwork
                // with Artboard is on, as a drag moves them: one step per press.
                let moving: Vec<usize> = self.selected(cx).into_iter().filter(|i| cx.doc.artboards.get(*i).is_some_and(|a| !a.locked)).collect();
                if self.drag.is_some() || moving.is_empty() {
                    return vec![];
                }
                let step = cx.keyboard_increment * if mods.shift { 10.0 } else { 1.0 };
                let (dx, dy) = match key {
                    ToolKey::Left => (-step, 0.0),
                    ToolKey::Right => (step, 0.0),
                    ToolKey::Up => (0.0, -step),
                    _ => (0.0, step),
                };
                let mut v = json!({ "dx": dx, "dy": dy, "moveArt": self.move_art });
                match moving.as_slice() {
                    [i] => v["index"] = json!(i),
                    _ => v["indices"] = json!(moving),
                }
                vec![Action::Exec("artboard.move".into(), v)]
            }
            _ => vec![],
        }
    }

    fn notify(&mut self, cx: &ToolContext, what: &str) {
        if what == "created" {
            self.active = cx.doc.artboards.len().saturating_sub(1);
            self.others.clear();
        }
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let mut o = vec![];
        if let Some(Drag::Create { start, cur, raw, .. }) = self.drag {
            o.extend_from_slice(self.draw.guides());
            let r = Rect::from_points(start, cur);
            if r.width() > 0.0 && r.height() > 0.0 {
                o.push(Overlay::Marquee(r));
                if cx.measurement_labels {
                    o.push(Overlay::Measure { p: past_mark(cx, raw), text: cx.size_label(r.width(), r.height()) });
                }
            }
            return o;
        }
        if let Some(Drag::Marquee { start, cur }) = self.drag {
            o.push(Overlay::Marquee(Rect::from_points(start, cur)));
        }
        // The other selected artboards: dashed bounds and labels.
        for &i in &self.others {
            if let Some(ab) = cx.doc.artboards.get(i) {
                let r = ab.rect;
                o.push(Overlay::Path { path: polygon(&rect_corners(r), true), color: BLUE, width: 1.0, dashed: true });
                let at = Point::new(r.x0 - cx.tol(8.0), r.y0 - cx.tol(4.0));
                o.push(Overlay::Label { p: at, text: format!("{:02} - {}", i + 1, ab.name), color: BLUE });
            }
        }
        let Some(ab) = cx.doc.artboards.get(self.active) else { return o };
        let r = self.preview.unwrap_or(ab.rect);
        o.push(Overlay::Path { path: polygon(&rect_corners(r), true), color: BLUE, width: 1.0, dashed: true });
        // A locked artboard has no handles: it can't be resized.
        if !ab.locked {
            for h in Handle::ALL {
                o.push(Overlay::Anchor { p: h.pos(r), color: BLUE, filled: false, size: 7.0 });
            }
        }
        // Where the canvas names the other artboards: on the top edge, flush with the left one
        // (labels are drawn 8 px right of and 14 px above their point).
        let at = Point::new(r.x0 - cx.tol(8.0), r.y0 - cx.tol(4.0));
        o.push(Overlay::Label { p: at, text: format!("{:02} - {}", self.active + 1, ab.name), color: BLUE });
        if let (Some(Drag::Resize { began: true, .. }), true) = (self.drag, cx.transform_tools_guides) {
            o.push(Overlay::Measure { p: past_box(cx, r), text: cx.size_label(r.width(), r.height()) });
        }
        if self.drag.is_some() {
            o.extend(self.guides.iter().cloned());
        }
        // The add buttons: a ring with a plus in it, and a tooltip over the area a press takes.
        let (radius, arm) = (cx.tol(EDGE_BUTTON_RADIUS), cx.tol(3.5));
        let tip = if ab.locked { EDGE_BUTTON_TIP_LOCKED } else { EDGE_BUTTON_TIP };
        for (_, at) in self.edge_buttons(cx) {
            o.push(Overlay::HoverText { center: at, radius, text: tip });
            let ring: Vec<Point> = (0..24).map(|k| at + Vec2::from_angle(f64::from(k) * std::f64::consts::TAU / 24.0) * radius).collect();
            let mut path = polygon(&ring, true);
            for arm in [Vec2::new(arm, 0.0), Vec2::new(0.0, arm)] {
                path.move_to(at - arm);
                path.line_to(at + arm);
            }
            o.push(Overlay::Path { path, color: BLUE, width: 1.0, dashed: false });
        }
        o
    }

    fn cursor(&self, cx: &ToolContext, p: Point, m: Mods) -> Cursor {
        // A move under way keeps the move cursor wherever the pointer is: Shift may keep the
        // artboard to a line the pointer leaves, and the document shows the moved artboard.
        if matches!(self.drag, Some(Drag::Move { began: true, .. })) {
            return Cursor::Move;
        }
        if self.edge_button_at(cx, p).is_some() {
            return Cursor::Arrow;
        }
        let resize = match self.drag {
            None => self.resize_at(cx, p, m).map(|(_, handle, _)| handle),
            // A side keeps its cursor while it is dragged: the pointer can be anywhere along it.
            Some(Drag::Resize { handle, .. }) if !handle.is_corner() => Some(handle),
            Some(_) => self.resizable_rect(cx).and_then(|r| hit_handle(r, p, cx.tol(5.0))),
        };
        if let Some(h) = resize {
            return match h {
                Handle::Top | Handle::Bottom => Cursor::ResizeV,
                Handle::Left | Handle::Right => Cursor::ResizeH,
                Handle::TopLeft | Handle::BottomRight => Cursor::ResizeNwSe,
                Handle::TopRight | Handle::BottomLeft => Cursor::ResizeNeSw,
            }
            .turned(cx.view_angle());
        }
        // With Shift a drag draws or selects, never moves.
        if m.shift {
            return Cursor::Crosshair;
        }
        // The artboard a press would move (the one that has the bounds of the art under the
        // pointer, else the topmost under the pointer, as `artboard_at` finds it): a locked one
        // shows the arrow.
        let art_board = match (m == Mods::default()).then(|| art_press(cx, p)).flatten() {
            Some(ArtPress::Board(i, _)) => Some(i),
            _ => None,
        };
        match art_board.or_else(|| cx.doc.artboard_at(p)).and_then(|i| cx.doc.artboards.get(i)) {
            Some(a) if a.locked => Cursor::Arrow,
            Some(_) => Cursor::Move,
            None => Cursor::Crosshair,
        }
    }

    fn options(&self) -> Value {
        json!({ "active": self.active, "selected": std::iter::once(self.active).chain(self.others.iter().copied()).collect::<Vec<_>>(), "moveArt": self.move_art, "scaleArt": self.scale_art })
    }

    fn set_option(&mut self, key: &str, value: &Value) {
        match key {
            "active" => {
                self.active = value.as_u64().unwrap_or(0) as usize;
                self.others.clear();
            }
            // The selected artboards, the first active.
            "selected" => {
                let all: Vec<usize> =
                    value.as_array().into_iter().flatten().filter_map(Value::as_u64).filter_map(|i| usize::try_from(i).ok()).collect();
                if let Some((first, rest)) = all.split_first() {
                    self.active = *first;
                    self.others = rest.iter().copied().filter(|i| i != first).collect();
                }
            }
            "moveArt" => self.move_art = value.as_bool().unwrap_or(true),
            "scaleArt" => self.scale_art = value.as_bool().unwrap_or(false),
            // Transient hints from a name press or the release of a double-click.
            "namePress" => self.name_press = value.as_u64().and_then(|i| usize::try_from(i).ok()),
            "suppressFitClick" => self.suppress_fit = value.as_bool().unwrap_or(false),
            _ => {}
        }
    }

    fn check_option(&self, key: &str, value: &Value) -> Result<(), String> {
        use crate::option_check as c;
        match key {
            "active" if value.as_u64().is_some() => Ok(()),
            "active" => Err("`active` must be an artboard index: a whole number from 0".into()),
            "selected" if value.as_array().is_some_and(|a| !a.is_empty() && a.iter().all(|i| i.as_u64().is_some())) => Ok(()),
            "selected" => Err("`selected` must be a list of artboard indexes, the active one first".into()),
            "moveArt" | "scaleArt" | "suppressFitClick" => c::boolean(key, value),
            _ => Err(c::unknown(key)),
        }
    }

    /// A drag is moving or resizing artboards (Artboard Options › Update While Dragging reads it).
    fn transforming(&self) -> bool {
        matches!(self.drag, Some(Drag::Move { began: true, .. } | Drag::Resize { began: true, .. }))
    }

    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        let busy = matches!(self.drag, Some(Drag::Move { began: true, .. } | Drag::Resize { began: true, .. }));
        self.end_drag();
        if busy { vec![Action::Cancel] } else { vec![] }
    }
}

#[cfg(test)]
mod tests;
