//! Save PDF › Create PDF layers (an optional content group per top-level layer, with its
//! visibility, print state and lock) and Advanced › Overprint (a graphics state that overprints
//! for the overprinting fills and strokes).

use craft::pdf::syntax::object::{Array, Dict, Name, ObjectIdentifier};
use craft_geom::{Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{Appearance, CharStyle, Document, Knockout, LayerColor, Node, NodeKind, TextObject};

use crate::export::{KNOCKOUT_BRUSHES, KNOCKOUT_SHAPES, KNOCKOUT_UNSHOWN, MAX_KNOCKOUT_MASK_OBJECTS};
use crate::*;

const RED: Color = Color::Rgb { r: 1.0, g: 0.0, b: 0.0 };
const GREEN: Color = Color::Rgb { r: 0.0, g: 1.0, b: 0.0 };
const BLUE: Color = Color::Rgb { r: 0.0, g: 0.0, b: 1.0 };

fn rect(d: &mut Document, x: f64, c: Color) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 10.0, x + 30.0, 40.0)), Appearance::basic(Paint::solid(c), Paint::None, 0.0))
}

/// Layers, bottom first: "Back" (red), "Hidden" (green; hidden and locked), "Notes" (blue; not
/// printed) and a template layer (grey).
fn layered() -> Document {
    let mut d = Document::new(200.0, 100.0);
    d.layers.clear();
    for (i, (name, c)) in [("Back", RED), ("Hidden", GREEN), ("Notes", BLUE), ("Template", Color::gray(0.5))].into_iter().enumerate() {
        let art = rect(&mut d, 10.0 + 40.0 * i as f64, c);
        let mut l = Node::layer(d.alloc_id(), name, LayerColor::Preset(i as u8));
        (l.visible, l.locked) = (name != "Hidden", name == "Hidden");
        if let NodeKind::Layer { children, printable, template, .. } = &mut l.kind {
            children.push(art.into());
            *printable = name != "Notes";
            *template = name == "Template";
        }
        d.layers.push(l.into());
    }
    d
}

fn export(d: &Document, v: Value) -> ExportReport {
    let settings: PdfSettings = serde_json::from_value(v).unwrap();
    export_with_report(d, &PdfOptions { settings, ..Default::default() }).unwrap()
}

