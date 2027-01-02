//! Graphic style libraries and brushes: the brushes the styles' strokes use are saved with them and
//! come along into a document.

use std::sync::Arc;

use craft_geom::{Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_brush::{Brush, DOC_KEY};
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::shaper::{EdgeEdit, FaceEdit, FaceSelector, ShaperSpec};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, GraphSpec, Node, NodeId, OpacityMask, PatternDef, SeriesPaint, StrokeLayer};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn doc(s: &Session) -> &Document {
    &s.doc().unwrap().doc
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn rect(s: &mut Session) -> NodeId {
    NodeId(run(s, "shape.rectangle", json!({"x": 40, "y": 40, "width": 100, "height": 100}))["id"].as_u64().unwrap())
}

/// A calligraphic brush `name` with a flat nib `size` pt wide.
fn nib(s: &mut Session, name: &str, size: f64) {
    varied_nib(s, name, size, 0.0);
}

/// A [`nib`] whose size varies at random by half of `size`.
fn random_nib(s: &mut Session, name: &str, size: f64) {
    varied_nib(s, name, size, size / 2.0);
}

fn varied_nib(s: &mut Session, name: &str, size: f64, by: f64) {
    let params = json!({"angle": 30, "roundness": 20, "size": size, "variation": [0.0, 0.0, by]});
    run(s, "brush.new", json!({"type": "calligraphic", "name": name, "params": params}));
}

/// Graphic style `style`, made from a rectangle stroked with `brush`.
fn brushed_style(s: &mut Session, style: &str, brush: &str) -> NodeId {
    let id = rect(s);
    run(s, "paint.setFill", json!({"color": "#ffffff", "ids": [id.0]}));
    run(s, "brush.apply", json!({"ids": [id.0], "name": brush}));
    run(s, "graphicStyle.new", json!({"name": style, "id": id.0}));
    id
}

/// Graphic style `style`, made from a rectangle filled with pattern `pattern`, whose tile is a
/// square stroked with `brush`.
fn tiled_style(s: &mut Session, style: &str, pattern: &str, brush: &str) {
    let id = rect(s);
    s.edit("Pattern", |d, _| {
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
        stroke.brush = Some(brush.into());
        let art = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() };
        let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(2.0, 2.0, 18.0, 18.0)), art);
        d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 20.0, 20.0), ..PatternDef::new(pattern, vec![Arc::new(square)]) });
        d.node_mut(id).unwrap().appearance.set_fill(Paint::Pattern { pattern: pattern.into(), xf: Default::default() });
        Ok(())
    })
    .unwrap();
    run(s, "graphicStyle.new", json!({"name": style, "id": id.0}));
}

/// Graphic style "Inked", stroked with brush "Nib", and "Hatched", filled with pattern "Hatch" whose tile is stroked with
/// it. With `vary_strokes`, the strokes' own brush settings vary the size at random.
fn inked_and_hatched(s: &mut Session, vary_strokes: bool) {
    brushed_style(s, "Inked", "Nib");
    tiled_style(s, "Hatched", "Hatch", "Nib");
    if !vary_strokes {
        return;
    }
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let tiles = d.patterns.iter_mut().flat_map(|p| &mut p.art).flat_map(|n| &mut Arc::make_mut(n).appearance.items);
    d.graphic_styles.iter_mut().flat_map(|g| &mut g.appearance.items).chain(tiles).for_each(vary_size);
}

/// Give a stroke with a brush own brush settings that vary the size at random.
fn vary_size(item: &mut AppearanceItem) {
    if let AppearanceItem::Stroke(stroke) = item
        && stroke.brush.is_some()
    {
        stroke.brush_options.insert("variation".into(), json!([0.0, 0.0, 14.0]));
    }
}

/// The pattern style `name` fills with, and the brush its tile's stroke uses.
fn tile_brush(s: &Session, name: &str) -> (String, Option<String>) {
    let d = doc(s);
    let pattern = d.graphic_style(name).unwrap().patterns().next().unwrap();
    let art = &d.pattern(pattern).unwrap().art[0];
    (pattern.to_string(), art.appearance.stroke().unwrap().brush.clone())
}

/// The library file of the document's styles `names`.
fn saved(s: &mut Session, names: &[&str]) -> String {
    run(s, "graphicStyle.saveLibrary", json!({"names": names, "name": "Inks"}))["data"].as_str().unwrap().to_string()
}

/// Library file `data` loaded; its id.
fn loaded(s: &mut Session, data: &str) -> String {
    run(s, "graphicStyle.loadLibrary", json!({"data": data, "name": "inks.vcstyles"}))["library"].as_str().unwrap().to_string()
}

fn library_brushes(s: &Session, id: &str) -> Vec<String> {
    let (_, lib) = cmd::stylelib::library(s, id).unwrap();
    lib.brushes.iter().map(|b| b["name"].as_str().unwrap().to_string()).collect()
}

/// The brush the stroke of style `name` uses.
fn style_brush(s: &Session, name: &str) -> Option<String> {
    doc(s).graphic_style(name)?.brushes().next().map(str::to_string)
}

fn brush(s: &Session, name: &str) -> Option<Brush> {
    vectorcraft_brush::find(doc(s), name)
}

fn render(s: &Session) -> Vec<u8> {
    let opts = vectorcraft_render::RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    vectorcraft_render::Renderer::new().render(doc(s), 200, 200, craft_geom::Affine::IDENTITY, &opts).pixels
}

/// A style whose stroke uses a custom brush draws the same in another document as in the one its
/// library was saved from, and the brush comes and goes in the same undo step.
#[test]
fn a_saved_style_brings_its_brush_into_another_document() {
    let mut source = session();
    nib(&mut source, "Wide Nib", 28.0);
    nib(&mut source, "Unused Nib", 9.0);
    brushed_style(&mut source, "Inked", "Wide Nib");
    let drawn = render(&source);
    let data = saved(&mut source, &["Inked"]);

    let mut target = session();
    let library = loaded(&mut target, &data);
    assert_eq!(library_brushes(&target, &library), ["Wide Nib"], "only the brush the style uses");
    let shape = rect(&mut target);
    let undo = undo_len(&target);
    let r = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library, "apply": true, "ids": [shape.0]}));
    assert_eq!((&r["added"], r.get("warning")), (&json!(["Inked"]), None));
    assert_eq!(brush(&target, "Wide Nib"), brush(&source, "Wide Nib"));
    assert!(brush(&target, "3 pt. Round").is_some(), "the document keeps its other brushes");
    assert!(render(&target) == drawn, "the styled rectangle draws as the one the style was made from");
    assert_eq!(undo_len(&target), undo + 1);

    let again = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!((&again["existing"], &again["added"]), (&json!(["Inked"]), &json!([])));
    assert_eq!(undo_len(&target), undo + 1, "a style and brush the document has are no step");
    run(&mut target, "edit.undo", json!({}));
    assert!(brush(&target, "Wide Nib").is_none() && doc(&target).graphic_style("Inked").is_none());
}

/// Applying a library style to new art brings its brush along; undoing the add leaves no brush
/// the next object can draw with and no style link.
#[test]
fn new_art_uses_a_library_brush_until_the_add_is_undone() {
    let mut source = session();
    nib(&mut source, "Wide Nib", 28.0);
    brushed_style(&mut source, "Inked", "Wide Nib");
    let data = saved(&mut source, &["Inked"]);

    let mut target = session();
    let library = loaded(&mut target, &data);
    let r = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library, "apply": true}));
    assert_eq!(r["newArt"], json!(true));
    assert_eq!(brush(&target, "Wide Nib"), brush(&source, "Wide Nib"));
    let id = rect(&mut target);
    let n = doc(&target).node(id).unwrap();
    assert_eq!(n.appearance.stroke().unwrap().brush.as_deref(), Some("Wide Nib"));

    let mut target = session();
    let library = loaded(&mut target, &data);
    let r = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library, "apply": true}));
    assert_eq!(r["newArt"], json!(true));
    run(&mut target, "edit.undo", json!({}));
    assert!(brush(&target, "Wide Nib").is_none() && doc(&target).graphic_style("Inked").is_none());
    let id = rect(&mut target);
    let n = doc(&target).node(id).unwrap();
    assert!(n.appearance.stroke().and_then(|st| st.brush.as_deref()).is_none_or(|name| brush(&target, name).is_none()));
    assert_eq!(n.extras().graphic_style, None);
}

