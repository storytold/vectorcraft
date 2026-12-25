//! The script object model's page item members that read and set one setting of the object, and
//! `Document.getPageItemFromUuid`.

use serde_json::{Value, json};
use vectorcraft_doc::{Knockout, Node, SeriesPaint, TextWrap};

use crate::*;

fn run(s: &mut Session, source: &str) -> Result<Value> {
    s.execute("script.run", &json!({"source": source, "name": "t.js"}))
}

/// What the run logged.
fn log(s: &mut Session, source: &str) -> Vec<Value> {
    let r = run(s, source).unwrap_or_else(|e| panic!("{source}: {e}"));
    r["log"].as_array().cloned().unwrap_or_default()
}

/// The message of the run's failure.
fn failure(s: &mut Session, source: &str) -> String {
    run(s, source).map(|r| panic!("{source} ran: {r}")).unwrap_err().to_string()
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn rect(s: &mut Session, x: f64, y: f64, w: f64, h: f64) -> NodeId {
    id_of(&s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap())
}

/// A 400 × 300 pt document with two rectangles: `pageItems[1]` and `pageItems[0]`.
fn doc() -> (Session, NodeId, NodeId) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let a = rect(&mut s, 10.0, 20.0, 30.0, 40.0);
    let b = rect(&mut s, 100.0, 100.0, 50.0, 50.0);
    (s, a, b)
}

fn node(s: &Session, id: NodeId) -> &Node {
    s.active().unwrap().doc.node(id).unwrap()
}

fn undo_steps(s: &Session) -> usize {
    s.active().unwrap().history.undo.len()
}

fn isolation(s: &Session) -> Option<NodeId> {
    s.active().unwrap().isolation
}

/// The document's first layer hidden, then locked, each with the parameters that put it back.
fn closed_layer(s: &Session) -> [(Value, Value); 2] {
    let layer = s.active().unwrap().doc.layers[0].id.0;
    [
        (json!({"ids": [layer], "visible": false}), json!({"ids": [layer], "visible": true})),
        (json!({"ids": [layer], "locked": true}), json!({"ids": [layer], "locked": false})),
    ]
}

#[test]
fn artwork_knockout_is_the_knockout_group_state() {
    let (mut s, a, b) = doc();
    assert_eq!(log(&mut s, "vc.log(app.activeDocument.pageItems[1].artworkKnockout);"), vec![json!("KnockoutState.INHERITED")]);
    for (name, state) in [("ENABLED", Knockout::On), ("DISABLED", Knockout::Off), ("INHERITED", Knockout::Neutral)] {
        let steps = undo_steps(&s);
        let source = format!("var i = app.activeDocument.pageItems[1]; i.artworkKnockout = KnockoutState.{name}; vc.log(i.artworkKnockout);");
        assert_eq!(log(&mut s, &source), vec![json!(format!("KnockoutState.{name}"))]);
        assert_eq!((node(&s, a).knockout, node(&s, b).knockout), (state, Knockout::Neutral), "{name}");
        assert_eq!(undo_steps(&s), steps + 1, "{name}");
        log(&mut s, &source);
        assert_eq!(undo_steps(&s), steps + 1, "{name}: the state the object has adds no step");
    }
    for value in ["KnockoutState.Unknown", "'ENABLED'", "true", "undefined"] {
        let e = failure(&mut s, &format!("app.activeDocument.pageItems[1].artworkKnockout = {value};"));
        assert!(e.contains("artworkKnockout needs KnockoutState.ENABLED, DISABLED or INHERITED"), "{value}: {e}");
    }
}

