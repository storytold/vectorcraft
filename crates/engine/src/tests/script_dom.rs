//! The script object model: `app`, its documents, their selection and page items.

use serde_json::{Value, json};

use crate::*;

include!("support/script_dom.rs");

#[test]
fn releasing_a_crop_marks_groups_slice_checks_the_sliced_object() {
    let (mut s, art, _) = doc();
    s.execute("object.slice.make", &json!({"ids": [art.0]})).unwrap();
    s.execute("effect.apply", &json!({"ids": [art.0], "effect": "cropMarks", "item": null})).unwrap();
    let out = s.execute("effect.expandAppearance", &json!({"ids": [art.0]})).unwrap();
    let group = NodeId(out["ids"][0].as_u64().unwrap());
    let sliced = s.doc().unwrap().doc.node(group).unwrap().sliced().unwrap().id;
    assert_ne!(group, sliced);

    let release = "app.activeDocument.groupItems[0].sliced = false;";
    for (visible, locked) in [(false, false), (true, true), (true, false)] {
        s.edit("Set slice protection", |d, _| {
            let n = d.node_mut(sliced).unwrap();
            n.visible = visible;
            n.locked = locked;
            Ok(())
        })
        .unwrap();
        if visible && !locked {
            run(&mut s, release).unwrap();
        } else {
            let e = failure(&mut s, release);
            assert!(e.contains("Cannot edit") && e.contains(&format!(" {}: it, or a layer or group it is in, is hidden or locked", sliced.0)), "{e}");
        }
        assert_eq!(s.doc().unwrap().doc.node(group).unwrap().sliced().is_some(), !visible || locked);
    }
}

/// Each anchor `controlBounds` visits counts toward the data a run passes, so reading the bounds of
/// a large path again and again ends the run where reading its geometric bounds does not.
#[test]
fn control_bounds_count_the_anchors_they_visit() {
    let (mut s, _, _) = doc();
    let d: String = (0..2000u32).map(|i| format!(" L{} {}", i % 300, (i * 7) % 200)).collect();
    let id = s.execute("path.create", &json!({"d": format!("M0 0{d}")})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    // 100 reads of 2001 anchors are about 200 KB of steps, over a 64 KiB limit.
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 16)));
    let read = |s: &mut Session, what: &str| run(s, &format!("var i = app.activeDocument.selection[0]; for (var n = 0; n < 100; n++) i.{what};"));
    let geometric = read(&mut s, "geometricBounds");
    let control = read(&mut s, "controlBounds");
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
    geometric.unwrap();
    let e = control.unwrap_err().to_string();
    assert!(e.contains("passed more data"), "{e}");
}

/// The search for the next layer above a layer counts toward the data a run passes by the objects it
/// can look at: a layer at the bottom has thousands above it and none below it.
#[test]
fn stepping_a_layer_counts_the_objects_it_looks_at() {
    let (mut s, art, _) = doc();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let sub = s.execute("layer.newSublayer", &json!({"parent": layer.0, "name": "sub"})).unwrap()["id"].as_u64().unwrap();
    s.edit("Wide layer", |d, _| {
        for _ in 0..2000 {
            let n = d.reid(&d.node(art).unwrap().clone());
            d.insert(Some(layer), usize::MAX, n)?;
        }
        Ok(())
    })
    .unwrap();
    s.execute("node.move", &json!({"id": sub, "parent": layer.0, "index": 0})).unwrap();
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 16)));
    let step = |s: &mut Session, method: &str| {
        run(s, &format!("var l = app.activeDocument.layers[0].layers[0]; for (var n = 0; n < 100; n++) l.zOrder(ZOrderMethod.{method});"))
    };
    let down = step(&mut s, "SENDBACKWARD");
    let up = step(&mut s, "BRINGFORWARD");
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
    down.unwrap();
    let e = up.unwrap_err().to_string();
    assert!(e.contains("passed more data"), "{e}");
}

/// Finding the clipping path of a wide clip group counts toward the data a run passes, so reading
/// its `controlBounds` again and again ends the run where reading its `visibleBounds` does not.
#[test]
fn control_bounds_charge_mask_searches() {
    let (mut s, art, mask) = doc();
    s.execute("select.set", &json!({"ids": [art.0, mask.0]})).unwrap();
    let group = NodeId(s.execute("object.clippingMask.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.edit("Wide clip", |d, _| {
        for _ in 0..2000 {
            let n = d.reid(&d.node(art).unwrap().clone());
            d.insert(Some(group), 0, n)?;
        }
        Ok(())
    })
    .unwrap();
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 16)));
    let read = |s: &mut Session, what: &str| run(s, &format!("var g = app.activeDocument.groupItems[0]; for(var n=0;n<100;n++) g.{what};"));
    let visible = read(&mut s, "visibleBounds");
    let control = read(&mut s, "controlBounds");
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
    visible.unwrap();
    let e = control.unwrap_err().to_string();
    assert!(e.contains("passed more data"), "{e}");
}