/// A brush whose name another brush of the document has comes in under a number, and entries of
/// the document's brush list that can't be read stay.
#[test]
fn a_library_brush_whose_name_is_taken_gets_a_number() {
    let mut source = session();
    nib(&mut source, "Nib", 28.0);
    brushed_style(&mut source, "Inked", "Nib");
    brushed_style(&mut source, "Inked Too", "Nib");
    let data = saved(&mut source, &["Inked", "Inked Too"]);

    let mut target = session();
    nib(&mut target, "Nib", 4.0);
    brushed_style(&mut target, "Inked", "Nib");
    let junk = json!({"name": "Unreadable", "kind": 7});
    let d = std::sync::Arc::make_mut(&mut target.doc_mut().unwrap().doc);
    d.unknown.get_mut(DOC_KEY).and_then(Value::as_array_mut).unwrap().push(junk.clone());
    let own = brush(&target, "Nib");
    let library = loaded(&mut target, &data);
    let r = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!(r["added"], json!(["Inked 2", "Inked Too"]), "a style drawn with another brush is another style");
    assert_eq!(style_brush(&target, "Inked 2").as_deref(), Some("Nib 2"));
    assert_eq!(style_brush(&target, "Inked Too").as_deref(), Some("Nib 2"), "a brush two styles use comes once");
    assert_eq!(style_brush(&target, "Inked").as_deref(), Some("Nib"));
    assert_eq!(brush(&target, "Nib"), own);
    assert_eq!(brush(&target, "Nib 2").map(|b| b.kind), brush(&source, "Nib").map(|b| b.kind));
    assert!(brush(&target, "Nib 3").is_none());
    assert!(doc(&target).unknown[DOC_KEY].as_array().unwrap().contains(&junk));
}

/// A library brush that gets a number keeps its random variation, which starts from the name it has in the library.
#[test]
fn a_renamed_library_brush_keeps_its_random_variation() {
    let mut source = session();
    random_nib(&mut source, "Nib", 28.0);
    brushed_style(&mut source, "Inked", "Nib");
    let data = saved(&mut source, &["Inked"]);

    let mut target = session();
    random_nib(&mut target, "Nib", 4.0);
    let library = loaded(&mut target, &data);
    run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!(style_brush(&target, "Inked").as_deref(), Some("Nib 2"));
    assert_eq!(["Nib", "Nib 2"].map(|name| vectorcraft_brush::seed_name(doc(&target), name)), ["Nib", "Nib"]);

    let steps = undo_len(&target);
    let again = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!((&again["existing"], &again["added"]), (&json!(["Inked"]), &json!([])));
    assert_eq!((undo_len(&target), brush(&target, "Nib 3")), (steps, None));
}

/// Where several brushes of the document match a library brush, a style uses one with the same random variation, also
/// when the brush of the same name varies from another name. Strokes whose values are fixed use the brush of the same
/// name, or else the first match, also when a style of the library that is not added draws with the brush at random.
#[test]
fn a_library_style_prefers_a_matching_brush_with_the_same_random_variation() {
    let names = |s: &Session| vectorcraft_brush::library(doc(s)).into_iter().map(|b| b.name).collect::<Vec<_>>();
    for (random, first) in ["brush", "strokes", "nothing"].into_iter().flat_map(|random| [(random, "Pen"), (random, "Nib")]) {
        let new_nib = if random == "brush" { random_nib } else { nib };
        let mut source = session();
        new_nib(&mut source, "Nib", 28.0);
        inked_and_hatched(&mut source, random == "strokes");
        brushed_style(&mut source, "Rough", "Nib");
        let d = Arc::make_mut(&mut source.doc_mut().unwrap().doc);
        d.graphic_styles.iter_mut().filter(|g| g.name == "Rough").flat_map(|g| &mut g.appearance.items).for_each(vary_size);
        let data = saved(&mut source, &["Inked", "Hatched", "Rough"]);

        let mut target = session();
        for name in [first, "Quill", "Marker"] {
            new_nib(&mut target, name, 28.0);
        }
        let target_doc = Arc::make_mut(&mut target.doc_mut().unwrap().doc);
        vectorcraft_brush::set_seed_name(target_doc, first, "Pen");
        vectorcraft_brush::set_seed_name(target_doc, "Quill", "Nib");
        let had = names(&target);
        let library = loaded(&mut target, &data);
        run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library, "names": ["Inked", "Hatched"]}));
        let used = if random == "nothing" { first } else { "Quill" };
        assert_eq!(style_brush(&target, "Inked").as_deref(), Some(used), "random: {random}, beside {first}");
        assert_eq!(tile_brush(&target, "Hatched").1.as_deref(), Some(used), "random: {random}, beside {first}");
        assert_eq!(names(&target), had, "no brush comes in beside {first}");
    }
}

/// A style or a pattern tile of the document whose brush has another random variation than the library's is another one
/// while the document has a brush with the same variation. The brush or the strokes' own brush settings can be random.
/// Without such a brush, and with strokes whose values are fixed, it is used again.
#[test]
fn a_library_style_is_not_an_own_style_with_another_random_variation() {
    for (random, quill_seed, is_new) in
        [("brush", "Nib", true), ("strokes", "Nib", true), ("brush", "Other", false), ("strokes", "Other", false), ("nothing", "Nib", false)]
    {
        let new_nib = if random == "brush" { random_nib } else { nib };
        let mut source = session();
        new_nib(&mut source, "Nib", 28.0);
        inked_and_hatched(&mut source, random == "strokes");
        let data = saved(&mut source, &["Inked", "Hatched"]);
        let (existing, added) = if is_new { (json!([]), json!(["Inked 2", "Hatched 2"])) } else { (json!(["Inked", "Hatched"]), json!([])) };

        let mut target = session();
        new_nib(&mut target, "Nib", 28.0);
        new_nib(&mut target, "Quill", 28.0);
        inked_and_hatched(&mut target, random == "strokes");
        let d = Arc::make_mut(&mut target.doc_mut().unwrap().doc);
        vectorcraft_brush::set_seed_name(d, "Nib", "Pen");
        vectorcraft_brush::set_seed_name(d, "Quill", quill_seed);
        let brushes = vectorcraft_brush::library(doc(&target));
        let library = loaded(&mut target, &data);
        let r = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
        assert_eq!((&r["existing"], &r["added"]), (&existing, &added), "random: {random}, Quill varies from {quill_seed}");
        assert_eq!(style_brush(&target, "Inked").as_deref(), Some("Nib"));
        assert_eq!(tile_brush(&target, "Hatched"), ("Hatch".to_string(), Some("Nib".to_string())));
        assert_eq!(vectorcraft_brush::library(doc(&target)), brushes);
        if is_new {
            assert_eq!(style_brush(&target, "Inked 2").as_deref(), Some("Quill"));
            assert_eq!(tile_brush(&target, "Hatched 2"), ("Hatch 2".to_string(), Some("Quill".to_string())));
            let steps = undo_len(&target);
            let again = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
            assert_eq!((&again["existing"], &again["added"]), (&json!(["Inked 2", "Hatched 2"]), &json!([])));
            assert_eq!(undo_len(&target), steps);
        }
    }
}

