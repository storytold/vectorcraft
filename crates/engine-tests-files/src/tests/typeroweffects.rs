//! Geometry effects on a fill or stroke of type's own in PDF, SVG and legacy `.ai` files: that fill or
//! stroke is a path, and the characters stay type. A file with type as outlines says so.

use craft_geom::{Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Effect, FillLayer, Node, NodeKind, StrokeLayer};
use vectorcraft_engine_test_support::pages::{differing, made, page, run};

use crate::*;

const WORDS: &str = "Test 123";

fn session() -> Session {
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 160, "height": 160}));
    s
}

/// Point type [`WORDS`] on the page.
fn words(s: &mut Session) -> NodeId {
    made(s, "text.create", json!({"x": 30, "y": 80, "text": WORDS, "size": 24}))
}

fn effect(id: &str, params: Value) -> Effect {
    Effect { id: id.into(), params, visible: true }
}

/// A light green fill with the effects `fx`.
fn fill(fx: Vec<Effect>) -> AppearanceItem {
    AppearanceItem::Fill(FillLayer { effects: fx, ..FillLayer::new(Paint::solid(Color::rgb(0.5, 1.0, 0.5))) })
}

/// A red stroke, 1 pt wide, with the effects `fx`.
fn stroke(fx: Vec<Effect>) -> AppearanceItem {
    AppearanceItem::Stroke(StrokeLayer { effects: fx, ..StrokeLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 1.0) })
}

/// Give object `id` the fills and strokes `below` and `above` its characters, and then what `change` does.
fn dress(s: &mut Session, id: NodeId, below: Vec<AppearanceItem>, above: Vec<AppearanceItem>, change: impl FnOnce(&mut Node)) {
    s.edit("Dress", |d, _| {
        let n = d.node_mut(id).expect("the type is in the document");
        let at = below.len();
        n.appearance.items = below.into_iter().chain(above).collect();
        n.appearance.set_contents_at(at);
        change(n);
        Ok(())
    })
    .unwrap();
}

/// What the art of `doc` is from the bottom up, a run of the same kind once, and the characters of its type
/// without spaces.
fn stack(doc: &Document) -> (Vec<&'static str>, String) {
    fn add(n: &Node, kinds: &mut Vec<&'static str>, text: &mut String) {
        match &n.kind {
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } => children.iter().for_each(|c| add(c, kinds, text)),
            NodeKind::Text(t) => {
                kinds.push("type");
                text.extend(t.plain_text().chars().filter(|c| !c.is_whitespace()));
            }
            NodeKind::Path { .. } | NodeKind::Compound { .. } => kinds.push("path"),
            NodeKind::Image(_) => kinds.push("image"),
            other => panic!("the file holds {other:?}"),
        }
    }
    let (mut kinds, mut text) = (vec![], String::new());
    doc.layers.iter().for_each(|l| add(l, &mut kinds, &mut text));
    kinds.dedup();
    (kinds, text)
}

