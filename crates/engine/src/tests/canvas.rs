//! The document's canvas (`file.new` and `document.setup` `canvas`): an infinite canvas takes
//! coordinates past a standard canvas's limit, and a standard one keeps refusing them.

use serde_json::{Value, json};
use vectorcraft_doc::{CanvasKind, Document, MAX_COORD, MAX_COORD_INFINITE, NodeKind, TextKind};

use crate::*;

fn new_doc(canvas: &str) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300, "canvas": canvas})).unwrap();
    s
}

fn canvas(s: &Session) -> CanvasKind {
    s.doc().unwrap().doc.canvas
}

fn undo_labels(s: &Session) -> Vec<String> {
    s.doc().unwrap().history.undo.iter().map(|e| e.label.clone()).collect()
}

fn rect(s: &mut Session) -> Value {
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 60, "height": 60})).unwrap()
}

/// A save without `version` writes version 5 for a standard canvas, which apps that read version 5
/// open, and version 6 for an infinite one; `file.formatOptions` reports the same version.
#[test]
fn a_save_without_a_version_writes_the_version_the_canvas_needs() {
    for (kind, want) in [("standard", 5), ("infinite", 6)] {
        let mut s = new_doc(kind);
        let saved = s.execute("document.save", &json!({"format": "vectorcraft"})).unwrap();
        let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
        assert_eq!(vectorcraft_format::load_file(&bytes).unwrap().info.version, want, "{kind}");
        let options = s.execute("file.formatOptions", &json!({"format": "vectorcraft"})).unwrap();
        assert_eq!(options["options"]["version"]["value"], json!(want), "{kind}");
    }
}

/// A document saved as version 5 and then given an infinite canvas saves as version 6, and one saved
/// as version 6 and then given a standard canvas saves as version 5: a remembered version on the
/// other side of 6 from the canvas is not reused.
#[test]
fn a_save_after_a_canvas_change_writes_the_version_the_canvas_needs() {
    let dir = crate::tests_links::Folder::new("canvas-version");
    let path = dir.file("art.vectorcraft");
    let mut s = new_doc("standard");
    s.execute("file.saveAs", &json!({"path": path, "version": 5})).unwrap();
    let version = |s: &mut Session| s.execute("file.formatOptions", &json!({})).unwrap()["options"]["version"]["value"].clone();
    assert_eq!(version(&mut s), json!(5));

    s.execute("document.setup", &json!({"canvas": "infinite"})).unwrap();
    assert_eq!(version(&mut s), json!(6));
    s.execute("document.save", &json!({})).unwrap();
    assert_eq!(vectorcraft_format::load_file(&std::fs::read(&path).unwrap()).unwrap().info.version, 6);

    s.execute("file.saveAs", &json!({"path": path, "version": 6})).unwrap();
    s.execute("document.setup", &json!({"canvas": "standard"})).unwrap();
    assert_eq!(version(&mut s), json!(5), "a standard canvas is written as version 5 again");
    s.execute("document.save", &json!({})).unwrap();
    assert_eq!(vectorcraft_format::load_file(&std::fs::read(&path).unwrap()).unwrap().info.version, 5);
}

