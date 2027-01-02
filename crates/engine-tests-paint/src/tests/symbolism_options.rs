//! The Symbolism Tools Options the commands take: Method and pen pressure in `symbol.adjust`, the
//! Symbol Sizer's two options, the Symbol Sprayer's `attributes`, and `symbol.setDensity`.

use craft_geom::{Affine, Point, Rect};
use serde_json::{Value, json};
use vectorcraft_doc::{Document, Node, NodeKind};

use crate::*;

/// A document with the 20 pt square symbol "Dot" (its first instance is at 10, 10) and nothing
/// selected.
fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    s.execute("symbol.new", &json!({"name": "Dot"})).unwrap();
    s.select(|_, sel| sel.clear()).unwrap();
    s
}

/// An instance of Dot centered on (`x`, `y`), not selected.
fn dot(s: &mut Session, x: f64, y: f64) -> NodeId {
    let id = NodeId(s.execute("symbol.place", &json!({"name": "Dot", "x": x, "y": y})).unwrap()["id"].as_u64().unwrap());
    s.select(|_, sel| sel.clear()).unwrap();
    id
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).cloned().unwrap()
}

fn bounds(s: &Session, id: NodeId) -> Rect {
    node(s, id).geometric_bounds().unwrap()
}

fn xf(s: &Session, id: NodeId) -> Affine {
    match node(s, id).kind {
        NodeKind::SymbolInstance { xf, .. } => xf,
        other => panic!("not an instance: {other:?}"),
    }
}

fn center(s: &Session, id: NodeId) -> Point {
    xf(s, id) * Point::ZERO
}

/// The instance's rotation in radians.
fn angle(s: &Session, id: NodeId) -> f64 {
    let c = xf(s, id).as_coeffs();
    c[1].atan2(c[0])
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn state(s: &Session) -> (Document, usize) {
    ((*s.doc().unwrap().doc).clone(), undo_len(s))
}

fn adjust(s: &mut Session, p: Value) -> Value {
    s.execute("symbol.adjust", &p).unwrap()
}

/// `cmd` with `p` fails with the bad-parameter message `want` and leaves the document and the
/// undo history as they were.
fn refused(s: &mut Session, cmd: &str, p: Value, want: &str) {
    let before = state(s);
    let r = s.execute(cmd, &p);
    assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if msg == want), "{cmd} {p}: {r:?}");
    assert!(state(s) == before, "{cmd} {p} changed the document");
}

/// The children of symbol set `set`.
fn members(s: &Session, set: NodeId) -> Vec<NodeId> {
    node(s, set).children().unwrap().iter().map(|c| c.id).collect()
}

/// Method Average brings the sizes, rotations and opacities of the instances under the brush
/// toward their mean, whichever way Alt is; User Defined changes each one by the same amount.
#[test]
fn average_brings_the_instances_under_the_brush_toward_their_mean() {
    // Two instances 20 pt apart, the first grown, turned and faded alone.
    let pair = || {
        let mut s = session();
        let (a, b) = (dot(&mut s, 200.0, 150.0), dot(&mut s, 220.0, 150.0));
        let only_a = json!([[200, 150], [200, 150], [200, 150], [200, 150]]);
        for tool in ["size", "spin", "screen"] {
            adjust(&mut s, json!({"tool": tool, "points": only_a, "radius": 5, "intensity": 10}));
        }
        (s, a, b)
    };
    let (mut s, a, b) = pair();
    let (wa, wb) = (bounds(&s, a).width(), bounds(&s, b).width());
    let (ra, oa) = (angle(&s, a), node(&s, a).opacity);
    assert!(wa > wb + 1.0 && ra.abs() > 0.1 && oa < 0.9, "{wa} {wb} {ra} {oa}");
    assert_eq!((angle(&s, b), node(&s, b).opacity), (0.0, 1.0));
    // User Defined grows both by the same factor: they stay as far apart in size.
    let between = json!([[210, 150], [210, 150], [210, 150]]);
    let (mut user, ..) = pair();
    adjust(&mut user, json!({"tool": "size", "points": between, "radius": 40, "intensity": 10}));
    let ratio = |s: &Session| xf(s, a).determinant() / xf(s, b).determinant();
    assert!((ratio(&user) - ratio(&s)).abs() < 1e-9);
    // Average: the two sizes meet at their geometric mean.
    let before = ratio(&s);
    let product = xf(&s, a).determinant() * xf(&s, b).determinant();
    let (mut alt, ..) = pair();
    adjust(&mut s, json!({"tool": "size", "points": between, "radius": 40, "intensity": 10, "method": "average"}));
    assert!((ratio(&s) - 1.0).abs() < (before - 1.0).abs() / 2.0, "{} from {before}", ratio(&s));
    assert!((xf(&s, a).determinant() * xf(&s, b).determinant() / product - 1.0).abs() < 1e-9);
    adjust(&mut alt, json!({"tool": "size", "points": between, "radius": 40, "intensity": 10, "method": "average", "alt": true}));
    assert_eq!([xf(&alt, a), xf(&alt, b)], [xf(&s, a), xf(&s, b)], "Alt does not reverse an average");
    // The rotations and the opacities meet too.
    adjust(&mut s, json!({"tool": "spin", "points": between, "radius": 40, "intensity": 10, "method": "average"}));
    let (na, nb) = (angle(&s, a), angle(&s, b));
    assert!((na - nb).abs() < ra.abs() / 2.0 && nb.abs() > 1e-3, "{na} {nb} from {ra}");
    adjust(&mut s, json!({"tool": "screen", "points": between, "radius": 40, "intensity": 10, "method": "average"}));
    let (pa, pb) = (node(&s, a).opacity, node(&s, b).opacity);
    assert!(pa > oa && pb < 1.0 && (pa - pb).abs() < (1.0 - oa) / 2.0, "{pa} {pb} from {oa}");
}

/// `tool.setOption` refuses a Method, a Symbol Sprayer option or a checkbox value the Symbolism Tools
/// Options do not have, and sets none of the values given with it.
#[test]
fn bad_symbolism_tool_options_are_refused() {
    let mut s = session();
    let before = s.tool_options_of("symbolSizer");
    for (values, want) in [
        (json!({"proportional": false, "method": "smooth"}), "`method` must be one of userDefined, average, random"),
        (json!({"sprayScrunch": "random"}), "`sprayScrunch` must be one of average, userDefined"),
        (json!({"method": "average", "usePressure": 1}), "`usePressure` must be true or false"),
        (json!({"affectsDensity": "yes"}), "`affectsDensity` must be true or false"),
    ] {
        let r = s.set_tool_option_cmd(&json!({"tool": "symbolSizer", "values": values}));
        assert_eq!(r, Err(want.to_string()), "{values}");
        assert_eq!(s.tool_options_of("symbolSizer"), before, "{values}");
    }
    s.set_tool_option_cmd(&json!({"tool": "symbolSizer", "key": "method", "value": "random"})).unwrap();
    assert_eq!(s.tool_options_of("symbolSizer")["method"], json!("random"));
}

/// Average opacities below the Symbol Screener's least opacity (5%) stay below it: with the Screener
/// the instances meet at their mean, and a sprayed instance takes the mean of those under the brush.
#[test]
fn average_keeps_opacities_below_the_screeners_least() {
    let mut s = session();
    let set = NodeId(s.execute("symbol.spray", &json!({"name": "Dot", "points": [[200, 150]], "radius": 4})).unwrap()["id"].as_u64().unwrap());
    let a = members(&s, set)[0];
    let b = dot(&mut s, 220.0, 150.0);
    for (id, opacity) in [(a, 0), (b, 2)] {
        s.select(|_, sel| sel.set([id])).unwrap();
        s.execute("transparency.set", &json!({"opacity": opacity})).unwrap();
    }
    s.select(|_, sel| sel.set([set])).unwrap();
    // A new instance beside the invisible one takes its opacity.
    s.execute("symbol.spray", &json!({"name": "Dot", "points": [[185, 150]], "radius": 20})).unwrap();
    let sprayed = *members(&s, set).last().unwrap();
    assert_eq!(node(&s, sprayed).opacity, 0.0);
    // The Screener with Average brings 0% and 2% toward 1%, not up to 5%.
    s.select(|_, sel| sel.clear()).unwrap();
    adjust(&mut s, json!({"tool": "screen", "points": [[210, 150]], "radius": 40, "intensity": 10, "method": "average"}));
    let (pa, pb) = (node(&s, a).opacity, node(&s, b).opacity);
    assert!(pa > 0.0 && pa < 0.02 && pb < 0.02 && pb > 0.0, "{pa} {pb}");
}

/// Average over instances that already have the mean, or a stroke over no instance, changes
/// nothing and adds no undo step.
#[test]
fn average_at_the_mean_adds_no_undo_step() {
    let mut s = session();
    dot(&mut s, 200.0, 150.0);
    let before = state(&s);
    for tool in ["scrunch", "size", "spin", "stain", "screen", "style"] {
        let r = adjust(&mut s, json!({"tool": tool, "points": [[200, 150], [202, 150]], "radius": 30, "intensity": 10, "method": "average"}));
        assert_eq!(r["count"], 0, "{tool}");
        assert!(state(&s) == before, "{tool} changed the document");
    }
    let r = adjust(&mut s, json!({"tool": "size", "points": [[50, 50]], "radius": 10}));
    assert_eq!(r["count"], 0);
    assert!(state(&s) == before);
}

/// An instance the brush reaches but leaves as it is (the Symbol Screener with Alt on an opaque
/// instance, or without Alt on one at the lowest opacity it gives) is not counted, and a stroke
/// that changes no instance adds no undo step.
#[test]
fn an_instance_left_as_it_is_is_not_counted() {
    let mut s = session();
    let (opaque, faint) = (dot(&mut s, 100.0, 150.0), dot(&mut s, 300.0, 150.0));
    s.execute("transparency.set", &json!({"ids": [faint.0], "opacity": 5})).unwrap();
    let before = state(&s);
    let r = adjust(&mut s, json!({"tool": "screen", "points": [[100, 150]], "radius": 30, "intensity": 10, "alt": true}));
    assert_eq!(r["count"], 0, "Alt on an opaque instance");
    let r = adjust(&mut s, json!({"tool": "screen", "points": [[300, 150]], "radius": 30, "intensity": 10}));
    assert_eq!(r["count"], 0, "an instance at 5%");
    assert!(state(&s) == before, "a stroke that changes nothing changed the document or its history");
    // A stroke over both counts only the instance it changes.
    let r = adjust(&mut s, json!({"tool": "screen", "points": [[200, 150]], "radius": 150, "intensity": 10}));
    assert_eq!(r["count"], 1);
    assert!(node(&s, opaque).opacity < 1.0 && node(&s, faint).opacity == 0.05);
}

/// Average gives an opacity below 5% when that is the mean: the Symbol Sprayer's new instance and
/// the Symbol Screener's instances take the mean of the instances under the brush.
#[test]
fn average_keeps_a_mean_opacity_below_five_percent() {
    let mut s = session();
    let set = NodeId(s.execute("symbol.spray", &json!({"name": "Dot", "points": [[200, 150]], "radius": 4})).unwrap()["id"].as_u64().unwrap());
    let first = members(&s, set)[0];
    s.execute("transparency.set", &json!({"ids": [first.0], "opacity": 2})).unwrap();
    s.select(|_, sel| sel.set([set])).unwrap();
    s.execute("symbol.spray", &json!({"name": "Dot", "points": [[215, 150]], "radius": 30})).unwrap();
    let sprayed = *members(&s, set).last().unwrap();
    assert!((node(&s, sprayed).opacity - 0.02).abs() < 1e-6, "{}", node(&s, sprayed).opacity);
    // Two instances at 0% and 4%: Average brings both toward 2%, and neither goes past it.
    let mut s = session();
    let (a, b) = (dot(&mut s, 200.0, 150.0), dot(&mut s, 220.0, 150.0));
    s.execute("transparency.set", &json!({"ids": [a.0], "opacity": 0})).unwrap();
    s.execute("transparency.set", &json!({"ids": [b.0], "opacity": 4})).unwrap();
    adjust(&mut s, json!({"tool": "screen", "points": [[210, 150]], "radius": 40, "intensity": 10, "method": "average"}));
    let (pa, pb) = (node(&s, a).opacity, node(&s, b).opacity);
    assert!(pa > 0.0 && pa <= 0.02 + 1e-6 && (0.02 - 1e-6..0.04).contains(&pb), "{pa} {pb}");
}

/// Average evens out the Symbol Stainer's amount and the Symbol Scruncher's spacing.
#[test]
fn average_evens_out_the_stain_and_the_spacing() {
    let mut s = session();
    let (a, b, c) = (dot(&mut s, 180.0, 150.0), dot(&mut s, 200.0, 150.0), dot(&mut s, 260.0, 150.0));
    adjust(&mut s, json!({"tool": "stain", "points": [[180, 150], [180, 150]], "radius": 5, "intensity": 10, "color": "#ff0000"}));
    let amount = |s: &Session, id| node(s, id).appearance.fill().map_or(0.0, |f| f.opacity);
    let stained = amount(&s, a);
    assert!(stained > 0.2 && amount(&s, b) == 0.0);
    adjust(
        &mut s,
        json!({"tool": "stain", "points": [[190, 150], [190, 150]], "radius": 30, "intensity": 10, "method": "average", "color": "#0000ff"}),
    );
    assert!(amount(&s, a) < stained && amount(&s, b) > 0.0, "{} {}", amount(&s, a), amount(&s, b));
    // The stained instance keeps its red, and the other takes the red of the stained one.
    for id in [a, b] {
        assert_eq!(node(&s, id).appearance.fill().and_then(|f| f.paint.color()).map(|c| c.to_hex()).as_deref(), Some("#ff0000"));
    }
    // Scrunch: the three are 20 and 60 apart; their distances from their middle even out.
    let reach = |s: &Session| {
        let xs = [a, b, c].map(|id| center(s, id).x);
        let middle = xs.iter().sum::<f64>() / 3.0;
        xs.map(|x| (x - middle).abs())
    };
    let spread = |r: [f64; 3]| r.iter().cloned().fold(0.0, f64::max) - r.iter().cloned().fold(f64::INFINITY, f64::min);
    let before = spread(reach(&s));
    adjust(&mut s, json!({"tool": "scrunch", "points": [[213, 150], [213, 150]], "radius": 120, "intensity": 10, "method": "average"}));
    assert!(spread(reach(&s)) < before * 0.8, "{} from {before}", spread(reach(&s)));
}

