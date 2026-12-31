//! The Touch Type tool (Shift+T): a click on a character of a type object selects that one
//! character and shows a box around it. Dragging the box, or its lower-left handle, moves the
//! character along its line and up or down. The upper-left handle scales it vertically, the
//! lower-right handle scales it horizontally, the upper-right handle scales it proportionally, and
//! the handle in the middle of the top edge rotates it. Every drag previews one `text.touchType`
//! (kerning, baseline shift, horizontal and vertical scale, character rotation) and commits it as
//! one undo step; the type stays editable. Escape lets go of the character. Behavior:
//! <https://web.archive.org/web/20261007185617/https://helpx.adobe.com/illustrator/using/tool-techniques/touch-type-tool.html>
//! and <https://web.archive.org/web/20260926095922/https://helpx.adobe.com/illustrator/desktop/design-with-text/add-manage-text/add-text-illustrator-text-tools.html>.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use craft_geom::bez::unit;
use craft_geom::{Affine, Homography, Point, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::hit::{drawn_transform, hit_test};
use vectorcraft_doc::text::CHAR_SCALE;
use vectorcraft_doc::{CharStyle, Node, NodeId, NodeKind, TextObject};
use vectorcraft_text::{FontDb, PositionedGlyph, TextLayout, edit};

use crate::distort::perspective::{in_quad, resize_cursor};
use crate::text::TypeTool;
use crate::xform::BLUE;
use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

/// The tool's id.
pub const ID: &str = "touchType";

/// Create the Touch Type tool by id (None = not ours).
pub fn create(id: &str) -> Option<Box<dyn Tool>> {
    (id == ID).then(|| Box::new(TouchTypeTool::default()) as Box<dyn Tool>)
}

/// What a drag changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    /// The box or its lower-left handle: kerning and baseline shift.
    Move,
    /// The upper-left handle: vertical scale.
    VScale,
    /// The lower-right handle: horizontal scale.
    HScale,
    /// The upper-right handle: both scales alike.
    Scale,
    /// The handle in the middle of the top edge: character rotation.
    Rotate,
}

/// A character's box, in text space.
#[derive(Clone, Debug)]
struct CharBox {
    /// The character's (its cluster's) first byte in the plain text.
    start: usize,
    /// Its box: the boxes of its glyphs ([`glyph_quad`]) together.
    quad: [Point; 4],
    /// The glyph's origin on its shifted baseline, which the scale handles measure from.
    pen: Point,
    /// The point character rotation turns it about: its pen position on the line's baseline,
    /// moved by its baseline shift.
    pivot: Point,
    /// A unit vector along its line in reading order.
    along: Vec2,
    /// A unit vector up from its line, without its rotation: the way baseline shift moves it. For
    /// a glyph standing upright in vertical type, the line's cross axis (right of its column).
    up: Vec2,
    /// The glyph's own x axis and its up axis (with its rotation), unit vectors.
    ex: Vec2,
    ey: Vec2,
    /// Whether the tool moves it along its line by kerning: a character comes before it on its
    /// line in logical order.
    kerned: bool,
    /// Its style as the Character panel shows it (horizontal scale with the object transform).
    style: CharStyle,
}

impl CharBox {
    /// The handle positions, text space.
    fn handle(&self, part: Part) -> Point {
        let [tl, tr, br, bl] = self.quad;
        match part {
            Part::Move => bl,
            Part::VScale => tl,
            Part::HScale => br,
            Part::Scale => tr,
            Part::Rotate => tl.midpoint(tr),
        }
    }
}

const PARTS: [Part; 5] = [Part::Rotate, Part::VScale, Part::Scale, Part::HScale, Part::Move];

/// How the canvas draws a type object, besides the transform of its text: in perspective, and where a blend puts the key
/// that holds it.
#[derive(Clone, Copy, Debug)]
struct Placement {
    projection: Option<Homography>,
    /// From the object's stored coordinates to where it is drawn.
    drawn: Affine,
}

impl Placement {
    fn of(cx: &ToolContext, id: NodeId) -> Self {
        Self { projection: cx.doc.node(id).and_then(Node::projection), drawn: drawn_transform(cx.doc, id) }
    }

