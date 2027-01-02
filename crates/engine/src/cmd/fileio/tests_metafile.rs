//! EMF and WMF through the commands: export of one artboard or each, raster effects as images,
//! open, place, paste, and the format lists.

use super::*;
use serde_json::{Value, json};

include!("../../tests/support/cmd/fileio/tests_metafile.rs");

/// An export refused for an empty or non-finite artboard among the chosen ones, or for no
/// artboard, gives the same error as before and turns no raster effect into an image; an export
/// that goes ahead does so once, and writes what `document.export` writes.
#[test]
fn a_refused_export_turns_no_raster_effects_into_images() {
    use craft_geom::Rect;
    use vectorcraft_metafile::Kind;
    let mut s = two_boards();
    let id = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 30, "height": 30})).unwrap()["id"].clone();
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [id]})).unwrap();
    let doc = s.doc().unwrap().doc.as_ref().clone();
    let run = |doc: &vectorcraft_doc::Document, p: Value, kind: Kind| {
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let r = super::metafile::encode_flattening(doc, &p, Some(true), kind, |d| {
            calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            crate::cmd::rasterfx::flatten_raster_effects_noting(d, None)
        });
        (r.map(|e| e.files).map_err(|e| e.to_string()), calls.load(std::sync::atomic::Ordering::Relaxed))
    };
    for kind in [Kind::Emf, Kind::Wmf] {
        let (files, calls) = run(&doc, json!({}), kind);
        assert_eq!(calls, 1, "{kind:?}");
        let files = files.unwrap();
        assert_eq!(files.len(), 2, "{kind:?}");
        let r = s.execute("document.export", &json!({"format": kind.id(), "useArtboards": true})).unwrap();
        let written: Vec<Vec<u8>> = r["files"].as_array().unwrap().iter().map(b64).collect();
        assert_eq!(files.into_iter().map(|(_, b)| b).collect::<Vec<_>>(), written, "{kind:?}");
        // The first artboard is fine; the second is empty, or has a corner that isn't finite.
        let x = doc.artboards[0].rect.x1 + 10.0;
        for empty in [Rect::new(x, 0.0, x, 100.0), Rect::new(0.0, 0.0, f64::NAN, 100.0), Rect::new(0.0, 0.0, 100.0, f64::INFINITY)] {
            let mut bad_doc = doc.clone();
            bad_doc.artboards[1].rect = empty;
            for p in [json!({}), json!({"artboards": [0, 1]}), json!({"artboards": [1]})] {
                let (files, calls) = run(&bad_doc, p.clone(), kind);
                let e = files.err().unwrap_or_default();
                assert!(e.contains("the export region is empty"), "{kind:?} {p}: {e}");
                assert_eq!(calls, 0, "{kind:?} {p}");
            }
        }
        // Reversed corners are an artboard like any other.
        let mut flipped = doc.clone();
        let r1 = flipped.artboards[1].rect;
        flipped.artboards[1].rect = Rect::new(r1.x1, r1.y1, r1.x0, r1.y0);
        let (files, calls) = run(&flipped, json!({}), kind);
        assert_eq!((files.map(|f| f.len()), calls), (Ok(2), 1), "{kind:?}");
        // No artboard to write.
        let mut none = doc.clone();
        none.artboards.clear();
        let (files, calls) = run(&none, json!({}), kind);
        let e = files.err().unwrap_or_default();
        assert!(e.contains("the document has no artboard"), "{kind:?}: {e}");
        assert_eq!(calls, 0, "{kind:?}");
    }
    // Through the command, the refusal reads as it did.
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).artboards[1].rect = Rect::new(0.0, 0.0, 0.0, 100.0);
    let e = s.execute("document.export", &json!({"format": "emf", "useArtboards": true})).unwrap_err().to_string();
    assert!(e.contains("the export region is empty"), "{e}");
}