/// The graph keeps the Knockout Group state of a series group, so assigning the state the group has
/// is a change when the graph keeps another one.
#[test]
fn artwork_knockout_of_a_series_group_replaces_the_state_the_graph_keeps() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let csv = ",2024,2025\nQ1,3,2\nQ2,5,4";
    let graph = id_of(&s.execute("graph.create", &json!({"type": "column", "x": 100, "y": 100, "width": 300, "height": 200, "csv": csv})).unwrap());
    let group = node(&s, graph).children().unwrap().iter().find(|c| c.extras().series_index == Some(0)).unwrap().id;
    let st = s.doc_mut().unwrap();
    std::sync::Arc::make_mut(&mut st.doc).node_mut(group).unwrap().knockout = Knockout::On;
    let steps = undo_steps(&s);
    let source =
        format!("var g = app.activeDocument.getPageItemFromUuid('{}'); vc.log(g.artworkKnockout); g.artworkKnockout = g.artworkKnockout;", group.0);
    assert_eq!(log(&mut s, &source), vec![json!("KnockoutState.ENABLED")]);
    assert_eq!(undo_steps(&s), steps + 1, "the graph takes the state");
    assert_eq!(log(&mut s, &source), vec![json!("KnockoutState.ENABLED")]);
    assert_eq!(undo_steps(&s), steps + 1, "the graph keeps the state already");
}

/// A file's graph can keep an opacity above 100% for a series group, which reads as 100%. Assigning
/// the Knockout Group state the group has replaces what the graph keeps, so it is refused in a hidden
/// or locked layer and adds one undo step elsewhere.
#[test]
fn artwork_knockout_of_a_series_group_replaces_an_opacity_the_graph_keeps() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 800})).unwrap();
    let csv = ",2024,2025\nQ1,3,2\nQ2,5,4";
    let graph = id_of(&s.execute("graph.create", &json!({"type": "column", "x": 100, "y": 100, "width": 300, "height": 200, "csv": csv})).unwrap());
    let group = node(&s, graph).children().unwrap().iter().find(|c| c.extras().series_index == Some(0)).unwrap().id;
    let st = s.doc_mut().unwrap();
    let spec = std::sync::Arc::make_mut(&mut st.doc).node_mut(graph).unwrap().extras_if_any().unwrap().graph.as_deref_mut().unwrap();
    spec.series_paints = vec![SeriesPaint { group_opacity: Some(2.0), ..SeriesPaint::default() }];
    let kept = |s: &Session| node(s, graph).extras().graph.as_deref().unwrap().series_paints[0].group_opacity;
    let item = format!("var g = app.activeDocument.getPageItemFromUuid('{}');", group.0);
    let source = format!("{item} g.artworkKnockout = g.artworkKnockout; vc.log([g.artworkKnockout, g.opacity]);");
    for (on, off) in closed_layer(&s) {
        s.execute("object.setProps", &on).unwrap();
        let steps = undo_steps(&s);
        let e = failure(&mut s, &source);
        assert!(e.contains("Cannot edit"), "{on}: {e}");
        assert_eq!((kept(&s), undo_steps(&s)), (Some(2.0), steps), "{on}");
        s.execute("object.setProps", &off).unwrap();
    }
    let steps = undo_steps(&s);
    for run in ["the graph takes the opacity the group has", "the graph keeps that opacity already"] {
        assert_eq!(log(&mut s, &source), vec![json!(["KnockoutState.INHERITED", 100])], "{run}");
        assert_eq!((kept(&s), undo_steps(&s)), (None, steps + 1), "{run}");
    }
}

