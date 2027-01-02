use craft_geom::{Affine, Point};
use serde_json::{Value, json};
use std::sync::Arc;
use vectorcraft_doc::{ImageBlob, ImageObject, Node, NodeId, NodeKind, OpacityMask};
use vectorcraft_trace::Raster;

use super::offline::{self, ID};
use super::*;
use crate::Session;
use crate::cmd::conceptvector::{ConceptRun, GAP, PartRun};

include!("../../../engine/src/tests/support/concept_vector/tests.rs");

#[test]
fn providers_lists_each_provider_and_its_styles() {
    let mut s = Session::new();
    let r = s.execute("conceptVector.providers", &json!({})).unwrap();
    assert_eq!(r["selected"], ID);
    let p = &r["providers"][0];
    assert_eq!(p["id"], ID);
    assert_eq!(p["prompt"], false);
    assert_eq!(p["rasterOutput"], false);
    assert_eq!(p["maxStyles"], 8);
    let ids: Vec<&str> = p["styles"].as_array().unwrap().iter().map(|v| v["id"].as_str().unwrap()).collect();
    assert_eq!(ids, all_styles());
}

#[test]
fn the_source_is_one_shown_unlocked_image() {
    let (mut s, id) = doc_with(&art());
    s.execute("select.none", &json!({})).unwrap();
    let e = generate(&mut s, json!({"provider": ID, "styles": ["outline"]})).unwrap_err().to_string();
    assert!(e.contains("select one image or an unexpanded Image Trace object"), "{e}");
    // By id, with nothing selected.
    assert!(generate(&mut s, json!({"provider": ID, "styles": ["outline"], "id": id.0})).is_ok());
    let rect = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    let e = generate(&mut s, json!({"provider": ID, "styles": ["outline"], "id": rect})).unwrap_err().to_string();
    assert!(e.contains("select one image"), "{e}");
    // Two objects selected.
    s.execute("select.set", &json!({"ids": [id.0, rect]})).unwrap();
    assert!(generate(&mut s, json!({"provider": ID, "styles": ["outline"]})).is_err());
    // Locked.
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    let e = generate(&mut s, json!({"provider": ID, "styles": ["outline"], "id": id.0})).unwrap_err().to_string();
    assert!(e.contains("locked or hidden"), "{e}");
    // An Image Trace object that wasn't expanded uses its source image.
    let (mut t, img) = doc_with(&art());
    let traced = t.execute("imageTrace.make", &json!({"preset": "Default"})).unwrap()["id"].as_u64().unwrap();
    let r = generate(&mut t, json!({"provider": ID, "styles": ["flatColor"], "id": traced})).unwrap();
    assert_eq!(r["source"], traced);
    assert_ne!(traced, img.0);
}

/// A group around the image that is locked or hidden refuses it, when generating and again when
/// inserting a job made before the group was locked.
#[test]
fn a_locked_or_hidden_group_around_the_image_refuses_it() {
    for change in ["object.lock", "object.hide"] {
        let (mut s, id) = doc_with(&art());
        let rect = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [id.0, rect]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        let p = json!({"provider": ID, "styles": ["outline"], "id": id.0});
        let job = generate(&mut s, p.clone()).unwrap()["job"].as_u64().unwrap();
        s.execute(change, &json!({"ids": [group]})).unwrap();
        let e = generate(&mut s, p.clone()).unwrap_err().to_string();
        assert!(e.contains("locked or hidden"), "{change}: {e}");
        let (before, depth) = (s.doc().unwrap().doc.clone(), undo_len(&s));
        let e = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["outline"]})).unwrap_err().to_string();
        assert!(e.contains("locked or hidden"), "{change}: {e}");
        assert!(s.doc().unwrap().doc == before && undo_len(&s) == depth);
    }
}

/// Flat Color's abutting fills get seam fills under them: areas in the colors of the fills,
/// before every fill. Detailed Color stacks its fills and gets none.
#[test]
fn flat_color_lays_seam_fills_under_its_abutting_fills() {
    let raster = art();
    let req = |style: &str| Request {
        image: Arc::new(raster.encode_png()),
        width: raster.width,
        height: raster.height,
        prompt: None,
        styles: vec![style.to_string()],
        detail: 50,
        output: Output::Vector,
    };
    let made = |style: &str| offline::TraceStyles.generate(&req(style), &|_, _| true).unwrap().remove(0);
    let flat = made("flatColor");
    check_result(&req("flatColor"), std::slice::from_ref(&flat)).unwrap();
    let seams = seam_fills_before_trace(&raster, &flat, Affine::IDENTITY);
    assert!(!seams.is_empty(), "no seam fills");
    let fills = &flat.paths[seams.len()..];
    let fill_colors: std::collections::BTreeSet<_> = fills.iter().filter_map(|p| p.fill).collect();
    for p in seams {
        assert!(p.stroke.is_none() && p.fill.is_some_and(|color| fill_colors.contains(&color)), "{p:?}");
    }
    let detailed = made("detailedColor");
    assert!(seam_fills_before_trace(&raster, &detailed, Affine::IDENTITY).is_empty(), "stacked fills get no seam fills");
}

/// Seam fills stay inside the image: where two colors meet at its border, the part of the seam
/// fill whose outline would reach past the border is left out, and the rest is kept.
#[test]
fn seam_fills_stay_inside_the_image() {
    // A red block against the top border, on white.
    let raster = Raster::from_fn(80, 60, |x, y| if (20..60).contains(&x) && y < 30 { [220, 30, 30, 255] } else { [255, 255, 255, 255] });
    let req = Request {
        image: Arc::new(raster.encode_png()),
        width: raster.width,
        height: raster.height,
        prompt: None,
        styles: vec!["flatColor".into()],
        detail: 50,
        output: Output::Vector,
    };
    let flat = offline::TraceStyles.generate(&req, &|_, _| true).unwrap().remove(0);
    let seams = seam_fills_before_trace(&raster, &flat, Affine::IDENTITY);
    assert!(!seams.is_empty(), "the block's lower edge keeps its seam fill");
    fills_stay_inside_image(&flat, raster.width, raster.height);
    for p in seams {
        assert!(p.path.bounds().unwrap().y0 > 0.0, "the seam is trimmed inside the top border");
    }
}

