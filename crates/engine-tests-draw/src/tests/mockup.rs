//! Object › Mockup (#2534): artwork laid on a surface of a photo, kept editable and laid again when
//! the photo or the surface changes.

use craft_geom::{Point, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::Node;
use vectorcraft_doc::live::EnvelopeKind;
use vectorcraft_tools::{PointerEvent, PointerKind};
use vectorcraft_trace::Raster;

use crate::tests_clip::{id_of, select};
use crate::*;

/// Places a 100 × 100 picture over the square of the page whose corner is `(x, y)`.
fn place(s: &mut Session, name: &str, (x, y, side): (f64, f64, f64), pixel: impl Fn(u32, u32) -> [u8; 4]) -> NodeId {
    let png = Raster::from_fn(100, 100, pixel).encode_png();
    s.execute("file.place", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&png), "link": false})).unwrap();
    let id = s.doc().unwrap().selection.objects[0];
    s.execute("object.setBounds", &json!({"x": x, "y": y, "width": side, "height": side, "reference": 0})).unwrap();
    id
}

/// The gray of vertical folds, `deep` levels either side of the middle and `turn` radians a pixel.
fn folds(deep: f64, turn: f64) -> impl Fn(u32, u32) -> [u8; 4] {
    move |x, _| {
        let v = (128.0 + deep * (f64::from(x) * turn).sin()) as u8;
        [v, v, v, 255]
    }
}

/// A 400 × 400 photo with soft vertical folds that fills the page.
fn photo() -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let id = place(&mut s, "cloth.png", (0.0, 0.0, 400.0), folds(20.0, 0.1));
    (s, id)
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap())
}

/// A square from (100, 100) to (200, 200) laid on the photo: the photo, the square and the Mockup.
fn mockup() -> (Session, NodeId, NodeId, NodeId) {
    let (mut s, photo) = photo();
    let square = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    select(&mut s, &[photo, square]);
    let id = id_of(&s.execute("object.mockup.make", &json!({})).unwrap());
    (s, photo, square, id)
}

fn info(s: &mut Session, id: NodeId) -> Value {
    s.execute("object.mockup.info", &json!({"id": id.0})).unwrap()
}

/// The box of the artwork as the Mockup `id` bends it.
fn artwork(s: &mut Session, id: NodeId) -> Rect {
    let envelope = NodeId(info(s, id)["artwork"].as_u64().unwrap());
    s.doc().unwrap().doc.node(envelope).unwrap().geometric_bounds().unwrap()
}

/// The farthest an edge of `a` is from the same edge of `b`.
fn apart(a: Rect, b: Rect) -> f64 {
    [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].into_iter().fold(0.0, |most, d: f64| most.max(d.abs()))
}

/// Within what a bent outline is fitted to.
fn near(a: Rect, b: Rect) -> bool {
    apart(a, b) < 0.2
}

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn refused(s: &mut Session, command: &str, params: Value, reason: &str) {
    let st = s.doc().unwrap();
    let before = st.doc.clone();
    let steps = (st.history.undo.len(), st.history.redo.len());
    let error = s.execute(command, &params).unwrap_err().to_string();
    assert!(error.contains(reason), "{command}: {error}");
    let st = s.doc().unwrap();
    assert!(Arc::ptr_eq(&before, &st.doc), "{command} changed the document");
    assert_eq!((st.history.undo.len(), st.history.redo.len()), steps);
}

/// An app that reads only versions below 6 opens a mockup as a plain group: a file for it says so
/// until the mockup is released.
#[test]
fn a_save_for_earlier_apps_warns_of_a_mockup() {
    use vectorcraft_engine::cmd::fileio::MOCKUP;
    let warned = |s: &mut Session, version: u32| {
        let r = s.execute("file.saveCopy", &json!({"version": version, "preview": false, "pdfCompatible": false})).unwrap();
        r["warnings"].as_array().expect("warnings").iter().filter(|w| w.as_str().is_some_and(|w| w.contains(MOCKUP))).count()
    };
    let (mut s, _, _, id) = mockup();
    assert_eq!((warned(&mut s, 5), warned(&mut s, 6)), (1, 0));
    s.execute("object.mockup.release", &json!({"id": id.0})).unwrap();
    assert_eq!(warned(&mut s, 5), 0, "released");
}

#[test]
fn artwork_on_the_photo_stays_where_it_is_until_the_surface_changes() {
    let (mut s, _, square, id) = mockup();
    let before = artwork(&mut s, id);
    assert!(near(before, Rect::new(100.0, 100.0, 200.0, 200.0)), "{before:?}");
    let steps = undo_steps(&s);
    s.execute("object.mockup.set", &json!({"id": id.0, "corners": [[50, 50], [250, 50], [250, 250], [50, 250]]})).unwrap();
    // The surface holds the artwork with its stroke.
    let wide = artwork(&mut s, id);
    assert!(apart(wide, Rect::new(50.0, 50.0, 250.0, 250.0)) < 2.0, "{wide:?}");
    s.execute("object.mockup.set", &json!({"id": id.0, "bend": [40, 0]})).unwrap();
    assert!(artwork(&mut s, id).y1 > wide.y1 + 10.0, "the bottom edge bows down");
    assert_eq!(undo_steps(&s), steps + 2);
    let flat = s.doc().unwrap().doc.node(square).unwrap().geometric_bounds().unwrap();
    assert!(near(flat, Rect::new(100.0, 100.0, 200.0, 200.0)), "the artwork itself is unchanged: {flat:?}");
}

/// Artwork beside the photo goes to the middle of it with its own proportions.
#[test]
fn artwork_beside_the_photo_fits_the_middle_of_it() {
    let (mut s, photo) = photo();
    let wide = rect(&mut s, 500.0, 0.0, 200.0, 50.0);
    let id = id_of(&s.execute("object.mockup.make", &json!({"ids": [wide.0], "photo": photo.0})).unwrap());
    let b = artwork(&mut s, id);
    assert!((b.center().x - 200.0).abs() < 1e-3 && (b.center().y - 200.0).abs() < 1e-3, "{b:?}");
    assert!((b.width() / b.height() - 4.0).abs() < 1e-3 && b.width() < 400.0, "{b:?}");
}

/// New artwork lies on the whole surface, also when the box of the earlier artwork was kept from an object that
/// it took the place of.
#[test]
fn replaced_artwork_maps_from_its_own_box() {
    let (mut s, _, _, id) = mockup();
    let envelope = NodeId(info(&mut s, id)["artwork"].as_u64().unwrap());
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    if let Some(NodeKind::Envelope { options, .. }) = doc.node_mut(envelope).map(|n| &mut n.kind) {
        options.bounds_shift = [40.0, 0.0, 40.0, 0.0];
    }
    let square = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    s.execute("object.mockup.replaceArtwork", &json!({"id": id.0, "ids": [square.0]})).unwrap();
    let source = vectorcraft_doc::live::envelope_source(s.doc().unwrap().doc.node(envelope).unwrap()).unwrap().bounds;
    assert!(near(source, Rect::new(100.0, 100.0, 200.0, 200.0)), "{source:?}");
}

#[test]
fn making_a_mockup_and_replacing_its_artwork_require_two_dimensions() {
    let (mut s, photo) = photo();
    let lines = [(200, 100), (100, 200)].map(|(x, y)| id_of(&s.execute("shape.line", &json!({"x1": 100, "y1": 100, "x2": x, "y2": y})).unwrap()));
    let make = "object.mockup.make";
    let reason = "the artwork needs a width and a height";
    for line in lines {
        refused(&mut s, make, json!({"photo": photo.0, "ids": [line.0]}), reason);
    }
    let square = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let id = id_of(&s.execute(make, &json!({"photo": photo.0, "ids": [square.0]})).unwrap());
    for line in lines {
        refused(&mut s, "object.mockup.replaceArtwork", json!({"id": id.0, "ids": [line.0]}), reason);
    }
    // A slanted line has both, so it lies on the surface like other artwork.
    let slanted = id_of(&s.execute("shape.line", &json!({"x1": 100, "y1": 100, "x2": 200, "y2": 200})).unwrap());
    s.execute("object.mockup.replaceArtwork", &json!({"id": id.0, "ids": [slanted.0]})).unwrap();
    let b = artwork(&mut s, id);
    assert!(near(b, Rect::new(100.0, 100.0, 200.0, 200.0)), "{b:?}");
}

/// Artwork too long and thin for the surface is refused, not made thicker.
#[test]
fn artwork_too_thin_for_the_surface_is_refused() {
    let (mut s, photo, _, id) = mockup();
    let thin = rect(&mut s, 0.0, 500.0, 2000.0, 1.0);
    let reason = "at least 0.1% of the surface";
    refused(&mut s, "object.mockup.replaceArtwork", json!({"id": id.0, "ids": [thin.0]}), reason);
    s.execute("object.mockup.release", &json!({"id": id.0})).unwrap();
    refused(&mut s, "object.mockup.make", json!({"photo": photo.0, "ids": [thin.0]}), reason);
}

/// A command that changes the surface between the press on a corner handle and the first move is
/// kept: the press is dropped and records no step.
#[test]
fn a_pressed_corner_does_not_undo_a_command_that_came_before_the_drag() {
    let (mut s, _, _, id) = mockup();
    let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("selection", view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 100.0), view).unwrap();
    s.execute("object.mockup.set", &json!({"id": id.0, "corners": [[100, 100], [200, 100], [240, 230], [100, 200]]})).unwrap();
    let (changed, steps) = (info(&mut s, id), undo_steps(&s));
    for kind in [PointerKind::Drag, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 220.0, 90.0), view).unwrap();
        assert_eq!(info(&mut s, id), changed, "{kind:?}");
    }
    assert_eq!(undo_steps(&s), steps);
}