/// The getters measure type in a document in the back as the setters do, so assigning an item's
/// own width, height, left, top or position back to it changes nothing and makes no undo step,
/// and for an object without type the document is not switched to.
#[test]
fn page_item_geometry_read_from_a_back_document_assigns_back_without_a_change() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    rect(&mut s, 200.0, 20.0, 30.0, 40.0);
    let id = NodeId(s.execute("text.create", &json!({"x": 10, "y": 100, "text": "Wide type here", "size": 40})).unwrap()["id"].as_u64().unwrap());
    let uid = s.active().unwrap().uid;
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let front = s.active().unwrap().uid;
    let back = |s: &Session| s.documents().iter().find(|d| d.uid == uid).map_or(0, |d| d.history.undo.len());
    let steps = back(&s);
    let sets = ["t.width = t.width;", "t.height = t.height;", "t.left = t.left;", "t.top = t.top;", "t.position = t.position;"];
    for (kind, set) in sets.iter().flat_map(|set| [("TextFrame", set), ("PathItem", set)]) {
        let st = s.document_mut(uid).unwrap();
        if let Some(NodeKind::Text(t)) = std::sync::Arc::make_mut(&mut st.doc).node_mut(id).map(|n| &mut n.kind) {
            t.cached_bounds = None;
            t.cached_baselines.clear();
        }
        // A switch to the back document and back again would stamp the front document anew.
        let stamp = s.active().unwrap().activated;
        let out = log(
            &mut s,
            &format!(
                "var p = app.documents[1].pageItems, t = p[0].typename == '{kind}' ? p[0] : p[1];\
                 var w = t.width, x = t.left; {set} vc.log(t.width - w); vc.log(t.left - x);"
            ),
        );
        assert_eq!(out.len(), 2, "{kind} {set}");
        for d in &out {
            assert!(d.as_f64().unwrap().abs() < 1e-6, "{kind} {set} moved or resized the item by {d}");
        }
        assert_eq!(back(&s), steps, "{kind} {set} made an undo step");
        if kind == "PathItem" {
            assert_eq!(s.active().unwrap().activated, stamp, "{set} switched documents");
        }
    }
    assert_eq!(s.active().unwrap().uid, front, "the front document stays in front");
    let st = s.document_mut(uid).unwrap();
    if let Some(NodeKind::Text(t)) = std::sync::Arc::make_mut(&mut st.doc).node_mut(id).map(|n| &mut n.kind) {
        t.cached_bounds = None;
        t.cached_baselines.clear();
    }
    let in_back = log(&mut s, "vc.log(app.documents[1].pageItems[0].width);");
    let index = s.documents().iter().position(|d| d.uid == uid).unwrap();
    s.execute("document.activate", &json!({"index": index})).unwrap();
    let in_front = log(&mut s, "vc.log(app.activeDocument.pageItems[0].width);");
    assert_eq!(in_back, in_front, "the width read in the back is the width read in front");
}

