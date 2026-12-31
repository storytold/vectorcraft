use std::collections::HashMap;

use craft_geom::{Point, Vec2};
use serde_json::{Value, json};
use vectorcraft_doc::connector::{Binding, Route};
use vectorcraft_doc::hit::{HitOptions, shaper_hides, shaper_hides_object};
use vectorcraft_doc::{Node, NodeId, NodeKind};

use crate::builder::{masks_around, masks_key};
use crate::select::hover_inputs;
use crate::{Action, Cursor, Mods, Overlay, PointerEvent, PointerKind, Tool, ToolContext, ToolKey};

pub const ID: &str = "smartConnector";

#[derive(Clone, Copy)]
struct End {
    at: Point,
    direction: Vec2,
    binding: Option<Binding>,
}

impl End {
    fn current(self, cx: &ToolContext) -> Option<Self> {
        let Some(binding) = self.binding else { return Some(self) };
        let scope = cx.isolation.or_else(|| cx.doc.pattern_edit.as_ref().map(|edit| edit.layer));
        if !cx.doc.is_editable(binding.object)
            || scope.is_some_and(|id| cx.doc.ancestry(binding.object).is_none_or(|ancestors| !ancestors.contains(&id)))
            || shaper_hides_object(cx.doc, binding.object, cx.isolation)
        {
            return None;
        }
        let (at, direction) = binding.resolve(cx.doc, cx.doc.node_boxes().of(cx.doc.node(binding.object)?))?;
        let hit = HitOptions { scope: cx.isolation, outline: cx.outline, skip_guides: true, ..HitOptions::default() };
        masks_around(cx.doc, binding.object, hit).contains_inclusive(at).then_some(Self { at, direction, ..self })
    }

    fn params(self) -> Value {
        self.binding.map_or_else(|| json!([self.at.x, self.at.y]), |b| json!(b))
    }
}

/// Last document and view whose usable ports were measured, ordered front to back.
struct PortTargets {
    revision: (u64, u64),
    /// The fonts, plug-ins and placed files as they were, which the box of a symbol instance depends on.
    inputs: (u64, u64),
    isolation: Option<NodeId>,
    ports: Vec<End>,
}

impl PortTargets {
    fn gather(cx: &ToolContext) -> Self {
        let (doc, inputs) = (cx.doc, hover_inputs());
        let symbols = doc.symbol_boxes();
        let editable = doc.editable();
        // Ports can be reached even where the shape paints nothing, such as an empty rectangle's center.
        let mut ports = Vec::new();
        let mut collect = |node: &Node| {
            if editable(node.id) {
                ports.extend(Binding::on_object(doc, node, &symbols).map(|(binding, at, direction)| End { at, direction, binding: Some(binding) }));
            }
        };
        if let Some(n) = cx.isolation.and_then(|id| doc.node(id)) {
            if editable(n.id) {
                walk_port_objects(n, cx.isolation, &mut collect);
            }
        } else {
            for layer in doc.layers.iter().rev().filter(|layer| doc.pattern_edit.as_ref().is_none_or(|edit| edit.layer == layer.id)) {
                walk_port_objects(layer, cx.isolation, &mut collect);
            }
        }
        Self { revision: cx.revision, inputs, isolation: cx.isolation, ports }
    }

    fn is_current(&self, cx: &ToolContext) -> bool {
        self.revision == cx.revision && self.isolation == cx.isolation && self.inputs == hover_inputs()
    }
}

fn walk_port_objects(node: &Node, scope: Option<NodeId>, collect: &mut impl FnMut(&Node)) {
    if !node.visible || node.locked || node.is_template() || node.is_ruler_guide() {
        return;
    }
    // A compound is one object outside isolation. Inside it, its own members are editable.
    match &node.kind {
        NodeKind::Path { guide: false, .. } | NodeKind::SymbolInstance { .. } => return collect(node),
        NodeKind::Compound { .. } if scope != Some(node.id) => return collect(node),
        NodeKind::Envelope { editing: false, .. } => return,
        _ => {}
    }
    let Some(children) = node.children() else { return };
    for (index, child) in children.iter().enumerate().rev() {
        if !shaper_hides(node, index, scope) {
            walk_port_objects(child, scope, collect);
        }
    }
}

