use serde_json::json;
use vectorcraft_doc::NodeKind;
use vectorcraft_render::effects;

use crate::{NodeId, Session};

include!("../../tests/support/cmd/effectcmd/tests.rs");

/// Discarding an expansion takes out the pattern of a placed file that joined, along with the warning about
/// the blend in it, so that both come back when the art expands again. A pattern that stays keeps the warning.
#[test]
fn the_random_blend_warning_goes_with_the_resources_that_joined() {
    use std::sync::Arc;

    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, Document, Effect, Node, PatternDef};

    let square = |id: u64, x: f64, paint: Paint| {
        Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 2.0, x + 2.0, 4.0)), Appearance::basic(paint, Paint::None, 0.0))
    };
    let key = |id: u64, x: f64| {
        let mut n = square(id, x, Paint::solid(Color::BLACK));
        n.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 3, "random": true}), visible: true });
        Arc::new(n)
    };
    let spec = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
    let mut blend = Node::new(NodeId(22), NodeKind::Blend { children: vec![key(20, 1.0), key(21, 9.0)], spec: Box::new(spec) });
    // The adjustment keeps the blend live as it joins.
    blend.appearance.effects.push(Effect { id: "adjust.hueSaturation".into(), params: json!({"hue": 120}), visible: true });
    let mut file = Document::new(100.0, 100.0);
    file.patterns.push(PatternDef::new("Tile", vec![Arc::new(blend)]));
    file.raise_next_id(23);

    // Whether the pattern is in the document, and whether the warning is due.
    let state = |d: &Document, raster: &super::RasterBudget| (d.pattern("Tile").is_some(), raster.random_blend_refused);
    let join = |d: &mut Document, raster: &mut super::RasterBudget| {
        let mut art = Node::group(NodeId(30), vec![Arc::new(square(31, 0.0, vectorcraft_doc::pattern::pattern_paint("Tile")))]);
        assert!(super::join_file_resources(d, &mut file.clone(), &mut art, raster));
    };
    for rolls_back in [true, false] {
        let mut d = Document::new(100.0, 100.0);
        let mut raster = super::RasterBudget::new();
        let unexpanded = super::Unexpanded::of(&d, rolls_back, true, &raster);
        join(&mut d, &mut raster);
        assert_eq!(state(&d, &raster), (true, true), "joined, rolls back: {rolls_back}");
        // An image made for the art lost a blend mode, which goes with the image.
        raster.blends_lost = true;
        unexpanded.restore(&mut d, &mut raster);
        assert!(!raster.blends_lost, "rolls back: {rolls_back}");
        assert_eq!(state(&d, &raster), (!rolls_back, !rolls_back), "discarded, rolls back: {rolls_back}");
        join(&mut d, &mut raster);
        assert_eq!(state(&d, &raster), (true, true), "joined again, rolls back: {rolls_back}");
    }
}

/// Two members of a group whose files both name the pattern `Tile`, which only the second file has: the
/// group's art is not in the document yet when the second file joins, and its pattern does not fill the
/// name that the first member shows nothing for. Once the first expansion is discarded, the name is free.
#[test]
fn a_member_that_expands_later_does_not_fill_the_names_of_an_earlier_one() {
    use std::sync::Arc;

    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, Node, PatternDef, pattern::pattern_paint};

    let square =
        |id: u64, paint: Paint| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 2.0, 2.0)), Appearance::basic(paint, Paint::None, 0.0));
    let lacks = Document::new(100.0, 100.0);
    let mut has = Document::new(100.0, 100.0);
    has.patterns.push(PatternDef::new("Tile", vec![Arc::new(square(20, Paint::solid(Color::BLACK)))]));
    // The pattern that the member of `file` names once the file's resources have joined.
    let join = |d: &mut Document, file: &Document, raster: &mut super::RasterBudget| {
        let mut art = Node::group(NodeId(30), vec![Arc::new(square(31, pattern_paint("Tile")))]);
        assert!(super::join_file_resources(d, &mut file.clone(), &mut art, raster));
        let Paint::Pattern { pattern, .. } = &art.children().unwrap()[0].appearance.fill().unwrap().paint else { panic!("a pattern") };
        pattern.clone()
    };
    for (discarded, want) in [(false, "Tile 2"), (true, "Tile")] {
        let mut d = Document::new(100.0, 100.0);
        let mut raster = super::RasterBudget::new();
        let unexpanded = super::Unexpanded::of(&d, true, true, &raster);
        assert_eq!(join(&mut d, &lacks, &mut raster), "Tile", "discarded: {discarded}");
        if discarded {
            unexpanded.restore(&mut d, &mut raster);
        }
        assert_eq!(join(&mut d, &has, &mut raster), want, "discarded: {discarded}");
        assert_eq!(d.patterns.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), [want], "discarded: {discarded}");
    }
}

/// The paints that a graph keeps and the appearances that a Shaper group keeps need the resources of a
/// placed file too, also when no visible piece shows them.
#[test]
fn detects_placed_resources_in_what_graphs_and_shaper_groups_keep() {
    use craft_geom::Point;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::placed_document::RESOURCE_PREFIX;
    use vectorcraft_doc::shaper::{EdgeEdit, ShaperSpec};
    use vectorcraft_doc::{Appearance, Document, GraphSpec, Node, PatternDef, SeriesPaint, pattern::pattern_paint};

    let tile = format!("{RESOURCE_PREFIX}file/Tile");
    let shaper = |look: Appearance| {
        let edge = EdgeEdit { source: 0, sides: [vec![0], vec![]], anchor: Point::ZERO, erase: false, paint: Some(look) };
        let mut n = Node::group(NodeId(1), vec![]);
        n.extras_mut().shaper = Some(Box::new(ShaperSpec { edges: vec![edge], ..Default::default() }));
        n
    };
    let mut graph = Node::group(NodeId(2), vec![]);
    let series_paints = vec![SeriesPaint { fill: Some(pattern_paint(&tile)), ..Default::default() }];
    graph.extras_mut().graph = Some(Box::new(GraphSpec { series_paints, ..Default::default() }));
    let edges = shaper(Appearance::basic(pattern_paint(&tile), Paint::None, 0.0));

    let without = Document::new(100.0, 100.0);
    let mut with = without.clone();
    with.patterns.push(PatternDef::new(&tile, vec![]));
    for (n, what) in [(&graph, "graph"), (&edges, "Shaper group")] {
        assert_eq!([&without, &with].map(|d| super::keeps_placed_looks(d, n)), [true, false], "{what}");
    }

    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    let stroke = look.stroke_mut().unwrap();
    (stroke.brush, stroke.brush_placement) = (Some("Nib".into()), Some("unread file".into()));
    let brushed = shaper(look);
    let plain = super::without_placed_brushes(&with, &brushed).expect("the stroke names a brush");
    assert_eq!([&brushed, &plain].map(|n| super::keeps_placed_looks(&with, n)), [true, false]);
}

/// Art of a placed file needs the file's images, patterns and material textures, on type paths as
/// well, until the document holds them.
#[test]
fn detects_missing_placed_resources() {
    use craft_geom::{Affine, Point, Rect, shapes};
    use vectorcraft_color::Paint;
    use vectorcraft_doc::placed_document::RESOURCE_PREFIX;
    use vectorcraft_doc::{Appearance, Document, Effect, ImageBlob, ImageObject, Node, PatternDef, TextKind, TextObject};

    let mut d = Document::new(100.0, 100.0);
    let image_key = format!("{RESOURCE_PREFIX}file/image");
    let image = Node::new(
        NodeId(1),
        NodeKind::Image(Box::new(ImageObject {
            key: image_key.clone(),
            width: 1,
            height: 1,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        })),
    );
    assert!(super::needs_placed_resources(&d, &image));
    d.images.insert(image_key, ImageBlob::new("image/png", vec![]));
    assert!(!super::needs_placed_resources(&d, &image));

    let shape = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
    let pattern = format!("{RESOURCE_PREFIX}file/pattern");
    let fill = Paint::Pattern { pattern: pattern.clone(), xf: Affine::IDENTITY };
    let patterned = Node::path(NodeId(2), shape.clone(), Appearance::basic(fill, Paint::None, 0.0));
    assert!(super::needs_placed_resources(&d, &patterned));
    d.patterns.push(PatternDef::new(&pattern, vec![]));
    assert!(!super::needs_placed_resources(&d, &patterned));

    let texture = format!("{RESOURCE_PREFIX}file/texture");
    let mut appearance = Appearance::default_art();
    appearance.effects.push(Effect {
        id: "threeD.extrude".into(),
        params: json!({"material": {"maps": {"baseColor": {"key": texture.as_str()}}}}),
        visible: true,
    });
    let textured = Node::path(NodeId(3), shape.clone(), appearance.clone());
    let mut text = TextObject::point(Point::ZERO, "Hi", Default::default());
    text.kind = TextKind::Area { frame: shape };
    text.type_path_paint = Some(Box::new(appearance));
    let text = Node::new(NodeId(4), NodeKind::Text(Box::new(text)));
    assert!(super::needs_placed_resources(&d, &textured));
    assert!(super::needs_placed_resources(&d, &text));
    d.images.insert(texture, ImageBlob::new("image/png", vec![]));
    assert!(!super::needs_placed_resources(&d, &textured));
    assert!(!super::needs_placed_resources(&d, &text));

    // A brush of a file that is not read, on a stroke that paints and on a hidden one.
    for visible in [true, false] {
        let mut look = Appearance::default_art();
        let stroke = look.stroke_mut().unwrap();
        (stroke.brush, stroke.brush_placement, stroke.visible) = (Some("Nib".into()), Some("unread file".into()), visible);
        let brushed = Node::path(NodeId(5), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
        assert_eq!(super::needs_placed_resources(&d, &brushed), visible);
        let plain = super::without_placed_brushes(&d, &brushed).expect("the stroke names a brush");
        assert_eq!(plain.appearance.stroke().unwrap().brush, None, "visible {visible}");
        assert!(super::without_placed_brushes(&d, &plain).is_none(), "visible {visible}");
    }
}

/// Give symbol instance `id` a linked opacity mask that hides nothing: its art is another instance of
/// the symbol, off the artboard, and it does not clip. With that art in its mask, the instance keeps its
/// own effects live in the art of the group around it.
pub(crate) fn mask_with_an_instance(s: &mut Session, id: NodeId) {
    s.edit("Mask the instance", |d, _| {
        let NodeKind::SymbolInstance { symbol, .. } = &d.node(id).unwrap().kind else { panic!("a symbol instance") };
        let kind = NodeKind::SymbolInstance { symbol: symbol.clone(), xf: craft_geom::Affine::translate((-5000.0, 0.0)) };
        let art = vectorcraft_doc::Node::new(d.alloc_id(), kind);
        d.node_mut(id).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, false)));
        Ok(())
    })
    .unwrap();
}

/// A path whose stroke names a brush the document lacks, so Expand Appearance outlines it, and is
/// too complex to outline.
pub(crate) fn path_with_a_missing_brush() -> (Session, NodeId) {
    let (mut s, id) = crate::tests_outlinestroke::filled_path_with_complex_stroke();
    s.edit("Set the missing brush", |d, _| {
        d.node_mut(id).unwrap().appearance.stroke_mut().unwrap().brush = Some("Missing brush".into());
        Ok(())
    })
    .unwrap();
    (s, id)
}

#[test]
fn expand_appearance_reports_a_stroke_too_complex_to_outline() {
    let (mut s, id) = path_with_a_missing_brush();
    let before = s.doc().unwrap().doc.clone();

    let error = s.execute("effect.expandAppearance", &json!({"ids": [id.0]})).unwrap_err();

    assert_eq!(error.to_string(), "Expand Appearance: the stroke is too complex to outline");
    assert_eq!(s.doc().unwrap().doc, before);
}

#[test]
fn expand_appearance_leaves_crop_marks_when_the_stroke_cannot_be_outlined() {
    let (mut s, id) = path_with_a_missing_brush();
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "cropMarks", "params": {}})).unwrap();
    let before = s.doc().unwrap().doc.clone();

    let error = s.execute("effect.expandAppearance", &json!({"ids": [id.0]})).unwrap_err();

    assert_eq!(error.to_string(), "Expand Appearance: the stroke is too complex to outline");
    assert_eq!(s.doc().unwrap().doc, before);
}

#[test]
fn expand_appearance_warns_when_a_stroke_fails_and_another_object_expands() {
    let (mut s, id) = path_with_a_missing_brush();
    let rect = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    s.execute("effect.apply", &json!({"ids": [rect], "effect": "path.offsetPath", "params": {"offset": 10}, "item": null})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0, rect]})).unwrap();
    let path_before = node(&s, id);
    let rect_before = node(&s, NodeId(rect));
    assert!(!rect_before.appearance.effects.is_empty());

    let out = s.execute("effect.expandAppearance", &json!({})).unwrap();

    assert_eq!(out["warning"], json!("Expand Appearance left some objects as they were because a stroke is too complex to outline"));
    assert_eq!(out["ids"], json!([rect]));
    assert_eq!(node(&s, id), path_before);
    assert_ne!(node(&s, NodeId(rect)), rect_before);
    assert!(node(&s, NodeId(rect)).appearance.effects.is_empty());
}

/// Expand with Stroke off fails with Expand Appearance's reason when that step is all there is to do.
#[test]
fn expand_with_stroke_off_reports_a_stroke_too_complex_to_outline() {
    let (mut s, id) = path_with_a_missing_brush();
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "cropMarks", "params": {}})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let before = s.doc().unwrap().doc.clone();

    let error = s.execute("object.expand", &json!({"stroke": false})).unwrap_err();

    assert_eq!(error.to_string(), "Expand Appearance: the stroke is too complex to outline");
    assert_eq!(s.doc().unwrap().doc, before);
}

#[test]
fn expand_with_stroke_off_forwards_the_appearance_warning() {
    let (mut s, id) = path_with_a_missing_brush();
    let rect = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    s.execute("effect.apply", &json!({"ids": [rect], "effect": "path.offsetPath", "params": {"offset": 10}, "item": null})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0, rect]})).unwrap();
    let path_before = node(&s, id);

    let out = s.execute("object.expand", &json!({"stroke": false})).unwrap();

    assert_eq!(out["warning"], json!(super::STROKES_LEFT));
    assert_eq!(node(&s, id), path_before);
    assert!(node(&s, NodeId(rect)).appearance.effects.is_empty());
}