#[test]
fn a_copy_that_cannot_be_placed_is_deleted() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let a = rect(&mut s, 10.0, 10.0, 50.0, 50.0);
    let b = rect(&mut s, 30.0, 30.0, 50.0, 50.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("livePaint.make", &json!({})).unwrap();
    s.execute("text.create", &json!({"x": 200, "y": 200, "text": "Hi"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let before = format!("{:?}", s.active().unwrap().doc.layers);
    let (steps, step) = (undo_steps(&s), s.active().unwrap().history.step());
    // A Live Paint group takes no type, so the copy is refused after it was made.
    let out = log(
        &mut s,
        "var p = app.activeDocument.pageItems, n = p.length, g = p[1], t = p[0], m = '';\
         try { t.duplicate(g, ElementPlacement.INSIDE); } catch (e) { m = e.message; }\
         vc.log(m); vc.log(p.length === n);",
    );
    assert!(out[0].as_str().is_some_and(|m| m.contains("Live Paint takes paths")), "{out:?}");
    assert_eq!(out[1], json!(true));
    assert_eq!(format!("{:?}", s.active().unwrap().doc.layers), before);
    // The refused copy leaves no undo step and does not change the document's step.
    assert_eq!((undo_steps(&s), s.active().unwrap().history.step()), (steps, step));
    // Nor does it count toward the run's growth allowance: many refused copies stay within one
    // that a few kept copies would pass.
    crate::script::TEST_GROWTH.with(|g| g.set(Some(5)));
    let r = run(
        &mut s,
        "var p = app.activeDocument.pageItems, n = p.length, g = p[0], t = p[n - 1], refused = 0;\
         for (var k = 0; k < 20; k++) { try { t.duplicate(g, ElementPlacement.INSIDE); } catch (e) { refused++; } }\
         vc.log(refused);",
    );
    crate::script::TEST_GROWTH.with(|g| g.set(None));
    assert_eq!(r.unwrap()["log"], json!([20]));
}

#[test]
fn a_copy_of_an_object_with_a_large_id_is_the_copy() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    // The copy's id, 2^53 + 1, is not exact as a number.
    let big = 1u64 << 53;
    s.active_mut().unwrap().change_unsaved(|d| std::sync::Arc::make_mut(d).raise_next_id(big));
    let a = rect(&mut s, 10.0, 20.0, 30.0, 40.0);
    assert_eq!(a.0, big);
    let out = log(&mut s, "var i = app.activeDocument.pageItems[0], c = i.duplicate(); c.name = 'copy'; vc.log(c === i); vc.log(i.name);");
    assert_eq!(out, vec![json!(false), json!("")]);
    let d = &s.active().unwrap().doc;
    assert_eq!(d.node(NodeId(big + 1)).and_then(|n| n.name.clone()).as_deref(), Some("copy"));
    assert_eq!(d.node(a).unwrap().name, None);
}

#[test]
fn a_page_item_with_a_large_id_keeps_its_id() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let big = (1u64 << 53) + 1;
    s.active_mut().unwrap().change_unsaved(|d| std::sync::Arc::make_mut(d).raise_next_id(big));
    let a = rect(&mut s, 10.0, 20.0, 30.0, 40.0);
    assert_eq!(a.0, big);
    let out = log(&mut s, "var i = app.activeDocument.pageItems[0]; i.name = 'big'; vc.log(i.name); i.remove();");
    assert_eq!(out, vec![json!("big")]);
    assert!(s.active().unwrap().doc.node(a).is_none());
}

/// A path the script makes keeps its id when the id is past 2^53, where the script's numbers round.
#[test]
fn a_path_made_with_a_large_id_keeps_its_id() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let big = (1u64 << 53) + 1;
    s.active_mut().unwrap().change_unsaved(|d| std::sync::Arc::make_mut(d).raise_next_id(big));
    let out = log(&mut s, "var p = app.activeDocument.pathItems.rectangle(10, 10, 20, 20); p.name = 'big'; vc.log(p.name);");
    assert_eq!(out, vec![json!("big")]);
    let d = &s.active().unwrap().doc;
    assert_eq!(d.node(NodeId(big)).and_then(|n| n.name.clone()).as_deref(), Some("big"));
}

/// The values the presets hold count against the run's heap, a value assigned again in place of
/// the one before it.
#[test]
fn document_preset_values_are_bounded_by_the_runs_heap() {
    use crate::script::TEST_ENGINE_HEAP;
    TEST_ENGINE_HEAP.with(|h| h.set(Some(2 << 20)));
    let mut s = Session::new();
    // A title of 4,092 bytes, which with the loop counter stays within the 4,096 a title may have.
    let big = "var s = 'a'; while (s.length < 4092) s += 'a';";
    let again =
        format!("#targetengine presets\n{big} var p = new DocumentPreset(); for (var k = 0; k < 1000; k++) p.title = s + k; vc.log(p.title.length);");
    assert_eq!(log(&mut s, &again), vec![json!(4095)]);
    let many = format!(
        "#targetengine presets\n{big} var m = '';\
         try {{ for (var k = 0; k < 2000; k++) {{ var p = new DocumentPreset(); p.title = s; }} }} catch (e) {{ m = e.name + ': ' + e.message; }}\
         vc.log(k < 2000); vc.log(m);"
    );
    let out = log(&mut s, &many);
    TEST_ENGINE_HEAP.with(|h| h.set(None));
    assert_eq!(out[0], json!(true), "{out:?}");
    assert!(out[1].as_str().unwrap().starts_with("RangeError: the DocumentPreset settings"), "{out:?}");
}

/// An array a preset holds counts a whole value for each element: presets that each hold a
/// `documentBleedOffsetRect` of four numbers reach the run's heap after fewer presets than ones
/// that each hold an eight-byte `title`, which counts one value and its text.
#[test]
fn document_preset_arrays_count_each_element_they_hold() {
    use crate::script::TEST_ENGINE_HEAP;
    let made = |assign: &str| {
        TEST_ENGINE_HEAP.with(|h| h.set(Some(1 << 20)));
        let mut s = Session::new();
        let out = log(
            &mut s,
            &format!(
                "#targetengine presets\nvar m = '';\
                 try {{ for (var k = 0; k < 10000; k++) {{ var p = new DocumentPreset(); {assign} }} }} catch (e) {{ m = e.name + ': ' + e.message; }}\
                 vc.log(k); vc.log(m);"
            ),
        );
        TEST_ENGINE_HEAP.with(|h| h.set(None));
        assert!(out[1].as_str().unwrap().starts_with("RangeError: the DocumentPreset settings"), "{assign}: {out:?}");
        out[0].as_f64().unwrap()
    };
    let with_title = made("p.title = 'abcdefgh';");
    let with_rect = made("p.documentBleedOffsetRect = [1, 2, 3, 4];");
    assert!(with_rect < with_title, "{with_rect} presets with a rectangle, {with_title} with a title");
}

