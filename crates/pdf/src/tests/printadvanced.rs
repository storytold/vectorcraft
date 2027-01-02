//! File → Print › Advanced and Color Management: overprints preserved, discarded or simulated in
//! composite output, and colours converted to the printer profile with the rendering intent.

use std::sync::Arc;

use craft::pdf::syntax::Pdf;
use craft_geom::{Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization, PatternBrush, Scatter, store};
use vectorcraft_color::cms::{self, Cms, ColorSettings, DEVICE_CMYK, GENERIC_CMYK, Intent};
use vectorcraft_color::{BlendMode, Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint, Swatch};
use vectorcraft_doc::{Appearance, ColorMode, Document, Node};

use crate::*;

/// A 200 × 100 document with a rectangle filled with each `(colour, overprints)`, overlapping
/// one another left to right, in paint order.
fn doc(fills: &[(Color, bool)]) -> Document {
    let mut d = Document::new(200.0, 100.0);
    let l = d.layers[0].id;
    for (i, (c, over)) in fills.iter().enumerate() {
        let x = 10.0 + 30.0 * i as f64;
        let mut a = Appearance::basic(Paint::solid(*c), Paint::None, 0.0);
        for it in &mut a.items {
            *it.overprint_mut() = *over;
        }
        let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(x, 10.0, x + 50.0, 60.0)), a);
        d.insert(Some(l), i, n).unwrap();
    }
    d
}

/// Cyan under a yellow that overprints.
fn overprinted() -> Document {
    doc(&[(Color::cmyk(1.0, 0.0, 0.0, 0.0), false), (Color::cmyk(0.0, 0.0, 1.0, 0.0), true)])
}

fn settings(v: Value) -> PrintSettings {
    serde_json::from_value(v).unwrap()
}

/// The job's bytes, content streams left readable.
fn job(d: &Document, v: Value) -> PrintReport {
    let opts = PrintOptions { settings: settings(v), created: Some(1_791_200_000), uncompressed: true, ..Default::default() };
    print(d, &opts).unwrap()
}

/// The fill colours page `page` sets: (operator, operands).
fn colours(pdf: &[u8], page: usize) -> Vec<(String, Vec<f32>)> {
    let file = Pdf::new(Arc::new(pdf.to_vec())).unwrap();
    let pages = file.pages();
    let content = String::from_utf8_lossy(pages.get(page).unwrap().page_stream().unwrap()).into_owned();
    let (mut nums, mut out) = (vec![], vec![]);
    for t in content.split_whitespace() {
        if let Ok(v) = t.parse::<f32>() {
            nums.push(v);
            continue;
        }
        if ["rg", "k", "g", "scn"].contains(&t) {
            out.push((t.to_string(), nums.clone()));
        }
        nums.clear();
    }
    out
}

fn close(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3)
}

/// Does any fill or stroke of `d` overprint?
fn overprints(d: &Document) -> bool {
    d.layers.iter().any(|l| l.has_overprint())
}

#[test]
fn settings_saved_before_the_advanced_options_load_with_their_defaults() {
    let s = settings(json!({"copies": 2, "color": {"intent": "perceptual"}}));
    assert_eq!((s.copies, s.color.intent, s.color.preserve_numbers), (2, Intent::Perceptual, true));
    assert_eq!(s.advanced, PrintAdvanced::default());
    assert_eq!((s.advanced.print_as_bitmap, s.advanced.overprints, s.advanced.flattener_preset.as_str()), (false, PrintOverprints::Preserve, ""));
    assert_eq!(s.color.profile, "");
    let v = serde_json::to_value(&s).unwrap();
    assert_eq!(v["advanced"], json!({"printAsBitmap": false, "overprints": "preserve", "flattenerPreset": ""}));
    // A printer profile must be one there is.
    assert!(settings(json!({"color": {"profile": GENERIC_CMYK}})).check().is_ok());
    assert!(matches!(settings(json!({"color": {"profile": "No Such Profile"}})).check(), Err(PdfError::BadSetting(_))));
}

#[test]
fn discarded_and_simulated_overprints_write_no_overprint() {
    let d = overprinted();
    let preserve = job(&d, json!({}));
    assert!(preserve.warnings.is_empty(), "{:?}", preserve.warnings);
    assert!(String::from_utf8_lossy(&preserve.bytes).contains("/OP true/op true/OPM 1"), "preserved overprints overprint in the file");
    assert!(overprints(&printed_document(&d, &settings(json!({})))), "preserved");
    for (how, darkens) in [("discard", false), ("simulate", true)] {
        let set = json!({"advanced": {"overprints": how}});
        assert!(!overprints(&printed_document(&d, &settings(set.clone()))), "{how}: nothing overprints");
        let r = job(&d, set);
        let text = String::from_utf8_lossy(&r.bytes);
        assert!(!text.contains("/OP"), "{how}: no overprint in the file");
        assert_eq!(text.contains("/Darken"), darkens, "{how}");
        assert!(!r.warnings.iter().any(|w| w.contains("knockouts")), "{how}: {:?}", r.warnings);
    }
    // Separations honour overprints whatever the option says.
    let seps = settings(json!({"output": {"mode": "separations"}, "advanced": {"overprints": "discard"}}));
    assert!(overprints(&printed_document(&d, &seps)));
}