/// A style library file records the name that a brush's random variation starts from, and only for the brushes that
/// its styles use. A style that is added from it gets the brush with that name, or the document's own brush with the
/// same definition and the same start.
#[test]
fn a_style_library_file_keeps_only_the_seed_names_of_its_brushes() {
    let mut source = session();
    random_nib(&mut source, "Nib 2", 28.0);
    brushed_style(&mut source, "Inked", "Nib 2");
    let seed_key = vectorcraft_brush::SEED_NAMES;
    let plain: Value = serde_json::from_str(&saved(&mut source, &["Inked"])).unwrap();
    assert!(plain.get(seed_key).is_none());
    let d = Arc::make_mut(&mut source.doc_mut().unwrap().doc);
    vectorcraft_brush::set_seed_name(d, "Nib 2", "Nib");
    let mut file: Value = serde_json::from_str(&saved(&mut source, &["Inked"])).unwrap();
    assert_eq!(file[seed_key], json!({"Nib 2": "Nib"}));
    let mut unused = file["brushes"][0].clone();
    unused["name"] = json!("Unused");
    file["brushes"].as_array_mut().unwrap().push(unused);
    file[seed_key]["Unused"] = json!("Other");

    let mut target = session();
    let library = loaded(&mut target, &file.to_string());
    assert_eq!(library_brushes(&target, &library), ["Nib 2"]);
    let (_, lib) = cmd::stylelib::library(&target, &library).unwrap();
    assert_eq!(serde_json::to_value(&lib.brush_seed_names).unwrap(), json!({"Nib 2": "Nib"}));
    run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!(style_brush(&target, "Inked").as_deref(), Some("Nib 2"));
    assert_eq!(vectorcraft_brush::seed_name(doc(&target), "Nib 2"), "Nib");
    let brushes = vectorcraft_brush::library(doc(&target));
    let again = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!((&again["existing"], &again["added"]), (&json!(["Inked"]), &json!([])));
    assert_eq!(vectorcraft_brush::library(doc(&target)), brushes);

    let mut target = session();
    random_nib(&mut target, "Nib 2", 28.0);
    random_nib(&mut target, "Quill", 28.0);
    let d = Arc::make_mut(&mut target.doc_mut().unwrap().doc);
    vectorcraft_brush::set_seed_name(d, "Nib 2", "Other");
    vectorcraft_brush::set_seed_name(d, "Quill", "Nib");
    let brushes = vectorcraft_brush::library(doc(&target));
    let library = loaded(&mut target, &file.to_string());
    run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!(style_brush(&target, "Inked").as_deref(), Some("Quill"));
    assert_eq!(vectorcraft_brush::library(doc(&target)), brushes);
}

/// Adds a second stroke with `brush` to graphic style `style`.
fn add_brushed_stroke(s: &mut Session, style: &str, brush: &str) {
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let look = &mut d.graphic_styles.iter_mut().find(|g| g.name == style).unwrap().appearance;
    let mut stroke = look.stroke_mut().unwrap().clone();
    stroke.brush = Some(brush.into());
    look.items.push(AppearanceItem::Stroke(stroke));
}

/// Style "One" of the document names a missing brush "C" and matches the library's only until brush "B" is restored for
/// style "Two", because "B" then varies as the library's does. "One" is added beside it, "C" is not restored under its
/// name, and the document's "One" keeps its look.
#[test]
fn a_brush_is_not_restored_for_a_style_that_another_restored_brush_sets_apart() {
    let mut source = session();
    random_nib(&mut source, "B", 28.0);
    nib(&mut source, "C", 14.0);
    brushed_style(&mut source, "One", "B");
    brushed_style(&mut source, "Two", "B");
    add_brushed_stroke(&mut source, "One", "C");
    let data = saved(&mut source, &["One", "Two"]);

    let mut target = session();
    random_nib(&mut target, "B2", 28.0);
    brushed_style(&mut target, "One", "B2");
    brushed_style(&mut target, "Two", "B2");
    add_brushed_stroke(&mut target, "One", "C");
    let d = Arc::make_mut(&mut target.doc_mut().unwrap().doc);
    let two = d.graphic_styles.iter_mut().find(|g| g.name == "Two").unwrap();
    two.appearance.stroke_mut().unwrap().brush = Some("B".into());

    let library = loaded(&mut target, &data);
    let v = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!((&v["added"], &v["existing"]), (&json!(["One 2"]), &json!(["Two"])), "{v}");
    assert!(brush(&target, "C").is_none());
    let brushes = |name: &str| doc(&target).graphic_style(name).unwrap().brushes().map(str::to_string).collect::<Vec<_>>();
    assert_eq!(["One", "Two", "One 2"].map(brushes), [vec!["B2", "C"], vec!["B"], vec!["B", "C 2"]]);
}

/// The number a library brush gets skips the names of missing brushes, so a style that uses one
/// keeps its warning and isn't drawn with the brush that came in.
#[test]
fn a_numbered_brush_does_not_take_the_name_of_a_missing_one() {
    let mut source = session();
    nib(&mut source, "Nib", 28.0);
    nib(&mut source, "Nib 2", 14.0);
    brushed_style(&mut source, "Inked", "Nib");
    brushed_style(&mut source, "Lost", "Nib 2");
    let mut data: Value = serde_json::from_str(&saved(&mut source, &["Inked", "Lost"])).unwrap();
    data["brushes"].as_array_mut().unwrap().retain(|b| b["name"] == "Nib");

    let mut target = session();
    nib(&mut target, "Nib", 4.0);
    let library = loaded(&mut target, &data.to_string());
    let r = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!(style_brush(&target, "Inked").as_deref(), Some("Nib 3"));
    assert_eq!(style_brush(&target, "Lost").as_deref(), Some("Nib 2"));
    assert!(brush(&target, "Nib 2").is_none());
    assert!(r["warning"].as_str().unwrap().contains("`Nib 2`"), "{r}");
}

/// The number a library brush gets also skips a missing brush that an object of the document,
/// not a style, names, so that object isn't drawn with the brush that came in.
#[test]
fn a_numbered_brush_does_not_take_a_name_the_documents_art_uses() {
    let mut source = session();
    nib(&mut source, "Nib", 28.0);
    brushed_style(&mut source, "Inked", "Nib");
    let data = saved(&mut source, &["Inked"]);

    let mut target = session();
    nib(&mut target, "Nib", 4.0);
    let lost = rect(&mut target);
    run(&mut target, "stroke.setAdvanced", json!({"brush": "Nib 2"}));
    assert!(brush(&target, "Nib 2").is_none());
    let library = loaded(&mut target, &data);
    run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!(style_brush(&target, "Inked").as_deref(), Some("Nib 3"));
    assert!(brush(&target, "Nib 2").is_none(), "the object's missing brush stays missing");
    let n = doc(&target).node(lost).unwrap();
    assert_eq!(n.appearance.stroke().and_then(|st| st.brush.as_deref()), Some("Nib 2"));
}

/// A library brush whose own name a missing brush of the document's art has comes in under a
/// number, so that art isn't drawn with it; only a reused style gets its missing brush back.
#[test]
fn a_library_brush_does_not_take_the_name_of_a_brush_the_documents_art_misses() {
    let mut source = session();
    nib(&mut source, "Nib", 28.0);
    brushed_style(&mut source, "Inked", "Nib");
    let data = saved(&mut source, &["Inked"]);

    let mut target = session();
    let lost = rect(&mut target);
    run(&mut target, "stroke.setAdvanced", json!({"brush": "Nib"}));
    let library = loaded(&mut target, &data);
    run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!(style_brush(&target, "Inked").as_deref(), Some("Nib 2"));
    assert!(brush(&target, "Nib").is_none(), "the object's missing brush stays missing");
    let n = doc(&target).node(lost).unwrap();
    assert_eq!(n.appearance.stroke().and_then(|st| st.brush.as_deref()), Some("Nib"));
}

#[test]
fn a_library_brush_does_not_fill_a_missing_reference_in_unused_brush_art() {
    let mut source = session();
    nib(&mut source, "Nib", 28.0);
    brushed_style(&mut source, "Inked", "Nib");
    let data = saved(&mut source, &["Inked"]);

    let mut target = session();
    let art = rect(&mut target);
    run(&mut target, "stroke.setAdvanced", json!({"brush": "Nib"}));
    run(&mut target, "brush.new", json!({"type": "art", "name": "Idle", "ids": [art.0]}));
    run(&mut target, "edit.clear", json!({"ids": [art.0]}));

    let library = loaded(&mut target, &data);
    run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!(style_brush(&target, "Inked").as_deref(), Some("Nib 2"));
    assert!(brush(&target, "Nib 2").is_some());
    assert!(brush(&target, "Nib").is_none(), "the reference in the unused brush's art stays unresolved");
}