#[test]
fn is_isolated_enters_and_leaves_isolation_mode() {
    let (mut s, a, b) = doc();
    let steps = undo_steps(&s);
    let out = log(
        &mut s,
        "var p = app.activeDocument.pageItems; vc.log([p[1].isIsolated, p[0].isIsolated]);\
         p[1].isIsolated = true; vc.log([p[1].isIsolated, p[0].isIsolated]);",
    );
    assert_eq!(out, vec![json!([false, false]), json!([true, false])]);
    assert_eq!(isolation(&s), Some(a));
    // `false` on an object that is not the isolated one leaves isolation mode as it is.
    log(&mut s, "app.activeDocument.pageItems[0].isIsolated = false;");
    assert_eq!(isolation(&s), Some(a));
    log(&mut s, "app.activeDocument.pageItems[0].isIsolated = true;");
    assert_eq!(isolation(&s), Some(b));
    assert_eq!(log(&mut s, "var i = app.activeDocument.pageItems[0]; i.isIsolated = false; vc.log(i.isIsolated);"), vec![json!(false)]);
    assert_eq!(isolation(&s), None);
    assert_eq!(undo_steps(&s), steps, "isolation mode is not an edit");
    for value in ["1", "'true'", "null", "undefined"] {
        let e = failure(&mut s, &format!("app.activeDocument.pageItems[0].isIsolated = {value};"));
        assert!(e.contains("isIsolated must be true or false"), "{value}: {e}");
    }
    // Type and hidden objects are not isolated.
    s.execute("text.create", &json!({"x": 10, "y": 250, "text": "hi"})).unwrap();
    assert!(failure(&mut s, "app.activeDocument.pageItems[0].isIsolated = true;").contains("type objects can't be isolated"));
    s.execute("object.setProps", &json!({"id": a.0, "visible": false})).unwrap();
    assert!(failure(&mut s, "app.activeDocument.pageItems[2].isIsolated = true;").contains("hidden or locked"));
    assert_eq!(isolation(&s), None);
}

/// `isIsolated = false` on an object isolated inside pattern editing goes back to the editing layer,
/// and the editing goes on.
#[test]
fn leaving_isolation_keeps_a_pattern_being_edited() {
    let (mut s, a, _) = doc();
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("object.pattern.make", &json!({"name": "P"})).unwrap();
    let layer = s.active().unwrap().doc.pattern_edit.as_ref().unwrap().layer;
    let (art, item) = first_item_in(&s, layer);
    log(&mut s, &format!("{item} i.isIsolated = true;"));
    assert_eq!(isolation(&s), Some(art));
    let steps = undo_steps(&s);
    assert_eq!(log(&mut s, &format!("{item} i.isIsolated = false; vc.log(i.isIsolated);")), vec![json!(false)]);
    assert_eq!((isolation(&s), undo_steps(&s)), (Some(layer), steps));
    assert_eq!(s.active().unwrap().doc.pattern_edit.as_ref().map(|e| e.layer), Some(layer));
}

/// Isolation mode is not entered while an opacity mask is edited: `isIsolated = true` throws, `false`
/// changes nothing, and the editing goes on.
#[test]
fn is_isolated_is_refused_while_an_opacity_mask_is_edited() {
    let (mut s, a, b) = doc();
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    s.execute("transparency.editOpacityMask", &json!({})).unwrap();
    let layer = s.active().unwrap().doc.mask_edit.unwrap().layer;
    let (_, item) = first_item_in(&s, layer);
    let steps = undo_steps(&s);
    let e = failure(&mut s, &format!("{item} i.isIsolated = true;"));
    assert!(e.contains("stop editing the opacity mask first"), "{e}");
    assert_eq!(log(&mut s, &format!("{item} i.isIsolated = false; vc.log(i.isIsolated);")), vec![json!(false)]);
    assert_eq!((isolation(&s), undo_steps(&s)), (Some(layer), steps));
    assert_eq!(s.active().unwrap().doc.mask_edit.map(|e| e.layer), Some(layer));
}

/// The first object of the editing layer `layer`, and the script that holds it as `i`.
fn first_item_in(s: &Session, layer: NodeId) -> (NodeId, String) {
    let art = node(s, layer).children().unwrap()[0].id;
    (art, format!("var i = app.activeDocument.getPageItemFromUuid('{}');", art.0))
}