/// A live heart, arrow or gear needs version 7: a document saved as version 5 before one was drawn saves as version 7,
/// and as version 5 again once it is gone. A version below 5 was chosen and stays.
#[test]
fn a_save_after_a_live_figure_is_drawn_writes_the_version_it_needs() {
    let dir = crate::tests_links::Folder::new("figure-version");
    let path = dir.file("art.vectorcraft");
    let mut s = new_doc("standard");
    let next = |s: &mut Session| s.execute("file.formatOptions", &json!({})).unwrap()["options"]["version"]["value"].clone();
    let save = |s: &mut Session| {
        s.execute("document.save", &json!({})).unwrap();
        vectorcraft_format::load_file(&std::fs::read(&path).unwrap()).unwrap()
    };
    s.execute("file.saveAs", &json!({"path": path, "version": 5})).unwrap();
    s.execute("shape.gear", &json!({"x": 20, "y": 20, "width": 60, "height": 60})).unwrap();
    assert_eq!(next(&mut s), json!(7));
    let file = save(&mut s);
    assert_eq!(file.info.version, 7);
    assert!(file.doc.has_live_figures(), "the gear stays live");

    s.execute("file.saveAs", &json!({"path": path, "version": 7})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(next(&mut s), json!(5));
    assert_eq!(save(&mut s).info.version, 5);

    s.execute("file.saveAs", &json!({"path": path, "version": 4})).unwrap();
    s.execute("shape.heart", &json!({"x": 20, "y": 20, "width": 60, "height": 60})).unwrap();
    assert_eq!(next(&mut s), json!(4));
    let file = save(&mut s);
    assert_eq!(file.info.version, 4);
    assert!(!file.doc.has_live_figures(), "version 4 holds the heart as a path");
}

/// A remembered option that is null stands for an option left out: `file.formatOptions` reports the
/// version the canvas needs and the other options' defaults, as the next save writes them.
#[test]
fn a_remembered_null_option_counts_as_left_out() {
    let dir = crate::tests_links::Folder::new("canvas-null-version");
    let path = dir.file("art.vectorcraft");
    let mut s = new_doc("infinite");
    let fresh = s.execute("file.formatOptions", &json!({})).unwrap();
    s.execute("file.saveAs", &json!({"path": path, "options": {"version": null, "precision": null}})).unwrap();
    let options = s.execute("file.formatOptions", &json!({})).unwrap();
    assert_eq!(options["options"]["version"]["value"], json!(6));
    assert_eq!(options["options"]["precision"], fresh["options"]["precision"]);
    s.execute("document.save", &json!({})).unwrap();
    assert_eq!(vectorcraft_format::load_file(&std::fs::read(&path).unwrap()).unwrap().info.version, 6);
}

/// The check for a standard canvas sees the document as the change leaves it: type that only the new
/// superscript size in the same call takes past the limit refuses the change.
#[test]
fn a_canvas_change_counts_type_the_same_call_makes_wider() {
    let mut s = new_doc("infinite");
    s.execute("document.setup", &json!({"superscript": {"size": 10, "position": 30}})).unwrap();
    let id = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "xMMMM", "size": 40})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id, "start": 1, "end": 5, "position": "superscript"})).unwrap();
    let right = |s: &Session| s.doc().unwrap().doc.bounds_of(&[NodeId(id)], false).unwrap().x1;
    let dx = MAX_COORD - 5.0 - right(&s);
    s.execute("object.move", &json!({"ids": [id], "dx": dx, "dy": 0})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    assert!(right(&s) < MAX_COORD);
    let (before, steps) = (s.doc().unwrap().doc.clone(), undo_labels(&s).len());

    let wider = json!({"canvas": "standard", "superscript": {"size": 100, "position": 30}});
    let e = s.execute("document.setup", &wider).unwrap_err().to_string();
    assert!(e.contains("objects: 1"), "{e}");
    assert!(*s.doc().unwrap().doc == *before, "the document is as it was");
    assert_eq!(undo_labels(&s).len(), steps, "nothing recorded");
    // Each half on its own goes through.
    s.execute("document.setup", &json!({"superscript": {"size": 100, "position": 30}})).unwrap();
    assert!(right(&s) > MAX_COORD, "{}", right(&s));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("document.setup", &json!({"canvas": "standard"})).unwrap();
    assert_eq!(canvas(&s), CanvasKind::Standard);
}

/// The bounds of area type `id`'s frame in `d`.
fn frame(d: &Document, id: NodeId) -> craft_geom::Rect {
    match d.node(id).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => match &t.kind {
            TextKind::Area { frame } => frame.bounds().unwrap(),
            k => panic!("not area type: {k:?}"),
        },
        k => panic!("not type: {k:?}"),
    }
}

/// Auto Size area type in a rectangle drawn at `at` ([x, y, width, height]).
fn auto_size(s: &mut Session, at: [f64; 4], text: &str, size: f64) -> NodeId {
    s.execute("shape.rectangle", &json!({"x": at[0], "y": at[1], "width": at[2], "height": at[3]})).unwrap();
    let path = s.doc().unwrap().selection.objects[0].0;
    let r = s.execute("text.createInPath", &json!({"path": path, "text": text, "size": size, "fit": "autoHeight"})).unwrap();
    NodeId(r["id"].as_u64().unwrap())
}