/// Another tool chosen while a handle is dragged puts the Mockup back and records no step, for a
/// corner and for the artwork.
#[test]
fn another_tool_during_a_handle_drag_puts_the_mockup_back() {
    let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    for (x, y) in [(200.0, 100.0), (150.0, 150.0)] {
        let (mut s, _, _, id) = mockup();
        s.select_tool("selection", view).unwrap();
        s.prefs.allow_snapping = false;
        s.prefs.real_time_drawing = true;
        let (before, steps) = (info(&mut s, id), undo_steps(&s));
        s.pointer(&PointerEvent::new(PointerKind::Down, x, y), view).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, x + 20.0, y - 10.0), view).unwrap();
        assert_ne!(info(&mut s, id), before, "the drag from {x}, {y} shows on the Mockup");
        s.select_tool("rectangle", view).unwrap();
        assert_eq!((info(&mut s, id), undo_steps(&s)), (before, steps), "{x}, {y}");
    }
}

/// The corners of a Mockup whose top right one is dragged through `moves`, with `edit` run after the
/// first of them.
fn corners_dragged_over(moves: &[(f64, f64)], edit: impl Fn(&mut Session, NodeId)) -> Value {
    let (mut s, _, _, id) = mockup();
    let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("selection", view).unwrap();
    s.prefs.allow_snapping = false;
    s.prefs.real_time_drawing = true;
    s.pointer(&PointerEvent::new(PointerKind::Down, 200.0, 100.0), view).unwrap();
    for (i, &(x, y)) in moves.iter().enumerate() {
        s.pointer(&PointerEvent::new(PointerKind::Drag, x, y), view).unwrap();
        if i == 0 {
            edit(&mut s, id);
        }
    }
    let (x, y) = *moves.last().unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Up, x, y), view).unwrap();
    info(&mut s, id)["corners"].clone()
}

/// A command during a corner's drag moves another corner, or the whole Mockup. The drag goes on with
/// the pressed corner alone, whether or not the pointer moves again before the release.
#[test]
fn a_corner_drag_keeps_what_a_command_changed_during_it() {
    for moves in [&[(210.0, 95.0)][..], &[(210.0, 95.0), (220.0, 90.0)]] {
        let last = json!(moves.last().unwrap());
        let corners = corners_dragged_over(moves, |s, id| {
            s.execute("object.mockup.set", &json!({"id": id.0, "corners": [[100, 100], [200, 100], [240, 230], [100, 200]]})).unwrap();
        });
        assert_eq!(corners, json!([[100.0, 100.0], last, [240.0, 230.0], [100.0, 200.0]]));
        let corners = corners_dragged_over(moves, |s, id| {
            s.execute("object.move", &json!({"ids": [id.0], "dx": -30, "dy": 10})).unwrap();
        });
        assert_eq!(corners, json!([[70.0, 110.0], last, [170.0, 210.0], [70.0, 210.0]]));
    }
}

/// A null keeps a corner of the surface. A new surface has none to keep.
#[test]
fn a_corner_given_as_null_stays() {
    let (mut s, photo) = photo();
    let square = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    let some = json!([null, [220, 90], null, null]);
    refused(&mut s, "object.mockup.make", json!({"photo": photo.0, "ids": [square.0], "corners": some}), "all four");
    let (mut s, _, _, id) = mockup();
    let (before, steps) = (info(&mut s, id), undo_steps(&s));
    s.execute("object.mockup.set", &json!({"id": id.0, "corners": [null, null, null, null]})).unwrap();
    assert_eq!((info(&mut s, id), undo_steps(&s)), (before, steps));
    s.execute("object.mockup.set", &json!({"id": id.0, "corners": some})).unwrap();
    assert_eq!(info(&mut s, id)["corners"], json!([[100.0, 100.0], [220.0, 90.0], [200.0, 200.0], [100.0, 200.0]]));
}

/// Moving the photo inside the Mockup, or the whole Mockup, takes the artwork along once.
#[test]
fn the_artwork_follows_its_photo() {
    let (mut s, photo, _, id) = mockup();
    for moved in [photo, id] {
        let before = artwork(&mut s, id);
        select(&mut s, &[moved]);
        s.execute("object.move", &json!({"dx": 30, "dy": -10})).unwrap();
        let expected = Rect::new(before.x0 + 30.0, before.y0 - 10.0, before.x1 + 30.0, before.y1 - 10.0);
        let after = artwork(&mut s, id);
        assert!(near(after, expected), "{after:?} for {before:?}");
    }
}

/// Makes the canvas infinite, so that no drawing area ends before the coordinates do → how far they reach.
fn infinite_edge(s: &mut Session) -> f64 {
    s.execute("document.setup", &json!({"canvas": "infinite"})).unwrap();
    s.doc().unwrap().doc.coord_limit()
}

#[test]
fn making_a_mockup_refuses_artwork_beyond_the_canvas() {
    let (mut s, photo) = photo();
    let edge = infinite_edge(&mut s);
    s.execute("object.move", &json!({"ids": [photo.0], "dx": edge - 500.0, "dy": 0})).unwrap();
    let square = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    refused(&mut s, "object.mockup.make", json!({"photo": photo.0, "ids": [square.0], "placement": {"x": 250}}), "artwork reaches beyond the canvas");
}

#[test]
fn rebuilding_a_mockup_refuses_artwork_beyond_the_canvas() {
    let (mut s, photo, _, id) = mockup();
    let edge = infinite_edge(&mut s);
    select(&mut s, &[photo]);
    s.execute("object.move", &json!({"dx": edge - 500.0, "dy": 0})).unwrap();
    select(&mut s, &[]);
    refused(&mut s, "object.mockup.set", json!({"id": id.0, "placement": {"x": 450}}), "artwork reaches beyond the canvas");

    // The narrow artwork fits. A wider replacement, or moving the photo alone, would push it out.
    s.execute("object.mockup.set", &json!({"id": id.0, "placement": {"x": 375, "width": 20}})).unwrap();
    let wide = rect(&mut s, 500.0, 0.0, 100.0, 20.0);
    refused(&mut s, "object.mockup.replaceArtwork", json!({"id": id.0, "ids": [wide.0]}), "artwork reaches beyond the canvas");
    select(&mut s, &[photo]);
    refused(&mut s, "object.move", json!({"dx": 75, "dy": 0}), "artwork reaches beyond the canvas");
}

#[test]
fn a_mockup_drag_keeps_its_last_place_inside_the_canvas() {
    let (mut s, photo, _, id) = mockup();
    let edge = infinite_edge(&mut s);
    select(&mut s, &[photo]);
    s.execute("object.move", &json!({"dx": edge - 500.0, "dy": 0})).unwrap();
    select(&mut s, &[id]);
    let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("selection", view).unwrap();
    s.prefs.allow_snapping = false;
    s.prefs.real_time_drawing = true;
    let center = artwork(&mut s, id).center();
    let steps = undo_steps(&s);
    s.pointer(&PointerEvent::new(PointerKind::Down, center.x, center.y), view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, edge - 150.0, center.y), view).unwrap();
    let last_good = artwork(&mut s, id);
    assert!(last_good.center().x > center.x);
    for kind in [PointerKind::Drag, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, edge - 25.0, center.y), view).unwrap();
        assert_eq!(artwork(&mut s, id), last_good);
    }
    assert_eq!(undo_steps(&s), steps + 1);
}

#[test]
fn an_edit_that_changes_nothing_or_is_refused_records_no_step() {
    let (mut s, photo, square, id) = mockup();
    let empty = s
        .edit("Empty Group", |d, _| {
            let (layer, empty) = (d.layers[0].id, d.alloc_id());
            d.insert(Some(layer), 0, vectorcraft_doc::Node::group(empty, vec![]))?;
            Ok(empty)
        })
        .unwrap();
    let (steps, at) = (undo_steps(&s), info(&mut s, id));
    s.execute("object.mockup.set", &json!({"id": id.0, "bend": at["bend"], "placement": at["placement"]})).unwrap();
    s.execute("object.mockup.relief", &json!({"id": id.0, "source": "none"})).unwrap();
    for (command, params) in [
        ("object.mockup.set", json!({"id": id.0, "corners": [[0, 0], [400, 0], [0, 400], [400, 400]]})),
        ("object.mockup.set", json!({"id": id.0, "corners": [[0, 0], [400, 0], [400, 400]]})),
        ("object.mockup.set", json!({"id": id.0, "bend": [0, 101]})),
        ("object.mockup.set", json!({"id": id.0, "placement": {"width": 0}})),
        ("object.mockup.set", json!({"id": id.0, "placement": {"angle": 5}})),
        ("object.mockup.set", json!({"id": id.0, "strength": 20})),
        ("object.mockup.relief", json!({"id": id.0, "source": "folds"})),
        ("object.mockup.relief", json!({"id": id.0, "source": "depth"})),
        ("object.mockup.relief", json!({"id": id.0, "source": "depth", "depth": square.0})),
        ("object.mockup.relief", json!({"id": id.0, "source": "photo", "depth": photo.0})),
        ("object.mockup.replaceArtwork", json!({"id": id.0, "ids": [square.0]})),
        ("object.mockup.replaceArtwork", json!({"id": id.0, "ids": [empty.0]})),
    ] {
        assert!(s.execute(command, &params).is_err(), "{command} {params}");
    }
    assert_eq!((undo_steps(&s), info(&mut s, id)), (steps, at));
}