/// The documents that the PDF and the SVG file of the document of `s` give when they are read back.
fn exported(s: &Session) -> [(&'static str, Document); 2] {
    let doc = &s.doc().unwrap().doc;
    let svg = vectorcraft_svg::export(doc, &vectorcraft_svg::ExportOptions::default());
    let pdf = vectorcraft_pdf::export(doc, &vectorcraft_pdf::PdfOptions::default()).unwrap();
    [("PDF", vectorcraft_pdf::import(&pdf).unwrap()), ("SVG", vectorcraft_svg::import(&svg).unwrap())]
}

/// Both files hold `want` from the bottom up with the characters `text`, and show the page of the canvas.
fn check(what: &str, s: &Session, want: &[&str], text: &str) {
    let canvas = page(&s.doc().unwrap().doc);
    assert!(canvas.iter().filter(|c| **c != [255; 3]).count() > 300, "{what}: the art is on the page");
    for (file, doc) in exported(s) {
        assert_eq!(stack(&doc), (want.to_vec(), text.to_string()), "{what}, {file}");
        let differ = differing(&canvas, &page(&doc));
        assert!(differ < 40, "{what}, {file}: {differ} pixels differ from the canvas");
    }
}

#[test]
fn only_the_fill_or_stroke_with_an_effect_becomes_a_path() {
    for (id, params) in [
        ("convertToShape.rectangle", json!({"extraW": 6, "extraH": 6})),
        ("path.offsetPath", json!({"offset": 3})),
        ("distort.roughen", json!({})),
        ("distort.zigZag", json!({"size": 2, "ridges": 3})),
        ("distort.transform", json!({"moveH": 8, "moveV": 10})),
        ("warp.arc", json!({"bend": 30})),
    ] {
        for stroked in [false, true] {
            let row = || if stroked { stroke(vec![effect(id, params.clone())]) } else { fill(vec![effect(id, params.clone())]) };
            let (mut below, mut above) = (session(), session());
            let text = words(&mut below);
            dress(&mut below, text, vec![row()], vec![], |_| {});
            check(&format!("{id} below, stroke: {stroked}"), &below, &["path", "type"], "Test123");
            let text = words(&mut above);
            dress(&mut above, text, vec![], vec![row()], |_| {});
            check(&format!("{id} above, stroke: {stroked}"), &above, &["type", "path"], "Test123");
        }
    }
}

/// Fills and strokes on both sides of the characters keep their order, with transparency of the object and
/// of a fill.
#[test]
fn the_order_and_the_transparency_of_the_fills_and_strokes_are_kept() {
    let offset = |by: f64| vec![effect("path.offsetPath", json!({"offset": by}))];
    let plain = |s: &mut Session, change: fn(&mut Node)| {
        let id = words(s);
        let below = vec![fill(vec![effect("convertToShape.rectangle", json!({"extraW": 12, "extraH": 12}))]), stroke(offset(4.0))];
        dress(s, id, below, vec![stroke(offset(2.0)), stroke(offset(6.0))], change);
    };
    type Change = fn(&mut Node);
    let changes: [(&str, Change); _] = [
        ("opaque", |_| {}),
        ("half opaque", |n| n.opacity = 0.5),
        ("multiplied", |n| n.blend = BlendMode::Multiply),
        ("a half opaque fill", |n| {
            if let Some(AppearanceItem::Fill(f)) = n.appearance.items.first_mut() {
                f.opacity = 0.5;
            }
        }),
    ];
    for (what, change) in changes {
        let mut s = session();
        plain(&mut s, change);
        check(what, &s, &["path", "type", "path"], "Test123");
    }
}

#[test]
fn area_type_threaded_type_and_type_on_a_path_stay_type() {
    let row = || fill(vec![effect("convertToShape.rectangle", json!({"extraW": 4, "extraH": 4}))]);
    let area = |y: u32| json!({"x": 20, "y": y, "text": "Area", "size": 20, "area": {"width": 110, "height": 30}});

    let mut s = session();
    let id = made(&mut s, "text.create", area(20));
    dress(&mut s, id, vec![row()], vec![], |_| {});
    check("area type", &s, &["path", "type"], "Area");
    // The painted frame stays below the fill: where both lie, the page shows the fill.
    dress(&mut s, id, vec![row()], vec![], |n| {
        if let NodeKind::Text(t) = &mut n.kind {
            t.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::rgb(0.2, 0.4, 1.0)), Paint::None, 0.0)));
        }
    });
    check("area type with a painted frame", &s, &["path", "type"], "Area");

    let mut s = session();
    // Its frame holds one line, so the last word flows into the next frame.
    let first = made(&mut s, "text.create", json!({"x": 20, "y": 20, "text": "Area wide words", "size": 20, "area": {"width": 110, "height": 30}}));
    let next = made(&mut s, "text.create", json!({"x": 20, "y": 90, "text": "Rest", "size": 20, "area": {"width": 110, "height": 30}}));
    run(&mut s, "select.set", json!({"ids": [first.0, next.0]}));
    run(&mut s, "text.thread.create", json!({}));
    dress(&mut s, next, vec![row()], vec![], |_| {});
    for (file, doc) in exported(&s) {
        // The path of the second frame's fill is there only when that frame shows characters.
        let (kinds, text) = stack(&doc);
        assert_eq!(kinds, ["type", "path", "type"], "threaded type, {file}");
        assert!(text.starts_with("Areawide") && text.contains("words"), "threaded type, {file}: {text}");
        let differ = differing(&page(&s.doc().unwrap().doc), &page(&doc));
        assert!(differ < 40, "threaded type, {file}: {differ} pixels differ from the canvas");
    }

    let mut s = session();
    let path = made(&mut s, "path.create", json!({"d": "M20 100 L140 90"}));
    let id = made(&mut s, "text.create", json!({"x": 20, "y": 30, "text": "Along", "size": 20}));
    run(&mut s, "type.fitTextToPath", json!({"id": id.0, "path": path.0, "distance": 4}));
    dress(&mut s, id, vec![row()], vec![], |_| {});
    let canvas = page(&s.doc().unwrap().doc);
    for (file, doc) in exported(&s) {
        assert_eq!(stack(&doc).1, "Along", "type on a path, {file}");
        let differ = differing(&canvas, &page(&doc));
        assert!(differ < 40, "type on a path, {file}: {differ} pixels differ from the canvas");
    }
}