/// A repeat draws its image, directly or through a symbol, on the artboards that its copies reach.
#[test]
fn a_lost_blend_mode_in_a_repeat_counts_where_its_copies_lie() {
    use super::export::{HiddenArtwork, writes_blend_loss};
    use craft_geom::{Affine, Rect};
    use std::sync::Arc;
    use vectorcraft_doc::{Document, ImageBlob, ImageObject, Node, NodeKind, RepeatKind, RepeatSpec, Symbol};

    for symbol in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let blob = ImageBlob::new("image/png", b"pixels".to_vec());
        let lost = std::collections::BTreeMap::from([("pic".to_string(), blob.bytes.clone())]);
        d.images.insert("pic".into(), blob);
        let image = ImageObject {
            key: "pic".into(),
            width: 40,
            height: 30,
            xf: Affine::translate((10.0, 10.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let image = Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)));
        let source = if symbol {
            d.symbols.push(Symbol { name: "Picture".into(), art: Arc::new(image), dynamic: false });
            Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Picture".into(), xf: Affine::IDENTITY })
        } else {
            image
        };
        let mut spec = RepeatSpec::grid(vec![Arc::new(source)], 460.0, 0.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("a grid") };
        (*rows, *cols) = (1, 2);
        let repeat = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, repeat).unwrap();
        for (x, warns) in [(0.0, true), (200.0, false), (500.0, true), (700.0, false)] {
            let artboard = Rect::new(x, 0.0, x + 100.0, 100.0);
            assert_eq!(writes_blend_loss(&d, &[artboard], HiddenArtwork::Omitted, &lost), warns, "artboard at {x}, symbol: {symbol}");
        }
    }
}

/// A symbol instance over two artboards draws its image on one of them, directly or through another
/// symbol. With a visible effect of its own, the instance counts as a whole.
#[test]
fn a_lost_blend_mode_in_a_symbol_counts_where_the_instance_places_it() {
    use super::export::{HiddenArtwork, writes_blend_loss};
    use craft_geom::{Affine, Rect, shapes};
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Document, Effect, ImageBlob, ImageObject, Node, NodeKind, Symbol};

    for (nested, effect) in [(false, false), (true, false), (false, true)] {
        let mut d = Document::new(100.0, 100.0);
        let blob = ImageBlob::new("image/png", b"pixels".to_vec());
        let lost = std::collections::BTreeMap::from([("pic".to_string(), blob.bytes.clone())]);
        d.images.insert("pic".into(), blob);
        let image = ImageObject {
            key: "pic".into(),
            width: 40,
            height: 30,
            xf: Affine::translate((110.0, 10.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut picture = Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)));
        if nested {
            d.symbols.push(Symbol { name: "Picture".into(), art: Arc::new(picture), dynamic: false });
            picture = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Picture".into(), xf: Affine::IDENTITY });
        }
        let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 40.0)), Appearance::default_art());
        let art = Node::group(d.alloc_id(), vec![Arc::new(square), Arc::new(picture)]);
        d.symbols.push(Symbol { name: "Wide".into(), art: Arc::new(art), dynamic: false });
        // The square is on the artboard at 100, and the image on the one at 200.
        let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Wide".into(), xf: Affine::translate((100.0, 0.0)) });
        if effect {
            instance.appearance.effects.push(Effect { id: "distort.transform".into(), visible: true, params: json!({"moveH": 1}) });
        }
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, instance).unwrap();

        for (x, warns) in [(0.0, false), (100.0, effect), (200.0, true)] {
            let artboard = Rect::new(x, 0.0, x + 100.0, 100.0);
            assert_eq!(writes_blend_loss(&d, &[artboard], HiddenArtwork::Omitted, &lost), warns, "artboard at {x}, nested {nested}, effect {effect}");
        }
    }
}

