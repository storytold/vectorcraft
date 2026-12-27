//! Fill/Stroke proxy commands: invert, complement, last colour/gradient, swap/default on type and
//! the Session's recent colours.

use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::NodeKind;

use crate::*;

include!("../../../engine/src/tests/support/paintproxy.rs");

fn hexes(s: &Session) -> Vec<String> {
    s.recent_colors.iter().map(Color::to_hex).collect()
}

#[test]
fn complement_of_red_on_the_fill_only_gives_cyan() {
    let mut s = session();
    let id = rect(&mut s);
    s.execute("paint.setStroke", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let r = s.execute("paint.complement", &json!({})).unwrap();
    assert_eq!(r["changed"], 1);
    let n = node(&s, id);
    assert_eq!(n.appearance.fill_paint().color().unwrap().to_hex(), "#00ffff");
    assert_eq!(n.appearance.stroke_paint().color().unwrap().to_hex(), "#ff0000");
    // One undo step, and the new colour is remembered.
    assert_eq!(s.last_solid.to_hex(), "#00ffff");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(node(&s, id).appearance.fill_paint().color().unwrap().to_hex(), "#ff0000");
    // `stroke: true` picks the stroke whatever proxy is in front.
    s.execute("paint.complement", &json!({"stroke": true})).unwrap();
    assert_eq!(node(&s, id).appearance.stroke_paint().color().unwrap().to_hex(), "#00ffff");
}

#[test]
fn invert_keeps_cmyk_and_acts_on_defaults_without_selection() {
    let mut s = session();
    let id = rect(&mut s);
    s.execute("paint.setFill", &json!({"color": {"c": 0.0, "m": 1.0, "y": 1.0, "k": 0.0}})).unwrap();
    s.execute("paint.invert", &json!({})).unwrap();
    let c = node(&s, id).appearance.fill_paint().color().unwrap();
    assert!(matches!(c, Color::Cmyk { .. }), "{c:?}");
    assert_ne!(c, Color::cmyk(0.0, 1.0, 1.0, 0.0));
    // A CMYK complement stays CMYK too (K kept).
    s.execute("paint.setFill", &json!({"color": {"c": 0.0, "m": 1.0, "y": 1.0, "k": 0.25}})).unwrap();
    s.execute("paint.complement", &json!({})).unwrap();
    assert_eq!(node(&s, id).appearance.fill_paint().color(), Some(Color::cmyk(1.0, 0.0, 0.0, 0.25)));
    // Nothing selected: the default fill changes and the document doesn't.
    s.execute("select.none", &json!({})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    s.paint.fill = Paint::solid(Color::rgb(1.0, 1.0, 0.0));
    s.execute("paint.invert", &json!({})).unwrap();
    assert_eq!(s.paint.fill.color().unwrap().to_hex(), "#0000ff");
    assert_eq!(s.doc().unwrap().doc, before);
}

#[test]
fn last_color_and_gradient_are_reapplied() {
    let mut s = session();
    let id = rect(&mut s);
    s.execute(
        "paint.setFill",
        &json!({"gradient": {"kind": "radial", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}}),
    )
    .unwrap();
    s.execute("paint.setFill", &json!({"color": "#336699"})).unwrap();
    assert_eq!(node(&s, id).appearance.fill_paint().color().unwrap().to_hex(), "#336699");
    // `.` brings back the gradient after a solid colour, `,` the colour after the gradient.
    s.execute("paint.lastGradient", &json!({})).unwrap();
    let Paint::Gradient(g) = node(&s, id).appearance.fill_paint() else { panic!("not a gradient") };
    assert_eq!(g.gradient.stops[0].color.to_hex(), "#ff0000");
    assert!(g.geom.is_none(), "fitted to the object");
    s.execute("paint.lastColor", &json!({})).unwrap();
    assert_eq!(node(&s, id).appearance.fill_paint().color().unwrap().to_hex(), "#336699");
    // On the stroke proxy they paint the stroke and focus it.
    s.execute("paint.lastColor", &json!({"stroke": true})).unwrap();
    assert_eq!(node(&s, id).appearance.stroke_paint().color().unwrap().to_hex(), "#336699");
    assert!(!s.fill_active);
    let r = s.execute("paint.recent", &json!({})).unwrap();
    assert_eq!(r["lastColor"]["hex"], "#336699");
    assert_eq!(r["lastGradient"]["gradient"]["kind"], "Radial");
}

#[test]
fn swap_and_default_work_on_type() {
    let mut s = session();
    let r = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Hi"})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let style = |s: &Session| match &node(s, id).kind {
        NodeKind::Text(t) => t.first_style(),
        _ => panic!("not text"),
    };
    s.execute("paint.swap", &json!({})).unwrap();
    let st = style(&s);
    assert_eq!(st.fill, Paint::None);
    assert_eq!(st.stroke.color().unwrap().to_hex(), "#ff0000");
    assert!(st.stroke_width > 0.0, "a painted stroke is visible");
    s.execute("paint.default", &json!({})).unwrap();
    let st = style(&s);
    assert_eq!(st.fill, Paint::solid(Color::BLACK));
    assert_eq!(st.stroke, Paint::None);
}

/// How many steps there are to undo and to redo, and whether the document has unsaved changes.
fn history(s: &Session) -> (usize, usize, bool) {
    let st = s.doc().unwrap();
    (st.history.undo.len(), st.history.redo.len(), st.is_dirty())
}

/// Select `ids` with a move of them left to redo, and mark the document saved.
fn select_with_a_step_to_redo(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.doc_mut().unwrap().mark_saved();
}

/// Default Fill and Stroke on the default fill and stroke, None on a stroke of None, Invert and
/// Complement on that stroke's Appearance row, Swap Fill and Stroke with the same fill and stroke,
/// and Apply Last Color and Apply Last Gradient on paint that is the last color or gradient already
/// record no undo step: the step to redo stays and the document stays unmodified.
#[test]
fn proxy_commands_that_change_nothing_record_no_undo_step() {
    let mut s = session();
    let id = rect(&mut s);
    let no_step = |s: &mut Session, calls: &[(&str, serde_json::Value)]| {
        select_with_a_step_to_redo(s, &[id]);
        let before = history(s);
        for (cmd, p) in calls {
            s.execute(cmd, p).unwrap();
            assert_eq!(history(s), before, "{cmd} {p}");
        }
    };
    no_step(&mut s, &[("paint.default", json!({}))]);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    no_step(&mut s, &[("paint.none", json!({}))]);
    // The stroke's Appearance row (item 1) has no color to invert or complement.
    let row = json!({"item": 1, "stroke": true});
    no_step(&mut s, &[("paint.invert", row.clone()), ("paint.complement", row)]);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#ff0000"})).unwrap();
    no_step(&mut s, &[("paint.swap", json!({})), ("paint.lastColor", json!({})), ("paint.lastColor", json!({"stroke": false}))]);
    s.execute(
        "paint.setFill",
        &json!({"gradient": {"kind": "radial", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}}),
    )
    .unwrap();
    no_step(&mut s, &[("paint.lastGradient", json!({"stroke": false}))]);
    // Swapping a gradient fill and a red stroke is one step.
    let before = history(&s);
    s.execute("paint.swap", &json!({})).unwrap();
    assert_eq!(history(&s), (before.0 + 1, 0, true));
}

#[test]
fn recent_colors_are_fed_by_every_paint_command() {
    let mut s = session();
    let id = rect(&mut s);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#00ff00"})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    assert_eq!(hexes(&s)[..2], ["#ff0000", "#00ff00"]);
    // The eyedropper's colour sample goes through the same path.
    s.execute("paint.sampleColor", &json!({"color": "#0000ff", "stroke": false})).unwrap();
    assert_eq!(hexes(&s)[0], "#0000ff");
    // None and gradients don't add colours.
    s.execute("paint.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"gradient": {"kind": "linear"}})).unwrap();
    assert_eq!(hexes(&s).len(), 3);
    // The list holds the newest `RECENT_MAX` colours.
    for i in 0..40u8 {
        s.execute("paint.setFill", &json!({"color": Color::rgb8(i, 0, 0).to_hex()})).unwrap();
    }
    assert_eq!(s.recent_colors.len(), Session::RECENT_MAX);
    assert_eq!(s.recent_colors[0].to_hex(), "#270000");
    let r = s.execute("paint.recent", &json!({})).unwrap();
    assert_eq!(r["colors"][0]["hex"], "#270000");
    let _ = id;
}

#[test]
fn recent_colors_keep_thirty_colors_across_documents() {
    let mut s = session();
    rect(&mut s);
    let red = |i: u8| Color::rgb8(i, 0, 0).to_hex();
    for i in 1..=30u8 {
        s.execute("paint.setFill", &json!({"color": red(i)})).unwrap();
    }
    assert_eq!(Session::RECENT_MAX, 30);
    let all: Vec<String> = (1..=30u8).rev().map(red).collect();
    assert_eq!(hexes(&s), all, "30 colors are kept, newest first");
    // The 31st drops the oldest.
    s.execute("paint.setFill", &json!({"color": red(31)})).unwrap();
    assert_eq!(hexes(&s).len(), 30);
    assert_eq!(hexes(&s)[0], red(31));
    assert_eq!(hexes(&s)[29], red(2));
    assert!(!hexes(&s).contains(&red(1)), "the oldest color is dropped");
    // Applying a color already in the list moves it to the front, once.
    s.execute("paint.setStroke", &json!({"color": red(10)})).unwrap();
    assert_eq!(hexes(&s).len(), 30);
    assert_eq!(hexes(&s)[0], red(10));
    assert_eq!(hexes(&s).iter().filter(|h| **h == red(10)).count(), 1);
    let before = hexes(&s);
    // A new document, and going back to the first one, keep the list.
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    assert_eq!(hexes(&s), before);
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    assert_eq!(hexes(&s), before);
    // A color applied in the second document joins the same list.
    s.execute("document.activate", &json!({"index": 1})).unwrap();
    rect(&mut s);
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    assert_eq!(hexes(&s)[0], "#00ff00");
    assert_eq!(hexes(&s)[1..], before[..29]);
}

#[test]
fn live_previews_remember_only_the_committed_colour() {
    let mut s = session();
    rect(&mut s);
    s.begin_interaction("Color").unwrap();
    for hex in ["#100000", "#200000", "#300000"] {
        s.preview("paint.setFill", &json!({"color": hex})).unwrap();
    }
    assert!(s.recent_colors.is_empty(), "nothing is remembered while dragging");
    s.commit_interaction().unwrap();
    assert_eq!(hexes(&s), ["#300000"]);
    s.begin_interaction("Color").unwrap();
    s.preview("paint.setFill", &json!({"color": "#400000"})).unwrap();
    s.cancel_interaction().unwrap();
    assert_eq!(hexes(&s), ["#300000"], "a cancelled preview is forgotten");
    s.begin_interaction("Color").unwrap();
    s.preview("paint.setFill", &json!({"color": "#500000"})).unwrap();
    assert!(s.preview("no.such.command", &json!({})).is_err());
    s.commit_interaction().unwrap();
    assert_eq!(hexes(&s), ["#300000"], "a preview undone by a failed one is forgotten");
}

#[test]
fn ordinary_preview_keeps_paint_changed_during_the_interaction() {
    let mut s = session();
    rect(&mut s);
    s.begin_interaction("Move").unwrap();
    s.preview("paint.setFill", &json!({"color": "#123456"})).unwrap();
    let paint = s.paint.clone();
    s.preview("object.transform", &json!({"matrix": [1, 0, 0, 1, 5, 0]})).unwrap();
    assert_eq!(s.paint, paint);
    s.cancel_interaction().unwrap();
    assert_eq!(s.paint, paint);
}

#[test]
fn focus_false_keeps_the_active_proxy() {
    let mut s = session();
    let id = rect(&mut s);
    assert!(s.fill_active);
    s.execute("paint.setStroke", &json!({"color": "#ff0000", "focus": false})).unwrap();
    assert!(s.fill_active);
    assert_eq!(node(&s, id).appearance.stroke_paint().color().unwrap().to_hex(), "#ff0000");
}

/// Toggle Fill/Stroke Focus, Invert, Complement, Apply Last Color, Apply Last Gradient,
/// `paint.setFill` and `paint.setStroke` refuse a `fill`, `stroke`, `focus` or `none` given as text or
/// as another value that is not true or false. The object, the defaults for new art, the proxy in
/// front and the undo history stay as they were, with the object selected and with nothing selected.
/// A null is refused too.
#[test]
fn proxy_commands_refuse_a_boolean_given_as_text() {
    let mut s = session();
    let id = rect(&mut s);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let calls = [
        ("paint.toggleActive", json!({"fill": "false"}), "fill"),
        ("paint.invert", json!({"stroke": "true"}), "stroke"),
        ("paint.complement", json!({"stroke": 1}), "stroke"),
        ("paint.lastColor", json!({"stroke": "true"}), "stroke"),
        ("paint.lastGradient", json!({"stroke": [true]}), "stroke"),
        ("paint.setStroke", json!({"color": "#0000ff", "focus": "false"}), "focus"),
        ("paint.setFill", json!({"none": "true"}), "none"),
        ("paint.setFill", json!({"color": "#0000ff", "none": "false"}), "none"),
    ];
    let state = |s: &Session| (node(s, id), s.paint.clone(), s.fill_active, history(s));
    for selected in [true, false] {
        if !selected {
            s.execute("select.none", &json!({})).unwrap();
        }
        let before = state(&s);
        for (cmd, p, key) in &calls {
            let r = s.execute(cmd, p);
            let want = format!("`{key}` must be true or false");
            assert!(matches!(&r, Err(EngineError::BadParams { msg, .. }) if *msg == want), "{cmd} {p}: {r:?}");
            assert_eq!(state(&s), before, "{cmd} {p}, selected: {selected}");
        }
    }
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    assert!(s.execute("paint.toggleActive", &json!({"fill": null})).is_err(), "a null `fill` is refused");
    let r = s.execute("paint.toggleActive", &json!({})).unwrap();
    assert_eq!(r["fillActive"], json!(false), "`fill` left out swaps the proxy in front");
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    assert_eq!((node(&s, id).appearance.fill_paint().color().unwrap().to_hex(), s.fill_active), ("#0000ff".to_string(), true));
}

/// `appearance.setItem`, `livePaint.fill`, `livePaint.strokeEdge`, a `shapeBuilder.merge` `fill`
/// object, `swatch.new` and `swatch.edit`'s `paint` refuse a `none` given as text or as another value
/// that is not true or false. The document, the defaults for new art and the undo history stay as
/// they were. Null is read as `none` left out.
#[test]
fn the_commands_that_take_a_paint_refuse_a_none_given_as_text() {
    let mut s = session();
    let id = rect(&mut s);
    let name = s.execute("swatch.new", &json!({"color": "#00ff00"})).unwrap()["name"].clone();
    let refused = |r: &Result<Value>| matches!(r, Err(EngineError::BadParams { msg, .. }) if msg == "`none` must be true or false");
    let state = |s: &Session| (s.doc().unwrap().doc.clone(), s.paint.clone(), history(s));
    let before = state(&s);
    let calls = [
        ("appearance.setItem", json!({"index": 0, "ids": [id.0], "none": "true"})),
        ("livePaint.fill", json!({"ids": [id.0], "point": [20, 30], "none": 1})),
        ("shapeBuilder.merge", json!({"ids": [id.0], "points": [[20, 30]], "fill": {"none": "true"}})),
        ("swatch.new", json!({"none": [true]})),
        ("swatch.edit", json!({"name": name, "paint": {"none": "false"}})),
    ];
    for (cmd, p) in &calls {
        let r = s.execute(cmd, p);
        assert!(refused(&r), "{cmd} {p}: {r:?}");
        assert_eq!(state(&s), before, "{cmd} {p}");
    }
    let r = s.execute("livePaint.fill", &json!({"ids": [id.0], "point": [20, 30], "color": "#ff0000"})).unwrap();
    let g = NodeId(r["group"].as_u64().unwrap());
    let before = state(&s);
    let r = s.execute("livePaint.strokeEdge", &json!({"group": g.0, "point": [10, 30], "none": "true"}));
    assert!(refused(&r), "livePaint.strokeEdge: {r:?}");
    assert_eq!(state(&s), before, "livePaint.strokeEdge");
}

#[test]
fn a_mixed_selection_shows_a_question_mark_proxy() {
    let mut s = session();
    let a = rect(&mut s);
    let b = rect(&mut s);
    let q = |s: &mut Session| s.execute("paint.proxies", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let r = q(&mut s);
    assert_eq!((r["fillMixed"].as_bool(), r["strokeMixed"].as_bool()), (Some(false), Some(false)));
    assert_eq!(r["fillActive"], true);
    s.execute("paint.setFill", &json!({"color": "#00ff00", "ids": [b.0]})).unwrap();
    let r = q(&mut s);
    assert_eq!((r["fillMixed"].as_bool(), r["strokeMixed"].as_bool()), (Some(true), Some(false)));
    assert_eq!(r["fill"]["color"], json!(Color::rgb(1.0, 0.0, 0.0)), "the first selected object's fill");
    // One selected object, or the same gradient fitted to different objects, is never mixed.
    s.execute("select.set", &json!({"ids": [b.0]})).unwrap();
    assert_eq!(q(&mut s)["fillMixed"], false);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("paint.setFill", &json!({"gradient": {"stops": [{"offset": 0, "color": "#000000"}, {"offset": 1, "color": "#ffffff"}]}})).unwrap();
    assert_eq!(s.proxy_mixed(), (false, false));
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(q(&mut s)["fillMixed"], false);
}

#[test]
fn every_selection_change_bumps_the_revision() {
    // The "?" proxy is cached per revision, so selecting by Magic Wand or font must bump it.
    let mut s = session();
    let a = rect(&mut s);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let b = rect(&mut s);
    s.execute("paint.setFill", &json!({"color": "#fa0000"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let rev = s.doc().unwrap().revision;
    s.execute("select.magicWand", &json!({"id": a.0})).unwrap();
    assert_eq!(s.doc().unwrap().selection.len(), 2, "{a:?} and {b:?} are within the tolerance");
    assert!(s.doc().unwrap().revision > rev);
    assert_eq!(s.proxy_mixed(), (true, false));
    let r = s.execute("text.create", &json!({"x": 10, "y": 150, "text": "Hi"})).unwrap();
    let family = match &node(&s, NodeId(r["id"].as_u64().unwrap())).kind {
        NodeKind::Text(t) => t.first_style().font_family,
        _ => panic!("not text"),
    };
    let rev = s.doc().unwrap().revision;
    s.execute("select.font", &json!({"family": family})).unwrap();
    assert!(s.doc().unwrap().revision > rev);
}

#[test]
fn proxies_show_the_first_selected_object_or_the_defaults() {
    let mut s = session();
    let id = rect(&mut s);
    s.execute("paint.setFill", &json!({"color": "#123456"})).unwrap();
    assert_eq!(s.proxy_paints().0.color().unwrap().to_hex(), "#123456");
    s.execute("select.none", &json!({})).unwrap();
    s.paint.fill = Paint::solid(Color::WHITE);
    assert_eq!(s.proxy_paints().0, Paint::solid(Color::WHITE));
    // Type shows its first run's paints.
    let r = s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Hi"})).unwrap();
    s.execute("select.set", &json!({"ids": [r["id"]]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#654321"})).unwrap();
    assert_eq!(s.proxy_paints().0.color().unwrap().to_hex(), "#654321");
    assert_eq!(s.execute("paint.proxies", &json!({})).unwrap()["fill"], json!(s.proxy_paints().0));
    let _ = id;
}

/// The fills of `t`'s runs that hold text, as hex.
fn run_fills(s: &Session, t: NodeId) -> Vec<(String, String)> {
    let NodeKind::Text(text) = &node(s, t).kind else { panic!("not text") };
    text.runs.iter().filter(|r| !r.text.is_empty()).map(|r| (r.text.clone(), r.style.fill.color().unwrap().to_hex())).collect()
}

/// While the Type tool has characters selected, the proxies show the first selected character's
/// fill, the one `paint.setFill` changes, and "?" when the selected characters' fills differ.
#[test]
fn selected_characters_show_their_own_fill_in_the_proxies() {
    let mut s = session();
    let t = white_and_purple_text(&mut s);
    let q = |s: &mut Session| s.execute("paint.proxies", &json!({})).unwrap();
    let r = q(&mut s);
    assert_eq!(r["fill"]["color"], json!(Color::from_hex("#800080").unwrap()), "the purple characters' fill");
    assert_eq!((r["fillMixed"].as_bool(), r["strokeMixed"].as_bool()), (Some(false), Some(false)));
    // A selection made backwards shows the same characters.
    select_characters(&mut s, t, 5, 3);
    assert_eq!(s.proxy_paints().0.color().unwrap().to_hex(), "#800080");
    // Characters of both colors: the first one's fill, mixed.
    select_characters(&mut s, t, 1, 4);
    assert_eq!(s.proxy_paints().0.color().unwrap().to_hex(), "#ffffff");
    assert_eq!(s.proxy_mixed(), (true, false));
    // A caret selects no characters: the type object shows its first run's fill.
    select_characters(&mut s, t, 3, 3);
    assert_eq!(s.proxy_paints().0.color().unwrap().to_hex(), "#ffffff");
}

/// A hue change made from the proxy's color (as the Color panel's Hue slider makes it) recolors the
/// selected purple characters and leaves the white ones alone.
#[test]
fn a_hue_change_from_the_proxy_recolors_only_the_selected_characters() {
    let mut s = session();
    let t = white_and_purple_text(&mut s);
    let [_, sat, bright] = s.proxy_paints().0.color().unwrap().to_hsb();
    let shifted = Color::from_hsb(120.0, sat, bright);
    s.execute("paint.setFill", &json!({"color": shifted.to_hex()})).unwrap();
    assert_eq!(run_fills(&s, t), vec![("He".to_string(), "#ffffff".to_string()), ("llo".to_string(), shifted.to_hex())]);
    assert_ne!(shifted.to_hex(), "#ffffff", "the hue shows on a saturated color");
}

/// A type object selected as a whole shows "?" when its characters' fills differ, as two objects of
/// different fills do, and no "?" when they match.
#[test]
fn type_with_characters_of_different_fills_shows_a_mixed_proxy() {
    let mut s = session();
    let t = white_and_purple_text(&mut s);
    s.select_tool("selection", crate::tooling::ViewInfo::default()).unwrap();
    s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
    assert_eq!(s.proxy_mixed(), (true, false));
    assert_eq!(s.execute("paint.proxies", &json!({})).unwrap()["fillMixed"], true);
    s.execute("paint.setFill", &json!({"color": "#800080"})).unwrap();
    assert_eq!(s.proxy_mixed(), (false, false), "every character takes the one fill");
}

#[test]
fn new_art_paints_follow_the_character_range_when_objects_are_reselected() {
    let mut s = session();
    s.execute("appearance.setNewArtBasic", &json!({"on": true})).unwrap();
    let r = rect(&mut s);
    for cmd in ["paint.setFill", "paint.setStroke"] {
        s.execute(cmd, &json!({"ids": [r.0], "color": "#ffffff"})).unwrap();
    }
    let t = white_and_purple_text(&mut s);
    select_characters(&mut s, t, 0, 2);
    s.execute("paint.setStroke", &json!({"color": "#ffffff"})).unwrap();
    select_characters(&mut s, t, 2, 5);
    s.execute("paint.setStroke", &json!({"color": "#008000"})).unwrap();
    let select = |s: &mut Session| s.execute("select.set", &json!({"ids": [t.0, r.0]})).unwrap();
    let red = Paint::solid(Color::rgb8(255, 0, 0));
    let reset = |s: &mut Session| {
        s.paint.fill = red.clone();
        s.paint.stroke = red.clone();
    };
    let defaults = |s: &Session| (s.paint.fill.color(), s.paint.stroke.color());
    let unchanged = (red.color(), red.color());

    reset(&mut s);
    select(&mut s);
    assert_eq!(s.proxy_mixed(), (false, false));
    assert_eq!(defaults(&s), (Color::from_hex("#800080"), Color::from_hex("#008000")));

    s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
    select_characters(&mut s, t, 1, 4);
    reset(&mut s);
    select(&mut s);
    assert_eq!(s.proxy_mixed(), (true, true));
    assert_eq!(defaults(&s), unchanged, "mixed ranges retain the defaults");

    s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
    select_characters(&mut s, t, 3, 3);
    reset(&mut s);
    select(&mut s);
    assert_eq!(s.proxy_mixed(), (true, true));
    assert_eq!(defaults(&s), unchanged, "a caret leaves whole objects in scope");

    s.edit("Gradient stroke fixture", |doc, _| {
        let NodeKind::Text(text) = &mut doc.node_mut(t).unwrap().kind else { panic!("expected text") };
        text.runs.last_mut().unwrap().style.stroke =
            Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default())));
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
    select_characters(&mut s, t, 2, 5);
    reset(&mut s);
    select(&mut s);
    assert_eq!(s.proxy_mixed(), (false, false), "only the selected characters' gradient strokes count");
    assert_eq!(s.paint.fill.color(), Color::from_hex("#800080"));
    assert!(matches!(s.paint.stroke, Paint::Gradient(_)), "new art takes the characters' gradient stroke");
}

/// "ABCDEF" in one linear gradient fill, with the Type tool editing it and "CD" selected. The
/// default for new art is a solid red.
fn gradient_text(s: &mut Session) -> NodeId {
    s.execute("appearance.setNewArtBasic", &json!({"on": true})).unwrap();
    let r = s.execute("text.create", &json!({"x": 10, "y": 150, "text": "ABCDEF"})).unwrap();
    let t = NodeId(r["id"].as_u64().unwrap());
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    s.execute("paint.setFill", &json!({"ids": [t.0], "gradient": {"kind": "linear", "stops": stops}})).unwrap();
    s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
    s.fill_active = true;
    s.paint.fill = Paint::solid(Color::rgb8(255, 0, 0));
    select_characters(s, t, 2, 4);
    t
}

/// Each run of `t` that holds text, with its fill (or stroke).
fn run_paints(s: &Session, t: NodeId, stroke: bool) -> Vec<(String, Paint)> {
    let NodeKind::Text(text) = &node(s, t).kind else { panic!("not text") };
    let paint = |r: &vectorcraft_doc::TextRun| if stroke { r.style.stroke.clone() } else { r.style.fill.clone() };
    text.runs.iter().filter(|r| !r.text.is_empty()).map(|r| (r.text.clone(), paint(r))).collect()
}

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

#[test]
fn gradient_edits_change_only_the_selected_characters() {
    let edits = [
        ("paint.editGradient", json!({"kind": "radial"})),
        ("paint.editGradient", json!({"angle": 45})),
        ("paint.editGradient", json!({"reverse": true})),
        ("paint.editGradient", json!({"stop": {"index": 0, "color": "#00ff00"}})),
        ("paint.editGradient", json!({"stops": [{"offset": 0, "color": "#00ff00"}, {"offset": 1, "color": "#ffff00"}]})),
        ("paint.setGradientGeom", json!({"start": [10, 140], "end": [40, 160]})),
    ];
    for (anchor, caret) in [(2, 4), (4, 2)] {
        for (cmd, params) in &edits {
            let mut s = session();
            let t = gradient_text(&mut s);
            select_characters(&mut s, t, anchor, caret);
            let before = run_paints(&s, t, false);
            let [(_, original)] = before.as_slice() else { panic!("one run") };
            let (steps, default) = (undo_steps(&s), s.paint.fill.clone());
            let r = s.execute(cmd, params).unwrap();
            assert_eq!(r["ids"], json!([t.0]), "{cmd} {params}");
            let after = run_paints(&s, t, false);
            let texts: Vec<&str> = after.iter().map(|(text, _)| text.as_str()).collect();
            assert_eq!(texts, ["AB", "CD", "EF"], "{cmd} {params}");
            assert_eq!((&after[0].1, &after[2].1), (original, original), "{cmd} {params}: the other characters");
            assert_ne!(after[1].1, *original, "{cmd} {params}: the selected characters");
            assert_eq!(s.paint.fill, default, "{cmd} {params}: the default for new art");
            assert_eq!(s.proxy_paints().0, after[1].1, "{cmd} {params}: the proxy follows the selected characters");
            assert_eq!(undo_steps(&s), steps + 1, "{cmd} {params}: one undo step");
            s.execute("edit.undo", &json!({})).unwrap();
            assert_eq!(run_paints(&s, t, false), before, "{cmd} {params}");
        }
    }
}

#[test]
fn a_gradient_edit_that_changes_no_selected_character_makes_no_undo_step() {
    let mut s = session();
    let t = gradient_text(&mut s);
    s.edit("Glyph choice fixture", |doc, _| {
        let NodeKind::Text(text) = &mut doc.node_mut(t).unwrap().kind else { panic!("expected text") };
        text.runs[0].style.glyph_alternate = Some(vectorcraft_doc::GlyphChoice { ch: 'A', gid: 1, font: "Test-Regular".into(), version: "1".into() });
        Ok(())
    })
    .unwrap();
    let (steps, before) = (undo_steps(&s), node(&s, t));
    s.execute("paint.editGradient", &json!({"kind": "linear"})).unwrap();
    s.execute("paint.editGradient", &json!({"stop": {"index": 0, "color": "#ff0000"}})).unwrap();
    assert_eq!(undo_steps(&s), steps);
    assert_eq!(node(&s, t), before);
    assert!(s.execute("paint.editGradient", &json!({"spread": "sideways"})).is_err());
    assert_eq!(node(&s, t), before);
}

#[test]
fn a_caret_and_named_targets_edit_the_whole_type() {
    for named in ["caret", "ids", "item"] {
        let mut s = session();
        let t = gradient_text(&mut s);
        let mut params = json!({"kind": "radial"});
        match named {
            "ids" => params["ids"] = json!([t.0]),
            "item" => params["item"] = json!(null),
            _ => select_characters(&mut s, t, 3, 3),
        }
        s.execute("paint.editGradient", &params).unwrap();
        let after = run_paints(&s, t, false);
        assert_eq!(after.len(), 1, "{named}");
        assert!(matches!(&after[0].1, Paint::Gradient(g) if g.gradient.kind == vectorcraft_color::GradientKind::Radial), "{named}");
    }
}

#[test]
fn a_gradient_stroke_for_selected_characters_gets_a_weight() {
    let mut s = session();
    let t = gradient_text(&mut s);
    s.edit("Unpainted strokes", |doc, _| {
        let NodeKind::Text(text) = &mut doc.node_mut(t).unwrap().kind else { panic!("not text") };
        for run in &mut text.runs {
            (run.style.stroke, run.style.stroke_width) = (Paint::None, 0.0);
        }
        Ok(())
    })
    .unwrap();
    let fills = run_paints(&s, t, false);
    s.execute("paint.editGradient", &json!({"stroke": true, "kind": "linear"})).unwrap();
    let strokes = run_paints(&s, t, true);
    let gradients: Vec<bool> = strokes.iter().map(|(_, p)| matches!(p, Paint::Gradient(_))).collect();
    assert_eq!(gradients, [false, true, false]);
    let NodeKind::Text(text) = &node(&s, t).kind else { panic!("not text") };
    let weights: Vec<f64> = text.runs.iter().map(|r| r.style.stroke_width).collect();
    assert_eq!(weights, [0.0, 1.0, 0.0]);
    let after: Vec<Paint> = run_paints(&s, t, false).into_iter().map(|(_, p)| p).collect();
    assert_eq!(after, vec![fills[0].1.clone(); 3], "the fills stay");
}

#[test]
fn the_selected_gradient_stop_does_not_follow_the_selection_to_other_characters() {
    let mut s = session();
    let t = gradient_text(&mut s);
    s.execute("gradient.selectStop", &json!({"index": 1})).unwrap();
    assert_eq!(s.selected_stop(), Some(1));
    select_characters(&mut s, t, 0, 2);
    assert_eq!(s.selected_stop(), None);
    select_characters(&mut s, t, 2, 4);
    assert_eq!(s.selected_stop(), Some(1), "the same characters show their stop again");
}

#[test]
fn a_gradient_preset_goes_to_the_selected_characters() {
    let mut s = session();
    let t = gradient_text(&mut s);
    let original = run_paints(&s, t, false)[0].1.clone();
    let name = s.execute("gradient.presets.list", &json!({})).unwrap()["presets"][0]["name"].clone();
    s.execute("gradient.presets.apply", &json!({"name": name})).unwrap();
    let after = run_paints(&s, t, false);
    assert_eq!(after.len(), 3);
    assert_eq!((&after[0].1, &after[2].1), (&original, &original));
    assert_ne!(after[1].1, original);
}

#[test]
fn the_draw_mode_follows_the_edited_paint_when_the_default_is_solid() {
    use vectorcraft_color::FreeformMode;
    let modes = |s: &Session, t| {
        let mode = |paint: &Paint| if let Paint::Gradient(g) = paint { g.freeform.as_ref().map(|f| f.mode) } else { None };
        run_paints(s, t, false).iter().map(|(_, paint)| mode(paint)).collect::<Vec<_>>()
    };
    let mut s = session();
    let t = gradient_text(&mut s);
    let default = s.paint.fill.clone();
    assert!(s.execute("paint.editGradient", &json!({"mode": "lines"})).is_err(), "the characters have a linear gradient");
    s.execute("paint.editGradient", &json!({"kind": "freeform"})).unwrap();
    s.execute("paint.editGradient", &json!({"mode": "lines"})).unwrap();
    assert_eq!(modes(&s, t), [None, Some(FreeformMode::Lines), None]);
    assert_eq!(s.paint.fill, default);

    s.execute("paint.editGradient", &json!({"ids": [t.0], "kind": "freeform", "mode": "points"})).unwrap();
    s.paint.fill = default.clone();
    s.execute("paint.editGradient", &json!({"ids": [t.0], "mode": "lines"})).unwrap();
    assert_eq!(modes(&s, t), [Some(FreeformMode::Lines); 3], "the whole type object");
    assert_eq!(s.paint.fill, default);
}

#[test]
fn freeform_points_are_edited_on_the_selected_characters() {
    let mut s = session();
    let t = gradient_text(&mut s);
    s.execute("paint.editGradient", &json!({"ids": [t.0], "kind": "freeform"})).unwrap();
    select_characters(&mut s, t, 2, 4);
    let original = run_paints(&s, t, false)[0].1.clone();
    s.execute("paint.freeform.setPoint", &json!({"index": 0, "color": "#00ff00"})).unwrap();
    let after = run_paints(&s, t, false);
    assert_eq!(after.len(), 3);
    assert_eq!((&after[0].1, &after[2].1), (&original, &original));
    assert_ne!(after[1].1, original);
    let green = Color::from_hex("#00ff00").unwrap();
    assert_eq!(s.proxy_freeform(false).unwrap().0.points[0].color, green);
    select_characters(&mut s, t, 0, 2);
    assert_ne!(s.proxy_freeform(false).unwrap().0.points[0].color, green, "other characters show their own points");
}

#[test]
fn a_missing_freeform_point_in_a_later_selected_run_refuses_the_edit() {
    let mut s = session();
    let t = gradient_text(&mut s);
    s.execute("paint.editGradient", &json!({"ids": [t.0], "kind": "freeform"})).unwrap();
    select_characters(&mut s, t, 0, 2);
    let index = s.execute("paint.freeform.addPoint", &json!({"at": [30, 145], "color": "#ff0000"})).unwrap()["index"].as_u64().unwrap();
    select_characters(&mut s, t, 2, 6);
    assert_eq!(s.proxy_freeform(false).unwrap().0.points.len(), index as usize, "the second run lacks the point");
    select_characters(&mut s, t, 0, 6);
    assert!(s.proxy_freeform(false).unwrap().0.points.len() > index as usize, "the first run has the point");
    let (steps, before) = (undo_steps(&s), node(&s, t));
    let err = s.execute("paint.freeform.setPoint", &json!({"index": index, "color": "#00ff00"})).unwrap_err();
    assert!(err.to_string().contains(&format!("no point {index}")));
    assert_eq!(node(&s, t), before);
    assert_eq!(undo_steps(&s), steps);
}

#[test]
fn a_stop_edit_remembers_the_first_changed_text_gradient() {
    for whole in [false, true] {
        let mut s = session();
        let t = gradient_text(&mut s);
        select_characters(&mut s, t, 0, 2);
        s.execute("paint.setFill", &json!({"color": "#800080"})).unwrap();
        select_characters(&mut s, t, 0, 4);
        let last_solid = Color::rgb8(0, 0, 0);
        s.last_solid = last_solid;
        let before = run_paints(&s, t, false);
        let mut params = json!({"stop": {"index": 0, "color": "#00ff00"}});
        if whole {
            params["ids"] = json!([t.0]);
        }
        s.execute("paint.editGradient", &params).unwrap();
        let after = run_paints(&s, t, false);
        assert_eq!(after[0], before[0], "whole {whole}: the solid run");
        let Paint::Gradient(edited) = &after[1].1 else { panic!("expected an edited gradient") };
        assert_eq!(edited.gradient.stops[0].color.to_hex(), "#00ff00", "whole {whole}");
        assert_eq!(&s.last_gradient, edited.as_ref(), "whole {whole}");
        assert_eq!(s.last_solid, last_solid, "whole {whole}");
    }
}

#[test]
fn a_stop_edit_remembers_the_gradient_after_a_solid_object() {
    for text in [false, true] {
        let mut s = session();
        let solid = rect(&mut s);
        s.execute("paint.setFill", &json!({"ids": [solid.0], "color": "#800080"})).unwrap();
        let gradient = if text {
            gradient_text(&mut s)
        } else {
            let id = rect(&mut s);
            s.execute("paint.setFill", &json!({"ids": [id.0], "gradient": {"kind": "linear"}})).unwrap();
            id
        };
        let last_solid = Color::rgb8(0, 0, 0);
        s.last_solid = last_solid;
        let params = json!({"ids": [solid.0, gradient.0], "stop": {"index": 0, "color": "#00ff00"}});
        s.execute("paint.editGradient", &params).unwrap();
        let target = node(&s, gradient);
        let Some(Paint::Gradient(edited)) = target.proxy_paint_only(false, None) else { panic!("expected an edited gradient") };
        assert_eq!(edited.gradient.stops[0].color.to_hex(), "#00ff00", "text {text}");
        assert_eq!(&s.last_gradient, edited.as_ref(), "text {text}");
        assert_eq!(s.last_solid, last_solid, "text {text}");
    }
}

/// `skipFreeform` leaves out the characters with a freeform gradient, in a selected range and in whole type.
#[test]
fn skip_freeform_leaves_out_characters_with_a_freeform_gradient() {
    let stops = json!([{"offset": 0, "color": "#00ff00"}, {"offset": 1, "color": "#ffff00"}]);
    for whole in [false, true] {
        let mut s = session();
        let t = gradient_text(&mut s);
        select_characters(&mut s, t, 0, 2);
        s.execute("paint.editGradient", &json!({"kind": "freeform"})).unwrap();
        select_characters(&mut s, t, 0, 4);
        let before = run_paints(&s, t, false);
        let mut params = json!({"stops": stops.clone(), "skipFreeform": true});
        if whole {
            params["ids"] = json!([t.0]);
        }
        let steps = undo_steps(&s);
        assert_eq!(s.execute("paint.editGradient", &params).unwrap()["ids"], json!([t.0]), "whole {whole}");
        assert_eq!(undo_steps(&s), steps + 1, "whole {whole}");
        let after = run_paints(&s, t, false);
        assert_eq!(after[0], before[0], "whole {whole}: the freeform characters");
        let Paint::Gradient(edited) = &after[1].1 else { panic!("the other characters keep a gradient") };
        let hexes: Vec<String> = edited.gradient.stops.iter().map(|stop| stop.color.to_hex()).collect();
        assert_eq!(hexes, ["#00ff00", "#ffff00"], "whole {whole}: the other characters");
        assert_eq!(s.last_gradient.gradient, edited.gradient, "whole {whole}: the edited gradient is the last one used");

        // With the freeform characters alone, nothing changes and the params are still checked.
        if whole {
            s.execute("paint.editGradient", &json!({"ids": [t.0], "kind": "freeform"})).unwrap();
        } else {
            select_characters(&mut s, t, 0, 2);
            let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let NodeKind::Text(text) = &mut doc.node_mut(t).unwrap().kind else { panic!("not text") };
            text.cached_bounds = None;
        }
        let (doc, steps, last, default) = (s.doc().unwrap().doc.clone(), undo_steps(&s), s.last_gradient.clone(), s.paint.fill.clone());
        params["stops"] = json!([{"offset": 0, "color": "#112233"}, {"offset": 1, "color": "#445566"}]);
        assert_eq!(s.execute("paint.editGradient", &params).unwrap()["ids"], json!([]), "whole {whole}");
        params["spread"] = json!("repeat");
        assert!(s.execute("paint.editGradient", &params).is_err(), "whole {whole}: a freeform gradient has no ends");
        assert_eq!(s.doc().unwrap().doc, doc, "whole {whole}");
        assert_eq!((undo_steps(&s), &s.last_gradient, &s.paint.fill), (steps, &last, &default), "whole {whole}");
    }
}

/// A freeform stroke left out by `skipFreeform` keeps its missing weight.
#[test]
fn skip_freeform_gives_the_strokes_it_leaves_out_no_weight() {
    let mut s = session();
    let t = gradient_text(&mut s);
    s.execute("paint.editGradient", &json!({"stroke": true, "kind": "freeform"})).unwrap();
    s.edit("Strokes without a weight", |doc, _| {
        let NodeKind::Text(text) = &mut doc.node_mut(t).unwrap().kind else { panic!("not text") };
        text.runs.iter_mut().for_each(|run| run.style.stroke_width = 0.0);
        Ok(())
    })
    .unwrap();
    let (doc, steps) = (s.doc().unwrap().doc.clone(), undo_steps(&s));
    let r = s.execute("paint.editGradient", &json!({"stroke": true, "reverse": true, "skipFreeform": true})).unwrap();
    assert_eq!(r["ids"], json!([]));
    assert_eq!(s.doc().unwrap().doc, doc);
    assert_eq!(undo_steps(&s), steps);
}

#[test]
fn a_named_row_keeps_its_own_selected_point_while_characters_are_selected() {
    let mut s = session();
    let t = gradient_text(&mut s);
    s.execute("appearance.addFill", &json!({"ids": [t.0]})).unwrap();
    s.execute("paint.editGradient", &json!({"ids": [t.0], "item": 0, "kind": "freeform"})).unwrap();
    select_characters(&mut s, t, 2, 4);
    let added = s.execute("paint.freeform.addPoint", &json!({"item": 0, "at": [30, 145]})).unwrap()["index"].as_u64().unwrap();
    s.execute("paint.freeform.deletePoint", &json!({"item": 0, "index": 0})).unwrap();
    s.execute("paint.freeform.setPoint", &json!({"item": 0, "color": "#00ff00"})).unwrap();
    let Some(Paint::Gradient(g)) = node(&s, t).appearance.paint_at(Some(0), true).cloned() else { panic!("no gradient row") };
    let points = &g.freeform.as_ref().unwrap().points;
    assert_eq!(Some(points[added as usize - 1].color), Color::from_hex("#00ff00"));
}

#[test]
fn a_point_added_to_the_named_type_is_not_the_selected_characters_point() {
    let mut s = session();
    let t = gradient_text(&mut s);
    s.execute("paint.editGradient", &json!({"ids": [t.0], "kind": "freeform"})).unwrap();
    select_characters(&mut s, t, 2, 4);
    s.execute("paint.freeform.selectPoint", &json!({"index": 0})).unwrap();
    assert_eq!(s.selected_freeform_point(), Some(0));
    s.execute("paint.freeform.addPoint", &json!({"ids": [t.0], "at": [30, 145]})).unwrap();
    assert_eq!(s.selected_freeform_point(), None, "the new point is the type object's");
}

#[test]
fn stroke_modes_do_not_apply_to_selected_characters() {
    let mut s = session();
    let t = gradient_text(&mut s);
    s.execute("paint.editGradient", &json!({"stroke": true, "kind": "linear"})).unwrap();
    let before = run_paints(&s, t, true);
    assert_eq!(s.proxy_stroke_mode(), None);
    assert!(s.execute("paint.editGradient", &json!({"stroke": true, "strokeMode": "along"})).is_err());
    assert_eq!(run_paints(&s, t, true), before);
}

#[test]
fn select_all_leaves_out_a_frame_without_text() {
    let mut s = session();
    let r = s.execute("text.create", &json!({"x": 10, "y": 10, "text": "AB", "area": {"width": 150, "height": 60}})).unwrap();
    let a = NodeId(r["id"].as_u64().unwrap());
    let b = rect(&mut s);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("paint.editGradient", &json!({"ids": [a.0], "kind": "freeform"})).unwrap();
    let NodeKind::Text(empty) = &node(&s, b).kind else { panic!("expected text frame") };
    assert!(empty.plain_text().is_empty());
    select_characters(&mut s, a, 0, 2);
    s.set_tool_option("selectAll", &json!({"story": [a.0, b.0], "editing": a.0}));
    s.execute("paint.freeform.setPoint", &json!({"index": 0, "color": "#00ff00"})).unwrap();
    assert_eq!(Some(s.proxy_freeform(false).unwrap().0.points[0].color), Color::from_hex("#00ff00"));
    assert_eq!(s.execute("paint.editGradient", &json!({"kind": "radial"})).unwrap()["ids"], json!([a.0]));
}

/// With New Art Has Basic Appearance off, new art takes the look of the selected object after each
/// command, and type gives it the look of its first characters.
#[test]
fn edits_of_the_first_characters_leave_new_art_alone_with_basic_appearance_off() {
    let preset = session().execute("gradient.presets.list", &json!({})).unwrap()["presets"][0]["name"].clone();
    let edits = [
        ("paint.editGradient", json!({"kind": "radial"})),
        ("paint.setGradientGeom", json!({"start": [10, 140], "end": [40, 160]})),
        ("gradient.presets.apply", json!({"name": preset})),
        ("paint.setFill", json!({"color": "#00ff00"})),
        ("addon.color.fillToStroke", json!({})),
    ];
    for (cmd, params) in &edits {
        let mut s = session();
        let t = gradient_text(&mut s);
        select_characters(&mut s, t, 0, 2);
        s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
        let (type_before, new_art) = (node(&s, t), s.paint.clone());
        assert!(matches!(new_art.fill, Paint::Gradient(_)), "{cmd}: new art has the look of the type");

        s.begin_interaction("Edit characters").unwrap();
        s.preview(cmd, params).unwrap();
        assert_ne!(node(&s, t), type_before, "{cmd}: the preview");
        assert_eq!(s.paint, new_art, "{cmd}: new art in the preview");
        s.cancel_interaction().unwrap();
        assert_eq!((node(&s, t), &s.paint), (type_before.clone(), &new_art), "{cmd}: canceled");

        s.execute(cmd, params).unwrap();
        assert_ne!(node(&s, t), type_before, "{cmd}: the first characters");
        assert_eq!(s.paint, new_art, "{cmd}: new art after the edit");
        s.execute("paint.editGradient", &json!({"ids": [t.0], "stroke": false, "kind": "conic"})).unwrap();
        assert!(
            matches!(&s.paint.fill, Paint::Gradient(g) if g.gradient.kind == vectorcraft_color::GradientKind::Conic),
            "{cmd}: an edit of the whole type gives new art its look"
        );
    }
}

#[test]
fn each_batch_keeps_the_paints_inherited_after_its_rectangle_edit() {
    let mut s = session();
    let r = rect(&mut s);
    let t = gradient_text(&mut s);
    select_characters(&mut s, t, 0, 2);
    s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
    let mut inherited_fill = s.paint.fill.clone();

    for (rectangle_color, character_color) in [("#ff0000", "#0000ff"), ("#00ff00", "#ffff00")] {
        let steps = json!([
            {"command": "paint.setFill", "params": {"ids": [r.0], "color": rectangle_color}},
            {"command": "paint.setFill", "params": {"color": character_color}},
        ]);
        s.execute("command.batch", &json!({"commands": steps})).unwrap();
        assert_eq!(node(&s, r).appearance.fill_paint().color(), Color::from_hex(rectangle_color));
        let runs = run_paints(&s, t, false);
        assert_eq!(runs[0].1.color(), Color::from_hex(character_color));
        assert_eq!(s.paint.fill, inherited_fill);
        inherited_fill = runs[0].1.clone();
    }
}

#[test]
fn a_character_edit_after_a_swatch_rename_keeps_the_selected_types_fill() {
    let mut s = session();
    let t = gradient_text(&mut s);
    select_characters(&mut s, t, 0, 2);
    s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
    s.execute("swatch.new", &json!({"name": "Lagoon", "color": "#008080", "global": true})).unwrap();
    let inherited_fill = s.paint.fill.clone();
    s.execute("paint.setFill", &json!({"defaultsOnly": true, "swatch": "Lagoon"})).unwrap();
    assert!(matches!(&s.paint.fill, Paint::Solid { swatch: Some(name), .. } if name == "Lagoon"));
    let steps = json!([
        {"command": "swatch.edit", "params": {"name": "Lagoon", "newName": "Renamed teal"}},
        {"command": "paint.setFill", "params": {"color": "#0000ff"}},
    ]);
    let result = s.execute("command.batch", &json!({"commands": steps})).unwrap();
    assert_eq!(result["results"][0]["name"], "Renamed teal");
    assert_eq!(run_paints(&s, t, false)[0].1.color(), Color::from_hex("#0000ff"));
    assert_eq!(s.paint.fill, inherited_fill);
}

#[test]
fn an_ordinary_batch_step_after_a_character_edit_gives_new_art_the_selected_types_fill() {
    for rectangle_color in [Some("#ff0000"), Some("#00ff00"), None] {
        let mut s = session();
        let r = rect(&mut s);
        let t = gradient_text(&mut s);
        s.execute("paint.setFill", &json!({"ids": [t.0], "color": "#00ff00"})).unwrap();
        select_characters(&mut s, t, 0, 2);
        s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
        assert_eq!(s.paint.fill.color(), Color::from_hex("#00ff00"));

        let next = match rectangle_color {
            Some(color) => json!({"command": "paint.setFill", "params": {"ids": [r.0], "color": color}}),
            None => json!({"command": "artboard.rename", "params": {"index": 0, "name": "Renamed"}}),
        };
        let steps = json!([
            {"command": "paint.setFill", "params": {"color": "#0000ff"}},
            next,
        ]);
        let result = s.execute("command.batch", &json!({"commands": steps})).unwrap();
        if let Some(color) = rectangle_color {
            assert_eq!(node(&s, r).appearance.fill_paint().color(), Color::from_hex(color));
        } else {
            assert_eq!(result["results"][1]["renamed"], json!([0]));
        }
        let first_run = &run_paints(&s, t, false)[0].1;
        assert_eq!(first_run.color(), Color::from_hex("#0000ff"));
        assert_eq!(&s.paint.fill, first_run, "following step: {next}");
    }
}

#[test]
fn a_second_character_edit_keeps_the_fill_inherited_after_a_rectangle_edit() {
    let mut s = session();
    let r = rect(&mut s);
    let t = gradient_text(&mut s);
    select_characters(&mut s, t, 0, 2);
    s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
    let steps = json!([
        {"command": "paint.setFill", "params": {"color": "#0000ff"}},
        {"command": "paint.setFill", "params": {"ids": [r.0], "color": "#ff0000"}},
        {"command": "paint.setFill", "params": {"color": "#00ff00"}},
    ]);
    s.execute("command.batch", &json!({"commands": steps})).unwrap();
    assert_eq!(node(&s, r).appearance.fill_paint().color(), Color::from_hex("#ff0000"));
    assert_eq!(run_paints(&s, t, false)[0].1.color(), Color::from_hex("#00ff00"));
    // The rectangle step gives new art the blue first run. The next character edit keeps it.
    assert_eq!(s.paint.fill.color(), Color::from_hex("#0000ff"));
}

#[test]
fn a_defaults_only_step_after_a_character_edit_keeps_its_chosen_fill() {
    let mut s = session();
    let t = gradient_text(&mut s);
    select_characters(&mut s, t, 0, 2);
    s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
    let steps = json!([
        {"command": "paint.setFill", "params": {"color": "#0000ff"}},
        {"command": "paint.setFill", "params": {"defaultsOnly": true, "color": "#ff0000"}},
    ]);
    s.execute("command.batch", &json!({"commands": steps})).unwrap();
    assert_eq!(run_paints(&s, t, false)[0].1.color(), Color::from_hex("#0000ff"));
    assert_eq!(s.paint.fill.color(), Color::from_hex("#ff0000"));
}

#[test]
fn a_batch_keeps_a_defaults_only_paint_choice_after_a_character_edit() {
    for (standalone_defaults, standalone_edit) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut s = session();
        let t = gradient_text(&mut s);
        select_characters(&mut s, t, 0, 2);
        s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
        let steps = json!([
            {"command": "paint.setFill", "params": {"defaultsOnly": true, "color": "#ff0000"}, "standalonePaints": standalone_defaults},
            {"command": "paint.setFill", "params": {"color": "#0000ff"}, "standalonePaints": standalone_edit},
        ]);
        s.execute("command.batch", &json!({"commands": steps})).unwrap();
        assert_eq!(run_paints(&s, t, false)[0].1.color(), Color::from_hex("#0000ff"));
        assert_eq!(s.paint.fill.color(), Color::from_hex("#ff0000"));
    }
}

#[test]
fn a_batch_keeps_the_chosen_fill_when_a_character_edit_leaves_inheritance_unchanged() {
    for (start, end, expected) in [(2, 4, "#ff0000"), (0, 2, "#0000ff")] {
        let mut s = session();
        let t = gradient_text(&mut s);
        select_characters(&mut s, t, start, end);
        s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
        let steps = json!([
            {"command": "paint.setFill", "params": {"defaultsOnly": true, "color": "#ff0000"}},
            {"command": "paint.setFill", "params": {"color": "#0000ff"}},
            {"command": "artboard.rename", "params": {"index": 0, "name": "Renamed"}},
        ]);
        let result = s.execute("command.batch", &json!({"commands": steps})).unwrap();
        assert_eq!(result["results"][2]["renamed"], json!([0]));
        assert_eq!(s.paint.fill.color(), Color::from_hex(expected), "edited bytes {start}..{end}");
    }
}

/// The step after a batch that ran as a step of its own takes the paints as after the same steps in one batch.
#[test]
fn a_nested_batch_hands_its_paint_choices_to_the_batch_around_it() {
    for (start, end, expected) in [(2, 4, "#ff0000"), (0, 2, "#0000ff")] {
        let mut s = session();
        let t = gradient_text(&mut s);
        s.execute("dataset.new", &json!({"name": "A"})).unwrap();
        select_characters(&mut s, t, start, end);
        s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
        let nested = json!([
            {"command": "paint.setFill", "params": {"defaultsOnly": true, "color": "#ff0000"}},
            {"command": "paint.setFill", "params": {"color": "#0000ff"}},
        ]);
        let steps = json!([
            {"command": "action.batch", "params": {"source": "datasets", "commands": nested}},
            {"command": "artboard.rename", "params": {"index": 0, "name": "Renamed"}},
        ]);
        let result = s.execute("command.batch", &json!({"commands": steps})).unwrap();
        assert_eq!(result["results"][0]["failed"], 0, "{result}");
        assert_eq!(result["results"][1]["renamed"], json!([0]));
        let runs = run_paints(&s, t, false);
        let edited = runs.iter().find(|(text, _)| text == &"ABCDEF"[start..end]).unwrap();
        assert_eq!(edited.1.color(), Color::from_hex("#0000ff"));
        assert_eq!(s.paint.fill.color(), Color::from_hex(expected), "edited bytes {start}..{end}");
    }
}

#[test]
fn a_discarded_character_paint_batch_restores_art_and_new_art_paints() {
    let mut s = session();
    let t = gradient_text(&mut s);
    select_characters(&mut s, t, 0, 2);
    s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
    let inherited_fill = s.paint.fill.clone();
    s.execute("paint.setFill", &json!({"defaultsOnly": true, "color": "#ff0000"})).unwrap();
    assert_ne!(s.paint.fill, inherited_fill);
    let (art, paint) = (node(&s, t), s.paint.clone());

    s.execute("command.batch", &json!({"discard": true, "commands": [{"command": "paint.setFill", "params": {"color": "#0000ff"}}]})).unwrap();

    assert_eq!(node(&s, t), art);
    assert_eq!(s.paint, paint);
}

#[test]
fn a_skipped_standalone_selection_restoration_keeps_paints_after_a_character_edit() {
    for keep_paints in [false, true] {
        let mut s = session();
        let t = gradient_text(&mut s);
        s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
        let defaults = json!({"defaultsOnly": true, "color": "#ff0000"});
        s.execute("paint.setFill", &defaults).unwrap();
        let paint = s.paint.clone();
        let mut restore = json!({
            "command": "select.set", "params": {"ids": [999_999]}, "restoredSelection": true, "standalonePaints": true
        });
        if keep_paints {
            restore["keepNewArtPaints"] = json!(true);
        }
        let steps = json!([
            {"command": "paint.setFill", "params": defaults},
            {"command": "paint.setFill", "params": {"color": "#0000ff"}},
            restore,
            {"command": "artboard.rename", "params": {"index": 0, "name": "Renamed"}},
            {"command": "paint.setFill", "params": {"color": "#00ff00"}},
            restore,
        ]);

        let result = s.execute("command.batch", &json!({"commands": steps})).unwrap();

        assert_eq!(result["results"][2]["skipped"], true);
        assert_eq!(result["results"][5]["skipped"], true);
        assert_eq!(run_paints(&s, t, false)[1].1.color(), Color::from_hex("#00ff00"));
        assert_eq!(s.paint, paint, "keepNewArtPaints: {keep_paints}");
    }
}

#[test]
fn inheritance_clears_a_batch_defaults_choice_before_a_character_edit() {
    let mut s = session();
    let t = gradient_text(&mut s);
    select_characters(&mut s, t, 2, 4);
    s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
    let steps = json!([
        {"command": "paint.setFill", "params": {"defaultsOnly": true, "color": "#ff0000"}},
        {"command": "transparency.set", "params": {"ids": [t.0], "opacity": 50}},
        {"command": "paint.setFill", "params": {"color": "#0000ff"}},
        {"command": "transparency.set", "params": {"ids": [t.0], "opacity": 100}},
    ]);

    s.execute("command.batch", &json!({"commands": steps})).unwrap();

    assert_eq!(s.paint.opacity, 1.0);
}

#[test]
fn new_art_takes_the_look_a_batch_gave_the_type_before_its_characters_were_edited() {
    let mut s = session();
    let t = gradient_text(&mut s);
    select_characters(&mut s, t, 0, 2);
    s.execute("appearance.setNewArtBasic", &json!({"on": false})).unwrap();
    let fill = s.paint.fill.clone();
    let steps = json!([
        {"command": "transparency.set", "params": {"ids": [t.0], "opacity": 50}},
        {"command": "paint.editGradient", "params": {"stroke": false, "kind": "radial"}},
    ]);
    s.execute("command.batch", &json!({"commands": steps})).unwrap();
    assert_eq!(run_paints(&s, t, false).len(), 2, "the first characters have a gradient of their own");
    assert_eq!((s.paint.opacity, &s.paint.fill), (0.5, &fill));
    // The look those characters have now does not reach new art through batches of such edits.
    let kinds = |a: &str, b: &str| {
        json!({"commands": [
            {"command": "paint.editGradient", "params": {"stroke": false, "kind": a}},
            {"command": "paint.editGradient", "params": {"stroke": false, "kind": b}},
        ]})
    };
    s.execute("command.batch", &kinds("conic", "diamond")).unwrap();
    assert_eq!((s.paint.opacity, &s.paint.fill), (0.5, &fill));
    // New art takes a standalone step's look at once, and the look a later step puts back.
    let steps = json!([
        {"command": "transparency.set", "params": {"ids": [t.0], "opacity": 20}, "standalonePaints": true},
        {"command": "transparency.set", "params": {"ids": [t.0], "opacity": 50}},
        {"command": "paint.editGradient", "params": {"stroke": false, "kind": "radial"}},
    ]);
    s.execute("command.batch", &json!({"commands": steps})).unwrap();
    assert_eq!(s.paint.opacity, 0.5);
}

/// Bytes 1 and 2 of "Aé" are both in "é", so a range between them holds no character.
#[test]
fn a_range_that_rounds_to_a_caret_edits_the_whole_type() {
    let edits = [
        ("paint.editGradient", json!({"kind": "radial"})),
        ("paint.setGradientGeom", json!({"start": [10, 140], "end": [40, 160]})),
        ("paint.freeform.setPoint", json!({"index": 0, "color": "#00ff00"})),
        ("paint.setFill", json!({"color": "#00ff00"})),
        ("addon.color.fillToStroke", json!({})),
    ];
    for (cmd, params) in &edits {
        let mut s = session();
        let t = NodeId(s.execute("text.create", &json!({"x": 10, "y": 150, "text": "Aé"})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
        let kind = if cmd.starts_with("paint.freeform") { "freeform" } else { "linear" };
        s.execute("paint.editGradient", &json!({"stroke": false, "kind": kind})).unwrap();
        s.fill_active = true;
        select_characters(&mut s, t, 1, 2);
        assert_eq!(s.proxy_text_selection(), None);
        assert!(s.proxy_shows_all(false), "{cmd}: the proxy stands for the whole type");
        let (before, steps) = (node(&s, t), undo_steps(&s));
        if kind == "freeform" {
            let shown = s.execute("paint.freeform.get", &json!({})).unwrap();
            assert!(!shown["points"].as_array().unwrap().is_empty(), "the gradient the proxy shows");
        }
        s.execute(cmd, params).unwrap();
        assert_ne!(node(&s, t), before, "{cmd}");
        let stroke = cmd.ends_with("fillToStroke");
        assert_eq!(run_paints(&s, t, stroke).len(), 1, "{cmd}: both characters");
        assert_eq!(undo_steps(&s), steps + 1, "{cmd}");
    }
}

#[test]
fn character_proxies_match_the_byte_boundaries_used_by_paint_edits() {
    let mut s = session();
    let t = NodeId(s.execute("text.create", &json!({"x": 10, "y": 150, "text": "Aé"})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    select_characters(&mut s, t, 1, 3);
    s.execute("paint.setFill", &json!({"color": "#800080"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#008000"})).unwrap();

    select_characters(&mut s, t, 0, 2);
    assert_eq!(s.proxy_mixed(), (false, false), "the end rounds down to the start of é");
    assert_eq!(s.proxy_paints().1, Paint::None);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    assert_eq!(run_fills(&s, t), [("A".to_owned(), "#ff0000".to_owned()), ("é".to_owned(), "#800080".to_owned())]);

    select_characters(&mut s, t, 2, 1);
    assert_eq!(s.proxy_paints().0.color(), Color::from_hex("#ff0000"), "a range within one character collapses");
    assert_eq!(s.proxy_mixed(), (true, true), "a collapsed range uses the whole object");
    select_characters(&mut s, t, 8, 2);
    assert_eq!(s.proxy_paints().0.color(), Color::from_hex("#800080"), "a reversed range clamps to the end of the text");
}

#[test]
fn a_missing_thread_uses_the_local_character_range() {
    let mut s = session();
    let t = white_and_purple_text(&mut s);
    s.set_tool_option("textSelection", &json!({"editing": t.0, "anchor": 2, "caret": 5, "story": [t.0, u64::MAX]}));
    assert_eq!(s.proxy_paints().0.color(), Color::from_hex("#800080"));
    assert_eq!(s.proxy_mixed(), (false, false));
    s.execute("paint.setFill", &json!({"color": "#008000"})).unwrap();
    assert_eq!(run_fills(&s, t), [("He".to_owned(), "#ffffff".to_owned()), ("llo".to_owned(), "#008000".to_owned())]);
}

#[test]
fn a_stale_thread_range_that_rounds_to_a_caret_edits_the_whole_type() {
    let mut s = session();
    let t = NodeId(s.execute("text.create", &json!({"x": 10, "y": 150, "text": "Aé"})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
    select_characters(&mut s, t, 1, 2);
    s.set_tool_option("textSelection", &json!({"editing": t.0, "anchor": 1, "caret": 2, "story": [t.0, u64::MAX]}));
    assert_eq!(s.proxy_text_selection(), None);
    s.execute("paint.setFill", &json!({"color": "#008000"})).unwrap();
    assert_eq!(run_fills(&s, t), [("Aé".to_owned(), "#008000".to_owned())]);
}

#[test]
fn character_proxies_compare_a_story_in_thread_order() {
    let mut s = session();
    let a = NodeId(
        s.execute("text.create", &json!({"x": 10, "y": 10, "text": "First frame ".repeat(40), "area": {"width": 150, "height": 60}})).unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    let b = rect(&mut s);
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    let red = Paint::solid(Color::rgb8(255, 0, 0));
    let blue = Paint::solid(Color::rgb8(0, 0, 255));
    s.edit("Text fixture", |doc, _| {
        for (id, paint) in [(a, &red), (b, &blue)] {
            let NodeKind::Text(text) = &mut doc.node_mut(id).unwrap().kind else { panic!("expected text frame") };
            assert!(!text.plain_text().is_empty());
            for run in &mut text.runs {
                run.style.fill = paint.clone();
            }
        }
        Ok(())
    })
    .unwrap();
    select_characters(&mut s, b, 0, 1);
    assert_eq!(s.proxy_paints().0, blue);
    assert_eq!(s.proxy_mixed(), (false, false));

    s.set_tool_option("selectAll", &json!({"story": [a.0, b.0], "editing": b.0}));
    assert_eq!(s.proxy_paints().0, red);
    assert_eq!(s.proxy_mixed(), (true, false));

    let r = s.execute("paint.editGradient", &json!({"kind": "radial"})).unwrap();
    assert_eq!(r["ids"], json!([a.0, b.0]), "every frame of the story");
    for id in [a, b] {
        assert!(run_paints(&s, id, false).iter().all(|(_, paint)| matches!(paint, Paint::Gradient(_))));
    }
}

#[test]
fn whole_text_proxy_uses_the_same_nonempty_runs_as_the_mixed_indicator() {
    let mut s = session();
    let t = white_and_purple_text(&mut s);
    s.select_tool("selection", Default::default()).unwrap();
    s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
    s.edit("Text fixture", |doc, _| {
        let NodeKind::Text(text) = &mut doc.node_mut(t).unwrap().kind else { panic!("expected text") };
        text.runs[0].text.clear();
        Ok(())
    })
    .unwrap();
    assert_eq!(s.proxy_mixed(), (false, false));
    assert_eq!(s.proxy_paints().0.color(), Color::from_hex("#800080"));

    s.edit("Text fixture", |doc, _| {
        let NodeKind::Text(text) = &mut doc.node_mut(t).unwrap().kind else { panic!("expected text") };
        text.runs[1].text.clear();
        Ok(())
    })
    .unwrap();
    assert_eq!(s.proxy_mixed(), (false, false));
    assert_eq!(s.proxy_paints().0.color(), Color::from_hex("#ffffff"), "empty text still shows its insertion paint");
}

#[test]
fn mirrored_conic_text_aspect_handle_skips_empty_runs() {
    use vectorcraft_tools::{PointerEvent, PointerKind};

    for stroke in [false, true] {
        let mut s = session();
        let id = white_and_purple_text(&mut s);
        s.select_tool("gradient", Default::default()).unwrap();
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.fill_active = !stroke;
        let cmd = if stroke { "paint.setStroke" } else { "paint.setFill" };
        s.execute(cmd, &json!({"gradient": {"kind": "conic", "start": [70, 130], "end": [170, 130], "aspect": -50}})).unwrap();
        let solid = Paint::solid(Color::WHITE);
        s.edit("Text fixture", |doc, _| {
            let NodeKind::Text(text) = &mut doc.node_mut(id).unwrap().kind else { panic!("expected text") };
            text.runs[0].text.clear();
            text.runs[0].style.fill = solid.clone();
            text.runs[0].style.stroke = solid.clone();
            Ok(())
        })
        .unwrap();
        let (_, before) = node(&s, id).proxy_gradient(stroke, None).unwrap();
        let at = before.start + craft_geom::Vec2::new(0.0, -before.length() * before.aspect.abs());
        let to = at + craft_geom::Vec2::new(0.0, -20.0);
        let v = ViewInfo::default();
        s.pointer(&PointerEvent::new(PointerKind::Down, at.x, at.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Drag, to.x, to.y), v).unwrap();
        s.pointer(&PointerEvent::new(PointerKind::Up, to.x, to.y), v).unwrap();
        let n = node(&s, id);
        let (_, after) = n.proxy_gradient(stroke, None).unwrap();
        assert!(after.aspect < before.aspect, "the drag increases the mirrored aspect for stroke={stroke}");
        let NodeKind::Text(text) = &n.kind else { panic!("expected text") };
        assert_eq!(text.runs[0].style.fill, solid);
        assert_eq!(text.runs[0].style.stroke, solid);
    }
}

#[test]
fn mirrored_conic_text_aspect_field_uses_visible_runs_or_insertion_style() {
    let solid = Paint::solid(Color::WHITE);
    for empty in [false, true] {
        let mut s = session();
        let id = white_and_purple_text(&mut s);
        s.select_tool("selection", Default::default()).unwrap();
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("paint.setFill", &json!({"gradient": {"kind": "conic", "start": [70, 130], "end": [170, 130], "aspect": -50}})).unwrap();
        s.edit("Text fixture", |doc, _| {
            let NodeKind::Text(text) = &mut doc.node_mut(id).unwrap().kind else { panic!("expected text") };
            text.runs[1].text.clear();
            text.runs[1].style.fill = solid.clone();
            if empty {
                text.runs[0].text.clear();
            }
            Ok(())
        })
        .unwrap();
        let (_, before) = node(&s, id).proxy_gradient(false, None).unwrap();
        s.execute("paint.editGradient", &json!({"aspect": -70})).unwrap();
        let n = node(&s, id);
        let (_, after) = n.proxy_gradient(false, None).unwrap();
        assert!(after.aspect < before.aspect, "the mirrored gradient grows for empty={empty}");
        let NodeKind::Text(text) = &n.kind else { panic!("expected text") };
        assert_eq!(text.runs[1].style.fill, solid);
    }
}

#[test]
fn freeform_draw_mode_edits_the_runs_that_supply_the_text_proxy() {
    use vectorcraft_color::{FreeformMode, Gradient, GradientKind, GradientPaint};

    let mut s = session();
    let t = white_and_purple_text(&mut s);
    s.select_tool("gradient", Default::default()).unwrap();
    s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
    let solid = Paint::solid(Color::WHITE);
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Freeform, Gradient::default().stops))));
    s.paint.fill = gradient.clone();
    for insertion in [false, true] {
        s.edit("Text fixture", |doc, _| {
            let NodeKind::Text(text) = &mut doc.node_mut(t).unwrap().kind else { panic!("expected text") };
            text.runs[0].text.clear();
            text.runs[0].style.fill = if insertion { gradient.clone() } else { solid.clone() };
            text.runs[1].text = if insertion { "" } else { "llo" }.into();
            text.runs[1].style.fill = if insertion { solid.clone() } else { gradient.clone() };
            Ok(())
        })
        .unwrap();
        s.execute("paint.editGradient", &json!({"mode": "lines"})).unwrap();
        let n = node(&s, t);
        assert_eq!(n.proxy_freeform(false, None).unwrap().0.mode, FreeformMode::Lines);
        let NodeKind::Text(text) = &n.kind else { panic!("expected text") };
        assert_eq!(text.runs[usize::from(insertion)].style.fill, solid);
    }
}

#[test]
fn freeform_point_and_line_commands_skip_empty_text_runs() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint};

    let mut s = session();
    let t = white_and_purple_text(&mut s);
    s.select_tool("selection", Default::default()).unwrap();
    s.execute("select.set", &json!({"ids": [t.0]})).unwrap();
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Freeform, Gradient::default().stops))));
    s.edit("Text fixture", |doc, _| {
        let NodeKind::Text(text) = &mut doc.node_mut(t).unwrap().kind else { panic!("expected text") };
        text.runs[1].style.fill = gradient;
        text.runs.swap(0, 1);
        Ok(())
    })
    .unwrap();
    let add = json!({"at": [20, 145]});
    let mixed = s.proxy_freeform(false).unwrap().0;
    assert!(s.execute("paint.freeform.addPoint", &add).is_err(), "a solid run containing characters still rejects the edit");
    assert_eq!(s.proxy_freeform(false).unwrap().0, mixed, "the failed edit rolls back the earlier run");
    s.edit("Text fixture", |doc, _| {
        let NodeKind::Text(text) = &mut doc.node_mut(t).unwrap().kind else { panic!("expected text") };
        text.runs[1].text.clear();
        Ok(())
    })
    .unwrap();
    let before = s.proxy_freeform(false).unwrap().0;
    let index = s.execute("paint.freeform.addPoint", &add).unwrap()["index"].clone();
    assert_eq!(s.proxy_freeform(false).unwrap().0.points.len(), before.points.len() + 1);
    s.execute("paint.freeform.addLine", &json!({"points": [0, index]})).unwrap();
    assert_eq!(s.proxy_freeform(false).unwrap().0.lines.len(), before.lines.len() + 1);
    s.execute("paint.freeform.deletePoint", &json!({"index": index})).unwrap();
    let after = s.proxy_freeform(false).unwrap().0;
    assert_eq!(after.points, before.points);
    assert_eq!(after.lines, before.lines);
    let n = node(&s, t);
    let NodeKind::Text(text) = &n.kind else { panic!("expected text") };
    assert_eq!(text.runs[1].style.fill, Paint::solid(Color::WHITE));
}

#[test]
fn live_paint_and_appearance_items_feed_recent_colours() {
    let mut s = session();
    let id = rect(&mut s);
    s.execute("appearance.setItem", &json!({"index": 0, "color": "#0a0b0c"})).unwrap();
    assert_eq!(hexes(&s)[0], "#0a0b0c");
    // Opacity alone doesn't change the recent colours.
    s.execute("appearance.setItem", &json!({"index": 0, "opacity": 50})).unwrap();
    assert_eq!(hexes(&s).len(), 1);
    s.execute("livePaint.make", &json!({"ids": [id.0]})).unwrap();
    let g = s.doc().unwrap().selection.objects[0];
    s.execute("livePaint.fill", &json!({"group": g.0, "point": [50, 30], "color": "#00ff00"})).unwrap();
    assert_eq!(hexes(&s)[0], "#00ff00");
}

#[test]
fn a_group_shows_its_contents_in_the_proxies() {
    let mut s = session();
    let a = rect(&mut s);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let b = rect(&mut s);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    // The group shows what the paint commands change: its contents' red fill, not mixed.
    assert_eq!(s.doc().unwrap().selection.len(), 1);
    assert_eq!(s.proxy_paints().0.color().unwrap().to_hex(), "#ff0000");
    assert_eq!(s.proxy_mixed(), (false, false));
    // Contents that differ make even a single selected group a "?" proxy.
    s.execute("paint.setFill", &json!({"color": "#00ff00", "ids": [b.0]})).unwrap();
    assert_eq!(s.execute("paint.proxies", &json!({})).unwrap()["fillMixed"], true);
    // An empty selection shows the defaults.
    s.execute("select.none", &json!({})).unwrap();
    assert_eq!(s.proxy_paints().0, s.paint.fill);
}

/// A targeted layer without an active Appearance row: the proxies show the paint of the layer's
/// editable art, which `paint.setFill` and `paint.editGradient` change, not that of a locked object
/// before it.
#[test]
fn a_targeted_layer_shows_its_editable_art_in_the_proxies() {
    let mut s = session();
    let locked = rect(&mut s);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let open = rect(&mut s);
    let stops = json!([{"offset": 0, "color": "#0000ff"}, {"offset": 1, "color": "#00ff00"}]);
    s.execute("paint.setFill", &json!({"gradient": {"stops": stops}})).unwrap();
    s.execute("object.lock", &json!({"ids": [locked.0]})).unwrap();
    let layer = s.doc().unwrap().doc.layers[0].id;
    s.execute("layer.target", &json!({"id": layer.0})).unwrap();
    assert_eq!(s.proxy_paints().0, node(&s, open).appearance.fill().unwrap().paint);
    assert_eq!(s.execute("paint.proxies", &json!({})).unwrap()["fill"], json!(s.proxy_paints().0));
    // A stop edit of the gradient shown changes the editable art's gradient and leaves the locked
    // object's red fill alone.
    let Paint::Gradient(g) = s.proxy_paints().0 else { panic!("the proxy shows the gradient") };
    let mut stops = vectorcraft_tools::params::stops_json(&g.gradient.stops);
    stops[0]["opacity"] = json!(0.3);
    s.execute("paint.editGradient", &json!({"stops": stops})).unwrap();
    let Paint::Gradient(edited) = node(&s, open).appearance.fill().unwrap().paint.clone() else { panic!("still a gradient") };
    assert!((edited.gradient.stops[0].opacity - 0.3).abs() < 1e-6, "{:?}", edited.gradient.stops);
    assert_eq!(edited.gradient.stops[1].color.to_hex(), "#00ff00");
    assert_eq!(node(&s, locked).appearance.fill().unwrap().paint.color().unwrap().to_hex(), "#ff0000");
}

/// The top fill and top stroke of object `id`.
fn paints(s: &Session, id: NodeId) -> (Paint, Paint, f64) {
    let n = node(s, id);
    (n.appearance.fill_paint(), n.appearance.stroke_paint(), n.appearance.stroke().map_or(0.0, |st| st.width))
}

/// Apply Fill to Stroke gives each selected object a stroke of its own fill, not the first
/// object's; Apply Stroke to Fill does the other way (#5530). A stroke that had no paint and no
/// width gets the 1 pt Swap Fill and Stroke gives it, and the paint copied from stays.
#[test]
fn each_object_copies_its_own_paint_onto_the_other() {
    let mut s = session();
    let (a, b) = (rect(&mut s), rect(&mut s));
    for (id, hex) in [(a, "#ff0000"), (b, "#0080ff")] {
        s.execute("paint.setFill", &json!({"ids": [id.0], "color": hex})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [id.0], "none": true})).unwrap();
        s.execute("stroke.set", &json!({"ids": [id.0], "weight": 0})).unwrap();
    }
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let r = s.execute("addon.color.fillToStroke", &json!({})).unwrap();
    assert_eq!(r["objects"], 2);
    for (id, hex) in [(a, "#ff0000"), (b, "#0080ff")] {
        let (fill, stroke, width) = paints(&s, id);
        assert_eq!(fill.color().unwrap().to_hex(), hex, "the fill stays");
        assert_eq!(stroke, fill, "the stroke is the object's own fill");
        assert!(width > 0.0, "and shows: {width}");
    }
    s.execute("paint.setStroke", &json!({"ids": [a.0], "color": "#00ff00"})).unwrap();
    s.execute("addon.color.strokeToFill", &json!({"ids": [a.0]})).unwrap();
    let (fill, stroke, _) = paints(&s, a);
    assert_eq!((fill.color().unwrap().to_hex(), stroke.color().unwrap().to_hex()), ("#00ff00".into(), "#00ff00".into()));
    assert_eq!(paints(&s, b).0.color().unwrap().to_hex(), "#0080ff", "an object not aimed at is left alone");
}

/// A global swatch at a tint stays linked at that tint, and a gradient keeps its stops and
/// placement: the paint is copied as it is.
#[test]
fn a_linked_swatch_and_a_gradient_copy_as_they_are() {
    let mut s = session();
    let a = rect(&mut s);
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#c82828", "global": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [a.0], "swatch": "Ink", "tint": 40})).unwrap();
    s.execute("addon.color.fillToStroke", &json!({"ids": [a.0]})).unwrap();
    let (fill, stroke, _) = paints(&s, a);
    assert!(matches!(&stroke, Paint::Solid { swatch: Some(name), .. } if name == "Ink"), "{stroke:?}");
    assert_eq!(stroke, fill);
    let g = json!({"gradient": {"kind": "linear", "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}], "angle": 30}});
    let mut q = g.clone();
    q["ids"] = json!([a.0]);
    s.execute("paint.setFill", &q).unwrap();
    s.execute("addon.color.fillToStroke", &json!({"ids": [a.0]})).unwrap();
    let (fill, stroke, _) = paints(&s, a);
    assert!(matches!(stroke, Paint::Gradient { .. }), "{stroke:?}");
    assert_eq!(stroke, fill, "the same stops and placement");
}

/// None copies as None, as Swap moves it; `skipNone` leaves an object whose source is None alone.
#[test]
fn none_copies_unless_skipped() {
    let mut s = session();
    let (a, b) = (rect(&mut s), rect(&mut s));
    s.execute("paint.setFill", &json!({"ids": [a.0], "none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [a.0, b.0], "color": "#123456"})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [b.0], "color": "#ff8000"})).unwrap();
    let r = s.execute("addon.color.fillToStroke", &json!({"ids": [a.0, b.0], "skipNone": true})).unwrap();
    assert_eq!(r["objects"], 1, "only the object with a fill changed");
    assert_eq!(paints(&s, a).1.color().unwrap().to_hex(), "#123456", "skipped: its stroke stays");
    assert_eq!(paints(&s, b).1.color().unwrap().to_hex(), "#ff8000");
    s.execute("addon.color.fillToStroke", &json!({"ids": [a.0]})).unwrap();
    assert!(paints(&s, a).1.is_none(), "without skipNone, no fill gives no stroke");
}

/// The objects inside a group each copy their own paint, as for Swap Fill and Stroke.
#[test]
fn a_groups_members_each_copy_their_own() {
    let mut s = session();
    let (a, b) = (rect(&mut s), rect(&mut s));
    s.execute("paint.setFill", &json!({"ids": [a.0], "color": "#ff0000"})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [b.0], "color": "#00ff00"})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    s.execute("addon.color.fillToStroke", &json!({})).unwrap();
    assert_eq!(paints(&s, a).1.color().unwrap().to_hex(), "#ff0000");
    assert_eq!(paints(&s, b).1.color().unwrap().to_hex(), "#00ff00");
}

/// Type: each run's stroke takes its own fill, so multi-colour text keeps its colours.
#[test]
fn each_text_run_copies_its_own_fill() {
    let mut s = session();
    let id = NodeId(s.execute("text.create", &json!({"x": 10, "y": 50, "text": "Hi"})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": "#aa0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [id.0], "none": true})).unwrap();
    s.execute("addon.color.fillToStroke", &json!({"ids": [id.0]})).unwrap();
    let NodeKind::Text(t) = &node(&s, id).kind else { panic!("not text") };
    for r in &t.runs {
        assert_eq!(r.style.stroke, r.style.fill, "{:?}", r.text);
        assert!(r.style.stroke_width > 0.0, "a painted stroke is visible");
    }
}

/// One undo step each; when nothing changes, none, and the document stays unmodified. Bad
/// parameters change nothing, not even the defaults.
#[test]
fn one_undo_step_none_when_nothing_changes_and_bad_params_change_nothing() {
    let mut s = session();
    let id = rect(&mut s);
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [id.0], "color": "#ff0000"})).unwrap();
    select_with_a_step_to_redo(&mut s, &[id]);
    let before = history(&s);
    s.execute("addon.color.fillToStroke", &json!({})).unwrap();
    s.execute("addon.color.strokeToFill", &json!({})).unwrap();
    assert_eq!(history(&s), before, "the paints were already the same");
    s.execute("paint.setStroke", &json!({"ids": [id.0], "color": "#0000ff"})).unwrap();
    let before = history(&s);
    s.execute("addon.color.fillToStroke", &json!({})).unwrap();
    assert_eq!(history(&s), (before.0 + 1, 0, true), "one step");
    assert_eq!(s.doc().unwrap().history.undo.last().map(|e| e.label.as_str()), Some("Apply Fill to Stroke"));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(paints(&s, id).1.color().unwrap().to_hex(), "#0000ff");
    let defaults = (s.paint.fill.clone(), s.paint.stroke.clone());
    for (cmd, p) in [("addon.color.fillToStroke", json!({"ids": "not an array"})), ("addon.color.strokeToFill", json!({"skipNone": "yes"}))] {
        assert!(s.execute(cmd, &p).is_err(), "{cmd} {p}");
    }
    assert_eq!((s.paint.fill.clone(), s.paint.stroke.clone()), defaults, "the defaults are as they were");
}

/// With nothing selected the defaults for new art change the same way: the default stroke takes
/// the default fill, with the weight Swap gives a stroke that had none.
#[test]
fn with_nothing_selected_the_defaults_take_it() {
    let mut s = session();
    s.execute("select.set", &json!({"ids": []})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#336699"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let r = s.execute("addon.color.fillToStroke", &json!({})).unwrap();
    assert_eq!(r["objects"], 0);
    assert_eq!(s.paint.stroke, s.paint.fill);
    assert!(s.paint.stroke_width > 0.0);
    s.execute("paint.setStroke", &json!({"color": "#ff00ff"})).unwrap();
    s.execute("addon.color.strokeToFill", &json!({})).unwrap();
    assert_eq!(s.paint.fill.color().unwrap().to_hex(), "#ff00ff");
}

/// Copying None onto an item the object doesn't have adds nothing: with no fill and no stroke
/// item at all, neither command records an undo step or touches the object.
#[test]
fn copying_none_onto_a_missing_item_changes_nothing() {
    let mut s = session();
    let id = rect(&mut s);
    s.edit("No paint items", |d, _| {
        d.node_mut(id).unwrap().appearance.items.clear();
        Ok(())
    })
    .unwrap();
    assert_eq!((paints(&s, id).0, paints(&s, id).1), (Paint::None, Paint::None));
    select_with_a_step_to_redo(&mut s, &[id]);
    let (before, art) = (history(&s), node(&s, id));
    for cmd in ["addon.color.fillToStroke", "addon.color.strokeToFill"] {
        assert_eq!(s.execute(cmd, &json!({})).unwrap()["objects"], 0, "{cmd}");
        assert_eq!(history(&s), before, "{cmd}: no undo step");
        assert_eq!(node(&s, id), art, "{cmd}: no item added");
    }
}

/// A graph's series and its labels keep the copied paint when the graph is drawn again: the
/// graph takes it in the same undo step, as it does from paint.setFill.
#[test]
fn a_graph_series_and_its_labels_keep_the_copied_paint_when_drawn_again() {
    let mut s = session();
    let csv = ",2024,2025\nQ1,3,2\nQ2,5,4";
    let g = NodeId(
        s.execute("graph.create", &json!({"type": "column", "x": 100, "y": 100, "width": 300, "height": 200, "csv": csv})).unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    let series = |s: &Session| node(s, g).children().unwrap().iter().find(|c| c.extras().series_index == Some(0)).unwrap().clone();
    let label = |s: &Session| {
        let axes = node(s, g).children().unwrap().iter().find(|c| c.name.as_deref() == Some("Axes")).unwrap().clone();
        axes.children().unwrap().iter().find(|c| matches!(&c.kind, NodeKind::Text(t) if t.plain_text() == "4")).unwrap().clone()
    };
    let sid = series(&s).id;
    s.execute("paint.setFill", &json!({"ids": [sid.0], "color": "#12ab34"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [sid.0], "none": true})).unwrap();
    let lid = label(&s).id;
    s.execute("paint.setFill", &json!({"ids": [lid.0], "color": "#e8573f"})).unwrap();
    let steps = s.doc().unwrap().history.undo.len();
    s.execute("addon.color.fillToStroke", &json!({"ids": [sid.0, lid.0]})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "one step");
    let kept = s.doc().unwrap().doc.node(g).unwrap().extras().graph.as_deref().unwrap().clone();
    assert_eq!(kept.series_paints[0].stroke.as_ref().and_then(Paint::color).map(|c| c.to_hex()), Some("#12ab34".into()));
    assert_eq!(kept.label_styles.values.as_ref().and_then(|st| st.stroke.color()).map(|c| c.to_hex()), Some("#e8573f".into()));
    s.execute("graph.setData", &json!({"id": g.0, "rows": [[1, 2], [3, 4]]})).unwrap();
    let marks = series(&s).children().unwrap().to_vec();
    let bars: Vec<_> = marks.iter().filter(|m| matches!(m.kind, NodeKind::Path { .. })).collect();
    assert!(!bars.is_empty());
    for m in bars {
        assert_eq!(m.appearance.stroke_paint().color().map(|c| c.to_hex()), Some("#12ab34".into()), "a redrawn mark keeps the stroke");
    }
    let redrawn = node(&s, g).children().unwrap().iter().find(|c| c.name.as_deref() == Some("Axes")).unwrap().clone();
    let text = redrawn.children().unwrap().iter().find_map(|c| if let NodeKind::Text(t) = &c.kind { Some(t.clone()) } else { None }).unwrap();
    assert_eq!(text.runs[0].style.stroke.color().map(|c| c.to_hex()), Some("#e8573f".into()), "a redrawn value label keeps the stroke");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let back = s.doc().unwrap().doc.node(g).unwrap().extras().graph.as_deref().unwrap().clone();
    assert!(
        back.series_paints[0].stroke.as_ref().is_none_or(|p| p.is_none()),
        "undo takes the graph's stroke back: {:?}",
        back.series_paints[0].stroke
    );
}

/// A series drawn with a marker design: its own marks copy their paint, but the design's art
/// keeps the design's paint, as paint.setFill leaves it (painting it would last only until the
/// graph is drawn again).
#[test]
fn a_marker_designs_art_in_a_series_keeps_its_paint() {
    let mut s = session();
    let r = s.execute("shape.rectangle", &json!({"x": 600, "y": 600, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [r], "color": "#0000ff"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [r], "none": true})).unwrap();
    s.execute("select.set", &json!({"ids": [r]})).unwrap();
    s.execute("graph.design", &json!({"new": "Square"})).unwrap();
    let csv = ",2024,2025\nQ1,3,2\nQ2,5,4";
    let g = NodeId(
        s.execute("graph.create", &json!({"type": "line", "x": 100, "y": 100, "width": 300, "height": 200, "csv": csv})).unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
    s.execute("graph.marker", &json!({"design": "Square"})).unwrap();
    let series = node(&s, g).children().unwrap().iter().find(|c| c.extras().series_index == Some(0)).unwrap().clone();
    // The design's paths sit in groups inside the series; its own marks are its direct children.
    let design_strokes = |s: &Session| {
        let grp = node(s, series.id);
        let mut out = vec![];
        for c in grp.children().unwrap() {
            if !matches!(c.kind, NodeKind::Path { .. }) {
                c.walk(&mut |n| {
                    if let NodeKind::Path { .. } = n.kind {
                        out.push(n.appearance.stroke_paint());
                    }
                });
            }
        }
        out
    };
    let before = design_strokes(&s);
    assert!(!before.is_empty(), "the series draws the design");
    s.execute("addon.color.fillToStroke", &json!({"ids": [series.id.0]})).unwrap();
    assert_eq!(design_strokes(&s), before, "the design's art keeps its paint");
}

/// Invert given a member of a compound path inverts the compound path's fill, which the member stands for.
#[test]
fn invert_of_a_compound_member_inverts_the_compound_path() {
    let mut s = session();
    let (a, b) = (rect(&mut s), rect(&mut s));
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    let comp = NodeId(s.execute("object.compoundPath.make", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"ids": [comp.0], "color": "#ff0000"})).unwrap();
    let member = node(&s, comp).children().into_iter().flatten().next().unwrap().id;
    s.execute("paint.invert", &json!({"ids": [member.0]})).unwrap();
    assert_eq!(node(&s, comp).appearance.fill_paint().color().unwrap().to_hex(), "#00ffff");
}