/// An SVG filter that blurs.
fn svg_filter() -> Effect {
    effect("svg.filter", json!({"xml": r#"<filter id="Soft"><feGaussianBlur stdDeviation="2"/></filter>"#}))
}

/// The warnings about type written as outlines.
fn outline_warnings(s: &mut Session, params: Value) -> Vec<String> {
    let r = run(s, "document.export", params);
    let warnings = r["warnings"].as_array().cloned().unwrap_or_default();
    warnings.iter().filter_map(Value::as_str).filter(|w| w.contains("exported as outlines")).map(str::to_string).collect()
}

/// An instance of a symbol of plain type [`WORDS`], with `fx` on its fill, which has no paint of its own.
fn instance_of_words(s: &mut Session, fx: Effect) {
    let id = words(s);
    s.edit("Make a symbol", |d, _| {
        let member = d.alloc_id();
        let n = d.node_mut(id).expect("the type is in the document");
        let kind = NodeKind::SymbolInstance { symbol: "Words".into(), xf: craft_geom::Affine::IDENTITY };
        let mut art = std::mem::replace(n, Node::new(id, kind));
        n.appearance.items = vec![AppearanceItem::Fill(FillLayer { effects: vec![fx], ..FillLayer::new(Paint::None) })];
        art.id = member;
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Words".into(), art: std::sync::Arc::new(art) });
        Ok(())
    })
    .unwrap();
}

/// A PDF without transparency does not count reshaped type that the flattener draws into an image, and counts it where
/// it stays vector art.
#[test]
fn reshaped_type_in_an_image_of_the_flattener_does_not_count() {
    const ONE: &str = "1 type object is exported as outlines, because effects or perspective reshape its characters";
    for (balance, opacity, grouped, want) in
        [(0, 0.5, false, &[][..]), (0, 0.5, true, &[][..]), (0, 1.0, false, &[ONE][..]), (100, 0.5, false, &[ONE][..])]
    {
        let mut s = session();
        let id = words(&mut s);
        dress(&mut s, id, vec![], vec![], |n| n.appearance.effects.push(effect("warp.arc", json!({"bend": 30}))));
        let mut faded = id;
        if grouped {
            run(&mut s, "select.set", json!({"ids": [id.0]}));
            faded = made(&mut s, "object.group", json!({}));
        }
        dress(&mut s, faded, vec![], vec![], |n| n.opacity = opacity);
        let params = json!({"format": "pdf", "compatibility": "1.3", "preserveEditing": false, "flattener": {"balance": balance}});
        assert_eq!(outline_warnings(&mut s, params), want, "balance {balance}, opacity {opacity}, in a group: {grouped}");
    }
}

/// PDF and SVG files tell how many type objects effects turn into outlines, and say nothing where the
/// characters stay type, are in an image, do not show or are not on the artboard.
#[test]
fn a_file_tells_how_much_type_its_effects_turn_into_outlines() {
    const ONE: &str = "1 type object is exported as outlines, because effects or perspective reshape its characters";
    const TWO: &str = "2 type objects are exported as outlines, because effects or perspective reshape their characters";
    let bend = || effect("warp.arc", json!({"bend": 30}));
    let crystals = || effect("pixelate.crystallize", json!({"cellSize": 4}));
    type Make<'a> = &'a dyn Fn(&mut Session);
    /// The warnings of the PDF and of the SVG file.
    type Warnings = [&'static [&'static str]; 2];
    let cases: [(&str, Make<'_>, Warnings); _] = [
        (
            "plain type",
            &|s| {
                words(s);
            },
            [&[], &[]],
        ),
        (
            // A PDF holds the blurred type as an image, and an SVG file as outlines with a filter.
            "an effect and a blur on the type",
            &|s| {
                let id = words(s);
                let blur = effect("blur.gaussian", json!({"radius": 2}));
                dress(s, id, vec![], vec![], |n| n.appearance.effects.extend([bend(), blur]));
            },
            [&[], &[ONE]],
        ),
        (
            // SVG files keep an SVG filter that is the only pixel effect and the last effect.
            "an effect and an SVG filter on the type",
            &|s| {
                let id = words(s);
                dress(s, id, vec![], vec![], |n| n.appearance.effects.extend([bend(), svg_filter()]));
            },
            [&[], &[ONE]],
        ),
        (
            "an effect, a pixel effect and an SVG filter on the type",
            &|s| {
                let id = words(s);
                dress(s, id, vec![], vec![], |n| n.appearance.effects.extend([bend(), crystals(), svg_filter()]));
            },
            [&[], &[]],
        ),
        (
            "an effect on the type and a pixel effect on a fill",
            &|s| {
                let id = words(s);
                dress(s, id, vec![fill(vec![crystals()])], vec![], |n| n.appearance.effects.push(bend()));
            },
            [&[ONE], &[ONE]],
        ),
        (
            "an effect on the type and a shadow on a fill above its characters",
            &|s| {
                let id = words(s);
                let shadow = effect("stylize.dropShadow", json!({}));
                dress(s, id, vec![], vec![fill(vec![shadow])], |n| n.appearance.effects.push(bend()));
            },
            [&[ONE], &[ONE]],
        ),
        (
            "an effect on type whose characters have no paint and whose fill has a pixel effect",
            &|s| {
                let id = words(s);
                dress(s, id, vec![fill(vec![crystals()])], vec![], |n| {
                    let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
                    t.runs.iter_mut().for_each(|r| r.style.fill = Paint::None);
                    n.appearance.effects.push(bend());
                });
            },
            [&[], &[]],
        ),
        (
            "an effect on type at 0% opacity",
            &|s| {
                words(s);
                let id = words(s);
                dress(s, id, vec![], vec![], |n| {
                    n.opacity = 0.0;
                    n.appearance.effects.push(bend());
                });
            },
            [&[], &[]],
        ),
        (
            "an effect on a fill",
            &|s| {
                let id = words(s);
                dress(s, id, vec![fill(vec![bend()])], vec![], |_| {});
            },
            [&[], &[]],
        ),
        (
            "a move",
            &|s| {
                let id = words(s);
                dress(s, id, vec![], vec![], |n| n.appearance.effects.push(effect("distort.transform", json!({"moveH": 10}))));
            },
            [&[], &[]],
        ),
        (
            "an effect on the type",
            &|s| {
                let id = words(s);
                dress(s, id, vec![fill(vec![bend()])], vec![], |n| n.appearance.effects.push(bend()));
            },
            [&[ONE], &[ONE]],
        ),
        (
            "an effect on the group of two",
            &|s| {
                let ids = [words(s), words(s)];
                run(s, "select.set", json!({"ids": [ids[0].0, ids[1].0]}));
                let group = made(s, "object.group", json!({}));
                dress(s, group, vec![], vec![], |n| n.appearance.effects.push(bend()));
            },
            [&[TWO], &[TWO]],
        ),
        (
            // An SVG file holds all of the art when no artboard is chosen.
            "an effect on type off the artboard",
            &|s| {
                words(s);
                let id = made(s, "text.create", json!({"x": 900, "y": 80, "text": "Away", "size": 24}));
                dress(s, id, vec![], vec![], |n| n.appearance.effects.push(bend()));
            },
            [&[], &[ONE]],
        ),
        ("a shadow on the fill of an instance of plain type", &|s| instance_of_words(s, effect("stylize.dropShadow", json!({}))), [&[ONE], &[ONE]]),
        ("a pixel effect on the fill of an instance of plain type", &|s| instance_of_words(s, crystals()), [&[], &[]]),
    ];
    for (what, make, want) in cases {
        let mut s = session();
        make(&mut s);
        for (format, want) in ["pdf", "svg"].into_iter().zip(want) {
            assert_eq!(outline_warnings(&mut s, json!({"format": format})), want, "{what}, {format}");
        }
    }
}

/// Warped type whose characters have no paint and whose only fill becomes an image still has the vector art of its
/// color glyphs in the file, so it counts as outlines. Color glyphs that are bitmaps or transparent do not count.
#[test]
fn warped_type_without_paint_counts_when_its_color_glyphs_are_vector_art() {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colour_bitmap_family, colour_bitmap_font, colr_alpha_font, colr_family, colr_font};
    const CLEAR: &str = "Typerowtest Clear";
    const ONE: &str = "1 type object is exported as outlines, because effects or perspective reshape its characters";
    let _fonts = crate::adding_fonts();
    let db = vectorcraft_text::FontDb::global();
    db.add_font(colr_font(false).expect("the font with layers builds"));
    db.add_font(colour_bitmap_font(true).expect("the font with bitmaps builds"));
    db.add_font(colr_alpha_font(CLEAR, 0.0).expect("the font with a transparent layer builds"));
    let with_color = format!("{COLOUR_CHAR}F");
    let cases: [(&str, &str, &str, &[&str]); 4] = [
        ("a glyph of layers", colr_family(false), &with_color, &[ONE]),
        ("a glyph with a transparent layer", CLEAR, &with_color, &[]),
        ("letters of the font with layers", colr_family(false), "F", &[]),
        ("a bitmap glyph", colour_bitmap_family(true), &with_color, &[]),
    ];
    for (what, family, text, want) in cases {
        let mut s = session();
        let id = made(&mut s, "text.create", json!({"x": 30, "y": 80, "text": text, "size": 24, "font": family}));
        let crystals = effect("pixelate.crystallize", json!({"cellSize": 4}));
        dress(&mut s, id, vec![fill(vec![crystals])], vec![], |n| {
            let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
            t.runs.iter_mut().for_each(|r| r.style.fill = Paint::None);
            n.appearance.effects.push(effect("warp.arc", json!({"bend": 30})));
        });
        for format in ["pdf", "svg"] {
            assert_eq!(outline_warnings(&mut s, json!({"format": format})), want, "{what}, {format}");
        }
    }
}

/// Warped type whose letters have no paint and whose only fill becomes an image counts as outlines when the paint of
/// another part of it draws. A painted space or tab draws only its underline or its tab leader.
#[test]
fn warped_type_counts_only_when_its_painted_characters_draw() {
    use vectorcraft_doc::text::{TabAlign, TabStop, TextRun};
    const ONE: &str = "1 type object is exported as outlines, because effects or perspective reshape its characters";
    // The painted characters, whether they are underlined, and the leader of the tab stop.
    let cases: [(&str, bool, &str, &[&str]); 6] = [
        ("x", false, "", &[ONE]),
        (" ", false, "", &[]),
        (" ", true, "", &[ONE]),
        ("\t", false, "", &[]),
        ("\t", false, ".", &[ONE]),
        (" ", false, ".", &[]),
    ];
    for (painted, underline, leader, want) in cases {
        let mut s = session();
        let id = made(&mut s, "text.create", json!({"x": 20, "y": 80, "text": format!("Ab{painted}cd"), "size": 24}));
        let crystals = effect("pixelate.crystallize", json!({"cellSize": 4}));
        dress(&mut s, id, vec![fill(vec![crystals])], vec![], |n| {
            let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
            let mut style = t.runs[0].style.clone();
            assert!(!style.fill.is_none(), "new type has a fill");
            let mut bare = style.clone();
            bare.fill = Paint::None;
            style.underline = underline;
            t.runs = vec![TextRun::new("Ab", bare.clone()), TextRun::new(painted, style), TextRun::new("cd", bare)];
            t.para.tabs = vec![TabStop { position: 80.0, align: TabAlign::Left, leader: leader.into(), align_on: '.' }];
            n.appearance.effects.push(effect("warp.arc", json!({"bend": 30})));
        });
        for format in ["pdf", "svg"] {
            let found = outline_warnings(&mut s, json!({"format": format}));
            assert_eq!(found, want, "{painted:?} painted, underline: {underline}, leader: {leader:?}, {format}");
        }
    }
}

/// Warped area type with a fill whose pixel effect and blended shadow need the painted frame under them becomes one
/// image with that frame, so it does not count as outlines. An SVG file that keeps hidden art makes the same image of
/// hidden type. Without a painted frame the characters stay beside the image of the fill and count.
#[test]
fn warped_type_in_one_image_with_its_frame_does_not_count_shown_or_hidden() {
    const ONE: &str = "1 type object is exported as outlines, because effects or perspective reshape its characters";
    for (visible, framed, want) in [(true, false, &[ONE][..]), (true, true, &[][..]), (false, false, &[ONE][..]), (false, true, &[][..])] {
        let mut s = session();
        let area = json!({"x": 20, "y": 60, "text": "Area", "size": 20, "area": {"width": 110, "height": 30}});
        let id = made(&mut s, "text.create", area);
        let effects = vec![effect("pixelate.crystallize", json!({"cellSize": 4})), effect("stylize.dropShadow", json!({"mode": "multiply"}))];
        dress(&mut s, id, vec![fill(effects)], vec![], |n| {
            if framed {
                let NodeKind::Text(t) = &mut n.kind else { panic!("type") };
                t.type_path_paint = Some(Box::new(Appearance::basic(Paint::solid(Color::rgb(0.2, 0.4, 1.0)), Paint::None, 0.0)));
            }
            n.appearance.effects.push(effect("warp.arc", json!({"bend": 30})));
            n.visible = visible;
        });
        let params = json!({"format": "svg", "hiddenLayers": true, "outlineText": false});
        assert_eq!(outline_warnings(&mut s, params), want, "visible: {visible}, painted frame: {framed}");
    }
}

/// A layer with visible artwork that includes warped type, and a hidden sublayer with warped
/// type at `x`.
fn type_beside_raster(raster: Effect, x: f64) -> Session {
    let mut s = session();
    s.edit("Add warped type", |d, _| {
        let layer = d.layers[0].id;
        let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), Appearance::default_art());
        let mut hidden = Node::layer(d.alloc_id(), "Hidden type", vectorcraft_doc::LayerColor::Preset(0));
        hidden.visible = false;
        let mut warped = |origin| {
            let style = vectorcraft_doc::CharStyle { size: 24.0, fill: Paint::solid(Color::BLACK), ..Default::default() };
            let text = vectorcraft_text::test_fonts::crossed_type(origin, false, style).unwrap();
            let mut text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
            text.appearance.effects.push(effect("warp.arc", json!({"bend": 30})));
            text
        };
        hidden.children_mut().unwrap().push(Arc::new(warped(Point::new(x, 80.0))));
        let visible = warped(Point::new(90.0, 120.0));
        d.insert(Some(layer), 0, square).unwrap();
        d.insert(Some(layer), 1, visible).unwrap();
        d.insert(Some(layer), 2, hidden).unwrap();
        d.node_mut(layer).unwrap().appearance.effects.push(raster);
        Ok(())
    })
    .unwrap();
    s
}

