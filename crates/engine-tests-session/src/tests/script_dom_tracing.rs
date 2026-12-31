//! Tracing in the script object model: `trace()` on placed and raster items, the `PluginItem`, its
//! `TracingObject` and its `TracingOptions`, and the checks on what a script gives them.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::*;

include!("../../../engine/src/tests/support/script_dom_tracing.rs");

#[test]
fn trace_image_resolution_is_one_number_or_none() {
    let base = folder("resolution");
    let (mut s, image) = session(&base, false);
    let ppi = s.execute("image.info", &json!({"id": image.0})).unwrap()["ppi"][0].as_f64().unwrap();
    let out = log(
        &mut s,
        &base,
        "var r = app.activeDocument.rasterItems[0]; r.width = r.width * 2; r.height = r.height * 2;\
         var t = r.trace().tracing; vc.log(t.imageResolution); t.releaseTracing(); r.width = r.width * 2;\
         var m = ''; try { r.trace().tracing.imageResolution; } catch (e) { m = e.message; } vc.log(m);",
    );
    assert!((out[0].as_f64().unwrap() - ppi / 2.0).abs() < 1e-9, "{out:?}");
    assert_eq!(out[1], json!("the source image has no single resolution"));
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn expand_keeps_images_moved_and_duplicated_into_the_tracing() {
    let base = folder("expand-other-images");
    let (mut s, source) = session(&base, false);
    let png = base.join("main/disc.png");
    s.execute("file.place", &json!({"path": png.to_string_lossy(), "link": false})).unwrap();
    let out = log(
        &mut s,
        &base,
        "var d = app.activeDocument, p = d.rasterItems[1].trace(), r = d.rasterItems[0]; r.name = 'other';\
         r.duplicate(p, ElementPlacement.PLACEATEND); r.move(p, ElementPlacement.PLACEATBEGINNING);\
         var g = p.tracing.expandTracing(); vc.log(g.typename); vc.log(d.rasterItems.length); vc.log(r.name);",
    );
    assert_eq!(out, [json!("GroupItem"), json!(2), json!("other")]);
    let d = &s.active().unwrap().doc;
    assert!(d.node(source).is_none());
    let group = top(&s)[0];
    let images: Vec<_> = d.children(Some(group)).unwrap().iter().filter(|n| matches!(n.kind, NodeKind::Image(_))).collect();
    assert_eq!(images.len(), 2);
    assert!(images.iter().all(|n| n.name.as_deref() == Some("other")));
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn tracing_replacements_refuse_protected_artwork() {
    let base = folder("protected-replacements");
    for operation in ["trace", "retrace", "expand", "release", "view"] {
        for protection in ["locked", "hidden", "locked-layer", "hidden-layer", "locked-artboard"] {
            let (mut s, image) = session(&base, false);
            let (target, action) = if operation == "trace" {
                (image, "item.trace();")
            } else {
                let r = s.execute("imageTrace.make", &json!({"id": image.0})).unwrap();
                let action = match operation {
                    "retrace" => "item.tracing.tracingOptions.threshold = 90;",
                    "expand" => "item.tracing.expandTracing();",
                    "view" => "item.tracing.tracingOptions.viewVector = ViewVectorType.TRACINGVIEWVECTOROUTLINES;",
                    _ => "item.tracing.releaseTracing();",
                };
                (NodeId(r["id"].as_u64().unwrap()), action)
            };
            s.edit("Protect artwork", |d, _| {
                if protection == "locked-artboard" {
                    d.artboards[0].locked = true;
                } else {
                    let protected = if protection.ends_with("-layer") { d.layers[0].id } else { target };
                    let node = d.node_mut(protected).unwrap();
                    node.locked = protection.starts_with("locked");
                    node.visible = !protection.starts_with("hidden");
                }
                Ok(())
            })
            .unwrap();
            let before = vectorcraft_format::save(&s.active().unwrap().doc, false);
            let selection = s.active().unwrap().selection.clone();
            let steps = undo_steps(&s);
            let out = log(
                &mut s,
                &base,
                &format!("var item = app.activeDocument.pageItems[0], m = ''; try {{ {action} }} catch (e) {{ m = e.message; }} vc.log(m);"),
            );
            assert_eq!(out, [json!(format!("Cannot edit page item {}", target.0))], "{operation}: {protection}");
            assert_eq!(vectorcraft_format::save(&s.active().unwrap().doc, false), before, "{operation}: {protection}");
            assert_eq!(s.active().unwrap().selection, selection);
            assert_eq!(undo_steps(&s), steps);
        }
    }
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn copied_traces_remap_child_records_without_accepting_added_artwork() {
    let base = folder("retrace-copied-artwork");
    for (added, retraced) in [(false, false), (true, false), (false, true), (true, true)] {
        let (mut s, _) = session(&base, false);
        let retrace = if retraced { "o.threshold = 100;" } else { "" };
        let artwork = if added { "d.pathItems.rectangle(20, 20, 10, 10).move(copy, ElementPlacement.PLACEATEND);" } else { "" };
        let out = log(
            &mut s,
            &base,
            &format!(
                "var d = app.activeDocument, p = d.rasterItems[0].trace(), copy = p.duplicate(), o = copy.tracing.tracingOptions;\
                 {retrace} {artwork}\
                 var m = ''; try {{ o.threshold = 90; }} catch (e) {{ m = e.message; }}\
                 vc.log(m); vc.log(copy.isTracing); vc.log(o.threshold);"
            ),
        );
        let message = if added { "Cannot retrace a tracing containing added artwork" } else { "" };
        assert_eq!(out[..2], [json!(message), json!(true)], "added: {added}, retraced: {retraced}");
        if !added {
            assert_eq!(out[2], json!(90));
        }
    }
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn retrace_refuses_artwork_added_before_the_run() {
    let base = folder("retrace-earlier-artwork");
    for by_command in [false, true] {
        for reopen in [false, true] {
            let (mut s, image) = session(&base, false);
            let trace = if by_command {
                s.execute("imageTrace.make", &json!({"id": image.0})).unwrap();
                "var p = app.activeDocument.pageItems[0];"
            } else {
                "var p = app.activeDocument.rasterItems[0].trace();"
            };
            log(&mut s, &base, &format!("{trace} app.activeDocument.pathItems.rectangle(20, 20, 10, 10).move(p, ElementPlacement.PLACEATEND);"));
            let mut s = if reopen { reopened(&s) } else { s };
            let before = vectorcraft_format::save(&s.active().unwrap().doc, false);
            let steps = undo_steps(&s);
            let out = log(&mut s, &base, &retrace_item(0));
            assert_eq!(out, [json!(ADDED_ARTWORK)], "by command: {by_command}, reopened: {reopen}");
            assert_eq!(vectorcraft_format::save(&s.active().unwrap().doc, false), before, "by command: {by_command}, reopened: {reopen}");
            assert_eq!(undo_steps(&s), steps);
        }
    }
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn retrace_takes_a_tracing_whose_traced_objects_were_edited() {
    let base = folder("retrace-edited-artwork");
    for reopen in [false, true] {
        let (mut s, image) = session(&base, false);
        let group = NodeId(s.execute("imageTrace.make", &json!({"id": image.0})).unwrap()["id"].as_u64().unwrap());
        let made = s.active().unwrap().doc.node(group).and_then(|g| g.trace_made()).expect("the trace records what it made");
        let held = members(&s, group);
        assert!(held.len() > 1 && held.iter().all(|m| made.contains(*m)), "{held:?} {made:?}");
        assert!(!made.contains(group));
        let path = held[held.len() - 1];
        s.execute("object.move", &json!({"ids": [path.0], "dx": 5, "dy": 0})).unwrap();
        let mut s = if reopen { reopened(&s) } else { s };
        let out = log(&mut s, &base, &format!("{} vc.log(app.activeDocument.pageItems[0].tracing.tracingOptions.threshold);", retrace_item(0)));
        assert_eq!(out, [json!(""), json!(90)], "reopened: {reopen}");
    }
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn a_tracing_saved_without_its_record_is_checked_only_within_a_run() {
    let base = folder("retrace-legacy");
    for same_run in [false, true] {
        let (mut s, image) = session(&base, false);
        let group = NodeId(s.execute("imageTrace.make", &json!({"id": image.0})).unwrap()["id"].as_u64().unwrap());
        let doc = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().doc);
        let trace = doc.node_mut(group).and_then(|g| g.extras_if_any()).and_then(|e| e.trace.as_deref_mut()).unwrap();
        trace.as_object_mut().unwrap().remove(crate::doc::trace::TRACE_MADE);
        let add = "var r = app.activeDocument.pathItems.rectangle(20, 20, 10, 10); r.name = 'added'; r.move(app.activeDocument.pageItems[1], ElementPlacement.PLACEATEND);";
        let out = if same_run {
            log(&mut s, &base, &format!("{add} {}", retrace_item(0)))
        } else {
            log(&mut s, &base, add);
            log(&mut s, &base, &retrace_item(0))
        };
        let message = if same_run { ADDED_ARTWORK } else { "" };
        assert_eq!(out, [json!(message)], "same run: {same_run}");
        let mut named = false;
        s.active().unwrap().doc.walk(|n| named |= n.name.as_deref() == Some("added"));
        assert_eq!(named, same_run, "tracing again drops what was added, as before");
    }
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn a_tracing_saved_without_its_record_counts_artwork_added_through_its_paths() {
    let base = folder("retrace-legacy-paths");
    let (mut s, image) = session(&base, false);
    let group = NodeId(s.execute("imageTrace.make", &json!({"id": image.0})).unwrap()["id"].as_u64().unwrap());
    let doc = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().doc);
    let trace = doc.node_mut(group).and_then(|g| g.extras_if_any()).and_then(|e| e.trace.as_deref_mut()).unwrap();
    trace.as_object_mut().unwrap().remove(crate::doc::trace::TRACE_MADE);
    let held = members(&s, group);
    // The script reaches the tracing's paths before the tracing itself.
    let add = "var d = app.activeDocument, p = d.pathItems[0], r = d.pathItems.rectangle(20, 20, 10, 10);\
               r.name = 'added'; r.move(p, ElementPlacement.PLACEBEFORE);";
    let out = log(&mut s, &base, &format!("{add} {}", retrace_item(0)));
    assert_eq!(out, [json!(ADDED_ARTWORK)]);
    assert_eq!(members(&s, group).len(), held.len() + 1, "the added path stays in the tracing");
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn a_tracing_saved_without_its_record_is_checked_again_after_a_revert() {
    let base = folder("retrace-legacy-revert");
    let path = base.join("main/legacy.vectorcraft");
    for seen_first in [false, true] {
        for added in [false, true] {
            let (mut s, image) = session(&base, false);
            let group = NodeId(s.execute("imageTrace.make", &json!({"id": image.0})).unwrap()["id"].as_u64().unwrap());
            let doc = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().doc);
            let trace = doc.node_mut(group).and_then(|g| g.extras_if_any()).and_then(|e| e.trace.as_deref_mut()).unwrap();
            trace.as_object_mut().unwrap().remove(crate::doc::trace::TRACE_MADE);
            s.execute("file.saveAs", &json!({"path": path.to_string_lossy()})).unwrap();
            let held = members(&s, group);
            s.execute("edit.clear", &json!({"ids": [held[held.len() - 1].0]})).unwrap();
            let seen = if seen_first { "var p = app.activeDocument.pageItems[0];" } else { "app.activeDocument.pathItems[0].name = 'x';" };
            let add = if added {
                format!(
                    "var d = app.activeDocument, r = d.pathItems.rectangle(20, 20, 10, 10);\
                     r.move(d.pageItems[1], ElementPlacement.PLACEATEND); vc.run('file.saveAs', {{path: {}}}); r.name = 'after';",
                    json!(path.to_string_lossy())
                )
            } else {
                String::new()
            };
            let out = log(&mut s, &base, &format!("{seen} {add} vc.run('file.revert'); {}", retrace_item(0)));
            // A revert keeps the snapshot taken before it.
            let message = if added || seen_first { ADDED_ARTWORK } else { "" };
            assert_eq!(out, [json!(message)], "seen first: {seen_first}, added: {added}");
        }
    }
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn retrace_limit_counts_retraces_of_an_undone_group() {
    let base = folder("retrace-limit-undo");
    let (mut s, _) = session(&base, false);
    let out = log(
        &mut s,
        &base,
        "var p = app.activeDocument.rasterItems[0].trace(), o = p.tracing.tracingOptions, count = 0, m = '';\
         try { for (; count < 10001; count++) { o.threshold = 90; app.undo(); } } catch (e) { m = e.message; }\
         vc.log(count); vc.log(m); vc.log(p.isTracing);",
    );
    assert_eq!(out, [json!(10000), json!("a run traces a tracing again at most 10000 times"), json!(true)]);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn trace_and_option_changes_log_command_warnings() {
    let base = folder("trace-warnings");
    let (mut s, _) = session(&base, false);
    let png = base.join("main/wide.png");
    std::fs::write(&png, vectorcraft_trace::Raster::from_fn(1501, 2, |_, _| [0, 0, 0, 255]).encode_png()).unwrap();
    let placed = s.execute("file.place", &json!({"path": png.to_string_lossy(), "link": false})).unwrap();
    let image = placed["ids"][0].as_u64().unwrap();
    let made = s.execute("imageTrace.make", &json!({"id": image})).unwrap();
    let warnings = made["warnings"].as_array().unwrap().clone();
    assert!(!warnings.is_empty());
    s.execute("imageTrace.release", &json!({"id": made["id"]})).unwrap();
    let report = run(&mut s, &base, "var p = app.activeDocument.rasterItems[0].trace(); p.tracing.tracingOptions.threshold = 90;").unwrap();
    let lines = report["console"]["lines"].as_array().unwrap();
    let expected: Vec<_> = warnings.iter().map(|w| json!(format!("imageTrace.make: {}", w.as_str().unwrap()))).collect();
    assert_eq!(lines, &expected.iter().chain(&expected).cloned().collect::<Vec<_>>());
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn option_changes_log_why_no_paths_were_traced() {
    let base = folder("trace-no-paths-warning");
    let (mut s, image) = session(&base, false);
    let made = s.execute("imageTrace.make", &json!({"id": image.0, "params": {"keepColors": ["#ff00ff"]}})).unwrap();
    assert_eq!(made["paths"], json!(0));
    let warnings = made["warnings"].as_array().unwrap();
    assert!(warnings.iter().any(|w| w.as_str().unwrap().contains("Nothing was traced")));
    let report = run(&mut s, &base, "app.activeDocument.pageItems[0].tracing.tracingOptions.threshold = 90;").unwrap();
    let expected: Vec<_> = warnings.iter().map(|w| json!(format!("imageTrace.make: {}", w.as_str().unwrap()))).collect();
    assert_eq!(report["console"]["lines"], json!(expected));
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn tracing_parent_keeps_plugin_identity_after_retracing() {
    let base = folder("parent-identity");
    let (mut s, _) = session(&base, false);
    let out = log(
        &mut s,
        &base,
        "var p = app.activeDocument.rasterItems[0].trace(), t = p.tracing;\
         vc.log(t.parent === p); t.tracingOptions.threshold = 90; vc.log(t.parent === p);\
         vc.log(p.tracing.parent === p); t.tracingOptions.threshold = 100; vc.log(t.parent === p);",
    );
    assert_eq!(out, vec![json!(true); 4]);
    let _ = std::fs::remove_dir_all(base);
}

/// Tracing again gives the tracing another `uuid`. The one it had still names it in the same run,
/// and names nothing in a later run.
#[test]
fn a_uuid_read_before_retracing_names_the_tracing_in_the_same_run() {
    let base = folder("uuid-retrace");
    let (mut s, _) = session(&base, false);
    let out = log(
        &mut s,
        &base,
        "var d = app.activeDocument, p = d.rasterItems[0].trace(), old = p.uuid; p.tracing.tracingOptions.threshold = 90;\
         vc.log(p.uuid !== old); vc.log(d.getPageItemFromUuid(old) === p); vc.log(d.getPageItemFromUuid(p.uuid) === p); vc.log(old);",
    );
    assert_eq!(out[..3], [json!(true), json!(true), json!(true)]);
    let old = out[3].as_str().unwrap();
    let later = format!("try {{ app.activeDocument.getPageItemFromUuid('{old}'); }} catch (e) {{ vc.log(e.message); }}");
    assert_eq!(log(&mut s, &base, &later), [json!("Not found")]);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn plugin_is_tracing_refuses_a_replaced_source_without_reading_tracing() {
    let base = folder("plugin-replaced-source");
    let (mut s, source) = session(&base, false);
    s.execute("file.place", &json!({"path": base.join("main/disc.png").to_string_lossy(), "link": false})).unwrap();
    let out = log(
        &mut s,
        &base,
        &format!(
            "var d = app.activeDocument, p = d.rasterItems[1].trace(), r = d.rasterItems[0];\
             r.move(p, ElementPlacement.PLACEATEND); vc.run('edit.clear', {{ids: [{}]}}); var m = [];\
             try {{ p.isTracing; }} catch (e) {{ m.push(e.message); }}\
             try {{ p.tracing; }} catch (e) {{ m.push(e.message); }} vc.log(m);",
            source.0
        ),
    );
    assert_eq!(out, [json!(["Stale page item", "Stale page item"])]);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn tracing_handle_is_stale_when_another_image_replaces_its_source() {
    let base = folder("replaced-source");
    let (mut s, source) = session(&base, false);
    let png = base.join("main/disc.png");
    s.execute("file.place", &json!({"path": png.to_string_lossy(), "link": false})).unwrap();
    let out = log(
        &mut s,
        &base,
        &format!(
            "var d = app.activeDocument, p = d.rasterItems[1].trace(), t = p.tracing, o = t.tracingOptions, r = d.rasterItems[0];\
             r.move(p, ElementPlacement.PLACEATEND); vc.run('edit.clear', {{ids: [{}]}}); var m = [];\
             try {{ t.sourceArt; }} catch (e) {{ m.push(e.message); }}\
             try {{ t.pathCount; }} catch (e) {{ m.push(e.message); }}\
             try {{ o.threshold; }} catch (e) {{ m.push(e.message); }}\
             try {{ p.isTracing; }} catch (e) {{ m.push(e.message); }} vc.log(m);",
            source.0
        ),
    );
    assert_eq!(out, [json!(vec!["Stale page item"; 4])]);
    assert!(s.active().unwrap().doc.node(source).is_none());
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn tracing_replacements_preserve_direct_selection_of_other_paths() {
    for (name, finish) in [
        ("make", ""),
        ("retrace", "p.tracing.tracingOptions.threshold = 90;"),
        ("expand", "p.tracing.expandTracing();"),
        ("release", "p.tracing.releaseTracing();"),
    ] {
        let base = folder(&format!("direct-selection-{name}"));
        let (mut s, image) = session(&base, false);
        let mut paths = vec![];
        for x in [100, 200] {
            let r = s.execute("shape.rectangle", &json!({"x": x, "y": 100, "width": 20, "height": 20})).unwrap();
            paths.push(NodeId(r["id"].as_u64().unwrap()));
        }
        s.execute("select.anchors", &json!({"id": paths[0].0, "anchors": [[0, 1]], "mode": "set"})).unwrap();
        s.execute("select.segments", &json!({"id": paths[1].0, "segments": [[0, 1]], "mode": "add"})).unwrap();
        s.execute("select.add", &json!({"ids": [image.0]})).unwrap();
        let before = s.active().unwrap().selection.clone();
        log(&mut s, &base, &format!("var p = app.activeDocument.rasterItems[0].trace(); {finish}"));
        let after = &s.active().unwrap().selection;
        assert_eq!(after.anchors, before.anchors, "{name}");
        assert_eq!(after.segments, before.segments, "{name}");
        assert_eq!(after.objects.len(), before.objects.len(), "{name}");
        assert_eq!(after.objects[..2], paths, "{name}");
        if name == "release" {
            assert_eq!(after.objects[2], image);
        } else {
            assert_ne!(after.objects[2], image, "{name}");
            assert!(matches!(s.active().unwrap().doc.node(after.objects[2]).unwrap().kind, NodeKind::Group { .. }));
        }
        let _ = std::fs::remove_dir_all(base);
    }
}

#[test]
fn trace_external_retrace_undo_and_source_delete() {
    let base = folder("stale");
    let (mut s, image) = session(&base, false);
    let threshold = serde_json::to_value(vectorcraft_trace::TraceParams::default()).unwrap()["threshold"].clone();
    let out = log(
        &mut s,
        &base,
        &format!(
            "var d = app.activeDocument, m = [];\
             var p = d.rasterItems[0].trace(), t = p.tracing; d.selection = p; vc.run('imageTrace.make', {{}});\
             try {{ t.pathCount; }} catch (e) {{ m.push(e.message); }} try {{ p.isTracing; }} catch (e) {{ m.push(e.message); }}\
             var q = d.pageItems[0], u = q.tracing, o = u.tracingOptions; o.threshold = 90; vc.log(o.threshold); vc.log(q.isTracing);\
             vc.run('edit.undo'); vc.log(q.isTracing); vc.log(o.threshold); vc.log(u.pathCount > 0);\
             var r = ''; try {{ u.sourceArt.remove(); }} catch (e) {{ r = e.message; }} vc.log(r); vc.log(u.pathCount > 0);\
             vc.run('edit.clear', {{ids: [{}]}});\
             try {{ u.pathCount; }} catch (e) {{ m.push(e.message); }} try {{ q.isTracing; }} catch (e) {{ m.push(e.message); }}\
             vc.log(d.pageItems[0].typename); vc.log(m);",
            image.0
        ),
    );
    assert_eq!(out[..5], [json!(90), json!(true), json!(true), threshold, json!(true)], "the undo puts the first tracing back");
    assert!(out[5].as_str().is_some_and(|m| m.starts_with("cannot delete hidden or locked objects")), "{:?}", out[5]);
    assert_eq!(out[6], json!(true), "the refused remove leaves the tracing");
    assert_eq!(out[7], json!("GroupItem"), "a group without its source image is no longer a tracing");
    assert_eq!(out[8], json!(vec!["Stale page item"; 4]));
    let _ = std::fs::remove_dir_all(base);
}

/// A tracing's source image cannot be moved out of its tracing, and the refused move leaves the
/// document as it was.
#[test]
fn the_source_image_cannot_leave_its_tracing() {
    let base = folder("source-leaves");
    let (mut s, _) = session(&base, false);
    log(&mut s, &base, "app.activeDocument.rasterItems[0].trace().tracing.sourceArt.hidden = false;");
    let saved = vectorcraft_format::save(&s.active().unwrap().doc, false);
    let steps = undo_steps(&s);
    let out = log(
        &mut s,
        &base,
        "var d = app.activeDocument, p = d.pageItems[0], m = 'none';\
         try { p.tracing.sourceArt.move(p, ElementPlacement.PLACEBEFORE); } catch (e) { m = e.message; }\
         vc.log(m); vc.log(p.isTracing);",
    );
    assert_eq!(out, [json!("a tracing's source image cannot leave its tracing"), json!(true)]);
    assert_eq!(vectorcraft_format::save(&s.active().unwrap().doc, false), saved);
    assert_eq!(undo_steps(&s), steps);
    let _ = std::fs::remove_dir_all(base);
}

/// A tracing's shown source image cannot be removed, which would leave the tracing without it, and
/// the refused remove leaves the document as it was.
#[test]
fn a_shown_source_image_cannot_be_removed() {
    let base = folder("source-removed");
    let (mut s, _) = session(&base, false);
    log(&mut s, &base, "app.activeDocument.rasterItems[0].trace().tracing.sourceArt.hidden = false;");
    let saved = vectorcraft_format::save(&s.active().unwrap().doc, false);
    let steps = undo_steps(&s);
    let out = log(
        &mut s,
        &base,
        "var d = app.activeDocument, p = d.pageItems[0], m = 'none';\
         try { p.tracing.sourceArt.remove(); } catch (e) { m = e.message; }\
         vc.log(m); vc.log(p.isTracing);",
    );
    assert_eq!(out, [json!("a tracing's source image cannot leave its tracing"), json!(true)]);
    assert_eq!(vectorcraft_format::save(&s.active().unwrap().doc, false), saved);
    assert_eq!(undo_steps(&s), steps);
    let _ = std::fs::remove_dir_all(base);
}

/// Retracing and releasing discard the objects the trace made, so both refuse a tracing that holds
/// a locked one, before the document changes.
#[test]
fn retrace_and_release_refuse_locked_traced_artwork() {
    let base = folder("locked-traced-artwork");
    for action in ["p.tracing.tracingOptions.threshold = 90;", "p.tracing.releaseTracing();"] {
        let (mut s, image) = session(&base, false);
        let r = s.execute("imageTrace.make", &json!({"id": image.0})).unwrap();
        let group = NodeId(r["id"].as_u64().unwrap());
        let made = s.active().unwrap().doc.node(group).unwrap().children().unwrap()[1].id;
        s.edit("Lock traced artwork", |d, _| {
            d.node_mut(made).unwrap().locked = true;
            Ok(())
        })
        .unwrap();
        let before = vectorcraft_format::save(&s.active().unwrap().doc, false);
        let steps = undo_steps(&s);
        let out = log(
            &mut s,
            &base,
            &format!("var p = app.activeDocument.pageItems[0], m = ''; try {{ {action} }} catch (e) {{ m = e.message; }} vc.log(m);"),
        );
        assert_eq!(out, [json!(format!("Cannot edit page item {}", made.0))], "{action}");
        assert_eq!(vectorcraft_format::save(&s.active().unwrap().doc, false), before, "{action}");
        assert_eq!(undo_steps(&s), steps, "{action}");
    }
    let _ = std::fs::remove_dir_all(base);
}

/// The art of an opacity mask given to the tracing or to an object the trace made is added artwork
/// too: retracing and releasing discard it, so both refuse, before the document changes.
#[test]
fn retrace_and_release_refuse_added_opacity_mask_art() {
    let base = folder("mask-art");
    for on_group in [false, true] {
        for (action, refusal) in [
            ("p.tracing.tracingOptions.threshold = 90;", "Cannot retrace a tracing containing added artwork"),
            ("p.tracing.releaseTracing();", "Cannot release a tracing containing added artwork"),
        ] {
            let (mut s, image) = session(&base, false);
            let r = s.execute("imageTrace.make", &json!({"id": image.0})).unwrap();
            let group = NodeId(r["id"].as_u64().unwrap());
            let made = s.active().unwrap().doc.node(group).unwrap().children().unwrap()[1].id;
            let masked = if on_group { group } else { made };
            s.edit("Mask traced artwork", |d, _| {
                let art = crate::doc::Node::group(d.alloc_id(), vec![]);
                d.node_mut(masked).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
                Ok(())
            })
            .unwrap();
            let before = vectorcraft_format::save(&s.active().unwrap().doc, false);
            let steps = undo_steps(&s);
            let out = log(
                &mut s,
                &base,
                &format!("var p = app.activeDocument.pageItems[0], m = ''; try {{ {action} }} catch (e) {{ m = e.message; }} vc.log(m);"),
            );
            assert_eq!(out, [json!(refusal)], "{on_group} {action}");
            assert_eq!(vectorcraft_format::save(&s.active().unwrap().doc, false), before, "{on_group} {action}");
            assert_eq!(undo_steps(&s), steps, "{on_group} {action}");
        }
    }
    let _ = std::fs::remove_dir_all(base);
}

/// An opacity mask made from two objects the trace made keeps the mask art's id, which the tracing
/// records as made, but retracing and releasing still discard it, so both refuse.
#[test]
fn retrace_and_release_refuse_an_opacity_mask_made_from_traced_paths() {
    let base = folder("traced-mask");
    for (action, refusal) in [
        ("p.tracing.tracingOptions.threshold = 90;", "Cannot retrace a tracing containing added artwork"),
        ("p.tracing.releaseTracing();", "Cannot release a tracing containing added artwork"),
    ] {
        let (mut s, image) = session(&base, false);
        let r = s.execute("imageTrace.make", &json!({"id": image.0})).unwrap();
        let group = NodeId(r["id"].as_u64().unwrap());
        let kids: Vec<NodeId> = s.active().unwrap().doc.node(group).unwrap().children().unwrap().iter().map(|n| n.id).collect();
        assert!(kids.len() > 2, "{kids:?}");
        s.execute("select.set", &json!({"ids": [kids[1].0, kids[2].0]})).unwrap();
        s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
        let g = s.active().unwrap().doc.node(group).unwrap();
        assert!(g.children().unwrap().iter().any(|n| n.extras().mask.is_some()), "a traced path holds the mask");
        let before = vectorcraft_format::save(&s.active().unwrap().doc, false);
        let steps = undo_steps(&s);
        let out = log(
            &mut s,
            &base,
            &format!("var p = app.activeDocument.pageItems[0], m = ''; try {{ {action} }} catch (e) {{ m = e.message; }} vc.log(m);"),
        );
        assert_eq!(out, [json!(refusal)], "{action}");
        assert_eq!(vectorcraft_format::save(&s.active().unwrap().doc, false), before, "{action}");
        assert_eq!(undo_steps(&s), steps, "{action}");
    }
    let _ = std::fs::remove_dir_all(base);
}

/// A tracing saved without the record of what its trace made is checked against what it held when
/// the run first saw it; an opacity mask it already held then still counts as added artwork.
#[test]
fn retrace_and_release_refuse_a_mask_on_a_tracing_without_its_record() {
    let base = folder("unrecorded-mask");
    for (action, refusal) in [
        ("p.tracing.tracingOptions.threshold = 90;", "Cannot retrace a tracing containing added artwork"),
        ("p.tracing.releaseTracing();", "Cannot release a tracing containing added artwork"),
    ] {
        let (mut s, image) = session(&base, false);
        let r = s.execute("imageTrace.make", &json!({"id": image.0})).unwrap();
        let group = NodeId(r["id"].as_u64().unwrap());
        let made = s.active().unwrap().doc.node(group).unwrap().children().unwrap()[1].id;
        s.edit("Mask traced artwork of an older tracing", |d, _| {
            if let Some(t) = d.node_mut(group).unwrap().extras_mut().trace.as_deref_mut().and_then(Value::as_object_mut) {
                t.remove(vectorcraft_doc::trace::TRACE_MADE);
            }
            let art = crate::doc::Node::group(d.alloc_id(), vec![]);
            d.node_mut(made).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
            Ok(())
        })
        .unwrap();
        assert!(s.active().unwrap().doc.node(group).unwrap().trace_made().is_none());
        let before = vectorcraft_format::save(&s.active().unwrap().doc, false);
        let steps = undo_steps(&s);
        let out = log(
            &mut s,
            &base,
            &format!("var p = app.activeDocument.pageItems[0], m = ''; try {{ {action} }} catch (e) {{ m = e.message; }} vc.log(m);"),
        );
        assert_eq!(out, [json!(refusal)], "{action}");
        assert_eq!(vectorcraft_format::save(&s.active().unwrap().doc, false), before, "{action}");
        assert_eq!(undo_steps(&s), steps, "{action}");
    }
    let _ = std::fs::remove_dir_all(base);
}

/// The source image keeps its opacity mask through retracing and releasing, so its mask art is
/// not added artwork.
#[test]
fn retrace_and_release_take_a_source_image_with_an_opacity_mask() {
    let base = folder("source-mask");
    for action in ["p.tracing.tracingOptions.threshold = 90;", "p.tracing.releaseTracing();"] {
        let (mut s, image) = session(&base, false);
        s.edit("Mask the image", |d, _| {
            let art = crate::doc::Node::group(d.alloc_id(), vec![]);
            d.node_mut(image).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
            Ok(())
        })
        .unwrap();
        let mask = s.active().unwrap().doc.node(image).unwrap().extras().mask.clone();
        s.execute("imageTrace.make", &json!({"id": image.0})).unwrap();
        assert_eq!(s.active().unwrap().doc.node(image).unwrap().extras().mask, mask, "imageTrace.make: {action}");
        let out = log(
            &mut s,
            &base,
            &format!("var p = app.activeDocument.pageItems[0], m = ''; try {{ {action} }} catch (e) {{ m = e.message; }} vc.log(m);"),
        );
        assert_eq!(out, [json!("")], "{action}");
        assert_eq!(s.active().unwrap().doc.node(image).unwrap().extras().mask, mask, "{action}");
    }
    let _ = std::fs::remove_dir_all(base);
}

/// The `TracingOptions` and `TracingObject` members that are not implemented are left out of
/// `hasOwnProperty` and `reflect`, and still throw when read.
#[test]
fn unimplemented_tracing_members_are_not_reported() {
    let base = folder("unimplemented-members");
    let (mut s, _) = session(&base, false);
    let out = log(
        &mut s,
        &base,
        "var p = app.activeDocument.rasterItems[0].trace(), t = p.tracing, o = t.tracingOptions, m = '';\
         vc.log([o.hasOwnProperty('pathFitting'), t.hasOwnProperty('areaCount'), t.hasOwnProperty('pathCount')]);\
         vc.log([o.reflect.find('pathFitting') === null, t.reflect.find('areaCount') === null, t.reflect.find('pathCount') === null]);\
         try { t.areaCount; } catch (e) { m = e.message; } vc.log(m);",
    );
    assert_eq!(out, [json!([false, false, true]), json!([true, true, false]), json!("TracingObject.areaCount is not implemented")]);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn retraced_plugin_is_the_same_object_as_its_collection_handle() {
    let base = folder("retrace-identity");
    let (mut s, _) = session(&base, false);
    let out = log(
        &mut s,
        &base,
        "var d = app.activeDocument, p = d.rasterItems[0].trace(); vc.log(d.pageItems[0] === p);\
         p.tracing.tracingOptions.threshold = 90; vc.log(d.pageItems[0] === p); vc.log(app.selection[0] === p);\
         p.tracing.tracingOptions.threshold = 100; vc.log(d.pageItems[0] === p); vc.log(p.tracing.parent === d.pageItems[0]);",
    );
    assert_eq!(out, vec![json!(true); 5]);
    let _ = std::fs::remove_dir_all(base);
}

#[test]
fn loading_the_same_preset_in_bracket_form_does_not_trace_again() {
    let base = folder("retrace-bracket-preset");
    // Silhouettes then [Default] leaves the tracing with the stored name `[Default]`.
    for (first, second) in [("Default", "[Default]"), ("Silhouettes', '[Default]", "Default"), ("Silhouettes", "[silhouettes]")] {
        let (mut s, _) = session(&base, false);
        let out = log(
            &mut s,
            &base,
            &format!(
                "var o = app.activeDocument.rasterItems[0].trace().tracing.tracingOptions, names = ['{first}'];\
                 for (var i = 0; i < names.length; i++) o.loadFromPreset(names[i]); vc.log(o.preset);"
            ),
        );
        assert_eq!(out, [json!(first.rsplit('\'').next().unwrap())], "{first}");
        let before = vectorcraft_format::save(&s.active().unwrap().doc, false);
        let steps = undo_steps(&s);
        let out = log(&mut s, &base, &format!("vc.log(app.activeDocument.pageItems[0].tracing.tracingOptions.loadFromPreset('{second}'));"));
        assert_eq!(out, [json!(true)], "{first} then {second}");
        assert!(vectorcraft_format::save(&s.active().unwrap().doc, false) == before, "{first} then {second}: the document changed");
        assert_eq!(undo_steps(&s), steps, "{first} then {second}");
    }
    let _ = std::fs::remove_dir_all(base);
}