/// The groups of `refs` (an array of the catalog's optional content properties) by name.
fn names(xref: &craft::pdf::syntax::xref::XRef, refs: Option<Array<'_>>) -> Vec<String> {
    let ids = refs.map(|a| a.raw_iter().filter_map(|i| i.as_obj_ref()).map(ObjectIdentifier::from).collect::<Vec<_>>()).unwrap_or_default();
    ids.into_iter()
        .map(|id| {
            let g = xref.get::<Dict<'_>>(id).unwrap();
            String::from_utf8(g.get::<craft::pdf::syntax::object::String<'_>>(b"Name").unwrap().as_bytes().to_vec()).unwrap()
        })
        .collect()
}

/// The catalog's `/OCProperties` of `bytes` (opened with `password`), if any.
fn oc_properties(bytes: &[u8], password: Option<&str>, f: impl FnOnce(Option<Dict<'_>>, &craft::pdf::syntax::xref::XRef)) {
    let file = crate::pages::open(bytes, password).unwrap();
    let xref = file.xref();
    let catalog = xref.get::<Dict<'_>>(xref.root_id()).unwrap();
    f(catalog.get::<Dict<'_>>(b"OCProperties"), xref);
}

/// The layers of an import: name, visible, printable, locked and fill colours of their art.
fn layers(d: &Document) -> Vec<(String, bool, bool, bool, Vec<Color>)> {
    d.layers
        .iter()
        .map(|l| {
            let printable = matches!(l.kind, NodeKind::Layer { printable: true, .. });
            let colors = l.children().unwrap().iter().filter_map(|n| n.appearance.fill().and_then(|f| f.paint.color())).collect();
            (l.name.clone().unwrap_or_default(), l.visible, printable, l.locked, colors)
        })
        .collect()
}

#[test]
fn create_layers_writes_a_group_per_layer_with_its_states() {
    let d = layered();
    let r = export(&d, json!({"createLayers": true, "compression": {"compressText": false}}));
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    oc_properties(&r.bytes, None, |props, xref| {
        let props = props.expect("/OCProperties");
        // Template layers aren't exported; the groups are in paint order, listed top first.
        assert_eq!(names(xref, props.get(b"OCGs")), ["Back", "Hidden", "Notes"]);
        let config = props.get::<Dict<'_>>(b"D").unwrap();
        assert_eq!(names(xref, config.get(b"Order")), ["Notes", "Hidden", "Back"]);
        assert_eq!(names(xref, config.get(b"OFF")), ["Hidden"], "hidden layers are off");
        assert_eq!(names(xref, config.get(b"Locked")), ["Hidden"]);
        assert!(config.get::<craft::pdf::syntax::object::String<'_>>(b"Name").is_some());
        let auto = config.get::<Array<'_>>(b"AS").unwrap().iter::<Dict<'_>>().next().unwrap();
        assert_eq!(auto.get::<Name<'_>>(b"Event").unwrap().as_ref(), b"Print");
        let print_state = |name: &str| {
            let ids =
                props.get::<Array<'_>>(b"OCGs").unwrap().raw_iter().filter_map(|i| i.as_obj_ref()).map(ObjectIdentifier::from).collect::<Vec<_>>();
            let g = ids
                .into_iter()
                .map(|id| xref.get::<Dict<'_>>(id).unwrap())
                .find(|g| g.get::<craft::pdf::syntax::object::String<'_>>(b"Name").unwrap().as_bytes() == name.as_bytes());
            let usage = g.unwrap().get::<Dict<'_>>(b"Usage").unwrap();
            usage.get::<Dict<'_>>(b"Print").unwrap().get::<Name<'_>>(b"PrintState").unwrap().as_ref().to_vec()
        };
        assert_eq!(print_state("Notes"), b"OFF", "non-printing layers aren't printed");
        assert_eq!(print_state("Back"), b"ON");
    });
    // Each layer's art is its group's optional content.
    let text = String::from_utf8_lossy(&r.bytes);
    assert_eq!(text.matches(" BDC ").count(), 3, "{text}");
    assert!(text.contains("/OC /VCoc0 BDC /x") && text.contains("/Properties<<"));
}

#[test]
fn pdf_layers_import_back_as_layers() {
    let d = layered();
    for password in [None, Some("secret")] {
        let mut set = json!({"createLayers": true});
        if let Some(p) = password {
            set["security"] = json!({"openPassword": p});
        }
        let bytes = export(&d, set).bytes;
        let opts = ImportOptions { password: password.map(str::to_string), ..Default::default() };
        let back = import_with_report(&bytes, &opts).unwrap().document;
        assert_eq!(
            layers(&back),
            [
                ("Back".to_string(), true, true, false, vec![RED]),
                ("Hidden".to_string(), false, true, true, vec![GREEN]),
                ("Notes".to_string(), true, false, false, vec![BLUE]),
            ],
            "password {password:?}"
        );
    }
}

/// A hidden layer written as a PDF layer places the live effects of its instances' symbol art,
/// also in a PDF/A-2b file at PDF 1.4 whose 17,000 pt page has it written as PDF 1.6: the symbol's
/// square from x = 10 to 40, which a Transform effect moves 100 pt right, is written from x = 110
/// to 140.
#[test]
fn a_hidden_layer_places_symbol_art_effects_when_a_long_page_raises_the_version() {
    let mut d = Document::new(17_000.0, 300.0);
    d.layers.clear();
    let mut square = rect(&mut d, 10.0, RED);
    square.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 100.0}), visible: true });
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Moved".into(), art: square.into() });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Moved".into(), xf: craft_geom::Affine::IDENTITY });
    let mut l = Node::layer(d.alloc_id(), "Hidden", LayerColor::Preset(0));
    l.visible = false;
    if let NodeKind::Layer { children, .. } = &mut l.kind {
        children.push(instance.into());
    }
    d.layers.push(l.into());
    for compatibility in [Compatibility::Pdf14, Compatibility::Pdf16] {
        let settings = PdfSettings { standard: Standard::PdfA2b, compatibility, create_layers: true, ..PdfSettings::default() };
        let r = export_with_report(&d, &PdfOptions { settings, created: Some(1_791_200_000), ..Default::default() }).unwrap();
        assert!(r.bytes.starts_with(b"%PDF-1.6"), "{compatibility:?}");
        let back = import_with_report(&r.bytes, &ImportOptions::default()).unwrap().document;
        let hidden = back.layers.iter().find(|l| l.name.as_deref() == Some("Hidden")).expect("the hidden layer");
        let art = hidden.children().unwrap();
        assert_eq!(art.len(), 1, "{compatibility:?}");
        let b = art[0].geometric_bounds().unwrap();
        assert!((b.x0 - 110.0).abs() < 0.1 && (b.x1 - 140.0).abs() < 0.1, "{compatibility:?}: {b:?}");
    }
}

/// The rows of `nodes` in paint order, depth first: `depth name visible` for layers, `depth fill`
/// for art.
fn tree(nodes: &[std::sync::Arc<Node>], depth: usize, out: &mut Vec<String>) {
    for n in nodes {
        match &n.kind {
            NodeKind::Layer { children, .. } => {
                out.push(format!("{depth} {} {}", n.name.clone().unwrap_or_default(), n.visible));
                tree(children, depth + 1, out);
            }
            _ => out.push(format!("{depth} {:?}", n.appearance.fill().and_then(|f| f.paint.color()))),
        }
    }
}

/// Sublayers are PDF layers listed under their layer's, hidden ones off with their art, and they
/// import back as sublayers (#372: other apps read a `.ai` file's PDF part).
#[test]
fn sublayers_are_nested_pdf_layers_and_import_back() {
    let mut d = Document::new(200.0, 100.0);
    d.layers.clear();
    let layer = |d: &mut Document, name: &str, visible: bool, children: Vec<Node>| {
        let mut l = Node::layer(d.alloc_id(), name, LayerColor::Preset(0));
        l.visible = visible;
        if let NodeKind::Layer { children: c, .. } = &mut l.kind {
            c.extend(children.into_iter().map(std::sync::Arc::new));
        }
        l
    };
    let deep = vec![rect(&mut d, 90.0, GREEN)];
    let deep = layer(&mut d, "Deep", true, deep);
    let sub = vec![rect(&mut d, 50.0, BLUE), deep];
    let sub = layer(&mut d, "Sub", false, sub);
    let main = vec![rect(&mut d, 10.0, RED), sub];
    let main = layer(&mut d, "Main", true, main);
    d.layers.push(main.into());
    let r = export(&d, json!({"createLayers": true, "compression": {"compressText": false}}));
    oc_properties(&r.bytes, None, |props, xref| {
        let props = props.expect("/OCProperties");
        assert_eq!(names(xref, props.get(b"OCGs")), ["Main", "Sub", "Deep"]);
        assert_eq!(names(xref, props.get::<Dict<'_>>(b"D").unwrap().get(b"OFF")), ["Sub"]);
    });
    let text = String::from_utf8_lossy(&r.bytes);
    let order = text.split("/Order").nth(1).and_then(|o| o.split("]/").next()).unwrap().to_string();
    assert_eq!(order.matches('[').count(), 3, "each layer's sublayers in an array after it: {order}");
    let mut got = vec![];
    tree(&import(&r.bytes).unwrap().layers, 0, &mut got);
    // Paint order, as it was.
    let fill = |depth, c: Color| format!("{depth} {:?}", Some(c));
    assert_eq!(got, ["0 Main true".to_string(), fill(1, RED), "1 Sub false".into(), fill(2, BLUE), "2 Deep true".into(), fill(3, GREEN)]);
}

/// The clip path of a clipping layer goes round all its sublayers in the PDF. The art of each one
/// imports back on its own sublayer, a hidden one's too, under the clipping path of their layer.
#[test]
fn the_sublayers_of_a_clipping_layer_import_back_with_their_art() {
    let mut d = Document::new(200.0, 100.0);
    d.layers.clear();
    let mut layer = |name: &str, visible: bool, clips: bool, children: Vec<Node>| {
        let mut l = Node::layer(d.alloc_id(), name, LayerColor::Preset(0));
        l.visible = visible;
        if let NodeKind::Layer { children: c, clip, .. } = &mut l.kind {
            *clip = clips;
            c.extend(children.into_iter().map(std::sync::Arc::new));
        }
        l
    };
    let fill = |id: u64, x: f64, c: Color| {
        let r = shapes::rectangle(Rect::new(x, 10.0, x + 30.0, 40.0));
        Node::path(vectorcraft_doc::NodeId(id), r, Appearance::basic(Paint::solid(c), Paint::None, 0.0))
    };
    let below = layer("Below", true, false, vec![fill(1001, 20.0, RED)]);
    let above = layer("Above", false, false, vec![fill(1002, 60.0, BLUE)]);
    let oval = shapes::ellipse(Rect::new(10.0, 0.0, 100.0, 45.0));
    let oval = NodeKind::Path { path: oval, rule: craft_geom::FillRule::NonZero, live: None, clipping: true, guide: false };
    let oval = Node::new(vectorcraft_doc::NodeId(1003), oval);
    let main = layer("Main", true, true, vec![oval, below, above]);
    d.layers.push(main.into());
    let r = export(&d, json!({"createLayers": true}));
    let mut got = vec![];
    tree(&import(&r.bytes).unwrap().layers, 0, &mut got);
    // The clipping path has no fill of its own.
    let fill = |c: Color| format!("2 {:?}", Some(c));
    assert_eq!(got, ["0 Main true".to_string(), "1 None".into(), "1 Below true".into(), fill(RED), "1 Above false".into(), fill(BLUE)]);
    let back = import(&r.bytes).unwrap();
    assert!(matches!(back.layers[0].kind, NodeKind::Layer { clip: true, .. }));
    assert!(back.layers[0].children().unwrap()[0].is_clipping_path());
}

/// The sublayers in a clipping group are PDF layers, except when the group is hidden: their art is
/// not written, so a layer for it would show nothing.
#[test]
fn sublayers_in_a_hidden_clipping_group_are_not_pdf_layers() {
    for (visible, expected) in [(true, vec!["Main", "Sub"]), (false, vec!["Main"])] {
        let mut d = Document::new(200.0, 100.0);
        d.layers.clear();
        let mut sub = Node::layer(d.alloc_id(), "Sub", LayerColor::Preset(0));
        sub.children_mut().unwrap().push(rect(&mut d, 50.0, BLUE).into());
        let clip = rect(&mut d, 40.0, GREEN);
        let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![clip.into(), sub.into()], clip: true });
        group.visible = visible;
        let mut main = Node::layer(d.alloc_id(), "Main", LayerColor::Preset(0));
        *main.children_mut().unwrap() = vec![rect(&mut d, 10.0, RED).into(), group.into()];
        d.layers.push(main.into());
        let r = export(&d, json!({"createLayers": true}));
        oc_properties(&r.bytes, None, |props, xref| {
            assert_eq!(names(xref, props.expect("/OCProperties").get(b"OCGs")), expected, "visible: {visible}");
        });
    }
}

/// A sublayer whose clipping path is off the page has its content in the file also in a layer whose
/// members knock each other out: one in a clip group that does not, and one that clips itself.
#[test]
fn a_sublayer_clipped_off_the_page_is_written_in_a_knockout_layer() {
    for in_group in [true, false] {
        let fills = [Knockout::Off, Knockout::On].map(|knockout| {
            let mut d = Document::new(200.0, 100.0);
            d.layers.clear();
            let clip = rect(&mut d, 400.0, GREEN);
            let art = rect(&mut d, 50.0, BLUE);
            let mut sub = Node::layer(d.alloc_id(), "Sub", LayerColor::Preset(0));
            let member = if in_group {
                *sub.children_mut().unwrap() = vec![art.into()];
                let mut group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![clip.into(), sub.into()], clip: true });
                group.knockout = Knockout::Off;
                group
            } else {
                *sub.children_mut().unwrap() = vec![clip.into(), art.into()];
                sub.set_clips(true);
                sub
            };
            let mut main = Node::layer(d.alloc_id(), "Main", LayerColor::Preset(0));
            main.knockout = knockout;
            *main.children_mut().unwrap() = vec![rect(&mut d, 10.0, RED).into(), member.into()];
            d.layers.push(main.into());
            let r = export(&d, json!({"createLayers": true, "compression": {"compressText": false}}));
            let what = format!("{knockout:?}, in a clip group: {in_group}");
            oc_properties(&r.bytes, None, |props, xref| {
                assert_eq!(names(xref, props.expect("/OCProperties").get(b"OCGs")), ["Main", "Sub"], "{what}");
            });
            // The resource that marks the second layer's content is there only where content uses it.
            let text = String::from_utf8_lossy(&r.bytes);
            assert!(text.contains("/VCoc1 "), "{what}: the sublayer has content");
            text.matches("\nf\n").count()
        });
        // The red rectangle and the sublayer's blue one.
        assert_eq!(fills, [2, 2], "filled paths, in a clip group: {in_group}");
    }
}

#[test]
fn identical_layers_stay_apart() {
    let mut d = Document::new(200.0, 100.0);
    d.layers.clear();
    for name in ["One", "Two"] {
        let art = rect(&mut d, 10.0, RED);
        let mut l = Node::layer(d.alloc_id(), name, LayerColor::Preset(0));
        if let NodeKind::Layer { children, .. } = &mut l.kind {
            children.push(art.into());
        }
        d.layers.push(l.into());
    }
    let back = import(&export(&d, json!({"createLayers": true})).bytes).unwrap();
    let got: Vec<(String, usize)> = back.layers.iter().map(|l| (l.name.clone().unwrap_or_default(), l.children().unwrap().len())).collect();
    assert_eq!(got, [("One".to_string(), 1), ("Two".to_string(), 1)]);
}

