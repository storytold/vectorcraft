//! Recolor Artwork (M3.78): colour reduction, preserve rules, recolour methods, Limit to Library,
//! randomize; Edit Color Group (M3.79).

use serde_json::{Value, json};
use vectorcraft_color::Color;
use vectorcraft_doc::Node;

use crate::cmd::color_value;
use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
    s
}

fn run(s: &mut Session, cmd: &str, p: Value) -> Value {
    s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

/// A rectangle filled with `fill` (any colour the paint commands take).
fn rect(s: &mut Session, fill: Value) -> NodeId {
    let n = s.doc().map_or(0, |st| st.doc.layers[0].children().map_or(0, |c| c.len())) as f64;
    let id = NodeId(run(s, "shape.rectangle", json!({"x": 10.0 + 20.0 * n, "y": 10, "width": 15, "height": 15}))["id"].as_u64().unwrap());
    run(s, "paint.setFill", json!({"ids": [id.0], "color": fill}));
    run(s, "paint.setStroke", json!({"ids": [id.0], "none": true}));
    id
}

fn fill(s: &Session, id: NodeId) -> Color {
    s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint().color().unwrap()
}

fn select_all(s: &mut Session) {
    run(s, "select.all", json!({}));
}

fn keys(v: &Value) -> Vec<String> {
    v.as_array().unwrap().iter().map(|k| k.as_str().unwrap().to_string()).collect()
}

fn close(a: Color, b: Color) -> bool {
    let v = |c: Color| match c {
        Color::Cmyk { c, m, y, k } => vec![c, m, y, k],
        Color::Rgb { r, g, b } => vec![r, g, b],
        Color::Gray { k } => vec![k],
        Color::Lab { l, a, b } => vec![l / 100.0, a / 100.0, b / 100.0],
    };
    a.model() == b.model() && v(a).iter().zip(v(b)).all(|(x, y)| (x - y).abs() < 2e-3)
}

#[test]
fn five_colours_reduce_to_two() {
    let mut s = session();
    for c in ["#ff0000", "#e01010", "#0000ff", "#1010e0", "#ff3030"] {
        rect(&mut s, json!(c));
    }
    select_all(&mut s);
    assert_eq!(run(&mut s, "recolor.colors", json!({}))["colors"].as_array().unwrap().len(), 5);
    let r = run(&mut s, "recolor.reduce", json!({"colors": 2}));
    let map = r["map"].as_array().unwrap();
    assert_eq!(map.len(), 2);
    let mut sizes: Vec<usize> = map.iter().map(|row| row["from"].as_array().unwrap().len()).collect();
    sizes.sort();
    assert_eq!(sizes, [2, 3], "blues and reds");
    assert_eq!(r["method"], "scaleTints");
    // Exact: each row becomes one colour.
    run(&mut s, "recolor.apply", json!({"map": r["map"], "method": "exact"}));
    let after = run(&mut s, "recolor.colors", json!({}));
    assert_eq!(after["colors"].as_array().unwrap().len(), 2, "{after}");
    // One undo step.
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(run(&mut s, "recolor.colors", json!({}))["colors"].as_array().unwrap().len(), 5);
    // Without a count every colour is its own row.
    assert_eq!(run(&mut s, "recolor.reduce", json!({}))["map"].as_array().unwrap().len(), 5);
    // A count larger than the number of colors also keeps every color in its own row. A 32-bit build read 2^32 + 2 as 2.
    assert_eq!(run(&mut s, "recolor.reduce", json!({"colors": (1u64 << 32) + 2}))["map"].as_array().unwrap().len(), 5);
}

#[test]
fn colors_with_nothing_selected_come_from_all_the_art() {
    let mut s = session();
    let red = rect(&mut s, json!("#ff0000"));
    let blue = rect(&mut s, json!("#0000ff"));
    run(&mut s, "select.set", json!({"ids": []}));
    let hexes = |v: &Value| v["colors"].as_array().unwrap().iter().map(|c| c["hex"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    let mut all = hexes(&run(&mut s, "recolor.colors", json!({})));
    all.sort();
    assert_eq!(all, ["#0000ff", "#ff0000"]);
    assert!(s.doc().unwrap().selection.objects.is_empty(), "the selection is left as it was");
    assert_eq!(run(&mut s, "recolor.reduce", json!({}))["map"].as_array().unwrap().len(), 2);
    // `ids` names the objects; otherwise the selection does.
    assert_eq!(hexes(&run(&mut s, "recolor.colors", json!({"ids": [blue.0]}))), ["#0000ff"]);
    // An id listed twice counts once.
    let once = run(&mut s, "recolor.colors", json!({"ids": [red.0]}))["colors"].clone();
    assert_eq!(run(&mut s, "recolor.colors", json!({"ids": [red.0, red.0]}))["colors"], once);
    assert_eq!(run(&mut s, "recolor.reduce", json!({"ids": [red.0]}))["map"][0]["from"], json!(["rgb 255 0 0"]));
    run(&mut s, "select.set", json!({"ids": [red.0]}));
    assert_eq!(hexes(&run(&mut s, "recolor.colors", json!({}))), ["#ff0000"]);
    let e = s.execute("recolor.colors", &json!({"ids": [9999]})).unwrap_err().to_string();
    assert!(e.contains("no such object id 9999"), "{e}");
    // Recolor Artwork still recolors only what is selected.
    run(&mut s, "select.set", json!({"ids": []}));
    assert!(s.execute("recolor.apply", &json!({"map": {"#ff0000": "#00ff00"}})).is_err());
    assert_eq!(fill(&s, red).to_hex(), "#ff0000");
}

#[test]
fn colors_with_nothing_selected_leave_out_what_select_all_leaves_out() {
    let mut s = session();
    rect(&mut s, json!("#ff0000"));
    let hidden = rect(&mut s, json!("#0000ff"));
    let locked = rect(&mut s, json!("#00ff00"));
    run(&mut s, "object.hide", json!({"ids": [hidden.0]}));
    run(&mut s, "object.lock", json!({"ids": [locked.0]}));
    // A hidden layer and a locked layer, each holding a rectangle.
    for (fill, props) in [("#ffff00", json!({"visible": false})), ("#ff00ff", json!({"locked": true}))] {
        let layer = run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap();
        let id = run(&mut s, "shape.rectangle", json!({"x": 300, "y": 10, "width": 15, "height": 15}))["id"].as_u64().unwrap();
        run(&mut s, "paint.setFill", json!({"ids": [id], "color": fill}));
        assert_eq!(s.doc().unwrap().doc.layer_containing(NodeId(id)), Some(NodeId(layer)));
        let mut p = props;
        p["id"] = json!(layer);
        run(&mut s, "layer.setProps", p);
    }
    let hexes = |v: &Value| v["colors"].as_array().unwrap().iter().map(|c| c["hex"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    run(&mut s, "select.set", json!({"ids": []}));
    let none = hexes(&run(&mut s, "recolor.colors", json!({})));
    assert_eq!(none, ["#ff0000"]);
    assert_eq!(run(&mut s, "recolor.reduce", json!({}))["map"], json!([{"from": ["rgb 255 0 0"], "to": "rgb 255 0 0"}]));
    select_all(&mut s);
    assert_eq!(hexes(&run(&mut s, "recolor.colors", json!({}))), none, "the same colors as after Select All");
    // `ids` still reads hidden and locked objects.
    assert_eq!(hexes(&run(&mut s, "recolor.colors", json!({"ids": [hidden.0]}))), ["#0000ff"]);
}

#[test]
fn used_colors_list_the_most_used_first_with_their_colors() {
    let mut s = session();
    let reds: Vec<NodeId> = (0..3).map(|_| rect(&mut s, json!("#ff0000"))).collect();
    let blue = rect(&mut s, json!({"c": 100, "m": 100, "y": 0, "k": 0}));
    run(&mut s, "select.set", json!({"ids": []}));
    let r = run(&mut s, "color.used", json!({}));
    assert_eq!(r["selection"], false, "{r}");
    let colors = r["colors"].as_array().unwrap();
    assert_eq!(colors.len(), 2, "{r}");
    assert_eq!((colors[0]["key"].as_str(), colors[0]["hex"].as_str(), colors[0]["count"].as_u64()), (Some("rgb 255 0 0"), Some("#ff0000"), Some(3)));
    assert_eq!(colors[1]["count"], 1);
    let first = run(&mut s, "color.used", json!({"limit": 1}));
    assert_eq!(first["colors"], json!([colors[0]]), "`limit` keeps the most used");
    assert_eq!((r["uses"].clone(), first["uses"].clone()), (json!(4), json!(4)), "`uses` counts every color");
    // `color` is the color in its own model, which the paint commands take back.
    assert_eq!(colors[1]["color"]["model"], "cmyk", "{r}");
    assert!(close(color_value(&colors[1]["color"]).unwrap(), fill(&s, blue)));
    // The selection's colors while something is selected; `selection: false` reads all the art.
    run(&mut s, "select.set", json!({"ids": [blue.0]}));
    let r = run(&mut s, "color.used", json!({}));
    assert_eq!((r["selection"].clone(), r["colors"].as_array().unwrap().len()), (json!(true), 1), "{r}");
    let all = run(&mut s, "color.used", json!({"selection": false}));
    assert_eq!((all["selection"].clone(), all["colors"][0]["count"].clone()), (json!(false), json!(3)), "{all}");
    assert_eq!(s.doc().unwrap().selection.objects, [blue], "the selection is left as it was");
    // A hidden object's color is left out with nothing selected, as Select All leaves it out.
    run(&mut s, "object.hide", json!({"ids": [reds[0].0]}));
    assert_eq!(run(&mut s, "color.used", json!({"selection": false}))["colors"][0]["count"], 2);
    let e = s.execute("color.used", &json!({"selection": "no"})).unwrap_err().to_string();
    assert!(e.contains("`selection` must be true or false"), "{e}");
    assert!(s.execute("color.used", &json!({"ids": [blue.0]})).is_err(), "an unknown key is refused");
}

#[test]
fn used_colors_name_the_swatch_and_tint_a_color_is_linked_to() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": {"c": 0, "m": 100, "y": 60, "k": 0}, "spot": true}));
    let tinted = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [tinted.0], "swatch": "Ink", "tint": 40}));
    run(&mut s, "select.set", json!({"ids": []}));
    let r = run(&mut s, "color.used", json!({}));
    let c = &r["colors"][0];
    assert_eq!(c["swatch"].as_str(), Some("Ink"), "{r}");
    assert!((c["tint"].as_f64().unwrap() - 40.0).abs() < 1e-4, "{r}");
    // recolor.colors keeps its own fields.
    assert_eq!(run(&mut s, "recolor.colors", json!({}))["colors"][0].get("tint"), None);
    // A swatch of paper white looks the same at every tint; the tint comes from the paint.
    run(&mut s, "swatch.new", json!({"name": "Paper", "color": {"c": 0, "m": 0, "y": 0, "k": 0}, "spot": true}));
    let paper = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [paper.0], "swatch": "Paper", "tint": 33.333}));
    run(&mut s, "select.set", json!({"ids": [paper.0]}));
    let c = run(&mut s, "color.used", json!({}))["colors"][0].clone();
    assert_eq!(c["swatch"].as_str(), Some("Paper"), "{c}");
    // The tint is the paint's own, unrounded.
    let vectorcraft_color::Paint::Solid { tint, .. } = s.doc().unwrap().doc.node(paper).unwrap().appearance.fill_paint() else {
        panic!("a solid fill")
    };
    assert_eq!((c["tint"].as_f64().unwrap() / 100.0) as f32, tint, "{c}");
    assert!((tint - 0.33333).abs() < 1e-5);
    // A pattern's tile keeps its tint as well.
    run(&mut s, "select.set", json!({"ids": [paper.0]}));
    run(&mut s, "object.pattern.make", json!({"name": "Sheet", "width": 20, "height": 20}));
    run(&mut s, "object.pattern.done", json!({}));
    let filled = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [filled.0], "swatch": "Sheet"}));
    run(&mut s, "select.set", json!({"ids": [filled.0]}));
    let c = run(&mut s, "color.used", json!({}))["colors"][0].clone();
    assert_eq!(c["swatch"].as_str(), Some("Paper"), "{c}");
    assert_eq!((c["tint"].as_f64().unwrap() / 100.0) as f32, tint, "{c}");
}

#[test]
fn used_colors_read_the_tiles_of_patterns_used_inside_pattern_tiles() {
    let mut s = session();
    let red = rect(&mut s, json!("#ff0000"));
    run(&mut s, "select.set", json!({"ids": [red.0]}));
    run(&mut s, "object.pattern.make", json!({"name": "Inner", "width": 20, "height": 20}));
    run(&mut s, "object.pattern.done", json!({}));
    let middle = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [middle.0], "swatch": "Inner"}));
    run(&mut s, "select.set", json!({"ids": [middle.0]}));
    run(&mut s, "object.pattern.make", json!({"name": "Outer", "width": 20, "height": 20}));
    run(&mut s, "object.pattern.done", json!({}));
    let square = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [square.0], "swatch": "Outer"}));
    // The inner tile's square is stroked with the outer pattern, so the two patterns use each other.
    let outer = s.doc().unwrap().doc.node(square).unwrap().appearance.fill_paint().clone();
    let st = s.doc_mut().unwrap();
    let doc = std::sync::Arc::make_mut(&mut st.doc);
    let tile = doc.pattern_mut("Inner").unwrap().art.first_mut().unwrap();
    std::sync::Arc::make_mut(tile).appearance.set_stroke(outer);
    run(&mut s, "select.set", json!({"ids": [square.0]}));
    let r = run(&mut s, "color.used", json!({}));
    let colors = r["colors"].as_array().unwrap();
    assert_eq!(colors.iter().map(|c| (c["hex"].as_str(), c["count"].as_u64())).collect::<Vec<_>>(), [(Some("#ff0000"), Some(1))], "{r}");
}

#[test]
fn used_colors_give_no_swatch_for_a_stop_that_mixes_its_ink_with_process_inks() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": {"c": 0, "m": 100, "y": 60, "k": 0}, "spot": true}));
    let shape = rect(&mut s, json!("#000000"));
    let mixed = Color::Cmyk { c: 0.3, m: 0.5, y: 0.3, k: 0.0 };
    let stop = |color, plates| GradientStop { swatch: Some("Ink".into()), tint: 0.5, plates, ..GradientStop::new(0.0, color) };
    let mut end = stop(Color::Cmyk { c: 0.0, m: 0.5, y: 0.3, k: 0.0 }, None);
    end.offset = 1.0;
    let g = Gradient::new(GradientKind::Linear, vec![stop(mixed, Some([0.3, 0.0, 0.0, 0.0])), end]);
    let st = s.doc_mut().unwrap();
    std::sync::Arc::make_mut(&mut st.doc).node_mut(shape).unwrap().appearance.set_fill(Paint::Gradient(Box::new(GradientPaint::new(g))));
    let r = run(&mut s, "color.used", json!({}));
    let entry = |key: &str| r["colors"].as_array().unwrap().iter().find(|c| c["key"] == key).cloned().unwrap();
    let mix = entry("cmyk 30 50 30 0");
    assert_eq!((mix.get("swatch"), mix.get("tint")), (None, None), "{r}");
    assert_eq!(entry("cmyk 0 50 30 0")["swatch"], "Ink", "{r}");
    // recolor.colors keeps the swatch it lists.
    let listed = run(&mut s, "recolor.colors", json!({}));
    let colors = listed["colors"].as_array().unwrap();
    assert!(!colors.is_empty() && colors.iter().all(|c| c["swatch"] == "Ink"), "{listed}");
}

#[test]
fn used_colors_take_the_swatch_of_a_plain_use_painted_after_a_mixed_stop_of_the_same_color() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": {"c": 0, "m": 100, "y": 60, "k": 0}, "spot": true}));
    let shape = rect(&mut s, json!("#000000"));
    let plain = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [plain.0], "swatch": "Ink", "tint": 50}));
    let ink = fill(&s, plain);
    // The stop below the plain fill has the same color, and process plates that add nothing.
    let stop = GradientStop { swatch: Some("Ink".into()), tint: 0.5, plates: Some([0.0; 4]), ..GradientStop::new(0.0, ink) };
    let mut end = stop.clone();
    end.offset = 1.0;
    let g = Gradient::new(GradientKind::Linear, vec![stop, end]);
    let st = s.doc_mut().unwrap();
    std::sync::Arc::make_mut(&mut st.doc).node_mut(shape).unwrap().appearance.set_fill(Paint::Gradient(Box::new(GradientPaint::new(g))));
    run(&mut s, "select.set", json!({"ids": []}));
    let r = run(&mut s, "color.used", json!({}));
    let c = r["colors"].as_array().unwrap().iter().find(|c| c["count"] == 3).cloned().unwrap();
    assert_eq!((c["swatch"].as_str(), c["tint"].as_f64()), (Some("Ink"), Some(50.0)), "{r}");
}

#[test]
fn recolor_colors_keeps_the_swatch_of_the_first_linked_use_when_a_mixed_stop_comes_first() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": {"c": 0, "m": 100, "y": 60, "k": 0}, "spot": true}));
    run(&mut s, "swatch.new", json!({"name": "Other", "color": {"c": 0, "m": 100, "y": 60, "k": 0}, "spot": true}));
    let shape = rect(&mut s, json!("#000000"));
    let plain = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [plain.0], "swatch": "Other", "tint": 50}));
    let ink = fill(&s, plain);
    // The stop below the plain fill has the same color, linked to another swatch, with process
    // plates that add nothing.
    let stop = GradientStop { swatch: Some("Ink".into()), tint: 0.5, plates: Some([0.0; 4]), ..GradientStop::new(0.0, ink) };
    let mut end = stop.clone();
    end.offset = 1.0;
    let g = Gradient::new(GradientKind::Linear, vec![stop, end]);
    let st = s.doc_mut().unwrap();
    std::sync::Arc::make_mut(&mut st.doc).node_mut(shape).unwrap().appearance.set_fill(Paint::Gradient(Box::new(GradientPaint::new(g))));
    run(&mut s, "select.set", json!({"ids": []}));
    let three = |r: &Value| r["colors"].as_array().unwrap().iter().find(|c| c["count"] == 3).cloned().unwrap();
    let used = run(&mut s, "color.used", json!({}));
    assert_eq!(three(&used)["swatch"], "Other", "{used}");
    let listed = run(&mut s, "recolor.colors", json!({}));
    assert_eq!(three(&listed)["swatch"], "Ink", "recolor.colors names the first linked use: {listed}");
}

