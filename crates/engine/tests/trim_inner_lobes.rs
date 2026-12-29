//! General › Trim Inner Stroke Lobes on Tight Curves: with it on, the canvas, Outline Stroke and
//! the SVG and EMF writers leave out the lobe past the center of a tight arc, a renderer that drew
//! the arc before draws it again without the lobe, and PostScript `strokepath` in an EPS file keeps
//! the file's own geometry. Hit tests use scoped settings so they can run alongside the test
//! that changes the process-wide preference.
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use craft_geom::{Affine, FillRule, PathData, Point, Rect, Shape};
use serde_json::{Value, json};
use vectorcraft_doc::hit::{HitKind, HitOptions, PathTouchOptions, hit_test, touched_by_path};
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::{Prefs, Session};
use vectorcraft_render::effects::stroke::{set_trim_inner_lobes, trims_inner_lobes, trims_inner_lobes_globally, with_trim_inner_lobes};
use vectorcraft_render::{RenderOptions, Renderer};

/// Turns the setting off again when the test ends, also when it fails.
struct Off;

impl Drop for Off {
    fn drop(&mut self) {
        set_trim_inner_lobes(false);
    }
}

/// The arc's center. The arc runs from (230, 150) through (200, 180) and (170, 150) to (200, 120),
/// so its lobe past the center shows up and to the right of it.
const CENTER: (f64, f64) = (200.0, 150.0);

/// 20 pt from the center, in the lobe.
fn lobe() -> Point {
    Point::new(CENTER.0 + 14.0, CENTER.1 - 14.0)
}

/// 60 pt from the center, in the band the stroke paints along the arc.
fn band() -> Point {
    Point::new(CENTER.0 - 42.0, CENTER.1 + 42.0)
}

/// What a click at `p` hits in the document containing the arc.
fn hit_at(s: &Session, p: Point) -> Option<HitKind> {
    hit_test(&s.doc().unwrap().doc, p, HitOptions::default()).map(|hit| hit.kind)
}

/// Adds a three-quarter arc of radius 30 with no fill and a 150 pt butt-capped stroke, selected.
fn arc(s: &mut Session) {
    let k = 30.0 * 0.552_284_749_8;
    let (x, y) = CENTER;
    let anchors = json!([
        {"x": x + 30.0, "y": y, "out": [x + 30.0, y + k]},
        {"x": x, "y": y + 30.0, "in": [x + k, y + 30.0], "out": [x - k, y + 30.0]},
        {"x": x - 30.0, "y": y, "in": [x - 30.0, y + k], "out": [x - 30.0, y - k]},
        {"x": x, "y": y - 30.0, "in": [x - k, y - 30.0]},
    ]);
    s.execute("path.create", &json!({"anchors": anchors})).unwrap();
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    s.execute("stroke.set", &json!({"weight": 150, "cap": "butt"})).unwrap();
}

/// The filled path a command makes from the selected arc.
fn outlined_path(s: &mut Session, cmd: &str, params: &Value) -> PathData {
    let r = s.execute(cmd, params).unwrap();
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    PathData::from_bezpath(&s.doc().unwrap().doc.node(id).unwrap().stroke_path().unwrap())
}

fn svg_text(s: &mut Session) -> String {
    let svg = s.execute("document.serialize", &json!({"format": "svg", "svg": {"units": "pt"}})).unwrap();
    svg["text"].as_str().unwrap().to_string()
}

fn emf_bytes(s: &Session) -> Vec<u8> {
    let doc = &s.doc().unwrap().doc;
    vectorcraft_metafile::export(doc, Rect::new(0.0, 0.0, 400.0, 300.0), vectorcraft_metafile::Kind::Emf).unwrap().bytes
}

/// How many pens (EMR_EXTCREATEPEN records) the EMF of the document creates.
fn emf_pens(b: &[u8]) -> usize {
    let (mut at, mut pens) = (0, 0);
    while at + 8 <= b.len() {
        let word = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as usize;
        let (kind, size) = (word(at), word(at + 4));
        pens += usize::from(kind == 95);
        if size < 8 {
            break;
        }
        at += size;
    }
    pens
}

/// The red channel of the canvas pixel at document point `p`, drawn by `r` at 1:1.
fn red(r: &mut Renderer, s: &Session, p: Point) -> u8 {
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let img = r.render(&s.doc().unwrap().doc, 400, 300, Affine::IDENTITY, &opts);
    img.pixels[(p.y as usize * 400 + p.x as usize) * 4]
}

/// Whether the region an EPS file's `strokepath` makes of the same arc fills the lobe.
fn strokepath_fills_lobe() -> bool {
    // PostScript's y goes up from the bottom of the 300 pt high page.
    let body = "150 setlinewidth newpath 230 150 moveto 200 150 30 0 270 arc strokepath fill";
    let file = format!("%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 400 300\n%%EndComments\n{body}\nshowpage\n%%EOF\n");
    let imported = vectorcraft_eps::import(file.as_bytes()).unwrap();
    let n = imported.document.layers[0].children().unwrap().first().expect("the filled region").clone();
    let NodeKind::Path { path, .. } = &n.kind else { panic!("not a path: {:?}", n.kind) };
    // 20 pt down and to the right of the center in PostScript's space.
    path.to_bezpath().winding(Point::new(214.0, 164.0)) != 0
}