#[test]
fn without_pdf_layers_the_layers_are_plain_page_content() {
    let mut d = layered();
    for (v, warning) in [
        (json!({}), None),
        (json!({"createLayers": true, "compatibility": "1.4"}), Some("1.5")),
        (json!({"createLayers": true, "compatibility": "1.5"}), None),
    ] {
        let r = export(&d, v.clone());
        let mut has = false;
        oc_properties(&r.bytes, None, |props, _| has = props.is_some());
        assert_eq!(has, v["createLayers"] == json!(true) && warning.is_none(), "{v}");
        match warning {
            Some(w) => assert!(r.setting_notes.iter().any(|x| x.contains(w)), "{v}: {:?}", r.setting_notes),
            None => assert!(r.warnings.is_empty() && r.setting_notes.is_empty(), "{v}: {:?} {:?}", r.warnings, r.setting_notes),
        }
    }
    // A knockout page group draws objects, not layers.
    d.page_knockout = true;
    let r = export(&d, json!({"createLayers": true}));
    oc_properties(&r.bytes, None, |props, _| assert!(props.is_none()));
    assert!(r.setting_notes.iter().any(|w| w.contains("knockout page group")), "{:?}", r.setting_notes);
}

#[test]
fn pdf_a_layers_have_no_automatic_states() {
    let r = export(&layered(), json!({"standard": "pdfA2b", "createLayers": true}));
    oc_properties(&r.bytes, None, |props, _| {
        let config = props.unwrap().get::<Dict<'_>>(b"D").unwrap();
        assert!(config.get::<Array<'_>>(b"AS").is_none() && config.get::<craft::pdf::syntax::object::String<'_>>(b"Name").is_some());
    });
}

#[test]
fn pdf_x4_keeps_pdf_layers_and_x1a_refuses_them() {
    let d = layered();
    let r = export(&d, json!({"standard": "pdfX4", "compatibility": "1.6", "createLayers": true}));
    assert!(r.bytes.starts_with(b"%PDF-1.6"));
    oc_properties(&r.bytes, None, |props, xref| {
        let props = props.expect("/OCProperties");
        assert_eq!(names(xref, props.get(b"OCGs")), ["Back", "Hidden", "Notes"]);
        assert!(props.get::<Dict<'_>>(b"D").unwrap().get::<Array<'_>>(b"AS").is_none());
    });
    let set: PdfSettings = serde_json::from_value(json!({"standard": "pdfX1a", "compatibility": "1.4", "createLayers": true})).unwrap();
    assert!(matches!(export_with_report(&d, &PdfOptions { settings: set, ..Default::default() }), Err(PdfError::BadSetting(_))));
}

/// The painted paths of `d`: their bounds' corner and colour, in order.
fn leaves(d: &Document) -> Vec<(i32, i32, Option<[u8; 4]>)> {
    let mut out = vec![];
    d.walk(|n| {
        if let Some(b) = n.path_data().and_then(|p| p.bounds()) {
            let paint = n.appearance.fill().map(|f| f.paint.clone()).or_else(|| n.appearance.stroke().map(|s| s.paint.clone()));
            out.push((b.x0.round() as i32, b.y0.round() as i32, paint.and_then(|p| p.color()).map(|c| c.to_rgba8(1.0))));
        }
    });
    out.sort_by_key(|l| (l.0, l.1));
    out
}

#[test]
fn layered_art_imports_as_it_was_drawn() {
    let mut d = layered();
    d.layers = d.layers.iter().map(|l| Node { visible: true, ..(**l).clone() }.into()).collect();
    let plain = leaves(&import(&export(&d, json!({"includeNonPrinting": true})).bytes).unwrap());
    assert_eq!(plain.len(), 3);
    assert_eq!(leaves(&import(&export(&d, json!({"createLayers": true})).bytes).unwrap()), plain, "the marks draw nothing");
}

/// A rectangle whose fill overprints, one whose stroke does, a plain one and type whose
/// characters' fill overprints, filled with `fill` (the overprinting rectangle).
fn overprinting(fill: Color) -> Document {
    let mut d = Document::new(300.0, 100.0);
    let l = d.layers[0].id;
    let mut a = rect(&mut d, 10.0, fill);
    if let Some(f) = a.appearance.fill_mut() {
        f.overprint = true;
    }
    let mut b =
        Node::path(d.alloc_id(), shapes::rectangle(Rect::new(50.0, 10.0, 80.0, 40.0)), Appearance::basic(Paint::None, Paint::solid(BLUE), 2.0));
    if let Some(s) = b.appearance.stroke_mut() {
        s.overprint = true;
    }
    let c = rect(&mut d, 90.0, GREEN);
    let style = CharStyle { size: 24.0, fill: Paint::solid(Color::BLACK), overprint_fill: true, ..Default::default() };
    let t = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(130.0, 40.0), "Ink", style))));
    for (i, n) in [a, b, c, t].into_iter().enumerate() {
        d.insert(Some(l), i, n).unwrap();
    }
    d
}

/// The uncompressed export of `d` with `v`: the overprinting graphics states it defines, and the
/// forms that set one. The only warning about them is that their RGB colors knock out.
fn overprints(d: &Document, v: Value) -> (usize, usize) {
    let mut v = v;
    v["compression"] = json!({"compressText": false});
    let r = export(d, v);
    let text = String::from_utf8_lossy(&r.bytes).into_owned();
    let states = text.matches("/Type/ExtGState/OP true/op true/OPM 1").count();
    let warnings: Vec<_> = r.warnings.iter().filter(|w| w.contains("overprint")).collect();
    assert_eq!(warnings, vec![crate::export::SOLIDS_KNOCK_OUT; states]);
    (states, text.matches("stream\n/VCop gs\n").count())
}

#[test]
fn overprint_preserve_writes_an_overprinting_graphics_state() {
    let d = overprinting(RED);
    assert_eq!(overprints(&d, json!({})), (1, 3), "the fill, the stroke and the characters' fill");
    assert_eq!(overprints(&d, json!({"advanced": {"overprint": "discard"}})), (0, 0));
    assert_eq!(overprints(&overprinting(RED), json!({"createLayers": true})), (1, 3), "with PDF layers too");
    // Nothing overprints: no graphics state.
    assert_eq!(overprints(&layered(), json!({})), (0, 0));
}

/// The canvas draws a fill or stroke with a blend mode of its own in that mode only. Spot inks take some
/// modes as Normal, so paint in those still overprints them. Paint in an object with a blend mode
/// overprints, and the result blends.
#[test]
fn a_fill_or_stroke_in_a_blend_mode_overprints_only_where_spot_inks_take_the_mode_as_normal() {
    let [rectangle, line, text] = [0, 1, 3];
    let marked = |object: usize, blend: &dyn Fn(&mut Node)| {
        let mut d = overprinting(RED);
        let id = d.layers[0].children().unwrap()[object].id;
        blend(d.node_mut(id).unwrap());
        overprints(&d, json!({})).1
    };
    for mode in BlendMode::ALL {
        let normal_on_spots = matches!(
            mode,
            BlendMode::Normal
                | BlendMode::Difference
                | BlendMode::Exclusion
                | BlendMode::Hue
                | BlendMode::Saturation
                | BlendMode::Color
                | BlendMode::Luminosity
        );
        let forms = if normal_on_spots { 3 } else { 2 };
        assert_eq!(marked(rectangle, &|n| n.appearance.fill_mut().unwrap().blend = mode), forms, "the fill in {mode:?}");
        assert_eq!(marked(line, &|n| n.appearance.stroke_mut().unwrap().blend = mode), forms, "the stroke in {mode:?}");
        for object in [rectangle, line, text] {
            assert_eq!(marked(object, &|n| n.blend = mode), 3, "object {object} in {mode:?}");
        }
    }
}

#[test]
fn white_overprint_is_discarded_as_the_document_setup_says() {
    let mut d = overprinting(Color::WHITE);
    assert!(d.setup.discard_white_overprint);
    assert_eq!(overprints(&d, json!({})).1, 2, "the white fill knocks out");
    d.setup.discard_white_overprint = false;
    assert_eq!(overprints(&d, json!({})).1, 3);
}