#[test]
fn colors_with_nothing_selected_leave_out_hidden_and_locked_objects_in_groups() {
    let mut s = session();
    rect(&mut s, json!("#ff0000"));
    let hidden = rect(&mut s, json!("#0000ff"));
    let locked = rect(&mut s, json!("#00ff00"));
    // A group inside the group, holding a hidden rectangle.
    let inner_hidden = rect(&mut s, json!("#ffff00"));
    run(&mut s, "select.set", json!({"ids": [inner_hidden.0]}));
    run(&mut s, "object.group", json!({}));
    select_all(&mut s);
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 1, "one group holds the art");
    run(&mut s, "object.hide", json!({"ids": [hidden.0, inner_hidden.0]}));
    run(&mut s, "object.lock", json!({"ids": [locked.0]}));
    let hexes = |v: &Value| {
        let mut h = v["colors"].as_array().unwrap().iter().map(|c| c["hex"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        h.sort();
        h
    };
    run(&mut s, "select.set", json!({"ids": []}));
    assert_eq!(hexes(&run(&mut s, "recolor.colors", json!({}))), ["#ff0000"]);
    assert_eq!(run(&mut s, "recolor.reduce", json!({}))["map"], json!([{"from": ["rgb 255 0 0"], "to": "rgb 255 0 0"}]));
    // Isolation mode reads the same objects of the group.
    run(&mut s, "object.isolate", json!({"id": g.0}));
    assert_eq!(hexes(&run(&mut s, "recolor.colors", json!({}))), ["#ff0000"]);
    run(&mut s, "object.exitIsolation", json!({}));
    // The group named in `ids`, or selected, is read with everything it holds.
    let all = ["#0000ff", "#00ff00", "#ff0000", "#ffff00"];
    assert_eq!(hexes(&run(&mut s, "recolor.colors", json!({"ids": [g.0]}))), all);
    run(&mut s, "select.set", json!({"ids": [g.0]}));
    assert_eq!(hexes(&run(&mut s, "recolor.colors", json!({}))), all);
}

#[test]
fn preserve_flags_leave_neutrals_out() {
    let mut s = session();
    for c in [json!("#ffffff"), json!("#000000"), json!({"gray": 50}), json!("#ff0000")] {
        rect(&mut s, c);
    }
    select_all(&mut s);
    let r = run(&mut s, "recolor.reduce", json!({}));
    assert_eq!(keys(&r["preserved"]), ["rgb 0 0 0", "rgb 255 255 255"]);
    assert_eq!(r["map"].as_array().unwrap().len(), 2, "the grey and the red");
    let r = run(&mut s, "recolor.reduce", json!({"preserve": {"white": false, "black": false, "grays": true}}));
    assert_eq!(keys(&r["preserved"]), ["gray 50"]);
    assert_eq!(r["map"].as_array().unwrap().len(), 3);
}

#[test]
fn scale_and_preserve_tints_keep_tint_ratios() {
    let mut s = session();
    let full = rect(&mut s, json!({"c": 0, "m": 100, "y": 100, "k": 0}));
    let tint = rect(&mut s, json!({"c": 0, "m": 40, "y": 40, "k": 0}));
    select_all(&mut s);
    let r = run(&mut s, "recolor.reduce", json!({"colors": 1}));
    let row = &r["map"][0];
    assert_eq!(keys(&row["from"]), ["cmyk 0 100 100 0", "cmyk 0 40 40 0"], "the darkest colour leads the row");
    for method in ["scaleTints", "preserveTints"] {
        run(&mut s, "recolor.apply", json!({"map": [{"from": row["from"], "to": "cmyk 100 50 0 0"}], "method": method}));
        assert!(close(fill(&s, full), Color::cmyk(1.0, 0.5, 0.0, 0.0)), "{method}");
        assert!(close(fill(&s, tint), Color::cmyk(0.4, 0.2, 0.0, 0.0)), "{method}: {:?}", fill(&s, tint));
        run(&mut s, "edit.undo", json!({}));
    }
    // Exact makes both the new colour.
    run(&mut s, "recolor.apply", json!({"map": [{"from": row["from"], "to": "cmyk 100 50 0 0"}]}));
    assert!(close(fill(&s, tint), Color::cmyk(1.0, 0.5, 0.0, 0.0)));
}

#[test]
fn cmyk_colours_keep_their_identity_and_model() {
    let mut s = session();
    let cmyk = rect(&mut s, json!({"c": 0, "m": 100, "y": 100, "k": 0}));
    let shown = Color::cmyk(0.0, 1.0, 1.0, 0.0).to_hex();
    // An RGB colour that looks the same is a different colour.
    let rgb = rect(&mut s, json!(shown));
    select_all(&mut s);
    let listed: Vec<String> =
        run(&mut s, "recolor.colors", json!({}))["colors"].as_array().unwrap().iter().map(|c| c["key"].as_str().unwrap().to_string()).collect();
    assert_eq!(listed.len(), 2, "{listed:?}");
    assert!(listed.contains(&"cmyk 0 100 100 0".to_string()));
    run(&mut s, "recolor.apply", json!({"map": {"cmyk 0 100 100 0": "cmyk 100 0 0 0"}}));
    assert_eq!(fill(&s, cmyk), Color::cmyk(1.0, 0.0, 0.0, 0.0), "exact CMYK values survive");
    assert!(matches!(fill(&s, rgb), Color::Rgb { .. }) && fill(&s, rgb).to_hex() == shown, "the RGB lookalike is untouched");
    // A new colour given in RGB still lands in CMYK.
    run(&mut s, "recolor.apply", json!({"map": {"cmyk 100 0 0 0": "#00ff00"}, "method": "scaleTints"}));
    assert!(matches!(fill(&s, cmyk), Color::Cmyk { .. }));
    // Hex keys still match every colour shown as that hex.
    run(&mut s, "recolor.apply", json!({"map": {shown.as_str(): "#0000ff"}}));
    assert_eq!(fill(&s, rgb).to_hex(), "#0000ff");
}

#[test]
fn lab_colours_keep_their_identity_and_model() {
    let mut s = session();
    let lab = rect(&mut s, json!({"l": 55, "a": 60, "b": 40}));
    let rgb = rect(&mut s, json!(Color::lab(55.0, 60.0, 40.0).to_hex()));
    select_all(&mut s);
    let r = run(&mut s, "recolor.reduce", json!({}));
    let rows: Vec<Vec<String>> = r["map"].as_array().unwrap().iter().map(|row| keys(&row["from"])).collect();
    assert!(rows.contains(&vec!["lab 55 60 40".to_string()]) && rows.len() == 2, "{rows:?}");
    run(&mut s, "recolor.apply", json!({"map": {"lab 55 60 40": "#00ff00"}, "method": "scaleTints"}));
    assert!(matches!(fill(&s, lab), Color::Lab { .. }), "the Lab colour stays Lab");
    assert_eq!(fill(&s, lab).to_hex(), "#00ff00");
    assert!(matches!(fill(&s, rgb), Color::Rgb { .. }) && fill(&s, rgb).to_hex() != "#00ff00", "its RGB lookalike is untouched");
}

#[test]
fn tints_of_a_global_swatch_share_its_row() {
    let mut s = session();
    let brand = Color::cmyk(0.0, 0.8, 0.9, 0.0);
    run(&mut s, "swatch.new", json!({"name": "Brand", "color": {"c": 0, "m": 80, "y": 90, "k": 0}, "global": true}));
    let full = rect(&mut s, json!("#00ff00"));
    let tint = rect(&mut s, json!("#00ff00"));
    let other = rect(&mut s, json!("#0000ff"));
    // Both linked to the swatch; the second as a 50% tint.
    run(&mut s, "paint.setFill", json!({"ids": [full.0], "swatch": "Brand"}));
    run(&mut s, "paint.setFill", json!({"ids": [tint.0], "swatch": "Brand", "tint": 50}));
    assert!(close(fill(&s, tint), brand.tinted(0.5)));
    select_all(&mut s);
    let colors = run(&mut s, "recolor.colors", json!({}));
    assert!(colors["colors"].as_array().unwrap().iter().filter(|c| c["swatch"] == "Brand").count() == 2, "{colors}");
    let r = run(&mut s, "recolor.reduce", json!({}));
    let map = r["map"].as_array().unwrap();
    assert_eq!(map.len(), 2, "the swatch and its tint in one row, the blue in another");
    let brand_row = map.iter().find(|row| row["from"].as_array().unwrap().len() == 2).unwrap();
    assert_eq!(brand_row["to"], "cmyk 0 80 90 0", "the swatch's colour leads its row");
    let blue_row = map.iter().find(|row| row["from"][0] == "rgb 0 0 255").unwrap();
    let rows = json!([{"from": brand_row["from"], "to": "cmyk 100 0 0 0"}, {"from": blue_row["from"], "to": null}]);
    run(&mut s, "recolor.apply", json!({"map": rows, "method": "scaleTints"}));
    assert!(close(fill(&s, tint), Color::cmyk(0.5, 0.0, 0.0, 0.0)), "{:?}", fill(&s, tint));
    assert_eq!(fill(&s, other).to_hex(), "#0000ff", "a row without a new colour is left alone");
}

#[test]
fn limit_to_library_snaps_new_colours() {
    let mut s = session();
    rect(&mut s, json!("#f01020"));
    rect(&mut s, json!("#2040e0"));
    select_all(&mut s);
    let r = run(&mut s, "recolor.reduce", json!({"limitTo": "web-safe-216"}));
    let web = |k: &Value| {
        let c = color_value(k).unwrap();
        c.to_rgb().iter().all(|v| ((v * 5.0).round() - v * 5.0).abs() < 1e-3)
    };
    let map = r["map"].as_array().unwrap();
    assert_eq!(map.len(), 2, "a row for each color: {r}");
    assert!(map.iter().all(|row| web(&row["to"])), "{r}");
    run(&mut s, "recolor.apply", json!({"map": {"#f01020": "#f01020"}, "limitTo": "Web Safe 216"}));
    let hexes: Vec<Value> = run(&mut s, "recolor.colors", json!({}))["colors"].as_array().unwrap().iter().map(|c| c["hex"].clone()).collect();
    assert!(hexes.contains(&json!("#ff0033")) && !hexes.contains(&json!("#f01020")), "{hexes:?}");
    assert!(s.execute("recolor.reduce", &json!({"limitTo": "nope"})).is_err());
}

#[test]
fn methods_and_bad_params() {
    let mut s = session();
    rect(&mut s, json!("#ff0000"));
    select_all(&mut s);
    assert!(s.execute("recolor.apply", &json!({"map": {"#ff0000": "#00ff00"}, "method": "nope"})).is_err());
    assert!(s.execute("recolor.apply", &json!({"map": {"#ff0000": "nonsense"}})).is_err());
    // A current or new color with an alpha part (`#rrggbbaa` or `#rgba`) is refused.
    let undo = s.doc().unwrap().history.undo.len();
    for (from, to) in [("#ff000080", "#00ff00"), ("ff000080", "#00ff00"), ("#ff0000", "#00ff0080"), ("#ff0000", "#0f08")] {
        assert!(s.execute("recolor.apply", &json!({"map": {from: to}})).is_err(), "{from} {to}");
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    assert!(s.execute("recolor.apply", &json!({})).is_err());
    run(&mut s, "select.none", json!({}));
    assert!(s.execute("recolor.apply", &json!({"map": {}})).is_err(), "needs art or a group");
}

/// A row with no current colors (Recolor Artwork's New Row) recolors nothing, and records no
/// undo step on its own; beside it the other rows recolor as before, and the weights and
/// randomize keep it. A row without `from`, or with a bad current color, is still refused.
#[test]
fn an_empty_row_recolors_nothing() {
    let mut s = session();
    let red = rect(&mut s, json!("#ff0000"));
    let blue = rect(&mut s, json!("#0000ff"));
    select_all(&mut s);
    let undo = s.doc().unwrap().history.undo.len();
    let empty = json!({"from": [], "to": "rgb 0 255 0"});
    let r = run(&mut s, "recolor.apply", json!({"map": [empty]}));
    assert_eq!(r["changed"], json!(0));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "no undo step");
    let map = json!([empty, {"from": ["rgb 0 0 255"], "to": "rgb 255 255 0"}]);
    let w = run(&mut s, "recolor.weigh", json!({"map": map}));
    assert_eq!(w["map"], map, "the rows as given");
    assert_eq!(w["shares"], json!([0.0, 100.0]));
    let shuffled = run(&mut s, "recolor.randomize", json!({"map": map, "seed": 1}));
    assert_eq!(shuffled["map"][0]["from"], json!([]));
    run(&mut s, "recolor.apply", json!({"map": map}));
    assert_eq!((fill(&s, red).to_hex(), fill(&s, blue).to_hex()), ("#ff0000".into(), "#ffff00".into()));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    for bad in [json!([{"to": "rgb 0 255 0"}]), json!([{"from": ["nonsense"], "to": "rgb 0 255 0"}])] {
        assert!(s.execute("recolor.apply", &json!({"map": bad})).is_err(), "{bad}");
    }
}

/// An empty row adds no library swatch with `limitTo`, and gives a rewritten group no color: the
/// group keeps one color per row that holds current colors.
#[test]
fn an_empty_row_adds_no_swatch_and_no_group_color() {
    let mut s = session();
    rect(&mut s, json!("#ff0000"));
    rect(&mut s, json!("#0000ff"));
    select_all(&mut s);
    let undo = s.doc().unwrap().history.undo.len();
    let swatches = s.doc().unwrap().doc.swatches.len();
    let r = run(&mut s, "recolor.apply", json!({"map": [{"from": [], "to": "#ff0033"}], "limitTo": "web-safe-216"}));
    assert_eq!(r["swatches"], json!([]), "{r}");
    assert_eq!(s.doc().unwrap().doc.swatches.len(), swatches);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "no undo step");
    run(&mut s, "swatch.newGroup", json!({"name": "Pair", "colors": ["#ff0000", "#0000ff"]}));
    select_all(&mut s);
    let map = json!([
        {"from": [], "to": "rgb 0 255 0"},
        {"from": ["rgb 255 0 0"], "to": "rgb 255 0 0"},
        {"from": ["rgb 0 0 255"], "to": "rgb 0 0 255"},
    ]);
    run(&mut s, "recolor.apply", json!({"map": map, "group": "Pair"}));
    let d = &s.doc().unwrap().doc;
    let g = d.swatch_groups.iter().find(|g| g.name == "Pair").unwrap();
    let hexes: Vec<String> = g.swatches.iter().map(|w| w.paint.color().unwrap().to_hex()).collect();
    assert_eq!(hexes, ["#ff0000", "#0000ff"]);
}

/// An empty row with `added` (a color the Add Color tool added) recolors nothing, and without
/// `groupColors` gives a rewritten group its new color after the colors of the rows with current
/// colors; randomize keeps the flag, and an `added` that is not true or false is refused.
#[test]
fn an_added_empty_row_gives_the_group_its_color_after_the_others() {
    let mut s = session();
    let red = rect(&mut s, json!("#ff0000"));
    let blue = rect(&mut s, json!("#0000ff"));
    run(&mut s, "swatch.newGroup", json!({"name": "Pair", "colors": ["#ff0000", "#0000ff"]}));
    select_all(&mut s);
    let map = json!([
        {"from": [], "to": "rgb 0 255 0", "added": true},
        {"from": [], "to": "rgb 9 9 9"},
        {"from": ["rgb 255 0 0"], "to": "rgb 255 0 0"},
        {"from": ["rgb 0 0 255"], "to": "rgb 0 0 255"},
    ]);
    let shuffled = run(&mut s, "recolor.randomize", json!({"map": map, "seed": 1}));
    assert_eq!(shuffled["map"][0]["added"], json!(true), "{shuffled}");
    assert_eq!(shuffled["map"][1].get("added"), None, "{shuffled}");
    run(&mut s, "recolor.apply", json!({"map": map, "group": "Pair"}));
    let d = &s.doc().unwrap().doc;
    let g = d.swatch_groups.iter().find(|g| g.name == "Pair").unwrap();
    let hexes: Vec<String> = g.swatches.iter().map(|w| w.paint.color().unwrap().to_hex()).collect();
    assert_eq!(hexes, ["#ff0000", "#0000ff", "#00ff00"]);
    assert_eq!((fill(&s, red).to_hex(), fill(&s, blue).to_hex()), ("#ff0000".into(), "#0000ff".into()), "no art is recolored");
    let bad = json!([{"from": [], "to": "rgb 0 255 0", "added": "yes"}]);
    assert!(s.execute("recolor.apply", &json!({"map": bad})).is_err());
}

#[test]
fn randomize_shuffles_new_colours_and_skips_excluded_rows() {
    let mut s = session();
    let map = json!([
        {"from": ["rgb 255 0 0"], "to": "rgb 255 0 0"},
        {"from": ["rgb 0 255 0"], "to": "rgb 0 255 0"},
        {"from": ["rgb 0 0 255"], "to": "rgb 0 0 255", "exclude": true},
        {"from": ["rgb 255 255 0"], "to": "rgb 255 255 0"},
    ]);
    let a = run(&mut s, "recolor.randomize", json!({"map": map, "seed": 4}));
    let b = run(&mut s, "recolor.randomize", json!({"map": map, "seed": 4}));
    assert_eq!(a, b, "deterministic");
    assert_eq!(a["map"][2], map[2], "an excluded row keeps its colour");
    let mut tos: Vec<String> = [0, 1, 3].iter().map(|i| a["map"][*i]["to"].as_str().unwrap().to_string()).collect();
    tos.sort();
    assert_eq!(tos, ["rgb 0 255 0", "rgb 255 0 0", "rgb 255 255 0"], "a permutation");
    let sb = run(&mut s, "recolor.randomize", json!({"map": map, "order": false, "saturationBrightness": true}));
    let hue = |v: &Value| color_value(v).unwrap().to_hsb()[0];
    assert!((hue(&sb["map"][0]["to"]) - 0.0).abs() < 1.0 && (hue(&sb["map"][1]["to"]) - 120.0).abs() < 1.0, "hue kept");
}

/// A row with no current colors (New Row) keeps its new color through Randomize, and its color
/// goes to no row that holds current colors: the other rows shuffle their own colors only.
#[test]
fn randomize_leaves_an_empty_row_out() {
    let mut s = session();
    let map = json!([
        {"from": [], "to": "rgb 0 255 0"},
        {"from": ["rgb 255 0 0"], "to": "rgb 255 0 0"},
        {"from": ["rgb 0 0 255"], "to": "rgb 0 0 255"},
    ]);
    for seed in 0..16 {
        let r = run(&mut s, "recolor.randomize", json!({"map": map, "seed": seed}));
        assert_eq!(r["map"][0], map[0], "seed {seed}: the empty row keeps its color");
        let mut tos: Vec<String> = [1, 2].iter().map(|i| r["map"][*i]["to"].as_str().unwrap().to_string()).collect();
        tos.sort();
        assert_eq!(tos, ["rgb 0 0 255", "rgb 255 0 0"], "seed {seed}: a permutation of the filled rows' colors");
    }
    let sb = run(&mut s, "recolor.randomize", json!({"map": map, "order": false, "saturationBrightness": true, "seed": 3}));
    assert_eq!(sb["map"][0], map[0], "the empty row keeps its saturation and brightness");
}

#[test]
fn edit_group_rewrites_in_order_as_one_undo_step() {
    let mut s = session();
    let g = run(&mut s, "swatch.newGroup", json!({"name": "Theme", "colors": ["#ff0000", "#00ff00", "#0000ff"]}));
    let names = keys(&g["swatches"]);
    let group = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let g = d.swatch_groups.iter().find(|g| g.name == "Theme" || g.name == "Brand Theme").unwrap();
        (g.name.clone(), g.swatches.iter().map(|w| (w.name.clone(), w.paint.color().unwrap().to_hex())).collect::<Vec<_>>())
    };
    let before = group(&s);
    let r = run(
        &mut s,
        "swatch.editGroup",
        json!({"group": "Theme", "colors": ["#111111", "cmyk 0 0 0 50", "#333333", "#444444"], "rename": "Brand Theme"}),
    );
    assert_eq!(r["name"], "Brand Theme");
    let (name, sw) = group(&s);
    assert_eq!(name, "Brand Theme");
    assert_eq!(sw.iter().map(|w| w.1.as_str()).collect::<Vec<_>>()[..1], ["#111111"]);
    assert_eq!(sw.len(), 4, "an extra colour becomes a new swatch");
    assert_eq!(sw[..3].iter().map(|w| w.0.clone()).collect::<Vec<_>>(), names, "the swatches keep their names, in order");
    assert!(matches!(s.doc().unwrap().doc.swatch(&names[1]).unwrap().paint.color(), Some(Color::Cmyk { .. })));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(group(&s), before, "one undo step");
    // Fewer colours drop the swatches past the end.
    run(&mut s, "swatch.editGroup", json!({"group": "Theme", "colors": ["#ababab"]}));
    assert_eq!(group(&s).1.len(), 1);
    assert!(s.execute("swatch.editGroup", &json!({"group": "Nope", "colors": []})).is_err());
}

#[test]
fn edit_group_relinks_art_and_apply_rewrites_the_group_with_the_art() {
    let mut s = session();
    run(&mut s, "swatch.newGroup", json!({"name": "Theme", "colors": ["#ff0000"]}));
    let name = s.doc().unwrap().doc.swatch_groups.iter().find(|g| g.name == "Theme").unwrap().swatches[0].name.clone();
    run(&mut s, "swatch.edit", json!({"name": name, "global": true}));
    let linked = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [linked.0], "swatch": name}));
    let r = run(&mut s, "swatch.editGroup", json!({"group": "Theme", "colors": ["#00ff00"]}));
    assert_eq!(r["relinked"], 1);
    assert_eq!(fill(&s, linked).to_hex(), "#00ff00", "linked art follows its swatch");
    // Recolor with a group: the art and the group change in one undo step.
    let plain = rect(&mut s, json!("#0000ff"));
    run(&mut s, "select.set", json!({"ids": [plain.0]}));
    let undo = s.doc().unwrap().history.undo.len();
    run(&mut s, "recolor.apply", json!({"map": [{"from": ["#0000ff"], "to": "#ffff00"}], "group": "Theme"}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    assert_eq!(fill(&s, plain).to_hex(), "#ffff00");
    assert_eq!(s.doc().unwrap().doc.swatch(&name).unwrap().paint.color().unwrap().to_hex(), "#ffff00");
    // Without a selection, only the group.
    run(&mut s, "select.none", json!({}));
    run(&mut s, "recolor.apply", json!({"map": [{"from": ["#ffff00"], "to": "#ff00ff"}], "group": "Theme"}));
    assert_eq!(s.doc().unwrap().doc.swatch(&name).unwrap().paint.color().unwrap().to_hex(), "#ff00ff");
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Edit Color Group");
    // Explicit group colours.
    run(&mut s, "recolor.apply", json!({"map": [], "group": "Theme", "groupColors": ["#010203", "cmyk 0 0 0 20"]}));
    let g = s.doc().unwrap().doc.swatch_groups.iter().find(|g| g.name == "Theme").unwrap().clone();
    assert_eq!(g.swatches.iter().map(|w| w.paint.color().unwrap()).collect::<Vec<_>>(), [Color::rgb8(1, 2, 3), Color::cmyk(0.0, 0.0, 0.0, 0.2)]);
    // "keep" leaves a swatch its color, without the Global Adjust that the other colors take.
    let adjust = json!({"brightness": -50});
    run(&mut s, "recolor.apply", json!({"map": [], "group": "Theme", "groupColors": ["keep", "#ffffff"], "globalAdjust": adjust}));
    let g = s.doc().unwrap().doc.swatch_groups.iter().find(|g| g.name == "Theme").unwrap().clone();
    let colors: Vec<Color> = g.swatches.iter().map(|w| w.paint.color().unwrap()).collect();
    assert_eq!(colors[0], Color::rgb8(1, 2, 3));
    assert_ne!(colors[1].to_hex(), "#ffffff", "the other color takes the Global Adjust");
    // Past the group's swatches it adds nothing.
    run(&mut s, "recolor.apply", json!({"map": [], "group": "Theme", "groupColors": ["keep", "keep", "keep"]}));
    let g = s.doc().unwrap().doc.swatch_groups.iter().find(|g| g.name == "Theme").unwrap().clone();
    assert_eq!(g.swatches.iter().map(|w| w.paint.color().unwrap()).collect::<Vec<_>>(), colors);
}

/// Art linked to a global swatch of the group that `recolor.apply` rewrites stays linked when the
/// swatch takes its row's new color: it shows that color at its tint and follows later edits.
#[test]
fn apply_with_a_group_keeps_art_linked_to_its_global_swatches() {
    let mut s = session();
    run(&mut s, "swatch.newGroup", json!({"name": "Brand", "colors": ["#2878f0"]}));
    let name = s.doc().unwrap().doc.swatch_groups.iter().find(|g| g.name == "Brand").unwrap().swatches[0].name.clone();
    run(&mut s, "swatch.edit", json!({"name": name, "global": true}));
    let full = rect(&mut s, json!("#000000"));
    let tint = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [full.0], "swatch": name}));
    run(&mut s, "paint.setFill", json!({"ids": [tint.0], "swatch": name, "tint": 50}));
    let link = |s: &Session, id: NodeId| match s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint() {
        vectorcraft_color::Paint::Solid { color, swatch, tint } => (color, swatch, tint),
        p => panic!("{p:?}"),
    };
    let swatch_hex = |s: &Session| s.doc().unwrap().doc.swatch(&name).unwrap().paint.color().unwrap().to_hex();
    let orange = Color::from_hex("#ff6a00").unwrap();
    select_all(&mut s);
    let undo = s.doc().unwrap().history.undo.len();
    // The 50% tint is not in the row: it follows the swatch.
    let r = run(&mut s, "recolor.apply", json!({"map": {"#2878f0": "#ff6a00"}, "group": "Brand"}));
    assert_eq!(r["relinked"], 1, "{r}");
    assert_eq!(link(&s, full), (orange, Some(name.clone()), 1.0), "the recolored art stays linked");
    let (c, w, t) = link(&s, tint);
    assert!(w.as_deref() == Some(name.as_str()) && t == 0.5 && close(c, orange.tinted(0.5)), "{c:?} {w:?} {t}");
    assert_eq!(swatch_hex(&s), "#ff6a00");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    // A later edit of the swatch reaches the art.
    let r = run(&mut s, "swatch.edit", json!({"name": name, "color": "#00ff00"}));
    assert_eq!(r["relinked"], 2, "{r}");
    assert_eq!(fill(&s, full).to_hex(), "#00ff00");
    assert!(close(fill(&s, tint), Color::from_hex("#00ff00").unwrap().tinted(0.5)));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(swatch_hex(&s), "#2878f0");
    assert_eq!(link(&s, full), (Color::from_hex("#2878f0").unwrap(), Some(name.clone()), 1.0), "undo restores the art");
    // A row holding the tint too (as recolor.reduce gives it): the tint keeps its tint and its link.
    select_all(&mut s);
    let tint_key = vectorcraft_color::recolor::ColorKey::of(&fill(&s, tint)).to_string();
    let rows = json!([{"from": ["rgb 40 120 240", tint_key], "to": "#ff6a00"}]);
    run(&mut s, "recolor.apply", json!({"map": rows, "method": "scaleTints", "group": "Brand"}));
    let (c, w, t) = link(&s, tint);
    assert!(w.as_deref() == Some(name.as_str()) && (t - 0.5).abs() < 0.01 && close(c, orange.tinted(t)), "{c:?} {w:?} {t}");
    assert_eq!(link(&s, full), (orange, Some(name.clone()), 1.0));
    // A swatch rewritten with another color than its art's row: that art takes the row's color, unlinked.
    run(&mut s, "edit.undo", json!({}));
    select_all(&mut s);
    run(&mut s, "recolor.apply", json!({"map": {"#2878f0": "#ff6a00"}, "group": "Brand", "groupColors": ["#123456"]}));
    assert_eq!(link(&s, full), (orange, None, 1.0));
    assert_eq!(swatch_hex(&s), "#123456");
    // A row that leaves the art's color as it is while the swatch is rewritten with another color:
    // the art keeps its color, unlinked.
    run(&mut s, "edit.undo", json!({}));
    select_all(&mut s);
    let blue = Color::from_hex("#2878f0").unwrap();
    run(&mut s, "recolor.apply", json!({"map": {"#2878f0": "#2878f0"}, "group": "Brand", "groupColors": ["#123456"]}));
    assert_eq!(link(&s, full), (blue, None, 1.0));
    assert_eq!(swatch_hex(&s), "#123456");
    // A CMYK new color for RGB art keeps the art's model (model: "keep"), so the art takes the
    // color in RGB, unlinked, while the swatch takes it in CMYK.
    run(&mut s, "edit.undo", json!({}));
    select_all(&mut s);
    let r = run(&mut s, "recolor.apply", json!({"map": {"#2878f0": {"c": 0, "m": 60, "y": 100, "k": 0}}, "group": "Brand"}));
    assert!(r["note"].is_string(), "{r}");
    let (c, w, _) = link(&s, full);
    assert!(matches!(c, Color::Rgb { .. }) && w.is_none(), "{c:?} {w:?}");
    assert!(matches!(s.doc().unwrap().doc.swatch(&name).unwrap().paint.color(), Some(Color::Cmyk { .. })));
    // Without a group the swatch is unchanged, so the art takes the new color unlinked.
    run(&mut s, "edit.undo", json!({}));
    select_all(&mut s);
    run(&mut s, "recolor.apply", json!({"map": {"#2878f0": "#ff6a00"}}));
    assert_eq!(link(&s, full), (orange, None, 1.0));
    assert_eq!(swatch_hex(&s), "#2878f0");
}

