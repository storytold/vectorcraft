//! Pasting art from a file: the look of its top-level layers.

use craft_geom::{Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{Appearance, Document, Effect, Knockout, LayerColor, MAX_DEPTH, Node, NodeId, NodeKind, OpacityMask};

use super::super::place::OMITTED_TEMPLATE_SUBLAYERS_WARNING;
use super::*;

/// What a test changes in a layer to give it a look of its own.
type LayerLook = fn(&mut Node);

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s
}

fn doc_mut(s: &mut Session) -> &mut Document {
    Arc::make_mut(&mut s.doc_mut().unwrap().doc)
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

fn render(s: &Session) -> Vec<u8> {
    vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 400.0, 300.0), 1.0, true).pixels
}

/// A filled square centered on the artboard of [`session`], `inset` inside one 200 pt wide.
fn centered_square(d: &mut Document, inset: f64, fill: &str) -> Node {
    let path = shapes::rectangle(Rect::new(100.0 + inset, 50.0 + inset, 300.0 - inset, 250.0 - inset));
    Node::path(d.alloc_id(), path, Appearance::basic(Paint::solid(Color::from_hex(fill).unwrap()), Paint::None, 0.0))
}

/// An opacity mask that shows a square 120 pt wide in the center of the artboard.
fn centered_mask() -> OpacityMask {
    let white = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
    OpacityMask::new(Node::path(NodeId(900), shapes::rectangle(Rect::new(140.0, 90.0, 260.0, 210.0)), white), true)
}

/// A document with a square in its first layer, and a layer `Look` above it with a small square and
/// a larger one that multiplies at 50%. `look` changes the layer `Look`.
fn styled_layer_document(look: LayerLook) -> Session {
    let mut s = session();
    let d = doc_mut(&mut s);
    let first = d.layers[0].id;
    let backdrop = centered_square(d, 0.0, "#8080ff");
    d.insert(Some(first), usize::MAX, backdrop).unwrap();
    let layer = Node::layer(d.alloc_id(), "Look", LayerColor::Preset(1));
    let layer = d.insert(None, usize::MAX, layer).unwrap();
    let small = centered_square(d, 50.0, "#ff0000");
    d.insert(Some(layer), usize::MAX, small).unwrap();
    let mut large = centered_square(d, 20.0, "#00ff00");
    (large.opacity, large.blend) = (0.5, BlendMode::Multiply);
    d.insert(Some(layer), usize::MAX, large).unwrap();
    look(d.node_mut(layer).unwrap());
    s
}

/// The document of `s` saved as a `.ai` file.
fn saved_ai(s: &mut Session) -> Value {
    s.execute("file.saveCopy", &json!({"format": "ai"})).unwrap()["dataBase64"].clone()
}

/// The document of `s` saved as a `.ai` file and loaded with `clipboard.importPdf {editingData:
/// true}` in a new session → that session and the reply.
fn ai_on_the_clipboard(s: &mut Session) -> (Session, Value) {
    let ai = saved_ai(s);
    let mut t = session();
    let read = t.execute("clipboard.importPdf", &json!({"dataBase64": ai, "editingData": true})).unwrap();
    (t, read)
}

/// Pastes in place → the ids of the pasted objects.
fn paste_in_place(s: &mut Session) -> Vec<NodeId> {
    let pasted = s.execute("edit.pasteInPlace", &json!({})).unwrap();
    pasted["ids"].as_array().unwrap().iter().map(|id| NodeId(id.as_u64().unwrap())).collect()
}

/// Isolates a new group of one rectangle in the first layer → the group.
fn isolated_group(s: &mut Session) -> NodeId {
    let r = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 10, "height": 10})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [r]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.isolate", &json!({"id": group})).unwrap();
    NodeId(group)
}