/// `object.mockup.info` rounds the corners. Given back, they change nothing, also on a photo that was
/// stretched after they were set.
#[test]
fn the_corners_that_info_reports_change_nothing_when_they_are_set() {
    let (mut s, photo, _, id) = mockup();
    let third = 1.0 / 3.0;
    let corners = json!([[100.0 + third, 100.0], [200.0 + third, 100.0], [200.0 + third, 200.0 + third], [100.0 + third, 200.0 + third]]);
    s.execute("object.mockup.set", &json!({"id": id.0, "corners": corners, "placement": {"width": 50, "height": 20, "rotation": 30}})).unwrap();
    select(&mut s, &[photo]);
    s.execute("object.setBounds", &json!({"x": 0, "y": 0, "width": 800, "height": 400, "reference": 0})).unwrap();
    let (steps, at, lies) = (undo_steps(&s), info(&mut s, id), artwork(&mut s, id));
    s.execute("object.mockup.set", &json!({"id": id.0, "corners": at["corners"]})).unwrap();
    assert_eq!((undo_steps(&s), info(&mut s, id), artwork(&mut s, id)), (steps, at, lies));
}

/// `object.mockup.info` rounds the other settings too. Given back, they change nothing.
#[test]
fn the_settings_that_info_reports_change_nothing_when_they_are_set() {
    let (mut s, .., id) = mockup();
    s.execute("object.mockup.relief", &json!({"id": id.0, "source": "photo"})).unwrap();
    let placement = json!({"x": 160.0 / 3.0, "y": 140.0 / 3.0, "width": 200.0 / 3.0, "height": 100.0 / 3.0, "rotation": 100.0 / 7.0});
    let settings = json!({"id": id.0, "bend": [100.0 / 7.0, -100.0 / 11.0], "placement": placement, "strength": 100.0 / 3.0});
    s.execute("object.mockup.set", &settings).unwrap();
    let (steps, at) = (undo_steps(&s), info(&mut s, id));
    for setting in ["bend", "placement", "strength"] {
        let mut same = json!({"id": id.0});
        same[setting] = at[setting].clone();
        s.execute("object.mockup.set", &same).unwrap();
        assert_eq!(undo_steps(&s), steps, "{setting}");
    }
    s.execute("object.mockup.relief", &json!({"id": id.0, "source": "photo", "strength": at["strength"]})).unwrap();
    assert_eq!((undo_steps(&s), info(&mut s, id)), (steps, at));
    // A value that would be reported as the greatest bend and is past it is an error.
    s.execute("object.mockup.set", &json!({"id": id.0, "bend": [100, 0], "strength": 0})).unwrap();
    refused(&mut s, "object.mockup.set", json!({"id": id.0, "bend": [100.0000001, 0]}), "the bend must be from -100% to 100%");
}

/// The points of the mesh that lays the artwork of the Mockup `id` on its surface.
fn mesh(s: &mut Session, id: NodeId) -> Vec<Point> {
    let envelope = NodeId(info(s, id)["artwork"].as_u64().unwrap());
    let NodeKind::Envelope { kind, .. } = &s.doc().unwrap().doc.node(envelope).unwrap().kind else { panic!("an envelope") };
    let EnvelopeKind::Mesh { points, .. } = &**kind else { panic!("a mesh") };
    points.clone()
}

/// Cropping the photo leaves the artwork where it is, bent and with its relief: cut on its pixels, cut
/// again between them, and at another resolution.
#[test]
fn the_artwork_stays_when_its_photo_is_cropped() {
    let (mut s, photo, _, id) = mockup();
    s.execute("object.mockup.relief", &json!({"id": id.0, "source": "photo", "strength": 60})).unwrap();
    s.execute("object.mockup.set", &json!({"id": id.0, "bend": [20, -10], "placement": {"rotation": 15}})).unwrap();
    let (before, steps) = (mesh(&mut s, id), undo_steps(&s));
    select(&mut s, &[photo]);
    let crops = [json!({"rect": [0, 0, 200, 400]}), json!({"rect": [50, 50, 130, 310]}), json!({"rect": [90, 60, 80, 200], "ppi": 10})];
    for (i, crop) in crops.iter().enumerate() {
        s.execute("object.cropImage", crop).unwrap();
        let after = mesh(&mut s, id);
        assert_eq!((after.len(), undo_steps(&s)), (before.len(), steps + i + 1), "{crop}");
        let moved = after.iter().zip(&before).map(|(a, b)| a.distance(*b)).fold(0.0, f64::max);
        assert!(moved < 1e-4, "{crop} moved the artwork by {moved}");
    }
}

/// Settings given back as they are reported, also with the relief read again, leave the document
/// untouched. A new value beside one of them is still set.
#[test]
fn the_other_values_that_info_reports_change_nothing_when_they_are_set() {
    let (mut s, .., id) = mockup();
    let third = 100.0 / 3.0;
    s.execute("object.mockup.relief", &json!({"id": id.0, "source": "photo", "strength": third})).unwrap();
    let placement = json!({"x": 50.0 + third / 10.0, "y": 50.0 - third / 10.0, "width": third, "height": third / 2.0, "rotation": third});
    s.execute("object.mockup.set", &json!({"id": id.0, "bend": [third / 10.0, third / 20.0], "placement": placement})).unwrap();
    let (steps, at, doc) = (undo_steps(&s), info(&mut s, id), s.doc().unwrap().doc.clone());
    for (command, params) in [
        ("object.mockup.set", json!({"id": id.0, "bend": at["bend"]})),
        ("object.mockup.set", json!({"id": id.0, "placement": at["placement"]})),
        ("object.mockup.set", json!({"id": id.0, "strength": at["strength"]})),
        ("object.mockup.relief", json!({"id": id.0, "source": "photo", "strength": at["strength"]})),
    ] {
        s.execute(command, &params).unwrap();
        assert_eq!(undo_steps(&s), steps, "{command} {params}");
        assert!(Arc::ptr_eq(&doc, &s.doc().unwrap().doc), "{command} {params}");
    }
    // A value that differs in what is reported is set, and the others stay.
    s.execute("object.mockup.set", &json!({"id": id.0, "bend": [5, at["bend"][1]]})).unwrap();
    assert_eq!(undo_steps(&s), steps + 1);
    assert_eq!(info(&mut s, id)["bend"], json!([5.0, at["bend"][1]]));
}

/// A corner given as null stays, and a new Mockup needs all four.
#[test]
fn a_corner_given_as_null_stays_where_it_is() {
    let (mut s, .., id) = mockup();
    s.execute("object.mockup.set", &json!({"id": id.0, "corners": [[100, 100], [200, 100], [200, 200], [100, 200]]})).unwrap();
    s.execute("object.mockup.set", &json!({"id": id.0, "corners": [null, [230, 90], null, null]})).unwrap();
    assert_eq!(info(&mut s, id)["corners"], json!([[100.0, 100.0], [230.0, 90.0], [200.0, 200.0], [100.0, 200.0]]));
    let square = rect(&mut s, 250.0, 250.0, 50.0, 50.0);
    let corners = json!([[250, 250], null, [300, 300], [250, 300]]);
    let other = place(&mut s, "other.png", (0.0, 0.0, 400.0), folds(20.0, 0.1));
    refused(&mut s, "object.mockup.make", json!({"photo": other.0, "ids": [square.0], "corners": corners}), "all four");
}

/// A command that moves another corner while a corner is dragged is kept by the rest of the drag.
#[test]
fn a_dragged_corner_leaves_the_corner_that_a_command_moved() {
    let (mut s, .., id) = mockup();
    s.execute("object.mockup.set", &json!({"id": id.0, "corners": [[100, 100], [200, 100], [200, 200], [100, 200]]})).unwrap();
    let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("selection", view).unwrap();
    s.prefs.allow_snapping = false;
    s.prefs.real_time_drawing = true;
    let steps = undo_steps(&s);
    s.pointer(&PointerEvent::new(PointerKind::Down, 100.0, 100.0), view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 80.0, 80.0), view).unwrap();
    s.execute("object.mockup.set", &json!({"id": id.0, "corners": [[100, 100], [230, 100], [200, 200], [100, 200]]})).unwrap();
    let after = |x: f64| json!([[x, x], [230.0, 100.0], [200.0, 200.0], [100.0, 200.0]]);
    assert_eq!(info(&mut s, id)["corners"], after(80.0));
    for kind in [PointerKind::Drag, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 70.0, 70.0), view).unwrap();
        assert_eq!(info(&mut s, id)["corners"], after(70.0), "{kind:?}");
    }
    // The command and the drag are a step each.
    assert_eq!(undo_steps(&s), steps + 2);
}