#[test]
fn a_numbered_brush_skips_a_missing_name_used_by_text_on_a_path() {
    let mut source = session();
    nib(&mut source, "Nib", 28.0);
    brushed_style(&mut source, "Inked", "Nib");
    let data = saved(&mut source, &["Inked"]);

    let mut target = session();
    nib(&mut target, "Nib", 4.0);
    let path = run(&mut target, "path.create", json!({"d": "M20 160 L180 160"}))["id"].clone();
    let text = run(&mut target, "text.createInPath", json!({"path": path, "mode": "onPath", "text": "Ink", "at": [80, 160]}))["id"].clone();
    run(&mut target, "select.typePath", json!({"ids": [text]}));
    run(&mut target, "paint.setStroke", json!({"color": "#000000"}));
    run(&mut target, "stroke.setAdvanced", json!({"brush": "Nib 2"}));

    let library = loaded(&mut target, &data);
    run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!(style_brush(&target, "Inked").as_deref(), Some("Nib 3"));
    assert!(brush(&target, "Nib 2").is_none());
}

/// The missing brush a Shaper group's edit names for an edge that no visible piece shows keeps its
/// name, so the edge isn't drawn with the brush that came in when it reappears.
#[test]
fn a_library_brush_does_not_take_a_name_a_hidden_shaper_edge_misses() {
    let mut source = session();
    nib(&mut source, "Nib", 28.0);
    brushed_style(&mut source, "Inked", "Nib");
    let data = saved(&mut source, &["Inked"]);

    let mut target = session();
    let square = NodeId(run(&mut target, "shape.rectangle", json!({"x": 20, "y": 20, "width": 100, "height": 100}))["id"].as_u64().unwrap());
    run(&mut target, "shape.rectangle", json!({"x": 70, "y": 20, "width": 100, "height": 100}));
    let mut look = (*doc(&target).node(square).unwrap().appearance).clone();
    look.items.iter_mut().for_each(|it| {
        if let AppearanceItem::Stroke(stroke) = it {
            stroke.brush = Some("Nib".into());
        }
    });
    assert!(look.stroke().is_some_and(|stroke| stroke.brush.is_some()));
    let group = NodeId(run(&mut target, "shaper.scribble", json!({"points": [[45, 40], [95, 55], [50, 70], [145, 85]]}))["id"].as_u64().unwrap());
    let n = std::sync::Arc::make_mut(&mut target.doc_mut().unwrap().doc).node_mut(group).unwrap();
    n.extras_mut().shaper.as_mut().unwrap().edges.push(EdgeEdit {
        source: 0,
        sides: [vec![], vec![]],
        anchor: craft_geom::Point::new(0.5, 0.5),
        erase: false,
        paint: Some(look),
    });

    let library = loaded(&mut target, &data);
    run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!(style_brush(&target, "Inked").as_deref(), Some("Nib 2"));
    assert!(brush(&target, "Nib").is_none(), "the hidden edge's missing brush stays missing");
}

/// A brush the document already has is used as it is, whatever its name there, and a style that
/// uses it is the library's style.
#[test]
fn a_library_brush_the_document_has_under_another_name_is_reused() {
    let mut source = session();
    nib(&mut source, "Nib", 28.0);
    brushed_style(&mut source, "Inked", "Nib");
    let data = saved(&mut source, &["Inked"]);

    let mut target = session();
    nib(&mut target, "My Nib", 28.0);
    let library = loaded(&mut target, &data);
    let r = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!(r["added"], json!(["Inked"]));
    assert_eq!(style_brush(&target, "Inked").as_deref(), Some("My Nib"));
    assert!(brush(&target, "Nib").is_none());
    let r = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!(r["existing"], json!(["Inked"]));
}

/// The art of a library's brush is unlinked from the swatches and graphic styles of its document,
/// and still matches the document's own brush.
#[test]
fn a_library_brushs_art_stands_alone() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Tone", "color": "#cc3300", "global": true}));
    let art = rect(&mut s);
    run(&mut s, "paint.setFill", json!({"swatch": "Tone", "ids": [art.0]}));
    run(&mut s, "graphicStyle.new", json!({"name": "Art Look", "id": art.0}));
    run(&mut s, "graphicStyle.apply", json!({"name": "Art Look", "ids": [art.0]}));
    run(&mut s, "brush.new", json!({"type": "art", "name": "Slab", "ids": [art.0]}));
    let own = brush(&s, "Slab").unwrap();
    let linked = own.art()[0];
    assert!(linked.extras().graphic_style.is_some());
    assert!(matches!(linked.appearance.fill_paint(), Paint::Solid { swatch: Some(_), .. }));
    brushed_style(&mut s, "Slabbed", "Slab");
    let data = saved(&mut s, &["Slabbed"]);
    let library = loaded(&mut s, &data);
    let (_, lib) = cmd::stylelib::library(&s, &library).unwrap();
    let held = Brush::from_json(lib.brushes[0].clone()).unwrap();
    let art = held.art()[0];
    assert_eq!((art.id, art.extras().graphic_style), (linked.id, None), "the id seeds the art's random effects");
    assert_eq!(art.appearance.fill_paint(), Paint::solid(linked.appearance.fill_paint().color().unwrap()));

    let undo = undo_len(&s);
    let r = run(&mut s, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!(r["existing"], json!(["Slabbed"]), "the document's brush is the library's");
    assert_eq!(undo_len(&s), undo);
    assert_eq!(brush(&s, "Slab"), Some(own), "the document's own brush keeps its links");
}

/// The swatch colors a Shaper group's recipe gives its faces are unlinked in a library's brush art too.
#[test]
fn a_library_brushs_shaper_recipe_stands_alone() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Tone", "color": "#cc3300", "global": true}));
    for x in [20, 70] {
        run(&mut s, "shape.rectangle", json!({"x": x, "y": 20, "width": 100, "height": 100}));
    }
    let group = run(&mut s, "shaper.scribble", json!({"points": [[45, 40], [95, 55], [50, 70], [145, 85]]}))["id"].as_u64().unwrap();
    run(&mut s, "shaper.select", json!({"point": [95, 70]}));
    run(&mut s, "paint.setFill", json!({"swatch": "Tone"}));
    let recipe_swatches = |art: &vectorcraft_doc::Node| {
        let spec = art.extras().shaper.as_deref().unwrap();
        let looks = spec.faces.iter().filter_map(|f| f.paint.as_ref()).chain(spec.edges.iter().filter_map(|e| e.paint.as_ref()));
        looks.flat_map(|look| look.items.iter()).filter(|item| matches!(item.paint(), Paint::Solid { swatch: Some(_), .. })).count()
    };
    run(&mut s, "brush.new", json!({"type": "art", "name": "Cut", "ids": [group]}));
    assert!(recipe_swatches(brush(&s, "Cut").unwrap().art()[0]) > 0, "the face takes the swatch");
    brushed_style(&mut s, "Cut Out", "Cut");
    let data = saved(&mut s, &["Cut Out"]);
    let library = loaded(&mut s, &data);
    let (_, lib) = cmd::stylelib::library(&s, &library).unwrap();
    let held = Brush::from_json(lib.brushes[0].clone()).unwrap();
    assert_eq!(recipe_swatches(held.art()[0]), 0);
}

#[test]
fn a_library_pattern_brush_keeps_its_tiles_without_their_source_swatches() {
    let mut source = session();
    let tile = rect(&mut source);
    run(&mut source, "brush.new", json!({"type": "pattern", "name": "Trim", "ids": [tile.0]}));
    let swatch = run(&mut source, "object.pattern.make", json!({"ids": [tile.0], "edit": false}))["name"].clone();
    run(
        &mut source,
        "brush.options",
        json!({"name": "Trim", "params": {
            "side_tile": swatch, "outer_corner_tile": swatch, "inner_corner_tile": swatch, "start_tile": swatch, "end_tile": swatch
        }}),
    );
    brushed_style(&mut source, "Trimmed", "Trim");
    let original = brush(&source, "Trim").unwrap();
    let mut data: Value = serde_json::from_str(&saved(&mut source, &["Trimmed"])).unwrap();
    let sources = ["side_swatch", "outer_corner_swatch", "inner_corner_swatch", "start_swatch", "end_swatch"];
    let saved_brush = &data["brushes"][0];
    assert!(sources.iter().all(|key| saved_brush.get(*key).is_none()));

    // A file carrying old source names must also lose them when its style is imported.
    data["brushes"][0] = serde_json::to_value(&original).unwrap();
    let mut target = session();
    let library = loaded(&mut target, &data.to_string());
    run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    let imported = brush(&target, "Trim").unwrap();
    assert_eq!(imported.art(), original.art());
    let imported = serde_json::to_value(imported).unwrap();
    assert!(sources.iter().all(|key| imported.get(*key).is_none()));
}