/// The objects of a layer with a look of its own paste from a copied file as one unlocked group with
/// that look, applied once, and the pasted art draws as the file does. A plain layer gives its
/// objects.
#[test]
fn a_layer_of_a_copied_file_pastes_with_its_look() {
    let looks: [(&str, LayerLook); 7] = [
        ("opacity", |l| l.opacity = 0.4),
        ("blend mode", |l| l.blend = BlendMode::Multiply),
        ("isolated blending", |l| l.isolate = true),
        ("knockout", |l| l.knockout = Knockout::On),
        ("fill", |l| l.appearance.set_fill(Paint::solid(Color::from_hex("#ffff00").unwrap()))),
        ("clipping", |l| l.set_clips(true)),
        ("opacity mask", |l| l.extras_mut().mask = Some(Box::new(centered_mask()))),
    ];
    let mut plain = styled_layer_document(|_| {});
    let without = render(&plain);
    let (mut t, read) = ai_on_the_clipboard(&mut plain);
    assert_eq!(read["count"], 3, "{read}");
    let ids = paste_in_place(&mut t);
    let groups = ids.iter().filter(|id| matches!(node(&t, **id).kind, NodeKind::Group { .. })).count();
    assert_eq!((ids.len(), groups), (3, 0));

    for (name, look) in looks {
        let mut s = styled_layer_document(look);
        let opened = render(&s);
        assert!(opened != without, "{name}: the look shows");
        let (mut t, read) = ai_on_the_clipboard(&mut s);
        assert_eq!(read["count"], 2, "{name}: {read}");
        let ids = paste_in_place(&mut t);
        let group = node(&t, ids[1]);
        assert!(matches!(&group.kind, NodeKind::Group { children, .. } if children.len() == 2), "{name}: {group:?}");
        assert!(!group.locked && group.name.as_deref() == Some("Look"), "{name}: {group:?}");
        let pasted = render(&t);
        assert_eq!(pasted.len(), opened.len(), "{name}");
        let worst = opened.iter().zip(&pasted).map(|(a, b)| a.abs_diff(*b)).max();
        assert!(worst.is_some_and(|worst| worst <= 1), "{name}: the pasted art differs by {worst:?}");
    }
}

/// The shadow of a layer pastes once, on the layer's group. Pasted art is centered by its objects and
/// strokes, so the shadow does not move it.
#[test]
fn the_shadow_of_a_layer_pastes_without_moving_the_art() {
    let mut s = styled_layer_document(|l| {
        let params = json!({"mode": "normal", "opacity": 100, "x": 60, "y": 0, "blur": 0, "color": "#000000"});
        l.appearance.effects.push(Effect { id: "stylize.dropShadow".into(), params, visible: true });
    });
    let (mut t, read) = ai_on_the_clipboard(&mut s);
    assert_eq!(read["count"], 2, "{read}");
    let ids = paste_in_place(&mut t);
    let group = node(&t, ids[1]);
    assert_eq!(group.appearance.effects.len(), 1);
    for n in [node(&t, ids[0]), group] {
        let b = n.geometric_bounds().unwrap();
        assert!(b.center().distance(Point::new(200.0, 150.0)) < 1e-6, "{b:?}");
    }
}

/// The unlinked opacity mask of a layer stays over the layer's art wherever the art is pasted.
#[test]
fn the_unlinked_mask_of_a_layer_moves_with_pasted_art() {
    let mut s = styled_layer_document(|l| l.extras_mut().mask = Some(Box::new(OpacityMask { linked: false, ..centered_mask() })));
    let ai = saved_ai(&mut s);
    let mut t = session();
    t.execute("clipboard.importPdf", &json!({"dataBase64": ai, "editingData": true, "center": [500, 400]})).unwrap();
    let centers = |t: &Session, id: NodeId| {
        let group = node(t, id);
        let mask = group.extras().mask.as_ref().unwrap().art.geometric_bounds().unwrap().center();
        (mask, group.children().unwrap()[0].geometric_bounds().unwrap().center())
    };
    let ids = paste_in_place(&mut t);
    let (mask, art) = centers(&t, ids[1]);
    assert!(art.distance(Point::new(500.0, 400.0)) < 1e-6, "{art:?}");
    assert!(mask.distance(art) < 1e-6, "{mask:?} {art:?}");
    let pasted = t.execute("edit.paste", &json!({"center": [50, 60]})).unwrap();
    let (mask, moved) = centers(&t, NodeId(pasted["ids"][1].as_u64().unwrap()));
    assert!(moved.distance(art) > 1.0, "{moved:?}");
    assert!(mask.distance(moved) < 1e-6, "{mask:?} {moved:?}");
}

/// A hidden layer with a look of its own pastes from a copied file as one hidden group, whose
/// members are not hidden themselves.
#[test]
fn a_hidden_layer_with_a_look_pastes_as_one_hidden_group() {
    let mut s = styled_layer_document(|l| (l.opacity, l.visible) = (0.4, false));
    let (mut t, read) = ai_on_the_clipboard(&mut s);
    assert_eq!(read["count"], 2, "{read}");
    let ids = paste_in_place(&mut t);
    let group = node(&t, ids[1]);
    assert_eq!((group.visible, group.opacity), (false, 0.4));
    let members: Vec<bool> = group.children().unwrap().iter().map(|c| c.visible).collect();
    assert_eq!(members, [true, true]);
}

