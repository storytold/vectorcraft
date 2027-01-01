//! `color.contrast`: the WCAG 2 contrast of a color against the color behind the selection.

use serde_json::{Value, json};

use crate::*;

include!("../../../engine/src/tests/support/colorcontrast.rs");

#[test]
fn a_pair_just_under_aa_fails_it() {
    let mut s = Session::new();
    let r = s.execute("color.contrast", &json!({"color": "#fdc96e", "against": "#355f78"})).unwrap();
    assert!((ratio(&r) - 4.496).abs() < 1e-3, "{r}");
    assert_eq!(r["against"], "#355f78");
    assert_eq!(r["normalText"], json!({"aa": false, "aaa": false}));
    assert_eq!(r["largeText"], json!({"aa": true, "aaa": false}));
    assert_eq!(r["graphics"], json!({"aa": true}), "graphics have no AAA level");
    assert_eq!(vectorcraft_color::wcag::ratio_text(ratio(&r)), "4.49:1");
}

#[test]
fn black_on_white_is_21_and_grays_fall_either_side_of_aa() {
    let mut s = Session::new();
    let r = s.execute("color.contrast", &json!({"color": "#000000", "against": "#ffffff"})).unwrap();
    assert!((ratio(&r) - 21.0).abs() < 1e-6, "{r}");
    assert_eq!(r["normalText"], json!({"aa": true, "aaa": true}));
    let pass = s.execute("color.contrast", &json!({"color": "#767676", "against": "#ffffff"})).unwrap();
    assert!((ratio(&pass) - 4.542).abs() < 1e-3 && pass["normalText"]["aa"] == true, "{pass}");
    let fail = s.execute("color.contrast", &json!({"color": "#777777", "against": "#ffffff"})).unwrap();
    assert!((ratio(&fail) - 4.478).abs() < 1e-3 && fail["normalText"]["aa"] == false, "{fail}");
}

/// A gray of 118.6/255 measures 4.5036:1 on white, but the canvas paints it as #777777 (4.478:1),
/// so it fails AA for normal text, and the fix is a color that passes as painted.
#[test]
fn a_color_that_passes_only_before_8_bit_rounding_fails() {
    let mut s = Session::new();
    let gray = 118.6 / 255.0;
    let r = s.execute("color.contrast", &json!({"color": [gray, gray, gray], "against": "#ffffff"})).unwrap();
    assert!((ratio(&r) - 4.5036).abs() < 1e-3, "the unrounded ratio is answered: {r}");
    assert_eq!(r["normalText"], json!({"aa": false, "aaa": false}), "{r}");
    assert_eq!(r["largeText"], json!({"aa": true, "aaa": false}), "{r}");
    let fix = r["fix"]["aa"].clone();
    assert!(!fix.is_null(), "a fix is offered for the AA the color fails: {r}");
    let fixed = s.execute("color.contrast", &json!({"color": fix, "against": "#ffffff"})).unwrap();
    assert_eq!(fixed["normalText"]["aa"], true, "{fixed}");
}

#[test]
fn the_background_is_the_locked_art_behind_the_selected_type() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 160, "height": 80})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ffff00"})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    s.execute("text.create", &json!({"x": 60, "y": 70, "text": "Label", "size": 24, "color": "#000000"})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    assert_eq!(r["against"], "#ffff00", "{r}");
    let want = vectorcraft_color::wcag::contrast_ratio([0.0; 3], [1.0, 1.0, 0.0]);
    assert!((ratio(&r) - want).abs() < 1e-3, "{r}");
}

#[test]
fn contrast_reads_the_selected_automatic_point_of_a_wide_gradient() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 40, "width": 120, "height": 40})).unwrap();
    s.execute(
        "paint.setFill",
        &json!({"gradient": {"kind": "freeform", "stops": [
            {"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"},
        ]}}),
    )
    .unwrap();
    let fitted = s.proxy_freeform(false).unwrap().0;
    let first = fitted.points.first().unwrap().color;
    let selected = fitted.points.get(6).unwrap().color;
    assert_ne!(first, selected, "the test distinguishes fallback to the first point");
    s.execute("paint.freeform.selectPoint", &json!({"index": 6})).unwrap();

    let actual = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
    let expected = s.execute("color.contrast", &json!({"color": vectorcraft_tools::params::color_json(&selected), "against": "#ffffff"})).unwrap();
    assert!((ratio(&actual) - ratio(&expected)).abs() < 1e-2, "{actual} expected {expected}");
}

#[test]
fn characters_selected_by_the_type_tool_are_measured_alone() {
    let mut s = session();
    let r = s.execute("text.create", &json!({"x": 60, "y": 70, "text": "AABBCC", "size": 24, "color": "#ff0000"})).unwrap();
    let id = r["id"].as_u64().unwrap();
    let red = ratio(&s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap());
    let stops = json!([{"offset": 0, "color": "#0000ff"}, {"offset": 1, "color": "#000000"}]);
    let mut measured = |start: usize, paint: Value| {
        s.select_tool("type", Default::default()).unwrap();
        s.set_tool_option("textSelection", &json!({"editing": id, "anchor": start, "caret": start + 2}));
        s.execute("paint.setFill", &paint).unwrap();
        ratio(&s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap())
    };
    let blue = vectorcraft_color::wcag::contrast_ratio([0.0, 0.0, 1.0], [1.0; 3]);
    assert!((red - blue).abs() > 1.0);
    let gradient = measured(2, json!({"gradient": {"kind": "linear", "stops": stops}}));
    assert!((gradient - blue).abs() < 1e-3, "{gradient}");
    let solid = measured(4, json!({"color": "#0000ff"}));
    assert!((solid - blue).abs() < 1e-3, "{solid}");
}

/// Characters of one color have no one answer when a Duotone recolors only those without a spot swatch, in a
/// selected range and in whole type.
#[test]
fn each_character_run_uses_its_own_spot_link() {
    let mut s = session();
    let r = s.execute("text.create", &json!({"x": 60, "y": 70, "text": "AABB", "size": 24, "color": "#000080"})).unwrap();
    let id = r["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#000080", "spot": true})).unwrap();
    let duotone = json!({"tones": [{"color": "#ffffff"}], "skipSpot": true});
    s.execute("effect.apply", &json!({"effect": "addon.color.duotone", "params": duotone})).unwrap();
    s.select_tool("type", Default::default()).unwrap();
    let select = |s: &mut Session, start: usize, end: usize| {
        s.set_tool_option("textSelection", &json!({"editing": id, "anchor": start, "caret": end}));
    };
    let against = json!({"against": "#ffffff"});
    select(&mut s, 0, 2);
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    let spot = ratio(&s.execute("color.contrast", &against).unwrap());
    select(&mut s, 2, 4);
    let process = ratio(&s.execute("color.contrast", &against).unwrap());
    assert!(spot > 10.0 && process < 1.1, "spot {spot}, process {process}");
    select(&mut s, 0, 4);
    let e = s.execute("color.contrast", &against).unwrap_err().to_string();
    assert!(e.contains("colors differ"), "{e}");
    s.select_tool("selection", Default::default()).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let e = s.execute("color.contrast", &against).unwrap_err().to_string();
    assert!(e.contains("colors differ"), "whole type: {e}");
}

#[test]
fn select_all_in_threaded_text_measures_every_frame() {
    let mut s = session();
    let r = s.execute("text.create", &json!({"x": 10, "y": 10, "text": "First frame ".repeat(20), "area": {"width": 100, "height": 40}})).unwrap();
    let a = r["id"].as_u64().unwrap();
    let r = s.execute("shape.rectangle", &json!({"x": 10, "y": 80, "width": 100, "height": 50})).unwrap();
    let b = r["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [a, b], "color": "#000000"})).unwrap();
    s.select_tool("type", Default::default()).unwrap();
    let select_all = |s: &mut Session| {
        s.set_tool_option("textSelection", &json!({"editing": b, "anchor": 0, "caret": 1}));
        s.set_tool_option("selectAll", &json!({"story": [a, b], "editing": b}));
    };
    select_all(&mut s);
    assert!(s.execute("color.contrast", &json!({"against": "#ffffff"})).is_ok());
    s.execute("transparency.set", &json!({"ids": [b], "opacity": 50})).unwrap();
    select_all(&mut s);
    let e = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap_err().to_string();
    assert!(e.contains("colors differ"), "{e}");
}

#[test]
fn a_translucent_fill_counts_at_the_opacity_it_is_drawn_with() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    assert_eq!(r["against"], "#ffffff", "the selected rectangle is hidden: the artboard's white shows");
    let gray = vectorcraft_color::wcag::contrast_ratio([0.5; 3], [1.0; 3]);
    assert!((ratio(&r) - gray).abs() < 1e-3, "{r}");
    // A given opacity replaces it, and a given color is drawn fully opaque.
    let full = s.execute("color.contrast", &json!({"opacity": 100})).unwrap();
    assert!((ratio(&full) - 21.0).abs() < 1e-3, "{full}");
    let given = s.execute("color.contrast", &json!({"color": "#000000"})).unwrap();
    assert!((ratio(&given) - 21.0).abs() < 1e-3, "{given}");
}

/// While the Live Paint Bucket is the active tool, the proxy shows the color it paints with, so the
/// selected objects' opacities and blend modes do not apply, and objects drawn differently are no
/// error.
#[test]
fn the_live_paint_bucket_color_is_measured_without_the_selections_drawing() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50, "blend": "multiply"})).unwrap();
    let selection = ratio(&s.execute("color.contrast", &json!({})).unwrap());
    s.select_tool("livePaintBucket", ViewInfo::default()).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    let bucket = s.execute("color.contrast", &json!({})).unwrap();
    assert!(ratio(&bucket) > selection, "the bucket's black is drawn opaque: {bucket} against {selection}");
    assert!((ratio(&bucket) - 21.0).abs() < 1e-3, "{bucket}");
    // A second selected object drawn at another opacity does not make the answer ambiguous.
    s.select_tool("selection", ViewInfo::default()).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    s.select_tool("livePaintBucket", ViewInfo::default()).unwrap();
    let both = s.execute("color.contrast", &json!({})).unwrap();
    assert!((ratio(&both) - ratio(&bucket)).abs() < 1e-3, "{both}");
}

#[test]
fn a_translucent_group_counts_for_the_art_inside_it() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let gray = vectorcraft_color::wcag::contrast_ratio([0.5; 3], [1.0; 3]);
    assert!((ratio(&r) - gray).abs() < 1e-3, "the group draws the black at 50 %: {r}");
}

#[test]
fn a_blend_mode_counts_as_it_draws_over_the_background() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 160, "height": 160})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    s.execute("transparency.set", &json!({"blend": "multiply"})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    assert_eq!(r["against"], "#ff0000", "{r}");
    assert!((ratio(&r) - 1.0).abs() < 1e-3, "white multiplied over red draws red: {r}");
    // A group's blend mode counts for the art inside it, and a given color draws in Normal mode.
    s.execute("transparency.set", &json!({"blend": "normal"})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("transparency.set", &json!({"blend": "multiply"})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    assert!((ratio(&r) - 1.0).abs() < 1e-3, "{r}");
    let given = s.execute("color.contrast", &json!({"color": "#ffffff"})).unwrap();
    let want = vectorcraft_color::wcag::contrast_ratio([1.0; 3], [1.0, 0.0, 0.0]);
    assert!((ratio(&given) - want).abs() < 1e-3, "{given}");
}

/// A selected blue square at (50, 50) over locked red art, with its fill row's blend mode set to
/// `row`.
fn blended_over_red(row: &str) -> Session {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 160, "height": 160})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#4080c0"})).unwrap();
    s.execute("transparency.set", &json!({"item": fill_index(&s), "blend": row})).unwrap();
    s
}

/// The index of the selected object's fill row.
fn fill_index(s: &Session) -> usize {
    let st = s.active().unwrap();
    let n = st.doc.node(st.selection.objects[0]).unwrap();
    n.appearance.items.iter().position(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(_))).unwrap()
}

/// The contrast against red of the color the canvas draws at the square's center.
fn drawn_ratio(s: &Session) -> f64 {
    let doc = &s.doc().unwrap().doc;
    let img = vectorcraft_render::Renderer::new().render_region(doc, craft_geom::Rect::new(99.0, 99.0, 101.0, 101.0), 1.0, true);
    let p = img.pixel(1, 1);
    vectorcraft_color::wcag::contrast_ratio([p[0], p[1], p[2]].map(|v| f32::from(v) / 255.0), [1.0, 0.0, 0.0])
}

#[test]
fn nested_blend_modes_count_as_the_canvas_draws_them() {
    let mut s = blended_over_red("multiply");
    s.execute("transparency.set", &json!({"item": null, "blend": "screen"})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    assert_eq!(r["against"], "#ff0000", "{r}");
    let drawn = drawn_ratio(&s);
    assert!((ratio(&r) - drawn).abs() < 0.02, "the fill multiplies, then the object screens: {r} against {drawn}");
    // A translucent row and object: the canvas takes the backdrop back out of a group that blends
    // through before it blends the group, so the opacities multiply over the nested modes.
    s.execute("transparency.set", &json!({"item": fill_index(&s), "opacity": 50})).unwrap();
    s.execute("transparency.set", &json!({"item": null, "blend": "overlay", "opacity": 70})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let drawn = drawn_ratio(&s);
    assert!((ratio(&r) - drawn).abs() < 0.02, "{r} against {drawn}");
    s.execute("transparency.set", &json!({"item": null, "opacity": 100})).unwrap();
    // Grouped, the group's mode blends the result again.
    s.execute("transparency.set", &json!({"item": null, "blend": "normal"})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("transparency.set", &json!({"blend": "difference"})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let drawn = drawn_ratio(&s);
    assert!((ratio(&r) - drawn).abs() < 0.02, "{r} against {drawn}");
}

/// In a 50 % group, a black square over a white one draws black over the black outside: the group's
/// opacity applies to the white behind the square once, not again over it.
#[test]
fn a_translucent_group_draws_the_art_behind_the_object_once() {
    let mut s = session();
    let id = |v: Value| vectorcraft_doc::NodeId(v["id"].as_u64().unwrap());
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 160, "height": 160})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    let white = id(s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 120, "height": 120})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    let black = id(s.execute("shape.rectangle", &json!({"x": 60, "y": 60, "width": 80, "height": 80})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("object.group", &json!({"ids": [white.0, black.0]})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    s.active_mut().unwrap().selection.objects = vec![black];
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let img = vectorcraft_render::Renderer::new().render_region(doc, craft_geom::Rect::new(99.0, 99.0, 101.0, 101.0), 1.0, true);
    let p = img.pixel(1, 1);
    let behind = vectorcraft_color::Color::from_hex(r["against"].as_str().unwrap()).unwrap().to_rgb_uncalibrated();
    let drawn = vectorcraft_color::wcag::contrast_ratio([p[0], p[1], p[2]].map(|v| f32::from(v) / 255.0), behind);
    assert!(p[0] < 3, "the canvas draws black: {p:?}");
    assert!((ratio(&r) - drawn).abs() < 0.02, "{r} against {drawn}");
}

/// The pixel the canvas draws at (100, 100), and its contrast against the answer's `against`.
fn canvas_ratio(s: &Session, r: &Value) -> ([u8; 4], f64) {
    let doc = &s.doc().unwrap().doc;
    let opts = vectorcraft_render::RenderOptions {
        background: Some([255; 4]),
        rich_black: s.prefs.black_on_screen == "rich",
        skip_templates: true,
        ..Default::default()
    };
    let img = vectorcraft_render::Renderer::new().render_region_with(doc, craft_geom::Rect::new(99.0, 99.0, 101.0, 101.0), 1.0, &opts);
    let p = img.pixel(1, 1);
    let behind = vectorcraft_color::Color::from_hex(r["against"].as_str().unwrap()).unwrap().to_rgb_uncalibrated();
    (p, vectorcraft_color::wcag::contrast_ratio([p[0], p[1], p[2]].map(|v| f32::from(v) / 255.0), behind))
}

/// A selected white Multiply square over a white one in a 50 % group over black: the square
/// multiplies with the white inside the group, and the group's opacity applies once.
#[test]
fn a_blend_mode_in_a_translucent_group_blends_with_the_art_inside_it() {
    let mut s = session();
    let id = |v: Value| vectorcraft_doc::NodeId(v["id"].as_u64().unwrap());
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 160, "height": 160})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    let back = id(s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 120, "height": 120})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    let square = id(s.execute("shape.rectangle", &json!({"x": 60, "y": 60, "width": 80, "height": 80})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    s.execute("transparency.set", &json!({"blend": "multiply"})).unwrap();
    s.execute("object.group", &json!({"ids": [back.0, square.0]})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    s.active_mut().unwrap().selection.objects = vec![square];
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let (p, drawn) = canvas_ratio(&s, &r);
    assert!((i32::from(p[0]) - 128).abs() < 3, "the canvas draws half gray: {p:?}");
    assert!((ratio(&r) - drawn).abs() < 0.02, "{r} against {drawn}");
}

/// In a dynamic symbol instance whose art is a 50 % group of a black square over a white one, over
/// black, the picked black square draws over the black outside the group, not over the group's
/// white.
#[test]
fn a_picked_symbol_object_in_a_translucent_group_of_the_art_draws_over_what_is_outside_it() {
    let mut s = session();
    let id = |v: Value| vectorcraft_doc::NodeId(v["id"].as_u64().unwrap());
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 160, "height": 160})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    let white = id(s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 120, "height": 120})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    let black = id(s.execute("shape.rectangle", &json!({"x": 60, "y": 60, "width": 80, "height": 80})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    let group = id(s.execute("object.group", &json!({"ids": [white.0, black.0]})).unwrap());
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    let inst = id(s.execute("symbol.new", &json!({"name": "Pair", "ids": [group.0], "type": "dynamic"})).unwrap());
    let doc = &s.doc().unwrap().doc;
    let art = &doc.symbols.iter().find(|x| x.name == "Pair").unwrap().art;
    let path = if vectorcraft_doc::symbol_overrides::part(art, &[0, 1]).is_some() { vec![0, 1] } else { vec![1] };
    let st = s.active_mut().unwrap();
    st.selection.objects = vec![inst];
    st.selection.symbol_part = Some(vectorcraft_doc::SymbolPart { instance: inst, path });
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let (p, drawn) = canvas_ratio(&s, &r);
    assert!(p[0] < 3, "the canvas draws black: {p:?}");
    assert!((ratio(&r) - drawn).abs() < 0.02, "{r} against {drawn}");
}

/// As above with the group's 50 % set by the instance instead of the symbol, and the picked black
/// square itself at 50 %: the square draws over the group's white, read with the instance's
/// opacity for the group taken out, then the group's 50 % applies once over the black outside.
#[test]
fn an_instances_opacity_for_a_group_of_its_art_applies_once() {
    let mut s = session();
    let id = |v: Value| vectorcraft_doc::NodeId(v["id"].as_u64().unwrap());
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 160, "height": 160})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    let white = id(s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 120, "height": 120})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    let black = id(s.execute("shape.rectangle", &json!({"x": 60, "y": 60, "width": 80, "height": 80})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    let group = id(s.execute("object.group", &json!({"ids": [white.0, black.0]})).unwrap());
    let inst = id(s.execute("symbol.new", &json!({"name": "Pair", "ids": [group.0], "type": "dynamic"})).unwrap());
    let doc = &s.doc().unwrap().doc;
    let art = &doc.symbols.iter().find(|x| x.name == "Pair").unwrap().art;
    let path = if vectorcraft_doc::symbol_overrides::part(art, &[0, 1]).is_some() { vec![0, 1] } else { vec![1] };
    let st = s.active_mut().unwrap();
    let n = std::sync::Arc::make_mut(&mut st.doc).node_mut(inst).unwrap();
    let over = vectorcraft_doc::SymbolOverride { path: path[..path.len() - 1].to_vec(), opacity: Some(0.5), ..Default::default() };
    n.extras_mut().symbol_overrides = vec![over];
    st.selection.objects = vec![inst];
    st.selection.symbol_part = Some(vectorcraft_doc::SymbolPart { instance: inst, path });
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let (p, drawn) = canvas_ratio(&s, &r);
    assert!((i32::from(p[0]) - 64).abs() < 3, "the canvas draws a quarter gray: {p:?}");
    assert!((ratio(&r) - drawn).abs() < 0.02, "{r} against {drawn}");
}

/// A selected 50 % black square in a 50 % group, over a 50 % white square, all in a Difference group
/// over gray: the inner group's opacity applies to the black square only, and the white beside the
/// inner group counts once in the alpha the Difference group takes the gray back out by.
#[test]
fn a_groups_opacity_leaves_out_the_art_beside_it_in_a_blending_group() {
    let mut s = session();
    let id = |v: Value| vectorcraft_doc::NodeId(v["id"].as_u64().unwrap());
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 160, "height": 160})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#8c8c8c"})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    let white = id(s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 120, "height": 120})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    let black = id(s.execute("shape.rectangle", &json!({"x": 60, "y": 60, "width": 80, "height": 80})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    let inner = id(s.execute("object.group", &json!({"ids": [black.0]})).unwrap());
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    s.execute("object.group", &json!({"ids": [white.0, inner.0]})).unwrap();
    s.execute("transparency.set", &json!({"blend": "difference"})).unwrap();
    s.active_mut().unwrap().selection.objects = vec![black];
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let (p, drawn) = canvas_ratio(&s, &r);
    // The canvas pixel is rounded to 8 bits, which moves this dark gray's ratio by up to 0.04; with
    // the white counted twice the answer is 3.15.
    assert!((ratio(&r) - drawn).abs() < 0.05, "{r} against {drawn} ({p:?})");
}