/// Expand warns about the object it left as it is when only a step after Expand Appearance, here
/// the live rectangle becoming a path, changes something.
#[test]
fn expand_with_stroke_off_warns_when_only_a_later_step_changes_art() {
    let (mut s, id) = path_with_a_missing_brush();
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "cropMarks", "params": {}})).unwrap();
    let rect = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    s.edit("Give the rectangle a basic appearance", |d, _| {
        d.node_mut(NodeId(rect)).unwrap().appearance = Default::default();
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": [id.0, rect]})).unwrap();
    let path_before = node(&s, id);
    assert!(matches!(node(&s, NodeId(rect)).kind, NodeKind::Path { live: Some(_), .. }));

    let out = s.execute("object.expand", &json!({"stroke": false})).unwrap();

    assert_eq!(out["warning"], json!(super::STROKES_LEFT));
    assert_eq!(node(&s, id), path_before);
    assert!(matches!(node(&s, NodeId(rect)).kind, NodeKind::Path { live: None, .. }));
}

/// The effect `effect.setParams` checks the parameters against is the one it leaves: a Warp's new
/// style and a 3D effect's new type, and the effect as it is otherwise.
#[test]
fn set_params_checks_the_effect_it_leaves() {
    use super::edited_effect_id;
    assert_eq!(edited_effect_id("warp.arc", None, Some("flag")), "warp.flag");
    assert_eq!(edited_effect_id("warp.arc", None, None), "warp.arc");
    assert_eq!(edited_effect_id("distort.roughen", None, Some("flag")), "distort.roughen");
    assert_eq!(edited_effect_id("threeD.extrude", Some("threeD.revolve"), None), "threeD.revolve");
    assert_eq!(edited_effect_id("warp.arc", Some("threeD.revolve"), None), "warp.arc");
    let (mut s, _) = session_with_rect();
    s.execute("effect.apply", &json!({"effect": "warp.arc", "item": null})).unwrap();
    let p = json!({"index": 0, "item": null, "warpStyle": "flag", "params": {"bend": 25}});
    assert_eq!(super::set_params_effects(&s, &p), ["warp.flag"]);
}

/// A 3D effect's environment is set with `effect.setParams` in one undo step and saved in the native
/// file; an unknown environment and a value out of range are refused without an undo step.
#[test]
fn a_3d_environment_is_one_undo_step_and_saved() {
    let (mut s, id) = session_with_rect();
    s.execute("effect.apply", &json!({"effect": effects::EXTRUDE, "ids": [id.0], "item": null})).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    for (params, why) in [
        (json!({"environment": "beach"}), "environment must be one of studio"),
        (json!({"environmentRotation": 181}), "environmentRotation must be a number from -180 to 180"),
        (json!({"environmentIntensity": 201}), "environmentIntensity must be a number from 0 to 200"),
    ] {
        let before = s.doc().unwrap().doc.clone();
        let e = s.execute("effect.setParams", &json!({"ids": [id.0], "index": 0, "item": null, "params": params})).unwrap_err().to_string();
        assert!(e.contains(why), "{params}: {e}");
        assert_eq!(s.doc().unwrap().doc, before);
    }
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    let plain = effects::solid_art(&node(&s, id)).unwrap();
    let params = json!({"environment": "warehouse", "environmentRotation": -45, "environmentIntensity": 150});
    s.execute("effect.setParams", &json!({"ids": [id.0], "index": 0, "item": null, "params": params})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    let art = effects::solid_art(&node(&s, id)).unwrap();
    assert_ne!(art, plain);
    // Saved and opened again, the effect keeps its environment and draws the same.
    let restored = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    let fx = &restored.node(id).unwrap().appearance.effects[0];
    for (key, value) in params.as_object().unwrap() {
        assert_eq!(fx.params.get(key), Some(value), "{key}");
    }
    assert_eq!(effects::solid_art(restored.node(id).unwrap()).unwrap(), art);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(effects::solid_art(&node(&s, id)).unwrap(), plain);
}

/// The raster budget charges each image its pixels before it is made: an image past what is left
/// is refused and counted, and the object keeps its blur.
#[test]
fn an_image_past_the_pixels_left_stays_unmade() {
    let (mut s, id) = session_with_rect();
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "blur.gaussian", "params": {"radius": 3}})).unwrap();
    let mut d = s.doc().unwrap().doc.as_ref().clone();
    let n = d.node(id).cloned().unwrap();
    let pixels = super::rasterfx::raster_pixels(&d, &n, false, true);
    assert!(pixels > 10_000, "a 100 pt square at 72 ppi: {pixels}");

    let mut budget = super::RasterBudget { images: 10, pixels: pixels - 1, ..super::RasterBudget::new() };
    let rows = n.appearance.items.len();
    assert!(super::raster_image(&mut d, &n, rows, false, &mut budget).is_err());
    assert_eq!((budget.images, budget.pixels, budget.left), (10, pixels - 1, 1), "nothing is taken");

    let mut budget = super::RasterBudget { images: 10, pixels, ..super::RasterBudget::new() };
    let (image, _) = super::raster_image(&mut d, &n, rows, false, &mut budget).unwrap().expect("the image is made");
    let NodeKind::Image(img) = &image.kind else { panic!("not an image") };
    assert_eq!(u64::from(img.width) * u64::from(img.height), pixels, "the charge is the image's size");
    assert_eq!((budget.images, budget.pixels, budget.left), (9, 0, 0));

    let mut budget = super::RasterBudget { images: 0, pixels, ..super::RasterBudget::new() };
    assert!(super::raster_image(&mut d, &n, rows, false, &mut budget).is_err(), "no image is left");
}

/// An effect on a fill of type leaves out its inline graphics. In a group with a 3D effect, editing that effect and
/// expanding the group warn of it only when the group draws its members, because of an image beside the type.
#[test]
fn the_effect_that_draws_type_decides_the_warning_about_its_graphics() {
    use std::sync::Arc;

    use craft_geom::{Affine, Point, Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, AppearanceItem, CharStyle, Document, ImageObject, InlineArt, Node, Symbol, TextObject, TextRun};

    const LETTERS_ALONE: &str = "leaves out the inline graphics";
    for beside_image in [false, true] {
        let mut d = Document::new(300.0, 300.0);
        let black = || Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let dot = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), black());
        d.symbols.push(Symbol { dynamic: false, name: "Dot".into(), art: Arc::new(dot) });
        let style = CharStyle { size: 40.0, ..Default::default() };
        let mut text = TextObject::point(Point::new(20.0, 60.0), "H", style.clone());
        text.runs.push(TextRun::inline(InlineArt::new("Dot"), style));
        let mut type_ = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
        type_.appearance = black().into();
        let extrude = || effects::new_effect(effects::EXTRUDE, &json!({"depth": 20})).unwrap();
        type_.appearance.fill_mut().unwrap().effects.push(extrude());
        let item = type_.appearance.items.iter().position(|item| matches!(item, AppearanceItem::Fill(_))).unwrap();
        let id = type_.id;
        let mut members = vec![Arc::new(type_)];
        if beside_image {
            let image =
                ImageObject { key: "k".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
            members.push(Arc::new(Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)))));
        }
        let mut group = Node::group(d.alloc_id(), members);
        group.appearance.effects.push(extrude());
        let around = group.id;
        let layer = d.default_layer().unwrap();
        d.insert(Some(layer), 0, group).unwrap();

        let told: Vec<NodeId> = super::without_graphics(&d, &[around]).into_iter().map(|(id, _)| id).collect();
        assert_eq!(told, if beside_image { vec![id] } else { vec![] }, "beside an image: {beside_image}");
        let told: Vec<NodeId> = super::without_graphics(&d, &[id]).into_iter().map(|(id, _)| id).collect();
        assert_eq!(told, [id], "the type alone expands its own effect");

        let mut s = Session::new();
        s.add_document(d, None);
        let edit = json!({"ids": [id.0], "index": 0, "item": item, "params": {"depth": 10}});
        let reply = s.execute("effect.setParams", &edit).unwrap();
        assert_eq!(reply["warning"].to_string().contains(LETTERS_ALONE), beside_image, "{reply}");
        if !beside_image {
            let reply = s.execute("effect.expandAppearance", &json!({"ids": [around.0]})).unwrap();
            assert!(!reply.to_string().contains(LETTERS_ALONE), "{reply}");
        }
    }
}

/// Type whose solid leaves out an inline graphic counts in the art of a symbol where an instance draws it: as the art
/// itself also when it is hidden, but as a hidden object in the art only when the steps of a blend can show it.
#[test]
fn hidden_type_in_a_symbol_counts_only_where_it_is_drawn() {
    use std::sync::Arc;

    use craft_geom::{Affine, Point, Rect, shapes};
    use vectorcraft_doc::{Appearance, CharStyle, Document, ImageObject, InlineArt, Node, Symbol, TextObject, TextRun};

    let solid_type = |visible: bool| {
        let style = CharStyle { size: 40.0, ..Default::default() };
        let mut text = TextObject::point(Point::new(20.0, 60.0), "H", style.clone());
        text.runs.push(TextRun::inline(InlineArt::new("Photo"), style));
        let mut n = Node::new(NodeId(1), NodeKind::Text(Box::new(text)));
        n.appearance.effects.push(effects::new_effect(effects::EXTRUDE, &json!({"depth": 20})).unwrap());
        n.visible = visible;
        Arc::new(n)
    };
    let square = || Arc::new(Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art()));
    let group = |members: Vec<Arc<Node>>| Arc::new(Node::group(NodeId(3), members));
    let blend = |children: Vec<Arc<Node>>| Arc::new(Node::new(NodeId(4), NodeKind::Blend { children, spec: Box::default() }));
    let instance = |visible: bool| {
        let mut n = Node::new(NodeId(5), NodeKind::SymbolInstance { symbol: "Type".into(), xf: Affine::IDENTITY });
        n.visible = visible;
        Arc::new(n)
    };
    for (what, art, told) in [
        ("hidden art", solid_type(false), true),
        ("type in a group", group(vec![square(), solid_type(true)]), true),
        ("hidden type in a group", group(vec![square(), solid_type(false)]), false),
        ("an instance of hidden art", group(vec![instance(true)]), true),
        ("a hidden instance", group(vec![square(), instance(false)]), false),
        ("hidden type in a group in a blend", blend(vec![group(vec![solid_type(false)]), square()]), true),
        ("a blend of one hidden object", blend(vec![solid_type(false)]), false),
    ] {
        let mut d = Document::new(300.0, 300.0);
        let photo =
            ImageObject { key: "k".into(), width: 10, height: 10, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        let photo = Arc::new(Node::new(NodeId(0), NodeKind::Image(Box::new(photo))));
        for (name, art) in [("Photo", photo), ("Type", solid_type(false)), ("Solid", art)] {
            d.symbols.push(Symbol { dynamic: false, name: name.into(), art });
        }
        assert_eq!(super::symbol_without_graphics(&d, "Solid").is_some(), told, "{what}");
    }
}

/// A 10 pt square whose fill makes 19 copies of it, 20 pt apart.
fn copying_square(d: &mut vectorcraft_doc::Document) -> vectorcraft_doc::Node {
    let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
    let mut n = vectorcraft_doc::Node::path(d.alloc_id(), shape, vectorcraft_doc::Appearance::default_art());
    n.appearance.items.retain(|item| item.is_fill());
    let copies = effects::new_effect("distort.transform", &json!({"moveH": 20, "copies": 19})).unwrap();
    n.appearance.fill_mut().unwrap().effects.push(copies);
    n
}

/// The objects that one Expand Appearance makes have one limit: the first square takes what its copies
/// need of it, and the second one, whose copies no longer fit, stays as it is and is counted. With room
/// for both, both expand.
#[test]
fn copies_past_the_objects_left_leave_the_object() {
    for (objects_left, second_expands) in [(30, false), (1_000, true)] {
        let mut d = vectorcraft_doc::Document::new(500.0, 100.0);
        let squares = [(); 2].map(|()| copying_square(&mut d));
        let layer = d.default_layer().unwrap();
        for (at, n) in squares.iter().enumerate() {
            d.insert(Some(layer), at, n.clone()).unwrap();
        }
        let mut budget = super::RasterBudget { objects_left, ..super::RasterBudget::new() };
        let mut out = vec![];
        for n in &squares {
            super::expand_node(&mut d, n.id, &[], &mut out, &mut budget);
        }
        assert_eq!(d.node(squares[0].id).unwrap().count(), 21, "{objects_left}: a compound path of the square and its copies");
        assert_eq!(d.node(squares[1].id) != Some(&squares[1]), second_expands, "{objects_left}");
        assert_eq!(budget.effects_left, usize::from(!second_expands), "{objects_left}");
        assert!(budget.objects_left < objects_left, "{objects_left}: the copies are counted");
        assert!(!budget.counting_objects);
    }
}

#[test]
fn a_random_blend_in_a_symbol_mask_counts_toward_the_object_limit() {
    use std::collections::HashSet;
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, Effect, Node, OpacityMask, swatches::walk_with_masks};

    let (mut s, square) = session_with_rect();
    s.execute("select.set", &json!({"ids": [square.0]})).unwrap();
    let id = NodeId(s.execute("symbol.new", &json!({"name": "Box"})).unwrap()["id"].as_u64().unwrap());
    s.edit("Mask the symbol", |d, _| {
        let keys = [0.0, 40.0].map(|x| {
            let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 0.0, x + 20.0, 20.0));
            let mut key = Node::path(d.alloc_id(), shape, Appearance::default_art());
            key.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"random": true, "moveH": 10}), visible: true });
            Arc::new(key)
        });
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
        let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec });
        Arc::make_mut(&mut d.symbols[0].art).extras_mut().mask = Some(Box::new(OpacityMask::new(blend, false)));
        Ok(())
    })
    .unwrap();
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "distort.transform", "params": {"moveH": 10}})).unwrap();
    let d = s.doc().unwrap().doc.as_ref();

    let expand = |objects_left, next_id| {
        let mut d = d.clone();
        d.raise_next_id(next_id);
        let mut budget = super::RasterBudget { objects_left, ..super::RasterBudget::new() };
        let mut out = vec![];
        super::expand_node(&mut d, id, &[], &mut out, &mut budget);
        (d, budget, out)
    };
    let (expanded, budget, out) = expand(1_000, 0);
    assert_eq!(budget.effects_left, 0);
    assert!(out.contains(&id));
    let mut ids = HashSet::new();
    walk_with_masks(&d.symbols[0].art, &mut |n| assert!(ids.insert(n.id)));
    let mut grouped_mask = false;
    walk_with_masks(expanded.node(id).unwrap(), &mut |n| {
        assert!(ids.insert(n.id), "duplicate id {:?}", n.id);
        grouped_mask |=
            n.extras().mask.as_ref().is_some_and(|mask| matches!(&mask.art.kind, NodeKind::Group { children, .. } if children.len() == 3));
    });
    assert!(grouped_mask);

    let spent = 1_000 - budget.objects_left;
    assert!(spent > 0);
    // One object too few, then no id left below the limit of 2^62.
    for (objects_left, next_id) in [(spent - 1, 0), (1_000, 1 << 62)] {
        let (short, budget, out) = expand(objects_left, next_id);
        assert_eq!(short.layers, d.layers, "{objects_left} objects, next id {next_id}");
        assert!(out.is_empty());
        assert_eq!(budget.effects_left, 1);
        assert!(budget.refused.contains(&id));
    }
}