/// Paths made into guides paste with the group of a layer that has a look, as those of other layers
/// paste. A layer that holds only guides makes no group.
#[test]
fn guides_of_a_layer_with_a_look_paste_with_its_art() {
    for only_guides in [false, true] {
        let mut s = styled_layer_document(|l| l.opacity = 0.4);
        let d = doc_mut(&mut s);
        let layer = d.layers[1].id;
        if only_guides {
            d.node_mut(layer).unwrap().children_mut().unwrap().clear();
        }
        let mut made = centered_square(d, 60.0, "#000000");
        if let NodeKind::Path { guide, .. } = &mut made.kind {
            *guide = true;
        }
        d.insert(Some(layer), usize::MAX, made).unwrap();
        let (mut t, read) = ai_on_the_clipboard(&mut s);
        assert_eq!(read["count"], 2, "{read}");
        let ids = paste_in_place(&mut t);
        let top = node(&t, ids[1]);
        if only_guides {
            assert!(top.is_guide(), "{top:?}");
        } else {
            let guides: Vec<bool> = top.children().unwrap().iter().map(|c| c.is_guide()).collect();
            assert_eq!(guides, [false, false, true]);
        }
    }
}

/// Adds a template sublayer that holds a square above the contents of `layer`.
fn add_template_sublayer(d: &mut Document, layer: NodeId) {
    let mut traced = Node::layer(d.alloc_id(), "Traced", LayerColor::Preset(2));
    if let NodeKind::Layer { template, .. } = &mut traced.kind {
        *template = true;
    }
    let traced = d.insert(Some(layer), usize::MAX, traced).unwrap();
    let square = centered_square(d, 70.0, "#000000");
    d.insert(Some(traced), usize::MAX, square).unwrap();
}

/// The template sublayers of a layer with a look of its own are left out of its group with a warning.
#[test]
fn a_template_sublayer_of_a_layer_with_a_look_is_left_out_with_a_warning() {
    let mut s = styled_layer_document(|l| l.opacity = 0.4);
    let d = doc_mut(&mut s);
    let layer = d.layers[1].id;
    add_template_sublayer(d, layer);
    let (mut t, read) = ai_on_the_clipboard(&mut s);
    assert_eq!(read["warnings"], json!([OMITTED_TEMPLATE_SUBLAYERS_WARNING]));
    let ids = paste_in_place(&mut t);
    assert_eq!((ids.len(), node(&t, ids[1]).children().unwrap().len()), (2, 2));
}

/// The error explains why the import omits all objects in a direct or nested template sublayer.
#[test]
fn import_reports_when_template_sublayers_hold_all_the_objects() {
    for (case, nested) in [("template directly in Look", false), ("template inside an ordinary sublayer of Look", true)] {
        let mut s = styled_layer_document(|l| l.opacity = 0.4);
        let d = doc_mut(&mut s);
        let look = d.layers[1].id;
        for layer in [d.layers[0].id, look] {
            d.node_mut(layer).unwrap().children_mut().unwrap().clear();
        }
        let parent = if nested {
            let sublayer = Node::layer(d.alloc_id(), "Ordinary", LayerColor::Preset(2));
            d.insert(Some(look), usize::MAX, sublayer).unwrap()
        } else {
            look
        };
        add_template_sublayer(d, parent);
        let ai = saved_ai(&mut s);
        let error = session().execute("clipboard.importPdf", &json!({"dataBase64": ai, "editingData": true})).expect_err(case).to_string();
        assert!(error.contains("nothing is left to paste without the template sublayers of layers with a look of their own"), "{case}: {error}");
    }
}

/// The template sublayer of a layer with a look of its own that holds no art is left out with the
/// same warning, and a guide beside it pastes.
#[test]
fn a_template_sublayer_of_a_layer_without_art_is_left_out_with_a_warning() {
    for with_guide in [false, true] {
        let mut s = styled_layer_document(|l| l.opacity = 0.4);
        let d = doc_mut(&mut s);
        let layer = d.layers[1].id;
        d.node_mut(layer).unwrap().children_mut().unwrap().clear();
        if with_guide {
            let mut made = centered_square(d, 60.0, "#000000");
            if let NodeKind::Path { guide, .. } = &mut made.kind {
                *guide = true;
            }
            d.insert(Some(layer), usize::MAX, made).unwrap();
        }
        add_template_sublayer(d, layer);
        let (mut t, read) = ai_on_the_clipboard(&mut s);
        assert_eq!(read["warnings"], json!([OMITTED_TEMPLATE_SUBLAYERS_WARNING]), "guide: {with_guide}");
        let guides: Vec<bool> = paste_in_place(&mut t).into_iter().map(|id| node(&t, id).is_guide()).collect();
        let expected: &[bool] = if with_guide { &[false, true] } else { &[false] };
        assert_eq!(guides, expected);
    }
}