#[test]
fn document_preset_settings_are_limited_in_bytes() {
    use crate::script::TEST_ENGINE_HEAP;
    TEST_ENGINE_HEAP.with(|h| h.set(Some(2 << 20)));
    let mut s = Session::new();
    let out = log(
        &mut s,
        "#targetengine presets\nvar title = 'a'; while (title.length < 4092) title += 'a';\
         var presets = [];\
         for (var k = 0; k < 1000; k++) { var p = new DocumentPreset(); p.title = 'old'; presets.push(p); }\
         var message = '';\
         try { for (var k = 0; k < presets.length; k++) presets[k].title = title; }\
         catch (e) { message = e.name + ': ' + e.message; }\
         vc.log(message); vc.log(k > 0 && k < presets.length); vc.log(presets[k].title);\
         presets[0].title = 'x'; presets[k].title = title;\
         vc.log(presets[0].title); vc.log(presets[k].title === title);",
    );
    TEST_ENGINE_HEAP.with(|h| h.set(None));
    assert_eq!(
        out,
        vec![
            json!(format!("RangeError: the DocumentPreset settings would hold more than {} bytes", 2 << 20)),
            json!(true),
            json!("old"),
            json!("x"),
            json!(true),
        ]
    );
}

#[test]
fn a_new_document_preset_is_refused_past_the_byte_limit() {
    use crate::script::TEST_ENGINE_HEAP;
    let preset_bytes = 6 * std::mem::size_of::<vectorcraft_js::Data>() + "DocumentArtboardLayout.GridByRow".len();
    TEST_ENGINE_HEAP.with(|h| h.set(Some(2 << 20)));
    let mut s = Session::new();
    let out = log(
        &mut s,
        &format!(
            "#targetengine presets\nvar title = 'a'; while (title.length < 4092) title += 'a';\
             var first = new DocumentPreset(); first.title = title;\
             try {{ for (var k = 0; k < 2000; k++) {{ var p = new DocumentPreset(); p.title = title; }} }} catch (e) {{}}\
             var message = '';\
             try {{ for (var k = 0; k < 10000; k++) new DocumentPreset(); }}\
             catch (e) {{ message = e.name + ': ' + e.message; }}\
             vc.log(message); vc.log(k < 10000);\
             first.title = title.substring({preset_bytes});\
             vc.log((new DocumentPreset()).width);\
             var again = ''; try {{ new DocumentPreset(); }} catch (e) {{ again = e.name + ': ' + e.message; }}\
             vc.log(again);"
        ),
    );
    TEST_ENGINE_HEAP.with(|h| h.set(None));
    let message = json!(format!("RangeError: the DocumentPreset settings would hold more than {} bytes", 2 << 20));
    assert_eq!(out, vec![message.clone(), json!(true), json!(612), message]);
}

#[test]
fn document_preset_values_count_toward_the_data_a_run_passes() {
    // A 4 KiB title, set once, then read or handed to addDocument 512 times: 2 MiB, over a 1 MiB limit.
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 20)));
    let mut s = Session::new();
    let set = "var p = new DocumentPreset(); p.title = new Array(4097).join('t');";
    let read = failure(&mut s, &format!("{set} for (var i = 0; i < 512; i++) p.title;"));
    let added = failure(&mut s, &format!("{set} for (var i = 0; i < 512; i++) try {{ app.documents.addDocument('Print', p, 5); }} catch (e) {{}}"));
    let within = run(&mut s, &format!("{set} for (var i = 0; i < 8; i++) p.title;"));
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
    for e in [read, added] {
        assert!(e.contains("passed more data"), "{e}");
    }
    within.unwrap();
    assert!(s.documents().is_empty());
}

/// `getIsFileOpen` folds `\` into `/` and letter case only by Windows' rules: on macOS and Linux a
/// `\` is part of a file name, so `a\b.svg` is not the file `b.svg` in the folder `a`.
#[test]
fn get_is_file_open_compares_paths_by_the_platform_s_rules() {
    use crate::script::dom::path_key_on;
    assert_ne!(path_key_on("/tmp/work/a\\b.svg", false), path_key_on("/tmp/work/a/b.svg", false));
    assert_ne!(path_key_on("/tmp/work/A.svg", false), path_key_on("/tmp/work/a.svg", false));
    assert_eq!(path_key_on("/tmp/work/", false), path_key_on("/tmp/work", false));
    assert_eq!(path_key_on("C:\\Work\\A.svg", true), path_key_on("c:/work/a.svg", true));
    assert_eq!(path_key_on("C:\\Work\\", true), path_key_on("c:/work", true));
}

