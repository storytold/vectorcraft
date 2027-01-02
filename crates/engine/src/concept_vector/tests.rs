use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use craft_geom::{Affine, PathData, Point, Rect, SubPath};
use serde_json::{Value, json};
use vectorcraft_doc::{ImageBlob, ImageObject, Node, NodeId, NodeKind};
use vectorcraft_trace::Raster;

use super::offline::{self, ID};
use super::*;
use crate::Session;
use crate::cmd::conceptvector::{ConceptRun, GAP, KEEP_JOBS, LOOKS, PartRun, place_row};

include!("../tests/support/concept_vector/tests.rs");

/// A provider for the tests: `styles` ids `s0`, `s1`…, answering with `answer`.
struct Fake {
    id: &'static str,
    styles: usize,
    prompt: bool,
    raster: bool,
    image: bool,
    vector: bool,
    answer: fn(&Request, Steps) -> Result<Vec<Variation>, ProviderError>,
}

const FAKE_STYLES: [&str; 10] = ["s0", "s1", "s2", "s3", "s4", "s5", "s6", "s7", "s8", "s9"];

impl Provider for Fake {
    fn id(&self) -> &'static str {
        self.id
    }
    fn name(&self) -> &'static str {
        "Fake"
    }
    fn capabilities(&self) -> Capabilities {
        let styles = FAKE_STYLES.iter().take(self.styles).map(|id| Style { id, label: id }).collect();
        Capabilities { image_input: self.image, vector_output: self.vector, prompt: self.prompt, raster_output: self.raster, offline: true, styles }
    }
    fn generate(&self, request: &Request, steps: Steps) -> Result<Vec<Variation>, ProviderError> {
        (self.answer)(request, steps)
    }
}

/// A square in the image's top-left quarter for each style asked.
fn squares(r: &Request, _: Steps) -> Result<Vec<Variation>, ProviderError> {
    let side = f64::from(r.width.min(r.height)) / 2.0;
    let sq = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(side, 0.0), Point::new(side, side), Point::new(0.0, side)], true));
    Ok(r.styles
        .iter()
        .map(|st| Variation {
            style: st.clone(),
            paths: vec![VectorPath { path: sq.clone(), fill: Some([9, 9, 9]), stroke: None, square_caps: false }],
            working_rgb: false,
            warnings: vec![],
        })
        .collect())
}

fn with_fake(s: &mut Session, fake: Fake) {
    s.concept_providers_mut().register(Arc::new(fake)).unwrap();
}

fn fake(answer: fn(&Request, Steps) -> Result<Vec<Variation>, ProviderError>) -> Fake {
    Fake { id: "test.fake", styles: 10, prompt: false, raster: false, image: true, vector: true, answer }
}

#[test]
fn the_registry_holds_the_built_in_provider_and_refuses_a_second_id() {
    let mut r = Registry::default();
    assert_eq!(r.iter().map(|p| p.id).collect::<Vec<_>>(), [ID]);
    assert!(r.register(Arc::new(offline::TraceStyles)).is_err());
    assert!(r.register(Arc::new(fake(squares))).is_ok());
    assert!(r.register(Arc::new(fake(squares))).is_err());
    assert!(r.get("test.fake").is_some() && r.get("TEST.FAKE").is_none());
    let caps = offline::TraceStyles.capabilities();
    assert!(caps.offline && caps.vector_output && !caps.prompt && !caps.raster_output);
}

/// A provider whose capabilities panic from the `fails_from`th call on.
struct Faulty {
    calls: AtomicUsize,
    fails_from: usize,
}

impl Provider for Faulty {
    fn id(&self) -> &'static str {
        "test.faulty"
    }
    fn name(&self) -> &'static str {
        "Faulty"
    }
    fn capabilities(&self) -> Capabilities {
        if self.calls.fetch_add(1, Ordering::SeqCst) >= self.fails_from {
            panic!("capabilities failed");
        }
        fake(squares).capabilities()
    }
    fn generate(&self, request: &Request, steps: Steps) -> Result<Vec<Variation>, ProviderError> {
        squares(request, steps)
    }
}

/// A provider's capabilities are read once, when it is registered: one that panics then is not
/// registered, and one that would panic later is not asked again.
#[test]
fn a_provider_is_asked_its_capabilities_once_when_it_is_registered() {
    let mut r = Registry::default();
    let e = r.register(Arc::new(Faulty { calls: AtomicUsize::new(0), fails_from: 0 })).unwrap_err();
    assert!(e.contains("capabilities failed"), "{e}");
    assert!(r.get("test.faulty").is_none());

    let (mut s, img) = doc_with(&art());
    let faulty = Arc::new(Faulty { calls: AtomicUsize::new(0), fails_from: 1 });
    s.concept_providers_mut().register(Arc::clone(&faulty) as Arc<dyn Provider>).unwrap();
    let list = s.execute("conceptVector.providers", &json!({})).unwrap();
    assert_eq!(list["providers"][1]["styles"][0]["id"], "s0");
    let job = generate(&mut s, json!({"provider": "test.faulty", "styles": ["s0", "s1"], "id": img.0})).unwrap();
    assert_eq!(job["variations"][1]["label"], "s1");
    let r = s.execute("conceptVector.insert", &json!({"job": job["job"], "variations": ["s0"]})).unwrap();
    assert_eq!(r["ids"].as_array().map(Vec::len), Some(1));
    assert_eq!(faulty.calls.load(Ordering::SeqCst), 1);
}