/// A clipping layer of an SVG another app copied pastes as a clip group.
#[test]
fn a_clipping_layer_of_a_copied_svg_pastes_as_a_clip_group() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300">
        <clipPath id="round"><circle cx="200" cy="150" r="40"/></clipPath>
        <g id="Below"><rect x="100" y="50" width="200" height="200" fill="#8080ff"/></g>
        <g id="Trim" clip-path="url(#round)"><rect x="120" y="70" width="160" height="160" fill="#ff0000"/></g>
    </svg>"##;
    let mut s = session();
    let read = s.execute("clipboard.importSvg", &json!({ "svg": svg })).unwrap();
    assert_eq!(read["count"], 2, "{read}");
    let ids = paste_in_place(&mut s);
    let trim = node(&s, ids[1]);
    assert_eq!(trim.name.as_deref(), Some("Trim"));
    assert!(matches!(&trim.kind, NodeKind::Group { children, clip: true } if children.len() == 2), "{trim:?}");
}

/// `clipboard.importSvg` brings in the art of a hidden layer hidden: the objects of a plain layer,
/// and the group of a layer with a look of its own, whose members keep their own setting. The art
/// of a visible layer beside them stays visible.
#[test]
fn hidden_layers_of_a_copied_svg_paste_hidden() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300">
        <clipPath id="round"><circle cx="200" cy="150" r="40"/></clipPath>
        <g id="Shown"><rect x="100" y="50" width="200" height="200" fill="#00ff00"/></g>
        <g id="Below" display="none"><rect x="100" y="50" width="200" height="200" fill="#8080ff"/></g>
        <g id="Trim" clip-path="url(#round)" display="none"><rect x="120" y="70" width="160" height="160" fill="#ff0000"/></g>
    </svg>"##;
    let (file, _) = crate::cmd::fileio::import_svg(svg, None).unwrap();
    let hidden: Vec<bool> = file.layers.iter().map(|l| !l.visible).collect();
    assert_eq!(hidden, [false, true, true], "two layers of the file are hidden");
    let mut s = session();
    let read = s.execute("clipboard.importSvg", &json!({ "svg": svg })).unwrap();
    assert_eq!(read["count"], 3, "{read}");
    let ids = paste_in_place(&mut s);
    let visible: Vec<bool> = ids.iter().map(|id| node(&s, *id).visible).collect();
    assert_eq!(visible, [true, false, false]);
    let trim = node(&s, ids[2]);
    assert_eq!((trim.name.as_deref(), trim.clips()), (Some("Trim"), true));
    let members: Vec<bool> = trim.children().unwrap().iter().map(|c| c.visible).collect();
    assert_eq!(members, [true, true]);
}

/// The group of a layer adds a level: art that then nests too deep is merged with a warning, when
/// the file is read or when the art is pasted into a group.
#[test]
fn deep_art_in_a_layer_with_a_look_is_merged_with_a_warning() {
    let merged = json!(vectorcraft_doc::depth::merged_note());
    let has_note = |reply: &Value| reply["warnings"].as_array().unwrap().contains(&merged);
    // The number of groups around a square in the layer. With the first the square is as deep as an
    // object can be, and with the second there is room for the layer's group but for no other.
    for (groups, too_deep_at_once) in [(MAX_DEPTH - 2, true), (MAX_DEPTH - 3, false)] {
        let mut s = styled_layer_document(|l| l.opacity = 0.4);
        let d = doc_mut(&mut s);
        let mut art = centered_square(d, 30.0, "#ff0000");
        for _ in 0..groups {
            art = Node::group(d.alloc_id(), vec![art.into()]);
        }
        let layer = d.layers[1].id;
        d.insert(Some(layer), usize::MAX, art).unwrap();
        assert!(!d.too_deep(None), "{groups} groups");
        let (mut t, read) = ai_on_the_clipboard(&mut s);
        assert_eq!(has_note(&read), too_deep_at_once, "{groups} groups: {read}");

        let group = isolated_group(&mut t);
        let pasted = t.execute("edit.pasteInPlace", &json!({})).unwrap();
        assert!(has_note(&pasted), "{groups} groups: {pasted}");
        assert!(!t.doc().unwrap().doc.too_deep(None), "{groups} groups");
        let into = node(&t, group);
        let mut paths = 0;
        into.walk(&mut |n| paths += usize::from(matches!(n.kind, NodeKind::Path { .. })));
        // The rectangle, the backdrop, and the layer's group of three squares.
        assert_eq!((into.children().unwrap().len(), paths), (3, 5), "{groups} groups");
    }
}

