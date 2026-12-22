//! Tests for cutter output: `cut.preview`, `cut.export` and the registration marks of `cut.marks`.

use serde_json::{Value, json};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn id_of(v: &Value) -> u64 {
    v["id"].as_u64().unwrap()
}

/// An open path through `pts`, selected.
fn line(s: &mut Session, pts: &[(f64, f64)]) -> u64 {
    let anchors: Vec<Value> = pts.iter().map(|(x, y)| json!({"x": x, "y": y})).collect();
    id_of(&s.execute("path.create", &json!({"anchors": anchors, "closed": false})).unwrap())
}

fn point(v: &Value) -> (f64, f64) {
    (v[0].as_f64().unwrap(), v[1].as_f64().unwrap())
}

#[test]
fn editable_type_cuts_like_outlines_and_stays_editable() {
    let mut s = session();
    let text = id_of(&s.execute("text.create", &json!({"x": 80, "y": 120, "size": 48, "text": "O"})).unwrap());
    let params = json!({"ids": [text]});
    let preview = s.execute("cut.preview", &params).unwrap();
    assert!(preview["paths"].as_array().unwrap().len() > 1, "{preview}");
    assert_eq!(preview["warnings"], json!([]));
    let line_id = line(&mut s, &[(10., 10.), (40., 10.)]);
    let group = id_of(&s.execute("object.group", &json!({"ids": [line_id, text]})).unwrap());
    s.execute("select.set", &json!({"ids": [group]})).unwrap();
    let doc = std::sync::Arc::clone(&s.doc().unwrap().doc);
    let (plan, live) = crate::cmd::cutjob::program(&s, &json!({"ids": [group, text]}), None).unwrap();
    assert!(plan.toolpaths.len() > preview["paths"].as_array().unwrap().len());
    assert!(std::sync::Arc::ptr_eq(&doc, &s.doc().unwrap().doc));
    s.execute("type.createOutlines", &json!({})).unwrap();
    let outlined = s.execute("cut.export", &json!({"ids": [group]})).unwrap();
    assert_eq!(live.to_stream(), vectorcraft_format::base64_decode(outlined["dataBase64"].as_str().unwrap()).unwrap());
}

#[test]
fn perspective_type_cuts_like_outlines_on_its_plane() {
    let mut s = session();
    s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
    let text = id_of(&s.execute("text.create", &json!({"x": 430, "y": 400, "size": 48, "text": "GO"})).unwrap());
    s.execute("text.setFormat", &json!({"ids": [text], "underline": true})).unwrap();
    s.execute("type.ruby", &json!({"id": text, "text": "go"})).unwrap();
    let params = json!({"ids": [text]});
    let flat = s.execute("cut.preview", &params).unwrap();
    s.execute("perspective.attach", &json!({"ids": [text], "plane": "right"})).unwrap();
    let projected = s.execute("cut.preview", &params).unwrap();
    assert_ne!(projected["paths"], flat["paths"]);
    let program = s.execute("cut.export", &params).unwrap();
    s.execute("perspective.editText", &json!({"id": text})).unwrap();
    let editing = std::sync::Arc::clone(&s.doc().unwrap().doc);
    assert_eq!(s.execute("cut.preview", &params).unwrap()["paths"], projected["paths"]);
    assert_eq!(s.execute("cut.export", &params).unwrap()["dataBase64"], program["dataBase64"]);
    assert!(std::sync::Arc::ptr_eq(&editing, &s.doc().unwrap().doc));
    assert_eq!(s.doc().unwrap().isolation, Some(NodeId(text)));
    let outlines = s.execute("type.createOutlines", &json!({})).unwrap();
    let cut = s.execute("cut.preview", &json!({"ids": outlines["ids"]})).unwrap();
    assert_eq!(projected["paths"], cut["paths"]);
}

#[test]
fn cut_traces_a_type_frame_only_while_a_painted_row_is_visible() {
    let mut s = session();
    let area = json!({"x": 20, "y": 20, "area": {"width": 120, "height": 60}, "size": 12, "text": "Cut"});
    let text = id_of(&s.execute("text.create", &area).unwrap());
    let params = json!({"ids": [text]});
    let bare = s.execute("cut.preview", &params).unwrap();
    s.execute("select.typePath", &params).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#0000ff"})).unwrap();
    s.execute("appearance.setItem", &json!({"index": 0, "visible": false})).unwrap();
    let stroked = s.execute("cut.preview", &params).unwrap();
    assert!(stroked["pathCount"].as_u64().unwrap() > bare["pathCount"].as_u64().unwrap());
    s.execute("appearance.setItem", &json!({"index": 1, "visible": false})).unwrap();
    assert_eq!(s.execute("cut.preview", &params).unwrap()["paths"], bare["paths"]);
}