#[test]
fn edit_group_refuses_to_change_built_in_swatches() {
    let mut s = session();
    run(&mut s, "swatch.newGroup", json!({"name": "Marks", "colors": ["#ff0000"]}));
    // A group holding the built-in Registration swatch (as an older file might).
    s.edit("test", |d, _| {
        d.swatch_groups.iter_mut().find(|g| g.name == "Marks").unwrap().swatches.insert(0, vectorcraft_color::swatch::registration().clone());
        Ok(())
    })
    .unwrap();
    let reg = vectorcraft_color::swatch::registration().paint.color().unwrap();
    assert!(s.execute("swatch.editGroup", &json!({"group": "Marks", "colors": ["#00ff00", "#0000ff"]})).is_err(), "changed");
    assert!(s.execute("swatch.editGroup", &json!({"group": "Marks", "colors": []})).is_err(), "removed");
    let key = vectorcraft_color::recolor::ColorKey::of(&reg).to_string();
    let ok = run(&mut s, "swatch.editGroup", json!({"group": "Marks", "colors": [key, "#0000ff"]}));
    assert_eq!(ok["swatches"][0], vectorcraft_color::swatch::REGISTRATION, "kept as it is");
}

/// A `{c, m, y, k}` object takes one scale for the whole colour: percent as soon as any component is
/// above 1, else fractions. Reading each component on its own turned K 0.79 % into 79 %.
#[test]
fn cmyk_object_reads_one_scale_for_every_component() {
    let k = |v: Value| color_value(&v).unwrap().to_cmyk();
    let close = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-5);
    assert!(close(k(json!({"c": 18.16, "m": 13.39, "y": 13.9, "k": 0.79})), [0.1816, 0.1339, 0.139, 0.0079]));
    assert!(close(k(json!({"c": 100, "m": 0.5, "y": 0, "k": 1})), [1.0, 0.005, 0.0, 0.01]));
    // All components 0..1: fractions, as before.
    assert!(close(k(json!({"c": 0.1, "m": 0.5, "y": 0.9, "k": 0.2})), [0.1, 0.5, 0.9, 0.2]));
    assert!(close(k(json!({"c": 0, "m": 1, "y": 1, "k": 0})), [0.0, 1.0, 1.0, 0.0]));
}

/// Recolouring to a library's spot colour (Limit to Library) applies the spot colour itself, linked
/// to it (tints keep their tint), and adds it to the document's swatches; a process swatch of the
/// library gives its colour in its own model.
#[test]
fn recolor_to_a_library_spot_colour_links_it_and_adds_the_swatch() {
    let mut s = session();
    // A library with a Lab spot colour and a CMYK process colour (made here, then removed).
    run(&mut s, "swatch.new", json!({"name": "Ink 101", "color": {"l": 50.0, "a": 70.0, "b": 40.0}, "spot": true}));
    run(&mut s, "swatch.new", json!({"name": "Leaf", "color": {"c": 0.6, "m": 0.0, "y": 1.0, "k": 0.1}}));
    let data = run(&mut s, "swatch.library.save", json!({"names": ["Ink 101", "Leaf"], "name": "Inks"}))["data"].as_str().unwrap().to_string();
    let lib = run(&mut s, "swatch.library.load", json!({"data": data, "name": "inks.vcswatches"}))["library"].as_str().unwrap().to_string();
    run(&mut s, "swatch.delete", json!({"names": ["Ink 101", "Leaf"]}));
    let red = rect(&mut s, json!("#e02010"));
    let pink = rect(&mut s, json!("#f09088"));
    let green = rect(&mut s, json!("#20c040"));
    select_all(&mut s);
    let map = json!([
        {"from": ["rgb 224 32 16", "rgb 240 144 136"], "to": "#e02010"},
        {"from": ["rgb 32 192 64"], "to": "#20c040"},
    ]);
    let r = run(&mut s, "recolor.apply", json!({"map": map, "method": "scaleTints", "limitTo": lib}));
    assert_eq!(r["swatches"], json!(["Ink 101", "Leaf"]), "{r}");
    let d = &s.doc().unwrap().doc;
    let ink = d.swatch("Ink 101").unwrap();
    assert!(ink.spot && ink.global, "the spot colour joined the document's swatches");
    let paint = |id: NodeId| d.node(id).unwrap().appearance.fill_paint();
    match paint(red) {
        vectorcraft_color::Paint::Solid { color, swatch, tint } => {
            assert_eq!(swatch.as_deref(), Some("Ink 101"), "linked to the spot colour");
            assert_eq!(tint, 1.0);
            assert_eq!(color, Color::lab(50.0, 70.0, 40.0), "in the spot colour's own model");
        }
        p => panic!("{p:?}"),
    }
    match paint(pink) {
        vectorcraft_color::Paint::Solid { swatch, tint, .. } => {
            assert_eq!(swatch.as_deref(), Some("Ink 101"));
            assert!(tint > 0.1 && tint < 0.9, "a tint of the spot colour: {tint}");
        }
        p => panic!("{p:?}"),
    }
    assert_eq!(paint(green), vectorcraft_color::Paint::solid(Color::cmyk(0.6, 0.0, 1.0, 0.1)), "a process swatch's colour, in CMYK");
    // Again: the document's swatch is used, not added twice.
    run(&mut s, "edit.undo", json!({}));
    select_all(&mut s);
    run(&mut s, "swatch.library.add", json!({"library": lib, "names": ["Ink 101"]}));
    select_all(&mut s);
    let r = run(&mut s, "recolor.apply", json!({"map": map, "method": "scaleTints", "limitTo": lib}));
    assert_eq!(r["swatches"], json!(["Leaf"]));
}

/// A row's `tint` gives the art linked to the row's spot color that share of its tint;
/// randomize without a change keeps it on the row, and a tint that is not a number is refused.
#[test]
fn a_rows_tint_tints_the_spot_color_the_art_links_to() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink 101", "color": {"c": 0.0, "m": 1.0, "y": 0.0, "k": 0.0}, "spot": true}));
    let data = run(&mut s, "swatch.library.save", json!({"names": ["Ink 101"], "name": "Inks"}))["data"].as_str().unwrap().to_string();
    let lib = run(&mut s, "swatch.library.load", json!({"data": data, "name": "inks.vcswatches"}))["library"].as_str().unwrap().to_string();
    run(&mut s, "swatch.delete", json!({"names": ["Ink 101"]}));
    let red = rect(&mut s, json!("#e02010"));
    select_all(&mut s);
    let map = json!([{"from": ["rgb 224 32 16"], "to": "cmyk 0 100 0 0", "tint": 40}]);
    run(&mut s, "recolor.apply", json!({"map": map, "limitTo": lib}));
    match s.doc().unwrap().doc.node(red).unwrap().appearance.fill_paint() {
        vectorcraft_color::Paint::Solid { color, swatch, tint } => {
            assert_eq!(swatch.as_deref(), Some("Ink 101"), "linked to the spot color");
            assert!((tint - 0.4).abs() < 1e-4, "at the row's tint: {tint}");
            assert!(close(color, Color::cmyk(0.0, 1.0, 0.0, 0.0).tinted(0.4)), "{color:?}");
        }
        p => panic!("{p:?}"),
    }
    let r = run(&mut s, "recolor.randomize", json!({"map": map, "order": false, "saturationBrightness": false}));
    assert_eq!(r["map"][0]["tint"], json!(40.0), "{r}");
    let e = s.execute("recolor.apply", &json!({"map": [{"from": ["rgb 224 32 16"], "to": "#ff0000", "tint": "40"}]})).unwrap_err();
    assert!(e.to_string().contains("`tint` must be a number"), "{e}");
}

/// A row's `swatch` (the swatch its new color was picked from) links its art to that swatch without
/// Limit to Library: a spot or global swatch gives linked tints, and a process swatch, a swatch
/// whose color is not the row's new color and a swatch that is not there link nothing. A `swatch`
/// that is not `{name, library?}` is refused. Randomize moves the swatch with its color.
#[test]
fn a_rows_swatch_links_its_art_without_limit_to_library() {
    for (options, linked) in [(json!({"spot": true}), true), (json!({"global": true}), true), (json!({}), false)] {
        let mut s = session();
        let mut w = json!({"name": "Ink", "color": "cmyk 0 100 0 0"});
        w.as_object_mut().unwrap().extend(options.as_object().unwrap().clone());
        run(&mut s, "swatch.new", w);
        let dark = rect(&mut s, json!("gray 80"));
        let light = rect(&mut s, json!("gray 40"));
        select_all(&mut s);
        let row = |swatch: Value| json!([{"from": ["gray 80", "gray 40"], "to": "cmyk 0 100 0 0", "swatch": swatch}]);
        run(&mut s, "recolor.apply", json!({"map": row(json!({"name": "Ink"})), "method": "scaleTints"}));
        let d = &s.doc().unwrap().doc;
        let paint = |id: NodeId| match d.node(id).unwrap().appearance.fill_paint() {
            vectorcraft_color::Paint::Solid { color, swatch, tint } => (color, swatch, tint),
            p => panic!("{p:?}"),
        };
        let ((c1, l1, t1), (c2, l2, t2)) = (paint(dark), paint(light));
        assert_eq!(l1.is_some() && l2.is_some(), linked, "{options}: {l1:?} {l2:?}");
        // A process swatch's row keeps the art's gray model (see the next test).
        if linked {
            assert!(t1 > t2 && t2 > 0.0, "{options}: the lighter gray is a lighter tint: {t1} {t2}");
            assert!(close(c1, Color::cmyk(0.0, 1.0, 0.0, 0.0)), "{options}: {c1:?}");
        }
        assert!(!close(c2, c1), "{options}: {c1:?} {c2:?}");
        // Without the swatch the same row gives tints with no link.
        run(&mut s, "edit.undo", json!({}));
        select_all(&mut s);
        run(&mut s, "recolor.apply", json!({"map": row(Value::Null), "method": "scaleTints"}));
        assert_eq!(paint_link(&s, dark), None, "{options}: no swatch, no link");
        run(&mut s, "edit.undo", json!({}));
        select_all(&mut s);
        // A swatch of another color than the row's new color links nothing.
        let other = json!([{"from": ["gray 80", "gray 40"], "to": "#00ff00", "swatch": {"name": "Ink", "library": "document"}}]);
        run(&mut s, "recolor.apply", json!({"map": other, "method": "scaleTints"}));
        assert_eq!(paint_link(&s, dark), None, "{options}: another color");
        run(&mut s, "edit.undo", json!({}));
        select_all(&mut s);
        // With a Global Adjust the art takes the adjusted colors, not the swatch.
        let adjust = json!({"saturation": -40});
        run(&mut s, "recolor.apply", json!({"map": row(json!({"name": "Ink"})), "method": "scaleTints", "globalAdjust": adjust}));
        assert_eq!(paint_link(&s, dark), None, "{options}: adjusted");
        assert!(!close(fill(&s, dark), Color::cmyk(0.0, 1.0, 0.0, 0.0)), "{options}: the adjustment applies");
        run(&mut s, "edit.undo", json!({}));
        select_all(&mut s);
        // A swatch or library that is not there (deleted since the pick) links nothing, and the result
        // names it.
        for gone in [json!({"name": "Missing"}), json!({"name": "Ink", "library": "nowhere"})] {
            let r = run(&mut s, "recolor.apply", json!({"map": row(gone.clone()), "method": "scaleTints"}));
            assert_eq!(paint_link(&s, dark), None, "{options}: {gone}");
            assert_eq!(r["swatchesNotFound"], json!([gone["name"]]), "{options}: {r}");
            run(&mut s, "edit.undo", json!({}));
            select_all(&mut s);
        }
        for bad in [json!("Ink"), json!({"name": ""}), json!({"name": "Ink", "library": 3})] {
            let e = s.execute("recolor.apply", &json!({"map": row(bad.clone())})).unwrap_err();
            assert!(e.to_string().contains("`swatch` must be"), "{bad}: {e}");
        }
        let two = json!([
            {"from": ["gray 80"], "to": "cmyk 0 100 0 0", "swatch": {"name": "Ink"}},
            {"from": ["gray 40"], "to": "#00ff00"},
        ]);
        let r = run(&mut s, "recolor.randomize", json!({"map": two, "seed": 3}));
        let rows = r["map"].as_array().unwrap();
        let ink = rows.iter().find(|r| r["to"] == "cmyk 0 100 0 0").unwrap();
        let green = rows.iter().find(|r| r["to"] == "rgb 0 255 0").unwrap();
        assert_eq!(ink["swatch"], json!({"name": "Ink", "library": "document"}), "{r}");
        assert!(green.get("swatch").is_none(), "{r}");
        let r = run(&mut s, "recolor.randomize", json!({"map": two, "order": false, "saturationBrightness": true, "seed": 3}));
        let rows = r["map"].as_array().unwrap();
        assert_eq!(rows.len(), 2, "{r}");
        assert!(rows.iter().all(|r| r.get("swatch").is_none()), "a changed color drops its swatch: {r}");
    }
}

/// A swatch whose components are finer than a color key's hundredths still links the art of the row
/// whose new color is its key.
#[test]
fn a_rows_swatch_with_a_finer_color_than_its_key_still_links() {
    let mut s = session();
    let ink = Color::cmyk(0.123_456, 0.876_543, 0.0, 0.0);
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": {"c": 0.123_456, "m": 0.876_543, "y": 0.0, "k": 0.0}, "spot": true}));
    let id = rect(&mut s, json!("gray 50"));
    select_all(&mut s);
    let to = vectorcraft_color::recolor::ColorKey::of(&ink).to_string();
    run(&mut s, "recolor.apply", json!({"map": [{"from": ["gray 50"], "to": to, "swatch": {"name": "Ink"}}], "method": "scaleTints"}));
    assert_eq!(paint_link(&s, id).as_deref(), Some("Ink"));
    assert!(close(fill(&s, id), ink), "the swatch's own color: {:?}", fill(&s, id));
}

/// The color, swatch link and tint of `id`'s solid fill.
fn solid(s: &Session, id: NodeId) -> (Color, Option<String>, f32) {
    match s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint() {
        vectorcraft_color::Paint::Solid { color, swatch, tint } => (color, swatch, tint),
        p => panic!("{p:?}"),
    }
}

/// Swatch "Ink" of `color` (`kind`: `spot` or `global`), and squares filled with it at 100% and at
/// `tint` percent.
fn inked(s: &mut Session, color: Color, kind: &str, tint: f64) -> [NodeId; 2] {
    run(s, "swatch.new", json!({"name": "Ink", "color": color, kind: true}));
    assert_eq!(s.doc().unwrap().doc.swatch("Ink").unwrap().paint.color(), Some(color), "stored as given");
    [100.0, tint].map(|t| {
        let id = rect(s, json!("#000000"));
        run(s, "paint.setFill", json!({"ids": [id.0], "swatch": "Ink", "tint": t}));
        id
    })
}

fn undo_steps(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

/// Recoloring one color leaves the ink of the row not touched as it is: the spot swatch's art keeps
/// its color, link and tint, at 100% and at a tint finer than its color key.
#[test]
fn an_untouched_row_keeps_its_spot_swatch_and_tint() {
    let mut s = session();
    let ink = inked(&mut s, Color::cmyk(0.27, 0.59, 0.9, 0.14), "spot", 43.0);
    let yellow = rect(&mut s, json!("cmyk 0 0 100 0"));
    let before = ink.map(|id| solid(&s, id));
    assert_eq!(before[1].1.as_deref(), Some("Ink"));
    select_all(&mut s);
    let mut map = run(&mut s, "recolor.reduce", json!({}))["map"].clone();
    let row = map.as_array_mut().unwrap().iter_mut().find(|r| r["from"] == json!(["cmyk 0 0 100 0"])).unwrap();
    row["to"] = json!("cmyk 100 0 0 0");
    let r = run(&mut s, "recolor.apply", json!({"map": map, "method": "scaleTints"}));
    assert_eq!(r["changed"], 1, "only the yellow: {r}");
    assert_eq!(ink.map(|id| solid(&s, id)), before);
    assert_eq!(solid(&s, yellow), (Color::cmyk(1.0, 0.0, 0.0, 0.0), None, 1.0));
}

/// Each color mapped to itself, by every method and in every color model: nothing changes and no
/// undo step is recorded, with components finer than a color key's steps.
#[test]
fn colors_mapped_to_themselves_change_nothing() {
    let inks = [
        (Color::cmyk(0.270_04, 0.59, 0.999_999_9, 0.140_03), "spot"),
        (Color::rgb(0.123_456, 0.654_321, 0.9), "global"),
        (Color::gray(0.612_34), "global"),
        (Color::lab(55.123, 60.456, -40.789), "global"),
    ];
    for (color, kind) in inks {
        let mut s = session();
        // 12.5% puts components half way between two steps of a key.
        let art = [inked(&mut s, color, kind, 12.5).to_vec(), vec![rect(&mut s, json!(color))]].concat();
        let paints = |s: &Session| art.iter().map(|id| solid(s, *id)).collect::<Vec<_>>();
        let before = paints(&s);
        select_all(&mut s);
        let listed = run(&mut s, "recolor.colors", json!({}))["colors"].clone();
        let map: Vec<Value> = listed.as_array().unwrap().iter().map(|c| json!({"from": [c["key"]], "to": c["key"]})).collect();
        assert_eq!(map.len(), 2, "the ink and its tint: {listed}");
        let undo = undo_steps(&s);
        for method in ["exact", "preserveTints", "scaleTints", "tintsShades", "hueShift"] {
            let r = run(&mut s, "recolor.apply", json!({"map": map, "method": method}));
            assert_eq!(r["changed"], 0, "{method} {color:?}: {r}");
            assert_eq!(paints(&s), before, "{method} {color:?}");
            assert_eq!(undo_steps(&s), undo, "{method} {color:?}: no undo step");
        }
    }
}

/// A gradient stop linked to a spot swatch keeps its link, tint and process inks while its row
/// leaves its color as it is, also when the swatch's color group is rewritten with its own colors.
#[test]
fn an_untouched_gradient_stop_keeps_its_swatch() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    let mut s = session();
    let ink = Color::cmyk(0.0, 0.700_04, 0.200_03, 0.0);
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": ink, "spot": true}));
    run(&mut s, "swatch.newGroup", json!({"name": "Inks", "swatches": ["Ink"]}));
    let shape = rect(&mut s, json!("#000000"));
    let stop = |color, plates| GradientStop { swatch: Some("Ink".into()), tint: 0.43, plates, ..GradientStop::new(0.0, color) };
    let mut end = stop(ink.tinted(0.43), None);
    end.offset = 1.0;
    let mixed = Color::cmyk(0.300_04, 0.305_02, 0.086_01, 0.0);
    let g = Gradient::new(GradientKind::Linear, vec![stop(mixed, Some([0.300_04, 0.0, 0.0, 0.0])), end]);
    let st = s.doc_mut().unwrap();
    std::sync::Arc::make_mut(&mut st.doc).node_mut(shape).unwrap().appearance.set_fill(Paint::Gradient(Box::new(GradientPaint::new(g))));
    let paint = |s: &Session| s.doc().unwrap().doc.node(shape).unwrap().appearance.fill_paint().clone();
    let before = paint(&s);
    select_all(&mut s);
    let listed = run(&mut s, "recolor.colors", json!({}))["colors"].clone();
    let map: Vec<Value> = listed.as_array().unwrap().iter().map(|c| json!({"from": [c["key"]], "to": c["key"]})).collect();
    let key = vectorcraft_color::recolor::ColorKey::of(&ink).to_string();
    let undo = undo_steps(&s);
    for params in [json!({"map": map}), json!({"map": map, "group": "Inks", "groupColors": [key]})] {
        let r = run(&mut s, "recolor.apply", params);
        assert_eq!(r["changed"], 0, "{r}");
        assert_eq!(paint(&s), before);
        assert_eq!(s.doc().unwrap().doc.swatch("Ink").unwrap().paint.color(), Some(ink), "the swatch is not rounded");
        assert_eq!(undo_steps(&s), undo);
    }
}

/// A gradient stop that a row links to another swatch does not keep the process plates printed beside
/// its old ink. A stop that no row changes keeps its own.
#[test]
fn a_recolored_gradient_stop_drops_its_process_plates() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    let mut s = session();
    let inks = [("Ink", Color::cmyk(0.0, 0.7, 0.2, 0.0)), ("Sea", Color::cmyk(0.9, 0.1, 0.0, 0.0)), ("Moss", Color::cmyk(0.5, 0.0, 0.8, 0.2))];
    for (name, color) in inks {
        run(&mut s, "swatch.new", json!({"name": name, "color": color, "spot": true}));
    }
    let shape = rect(&mut s, json!("#000000"));
    let plates = Some([0.0, 0.0, 0.3, 0.0]);
    let stop = |(name, color): (&str, Color), at| GradientStop { swatch: Some(name.into()), plates, ..GradientStop::new(at, color) };
    let g = Gradient::new(GradientKind::Linear, vec![stop(inks[0], 0.0), stop(inks[1], 1.0)]);
    let st = s.doc_mut().unwrap();
    std::sync::Arc::make_mut(&mut st.doc).node_mut(shape).unwrap().appearance.set_fill(Paint::Gradient(Box::new(GradientPaint::new(g))));
    select_all(&mut s);
    let key = |c: Color| vectorcraft_color::recolor::ColorKey::of(&c).to_string();
    run(&mut s, "recolor.apply", json!({"map": [{"from": [key(inks[0].1)], "to": key(inks[2].1), "swatch": {"name": "Moss"}}]}));
    let Paint::Gradient(g) = s.doc().unwrap().doc.node(shape).unwrap().appearance.fill_paint().clone() else { panic!("no gradient") };
    let looks: Vec<_> = g.gradient.stops.iter().map(|s| (s.swatch.as_deref(), s.plates)).collect();
    assert_eq!(looks, [(Some("Moss"), None), (Some("Sea"), plates)]);
}

/// Art linked to the swatch its row names or Limit to Library finds keeps its stored color and tint
/// when that is the color it has. Unlinked art of that color still takes the link.
#[test]
fn art_linked_to_its_rows_swatch_already_changes_nothing() {
    let mut s = session();
    let color = Color::cmyk(0.270_04, 0.590_03, 0.9, 0.14);
    let ink = inked(&mut s, color, "spot", 43.0);
    let before = ink.map(|id| solid(&s, id));
    select_all(&mut s);
    let from: Vec<String> = ink.map(|id| vectorcraft_color::recolor::ColorKey::of(&fill(&s, id)).to_string()).to_vec();
    let row = json!([{"from": from, "to": from[0], "swatch": {"name": "Ink"}}]);
    let undo = undo_steps(&s);
    for params in [json!({"map": row, "method": "scaleTints"}), json!({"map": row, "method": "scaleTints", "limitTo": "document"})] {
        let r = run(&mut s, "recolor.apply", params);
        assert_eq!(r["changed"], 0, "{r}");
        assert_eq!(ink.map(|id| solid(&s, id)), before);
        assert_eq!(undo_steps(&s), undo);
    }
    // Exact makes the tint the full ink, and a row tint makes the full ink a tint.
    run(&mut s, "recolor.apply", json!({"map": row}));
    assert_eq!(solid(&s, ink[1]), (color, Some("Ink".into()), 1.0));
    run(&mut s, "edit.undo", json!({}));
    select_all(&mut s);
    let mut half = row.clone();
    half[0]["tint"] = json!(50);
    run(&mut s, "recolor.apply", json!({"map": half, "method": "scaleTints"}));
    assert_eq!(solid(&s, ink[0]).2, 0.5);
    run(&mut s, "edit.undo", json!({}));
    let plain = rect(&mut s, json!(color));
    select_all(&mut s);
    let r = run(&mut s, "recolor.apply", json!({"map": row, "method": "scaleTints"}));
    assert_eq!(r["changed"], 1, "{r}");
    assert_eq!(solid(&s, plain), (color, Some("Ink".into()), 1.0));
}