/// The checks on a result, whatever provider made it.
#[test]
fn results_are_checked_whatever_provider_made_them() {
    let r = Request {
        image: Arc::new(vec![]),
        width: 100,
        height: 50,
        prompt: None,
        styles: vec!["a".into(), "b".into()],
        detail: 50,
        output: Output::Vector,
    };
    let sq = |x: f64| PathData::single(SubPath::polyline(&[Point::new(x, 0.0), Point::new(x + 10.0, 0.0), Point::new(x + 10.0, 10.0)], true));
    let v = |style: &str, path: PathData, fill: Option<[u8; 3]>, stroke: Option<([u8; 3], f64)>| Variation {
        style: style.into(),
        paths: vec![VectorPath { path, fill, stroke, square_caps: false }],
        working_rgb: false,
        warnings: vec![],
    };
    let ok = vec![v("a", sq(0.0), Some([1, 2, 3]), None), v("b", sq(0.0), None, Some(([0, 0, 0], 2.0)))];
    assert_eq!(check_result(&r, &ok), Ok(()));
    // One for each style, in the order asked.
    assert_eq!(check_result(&r, &ok[..1]), Err(ProviderError::InvalidResult));
    let swapped = vec![ok[1].clone(), ok[0].clone()];
    assert_eq!(check_result(&r, &swapped), Err(ProviderError::InvalidResult));
    // Coordinates finite and within one image side of the image.
    for bad in [f64::NAN, f64::INFINITY, -101.0, 201.0] {
        let far = vec![ok[0].clone(), v("b", sq(bad), Some([0, 0, 0]), None)];
        assert_eq!(check_result(&r, &far), Err(ProviderError::InvalidResult), "{bad}");
    }
    // Stroke widths over 0, finite, at most the larger side.
    for w in [0.0, -1.0, f64::NAN, 101.0] {
        let wide = vec![ok[0].clone(), v("b", sq(0.0), None, Some(([0, 0, 0], w)))];
        assert_eq!(check_result(&r, &wide), Err(ProviderError::InvalidResult), "{w}");
    }
    // Painted, with an anchor.
    let unpainted = vec![ok[0].clone(), v("b", sq(0.0), None, None)];
    assert_eq!(check_result(&r, &unpainted), Err(ProviderError::InvalidResult));
    let empty = vec![ok[0].clone(), v("b", PathData::default(), Some([0, 0, 0]), None)];
    assert_eq!(check_result(&r, &empty), Err(ProviderError::InvalidResult));
    // Every subpath with an anchor, each subpath counted as a path.
    let mut hollow = sq(0.0);
    hollow.subpaths.push(SubPath::polyline(&[], false));
    let hollow = vec![ok[0].clone(), v("b", hollow, Some([0, 0, 0]), None)];
    assert_eq!(check_result(&r, &hollow), Err(ProviderError::InvalidResult));
    let mut split = sq(0.0);
    split.subpaths.extend(std::iter::repeat_n(split.subpaths[0].clone(), MAX_PATHS));
    let split = vec![ok[0].clone(), v("b", split, Some([0, 0, 0]), None)];
    assert_eq!(check_result(&r, &split), Err(ProviderError::InvalidResult));
    // Warnings bounded.
    let mut chatty = ok.clone();
    chatty[1].warnings = vec!["x".into(); MAX_WARNINGS + 1];
    assert_eq!(check_result(&r, &chatty), Err(ProviderError::InvalidResult));
    // The anchors of all the styles together.
    let many = PathData::single(SubPath::polyline(&vec![Point::new(1.0, 1.0); MAX_ANCHORS / 2 + 1], true));
    let heavy = vec![v("a", many.clone(), Some([0, 0, 0]), None), v("b", many, Some([0, 0, 0]), None)];
    assert_eq!(check_result(&r, &heavy), Err(ProviderError::ResourceLimit(MAX_ANCHORS)));
}

#[test]
fn generate_calls_only_the_named_provider() {
    let (mut s, _) = doc_with(&art());
    with_fake(&mut s, fake(squares));
    let r = generate(&mut s, json!({"provider": "test.fake", "styles": ["s1", "s0"]})).unwrap();
    assert_eq!(r["provider"], "test.fake");
    assert_eq!(r["variations"].as_array().unwrap().iter().map(|v| v["style"].as_str().unwrap()).collect::<Vec<_>>(), ["s1", "s0"]);
    // An unknown provider is an error, not the built-in one.
    let e = generate(&mut s, json!({"provider": "cloud.missing", "styles": ["outline"]})).unwrap_err().to_string();
    assert!(e.contains("no Concept to Vector provider `cloud.missing`"), "{e}");
    let e = generate(&mut s, json!({"styles": ["outline"]})).unwrap_err().to_string();
    assert!(e.contains("missing `provider`"), "{e}");
    // A session without the built-in provider does not use another in its place.
    let (mut bare, _) = doc_with(&art());
    *bare.concept_providers_mut() = Registry::empty();
    assert!(generate(&mut bare, json!({"provider": ID, "styles": ["outline"]})).is_err());
}

#[test]
fn styles_are_one_to_eight_different_ids_of_the_provider() {
    let (mut s, _) = doc_with(&art());
    with_fake(&mut s, fake(squares));
    let ids = |n: usize| FAKE_STYLES[..n].to_vec();
    for styles in [json!([]), json!(ids(9)), json!(["s0", "s0"]), json!(["s0", "nope"]), json!("s0"), json!([1]), json!(null)] {
        let e = generate(&mut s, json!({"provider": "test.fake", "styles": styles})).unwrap_err().to_string();
        assert!(e.contains("`styles` must list 1 to 8 different style ids of `test.fake`"), "{styles}: {e}");
    }
    assert_eq!(generate(&mut s, json!({"provider": "test.fake", "styles": ids(1)})).unwrap()["variations"].as_array().unwrap().len(), 1);
    assert_eq!(generate(&mut s, json!({"provider": "test.fake", "styles": ids(8)})).unwrap()["variations"].as_array().unwrap().len(), 8);
}