#[test]
fn cut_warns_when_layout_omits_ruby_and_keeps_the_base_letters() {
    let mut s = session();
    let text = id_of(&s.execute("text.create", &json!({"x": 80, "y": 120, "text": "A"})).unwrap());
    let params = json!({"ids": [text]});
    let base = s.execute("cut.preview", &params).unwrap();
    s.execute("type.ruby", &json!({"id": text, "text": "a".repeat(250_000)})).unwrap();
    let preview = s.execute("cut.preview", &params).unwrap();
    assert_eq!(preview["paths"], base["paths"]);
    assert!(preview["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("ruby")));
}

#[test]
fn cut_warns_when_text_runs_out_of_its_frame() {
    let mut s = session();
    let params = json!({"x": 20, "y": 20, "area": {"width": 120, "height": 40}, "size": 12, "text": "Test ".repeat(50)});
    let text = id_of(&s.execute("text.create", &params).unwrap());
    let preview = s.execute("cut.preview", &json!({"ids": [text]})).unwrap();
    assert!(preview["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("overflow")));
}

#[test]
fn preview_gives_the_cut_in_document_space_and_changes_nothing() {
    let mut s = session();
    let r = id_of(&s.execute("shape.rectangle", &json!({"x": 100, "y": 50, "width": 72, "height": 72})).unwrap());
    s.execute("select.set", &json!({"ids": [r]})).unwrap();
    let doc = std::sync::Arc::clone(&s.doc().unwrap().doc);
    let undo = s.doc().unwrap().history.undo.len();
    let out = s.execute("cut.preview", &json!({"passes": 2, "copies": 2, "speed": 50})).unwrap();
    assert_eq!(out["pathCount"], 2);
    // Two copies of a 25.4 mm square, each cut twice.
    assert_eq!(out["paths"].as_array().unwrap().len(), 4);
    assert!((out["cutLength"].as_f64().unwrap() - 4.0 * 4.0 * 25.4).abs() < 1e-3, "{out}");
    // The first copy lies over the art; the second beside it, 5 mm (about 14.17 pt) to the right.
    let starts: Vec<(f64, f64)> = out["paths"].as_array().unwrap().iter().map(|p| point(&p[0])).collect();
    assert!(starts.iter().any(|&(x, y)| (x - 100.0).abs() < 1e-3 && (y - 50.0).abs() < 1e-3), "{starts:?}");
    assert!(starts.iter().any(|&(x, y)| (x - (172.0 + 5.0 * 72.0 / 25.4)).abs() < 1e-3 && (y - 50.0).abs() < 1e-3), "{starts:?}");
    let total = out["cutLength"].as_f64().unwrap() + out["travelLength"].as_f64().unwrap();
    assert!((out["seconds"].as_f64().unwrap() - total / 50.0).abs() < 1e-3, "{out}");
    assert_eq!(out["bounds"], json!([0.0, 0.0, 55.8, 25.4]));
    // Nothing in the document changed, and no undo step was recorded.
    assert!(std::sync::Arc::ptr_eq(&doc, &s.doc().unwrap().doc));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

#[test]
fn cut_preview_and_output_agree_when_rounding_moves_a_path_past_the_media() {
    let mut s = session();
    let r = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": pt(10.06), "height": pt(5.0)})).unwrap());
    // The rectangle fits the raw 10.06 mm width, but GP-GL's 0.1 mm steps put its right edge at 10.10 mm.
    let mut params = json!({"ids": [r], "language": "gpgl", "mediaWidth": 10.06, "mediaLength": 10.0});
    for cmd in ["cut.preview", "cut.dryRun", "cut.export"] {
        let error = s.execute(cmd, &params).unwrap_err().to_string();
        assert!(error.contains("past the media's width"), "{cmd}: {error}");
    }

    params["mediaWidth"] = json!(10.1);
    for cmd in ["cut.preview", "cut.dryRun", "cut.export"] {
        assert_eq!(s.execute(cmd, &params).unwrap()["pathCount"], 1, "{cmd}");
    }
}

#[test]
fn preview_cuts_repeated_ids_once() {
    let mut s = session();
    let l = line(&mut s, &[(0.0, 0.0), (72.0, 0.0)]);
    let out = s.execute("cut.preview", &json!({"ids": [l, l]})).unwrap();
    assert_eq!(out["pathCount"], 1);
}

#[test]
fn dry_run_keeps_a_path_named_alongside_its_live_ancestor() {
    let mut s = session();
    let path = id_of(&s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 72, "height": 54})).unwrap());
    let envelope = id_of(&s.execute("object.envelope.makeWithWarp", &json!({"style": "arc", "bend": 20})).unwrap());
    let only_path = s.execute("cut.dryRun", &json!({"ids": [path]})).unwrap();
    for ids in [[envelope, path], [path, envelope]] {
        let job = s.execute("cut.dryRun", &json!({"ids": ids})).unwrap();
        assert_eq!(job["pathCount"], 1);
        assert_eq!(job["transcript"], only_path["transcript"]);
        assert_eq!(job["bytes"], only_path["bytes"]);
        let warnings = job["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1, "{job}");
        assert!(warnings[0].as_str().unwrap().contains("envelopes"), "{job}");
    }
}

#[test]
fn preview_warns_when_only_a_path_inside_a_clip_group_is_requested() {
    let mut s = session();
    let path = line(&mut s, &[(0.0, 0.0), (72.0, 0.0)]);
    let clip = id_of(&s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 36, "height": 36})).unwrap());
    let group = id_of(&s.execute("object.clippingMask.make", &json!({"ids": [path, clip]})).unwrap());
    let whole = s.execute("cut.preview", &json!({"ids": [group]})).unwrap();
    let out = s.execute("cut.preview", &json!({"ids": [path]})).unwrap();
    assert_eq!(out["pathCount"], 1);
    assert_eq!(out["warnings"], whole["warnings"]);
    assert!(out["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().starts_with("clipping masks")), "{out}");
}

#[test]
fn preview_warns_once_about_shared_ancestor_effects_for_ids_and_selection() {
    let mut s = session();
    let a = line(&mut s, &[(0.0, 0.0), (72.0, 0.0)]);
    let b = line(&mut s, &[(0.0, 72.0), (72.0, 72.0)]);
    let group = id_of(&s.execute("object.group", &json!({"ids": [a, b]})).unwrap());
    s.execute("effect.apply", &json!({"ids": [group], "effect": "stylize.dropShadow", "params": {}, "item": null})).unwrap();
    for params in [json!({"ids": [a]}), json!({"ids": [a, b]}), json!({"ids": [group, a]})] {
        let out = s.execute("cut.preview", &params).unwrap();
        let warnings = out["warnings"].as_array().unwrap();
        assert_eq!(warnings.len(), 1, "{out}");
        assert!(warnings[0].as_str().unwrap().starts_with("effects"), "{out}");
    }
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let out = s.execute("cut.preview", &json!({})).unwrap();
    let warnings = out["warnings"].as_array().unwrap();
    assert_eq!(warnings.len(), 1, "{out}");
    assert!(warnings[0].as_str().unwrap().starts_with("effects"), "{out}");
}

#[test]
fn export_writes_the_program_to_a_file_or_returns_it() {
    let mut s = session();
    // 25.4 mm right, then 25.4 mm down.
    let l = line(&mut s, &[(10.0, 10.0), (82.0, 10.0), (82.0, 82.0)]);
    let dir = vectorcraft_testkit::TempDir::new("cut-export");
    let file = dir.join("corner.plt");
    let out = s.execute("cut.export", &json!({"ids": [l], "path": file.to_string_lossy()})).unwrap();
    let hpgl = b"IN;\nSP1;\nPU0,1016;\nPD1016,1016,1016,0;\nPU;\nSP0;\n".to_vec();
    assert_eq!(std::fs::read(&file).unwrap(), hpgl);
    assert_eq!(out["bytes"], hpgl.len());
    assert_eq!(out["language"], "hpgl");
    assert_eq!(out["warnings"], json!([]));
    let out = s.execute("cut.export", &json!({"ids": [l], "language": "gpgl"})).unwrap();
    let data = vectorcraft_format::base64_decode(out["dataBase64"].as_str().unwrap()).unwrap();
    assert_eq!(data, b"M0,0\x03D0,254\x03D254,254\x03M254,0\x03".to_vec());
    assert_eq!(out["warnings"], json!([]));
    let out = s.execute("cut.export", &json!({"ids": [l], "machine": "generic-dmpl"})).unwrap();
    let data = vectorcraft_format::base64_decode(out["dataBase64"].as_str().unwrap()).unwrap();
    assert_eq!(data, b";:\nEC1\nA\nU0,1000\nD1000,1000,1000,0\nU0,0\n@\n".to_vec());
    assert_eq!(out["language"], "dmpl");
    let listed = s.execute("cut.machines", &json!({})).unwrap();
    let dmpl = listed["languages"].as_array().unwrap().iter().find(|l| l["id"] == "dmpl").unwrap().clone();
    assert_eq!(dmpl["extension"], "dmpl");
    assert_eq!(dmpl["setsSpeed"], false);
}

#[test]
fn export_over_the_file_a_lossy_import_came_from_needs_acknowledge_loss() {
    let mut s = session();
    let l = line(&mut s, &[(10.0, 10.0), (82.0, 10.0)]);
    let dir = vectorcraft_testkit::TempDir::new("cut-export-lossy");
    let source = dir.join("art.eps");
    std::fs::write(&source, b"%!PS").unwrap();
    s.doc_mut().unwrap().imported_from = Some(source.to_string_lossy().into_owned());
    s.doc_mut().unwrap().import_losses = vec!["hidden text".into()];
    let e = s.execute("cut.export", &json!({"ids": [l], "path": source.to_string_lossy()})).unwrap_err().to_string();
    assert!(e.contains("acknowledgeLoss"), "{e}");
    assert_eq!(std::fs::read(&source).unwrap(), b"%!PS");
    // Another file, and no file at all, are written as before.
    let other = dir.join("cut.plt");
    s.execute("cut.export", &json!({"ids": [l], "path": other.to_string_lossy()})).unwrap();
    assert!(other.exists());
    s.execute("cut.export", &json!({"ids": [l]})).unwrap();
    s.execute("cut.export", &json!({"ids": [l], "path": source.to_string_lossy(), "acknowledgeLoss": true})).unwrap();
    assert!(std::fs::read(&source).unwrap().starts_with(b"IN;"));
}

#[test]
fn export_through_a_hard_link_to_the_lossy_source_needs_acknowledge_loss() {
    let mut s = session();
    let l = line(&mut s, &[(10.0, 10.0), (82.0, 10.0)]);
    let dir = vectorcraft_testkit::TempDir::new("cut-export-hardlink");
    let source = dir.join("art.eps");
    std::fs::write(&source, b"%!PS").unwrap();
    let linked = dir.join("linked.plt");
    std::fs::hard_link(&source, &linked).unwrap();
    s.doc_mut().unwrap().imported_from = Some(source.to_string_lossy().into_owned());
    s.doc_mut().unwrap().import_losses = vec!["hidden text".into()];
    let e = s.execute("cut.export", &json!({"ids": [l], "path": linked.to_string_lossy()})).unwrap_err().to_string();
    assert!(e.contains("acknowledgeLoss"), "{e}");
    assert_eq!(std::fs::read(&source).unwrap(), b"%!PS");
    let e = crate::cmd::cutjob::program(&s, &json!({"ids": [l]}), Some(&linked.to_string_lossy())).unwrap_err().to_string();
    assert!(e.contains("read from"), "{e}");
}

#[test]
fn the_program_to_send_refuses_the_lossy_source_and_keeps_the_encoding_warnings() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 3000, "height": 600})).unwrap();
    // 2,400 pt is about 847 mm: past the 32,767 units older HP-GL devices read.
    let l = line(&mut s, &[(10.0, 10.0), (2410.0, 10.0)]);
    let p = json!({"ids": [l], "language": "hpgl", "mediaWidth": 1000, "mediaLength": 1000});
    let previewed = s.execute("cut.preview", &p).unwrap();
    let past = |w: &Value| w.as_str().is_some_and(|w| w.contains("32,767"));
    assert!(!previewed["warnings"].as_array().unwrap().iter().any(past), "{previewed}");
    let (plan, program) = crate::cmd::cutjob::program(&s, &p, None).unwrap();
    assert!(plan.warnings.iter().any(|w| w.contains("32,767")), "{:?}", plan.warnings);
    let exported = s.execute("cut.export", &p).unwrap();
    assert_eq!(program.to_stream(), vectorcraft_format::base64_decode(exported["dataBase64"].as_str().unwrap()).unwrap());
    let dir = vectorcraft_testkit::TempDir::new("cut-send-lossy");
    let source = dir.join("art.eps");
    std::fs::write(&source, b"%!PS").unwrap();
    s.doc_mut().unwrap().imported_from = Some(source.to_string_lossy().into_owned());
    s.doc_mut().unwrap().import_losses = vec!["hidden text".into()];
    let e = crate::cmd::cutjob::program(&s, &p, Some(&source.to_string_lossy())).unwrap_err().to_string();
    assert!(e.contains("read from"), "{e}");
    assert!(crate::cmd::cutjob::program(&s, &p, Some(&dir.join("cut.plt").to_string_lossy())).is_ok());
}

#[test]
fn gpgl_previews_and_times_its_closing_move_below_the_cut() {
    let mut s = session();
    // 25.4 mm right, then 25.4 mm down: GP-GL then moves 25.4 mm left to park below the cut.
    let l = line(&mut s, &[(10.0, 10.0), (82.0, 10.0), (82.0, 82.0)]);
    let hpgl = s.execute("cut.preview", &json!({"ids": [l], "speed": 10})).unwrap();
    let gpgl = s.execute("cut.preview", &json!({"ids": [l], "speed": 10, "language": "gpgl"})).unwrap();
    let hpgl_travel = hpgl["travel"].as_array().unwrap();
    let gpgl_travel = gpgl["travel"].as_array().unwrap();
    assert_eq!(&gpgl_travel[1..hpgl_travel.len()], &hpgl_travel[1..]);
    assert_eq!(gpgl_travel.len(), hpgl_travel.len() + 1, "{gpgl}");
    // Each starts at its program's origin: GP-GL's at the media's top-left corner, where the cut
    // starts, and HP-GL's at the bottom-left, 25.4 mm (72 pt) below it.
    let near = |p: (f64, f64), q: (f64, f64)| (p.0 - q.0).abs() < 1e-3 && (p.1 - q.1).abs() < 1e-3;
    assert!(near(point(&gpgl_travel[0][0]), (10.0, 10.0)), "{gpgl}");
    assert!(near(point(&hpgl_travel[0][0]), (10.0, 82.0)), "{hpgl}");
    // The closing move starts where the cut ends and goes to the media's left edge, which the art's
    // left edge lies on.
    let [from, to] = [point(&gpgl_travel.last().unwrap()[0]), point(&gpgl_travel.last().unwrap()[1])];
    let end = point(gpgl["paths"].as_array().unwrap().last().unwrap().as_array().unwrap().last().unwrap());
    assert_eq!(from, end);
    assert!((to.0 - 10.0).abs() < 1e-3 && (to.1 - end.1).abs() < 1e-3, "{gpgl}");
    let length = |v: &Value| v["travelLength"].as_f64().unwrap();
    // GP-GL's 25.4 mm is the closing move; HP-GL's is the rise from its origin to the cut's start.
    assert!((length(&gpgl) - 25.4).abs() < 1e-3 && (length(&hpgl) - 25.4).abs() < 1e-3, "{hpgl} {gpgl}");
    for out in [&hpgl, &gpgl] {
        assert!((out["seconds"].as_f64().unwrap() - (out["cutLength"].as_f64().unwrap() + length(out)) / 10.0).abs() < 1e-3, "{out}");
    }
    let mut export = |language: &str| s.execute("cut.export", &json!({"ids": [l], "speed": 10, "language": language})).unwrap()["seconds"].clone();
    assert_eq!(export("gpgl"), gpgl["seconds"]);
    assert_eq!(export("hpgl"), hpgl["seconds"]);
    assert!(s.execute("cut.preview", &json!({"ids": [l], "language": "dxf"})).is_err());
}