/// Separations keep a blend between two spot colors live when a key has a geometry effect, so its
/// steps blend on the plate of each ink. Composite output holds its steps.
#[test]
fn separations_blend_spot_colors_with_effects_on_each_plate() {
    use vectorcraft_color::Swatch;
    use vectorcraft_doc::{BlendSpec, Effect, NodeId, NodeKind, live::is_live};
    let ink = Color::cmyk(0.0, 0.2, 0.8, 0.1);
    let blend = |links: [&str; 2]| {
        let mut d = Document::new(200.0, 100.0);
        for name in ["Ink A", "Ink B"] {
            d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(ink), global: true, spot: true });
        }
        let keys = [(901, 10.0, links[0]), (902, 110.0, links[1])].map(|(id, x, name)| {
            let paint = Paint::Solid { color: ink, swatch: Some(name.into()), tint: 1.0 };
            let mut n = Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 10.0, x + 40.0, 50.0)), Appearance::basic(paint, Paint::None, 0.0));
            n.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveV": 5.0}), visible: true });
            Arc::new(n)
        });
        let n = Node::new(NodeId(900), NodeKind::Blend { children: keys.to_vec(), spec: Box::new(BlendSpec::default()) });
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();
        d
    };
    let live = |d: &Document| is_live(d.node(NodeId(900)).unwrap());
    let separations = settings(json!({"output": {"mode": "separations"}}));
    let two = blend(["Ink A", "Ink B"]);
    assert!(live(&printed_document(&two, &separations)));
    assert!(live(&plate_document(&two, &settings(json!({})), "Ink A")));
    assert!(!live(&printed_document(&two, &settings(json!({})))), "composite output");
    assert!(!live(&printed_document(&blend(["Ink A", "Ink A"]), &separations)), "the steps link to the one spot color");
    let registration = vectorcraft_color::swatch::REGISTRATION;
    assert!(live(&printed_document(&blend([registration, "a process color"]), &separations)), "Registration prints on every plate");
    // In the art of a symbol that an envelope shows beside an object with an effect.
    let mut d = blend(["Ink A", "Ink B"]);
    let art = d.remove(NodeId(900)).unwrap();
    let beside = Arc::new(Node { id: NodeId(910), ..(*art.children().unwrap()[0]).clone() });
    d.symbols.push(vectorcraft_doc::Symbol { name: "Blend".into(), art, dynamic: false });
    let shown = Arc::new(Node::new(NodeId(911), NodeKind::SymbolInstance { symbol: "Blend".into(), xf: craft_geom::Affine::IDENTITY }));
    let repeat = NodeKind::Repeat(vectorcraft_doc::RepeatSpec::grid(vec![shown, beside], 5.0, 5.0));
    let l = d.layers[0].id;
    d.insert(Some(l), 0, Node::new(NodeId(900), repeat)).unwrap();
    assert!(holds_blend(&printed_document(&d, &separations)));
    assert!(!live(&printed_document(&d, &settings(json!({})))), "composite output");
}

/// Is there a blend in the layers of `d` or in its symbols?
fn holds_blend(d: &Document) -> bool {
    let mut found = false;
    for n in d.layers.iter().chain(d.symbols.iter().map(|s| &s.art)) {
        n.walk(&mut |n| found |= matches!(n.kind, vectorcraft_doc::NodeKind::Blend { .. }));
    }
    found
}

/// Separations blend the steps between two spot colors on the plate of each ink when the keys hold a
/// Repeat of an object with a geometry effect, which stays a Repeat for the blend, and when a Repeat
/// with such an effect in it repeats the blend. The objects are at the same places in composite output.
#[test]
fn separations_blend_spot_colors_around_a_repeat_with_effects_on_each_plate() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, Effect, NodeId, NodeKind, RepeatSpec};
    let ink = Color::cmyk(0.0, 0.2, 0.8, 0.1);
    let square = |id, x: f64, name: &str| {
        let paint = Paint::Solid { color: ink, swatch: Some(name.into()), tint: 1.0 };
        Node::path(NodeId(id), shapes::rectangle(Rect::new(x, 10.0, x + 20.0, 30.0)), Appearance::basic(paint, Paint::None, 0.0))
    };
    let grown = |mut n: Node| {
        n.appearance.effects.push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 2.0}), visible: true });
        Arc::new(n)
    };
    let blend = |from: Node, to: Node| {
        let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
        Node::new(NodeId(900), NodeKind::Blend { children: vec![Arc::new(from), Arc::new(to)], spec })
    };
    let grid = |id, source| Node::new(NodeId(id), NodeKind::Repeat(RepeatSpec::grid(source, 5.0, 5.0)));
    let key = |id, x, name| {
        let tiles = grid(id + 1, vec![grown(square(id + 2, x + 30.0, name))]);
        Node::group(NodeId(id), vec![Arc::new(square(id + 3, x, name)), Arc::new(tiles)])
    };
    let keys = blend(key(920, 10.0, "Ink A"), key(930, 110.0, "Ink B"));
    let plain = blend(square(901, 10.0, "Ink A"), square(902, 60.0, "Ink B"));
    let inside = grid(910, vec![Arc::new(plain), grown(square(911, 90.0, "Ink B"))]);
    // Each key has both inks in the same order, so each of its members pairs with one of its own ink.
    let two = |id, x| Node::group(NodeId(id), vec![Arc::new(square(id + 1, x, "Ink A")), Arc::new(square(id + 2, x + 22.0, "Ink B"))]);
    let pairs = grid(910, vec![Arc::new(blend(two(940, 10.0), two(950, 42.0))), grown(square(911, 90.0, "Ink B"))]);
    let centers = |d: &Document| {
        let mut out = vec![];
        vectorcraft_effects::expand_live_deep(Some(d), &d.layers[0]).walk(&mut |n| {
            if n.path_data().is_some() && n.appearance.has_drawn_fill() {
                out.extend(n.geometric_bounds().map(|b| (b.center().x.round() as i64, b.center().y.round() as i64)));
            }
        });
        out.sort_unstable();
        out
    };
    for (what, n, mixes) in [("in the keys", keys, true), ("around the blend", inside, true), ("around a blend of two inks", pairs, false)] {
        let id = n.id;
        let mut d = Document::new(200.0, 100.0);
        for name in ["Ink A", "Ink B"] {
            d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(ink), global: true, spot: true });
        }
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        let separations = settings(json!({"output": {"mode": "separations"}}));
        let printed = printed_document(&d, &separations);
        assert!(holds_blend(&printed), "{what}");
        assert!(printed.node(NodeId(921)).is_none_or(vectorcraft_doc::live::is_live), "the Repeat in a key");
        let composite = printed_document(&d, &settings(json!({})));
        assert!(!vectorcraft_doc::live::is_live(composite.node(id).unwrap()), "{what}: composite output");
        assert_eq!(centers(&printed), centers(&composite), "{what}");
        for ink in ["Ink A", "Ink B"] {
            let plate = plate_document(&d, &separations, ink);
            let mut grays = std::collections::BTreeSet::new();
            vectorcraft_effects::expand_live_deep(Some(&plate), &plate.layers[0]).walk(&mut |n| {
                if let (true, Paint::Solid { color, .. }) = (n.path_data().is_some(), n.appearance.fill_paint()) {
                    grays.insert((color.to_rgb()[0] * 100.0).round() as i32);
                }
            });
            let tints = grays.iter().filter(|g| (5..95).contains(*g)).count();
            assert_eq!(tints >= 3, mixes, "{what}, {ink}: the steps between two inks are tints: {grays:?}");
        }
    }
}

