//! Ruler guides on the canvas. Dragged out of a ruler with any tool ([`NewGuide`]), a guide is
//! made where it is released over the canvas: with the Artboard tool, an artboard guide of the
//! active artboard. For the selection tools ([`GuideEdit`]), a press on a guide selects it (Shift
//! adds it to the selected guides or, released without a drag, takes it out; a click on a guide
//! selected with objects makes it the key object Align lines them up on, `select.key`, and a
//! click on the key guide again cancels it); dragging moves the
//! selected guides (Alt copies them) to where they are released, with the Shift and Alt held at the
//! release, and a marquee selects the guides it crosses along with the
//! art ([`marquee_select`]). A dragged guide snaps ([`GuideSnap`]): with Shift to the
//! ruler's ticks, else to whole pixels, the grid, with Smart Guides the art's and the artboards'
//! edges, centres and anchors, or with Snap to Point the anchors. Dropped off the canvas onto its
//! ruler, a moved guide is deleted. Hidden or locked guides (View › Guides), and guides on a hidden
//! or locked layer, can't be picked. The rulers' origin, dragged out of their corner
//! ([`OriginDrag`]), snaps as a drawn point does.

use craft_geom::{Point, Rect, Vec2};
use serde_json::json;
use vectorcraft_doc::{Guide, NodeId};

use crate::guides::{PIXEL_ALIGNED, PointSnap, ShownTargets, Targets};
use crate::{Action, Cursor, Overlay, PixelOp, PointerEvent, PointerKind, ToolContext};

/// The ruler guide under `p`, by its index in `guide.list`: the nearest within the selection
/// tolerance (the newest of equals).
pub fn guide_at(cx: &ToolContext, p: Point) -> Option<usize> {
    guide_under(cx, p).map(|(i, _)| i)
}

/// [`guide_at`], with the guide.
fn guide_under(cx: &ToolContext, p: Point) -> Option<(usize, Guide)> {
    if !cx.guides {
        return None;
    }
    let tol = cx.pick_tol();
    cx.doc
        .ruler_guides()
        .into_iter()
        .enumerate()
        .filter(|(_, g)| cx.doc.guide_editable(g) && cx.doc.guide_passes(g, p, tol))
        .map(|(i, g)| (i, g.offset(p).abs(), g))
        .filter(|(_, d, _)| *d <= tol)
        .min_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
        .map(|(i, _, g)| (i, g))
}

/// What a selection tool's marquee `r` does to the ruler guides, after its action selecting the
/// art: the guides it crosses join the selection (with a Shift marquee, the selected ones leave
/// it, as with a Shift-click on a guide). With `enclosed` (E pressed during the drag), only the
/// artboard guides that lie entirely inside the marquee are taken; a canvas guide is never taken.
pub fn marquee_select(cx: &ToolContext, r: Rect, enclosed: bool) -> Option<Action> {
    let mut guides = guides_in_rect(cx, r);
    if enclosed {
        guides.retain(|(_, g)| guide_inside(cx, r, g));
    }
    let guides: Vec<usize> = guides.into_iter().map(|(i, _)| i).collect();
    (!guides.is_empty()).then(|| Action::Exec("guide.select".into(), json!({ "indexes": guides, "toggle": true })))
}

/// The editable ruler guides intersecting marquee rectangle `r`, with their `guide.list` indexes.
fn guides_in_rect(cx: &ToolContext, r: Rect) -> Vec<(usize, Guide)> {
    if !cx.guides {
        return vec![];
    }
    cx.doc
        .ruler_guides()
        .into_iter()
        .enumerate()
        .filter(|(_, g)| cx.doc.guide_editable(g))
        .filter(|(_, g)| {
            // An empty span (an angled artboard guide that misses its artboard) meets no marquee.
            g.within(r).is_some_and(|(lo, hi)| cx.doc.guide_effective_span(g).is_none_or(|(a, b)| a <= b && hi >= a && lo <= b))
        })
        .collect()
}

/// Does ruler guide `g`, crossed by marquee `r`, run along its line within the marquee? An artboard
/// guide does when the marquee spans its stretch of the artboard; a canvas guide does when the
/// marquee spans its stretch of the drawing area (never on an infinite canvas).
fn guide_inside(cx: &ToolContext, r: Rect, g: &Guide) -> bool {
    let Some((a, b)) = cx.doc.guide_effective_span(g) else { return false };
    g.within(r).is_some_and(|(lo, hi)| lo <= a.min(b) && a.max(b) <= hi)
}