/// Every tint of a white spot ink shows white, so the color stays the same when Exact gives the art
/// the ink in full: the tint changes anyway. Scale Tints keeps it, and so does a row with no swatch,
/// also when the ink's color group is rewritten with its own color.
#[test]
fn exact_gives_a_white_spot_ink_in_full() {
    let mut s = session();
    let [_, half] = inked(&mut s, Color::cmyk(0.0, 0.0, 0.0, 0.0), "spot", 50.0);
    run(&mut s, "swatch.newGroup", json!({"name": "Inks", "swatches": ["Ink"]}));
    let before = solid(&s, half);
    assert_eq!(before.2, 0.5);
    run(&mut s, "select.set", json!({"ids": [half.0]}));
    let key = "cmyk 0 0 0 0";
    let picked = json!([{"from": [key], "to": key, "swatch": {"name": "Ink"}}]);
    let own = json!([{"from": [key], "to": key}]);
    for params in [json!({"map": own}), json!({"map": own, "group": "Inks"}), json!({"map": picked, "method": "scaleTints"})] {
        let r = run(&mut s, "recolor.apply", params);
        assert_eq!(r["changed"], 0, "{r}");
        assert_eq!(solid(&s, half), before);
    }
    let r = run(&mut s, "recolor.apply", json!({"map": picked, "method": "exact"}));
    assert_eq!(r["changed"], 1, "{r}");
    assert_eq!(solid(&s, half), (before.0, Some("Ink".into()), 1.0));
}

/// A row that leaves its color as it is still loses the link to a swatch that the color group's
/// rewrite gives another color, and the art keeps its stored color.
#[test]
fn an_untouched_color_finer_than_its_key_is_unlinked_by_a_group_rewrite() {
    let mut s = session();
    let color = Color::cmyk(0.270_04, 0.590_03, 0.9, 0.14);
    let [full, _] = inked(&mut s, color, "global", 43.0);
    run(&mut s, "swatch.newGroup", json!({"name": "Inks", "swatches": ["Ink"]}));
    run(&mut s, "select.set", json!({"ids": [full.0]}));
    let key = vectorcraft_color::recolor::ColorKey::of(&color).to_string();
    run(&mut s, "recolor.apply", json!({"map": [{"from": [key], "to": key}], "group": "Inks", "groupColors": ["cmyk 100 0 0 0"]}));
    assert_eq!(solid(&s, full), (color, None, 1.0));
    assert_eq!(s.doc().unwrap().doc.swatch("Ink").unwrap().paint.color(), Some(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
}

/// A group rewrite to the next color key is another color too: art its row leaves alone keeps its
/// color and loses the link, also at a tint that has the same key of both swatch colors.
#[test]
fn an_untouched_color_is_unlinked_by_a_group_rewrite_one_key_step_away() {
    let mut s = session();
    let ids = inked(&mut s, Color::cmyk(0.0, 0.0, 0.0, 0.4), "global", 10.0);
    run(&mut s, "swatch.newGroup", json!({"name": "Inks", "swatches": ["Ink"]}));
    let before = ids.map(|id| solid(&s, id).0);
    let key = before.map(|c| vectorcraft_color::recolor::ColorKey::of(&c).to_string());
    run(&mut s, "select.set", json!({"ids": ids.map(|id| id.0)}));
    let map = json!([{"from": [key[0]], "to": key[0]}, {"from": [key[1]], "to": key[1]}]);
    run(&mut s, "recolor.apply", json!({"map": map, "group": "Inks", "groupColors": ["cmyk 0 0 0 40.01"]}));
    for (id, color) in ids.into_iter().zip(before) {
        let (c, link, _) = solid(&s, id);
        assert_eq!((c, link), (color, None));
    }
}

/// A row's new color and a finer one the group gives the art's swatch are two colors: the art takes
/// its row's color and loses the link.
#[test]
fn a_group_color_finer_than_the_rows_new_color_unlinks_the_art() {
    let mut s = session();
    let [full, _] = inked(&mut s, Color::cmyk(0.0, 0.0, 0.0, 0.4), "global", 43.0);
    run(&mut s, "swatch.newGroup", json!({"name": "Inks", "swatches": ["Ink"]}));
    run(&mut s, "select.set", json!({"ids": [full.0]}));
    let (row, finer) = (Color::cmyk(0.0, 0.0, 0.0, 0.6), Color::cmyk(0.0, 0.0, 0.0, 0.600_03));
    run(&mut s, "recolor.apply", json!({"map": [{"from": ["cmyk 0 0 0 40"], "to": row}], "group": "Inks", "groupColors": [finer]}));
    assert_eq!(solid(&s, full), (row, None, 1.0));
    assert_eq!(s.doc().unwrap().doc.swatch("Ink").unwrap().paint.color(), Some(finer));
}

/// A Global Adjust and a color model still change a color whose row gives it its own color.
#[test]
fn a_global_adjust_or_a_model_still_changes_a_color_mapped_to_itself() {
    let mut s = session();
    let color = Color::rgb(0.123_456, 0.654_321, 0.9);
    let [full, _] = inked(&mut s, color, "global", 43.0);
    run(&mut s, "select.set", json!({"ids": [full.0]}));
    let key = vectorcraft_color::recolor::ColorKey::of(&color).to_string();
    let darker = json!({"brightness": -50});
    run(&mut s, "recolor.apply", json!({"map": [{"from": [key], "to": key}], "globalAdjust": darker}));
    let (c, link, _) = solid(&s, full);
    assert!(c.to_lab().l < color.to_lab().l && link.is_none(), "{c:?} {link:?}");
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "select.set", json!({"ids": [full.0]}));
    let cmyk = color.in_model(vectorcraft_color::cms::Model::Cmyk);
    run(&mut s, "recolor.apply", json!({"map": [{"from": [key], "to": cmyk}], "model": "new"}));
    let (c, link, _) = solid(&s, full);
    assert!(matches!(c, Color::Cmyk { .. }) && link.is_none(), "{c:?} {link:?}");
}

/// A Global Adjust with no effect on a color, such as more brightness at full brightness, leaves the
/// art and the rewritten group's swatch as they are, with the link.
#[test]
fn a_global_adjust_with_no_effect_keeps_the_link_to_the_groups_swatch() {
    let mut s = session();
    let ids = inked(&mut s, Color::rgb(1.0, 65.0 / 255.0, 35.0 / 255.0), "global", 50.0);
    run(&mut s, "swatch.newGroup", json!({"name": "Inks", "swatches": ["Ink"]}));
    let before = ids.map(|id| solid(&s, id));
    let key = before.each_ref().map(|p| vectorcraft_color::recolor::ColorKey::of(&p.0).to_string());
    run(&mut s, "select.set", json!({"ids": ids.map(|id| id.0)}));
    let undo = undo_steps(&s);
    let params = json!({"map": [{"from": key, "to": key[0]}], "method": "hueShift", "group": "Inks", "globalAdjust": {"brightness": 50}});
    let r = run(&mut s, "recolor.apply", params);
    assert_eq!(r["changed"], 0, "{r}");
    assert_eq!(ids.map(|id| solid(&s, id)), before);
    assert_eq!(undo_steps(&s), undo);
}

/// With `model` "document" and a Global Adjust, one new color given to a row and to the group's
/// swatch comes out the same in both, so the row's art stays linked to the swatch.
#[test]
fn a_group_color_is_converted_and_adjusted_as_its_rows_new_color() {
    let mut s = session();
    run(&mut s, "file.new", json!({"width": 400, "height": 200, "colorMode": "cmyk"}));
    let [full, _] = inked(&mut s, Color::cmyk(0.0, 0.0, 0.0, 0.4), "global", 43.0);
    run(&mut s, "swatch.newGroup", json!({"name": "Inks", "swatches": ["Ink"]}));
    run(&mut s, "select.set", json!({"ids": [full.0]}));
    let map = json!([{"from": ["cmyk 0 0 0 40"], "to": "#3366cc"}]);
    let adjust = json!({"saturation": -50, "luminosity": 20});
    run(&mut s, "recolor.apply", json!({"map": map, "group": "Inks", "groupColors": ["#3366cc"], "model": "document", "globalAdjust": adjust}));
    let ink = s.doc().unwrap().doc.swatch("Ink").unwrap().paint.color().unwrap();
    assert_eq!(ink.model(), vectorcraft_color::cms::Model::Cmyk);
    assert_eq!(solid(&s, full), (ink, Some("Ink".into()), 1.0));
}

/// A row's `swatch` that is a global swatch of the group being rewritten with another color links
/// nothing: the row's art takes the row's new color as with no swatch, in its own model and without
/// the row's tint of the swatch. A swatch of the group that keeps its color still links the art.
#[test]
fn a_rows_swatch_in_the_rewritten_group_keeps_the_rows_new_color() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Red Ink", "color": "#ff0000", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Blue Ink", "color": "#0000ff", "global": true}));
    run(&mut s, "swatch.newGroup", json!({"name": "G", "swatches": ["Red Ink", "Blue Ink"]}));
    let red = rect(&mut s, json!("#ff0000"));
    let blue = rect(&mut s, json!("#0000ff"));
    select_all(&mut s);
    let map = |first: &str| {
        json!([
            {"from": ["#ff0000"], "to": first},
            {"from": ["#0000ff"], "to": "#ff0000", "swatch": {"name": "Red Ink"}},
        ])
    };
    run(&mut s, "recolor.apply", json!({"map": map("#00ff00"), "group": "G"}));
    let ink = |s: &Session| s.doc().unwrap().doc.swatch("Red Ink").unwrap().paint.color().unwrap().to_hex();
    assert_eq!(ink(&s), "#00ff00", "the group is rewritten");
    assert_eq!(fill(&s, red).to_hex(), "#00ff00");
    assert_eq!(fill(&s, blue).to_hex(), "#ff0000", "the blue art keeps its row's new color");
    assert_eq!(paint_link(&s, blue), None);
    run(&mut s, "edit.undo", json!({}));
    select_all(&mut s);
    // Also at a row tint of 0, where Red Ink's old and new colors both show white.
    let mut zero = map("#00ff00");
    zero[1]["tint"] = json!(0);
    run(&mut s, "recolor.apply", json!({"map": zero, "group": "G"}));
    assert_eq!(paint_link(&s, blue), None, "at a tint of 0");
    assert_eq!(fill(&s, blue).to_hex(), "#ff0000", "the row's new color, as with no swatch");
    run(&mut s, "edit.undo", json!({}));
    select_all(&mut s);
    // Red Ink is rewritten with its own color, so the blue art links to it.
    run(&mut s, "recolor.apply", json!({"map": map("#ff0000"), "group": "G"}));
    assert_eq!(ink(&s), "#ff0000");
    assert_eq!(fill(&s, blue).to_hex(), "#ff0000");
    assert_eq!(paint_link(&s, blue).as_deref(), Some("Red Ink"));
    run(&mut s, "edit.undo", json!({}));
    // A CMYK swatch of a group rewritten with another color: the RGB art takes the row's new color
    // as the row without the swatch gives it, in the art's own model.
    run(&mut s, "swatch.new", json!({"name": "Cyan Ink", "color": "cmyk 100 0 0 0", "global": true}));
    run(&mut s, "swatch.newGroup", json!({"name": "C", "swatches": ["Cyan Ink"]}));
    let result = |s: &mut Session, swatch: Value| {
        select_all(s);
        let map = json!([{"from": ["#0000ff"], "to": "cmyk 100 0 0 0", "swatch": swatch}]);
        let r = run(s, "recolor.apply", json!({"map": map, "group": "C", "groupColors": ["#00ff00"]}));
        let out = (fill(s, blue), paint_link(s, blue), r.get("note").cloned());
        run(s, "edit.undo", json!({}));
        out
    };
    let alone = result(&mut s, Value::Null);
    assert!(alone.2.is_some(), "the RGB art keeps its model: {alone:?}");
    assert_eq!(result(&mut s, json!({"name": "Cyan Ink"})), alone);
}

/// A row's `swatch` from a loaded library links the art to it and adds it to the document's
/// swatches; of two library swatches with the same name, the one with the row's new color is used,
/// and rows that pick the same one link to one added swatch; of a process and a spot swatch with
/// one name and color, the first is used; and a process swatch recolors as the row's new color
/// alone does, in the color model `model` gives.
#[test]
fn a_rows_library_swatch_joins_the_document_and_a_process_swatch_changes_nothing() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "cmyk 0 100 0 0", "spot": true}));
    run(&mut s, "swatch.new", json!({"name": "Twin", "color": "cmyk 100 0 0 0", "spot": true}));
    let data = run(&mut s, "swatch.library.save", json!({"names": ["Ink", "Twin"], "name": "Inks"}))["data"].as_str().unwrap().to_string();
    // Both of the library's swatches are named Ink.
    let data = data.replace("\"Twin\"", "\"Ink\"");
    let lib = run(&mut s, "swatch.library.load", json!({"data": data, "name": "inks.vcswatches"}))["library"].as_str().unwrap().to_string();
    run(&mut s, "swatch.delete", json!({"names": ["Ink", "Twin"]}));
    let id = rect(&mut s, json!("gray 50"));
    select_all(&mut s);
    let row = |to: &str| json!([{"from": ["gray 50"], "to": to, "swatch": {"name": "Ink", "library": lib}}]);
    let r = run(&mut s, "recolor.apply", json!({"map": row("cmyk 100 0 0 0"), "method": "scaleTints"}));
    assert_eq!(r["swatches"], json!(["Ink"]), "{r}");
    let d = &s.doc().unwrap().doc;
    let w = d.swatch("Ink").unwrap();
    assert!(w.spot && close(w.paint.color().unwrap(), Color::cmyk(1.0, 0.0, 0.0, 0.0)), "the swatch of the row's color joined: {w:?}");
    assert_eq!(paint_link(&s, id).as_deref(), Some("Ink"));
    assert!(close(fill(&s, id), Color::cmyk(1.0, 0.0, 0.0, 0.0)), "{:?}", fill(&s, id));
    run(&mut s, "edit.undo", json!({}));

    // Three rows that pick the magenta, the cyan and again the cyan Ink: the two cyan rows link to
    // one swatch added to the document.
    let more = [rect(&mut s, json!("gray 20")), rect(&mut s, json!("gray 80"))];
    select_all(&mut s);
    let three = json!([
        {"from": ["gray 50"], "to": "cmyk 0 100 0 0", "swatch": {"name": "Ink", "library": lib}},
        {"from": ["gray 20"], "to": "cmyk 100 0 0 0", "swatch": {"name": "Ink", "library": lib}},
        {"from": ["gray 80"], "to": "cmyk 100 0 0 0", "swatch": {"name": "Ink", "library": lib}},
    ]);
    let r = run(&mut s, "recolor.apply", json!({"map": three, "method": "scaleTints"}));
    assert_eq!(r["swatches"].as_array().map(Vec::len), Some(2), "{r}");
    let (a, b, c) = (paint_link(&s, id), paint_link(&s, more[0]), paint_link(&s, more[1]));
    assert!(a.is_some() && b.is_some() && a != b && b == c, "{a:?} {b:?} {c:?}");
    run(&mut s, "edit.undo", json!({}));

    // Of a process and a spot swatch with one name and color, the first, the process one, is used.
    run(&mut s, "swatch.new", json!({"name": "Pair", "color": "cmyk 0 0 100 0"}));
    run(&mut s, "swatch.new", json!({"name": "Pear", "color": "cmyk 0 0 100 0", "spot": true}));
    let data = run(&mut s, "swatch.library.save", json!({"names": ["Pair", "Pear"], "name": "Pairs"}))["data"]
        .as_str()
        .unwrap()
        .replace("\"Pear\"", "\"Pair\"");
    let pairs = run(&mut s, "swatch.library.load", json!({"data": data, "name": "pairs.vcswatches"}))["library"].as_str().unwrap().to_string();
    run(&mut s, "swatch.delete", json!({"names": ["Pair", "Pear"]}));
    select_all(&mut s);
    let map = json!([{"from": ["gray 50"], "to": "cmyk 0 0 100 0", "swatch": {"name": "Pair", "library": pairs}}]);
    run(&mut s, "recolor.apply", json!({"map": map, "method": "scaleTints"}));
    assert_eq!(paint_link(&s, id), None, "the process swatch");
    run(&mut s, "edit.undo", json!({}));

    // A global process Ink and a spot Ink of one color, from two libraries, while the document's Ink
    // is another color: each row links to its own added swatch.
    let mut libraries = vec![];
    for (file, kind) in [("global.vcswatches", json!({"global": true})), ("spot.vcswatches", json!({"spot": true}))] {
        let mut w = json!({"name": "Ink", "color": "cmyk 0 0 0 100"});
        w.as_object_mut().unwrap().extend(kind.as_object().unwrap().clone());
        run(&mut s, "swatch.new", w);
        let data = run(&mut s, "swatch.library.save", json!({"names": ["Ink"], "name": file}))["data"].as_str().unwrap().to_string();
        libraries.push(run(&mut s, "swatch.library.load", json!({"data": data, "name": file}))["library"].as_str().unwrap().to_string());
        run(&mut s, "swatch.delete", json!({"names": ["Ink"]}));
    }
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#00ff00"}));
    select_all(&mut s);
    let two = json!([
        {"from": ["gray 50"], "to": "cmyk 0 0 0 100", "swatch": {"name": "Ink", "library": libraries[0]}},
        {"from": ["gray 20"], "to": "cmyk 0 0 0 100", "swatch": {"name": "Ink", "library": libraries[1]}},
    ]);
    let r = run(&mut s, "recolor.apply", json!({"map": two, "method": "scaleTints"}));
    assert_eq!(r["swatches"].as_array().map(Vec::len), Some(2), "{r}");
    let (global, spot) = (paint_link(&s, id).unwrap(), paint_link(&s, more[0]).unwrap());
    let d = &s.doc().unwrap().doc;
    assert!(global != spot && !d.swatch(&global).unwrap().spot && d.swatch(&spot).unwrap().spot, "{global} {spot}");
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "swatch.delete", json!({"names": ["Ink"]}));
    select_all(&mut s);

    run(&mut s, "swatch.new", json!({"name": "Leaf", "color": "cmyk 60 0 100 10"}));
    select_all(&mut s);
    let fills = |s: &mut Session, swatch: Value, model: &str| {
        let map = json!([{"from": ["gray 50"], "to": "cmyk 60 0 100 10", "swatch": swatch}]);
        let r = run(s, "recolor.apply", json!({"map": map, "method": "scaleTints", "model": model}));
        let paint = s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint();
        run(s, "edit.undo", json!({}));
        select_all(s);
        (paint, r.get("note").cloned())
    };
    for model in ["keep", "new", "document"] {
        let alone = fills(&mut s, Value::Null, model);
        assert_eq!(fills(&mut s, json!({"name": "Leaf"}), model), alone, "{model}: a process swatch is its color");
    }
}

fn paint_link(s: &Session, id: NodeId) -> Option<String> {
    match s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint() {
        vectorcraft_color::Paint::Solid { swatch, .. } => swatch,
        p => panic!("{p:?}"),
    }
}

/// Randomize order moves a row's tint with its new color; changing saturation and brightness
/// drops the tint of every color it changes.
#[test]
fn randomize_moves_a_tint_with_its_color_and_drops_it_when_the_color_changes() {
    let mut s = session();
    let map = json!([
        {"from": ["rgb 255 0 0"], "to": "cmyk 0 100 0 0", "tint": 40},
        {"from": ["rgb 0 255 0"], "to": "rgb 0 255 0"},
        {"from": ["rgb 0 0 255"], "to": "rgb 0 0 255"},
    ]);
    let mut moved = false;
    for seed in 0..20 {
        let r = run(&mut s, "recolor.randomize", json!({"map": map, "seed": seed}));
        for row in r["map"].as_array().unwrap() {
            let spot = row["to"] == json!("cmyk 0 100 0 0");
            assert_eq!(row.get("tint").cloned(), spot.then(|| json!(40.0)), "seed {seed}: the tint goes with its color: {r}");
        }
        moved |= r["map"][0]["to"] != map[0]["to"];
    }
    assert!(moved, "some seed moves the tinted color to another row");
    let sb = run(&mut s, "recolor.randomize", json!({"map": map, "order": false, "saturationBrightness": true}));
    assert_ne!(sb["map"][0]["to"], map[0]["to"], "{sb}");
    assert!(sb["map"][0].get("tint").is_none(), "a changed color has no tint: {sb}");
}

#[test]
fn model_param_chooses_the_model_of_the_new_colour() {
    // RGB art in a CMYK document: by default a CMYK replacement comes out RGB (#2170).
    let mut s = session();
    run(&mut s, "file.new", json!({"width": 400, "height": 200, "colorMode": "cmyk"}));
    let art = NodeId(run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 15, "height": 15}))["id"].as_u64().unwrap());
    run(&mut s, "paint.setFill", json!({"ids": [art.0], "color": "#1a1a1a", "keepModel": true}));
    assert_eq!(fill(&s, art).model(), vectorcraft_color::cms::Model::Rgb);
    select_all(&mut s);
    let map = json!({"#1a1a1a": {"c": 0, "m": 0, "y": 0, "k": 100}});
    let r = run(&mut s, "recolor.apply", json!({"map": map}));
    assert_eq!(fill(&s, art).model(), vectorcraft_color::cms::Model::Rgb, "kept RGB");
    assert!(r["note"].as_str().is_some_and(|n| n.contains("model")), "warns the model was kept: {r}");
    run(&mut s, "edit.undo", json!({}));
    let r = run(&mut s, "recolor.apply", json!({"map": map, "model": "new"}));
    assert_eq!(fill(&s, art), Color::cmyk(0.0, 0.0, 0.0, 1.0));
    assert!(r.get("note").is_none(), "no note when the model follows the new colour: {r}");
    run(&mut s, "edit.undo", json!({}));
    // "document" converts a new RGB colour into the document's CMYK, through its color settings.
    // Pure red has the same inks by the profile-free formula, so the new colour is a blue.
    let blue = Color::rgb8(48, 96, 192);
    assert_ne!(blue.separated(), blue.in_model(vectorcraft_color::cms::Model::Cmyk), "not by the profile-free formula");
    run(&mut s, "recolor.apply", json!({"map": {"#1a1a1a": "#3060c0"}, "model": "document"}));
    assert_eq!(fill(&s, art), blue.separated());
    // So does "keep" where the art is CMYK.
    run(&mut s, "paint.setFill", json!({"ids": [art.0], "color": "cmyk 10 20 30 40"}));
    run(&mut s, "recolor.apply", json!({"map": {"cmyk 10 20 30 40": "#53aadf"}}));
    assert_eq!(fill(&s, art), Color::rgb8(83, 170, 223).separated());
    assert!(s.execute("recolor.apply", &json!({"map": map, "model": "nope"})).is_err());
}

#[test]
fn model_param_must_be_a_string_when_given() {
    let mut s = session();
    let art = rect(&mut s, json!("#1a1a1a"));
    select_all(&mut s);
    for bad in [json!(42), json!(null), json!(true)] {
        assert!(s.execute("recolor.apply", &json!({"map": {"#1a1a1a": "#ff0000"}, "model": bad})).is_err(), "{bad}");
    }
    assert_eq!(fill(&s, art).to_hex(), "#1a1a1a", "nothing changed");
}