/// Crop Image cuts the photo around the surface: the artwork, flat or on relief, stays in place.
#[test]
fn a_cropped_photo_leaves_the_artwork_where_it_is() {
    for relief in [false, true] {
        let (mut s, photo, _, id) = mockup();
        if relief {
            s.execute("object.mockup.relief", &json!({"id": id.0, "source": "photo", "strength": 40})).unwrap();
        }
        let (corners, before, steps) = (info(&mut s, id)["corners"].clone(), artwork(&mut s, id), undo_steps(&s));
        select(&mut s, &[photo]);
        s.execute("object.cropImage", &json!({"rect": [40, 40, 300, 300]})).unwrap();
        let bounds = s.doc().unwrap().doc.node(photo).unwrap().geometric_bounds().unwrap();
        assert!(apart(bounds, Rect::new(40.0, 40.0, 340.0, 340.0)) < 1e-6, "{bounds:?}");
        assert_eq!(info(&mut s, id)["corners"], corners, "relief: {relief}");
        let after = artwork(&mut s, id);
        assert!(apart(before, after) < 0.5, "relief: {relief}, {after:?} for {before:?}");
        assert_eq!(undo_steps(&s), steps + 1);
    }
}

/// The surface may lie off what is left of the photo by the photo's own size, and no farther.
#[test]
fn a_crop_that_leaves_the_surface_far_away_is_refused() {
    let (mut s, photo, _, id) = mockup();
    let corners = info(&mut s, id)["corners"].clone();
    select(&mut s, &[photo]);
    refused(&mut s, "object.cropImage", json!({"rect": [200, 200, 80, 80]}), "too far from what is left of its photo");
    s.execute("object.cropImage", &json!({"rect": [200, 200, 120, 120]})).unwrap();
    assert_eq!(info(&mut s, id)["corners"], corners);
}

/// The surface shapes the envelope, so its mesh points do not move on their own.
#[test]
fn a_mesh_point_of_a_mockup_is_not_moved_alone() {
    let (mut s, .., id) = mockup();
    let envelope = info(&mut s, id)["artwork"].clone();
    let (steps, before) = (undo_steps(&s), artwork(&mut s, id));
    assert!(s.execute("object.envelope.setMeshPoint", &json!({"id": envelope, "index": 0, "x": 10, "y": 10})).is_err());
    assert_eq!((undo_steps(&s), artwork(&mut s, id)), (steps, before));
}

/// The strength scales the relief, a depth picture gives one after it is deleted, and none is flat.
#[test]
fn the_artwork_follows_the_folds_or_a_depth_picture() {
    let (mut s, .., id) = mockup();
    let flat = artwork(&mut s, id);
    let depth = place(&mut s, "depth.png", (450.0, 0.0, 100.0), |x, y| {
        let far = (f64::from(x) - 30.0).hypot(f64::from(y) - 40.0) / 25.0;
        let v = (100.0 * (-far * far).exp()) as u8;
        [v, v, v, 255]
    });
    for source in [json!({"source": "photo"}), json!({"source": "depth", "depth": depth.0})] {
        let mut params = source.clone();
        params["id"] = json!(id.0);
        s.execute("object.mockup.relief", &params).unwrap();
        assert_eq!(info(&mut s, id)["strength"], 50.0);
        s.execute("object.mockup.set", &json!({"id": id.0, "strength": 100})).unwrap();
        assert!(!near(artwork(&mut s, id), flat), "{source}");
        s.execute("object.mockup.set", &json!({"id": id.0, "strength": 0})).unwrap();
        assert!(near(artwork(&mut s, id), flat), "{source}");
        s.execute("object.mockup.relief", &json!({"id": id.0, "source": "none"})).unwrap();
        let at = info(&mut s, id);
        assert_eq!(at["strength"], Value::Null);
        // What is reported can be given back, and changes nothing.
        let steps = undo_steps(&s);
        s.execute("object.mockup.set", &json!({"id": id.0, "strength": at["strength"]})).unwrap();
        assert_eq!((undo_steps(&s), info(&mut s, id)), (steps, at), "{source}");
    }
}

/// A linked picture whose file is missing shows a preview or a crossed-out tile, or nothing at all. No
/// relief is read from it: the relief the Mockup has and the undo history stay. A linked picture with
/// its own pixels beside the preview gives relief.
#[test]
fn a_linked_picture_without_its_file_gives_no_relief() {
    let (mut s, photo, _, id) = mockup();
    let depth = place(&mut s, "depth.png", (450.0, 0.0, 100.0), folds(100.0, 0.05));
    let tile = Arc::new(vectorcraft_doc::links::missing_placeholder().unwrap());
    s.edit("Link Photo", |d, _| {
        let NodeKind::Image(im) = &mut d.node_mut(photo).unwrap().kind else { panic!("{photo} is an image") };
        im.link = Some(vectorcraft_doc::LinkInfo::new("/no/such/picture.png"));
        let key = im.key.clone();
        let blob = d.images.get_mut(&key).unwrap();
        assert!(!Arc::ptr_eq(&blob.bytes, &tile));
        blob.proxy = Some(Arc::clone(&tile));
        Ok(())
    })
    .unwrap();
    s.execute("object.mockup.relief", &json!({"id": id.0, "source": "photo", "strength": 30})).unwrap();
    assert_eq!(info(&mut s, id)["strength"], 30.0);
    let mut preview = vectorcraft_doc::ImageBlob::png(vec![]);
    (preview.bytes, preview.proxy) = (Arc::clone(&tile), Some(tile));
    let unreadable = vectorcraft_doc::ImageBlob::png(vec![]);
    for (blob, reason) in [(preview, "shows its preview"), (unreadable, "pixels can't be read")] {
        s.edit("Lose Files", |d, _| {
            for image in [photo, depth] {
                let NodeKind::Image(im) = &mut d.node_mut(image).unwrap().kind else { panic!("{image} is an image") };
                im.link = Some(vectorcraft_doc::LinkInfo::new("/no/such/picture.png"));
                let key = im.key.clone();
                d.images.insert(key, blob.clone());
            }
            Ok(())
        })
        .unwrap();
        for params in [json!({"id": id.0, "source": "photo"}), json!({"id": id.0, "source": "depth", "depth": depth.0})] {
            refused(&mut s, "object.mockup.relief", params, reason);
        }
        assert_eq!(info(&mut s, id)["strength"], 30.0);
    }
}

/// Folds too sharp for the default strength get a lower one, and a strength that is asked for is
/// refused where it would fold the artwork over.
#[test]
fn sharp_folds_take_the_strength_they_can() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let photo = place(&mut s, "pleats.png", (0.0, 0.0, 400.0), folds(120.0, 0.3));
    let square = rect(&mut s, 100.0, 100.0, 200.0, 200.0);
    let id = id_of(&s.execute("object.mockup.make", &json!({"ids": [photo.0, square.0]})).unwrap());
    assert!(s.execute("object.mockup.relief", &json!({"id": id.0, "source": "photo", "strength": 100})).is_err());
    s.execute("object.mockup.relief", &json!({"id": id.0, "source": "photo"})).unwrap();
    let strength = info(&mut s, id)["strength"].as_f64().unwrap();
    assert!(strength > 0.0 && strength < 100.0, "{strength}");
}

#[test]
fn automatic_relief_refuses_to_fall_back_to_zero() {
    let (mut s, .., id) = mockup();
    let flat = place(&mut s, "flat.png", (450.0, 0.0, 100.0), |_, _| [128, 128, 128, 255]);
    let step = place(&mut s, "step.png", (550.0, 0.0, 100.0), |_, y| {
        let depth = if y < 50 { 0 } else { 255 };
        [depth, depth, depth, 255]
    });
    // A narrow diagonal surface crosses the depth step, which can turn its mesh cells over.
    s.execute("object.mockup.set", &json!({"id": id.0, "corners": [[100, 100], [250, 250], [300, 300.01], [150, 150.01]]})).unwrap();
    s.execute("object.mockup.relief", &json!({"id": id.0, "source": "depth", "depth": flat.0, "strength": 0.5})).unwrap();
    refused(
        &mut s,
        "object.mockup.relief",
        json!({"id": id.0, "source": "depth", "depth": step.0}),
        "the artwork folds over itself on this relief. Make the artwork or the bend smaller.",
    );
    s.execute("object.mockup.relief", &json!({"id": id.0, "source": "depth", "depth": step.0, "strength": 0})).unwrap();
    assert_eq!(info(&mut s, id)["strength"], 0.0);
}

/// Given by id, the Mockup and the new artwork need no selection.
#[test]
fn a_mockup_given_by_id_needs_no_selection() {
    let (mut s, photo, _, id) = mockup();
    let new = rect(&mut s, 500.0, 300.0, 40.0, 20.0);
    let replacement = rect(&mut s, 500.0, 350.0, 40.0, 20.0);
    let replace = "object.mockup.replaceArtwork";
    select(&mut s, &[]);
    assert!(s.execute("object.mockup.release", &json!({})).is_err());
    s.execute(replace, &json!({"id": id.0, "ids": [new.0]})).unwrap();

    let params = json!({"ids": [replacement.0]});
    select(&mut s, &[]);
    refused(&mut s, replace, params.clone(), "select a Mockup");
    select(&mut s, &[id]);
    s.execute(replace, &params).unwrap();

    select(&mut s, &[]);
    let ids = s.execute("object.mockup.release", &json!({"id": id.0})).unwrap()["ids"].clone();
    assert_eq!(ids, json!([photo.0, replacement.0]));
}

#[test]
fn releasing_a_mockup_keeps_hidden_artwork_hidden() {
    let (mut s, photo, square, id) = mockup();
    let envelope = NodeId(info(&mut s, id)["artwork"].as_u64().unwrap());
    s.edit("Hide Mockup Envelope", |d, _| {
        d.node_mut(envelope).unwrap().visible = false;
        Ok(())
    })
    .unwrap();

    let released = s.execute("object.mockup.release", &json!({"id": id.0})).unwrap();
    assert_eq!(released["ids"], json!([photo.0, square.0]));
    let d = &s.doc().unwrap().doc;
    assert!(d.node(photo).unwrap().visible);
    assert!(!d.node(square).unwrap().visible);
    assert_eq!(s.doc().unwrap().selection.objects, [photo]);
}