/// Changing to an infinite canvas and making superscripts larger in one call leaves Auto Size frames
/// as the two changes one after the other do, past the standard limit: the type with the
/// superscripts, and type that wraps around it.
#[test]
fn a_canvas_change_fits_type_the_same_call_makes_taller() {
    let setup = |s: &mut Session, p: Value| s.execute("document.setup", &p).unwrap();
    let larger = json!({"size": 100, "position": 30});
    for wraps in [false, true] {
        let mut s = new_doc("standard");
        setup(&mut s, json!({"superscript": {"size": 10, "position": 30}}));
        let (id, scripts) = if wraps {
            let id = auto_size(&mut s, [10.0, MAX_COORD - 80.0, 100.0, 50.0], &"word ".repeat(12), 12.0);
            let around = s.execute("text.create", &json!({"x": 10, "y": MAX_COORD - 50.0, "text": "MMMM", "size": 40})).unwrap();
            (id, NodeId(around["id"].as_u64().unwrap()))
        } else {
            let id = auto_size(&mut s, [10.0, MAX_COORD - 60.0, 100.0, 50.0], "MMMMMM MMMMMM MMMMMM MMMMMM", 20.0);
            (id, id)
        };
        let end = if wraps { 4 } else { 27 };
        s.execute("text.setRangeStyle", &json!({"id": scripts.0, "start": 0, "end": end, "position": "superscript"})).unwrap();
        if wraps {
            s.execute("select.set", &json!({"ids": [scripts.0]})).unwrap();
            s.execute("object.textWrap.make", &json!({})).unwrap();
        }
        let bottom = |s: &Session| frame(&s.doc().unwrap().doc, id).y1;
        assert!(bottom(&s) < MAX_COORD, "wraps: {wraps}");

        setup(&mut s, json!({"canvas": "infinite", "superscript": larger}));
        let together = bottom(&s);
        s.execute("edit.undo", &json!({})).unwrap();
        setup(&mut s, json!({"canvas": "infinite"}));
        setup(&mut s, json!({"superscript": larger}));
        assert!(bottom(&s) > MAX_COORD, "wraps: {wraps}, {}", bottom(&s));
        assert_eq!(together, bottom(&s), "wraps: {wraps}");
    }
}

/// Type measured outside a command, in a document in front or in the back or in one being opened, is
/// measured with its own document's limit: an Auto Size frame past the standard limit still fits its
/// text.
#[test]
fn type_measured_outside_a_command_takes_its_own_documents_limit() {
    for how in ["front", "back", "back type", "opening"] {
        let mut s = new_doc("infinite");
        let id = auto_size(&mut s, [2.0 * MAX_COORD, 20.0, 100.0, 300.0], "One line", 12.0);
        let uid = s.doc().unwrap().uid;
        let fitted = frame(&s.doc().unwrap().doc, id);
        assert!(fitted.height() < 100.0, "{fitted:?}");
        if how != "front" {
            s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        }
        // A frame taller than its text, not measured yet.
        let d = std::sync::Arc::make_mut(&mut s.document_mut(uid).unwrap().doc);
        d.type_measured.set(u64::MAX);
        let Some(NodeKind::Text(t)) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("no type object {id:?}") };
        let tall = craft_geom::Rect::new(fitted.x0, fitted.y0, fitted.x1, fitted.y0 + 300.0);
        t.kind = TextKind::Area { frame: craft_geom::PathData::from_bezpath(&craft_geom::Shape::to_path(&tall, 0.1)) };
        t.cached_bounds = None;
        let mut opening = d.clone();
        match how {
            "back type" => s.measure_back_type(uid),
            "opening" => drop(Session::refresh_text_bounds(&mut opening)),
            _ => assert!(!s.poll_fonts(), "{how}: nothing waits"),
        }
        let measured = if how == "opening" { &opening } else { &*s.document_mut(uid).unwrap().doc };
        assert_eq!(frame(measured, id), fitted, "{how}");
        assert_eq!(crate::coord_limit(), MAX_COORD, "{how}: the limit is put back");
    }
}

