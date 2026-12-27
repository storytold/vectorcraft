use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use craft_geom::{Affine, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::{ImageBlob, ImageObject, Node, NodeId, NodeKind};

use super::*;
use crate::Session;
use crate::cmd::TraceRun;

const INK: [u8; 4] = [20, 30, 160, 255];
const PAPER: [u8; 4] = [255, 255, 255, 255];

/// What a [`Stand`] answers.
#[derive(Clone, Copy)]
enum Answer {
    /// The picture with a second square in it, this many times larger.
    Larger(u32),
    /// A smooth ramp, which Flat Logo refuses.
    Ramp,
    Fault(EnlargeFault),
}

/// A stand-in for the model: it counts the pictures it is given.
struct Stand {
    answer: Answer,
    asked: AtomicUsize,
}

impl Stand {
    fn new(answer: Answer) -> Arc<Self> {
        Arc::new(Self { answer, asked: AtomicUsize::new(0) })
    }

    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

impl TraceEnlarger for Stand {
    fn enlarge(&self, image: &tr::Raster, _: &(dyn Fn() -> bool + Sync)) -> std::result::Result<tr::Raster, EnlargeFault> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        match self.answer {
            Answer::Larger(by) => Ok(squares(image.width * by, image.height * by, &[TOP, BOTTOM])),
            Answer::Ramp => Ok(tr::Raster::from_fn(image.width * 4, image.height * 4, |x, y| [(x * 2) as u8, (y * 2) as u8, 90, 255])),
            Answer::Fault(fault) => Err(fault),
        }
    }
}

/// Squares as parts of the picture's sides: left, top, right, bottom.
const TOP: [f64; 4] = [0.125, 0.125, 0.5, 0.5];
const BOTTOM: [f64; 4] = [0.625, 0.625, 0.875, 0.875];

fn squares(width: u32, height: u32, squares: &[[f64; 4]]) -> tr::Raster {
    tr::Raster::from_fn(width, height, |x, y| {
        let (x, y) = ((f64::from(x) + 0.5) / f64::from(width), (f64::from(y) + 0.5) / f64::from(height));
        if squares.iter().any(|[l, t, r, b]| (*l..*r).contains(&x) && (*t..*b).contains(&y)) { INK } else { PAPER }
    })
}

/// A session with a selected picture of one square, `width` × `height` pixels, that covers 160 × 80 pt at (30, 40).
fn session(width: u32, height: u32) -> (Session, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let png = squares(width, height, &[TOP]).encode_png();
    let xf = Affine::translate((30.0, 40.0)) * Affine::scale_non_uniform(160.0 / f64::from(width), 80.0 / f64::from(height));
    let image = ImageObject { key: "img".into(), width, height, xf, link: None, placement: Default::default(), pixels: None };
    let id = s
        .edit("img", |d, sel| {
            d.images.insert("img".into(), ImageBlob::new("image/png", png));
            let (id, layer) = (d.alloc_id(), d.default_layer());
            d.insert(layer, 0, Node::new(id, NodeKind::Image(Box::new(image))))?;
            sel.set([id]);
            Ok(id)
        })
        .unwrap();
    (s, id)
}

/// The settings of the art in [`squares`], over `more`.
fn params(more: &Value) -> Value {
    let mut p = json!({"mode": "color", "palette": "limited", "colors": 2, "noise": 2, "ignoreWhite": true, "enlarge": true});
    for (k, v) in more.as_object().unwrap() {
        p[k] = v.clone();
    }
    json!({ "params": p })
}

/// The Image Trace object's record of what was traced.
fn stored(s: &Session, made: &Value) -> Value {
    let id = NodeId(made["id"].as_u64().unwrap());
    let node = s.doc().unwrap().doc.node(id).unwrap().clone();
    (**node.extras().trace.as_ref().unwrap()).clone()
}

/// The box of the paths of the Image Trace object `made`, without its picture.
fn traced_box(s: &Session, made: &Value) -> Rect {
    let id = NodeId(made["id"].as_u64().unwrap());
    let node = s.doc().unwrap().doc.node(id).unwrap().clone();
    let paths = node.children().unwrap().iter().filter(|n| matches!(n.kind, NodeKind::Path { .. }));
    paths.filter_map(|n| n.geometric_bounds()).reduce(|a, b| a.union(b)).unwrap()
}

/// `part` of the picture's place in the document ([`session`]).
fn part([l, t, r, b]: [f64; 4]) -> Rect {
    Rect::new(30.0 + 160.0 * l, 40.0 + 80.0 * t, 30.0 + 160.0 * r, 40.0 + 80.0 * b)
}

fn near(a: Rect, b: Rect) -> bool {
    [a.x0 - b.x0, a.y0 - b.y0, a.x1 - b.x1, a.y1 - b.y1].iter().all(|d| d.abs() < 2.0)
}

/// The paths are those of the enlarged picture, at the size and place of the one in the document, which
/// is kept; the trace is one undo step.
#[test]
fn a_small_picture_is_traced_from_the_enlarged_one_in_its_own_place() {
    let (mut s, image) = session(64, 32);
    let before = s.doc().unwrap().doc.node(image).unwrap().clone();
    let stand = Stand::new(Answer::Larger(4));
    s.trace_enlarger = Some(stand.clone());
    let made = s.execute("imageTrace.make", &params(&json!({}))).unwrap();
    assert_eq!((made["enlarge"].as_str(), made["paths"].as_u64(), stand.asked()), (Some("used"), Some(2), 1));
    assert_eq!(made["warnings"], json!([]));
    let found = traced_box(&s, &made);
    assert!(near(found, part(TOP).union(part(BOTTOM))), "{found:?}");
    let trace = stored(&s, &made);
    assert_eq!((&trace["params"]["enlarge"], &trace["info"]["enlarge"]), (&json!(true), &json!("used")));
    assert_eq!(trace["params"]["noise"], 2, "the settings are kept as they were asked for");
    // The picture kept for Release is the one that was placed.
    let released = s.execute("imageTrace.release", &json!({"id": made["id"]})).unwrap();
    let kept = s.doc().unwrap().doc.node(NodeId(released["ids"][0].as_u64().unwrap())).unwrap().clone();
    assert_eq!(kept.kind, before.kind);
    for _ in 0..2 {
        s.execute("edit.undo", &json!({})).unwrap();
    }
    assert_eq!(s.doc().unwrap().doc.node(image).unwrap().kind, before.kind);
}

/// Whatever keeps the picture from being enlarged, it is traced as it is.
#[test]
fn a_picture_that_is_not_enlarged_is_traced_at_its_own_size() {
    let fault = |f| Some(Stand::new(Answer::Fault(f)));
    let cases = [
        (None, json!({}), "signedOut", json!([]), 0),
        (fault(EnlargeFault::SignedOut), json!({}), "signedOut", json!([]), 1),
        (fault(EnlargeFault::Failed), json!({}), "failed", json!([ENLARGE_FAILED]), 1),
        (fault(EnlargeFault::FailedBefore), json!({}), "failed", json!([]), 1),
        // An answer that is not the picture larger is not traced.
        (Some(Stand::new(Answer::Larger(1))), json!({}), "failed", json!([ENLARGE_FAILED]), 1),
        (Some(Stand::new(Answer::Larger(4))), json!({"palette": "fullTone"}), "photo", json!([]), 0),
        (Some(Stand::new(Answer::Ramp)), json!({"mode": "logo"}), "refused", json!([ENLARGE_REFUSED]), 1),
    ];
    for (stand, more, outcome, warnings, asked) in cases {
        let (mut s, _) = session(64, 32);
        s.trace_enlarger = stand.clone().map(|e| e as Arc<dyn TraceEnlarger>);
        let made = s.execute("imageTrace.make", &params(&more)).unwrap();
        assert_eq!((&made["enlarge"], &made["warnings"]), (&json!(outcome), &warnings));
        let found = traced_box(&s, &made);
        assert!(near(found, part(TOP)), "{outcome}: {found:?}");
        assert_eq!(stand.map_or(0, |e| e.asked()), asked, "{outcome}");
        assert_eq!(stored(&s, &made)["info"]["enlarge"], outcome);
    }
}

#[test]
fn a_larger_picture_is_not_enlarged() {
    let (mut s, _) = session(tr::ENLARGE_MAX_SIDE + 8, 8);
    let stand = Stand::new(Answer::Larger(4));
    s.trace_enlarger = Some(stand.clone());
    let made = s.execute("imageTrace.make", &params(&json!({}))).unwrap();
    assert_eq!((made["enlarge"].as_str(), stand.asked()), (Some("tooLarge"), 0));
}

/// Neither is one that is traced from a smaller preview, as a missing linked picture is: its own size counts, with an
/// enlarger and without.
#[test]
fn a_larger_picture_with_a_small_preview_is_not_enlarged() {
    for stand in [None, Some(Stand::new(Answer::Larger(4)))] {
        let (mut s, id) = session(64, 32);
        s.edit("preview", |d, _| {
            let NodeKind::Image(image) = &mut d.node_mut(id).unwrap().kind else { panic!("a picture") };
            (image.width, image.height) = (tr::ENLARGE_MAX_SIDE * 2, tr::ENLARGE_MAX_SIDE);
            Ok(())
        })
        .unwrap();
        s.trace_enlarger = stand.clone().map(|e| e as Arc<dyn TraceEnlarger>);
        let made = s.execute("imageTrace.make", &params(&json!({}))).unwrap();
        assert_eq!((made["enlarge"].as_str(), stand.map_or(0, |e| e.asked())), (Some("tooLarge"), 0));
    }
}

/// Settings that say nothing about AI Enlarge, or turn it off, leave the picture as it is, and the reply says nothing of it.
#[test]
fn a_picture_is_enlarged_only_when_asked() {
    for off in [json!(null), json!(false)] {
        let (mut s, _) = session(64, 32);
        let stand = Stand::new(Answer::Larger(4));
        s.trace_enlarger = Some(stand.clone());
        let made = s.execute("imageTrace.make", &params(&json!({ "enlarge": off }))).unwrap();
        assert_eq!((made.get("enlarge"), made["paths"].as_u64(), stand.asked()), (None, Some(1), 0));
        assert!(stored(&s, &made)["info"].get("enlarge").is_none());
    }
    let (mut s, _) = session(64, 32);
    let revision = s.active().unwrap().doc.clone();
    let refused = s.execute("imageTrace.make", &params(&json!({"enlarge": "yes"})));
    assert!(matches!(refused, Err(EngineError::BadParams { .. })), "{refused:?}");
    assert!(Arc::ptr_eq(&revision, &s.active().unwrap().doc), "nothing changed");
}

/// A cancel ends the trace: the picture is not traced at its own size instead.
#[test]
fn canceling_while_it_enlarges_cancels_the_trace() {
    let (s, _) = session(64, 32);
    let run = TraceRun::prepare(&s, "imageTrace.make", &params(&json!({}))).unwrap();
    assert!(run.enlarges());
    let stand = Stand::new(Answer::Fault(EnlargeFault::Cancelled));
    let r = run.run_enlarging(Some(&*stand), &|_, _| true);
    assert!(matches!(r, Err(EngineError::Cancelled)));
}

/// The enlarger is asked to stop when the trace is.
#[test]
fn the_enlarger_is_told_of_a_cancel() {
    struct Asks(Mutex<Vec<bool>>);
    impl TraceEnlarger for Asks {
        fn enlarge(&self, _: &tr::Raster, go_on: &(dyn Fn() -> bool + Sync)) -> std::result::Result<tr::Raster, EnlargeFault> {
            let mut said = self.0.lock().unwrap();
            said.extend([go_on(), go_on()]);
            Err(EnlargeFault::Cancelled)
        }
    }
    let (s, _) = session(64, 32);
    let run = TraceRun::prepare(&s, "imageTrace.make", &params(&json!({}))).unwrap();
    let asks = Asks(Mutex::default());
    // The trace asks once itself after it has read the picture; the cancel comes after the enlarger's first question.
    let left = AtomicUsize::new(2);
    let go_on = |_: u64, _: u64| left.try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).is_ok();
    assert!(run.run_enlarging(Some(&asks), &go_on).is_err());
    assert_eq!(*asks.0.lock().unwrap(), [true, false]);
}