    /// Where the canvas draws the text-space point `p` of `t`. `None` past the horizon of its perspective.
    fn page(&self, t: &TextObject, p: Point) -> Option<Point> {
        TypeTool::page_point(t, self.projection, p).map(|p| self.drawn * p)
    }

    /// The text-space point of `t` drawn at `p`. `None` past the horizon of its perspective.
    fn text(&self, t: &TextObject, p: Point) -> Option<Point> {
        TypeTool::unplaced(t, self.projection, self.drawn.inverse() * p)
    }

    /// The text-space move of what is drawn at `from` to `to`.
    fn moved(&self, t: &TextObject, from: Point, to: Point) -> Option<Vec2> {
        if self.projection.is_some() {
            return Some(self.text(t, to)? - self.text(t, from)?);
        }
        Some(linear(t.xf.inverse() * self.drawn.inverse(), to - from))
    }
}

/// A drag in progress.
#[derive(Clone, Debug)]
struct Drag {
    part: Part,
    /// Where the button went down (document space).
    press: Point,
    /// How the type was drawn then: a preview can change the size of a blend key, and with it where the blend puts it.
    placement: Placement,
    /// The character as it was then.
    from: CharBox,
    /// A preview has been sent (the interaction began).
    began: bool,
}

/// The type object's layout, keyed by [`vectorcraft_text::layout_inputs`] and the object.
type CachedLayout = ((u64, TextObject), Arc<TextLayout>);

#[derive(Default)]
pub struct TouchTypeTool {
    /// The selected character: its type object and its first byte.
    target: Option<(NodeId, usize)>,
    drag: Option<Drag>,
    cache: Mutex<Option<CachedLayout>>,
}

fn text_of<'a>(cx: &'a ToolContext, id: NodeId) -> Option<&'a TextObject> {
    match &cx.doc.node(id)?.kind {
        NodeKind::Text(t) => Some(t),
        _ => None,
    }
}

/// The linear part of `m` applied to `v`.
fn linear(m: Affine, v: Vec2) -> Vec2 {
    m * (Point::ZERO + v) - m * Point::ZERO
}

/// `to / from`, at least 0.01: what a scale handle dragged from `from` to `to` multiplies the scale
/// by (1 for a glyph with no width or height).
fn factor(to: f64, from: f64) -> f64 {
    let f = to / from;
    if f.is_finite() { f.max(0.01) } else { 1.0 }
}

/// Top left, top right, bottom right and bottom left of glyph `g`'s box in text space: its advance
/// by its font's ascent and descent, scaled, shifted and turned with the glyph. None when its font
/// is gone.
fn glyph_quad(g: &PositionedGlyph) -> Option<[Point; 4]> {
    let face = FontDb::global().face_by_id(g.font_id)?;
    let (ascent, descent) = face.vertical_metrics();
    let advance = face.advance(g.gid);
    let m = g.xf;
    Some([m * Point::new(0.0, -ascent), m * Point::new(advance, -ascent), m * Point::new(advance, descent), m * Point::new(0.0, descent)])
}

/// Is glyph `gi` of `lay` an inline graphic?
fn is_inline(lay: &TextLayout, gi: usize) -> bool {
    lay.inlines.iter().any(|i| i.glyph == gi)
}