#[test]
fn files_warn_about_warped_type_retained_beside_rasterize() {
    const ONE: &str = "1 type object is exported as outlines, because effects or perspective reshape its characters";
    for (params, want) in [
        (json!({"format": "pdf", "createLayers": true, "advanced": {"outlineText": false}}), &[ONE][..]),
        (json!({"format": "svg", "hiddenLayers": true, "outlineText": false}), &[ONE][..]),
        (json!({"format": "pdf", "createLayers": false, "advanced": {"outlineText": false}}), &[][..]),
    ] {
        let mut s = type_beside_raster(effect("rasterize", json!({})), 30.0);
        assert_eq!(outline_warnings(&mut s, params.clone()), want, "{params}");
    }
}

/// SVG Tiny 1.2 has no filters, so the type is in an image there.
#[test]
fn svg_profiles_count_filtered_type_only_where_they_write_it() {
    const ONE: &str = "1 type object is exported as outlines, because effects or perspective reshape its characters";
    for (profile, want) in [("svg11", &[ONE][..]), ("tiny12", &[][..])] {
        let mut s = session();
        let id = words(&mut s);
        dress(&mut s, id, vec![], vec![], |n| n.appearance.effects.extend([effect("warp.arc", json!({"bend": 30})), svg_filter()]));
        assert_eq!(outline_warnings(&mut s, json!({"format": "svg", "profile": profile})), want, "{profile}");
    }
}