/// AI Enlarge does not make a preset "Custom", and a saved preset keeps it.
#[test]
fn enlarging_is_kept_in_presets_and_beside_them() {
    let (mut s, _) = session(64, 32);
    let made = s.execute("imageTrace.make", &json!({"preset": "6 Colors", "params": {"enlarge": true}})).unwrap();
    assert_eq!(stored(&s, &made)["preset"], "6 Colors");
    s.execute("imageTrace.presets.save", &json!({"name": "Small Art", "preset": "6 Colors", "params": {"enlarge": true}})).unwrap();
    let file = s.execute("imageTrace.presets.export", &json!({})).unwrap();
    s.execute("imageTrace.presets.delete", &json!({"name": "Small Art"})).unwrap();
    s.execute("imageTrace.presets.import", &json!({"data": file["data"]})).unwrap();
    let made = s.execute("imageTrace.make", &json!({"preset": "Small Art"})).unwrap();
    assert_eq!((&made["enlarge"], &stored(&s, &made)["preset"]), (&json!("signedOut"), &json!("Small Art")));
}

#[test]
fn an_outcome_is_read_back_by_its_name() {
    assert_eq!(EnlargeOutcome::from_id(EnlargeOutcome::Failed.id()), Some(EnlargeOutcome::Failed));
    assert_eq!(EnlargeOutcome::from_id("else"), None);
}

#[test]
fn an_answer_counts_only_as_a_whole_number_of_times_larger() {
    assert_eq!(times_larger((10, 5), (40, 20)), Some(4));
    for not in [(40, 21), (41, 20), (10, 5), (0, 0), (20, 20)] {
        assert_eq!(times_larger((10, 5), not), None, "{not:?}");
    }
    assert_eq!(times_larger((0, 5), (0, 20)), None);
}