#[test]
fn a_prompt_is_refused_by_a_provider_without_prompts_and_raster_output_by_every_provider() {
    let (mut s, _) = doc_with(&art());
    let p = |extra: Value| {
        let mut p = json!({"provider": ID, "styles": ["flatColor"], "detail": 10});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        p
    };
    let e = generate(&mut s, p(json!({"prompt": "a dragon"}))).unwrap_err().to_string();
    assert!(e.contains("takes no prompt"), "{e}");
    assert!(generate(&mut s, p(json!({"prompt": "  "}))).is_ok());
    assert!(generate(&mut s, p(json!({"output": "vector"}))).is_ok());
    for output in ["svg", "raster"] {
        let e = generate(&mut s, p(json!({"output": output}))).unwrap_err().to_string();
        assert!(e.contains("`output` must be \"vector\""), "{output}: {e}");
    }
    // Results are vector art, so raster output is refused even from a provider that makes it.
    let (mut r, _) = doc_with(&art());
    with_fake(&mut r, Fake { raster: true, ..fake(squares) });
    let e = generate(&mut r, json!({"provider": "test.fake", "styles": ["s0"], "output": "raster"})).unwrap_err().to_string();
    assert!(e.contains("`output` must be \"vector\""), "{e}");
    for detail in [json!(101), json!(-1), json!(2.5), json!("50"), json!(null)] {
        assert!(generate(&mut s, p(json!({"detail": detail}))).unwrap_err().to_string().contains("`detail` must be a whole number"), "{detail}");
    }
    // A provider that takes prompts gets the prompt, trimmed.
    fn echo(r: &Request, steps: Steps) -> Result<Vec<Variation>, ProviderError> {
        if r.prompt.as_deref() != Some("a dragon") {
            return Err(ProviderError::InvalidInput("no prompt".into()));
        }
        squares(r, steps)
    }
    with_fake(&mut s, Fake { prompt: true, ..fake(echo) });
    assert!(generate(&mut s, json!({"provider": "test.fake", "styles": ["s0"], "prompt": " a dragon "})).is_ok());
}

/// A provider that cannot run a request is refused with the capability it lacks: an image as
/// input, vector art as output, or a prompt.
#[test]
fn a_provider_is_refused_with_the_capability_it_lacks() {
    let refused = |fake: Fake, prompt: Option<&str>| {
        let (mut s, _) = doc_with(&art());
        let id = fake.id;
        with_fake(&mut s, fake);
        let mut p = json!({"provider": id, "styles": ["s0"]});
        if let Some(t) = prompt {
            p["prompt"] = json!(t);
        }
        generate(&mut s, p).unwrap_err().to_string()
    };
    let e = refused(Fake { image: false, prompt: true, ..fake(squares) }, None);
    assert!(e.contains("`test.fake` does not take an image"), "{e}");
    let e = refused(Fake { vector: false, prompt: true, raster: true, ..fake(squares) }, Some("a dragon"));
    assert!(e.contains("`test.fake` does not make vector art"), "{e}");
    let e = refused(Fake { raster: true, ..fake(squares) }, Some("a dragon"));
    assert!(e.ends_with("`test.fake` takes no prompt"), "{e}");
}

#[test]
fn malformed_results_panics_and_cancels_keep_no_job_and_change_nothing() {
    fn wrong_count(_: &Request, _: Steps) -> Result<Vec<Variation>, ProviderError> {
        Ok(vec![])
    }
    #[allow(clippy::panic)]
    fn panics(_: &Request, _: Steps) -> Result<Vec<Variation>, ProviderError> {
        panic!("provider fault")
    }
    fn stops(r: &Request, steps: Steps) -> Result<Vec<Variation>, ProviderError> {
        if steps(0, 1) { squares(r, steps) } else { Err(ProviderError::Canceled) }
    }
    for (answer, expect) in [(wrong_count as fn(&Request, Steps) -> _, "do not match the request"), (panics, "internal error: provider fault")] {
        let (mut s, _) = doc_with(&art());
        with_fake(&mut s, fake(answer));
        let (before, depth) = (s.doc().unwrap().doc.clone(), undo_len(&s));
        let e = generate(&mut s, json!({"provider": "test.fake", "styles": ["s0"]})).unwrap_err().to_string();
        assert!(e.contains(expect), "{e}");
        assert!(s.doc().unwrap().doc == before && undo_len(&s) == depth);
        assert!(s.execute("conceptVector.results", &json!({"job": 1})).is_err(), "no job kept");
    }
    // Cancel: the run stops when its steps say so.
    let (mut s, _) = doc_with(&art());
    with_fake(&mut s, fake(stops));
    let run = ConceptRun::prepare(&s, &json!({"provider": "test.fake", "styles": ["s0"]})).unwrap();
    assert_eq!(run.run(&|_, _| false), Err(ProviderError::Canceled));
    assert!(run.run(&|_, _| true).is_ok());
    // The built-in provider stops too, before and between its styles.
    let run = ConceptRun::prepare(&s, &json!({"provider": ID, "styles": all_styles()})).unwrap();
    let calls = AtomicUsize::new(0);
    let stop_later = |_: u64, _: u64| calls.fetch_add(1, Ordering::Relaxed) < 3;
    assert_eq!(run.run(&stop_later), Err(ProviderError::Canceled));
}

/// A script asked to stop stops a generate it runs, which keeps no job and changes nothing.
#[test]
fn a_stopped_script_stops_generate_and_keeps_no_job() {
    let (mut s, _) = doc_with(&art());
    let (before, depth) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    s.script_in_run = true;
    let stop = s.script_interrupt();
    stop.set();
    let r = generate(&mut s, json!({"provider": ID, "styles": ["flatColor"]}));
    stop.clear();
    s.script_in_run = false;
    assert!(matches!(r, Err(crate::EngineError::Cancelled)), "{r:?}");
    assert!(s.doc().unwrap().doc == before && undo_len(&s) == depth);
    assert!(s.execute("conceptVector.results", &json!({"job": 1})).is_err(), "no job kept");
    // Outside a script, the same request makes its job.
    assert_eq!(generate(&mut s, json!({"provider": ID, "styles": ["flatColor"]})).unwrap()["state"], "done");
}