/// An object that isolates its blending, with a white Multiply fill over a blue one, over red: the
/// white multiplies with the blue row below it.
#[test]
fn a_row_in_an_isolating_object_blends_with_the_rows_below_it() {
    let mut s = blended_over_red("normal");
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    s.execute("appearance.addFill", &json!({})).unwrap();
    let st = s.active().unwrap();
    let items = &st.doc.node(st.selection.objects[0]).unwrap().appearance.items;
    let top = items.iter().rposition(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(_))).unwrap();
    s.execute("appearance.setItem", &json!({"index": top, "color": "#ffffff", "blend": "multiply"})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    s.execute("transparency.set", &json!({"item": null, "isolate": true})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let (p, drawn) = canvas_ratio(&s, &r);
    assert!(p[0] < 3 && p[2] > 252, "the canvas draws blue: {p:?}");
    assert!((ratio(&r) - drawn).abs() < 0.02, "{r} against {drawn}");
}

/// An object that isolates its blending, in a Screen group over black: a 50 % white fill over an
/// opaque white one composites to opaque white inside the object, so the group screens opaque
/// white. With the lower fill removed, the object holds the white at 50 %.
#[test]
fn an_isolating_object_in_a_blending_group_carries_the_alpha_of_its_composite() {
    let mut s = session();
    let id = |v: Value| vectorcraft_doc::NodeId(v["id"].as_u64().unwrap());
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 160, "height": 160})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    let square = id(s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    s.execute("appearance.addFill", &json!({})).unwrap();
    let st = s.active().unwrap();
    let items = &st.doc.node(square).unwrap().appearance.items;
    let top = items.iter().rposition(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(_))).unwrap();
    let lower = items.iter().position(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(_))).unwrap();
    s.execute("appearance.setItem", &json!({"index": top, "color": "#ffffff", "opacity": 50})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    s.execute("transparency.set", &json!({"item": null, "isolate": true})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("transparency.set", &json!({"blend": "screen"})).unwrap();
    s.active_mut().unwrap().selection.objects = vec![square];
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let (p, drawn) = canvas_ratio(&s, &r);
    assert!(p[0] > 252 && p[1] > 252 && p[2] > 252, "the canvas draws white: {p:?}");
    assert!((ratio(&r) - drawn).abs() < 0.02, "{r} against {drawn}");
    assert_eq!(r["normalText"], json!({"aa": true, "aaa": true}), "{r}");
    s.execute("appearance.removeItem", &json!({"index": lower})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let (p, drawn) = canvas_ratio(&s, &r);
    assert!((i32::from(p[0]) - 128).abs() < 3, "the canvas draws half gray: {p:?}");
    // The canvas pixel is rounded to 8 bits, which moves a ratio near half gray by up to 0.04.
    assert!((ratio(&r) - drawn).abs() < 0.05, "{r} against {drawn}");
}

/// A 50 % white fill over an opaque blue one draws over the blue, not over the red art behind it.
#[test]
fn a_translucent_row_draws_over_the_rows_below_it() {
    let mut s = blended_over_red("normal");
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    s.execute("appearance.addFill", &json!({})).unwrap();
    let st = s.active().unwrap();
    let items = &st.doc.node(st.selection.objects[0]).unwrap().appearance.items;
    let top = items.iter().rposition(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(_))).unwrap();
    s.execute("appearance.setItem", &json!({"index": top, "color": "#ffffff", "opacity": 50})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let (p, drawn) = canvas_ratio(&s, &r);
    assert!((i32::from(p[0]) - 128).abs() < 3 && p[2] > 252, "the canvas draws the white at 50 % over the blue: {p:?}");
    assert!((ratio(&r) - drawn).abs() < 0.02, "{r} against {drawn}");
}

/// A path's Normal fill row and type's character paint draw one black alike.
#[test]
fn a_normal_fill_row_and_type_of_one_color_leave_one_answer() {
    let mut s = session();
    let id = |v: Value| v["id"].as_u64().unwrap();
    let a = id(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    let t = id(s.execute("text.create", &json!({"x": 80, "y": 60, "text": "Label", "size": 24, "color": "#000000"})).unwrap());
    s.execute("select.set", &json!({"ids": [a, t]})).unwrap();
    let r = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
    assert!((ratio(&r) - 21.0).abs() < 1e-6, "{r}");
}

/// In a group that isolates its blending, a selected white Multiply square blends with the blue
/// art the group holds, and with nothing outside it.
#[test]
fn a_blend_mode_in_an_isolating_group_blends_with_the_art_inside_it_only() {
    let mut s = session();
    let id = |v: Value| vectorcraft_doc::NodeId(v["id"].as_u64().unwrap());
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 160, "height": 160})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    let back = id(s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 120, "height": 120})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    let square = id(s.execute("shape.rectangle", &json!({"x": 60, "y": 60, "width": 80, "height": 80})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    s.execute("transparency.set", &json!({"blend": "multiply"})).unwrap();
    s.execute("object.group", &json!({"ids": [back.0, square.0]})).unwrap();
    s.execute("transparency.set", &json!({"isolate": true})).unwrap();
    s.active_mut().unwrap().selection.objects = vec![square];
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let (p, drawn) = canvas_ratio(&s, &r);
    assert!(p[0] < 3 && p[2] > 252, "the canvas draws blue: {p:?}");
    assert!((ratio(&r) - drawn).abs() < 0.02, "{r} against {drawn}");
    // With the blue art out of the group, the square blends with nothing and draws white over red.
    s.execute("select.set", &json!({"ids": [back.0]})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    s.active_mut().unwrap().selection.objects = vec![square];
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let (p, drawn) = canvas_ratio(&s, &r);
    assert!(p[1] > 252, "the canvas draws white: {p:?}");
    assert!((ratio(&r) - drawn).abs() < 0.02, "{r} against {drawn}");
}

#[test]
fn template_layers_and_guides_are_left_out_of_the_background() {
    let mut s = session();
    let first = s.doc().unwrap().doc.layers[0].id;
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 160, "height": 160})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("layer.setProps", &json!({"id": first.0, "template": true})).unwrap();
    s.execute("layer.new", &json!({"top": true})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 120, "height": 120})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    s.execute("view.guides.make", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 60, "y": 60, "width": 80, "height": 80})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    assert_eq!(r["against"], "#ffffff", "the artboard, without the template's red or the guide: {r}");
}

/// A square of `side` points at (`at`, `at`) filled with `color`, in layer `layer`.
fn add_square(s: &mut Session, layer: NodeId, at: f64, side: f64, color: Color) -> NodeId {
    let d = Arc::make_mut(&mut s.active_mut().unwrap().doc);
    let rect = craft_geom::shapes::rectangle(craft_geom::Rect::new(at, at, at + side, at + side));
    let paint = vectorcraft_doc::Appearance::basic(Paint::solid(color), Paint::None, 0.0);
    let square = vectorcraft_doc::Node::path(d.alloc_id(), rect, paint);
    d.insert(Some(layer), usize::MAX, square).unwrap()
}

/// A sublayer of `layer` that holds a blue [`add_square`]: a template layer, or an ordinary one.
fn add_sublayer(s: &mut Session, layer: NodeId, template: bool, at: f64, side: f64) {
    let d = Arc::make_mut(&mut s.active_mut().unwrap().doc);
    let mut notes = vectorcraft_doc::Node::layer(d.alloc_id(), "Notes", vectorcraft_doc::LayerColor::Preset(1));
    if let NodeKind::Layer { template: is_template, .. } = &mut notes.kind {
        *is_template = template;
    }
    let notes = d.insert(Some(layer), usize::MAX, notes).unwrap();
    add_square(s, notes, at, side, Color::rgb(0.0, 0.0, 1.0));
}

/// A layer's own fill does not paint the shapes of its template sublayer, below or above the
/// selection. It paints those of an ordinary sublayer.
#[test]
fn a_layers_fill_leaves_its_template_sublayers_out_of_the_background() {
    for (above, template) in [(false, true), (false, false), (true, true), (true, false)] {
        let mut s = session();
        let first = s.doc().unwrap().doc.layers[0].id;
        let top = NodeId(s.execute("layer.new", &json!({"top": true})).unwrap()["id"].as_u64().unwrap());
        let (filled, art) = if above { (top, first) } else { (first, top) };
        let square = add_square(&mut s, art, 60.0, 80.0, Color::BLACK);
        add_sublayer(&mut s, filled, template, 20.0, 160.0);
        let st = s.active_mut().unwrap();
        Arc::make_mut(&mut st.doc).node_mut(filled).unwrap().appearance.set_fill(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        st.selection.objects = vec![square];
        let r = s.execute("color.contrast", &json!({}));
        match (above, template) {
            (_, true) => assert_eq!(r.unwrap()["against"], "#ffffff", "the artboard, above={above}"),
            (false, false) => assert_ne!(r.unwrap()["against"], "#ffffff", "an ordinary sublayer is background"),
            (true, false) => {
                let e = r.unwrap_err().to_string();
                assert!(e.contains("art above the selection"), "an ordinary sublayer covers the selection: {e}");
            }
        }
    }
}

/// The background of a targeted layer's row is read at the center of the art the row paints, which
/// a template sublayer is not part of. A layer that holds only a template sublayer is measured too.
#[test]
fn a_targeted_layer_row_is_measured_without_the_layers_template_sublayers() {
    // The center of the black square is (10, 10). The sublayer moves the center of both to (90, 90),
    // where nothing is drawn.
    for (art, template, against) in [(true, true, "#000000"), (true, false, "#ffffff"), (false, true, "#ffffff")] {
        let mut s = session();
        let layer = s.doc().unwrap().doc.layers[0].id;
        if art {
            add_square(&mut s, layer, 0.0, 20.0, Color::BLACK);
        }
        add_sublayer(&mut s, layer, template, 100.0, 80.0);
        s.execute("layer.target", &json!({"id": layer.0})).unwrap();
        s.execute("appearance.addFill", &json!({"id": layer.0})).unwrap();
        let row = s.active().unwrap().doc.node(layer).unwrap().appearance.items.len() - 1;
        s.execute("appearance.setItem", &json!({"id": layer.0, "index": row, "color": "#ff0000"})).unwrap();
        s.execute("appearance.setActiveItem", &json!({"index": row})).unwrap();
        Arc::make_mut(&mut s.active_mut().unwrap().doc).node_mut(layer).unwrap().appearance.set_contents_at(row);
        let r = s.execute("color.contrast", &json!({"against": "below"})).unwrap();
        assert_eq!(r["against"], against, "art={art}, template={template}: {r}");
    }
}

/// One freeform gradient on objects of different proportions places different numbers of points, so the selected point can
/// have another opacity in each: the color then has no one answer. The first point has one opacity in both.
#[test]
fn points_of_one_color_at_different_opacities_have_no_one_answer() {
    let mut s = session();
    let stops = json!([{"offset": 0, "color": "#000000"}, {"offset": 1, "color": "#000000", "opacity": 0.1}]);
    let shape = |s: &mut Session, x: u32, width: u32| {
        let id = s.execute("shape.rectangle", &json!({"x": x, "y": 20, "width": width, "height": 40})).unwrap()["id"].clone();
        s.execute("paint.setFill", &json!({"gradient": {"kind": "freeform", "stops": stops}})).unwrap();
        (id, s.proxy_freeform(false).unwrap().0.points[1].opacity)
    };
    let (square, few) = shape(&mut s, 10, 40);
    let (wide, many) = shape(&mut s, 60, 120);
    assert!(few < many, "{few}, {many}");
    s.execute("select.set", &json!({"ids": [square, wide]})).unwrap();
    s.execute("paint.freeform.selectPoint", &json!({"index": 1})).unwrap();
    let e = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap_err().to_string();
    assert!(e.contains("give `opacity`"), "{e}");
    for (index, params) in [(1, json!({"against": "#ffffff", "opacity": 100})), (0, json!({"against": "#ffffff"}))] {
        s.execute("paint.freeform.selectPoint", &json!({"index": index})).unwrap();
        let r = s.execute("color.contrast", &params).unwrap();
        assert!((ratio(&r) - 21.0).abs() < 1e-6, "point {index}: {r}");
    }
}

#[test]
fn objects_that_draw_one_color_differently_have_no_one_answer() {
    let mut s = session();
    let id = |v: Value| v["id"].as_u64().unwrap();
    let a = id(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap());
    let b = id(s.execute("shape.rectangle", &json!({"x": 80, "y": 20, "width": 40, "height": 40})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [a, b], "color": "#000000"})).unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let r = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
    assert!((ratio(&r) - 21.0).abs() < 1e-6, "{r}");
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let e = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap_err().to_string();
    assert!(e.contains("the selected objects' colors differ: give `opacity` or `color`"), "{e}");
    s.execute("color.contrast", &json!({"color": "#000000", "against": "#ffffff"})).unwrap();
    // A given opacity takes the place of the objects' own.
    let r = s.execute("color.contrast", &json!({"against": "#ffffff", "opacity": 100})).unwrap();
    assert!((ratio(&r) - 21.0).abs() < 1e-6, "{r}");
    // A blend mode that differs is not one a given opacity replaces.
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 100, "blend": "multiply"})).unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let e = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap_err().to_string();
    assert!(e.contains("the selected objects' colors differ: give `color`"), "{e}");
}