/// A group with a disabled Transform keeps its members on their own artboards.
#[test]
fn a_disabled_group_transform_keeps_blend_loss_on_its_artboard() {
    use super::export::{HiddenArtwork, writes_blend_loss};
    use craft_geom::Affine;
    use std::sync::Arc;
    use vectorcraft_doc::{Effect, ImageBlob, ImageObject, Node, NodeKind};

    let s = two_boards();
    let mut d = s.doc().unwrap().doc.as_ref().clone();
    let second = d.artboards[1].rect;
    let blob = ImageBlob::new("image/png", b"pixels".to_vec());
    let lost = std::collections::BTreeMap::from([("pic".to_string(), blob.bytes.clone())]);
    d.images.insert("pic".into(), blob);
    let image = ImageObject {
        key: "pic".into(),
        width: 40,
        height: 30,
        xf: Affine::translate((second.x0 + 10.0, second.y0 + 10.0)),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let image = Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)));
    let group_id = d.alloc_id();
    let children = Arc::make_mut(&mut d.layers[0]).children_mut().unwrap();
    let mut members = std::mem::take(children);
    members.push(Arc::new(image));
    let mut group = Node::group(group_id, members);
    group.appearance.effects.push(Effect { id: "distort.transform".into(), visible: false, params: json!({"moveH": -second.x0}) });
    children.push(Arc::new(group));

    assert!(!writes_blend_loss(&d, &[d.artboards[0].rect], HiddenArtwork::Omitted, &lost));
    assert!(writes_blend_loss(&d, &[second], HiddenArtwork::Omitted, &lost));
}

#[test]
fn only_an_enabled_opacity_mask_counts_toward_blend_loss() {
    use super::export::{HiddenArtwork, writes_blend_loss};
    use craft_geom::{Affine, Rect, shapes};
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Document, ImageBlob, ImageObject, Node, NodeKind, OpacityMask, Symbol};

    for symbol in [false, true] {
        let mut d = Document::new(100.0, 100.0);
        let blob = ImageBlob::new("image/png", b"pixels".to_vec());
        let lost = std::collections::BTreeMap::from([("pic".to_string(), blob.bytes.clone())]);
        d.images.insert("pic".into(), blob);
        let image = ImageObject {
            key: "pic".into(),
            width: 40,
            height: 30,
            xf: Affine::translate((10.0, 10.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let image = Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)));
        let mask_art = if symbol {
            d.symbols.push(Symbol { name: "Picture".into(), art: Arc::new(image), dynamic: false });
            Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Picture".into(), xf: Affine::IDENTITY })
        } else {
            image
        };
        let mut path = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 40.0)), Appearance::default_art());
        path.extras_mut().mask = Some(Box::new(OpacityMask { disabled: true, ..OpacityMask::new(mask_art, true) }));
        let layer = d.layers[0].id;
        let id = d.insert(Some(layer), 0, path).unwrap();
        let regions = [d.artboards[0].rect];

        assert!(!writes_blend_loss(&d, &regions, HiddenArtwork::Omitted, &lost), "disabled mask, symbol: {symbol}");
        d.node_mut(id).unwrap().extras_mut().mask.as_mut().unwrap().disabled = false;
        assert!(writes_blend_loss(&d, &regions, HiddenArtwork::Omitted, &lost), "enabled mask, symbol: {symbol}");
    }
}