/// Isolates a new group of one square in the first layer that is 31 deep, so that what it holds is as
/// deep as an object can be → the group.
fn deepest_isolated_group(s: &mut Session) -> NodeId {
    let d = doc_mut(s);
    let square = centered_square(d, 80.0, "#000000");
    let innermost = d.alloc_id();
    let mut nest = Node::group(innermost, vec![square.into()]);
    for _ in 0..MAX_DEPTH - 3 {
        nest = Node::group(d.alloc_id(), vec![nest.into()]);
    }
    let layer = d.layers[0].id;
    d.insert(Some(layer), usize::MAX, nest).unwrap();
    s.execute("object.isolate", &json!({"id": innermost.0})).unwrap();
    innermost
}

/// The group of a layer pastes nowhere that has room for the group but not for what it holds.
#[test]
fn the_group_of_a_layer_is_refused_where_its_art_does_not_fit() {
    let (mut t, _) = ai_on_the_clipboard(&mut styled_layer_document(|l| l.opacity = 0.4));
    let innermost = deepest_isolated_group(&mut t);
    let refused = t.execute("edit.pasteInPlace", &json!({})).unwrap_err();
    assert_eq!(refused.to_string(), crate::TOO_DEEP);
    assert_eq!(node(&t, innermost).children().unwrap().len(), 1);
}

/// An instance of symbol `i` of [`deep_symbols_document`].
fn instance(d: &mut Document, i: usize) -> Node {
    Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: format!("s{i}"), xf: Default::default() })
}

/// An empty document with four symbols, each holding the next. The first draws 3 × 31 + 5 = 98 deep:
/// within the cap of 128 for an instance 2 deep, and past it for one 32 deep.
fn deep_symbols_document() -> Document {
    let mut d = Document::new(400.0, 300.0);
    for i in 0..4 {
        let (mut art, groups) = if i < 3 { (instance(&mut d, i + 1), 30) } else { (centered_square(&mut d, 10.0, "#ff0000"), 4) };
        for _ in 0..groups {
            art = Node::group(d.alloc_id(), vec![art.into()]);
        }
        d.symbols.push(Symbol { name: format!("s{i}"), art: art.into(), dynamic: false });
    }
    d
}

/// A layer whose symbol instance draws too deep in the layer's group makes no empty group. A guide
/// in a sublayer beside it pastes loose. With nothing else in the file, the import is refused with
/// the reason and the clipboard stays as it was.
#[test]
fn a_layer_whose_art_is_all_drawn_too_deep_makes_no_group() {
    let note = vectorcraft_doc::depth::symbols_note();
    for with_guide in [false, true] {
        let mut s = session();
        let mut d = deep_symbols_document();
        // The instance is 30 deep and draws as deep as it can.
        let mut art = instance(&mut d, 0);
        for _ in 0..MAX_DEPTH - 4 {
            art = Node::group(d.alloc_id(), vec![art.into()]);
        }
        let layer = d.layers[0].id;
        d.insert(Some(layer), usize::MAX, art).unwrap();
        if with_guide {
            let mut made = centered_square(&mut d, 60.0, "#000000");
            if let NodeKind::Path { guide, .. } = &mut made.kind {
                *guide = true;
            }
            let sublayer = Node::layer(d.alloc_id(), "Guides", LayerColor::Preset(2));
            let sublayer = d.insert(Some(layer), usize::MAX, sublayer).unwrap();
            d.insert(Some(sublayer), usize::MAX, made).unwrap();
        }
        d.node_mut(layer).unwrap().opacity = 0.4;
        assert!(!d.too_deep(None));
        *doc_mut(&mut s) = d;
        let ai = saved_ai(&mut s);

        let mut t = session();
        t.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        t.execute("edit.copy", &json!({})).unwrap();
        let read = t.execute("clipboard.importPdf", &json!({"dataBase64": ai, "editingData": true}));
        if with_guide {
            let read = read.unwrap();
            assert_eq!((&read["count"], &read["warnings"]), (&json!(1), &json!([note])), "{read}");
        } else {
            let error = read.expect_err("nothing is left").to_string();
            assert!(error.contains(&format!("nothing is left to paste: {note}")), "{error}");
        }
        let ids = paste_in_place(&mut t);
        assert_eq!(ids.len(), 1);
        let pasted = node(&t, ids[0]);
        assert!(matches!(pasted.kind, NodeKind::Path { .. }), "{pasted:?}");
        assert_eq!(pasted.is_guide(), with_guide);
    }
}