/// An SVG file that keeps hidden art holds the hidden type of a symbol beside the image of its instance.
#[test]
fn hidden_warped_type_of_a_rasterized_instance_is_reported_where_the_file_keeps_it() {
    const ONE: &str = "1 type object is exported as outlines, because effects or perspective reshape its characters";
    for (hidden_layers, want) in [(true, &[ONE][..]), (false, &[][..])] {
        let mut s = session();
        let text = words(&mut s);
        dress(&mut s, text, vec![], vec![], |n| {
            n.appearance.effects.push(effect("warp.arc", json!({"bend": 30})));
            n.visible = false;
        });
        s.edit("Place a symbol", |d, _| {
            let hidden = d.remove(text).expect("the type is in the document");
            let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), Appearance::default_art());
            let art = Node::group(d.alloc_id(), vec![Arc::new(square), hidden]);
            d.symbols.push(vectorcraft_doc::Symbol { name: "Badge".into(), art: Arc::new(art), dynamic: false });
            let kind = NodeKind::SymbolInstance { symbol: "Badge".into(), xf: craft_geom::Affine::IDENTITY };
            let mut instance = Node::new(d.alloc_id(), kind);
            instance.appearance.effects.push(effect("rasterize", json!({})));
            d.insert(Some(d.layers[0].id), 0, instance).unwrap();
            Ok(())
        })
        .unwrap();
        let params = json!({"format": "svg", "hiddenLayers": hidden_layers, "outlineText": false});
        assert_eq!(outline_warnings(&mut s, params), want, "hiddenLayers: {hidden_layers}");
    }
}