/// The pointer for a guide: it moves sideways if vertical, up and down if horizontal, and square
/// to its line if angled, turned with the view.
fn guide_cursor(cx: &ToolContext, vertical: bool, slant: Option<f64>) -> Cursor {
    // `turned` turns clockwise; a guide's angle is counter-clockwise.
    let view = cx.view_angle();
    match slant {
        Some(angle) => Cursor::ResizeV.turned(view - angle),
        None if vertical => Cursor::ResizeH.turned(view),
        None => Cursor::ResizeV.turned(view),
    }
}

#[derive(Clone, Copy, Debug)]
struct Drag {
    index: usize,
    /// The guide's node.
    id: NodeId,
    vertical: bool,
    /// The angle of an angled guide ([`Guide::slant`]), which moves square to its line along
    /// `normal` and does not snap.
    slant: Option<f64>,
    normal: Vec2,
    /// Where the guide was, and where it is now (x of a vertical guide, y of a horizontal one, the
    /// `pos` of an angled one).
    from: f64,
    at: f64,
    start: Point,
    pointer: Point,
    began: bool,
    /// The last preview showed a copy ([`ToolContext::drag_copies`]).
    copies: bool,
    /// Shift-pressed on a selected guide: released without a drag, it leaves the selection.
    deselect: bool,
    /// Pressed (no Shift) on a guide selected with objects: released without a drag, it becomes
    /// the key object Align lines them up on, or stops being it when it was.
    key: bool,
    /// The Shift and Alt states of the last move shown.
    shift: bool,
    alt: bool,
}

/// Snapping for a dragged ruler guide, its targets gathered when the drag begins.
#[derive(Default)]
struct GuideSnap {
    /// With Smart Guides the art's and the artboards' edges, centres and anchors, and with Snap to
    /// Slices the user slices' edges and centers, else with Snap to Point the anchors, and how near
    /// (in screen pixels) they pull; none while pixels or the grid snap instead, or nothing is on,
    /// until that changes during the drag.
    targets: Option<(ShownTargets, f64)>,
    /// The Smart Guides targets that label a guide put on a whole pixel, gathered at the first such
    /// step of the drag. They do not pull.
    pixels: Option<ShownTargets>,
    /// The target the guide snapped to, or lies on once it is on a whole pixel.
    snapped: Vec<Overlay>,
}

impl GuideSnap {
    fn new(cx: &ToolContext) -> Self {
        Self { targets: Self::gather(cx), pixels: None, snapped: vec![] }
    }

    /// The targets a guide goes to as `cx` snaps, if it goes to any.
    fn gather(cx: &ToolContext) -> Option<(ShownTargets, f64)> {
        if cx.snaps_to_pixel(PixelOp::Moving) || cx.grid_overrides_snap_targets() {
            None
        } else if cx.smart_guides {
            Some((Self::smart(cx), cx.snapping_tolerance))
        } else if cx.snap_to_point {
            Some((ShownTargets::new(Targets::collect(cx.snap_art(), &[], None).anchors_only()), cx.snap_tolerance))
        } else {
            None
        }
    }

    /// The Smart Guides targets.
    fn smart(cx: &ToolContext) -> ShownTargets {
        ShownTargets::new(Targets::collect(cx.snap_art(), &[], None).styled(cx).with_slices(cx, &[]))
    }