/// When a layer's other art is all drawn too deep, its group stays if the clipping path paints or
/// the layer paints the clipping region. If neither paints, the group is dropped.
#[test]
fn the_painted_clipping_path_of_a_layer_drawn_too_deep_stays() {
    for (clip_painted, layer_painted) in [(false, false), (true, false), (false, true)] {
        let mut d = deep_symbols_document();
        let layer = d.layers[0].id;
        let mut clip = centered_square(&mut d, 0.0, "#ff0000");
        if !clip_painted {
            clip.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
        }
        if let NodeKind::Path { clipping, .. } = &mut clip.kind {
            *clipping = true;
        }
        let mut art = instance(&mut d, 0);
        for _ in 0..MAX_DEPTH - 4 {
            art = Node::group(d.alloc_id(), vec![art.into()]);
        }
        for n in [clip, art] {
            d.insert(Some(layer), usize::MAX, n).unwrap();
        }
        let look = d.node_mut(layer).unwrap();
        look.set_clips(true);
        look.opacity = 0.4;
        if layer_painted {
            look.appearance.set_fill(Paint::solid(Color::from_hex("#ffff00").unwrap()));
        }
        let mut warnings = vec![];
        super::super::place::group_styled_layers(&mut d, false, &mut warnings);
        assert_eq!(warnings, [vectorcraft_doc::depth::symbols_note()], "clip painted: {clip_painted}, layer painted: {layer_painted}");
        let left = d.layers[0].children().unwrap();
        assert_eq!(left.len(), usize::from(clip_painted || layer_painted), "clip painted: {clip_painted}, layer painted: {layer_painted}");
        assert!(left.iter().all(|n| n.clips() && n.opacity == 0.4));
    }
}

/// Pasted into a group where all the art that a clipping path clips is drawn too deep, the clip group
/// stays with that path alone if the path is visible and paints, or if the clip group or the group
/// pasted into paints the clipping region. If none paints, the paste is refused.
#[test]
fn a_paste_keeps_a_painted_clipping_path_whose_art_is_drawn_too_deep() {
    let yellow = || Paint::solid(Color::from_hex("#ffff00").unwrap());
    for (what, clip_painted, clip_visible, group_painted, target_painted) in [
        ("nothing paints", false, true, false, false),
        ("the clipping path paints", true, true, false, false),
        ("the clipping path is hidden", true, false, false, false),
        ("the clip group paints", false, true, true, false),
        ("the group pasted into paints", false, true, false, true),
    ] {
        let mut d = deep_symbols_document();
        let mut clip = centered_square(&mut d, 0.0, "#ff0000");
        clip.visible = clip_visible;
        if !clip_painted {
            clip.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
        }
        if let NodeKind::Path { clipping, .. } = &mut clip.kind {
            *clipping = true;
        }
        // In the first layer the instance is 30 deep and draws as deep as it can.
        let mut art = instance(&mut d, 0);
        for _ in 0..MAX_DEPTH - 5 {
            art = Node::group(d.alloc_id(), vec![art.into()]);
        }
        let mut clipped = Node::group(d.alloc_id(), vec![clip.into(), art.into()]);
        clipped.set_clips(true);
        if group_painted {
            clipped.appearance.set_fill(yellow());
        }
        let layer = d.layers[0].id;
        d.insert(Some(layer), usize::MAX, clipped).unwrap();
        assert!(!d.too_deep(None), "the file is within the caps");

        let mut t = session();
        t.load_clipboard(Clipboard::from_document(&d), &json!({}), "clipboard.importSvg").unwrap();
        let group = isolated_group(&mut t);
        if target_painted {
            doc_mut(&mut t).node_mut(group).unwrap().appearance.set_fill(yellow());
        }
        let pasted = t.execute("edit.pasteInPlace", &json!({}));
        if !((clip_painted && clip_visible) || group_painted || target_painted) {
            assert_eq!(pasted.unwrap_err().to_string(), crate::TOO_DEEP, "{what}");
            assert_eq!(node(&t, group).children().unwrap().len(), 1, "{what}");
            continue;
        }
        let pasted = pasted.unwrap_or_else(|e| panic!("{what}: {e}"));
        let note = json!(vectorcraft_doc::depth::symbols_note());
        assert!(pasted["warnings"].as_array().unwrap().contains(&note), "{what}: {pasted}");
        let into = node(&t, group);
        let left = &into.children().unwrap()[1];
        assert!(left.clips(), "{what}");
        assert!(matches!(left.children().unwrap()[0].kind, NodeKind::Path { clipping: true, .. }), "{what}");
        let mut instances = 0;
        left.walk(&mut |n| instances += usize::from(matches!(n.kind, NodeKind::SymbolInstance { .. })));
        assert_eq!(instances, 0, "{what}");
    }
}