/// A square whose opacity mask, which does not move with it, blends two squares with random moves.
fn square_masked_by_a_random_blend(d: &mut vectorcraft_doc::Document) -> vectorcraft_doc::Node {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, Node, OpacityMask};

    let square = |d: &mut vectorcraft_doc::Document, x: f64| {
        let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 100.0, x + 20.0, 120.0));
        Node::path(d.alloc_id(), shape, Appearance::default_art())
    };
    let keys = [100.0, 140.0].map(|x| {
        let mut key = square(d, x);
        key.appearance.effects.push(effects::new_effect("distort.transform", &json!({"random": true, "moveH": 10})).unwrap());
        Arc::new(key)
    });
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
    let blend = Node::new(d.alloc_id(), NodeKind::Blend { children: keys.to_vec(), spec });
    let mut n = square(d, 100.0);
    let mut mask = OpacityMask::new(blend, false);
    mask.linked = false;
    n.extras_mut().mask = Some(Box::new(mask));
    n
}

/// A document with one object, listed with it, that casts a shadow: a blend of two squares, or a symbol
/// instance, type with an inline graphic or a placed document that shows a square masked by a random blend.
/// The placed file is in the process's cache under `key`, so each test has a key of its own.
fn document_with_shadowed_art(what: &str, key: &str) -> (vectorcraft_doc::Document, NodeId) {
    use craft_geom::{Affine, Point, Rect};
    use std::sync::Arc;
    use vectorcraft_doc::text::{InlineArt, TextRun};
    use vectorcraft_doc::{Appearance, BlendSpacing, BlendSpec, Document, ImageBlob, LinkInfo, Node, PlacedDocument, Symbol, TextObject};

    let mut d = Document::new(400.0, 400.0);
    let kind = if what == "blend" {
        let keys = [100.0, 200.0].map(|x| {
            let shape = craft_geom::shapes::rectangle(Rect::new(x, 100.0, x + 20.0, 120.0));
            Arc::new(Node::path(d.alloc_id(), shape, Appearance::default_art()))
        });
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() });
        NodeKind::Blend { children: keys.to_vec(), spec }
    } else if what == "placed document" {
        let mut file = Document::new(400.0, 400.0);
        file.raise_next_id(1_000);
        let square = square_masked_by_a_random_blend(&mut file);
        let art = Node::group(file.alloc_id(), vec![Arc::new(square)]);
        let p = PlacedDocument {
            link: LinkInfo::new("expand-stored-art.vectorcraft"),
            key: key.into(),
            bounding: false,
            page_box: Default::default(),
            width: 400.0,
            height: 400.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let blob = ImageBlob::new("application/json", b"expand-stored-art".to_vec());
        vectorcraft_doc::placed_document::prime(&p, blob.bytes.clone(), (file, art, Rect::new(0.0, 0.0, 400.0, 400.0)));
        d.images.insert(p.key.clone(), blob);
        NodeKind::PlacedDocument(Box::new(p))
    } else {
        let art = Arc::new(square_masked_by_a_random_blend(&mut d));
        d.symbols.push(Symbol { name: "Box".into(), art, dynamic: false });
        if what == "inline graphic" {
            let mut text = TextObject::point(Point::new(100.0, 200.0), "A", Default::default());
            text.runs.push(TextRun::inline(InlineArt::new("Box"), Default::default()));
            NodeKind::Text(Box::new(text))
        } else {
            NodeKind::SymbolInstance { symbol: "Box".into(), xf: Affine::IDENTITY }
        }
    };
    let id = d.alloc_id();
    let mut n = Node::new(id, kind);
    for (effect, params) in [("distort.transform", json!({"moveH": 10})), ("stylize.dropShadow", json!({"x": 5, "y": 5, "blur": 2}))] {
        n.appearance.effects.push(effects::new_effect(effect, &params).unwrap());
    }
    let layer = d.default_layer().unwrap();
    d.insert(Some(layer), 0, n).unwrap();
    (d, id)
}

/// An object whose expanded art would have too many objects, or gets no ids, stays as it is, and the
/// document does not keep the image made of its shadow. The raster budget gets back what the image took.
/// The blend, whose steps have no ids of their own until it expands, is tried without ids only.
#[test]
fn an_object_left_whole_leaves_no_image_of_its_art() {
    for what in ["blend", "symbol instance", "inline graphic", "placed document"] {
        let (d, id) = document_with_shadowed_art(what, "engine-expand-object-left-whole");
        let expand = |objects_left, next_id| {
            let mut d = d.clone();
            d.raise_next_id(next_id);
            let mut budget = super::RasterBudget { objects_left, ..super::RasterBudget::new() };
            let mut out = vec![];
            super::expand_node(&mut d, id, &[], &mut out, &mut budget);
            (d, budget, out)
        };
        let (expanded, budget, out) = expand(1_000, 0);
        assert_eq!((budget.effects_left, budget.left), (0, 0), "{what}");
        assert!(out.contains(&id), "{what}");
        assert!(expanded.images.len() > d.images.len(), "{what}: the shadow becomes an image");
        assert!(budget.images < super::MAX_RASTER_IMAGES, "{what}");

        // No id left below the limit of 2^62, then one object too few.
        let mut cases = vec![(1_000, 1 << 62)];
        if what != "blend" {
            let spent = 1_000 - budget.objects_left;
            assert!(spent > 0, "{what}");
            cases.push((spent - 1, 0));
        }
        for (objects_left, next_id) in cases {
            let (whole, budget, out) = expand(objects_left, next_id);
            let mut before = d.clone();
            before.raise_next_id(whole.peek_next_id());
            assert!(whole == before, "{what}: {objects_left} objects, next id {next_id}");
            assert!(out.is_empty(), "{what}");
            assert_eq!((budget.images, budget.pixels), (super::MAX_RASTER_IMAGES, super::MAX_RASTER_PIXELS), "{what}");
            assert_eq!((budget.effects_left, budget.left), (1, 0), "{what}");
            assert!(budget.refused.contains(&id), "{what}");
        }
    }
}

/// With enough ids left, only art with a blend can be refused: one in a symbol, also in a symbol that this
/// one shows and in an opacity mask. With no ids left, any art can be.
#[test]
fn only_art_with_a_blend_can_be_refused_while_ids_are_left() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Document, Node, OpacityMask, Symbol};

    let square = |id| Node::path(NodeId(id), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default_art());
    let instance = |id, symbol: &str| Node::new(NodeId(id), NodeKind::SymbolInstance { symbol: symbol.into(), xf: craft_geom::Affine::IDENTITY });
    let masked = |id, art| {
        let mut n = square(id);
        n.extras_mut().mask = Some(Box::new(OpacityMask::new(art, false)));
        n
    };
    let mut d = Document::new(100.0, 100.0);
    d.raise_next_id(1_000);
    let blended = square_masked_by_a_random_blend(&mut d);
    let around = Node::group(NodeId(101), vec![Arc::new(square(102)), Arc::new(instance(103, "Blend"))]);
    for (name, art) in [("Plain", square(100)), ("Blend", blended), ("Around", around)] {
        d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
    }
    let refusable = |d: &Document| {
        [
            square(1),
            instance(2, "Plain"),
            instance(3, "Blend"),
            instance(4, "Around"),
            masked(5, instance(6, "Plain")),
            masked(7, instance(8, "Around")),
        ]
        .map(|n| super::can_be_refused(d, &n))
    };
    assert_eq!(refusable(&d), [false, false, true, true, false, true]);
    d.raise_next_id(1 << 62);
    assert_eq!(refusable(&d), [true; 6]);
}

/// A group left whole is counted once for each reason, not once for each member that has it.
#[test]
fn a_group_left_whole_without_ids_counts_once_for_each_reason() {
    use std::sync::Arc;
    use vectorcraft_doc::Node;

    let (mut d, instance) = document_with_shadowed_art("symbol instance", "engine-expand-group-left-whole");
    d.node_mut(instance).unwrap().appearance.effects.retain(|e| e.id == "distort.transform");
    let shadowed = [200.0, 300.0].map(|x| {
        let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 100.0, x + 20.0, 120.0));
        let mut n = Node::path(d.alloc_id(), shape, vectorcraft_doc::Appearance::default_art());
        n.appearance.effects.push(effects::new_effect("stylize.dropShadow", &json!({"x": 5, "y": 5})).unwrap());
        Arc::new(n)
    });
    let members = std::iter::once(Arc::new(d.node(instance).cloned().unwrap())).chain(shadowed).collect();
    d.remove(instance).unwrap();
    let group = Node::group(d.alloc_id(), members);
    let id = group.id;
    let layer = d.default_layer().unwrap();
    d.insert(Some(layer), 0, group).unwrap();

    let expand = |next_id| {
        let mut d = d.clone();
        d.raise_next_id(next_id);
        let mut budget = super::RasterBudget { images: 0, ..super::RasterBudget::new() };
        super::expand_node(&mut d, id, &[], &mut vec![], &mut budget);
        (d.layers, (budget.left, budget.effects_left))
    };
    let (layers, left) = expand(0);
    assert!(layers != d.layers, "the instance expands");
    assert_eq!(left, (2, 0), "both shadows stay");
    let (layers, left) = expand(1 << 62);
    assert!(layers == d.layers);
    assert_eq!(left, (1, 1));
}

/// Expand Appearance reports an instance that gets no ids for its art with the error for a geometry effect
/// that could not be applied in full, or with that warning when another object expands.
#[test]
fn an_instance_without_ids_for_its_art_is_reported() {
    let (mut s, square) = session_with_rect();
    s.execute("select.set", &json!({"ids": [square.0]})).unwrap();
    let id = s.execute("symbol.new", &json!({"name": "Box"})).unwrap()["id"].as_u64().unwrap();
    s.execute("effect.apply", &json!({"ids": [id], "effect": "distort.transform", "params": {"moveH": 10}})).unwrap();
    let other = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    s.execute("effect.apply", &json!({"ids": [other], "effect": "path.offsetPath", "params": {"offset": 5}, "item": null})).unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).raise_next_id(1 << 62);
    let before = s.doc().unwrap().doc.clone();

    let error = s.execute("effect.expandAppearance", &json!({"ids": [id]})).unwrap_err();
    assert_eq!(error.to_string(), super::EFFECT_INCOMPLETE);
    assert_eq!(s.doc().unwrap().doc, before);

    let result = s.execute("effect.expandAppearance", &json!({"ids": [id, other]})).unwrap();
    assert_eq!(result["ids"], json!([other]));
    assert_eq!(result["warning"], super::EFFECTS_LEFT);
    assert_eq!(node(&s, NodeId(id)), *before.node(NodeId(id)).unwrap());
    assert!(node(&s, NodeId(other)).appearance.effects.is_empty());
}

/// Expand Appearance of a symbol instance with a color adjustment expands the symbols nested in its art in
/// the adjusted color. An instance of a symbol inside that symbol's own art stays an instance.
#[test]
fn a_color_adjustment_expands_nested_symbols_and_ends_at_a_cycle() {
    use craft_geom::{Affine, Rect, shapes};
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, Effect, Node, Symbol};

    for (nested, left) in [("leaf", vec![]), ("top", vec!["top"])] {
        let mut d = Document::new(100.0, 100.0);
        let red = || Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        let leaf = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), red());
        let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 0.0, 30.0, 10.0)), red());
        let inner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: nested.into(), xf: Affine::IDENTITY });
        let art = Node::group(d.alloc_id(), vec![Arc::new(square), Arc::new(inner)]);
        for (name, art) in [("leaf", leaf), ("top", art)] {
            d.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
        }
        let id = d.alloc_id();
        let mut instance = Node::new(id, NodeKind::SymbolInstance { symbol: "top".into(), xf: Affine::IDENTITY });
        instance.appearance.effects = vec![Effect { id: "adjust.hueSaturation".into(), params: json!({"hue": 120}), visible: true }];
        let layer = d.default_layer().unwrap();
        d.insert(Some(layer), 0, instance).unwrap();

        super::expand_node(&mut d, id, &[], &mut vec![], &mut super::RasterBudget::new());

        let (mut fills, mut instances) = (vec![], vec![]);
        d.node(id).unwrap().walk(&mut |n| match &n.kind {
            NodeKind::Path { .. } => fills.push(n.appearance.fill_paint().color().unwrap().to_hex()),
            NodeKind::SymbolInstance { symbol, .. } => instances.push(symbol.clone()),
            _ => {}
        });
        assert_eq!(fills, vec!["#00ff00"; 2 - left.len()], "{nested}");
        assert_eq!(instances, left, "{nested}");
    }
}