#[test]
fn file_new_takes_the_canvas_and_refuses_other_values() {
    assert_eq!(canvas(&new_doc("infinite")), CanvasKind::Infinite);
    assert_eq!(canvas(&new_doc("standard")), CanvasKind::Standard);
    assert_eq!(new_doc("infinite").execute("document.inspect", &json!({})).unwrap()["canvas"], "infinite");
    assert_eq!(new_doc("standard").execute("document.inspect", &json!({})).unwrap()["canvas"], "standard");
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    assert_eq!(canvas(&s), CanvasKind::Standard, "a new document is standard by default");
    for bad in [json!("Infinite"), json!("endless"), json!(true), json!(1), Value::Null] {
        let e = s.execute("file.new", &json!({"canvas": bad})).unwrap_err().to_string();
        assert!(e.contains("canvas must be standard or infinite"), "{bad}: {e}");
    }
    // An infinite canvas keeps its artboards, whose sizes have a standard canvas's limits.
    let s = new_doc("infinite");
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 1);
    for size in [json!({"width": 0}), json!({"height": -5}), json!({"width": MAX_COORD})] {
        let mut p = size.clone();
        p["canvas"] = json!("infinite");
        assert!(Session::new().execute("file.new", &p).is_err(), "{p}");
    }
}

/// Artboards side by side may reach past the standard limit on an infinite canvas.
#[test]
fn artboards_past_the_standard_limit_together_fit_an_infinite_canvas() {
    let boards = |canvas: &str| json!({"width": 0.6 * MAX_COORD, "height": 100, "artboards": 2, "artboardLayout": {"columns": 2}, "canvas": canvas});
    let e = Session::new().execute("file.new", &boards("standard")).unwrap_err().to_string();
    assert!(e.contains("the artboards don't fit on the canvas"), "{e}");
    let mut s = Session::new();
    s.execute("file.new", &boards("infinite")).unwrap();
    let last = s.doc().unwrap().doc.artboards.last().unwrap().rect;
    assert!(last.x1 > MAX_COORD, "{last:?}");
}

#[test]
fn a_far_guide_keeps_an_infinite_canvas() {
    let mut s = new_doc("infinite");
    s.execute("guide.add", &json!({"vertical": true, "pos": 2.0 * MAX_COORD})).unwrap();
    let e = s.execute("document.setup", &json!({"canvas": "standard"})).unwrap_err().to_string();
    assert!(e.contains("guides: 1") && !e.contains("artboards"), "{e}");
    assert_eq!(canvas(&s), CanvasKind::Infinite);
}

#[test]
fn a_far_artboard_keeps_an_infinite_canvas() {
    let mut s = new_doc("infinite");
    s.edit("test", |d, _| {
        let mut board = d.artboards[0].clone();
        board.id += 1;
        board.rect = board.rect + craft_geom::Vec2::new(2.0 * MAX_COORD, 0.0);
        d.artboards.push(board);
        Ok(())
    })
    .unwrap();
    let e = s.execute("document.setup", &json!({"canvas": "standard"})).unwrap_err().to_string();
    assert!(e.contains("artboards: 1") && !e.contains("guides"), "{e}");
    assert_eq!(canvas(&s), CanvasKind::Infinite);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("document.setup", &json!({"canvas": "standard"})).unwrap();
    assert_eq!(canvas(&s), CanvasKind::Standard);
}

#[test]
fn an_infinite_canvas_moves_art_past_the_standard_limit() {
    let far = 3.0 * MAX_COORD;
    let mut standard = new_doc("standard");
    rect(&mut standard);
    let e = standard.execute("object.move", &json!({"dx": far, "dy": 0})).unwrap_err().to_string();
    assert!(e.contains("out of range"), "{e}");
    let mut infinite = new_doc("infinite");
    rect(&mut infinite);
    infinite.execute("object.move", &json!({"dx": far, "dy": 0})).unwrap();
    let b = infinite.doc().unwrap().doc.bounds_of(&infinite.doc().unwrap().selection.objects, false).unwrap();
    assert!(b.x0 > MAX_COORD, "{b:?}");
    // Its own limit still holds.
    let e = infinite.execute("object.move", &json!({"dx": MAX_COORD_INFINITE, "dy": 0})).unwrap_err().to_string();
    assert!(e.contains("out of range"), "{e}");
}

