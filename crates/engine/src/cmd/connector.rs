use std::sync::Arc;

use craft_geom::{PathData, Point, Vec2};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::connector::{Binding, Connector, Route};
use vectorcraft_doc::{Appearance, Arrowhead, Document, Node, NodeId, Selection};

use super::{CommandSpec, Result, Session, bad, cmd, has_doc, switch_or};

const CREATE: &str = "connector.create";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "connector.create",
            "Smart Connector",
            ["Object"],
            None,
            "{start: [x, y] | {object, port}, end: [x, y] | {object, port}, route?: straight|curved|elbow, arrow?: bool} draws a connector between free points or ports (top, right, bottom, left, center) on editable shapes and symbols. The path follows the bound objects until an endpoint is moved directly or its object is removed → {id}",
            has_doc,
            create
        ),
        cmd!(
            query "connector.get",
            "Smart Connector Info",
            [],
            None,
            "{id} reports a connector's route, endpoints and attached ports → {id, route, start, end, points}",
            has_doc,
            get
        ),
    ]
}

fn ends(path: &PathData) -> Option<[Point; 2]> {
    let [part] = path.subpaths.as_slice() else { return None };
    if part.closed || part.anchors.len() < 2 {
        return None;
    }
    Some([part.anchors.first()?.p, part.anchors.last()?.p])
}

fn endpoint(doc: &Document, p: &Value, key: &str) -> Result<(Option<Binding>, Point, Vec2)> {
    let value = p.get(key).ok_or_else(|| bad(CREATE, format!("Missing `{key}` endpoint")))?;
    if let Some(coords) = value.as_array() {
        let [x, y] = coords.as_slice() else { return Err(bad(CREATE, "A free endpoint takes two coordinates")) };
        let point = x.as_f64().zip(y.as_f64()).map(|(x, y)| Point::new(x, y)).filter(|p| p.is_finite());
        return point.map(|point| (None, point, Vec2::ZERO)).ok_or_else(|| bad(CREATE, "Endpoint coordinates must be finite numbers"));
    }
    let bind: Binding = serde_json::from_value(value.clone()).map_err(|e| bad(CREATE, format!("Invalid `{key}` endpoint: {e}")))?;
    if !doc.is_editable(bind.object) {
        return Err(bad(CREATE, "An endpoint needs an editable shape or symbol"));
    }
    let (point, direction) = bind.resolve(doc, &doc.symbol_boxes()).ok_or_else(|| bad(CREATE, "The selected artwork has no connector ports"))?;
    Ok((Some(bind), point, direction))
}

fn create(s: &mut Session, p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let (start, a, a_dir) = endpoint(&st.doc, p, "start")?;
    let (end, b, b_dir) = endpoint(&st.doc, p, "end")?;
    if a == b {
        return Err(bad(CREATE, "The endpoints must be at different positions"));
    }
    let route = match p.get("route") {
        Some(route) => serde_json::from_value(route.clone()).map_err(|_| bad(CREATE, "Route must be straight, curved or elbow"))?,
        None => Route::Straight,
    };
    let parent = st.target_parent_for_path()?;
    let stroke = if s.paint.stroke.is_none() { Paint::solid(Color::BLACK) } else { s.paint.stroke.clone() };
    let mut appearance = Appearance::basic(Paint::None, stroke, s.paint.stroke_width.max(1.0));
    if switch_or(p, "arrow", false, CREATE)?
        && let Some(stroke) = appearance.stroke_mut()
    {
        stroke.end_arrow = Some(Arrowhead::Triangle);
    }
    let id = s.edit("Smart Connector", |doc, selection| {
        let id = doc.alloc_id();
        let mut node = Node::path(id, route.path(a, b, a_dir, b_dir), appearance);
        node.extras_mut().connector = Some(Connector { route, start, end });
        doc.insert(parent, usize::MAX, node)?;
        selection.set([id]);
        Ok(id)
    })?;
    Ok(json!({"id": id}))
}

fn get(s: &mut Session, p: &Value) -> Result<Value> {
    const GET: &str = "connector.get";
    let id = p.get("id").and_then(Value::as_u64).map(NodeId).ok_or_else(|| bad(GET, "Missing connector id"))?;
    let node = s.doc()?.doc.node(id).ok_or_else(|| bad(GET, "Unknown connector"))?;
    let c = node.extras().connector.ok_or_else(|| bad(GET, "The object is not a smart connector"))?;
    let points = node.path_data().and_then(ends).ok_or_else(|| bad(GET, "The connector has no endpoints"))?.map(|p| [p.x, p.y]);
    Ok(json!({"id":id,"route":c.route,"start":c.start,"end":c.end,"points":points}))
}