/// Expand Appearance expands what a clipping path paints once to check it. The objects made for that
/// check are given back, so the paint counts once.
#[test]
fn checked_clipping_paint_counts_its_objects_once() {
    use std::sync::Arc;

    let used = |checked: bool, inside: bool| {
        let mut d = vectorcraft_doc::Document::new(500.0, 100.0);
        let clip = copying_square(&mut d);
        let mut art = copying_square(&mut d);
        art.appearance.fill_mut().unwrap().effects.clear();
        let id = d.alloc_id();
        let group = vectorcraft_doc::Node::new(id, NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
        let layer = d.default_layer().unwrap();
        d.insert(Some(layer), 0, group).unwrap();
        let mut budget = super::RasterBudget { objects_left: 1_000, ..super::RasterBudget::new() };
        // A check that is running already is not repeated.
        let mut skip = super::AppearanceSkip { clip_trial: !checked, ..Default::default() };
        let mut expand = |budget: &mut super::RasterBudget| super::expand_node_except(&mut d, id, &[], (None, &mut skip), &mut vec![], budget);
        if inside {
            assert_eq!(budget.within_object_limit(expand), Some(()));
        } else {
            expand(&mut budget);
        }
        assert_eq!(budget.effects_left, 0);
        1_000 - budget.objects_left
    };
    let once = used(false, false);
    assert!(once >= 20, "the copies are counted: {once}");
    // Also inside another expansion, whose limit counts them.
    assert_eq!([used(true, false), used(false, true), used(true, true)], [once; 3]);
}

/// A clip group whose clipping path has a stroke that makes copies, over a square whose fill does.
/// Gives the document, the group's id and the square's.
fn clipped_copies() -> (vectorcraft_doc::Document, NodeId, NodeId) {
    use std::sync::Arc;

    let mut d = vectorcraft_doc::Document::new(500.0, 100.0);
    let (mut clip, art) = (copying_square(&mut d), copying_square(&mut d));
    let copies = clip.appearance.fill_mut().unwrap().effects.clone();
    clip.appearance = vectorcraft_doc::Appearance::default_art().into();
    clip.appearance.items.retain(|item| !item.is_fill());
    *clip.appearance.items[0].effects_mut() = copies;
    let (id, square) = (d.alloc_id(), art.id);
    let group = vectorcraft_doc::Node::new(id, NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
    let layer = d.default_layer().unwrap();
    d.insert(Some(layer), 0, group).unwrap();
    (d, id, square)
}

/// The stroke of a clipping path is painted over the clipped art, and its objects are kept for it while
/// that art expands: with one object too few for both, the art stays as it is and the stroke expands.
#[test]
fn a_clipping_stroke_keeps_its_objects_from_the_clipped_art() {
    let expand = |objects_left: usize| {
        let (mut d, group, square) = clipped_copies();
        let mut budget = super::RasterBudget { objects_left, ..super::RasterBudget::new() };
        super::expand_node(&mut d, group, &[], &mut vec![], &mut budget);
        let mut live = vec![];
        d.node(group).unwrap().walk(&mut |n| live.extend(n.appearance.items.iter().any(|i| !i.effects().is_empty()).then_some(n.id)));
        (objects_left - budget.objects_left, budget.effects_left, live, square)
    };
    let (both, left, live, _) = expand(1_000);
    assert_eq!((left, live), (0, vec![]), "with room for both, both expand");
    let (_, left, live, square) = expand(both - 1);
    assert_eq!((left, live), (1, vec![square]));
    // Inside another expansion, both take exactly that much of its limit too.
    let (mut d, group, _) = clipped_copies();
    let mut budget = super::RasterBudget { objects_left: both, ..super::RasterBudget::new() };
    let made = budget.within_object_limit(|budget| super::expand_node(&mut d, group, &[], &mut vec![], budget));
    assert_eq!((made, budget.objects_left, budget.effects_left), (Some(()), 0, 0));
}

/// Objects set aside inside another expansion come back whole after art that did not fit beside them.
#[test]
fn objects_set_aside_come_back_after_a_refusal() {
    let mut budget = super::RasterBudget { objects_left: 100, ..super::RasterBudget::new() };
    let made = budget.within_object_limit(|budget| {
        budget.set_objects_left(60);
        assert!(!vectorcraft_doc::live::reserve_placement_work(|| 61));
        let left = budget.room().objects;
        budget.set_objects_left(left + 40);
    });
    assert_eq!((made, budget.objects_left, budget.refusals), (None, 100, 1));
}

/// Only the object whose effects made too many objects is noted, not the group around it or the object
/// that expanded beside it.
#[test]
fn an_object_past_the_objects_left_is_noted() {
    use std::sync::Arc;

    let mut d = vectorcraft_doc::Document::new(500.0, 100.0);
    let squares = [(); 2].map(|()| copying_square(&mut d));
    let group = d.alloc_id();
    let children = squares.iter().cloned().map(Arc::new).collect();
    let layer = d.default_layer().unwrap();
    d.insert(Some(layer), 0, vectorcraft_doc::Node::new(group, NodeKind::Group { children, clip: false })).unwrap();
    let mut budget = super::RasterBudget { objects_left: 30, ..super::RasterBudget::new() };
    super::expand_node(&mut d, group, &[], &mut vec![], &mut budget);
    assert_eq!(budget.refused, std::collections::HashSet::from([squares[1].id]));
}

/// An expansion inside another one that is past the object limit already leaves a clip group as it is,
/// also when it goes on without the clipping path.
#[test]
fn a_clip_group_stays_inside_an_expansion_past_the_limit() {
    let (mut d, group, _) = clipped_copies();
    let before = d.node(group).cloned().unwrap();
    let (mut budget, mut out) = (super::RasterBudget::new(), vec![]);
    let made = budget.within_object_limit(|budget| {
        assert!(!vectorcraft_doc::live::reserve_placement_work(|| usize::MAX), "the limit is passed");
        super::expand_node(&mut d, group, &[], &mut out, budget);
    });
    assert!(made.is_none());
    assert_eq!(d.node(group), Some(&before));
    assert!(out.is_empty(), "nothing expands: {out:?}");
}

/// Bevel facets, halftone dots, crop marks, and 3D faces count toward the object limit.
/// The second square stays as it is when its art does not fit.
#[test]
fn facets_dots_marks_and_faces_past_the_objects_left_leave_the_object() {
    let expand = |effect: &str, params: &serde_json::Value, objects_left: usize| {
        let mut d = vectorcraft_doc::Document::new(500.0, 100.0);
        let layer = d.default_layer().unwrap();
        let squares = [0, 1].map(|at| {
            let mut n = copying_square(&mut d);
            n.appearance.fill_mut().unwrap().effects.clear();
            n.appearance.effects = vec![effects::new_effect(effect, params).unwrap()];
            d.insert(Some(layer), at, n.clone()).unwrap();
            n
        });
        let mut budget = super::RasterBudget { objects_left, ..super::RasterBudget::new() };
        for n in &squares {
            super::expand_node(&mut d, n.id, &[], &mut vec![], &mut budget);
        }
        let stays = squares.map(|n| d.node(n.id) == Some(&n));
        (objects_left - budget.objects_left, budget.effects_left, budget.left, stays)
    };
    for (effect, params) in [
        (effects::VECTOR_BEVEL, json!({})),
        // Inverting the white fill gives dots on each CMYK screen.
        ("addon.color.halftone", json!({"mode": "cmyk", "invert": true, "clip": false, "frequency": 72})),
        ("cropMarks", json!({})),
        ("threeD.extrude", json!({})),
    ] {
        let (both, effects_left, raster_left, stays) = expand(effect, &params, 10_000);
        assert!(both > 2, "{effect}: the art is counted: {both}");
        assert_eq!((effects_left, raster_left, stays), (0, 0, [false, false]), "{effect}");
        let (_, effects_left, raster_left, stays) = expand(effect, &params, both - 1);
        assert_eq!((effects_left, raster_left, stays), (1, 0, [false, true]), "{effect}");
    }
}

/// A recolored symbol instance stays linked when its art exceeds the object limit.
#[test]
fn a_color_adjusted_instance_past_the_objects_left_stays_an_instance() {
    use std::sync::Arc;

    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, Node, Symbol};

    let mut d = Document::new(100.0, 100.0);
    let squares = [0.0, 20.0, 40.0].map(|x| {
        let shape = shapes::rectangle(Rect::new(x, 0.0, x + 10.0, 10.0));
        let appearance = Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0);
        Arc::new(Node::path(d.alloc_id(), shape, appearance))
    });
    let art = Arc::new(Node::group(d.alloc_id(), Vec::from(squares)));
    d.symbols.push(Symbol { name: "Squares".into(), art, dynamic: false });
    let id = d.alloc_id();
    let mut instance = Node::new(id, NodeKind::SymbolInstance { symbol: "Squares".into(), xf: Affine::IDENTITY });
    instance.appearance.effects.push(effects::new_effect("adjust.hueSaturation", &json!({"hue": 120})).unwrap());
    let layer = d.default_layer().unwrap();
    d.insert(Some(layer), 0, instance.clone()).unwrap();

    let mut short = super::RasterBudget { objects_left: 1, ..super::RasterBudget::new() };
    super::expand_node(&mut d, id, &[], &mut vec![], &mut short);
    assert_eq!(d.node(id), Some(&instance));
    assert!(d.images.is_empty());
    assert_eq!((short.effects_left, short.left), (1, 0));

    let mut enough = super::RasterBudget { objects_left: 1_000, ..super::RasterBudget::new() };
    super::expand_node(&mut d, id, &[], &mut vec![], &mut enough);
    let expanded = d.node(id).unwrap();
    assert!(matches!(expanded.kind, NodeKind::Group { .. }));
    assert!(expanded.appearance.effects.is_empty());
    assert_eq!((enough.effects_left, enough.left), (0, 0));
}

#[test]
fn vector_bevel_does_not_charge_for_its_retained_mask() {
    use std::sync::Arc;

    use vectorcraft_doc::{Document, Node, OpacityMask};

    let used = |masked| {
        let mut d = Document::new(500.0, 100.0);
        let layer = d.default_layer().unwrap();
        let mut n = copying_square(&mut d);
        n.appearance.fill_mut().unwrap().effects.clear();
        if masked {
            let children = (0..100).map(|_| Arc::new(Node { id: d.alloc_id(), ..n.clone() })).collect();
            let art = Node::group(d.alloc_id(), children);
            n.extras_mut().mask = Some(Box::new(OpacityMask::new(art, false)));
        }
        n.appearance.effects.push(effects::new_effect(effects::VECTOR_BEVEL, &json!({})).unwrap());
        d.insert(Some(layer), 0, n.clone()).unwrap();
        let mut budget = super::RasterBudget { objects_left: 1_000, ..super::RasterBudget::new() };
        super::expand_node(&mut d, n.id, &[], &mut vec![], &mut budget);
        let expanded = d.node(n.id).unwrap();
        assert!(expanded.appearance.effects.is_empty());
        assert_eq!(expanded.extras().mask, n.extras().mask);
        1_000 - budget.objects_left
    };
    let unmasked = used(false);
    assert!(unmasked > 0);
    assert_eq!(used(true), unmasked);
}

/// The Rasterize image of art longer than an image can be is drawn in bands at its own resolution, for
/// an image of fewer pixels. The bands' pixels past that image's size are charged to the images that may
/// be rendered, and the object stays as it is when they don't fit.
#[test]
fn the_bands_of_a_long_rasterize_image_count_their_pixels() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let r = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 100, "height": 50_000})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    let params = json!({"useDocumentResolution": false, "resolution": 72, "background": "white"});
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "rasterize", "params": params})).unwrap();
    let mut d = s.doc().unwrap().doc.as_ref().clone();
    let n = d.node(id).cloned().unwrap();
    let rows = n.appearance.items.len();
    let drawn = 100 * 50_000;
    let counted = super::rasterfx::raster_pixels(&d, &n, false, true);
    assert!(counted < drawn, "the image is smaller than its bands: {counted}");
    let budget = |pixels| super::RasterBudget { renders: Some(super::Renders { images: 10, pixels, refused: false }), ..super::RasterBudget::new() };

    let mut enough = budget(4 * drawn);
    assert!(super::raster_image(&mut d, &n, rows, false, &mut enough).unwrap().is_some());
    let left = enough.renders.unwrap();
    assert_eq!((left.images, left.refused, enough.left), (9, false, 0));
    // The bands' pixels, with the few rows they share, and not the image's on top of them.
    let used = 4 * drawn - left.pixels;
    assert!((drawn..drawn + counted).contains(&used), "{used} pixels used");

    let mut short = budget(drawn - 1);
    assert!(super::raster_image(&mut d, &n, rows, false, &mut short).is_err());
    assert!(short.render_refused());
    assert_eq!((short.images, short.pixels, short.left), (super::MAX_RASTER_IMAGES, super::MAX_RASTER_PIXELS, 1));
}

/// An object whose upper fill casts a shadow on the fill under it stays as it is when the raster
/// budget has no image left for that shadow: the document holds no image its expansion made, the
/// budget gets its charge back, and one object is counted.
#[test]
fn an_upper_fills_shadow_past_the_budget_leaves_the_object() {
    let (mut s, id) = session_with_rect();
    let shadow = json!({"x": 5, "y": 5, "blur": 2});
    s.execute("appearance.addFill", &json!({"ids": [id.0]})).unwrap();
    let top = s.doc().unwrap().doc.node(id).unwrap().appearance.items.len() - 1;
    for item in [json!(top), json!(null)] {
        s.execute("effect.apply", &json!({"ids": [id.0], "effect": "stylize.dropShadow", "params": shadow, "item": item})).unwrap();
    }
    let mut d = s.doc().unwrap().doc.as_ref().clone();
    let n = d.node(id).cloned().unwrap();
    let images = d.images.len();
    let mut budget = super::RasterBudget { images: 1, pixels: super::MAX_RASTER_PIXELS, ..super::RasterBudget::new() };
    let mut out = vec![];
    assert!(super::expanded_node(&mut d, n.clone(), &[], &mut Default::default(), &mut out, &mut budget).is_none());
    assert_eq!((budget.images, budget.pixels, budget.left), (1, super::MAX_RASTER_PIXELS, 1));
    assert_eq!(d.images.len(), images);
    assert!(out.is_empty());

    let mut budget = super::RasterBudget { images: 2, pixels: super::MAX_RASTER_PIXELS, ..super::RasterBudget::new() };
    let m = super::expanded_node(&mut d, n, &[], &mut Default::default(), &mut out, &mut budget).expect("the object expands");
    assert_eq!((budget.images, budget.left, d.images.len()), (0, 0, images + 2));
    assert!(super::rasterfx::raster_fx(&m).is_empty());
    assert_eq!(out, [(id, 0)]);
}

/// A group whose fill casts a shadow on its members stays as it is when the raster budget has no
/// image left for that shadow, and the members' own expansions keep their budget.
#[test]
fn a_group_fills_shadow_past_the_budget_leaves_the_group() {
    let (mut s, id) = session_with_rect();
    let g = NodeId(s.execute("object.group", &json!({"ids": [id.0]})).unwrap()["id"].as_u64().unwrap());
    s.execute("appearance.addFill", &json!({"ids": [g.0]})).unwrap();
    s.execute("effect.apply", &json!({"ids": [g.0], "effect": "stylize.dropShadow", "params": {"x": 5, "y": 5}, "item": 0})).unwrap();
    let mut d = s.doc().unwrap().doc.as_ref().clone();
    let n = d.node(g).cloned().unwrap();
    assert!(!super::rasterfx::raster_fx(&n).is_empty(), "the group's fill has the shadow");
    let images = d.images.len();
    let mut out = vec![];
    let mut budget = super::RasterBudget { images: 0, pixels: super::MAX_RASTER_PIXELS, ..super::RasterBudget::new() };
    assert!(super::expanded_node(&mut d, n.clone(), &[], &mut Default::default(), &mut out, &mut budget).is_none());
    assert_eq!((budget.images, budget.left, d.images.len(), out.len()), (0, 1, images, 0));

    let mut budget = super::RasterBudget { images: 1, pixels: super::MAX_RASTER_PIXELS, ..super::RasterBudget::new() };
    assert!(super::expanded_node(&mut d, n, &[], &mut Default::default(), &mut out, &mut budget).is_some());
    assert_eq!((budget.images, budget.left, d.images.len()), (0, 0, images + 1));
    assert_eq!(out, [(g, 0)]);
}