#[test]
fn transform_each_moves_art_across_an_infinite_canvas() {
    let far = 0.9 * MAX_COORD_INFINITE;
    let move_each = json!({"moveH": 2.0 * far});
    let bounds = |s: &Session| {
        let st = s.doc().unwrap();
        st.doc.bounds_of(&st.selection.objects, false).unwrap()
    };

    let mut infinite = new_doc("infinite");
    infinite.execute("shape.rectangle", &json!({"x": -far, "y": 20, "width": 60, "height": 60})).unwrap();
    let before = bounds(&infinite);
    infinite.execute("object.transformEach", &move_each).unwrap();
    let after = bounds(&infinite);
    assert_eq!(after, before + craft_geom::Vec2::new(2.0 * far, 0.0));

    let mut standard = new_doc("standard");
    rect(&mut standard);
    let before = bounds(&standard);
    let e = standard.execute("object.transformEach", &move_each).unwrap_err().to_string();
    assert!(e.contains("out of range"), "{e}");
    assert_eq!(bounds(&standard), before);
}

#[test]
fn a_shape_drawn_far_out_needs_an_infinite_canvas() {
    let at = json!({"x": 2.0 * MAX_COORD, "y": 10, "width": 60, "height": 60});
    assert!(new_doc("standard").execute("shape.rectangle", &at).is_err());
    let mut s = new_doc("infinite");
    s.execute("shape.rectangle", &at).unwrap();
    assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 1);
}

#[test]
fn a_standard_document_leaves_out_a_profiles_far_ruler_origins() {
    let settings = crate::cmd::newdoc::DocSettings::default();
    let mut profile = settings.document();
    profile.canvas = CanvasKind::Infinite;
    let far = craft_geom::Point::new(2.0 * MAX_COORD, 0.0);
    let near = craft_geom::Point::new(10.0, 20.0);
    profile.ruler_origin = far;
    let id = profile.artboards[0].id;
    profile.artboard_ruler_origins.insert(id, far.to_vec2());
    let d = settings.document_from_profile(profile.clone());
    assert_ne!(d.ruler_origin, far);
    assert!(d.artboard_ruler_origins.is_empty(), "{:?}", d.artboard_ruler_origins);
    // Origins within the limit are the profile's.
    profile.ruler_origin = near;
    profile.artboard_ruler_origins.insert(id, near.to_vec2());
    let d = settings.document_from_profile(profile.clone());
    assert_eq!(d.ruler_origin, near);
    assert_eq!(d.artboard_ruler_origins.get(&id), Some(&near.to_vec2()));
    // An infinite document keeps far ones.
    profile.ruler_origin = far;
    let infinite = crate::cmd::newdoc::DocSettings { canvas: CanvasKind::Infinite, ..settings };
    assert_eq!(infinite.document_from_profile(profile).ruler_origin, far);
}

#[test]
fn a_line_cut_takes_points_past_the_standard_limit_on_an_infinite_canvas() {
    // 2e7 is past both the standard canvas and the cut commands' own standard bound of 1e7.
    let far = 2.0e7;
    let at = json!({"x": far, "y": 0, "width": 60, "height": 60});
    let cut = json!({"from": [far + 30.0, -10.0], "to": [far + 30.0, 70.0]});
    let mut s = new_doc("infinite");
    s.execute("shape.rectangle", &at).unwrap();
    let r = s.execute("path.lineCut", &cut).unwrap();
    assert_eq!(r["ids"].as_array().map(Vec::len), Some(2), "{r}");
    let mut standard = new_doc("standard");
    rect(&mut standard);
    let e = standard.execute("path.lineCut", &cut).unwrap_err().to_string();
    assert!(e.contains("out of range"), "{e}");
}

#[test]
fn the_canvas_limit_is_put_back_after_each_command() {
    let mut s = new_doc("infinite");
    rect(&mut s);
    s.execute("object.move", &json!({"dx": 1.0, "dy": 0})).unwrap();
    assert_eq!(crate::coord_limit(), MAX_COORD, "after a command that succeeded");
    assert!(s.execute("object.move", &json!({"dx": MAX_COORD_INFINITE, "dy": 0})).is_err());
    assert_eq!(crate::coord_limit(), MAX_COORD, "after a command that failed");
}

