//! Parallel Offset Tool (Path Precision Tools): interactive single-sided parallel curve offset
//! for open and closed paths.
//!
//! Two-click continuous workflow:
//! 1. Click any editable open or closed path to pick it (it highlights in dashed amber).
//! 2. Move the pointer to either side of the path: two perpendicular direction arrows appear on
//!    the curve together with a live preview of the offset curve(s) on the hovered side. Click to
//!    create the parallel offset(s) via `addon.pathtools.parallelOffset` (one undo step) and
//!    immediately return to step 1 for the next curve.
//!
//! Pressing `Escape` clears the picked curve without editing the document. After creating an
//! offset (or while previewing a picked curve), pressing `Up` / `Down` arrows adjusts the offset
//! distance by `step` (default `0.1 mm`; hold `Shift` for `10×`). Tool options (`distance`,
//! `step`, `count`, `joins`, `miterLimit`, `deleteOriginal`) are editable via `tool.setOption` and
//! the Parallel Offset panel.

pub mod geom;

use craft_geom::{BezPath, PathData, Point, SubPath, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::{Document, NodeId, NodeKind};

use self::geom::{CornerJoin, arrow_normal, nearest_with_normal, offset_subpath_copies, side_for_point};
use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

/// The tool's id.
pub const ID: &str = "parallelOffset";
/// The engine command emitted on commit.
pub const COMMAND: &str = "addon.pathtools.parallelOffset";
/// Default offset distance (pt; ~10 mm = 28.35 pt, default 10 pt in point docs).
pub const DISTANCE: f64 = 10.0;
/// Allowed distance range (pt).
pub const DISTANCE_RANGE: (f64, f64) = (0.01, 1e5);
/// Default arrow-key distance step (0.1 mm in points: 0.1 × 72 / 25.4 pt).
pub const STEP: f64 = 7.2 / 25.4;
/// Allowed arrow-key step range (pt).
pub const STEP_RANGE: (f64, f64) = (0.001, 1e4);
/// Default copy count.
pub const COUNT: u32 = 1;
/// Allowed copy count range.
pub const COUNT_RANGE: (u32, u32) = (1, 100);
/// Default miter limit.
pub const MITER_LIMIT: f64 = 4.0;
/// Allowed miter limit range.
pub const MITER_LIMIT_RANGE: (f64, f64) = (1.0, 500.0);
/// Notify tag sent after creating a new offset so the tool records its created node IDs.
const CREATED_NOTIFY: &str = "parallelOffsetCreated";
/// Notify tag sent after adjusting the last created offset's distance via Up/Down arrows.
const ADJUSTED_NOTIFY: &str = "parallelOffsetAdjusted";
/// How near the pointer a click/hover picks a path (screen pixels).
const REACH_PX: f64 = 6.0;
/// Length of each perpendicular direction arrow stem (screen pixels).
const ARROW_LEN_PX: f64 = 14.0;
/// Half-width / head length of each perpendicular arrow head (screen pixels).
const ARROW_HEAD_PX: f64 = 4.5;
/// Dashed olive/amber highlight for the picked (or hovered) source curve.
const PICK_COLOR: [u8; 3] = [0xc2, 0x9c, 0x20];
/// Blue for the perpendicular direction arrows (`← • →`).
const ARROW_BLUE: [u8; 3] = [0x3b, 0x82, 0xf6];
/// Dimmed blue for the inactive side arrow.
const ARROW_DIM: [u8; 3] = [0x78, 0xa8, 0xe8];
/// Crisp red for the live offset preview curve(s).
pub const PREVIEW_RED: [u8; 3] = [0xd9, 0x38, 0x38];
/// Center dot color between the two arrows.
const CENTER_DOT: [u8; 3] = [0x22, 0x22, 0x22];

/// A picked (or hovered) subpath on the canvas.
#[derive(Clone, Debug, PartialEq)]
struct CurvePick {
    id: NodeId,
    subpath: usize,
    at: Point,
    /// Outward-oriented (for closed) or `+tangent.turn_90()` (for open) unit normal at `at`.
    normal: Vec2,
    source_path: BezPath,
    source_subpath: SubPath,
}

/// Metadata of the most recently created offset so `Up`/`Down` arrows can adjust its distance.
#[derive(Clone, Debug)]
struct LastOffset {
    source_subpath: SubPath,
    side: f64,
    count: u32,
    joins: CornerJoin,
    miter_limit: f64,
    created_ids: Vec<NodeId>,
}

pub struct ParallelOffsetTool {
    distance: f64,
    step: f64,
    count: u32,
    joins: CornerJoin,
    miter_limit: f64,
    delete_original: bool,
    live_preview: bool,
    /// The curve locked in step 1 (waiting for side click in step 2).
    picked: Option<CurvePick>,
    /// The curve under the pointer during step 1.
    hover: Option<CurvePick>,
    /// Live side (`+1.0` or `-1.0`) and preview paths while in step 2 (also used as panel default side).
    side: f64,
    /// Side for which `preview` was last computed, so moving on the same side avoids recomputation.
    preview_side: Option<f64>,
    preview: Vec<BezPath>,
    /// Revision + isolation when `picked` was captured; an outside edit drops `picked`.
    picked_state: Option<((u64, u64), Option<NodeId>)>,
    /// Pending commit captured on step 2 click until `notify(CREATED_NOTIFY)` records its IDs.
    pending_commit: Option<LastOffset>,
    /// Proposed distance for an in-flight Up/Down adjustment, applied only on `ADJUSTED_NOTIFY`.
    pending_distance: Option<f64>,
    /// The last created offset curve(s) eligible for live `Up`/`Down` arrow distance adjustments.
    last_offset: Option<LastOffset>,
    /// Revision + isolation after creating/adjusting `last_offset`; an outside edit clears it.
    last_offset_state: Option<((u64, u64), Option<NodeId>)>,
}

impl Default for ParallelOffsetTool {
    fn default() -> Self {
        Self {
            distance: DISTANCE,
            step: STEP,
            count: COUNT,
            joins: CornerJoin::Miter,
            miter_limit: MITER_LIMIT,
            delete_original: false,
            live_preview: true,
            picked: None,
            hover: None,
            side: 1.0,
            preview_side: None,
            preview: Vec::new(),
            picked_state: None,
            pending_commit: None,
            pending_distance: None,
            last_offset: None,
            last_offset_state: None,
        }
    }
}

fn state(cx: &ToolContext) -> ((u64, u64), Option<NodeId>) {
    (cx.revision, cx.isolation)
}

fn reach(cx: &ToolContext) -> f64 {
    cx.tol(REACH_PX).min(100.0)
}

/// True if `id` or any of its ancestors is a clipping mask (single path, compound path, or masked group).
pub fn is_in_clipping_mask(doc: &Document, id: NodeId) -> bool {
    doc.ancestry(id).is_some_and(|a| a.iter().any(|&aid| doc.node(aid).is_some_and(vectorcraft_doc::Node::is_clipping_path)))
}

/// Find the nearest editable non-clipping path subpath within `tol` of `p`.
fn pick_curve_at(doc: &Document, isolation: Option<NodeId>, p: Point, tol: f64) -> Option<CurvePick> {
    let tol2 = tol * tol;
    let root = crate::ordinary_isolation(doc, isolation);
    let editable = doc.editable();
    let mut best: Option<(f64, CurvePick)> = None;
    let mut inspect_node = |id: NodeId, path: &PathData| {
        if !editable(id) || is_in_clipping_mask(doc, id) {
            return;
        }
        for (idx, sp) in path.subpaths.iter().enumerate() {
            if sp.anchors.len() < 2 {
                continue;
            }
            if let Some((near, raw_normal, d2)) = nearest_with_normal(sp, p)
                && d2 <= tol2
                && best.as_ref().is_none_or(|(bd2, _)| d2 < *bd2)
            {
                let normal = arrow_normal(sp, near, raw_normal);
                let source_path = PathData::single(sp.clone()).to_bezpath();
                best = Some((d2, CurvePick { id, subpath: idx, at: near, normal, source_path, source_subpath: sp.clone() }));
            }
        }
    };

    let visit_in = |doc: &Document, container: Option<NodeId>, inspect: &mut dyn FnMut(NodeId, &PathData)| {
        let mut stack: Vec<&vectorcraft_doc::Node> = match container {
            Some(rid) => doc.node(rid).into_iter().collect(),
            None => doc.layers.iter().map(std::sync::Arc::as_ref).collect(),
        };
        while let Some(node) = stack.pop() {
            if !node.visible || node.locked || node.is_template() || node.is_guide() || node.is_ruler_guide() || node.is_clipping_path() {
                continue;
            }
            match &node.kind {
                NodeKind::Path { path, guide: false, clipping: false, .. } => inspect(node.id, path),
                NodeKind::Compound { children, .. } => {
                    for c in children {
                        if c.visible
                            && !c.locked
                            && !c.is_clipping_path()
                            && let NodeKind::Path { path, guide: false, clipping: false, .. } = &c.kind
                        {
                            inspect(c.id, path);
                        }
                    }
                }
                NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => {
                    for c in children {
                        stack.push(c);
                    }
                }
                _ => {}
            }
        }
    };
    visit_in(doc, root, &mut inspect_node);
    best.map(|(_, pick)| pick)
}

/// Build an arrow path from `base` extending along unit vector `dir` by `len` with arrowheads of
/// size `head`.
fn arrow_path(base: Point, dir: Vec2, len: f64, head: f64) -> BezPath {
    let tip = base + dir * len;
    let perp = dir.turn_90();
    let wing_base = tip - dir * head;
    let mut bp = BezPath::new();
    bp.move_to(base);
    bp.line_to(tip);
    bp.move_to(wing_base + perp * (head * 0.65));
    bp.line_to(tip);
    bp.line_to(wing_base - perp * (head * 0.65));
    bp
}

impl ParallelOffsetTool {
    fn clear_pick(&mut self) {
        self.picked = None;
        self.preview.clear();
        self.preview_side = None;
        self.picked_state = None;
    }

    fn rebuild_preview(&mut self) {
        let Some(picked) = &self.picked else {
            self.preview.clear();
            self.preview_side = None;
            return;
        };
        if !self.live_preview {
            self.preview.clear();
            self.preview_side = Some(self.side);
            return;
        }
        let copies = offset_subpath_copies(&picked.source_subpath, self.distance * self.side, self.count, self.joins, self.miter_limit);
        self.preview = copies.into_iter().map(|p| p.to_bezpath()).collect();
        self.preview_side = Some(self.side);
    }

    fn refresh_preview(&mut self, pointer: Point) {
        let Some(picked) = &self.picked else {
            self.preview.clear();
            self.preview_side = None;
            return;
        };
        let next_side = side_for_point(&picked.source_subpath, pointer);
        if self.preview_side == Some(next_side) {
            return;
        }
        self.side = next_side;
        self.rebuild_preview();
    }

    fn sync_picked(&mut self, cx: &ToolContext) {
        if self.picked.is_some() && self.picked_state != Some(state(cx)) {
            self.clear_pick();
        }
        if self.last_offset.is_some() && !self.has_active_last_offset(cx) {
            self.clear_last_offset();
        }
    }

    fn clear_last_offset(&mut self) {
        self.pending_commit = None;
        self.pending_distance = None;
        self.last_offset = None;
        self.last_offset_state = None;
    }

    fn has_active_last_offset(&self, cx: &ToolContext) -> bool {
        let Some(last) = &self.last_offset else {
            return false;
        };
        let editable = cx.doc.editable();
        self.last_offset_state == Some(state(cx))
            && !last.created_ids.is_empty()
            && cx.selection.objects == last.created_ids
            && last.created_ids.iter().all(|&id| {
                editable(id) && !is_in_clipping_mask(cx.doc, id) && matches!(cx.doc.node(id).map(|n| &n.kind), Some(NodeKind::Path { .. }))
            })
    }
}

impl Tool for ParallelOffsetTool {
    fn id(&self) -> &'static str {
        ID
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        self.sync_picked(cx);
        match ev.kind {
            PointerKind::Move | PointerKind::Drag => {
                if self.picked.is_some() {
                    self.hover = None;
                    self.refresh_preview(ev.pos);
                } else {
                    self.hover = pick_curve_at(cx.doc, cx.isolation, ev.pos, reach(cx));
                }
                vec![]
            }
            PointerKind::Down => {
                if let Some(picked) = self.picked.take() {
                    let side = side_for_point(&picked.source_subpath, ev.pos);
                    self.preview.clear();
                    self.preview_side = None;
                    self.picked_state = None;
                    self.hover = None;
                    self.last_offset = None;
                    self.last_offset_state = None;
                    self.pending_commit = Some(LastOffset {
                        source_subpath: picked.source_subpath,
                        side,
                        count: self.count,
                        joins: self.joins,
                        miter_limit: self.miter_limit,
                        created_ids: Vec::new(),
                    });
                    vec![
                        Action::Exec(
                            COMMAND.into(),
                            json!({
                                "id": picked.id.0,
                                "subpath": picked.subpath,
                                "distance": self.distance,
                                "side": side,
                                "count": self.count,
                                "joins": self.joins.as_str(),
                                "miterLimit": self.miter_limit,
                                "deleteOriginal": self.delete_original,
                            }),
                        ),
                        Action::Notify(CREATED_NOTIFY.into()),
                    ]
                } else if let Some(hit) = pick_curve_at(cx.doc, cx.isolation, ev.pos, reach(cx)) {
                    self.clear_last_offset();
                    self.hover = None;
                    self.preview_side = None;
                    self.picked = Some(hit);
                    self.picked_state = Some(state(cx));
                    self.refresh_preview(ev.pos);
                    vec![]
                } else {
                    self.clear_last_offset();
                    vec![]
                }
            }
            _ => vec![],
        }
    }

    fn notify(&mut self, cx: &ToolContext, what: &str) {
        match what {
            CREATED_NOTIFY => {
                if let Some(mut last) = self.pending_commit.take()
                    && !cx.selection.objects.is_empty()
                {
                    last.created_ids = cx.selection.objects.clone();
                    self.last_offset = Some(last);
                    self.last_offset_state = Some(state(cx));
                }
            }
            ADJUSTED_NOTIFY => {
                if let Some(d) = self.pending_distance.take() {
                    self.distance = d;
                }
                if let Some(last) = &mut self.last_offset
                    && !cx.selection.objects.is_empty()
                {
                    last.created_ids = cx.selection.objects.clone();
                    self.last_offset_state = Some(state(cx));
                }
            }
            _ => {}
        }
    }

    fn key(&mut self, cx: &ToolContext, key: ToolKey, mods: Mods) -> Vec<Action> {
        self.sync_picked(cx);
        match key {
            ToolKey::Escape => {
                if self.picked.is_some() {
                    self.clear_pick();
                }
                vec![]
            }
            ToolKey::Up | ToolKey::Down if !mods.ctrl && !mods.alt && !mods.cmd => {
                let delta = if key == ToolKey::Up { self.step } else { -self.step } * if mods.shift { 10.0 } else { 1.0 };
                let next_distance = (self.distance + delta).clamp(DISTANCE_RANGE.0, DISTANCE_RANGE.1);
                if (next_distance - self.distance).abs() < 1e-9 {
                    return vec![];
                }
                if self.picked.is_some() {
                    self.distance = next_distance;
                    self.rebuild_preview();
                    return vec![];
                }
                if self.has_active_last_offset(cx)
                    && let Some(last) = self.last_offset.clone()
                {
                    // Verify the new distance produces at least one curve before mutating distance.
                    if offset_subpath_copies(&last.source_subpath, next_distance * last.side, last.count, last.joins, last.miter_limit).is_empty() {
                        return vec![];
                    }
                    let Ok(source) = serde_json::to_value(&last.source_subpath) else {
                        return vec![];
                    };
                    self.pending_distance = Some(next_distance);
                    return vec![
                        Action::Exec(
                            COMMAND.into(),
                            json!({
                                "replace": last.created_ids.iter().map(|id| id.0).collect::<Vec<_>>(),
                                "source": source,
                                "distance": next_distance,
                                "side": last.side,
                                "count": last.count,
                                "joins": last.joins.as_str(),
                                "miterLimit": last.miter_limit,
                            }),
                        ),
                        Action::Notify(ADJUSTED_NOTIFY.into()),
                    ];
                }
                vec![]
            }
            _ => vec![],
        }
    }

    fn claims_key(&self, cx: &ToolContext, key: ToolKey) -> bool {
        match key {
            ToolKey::Escape => self.picked.is_some(),
            ToolKey::Up | ToolKey::Down => self.picked.is_some() || self.has_active_last_offset(cx),
            _ => false,
        }
    }

    fn claims_key_with(&self, cx: &ToolContext, key: ToolKey, mods: Mods) -> bool {
        match key {
            ToolKey::Escape => self.picked.is_some(),
            ToolKey::Up | ToolKey::Down => !mods.ctrl && !mods.alt && !mods.cmd && (self.picked.is_some() || self.has_active_last_offset(cx)),
            _ => false,
        }
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let mut out = Vec::new();
        if let Some(picked) = &self.picked {
            if self.picked_state != Some(state(cx)) {
                return out;
            }
            // Highlight picked curve as dashed amber/gold.
            out.push(Overlay::Path { path: picked.source_path.clone(), color: PICK_COLOR, width: 1.5, dashed: true });
            // Live preview of the resulting parallel offset curve(s) in crisp red (when Live Preview is on).
            if self.live_preview {
                for path in &self.preview {
                    out.push(Overlay::Path { path: path.clone(), color: PREVIEW_RED, width: 1.5, dashed: false });
                }
            }
            // Two perpendicular direction arrows (`← • →`) at the pick point.
            let len = cx.tol(ARROW_LEN_PX);
            let head = cx.tol(ARROW_HEAD_PX);
            let gap = cx.tol(2.5);
            let pos_active = self.side >= 0.0;
            let pos_dir = picked.normal;
            let neg_dir = -picked.normal;
            out.push(Overlay::Path {
                path: arrow_path(picked.at + pos_dir * gap, pos_dir, len, head),
                color: if pos_active { ARROW_BLUE } else { ARROW_DIM },
                width: if pos_active { 1.8 } else { 1.1 },
                dashed: false,
            });
            out.push(Overlay::Path {
                path: arrow_path(picked.at + neg_dir * gap, neg_dir, len, head),
                color: if !pos_active { ARROW_BLUE } else { ARROW_DIM },
                width: if !pos_active { 1.8 } else { 1.1 },
                dashed: false,
            });
            out.push(Overlay::CurvePoint { p: picked.at, color: CENTER_DOT, filled: true, size: 3.0 });
        } else if let Some(hover) = &self.hover {
            out.push(Overlay::Path { path: hover.source_path.clone(), color: PICK_COLOR, width: 1.25, dashed: true });
        }
        out
    }

    fn cursor(&self, _cx: &ToolContext, _p: Point, _mods: Mods) -> Cursor {
        Cursor::Crosshair
    }

    fn options(&self) -> Value {
        json!({
            "distance": self.distance,
            "step": self.step,
            "count": self.count,
            "side": self.side,
            "joins": self.joins.as_str(),
            "miterLimit": self.miter_limit,
            "deleteOriginal": self.delete_original,
            "livePreview": self.live_preview,
        })
    }

    fn check_option(&self, key: &str, value: &Value) -> Result<(), String> {
        match key {
            "distance" => crate::option_check::number(key, value, DISTANCE_RANGE.0, DISTANCE_RANGE.1),
            "step" => crate::option_check::number(key, value, STEP_RANGE.0, STEP_RANGE.1),
            "count" => crate::option_check::whole(key, value, u64::from(COUNT_RANGE.0), u64::from(COUNT_RANGE.1)),
            "side" => match value.as_f64() {
                Some(s) if s == 1.0 || s == -1.0 => Ok(()),
                _ => Err("`side` must be 1 or -1".into()),
            },
            "joins" => crate::option_check::one_of(key, value, &["miter", "round", "bevel"]),
            "miterLimit" => crate::option_check::number(key, value, MITER_LIMIT_RANGE.0, MITER_LIMIT_RANGE.1),
            "deleteOriginal" | "livePreview" => crate::option_check::boolean(key, value),
            _ => Err(crate::option_check::unknown(key)),
        }
    }

    fn set_option(&mut self, key: &str, value: &Value) {
        let mut preview_changed = false;
        match key {
            "distance" => {
                if let Some(d) = value.as_f64()
                    && d.is_finite()
                {
                    let next = d.clamp(DISTANCE_RANGE.0, DISTANCE_RANGE.1);
                    preview_changed = next != self.distance;
                    self.distance = next;
                }
            }
            "step" => {
                if let Some(s) = value.as_f64()
                    && s.is_finite()
                {
                    self.step = s.clamp(STEP_RANGE.0, STEP_RANGE.1);
                }
            }
            "count" => {
                if let Some(c) = value.as_u64() {
                    let next = (c as u32).clamp(COUNT_RANGE.0, COUNT_RANGE.1);
                    preview_changed = next != self.count;
                    self.count = next;
                }
            }
            "side" => {
                if let Some(s) = value.as_f64()
                    && (s == 1.0 || s == -1.0)
                {
                    preview_changed = s != self.side;
                    self.side = s;
                }
            }
            "joins" => {
                if let Some(j) = value.as_str().and_then(CornerJoin::from_key) {
                    preview_changed = j != self.joins;
                    self.joins = j;
                }
            }
            "miterLimit" => {
                if let Some(m) = value.as_f64()
                    && m.is_finite()
                {
                    let next = m.clamp(MITER_LIMIT_RANGE.0, MITER_LIMIT_RANGE.1);
                    preview_changed = next != self.miter_limit;
                    self.miter_limit = next;
                }
            }
            "deleteOriginal" => {
                if let Some(on) = value.as_bool() {
                    self.delete_original = on;
                }
            }
            "livePreview" => {
                if let Some(on) = value.as_bool() {
                    preview_changed = on != self.live_preview;
                    self.live_preview = on;
                }
            }
            _ => {}
        }
        if preview_changed {
            self.rebuild_preview();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{Anchor, FillRule, PathData, Point, SubPath};
    use vectorcraft_doc::{Document, Node, NodeKind, Selection};

    use super::*;
    use crate::testutil::{cx, paint};

    fn doc_with_line() -> (Document, NodeId) {
        let mut doc = Document::new(400.0, 400.0);
        let id = doc.alloc_id();
        let sp = SubPath::new(vec![Anchor::corner(Point::new(100.0, 50.0)), Anchor::corner(Point::new(100.0, 200.0))], false);
        let node = Node::new(id, NodeKind::Path { path: PathData::single(sp), rule: FillRule::NonZero, live: None, clipping: false, guide: false });
        Arc::make_mut(&mut doc.layers[0]).children_mut().expect("layer").push(Arc::new(node));
        (doc, id)
    }

    fn ev(kind: PointerKind, x: f64, y: f64) -> PointerEvent {
        PointerEvent { kind, pos: Point::new(x, y), mods: Mods::default(), backquote: false, pressure: 1.0, pen: None }
    }

    #[test]
    fn two_click_workflow_picks_curve_previews_and_emits_command() {
        let (doc, id) = doc_with_line();
        let (sel, p) = (Selection::default(), paint());
        let cx = cx(&doc, &sel, &p);
        let mut tool = ParallelOffsetTool::default();

        // Step 1: click on the vertical line at (100, 120) -> locks curve, emits nothing yet.
        let actions = tool.pointer(&cx, &ev(PointerKind::Down, 100.0, 120.0));
        assert!(actions.is_empty());
        assert!(tool.claims_key(&cx, ToolKey::Escape));

        // Move to the left side (x = 80) -> shows picked curve + preview + two direction arrows.
        tool.pointer(&cx, &ev(PointerKind::Move, 80.0, 120.0));
        let overlays = tool.overlays(&cx);
        assert!(overlays.len() >= 4, "expected picked curve, preview, 2 arrows, center dot; got {}", overlays.len());

        // Step 2: click on the left side -> emits addon.pathtools.parallelOffset + notify and resets for next curve.
        let actions = tool.pointer(&cx, &ev(PointerKind::Down, 80.0, 120.0));
        assert_eq!(actions.len(), 2);
        match &actions[0] {
            Action::Exec(cmd, params) => {
                assert_eq!(cmd, COMMAND);
                assert_eq!(params["id"], json!(id.0));
                assert_eq!(params["distance"], json!(DISTANCE));
                assert_eq!(params["side"], json!(1.0));
                assert_eq!(params["count"], json!(1));
                assert_eq!(params["joins"], json!("miter"));
                assert_eq!(params["deleteOriginal"], json!(false));
            }
            other => panic!("expected Exec, got {other:?}"),
        }
        assert!(matches!(&actions[1], Action::Notify(tag) if tag == CREATED_NOTIFY));
        assert!(!tool.claims_key(&cx, ToolKey::Escape), "returns to step 1 ready for next curve");
    }

    #[test]
    fn up_down_arrows_adjust_newly_created_offset_by_step() {
        let (mut doc, _id) = doc_with_line();
        let created_id = doc.alloc_id();
        let sp = SubPath::new(vec![Anchor::corner(Point::new(90.0, 50.0)), Anchor::corner(Point::new(90.0, 200.0))], false);
        let node =
            Node::new(created_id, NodeKind::Path { path: PathData::single(sp), rule: FillRule::NonZero, live: None, clipping: false, guide: false });
        Arc::make_mut(&mut doc.layers[0]).children_mut().expect("layer").push(Arc::new(node));

        let (mut sel, p) = (Selection::default(), paint());
        let cx0 = cx(&doc, &sel, &p);
        let mut tool = ParallelOffsetTool::default();

        // Pick original line and commit to the left side.
        tool.pointer(&cx0, &ev(PointerKind::Down, 100.0, 120.0));
        tool.pointer(&cx0, &ev(PointerKind::Down, 80.0, 120.0));

        // Simulate engine selecting the created offset and notifying the tool.
        sel.set([created_id]);
        let cx1 = cx(&doc, &sel, &p);
        tool.notify(&cx1, CREATED_NOTIFY);
        assert!(tool.claims_key(&cx1, ToolKey::Up));
        assert!(tool.claims_key(&cx1, ToolKey::Down));

        let actions = tool.key(&cx1, ToolKey::Up, Mods::default());
        assert_eq!(actions.len(), 2);
        match &actions[0] {
            Action::Exec(cmd, params) => {
                assert_eq!(cmd, COMMAND);
                assert_eq!(params["replace"], json!([created_id.0]));
                let d = params["distance"].as_f64().expect("distance");
                assert!((d - (DISTANCE + STEP)).abs() < 1e-6);
            }
            other => panic!("expected Exec, got {other:?}"),
        }
        assert!(matches!(&actions[1], Action::Notify(tag) if tag == ADJUSTED_NOTIFY));
        // Stored distance updates only after the engine confirms the replacement via notify.
        assert!((tool.options()["distance"].as_f64().expect("distance") - DISTANCE).abs() < 1e-6);
        tool.notify(&cx1, ADJUSTED_NOTIFY);
        assert!((tool.options()["distance"].as_f64().expect("distance") - (DISTANCE + STEP)).abs() < 1e-6);
    }

    #[test]
    fn picker_skips_clipping_masks_and_side_rejects_non_unit_values() {
        let mut doc = Document::new(400.0, 400.0);
        let clip_id = doc.alloc_id();
        let sp = SubPath::new(vec![Anchor::corner(Point::new(100.0, 50.0)), Anchor::corner(Point::new(100.0, 200.0))], false);
        let clip_node =
            Node::new(clip_id, NodeKind::Path { path: PathData::single(sp), rule: FillRule::NonZero, live: None, clipping: true, guide: false });
        Arc::make_mut(&mut doc.layers[0]).children_mut().expect("layer").push(Arc::new(clip_node));

        assert!(pick_curve_at(&doc, None, Point::new(100.0, 120.0), 10.0).is_none(), "clipping mask must not be picked");

        let tool = ParallelOffsetTool::default();
        assert!(tool.check_option("side", &json!(1)).is_ok());
        assert!(tool.check_option("side", &json!(-1)).is_ok());
        assert!(tool.check_option("side", &json!(0)).is_err());
        assert!(tool.check_option("side", &json!(2)).is_err());
    }

    #[test]
    fn escape_cancels_picked_curve() {
        let (doc, _) = doc_with_line();
        let (sel, p) = (Selection::default(), paint());
        let cx = cx(&doc, &sel, &p);
        let mut tool = ParallelOffsetTool::default();
        tool.pointer(&cx, &ev(PointerKind::Down, 100.0, 120.0));
        assert!(tool.claims_key(&cx, ToolKey::Escape));
        tool.key(&cx, ToolKey::Escape, Mods::default());
        assert!(!tool.claims_key(&cx, ToolKey::Escape));
    }
}
