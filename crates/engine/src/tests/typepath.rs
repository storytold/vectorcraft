//! The type path of area type and type on a path (#11682): Direct Selection selects it, the fill
//! and stroke commands then paint it and leave the characters as they are, and it draws behind the
//! characters on the canvas and in SVG, PDF and EPS.

use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, NodeKind, TextObject};

use crate::*;

include!("support/typepath.rs");

/// Restored rows bring their owning stack's paint kind forward, and stale rows leave the proxy alone.
#[test]
fn restored_type_path_rows_keep_their_paint_proxy() {
    use vectorcraft_doc::{AppearanceItem, FillLayer, StrokeLayer};
    for frame in [true, false] {
        for fill in [true, false] {
            let mut s = session();
            let id = area(&mut s);
            let row = |fill| {
                if fill {
                    AppearanceItem::Fill(FillLayer::new(solid("#ff0000")))
                } else {
                    AppearanceItem::Stroke(StrokeLayer::new(solid("#0000ff"), 2.0))
                }
            };
            s.edit("Prepare different paint owners", |d, _| {
                let n = d.node_mut(id).unwrap();
                n.appearance = Appearance { items: vec![row(if frame { !fill } else { fill })], ..Default::default() }.into();
                let NodeKind::Text(t) = &mut n.kind else { panic!("not text") };
                t.type_path_paint = Some(Box::new(Appearance { items: vec![row(if frame { fill } else { !fill })], ..Default::default() }));
                Ok(())
            })
            .unwrap();
            s.execute(if frame { "select.typePath" } else { "select.set" }, &json!({"ids": [id.0]})).unwrap();
            s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
            let saved = s.active_appearance_item.clone();
            s.fill_active = !fill;
            s.restore_appearance_item(saved.clone());
            assert_eq!(s.fill_active, fill, "restored frame={frame} fill={fill}");
            assert_eq!(s.appearance_item(), Some(0));
            s.execute("paint.none", &json!({})).unwrap();
            let appearance = if frame {
                text(&s, id).type_path_paint.map(|ap| *ap).unwrap_or_default()
            } else {
                (*s.doc().unwrap().doc.node(id).unwrap().appearance).clone()
            };
            assert!(appearance.paint_at(Some(0), fill).unwrap().is_none(), "the restored proxy clears its own paint row");
            s.execute(if frame { "select.set" } else { "select.typePath" }, &json!({"ids": [id.0]})).unwrap();
            s.fill_active = !fill;
            s.restore_appearance_item(saved);
            assert_eq!(s.appearance_item(), None, "a row from the other paint owner is stale");
            assert_eq!(s.fill_active, !fill, "a stale row cannot change the proxy");
            s.restore_appearance_item(None);
            assert_eq!(s.fill_active, !fill);
        }
    }
}

/// Stop marks follow paint ownership even when the text ID and topmost row stay the same.
#[test]
fn review6_gradient_marks_distinguish_frame_and_characters() {
    let mut s = session();
    let id = area(&mut s);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.editGradient", &json!({"kind": "linear"})).unwrap();
    s.execute("gradient.selectStop", &json!({"index": 0})).unwrap();
    assert_eq!(s.selected_stop(), Some(0));
    let owner = s.gradient_owner();
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    assert_ne!(s.gradient_owner(), owner);
    assert_eq!(s.selected_stop(), None);
    assert_eq!(s.gradient_owner().freeform_point_count(&s), None);
    s.execute("paint.editGradient", &json!({"kind": "freeform"})).unwrap();
    let owner = s.gradient_owner();
    let points = s.proxy_freeform(false).unwrap().0.points.len();
    assert_eq!(owner.freeform_point_count(&s), Some(points));
    assert_eq!(s.gradient_owner(), owner, "reading the same paint retains its owner");
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(owner.freeform_point_count(&s), Some(points), "saved frame marks still count frame points");
}