#[test]
fn a_new_layer_or_group_with_a_large_id_is_the_new_one() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    // The new ids, 2^53 + 1 and 2^53 + 3, are not exact as numbers.
    for (id, source) in
        [(1, "var l = app.activeDocument.layers.add(); l.name = 'made';"), (3, "var g = app.activeDocument.groupItems.add(); g.name = 'made';")]
    {
        let big = (1u64 << 53) + id;
        s.active_mut().unwrap().change_unsaved(|d| std::sync::Arc::make_mut(d).raise_next_id(big));
        run(&mut s, source).unwrap_or_else(|e| panic!("{source}: {e}"));
        let d = &s.active().unwrap().doc;
        assert_eq!(d.node(NodeId(big)).and_then(|n| n.name.clone()).as_deref(), Some("made"), "{source}");
    }
}

#[test]
fn a_loop_over_a_groups_path_items_builds_the_list_once() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let ids: Vec<u64> = (0..1000).map(|i| rect(&mut s, f64::from(i % 40) * 10.0, 10.0, 5.0, 5.0).0).collect();
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    // Reading `length` and `[i]` 1,000 times each stays within 512 KiB of data only when the list
    // of 1,000 paths is not built again for each read.
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 19)));
    let r = run(&mut s, "var P = app.activeDocument.groupItems[0].pathItems, n = 0; for (var i = 0; i < P.length; i++) if (P[i]) n++; vc.log(n);");
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
    assert_eq!(r.unwrap()["log"], json!([1000]));
}

/// A group's `pathItems.removeAll()` walks the group, not the document: emptying a group of two
/// paths beside 500 other paths looks at a handful of objects, and an empty group's looks at none.
#[test]
fn group_path_items_remove_all_walks_only_the_group() {
    let (mut s, a, b) = doc();
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    for i in 0..500 {
        rect(&mut s, f64::from(i % 25) * 10.0, f64::from(i / 25) * 10.0, 5.0, 5.0);
    }
    s.execute("select.none", &json!({})).unwrap();
    let start = crate::script::dom::REMOVE_ALL_VISITS.with(|n| n.get());
    let out = log(
        &mut s,
        "var g = app.activeDocument.groupItems[0]; g.pathItems.removeAll(); g.pathItems.removeAll();\
         vc.log(g.pathItems.length); vc.log(app.activeDocument.pathItems.length);",
    );
    let visits = crate::script::dom::REMOVE_ALL_VISITS.with(|n| n.get()) - start;
    assert_eq!(out, vec![json!(0), json!(500)]);
    assert!(visits <= 3, "{visits} objects walked to empty a group of two paths");
}

/// The walk of a group's `pathItems.removeAll()` is charged by the objects it looks at.
#[test]
fn group_path_items_remove_all_is_charged_for_its_walk() {
    // The least a run may pass for `src` to finish on a group of one path and a group of `n` others.
    let needed = |n: i32, src: &str| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let ids: Vec<u64> = (0..n).map(|i| rect(&mut s, f64::from(i % 40) * 10.0, 10.0, 5.0, 5.0).0).collect();
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        let inner = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        let path = rect(&mut s, 10.0, 60.0, 5.0, 5.0);
        s.execute("select.set", &json!({"ids": [inner, path.0]})).unwrap();
        s.execute("object.group", &json!({})).unwrap();
        s.execute("select.none", &json!({})).unwrap();
        let (mut refused, mut enough) = (0_u64, 1 << 16);
        while enough - refused > 1 {
            let limit = refused.midpoint(enough);
            crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(limit)));
            let r = run(&mut s, src);
            crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
            match r {
                Ok(_) => {
                    enough = limit;
                    if s.doc().unwrap().doc.node(path).is_none() {
                        s.execute("edit.undo", &json!({})).unwrap();
                    }
                }
                Err(e) => {
                    assert!(e.to_string().ends_with("(limit)"), "{e}");
                    refused = limit;
                }
            }
        }
        enough
    };
    // Finding the group lists the document's objects, which is charged for each object too.
    let more = |src: &str| needed(500, src) - needed(10, src);
    let listing = more("app.activeDocument.groupItems[0].pathItems.length;");
    assert_eq!(more("app.activeDocument.groupItems[0].pathItems.removeAll();") - listing, 490);
}