#[test]
fn a_cmyk_printer_profile_writes_device_cmyk_with_the_intent() {
    let d = doc(&[(Color::rgb(1.0, 0.0, 0.0), false)]);
    assert_eq!(colours(&job(&d, json!({})).bytes, 0), [("rg".to_string(), vec![1.0, 0.0, 0.0])], "as it is without a profile");
    let to_cmyk = Cms::new(&ColorSettings { cmyk: GENERIC_CMYK.into(), ..cms::active_settings() }).unwrap();
    for intent in [Intent::Perceptual, Intent::Saturation] {
        let c = colours(&job(&d, json!({"color": {"profile": GENERIC_CMYK, "intent": intent}})).bytes, 0);
        let ink = to_cmyk.srgb_to_cmyk([1.0, 0.0, 0.0], intent);
        assert!(c.len() == 1 && c[0].0 == "k" && close(&c[0].1, &ink), "{intent:?}: {c:?} vs {ink:?}");
    }
    // CMYK colours keep their numbers with Preserve CMYK Numbers.
    let d = doc(&[(Color::cmyk(0.1, 0.2, 0.3, 0.4), false)]);
    let c = colours(&job(&d, json!({"color": {"profile": DEVICE_CMYK, "preserveNumbers": true}})).bytes, 0);
    assert!(c[0].0 == "k" && close(&c[0].1, &[0.1, 0.2, 0.3, 0.4]), "{c:?}");
}

/// `d` as a CMYK document.
fn in_cmyk(mut d: Document) -> Document {
    d.color_mode = ColorMode::Cmyk;
    d
}

/// The job's text, content streams left readable, with the colors of a CMYK document as `colors`
/// says.
fn job_text(d: &Document, colors: DocumentColors, rich_black: bool, v: Value) -> String {
    let opts = PrintOptions { settings: settings(v), created: Some(1_791_200_000), uncompressed: true, colors, rich_black, ..Default::default() };
    let r = print(d, &opts).unwrap();
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    String::from_utf8_lossy(&r.bytes).into_owned()
}

/// The job's fill colors, as [`colours`] lists them.
fn job_colours(d: &Document, colors: DocumentColors, rich_black: bool, v: Value) -> Vec<(String, Vec<f32>)> {
    let opts = PrintOptions { settings: settings(v), created: Some(1_791_200_000), uncompressed: true, colors, rich_black, ..Default::default() };
    colours(&print(d, &opts).unwrap().bytes, 0)
}

#[test]
fn a_cmyk_document_prints_its_ink_numbers_tagged_with_its_profile() {
    let numbers = [0.29, 1.0, 0.98, 0.4];
    let d = in_cmyk(doc(&[(Color::cmyk(0.29, 1.0, 0.98, 0.4), false)]));
    let fills = |colors| job_colours(&d, colors, false, json!({}));
    let tagged = fills(DocumentColors::Profile);
    assert!(tagged.len() == 1 && tagged[0].0 == "scn" && close(&tagged[0].1, &numbers), "{tagged:?}");
    assert!(job_text(&d, DocumentColors::Profile, false, json!({})).contains("[/ICCBased "), "the numbers carry the document's profile");
    // A printer that interprets the PDF itself gets them untagged.
    let device = fills(DocumentColors::Device);
    assert!(device.len() == 1 && device[0].0 == "k" && close(&device[0].1, &numbers), "{device:?}");
    let device = job_text(&d, DocumentColors::Device, false, json!({}));
    assert!(!device.contains("/ICCBased") && !device.contains("/OutputIntents"), "device CMYK has no profile");
}

#[test]
fn overprints_stay_device_cmyk_with_the_document_profile_as_the_output_intent() {
    let d = in_cmyk(overprinted());
    let kept = job_text(&d, DocumentColors::Profile, false, json!({}));
    assert!(kept.contains("/OPM 1") && kept.contains("/OutputIntents") && !kept.contains("/ICCBased"));
    let fills = job_colours(&d, DocumentColors::Profile, false, json!({}));
    assert_eq!(fills, [("k".to_string(), vec![1.0, 0.0, 0.0, 0.0])], "the page draws the cyan square");
    assert!(kept.contains("0 0 1 0 k"), "the form of the overprinting square draws its yellow");
    // Discarded overprints leave nothing to overprint: the numbers are tagged.
    let discarded = job_text(&d, DocumentColors::Profile, false, json!({"advanced": {"overprints": "discard"}}));
    assert!(discarded.contains("/ICCBased") && !discarded.contains("/OPM"));
}

/// Only overprints that print keep a job in device CMYK: one in a symbol that isn't placed doesn't,
/// one in the art of a brush does.
#[test]
fn the_overprints_that_print_keep_a_job_in_device_cmyk() {
    let art = overprinted().layers[0].children().unwrap()[1].clone();
    let mut d = in_cmyk(doc(&[(Color::cmyk(1.0, 0.0, 0.0, 0.0), false)]));
    assert!(!d.has_overprint());
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Over".into(), art: art.clone() });
    d.patterns.push(vectorcraft_doc::pattern::PatternDef::new("Over", vec![art.clone()]));
    // Flattening asks before anything is drawn, and has to get the answer of the job that prints.
    let device = |d: &Document| prints_process_numbers(d, &settings(json!({})), Some(DocumentColors::Profile));
    assert!(!d.has_overprint() && !device(&d), "neither is used");
    let unused = job_text(&d, DocumentColors::Profile, false, json!({}));
    assert!(unused.contains("/ICCBased") && !unused.contains("/OutputIntents") && !unused.contains("/OPM"));
    let instance = |symbol: &str| {
        Node::new(vectorcraft_doc::NodeId(0), vectorcraft_doc::NodeKind::SymbolInstance { symbol: symbol.into(), xf: craft_geom::Affine::IDENTITY })
    };
    let tiled = Appearance::basic(Paint::Pattern { pattern: "Over".into(), xf: craft_geom::Affine::IDENTITY }, Paint::None, 0.0);
    let tiled = Node::path(vectorcraft_doc::NodeId(0), shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)), tiled);
    // A symbol that holds the overprinting one.
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Outer".into(), art: Arc::new(instance("Over")) });
    for (how, mut n) in [("symbol", instance("Over")), ("nested symbol", instance("Outer")), ("pattern", tiled)] {
        let mut d = d.clone();
        n.id = d.alloc_id();
        d.insert(d.default_layer(), 1, n).unwrap();
        assert!(d.has_overprint() && device(&d), "{how}");
    }

    let mut d = in_cmyk(doc(&[(Color::cmyk(1.0, 0.0, 0.0, 0.0), false)]));
    let art = Node::clone(&art);
    store(&mut d, &[Brush { name: "Over".into(), kind: BrushKind::Art(ArtBrush { art, ..Default::default() }) }]);
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), 1.0);
    look.stroke_mut().unwrap().brush = Some("Over".into());
    let n = Node::path(d.alloc_id(), shapes::line((10.0, 30.0).into(), (90.0, 30.0).into()), look);
    let l = d.layers[0].id;
    d.insert(Some(l), 1, n).unwrap();
    assert!(!d.has_overprint(), "the art of brushes isn't looked at");
    let brushed = job_text(&d, DocumentColors::Profile, false, json!({}));
    assert!(brushed.contains("/OPM 1") && brushed.contains("/OutputIntents") && !brushed.contains("/ICCBased"));
    assert!(device(&d), "the art of the brush");
}