#[test]
fn silhouette_previews_and_times_its_closing_move_in_every_command() {
    let mut s = session();
    let l = line(&mut s, &[(10.0, 10.0), (82.0, 10.0), (82.0, 82.0)]);
    let run = |s: &mut Session, cmd: &str, language: &str| s.execute(cmd, &json!({"ids": [l], "speed": 10, "language": language})).unwrap();
    let hpgl = run(&mut s, "cut.preview", "hpgl");
    let cameo = run(&mut s, "cut.preview", "silhouetteCameo4");
    // Both start with a head-up move from their origin: HP-GL's is 25.4 mm below the cut's start,
    // and the Silhouette dialect's is the media's top-left corner, where the cut starts. The
    // Silhouette dialect also parks the head 25.4 mm left of where the cut ends, as GP-GL does.
    for key in ["travel", "mediaTravel"] {
        assert_eq!(cameo[key].as_array().unwrap().len(), hpgl[key].as_array().unwrap().len() + 1, "{key} {cameo}");
    }
    let length = |v: &Value| v["travelLength"].as_f64().unwrap();
    assert!((length(&hpgl) - 25.4).abs() < 1e-3, "{hpgl}");
    assert!((length(&cameo) - 25.4).abs() < 1e-3, "{cameo}");
    let closing = &cameo["mediaTravel"].as_array().unwrap().last().unwrap();
    let flat: Vec<f64> = (0..2).flat_map(|i| (0..2).map(move |j| closing[i][j].as_f64().unwrap())).collect();
    for (got, want) in flat.iter().zip([25.4, 25.4, 0.0, 25.4]) {
        assert!((got - want).abs() < 1e-3, "{cameo}");
    }
    assert!((cameo["seconds"].as_f64().unwrap() - hpgl["seconds"].as_f64().unwrap()).abs() < 1e-3, "{hpgl} {cameo}");
    // Dry Run and Export give the same estimate as the preview.
    assert_eq!(run(&mut s, "cut.dryRun", "silhouetteCameo4")["seconds"], cameo["seconds"]);
    assert_eq!(run(&mut s, "cut.export", "silhouetteCameo4")["seconds"], cameo["seconds"]);
    assert_eq!(run(&mut s, "cut.dryRun", "hpgl")["seconds"], hpgl["seconds"]);
}

#[test]
fn a_roland_gx_job_is_written_in_camm_gl_iii_with_crlf_lines() {
    let mut s = session();
    // 25.4 mm right, then 25.4 mm down.
    let l = line(&mut s, &[(10.0, 10.0), (82.0, 10.0), (82.0, 82.0)]);
    let p = json!({"ids": [l], "machine": "roland-gx-24"});
    let dry = s.execute("cut.dryRun", &p).unwrap();
    assert_eq!(dry["language"], "cammGx24");
    // The transcript shows each command without its CR LF; the program carries both bytes.
    assert_eq!(dry["transcript"], json!(["IN;", "PA;", "PU0,1016;", "PD1016,1016;", "PD1016,0;", "PU;", "!PG;"]));
    let exported = s.execute("cut.export", &p).unwrap();
    let bytes = vectorcraft_format::base64_decode(exported["dataBase64"].as_str().unwrap()).unwrap();
    assert_eq!(bytes, b"IN;\r\nPA;\r\nPU0,1016;\r\nPD1016,1016;\r\nPD1016,0;\r\nPU;\r\n!PG;\r\n".to_vec());
    assert_eq!(dry["bytes"], json!(bytes.len()));
    let machines = s.execute("cut.machines", &json!({})).unwrap();
    let gx = machines["machines"].as_array().unwrap().iter().find(|m| m["id"] == "roland-gx-24").unwrap().clone();
    assert_eq!(gx["usb"], json!([0x0b75, 0x017d]));
    assert_eq!(gx["languages"], json!(["cammGx24"]));
    // It cuts 584 mm across and loads media up to 700 mm wide; a job may give that width.
    assert_eq!((gx["mediaWidth"].as_f64(), gx["mediaLoad"].as_f64()), (Some(584.0), Some(700.0)));
    assert!(s.execute("cut.preview", &json!({"ids": [l], "machine": "roland-gx-24", "mediaWidth": 700})).is_ok());
    assert!(s.execute("cut.preview", &json!({"ids": [l], "machine": "roland-gx-24", "mediaWidth": 701})).is_err());
    let generic = machines["machines"].as_array().unwrap().iter().find(|m| m["id"] == "generic-hpgl").unwrap();
    assert!(generic.get("mediaLoad").is_none(), "{generic}");
}

#[test]
fn export_appends_encoding_warnings_after_plan_warnings() {
    let mut s = session();
    let l = line(&mut s, &[(0.0, 0.0), (72.0, 0.0)]);
    s.execute("effect.apply", &json!({"ids": [l], "effect": "stylize.dropShadow", "params": {}, "item": null})).unwrap();
    let params = json!({"ids": [l], "position": [1000.0, 0.0]});
    let preview = s.execute("cut.preview", &params).unwrap();
    let out = s.execute("cut.export", &params).unwrap();
    let planned = preview["warnings"].as_array().unwrap();
    let warnings = out["warnings"].as_array().unwrap();
    assert!(!planned.is_empty(), "{preview}");
    assert_eq!(&warnings[..planned.len()], planned.as_slice());
    assert_eq!(warnings.len(), planned.len() + 1, "{out}");
    assert!(warnings.last().unwrap().as_str().unwrap().contains("older HP-GL devices may not read"), "{out}");
    let out = s.execute("cut.export", &json!({"ids": [l], "position": [1000.0, 0.0], "language": "gpgl"})).unwrap();
    assert_eq!(out["warnings"], preview["warnings"]);
}

#[test]
fn bad_parameters_are_refused_and_nothing_is_written() {
    let mut s = session();
    let l = line(&mut s, &[(0.0, 0.0), (72.0, 0.0)]);
    let dir = vectorcraft_testkit::TempDir::new("cut-refused");
    let file = dir.join("never.plt");
    let refused = |s: &mut Session, extra: Value| {
        let mut p = json!({"ids": [l], "path": file.to_string_lossy()});
        for (k, v) in extra.as_object().unwrap() {
            p[k] = v.clone();
        }
        assert!(s.execute("cut.export", &p).is_err(), "{p}");
    };
    refused(&mut s, json!({"language": "dxf"}));
    refused(&mut s, json!({"origin": "middle"}));
    refused(&mut s, json!({"position": [1]}));
    refused(&mut s, json!({"copies": 1.5}));
    refused(&mut s, json!({"columns": 0}));
    refused(&mut s, json!({"passes": 11}));
    refused(&mut s, json!({"scale": "2"}));
    refused(&mut s, json!({"speed": 0}));
    refused(&mut s, json!({"mediaWidth": 10}));
    refused(&mut s, json!({"rotate": 90}));
    assert!(!file.exists());
    // Nothing selected and no ids: nothing to cut.
    s.execute("select.set", &json!({"ids": []})).unwrap();
    assert!(s.execute("cut.preview", &json!({})).is_err());
}

#[test]
fn a_path_inside_a_hidden_group_is_not_cut() {
    let mut s = session();
    let shown = line(&mut s, &[(0.0, 0.0), (72.0, 0.0)]);
    let hidden = line(&mut s, &[(0.0, 100.0), (72.0, 100.0)]);
    let group = id_of(&s.execute("object.group", &json!({"ids": [hidden]})).unwrap());
    s.execute("object.hide", &json!({"ids": [group]})).unwrap();
    let out = s.execute("cut.preview", &json!({"ids": [shown, hidden]})).unwrap();
    assert_eq!(out["pathCount"], 1);
    assert!(point(&out["paths"][0][0]).1.abs() < 1e-3, "{out}");
    assert!(s.execute("cut.preview", &json!({"ids": [hidden]})).is_err());
}

/// `mm` in points.
fn pt(mm: f64) -> f64 {
    mm * 72.0 / 25.4
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn ids_of(v: &Value) -> Vec<u64> {
    v["ids"].as_array().unwrap().iter().map(|i| i.as_u64().unwrap()).collect()
}

#[test]
fn registration_marks_go_on_a_locked_layer_and_unchanged_marks_make_no_step() {
    let mut s = session();
    let before = undo_len(&s);
    let out = s.execute("cut.marks", &json!({})).unwrap();
    assert_eq!(out["changed"], true);
    assert_eq!(ids_of(&out).len(), 3);
    assert_eq!(out["origin"], json!([10.0, 10.0]));
    assert!((out["width"].as_f64().unwrap() - (800.0 * 25.4 / 72.0 - 20.0)).abs() < 1e-9, "{out}");
    assert_eq!(undo_len(&s), before + 1);
    let layer = NodeId(out["layer"].as_u64().unwrap());
    let d = &s.doc().unwrap().doc;
    let node = d.node(layer).unwrap();
    assert!(node.locked && node.name.as_deref() == Some("Registration Marks"));
    // The first mark is a filled square 10 mm in from the artboard's corner.
    let square = d.node(NodeId(ids_of(&out)[0])).unwrap();
    let NodeKind::Path { path, .. } = &square.kind else { panic!("the first mark is not a path") };
    let b = path.bounds().unwrap();
    assert!((b.x0 - pt(10.0)).abs() < 1e-9 && (b.y0 - pt(10.0)).abs() < 1e-9 && (b.width() - pt(5.0)).abs() < 1e-9, "{b:?}");

    // The same marks again: nothing changes and no step is recorded.
    let again = s.execute("cut.marks", &json!({})).unwrap();
    assert_eq!(again["changed"], false);
    assert_eq!(ids_of(&again), ids_of(&out));
    assert_eq!(undo_len(&s), before + 1);

    // Four marks replace the three, on the same layer, as one step that undo takes back.
    let four = s.execute("cut.marks", &json!({"system": "silhouette-4"})).unwrap();
    assert_eq!((four["layer"].as_u64(), ids_of(&four).len()), (Some(layer.0), 4));
    assert_eq!(s.doc().unwrap().doc.node(layer).unwrap().children().unwrap().len(), 4);
    assert_eq!(undo_len(&s), before + 2);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(layer).unwrap().children().unwrap().len(), 3);
}