/// An object whose images keep its spot inks takes every image and its pixels from the raster
/// budget: the process colors', each ink's and the opacity mask's, or only the ink's of art in one
/// solid ink.
#[test]
fn the_images_of_spot_inks_count_toward_the_raster_budget() {
    let (mut s, id) = session_with_rect();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#cc0066", "spot": true})).unwrap();
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "blur.gaussian", "params": {"radius": 3}})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true, "ids": [id.0]})).unwrap();
    for (tint, made) in [(40, 3), (100, 1)] {
        s.execute("paint.setFill", &json!({"swatch": "Ink", "tint": tint, "ids": [id.0]})).unwrap();
        let mut d = s.doc().unwrap().doc.as_ref().clone();
        let n = d.node(id).cloned().unwrap();
        let pixels = super::rasterfx::raster_pixels(&d, &n, false, true);

        let mut budget = super::RasterBudget { images: 2, pixels: pixels * 10, ..super::RasterBudget::new() };
        assert!(super::raster_image(&mut d, &n, n.appearance.items.len(), false, &mut budget).is_err(), "{tint}%: three images may be needed");
        let mut budget = super::RasterBudget { images: 10, pixels: pixels * 3 - 1, ..super::RasterBudget::new() };
        assert!(super::raster_image(&mut d, &n, n.appearance.items.len(), false, &mut budget).is_err(), "{tint}%: and their pixels");

        let mut budget = super::RasterBudget { images: 10, pixels: pixels * 10, ..super::RasterBudget::new() };
        let before = d.images.len();
        assert!(super::raster_image(&mut d, &n, n.appearance.items.len(), false, &mut budget).unwrap().is_some());
        assert_eq!((d.images.len() - before, budget.images, budget.pixels), (made, 10 - made as u32, pixels * (10 - made as u64)), "{tint}%");
    }
}

/// In a CMYK document, an effect image and its opacity mask each take an image and its pixels from the
/// raster budget, and an object with room for only one of them stays as it is. An image that a
/// white background covers has no mask and takes one.
#[test]
fn the_opacity_mask_of_a_cmyk_image_counts_toward_the_raster_budget() {
    let (mut s, id) = session_with_rect();
    s.edit("Color Mode", |d, _| {
        d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        Ok(())
    })
    .unwrap();
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "blur.gaussian", "params": {"radius": 3}})).unwrap();
    for (background, needed) in [("transparent", 2u32), ("white", 1)] {
        s.execute("document.rasterEffectsSettings", &json!({"background": background})).unwrap();
        let mut d = s.doc().unwrap().doc.as_ref().clone();
        let n = d.node(id).cloned().unwrap();
        let rows = n.appearance.items.len();
        let pixels = super::rasterfx::raster_pixels(&d, &n, false, true) * u64::from(needed);
        for (images, pixels) in [(needed - 1, pixels), (needed, pixels - 1)] {
            let mut budget = super::RasterBudget { images, pixels, ..super::RasterBudget::new() };
            assert!(super::raster_image(&mut d, &n, rows, false, &mut budget).is_err(), "{background}: {images} images, {pixels} pixels");
            assert_eq!((budget.images, budget.pixels, budget.left), (images, pixels, 1), "{background}: nothing is taken");
        }
        let mut budget = super::RasterBudget { images: needed, pixels, ..super::RasterBudget::new() };
        assert!(super::raster_image(&mut d, &n, rows, false, &mut budget).unwrap().is_some());
        assert_eq!((budget.images, budget.pixels, budget.left), (0, 0, 0), "{background}");
    }
}

/// A group whose Transform effect's copies each carry the drop shadow listed before it, with a
/// symbol instance whose random Transform effect takes its seed from the instance's id and stays live
/// for its mask, stays as it is when the raster budget has no image left for a copy's shadow, with none
/// left or with one for the first copy's: the copies keep the ids their random moves are drawn with, the
/// group draws as before, and the document holds no image the first copy's expansion made, nor the
/// budget its charge.
#[test]
fn copies_the_raster_budget_leaves_keep_their_random_moves() {
    let (mut s, id) = session_with_rect();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let id = NodeId(s.execute("symbol.new", &json!({"name": "Box"})).unwrap()["id"].as_u64().unwrap());
    mask_with_an_instance(&mut s, id);
    let random = json!({"moveH": 40, "moveV": 40, "random": true});
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "distort.transform", "params": random})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    let shadow = json!({"x": 10, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
    s.execute("effect.apply", &json!({"ids": [g.0], "effect": "stylize.dropShadow", "params": shadow})).unwrap();
    s.execute("effect.apply", &json!({"ids": [g.0], "effect": "distort.transform", "params": {"moveV": 150, "copies": 1}})).unwrap();
    let draw = |d: &vectorcraft_doc::Document| {
        vectorcraft_render::Renderer::new().render(d, 400, 400, craft_geom::Affine::IDENTITY, &Default::default()).pixels
    };
    for images in [0, 1] {
        let mut d = s.doc().unwrap().doc.as_ref().clone();
        let before = d.node(g).cloned().unwrap();
        assert!(effects::outer_effects(&before).len() < before.appearance.effects.len(), "each copy carries the shadow");
        let (drawn, keys) = (draw(&d), d.images.keys().cloned().collect::<Vec<_>>());

        let mut budget = super::RasterBudget { images, pixels: u64::MAX, ..super::RasterBudget::new() };
        let mut out = vec![];
        super::expand_node(&mut d, g, &[], &mut out, &mut budget);
        assert!(budget.left > 0, "{images}: a copy's shadow is left");
        assert!(out.is_empty(), "{images}: nothing expands: {out:?}");
        assert_eq!(d.node(g), Some(&before), "{images}: the group stays as it is");
        assert!(draw(&d) == drawn, "{images}: the group draws as before");
        assert_eq!(d.images.keys().cloned().collect::<Vec<_>>(), keys, "{images}: no image is added");
        assert_eq!((budget.images, budget.pixels), (images, u64::MAX), "{images}: the budget gets back what the copies took");
    }
}

/// A group whose Transform effect copies its symbol instance, which has a drop shadow and a random
/// Transform effect that takes its seed from the instance's id and stays live for the instance's mask:
/// each copy's instance has that id. When the raster budget has no image left for a copy's shadow, with
/// none left or with one for the first copy's, the group stays as it is: the copies keep the ids their
/// random moves are drawn with, the group draws as before, and the document holds no image the first
/// copy's expansion made, nor the budget its charge. With the whole budget, the group expands and each
/// object gets an id of its own.
#[test]
fn a_member_the_raster_budget_leaves_keeps_its_random_move() {
    let (mut s, id) = session_with_rect();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let id = NodeId(s.execute("symbol.new", &json!({"name": "Box"})).unwrap()["id"].as_u64().unwrap());
    mask_with_an_instance(&mut s, id);
    let shadow = json!({"x": 10, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "stylize.dropShadow", "params": shadow})).unwrap();
    let random = json!({"moveH": 40, "moveV": 40, "random": true});
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "distort.transform", "params": random})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let g = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("effect.apply", &json!({"ids": [g.0], "effect": "distort.transform", "params": {"moveV": 150, "copies": 1}})).unwrap();
    let draw = |d: &vectorcraft_doc::Document| {
        vectorcraft_render::Renderer::new().render(d, 400, 400, craft_geom::Affine::IDENTITY, &Default::default()).pixels
    };
    for images in [0, 1, 1_024] {
        let mut d = s.doc().unwrap().doc.as_ref().clone();
        let before = d.node(g).cloned().unwrap();
        assert!(effects::outer_effects(&before).len() == before.appearance.effects.len(), "the copies carry no shadow of the group's");
        let art = effects::evaluate_container(Some(&d), &before).unwrap();
        let mut instances = 0;
        art.walk(&mut |n| instances += usize::from(n.id == id && super::has_seeded(n)));
        assert!(instances >= 2, "{images}: each copy's instance has the id and its random effect: {instances}");
        let (drawn, keys) = (draw(&d), d.images.keys().cloned().collect::<Vec<_>>());

        let mut budget = super::RasterBudget { images, pixels: u64::MAX, ..super::RasterBudget::new() };
        let mut out = vec![];
        super::expand_node(&mut d, g, &[], &mut out, &mut budget);
        if images < 2 {
            assert!(budget.left > 0, "{images}: a shadow is left");
            assert!(out.is_empty(), "{images}: nothing expands: {out:?}");
            assert_eq!(d.node(g), Some(&before), "{images}: the group stays as it is");
            assert!(draw(&d) == drawn, "{images}: the group draws as before");
            assert_eq!(d.images.keys().cloned().collect::<Vec<_>>(), keys, "{images}: no image is added");
            assert_eq!((budget.images, budget.pixels), (images, u64::MAX), "{images}: the budget gets back what the copies took");
        } else {
            assert_eq!(budget.left, 0, "no shadow is left");
            assert!(!out.is_empty(), "the group expands");
            let (mut ids, mut count, mut seeded) = (std::collections::HashSet::new(), 0, false);
            d.node(g).unwrap().walk(&mut |n| {
                ids.insert(n.id);
                count += 1;
                seeded |= super::has_seeded(n);
            });
            assert_eq!(ids.len(), count, "each object has an id of its own");
            assert!(!seeded, "no random Transform effect is left");
        }
    }
}

/// An object with Crop Marks, a drop shadow and a random Transform effect that takes its seed from
/// the object's id stays as it is when the raster budget has no image left for its shadow: the
/// object keeps its id and its random move, and draws as before.
#[test]
fn crop_marks_the_raster_budget_leaves_keep_their_random_move() {
    let (mut s, id) = session_with_rect();
    let shadow = json!({"x": 10, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#00ff00"});
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "stylize.dropShadow", "params": shadow})).unwrap();
    let random = json!({"moveH": 40, "moveV": 40, "random": true});
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "distort.transform", "params": random})).unwrap();
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "cropMarks", "params": {}})).unwrap();
    let draw = |d: &vectorcraft_doc::Document| {
        vectorcraft_render::Renderer::new().render(d, 400, 400, craft_geom::Affine::IDENTITY, &Default::default()).pixels
    };
    let mut d = s.doc().unwrap().doc.as_ref().clone();
    let before = d.node(id).cloned().unwrap();
    assert!(effects::crop_marks_art(Some(&d), &before).is_some(), "the object has crop marks");
    let (drawn, keys) = (draw(&d), d.images.keys().cloned().collect::<Vec<_>>());

    let mut budget = super::RasterBudget { images: 0, pixels: u64::MAX, ..super::RasterBudget::new() };
    let mut out = vec![];
    super::expand_node(&mut d, id, &[], &mut out, &mut budget);
    assert!(budget.left > 0, "the shadow is left");
    assert!(out.is_empty(), "nothing expands: {out:?}");
    assert_eq!(d.node(id), Some(&before), "the object stays as it is");
    assert!(draw(&d) == drawn, "the object draws as before");
    assert_eq!(d.images.keys().cloned().collect::<Vec<_>>(), keys, "no image is added");
    assert_eq!((budget.images, budget.pixels), (0, u64::MAX), "the budget is as it was");
}

/// Write the file `card.vectorcraft` into `dir`, a card filled with its pattern `Tile`, and place it in a new
/// document. Returns the document and the placed document in it.
fn placed_card_with_a_pattern(dir: &crate::tests_links::Folder) -> (vectorcraft_doc::Document, vectorcraft_doc::Node) {
    use std::sync::Arc;

    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, Node, PatternDef, pattern::pattern_paint};

    let square = |id: NodeId, w: f64, h: f64, paint: Paint| {
        Node::path(id, shapes::rectangle(Rect::new(0.0, 0.0, w, h)), Appearance::basic(paint, Paint::None, 0.0))
    };
    let mut file = Document::new(100.0, 50.0);
    file.patterns.push(PatternDef::new("Tile", vec![Arc::new(square(NodeId(900), 10.0, 10.0, Paint::solid(Color::BLACK)))]));
    let (id, layer) = (file.alloc_id(), file.layers[0].id);
    file.insert(Some(layer), 0, square(id, 100.0, 50.0, pattern_paint("Tile"))).unwrap();
    let src = dir.file("card.vectorcraft");
    crate::tests_links::write(&src, &vectorcraft_format::save_file(&file));

    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let card = NodeId(s.execute("file.place", &json!({"path": src})).unwrap()["ids"][0].as_u64().unwrap());
    let d = s.doc().unwrap().doc.as_ref().clone();
    let card = d.node(card).unwrap().clone();
    (d, card)
}

/// The names of the patterns that the fills in `n` paint with.
fn pattern_fills(n: &vectorcraft_doc::Node) -> Vec<String> {
    let mut names = vec![];
    n.walk(&mut |part| {
        names.extend(part.appearance.items.iter().filter_map(|item| match item.paint() {
            vectorcraft_color::Paint::Pattern { pattern, .. } => Some(pattern.clone()),
            _ => None,
        }));
    });
    names
}

/// A symbol instance in the art of another object, with a shadow and Offset Path on its fill, expands to art
/// that keeps the pattern of the placed file in its symbol. The pattern joins the document.
#[test]
fn a_nested_instance_brings_in_the_pattern_of_a_placed_file() {
    use craft_geom::Affine;
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, Node, Symbol};

    let dir = crate::tests_links::Folder::new("nested-instance-placed-pattern");
    let (mut d, card) = placed_card_with_a_pattern(&dir);
    let art = std::sync::Arc::new(Node::group(d.alloc_id(), vec![std::sync::Arc::new(card)]));
    d.symbols.push(Symbol { name: "Card".into(), art, dynamic: false });
    let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Card".into(), xf: Affine::IDENTITY });
    *instance.appearance = Appearance::basic(Paint::None, Paint::None, 0.0);
    for (effect, params) in [("path.offsetPath", json!({"offset": 3})), ("stylize.dropShadow", json!({"x": 5, "y": 5, "blur": 0}))] {
        instance.appearance.items[0].effects_mut().push(effects::new_effect(effect, &params).unwrap());
    }
    assert!(d.pattern("Tile").is_none());

    let (mut nodes, mut splits, mut raster) = (vectorcraft_doc::MAX_SYMBOL_NODES, false, super::RasterBudget::new());
    let expanded = super::expanded_instance(&mut d, &instance, 1, &mut nodes, &mut splits, &mut raster).expect("the instance expands");
    let mut names = pattern_fills(&expanded);
    names.dedup();
    assert_eq!(names, ["Tile"]);
    assert!(d.pattern("Tile").is_some(), "the pattern joins the document");
    assert_eq!((raster.effects_left, raster.files_joined), (0, 1));
}