/// A yellow square whose fill overprints with `overprint` and has the blend mode `blend`.
fn brush_tile(overprint: bool, blend: BlendMode) -> Node {
    let mut look = Appearance::basic(Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)), Paint::None, 0.0);
    let fill = look.fill_mut().unwrap();
    (fill.overprint, fill.blend) = (overprint, blend);
    Node::path(vectorcraft_doc::NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look)
}

/// A CMYK document with `brushes`, whose `paths` have a stroke of `paint` with the brush "Over".
fn brushed_print_doc(brushes: &[Brush], paint: &Paint, paths: Vec<craft_geom::PathData>) -> Document {
    let mut d = in_cmyk(doc(&[(Color::cmyk(1.0, 0.0, 0.0, 0.0), false)]));
    store(&mut d, brushes);
    for path in paths {
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        let stroke = look.stroke_mut().unwrap();
        (stroke.brush, stroke.paint) = (Some("Over".into()), paint.clone());
        let (l, n) = (d.layers[0].id, Node::path(d.alloc_id(), path, look));
        d.insert(Some(l), 1, n).unwrap();
    }
    d
}

/// Whether a job of `d` prints the document's own process numbers: as flattening asks before anything is
/// drawn, and as the job does.
fn answers(d: &Document) -> [bool; 2] {
    let asked = prints_process_numbers(d, &settings(json!({})), Some(DocumentColors::Profile));
    [asked, job_text(d, DocumentColors::Profile, false, json!({})).contains("/OutputIntents")]
}

#[test]
fn flattening_gets_the_answer_of_a_job_with_overprinting_brush_art() {
    let art = |blend| BrushKind::Art(ArtBrush { art: brush_tile(true, blend), ..Default::default() });
    let ends = || {
        let end = Some(brush_tile(true, BlendMode::Normal));
        BrushKind::Pattern(PatternBrush { side: brush_tile(false, BlendMode::Normal), end, ..Default::default() })
    };
    let line = || shapes::line((10.0, 30.0).into(), (90.0, 30.0).into());
    let black = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let brushed_doc = |kind, paint: &Paint, paths| brushed_print_doc(&[Brush { name: "Over".into(), kind }], paint, paths);
    let brushed_answers = |kind, paint: &Paint, paths| answers(&brushed_doc(kind, paint, paths));
    assert_eq!(brushed_answers(art(BlendMode::Normal), &black, vec![line()]), [true; 2]);
    assert_eq!(brushed_answers(art(BlendMode::Multiply), &black, vec![line()]), [false; 2], "the fill only blends");
    assert_eq!(brushed_answers(art(BlendMode::Normal), &black, vec![]), [false; 2], "no stroke draws with the brush");
    assert_eq!(brushed_answers(art(BlendMode::Normal), &Paint::None, vec![line()]), [false; 2], "the stroke has no paint");
    let closed = || shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
    assert_eq!(brushed_answers(ends(), &black, vec![closed()]), [false; 2], "a closed path has no end tile");
    assert_eq!(brushed_answers(ends(), &black, vec![line(), closed()]), [true; 2], "an open path of the same brush has one");
    assert_eq!(brushed_answers(ends(), &black, vec![closed(), line()]), [true; 2], "in either order");

    let mut hidden = in_cmyk(overprinted());
    let children = Arc::make_mut(&mut hidden.layers[0]).children_mut().unwrap();
    Arc::make_mut(&mut children[1]).visible = false;
    assert!(hidden.has_overprint(), "the document still has the hidden overprint flag");
    assert_eq!(answers(&hidden), [false; 2], "the overprinting object is hidden");

    let mut grouped = brushed_doc(art(BlendMode::Normal), &black, vec![line()]);
    let group_id = grouped.alloc_id();
    let children = Arc::make_mut(&mut grouped.layers[0]).children_mut().unwrap();
    let mut group = Node::group(group_id, vec![children.remove(1)]);
    group.visible = false;
    children.push(Arc::new(group));
    assert_eq!(answers(&grouped), [false; 2], "the brush is used only inside a hidden group");

    let mut dashed = brushed_doc(ends(), &black, vec![closed()]);
    let children = Arc::make_mut(&mut dashed.layers[0]).children_mut().unwrap();
    let stroke = Arc::make_mut(&mut children[1]).appearance.stroke_mut().unwrap();
    stroke.dash = Some(vectorcraft_doc::Dash { pattern: vec![5.0, 5.0], ..Default::default() });
    assert_eq!(answers(&dashed), [false; 2], "a closed path with a stored dash has no end tile");
}

/// Under Tints a white stroke turns the overprinting art of its brush white, which Discard White Overprint
/// knocks out.
#[test]
fn flattening_gets_the_answer_of_a_job_with_brush_art_in_the_color_of_its_stroke() {
    let brush = |colorization| {
        let art = ArtBrush { art: brush_tile(true, BlendMode::Normal), colorization, ..Default::default() };
        [Brush { name: "Over".into(), kind: BrushKind::Art(art) }]
    };
    let line = |y: f64| shapes::line((10.0, y).into(), (90.0, y).into());
    let white = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0));
    let d = brushed_print_doc(&brush(Colorization::None), &white, vec![line(30.0)]);
    assert_eq!(answers(&d), [true; 2], "the art keeps its yellow");
    let mut d = brushed_print_doc(&brush(Colorization::Tints), &white, vec![line(30.0), line(60.0)]);
    assert_eq!(answers(&d), [false; 2], "the art is white on both strokes");
    for (black, other) in [(1, 2), (2, 1)] {
        let children = Arc::make_mut(&mut d.layers[0]).children_mut().unwrap();
        for (row, k) in [(black, 1.0), (other, 0.0)] {
            Arc::make_mut(&mut children[row]).appearance.stroke_mut().unwrap().paint = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, k));
        }
        assert_eq!(answers(&d), [true; 2], "stroke {black} of the same brush is black");
    }
}