#[test]
fn releasing_a_mockup_keeps_locked_artwork_locked() {
    let (mut s, photo, square, id) = mockup();
    let envelope = NodeId(info(&mut s, id)["artwork"].as_u64().unwrap());
    s.edit("Lock Mockup Envelope", |d, _| {
        d.node_mut(envelope).unwrap().locked = true;
        Ok(())
    })
    .unwrap();

    let released = s.execute("object.mockup.release", &json!({"id": id.0})).unwrap();
    assert_eq!(released["ids"], json!([photo.0, square.0]));
    let d = &s.doc().unwrap().doc;
    assert_eq!([photo, square].map(|n| d.node(n).unwrap().locked), [false, true]);
    assert_eq!(s.doc().unwrap().selection.objects, [photo]);
}

/// Area type below a wrapped Mockup wraps around the boxes of the photo and the artwork, and around the
/// artwork's own outline after Release. When that is too much work, the artwork has no text wrap options,
/// the photo has those of the Mockup, and the reply warns about it.
#[test]
fn released_artwork_loses_a_text_wrap_past_the_work_limit() {
    use craft_geom::{PathData, SubPath};
    use vectorcraft_doc::text::{MAX_TAKEN_WRAP, MAX_WRAP_WORK};
    use vectorcraft_doc::{Appearance, Node, TextWrap};

    // Small enough to take the options of the Mockup.
    const ANCHORS: usize = MAX_TAKEN_WRAP - 1000;
    const WRAP: TextWrap = TextWrap { offset: 9.0, invert: false };

    let (mut s, photo, square, id) = mockup();
    let area = json!({"x": 0, "y": 0, "text": "word", "size": 12, "area": {"width": 60, "height": 25}});
    let text = id_of(&s.execute("text.create", &area).unwrap());
    s.edit("Add Type", |d, _| {
        let text = d.remove(text)?;
        let layer = d.default_layer();
        for _ in 0..=MAX_WRAP_WORK / ANCHORS {
            let copy = d.reid(&text);
            d.insert(layer, 0, copy)?;
        }
        Ok(())
    })
    .unwrap();
    let envelope = NodeId(info(&mut s, id)["artwork"].as_u64().unwrap());
    s.edit("Replace Artwork", |d, _| {
        d.node_mut(id).unwrap().extras_mut().wrap = Some(WRAP);
        let corners: Vec<Point> = (0..ANCHORS).map(|i| Point::new(100.0 + i as f64 * 0.005, if i % 2 == 0 { 100.0 } else { 200.0 })).collect();
        let NodeKind::Envelope { content, .. } = &mut d.node_mut(envelope).unwrap().kind else { panic!("an envelope") };
        let path = PathData::single(SubPath::polyline(&corners, true));
        *Arc::make_mut(&mut content[0]) = Node::path(square, path, Appearance::default_art());
        Ok(())
    })
    .unwrap();
    let wraps = |s: &Session, ids: [NodeId; 2]| ids.map(|id| s.doc().unwrap().doc.node(id).unwrap().extras().wrap);
    let steps = undo_steps(&s);

    let released = s.execute("object.mockup.release", &json!({"id": id.0})).unwrap();
    assert_eq!(released["ids"], json!([photo.0, square.0]));
    assert!(released["warning"].as_str().is_some_and(|warning| warning.contains("Text Wrap")), "{released}");
    assert_eq!(wraps(&s, [photo, square]), [Some(WRAP), None]);
    assert_eq!(undo_steps(&s), steps + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(wraps(&s, [id, square]), [Some(WRAP), None]);
}

/// Locked artwork is neither moved over the surface nor replaced. Release gives it back locked.
#[test]
fn locked_artwork_is_not_moved_or_replaced_and_is_released_locked() {
    let (mut s, _, square, id) = mockup();
    let new = rect(&mut s, 500.0, 300.0, 40.0, 20.0);
    let envelope = NodeId(info(&mut s, id)["artwork"].as_u64().unwrap());
    s.edit("Lock Mockup Envelope", |d, _| {
        d.node_mut(envelope).unwrap().locked = true;
        Ok(())
    })
    .unwrap();
    refused(&mut s, "object.mockup.set", json!({"id": id.0, "placement": {"x": 60}}), "locked");
    refused(&mut s, "object.mockup.replaceArtwork", json!({"id": id.0, "ids": [new.0]}), "locked");
    s.execute("object.mockup.release", &json!({"id": id.0})).unwrap();
    assert!(s.doc().unwrap().doc.node(square).unwrap().locked);
}

/// A Mockup between the other objects of a blend is released as one group, so the blend steps between
/// as many objects as before.
#[test]
fn releasing_a_mockup_in_a_blend_keeps_one_key() {
    let (mut s, photo, square, id) = mockup();
    let other = rect(&mut s, 300.0, 300.0, 20.0, 20.0);
    let blend = id_of(&s.execute("object.blend.make", &json!({"ids": [id.0, other.0], "steps": 1})).unwrap());
    let keys = |s: &Session, id: NodeId| -> Vec<NodeId> { s.doc().unwrap().doc.node(id).unwrap().children().unwrap().iter().map(|n| n.id).collect() };
    assert_eq!(keys(&s, blend), [id, other]);

    let released = s.execute("object.mockup.release", &json!({"id": id.0})).unwrap();
    let ids = keys(&s, blend);
    let [group, last] = ids[..] else { panic!("{ids:?}") };
    assert_eq!((released["ids"].clone(), last), (json!([group.0]), other));
    assert_eq!(keys(&s, group), [photo, square]);
}

/// The opacity, blend mode and effects of a Mockup itself stay on its group around the photo and the
/// artwork when it is released, also as a key of a blend.
#[test]
fn releasing_a_mockup_keeps_its_own_look() {
    for (effect, in_blend) in [(None, false), (Some("stylize.dropShadow"), false), (Some("pathfinder.add"), false), (None, true)] {
        let (mut s, photo, square, id) = mockup();
        let blend = in_blend.then(|| {
            let other = rect(&mut s, 300.0, 300.0, 20.0, 20.0);
            let made = s.execute("object.blend.make", &json!({"ids": [id.0, other.0], "steps": 1})).unwrap();
            (id_of(&made), other)
        });
        let effects: Vec<_> =
            effect.iter().map(|effect| vectorcraft_doc::Effect { id: (*effect).into(), params: json!({}), visible: true }).collect();
        s.edit("Fade Mockup", |d, _| {
            let n = d.node_mut(id).unwrap();
            // An effect alone is a look too.
            if effects.is_empty() {
                (n.opacity, n.blend) = (0.5, vectorcraft_color::BlendMode::Multiply);
            }
            n.appearance.effects = effects.clone();
            Ok(())
        })
        .unwrap();
        let what = format!("effect {effect:?}, in a blend {in_blend}");
        let before = s.doc().unwrap().doc.node(id).unwrap();
        let look = (before.opacity, before.blend);

        let released = s.execute("object.mockup.release", &json!({"id": id.0})).unwrap();
        assert_eq!(released["ids"], json!([id.0]), "{what}");
        let d = &s.doc().unwrap().doc;
        let n = d.node(id).unwrap();
        assert_eq!((n.opacity, n.blend), look, "{what}");
        assert_eq!(n.appearance.effects, effects, "{what}");
        assert!(n.extras().mockup.is_none(), "{what}");
        let parts: Vec<_> = n.children().unwrap().iter().map(|c| (c.id, c.opacity)).collect();
        assert_eq!(parts, [(photo, 1.0), (square, 1.0)], "{what}");
        if let Some((blend, other)) = blend {
            let keys: Vec<NodeId> = d.node(blend).unwrap().children().unwrap().iter().map(|n| n.id).collect();
            assert_eq!(keys, [id, other], "{what}");
        }
    }
}

/// Artwork whose envelope is locked stays locked, also in the group that keeps the envelope's
/// opacity, and artwork whose envelope is not locked stays editable.
#[test]
fn released_artwork_has_the_lock_of_its_envelope_with_any_opacity() {
    for (locked, opacity) in [(false, 1.0), (true, 1.0), (true, 0.5)] {
        let (mut s, photo, _, id) = mockup();
        let envelope = NodeId(info(&mut s, id)["artwork"].as_u64().unwrap());
        s.edit("Lock Mockup Envelope", |d, _| {
            let n = d.node_mut(envelope).unwrap();
            (n.locked, n.opacity) = (locked, opacity);
            Ok(())
        })
        .unwrap();

        let released = s.execute("object.mockup.release", &json!({"id": id.0})).unwrap();
        let ids: Vec<NodeId> = released["ids"].as_array().unwrap().iter().map(|id| NodeId(id.as_u64().unwrap())).collect();
        let d = &s.doc().unwrap().doc;
        let states: Vec<_> = ids.iter().map(|id| (*id == photo, d.node(*id).unwrap().locked)).collect();
        assert_eq!(states, [(true, false), (false, locked)], "{locked} {opacity}");
    }
}

#[test]
fn replaced_artwork_keeps_the_center_and_its_own_proportions() {
    let (mut s, photo, square, id) = mockup();
    let new = rect(&mut s, 500.0, 300.0, 40.0, 20.0);
    select(&mut s, &[id, new]);
    s.execute("object.mockup.replaceArtwork", &json!({})).unwrap();
    let b = artwork(&mut s, id);
    assert!((b.center().x - 150.0).abs() < 1e-3 && (b.center().y - 150.0).abs() < 1e-3, "{b:?}");
    assert!((b.width() / b.height() - 2.0).abs() < 1e-3, "{b:?}");
    assert!(s.doc().unwrap().doc.node(square).is_none(), "the old artwork is gone");
    // Released, the photo and the flat artwork are plain objects again.
    let ids = s.execute("object.mockup.release", &json!({"id": id.0})).unwrap()["ids"].clone();
    assert_eq!(ids, json!([photo.0, new.0]));
    let flat = s.doc().unwrap().doc.node(new).unwrap().geometric_bounds().unwrap();
    assert!((flat.width() - 40.0).abs() < 1e-3 && (flat.height() - 20.0).abs() < 1e-3, "{flat:?}");
    assert!(s.doc().unwrap().doc.node(id).is_none());
}

/// Artwork of the first shape is as large as at first after artwork of another shape, on a surface
/// three times as wide as high.
#[test]
fn artwork_replaced_and_put_back_keeps_its_size() {
    let (mut s, photo) = photo();
    let wide = rect(&mut s, 50.0, 150.0, 300.0, 100.0);
    let id = id_of(&s.execute("object.mockup.make", &json!({"ids": [photo.0, wide.0]})).unwrap());
    let first = info(&mut s, id)["placement"].clone();
    for (w, h) in [(40.0, 40.0), (60.0, 20.0)] {
        let new = rect(&mut s, 500.0, 300.0, w, h);
        s.execute("object.mockup.replaceArtwork", &json!({"id": id.0, "ids": [new.0]})).unwrap();
        let b = artwork(&mut s, id);
        assert!((b.width() / b.height() - w / h).abs() < 0.01, "{b:?}");
    }
    let back = info(&mut s, id)["placement"].clone();
    for key in ["width", "height"] {
        assert!((back[key].as_f64().unwrap() - first[key].as_f64().unwrap()).abs() < 1.0, "{key}: {first} {back}");
    }
}

/// Artwork taken out of an envelope that type wraps around still has type wrap around it in the Mockup:
/// the options go to the envelope around it there, and the envelope it leaves keeps its own.
#[test]
fn replacement_artwork_takes_the_text_wrap_of_the_envelope_it_leaves() {
    let (mut s, .., id) = mockup();
    let (new, stays) = (rect(&mut s, 500.0, 300.0, 40.0, 20.0), rect(&mut s, 560.0, 300.0, 40.0, 20.0));
    select(&mut s, &[new, stays]);
    let left = id_of(&s.execute("object.envelope.makeWithWarp", &json!({"style": "arc", "bend": 20})).unwrap());
    s.execute("object.textWrap.make", &json!({"ids": [left.0], "offset": 11})).unwrap();
    let wrap_of = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().extras().wrap;
    let wrap = wrap_of(&s, left);
    assert_eq!(wrap.map(|w| w.offset), Some(11.0));
    let around = NodeId(info(&mut s, id)["artwork"].as_u64().unwrap());
    assert_eq!([wrap_of(&s, new), wrap_of(&s, around)], [None, None]);

    s.execute("object.mockup.replaceArtwork", &json!({"id": id.0, "ids": [new.0]})).unwrap();
    assert_eq!(s.doc().unwrap().doc.parent_of(new), Some(around));
    assert_eq!([around, new, left, stays].map(|id| wrap_of(&s, id)), [wrap, None, wrap, None]);
}

/// The new artwork is not stretched with a photo that was stretched before it came.
#[test]
fn replaced_artwork_keeps_its_own_proportions_on_a_stretched_photo() {
    let (mut s, photo, _, id) = mockup();
    select(&mut s, &[photo]);
    s.execute("object.setBounds", &json!({"x": 0, "y": 0, "width": 800, "height": 400, "reference": 0})).unwrap();
    let square = rect(&mut s, 500.0, 300.0, 20.0, 20.0);
    s.execute("object.mockup.replaceArtwork", &json!({"id": id.0, "ids": [square.0]})).unwrap();
    let b = artwork(&mut s, id);
    assert!(near(b, Rect::new(250.0, 100.0, 350.0, 200.0)), "{b:?}");
}

#[test]
fn replacement_artwork_must_fit_the_mockups_intertwine_group() {
    let (mut s, _, square, id) = mockup();
    let other = rect(&mut s, 50.0, 50.0, 100.0, 100.0);
    let group = id_of(&s.execute("object.intertwine.make", &json!({"ids": [id.0, other.0]})).unwrap());
    let tile = rect(&mut s, 250.0, 250.0, 20.0, 20.0);
    let repeat = id_of(&s.execute("object.repeat.grid", &json!({"ids": [tile.0], "rows": 2, "cols": 2})).unwrap());
    let replace = "object.mockup.replaceArtwork";
    refused(&mut s, replace, json!({"id": id.0, "ids": [repeat.0]}), "a Repeat can't be intertwined");

    let new = rect(&mut s, 250.0, 300.0, 40.0, 20.0);
    s.execute(replace, &json!({"id": id.0, "ids": [new.0]})).unwrap();
    let d = &s.doc().unwrap().doc;
    let ancestors = d.ancestry(new).unwrap();
    assert!(ancestors.contains(&id) && ancestors.contains(&group));
    assert!(d.node(square).is_none());
}

#[test]
fn nested_mockup_artwork_cannot_replace_its_outer_mockups_artwork() {
    let (mut s, _, _, outer) = mockup();
    let photo = place(&mut s, "inner.png", (450.0, 0.0, 100.0), |_, _| [128, 128, 128, 255]);
    let square = rect(&mut s, 475.0, 25.0, 25.0, 25.0);
    let inner = id_of(&s.execute("object.mockup.make", &json!({"photo": photo.0, "ids": [square.0]})).unwrap());
    let envelope = NodeId(info(&mut s, outer)["artwork"].as_u64().unwrap());
    s.edit("Nest Mockup", |d, _| {
        let inner = d.node(inner).unwrap().clone();
        d.remove_many(&[inner.id])?;
        d.insert(Some(envelope), 0, inner)?;
        Ok(())
    })
    .unwrap();

    let command = "object.mockup.replaceArtwork";
    for candidate in [inner, square] {
        refused(&mut s, command, json!({"id": outer.0, "ids": [candidate.0]}), "the new artwork must be outside the Mockup");
        select(&mut s, &[candidate]);
        refused(&mut s, command, json!({"id": outer.0}), "select the new artwork too");
    }
    let outside = rect(&mut s, 500.0, 300.0, 40.0, 20.0);
    select(&mut s, &[inner, outside]);
    s.execute(command, &json!({"id": outer.0})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(d.node(inner).is_none());
    assert!(d.ancestry(outside).unwrap().contains(&outer));
}

/// Settings that can't be used, out of order corners or a surface that vanishes under the artwork,
/// leave the photo and the artwork as a plain group in a file, with a warning, and refuse a patch.
#[test]
fn settings_that_cannot_be_used_warn_in_a_file_and_refuse_a_patch() {
    let crossed = [(1.0, 0.0), (0.0, 0.0), (1.0, 1.0), (0.0, 1.0)].map(Point::from);
    let vanishing = [(0.0, 0.0), (1.0, 0.0), (0.5, 1.0), (0.0, 1.0)].map(Point::from);
    for (corners, y) in [(crossed, 0.5), (vanishing, -1.0)] {
        let (mut s, .., id) = mockup();
        let shape = artwork(&mut s, id);
        let mut broken = Document::clone(&s.doc().unwrap().doc);
        {
            let mut extras = broken.node_mut(id).unwrap().extras_mut();
            let spec = extras.mockup.as_mut().unwrap();
            (spec.corners, spec.placement.y) = (corners, y);
        }
        let file = vectorcraft_format::base64_encode(&vectorcraft_format::save(&broken, false));
        let mut opened = Session::new();
        let out = opened.execute("document.open", &json!({"name": "mug.vectorcraft", "dataBase64": file})).unwrap();
        assert_eq!(out["warnings"], json!(vectorcraft_doc::lost::Lost { mockups: 1, ..Default::default() }.notes()), "{y}");
        let group = opened.doc().unwrap().doc.node(id).unwrap();
        assert_eq!(group.extras().mockup, None);
        let children = group.children().unwrap();
        assert_eq!(children.len(), 2);
        assert!(near(children[1].geometric_bounds().unwrap(), shape), "the artwork is where the file draws it");

        // Sent with its photo and artwork, or without them to keep the ones it has.
        let whole = json!(broken.node(id).unwrap());
        let mut alone = whole.clone();
        alone["kind"].as_object_mut().unwrap().remove("children").unwrap();
        for node in [whole, alone] {
            let patch = replacing(&mut s, node);
            refused(&mut s, "document.patch", patch, "the settings of a Mockup can't be used");
        }
    }
}

/// The parameters of `document.patch` that put `node` in the place of the object with its id.
fn replacing(s: &mut Session, node: Value) -> Value {
    let base = s.execute("document.inspect", &json!({})).unwrap();
    json!({"uid": base["uid"], "revision": base["revision"], "identity": base["identity"], "replace": [node]})
}

/// A patch that sets a Mockup's surface and leaves out its photo and artwork lays the artwork on
/// that surface, as `object.mockup.set` does.
#[test]
fn a_patched_surface_moves_the_artwork() {
    let (mut s, .., id) = mockup();
    let before = mesh(&mut s, id);
    let old = json!(s.doc().unwrap().doc.node(id).unwrap());
    let corners = json!([[50, 60], [250, 50], [260, 250], [40, 240]]);
    s.execute("object.mockup.set", &json!({"id": id.0, "corners": corners})).unwrap();
    let laid = mesh(&mut s, id);
    let mut node = json!(s.doc().unwrap().doc.node(id).unwrap());
    node["kind"].as_object_mut().unwrap().remove("children").unwrap();
    let back = replacing(&mut s, old);
    s.execute("document.patch", &back).unwrap();
    assert_eq!(mesh(&mut s, id), before);
    // Locked artwork stays where it is, unless the patch may change locked objects.
    let envelope = NodeId(info(&mut s, id)["artwork"].as_u64().unwrap());
    s.edit("Lock Artwork", |d, _| {
        d.node_mut(envelope).unwrap().locked = true;
        Ok(())
    })
    .unwrap();
    let mut patch = replacing(&mut s, node);
    refused(&mut s, "document.patch", patch.clone(), "locked");
    patch["editLocked"] = json!(true);
    s.execute("document.patch", &patch).unwrap();
    assert_eq!(mesh(&mut s, id), laid);
    assert_ne!(laid, before);
}

#[test]
fn a_patch_checks_the_surface_of_a_mockup_inserted_in_parts() {
    let (mut s, .., id) = mockup();
    let before = mesh(&mut s, id);
    let doc = &s.doc().unwrap().doc;
    let parent = doc.parent_of(id).unwrap();
    let mut node = json!(doc.node(id).unwrap());
    let children = std::mem::replace(&mut node["kind"]["children"], json!([]));
    let corners = json!([[50, 60], [250, 50], [260, 250], [40, 240]]);
    s.execute("object.mockup.set", &json!({"id": id.0, "corners": corners})).unwrap();
    let laid = mesh(&mut s, id);
    assert_ne!(laid, before);
    node["mockup"] = json!(s.doc().unwrap().doc.node(id).unwrap())["mockup"].clone();
    let mut patch = replacing(&mut s, node.clone());
    patch.as_object_mut().unwrap().remove("replace");
    patch["insert"] = json!([
        {"parent": parent.0, "node": node},
        {"parent": {"new": 0}, "node": children[0]},
        {"parent": {"new": 0}, "node": children[1]},
    ]);

    let mut broken = patch.clone();
    let surface = &mut broken["insert"][0]["node"]["mockup"];
    surface["corners"] = json!([(0.0, 0.0), (1.0, 0.0), (0.5, 1.0), (0.0, 1.0)].map(Point::from));
    surface["placement"]["y"] = json!(-1.0);
    refused(&mut s, "document.patch", broken, "the settings of a Mockup can't be used");

    let result = s.execute("document.patch", &patch).unwrap();
    let copy = NodeId(result["ids"][0].as_u64().unwrap());
    assert_eq!(mesh(&mut s, copy), laid);
}

/// Two Mockups with surfaces of their own exchange their artwork, by an order patch: each lays what
/// it gets on its own surface.
#[test]
fn a_patch_that_swaps_the_artwork_of_two_mockups_lays_it_on_the_new_surfaces() {
    let (mut s, .., first) = mockup();
    let photo = place(&mut s, "wall.png", (0.0, 0.0, 400.0), folds(20.0, 0.1));
    let square = rect(&mut s, 100.0, 100.0, 100.0, 100.0);
    select(&mut s, &[photo, square]);
    let second = id_of(&s.execute("object.mockup.make", &json!({})).unwrap());
    let corners = json!([[50, 60], [250, 50], [260, 250], [40, 240]]);
    s.execute("object.mockup.set", &json!({"id": second.0, "corners": corners})).unwrap();
    let ids = [first, second];
    let meshes = ids.map(|id| mesh(&mut s, id));
    assert_ne!(meshes[0], meshes[1]);

    let parts = ids.map(|id| s.doc().unwrap().doc.children(Some(id)).unwrap().iter().map(|n| n.id.0).collect::<Vec<_>>());
    let mut patch = replacing(&mut s, json!(null));
    patch.as_object_mut().unwrap().remove("replace");
    patch["order"] = json!([
        {"parent": first.0, "children": [parts[0][0], parts[1][1]]},
        {"parent": second.0, "children": [parts[1][0], parts[0][1]]},
    ]);
    s.execute("document.patch", &patch).unwrap();
    assert_eq!(info(&mut s, first)["artwork"], json!(parts[1][1]));
    assert_eq!(info(&mut s, second)["artwork"], json!(parts[0][1]));
    assert_eq!(ids.map(|id| mesh(&mut s, id)), meshes);
}

/// The points of the mesh of the Mockup `group`, wherever it is stored.
fn mesh_in(group: &Node) -> Vec<Point> {
    let NodeKind::Envelope { kind, .. } = &group.children().unwrap()[1].kind else { panic!("an envelope") };
    let EnvelopeKind::Mesh { points, .. } = &**kind else { panic!("a mesh") };
    points.clone()
}

/// A Mockup with the surface that it gets from new corners and the mesh that it had before, and the
/// mesh that belongs to the new surface.
fn surface_without_its_mesh(s: &mut Session, id: NodeId) -> (Node, Vec<Point>) {
    let mut node = s.doc().unwrap().doc.node(id).unwrap().clone();
    let corners = json!([[50, 60], [250, 50], [260, 250], [40, 240]]);
    s.execute("object.mockup.set", &json!({"id": id.0, "corners": corners})).unwrap();
    let set = s.doc().unwrap().doc.node(id).unwrap();
    node.extras_mut().mockup = set.extras().mockup.clone();
    let laid = mesh_in(set);
    assert_ne!(mesh_in(&node), laid);
    (node, laid)
}

/// The square `id` under an opacity mask with the art `art`.
fn masked(s: &Session, id: NodeId, art: &Node) -> Node {
    let mut node = s.doc().unwrap().doc.node(id).unwrap().clone();
    node.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art.clone(), true)));
    node
}

