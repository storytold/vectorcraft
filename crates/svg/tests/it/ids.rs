//! Object IDs: names survive the round trip (Layer Names), Minimal writes only referenced ids,
//! Unique ids never collide, and other apps' label attributes become object names.

use std::collections::HashSet;

use craft_geom::{Rect, shapes};
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::repeater::BoundaryDistortion;
use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeId, NodeKind, RepeatKind, RepeatSpec};
use vectorcraft_svg::{ExportOptions, ObjectIds, Styling, export, import};

/// A document with a named rectangle, an unnamed gradient-filled one and a second layer.
fn doc(title: &str, shift: f64) -> Document {
    let mut d = Document::new(200.0, 200.0);
    d.title = title.into();
    let l = d.layers[0].id;
    let mut a = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0 + shift, 10.0, 60.0, 60.0)), Appearance::default_art());
    a.name = Some("Logo mark (v2)".into());
    d.insert(Some(l), usize::MAX, a).unwrap();
    let g = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let b = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(80.0, 10.0, 120.0, 60.0)), Appearance::basic(g, Paint::None, 0.0));
    d.insert(Some(l), usize::MAX, b).unwrap();
    d.add_layer(Some("Top & Front"));
    let top = d.layers[1].id;
    let c = Node::path(
        d.alloc_id(),
        shapes::ellipse(Rect::new(0.0, 100.0, 50.0, 150.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
    );
    d.insert(Some(top), usize::MAX, c).unwrap();
    d
}

/// Every `id="…"` value.
fn ids(svg: &str) -> Vec<String> {
    svg.split(" id=\"").skip(1).map(|s| s[..s.find('"').unwrap()].to_string()).collect()
}

fn names(d: &Document) -> Vec<String> {
    let mut v = vec![];
    d.walk(|n| v.extend(n.name.clone()));
    v
}

/// A clip group with a named, unpainted clipping path above the art it clips is written as the one
/// with the clipping path below that art, whatever ids it gives objects.
#[test]
fn a_named_clipping_path_above_its_art_is_written_the_same() {
    let mut above = Document::new(200.0, 200.0);
    let mut clip =
        Node::path(above.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
    clip.name = Some("Window".into());
    let art = Node::path(above.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)), Appearance::default_art());
    let mut group = Node::group(above.alloc_id(), vec![clip.into(), art.into()]);
    group.set_clips(true);
    above.insert(above.default_layer(), usize::MAX, group).unwrap();
    above.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
    assert_eq!(above.layers[0].children().unwrap()[0].clipping_path_index(), Some(1));
    let mut below = above.clone();
    below.put_clipping_paths(vectorcraft_doc::ClippingPathAt::First);
    for object_ids in [ObjectIds::LayerNames, ObjectIds::Minimal, ObjectIds::Unique] {
        let opts = ExportOptions { object_ids, ..Default::default() };
        assert!(export(&below, &opts).contains("<clipPath"));
        assert_eq!(export(&above, &opts), export(&below, &opts), "{object_ids:?}");
    }
}

#[test]
fn layer_names_round_trip_exactly() {
    let d = doc("a", 0.0);
    let s = export(&d, &ExportOptions::default());
    assert!(s.contains("id=\"Layer_1\" data-name=\"Layer 1\""), "{s}");
    assert!(s.contains("data-name=\"Top &amp; Front\""), "{s}");
    let back = import(&s).unwrap();
    assert_eq!(back.layers.iter().map(|l| l.name.clone().unwrap()).collect::<Vec<_>>(), ["Layer 1", "Top & Front"]);
    assert!(names(&back).contains(&"Logo mark (v2)".to_string()), "{:?}", names(&back));
    // An id that is the name already gets no data-name.
    let mut d = Document::new(10.0, 10.0);
    std::sync::Arc::make_mut(&mut d.layers[0]).name = Some("Layer_1".into());
    let s = export(&d, &ExportOptions::default());
    assert!(s.contains("<g id=\"Layer_1\">"), "{s}");
}

#[test]
fn minimal_writes_only_referenced_ids() {
    let s = export(&doc("a", 0.0), &ExportOptions { object_ids: ObjectIds::Minimal, ..Default::default() });
    let ids = ids(&s);
    assert!(!ids.is_empty(), "the gradient keeps its id");
    for id in &ids {
        assert!(s.contains(&format!("#{id})")) || s.contains(&format!("\"#{id}\"")), "`{id}` is never referenced:\n{s}");
    }
    assert!(!s.contains("data-name"));
}