/// A shared edge from the top border to the bottom keeps its interior seam fill.
#[test]
fn seam_fills_keep_the_interior_of_a_split_image_edge() {
    let raster = Raster::from_fn(80, 60, |x, _| if x < 40 { [220, 30, 30, 255] } else { [30, 60, 220, 255] });
    let req = Request {
        image: Arc::new(raster.encode_png()),
        width: raster.width,
        height: raster.height,
        prompt: None,
        styles: vec!["flatColor".into()],
        detail: 50,
        output: Output::Vector,
    };
    let flat = offline::TraceStyles.generate(&req, &|_, _| true).unwrap().remove(0);
    let seams = seam_fills_before_trace(&raster, &flat, Affine::IDENTITY);
    assert!(!seams.is_empty(), "the shared edge keeps its seam fill");
    fills_stay_inside_image(&flat, raster.width, raster.height);
    assert!(
        seams.iter().any(|p| {
            let b = p.path.bounds().unwrap();
            b.x0 < 40.0 && b.x1 > 40.0 && b.y0 < 30.0 && b.y1 > 30.0
        }),
        "the seam fill covers the interior of the split"
    );
    for p in seams {
        let b = p.path.bounds().unwrap();
        assert!(b.y0 > 0.0 && b.y1 < f64::from(raster.height), "{b:?} is trimmed inside both borders");
    }
}

/// A part at a time (the web build's way): the built-in provider decodes the image in one part,
/// finds a style's color layers in another and traces one layer a part (all of them in one part
/// for a style that stacks them), and makes the variations
/// one call makes; Cancel takes effect before the next part, inside a style.
#[test]
fn the_built_in_styles_are_made_a_part_at_a_time() {
    let (s, _) = doc_with(&art());
    let run = ConceptRun::prepare(&s, &json!({"provider": ID, "styles": ["flatColor", "outline"]})).unwrap();
    let mut parts = PartRun::default();
    let mut calls = 0;
    let mut first_style_parts = 0;
    while !run.run_part(&mut parts, &|_, _| true).unwrap() {
        calls += 1;
        assert!(calls < 1000, "the parts never end");
        if parts.styles_done() == 0 {
            first_style_parts = calls;
        }
    }
    // The decode, the layers found, and the four colors' layers each a part.
    assert!(first_style_parts >= 5, "{first_style_parts} parts before the first style was made");
    assert_eq!(parts.made(), run.run(&|_, _| true).unwrap());

    // Stopped after the layers are found, inside the first style.
    let mut parts = PartRun::default();
    for _ in 0..3 {
        assert_eq!(run.run_part(&mut parts, &|_, _| true), Ok(false));
    }
    assert_eq!(parts.styles_done(), 0);
    assert_eq!(run.run_part(&mut parts, &|_, _| false), Err(ProviderError::Canceled));
}

#[test]
fn the_built_in_styles_differ_and_repeat_exactly() {
    let raster = art();
    let png = Arc::new(raster.encode_png());
    let req = |styles: Vec<&str>, detail: u8| Request {
        image: Arc::clone(&png),
        width: raster.width,
        height: raster.height,
        prompt: None,
        styles: styles.into_iter().map(String::from).collect(),
        detail,
        output: Output::Vector,
    };
    let p = offline::TraceStyles;
    let made = p.generate(&req(all_styles(), 50), &|_, _| true).unwrap();
    check_result(&req(all_styles(), 50), &made).unwrap();
    assert_eq!(made, p.generate(&req(all_styles(), 50), &|_, _| true).unwrap(), "the same request makes the same paths");
    for v in &made {
        assert!(!v.paths.is_empty(), "{} made nothing", v.style);
    }
    let by = |id: &str| made.iter().find(|v| v.style == id).unwrap();
    // Outline: stroked lines only; Ink Lines: black fills only.
    assert!(by("outline").paths.iter().all(|p| p.fill.is_none() && p.stroke.is_some()));
    assert!(by("inkLines").paths.iter().all(|p| p.stroke.is_none() && p.fill == Some([0, 0, 0])));
    // Flat and Detailed Color keep the art's hues; Gray Tones only grays.
    let colors = |id: &str| by(id).paths.iter().filter_map(|p| p.fill).collect::<std::collections::BTreeSet<_>>();
    assert!(colors("flatColor").iter().any(|c| c[0] > 150 && c[1] < 100), "red kept: {:?}", colors("flatColor"));
    assert!(colors("detailedColor").len() >= colors("flatColor").len());
    assert!(colors("grayTones").iter().all(|c| c[0] == c[1] && c[1] == c[2]), "{:?}", colors("grayTones"));
    // The paths differ from style to style.
    for (i, a) in made.iter().enumerate() {
        for b in made.iter().skip(i + 1) {
            assert_ne!(a.paths, b.paths, "{} and {}", a.style, b.style);
        }
    }
    // The paths are in the image's pixel space.
    for v in &made {
        for path in &v.paths {
            let b = path.path.bounds().unwrap();
            assert!(b.x0 >= -1.0 && b.y0 >= -1.0 && b.x1 <= 121.0 && b.y1 <= 91.0, "{}: {b:?}", v.style);
        }
    }
}

#[test]
fn detail_moves_each_style_within_its_range() {
    for style in all_styles() {
        let (lo, hi) = (offline::style_params(style, 0).unwrap(), offline::style_params(style, 100).unwrap());
        assert!(lo.paths < hi.paths && lo.noise > hi.noise, "{style}");
        assert!(lo.colors <= hi.colors, "{style}");
        assert_eq!(offline::style_params(style, 255), offline::style_params(style, 100), "{style}: clamped");
    }
    assert!(offline::style_params("nope", 50).is_none());
    // A photo-like gradient keeps more anchors at Detail 100 than at Detail 0.
    let raster = Raster::from_fn(96, 96, |x, y| [(x * 2) as u8, (y * 2) as u8, ((x + y) % 256) as u8, 255]);
    let png = Arc::new(raster.encode_png());
    let anchors = |detail: u8| {
        let r = Request {
            image: Arc::clone(&png),
            width: 96,
            height: 96,
            prompt: None,
            styles: vec!["detailedColor".into()],
            detail,
            output: Output::Vector,
        };
        offline::TraceStyles.generate(&r, &|_, _| true).unwrap()[0].anchors()
    };
    assert!(anchors(100) > anchors(0), "{} vs {}", anchors(100), anchors(0));
}