/// A file can hold an offset outside the range and a URL that the commands do not take. The object
/// takes them back as it holds them.
#[test]
fn a_value_only_a_file_can_hold_is_taken_back() {
    let (mut s, a, _) = doc();
    let long = format!(" {} ", "u".repeat(5000));
    let st = s.doc_mut().unwrap();
    let mut extras = std::sync::Arc::make_mut(&mut st.doc).node_mut(a).unwrap().extras_mut();
    extras.wrap = Some(TextWrap { offset: 1500.0, invert: false });
    extras.attrs.get_or_insert_with(Default::default).url.clone_from(&long);
    drop(extras);
    let (steps, before) = (undo_steps(&s), node(&s, a).clone());
    log(&mut s, "var i = app.activeDocument.pageItems[1]; i.wrapOffset = i.wrapOffset; i.uRL = i.uRL;");
    assert_eq!(node(&s, a), &before);
    assert_eq!(undo_steps(&s), steps);
    assert!(failure(&mut s, "app.activeDocument.pageItems[1].wrapOffset = 1501;").contains("wrapOffset must be from -1000 to 1000"));
    // Another option keeps the offset the object holds.
    log(&mut s, "app.activeDocument.pageItems[1].wrapInside = true;");
    assert_eq!(node(&s, a).extras().wrap, Some(TextWrap { offset: 1500.0, invert: true }));
}

/// Isolation mode is on for the source group of a Shaper Group, and the Shaper Group reads as the
/// isolated object.
#[test]
fn a_shaper_group_reads_as_isolated_while_its_source_group_is() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    rect(&mut s, 20.0, 20.0, 100.0, 100.0);
    rect(&mut s, 70.0, 20.0, 100.0, 100.0);
    let group = id_of(&s.execute("shaper.scribble", &json!({"points": [[45, 40], [95, 55], [50, 70], [145, 85]]})).unwrap());
    let source = node(&s, group).children().unwrap()[0].id;
    let item = format!("var i = app.activeDocument.getPageItemFromUuid('{}');", group.0);
    assert_eq!(log(&mut s, &format!("{item} i.isIsolated = true; vc.log(i.isIsolated);")), vec![json!(true)]);
    assert_eq!(isolation(&s), Some(source));
    assert_eq!(log(&mut s, &format!("{item} i.isIsolated = false; vc.log(i.isIsolated);")), vec![json!(false)]);
    assert_eq!(isolation(&s), None);
}

#[test]
fn pixel_aligned_is_align_to_pixel_grid() {
    let (mut s, _, _) = doc();
    let c = rect(&mut s, 200.4, 20.0, 30.0, 40.0);
    let steps = undo_steps(&s);
    let set = "var i = app.activeDocument.pageItems[0]; vc.log(i.pixelAligned); i.pixelAligned = true; vc.log(i.pixelAligned);";
    assert_eq!(log(&mut s, set), vec![json!(false), json!(true)]);
    assert!(node(&s, c).extras().pixel_aligned);
    let left = node(&s, c).geometric_bounds().unwrap().x0;
    assert!((left - 200.4).abs() > 1e-6, "the object snapped: {left}");
    assert_eq!(undo_steps(&s), steps + 1);
    assert_eq!(log(&mut s, set), vec![json!(true), json!(true)]);
    assert_eq!(undo_steps(&s), steps + 1, "the value the object has adds no step");
    log(&mut s, "app.activeDocument.pageItems[0].pixelAligned = false;");
    assert!(!node(&s, c).extras().pixel_aligned);
    assert!(failure(&mut s, "app.activeDocument.pageItems[0].pixelAligned = 1;").contains("pixelAligned must be true or false"));
    // An object that Align to Pixel Grid does not take reads false, and `false` changes nothing.
    s.execute("text.create", &json!({"x": 10, "y": 250, "text": "hi"})).unwrap();
    let steps = undo_steps(&s);
    assert_eq!(log(&mut s, "var t = app.activeDocument.pageItems[0]; t.pixelAligned = false; vc.log(t.pixelAligned);"), vec![json!(false)]);
    assert!(failure(&mut s, "app.activeDocument.pageItems[0].pixelAligned = true;").contains("only paths and compound paths"));
    assert_eq!(undo_steps(&s), steps);
}