/// A 50 % white row over a blue row in an opaque object draws over the blue; an opaque white row in
/// a 50 % object draws over what is behind it, though both draw the white at 50 %.
#[test]
fn a_row_and_an_object_of_one_total_opacity_draw_differently_over_the_rows_below() {
    let mut s = session();
    let id = |v: Value| v["id"].as_u64().unwrap();
    let a = id(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    s.execute("appearance.addFill", &json!({})).unwrap();
    let st = s.active().unwrap();
    let items = &st.doc.node(st.selection.objects[0]).unwrap().appearance.items;
    let top = items.iter().rposition(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(_))).unwrap();
    s.execute("appearance.setItem", &json!({"index": top, "color": "#ffffff", "opacity": 50})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    let b = id(s.execute("shape.rectangle", &json!({"x": 80, "y": 20, "width": 40, "height": 40})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let e = s.execute("color.contrast", &json!({})).unwrap_err().to_string();
    assert!(e.contains("the selected objects' colors differ: give `opacity` or `color`"), "{e}");
    // A given background stands for the rows below, so both draw the white at 50 % over it.
    let r = s.execute("color.contrast", &json!({"against": "#000000"})).unwrap();
    let gray = vectorcraft_color::wcag::contrast_ratio([0.5; 3], [0.0; 3]);
    assert!((ratio(&r) - gray).abs() < 1e-3, "{r}");
}

/// Two squares with the same 50 % white top fill, one over an opaque black fill and one over an
/// opaque white one, draw the white over different rows: no one answer. Over the same lower fill
/// they leave one answer, also when one of them has a lower row with no paint.
#[test]
fn translucent_rows_over_different_lower_rows_have_no_one_answer() {
    let mut s = session();
    let id = |v: Value| v["id"].as_u64().unwrap();
    let square = |s: &mut Session, x: i32, lower: &str| {
        let n = id(s.execute("shape.rectangle", &json!({"x": x, "y": 50, "width": 50, "height": 100})).unwrap());
        s.execute("paint.setFill", &json!({"color": lower})).unwrap();
        s.execute("appearance.addFill", &json!({})).unwrap();
        let st = s.active().unwrap();
        let items = &st.doc.node(vectorcraft_doc::NodeId(n)).unwrap().appearance.items;
        let top = items.iter().rposition(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(_))).unwrap();
        s.execute("appearance.setItem", &json!({"index": top, "color": "#ffffff", "opacity": 50})).unwrap();
        s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
        n
    };
    let a = square(&mut s, 50, "#000000");
    let b = square(&mut s, 100, "#ffffff");
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let e = s.execute("color.contrast", &json!({})).unwrap_err().to_string();
    assert!(e.contains("the selected objects' colors differ"), "{e}");
    let c = square(&mut s, 150, "#000000");
    s.execute("select.set", &json!({"ids": [a, c]})).unwrap();
    s.execute("color.contrast", &json!({})).unwrap();
    // A row with no paint draws nothing, so it does not count among the rows below.
    s.execute("select.set", &json!({"ids": [c]})).unwrap();
    s.execute("appearance.addFill", &json!({})).unwrap();
    let st = s.active().unwrap();
    let items = &st.doc.node(vectorcraft_doc::NodeId(c)).unwrap().appearance.items;
    let fills: Vec<usize> = items.iter().enumerate().filter(|(_, i)| i.is_fill()).map(|(k, _)| k).collect();
    let (middle, top) = (fills[fills.len() - 2], fills[fills.len() - 1]);
    s.execute("appearance.setItem", &json!({"ids": [c], "index": top, "color": "#ffffff", "opacity": 50})).unwrap();
    s.execute("appearance.setItem", &json!({"ids": [c], "index": middle, "none": true})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    s.execute("select.set", &json!({"ids": [a, c]})).unwrap();
    s.execute("color.contrast", &json!({})).unwrap();
}

#[test]
fn a_selected_group_whose_objects_draw_one_color_differently_has_no_one_answer() {
    let mut s = session();
    let id = |v: Value| v["id"].as_u64().unwrap();
    let a = id(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap());
    let b = id(s.execute("shape.rectangle", &json!({"x": 80, "y": 20, "width": 40, "height": 40})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [a, b], "color": "#000000"})).unwrap();
    let g = id(s.execute("object.group", &json!({"ids": [a, b]})).unwrap());
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let r = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
    assert!((ratio(&r) - 21.0).abs() < 1e-6, "{r}");
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    s.execute("select.set", &json!({"ids": [g]})).unwrap();
    let e = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap_err().to_string();
    assert!(e.contains("the selected objects' colors differ: give `opacity` or `color`"), "{e}");
}

#[test]
fn a_hidden_object_in_a_selected_group_leaves_one_answer() {
    let id = |v: Value| v["id"].as_u64().unwrap();
    // The first and then the second object hidden: the hidden one is neither compared nor measured.
    for first in [false, true] {
        let mut s = session();
        let a = id(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap());
        let b = id(s.execute("shape.rectangle", &json!({"x": 80, "y": 20, "width": 40, "height": 40})).unwrap());
        s.execute("paint.setFill", &json!({"ids": [a, b], "color": "#000000"})).unwrap();
        let g = id(s.execute("object.group", &json!({"ids": [a, b]})).unwrap());
        s.execute("select.set", &json!({"ids": [if first { a } else { b }]})).unwrap();
        s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
        s.execute("object.hide", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [g]})).unwrap();
        let r = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
        assert!((ratio(&r) - 21.0).abs() < 1e-6, "first hidden {first}: {r}");
    }
}

#[test]
fn a_given_color_is_drawn_at_a_given_opacity() {
    let mut s = Session::new();
    let r = s.execute("color.contrast", &json!({"color": "#000000", "against": "#ffffff", "opacity": 50})).unwrap();
    let opaque = s.execute("color.contrast", &json!({"color": "#808080", "against": "#ffffff"})).unwrap();
    assert!((ratio(&r) - ratio(&opaque)).abs() < 0.05, "{r} {opaque}");
    assert!(ratio(&r) < 5.0, "{r}");
}

#[test]
fn an_opaque_group_around_one_of_the_objects_leaves_one_answer() {
    let mut s = session();
    let id = |v: Value| v["id"].as_u64().unwrap();
    let a = id(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap());
    let b = id(s.execute("shape.rectangle", &json!({"x": 80, "y": 20, "width": 40, "height": 40})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [a, b], "color": "#000000"})).unwrap();
    s.execute("object.group", &json!({"ids": [b]})).unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let r = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
    assert!((ratio(&r) - 21.0).abs() < 1e-6, "{r}");
}

#[test]
fn objects_in_two_groups_of_one_opacity_answer_against_a_given_color() {
    let mut s = session();
    let id = |v: Value| v["id"].as_u64().unwrap();
    let a = id(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap());
    let b = id(s.execute("shape.rectangle", &json!({"x": 80, "y": 20, "width": 40, "height": 40})).unwrap());
    s.execute("paint.setFill", &json!({"ids": [a, b], "color": "#000000"})).unwrap();
    for o in [a, b] {
        let g = id(s.execute("object.group", &json!({"ids": [o]})).unwrap());
        s.execute("select.set", &json!({"ids": [g]})).unwrap();
        s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    }
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
    // Sampled, each group is hidden in turn to read what is outside it, so the two differ.
    let e = s.execute("color.contrast", &json!({})).unwrap_err().to_string();
    assert!(e.contains("the selected objects' colors differ: give `opacity` or `color`"), "{e}");
}

#[test]
fn a_hidden_fill_row_has_no_color_to_measure() {
    let mut s = blended_over_red("normal");
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("appearance.setItem", &json!({"index": fill_index(&s), "visible": false})).unwrap();
    let e = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap_err().to_string();
    assert!(e.contains("the active fill or stroke is hidden: give `color`"), "{e}");
    let given = s.execute("color.contrast", &json!({"color": "#000000", "against": "#ffffff"})).unwrap();
    assert!((ratio(&given) - 21.0).abs() < 1e-6, "{given}");
}

/// An opacity mask on the object, or on a group around it, sets how much of the color shows at each
/// point, so the color has no one opacity to measure; a disabled mask draws nothing.
#[test]
fn a_color_drawn_through_an_opacity_mask_has_no_one_answer() {
    let mut s = session();
    let rect = |s: &mut Session, color: &str| {
        let id = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"color": color, "ids": [id]})).unwrap();
        id
    };
    let masked = |s: &mut Session, owner: u64, color: &str| {
        let m = rect(s, color);
        s.execute("select.set", &json!({"ids": [owner, m]})).unwrap();
        s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [owner]})).unwrap();
    };
    let black = rect(&mut s, "#000000");
    masked(&mut s, black, "#000000");
    let e = s.execute("color.contrast", &json!({})).unwrap_err().to_string();
    assert!(e.contains("drawn through an opacity mask: give `color`"), "{e}");
    let e = s.execute("color.contrast", &json!({"against": "#ffffff", "opacity": 100})).unwrap_err().to_string();
    assert!(e.contains("drawn through an opacity mask"), "{e}");
    let given = s.execute("color.contrast", &json!({"color": "#000000", "against": "#ffffff"})).unwrap();
    assert!((ratio(&given) - 21.0).abs() < 1e-6, "{given}");
    s.execute("transparency.disableOpacityMask", &json!({})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    assert!((ratio(&r) - 21.0).abs() < 1e-3, "a disabled mask leaves the black as it is: {r}");
    // A group's mask counts for the objects inside it.
    let mut s = session();
    let inner = rect(&mut s, "#000000");
    let group = s.execute("object.group", &json!({"ids": [inner]})).unwrap()["id"].as_u64().unwrap();
    masked(&mut s, group, "#000000");
    s.execute("select.set", &json!({"ids": [inner]})).unwrap();
    let e = s.execute("color.contrast", &json!({})).unwrap_err().to_string();
    assert!(e.contains("drawn through an opacity mask"), "{e}");
}

/// A background sampled across an edge averages two colors; the answer's `against` is exactly the
/// background the ratio used, so giving it back answers the same ratio.
#[test]
fn the_background_written_back_answers_the_same_ratio() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 80.3, "height": 160})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#2050a0"})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#808080"})).unwrap();
    let below = s.execute("color.contrast", &json!({})).unwrap();
    let hex = below["against"].as_str().unwrap();
    assert!(hex != "#ffffff" && hex != "#2050a0", "the sample straddles the edge: {below}");
    let given = s.execute("color.contrast", &json!({"against": hex})).unwrap();
    assert!((ratio(&below) - ratio(&given)).abs() < 1e-6, "{below} {given}");
}