/// The paste is refused if it would bring a deleted symbol back into its own document and make an
/// existing instance draw too deep. The instance stays in its group at either depth. Without that
/// instance, the same paste brings the symbol back.
#[test]
fn a_paste_that_draws_other_art_too_deep_is_refused() {
    let defines_it = |t: &Session| t.doc().unwrap().doc.symbols.iter().any(|s| s.name == "s0");
    for (name, use_parent) in [("innermost group (children 32 deep)", false), ("parent group (children 31 deep)", true)] {
        let mut t = session();
        *doc_mut(&mut t) = deep_symbols_document();
        let d = doc_mut(&mut t);
        let (layer, top) = (d.layers[0].id, instance(d, 0));
        let top = d.insert(Some(layer), usize::MAX, top).unwrap();
        t.execute("select.set", &json!({"ids": [top.0]})).unwrap();
        t.execute("edit.copy", &json!({})).unwrap();
        let innermost = deepest_isolated_group(&mut t);
        // The paste goes into the layer, where the pasted instance can be drawn.
        t.execute("object.exitIsolation", &json!({"all": true})).unwrap();
        let held = doc_mut(&mut t);
        held.symbols.retain(|s| s.name != "s0");
        let group = if use_parent { held.parent_of(innermost).unwrap() } else { innermost };

        let pasted = t.execute("edit.pasteInPlace", &json!({})).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!((&pasted["renamed"], defines_it(&t)), (&json!([]), true), "{name}: {pasted}");
        t.execute("edit.undo", &json!({})).unwrap();
        assert!(!defines_it(&t), "{name}");

        let held = doc_mut(&mut t);
        let missing = instance(held, 0);
        let missing = held.insert(Some(group), usize::MAX, missing).unwrap();
        let refused = t.execute("edit.pasteInPlace", &json!({})).expect_err(name);
        assert_eq!(refused.to_string(), crate::TOO_DEEP, "{name}");
        let ids: Vec<NodeId> = node(&t, group).children().unwrap().iter().map(|c| c.id).collect();
        assert_eq!((ids.len(), ids.last(), defines_it(&t)), (2, Some(&missing), false), "{name}");
    }
}

/// Art from a file brings its symbol in under another name when an instance here names a missing
/// symbol of that name. The paste then does not draw that instance, which would be too deep, and
/// leaves out only its own instance.
#[test]
fn a_symbol_from_a_file_does_not_draw_a_deep_instance_of_a_missing_one() {
    let mut d = deep_symbols_document();
    let layer = d.layers[0].id;
    let (square, top) = (centered_square(&mut d, 0.0, "#ff0000"), instance(&mut d, 0));
    for n in [square, top] {
        d.insert(Some(layer), usize::MAX, n).unwrap();
    }
    for (name, use_parent) in [("innermost group (children 32 deep)", false), ("parent group (children 31 deep)", true)] {
        let mut t = session();
        t.load_clipboard(Clipboard::from_document(&d), &json!({}), "clipboard.importSvg").unwrap();
        let innermost = deepest_isolated_group(&mut t);
        let group = if use_parent {
            let parent = t.doc().unwrap().doc.parent_of(innermost).unwrap();
            t.execute("object.isolate", &json!({"id": parent.0})).unwrap();
            parent
        } else {
            innermost
        };
        let held = doc_mut(&mut t);
        let missing = instance(held, 0);
        let missing = held.insert(Some(group), usize::MAX, missing).unwrap();
        let pasted = t.execute("edit.pasteInPlace", &json!({})).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(pasted["renamed"], json!([{"kind": "symbol", "from": "s0", "to": "s0 2"}]), "{name}");
        assert_eq!(pasted["warnings"], json!([vectorcraft_doc::depth::symbols_note()]), "{name}");
        let mut symbols: Vec<String> = t.doc().unwrap().doc.symbols.iter().map(|s| s.name.clone()).collect();
        symbols.sort();
        assert_eq!(symbols, ["s0 2", "s1", "s2", "s3"], "{name}");
        let into = node(&t, group);
        let [_, kept, square] = &into.children().unwrap()[..] else { panic!("{name}: the group holds three objects") };
        assert_eq!(kept.id, missing, "{name}");
        assert!(matches!(&kept.kind, NodeKind::SymbolInstance { symbol, .. } if symbol == "s0"), "{name}");
        assert!(matches!(square.kind, NodeKind::Path { .. }), "{name}");
        assert_eq!(pasted["ids"], json!([square.id.0]), "{name}");
    }
}