/// A path made into a guide keeps Align to Pixel Grid as it was, and a guide takes no other value.
#[test]
fn a_guide_keeps_its_pixel_alignment() {
    for on in [true, false] {
        let (mut s, _, b) = doc();
        log(&mut s, &format!("var i = app.activeDocument.pathItems[0]; i.pixelAligned = {on}; i.guides = true;"));
        let steps = undo_steps(&s);
        let same = "var i = app.activeDocument.pathItems[0]; vc.log([i.guides, i.pixelAligned]); i.pixelAligned = i.pixelAligned;";
        assert_eq!(log(&mut s, same), vec![json!([true, on])]);
        let e = failure(&mut s, &format!("app.activeDocument.pathItems[0].pixelAligned = {};", !on));
        assert!(e.contains("only paths and compound paths"), "{on}: {e}");
        assert_eq!((node(&s, b).extras().pixel_aligned, undo_steps(&s)), (on, steps), "{on}");
        // A path again, it takes the value the guide refused.
        let released = format!("var i = app.activeDocument.pathItems[0]; i.guides = false; i.pixelAligned = {}; vc.log(i.pixelAligned);", !on);
        assert_eq!(log(&mut s, &released), vec![json!(!on)]);
    }
}

#[test]
fn a_path_in_a_compound_path_reads_the_compound_paths_pixel_alignment() {
    let (mut s, a, b) = doc();
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    let out = log(
        &mut s,
        "var c = app.activeDocument.compoundPathItems[0], p = c.pathItems[0]; vc.log([c.pixelAligned, p.pixelAligned]);\
         c.pixelAligned = true; vc.log([c.pixelAligned, p.pixelAligned]); p.pixelAligned = true;",
    );
    assert_eq!(out, vec![json!([false, false]), json!([true, true])]);
    let e = failure(&mut s, "app.activeDocument.compoundPathItems[0].pathItems[0].pixelAligned = false;");
    assert!(e.contains("takes the compound path's pixelAligned"), "{e}");
    assert_eq!(log(&mut s, "vc.log(app.activeDocument.compoundPathItems[0].pixelAligned);"), vec![json!(true)]);
}

#[test]
fn url_is_the_attributes_url() {
    let (mut s, a, _) = doc();
    let url = |s: &Session| node(s, a).extras().attrs.as_deref().map(|a| a.url.clone()).unwrap_or_default();
    let steps = undo_steps(&s);
    let out = log(&mut s, "var i = app.activeDocument.pageItems[1]; vc.log(i.uRL); i.uRL = ' https://example.com/a '; vc.log(i.uRL);");
    assert_eq!(out, vec![json!(""), json!("https://example.com/a")]);
    assert_eq!(url(&s), "https://example.com/a");
    assert_eq!(undo_steps(&s), steps + 1);
    log(&mut s, "app.activeDocument.pageItems[1].uRL = 'https://example.com/a';");
    assert_eq!(undo_steps(&s), steps + 1, "the same URL adds no step");
    // The URL still changes in a hidden or locked layer, as the note does.
    for (k, (on, off)) in closed_layer(&s).into_iter().enumerate() {
        s.execute("object.setProps", &on).unwrap();
        log(&mut s, &format!("app.activeDocument.pageItems[1].uRL = 'https://example.com/{k}';"));
        assert_eq!(url(&s), format!("https://example.com/{k}"), "{on}");
        s.execute("object.setProps", &off).unwrap();
    }
    log(&mut s, "app.activeDocument.pageItems[1].uRL = '';");
    assert_eq!(url(&s), "");
    assert!(failure(&mut s, "app.activeDocument.pageItems[1].uRL = null;").contains("uRL must be a string"));
    assert!(failure(&mut s, "app.activeDocument.pageItems[1].uRL = new Array(5000).join('u');").contains("too long"));
}