#[test]
fn bad_registration_mark_settings_are_refused() {
    let mut s = session();
    for p in [
        json!({"system": "summa"}),
        json!({"margin": -1}),
        json!({"margin": 0}),
        json!({"margin": 101}),
        json!({"margin": "10"}),
        json!({"artboard": 3}),
    ] {
        assert!(s.execute("cut.marks", &p).is_err(), "{p}");
    }
    // The artboard is 600 pt (about 212 mm) tall: a 90 mm margin leaves the marks too close.
    assert!(s.execute("cut.marks", &json!({"margin": 90})).is_err());
    assert!(s.doc().unwrap().doc.layers.iter().all(|l| l.name.as_deref() != Some("Registration Marks")));
}

/// A 10 mm square 50 mm right and 60 mm down the artboard, and the registration marks.
fn marked_page(s: &mut Session) -> (u64, Value) {
    let r = id_of(&s.execute("shape.rectangle", &json!({"x": pt(50.0), "y": pt(60.0), "width": pt(10.0), "height": pt(10.0)})).unwrap());
    let marks = s.execute("cut.marks", &json!({})).unwrap();
    (r, marks)
}

#[test]
fn roland_marks_created_by_the_command_are_read_back_by_cut_preview() {
    for (system, language) in [("roland-3", "cammGx24"), ("roland-4", "cammGxPro")] {
        let mut s = session();
        let r = id_of(&s.execute("shape.rectangle", &json!({"x": pt(50.0), "y": pt(60.0), "width": pt(10.0), "height": pt(10.0)})).unwrap());
        s.execute("cut.marks", &json!({"system": system})).unwrap();
        let preview = s.execute("cut.preview", &json!({"ids": [r]})).unwrap();
        assert_eq!(preview["registration"]["system"], system);
        assert_eq!(preview["language"], language);
        assert_eq!(preview["pathCount"], 1, "registration marks must stay out of the job");
        let (ox, oy) = point(&preview["registration"]["origin"]);
        assert!((ox - 10.0).abs() < 1e-3 && (oy - (600.0 * 25.4 / 72.0 - 10.0)).abs() < 1e-3);
        let document = point(&preview["paths"][0][0]);
        let media = point(&preview["mediaPaths"][0][0]);
        assert!((document.0 - pt(media.0 + ox)).abs() < 0.01 && (document.1 - pt(media.1 + oy)).abs() < 0.01);
        assert!(s.execute("cut.preview", &json!({"ids": [r], "language": language})).is_ok());
        for wrong in ["hpgl", "silhouetteCameo4", if language == "cammGx24" { "cammGxPro" } else { "cammGx24" }] {
            assert!(s.execute("cut.preview", &json!({"ids": [r], "language": wrong})).is_err(), "{system}, {wrong}");
        }
    }
}

#[test]
fn registration_corners_reject_handles_on_either_side() {
    for which in ["in", "out"] {
        let mut s = session();
        let (r, marks) = marked_page(&mut s);
        let params = json!({"ids": [r]});
        assert!(s.execute("cut.preview", &params).is_ok());
        s.execute("layer.setProps", &json!({"id": marks["layer"], "locked": false})).unwrap();
        let id = ids_of(&marks)[1];
        let anchor = s.doc().unwrap().doc.node(NodeId(id)).unwrap().anchor_path().unwrap().subpaths[0].anchors[1];
        s.execute(
            "path.setHandle",
            &json!({"id": id, "anchor": 1, "which": which, "x": anchor.p.x - pt(1.0), "y": anchor.p.y + pt(1.0), "independent": true}),
        )
        .unwrap();
        let error = s.execute("cut.preview", &params).unwrap_err().to_string();
        assert!(error.contains("without handles"), "{error}");
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.execute("cut.preview", &params).is_ok());
    }
}

#[test]
fn registration_duplicate_closing_anchors_are_only_accepted_for_straight_squares() {
    for system in ["silhouette", "roland-3", "roland-4"] {
        let mut s = session();
        let (r, _) = marked_page(&mut s);
        let marks = s.execute("cut.marks", &json!({"system": system})).unwrap();
        let params = json!({"ids": [r]});
        assert!(s.execute("cut.preview", &params).is_ok());
        s.execute("layer.setProps", &json!({"id": marks["layer"], "locked": false})).unwrap();
        let id = ids_of(&marks)[0];
        let path = s.doc().unwrap().doc.node(NodeId(id)).unwrap().anchor_path().unwrap();
        let mut anchors: Vec<Value> = path.subpaths[0]
            .anchors
            .iter()
            .map(|a| json!({"x": a.p.x, "y": a.p.y, "in": [a.h_in.x, a.h_in.y], "out": [a.h_out.x, a.h_out.y]}))
            .collect();
        anchors.push(json!({"x": anchors[0]["x"], "y": anchors[0]["y"]}));
        s.execute("path.setAnchors", &json!({"id": id, "subpaths": [{"closed": true, "anchors": anchors}]})).unwrap();
        if system == "silhouette" {
            assert!(s.execute("cut.preview", &params).is_ok(), "a straight square may repeat its first anchor");
        } else {
            let error = s.execute("cut.preview", &params).unwrap_err().to_string();
            assert!(error.contains("four anchors"), "{error}");
        }
        s.execute("edit.undo", &json!({})).unwrap();
        assert!(s.execute("cut.preview", &params).is_ok());
    }
}

#[test]
fn registration_circles_validate_anchor_order_and_both_handles() {
    let mut s = session();
    let (r, _) = marked_page(&mut s);
    let marks = s.execute("cut.marks", &json!({"system": "roland-3"})).unwrap();
    s.execute("layer.setProps", &json!({"id": marks["layer"], "locked": false})).unwrap();
    let id = ids_of(&marks)[0];
    let path = s.doc().unwrap().doc.node(NodeId(id)).unwrap().anchor_path().unwrap();
    let original = path.subpaths[0].anchors.contiguous().as_ref().to_vec();
    for reverse in [false, true] {
        for start in 0..4 {
            let mut anchors: Vec<Value> = (0..4)
                .map(|i| {
                    let a = original[if reverse { (start + 4 - i) % 4 } else { (start + i) % 4 }];
                    let (incoming, outgoing) = if reverse { (a.h_out, a.h_in) } else { (a.h_in, a.h_out) };
                    json!({"x": a.p.x, "y": a.p.y, "in": [incoming.x, incoming.y], "out": [outgoing.x, outgoing.y]})
                })
                .collect();
            s.execute("path.setAnchors", &json!({"id": id, "subpaths": [{"closed": true, "anchors": anchors}]})).unwrap();
            assert!(s.execute("cut.preview", &json!({"ids": [r]})).is_ok());
            anchors.swap(1, 2);
            s.execute("path.setAnchors", &json!({"id": id, "subpaths": [{"closed": true, "anchors": anchors}]})).unwrap();
            assert!(s.execute("cut.preview", &json!({"ids": [r]})).is_err());
        }
    }
    for which in ["in", "out"] {
        let anchors: Vec<Value> =
            original.iter().map(|a| json!({"x": a.p.x, "y": a.p.y, "in": [a.h_in.x, a.h_in.y], "out": [a.h_out.x, a.h_out.y]})).collect();
        s.execute("path.setAnchors", &json!({"id": id, "subpaths": [{"closed": true, "anchors": anchors}]})).unwrap();
        let a = original[0];
        s.execute("path.setHandle", &json!({"id": id, "anchor": 0, "which": which, "x": a.p.x, "y": a.p.y, "independent": true})).unwrap();
        assert!(s.execute("cut.preview", &json!({"ids": [r]})).is_err());
    }
}

#[test]
fn registration_circle_bounds_include_the_full_radius_in_document_points() {
    for system in ["roland-3", "roland-4"] {
        for (dx, dy) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
            let mut s = session();
            let (r, _) = marked_page(&mut s);
            let marks = s.execute("cut.marks", &json!({"system": system, "margin": 0.25})).unwrap();
            let params = json!({"ids": [r]});
            assert!(s.execute("cut.preview", &params).is_ok());
            s.execute("layer.setProps", &json!({"id": marks["layer"], "locked": false})).unwrap();
            s.execute("select.set", &json!({"ids": ids_of(&marks)})).unwrap();
            s.execute("object.move", &json!({"dx": pt(dx), "dy": pt(dy)})).unwrap();
            let error = s.execute("cut.preview", &params).unwrap_err().to_string();
            assert!(error.contains("do not lie on one artboard"), "{system}, {dx}, {dy}: {error}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert!(s.execute("cut.preview", &params).is_ok());
        }
    }
}

#[test]
fn with_registration_marks_the_cut_follows_the_page_and_never_cuts_the_marks() {
    let mut s = session();
    let (r, marks) = marked_page(&mut s);
    let mut ids = ids_of(&marks);
    ids.push(r);
    let out = s.execute("cut.preview", &json!({ "ids": ids })).unwrap();
    // The marks are left out of the cut.
    assert_eq!(out["pathCount"], 1, "{out}");
    assert_eq!(out["registration"]["system"], "silhouette");
    assert_eq!(out["registration"]["origin"], json!([10.0, 10.0]));
    // Measured from the first mark, and drawn over the art.
    assert_eq!(out["bounds"][0], 40.0);
    assert_eq!(out["bounds"][1], 50.0);
    let start = point(&out["paths"][0][0]);
    assert!((start.0 - pt(50.0)).abs() < 1e-3 && (start.1 - pt(60.0)).abs() < 1e-3, "{out}");
    // A layout does not apply to a cut that follows the printed page.
    assert!(s.execute("cut.preview", &json!({"ids": [r], "scale": 2})).is_err());
    // Only the marks: nothing to cut.
    assert!(s.execute("cut.preview", &json!({"ids": ids_of(&marks)})).is_err());
}