/// Sets the Layers panel's lock and visibility of `ids` (objects or layers).
fn set_props(s: &mut Session, ids: &[NodeId], props: Value) {
    let mut p = props;
    p["ids"] = json!(ids.iter().map(|i| i.0).collect::<Vec<_>>());
    run(s, "layer.setProps", p);
}

#[test]
fn recolor_of_everything_counts_the_locked_and_hidden_objects_it_left_out() {
    let mut s = session();
    let open = rect(&mut s, json!("#ff0000"));
    let locked = rect(&mut s, json!("#ff0000"));
    let hidden = rect(&mut s, json!("#ff0000"));
    let both = rect(&mut s, json!("#ff0000"));
    // A locked object the map leaves as it is was not left out of anything.
    let other = rect(&mut s, json!("#00ff00"));
    set_props(&mut s, &[locked, other], json!({"locked": true}));
    set_props(&mut s, &[hidden], json!({"visible": false}));
    set_props(&mut s, &[both], json!({"visible": false, "locked": true}));
    // The objects of a locked layer count as locked; a template layer's art is not counted.
    let layer = NodeId(run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap());
    let on_locked_layer = rect(&mut s, json!("#ff0000"));
    set_props(&mut s, &[layer], json!({"locked": true}));
    let template = NodeId(run(&mut s, "layer.new", json!({}))["id"].as_u64().unwrap());
    rect(&mut s, json!("#ff0000"));
    set_props(&mut s, &[template], json!({"template": true}));
    select_all(&mut s);
    let r = run(&mut s, "recolor.apply", json!({"map": {"#ff0000": "#0000ff"}}));
    assert_eq!(r["notChanged"], json!({"locked": 2, "hidden": 2}), "{r}");
    assert_eq!(r["warning"], "Recolor completed; 2 locked objects and 2 hidden objects were left unchanged");
    assert_eq!(fill(&s, open).to_hex(), "#0000ff");
    for id in [locked, hidden, both, on_locked_layer] {
        assert_eq!(fill(&s, id).to_hex(), "#ff0000", "locked and hidden art keeps its colors");
    }
}

#[test]
fn recolor_of_everything_counts_locked_art_that_only_loses_its_group_swatch_link() {
    let mut s = session();
    run(&mut s, "swatch.newGroup", json!({"name": "Brand", "colors": ["#2878f0", "#ff0000"]}));
    let names: Vec<String> =
        s.doc().unwrap().doc.swatch_groups.iter().find(|g| g.name == "Brand").unwrap().swatches.iter().map(|w| w.name.clone()).collect();
    for name in &names {
        run(&mut s, "swatch.edit", json!({"name": name, "global": true}));
    }
    let open = rect(&mut s, json!("#000000"));
    let locked = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [open.0, locked.0], "swatch": names[1]}));
    set_props(&mut s, &[locked], json!({"locked": true}));
    select_all(&mut s);
    // The group is rewritten with one color, so its second swatch goes and the locked art only
    // loses its link to it.
    let r = run(&mut s, "recolor.apply", json!({"map": {"#ff0000": "#00ff00"}, "group": "Brand", "groupColors": ["#123456"]}));
    assert_eq!(fill(&s, open).to_hex(), "#00ff00");
    assert_eq!(fill(&s, locked).to_hex(), "#ff0000", "the locked art keeps its color");
    assert_eq!(r["notChanged"], json!({"locked": 1, "hidden": 0}), "{r}");
}

#[test]
fn a_null_in_group_colors_removes_that_swatch_and_the_ones_after_it_keep_their_places() {
    let mut s = session();
    run(&mut s, "swatch.newGroup", json!({"name": "Brand", "colors": ["#2878f0", "#ff0000", "#00ff00"]}));
    let group = |s: &Session| -> Vec<(String, String)> {
        let g = s.doc().unwrap().doc.swatch_groups.iter().find(|g| g.name == "Brand").unwrap().swatches.clone();
        g.iter().map(|w| (w.name.clone(), w.paint.color().unwrap().to_hex())).collect()
    };
    let names: Vec<String> = group(&s).into_iter().map(|(n, _)| n).collect();
    for name in &names {
        run(&mut s, "swatch.edit", json!({"name": name, "global": true}));
    }
    let red = rect(&mut s, json!("#000000"));
    let green = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [red.0], "swatch": names[1]}));
    run(&mut s, "paint.setFill", json!({"ids": [green.0], "swatch": names[2]}));
    select_all(&mut s);
    // The middle swatch goes; the last keeps its name and color, and a color added after them is new.
    run(&mut s, "recolor.apply", json!({"map": [], "group": "Brand", "groupColors": ["#2878f0", null, "#00ff00", "#123456"]}));
    let g = group(&s);
    assert_eq!(g.len(), 3, "{g:?}");
    assert_eq!(g[..2], [(names[0].clone(), "#2878f0".into()), (names[2].clone(), "#00ff00".into())]);
    assert_eq!(g[2].1, "#123456");
    let link = |s: &Session, id: NodeId| match s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint() {
        vectorcraft_color::Paint::Solid { color, swatch, .. } => (color.to_hex(), swatch),
        p => panic!("{p:?}"),
    };
    assert_eq!(link(&s, red), ("#ff0000".into(), None), "art linked to the removed swatch keeps its color, unlinked");
    assert_eq!(link(&s, green), ("#00ff00".into(), Some(names[2].clone())), "art linked to a swatch that stays keeps its link");
}

/// "keep" in `groupColors` leaves the group's swatch at its place as it is, without Global Adjust,
/// and past the group's swatches it adds none.
#[test]
fn keep_in_group_colors_leaves_that_swatch_as_it_is() {
    let mut s = session();
    run(&mut s, "swatch.newGroup", json!({"name": "Brand", "colors": ["#2878f0", "#ff0000"]}));
    let p = json!({"map": [], "group": "Brand", "groupColors": ["keep", "#00ff00", "keep"], "globalAdjust": {"brightness": -50}});
    run(&mut s, "recolor.apply", p);
    let g = &s.doc().unwrap().doc.swatch_groups.iter().find(|g| g.name == "Brand").unwrap().swatches;
    let g: Vec<String> = g.iter().map(|w| w.paint.color().unwrap().to_hex()).collect();
    assert_eq!(g.len(), 2, "{g:?}");
    assert_eq!(g[0], "#2878f0", "the kept swatch takes no Global Adjust");
    assert_ne!(g[1], "#00ff00", "the other new color takes it");
}

/// "keep" leaves a tint swatch its color when the same rewrite gives its spot base another one,
/// and leaves its link when the base keeps its color too.
#[test]
fn keep_in_group_colors_leaves_a_tint_swatch_its_color() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff0000", "spot": true}));
    run(&mut s, "swatch.new", json!({"swatch": "Ink", "tint": 40}));
    run(&mut s, "swatch.newGroup", json!({"name": "Inks", "swatches": ["Ink", "Ink 40%"]}));
    let paint = |s: &Session, name: &str| s.doc().unwrap().doc.swatch(name).unwrap().paint.clone();
    let tint = paint(&s, "Ink 40%");
    assert!(matches!(&tint, vectorcraft_color::Paint::Solid { swatch: Some(base), .. } if base == "Ink"), "{tint:?}");
    run(&mut s, "recolor.apply", json!({"map": [], "group": "Inks", "groupColors": ["keep", "keep", "#00ff00"]}));
    assert_eq!(paint(&s, "Ink 40%"), tint, "the base keeps its color, so the tint keeps its link");
    run(&mut s, "recolor.apply", json!({"map": [], "group": "Inks", "groupColors": ["#0000ff", "keep", "keep"]}));
    assert_eq!(paint(&s, "Ink").color(), Color::from_hex("#0000ff"));
    assert_eq!(paint(&s, "Ink 40%"), vectorcraft_color::Paint::solid(tint.color().unwrap()));
}

/// A gradient or pattern swatch of the group keeps its place and its paint when `recolor.apply`
/// rewrites the group: the group's colors, from the rows or from `groupColors`, go to its color
/// swatches in order.
#[test]
fn apply_with_a_group_keeps_its_gradient_swatch() {
    let mut s = session();
    run(&mut s, "swatch.newGroup", json!({"name": "Brand", "colors": ["#ff0000", "#0000ff"]}));
    let fade = vectorcraft_color::Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::default())));
    s.edit("test", |d, _| {
        let w = vectorcraft_color::Swatch { name: "Fade".into(), paint: fade.clone(), global: false, spot: false };
        d.swatch_groups.iter_mut().find(|g| g.name == "Brand").unwrap().swatches.insert(1, w);
        Ok(())
    })
    .unwrap();
    let group = |s: &Session| -> Vec<(String, Option<String>)> {
        let g = s.doc().unwrap().doc.swatch_groups.iter().find(|g| g.name == "Brand").unwrap().swatches.clone();
        g.iter().map(|w| (w.name.clone(), w.paint.color().map(|c| c.to_hex()))).collect()
    };
    let names: Vec<String> = group(&s).into_iter().map(|(n, _)| n).collect();
    rect(&mut s, json!("#ff0000"));
    rect(&mut s, json!("#0000ff"));
    select_all(&mut s);
    // The rows' new colors go to the red and blue swatches; the gradient stays between them.
    let map = json!([{"from": ["#ff0000"], "to": "#00ff00"}, {"from": ["#0000ff"], "to": "#ffff00"}]);
    run(&mut s, "recolor.apply", json!({"map": map, "group": "Brand"}));
    let want = |a: &str, b: &str| vec![(names[0].clone(), Some(a.to_string())), (names[1].clone(), None), (names[2].clone(), Some(b.to_string()))];
    assert_eq!(group(&s), want("#00ff00", "#ffff00"));
    assert_eq!(gradient_at(&s, 1), fade, "the gradient swatch keeps its paint");
    // `groupColors` counts the color swatches only: "keep" is the first, and the second color is
    // the blue swatch's.
    run(&mut s, "recolor.apply", json!({"map": [], "group": "Brand", "groupColors": ["keep", "#123456"]}));
    assert_eq!(group(&s), want("#00ff00", "#123456"));
    // A null removes the color swatch at its place and leaves the gradient.
    run(&mut s, "recolor.apply", json!({"map": [], "group": "Brand", "groupColors": [null, "#123456"]}));
    assert_eq!(group(&s), [(names[1].clone(), None), (names[2].clone(), Some("#123456".into()))]);
    assert_eq!(gradient_at(&s, 0), fade);
}

/// The paint of the swatch at place `i` of the group "Brand".
fn gradient_at(s: &Session, i: usize) -> vectorcraft_color::Paint {
    s.doc().unwrap().doc.swatch_groups.iter().find(|g| g.name == "Brand").unwrap().swatches[i].paint.clone()
}

/// A row whose new color was removed keeps its art's colors: art in it linked to another swatch of
/// the group, which the rewrite gives another color, loses the link instead of following it.
#[test]
fn art_of_a_row_without_a_new_color_keeps_its_color_when_its_swatch_takes_another() {
    let mut s = session();
    run(&mut s, "swatch.newGroup", json!({"name": "Brand", "colors": ["#ff0000", "#0000ff", "#00ff00"]}));
    let names: Vec<String> =
        s.doc().unwrap().doc.swatch_groups.iter().find(|g| g.name == "Brand").unwrap().swatches.iter().map(|w| w.name.clone()).collect();
    for name in &names {
        run(&mut s, "swatch.edit", json!({"name": name, "global": true}));
    }
    let blue = rect(&mut s, json!("#000000"));
    let green = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [blue.0], "swatch": names[1]}));
    run(&mut s, "paint.setFill", json!({"ids": [green.0], "swatch": names[2]}));
    select_all(&mut s);
    // The rows are blue, red and green; the blue row's new color is removed, so the group's first
    // swatch goes and its second takes the red row's new color.
    let map = json!([{"from": ["#0000ff"], "to": null}, {"from": ["#ff0000"], "to": "#ff0000"}, {"from": ["#00ff00"], "to": "#00ff00"}]);
    run(&mut s, "recolor.apply", json!({"map": map, "group": "Brand", "groupColors": [null, "#ff0000", "#00ff00"]}));
    let link = |s: &Session, id: NodeId| match s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint() {
        vectorcraft_color::Paint::Solid { color, swatch, .. } => (color.to_hex(), swatch),
        p => panic!("{p:?}"),
    };
    assert_eq!(link(&s, blue), ("#0000ff".into(), None), "the art keeps its color, unlinked");
    assert_eq!(link(&s, green), ("#00ff00".into(), Some(names[2].clone())), "art of another row keeps its link");
}

#[test]
fn recolor_of_everything_does_not_count_locked_art_whose_pattern_the_group_rewrite_recolors() {
    let mut s = session();
    run(&mut s, "swatch.newGroup", json!({"name": "Brand", "colors": ["#2878f0", "#ff0000"]}));
    let names: Vec<String> =
        s.doc().unwrap().doc.swatch_groups.iter().find(|g| g.name == "Brand").unwrap().swatches.iter().map(|w| w.name.clone()).collect();
    for name in &names {
        run(&mut s, "swatch.edit", json!({"name": name, "global": true}));
    }
    // "Dots": a tile linked to the group's second swatch.
    let tile = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [tile.0], "swatch": names[1]}));
    run(&mut s, "select.set", json!({"ids": [tile.0]}));
    run(&mut s, "object.pattern.make", json!({"name": "Dots", "width": 20, "height": 20}));
    run(&mut s, "object.pattern.done", json!({}));
    let tile_hex = |s: &Session| s.doc().unwrap().doc.pattern("Dots").unwrap().art[0].appearance.fill_paint().color().unwrap().to_hex();
    assert_eq!(tile_hex(&s), "#ff0000");
    let locked = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [locked.0], "swatch": "Dots"}));
    set_props(&mut s, &[locked], json!({"locked": true}));
    let open = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [open.0], "swatch": names[1]}));
    select_all(&mut s);
    // The group's second swatch is rewritten with the row's new color, and the tile follows it.
    let r = run(&mut s, "recolor.apply", json!({"map": {"#ff0000": "#00ff00"}, "group": "Brand", "groupColors": ["#2878f0", "#00ff00"]}));
    assert_eq!(tile_hex(&s), "#00ff00", "{r}");
    assert_eq!(r["notChanged"], json!({"locked": 0, "hidden": 0}), "{r}");
}

#[test]
fn recolor_of_everything_does_not_count_locked_art_whose_nested_pattern_the_group_rewrite_recolors() {
    let mut s = session();
    run(&mut s, "swatch.newGroup", json!({"name": "Brand", "colors": ["#2878f0", "#ff0000"]}));
    let names: Vec<String> =
        s.doc().unwrap().doc.swatch_groups.iter().find(|g| g.name == "Brand").unwrap().swatches.iter().map(|w| w.name.clone()).collect();
    for name in &names {
        run(&mut s, "swatch.edit", json!({"name": name, "global": true}));
    }
    // "Dots": a tile linked to the group's second swatch; "Rings": a tile filled with "Dots".
    let tile = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [tile.0], "swatch": names[1]}));
    run(&mut s, "select.set", json!({"ids": [tile.0]}));
    run(&mut s, "object.pattern.make", json!({"name": "Dots", "width": 20, "height": 20}));
    run(&mut s, "object.pattern.done", json!({}));
    let outer = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [outer.0], "swatch": "Dots"}));
    run(&mut s, "select.set", json!({"ids": [outer.0]}));
    run(&mut s, "object.pattern.make", json!({"name": "Rings", "width": 40, "height": 40}));
    run(&mut s, "object.pattern.done", json!({}));
    let tile_hex = |s: &Session| s.doc().unwrap().doc.pattern("Dots").unwrap().art[0].appearance.fill_paint().color().unwrap().to_hex();
    let locked = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [locked.0], "swatch": "Rings"}));
    set_props(&mut s, &[locked], json!({"locked": true}));
    let open = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [open.0], "swatch": names[1]}));
    select_all(&mut s);
    // The rewrite recolors the inner tile, which the locked art shows through "Rings".
    let r = run(&mut s, "recolor.apply", json!({"map": {"#ff0000": "#00ff00"}, "group": "Brand", "groupColors": ["#2878f0", "#00ff00"]}));
    assert_eq!(tile_hex(&s), "#00ff00", "{r}");
    assert_eq!(r["notChanged"], json!({"locked": 0, "hidden": 0}), "{r}");
}

#[test]
fn recolor_of_everything_does_not_count_locked_art_that_would_only_take_a_swatch_link() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Red", "color": "#ff0000", "global": true}));
    // "Dots": an unlinked red tile.
    let tile = rect(&mut s, json!("#ff0000"));
    run(&mut s, "select.set", json!({"ids": [tile.0]}));
    run(&mut s, "object.pattern.make", json!({"name": "Dots", "width": 20, "height": 20}));
    run(&mut s, "object.pattern.done", json!({}));
    let open = rect(&mut s, json!("#ff0000"));
    let locked = rect(&mut s, json!("#ff0000"));
    let dots = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [dots.0], "swatch": "Dots"}));
    set_props(&mut s, &[locked, dots], json!({"locked": true}));
    select_all(&mut s);
    // The row keeps the color and snaps it to the document's global swatch of the same color, so
    // the open art only takes the link.
    let r = run(&mut s, "recolor.apply", json!({"map": {"#ff0000": "#ff0000"}, "limitTo": "document"}));
    let link = |s: &Session, id: NodeId| match s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint() {
        vectorcraft_color::Paint::Solid { swatch, .. } => swatch,
        p => panic!("{p:?}"),
    };
    assert!(link(&s, open).is_some(), "{r}");
    assert_eq!(fill(&s, locked).to_hex(), "#ff0000");
    assert_eq!(r["notChanged"], json!({"locked": 0, "hidden": 0}), "{r}");
    assert!(r.get("warning").is_none(), "{r}");
}

#[test]
fn recolor_of_everything_does_not_count_locked_art_whose_nested_pattern_would_only_take_a_swatch_link() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Red", "color": "#ff0000", "global": true}));
    // "Dots": an unlinked red tile; "Rings": a tile filled with "Dots".
    let tile = rect(&mut s, json!("#ff0000"));
    run(&mut s, "select.set", json!({"ids": [tile.0]}));
    run(&mut s, "object.pattern.make", json!({"name": "Dots", "width": 20, "height": 20}));
    run(&mut s, "object.pattern.done", json!({}));
    let outer = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [outer.0], "swatch": "Dots"}));
    run(&mut s, "select.set", json!({"ids": [outer.0]}));
    run(&mut s, "object.pattern.make", json!({"name": "Rings", "width": 40, "height": 40}));
    run(&mut s, "object.pattern.done", json!({}));
    rect(&mut s, json!("#ff0000"));
    let rings = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [rings.0], "swatch": "Rings"}));
    set_props(&mut s, &[rings], json!({"locked": true}));
    select_all(&mut s);
    // The inner tile would only take the link to the document's red swatch.
    let r = run(&mut s, "recolor.apply", json!({"map": {"#ff0000": "#ff0000"}, "limitTo": "document"}));
    assert_eq!(r["notChanged"], json!({"locked": 0, "hidden": 0}), "{r}");
    assert!(r.get("warning").is_none(), "{r}");
}

#[test]
fn locked_and_hidden_members_of_a_selected_group_are_recolored_and_not_counted() {
    let mut s = session();
    let ids = [rect(&mut s, json!("#ff0000")), rect(&mut s, json!("#ff0000")), rect(&mut s, json!("#ff0000"))];
    select_all(&mut s);
    run(&mut s, "object.group", json!({}));
    set_props(&mut s, &ids[1..2], json!({"locked": true}));
    set_props(&mut s, &ids[2..3], json!({"visible": false}));
    let node = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().clone();
    assert!(node(&s, ids[1]).locked && !node(&s, ids[2]).visible);
    select_all(&mut s);
    let r = run(&mut s, "recolor.apply", json!({"map": {"#ff0000": "#0000ff"}}));
    assert_eq!(r["notChanged"], json!({"locked": 0, "hidden": 0}), "{r}");
    assert!(r.get("warning").is_none(), "{r}");
    assert!(ids.iter().all(|id| fill(&s, *id).to_hex() == "#0000ff"));
}

#[test]
fn recolor_of_part_of_the_art_counts_nothing_left_out() {
    let mut s = session();
    let picked = rect(&mut s, json!("#ff0000"));
    let locked = rect(&mut s, json!("#ff0000"));
    rect(&mut s, json!("#ff0000"));
    set_props(&mut s, &[locked], json!({"locked": true}));
    run(&mut s, "select.set", json!({"ids": [picked.0]}));
    let r = run(&mut s, "recolor.apply", json!({"map": {"#ff0000": "#0000ff"}}));
    assert_eq!(r["notChanged"], json!({"locked": 0, "hidden": 0}), "{r}");
    assert!(r.get("warning").is_none(), "{r}");
    // Everything selected, with nothing locked or hidden.
    run(&mut s, "object.unlockAll", json!({}));
    select_all(&mut s);
    let r = run(&mut s, "recolor.apply", json!({"map": {"#ff0000": "#00ff00"}}));
    assert_eq!(r["notChanged"], json!({"locked": 0, "hidden": 0}), "{r}");
    assert!(r.get("warning").is_none(), "{r}");
}

/// A row's own `model` takes the place of the command's for that row's colors; a bad one fails
/// before editing; `recolor.randomize` moves it with its new color.
#[test]
fn a_rows_model_applies_to_its_own_colors() {
    let mut s = session();
    let (a, b) = (rect(&mut s, json!("#ff00ff")), rect(&mut s, json!("#00ffff")));
    select_all(&mut s);
    let row = |from: &str, to: Value| json!({"from": [from], "to": to});
    let mut first = row("#ff00ff", json!({"c": 0, "m": 1, "y": 0, "k": 0}));
    first["model"] = json!("new");
    let map = json!([first, row("#00ffff", json!({"c": 1, "m": 0, "y": 0, "k": 0}))]);
    run(&mut s, "recolor.apply", json!({"map": map}));
    assert_eq!(fill(&s, a), Color::cmyk(0.0, 1.0, 0.0, 0.0), "the row with `new` takes the CMYK color");
    assert_eq!(fill(&s, b).model(), vectorcraft_color::cms::Model::Rgb, "the other row keeps RGB");
    run(&mut s, "edit.undo", json!({}));
    let mut keep = map.clone();
    keep[0]["model"] = json!("keep");
    run(&mut s, "recolor.apply", json!({"map": keep, "model": "new"}));
    assert_eq!(fill(&s, a).model(), vectorcraft_color::cms::Model::Rgb, "the row's `keep` wins over the command's `new`");
    assert_eq!(fill(&s, b), Color::cmyk(1.0, 0.0, 0.0, 0.0));
    run(&mut s, "edit.undo", json!({}));
    for bad in [json!("nope"), json!(42)] {
        let mut m = map.clone();
        m[0]["model"] = bad.clone();
        assert!(s.execute("recolor.apply", &json!({"map": m})).is_err(), "{bad}");
    }
    assert_eq!(fill(&s, a).to_hex(), "#ff00ff", "nothing changed");
    let r = run(&mut s, "recolor.randomize", json!({"map": map, "seed": 1}));
    let out = r["map"].as_array().unwrap();
    let moved = out.iter().find(|r| r.get("model").is_some()).expect("the model stays on a row");
    assert_eq!((&moved["to"], &moved["model"]), (&json!("cmyk 0 100 0 0"), &json!("new")), "{r}");
    assert_eq!(out.iter().filter(|r| r.get("model").is_some()).count(), 1, "{r}");
}