/// Method Random gives each instance its own share of the change, the same for a stroke however
/// often it is applied; User Defined changes instances at the same distance alike.
#[test]
fn random_changes_each_instance_by_its_own_share() {
    let grown = |method: Option<&str>| {
        let mut s = session();
        let ids = [(180.0, 150.0), (220.0, 150.0), (200.0, 130.0), (200.0, 170.0)].map(|(x, y)| dot(&mut s, x, y));
        let mut p = json!({"tool": "size", "points": [[200, 150], [200, 150]], "radius": 60, "intensity": 10});
        if let Some(m) = method {
            p["method"] = json!(m);
        }
        adjust(&mut s, p);
        ids.map(|id| bounds(&s, id).width())
    };
    let user = grown(None);
    assert!(user.iter().all(|w| (w - user[0]).abs() < 1e-9 && *w > 20.5), "{user:?}");
    assert_eq!(grown(Some("userDefined")), user);
    let random = grown(Some("random"));
    assert!(random.iter().any(|w| (w - random[0]).abs() > 0.05), "{random:?}");
    // From none of the User Defined change to twice it.
    let twice = user[0] * user[0] / 20.0;
    assert!(random.iter().all(|w| *w >= 20.0 - 1e-9 && *w <= twice + 1e-9), "{random:?} within 20..{twice}");
    assert_eq!(grown(Some("random")), random);
}

/// With Method Random the Symbol Styler gives each instance its share of the style scaled by the
/// brush strength: at Intensity 1 a tenth of what it gives at Intensity 10.
#[test]
fn random_style_follows_the_brush_strength() {
    let styled = |intensity: u32| {
        let mut s = session();
        let ids = [(200.0, 150.0), (201.0, 150.0), (200.0, 151.0), (199.0, 150.0), (200.0, 149.0)].map(|(x, y)| dot(&mut s, x, y));
        let p = json!({"tool": "style", "points": [[200, 150]], "radius": 1000, "intensity": intensity, "method": "random", "style": "Heavy Ink"});
        adjust(&mut s, p);
        ids.map(|id| f64::from(node(&s, id).appearance.fill().map_or(0.0, |f| f.opacity)))
    };
    let (full, low) = (styled(10), styled(1));
    assert!(full.iter().any(|o| *o > 0.05), "{full:?}");
    for (f, l) in full.iter().zip(&low) {
        assert!((l - f * 0.1).abs() < 1e-3, "{low:?} against {full:?}");
    }
}

/// A `method` that is none of the three is an error and changes nothing; the Symbol Shifter takes
/// one and shifts as it does without.
#[test]
fn an_unknown_method_is_refused() {
    let mut s = session();
    let a = dot(&mut s, 200.0, 150.0);
    for (bad, shown) in [(json!("smooth"), "\"smooth\""), (json!(3), "3"), (json!(true), "true"), (json!("Average"), "\"Average\"")] {
        for tool in ["size", "shift"] {
            let want = format!("`method` must be userDefined, average or random, not {shown}");
            refused(&mut s, "symbol.adjust", json!({"tool": tool, "points": [[200, 150]], "method": bad}), &want);
        }
    }
    let shifted = |method: Value| {
        let mut s = session();
        let a = dot(&mut s, 200.0, 150.0);
        adjust(&mut s, json!({"tool": "shift", "points": [[200, 150], [215, 150]], "intensity": 10, "method": method}));
        center(&s, a)
    };
    let moved = shifted(Value::Null);
    assert!(moved.x > 205.0);
    for method in ["average", "random", "userDefined"] {
        assert_eq!(shifted(json!(method)), moved, "{method}");
    }
    assert_eq!(center(&s, a), Point::new(200.0, 150.0));
}

/// `tool.setOption` refuses a Symbolism Tools Options value of the wrong kind or name, and the
/// tool's options stay as they were.
#[test]
fn tool_set_option_refuses_bad_symbolism_options() {
    let mut s = session();
    let before = s.tool_options_of("symbolSizer");
    for (key, bad, want) in [
        ("method", json!("smooth"), "`method` must be one of userDefined, average, random"),
        ("sprayStain", json!("random"), "`sprayStain` must be one of average, userDefined"),
        ("usePressure", json!("yes"), "`usePressure` must be true or false"),
        ("diameter", json!("big"), "`diameter` must be a number from 2 to 2000"),
        ("style", json!(3), "`style` must be a string or null"),
        ("diameter", json!(1), "`diameter` must be a number from 2 to 2000"),
    ] {
        let r = s.set_tool_option_cmd(&json!({"tool": "symbolSizer", "values": {key: bad}}));
        assert_eq!(r, Err(want.to_string()), "{key}");
        assert_eq!(s.tool_options_of("symbolSizer"), before, "{key}");
    }
    let r = s.set_tool_option_cmd(&json!({"tool": "symbolSizer", "values": {"method": "random", "sprayStain": "userDefined"}})).unwrap();
    assert_eq!((r["method"].as_str(), r["sprayStain"].as_str()), (Some("random"), Some("userDefined")));
    // Every option the options dialog sends is taken, together.
    let all = json!({
        "diameter": 100.0, "intensity": 6.0, "density": 4.0, "usePressure": true, "method": "average", "showBrush": false,
        "sprayScrunch": "userDefined", "spraySize": "userDefined", "spraySpin": "userDefined", "sprayScreen": "userDefined",
        "sprayStain": "average", "sprayStyle": "userDefined", "proportional": false, "affectsDensity": true,
    });
    let r = s.set_tool_option_cmd(&json!({"tool": "symbolSizer", "values": all})).unwrap();
    for (key, v) in all.as_object().unwrap() {
        assert_eq!(&r[key], v, "{key}");
    }
}

/// With `usePressure` each point's pen pressure is the intensity there; without it the pressure is
/// not used. A pressure that isn't a number is an error.
#[test]
fn pen_pressure_is_the_intensity_with_use_pressure() {
    let width = |points: Value, use_pressure: Option<bool>, intensity: f64| {
        let mut s = session();
        let a = dot(&mut s, 200.0, 150.0);
        let mut p = json!({"tool": "size", "points": points, "radius": 40, "intensity": intensity});
        if let Some(on) = use_pressure {
            p["usePressure"] = json!(on);
        }
        let count = adjust(&mut s, p)["count"].as_u64().unwrap();
        (bounds(&s, a).width(), count)
    };
    let (light, _) = width(json!([[200, 150, 0.25]]), Some(true), 5.0);
    let (hard, _) = width(json!([[200, 150, 1.0]]), Some(true), 5.0);
    assert!(20.0 < light && light < hard, "{light} {hard}");
    // Full pressure is intensity 10, whatever `intensity` says; a point without a pressure has 1.
    assert_eq!(width(json!([[200, 150]]), None, 10.0).0, hard);
    assert_eq!(width(json!([[200, 150]]), Some(true), 1.0).0, hard);
    assert_eq!(width(json!([[200, 150, null]]), Some(true), 1.0).0, hard);
    // No pressure: the instance stays as it is.
    assert_eq!(width(json!([[200, 150, 0]]), Some(true), 5.0), (20.0, 0));
    // A pressure outside 0..1 is kept within it.
    assert_eq!(width(json!([[200, 150, 7]]), Some(true), 5.0).0, hard);
    // Without Use Pressure Pen the pressure is not used.
    assert_eq!(width(json!([[200, 150, 0.25]]), None, 10.0).0, hard);
    assert_eq!(width(json!([[200, 150, 0.25]]), Some(false), 10.0).0, hard);
    let mut s = session();
    dot(&mut s, 200.0, 150.0);
    for tool in ["size", "shift"] {
        refused(
            &mut s,
            "symbol.adjust",
            json!({"tool": tool, "points": [[200, 150, "hard"]], "usePressure": true}),
            "a point's pressure must be a number, not \"hard\"",
        );
        // Also on a point without coordinates, beside one that has them.
        refused(
            &mut s,
            "symbol.adjust",
            json!({"tool": tool, "points": [[200, 150], [null, 0, "bad"]], "usePressure": true}),
            "a point's pressure must be a number, not \"bad\"",
        );
    }
    for key in ["usePressure", "proportional", "affectsDensity"] {
        let mut p = json!({"tool": "size", "points": [[200, 150]]});
        p[key] = json!("yes");
        refused(&mut s, "symbol.adjust", p, &format!("`{key}` must be true or false"));
    }
}

/// The Symbol Sizer without Proportional Resizing resizes along the drag: a level drag the width,
/// an upright one the height, a click both.
#[test]
fn the_sizer_without_proportional_resizing_resizes_along_the_drag() {
    let size = |points: Value, proportional: Option<bool>| {
        let mut s = session();
        let a = dot(&mut s, 200.0, 150.0);
        let mut p = json!({"tool": "size", "points": points, "radius": 60, "intensity": 10});
        if let Some(on) = proportional {
            p["proportional"] = json!(on);
        }
        adjust(&mut s, p);
        (bounds(&s, a).width(), bounds(&s, a).height())
    };
    let level = json!([[195, 150], [205, 150]]);
    let (w, h) = size(level.clone(), Some(false));
    assert!(w > 21.0 && (h - 20.0).abs() < 1e-9, "{w} x {h}");
    let (w, h) = size(json!([[200, 145], [200, 155]]), Some(false));
    assert!(h > 21.0 && (w - 20.0).abs() < 1e-9, "{w} x {h}");
    let (w, h) = size(json!([[200, 150]]), Some(false));
    assert!(w > 20.5 && (w - h).abs() < 1e-9, "{w} x {h}");
    // Proportional Resizing (the default) keeps the shape for any drag, at the same area.
    let (pw, ph) = size(level.clone(), None);
    assert!(pw > 20.5 && (pw - ph).abs() < 1e-9, "{pw} x {ph}");
    assert_eq!(size(level.clone(), Some(true)), (pw, ph));
    let (w, h) = size(level, Some(false));
    assert!((w * h - pw * ph).abs() < 1e-6, "{w} x {h} against {pw} x {ph}");
}

/// With Resizing Affects Density an instance moves away from the brush's center as it grows and
/// toward it as it shrinks; without, it stays where it is.
#[test]
fn resizing_affects_density_moves_instances_from_the_brush_center() {
    let at = |affects: Option<bool>, alt: bool| {
        let mut s = session();
        let a = dot(&mut s, 220.0, 150.0);
        let mut p = json!({"tool": "size", "points": [[200, 150], [200, 150]], "radius": 60, "intensity": 10, "alt": alt});
        if let Some(on) = affects {
            p["affectsDensity"] = json!(on);
        }
        adjust(&mut s, p);
        (center(&s, a), bounds(&s, a).width())
    };
    let (stays, grown) = at(None, false);
    assert!((stays.x - 220.0).abs() < 1e-9 && grown > 20.5);
    assert_eq!(at(Some(false), false), (stays, grown));
    let (away, width) = at(Some(true), false);
    assert!(away.x > 220.5 && (away.y - 150.0).abs() < 1e-9 && width > 20.5, "{away:?}");
    let (toward, width) = at(Some(true), true);
    assert!(toward.x < 219.5 && width < 19.5, "{toward:?}");
}

/// A new instance of the Symbol Sprayer takes the mean of the selected set's instances under the
/// brush for each attribute that is `average`, and the plain value for each that is `userDefined`.
#[test]
fn the_sprayer_gives_new_instances_the_average_or_the_user_defined_values() {
    let mut s = session();
    let set = NodeId(s.execute("symbol.spray", &json!({"name": "Dot", "points": [[200, 150]], "radius": 4})).unwrap()["id"].as_u64().unwrap());
    let first = members(&s, set)[0];
    // In an area without instances an average is the plain value.
    assert!(node(&s, first).opacity == 1.0 && node(&s, first).appearance.fill().is_none() && angle(&s, first) == 0.0);
    // Grow, fade and stain the set's one instance.
    let on_it = json!([[200, 150], [200, 150], [200, 150], [200, 150], [200, 150], [200, 150]]);
    for tool in ["size", "screen", "stain"] {
        adjust(&mut s, json!({"tool": tool, "points": on_it, "radius": 40, "intensity": 10, "color": "#ff0000"}));
    }
    let look = |s: &Session, id: NodeId| {
        let n = node(s, id);
        (bounds(s, id).width(), n.opacity, n.appearance.fill().map(|f| (f.paint.color().map(|c| c.to_hex()), f.opacity)))
    };
    let (width, opacity, stain) = look(&s, first);
    assert!(width > 24.0 && opacity < 0.7 && stain.as_ref().is_some_and(|(_, amount)| *amount > 0.5), "{width} {opacity} {stain:?}");
    let spray = |s: &mut Session, at: Value, extra: Value| {
        let mut p = json!({"name": "Dot", "points": at, "radius": 30});
        for (k, v) in extra.as_object().unwrap() {
            p[k] = v.clone();
        }
        s.execute("symbol.spray", &p).unwrap();
        *members(s, set).last().unwrap()
    };
    // Average (the default): the new instance, sprayed beside it, looks like it, at its size.
    let near = spray(&mut s, json!([[215, 150]]), json!({}));
    let (w, o, f) = look(&s, near);
    assert!((w / width - 1.0).abs() < 1e-9, "{w} of {width}");
    assert_eq!((o, f), (opacity, stain.clone()));
    // The averages of two instances that look alike are theirs.
    let third = spray(&mut s, json!([[208, 165]]), json!({"attributes": {"size": "average", "screen": null}}));
    assert_eq!(look(&s, third).1, opacity);
    // Style: Average replaces a User Defined stain with the fill of the instances under the brush.
    let mixed = spray(&mut s, json!([[205, 160]]), json!({"attributes": {"stain": "userDefined"}, "color": "#0000ff"}));
    assert_eq!(look(&s, mixed).2.map(|(c, _)| c), stain.clone().map(|(c, _)| c));
    // Outside the brush's radius of every instance, the plain values: the symbol's own size.
    let far = spray(&mut s, json!([[330, 250]]), json!({}));
    let (w, o, f) = look(&s, far);
    assert!((w / 20.0 - 1.0).abs() < 1e-9 && o == 1.0 && f.is_none(), "{w} {o} {f:?}");
    // User Defined: the symbol's size and opaque; Style: Average still gives the fill under the brush.
    let user = json!({"size": "userDefined", "screen": "userDefined", "stain": "userDefined", "spin": "userDefined"});
    let plain = spray(&mut s, json!([[212, 140]]), json!({"attributes": user, "color": "#0000ff"}));
    let (w, o, f) = look(&s, plain);
    assert!((w / 20.0 - 1.0).abs() < 0.11 && o == 1.0, "{w} {o}");
    assert_eq!(f.map(|(c, _)| c), stain.clone().map(|(c, _)| c));
    assert_eq!(angle(&s, plain), 0.0, "one point has no direction");
    // With no fill under the brush, Stain: User Defined is the fill color in full, and a User Defined
    // style without a fill (the document has only the default style) leaves it.
    let blue = spray(&mut s, json!([[330, 40]]), json!({"attributes": user, "color": "#0000ff"}));
    assert_eq!(look(&s, blue).2, Some((Some("#0000ff".to_string()), 1.0)));
    let styled = json!({"stain": "userDefined", "style": "userDefined"});
    let blue = spray(&mut s, json!([[330, 100]]), json!({"attributes": styled, "color": "#0000ff"}));
    assert_eq!(look(&s, blue).2, Some((Some("#0000ff".to_string()), 1.0)));
    // Spin: User Defined turns the instances the way the stroke runs (here: down the page).
    let down = spray(&mut s, json!([[100, 40], [100, 140]]), json!({"attributes": {"spin": "userDefined"}}));
    assert!((angle(&s, down) - std::f64::consts::FRAC_PI_2).abs() < 1e-9, "{}", angle(&s, down));
    let level = spray(&mut s, json!([[40, 260], [140, 260]]), json!({}));
    assert_eq!(angle(&s, level), 0.0, "Average, with no instance under the brush");
}