#[test]
fn the_exported_program_searches_for_the_marks_before_it_cuts() {
    let mut s = session();
    let (r, _) = marked_page(&mut s);
    let out = s.execute("cut.export", &json!({"ids": [r], "language": "silhouetteCameo4"})).unwrap();
    let data = vectorcraft_format::base64_decode(out["dataBase64"].as_str().unwrap()).unwrap();
    let at = out["waitAtByte"].as_u64().unwrap() as usize;
    let (before, after) = data.split_at(at);
    let before_text = String::from_utf8_lossy(before);
    // The last command before the wait is the mark search itself.
    let last = before_text.strip_suffix('\x03').and_then(|t| t.rsplit('\x03').next());
    assert!(last.is_some_and(|c| c.starts_with("TB123,")), "{last:?} in {out}");
    // No cutting command goes to the machine before the search, and the cut follows it.
    let cuts = |bytes: &[u8]| String::from_utf8_lossy(bytes).split('\x03').filter(|c| c.starts_with('D') || c.starts_with("BZ")).count();
    assert_eq!(cuts(before), 0, "{before_text:?}");
    assert!(cuts(after) > 0, "{out}");
    // HP-GL and plain GP-GL have no mark search.
    assert!(s.execute("cut.export", &json!({"ids": [r], "language": "hpgl"})).is_err());
    assert!(s.execute("cut.export", &json!({"ids": [r], "language": "gpgl"})).is_err());
    // Every Silhouette generation searches for the marks.
    for language in ["silhouetteLegacy", "silhouetteCameo3"] {
        let out = s.execute("cut.export", &json!({"ids": [r], "language": language})).unwrap();
        assert!(out["waitAtByte"].is_u64(), "{language}: {out}");
    }
}

#[test]
fn a_marked_job_without_a_language_is_cut_and_previewed_in_silhouette() {
    let mut s = session();
    let (r, _) = marked_page(&mut s);
    let out = s.execute("cut.export", &json!({"ids": [r]})).unwrap();
    assert_eq!(out["language"], "silhouetteCameo4", "{out}");
    assert!(out["waitAtByte"].is_u64(), "{out}");
    // With a machine, its first Silhouette language.
    let cameo3 = s.execute("cut.export", &json!({"ids": [r], "machine": "silhouette-cameo-3"})).unwrap();
    assert_eq!(cameo3["language"], "silhouetteCameo3", "{cameo3}");
    // The preview's travel starts at the first mark, as the Silhouette program does.
    let omitted = s.execute("cut.preview", &json!({"ids": [r]})).unwrap();
    let silhouette = s.execute("cut.preview", &json!({"ids": [r], "language": "silhouetteCameo4"})).unwrap();
    assert_eq!(omitted, silhouette);
    let start = point(&omitted["travel"][0][0]);
    assert!((start.0 - pt(10.0)).abs() < 1e-3 && (start.1 - pt(10.0)).abs() < 1e-3, "{omitted}");
    for language in ["hpgl", "gpgl"] {
        for cut in ["cut.preview", "cut.dryRun"] {
            let error = s.execute(cut, &json!({"ids": [r], "language": language})).unwrap_err().to_string();
            assert!(error.contains("need a Silhouette language"), "{cut} {language}: {error}");
        }
    }
    // A job without marks still defaults to HP-GL.
    let mut plain = session();
    let l = id_of(&plain.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap());
    assert_eq!(plain.execute("cut.export", &json!({"ids": [l]})).unwrap()["language"], "hpgl");
}

#[test]
fn moving_hiding_or_deleting_the_marks_updates_or_clears_the_registration() {
    let mut s = session();
    let (r, marks) = marked_page(&mut s);
    let layer = marks["layer"].as_u64().unwrap();
    let width = s.execute("cut.preview", &json!({"ids": [r]})).unwrap()["registration"]["width"].as_f64().unwrap();
    // Unlock the layer and move the top-right mark 5 mm right.
    s.execute("layer.setProps", &json!({"id": layer, "locked": false})).unwrap();
    s.execute("select.set", &json!({"ids": [ids_of(&marks)[1]]})).unwrap();
    s.execute("object.move", &json!({"dx": pt(5.0), "dy": 0})).unwrap();
    let moved = s.execute("cut.preview", &json!({"ids": [r]})).unwrap();
    assert!((moved["registration"]["width"].as_f64().unwrap() - (width + 5.0)).abs() < 1e-3, "{moved}");
    // A hidden marks layer is not printed: no registration, and the layout applies again.
    s.execute("layer.setProps", &json!({"id": layer, "visible": false})).unwrap();
    let hidden = s.execute("cut.preview", &json!({"ids": [r], "scale": 2})).unwrap();
    assert_eq!(hidden["registration"], Value::Null);
    // Deleting the marks clears the registration; the export takes HP-GL again.
    s.execute("layer.setProps", &json!({"id": layer, "visible": true})).unwrap();
    s.execute("select.set", &json!({"ids": ids_of(&marks)})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    let cleared = s.execute("cut.preview", &json!({"ids": [r]})).unwrap();
    assert_eq!(cleared["registration"], Value::Null);
    assert!(s.execute("cut.export", &json!({"ids": [r]})).is_ok());
}

#[test]
fn registration_marks_with_strokes_outside_the_artboard_are_refused() {
    let mut s = session();
    let (r, _) = marked_page(&mut s);
    let marks = s.execute("cut.marks", &json!({"margin": 0.25})).unwrap();
    assert!(s.execute("cut.preview", &json!({"ids": [r]})).is_ok());
    let layer = marks["layer"].as_u64().unwrap();
    s.execute("layer.setProps", &json!({"id": layer, "locked": false})).unwrap();
    s.execute("select.set", &json!({"ids": [ids_of(&marks)[1]]})).unwrap();
    // The outline stays on the artboard and level with the first mark, but the stroke crosses its edge.
    s.execute("object.move", &json!({"dx": pt(0.2), "dy": 0})).unwrap();
    let error = s.execute("cut.preview", &json!({"ids": [r]})).unwrap_err().to_string();
    assert!(error.contains("do not lie on one artboard"), "{error}");
}

#[test]
fn marks_on_an_artboard_inside_another_are_measured_from_their_own_artboard() {
    let mut s = session();
    // Artboard 1 lies inside artboard 0 (800 x 600 at the origin).
    s.execute("artboard.new", &json!({"x": 100, "y": 100, "width": 500, "height": 400})).unwrap();
    let r = id_of(&s.execute("shape.rectangle", &json!({"x": 100.0 + pt(50.0), "y": 100.0 + pt(60.0), "width": 20, "height": 20})).unwrap());
    s.execute("cut.marks", &json!({"artboard": 1})).unwrap();
    let out = s.execute("cut.preview", &json!({"ids": [r]})).unwrap();
    assert_eq!(out["registration"]["origin"], json!([10.0, 10.0]), "{out}");
    assert_eq!(out["bounds"][0], 40.0);
}

#[test]
fn registration_marks_that_have_no_printed_appearance_are_refused() {
    for (command, target, params, problem) in [
        ("object.setProps", 0, json!({"opacity": 0}), "zero opacity"),
        ("object.setProps", 3, json!({"opacity": 0}), "layer has zero opacity"),
        ("object.setProps", 0, json!({"opacity": 0.5}), "a registration mark must be painted with a solid color at full opacity"),
        ("object.setProps", 3, json!({"opacity": 0.5}), "layer must be at full opacity"),
        ("object.setProps", 0, json!({"opacity": 50}), "a registration mark must be painted with a solid color at full opacity"),
        ("object.setProps", 3, json!({"opacity": 50}), "layer must be at full opacity"),
        ("object.setProps", 0, json!({"blend": "screen"}), "a registration mark must use the Normal blending mode"),
        ("object.setProps", 3, json!({"blend": "screen"}), "the Registration Marks layer must use the Normal blending mode"),
        ("transparency.set", 0, json!({"item": 0, "blend": "screen"}), "a registration mark's fill must use the Normal blending mode"),
        ("transparency.set", 1, json!({"item": 1, "blend": "screen"}), "a registration mark's stroke must use the Normal blending mode"),
        ("paint.setFill", 0, json!({"none": true}), "no visible fill"),
        ("paint.setFill", 0, json!({"opacity": 0}), "no visible fill"),
        ("paint.setFill", 0, json!({"opacity": 50}), "a registration mark must be painted with a solid color at full opacity"),
        (
            "paint.setFill",
            0,
            json!({"gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#000000", "opacity": 0}, {"offset": 1, "color": "#000000", "opacity": 0}]}}),
            "a registration mark must be painted with a solid color at full opacity",
        ),
        ("paint.setFill", 0, json!({"swatch": "[Registration]", "tint": 0}), "a color that prints ink"),
        ("paint.setFill", 0, json!({"color": "#ffffff"}), "a color that prints ink"),
        ("paint.setStroke", 1, json!({"swatch": "[Registration]", "tint": 0}), "a color that prints ink"),
        ("paint.setStroke", 1, json!({"color": "#ffffff"}), "a color that prints ink"),
        ("layer.clippingMask.toggle", 3, json!({}), "layer has a clipping mask"),
        ("paint.setStroke", 0, json!({"color": "#000000"}), "square has a visible stroke"),
        ("paint.setFill", 1, json!({"color": "#000000"}), "corner has a visible fill"),
        ("paint.setStroke", 1, json!({"none": true}), "no visible stroke"),
        ("paint.setStroke", 1, json!({"opacity": 0}), "no visible stroke"),
        ("paint.setStroke", 1, json!({"opacity": 50}), "a registration mark must be painted with a solid color at full opacity"),
        ("stroke.set", 1, json!({"weight": 0}), "no visible stroke"),
        ("stroke.set", 1, json!({"weight": 2}), "0.5 mm stroke width"),
        ("stroke.set", 1, json!({"dash": [1, 30]}), "solid stroke"),
        ("stroke.set", 1, json!({"startArrow": "Arrow"}), "stroke with arrowheads"),
        ("stroke.set", 1, json!({"endArrow": "Arrow"}), "stroke with arrowheads"),
        ("stroke.set", 1, json!({"cap": "round"}), "butt caps"),
        ("stroke.set", 1, json!({"cap": "square"}), "butt caps"),
        ("stroke.set", 1, json!({"align": "inside"}), "centered stroke"),
        ("stroke.set", 1, json!({"align": "outside"}), "centered stroke"),
        ("object.scale", 1, json!({"sx": 75, "sy": 75, "strokes": false}), "20 mm arms"),
        ("object.move", 1, json!({"dx": 0, "dy": pt(5.0)}), "out of line"),
        ("effect.apply", 0, json!({"effect": "warp.arc", "params": {"bend": 50}}), "an effect"),
        ("effect.apply", 3, json!({"effect": "warp.arc", "params": {"bend": 50}}), "layer has an effect"),
        ("appearance.addFill", 3, json!({}), "layer has a fill or stroke of its own"),
        ("appearance.addStroke", 3, json!({}), "layer has a fill or stroke of its own"),
        ("transparency.makeOpacityMask", 0, json!({}), "a registration mark has an opacity mask"),
        ("transparency.makeOpacityMask", 3, json!({}), "layer has an opacity mask"),
        ("view.guides.make", 1, json!({}), "guide"),
    ] {
        let mut s = session();
        let (r, marks) = marked_page(&mut s);
        let layer = marks["layer"].as_u64().unwrap();
        s.execute("layer.setProps", &json!({"id": layer, "locked": false})).unwrap();
        let mut params = params;
        let target = if target == 3 { layer } else { ids_of(&marks)[target] };
        if (command == "effect.apply" && target == layer) || command == "transparency.makeOpacityMask" {
            params["ids"] = json!([target]);
        } else if matches!(command, "view.guides.make" | "object.scale" | "object.move" | "effect.apply") {
            s.execute("select.set", &json!({"ids": [target]})).unwrap();
        } else {
            params["id"] = json!(target);
        }
        let steps = undo_len(&s);
        s.execute(command, &params).unwrap();
        if command == "transparency.makeOpacityMask" {
            // One target gets an empty mask, which hides it, and opens the mask for editing.
            s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
        } else if command == "paint.setStroke" && target == ids_of(&marks)[0] {
            s.execute("stroke.set", &json!({"id": target, "weight": 2})).unwrap();
        }
        for (cut, p) in [("cut.preview", json!({"ids": [r]})), ("cut.export", json!({"ids": [r], "language": "silhouetteCameo4"}))] {
            let error = s.execute(cut, &p).unwrap_err().to_string();
            assert!(error.contains(problem), "{command} {params}: {error}");
        }
        if command == "transparency.makeOpacityMask" {
            s.execute("transparency.disableOpacityMask", &json!({"ids": [target]})).unwrap();
            assert!(s.execute("cut.preview", &json!({"ids": [r]})).is_ok());
        }
        while undo_len(&s) > steps {
            s.execute("edit.undo", &json!({})).unwrap();
        }
        let undone = s.execute("cut.preview", &json!({"ids": [r]}));
        assert!(undone.is_ok(), "{command} {params}: {undone:?}");
    }
}