#[test]
fn pdf_counts_only_on_page_type_retained_beside_a_blurred_layer() {
    const ONE: &str = "1 type object is exported as outlines, because effects or perspective reshape its characters";
    for (x, want) in [(30.0, &[ONE][..]), (900.0, &[][..])] {
        let mut s = type_beside_raster(effect("blur.gaussian", json!({"radius": 2})), x);
        let params = json!({"format": "pdf", "artboard": 0, "createLayers": true, "advanced": {"outlineText": false}});
        assert_eq!(outline_warnings(&mut s, params), want, "type at x = {x}");
    }
}

/// A group turned half around its center brings its warped type from the right of the artboard onto it when
/// the rectangle that becomes an image is at the left of the page. With the image moved far to the right, the
/// center is there too and the type stays off the artboard.
#[test]
fn type_turned_around_a_rasterized_member_is_reported_where_it_lands() {
    const ONE: &str = "1 type object is exported as outlines, because effects or perspective reshape its characters";
    for (move_by, want) in [(0, &[ONE][..]), (500, &[][..])] {
        let mut s = session();
        let text = made(&mut s, "text.create", json!({"x": 260, "y": 85, "text": "Hi", "size": 24}));
        dress(&mut s, text, vec![], vec![], |n| n.appearance.effects.push(effect("warp.arc", json!({"bend": 30}))));
        let square = made(&mut s, "path.create", json!({"d": "M0 60 L20 60 L20 100 L0 100 Z"}));
        dress(&mut s, square, vec![], vec![fill(vec![])], |n| {
            n.appearance.effects.extend([effect("rasterize", json!({})), effect("distort.transform", json!({"moveH": move_by}))]);
        });
        run(&mut s, "select.set", json!({"ids": [text.0, square.0]}));
        let group = made(&mut s, "object.group", json!({}));
        dress(&mut s, group, vec![], vec![], |n| n.appearance.effects.push(effect("distort.transform", json!({"rotate": 180}))));
        assert_eq!(outline_warnings(&mut s, json!({"format": "svg", "artboard": 0})), want, "moved by {move_by}");
    }
}