#[test]
fn unique_ids_never_collide() {
    let opts = ExportOptions { object_ids: ObjectIds::Unique, styling: Styling::InternalCss, ..Default::default() };
    let a = export(&doc("a", 0.0), &opts);
    let b = export(&doc("b", 5.0), &opts);
    let (ia, ib) = (ids(&a), ids(&b));
    assert_eq!(ia.len(), ia.iter().collect::<HashSet<_>>().len(), "unique within a document");
    assert!(ia.iter().all(|i| !ib.contains(i)), "{ia:?} vs {ib:?}");
    // CSS class names are page-global too.
    let classes = |s: &str| s.split("class=\"").skip(1).map(|s| s[..s.find('"').unwrap()].to_string()).collect::<HashSet<_>>();
    assert!(classes(&a).is_disjoint(&classes(&b)));
    // The same document gets the same ids, and the names still come back.
    assert_eq!(a, export(&doc("a", 0.0), &opts));
    let back = import(&a).unwrap();
    assert_eq!(back.layers[0].name.as_deref(), Some("Layer 1"));
    assert!(names(&back).contains(&"Logo mark (v2)".to_string()));
}

/// The copies of a named object with an effect, in a repeat, each get an id made from the name.
#[test]
fn copies_of_a_repeated_object_with_effects_have_ids_of_their_own() {
    let offset = Effect { id: "path.offsetPath".into(), params: serde_json::json!({"offset": 3}), visible: true };
    let mut tile = Node::path(NodeId(100), shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0)), Appearance::default_art());
    tile.name = Some("Tile".into());
    tile.appearance.effects.push(offset.clone());
    let tile = std::sync::Arc::new(tile);
    let boundary = Node::path(NodeId(101), shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 90.0)), Appearance::default_art());
    let mut distorted = RepeatSpec::repeater(vec![tile.clone()], std::sync::Arc::new(boundary));
    let RepeatKind::Repeater(spec) = &mut distorted.kind else { panic!("a Repeater") };
    spec.distorted = true;
    spec.boundary_distortion = Some(Box::new(BoundaryDistortion { outline: None, effects: vec![offset] }));
    let cases = [
        ("grid", RepeatSpec::grid(vec![tile.clone()], 5.0, 5.0)),
        ("radial", RepeatSpec::radial(vec![tile], 5, Some(60.0))),
        ("Repeater", distorted),
    ];
    for (what, spec) in cases {
        let mut d = Document::new(200.0, 200.0);
        let l = d.layers[0].id;
        d.insert(Some(l), 0, Node::new(NodeId(102), NodeKind::Repeat(spec))).unwrap();
        let s = export(&d, &ExportOptions::default());
        let ids = ids(&s);
        assert_eq!(ids.len(), ids.iter().collect::<HashSet<_>>().len(), "{what}: {ids:?}");
        assert!(ids.contains(&"Tile".to_string()) && ids.contains(&"Tile-2".to_string()), "{what}: {ids:?}");
    }
}

/// Generated def ids count up from 1 and step over numbers an object name already took, also
/// when thousands of them are written.
#[test]
fn generated_ids_count_up_past_taken_names() {
    let mut d = Document::new(200.0, 200.0);
    let l = d.layers[0].id;
    for name in ["linear-gradient-2", "linear-gradient-4"] {
        let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default_art());
        n.name = Some(name.into());
        d.insert(Some(l), usize::MAX, n).unwrap();
    }
    let count = 3000;
    for i in 0..count {
        let stops = vec![
            GradientStop::new(0.0, Color::rgb((i % 50) as f32 / 255.0, (i / 50) as f32 / 255.0, 0.0)),
            GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0)),
        ];
        let g = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)), Appearance::basic(g, Paint::None, 0.0));
        d.insert(Some(l), usize::MAX, n).unwrap();
    }
    for object_ids in [ObjectIds::LayerNames, ObjectIds::Unique] {
        let s = export(&d, &ExportOptions { object_ids, ..Default::default() });
        let all = ids(&s);
        assert_eq!(all.len(), all.iter().collect::<HashSet<_>>().len(), "unique ids");
        let prefix = all.iter().find_map(|i| i.find("Layer_1").map(|at| i[..at].to_string())).unwrap();
        let numbers: Vec<usize> =
            all.iter().filter_map(|i| i.strip_prefix(&format!("{prefix}linear-gradient-"))).map(|n| n.parse().unwrap()).collect();
        assert_eq!(numbers.len(), count + 2, "the two named objects and every gradient");
        let mut gradients: Vec<usize> = numbers.into_iter().filter(|n| *n != 2 && *n != 4).collect();
        gradients.sort_unstable();
        let want: Vec<usize> = [1, 3].into_iter().chain(5..count + 3).collect();
        assert_eq!(gradients, want);
    }
}

#[test]
fn label_attributes_name_objects() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape" xmlns:serif="http://www.serif.com/" width="100" height="100">
        <g id="layer1" inkscape:label="Background">
            <rect id="r1" data-name="Sky box" x="0" y="0" width="10" height="10"/>
            <rect id="r2" serif:id="Sun disc" x="20" y="0" width="10" height="10"/>
            <rect id="r3" aria-label="Badge" x="40" y="0" width="10" height="10"/>
            <rect id="plain" x="60" y="0" width="10" height="10"/>
        </g>
    </svg>"##;
    let d = import(svg).unwrap();
    assert_eq!(d.layers[0].name.as_deref(), Some("Background"));
    assert_eq!(names(&d), ["Background", "Sky box", "Sun disc", "Badge", "plain"]);
}