/// Art that is made again in a copy of the document with the resources of its placed file takes from the
/// object limit once.
#[test]
fn art_made_again_with_the_resources_of_its_file_counts_its_objects_once() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::Paint;
    use vectorcraft_doc::placed_document::RESOURCE_PREFIX;
    use vectorcraft_doc::{Appearance, Document, Node, pattern::pattern_paint};

    let dir = crate::tests_links::Folder::new("art-made-again-objects");
    let (mut d, card) = placed_card_with_a_pattern(&dir);
    let made = std::cell::Cell::new(0);
    // Art of five objects, painted with the file's pattern as the art of a placed document names it.
    let evaluate = |d: &Document| {
        made.set(made.get() + 1);
        assert!(vectorcraft_doc::live::reserve_placement_work(|| 5));
        let held = d.patterns.iter().find(|p| p.name.starts_with(RESOURCE_PREFIX)).map(|p| p.name.clone());
        let fill = pattern_paint(&held.unwrap_or_else(|| format!("{RESOURCE_PREFIX}card/Tile")));
        Some(Node::path(NodeId(800), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(fill, Paint::None, 0.0)))
    };
    let mut raster = super::RasterBudget { objects_left: 8, ..super::RasterBudget::new() };
    let art = raster.within_object_limit(|raster| super::art_with_file_resources(&mut d, &card, None, raster, &evaluate));
    let art = art.expect("within the object limit").expect("the pattern joins").expect("art");
    assert_eq!(pattern_fills(&art), ["Tile"]);
    assert_eq!((made.get(), raster.objects_left), (2, 3));
}

/// Art that names a graph design of its placed file can't join a document that has as many designs as it
/// keeps. The document stays as it was, without the file's pattern, and the object counts as left.
#[test]
fn art_whose_graph_design_has_no_room_leaves_the_document_as_it_was() {
    use std::sync::Arc;

    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, GraphDesign, GraphSpec, Node, PatternDef, pattern::pattern_paint};

    let square =
        |id: u64, paint: Paint| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::basic(paint, Paint::None, 0.0));
    let design = |name: String| GraphDesign { name, art: Arc::new(square(900, Paint::solid(Color::BLACK))) };
    let mut within = Document::new(100.0, 100.0);
    within.patterns.push(PatternDef::new("Tile", vec![Arc::new(square(901, Paint::solid(Color::BLACK)))]));
    within.graph_designs.push(design("Coin".into()));
    let evaluate = |_: &Document| {
        let mut graph = Node::group(NodeId(802), vec![Arc::new(square(803, Paint::solid(Color::BLACK)))]);
        graph.extras_mut().graph = Some(Box::new(GraphSpec { series_markers: vec![Some("Coin".into())], ..Default::default() }));
        Some(Node::group(NodeId(800), vec![Arc::new(square(801, pattern_paint("Tile"))), Arc::new(graph)]))
    };
    let n = square(10, Paint::None);
    for (designs, joins) in [(GraphDesign::MAX - 1, true), (GraphDesign::MAX, false)] {
        let mut d = Document::new(100.0, 100.0);
        d.graph_designs = (0..designs).map(|i| design(format!("Design {i}"))).collect();
        let before = d.clone();
        let mut raster = super::RasterBudget::new();
        let art = super::art_with_file_resources(&mut d, &n, Some(within.clone()), &mut raster, &evaluate);
        assert_eq!(art.is_ok(), joins, "{designs} designs");
        assert_eq!((raster.effects_left, raster.files_joined), if joins { (0, 1) } else { (1, 0) }, "{designs} designs");
        assert_eq!(d.pattern("Tile").is_some(), joins, "{designs} designs");
        assert_eq!(d.graph_designs == before.graph_designs, !joins, "{designs} designs");
    }
}

/// A group with Crop Marks stays as it is when the stroke of one member can't be outlined. The pattern
/// and the brush that the solids of a placed document in it use don't stay behind in the document.
#[test]
fn crop_marks_left_as_they_are_bring_in_nothing_of_a_placed_file() {
    use std::sync::Arc;
    use vectorcraft_brush::{Brush, BrushKind, Calligraphic};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, Node, PatternDef, pattern::pattern_paint};

    let dir = crate::tests_links::Folder::new("expand-crop-marks-placed-3d");
    let src = dir.file("card.vectorcraft");
    let mut d = Document::new(100.0, 50.0);
    let round = Calligraphic { size: 5.0, ..Default::default() };
    vectorcraft_brush::store(&mut d, &[Brush { name: "Ribbon".into(), kind: BrushKind::Calligraphic(round) }]);
    let mut stroked = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    stroked.stroke_mut().unwrap().brush = Some("Ribbon".into());
    let line = Node::path(NodeId(900), craft_geom::shapes::line((0.0, 5.0).into(), (10.0, 5.0).into()), stroked);
    let back = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
    let back = Node::path(NodeId(901), back, Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0));
    d.patterns.push(PatternDef::new("Tile", vec![Arc::new(back), Arc::new(line)]));
    let card = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 50.0));
    let (id, layer) = (d.alloc_id(), d.layers[0].id);
    d.insert(Some(layer), 0, Node::path(id, card, Appearance::basic(pattern_paint("Tile"), Paint::None, 0.0))).unwrap();
    crate::tests_links::write(&src, &vectorcraft_format::save_file(&d));

    let (mut s, path) = path_with_a_missing_brush();
    let card = NodeId(s.execute("file.place", &json!({"path": src})).unwrap()["ids"][0].as_u64().unwrap());
    s.execute("effect.apply", &json!({"ids": [card.0], "effect": effects::EXTRUDE, "item": null})).unwrap();
    s.execute("select.set", &json!({"ids": [path.0, card.0]})).unwrap();
    let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("effect.apply", &json!({"ids": [group.0], "effect": "cropMarks", "params": {}})).unwrap();

    let before = s.doc().unwrap().doc.as_ref().clone();
    let expand = |id: NodeId| {
        let mut d = before.clone();
        let brushes = vectorcraft_brush::library(&d);
        let (mut out, mut raster) = (vec![], super::RasterBudget::new());
        super::expand_node(&mut d, id, &brushes, &mut out, &mut raster);
        (d, out, raster.strokes_left)
    };
    let (d, _, left) = expand(card);
    assert_eq!(left, 0);
    assert!(d.pattern("Tile").is_some() && vectorcraft_brush::find(&d, "Ribbon").is_some(), "both join when it expands");
    let (d, out, left) = expand(group);
    assert!(left > 0 && out.is_empty(), "the stroke is left: {out:?}");
    assert_eq!(d.node(group), before.node(group), "the group stays as it is");
    assert_eq!(d.patterns, before.patterns);
    assert_eq!(d.unknown, before.unknown, "the brush library");
}

/// Both expansion and rasterizing a container must detect plug-in effects on drawable frames.
#[test]
fn type_path_review_safe_mode_preflight_checks_frame_effects() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let result = s.execute("text.create", &json!({"text": "Hi", "x": 20, "y": 20, "area": {"width": 100, "height": 80}})).unwrap();
    let id = NodeId(result["id"].as_u64().unwrap());
    let d = &s.doc().unwrap().doc;
    for on_row in [false, true] {
        let mut n = d.node(id).unwrap().clone();
        let NodeKind::Text(t) = &mut n.kind else { panic!("text") };
        let mut ap =
            vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
        let effect = vectorcraft_doc::Effect { id: "plugin.test.frame".into(), params: json!({}), visible: true };
        if on_row {
            ap.items[0].effects_mut().push(effect);
        } else {
            ap.effects.push(effect);
        }
        t.type_path_paint = Some(Box::new(ap));
        assert!(super::holds_plugin_effect(d, &n, false, &mut Default::default(), &Default::default()));
        assert!(super::draws_plugin_effect(d, &n, &mut Default::default()));
        let NodeKind::Text(t) = &mut n.kind else { panic!("text") };
        let ap = t.type_path_paint.as_mut().unwrap();
        if on_row {
            ap.items[0].effects_mut()[0].visible = false;
        } else {
            ap.effects[0].visible = false;
        }
        assert!(!super::holds_plugin_effect(d, &n, false, &mut Default::default(), &Default::default()));
        assert!(!super::draws_plugin_effect(d, &n, &mut Default::default()));
    }
}

/// The check for plug-in effects looks into the symbol of an instance without effects in a group whose
/// effects make art of it. A Transform effect of the group moves the instance and leaves its symbol linked.
#[test]
fn safe_mode_preflight_checks_the_symbols_that_a_groups_effects_reach() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Document, Effect, Node, Symbol};

    let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
    let mut d = Document::new(100.0, 100.0);
    let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 50.0, 50.0));
    let mut art = Node::path(NodeId(101), square, Appearance::default_art());
    art.appearance.effects.push(effect("plugin.test.nested", json!({})));
    d.symbols.push(Symbol { name: "S".into(), art: Arc::new(art), dynamic: false });
    let instance = Arc::new(Node::new(NodeId(102), NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::IDENTITY }));
    for (id, params, visible, reached) in [
        ("adjust.hueSaturation", json!({"hue": 90}), true, true),
        ("adjust.hueSaturation", json!({"hue": 90}), false, true),
        ("path.offsetPath", json!({"offset": 5}), true, true),
        // An Offset Path leaves the hidden members of its group as they are.
        ("path.offsetPath", json!({"offset": 5}), false, false),
        ("distort.transform", json!({"moveH": 5}), true, false),
    ] {
        let mut inner = Node::group(NodeId(103), vec![instance.clone()]);
        inner.visible = visible;
        let mut group = Node::group(NodeId(104), vec![Arc::new(inner)]);
        group.appearance.effects.push(effect(id, params));
        let holds = super::holds_plugin_effect(&d, &group, false, &mut Default::default(), &Default::default());
        assert_eq!(holds, reached, "{id}, members visible: {visible}");
    }

    let hidden = Arc::new(Node { visible: false, ..(*instance).clone() });
    let other =
        Arc::new(Node::path(NodeId(105), craft_geom::shapes::rectangle(craft_geom::Rect::new(50.0, 50.0, 100.0, 100.0)), Appearance::default_art()));
    let blend = Node::new(NodeId(106), NodeKind::Blend { children: vec![hidden, other], spec: Box::default() });
    let mut group = Node::group(NodeId(107), vec![Arc::new(blend)]);
    group.appearance.effects.push(effect("path.offsetPath", json!({"offset": 5})));
    assert!(super::holds_plugin_effect(&d, &group, false, &mut Default::default(), &Default::default()), "a hidden key of a visible blend");
}

/// The check for plug-in effects looks at the paths in a clipping path that expands, and not at a
/// path that is one by itself, whose effects Expand Appearance keeps.
#[test]
fn safe_mode_preflight_checks_the_paths_of_a_clipping_group() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Document, Effect, Node};
    let shape = || craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 50.0, 50.0));
    let mut path = Node::path(NodeId(101), shape(), Appearance::default());
    path.set_clipping_path(true);
    path.appearance.effects.push(Effect { id: "plugin.test.clip".into(), params: json!({}), visible: true });
    let art = Arc::new(Node::path(NodeId(102), shape(), Appearance::default_art()));
    let clipped_by = |mask: Node| Node::new(NodeId(104), NodeKind::Group { children: vec![Arc::new(mask), art.clone()], clip: true });
    let d = Document::new(100.0, 100.0);
    let holds = |n: &Node| super::holds_plugin_effect(&d, n, false, &mut Default::default(), &Default::default());
    assert!(!holds(&clipped_by(path.clone())));
    assert!(holds(&clipped_by(Node::group(NodeId(103), vec![Arc::new(path.clone())]))));

    let target_holds = |mask: Node| {
        let (id, mut d) = (mask.id, Document::new(100.0, 100.0));
        Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(clipped_by(mask)));
        super::target_holds_plugin_effect(&d, id, &mut Default::default(), &Default::default())
    };

    // Hidden paint can reshape a clipping region, but hidden effects cannot.
    for fill in [true, false] {
        let mut hidden_paint = Node::path(NodeId(103), shape(), Appearance::default_art());
        hidden_paint.appearance.items.retain(|i| i.is_fill() == fill);
        let item = &mut hidden_paint.appearance.items[0];
        match item {
            vectorcraft_doc::appearance::AppearanceItem::Fill(f) => f.visible = false,
            vectorcraft_doc::appearance::AppearanceItem::Stroke(s) => s.visible = false,
        }
        item.effects_mut().extend(path.appearance.effects.clone());
        assert!(!holds(&hidden_paint));
        assert!(target_holds(hidden_paint.clone()));
        assert!(holds(&clipped_by(hidden_paint.clone())));
        // The fills and strokes of a compound path's members do not shape the region.
        let member = Arc::new(hidden_paint.clone());
        assert!(!target_holds(Node::new(NodeId(107), NodeKind::Compound { children: vec![member], rule: Default::default() })));
        hidden_paint.appearance.items[0].effects_mut()[0].visible = false;
        assert!(!target_holds(hidden_paint));
    }

    // A clip group that clips another, or a group around it that does, targeted on its own: the
    // effect of its clipping path counts, and that of the art it clips only when an effect of
    // either group reshapes that art as well.
    let mask = |effect: &str, clip: &Node, art: &Node| {
        let with_effect = |mut n: Node| {
            n.appearance.effects.push(Effect { id: effect.into(), params: json!({}), visible: true });
            n
        };
        let inner = Node::new(NodeId(103), NodeKind::Group { children: vec![Arc::new(clip.clone()), Arc::new(art.clone())], clip: true });
        let alone = target_holds(with_effect(inner.clone()));
        assert_eq!(target_holds(with_effect(Node::group(NodeId(106), vec![Arc::new(inner)]))), alone, "{effect}: in a group");
        alone
    };
    let mut plain = path.clone();
    plain.appearance.effects.clear();
    let mut affected = plain.clone();
    (affected.id, plain.id) = (NodeId(105), NodeId(105));
    affected.appearance.effects = path.appearance.effects.clone();
    assert!(mask("stylize.dropShadow", &path, &plain));
    plain.id = NodeId(101);
    assert!(!mask("stylize.dropShadow", &plain, &affected));
    assert!(mask("path.offsetPath", &plain, &affected));

    let mut hidden = Node::path(NodeId(105), shape(), Appearance::default_art());
    hidden.visible = false;
    hidden.appearance.effects = path.appearance.effects.clone();
    let visible = Node::path(NodeId(101), shape(), Appearance::default_art());
    let mut pieces = Node::group(NodeId(103), vec![Arc::new(visible), Arc::new(hidden)]);
    pieces.extras_mut().clip_pieces = true;
    assert!(effects::clip_paints(&pieces));
    assert!(target_holds(pieces.clone()));
    let mut d = Document::new(100.0, 100.0);
    Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(clipped_by(pieces.clone())));
    assert!(super::expandable_in(&super::DrawnFills::of(&d), NodeId(101), &[]));
    assert!(super::target_holds_plugin_effect(&d, NodeId(101), &mut Default::default(), &Default::default()));

    pieces.extras_mut().clip_pieces = false;
    pieces.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
    assert!(!effects::clip_paints(&pieces));
    assert!(super::clip_expandable(&pieces, &|_| false));
    assert!(!target_holds(pieces));
}

