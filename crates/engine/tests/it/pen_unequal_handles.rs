//! Cmd/Ctrl pressed while the Pen places an anchor (#3851): the anchor is smooth with handles of unequal length.

use craft_geom::{Anchor, AnchorKind, Point};
use serde_json::json;
use vectorcraft_engine::{Session, ViewInfo};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

#[test]
fn cmd_pressed_mid_drag_places_a_smooth_anchor_with_unequal_handles() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let view = ViewInfo { zoom: 1.0, smart_guides: false, snap_to_grid: false, snap_to_pixel: false, snap_to_point: false, ..Default::default() };
    s.select_tool("pen", view).unwrap();
    let cmd = Mods { cmd: true, ..Default::default() };
    let at = |s: &mut Session, kind, x, y, mods| s.pointer(&PointerEvent::new(kind, x, y).with_mods(mods), view).unwrap();
    // The first anchor of a path, then one added to it.
    for (x, y) in [(100.0, 100.0), (300.0, 200.0)] {
        at(&mut s, PointerKind::Down, x, y, Mods::default());
        at(&mut s, PointerKind::Drag, x + 30.0, y + 40.0, Mods::default());
        at(&mut s, PointerKind::Drag, x + 60.0, y + 80.0, cmd);
        assert_eq!(s.tool_id(), "pen", "the key pressed mid-drag borrows no tool");
        at(&mut s, PointerKind::Up, x + 60.0, y + 80.0, cmd);
    }

    let anchors = |s: &Session| {
        let open = s.doc().unwrap();
        let id = open.selection.objects[0];
        open.doc.node(id).unwrap().path_data().unwrap().subpaths[0].anchors.clone()
    };
    let placed = anchors(&s);
    assert_eq!(placed.len(), 2);
    let check = |a: &Anchor, x: f64, y: f64| {
        assert_eq!((a.p, a.kind), (Point::new(x, y), AnchorKind::Smooth), "{a:?}");
        assert!(a.h_in.distance(Point::new(x - 30.0, y - 40.0)) < 1e-9, "{a:?}");
        assert!(a.h_out.distance(Point::new(x + 60.0, y + 80.0)) < 1e-9, "{a:?}");
    };
    check(&placed[0], 100.0, 100.0);
    check(&placed[1], 300.0, 200.0);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(anchors(&s), [placed[0]], "one undo step for the drag");
}
