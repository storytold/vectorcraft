//! Type › Fit Text to Path: text along another object's path at a distance from it, the distance and
//! tracking drags, and Break Path Text Apart.

use craft_geom::{Point, Rect, Shape};
use serde_json::{Value, json};
use vectorcraft_doc::fitted_text::{FittedPath, fitted};
use vectorcraft_doc::{Node, NodeKind, TextKind, TextObject};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use crate::*;

const FIT: &str = "type.fitTextToPath";
const DISTANCE: &str = "type.pathTextDistance";
const BREAK: &str = "type.breakPathText";

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn made(s: &mut Session, command: &str, params: Value) -> NodeId {
    NodeId(s.execute(command, &params).unwrap_or_else(|e| panic!("{command} {params}: {e}"))["id"].as_u64().unwrap())
}

/// A stroked open path from (100, 300) to (500, 300).
fn line(s: &mut Session) -> NodeId {
    let id = made(s, "path.create", json!({"d": "M100 300 L500 300"}));
    s.execute("stroke.set", &json!({"ids": [id.0], "weight": 3})).unwrap();
    id
}

fn circle(s: &mut Session) -> NodeId {
    made(s, "shape.ellipse", json!({"x": 300, "y": 200, "width": 200, "height": 200}))
}

fn words(s: &mut Session, text: &str) -> NodeId {
    made(s, "text.create", json!({"x": 40, "y": 60, "text": text, "size": 12}))
}

fn node(s: &Session, id: NodeId) -> &Node {
    s.doc().unwrap().doc.node(id).unwrap()
}

fn text(s: &Session, id: NodeId) -> &TextObject {
    let NodeKind::Text(t) = &node(s, id).kind else { panic!("not text") };
    t
}

fn record(s: &Session, id: NodeId) -> Option<FittedPath> {
    fitted(node(s, id)).map(|(_, r)| r)
}

/// The box of the path the text is set on.
fn track(s: &Session, id: NodeId) -> Rect {
    text(s, id).type_path().unwrap().to_bezpath().bounding_box()
}

/// The fractions of its path the text runs between.
fn span(s: &Session, id: NodeId) -> (f64, f64) {
    text(s, id).kind.path_span().unwrap()
}

/// Where the text's characters stand, in reading order.
fn origins(s: &Session, id: NodeId) -> Vec<Point> {
    let t = text(s, id);
    vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).glyphs.iter().map(|g| t.xf * g.origin).collect()
}

fn steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.05
}

fn error(s: &mut Session, command: &str, params: Value) -> String {
    let before = steps(s);
    let e = s.execute(command, &params).expect_err(&params.to_string()).to_string();
    assert_eq!(steps(s), before, "{params}");
    e
}

/// The text goes above the path in a group in the path's place, 10 pt off it, in one undo step. The
/// path keeps its stroke, and the text its font, size and characters.
#[test]
fn text_goes_along_a_path_in_a_group_with_it() {
    let mut s = session();
    let path = line(&mut s);
    let above = made(&mut s, "shape.rectangle", json!({"x": 700, "y": 500, "width": 10, "height": 10}));
    let id = words(&mut s, "Along");
    s.execute("text.setStyle", &json!({"ids": [id.0], "size": 18})).unwrap();
    let (looks, runs) = (node(&s, path).appearance.clone(), text(&s, id).runs.clone());
    let before = steps(&s);
    let r = s.execute(FIT, &json!({"id": id.0, "path": path.0, "distance": 10, "start": 0.25})).unwrap();
    assert_eq!((steps(&s), &r["text"], &r["path"], &r["distance"]), (before + 1, &json!(id.0), &json!(path.0), &json!(10.0)));
    let group = NodeId(r["id"].as_u64().unwrap());
    assert_eq!(s.doc().unwrap().selection.objects, [group]);
    let members: Vec<NodeId> = node(&s, group).children().unwrap().iter().map(|n| n.id).collect();
    assert_eq!(members, [path, id]);
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.position(group).unwrap().1 + 1, d.position(above).unwrap().1, "in the path's place");
    assert_eq!((&node(&s, path).appearance, &text(&s, id).runs), (&looks, &runs));
    // Up is the side the letters rise to on a path that runs to the right.
    let at = origins(&s, id);
    assert!(near(at[0].x, 200.0) && at.iter().all(|p| near(p.y, 290.0)), "{at:?}");
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(matches!(text(&s, id).kind, TextKind::Point) && s.doc().unwrap().doc.node(group).is_none());
}