/// Recolor Artwork's commands refuse a parameter of the wrong form, such as `limitTo: 5` or
/// `includeImages: "false"`, with an error that names it; the art keeps its color and no undo
/// step is recorded. A null counts as a value left out.
#[test]
fn recolor_commands_refuse_params_of_the_wrong_form() {
    let mut s = session();
    let art = rect(&mut s, json!("#1a1a1a"));
    select_all(&mut s);
    let undo = |s: &Session| s.doc().unwrap().history.undo.len();
    let before = undo(&s);
    let map = json!({"#1a1a1a": "#ff0000"});
    let rows = json!([{"from": ["#1a1a1a"], "to": "#ff0000", "exclude": "true"}]);
    for (cmd, p, msg) in [
        ("recolor.apply", json!({"map": map, "limitTo": 5}), "no swatch library `5`"),
        ("recolor.apply", json!({"map": map, "limitTo": true}), "no swatch library `true`"),
        ("recolor.reduce", json!({"limitTo": 216}), "no swatch library `216`"),
        ("recolor.apply", json!({"map": map, "includeImages": "false"}), "`includeImages` must be true or false"),
        ("recolor.apply", json!({"map": map, "includePatterns": 0}), "`includePatterns` must be true or false"),
        ("recolor.apply", json!({"map": map, "method": 5}), "unknown method `5`"),
        ("recolor.reduce", json!({"method": true}), "unknown method `true`"),
        ("recolor.reduce", json!({"colors": "2"}), "`colors` must be a number"),
        ("recolor.reduce", json!({"colors": 2.5}), "`colors` must be a whole number"),
        ("recolor.reduce", json!({"preserve": "none"}), "`preserve` must be an object"),
        ("recolor.reduce", json!({"preserve": {"white": "false"}}), "`white` must be true or false"),
        ("recolor.apply", json!({"map": rows}), "`exclude` must be true or false"),
        ("recolor.apply", json!({"map": map, "group": 5}), "`group` must be a string"),
        ("recolor.apply", json!({"map": map, "rename": 5}), "`rename` must be a string"),
        ("recolor.apply", json!({"map": map, "groupColors": "#00ff00"}), "`groupColors` must be an array"),
        ("recolor.randomize", json!({"map": rows}), "`exclude` must be true or false"),
        ("recolor.randomize", json!({"map": map, "seed": "4"}), "`seed` must be a number"),
        ("recolor.randomize", json!({"map": map, "seed": -1}), "`seed` must be a whole number"),
        ("recolor.randomize", json!({"map": map, "order": "false"}), "`order` must be true or false"),
        ("recolor.randomize", json!({"map": map, "saturationBrightness": 1}), "`saturationBrightness` must be true or false"),
    ] {
        let e = s.execute(cmd, &p).unwrap_err().to_string();
        assert!(e.contains(msg), "{cmd} {p}: {e}");
    }
    assert_eq!(fill(&s, art).to_hex(), "#1a1a1a", "nothing changed");
    assert_eq!(undo(&s), before, "no undo step");
    let r = run(&mut s, "recolor.reduce", json!({}));
    assert_eq!(r["method"], "scaleTints");
    assert!(s.execute("recolor.randomize", &json!({"map": map, "seed": null})).is_err());
    let r = run(&mut s, "recolor.randomize", json!({"map": map}));
    assert_eq!(r["map"][0]["to"], "rgb 255 0 0");
    run(&mut s, "recolor.apply", json!({"map": map}));
    assert_eq!(fill(&s, art).to_hex(), "#ff0000");
}

#[test]
fn document_model_converts_the_colours_of_a_group_too() {
    let mut s = session();
    run(&mut s, "file.new", json!({"width": 400, "height": 200, "colorMode": "cmyk"}));
    run(&mut s, "swatch.newGroup", json!({"name": "Theme", "colors": ["cmyk 0 0 0 50"]}));
    let group = |s: &Session| -> Vec<Color> {
        let g = s.doc().unwrap().doc.swatch_groups.iter().find(|g| g.name == "Theme").unwrap();
        g.swatches.iter().filter_map(|w| w.paint.color()).collect()
    };
    // Group-only edit from the rows, and with explicit group colours.
    let cmyk = |cs: &[Color]| cs.len() == 1 && cs.iter().all(|c| c.model() == vectorcraft_color::cms::Model::Cmyk);
    run(&mut s, "recolor.apply", json!({"map": {"cmyk 0 0 0 50": "#ff0000"}, "group": "Theme", "model": "document"}));
    assert!(cmyk(&group(&s)), "{:?}", group(&s));
    run(&mut s, "recolor.apply", json!({"map": [], "group": "Theme", "groupColors": ["#00ff00"], "model": "document"}));
    assert!(cmyk(&group(&s)), "{:?}", group(&s));
}

fn stroke(s: &Session, id: NodeId) -> Color {
    s.doc().unwrap().doc.node(id).unwrap().appearance.stroke_paint().color().unwrap()
}

/// Global Adjust changes every colour the rows recolour, each one separately (the colours of a
/// row of several, fills and strokes alike), in its own model, as one undo step; an excluded
/// row's colours and preserved colours stay.
#[test]
fn global_adjust_changes_every_recolored_color() {
    let mut s = session();
    let red = rect(&mut s, json!("#ff0000"));
    let pink = rect(&mut s, json!("#ff8080"));
    let cmyk = rect(&mut s, json!({"c": 100, "m": 0, "y": 0, "k": 0}));
    let kept = rect(&mut s, json!("#00ff00"));
    run(&mut s, "paint.setStroke", json!({"ids": [red.0], "color": "#0000ff"}));
    select_all(&mut s);
    let map = json!([
        {"from": ["rgb 255 0 0", "rgb 255 128 128"], "to": "rgb 255 0 0"},
        {"from": ["cmyk 100 0 0 0"], "to": "cmyk 100 0 0 0"},
        {"from": ["rgb 0 0 255"], "to": "rgb 0 0 255"},
        {"from": ["rgb 0 255 0"], "to": "rgb 0 255 0", "exclude": true},
    ]);
    let undo = s.doc().unwrap().history.undo.len();
    let sat = |c: Color| c.to_hsb()[1];
    let saturations = [fill(&s, red), fill(&s, pink), fill(&s, cmyk), stroke(&s, red)].map(sat);
    let r = run(&mut s, "recolor.apply", json!({"map": map, "method": "scaleTints", "globalAdjust": {"saturation": -50}}));
    assert_eq!(r["changed"], 4, "three fills and a stroke: {r}");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    let after = [fill(&s, red), fill(&s, pink), fill(&s, cmyk), stroke(&s, red)].map(sat);
    for (n, what) in ["red", "pink", "cyan", "the stroke"].iter().enumerate() {
        // CMYK reads back through the profile-free conversion, so its saturation is near half, not exact.
        assert!((after[n] - saturations[n] * 0.5).abs() < 0.05, "{what} has about half its saturation: {} → {}", saturations[n], after[n]);
    }
    assert!(close(fill(&s, red), Color::rgb(1.0, 0.5, 0.5)), "{:?}", fill(&s, red));
    assert!(close(fill(&s, pink), Color::rgb(1.0, 0.75, 0.75)), "each colour of a row changes on its own: {:?}", fill(&s, pink));
    assert!(matches!(fill(&s, cmyk), Color::Cmyk { .. }), "a CMYK colour stays CMYK: {:?}", fill(&s, cmyk));
    assert_eq!(fill(&s, kept).to_hex(), "#00ff00", "an excluded row keeps its colours");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(fill(&s, red).to_hex(), "#ff0000");
    assert_eq!(fill(&s, pink).to_hex(), "#ff8080");
    assert_eq!(stroke(&s, red).to_hex(), "#0000ff");
    // Brightness -100 makes every recolored color black; the rows' new colors are taken first.
    run(&mut s, "recolor.apply", json!({"map": [{"from": ["#ff0000"], "to": "#00ff00"}], "globalAdjust": {"brightness": -100}}));
    assert_eq!(fill(&s, red).to_hex(), "#000000");
    assert_eq!(fill(&s, pink).to_hex(), "#ff8080", "a colour no row holds stays");
}

/// Global Adjust at 0 changes nothing, a global swatch's link included, and a non-zero adjustment
/// gives the art the adjusted colour without the link.
#[test]
fn global_adjust_at_zero_keeps_colors_and_links() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Brand", "color": "#2878f0", "global": true}));
    let art = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [art.0], "swatch": "Brand"}));
    select_all(&mut s);
    let link = |s: &Session| match s.doc().unwrap().doc.node(art).unwrap().appearance.fill_paint() {
        vectorcraft_color::Paint::Solid { swatch, .. } => swatch,
        p => panic!("a solid fill: {p:?}"),
    };
    let before = fill(&s, art);
    let zero = json!({"saturation": 0, "brightness": 0, "temperature": 0, "luminosity": 0});
    run(&mut s, "recolor.apply", json!({"map": {"rgb 40 120 240": "rgb 40 120 240"}, "globalAdjust": zero}));
    assert_eq!(fill(&s, art), before);
    assert_eq!(link(&s).as_deref(), Some("Brand"), "the link stays");
    run(&mut s, "recolor.apply", json!({"map": {"rgb 40 120 240": "rgb 40 120 240"}, "globalAdjust": {"temperature": 50}}));
    let [r, _, b] = fill(&s, art).to_rgb();
    let [r0, _, b0] = before.to_rgb();
    assert!(r > r0 && b < b0, "warmer: {:?}", fill(&s, art));
    assert_eq!(link(&s), None, "the adjusted colour is no longer the swatch's");
}

/// With Limit to Library each row's new colour takes the Global Adjust and then snaps to the
/// library; a colour group rewritten with the rows' new colours takes the adjustment too.
#[test]
fn global_adjust_with_a_library_and_a_group() {
    let mut s = session();
    let art = rect(&mut s, json!("#f01020"));
    select_all(&mut s);
    run(&mut s, "recolor.apply", json!({"map": {"#f01020": "#f01020"}, "limitTo": "Web Safe 216", "globalAdjust": {"brightness": -100}}));
    assert_eq!(fill(&s, art).to_hex(), "#000000", "black, a colour of the library");
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "swatch.newGroup", json!({"name": "Theme", "colors": ["#f01020"]}));
    run(&mut s, "recolor.apply", json!({"map": [{"from": ["#f01020"], "to": "#f01020"}], "group": "Theme", "globalAdjust": {"saturation": -100}}));
    let g = s.doc().unwrap().doc.swatch_groups.iter().find(|g| g.name == "Theme").unwrap().clone();
    let c = g.swatches[0].paint.color().unwrap();
    assert!(c.to_hsb()[1] < 1e-3, "the group's colour is adjusted: {c:?}");
    assert_eq!(c, fill(&s, art), "as the art is");
}

/// Art linked to a global swatch of the rewritten group takes the same Global Adjust as unlinked
/// art of its color: at 100% it keeps the link, and a tint whose adjusted color is not the
/// swatch's new color at that tint takes the adjusted color and loses the link.
#[test]
fn global_adjust_gives_linked_tints_of_a_group_the_adjusted_color() {
    let mut s = session();
    run(&mut s, "swatch.newGroup", json!({"name": "Theme", "colors": ["#ff0000"]}));
    let name = s.doc().unwrap().doc.swatch_groups.iter().find(|g| g.name == "Theme").unwrap().swatches[0].name.clone();
    run(&mut s, "swatch.edit", json!({"name": name, "global": true}));
    let full = rect(&mut s, json!("#000000"));
    let tint = rect(&mut s, json!("#000000"));
    run(&mut s, "paint.setFill", json!({"ids": [full.0], "swatch": name}));
    run(&mut s, "paint.setFill", json!({"ids": [tint.0], "swatch": name, "tint": 50}));
    let link = |s: &Session, id: NodeId| match s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint() {
        vectorcraft_color::Paint::Solid { color, swatch, tint } => (color, swatch, tint),
        p => panic!("{p:?}"),
    };
    select_all(&mut s);
    let tint_key = vectorcraft_color::recolor::ColorKey::of(&fill(&s, tint)).to_string();
    let rows = json!([{"from": ["rgb 255 0 0", tint_key], "to": "#ff0000"}]);
    run(&mut s, "recolor.apply", json!({"map": rows, "method": "scaleTints", "group": "Theme", "globalAdjust": {"brightness": -50}}));
    let (c, w, t) = link(&s, full);
    assert!(close(c, Color::rgb(0.5, 0.0, 0.0)) && w.as_deref() == Some(name.as_str()) && t == 1.0, "{c:?} {w:?} {t}");
    let (c, w, _) = link(&s, tint);
    assert!(close(c, Color::rgb(0.5, 0.25, 0.25)), "the tint's own color, adjusted: {c:?}");
    assert_eq!(w, None, "the adjusted tint is not a tint of the swatch's new color");
}

/// `globalAdjust` must be an object of numbers from -100 to 100; a refusal changes nothing and
/// records no undo step. A null counts as left out.
#[test]
fn global_adjust_refuses_params_of_the_wrong_form() {
    let mut s = session();
    let art = rect(&mut s, json!("#ff0000"));
    select_all(&mut s);
    let undo = s.doc().unwrap().history.undo.len();
    let map = json!({"#ff0000": "#ff0000"});
    for (adjust, msg) in [
        (json!(5), "`globalAdjust` must be an object"),
        (json!({"saturation": "50"}), "`saturation` must be a number"),
        (json!({"saturation": null}), "`saturation` must be a number"),
        (json!({"brightness": 101}), "`brightness` must be between -100 and 100 (got 101)"),
        (json!({"luminosity": -100.5}), "`luminosity` must be between -100 and 100 (got -100.5)"),
    ] {
        let e = s.execute("recolor.apply", &json!({"map": map, "globalAdjust": adjust})).unwrap_err().to_string();
        assert!(e.contains(msg), "{adjust}: {e}");
    }
    assert_eq!(fill(&s, art).to_hex(), "#ff0000", "nothing changed");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "no undo step");
    assert!(s.execute("recolor.apply", &json!({"map": {"#ff0000": "#0000ff"}, "globalAdjust": null})).is_err());
    assert_eq!(fill(&s, art).to_hex(), "#ff0000");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    run(&mut s, "recolor.apply", json!({"map": map, "globalAdjust": {"temperature": -100}}));
    assert_ne!(fill(&s, art).to_hex(), "#ff0000", "an amount at the end of the range applies");
}

/// A placed `w` × `h` px image whose left half is `left` and right half `right` (RGBA), and its
/// bounds on the page.
fn halves_image(s: &mut Session, w: u32, h: u32, left: [u8; 4], right: [u8; 4]) -> (NodeId, craft_geom::Rect) {
    let img = image::RgbaImage::from_fn(w, h, |x, _| image::Rgba(if x < w / 2 { left } else { right }));
    let mut png = Vec::new();
    {
        let __dyn: image::DynamicImage = img.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let r = run(s, "file.place", json!({"name": "halves.png", "dataBase64": vectorcraft_format::base64_encode(&png)}));
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    let b = s.doc().unwrap().doc.node(id).unwrap().visual_bounds().unwrap();
    (id, b)
}

fn pick_theme(s: &mut Session, p: Value) -> Vec<String> {
    keys(&run(s, "recolor.pickTheme", p)["colors"])
}

/// A click takes the palette of the object a Selection tool click takes (a whole group), the most
/// used color first, each in its own model; a click on empty canvas or on a hidden object takes
/// nothing. Locked objects are read. Picking changes nothing.
#[test]
fn theme_picker_click_takes_the_palette_of_the_whole_object() {
    let mut s = session();
    let a = rect(&mut s, json!("#ff0000"));
    let b = rect(&mut s, json!({"c": 0, "m": 0, "y": 100, "k": 0}));
    let c = rect(&mut s, json!("#ff0000"));
    run(&mut s, "paint.setStroke", json!({"ids": [c.0], "color": "#0000ff"}));
    // x 70 to 85 and 90 to 105.
    let hidden = rect(&mut s, json!("#00ff00"));
    let locked = rect(&mut s, json!("#ff00ff"));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0, c.0]}));
    run(&mut s, "object.group", json!({}));
    run(&mut s, "object.hide", json!({"ids": [hidden.0]}));
    run(&mut s, "object.lock", json!({"ids": [locked.0]}));
    let undo = s.doc().unwrap().history.undo.len();
    let doc = s.doc().unwrap().doc.clone();
    // A click on `b` (x 30 to 45): the group's three rectangles, red the most used.
    let r = run(&mut s, "recolor.pickTheme", json!({"picks": [{"at": [37, 17]}]}));
    assert_eq!(keys(&r["colors"]), ["rgb 255 0 0", "cmyk 0 0 100 0", "rgb 0 0 255"], "{r}");
    assert_eq!(r["objects"], 3);
    assert_eq!(pick_theme(&mut s, json!({"picks": [{"at": [37, 17]}], "colors": 2})).len(), 2, "at most `colors`");
    assert!(pick_theme(&mut s, json!({"picks": [{"at": [300, 150]}]})).is_empty(), "empty canvas");
    assert!(pick_theme(&mut s, json!({"picks": [{"at": [77, 17]}]})).is_empty(), "a hidden object");
    assert_eq!(pick_theme(&mut s, json!({"picks": [{"at": [97, 17]}]})), ["rgb 255 0 255"], "a locked object");
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "no undo step");
    assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &doc), "the document stays as it was");
}

/// A marquee takes the part of an image inside it and every painted object it touches; several
/// picks (Shift) add up. A click on an image takes all its pixels.
#[test]
fn theme_picker_marquee_takes_the_area_and_picks_add_up() {
    let mut s = session();
    let (_, b) = halves_image(&mut s, 64, 32, [255, 0, 0, 255], [0, 0, 255, 255]);
    let (mid, y) = ((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0);
    let left = json!({"rect": [b.x0 + 1.0, b.y0 + 1.0, mid - 1.0, b.y1 - 1.0]});
    assert_eq!(pick_theme(&mut s, json!({"picks": [left]})), ["rgb 255 0 0"], "the left half alone");
    let right_backwards = json!({"rect": [b.x1 - 1.0, b.y1 - 1.0, mid + 1.0, b.y0 + 1.0]});
    assert_eq!(pick_theme(&mut s, json!({"picks": [right_backwards]})), ["rgb 0 0 255"], "a marquee drawn backwards");
    let both = pick_theme(&mut s, json!({"picks": [left, right_backwards]}));
    assert_eq!(both.len(), 2, "Shift adds a second area: {both:?}");
    assert_eq!(pick_theme(&mut s, json!({"picks": [{"at": [mid, y]}]})).len(), 2, "a click takes the whole image");
    // Two rectangles away from the image: a marquee touching both takes both.
    let r1 = rect(&mut s, json!("#00ff00"));
    let r2 = rect(&mut s, json!("#ffff00"));
    let (b1, b2) = {
        let d = &s.doc().unwrap().doc;
        (d.node(r1).unwrap().visual_bounds().unwrap(), d.node(r2).unwrap().visual_bounds().unwrap())
    };
    let over = json!({"rect": [b1.x1 - 2.0, b1.y0 + 2.0, b2.x0 + 2.0, b1.y0 + 4.0]});
    let mut got = pick_theme(&mut s, json!({"picks": [over]}));
    got.sort();
    assert_eq!(got, ["rgb 0 255 0", "rgb 255 255 0"]);
}

/// A distorted image is read where its pixels are drawn, between its corners.
#[test]
fn theme_picker_reads_a_distorted_image_where_it_is_drawn() {
    let mut s = session();
    let (id, b) = halves_image(&mut s, 64, 32, [255, 0, 0, 255], [0, 0, 255, 255]);
    let (x, y0, y1) = (b.x1 + 20.0, b.y0, b.y1);
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "object.distort", json!({"corners": [[x + 40.0, y0], [x + 60.0, y0], [x + 100.0, y1], [x, y1]]}));
    // The lower left of the trapezoid, outside the rectangle the image was placed in: red.
    assert_eq!(pick_theme(&mut s, json!({"picks": [{"rect": [x + 2.0, y1 - 4.0, x + 20.0, y1 - 1.0]}]})), ["rgb 255 0 0"]);
    // Where the image was: nothing.
    assert!(pick_theme(&mut s, json!({"picks": [{"rect": [b.x0 + 1.0, b.y0 + 1.0, b.x1 - 1.0, b.y1 - 1.0]}]})).is_empty());
    // A marquee reaching past the horizon its sides meet at (a quarter of its height above its
    // top) still reads every pixel it covers.
    let h = y1 - y0;
    let mut both = pick_theme(&mut s, json!({"picks": [{"rect": [x - 10.0, y0 - h, x + 110.0, y1 + 1.0]}]}));
    both.sort();
    assert_eq!(both, ["rgb 0 0 255", "rgb 255 0 0"]);
}

/// Pixels less than half opaque are left out, and so is an image whose pixels can't be read.
#[test]
fn theme_picker_leaves_out_clear_pixels_and_unreadable_images() {
    let mut s = session();
    let (_, b) = halves_image(&mut s, 8, 8, [255, 0, 0, 255], [0, 0, 255, 100]);
    let all = json!({"rect": [b.x0, b.y0, b.x1, b.y1]});
    assert_eq!(pick_theme(&mut s, json!({"picks": [all]})), ["rgb 255 0 0"]);
    let cut = super::menucmds::place_undecodable_png(&mut s);
    let cb = s.doc().unwrap().doc.node(cut).unwrap().visual_bounds().unwrap();
    let r = run(&mut s, "recolor.pickTheme", json!({"picks": [{"rect": [cb.x0, cb.y0, cb.x1, cb.y1]}]}));
    assert_eq!(r["colors"], json!(["rgb 255 0 0"]), "the undecodable image adds nothing to the red under it: {r}");
}