/// Where a pasted object is as deep as an object can be, a symbol instance and a pattern fill drawn
/// too deep and an opacity mask are left out with a warning, a compound path becomes one path, and
/// the rest is pasted, the path without its pattern fill too. With only a hidden path besides the
/// instance, the paste is refused.
#[test]
fn art_drawn_too_deep_in_the_deepest_group_is_left_out_with_a_warning() {
    use vectorcraft_doc::depth::{merged_note, symbols_note};
    for alone in [false, true] {
        let mut d = deep_symbols_document();
        let tile = instance(&mut d, 0);
        d.patterns.push(PatternDef { tile: Rect::new(100.0, 50.0, 300.0, 250.0), ..PatternDef::new("Deep", vec![tile.into()]) });
        let layer = d.layers[0].id;
        if alone {
            let mut hidden = centered_square(&mut d, 0.0, "#ff0000");
            hidden.visible = false;
            d.insert(Some(layer), usize::MAX, hidden).unwrap();
        } else {
            let mut filled = centered_square(&mut d, 0.0, "#ff0000");
            filled.appearance.set_fill(Paint::Pattern { pattern: "Deep".into(), xf: Default::default() });
            let mut masked = centered_square(&mut d, 20.0, "#00ff00");
            masked.extras_mut().mask = Some(Box::new(centered_mask()));
            let members = vec![centered_square(&mut d, 30.0, "#0000ff").into(), centered_square(&mut d, 40.0, "#0000ff").into()];
            let compound = Node::new(d.alloc_id(), NodeKind::Compound { children: members, rule: Default::default() });
            for n in [filled, masked, compound] {
                d.insert(Some(layer), usize::MAX, n).unwrap();
            }
        }
        let top = instance(&mut d, 0);
        d.insert(Some(layer), usize::MAX, top).unwrap();
        assert!(!d.too_deep(None), "the file is within the caps");

        let mut t = session();
        t.load_clipboard(Clipboard::from_document(&d), &json!({}), "clipboard.importSvg").unwrap();
        let innermost = deepest_isolated_group(&mut t);
        let pasted = t.execute("edit.pasteInPlace", &json!({}));
        if alone {
            assert_eq!(pasted.unwrap_err().to_string(), crate::TOO_DEEP);
            assert_eq!(node(&t, innermost).children().unwrap().len(), 1);
            continue;
        }
        let pasted = pasted.unwrap();
        assert_eq!(pasted["warnings"], json!([merged_note(), symbols_note()]));
        let ids: Vec<NodeId> = pasted["ids"].as_array().unwrap().iter().map(|id| NodeId(id.as_u64().unwrap())).collect();
        let group = node(&t, innermost);
        let held: Vec<NodeId> = group.children().unwrap().iter().skip(1).map(|c| c.id).collect();
        assert_eq!((ids.len(), &ids), (3, &held));
        let [filled, masked, compound] = [0, 1, 2].map(|i| node(&t, ids[i]));
        assert_eq!(filled.appearance.fill_paint(), Paint::None);
        assert!(masked.extras().mask.is_none() && masked.appearance.fill_paint() != Paint::None);
        assert!(matches!(compound.kind, NodeKind::Path { .. }), "{compound:?}");
        assert!(!t.doc().unwrap().doc.too_deep(None));
    }
}

/// An opacity mask on the group of a layer that is too deep where the group is pasted is left out
/// with a warning, and the art is pasted without it.
#[test]
fn a_mask_too_deep_where_art_is_pasted_is_left_out_with_a_warning() {
    let mut s = styled_layer_document(|l| {
        let mut mask = centered_mask();
        // Once the layer is a group in a layer, the mask's path is as deep as an object can be.
        for i in 0..MAX_DEPTH - 3 {
            mask.art = Arc::new(Node::group(NodeId(901 + i as u64), vec![mask.art]));
        }
        l.extras_mut().mask = Some(Box::new(mask));
    });
    let (mut t, read) = ai_on_the_clipboard(&mut s);
    assert_eq!(read, json!({"count": 2, "warnings": []}));
    isolated_group(&mut t);
    let pasted = t.execute("edit.pasteInPlace", &json!({})).unwrap();
    assert_eq!(pasted["warnings"], json!([vectorcraft_doc::depth::merged_note()]));
    let ids = pasted["ids"].as_array().unwrap();
    assert_eq!(ids.len(), 2);
    let look = node(&t, NodeId(ids[1].as_u64().unwrap()));
    assert_eq!((look.children().unwrap().len(), look.extras().mask.is_some()), (2, false));
}