/// A Mockup that a patch sends in the art of a symbol, a pattern or an opacity mask has its artwork
/// laid on its surface, as one in a layer has.
#[test]
fn a_patch_lays_the_mockups_in_symbols_patterns_and_masks() {
    let (mut s, .., id) = mockup();
    let (art, laid) = surface_without_its_mesh(&mut s, id);
    let square = rect(&mut s, 300.0, 300.0, 40.0, 40.0);
    let parent = s.doc().unwrap().doc.parent_of(square).unwrap();
    let node = json!(masked(&s, square, &art));
    let mut patch = replacing(&mut s, node.clone());
    patch["insert"] = json!([{"parent": parent.0, "node": node}]);
    patch["symbols"] = json!([{"name": "Cup", "art": art}]);
    patch["patterns"] = json!([{"name": "Cups", "tile": [0, 0, 400, 400], "art": [art]}]);
    let copy = NodeId(s.execute("document.patch", &patch).unwrap()["ids"][0].as_u64().unwrap());

    let d = &s.doc().unwrap().doc;
    let symbol = d.symbols.iter().find(|symbol| symbol.name == "Cup").unwrap();
    assert_eq!(mesh_in(&symbol.art), laid, "in a symbol");
    assert_eq!(mesh_in(&d.pattern("Cups").unwrap().art[0]), laid, "in a pattern");
    for (id, what) in [(square, "a replaced object"), (copy, "an inserted object")] {
        let mask = d.node(id).unwrap().extras().mask.as_deref().unwrap();
        assert_eq!(mesh_in(&mask.art), laid, "in the mask of {what}");
    }
}