#[test]
fn a_loop_over_groups_and_their_items_lists_each_collection_once() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    for i in 0..5 {
        let x = f64::from(i) * 20.0;
        let (a, b) = (rect(&mut s, x, 0.0, 10.0, 10.0), rect(&mut s, x, 20.0, 10.0, 10.0));
        s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
        s.execute("object.group", &json!({})).unwrap();
    }
    // Both scripts make the same calls. The first reads the groups and each group's items in
    // turn; the second reads every group before any group's items, so it builds each list once.
    let nested = "var gs = app.activeDocument.groupItems, n = 0;\
                  for (var i = 0; i < gs.length; i++) { var p = gs[i].pageItems; for (var j = 0; j < p.length; j++) { p[j]; n++; } }\
                  vc.log(n);";
    let in_order = "var gs = app.activeDocument.groupItems, all = [], n = 0;\
                    for (var i = 0; i < gs.length; i++) { all.push(gs[i]); }\
                    for (var k = 0; k < all.length; k++) { var p = all[k].pageItems; for (var j = 0; j < p.length; j++) { p[j]; n++; } }\
                    vc.log(n);";
    crate::script::dom::ART_SCANS.with(|c| c.set(0));
    let a = run(&mut s, nested).unwrap();
    // The groups' list and each group's list are built once: 1 + 5 lists.
    let scans = crate::script::dom::ART_SCANS.with(std::cell::Cell::get);
    assert!(scans <= 6, "{scans} lists built for 5 groups");
    let b = run(&mut s, in_order).unwrap();
    assert_eq!((a["log"].clone(), b["log"].clone()), (json!([10]), json!([10])));
    assert_eq!(a["hostCalls"], b["hostCalls"], "{a}\n{b}");
    // A list built again for each lookup would add a host call to both. Building the document's
    // page items for `groupItems` counts one call.
    assert_eq!(a["hostCalls"], json!(51), "{a}");
}

/// A loop over `layers.length` and `layers[i]` lists the layers once while the document is
/// unchanged, so it looks at each layer a bounded number of times.
#[test]
fn a_loop_over_layers_lists_them_once() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    for _ in 0..39 {
        s.execute("layer.new", &json!({})).unwrap();
    }
    let n = s.active().unwrap().doc.layers.len() as u64;
    crate::script::dom::LAYER_SCANS.with(|c| c.set(0));
    let out = log(&mut s, "var L = app.activeDocument.layers, n = 0; for (var i = 0; i < L.length; i++) { L[i]; n++; } vc.log(n);");
    assert_eq!(out, vec![json!(n)]);
    let scans = crate::script::dom::LAYER_SCANS.with(std::cell::Cell::get);
    assert!(scans <= 2 * n, "{scans} nodes looked at for {n} layers");
}

/// Reading `zOrderPosition` for every layer lists the layers once while the document is unchanged.
#[test]
fn z_order_position_of_each_layer_lists_them_once() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    for _ in 0..39 {
        s.execute("layer.new", &json!({})).unwrap();
    }
    let n = s.active().unwrap().doc.layers.len() as u64;
    crate::script::dom::LAYER_SCANS.with(|c| c.set(0));
    let out = log(
        &mut s,
        "var L = app.activeDocument.layers, k = L.length, z = []; for (var i = 0; i < k; i++) { z.push(L[i].zOrderPosition); } vc.log(z[0]); vc.log(z[k - 1]);",
    );
    assert_eq!(out, vec![json!(n), json!(1)]);
    let scans = crate::script::dom::LAYER_SCANS.with(std::cell::Cell::get);
    assert!(scans <= 2 * n, "{scans} nodes looked at for {n} layers");
}

#[test]
fn layer_z_order_scans_are_charged_each_time() {
    let (mut s, ..) = doc();
    let repeated = "var l = app.activeDocument.layers[0]; for (var i = 0; i < 512; i++) l.zOrderPosition;";
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 16)));
    let small = run(&mut s, repeated);
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
    small.unwrap();
    for _ in 0..100 {
        s.execute("layer.new", &json!({})).unwrap();
    }
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 16)));
    let once = run(&mut s, "var l = app.activeDocument.layers[0]; l.zOrderPosition;");
    let large = run(&mut s, repeated);
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
    once.unwrap();
    let error = large.unwrap_err().to_string();
    assert!(error.contains("passed more data"), "{error}");
}