#[test]
fn generate_and_results_change_nothing_in_the_document() {
    let (mut s, _) = doc_with(&art());
    let (before, depth) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    let r = generate(&mut s, json!({"provider": ID, "styles": ["outline", "flatColor"]})).unwrap();
    let job = r["job"].as_u64().unwrap();
    assert_eq!(r["state"], "done");
    assert_eq!(s.execute("conceptVector.results", &json!({"job": job})).unwrap(), r);
    assert!(s.doc().unwrap().doc == before && undo_len(&s) == depth);
    assert_eq!(s.concept_variations(job).unwrap().1, (120, 90));
}

#[test]
fn a_recorded_insert_does_not_play_again() {
    let (mut s, _) = doc_with(&art());
    let job = generate(&mut s, json!({"provider": ID, "styles": ["outline"]})).unwrap()["job"].clone();
    let (before, depth) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    let insert = json!({"job": job, "variations": ["outline"]});
    let e = s.replay("conceptVector.insert", &insert).unwrap_err().to_string();
    assert!(e.contains("a recorded insert or cancel does not play again"), "{e}");
    assert!(s.doc().unwrap().doc == before && undo_len(&s) == depth);
    assert!(!s.replaying());
    let batch = json!({"commands": [{"command": "conceptVector.insert", "params": insert}]});
    assert!(s.replay("command.batch", &batch).is_err(), "nor as a step of a recorded batch");
    assert!(s.doc().unwrap().doc == before && undo_len(&s) == depth);
    s.execute("conceptVector.insert", &insert).unwrap();
    assert_eq!(undo_len(&s), depth + 1);
}

/// A recorded cancel, alone or as a step of a recorded batch, does not play again either: its job
/// number may name another job of this session, which stays as it is.
#[test]
fn a_recorded_cancel_does_not_play_again() {
    let (mut s, _) = doc_with(&art());
    let job = generate(&mut s, json!({"provider": ID, "styles": ["outline"]})).unwrap()["job"].as_u64().unwrap();
    let cancel = json!({"job": job});
    let e = s.replay("conceptVector.cancel", &cancel).unwrap_err().to_string();
    assert!(e.contains("a recorded insert or cancel does not play again"), "{e}");
    let batch = json!({"commands": [{"command": "conceptVector.cancel", "params": cancel}]});
    assert!(s.replay("command.batch", &batch).is_err());
    assert!(s.concept_variations(job).is_some(), "the job is not canceled");
    s.execute("conceptVector.cancel", &cancel).unwrap();
    assert!(s.concept_variations(job).is_none());
}

/// The same in a run in the app: while the script waits at a dialog, the app cancels a job and
/// makes another, and both stand when the script ends, with the job the script made; when the
/// script fails after the wait, the app's cancel and job stand and the script's job is dropped.
#[test]
fn a_script_run_in_the_app_keeps_what_the_app_did_while_it_waited() {
    for fails in [false, true] {
        let (mut s, img) = doc_with(&art());
        let p = json!({"provider": ID, "styles": ["outline"], "id": img.0});
        let job = generate(&mut s, p.clone()).unwrap()["job"].as_u64().unwrap();
        let end = if fails { "throw new Error('stop');" } else { "1" };
        let source = format!("vc.run('conceptVector.generate', {{provider: '{ID}', styles: ['outline'], id: {}}}); alert('x'); {end}", img.0);
        s.script_frames = true;
        assert_eq!(s.execute("script.run", &json!({"source": source})).unwrap()["running"], true);
        let mut ended = None;
        for _ in 0..10_000 {
            if s.script_dialog().is_some() {
                break;
            }
            if let Some(r) = s.script_pump() {
                ended = Some(r);
                break;
            }
        }
        assert!(ended.is_none() && s.script_dialog().is_some(), "the run waits at its dialog");
        s.execute("conceptVector.cancel", &json!({"job": job})).unwrap();
        let made = generate(&mut s, p).unwrap()["job"].as_u64().unwrap();
        assert!(s.script_answer(crate::script::DialogAnswer::Ok));
        let r = (0..10_000).find_map(|_| s.script_pump()).expect("the run ends");
        assert_eq!(r.is_err(), fails);
        assert!(s.concept_variations(job).is_none(), "the app's cancel stands");
        assert!(s.concept_variations(made).is_some(), "the app's job is kept");
        let scripts = (job + 1..made).chain(made + 1..made + 3).filter(|j| s.concept_variations(*j).is_some()).count();
        assert_eq!(scripts, usize::from(!fails), "the script's job is kept only when it ends without an error");
    }
}