/// The canvas ends for a mask, which lies on the page, and not for the art of a symbol.
#[test]
fn a_patch_refuses_a_mockup_beyond_the_canvas_in_a_mask() {
    let (mut s, .., id) = mockup();
    let square = rect(&mut s, 300.0, 300.0, 40.0, 40.0);
    let d = &s.doc().unwrap().doc;
    let mut art = d.node(id).unwrap().clone();
    let photo = Arc::make_mut(&mut art.children_mut().unwrap()[0]);
    photo.transform(craft_geom::Affine::translate((d.coord_limit(), 0.0)), false);
    let old = mesh_in(&art);
    let node = json!(masked(&s, square, &art));
    let mut patch = replacing(&mut s, node);
    refused(&mut s, "document.patch", patch.clone(), "artwork reaches beyond the canvas");

    patch.as_object_mut().unwrap().remove("replace");
    patch["symbols"] = json!([{"name": "Cup", "art": art}]);
    s.execute("document.patch", &patch).unwrap();
    let d = &s.doc().unwrap().doc;
    let laid = mesh_in(&d.symbols.iter().find(|symbol| symbol.name == "Cup").unwrap().art);
    assert!(laid[0].x > old[0].x + d.coord_limit() / 2.0, "the artwork follows its photo: {:?}", laid[0]);

    // A mask in the symbol's art is in the symbol's space.
    let nested = masked(&s, square, &art);
    let mut patch = replacing(&mut s, json!(null));
    patch.as_object_mut().unwrap().remove("replace");
    patch["symbols"] = json!([{"name": "Cup", "art": nested}]);
    s.execute("document.patch", &patch).unwrap();
    let d = &s.doc().unwrap().doc;
    let symbol = d.symbols.iter().find(|symbol| symbol.name == "Cup").unwrap();
    assert_eq!(mesh_in(&symbol.art.extras().mask.as_deref().unwrap().art), laid);
}