/// Setting `hasSelectedArtwork = true` on a layer whose art is all selected runs no command but
/// is still charged for the art it looks at.
#[test]
fn has_selected_artwork_charges_the_walk_when_nothing_is_added() {
    // `locked`: the art is locked, so nothing is selectable; otherwise it is all selected.
    let repeated = |n: usize, locked: bool| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let ids: Vec<u64> = (0..n).map(|i| rect(&mut s, i as f64, 0.0, 1.0, 1.0).0).collect();
        if locked {
            s.execute("object.setProps", &json!({"ids": ids, "locked": true})).unwrap();
            s.execute("select.none", &json!({})).unwrap();
        } else {
            s.execute("select.set", &json!({"ids": ids})).unwrap();
        }
        let steps = undo_steps(&s);
        crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 13)));
        let r = run(&mut s, "var l = app.activeDocument.layers[0]; for (var i = 0; i < 50; i++) l.hasSelectedArtwork = true;");
        crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
        assert_eq!(undo_steps(&s), steps);
        r
    };
    for locked in [false, true] {
        repeated(1, locked).unwrap();
        let error = repeated(200, locked).unwrap_err().to_string();
        assert!(error.contains("passed more data"), "{locked}: {error}");
    }
    // `false` on an empty layer is charged for the selection held in another layer, which stays.
    let deselect = |n: usize| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let ids: Vec<u64> = (0..n).map(|i| rect(&mut s, i as f64, 0.0, 1.0, 1.0).0).collect();
        s.execute("layer.new", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 13)));
        let r = run(&mut s, "var l = app.activeDocument.layers[0]; for (var i = 0; i < 50; i++) l.hasSelectedArtwork = false;");
        crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
        assert_eq!(s.active().unwrap().selection.objects.len(), n);
        r
    };
    deselect(1).unwrap();
    let error = deselect(200).unwrap_err().to_string();
    assert!(error.contains("passed more data"), "{error}");
}

/// Assigning `true` to a selected group's `selected` is charged for the partly selected paths it
/// looks through.
#[test]
fn selecting_a_group_again_charges_the_picked_paths_it_checks() {
    let repeated = |mode: &str| {
        let (mut s, a, b) = doc();
        let ids: Vec<u64> = (0..200).map(|i| rect(&mut s, f64::from(i), 200.0, 1.0, 1.0).0).collect();
        let group = s.execute("object.group", &json!({"ids": [a.0, b.0]})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [group]})).unwrap();
        let anchors = if mode == "picked" { json!([[0, 0]]) } else { json!([[0, 0], [0, 1], [0, 2], [0, 3]]) };
        let items: Vec<Value> = ids.iter().map(|id| json!({"id": id, "anchors": anchors})).collect();
        s.execute("select.anchorsMany", &json!({"items": items, "mode": "add"})).unwrap();
        let picks = s.active().unwrap().selection.anchors.len();
        assert_eq!(picks, if mode == "picked" { 200 } else { 0 });
        crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 15)));
        let r = run(&mut s, "var g = app.activeDocument.groupItems[0]; for (var i = 0; i < 150; i++) g.selected = true;");
        crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
        assert_eq!(s.active().unwrap().selection.anchors.len(), picks);
        r
    };
    repeated("whole").unwrap();
    let error = repeated("picked").unwrap_err().to_string();
    assert!(error.contains("passed more data"), "{error}");
}

/// Type on an open path of `points` points.
fn path_type(s: &mut Session, points: usize) -> u64 {
    let anchors: Vec<Value> = (0..points).map(|i| json!({"x": 10 + i, "y": 50 + i % 2})).collect();
    let path = s.execute("path.create", &json!({"anchors": anchors, "closed": false})).unwrap()["id"].as_u64().unwrap();
    let made = s.execute("text.createInPath", &json!({"path": path, "mode": "onPath", "text": "Path"})).unwrap();
    made["id"].as_u64().unwrap()
}

/// A run keeps the four type paths it read last, so reading five of them in turn measures each again
/// and is charged for its points. Reading four measures each once.
#[test]
fn type_paths_read_in_turn_are_charged_by_their_points() {
    let read = |paths: usize, points: usize| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
        for _ in 0..paths {
            path_type(&mut s, points);
        }
        crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 15)));
        let source = "var f = app.activeDocument.textFrames, p = [];\
            for (var i = 0; i < f.length; i++) p.push(f[i].textPath);\
            for (var i = 0; i < 100; i++) p[i % p.length].closed;";
        let r = run(&mut s, source);
        crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
        r
    };
    read(5, 2).unwrap();
    read(4, 100).unwrap();
    let e = read(5, 100).unwrap_err().to_string();
    assert!(e.contains("passed more data"), "{e}");
}

/// `selectedPathPoints` of a type path counts each point it gives toward the data a run may read.
#[test]
fn selected_path_points_are_charged_by_their_number() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let id = path_type(&mut s, 400);
    let mut read = |command: &str, params: Value| {
        s.execute(command, &params).unwrap();
        crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 14)));
        let r = run(&mut s, "var p = app.activeDocument.textFrames[0].textPath; for (var i = 0; i < 50; i++) p.selectedPathPoints;");
        crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
        r
    };
    read("select.none", json!({})).unwrap();
    let e = read("select.typePath", json!({"ids": [id]})).unwrap_err().to_string();
    assert!(e.contains("passed more data"), "{e}");
}