/// Keep updates in the same history step as the edit that moved a bound object. An ordinary
/// anchor edit can detach one end; unrelated edits leave the connector's geometry alone.
/// Returns the document before rerouting so that dependent art can follow the changed paths.
pub(crate) fn refresh(doc: &mut Arc<Document>, prior_edit: Option<(&Document, &Selection)>, selection: &mut Selection) -> Option<Arc<Document>> {
    if !doc.connectors {
        return None;
    }
    let mut pending = Vec::new();
    let mut any = false;
    let boxes = doc.symbol_boxes();
    doc.walk(|node| {
        let Some(mut connector) = node.extras().connector else { return };
        let Some(path) = node.path_data() else {
            pending.push((node.id, None));
            return;
        };
        let Some([a, b]) = ends(path) else {
            pending.push((node.id, None));
            return;
        };
        any = true;
        if let Some((before, selected)) = prior_edit
            && let Some(old) = before.node(node.id)
            && old.extras().connector == Some(connector)
            && let Some(old_path) = old.path_data()
            && let Some([old_a, old_b]) = ends(old_path)
            && let Some(anchors) = selected.anchors.get(&node.id)
        {
            if a != old_a && anchors.contains(&(0, 0)) {
                connector.start = None;
            }
            if b != old_b && anchors.contains(&(0, old_path.subpaths[0].anchors.len() - 1)) {
                connector.end = None;
            }
        }
        let start = connector.start.and_then(|b| b.resolve(doc, &boxes));
        let end = connector.end.and_then(|b| b.resolve(doc, &boxes));
        connector.start = connector.start.filter(|_| start.is_some());
        connector.end = connector.end.filter(|_| end.is_some());
        let (new_a, a_dir) = start.unwrap_or((a, Vec2::ZERO));
        let (new_b, b_dir) = end.unwrap_or((b, Vec2::ZERO));
        let route = (start.is_some() || end.is_some()).then(|| connector.route.path(new_a, new_b, a_dir, b_dir));
        if node.extras().connector != Some(connector) || route.as_ref().is_some_and(|p| p != path) {
            pending.push((node.id, Some((connector, route))));
        }
    });
    drop(boxes);
    if pending.is_empty() {
        if doc.connectors != any {
            Arc::make_mut(doc).connectors = any;
        }
        return None;
    }
    let before_route = doc.clone();
    let doc = Arc::make_mut(doc);
    doc.connectors = any;
    for (id, edit) in pending {
        let Some(node) = doc.node_mut(id) else { continue };
        node.extras_mut().connector = edit.as_ref().map(|(c, _)| *c);
        if let Some((_, Some(new))) = edit
            && let Some(path) = node.path_data_mut()
        {
            if let (Some(old_last), Some(new_last)) = (last_anchor(path), last_anchor(&new))
                && old_last != new_last
            {
                if let Some(anchors) = selection.anchors.get_mut(&id)
                    && anchors.remove(&(0, old_last))
                {
                    anchors.insert((0, new_last));
                }
                if selection.key_anchor == Some((id, (0, old_last))) {
                    selection.key_anchor = Some((id, (0, new_last)));
                }
            }
            *path = new;
        }
    }
    Some(before_route)
}