#[test]
fn unique_ids_differ_when_only_gradient_stops_differ() {
    let make_doc = |stop_color: Color| {
        let mut d = Document::new(200.0, 200.0);
        d.title = "Identical Structure".into();
        let l = d.layers[0].id;
        let stops = vec![GradientStop::new(0.0, stop_color), GradientStop::new(1.0, Color::rgb(0.0, 0.0, 1.0))];
        let g = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
        let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)), Appearance::basic(g, Paint::None, 0.0));
        d.insert(Some(l), usize::MAX, n).unwrap();
        d
    };

    let opts = ExportOptions { object_ids: ObjectIds::Unique, ..Default::default() };
    let svg1 = export(&make_doc(Color::rgb(1.0, 0.0, 0.0)), &opts);
    let svg2 = export(&make_doc(Color::rgb(0.0, 1.0, 0.0)), &opts);

    let ids1 = ids(&svg1);
    let ids2 = ids(&svg2);
    assert!(!ids1.is_empty() && !ids2.is_empty());
    assert!(ids1.iter().all(|id| !ids2.contains(id)), "IDs must not collide: {ids1:?} vs {ids2:?}");
}

/// Ruler guides on each layer, named as a layer and an object above them are, with a URL, are not
/// written: the SVG is the same as without them, with every kind of object id.
#[test]
fn ruler_guides_are_not_written_and_take_no_id() {
    let plain = doc("a", 0.0);
    let mut guided = plain.clone();
    for (i, (l, name)) in [(guided.layers[0].id, "Top & Front"), (guided.layers[1].id, "Logo mark (v2)")].into_iter().enumerate() {
        let mut g = Node::new(guided.alloc_id(), vectorcraft_doc::NodeKind::RulerGuide { vertical: i == 0, pos: 30.0, angle: 0.0, artboard: None });
        g.name = Some(name.into());
        g.edit_attrs(|a| a.url = "https://example.com/".into());
        guided.insert(Some(l), usize::MAX, g).unwrap();
    }
    for object_ids in [ObjectIds::LayerNames, ObjectIds::Minimal, ObjectIds::Unique] {
        let opts = ExportOptions { object_ids, ..Default::default() };
        assert_eq!(export(&guided, &opts), export(&plain, &opts), "{object_ids:?}");
    }
}

/// Some objects are written as several elements with the same object behind them: the pieces of a
/// bent image, the parts an effect makes. An id must be unique in a document, so the first element
/// has it. One of the others that has the name itself gets an id of its own, so it keeps the name.
#[test]
fn an_object_written_in_several_elements_has_its_id_once() {
    use craft_geom::Affine;
    use vectorcraft_doc::{ImageBlob, ImageObject, NodeKind};
    let white =
        craft_image_codecs::Image::from_raw(1, 1, craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, vec![255]).unwrap();
    let png = craft_image_codecs::encode(&white, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    for masked in [false, true] {
        let mut d = doc("a", 0.0);
        d.images.insert("pic".into(), ImageBlob::png(png.clone()));
        let im =
            ImageObject { key: "pic".into(), width: 1, height: 1, xf: Affine::scale(50.0), link: None, placement: Default::default(), pixels: None };
        let mut photo = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im.clone())));
        photo.name = Some("Photo".into());
        let bent = vectorcraft_doc::live::mesh_warp_image(&photo, &im, &|p| p, 3, false, masked);
        let layer = d.layers[0].id;
        d.insert(Some(layer), usize::MAX, bent).unwrap();
        let s = export(&d, &ExportOptions::default());
        let found = ids(&s);
        assert_eq!(found.iter().filter(|id| *id == "Photo").count(), 1, "masked {masked}: {s}");
        assert_eq!(found.len(), found.iter().collect::<HashSet<_>>().len(), "masked {masked}: {found:?}");
        assert_eq!(names(&import(&s).unwrap()).iter().filter(|n| *n == "Photo").count(), 1, "masked {masked}: the image, not each piece");
    }

    // Parts that are copies of the object, name included.
    let mut d = doc("a", 0.0);
    let mark = d.layers[0].children().unwrap()[0].clone();
    let layer = d.layers[0].id;
    let pair = Node::group(d.alloc_id(), vec![mark.clone(), mark]);
    d.insert(Some(layer), 0, pair).unwrap();
    let s = export(&d, &ExportOptions::default());
    let found = ids(&s);
    assert_eq!(found.len(), found.iter().collect::<HashSet<_>>().len(), "{found:?}");
    assert_eq!(names(&import(&s).unwrap()).iter().filter(|n| *n == "Logo mark (v2)").count(), 3, "{s}");
}