/// The ruler guides in the art of a symbol or pattern are left out before its Mockups are laid: a
/// guide in the group of one does not keep the mesh that was sent.
#[test]
fn a_patch_lays_a_stored_mockup_that_was_sent_with_a_ruler_guide() {
    let (mut s, .., id) = mockup();
    let (mut art, laid) = surface_without_its_mesh(&mut s, id);
    let guide = NodeKind::RulerGuide { vertical: true, pos: 30.0, angle: 0.0, artboard: None };
    art.children_mut().unwrap().push(Arc::new(Node::new(NodeId(900), guide)));
    let mut patch = replacing(&mut s, json!(null));
    patch.as_object_mut().unwrap().remove("replace");
    patch["symbols"] = json!([{"name": "Cup", "art": art}]);
    patch["patterns"] = json!([{"name": "Cups", "tile": [0, 0, 400, 400], "art": [art]}]);
    s.execute("document.patch", &patch).unwrap();
    let d = &s.doc().unwrap().doc;
    let symbol = d.symbols.iter().find(|symbol| symbol.name == "Cup").unwrap();
    for stored in [&symbol.art, &d.pattern("Cups").unwrap().art[0]] {
        assert_eq!(stored.children().unwrap().len(), 2);
        assert_eq!(mesh_in(stored), laid);
    }
}

/// Nor does a guide let a surface that can't be used into the art of a symbol or pattern.
#[test]
fn a_patch_refuses_a_stored_mockup_with_a_ruler_guide_and_an_unusable_surface() {
    let (mut s, .., id) = mockup();
    let mut art = s.doc().unwrap().doc.node(id).unwrap().clone();
    let guide = NodeKind::RulerGuide { vertical: true, pos: 30.0, angle: 0.0, artboard: None };
    art.children_mut().unwrap().push(Arc::new(Node::new(NodeId(900), guide)));
    let mut extras = art.extras_mut();
    let spec = extras.mockup.as_mut().unwrap();
    spec.corners = [(0.0, 0.0), (1.0, 0.0), (0.5, 1.0), (0.0, 1.0)].map(Point::from);
    spec.placement.y = -1.0;
    drop(extras);

    let mut patch = replacing(&mut s, json!(null));
    patch.as_object_mut().unwrap().remove("replace");
    let symbols = json!([{"name": "Cup", "art": art}]);
    let patterns = json!([{"name": "Cups", "tile": [0, 0, 400, 400], "art": [art]}]);
    for (key, definitions) in [("symbols", symbols), ("patterns", patterns)] {
        let mut patch = patch.clone();
        patch[key] = definitions;
        refused(&mut s, "document.patch", patch, "the settings of a Mockup can't be used");
    }
}

/// An insert that a patch leaves out, into a group that only the preview of a drag has, is not laid:
/// its Mockup beyond the canvas does not refuse the rest of the patch.
#[test]
fn a_patch_does_not_lay_an_insert_it_leaves_out() {
    let (mut s, .., id) = mockup();
    let square = rect(&mut s, 300.0, 300.0, 40.0, 40.0);
    let other = rect(&mut s, 350.0, 300.0, 40.0, 40.0);
    let d = &s.doc().unwrap().doc;
    let layer = d.parent_of(square).unwrap();
    let mut art = d.node(id).unwrap().clone();
    let photo = Arc::make_mut(&mut art.children_mut().unwrap()[0]);
    photo.transform(craft_geom::Affine::translate((d.coord_limit(), 0.0)), false);
    let node = json!(masked(&s, square, &art));
    let mut renamed = json!(d.node(other).unwrap());
    renamed["name"] = json!("Other");
    let before: Vec<_> = d.children(Some(layer)).unwrap().iter().map(|n| n.id).collect();

    select(&mut s, &[square]);
    s.begin_interaction("Group").unwrap();
    s.preview("object.group", &json!({})).unwrap();
    let children = s.doc().unwrap().doc.children(Some(layer)).unwrap();
    let group = children.iter().map(|n| n.id).find(|id| !before.contains(id)).unwrap();
    let mut patch = replacing(&mut s, renamed);
    patch["insert"] = json!([{"parent": group.0, "node": node}]);
    let result = s.execute("document.patch", &patch).unwrap();
    assert_eq!(result["skippedInserts"], json!([0]));
    assert_eq!(s.doc().unwrap().doc.node(other).unwrap().name.as_deref(), Some("Other"));
}

/// A patch leaves an unchanged Mockup in a locked object's mask alone and fits the mesh in a copy.
/// It refuses a mesh-only change that doesn't fit and accepts one that repairs the stale mesh.
#[test]
fn a_patch_leaves_an_unchanged_mockup_in_a_mask_as_it_is() {
    let (mut s, .., id) = mockup();
    let surface = s.doc().unwrap().doc.node(id).unwrap().extras().mockup.clone();
    let (art, laid) = surface_without_its_mesh(&mut s, id);
    let old = mesh_in(&art);
    let square = rect(&mut s, 300.0, 300.0, 40.0, 40.0);
    let other = rect(&mut s, 350.0, 300.0, 40.0, 40.0);
    let mut node = masked(&s, square, &art);
    node.locked = true;
    s.edit("Mask", |d, _| {
        *d.node_mut(square).unwrap() = node;
        d.fix_next_id();
        Ok(())
    })
    .unwrap();
    let sent = s.doc().unwrap().doc.node(square).unwrap().clone();
    let parent = s.doc().unwrap().doc.parent_of(square).unwrap();
    let mut patch = replacing(&mut s, json!(sent));
    patch["remove"] = json!([other.0]);
    patch["insert"] = json!([{"parent": parent.0, "node": sent}]);
    let copy = NodeId(s.execute("document.patch", &patch).unwrap()["ids"][0].as_u64().unwrap());
    let d = &s.doc().unwrap().doc;
    assert!(d.node(other).is_none());
    let in_mask = |id: NodeId| mesh_in(&d.node(id).unwrap().extras().mask.as_deref().unwrap().art);
    assert_eq!(in_mask(square), old);
    assert_eq!(in_mask(copy), laid);

    let mut back = d.node(copy).unwrap().clone();
    let mut bent = d.node(square).unwrap().clone();
    let group = Arc::make_mut(&mut bent.extras_if_any().unwrap().mask.as_mut().unwrap().art);
    let NodeKind::Envelope { kind, .. } = &mut Arc::make_mut(&mut group.children_mut().unwrap()[1]).kind else { panic!("an envelope") };
    let EnvelopeKind::Mesh { points, .. } = &mut **kind else { panic!("a mesh") };
    points[0].x -= 5.0;
    let mut patch = replacing(&mut s, json!(bent));
    patch["editLocked"] = json!(true);
    refused(&mut s, "document.patch", patch, "stays on its surface");

    let copy_mask = back.extras().mask.as_deref().unwrap();
    let NodeKind::Envelope { kind: fitted, .. } = &copy_mask.art.children().unwrap()[1].kind else { panic!("an envelope") };
    let mut repaired = sent;
    let group = Arc::make_mut(&mut repaired.extras_if_any().unwrap().mask.as_mut().unwrap().art);
    let NodeKind::Envelope { kind, .. } = &mut Arc::make_mut(&mut group.children_mut().unwrap()[1]).kind else { panic!("an envelope") };
    kind.clone_from(fitted);
    let mut patch = replacing(&mut s, json!(repaired));
    patch["editLocked"] = json!(true);
    s.execute("document.patch", &patch).unwrap();
    let mask = s.doc().unwrap().doc.node(square).unwrap().extras().mask.as_deref().unwrap();
    assert_eq!(mesh_in(&mask.art), laid);

    // The copy is laid again when its surface changes or it gets another envelope.
    for envelope in [None, Some(NodeId(900))] {
        let group = Arc::make_mut(&mut back.extras_if_any().unwrap().mask.as_mut().unwrap().art);
        group.extras_mut().mockup = surface.clone();
        if let Some(id) = envelope {
            Arc::make_mut(&mut group.children_mut().unwrap()[1]).id = id;
        }
        let mut patch = replacing(&mut s, json!(back));
        patch["editLocked"] = json!(true);
        s.execute("document.patch", &patch).unwrap();
        let mask = s.doc().unwrap().doc.node(copy).unwrap().extras().mask.as_deref().unwrap();
        assert_eq!(mesh_in(&mask.art), old);
    }
}

/// Saved and opened, a Mockup keeps its surface, relief and artwork, and can still be changed.
#[test]
fn a_saved_mockup_opens_editable() {
    let (mut s, .., id) = mockup();
    s.execute("object.mockup.relief", &json!({"id": id.0, "source": "photo"})).unwrap();
    s.execute("object.mockup.set", &json!({"id": id.0, "bend": [25, -10], "placement": {"rotation": 15}})).unwrap();
    let (saved, shape) = (info(&mut s, id), artwork(&mut s, id));
    let file = s.execute("document.serialize", &json!({})).unwrap()["dataBase64"].clone();
    let mut opened = Session::new();
    opened.execute("document.open", &json!({"name": "mug.vectorcraft", "dataBase64": file})).unwrap();
    assert_eq!(info(&mut opened, id), saved);
    assert!(near(artwork(&mut opened, id), shape));
    opened.execute("object.mockup.set", &json!({"id": id.0, "bend": [0, 0]})).unwrap();
    assert!(!near(artwork(&mut opened, id), shape));
}
