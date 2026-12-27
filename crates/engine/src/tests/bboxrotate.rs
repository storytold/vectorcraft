//! Rotated bounding boxes (#39): a rotation keeps the objects' angle, the bounding box and its
//! handles turn with them, sizes are measured along their own axes, and Reset Bounding Box squares
//! the box to the page again.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::OrientedBox;
use vectorcraft_tools::{Mods, PointerEvent, PointerKind};

use crate::*;

include!("support/bboxrotate.rs");

/// The box that a move drag carries is square to the page for a turned object with General › Keep
/// Bounding Box Square to the Page on.
#[test]
fn a_move_drag_carries_a_box_kept_square() {
    let mut s = session();
    let id = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
    sel(&mut s, &[id]);
    s.execute("object.rotate", &json!({"angle": 45})).unwrap();
    for key in ["boundingBoxWhileMovingAndDrawing", "boundingBoxStaysSquare"] {
        s.execute("prefs.set", &json!({"key": key, "value": true})).unwrap();
    }
    let v = ViewInfo { smart_guides: false, snap_to_point: false, ..ViewInfo::default() };
    s.select_tool("selection", v).unwrap();
    for (kind, x, y) in [(PointerKind::Down, 150.0, 125.0), (PointerKind::Drag, 170.0, 135.0)] {
        s.pointer(&PointerEvent::new(kind, x, y), v).unwrap();
    }
    let b = s.move_drag_box().unwrap();
    // 100 × 50 at 45° is 106.066 wide and high on the page.
    let half = 75.0 * std::f64::consts::FRAC_1_SQRT_2;
    assert!(b.angle == 0.0 && b.rect.center().distance(craft_geom::Point::new(170.0, 135.0)) < 1e-6, "{b:?}");
    assert!((b.rect.width() - 2.0 * half).abs() < 1e-6 && (b.rect.height() - 2.0 * half).abs() < 1e-6, "{b:?}");
    s.pointer(&PointerEvent::new(PointerKind::Up, 170.0, 135.0), v).unwrap();
}

/// With General › Show Bounding Box While Moving and Drawing on, a move drag's bounding box is the
/// box measured once, at the drag's start, offset by each step's move: with Real-time Drawing on
/// and off, the later steps do not measure the selection again. Off, only the Selection tool with
/// Real-time Drawing off gives a box (the art waits for the release).
#[test]
fn a_move_drag_measures_the_bounding_box_once() {
    for (real_time, while_moving) in [(true, true), (false, true), (true, false), (false, false)] {
        let what = format!("real time {real_time}, box while moving {while_moving}");
        let mut s = session();
        let id = rect(&mut s, 100.0, 100.0, 100.0, 50.0);
        sel(&mut s, &[id]);
        s.execute("prefs.set", &json!({"key": "realTimeDrawing", "value": real_time})).unwrap();
        s.execute("prefs.set", &json!({"key": "boundingBoxWhileMovingAndDrawing", "value": while_moving})).unwrap();
        let v = ViewInfo::default();
        s.select_tool("selection", v).unwrap();
        let ev = |kind, x: f64, y: f64| PointerEvent::new(kind, x, y).with_mods(Mods::default());
        s.pointer(&ev(PointerKind::Down, 150.0, 125.0), v).unwrap();
        assert_eq!(s.move_drag_box(), None, "{what}: not before the drag begins");
        s.pointer(&ev(PointerKind::Drag, 170.0, 135.0), v).unwrap();
        if real_time && !while_moving {
            assert_eq!(s.move_drag_box(), None, "{what}: no box during the move");
            s.pointer(&ev(PointerKind::Up, 170.0, 135.0), v).unwrap();
            continue;
        }
        assert_eq!(s.move_drag_box(), Some(OrientedBox::aligned(Rect::new(120.0, 110.0, 220.0, 160.0))), "{what}");
        // The measurement made at the drag's start is the one each step offsets: replaced by a
        // stand-in, the next step's box is the stand-in moved.
        let it = s.doc_mut().unwrap().interaction.as_mut().unwrap();
        assert_eq!(it.move_box.get(), Some(&Some(OrientedBox::aligned(Rect::new(100.0, 100.0, 200.0, 150.0)))), "{what}: measured at the start");
        it.move_box = std::sync::OnceLock::from(Some(OrientedBox::aligned(Rect::new(0.0, 0.0, 10.0, 10.0))));
        s.pointer(&ev(PointerKind::Drag, 200.0, 165.0), v).unwrap();
        assert_eq!(s.move_drag_box(), Some(OrientedBox::aligned(Rect::new(50.0, 40.0, 60.0, 50.0))), "{what}: not measured again");
        s.pointer(&ev(PointerKind::Up, 200.0, 165.0), v).unwrap();
        assert_eq!(s.move_drag_box(), None, "{what}: none after the release");
        assert_eq!(selection_box(&s), OrientedBox::aligned(Rect::new(150.0, 140.0, 250.0, 190.0)), "{what}: moved");
    }
}