#[test]
fn altered_mark_rendering_is_restored_on_a_locked_layer() {
    for props in [json!({"opacity": 0}), json!({"blend": "multiply"})] {
        let mut s = session();
        let (_, marks) = marked_page(&mut s);
        let layer = marks["layer"].as_u64().unwrap();
        let mark = NodeId(ids_of(&marks)[0]);
        let original = s.doc().unwrap().doc.node(mark).unwrap().clone();
        s.execute("layer.setProps", &json!({"id": layer, "locked": false})).unwrap();
        let mut params = props;
        params["id"] = json!(mark.0);
        s.execute("object.setProps", &params).unwrap();
        s.execute("layer.setProps", &json!({"id": layer, "locked": true})).unwrap();
        let before = undo_len(&s);
        let repaired = s.execute("cut.marks", &json!({})).unwrap();
        assert_eq!(repaired["changed"], true);
        assert_eq!(undo_len(&s), before + 1);
        let restored = s.doc().unwrap().doc.node(NodeId(ids_of(&repaired)[0])).unwrap();
        assert_eq!(&vectorcraft_doc::Node { id: original.id, ..restored.clone() }, &original);
        let again = s.execute("cut.marks", &json!({})).unwrap();
        assert_eq!(again["changed"], false);
        assert_eq!(undo_len(&s), before + 1);
    }
}