/// In a 50 % group, a selected black square over a red one draws over the white outside the group,
/// while a given background stands for the art below every level, so giving the answer's `against`
/// back draws the black at 50 % over it instead.
#[test]
fn a_background_given_back_stands_for_the_art_outside_a_translucent_group() {
    let mut s = session();
    let id = |v: Value| vectorcraft_doc::NodeId(v["id"].as_u64().unwrap());
    let red = id(s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 120, "height": 120})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let black = id(s.execute("shape.rectangle", &json!({"x": 60, "y": 60, "width": 80, "height": 80})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("object.group", &json!({"ids": [red.0, black.0]})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    s.active_mut().unwrap().selection.objects = vec![black];
    let below = s.execute("color.contrast", &json!({})).unwrap();
    let (_, drawn) = canvas_ratio(&s, &below);
    assert!((ratio(&below) - drawn).abs() < 0.02, "{below} against {drawn}");
    let hex = below["against"].as_str().unwrap();
    let behind = vectorcraft_color::Color::from_hex(hex).unwrap().to_rgb_uncalibrated();
    let given = s.execute("color.contrast", &json!({"against": hex})).unwrap();
    let want = vectorcraft_color::wcag::contrast_ratio(vectorcraft_color::wcag::over([0.0; 3], 0.5, behind), behind);
    assert!((ratio(&given) - want).abs() < 1e-3, "{given}");
    assert!((ratio(&below) - ratio(&given)).abs() > 0.1, "{below} {given}");
}

#[test]
fn an_object_that_isolates_its_blending_draws_its_fill_as_it_is() {
    let mut s = blended_over_red("multiply");
    s.execute("transparency.set", &json!({"item": null, "isolate": true})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let drawn = drawn_ratio(&s);
    let own = vectorcraft_color::wcag::contrast_ratio(vectorcraft_color::Color::from_hex("#4080c0").unwrap().to_rgb_uncalibrated(), [1.0, 0.0, 0.0]);
    assert!((drawn - own).abs() < 0.02, "the canvas draws the fill unblended: {drawn} against {own}");
    assert!((ratio(&r) - drawn).abs() < 0.02, "{r} against {drawn}");
}

/// A dynamic symbol instance of a white square in front of a red one, at 50 % opacity, with its
/// white square picked.
fn picked_symbol_part() -> Session {
    let mut s = session();
    let id = |v: Value| vectorcraft_doc::NodeId(v["id"].as_u64().unwrap());
    let back = id(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 160, "height": 160})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let front = id(s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    let inst = id(s.execute("symbol.new", &json!({"name": "Pair", "ids": [back.0, front.0], "type": "dynamic"})).unwrap());
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    let st = s.active_mut().unwrap();
    st.selection.objects = vec![inst];
    st.selection.symbol_part = Some(vectorcraft_doc::SymbolPart { instance: inst, path: vec![1] });
    s
}

#[test]
fn a_picked_symbol_object_is_measured_against_the_rest_of_its_instance() {
    let mut s = picked_symbol_part();
    let r = s.execute("color.contrast", &json!({"opacity": 100})).unwrap();
    // The red square at 50 % over the artboard's white (#ff7f7f or #ff8080 as the renderer rounds
    // it), not the artboard alone.
    let hex = r["against"].as_str().unwrap();
    let gb = vectorcraft_color::Color::from_hex(hex).unwrap().to_rgb_uncalibrated();
    assert!(hex.starts_with("#ff") && (gb[1] - 0.5).abs() < 0.01 && (gb[2] - 0.5).abs() < 0.01, "{r}");
}

/// Black type on white under a 50% white rectangle draws gray: the rectangle is not the background
/// behind the type, and the type's color alone does not give the contrast it draws with.
#[test]
fn art_drawn_over_the_selection_is_an_error_where_the_background_is_read() {
    let mut s = session();
    let id = |v: Value| vectorcraft_doc::NodeId(v["id"].as_u64().unwrap());
    let text = id(s.execute("text.create", &json!({"x": 60, "y": 70, "text": "Label", "size": 24, "color": "#000000"})).unwrap());
    let select_text = |s: &mut Session| s.active_mut().unwrap().selection.objects = vec![text];
    // Art above the selection away from the point read leaves the answer.
    s.execute("shape.rectangle", &json!({"x": 150, "y": 150, "width": 20, "height": 20})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    select_text(&mut s);
    let r = s.execute("color.contrast", &json!({})).unwrap();
    assert!((ratio(&r) - 21.0).abs() < 1e-3, "{r}");
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 160, "height": 160})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    select_text(&mut s);
    let e = s.execute("color.contrast", &json!({})).unwrap_err().to_string();
    assert!(e.contains("art above the selection"), "{e}");
    // A given background stands for what is behind the type.
    let given = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
    assert!((ratio(&given) - 21.0).abs() < 1e-3, "{given}");
}

/// Container paint follows Contents even when unrelated later art forces a coverage render.
#[test]
fn contrast_ancestor_paint_follows_contents_in_documents() {
    ancestor_paint_follows_contents(false, false, false);
    ancestor_paint_follows_contents(false, true, false);
}

#[test]
fn contrast_ancestor_paint_follows_contents_in_symbols() {
    ancestor_paint_follows_contents(true, false, false);
}

#[test]
fn contrast_ancestor_strokes_follow_contents() {
    ancestor_paint_follows_contents(false, false, true);
    ancestor_paint_follows_contents(false, true, true);
    ancestor_paint_follows_contents(true, false, true);
}

fn ancestor_paint_follows_contents(symbol: bool, layer: bool, stroke: bool) {
    let mut s = session();
    let id = |v: Value| vectorcraft_doc::NodeId(v["id"].as_u64().unwrap());
    let square = id(s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    let group = id(s.execute("object.group", &json!({})).unwrap());
    if layer {
        let node = Arc::make_mut(&mut s.active_mut().unwrap().doc).node_mut(group).unwrap();
        let children = node.children().unwrap().to_vec();
        node.kind = vectorcraft_doc::Node::layer(group, "Painted Layer", vectorcraft_doc::LayerColor::Preset(0)).kind;
        *node.children_mut().unwrap() = children;
    }
    s.execute(if stroke { "appearance.addStroke" } else { "appearance.addFill" }, &json!({"id": group.0})).unwrap();
    let row = s.active().unwrap().doc.node(group).unwrap().appearance.items.len() - 1;
    let mut paint = json!({"id": group.0, "index": row, "color": "#ff0000"});
    if stroke {
        paint["weight"] = json!(140);
    }
    s.execute("appearance.setItem", &paint).unwrap();
    Arc::make_mut(&mut s.active_mut().unwrap().doc).node_mut(group).unwrap().appearance.set_contents_at(row + 1);
    let instance = symbol.then(|| id(s.execute("symbol.new", &json!({"name": "Painted Container", "ids": [group.0], "type": "dynamic"})).unwrap()));
    let later = id(s.execute("shape.rectangle", &json!({"x": 170, "y": 170, "width": 10, "height": 10})).unwrap());
    s.active_mut().unwrap().selection.objects = vec![instance.unwrap_or(square)];
    if let Some(instance) = instance {
        s.active_mut().unwrap().selection.symbol_part = Some(vectorcraft_doc::SymbolPart { instance, path: vec![0] });
    }
    let r = s.execute("color.contrast", &json!({})).unwrap();
    assert_eq!(r["against"], "#ff0000", "below Contents stays in the background: {r}");
    if instance.is_some() {
        let art = &mut Arc::make_mut(&mut s.active_mut().unwrap().doc).symbols.iter_mut().find(|v| v.name == "Painted Container").unwrap().art;
        Arc::make_mut(art).appearance.set_contents_at(0);
    } else {
        Arc::make_mut(&mut s.active_mut().unwrap().doc).node_mut(group).unwrap().appearance.set_contents_at(0);
    }
    let e = s.execute("color.contrast", &json!({})).unwrap_err().to_string();
    assert!(e.contains("art above the selection"), "above Contents covers the selection: {e}");
    assert!(s.execute("color.contrast", &json!({"against": "#ffffff"})).is_ok());
    Arc::make_mut(&mut s.active_mut().unwrap().doc).remove(later).unwrap();
    let e = s.execute("color.contrast", &json!({})).unwrap_err().to_string();
    assert!(e.contains("art above the selection"), "ancestor paint alone covers the sample: {e}");
}

#[test]
fn contrast_below_a_targeted_layer_row_follows_contents() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    let layer = s.active().unwrap().doc.layers[0].id;
    s.execute("layer.target", &json!({"id": layer.0})).unwrap();
    s.execute("appearance.addFill", &json!({"id": layer.0})).unwrap();
    let row = s.active().unwrap().doc.node(layer).unwrap().appearance.items.len() - 1;
    s.execute("appearance.setItem", &json!({"id": layer.0, "index": row, "color": "#ffffff"})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": row})).unwrap();

    Arc::make_mut(&mut s.active_mut().unwrap().doc).node_mut(layer).unwrap().appearance.set_contents_at(row);
    let above_contents = s.execute("color.contrast", &json!({"against": "below"}));
    let reading = above_contents.expect("the measured fill above Contents is not covering itself");
    assert_eq!(reading["against"], "#000000", "Contents is the background of this row: {reading}");
    assert!((ratio(&reading) - 21.0).abs() < 0.01, "white over black: {reading}");

    Arc::make_mut(&mut s.active_mut().unwrap().doc).node_mut(layer).unwrap().appearance.set_contents_at(row + 1);
    let covered = s.execute("color.contrast", &json!({"against": "below"})).unwrap_err().to_string();
    assert!(covered.contains("art above the selection"), "Contents covers the measured row: {covered}");
}

#[test]
fn contrast_below_a_targeted_clipping_layer_row_splits_clip_paint() {
    let mut s = session();
    let layer = s.active().unwrap().doc.layers[0].id.0;
    let child = s.execute("shape.rectangle", &json!({"x": 60, "y": 60, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    let clip = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    s.execute("layer.clippingMask.toggle", &json!({"id": layer})).unwrap();
    s.execute("paint.setFill", &json!({"id": child, "color": "#0000ff"})).unwrap();
    s.execute("paint.setFill", &json!({"id": clip, "color": "#0000ff"})).unwrap();
    s.execute("paint.setStroke", &json!({"id": clip, "color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"id": clip, "weight": 140})).unwrap();
    s.execute("layer.target", &json!({"id": layer})).unwrap();
    s.execute("appearance.addFill", &json!({"id": layer})).unwrap();
    s.execute("appearance.setItem", &json!({"id": layer, "index": 0, "color": "#ffffff"})).unwrap();
    s.execute("appearance.moveItem", &json!({"id": layer, "from": "contents", "to": 0})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();

    let covered = s.execute("color.contrast", &json!({"against": "below"})).expect_err("the clipping stroke covers the targeted layer row");
    assert!(covered.to_string().contains("art above the selection"), "a clipping stroke draws above the row: {covered}");

    s.execute("paint.setStroke", &json!({"id": clip, "none": true})).unwrap();
    s.execute("appearance.moveItem", &json!({"id": layer, "from": "contents", "to": 1})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    let reading = s.execute("color.contrast", &json!({"against": "below"})).expect("the clipping fill is behind the targeted layer row");
    assert_eq!(reading["against"], "#0000ff", "a clipping fill draws below even the rows beneath Contents: {reading}");

    s.execute("paint.setFill", &json!({"id": child, "color": "#ff0000"})).unwrap();
    s.execute("layer.target", &json!({"id": layer})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();
    assert!(s.active().unwrap().proxy_mixed(None).0, "the selected children have different fills");
    assert!(!s.proxy_mixed().0, "the fill proxy shows the targeted layer row");
    let mixed_children = s.execute("color.contrast", &json!({"against": "below"})).expect("the targeted layer row supplies its own fill");
    assert_eq!(mixed_children, reading, "a mixed selection does not replace the targeted layer row's paint: {mixed_children}");
}

#[test]
fn contrast_below_a_targeted_layer_row_with_no_selected_objects() {
    let mut s = session();
    let layer = s.active().unwrap().doc.layers[0].id.0;
    let child = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"id": child, "color": "#000000"})).unwrap();
    s.execute("layer.setProps", &json!({"id": child, "locked": true})).unwrap();
    let no_target = s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap_err();
    assert!(no_target.to_string().contains("nothing selected"));
    s.execute("layer.target", &json!({"id": layer})).unwrap();
    assert!(s.active().unwrap().selection.objects.is_empty());
    s.execute("appearance.addFill", &json!({"id": layer})).unwrap();
    s.execute("appearance.setItem", &json!({"id": layer, "index": 0, "color": "#ffffff"})).unwrap();
    s.execute("appearance.moveItem", &json!({"id": layer, "from": "contents", "to": 0})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": 0})).unwrap();

    let reading = s.execute("color.contrast", &json!({"against": "below", "color": null})).unwrap();
    assert_eq!(reading["against"], "#000000", "the locked art contributes to the background: {reading}");
    assert!((ratio(&reading) - 21.0).abs() < 0.01, "the layer row supplies the white foreground: {reading}");
    let explicit = s.execute("color.contrast", &json!({"against": "below", "color": "#ffffff"})).unwrap_err();
    assert!(explicit.to_string().contains("nothing selected"), "explicit color uses selected artwork: {explicit}");
}

/// A selected framed image is absent from coverage and background reads, while a visible image
/// above another selected object still blocks the measurement.
#[test]
fn contrast_clipped_images_respect_sample_exclusions() {
    let mut s = session();
    let pixels = craft_image_codecs::Image::from_raw(
        20,
        20,
        craft_image_codecs::ChannelLayout::Rgba,
        craft_image_codecs::SampleType::U8,
        [255, 0, 0, 255].repeat(400),
    )
    .unwrap();
    let png = craft_image_codecs::encode(&pixels, craft_image_codecs::Format::Png, &Default::default()).unwrap();
    let placed =
        s.execute("file.place", &json!({"name": "square.png", "dataBase64": vectorcraft_format::base64_encode(&png), "at": [100, 100]})).unwrap();
    let image = vectorcraft_doc::NodeId(placed["ids"][0].as_u64().unwrap());
    let clip = s.execute("shape.rectangle", &json!({"x": 90, "y": 90, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [image.0, clip]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    s.active_mut().unwrap().selection.objects = vec![image];
    let r = s.execute("color.contrast", &json!({"color": "#000000"})).unwrap();
    assert_eq!(r["against"], "#ffffff", "the selected image is hidden: {r}");
    let square = s.execute("shape.rectangle", &json!({"x": 95, "y": 95, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.arrange.sendToBack", &json!({})).unwrap();
    s.active_mut().unwrap().selection.objects = vec![vectorcraft_doc::NodeId(square)];
    let e = s.execute("color.contrast", &json!({"color": "#000000"})).unwrap_err().to_string();
    assert!(e.contains("art above the selection"), "the visible image still covers the sample: {e}");
    assert!(s.execute("color.contrast", &json!({"color": "#000000", "against": "#ffffff"})).is_ok());
}

/// The contrast with a CMYK image behind the selection, or over it, is refused without the memory
/// for its inks, not measured as if the image weren't there.
#[test]
fn contrast_by_a_cmyk_image_is_refused_without_the_memory_for_its_inks() {
    use vectorcraft_doc::cmyk::{Inks, with_image_room};
    for (over, yellow) in [(false, 193), (true, 194)] {
        let mut s = session();
        // Each image is one that nothing has decoded.
        let blob = vectorcraft_doc::ImageBlob::cmyk_tiff(&Inks::new(4, 4, [0, 207, yellow, 12].repeat(16)).unwrap()).unwrap();
        s.edit("Place", |d, _| {
            d.images.insert("inks".into(), blob);
            let (id, xf) = (d.alloc_id(), craft_geom::Affine::translate((50.0, 50.0)) * craft_geom::Affine::scale(25.0));
            let im =
                vectorcraft_doc::ImageObject { key: "inks".into(), width: 4, height: 4, xf, link: None, placement: Default::default(), pixels: None };
            d.insert(d.default_layer(), usize::MAX, vectorcraft_doc::Node::new(id, vectorcraft_doc::NodeKind::Image(Box::new(im))))?;
            Ok(())
        })
        .unwrap();
        s.execute("shape.rectangle", &json!({"x": 90, "y": 90, "width": 20, "height": 20})).unwrap();
        if over {
            s.execute("object.arrange.sendToBack", &json!({})).unwrap();
        }
        let contrast = |s: &mut Session| s.execute("color.contrast", &json!({"color": "#000000"}));
        let e = with_image_room(1, || contrast(&mut s)).unwrap_err().to_string();
        assert!(e.contains("there isn't enough memory for the inks of a CMYK image in the art"), "over {over}: {e}");
        let shown = contrast(&mut s);
        if over {
            let e = shown.unwrap_err().to_string();
            assert!(e.contains("art above the selection"), "{e}");
        } else {
            let r = shown.unwrap();
            assert_ne!(r["against"], "#ffffff", "the image is behind the selection: {r}");
        }
    }
}

/// A clipping group draws its clipping path's stroke after the art it clips, so the stroke covers
/// a selected object inside the group where it crosses the point read.
#[test]
fn the_stroke_of_a_clipping_path_around_the_selection_is_drawn_over_it() {
    let mut s = session();
    let id = |v: Value| vectorcraft_doc::NodeId(v["id"].as_u64().unwrap());
    let square = id(s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    let clip = id(s.execute("shape.rectangle", &json!({"x": 98, "y": 20, "width": 82, "height": 160})).unwrap());
    s.execute("select.set", &json!({"ids": [square.0, clip.0]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let select_square = |s: &mut Session| s.active_mut().unwrap().selection.objects = vec![square];
    // The clipping path's left edge runs through the point read, unstroked.
    select_square(&mut s);
    let r = s.execute("color.contrast", &json!({})).unwrap();
    assert!((ratio(&r) - 21.0).abs() < 1e-3, "{r}");
    s.execute("select.set", &json!({"ids": [clip.0]})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#ffffff"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 10})).unwrap();
    select_square(&mut s);
    let e = s.execute("color.contrast", &json!({})).unwrap_err().to_string();
    assert!(e.contains("art above the selection"), "{e}");
}

/// Type as a clipping path paints its characters' fill behind the art it clips, so that fill is
/// not drawn over a selected object inside the group.
#[test]
fn the_character_fill_of_a_clipping_type_is_not_drawn_over_the_selection() {
    let mut s = session();
    let id = |v: Value| vectorcraft_doc::NodeId(v["id"].as_u64().unwrap());
    let text = id(s.execute("text.create", &json!({"x": 60, "y": 180, "text": "I", "size": 200})).unwrap());
    let c = s.active().unwrap().doc.node(text).unwrap().geometric_bounds().unwrap().center();
    let square = id(s.execute("shape.rectangle", &json!({"x": c.x - 20.0, "y": c.y - 20.0, "width": 40, "height": 40})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("object.arrange.bringToFront", &json!({"ids": [text.0]})).unwrap();
    s.execute("select.set", &json!({"ids": [square.0, text.0]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [text.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.active_mut().unwrap().selection.objects = vec![square];
    let r = s.execute("color.contrast", &json!({})).unwrap();
    assert_eq!(r["against"], "#ff0000", "{r}");
}

/// The fill of a piece nested inside a grouped clipping path is behind the selected square.
#[test]
fn a_grouped_clipping_paths_nested_fill_is_behind_the_selection() {
    let mut s = session();
    let id = |v: Value| vectorcraft_doc::NodeId(v["id"].as_u64().unwrap());
    let square = id(s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    let clip = id(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 160, "height": 160})).unwrap());
    s.execute("select.set", &json!({"ids": [square.0, clip.0]})).unwrap();
    let group = id(s.execute("object.clippingMask.make", &json!({})).unwrap());
    s.execute("select.set", &json!({"ids": [clip.0]})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.edit("Group Clipping Pieces", |d, sel| {
        let piece = d.remove(clip)?;
        let nested = Arc::new(vectorcraft_doc::Node::group(d.alloc_id(), vec![piece]));
        let mut pieces = vectorcraft_doc::Node::group(d.alloc_id(), vec![nested]);
        pieces.extras_mut().clip_pieces = true;
        d.insert(Some(group), 0, pieces)?;
        sel.set([square]);
        Ok(())
    })
    .unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    assert_eq!(r["against"], "#ff0000", "{r}");
}

fn child_index(s: &Session, id: vectorcraft_doc::NodeId) -> u32 {
    u32::try_from(s.active().unwrap().doc.position(id).unwrap().1).unwrap()
}

/// A fill supplied by a dynamic symbol instance's override is behind the picked object it clips.
#[test]
fn a_symbol_clipping_paths_fill_override_is_behind_the_picked_object() {
    let mut s = session();
    let id = |v: Value| vectorcraft_doc::NodeId(v["id"].as_u64().unwrap());
    let square = id(s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    let clip = id(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 160, "height": 160})).unwrap());
    s.execute("select.set", &json!({"ids": [square.0, clip.0]})).unwrap();
    let group = id(s.execute("object.clippingMask.make", &json!({})).unwrap());
    s.execute("select.set", &json!({"ids": [clip.0]})).unwrap();
    s.execute("appearance.removeItem", &json!({"index": fill_index(&s)})).unwrap();
    assert!(s.doc().unwrap().doc.node(clip).unwrap().appearance.fill().is_none());
    let (clip_index, square_index) = (child_index(&s, clip), child_index(&s, square));
    let inst = id(s.execute("symbol.new", &json!({"name": "Clipped Square", "ids": [group.0], "type": "dynamic"})).unwrap());
    s.active_mut().unwrap().selection.symbol_part = Some(vectorcraft_doc::SymbolPart { instance: inst, path: vec![clip_index] });
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.active_mut().unwrap().selection.symbol_part = Some(vectorcraft_doc::SymbolPart { instance: inst, path: vec![square_index] });
    let r = s.execute("color.contrast", &json!({})).unwrap();
    assert_eq!(r["against"], "#ff0000", "{r}");
}

/// The object of a symbol's art drawn after the picked object covers it as art in the document
/// does.
#[test]
fn art_of_the_instance_drawn_over_a_picked_object_is_an_error() {
    let mut s = picked_symbol_part();
    s.active_mut().unwrap().selection.symbol_part.as_mut().unwrap().path = vec![0];
    let e = s.execute("color.contrast", &json!({"opacity": 100})).unwrap_err().to_string();
    assert!(e.contains("art above the selection"), "{e}");
}

#[test]
fn a_picked_symbol_object_is_measured_with_its_instances_stain() {
    let mut s = picked_symbol_part();
    let inst = s.active().unwrap().selection.symbol_part.as_ref().unwrap().instance;
    // The instance's fill stains its art half way to black.
    s.active_mut().unwrap().selection.symbol_part = None;
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("transparency.set", &json!({"item": fill_index(&s), "opacity": 50})).unwrap();
    let n = s.doc().unwrap().doc.node(inst).unwrap().clone();
    assert!(vectorcraft_doc::symbol_overrides::stain(&n).is_some_and(|(_, a)| (a - 0.5).abs() < 1e-6));
    s.active_mut().unwrap().selection.symbol_part = Some(vectorcraft_doc::SymbolPart { instance: inst, path: vec![1] });
    let r = s.execute("color.contrast", &json!({"against": "#000000", "opacity": 100})).unwrap();
    let want = vectorcraft_color::wcag::contrast_ratio([0.5; 3], [0.0; 3]);
    assert!((ratio(&r) - want).abs() < 1e-3, "white stained half way to black: {r}");
    // The fix is the color to store: the stain mixes it half way to black again, and the result
    // just meets AA against white.
    let r = s.execute("color.contrast", &json!({"against": "#ffffff", "opacity": 100})).unwrap();
    assert_eq!(r["normalText"]["aa"], false, "{r}");
    let fix = fix_color(&r["fix"]["aa"]);
    let drawn = fix.lerp(&vectorcraft_color::Color::BLACK, 0.5).to_rgb_uncalibrated();
    let got = vectorcraft_color::wcag::contrast_ratio(drawn, [1.0; 3]);
    assert!((4.5..4.57).contains(&got), "{fix:?} draws {drawn:?}: {got}");
}

/// The stain has the color that an adjustment gives the instance's fill: red turns green.
#[test]
fn a_picked_symbol_object_is_measured_with_the_adjusted_stain() {
    let mut s = picked_symbol_part();
    let inst = s.active().unwrap().selection.symbol_part.as_ref().unwrap().instance;
    s.active_mut().unwrap().selection.symbol_part = None;
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let item = fill_index(&s);
    s.execute("transparency.set", &json!({"item": item, "opacity": 50})).unwrap();
    s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}, "item": item})).unwrap();
    s.active_mut().unwrap().selection.symbol_part = Some(vectorcraft_doc::SymbolPart { instance: inst, path: vec![1] });
    let r = s.execute("color.contrast", &json!({"against": "#000000", "opacity": 100})).unwrap();
    let want = vectorcraft_color::wcag::contrast_ratio([0.5, 1.0, 0.5], [0.0; 3]);
    assert!((ratio(&r) - want).abs() < 1e-3, "white stained half way to green: {r}");
}

/// A pick for a picked symbol object with a fill of None puts a solid color there, which the
/// instance's stain mixes like any other, so the Color Wheel's contrast lines measure it stained.
#[test]
fn a_pick_for_a_picked_symbol_object_with_no_fill_is_measured_with_the_stain() {
    let mut s = picked_symbol_part();
    let inst = s.active().unwrap().selection.symbol_part.as_ref().unwrap().instance;
    s.active_mut().unwrap().selection.symbol_part = None;
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("transparency.set", &json!({"item": fill_index(&s), "opacity": 50})).unwrap();
    s.active_mut().unwrap().selection.symbol_part = Some(vectorcraft_doc::SymbolPart { instance: inst, path: vec![1] });
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    assert!(s.execute("color.contrast", &json!({})).is_err(), "no color to measure");
    let backdrop = crate::cmd::contrast_pick_backdrop(&s, &json!({"against": "#000000", "opacity": 100})).unwrap();
    let cms = vectorcraft_color::cms::active();
    let white = backdrop.ratio(backdrop.shown(&cms, &vectorcraft_color::Color::rgb(1.0, 1.0, 1.0)));
    let want = vectorcraft_color::wcag::contrast_ratio([0.5; 3], [0.0; 3]);
    assert!((white - want).abs() < 1e-3, "a white pick stained half way to black: {white} against {want}");
}

#[test]
fn a_picked_symbol_object_is_drawn_at_its_instances_opacity() {
    let mut s = picked_symbol_part();
    let r = s.execute("color.contrast", &json!({"against": "#000000"})).unwrap();
    let gray = vectorcraft_color::wcag::contrast_ratio(vectorcraft_color::wcag::over([1.0; 3], 0.5, [0.0; 3]), [0.0; 3]);
    assert!((ratio(&r) - gray).abs() < 1e-3, "the instance draws the white at 50 %: {r}");
}

#[test]
fn type_measures_its_characters_without_an_appearance_rows_opacity() {
    let mut s = session();
    s.execute("text.create", &json!({"x": 40, "y": 100, "text": "Label", "size": 24, "color": "#000000"})).unwrap();
    s.execute("appearance.addFill", &json!({})).unwrap();
    let index = s.doc().unwrap().doc.node(s.doc().unwrap().selection.objects[0]).unwrap().appearance.items.len() - 1;
    s.execute("appearance.setItem", &json!({"index": index, "opacity": 0})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    assert!((ratio(&r) - 21.0).abs() < 1e-3, "the characters stay opaque black: {r}");
}

#[test]
fn a_gradient_stop_counts_with_its_own_opacity() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
    let stops = json!([{"offset": 0, "color": "#000000", "opacity": 0.5}, {"offset": 1, "color": "#ff0000"}]);
    s.execute("paint.setFill", &json!({"gradient": {"stops": stops}})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let gray = vectorcraft_color::wcag::contrast_ratio([0.5; 3], [1.0; 3]);
    assert!((ratio(&r) - gray).abs() < 1e-3, "the first stop, black at 50 %: {r}");
}

/// Picks the points of the selected gradient mesh inside the box from `a` to `b` with the Lasso tool.
fn pick_points(s: &mut Session, a: (f64, f64), b: (f64, f64)) {
    use vectorcraft_tools::{PointerEvent, PointerKind};
    let v = ViewInfo::default();
    s.select_tool("lasso", v).unwrap();
    let pts = [(a.0, a.1), (b.0, a.1), (b.0, b.1), (a.0, b.1), (a.0, b.1)];
    for (i, (x, y)) in pts.iter().enumerate() {
        let kind = match i {
            0 => PointerKind::Down,
            4 => PointerKind::Up,
            _ => PointerKind::Drag,
        };
        s.pointer(&PointerEvent::new(kind, *x, *y), v).unwrap();
    }
}

#[test]
fn a_picked_mesh_point_counts_with_its_own_opacity() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
    // The top-left point at 50 %, the top-right one opaque.
    pick_points(&mut s, (40.0, 40.0), (60.0, 60.0));
    assert_eq!(s.fill_mesh_points().first().map(|(_, v)| v.len()), Some(1), "one point is picked");
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let gray = vectorcraft_color::wcag::contrast_ratio([0.5; 3], [1.0; 3]);
    assert!((ratio(&r) - gray).abs() < 1e-3, "the picked point, black at 50 %: {r}");
    pick_points(&mut s, (140.0, 40.0), (160.0, 60.0));
    let r = s.execute("color.contrast", &json!({})).unwrap();
    assert!((ratio(&r) - 21.0).abs() < 1e-3, "the opaque point: {r}");
    // Both picked: one color at two opacities has no one answer, unless `opacity` is given.
    pick_points(&mut s, (40.0, 40.0), (160.0, 60.0));
    let both = s.execute("color.contrast", &json!({})).unwrap_err().to_string();
    assert!(both.contains("the selected objects' colors differ: give `opacity` or `color`"), "{both}");
    assert!(s.execute("color.contrast", &json!({"opacity": 100})).is_ok());
}

#[test]
fn below_needs_a_selection_and_bad_params_are_errors() {
    let mut s = session();
    let none = s.execute("color.contrast", &json!({})).unwrap_err().to_string();
    assert!(none.contains("nothing selected"), "{none}");
    // A given background needs no selection: the proxy shows the defaults for new art.
    assert!(s.execute("color.contrast", &json!({"against": "#ffffff"})).is_ok());
    for bad in [
        json!({"color": "#000000", "against": "behind"}),
        json!({"color": "#000000", "against": 3}),
        json!({"color": "#00000080", "against": "#ffffff"}),
        json!({"color": "nope", "against": "#ffffff"}),
        json!({"color": "#000000", "against": "#ffffff", "opacity": 101}),
        json!({"color": "#000000", "against": "#ffffff", "opacity": -1}),
        json!({"color": "#000000", "against": "#ffffff", "opacity": "50"}),
    ] {
        assert!(s.execute("color.contrast", &bad).is_err(), "{bad}");
    }
}

#[test]
fn a_fill_of_none_has_no_color_to_measure() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    let e = s.execute("color.contrast", &json!({})).unwrap_err().to_string();
    assert!(e.contains("has no color"), "{e}");
    assert!(s.execute("color.contrast", &json!({"color": "#000000"})).is_ok());
}

fn fix_color(v: &Value) -> vectorcraft_color::Color {
    crate::cmd::color_value(v).unwrap_or_else(|| panic!("not a color: {v}"))
}

fn oklch_hue(c: &vectorcraft_color::Color) -> f64 {
    let [_, a, b] = vectorcraft_color::libraries::to_oklab(c);
    b.atan2(a).to_degrees()
}

#[test]
fn a_failing_color_answers_the_closest_passing_color_of_its_hue() {
    let mut s = Session::new();
    let r = s.execute("color.contrast", &json!({"color": "#fdc96e", "against": "#355f78"})).unwrap();
    assert_eq!(r["for"], "normalText");
    let aa = fix_color(&r["fix"]["aa"]);
    let back = s.execute("color.contrast", &json!({"color": r["fix"]["aa"], "against": "#355f78"})).unwrap();
    assert!((4.5..4.57).contains(&ratio(&back)), "{back}");
    let want = oklch_hue(&vectorcraft_color::Color::from_hex("#fdc96e").unwrap());
    assert!((oklch_hue(&aa) - want).abs() < 1.0, "{} {want}", oklch_hue(&aa));
    assert!(matches!(aa, vectorcraft_color::Color::Rgb { .. }), "an RGB color answers RGB: {aa:?}");
    // White on #355F78 is 6.87:1 and black 3.05:1, so no color reaches AAA's 7:1.
    assert_eq!(r["fix"].get("aaa"), Some(&Value::Null), "{r}");
    let large = s.execute("color.contrast", &json!({"color": "#fdc96e", "against": "#355f78", "for": "largeText"})).unwrap();
    let aaa = s.execute("color.contrast", &json!({"color": large["fix"]["aaa"], "against": "#355f78"})).unwrap();
    assert!((4.5..4.57).contains(&ratio(&aaa)), "large text AAA is AA's 4.5:1 for normal text: {aaa}");
}

/// The canvas paints a color with 8 bits per channel, so a fix passes once rounded that way too:
/// #777777 on white is 4.48:1, a gray of about 118.7/255 meets 4.5:1 but paints as #777777 again,
/// and the fix has to paint as #767676 (4.54:1) or darker.
#[test]
fn a_fix_passes_as_the_canvas_paints_it() {
    let mut s = Session::new();
    let r = s.execute("color.contrast", &json!({"color": "#777777", "against": "#ffffff"})).unwrap();
    let fix = fix_color(&r["fix"]["aa"]);
    let painted = fix.to_rgb_uncalibrated().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() / 255.0);
    let got = vectorcraft_color::wcag::contrast_ratio(painted, [1.0; 3]);
    assert!(got >= 4.5, "{fix:?} paints as {painted:?}: {got}");
    // The fix is the closest one: the gray one 8-bit step lighter fails.
    let lighter = painted.map(|v| (v + 1.0 / 255.0).min(1.0));
    assert!(vectorcraft_color::wcag::contrast_ratio(lighter, [1.0; 3]) < 4.5, "{fix:?} paints as {painted:?}");
    let back = s.execute("color.contrast", &json!({"color": r["fix"]["aa"], "against": "#ffffff"})).unwrap();
    assert!((4.5..4.57).contains(&ratio(&back)), "{back}");
}

/// The backdrop shows 100 % K alone as `color.contrast` measures it under each Appearance of Black,
/// so the Color Wheel's contrast lines use the same color.
#[test]
fn the_backdrop_shows_black_as_the_appearance_of_black_setting_does() {
    let k = vectorcraft_color::Color::cmyk(0.0, 0.0, 0.0, 1.0);
    let cms = vectorcraft_color::cms::active();
    let mut s = Session::new();
    let p = json!({"color": serde_json::to_value(k).unwrap(), "against": "#ffffff"});
    s.prefs.black_on_screen = "accurate".into();
    let (accurate, backdrop) = crate::cmd::contrast_measure(&s, &p).unwrap();
    assert_ne!(backdrop.shown(&cms, &k), [[0.0; 3]; 3]);
    s.prefs.black_on_screen = "rich".into();
    let (rich, backdrop) = crate::cmd::contrast_measure(&s, &p).unwrap();
    assert_eq!(backdrop.shown(&cms, &k), [[0.0; 3]; 3]);
    assert!(ratio(&rich) > ratio(&accurate), "{rich} {accurate}");
}

/// A translucent fix also meets the minimum with the color, the opacity, the background and the
/// composited pixel rounded to 8 bits per channel.
#[test]
fn a_translucent_fix_passes_at_eight_bits() {
    let eight = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() / 255.0;
    let at_eight_bits = |fix: &vectorcraft_color::Color, opacity: f32, against: f32| {
        let (a, b) = (eight(opacity), eight(against));
        let pixel = fix.to_rgb_uncalibrated().map(|c| eight(eight(c) * a + b * (1.0 - a)));
        vectorcraft_color::wcag::contrast_ratio(pixel, [b; 3])
    };
    let mut s = Session::new();
    // A gray can pass only before rounding: #808080 at 91.1 % over black measures 4.53:1, and at
    // 232 / 255 its pixel is #747474 (4.49:1).
    let r = s.execute("color.contrast", &json!({"color": "#707070", "against": "#000000", "opacity": 91.1})).unwrap();
    let fix = fix_color(&r["fix"]["aa"]);
    assert!(at_eight_bits(&fix, 0.911, 0.0) >= 4.5, "{fix:?}");
    // #040404 at 195 / 255 over a gray of 137.51 / 255 measures 4.5002:1, and over 138 / 255 it is
    // 4.4965:1.
    let bg = 137.51 / 255.0;
    let p = json!({"color": "#303030", "against": [bg, bg, bg], "opacity": 19500.0 / 255.0});
    let r = s.execute("color.contrast", &p).unwrap();
    let fix = fix_color(&r["fix"]["aa"]);
    assert!(at_eight_bits(&fix, 195.0 / 255.0, bg) >= 4.5, "{fix:?}");
    // Black at 41.7 % over white measures 3.008:1, and its pixel at 8 bits is 2.995:1, so no gray
    // at that opacity gets a fix.
    let p = json!({"color": "#202020", "against": "#ffffff", "opacity": 41.7, "for": "graphics"});
    let r = s.execute("color.contrast", &p).unwrap();
    assert_eq!(r["graphics"]["aa"], false, "{r}");
    assert_eq!(r["fix"].get("aa"), Some(&Value::Null), "{r}");
}

#[test]
fn a_passing_color_has_no_fix_and_graphics_have_no_aaa_fix() {
    let mut s = Session::new();
    let r = s.execute("color.contrast", &json!({"color": "#000000", "against": "#ffffff"})).unwrap();
    assert_eq!(r["fix"], json!({"aa": null, "aaa": null}));
    let g = s.execute("color.contrast", &json!({"color": "#cccccc", "against": "#ffffff", "for": "graphics"})).unwrap();
    assert_eq!(g["for"], "graphics");
    let fix = g["fix"].as_object().unwrap();
    assert_eq!(fix.keys().collect::<Vec<_>>(), ["aa"], "{g}");
    let back = s.execute("color.contrast", &json!({"color": g["fix"]["aa"], "against": "#ffffff"})).unwrap();
    assert!((3.0..3.04).contains(&ratio(&back)), "{back}");
    let large = s.execute("color.contrast", &json!({"color": "#fdc96e", "against": "#355f78", "for": "largeText"})).unwrap();
    assert_eq!(large["fix"].get("aa"), Some(&Value::Null), "4.49:1 meets large text AA: {large}");
    assert!(!large["fix"]["aaa"].is_null(), "{large}");
}

#[test]
fn a_cmyk_color_answers_a_cmyk_fix() {
    let mut s = Session::new();
    let r = s.execute("color.contrast", &json!({"color": {"c": 0, "m": 40, "y": 70, "k": 20}, "against": "#355f78"})).unwrap();
    assert_eq!(r["normalText"]["aa"], false, "{r}");
    let fix = fix_color(&r["fix"]["aa"]);
    assert!(matches!(fix, vectorcraft_color::Color::Cmyk { .. }), "{fix:?}");
    let back = s.execute("color.contrast", &json!({"color": r["fix"]["aa"], "against": "#355f78"})).unwrap();
    assert!(ratio(&back) >= 4.5, "{back}");
}

#[test]
fn a_fix_is_drawn_at_the_same_opacity_and_none_passes_out_of_reach() {
    let mut s = Session::new();
    // #808080 at 50 % over white draws as a light gray: black at 50 % draws 0.5 gray, 3.98:1, which
    // meets large text AA (3:1) but not AAA (4.5:1).
    let p = json!({"color": "#808080", "against": "#ffffff", "opacity": 50, "for": "largeText"});
    let r = s.execute("color.contrast", &p).unwrap();
    assert_eq!(r["largeText"]["aa"], false, "{r}");
    assert_eq!(r["fix"].get("aaa"), Some(&Value::Null), "no gray at 50 % reaches 4.5:1: {r}");
    let back = s.execute("color.contrast", &json!({"color": r["fix"]["aa"], "against": "#ffffff", "opacity": 50})).unwrap();
    assert!((3.0..3.04).contains(&ratio(&back)), "{back}");
}

/// A square with a 50 % top fill row over locked orange, with and without a lower fill row and in a
/// Screen group or not: isolating the object's blending leaves what a translucent Normal row draws
/// as it is, on the canvas and in the answer, for each blend mode of the object.
#[test]
fn isolation_leaves_a_translucent_normal_row_as_it_draws() {
    let id = |v: Value| v["id"].as_u64().unwrap();
    for blend in ["normal", "multiply", "screen", "difference", "overlay"] {
        for fill in ["#808080", "#ffffff", "#2040a0"] {
            for lower in [false, true] {
                let mut s = session();
                s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 160, "height": 160})).unwrap();
                s.execute("paint.setFill", &json!({"color": "#ff8000"})).unwrap();
                s.execute("object.lock", &json!({})).unwrap();
                let n = id(s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap());
                s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
                if lower {
                    s.execute("appearance.addFill", &json!({})).unwrap();
                }
                let st = s.active().unwrap();
                let items = &st.doc.node(vectorcraft_doc::NodeId(n)).unwrap().appearance.items;
                let top = items.iter().rposition(|i| matches!(i, vectorcraft_doc::AppearanceItem::Fill(_))).unwrap();
                s.execute("appearance.setItem", &json!({"index": top, "color": fill, "opacity": 50})).unwrap();
                s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
                s.execute("transparency.set", &json!({"item": null, "blend": blend})).unwrap();
                if lower {
                    s.execute("object.group", &json!({})).unwrap();
                    s.execute("transparency.set", &json!({"blend": "screen"})).unwrap();
                    s.execute("select.set", &json!({"ids": [n]})).unwrap();
                }
                let plain = s.execute("color.contrast", &json!({})).unwrap();
                let (p, drawn) = canvas_ratio(&s, &plain);
                s.execute("transparency.set", &json!({"item": null, "isolate": true})).unwrap();
                let isolated = s.execute("color.contrast", &json!({})).unwrap();
                let (q, _) = canvas_ratio(&s, &isolated);
                let case = format!("{blend} {fill} lower row and group: {lower}");
                assert_eq!(p, q, "the canvas draws the same: {case}");
                assert!((ratio(&plain) - ratio(&isolated)).abs() < 1e-6, "{case}: {plain} {isolated}");
                assert!((ratio(&plain) - drawn).abs() < 0.02, "{case}: {plain} against {drawn}");
            }
        }
    }
}

/// Two squares over locked orange, each with a 50 % white top fill over a blue Multiply fill, one
/// isolating its blending: the blue multiplies with the orange in one and draws over nothing in the
/// other, so the white draws over different rows and there is no one answer. A given background
/// stands for the rows below and answers.
#[test]
fn a_translucent_row_over_a_blending_row_in_objects_of_different_isolation_has_no_one_answer() {
    let mut s = session();
    let id = |v: Value| v["id"].as_u64().unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 180, "height": 180})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff8000"})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    let square = |s: &mut Session, x: i32, isolate: bool| {
        let n = id(s.execute("shape.rectangle", &json!({"x": x, "y": 50, "width": 50, "height": 100})).unwrap());
        s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
        s.execute("appearance.addFill", &json!({})).unwrap();
        let st = s.active().unwrap();
        let items = &st.doc.node(vectorcraft_doc::NodeId(n)).unwrap().appearance.items;
        let top = items.iter().rposition(|i| i.is_fill()).unwrap();
        let lower = items.iter().position(|i| i.is_fill()).unwrap();
        s.execute("appearance.setItem", &json!({"index": top, "color": "#ffffff", "opacity": 50})).unwrap();
        s.execute("appearance.setItem", &json!({"index": lower, "blend": "multiply"})).unwrap();
        s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
        if isolate {
            s.execute("transparency.set", &json!({"item": null, "isolate": true})).unwrap();
        }
        n
    };
    let a = square(&mut s, 30, false);
    let b = square(&mut s, 120, true);
    s.execute("select.set", &json!({"ids": [a]})).unwrap();
    let ra = ratio(&s.execute("color.contrast", &json!({})).unwrap());
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    let rb = ratio(&s.execute("color.contrast", &json!({})).unwrap());
    assert!((ra - rb).abs() > 0.1, "the white draws over different rows: {ra} {rb}");
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    let e = s.execute("color.contrast", &json!({})).unwrap_err().to_string();
    assert!(e.contains("the selected objects' colors differ"), "{e}");
    s.execute("color.contrast", &json!({"against": "#000000"})).unwrap();
    // A blending row at no opacity does not show, so the isolation no longer changes the answer.
    for n in [a, b] {
        let st = s.active().unwrap();
        let lower = st.doc.node(vectorcraft_doc::NodeId(n)).unwrap().appearance.items.iter().position(|i| i.is_fill()).unwrap();
        s.execute("appearance.setItem", &json!({"ids": [n], "index": lower, "opacity": 0})).unwrap();
    }
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("color.contrast", &json!({})).unwrap();
}

/// A Difference square centered on the edge between locked black and white art: the art behind it
/// is not one color where it is read, so no one color stands for it; a given background answers,
/// and over one color the background is read as before.
#[test]
fn a_blend_mode_over_art_of_several_colors_has_no_one_answer() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 80, "height": 160})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 20, "width": 80, "height": 160})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    // Without the default stroke, which would cover the edge.
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    s.execute("transparency.set", &json!({"blend": "difference"})).unwrap();
    let e = s.execute("color.contrast", &json!({})).unwrap_err().to_string();
    assert!(e.contains("is not one color where it is read") && e.contains("give `against`"), "{e}");
    let given = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
    assert!((ratio(&given) - 21.0).abs() < 1e-6, "white minus white is black: {given}");
    // In Normal mode the color is drawn as it is, over the background read as one color.
    s.execute("transparency.set", &json!({"blend": "normal"})).unwrap();
    s.execute("color.contrast", &json!({})).unwrap();
    // Moved over the white art alone, the square blends with one color again.
    s.execute("transparency.set", &json!({"blend": "difference"})).unwrap();
    s.execute("object.move", &json!({"dx": 40, "dy": 0})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    assert!((ratio(&r) - 21.0).abs() < 1e-3, "white minus white is black: {r}");
}

/// A Difference square over a 50 % white square in a 50 % group that isolates its blending, over
/// the edge between black and white art: the square blends only with the white inside the group, so
/// the art of two colors outside it, which the group draws over in Normal mode, leaves one answer.
/// Without isolation the blend also reaches that art, and there is no one answer.
#[test]
fn a_blend_mode_inside_an_isolating_group_answers_over_art_of_several_colors() {
    let mut s = session();
    let id = |v: Value| v["id"].as_u64().unwrap();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 80, "height": 160})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 20, "width": 80, "height": 160})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    let back = id(s.execute("shape.rectangle", &json!({"x": 60, "y": 60, "width": 80, "height": 80})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    // Translucent, so that a blend that is not isolated also reaches the art behind the group.
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    let square = id(s.execute("shape.rectangle", &json!({"x": 70, "y": 70, "width": 60, "height": 60})).unwrap());
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    s.execute("transparency.set", &json!({"blend": "difference"})).unwrap();
    let group = id(s.execute("object.group", &json!({"ids": [back, square]})).unwrap());
    s.execute("transparency.set", &json!({"opacity": 50, "isolate": true})).unwrap();
    s.execute("select.set", &json!({"ids": [square]})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let isolated = ratio(&r);
    assert!(isolated > 1.0, "{r}");
    assert!(r["against"].as_str().is_some_and(|h| vectorcraft_color::Color::from_hex(h).is_some()), "{r}");
    // Without isolation the square also blends with the black and white art, so there is no one answer.
    let set_isolate = |s: &mut Session, on: bool| {
        s.execute("select.set", &json!({"ids": [group]})).unwrap();
        s.execute("transparency.set", &json!({"isolate": on})).unwrap();
        s.execute("select.set", &json!({"ids": [square]})).unwrap();
    };
    set_isolate(&mut s, false);
    let e = s.execute("color.contrast", &json!({})).unwrap_err().to_string();
    assert!(e.contains("is not one color where it is read"), "{e}");
    set_isolate(&mut s, true);
    // The Difference mode is applied: in Normal mode the same square gives another answer.
    s.execute("transparency.set", &json!({"blend": "normal"})).unwrap();
    let normal = ratio(&s.execute("color.contrast", &json!({})).unwrap());
    assert!((isolated - normal).abs() > 0.1, "difference {isolated} against normal {normal}");
}

/// With a fill of None, what a pick would be measured against is still read: the Color Wheel's
/// contrast lines show where a solid color in its place passes.
#[test]
fn a_pick_for_a_fill_of_none_is_measured_against_the_background() {
    let mut s = blended_over_red("normal");
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    assert!(s.execute("color.contrast", &json!({})).is_err(), "no color to measure");
    let backdrop = crate::cmd::contrast_pick_backdrop(&s, &json!({})).unwrap();
    let cms = vectorcraft_color::cms::active();
    let black = backdrop.ratio(backdrop.shown(&cms, &vectorcraft_color::Color::rgb(0.0, 0.0, 0.0)));
    let want = vectorcraft_color::wcag::contrast_ratio([0.0; 3], [1.0, 0.0, 0.0]);
    assert!((black - want).abs() < 1e-3, "black over the red art: {black} against {want}");
    assert_eq!(backdrop.against_hex(), "#ff0000");
}

/// The canvas draws the art over nothing and puts the paper under it afterwards, so a blend mode
/// over bare paper leaves the color as it is: a white square in Difference mode stays white.
#[test]
fn a_blend_mode_over_bare_paper_leaves_the_color_as_it_is() {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    s.execute("transparency.set", &json!({"blend": "difference"})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    assert_eq!(r["against"], "#ffffff", "{r}");
    assert!((ratio(&r) - 1.0).abs() < 1e-3, "white on white, not black: {r}");
    let given = s.execute("color.contrast", &json!({"against": r["against"]})).unwrap();
    assert!(ratio(&given) > ratio(&r), "a given background includes the paper the sampled blend leaves out: {given} against {r}");
    // Over 50 % black art, the mode blends with the art only as far as the art is drawn: white in
    // Difference mode over black is white, which the canvas shows over the paper as white.
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 160, "height": 160})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    s.execute("transparency.set", &json!({"blend": "difference"})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let cms = vectorcraft_color::cms::active();
    let against = cms.display_rgb(&vectorcraft_color::Color::from_hex(r["against"].as_str().unwrap()).unwrap());
    let drawn = composite_on_paper(&s);
    assert!(drawn[0] > 0.99 && drawn[1] > 0.99 && drawn[2] > 0.99, "the canvas draws white: {drawn:?}");
    let want = vectorcraft_color::wcag::contrast_ratio(drawn, against);
    assert!((ratio(&r) - want).abs() < 0.02, "{r} against {want}");
}

/// Each row and enclosing object contributes the transparent backdrop once, in Normal mode
/// as well as Difference mode. Compare the reading to the rendered artwork over paper.
#[test]
fn translucent_rows_count_the_backdrop_once() {
    for background_opacity in [0, 40, 100] {
        for blend in ["normal", "difference"] {
            for object_opacity in [0, 50, 100] {
                let mut s = session();
                s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 160, "height": 160})).unwrap();
                s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
                s.execute("transparency.set", &json!({"opacity": background_opacity})).unwrap();
                s.execute("object.lock", &json!({})).unwrap();
                s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
                s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
                let st = s.active().unwrap();
                let items = &st.doc.node(st.selection.objects[0]).unwrap().appearance.items;
                let fill = items.iter().position(|i| i.is_fill()).unwrap();
                s.execute("appearance.setItem", &json!({"index": fill, "opacity": 50, "blend": blend})).unwrap();
                s.execute("transparency.set", &json!({"opacity": object_opacity})).unwrap();
                let r = s.execute("color.contrast", &json!({})).unwrap();
                let cms = vectorcraft_color::cms::active();
                let against = cms.display_rgb(&vectorcraft_color::Color::from_hex(r["against"].as_str().unwrap()).unwrap());
                let want = vectorcraft_color::wcag::contrast_ratio(composite_on_paper(&s), against);
                assert!((ratio(&r) - want).abs() < 0.04, "background {background_opacity}, {blend}, object {object_opacity}: {r} against {want}");
                assert_eq!(r["normalText"]["aa"], want >= 4.5, "{r} against {want}");
            }
        }
    }
}

/// Translucent Normal groups preserve their own lower artwork when the outer backdrop is
/// removed, including when the group's contents are isolated.
#[test]
fn translucent_normal_groups_keep_their_inner_backdrop() {
    for isolate in [false, true] {
        let mut s = session();
        let id = |v: Value| NodeId(v["id"].as_u64().unwrap());
        s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 160, "height": 160})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
        s.execute("transparency.set", &json!({"opacity": 40})).unwrap();
        s.execute("object.lock", &json!({})).unwrap();
        let lower = id(s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 120, "height": 120})).unwrap());
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        s.execute("transparency.set", &json!({"opacity": 30})).unwrap();
        let upper = id(s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap());
        s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
        s.execute("transparency.set", &json!({"item": fill_index(&s), "opacity": 50})).unwrap();
        s.execute("object.group", &json!({"ids": [lower.0, upper.0]})).unwrap();
        s.execute("transparency.set", &json!({"opacity": 50, "isolate": isolate})).unwrap();
        s.active_mut().unwrap().selection.objects = vec![upper];
        let r = s.execute("color.contrast", &json!({})).unwrap();
        let cms = vectorcraft_color::cms::active();
        let against = cms.display_rgb(&vectorcraft_color::Color::from_hex(r["against"].as_str().unwrap()).unwrap());
        let want = vectorcraft_color::wcag::contrast_ratio(composite_on_paper(&s), against);
        assert!((ratio(&r) - want).abs() < 0.04, "isolate {isolate}: {r} against {want}");
    }
}