#[test]
fn a_uuid_names_one_page_item_of_the_document() {
    let (mut s, a, b) = doc();
    let out = log(
        &mut s,
        "var d = app.activeDocument, p = d.pageItems; p[1].name = 'first'; p[0].name = 'second';\
         vc.log([typeof p[1].uuid, p[1].uuid, p[0].uuid]);\
         vc.log([d.getPageItemFromUuid(p[1].uuid).name, d.getPageItemFromUuid(p[0].uuid).name]);\
         vc.log(d.getPageItemFromUuid(p[1].uuid) === p[1]);",
    );
    assert_eq!(out, vec![json!(["string", a.0.to_string(), b.0.to_string()]), json!(["first", "second"]), json!(true)]);
    // A layer is not a page item, and only the text `uuid` gives names one.
    let layer = s.active().unwrap().doc.layers[0].id.0;
    let deleted = b.0;
    log(&mut s, "app.activeDocument.pageItems[0].remove();");
    for uuid in
        [format!("'{layer}'"), format!("'{deleted}'"), format!("'0{}'", a.0), format!("' {}'", a.0), format!("'+{}'", a.0), "''".into(), "'x'".into()]
    {
        let e = failure(&mut s, &format!("app.activeDocument.getPageItemFromUuid({uuid});"));
        assert!(e.contains("Not found"), "{uuid}: {e}");
    }
    for value in ["5", "undefined", "null"] {
        assert!(failure(&mut s, &format!("app.activeDocument.getPageItemFromUuid({value});")).contains("uuid must be a string"), "{value}");
    }
    // `uuid` is read-only.
    assert_eq!(log(&mut s, "var i = app.activeDocument.pageItems[0]; i.uuid = 'x'; vc.log(i.uuid);"), vec![json!(a.0.to_string())]);
}

#[test]
fn wrapped_makes_and_releases_a_wrap_object() {
    let (mut s, a, _) = doc();
    let wrap = |s: &Session| node(s, a).extras().wrap;
    let steps = undo_steps(&s);
    let out = log(
        &mut s,
        "var i = app.activeDocument.pageItems[1]; vc.log([i.wrapped, i.wrapOffset, i.wrapInside]);\
         i.wrapped = true; vc.log([i.wrapped, i.wrapOffset, i.wrapInside]);",
    );
    assert_eq!(out, vec![json!([false, 6, false]), json!([true, 6, false])]);
    assert_eq!(wrap(&s), Some(TextWrap { offset: 6.0, invert: false }));
    assert_eq!(undo_steps(&s), steps + 1);
    // Each option keeps the other one, and `wrapped = true` keeps both.
    log(&mut s, "var i = app.activeDocument.pageItems[1]; i.wrapOffset = -12.5; i.wrapInside = true; i.wrapped = true;");
    assert_eq!(wrap(&s), Some(TextWrap { offset: -12.5, invert: true }));
    let steps = undo_steps(&s);
    log(&mut s, "var i = app.activeDocument.pageItems[1]; i.wrapped = true; i.wrapOffset = -12.5; i.wrapInside = true;");
    assert_eq!(undo_steps(&s), steps, "the values the object has add no step");
    log(&mut s, "app.activeDocument.pageItems[1].wrapped = false;");
    assert_eq!(wrap(&s), None);
    assert_eq!(undo_steps(&s), steps + 1);
}

/// Text Wrap Options can be set before the text is wrapped, so another value makes the object a wrap
/// object; the value an unwrapped object reads leaves it unwrapped.
#[test]
fn a_wrap_option_makes_an_object_a_wrap_object_only_when_it_changes() {
    let (mut s, a, b) = doc();
    let steps = undo_steps(&s);
    log(&mut s, "var i = app.activeDocument.pageItems[1]; i.wrapOffset = i.wrapOffset; i.wrapInside = i.wrapInside; i.wrapped = false;");
    assert_eq!((node(&s, a).extras().wrap, undo_steps(&s)), (None, steps));
    log(&mut s, "var p = app.activeDocument.pageItems; p[1].wrapOffset = 10; p[0].wrapInside = true;");
    assert_eq!(node(&s, a).extras().wrap, Some(TextWrap { offset: 10.0, invert: false }));
    assert_eq!(node(&s, b).extras().wrap, Some(TextWrap { offset: 6.0, invert: true }));
    for value in ["1000.5", "-1001"] {
        let e = failure(&mut s, &format!("app.activeDocument.pageItems[1].wrapOffset = {value};"));
        assert!(e.contains("wrapOffset must be from -1000 to 1000"), "{value}: {e}");
    }
    for (member, value, part) in [
        ("wrapOffset", "'5'", "wrapOffset must be a finite number"),
        ("wrapOffset", "NaN", "is not a finite number"),
        ("wrapInside", "0", "wrapInside must be true or false"),
        ("wrapped", "undefined", "wrapped must be true or false"),
    ] {
        let e = failure(&mut s, &format!("app.activeDocument.pageItems[1].{member} = {value};"));
        assert!(e.contains(part), "{member} = {value}: {e}");
    }
    assert_eq!(node(&s, a).extras().wrap, Some(TextWrap { offset: 10.0, invert: false }));
}