/// Seam fills are laid only in what the traced paths of every style leave of the limits, in the
/// styles' order: a style whose seam fills do not fit goes without them and has a warning, and a
/// later trace never fails for an earlier style's seam fills. A style that has no seam fills has no
/// warning.
#[test]
fn seam_fills_fit_in_what_every_styles_paths_leave() {
    let line = |n: usize, fill: Option<[u8; 3]>, stroke: Option<([u8; 3], f64)>| VectorPath {
        path: PathData::single(SubPath::polyline(&(0..n).map(|i| Point::new(i as f64, 1.0)).collect::<Vec<_>>(), false)),
        fill,
        stroke,
        square_caps: false,
    };
    let made = || {
        ["a", "b"]
            .map(|style| offline::Made {
                variation: Variation { style: style.into(), paths: vec![line(3, Some([9, 9, 9]), None)], working_rgb: false, warnings: vec![] },
                seams: vec![line(2, None, Some(([9, 9, 9], 1.0)))],
            })
            .into_iter()
            .collect::<Vec<_>>()
    };
    // Whether each variation has its seam fills. One without them has the warning.
    let seamed = |made: &[Variation]| {
        made.iter()
            .map(|v| {
                let laid = v.paths.first().is_some_and(|p| p.stroke.is_some());
                let warnings: &[&str] = if laid { &[] } else { &[offline::SEAMS_LEFT_OUT] };
                assert_eq!(v.warnings, warnings, "style {}", v.style);
                laid
            })
            .collect::<Vec<_>>()
    };
    // 6 anchors traced: the first style's 2 seam anchors fit in 9, the second's do not.
    let v = offline::with_seams_within(made(), 9, 100);
    assert_eq!(seamed(&v), [true, false]);
    assert_eq!(v.first().map(|v| v.paths.len()), Some(2), "the seam fill goes under the traced path");
    // 7 anchors: the first style's seam fills would take the room the second style's trace has.
    assert_eq!(seamed(&offline::with_seams_within(made(), 7, 100)), [false, false]);
    // Paths count too: 2 traced, one more fits in 3.
    assert_eq!(seamed(&offline::with_seams_within(made(), 100, 3)), [true, false]);
    assert_eq!(seamed(&offline::with_seams_within(made(), 100, 100)), [true, true]);
    // A style without seam fills has nothing left out, also where the traced paths alone are over the limits.
    let plain = made().into_iter().map(|m| offline::Made { seams: vec![], ..m }).collect();
    let plain = offline::with_seams_within(plain, 5, 1);
    assert_eq!(plain.iter().map(|v| (v.paths.len(), v.warnings.len())).collect::<Vec<_>>(), [(1, 0), (1, 0)]);
}

/// A raster fitted to a small pixel budget keeps seam fills inside the original image after
/// mapping back with different horizontal and vertical scales.
#[test]
fn seam_fills_stay_inside_a_nonuniformly_scaled_down_image() {
    let original = Raster::from_fn(800, 60, |_, y| if y < 30 { [220, 30, 30, 255] } else { [30, 60, 220, 255] });
    let (width, height) = (original.width, original.height);
    let raster = offline::fit_within(original, 8000);
    assert!(raster.width < width && raster.height < height, "the raster was scaled down");
    assert_ne!(width * raster.height, height * raster.width, "rounding gives different scales");
    // Supply the fitted raster and its original dimensions, as decoding a large image does.
    let req = Request {
        image: Arc::new(raster.encode_png()),
        width,
        height,
        prompt: None,
        styles: vec!["flatColor".into()],
        detail: 50,
        output: Output::Vector,
    };
    let flat = offline::TraceStyles.generate(&req, &|_, _| true).unwrap().remove(0);
    let back = Affine::scale_non_uniform(f64::from(width) / f64::from(raster.width), f64::from(height) / f64::from(raster.height));
    let seams = seam_fills_before_trace(&raster, &flat, back);
    assert!(!seams.is_empty(), "the shared edge keeps its seam fill after scaling back");
    fills_stay_inside_image(&flat, width, height);
    let native_req = Request { width: raster.width, height: raster.height, ..req.clone() };
    let native = offline::TraceStyles.generate(&native_req, &|_, _| true).unwrap().remove(0);
    let native_seams = seam_fills_before_trace(&raster, &native, Affine::IDENTITY);
    assert_eq!(seams.len(), native_seams.len(), "scaling keeps every seam fill");
    for (scaled, native) in seams.iter().zip(native_seams) {
        assert_eq!(scaled.path, native.path.transformed(back), "the seam's area is mapped with the image");
        assert_eq!(scaled.fill, native.fill, "scaling keeps the seam's color");
    }
    assert!(
        seams.iter().any(|p| {
            let b = p.path.bounds().unwrap();
            b.x0 < 400.0 && b.x1 > 400.0 && b.y0 < 30.0 && b.y1 > 30.0
        }),
        "the seam fill covers the interior of the split after scaling back"
    );
    for p in seams {
        let b = p.path.bounds().unwrap();
        assert!(b.x0 > 0.0 && b.x1 < f64::from(width), "{b:?} is trimmed inside both borders after scaling back");
    }
}

/// An image in an embedded RGB profile is traced with the colors it shows, as one that has them
/// without a profile is.
#[test]
fn an_image_with_a_profile_is_traced_in_the_colors_it_shows() {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image};
    use vectorcraft_color::cms;
    let art = art();
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec();
    let tagged = Image::from_u8(art.width, art.height, ChannelLayout::Rgba, art.rgba.clone()).unwrap().with_icc(Some(icc));
    let shown = Raster { rgba: vectorcraft_doc::source_icc::shown_rgba8(&tagged), ..art.clone() };
    assert_ne!(shown.rgba, art.rgba);
    let made = |image: Vec<u8>| {
        let (width, height, styles) = (art.width, art.height, vec!["flatColor".into()]);
        let req = Request { image: Arc::new(image), width, height, prompt: None, styles, detail: 50, output: Output::Vector };
        offline::TraceStyles.generate(&req, &|_, _| true).unwrap()
    };
    let tagged = craft_image_codecs::encode(&tagged, Format::Png, &EncodeOptions::default()).unwrap();
    assert_eq!(made(tagged), made(shown.encode_png()));
    assert_ne!(made(shown.encode_png()), made(art.encode_png()));
}