    /// Where a guide dragged to `v` (the x of a vertical one, the y of a horizontal one) goes:
    /// with Shift on the nearest ruler tick, else on whole pixels (Snap to Pixel's While Moving
    /// option), the grid or a target.
    fn snap(&mut self, cx: &ToolContext, vertical: bool, v: f64, shift: bool) -> f64 {
        self.snapped.clear();
        if shift {
            let origin = cx.ruler_origin;
            let origin = if vertical { origin.x } else { origin.y };
            return origin + cx.unit.snap_to_ruler_tick(v - origin, cx.zoom);
        }
        if cx.snaps_to_pixel(PixelOp::Moving) {
            let at = v.round();
            if cx.smart_guides {
                let targets = self.pixels.get_or_insert_with(|| Self::smart(cx));
                self.snapped = targets.of(cx).snap_guide_hit(vertical, at, PIXEL_ALIGNED).map(|(_, label)| label).unwrap_or_default();
            }
            return at;
        }
        // None were gathered while the grid or pixels went before them.
        if self.targets.is_none() {
            self.targets = Self::gather(cx);
        }
        // Since they were gathered the grid may have been turned on, or Smart Guides and Snap to
        // Point off.
        let snaps = (cx.smart_guides || cx.snap_to_point) && !cx.grid_overrides_snap_targets();
        let targets = self.targets.as_ref().filter(|_| snaps);
        if let Some((at, snapped)) = targets.and_then(|(targets, tol)| targets.of(cx).snap_guide_hit(vertical, v, cx.tol(*tol))) {
            self.snapped = snapped;
            return at;
        }
        if cx.snap_to_grid { cx.snap_grid_axis(v) } else { v }
    }

    /// The target the guide at `at` snapped to, and its position by the `pointer`.
    fn overlays(&self, cx: &ToolContext, vertical: bool, at: f64, pointer: Point) -> Vec<Overlay> {
        let mut o = self.snapped.clone();
        if cx.measurement_labels {
            let origin = cx.ruler_origin;
            let (axis, zero) = if vertical { ("X", origin.x) } else { ("Y", origin.y) };
            o.push(Overlay::Measure { p: pointer, text: format!("{axis}: {}", cx.len(at - zero)) });
        }
        o
    }
}

/// A guide dragged out of a ruler (a vertical one out of the left ruler), with any tool: it shows
/// where the pointer is, snapped as a moved guide is, and is made where the button is released
/// over the canvas (`guide.add`, previewed as it goes); taken off the canvas, it goes again.
/// Alt swaps its orientation while the guide is dragged out of the ruler.
pub struct NewGuide {
    /// The source ruler's orientation, before Alt swaps it.
    vertical: bool,
    /// The artboard (index) it belongs to: an artboard guide.
    artboard: Option<usize>,
    /// Made only within its artboard ([`Self::within`]).
    within: bool,
    snap: GuideSnap,
    /// The preview's orientation and position (none off the canvas), and the pointer.
    at: Option<(bool, f64)>,
    pointer: Point,
}

impl NewGuide {
    /// A vertical guide out of the left ruler, else a horizontal one out of the top ruler; an
    /// artboard guide of `artboard`, if any.
    pub fn new(cx: &ToolContext, vertical: bool, artboard: Option<usize>) -> Self {
        Self { vertical, artboard, within: false, snap: GuideSnap::new(cx), at: None, pointer: Point::ZERO }
    }

    /// An artboard guide of `artboard` that shows, and is made, only where it lies within that
    /// artboard: a vertical guide between its left and right edges, a horizontal one between its
    /// top and bottom. With no such artboard, it never shows and nothing is made.
    pub fn within(cx: &ToolContext, vertical: bool, artboard: usize) -> Self {
        Self { within: true, ..Self::new(cx, vertical, Some(artboard)) }
    }

    /// May the guide go at `at` (the x of a vertical guide, the y of a horizontal one)?
    fn fits(&self, cx: &ToolContext, vertical: bool, at: f64) -> bool {
        if !self.within {
            return true;
        }
        let Some(r) = self.artboard.and_then(|i| cx.doc.artboards.get(i)).map(|a| a.rect) else { return false };
        let (lo, hi) = if vertical { (r.min_x(), r.max_x()) } else { (r.min_y(), r.max_y()) };
        lo <= at && at <= hi
    }

    /// The pointer at `ev`, over the canvas or not (`on_canvas`): the actions that show the guide
    /// there or take it away, and on release make it.
    pub fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent, on_canvas: bool) -> Vec<Action> {
        let mut out = vec![];
        self.pointer = ev.pos;
        let place = on_canvas
            .then(|| {
                let vertical = self.vertical != ev.mods.alt;
                (vertical, self.snap.snap(cx, vertical, if vertical { ev.pos.x } else { ev.pos.y }, ev.mods.shift))
            })
            .filter(|(vertical, at)| self.fits(cx, *vertical, *at));
        if let Some((vertical, at)) = place {
            if self.at.is_none() {
                out.push(Action::Begin("New Guide".into()));
            }
            if self.at != Some((vertical, at)) {
                let mut p = json!({ "vertical": vertical, "pos": at });
                if let Some(ab) = self.artboard {
                    p["artboard"] = json!(ab);
                }
                out.push(Action::Preview("guide.add".into(), p));
            }
            self.at = Some((vertical, at));
        } else if self.at.take().is_some() {
            self.snap.snapped.clear();
            out.push(Action::Cancel);
        }
        if ev.kind == PointerKind::Up && self.at.take().is_some() {
            out.push(Action::Commit);
        }
        out
    }

    /// While the guide shows: the target it snapped to and its position by the pointer.
    pub fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        self.at.map(|(vertical, at)| self.snap.overlays(cx, vertical, at, self.pointer)).unwrap_or_default()
    }
}