/// A large image is read through about 65,536 pixels: its palette still holds both halves.
#[test]
fn theme_picker_reads_a_large_image_within_its_pixel_budget() {
    let mut s = session();
    let (_, b) = halves_image(&mut s, 2000, 1000, [10, 200, 30, 255], [250, 240, 10, 255]);
    let (mid, y) = ((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0);
    let mut got = pick_theme(&mut s, json!({"picks": [{"at": [mid, y]}]}));
    got.sort();
    assert_eq!(got, ["rgb 10 200 30", "rgb 250 240 10"]);
}

/// A symbol instance gives the colors of the art it shows, by a click or a marquee; a pattern fill
/// gives the colors of its tile and of the patterns the tile uses.
#[test]
fn theme_picker_reads_symbol_art_and_nested_patterns() {
    let mut s = session();
    let r = rect(&mut s, json!("#00ff00"));
    run(&mut s, "select.set", json!({"ids": [r.0]}));
    let inst = NodeId(run(&mut s, "symbol.new", json!({"name": "Dot"}))["id"].as_u64().unwrap());
    let b = s.doc().unwrap().doc.node(inst).unwrap().visual_bounds().unwrap();
    let (cx, cy) = ((b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0);
    assert_eq!(pick_theme(&mut s, json!({"picks": [{"at": [cx, cy]}]})), ["rgb 0 255 0"], "a click on the instance");
    assert_eq!(pick_theme(&mut s, json!({"picks": [{"rect": [cx, cy, cx + 1.0, cy + 1.0]}]})), ["rgb 0 255 0"], "a marquee");
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    std::sync::Arc::make_mut(&mut doc.symbols[0].art).visible = false;
    assert_eq!(pick_theme(&mut s, json!({"picks": [{"at": [cx, cy]}]})), ["rgb 0 255 0"], "the art shows though its root is hidden");
    select_all(&mut s);
    run(&mut s, "edit.clear", json!({}));
    // Pattern "inner" of a red square fills a square, which becomes pattern "outer".
    let red = rect(&mut s, json!("#ff0000"));
    let inner = run(&mut s, "object.pattern.make", json!({"ids": [red.0], "edit": false}))["name"].as_str().unwrap().to_string();
    let tile = rect(&mut s, json!("#0000ff"));
    run(&mut s, "paint.setFill", json!({"ids": [tile.0], "swatch": inner}));
    let outer = run(&mut s, "object.pattern.make", json!({"ids": [tile.0], "edit": false}))["name"].as_str().unwrap().to_string();
    let art = rect(&mut s, json!("#0000ff"));
    run(&mut s, "paint.setFill", json!({"ids": [art.0], "swatch": outer}));
    let b = s.doc().unwrap().doc.node(art).unwrap().visual_bounds().unwrap();
    let got = pick_theme(&mut s, json!({"picks": [{"at": [(b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0]}]}));
    assert!(got.contains(&"rgb 255 0 0".to_string()), "the inner pattern's red: {got:?}");
}

/// A grayscale image that a fill color colorizes gives that color, not its grays.
#[test]
fn theme_picker_reads_the_color_of_a_colorized_image() {
    let mut s = session();
    let mut png = Vec::new();
    {
        let __dyn: image::DynamicImage = (image::GrayImage::from_pixel(8, 8, image::Luma([90]))).into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let r = run(&mut s, "file.place", json!({"name": "gray.png", "dataBase64": vectorcraft_format::base64_encode(&png)}));
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    let b = s.doc().unwrap().doc.node(id).unwrap().visual_bounds().unwrap();
    let at = json!({"picks": [{"at": [(b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0]}]});
    assert_eq!(pick_theme(&mut s, at.clone()), ["rgb 90 90 90"], "uncolorized: its grays");
    run(&mut s, "paint.setFill", json!({"ids": [id.0], "color": "#ff0000"}));
    assert!(s.doc().unwrap().doc.node(id).unwrap().extras().colorize.is_some(), "the fill colorizes the image");
    assert_eq!(pick_theme(&mut s, at), ["rgb 255 0 0"]);
}

/// A hidden fill gives no color, and a marquee in a clip group reads only what the clipping path
/// lets through.
#[test]
fn theme_picker_leaves_out_hidden_fills_and_clipped_art() {
    let mut s = session();
    let shape = |s: &mut Session, x: f64, w: f64, fill: &str| {
        let id = NodeId(run(s, "shape.rectangle", json!({"x": x, "y": 10, "width": w, "height": 15}))["id"].as_u64().unwrap());
        run(s, "paint.setFill", json!({"ids": [id.0], "color": fill}));
        run(s, "paint.setStroke", json!({"ids": [id.0], "none": true}));
        id
    };
    let hidden = shape(&mut s, 200.0, 15.0, "#ff00ff");
    run(&mut s, "select.set", json!({"ids": [hidden.0]}));
    run(&mut s, "appearance.setItem", json!({"index": 0, "visible": false}));
    assert!(pick_theme(&mut s, json!({"picks": [{"rect": [205, 12, 210, 20]}]})).is_empty(), "a hidden fill");
    // A marquee inside an outlined square without a fill misses it; inside a filled one it takes it.
    let outline = shape(&mut s, 250.0, 40.0, "#00ffff");
    run(&mut s, "paint.setFill", json!({"ids": [outline.0], "none": true}));
    run(&mut s, "paint.setStroke", json!({"ids": [outline.0], "color": "#ffff00"}));
    assert!(pick_theme(&mut s, json!({"picks": [{"rect": [260, 13, 270, 20]}]})).is_empty(), "inside the outline");
    assert_eq!(pick_theme(&mut s, json!({"picks": [{"rect": [245, 13, 260, 20]}]})), ["rgb 255 255 0"], "across the outline");
    run(&mut s, "paint.setFill", json!({"ids": [outline.0], "color": "#00ffff"}));
    assert_eq!(pick_theme(&mut s, json!({"picks": [{"rect": [260, 13, 270, 20]}]})).len(), 2, "inside the fill");
    // Red runs from x 10 to 110 and green from 50 to 60; the clipping path lets x 10 to 40 through.
    let red = shape(&mut s, 10.0, 100.0, "#ff0000");
    let green = shape(&mut s, 50.0, 10.0, "#00ff00");
    let clip = shape(&mut s, 10.0, 30.0, "#0000ff");
    run(&mut s, "select.set", json!({"ids": [red.0, green.0, clip.0]}));
    run(&mut s, "object.clippingMask.make", json!({}));
    assert_eq!(pick_theme(&mut s, json!({"picks": [{"rect": [30, 12, 55, 20]}]})), ["rgb 255 0 0"]);
}

/// Art in nested clip groups whose clipping paths cross too often to combine gives no color, and the
/// reply says that the palette is incomplete.
#[test]
fn theme_picker_reports_clipping_paths_it_cannot_combine() {
    use craft_geom::{PathData, Rect, shapes::rectangle};

    let mut s = session();
    let red = rect(&mut s, json!("#ff0000"));
    // Each side of it runs inside one of the bars below.
    let square = rectangle(Rect::new(5.1, 5.1, 90.1, 90.1));
    let mut inside = red;
    let mut clip = red;
    for _ in 0..2 {
        clip = rect(&mut s, json!("#0000ff"));
        set_path(&mut s, clip, square.clone());
        run(&mut s, "select.set", json!({"ids": [inside.0, clip.0]}));
        run(&mut s, "object.clippingMask.make", json!({}));
        inside = s.doc().unwrap().doc.parent_of(clip).unwrap();
    }
    let pick = json!({"picks": [{"rect": [0, 0, 100, 100]}]});
    let r = run(&mut s, "recolor.pickTheme", pick.clone());
    assert_eq!((keys(&r["colors"]), &r["clipWorkLimited"]), (vec!["rgb 255 0 0".to_string()], &json!(false)));

    // 1,100 bars across and 1,100 down: 4,840,000 pairs of their edges can cross.
    let bar = |i: u32| {
        let at = f64::from(i) * 0.5;
        let across = rectangle(Rect::new(0.0, at, 550.0, at + 0.25));
        across.subpaths.into_iter().chain(rectangle(Rect::new(at, 0.0, at + 0.25, 550.0)).subpaths)
    };
    set_path(&mut s, clip, PathData::new((0..1100).flat_map(bar).collect()));
    let r = run(&mut s, "recolor.pickTheme", pick.clone());
    assert_eq!((keys(&r["colors"]), &r["clipWorkLimited"]), (vec![], &json!(true)));
    // A marquee beside the art misses nothing, and hidden art has no color to miss.
    let r = run(&mut s, "recolor.pickTheme", json!({"picks": [{"rect": [600, 600, 610, 610]}]}));
    assert_eq!((keys(&r["colors"]), &r["clipWorkLimited"]), (vec![], &json!(false)), "beside the art");
    run(&mut s, "object.hide", json!({"ids": [red.0]}));
    let r = run(&mut s, "recolor.pickTheme", pick);
    assert_eq!((keys(&r["colors"]), &r["clipWorkLimited"]), (vec![], &json!(false)), "hidden art");
}

/// Give path `id` the outline `path`.
fn set_path(s: &mut Session, id: NodeId, path: craft_geom::PathData) {
    s.edit("path", |d, _| {
        *d.node_mut(id).unwrap().path_data_mut().unwrap() = path;
        Ok(())
    })
    .unwrap();
}

/// An image in a clip group gives only the pixels inside its clipping path, by a click or a
/// marquee.
#[test]
fn theme_picker_reads_an_image_inside_its_clipping_path() {
    let mut s = session();
    // Red, with blue 6 × 3 px blocks in the corners, which an ellipse inscribed in the image leaves out.
    let (w, h) = (64, 32);
    let img = image::RgbaImage::from_fn(w, h, |x, y| {
        let corner = (x < 6 || x >= w - 6) && (y < 3 || y >= h - 3);
        image::Rgba(if corner { [0, 0, 255, 255] } else { [255, 0, 0, 255] })
    });
    let mut png = Vec::new();
    {
        let __dyn: image::DynamicImage = img.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let r = run(&mut s, "file.place", json!({"name": "corners.png", "dataBase64": vectorcraft_format::base64_encode(&png)}));
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    let b = s.doc().unwrap().doc.node(id).unwrap().visual_bounds().unwrap();
    let all = json!({"picks": [{"rect": [b.x0, b.y0, b.x1, b.y1]}]});
    assert_eq!(pick_theme(&mut s, all.clone()).len(), 2, "unclipped: red and blue");
    let e = NodeId(run(&mut s, "shape.ellipse", json!({"x": b.x0, "y": b.y0, "width": b.width(), "height": b.height()}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [id.0, e.0]}));
    run(&mut s, "object.clippingMask.make", json!({}));
    assert_eq!(pick_theme(&mut s, all), ["rgb 255 0 0"], "a marquee");
    let center = json!({"picks": [{"at": [(b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0]}]});
    assert_eq!(pick_theme(&mut s, center), ["rgb 255 0 0"], "a click");
}

/// An object in a clip group that its clipping path hides gives no color, even inside the
/// clipping path's box.
#[test]
fn theme_picker_leaves_out_art_a_curved_clipping_path_hides() {
    let mut s = session();
    let shape = |s: &mut Session, x: f64, y: f64, w: f64, h: f64, fill: &str| {
        let id = NodeId(run(s, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h}))["id"].as_u64().unwrap());
        run(s, "paint.setFill", json!({"ids": [id.0], "color": fill}));
        run(s, "paint.setStroke", json!({"ids": [id.0], "none": true}));
        id
    };
    // A red square in the middle of a 100 × 100 ellipse, and a green one in its top left corner.
    let red = shape(&mut s, 40.0, 40.0, 20.0, 20.0, "#ff0000");
    let green = shape(&mut s, 0.0, 0.0, 8.0, 8.0, "#00ff00");
    let e = NodeId(run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 100, "height": 100}))["id"].as_u64().unwrap());
    let all = json!({"picks": [{"rect": [-5, -5, 105, 105]}]});
    let mut both = pick_theme(&mut s, all.clone());
    both.retain(|k| k == "rgb 255 0 0" || k == "rgb 0 255 0");
    assert_eq!(both.len(), 2, "unclipped: both squares");
    run(&mut s, "select.set", json!({"ids": [red.0, green.0, e.0]}));
    run(&mut s, "object.clippingMask.make", json!({}));
    assert_eq!(pick_theme(&mut s, all), ["rgb 255 0 0"], "the corner square is hidden");
}

/// A group made a clipping mask clips to where its members overlap, so art inside one member
/// only gives no color.
#[test]
fn theme_picker_leaves_out_art_outside_a_group_masks_overlap() {
    let mut s = session();
    // Blue in the overlap (x 40 to 60), red inside the left member only.
    let blue = filled(&mut s, [45.0, 45.0, 10.0, 10.0], "#0000ff");
    let red = filled(&mut s, [15.0, 45.0, 10.0, 10.0], "#ff0000");
    let (a, b) = (filled(&mut s, [10.0, 40.0, 50.0, 20.0], "#000000"), filled(&mut s, [40.0, 40.0, 50.0, 20.0], "#000000"));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let mask = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [blue.0, red.0, mask.0]}));
    run(&mut s, "object.clippingMask.make", json!({}));
    // A click on the blue square takes the whole clip group, and a marquee over all of it.
    for pick in [json!({"at": [50, 50]}), json!({"rect": [0, 0, 100, 100]})] {
        let mut got = pick_theme(&mut s, json!({"picks": [pick]}));
        got.retain(|k| k == "rgb 255 0 0" || k == "rgb 0 0 255");
        assert_eq!(got, ["rgb 0 0 255"], "the red square lies outside the overlap");
    }
}

/// A filled rectangle without a stroke.
fn filled(s: &mut Session, [x, y, w, h]: [f64; 4], fill: &str) -> NodeId {
    let id = NodeId(run(s, "shape.rectangle", json!({"x": x, "y": y, "width": w, "height": h}))["id"].as_u64().unwrap());
    run(s, "paint.setFill", json!({"ids": [id.0], "color": fill}));
    run(s, "paint.setStroke", json!({"ids": [id.0], "none": true}));
    id
}

/// An enabled opacity mask that clips shows the art only where its mask art is lighter than black: white mask art over
/// the red square of three lets red alone through, and black mask art hides all three. Inside a clip group, the masked
/// art shows only where the mask and the clipping path both let it.
#[test]
fn theme_picker_reads_only_what_a_clipping_opacity_mask_shows() {
    let all = json!({"picks": [{"rect": [-10, -10, 120, 110]}]});
    // A red, a blue and a green square under one mask.
    let masked = |[red, blue, green]: [[f64; 4]; 3], mask_art: [f64; 4], mask_fill: &str| {
        let mut s = session();
        let red = filled(&mut s, red, "#ff0000");
        let blue = filled(&mut s, blue, "#0000ff");
        let green = filled(&mut s, green, "#00ff00");
        let mask = filled(&mut s, mask_art, mask_fill);
        run(&mut s, "select.set", json!({"ids": [red.0, blue.0, green.0, mask.0]}));
        let g = NodeId(run(&mut s, "transparency.makeOpacityMask", json!({"clip": true}))["id"].as_u64().unwrap());
        (s, g)
    };
    // Red runs from x 10 to 25, blue from 40 to 55 and green from 70 to 85; the mask art covers red alone.
    let in_a_row = [[10.0, 10.0, 15.0, 15.0], [40.0, 10.0, 15.0, 15.0], [70.0, 10.0, 15.0, 15.0]];
    let over_red = [5.0, 5.0, 25.0, 25.0];
    let (mut s, _) = masked(in_a_row, over_red, "#ffffff");
    assert_eq!(pick_theme(&mut s, all.clone()), ["rgb 255 0 0"], "white mask art over the red square");
    let (mut s, _) = masked(in_a_row, over_red, "#000000");
    assert!(pick_theme(&mut s, all.clone()).is_empty(), "black mask art hides every square");
    // Red sits in the top left corner of a 100 × 100 ellipse's box, outside the ellipse; blue and green are inside it.
    // The mask art covers red and blue, and the ellipse clips the masked group.
    let around_an_ellipse = [[0.0, 0.0, 8.0, 8.0], [40.0, 40.0, 15.0, 15.0], [70.0, 40.0, 15.0, 15.0]];
    let (mut s, g) = masked(around_an_ellipse, [-5.0, -5.0, 65.0, 65.0], "#ffffff");
    let e = NodeId(run(&mut s, "shape.ellipse", json!({"x": 0, "y": 0, "width": 100, "height": 100}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [g.0, e.0]}));
    run(&mut s, "object.clippingMask.make", json!({}));
    assert_eq!(pick_theme(&mut s, all), ["rgb 0 0 255"], "only blue shows through both");
}

/// A blend a marquee touches is read whole: a marquee over a middle step alone takes the colors of both end objects,
/// also when a clip group around the blend hides the end objects.
#[test]
fn theme_picker_reads_a_blend_whole() {
    let mut s = session();
    let circle = |s: &mut Session, x: f64, fill: &str| {
        let id = NodeId(run(s, "shape.ellipse", json!({"x": x, "y": 10, "width": 20, "height": 20}))["id"].as_u64().unwrap());
        run(s, "paint.setFill", json!({"ids": [id.0], "color": fill}));
        run(s, "paint.setStroke", json!({"ids": [id.0], "none": true}));
        id
    };
    // The end objects are centered on x 20 and 260; the 3 steps between them on x 80, 140 and 200.
    let (red, blue) = (circle(&mut s, 10.0, "#ff0000"), circle(&mut s, 250.0, "#0000ff"));
    run(&mut s, "select.set", json!({"ids": [red.0, blue.0]}));
    let blend = NodeId(run(&mut s, "object.blend.make", json!({"steps": 3}))["id"].as_u64().unwrap());
    let middle = json!({"picks": [{"rect": [135, 15, 145, 25]}]});
    let mut got = pick_theme(&mut s, middle.clone());
    got.sort();
    assert_eq!(got, ["rgb 0 0 255", "rgb 255 0 0"], "the middle step gives both end colors");
    // A clipping path over the middle step alone.
    let clip = filled(&mut s, [120.0, 5.0, 40.0, 30.0], "#00ff00");
    run(&mut s, "select.set", json!({"ids": [blend.0, clip.0]}));
    run(&mut s, "object.clippingMask.make", json!({}));
    let mut got = pick_theme(&mut s, middle);
    got.sort();
    assert_eq!(got, ["rgb 0 0 255", "rgb 255 0 0"], "the clip group around the blend leaves the end objects in");
}

/// In isolation mode a click and a marquee read only the isolated art.
#[test]
fn theme_picker_reads_only_the_isolated_art() {
    let mut s = session();
    let a = rect(&mut s, json!("#ff0000"));
    let b = rect(&mut s, json!("#0000ff"));
    run(&mut s, "select.set", json!({"ids": [a.0, b.0]}));
    let g = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    // Green on top of the blue square (x 30 to 45).
    let green = NodeId(run(&mut s, "shape.rectangle", json!({"x": 30, "y": 10, "width": 15, "height": 15}))["id"].as_u64().unwrap());
    run(&mut s, "paint.setFill", json!({"ids": [green.0], "color": "#00ff00"}));
    run(&mut s, "paint.setStroke", json!({"ids": [green.0], "none": true}));
    assert_eq!(pick_theme(&mut s, json!({"picks": [{"at": [37, 17]}]})), ["rgb 0 255 0"], "outside isolation: the top object");
    run(&mut s, "object.isolate", json!({"id": g.0}));
    let got = pick_theme(&mut s, json!({"picks": [{"at": [37, 17]}]}));
    assert_eq!(got, ["rgb 0 0 255"], "a click reaches the isolated blue square under the green one");
    let mut got = pick_theme(&mut s, json!({"picks": [{"rect": [5, 5, 60, 30]}]}));
    got.sort();
    assert_eq!(got, ["rgb 0 0 255", "rgb 255 0 0"], "a marquee leaves out the green square");
}

/// A square without a stroke at `[x, y]`, 20 points wide, in the color `[r, g, b]`.
fn square_node(d: &mut Document, [x, y]: [f64; 2], [r, g, b]: [f32; 3]) -> std::sync::Arc<Node> {
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, y, x + 20.0, y + 20.0));
    let look = vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::solid(Color::rgb(r, g, b)), vectorcraft_color::Paint::None, 0.0);
    std::sync::Arc::new(Node::path(d.alloc_id(), path, look))
}

/// A template layer that holds `art`.
fn template_layer(d: &mut Document, art: Vec<std::sync::Arc<Node>>) -> Node {
    let mut layer = Node::layer(d.alloc_id(), "Template", vectorcraft_doc::LayerColor::Preset(1));
    if let NodeKind::Layer { template, children, .. } = &mut layer.kind {
        *template = true;
        *children = art;
    }
    layer
}

/// The colors a marquee over the page takes with template layers shown and hidden, sorted.
fn theme_shown_and_hidden(s: &mut Session) -> [Vec<String>; 2] {
    [false, true].map(|hide| {
        let mut got = pick_theme(s, json!({"picks": [{"rect": [-10, -10, 390, 190]}], "hideTemplates": hide}));
        got.sort();
        got
    })
}

/// With `hideTemplates` a click takes the art under a template layer and a marquee leaves the
/// template's art out; without it, or with false, the template's art is read. Art isolated inside
/// a hidden template layer gives nothing.
#[test]
fn theme_picker_leaves_out_hidden_template_layers() {
    let mut s = session();
    let mut inside = NodeId(0);
    s.edit("test", |d, _| {
        let blue = square_node(d, [10.0, 10.0], [0.0, 0.0, 1.0]);
        let first = d.layers[0].id;
        d.insert(Some(first), usize::MAX, (*blue).clone()).unwrap();
        let red = square_node(d, [10.0, 10.0], [1.0, 0.0, 0.0]);
        let group = Node::group(d.alloc_id(), vec![red]);
        inside = group.id;
        let template = template_layer(d, vec![std::sync::Arc::new(group)]);
        d.insert(None, usize::MAX, template).unwrap();
        Ok(())
    })
    .unwrap();
    let click = json!([{"at": [20, 20]}]);
    assert_eq!(pick_theme(&mut s, json!({"picks": click})), [RED], "shown by default");
    assert_eq!(pick_theme(&mut s, json!({"picks": click, "hideTemplates": false})), [RED]);
    assert_eq!(pick_theme(&mut s, json!({"picks": click, "hideTemplates": true})), [BLUE], "the art under the template");
    assert_eq!(theme_shown_and_hidden(&mut s), [vec![BLUE, RED], vec![BLUE]], "a marquee");
    s.doc_mut().unwrap().isolation = Some(inside);
    assert_eq!(theme_shown_and_hidden(&mut s), [vec![RED], vec![]], "isolated in the template");
}