#[test]
fn a_white_spot_ink_keeps_overprinting_under_discard_white_overprint() {
    let white = Color::cmyk(0.0, 0.0, 0.0, 0.0);
    let mut d = overprinting(white);
    d.swatches.push(vectorcraft_color::Swatch { name: "Opaque White".into(), paint: Paint::solid(white), global: true, spot: true });
    let paint = |d: &mut Document, p: &Paint| {
        for n in std::sync::Arc::make_mut(&mut d.layers[0]).children_mut().into_iter().flatten() {
            let n = std::sync::Arc::make_mut(n);
            if let Some(f) = n.appearance.fill_mut().filter(|f| f.overprint) {
                f.paint = p.clone();
            }
            if let NodeKind::Text(t) = &mut n.kind {
                t.runs.iter_mut().for_each(|r| r.style.fill = p.clone());
            }
        }
    };
    paint(&mut d, &Paint::solid(white));
    assert_eq!(overprints(&d, json!({})).1, 1, "paper white fills and characters knock out");
    paint(&mut d, &Paint::Solid { color: white, swatch: Some("Opaque White".into()), tint: 1.0 });
    assert_eq!(overprints(&d, json!({})).1, 3, "a white spot ink overprints, characters too");
}

#[test]
fn contour_fallback_overprints_according_to_its_solid_paint() {
    use vectorcraft_color::{ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop, Swatch};

    let white = Color::cmyk(0.0, 0.0, 0.0, 0.0);
    let mut d = overprinting(white);
    d.swatches.push(Swatch { name: "Opaque White".into(), paint: Paint::solid(white), global: true, spot: true });
    d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
    for (spot, discard, expected) in [(false, true, 0), (false, false, 4), (true, true, 4)] {
        d.setup.discard_white_overprint = discard;
        let mut stop = GradientStop::new(0.0, white);
        stop.swatch = spot.then(|| "Opaque White".into());
        stop.tint = if spot { 0.5 } else { 1.0 };
        let gradient = Gradient::new(GradientKind::Contour, vec![stop, GradientStop::new(1.0, Color::BLACK)]);
        let mut bad_outline = shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0));
        for _ in 0..1000 {
            bad_outline.subpaths.extend(shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0)).subpaths);
        }
        let mut contour = GradientPaint::new(gradient);
        let layer = std::sync::Arc::make_mut(&mut d.layers[0]);
        for n in layer.children_mut().into_iter().flatten() {
            let n = std::sync::Arc::make_mut(n);
            if let Some(f) = n.appearance.fill_mut().filter(|f| f.overprint) {
                let NodeKind::Path { path, .. } = &mut n.kind else { panic!("expected a path") };
                *path = bad_outline.clone();
                f.paint = Paint::Gradient(Box::new(contour.clone()));
            }
            // An invalid distance forces the same sampling failure for short stroke and glyph outlines.
            contour.contour = Some(ContourGradient { distance: 0.0, ..ContourGradient::default() });
            let paint = Paint::Gradient(Box::new(contour.clone()));
            if let Some(s) = n.appearance.stroke_mut().filter(|s| s.overprint) {
                s.paint = paint.clone();
            }
            if let NodeKind::Text(t) = &mut n.kind {
                for run in &mut t.runs {
                    run.style.fill = paint.clone();
                    run.style.stroke = paint.clone();
                    run.style.stroke_width = 1.0;
                    run.style.overprint_stroke = true;
                }
            }
        }
        let r = export(&d, json!({"compression": {"compressText": false}}));
        assert!(r.warnings.iter().any(|w| w.contains("uses its first color stop")), "{:?}", r.warnings);
        let text = String::from_utf8_lossy(&r.bytes);
        assert_eq!(text.matches("stream\n/VCop gs\n").count(), expected, "spot={spot}, discard={discard}");
    }
}

#[test]
fn a_rasterized_contour_keeps_overprinting_with_a_white_first_stop() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};

    let white = Color::cmyk(0.0, 0.0, 0.0, 0.0);
    let mut d = overprinting(white);
    let gradient = Gradient::new(GradientKind::Contour, vec![GradientStop::new(0.0, white), GradientStop::new(1.0, Color::BLACK)]);
    let layer = std::sync::Arc::make_mut(&mut d.layers[0]);
    let node = std::sync::Arc::make_mut(&mut layer.children_mut().unwrap()[0]);
    node.appearance.fill_mut().unwrap().paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
    let r = export(&d, json!({"compression": {"compressText": false}}));
    assert!(r.warnings.iter().any(|w| w.contains("exported as raster images")), "{:?}", r.warnings);
    assert_eq!(String::from_utf8_lossy(&r.bytes).matches("stream\n/VCop gs\n").count(), 3);
}

#[test]
fn pdf_a_overprint_mode_is_0() {
    let r = export(&overprinting(RED), json!({"standard": "pdfA2b", "compression": {"compressText": false}}));
    let text = String::from_utf8_lossy(&r.bytes);
    assert!(text.contains("/OP true/op true/OPM 0") && !text.contains("/OPM 1"));
}

#[test]
fn overprinting_art_imports_as_it_was_drawn() {
    let d = overprinting(RED);
    // What is drawn (a form's bounds may come back as an unpainted clipping path).
    let painted = |bytes: &[u8]| leaves(&import(bytes).unwrap()).into_iter().filter(|l| l.2.is_some()).collect::<Vec<_>>();
    let plain = painted(&export(&d, json!({"advanced": {"overprint": "discard"}})).bytes);
    for v in [json!({}), json!({"createLayers": true})] {
        assert_eq!(painted(&export(&d, v.clone()).bytes), plain, "{v}: the marks draw nothing");
    }
}

/// The `/BBox` of each form of the uncompressed `bytes`, in the order written.
fn form_boxes(bytes: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(bytes);
    text.split("/Subtype/Form").skip(1).filter_map(|d| Some(d.split("/BBox[").nth(1)?.split(']').next()?.to_string())).collect()
}

/// A layer `name` that holds `children`.
fn layer_of(d: &mut Document, name: &str, children: Vec<Node>) -> Node {
    let mut l = Node::layer(d.alloc_id(), name, LayerColor::Preset(0));
    if let NodeKind::Layer { children: c, .. } = &mut l.kind {
        c.extend(children.into_iter().map(std::sync::Arc::new));
    }
    l
}

/// A path without a fill round `b`, with a stroke of `width`.
fn outline(d: &mut Document, b: Rect, width: f64) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(b), Appearance::basic(Paint::None, Paint::solid(BLUE), width))
}

/// `art` in a clipping path across the page, which has a hole at x 80 to 150 and y 5 to 60.
fn clipped_with_hole(d: &mut Document, art: Vec<Node>) -> Node {
    let path = craft_geom::BezPath::from_svg("M0 0L190 0L190 100L0 100Z M80 5L80 60L150 60L150 5Z").unwrap();
    let clip = Node::path(d.alloc_id(), craft_geom::PathData::from_bezpath(&path), Appearance::basic(Paint::None, Paint::None, 0.0));
    let mut group = Node::group(d.alloc_id(), std::iter::once(clip).chain(art).map(std::sync::Arc::new).collect());
    group.set_clips(true);
    group
}

/// `fill` with a stroke of 20 pt at zero opacity.
fn clear_stroke(fill: Paint) -> Appearance {
    let mut a = Appearance::basic(fill, Paint::solid(GREEN), 20.0);
    a.stroke_mut().unwrap().opacity = 0.0;
    a
}

/// A placed document in a frame of 40 × 20 pt.
fn placed_document(d: &mut Document) -> Node {
    let placed = vectorcraft_doc::PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new("/art/placed.vectorcraft"),
        key: "placed-1".into(),
        bounding: true,
        page_box: vectorcraft_doc::placed_document::PageBox::Crop,
        width: 40.0,
        height: 20.0,
        xf: craft_geom::Affine::IDENTITY,
        placement: Default::default(),
    };
    Node::new(d.alloc_id(), NodeKind::PlacedDocument(Box::new(placed)))
}

/// The document `d` exported with its layers as PDF layers, uncompressed.
fn with_layers(d: &Document) -> Vec<u8> {
    export(d, json!({"createLayers": true, "compression": {"compressText": false}})).bytes
}

fn only_layer_form(text: &str) -> (&str, &str) {
    let mut forms =
        text.split("/Subtype/Form").skip(1).filter_map(|form| form.split_once("stream\n")).filter(|(dict, _)| dict.contains("/VCLayer true"));
    let (dict, stream) = forms.next().expect("the layer form");
    assert!(forms.next().is_none());
    (dict.split("/BBox[").nth(1).unwrap().split(']').next().unwrap(), stream.split("endstream").next().unwrap())
}

/// #15758: programs take the box of a layer's form for the size of the layer, so it is the box of the
/// layer's art, y up from the bottom of the page.
#[test]
fn a_layers_form_is_as_large_as_its_art() {
    let mut d = Document::new(1000.0, 1000.0);
    d.layers.clear();
    for (name, b, c) in [("Red", Rect::new(100.0, 100.0, 150.0, 300.0), RED), ("Blue", Rect::new(600.0, 700.0, 800.0, 750.0), BLUE)] {
        let art = Node::path(d.alloc_id(), shapes::rectangle(b), Appearance::basic(Paint::solid(c), Paint::None, 0.0));
        let l = layer_of(&mut d, name, vec![art]);
        d.layers.push(l.into());
    }
    let mut boxes = form_boxes(&with_layers(&d));
    boxes.sort();
    assert_eq!(boxes, ["100 700 150 900", "600 250 800 300"]);
}

