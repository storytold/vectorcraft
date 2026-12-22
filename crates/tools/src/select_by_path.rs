//! Select by Path tool: drags a freehand path and selects every leaf object it touches.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use craft_geom::kurbo::Shape;
use craft_geom::{BezPath, Point};
use serde_json::{Value, json};
use vectorcraft_doc::hit::{PathTouchOptions, drawn_object, leaves_at, touched_by_path};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, SymbolBoxes};

use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

/// Catalog identifier for [`SelectByPathTool`].
pub const ID: &str = "selectByPath";

/// Maximum sampled points stored in a single drag stroke.
const MAX_POINTS: usize = 65_536;

/// Drag trail stroke and live highlight colour (high-contrast orange).
const TRAIL_COLOR: [u8; 3] = [0xff, 0x7a, 0x00];

/// Monotonic revision counter for cached [`Overlay::Outlines`] geometry.
static NEXT_PREVIEW_REVISION: AtomicU64 = AtomicU64::new(1);

/// Option key for ignoring filled interiors when selecting.
pub const IGNORE_FILL_AREAS: &str = "ignoreFillAreas";

/// Freehand drag-across selection tool: dragging draws a temporary path, marks touched objects
/// live, and on release applies the selection change.
#[derive(Default)]
pub struct SelectByPathTool {
    points: Vec<Point>,
    last_pos: Option<Point>,
    active: bool,
    dragged: bool,
    ignore_fill_areas: bool,
    active_ignore_fills: bool,
    live_ids: Vec<NodeId>,
    live_seen: Option<HashSet<NodeId>>,
    live_alt_only: bool,
    live_alt_ids: Vec<NodeId>,
    live_outlines: Arc<[BezPath]>,
    live_revision: u64,
}

/// Keep first-touch order in the vector without a growing linear membership scan on large strokes.
/// Small strokes need no additional allocation; promote when the 33rd distinct ID arrives.
fn remember_hit(ids: &mut Vec<NodeId>, seen: &mut Option<HashSet<NodeId>>, id: NodeId) -> bool {
    let fresh = if let Some(seen) = seen {
        seen.insert(id)
    } else if ids.contains(&id) {
        false
    } else {
        if ids.len() == 32 {
            *seen = Some(ids.iter().copied().chain([id]).collect());
        }
        true
    };
    if fresh {
        ids.push(id);
    }
    fresh
}

impl SelectByPathTool {
    fn touch_options(cx: &ToolContext, ignore_fills: bool) -> PathTouchOptions {
        PathTouchOptions { scope: cx.isolation, outline: cx.outline, skip_guides: !cx.guides, ignore_fills, type_path_only: cx.type_path_only }
    }

    fn clear_drag(&mut self) {
        self.active = false;
        self.dragged = false;
        self.active_ignore_fills = false;
        self.last_pos = None;
        self.points.clear();
        self.live_ids.clear();
        self.live_seen = None;
        self.live_alt_only = false;
        self.live_alt_ids.clear();
        self.live_outlines = Arc::from([]);
    }