#[test]
fn the_preference_shapes_every_stroke_outline_and_redraws_the_canvas() {
    let _off = Off;
    let mut s = Session::new();
    let mut other = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let mut canvas = Renderer::new();
    let set = |s: &mut Session, on: bool| {
        s.execute("prefs.set", &json!({"values": {"trimInnerStrokeLobes": on}})).unwrap();
        assert_eq!(trims_inner_lobes(), on, "the preference reaches the stroke outlines");
    };

    // Off: the writers draw a plain stroke, and the canvas paints the lobe.
    assert!(!trims_inner_lobes(), "off by default");
    arc(&mut s);
    assert!(svg_text(&mut s).contains("stroke-width=\"150\"") && emf_pens(&emf_bytes(&s)) == 1, "off, SVG and EMF write a plain stroke");
    assert!(red(&mut canvas, &s, lobe()) < 128 && red(&mut canvas, &s, band()) < 128, "off, the canvas paints the lobe and the band");

    // On: the renderer that drew the arc draws it again without the lobe, the writers fill the
    // trimmed outline, and `strokepath` keeps the file's own geometry.
    set(&mut s, true);
    other.execute("prefs.set", &json!({"key": "showToolTips", "value": false})).unwrap();
    assert!(trims_inner_lobes_globally(), "an unrelated change in another session keeps the process setting");
    let reset = other.execute("prefs.reset", &json!({"category": "Guides & Grid"})).unwrap();
    assert!(trims_inner_lobes_globally(), "an unrelated reset in another session keeps the process setting");
    assert_eq!(reset["prefs"]["trimInnerStrokeLobes"], json!(true));
    with_trim_inner_lobes(false, || {
        assert_eq!(other.execute("prefs.get", &json!({"key": "trimInnerStrokeLobes"})).unwrap(), json!(true));
    });
    assert!(red(&mut canvas, &s, lobe()) > 128, "on, the canvas leaves out the lobe");
    assert!(red(&mut canvas, &s, band()) < 128, "and paints the band");
    // The arc's exact center is at the tip of the trimmed band. Sample inside the lobe,
    // away from the edge and its click tolerance.
    assert_eq!(hit_at(&s, lobe()), None, "on, a click in the removed lobe misses the stroke");
    assert_eq!(hit_at(&s, band()), Some(HitKind::Stroke), "and a click in the band hits it");
    let svg = svg_text(&mut s);
    let emf = emf_bytes(&s);
    let svg = vectorcraft_svg::import(&svg).unwrap();
    let emf = vectorcraft_metafile::import(&emf).unwrap().document;
    with_trim_inner_lobes(false, || {
        for (format, doc) in [("SVG", svg), ("EMF", emf)] {
            let hit = |p| hit_test(&doc, p, HitOptions::default()).map(|h| h.kind);
            assert_eq!(hit(band()), Some(HitKind::Fill), "{format} fills the kept band");
            assert_eq!(hit(lobe()), None, "{format} leaves out the lobe");
        }
    });
    assert!(strokepath_fills_lobe(), "strokepath keeps the file's own geometry");

    // Off again: the same renderer paints the lobe again.
    // Reset General from the other session.
    other.execute("prefs.reset", &json!({"category": "General"})).unwrap();
    assert!(!trims_inner_lobes_globally());
    set(&mut s, true);
    Session::new().apply_prefs(Prefs::default());
    assert!(!trims_inner_lobes_globally(), "applying defaults in a fresh session turns trimming off");
    set(&mut s, true);
    set(&mut other, false);
    s.execute("prefs.set", &json!({"key": "showToolTips", "value": false})).unwrap();
    assert!(!trims_inner_lobes_globally());
    assert!(red(&mut canvas, &s, lobe()) < 128, "off again, the canvas paints the lobe");
    assert_eq!(hit_at(&s, lobe()), Some(HitKind::Stroke), "off again, the lobe takes clicks");
    assert_eq!(hit_at(&s, Point::from(CENTER)), Some(HitKind::Stroke), "off again, the arc's center hits the stroke");

    // A failed batch puts the process setting back, also when another session set it: `s` still has its own copy off.
    set(&mut other, true);
    let steps = json!([
        {"command": "prefs.set", "params": {"key": "trimInnerStrokeLobes", "value": false}},
        {"command": "select.set", "params": {"ids": [999_999]}},
    ]);
    assert!(s.execute("command.batch", &json!({ "commands": steps })).is_err());
    assert!(trims_inner_lobes_globally(), "a failed batch keeps the setting from before it");
    assert!(!s.prefs.trim_inner_stroke_lobes, "and leaves the session's own copy, which a script's end compares with, as it was");
    set(&mut other, false);

    // Replaying either setting uses the recorded geometry even with the opposite preference.
    let replay_outline = |s: &mut Session, cmd: &str, trim: bool| {
        set(s, trim);
        let path = outlined_path(s, cmd, &json!({}));
        let (recorded, params) = s.journal.last().unwrap().clone();
        assert_eq!(recorded, cmd);
        s.execute("edit.undo", &json!({})).unwrap();
        set(s, !trim);
        assert_eq!(outlined_path(s, &recorded, &params), path, "{cmd} recorded with trimming {trim}");
        assert_eq!(params["trimInnerStrokeLobes"], json!(trim));
        s.execute("edit.undo", &json!({})).unwrap();
        path
    };

    // Outline Stroke leaves out the quarter of a disc of radius 45 between the caps.
    let swept = replay_outline(&mut s, "object.path.outlineStroke", false);
    assert_ne!(swept.to_bezpath().winding(lobe()), 0, "off, Outline Stroke keeps the lobe");
    let trimmed = replay_outline(&mut s, "object.path.outlineStroke", true);
    assert_eq!(trimmed.to_bezpath().winding(lobe()), 0, "on, Outline Stroke leaves out the lobe");
    assert_ne!(trimmed.to_bezpath().winding(band()), 0, "and keeps the band");
    let lobe_area = std::f64::consts::PI * 45.0 * 45.0 / 4.0;
    let left_out = craft_pathops::area(&swept, FillRule::NonZero) - craft_pathops::area(&trimmed, FillRule::NonZero);
    assert!((left_out - lobe_area).abs() <= 0.02 * lobe_area, "{left_out} left out, {lobe_area} expected");

    let bad_trim = s.execute("object.path.outlineStroke", &json!({"trimInnerStrokeLobes": "false"})).unwrap_err();
    assert!(bad_trim.to_string().contains("trimInnerStrokeLobes"));

    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("effect.apply", &json!({"effect": "path.outlineStroke", "item": null, "params": {"width": 150, "onArt": false}})).unwrap();
    let baked = replay_outline(&mut s, "effect.expandAppearance", true);
    assert_eq!(baked.to_bezpath().winding(lobe()), 0, "Expand Appearance bakes the trimmed live effect");
    assert_ne!(baked.to_bezpath().winding(band()), 0, "and keeps the band");
}