/// A script that fails leaves the jobs as they were: those it made are dropped, and a job it
/// canceled, or whose document it closed, is kept. A script that ends without an error keeps
/// what it did.
#[test]
fn a_failed_script_leaves_the_jobs_as_they_were() {
    let (mut s, img) = doc_with(&art());
    let job = generate(&mut s, json!({"provider": ID, "styles": ["outline"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let generate_step = format!("vc.run('conceptVector.generate', {{provider: '{ID}', styles: ['outline'], id: {}}});", img.0);
    let run = |s: &mut Session, body: &str| s.execute("script.run", &json!({"source": body}));
    assert!(run(&mut s, &format!("{generate_step} throw new Error('stop');")).is_err());
    assert!(s.concept_variations(job + 1).is_none(), "the job the script made is dropped");
    assert!(run(&mut s, &format!("vc.run('conceptVector.cancel', {{job: {job}}}); throw new Error('stop');")).is_err());
    assert!(s.concept_variations(job).is_some(), "the cancel is undone");
    assert!(run(&mut s, "vc.run('file.close', {index: 0}); throw new Error('stop');").is_err());
    assert_eq!(s.documents().len(), 1);
    assert!(s.concept_variations(job).is_some(), "the closed document's job is back with it");
    run(&mut s, &generate_step).unwrap();
    assert!(s.concept_variations(job).is_some());
    assert_eq!(s.execute("conceptVector.results", &json!({"job": job + 2})).unwrap()["state"], "done", "a script that ends keeps its job");
}

#[test]
fn insert_puts_the_chosen_styles_right_of_the_image_as_one_undo_step() {
    let (mut s, img) = doc_with(&art());
    let job = generate(&mut s, json!({"provider": ID, "styles": all_styles()})).unwrap()["job"].as_u64().unwrap();
    let (before, depth) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    // Chosen in another order: inserted in the provider's.
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["grayTones", "outline"]})).unwrap();
    let ids: Vec<u64> = r["ids"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    assert_eq!(ids.len(), 2);
    assert_eq!(undo_len(&s), depth + 1);
    let d = &s.doc().unwrap().doc;
    let names: Vec<_> = ids.iter().map(|i| d.node(NodeId(*i)).unwrap().name.clone().unwrap()).collect();
    assert_eq!(names, ["Outline", "Gray Tones"]);
    assert!(d.node(img).is_some(), "the image stays");
    assert_eq!(s.doc().unwrap().selection.objects, ids.iter().map(|i| NodeId(*i)).collect::<Vec<_>>());
    // In a row to the right: the image is 240 × 180 pt from (100, 100).
    let (a, b) = (bounds(&s, ids[0]), bounds(&s, ids[1]));
    assert!(a.x0 >= 340.0 + GAP - 2.0 && a.x1 <= 364.0 + 240.0 + 2.0, "{a:?}");
    assert!(b.x0 >= 364.0 + 240.0 + GAP - 2.0, "{b:?}");
    assert!(a.y0 >= 98.0 && a.y1 <= 282.0, "{a:?}");
    let after = s.doc().unwrap().doc.clone();
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc == before, "undo restores the document");
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc == after, "redo restores the same groups");
}

/// Styles generated in another order than the provider lists them are inserted in the provider's
/// order, left to right.
#[test]
fn insert_follows_the_providers_order_whatever_order_generate_was_given() {
    let (mut s, _) = doc_with(&art());
    let job = generate(&mut s, json!({"provider": ID, "styles": ["grayTones", "outline"]})).unwrap()["job"].as_u64().unwrap();
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["grayTones", "outline"]})).unwrap();
    let ids: Vec<u64> = r["ids"].as_array().unwrap().iter().map(|v| v.as_u64().unwrap()).collect();
    let d = &s.doc().unwrap().doc;
    let names: Vec<_> = ids.iter().map(|i| d.node(NodeId(*i)).unwrap().name.clone().unwrap()).collect();
    assert_eq!(names, ["Outline", "Gray Tones"]);
    assert!(bounds(&s, ids[0]).x1 < bounds(&s, ids[1]).x0);
}

#[test]
fn insert_moves_the_row_past_art_in_its_way() {
    let (mut s, img) = doc_with(&art());
    let block = s.execute("shape.rectangle", &json!({"x": 380, "y": 150, "width": 300, "height": 40})).unwrap()["id"].as_u64().unwrap();
    let job = generate(&mut s, json!({"provider": ID, "styles": ["flatColor"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["flatColor"]})).unwrap();
    let placed = bounds(&s, r["ids"][0].as_u64().unwrap());
    assert!(placed.x0 >= bounds(&s, block).x1 + GAP - 2.0, "{placed:?}");
}

/// In a group with art far to its right, the row goes beside the image: the empty space between
/// the group's members is not in its way.
#[test]
fn insert_goes_beside_the_image_in_a_group_with_art_far_away() {
    let (mut s, img) = doc_with(&art());
    let far = s.execute("shape.rectangle", &json!({"x": 900, "y": 150, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [img.0, far]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let job = generate(&mut s, json!({"provider": ID, "styles": ["flatColor"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["flatColor"]})).unwrap();
    let (placed, image) = (bounds(&s, r["ids"][0].as_u64().unwrap()), bounds(&s, img.0));
    assert!(placed.x0 < image.x1 + GAP + 2.0 && placed.x1 < bounds(&s, far).x0, "{placed:?} after {image:?}");

    // The same in a clip group whose clipping path reaches past the far art.
    let (mut s, img) = doc_with(&art());
    let far = s.execute("shape.rectangle", &json!({"x": 900, "y": 150, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    let mask = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 900, "height": 180})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [img.0, far, mask]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let job = generate(&mut s, json!({"provider": ID, "styles": ["flatColor"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["flatColor"]})).unwrap();
    let (placed, image) = (bounds(&s, r["ids"][0].as_u64().unwrap()), bounds(&s, img.0));
    assert!(placed.x0 < image.x1 + GAP + 2.0 && placed.x1 < bounds(&s, far).x0, "clip group: {placed:?} after {image:?}");

    // A clipping path given a stroke again paints it: the row goes past it.
    let (mut s, img) = doc_with(&art());
    let mask = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 900, "height": 180})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [img.0, mask]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [mask]})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    assert!(s.doc().unwrap().doc.node(NodeId(mask)).unwrap().clip_paint().stroke.is_some());
    let job = generate(&mut s, json!({"provider": ID, "styles": ["flatColor"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["flatColor"]})).unwrap();
    let placed = bounds(&s, r["ids"][0].as_u64().unwrap());
    assert!(placed.x0 >= 1000.0 + GAP, "painted clipping path: {placed:?}");

    // Hidden, the clipping path still paints its stroke, so the row still goes past it.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("object.hide", &json!({"ids": [mask]})).unwrap();
    assert!(!s.doc().unwrap().doc.node(NodeId(mask)).unwrap().visible);
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["flatColor"]})).unwrap();
    let placed = bounds(&s, r["ids"][0].as_u64().unwrap());
    assert!(placed.x0 >= 1000.0 + GAP, "hidden painted clipping path: {placed:?}");
}

/// An Image Trace object whose art paints past its image (here a drop shadow) keeps the row clear
/// of what it paints.
#[test]
fn insert_moves_the_row_past_what_a_traced_source_paints() {
    let (mut s, _) = doc_with(&art());
    let traced = s.execute("imageTrace.make", &json!({"preset": "Default"})).unwrap()["id"].as_u64().unwrap();
    let shadow = json!({"effect": "stylize.dropShadow", "params": {"x": 60, "y": 0, "blur": 0}, "ids": [traced]});
    s.execute("effect.apply", &shadow).unwrap();
    let painted = bounds(&s, traced);
    assert!(painted.x1 > 364.0, "the shadow reaches where the row would start: {painted:?}");
    let job = generate(&mut s, json!({"provider": ID, "styles": ["flatColor"], "id": traced})).unwrap()["job"].as_u64().unwrap();
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["flatColor"]})).unwrap();
    let placed = bounds(&s, r["ids"][0].as_u64().unwrap());
    assert!(placed.x0 >= painted.x1 + GAP - 2.0, "{placed:?} after {painted:?}");
}