    fn refresh_outlines(&mut self, cx: &ToolContext) {
        let ids: Vec<NodeId> = if self.live_alt_only {
            let filtered: Vec<NodeId> = self.live_ids.iter().copied().filter(|id| cx.selection.contains(*id)).collect();
            self.live_alt_ids.clone_from(&filtered);
            filtered
        } else {
            self.live_alt_ids.clear();
            self.live_ids.clone()
        };
        self.live_outlines = build_preview_outlines(cx.doc, &ids);
        if !self.live_outlines.is_empty() {
            self.live_revision = NEXT_PREVIEW_REVISION.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl Tool for SelectByPathTool {
    fn id(&self) -> &'static str {
        ID
    }

    fn busy(&self) -> bool {
        self.active
    }

    fn edits_on_release(&self) -> bool {
        false
    }

    fn wants_samples(&self) -> bool {
        true
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        match ev.kind {
            PointerKind::Down => {
                self.clear_drag();
                self.points.push(ev.pos);
                self.last_pos = Some(ev.pos);
                self.active = true;
                self.active_ignore_fills = self.ignore_fill_areas || cx.path_only;
                self.live_alt_only = ev.mods.alt && !ev.mods.shift;
                Vec::new()
            }
            PointerKind::Drag if self.active => {
                let alt_only = ev.mods.alt && !ev.mods.shift;
                let was_dragged = self.dragged;
                if !self.dragged && self.points.first().is_some_and(|&start| start.distance(ev.pos) >= cx.tol(2.0)) {
                    self.dragged = true;
                }
                let prev = self.last_pos;
                let stepped = prev.is_none_or(|last| last.distance(ev.pos) >= cx.tol(1.0)) || (!was_dragged && self.dragged && prev != Some(ev.pos));
                if stepped {
                    if self.points.len() < MAX_POINTS {
                        self.points.push(ev.pos);
                    }
                    self.last_pos = Some(ev.pos);
                }
                if !self.dragged {
                    self.live_alt_only = alt_only;
                    return Vec::new();
                }
                let alt_stale =
                    alt_only && self.live_ids.iter().copied().filter(|id| cx.selection.contains(*id)).ne(self.live_alt_ids.iter().copied());
                let mut changed = alt_only != self.live_alt_only || alt_stale || !was_dragged;
                self.live_alt_only = alt_only;
                let opt = Self::touch_options(cx, self.active_ignore_fills);
                if !was_dragged {
                    for id in touched_by_path(cx.doc, &self.points, opt) {
                        changed |= remember_hit(&mut self.live_ids, &mut self.live_seen, id);
                    }
                    if self.points.len() == MAX_POINTS
                        && stepped
                        && let Some(prev) = prev
                    {
                        for id in touched_by_path(cx.doc, &[prev, ev.pos], opt) {
                            changed |= remember_hit(&mut self.live_ids, &mut self.live_seen, id);
                        }
                    }
                } else if stepped && let Some(prev) = prev {
                    for id in touched_by_path(cx.doc, &[prev, ev.pos], opt) {
                        changed |= remember_hit(&mut self.live_ids, &mut self.live_seen, id);
                    }
                }
                if changed {
                    self.refresh_outlines(cx);
                }
                Vec::new()
            }
            PointerKind::Up if self.active => {
                let dragged = self.dragged;
                let ignore_fills = self.active_ignore_fills;
                let last_pos = self.last_pos;
                let points = std::mem::take(&mut self.points);
                let mut live_ids = std::mem::take(&mut self.live_ids);
                let mut live_seen = self.live_seen.take();
                self.clear_drag();
                let Some(&start) = points.first() else {
                    return Vec::new();
                };
                let max_span = points.iter().map(|&p| p.distance(start)).fold(0.0_f64, f64::max).max(ev.pos.distance(start));
                if !dragged && max_span < cx.tol(2.0) {
                    let mut opt = cx.selection_hit_options();
                    if ignore_fills {
                        opt.path_only = true;
                        opt.unfilled_interiors = false;
                    }
                    let hit = leaves_at(cx.doc, ev.pos, opt).into_iter().next().map(|h| h.leaf);
                    return selection_action(cx, hit.into_iter().collect(), ev.mods);
                }
                let opt = Self::touch_options(cx, ignore_fills);
                let ids = if dragged {
                    if let Some(prev) = last_pos
                        && prev != ev.pos
                    {
                        for id in touched_by_path(cx.doc, &[prev, ev.pos], opt) {
                            remember_hit(&mut live_ids, &mut live_seen, id);
                        }
                    }
                    live_ids
                } else {
                    let mut path = points;
                    if path.len() < MAX_POINTS && path.last().is_none_or(|&last| last != ev.pos) {
                        path.push(ev.pos);
                    }
                    touched_by_path(cx.doc, &path, opt)
                };
                selection_action(cx, ids, ev.mods)
            }
            _ => Vec::new(),
        }
    }

    fn key(&mut self, _cx: &ToolContext, key: ToolKey, _mods: Mods) -> Vec<Action> {
        if key == ToolKey::Escape && self.active {
            self.clear_drag();
        }
        Vec::new()
    }

    fn ends_on_escape(&self, _cx: &ToolContext) -> bool {
        self.active
    }

    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.clear_drag();
        Vec::new()
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        if !self.active || !self.dragged {
            return Vec::new();
        }
        let mut out = Vec::new();
        if self.live_alt_only && self.live_ids.iter().copied().filter(|id| cx.selection.contains(*id)).ne(self.live_alt_ids.iter().copied()) {
            let filtered: Vec<NodeId> = self.live_ids.iter().copied().filter(|id| cx.selection.contains(*id)).collect();
            let paths = build_preview_outlines(cx.doc, &filtered);
            if !paths.is_empty() {
                out.push(Overlay::Outlines { paths, color: TRAIL_COLOR, revision: preview_revision(self.live_revision, &filtered) });
            }
        } else if !self.live_outlines.is_empty() {
            out.push(Overlay::Outlines { paths: self.live_outlines.clone(), color: TRAIL_COLOR, revision: self.live_revision });
        }
        if self.points.len() >= 2 {
            out.push(Overlay::Path { path: open_path(&self.points), color: TRAIL_COLOR, width: 2.25, dashed: true });
        }
        out
    }

    fn cursor(&self, _cx: &ToolContext, _p: Point, _mods: Mods) -> Cursor {
        Cursor::SelectByPath
    }

    fn options(&self) -> Value {
        json!({ IGNORE_FILL_AREAS: self.ignore_fill_areas })
    }

    fn set_option(&mut self, key: &str, value: &Value) {
        if key == IGNORE_FILL_AREAS
            && let Some(on) = value.as_bool()
        {
            self.ignore_fill_areas = on;
        }
    }

    fn check_option(&self, key: &str, v: &Value) -> Result<(), String> {
        use crate::option_check as c;
        match key {
            IGNORE_FILL_AREAS => c::boolean(key, v),
            _ => Err(c::unknown(key)),
        }
    }
}

fn build_preview_outlines(doc: &Document, ids: &[NodeId]) -> Arc<[BezPath]> {
    if ids.is_empty() {
        return Arc::from([]);
    }
    let symbols = doc.symbol_boxes();
    let outlines: Vec<BezPath> = ids.iter().filter_map(|&id| drawn_object(doc, id).and_then(|n| node_preview_outline(doc, &n, &symbols))).collect();
    Arc::from(outlines)
}

fn preview_revision(base: u64, ids: &[NodeId]) -> u64 {
    let mut h = base ^ 0xcbf2_9ce4_8422_2325;
    for &id in ids {
        h ^= id.0;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn node_preview_outline(_doc: &Document, n: &Node, symbols: &SymbolBoxes) -> Option<BezPath> {
    match &n.kind {
        NodeKind::Path { path, .. } => Some(path.to_bezpath()),
        NodeKind::Compound { children, .. } => {
            let mut bp = BezPath::new();
            for path in children.iter().filter_map(|c| c.path_data()) {
                bp.extend(path.to_bezpath().elements().iter().copied());
            }
            (!bp.elements().is_empty()).then_some(bp)
        }
        NodeKind::Text(t) => {
            t.area_frame().or_else(|| t.type_path()).map(|p| p.to_bezpath()).or_else(|| n.geometric_bounds_with(symbols).map(|r| r.to_path(0.1)))
        }
        _ => n.geometric_bounds_with(symbols).map(|r| r.to_path(0.1)),
    }
}

fn open_path(points: &[Point]) -> BezPath {
    let mut path = BezPath::new();
    let Some((&first, rest)) = points.split_first() else {
        return path;
    };
    path.move_to(first);
    for &p in rest {
        path.line_to(p);
    }
    path
}

fn selection_action(cx: &ToolContext, mut ids: Vec<NodeId>, mods: Mods) -> Vec<Action> {
    if mods.alt && mods.shift {
        if ids.is_empty() {
            return Vec::new();
        }
        let raw: Vec<u64> = ids.into_iter().map(|id| id.0).collect();
        return vec![Action::Exec("select.add".into(), json!({ "ids": raw }))];
    }
    if mods.alt {
        ids.retain(|id| cx.selection.contains(*id));
        if ids.is_empty() {
            return Vec::new();
        }
        let raw: Vec<u64> = ids.into_iter().map(|id| id.0).collect();
        return vec![Action::Exec("select.toggle".into(), json!({ "ids": raw }))];
    }
    if mods.shift {
        if ids.is_empty() {
            return Vec::new();
        }
        let raw: Vec<u64> = ids.into_iter().map(|id| id.0).collect();
        return vec![Action::Exec("select.toggle".into(), json!({ "ids": raw }))];
    }
    if ids.is_empty() {
        return vec![Action::Exec("select.none".into(), json!({}))];
    }
    let raw: Vec<u64> = ids.into_iter().map(|id| id.0).collect();
    vec![Action::Exec("select.set".into(), json!({ "ids": raw }))]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PaintDefaults;
    use crate::testutil::{cx, doc_with_rect};
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::{Appearance, Node, Selection};

    fn ev(kind: PointerKind, x: f64, y: f64, mods: Mods) -> PointerEvent {
        PointerEvent { kind, pos: Point::new(x, y), mods, backquote: false, pressure: 1.0, pen: None }
    }

    #[test]
    fn drag_selects_crossed_objects_and_supports_shift_and_alt_modifiers() {
        let (mut d, a) = doc_with_rect(); // Rect at 100..200 x 100..200
        let layer = d.layers[0].id;
        let b = d.alloc_id();
        d.insert(Some(layer), 99, Node::path(b, shapes::rectangle(Rect::new(250.0, 100.0, 350.0, 200.0)), Appearance::default_art())).unwrap();

        let p = PaintDefaults::default();
        let mut s = Selection::default();
        let mut tool = SelectByPathTool::default();

        // Plain drag across `a` and `b` marks touched objects live and replaces selection on release.
        let c = cx(&d, &s, &p);
        assert_eq!(tool.cursor(&c, Point::ZERO, Mods::default()), Cursor::SelectByPath);
        assert!(tool.pointer(&c, &ev(PointerKind::Down, 50.0, 150.0, Mods::default())).is_empty());
        assert!(tool.pointer(&c, &ev(PointerKind::Drag, 150.0, 150.0, Mods::default())).is_empty());
        assert!(matches!(
            tool.overlays(&c).as_slice(),
            [
                Overlay::Outlines { paths, .. },
                Overlay::Path { width, dashed: true, .. },
            ] if paths.len() == 1 && (*width - 2.25).abs() < f32::EPSILON
        ));
        let actions = tool.pointer(&c, &ev(PointerKind::Up, 300.0, 150.0, Mods::default()));
        assert_eq!(actions, vec![Action::Exec("select.set".into(), json!({ "ids": [a.0, b.0] }))]);
        assert!(tool.overlays(&c).is_empty());

        // Shift drag across `a` and `b` while `a` is selected toggles both via select.toggle.
        s.add(a);
        let c = cx(&d, &s, &p);
        let shift = Mods { shift: true, ..Mods::default() };
        tool.pointer(&c, &ev(PointerKind::Down, 50.0, 150.0, shift));
        tool.pointer(&c, &ev(PointerKind::Drag, 280.0, 150.0, shift));
        let actions = tool.pointer(&c, &ev(PointerKind::Up, 280.0, 150.0, shift));
        assert_eq!(actions, vec![Action::Exec("select.toggle".into(), json!({ "ids": [a.0, b.0] }))]);

        // Alt drag across `a` and `b` when only `a` is selected only removes `[a]`.
        let alt = Mods { alt: true, ..Mods::default() };
        let actions = {
            tool.pointer(&c, &ev(PointerKind::Down, 50.0, 150.0, alt));
            tool.pointer(&c, &ev(PointerKind::Drag, 280.0, 150.0, alt));
            tool.pointer(&c, &ev(PointerKind::Up, 280.0, 150.0, alt))
        };
        assert_eq!(actions, vec![Action::Exec("select.toggle".into(), json!({ "ids": [a.0] }))]);

        // Alt+Shift drag across `a` and `b` only adds via select.add.
        let alt_shift = Mods { alt: true, shift: true, ..Mods::default() };
        let actions = {
            tool.pointer(&c, &ev(PointerKind::Down, 50.0, 150.0, alt_shift));
            tool.pointer(&c, &ev(PointerKind::Drag, 280.0, 150.0, alt_shift));
            tool.pointer(&c, &ev(PointerKind::Up, 280.0, 150.0, alt_shift))
        };
        assert_eq!(actions, vec![Action::Exec("select.add".into(), json!({ "ids": [a.0, b.0] }))]);
    }

    #[test]
    fn long_drag_keeps_first_touch_order_and_resets_membership() {
        let mut d = Document::new(1000.0, 300.0);
        let layer = d.layers[0].id;
        let mut ids = Vec::new();
        let x = |i: usize| 20.0 + 20.0 * i as f64;
        for i in 0..40 {
            let id = d.alloc_id();
            let rect = Rect::new(x(i) - 4.0, 100.0, x(i) + 4.0, 140.0);
            d.insert(Some(layer), usize::MAX, Node::path(id, shapes::rectangle(rect), Appearance::default_art())).unwrap();
            ids.push(id);
        }
        let p = PaintDefaults::default();
        let s = Selection::default();
        let c = cx(&d, &s, &p);
        let mut tool = SelectByPathTool::default();
        let at = |kind, i| ev(kind, x(i), 120.0, Mods::default());
        tool.pointer(&c, &ev(PointerKind::Down, 0.0, 120.0, Mods::default()));
        for i in 0..39 {
            tool.pointer(&c, &at(PointerKind::Drag, i));
            assert_eq!(tool.live_seen.is_some(), i >= 32);
        }
        assert_eq!(tool.live_ids, ids[..39]);
        // Cross the existing marks again, and pick up the last object on release.
        tool.pointer(&c, &at(PointerKind::Drag, 0));
        let actions = tool.pointer(&c, &at(PointerKind::Up, 39));
        let ordered: Vec<u64> = ids.iter().map(|id| id.0).collect();
        assert_eq!(actions, vec![Action::Exec("select.set".into(), json!({ "ids": ordered }))]);
        assert!(tool.live_seen.is_none() && tool.live_ids.is_empty());
        // The next short stroke can select a previously seen ID again without allocating a set.
        tool.pointer(&c, &ev(PointerKind::Down, 0.0, 120.0, Mods::default()));
        tool.pointer(&c, &at(PointerKind::Drag, 0));
        assert_eq!(tool.live_ids, [ids[0]]);
        assert!(tool.live_seen.is_none());
        tool.key(&c, ToolKey::Escape, Mods::default());
        assert!(tool.live_seen.is_none() && tool.live_ids.is_empty());
    }

    #[test]
    fn click_selects_leaf_or_clears_and_escape_cancels_drag() {
        let (d, a) = doc_with_rect();
        let p = PaintDefaults::default();
        let s = Selection::default();
        let c = cx(&d, &s, &p);
        let mut tool = SelectByPathTool::default();

        // Single click inside rect selects it; click in empty space clears.
        tool.pointer(&c, &ev(PointerKind::Down, 150.0, 150.0, Mods::default()));
        let hit = tool.pointer(&c, &ev(PointerKind::Up, 150.0, 150.0, Mods::default()));
        assert_eq!(hit, vec![Action::Exec("select.set".into(), json!({ "ids": [a.0] }))]);

        tool.pointer(&c, &ev(PointerKind::Down, 10.0, 10.0, Mods::default()));
        let empty = tool.pointer(&c, &ev(PointerKind::Up, 10.0, 10.0, Mods::default()));
        assert_eq!(empty, vec![Action::Exec("select.none".into(), json!({}))]);

        // Escape mid-drag cancels without emitting a selection action on release.
        tool.pointer(&c, &ev(PointerKind::Down, 50.0, 150.0, Mods::default()));
        tool.pointer(&c, &ev(PointerKind::Drag, 150.0, 150.0, Mods::default()));
        assert!(tool.busy());
        assert!(tool.ends_on_escape(&c));
        assert!(tool.key(&c, ToolKey::Escape, Mods::default()).is_empty());
        assert!(!tool.busy() && !tool.ends_on_escape(&c));
        assert!(tool.pointer(&c, &ev(PointerKind::Up, 150.0, 150.0, Mods::default())).is_empty());

        // Switching tools mid-drag via deactivate clears pending path and overlay cleanly.
        tool.pointer(&c, &ev(PointerKind::Down, 50.0, 150.0, Mods::default()));
        tool.pointer(&c, &ev(PointerKind::Drag, 150.0, 150.0, Mods::default()));
        assert!(tool.busy());
        assert!(tool.deactivate(&c).is_empty());
        assert!(!tool.busy() && tool.overlays(&c).is_empty());
    }

    #[test]
    fn ignore_fill_areas_option_skips_filled_interiors_on_drag_and_click() {
        let (d, a) = doc_with_rect(); // Filled rect at 100..200 x 100..200
        let p = PaintDefaults::default();
        let s = Selection::default();
        let c = cx(&d, &s, &p);
        let mut tool = SelectByPathTool::default();

        assert_eq!(tool.options(), json!({ IGNORE_FILL_AREAS: false }));
        assert!(tool.check_option(IGNORE_FILL_AREAS, &json!(true)).is_ok());
        assert!(tool.check_option(IGNORE_FILL_AREAS, &json!("yes")).is_err());
        assert!(tool.check_option("unknown", &json!(true)).is_err());

        tool.set_option(IGNORE_FILL_AREAS, &json!(true));
        assert_eq!(tool.options(), json!({ IGNORE_FILL_AREAS: true }));

        // Drag staying inside the filled interior does not preview or select `a`.
        tool.pointer(&c, &ev(PointerKind::Down, 120.0, 120.0, Mods::default()));
        tool.pointer(&c, &ev(PointerKind::Drag, 180.0, 180.0, Mods::default()));
        assert!(
            matches!(tool.overlays(&c).as_slice(), [Overlay::Path { dashed: true, .. }]),
            "live preview must omit outlines for ignored fill interiors"
        );
        let actions = tool.pointer(&c, &ev(PointerKind::Up, 180.0, 180.0, Mods::default()));
        assert_eq!(actions, vec![Action::Exec("select.none".into(), json!({}))]);

        // Single click inside the filled interior misses `a`.
        tool.pointer(&c, &ev(PointerKind::Down, 150.0, 150.0, Mods::default()));
        let click = tool.pointer(&c, &ev(PointerKind::Up, 150.0, 150.0, Mods::default()));
        assert_eq!(click, vec![Action::Exec("select.none".into(), json!({}))]);

        // Drag crossing the rectangle outline still selects `a`.
        tool.pointer(&c, &ev(PointerKind::Down, 80.0, 150.0, Mods::default()));
        tool.pointer(&c, &ev(PointerKind::Drag, 120.0, 150.0, Mods::default()));
        let hit = tool.pointer(&c, &ev(PointerKind::Up, 120.0, 150.0, Mods::default()));
        assert_eq!(hit, vec![Action::Exec("select.set".into(), json!({ "ids": [a.0] }))]);

        // Changing ignoreFillAreas mid-drag keeps the press-time fill policy consistent through further drag updates and release.
        tool.set_option(IGNORE_FILL_AREAS, &json!(false));
        tool.pointer(&c, &ev(PointerKind::Down, 120.0, 120.0, Mods::default()));
        tool.pointer(&c, &ev(PointerKind::Drag, 160.0, 160.0, Mods::default()));
        assert!(matches!(tool.overlays(&c).as_slice(), [Overlay::Outlines { paths, .. }, Overlay::Path { dashed: true, .. }] if paths.len() == 1));
        tool.set_option(IGNORE_FILL_AREAS, &json!(true));
        tool.pointer(&c, &ev(PointerKind::Drag, 180.0, 180.0, Mods::default()));
        assert!(matches!(tool.overlays(&c).as_slice(), [Overlay::Outlines { paths, .. }, Overlay::Path { dashed: true, .. }] if paths.len() == 1));
        let release = tool.pointer(&c, &ev(PointerKind::Up, 180.0, 180.0, Mods::default()));
        assert_eq!(release, vec![Action::Exec("select.set".into(), json!({ "ids": [a.0] }))]);

        // A drag started with ignoreFillAreas=false still hits a second filled object reached after toggling the option mid-drag.
        let (mut d2, a2) = doc_with_rect();
        let layer = d2.layers[0].id;
        let b2 = d2.alloc_id();
        d2.insert(Some(layer), 99, Node::path(b2, shapes::rectangle(Rect::new(220.0, 100.0, 320.0, 200.0)), Appearance::default_art())).unwrap();
        let c2 = cx(&d2, &s, &p);
        tool.set_option(IGNORE_FILL_AREAS, &json!(false));
        tool.pointer(&c2, &ev(PointerKind::Down, 240.0, 150.0, Mods::default()));
        tool.set_option(IGNORE_FILL_AREAS, &json!(true));
        tool.pointer(&c2, &ev(PointerKind::Drag, 280.0, 150.0, Mods::default()));
        assert!(matches!(tool.overlays(&c2).as_slice(), [Overlay::Outlines { paths, .. }, Overlay::Path { dashed: true, .. }] if paths.len() == 1));
        let release2 = tool.pointer(&c2, &ev(PointerKind::Up, 280.0, 150.0, Mods::default()));
        assert_eq!(release2, vec![Action::Exec("select.set".into(), json!({ "ids": [b2.0] }))]);
        assert_ne!(a2, b2);
    }

    #[test]
    fn drag_keeps_selecting_past_max_points() {
        let (mut d, a) = doc_with_rect(); // Rect at 100..200 x 100..200
        let layer = d.layers[0].id;
        let b = d.alloc_id();
        d.insert(Some(layer), 99, Node::path(b, shapes::rectangle(Rect::new(260.0, 100.0, 360.0, 200.0)), Appearance::default_art())).unwrap();

        let p = PaintDefaults::default();
        let s = Selection::default();
        let c = cx(&d, &s, &p);
        let mut tool = SelectByPathTool::default();

        tool.pointer(&c, &ev(PointerKind::Down, 50.0, 150.0, Mods::default()));
        tool.pointer(&c, &ev(PointerKind::Drag, 150.0, 150.0, Mods::default()));
        // Fill the recorded trail up to MAX_POINTS while staying in empty space at (220, 150).
        while tool.points.len() < MAX_POINTS {
            tool.points.push(Point::new(220.0, 150.0));
        }
        tool.last_pos = Some(Point::new(220.0, 150.0));

        // Dragging further across `b` still highlights and selects `b` without growing `points` past MAX_POINTS.
        tool.pointer(&c, &ev(PointerKind::Drag, 280.0, 150.0, Mods::default()));
        assert_eq!(tool.points.len(), MAX_POINTS);
        assert!(matches!(tool.overlays(&c).as_slice(), [Overlay::Outlines { paths, .. }, Overlay::Path { dashed: true, .. }] if paths.len() == 2));
        let actions = tool.pointer(&c, &ev(PointerKind::Up, 320.0, 150.0, Mods::default()));
        assert_eq!(actions, vec![Action::Exec("select.set".into(), json!({ "ids": [a.0, b.0] }))]);
    }

    #[test]
    fn preview_defers_until_drag_threshold_and_invalidates_alt_on_selection_change() {
        let (mut d, bottom) = doc_with_rect(); // Rect at 100..200 x 100..200
        let layer = d.layers[0].id;
        let top = d.alloc_id();
        d.insert(Some(layer), 99, Node::path(top, shapes::rectangle(Rect::new(100.0, 100.0, 200.0, 200.0)), Appearance::default_art())).unwrap();

        let p = PaintDefaults::default();
        let mut s = Selection::default();
        let c = cx(&d, &s, &p);
        let mut tool = SelectByPathTool::default();

        // Moving 1.5 pts (< 2.0 drag threshold) must not show path preview, and release acts as click (topmost only).
        tool.pointer(&c, &ev(PointerKind::Down, 150.0, 150.0, Mods::default()));
        tool.pointer(&c, &ev(PointerKind::Drag, 151.5, 150.0, Mods::default()));
        assert!(tool.overlays(&c).is_empty(), "sub-threshold move must not flash multi-leaf drag preview");
        let click = tool.pointer(&c, &ev(PointerKind::Up, 151.5, 150.0, Mods::default()));
        assert_eq!(click, vec![Action::Exec("select.set".into(), json!({ "ids": [top.0] }))]);

        // Crossing the 2.0-pt threshold after a 1.5-pt sample preserves the earlier contact.
        tool.pointer(&c, &ev(PointerKind::Down, 199.5, 150.0, Mods::default()));
        tool.pointer(&c, &ev(PointerKind::Drag, 201.0, 150.0, Mods::default()));
        assert!(tool.overlays(&c).is_empty());
        tool.pointer(&c, &ev(PointerKind::Drag, 202.0, 150.0, Mods::default()));
        assert!(matches!(tool.overlays(&c).as_slice(), [Overlay::Outlines { paths, .. }, Overlay::Path { dashed: true, .. }] if paths.len() == 2));
        tool.key(&c, ToolKey::Escape, Mods::default());

        // Alt drag across selected `bottom`, then external selection clear removes the stale Alt preview immediately.
        s.add(bottom);
        let alt = Mods { alt: true, ..Mods::default() };
        let c_sel = cx(&d, &s, &p);
        tool.pointer(&c_sel, &ev(PointerKind::Down, 50.0, 150.0, alt));
        tool.pointer(&c_sel, &ev(PointerKind::Drag, 150.0, 150.0, alt));
        assert!(
            matches!(tool.overlays(&c_sel).as_slice(), [Overlay::Outlines { paths, .. }, Overlay::Path { dashed: true, .. }] if paths.len() == 1)
        );
        s.clear();
        let c_empty = cx(&d, &s, &p);
        assert!(
            matches!(tool.overlays(&c_empty).as_slice(), [Overlay::Path { dashed: true, .. }]),
            "Alt preview must drop outlines immediately when selection is cleared externally"
        );
        // A subsequent drag sample with no new hit keeps outlines cleared too.
        tool.pointer(&c_empty, &ev(PointerKind::Drag, 160.0, 150.0, alt));
        assert!(matches!(tool.overlays(&c_empty).as_slice(), [Overlay::Path { dashed: true, .. }]));
        assert!(tool.pointer(&c_empty, &ev(PointerKind::Up, 160.0, 150.0, alt)).is_empty());
    }
}