/// The image of a clip group that a Transform effect moves out of the clip counts where it is placed: the
/// group around it and the type is then from 60 to past 400, and half a turn puts the type at 60.
#[test]
fn type_turned_around_the_moved_image_of_a_clip_group_is_reported() {
    const ONE: &str = "1 type object is exported as outlines, because effects or perspective reshape its characters";
    let mut s = session();
    let text = made(&mut s, "text.create", json!({"x": 400, "y": 85, "text": "Hi", "size": 24}));
    dress(&mut s, text, vec![], vec![], |n| n.appearance.effects.push(effect("warp.arc", json!({"bend": 30}))));
    let square = |s: &mut Session| made(s, "path.create", json!({"d": "M170 60 L290 60 L290 100 L170 100 Z"}));
    let (art, clip) = (square(&mut s), square(&mut s));
    dress(&mut s, art, vec![], vec![fill(vec![])], |_| {});
    run(&mut s, "select.set", json!({"ids": [art.0, clip.0]}));
    run(&mut s, "object.clippingMask.make", json!({}));
    let clipped = s.doc().unwrap().selection.objects[0];
    dress(&mut s, clipped, vec![], vec![], |n| {
        n.appearance.effects.extend([effect("rasterize", json!({})), effect("distort.transform", json!({"moveH": -110}))]);
    });
    run(&mut s, "select.set", json!({"ids": [text.0, clipped.0]}));
    let group = made(&mut s, "object.group", json!({}));
    dress(&mut s, group, vec![], vec![], |n| n.appearance.effects.push(effect("distort.transform", json!({"rotate": 180}))));
    assert_eq!(outline_warnings(&mut s, json!({"format": "svg", "artboard": 0})), [ONE]);
}