/// One style at a time, for a provider that makes no smaller parts: the same variations as one
/// call, each call adding one; results that don't match their style, or totals past a limit, stop
/// it.
#[test]
fn styles_made_one_at_a_time_match_one_call_and_are_checked_as_they_come() {
    fn many_anchors(r: &Request, _: Steps) -> Result<Vec<Variation>, ProviderError> {
        let pts: Vec<Point> = (0..600_000).map(|i| Point::new(f64::from(i % 100), f64::from(i / 100 % 80))).collect();
        let path = PathData::single(SubPath::polyline(&pts, true));
        Ok(r.styles
            .iter()
            .map(|st| Variation {
                style: st.clone(),
                paths: vec![VectorPath { path: path.clone(), fill: Some([0; 3]), stroke: None, square_caps: false }],
                working_rgb: false,
                warnings: vec![],
            })
            .collect())
    }
    fn renamed(r: &Request, steps: Steps) -> Result<Vec<Variation>, ProviderError> {
        let mut v = squares(r, steps)?;
        if r.styles == ["s1"] {
            v[0].style = "s0".into();
        }
        Ok(v)
    }
    let (mut s, _) = doc_with(&art());
    with_fake(&mut s, fake(squares));
    let run = ConceptRun::prepare(&s, &json!({"provider": "test.fake", "styles": ["s2", "s0", "s1"]})).unwrap();
    assert_eq!(run.style_count(), 3);
    let mut made = PartRun::default();
    for k in 1..=3 {
        assert_eq!(run.run_part(&mut made, &|_, _| true), Ok(k == 3));
        assert_eq!(made.styles_done(), k);
    }
    assert_eq!(run.run_part(&mut made, &|_, _| true), Ok(true), "nothing is left to make");
    assert_eq!(made.made(), run.run(&|_, _| true).unwrap());

    let (mut s, _) = doc_with(&art());
    with_fake(&mut s, fake(renamed));
    let run = ConceptRun::prepare(&s, &json!({"provider": "test.fake", "styles": ["s0", "s1"]})).unwrap();
    let mut made = PartRun::default();
    assert_eq!(run.run_part(&mut made, &|_, _| true), Ok(false));
    assert_eq!(run.run_part(&mut made, &|_, _| true), Err(ProviderError::InvalidResult));

    // Each style is under the anchor limit alone; the second passes it with the first.
    let (mut s, _) = doc_with(&art());
    with_fake(&mut s, fake(many_anchors));
    let run = ConceptRun::prepare(&s, &json!({"provider": "test.fake", "styles": ["s0", "s1"]})).unwrap();
    let mut made = PartRun::default();
    assert_eq!(run.run_part(&mut made, &|_, _| true), Ok(false));
    assert_eq!(run.run_part(&mut made, &|_, _| true), Err(ProviderError::ResourceLimit(MAX_ANCHORS)));
    // The style that passed the limit is not kept, so the run neither finishes nor holds it.
    assert_eq!(made.styles_done(), 1);
    assert_eq!(run.run_part(&mut made, &|_, _| true), Err(ProviderError::ResourceLimit(MAX_ANCHORS)));
    let kept = made.made();
    assert_eq!(kept.iter().map(|v| v.style.as_str()).collect::<Vec<_>>(), ["s0"]);
}