/// The color the canvas draws at (100, 100): the art over nothing, then the white paper under it.
fn composite_on_paper(s: &Session) -> [f32; 3] {
    let doc = &s.doc().unwrap().doc;
    let opts = vectorcraft_render::RenderOptions { background: Some([255; 4]), artboards: false, ..Default::default() };
    let img = vectorcraft_render::Renderer::new().render_region_with(doc, craft_geom::Rect::new(99.0, 99.0, 101.0, 101.0), 1.0, &opts);
    let p = img.pixel(1, 1);
    [p[0], p[1], p[2]].map(|v| f32::from(v) / 255.0)
}

/// A selected 2 × 1 point grayscale image, both pixels `gray`, colorized with `fill`.
fn colorized_gray(s: &mut Session, gray: u8, fill: &str) -> NodeId {
    let raw = craft_image_codecs::Image::from_raw(2, 1, craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, vec![gray; 2])
        .unwrap();
    let png = craft_image_codecs::encode(&raw, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let id = s
        .edit("Place", |d, sel| {
            d.images.insert("gray".into(), vectorcraft_doc::ImageBlob::png(png.to_vec()));
            let id = d.alloc_id();
            let im = vectorcraft_doc::ImageObject {
                key: "gray".into(),
                width: 2,
                height: 1,
                xf: Default::default(),
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            d.insert(d.default_layer(), 0, vectorcraft_doc::Node::new(id, vectorcraft_doc::NodeKind::Image(Box::new(im))))?;
            sel.set([id]);
            Ok(id)
        })
        .unwrap();
    s.execute("paint.setFill", &json!({"color": fill})).unwrap();
    id
}

/// A colorized image draws its color only as strongly as its pixels are dark: a light gray image
/// colorized black looks light gray, not black.
#[test]
fn a_colorized_image_is_measured_as_strongly_as_its_pixels_are_dark() {
    for gray in [0, 191, 255] {
        let mut s = session();
        let id = colorized_gray(&mut s, gray, "#000000");
        assert!(s.doc().unwrap().doc.node(id).unwrap().extras().colorize.is_some(), "the fill colorizes the image");
        let r = s.execute("color.contrast", &json!({})).unwrap();
        assert_eq!(r["against"], "#ffffff", "{r}");
        let shown = f32::from(gray) / 255.0;
        let want = vectorcraft_color::wcag::contrast_ratio([shown; 3], [1.0; 3]);
        assert!((ratio(&r) - want).abs() < 0.02, "gray {gray}: {r} against {want}");
    }
    let mut s = session();
    let id = colorized_gray(&mut s, 191, "#000000");
    // A given color is drawn fully opaque.
    let given = s.execute("color.contrast", &json!({"color": "#000000"})).unwrap();
    assert!((ratio(&given) - 21.0).abs() < 1e-3, "{given}");
    // A picked image inside a symbol cannot use document-space coverage. A supplied color can.
    let inst = NodeId(s.execute("symbol.new", &json!({"name": "Gray", "ids": [id.0], "type": "dynamic"})).unwrap()["id"].as_u64().unwrap());
    let art = &s.doc().unwrap().doc.symbols.iter().find(|x| x.name == "Gray").unwrap().art;
    assert!(matches!(art.kind, vectorcraft_doc::NodeKind::Image(_)), "the image is the symbol's root");
    let st = s.active_mut().unwrap();
    st.selection.objects = vec![inst];
    st.selection.symbol_part = Some(vectorcraft_doc::SymbolPart { instance: inst, path: vec![] });
    let error = s.execute("color.contrast", &json!({})).unwrap_err().to_string();
    assert!(error.contains("colorized image") && error.contains("give `color`"), "{error}");
    let given = s.execute("color.contrast", &json!({"color": "#000000"})).unwrap();
    assert!((ratio(&given) - 21.0).abs() < 1e-3, "{given}");
}

/// The strength of a colorized image does not count what the layer around it paints itself, and a
/// template sublayer does not move the image under the layer's Transform effect.
#[test]
fn a_colorized_image_is_measured_without_the_paint_and_template_sublayers_of_its_layer() {
    let want = vectorcraft_color::wcag::contrast_ratio([191.0 / 255.0; 3], [1.0; 3]);
    for effect in [false, true] {
        for template in [true, false] {
            let mut s = session();
            let image = colorized_gray(&mut s, 191, "#000000");
            let layer = s.doc().unwrap().doc.ancestry(image).unwrap()[0];
            add_sublayer(&mut s, layer, template, 0.0, 20.0);
            let look = &mut Arc::make_mut(&mut s.active_mut().unwrap().doc).node_mut(layer).unwrap().appearance;
            if effect {
                // Scales about the center of all the art it reads.
                let params = json!({"scaleH": 200, "scaleV": 200});
                look.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
            } else {
                look.set_fill(Paint::solid(Color::BLACK));
            }
            let r = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
            let alike = (ratio(&r) - want).abs() < 0.02;
            assert_eq!(alike, template || !effect, "effect={effect}, template={template}: {r} against {want}");
        }
    }
}

/// The answer for `s`'s selection matches the gray the canvas draws for black lightened by half.
fn measures_the_lightened_black(s: &mut Session, what: &str) {
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let (p, drawn) = canvas_ratio(s, &r);
    assert!(p[0] > 120 && p[0] < 135, "{what}: the canvas draws the black lightened to gray: {p:?}");
    let gray = vectorcraft_color::wcag::contrast_ratio([0.5; 3], [1.0; 3]);
    assert!((ratio(&r) - drawn).abs() < 0.05 && (ratio(&r) - gray).abs() < 0.05, "{what}: {r} against {drawn}");
}

/// A live color adjustment on the object, on its fill row or on a group around it recolors the
/// color the canvas draws, and the answer measures that color.
#[test]
fn live_color_adjustments_recolor_the_measured_color() {
    let lighter = json!({"effect": "adjust.hueSaturation", "params": {"lightness": 50}});
    let mut s = black_square();
    s.execute("effect.apply", &lighter).unwrap();
    measures_the_lightened_black(&mut s, "the object's own");
    let mut s = black_square();
    let mut row = lighter.clone();
    row["item"] = json!(fill_index(&s));
    s.execute("effect.apply", &row).unwrap();
    measures_the_lightened_black(&mut s, "the fill row's");
    let mut s = black_square();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("effect.apply", &lighter).unwrap();
    measures_the_lightened_black(&mut s, "the group's");
    // A given color is measured as it is.
    let given = s.execute("color.contrast", &json!({"color": "#000000"})).unwrap();
    assert!((ratio(&given) - 21.0).abs() < 1e-3, "{given}");
}

/// Each level's adjustments recolor the color on their own, which keeps its color model between
/// them: a Gray fill colorized red on its row stays gray, so a hue shift on the object leaves it.
#[test]
fn each_levels_adjustments_keep_the_colors_model() {
    let mut s = black_square();
    s.execute("paint.setFill", &json!({"color": {"gray": 50}})).unwrap();
    let colorize = json!({"colorize": true, "hue": 0, "saturation": 100});
    s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": colorize, "item": fill_index(&s)})).unwrap();
    s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let (p, drawn) = canvas_ratio(&s, &r);
    assert!(p[0] == p[1] && p[1] == p[2], "the canvas draws a gray: {p:?}");
    assert!((ratio(&r) - drawn).abs() < 0.05, "{r} against {drawn}");
}

/// A Duotone that skips spot colors leaves a fill linked to a spot swatch as it is, on the canvas and
/// in the answer.
#[test]
fn a_duotone_that_skips_spot_colors_leaves_a_spot_fill_as_it_is() {
    let mut s = black_square();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#000080", "spot": true})).unwrap();
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    let duotone = json!({"tones": [{"color": "#ffffff"}], "skipSpot": true});
    s.execute("effect.apply", &json!({"effect": "addon.color.duotone", "params": duotone})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let (p, drawn) = canvas_ratio(&s, &r);
    assert!(p[2] > 100 && p[0] < 30, "the canvas draws the spot color: {p:?}");
    assert!((ratio(&r) - drawn).abs() < 0.05, "{r} against {drawn}");
}

/// Selected objects that share a color but recolor it with different live adjustments have no one
/// answer.
#[test]
fn objects_with_different_color_adjustments_have_no_one_answer() {
    let mut s = black_square();
    s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"lightness": 50}})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    let e = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap_err().to_string();
    assert!(e.contains("the selected objects' colors differ: give `color`"), "{e}");
}