/// The marks that a brush has in colors of its own overprint with its stroke, also when the stroke is white, and so do
/// those that only the steps of a blend show. A brush that draws in the paint of a white stroke, or in tints of it, knocks
/// out with the stroke.
#[test]
fn flattening_gets_the_answer_of_a_job_with_brush_art_on_an_overprinting_white_stroke() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, NodeId, NodeKind};

    let white = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0));
    let marks = |colorization| BrushKind::Art(ArtBrush { art: brush_tile(false, BlendMode::Normal), colorization, ..Default::default() });
    let yellow = || Some(brush_tile(false, BlendMode::Normal));
    let white_tile = || {
        let mut tile = brush_tile(false, BlendMode::Normal);
        tile.appearance.fill_mut().unwrap().paint = white.clone();
        tile
    };
    let on_white_sides = |outer_corner, end| {
        let side = white_tile();
        BrushKind::Pattern(PatternBrush { side, outer_corner, end, colorization: Colorization::None, ..Default::default() })
    };
    // From a yellow mark that is hidden in its key to a white one 10 pt beside it, in copies of `size` percent.
    let blend = |spacing: BlendSpacing, size: f64| {
        let mut hidden = brush_tile(false, BlendMode::Normal);
        hidden.visible = false;
        let mut keys = [hidden, white_tile()].map(|mark| Node::group(NodeId(0), vec![Arc::new(mark), Arc::new(white_tile())]));
        keys[1].transform(craft_geom::Affine::translate((10.0, 0.0)), false);
        let spec = BlendSpec { spacing, ..Default::default() };
        let art = Node::new(NodeId(0), NodeKind::Blend { children: keys.map(Arc::new).to_vec(), spec: Box::new(spec) });
        BrushKind::Scatter(Scatter { art, size: (size, size), ..Default::default() })
    };
    for (what, kind, overprint, want) in [
        ("its own colors", marks(Colorization::None), true, true),
        ("no overprint", marks(Colorization::None), false, false),
        ("tints of the stroke", marks(Colorization::Tints), true, false),
        ("the paint of the stroke", BrushKind::Calligraphic(Default::default()), true, false),
        ("an end tile in its own color", on_white_sides(None, yellow()), true, true),
        ("a corner tile that a straight path leaves out", on_white_sides(yellow(), None), true, false),
        ("a mark that only the steps of a blend show", blend(BlendSpacing::Steps(2), 100.0), true, true),
        ("a blend that has a step in larger copies", blend(BlendSpacing::Distance(10.0), 200.0), true, true),
        ("a blend that has no step in smaller copies", blend(BlendSpacing::Distance(5.0), 50.0), true, false),
    ] {
        let line = shapes::line((10.0, 30.0).into(), (90.0, 30.0).into());
        let mut d = brushed_print_doc(&[Brush { name: "Over".into(), kind }], &white, vec![line]);
        let children = Arc::make_mut(&mut d.layers[0]).children_mut().unwrap();
        Arc::make_mut(&mut children[1]).appearance.stroke_mut().unwrap().overprint = overprint;
        assert_eq!(answers(&d), [want; 2], "{what}");
    }
}

/// An instance can give the overprinting art of its symbol another color: Discard White Overprint goes by the color that
/// prints, in a symbol inside another one too.
#[test]
fn flattening_gets_the_answer_of_a_job_with_symbol_art_in_the_colors_of_its_instance() {
    use vectorcraft_doc::{NodeId, NodeKind, Symbol, SymbolOverride};

    let [white, cyan] = [0.0, 1.0].map(|c| Paint::solid(Color::cmyk(c, 0.0, 0.0, 0.0)));
    let instance = |symbol: &str, fill: Option<&Paint>, stain: Option<&Paint>| {
        let mut n = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: symbol.into(), xf: craft_geom::Affine::IDENTITY });
        n.extras_mut().symbol_overrides.extend(fill.map(|fill| SymbolOverride { fill: Some(fill.clone()), ..Default::default() }));
        if let Some(stain) = stain {
            n.appearance.set_fill(stain.clone());
        }
        n
    };
    let symbol_doc = |own: &Paint, instances: Vec<Node>| {
        let mut art = brush_tile(true, BlendMode::Normal);
        art.appearance.set_fill(own.clone());
        let mut d = in_cmyk(doc(&[(Color::cmyk(1.0, 0.0, 0.0, 0.0), false)]));
        d.symbols.push(Symbol { dynamic: true, name: "Over".into(), art: Arc::new(art) });
        d.symbols.push(Symbol { dynamic: true, name: "Outer".into(), art: Arc::new(instance("Over", Some(&cyan), None)) });
        for mut n in instances {
            n.id = d.alloc_id();
            d.insert(d.default_layer(), 1, n).unwrap();
        }
        d
    };
    let printed = |own: &Paint, instances: Vec<Node>| answers(&symbol_doc(own, instances));
    let plain = || instance("Over", None, None);
    let painted = |paint: &Paint| instance("Over", Some(paint), None);
    assert_eq!(printed(&white, vec![plain()]), [false; 2], "white art");
    assert_eq!(printed(&white, vec![painted(&cyan)]), [true; 2], "white art that the instance paints cyan");
    assert_eq!(printed(&white, vec![plain(), painted(&cyan)]), [true; 2], "beside a white instance");
    assert_eq!(printed(&white, vec![painted(&cyan), plain()]), [true; 2], "in either order");
    assert_eq!(printed(&white, vec![instance("Outer", None, None)]), [true; 2], "in another symbol");
    assert_eq!(printed(&cyan, vec![plain()]), [true; 2], "cyan art");
    assert_eq!(printed(&cyan, vec![painted(&white)]), [false; 2], "cyan art that the instance paints white");
    let mut clear = painted(&cyan);
    clear.extras_mut().symbol_overrides[0].opacity = Some(0.0);
    assert_eq!(printed(&white, vec![clear]), [true; 2], "the job marks cyan at 0% opacity too");

    // A stain mixes in RGB, which the job warns about.
    let stained = symbol_doc(&white, vec![instance("Over", None, Some(&cyan))]);
    assert!(prints_process_numbers(&stained, &settings(json!({})), Some(DocumentColors::Profile)), "white art with a cyan stain");
    let opts = PrintOptions { settings: settings(json!({})), uncompressed: true, colors: DocumentColors::Profile, ..Default::default() };
    assert!(String::from_utf8_lossy(&print(&stained, &opts).unwrap().bytes).contains("/OutputIntents"));
}