/// Insert gives a stroked path the ends its variation names: square or round.
#[test]
fn insert_keeps_the_stroke_caps_of_each_path() {
    fn lines(r: &Request, _: Steps) -> Result<Vec<Variation>, ProviderError> {
        let line = |y: f64| PathData::single(SubPath::polyline(&[Point::new(10.0, y), Point::new(60.0, y)], false));
        let path = |y: f64, square_caps: bool| VectorPath { path: line(y), fill: None, stroke: Some(([0, 0, 0], 4.0)), square_caps };
        let paths = vec![path(20.0, true), path(40.0, false)];
        Ok(r.styles.iter().map(|st| Variation { style: st.clone(), paths: paths.clone(), working_rgb: false, warnings: vec![] }).collect())
    }
    let (mut s, img) = doc_with(&art());
    with_fake(&mut s, fake(lines));
    let job = generate(&mut s, json!({"provider": "test.fake", "styles": ["s0"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["s0"]})).unwrap();
    let d = &s.doc().unwrap().doc;
    let group = d.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap();
    let caps: Vec<_> = group.children().unwrap().iter().map(|n| n.appearance.stroke().unwrap().cap).collect();
    assert_eq!(caps, [vectorcraft_doc::appearance::LineCap::Square, vectorcraft_doc::appearance::LineCap::Round]);
}

/// Insert stores a path's fill and stroke in the document's color model, as `paint.setFill` and
/// `paint.setStroke` store the same RGB colors: CMYK through the document's own CMYK profile in
/// a CMYK document, the variation's RGB in an RGB one.
#[test]
fn insert_paints_in_the_documents_color_mode() {
    if !crate::tests::in_own_process("concept_vector::tests::insert_paints_in_the_documents_color_mode") {
        return;
    }
    use vectorcraft_color::{Color, Paint};
    fn red_on_blue(r: &Request, _: Steps) -> Result<Vec<Variation>, ProviderError> {
        let sq = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(20.0, 0.0), Point::new(20.0, 20.0)], true));
        let path = VectorPath { path: sq, fill: Some([220, 30, 30]), stroke: Some(([30, 60, 200], 2.0)), square_caps: false };
        Ok(r.styles.iter().map(|st| Variation { style: st.clone(), paths: vec![path.clone()], working_rgb: false, warnings: vec![] }).collect())
    }
    let solid = |p: &Paint| match p {
        Paint::Solid { color, .. } => *color,
        other => panic!("not a solid paint: {other:?}"),
    };
    // The inserted path's fill and stroke, then a rectangle's painted with the same colors by the
    // paint commands, in an RGB document or a CMYK one, with or without its own CMYK profile.
    let colors = |cmyk: bool, own_profile: bool| -> [Color; 4] {
        let (mut s, img) = doc_with(&art());
        if cmyk {
            s.execute("object.convertDocumentColorMode", &json!({"mode": "cmyk"})).unwrap();
        }
        if own_profile {
            s.execute("edit.assignProfile", &json!({"cmyk": vectorcraft_color::cms::FOGRA51_CMYK})).unwrap();
        }
        with_fake(&mut s, fake(red_on_blue));
        let job = generate(&mut s, json!({"provider": "test.fake", "styles": ["s0"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
        let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["s0"]})).unwrap();
        let group = NodeId(r["ids"][0].as_u64().unwrap());
        let rect = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [rect], "color": "#dc1e1e"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [rect], "color": "#1e3cc8"})).unwrap();
        let d = &s.doc().unwrap().doc;
        let path = &d.node(group).unwrap().children().unwrap().first().unwrap().appearance;
        let rect = &d.node(NodeId(rect)).unwrap().appearance;
        let fill_stroke = |a: &vectorcraft_doc::Appearance| [solid(&a.fill().unwrap().paint), solid(&a.stroke().unwrap().paint)];
        let ([fill, stroke], [painted_fill, painted_stroke]) = (fill_stroke(path), fill_stroke(rect));
        [fill, stroke, painted_fill, painted_stroke]
    };
    let [fill, stroke, painted_fill, painted_stroke] = colors(true, true);
    assert!(matches!(fill, Color::Cmyk { .. }) && matches!(stroke, Color::Cmyk { .. }), "{fill:?} {stroke:?}");
    assert_eq!((fill, stroke), (painted_fill, painted_stroke));
    // The document's own profile converts them differently from the working one.
    let [working_fill, working_stroke, ..] = colors(true, false);
    assert!(matches!(working_fill, Color::Cmyk { .. }), "{working_fill:?}");
    assert_ne!((fill, stroke), (working_fill, working_stroke));
    let [fill, stroke, ..] = colors(false, false);
    assert_eq!((fill, stroke), (Color::rgb8(220, 30, 30), Color::rgb8(30, 60, 200)));
}

/// An image scaled down to fit keeps within the pixel limit whatever its shape, a long thin one
/// included, and one that fits stays as it is.
#[test]
fn an_image_is_scaled_down_within_the_pixel_limit_whatever_its_shape() {
    for (w, h) in [(64, 1), (1, 64), (64, 2), (40, 30), (8, 8)] {
        let fitted = offline::fit_within(Raster::from_fn(w, h, |x, y| [x as u8, y as u8, 0, 255]), 16);
        let n = u64::from(fitted.width) * u64::from(fitted.height);
        assert!(n <= 16 && fitted.width >= 1 && fitted.height >= 1, "{w} × {h} → {} × {}", fitted.width, fitted.height);
        assert_eq!(fitted.rgba.len() as u64, n * 4);
    }
    assert_eq!(offline::fit_within(Raster::from_fn(4, 4, |_, _| [1, 2, 3, 255]), 16).width, 4, "fits already");
}

/// A clear pixel scaled down with opaque ones takes away from the alpha, not from the color, and a
/// box with nothing opaque in it is clear.
#[test]
fn an_image_scaled_down_keeps_the_color_of_its_opaque_pixels() {
    let red_and_clear = Raster::from_fn(2, 2, |x, y| if (x, y) == (1, 1) { [0, 0, 0, 0] } else { [255, 0, 0, 255] });
    assert_eq!(offline::fit_within(red_and_clear, 1).rgba, [255, 0, 0, 191]);
    let half_clear = Raster::from_fn(2, 1, |x, _| if x == 0 { [0, 0, 255, 0] } else { [200, 100, 50, 128] });
    assert_eq!(offline::fit_within(half_clear, 1).rgba, [200, 100, 50, 64]);
    assert_eq!(offline::fit_within(Raster::from_fn(2, 2, |_, _| [9, 9, 9, 0]), 1).rgba, [0, 0, 0, 0]);
}

/// When a script ends, the jobs it worked on take in what the app did meanwhile: a job the app
/// canceled stays canceled, and one the app made is kept.
#[test]
fn a_script_keeps_what_the_app_did_to_the_jobs_meanwhile() {
    let (mut s, img) = doc_with(&art());
    let p = json!({"provider": ID, "styles": ["outline"], "id": img.0});
    let job = generate(&mut s, p.clone()).unwrap()["job"].as_u64().unwrap();
    // The script's copy, from before the app canceled the job and made another.
    let working = s.concept_jobs_snapshot();
    let from = s.next_concept_job();
    s.execute("conceptVector.cancel", &json!({"job": job})).unwrap();
    let made = generate(&mut s, p).unwrap()["job"].as_u64().unwrap();
    let app = s.concept_jobs_snapshot();
    s.restore_concept_jobs(working);
    s.merge_concept_jobs(app, from);
    assert!(s.concept_variations(job).is_none(), "the app's cancel stands");
    assert!(s.concept_variations(made).is_some(), "the app's job is kept");
}