/// A layer's own drop shadow that reaches where the row would go moves the row past it.
#[test]
fn insert_moves_the_row_past_a_layers_own_shadow() {
    let (mut s, img) = doc_with(&art());
    let layer = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("shape.rectangle", &json!({"x": 200, "y": 150, "width": 100, "height": 40})).unwrap();
    let shadow = json!({"effect": "stylize.dropShadow", "params": {"x": 150, "y": 0, "blur": 0}, "ids": [layer]});
    s.execute("effect.apply", &shadow).unwrap();
    let painted = bounds(&s, layer);
    assert!(painted.x1 > 400.0, "the shadow reaches where the row would start: {painted:?}");
    s.execute("select.set", &json!({"ids": [img.0]})).unwrap();
    let job = generate(&mut s, json!({"provider": ID, "styles": ["flatColor"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["flatColor"]})).unwrap();
    let placed = bounds(&s, r["ids"][0].as_u64().unwrap());
    assert!(placed.x0 >= painted.x1 + GAP - 2.0, "{placed:?} after {painted:?}");
}

/// The results go above the outermost clip group around the image, where it does not hide them,
/// and a layer that clips its art refuses them.
/// For an image in an envelope, the results go beside the envelope and its content stays as it is.
#[test]
fn insert_puts_the_results_outside_an_envelope_around_the_image() {
    let (mut s, img) = doc_with(&art());
    s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 30})).unwrap();
    let d = &s.doc().unwrap().doc;
    let envelope = d.parent_of(img).unwrap();
    assert!(matches!(d.node(envelope).unwrap().kind, NodeKind::Envelope { .. }));
    let (layer, before) = (d.parent_of(envelope).unwrap(), d.node(envelope).unwrap().clone());
    let job = generate(&mut s, json!({"provider": ID, "styles": ["outline"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["outline"]})).unwrap();
    let group = NodeId(r["ids"][0].as_u64().unwrap());
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.parent_of(group), Some(layer), "beside the envelope, not in it");
    assert!(*d.node(envelope).unwrap() == before, "the envelope is unchanged");
}

/// For an image in a group with an effect of its own, the results go beside the group, which stays
/// as it is; on a layer with an effect of its own, insert is refused and changes nothing.
#[test]
fn insert_keeps_out_of_a_group_or_layer_with_effects_of_its_own() {
    let (mut s, img) = doc_with(&art());
    let other = s.execute("shape.rectangle", &json!({"x": 120, "y": 120, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [img.0, other]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    let group = d.parent_of(img).unwrap();
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [group.0]})).unwrap();
    let d = &s.doc().unwrap().doc;
    let (layer, before) = (d.parent_of(group).unwrap(), d.node(group).unwrap().clone());
    let job = generate(&mut s, json!({"provider": ID, "styles": ["outline"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["outline"]})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.parent_of(NodeId(r["ids"][0].as_u64().unwrap())), Some(layer), "beside the group, not in it");
    assert!(*d.node(group).unwrap() == before, "the group is unchanged");

    let (mut s, img) = doc_with(&art());
    let layer = s.doc().unwrap().doc.parent_of(img).unwrap();
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [layer.0]})).unwrap();
    let job = generate(&mut s, json!({"provider": ID, "styles": ["outline"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let before = s.doc().unwrap().doc.clone();
    let e = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["outline"]})).unwrap_err().to_string();
    assert!(e.contains("effects of its own"), "{e}");
    assert!(s.doc().unwrap().doc == before);
}

