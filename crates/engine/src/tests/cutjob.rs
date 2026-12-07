//! Tests for cutter output: `cut.preview` and `cut.export`.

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
fn preview_cuts_repeated_ids_once() {
    let mut s = session();
    let l = line(&mut s, &[(0.0, 0.0), (72.0, 0.0)]);
    let out = s.execute("cut.preview", &json!({"ids": [l, l]})).unwrap();
    assert_eq!(out["pathCount"], 1);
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