/// A variation with no paths adds no empty group: it is left out, and when every chosen one has
/// none, nothing changes and no undo step is recorded.
#[test]
fn insert_leaves_out_variations_with_no_paths() {
    fn s1_empty(r: &Request, st: Steps) -> Result<Vec<Variation>, ProviderError> {
        let mut v = squares(r, st)?;
        v.iter_mut().filter(|v| v.style == "s1").for_each(|v| v.paths.clear());
        Ok(v)
    }
    let (mut s, _) = doc_with(&art());
    with_fake(&mut s, fake(s1_empty));
    let job = generate(&mut s, json!({"provider": "test.fake", "styles": ["s0", "s1"]})).unwrap()["job"].as_u64().unwrap();
    let (before, depth) = (s.doc().unwrap().doc.clone(), undo_len(&s));
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["s1"]})).unwrap();
    assert_eq!(r["ids"], json!([]));
    assert_eq!(undo_len(&s), depth);
    assert!(s.doc().unwrap().doc == before, "nothing changes");
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["s0", "s1"]})).unwrap();
    let ids = r["ids"].as_array().unwrap();
    assert_eq!(ids.len(), 1);
    assert_eq!(s.doc().unwrap().doc.node(NodeId(ids[0].as_u64().unwrap())).unwrap().name.as_deref(), Some("s0"));
    assert_eq!(undo_len(&s), depth + 1);
}