#[test]
fn a_layers_form_contains_the_rounded_art_of_a_distant_artboard() {
    let x = 16_777_216.0;
    let mut d = Document::new(200.0, 100.0);
    d.artboards[0].rect = Rect::new(x, 0.0, x + 200.0, 100.0);
    let art = rect(&mut d, x + 13.0, RED);
    d.insert(d.default_layer(), 0, art).unwrap();

    let bytes = with_layers(&d);
    let text = String::from_utf8_lossy(&bytes);
    let (bbox, stream) = only_layer_form(&text);
    let number = |v: &str| v.parse::<f64>().unwrap();
    let bbox: Vec<_> = bbox.split_ascii_whitespace().map(number).collect();
    let [x0, y0, x1, y1] = bbox[..] else { panic!("layer box: {bbox:?}") };
    // The points of the path in page space: a line of the stream can hold several operators.
    let (mut to_page, mut points, mut numbers) = (craft_geom::Affine::IDENTITY, vec![], vec![]);
    for word in stream.split_ascii_whitespace() {
        if let Ok(v) = word.parse::<f64>() {
            numbers.push(v);
            continue;
        }
        match (word, numbers.as_slice()) {
            ("cm", &[a, b, c, d, e, f]) => to_page *= craft_geom::Affine::new([a, b, c, d, e, f]),
            ("m" | "l", &[x, y]) => points.push(to_page * Point::new(x, y)),
            _ => {}
        }
        numbers.clear();
    }
    assert!(points.len() >= 4, "{stream}");
    assert!(points.iter().any(|p| p.x < 13.0 || p.x > 43.0), "{points:?}");
    for p in points {
        assert!(x0 <= p.x && p.x <= x1 && y0 <= p.y && p.y <= y1, "{p:?} outside {bbox:?}");
    }
}

/// The box of a layer's form takes in strokes, leaves out what a clip, the page's edge or a hidden
/// object hides, ends on whole units outside the art, and is the page's for a layer that shows nothing
/// on it or whose art has no certain bounds.
#[test]
fn a_layers_form_bounds_what_the_layer_shows_on_the_page() {
    type Art = fn(&mut Document) -> Vec<Node>;
    let page = "0 0 200 100";
    let cases: [(&str, Art, &str); _] = [
        (
            "art smaller than its clip",
            |d| {
                // The clip also hides an object on each side of it.
                let clip = outline(d, Rect::new(5.0, 5.0, 150.0, 95.0), 0.0);
                let clip = Node { appearance: Appearance::basic(Paint::None, Paint::None, 0.0).into(), ..clip };
                let art = [10.0, -40.0, 160.0].map(|x| rect(d, x, RED).into());
                let mut group = Node::group(d.alloc_id(), std::iter::once(clip.into()).chain(art).collect());
                group.set_clips(true);
                vec![group]
            },
            "10 60 40 90",
        ),
        (
            "a hidden brush",
            |d| {
                let mut n = outline(d, Rect::new(50.0, 40.0, 90.0, 60.0), 3.0);
                n.appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
                n.visible = false;
                vec![rect(d, 10.0, RED), n]
            },
            "10 60 40 90",
        ),
        ("a stroke", |d| vec![outline(d, Rect::new(20.0, 10.0, 50.0, 40.0), 4.0)], "18 58 52 92"),
        ("fractions", |d| vec![outline(d, Rect::new(10.9, 10.9, 20.1, 20.1), 1.0)], "10 79 21 90"),
        ("art across the page's edge", |d| vec![rect(d, -20.0, RED)], "0 60 10 90"),
        ("art past the page", |d| vec![rect(d, -50.0, RED)], page),
        ("art on and off the page", |d| vec![rect(d, 10.0, RED), rect(d, -50.0, BLUE)], "10 60 40 90"),
        ("nothing", |_| vec![], page),
        ("a placed document, whose art can reach past its frame", |d| vec![rect(d, 10.0, RED), placed_document(d)], page),
        (
            "an unpainted path",
            |d| {
                let bare = outline(d, Rect::new(5.0, 5.0, 195.0, 95.0), 0.0);
                vec![rect(d, 10.0, RED), Node { appearance: Appearance::basic(Paint::None, Paint::None, 0.0).into(), ..bare }]
            },
            "10 60 40 90",
        ),
        ("a hidden object", |d| vec![rect(d, 10.0, RED), Node { visible: false, ..rect(d, 90.0, BLUE) }], "10 60 40 90"),
        (
            "a group at zero opacity",
            |d| {
                let blue = rect(d, 90.0, BLUE);
                let mut group = Node::group(d.alloc_id(), vec![blue.into()]);
                group.opacity = 0.0;
                vec![rect(d, 10.0, RED), group]
            },
            "10 60 40 90",
        ),
        (
            "a pattern whose clipping path is not the first of its group",
            |d| {
                let line = outline(d, Rect::new(0.0, 0.0, 10.0, 0.0), 0.0);
                let mut clip = outline(d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
                clip.set_clipping_path(true);
                let bare = Appearance::basic(Paint::None, Paint::None, 0.0);
                let [line, clip] = [line, clip].map(|n| Node { appearance: bare.clone().into(), ..n });
                let mut square = outline(d, Rect::new(0.0, 0.0, 10.0, 10.0), 0.0);
                square.appearance = Appearance::basic(Paint::solid(RED), Paint::None, 0.0).into();
                let mut tile = Node::group(d.alloc_id(), vec![line.into(), clip.into(), square.into()]);
                tile.set_clips(true);
                d.patterns.push(vectorcraft_doc::PatternDef {
                    tile: Rect::new(0.0, 0.0, 10.0, 10.0),
                    ..vectorcraft_doc::PatternDef::new("Tile", vec![tile.into()])
                });
                let mut n = outline(d, Rect::new(50.0, 40.0, 90.0, 60.0), 0.0);
                let paint = Paint::Pattern { pattern: "Tile".into(), xf: craft_geom::Affine::IDENTITY };
                n.appearance = Appearance::basic(paint, Paint::None, 0.0).into();
                vec![n]
            },
            "50 40 90 60",
        ),
        (
            "a clip whose paint is clear",
            |d| {
                let mut clip = outline(d, Rect::new(5.0, 5.0, 150.0, 95.0), 4.0);
                clip.appearance = Appearance::basic(Paint::solid(GREEN), Paint::solid(GREEN), 4.0).into();
                clip.appearance.fill_mut().unwrap().opacity = 0.0;
                clip.appearance.stroke_mut().unwrap().opacity = 0.0;
                let mut group = Node::group(d.alloc_id(), vec![clip.into(), rect(d, 10.0, RED).into()]);
                group.set_clips(true);
                vec![group]
            },
            "10 60 40 90",
        ),
        (
            "clipping type whose paint is clear",
            |d| {
                // Its characters cover the page from left to right.
                let t = TextObject::point(Point::new(-20.0, 80.0), "HHHH", CharStyle { size: 110.0, fill: Paint::None, ..Default::default() });
                let mut clip = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
                clip.appearance = Appearance::basic(Paint::solid(GREEN), Paint::None, 0.0).into();
                clip.appearance.fill_mut().unwrap().opacity = 0.0;
                let mut group = Node::group(d.alloc_id(), vec![clip.into(), rect(d, 10.0, RED).into()]);
                group.set_clips(true);
                vec![group]
            },
            "10 60 40 90",
        ),
        (
            "a clip",
            |d| {
                let (clip, art) = (rect(d, 10.0, RED), outline(d, Rect::new(0.0, 0.0, 150.0, 80.0), 40.0));
                let mut group = Node::group(d.alloc_id(), vec![clip.into(), art.into()]);
                group.set_clips(true);
                vec![group]
            },
            "10 60 40 90",
        ),
        (
            "art in the hole of a clip, in a group and by itself",
            |d| {
                let inner = rect(d, 85.0, BLUE);
                let inner = Node::group(d.alloc_id(), vec![inner.into()]);
                let art = vec![rect(d, 10.0, RED), rect(d, 100.0, BLUE), inner];
                vec![clipped_with_hole(d, art)]
            },
            "10 60 40 90",
        ),
        (
            "art across the edge of a clip's hole",
            |d| {
                let art = vec![rect(d, 60.0, RED), rect(d, 100.0, BLUE)];
                vec![clipped_with_hole(d, art)]
            },
            "60 60 90 90",
        ),
        (
            "a clip in the hole of another clip",
            |d| {
                let (clip, art) = (rect(d, 90.0, RED), rect(d, 100.0, BLUE));
                let mut group = Node::group(d.alloc_id(), vec![clip.into(), art.into()]);
                group.set_clips(true);
                let art = vec![rect(d, 10.0, RED), group];
                vec![clipped_with_hole(d, art)]
            },
            "10 60 40 90",
        ),
        (
            "art after a clip with a hole",
            |d| {
                let art = vec![rect(d, 10.0, RED)];
                vec![clipped_with_hole(d, art), rect(d, 100.0, BLUE)]
            },
            "10 60 130 90",
        ),
        (
            "art from far off the page that ends just before a clip's edge",
            |d| {
                // The clip has a notch at x 80 to 150, down to y 60.
                let clip = craft_geom::BezPath::from_svg("M0 0L80 0L80 60L150 60L150 0L190 0L190 100L0 100Z").unwrap();
                let clear = Appearance::basic(Paint::None, Paint::None, 0.0);
                let clip = Node::path(d.alloc_id(), craft_geom::PathData::from_bezpath(&clip), clear);
                let far = shapes::rectangle(Rect::new(100.0, -9000.0, 130.0, 59.999));
                let far = Node::path(d.alloc_id(), far, Appearance::basic(Paint::solid(BLUE), Paint::None, 0.0));
                let mut group = Node::group(d.alloc_id(), vec![clip.into(), rect(d, 10.0, RED).into(), far.into()]);
                group.set_clips(true);
                vec![group]
            },
            "10 40 130 100",
        ),
        (
            "a clear stroke",
            |d| {
                let mut n = rect(d, 60.0, RED);
                n.appearance = clear_stroke(Paint::solid(RED)).into();
                vec![n]
            },
            "60 60 90 90",
        ),
        (
            "a group's clear stroke beside its fill",
            |d| {
                let art = rect(d, 60.0, RED);
                let mut group = Node::group(d.alloc_id(), vec![art.into()]);
                group.appearance = clear_stroke(Paint::solid(BLUE)).into();
                vec![group]
            },
            "60 60 90 90",
        ),
        (
            "a brush",
            |d| {
                let mut n = outline(d, Rect::new(50.0, 40.0, 90.0, 60.0), 3.0);
                n.appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
                vec![n]
            },
            page,
        ),
        (
            "a brush off the page",
            |d| {
                let mut n = outline(d, Rect::new(-90.0, 40.0, -50.0, 60.0), 3.0);
                n.appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
                vec![rect(d, 10.0, RED), n]
            },
            page,
        ),
    ];
    for (what, art, want) in cases {
        let mut d = Document::new(200.0, 100.0);
        d.layers.clear();
        let art = art(&mut d);
        let l = layer_of(&mut d, "Art", art);
        d.layers.push(l.into());
        let bytes = with_layers(&d);
        let text = String::from_utf8_lossy(&bytes);
        assert_eq!(only_layer_form(&text).0, want, "{what}");
    }
}

/// The box of a layer's form with area type: `style` in a frame that fills the page, whose type path has
/// the appearance `path`. In its own space the type starts at `x`, and its transform puts it on the page.
fn area_type_box(style: CharStyle, path: Option<Appearance>, x: f64) -> Rect {
    let mut d = Document::new(200.0, 100.0);
    d.layers.clear();
    let mut t = TextObject::point(Point::new(-x, 0.0), "HHHH", CharStyle { size: 20.0, ..style });
    t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(x, 0.0, x + 200.0, 100.0)) };
    t.type_path_paint = path.map(Box::new);
    let art = vec![rect(&mut d, 0.0, RED), Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))];
    let l = layer_of(&mut d, "Art", art);
    d.layers.push(l.into());
    let bytes = with_layers(&d);
    let text = String::from_utf8_lossy(&bytes);
    let bbox: Vec<f64> = only_layer_form(&text).0.split_ascii_whitespace().map(|v| v.parse().unwrap()).collect();
    let [x0, y0, x1, y1] = bbox[..] else { panic!("layer box: {bbox:?}") };
    Rect::new(x0, y0, x1, y1)
}