/// An image that loses a blend mode counts only where the output shows it: not in a disabled mask under a
/// group that paints, as a hidden object in a symbol, a pattern or mask art, or at 0% opacity below the
/// clipping path of its group.
#[test]
fn only_an_image_that_shows_counts_toward_blend_loss() {
    use super::export::{HiddenArtwork, writes_blend_loss};
    use craft_geom::{Affine, Rect, shapes};
    use std::sync::Arc;
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, Document, ImageBlob, ImageObject, Node, NodeKind, OpacityMask, PatternDef, Symbol};

    for place in ["painted group", "symbol", "pattern", "mask art", "clip group"] {
        for shows in [false, true] {
            let mut d = Document::new(100.0, 100.0);
            let blob = ImageBlob::new("image/png", b"pixels".to_vec());
            let lost = std::collections::BTreeMap::from([("pic".to_string(), blob.bytes.clone())]);
            d.images.insert("pic".into(), blob);
            let image = ImageObject {
                key: "pic".into(),
                width: 40,
                height: 30,
                xf: Affine::translate((10.0, 10.0)),
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            let mut image = Node::new(d.alloc_id(), NodeKind::Image(Box::new(image)));
            let mut square = || Node::path(d.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 50.0, 40.0)), Appearance::default_art());
            let (mut object, mut other) = (square(), square());
            let id = d.alloc_id();
            let object = match place {
                "painted group" => {
                    object.extras_mut().mask = Some(Box::new(OpacityMask { disabled: !shows, ..OpacityMask::new(image, true) }));
                    let mut group = Node::group(id, vec![Arc::new(object)]);
                    group.appearance = Appearance::default_art().into();
                    group
                }
                "clip group" => {
                    image.opacity = if shows { 1.0 } else { 0.0 };
                    other.set_clipping_path(true);
                    Node::new(id, NodeKind::Group { children: vec![Arc::new(image), Arc::new(other)], clip: true })
                }
                _ => {
                    image.visible = shows;
                    let art = Node::group(id, vec![Arc::new(image), Arc::new(other)]);
                    match place {
                        "symbol" => {
                            d.symbols.push(Symbol { name: "Card".into(), art: Arc::new(art), dynamic: false });
                            object.kind = NodeKind::SymbolInstance { symbol: "Card".into(), xf: Affine::IDENTITY };
                        }
                        "pattern" => {
                            d.patterns.push(PatternDef::new("Tile", vec![Arc::new(art)]));
                            let fill = Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY };
                            object.appearance = Appearance::basic(fill, Paint::None, 0.0).into();
                        }
                        _ => object.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true))),
                    }
                    object
                }
            };
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, object).unwrap();
            for regions in [vec![], vec![d.artboards[0].rect]] {
                let warns = writes_blend_loss(&d, &regions, HiddenArtwork::Omitted, &lost);
                assert_eq!(warns, shows, "{place}, the image shows: {shows}, regions {regions:?}");
            }
        }
    }
}

/// Print jobs and the PDF and metafile exports warn once when an image they write loses the Multiply
/// mode of a shadow, and not when that art is on another artboard. EPS art under such a shadow is
/// flattened with it, so its export does not warn.
#[test]
fn print_and_metafiles_warn_once_of_a_lost_blend_mode_on_their_artboards() {
    let mut s = two_boards();
    let left = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id.0;
    let x = s.doc().unwrap().doc.artboards[1].rect.x0 + 50.0;
    let id = s.execute("shape.rectangle", &json!({"x": x, "y": 50, "width": 30, "height": 30})).unwrap()["id"].clone();
    let multiply = json!({"x": 4, "y": 4, "blur": 0, "opacity": 75, "mode": "multiply"});
    // A blur listed after the shadow would draw it as pixels on the canvas too.
    for (effect, params) in [("blur.gaussian", json!({"radius": 2})), ("stylize.dropShadow", multiply)] {
        s.execute("effect.apply", &json!({"effect": effect, "params": params, "ids": [id], "item": 0})).unwrap();
    }
    let count = |s: &mut Session, command: &str, p: Value| {
        let reply = s.execute(command, &p).unwrap_or_else(|e| panic!("{command} {p}: {e}"));
        reply["warnings"].as_array().into_iter().flatten().filter(|w| w.as_str() == Some(crate::cmd::rasterfx::BLENDS_LOST)).count()
    };
    for artboard in [0, 1] {
        for format in ["pdf", "emf", "wmf", "pict"] {
            assert_eq!(count(&mut s, "document.export", json!({"format": format, "artboard": artboard})), artboard, "{format}, artboard {artboard}");
        }
        assert_eq!(count(&mut s, "document.export", json!({"format": "eps", "artboard": artboard})), 0, "eps, artboard {artboard}");
        let range = (artboard + 1).to_string();
        for bitmap in [false, true] {
            for format in ["pdf", "postscript"] {
                let settings = json!({"artboards": "range", "range": range, "advanced": {"printAsBitmap": bitmap}});
                let job = json!({"format": format, "settings": settings});
                assert_eq!(count(&mut s, "file.print", job), artboard, "{format}, bitmap {bitmap}, artboard {artboard}");
            }
        }
    }
    // The clipping group spans both artboards. The symbol instance on the second draws the shadow.
    let instance = s.execute("symbol.new", &json!({"name": "Shadow", "ids": [id]})).unwrap()["id"].clone();
    let clip = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": x + 50.0, "height": 100})).unwrap()["id"].clone();
    s.execute("object.clippingMask.make", &json!({"ids": [left, instance, clip]})).unwrap();
    for artboard in [0, 1] {
        for format in ["pdf", "emf"] {
            let args = json!({"format": format, "artboard": artboard});
            assert_eq!(count(&mut s, "document.export", args), artboard, "{format}, clipping group, artboard {artboard}");
        }
    }
}