#[test]
fn altered_layer_rendering_is_restored_in_one_step() {
    let mut s = session();
    let (r, marks) = marked_page(&mut s);
    let layer = NodeId(marks["layer"].as_u64().unwrap());
    s.execute("layer.setProps", &json!({"id": layer.0, "locked": false})).unwrap();
    s.execute("object.setProps", &json!({"id": layer.0, "opacity": 50, "blend": "screen"})).unwrap();
    s.execute("layer.setProps", &json!({"id": layer.0, "locked": true})).unwrap();
    let before = undo_len(&s);
    let repaired = s.execute("cut.marks", &json!({})).unwrap();
    assert_eq!(repaired["changed"], true);
    assert_eq!(undo_len(&s), before + 1);
    let restored = s.doc().unwrap().doc.node(layer).unwrap();
    assert_eq!(restored.opacity, 1.0);
    assert_eq!(restored.blend, vectorcraft_color::BlendMode::Normal);
    assert!(s.execute("cut.preview", &json!({"ids": [r]})).is_ok());
    let again = s.execute("cut.marks", &json!({})).unwrap();
    assert_eq!(again["changed"], false);
    assert_eq!(undo_len(&s), before + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    let undone = s.doc().unwrap().doc.node(layer).unwrap();
    assert_eq!(undone.opacity, 0.5);
    assert_eq!(undone.blend, vectorcraft_color::BlendMode::Screen);
}

#[test]
fn a_fill_or_stroke_of_the_marks_layer_is_removed_when_the_marks_are_restored() {
    let mut s = session();
    let (r, marks) = marked_page(&mut s);
    let layer = NodeId(marks["layer"].as_u64().unwrap());
    s.execute("layer.setProps", &json!({"id": layer.0, "locked": false})).unwrap();
    s.execute("appearance.addFill", &json!({"ids": [layer.0]})).unwrap();
    s.execute("appearance.addStroke", &json!({"ids": [layer.0]})).unwrap();
    s.execute("layer.setProps", &json!({"id": layer.0, "locked": true})).unwrap();
    assert!(s.execute("cut.preview", &json!({"ids": [r]})).is_err());
    // The marks themselves are unchanged: only the layer's own paint makes the step.
    let before = undo_len(&s);
    let repaired = s.execute("cut.marks", &json!({})).unwrap();
    assert_eq!(repaired["changed"], true);
    assert_eq!(undo_len(&s), before + 1);
    let restored = s.doc().unwrap().doc.node(layer).unwrap();
    assert!(!restored.appearance.has_drawn_fill() && !restored.appearance.has_drawn_stroke(), "{:?}", restored.appearance);
    assert!(s.execute("cut.preview", &json!({"ids": [r]})).is_ok());
    let again = s.execute("cut.marks", &json!({})).unwrap();
    assert_eq!(again["changed"], false);
    assert_eq!(undo_len(&s), before + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(layer).unwrap().appearance.items.len(), 2);
}

#[test]
fn clipping_is_removed_when_marks_are_restored_on_a_locked_layer() {
    for unchanged_marks in [false, true] {
        let mut s = session();
        let (r, marks) = marked_page(&mut s);
        let layer = NodeId(marks["layer"].as_u64().unwrap());
        let original = s.doc().unwrap().doc.node(layer).unwrap().children().unwrap().clone();
        s.execute("layer.setProps", &json!({"id": layer.0, "locked": false})).unwrap();
        s.execute("layer.clippingMask.toggle", &json!({"id": layer.0})).unwrap();
        if unchanged_marks {
            // Keep the marks identical so the no-change check must compare the layer's clip flag.
            s.edit("Restore Mark Paths", |d, _| {
                *d.node_mut(layer).unwrap().children_mut().unwrap() = original;
                Ok(())
            })
            .unwrap();
        }
        s.execute("layer.setProps", &json!({"id": layer.0, "locked": true})).unwrap();
        let before = undo_len(&s);
        let repaired = s.execute("cut.marks", &json!({})).unwrap();
        assert_eq!(repaired["changed"], true);
        assert_eq!(undo_len(&s), before + 1);
        assert!(matches!(s.doc().unwrap().doc.node(layer).unwrap().kind, vectorcraft_doc::NodeKind::Layer { clip: false, .. }));
        assert!(s.execute("cut.preview", &json!({"ids": [r]})).is_ok());
        let again = s.execute("cut.marks", &json!({})).unwrap();
        assert_eq!(again["changed"], false);
        assert_eq!(undo_len(&s), before + 1);
    }
}

#[test]
fn a_hidden_mark_is_restored_and_a_marks_layer_that_does_not_print_is_refused() {
    let mut s = session();
    let (r, marks) = marked_page(&mut s);
    let layer = marks["layer"].as_u64().unwrap();
    // A hidden mark is not printed: the cut is refused until Add Registration Marks shows it again.
    s.execute("layer.setProps", &json!({"id": ids_of(&marks)[2], "visible": false})).unwrap();
    assert!(s.execute("cut.preview", &json!({"ids": [r]})).is_err());
    let again = s.execute("cut.marks", &json!({})).unwrap();
    assert_eq!(again["changed"], true);
    assert!(s.execute("cut.preview", &json!({"ids": [r]})).is_ok());
    // A layer that print leaves out has no marks on the sheet.
    s.execute("layer.setProps", &json!({"id": layer, "printable": false})).unwrap();
    assert!(s.execute("cut.preview", &json!({"ids": [r]})).is_err());
    s.execute("layer.setProps", &json!({"id": layer, "printable": true, "template": true})).unwrap();
    assert!(s.execute("cut.preview", &json!({"ids": [r]})).is_err());
}

fn layer_node(s: &Session, layer: u64) -> vectorcraft_doc::Node {
    s.doc().unwrap().doc.node(NodeId(layer)).unwrap().clone()
}

#[test]
fn add_registration_marks_shows_and_prints_its_layer_again_in_one_step() {
    for props in [json!({"visible": false}), json!({"printable": false}), json!({"template": true})] {
        let mut s = session();
        let (r, marks) = marked_page(&mut s);
        let layer = marks["layer"].as_u64().unwrap();
        s.execute("layer.setProps", &{
            let mut p = props.clone();
            p["id"] = json!(layer);
            p
        })
        .unwrap();
        s.execute("layer.setProps", &json!({"id": layer, "locked": true})).unwrap();
        let before = undo_len(&s);
        let repaired = s.execute("cut.marks", &json!({})).unwrap();
        assert_eq!(repaired["changed"], true, "{props}");
        assert_eq!(undo_len(&s), before + 1, "{props}");
        let n = layer_node(&s, layer);
        assert!(n.visible && matches!(n.kind, NodeKind::Layer { printable: true, template: false, .. }), "{props}");
        let out = s.execute("cut.preview", &json!({"ids": [r]})).unwrap();
        assert_eq!(out["registration"]["system"], "silhouette", "{props}");
        assert_eq!(s.execute("cut.marks", &json!({})).unwrap()["changed"], false, "{props}");
    }
    // Hiding the layer afterward still turns the registration off, and a layer made nonprinting is refused.
    let mut s = session();
    let (r, marks) = marked_page(&mut s);
    let layer = marks["layer"].as_u64().unwrap();
    s.execute("layer.setProps", &json!({"id": layer, "visible": false})).unwrap();
    assert_eq!(s.execute("cut.preview", &json!({"ids": [r]})).unwrap()["registration"], Value::Null);
    s.execute("layer.setProps", &json!({"id": layer, "visible": true, "printable": false})).unwrap();
    assert!(s.execute("cut.preview", &json!({"ids": [r]})).is_err());
}

#[test]
fn a_layer_the_user_named_registration_marks_keeps_its_art_and_is_cut() {
    let mut s = session();
    let user_layer = s.doc().unwrap().doc.layers[0].id;
    s.execute("layer.setProps", &json!({"id": user_layer.0, "name": "Registration Marks"})).unwrap();
    let r = id_of(&s.execute("shape.rectangle", &json!({"x": pt(50.0), "y": pt(60.0), "width": pt(10.0), "height": pt(10.0)})).unwrap());
    assert_eq!(s.doc().unwrap().doc.layer_of(NodeId(r)), Some(user_layer));
    let marks = s.execute("cut.marks", &json!({})).unwrap();
    // The marks go on a layer of their own; the user's layer keeps the rectangle.
    assert_ne!(marks["layer"].as_u64(), Some(user_layer.0));
    assert_eq!(layer_node(&s, user_layer.0).children().unwrap().len(), 1);
    assert!(s.doc().unwrap().doc.node(NodeId(r)).is_some());
    // The rectangle is cut: only the marks layer is left out of the cut.
    let out = s.execute("cut.preview", &json!({"ids": [r]})).unwrap();
    assert_eq!((out["pathCount"].as_u64(), &out["registration"]["system"]), (Some(1), &json!("silhouette")), "{out}");
    // Running it again replaces the marks on the same layer, not the user's.
    let again = s.execute("cut.marks", &json!({"system": "silhouette-4"})).unwrap();
    assert_eq!(again["layer"], marks["layer"]);
    assert_eq!(layer_node(&s, user_layer.0).children().unwrap().len(), 1);
}

#[test]
fn a_marks_layer_whose_key_holds_other_text_is_still_the_marks_layer() {
    let mut s = session();
    let (r, marks) = marked_page(&mut s);
    let layer = marks["layer"].as_u64().unwrap();
    s.execute("layer.setProps", &json!({"id": layer, "locked": false})).unwrap();
    s.execute("object.setProps", &json!({"ids": [layer], "data": {"vectorcraft-registration-marks": "sheet"}})).unwrap();
    // The marks are still left out of the cut, and the registration still follows them.
    let mut ids = ids_of(&marks);
    ids.push(r);
    let out = s.execute("cut.preview", &json!({ "ids": ids })).unwrap();
    assert_eq!((out["pathCount"].as_u64(), &out["registration"]["system"]), (Some(1), &json!("silhouette")), "{out}");
    // Add Registration Marks repairs that layer rather than adding another.
    let again = s.execute("cut.marks", &json!({})).unwrap();
    assert_eq!(again["layer"], marks["layer"]);
    let marks_layers = s.doc().unwrap().doc.layers.iter().filter(|l| l.name.as_deref() == Some("Registration Marks")).count();
    assert_eq!(marks_layers, 1);
}

#[test]
fn a_duplicated_or_nested_marks_layer_is_refused() {
    let mut s = session();
    let (r, marks) = marked_page(&mut s);
    let layer = marks["layer"].as_u64().unwrap();
    let art_layer = s.doc().unwrap().doc.layer_of(NodeId(r)).unwrap().0;
    let refused = |s: &mut Session, wanted: &str| {
        for (cmd, p) in
            [("cut.preview", json!({"ids": [r]})), ("cut.export", json!({"ids": [r], "language": "silhouetteCameo4"})), ("cut.marks", json!({}))]
        {
            let err = s.execute(cmd, &p).unwrap_err().to_string();
            assert!(err.contains(wanted), "{cmd}: {err}");
        }
    };
    // A copy of the marks layer: the cut cannot tell which marks to follow.
    s.execute("layer.duplicate", &json!({"id": layer})).unwrap();
    refused(&mut s, "more than one Registration Marks layer");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(s.execute("cut.preview", &json!({"ids": [r]})).unwrap()["registration"]["system"], "silhouette");
    // The marks layer moved inside the art's layer.
    s.execute("layer.move", &json!({"ids": [layer], "target": art_layer, "place": "inside"})).unwrap();
    assert_ne!(s.doc().unwrap().doc.layer_of(NodeId(layer)), Some(NodeId(layer)));
    refused(&mut s, "move it back to the top level");
}

#[test]
fn marks_put_around_an_artboard_are_measured_from_it_while_another_lies_inside() {
    let mut s = session();
    // Artboard 1 lies 5 mm inside artboard 0 (800 x 600 pt) on every side.
    s.execute("artboard.new", &json!({"x": pt(5.0), "y": pt(5.0), "width": 800.0 - pt(10.0), "height": 600.0 - pt(10.0)})).unwrap();
    let r = id_of(&s.execute("shape.rectangle", &json!({"x": pt(50.0), "y": pt(60.0), "width": 20, "height": 20})).unwrap());
    s.execute("cut.marks", &json!({"artboard": 0})).unwrap();
    let out = s.execute("cut.preview", &json!({"ids": [r]})).unwrap();
    assert_eq!(out["registration"]["origin"], json!([10.0, 10.0]), "{out}");
    // The outer sheet's top-right mark reaches 272.47 mm across with its stroke.
    let reach = 800.0 * 25.4 / 72.0 - 10.0 + 0.25;
    assert!(s.execute("cut.preview", &json!({"ids": [r], "mediaWidth": reach - 3.0})).is_err());
    // The media width is taken in 0.05 mm steps: 272.473 mm ends at 272.45 mm, short of the mark.
    assert!(s.execute("cut.preview", &json!({"ids": [r], "mediaWidth": reach + 0.001})).is_err());
    assert!(s.execute("cut.preview", &json!({"ids": [r], "mediaWidth": 272.5})).is_ok());
}

#[test]
fn a_marked_preview_refuses_media_whose_cutting_region_ends_short_of_the_marks() {
    let mut s = session();
    let r = id_of(&s.execute("shape.rectangle", &json!({"x": pt(50.0), "y": pt(60.0), "width": pt(10.0), "height": pt(10.0)})).unwrap());
    s.execute("cut.marks", &json!({})).unwrap();
    // The top-right mark's stroke reaches 272.472 mm across; 272.473 mm of media is announced as
    // 272.45 mm and 272.48 mm as 272.50 mm.
    for cmd in ["cut.preview", "cut.dryRun", "cut.export"] {
        let short = s.execute(cmd, &json!({"ids": [r], "mediaWidth": 272.473}));
        assert!(short.as_ref().is_err_and(|e| e.to_string().contains("cutting region")), "{cmd}: {short:?}");
        assert!(s.execute(cmd, &json!({"ids": [r], "mediaWidth": 272.48})).is_ok(), "{cmd}");
    }
}

#[test]
fn the_media_is_checked_against_the_marks_where_they_lie() {
    let mut s = session();
    let r = id_of(&s.execute("shape.rectangle", &json!({"x": pt(50.0), "y": pt(60.0), "width": pt(10.0), "height": pt(10.0)})).unwrap());
    let marks = s.execute("cut.marks", &json!({"system": "silhouette-4"})).unwrap();
    let reach = 800.0 * 25.4 / 72.0 - 10.0 + 0.25;
    let media = reach + 0.004;
    assert!(s.execute("cut.preview", &json!({"ids": [r], "mediaWidth": media})).is_ok());
    // The bottom-right mark moves 0.008 mm right: still in line, but its stroke passes the media.
    s.execute("layer.setProps", &json!({"id": marks["layer"], "locked": false})).unwrap();
    s.execute("select.set", &json!({"ids": [ids_of(&marks)[3]]})).unwrap();
    s.execute("object.move", &json!({"dx": pt(0.008), "dy": 0})).unwrap();
    assert!(s.execute("cut.preview", &json!({"ids": [r]})).is_ok());
    let error = s.execute("cut.preview", &json!({"ids": [r], "mediaWidth": media})).unwrap_err().to_string();
    assert!(error.contains("past the media's width"), "{error}");
}

#[test]
fn a_corner_stroke_within_the_width_tolerance_is_measured_at_its_own_width() {
    let mut s = session();
    let r = id_of(&s.execute("shape.rectangle", &json!({"x": pt(50.0), "y": pt(60.0), "width": pt(10.0), "height": pt(10.0)})).unwrap());
    let marks = s.execute("cut.marks", &json!({"system": "silhouette-4"})).unwrap();
    // The 0.5 mm stroke reaches 272.472 mm across. 272.4757 mm of media lies 0.0035 mm past it and
    // is announced as a 272.50 mm cutting region in 0.05 mm steps, so the marks fit.
    let media = 800.0 * 25.4 / 72.0 - 10.0 + 0.25 + 0.0035;
    assert!(s.execute("cut.preview", &json!({"ids": [r], "mediaWidth": media})).is_ok());
    // A 0.508 mm stroke is taken, and its edge reaches 0.004 mm past the 0.5 mm stroke's edge.
    s.execute("layer.setProps", &json!({"id": marks["layer"], "locked": false})).unwrap();
    s.execute("stroke.set", &json!({"id": ids_of(&marks)[3], "weight": pt(0.508)})).unwrap();
    assert!(s.execute("cut.preview", &json!({"ids": [r]})).is_ok());
    let error = s.execute("cut.preview", &json!({"ids": [r], "mediaWidth": media})).unwrap_err().to_string();
    assert!(error.contains("past the media's width"), "{error}");
    // Marks 0.25 mm in from the artboard's edges: the wider stroke crosses the edge.
    let mut s = session();
    let r = id_of(&s.execute("shape.rectangle", &json!({"x": pt(50.0), "y": pt(60.0), "width": pt(10.0), "height": pt(10.0)})).unwrap());
    let marks = s.execute("cut.marks", &json!({"system": "silhouette-4", "margin": 0.25})).unwrap();
    s.execute("layer.setProps", &json!({"id": marks["layer"], "locked": false})).unwrap();
    s.execute("stroke.set", &json!({"id": ids_of(&marks)[3], "weight": pt(0.508)})).unwrap();
    let error = s.execute("cut.preview", &json!({"ids": [r]})).unwrap_err().to_string();
    assert!(error.contains("do not lie on one artboard"), "{error}");
}

#[test]
fn marks_at_the_least_span_on_a_moved_artboard_are_read_back() {
    let mut s = session();
    // 61 mm wide, 200 pt from the origin: the marks lie exactly 41 mm apart across.
    s.execute("artboard.new", &json!({"x": 200, "y": 0, "width": 172.91338582677167, "height": 400})).unwrap();
    let r = id_of(&s.execute("shape.rectangle", &json!({"x": 200.0 + pt(25.0), "y": pt(25.0), "width": pt(5.0), "height": pt(5.0)})).unwrap());
    let marks = s.execute("cut.marks", &json!({"artboard": 1})).unwrap();
    assert!((marks["width"].as_f64().unwrap() - 41.0).abs() < 1e-9, "{marks}");
    let out = s.execute("cut.preview", &json!({"ids": [r]})).unwrap();
    assert!((out["registration"]["width"].as_f64().unwrap() - 41.0).abs() < 1e-3, "{out}");
    assert!(s.execute("cut.export", &json!({"ids": [r], "language": "silhouetteCameo4"})).is_ok());
    // A span really short of it is refused.
    s.execute("artboard.new", &json!({"x": 400, "y": 0, "width": 172.0, "height": 400})).unwrap();
    assert!(s.execute("cut.marks", &json!({"artboard": 2})).is_err());
}

#[test]
fn export_does_not_write_over_the_file_an_import_left_things_out_of() {
    let mut s = session();
    let l = line(&mut s, &[(10.0, 10.0), (82.0, 10.0)]);
    let dir = vectorcraft_testkit::TempDir::new("cut-export-lossy");
    let source = dir.join("art.cdr");
    std::fs::write(&source, b"original").unwrap();
    let source = source.to_string_lossy().to_string();
    let st = s.doc_mut().unwrap();
    st.imported_from = Some(source.clone());
    st.import_losses.push("test import omitted artwork".into());
    let error = s.execute("cut.export", &json!({"ids": [l], "path": source})).unwrap_err().to_string();
    assert!(error.contains("acknowledgeLoss"), "{error}");
    assert_eq!(std::fs::read(&source).unwrap(), b"original");
    // Another file, the bytes in the reply, or an acknowledged loss are written.
    let other = dir.join("art.plt");
    assert!(s.execute("cut.export", &json!({"ids": [l], "path": other.to_string_lossy()})).is_ok());
    assert!(s.execute("cut.export", &json!({"ids": [l]})).is_ok());
    s.execute("cut.export", &json!({"ids": [l], "path": source, "acknowledgeLoss": true})).unwrap();
    assert_ne!(std::fs::read(&source).unwrap(), b"original");
}

#[test]
fn a_machine_sets_the_language_and_media_and_checks_the_tool() {
    let mut s = session();
    let l = line(&mut s, &[(0.0, 0.0), (72.0, 0.0)]);
    let listed = s.execute("cut.machines", &json!({})).unwrap();
    let cameo = listed["machines"].as_array().unwrap().iter().find(|m| m["id"] == "silhouette-cameo-4").unwrap().clone();
    assert_eq!(cameo["verified"], false);
    let out = s.execute("cut.preview", &json!({"ids": [l], "machine": "silhouette-cameo-4"})).unwrap();
    // The machine's first language and its media size, from the list.
    assert_eq!(out["language"], cameo["languages"][0]);
    assert_eq!(out["mediaWidth"], cameo["mediaWidth"]);
    assert_eq!(out["mediaLength"], cameo["mediaLength"]);
    // The media paths are the document paths in media millimeters.
    assert_eq!(out["mediaPaths"][0], json!([[0.0, 0.0], [25.4, 0.0]]));
    // A machine id, a tool it does not hold and a speed past its range are refused.
    for bad in [
        json!({"machine": "plotter"}),
        json!({"machine": "silhouette-cameo", "tool": "punch"}),
        json!({"machine": "silhouette-cameo-4", "toolSpeed": 31}),
    ] {
        let mut p = bad.clone();
        p["ids"] = json!([l]);
        assert!(s.execute("cut.preview", &p).is_err(), "{p}");
    }
}

#[test]
fn cut_preview_refuses_a_silhouette_force_outside_the_generation_range_without_a_machine() {
    let mut s = session();
    let l = line(&mut s, &[(0.0, 0.0), (72.0, 0.0)]);
    let params = json!({"ids": [l], "language": "silhouetteCameo4", "toolForce": 48});
    let error = s.execute("cut.preview", &params).unwrap_err().to_string();
    assert!(error.contains("the force must be from 1 to 33"), "{error}");
}

#[test]
fn a_graphtec_machine_lists_its_tool_conditions_and_a_gpgl_job_sets_them() {
    let mut s = session();
    let l = line(&mut s, &[(0.0, 0.0), (72.0, 0.0)]);
    let listed = s.execute("cut.machines", &json!({})).unwrap();
    let ce = listed["machines"].as_array().unwrap().iter().find(|m| m["id"] == "graphtec-ce6000-60").unwrap().clone();
    assert_eq!(ce["conditions"], 8);
    assert_eq!(ce["acceleration"], json!([1, 3]));
    assert_eq!(ce["speeds"].as_array().unwrap().last(), Some(&json!(64)));
    let gpgl = listed["languages"].as_array().unwrap().iter().find(|l| l["id"] == "gpgl").unwrap().clone();
    assert_eq!((gpgl["setsAcceleration"].clone(), gpgl["setsCondition"].clone()), (json!(true), json!(true)));
    let params = json!({
        "ids": [l], "machine": "graphtec-ce6000-60", "language": "gpgl",
        "toolCondition": 2, "toolSpeed": 40, "toolForce": 18, "toolAcceleration": 2,
    });
    let dry = s.execute("cut.dryRun", &params).unwrap();
    assert_eq!(dry["transcript"].as_array().unwrap()[..3], [json!("J2"), json!("!140,2"), json!("*2,18,2")]);
    // A speed the machine does not take, and a force without an acceleration, are refused.
    for (key, value) in [("toolSpeed", json!(41)), ("toolAcceleration", Value::Null)] {
        let mut p = params.clone();
        p[key] = value;
        assert!(s.execute("cut.dryRun", &p).is_err(), "{p}");
    }
}

#[test]
fn dry_run_gives_the_program_cut_export_writes_as_text_and_writes_nothing() {
    let mut s = session();
    let l = line(&mut s, &[(10.0, 10.0), (82.0, 10.0), (82.0, 82.0)]);
    let undo = s.doc().unwrap().history.undo.len();
    let params = json!({"ids": [l], "machine": "silhouette-cameo-4", "toolForce": 10, "toolSpeed": 5});
    let dry = s.execute("cut.dryRun", &params).unwrap();
    let out = s.execute("cut.export", &params).unwrap();
    let bytes = vectorcraft_format::base64_decode(out["dataBase64"].as_str().unwrap()).unwrap();
    // Each line is one command of the file, which ends every command with ETX.
    let commands: Vec<String> = bytes.split(|&b| b == 0x03).filter(|c| !c.is_empty()).map(|c| String::from_utf8_lossy(c).into_owned()).collect();
    let transcript: Vec<String> = dry["transcript"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect();
    assert_eq!(transcript, commands);
    assert_eq!(dry["lines"], transcript.len());
    assert_eq!(dry["bytes"], out["bytes"]);
    assert!(transcript.contains(&"FX10,1".to_string()), "{transcript:?}");
    assert_eq!(dry["language"], "silhouetteCameo4");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

#[test]
fn tool_depth_is_sent_within_the_range_cut_machines_lists_for_the_tool() {
    let mut s = session();
    let l = line(&mut s, &[(0.0, 0.0), (72.0, 0.0)]);
    let listed = s.execute("cut.machines", &json!({})).unwrap();
    let tool = |id: &str| listed["tools"].as_array().unwrap().iter().find(|t| t["id"] == id).unwrap().clone();
    let auto = tool("autoblade")["depth"].clone();
    // The ratchet, deep-cut and Kraft blades are adjusted by hand.
    for manual in ["ratchet", "deepCut", "kraft"] {
        assert!(tool(manual).get("depth").is_none(), "{manual}");
    }
    let language = |id: &str| listed["languages"].as_array().unwrap().iter().find(|l| l["id"] == id).unwrap()["setsDepth"].clone();
    assert_eq!((language("silhouetteCameo4"), language("silhouetteLegacy")), (json!(true), json!(false)));
    let most = auto[1].as_u64().unwrap();
    let dry = s.execute("cut.dryRun", &json!({"ids": [l], "machine": "silhouette-cameo-4", "tool": "autoblade", "toolDepth": most})).unwrap();
    assert!(dry["transcript"].as_array().unwrap().iter().any(|c| c == &json!(format!("TF{most},1"))), "{dry}");
    // Past the tool's range, for a tool the machine does not set, and on a machine that sets no depth.
    for bad in [
        json!({"machine": "silhouette-cameo-4", "tool": "autoblade", "toolDepth": most + 1}),
        json!({"machine": "silhouette-cameo-4", "tool": "autoblade", "toolDepth": 1000}),
        json!({"machine": "silhouette-cameo-4", "tool": "ratchet", "toolDepth": 1}),
        json!({"machine": "silhouette-cameo-4", "tool": "deepCut", "toolDepth": 1}),
        json!({"machine": "silhouette-cameo-2", "tool": "ratchet", "toolDepth": 1}),
        json!({"machine": "silhouette-curio-2"}),
    ] {
        let mut p = bad.clone();
        p["ids"] = json!([l]);
        assert!(s.execute("cut.preview", &p).is_err(), "{p}");
    }
}