/// Area type counts by its painted characters and type path, not by its frame.
#[test]
fn a_layers_form_bounds_the_painted_part_of_type() {
    let none = CharStyle { fill: Paint::None, ..Default::default() };
    let filled = CharStyle { fill: Paint::solid(BLUE), ..Default::default() };
    let square = Rect::new(0.0, 60.0, 30.0, 90.0);
    assert_eq!(area_type_box(none.clone(), None, 0.0), square, "type without paint");
    let line = area_type_box(filled.clone(), None, 0.0);
    assert!((40.0..100.0).contains(&line.x1) && line.y0 == 60.0 && line.y1 > 90.0, "one line at the top of the frame: {line:?}");
    let underlined = area_type_box(CharStyle { underline: true, ..filled.clone() }, None, 0.0);
    assert!(underlined.x1 >= line.x1 && underlined.y0 == 60.0, "{underlined:?} and {line:?}");
    // Numbers near 1e8 are 8 apart in the file, so an edge can move by 4.
    let far = area_type_box(filled, None, 1e8);
    assert!(far.x1 >= line.x1 + 4.0, "{far:?} and {line:?}");
    let path = Appearance::basic(Paint::None, Paint::solid(GREEN), 2.0);
    assert_eq!(area_type_box(none, Some(path), 0.0), Rect::new(0.0, 0.0, 200.0, 100.0), "a painted type path");
}

/// Strokes of type that show nothing leave its box as it is: those of the object, of its characters and of
/// its type path.
#[test]
fn clear_strokes_of_type_do_not_enlarge_a_layers_form() {
    use vectorcraft_color::{Gradient, GradientKind, GradientPaint, GradientStop};
    let boxed = |stroke: Paint, own: Option<Appearance>| {
        let mut d = Document::new(200.0, 100.0);
        d.layers.clear();
        let style = CharStyle { size: 20.0, fill: Paint::solid(BLUE), stroke, stroke_width: 4.0, ..Default::default() };
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(60.0, 60.0), "HHHH", style))));
        if let Some(own) = own {
            n.appearance = own.into();
        }
        let l = layer_of(&mut d, "Art", vec![n]);
        d.layers.push(l.into());
        let bytes = with_layers(&d);
        only_layer_form(&String::from_utf8_lossy(&bytes)).0.to_string()
    };
    let plain = boxed(Paint::None, None);
    assert_ne!(plain, "0 0 200 100");
    assert_eq!(boxed(Paint::None, Some(clear_stroke(Paint::None))), plain, "a stroke of the object");
    let shown = Appearance::basic(Paint::None, Paint::solid(GREEN), 4.0);
    assert_ne!(boxed(Paint::None, Some(shown)), plain, "a stroke of the object that shows");
    let clear = [0.0, 1.0].map(|at| GradientStop { opacity: 0.0, ..GradientStop::new(at, GREEN) });
    let clear = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, clear.to_vec()))));
    assert_eq!(boxed(clear, None), plain, "a stroke of the characters");
    assert_ne!(boxed(Paint::solid(GREEN), None), plain, "a stroke of the characters that shows");

    let none = CharStyle { fill: Paint::None, ..Default::default() };
    let framed = |width: f64| {
        let mut path = Appearance::basic(Paint::None, Paint::solid(GREEN), width);
        path.items.extend(clear_stroke(Paint::None).items);
        path
    };
    let mut d = Document::new(200.0, 100.0);
    d.layers.clear();
    let mut t = TextObject::point(Point::ZERO, "HHHH", CharStyle { size: 20.0, ..none });
    t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(50.0, 30.0, 150.0, 70.0)) };
    t.type_path_paint = Some(Box::new(framed(2.0)));
    let art = vec![Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))];
    let l = layer_of(&mut d, "Art", art);
    d.layers.push(l.into());
    let bytes = with_layers(&d);
    assert_eq!(only_layer_form(&String::from_utf8_lossy(&bytes)).0, "49 29 151 71", "a stroke of the type path");
}

/// The clipping path around a sublayer hides what its hole hides from the sublayer's box too.
#[test]
fn a_sublayers_form_leaves_out_art_in_the_hole_of_its_enclosing_clip() {
    let mut d = Document::new(200.0, 100.0);
    d.layers.clear();
    let art = vec![rect(&mut d, 10.0, RED), rect(&mut d, 100.0, BLUE)];
    let sub = layer_of(&mut d, "Sub", art);
    let group = clipped_with_hole(&mut d, vec![sub]);
    let NodeKind::Group { children, .. } = group.kind else { panic!("a group") };
    let mut main = layer_of(&mut d, "Main", vec![]);
    if let NodeKind::Layer { children: c, .. } = &mut main.kind {
        *c = children;
    }
    main.set_clips(true);
    d.layers.push(main.into());
    assert_eq!(form_boxes(&with_layers(&d)), ["10 60 40 90", "10 60 40 90"]);
}