/// `at` gives the distance, the subpath and the place along it, on either side of the path.
#[test]
fn a_point_places_the_text() {
    let mut s = session();
    let path = line(&mut s);
    let id = words(&mut s, "Along");
    s.execute(FIT, &json!({"id": id.0, "path": path.0, "at": [260, 275]})).unwrap();
    assert!(near(record(&s, id).unwrap().distance, 25.0) && near(origins(&s, id)[0].x, 260.0));
    let below = words(&mut s, "Below");
    let r = s.execute(FIT, &json!({"id": below.0, "path": path.0, "at": [140, 330]})).unwrap();
    assert!(near(record(&s, below).unwrap().distance, -30.0) && near(origins(&s, below)[0].y, 330.0));
    // Both follow the path in one group.
    assert_eq!(node(&s, NodeId(r["id"].as_u64().unwrap())).children().unwrap().len(), 3);
    // The part of a compound path nearest the point, for a part's id as for the whole.
    let outer = circle(&mut s);
    let inner = made(&mut s, "shape.ellipse", json!({"x": 380, "y": 280, "width": 40, "height": 40}));
    s.execute("select.set", &json!({"ids": [outer.0, inner.0]})).unwrap();
    let compound = made(&mut s, "object.compoundPath.make", json!({}));
    let round = words(&mut s, "Hole");
    let r = s.execute(FIT, &json!({"id": round.0, "path": inner.0, "at": [400, 280]})).unwrap();
    assert_eq!(r["path"], json!(compound.0));
    let b = track(&s, round);
    assert!(near(b.width(), 40.0) && near(b.height(), 40.0), "{b:?}");
    assert!(node(&s, compound).children().unwrap().len() == 2);
}

/// Text on an open path moves back from the end to fit, and longer text starts at the path's start.
#[test]
fn text_near_the_end_moves_back_and_long_text_overflows() {
    let mut s = session();
    let path = line(&mut s);
    let id = words(&mut s, "Along");
    let r = s.execute(FIT, &json!({"id": id.0, "path": path.0, "start": 0.99})).unwrap();
    assert!(r.get("overflow").is_none_or(Value::is_null), "{r}");
    let start = span(&s, id).0;
    assert!(start > 0.8 && start < 0.99, "{start}");
    let long = words(&mut s, &"many words ".repeat(20));
    let r = s.execute(FIT, &json!({"id": long.0, "path": path.0, "start": 0.5})).unwrap();
    assert!(!r["overflow"].is_null(), "{r}");
    assert_eq!(span(&s, long), (0.0, 1.0));
}