/// A library file saved before libraries held brushes still adds its styles, naming each brush
/// that the document doesn't have once.
#[test]
fn a_style_whose_brush_is_missing_is_added_with_a_warning() {
    let mut source = session();
    nib(&mut source, "Wide Nib", 28.0);
    nib(&mut source, "Thin Nib", 3.0);
    for (style, brush) in [("A", "Wide Nib"), ("B", "Thin Nib"), ("C", "Wide Nib"), ("D", "3 pt. Round")] {
        brushed_style(&mut source, style, brush);
    }
    let mut old: Value = serde_json::from_str(&saved(&mut source, &["A", "B", "C", "D"])).unwrap();
    assert!(old.as_object_mut().unwrap().remove("brushes").is_some());

    let mut target = session();
    let library = loaded(&mut target, &old.to_string());
    let r = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!(r["added"], json!(["A", "B", "C", "D"]));
    let warning = |b: &str| format!("The brush `{b}` is missing, so the strokes that use it are drawn without it");
    assert_eq!(r["warningDetails"], json!([warning("Wide Nib"), warning("Thin Nib")]));
    assert_eq!(r["warning"], json!(format!("{}; {}", warning("Wide Nib"), warning("Thin Nib"))));
    let again = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library, "name": "B"}));
    assert_eq!((&again["existing"], &again["warningDetails"]), (&json!(["B"]), &json!([warning("Thin Nib")])));
    let found = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library, "name": "D"}));
    assert_eq!(found.get("warning"), None, "a brush every new document has is there");
}

#[test]
fn adding_a_style_again_restores_its_missing_brush_in_one_step() {
    let mut source = session();
    nib(&mut source, "Wide Nib", 28.0);
    brushed_style(&mut source, "Inked", "Wide Nib");
    let data = saved(&mut source, &["Inked"]);
    let mut old: Value = serde_json::from_str(&data).unwrap();
    old.as_object_mut().unwrap().remove("brushes");

    let mut target = session();
    let shape = rect(&mut target);
    let library = loaded(&mut target, &old.to_string());
    run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library, "apply": true, "ids": [shape.0]}));
    let existing = doc(&target).graphic_style("Inked").unwrap().clone();
    let dark_pixels = |s: &Session| render(s).as_chunks::<4>().0.iter().filter(|pixel| pixel[0] < 128).count();
    let without = dark_pixels(&target);
    assert!(brush(&target, "Wide Nib").is_none());
    // An equivalent brush under another name does not satisfy the existing reference.
    nib(&mut target, "Spare Nib", 28.0);

    let library = loaded(&mut target, &data);
    let undo = undo_len(&target);
    let result = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!(result["existing"], json!(["Inked"]));
    assert_eq!(result["added"], json!([]));
    assert!(result.get("warning").is_none());
    assert_eq!(doc(&target).graphic_style("Inked"), Some(&existing));
    assert_eq!(brush(&target, "Wide Nib"), brush(&source, "Wide Nib"));
    assert!(dark_pixels(&target) > without);
    assert_eq!(undo_len(&target), undo + 1);

    run(&mut target, "edit.undo", json!({}));
    assert_eq!(doc(&target).graphic_style("Inked"), Some(&existing));
    assert!(brush(&target, "Wide Nib").is_none());
}

/// A User Defined library whose brush art has a part that can't be used warns when the brush comes
/// back to a style the document has, and not when nothing is added.
#[test]
fn a_brush_restored_without_its_settings_warns() {
    let mut source = session();
    let art = rect(&mut source);
    run(&mut source, "brush.new", json!({"type": "art", "name": "Slab", "ids": [art.0]}));
    brushed_style(&mut source, "Slabbed", "Slab");
    let mut file: Value = serde_json::from_str(&saved(&mut source, &["Slabbed"])).unwrap();
    assert_eq!(file["brushes"][0]["type"], "art");
    file["brushes"][0]["art"]["mockup"] = json!({});
    let lossy = file.to_string();
    file.as_object_mut().unwrap().remove("brushes");

    let mut target = session();
    let library = loaded(&mut target, &file.to_string());
    run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert!(brush(&target, "Slab").is_none());

    let dir = std::env::temp_dir().join(format!("vc-stylelib-restored-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Lost.vcstyles"), &lossy).unwrap();
    target.style_libraries.set_user_dir(Some(dir.to_string_lossy().to_string()));
    let note = vectorcraft_doc::lost::Lost { mockups: 1, ..Default::default() }.notes().concat();
    let add = json!({"library": "user/Lost.vcstyles", "name": "Slabbed"});
    let r = run(&mut target, "graphicStyle.addFromLibrary", add.clone());
    assert_eq!((&r["existing"], r["warning"].as_str()), (&json!(["Slabbed"]), Some(note.as_str())));
    assert!(brush(&target, "Slab").is_some());
    let r = run(&mut target, "graphicStyle.addFromLibrary", add);
    assert_eq!((&r["existing"], r["warning"].as_str()), (&json!(["Slabbed"]), None));
    let _ = std::fs::remove_dir_all(dir);
}

/// A brush whose art paints with another brush, with a pattern in its opacity mask or with a
/// symbol mapped onto a 3D face can't go into a library: saving the style is refused, and the
/// document loaded as a library leaves the brush out.
#[test]
fn a_brush_whose_art_needs_other_resources_stays_out_of_libraries() {
    let nested = |s: &mut Session| {
        let art = rect(s);
        run(s, "brush.apply", json!({"ids": [art.0], "name": "3 pt. Round"}));
        art
    };
    let masked = |s: &mut Session| {
        let art = rect(s);
        s.edit("Mask", |d, _| {
            let n = d.node_mut(art).unwrap();
            let mut mask = n.clone();
            mask.appearance.set_fill(Paint::Pattern { pattern: "Dots".into(), xf: Default::default() });
            n.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, true)));
            Ok(())
        })
        .unwrap();
        art
    };
    let mapped = |s: &mut Session| {
        let mark = rect(s);
        run(s, "threeD.addGraphic", json!({"name": "Mark", "ids": [mark.0]}));
        let art = rect(s);
        run(s, "effect.apply", json!({"effect": "threeD.extrude", "item": null, "params": {"graphics": [{"symbol": "Mark", "face": "front"}]}}));
        art
    };
    let makers: [&dyn Fn(&mut Session) -> NodeId; 3] = [&nested, &masked, &mapped];
    for make in makers {
        let mut source = session();
        let art = make(&mut source);
        run(&mut source, "brush.new", json!({"type": "art", "name": "Rich", "ids": [art.0]}));
        brushed_style(&mut source, "Richly", "Rich");
        let error = source.execute("graphicStyle.saveLibrary", &json!({"names": ["Richly"]})).unwrap_err().to_string();
        assert!(error.contains("`Richly` uses brush `Rich`"), "{error}");
        run(&mut source, "graphicStyle.saveLibrary", json!({"names": ["Sunshine"]}));

        let file = vectorcraft_format::base64_encode(&vectorcraft_format::save_file(doc(&source)));
        let mut target = session();
        let r = run(&mut target, "graphicStyle.loadLibrary", json!({"dataBase64": file, "name": "rich.vectorcraft"}));
        assert!(library_brushes(&target, r["library"].as_str().unwrap()).is_empty());
        let r = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": r["library"], "name": "Richly"}));
        assert_eq!(r["added"], json!(["Richly"]));
        assert!(r["warning"].as_str().unwrap().contains("`Rich`"), "{r}");
    }
}