/// Only the symbols that a layer shows make its box the page's, through other symbols too.
#[test]
fn a_placed_document_in_a_symbol_counts_where_the_symbol_is_shown() {
    let boxed = |shown: &str| {
        let mut d = Document::new(200.0, 100.0);
        d.layers.clear();
        let instance = |d: &mut Document, name: &str| {
            Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: craft_geom::Affine::IDENTITY })
        };
        let placed = placed_document(&mut d);
        let square = rect(&mut d, 10.0, RED);
        let around = instance(&mut d, "Placed");
        for (name, art) in [("Placed", placed), ("Around", around), ("Square", square)] {
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art: art.into() });
        }
        let art = vec![instance(&mut d, shown)];
        let l = layer_of(&mut d, "Art", art);
        d.layers.push(l.into());
        let bytes = with_layers(&d);
        only_layer_form(&String::from_utf8_lossy(&bytes)).0.to_string()
    };
    assert_eq!(["Square", "Placed", "Around"].map(boxed), ["10 60 40 90", "0 0 200 100", "0 0 200 100"]);
}

/// The control points of a curve can lie far from the page and round off whole units in the file, which
/// moves the part of the curve on the page.
#[test]
fn a_layers_form_holds_a_curve_whose_far_points_are_rounded() {
    let mut d = Document::new(200.0, 100.0);
    d.layers.clear();
    let curve = craft_geom::BezPath::from_svg("M-100000001 10C33333467 10 33333467 90 -100000001 90Z").unwrap();
    let art = Node::path(d.alloc_id(), craft_geom::PathData::from_bezpath(&curve), Appearance::basic(Paint::solid(RED), Paint::None, 0.0));
    let l = layer_of(&mut d, "Art", vec![art]);
    d.layers.push(l.into());
    let bytes = with_layers(&d);
    let text = String::from_utf8_lossy(&bytes);
    let (bbox, stream) = only_layer_form(&text);
    assert!(stream.contains(" 33333468 10 33333468 90 "), "the far points are rounded: {stream}");
    let bbox: Vec<f64> = bbox.split_ascii_whitespace().map(|v| v.parse().unwrap()).collect();
    // The curve ends at x 100, and the rounded one at 101.
    assert!(bbox[0] == 0.0 && (101.0..200.0).contains(&bbox[2]), "{bbox:?}");
    assert_eq!((bbox[1], bbox[3]), (10.0, 90.0));
}

/// A hidden sublayer is written, and can be shown: the box of its layer's form takes in its art too.
#[test]
fn a_layers_form_takes_in_its_hidden_sublayers() {
    let mut d = Document::new(200.0, 100.0);
    d.layers.clear();
    let art = vec![rect(&mut d, 90.0, BLUE)];
    let sub = Node { visible: false, ..layer_of(&mut d, "Sub", art) };
    let art = vec![rect(&mut d, 10.0, RED), sub];
    let main = layer_of(&mut d, "Main", art);
    d.layers.push(main.into());
    let mut boxes = form_boxes(&with_layers(&d));
    boxes.sort();
    assert_eq!(boxes, ["10 60 120 90", "90 60 120 90"]);
}

/// A layer "Main" of `members`, bottom first, that knock each other out.
fn knockout_layer(members: impl FnOnce(&mut Document) -> Vec<Node>) -> Document {
    let mut d = Document::new(200.0, 100.0);
    d.layers.clear();
    let members = members(&mut d);
    let mut main = layer_of(&mut d, "Main", members);
    main.knockout = Knockout::On;
    d.layers.push(main.into());
    d
}

/// A knockout layer with a red rectangle when `lowest`, a hidden sublayer over it and a green rectangle at
/// `opacity`, its fill too, over both.
fn over_a_hidden_sublayer(lowest: bool, opacity: f32) -> Document {
    knockout_layer(|d| {
        let mut members = if lowest { vec![rect(d, 10.0, RED)] } else { vec![] };
        let art = vec![rect(d, 20.0, BLUE)];
        members.push(Node { visible: false, ..layer_of(d, "Sub", art) });
        let mut top = rect(d, 30.0, GREEN);
        top.opacity = opacity;
        top.appearance.fill_mut().unwrap().opacity = opacity;
        members.push(top);
        members
    })
}

/// The objects of the file `text`: each number with what it holds.
fn objects(text: &str) -> Vec<(u32, &str)> {
    text.split("endobj\n")
        .filter_map(|object| {
            let (head, body) = object.split_once(" 0 obj\n")?;
            Some((head.lines().next_back().unwrap().parse().unwrap(), body))
        })
        .collect()
}

/// A hidden sublayer of a knockout layer is written between the objects below and above it, so that a reader
/// that shows it paints it there. Opaque objects need no PDF knockout group around it, which would keep it
/// from opening as a sublayer again.
#[test]
fn a_hidden_sublayer_keeps_its_place_in_a_knockout_layer() {
    let bytes = with_layers(&over_a_hidden_sublayer(true, 1.0));
    let opaque = String::from_utf8_lossy(&bytes);
    let parts = objects(&opaque).into_iter().find_map(|(_, body)| body.split_once("/OC /VCoc1 BDC"));
    let (below, above) = parts.expect("the sublayer is in the layer");
    assert_eq!([below, above].map(|part| part.matches("\nf\n").count()), [1, 1], "{below}, {above}");
    assert!(!opaque.replace(' ', "").contains("/Ktrue"));

    // Objects that need no masks are in a PDF knockout group above the lowest sublayer, also where the lowest
    // object has a translucent fill: that leaves as much of the sublayer as its knockout shape does.
    let mut d = over_a_hidden_sublayer(false, 0.5);
    let over = rect(&mut d, 30.0, RED);
    let members = std::sync::Arc::make_mut(&mut d.layers[0]).children_mut().unwrap();
    std::sync::Arc::make_mut(&mut members[1]).opacity = 1.0;
    members.push(over.into());
    let kept = String::from_utf8_lossy(&with_layers(&d)).replace(' ', "");
    let count = |what: &str| kept.matches(what).count();
    assert_eq!([count("/Ktrue"), count("/S/Luminosity"), count("/OC/VCoc1BDC")], [1, 0, 1]);
}

/// Under a translucent object that knocks out all that it covers, a hidden sublayer of a knockout layer is
/// drawn through a mask at its own place, as the objects are, so that it does not show through that object
/// when a reader shows it. It has one also where it is the lowest in the layer.
#[test]
fn a_hidden_sublayer_is_masked_by_a_translucent_object_over_it() {
    for (lowest, place) in [(true, [false, true, false].as_slice()), (false, [true, false].as_slice())] {
        let r = export(&over_a_hidden_sublayer(lowest, 0.5), json!({"createLayers": true, "compression": {"compressText": false}}));
        let knockout: Vec<_> = r.warnings.iter().filter(|w| w.contains("knock")).collect();
        assert_eq!(knockout, Vec::<&String>::new(), "a red rectangle below: {lowest}");
        let text = String::from_utf8_lossy(&r.bytes);
        assert!(!text.replace(' ', "").contains("/Ktrue") && text.contains("/Luminosity"), "a red rectangle below: {lowest}");
        let objects = objects(&text);
        let holding = |what: &str| *objects.iter().find(|(_, body)| body.contains(what)).unwrap_or_else(|| panic!("{lowest}: no {what}"));
        // The group that is drawn through the mask holds the sublayer alone.
        let (group, content) = holding("/OC /VCoc1 BDC");
        assert_eq!(content.matches(" Do").count(), 1, "a red rectangle below: {lowest}: {content}");
        // The layer draws each object in a group of its own, that one at the place of the sublayer.
        let (parent, resources) = holding(&format!(" {group} 0 R"));
        let forms = resources.split("/XObject<<").nth(1).unwrap().split(">>").next().unwrap();
        let sublayer = forms.split('/').find_map(|form| form.split_once(' ').filter(|(_, form)| form.starts_with(&format!("{group} 0 R"))));
        let (name, _) = sublayer.expect("the sublayer's form has a name");
        // The resources are in the dictionary of the content that uses them, or an object that it names.
        let content = if resources.contains("stream\n") { resources } else { holding(&format!("/Resources {parent} 0 R")).1 };
        // No space is needed before the name of a form: "gs/x0 Do".
        let words: Vec<&str> = content.split_ascii_whitespace().collect();
        let form = |word: &str| word.rsplit_once('/').is_some_and(|(_, form)| form == name);
        let drawn: Vec<bool> = words.windows(2).filter(|pair| pair[1] == "Do").map(|pair| form(pair[0])).collect();
        assert_eq!(drawn, place, "a red rectangle below: {lowest}: {content}");
    }
}