#[test]
fn flattening_gets_the_answer_of_a_job_with_hidden_rows_and_nested_brush_names() {
    use vectorcraft_doc::{NodeKind, StrokeLayer, TextKind, TextObject};

    let black = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    for type_path in [false, true] {
        let mut d = in_cmyk(doc(&[(Color::cmyk(1.0, 0.0, 0.0, 0.0), false)]));
        let mut look = Appearance::basic(black.clone(), black.clone(), 1.0);
        let fill = look.fill_mut().unwrap();
        (fill.overprint, fill.visible) = (true, false);
        let stroke = look.stroke_mut().unwrap();
        (stroke.overprint, stroke.visible) = (true, false);
        let id = d.alloc_id();
        let frame = shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0));
        let n = if type_path {
            let style = vectorcraft_doc::CharStyle { fill: black.clone(), ..Default::default() };
            let mut text = TextObject::point(craft_geom::Point::ZERO, "A", style);
            text.kind = TextKind::Area { frame };
            text.type_path_paint = Some(Box::new(look));
            Node::new(id, NodeKind::Text(Box::new(text)))
        } else {
            Node::path(id, frame, look)
        };
        d.insert(d.default_layer(), 1, n).unwrap();
        assert!(d.has_overprint(), "the hidden rows keep their overprint flags");
        assert_eq!(answers(&d), [false; 2], "both overprinting rows are hidden (type path: {type_path})");
    }

    let mut outer = brush_tile(false, BlendMode::Normal);
    let mut stroke = StrokeLayer::new(black.clone(), 1.0);
    stroke.brush = Some("Inner".into());
    outer.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(stroke));
    let art = |name: &str, art| Brush { name: name.into(), kind: BrushKind::Art(ArtBrush { art, ..Default::default() }) };
    let brushes = [art("Over", outer), art("Inner", brush_tile(true, BlendMode::Normal))];
    let line = shapes::line((10.0, 30.0).into(), (90.0, 30.0).into());
    let mut d = brushed_print_doc(&brushes, &black, vec![line]);
    assert_eq!(answers(&d), [false; 2], "the tile draws its own stroke as a plain stroke");
    let children = Arc::make_mut(&mut d.layers[0]).children_mut().unwrap();
    Arc::make_mut(&mut children[1]).appearance.stroke_mut().unwrap().brush = Some("Inner".into());
    assert_eq!(answers(&d), [true; 2], "the same brush overprints when the document stroke uses it directly");
}

/// Paint that is set to overprint and puts nothing down is not marked: a paint of None, a fill or stroke at
/// 0%, a stroke without a width, a white that Discard White Overprint knocks out, and the members of a
/// compound path, which its own fills and strokes paint.
#[test]
fn flattening_gets_the_answer_of_a_job_with_overprinting_rows_that_paint_nothing() {
    let black = || Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let answers_with = |change: &dyn Fn(&mut Node)| {
        let mut d = in_cmyk(overprinted());
        let children = Arc::make_mut(&mut d.layers[0]).children_mut().unwrap();
        change(Arc::make_mut(&mut children[1]));
        assert!(d.has_overprint(), "the document still has the overprint flag");
        answers(&d)
    };
    let fill = |paint: Paint| move |n: &mut Node| n.appearance.fill_mut().unwrap().paint = paint.clone();
    let stroke = |width: f64| {
        move |n: &mut Node| {
            n.appearance = Appearance::basic(Paint::None, black(), width).into();
            n.appearance.stroke_mut().unwrap().overprint = true;
        }
    };
    let compound = |overprint: bool| {
        move |n: &mut Node| {
            let mut own = n.appearance.clone();
            own.fill_mut().unwrap().overprint = overprint;
            let children = vec![Arc::new(Node { id: vectorcraft_doc::NodeId(900), ..n.clone() })];
            n.kind = vectorcraft_doc::NodeKind::Compound { children, rule: craft_geom::FillRule::NonZero };
            n.appearance = own;
        }
    };
    assert_eq!(answers_with(&fill(black())), [true; 2]);
    assert_eq!(answers_with(&fill(Paint::None)), [false; 2], "a fill of None");
    assert_eq!(answers_with(&fill(Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0)))), [false; 2], "a discarded white");
    assert_eq!(answers_with(&stroke(2.0)), [true; 2]);
    assert_eq!(answers_with(&stroke(0.0)), [false; 2], "a stroke without a width");
    assert_eq!(answers_with(&|n| n.appearance.fill_mut().unwrap().opacity = 0.0), [false; 2], "a clear fill");
    let clear_stroke = |n: &mut Node| {
        stroke(2.0)(n);
        n.appearance.stroke_mut().unwrap().opacity = 0.0;
    };
    assert_eq!(answers_with(&clear_stroke), [false; 2], "a clear stroke");
    assert_eq!(answers_with(&compound(true)), [true; 2]);
    assert_eq!(answers_with(&compound(false)), [false; 2], "only a member of the compound path is set to overprint");
}

#[test]
fn a_lab_spot_ink_prints_with_its_lab_alternate_in_tagged_and_device_cmyk() {
    let lab = Color::Lab { l: 60.0, a: 40.0, b: 50.0 };
    let mut d = in_cmyk(doc(&[(lab, false), (Color::cmyk(0.0, 1.0, 1.0, 0.0), false)]));
    d.swatches.push(Swatch { name: "Lab Ink".into(), paint: Paint::solid(lab), global: true, spot: true });
    let n = &mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0];
    *Arc::make_mut(n).appearance.items[0].paint_mut() = Paint::Solid { color: lab, swatch: Some("Lab Ink".into()), tint: 1.0 };
    for colors in [DocumentColors::Profile, DocumentColors::Device] {
        let text = job_text(&d, colors, false, json!({}));
        assert!(text.contains("[/Separation/Lab#20Ink[/Lab<<"), "{colors:?}");
    }
}