/// The template layers in a pattern's tile, a symbol's art and the art of an opacity mask are left
/// out with `hideTemplates`.
#[test]
fn theme_picker_leaves_out_hidden_template_layers_inside_other_art() {
    // A pattern tile and a symbol, each a blue square and a red one in a template layer.
    let nested = |d: &mut Document| {
        let blue = square_node(d, [0.0, 0.0], [0.0, 0.0, 1.0]);
        let red = square_node(d, [20.0, 0.0], [1.0, 0.0, 0.0]);
        vec![blue, std::sync::Arc::new(template_layer(d, vec![red]))]
    };
    let mut s = session();
    s.edit("test", |d, _| {
        let art = nested(d);
        let mut pattern = vectorcraft_doc::PatternDef::new("Tile", art);
        pattern.tile = craft_geom::Rect::new(0.0, 0.0, 40.0, 20.0);
        d.patterns.push(pattern);
        let mut filled = (*square_node(d, [50.0, 50.0], [0.0, 0.0, 0.0])).clone();
        filled.appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Tile"));
        let first = d.layers[0].id;
        d.insert(Some(first), usize::MAX, filled).unwrap();
        Ok(())
    })
    .unwrap();
    assert_eq!(theme_shown_and_hidden(&mut s), [vec![BLUE, RED], vec![BLUE]], "a pattern tile");

    let mut s = session();
    let r = rect(&mut s, json!("#0000ff"));
    run(&mut s, "select.set", json!({"ids": [r.0]}));
    run(&mut s, "symbol.new", json!({"name": "Dot"}));
    s.edit("test", |d, _| {
        let art = nested(d);
        d.symbols[0].art = std::sync::Arc::new(Node::group(d.alloc_id(), art));
        Ok(())
    })
    .unwrap();
    assert_eq!(theme_shown_and_hidden(&mut s), [vec![BLUE, RED], vec![BLUE]], "a symbol");

    // White mask art over the blue square, and more in a template layer over the red one: a group,
    // and the same group blended with another blue square.
    for blended in [false, true] {
        let mut s = session();
        s.edit("test", |d, _| {
            let blue = square_node(d, [10.0, 10.0], [0.0, 0.0, 1.0]);
            let red = square_node(d, [50.0, 10.0], [1.0, 0.0, 0.0]);
            let over_blue = square_node(d, [10.0, 10.0], [1.0, 1.0, 1.0]);
            let over_red = square_node(d, [50.0, 10.0], [1.0, 1.0, 1.0]);
            let template = std::sync::Arc::new(template_layer(d, vec![over_red]));
            let mask = Node::group(d.alloc_id(), vec![over_blue, template]);
            let mut art = Node::group(d.alloc_id(), vec![blue, red]);
            art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
            if blended {
                let children = vec![std::sync::Arc::new(art), square_node(d, [100.0, 10.0], [0.0, 0.0, 1.0])];
                art = Node::new(d.alloc_id(), NodeKind::Blend { children, spec: Box::default() });
            }
            let first = d.layers[0].id;
            d.insert(Some(first), usize::MAX, art).unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(theme_shown_and_hidden(&mut s), [vec![BLUE, RED], vec![BLUE]], "an opacity mask, blended: {blended}");
    }
}

/// The view draws a template layer that is the whole art of a symbol or of an opacity mask while it
/// hides template layers, so `hideTemplates` leaves out only the template layers inside it.
#[test]
fn theme_picker_reads_a_template_layer_that_is_the_whole_art_of_a_symbol_or_mask() {
    let click = json!({"picks": [{"at": [10, 10]}], "hideTemplates": true});
    for guides in [false, true] {
        let mut s = session();
        s.edit("test", |d, _| {
            let blue = square_node(d, [0.0, 0.0], [0.0, 0.0, 1.0]);
            let red = square_node(d, [20.0, 0.0], [1.0, 0.0, 0.0]);
            let inner = std::sync::Arc::new(template_layer(d, vec![red]));
            let art = std::sync::Arc::new(template_layer(d, vec![blue, inner]));
            d.symbols.push(vectorcraft_doc::Symbol { name: "Traced".into(), art, dynamic: false });
            d.set_symbol_nine_slice("Traced", guides.then(Default::default));
            let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Traced".into(), xf: craft_geom::Affine::IDENTITY });
            let first = d.layers[0].id;
            d.insert(Some(first), usize::MAX, instance).unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(theme_shown_and_hidden(&mut s), [vec![BLUE, RED], vec![BLUE]], "a symbol, guides: {guides}");
        assert_eq!(pick_theme(&mut s, click.clone()), [BLUE], "a click on the instance, guides: {guides}");
    }

    // White mask art over the blue square, and more in an inner template layer over the red one.
    let mut s = session();
    s.edit("test", |d, _| {
        let blue = square_node(d, [10.0, 10.0], [0.0, 0.0, 1.0]);
        let red = square_node(d, [50.0, 10.0], [1.0, 0.0, 0.0]);
        let over_blue = square_node(d, [10.0, 10.0], [1.0, 1.0, 1.0]);
        let over_red = square_node(d, [50.0, 10.0], [1.0, 1.0, 1.0]);
        let inner = std::sync::Arc::new(template_layer(d, vec![over_red]));
        let mask = template_layer(d, vec![over_blue, inner]);
        let mut art = Node::group(d.alloc_id(), vec![blue, red]);
        art.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
        let first = d.layers[0].id;
        d.insert(Some(first), usize::MAX, art).unwrap();
        Ok(())
    })
    .unwrap();
    assert_eq!(theme_shown_and_hidden(&mut s), [vec![BLUE, RED], vec![BLUE]], "an opacity mask");
}

/// A blend that joins two groups at `at`, each a square of its color over a square of `below` in a
/// template layer `down` points lower.
fn blend_with_templates(d: &mut Document, at: [[f64; 2]; 2], colors: [[f32; 3]; 2], below: [f32; 3], down: f64) -> Node {
    let children = [0, 1].map(|i| {
        let [x, y] = at[i];
        let top = square_node(d, [x, y], colors[i]);
        let held = square_node(d, [x, y + down], below);
        let template = std::sync::Arc::new(template_layer(d, vec![held]));
        std::sync::Arc::new(Node::group(d.alloc_id(), vec![top, template]))
    });
    let spec = vectorcraft_doc::BlendSpec { spacing: vectorcraft_doc::BlendSpacing::Steps(1), ..Default::default() };
    Node::new(d.alloc_id(), NodeKind::Blend { children: children.to_vec(), spec: Box::new(spec) })
}

/// The template layers that the objects of a blend hold are left out with `hideTemplates`: their
/// colors, the area they cover, and what they let show in the art of an opacity mask.
#[test]
fn theme_picker_leaves_out_hidden_template_layers_in_blends() {
    let purple = [128.0 / 255.0, 0.0, 204.0 / 255.0];
    let mut s = session();
    s.edit("test", |d, _| {
        let blend = blend_with_templates(d, [[10.0, 10.0], [200.0, 10.0]], [[0.0, 0.0, 1.0], purple], [1.0, 0.0, 0.0], 110.0);
        let first = d.layers[0].id;
        d.insert(Some(first), usize::MAX, blend).unwrap();
        Ok(())
    })
    .unwrap();
    assert_eq!(theme_shown_and_hidden(&mut s), [vec![BLUE, PURPLE, RED], vec![BLUE, PURPLE]], "a blend");
    let over_templates = json!([{"rect": [195, 125, 225, 135]}]);
    assert_eq!(pick_theme(&mut s, json!({"picks": over_templates})).len(), 3, "a marquee over a template layer alone");
    assert!(pick_theme(&mut s, json!({"picks": over_templates, "hideTemplates": true})).is_empty(), "nothing shows there");

    // An instance of a symbol with such a blend as its art, without and with 9-slice guides.
    for guides in [false, true] {
        let mut s = session();
        s.edit("test", |d, _| {
            let blend = blend_with_templates(d, [[10.0, 10.0], [200.0, 10.0]], [[0.0, 0.0, 1.0], purple], [1.0, 0.0, 0.0], 110.0);
            let art = std::sync::Arc::new(Node::group(d.alloc_id(), vec![std::sync::Arc::new(blend)]));
            d.symbols.push(vectorcraft_doc::Symbol { name: "Blend".into(), art, dynamic: false });
            d.set_symbol_nine_slice("Blend", guides.then(Default::default));
            let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Blend".into(), xf: craft_geom::Affine::IDENTITY });
            let first = d.layers[0].id;
            d.insert(Some(first), usize::MAX, instance).unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(theme_shown_and_hidden(&mut s), [vec![BLUE, PURPLE, RED], vec![BLUE, PURPLE]], "a symbol instance, guides: {guides}");
        assert_eq!(pick_theme(&mut s, json!({"picks": over_templates})).len(), 3, "over the instance's template layer, guides: {guides}");
        let hidden = pick_theme(&mut s, json!({"picks": over_templates, "hideTemplates": true}));
        assert!(hidden.is_empty(), "nothing of the instance shows there, guides: {guides}: {hidden:?}");
    }

    // White mask art over the blue square, with template layers over the red one: the blend itself,
    // and a group with a shadow that holds it.
    for shadowed in [false, true] {
        let mut s = session();
        s.edit("test", |d, _| {
            let blue = square_node(d, [10.0, 10.0], [0.0, 0.0, 1.0]);
            let red = square_node(d, [10.0, 120.0], [1.0, 0.0, 0.0]);
            let mut mask = blend_with_templates(d, [[10.0, 10.0], [14.0, 10.0]], [[1.0; 3]; 2], [1.0; 3], 110.0);
            if shadowed {
                mask = Node::group(d.alloc_id(), vec![std::sync::Arc::new(mask)]);
                let params = json!({"x": 2, "y": 2, "blur": 0});
                mask.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true });
            }
            let mut masked = Node::group(d.alloc_id(), vec![blue, red]);
            masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true)));
            let first = d.layers[0].id;
            d.insert(Some(first), usize::MAX, masked).unwrap();
            Ok(())
        })
        .unwrap();
        assert_eq!(theme_shown_and_hidden(&mut s), [vec![BLUE, RED], vec![BLUE]], "a blend in mask art, in a group with a shadow: {shadowed}");
    }
}

/// Bad parameters are refused with an error naming them.
#[test]
fn theme_picker_refuses_bad_params() {
    let mut s = session();
    rect(&mut s, json!("#ff0000"));
    let many: Vec<Value> = (0..257).map(|_| json!({"at": [0, 0]})).collect();
    for (p, msg) in [
        (json!({}), "missing `picks`"),
        (json!({"picks": {"at": [0, 0]}}), "`picks` must be an array"),
        (json!({"picks": []}), "`picks` must hold 1 to 256 picks (got 0)"),
        (json!({"picks": many}), "`picks` must hold 1 to 256 picks (got 257)"),
        (json!({"picks": [{"at": [0]}]}), "`at` must be [x, y]"),
        (json!({"picks": [{"at": ["1", 2]}]}), "`at` must be [x, y]"),
        (json!({"picks": [{"rect": [0, 0, 10]}]}), "`rect` must be [x0, y0, x1, y1]"),
        (json!({"picks": [{"at": [0, 0], "rect": [0, 0, 1, 1]}]}), "each pick is"),
        (json!({"picks": [{"point": [0, 0]}]}), "each pick is"),
        (json!({"picks": [{"at": [0, 0]}], "colors": 0}), "`colors` must be between 1 and 64 (got 0)"),
        (json!({"picks": [{"at": [0, 0]}], "colors": 65}), "`colors` must be between 1 and 64 (got 65)"),
        (json!({"picks": [{"at": [0, 0]}], "colors": 2.5}), "`colors` must be a whole number"),
        (json!({"picks": [{"at": [0, 0]}], "hideTemplates": "yes"}), "`hideTemplates` must be true or false"),
    ] {
        let e = s.execute("recolor.pickTheme", &p).unwrap_err().to_string();
        assert!(e.contains(msg), "{p}: {e}");
    }
}

const RED: &str = "rgb 255 0 0";
const PURPLE: &str = "rgb 128 0 204";
const BLUE: &str = "rgb 0 0 255";

/// Two red rectangles, a purple one and a blue one, selected.
fn prominent_art(s: &mut Session) -> [NodeId; 4] {
    let ids = [rect(s, json!("#ff0000")), rect(s, json!("#ff0000")), rect(s, json!("#8000cc")), rect(s, json!("#0000ff"))];
    select_all(s);
    ids
}

#[test]
fn weigh_gives_each_rows_share_of_the_uses() {
    let mut s = session();
    prominent_art(&mut s);
    let map = json!([{"from": [RED, PURPLE], "to": "#00ff00"}, {"from": BLUE, "to": null, "tint": 50}]);
    let r = run(&mut s, "recolor.weigh", json!({"map": map}));
    assert_eq!(r["shares"], json!([75.0, 25.0]));
    assert_eq!(
        r["map"],
        json!([{"from": [RED, PURPLE], "to": "#00ff00"}, {"from": [BLUE], "to": null, "tint": 50}]),
        "rows as given, from as a list"
    );
    // An excluded row has no share, and the others share the uses.
    let excl = json!([{"from": [RED, PURPLE], "to": null}, {"from": [BLUE], "to": null, "exclude": true}]);
    assert_eq!(run(&mut s, "recolor.weigh", json!({"map": excl}))["shares"], json!([100.0, 0.0]));
    // An excluded row before another that lists the same colour doesn't take its uses.
    let first = json!([{"from": [RED], "exclude": true}, {"from": [RED]}, {"from": [BLUE, PURPLE]}]);
    assert_eq!(run(&mut s, "recolor.weigh", json!({"map": first}))["shares"], json!([0.0, 50.0, 50.0]));
    // A current colour that no art uses counts nothing, and a use counts for the first row only.
    let twice = json!({"map": [{"from": [RED, "#123456"]}, {"from": [RED, PURPLE, BLUE]}]});
    assert_eq!(run(&mut s, "recolor.weigh", twice)["shares"], json!([50.0, 50.0]));
    // As recolor.apply matches them: an exact colour before a hex one, a row with a new colour first.
    let exact = json!({"map": [{"from": ["#ff0000", PURPLE], "to": "#00ff00"}, {"from": [RED, BLUE], "to": "#ffff00"}]});
    assert_eq!(run(&mut s, "recolor.weigh", exact)["shares"], json!([25.0, 75.0]));
    let recolored = json!({"map": [{"from": [RED, PURPLE]}, {"from": [RED, BLUE], "to": "#ffff00"}]});
    assert_eq!(run(&mut s, "recolor.weigh", recolored)["shares"], json!([25.0, 75.0]));
}

#[test]
fn weigh_moves_colors_to_the_rows_weights_and_changes_nothing() {
    let mut s = session();
    let [_, _, purple, blue] = prominent_art(&mut s);
    let map = json!([{"from": [RED, PURPLE], "to": "#00ff00"}, {"from": [BLUE], "to": "#ffff00"}]);
    let r = run(&mut s, "recolor.weigh", json!({"map": map, "weights": [1, 1]}));
    assert_eq!(r["map"], json!([{"from": [RED], "to": "#00ff00"}, {"from": [BLUE, PURPLE], "to": "#ffff00"}]));
    assert_eq!(r["shares"], json!([50.0, 50.0]));
    assert_eq!(fill(&s, purple).to_hex(), "#8000cc", "a query leaves the art alone");
    // Recoloring with the weighed rows gives the moved colour its new row's colour.
    select_all(&mut s);
    run(&mut s, "recolor.apply", json!({"map": r["map"]}));
    assert_eq!(fill(&s, purple).to_hex(), "#ffff00");
    assert_eq!(fill(&s, blue).to_hex(), "#ffff00");
    // A row's first colour stays, however small its weight.
    let mut s = session();
    prominent_art(&mut s);
    let r = run(&mut s, "recolor.weigh", json!({"map": map, "weights": [0, 1]}));
    assert_eq!(r["map"][0]["from"], json!([RED]));
    assert_eq!(r["shares"], json!([50.0, 50.0]));
    // Excluded rows keep their colours and take none; their weights are ignored.
    let three =
        json!([{"from": [RED, PURPLE], "to": "#000000"}, {"from": [BLUE], "to": "#000000", "exclude": true}, {"from": ["#00ff00"], "to": "#000000"}]);
    let r = run(&mut s, "recolor.weigh", json!({"map": three, "weights": [1, 50, 1]}));
    assert_eq!(r["map"][1]["from"], json!([BLUE]));
    assert_eq!(r["map"][2]["from"], json!(["#00ff00", PURPLE]));
    // A row without a new colour recolors nothing, so it neither gives nor takes colours.
    let keep = json!([{"from": [RED, PURPLE], "to": "#000000"}, {"from": [BLUE]}, {"from": ["#00ff00"], "to": "#000000"}]);
    let r = run(&mut s, "recolor.weigh", json!({"map": keep, "weights": [0, 1, 1]}));
    assert_eq!(r["map"][1]["from"], json!([BLUE]));
    assert_eq!(r["map"][2]["from"], json!(["#00ff00", PURPLE]));
}

/// A colour that two rows list moves only where recolor.apply recolors it with the row it moved
/// to, so the shares describe the recolor.
#[test]
fn weigh_keeps_a_moved_color_from_rows_that_also_list_it() {
    const GREEN: &str = "rgb 0 255 0";
    let mut s = session();
    let [_, _, purple, _] = prominent_art(&mut s);
    rect(&mut s, json!("#00ff00"));
    select_all(&mut s);
    // The purple moves from the first row to the third; the second row's entry for it goes.
    let map = json!([{"from": [RED, PURPLE], "to": "#000000"}, {"from": [BLUE, PURPLE], "to": "#ffffff"}, {"from": [GREEN], "to": "#ffff00"}]);
    let r = run(&mut s, "recolor.weigh", json!({"map": map, "weights": [2, 1, 2]}));
    assert_eq!(r["map"][0]["from"], json!([RED]));
    assert_eq!(r["map"][1]["from"], json!([BLUE]));
    assert_eq!(r["map"][2]["from"], json!([GREEN, PURPLE]));
    assert_eq!(r["shares"], json!([40.0, 20.0, 40.0]));
    run(&mut s, "recolor.apply", json!({"map": r["map"], "method": "exact"}));
    assert_eq!(fill(&s, purple).to_hex(), "#ffff00", "the purple takes the row it moved to");
    // A colour that another row lists first stays: that row would take it back.
    let mut s = session();
    let [_, _, purple, _] = prominent_art(&mut s);
    rect(&mut s, json!("#00ff00"));
    select_all(&mut s);
    let map = json!([{"from": [RED, PURPLE], "to": "#000000"}, {"from": [PURPLE, BLUE], "to": "#ffffff"}, {"from": [GREEN], "to": "#ffff00"}]);
    let r = run(&mut s, "recolor.weigh", json!({"map": map, "weights": [2, 1, 2]}));
    assert_eq!(r["map"][0]["from"], json!([RED, PURPLE]));
    assert_eq!(r["map"][1]["from"], json!([PURPLE, BLUE]));
    assert_eq!(r["shares"], json!([60.0, 20.0, 20.0]));
    run(&mut s, "recolor.apply", json!({"map": r["map"], "method": "exact"}));
    assert_eq!(fill(&s, purple).to_hex(), "#000000", "the purple keeps the first row's colour");
}

#[test]
fn weigh_moves_the_tints_of_a_global_swatch_together() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Brand", "color": {"c": 0, "m": 80, "y": 90, "k": 0}, "global": true}));
    rect(&mut s, json!("#ff0000"));
    let full = rect(&mut s, json!("#00ff00"));
    let tint = rect(&mut s, json!("#00ff00"));
    rect(&mut s, json!("#0000ff"));
    run(&mut s, "paint.setFill", json!({"ids": [full.0], "swatch": "Brand"}));
    run(&mut s, "paint.setFill", json!({"ids": [tint.0], "swatch": "Brand", "tint": 50}));
    select_all(&mut s);
    let brand: Vec<Value> = run(&mut s, "recolor.colors", json!({}))["colors"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c["swatch"] == "Brand")
        .map(|c| c["key"].clone())
        .collect();
    assert_eq!(brand.len(), 2);
    let map = json!([{"from": [RED, brand[0], brand[1]], "to": "#000000"}, {"from": [BLUE], "to": "#ffffff"}]);
    // Even weights would take one tint alone, which would split the swatch: nothing moves.
    let r = run(&mut s, "recolor.weigh", json!({"map": map, "weights": [1, 1]}));
    assert_eq!(r["map"][1]["from"], json!([BLUE]));
    // The swatch's two colours move to the blue row as one.
    let r = run(&mut s, "recolor.weigh", json!({"map": map, "weights": [1, 3]}));
    assert_eq!(r["map"][1]["from"], json!([BLUE, brand[0], brand[1]]));
    assert_eq!(r["shares"], json!([25.0, 75.0]));
    // Colours that stay keep their order, a swatch's colours with another between them included.
    let split = json!([{"from": [brand[0], RED, brand[1]], "to": "#000000"}, {"from": [BLUE], "to": "#ffffff"}]);
    let r = run(&mut s, "recolor.weigh", json!({"map": split, "weights": [3, 1]}));
    assert_eq!(r["map"][0]["from"], json!([brand[0], RED, brand[1]]));
}

#[test]
fn weigh_refuses_bad_weights() {
    let mut s = session();
    prominent_art(&mut s);
    let map = json!([{"from": [RED]}, {"from": [BLUE], "exclude": true}]);
    for (p, msg) in [
        (json!({"map": map, "weights": [1]}), "`weights` must be a list of 2 numbers, one per row"),
        (json!({"map": map, "weights": "1, 1"}), "`weights` must be a list of 2 numbers"),
        (json!({"map": map, "weights": [1, -1]}), "each weight must be a number of 0 or more (got -1)"),
        (json!({"map": map, "weights": [1, "2"]}), "each weight must be a number of 0 or more"),
        (json!({"map": map, "weights": [0, 5]}), "at least one row that isn't excluded needs a weight above 0"),
        (json!({"weights": [1, 1]}), "missing `map`"),
        (json!({"map": [{"to": "#ff0000"}]}), "each row needs `from`"),
    ] {
        let e = s.execute("recolor.weigh", &p).unwrap_err().to_string();
        assert!(e.contains(msg), "{p}: {e}");
    }
}

/// Sampling uses mask effects for clicks and marquees, including the copied overlap.
#[test]
fn review_theme_picker_reads_copied_overlap() {
    let mut s = session();
    let blue = filled(&mut s, [75.0, 45.0, 10.0, 10.0], "#0000ff");
    let red = filled(&mut s, [63.0, 45.0, 4.0, 10.0], "#ff0000");
    let a = filled(&mut s, [10.0, 40.0, 50.0, 20.0], "#000000");
    let b = filled(&mut s, [40.0, 40.0, 50.0, 20.0], "#000000");
    run(&mut s, "select.set", json!({"ids": [a.0,b.0]}));
    let mask = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [blue.0,red.0,mask.0]}));
    run(&mut s, "object.clippingMask.make", json!({}));
    run(&mut s, "effect.apply", json!({"effect": "distort.transform","params": {"moveH": 30,"copies": 1},"ids": [mask.0],"item": null}));
    for pick in [json!({"at": [80,50]}), json!({"rect": [70,40,90,60]})] {
        assert_eq!(pick_theme(&mut s, json!({"picks": [pick]})), ["rgb 0 0 255"]);
    }
    assert!(pick_theme(&mut s, json!({"picks": [{"rect": [62,40,68,60]}]})).is_empty(), "the gap stays hidden");
}

/// A text counter contributes no color, while a glyph stroke does.
#[test]
fn review_theme_picker_uses_group_mask_glyphs() {
    let mut s = session();
    let text = NodeId(run(&mut s, "text.create", json!({"x": 5,"y": 80,"text": "O","size": 90}))["id"].as_u64().unwrap());
    let outline = vectorcraft_render::effects::clip_outline(s.doc().unwrap().doc.node(text).unwrap()).unwrap();
    let bounds = s.doc().unwrap().doc.node(text).unwrap().geometric_bounds().unwrap();
    let mid = bounds.center();
    assert!(!craft_geom::hit::fill_contains(&outline.0, outline.1, mid));
    let ring =
        (0..100).map(|x| craft_geom::Point::new(f64::from(x), mid.y)).find(|p| craft_geom::hit::fill_contains(&outline.0, outline.1, *p)).unwrap();
    let red = filled(&mut s, [mid.x - 0.1, mid.y - 0.1, 0.2, 0.2], "#ff0000");
    let blue = filled(&mut s, [ring.x - 0.1, ring.y - 0.1, 0.2, 0.2], "#0000ff");
    let rect = filled(&mut s, [0.0, 0.0, 100.0, 100.0], "#000000");
    run(&mut s, "select.set", json!({"ids": [text.0,rect.0]}));
    let mask = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
    run(&mut s, "select.set", json!({"ids": [red.0,blue.0,mask.0]}));
    run(&mut s, "object.clippingMask.make", json!({}));
    assert_eq!(pick_theme(&mut s, json!({"picks": [{"rect": [0,0,100,100]}]})), ["rgb 0 0 255"]);
    s.edit("empty mask", |d, _| {
        d.node_mut(mask).unwrap().children_mut().unwrap().clear();
        Ok(())
    })
    .unwrap();
    assert!(pick_theme(&mut s, json!({"picks": [{"rect": [0,0,100,100]}]})).is_empty(), "an empty mask supplies no colors");
}

/// Opacity mask clip groups use overlap for marked groups and union for legacy groups.
#[test]
fn review_theme_picker_opacity_mask_keeps_overlap() {
    for legacy in [false, true] {
        let mut s = session();
        let red = filled(&mut s, [1.0, 1.0, 1.0, 1.0], "#ff0000");
        let blue = filled(&mut s, [6.0, 6.0, 1.0, 1.0], "#0000ff");
        let white = filled(&mut s, [0.0, 0.0, 20.0, 20.0], "#ffffff");
        let a = filled(&mut s, [0.0, 0.0, 10.0, 10.0], "#ffffff");
        let b = filled(&mut s, [5.0, 5.0, 10.0, 10.0], "#ffffff");
        run(&mut s, "select.set", json!({"ids": [a.0,b.0]}));
        let mask = NodeId(run(&mut s, "object.group", json!({}))["id"].as_u64().unwrap());
        run(&mut s, "select.set", json!({"ids": [white.0,mask.0]}));
        let clip = NodeId(run(&mut s, "object.clippingMask.make", json!({}))["id"].as_u64().unwrap());
        if legacy {
            s.edit("legacy mask", |d, _| {
                d.node_mut(mask).unwrap().extras_mut().clip_intersect = false;
                Ok(())
            })
            .unwrap();
        }
        run(&mut s, "select.set", json!({"ids": [red.0,blue.0,clip.0]}));
        run(&mut s, "transparency.makeOpacityMask", json!({"clip": true}));
        let got = pick_theme(&mut s, json!({"picks": [{"rect": [-1,-1,21,21]}]}));
        assert!(got.contains(&"rgb 0 0 255".into()));
        assert_eq!(got.contains(&"rgb 255 0 0".into()), legacy);
    }
}