/// The box of the character whose first glyph is glyph `gi` of `lay` (the layout of `t`): the box
/// in that glyph's own frame around the boxes of all its glyphs (an All Caps ß is two); none for
/// inline graphics, glyphs whose font is gone and type whose transform is collapsed.
fn char_box(t: &TextObject, lay: &TextLayout, gi: usize) -> Option<CharBox> {
    let g: &PositionedGlyph = lay.glyphs.get(gi)?;
    if is_inline(lay, gi) || g.off_path {
        return None;
    }
    let m = g.xf;
    let (pen, ex, ey) = (m * Point::ZERO, unit(linear(m, Vec2::new(1.0, 0.0))), unit(linear(m, Vec2::new(0.0, -1.0))));
    // The corners of its glyphs' boxes in the first glyph's font units (y down). A list marker's
    // glyphs (length 0) stand for no character.
    let to_glyph = m.inverse();
    let corners = lay
        .glyphs
        .iter()
        .filter(|h| h.byte == g.byte && h.len > 0 && h.line == g.line && !h.off_path)
        .filter_map(glyph_quad)
        .flatten()
        .map(|p| to_glyph * p);
    let (mut x0, mut x1, mut y0, mut y1) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
    for p in corners {
        (x0, x1, y0, y1) = (x0.min(p.x), x1.max(p.x), y0.min(p.y), y1.max(p.y));
    }
    if ![x0, x1, y0, y1].iter().all(|v| v.is_finite()) {
        return None;
    }
    let quad = [m * Point::new(x0, y0), m * Point::new(x1, y0), m * Point::new(x1, y1), m * Point::new(x0, y1)];
    let d = Vec2::new(g.angle.cos(), g.angle.sin());
    // Up from the glyph's frame without its rotation. For a glyph standing upright in vertical
    // type, that up runs along the column, so the glyph takes the line's cross axis instead: the
    // way baseline shift moves the column's sideways glyphs.
    let up = unit(linear(m * g.unturned, Vec2::new(0.0, -1.0)));
    let up = if d.cross(up).abs() > 1e-6 { up } else { Vec2::new(d.y, -d.x) };
    let runs = edit::slice_runs(&t.runs, g.byte, g.byte + g.len);
    let style = &runs.first()?.style;
    Some(CharBox {
        start: g.byte,
        quad,
        pen,
        pivot: m * g.turn_center,
        along: if g.rtl { -d } else { d },
        up,
        ex,
        ey,
        kerned: lay.glyphs.iter().any(|h| h.line == g.line && h.len > 0 && h.byte + h.len == g.byte && h.rtl == g.rtl),
        style: t.effective_char_style(style)?,
    })
}

/// Choose the last box containing the point, or the first equally nearest box when none contains it.
fn hit_box(boxes: impl Iterator<Item = (usize, [Point; 4])>, p: Point) -> Option<usize> {
    let mut containing = None;
    let mut nearest: Option<(usize, f64)> = None;
    for (byte, q) in boxes {
        if in_quad(&q, p) {
            containing = Some(byte);
        } else if containing.is_none() {
            let distance = (q[0].midpoint(q[2]) - p).hypot2();
            if nearest.is_none_or(|(_, best)| distance.total_cmp(&best).is_lt()) {
                nearest = Some((byte, distance));
            }
        }
    }
    containing.or(nearest.map(|(byte, _)| byte))
}

/// The byte where the character of `lay` under `p` (text space) starts: the one whose box holds the
/// point, else the nearest one. None when the text draws no character.
fn char_under(lay: &TextLayout, p: Point) -> Option<usize> {
    let inline: HashSet<usize> = lay.inlines.iter().map(|i| i.glyph).collect();
    let boxes = lay
        .glyphs
        .iter()
        .enumerate()
        .filter(|(gi, g)| g.len > 0 && !g.off_path && !inline.contains(gi))
        .filter_map(|(_, g)| Some((g.byte, glyph_quad(g)?)));
    hit_box(boxes, p)
}

/// The layout [`char_byte_at`] read last: a tool asks for the same type while the pointer moves over it, each time from
/// another thread.
static LAST_LAYOUT: Mutex<Option<CachedLayout>> = Mutex::new(None);

/// The layout of `t`: the one in `cache` while it is of the same text, fonts and hyphenation
/// exceptions, else a new one, which goes there.
fn cached_layout(cache: &mut Option<CachedLayout>, t: &TextObject) -> Arc<TextLayout> {
    let fonts = vectorcraft_text::layout_inputs();
    if let Some(((g, k), l)) = cache.as_ref()
        && *g == fonts
        && k == t
    {
        return l.clone();
    }
    let l = Arc::new(vectorcraft_text::layout(FontDb::global(), t));
    *cache = Some(((fonts, t.clone()), l.clone()));
    l
}

/// The byte where the character of `t`, the text of `n`, at `p` (in the document that holds `n`)
/// starts, as [`char_under`] finds it.
pub(crate) fn char_byte_at(n: &Node, t: &TextObject, p: Point) -> Option<usize> {
    let local = TypeTool::node_layout_point(n, t, p)?;
    let lay = cached_layout(&mut LAST_LAYOUT.lock().unwrap_or_else(|e| e.into_inner()), t);
    char_under(&lay, local)
}