/// A document loaded as a library gives its styles' brushes, and entries of a library file's brush
/// list that can't be read, that no style uses or whose art holds type are left out.
#[test]
fn loaded_libraries_hold_only_brushes_their_styles_can_use() {
    let mut source = session();
    nib(&mut source, "Wide Nib", 28.0);
    brushed_style(&mut source, "Inked", "Wide Nib");
    // "Typed" names a brush the document doesn't have.
    brushed_style(&mut source, "Typed", "3 pt. Round");
    let typed = std::sync::Arc::make_mut(&mut source.doc_mut().unwrap().doc).graphic_styles.last_mut().unwrap();
    typed.appearance.stroke_mut().unwrap().brush = Some("Lettered".into());
    let file = vectorcraft_format::base64_encode(&vectorcraft_format::save_file(doc(&source)));
    let mut target = session();
    let r = run(&mut target, "graphicStyle.loadLibrary", json!({"dataBase64": file, "name": "inks.vectorcraft"}));
    assert_eq!(library_brushes(&target, r["library"].as_str().unwrap()), ["Wide Nib"]);

    let type_art = {
        let id = run(&mut source, "text.create", json!({"x": 20, "y": 20, "text": "Ink"}))["id"].as_u64().unwrap();
        serde_json::to_value(doc(&source).node(NodeId(id)).unwrap()).unwrap()
    };
    let mut lib: Value = serde_json::from_str(&saved(&mut source, &["Inked", "Typed"])).unwrap();
    let held = lib["brushes"].as_array_mut().unwrap();
    let unused = json!({"name": "Unused", "type": "calligraphic", "size": 5});
    held.extend([json!(7), json!({"name": "Inked"}), unused, json!({"name": "Lettered", "type": "art", "art": type_art})]);
    let library = loaded(&mut target, &lib.to_string());
    assert_eq!(library_brushes(&target, &library), ["Wide Nib"]);
}

/// A brush that only the stroke in a style's pattern tile uses is saved with the style, by the save
/// and by a document loaded as a library, and comes along with it in the same undo step.
#[test]
fn a_pattern_tile_brush_comes_with_its_style() {
    let mut source = session();
    nib(&mut source, "Wide Nib", 28.0);
    nib(&mut source, "Unused Nib", 9.0);
    tiled_style(&mut source, "Hatched", "Hatch", "Wide Nib");
    let data = saved(&mut source, &["Hatched"]);

    let mut target = session();
    let library = loaded(&mut target, &data);
    assert_eq!(library_brushes(&target, &library), ["Wide Nib"]);
    let file = vectorcraft_format::base64_encode(&vectorcraft_format::save_file(doc(&source)));
    let from_doc = run(&mut target, "graphicStyle.loadLibrary", json!({"dataBase64": file, "name": "hatch.vectorcraft"}));
    assert_eq!(library_brushes(&target, from_doc["library"].as_str().unwrap()), ["Wide Nib"]);

    let undo = undo_len(&target);
    let r = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!((&r["added"], r.get("warning")), (&json!(["Hatched"]), None));
    assert_eq!(tile_brush(&target, "Hatched"), ("Hatch".to_string(), Some("Wide Nib".to_string())));
    assert_eq!(brush(&target, "Wide Nib"), brush(&source, "Wide Nib"));
    assert_eq!(undo_len(&target), undo + 1);
    run(&mut target, "edit.undo", json!({}));
    assert!(brush(&target, "Wide Nib").is_none() && doc(&target).pattern("Hatch").is_none());
}

/// A tile brush whose name another brush of the document has comes in under a number, and the tile
/// that comes in draws with it; a style of the document whose tile uses the other brush is not
/// taken for the library's.
#[test]
fn a_pattern_tile_brush_whose_name_is_taken_gets_a_number_in_the_tile() {
    let mut source = session();
    nib(&mut source, "Wide Nib", 28.0);
    tiled_style(&mut source, "Hatched", "Hatch", "Wide Nib");
    let data = saved(&mut source, &["Hatched"]);

    let mut target = session();
    nib(&mut target, "Wide Nib", 4.0);
    tiled_style(&mut target, "Hatched", "Hatch", "Wide Nib");
    let own = brush(&target, "Wide Nib");
    let library = loaded(&mut target, &data);
    let r = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!((&r["added"], &r["existing"]), (&json!(["Hatched 2"]), &json!([])));
    assert_eq!(tile_brush(&target, "Hatched 2"), ("Hatch 2".to_string(), Some("Wide Nib 2".to_string())));
    assert_eq!(tile_brush(&target, "Hatched"), ("Hatch".to_string(), Some("Wide Nib".to_string())));
    assert_eq!(brush(&target, "Wide Nib"), own);
    assert_eq!(brush(&target, "Wide Nib 2").map(|b| b.kind), brush(&source, "Wide Nib").map(|b| b.kind));

    let undo = undo_len(&target);
    let again = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!((&again["existing"], &again["added"]), (&json!(["Hatched 2"]), &json!([])), "the numbered tile brush is the library's");
    assert_eq!(undo_len(&target), undo);
    assert!(brush(&target, "Wide Nib 3").is_none() && doc(&target).pattern("Hatch 3").is_none());
}

#[test]
fn a_pattern_tiles_retained_shaper_brush_is_renamed_on_collision() {
    let mut source = session();
    nib(&mut source, "Nib", 28.0);
    tiled_style(&mut source, "Hatched", "Hatch", "Nib");
    source
        .edit("Retained edge look", |d, _| {
            let tile = Arc::make_mut(&mut d.pattern_mut("Hatch").unwrap().art[0]);
            let appearance = std::mem::take(&mut tile.appearance);
            let mut spec = vectorcraft_doc::shaper::ShaperSpec::default();
            spec.edges.push(EdgeEdit {
                source: 0,
                sides: [vec![], vec![]],
                anchor: craft_geom::Point::ZERO,
                erase: false,
                paint: Some((*appearance).clone()),
            });
            tile.extras_mut().shaper = Some(Box::new(spec));
            Ok(())
        })
        .unwrap();
    let data = saved(&mut source, &["Hatched"]);

    let mut target = session();
    nib(&mut target, "Nib", 4.0);
    let library = loaded(&mut target, &data);
    assert_eq!(library_brushes(&target, &library), ["Nib"]);
    run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    let tile = &doc(&target).pattern("Hatch").unwrap().art[0];
    let spec = tile.extras().shaper.as_deref().unwrap();
    let stroke = spec.edges[0].paint.as_ref().unwrap().stroke().unwrap();
    let imported_name = stroke.brush.as_deref().unwrap();
    assert_ne!(imported_name, "Nib");
    assert_eq!(brush(&target, imported_name).map(|b| b.kind), brush(&source, "Nib").map(|b| b.kind));
}

/// A style whose tile brush is missing is added with the missing brush warning, and adding it from
/// a library that holds the brush restores the brush under the tile's name in one step.
#[test]
fn a_missing_pattern_tile_brush_is_named_and_then_restored() {
    let mut source = session();
    nib(&mut source, "Wide Nib", 28.0);
    tiled_style(&mut source, "Hatched", "Hatch", "Wide Nib");
    let data = saved(&mut source, &["Hatched"]);
    let mut old: Value = serde_json::from_str(&data).unwrap();
    assert!(old.as_object_mut().unwrap().remove("brushes").is_some());

    let mut target = session();
    let library = loaded(&mut target, &old.to_string());
    let r = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!(r["added"], json!(["Hatched"]));
    assert_eq!(r["warningDetails"], json!(["The brush `Wide Nib` is missing, so the strokes that use it are drawn without it"]));
    let existing = doc(&target).graphic_style("Hatched").unwrap().clone();

    let library = loaded(&mut target, &data);
    let undo = undo_len(&target);
    let again = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!((&again["existing"], &again["added"], again.get("warning")), (&json!(["Hatched"]), &json!([]), None));
    assert_eq!(doc(&target).graphic_style("Hatched"), Some(&existing));
    assert_eq!(brush(&target, "Wide Nib"), brush(&source, "Wide Nib"));
    assert_eq!(undo_len(&target), undo + 1);
}