/// Size: Average is a size on the page, the same measure for every symbol: a 20 pt symbol sprayed
/// beside an 80 pt one is 80 pt, and the Sizer brings the two to 40 pt. With no instance under the
/// brush a sprayed instance has its symbol's own size, whatever `scale` is.
#[test]
fn average_sizes_are_sizes_on_the_page_for_every_symbol() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 200, "width": 80, "height": 80})).unwrap();
    s.execute("symbol.new", &json!({"name": "Big"})).unwrap();
    s.select(|_, sel| sel.clear()).unwrap();
    let set = NodeId(s.execute("symbol.spray", &json!({"name": "Big", "points": [[200, 150]], "radius": 4})).unwrap()["id"].as_u64().unwrap());
    let big = members(&s, set)[0];
    assert!((bounds(&s, big).width() - 80.0).abs() < 1e-9);
    let spray = |s: &mut Session, at: Value| {
        s.execute("symbol.spray", &json!({"name": "Dot", "points": at, "radius": 30, "scale": 2})).unwrap();
        *members(s, set).last().unwrap()
    };
    let near = spray(&mut s, json!([[215, 150]]));
    assert!((bounds(&s, near).width() - 80.0).abs() < 1e-9, "{}", bounds(&s, near).width());
    let far = spray(&mut s, json!([[350, 40]]));
    assert!((bounds(&s, far).width() - 20.0).abs() < 1e-9, "{}", bounds(&s, far).width());
    // The Sizer: an unscaled Dot and an unscaled Big meet at the geometric mean of 20 and 80.
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 200, "width": 80, "height": 80})).unwrap();
    s.execute("symbol.new", &json!({"name": "Big"})).unwrap();
    s.select(|_, sel| sel.clear()).unwrap();
    let small = dot(&mut s, 200.0, 150.0);
    let big = NodeId(s.execute("symbol.place", &json!({"name": "Big", "x": 220, "y": 150})).unwrap()["id"].as_u64().unwrap());
    s.select(|_, sel| sel.clear()).unwrap();
    let between = json!([[210, 150], [210, 150], [210, 150], [210, 150], [210, 150], [210, 150]]);
    adjust(&mut s, json!({"tool": "size", "points": between, "radius": 30, "intensity": 10, "method": "average"}));
    let (ws, wb) = (bounds(&s, small).width(), bounds(&s, big).width());
    assert!(ws > 30.0 && wb < 55.0 && (ws * wb / 1600.0 - 1.0).abs() < 1e-9, "{ws} {wb}");
    // A symbol without a recorded size is measured by its art: here 80 pt art drawn at its own size.
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 200, "width": 20, "height": 20})).unwrap();
    s.execute("symbol.new", &json!({"name": "Loose"})).unwrap();
    s.edit("Forget size", |d, _| {
        if let Some(m) = d.unknown.get_mut(vectorcraft_doc::SYMBOL_SIZES).and_then(Value::as_object_mut) {
            m.remove("Loose");
        }
        for sym in d.symbols.iter_mut().filter(|sym| sym.name == "Loose") {
            std::sync::Arc::make_mut(&mut sym.art).transform(Affine::scale(4.0), false);
        }
        Ok(())
    })
    .unwrap();
    s.select(|_, sel| sel.clear()).unwrap();
    let small = dot(&mut s, 200.0, 150.0);
    let loose = NodeId(s.execute("symbol.place", &json!({"name": "Loose", "x": 220, "y": 150})).unwrap()["id"].as_u64().unwrap());
    s.select(|_, sel| sel.clear()).unwrap();
    // Its width as drawn, measured by its symbol's art.
    let drawn = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        node(s, loose).geometric_bounds_with(&d.symbol_boxes()).unwrap().width()
    };
    assert!((drawn(&s) - 80.0).abs() < 1e-9, "{}", drawn(&s));
    adjust(&mut s, json!({"tool": "size", "points": between, "radius": 30, "intensity": 10, "method": "average"}));
    let (ws, wl) = (bounds(&s, small).width(), drawn(&s));
    assert!(ws > 30.0 && wl < 55.0, "{ws} {wl}");
    // A new set sprayed with Size: Average is spaced by the size it is placed at, not by `scale`.
    s.select(|_, sel| sel.clear()).unwrap();
    let stroke: Vec<Value> = (0..50).map(|i| json!([100.0 + 4.0 * f64::from(i), 20.0])).collect();
    let r = s.execute("symbol.spray", &json!({"name": "Dot", "points": stroke, "radius": 2, "scale": 100})).unwrap();
    assert!(r["count"].as_u64().unwrap() > 5, "{r}");
    // The 80 pt art of a symbol without a recorded size spaces new instances by its own size.
    s.select(|_, sel| sel.clear()).unwrap();
    let stroke: Vec<Value> = (0..50).map(|i| json!([100.0 + 4.0 * f64::from(i), 280.0])).collect();
    let r = s.execute("symbol.spray", &json!({"name": "Loose", "points": stroke, "radius": 2})).unwrap();
    assert!(r["count"].as_u64().unwrap() <= 5, "{r}");
}

/// Spin: Average turns a new instance to the mean direction of the instances under the brush, and
/// Scrunch: Average spaces new instances as those under the brush are spaced.
#[test]
fn the_sprayer_averages_rotation_and_spacing() {
    // A set of six instances 30 pt apart, turned by a drag of the Symbol Spinner; then a stroke
    // along the row, 4 pt between its points, with Scrunch as given. Returns the rotations of the
    // six, how many instances the stroke added and the rotation of the last one.
    let sprayed = |scrunch: &str| {
        let mut s = session();
        let row: Vec<Value> = (0..6).map(|i| json!([100.0 + 30.0 * f64::from(i), 100.0])).collect();
        let p = json!({"name": "Dot", "points": row, "radius": 2, "density": 10});
        let set = NodeId(s.execute("symbol.spray", &p).unwrap()["id"].as_u64().unwrap());
        assert_eq!(members(&s, set).len(), 6);
        adjust(&mut s, json!({"tool": "spin", "points": [[175, 60], [176, 60], [177, 60], [178, 60]], "radius": 200, "intensity": 10}));
        let turned: Vec<f64> = members(&s, set).iter().map(|id| angle(&s, *id)).collect();
        let stroke: Vec<Value> = (0..40).map(|i| json!([100.0 + 4.0 * f64::from(i), 100.0])).collect();
        let p = json!({"name": "Dot", "points": stroke, "radius": 40, "density": 10, "attributes": {"scrunch": scrunch}});
        let n = s.execute("symbol.spray", &p).unwrap()["count"].as_u64().unwrap();
        let new = *members(&s, set).last().unwrap();
        (turned, n, angle(&s, new))
    };
    let (turned, plain, _) = sprayed("userDefined");
    assert!(turned.iter().all(|a| a.abs() > 0.05 && a.signum() == turned[0].signum()), "{turned:?}");
    // User Defined keeps new instances 3 pt apart (20 pt × 0.15 at density 10); Average keeps them
    // as far apart as the instances under the brush are, about 30 pt.
    let (_, spaced, new_angle) = sprayed("average");
    assert!(spaced < plain, "{spaced} spaced like the row against {plain}");
    assert!(new_angle.signum() == turned[0].signum() && new_angle.abs() > 0.05, "{new_angle} against {turned:?}");
}

/// The Symbol Sprayer's `attributes` must be an object of the six keys, each `average` or
/// `userDefined`; anything else is an error and sprays nothing.
#[test]
fn bad_sprayer_attributes_are_refused() {
    let mut s = session();
    let calls = [
        (json!("average"), "`attributes` must be an object, not \"average\"".to_string()),
        (json!(["size"]), "`attributes` must be an object, not [\"size\"]".to_string()),
        (json!({"density": "average"}), "unknown attribute `density`".to_string()),
        (json!({"size": "big"}), "attribute `size` must be average or userDefined, not \"big\"".to_string()),
        (json!({"spin": true}), "attribute `spin` must be average or userDefined, not true".to_string()),
        (json!({"style": "Average"}), "attribute `style` must be average or userDefined, not \"Average\"".to_string()),
    ];
    for (attributes, want) in calls {
        refused(&mut s, "symbol.spray", json!({"name": "Dot", "points": [[200, 150]], "attributes": attributes}), &want);
    }
    refused(&mut s, "symbol.spray", json!({"name": "Dot", "points": [[200, 150]], "keepModel": "yes"}), "`keepModel` must be true or false");
    refused(&mut s, "symbol.spray", json!({"name": "Dot", "points": [[200, 150, "x"]]}), "a point's pressure must be a number, not \"x\"");
    // Style: User Defined with a style the document does not have; Average does not use it.
    let user = json!({"name": "Dot", "points": [[200, 150]], "attributes": {"style": "userDefined"}, "style": "Nope"});
    refused(&mut s, "symbol.spray", user, "unknown graphic style `Nope`");
    let number = json!({"name": "Dot", "points": [[200, 150]], "attributes": {"style": "userDefined"}, "style": 3});
    refused(&mut s, "symbol.spray", number, "`style` must be a graphic style's name, not 3");
    let average = json!({"name": "Dot", "points": [[200, 150]], "style": "Nope"});
    assert_eq!(s.execute("symbol.spray", &average).unwrap()["count"], 1);
    let all = json!({"scrunch": "average", "size": "userDefined", "spin": null, "screen": "average", "stain": "average", "style": "average"});
    assert_eq!(s.execute("symbol.spray", &json!({"name": "Dot", "points": [[200, 150]], "attributes": all})).unwrap()["count"], 1);
}

/// `symbol.setDensity` spaces a symbol set's instances from its middle as the new density packs
/// them, as one undo step, and adds none when no instance moves.
#[test]
fn set_density_spaces_the_instances_of_a_symbol_set() {
    let mut s = session();
    let row: Vec<Value> = (0..8).map(|i| json!([40.0 + 40.0 * f64::from(i), 150.0])).collect();
    let set = NodeId(s.execute("symbol.spray", &json!({"name": "Dot", "points": row, "radius": 4})).unwrap()["id"].as_u64().unwrap());
    let ids = members(&s, set);
    assert_eq!(ids.len(), 8);
    let centers = |s: &Session| ids.iter().map(|id| center(s, *id)).collect::<Vec<_>>();
    let middle = |c: &[Point]| Point::new(c.iter().map(|p| p.x).sum::<f64>() / 8.0, c.iter().map(|p| p.y).sum::<f64>() / 8.0);
    let (was, steps) = (centers(&s), undo_len(&s));
    // From 5 to 9: 0.25 / 0.65 of each distance from the middle, which stays where it is.
    let r = s.execute("symbol.setDensity", &json!({"from": 5, "to": 9})).unwrap();
    assert_eq!(r, json!({"ids": [set.0], "count": 8}));
    assert_eq!(undo_len(&s), steps + 1);
    let now = centers(&s);
    let (m, ratio) = (middle(&was), 0.25 / 0.65);
    assert!(middle(&now).distance(m) < 1e-9);
    for (before, after) in was.iter().zip(&now) {
        assert!(after.distance(m + (*before - m) * ratio) < 1e-9, "{before:?} -> {after:?}");
    }
    // Back from 9 to 5: where they were, once for a set named twice.
    let r = s.execute("symbol.setDensity", &json!({"from": 9, "to": 5, "ids": [set.0, set.0]})).unwrap();
    assert_eq!(r, json!({"ids": [set.0], "count": 8}));
    assert!(centers(&s).iter().zip(&was).all(|(a, b)| a.distance(*b) < 1e-9));
    // The density the set has (5, a `from` of 7 notwithstanding): no instance moves and no undo
    // step is added.
    let steps = undo_len(&s);
    assert_eq!(s.execute("symbol.setDensity", &json!({"from": 7, "to": 5})).unwrap(), json!({"ids": [], "count": 0}));
    assert_eq!(undo_len(&s), steps);
    // Undo puts a spaced set back.
    s.execute("symbol.setDensity", &json!({"from": 5, "to": 1, "id": set.0})).unwrap();
    assert!(centers(&s)[0].distance(was[0]) > 1.0);
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(centers(&s).iter().zip(&was).all(|(a, b)| a.distance(*b) < 1e-9));
}