#[test]
fn a_route_that_draws_in_rgb_gets_every_color_in_srgb() {
    let ink = |c: &Color, intent| match *c {
        Color::Cmyk { c, m, y, k } => cms::active().cmyk_to_rgb([c, m, y, k], intent),
        c => panic!("{c:?}"),
    };
    let (red, black) = (Color::cmyk(0.29, 1.0, 0.98, 0.4), Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let gold = Color::cmyk(0.0, 0.2, 0.8, 0.1);
    let mut d = in_cmyk(doc(&[(red, false), (black, false), (gold, false), (Color::cmyk(1.0, 1.0, 1.0, 1.0), true), (gold, false)]));
    d.swatches.push(Swatch { name: "Gold".into(), paint: Paint::solid(gold), global: true, spot: true });
    let spot_stop = |offset, tint, color| GradientStop { swatch: Some("Gold".into()), tint, ..GradientStop::new(offset, color) };
    let fade = Gradient::new(GradientKind::Linear, vec![spot_stop(0.0, 1.0, gold), spot_stop(1.0, 0.5, Color::cmyk(0.0, 0.1, 0.4, 0.05))]);
    let linked = [
        Paint::Solid { color: gold, swatch: Some("Gold".into()), tint: 1.0 },
        Paint::Solid { color: Color::cmyk(1.0, 1.0, 1.0, 1.0), swatch: Some(vectorcraft_color::swatch::REGISTRATION.into()), tint: 1.0 },
        Paint::Gradient(Box::new(GradientPaint::new(fade))),
    ];
    for (n, paint) in Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().iter_mut().skip(2).zip(linked) {
        *Arc::make_mut(n).appearance.items[0].paint_mut() = paint;
    }
    let marked = json!({"marks": {"trim": true, "colorBars": true}});
    let text = job_text(&d, DocumentColors::Srgb, false, marked.clone());
    for space in ["/DeviceCMYK", "/Separation", "/DeviceN", "/ICCBased", "/OP"] {
        assert!(!text.contains(space), "{space}");
    }
    let fills = job_colours(&d, DocumentColors::Srgb, false, marked);
    assert!(fills.iter().all(|(op, _)| op != "k"), "{fills:?}");
    // Without a printer profile the job's intent has nothing to convert to: the canvas's is used.
    let intent = cms::active_settings().intent;
    let other = if intent == Intent::Saturation { Intent::Perceptual } else { Intent::Saturation };
    assert_eq!(
        job_colours(&d, DocumentColors::Srgb, false, json!({"color": {"intent": other}})),
        job_colours(&d, DocumentColors::Srgb, false, json!({}))
    );
    let shows = |fills: &[(String, Vec<f32>)], rgb: [f32; 3]| {
        // The writer stores 8 bits a component.
        fills.iter().any(|(op, v)| op == "rg" && v.len() == 3 && v.iter().zip(rgb).all(|(a, b)| (a - b).abs() < 0.003))
    };
    for c in [red, black, gold] {
        assert!(shows(&fills, ink(&c, intent)), "{c:?} as the document's profile shows it: {fills:?}");
    }
    // Output All Blacks as Rich Black: black ink alone at 100% is RGB black.
    let mut plain = in_cmyk(doc(&[(black, false), (Color::cmyk(0.0, 0.0, 0.0, 0.99), false)]));
    let rich = job_colours(&plain, DocumentColors::Srgb, true, json!({}));
    assert_eq!(rich[0], ("rg".to_string(), vec![0.0; 3]));
    assert!(shows(&rich[1..], ink(&Color::cmyk(0.0, 0.0, 0.0, 0.99), intent)), "a tint keeps its color: {rich:?}");
    // The option is for this route: the numbers stay where they are kept.
    let kept = job_colours(&plain, DocumentColors::Device, true, json!({}));
    assert_eq!(kept[0], ("k".to_string(), vec![0.0, 0.0, 0.0, 1.0]));
    plain.color_mode = ColorMode::Rgb;
    assert_eq!(job_colours(&plain, DocumentColors::Srgb, true, json!({})), kept, "an RGB document's colors print as they are");
}

/// RGB and gray colors of a CMYK document print like the inks the canvas separates them into: a
/// gray is black ink.
#[test]
fn rgb_and_gray_colors_of_a_cmyk_document_print_as_their_inks() {
    let green = Color::rgb(0.0, 1.0, 0.0);
    let d = in_cmyk(doc(&[(green, false), (Color::gray(0.5), false)]));
    for (colors, intent) in [(DocumentColors::Profile, Intent::default()), (DocumentColors::Srgb, cms::active_settings().intent)] {
        let [c, m, y, k] = cms::active().to_cmyk(&green, intent);
        let inks = in_cmyk(doc(&[(Color::cmyk(c, m, y, k), false), (Color::cmyk(0.0, 0.0, 0.0, 0.5), false)]));
        let set = json!({"color": {"intent": intent}});
        let (got, want) = (job_colours(&d, colors, false, set.clone()), job_colours(&inks, colors, false, set));
        assert_eq!((got.len(), got == want), (2, true), "{colors:?}: {got:?} vs {want:?}");
    }
    // Rich black takes the same inks: a full gray is black ink alone.
    let full = in_cmyk(doc(&[(Color::gray(1.0), false)]));
    assert_eq!(job_colours(&full, DocumentColors::Srgb, true, json!({})), [("rg".to_string(), vec![0.0; 3])]);
}

/// The pixels of a gradient written as an image mix the inks of its RGB and gray stops too.
#[test]
fn gradients_drawn_as_pixels_print_rgb_and_gray_stops_as_their_inks() {
    let (green, gray) = (Color::rgb(0.0, 1.0, 0.0), Color::gray(0.6));
    for (colors, intent) in [(DocumentColors::Profile, Intent::default()), (DocumentColors::Srgb, cms::active_settings().intent)] {
        let filled = |kind, stops: [Color; 2]| {
            let stops = vec![GradientStop::new(0.0, stops[0]), GradientStop::new(1.0, stops[1])];
            GradientPaint::new(Gradient { dither: true, ..Gradient::new(kind, stops) })
        };
        let printed = |g: GradientPaint| {
            let mut d = in_cmyk(doc(&[(Color::cmyk(1.0, 0.0, 0.0, 0.0), false)]));
            d.raster_effects_ppi = 72.0;
            let n = &mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0];
            *Arc::make_mut(n).appearance.items[0].paint_mut() = Paint::Gradient(Box::new(g));
            let settings = settings(json!({"color": {"intent": intent}}));
            let opts = PrintOptions { settings, created: Some(1_791_200_000), uncompressed: true, colors, ..Default::default() };
            print(&d, &opts).unwrap().bytes
        };
        let ink = |c: &Color| {
            let [c, m, y, k] = cms::active().to_cmyk(c, intent);
            Color::cmyk(c, m, y, k)
        };
        for kind in [GradientKind::Linear, GradientKind::Conic, GradientKind::Freeform, GradientKind::Contour] {
            for stops in [[green, gray], [green, Color::rgb(1.0, 0.0, 0.0)], [gray, Color::gray(0.0)]] {
                let own = filled(kind, stops);
                let mut inks = filled(kind, stops.map(|c| ink(&c)));
                if kind == GradientKind::Freeform {
                    // Its points are placed, and mixed from the stops, before they are separated.
                    let mut points = own.freeform_on(Rect::new(10.0, 10.0, 60.0, 60.0)).into_owned();
                    points.points.iter_mut().for_each(|p| p.color = ink(&p.color));
                    inks.freeform = Some(points);
                }
                let got = printed(own);
                assert!(String::from_utf8_lossy(&got).contains("/Subtype/Image"), "{colors:?} {kind:?} is written as pixels");
                assert!(got == printed(inks), "{colors:?} {kind:?} {stops:?}");
            }
        }
    }
}