/// [`tiled_style`] "Hatched" with pattern "Hatch" and brush "Nib", and graphic style "Layered", filled with pattern
/// "Outer" whose tile is painted with "Hatch".
fn layered_style(s: &mut Session) {
    tiled_style(s, "Hatched", "Hatch", "Nib");
    let id = rect(s);
    s.edit("Pattern", |d, _| {
        let fill = |name: &str| Paint::Pattern { pattern: name.into(), xf: Default::default() };
        let look = Appearance::basic(fill("Hatch"), Paint::None, 1.0);
        let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), look);
        d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 60.0, 60.0), ..PatternDef::new("Outer", vec![Arc::new(square)]) });
        d.node_mut(id).unwrap().appearance.set_fill(fill("Outer"));
        Ok(())
    })
    .unwrap();
    run(s, "graphicStyle.new", json!({"name": "Layered", "id": id.0}));
}

/// A library style fills with a pattern whose tile is painted with a pattern whose tile strokes use a brush. The brush
/// comes along with both patterns, and a document that has the style without the brush gets the brush back in one step.
#[test]
fn a_brush_in_a_tile_that_a_library_tile_is_painted_with_comes_along_and_is_restored() {
    let mut source = session();
    nib(&mut source, "Nib", 28.0);
    layered_style(&mut source);
    let file = run(&mut source, "document.serialize", json!({}))["dataBase64"].clone();
    for (has_style, list, patterns) in [(false, "added", ["Outer", "Hatch"]), (true, "existing", ["Hatch", "Outer"])] {
        let mut target = session();
        if has_style {
            layered_style(&mut target);
        }
        assert!(brush(&target, "Nib").is_none());
        let loaded = run(&mut target, "graphicStyle.loadLibrary", json!({"dataBase64": file, "name": "inks.vectorcraft"}));
        let undo = undo_len(&target);
        let r = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": loaded["library"], "names": ["Layered"]}));
        assert_eq!((&r[list], r.get("warning")), (&json!(["Layered"]), None), "{r}");
        assert_eq!(doc(&target).patterns.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), patterns);
        assert_eq!(brush(&target, "Nib"), brush(&source, "Nib"), "{r}");
        assert_eq!(undo_len(&target), undo + 1, "{r}");
    }
}

/// A new style's direct stroke shares the brush restored for a later new style's matching tile.
#[test]
fn a_direct_stroke_shares_the_brush_restored_for_a_later_styles_tile() {
    let mut source = session();
    nib(&mut source, "Nib", 28.0);
    brushed_style(&mut source, "Inked", "Nib");
    tiled_style(&mut source, "Hatched", "Hatch", "Nib");
    let data = saved(&mut source, &["Inked", "Hatched"]);

    let mut target = session();
    tiled_style(&mut target, "Existing Hatch", "Hatch", "Nib");
    assert!(brush(&target, "Nib").is_none());
    let library = loaded(&mut target, &data);
    let added = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library, "names": ["Inked", "Hatched"]}));

    assert_eq!(added["added"], json!(["Inked", "Hatched"]));
    assert_eq!(style_brush(&target, "Inked").as_deref(), Some("Nib"));
    assert_eq!(tile_brush(&target, "Hatched"), ("Hatch".to_string(), Some("Nib".to_string())));
    assert_eq!(brush(&target, "Nib"), brush(&source, "Nib"));
    assert!(brush(&target, "Nib 2").is_none());
}

/// Of two matching tiles, the one that has its brush is used, so nothing is restored for the strokes
/// that name the other's missing brush.
#[test]
fn a_matching_tile_that_has_its_brush_is_used_before_one_that_lacks_it() {
    let mut source = session();
    nib(&mut source, "Nib", 28.0);
    tiled_style(&mut source, "Hatched", "Hatch", "Nib");
    let data = saved(&mut source, &["Hatched"]);

    let mut target = session();
    tiled_style(&mut target, "Lacking", "Hatch", "Nib");
    nib(&mut target, "Nib 2", 28.0);
    tiled_style(&mut target, "Whole", "Hatch 2", "Nib 2");
    let library = loaded(&mut target, &data);
    let added = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!(added["added"], json!(["Hatched"]));
    assert_eq!(tile_brush(&target, "Hatched"), ("Hatch 2".to_string(), Some("Nib 2".to_string())));
    assert!(brush(&target, "Nib").is_none());
}

/// A brush named only by a Shaper look that is never drawn (a face's, or an edge's that a later edit
/// replaced or erased) doesn't stop the save, give the missing brush warning or keep the tile from
/// matching the library's.
#[test]
fn a_tiles_undrawn_shaper_strokes_need_no_brush() {
    let mut source = session();
    nib(&mut source, "Nib", 28.0);
    tiled_style(&mut source, "Hatched", "Hatch", "Nib");
    source
        .edit("Shaper", |d, _| {
            let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
            stroke.brush = Some("Absent Nib".into());
            let look = Some(Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() });
            let face = FaceEdit {
                selector: FaceSelector { sources: vec![0], anchor: Point::ZERO },
                erase: false,
                erase_edges: false,
                paint_source: None,
                merge: None,
                paint: look.clone(),
            };
            let replaced = EdgeEdit { source: 0, sides: [vec![], vec![]], anchor: Point::ZERO, erase: false, paint: look.clone() };
            let last = EdgeEdit { paint: Some(Appearance::default()), ..replaced.clone() };
            let erased = EdgeEdit { source: 1, erase: true, paint: look, ..replaced.clone() };
            let tile = Arc::make_mut(&mut d.pattern_mut("Hatch").unwrap().art[0]);
            tile.extras_mut().shaper = Some(Box::new(ShaperSpec { faces: vec![face], edges: vec![replaced, last, erased] }));
            Ok(())
        })
        .unwrap();
    let data = saved(&mut source, &["Hatched"]);

    let mut target = session();
    let library = loaded(&mut target, &data);
    assert_eq!(library_brushes(&target, &library), ["Nib"]);
    let added = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!((&added["added"], added.get("warning")), (&json!(["Hatched"]), None));

    // Nor does the name such a look has count when the style is added again.
    target
        .edit("Rename", |d, _| {
            let tile = Arc::make_mut(&mut d.pattern_mut("Hatch").unwrap().art[0]);
            let mut extras = tile.extras_mut();
            for item in &mut extras.shaper.as_mut().unwrap().faces[0].paint.as_mut().unwrap().items {
                if let AppearanceItem::Stroke(stroke) = item {
                    stroke.brush = Some("Other Nib".into());
                }
            }
            Ok(())
        })
        .unwrap();
    let again = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library}));
    assert_eq!((&again["existing"], &again["added"]), (&json!(["Hatched"]), &json!([])));
}

/// A tile that names a brush the library doesn't hold reuses the document's brush by name.
#[test]
fn a_tile_brush_without_a_library_definition_matches_by_name() {
    let mut source = session();
    nib(&mut source, "Wide Nib", 28.0);
    nib(&mut source, "Twin Nib", 28.0);
    tiled_style(&mut source, "Hatched", "Hatch", "Wide Nib");
    brushed_style(&mut source, "Inked", "Twin Nib");
    let mut data: Value = serde_json::from_str(&saved(&mut source, &["Hatched", "Inked"])).unwrap();
    data["brushes"].as_array_mut().unwrap().retain(|b| b["name"] != "Wide Nib");

    let mut target = session();
    nib(&mut target, "Wide Nib", 28.0);
    let library = loaded(&mut target, &data.to_string());
    assert_eq!(library_brushes(&target, &library), ["Twin Nib"]);
    let added = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library, "name": "Hatched"}));
    assert_eq!(added["added"], json!(["Hatched"]));
    assert_eq!(tile_brush(&target, "Hatched"), ("Hatch".to_string(), Some("Wide Nib".to_string())));

    let undo = undo_len(&target);
    let again = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library, "name": "Hatched"}));
    assert_eq!((&again["existing"], &again["added"]), (&json!(["Hatched"]), &json!([])));
    assert_eq!(undo_len(&target), undo);
    assert!(doc(&target).pattern("Hatch 2").is_none());
}