/// On a layer with a fill or a stroke of its own, which would paint over the results, insert is
/// refused and changes nothing.
#[test]
fn insert_refuses_an_image_on_a_layer_with_fills_or_strokes_of_its_own() {
    for item in ["appearance.addFill", "appearance.addStroke"] {
        let (mut s, img) = doc_with(&art());
        let layer = s.doc().unwrap().doc.parent_of(img).unwrap();
        s.execute(item, &json!({"ids": [layer.0]})).unwrap();
        let job = generate(&mut s, json!({"provider": ID, "styles": ["outline"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
        let (before, depth) = (s.doc().unwrap().doc.clone(), undo_len(&s));
        let e = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["outline"]})).unwrap_err().to_string();
        assert!(e.contains("a layer with fills or strokes of its own"), "{item}: {e}");
        assert!(s.doc().unwrap().doc == before && undo_len(&s) == depth, "{item}");
    }
}

/// For an image attached to a path in an Objects on Path group, the results go beside the group:
/// the group's members, and where they sit on the path, stay as they are.
#[test]
fn insert_puts_the_results_outside_an_objects_on_path_group() {
    let (mut s, img) = doc_with(&art());
    let path = s.execute("shape.line", &json!({"x1": 100, "y1": 600, "x2": 900, "y2": 600})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.objectsOnPath.attach", &json!({"path": path, "ids": [img.0]})).unwrap();
    let d = &s.doc().unwrap().doc;
    let group = d.parent_of(img).unwrap();
    assert!(vectorcraft_doc::objects_on_path::is_objects_on_path(d.node(group).unwrap()));
    let (layer, before) = (d.parent_of(group).unwrap(), d.node(group).unwrap().clone());
    let job = generate(&mut s, json!({"provider": ID, "styles": ["outline"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["outline"]})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.parent_of(NodeId(r["ids"][0].as_u64().unwrap())), Some(layer), "beside the group, not in it");
    assert!(*d.node(group).unwrap() == before, "the group and its members are unchanged");
}

/// For an image in a Live Paint group with the default Gap Options, the results go beside the
/// group, whose members stay as they are.
#[test]
fn insert_puts_the_results_outside_a_live_paint_group() {
    use vectorcraft_tools::builder::{LIVE_PAINT_PREFIX, SOURCES_NAME, is_live_paint};
    let (mut s, img) = doc_with(&art());
    let other = s.execute("shape.rectangle", &json!({"x": 120, "y": 120, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [img.0, other]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let group = s.doc().unwrap().doc.parent_of(img).unwrap();
    s.edit("live paint", |d, _| {
        let mut sources = Node::group(d.alloc_id(), vec![]);
        sources.name = Some(SOURCES_NAME.into());
        sources.visible = false;
        d.insert(Some(group), 2, sources)?;
        if let Some(g) = d.node_mut(group) {
            g.name = Some(LIVE_PAINT_PREFIX.into());
        }
        Ok(())
    })
    .unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(is_live_paint(d.node(group).unwrap()) && d.node(group).unwrap().extras().live_paint_gaps.is_none());
    let (layer, before) = (d.parent_of(group).unwrap(), d.node(group).unwrap().clone());
    let job = generate(&mut s, json!({"provider": ID, "styles": ["outline"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["outline"]})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.parent_of(NodeId(r["ids"][0].as_u64().unwrap())), Some(layer), "beside the group, not in it");
    assert!(*d.node(group).unwrap() == before, "the group is unchanged");
}

/// For an image in a graph, Shaper, dimension or flare group, a compound shape or a plug-in's
/// generated art, the results go beside the group, whose members stay as they are.
#[test]
fn insert_puts_the_results_outside_the_other_generated_groups() {
    use vectorcraft_doc::dimension::{Dimension, DimensionMode, DimensionOptions};
    type Mark = fn(&mut Node);
    let kinds: [(&str, Mark); 6] = [
        ("plug-in generated art", |g| {
            g.extras_mut().generated = Some(Box::new(vectorcraft_doc::generated::GeneratedArt::new("test.plugin", "Test", serde_json::Map::new())));
        }),
        ("graph", |g| g.extras_mut().graph = Some(Box::default())),
        ("Shaper", |g| g.extras_mut().shaper = Some(Box::default())),
        ("dimension", |g| {
            let p = Point::new(0.0, 0.0);
            g.extras_mut().dimension = Some(Box::new(Dimension {
                mode: DimensionMode::Linear,
                a: p,
                b: Point::new(10.0, 0.0),
                vertex: p,
                offset: 0.0,
                length: 10.0,
                options: DimensionOptions::default(),
                source: None,
                orientation: Default::default(),
                moved: None,
                relink: None,
                inks: Default::default(),
            }));
        }),
        ("flare", |g| g.extras_mut().flare = Some(Box::new(vectorcraft_doc::flare::FlareSpec::new(json!({}))))),
        ("compound shape", |g| g.extras_mut().compound_shape = true),
    ];
    for (kind, mark) in kinds {
        let (mut s, img) = doc_with(&art());
        let other = s.execute("shape.rectangle", &json!({"x": 120, "y": 120, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [img.0, other]})).unwrap();
        s.execute("object.group", &json!({})).unwrap();
        let group = s.doc().unwrap().doc.parent_of(img).unwrap();
        s.edit("mark", |d, _| {
            if let Some(g) = d.node_mut(group) {
                mark(g);
            }
            Ok(())
        })
        .unwrap();
        let d = &s.doc().unwrap().doc;
        let (layer, before) = (d.parent_of(group).unwrap(), d.node(group).unwrap().clone());
        let job = generate(&mut s, json!({"provider": ID, "styles": ["outline"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
        let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["outline"]})).unwrap();
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.parent_of(NodeId(r["ids"][0].as_u64().unwrap())), Some(layer), "{kind}: beside the group, not in it");
        assert!(*d.node(group).unwrap() == before, "{kind}: the group is unchanged");
    }
}

/// An effect that moves or reshapes the image, on a group around it or on the image itself, shows
/// it away from its placement, so insert is refused and changes nothing, even when the effect was
/// added after the results were made.
#[test]
fn insert_refuses_an_image_that_effects_move_or_reshape() {
    let (mut s, img) = doc_with(&art());
    let other = s.execute("shape.rectangle", &json!({"x": 120, "y": 120, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [img.0, other]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let group = s.doc().unwrap().doc.parent_of(img).unwrap();
    s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveV": 500}, "ids": [group.0]})).unwrap();
    let job = generate(&mut s, json!({"provider": ID, "styles": ["outline"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let before = s.doc().unwrap().doc.clone();
    let e = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["outline"]})).unwrap_err().to_string();
    assert!(e.contains("move or reshape"), "{e}");
    assert!(s.doc().unwrap().doc == before);

    let (mut s, img) = doc_with(&art());
    let job = generate(&mut s, json!({"provider": ID, "styles": ["outline"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"scaleH": 200}, "ids": [img.0]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let e = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["outline"]})).unwrap_err().to_string();
    assert!(e.contains("move or reshape"), "{e}");
    assert!(s.doc().unwrap().doc == before);
}

/// A distorted image is drawn at its corners rather than by its transform, so insert is refused
/// and changes nothing, even when the image was distorted after the results were made.
#[test]
fn insert_refuses_a_distorted_image() {
    let (mut s, img) = doc_with(&art());
    let job = generate(&mut s, json!({"provider": ID, "styles": ["outline"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    s.edit("distort", |d, _| {
        let n = d.node_mut(img).ok_or(crate::EngineError::NoNode(img))?;
        let [a, b, c, e] = n.image_corners().ok_or(crate::EngineError::NoNode(img))?;
        n.set_image_corners([a + craft_geom::Vec2::new(30.0, 0.0), b, c, e]).map_err(|q| crate::EngineError::Other(format!("{q:?}")))
    })
    .unwrap();
    assert!(s.doc().unwrap().doc.node(img).unwrap().is_distorted_image());
    let before = s.doc().unwrap().doc.clone();
    let e = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["outline"]})).unwrap_err().to_string();
    assert!(e.contains("distorted"), "{e}");
    assert!(s.doc().unwrap().doc == before);
}

#[test]
fn insert_puts_the_results_outside_a_clip_group_around_the_image() {
    let (mut s, img) = doc_with(&art());
    // A clipping path over the image alone, in a group that clips it.
    let mask = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 240, "height": 180})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [img.0, mask]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    let clip = d.parent_of(img).unwrap();
    assert!(matches!(d.node(clip).unwrap().kind, NodeKind::Group { clip: true, .. }));
    let layer = d.parent_of(clip).unwrap();
    let job = generate(&mut s, json!({"provider": ID, "styles": ["outline"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["outline"]})).unwrap();
    let group = NodeId(r["ids"][0].as_u64().unwrap());
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.parent_of(group), Some(layer), "beside the clip group, not in it");
    assert_eq!(d.parent_of(img), Some(clip), "the image stays in it");

    // A clipping layer.
    let (mut s, img) = doc_with(&art());
    let job = generate(&mut s, json!({"provider": ID, "styles": ["outline"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 240, "height": 180})).unwrap();
    let layer = s.doc().unwrap().doc.parent_of(img).unwrap();
    s.execute("layer.clippingMask.toggle", &json!({"id": layer.0})).unwrap();
    let (before, depth) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    let e = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["outline"]})).unwrap_err().to_string();
    assert!(e.contains("clipping mask"), "{e}");
    assert!(s.doc().unwrap().doc == before && undo_len(&s) == depth);
}

/// The results go above a group around the image whose opacity mask is on, and into it when
/// the mask is off; a layer whose opacity mask is on is refused.
#[test]
fn insert_puts_the_results_outside_an_opacity_masked_group_around_the_image() {
    let (mut s, img) = doc_with(&art());
    let other = s.execute("shape.rectangle", &json!({"x": 120, "y": 120, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    let mask = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 120, "height": 90})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [img.0, other, mask]})).unwrap();
    let masked = NodeId(s.execute("transparency.makeOpacityMask", &json!({"clip": true})).unwrap()["id"].as_u64().unwrap());
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.parent_of(img), Some(masked));
    assert!(d.node(masked).unwrap().extras().mask.as_ref().is_some_and(|m| !m.disabled));
    let layer = d.parent_of(masked).unwrap();
    let job = generate(&mut s, json!({"provider": ID, "styles": ["outline"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["outline"]})).unwrap();
    let group = NodeId(r["ids"][0].as_u64().unwrap());
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.parent_of(group), Some(layer), "beside the masked group, not in it");
    assert_eq!(d.parent_of(img), Some(masked), "the image stays in it");

    // With the mask off, the group hides nothing, so the results go beside the image.
    s.execute("transparency.disableOpacityMask", &json!({"id": masked.0})).unwrap();
    let job = generate(&mut s, json!({"provider": ID, "styles": ["outline"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["outline"]})).unwrap();
    let group = NodeId(r["ids"][0].as_u64().unwrap());
    assert_eq!(s.doc().unwrap().doc.parent_of(group), Some(masked));

    // A layer whose opacity mask is on is refused, and one whose mask is off is not.
    let (mut s, img) = doc_with(&art());
    let layer = s.doc().unwrap().doc.parent_of(img).unwrap();
    let art = s.doc().unwrap().doc.node(img).unwrap().clone();
    let mask_layer = |s: &mut Session, disabled: bool| {
        let m = OpacityMask { disabled, ..OpacityMask::new(art.clone(), true) };
        s.edit("mask", |d, _| {
            d.node_mut(layer).ok_or(crate::EngineError::NoNode(layer))?.extras_mut().mask = Some(Box::new(m));
            Ok(())
        })
        .unwrap();
    };
    mask_layer(&mut s, false);
    let job = generate(&mut s, json!({"provider": ID, "styles": ["outline"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let (before, depth) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    let e = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["outline"]})).unwrap_err().to_string();
    assert!(e.contains("opacity mask"), "{e}");
    assert!(s.doc().unwrap().doc == before && undo_len(&s) == depth);
    mask_layer(&mut s, true);
    let job = generate(&mut s, json!({"provider": ID, "styles": ["outline"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["outline"]})).unwrap();
    assert_eq!(s.doc().unwrap().doc.parent_of(NodeId(r["ids"][0].as_u64().unwrap())), Some(layer));
}

/// A run whose document closed before it finished keeps no job.
#[test]
fn a_run_finished_after_its_document_closed_keeps_nothing() {
    let (mut s, _) = doc_with(&art());
    let run = ConceptRun::prepare(&s, &json!({"provider": ID, "styles": ["outline"]})).unwrap();
    let made = run.run(&|_, _| true).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("file.close", &json!({"index": 0})).unwrap();
    assert!(run.finish(&mut s, made).is_none());
    assert!(s.execute("conceptVector.results", &json!({"job": 1})).is_err(), "no job kept");
}

/// Closing a document drops its jobs at once, a background tab's too, and keeps the others'.
#[test]
fn closing_a_document_drops_its_jobs() {
    let (mut s, img) = doc_with(&art());
    let job = |s: &mut Session, id: u64| generate(s, json!({"provider": ID, "styles": ["outline"], "id": id})).unwrap()["job"].as_u64().unwrap();
    let first = job(&mut s, img.0);
    let other = new_doc_with(&mut s, &art());
    let second = job(&mut s, other.0);
    s.execute("file.close", &json!({"index": 0})).unwrap();
    assert!(s.concept_variations(first).is_none(), "the closed document's job is dropped");
    assert!(s.concept_variations(second).is_some(), "the open document's job is kept");
}

/// A batch that fails leaves the jobs as they were: one that closed a document brings it back with
/// its jobs, and a cancel in it is undone. A batch that succeeds drops a closed document's jobs.
#[test]
fn a_failed_batch_leaves_the_jobs_as_they_were() {
    let (mut s, img) = doc_with(&art());
    let job = generate(&mut s, json!({"provider": ID, "styles": ["outline"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let close = json!({"command": "file.close", "params": {"index": 0}});
    let bad = json!({"command": "no.suchCommand", "params": {}});
    assert!(s.execute("command.batch", &json!({"commands": [close.clone(), bad.clone()]})).is_err());
    assert_eq!(s.documents().len(), 1, "the document is back");
    assert!(s.concept_variations(job).is_some(), "the restored document's job is kept");
    // A job command after the close, in the same batch, does not drop the job either.
    let results = json!({"command": "conceptVector.results", "params": {"job": job}});
    new_doc_with(&mut s, &art());
    // The batch stops at the unknown command, so `conceptVector.results` ran on the closed document's job first.
    let e = s.execute("command.batch", &json!({"commands": [close.clone(), results, bad.clone()]})).unwrap_err().to_string();
    assert!(e.contains("batch step 2 (`no.suchCommand`) failed"), "{e}");
    assert_eq!(s.documents().len(), 2, "the document is back");
    assert!(s.concept_variations(job).is_some(), "the restored document's job is kept after a job command");
    // A cancel in a batch that fails is undone with it.
    let cancel = json!({"command": "conceptVector.cancel", "params": {"job": job}});
    assert!(s.execute("command.batch", &json!({"commands": [cancel, bad.clone()]})).is_err());
    assert!(s.concept_variations(job).is_some(), "the job is not canceled");
    s.execute("command.batch", &json!({"commands": [close]})).unwrap();
    assert!(s.concept_variations(job).is_none(), "the job goes with the batch that closed its document");
}

#[test]
fn insert_refuses_a_stale_canceled_or_unknown_job_and_changes_nothing() {
    let (mut s, img) = doc_with(&art());
    let job = |s: &mut Session| generate(s, json!({"provider": ID, "styles": ["inkLines"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let insert = |s: &mut Session, job: u64, v: Value| s.execute("conceptVector.insert", &json!({"job": job, "variations": v}));
    let unchanged = |s: &mut Session, job: u64, v: Value, expect: &str| {
        let (before, depth) = (s.doc().unwrap().doc.clone(), undo_len(s));
        let e = insert(s, job, v).unwrap_err().to_string();
        assert!(e.contains(expect), "{e}");
        assert!(s.doc().unwrap().doc == before && undo_len(s) == depth);
    };
    let j = job(&mut s);
    for v in [json!([]), json!(["inkLines", "inkLines"]), json!(["outline"]), json!("inkLines")] {
        unchanged(&mut s, j, v, "`variations` must list different style ids");
    }
    unchanged(&mut s, 999, json!(["inkLines"]), "no Concept to Vector job 999");
    // A selection change alone leaves it current.
    s.execute("select.none", &json!({})).unwrap();
    assert!(insert(&mut s, j, json!(["inkLines"])).is_ok());
    s.execute("edit.undo", &json!({})).unwrap();
    // Other pixels under the same key.
    let other = Raster::from_fn(120, 90, |_, _| [10, 10, 10, 255]).encode_png();
    s.edit("pixels", |d, _| {
        d.images.insert("img1".into(), ImageBlob::new("image/png", other));
        Ok(())
    })
    .unwrap();
    unchanged(&mut s, j, json!(["inkLines"]), "no longer applies");
    s.execute("edit.undo", &json!({})).unwrap();
    // The image moved.
    s.execute("object.transform", &json!({"ids": [img.0], "matrix": [1, 0, 0, 1, 5, 0]})).unwrap();
    unchanged(&mut s, j, json!(["inkLines"]), "no longer applies");
    s.execute("edit.undo", &json!({})).unwrap();
    // The image removed.
    s.execute("edit.clear", &json!({"ids": [img.0]})).unwrap();
    unchanged(&mut s, j, json!(["inkLines"]), "no longer applies");
    s.execute("edit.undo", &json!({})).unwrap();
    // Another document active.
    s.execute("file.new", &json!({})).unwrap();
    unchanged(&mut s, j, json!(["inkLines"]), "no longer applies");
    s.set_active(0);
    assert!(insert(&mut s, j, json!(["inkLines"])).is_ok(), "current again");
    s.execute("edit.undo", &json!({})).unwrap();
    // Canceled: twice is the same.
    for _ in 0..2 {
        assert_eq!(s.execute("conceptVector.cancel", &json!({"job": j})).unwrap()["state"], "canceled");
    }
    assert_eq!(s.execute("conceptVector.results", &json!({"job": j})).unwrap()["state"], "canceled");
    unchanged(&mut s, j, json!(["inkLines"]), "it was canceled");
    // A closed document's jobs are dropped.
    let j = job(&mut s);
    s.close_document(0);
    assert!(s.execute("conceptVector.results", &json!({"job": j})).is_err());
}

/// A long run of objects, each too close to the next for the row to fit between: the row goes
/// past the last one, and is not moved further.
#[test]
fn insert_moves_the_row_past_a_long_run_of_objects_in_its_way() {
    let (mut s, img) = doc_with(&art());
    let n = 400;
    for k in 0..n {
        s.execute("shape.rectangle", &json!({"x": 380.0 + 200.0 * f64::from(k), "y": 150, "width": 10, "height": 10})).unwrap();
    }
    let job = generate(&mut s, json!({"provider": ID, "styles": ["flatColor"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["flatColor"]})).unwrap();
    let placed = bounds(&s, r["ids"][0].as_u64().unwrap());
    let last = 380.0 + 200.0 * f64::from(n - 1) + 10.0;
    assert!((placed.x0 - (last + GAP)).abs() <= 2.0, "{placed:?}");
}