/// Named freeform marks keep their own frame and row through deletion, undo and redo.
#[test]
fn review10_named_freeform_point_tracks_its_frame_and_row() {
    for operation in ["selectPoint", "addPoint", "splitLine"] {
        let mut s = session();
        let a = area(&mut s);
        let b = area(&mut s);
        s.execute("select.typePath", &json!({"ids": [a.0]})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        s.execute("select.typePath", &json!({"ids": [b.0]})).unwrap();
        s.execute("paint.editGradient", &json!({"kind": "freeform"})).unwrap();
        let mut ap = type_path(&s, b);
        let row = ap.items.iter().position(|it| it.is_fill()).unwrap();
        ap.items.push(vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(solid("#00ff00"))));
        s.edit("Prepare named freeform row", |d, _| {
            let NodeKind::Text(t) = &mut d.node_mut(b).unwrap().kind else { panic!("expected text") };
            t.type_path_paint = Some(Box::new(ap));
            Ok(())
        })
        .unwrap();
        s.execute("paint.freeform.addLine", &json!({"item": row, "points": [0, 1]})).unwrap();
        s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
        let params = match operation {
            "selectPoint" => json!({"typePath": b.0, "item": row, "index": 1}),
            "addPoint" => json!({"typePath": b.0, "item": row, "at": [80, 90]}),
            _ => json!({"typePath": b.0, "item": row, "line": 0, "segment": 0}),
        };
        s.execute(&format!("paint.freeform.{operation}"), &params).unwrap();
        let (index, owner) = s.freeform_point.unwrap();
        let count = owner.freeform_point_count(&s).expect("the named gradient owns the mark");
        s.execute("paint.freeform.setPoint", &json!({"typePath": b.0, "item": row, "color": "#0000ff"})).unwrap();
        assert!(index > 0 && index < count);
        s.execute("paint.freeform.deletePoint", &json!({"typePath": b.0, "item": row, "index": 0})).unwrap();
        assert_eq!(s.freeform_point, Some((index - 1, owner)), "{operation}: deletion shifts the named frame's mark");
        assert_eq!(owner.freeform_point_count(&s), Some(count - 1));
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.freeform_point, Some((index, owner)), "{operation}: undo restores the mark");
        assert_eq!(owner.freeform_point_count(&s), Some(count));
        s.execute("edit.redo", &json!({})).unwrap();
        assert_eq!(s.freeform_point, Some((index - 1, owner)), "{operation}: redo restores the shifted mark");
        let added = s.execute("paint.freeform.addPoint", &json!({"typePath": b.0, "item": row, "at": [70, 80], "line": true})).unwrap()["index"]
            .as_u64()
            .unwrap() as usize;
        let frame = s.doc().unwrap().doc.node(b).unwrap().type_path_shape().unwrap();
        let freeform = frame.proxy_freeform(false, Some(row)).unwrap().0;
        assert!(
            freeform.lines.iter().any(|line| line.windows(2).any(|pair| pair == [index - 1, added] || pair == [added, index - 1])),
            "the new point connects to the named mark"
        );
    }
    // A solid first frame must not hide the mark on the frame the annotator displays.
    let mut s = session();
    let a = area(&mut s);
    let b = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [a.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("select.typePath", &json!({"ids": [b.0]})).unwrap();
    s.execute("paint.editGradient", &json!({"kind": "freeform"})).unwrap();
    s.execute("select.typePath", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("paint.freeform.selectPoint", &json!({"typePath": b.0, "index": 1})).unwrap();
    assert_eq!(s.selected_freeform_point(), Some(1));
    s.execute("paint.freeform.deletePoint", &json!({"typePath": b.0, "index": 0})).unwrap();
    assert_eq!(s.selected_freeform_point(), Some(0));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.selected_freeform_point(), Some(1));
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.selected_freeform_point(), Some(0));
    let paint = text(&s, b).type_path_paint;
    s.edit("Show another frame's gradient", |d, _| {
        let NodeKind::Text(t) = &mut d.node_mut(a).unwrap().kind else { panic!("expected text") };
        t.type_path_paint = paint;
        Ok(())
    })
    .unwrap();
    assert_eq!(s.selected_freeform_point(), None, "the mark on B must not appear on A's annotator");
}

#[test]
fn replaying_a_type_path_restoration_with_new_art_keeps_the_selection_if_the_frame_became_point_type() {
    let mut s = session();
    let other = id_of(&s.execute("shape.rectangle", &json!({"x": 300, "y": 300, "width": 20, "height": 20})).unwrap());
    s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
    let frame = id_of(&s.execute("text.create", &json!({"x": 20, "y": 20, "area": {"width": 160, "height": 120}, "text": "Hi"})).unwrap());
    s.execute("select.typePath", &json!({"ids": [frame.0]})).unwrap();
    let st = s.doc().unwrap();
    let uid = st.uid;
    let saved = st.selection.clone();
    assert!(saved.new_art.contains(&frame));
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    let start = s.journal.len();
    s.restore_tool_selection(uid, saved).unwrap();
    assert!(s.doc().unwrap().selection.new_art.contains(&frame));
    let steps = s.journal.since(start).to_vec();

    // The frame is selected: named in `ids`, new art on a locked artboard is refused.
    s.execute("type.convertToPointType", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [other.0]})).unwrap();
    let before = s.doc().unwrap().selection.clone();
    for (command, params) in steps {
        s.replay(&command, &params).unwrap();
    }
    assert_eq!(s.doc().unwrap().selection, before);
}

/// Clearing a named mark validates the target and row, but needs no remaining gradient.
#[test]
fn review13_named_freeform_clear_after_repaint() {
    let mut s = session();
    let a = area(&mut s);
    s.execute("select.typePath", &json!({"ids": [a.0]})).unwrap();
    s.execute("paint.editGradient", &json!({"kind": "freeform"})).unwrap();
    s.execute("paint.freeform.selectPoint", &json!({"typePath": a.0, "item": 0, "index": 1})).unwrap();
    assert!(s.freeform_point.is_some());
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let mark = s.freeform_point;
    for p in
        [json!({"typePath": a.0 + 100, "index": null}), json!({"typePath": a.0, "item": 100, "index": null}), json!({"typePath": a.0, "index": 0})]
    {
        assert!(s.execute("paint.freeform.selectPoint", &p).is_err());
        assert_eq!(s.freeform_point, mark);
    }
    s.execute("paint.freeform.selectPoint", &json!({"typePath": a.0, "item": 0, "index": null})).unwrap();
    assert!(s.freeform_point.is_none());
    s.execute("paint.freeform.selectPoint", &json!({"typePath": a.0, "index": null})).unwrap();
}