/// A set packs from the density it was created at, whatever `from` says and whatever density more
/// instances were sprayed into it at; a set without a recorded density packs from `from`.
#[test]
fn set_density_starts_from_the_density_a_set_was_sprayed_at() {
    let mut s = session();
    let row: Vec<Value> = (0..4).map(|i| json!([60.0 + 60.0 * f64::from(i), 150.0])).collect();
    let set = NodeId(s.execute("symbol.spray", &json!({"name": "Dot", "points": row, "radius": 4, "density": 2})).unwrap()["id"].as_u64().unwrap());
    let ids = members(&s, set);
    let xs = |s: &Session| ids.iter().map(|id| center(s, *id).x).collect::<Vec<_>>();
    let was = xs(&s);
    let middle = was.iter().sum::<f64>() / 4.0;
    s.execute("symbol.setDensity", &json!({"from": 5, "to": 9})).unwrap();
    let ratio = 0.25 / 0.95;
    for (before, after) in was.iter().zip(xs(&s)) {
        assert!((after - (middle + (before - middle) * ratio)).abs() < 1e-9, "{before} -> {after}");
    }
    // Given density 2, the set stays at 2 when more instances are sprayed into it at 9.
    s.execute("symbol.setDensity", &json!({"from": 5, "to": 2, "ids": [set.0]})).unwrap();
    s.execute("symbol.spray", &json!({"name": "Dot", "points": [[300, 200]], "radius": 4, "density": 9})).unwrap();
    assert_eq!(s.execute("symbol.setDensity", &json!({"from": 9, "to": 2, "ids": [set.0]})).unwrap()["count"], 0);
    // Without the record (a set grouped by hand), `from` is the starting density.
    let mut s = session();
    let (a, b) = (dot(&mut s, 100.0, 150.0), dot(&mut s, 200.0, 150.0));
    s.select(|_, sel| sel.set([a, b])).unwrap();
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.edit("Name", |d, _| {
        if let Some(n) = d.node_mut(group) {
            n.name = Some("Symbol Set".into());
        }
        Ok(())
    })
    .unwrap();
    s.execute("symbol.setDensity", &json!({"from": 5, "to": 9, "ids": [group.0]})).unwrap();
    assert!((center(&s, a).x - (150.0 - 50.0 * 0.25 / 0.65)).abs() < 1e-9, "{:?}", center(&s, a));
}

/// A set duplicated packs from the density recorded for its source, and a pasted set from the
/// density its source had at Copy: after Cut, after the source is given another density, and in
/// another document.
#[test]
fn a_copied_set_packs_from_the_density_of_its_source() {
    for copy in ["duplicate", "paste", "cut", "changed after copy", "other document"] {
        let mut s = session();
        let row: Vec<Value> = (0..4).map(|i| json!([60.0 + 60.0 * f64::from(i), 150.0])).collect();
        let set =
            NodeId(s.execute("symbol.spray", &json!({"name": "Dot", "points": row, "radius": 4, "density": 2})).unwrap()["id"].as_u64().unwrap());
        s.select(|_, sel| sel.set([set])).unwrap();
        let first = match copy {
            "duplicate" => "edit.duplicate",
            "cut" => "edit.cut",
            _ => "edit.copy",
        };
        s.execute(first, &json!({})).unwrap();
        if copy == "changed after copy" {
            s.execute("symbol.setDensity", &json!({"from": 5, "to": 9, "ids": [set.0]})).unwrap();
        }
        if copy == "other document" {
            s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        }
        if copy != "duplicate" {
            s.execute("edit.paste", &json!({})).unwrap();
        }
        let copied = s.doc().unwrap().selection.objects.clone();
        assert!(copied.len() == 1 && (copy == "other document" || copied[0] != set), "{copy}: {copied:?}");
        let ids = members(&s, copied[0]);
        let xs = |s: &Session| ids.iter().map(|id| center(s, *id).x).collect::<Vec<_>>();
        let was = xs(&s);
        let middle = was.iter().sum::<f64>() / 4.0;
        s.execute("symbol.setDensity", &json!({"from": 5, "to": 9, "ids": [copied[0].0]})).unwrap();
        for (before, after) in was.iter().zip(xs(&s)) {
            assert!((after - (middle + (before - middle) * 0.25 / 0.95)).abs() < 1e-9, "{copy}: {before} -> {after}");
        }
    }
}

/// The symbol sets of a file placed without a link, or whose link is broken, pack from the densities the
/// file records for them, and a set that it records none for packs from `from`.
#[test]
fn a_placed_set_packs_from_the_density_its_file_records() {
    let dir = vectorcraft_testkit::TempDir::new("placed-set-density");
    let path = dir.join("sets.vectorcraft").to_string_lossy().into_owned();
    let mut source = session();
    let sets = [60.0, 200.0].map(|y| {
        let row: Vec<Value> = (0..4).map(|i| json!([60.0 + 60.0 * f64::from(i), y])).collect();
        source.select(|_, sel| sel.clear()).unwrap();
        let r = source.execute("symbol.spray", &json!({"name": "Dot", "points": row, "radius": 4, "density": 2})).unwrap();
        r["id"].as_u64().unwrap()
    });
    source
        .edit("Drop the Second Density", |d, _| {
            if let Some(Value::Object(m)) = d.unknown.get_mut(Document::SYMBOL_SET_DENSITY_KEY) {
                m.remove(&sets[1].to_string());
            }
            Ok(())
        })
        .unwrap();
    source.execute("document.save", &json!({"path": path})).unwrap();

    for link in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let placed = s.execute("file.place", &json!({"path": path, "link": link})).unwrap();
        if link {
            s.execute("links.embed", &json!({"ids": placed["ids"]})).unwrap();
        }
        let mut found = vec![];
        for layer in s.doc().unwrap().doc.layers.iter() {
            layer.walk(&mut |n| {
                if vectorcraft_engine::cmd::is_symbol_set(n) {
                    found.push(n.id);
                }
            });
        }
        assert_eq!(found.len(), 2, "link {link}");
        // The first set has density 2, whose spacing is 0.95. The second one packs from 5, whose spacing is 0.65.
        for (set, spacing) in found.into_iter().zip([0.95, 0.65]) {
            let ids = members(&s, set);
            assert_eq!(ids.len(), 4, "link {link}");
            let xs = |s: &Session| ids.iter().map(|id| center(s, *id).x).collect::<Vec<_>>();
            let was = xs(&s);
            let middle = was.iter().sum::<f64>() / 4.0;
            s.execute("symbol.setDensity", &json!({"from": 5, "to": 9, "ids": [set.0]})).unwrap();
            for (before, after) in was.iter().zip(xs(&s)) {
                assert!((after - (middle + (before - middle) * 0.25 / spacing)).abs() < 1e-9, "link {link}: {before} -> {after}");
            }
        }
    }
}

/// A set stored in a symbol keeps its density there while other sets are sprayed, so the set that Break
/// Link to Symbol makes packs from it. A copy of the symbol and the symbol of a placed file keep it too, and
/// so does the art of a stretched instance of a symbol with 9-slice guides.
#[test]
fn a_set_in_a_symbol_keeps_its_density() {
    let dir = vectorcraft_testkit::TempDir::new("symbol-set-density");
    let path = dir.join("set.vectorcraft").to_string_lossy().into_owned();
    for case in ["break", "duplicate", "place", "slices"] {
        let mut s = session();
        let row = |y: f64| (0..4).map(|i| json!([60.0 + 60.0 * f64::from(i), y])).collect::<Vec<_>>();
        let spray = |s: &mut Session, y: f64, density: u32| {
            s.select(|_, sel| sel.clear()).unwrap();
            let r = s.execute("symbol.spray", &json!({"name": "Dot", "points": row(y), "radius": 4, "density": density})).unwrap();
            r["id"].as_u64().unwrap()
        };
        let set = spray(&mut s, 60.0, 2);
        s.execute("symbol.new", &json!({"name": "Row", "ids": [set]})).unwrap();
        // Recording the density of another set drops the records of sets that are gone.
        spray(&mut s, 200.0, 5);
        let name = match case {
            "duplicate" => s.execute("symbol.duplicate", &json!({"name": "Row", "newName": "Copy"})).unwrap()["name"].clone(),
            "place" => {
                s.execute("document.save", &json!({"path": path})).unwrap();
                s = session();
                s.execute("file.place", &json!({"path": path, "link": false})).unwrap();
                json!("Row")
            }
            _ => json!("Row"),
        };
        let instance = s.execute("symbol.place", &json!({"name": name, "x": 200, "y": 150})).unwrap()["id"].clone();
        if case == "slices" {
            s.execute("symbol.options", &json!({"name": "Row", "nineSlice": true})).unwrap();
            s.edit("Stretch", |d, _| {
                if let Some(NodeKind::SymbolInstance { xf, .. }) = d.node_mut(NodeId(instance.as_u64().unwrap())).map(|n| &mut n.kind) {
                    *xf *= Affine::scale_non_uniform(2.0, 1.0);
                }
                Ok(())
            })
            .unwrap();
        }
        let made = s.execute("symbol.breakLink", &json!({"ids": [instance]})).unwrap();
        let set = NodeId(made["ids"][0].as_u64().unwrap());
        assert!(vectorcraft_engine::cmd::is_symbol_set(&node(&s, set)), "{case}");
        let ids = members(&s, set);
        assert_eq!(ids.len(), 4, "{case}");
        let xs = |s: &Session| ids.iter().map(|id| center(s, *id).x).collect::<Vec<_>>();
        let was = xs(&s);
        let middle = was.iter().sum::<f64>() / 4.0;
        s.execute("symbol.setDensity", &json!({"from": 5, "to": 9, "ids": [set.0]})).unwrap();
        for (before, after) in was.iter().zip(xs(&s)) {
            // Density 2 has spacing 0.95, and density 9 has 0.25.
            assert!((after - (middle + (before - middle) * 0.25 / 0.95)).abs() < 1e-9, "{case}: {before} -> {after}");
        }
    }
}

/// A symbol set that takes the place and the id of an instance keeps the density it was sprayed at in the
/// symbol: after Expand, after Break Link in the art of a dynamic symbol that is edited, and after Delete
/// Symbol in the art of another symbol.
#[test]
fn a_set_with_the_id_of_its_instance_keeps_its_density() {
    for case in ["expand", "edit", "delete"] {
        let mut s = session();
        let row: Vec<Value> = (0..4).map(|i| json!([60.0 + 60.0 * f64::from(i), 60.0])).collect();
        let r = s.execute("symbol.spray", &json!({"name": "Dot", "points": row, "radius": 4, "density": 2})).unwrap();
        s.execute("symbol.new", &json!({"name": "Row", "ids": [r["id"]]})).unwrap();
        let instance = s.execute("symbol.place", &json!({"name": "Row", "x": 200, "y": 150})).unwrap()["id"].clone();
        let mut set = NodeId(instance.as_u64().unwrap());
        if case == "expand" {
            s.execute("select.set", &json!({"ids": [instance]})).unwrap();
            s.execute("object.expand", &json!({"object": true, "fill": false, "stroke": false})).unwrap();
        } else {
            let holder = s.execute("symbol.new", &json!({"name": "Holder", "ids": [instance], "type": "dynamic"})).unwrap()["id"].clone();
            if case == "edit" {
                let layer = NodeId(s.execute("symbol.edit", &json!({"name": "Holder"})).unwrap()["layer"].as_u64().unwrap());
                let mut inner = None;
                node(&s, layer).walk(&mut |n| {
                    if matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "Row") {
                        inner = Some(n.id);
                    }
                });
                set = inner.unwrap();
                s.execute("symbol.breakLink", &json!({"ids": [set.0]})).unwrap();
            } else {
                s.execute("symbol.delete", &json!({"name": "Row", "expandInstances": true})).unwrap();
                let made = s.execute("symbol.breakLink", &json!({"ids": [holder]})).unwrap();
                set = NodeId(made["ids"][0].as_u64().unwrap());
            }
        }
        assert!(vectorcraft_engine::cmd::is_symbol_set(&node(&s, set)), "{case}");
        let ids = members(&s, set);
        assert_eq!(ids.len(), 4, "{case}");
        let xs = |s: &Session| ids.iter().map(|id| center(s, *id).x).collect::<Vec<_>>();
        let was = xs(&s);
        let middle = was.iter().sum::<f64>() / 4.0;
        s.execute("symbol.setDensity", &json!({"from": 5, "to": 9, "ids": [set.0]})).unwrap();
        for (before, after) in was.iter().zip(xs(&s)) {
            // Density 2 has spacing 0.95, and density 9 has 0.25.
            assert!((after - (middle + (before - middle) * 0.25 / 0.95)).abs() < 1e-9, "{case}: {before} -> {after}");
        }
    }
}

/// The marks and columns of a graph, which it draws again at each change, record no density for the copies
/// of a set in their design, or in the opacity mask of a total in it. The set and the one in the design keep
/// theirs.
#[test]
fn a_graph_drawn_with_a_set_adds_no_densities() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, OpacityMask, TextObject, swatches::walk_with_masks};
    for (ty, command, total) in [("line", "graph.marker", false), ("column", "graph.column", false), ("column", "graph.column", true)] {
        let mut s = session();
        let row: Vec<Value> = (0..4).map(|i| json!([60.0 + 60.0 * f64::from(i), 60.0])).collect();
        let r = s.execute("symbol.spray", &json!({"name": "Dot", "points": row, "radius": 4, "density": 2})).unwrap();
        s.execute("graph.design", &json!({"new": "Row", "ids": [r["id"]]})).unwrap();
        s.select(|_, sel| sel.clear()).unwrap();
        if total {
            // A square, and type with a total that the set masks.
            s.edit("Mask Total", |d, _| {
                let set = Arc::unwrap_or_clone(d.graph_designs[0].art.clone());
                let square = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0));
                let square = Node::path(d.alloc_id(), square, Appearance::default());
                let text = TextObject::point(Point::new(0.0, 20.0), "%31", Default::default());
                let mut text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
                text.extras_mut().mask = Some(Box::new(OpacityMask::new(set, true)));
                d.graph_designs[0].art = Arc::new(Node::group(d.alloc_id(), vec![Arc::new(square), Arc::new(text)]));
                Ok(())
            })
            .unwrap();
        }
        let densities = |s: &Session| s.doc().unwrap().doc.unknown[Document::SYMBOL_SET_DENSITY_KEY].clone();
        let was = densities(&s);
        assert_eq!(was.as_object().map(serde_json::Map::len), Some(2), "{ty}");

        let data = json!({"type": ty, "x": 20, "y": 100, "width": 300, "height": 150, "rows": [[3], [5], [2]]});
        let graph = NodeId(s.execute("graph.create", &data).unwrap()["id"].as_u64().unwrap());
        s.execute(command, &json!({"id": graph.0, "design": "Row"})).unwrap();
        s.execute("graph.setData", &json!({"id": graph.0, "rows": [[4], [1], [6]]})).unwrap();
        let mut copies = 0;
        walk_with_masks(&node(&s, graph), &mut |n| copies += usize::from(vectorcraft_engine::cmd::is_symbol_set(n)));
        assert!(copies >= 3, "{ty}, total {total}: {copies}");
        assert_eq!(densities(&s), was, "{ty}, total {total}");
    }
}