/// An enclosing geometry effect, Pathfinder effect or compound shape bakes the contributing sources
/// of a live clipping object. The last two also take the art that a nested clip group clips.
#[test]
fn safe_mode_preflight_checks_live_sources_in_an_overlap_mask() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Document, Effect, Node};
    let shape = || craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 50.0, 50.0));
    let mut source = Node::path(NodeId(101), shape(), Appearance::default_art());
    source.appearance.effects.push(Effect { id: "plugin.test.clip".into(), params: json!({}), visible: true });
    let other = Arc::new(Node::path(NodeId(102), shape(), Appearance::default_art()));
    let mut blend = Node::new(NodeId(103), NodeKind::Blend { children: vec![Arc::new(source.clone()), other], spec: Box::default() });
    let geometry = Effect { id: "path.offsetPath".into(), params: json!({}), visible: true };
    let d = Document::new(100.0, 100.0);
    let holds = |n: &Node| super::clip_holds_plugin_effect(&d, n, &mut Default::default(), &Default::default());
    let overlap = |blend: &Node| {
        let nested = Node::group(NodeId(104), vec![Arc::new(blend.clone())]);
        let member = Arc::new(Node::path(NodeId(107), shape(), Appearance::default_art()));
        let mut mask = Node::group(NodeId(105), vec![Arc::new(nested), member]);
        mask.extras_mut().clip_intersect = true;
        mask
    };

    let mut mask = overlap(&blend);
    assert!(!holds(&mask));
    mask.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
    assert!(!holds(&mask));
    mask.appearance.effects.push(geometry.clone());
    assert!(holds(&mask));
    mask.appearance.effects[1].visible = false;
    assert!(!holds(&mask));

    // The effect can also be on a clip group whose clipping path is the overlap.
    let art = Arc::new(Node::path(NodeId(108), shape(), Appearance::default_art()));
    let mut outer = Node::new(NodeId(106), NodeKind::Group { children: vec![Arc::new(overlap(&blend)), art], clip: true });
    outer.appearance.effects.push(geometry.clone());
    assert!(holds(&outer));
    // That effect is baked into the art which the clip group clips as well.
    let plain = Node::path(NodeId(101), shape(), Appearance::default_art());
    let mut outer = Node::new(NodeId(106), NodeKind::Group { children: vec![Arc::new(overlap(&plain)), Arc::new(source.clone())], clip: true });
    assert!(!holds(&outer));
    outer.appearance.effects.push(geometry.clone());
    assert!(holds(&outer));

    // A Pathfinder effect and a compound shape bake what their visible operands draw.
    let clipped = |art: &Node| {
        let clip = Arc::new(Node::path(NodeId(109), shape(), Appearance::default()));
        Node::new(NodeId(110), NodeKind::Group { children: vec![clip, Arc::new(art.clone())], clip: true })
    };
    let subtract = Effect { id: "pathfinder.subtract".into(), params: json!({}), visible: true };
    for compound in [false, true] {
        let operation = |operand: &Node| {
            let member = Arc::new(Node::path(NodeId(107), shape(), Appearance::default_art()));
            let mut n = Node::group(NodeId(105), vec![Arc::new(operand.clone()), member]);
            if compound {
                n.extras_mut().compound_shape = true;
            } else {
                n.appearance.effects.push(subtract.clone());
            }
            n
        };
        assert!(holds(&operation(&blend)), "compound shape {compound}: a blend");
        assert!(holds(&operation(&clipped(&source))), "compound shape {compound}: clipped art");
        assert!(holds(&operation(&clipped(&blend))), "compound shape {compound}: a clipped blend");
        let mut hidden = blend.clone();
        hidden.visible = false;
        assert!(!holds(&operation(&hidden)), "compound shape {compound}: a hidden blend");
        assert!(!holds(&operation(&clipped(&hidden))), "compound shape {compound}: a hidden clipped blend");
        // An operation in the source of a live object that a geometry effect bakes.
        let children = vec![Arc::new(operation(&clipped(&source))), Arc::new(Node::path(NodeId(102), shape(), Appearance::default_art()))];
        let mut outer_blend = Node::new(NodeId(111), NodeKind::Blend { children, spec: Box::default() });
        assert!(!holds(&outer_blend), "compound shape {compound}: an operation in a blend");
        outer_blend.appearance.effects.push(geometry.clone());
        assert!(holds(&outer_blend), "compound shape {compound}: an operation in a blend with Offset Path");
    }
    let mut off = Node::group(NodeId(105), vec![Arc::new(blend.clone())]);
    off.appearance.effects.push(Effect { visible: false, ..subtract.clone() });
    assert!(!holds(&off));
    // The fill of a compound shape that a Pathfinder effect takes keeps its effects on the result.
    let mut filled = Node::group(NodeId(112), vec![Arc::new(Node::path(NodeId(107), shape(), Appearance::default_art()))]);
    filled.extras_mut().compound_shape = true;
    filled.appearance = Appearance::default_art().into();
    filled.appearance.items[0].effects_mut().extend(source.appearance.effects.clone());
    let mut taken = Node::group(NodeId(105), vec![Arc::new(filled)]);
    assert!(!holds(&taken));
    taken.appearance.effects.push(subtract);
    assert!(holds(&taken));

    // A live object's own geometry effect also bakes its source region.
    blend.appearance.effects.push(geometry.clone());
    assert!(holds(&blend));

    // The steps from a guide are paths with its effects. A guide in a repeat stays a guide.
    let mut guide = source.clone();
    let NodeKind::Path { guide: is_guide, .. } = &mut guide.kind else { panic!("expected a path") };
    *is_guide = true;
    let steps = |key: Node| {
        let other = Arc::new(Node::path(NodeId(102), shape(), Appearance::default_art()));
        let mut n = Node::new(NodeId(103), NodeKind::Blend { children: vec![Arc::new(key), other], spec: Box::default() });
        n.appearance.effects.push(geometry.clone());
        n
    };
    assert!(holds(&steps(guide.clone())), "a guide that is a key of a blend");
    assert!(holds(&steps(Node::group(NodeId(113), vec![Arc::new(guide.clone())]))), "a guide in a key of a blend");
    let unpaired = Node::new(NodeId(115), NodeKind::Group { children: vec![Arc::new(guide.clone())], clip: true });
    assert!(holds(&steps(unpaired)), "a guide in a key that does not pair with the other");
    let repeat = NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![Arc::new(guide)], 60.0, 60.0));
    let mut repeat = Node::new(NodeId(114), repeat);
    assert!(!holds(&steps(repeat.clone())), "a guide in a repeat in a blend");
    repeat.appearance.effects.push(geometry.clone());
    assert!(!holds(&repeat), "a guide in a repeat");

    // The shapes that a Shaper group keeps are not in the region. The art made from them is.
    let shaper = |kept: &Node, made: &Node| {
        let kept = Node::group(NodeId(116), vec![Arc::new(kept.clone())]);
        let mut n = Node::group(NodeId(117), vec![Arc::new(kept), Arc::new(made.clone())]);
        n.extras_mut().shaper = Some(Box::default());
        n
    };
    let plain = Node::path(NodeId(107), shape(), Appearance::default_art());
    let nested = |n: Node| Node::group(NodeId(118), vec![Arc::new(n)]);
    assert!(!holds(&steps(shaper(&source, &plain))), "shapes that a Shaper group in a blend keeps");
    assert!(!holds(&steps(nested(shaper(&source, &plain)))), "shapes that a Shaper group in a key keeps");
    assert!(holds(&steps(shaper(&plain, &source))), "the art of a Shaper group in a blend");
    // The fill of a group that a geometry effect reshapes covers the kept shapes as well.
    let mut filled = nested(shaper(&source, &plain));
    filled.appearance = Appearance::default_art().into();
    assert!(!holds(&steps(filled.clone())), "kept shapes in a group with a fill");
    filled.appearance.effects.push(geometry.clone());
    assert!(holds(&steps(filled)), "kept shapes under the fill of a group with Offset Path");
    // The hidden source image of an Image Trace object is not in the region either.
    let image = vectorcraft_doc::ImageObject {
        key: "source".into(),
        width: 2,
        height: 2,
        xf: craft_geom::Affine::IDENTITY,
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut image = Node::new(NodeId(119), NodeKind::Image(Box::new(image)));
    image.visible = false;
    image.appearance.effects.clone_from(&source.appearance.effects);
    let traced = |image: Node, made: &Node| {
        let mut n = Node::group(NodeId(120), vec![Arc::new(image), Arc::new(made.clone())]);
        n.extras_mut().trace = Some(Box::new(json!({})));
        n
    };
    assert!(!holds(&steps(traced(image.clone(), &plain))), "the source image of an Image Trace object in a blend");
    assert!(holds(&steps(traced(image, &source))), "the art of an Image Trace object in a blend");
}

/// A hidden plug-in effect in a live clipping path stops Expand Appearance only when the region it
/// bakes takes it: the copies of a repeat keep the visibility of its source, the steps of a blend can
/// show a hidden key, and a hidden clipping path, contour or Repeater boundary shapes the region.
#[test]
fn safe_mode_preflight_checks_hidden_sources_that_shape_a_live_mask() {
    use std::sync::Arc;
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
    use vectorcraft_doc::{Appearance, Document, Effect, Node, RepeatKind, RepeatSpec, repeater::BoundaryDistortion};
    let path = |id| Node::path(NodeId(id), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default_art());
    let geometry = Effect { id: "path.offsetPath".into(), params: json!({}), visible: true };
    let shown = path(101);
    let mut source = path(102);
    source.appearance.effects.push(Effect { id: "plugin.test.clip".into(), params: json!({}), visible: true });
    let hidden = Node { visible: false, ..source.clone() };
    let d = Document::new(100.0, 100.0);
    let holds = |kind: NodeKind| {
        let mut n = Node::new(NodeId(103), kind);
        n.appearance.effects.push(geometry.clone());
        super::clip_holds_plugin_effect(&d, &n, &mut Default::default(), &Default::default())
    };
    let repeat = |source: &Node| NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(source.clone())], 60.0, 60.0));
    assert!(holds(repeat(&source)), "the source of a repeat");
    assert!(!holds(repeat(&hidden)), "a hidden source of a repeat");
    assert!(!holds(repeat(&Node::new(NodeId(104), repeat(&hidden)))), "a hidden source of a repeat in a repeat");
    let keys = vec![Arc::new(hidden.clone()), Arc::new(shown.clone())];
    assert!(holds(NodeKind::Blend { children: keys.clone(), spec: Box::default() }), "a hidden key of a blend");
    let only = vec![Arc::new(hidden.clone())];
    assert!(!holds(NodeKind::Blend { children: only, spec: Box::default() }), "the hidden key of a blend without steps");

    // The effects of a repeat in an envelope apply to a group of its copies, whose box takes in hidden ones.
    let envelope = |content: Node| NodeKind::Envelope {
        content: vec![Arc::new(content)],
        kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
        frame: Box::new(craft_geom::Affine::IDENTITY),
        options: EnvelopeOptions::NEW,
        fidelity: 50.0,
        editing: false,
    };
    let mut repeated = Node::new(NodeId(104), repeat(&hidden));
    assert!(!holds(envelope(repeated.clone())), "a hidden source of a repeat in an envelope");
    repeated.appearance.effects.push(geometry.clone());
    assert!(holds(envelope(repeated.clone())), "a hidden source of a repeat with Offset Path in an envelope");
    assert!(!holds(repeat(&repeated)), "a hidden source of a repeat with Offset Path in a repeat");

    let clipped = |clip: &Node| {
        let children = vec![Arc::new(clip.clone()), Arc::new(shown.clone())];
        Node::new(NodeId(105), NodeKind::Group { children, clip: true })
    };
    assert!(holds(repeat(&clipped(&hidden))), "a hidden clipping path in a repeat");
    let compound = Node::new(NodeId(106), NodeKind::Compound { children: keys.clone(), rule: Default::default() });
    assert!(holds(repeat(&compound)), "a hidden contour in a repeat");
    // A Pathfinder operation leaves out the hidden members of what it takes.
    for (operand, taken, case) in [
        (clipped(&hidden), false, "a hidden clipping path"),
        (compound, false, "a hidden contour"),
        (clipped(&source), true, "a visible clipping path"),
    ] {
        let mut operation = Node::group(NodeId(108), vec![Arc::new(operand), Arc::new(shown.clone())]);
        operation.appearance.effects.push(Effect { id: "pathfinder.subtract".into(), params: json!({}), visible: true });
        assert_eq!(holds(repeat(&operation)), taken, "{case} in an operand of Subtract in a repeat");
    }
    let group = Node { visible: false, ..Node::group(NodeId(107), keys) };
    assert!(!holds(repeat(&clipped(&group))), "a hidden member of a hidden clipping path in a repeat");

    let repeater = |distorted: bool, art: &Node, boundary: &Node| {
        let mut spec = RepeatSpec::repeater(vec![Arc::new(art.clone())], Arc::new(boundary.clone()));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.distorted = distorted;
        grid.boundary_distortion = distorted.then(|| Box::new(BoundaryDistortion { outline: None, effects: vec![geometry.clone()] }));
        NodeKind::Repeat(spec)
    };
    assert!(holds(repeater(false, &shown, &hidden)), "the hidden boundary of a Repeater");
    assert!(!holds(repeater(false, &hidden, &shown)), "a hidden source of a Repeater");
    assert!(holds(repeater(true, &hidden, &shown)), "a hidden source of a distorted Repeater");

    // The copies of a distorted Repeater take the effects that are stored with it alone.
    for distorted in [false, true] {
        let mut kind = repeater(true, &shown, &shown);
        let NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Repeater(grid), .. }) = &mut kind else { panic!("a Repeater") };
        grid.distorted = distorted;
        grid.boundary_distortion = Some(Box::new(BoundaryDistortion { outline: None, effects: source.appearance.effects.clone() }));
        assert_eq!(holds(kind), distorted, "a stored plug-in effect of a Repeater, distorted {distorted}");
    }
}

/// A partial expansion must not change a random frame effect's seed when its image is over budget.
#[test]
fn type_path_review_expansion_budget_preserves_seeded_frame() {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let result = s.execute("text.create", &json!({"text": "Hi", "x": 20, "y": 20, "area": {"width": 100, "height": 80}})).unwrap();
    let id = NodeId(result["id"].as_u64().unwrap());
    let mut d = s.doc().unwrap().doc.as_ref().clone();
    let n = d.node_mut(id).unwrap();
    let paint =
        vectorcraft_doc::Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
    n.appearance = paint.clone().into();
    let NodeKind::Text(t) = &mut n.kind else { panic!("text") };
    let mut frame = paint;
    frame.effects = vec![
        vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true },
        vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 20, "random": true}), visible: true },
    ];
    t.type_path_paint = Some(Box::new(frame));
    let before = d.clone();
    let mut raster = super::RasterBudget { images: 0, pixels: u64::MAX, ..super::RasterBudget::new() };
    let mut out = vec![];
    super::expand_node(&mut d, id, &[], &mut out, &mut raster);
    assert!(raster.left > 0, "the frame image exceeds the budget");
    assert!(out.is_empty(), "the partial expansion is rolled back");
    assert_eq!(d.node(id), before.node(id), "the original IDs and effects stay intact");
    assert_eq!(d.images, before.images);
    assert_eq!((raster.images, raster.pixels), (0, u64::MAX));
}