/// A placeable WMF of 1 × 1 inch: a rectangle filled with a cross hatch.
fn hatched_wmf() -> Vec<u8> {
    let words = |w: &[u16]| w.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
    // The placeable header's key, handle, box, units an inch and reserved words, and their sum.
    let head = [0xCDD7, 0x9AC6, 0, 0, 0, 1000, 1000, 1000, 0, 0];
    let mut v = words(&head);
    v.extend(words(&[head.iter().fold(0, |a, w| a ^ w)]));
    let records: [&[u16]; 6] = [
        &[0x020B, 0, 0],               // SetWindowOrg
        &[0x020C, 1000, 1000],         // SetWindowExt
        &[0x02FC, 2, 0x00FF, 0, 4],    // CreateBrushIndirect: a red cross hatch
        &[0x012D, 0],                  // SelectObject
        &[0x041B, 900, 900, 100, 100], // Rectangle (bottom, right, top, left)
        &[0x0000],                     // EOF
    ];
    let size = 9 + records.iter().map(|r| r.len() + 2).sum::<usize>();
    v.extend(words(&[1, 9, 0x0300, size as u16, 0, 1, 7, 0, 0]));
    for r in records {
        v.extend(words(&[r.len() as u16 + 2, 0]));
        v.extend(words(r));
    }
    v
}

/// From the corner of the object `n` holds that a pattern fills to the corner of its first tile.
fn tile_offset(n: &vectorcraft_doc::Node) -> Option<craft_geom::Vec2> {
    let mut found = None;
    n.walk(&mut |n| {
        if let vectorcraft_color::Paint::Pattern { xf, .. } = n.appearance.fill_paint() {
            found = n.geometric_bounds().map(|b| xf.translation() - b.origin().to_vec2());
        }
    });
    found
}

#[test]
fn pasted_hatches_move_with_the_objects_they_fill() {
    let data = vectorcraft_format::base64_encode(&hatched_wmf());
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "pic.wmf", "dataBase64": data})).unwrap();
    let opened = s.doc().unwrap().doc.layers[0].children().unwrap().iter().find_map(|n| tile_offset(n)).unwrap();
    let mut s = session(300.0, 300.0, 1);
    s.execute("clipboard.importEmf", &json!({"dataBase64": data, "center": [150, 150]})).unwrap();
    let check = |s: &Session, at: f64| {
        let doc = &s.doc().unwrap().doc;
        // The topmost object with a pattern: the last one pasted.
        let (n, pasted) = doc.layers[0].children().unwrap().iter().rev().find_map(|n| Some((n, tile_offset(n)?))).unwrap();
        let b = n.geometric_bounds().unwrap();
        assert!((b.center().x - at).abs() < 0.05, "{b:?}");
        assert!((pasted - opened).hypot() < 1e-6, "{pasted:?}, opened with {opened:?}");
    };
    s.execute("edit.pasteInPlace", &json!({})).unwrap();
    check(&s, 150.0);
    s.execute("edit.paste", &json!({"center": [201, 103]})).unwrap();
    check(&s, 201.0);
}