/// Sprays a set of four instances of Dot at density 2, whose spacing is 0.95, and selects nothing.
fn sparse_set(s: &mut Session) -> NodeId {
    let row: Vec<Value> = (0..4).map(|i| json!([60.0 + 60.0 * f64::from(i), 60.0])).collect();
    let r = s.execute("symbol.spray", &json!({"name": "Dot", "points": row, "radius": 4, "density": 2})).unwrap();
    s.select(|_, sel| sel.clear()).unwrap();
    NodeId(r["id"].as_u64().unwrap())
}

/// The symbol sets on the layers.
fn layer_sets(s: &Session) -> Vec<NodeId> {
    let mut found = vec![];
    for layer in &s.doc().unwrap().doc.layers {
        layer.walk(&mut |n| {
            if vectorcraft_engine::cmd::is_symbol_set(n) {
                found.push(n.id);
            }
        });
    }
    found
}

/// Gives `set`, which has the density [`sparse_set`] sprays at, density 9, whose spacing is 0.25.
fn assert_packs_from_density_2(s: &mut Session, set: NodeId, case: &str) {
    let ids = members(s, set);
    assert_eq!(ids.len(), 4, "{case}");
    let centers = |s: &Session| ids.iter().map(|id| center(s, *id)).collect::<Vec<_>>();
    let was = centers(s);
    let middle = Point::new(was.iter().map(|p| p.x).sum::<f64>() / 4.0, was.iter().map(|p| p.y).sum::<f64>() / 4.0);
    s.execute("symbol.setDensity", &json!({"from": 5, "to": 9, "ids": [set.0]})).unwrap();
    for (before, after) in was.iter().zip(centers(s)) {
        assert!(after.distance(middle + (*before - middle) * (0.25 / 0.95)) < 1e-6, "{case}: {before:?} -> {after:?}");
    }
}

/// The sets in the copies that an expanded Repeat becomes have the density of the set in it, also when the
/// Repeat is in another.
#[test]
fn the_sets_of_an_expanded_repeat_have_the_density_of_the_set_in_it() {
    let grid = ("object.repeat.grid", json!({"rows": 2, "cols": 2, "hSpacing": 10, "vSpacing": 10}));
    let radial = ("object.repeat.radial", json!({"instances": 3, "radius": 200}));
    let mirror = ("object.repeat.mirror", json!({"angle": 90, "offset": 10}));
    let cases = [
        ("grid", vec![grid.clone()], 4),
        ("radial", vec![radial], 3),
        ("mirror", vec![mirror.clone()], 2),
        ("a mirrored grid", vec![grid, mirror], 8),
    ];
    for (case, repeats, copies) in cases {
        let mut s = session();
        let mut art = sparse_set(&mut s);
        for (command, mut params) in repeats {
            params["ids"] = json!([art.0]);
            art = NodeId(s.execute(command, &params).unwrap()["id"].as_u64().unwrap());
        }
        s.execute("object.repeat.expand", &json!({"ids": [art.0]})).unwrap();
        // The copies of a Repeat can hold Repeats.
        let mut left = vec![];
        s.doc().unwrap().doc.walk(|n| left.extend(matches!(n.kind, NodeKind::Repeat(_)).then_some(n.id.0)));
        if !left.is_empty() {
            s.execute("object.repeat.expand", &json!({"ids": left})).unwrap();
        }
        s.select(|_, sel| sel.clear()).unwrap();
        let sets = layer_sets(&s);
        assert_eq!(sets.len(), copies, "{case}");
        for set in sets {
            assert_packs_from_density_2(&mut s, set, case);
        }
    }
}

/// The new symbol that Convert to Symbol Set makes of a Repeat in a Repeater has sets with the density of the
/// set in that Repeat.
#[test]
fn the_symbol_made_of_a_repeat_in_a_repeater_keeps_the_density_of_its_sets() {
    let mut s = session();
    let set = sparse_set(&mut s);
    let grid = json!({"ids": [set.0], "rows": 1, "cols": 2, "hSpacing": 10, "vSpacing": 10});
    let repeat = s.execute("object.repeat.grid", &grid).unwrap()["id"].clone();
    let around = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 1000, "height": 300})).unwrap()["id"].clone();
    s.execute("object.repeater.make", &json!({"ids": [repeat, around], "boundary": around, "clipped": false})).unwrap();
    let made = s.execute("object.repeater.toSymbolSet", &json!({})).unwrap();
    let [name] = made["symbols"].as_array().unwrap().as_slice() else { panic!("one new symbol: {made}") };
    let outer = layer_sets(&s);

    let placed = s.execute("symbol.place", &json!({"name": name, "x": 200, "y": 150})).unwrap()["id"].clone();
    s.execute("symbol.breakLink", &json!({"ids": [placed]})).unwrap();
    s.select(|_, sel| sel.clear()).unwrap();
    let sets: Vec<NodeId> = layer_sets(&s).into_iter().filter(|id| !outer.contains(id)).collect();
    assert_eq!(sets.len(), 2);
    for set in sets {
        assert_packs_from_density_2(&mut s, set, "a Repeat in a Repeater");
    }
}

/// The sets in the marks and columns of an ungrouped graph have the density of the set in their design.
#[test]
fn the_sets_of_an_ungrouped_graph_have_the_density_of_their_design() {
    for (ty, command) in [("line", "graph.marker"), ("column", "graph.column")] {
        let mut s = session();
        let set = sparse_set(&mut s);
        s.execute("graph.design", &json!({"new": "Row", "ids": [set.0]})).unwrap();
        let data = json!({"type": ty, "x": 20, "y": 100, "width": 300, "height": 150, "rows": [[3], [5], [2]]});
        let graph = NodeId(s.execute("graph.create", &data).unwrap()["id"].as_u64().unwrap());
        s.execute(command, &json!({"id": graph.0, "design": "Row"})).unwrap();
        s.select(|_, sel| sel.set([graph])).unwrap();
        s.execute("object.ungroup", &json!({})).unwrap();

        let drawn: Vec<NodeId> = layer_sets(&s).into_iter().filter(|id| *id != set).collect();
        assert!(drawn.len() >= 3, "{ty}: {drawn:?}");
        for id in drawn {
            assert_packs_from_density_2(&mut s, id, ty);
        }
    }
}

/// Makes the scatter brush Row of `set` and a rectangle around it, which gives the art of the brush a size.
fn row_brush(s: &mut Session, set: NodeId) {
    let back = s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 240, "height": 40})).unwrap()["id"].clone();
    s.execute("brush.new", &json!({"type": "scatter", "name": "Row", "ids": [back, set.0]})).unwrap();
}

/// Draws a line that brush Row has room for once.
fn line_with_row_brush(s: &mut Session) -> Value {
    let line = s.execute("shape.line", &json!({"x1": 50, "y1": 200, "x2": 350, "y2": 200})).unwrap()["id"].clone();
    s.execute("brush.apply", &json!({"name": "Row", "ids": [line]})).unwrap();
    line
}

/// A set in the art of a brush keeps the density of the set the brush was made of, whatever becomes of that
/// one, and the art placed or expanded from the brush has it.
#[test]
fn a_set_in_a_brush_keeps_its_density() {
    for (case, source) in [
        ("place", "changed"),
        ("place", "deleted"),
        ("expand", "changed"),
        ("expand", "deleted"),
        ("outline", "changed"),
        ("outline", "deleted"),
        ("outline scaled", "changed"),
        ("duplicate", "changed"),
        ("tile", "changed"),
    ] {
        let mut s = session();
        let set = sparse_set(&mut s);
        row_brush(&mut s, set);
        s.execute("brush.new", &json!({"type": "pattern", "name": "Tiled", "ids": [set.0]})).unwrap();
        if source == "deleted" {
            s.select(|_, sel| sel.set([set])).unwrap();
            s.execute("edit.clear", &json!({})).unwrap();
        } else {
            s.execute("symbol.setDensity", &json!({"from": 5, "to": 9, "ids": [set.0]})).unwrap();
        }
        // Recording the density of another set drops the records of sets that are gone.
        s.select(|_, sel| sel.clear()).unwrap();
        s.execute("symbol.spray", &json!({"name": "Dot", "points": [[60, 250], [200, 250]], "radius": 4, "density": 5})).unwrap();
        s.select(|_, sel| sel.clear()).unwrap();
        let had = layer_sets(&s);
        match case {
            "expand" => {
                let line = line_with_row_brush(&mut s);
                s.execute("object.expandBrush", &json!({"ids": [line]})).unwrap();
            }
            "outline" | "outline scaled" => {
                let line = line_with_row_brush(&mut s);
                if case == "outline scaled" {
                    // With Scale Strokes & Effects on, the outlined art gets new ids a second time.
                    let params = json!({"moveV": 30, "strokes": true});
                    s.execute("effect.apply", &json!({"ids": [line], "item": null, "effect": "distort.transform", "params": params})).unwrap();
                }
                s.select(|_, sel| sel.set([NodeId(line.as_u64().unwrap())])).unwrap();
                s.execute("object.path.outlineStroke", &json!({})).unwrap();
            }
            "duplicate" => {
                let copy = s.execute("brush.duplicate", &json!({"name": "Row"})).unwrap()["name"].clone();
                s.execute("brush.delete", &json!({"name": "Row"})).unwrap();
                s.execute("brush.placeArt", &json!({"name": copy})).unwrap();
            }
            _ => {
                s.execute("brush.placeArt", &json!({"name": if case == "tile" { "Tiled" } else { "Row" }})).unwrap();
            }
        }
        let made: Vec<NodeId> = layer_sets(&s).into_iter().filter(|id| !had.contains(id)).collect();
        assert_eq!(made.len(), 1, "{case} {source}");
        assert_packs_from_density_2(&mut s, made[0], &format!("{case} {source}"));
    }
}

/// Replace Brush Art that adds a copy of a pattern brush gives the sets in the tiles it leaves as they are ids
/// of their own, with the density they have in the brush.
#[test]
fn a_brush_copy_with_a_new_tile_has_sets_of_its_own() {
    let mut s = session();
    let set = sparse_set(&mut s);
    s.execute("object.pattern.make", &json!({"name": "Tile", "ids": [set.0], "edit": false})).unwrap();
    s.execute("brush.new", &json!({"type": "pattern", "name": "Tiled", "ids": [set.0]})).unwrap();
    s.execute("brush.options", &json!({"name": "Tiled", "params": {"start_tile": "Tile"}})).unwrap();
    let line = s.execute("shape.line", &json!({"x1": 50, "y1": 200, "x2": 350, "y2": 200})).unwrap()["id"].clone();
    s.execute("brush.apply", &json!({"name": "Tiled", "ids": [line]})).unwrap();
    let side = s.execute("shape.rectangle", &json!({"x": 40, "y": 100, "width": 60, "height": 20})).unwrap()["id"].clone();
    let copy = s.execute("brush.replaceArt", &json!({"name": "Tiled", "ids": [side], "applyToStrokes": false})).unwrap()["name"].clone();
    assert_ne!(copy, "Tiled");

    let d = &s.doc().unwrap().doc;
    let start_set = |name: &str| {
        let brush = vectorcraft_brush::find(d, name).unwrap();
        let vectorcraft_brush::BrushKind::Pattern(tiles) = &brush.kind else { panic!("{name} is no pattern brush") };
        let mut sets = vec![];
        tiles.start.as_ref().unwrap().walk(&mut |n| {
            if vectorcraft_engine::cmd::is_symbol_set(n) {
                sets.push(n.id);
            }
        });
        assert_eq!(sets.len(), 1, "{name}");
        sets[0]
    };
    let (own, copied) = (start_set("Tiled"), start_set(copy.as_str().unwrap()));
    assert_ne!(own, copied);
    let density = |id: NodeId| d.unknown[Document::SYMBOL_SET_DENSITY_KEY][id.0.to_string()].as_f64();
    assert_eq!([density(own), density(copied)], [Some(2.0), Some(2.0)]);
}

/// Choosing the pattern with a set that a brush already has as its tile changes nothing and adds no undo step.
#[test]
fn a_brush_given_the_tile_it_has_stays_as_it_is() {
    let mut s = session();
    let set = sparse_set(&mut s);
    row_brush(&mut s, set);
    s.execute("object.pattern.make", &json!({"name": "Tile", "ids": [set.0], "edit": false})).unwrap();
    s.execute("brush.new", &json!({"type": "pattern", "name": "Tiled", "ids": [set.0]})).unwrap();
    let choose = json!({"name": "Tiled", "params": {"side_tile": "Tile"}});
    s.execute("brush.options", &choose).unwrap();
    let densities = |s: &Session| s.doc().unwrap().doc.unknown[Document::SYMBOL_SET_DENSITY_KEY].clone();
    let (was, undo) = (densities(&s), undo_len(&s));
    s.execute("brush.options", &choose).unwrap();
    assert_eq!(undo_len(&s), undo);
    assert_eq!(densities(&s), was);
}