impl TouchTypeTool {
    /// Layout of `t`, cached by content (overlays run every frame), by the fonts available and by
    /// the hyphenation exceptions.
    fn layout(&self, t: &TextObject) -> Arc<TextLayout> {
        cached_layout(&mut self.cache.lock().unwrap_or_else(|e| e.into_inner()), t)
    }

    /// The selected character's type object and box, while that object is selected.
    fn current<'c>(&self, cx: &'c ToolContext) -> Option<(NodeId, &'c TextObject, CharBox)> {
        let (id, start) = self.target?;
        let selected = std::iter::successors(Some(id), |c| cx.doc.parent_of(*c)).any(|c| cx.selection.contains(c));
        let t = text_of(cx, id).filter(|_| selected)?;
        let lay = self.layout(t);
        // The character's first drawn glyph: glyphs before an open path's start are not drawn.
        let gi = lay.glyphs.iter().position(|g| g.byte <= start && start < g.byte + g.len && !g.off_path)?;
        Some((id, t, char_box(t, &lay, gi)?))
    }

    /// The character of a type object under `p` (document space): the one whose box holds it, else
    /// the nearest one in the object clicked.
    fn char_at(&self, cx: &ToolContext, p: Point) -> Option<(NodeId, usize)> {
        let h = hit_test(cx.doc, p, vectorcraft_doc::hit::HitOptions { type_path_only: false, ..cx.hit_options() })?;
        let t = text_of(cx, h.leaf)?;
        let local = Placement::of(cx, h.leaf).text(t, p)?;
        Some((h.leaf, char_under(&self.layout(t), local)?))
    }

    /// The handle of `b` (of the type `t`) drawn under `p`, document space.
    fn part_at(cx: &ToolContext, placement: &Placement, t: &TextObject, b: &CharBox, p: Point) -> Option<Part> {
        let tol = cx.tol(5.0);
        let under = |part: &Part| placement.page(t, b.handle(*part)).is_some_and(|at| (at - p).hypot() <= tol);
        PARTS.into_iter().find(under).or_else(|| in_quad(&b.quad, placement.text(t, p)?).then_some(Part::Move))
    }

    /// The `text.touchType` params for the move `moved` (text space) of a character box (`b` of
    /// `t`): kerning along the line and baseline shift up from it, whatever the character's
    /// rotation. The move is split into its parts along the line and up from it; a character that
    /// is not kerned only moves up or down. When the two axes are parallel, the params hold no move.
    fn move_params(id: NodeId, t: &TextObject, b: &CharBox, moved: Vec2) -> Value {
        let doc_len = |v: Vec2| linear(t.xf, v).hypot();
        let det = b.along.cross(b.up);
        let (along, rise) = if det.abs() <= 1e-9 || !det.is_finite() {
            (0.0, 0.0)
        } else {
            let (along, rise) = (moved.cross(b.up) / det, b.along.cross(moved) / det);
            if b.kerned { (along, rise) } else { (0.0, rise) }
        };
        let mut out = json!({"id": id.0, "start": b.start});
        let dx = along * doc_len(b.along);
        let dy = rise * doc_len(b.up);
        if dx != 0.0 {
            out["dx"] = json!(dx);
        }
        if dy != 0.0 {
            out["dy"] = json!(dy);
        }
        out
    }

    /// The document-space move of the arrow key `key`.
    fn arrow_nudge(key: ToolKey, vertical: bool, step: f64) -> Option<Vec2> {
        let key = if vertical {
            match key {
                ToolKey::Up => ToolKey::Left,
                ToolKey::Down => ToolKey::Right,
                ToolKey::Right => ToolKey::Up,
                ToolKey::Left => ToolKey::Down,
                other => other,
            }
        } else {
            key
        };
        match key {
            ToolKey::Left => Some(Vec2::new(-step, 0.0)),
            ToolKey::Right => Some(Vec2::new(step, 0.0)),
            ToolKey::Up => Some(Vec2::new(0.0, -step)),
            ToolKey::Down => Some(Vec2::new(0.0, step)),
            _ => None,
        }
    }

    /// The `text.touchType` params for the drag `d` with the pointer at `p` (document space). `None` where the
    /// perspective of the type draws nothing.
    fn params(id: NodeId, t: &TextObject, d: &Drag, p: Point) -> Option<Value> {
        let b = &d.from;
        let moved = d.placement.moved(t, d.press, p)?;
        let st = &b.style;
        let mut out = json!({"id": id.0, "start": b.start});
        // A drag past the scales the command takes stops at the limit.
        let scale = |v: f64| json!(v.clamp(*CHAR_SCALE.start(), *CHAR_SCALE.end()));
        match d.part {
            Part::Move => out = Self::move_params(id, t, b, moved),
            Part::HScale => {
                let w = (b.quad[1] - b.quad[0]).hypot();
                out["hScale"] = scale(st.h_scale * factor(w + moved.dot(b.ex), w));
            }
            Part::VScale => {
                let h = (b.quad[0] - b.pen).dot(b.ey);
                out["vScale"] = scale(st.v_scale * factor(h + moved.dot(b.ey), h));
            }
            Part::Scale => {
                let v = b.quad[1] - b.pen;
                let s = factor((v + moved).dot(v), v.hypot2());
                out["hScale"] = scale(st.h_scale * s);
                out["vScale"] = scale(st.v_scale * s);
            }
            Part::Rotate => {
                let (from, to) = (d.placement.text(t, d.press)? - b.pivot, d.placement.text(t, p)? - b.pivot);
                // Text space has y down, so a growing angle turns clockwise; rotation counts
                // counter-clockwise.
                // The angle between them, within half a turn: a drag can cross where atan2 starts over.
                let turned = from.cross(to).atan2(from.dot(to)).to_degrees();
                out["rotation"] = json!(st.rotation - turned);
            }
        }
        Some(out)
    }
}