/// An opacity mask hides by the brightness of its art on the canvas, where a gray or RGB black is
/// black: the job doesn't write it as black ink, which is lighter.
#[test]
fn black_opacity_mask_art_hides_all_of_the_object_in_print() {
    use craft::pdf::syntax::object::{Name, Object};
    let cases =
        [(DocumentColors::Profile, Color::gray(1.0)), (DocumentColors::Srgb, Color::gray(1.0)), (DocumentColors::Srgb, Color::rgb(0.0, 0.0, 0.0))];
    for (colors, black) in cases {
        let mut d = in_cmyk(doc(&[(Color::cmyk(0.0, 1.0, 0.0, 0.0), false)]));
        let half = shapes::rectangle(Rect::new(10.0, 10.0, 35.0, 60.0));
        let art = Node::path(d.alloc_id(), half, Appearance::basic(Paint::solid(black), Paint::None, 0.0));
        let n = &mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0];
        Arc::make_mut(n).extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, false)));
        let opts = PrintOptions { created: Some(1_791_200_000), uncompressed: true, colors, ..Default::default() };
        let file = Pdf::new(Arc::new(print(&d, &opts).unwrap().bytes)).unwrap();
        // The fill colors set in the job's forms, the mask's among them.
        let mut fills: Vec<Vec<f32>> = vec![];
        for o in file.objects() {
            let Object::Stream(s) = o else { continue };
            if s.dict().get::<Name<'_>>(b"Subtype").is_none_or(|n| n.as_ref() != b"Form") {
                continue;
            }
            let mut nums = vec![];
            for t in String::from_utf8_lossy(&s.decoded().unwrap()).split_whitespace() {
                match t.parse::<f32>() {
                    Ok(v) => nums.push(v),
                    Err(_) if ["rg", "k", "g", "scn"].contains(&t) => fills.push(std::mem::take(&mut nums)),
                    Err(_) => nums.clear(),
                }
            }
        }
        // One lightness, or three RGB components.
        assert!(fills.iter().any(|v| matches!(v.len(), 1 | 3) && v.iter().all(|v| *v == 0.0)), "{colors:?} {black:?}: {fills:?}");
    }
}

/// A gradient in an sRGB job holds the colors the canvas mixes in inks, on both sides of a moved
/// midpoint, and two spot inks side by side are printed over each other.
#[test]
fn gradients_in_srgb_hold_the_colors_the_canvas_shows() {
    let filled = |g: Gradient| {
        let mut d = in_cmyk(doc(&[(Color::cmyk(1.0, 0.0, 0.0, 0.0), false)]));
        for (name, m) in [("Cyan A", 0.0), ("Cyan B", 0.5)] {
            d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(Color::cmyk(1.0, m, 0.0, 0.0)), global: true, spot: true });
        }
        let n = &mut Arc::make_mut(&mut d.layers[0]).children_mut().unwrap()[0];
        *Arc::make_mut(n).appearance.items[0].paint_mut() = Paint::Gradient(Box::new(GradientPaint::new(g)));
        d
    };
    let job = |g: Gradient, colors| job_text(&filled(g), colors, false, json!({}));
    let mut stops = vec![GradientStop::new(0.0, Color::cmyk(1.0, 0.0, 0.0, 0.0)), GradientStop::new(1.0, Color::cmyk(0.0, 0.0, 1.0, 0.0))];
    stops[0].midpoint = 0.3;
    let moved = Gradient::new(GradientKind::Linear, stops);
    let steps = |text: &str| text.matches("/FunctionType 2").count();
    assert!(steps(&job(moved.clone(), DocumentColors::Srgb)) >= 16, "8 steps on each side of the midpoint");
    assert!(steps(&job(moved, DocumentColors::Profile)) < 8, "a viewer mixes the inks of the stops itself");

    let linked = |offset, name: &str, m| GradientStop { swatch: Some(name.into()), ..GradientStop::new(offset, Color::cmyk(1.0, m, 0.0, 0.0)) };
    let spots = Gradient::new(GradientKind::Linear, vec![linked(0.0, "Cyan A", 0.0), linked(1.0, "Cyan B", 0.5)]);
    let unlinked = |mut g: Gradient| {
        for s in &mut g.stops {
            (s.swatch, s.tint, s.plates) = (None, 1.0, None);
        }
        g
    };
    let shown = vectorcraft_doc::inks::shown_gradient(&filled(spots.clone()), &spots).expect("two inks printed over each other");
    let printed = job(spots.clone(), DocumentColors::Srgb);
    assert!(printed == job(unlinked(shown), DocumentColors::Srgb), "the gradient the canvas shows");
    assert!(printed != job(unlinked(spots), DocumentColors::Srgb), "not the mix of the two stop colors");
}

/// The bytes of jobs whose colors [`DocumentColors`] leaves alone are the same with each choice.
#[test]
fn document_colors_leave_other_jobs_alone() {
    let cmyk = in_cmyk(overprinted());
    let cases = [
        ("an RGB document", overprinted(), json!({})),
        ("a CMYK printer profile", cmyk.clone(), json!({"color": {"profile": GENERIC_CMYK}})),
        ("a printer profile that converts the numbers", cmyk.clone(), json!({"color": {"profile": GENERIC_CMYK, "preserveNumbers": false}})),
        ("an RGB printer profile", cmyk.clone(), json!({"color": {"profile": cms::SRGB}})),
        ("separations", cmyk, json!({"output": {"mode": "separations"}})),
    ];
    for (name, d, set) in cases {
        let bytes = |colors| {
            let opts = PrintOptions { settings: settings(set.clone()), created: Some(1_791_200_000), colors, ..Default::default() };
            print(&d, &opts).unwrap().bytes
        };
        let device = bytes(DocumentColors::Device);
        for colors in [DocumentColors::Profile, DocumentColors::Srgb] {
            assert!(bytes(colors) == device, "{name}: {colors:?}");
        }
    }
}

#[test]
fn separations_separate_with_a_cmyk_printer_profile() {
    // A mid grey: naive device CMYK puts it all on the black plate; a press profile doesn't.
    let d = doc(&[(Color::rgb(0.5, 0.5, 0.5), false)]);
    let cyan = |profile: &str| {
        let r = job(&d, json!({"output": {"mode": "separations"}, "color": {"profile": profile}}));
        colours(&r.bytes, 0)
    };
    let device = cyan(DEVICE_CMYK);
    let press = cyan(GENERIC_CMYK);
    assert_ne!(device, press, "the profile separates");
    // An RGB printer profile doesn't separate.
    let r = job(&d, json!({"output": {"mode": "separations"}, "color": {"profile": cms::SRGB}}));
    assert!(r.setting_notes.iter().any(|w| w.contains("RGB printer profile")), "{:?}", r.setting_notes);
}