/// Brush Options stores art whose Transform effect has Random off with the values that the random one in the
/// brush draws with. The art that the brush was made of, whose set still has Random on, changes nothing.
#[test]
fn brush_options_store_random_off_with_the_same_values() {
    let mut s = session();
    let random = json!({"random": true, "moveH": 40, "rotate": 30});
    let square = s.execute("shape.rectangle", &json!({"x": 40, "y": 100, "width": 60, "height": 20})).unwrap()["id"].clone();
    let set = sparse_set(&mut s);
    for (name, id) in [("Square", square), ("Sprayed", json!(set.0))] {
        s.execute("effect.apply", &json!({"ids": [id], "item": null, "effect": "distort.transform", "params": random})).unwrap();
        s.execute("brush.new", &json!({"type": "art", "name": name, "ids": [id]})).unwrap();
    }
    let art_of = |s: &Session, name: &str| Node::clone(vectorcraft_brush::find(&s.doc().unwrap().doc, name).unwrap().art()[0]);
    let options = |s: &mut Session, name: &str, art: &Value| {
        s.execute("brush.options", &json!({"name": name, "params": {"art": art}})).unwrap();
    };

    let was = art_of(&s, "Square");
    let fixed = vectorcraft_doc::random_transform::settled_to_compare(&[was.clone().into()], &|_| false);
    assert_ne!(*fixed[0], was);
    let undo = undo_len(&s);
    options(&mut s, "Square", &serde_json::to_value(&*fixed[0]).unwrap());
    assert_eq!(undo_len(&s), undo + 1);
    assert_eq!(art_of(&s, "Square"), *fixed[0]);

    let was = art_of(&s, "Sprayed");
    let source = s.execute("brush.selectionArt", &json!({"ids": [set.0]})).unwrap()["art"].clone();
    let is_random = |art: &Value| art.to_string().contains(r#""random":true"#);
    assert_eq!((is_random(&source), is_random(&serde_json::to_value(&was).unwrap())), (true, false));
    options(&mut s, "Sprayed", &source);
    assert_eq!(undo_len(&s), undo + 1);
    assert_eq!(art_of(&s, "Sprayed"), was);
}

/// A brush given a pattern whose set has another density than the one in the tile it has takes the set of that
/// pattern, though both tiles look the same.
#[test]
fn a_brush_tile_takes_the_density_of_the_pattern_chosen_for_it() {
    let mut s = session();
    let set = NodeId(
        s.execute("symbol.spray", &json!({"name": "Dot", "points": [[100, 150]], "radius": 4, "density": 2})).unwrap()["id"].as_u64().unwrap(),
    );
    s.execute("object.pattern.make", &json!({"name": "Sparse", "ids": [set.0], "edit": false})).unwrap();
    // The one instance stays where it is.
    s.execute("symbol.setDensity", &json!({"from": 5, "to": 9, "ids": [set.0]})).unwrap();
    s.execute("object.pattern.make", &json!({"name": "Dense", "ids": [set.0], "edit": false})).unwrap();
    s.execute("brush.new", &json!({"type": "pattern", "name": "Tiled", "ids": [set.0]})).unwrap();
    for (tile, want) in [("Sparse", 2.0), ("Dense", 9.0)] {
        s.execute("brush.options", &json!({"name": "Tiled", "params": {"side_tile": tile}})).unwrap();
        let d = &s.doc().unwrap().doc;
        let brush = vectorcraft_brush::find(d, "Tiled").unwrap();
        let mut found = vec![];
        brush.art()[0].walk(&mut |n| {
            if vectorcraft_engine::cmd::is_symbol_set(n) {
                found.push(d.unknown[Document::SYMBOL_SET_DENSITY_KEY][n.id.0.to_string()].as_f64());
            }
        });
        assert_eq!(found, [Some(want)], "{tile}");
    }
}

/// A tile whose set has the id that the set of the tile before it gets takes no density from that one.
#[test]
fn a_tile_takes_no_density_from_the_tile_before_it() {
    let mut s = session();
    let set = sparse_set(&mut s);
    let bar = s.execute("shape.rectangle", &json!({"x": 40, "y": 200, "width": 40, "height": 10})).unwrap()["id"].clone();
    s.execute("brush.new", &json!({"type": "pattern", "name": "Tiled", "ids": [bar]})).unwrap();
    let side = s.execute("brush.selectionArt", &json!({"ids": [set.0]})).unwrap()["art"].clone();
    let next = s.doc().unwrap().doc.peek_next_id();
    let id = |id: u64| format!("\"id\":{id},");
    let text = side.to_string();
    let start = text.replace(&id(set.0), &id(next));
    assert_ne!(start, text, "the set has the id {next}");
    let start: Value = serde_json::from_str(&start).unwrap();
    s.execute("brush.options", &json!({"name": "Tiled", "params": {"side": side, "start": start}})).unwrap();
    let d = &s.doc().unwrap().doc;
    let brush = vectorcraft_brush::find(d, "Tiled").unwrap();
    let mut found = vec![];
    for art in brush.art() {
        art.walk(&mut |n| {
            if vectorcraft_engine::cmd::is_symbol_set(n) {
                found.push(d.unknown[Document::SYMBOL_SET_DENSITY_KEY].get(n.id.0.to_string()).and_then(Value::as_f64));
            }
        });
    }
    assert_eq!(found, [Some(2.0), None], "the side tile and the start tile");
}

/// Fills the rectangle `object` with pattern `name`.
fn fill_with_pattern(s: &mut Session, object: NodeId, name: &str) {
    s.edit("Fill", |d, _| {
        if let Some(n) = d.node_mut(object) {
            n.appearance.items =
                vec![vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(vectorcraft_doc::pattern::pattern_paint(name)))];
        }
        Ok(())
    })
    .unwrap();
}

/// A symbol, pattern or brush with the art of the pasted one, but a set of another density, is not used for it.
/// The pasted one comes in beside it, once.
#[test]
fn a_definition_whose_set_has_another_density_is_not_used_for_a_pasted_one() {
    for case in ["symbol", "pattern", "brush"] {
        let mut s = session();
        let set = sparse_set(&mut s);
        let object = match case {
            "symbol" => {
                s.execute("symbol.new", &json!({"name": "Row", "ids": [set.0]})).unwrap();
                s.execute("symbol.place", &json!({"name": "Row", "x": 200, "y": 150})).unwrap()["id"].clone()
            }
            "pattern" => {
                s.execute("object.pattern.make", &json!({"name": "Row", "ids": [set.0], "edit": false})).unwrap();
                let object = s.execute("shape.rectangle", &json!({"x": 40, "y": 100, "width": 200, "height": 100})).unwrap()["id"].clone();
                fill_with_pattern(&mut s, NodeId(object.as_u64().unwrap()), "Row");
                object
            }
            _ => {
                row_brush(&mut s, set);
                line_with_row_brush(&mut s)
            }
        };
        s.select(|_, sel| sel.set([NodeId(object.as_u64().unwrap())])).unwrap();
        s.execute("edit.copy", &json!({})).unwrap();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let paste = |s: &mut Session| {
            s.execute("edit.paste", &json!({})).unwrap();
            let d = &s.doc().unwrap().doc;
            let names = d.symbols.iter().map(|x| x.name.clone()).chain(d.patterns.iter().map(|x| x.name.clone()));
            names.chain(vectorcraft_brush::library(d).into_iter().map(|x| x.name)).filter(|name| name.starts_with("Row")).collect::<Vec<_>>()
        };
        assert_eq!([paste(&mut s), paste(&mut s)], [["Row"], ["Row"]], "{case}");
        s.edit("Change the Densities", |d, _| {
            if let Some(Value::Object(record)) = d.unknown.get_mut(Document::SYMBOL_SET_DENSITY_KEY) {
                record.values_mut().for_each(|density| *density = json!(9.0));
            }
            Ok(())
        })
        .unwrap();
        assert_eq!([paste(&mut s), paste(&mut s)], [["Row", "Row 2"], ["Row", "Row 2"]], "{case}");
    }
}

/// The set of a pasted symbol still has its density when another pasted symbol has its id, and the set gets a
/// new one as the document is opened again.
#[test]
fn the_set_of_a_pasted_symbol_keeps_its_density_when_the_document_is_opened_again() {
    let mut s = session();
    let set = sparse_set(&mut s);
    s.execute("symbol.new", &json!({"name": "Row", "ids": [set.0]})).unwrap();
    let square = s.execute("shape.rectangle", &json!({"x": 40, "y": 100, "width": 20, "height": 20})).unwrap()["id"].clone();
    s.execute("symbol.new", &json!({"name": "Plain", "ids": [square]})).unwrap();
    let placed = ["Row", "Plain"].map(|name| {
        let id = s.execute("symbol.place", &json!({"name": name, "x": 200, "y": 150})).unwrap()["id"].as_u64().unwrap();
        NodeId(id)
    });
    // Plain comes first and has the id after those in Row.
    s.edit("Order the Symbols", |d, _| {
        d.symbols.sort_by_key(|symbol| symbol.name != "Plain");
        let mut highest = 0;
        d.symbols.iter().find(|symbol| symbol.name == "Row").unwrap().art.walk(&mut |n| highest = highest.max(n.id.0));
        std::sync::Arc::make_mut(&mut d.symbols[0].art).id = NodeId(highest + 1);
        Ok(())
    })
    .unwrap();
    s.select(|_, sel| sel.set(placed)).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();

    let mut d = Document::clone(&s.doc().unwrap().doc);
    d.fix_next_id();
    let mut sets = vec![];
    d.symbols.iter().find(|symbol| symbol.name == "Row").unwrap().art.walk(&mut |n| {
        if vectorcraft_engine::cmd::is_symbol_set(n) {
            sets.push(d.unknown[Document::SYMBOL_SET_DENSITY_KEY][n.id.0.to_string()].as_f64());
        }
    });
    assert_eq!(sets, [Some(2.0)]);
}

/// The set in a pattern that comes with a pasted object has the density it had where it was copied, and an id
/// of its own.
#[test]
fn the_set_of_a_pasted_pattern_keeps_its_density() {
    let mut s = session();
    let set = sparse_set(&mut s);
    s.execute("object.pattern.make", &json!({"name": "Tile", "ids": [set.0], "edit": false})).unwrap();
    let object = s.execute("shape.rectangle", &json!({"x": 40, "y": 100, "width": 200, "height": 100})).unwrap()["id"].as_u64().unwrap();
    fill_with_pattern(&mut s, NodeId(object), "Tile");
    s.select(|_, sel| sel.set([NodeId(object)])).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();

    let d = &s.doc().unwrap().doc;
    let mut sets = vec![];
    for art in &d.pattern("Tile").unwrap().art {
        art.walk(&mut |n| {
            if vectorcraft_engine::cmd::is_symbol_set(n) {
                sets.push(n.id);
            }
        });
    }
    assert_eq!(sets.len(), 1);
    assert!(d.node(sets[0]).is_none());
    assert_eq!(d.unknown[Document::SYMBOL_SET_DENSITY_KEY][sets[0].0.to_string()].as_f64(), Some(2.0));
}

/// Pasting again uses the symbol or brush that the first paste brought, also when Random is on in a Transform
/// effect of a symbol set in it.
#[test]
fn pasting_again_uses_the_definition_with_a_random_set() {
    for case in ["symbol", "brush"] {
        let mut s = session();
        let set = sparse_set(&mut s);
        let params = json!({"moveH": 40, "random": true});
        s.execute("effect.apply", &json!({"ids": [set.0], "item": null, "effect": "distort.transform", "params": params})).unwrap();
        let object = if case == "symbol" {
            s.execute("symbol.new", &json!({"name": "Row", "ids": [set.0]})).unwrap();
            s.execute("symbol.place", &json!({"name": "Row", "x": 200, "y": 150})).unwrap()["id"].clone()
        } else {
            row_brush(&mut s, set);
            line_with_row_brush(&mut s)
        };
        s.select(|_, sel| sel.set([NodeId(object.as_u64().unwrap())])).unwrap();
        s.execute("edit.copy", &json!({})).unwrap();
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let held = |s: &Session| {
            let d = &s.doc().unwrap().doc;
            (d.symbols.len(), vectorcraft_brush::library(d).len())
        };
        s.execute("edit.paste", &json!({})).unwrap();
        let first = held(&s);
        s.execute("edit.paste", &json!({})).unwrap();
        assert_eq!(held(&s), first, "{case}");
    }
}

/// A set in a brush that comes with a placed file has the density the file records for it.
#[test]
fn a_set_in_the_brush_of_a_placed_file_keeps_its_density() {
    let dir = vectorcraft_testkit::TempDir::new("placed-brush-density");
    let path = dir.join("brush.vectorcraft").to_string_lossy().into_owned();
    let mut source = session();
    let set = sparse_set(&mut source);
    row_brush(&mut source, set);
    line_with_row_brush(&mut source);
    source.execute("document.save", &json!({"path": path})).unwrap();

    let mut s = session();
    s.execute("file.place", &json!({"path": path, "link": false})).unwrap();
    let had = layer_sets(&s);
    s.execute("brush.placeArt", &json!({"name": "Row"})).unwrap();
    let made: Vec<NodeId> = layer_sets(&s).into_iter().filter(|id| !had.contains(id)).collect();
    assert_eq!(made.len(), 1);
    assert_packs_from_density_2(&mut s, made[0], "placed file");
}