/// Reusing a style with a document-only pattern leaves its missing tile brush missing.
#[test]
fn a_document_only_pattern_does_not_restore_a_tile_brush() {
    let mut source = session();
    nib(&mut source, "Wide Nib", 28.0);
    tiled_style(&mut source, "Hatched", "Hatch", "Wide Nib");
    brushed_style(&mut source, "Inked", "Wide Nib");
    let mut data: Value = serde_json::from_str(&saved(&mut source, &["Hatched", "Inked"])).unwrap();
    assert!(data.as_object_mut().unwrap().remove("patterns").is_some());

    let mut target = session();
    tiled_style(&mut target, "Hatched", "Hatch", "Wide Nib");
    let library = loaded(&mut target, &data.to_string());
    assert_eq!(library_brushes(&target, &library), ["Wide Nib"]);
    let undo = undo_len(&target);
    let added = run(&mut target, "graphicStyle.addFromLibrary", json!({"library": library, "name": "Hatched"}));
    assert_eq!((&added["existing"], &added["added"]), (&json!(["Hatched"]), &json!([])));
    assert_eq!(added["warningDetails"], json!(["The brush `Wide Nib` is missing, so the strokes that use it are drawn without it"]));
    assert_eq!(tile_brush(&target, "Hatched"), ("Hatch".to_string(), Some("Wide Nib".to_string())));
    assert!(brush(&target, "Wide Nib").is_none());
    assert_eq!(undo_len(&target), undo);
}

/// A tile brush a library can't hold stops the save, which names the style whose tile uses it, and
/// so does a tile brush the document doesn't have.
#[test]
fn a_pattern_tile_brush_a_library_cannot_hold_stops_the_save() {
    let mut source = session();
    let art = rect(&mut source);
    run(&mut source, "brush.apply", json!({"ids": [art.0], "name": "3 pt. Round"}));
    run(&mut source, "brush.new", json!({"type": "art", "name": "Rich", "ids": [art.0]}));
    tiled_style(&mut source, "Richly", "Hatch", "Rich");
    let error = source.execute("graphicStyle.saveLibrary", &json!({"names": ["Richly"]})).unwrap_err().to_string();
    assert!(error.contains("`Richly` uses brush `Rich`"), "{error}");

    tiled_style(&mut source, "Lettered", "Letters", "Absent Nib");
    let error = source.execute("graphicStyle.saveLibrary", &json!({"names": ["Lettered"]})).unwrap_err().to_string();
    assert!(error.contains("`Lettered` uses pattern tile `Letters` with missing brush `Absent Nib`"), "{error}");
}

/// A 3D effect that shows symbol `Mark`, and one whose material uses a stored image.
fn effects_with_resources() -> [Effect; 2] {
    let effect = |params| Effect { id: "threeD.extrude".into(), params, visible: true };
    let textured = json!({"render": {"mode": "rendered"}, "material": {"maps": {"baseColor": {"key": "grain.png"}}}});
    [effect(json!({"graphics": [{"symbol": "Mark"}]})), effect(textured)]
}

/// A swatch, a pattern, a placed file's brush, a symbol or an image that a tile's object, its Shaper
/// recipe or its graph uses stops the save, which names the style and the tile.
#[test]
fn a_pattern_tile_that_uses_other_resources_stops_the_save() {
    let stroke = |paint: Paint| StrokeLayer::new(paint, 1.0);
    let look = |stroke: StrokeLayer| Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() };
    let linked = Paint::Solid { color: Color::BLACK, swatch: Some("Tone".into()), tint: 1.0 };
    let stops = vec![GradientStop::new(0.0, Color::WHITE), GradientStop { swatch: Some("Tone".into()), ..GradientStop::new(1.0, Color::BLACK) }];
    let faded = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let patterned = Paint::Pattern { pattern: "Dots".into(), xf: Default::default() };
    let mut placed = stroke(Paint::solid(Color::BLACK));
    (placed.brush, placed.brush_placement) = (Some("Nib".into()), Some("placed.ai".into()));

    let mut looks = vec![
        ("a swatch", look(stroke(linked.clone()))),
        ("a gradient stop's swatch", look(stroke(faded))),
        ("a pattern", look(stroke(patterned))),
        ("a placed file's brush", look(placed)),
    ];
    for (used, effect) in ["a symbol", "an image"].into_iter().zip(effects_with_resources()) {
        looks.push((used, Appearance { effects: vec![effect], ..look(stroke(Paint::solid(Color::BLACK))) }));
    }
    let face = |paint| FaceEdit {
        selector: FaceSelector { sources: vec![0], anchor: Point::ZERO },
        erase: false,
        erase_edges: false,
        paint_source: None,
        merge: None,
        paint: Some(paint),
    };
    let edge = |paint| EdgeEdit { source: 0, sides: [vec![], vec![]], anchor: Point::ZERO, erase: false, paint: Some(paint) };
    let save = |change: &dyn Fn(&mut Node)| {
        let mut s = session();
        nib(&mut s, "Nib", 28.0);
        tiled_style(&mut s, "Hatched", "Hatch", "Nib");
        s.edit("Tile", |d, _| {
            change(Arc::make_mut(&mut d.pattern_mut("Hatch").unwrap().art[0]));
            Ok(())
        })
        .unwrap();
        s.execute("graphicStyle.saveLibrary", &json!({"names": ["Hatched"]})).map_err(|e| e.to_string())
    };
    let refused = |used: &str, place: &str, change: &dyn Fn(&mut Node)| {
        let error = save(change).expect_err(&format!("{used} in {place}"));
        assert!(error.contains("`Hatched` uses pattern tile `Hatch` with artwork the library cannot keep"), "{used} in {place}: {error}");
    };
    let recipe = |faces, edges| Some(Box::new(ShaperSpec { faces, edges }));
    for (used, look) in &looks {
        refused(used, "an object", &|n| *n.appearance = look.clone());
        refused(used, "a face edit", &|n| n.extras_mut().shaper = recipe(vec![face(look.clone())], vec![]));
        refused(used, "an edge edit", &|n| n.extras_mut().shaper = recipe(vec![], vec![edge(look.clone())]));
    }
    let graph = |fill: Paint| {
        let series_paints = vec![SeriesPaint { fill: Some(fill), ..Default::default() }];
        Some(Box::new(GraphSpec { series_paints, ..Default::default() }))
    };
    refused("a swatch", "a graph series", &|n| n.extras_mut().graph = graph(linked.clone()));

    // The same places keep a plain look and a brush the library holds.
    let mut brushed = stroke(Paint::solid(Color::BLACK));
    brushed.brush = Some("Nib".into());
    save(&|n| {
        let mut extras = n.extras_mut();
        extras.shaper = recipe(vec![face(look(brushed.clone()))], vec![edge(look(brushed.clone()))]);
        extras.graph = graph(Paint::solid(Color::BLACK));
    })
    .unwrap();
}

/// Brush art whose 3D effect shows a symbol or an image can't be held, and stops the save.
#[test]
fn a_brush_whose_effects_use_other_resources_stops_the_save() {
    for effect in effects_with_resources() {
        let mut s = session();
        let art = rect(&mut s);
        run(&mut s, "brush.new", json!({"type": "art", "name": "Slab", "ids": [art.0]}));
        brushed_style(&mut s, "Slabbed", "Slab");
        saved(&mut s, &["Slabbed"]);
        s.edit("Brush", |d, _| {
            let mut brushes = vectorcraft_brush::library(d);
            brushes.iter_mut().find(|b| b.name == "Slab").unwrap().art_mut()[0].appearance.effects.push(effect.clone());
            vectorcraft_brush::store(d, &brushes);
            Ok(())
        })
        .unwrap();
        let error = s.execute("graphicStyle.saveLibrary", &json!({"names": ["Slabbed"]})).unwrap_err().to_string();
        assert!(error.contains("`Slabbed` uses brush `Slab`"), "{}: {error}", effect.params);
    }
}