impl Tool for TouchTypeTool {
    fn id(&self) -> &'static str {
        ID
    }

    fn busy(&self) -> bool {
        self.drag.is_some()
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        match ev.kind {
            PointerKind::Down => {
                let mut out = vec![];
                let on_box = self.current(cx).and_then(|(id, t, b)| {
                    let placement = Placement::of(cx, id);
                    Some((Self::part_at(cx, &placement, t, &b, ev.pos)?, b, placement))
                });
                let (part, from, placement) = match on_box {
                    Some(hit) => hit,
                    None => {
                        // A click on another character selects it (and its type object).
                        self.target = self.char_at(cx, ev.pos);
                        let Some((id, _)) = self.target else { return out };
                        if !cx.selection.contains(id) {
                            out.push(Action::Exec("select.set".into(), json!({"ids": [id.0]})));
                        }
                        let Some(t) = text_of(cx, id) else { return out };
                        let lay = self.layout(t);
                        let start = self.target.map_or(0, |(_, s)| s);
                        // The character's first drawn glyph: glyphs before an open path's start are not drawn.
                        let first = lay.glyphs.iter().position(|g| g.byte == start && g.len > 0 && !g.off_path);
                        let Some(b) = first.and_then(|gi| char_box(t, &lay, gi)) else {
                            return out;
                        };
                        (Part::Move, b, Placement::of(cx, id))
                    }
                };
                self.drag = Some(Drag { part, press: ev.pos, placement, from, began: false });
                out
            }
            PointerKind::Drag => {
                let (Some((id, _)), Some(d)) = (self.target, self.drag.as_mut()) else { return vec![] };
                let Some(t) = text_of(cx, id) else { return vec![] };
                if !d.began && (ev.pos - d.press).hypot() < cx.tol(1.0) {
                    return vec![];
                }
                let Some(params) = Self::params(id, t, d, ev.pos) else { return vec![] };
                let mut out = vec![];
                if !d.began {
                    d.began = true;
                    out.push(Action::Begin("Touch Type".into()));
                }
                out.push(Action::Preview("text.touchType".into(), params));
                out
            }
            PointerKind::Up => match self.drag.take() {
                Some(d) if d.began => vec![Action::Commit],
                _ => vec![],
            },
            PointerKind::DoubleClick | PointerKind::TripleClick | PointerKind::Move => vec![],
        }
    }

    /// Escape cancels a drag or clears the selection; arrow keys nudge the selected character.
    fn key(&mut self, cx: &ToolContext, key: ToolKey, mods: Mods) -> Vec<Action> {
        if key == ToolKey::Escape {
            return match self.drag.take() {
                Some(d) if d.began => vec![Action::Cancel],
                Some(_) => vec![],
                None => {
                    self.target = None;
                    vec![]
                }
            };
        }
        if self.drag.is_some() {
            return vec![];
        }
        let Some((id, t, b)) = self.current(cx) else { return vec![] };
        let lay = self.layout(t);
        let step = cx.keyboard_increment * if mods.shift { 10.0 } else { 1.0 };
        let Some(d) = Self::arrow_nudge(key, lay.vertical, step) else { return vec![] };
        // The step is measured on the canvas at the character's pen position.
        let placement = Placement::of(cx, id);
        let Some(moved) = placement.page(t, b.pen).and_then(|at| placement.moved(t, at, at + d)) else { return vec![] };
        let params = Self::move_params(id, t, &b, moved);
        if params.get("dx").is_none() && params.get("dy").is_none() {
            return vec![];
        }
        vec![Action::Exec("text.touchType".into(), params)]
    }

    fn claims_key(&self, cx: &ToolContext, key: ToolKey) -> bool {
        if key == ToolKey::Escape {
            return self.drag.is_some() || self.current(cx).is_some();
        }
        if self.drag.is_some() {
            return false;
        }
        self.current(cx).is_some() && matches!(key, ToolKey::Left | ToolKey::Right | ToolKey::Up | ToolKey::Down)
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let Some((id, t, b)) = self.current(cx) else { return vec![] };
        let placement = Placement::of(cx, id);
        let q = b.quad.map(|p| placement.page(t, p));
        let side = |i: usize| Some(Overlay::Line { a: q[i]?, b: q[(i + 1) % 4]?, color: BLUE, dashed: false });
        let mut out: Vec<Overlay> = (0..4).filter_map(side).collect();
        for part in PARTS {
            let Some(p) = placement.page(t, b.handle(part)) else { continue };
            out.push(match part {
                Part::Rotate => Overlay::CurvePoint { p, color: BLUE, filled: false, size: 7.0 },
                Part::Move => Overlay::Anchor { p, color: BLUE, filled: true, size: 7.0 },
                _ => Overlay::Anchor { p, color: BLUE, filled: false, size: 7.0 },
            });
        }
        out
    }

    fn cursor(&self, cx: &ToolContext, p: Point, _mods: Mods) -> Cursor {
        let Some((id, t, b)) = self.current(cx) else { return Cursor::Arrow };
        let placement = Placement::of(cx, id);
        // The way a scale handle is dragged, as the canvas shows it, measured from the box's side of the handle: a
        // point beyond the box can lie past the horizon.
        let resize = |part: Part, axis: Vec2| {
            let at = b.handle(part);
            placement.page(t, at - axis).zip(placement.page(t, at)).map_or(Cursor::Move, |(from, to)| resize_cursor(to - from))
        };
        match Self::part_at(cx, &placement, t, &b, p) {
            Some(Part::Rotate) => placement.page(t, b.pivot).map_or(Cursor::Rotate, |pivot| Cursor::rotate_about(pivot, p)),
            Some(Part::VScale) => resize(Part::VScale, b.ey),
            Some(Part::HScale) => resize(Part::HScale, b.ex),
            Some(Part::Scale) => resize(Part::Scale, b.ex + b.ey),
            Some(Part::Move) => Cursor::Move,
            None => Cursor::Arrow,
        }
    }

    /// `{id, start}`: the selected character's type object and first byte, or `{}`.
    fn options(&self) -> Value {
        match self.target {
            Some((id, start)) => json!({"id": id.0, "start": start}),
            None => json!({}),
        }
    }

    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.target = None;
        match self.drag.take() {
            Some(d) if d.began => vec![Action::Cancel],
            _ => vec![],
        }
    }
}

#[cfg(test)]
mod tests;