/// With nothing selected, the proxy's color is the one new art is painted with, and it is measured
/// as new art would draw it: at the new art's opacity, inside the layer it would go into.
#[test]
fn with_nothing_selected_the_color_is_drawn_as_new_art() {
    let mut s = session();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    let plain = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
    assert!((ratio(&plain) - 21.0).abs() < 1e-3, "{plain}");
    s.paint.opacity = 0.5;
    // Without a look of its own, new art is drawn plain, whatever opacity is stored.
    let stored = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
    assert!((ratio(&stored) - 21.0).abs() < 1e-3, "{stored}");
    s.paint.appearance = Some(s.new_art());
    let half = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
    let gray = vectorcraft_color::wcag::contrast_ratio([0.5; 3], [1.0; 3]);
    assert!((ratio(&half) - gray).abs() < 1e-3, "new art draws the black at 50 %: {half}");
    let layer = s.doc().unwrap().current_layer().unwrap();
    s.execute("transparency.set", &json!({"ids": [layer.0], "opacity": 50})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    let quarter = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
    let light = vectorcraft_color::wcag::contrast_ratio([0.75; 3], [1.0; 3]);
    assert!((ratio(&quarter) - light).abs() < 1e-3, "the 50 % layer draws it at 25 %: {quarter}");
}

/// A full stain gives a spot-linked solid the paint of the stain: no swatch for a plain color, which the
/// Duotone recolors, and the swatch of a stain in a spot ink, which the Duotone skips.
#[test]
fn stained_spot_parts_take_the_swatch_link_of_the_stain() {
    let id = |v: Value| vectorcraft_doc::NodeId(v["id"].as_u64().unwrap());
    let mut s = black_square();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#000080", "spot": true})).unwrap();
    s.execute("paint.setFill", &json!({"swatch": "Ink", "tint": 50})).unwrap();
    s.execute("effect.apply", &json!({"effect": "addon.color.duotone", "params": {"tones": [{"color": "#ffffff"}], "skipSpot": true}})).unwrap();
    let part = s.active().unwrap().selection.objects[0];
    let inst = id(s.execute("symbol.new", &json!({"name": "Spot", "ids": [part.0], "type": "dynamic"})).unwrap());
    // Resolve the painted part whether the symbol wraps its art in a group.
    let art = &s.doc().unwrap().doc.symbols.iter().find(|x| x.name == "Spot").unwrap().art;
    let path = if art.children().is_some() { vec![0] } else { vec![] };
    s.active_mut().unwrap().selection.symbol_part = Some(vectorcraft_doc::SymbolPart { instance: inst, path: path.clone() });
    let plain = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
    assert!(ratio(&plain) > 1.5, "the unstained spot keeps its link: {plain}");
    s.active_mut().unwrap().selection.symbol_part = None;
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.active_mut().unwrap().selection.symbol_part = Some(vectorcraft_doc::SymbolPart { instance: inst, path: path.clone() });
    let stained = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
    assert!(ratio(&stained) < ratio(&plain) && ratio(&stained) < 1.01, "the unlinked stain is recolored white: {stained}");
    s.active_mut().unwrap().selection.symbol_part = None;
    s.execute("paint.setFill", &json!({"swatch": "Ink", "tint": 100})).unwrap();
    s.active_mut().unwrap().selection.symbol_part = Some(vectorcraft_doc::SymbolPart { instance: inst, path });
    let linked = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
    assert!(ratio(&linked) > ratio(&plain), "the stain in the full ink is darker than half of it: {linked}");
}

/// Two selected navy objects with the same adjustment, one spot-linked and one unlinked.
fn spot_and_process_pair(stroke: bool, skip_spot: bool) -> (Session, vectorcraft_doc::NodeId) {
    let mut s = black_square();
    s.fill_active = !stroke;
    let paint = if stroke { "paint.setStroke" } else { "paint.setFill" };
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#000080", "spot": true})).unwrap();
    s.execute(paint, &json!({"swatch": "Ink"})).unwrap();
    let first = s.active().unwrap().selection.objects[0];
    let effect = json!({"effect": "addon.color.duotone", "params": {"tones": [{"color": "#ffffff"}], "skipSpot": skip_spot}});
    s.execute("effect.apply", &effect).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    s.execute(paint, &json!({"color": "#000080"})).unwrap();
    s.execute("effect.apply", &effect).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    (s, first)
}

/// Identical adjustment maps can produce different colors when only one source is spot-linked.
#[test]
fn each_selected_source_uses_its_own_spot_link() {
    for stroke in [false, true] {
        let (mut s, first) = spot_and_process_pair(stroke, true);
        for p in [json!({"against": "#ffffff"}), json!({"against": "#ffffff", "opacity": 100})] {
            let e = s.execute("color.contrast", &p).unwrap_err().to_string();
            assert!(e.contains("colors differ: give `color`"), "{e}");
        }
        let paint = if stroke { "paint.setStroke" } else { "paint.setFill" };
        s.execute(paint, &json!({"swatch": "Ink"})).unwrap();
        assert!(s.execute("color.contrast", &json!({"against": "#ffffff"})).is_ok(), "matching linked colors agree");
        s.execute("select.set", &json!({"ids": [first.0]})).unwrap();
        assert!(s.execute("color.contrast", &json!({"against": "#ffffff"})).is_ok(), "a single source has one answer");
    }
}

/// A hidden first source does not supply its link to the visible source's measurement.
#[test]
fn the_measured_link_belongs_to_the_first_visible_source() {
    for stroke in [false, true] {
        let (mut s, first) = spot_and_process_pair(stroke, true);
        std::sync::Arc::make_mut(&mut s.active_mut().unwrap().doc).node_mut(first).unwrap().visible = false;
        let shown = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
        assert!(ratio(&shown) < 1.01, "the hidden source's spot link does not replace the shown source's: {shown}");
    }
}

/// Different links are accepted when the adjustment recolors both paints to the same color.
#[test]
fn different_links_with_equal_adjusted_colors_have_one_answer() {
    let (mut s, _) = spot_and_process_pair(false, false);
    let r = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();
    assert!(ratio(&r) < 1.01, "both colors draw white: {r}");
}

/// A selected magenta square at (50, 50) over locked cyan art in a CMYK document, its fill row in
/// Multiply mode.
fn magenta_multiplied_over_cyan() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 160, "height": 160})).unwrap();
    s.execute("paint.setFill", &json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
    s.execute("paint.setFill", &json!({"color": {"c": 0, "m": 100, "y": 0, "k": 0}})).unwrap();
    s.execute("transparency.set", &json!({"item": fill_index(&s), "blend": "multiply"})).unwrap();
    s
}