fn last_anchor(path: &PathData) -> Option<usize> {
    path.subpaths.first()?.anchors.len().checked_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectorcraft_doc::connector::Port;

    #[test]
    fn a_connector_follows_its_bound_port_and_undo_restores_both() {
        for route in ["straight", "curved", "elbow"] {
            let mut session = Session::new();
            session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
            let left = session.execute("shape.rectangle", &json!({"x": 80, "y": 100, "width": 60, "height": 60})).unwrap()["id"].clone();
            let right = session.execute("shape.rectangle", &json!({"x": 340, "y": 100, "width": 60, "height": 60})).unwrap()["id"].clone();
            let id = session
                .execute(
                    "connector.create",
                    &json!({"start": {"object": left, "port": "right"}, "end": {"object": right, "port": "left"}, "route": route}),
                )
                .unwrap()["id"]
                .clone();
            let query = json!({"id": id});
            let before = session.execute("connector.get", &query).unwrap();
            assert_eq!(before["points"], json!([[140.0, 130.0], [340.0, 130.0]]), "{route}");

            session.execute("object.move", &json!({"ids": [left], "dx": 15, "dy": 20})).unwrap();
            let moved = session.execute("connector.get", &query).unwrap();
            assert_eq!(moved["points"], json!([[155.0, 150.0], [340.0, 130.0]]), "{route}");
            assert_eq!((&moved["start"], &moved["end"]), (&before["start"], &before["end"]));

            session.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(session.execute("connector.get", &query).unwrap(), before, "{route}");
        }
    }

    fn two_boxes(session: &mut Session) -> (Value, Value) {
        session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let left = session.execute("shape.rectangle", &json!({"x": 80, "y": 100, "width": 60, "height": 60})).unwrap()["id"].clone();
        let right = session.execute("shape.rectangle", &json!({"x": 340, "y": 240, "width": 60, "height": 60})).unwrap()["id"].clone();
        (left, right)
    }

    #[test]
    fn reversing_a_connector_reverses_both_live_bindings_and_undo_restores_them() {
        let mut session = Session::new();
        let (left, right) = two_boxes(&mut session);
        let id = session
            .execute(
                "connector.create",
                &json!({"start":{"object":left,"port":"bottom"},"end":{"object":right,"port":"top"},"arrow":true,"route":"elbow"}),
            )
            .unwrap()["id"]
            .clone();
        let query = json!({"id": id});
        let before = session.execute("connector.get", &query).unwrap();
        session.execute("select.set", &json!({"ids": [id]})).unwrap();
        assert_eq!(session.execute("path.reverse", &json!({})).unwrap()["changed"], 1);
        let reversed = session.execute("connector.get", &query).unwrap();
        assert_eq!(reversed["start"], before["end"]);
        assert_eq!(reversed["end"], before["start"]);
        assert_eq!(reversed["points"], json!([before["points"][1], before["points"][0]]));
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute("connector.get", &query).unwrap(), before);
    }

    #[test]
    fn a_detached_elbow_end_stays_selected_when_the_route_loses_a_corner() {
        let mut session = Session::new();
        let (left, right) = two_boxes(&mut session);
        let id = session
            .execute("connector.create", &json!({"start":{"object":left,"port":"bottom"},"end":{"object":right,"port":"top"},"route":"elbow"}))
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        let node = NodeId(id);
        session.execute("select.anchors", &json!({"id": id, "mode": "set", "anchors": [[0, 3]]})).unwrap();
        session.execute("object.move", &json!({"dx": 30, "dy": 15})).unwrap();
        let query = json!({"id": id});
        let detached = session.execute("connector.get", &query).unwrap();
        assert!(detached["end"].is_null());
        assert_eq!(detached["points"], json!([[110.0, 160.0], [400.0, 255.0]]));
        assert_eq!(session.doc().unwrap().selection.anchors.get(&node).map(|items| items.iter().copied().collect::<Vec<_>>()), Some(vec![(0, 2)]));
        session.execute("object.move", &json!({"dx": 8, "dy": 7})).unwrap();
        assert_eq!(session.execute("connector.get", &query).unwrap()["points"], json!([[110.0, 160.0], [408.0, 262.0]]));
    }

    fn attach_members(session: &mut Session, path: &Value) -> [NodeId; 2] {
        let members = [90, 280].map(|x| {
            let id = session.execute("shape.rectangle", &json!({"x": x, "y": 320, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
            NodeId(id)
        });
        session.execute("object.objectsOnPath.attach", &json!({"path": path, "ids": members.map(|id| id.0)})).unwrap();
        members
    }

    fn member_center(session: &Session, id: NodeId) -> Point {
        session.doc().unwrap().doc.bounds_of(&[id], false).unwrap().center()
    }

    #[test]
    fn objects_on_a_connector_follow_an_ordinary_port_move() {
        let mut session = Session::new();
        let (_, target) = two_boxes(&mut session);
        let path =
            session.execute("connector.create", &json!({"start": [100, 270], "end": {"object": target, "port": "right"}})).unwrap()["id"].clone();
        let [first, last] = attach_members(&mut session, &path);
        assert_eq!(member_center(&session, last), Point::new(400.0, 270.0));

        session.execute("object.move", &json!({"ids": [target], "dx": 20, "dy": 0})).unwrap();
        assert_eq!(member_center(&session, first), Point::new(100.0, 270.0));
        assert_eq!(member_center(&session, last), Point::new(420.0, 270.0));
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(member_center(&session, last), Point::new(400.0, 270.0));
        session.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(member_center(&session, last), Point::new(420.0, 270.0));
    }

    #[test]
    fn a_connector_bound_to_an_object_on_another_connector_follows_in_the_same_edit() {
        let mut session = Session::new();
        let (_, target) = two_boxes(&mut session);
        let guide =
            session.execute("connector.create", &json!({"start": [100, 270], "end": {"object": target, "port": "right"}})).unwrap()["id"].clone();
        let [first, last] = attach_members(&mut session, &guide);
        let binding = Binding { object: last, port: Port::Right };
        let wire = session.execute("connector.create", &json!({"start": [320, 220], "end": binding})).unwrap()["id"].clone();
        let query = json!({"id": wire});
        let original_wire = session.execute("connector.get", &query).unwrap();
        let original_last = member_center(&session, last);
        assert_eq!(original_wire["points"][1], json!([original_last.x + 10.0, original_last.y]));

        session.execute("object.move", &json!({"ids": [target], "dx": 20, "dy": 0})).unwrap();
        let moved_last = member_center(&session, last);
        assert_eq!(moved_last, original_last + Vec2::new(20.0, 0.0));
        assert_eq!(member_center(&session, first), Point::new(100.0, 270.0));
        let moved = session.execute("connector.get", &query).unwrap();
        assert_eq!(moved["start"], original_wire["start"]);
        assert_eq!(moved["points"][0], original_wire["points"][0]);
        assert_eq!(moved["end"], original_wire["end"]);
        assert_eq!(moved["points"][1], json!([moved_last.x + 10.0, moved_last.y]));

        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(member_center(&session, last), original_last);
        assert_eq!(session.execute("connector.get", &query).unwrap(), original_wire);
        session.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(member_center(&session, last), moved_last);
        assert_eq!(session.execute("connector.get", &query).unwrap(), moved);
    }

    #[test]
    fn a_connector_bound_to_its_own_path_member_does_not_drift_on_unrelated_edits() {
        let mut session = Session::new();
        let (unrelated, _) = two_boxes(&mut session);
        let right = session.execute("shape.rectangle", &json!({"x": 390, "y": 260, "width": 20, "height": 20})).unwrap()["id"].clone();
        let left = session.execute("shape.rectangle", &json!({"x": 90, "y": 250, "width": 20, "height": 20})).unwrap()["id"].clone();
        let wire = session
            .execute("connector.create", &json!({"start": [100, 270], "end": {"object": right, "port": "right"}}))
            .unwrap()["id"]
            .clone();
        session.execute("object.objectsOnPath.attach", &json!({"path": wire, "ids": [left, right], "pivot": 4, "rotate": 0})).unwrap();
        let query = json!({"id": wire});
        let previous = session.execute("connector.get", &query).unwrap();
        let member = NodeId(right.as_u64().unwrap());
        let center = member_center(&session, member);
        assert_eq!(previous["end"], json!({"object": right, "port": "right"}));
        for dx in [4, 6] {
            session.execute("object.move", &json!({"ids": [unrelated], "dx": dx, "dy": 0})).unwrap();
            assert_eq!(session.execute("connector.get", &query).unwrap(), previous);
            assert_eq!(member_center(&session, member), center);
        }
    }

    #[test]
    fn dependent_art_follows_a_connector_while_its_symbol_is_being_edited() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 500, "height": 400})).unwrap();
        let text = session
            .execute("text.create", &json!({"x": 32, "y": 28, "text": "words ".repeat(250), "size": 14, "area": {"width": 450, "height": 300}}))
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        let shape = session.execute("shape.rectangle", &json!({"x": 40, "y": 60, "width": 40, "height": 40})).unwrap()["id"].clone();
        session.execute("symbol.new", &json!({"name": "Source", "ids": [shape]})).unwrap();
        let instance = session.execute("symbol.place", &json!({"name": "Source", "x": 290, "y": 210})).unwrap()["id"].as_u64().unwrap();
        let binding = Binding { object: NodeId(instance), port: Port::Right };
        let id = session.execute("connector.create", &json!({"start": [100, 210], "end": binding})).unwrap()["id"].clone();
        let query = json!({"id": id});
        let source = json!({"source": {"kind": "extent", "node": id}, "options": {"units": "pt"}});
        let dimension = session.execute("dimension.create", &source).unwrap()["id"].as_u64().unwrap();
        let [_, last] = attach_members(&mut session, &id);
        let elbow = session.execute("connector.create", &json!({"start": [90, 60], "end": binding, "route": "elbow"})).unwrap()["id"].clone();
        session.execute("object.textWrap.make", &json!({"ids": [elbow], "offset": 6})).unwrap();
        let measure = |session: &Session| {
            let doc = &session.doc().unwrap().doc;
            doc.node(NodeId(dimension)).unwrap().extras().dimension.as_deref().unwrap().b
        };
        let wrap = |session: &Session| {
            let node = session.doc().unwrap().doc.node(NodeId(text)).unwrap();
            let vectorcraft_doc::NodeKind::Text(text) = &node.kind else { panic!("expected area text") };
            text.wrap.clone()
        };
        let before_measure = measure(&session);
        assert_eq!(before_measure, Point::new(310.0, 210.0));
        assert_eq!(member_center(&session, last), before_measure);
        session.execute("symbol.edit", &json!({"id": instance})).unwrap();
        let before = session.execute("connector.get", &query).unwrap()["points"][1].clone();
        let before_wrap = wrap(&session);
        assert!(!before_wrap.is_empty());
        let doc = &session.doc().unwrap().doc;
        let editing = doc.symbol_edit.as_ref().unwrap().layer;
        let art = doc.node(editing).unwrap().children().unwrap()[0].id;
        session.execute("object.scale", &json!({"ids": [art.0], "sx": 200, "sy": 100})).unwrap();
        let doc = &session.doc().unwrap().doc;
        assert!(doc.symbol_edit.is_some());
        let (port, _) = binding.resolve(doc, &doc.symbol_boxes()).unwrap();
        let expected = json!([port.x, port.y]);
        assert_ne!(expected, before);
        assert_eq!(session.execute("connector.get", &query).unwrap()["points"][1], expected);
        assert_eq!(measure(&session), port, "the dimension follows the updated connector in the same edit");
        assert_eq!(member_center(&session, last), port);
        let widened_wrap = wrap(&session);
        assert!(widened_wrap != before_wrap && !widened_wrap.is_empty());
        session.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(session.execute("connector.get", &query).unwrap()["points"][1], before);
        assert_eq!(measure(&session), before_measure);
        assert_eq!(member_center(&session, last), before_measure);
        assert_eq!(wrap(&session), before_wrap);
        session.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(measure(&session), port);
        assert_eq!(member_center(&session, last), port);
        assert_eq!(wrap(&session), widened_wrap);
    }

    #[test]
    fn shaper_art_follows_a_connector_while_its_symbol_is_being_edited() {
        let mut session = Session::new();
        session.execute("file.new", &json!({"width": 600, "height": 480})).unwrap();
        let seed = session.execute("shape.rectangle", &json!({"x": 40, "y": 60, "width": 40, "height": 40})).unwrap()["id"].clone();
        session.execute("symbol.new", &json!({"name": "Port", "ids": [seed]})).unwrap();
        let symbol = session.execute("symbol.place", &json!({"name": "Port", "x": 290, "y": 300})).unwrap()["id"].clone();
        let shape = session.execute("shape.rectangle", &json!({"x": 150, "y": 140, "width": 100, "height": 120})).unwrap()["id"].clone();
        session.execute("paint.setFill", &json!({"ids": [shape], "color": "#54c97c"})).unwrap();
        let wire = session
            .execute("connector.create", &json!({"start": [100, 100], "end": {"object": symbol, "port": "right"}, "route": "elbow"}))
            .unwrap()["id"]
            .clone();
        let shaper =
            session.execute("shaper.scribble", &json!({"ids": [shape, wire], "points": [[165, 176], [183, 184], [169, 197]]})).unwrap()["id"]
                .as_u64()
                .unwrap();
        let check_fill_edge = |session: &Session, left: f64| {
            let doc = &session.doc().unwrap().doc;
            let children = doc.node(NodeId(shaper)).unwrap().children().unwrap();
            let mut fills =
                children.iter().filter(|node| node.name.as_deref().is_some_and(|name| name.starts_with(vectorcraft_doc::shaper::FILL_PREFIX)));
            let fill = fills.next().unwrap();
            assert!(fills.next().is_none());
            let bounds = fill.geometric_bounds().unwrap();
            assert!((bounds.min_x() - left).abs() < 1e-6 && (bounds.max_x() - 250.0).abs() < 1e-6, "{bounds:?}");
        };
        session.execute("symbol.edit", &json!({"id": symbol})).unwrap();
        check_fill_edge(&session, 205.0);
        let doc = &session.doc().unwrap().doc;
        let layer = doc.symbol_edit.as_ref().unwrap().layer;
        let art = doc.node(layer).unwrap().children().unwrap()[0].id;
        session.execute("object.scale", &json!({"ids": [art.0], "sx": 200, "sy": 100})).unwrap();
        check_fill_edge(&session, 215.0);
        session.execute("edit.undo", &json!({})).unwrap();
        check_fill_edge(&session, 205.0);
        session.execute("edit.redo", &json!({})).unwrap();
        check_fill_edge(&session, 215.0);
    }
}