/// A legacy `.ai` file tells when an effect on a fill or stroke of type is left out because its plug-in is
/// not installed.
#[test]
fn a_legacy_ai_warns_of_an_effect_on_a_fill_that_it_cannot_apply() {
    for (id, want) in [("path.offsetPath", 0), ("plugin.not-installed", 1)] {
        for stroked in [false, true] {
            let mut s = session();
            let text = words(&mut s);
            let fx = vec![effect(id, json!({}))];
            dress(&mut s, text, vec![if stroked { stroke(fx) } else { fill(fx) }], vec![], |_| {});
            let r = run(&mut s, "file.saveCopy", json!({"format": "ai", "aiVersion": "7", "outlineText": false}));
            let warnings = r["warnings"].as_array().cloned().unwrap_or_default();
            let left = warnings.iter().filter_map(Value::as_str).filter(|w| w.contains("a geometry effect could not be applied in full"));
            assert_eq!(left.count(), want, "{id}, stroke: {stroked}: {warnings:?}");
        }
    }
}

/// A legacy `.ai` file, whose type has no fills or strokes of its own, keeps the characters as type too, with
/// every fill and stroke as a path in its place.
#[test]
fn a_legacy_ai_keeps_the_characters_beside_the_fill_with_an_effect() {
    let mut s = session();
    let id = words(&mut s);
    dress(&mut s, id, vec![fill(vec![effect("convertToShape.rectangle", json!({"extraW": 6, "extraH": 6}))])], vec![stroke(vec![])], |_| {});
    let canvas = page(&s.doc().unwrap().doc);
    for (outline_text, want) in [(false, (vec!["path", "type", "path"], "Test123")), (true, (vec!["path"], ""))] {
        let r = run(&mut s, "file.saveCopy", json!({"format": "ai", "aiVersion": "7", "outlineText": outline_text}));
        run(&mut s, "document.open", json!({"name": "Row.ai", "dataBase64": r["dataBase64"]}));
        let doc = &s.doc().unwrap().doc;
        assert_eq!(stack(doc), (want.0, want.1.to_string()), "outlineText: {outline_text}");
        let differ = differing(&canvas, &page(doc));
        assert!(differ < 60, "outlineText: {outline_text}: {differ} pixels differ from the canvas");
        run(&mut s, "file.close", json!({}));
    }
}