/// Fill Area replays with the trimming setting that determined its live clipping mask.
#[test]
fn fill_area_replays_the_live_mask_with_the_recorded_trimming() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let rect = s.execute("shape.rectangle", &json!({"x": 210, "y": 132, "width": 8, "height": 8})).unwrap()["id"].clone();
    arc(&mut s);
    let arc = s.doc().unwrap().selection.objects[0].0;
    s.execute("select.set", &json!({"ids": [rect, arc]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    s.execute("effect.apply", &json!({"ids": [arc], "item": null, "effect": "path.outlineStroke", "params": {"width": 150}})).unwrap();

    let cmd = "shapeBuilder.copyRegion";
    let params = json!({"ids": [rect], "point": [214, 136]});
    let copied_path = |s: &Session, result: Value| {
        let id = NodeId(result["id"].as_u64().unwrap());
        s.doc().unwrap().doc.node(id).unwrap().path_data().unwrap().clone()
    };
    let first = with_trim_inner_lobes(false, || s.execute(cmd, &params)).unwrap();
    let first = copied_path(&s, first);
    let (recorded, replay) = s.journal.last().unwrap().clone();
    assert_eq!(recorded, cmd);
    assert_eq!(replay["trimInnerStrokeLobes"], json!(false));
    s.execute("edit.undo", &json!({})).unwrap();
    with_trim_inner_lobes(true, || {
        assert!(s.execute(cmd, &params).unwrap_err().to_string().contains("no enclosed area"));
        let result = s.replay(&recorded, &replay).unwrap();
        assert_eq!(copied_path(&s, result), first);
    });
}

/// A uniform width profile loses the lobe as a click target when trimming is on.
#[test]
fn clicks_follow_trimmed_width_profiles() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    arc(&mut s);
    s.execute("stroke.widthProfile.set", &json!({"points": [[0, 1, 1], [1, 1, 1]]})).unwrap();
    with_trim_inner_lobes(false, || assert_eq!(hit_at(&s, lobe()), Some(HitKind::Stroke)));
    with_trim_inner_lobes(true, || {
        assert_eq!(hit_at(&s, lobe()), None);
        assert_eq!(hit_at(&s, band()), Some(HitKind::Stroke));
    });
}

/// A rectangular crossing probe entirely inside the lobe selects the arc only with trimming off.
#[test]
fn crossing_the_lobe_follows_the_trim_setting() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    arc(&mut s);
    let p = lobe();
    let corners = [p + (-1.0, -1.0), p + (1.0, -1.0), p + (1.0, 1.0), p + (-1.0, 1.0), p + (-1.0, -1.0)];
    let doc = &s.doc().unwrap().doc;
    let touched = || touched_by_path(doc, &corners, PathTouchOptions::default());
    with_trim_inner_lobes(false, || assert_eq!(touched().len(), 1));
    with_trim_inner_lobes(true, || assert!(touched().is_empty()));
}