/// A CMYK document blends inks, as the canvas draws it: magenta multiplied over cyan prints both
/// inks, which is not the product of their screen colors.
#[test]
fn a_cmyk_document_blends_inks_as_the_canvas_draws_them() {
    let mut s = magenta_multiplied_over_cyan();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let (p, drawn) = canvas_ratio(&s, &r);
    assert!((ratio(&r) - drawn).abs() < 0.02, "the canvas draws {p:?}: {r} against {drawn}");
    // Grouped, the group's mode blends with the art behind the group, read as inks.
    s.execute("transparency.set", &json!({"item": fill_index(&s), "blend": "normal"})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("transparency.set", &json!({"blend": "multiply", "opacity": 70})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let (p, drawn) = canvas_ratio(&s, &r);
    assert!((ratio(&r) - drawn).abs() < 0.02, "the canvas draws {p:?}: {r} against {drawn}");
}

/// In a CMYK document opacity mixes inks: black at 50 % over no ink shows as 50 % K.
#[test]
fn a_cmyk_document_mixes_inks_for_opacity() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
    let ink = |k: f64| json!({"c": 0, "m": 0, "y": 0, "k": k});
    let r = s.execute("color.contrast", &json!({"color": ink(100.0), "against": ink(0.0), "opacity": 50})).unwrap();
    let cms = vectorcraft_color::cms::active();
    let shown = |k: f32| cms.display_rgb(&vectorcraft_color::Color::cmyk(0.0, 0.0, 0.0, k));
    let want = vectorcraft_color::wcag::contrast_ratio(shown(0.5), shown(0.0));
    assert!((ratio(&r) - want).abs() < 1e-3, "{r} against {want}");
    // An RGB background shows separated into inks, as the color does.
    let same = s.execute("color.contrast", &json!({"color": "#00ff00", "against": "#00ff00", "opacity": 50})).unwrap();
    assert!((ratio(&same) - 1.0).abs() < 1e-3, "{same}");
}

/// With a rich black Appearance of Black, 100 % K alone in an image shows as the ink does, not as
/// black: a color at no opacity over it measures the background itself.
#[test]
fn a_cmyk_image_of_black_ink_alone_shows_its_own_color_under_rich_black() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
    s.prefs.black_on_screen = "rich".into();
    let inks = vectorcraft_doc::cmyk::Inks::new(200, 200, [0, 0, 0, 255].repeat(200 * 200)).unwrap();
    let tiff = vectorcraft_doc::ImageBlob::cmyk_tiff(&inks).unwrap();
    let data = vectorcraft_format::base64_encode(&tiff.bytes);
    s.execute("file.place", &json!({"name": "k.tif", "dataBase64": data, "at": [100, 100], "link": false})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap();
    s.execute("paint.setFill", &json!({"color": {"c": 0, "m": 0, "y": 0, "k": 100}})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 0})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    assert_ne!(r["against"], "#000000", "the image shows its ink's own color: {r}");
    assert!((ratio(&r) - 1.0).abs() < 0.02, "{r}");
}