/// A hidden sublayer whose mask would draw a brushed stroke, or more objects than the masks of a knockout
/// group may hold, is written without one, with a warning. The visible art stays as it is, without a PDF
/// knockout group.
#[test]
fn hidden_sublayers_without_a_mask_are_reported() {
    let sublayers = |d: &mut Document, count: usize| -> Vec<Node> {
        let hidden = |d: &mut Document| {
            let art = vec![rect(d, 20.0, BLUE)];
            Node { visible: false, ..layer_of(d, "Sub", art) }
        };
        (0..count).map(|_| hidden(d)).collect()
    };
    let brushed = knockout_layer(|d| {
        let mut members = sublayers(d, 1);
        let mut top = rect(d, 30.0, GREEN);
        let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(GREEN), 3.0);
        stroke.brush = Some("3 pt. Round".into());
        top.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(stroke));
        top.opacity = 0.5;
        members.push(top);
        members
    });
    // Each mask draws a group of 5000 objects: 13 masks hold as many as they may together.
    const { assert!(13 * 5001 <= MAX_KNOCKOUT_MASK_OBJECTS && 14 * 5000 > MAX_KNOCKOUT_MASK_OBJECTS) };
    let large = knockout_layer(|d| {
        let mut members = sublayers(d, 15);
        let member = std::sync::Arc::new(rect(d, 30.0, GREEN));
        let mut top = Node::group(d.alloc_id(), vec![member; 5000]);
        (top.opacity, top.knockout) = (0.5, Knockout::Off);
        members.push(top);
        members
    });
    for (what, d, masked) in [("a brushed stroke", brushed, 0), ("many objects", large, 13)] {
        let r = export(&d, json!({"createLayers": true, "compression": {"compressText": false}}));
        assert!(r.warnings.iter().any(|w| w == KNOCKOUT_UNSHOWN), "{what}: {:?}", r.warnings);
        assert!(!r.warnings.iter().any(|w| w == KNOCKOUT_SHAPES || w == KNOCKOUT_BRUSHES), "{what}: {:?}", r.warnings);
        let text = String::from_utf8_lossy(&r.bytes);
        assert!(!text.replace(' ', "").contains("/Ktrue"), "{what}");
        // A sublayer with a mask is alone in the group that is drawn through it.
        let alone = |body: &str| body.contains("/OC /VCoc") && !body.contains("/OC /VCoc0 ") && body.matches(" Do").count() == 1;
        assert_eq!(objects(&text).iter().filter(|(_, body)| alone(body)).count(), masked, "{what}");
    }
}

/// The mask that keeps an object of a knockout layer from showing through a translucent one above it holds
/// that one as content of its sublayer too, so that hiding the sublayer in a reader leaves no hole. The
/// opacity is on the object, or on the sublayer.
#[test]
fn a_knockout_mask_holds_the_art_of_a_sublayer_in_its_pdf_layer() {
    for on_layer in [false, true] {
        let d = knockout_layer(|d| {
            let mut art = rect(d, 20.0, GREEN);
            art.appearance.fill_mut().unwrap().opacity = 0.5;
            art.opacity = if on_layer { 1.0 } else { 0.5 };
            let mut sub = layer_of(d, "Sub", vec![art]);
            sub.opacity = if on_layer { 0.5 } else { 1.0 };
            vec![rect(d, 10.0, RED), sub]
        });
        let bytes = with_layers(&d);
        let text = String::from_utf8_lossy(&bytes).replace(' ', "");
        assert!(text.contains("/S/Luminosity"), "opacity on the layer: {on_layer}");
        let uses = text.matches("/OC/VCoc1BDC").count();
        assert!(uses > 1, "the visible art and its copy in the mask, opacity on the layer: {on_layer}, {uses}");
    }
}

/// An enclosing clip narrows a sublayer's form box. The next layer uses the page again.
#[test]
fn a_sublayers_form_ends_at_its_enclosing_clip() {
    let mut d = Document::new(200.0, 100.0);
    d.layers.clear();
    let blue = rect(&mut d, 45.0, BLUE);
    let sub = layer_of(&mut d, "Sub", vec![blue]);
    let clip = rect(&mut d, 30.0, RED);
    let mut main = layer_of(&mut d, "Main", vec![clip, sub]);
    main.set_clips(true);
    let green = rect(&mut d, 100.0, GREEN);
    let next = layer_of(&mut d, "Next", vec![green]);
    d.layers.push(main.into());
    d.layers.push(next.into());
    let mut boxes = form_boxes(&with_layers(&d));
    boxes.sort();
    assert_eq!(boxes, ["100 60 130 90", "30 60 60 90", "45 60 60 90"]);
}

/// Keeping the layer form box as a clip preserves the visible art.
#[test]
fn a_layers_form_cuts_none_of_what_shows() {
    use vectorcraft_testkit::raster::{assert_similar, render_artboard};
    let mut d = Document::new(300.0, 100.0);
    let l = d.layers[0].id;
    let style = CharStyle { size: 40.0, fill: Paint::None, stroke: Paint::solid(BLUE), stroke_width: 3.0, ..Default::default() };
    let t = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(120.0, 60.0), "fjQ", style))));
    let past = rect(&mut d, -20.0, RED);
    let sharp = Node::path(
        d.alloc_id(),
        craft_geom::PathData::from_bezpath(&craft_geom::BezPath::from_svg("M50 80L60 30L70 80").unwrap()),
        Appearance::basic(Paint::None, Paint::solid(GREEN), 6.0),
    );
    for n in [past, sharp, t] {
        d.insert(Some(l), 0, n).unwrap();
    }
    let bytes = with_layers(&d);
    let here = render_artboard(&import(&bytes).unwrap());
    assert!(here.ink() > 0);
    // The same file without the entry that tells a layer's form.
    let mut other = bytes;
    let at = other.windows(8).position(|w| w == b"/VCLayer").expect("the layer's form is told by an entry");
    other[at..at + 8].copy_from_slice(b"/XXLayer");
    let clipped = import(&other).unwrap();
    // The art across the page's edge keeps the box as a clip, narrower than the page.
    let mut kept = false;
    clipped.walk(|n| {
        if let NodeKind::Group { children, clip: true } = &n.kind {
            kept |= children[0].geometric_bounds().is_some_and(|b| b.width() < 299.0);
        }
    });
    assert!(kept);
    assert_similar(&render_artboard(&clipped), &here, 2.0, 0.0);
}

/// #2181: a layer's form has a box round its art on the page, not one 23 m across, and no
/// form (a layer's, an overprinting one or invisible text's) keeps the empty clip far off the
/// page that marked it while the file was written.
#[test]
fn layer_forms_have_real_boxes_and_no_marks() {
    let mut d = overprinting(RED);
    // Invisible text (neither fill nor stroke) and art across the paper's left edge.
    let l = d.layers[0].id;
    let style = CharStyle { size: 24.0, fill: Paint::None, ..Default::default() };
    let t = Node::new(d.alloc_id(), NodeKind::Text(Box::new(TextObject::point(Point::new(200.0, 40.0), "Hid", style))));
    let past = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-50.0, 10.0, 5.0, 40.0)), Appearance::basic(Paint::solid(RED), Paint::None, 0.0));
    d.insert(Some(l), 0, t).unwrap();
    d.insert(Some(l), 0, past).unwrap();
    let mut sub = Node::layer(d.alloc_id(), "Sub", LayerColor::Preset(1));
    if let NodeKind::Layer { children, .. } = &mut sub.kind {
        children.push(rect(&mut d, 250.0, BLUE).into());
    }
    d.insert(Some(l), 0, sub).unwrap();
    let r = export(&d, json!({"createLayers": true, "compression": {"compressText": false}}));
    let text = String::from_utf8_lossy(&r.bytes);
    for mark in ["-32000 ", "-32001 ", "-32002 ", "32767"] {
        assert!(!text.contains(mark), "{mark} is in the file: {text}");
    }
    assert!(text.contains("3 Tr") && text.contains("/VCop gs"), "invisible text and overprint are still written: {text}");
    // The layer's form ends at the page's left edge; its sublayer's is the box of its art.
    let boxes = form_boxes(&r.bytes);
    assert!(boxes.contains(&"250 60 280 90".to_string()) && boxes.iter().any(|b| b.starts_with("0 ")), "{boxes:?}");
    // It still imports as it was drawn: a layer holding its sublayer, no clipping group, and the art
    // across the edge whole.
    let back = import(&r.bytes).unwrap();
    let mut got = vec![];
    tree(&back.layers, 0, &mut got);
    assert!(got.contains(&"1 Sub true".to_string()) && got.contains(&format!("2 {:?}", Some(BLUE))), "{got:?}");
    assert!(leaves(&back).iter().any(|l| l.0 == -50), "{:?}", leaves(&back));
}

#[test]
fn pdf_x1a_keeps_overprint() {
    let r = export(&overprinting(RED), json!({"standard": "pdfX1a", "compatibility": "1.4", "compression": {"compressText": false}}));
    assert!(r.bytes.starts_with(b"%PDF-1.3") && String::from_utf8_lossy(&r.bytes).contains("/OP true/op true/OPM 1"));
}