#[derive(Default)]
pub(crate) struct ConnectorTool {
    start: Option<End>,
    cursor: Option<End>,
    route: Route,
    arrow: bool,
    targets: Option<PortTargets>,
}

impl ConnectorTool {
    fn snap(&mut self, cx: &ToolContext, at: Point) -> End {
        if self.targets.as_ref().is_none_or(|targets| !targets.is_current(cx)) {
            self.targets = Some(PortTargets::gather(cx));
        }
        let limit = cx.tol(11.0).powi(2);
        let hit = HitOptions { scope: cx.isolation, outline: cx.outline, skip_guides: true, ..HitOptions::default() };
        let ports = self.targets.iter().flat_map(|targets| targets.ports.iter().copied());
        let mut near: Vec<(f64, End)> = ports.map(|port| ((port.at - at).hypot2(), port)).filter(|(distance, _)| *distance <= limit).collect();
        // A stable sort keeps the front port first among those equally near.
        near.sort_by(|(a, _), (b, _)| a.total_cmp(b));
        // The shapes in one container share its masks, prepared once.
        let mut masks = HashMap::new();
        let nearest = near.into_iter().map(|(_, port)| port).find(|port| {
            port.binding.is_some_and(|binding| {
                let key = masks_key(cx.doc, binding.object, hit);
                masks.entry(key).or_insert_with(|| masks_around(cx.doc, binding.object, hit)).contains_inclusive(port.at)
            })
        });
        nearest.unwrap_or(End { at, direction: Vec2::ZERO, binding: None })
    }
}