/// The rulers' origin dragged out of the box where they meet, with any tool: it snaps as a drawn
/// point does ([`PointSnap::drawn`]), with Smart Guides onto the anchors, centres, edges and paths
/// of the art and the artboards or into line with them, with Snap to Point onto the anchors and
/// along the ruler guides, else onto whole pixels or the grid. The targets are gathered when the
/// drag begins. It changes nothing: the origin is set where the button is released.
pub struct OriginDrag {
    snap: PointSnap,
    /// The guides showing what the origin snapped to.
    guides: Vec<Overlay>,
}

impl OriginDrag {
    pub fn new(cx: &ToolContext) -> Self {
        Self { snap: PointSnap::drawn(cx), guides: vec![] }
    }

    /// Where the origin goes with the pointer at `p` (none off the canvas).
    pub fn pointer(&mut self, cx: &ToolContext, p: Option<Point>) -> Option<Point> {
        let Some(p) = p else {
            self.guides.clear();
            return None;
        };
        let (at, guides) = self.snap.snap(cx, p);
        self.guides = guides;
        Some(at)
    }

    /// The guides showing what the origin snapped to.
    pub fn overlays(&self) -> Vec<Overlay> {
        self.guides.clone()
    }
}

/// A selection tool's ruler-guide handling: [`Self::press`] on a press, [`Self::pointer`] for
/// the rest of the gesture.
#[derive(Default)]
pub struct GuideEdit {
    drag: Option<Drag>,
    snap: GuideSnap,
}

impl GuideEdit {
    /// Is a guide pressed or being dragged?
    pub fn busy(&self) -> bool {
        self.drag.is_some()
    }

    /// Escape drops a pressed guide; a begun preview is rolled back without a history step.
    pub fn cancel(&mut self) -> Vec<Action> {
        let drag = self.drag.take();
        self.snap = GuideSnap::default();
        if drag.is_some_and(|d| d.began) { vec![Action::Cancel] } else { vec![] }
    }