#[test]
fn document_setup_changes_the_canvas_in_one_undo_step() {
    let mut s = new_doc("standard");
    assert_eq!(s.execute("document.setup", &json!({})).unwrap()["canvas"], "standard");
    let r = s.execute("document.setup", &json!({"canvas": "infinite"})).unwrap();
    assert_eq!(r["canvas"], "infinite");
    assert_eq!(canvas(&s), CanvasKind::Infinite);
    assert_eq!(undo_labels(&s), ["Document Setup"]);
    // The same canvas again records nothing.
    s.execute("document.setup", &json!({"canvas": "infinite"})).unwrap();
    assert_eq!(undo_labels(&s).len(), 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(canvas(&s), CanvasKind::Standard);
    let e = s.execute("document.setup", &json!({"canvas": "round"})).unwrap_err().to_string();
    assert!(e.contains("canvas must be standard or infinite"), "{e}");
    assert_eq!(canvas(&s), CanvasKind::Standard);
}

#[test]
fn an_infinite_canvas_becomes_standard_only_when_everything_is_within_its_limit() {
    let mut s = new_doc("infinite");
    rect(&mut s);
    s.execute("object.move", &json!({"dx": 2.0 * MAX_COORD, "dy": 0})).unwrap();
    let steps = undo_labels(&s).len();
    let e = s.execute("document.setup", &json!({"canvas": "standard"})).unwrap_err().to_string();
    assert!(e.contains("objects: 1"), "{e}");
    assert_eq!(canvas(&s), CanvasKind::Infinite);
    assert_eq!(undo_labels(&s).len(), steps, "nothing recorded");
    s.execute("object.move", &json!({"dx": -2.0 * MAX_COORD, "dy": 0})).unwrap();
    s.execute("document.setup", &json!({"canvas": "standard"})).unwrap();
    assert_eq!(canvas(&s), CanvasKind::Standard);
}

#[test]
fn a_far_ruler_origin_or_slice_keeps_an_infinite_canvas() {
    let mut s = new_doc("infinite");
    s.edit("test", |d, _| {
        d.ruler_origin = craft_geom::Point::new(0.0, -2.0 * MAX_COORD);
        Ok(())
    })
    .unwrap();
    let e = s.execute("document.setup", &json!({"canvas": "standard"})).unwrap_err().to_string();
    assert!(e.contains("the ruler origin"), "{e}");
    s.edit("test", |d, _| {
        d.ruler_origin = craft_geom::Point::ZERO;
        let id = d.alloc_id();
        d.slices.push(vectorcraft_doc::Slice {
            id,
            rect: craft_geom::Rect::new(2.0 * MAX_COORD, 0.0, 2.0 * MAX_COORD + 10.0, 10.0),
            options: Default::default(),
        });
        Ok(())
    })
    .unwrap();
    let e = s.execute("document.setup", &json!({"canvas": "standard"})).unwrap_err().to_string();
    assert!(e.contains("slices: 1"), "{e}");
    assert_eq!(canvas(&s), CanvasKind::Infinite);
    // An artboard's own ruler origin, which artboard rulers measure from, counts too.
    s.edit("test", |d, _| {
        d.slices.clear();
        let id = d.artboards[0].id;
        d.artboard_ruler_origins.insert(id, craft_geom::Vec2::new(2.0 * MAX_COORD, 0.0));
        Ok(())
    })
    .unwrap();
    let e = s.execute("document.setup", &json!({"canvas": "standard"})).unwrap_err().to_string();
    assert!(e.contains("artboard ruler origins: 1"), "{e}");
    assert_eq!(canvas(&s), CanvasKind::Infinite);
    s.edit("test", |d, _| {
        d.artboard_ruler_origins.clear();
        Ok(())
    })
    .unwrap();
    s.execute("document.setup", &json!({"canvas": "standard"})).unwrap();
    assert_eq!(canvas(&s), CanvasKind::Standard);
}