impl Tool for ConnectorTool {
    fn id(&self) -> &'static str {
        ID
    }

    fn options(&self) -> Value {
        json!({"route":self.route,"arrow":self.arrow})
    }

    fn check_option(&self, key: &str, value: &Value) -> Result<(), String> {
        match (key, value) {
            ("route", Value::String(s)) if matches!(s.as_str(), "straight" | "curved" | "elbow") => Ok(()),
            ("route", _) => Err("Route must be straight, curved, or elbow".into()),
            ("arrow", Value::Bool(_)) => Ok(()),
            ("arrow", _) => Err("Arrow must be on or off".into()),
            _ => Err(format!("Unknown Smart Connector option `{key}`")),
        }
    }

    fn set_option(&mut self, key: &str, value: &Value) {
        match key {
            "route" => {
                if let Ok(route) = serde_json::from_value(value.clone()) {
                    self.route = route;
                }
            }
            "arrow" => {
                if let Some(arrow) = value.as_bool() {
                    self.arrow = arrow;
                }
            }
            _ => {}
        }
    }

    fn busy(&self) -> bool {
        self.start.is_some()
    }

    fn pointer(&mut self, cx: &ToolContext, ev: &PointerEvent) -> Vec<Action> {
        if !ev.pos.is_finite() {
            self.start = None;
            self.cursor = None;
            return vec![];
        }
        self.start = self.start.and_then(|start| start.current(cx));
        let end = self.snap(cx, ev.pos);
        self.cursor = Some(end);
        match ev.kind {
            PointerKind::Down => self.start = Some(end),
            PointerKind::Up => {
                if let Some(start) = self.start.take().filter(|start| start.at.distance(end.at) >= cx.tol(2.0)) {
                    return vec![Action::Exec(
                        "connector.create".into(),
                        json!({"start":start.params(),"end":end.params(),"route":self.route,"arrow":self.arrow}),
                    )];
                }
            }
            _ => {}
        }
        vec![]
    }

    fn key(&mut self, _cx: &ToolContext, key: ToolKey, _mods: Mods) -> Vec<Action> {
        if key == ToolKey::Escape {
            self.start = None;
            self.cursor = None;
        }
        vec![]
    }

    fn claims_key(&self, _cx: &ToolContext, key: ToolKey) -> bool {
        self.busy() && key == ToolKey::Escape
    }

    fn deactivate(&mut self, _cx: &ToolContext) -> Vec<Action> {
        self.start = None;
        self.cursor = None;
        self.targets = None;
        vec![]
    }

    fn overlays(&self, cx: &ToolContext) -> Vec<Overlay> {
        let Some(end) = self.cursor.and_then(|end| end.current(cx)) else { return vec![] };
        let color = cx.smart_guide_color;
        let mut overlays = Vec::new();
        let start = self.start.and_then(|start| start.current(cx));
        if let Some(start) = start {
            let path = self.route.path(start.at, end.at, start.direction, end.direction).to_bezpath();
            overlays.push(Overlay::Path { path, color, width: 1.0, dashed: false });
        }
        for point in [start, Some(end)].into_iter().flatten().filter(|p| p.binding.is_some()) {
            overlays.push(Overlay::CurvePoint { p: point.at, color, filled: true, size: 5.0 });
        }
        overlays
    }

    fn cursor(&self, _cx: &ToolContext, _p: Point, _mods: Mods) -> Cursor {
        Cursor::Crosshair
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{HELD_OUTSIDE_INPUTS, cx, doc_masked_by_a_letter, doc_with_live_rect, doc_with_masked_square, hold_outside_inputs, paint};
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::Selection;
    use vectorcraft_doc::connector::Port;

    /// The ports measured for a pointer move serve the next ones, until the fonts, plug-ins or placed files
    /// change, which can change the box of a symbol instance.
    #[test]
    fn ports_are_measured_again_after_a_change_outside_the_document() {
        let _held = hold_outside_inputs();
        let (doc, _) = doc_with_live_rect();
        let (selection, paint) = (Selection::default(), paint());
        let cx = cx(&doc, &selection, &paint);
        let mut tool = ConnectorTool::default();
        let mut bound = |inputs: u64, forget: bool| {
            HELD_OUTSIDE_INPUTS.set(Some((inputs, 0)));
            if forget && let Some(targets) = &mut tool.targets {
                targets.ports.clear();
            }
            tool.snap(&cx, Point::new(150.0, 150.0)).binding.is_some()
        };
        assert_eq!([bound(1, false), bound(1, true), bound(2, false)], [true, false, true]);
    }

    /// The end of a connector bound to a symbol instance is found again without measuring the
    /// symbol's art again.
    #[test]
    fn an_end_bound_to_a_symbol_instance_keeps_the_measurements_of_its_art() {
        let _steady = (vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global()), vectorcraft_plugins::steady::steady_plugins());
        let (mut doc, rect) = doc_with_live_rect();
        let art = doc.remove(rect).unwrap();
        doc.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Art".into(), art });
        let object = doc.alloc_id();
        let kind = NodeKind::SymbolInstance { symbol: "Art".into(), xf: craft_geom::Affine::IDENTITY };
        doc.insert(Some(doc.layers[0].id), 0, Node::new(object, kind)).unwrap();
        let (selection, paint) = (Selection::default(), paint());
        let cx = cx(&doc, &selection, &paint);
        let end = End { at: Point::ZERO, direction: Vec2::ZERO, binding: Some(Binding { object, port: Port::Center }) };
        let center = Point::new(150.0, 150.0);
        let before = vectorcraft_doc::art_boxes_measured();
        assert_eq!(end.current(&cx).unwrap().at, center);
        let first = vectorcraft_doc::art_boxes_measured();
        assert!(first > before, "the first time measures the art");
        assert_eq!(end.current(&cx).unwrap().at, center);
        assert_eq!(vectorcraft_doc::art_boxes_measured(), first, "the second time uses the kept measurements");
    }

    #[test]
    fn revision_held_start_tracks_edits_and_cancels_deleted_targets() {
        let (mut doc, object) = doc_with_live_rect();
        let selection = Selection::default();
        let paint = paint();
        let mut tool = ConnectorTool::default();
        tool.pointer(&cx(&doc, &selection, &paint), &PointerEvent::new(PointerKind::Down, 150.0, 150.0));
        doc.node_mut(object).unwrap().transform(craft_geom::Affine::translate((50.0, 0.0)), false);
        let ctx = ToolContext { revision: (1, 1), ..cx(&doc, &selection, &paint) };
        let overlays = tool.overlays(&ctx);
        let Overlay::Path { path, .. } = &overlays[0] else { panic!("missing preview") };
        assert_eq!(path.elements()[0], craft_geom::PathEl::MoveTo(Point::new(200.0, 150.0)));
        // Release at the new start must not commit a zero-length connector.
        assert!(tool.pointer(&ctx, &PointerEvent::new(PointerKind::Up, 200.0, 150.0)).is_empty());
        tool.pointer(&ctx, &PointerEvent::new(PointerKind::Down, 200.0, 150.0));
        doc.node_mut(object).unwrap().locked = true;
        let locked = ToolContext { revision: (2, 2), ..cx(&doc, &selection, &paint) };
        assert!(tool.overlays(&locked).is_empty());
        assert!(tool.pointer(&locked, &PointerEvent::new(PointerKind::Up, 300.0, 300.0)).is_empty());
        doc.node_mut(object).unwrap().locked = false;
        let ctx = ToolContext { revision: (3, 3), ..cx(&doc, &selection, &paint) };
        tool.pointer(&ctx, &PointerEvent::new(PointerKind::Down, 200.0, 150.0));
        doc.remove(object).unwrap();
        let ctx = ToolContext { revision: (4, 4), ..cx(&doc, &selection, &paint) };
        assert!(tool.pointer(&ctx, &PointerEvent::new(PointerKind::Up, 300.0, 300.0)).is_empty());
        // Free starts survive document revisions.
        tool.pointer(&ctx, &PointerEvent::new(PointerKind::Down, 20.0, 20.0));
        assert_eq!(tool.pointer(&ctx, &PointerEvent::new(PointerKind::Up, 40.0, 40.0)).len(), 1);
    }

    #[test]
    fn shaper_source_gesture_survives_only_while_the_source_is_shown() {
        use std::sync::Arc;

        let (mut doc, object) = doc_with_live_rect();
        let source = doc.remove(object).unwrap();
        let originals = doc.alloc_id();
        let shaper = doc.alloc_id();
        let mut group = Node::group(shaper, vec![Arc::new(Node::group(originals, vec![source]))]);
        group.extras_mut().shaper = Some(Box::default());
        doc.insert(Some(doc.layers[0].id), 0, group).unwrap();
        let selection = Selection::default();
        let paint = paint();
        let normal = cx(&doc, &selection, &paint);
        let construction = ToolContext { isolation: Some(originals), ..cx(&doc, &selection, &paint) };
        let down = PointerEvent::new(PointerKind::Down, 150.0, 150.0);
        let up = PointerEvent::new(PointerKind::Up, 300.0, 300.0);
        let mut tool = ConnectorTool::default();
        assert!(tool.snap(&normal, down.pos).binding.is_none());
        tool.pointer(&construction, &down);
        assert_eq!(tool.start.unwrap().binding, Some(Binding { object, port: Port::Center }));
        assert_eq!(tool.pointer(&construction, &up).len(), 1);
        tool.pointer(&construction, &down);
        assert!(tool.overlays(&normal).is_empty());
        assert!(tool.pointer(&normal, &up).is_empty());

        let isolated = ToolContext { isolation: Some(object), ..normal };
        tool.pointer(&isolated, &down);
        let actions = tool.pointer(&isolated, &up);
        let [Action::Exec(command, params)] = actions.as_slice() else { panic!("expected a connector creation command") };
        assert_eq!(command, "connector.create");
        assert_eq!(params["start"], json!(Binding { object, port: Port::Center }));
    }

    #[test]
    fn retained_start_must_still_be_in_the_view_scope() {
        let (mut doc, object) = doc_with_live_rect();
        let group = doc.alloc_id();
        doc.insert(Some(doc.layers[0].id), 0, Node::group(group, vec![])).unwrap();
        let selection = Selection::default();
        let paint = paint();
        let ctx = cx(&doc, &selection, &paint);
        let down = PointerEvent::new(PointerKind::Down, 150.0, 150.0);
        let up = PointerEvent::new(PointerKind::Up, 300.0, 300.0);
        let mut tool = ConnectorTool::default();
        tool.pointer(&ctx, &down);
        let same_scope = ToolContext { isolation: Some(object), ..cx(&doc, &selection, &paint) };
        assert_eq!(tool.pointer(&same_scope, &up).len(), 1);
        tool.pointer(&ctx, &down);
        let other_scope = ToolContext { isolation: Some(group), ..cx(&doc, &selection, &paint) };
        assert!(tool.pointer(&other_scope, &up).is_empty());
    }

    #[test]
    fn unpainted_rectangle_center_can_start_a_bound_connector() {
        let (doc, object) = doc_with_live_rect();
        let selection = Selection::default();
        let paint = paint();
        for outline in [false, true] {
            let cx = ToolContext { outline, ..cx(&doc, &selection, &paint) };
            let mut tool = ConnectorTool::default();
            tool.pointer(&cx, &PointerEvent::new(PointerKind::Down, 150.0, 150.0));
            let done = tool.pointer(&cx, &PointerEvent::new(PointerKind::Up, 240.0, 240.0));
            assert_eq!(
                done,
                vec![Action::Exec(
                    "connector.create".into(),
                    json!({
                        "start": Binding { object, port: Port::Center },
                        "end": [240.0, 240.0],
                        "route": Route::Straight,
                        "arrow": false,
                    })
                )],
                "the hollow center binds in both views"
            );
        }
    }

    #[test]
    fn connector_snaps_to_ports_within_reach_and_refreshes_after_a_change() {
        let (mut doc, object) = doc_with_live_rect();
        let mut above = doc.node(object).unwrap().clone();
        let top = doc.alloc_id();
        above.id = top;
        doc.insert(Some(doc.layers[0].id), 1, above).unwrap();
        let selection = Selection::default();
        let paint = paint();
        let mut tool = ConnectorTool::default();
        let at = Point::new(150.0, 150.0);
        let ctx = cx(&doc, &selection, &paint);
        assert_eq!(tool.snap(&ctx, at).binding, Some(Binding { object: top, port: Port::Center }), "the front object wins a tie");
        assert_eq!(tool.snap(&ctx, Point::new(175.0, 150.0)).binding, None, "the interior alone does not snap");
        doc.node_mut(top).unwrap().locked = true;
        let ctx = ToolContext { revision: (1, 1), ..cx(&doc, &selection, &paint) };
        assert_eq!(tool.snap(&ctx, at).binding, Some(Binding { object, port: Port::Center }), "a revision drops the locked front object's ports");
    }

    #[test]
    fn connector_does_not_snap_to_a_center_hidden_by_a_clip() {
        let (mut doc, _, clip, art) = doc_with_masked_square();
        let selection = Selection::default();
        let paint = paint();
        let mut tool = ConnectorTool::default();
        let at = Point::new(450.0, 450.0);
        let ctx = cx(&doc, &selection, &paint);
        assert_eq!(tool.snap(&ctx, at).binding, Some(Binding { object: art, port: Port::Center }));
        tool.pointer(&ctx, &PointerEvent::new(PointerKind::Down, at.x, at.y));
        *doc.node_mut(clip).unwrap().path_data_mut().unwrap() = shapes::rectangle(Rect::new(400.0, 400.0, 430.0, 500.0));
        let ctx = ToolContext { revision: (1, 1), ..cx(&doc, &selection, &paint) };
        assert_eq!(tool.snap(&ctx, at).binding, None, "the clipping mask now hides the center port");
        assert!(tool.overlays(&ctx).is_empty());
        assert!(tool.pointer(&ctx, &PointerEvent::new(PointerKind::Up, 550.0, 550.0)).is_empty());
    }

    /// A port in the hole of a letter that clips its shape takes no end of a connector, neither a new one
    /// nor one attached before. A port on the letter does, and so does each in Outline view.
    #[test]
    fn a_connector_reaches_the_ports_that_a_mask_of_type_shows() {
        let selection = Selection::default();
        let paint = paint();
        for on_letter in [false, true] {
            let square = |hole: Point, ink: Point| shapes::rectangle(Rect::from_center_size(if on_letter { ink } else { hole }, (60.0, 60.0)));
            let (doc, _, art, [hole, ink]) = doc_masked_by_a_letter(square);
            let at = if on_letter { ink } else { hole };
            let center = Some(Binding { object: art, port: Port::Center });
            let ctx = cx(&doc, &selection, &paint);
            let shown = if on_letter { center } else { None };
            assert_eq!(ConnectorTool::default().snap(&ctx, at).binding, shown, "on the letter: {on_letter}");
            let attached = End { at, direction: Vec2::ZERO, binding: center };
            assert_eq!(attached.current(&ctx).and_then(|end| end.binding), shown, "on the letter: {on_letter}");
            let outline = ToolContext { outline: true, ..ctx };
            assert_eq!(ConnectorTool::default().snap(&outline, at).binding, center, "Outline view has no mask");
        }
    }

    /// A connector end takes the nearest port that shows when a nearer port of the shape is hidden.
    #[test]
    fn a_connector_reaches_past_a_hidden_port_to_one_that_shows() {
        let from_ink = |hole: Point, ink: Point| shapes::rectangle(Rect::from_center_size(hole, (2.0 * (hole.x - ink.x), 20.0)));
        let (doc, _, art, [hole, _]) = doc_masked_by_a_letter(from_ink);
        let (selection, paint) = (Selection::default(), paint());
        // Zoomed out, all the ports are in reach. The center, the top and the bottom are in the hole.
        let ctx = ToolContext { zoom: 0.05, ..cx(&doc, &selection, &paint) };
        let near_center = hole - Vec2::new(5.0, 0.0);
        assert_eq!(ConnectorTool::default().snap(&ctx, near_center).binding, Some(Binding { object: art, port: Port::Left }));
    }

    #[test]
    fn review_clipping_boundary_ports_snap_but_outside_ports_do_not() {
        let (mut doc, _, _, art) = doc_with_masked_square();
        *doc.node_mut(art).unwrap().path_data_mut().unwrap() = shapes::rectangle(Rect::new(400.0, 400.0, 500.0, 500.0));
        let selection = Selection::default();
        let paint = paint();
        let mut tool = ConnectorTool::default();
        for at in [Point::new(500.0, 450.0), Point::new(450.0, 500.0), Point::new(450.0, 450.0)] {
            assert!(tool.snap(&cx(&doc, &selection, &paint), at).binding.is_some(), "{at:?}");
        }
        *doc.node_mut(art).unwrap().path_data_mut().unwrap() = shapes::rectangle(Rect::new(400.0, 400.0, 540.0, 500.0));
        let ctx = ToolContext { revision: (2, 2), ..cx(&doc, &selection, &paint) };
        assert!(tool.snap(&ctx, Point::new(540.0, 450.0)).binding.is_none());
    }

    #[test]
    fn review_envelope_ports_follow_content_edit_visibility() {
        use craft_geom::Affine;
        use std::sync::Arc;
        use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions, grid_points};
        let (mut doc, object) = doc_with_live_rect();
        let rect = doc.node(object).unwrap().clone();
        doc.remove(object).unwrap();
        let id = doc.alloc_id();
        let kind = EnvelopeKind::Mesh { rows: 1, cols: 1, points: grid_points(Rect::new(300.0, 300.0, 400.0, 400.0), 1, 1), handles: vec![] };
        doc.insert(
            Some(doc.layers[0].id),
            0,
            Node::new(
                id,
                NodeKind::Envelope {
                    content: vec![Arc::new(rect)],
                    kind: Box::new(kind),
                    fidelity: 50.0,
                    editing: false,
                    options: EnvelopeOptions::NEW,
                    frame: Box::new(Affine::IDENTITY),
                },
            ),
        )
        .unwrap();
        let selection = Selection::default();
        let paint = paint();
        let mut tool = ConnectorTool::default();
        assert!(tool.snap(&cx(&doc, &selection, &paint), Point::new(150.0, 150.0)).binding.is_none());
        let isolated = ToolContext { isolation: Some(object), ..cx(&doc, &selection, &paint) };
        assert!(tool.snap(&isolated, Point::new(150.0, 150.0)).binding.is_none());
        if let NodeKind::Envelope { editing, .. } = &mut doc.node_mut(id).unwrap().kind {
            *editing = true;
        }
        let ctx = ToolContext { revision: (1, 1), ..cx(&doc, &selection, &paint) };
        assert!(tool.snap(&ctx, Point::new(150.0, 150.0)).binding.is_some());
        let isolated = ToolContext { isolation: Some(object), ..ctx };
        assert!(tool.snap(&isolated, Point::new(150.0, 150.0)).binding.is_some());
        let rect = doc.node(object).unwrap().clone();
        *doc.node_mut(id).unwrap() = Node::group(id, vec![Arc::new(rect)]);
        let isolated = ToolContext { revision: (3, 3), isolation: Some(object), ..cx(&doc, &selection, &paint) };
        assert!(tool.snap(&isolated, Point::new(150.0, 150.0)).binding.is_some(), "ordinary group isolation retains ports");
    }
}