/// A variation's paths reaching past the image's box keep clear of art there too.
#[test]
fn insert_moves_the_row_past_art_that_a_variation_reaches_beyond_the_image_box() {
    /// A bar from the image's left edge to 1.5 image widths, over its top half.
    fn wide(r: &Request, _: Steps) -> Result<Vec<Variation>, ProviderError> {
        let (w, h) = (f64::from(r.width) * 1.5, f64::from(r.height) / 2.0);
        let bar = PathData::single(SubPath::polyline(&[Point::new(0.0, 0.0), Point::new(w, 0.0), Point::new(w, h), Point::new(0.0, h)], true));
        Ok(r.styles
            .iter()
            .map(|st| Variation {
                style: st.clone(),
                paths: vec![VectorPath { path: bar.clone(), fill: Some([9, 9, 9]), stroke: None, square_caps: false }],
                working_rgb: false,
                warnings: vec![],
            })
            .collect())
    }
    let (mut s, img) = doc_with(&art());
    with_fake(&mut s, fake(wide));
    // The image is 240 pt wide from x 100, so the row starts at 364 with boxes 240 pt wide, and
    // the bar reaches 360 pt from there; this block is past the box but under the bar.
    let block = s.execute("shape.rectangle", &json!({"x": 640, "y": 110, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
    let job = generate(&mut s, json!({"provider": "test.fake", "styles": ["s0"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["s0"]})).unwrap();
    let placed = bounds(&s, r["ids"][0].as_u64().unwrap());
    assert!(placed.x0 >= bounds(&s, block).x1 + GAP - 2.0, "{placed:?}");

    // Two such variations: the second starts GAP past what the first paints.
    let job = generate(&mut s, json!({"provider": "test.fake", "styles": ["s0", "s1"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["s0", "s1"]})).unwrap();
    let (a, b) = (bounds(&s, r["ids"][0].as_u64().unwrap()), bounds(&s, r["ids"][1].as_u64().unwrap()));
    assert!(b.x0 >= a.x1 + GAP - 0.5, "{a:?} {b:?}");
}

/// A variation that paints left of the image's box still starts GAP past the image.
#[test]
fn insert_keeps_the_gap_when_a_variation_reaches_left_of_the_image_box() {
    /// A bar from 10 pixels left of the image to its right edge, over its top half.
    fn left(r: &Request, _: Steps) -> Result<Vec<Variation>, ProviderError> {
        let (w, h) = (f64::from(r.width), f64::from(r.height) / 2.0);
        let bar = PathData::single(SubPath::polyline(&[Point::new(-10.0, 0.0), Point::new(w, 0.0), Point::new(w, h), Point::new(-10.0, h)], true));
        Ok(r.styles
            .iter()
            .map(|st| Variation {
                style: st.clone(),
                paths: vec![VectorPath { path: bar.clone(), fill: Some([9, 9, 9]), stroke: None, square_caps: false }],
                working_rgb: false,
                warnings: vec![],
            })
            .collect())
    }
    let (mut s, img) = doc_with(&art());
    with_fake(&mut s, fake(left));
    let job = generate(&mut s, json!({"provider": "test.fake", "styles": ["s0", "s1"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["s0", "s1"]})).unwrap();
    let (a, b) = (bounds(&s, r["ids"][0].as_u64().unwrap()), bounds(&s, r["ids"][1].as_u64().unwrap()));
    let image = bounds(&s, img.0);
    assert!((a.x0 - (image.x1 + GAP)).abs() < 0.5, "{a:?} after {image:?}");
    assert!((b.x0 - (a.x1 + GAP)).abs() < 0.5, "{a:?} {b:?}");
}

#[test]
fn the_session_keeps_the_newest_jobs() {
    let (mut s, _) = doc_with(&art());
    with_fake(&mut s, fake(squares));
    let jobs: Vec<u64> =
        (0..KEEP_JOBS + 1).map(|_| generate(&mut s, json!({"provider": "test.fake", "styles": ["s0"]})).unwrap()["job"].as_u64().unwrap()).collect();
    assert!(s.execute("conceptVector.results", &json!({"job": jobs[0]})).is_err());
    for j in &jobs[1..] {
        assert!(s.execute("conceptVector.results", &json!({"job": j})).is_ok());
    }
}

/// A list of styles or variations longer than any job can hold is refused by its length, before
/// it is checked for repeats.
#[test]
fn a_long_list_of_styles_or_variations_is_refused() {
    let (mut s, _) = doc_with(&art());
    with_fake(&mut s, fake(squares));
    let long: Vec<String> = (0..20_000).map(|i| format!("style{i}")).collect();
    let e = generate(&mut s, json!({"provider": "test.fake", "styles": long})).unwrap_err().to_string();
    assert!(e.contains("`styles` must list 1 to 8 different style ids"), "{e}");
    let job = generate(&mut s, json!({"provider": "test.fake", "styles": ["s0"]})).unwrap()["job"].as_u64().unwrap();
    let e = s.execute("conceptVector.insert", &json!({"job": job, "variations": long})).unwrap_err().to_string();
    assert!(e.contains(&format!("`variations` must list different style ids of job {job}")), "{e}");
}

/// Parts whose count of the styles made panics from its second call on.
struct CountPanics {
    calls: std::cell::Cell<usize>,
}

impl Parts for CountPanics {
    fn step(&mut self) -> Result<Option<Vec<Variation>>, ProviderError> {
        Ok(None)
    }
    fn styles_done(&self) -> usize {
        self.calls.set(self.calls.get() + 1);
        if self.calls.get() >= 2 {
            panic!("count failed");
        }
        0
    }
}

/// A provider with one style, `s0`, made in [`CountPanics`] parts.
struct PanickyParts;

impl Provider for PanickyParts {
    fn id(&self) -> &'static str {
        "test.panickyParts"
    }
    fn name(&self) -> &'static str {
        "Panicky Parts"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities { styles: vec![Style { id: "s0", label: "s0" }], ..fake(squares).capabilities() }
    }
    fn generate(&self, request: &Request, steps: Steps) -> Result<Vec<Variation>, ProviderError> {
        squares(request, steps)
    }
    fn parts(&self, _: &Request) -> Option<Box<dyn Parts>> {
        Some(Box::new(CountPanics { calls: std::cell::Cell::new(0) }))
    }
}

/// A panic while a provider counts the styles its parts have made is an error of the part that
/// asked, and the count kept from before it is what the run reports.
#[test]
fn a_panic_in_a_providers_count_of_styles_made_is_an_error() {
    let (mut s, img) = doc_with(&art());
    s.concept_providers_mut().register(Arc::new(PanickyParts)).unwrap();
    let run = ConceptRun::prepare(&s, &json!({"provider": "test.panickyParts", "styles": ["s0"], "id": img.0})).unwrap();
    let mut parts = PartRun::default();
    assert!(matches!(run.run_part(&mut parts, &|_, _| true), Err(ProviderError::Internal(_))));
    assert_eq!(parts.styles_done(), 0);
}

/// Square caps on a slanted line reach past its end by up to √2 times half the width on an axis:
/// the row keeps its gap from the image, and between its members, past those corners.
#[test]
fn insert_keeps_the_gap_past_the_square_caps_of_slanted_lines() {
    /// Two 45° lines 20 px wide with square caps: one from the image's top-left corner, one to its
    /// right edge.
    fn slants(r: &Request, _: Steps) -> Result<Vec<Variation>, ProviderError> {
        let line = |a: Point, b: Point| VectorPath {
            path: PathData::single(SubPath::polyline(&[a, b], false)),
            fill: None,
            stroke: Some(([0, 0, 0], 20.0)),
            square_caps: true,
        };
        let paths = vec![line(Point::new(0.0, 0.0), Point::new(90.0, 90.0)), line(Point::new(30.0, 0.0), Point::new(120.0, 90.0))];
        Ok(r.styles.iter().map(|st| Variation { style: st.clone(), paths: paths.clone(), working_rgb: false, warnings: vec![] }).collect())
    }
    let (mut s, img) = doc_with(&art());
    with_fake(&mut s, fake(slants));
    let job = generate(&mut s, json!({"provider": "test.fake", "styles": ["s0", "s1"], "id": img.0})).unwrap()["job"].as_u64().unwrap();
    let r = s.execute("conceptVector.insert", &json!({"job": job, "variations": ["s0", "s1"]})).unwrap();
    // The image is scaled ×2, so the strokes are 40 pt wide and each cap's corner lies 20√2 pt
    // past its line's end across; the image ends at x 340.
    let reach = 20.0 * std::f64::consts::SQRT_2;
    let d = &s.doc().unwrap().doc;
    let lines = |i: usize| d.bounds_of(&[NodeId(r["ids"][i].as_u64().unwrap())], false).unwrap();
    let (a, b) = (lines(0), lines(1));
    assert!(a.x0 - reach >= 340.0 + GAP - 0.01, "{a:?}");
    assert!(b.x0 - reach >= a.x1 + reach + GAP - 0.01, "{a:?} {b:?}");
}

/// Long objects level with only the second box, and short ones the first box moves past one at a
/// time: the row ends where moving each box past everything it meets puts it, and each object is
/// looked at a bounded number of times rather than once for every move.
#[test]
fn placing_the_row_looks_at_each_object_a_bounded_number_of_times() {
    let n = 1000;
    let row = |x0: f64| vec![Rect::new(x0, 0.0, x0 + 100.0, 100.0), Rect::new(x0 + 124.0, -100.0, x0 + 224.0, 100.0)];
    // The short objects are 110 apart, too close for the first box (100 wide, GAP each side).
    let mut obstacles = vec![Rect::new(124.0, -80.0, 120.0 * f64::from(n) + 500.0, -70.0); 1000];
    obstacles.extend((0..n).map(|i| {
        let x = 200.0 + 120.0 * f64::from(i);
        Rect::new(x, 10.0, x + 10.0, 20.0)
    }));
    // Every object against every box at every move.
    let mut x0 = 124.0;
    let expected = loop {
        let meets = |a: &Rect, b: &Rect| a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1;
        let shift =
            row(x0).iter().find_map(|r| obstacles.iter().filter(|o| meets(o, r)).map(|o| o.x1).reduce(f64::max).map(|right| right + GAP - r.x0));
        match shift {
            None => break x0,
            Some(by) => x0 += by,
        }
    };
    LOOKS.with(|l| l.set(0));
    assert_eq!(place_row(&row, 124.0, &obstacles), Some(expected));
    let looks = LOOKS.with(std::cell::Cell::get);
    assert!(looks <= 2 * obstacles.len() * 2, "{looks} looks at {} objects", obstacles.len());
}