/// With rich black enabled, pure K in Screen mode removes cyan from the backdrop and shows black.
#[test]
fn screen_reveals_rich_black_coverage_in_a_cmyk_backdrop() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
    s.prefs.black_on_screen = "rich".into();
    let rect = json!({"x": 50, "y": 50, "width": 100, "height": 100});
    let black = json!({"color": {"c": 0, "m": 0, "y": 0, "k": 100}});
    s.execute("shape.rectangle", &rect).unwrap();
    s.execute("paint.setFill", &black).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    s.execute("shape.rectangle", &rect).unwrap();
    s.execute("paint.setFill", &json!({"color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    s.execute("transparency.set", &json!({"blend": "multiply"})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    s.execute("shape.rectangle", &rect).unwrap();
    s.execute("paint.setFill", &black).unwrap();
    s.execute("transparency.set", &json!({"blend": "screen"})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    let (p, drawn) = canvas_ratio(&s, &r);
    assert_eq!(p, [0, 0, 0, 255]);
    assert!((ratio(&r) - drawn).abs() < 0.02, "the canvas draws {p:?}: {r} against {drawn}");
}

#[test]
fn for_takes_only_the_three_categories() {
    let mut s = Session::new();
    for bad in [json!("NormalText"), json!("aa"), json!(1), json!(true)] {
        let e = s.execute("color.contrast", &json!({"color": "#000000", "against": "#ffffff", "for": bad})).unwrap_err().to_string();
        assert!(e.contains("`for` must be one of normalText, largeText, graphics"), "{e}");
    }
}

/// Effective ancestor rows belong to one instance and cannot be restored after filtering.
#[test]
fn contrast_override_ancestor_rows_follow_contents() {
    use vectorcraft_doc::symbol_overrides::SymbolOverride;
    let mut s = black_square();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    let inst = vectorcraft_doc::NodeId(
        s.execute("symbol.new", &json!({"name": "Override", "ids": [group], "type": "dynamic"})).unwrap()["id"].as_u64().unwrap(),
    );
    let red = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
    Arc::make_mut(&mut s.active_mut().unwrap().doc).node_mut(inst).unwrap().extras_mut().symbol_overrides =
        vec![SymbolOverride { path: vec![], fill: Some(red), ..Default::default() }];
    s.active_mut().unwrap().selection.symbol_part = Some(vectorcraft_doc::SymbolPart { instance: inst, path: vec![0] });
    let before = s.active().unwrap().doc.clone();
    let e = s.execute("color.contrast", &json!({})).unwrap_err().to_string();
    assert!(e.contains("art above the selection"), "{e}");
    assert!(s.execute("color.contrast", &json!({"against": "#ffffff"})).is_ok());
    let art = &mut Arc::make_mut(&mut s.active_mut().unwrap().doc).symbols.iter_mut().find(|v| v.name == "Override").unwrap().art;
    // Later art away from the sample forces row filtering during the coverage read.
    let mut later = art.children().unwrap()[0].as_ref().clone();
    later.id = vectorcraft_doc::NodeId(u64::MAX - 1);
    later.transform(craft_geom::Affine::translate((300.0, 0.0)), false);
    Arc::make_mut(art).children_mut().unwrap().push(Arc::new(later));
    // The override inserts a new fill below Contents, ahead of this unpainted stroke.
    // Coverage must filter the inserted row too, without the renderer adding it back.
    Arc::make_mut(art).appearance.set_stroke(vectorcraft_color::Paint::None);
    Arc::make_mut(art).appearance.set_contents_at(1);
    let r = s.execute("color.contrast", &json!({})).unwrap();
    assert_eq!(r["against"], "#ff0000", "the effective row below Contents is the background");
    assert_eq!(s.active().unwrap().doc.node(inst).unwrap().extras().symbol_overrides, before.node(inst).unwrap().extras().symbol_overrides);
}

/// Hidden neutral subgroups must be excluded before knockout expansion, in both reads.
#[test]
fn contrast_knockout_excludes_earlier_subgroups() {
    let mut s = black_square();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let earlier = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    let selected = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    let later = s.execute("shape.rectangle", &json!({"x": 170, "y": 170, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    let later_group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [earlier, selected, later_group]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("transparency.set", &json!({"knockout": "on"})).unwrap();
    s.execute("select.set", &json!({"ids": [selected]})).unwrap();
    let r = s.execute("color.contrast", &json!({})).unwrap();
    assert_eq!(r["against"], "#ff0000", "earlier paint remains behind the selection");
    s.execute("select.set", &json!({"ids": [later]})).unwrap();
    s.execute("object.setBounds", &json!({"x": 90, "y": 90, "width": 20, "height": 20})).unwrap();
    s.execute("select.set", &json!({"ids": [selected]})).unwrap();
    let e = s.execute("color.contrast", &json!({})).unwrap_err().to_string();
    assert!(e.contains("art above the selection"), "visible later subgroup: {e}");
}

/// Both private reads retain the fixed bands and natural size of sliced symbols.
#[test]
fn contrast_private_symbols_keep_slice_placement() {
    for (later_x, size_case) in [(55, 0), (60, 0), (55, 1), (60, 1), (55, 2), (60, 2)] {
        let mut s = session();
        let mut ids = vec![];
        for (x, width, color) in [(50, 100, "#ff0000"), (60, 2, "#000000"), (later_x, 2, "#ffffff")] {
            ids.push(s.execute("shape.rectangle", &json!({"x": x, "y": 50, "width": width, "height": 100})).unwrap()["id"].as_u64().unwrap());
            s.execute("paint.setFill", &json!({"color": color})).unwrap();
            s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        }
        let inst = vectorcraft_doc::NodeId(
            s.execute("symbol.new", &json!({"name": "Sliced", "ids": ids, "type": "dynamic", "nineSlice": true})).unwrap()["id"].as_u64().unwrap(),
        );
        s.execute("object.setBounds", &json!({"x": 50, "y": 50, "width": 200, "height": 100, "reference": 0})).unwrap();
        // Missing or invalid source sizes use the default, even with stale private-name metadata.
        let doc = Arc::make_mut(&mut s.active_mut().unwrap().doc);
        let sizes = doc.unknown.get_mut(vectorcraft_doc::SYMBOL_SIZES).unwrap().as_object_mut().unwrap();
        sizes.insert("Sliced 2".into(), json!([1000, 1000]));
        match size_case {
            1 => {
                sizes.remove("Sliced");
            }
            2 => {
                sizes.insert("Sliced".into(), json!([-1, 100]));
            }
            _ => {}
        }
        s.active_mut().unwrap().selection.symbol_part = Some(vectorcraft_doc::SymbolPart { instance: inst, path: vec![1] });
        s.fill_active = true;
        if later_x == 60 {
            let e = s.execute("color.contrast", &json!({})).unwrap_err().to_string();
            assert!(e.contains("art above the selection"), "fixed-band overlap: {e}");
        } else {
            let r = s.execute("color.contrast", &json!({})).unwrap();
            assert_eq!(r["against"], "#ff0000", "the separate fixed-band object stays away");
        }
    }
}

/// Hidden sources cannot reappear under an ancestor's ID as generated 3D surfaces.
#[test]
fn contrast_excludes_hidden_sources_from_ancestor_3d_surfaces() {
    // A document group, a symbol group, an instance, and a group around an instance.
    let effects = ["threeD.rotate", "threeD.extrude", "threeD.inflate", "threeD.revolve"];
    for (effect_id, scope) in effects.into_iter().flat_map(|effect| (0..4).map(move |scope| (effect, scope))) {
        let mut s = black_square();
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        let selected = s.active().unwrap().selection.objects[0];
        let distant = s.execute("shape.rectangle", &json!({"x": 170, "y": 170, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [selected.0, distant]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        let effect = json!({"effect": effect_id, "params": {"rotationX": 0, "rotationY": 0, "rotationZ": 0}});
        if scope < 2 {
            s.execute("effect.apply", &effect).unwrap();
        }
        let instance = (scope > 0).then(|| {
            vectorcraft_doc::NodeId(
                s.execute("symbol.new", &json!({"name": "Rotated", "ids": [group], "type": "dynamic"})).unwrap()["id"].as_u64().unwrap(),
            )
        });
        if scope == 3 {
            s.execute("object.group", &json!({})).unwrap();
        }
        if scope >= 2 {
            s.execute("effect.apply", &effect).unwrap();
        }
        let later = s.execute("shape.rectangle", &json!({"x": 170, "y": 170, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [instance.unwrap_or(selected).0]})).unwrap();
        if let Some(instance) = instance {
            s.active_mut().unwrap().selection.symbol_part = Some(vectorcraft_doc::SymbolPart { instance, path: vec![0] });
        }
        let original = s.active().unwrap().doc.clone();
        let r = s.execute("color.contrast", &json!({"color": "#000000"})).unwrap();
        assert_eq!(r["against"], "#ffffff", "the selected geometry contributes no generated background");
        assert!(ratio(&r) > 20.0, "the distant art does not cover the sample: {r}");
        assert!(Arc::ptr_eq(&original, &s.active().unwrap().doc), "sampling leaves the original document untouched");
        let selection = s.active().unwrap().selection.clone();
        s.execute("select.set", &json!({"ids": [later]})).unwrap();
        s.execute("object.setBounds", &json!({"x": 90, "y": 90, "width": 20, "height": 20, "reference": 0})).unwrap();
        s.active_mut().unwrap().selection = selection;
        let e = s.execute("color.contrast", &json!({"color": "#000000"})).unwrap_err().to_string();
        assert!(e.contains("art above the selection"), "visible later art still blocks the read: {e}");
        assert!(s.execute("color.contrast", &json!({"color": "#000000", "against": "#ffffff"})).is_ok());
        let doc = Arc::make_mut(&mut s.active_mut().unwrap().doc);
        doc.remove(vectorcraft_doc::NodeId(later)).unwrap();
        if instance.is_some() {
            let art = &mut doc.symbols.iter_mut().find(|v| v.name == "Rotated").unwrap().art;
            let children = Arc::make_mut(art).children_mut().unwrap();
            let delta = children[0].geometric_bounds().unwrap().center() - children[1].geometric_bounds().unwrap().center();
            Arc::make_mut(&mut children[1]).transform(craft_geom::Affine::translate(delta), false);
        } else {
            let delta = doc.node(selected).unwrap().geometric_bounds().unwrap().center()
                - doc.node(vectorcraft_doc::NodeId(distant)).unwrap().geometric_bounds().unwrap().center();
            doc.node_mut(vectorcraft_doc::NodeId(distant)).unwrap().transform(craft_geom::Affine::translate(delta), false);
        }
        let e = s.execute("color.contrast", &json!({"color": "#000000"})).unwrap_err().to_string();
        assert!(e.contains("art above the selection"), "visible later generated surfaces still cover the sample: {e}");
    }
}

/// Excluded extrema still place the shared frame: the remaining solid rotates away from the read.
#[test]
fn contrast_preserves_ancestor_3d_projection_frame() {
    for effect_id in ["threeD.rotate", "threeD.extrude", "threeD.inflate", "threeD.revolve"] {
        for scope in 0..4 {
            for survivor_above in [false, true] {
                let mut s = session();
                let mut ids = vec![];
                // Reverse the stack to exercise both background and coverage copies. The
                // extremum and selected square are excluded from the coverage read; the
                // selected square and extremum are excluded from the background read.
                let xs = if survivor_above { [0, 50, 95] } else { [95, 50, 170] };
                for (i, x) in xs.into_iter().enumerate() {
                    let height = if i == 1 {
                        100
                    } else if effect_id == "threeD.revolve" {
                        20
                    } else {
                        10
                    };
                    let id = s
                        .execute("shape.rectangle", &json!({"x": x, "y": 100 - height / 2, "width": if i == 1 { 100 } else { 10 }, "height": height}))
                        .unwrap()["id"]
                        .as_u64()
                        .unwrap();
                    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
                    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
                    ids.push(id);
                }
                s.execute("select.set", &json!({"ids": ids})).unwrap();
                let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
                // A full Revolve is symmetric about its vertical axis: a quarter turn moves
                // its narrow vertical band away from the sample; the planes use a half turn.
                let turn = if effect_id == "threeD.revolve" { 90 } else { 180 };
                let effect = json!({"effect": effect_id, "params": {"rotationX": 0, "rotationY": 0, "rotationZ": turn}});
                if scope < 2 {
                    s.execute("effect.apply", &effect).unwrap();
                }
                let instance = (scope > 0)
                    .then(|| s.execute("symbol.new", &json!({"name": "Frame", "ids": [group], "type": "dynamic"})).unwrap()["id"].as_u64().unwrap());
                if scope == 3 {
                    s.execute("object.group", &json!({})).unwrap();
                }
                if scope >= 2 {
                    s.execute("effect.apply", &effect).unwrap();
                }
                s.execute("select.set", &json!({"ids": [instance.unwrap_or(ids[1])]})).unwrap();
                if let Some(instance) = instance {
                    s.active_mut().unwrap().selection.symbol_part =
                        Some(vectorcraft_doc::SymbolPart { instance: vectorcraft_doc::NodeId(instance), path: vec![1] });
                }
                let original = s.active().unwrap().doc.clone();
                let r = s.execute("color.contrast", &json!({"color": "#000000"}));
                let r = r.unwrap_or_else(|e| panic!("{effect_id}, scope {scope}, above {survivor_above}: {e}"));
                assert_eq!(r["against"], "#ffffff", "{effect_id}, scope {scope}, above {survivor_above}: {r}");
                assert!(Arc::ptr_eq(&original, &s.active().unwrap().doc));
            }
        }
    }
}

/// Selected clipping strokes paint after the clipped artwork, including inside symbols.
#[test]
fn contrast_selected_clipping_stroke_reads_clipped_art_below() {
    for (picked, stroked) in [false, true].into_iter().flat_map(|picked| [false, true].map(move |stroked| (picked, stroked))) {
        let mut s = session();
        let square = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 160, "height": 160})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        let clip = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [square, clip]})).unwrap();
        s.execute("object.clippingMask.make", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [clip]})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
        s.execute("stroke.set", &json!({"weight": 100})).unwrap();
        s.execute("paint.setStroke", &if stroked { json!({"color": "#000000"}) } else { json!({"none": true}) }).unwrap();
        if picked {
            let clip = vectorcraft_doc::NodeId(clip);
            let group = s.active().unwrap().doc.ancestry(clip).unwrap()[1];
            let clip_index = child_index(&s, clip);
            let instance = s.execute("symbol.new", &json!({"name": "Clip", "ids": [group.0], "type": "dynamic"})).unwrap()["id"].as_u64().unwrap();
            s.active_mut().unwrap().selection.symbol_part =
                Some(vectorcraft_doc::SymbolPart { instance: vectorcraft_doc::NodeId(instance), path: vec![clip_index] });
        }
        s.fill_active = !stroked;
        let r = s.execute("color.contrast", &json!({"color": "#000000"}));
        if stroked {
            let r = r.unwrap();
            assert_eq!(r["against"], "#ff0000", "picked={picked}: {r}");
        } else {
            let e = r.unwrap_err().to_string();
            assert!(e.contains("art above the selection"), "a clipping fill paints before the clipped art: {e}");
        }
        assert!(s.execute("color.contrast", &json!({"color": "#000000", "against": "#ffffff"})).is_ok());
    }
}

/// A clipping fill paints before clipped art; its stroke paints after it, in both walks.
#[test]
fn contrast_selected_clipping_paint_uses_the_active_pass() {
    for picked in [false, true] {
        let mut s = session();
        let square = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 160, "height": 160})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        let clip = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [square, clip]})).unwrap();
        s.execute("object.clippingMask.make", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [clip]})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
        s.execute("stroke.set", &json!({"weight": 1})).unwrap();
        s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
        if picked {
            let clip = vectorcraft_doc::NodeId(clip);
            let group = s.active().unwrap().doc.ancestry(clip).unwrap()[1];
            let clip_index = child_index(&s, clip);
            let instance = s.execute("symbol.new", &json!({"name": "Clip", "ids": [group.0], "type": "dynamic"})).unwrap()["id"].as_u64().unwrap();
            s.active_mut().unwrap().selection.symbol_part =
                Some(vectorcraft_doc::SymbolPart { instance: vectorcraft_doc::NodeId(instance), path: vec![clip_index] });
        }
        for stroke in [false, true] {
            s.fill_active = !stroke;
            let r = s.execute("color.contrast", &json!({}));
            if stroke {
                let r = r.unwrap();
                assert_eq!(r["against"], "#ff0000", "picked={picked}: {r}");
            } else {
                let e = r.unwrap_err().to_string();
                assert!(e.contains("art above the selection"), "picked={picked}: a clipping fill paints before clipped art: {e}");
            }
            assert!(s.execute("color.contrast", &json!({"against": "#ffffff"})).is_ok());
        }
    }
}

/// Hidden profiles keep their projection frame but contribute no generated edges.
#[test]
fn contrast_excludes_selected_wireframe_sources() {
    let mut s = session();
    let triangle = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    {
        let doc = Arc::make_mut(&mut s.active_mut().unwrap().doc);
        let n = doc.node_mut(vectorcraft_doc::NodeId(triangle)).unwrap();
        if let vectorcraft_doc::NodeKind::Path { path, live, .. } = &mut n.kind {
            *live = None;
            *path = craft_geom::PathData::single(craft_geom::SubPath::new(
                [(50.0, 50.0), (150.0, 50.0), (50.0, 150.0)]
                    .into_iter()
                    .map(|(x, y)| craft_geom::Anchor::corner(craft_geom::Point::new(x, y)))
                    .collect(),
                true,
            ));
        }
    }
    let later = s.execute("shape.rectangle", &json!({"x": 170, "y": 170, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [triangle, later]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute(
        "effect.apply",
        &json!({"effect": "threeD.rotate", "params": {"rotationX": 0, "rotationY": 0, "rotationZ": 0, "render": {"mode": "wireframe"}}}),
    )
    .unwrap();
    s.execute("select.set", &json!({"ids": [triangle]})).unwrap();
    let r = s.execute("color.contrast", &json!({"color": "#000000"})).unwrap();
    assert_eq!(r["against"], "#ffffff", "{r}");
    let selection = s.active().unwrap().selection.clone();
    s.execute("select.set", &json!({"ids": [later]})).unwrap();
    s.execute("object.setBounds", &json!({"x": 100, "y": 90, "width": 10, "height": 20, "reference": 0})).unwrap();
    s.active_mut().unwrap().selection = selection;
    let e = s.execute("color.contrast", &json!({"color": "#000000"})).unwrap_err().to_string();
    assert!(e.contains("art above the selection"), "{e}");
    assert!(s.execute("color.contrast", &json!({"color": "#000000", "against": "#ffffff"})).is_ok());
}

#[test]
fn contrast_measures_the_selected_automatic_point_on_type() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop, Paint};

    let mut s = session();
    // The automatic points lie on the box of the type, not on its frame: this line is wide enough for four columns.
    let id = NodeId(
        s.execute(
            "text.create",
            &json!({
                "x": 10, "y": 10, "text": "ABABABABAB", "area": {"width": 240, "height": 40}
            }),
        )
        .unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Freeform, stops))));
    s.edit("Text fixture", |doc, _| {
        let NodeKind::Text(text) = &mut doc.node_mut(id).unwrap().kind else { panic!("expected text") };
        text.runs[0].style.fill = gradient;
        Ok(())
    })
    .unwrap();
    s.select_tool("type", Default::default()).unwrap();
    s.set_tool_option("textSelection", &json!({"editing": id.0, "anchor": 0, "caret": 2}));
    let (freeform, _) = s.proxy_freeform(false).unwrap();
    let last = freeform.points.len() - 1;
    assert!(last >= 4);
    s.execute("paint.freeform.selectPoint", &json!({"index": last})).unwrap();

    let measured = s.execute("color.contrast", &json!({"against": "#ffffff"})).unwrap();

    assert!((ratio(&measured) - 1.0).abs() < 1e-3, "{measured}");
}