    /// A press `ev` on a ruler guide: it gets selected and the drag starts. None (and nothing
    /// done) when no guide is there.
    pub fn press(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Option<Vec<Action>> {
        let (index, g) = guide_under(cx, ev.pos)?;
        let id = g.id?;
        let (shift, selected) = (ev.mods.shift, cx.selection.guides.contains(&id));
        self.drag = Some(Drag {
            index,
            id,
            vertical: g.vertical,
            slant: g.slant(),
            normal: g.normal(),
            from: g.pos,
            at: g.pos,
            start: ev.pos,
            pointer: ev.pos,
            began: false,
            copies: false,
            deselect: shift && selected,
            key: !shift && selected && !cx.selection.is_empty(),
            shift,
            alt: ev.mods.alt,
        });
        self.snap = GuideSnap::default();
        Some(match (selected, shift) {
            (true, _) => vec![],
            (false, true) => vec![Action::Exec("guide.select".into(), json!({ "indexes": [index], "toggle": true }))],
            (false, false) => vec![Action::Exec("guide.select".into(), json!({ "indexes": [index] }))],
        })
    }

    /// Takes the pressed guide's position in the document as it is `now`, for a press that also moved it
    /// ([`crate::Tool::press_shown`]).
    pub fn on_moved(&mut self, now: &ToolContext) {
        if let Some(d) = self.drag.as_mut()
            && let Some(g) = now.doc.ruler_guides().into_iter().find(|g| g.id == Some(d.id))
        {
            (d.from, d.at) = (g.pos, g.pos);
        }
    }

    /// The drag and release of a guide [`Self::press`] picked; None when no guide is pressed.
    pub fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Option<Vec<Action>> {
        let mut d = self.drag?;
        Some(match ev.kind {
            PointerKind::Drag => {
                let out = self.drag_to(cx, &mut d, ev);
                self.drag = Some(d);
                out
            }
            PointerKind::Up => {
                self.drag = None;
                let out = if d.began && d.slant.is_none() && on_ruler(cx, d.vertical, ev.pos) {
                    // Dropped on its ruler: the guide goes (a copy is just not made).
                    let mut out = vec![Action::Cancel];
                    if !cx.drag_copies(ev.mods.alt, d.copies) {
                        out.push(Action::Exec("guide.remove".into(), json!({ "index": d.index })));
                    }
                    out
                } else if d.began {
                    // The release can be the first event at its position or with its Shift and Alt.
                    let shown = (d.pointer, d.shift, d.alt) == (ev.pos, ev.mods.shift, ev.mods.alt);
                    let mut out = if shown { vec![] } else { self.drag_to(cx, &mut d, ev) };
                    out.push(Action::Commit);
                    out
                } else if d.deselect {
                    vec![Action::Exec("guide.select".into(), json!({ "indexes": [d.index], "toggle": true }))]
                } else if d.key && cx.selection.key_guide == Some(d.id) {
                    // A click on the key guide again: no key.
                    vec![Action::Exec("select.key".into(), json!({}))]
                } else if d.key {
                    vec![Action::Exec("select.key".into(), json!({ "guide": d.index }))]
                } else {
                    vec![]
                };
                self.snap = GuideSnap::default();
                out
            }
            // Another press ends the gesture.
            _ => {
                self.drag = None;
                return None;
            }
        })
    }

    fn drag_to(&mut self, cx: &ToolContext, d: &mut Drag, ev: &PointerEvent) -> Vec<Action> {
        let p = ev.pos;
        let mut out = vec![];
        let copy = cx.drag_copies(ev.mods.alt, d.copies);
        if !d.began {
            if p.distance(d.start) < cx.tol(3.0) {
                return out;
            }
            d.began = true;
            out.push(Action::Begin(if copy { "Copy Guide" } else { "Move Guide" }.into()));
            self.snap = GuideSnap::new(cx);
        }
        (d.shift, d.alt, d.copies) = (ev.mods.shift, ev.mods.alt, copy);
        let moved = p - d.start;
        if d.slant.is_some() {
            // An angled guide follows the pointer square to its line, and the other selected
            // guides follow the pointer.
            (d.at, d.pointer) = (d.from + d.normal.dot(moved), p);
            out.push(Action::Preview("guide.move".into(), json!({ "dx": moved.x, "dy": moved.y, "copy": copy })));
            return out;
        }
        let at = self.snap.snap(cx, d.vertical, d.from + if d.vertical { moved.x } else { moved.y }, ev.mods.shift);
        (d.at, d.pointer) = (at, p);
        // The other selected guides follow the pointer: vertical ones across, horizontal ones down.
        let (dx, dy) = if d.vertical { (at - d.from, moved.y) } else { (moved.x, at - d.from) };
        out.push(Action::Preview("guide.move".into(), json!({ "dx": dx, "dy": dy, "copy": copy })));
        out
    }

    /// The pointer over a guide, or while one is dragged, turned with the view.
    pub fn cursor(&self, cx: &ToolContext, p: Point) -> Option<Cursor> {
        if let Some(d) = &self.drag {
            return Some(guide_cursor(cx, d.vertical, d.slant));
        }
        guide_under(cx, p).map(|(_, g)| guide_cursor(cx, g.vertical, g.slant()))
    }

    /// While a guide is dragged: the smart guide it snapped to and its position by the pointer
    /// (nothing for an angled guide).
    pub fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let Some(d) = self.drag.filter(|d| d.began && d.slant.is_none()) else { return vec![] };
        self.snap.overlays(cx, d.vertical, d.at, d.pointer)
    }
}

/// Is `p` off the canvas on the side of the ruler a guide comes from (the top one for a
/// horizontal guide, the left one for a vertical guide)? Never without a window.
fn on_ruler(cx: &ToolContext, vertical: bool, p: Point) -> bool {
    cx.screen.and_then(|s| s.to_screen(p)).is_some_and(|(x, y)| if vertical { x < 0.0 } else { y < 0.0 })
}

#[cfg(test)]
mod tests;