/// Area type loses its frame, keeps its paragraphs, and vertical and threaded type stay so.
#[test]
fn area_threaded_and_vertical_type_go_along_a_path() {
    let mut s = session();
    let path = circle(&mut s);
    let area = made(&mut s, "text.create", json!({"x": 20, "y": 20, "text": "One\nTwo", "size": 12, "area": {"width": 100, "height": 60}}));
    let next = made(&mut s, "text.create", json!({"x": 20, "y": 120, "text": "Rest", "size": 12, "area": {"width": 100, "height": 60}}));
    s.execute("select.set", &json!({"ids": [area.0, next.0]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    let threads = s.doc().unwrap().doc.text_threads.clone();
    assert_eq!(threads.len(), 1);
    s.execute(FIT, &json!({"id": area.0, "path": path.0, "distance": 5})).unwrap();
    let t = text(&s, area);
    assert!(matches!(t.kind, TextKind::OnPath { .. }) && t.plain_text().starts_with("One\nTwo"), "{t:?}");
    assert_eq!(s.doc().unwrap().doc.text_threads, threads);
    let vertical = words(&mut s, "Down");
    s.execute("select.set", &json!({"ids": [vertical.0]})).unwrap();
    s.execute("type.orientation.vertical", &json!({})).unwrap();
    assert!(text(&s, vertical).vertical);
    s.execute(FIT, &json!({"id": vertical.0, "path": path.0, "distance": -5})).unwrap();
    assert!(text(&s, vertical).vertical);
}

/// Text fitted again to the path it follows selects its group, as any other fit does, and a fit that
/// changes nothing adds no undo step.
#[test]
fn fitting_the_text_again_selects_its_group() {
    let mut s = session();
    let path = line(&mut s);
    let id = words(&mut s, "Again");
    let group = made(&mut s, FIT, json!({"id": id.0, "path": path.0}));
    let before = steps(&s);
    for (distance, added) in [(0, 0), (4, 1), (4, 1)] {
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        assert_eq!(made(&mut s, FIT, json!({"path": path.0, "distance": distance})), group);
        assert_eq!(s.doc().unwrap().selection.objects, [group], "{distance}");
        assert_eq!(steps(&s), before + added, "{distance}");
    }
}

/// The text runs along the path again after the path moves, turns or changes shape, with its
/// brackets at the same fractions. The text alone goes back to the path.
#[test]
fn the_text_follows_edits_of_its_path() {
    let mut s = session();
    let path = circle(&mut s);
    let id = words(&mut s, "Round");
    let group = made(&mut s, FIT, json!({"id": id.0, "path": path.0, "distance": 10, "start": 0.25}));
    let is = |s: &Session, b: Rect| {
        let t = track(s, id);
        assert!(near(t.x0, b.x0) && near(t.y0, b.y0) && near(t.x1, b.x1) && near(t.y1, b.y1), "{t:?} {b:?}");
        assert!(near(span(s, id).0, 0.25));
        assert_eq!(record(s, id).unwrap().distance, 10.0);
    };
    is(&s, Rect::new(290.0, 190.0, 510.0, 410.0));
    s.execute("object.move", &json!({"ids": [path.0], "dx": 40, "dy": 0})).unwrap();
    is(&s, Rect::new(330.0, 190.0, 550.0, 410.0));
    // Half as large about its own center: the distance stays 10 pt.
    s.execute("object.transform", &json!({"ids": [path.0], "matrix": [0.5, 0, 0, 0.5, 220, 150]})).unwrap();
    is(&s, Rect::new(380.0, 240.0, 500.0, 360.0));
    let before = origins(&s, id);
    s.execute("object.move", &json!({"ids": [id.0], "dx": 0, "dy": 80})).unwrap();
    let after = origins(&s, id);
    assert!(!before.is_empty());
    assert_eq!(after.len(), before.len());
    assert!(after.iter().zip(&before).all(|(a, b)| a.distance(*b) < 0.05));
    // The group moves whole.
    s.execute("object.move", &json!({"ids": [group.0], "dx": -80, "dy": 0})).unwrap();
    is(&s, Rect::new(300.0, 240.0, 420.0, 360.0));
}

/// Inside a circle that becomes too small the text runs on the circle, and goes back to its
/// distance when there is room again.
#[test]
fn text_without_room_runs_on_the_path_until_there_is_room() {
    let mut s = session();
    let path = circle(&mut s);
    let id = words(&mut s, "In");
    s.execute(FIT, &json!({"id": id.0, "path": path.0, "distance": -40})).unwrap();
    assert!(near(track(&s, id).width(), 120.0));
    s.execute("object.transform", &json!({"ids": [path.0], "matrix": [0.2, 0, 0, 0.2, 320, 240]})).unwrap();
    assert!(near(track(&s, id).width(), 40.0), "{:?}", track(&s, id));
    assert!(error(&mut s, DISTANCE, json!({"ids": [id.0], "distance": -40})).contains("no room"));
    s.execute("object.transform", &json!({"ids": [path.0], "matrix": [5, 0, 0, 5, -1600, -1200]})).unwrap();
    assert!(near(track(&s, id).width(), 120.0), "{:?}", track(&s, id));
}

/// Text whose path is deleted, or that leaves the group, stays where it is as type on a path.
#[test]
fn text_away_from_its_path_is_ordinary_type_on_a_path() {
    for ungroup in [false, true] {
        let mut s = session();
        let path = circle(&mut s);
        let id = words(&mut s, "Round");
        let group = made(&mut s, FIT, json!({"id": id.0, "path": path.0, "distance": 10}));
        let before = track(&s, id);
        if ungroup {
            s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
            s.execute("object.ungroup", &json!({})).unwrap();
        } else {
            s.execute("select.set", &json!({"ids": [path.0]})).unwrap();
            s.execute("edit.clear", &json!({})).unwrap();
        }
        assert!(record(&s, id).is_none() && matches!(text(&s, id).kind, TextKind::OnPath { .. }));
        assert_eq!(track(&s, id), before);
        assert!(error(&mut s, DISTANCE, json!({"ids": [id.0], "distance": 3})).contains("Fit Text to Path"));
        assert!(error(&mut s, BREAK, json!({"ids": [id.0]})).contains("Fit Text to Path"));
    }
}

/// A copy of the group follows the copy of the path, and a saved document keeps the link.
#[test]
fn copies_and_saved_documents_keep_the_link() {
    let mut s = session();
    let path = circle(&mut s);
    let id = words(&mut s, "Round");
    let group = made(&mut s, FIT, json!({"id": id.0, "path": path.0, "distance": 10}));
    s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("edit.pasteInFront", &json!({})).unwrap();
    let copy = s.doc().unwrap().selection.objects[0];
    let copied: Vec<NodeId> = node(&s, copy).children().unwrap().iter().map(|n| n.id).collect();
    assert_ne!(copied[0], path);
    assert_eq!(record(&s, copied[1]).unwrap().path, copied[0]);
    let bytes = s.execute("document.save", &json!({})).unwrap()["dataBase64"].clone();
    s.execute("document.open", &json!({"name": "again", "dataBase64": bytes})).unwrap();
    s.execute("object.move", &json!({"ids": [path.0], "dx": 40, "dy": 0})).unwrap();
    assert!(near(track(&s, id).x0, 330.0), "{:?}", track(&s, id));
    let svg = s.execute("document.export", &json!({"format": "svg"})).unwrap();
    let svg = String::from_utf8(vectorcraft_format::base64_decode(svg["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
    assert_eq!(svg.matches("<textPath").count(), 2, "{svg}");
}

/// Text that follows one path goes to another one, and the group it leaves with only a path in it
/// goes. Placed along its own path again it stays in its group.
#[test]
fn text_moves_from_one_path_to_another() {
    let mut s = session();
    let (first, second) = (line(&mut s), circle(&mut s));
    let id = words(&mut s, "Moves");
    let group = made(&mut s, FIT, json!({"id": id.0, "path": first.0}));
    let same = made(&mut s, FIT, json!({"ids": [group.0], "path": first.0, "distance": 4}));
    assert_eq!((same, record(&s, id).unwrap().distance), (group, 4.0));
    let before = steps(&s);
    let new = made(&mut s, FIT, json!({"id": id.0, "path": second.0}));
    assert_eq!(steps(&s), before + 1);
    let d = &s.doc().unwrap().doc;
    assert!(new != group && d.node(group).is_none());
    assert_eq!((d.parent_of(first), d.parent_of(id), d.parent_of(second)), (d.parent_of(new), Some(new), Some(new)));
}

/// The distance changes in one undo step, and the same distance again adds none.
#[test]
fn the_distance_changes_and_the_brackets_stay_beside_the_path() {
    let mut s = session();
    let path = line(&mut s);
    let id = words(&mut s, "Along");
    let group = made(&mut s, FIT, json!({"id": id.0, "path": path.0, "start": 0.25}));
    let before = steps(&s);
    let r = s.execute(DISTANCE, &json!({"distance": -12})).unwrap();
    assert_eq!(r, json!({"ids": [id.0], "distance": -12.0}));
    let at = origins(&s, id)[0];
    assert!(near(at.x, 200.0) && near(at.y, 312.0), "{at:?}");
    s.execute(DISTANCE, &json!({"ids": [group.0], "distance": -12})).unwrap();
    assert_eq!(steps(&s), before + 1);
    // Type on a Path Options › Flip puts the text on the other side, and it still follows there.
    s.execute("type.pathOptions", &json!({"ids": [id.0], "flip": true})).unwrap();
    s.execute("object.move", &json!({"ids": [path.0], "dx": 0, "dy": 10})).unwrap();
    assert!(origins(&s, id).iter().all(|p| near(p.y, 322.0)), "{:?}", origins(&s, id));
}

/// Breaking apart makes point type where the text began and puts both objects in the group's place.
/// A group with another text along the path, or with a look of its own, stays.
#[test]
fn break_apart_undoes_it() {
    let mut s = session();
    let path = line(&mut s);
    let id = words(&mut s, "Along");
    let group = made(&mut s, FIT, json!({"id": id.0, "path": path.0, "distance": 10, "start": 0.25}));
    let other = words(&mut s, "Other");
    s.execute(FIT, &json!({"id": other.0, "path": path.0, "distance": -20})).unwrap();
    let before = steps(&s);
    let r = s.execute(BREAK, &json!({"ids": [id.0]})).unwrap();
    assert_eq!((steps(&s), &r["texts"], &r["paths"]), (before + 1, &json!([id.0]), &json!([path.0])));
    assert!(matches!(text(&s, id).kind, TextKind::Point) && record(&s, id).is_none());
    let at = origins(&s, id)[0];
    assert!(near(at.x, 200.0) && near(at.y, 290.0), "{at:?}");
    assert!(record(&s, other).is_some() && s.doc().unwrap().doc.node(group).is_some());
    s.execute(BREAK, &json!({"ids": [group.0]})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(d.node(group).is_none() && d.parent_of(path) == Some(d.layers[0].id));
    assert_eq!(s.doc().unwrap().selection.objects.len(), 2);
    // A see-through group keeps its look.
    let group = made(&mut s, FIT, json!({"id": id.0, "path": path.0}));
    s.execute("transparency.set", &json!({"ids": [group.0], "opacity": 50})).unwrap();
    s.execute(BREAK, &json!({"ids": [group.0]})).unwrap();
    assert!(s.doc().unwrap().doc.node(group).is_some() && matches!(text(&s, id).kind, TextKind::Point));
}

#[test]
fn what_cannot_take_text_is_refused() {
    let mut s = session();
    let (path, id) = (circle(&mut s), words(&mut s, "Round"));
    let second = words(&mut s, "Two");
    let fit = |extra: Value| {
        let mut p = json!({"id": id.0, "path": path.0});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        p
    };
    for (extra, why) in [
        (json!({"distance": "far"}), "distance"),
        (json!({"start": 1.5}), "start"),
        (json!({"at": [1]}), "at"),
        (json!({"contour": 1}), "contour"),
        (json!({"contour": u64::from(u32::MAX) + 1}), "contour"),
        (json!({"distance": -150}), "no room"),
        (json!({"path": 9999}), "9999"),
        (json!({"path": second.0}), "pick a path"),
        (json!({"id": path.0}), "one text object"),
    ] {
        let e = error(&mut s, FIT, fit(extra.clone()));
        assert!(e.contains(why), "{extra}: {e}");
    }
    assert!(error(&mut s, FIT, json!({"ids": [id.0, second.0], "path": path.0})).contains("one text object"));
    assert!(error(&mut s, FIT, json!({"ids": [id.0], "distance": 4})).contains("needs `path`"));
    s.execute("object.lock", &json!({"ids": [path.0]})).unwrap();
    assert!(error(&mut s, FIT, fit(json!({}))).contains("locked"));
    s.execute("object.unlockAll", &json!({})).unwrap();
    // The text's own path is edited through the path it follows.
    s.execute(FIT, &fit(json!({"distance": 5}))).unwrap();
    assert!(error(&mut s, DISTANCE, json!({"ids": [id.0]})).contains("distance"));
    assert!(error(&mut s, DISTANCE, json!({"ids": [id.0], "distance": -150})).contains("no room"));
    let e = error(&mut s, "text.reshapePath", json!({"id": id.0, "anchors": [[0, 0]], "dx": 5, "dy": 0}));
    assert!(e.contains("follows another object's path"), "{e}");
    // Locked text stays as it is, also through its group.
    let group = s.doc().unwrap().doc.parent_of(id).unwrap();
    s.execute("object.lock", &json!({"ids": [id.0]})).unwrap();
    for ids in [id.0, group.0] {
        assert!(error(&mut s, DISTANCE, json!({"ids": [ids], "distance": 8})).contains("locked"));
        assert!(error(&mut s, BREAK, json!({"ids": [ids]})).contains("locked"));
    }
    assert_eq!(record(&s, id).unwrap().distance, 5.0);
}

/// A frame threaded after fitted text stands where it is put, not along the path.
#[test]
fn a_new_frame_of_the_thread_does_not_follow_the_path() {
    let mut s = session();
    let path = line(&mut s);
    let id = words(&mut s, "Along");
    s.execute(FIT, &json!({"id": id.0, "path": path.0, "distance": 5})).unwrap();
    let frame = made(&mut s, "text.thread.add", json!({"from": id.0, "at": [150, 500]}));
    assert!(record(&s, frame).is_none() && record(&s, id).is_some());
    let b = track(&s, frame);
    assert!(near(b.x0, 150.0) && near(b.y0, 500.0), "{b:?}");
}

/// Text whose subpath is deleted stays where it is; the others follow theirs under its new number.
#[test]
fn text_stays_with_its_subpath() {
    let mut s = session();
    let circle = |s: &mut Session, x: f64| made(s, "shape.ellipse", json!({"x": x, "y": 300, "width": 100, "height": 100}));
    let parts: Vec<u64> = [100.0, 300.0, 500.0].map(|x| circle(&mut s, x).0).to_vec();
    let compound = made(&mut s, "object.compoundPath.make", json!({"ids": parts}));
    let id = words(&mut s, "Mid");
    s.execute(FIT, &json!({"id": id.0, "path": compound.0, "at": [350, 290]})).unwrap();
    let middle = record(&s, id).unwrap().contour;
    assert!(near(track(&s, id).center().x, 350.0));
    let part = |s: &Session, x: f64| {
        node(s, compound).children().unwrap().iter().find(|c| c.geometric_bounds().unwrap().contains(Point::new(x, 350.0))).unwrap().id
    };
    let delete = |s: &mut Session, id: NodeId| {
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
    };
    let first = part(&s, 150.0);
    delete(&mut s, first);
    assert!(near(track(&s, id).center().x, 350.0), "{:?}", track(&s, id));
    let own = part(&s, 350.0);
    delete(&mut s, own);
    assert!(record(&s, id).is_none() && middle < 3);
    assert!(near(track(&s, id).center().x, 350.0));
}

#[test]
fn contour_numbers_stay_current_when_an_edit_also_rebuilds_art() {
    use vectorcraft_text::{FitAt, FontDb, fit_to_path};

    let mut s = session();
    let parts = [made(&mut s, "shape.ellipse", json!({"x": 100, "y": 300, "width": 100, "height": 100})).0, circle(&mut s).0];
    let path = made(&mut s, "object.compoundPath.make", json!({"ids": parts}));
    let removed = node(&s, path).children().unwrap()[0].id;
    let dim = made(&mut s, "dimension.create", json!({"mode": "linear", "source": {"kind": "extent", "node": removed.0}}));
    let existing = words(&mut s, "Existing");
    let group = made(&mut s, FIT, json!({"id": existing.0, "path": path.0, "contour": 1}));
    let baseline = track(&s, existing);
    let new = words(&mut s, "New");
    s.edit("Remove a contour and fit text", |d, _| {
        d.remove(removed)?;
        let NodeKind::Text(t) = &d.node(new).unwrap().kind else { panic!("text") };
        let placed = fit_to_path(FontDb::global(), t, d.node(path).unwrap(), 0, 0.0, FitAt::Fraction(0.0)).unwrap();
        d.node_mut(new).unwrap().kind = NodeKind::Text(Box::new(placed));
        d.move_node(new, Some(group), usize::MAX)?;
        Ok(())
    })
    .unwrap();
    assert!(node(&s, dim).extras().dimension.as_ref().unwrap().source.is_none());
    for id in [existing, new] {
        assert_eq!(record(&s, id).map(|r| (r.path, r.contour)), Some((path, 0)));
        assert_eq!(track(&s, id), baseline);
    }
}

fn drag(s: &mut Session, from: Point, to: Point) {
    let v = ViewInfo::default();
    for (kind, p) in [(PointerKind::Down, from), (PointerKind::Drag, to), (PointerKind::Up, to)] {
        let asked = s.pointer(&PointerEvent::new(kind, p.x, p.y).with_mods(Mods::default()), v).unwrap();
        switch(s, asked);
    }
    assert!(!s.in_interaction());
}

/// Loads the tool that `asked` names, as the window does.
fn switch(s: &mut Session, asked: Vec<UiRequest>) {
    for request in asked {
        if let UiRequest::SwitchTool(tool) = request {
            s.select_tool(&tool, ViewInfo::default()).unwrap();
        }
    }
}

/// The menu item loads the tool, a click on a path places the text and the tool before is back. A
/// drag of the text then changes its distance, and a round handle its tracking.
#[test]
fn the_tools_place_the_text_and_change_it() {
    let mut s = session();
    let v = ViewInfo::default();
    let path = circle(&mut s);
    let id = words(&mut s, "Round");
    s.select_tool("selection", v).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute(FIT, &json!({})).unwrap();
    assert_eq!(s.tool_id(), "fitTextToPath");
    let before = steps(&s);
    s.pointer(&PointerEvent::new(PointerKind::Move, 400.0, 200.0), v).unwrap();
    drag(&mut s, Point::new(400.0, 180.0), Point::new(400.0, 180.0));
    assert_eq!((s.tool_id(), steps(&s)), ("selection", before + 1));
    assert!(near(record(&s, id).unwrap().distance, 20.0) && record(&s, id).unwrap().path == path);
    // The lowest point of the "d", away from the brackets, dragged 15 pt away from the center.
    let center = Point::new(400.0, 300.0);
    let t = text(&s, id);
    let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let points = laid.glyphs[4].outline.elements().iter().filter_map(|e| e.end_point()).map(|p| t.xf * p);
    let on = points.min_by(|a, b| a.distance(center).total_cmp(&b.distance(center))).unwrap();
    let out = (on - center) / on.distance(center);
    drag(&mut s, on, on + out * 15.0);
    assert_eq!(steps(&s), before + 2);
    assert!(near(record(&s, id).unwrap().distance, 35.0), "{:?}", record(&s, id));
    assert!(near(track(&s, id).width(), 270.0));
    // Direct Selection's handle stands past the end of the text.
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.select_tool("directSelection", v).unwrap();
    let handle = s.overlays(v).into_iter().find_map(|o| if let vectorcraft_tools::Overlay::Handle { p, .. } = o { Some(p) } else { None }).unwrap();
    drag(&mut s, handle, craft_geom::Affine::rotate_about(0.1, center) * handle);
    assert_eq!(steps(&s), before + 3);
    let tracking = text(&s, id).runs[0].style.tracking;
    // 13.5 pt over five 12 pt letters.
    assert!((tracking - 225.0).abs() < 3.0, "{tracking}");
}

/// Escape leaves the text as it was and goes back to the tool before.
#[test]
fn escape_places_nothing() {
    let mut s = session();
    let v = ViewInfo::default();
    circle(&mut s);
    let id = words(&mut s, "Round");
    s.select_tool("pen", v).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute(FIT, &json!({})).unwrap();
    let before = steps(&s);
    s.pointer(&PointerEvent::new(PointerKind::Move, 400.0, 200.0), v).unwrap();
    let asked = s.tool_key(vectorcraft_tools::ToolKey::Escape, Mods::default(), v).unwrap();
    switch(&mut s, asked);
    assert_eq!((s.tool_id(), steps(&s)), ("pen", before));
    assert!(matches!(text(&s, id).kind, TextKind::Point));
}