/// The sets in the symbols, graph designs and brushes that come with pasted objects have the densities they had
/// where they were copied. A set of the document that has the id of the copied one keeps its own density.
#[test]
fn the_sets_of_pasted_definitions_keep_their_densities() {
    for (case, through_the_system) in [("symbol", false), ("symbol", true), ("graph", false), ("graph", true), ("brush", false), ("brush", true)] {
        let what = format!("{case} {through_the_system}");
        let mut s = session();
        let set = sparse_set(&mut s);
        let object = match case {
            "symbol" => {
                s.execute("symbol.new", &json!({"name": "Row", "ids": [set.0]})).unwrap();
                s.execute("symbol.place", &json!({"name": "Row", "x": 200, "y": 150})).unwrap()["id"].clone()
            }
            "graph" => {
                s.execute("graph.design", &json!({"new": "Row", "ids": [set.0]})).unwrap();
                let data = json!({"type": "column", "x": 20, "y": 100, "width": 300, "height": 150, "rows": [[3], [5], [2]]});
                let graph = s.execute("graph.create", &data).unwrap()["id"].clone();
                s.execute("graph.column", &json!({"id": graph, "design": "Row"})).unwrap();
                graph
            }
            _ => {
                row_brush(&mut s, set);
                line_with_row_brush(&mut s)
            }
        };
        let recorded = s.doc().unwrap().doc.unknown[Document::SYMBOL_SET_DENSITY_KEY].clone();
        s.select(|_, sel| sel.set([NodeId(object.as_u64().unwrap())])).unwrap();
        s.execute("edit.copy", &json!({})).unwrap();
        if through_the_system {
            s.clipboard = Clipboard::from_private(&s.clipboard.to_private()).unwrap();
        }
        s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();

        // The other document has a set of its own under each id that the first one records a density for.
        let taken: Vec<u64> = recorded.as_object().unwrap().keys().map(|id| id.parse().unwrap()).collect();
        s.edit("Take the Ids", |d, _| {
            let layer = d.layers[0].id;
            let mut record = serde_json::Map::new();
            for id in &taken {
                let mut own = Node::group(NodeId(*id), vec![]);
                own.name = Some("Symbol Set".into());
                d.insert(Some(layer), usize::MAX, own)?;
                d.raise_next_id(id + 1);
                record.insert(id.to_string(), json!(8.0));
            }
            d.unknown.insert(Document::SYMBOL_SET_DENSITY_KEY.into(), record.into());
            Ok(())
        })
        .unwrap();
        s.execute("edit.paste", &json!({})).unwrap();
        let pasted = s.doc().unwrap().selection.objects.clone();
        let command = match case {
            "symbol" => "symbol.breakLink",
            "graph" => "object.ungroup",
            _ => "object.expandBrush",
        };
        s.execute(command, &json!({"ids": pasted.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();

        let made: Vec<NodeId> = layer_sets(&s).into_iter().filter(|id| !taken.contains(&id.0)).collect();
        assert!(!made.is_empty(), "{what}");
        for id in made {
            assert_packs_from_density_2(&mut s, id, &what);
        }
        let record = &s.doc().unwrap().doc.unknown[Document::SYMBOL_SET_DENSITY_KEY];
        for id in &taken {
            assert_eq!(record.get(id.to_string()), Some(&json!(8.0)), "{what}");
        }
    }
}

/// A set of one instance takes the new density without moving, as one undo step, so a later change
/// packs it from that density; setting the density it already has adds no undo step.
#[test]
fn set_density_gives_a_set_of_one_instance_the_new_density() {
    let mut s = session();
    let set = NodeId(s.execute("symbol.spray", &json!({"name": "Dot", "points": [[100, 150]], "radius": 4})).unwrap()["id"].as_u64().unwrap());
    let steps = undo_len(&s);
    assert_eq!(s.execute("symbol.setDensity", &json!({"from": 5, "to": 9, "ids": [set.0]})).unwrap(), json!({"ids": [set.0], "count": 0}));
    assert_eq!(undo_len(&s), steps + 1);
    assert_eq!(s.execute("symbol.setDensity", &json!({"from": 5, "to": 9, "ids": [set.0]})).unwrap(), json!({"ids": [], "count": 0}));
    assert_eq!(undo_len(&s), steps + 1);
    // A second instance, then from the set's 9 to 5: 0.65 / 0.25 of each distance from the middle.
    s.select(|_, sel| sel.set([set])).unwrap();
    s.execute("symbol.spray", &json!({"name": "Dot", "points": [[200, 150]], "radius": 4, "density": 9})).unwrap();
    let ids = members(&s, set);
    assert_eq!(ids.len(), 2);
    let was: Vec<Point> = ids.iter().map(|id| center(&s, *id)).collect();
    let middle = Point::new((was[0].x + was[1].x) / 2.0, (was[0].y + was[1].y) / 2.0);
    s.execute("symbol.setDensity", &json!({"from": 5, "to": 5, "ids": [set.0]})).unwrap();
    for (id, before) in ids.iter().zip(&was) {
        let want = middle + (*before - middle) * (0.65 / 0.25);
        assert!(center(&s, *id).distance(want) < 1e-9, "{before:?} -> {:?}", center(&s, *id));
    }
}

/// A locked instance of the set stays where it is, and the others move.
#[test]
fn set_density_leaves_a_locked_instance_in_place() {
    let mut s = session();
    let row: Vec<Value> = (0..3).map(|i| json!([100.0 + 80.0 * f64::from(i), 150.0])).collect();
    let set = NodeId(s.execute("symbol.spray", &json!({"name": "Dot", "points": row, "radius": 4})).unwrap()["id"].as_u64().unwrap());
    let ids = members(&s, set);
    s.edit("Lock", |d, _| {
        if let Some(n) = d.node_mut(ids[0]) {
            n.locked = true;
        }
        Ok(())
    })
    .unwrap();
    let was: Vec<Point> = ids.iter().map(|id| center(&s, *id)).collect();
    let r = s.execute("symbol.setDensity", &json!({"from": 5, "to": 9, "ids": [set.0]})).unwrap();
    assert!(r["count"].as_u64().is_some_and(|n| (1..=2).contains(&n)), "{r}");
    assert_eq!(center(&s, ids[0]), was[0]);
    assert!(center(&s, ids[2]).distance(was[2]) > 1.0);
}

/// `symbol.setDensity` refuses a density left out, not a number or outside 1..10, an id naming no
/// object, and objects with no symbol set among them.
#[test]
fn set_density_refuses_bad_densities_and_objects_without_a_set() {
    let mut s = session();
    let set =
        NodeId(s.execute("symbol.spray", &json!({"name": "Dot", "points": [[100, 150], [200, 150]], "radius": 4})).unwrap()["id"].as_u64().unwrap());
    for (p, want) in [
        (json!({"to": 5}), "missing `from`".to_string()),
        (json!({"from": 5}), "missing `to`".to_string()),
        (json!({"from": "5", "to": 6}), "`from` must be a number from 1 to 10, not \"5\"".to_string()),
        (json!({"from": 5, "to": 11}), "`to` must be a number from 1 to 10, not 11".to_string()),
        (json!({"from": 0, "to": 5}), "`from` must be a number from 1 to 10, not 0".to_string()),
        (json!({"from": null, "to": 5}), "`from` must be a number from 1 to 10, not null".to_string()),
    ] {
        refused(&mut s, "symbol.setDensity", p, &want);
    }
    let before = state(&s);
    assert!(s.execute("symbol.setDensity", &json!({"from": 5, "to": 9, "ids": [987_654]})).is_err());
    assert!(s.execute("symbol.setDensity", &json!({"from": 5, "to": 9, "ids": "all"})).is_err());
    // An instance is not a set, and neither is nothing selected.
    let member = members(&s, set)[0];
    assert!(s.execute("symbol.setDensity", &json!({"from": 5, "to": 9, "ids": [member.0]})).is_err());
    s.select(|_, sel| sel.clear()).unwrap();
    let r = s.execute("symbol.setDensity", &json!({"from": 5, "to": 9}));
    assert!(matches!(&r, Err(EngineError::Other(msg)) if msg == "no symbol set selected"), "{r:?}");
    assert!(state(&s) == before);
}

/// The Symbol Styler applies the style gradually, by the brush's strength at the instance: the pen
/// pressure with Use Pressure Pen, else the intensity, less toward the brush's edge. Random gives
/// each instance a share of that amount.
#[test]
fn the_styler_applies_the_style_by_the_brushs_strength() {
    let styled = |extra: Value, x: f64| {
        let mut s = session();
        let a = dot(&mut s, 100.0, 150.0);
        let id = s.execute("shape.rectangle", &json!({"x": 300, "y": 250, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
        s.execute("graphicStyle.new", &json!({"name": "Blue", "id": id})).unwrap();
        s.select(|_, sel| sel.clear()).unwrap();
        let mut p = json!({"tool": "style", "points": [[x, 150]], "radius": 10, "style": "Blue"});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        adjust(&mut s, p);
        node(&s, a).appearance.fill().map_or(0.0, |f| f.opacity)
    };
    let near = |a: f32, b: f32| (a - b).abs() < 1e-6;
    assert!(near(styled(json!({"intensity": 10}), 100.0), 1.0), "full strength at the center");
    assert!(near(styled(json!({"intensity": 5}), 100.0), 0.5));
    assert!(near(styled(json!({"intensity": 10}), 105.0), 0.5), "half way to the edge");
    assert!(near(styled(json!({"usePressure": true, "points": [[100, 150, 0.25]]}), 100.0), 0.25));
    assert!(near(styled(json!({"usePressure": true, "points": [[100, 150, 1.0]]}), 100.0), 1.0));
    assert_eq!(styled(json!({"usePressure": true, "points": [[100, 150, 0.0]]}), 100.0), 0.0, "no pressure, no style");
    // Random: instances the same distance from the point take different amounts, each from none to
    // the User Defined amount there (0.25: pressure 0.5, half way to the brush's edge).
    let mut s = session();
    let ring: Vec<NodeId> = (0..6)
        .map(|i| {
            let a = f64::from(i) * std::f64::consts::TAU / 6.0;
            dot(&mut s, 100.0 + 5.0 * a.cos(), 150.0 + 5.0 * a.sin())
        })
        .collect();
    let id = s.execute("shape.rectangle", &json!({"x": 300, "y": 250, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    s.execute("graphicStyle.new", &json!({"name": "Blue", "id": id})).unwrap();
    s.select(|_, sel| sel.clear()).unwrap();
    adjust(&mut s, json!({"tool": "style", "points": [[100, 150, 0.5]], "radius": 10, "usePressure": true, "method": "random", "style": "Blue"}));
    let amounts: Vec<f32> = ring.iter().map(|a| node(&s, *a).appearance.fill().map_or(0.0, |f| f.opacity)).collect();
    assert!(amounts.iter().all(|a| *a <= 0.25 + 1e-6), "{amounts:?}");
    assert!(amounts.iter().any(|a| *a > 0.0), "{amounts:?}");
    assert!(amounts.iter().any(|a| (a - amounts[0]).abs() > 1e-6), "{amounts:?}");
}

/// The paint and opacity of instance `id`'s fills, bottom to top.
fn fills(s: &Session, id: NodeId) -> Vec<(vectorcraft_color::Paint, f32)> {
    node(s, id)
        .appearance
        .items
        .iter()
        .filter_map(|i| if let vectorcraft_doc::AppearanceItem::Fill(f) = i { Some((f.paint.clone(), f.opacity)) } else { None })
        .collect()
}

/// An instance of Dot at (100, 150) with a full red stain.
fn stained_dot(s: &mut Session) -> NodeId {
    let a = dot(s, 100.0, 150.0);
    for _ in 0..8 {
        adjust(s, json!({"tool": "stain", "points": [[100, 150]], "radius": 10, "intensity": 10, "color": "#ff0000"}));
    }
    assert!(fills(s, a).first().is_some_and(|(_, o)| *o > 0.99), "{:?}", fills(s, a));
    a
}

/// With no style chosen, or one the document does not have, the Symbol Styler applies nothing: the
/// stroke is an error, and the instance keeps its stain with no undo step added.
#[test]
fn the_styler_without_a_chosen_style_leaves_the_fill() {
    let mut s = session();
    stained_dot(&mut s);
    let base = json!({"tool": "style", "points": [[100, 150]], "radius": 10, "intensity": 10});
    refused(&mut s, "symbol.adjust", base.clone(), "no graphic style chosen: select one in the Graphic Styles panel");
    let mut alt = base.clone();
    alt["alt"] = json!(true);
    refused(&mut s, "symbol.adjust", alt, "no graphic style chosen: select one in the Graphic Styles panel");
    let mut missing = base.clone();
    missing["style"] = json!("No Such Style");
    refused(&mut s, "symbol.adjust", missing, "unknown graphic style `No Such Style`");
    let mut wrong = base;
    wrong["style"] = json!(3);
    refused(&mut s, "symbol.adjust", wrong, "`style` must be a graphic style's name, not 3");
}

/// A style without a fill (the stroke-only "Black Outline") has nothing an instance draws, so the
/// Styler refuses it, with or without Alt or Shift, and the stain stays. Average, which moves the
/// amounts the instances already have, takes it.
#[test]
fn the_styler_refuses_a_style_without_a_fill() {
    let mut s = session();
    let a = stained_dot(&mut s);
    let stain = fills(&s, a);
    for extra in [json!({}), json!({"alt": true}), json!({"shift": true}), json!({"method": "random"})] {
        let mut p = json!({"tool": "style", "points": [[100, 150]], "radius": 10, "intensity": 10, "style": "Black Outline"});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        refused(&mut s, "symbol.adjust", p, "graphic style `Black Outline` has no fill to apply");
    }
    assert_eq!(fills(&s, a), stain);
    // Average with that style, or with none, moves the stained instance's amount toward the mean
    // of it and an unstained one beside it, keeping its paint; an unknown name is still refused.
    let b = dot(&mut s, 110.0, 150.0);
    let average = |style: Value| json!({"tool": "style", "points": [[105, 150]], "radius": 40, "intensity": 10, "method": "average", "style": style});
    refused(&mut s, "symbol.adjust", average(json!("No Such Style")), "unknown graphic style `No Such Style`");
    for style in [json!("Black Outline"), Value::Null] {
        let mut t = session();
        let a = stained_dot(&mut t);
        dot(&mut t, 110.0, 150.0);
        assert!(adjust(&mut t, average(style.clone()))["count"].as_u64().unwrap() >= 1, "{style}");
        let f = fills(&t, a);
        assert_eq!(f.len(), 1, "{style}: {f:?}");
        assert_eq!(f[0].0, stain[0].0, "{style}: the stain's paint stays");
        assert!(f[0].1 < 1.0 && f[0].1 > 0.0, "{style}: toward the mean: {f:?}");
    }
    assert!(fills(&s, b).is_empty());
}

/// With no fill on any instance under the brush and no style, Average with the Styler has no
/// paint to apply and leaves every instance as it is.
#[test]
fn average_with_the_styler_and_no_paint_changes_nothing() {
    let mut s = session();
    dot(&mut s, 100.0, 150.0);
    dot(&mut s, 110.0, 150.0);
    let before = state(&s);
    let r = adjust(&mut s, json!({"tool": "style", "points": [[105, 150]], "radius": 40, "intensity": 10, "method": "average"}));
    assert_eq!(r["count"], 0);
    assert!(state(&s) == before);
}

/// Style: User Defined with no style chosen gives a sprayed instance no style, even when the
/// document's first style after the default one has a fill: the User Defined stain stays.
#[test]
fn the_sprayer_without_a_chosen_style_keeps_the_stain() {
    let mut s = session();
    s.execute("graphicStyle.delete", &json!({"name": "Black Outline"})).unwrap();
    assert!(!s.doc().unwrap().doc.graphic_styles[1].appearance.fill_paint().is_none(), "a style with a fill follows the default one");
    let p = json!({"name": "Dot", "points": [[200, 150]], "radius": 4, "attributes": {"stain": "userDefined", "style": "userDefined"}, "color": "#0000ff"});
    let set = NodeId(s.execute("symbol.spray", &p).unwrap()["id"].as_u64().unwrap());
    let f = fills(&s, members(&s, set)[0]);
    assert_eq!(f.len(), 1, "{f:?}");
    let rgb = f[0].0.color().map(|c| c.to_rgb());
    assert!(rgb.is_some_and(|[r, g, b]| r < 0.01 && g < 0.01 && b > 0.99), "the blue stain, not the style's fill: {f:?}");
}

/// Alt with the Symbol Styler and Method Random takes off each instance's own share of the style:
/// from none to the User Defined amount, different from one instance to the next.
#[test]
fn random_alt_with_the_styler_reduces_each_instance_by_its_share() {
    let mut s = session();
    let ring: Vec<NodeId> = (0..6)
        .map(|i| {
            let a = f64::from(i) * std::f64::consts::TAU / 6.0;
            dot(&mut s, 100.0 + 5.0 * a.cos(), 150.0 + 5.0 * a.sin())
        })
        .collect();
    let sunshine = s.doc().unwrap().doc.graphic_styles.iter().find(|g| g.name == "Sunshine").unwrap().appearance.fill_paint();
    adjust(&mut s, json!({"tool": "style", "points": [[100, 150]], "radius": 1000, "intensity": 10, "style": "Sunshine"}));
    adjust(&mut s, json!({"tool": "style", "points": [[100, 150]], "radius": 1000, "intensity": 10, "style": "Sunshine"}));
    adjust(
        &mut s,
        json!({"tool": "style", "points": [[100, 150]], "radius": 10, "intensity": 10, "style": "Sunshine", "alt": true, "method": "random"}),
    );
    // Each instance is 5 pt from the point with a 10 pt brush: the User Defined amount is 0.5.
    let amounts: Vec<f32> = ring
        .iter()
        .map(|a| {
            let f = fills(&s, *a);
            assert_eq!(f.len(), 1, "{f:?}");
            assert_eq!(f[0].0, sunshine);
            f[0].1
        })
        .collect();
    assert!(amounts.iter().all(|a| *a >= 0.5 - 1e-6 && *a <= 1.0 + 1e-6), "{amounts:?}");
    assert!(amounts.iter().any(|a| (a - amounts[0]).abs() > 1e-6), "{amounts:?}");
}

/// Alt with the Symbol Styler leaves a stained instance that has no style as it is.
#[test]
fn alt_with_the_styler_keeps_a_stain() {
    let mut s = session();
    let a = stained_dot(&mut s);
    let before = state(&s);
    for method in ["userDefined", "random"] {
        let r = adjust(
            &mut s,
            json!({"tool": "style", "points": [[100, 150]], "radius": 10, "intensity": 10, "style": "Sunshine", "alt": true, "method": method}),
        );
        assert_eq!(r["count"], 0, "{method}");
        assert!(state(&s) == before, "{method} changed the stain or the history: {:?}", fills(&s, a));
    }
}

/// Alt with the Symbol Styler reduces the style by the brush's strength and removes its fill only
/// at 0.
#[test]
fn alt_with_the_styler_reduces_the_style_gradually() {
    let mut s = session();
    let a = dot(&mut s, 100.0, 150.0);
    let sunshine = s.doc().unwrap().doc.graphic_styles.iter().find(|g| g.name == "Sunshine").unwrap().appearance.fill_paint();
    let p = |alt: bool, intensity: u32| json!({"tool": "style", "points": [[100, 150]], "radius": 10, "intensity": intensity, "style": "Sunshine", "alt": alt});
    adjust(&mut s, p(false, 10));
    assert_eq!(fills(&s, a), vec![(sunshine.clone(), 1.0)]);
    // Half strength with Alt: half of the style is left.
    assert_eq!(adjust(&mut s, p(true, 5))["count"], 1);
    assert_eq!(fills(&s, a), vec![(sunshine, 0.5)]);
    // Full strength with Alt takes the rest off.
    adjust(&mut s, p(true, 10));
    assert!(fills(&s, a).is_empty(), "{:?}", fills(&s, a));
    // Nothing left to take off: no change and no undo step.
    let before = state(&s);
    assert_eq!(adjust(&mut s, p(true, 10))["count"], 0);
    assert!(state(&s) == before);
}

/// Gives instance `id` the fills `layers`, bottom to top, in place of its own.
fn set_fills(s: &mut Session, id: NodeId, layers: Vec<vectorcraft_doc::FillLayer>) {
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(id).unwrap().appearance.items = layers.into_iter().map(vectorcraft_doc::AppearanceItem::Fill).collect();
}

/// A stroke that changes the amount of the instance's top fill leaves the fills under it as they
/// are, and Alt takes off only that fill at 0.
#[test]
fn the_styler_keeps_the_fills_under_the_style() {
    let mut s = session();
    let a = stained_dot(&mut s);
    let red = fills(&s, a)[0].0.clone();
    let sunshine = s.doc().unwrap().doc.graphic_styles.iter().find(|g| g.name == "Sunshine").unwrap().appearance.fill_paint();
    let layer = |paint: &vectorcraft_color::Paint| vectorcraft_doc::FillLayer::new(paint.clone());
    set_fills(&mut s, a, vec![layer(&red), layer(&sunshine)]);
    let stain = vec![(red.clone(), 1.0)];
    let p = |alt: bool| json!({"tool": "style", "points": [[100, 150]], "radius": 10, "intensity": 5, "style": "Sunshine", "alt": alt});
    let with = |amount: f32| [stain.clone(), vec![(sunshine.clone(), amount)]].concat();
    adjust(&mut s, p(true));
    assert_eq!(fills(&s, a), with(0.5));
    adjust(&mut s, p(false));
    assert_eq!(fills(&s, a), with(1.0));
    adjust(&mut s, p(true));
    adjust(&mut s, p(true));
    assert_eq!(fills(&s, a), stain);
    // The samples of one Alt stroke after the one that takes the top fill off leave the fills under
    // it, whether they have the same paint or another.
    for (tool, top, under) in [("style", &sunshine, &sunshine), ("stain", &red, &sunshine)] {
        set_fills(&mut s, a, vec![layer(under), layer(top)]);
        let points = [[100, 150]; 20];
        adjust(&mut s, json!({"tool": tool, "points": points, "radius": 10, "intensity": 10, "style": "Sunshine", "color": "#ff0000", "alt": true}));
        assert_eq!(fills(&s, a), [(under.clone(), 1.0)], "{tool}");
    }
}

/// A hidden fill with the style's paint shows nothing: Alt leaves it, and a stroke puts a visible
/// fill in its place.
#[test]
fn the_styler_replaces_a_hidden_fill_with_the_styles_paint() {
    let mut s = session();
    let a = dot(&mut s, 100.0, 150.0);
    let sunshine = s.doc().unwrap().doc.graphic_styles.iter().find(|g| g.name == "Sunshine").unwrap().appearance.fill_paint();
    let mut hidden = vectorcraft_doc::FillLayer::new(sunshine.clone());
    hidden.visible = false;
    set_fills(&mut s, a, vec![hidden]);
    let p = |alt: bool| json!({"tool": "style", "points": [[100, 150]], "radius": 10, "intensity": 5, "style": "Sunshine", "alt": alt});
    let before = state(&s);
    assert_eq!(adjust(&mut s, p(true))["count"], 0);
    assert!(state(&s) == before);
    adjust(&mut s, p(false));
    assert_eq!(fills(&s, a), [(sunshine, 0.5)]);
    assert!(node(&s, a).appearance.fill().unwrap().visible);
}

/// A sprayed instance's Average stain is the stain of the nearest instance whose stain shows: one
/// at no opacity is passed over and counts as no stain in the mean amount.
#[test]
fn average_spray_passes_over_a_stain_at_no_opacity() {
    use vectorcraft_color::{Color, Paint};
    let mut s = session();
    let set =
        NodeId(s.execute("symbol.spray", &json!({"name": "Dot", "points": [[100, 150], [130, 150]], "radius": 4})).unwrap()["id"].as_u64().unwrap());
    let ids = members(&s, set);
    assert_eq!(ids.len(), 2);
    s.edit("Stains", |d, _| {
        for (id, color, amount) in [(ids[0], Color::rgb(1.0, 0.0, 0.0), 0.0), (ids[1], Color::rgb(0.0, 0.0, 1.0), 1.0)] {
            let n = d.node_mut(id).unwrap();
            n.appearance.items.retain(|i| !matches!(i, vectorcraft_doc::AppearanceItem::Fill(_)));
            let mut f = vectorcraft_doc::FillLayer::new(Paint::solid(color));
            f.opacity = amount;
            n.appearance.items.insert(0, vectorcraft_doc::AppearanceItem::Fill(f));
        }
        Ok(())
    })
    .unwrap();
    s.execute("symbol.spray", &json!({"name": "Dot", "points": [[100, 150]], "radius": 40})).unwrap();
    let new: Vec<NodeId> = members(&s, set).into_iter().filter(|id| !ids.contains(id)).collect();
    assert_eq!(new.len(), 1);
    let f = node(&s, new[0]).appearance.fill().cloned().unwrap();
    assert_eq!(f.paint, Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    assert!((f.opacity - 0.5).abs() < 1e-6, "{}", f.opacity);
}

/// The Symbol Shifter moves an instance whose transform flattens it (it has no size), as it moves
/// any other, and counts it.
#[test]
fn the_shifter_moves_an_instance_without_a_size() {
    let mut s = session();
    let a = dot(&mut s, 200.0, 150.0);
    s.edit("Flatten", |d, _| {
        if let Some(NodeKind::SymbolInstance { xf, .. }) = d.node_mut(a).map(|n| &mut n.kind) {
            *xf = Affine::new([0.0, 0.0, 0.0, 0.0, 200.0, 150.0]);
        }
        Ok(())
    })
    .unwrap();
    let r = adjust(&mut s, json!({"tool": "shift", "points": [[200, 150], [210, 150]], "radius": 40, "intensity": 10}));
    assert_eq!(r["count"], 1);
    assert!(center(&s, a).x > 200.0, "{:?}", center(&s, a));
    // Average has no mean of such instances to move toward: it leaves them as they are.
    let (before, x) = (state(&s), center(&s, a).x);
    let r = adjust(&mut s, json!({"tool": "screen", "method": "average", "points": [[x, 150]], "radius": 40, "intensity": 10}));
    assert_eq!(r["count"], 0);
    assert!(state(&s) == before);
}

/// An instance with no size is shifted and screened as before; only Average, which needs its size,
/// leaves it as it is.
#[test]
fn an_instance_without_a_size_is_changed_by_every_method_but_average() {
    // A Dot at 200, 150 whose size is 0, and Dots at the other centers.
    let flat = |others: &[(f64, f64)]| {
        let mut s = session();
        let a = dot(&mut s, 200.0, 150.0);
        for (x, y) in others {
            dot(&mut s, *x, *y);
        }
        s.edit("Flatten", |d, _| {
            if let Some(NodeKind::SymbolInstance { xf, .. }) = d.node_mut(a).map(|n| &mut n.kind) {
                *xf = Affine::new([0.0, 0.0, 0.0, 0.0, 200.0, 150.0]);
            }
            Ok(())
        })
        .unwrap();
        (s, a)
    };
    let (mut s, a) = flat(&[(210.0, 150.0)]);
    let r = adjust(&mut s, json!({"tool": "shift", "points": [[200, 150], [205, 150]], "radius": 40, "intensity": 10}));
    assert_eq!(r["count"], 2);
    assert!(center(&s, a).x > 200.5, "{:?}", center(&s, a));
    let r = adjust(&mut s, json!({"tool": "screen", "points": [[205, 150]], "radius": 40, "intensity": 10}));
    assert_eq!(r["count"], 2);
    assert!(node(&s, a).opacity < 1.0);
    // Average brings the other two toward their mean and leaves the one without a size as it is.
    let (mut s, a) = flat(&[(190.0, 150.0), (210.0, 150.0)]);
    adjust(&mut s, json!({"tool": "screen", "points": [[190, 150]], "radius": 2, "intensity": 10}));
    let r = adjust(&mut s, json!({"tool": "screen", "points": [[200, 150]], "radius": 40, "intensity": 10, "method": "average"}));
    assert_eq!(r["count"], 2);
    assert_eq!(node(&s, a).opacity, 1.0);
    // With only it under the brush there is no mean, and Average changes nothing.
    let before = state(&s);
    let r = adjust(&mut s, json!({"tool": "screen", "points": [[200, 150]], "radius": 5, "intensity": 10, "method": "average"}));
    assert_eq!(r["count"], 0);
    assert!(state(&s) == before);
}

/// Average Stainer: an instance whose stain is at no opacity has no stain of its own, so it takes
/// the stain the mean picks, not its hidden paint.
#[test]
fn average_stain_replaces_a_stain_at_no_opacity() {
    use vectorcraft_color::{Color, Paint};
    let mut s = session();
    let (a, b) = (dot(&mut s, 100.0, 150.0), dot(&mut s, 120.0, 150.0));
    s.edit("Stains", |d, _| {
        for (id, color, amount) in [(a, Color::rgb(1.0, 0.0, 0.0), 0.0), (b, Color::rgb(0.0, 0.0, 1.0), 1.0)] {
            let n = d.node_mut(id).unwrap();
            let mut f = vectorcraft_doc::FillLayer::new(Paint::solid(color));
            f.opacity = amount;
            n.appearance.items.insert(0, vectorcraft_doc::AppearanceItem::Fill(f));
        }
        Ok(())
    })
    .unwrap();
    adjust(&mut s, json!({"tool": "stain", "method": "average", "points": [[100, 150]], "radius": 40, "intensity": 10}));
    let f = node(&s, a).appearance.fill().cloned().unwrap();
    assert_eq!(f.paint, Paint::solid(Color::rgb(0.0, 0.0, 1.0)));
    assert!(f.opacity > 0.0, "{}", f.opacity);
}

/// A stroke that leaves every instance under the brush as it is (each already at full stain, or
/// at the least opacity) counts none and adds no undo step.
#[test]
fn a_stroke_that_changes_no_instance_adds_no_undo_step() {
    let mut s = session();
    dot(&mut s, 200.0, 150.0);
    let full = json!(vec![[200, 150]; 12]);
    for tool in ["stain", "screen"] {
        adjust(&mut s, json!({"tool": tool, "points": full, "radius": 40, "intensity": 10, "color": "#ff0000"}));
        let before = state(&s);
        let r = adjust(&mut s, json!({"tool": tool, "points": [[200, 150]], "radius": 40, "intensity": 10, "color": "#ff0000"}));
        assert_eq!(r["count"], 0, "{tool}");
        assert!(state(&s) == before, "{tool} changed the document");
    }
}

/// An instance a stroke moves away and back to where it was is not counted, and the stroke adds
/// no undo step: the Shifter's drag out and back moves it 8 pt right, then 8 pt left.
#[test]
fn an_instance_moved_away_and_back_is_not_counted() {
    let mut s = session();
    let id = dot(&mut s, 200.0, 150.0);
    let before = state(&s);
    let r = adjust(&mut s, json!({"tool": "shift", "points": [[196, 166], [212, 166], [196, 166]], "radius": 40, "intensity": 10}));
    assert_eq!(bounds(&s, id).center(), Point::new(200.0, 150.0));
    assert_eq!(r["count"], 0);
    assert!(state(&s) == before, "the stroke added an undo step");
}