/// Inside a hidden or locked layer, a new value is refused with nothing changed, and the value the
/// object has is taken.
#[test]
fn settings_that_change_the_look_are_refused_in_a_hidden_or_locked_layer() {
    let (mut s, a, _) = doc();
    for (on, off) in closed_layer(&s) {
        s.execute("object.setProps", &on).unwrap();
        let (steps, before) = (undo_steps(&s), node(&s, a).clone());
        for set in ["artworkKnockout = KnockoutState.ENABLED", "pixelAligned = true", "wrapped = true", "wrapOffset = 3", "wrapInside = true"] {
            let e = failure(&mut s, &format!("app.activeDocument.pageItems[1].{set};"));
            assert!(e.contains("Cannot edit"), "{on} {set}: {e}");
        }
        log(
            &mut s,
            "var i = app.activeDocument.pageItems[1]; i.artworkKnockout = i.artworkKnockout; i.pixelAligned = i.pixelAligned;\
             i.wrapped = i.wrapped; i.wrapOffset = i.wrapOffset; i.wrapInside = i.wrapInside;",
        );
        assert_eq!(node(&s, a), &before, "{on}");
        assert_eq!(undo_steps(&s), steps, "{on}");
        s.execute("object.setProps", &off).unwrap();
    }
}

/// `pixelAligned` takes a new value only on an object that can be selected.
#[test]
fn pixel_aligned_is_refused_for_an_object_that_cannot_be_selected() {
    let (mut s, a, _) = doc();
    let before = node(&s, a).clone();
    // Outside the isolated object.
    log(&mut s, "app.activeDocument.pageItems[0].isIsolated = true;");
    let steps = undo_steps(&s);
    let e = failure(&mut s, "app.activeDocument.pageItems[1].pixelAligned = true;");
    assert!(e.contains("Cannot select"), "{e}");
    assert_eq!((node(&s, a), undo_steps(&s)), (&before, steps));
    log(&mut s, "app.activeDocument.pageItems[0].isIsolated = false;");
    // Hidden or locked itself.
    for (on, off) in [
        (json!({"ids": [a.0], "visible": false}), json!({"ids": [a.0], "visible": true})),
        (json!({"ids": [a.0], "locked": true}), json!({"ids": [a.0], "locked": false})),
    ] {
        s.execute("object.setProps", &on).unwrap();
        let (steps, closed) = (undo_steps(&s), node(&s, a).clone());
        let e = failure(&mut s, "app.activeDocument.pageItems[1].pixelAligned = true;");
        assert!(e.contains("Cannot select"), "{on}: {e}");
        assert_eq!((node(&s, a), undo_steps(&s)), (&closed, steps), "{on}");
        s.execute("object.setProps", &off).unwrap();
    }
}

#[test]
fn a_deleted_item_is_stale_on_every_setting() {
    let (mut s, _, _) = doc();
    for member in ["artworkKnockout", "isIsolated", "pixelAligned", "uRL", "uuid", "wrapInside", "wrapOffset", "wrapped"] {
        let e = failure(&mut s, &format!("var i = app.activeDocument.pageItems[0]; i.remove(); i.{member};"));
        assert!(e.contains("Stale page item"), "{member}: {e}");
        if member != "uuid" {
            let e = failure(&mut s, &format!("var i = app.activeDocument.pageItems[0]; i.remove(); i.{member} = true;"));
            assert!(e.contains("Stale page item"), "{member} =: {e}");
        }
    }
}