/// Reading `hasSelectedArtwork` is charged for every selected object it looks at.
#[test]
fn has_selected_artwork_charges_the_selection_it_reads() {
    let repeated = |n: usize| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let ids: Vec<u64> = (0..n).map(|i| rect(&mut s, i as f64, 0.0, 1.0, 1.0).0).collect();
        s.execute("layer.new", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 13)));
        let r = run(&mut s, "var l = app.activeDocument.layers[0]; for (var i = 0; i < 50; i++) l.hasSelectedArtwork;");
        crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
        r
    };
    repeated(1).unwrap();
    let error = repeated(200).unwrap_err().to_string();
    assert!(error.contains("passed more data"), "{error}");
}

/// The selection lists a group before the objects in it, in `pageItems`' order, and reading it
/// costs as much in a large document as in a small one.
#[test]
fn the_selection_follows_page_items_and_costs_the_same_in_a_large_document() {
    let (mut s, a, b) = doc();
    let c = rect(&mut s, 200.0, 200.0, 20.0, 20.0);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a.0, c.0, group]})).unwrap();
    let source = "var d = app.activeDocument, want = [], got = [];\
                  for (var i = 0; i < d.pageItems.length; i++) if (d.pageItems[i].selected) want.push(d.pageItems[i].typename + i);\
                  for (var i = 0; i < d.pageItems.length; i++) for (var j = 0; j < d.selection.length; j++)\
                    if (d.selection[j] === d.pageItems[i]) got[j] = d.pageItems[i].typename + i;\
                  vc.log([want, got]);";
    let out = log(&mut s, source);
    assert_eq!(out[0][0], out[0][1], "the selection is in pageItems' order");
    assert_eq!(out[0][0].as_array().map(Vec::len), Some(3));
    // Each pass edits the document, so nothing kept from the last read can be reused.
    let edits = "var d = app.activeDocument; for (var i = 0; i < 50; i++) d.selection[0].opacity = 50 + i % 2;";
    // The script's fuel, and the host's calls and the bytes they count, which hold the work the
    // host does for them: 64 KiB is less than one list of the large document's objects.
    let cost = |s: &mut Session| {
        crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 16)));
        let r = run(s, edits);
        crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
        let r = r.unwrap_or_else(|e| panic!("the reads went over: {e}"));
        (r["fuelUsed"].as_u64().unwrap(), r["hostCalls"].as_u64().unwrap())
    };
    s.execute("select.set", &json!({"ids": [c.0]})).unwrap();
    let small = cost(&mut s);
    // 3 objects doubled 11 times: 6,144.
    s.execute("select.all", &json!({})).unwrap();
    for _ in 0..11 {
        s.execute("edit.duplicate", &json!({})).unwrap();
        s.execute("select.all", &json!({})).unwrap();
    }
    s.execute("select.set", &json!({"ids": [c.0]})).unwrap();
    assert_eq!(small, cost(&mut s));
}

/// Building a collection's list again after an edit counts the objects it lists against the
/// run's allowance, so a loop that edits and reads `pageItems`, `pathItems` or `textFrames` in a
/// large document ends with the limit instead of walking the document each time for nothing.
#[test]
fn rebuilding_a_collection_after_an_edit_counts_against_the_run() {
    let (mut s, a, _) = doc();
    let source = |list: &str| {
        format!("var d = app.activeDocument, it = d.pageItems[0]; for (var i = 0; i < 40; i++) {{ it.opacity = 50 + i % 2; d.{list}.length; }}")
    };
    let lists = ["pageItems", "pathItems", "textFrames"];
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 20)));
    let small: Vec<bool> = lists.iter().map(|l| run(&mut s, &source(l)).is_ok()).collect();
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
    assert_eq!(small, vec![true; 3], "a small document stays under 1 MiB");
    // 2 objects doubled 11 times: 4,096, a list of 64 KiB each time it is built again.
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    for _ in 0..11 {
        s.execute("edit.duplicate", &json!({})).unwrap();
        s.execute("select.all", &json!({})).unwrap();
    }
    // Nothing selected, so putting the selection back after each edit passes no list of ids.
    s.execute("select.none", &json!({})).unwrap();
    for list in lists {
        crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 20)));
        let r = run(&mut s, &source(list));
        crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
        let e = r.map(|r| panic!("{list}: 40 lists of 4,096 objects stayed under 1 MiB: {r}")).unwrap_err().to_string();
        assert!(e.contains("passed more data to and from commands"), "{list}: {e}");
    }
}