/// Expand Appearance of area type turns its Rasterize image with the Transform effect after it when the
/// blurred frame has only a hidden fill, as it does without a frame.
#[test]
fn a_blurred_frame_that_draws_nothing_leaves_the_expanded_image_of_its_text_in_place() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Effect};
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let result = s.execute("text.create", &json!({"text": "Hi", "x": 20, "y": 20, "area": {"width": 100, "height": 80}})).unwrap();
    let id = NodeId(result["id"].as_u64().unwrap());
    let mut d = s.doc().unwrap().doc.as_ref().clone();
    let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
    let n = d.node_mut(id).unwrap();
    n.appearance.effects =
        vec![effect("rasterize", json!({"useDocumentResolution": false, "resolution": 72})), effect("distort.transform", json!({"rotate": 30}))];
    let NodeKind::Text(t) = &mut n.kind else { panic!("text") };
    let mut frame = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    frame.fill_mut().unwrap().visible = false;
    frame.effects.push(effect("blur.gaussian", json!({"radius": 2})));
    t.type_path_paint = Some(Box::new(frame));
    super::expand_node(&mut d, id, &[], &mut vec![], &mut super::RasterBudget::new());
    let (mut texts, mut turned) = (0, 0);
    d.walk(|n| match &n.kind {
        NodeKind::Text(_) => texts += 1,
        NodeKind::Image(im) => turned += usize::from(im.xf.as_coeffs()[1].abs() > 1e-3),
        _ => {}
    });
    assert_eq!((texts, turned), (0, 1));
}

/// Expand Appearance of area type with a 3D effect, a Pathfinder effect and a frame that has an
/// effect of its own makes the faces the canvas draws: those of the frame and the characters
/// together, combined.
#[test]
fn type_with_a_framed_solid_expands_to_its_combined_faces() {
    use vectorcraft_doc::{Appearance, Effect, Node};
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let result = s.execute("text.create", &json!({"text": "Hi", "x": 20, "y": 20, "area": {"width": 100, "height": 80}})).unwrap();
    let id = NodeId(result["id"].as_u64().unwrap());
    let mut d = s.doc().unwrap().doc.as_ref().clone();
    let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
    let n = d.node_mut(id).unwrap();
    n.appearance.effects = vec![effect("threeD.extrude", json!({"depth": 20, "position": "isometricTop"})), effect("pathfinder.add", json!({}))];
    let NodeKind::Text(t) = &mut n.kind else { panic!("text") };
    let mut frame = Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), vectorcraft_color::Paint::None, 0.0);
    frame.effects.push(effect("path.offsetPath", json!({"offset": 10})));
    t.type_path_paint = Some(Box::new(frame));

    let shapes = |n: &Node| {
        let mut count = 0;
        n.walk(&mut |c| count += usize::from(c.path_data().is_some()));
        count
    };
    let faces = effects::solid_art_drawn_in(Some(&d), d.node(id).unwrap()).unwrap();
    let drawn = effects::evaluate_container(Some(&d), &faces).unwrap();
    assert!(shapes(&drawn) < shapes(&faces), "{} and {}", shapes(&drawn), shapes(&faces));

    let mut raster = super::RasterBudget::new();
    let mut out = vec![];
    super::expand_node(&mut d, id, &[], &mut out, &mut raster);
    let expanded = d.node(id).unwrap();
    assert_eq!(shapes(expanded), shapes(&drawn));
    let (got, want) = (expanded.geometric_bounds().unwrap(), drawn.geometric_bounds().unwrap());
    assert!((got.width() - want.width()).abs() < 1e-6 && (got.height() - want.height()).abs() < 1e-6, "{got:?} and {want:?}");
}

/// Frame effects and nested frame effects both prevent unsafe renumbering after partial expansion.
#[test]
fn review6_seed_guard_reads_nested_frame_paint() {
    use vectorcraft_doc::{Appearance, CharStyle, Effect, Node, TextKind, TextObject};
    let mut t = TextObject::point(craft_geom::Point::ZERO, "", CharStyle::default());
    t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0)) };
    let mut ap = Appearance::default_art();
    ap.effects.push(Effect { id: "distort.transform".into(), params: json!({"random": true}), visible: true });
    t.type_path_paint = Some(Box::new(ap));
    let mut n = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
    assert!(super::has_seeded_frame(&n));
    let NodeKind::Text(t) = &mut n.kind else { panic!("expected text") };
    t.type_path_paint.as_mut().unwrap().effects[0].visible = false;
    assert!(!super::has_seeded_frame(&n));
    let NodeKind::Text(t) = &mut n.kind else { panic!("expected text") };
    t.type_path_paint.as_mut().unwrap().effects[0].visible = true;
    let group = Node::group(NodeId(2), vec![std::sync::Arc::new(n)]);
    assert!(super::has_seeded_frame(&group));
    let mut masked = Node::group(NodeId(4), vec![]);
    masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(group, true)));
    assert!(super::has_seeded_frame(&masked), "mask artwork also retains seeded frame effects");
    masked.extras_mut().mask.as_mut().unwrap().art = std::sync::Arc::new(Node::group(NodeId(5), vec![]));
    assert!(!super::has_seeded_frame(&masked));
    assert!(!super::has_seeded_frame(&Node::group(NodeId(3), vec![])));
}

/// A failed raster piece leaves its clipping path intact while other art can expand.
#[test]
fn clipping_paint_over_budget_stays_live() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Document, Node};

    for (clip_fails, alone, painted, compete, both) in [
        (true, false, true, false, false),
        (true, true, true, false, false),
        (false, false, true, false, false),
        (false, false, false, false, false),
        (false, false, true, true, false),
        (false, false, true, false, true),
    ] {
        let mut d = Document::new(100.0, 100.0);
        let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 50.0, 50.0));
        let mut mask = Node::path(d.alloc_id(), shape.clone(), Appearance::default_art());
        let mut art = Node::path(d.alloc_id(), shape, Appearance::default_art());
        mask.appearance.items.retain(|item| painted && item.is_fill() != compete);
        for (n, fails) in [(&mut mask, clip_fails || compete || both), (&mut art, !clip_fails)] {
            let effect = if fails { "stylize.dropShadow" } else { "path.offsetPath" };
            n.appearance.effects.push(effects::new_effect(effect, &json!({})).unwrap());
        }
        let group = d.alloc_id();
        Arc::make_mut(&mut d.layers[0])
            .children_mut()
            .unwrap()
            .push(Arc::new(Node::new(group, NodeKind::Group { children: vec![Arc::new(mask.clone()), Arc::new(art.clone())], clip: true })));
        let before = d.node(group).unwrap().clone();
        let mut raster = super::RasterBudget { images: if both { 2 } else { u32::from(compete) }, pixels: u64::MAX, ..super::RasterBudget::new() };
        let mut out = vec![];
        super::expand_node(&mut d, if alone { mask.id } else { group }, &[], &mut out, &mut raster);
        if both {
            assert_eq!(raster.left, 0);
            assert_eq!(raster.images, 0);
            assert!(out.contains(&art.id));
            d.node(group).unwrap().walk(&mut |n| {
                assert!(n.appearance.effects.is_empty());
                assert!(n.appearance.items.iter().all(|item| item.effects().is_empty()));
            });
            continue;
        }
        assert_eq!(raster.left, 1);
        if clip_fails {
            assert_eq!(d.node(mask.id), Some(&mask));
            if alone {
                assert_eq!(d.node(group), Some(&before));
                assert!(out.is_empty());
            } else {
                assert!(d.node(art.id).unwrap().appearance.effects.is_empty());
                assert!(out.contains(&art.id));
            }
        } else {
            assert_eq!(d.node(art.id), Some(&art));
            assert!(d.node(mask.id).unwrap().appearance.effects.is_empty());
            if !compete {
                assert!(out.contains(&mask.id));
            }
        }
        if compete {
            assert_eq!(d.images.len(), 1);
            assert_eq!(raster.images, 0);
            d.node(group).unwrap().walk(&mut |n| {
                if n.id != art.id {
                    assert!(n.appearance.effects.is_empty(), "clipping paint must expand");
                    assert!(n.appearance.items.iter().all(|item| item.effects().is_empty()));
                }
            });
        } else {
            assert!(d.images.is_empty());
        }
    }
}

/// The image of a shadow in an envelope reaches past the object, and the envelope maps from the box it had.
#[test]
fn an_image_in_place_of_a_shadow_keeps_the_box_of_its_envelope() {
    use std::sync::Arc;
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions, envelope_source};
    use vectorcraft_doc::{Appearance, Document, Node};

    let mut d = Document::new(100.0, 100.0);
    let mut shaded =
        Node::path(d.alloc_id(), craft_geom::shapes::rectangle(craft_geom::Rect::new(20.0, 20.0, 50.0, 50.0)), Appearance::default_art());
    shaded.appearance.effects.push(effects::new_effect("stylize.dropShadow", &json!({"x": 20, "y": 20})).unwrap());
    let kind = NodeKind::Envelope {
        content: vec![Arc::new(shaded)],
        kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 }),
        frame: Box::new(craft_geom::Affine::IDENTITY),
        options: EnvelopeOptions::NEW,
        fidelity: 50.0,
        editing: false,
    };
    let envelope = Node::new(d.alloc_id(), kind);
    let made = super::expand_raster_pieces(&mut d, envelope, &[], &mut Default::default(), &mut super::RasterBudget::new());
    let mut images = 0;
    made.walk(&mut |n| images += usize::from(matches!(n.kind, NodeKind::Image(_))));
    assert_eq!(images, 1, "the shadow is an image");
    let NodeKind::Envelope { options, .. } = &made.kind else { panic!("the envelope stays") };
    assert!(options.bounds_shift.iter().any(|side| *side < 0.0), "the image reaches past the object: {:?}", options.bounds_shift);
    let after = envelope_source(&made).unwrap().bounds;
    let moved = [after.x0 - 20.0, after.y0 - 20.0, after.x1 - 50.0, after.y1 - 50.0];
    assert!(moved.iter().fold(0.0, |most: f64, side| most.max(side.abs())) < 1e-6, "{after:?}");
}

/// Each clipping path of nested clip groups that can't expand is left, and counted, once.
#[test]
fn nested_clipping_paint_over_budget_stays_live() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Document, Node};

    let mut d = Document::new(100.0, 100.0);
    let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 50.0, 50.0));
    let mut art = Node::path(d.alloc_id(), shape.clone(), Appearance::default_art());
    art.appearance.effects.push(effects::new_effect("path.offsetPath", &json!({})).unwrap());
    let art_id = art.id;
    let mut masks = vec![];
    for _ in 0..8 {
        let mut mask = Node::path(d.alloc_id(), shape.clone(), Appearance::default_art());
        mask.appearance.items.retain(|item| item.is_fill());
        mask.appearance.effects.push(effects::new_effect("stylize.dropShadow", &json!({})).unwrap());
        masks.push(mask.clone());
        art = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask), Arc::new(art)], clip: true });
    }
    let root = art.id;
    Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(art));
    let mut raster = super::RasterBudget { images: 0, pixels: u64::MAX, ..super::RasterBudget::new() };
    let mut out = vec![];
    super::expand_node(&mut d, root, &[], &mut out, &mut raster);
    assert_eq!(raster.left, masks.len());
    for mask in &masks {
        assert_eq!(d.node(mask.id), Some(mask));
        assert!(!out.contains(&mask.id));
    }
    assert!(d.node(art_id).unwrap().appearance.effects.is_empty());
    assert!(out.contains(&art_id));
    assert!(d.images.is_empty());
}

#[test]
fn transform_stack_order_rejects_unknown_values() {
    let mut s = crate::Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();

    // Unknown or wrongly-cased values are rejected on effect.apply.
    assert!(s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"copies": 2, "stackOrder": "Above"}})).is_err());
    assert!(s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"copies": 2, "stackOrder": "sideways"}})).is_err());
    assert!(s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"copies": 2, "stackOrder": null}})).is_err());

    // Omitted stackOrder succeeds (defaults to below).
    let applied = s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"copies": 2}})).unwrap();
    let index = applied["index"].as_u64().unwrap();

    // Valid values succeed and invalid values are rejected on effect.setParams.
    assert!(s.execute("effect.setParams", &json!({"index": index, "params": {"stackOrder": "Above"}})).is_err());
    assert!(s.execute("effect.setParams", &json!({"index": index, "params": {"stackOrder": "other"}})).is_err());
    assert!(s.execute("effect.setParams", &json!({"index": index, "params": {"stackOrder": "above"}})).is_ok());
    assert!(s.execute("effect.setParams", &json!({"index": index, "params": {"stackOrder": "below"}})).is_ok());
}

#[test]
fn transform_apply_without_stack_order_leaves_brushed_strokes_unsplit() {
    let setup = || {
        let mut s = crate::Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        let nid = NodeId(id);
        let stroke_idx = s
            .edit("Brushed stroke only", |d, _| {
                let n = d.node_mut(nid).unwrap();
                n.appearance.items.retain(|i| !i.is_fill());
                n.appearance.stroke_mut().unwrap().brush = Some("Charcoal".into());
                Ok(n.appearance.items.iter().position(|i| matches!(i, vectorcraft_doc::AppearanceItem::Stroke(_))).unwrap())
            })
            .unwrap();
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        (s, nid, stroke_idx)
    };

    // Object-level effect.apply without stackOrder.
    let (mut s, nid, _) = setup();
    s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"copies": 2, "moveH": 10}})).unwrap();
    let n = s.doc().unwrap().doc.node(nid).unwrap();
    assert!(n.appearance.effects[0].params.get("stackOrder").is_none(), "object effect should omit stackOrder");
    assert!(!effects::has_transform_art(n), "brushed object without stackOrder stays unsplit");

    // Stroke row effect.apply without stackOrder.
    let (mut s, nid, stroke_idx) = setup();
    s.execute("effect.apply", &json!({"effect": "distort.transform", "item": stroke_idx, "params": {"copies": 2, "moveH": 10}})).unwrap();
    let n = s.doc().unwrap().doc.node(nid).unwrap();
    assert!(n.appearance.items[stroke_idx].effects()[0].params.get("stackOrder").is_none(), "stroke row effect should omit stackOrder");
    assert!(!effects::has_transform_art(n), "brushed stroke row without stackOrder stays unsplit");
}
