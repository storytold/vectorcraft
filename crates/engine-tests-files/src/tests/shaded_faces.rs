//! A file and a print job tell why a 3D object in Rendered mode has its shaded faces in them and not its image.

use std::sync::Arc;

use craft_geom::Affine;
use serde_json::{Value, json};
use vectorcraft_color::{Color, Gradient, GradientPaint, Paint};
use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
use vectorcraft_doc::symbol_overrides::SymbolOverride;
use vectorcraft_doc::{
    Appearance, AppearanceItem, Document, Effect, FillLayer, LayerColor, Node, NodeKind, OpacityMask, PatternDef, RepeatSpec, Symbol,
};
use vectorcraft_engine::cmd::print::{PreviewArtCache, preview_with_art};
use vectorcraft_engine::cmd::rasterfx::with_png_export_warnings;
use vectorcraft_render::effects;
use vectorcraft_render::effects::rendered::{OPAQUE_ONLY, PATHS_ONLY, TOO_LARGE};

use crate::{NodeId, Session};

/// Extrude & Bevel in Rendered mode with the mapped graphics `graphics`.
fn solid(graphics: Value) -> Effect {
    let params = json!({"depth": 5, "render": {"mode": "rendered", "quality": "low"}, "graphics": graphics});
    effects::new_effect(effects::EXTRUDE, &params).unwrap()
}

/// The effects of an object that an image shows.
fn image() -> Vec<Effect> {
    vec![solid(json!([]))]
}

/// The effects of an object whose mapped graphic keeps it from being drawn as an image.
fn with_graphic() -> Vec<Effect> {
    vec![solid(json!([{"symbol": "Mark"}]))]
}

/// The effects of an object whose later effect reshapes faces and not images.
fn reshaped() -> Vec<Effect> {
    vec![solid(json!([])), offset()]
}

fn offset() -> Effect {
    effects::new_effect("path.offsetPath", &json!({"offset": 2})).unwrap()
}

/// A document of 200 by 100 pt with the symbol "Mark" and three squares, the third off the artboard.
fn squares() -> (Session, [NodeId; 3]) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let ids = [10.0, 100.0, 400.0].map(|x| super::rect(&mut s, x, 20.0, 20.0, 20.0));
    s.execute("threeD.addGraphic", &json!({"name": "Mark", "ids": [ids[0].0]})).unwrap();
    (s, ids)
}

/// Adds a black square to the document of [`squares`], from `x` across and `side` wide. Its mapped graphic keeps it from
/// being drawn as an image, and its faces are seen from the front, so they have the outline of the square.
fn add_square_from_the_front(s: &mut Session, x: f64, side: f64) {
    let id = super::rect(s, x, 20.0, side, side);
    s.edit("Set Up", |d, _| {
        let mut look = with_graphic();
        for angle in ["rotationX", "rotationY", "rotationZ"] {
            look[0].params[angle] = json!(0);
        }
        let n = d.node_mut(id).unwrap();
        n.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        n.appearance.effects = look;
        Ok(())
    })
    .unwrap();
}

/// How often the warnings of `reply` say `reason`.
fn told(reply: &Value, reason: &str) -> usize {
    let warnings = ["warnings", "warningDetails"].into_iter().filter_map(|key| reply[key].as_array()).flatten();
    warnings.filter(|w| **w == reason).count()
}

/// How often the warnings of `reply` say that solid colors only are drawn, and that a later effect reshapes paths.
fn reasons(reply: &Value) -> [usize; 2] {
    [OPAQUE_ONLY, PATHS_ONLY].map(|reason| told(reply, reason))
}

/// The [`reasons`] that Save for Web gives at `percent` of the size for the image of the selected slice, which has the
/// number `slice`, or for the whole image without one: when it writes the image, previews it, saves its color table and
/// looks for a file size.
fn web_reasons(s: &mut Session, slice: Option<usize>, percent: f64) -> [[usize; 2]; 4] {
    let scope = if slice.is_some() { "selected" } else { "none" };
    [
        ("document.exportForWeb", json!({"format": "png24", "slices": scope, "percent": percent})),
        ("document.exportForWeb.preview", json!({"format": "png24", "percent": percent})),
        ("document.exportForWeb.saveColorTable", json!({"format": "png8", "percent": percent})),
        ("webExport.optimizeToFileSize", json!({"format": "png24", "percent": percent, "desiredK": 100})),
    ]
    .map(|(command, mut params)| {
        if let Some(number) = slice.filter(|_| command != "document.exportForWeb") {
            params["slice"] = json!(number);
        }
        reasons(&s.execute(command, &params).unwrap())
    })
}

/// Each reason is one warning of every file and print job that holds the faces, and of each preview of one, however
/// many objects have it. An object that an image shows gives none. A hidden one and one off the artboard count only
/// for a file with an editing copy, which holds all of the art. A native file, which keeps the effect, gives none, and
/// neither does a text file, which holds no art.
#[test]
fn an_export_tells_once_why_3d_objects_have_their_shaded_faces() {
    let (mut s, ids) = squares();
    let mut wrong = vec![];
    for (state, looks, visible, shown, all) in [
        ("images", [image(), image(), image()], true, [0, 0], [0, 0]),
        ("a graphic", [with_graphic(), image(), vec![]], true, [1, 0], [1, 0]),
        ("two graphics", [with_graphic(), with_graphic(), vec![]], true, [1, 0], [1, 0]),
        ("both reasons", [with_graphic(), reshaped(), vec![]], true, [1, 1], [1, 1]),
        ("hidden", [with_graphic(), vec![], vec![]], false, [0, 0], [1, 0]),
        ("off the artboard", [vec![], image(), with_graphic()], true, [0, 0], [1, 0]),
    ] {
        s.edit("Set Up", |d, _| {
            for (id, look) in ids.into_iter().zip(looks) {
                let n = d.node_mut(id).unwrap();
                n.visible = visible || id != ids[0];
                n.appearance.effects = look;
            }
            Ok(())
        })
        .unwrap();
        for (command, params, want) in [
            ("document.export", json!({"format": "svg", "artboard": 0}), shown),
            ("document.export", json!({"format": "png", "artboard": 0}), shown),
            ("document.export", json!({"format": "eps", "useArtboards": true}), shown),
            ("document.export", json!({"format": "eps", "editableEps": true}), all),
            ("document.export", json!({"format": "dxf", "useArtboards": true}), shown),
            ("document.export", json!({"format": "emf"}), shown),
            ("document.export", json!({"format": "wmf"}), shown),
            ("document.export", json!({"format": "hpgl"}), shown),
            ("document.export", json!({"format": "cmx"}), shown),
            ("document.export", json!({"format": "txt"}), [0, 0]),
            ("document.export", json!({"format": "ai"}), all),
            ("document.export", json!({"format": "ai", "editingData": false}), shown),
            ("document.export", json!({"format": "ai", "aiVersion": "7", "hiddenObjects": "omit"}), shown),
            ("document.exportPdf", json!({"compatibility": "1.3", "preserveEditing": false}), shown),
            ("document.exportPdf", json!({"compatibility": "1.7", "preserveEditing": false}), shown),
            ("document.exportPdf", json!({"compatibility": "1.7", "preserveEditing": true}), all),
            ("file.print", json!({"format": "pdf"}), shown),
            ("file.print", json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true}}}), shown),
            ("file.print", json!({"format": "postscript"}), shown),
            ("print.preview", json!({"format": "pdf"}), shown),
            ("print.preview", json!({"format": "postscript"}), shown),
            ("document.exportForWeb", json!({"format": "png24"}), shown),
            ("document.exportForWeb.preview", json!({"format": "png24"}), shown),
            ("document.exportForWeb.saveColorTable", json!({"format": "png8"}), shown),
            ("webExport.optimizeToFileSize", json!({"format": "png24", "desiredK": 100}), shown),
            ("document.save", json!({"format": "vectorcraft"}), [0, 0]),
        ] {
            let got = reasons(&s.execute(command, &params).unwrap());
            if got != want {
                wrong.push(format!("{state}, {command} {params}: {got:?}"));
            }
        }
        let doc = &s.doc().unwrap().doc;
        let (_, warnings) = with_png_export_warnings(doc, Default::default(), 0, doc.artboards[0].rect, None, |_| ());
        let got = reasons(&json!({"warnings": warnings}));
        if got != shown {
            wrong.push(format!("{state}, a PNG of the artboard: {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Save for Web gives the reasons for the objects in the slices that it writes, or in the whole image. The preview of a
/// slice, its color table and the search for its file size give those for the objects in the slice.
#[test]
fn save_for_web_tells_of_the_shaded_faces_in_the_images_it_writes() {
    let (mut s, [first, _, beside]) = squares();
    s.edit("Set Up", |d, _| {
        d.node_mut(first).unwrap().appearance.effects = with_graphic();
        d.node_mut(beside).unwrap().appearance.effects = reshaped();
        Ok(())
    })
    .unwrap();
    // The slices are the two halves of the artboard, so their numbers are 1 and 2. Only the first is over an object
    // with a 3D effect. The other such object is off the artboard.
    let slices = [0, 100].map(|x| {
        let made = s.execute("object.slice.create", &json!({"x": x, "y": 0, "width": 100, "height": 100})).unwrap();
        made["id"].clone()
    });
    for ((id, number), want) in slices.into_iter().zip(1..).zip([[1, 0], [0, 0]]) {
        s.execute("object.slice.select", &json!({"slices": [id]})).unwrap();
        assert_eq!(web_reasons(&mut s, Some(number), 100.0), [want; 4], "slice {number}");
    }
    for (clip, want) in [(true, [1, 0]), (false, [1, 1])] {
        let params = json!({"format": "png24", "slices": "none", "clipToArtboard": clip});
        assert_eq!(reasons(&s.execute("document.exportForWeb", &params).unwrap()), want, "{params}");
    }
}

/// The image of a slice has whole pixels, each 20 pt wide at 5% of the size. Save for Web tells of an object in those
/// pixels that is beside the slice, and not of one in the part of the slice that they leave out.
#[test]
fn save_for_web_tells_of_the_shaded_faces_in_the_whole_pixels_of_a_slice() {
    for (width, x, want) in [(29, 24.0, [0, 0]), (31, 34.0, [1, 0])] {
        let (mut s, _) = squares();
        add_square_from_the_front(&mut s, x, 2.0);
        s.execute("object.slice.create", &json!({"x": 0, "y": 0, "width": width, "height": 100})).unwrap();
        assert_eq!(web_reasons(&mut s, Some(1), 5.0), [want; 4], "an object at {x} pt and a slice {width} pt wide");
    }
}

/// The whole image has whole pixels too. The image of an artboard 200 pt wide is 10 pixels wide at 5.2% of the size, and
/// they end about 8 pt before its edge. At 5.3% it is 11 pixels wide, and they end about 8 pt past the edge. Save for Web
/// tells of an object that those pixels show.
#[test]
fn save_for_web_tells_of_the_shaded_faces_in_the_whole_pixels_of_an_image() {
    for (percent, x, want) in [(5.2, 195.0, [0, 0]), (5.3, 203.0, [1, 0])] {
        let (mut s, _) = squares();
        add_square_from_the_front(&mut s, x, 2.0);
        assert_eq!(web_reasons(&mut s, None, percent), [want; 4], "an object at {x} pt and an image at {percent}% of the size");
    }
}

/// The image of an export has whole pixels too, so the export tells of an object that they show past the edge of the
/// artboard, and not of one in the last part of the artboard that they leave out.
#[test]
fn an_image_export_tells_of_the_shaded_faces_in_its_whole_pixels() {
    for (scale, x, want) in [(0.052, 195.0, [0, 0]), (0.053, 203.0, [1, 0])] {
        let (mut s, _) = squares();
        add_square_from_the_front(&mut s, x, 2.0);
        for format in ["png", "jpg", "psd"] {
            let params = json!({"format": format, "artboard": 0, "scale": scale});
            assert_eq!(reasons(&s.execute("document.export", &params).unwrap()), want, "{params}, an object at {x} pt");
        }
    }
}

/// A comparison draws the artboard with the pixels of its image, which can have one row more or less than the artboard
/// needs. It tells of an object below the artboard that those pixels show. Here each pixel is 12.5 pt high.
#[test]
fn a_comparison_tells_of_the_shaded_faces_in_the_pixels_of_its_image() {
    let dir = vectorcraft_testkit::TempDir::new("compare-shaded-faces");
    let (mut s, _) = squares();
    s.execute("artboard.setProps", &json!({"index": 0, "height": 19})).unwrap();
    add_square_from_the_front(&mut s, 50.0, 2.0);
    for (rows, want) in [(1, [0, 0]), (2, [1, 0])] {
        let path = dir.join(format!("{rows}.png"));
        image::RgbaImage::from_pixel(16, rows, image::Rgba([255; 4])).save(&path).unwrap();
        let out = s.execute("document.compare", &json!({"path": path.to_string_lossy()})).unwrap();
        assert_eq!(reasons(&out), want, "an image with {rows} rows of pixels");
    }
}

/// The vector pages of a print job hold the objects within 1 pt of the artboard, so the job tells of one that starts
/// less than 1 pt past its edge. A job that prints the page as a bitmap does not. Neither tells of an object 5 pt past
/// the edge. The preview gives what the job gives.
#[test]
fn a_print_job_tells_of_the_shaded_faces_within_1_pt_of_its_vector_pages() {
    for (past, on_vector_pages) in [(0.9, [1, 0]), (5.0, [0, 0])] {
        let (mut s, _) = squares();
        add_square_from_the_front(&mut s, 200.0 + past, 20.0);
        for (bitmap, want) in [(false, on_vector_pages), (true, [0, 0])] {
            for format in ["pdf", "postscript"] {
                let params = json!({"format": format, "settings": {"advanced": {"printAsBitmap": bitmap}}});
                for command in ["print.preview", "file.print"] {
                    assert_eq!(reasons(&s.execute(command, &params).unwrap()), want, "{command} {params}, {past} pt past the edge");
                }
            }
        }
    }
}

/// The pages of an EPS and of a PDF hold the objects within 1 pt of the artboard, so the export tells of one that starts
/// less than 1 pt past its edge. With stroke trimming on, they hold only the objects that meet the artboard.
#[test]
fn an_eps_and_a_pdf_tell_of_the_shaded_faces_within_1_pt_of_their_pages_without_stroke_trimming() {
    for (past, trims, want) in [(0.9, false, [1, 0]), (5.0, false, [0, 0]), (0.9, true, [0, 0]), (-10.0, true, [1, 0])] {
        let (mut s, _) = squares();
        add_square_from_the_front(&mut s, 200.0 + past, 20.0);
        for (command, params) in [
            ("document.export", json!({"format": "eps", "useArtboards": true})),
            ("document.exportPdf", json!({"compatibility": "1.3", "preserveEditing": false})),
            ("document.exportPdf", json!({"compatibility": "1.7", "preserveEditing": false})),
        ] {
            let out = effects::stroke::with_trim_inner_lobes(trims, || s.execute(command, &params)).unwrap();
            assert_eq!(reasons(&out), want, "{command} {params}, {past} pt past the edge, stroke trimming {trims}");
        }
    }
}

/// A print preview that keeps its artwork between settings tells of the objects on the artboards that each of them
/// prints. After an edit it tells of the new effect.
#[test]
fn a_kept_print_preview_tells_of_the_shaded_faces_on_the_artboards_it_prints() {
    let (mut s, [.., beside]) = squares();
    s.execute("artboard.new", &json!({"x": 300, "y": 0, "width": 200, "height": 100})).unwrap();
    let mut cache = PreviewArtCache::default();
    for (look, want) in [(with_graphic(), [1, 0]), (reshaped(), [0, 1]), (image(), [0, 0])] {
        s.edit("Set Up", |d, _| {
            d.node_mut(beside).unwrap().appearance.effects = look;
            Ok(())
        })
        .unwrap();
        let got = ["1", "2", "2", "1"].map(|range| {
            let (preview, _) = preview_with_art(&s, &json!({"settings": {"artboards": "range", "range": range}}), &mut cache).unwrap();
            reasons(&preview)
        });
        assert_eq!(got, [[0, 0], want, want, [0, 0]]);
    }
}

/// A kept print preview decodes no texture of a library material. Its background check does, and the next preview then
/// tells of one that can't be read, as a print job does at once.
#[test]
fn a_kept_print_preview_tells_of_an_unread_texture_after_its_background_check() {
    for (cut, want) in [(0, 0), (20, 1)] {
        let (mut s, [first, ..]) = squares();
        s.edit("Set Up", |d, _| {
            let mut look = image();
            look[0].params["material"] = json!({"maps": {"normal": {"key": "Texture", "linear": true}}});
            d.node_mut(first).unwrap().appearance.effects = look;
            Ok(())
        })
        .unwrap();
        let doc = &s.doc().unwrap().doc;
        let reason = effects::rendered_warning(doc, doc.node(first).unwrap()).unwrap();
        s.edit("Set Up", |d, _| {
            let mut file = crate::tests_links::png(8, 8, crate::tests_links::RED);
            file.truncate(file.len() - cut);
            d.images.insert("Texture".into(), vectorcraft_doc::ImageBlob::png(file));
            Ok(())
        })
        .unwrap();
        let mut cache = PreviewArtCache::default();
        let previewed = |cache: &mut PreviewArtCache| told(&preview_with_art(&s, &json!({}), cache).unwrap().0, &reason);
        assert_eq!(previewed(&mut cache), 0, "{cut} bytes cut off: nothing has decoded the texture");
        cache.start_image_check(0.0).unwrap()();
        assert_eq!(cache.found_undecodable(), want == 1, "{cut} bytes cut off");
        assert_eq!(previewed(&mut cache), want, "{cut} bytes cut off: the preview after the check");
        assert!(!cache.found_undecodable() && !cache.needs_image_check(), "{cut} bytes cut off: the preview has the answer");
        assert_eq!(told(&s.execute("file.print", &json!({"format": "pdf"})).unwrap(), &reason), want, "{cut} bytes cut off: the job");
    }
}

/// A fill and a stroke with a 3D effect of their own each give their reason, and the Offset Path of the group around
/// their object gives one more.
#[test]
fn an_export_tells_the_reasons_of_a_fill_of_a_stroke_and_of_the_group_around_them() {
    let (mut s, [first, ..]) = squares();
    let svg = |s: &mut Session| reasons(&s.execute("document.export", &json!({"format": "svg"})).unwrap());
    for (state, looks, want) in [
        ("images", [image(), image()], [0, 0]),
        ("a graphic on the fill and a later effect on the stroke", [with_graphic(), reshaped()], [1, 1]),
        ("a later effect on the fill and a graphic on the stroke", [reshaped(), with_graphic()], [1, 1]),
        ("a graphic on the fill", [with_graphic(), image()], [1, 0]),
    ] {
        s.edit("Set Up", |d, _| {
            let n = d.node_mut(first).unwrap();
            n.appearance = Appearance::default_art().into();
            for (item, look) in n.appearance.items.iter_mut().zip(looks) {
                *item.effects_mut() = look;
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(svg(&mut s), want, "{state}");
    }
    s.execute("select.set", &json!({"ids": [first.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("effect.apply", &json!({"effect": "path.offsetPath", "item": null, "params": {"offset": 2}})).unwrap();
    assert_eq!(svg(&mut s), [1, 1], "in a group with an Offset Path");
}

/// A texture of a library material that can't be read is told in place of the reason for the faces, which leave it out.
/// A guide and an object without a fill or stroke have no faces, so they give no reason. Neither does such an object as a
/// clipping path.
#[test]
fn an_export_tells_of_a_texture_that_its_shaded_faces_leave_out() {
    for (case, paints, is_guide, clip, want) in [
        ("a square", true, false, false, 1),
        ("a square without a fill or stroke", false, false, false, 0),
        ("a clipping path without a fill or stroke", false, false, true, 0),
        ("a guide", true, true, false, 0),
    ] {
        let (mut s, [first, second, _]) = squares();
        s.edit("Set Up", |d, _| {
            let mut look = with_graphic();
            look[0].params["material"] = json!({"maps": {"baseColor": {"key": "Missing", "linear": true}}});
            d.node_mut(first).unwrap().appearance.effects = look;
            // The clipping path shows the other square, which is moved to the same place.
            d.node_mut(second).unwrap().transform(Affine::translate((-90.0, 0.0)), false);
            Ok(())
        })
        .unwrap();
        let doc = &s.doc().unwrap().doc;
        let reason = effects::rendered_warning(doc, doc.node(first).unwrap()).unwrap();
        s.edit("Set Up", |d, _| {
            let n = d.node_mut(first).unwrap();
            if !paints {
                n.appearance.items.clear();
            }
            if let NodeKind::Path { guide, .. } = &mut n.kind {
                *guide = is_guide;
            }
            n.set_clipping_path(clip);
            let group = d.alloc_id();
            d.wrap(&[first, second], |children| Node::new(group, NodeKind::Group { children, clip })).unwrap();
            Ok(())
        })
        .unwrap();
        for (command, params) in [
            ("document.export", json!({"format": "svg"})),
            ("document.export", json!({"format": "png", "artboard": 0})),
            ("document.exportPdf", json!({"compatibility": "1.7", "preserveEditing": false})),
            ("file.print", json!({"format": "pdf"})),
        ] {
            let reply = s.execute(command, &params).unwrap();
            assert_eq!((told(&reply, &reason), reasons(&reply)), (want, [0, 0]), "{case}, {command} {params}");
        }
    }
}

/// A gradient that Don't Fill Open Paths leaves out of a file is no reason for shaded faces: the file has the image of
/// the stroke.
#[test]
fn an_export_does_not_tell_of_an_open_fill_that_it_leaves_out() {
    let (mut s, _) = squares();
    let open = s.execute("path.create", &json!({"d": "M50 20 H70 V40"})).unwrap();
    let open = NodeId(open["id"].as_u64().unwrap());
    for (hidden, want) in [(false, [1, 0]), (true, [0, 0])] {
        s.edit("Set Up", |d, _| {
            d.setup.dont_fill_open_paths = hidden;
            let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
            let n = d.node_mut(open).unwrap();
            n.appearance = Appearance::basic(gradient, Paint::solid(Color::BLACK), 2.0).into();
            n.appearance.effects = image();
            Ok(())
        })
        .unwrap();
        for (command, params) in [
            ("document.export", json!({"format": "svg"})),
            ("document.export", json!({"format": "png", "artboard": 0})),
            ("document.export", json!({"format": "emf"})),
            ("document.export", json!({"format": "eps", "editableEps": true})),
            ("document.export", json!({"format": "ai"})),
            ("document.export", json!({"format": "ai", "aiVersion": "7"})),
            ("document.exportPdf", json!({"compatibility": "1.7", "preserveEditing": false})),
            ("file.print", json!({"format": "pdf"})),
        ] {
            assert_eq!(reasons(&s.execute(command, &params).unwrap()), want, "{command} {params}, hidden: {hidden}");
        }
    }
}

/// A 3D object in a symbol counts while an object of the file shows the symbol, and not for the layer on which the
/// symbol is edited. One in an opacity mask counts too, also in the mask of an object in a mask, unless the mask is
/// disabled.
#[test]
fn an_export_looks_for_shaded_faces_in_the_symbols_and_masks_it_shows() {
    let (mut s, [first, second, _]) = squares();
    let svg = |s: &mut Session| reasons(&s.execute("document.export", &json!({"format": "svg", "artboard": 0})).unwrap());
    s.edit("Set Up", |d, _| {
        d.node_mut(first).unwrap().appearance.effects = with_graphic();
        Ok(())
    })
    .unwrap();
    let instance = s.execute("symbol.new", &json!({"name": "Raised Square", "ids": [first.0]})).unwrap();
    let instance = NodeId(instance["id"].as_u64().unwrap());
    assert_eq!(svg(&mut s), [1, 0], "a symbol with an instance");
    s.edit("Set Up", |d, _| {
        d.remove(instance).unwrap();
        Ok(())
    })
    .unwrap();
    assert_eq!(svg(&mut s), [0, 0], "a symbol without an instance");
    s.execute("symbol.edit", &json!({"name": "Raised Square"})).unwrap();
    assert_eq!(svg(&mut s), [0, 0], "the layer on which the symbol is edited");
    s.execute("symbol.exitEditing", &json!({})).unwrap();
    s.edit("Set Up", |d, _| {
        let id = d.alloc_id();
        let n = d.node_mut(second).unwrap();
        let mut art = n.clone();
        art.id = id;
        art.appearance.effects = with_graphic();
        n.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
        Ok(())
    })
    .unwrap();
    assert_eq!(svg(&mut s), [1, 0], "an opacity mask");
    for (disabled, want) in [(false, [1, 0]), (true, [0, 0])] {
        s.edit("Set Up", |d, _| {
            let id = d.alloc_id();
            let n = d.node_mut(second).unwrap();
            let mut art = n.clone();
            art.id = id;
            art.extras_mut().mask.as_mut().unwrap().disabled = disabled;
            n.extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
            Ok(())
        })
        .unwrap();
        assert_eq!(svg(&mut s), want, "the mask of an object in a mask, disabled: {disabled}");
    }
}

/// The fill of an object in a symbol counts as an instance draws it, with the instance's own fill for the object or
/// the color that a Repeater gives its copies. So it does for an instance inside another symbol.
#[test]
fn an_export_checks_the_fill_drawn_by_a_symbol_instance() {
    let solid = Paint::solid(Color::BLACK);
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    for (case, fill, override_fill, repeater_color, want) in [
        ("solid fill", &solid, None, None, 0),
        ("gradient fill", &gradient, None, None, 1),
        ("gradient over solid", &solid, Some(&gradient), None, 1),
        ("solid over gradient", &gradient, Some(&solid), None, 0),
        ("the color of a Repeater over gradient", &gradient, None, Some(&solid), 0),
    ] {
        for nested in [false, true] {
            let (mut s, [first, ..]) = squares();
            s.edit("Set Up", |d, _| {
                let mut art = d.remove(first).unwrap();
                let n = Arc::make_mut(&mut art);
                n.appearance.set_fill(fill.clone());
                n.appearance.effects = image();
                d.symbols.push(Symbol { name: "Raised Square".into(), art, dynamic: true });
                let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Raised Square".into(), xf: Affine::IDENTITY });
                if let Some(fill) = override_fill {
                    instance.extras_mut().symbol_overrides.push(SymbolOverride { fill: Some(fill.clone()), ..Default::default() });
                }
                instance.extras_mut().repeater_color = repeater_color.map(|color| Box::new(color.clone()));
                if nested {
                    d.symbols.push(Symbol { name: "Outer".into(), art: Arc::new(instance), dynamic: false });
                    instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Outer".into(), xf: Affine::IDENTITY });
                }
                d.insert(Some(d.layers[0].id), 0, instance).unwrap();
                Ok(())
            })
            .unwrap();
            let reply = s.execute("document.export", &json!({"format": "svg"})).unwrap();
            assert_eq!(told(&reply, OPAQUE_ONLY), want, "{case}, nested: {nested}");
        }
    }
}

/// An image has room for about 120 pt at 2400 ppi. An object in a symbol counts at the size that an instance gives
/// it, with its stroke of 1 pt at the instance's factor for stroke weights.
#[test]
fn an_export_checks_the_size_drawn_by_a_symbol_instance() {
    for (side, scale, strokes, want) in
        [(20.0, 1.0, 1.0, 0), (20.0, 20.0, 1.0, 1), (20.0, 1.0, 400.0, 1), (400.0, 1.0, 1.0, 1), (400.0, 0.05, 1.0, 0)]
    {
        let (mut s, _) = squares();
        let id = super::rect(&mut s, 0.0, 0.0, side, side);
        s.edit("Set Up", |d, _| {
            let mut art = d.remove(id).unwrap();
            let n = Arc::make_mut(&mut art);
            n.appearance = Appearance::basic(Paint::solid(Color::WHITE), Paint::solid(Color::BLACK), 1.0).into();
            n.appearance.effects = image();
            n.appearance.effects[0].params["render"]["resolution"] = json!(2400);
            d.symbols.push(Symbol { name: "Raised Square".into(), art, dynamic: false });
            let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Raised Square".into(), xf: Affine::scale(scale) });
            instance.extras_mut().art_stroke_scale = Some(strokes);
            d.insert(Some(d.layers[0].id), 0, instance).unwrap();
            Ok(())
        })
        .unwrap();
        let reply = s.execute("document.export", &json!({"format": "svg"})).unwrap();
        assert_eq!(told(&reply, TOO_LARGE), want, "{side} pt at {scale} scale, strokes at {strokes}");
    }
}

/// How often an SVG of lines of 60 pt with the brush "Raised" says that a 3D render is too large. `kind` makes the brush
/// of a square of `side` pt whose image has 2400 ppi, and each line has one of the weights `widths`.
fn too_large_in_brush(kind: fn(Node) -> vectorcraft_brush::BrushKind, side: f64, widths: &[f64]) -> usize {
    let (mut s, _) = squares();
    let id = super::rect(&mut s, 0.0, 0.0, side, side);
    let lines: Vec<NodeId> = (0..widths.len())
        .map(|i| {
            let y = 30 + 20 * i;
            NodeId(s.execute("shape.line", &json!({"x1": 20, "y1": y, "x2": 80, "y2": y})).unwrap()["id"].as_u64().unwrap())
        })
        .collect();
    s.edit("Set Up", |d, _| {
        store_raised(d, id, kind);
        for (line, width) in lines.iter().zip(widths) {
            d.node_mut(*line).unwrap().appearance = raised_stroke(*width).into();
        }
        Ok(())
    })
    .unwrap();
    told(&s.execute("document.export", &json!({"format": "svg"})).unwrap(), TOO_LARGE)
}

/// Takes the square `id` out of `d` and gives it a 3D effect whose image has 2400 ppi.
fn raised_square(d: &mut Document, id: NodeId) -> Node {
    let mut art = Arc::unwrap_or_clone(d.remove(id).unwrap());
    art.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
    art.appearance.effects = image();
    art.appearance.effects[0].params["render"]["resolution"] = json!(2400);
    art
}

/// Takes the square `id` out of `d` for the art of the brush "Raised" ([`raised_square`]).
fn store_raised(d: &mut Document, id: NodeId, kind: fn(Node) -> vectorcraft_brush::BrushKind) {
    let art = raised_square(d, id);
    vectorcraft_brush::store(d, &[vectorcraft_brush::Brush { name: "Raised".into(), kind: kind(art) }]);
}

/// A stroke of `width` pt with the brush "Raised".
fn raised_stroke(width: f64) -> Appearance {
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), width);
    look.stroke_mut().unwrap().brush = Some("Raised".into());
    look
}

/// An image has room for about 120 pt at 2400 ppi. The art of a brush counts at the size at which a stroke draws it,
/// which is its own size times the stroke weight across the path. The largest of several strokes decides.
#[test]
fn an_export_checks_the_size_at_which_strokes_draw_the_art_of_a_brush() {
    use vectorcraft_brush::{ArtBrush, BrushKind, PatternBrush, Scatter};

    // The first copy lies half a step from the start of the line, at 50 pt for a copy of 500 pt.
    let scatter: fn(Node) -> BrushKind = |art| BrushKind::Scatter(Scatter { art, spacing: (20.0, 20.0), ..Default::default() });
    let along: fn(Node) -> BrushKind = |art| BrushKind::Art(ArtBrush { art, ..Default::default() });
    let tiles: fn(Node) -> BrushKind = |side| BrushKind::Pattern(PatternBrush { side, ..Default::default() });
    let sizes: [(f64, &[f64], usize); 7] = [
        (20.0, &[1.0], 0),
        (20.0, &[25.0], 1),
        (500.0, &[0.04], 0),
        (500.0, &[1.0], 1),
        (20.0, &[1.0, 25.0], 1),
        (20.0, &[25.0, 1.0], 1),
        (500.0, &[0.04, 0.02], 0),
    ];
    for (case, kind) in [("scatter", scatter), ("art", along), ("pattern", tiles)] {
        for (side, widths, want) in sizes {
            assert_eq!(too_large_in_brush(kind, side, widths), want, "{case} brush of {side} pt, strokes of {widths:?} pt");
        }
    }
}

/// The copy of brush art that needs the largest image decides, also when another copy covers more of the page. The 3D
/// effect turns each copy by 45°. At 2400 ppi, an image of 142 by 142 pt for a copy of 200 by 0.5 pt is too large, and one
/// of 42 by 42 pt for a copy of 30 by 30 pt is not. A copy of 240 by 0.6 pt along a path at 45° stands upright then, and
/// needs 0.6 by 240 pt. The art can be in a symbol.
#[test]
fn an_export_checks_the_copy_of_brush_art_that_needs_the_largest_image() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Scatter};

    let along: fn(Node) -> BrushKind = |art| BrushKind::Art(ArtBrush { art, ..Default::default() });
    let scatter: fn(Node) -> BrushKind =
        |art| BrushKind::Scatter(Scatter { art, spacing: (20.0, 20.0), rotation_relative_to_path: true, ..Default::default() });
    // The art, its width and height, and how far the line of each stroke goes across and down and the weight of the stroke.
    let stretched = ((20.0, 20.0), [(200.0, 0.0, 0.025), (30.0, 0.0, 1.5)]);
    let turned = ((200.0, 0.5), [(60.0, 0.0, 1.0), (45.0, 45.0, 1.2)]);
    for (case, kind, in_symbol, ((w, h), [thin, other])) in
        [("art", along, false, stretched), ("scatter", scatter, false, turned), ("scattered symbol", scatter, true, turned)]
    {
        for (strokes, want) in [(vec![thin], 1), (vec![other], 0), (vec![thin, other], 1), (vec![other, thin], 1)] {
            let (mut s, _) = squares();
            let id = super::rect(&mut s, 0.0, 0.0, w, h);
            let lines: Vec<(NodeId, f64)> = strokes
                .iter()
                .enumerate()
                .map(|(i, (across, down, width))| {
                    let y = 20.0 + 20.0 * i as f64;
                    let line = s.execute("shape.line", &json!({"x1": 0, "y1": y, "x2": across, "y2": y + down})).unwrap();
                    (NodeId(line["id"].as_u64().unwrap()), *width)
                })
                .collect();
            s.edit("Set Up", |d, _| {
                let mut art = raised_square(d, id);
                for (angle, degrees) in [("rotationX", 0), ("rotationY", 0), ("rotationZ", 45)] {
                    art.appearance.effects[0].params[angle] = json!(degrees);
                }
                if in_symbol {
                    d.symbols.push(Symbol { name: "Bar".into(), art: Arc::new(art), dynamic: false });
                    art = Node::new(id, NodeKind::SymbolInstance { symbol: "Bar".into(), xf: Affine::IDENTITY });
                }
                vectorcraft_brush::store(d, &[Brush { name: "Raised".into(), kind: kind(art) }]);
                for (line, width) in &lines {
                    d.node_mut(*line).unwrap().appearance = raised_stroke(*width).into();
                }
                Ok(())
            })
            .unwrap();
            let reply = s.execute("document.export", &json!({"format": "svg"})).unwrap();
            assert_eq!(told(&reply, TOO_LARGE), want, "{case} brush, strokes of {strokes:?}");
        }
    }
}

/// Each copy of a symbol in the art of a brush counts, also after copies of a symbol with a path of 50,000 anchors beside its
/// 3D object. At 2400 ppi, an image of 20 pt is not too large and one of 200 pt is.
#[test]
fn an_export_checks_each_copy_of_a_large_symbol_in_the_art_of_a_brush() {
    use craft_geom::{PathData, Point, SubPath};
    use vectorcraft_brush::{Brush, BrushKind, Scatter};

    // The length and the weight of each line. The first has four copies of 20 pt, 4 pt apart, and the second copies of 200 pt.
    for (lines, want) in [(vec![(16.0, 1.0)], 0), (vec![(16.0, 1.0), (60.0, 10.0)], 1)] {
        let (mut s, _) = squares();
        let id = super::rect(&mut s, 0.0, 0.0, 20.0, 20.0);
        let drawn: Vec<(NodeId, f64)> = lines
            .iter()
            .map(|(across, width)| {
                let line = s.execute("shape.line", &json!({"x1": 0, "y1": 50, "x2": across, "y2": 50})).unwrap();
                (NodeId(line["id"].as_u64().unwrap()), *width)
            })
            .collect();
        s.edit("Set Up", |d, _| {
            let square = raised_square(d, id);
            let points: Vec<Point> = (0..50_000).map(|i| Point::new(f64::from(i) / 2500.0, f64::from(i % 20))).collect();
            let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let path = Node::path(d.alloc_id(), PathData::single(SubPath::polyline(&points, true)), black);
            let art = Arc::new(Node::group(d.alloc_id(), vec![Arc::new(path), Arc::new(square)]));
            d.symbols.push(Symbol { name: "Large".into(), art, dynamic: false });
            let art = Node::new(id, NodeKind::SymbolInstance { symbol: "Large".into(), xf: Affine::IDENTITY });
            let kind = BrushKind::Scatter(Scatter { art, spacing: (20.0, 20.0), ..Default::default() });
            vectorcraft_brush::store(d, &[Brush { name: "Raised".into(), kind }]);
            for (line, width) in &drawn {
                d.node_mut(*line).unwrap().appearance = raised_stroke(*width).into();
            }
            Ok(())
        })
        .unwrap();
        let reply = s.execute("document.export", &json!({"format": "svg"})).unwrap();
        assert_eq!(told(&reply, TOO_LARGE), want, "strokes of {lines:?}");
    }
}

/// Objects can share an opacity mask. The art of a brush in it counts at the size that the brush stores when one of these
/// objects is in a group with an effect that reshapes its members, whatever comes first.
#[test]
fn an_export_checks_the_size_of_brush_art_in_a_mask_for_each_object_that_shares_it() {
    for (reshaped, want) in [([false, false], 0), ([false, true], 1), ([true, false], 1)] {
        let (mut s, _) = squares();
        let masked = [20.0, 50.0].map(|x| super::rect(&mut s, x, 20.0, 20.0, 20.0));
        let id = super::rect(&mut s, 0.0, 0.0, 500.0, 500.0);
        let line = s.execute("shape.line", &json!({"x1": 20, "y1": 30, "x2": 80, "y2": 30})).unwrap();
        let line = NodeId(line["id"].as_u64().unwrap());
        s.edit("Set Up", |d, _| {
            store_raised(d, id, |art| vectorcraft_brush::BrushKind::Art(vectorcraft_brush::ArtBrush { art, ..Default::default() }));
            let mut art = Arc::unwrap_or_clone(d.remove(line).unwrap());
            art.appearance = raised_stroke(0.04).into();
            let mask = OpacityMask::new(art, false);
            for (id, reshaped) in masked.into_iter().zip(reshaped) {
                let mut n = Arc::unwrap_or_clone(d.remove(id).unwrap()).with_mask(Some(Box::new(mask.clone())));
                if reshaped {
                    n = Node::group(d.alloc_id(), vec![Arc::new(n)]);
                    n.appearance.effects = vec![effects::new_effect("distort.transform", &json!({"scaleH": 110})).unwrap()];
                }
                let layer = &d.layers[0];
                let (layer, top) = (layer.id, layer.children().unwrap().len());
                d.insert(Some(layer), top, n).unwrap();
            }
            Ok(())
        })
        .unwrap();
        let reply = s.execute("document.export", &json!({"format": "svg"})).unwrap();
        assert_eq!(told(&reply, TOO_LARGE), want, "objects in a group with an effect: {reshaped:?}");
    }
}

/// A Transform effect of a stroke or of its object makes the line of 60 pt longer before the brush draws along it, and
/// the art counts at that length. In a group with such an effect, it counts at the size that the brush stores.
#[test]
fn an_export_checks_the_size_of_brush_art_along_the_path_that_effects_reshape() {
    for (place, side, width, want) in [
        ("nothing", 20.0, 1.0, 0),
        ("the stroke", 20.0, 1.0, 1),
        ("the object", 20.0, 1.0, 1),
        ("the group", 20.0, 1.0, 0),
        ("the group", 500.0, 0.04, 1),
    ] {
        let (mut s, _) = squares();
        let id = super::rect(&mut s, 0.0, 0.0, side, side);
        let line = s.execute("shape.line", &json!({"x1": 20, "y1": 30, "x2": 80, "y2": 30})).unwrap();
        let line = NodeId(line["id"].as_u64().unwrap());
        s.edit("Set Up", |d, _| {
            store_raised(d, id, |art| vectorcraft_brush::BrushKind::Art(vectorcraft_brush::ArtBrush { art, ..Default::default() }));
            let n = d.node_mut(line).unwrap();
            n.appearance = raised_stroke(width).into();
            let effect = |scale: i32| vec![effects::new_effect("distort.transform", &json!({"scaleH": scale})).unwrap()];
            match place {
                "the stroke" => n.appearance.items.iter_mut().for_each(|item| *item.effects_mut() = effect(300)),
                "the object" => n.appearance.effects = effect(300),
                "the group" => {
                    let mut group = Node::group(d.alloc_id(), vec![d.remove(line).unwrap()]);
                    group.appearance.effects = effect(110);
                    d.insert(Some(d.layers[0].id), 0, group).unwrap();
                }
                _ => {}
            }
            Ok(())
        })
        .unwrap();
        let reply = s.execute("document.export", &json!({"format": "svg"})).unwrap();
        assert_eq!(told(&reply, TOO_LARGE), want, "an effect of {place}, a brush of {side} pt at {width} pt");
    }
}

/// The stroke of an object in a symbol draws the art of its brush at the size that the instance gives it, with its weight
/// at the factor of the instance for stroke weights.
#[test]
fn an_export_checks_the_size_of_brush_art_in_a_symbol_as_its_instance_draws_it() {
    for (strokes, want) in [(1.0, 0), (25.0, 1)] {
        let (mut s, _) = squares();
        let id = super::rect(&mut s, 0.0, 0.0, 20.0, 20.0);
        let line = s.execute("shape.line", &json!({"x1": 0, "y1": 0, "x2": 2.4, "y2": 0})).unwrap();
        let line = NodeId(line["id"].as_u64().unwrap());
        s.edit("Set Up", |d, _| {
            store_raised(d, id, |art| vectorcraft_brush::BrushKind::Art(vectorcraft_brush::ArtBrush { art, ..Default::default() }));
            let mut art = d.remove(line).unwrap();
            Arc::make_mut(&mut art).appearance = raised_stroke(1.0).into();
            d.symbols.push(Symbol { name: "Line".into(), art, dynamic: false });
            let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Line".into(), xf: Affine::scale(25.0) });
            instance.extras_mut().art_stroke_scale = Some(strokes);
            d.insert(Some(d.layers[0].id), 0, instance).unwrap();
            Ok(())
        })
        .unwrap();
        let reply = s.execute("document.export", &json!({"format": "svg"})).unwrap();
        assert_eq!(told(&reply, TOO_LARGE), want, "strokes at {strokes}");
    }
}

/// A symbol that only an opacity mask or only a pattern tile shows counts when the file holds that art.
#[test]
fn an_export_checks_symbols_used_by_the_masks_and_tiles_it_holds() {
    for (resource, omitted) in [("mask", json!({"format": "svg", "profile": "tiny12"})), ("tile", json!({"format": "hpgl"}))] {
        for (params, want) in [(json!({"format": "svg"}), 1), (omitted, 0)] {
            let (mut s, [first, second, ..]) = squares();
            s.edit("Set Up", |d, _| {
                let mut art = d.remove(first).unwrap();
                Arc::make_mut(&mut art).appearance.effects = with_graphic();
                d.symbols.push(Symbol { name: "Raised Square".into(), art, dynamic: false });
                let xf = if resource == "mask" { Affine::translate((90.0, 0.0)) } else { Affine::IDENTITY };
                let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Raised Square".into(), xf });
                if resource == "mask" {
                    d.node_mut(second).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new(instance, true)));
                } else {
                    d.patterns.push(PatternDef::new("Tile", vec![Arc::new(instance)]));
                    d.node_mut(second).unwrap().appearance.set_fill(Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY });
                }
                Ok(())
            })
            .unwrap();
            let reply = s.execute("document.export", &params).unwrap();
            assert_eq!(told(&reply, OPAQUE_ONLY), want, "{resource} in {params}");
        }
    }
}

/// The groups inside symbols, opacity masks and pattern tiles reshape the faces of their own members.
#[test]
fn an_export_tells_when_a_group_inside_resource_art_reshapes_faces() {
    for resource in ["symbol", "mask", "tile"] {
        let (mut s, [first, second, ..]) = squares();
        if resource == "symbol" {
            s.execute("symbol.new", &json!({"name": "Raised Square", "ids": [first.0]})).unwrap();
        }
        for reshapes in [false, true] {
            s.edit("Set Up", |d, _| {
                // The layer also holds this id, with no 3D effect or group around it.
                let mut solid = d.node(second).unwrap().clone();
                solid.appearance.effects = image();
                let mut group = Node::group(d.alloc_id(), vec![Arc::new(solid)]);
                group.appearance.effects = reshapes.then(offset).into_iter().collect();
                match resource {
                    "symbol" => d.symbols.iter_mut().find(|sym| sym.name == "Raised Square").unwrap().art = Arc::new(group),
                    "mask" => d.node_mut(first).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new(group, true))),
                    _ => {
                        d.patterns.clear();
                        d.patterns.push(PatternDef::new("Tile", vec![Arc::new(group)]));
                        d.node_mut(first).unwrap().appearance.set_fill(Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY });
                    }
                }
                Ok(())
            })
            .unwrap();
            let reply = s.execute("document.export", &json!({"format": "svg"})).unwrap();
            assert_eq!(reasons(&reply), [0, usize::from(reshapes)], "{resource}, Offset Path: {reshapes}");
        }
    }
}

/// The art of a scatter, art or pattern brush counts for each file that shows a stroke with the brush, like the art of a
/// symbol: the brush can be the only thing with a 3D effect, and the art of an art brush can be a group that reshapes the
/// faces of an object in it. A stroke that is hidden or that uses no brush gives no reason. Neither does a stroke in the
/// art of a brush, which draws without a brush of its own, nor a start tile, which a closed path does not draw, nor a
/// scatter brush on a path that is too short for its first copy, unless an effect makes the path longer. A hidden
/// object counts for a file with an editing copy and for a version 7 `.ai` file, which holds it in a hidden layer. An
/// object off the artboard counts only for a file with an editing copy, which a PDF with such an object has by default.
/// The objects in the art of a brush can all have the same id, as they have here.
#[test]
fn an_export_tells_of_the_shaded_faces_in_the_art_of_the_brushes_it_draws_with() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, PatternBrush, Scatter};

    let square = |look: Vec<Effect>| {
        let mut n = Node::path(NodeId(0), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 20.0, 20.0)), Appearance::default());
        n.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).into();
        n.appearance.effects = look;
        n
    };
    let group_around = |look: Vec<Effect>| {
        let mut group = Node::group(NodeId(0), vec![Arc::new(square(look))]);
        group.appearance.effects = vec![offset()];
        group
    };
    let brushed = |name: &str| {
        let line = craft_geom::shapes::line((0.0, 0.0).into(), (20.0, 0.0).into());
        let mut n = Node::path(NodeId(0), line, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
        n.appearance.stroke_mut().unwrap().brush = Some(name.into());
        n
    };
    let scatter = |art: Node| BrushKind::Scatter(Scatter { art, ..Default::default() });
    // The first copy needs a path of 100 pt. The path is 80 pt long, and 160 pt with the offset.
    let sparse = || BrushKind::Scatter(Scatter { art: square(with_graphic()), spacing: (1000.0, 1000.0), ..Default::default() });
    let wider = || effects::new_effect("path.offsetPath", &json!({"offset": 10})).unwrap();
    let art_brush = |art: Node| BrushKind::Art(ArtBrush { art, ..Default::default() });
    let pattern = |side: Node, start: Option<Node>| BrushKind::Pattern(PatternBrush { side, start, ..Default::default() });
    let mut wrong = vec![];
    for (case, kind, place, [shown, all]) in [
        ("a scatter brush that images show", scatter(square(image())), "over", [[0, 0], [0, 0]]),
        ("a scatter brush", scatter(square(with_graphic())), "over", [[1, 0], [1, 0]]),
        ("a scatter brush with an offset", scatter(square(reshaped())), "over", [[0, 1], [0, 1]]),
        ("a scatter brush on a path too short for a copy", sparse(), "over", [[0, 0], [0, 0]]),
        ("a scatter brush on a path that its object makes longer", sparse(), "wider", [[1, 0], [1, 0]]),
        ("a scatter brush on a path that its group makes longer", sparse(), "in a wider group", [[1, 0], [1, 0]]),
        ("an art brush", art_brush(square(with_graphic())), "over", [[1, 0], [1, 0]]),
        ("an art brush with a group that reshapes", art_brush(group_around(image())), "over", [[0, 1], [0, 1]]),
        ("an art brush that holds a stroke with another brush", art_brush(brushed("Inner")), "over", [[0, 0], [0, 0]]),
        ("a pattern brush", pattern(square(with_graphic()), None), "over", [[1, 0], [1, 0]]),
        ("a start tile on a closed path", pattern(square(vec![]), Some(square(with_graphic()))), "over", [[0, 0], [0, 0]]),
        ("a hidden stroke", scatter(square(with_graphic())), "hidden stroke", [[0, 0], [0, 0]]),
        ("no brush on the stroke", scatter(square(with_graphic())), "no brush", [[0, 0], [0, 0]]),
        ("a hidden object", scatter(square(with_graphic())), "hidden", [[0, 0], [1, 0]]),
        ("an object off the artboard", scatter(square(with_graphic())), "off", [[0, 0], [1, 0]]),
    ] {
        let (mut s, [first, second, third]) = squares();
        s.edit("Set Up", |d, _| {
            d.remove(second).unwrap();
            d.remove(third).unwrap();
            let inner = Brush { name: "Inner".into(), kind: scatter(square(with_graphic())) };
            vectorcraft_brush::store(d, &[Brush { name: "Raised".into(), kind }, inner]);
            let n = d.node_mut(first).unwrap();
            n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
            let stroke = n.appearance.stroke_mut().unwrap();
            stroke.brush = (place != "no brush").then(|| "Raised".into());
            stroke.visible = place != "hidden stroke";
            n.visible = place != "hidden";
            if place == "off" {
                n.transform(Affine::translate((400.0, 0.0)), false);
            }
            if place == "wider" {
                n.appearance.effects = vec![wider()];
            }
            if place == "in a wider group" {
                let n = d.remove(first).unwrap();
                let mut group = Node::group(d.alloc_id(), vec![n]);
                group.appearance.effects = vec![wider()];
                d.insert(d.default_layer(), 0, group).unwrap();
            }
            Ok(())
        })
        .unwrap();
        let off = place == "off";
        for (params, want) in [
            (json!({"format": "svg", "artboard": 0}), shown),
            (json!({"format": "png", "artboard": 0}), shown),
            (json!({"format": "pdf", "artboard": 0}), if off { all } else { shown }),
            (json!({"format": "ai"}), all),
            (json!({"format": "ai", "aiVersion": "7"}), if off { shown } else { all }),
        ] {
            let reply = s.execute("document.export", &params).unwrap();
            let got = reasons(&reply);
            if got != want {
                wrong.push(format!("{case}, {params}: {got:?}, not {want:?}"));
            }
            if params["format"] == "svg" && place == "over" {
                let bytes = vectorcraft_format::base64_decode(reply["dataBase64"].as_str().unwrap()).unwrap();
                let images = std::str::from_utf8(&bytes).unwrap().contains("<image");
                if images != case.ends_with("that images show") {
                    wrong.push(format!("{case}: images in the SVG: {images}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// An Offset Path on a group or layer reshapes the 3D faces in the art of a plain symbol instance.
#[test]
fn an_export_tells_when_an_offset_around_a_symbol_instance_reshapes_faces() {
    for container in ["group", "layer"] {
        let (mut s, [first, ..]) = squares();
        s.edit("Set Up", |d, _| {
            d.node_mut(first).unwrap().appearance.effects = image();
            Ok(())
        })
        .unwrap();
        let instance = s.execute("symbol.new", &json!({"name": "Raised Square", "ids": [first.0]})).unwrap();
        let instance = NodeId(instance["id"].as_u64().unwrap());
        let parent = s
            .edit("Set Up", |d, _| {
                let layer = d.layers[0].id;
                if container == "layer" {
                    return Ok(layer);
                }
                let art = d.remove(instance).unwrap();
                let id = d.alloc_id();
                d.insert(Some(layer), 0, Node::group(id, vec![art])).unwrap();
                Ok(id)
            })
            .unwrap();
        for reshapes in [false, true] {
            s.edit("Set Up", |d, _| {
                d.node_mut(parent).unwrap().appearance.effects = reshapes.then(offset).into_iter().collect();
                Ok(())
            })
            .unwrap();
            let reply = s.execute("document.export", &json!({"format": "svg"})).unwrap();
            assert_eq!(reasons(&reply), [0, usize::from(reshapes)], "{container}, Offset Path: {reshapes}");
            let bytes = vectorcraft_format::base64_decode(reply["dataBase64"].as_str().unwrap()).unwrap();
            let svg = std::str::from_utf8(&bytes).unwrap();
            assert_eq!(svg.contains("<image"), !reshapes, "{container}, Offset Path: {reshapes}");
        }
    }
}

/// An instance can give the only fill to a path with Revolve in the art of its symbol. An Offset Path around the instance
/// then reshapes the faces of the path. Without that fill the path draws no faces.
#[test]
fn an_export_tells_when_an_offset_reshapes_the_faces_of_a_fill_that_an_instance_gives() {
    for (fill, want) in [(None, 0), (Some(Paint::solid(Color::BLACK)), 1)] {
        let (mut s, [first, ..]) = squares();
        s.edit("Set Up", |d, _| {
            let mut art = d.remove(first).unwrap();
            let n = Arc::make_mut(&mut art);
            n.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
            let params = json!({"render": {"mode": "rendered", "quality": "low"}});
            n.appearance.effects = vec![effects::new_effect(effects::REVOLVE, &params).unwrap()];
            d.symbols.push(Symbol { name: "Turned Square".into(), art, dynamic: true });
            let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Turned Square".into(), xf: Affine::IDENTITY });
            instance.extras_mut().symbol_overrides.push(SymbolOverride { fill: fill.clone(), ..Default::default() });
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(instance)]);
            group.appearance.effects = vec![offset()];
            d.insert(Some(d.layers[0].id), 0, group).unwrap();
            Ok(())
        })
        .unwrap();
        let reply = s.execute("document.export", &json!({"format": "svg"})).unwrap();
        assert_eq!(reasons(&reply), [0, want], "{fill:?}");
    }
}

/// A 3D object off the artboard gives no reason when it is in a group, a clip group or a layer with an object on the
/// artboard. An effect of the group that is turned off, and a fill without a paint, change nothing.
#[test]
fn an_export_does_not_tell_of_shaded_faces_off_the_artboard_in_a_group() {
    for around in ["a group", "a clip group", "a layer"] {
        for look in ["no look", "an effect that is turned off", "a fill without a paint"] {
            let (mut s, [first, second, third]) = squares();
            let outline = super::rect(&mut s, 0.0, 0.0, 500.0, 100.0);
            s.edit("Set Up", |d, _| {
                d.node_mut(third).unwrap().appearance.effects = with_graphic();
                d.remove(second).unwrap();
                let mut members: Vec<Arc<Node>> = [first, third].iter().map(|id| d.remove(*id).unwrap()).collect();
                let mut outline = Arc::unwrap_or_clone(d.remove(outline).unwrap());
                let id = d.alloc_id();
                let mut group = if around == "a layer" { Node::layer(id, "Squares", LayerColor::Preset(1)) } else { Node::group(id, vec![]) };
                if around == "a clip group" {
                    outline.appearance = Appearance::default().into();
                    outline.set_clipping_path(true);
                    members.insert(0, Arc::new(outline));
                }
                *group.children_mut().unwrap() = members;
                group.set_clips(around == "a clip group");
                match look {
                    "an effect that is turned off" => group.appearance.effects = vec![Effect { visible: false, ..offset() }],
                    "a fill without a paint" => group.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into(),
                    _ => {}
                }
                d.insert(Some(d.layers[0].id), 0, group).unwrap();
                Ok(())
            })
            .unwrap();
            for (params, want) in [
                (json!({"format": "svg", "artboard": 0}), [0, 0]),
                (json!({"format": "png", "artboard": 0}), [0, 0]),
                (json!({"format": "ai"}), [1, 0]),
            ] {
                assert_eq!(reasons(&s.execute("document.export", &params).unwrap()), want, "{around}, {look}, {params}");
            }
        }
    }
}

/// A 3D object in a group, a clip group or a layer with an effect gives a reason where the effect draws it, which a
/// Transform effect scales and moves with all the other members. A Warp effect bends the members together, so a 3D object
/// counts for it wherever the object is. A file with an editing copy holds them all.
#[test]
fn an_export_tells_of_the_shaded_faces_in_a_group_where_its_effect_draws_them() {
    let effect = |id: &str, params: Value| effects::new_effect(id, &params).unwrap();
    // The reference point 3 is in the middle of the left side.
    let scale = |percent: f64| effect("distort.transform", json!({"scaleH": percent, "scaleV": percent, "reference": 3}));
    // The effect, which square is the 3D object, and the reasons of a file with the artboard and of one with all art.
    let cases = [
        ("a small move", effect("distort.transform", json!({"moveH": 5})), 2, with_graphic(), [0, 0], [1, 0]),
        ("a move onto the artboard", effect("distort.transform", json!({"moveH": -300})), 2, with_graphic(), [1, 0], [1, 0]),
        ("a scale onto the artboard", scale(25.0), 2, with_graphic(), [1, 0], [1, 0]),
        ("a scale off the artboard", scale(300.0), 1, with_graphic(), [0, 0], [1, 0]),
        ("a shadow", effect("stylize.dropShadow", json!({"x": 5, "y": 5, "blur": 2})), 2, with_graphic(), [0, 0], [1, 0]),
        ("an offset off the artboard", offset(), 2, image(), [0, 0], [0, 1]),
        ("an offset on the artboard", offset(), 1, image(), [0, 1], [0, 1]),
        ("a warp", effect("warp.arc", json!({"bend": 10})), 2, with_graphic(), [1, 0], [1, 0]),
    ];
    for around in ["a group", "a clip group", "a layer", "a group in a group"] {
        for (case, look, raised, solid, shown, all) in &cases {
            let (mut s, ids) = squares();
            let outline = super::rect(&mut s, 0.0, 0.0, 500.0, 100.0);
            s.edit("Set Up", |d, _| {
                d.node_mut(ids[*raised]).unwrap().appearance.effects = solid.clone();
                let mut members: Vec<Arc<Node>> = ids.iter().map(|id| d.remove(*id).unwrap()).collect();
                let mut outline = Arc::unwrap_or_clone(d.remove(outline).unwrap());
                if around == "a clip group" {
                    outline.appearance = Appearance::default().into();
                    outline.set_clipping_path(true);
                    members.insert(0, Arc::new(outline));
                }
                if around == "a group in a group" {
                    members = vec![Arc::new(Node::group(d.alloc_id(), members))];
                }
                let id = d.alloc_id();
                let mut group = if around == "a layer" { Node::layer(id, "Squares", LayerColor::Preset(1)) } else { Node::group(id, vec![]) };
                *group.children_mut().unwrap() = members;
                group.set_clips(around == "a clip group");
                group.appearance.effects = vec![look.clone()];
                d.insert(Some(d.layers[0].id), 0, group).unwrap();
                Ok(())
            })
            .unwrap();
            for (params, want) in
                [(json!({"format": "svg", "artboard": 0}), shown), (json!({"format": "png", "artboard": 0}), shown), (json!({"format": "ai"}), all)]
            {
                assert_eq!(reasons(&s.execute("document.export", &params).unwrap()), *want, "{around}, {case}, {params}");
            }
        }
    }
}

/// A version 7 `.ai` file holds the objects of a layer with a Transform effect that are on the artboard after the move, and
/// all members of a group that is on it. Only the 3D objects that it holds give a reason.
#[test]
fn a_version_7_file_tells_of_the_shaded_faces_that_the_effect_of_a_layer_draws_on_the_artboard() {
    for (around, across, want) in [("a layer", 5.0, [0, 0]), ("a layer", -300.0, [1, 0]), ("a group", 5.0, [1, 0])] {
        let (mut s, ids) = squares();
        s.edit("Set Up", |d, _| {
            d.node_mut(ids[2]).unwrap().appearance.effects = with_graphic();
            let members: Vec<Arc<Node>> = ids.iter().map(|id| d.remove(*id).unwrap()).collect();
            let id = d.alloc_id();
            let mut parent = if around == "a layer" { Node::layer(id, "Squares", LayerColor::Preset(1)) } else { Node::group(id, vec![]) };
            *parent.children_mut().unwrap() = members;
            parent.appearance.effects = vec![effects::new_effect("distort.transform", &json!({"moveH": across})).unwrap()];
            d.insert(Some(d.layers[0].id), 0, parent).unwrap();
            Ok(())
        })
        .unwrap();
        let reply = s.execute("document.export", &json!({"format": "ai", "aiVersion": "7"})).unwrap();
        assert_eq!(reasons(&reply), want, "{around}, moved by {across}");
    }
}

/// A clipping path that hides a 3D object in a group with an effect hides its reason too, also where a Transform effect
/// moves both, and where the shadow of the hidden object would fall inside the clipping path.
#[test]
fn an_export_does_not_tell_of_shaded_faces_that_a_clip_group_with_an_effect_hides() {
    for (side, want) in [(60.0, [0, 0]), (180.0, [1, 0])] {
        for look in [
            effects::new_effect("distort.transform", &json!({"moveH": 30})).unwrap(),
            effects::new_effect("stylize.dropShadow", &json!({"x": 5, "y": 5, "blur": 2})).unwrap(),
            effects::new_effect("stylize.dropShadow", &json!({"x": -60, "y": 5, "blur": 2})).unwrap(),
        ] {
            let (mut s, [first, second, _]) = squares();
            let outline = super::rect(&mut s, 0.0, 0.0, side, 100.0);
            s.edit("Set Up", |d, _| {
                d.node_mut(second).unwrap().appearance.effects = with_graphic();
                let mut outline = Arc::unwrap_or_clone(d.remove(outline).unwrap());
                outline.appearance = Appearance::default().into();
                outline.set_clipping_path(true);
                let members = vec![Arc::new(outline), d.remove(first).unwrap(), d.remove(second).unwrap()];
                let mut group = Node::group(d.alloc_id(), members);
                group.set_clips(true);
                group.appearance.effects = vec![look.clone()];
                d.insert(Some(d.layers[0].id), 0, group).unwrap();
                Ok(())
            })
            .unwrap();
            let reply = s.execute("document.export", &json!({"format": "svg", "artboard": 0})).unwrap();
            assert_eq!(reasons(&reply), want, "a clipping path {side} pt wide, {} {}", look.id, look.params);
        }
    }
}

/// The 3D objects in a placed document give a reason as those in a group do. A placed document whose file is gone shows
/// its saved preview, which has no 3D objects.
#[test]
fn an_export_tells_of_the_shaded_faces_in_a_placed_document() {
    use crate::tests_links::{Folder, open, save};

    for (case, look, want) in [
        ("an image", image(), [0, 0]),
        ("a graphic", with_graphic(), [1, 0]),
        ("an offset", reshaped(), [0, 1]),
        ("beside the artboard", with_graphic(), [0, 0]),
        ("in a file that is gone", with_graphic(), [0, 0]),
    ] {
        let dir = Folder::new("shaded-faces-placed");
        let file = dir.file("solid.vectorcraft");
        let (mut source, [first, _, _]) = squares();
        source
            .edit("Set Up", |d, _| {
                d.node_mut(first).unwrap().appearance.effects = look;
                Ok(())
            })
            .unwrap();
        source.execute("file.saveCopy", &json!({"path": file})).unwrap();
        let (mut s, _) = squares();
        let x = if case == "beside the artboard" { 600 } else { 100 };
        s.execute("file.place", &json!({"path": file, "at": [x, 50]})).unwrap();
        if case == "in a file that is gone" {
            let parent = dir.file("parent.vectorcraft");
            save(&mut s, &parent);
            std::fs::remove_file(&file).unwrap();
            open(&mut s, &parent);
        }
        for (command, params) in [
            ("document.export", json!({"format": "svg", "artboard": 0})),
            ("document.export", json!({"format": "png", "artboard": 0})),
            ("document.export", json!({"format": "eps", "useArtboards": true})),
            ("document.exportPdf", json!({"compatibility": "1.7", "preserveEditing": false})),
            ("document.exportForWeb", json!({"format": "png24"})),
            ("file.print", json!({"format": "pdf"})),
        ] {
            assert_eq!(reasons(&s.execute(command, &params).unwrap()), want, "{case}, {command} {params}");
        }
    }
}

/// A picture draws the files placed in a placed document past the number of them that a vector file holds, so it tells of
/// a 3D object in one of those too.
#[test]
fn a_picture_tells_of_the_shaded_faces_in_a_nested_file_that_a_vector_file_leaves_out() {
    use super::placed_document::{hold_placed, leaf_file, whole_file};
    use vectorcraft_doc::placed_document::MAX_PLACED_READS;

    let leaf = leaf_file(&crate::tests_links::Folder::new("shaded-faces-many-placed"));
    let mut solid = Session::new();
    solid.execute("file.new", &json!({"width": 20, "height": 20})).unwrap();
    let id = super::rect(&mut solid, 5.0, 5.0, 10.0, 10.0);
    solid.execute("threeD.addGraphic", &json!({"name": "Mark", "ids": [id.0]})).unwrap();
    solid
        .edit("Set Up", |d, _| {
            d.node_mut(id).unwrap().appearance.effects = with_graphic();
            Ok(())
        })
        .unwrap();
    let solid = whole_file(&solid.doc().unwrap().doc);
    for (others, in_vector_file) in [(MAX_PLACED_READS - 1, [1, 0]), (MAX_PLACED_READS, [0, 0])] {
        let mut outer = Document::new(20.0, 20.0);
        // The files of the objects in front are read first.
        hold_placed(&mut outer, "solid".into(), &solid);
        for i in 0..others {
            hold_placed(&mut outer, format!("leaf-{i}"), &leaf);
        }
        let outer = whole_file(&outer);
        let (mut s, _) = squares();
        s.edit("Set Up", |d, _| {
            hold_placed(d, "outer".into(), &outer);
            Ok(())
        })
        .unwrap();
        for (command, params, want) in [
            ("document.export", json!({"format": "svg", "artboard": 0}), in_vector_file),
            ("file.print", json!({"format": "pdf"}), in_vector_file),
            ("document.export", json!({"format": "png", "artboard": 0}), [1, 0]),
            ("document.exportForWeb", json!({"format": "png24"}), [1, 0]),
            ("file.print", json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true}}}), [1, 0]),
        ] {
            assert_eq!(reasons(&s.execute(command, &params).unwrap()), want, "behind {others} other files, {command} {params}");
        }
    }
}

/// A vector file writes the brush of a stroke at weight 0 as at weight 1, so the 3D object in the art of the brush gives a
/// reason. A picture draws no such stroke, and neither does a page printed as a bitmap. A plot and a drawing that writes
/// strokes as lines hold no brush art at any weight.
#[test]
fn an_export_tells_of_the_shaded_faces_of_a_brush_where_it_draws_the_stroke() {
    for (width, in_picture) in [(1.0, [1, 0]), (0.0, [0, 0])] {
        let (mut s, [first, second, _]) = squares();
        s.edit("Set Up", |d, _| {
            let mut art = Arc::unwrap_or_clone(d.remove(first).unwrap());
            art.appearance.effects = with_graphic();
            let art = vectorcraft_brush::ArtBrush { art, ..Default::default() };
            vectorcraft_brush::store(d, &[vectorcraft_brush::Brush { name: "Solid".into(), kind: vectorcraft_brush::BrushKind::Art(art) }]);
            let n = d.node_mut(second).unwrap();
            n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), width).into();
            n.appearance.stroke_mut().unwrap().brush = Some("Solid".into());
            Ok(())
        })
        .unwrap();
        for (command, params, want) in [
            ("document.export", json!({"format": "svg", "artboard": 0}), [1, 0]),
            ("document.export", json!({"format": "dxf", "useArtboards": true}), [1, 0]),
            ("document.export", json!({"format": "dxf", "useArtboards": true, "preserve": "editability"}), [0, 0]),
            ("document.export", json!({"format": "hpgl"}), [0, 0]),
            ("document.export", json!({"format": "png", "artboard": 0}), in_picture),
            ("file.print", json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true}}}), in_picture),
        ] {
            assert_eq!(reasons(&s.execute(command, &params).unwrap()), want, "{command} {params}, weight {width}");
        }
    }
}

/// A version 7 `.ai` file can leave out the hidden objects that are not on a hidden layer. A hidden 3D object in a symbol
/// on a visible layer then gives no reason, also when the file has a hidden layer.
#[test]
fn a_version_7_file_does_not_tell_of_the_hidden_3d_object_that_it_leaves_out_of_a_symbol() {
    let (mut s, [first, second, third]) = squares();
    s.edit("Set Up", |d, _| {
        let mut raised = d.remove(first).unwrap();
        let n = Arc::make_mut(&mut raised);
        n.visible = false;
        n.appearance.effects = with_graphic();
        let art = Arc::new(Node::group(d.alloc_id(), vec![raised, d.remove(second).unwrap()]));
        d.symbols.push(Symbol { name: "Two Squares".into(), art, dynamic: false });
        let instance = NodeKind::SymbolInstance { symbol: "Two Squares".into(), xf: Affine::IDENTITY };
        let instance = Node::new(d.alloc_id(), instance);
        d.insert(Some(d.layers[0].id), 0, instance).unwrap();
        let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
        notes.visible = false;
        notes.children_mut().unwrap().push(d.remove(third).unwrap());
        d.layers.push(Arc::new(notes));
        Ok(())
    })
    .unwrap();
    for (hidden, want) in [("layer", [1, 0]), ("omit", [0, 0])] {
        let params = json!({"format": "ai", "aiVersion": "7", "hiddenObjects": hidden});
        assert_eq!(reasons(&s.execute("document.export", &params).unwrap()), want, "{params}");
    }
}

/// A PDF without the layers that do not print has such a layer of a symbol or an opacity mask only in the image of an
/// object with a raster effect that shows it. The 3D object on the layer gives no reason for a raster effect elsewhere.
#[test]
fn a_pdf_tells_of_the_shaded_faces_on_an_unprinted_layer_only_where_an_image_shows_it() {
    let blurred = |mut n: Node| {
        n.appearance.effects = vec![effects::new_effect("blur.radial", &json!({"amount": 4, "quality": "draft"})).unwrap()];
        n
    };
    let noted = |id| Node::new(id, NodeKind::SymbolInstance { symbol: "Noted Square".into(), xf: Affine::IDENTITY });
    for (case, want) in [
        ("a symbol beside a blurred object", 0),
        ("a symbol with a blurred object in it", 0),
        ("a symbol that an unused symbol blurs", 0),
        ("a symbol that the art of a shown symbol blurs", 1),
        ("a mask", 0),
        ("a mask beside a blurred object", 0),
        ("a mask of a blurred object", 0),
        ("a mask in a blurred group", 1),
    ] {
        let (mut s, [first, second, _]) = squares();
        s.edit("Set Up", |d, _| {
            let mut plain = Arc::unwrap_or_clone(d.remove(first).unwrap());
            let mut raised = Node { id: d.alloc_id(), ..plain.clone() };
            raised.appearance.effects = with_graphic();
            let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
            if let NodeKind::Layer { printable, children, .. } = &mut notes.kind {
                *printable = false;
                children.push(Arc::new(raised));
            }
            if case == "a symbol with a blurred object in it" {
                plain = blurred(plain);
            }
            let art = Node::group(d.alloc_id(), vec![Arc::new(plain), Arc::new(notes)]);
            let n = d.node_mut(second).unwrap();
            if case.ends_with("a blurred object") {
                *n = blurred(n.clone());
            }
            let layer = d.layers[0].id;
            if case.starts_with("a mask") {
                let masked = if case == "a mask beside a blurred object" {
                    let other = Node { id: d.alloc_id(), ..d.node(second).unwrap().clone() };
                    let id = other.id;
                    d.insert(Some(layer), 0, other).unwrap();
                    d.node_mut(id).unwrap().appearance.effects.clear();
                    id
                } else {
                    second
                };
                d.node_mut(masked).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
                if case == "a mask in a blurred group" {
                    let member = d.remove(masked).unwrap();
                    let group = blurred(Node::group(d.alloc_id(), vec![member]));
                    d.insert(Some(layer), 0, group).unwrap();
                }
                return Ok(());
            }
            d.symbols.push(Symbol { name: "Noted Square".into(), art: Arc::new(art), dynamic: false });
            let mut shown = noted(d.alloc_id());
            if case.ends_with("symbol blurs") {
                let art = Arc::new(blurred(noted(d.alloc_id())));
                d.symbols.push(Symbol { name: "Outer".into(), art, dynamic: false });
                if case == "a symbol that the art of a shown symbol blurs" {
                    shown.kind = NodeKind::SymbolInstance { symbol: "Outer".into(), xf: Affine::IDENTITY };
                }
            }
            d.insert(Some(layer), 0, shown).unwrap();
            Ok(())
        })
        .unwrap();
        for (non_printing, want) in [(false, want), (true, 1)] {
            let params = json!({"compatibility": "1.7", "preserveEditing": false, "includeNonPrinting": non_printing});
            let reply = s.execute("document.exportPdf", &params).unwrap();
            assert_eq!(reasons(&reply), [want, 0], "{case}, non-printing layers: {non_printing}");
        }
    }
}

/// A pattern tile of one of two fills, a symbol with two instances and the brush of a stroke have a layer that does not
/// print. The 3D object on the layer counts only when what shows it has the raster effect.
#[test]
fn a_pdf_tells_of_an_unprinted_layer_only_for_the_blurred_art_that_shows_it() {
    for resource in ["tile", "symbol", "brush"] {
        for blurs_shown in [false, true] {
            let (mut s, [first, second, _]) = squares();
            s.edit("Set Up", |d, _| {
                let blur = vec![effects::new_effect("blur.radial", &json!({"amount": 4, "quality": "draft"})).unwrap()];
                let plain = d.remove(first).unwrap();
                let mut raised = Node { id: d.alloc_id(), ..Node::clone(&plain) };
                raised.appearance.effects = with_graphic();
                let mut notes = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
                if let NodeKind::Layer { printable, children, .. } = &mut notes.kind {
                    *printable = false;
                    children.push(Arc::new(raised));
                }
                let art = Arc::new(Node::group(d.alloc_id(), vec![plain, Arc::new(notes)]));
                if resource == "tile" {
                    d.patterns.push(PatternDef::new("Tile", vec![art]));
                    let tile = Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY };
                    let mut fills = [tile, Paint::solid(Color::BLACK)].map(FillLayer::new);
                    fills[usize::from(!blurs_shown)].effects = blur;
                    d.node_mut(second).unwrap().appearance.items = fills.map(AppearanceItem::Fill).into();
                    return Ok(());
                }
                if resource == "brush" {
                    let art = vectorcraft_brush::ArtBrush { art: Node::clone(&art), ..Default::default() };
                    vectorcraft_brush::store(d, &[vectorcraft_brush::Brush { name: "Noted".into(), kind: vectorcraft_brush::BrushKind::Art(art) }]);
                    let n = d.node_mut(second).unwrap();
                    n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
                    n.appearance.stroke_mut().unwrap().brush = Some("Noted".into());
                    if blurs_shown {
                        n.appearance.effects = blur;
                    }
                    return Ok(());
                }
                d.symbols.push(Symbol { name: "Noted Square".into(), art, dynamic: true });
                for hides_raised in [false, true] {
                    let kind = NodeKind::SymbolInstance { symbol: "Noted Square".into(), xf: Affine::IDENTITY };
                    let mut instance = Node::new(d.alloc_id(), kind);
                    if hides_raised {
                        let hidden = SymbolOverride { path: vec![1, 0], opacity: Some(0.0), ..Default::default() };
                        instance.extras_mut().symbol_overrides.push(hidden);
                    }
                    if hides_raised != blurs_shown {
                        instance.appearance.effects = blur.clone();
                    }
                    d.insert(Some(d.layers[0].id), 0, instance).unwrap();
                }
                Ok(())
            })
            .unwrap();
            for (non_printing, want) in [(false, usize::from(blurs_shown)), (true, 1)] {
                let params = json!({"compatibility": "1.7", "preserveEditing": false, "includeNonPrinting": non_printing});
                let reply = s.execute("document.exportPdf", &params).unwrap();
                assert_eq!(reasons(&reply), [want, 0], "{resource}, blurs what shows the layer: {blurs_shown}, {non_printing}");
            }
        }
    }
}

/// An instance names the objects that it changes by their places in the art of its symbol, hidden objects included. Only
/// the change of the 3D object takes its reason away. Nothing is off the artboard, so the PDF has no editing copy, which
/// would hold that object too.
#[test]
fn an_export_finds_the_object_that_an_instance_changes_above_a_hidden_one() {
    for (changed, want) in [(0, 1), (1, 0)] {
        let (mut s, [first, second, third]) = squares();
        s.edit("Set Up", |d, _| {
            d.remove(third).unwrap();
            let mut hidden = d.remove(first).unwrap();
            Arc::make_mut(&mut hidden).visible = false;
            let mut raised = d.remove(second).unwrap();
            Arc::make_mut(&mut raised).appearance.effects = with_graphic();
            let art = Arc::new(Node::group(d.alloc_id(), vec![hidden, raised]));
            d.symbols.push(Symbol { name: "Two Squares".into(), art, dynamic: true });
            let kind = NodeKind::SymbolInstance { symbol: "Two Squares".into(), xf: Affine::IDENTITY };
            let mut instance = Node::new(d.alloc_id(), kind);
            let clear = SymbolOverride { path: vec![changed], opacity: Some(0.0), ..Default::default() };
            instance.extras_mut().symbol_overrides.push(clear);
            d.insert(Some(d.layers[0].id), 0, instance).unwrap();
            Ok(())
        })
        .unwrap();
        for params in [json!({"format": "svg"}), json!({"format": "png", "artboard": 0}), json!({"format": "pdf", "artboard": 0})] {
            assert_eq!(reasons(&s.execute("document.export", &params).unwrap()), [want, 0], "object {changed}, {params}");
        }
    }
}

/// A 3D object on a template layer counts only for a file that keeps the layer: one with an editing copy and one of
/// version 7.
#[test]
fn an_export_tells_of_the_shaded_faces_on_the_template_layers_it_keeps() {
    let (mut s, [first, ..]) = squares();
    let template = s.doc().unwrap().doc.layers[0].id.0;
    s.edit("Set Up", |d, _| {
        d.node_mut(first).unwrap().appearance.effects = with_graphic();
        Ok(())
    })
    .unwrap();
    s.execute("layer.new", &json!({})).unwrap();
    super::rect(&mut s, 50.0, 20.0, 20.0, 20.0);
    s.execute("layer.setProps", &json!({"id": template, "template": true})).unwrap();
    for (params, want) in [
        (json!({"format": "svg"}), [0, 0]),
        (json!({"format": "ai", "editingData": false}), [0, 0]),
        (json!({"format": "ai"}), [1, 0]),
        (json!({"format": "ai", "aiVersion": "7"}), [1, 0]),
        (json!({"format": "eps"}), [0, 0]),
        (json!({"format": "eps", "editableEps": true}), [1, 0]),
    ] {
        assert_eq!(reasons(&s.execute("document.export", &params).unwrap()), want, "{params}");
    }
}

/// A 3D object on a layer in the art of a symbol or of a pattern tile counts for the files that show the layer. Only an
/// editing copy has a template layer. A PDF has a layer that does not print when its options keep such layers or an
/// image of a raster effect shows it.
#[test]
fn an_export_tells_of_the_shaded_faces_on_the_layers_in_symbols_and_tiles_that_it_shows() {
    let pdf = |non_printing: bool| json!({"compatibility": "1.7", "preserveEditing": false, "includeNonPrinting": non_printing});
    // The last column has the counts for a layer that prints, a template layer and a layer that does not print.
    let exports = [
        ("document.export", json!({"format": "svg"}), [1, 0, 1]),
        ("document.export", json!({"format": "png", "artboard": 0}), [1, 0, 1]),
        ("document.export", json!({"format": "ai"}), [1, 1, 1]),
        ("document.exportForWeb", json!({"format": "png24"}), [1, 0, 1]),
        ("file.print", json!({"format": "pdf"}), [1, 0, 1]),
        ("document.exportPdf", pdf(true), [1, 0, 1]),
        ("document.exportPdf", pdf(false), [1, 0, 0]),
    ];
    for resource in ["symbol", "tile"] {
        for (i, (is_template, prints)) in [(false, true), (true, true), (false, false)].into_iter().enumerate() {
            let (mut s, [first, second, _]) = squares();
            let shows_it = s.edit("Set Up", |d, _| {
                let plain = d.remove(first).unwrap();
                let mut raised = Node::clone(&plain);
                raised.id = d.alloc_id();
                raised.appearance.effects = with_graphic();
                let mut layer = Node::layer(d.alloc_id(), "Notes", LayerColor::Preset(1));
                if let NodeKind::Layer { template, printable, children, .. } = &mut layer.kind {
                    (*template, *printable) = (is_template, prints);
                    children.push(Arc::new(raised));
                }
                let art = Arc::new(Node::group(d.alloc_id(), vec![plain, Arc::new(layer)]));
                if resource == "tile" {
                    d.patterns.push(PatternDef::new("Tile", vec![art]));
                    d.node_mut(second).unwrap().appearance.set_fill(Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY });
                    return Ok(second);
                }
                d.symbols.push(Symbol { name: "Noted Square".into(), art, dynamic: false });
                let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Noted Square".into(), xf: Affine::IDENTITY });
                Ok(d.insert(Some(d.layers[0].id), 0, instance).unwrap())
            });
            let case = format!("{resource}, template: {is_template}, prints: {prints}");
            for (command, params, want) in &exports {
                assert_eq!(reasons(&s.execute(command, params).unwrap()), [want[i], 0], "{case}, {command} {params}");
            }
            let blur = json!({"ids": [shows_it.unwrap().0], "item": null, "effect": "blur.radial", "params": {"amount": 4, "quality": "draft"}});
            s.execute("effect.apply", &blur).unwrap();
            let blurred = reasons(&s.execute("document.exportPdf", &pdf(false)).unwrap());
            assert_eq!(blurred, [usize::from(!is_template), 0], "{case}, in an image");
        }
    }
}

/// A hidden object counts when the options of the export keep it in the file. A PSD keeps one only as a layer of its
/// own.
#[test]
fn an_export_tells_of_the_shaded_faces_of_the_hidden_objects_it_keeps() {
    let (mut s, [first, ..]) = squares();
    s.edit("Set Up", |d, _| {
        let n = d.node_mut(first).unwrap();
        n.visible = false;
        n.appearance.effects = with_graphic();
        Ok(())
    })
    .unwrap();
    for (params, want) in [
        (json!({"format": "ai", "aiVersion": "7", "hiddenObjects": "layer"}), [1, 0]),
        (json!({"format": "ai", "aiVersion": "7", "hiddenObjects": "omit"}), [0, 0]),
        (json!({"format": "svg", "hiddenLayers": true}), [1, 0]),
        (json!({"format": "svg", "hiddenLayers": false}), [0, 0]),
        (json!({"format": "psd", "hiddenLayers": true, "maxEditability": true}), [1, 0]),
        (json!({"format": "psd", "hiddenLayers": true}), [0, 0]),
        (json!({"format": "psd", "maxEditability": true}), [0, 0]),
    ] {
        assert_eq!(reasons(&s.execute("document.export", &params).unwrap()), want, "{params}");
    }
}

/// The Offset Path of a group reshapes the faces of an object in it, also in a hidden group or layer that a file keeps. A
/// hidden object that the file keeps in a group that is shown has its image there, because the effects of the group do not
/// apply to it. A PDF with layers and a DXF keep hidden layers only.
#[test]
fn an_export_tells_when_a_hidden_group_or_layer_that_it_keeps_reshapes_faces() {
    let (mut s, [object, ..]) = squares();
    let [group, layer] = s
        .edit("Set Up", |d, _| {
            let (layer, group) = (d.layers[0].id, d.alloc_id());
            d.node_mut(object).unwrap().appearance.effects = image();
            d.wrap(&[object], |art| Node::group(group, art)).unwrap();
            d.node_mut(group).unwrap().appearance.effects = vec![offset()];
            Ok([group, layer])
        })
        .unwrap();
    s.execute("layer.new", &json!({})).unwrap();
    super::rect(&mut s, 50.0, 20.0, 20.0, 20.0);
    // Each row has the counts with nothing, the object, the group and the layer hidden.
    let exports = [
        ("document.export", json!({"format": "svg"}), [1, 0, 0, 0]),
        ("document.export", json!({"format": "svg", "hiddenLayers": true}), [1, 0, 1, 1]),
        ("document.export", json!({"format": "ai"}), [1, 0, 1, 1]),
        ("document.export", json!({"format": "ai", "aiVersion": "7", "hiddenObjects": "layer"}), [1, 0, 1, 1]),
        ("document.exportPdf", json!({"compatibility": "1.7", "preserveEditing": false, "createLayers": true}), [1, 0, 0, 1]),
        ("document.export", json!({"format": "dxf"}), [1, 0, 0, 1]),
    ];
    let parts = [("nothing", None), ("the object", Some(object)), ("the group", Some(group)), ("the layer", Some(layer))];
    for (i, (part, hidden)) in parts.into_iter().enumerate() {
        s.edit("Set Up", |d, _| {
            for id in [object, group, layer] {
                d.node_mut(id).unwrap().visible = hidden != Some(id);
            }
            Ok(())
        })
        .unwrap();
        for (command, params, want) in &exports {
            let got = reasons(&s.execute(command, params).unwrap());
            assert_eq!(got, [0, want[i]], "{command} {params}, hidden: {part}");
        }
    }
}

/// A PSD with layers can hold the pixels of a hidden layer. Then it tells of the objects that the layer has on the
/// artboard.
#[test]
fn a_psd_tells_of_the_shaded_faces_on_the_hidden_layers_it_keeps() {
    let (mut s, [first, _, off_page]) = squares();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    s.edit("Set Up", |d, _| {
        d.node_mut(first).unwrap().appearance.effects = with_graphic();
        d.node_mut(off_page).unwrap().appearance.effects = reshaped();
        Ok(())
    })
    .unwrap();
    s.execute("layer.new", &json!({})).unwrap();
    s.execute("layer.setProps", &json!({"id": layer, "visible": false})).unwrap();
    for (params, want) in [
        (json!({"format": "psd", "hiddenLayers": true}), [1, 0]),
        (json!({"format": "psd", "hiddenLayers": true, "layers": false}), [0, 0]),
        (json!({"format": "psd"}), [0, 0]),
    ] {
        assert_eq!(reasons(&s.execute("document.export", &params).unwrap()), want, "{params}");
    }
}

/// An object at 0% opacity, or in a group or a layer at 0%, draws nothing and gives no reason. A file that holds every
/// hidden object gives one for it too, and so does a PSD with layers for a layer at 0%, which has its pixels there. A file
/// of version 7 has no objects at 0%. All of this goes for a mapped graphic and for the Offset Path of the group around an
/// object or around a symbol instance that shows it.
#[test]
fn an_export_tells_of_the_shaded_faces_at_0_opacity_only_where_it_holds_them() {
    // Each row has the counts with nothing, the object or its instance, the group and the layer at 0%.
    let exports = [
        (json!({"format": "svg"}), [1, 0, 0, 0]),
        (json!({"format": "png", "artboard": 0}), [1, 0, 0, 0]),
        (json!({"format": "ai", "editingData": false}), [1, 0, 0, 0]),
        (json!({"format": "ai", "aiVersion": "7"}), [1, 0, 0, 0]),
        (json!({"format": "psd", "layers": false}), [1, 0, 0, 0]),
        (json!({"format": "psd"}), [1, 0, 0, 1]),
        (json!({"format": "svg", "hiddenLayers": true}), [1, 1, 1, 1]),
        (json!({"format": "ai"}), [1, 1, 1, 1]),
    ];
    for (case, reshapes, in_symbol) in
        [("a mapped graphic", false, false), ("an Offset Path around the object", true, false), ("an Offset Path around the instance", true, true)]
    {
        let (mut s, [first, ..]) = squares();
        let [object, group, layer] = s
            .edit("Set Up", |d, _| {
                let (layer, group) = (d.layers[0].id, d.alloc_id());
                let mut art = d.remove(first).unwrap();
                Arc::make_mut(&mut art).appearance.effects = if reshapes { image() } else { with_graphic() };
                if in_symbol {
                    d.symbols.push(Symbol { name: "Raised Square".into(), art, dynamic: false });
                    art = Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Raised Square".into(), xf: Affine::IDENTITY }));
                }
                let object = art.id;
                let mut around = Node::group(group, vec![art]);
                around.appearance.effects = reshapes.then(offset).into_iter().collect();
                d.insert(Some(layer), 0, around).unwrap();
                Ok([object, group, layer])
            })
            .unwrap();
        let parts = [("nothing", None), ("the object", Some(object)), ("the group", Some(group)), ("the layer", Some(layer))];
        for (i, (part, clear)) in parts.into_iter().enumerate() {
            s.edit("Set Up", |d, _| {
                for id in [object, group, layer] {
                    d.node_mut(id).unwrap().opacity = if clear == Some(id) { 0.0 } else { 1.0 };
                }
                Ok(())
            })
            .unwrap();
            for (params, want) in &exports {
                let want = if reshapes { [0, want[i]] } else { [want[i], 0] };
                let got = reasons(&s.execute("document.export", params).unwrap());
                assert_eq!(got, want, "{case}, {params}, at 0%: {part}");
            }
        }
    }
}

/// The object in a symbol gives no reason where it draws nothing: when the object, an instance around it or the art of a
/// symbol around it is at 0% opacity. A change of an instance to an object in its art can hide or show it. An editing
/// copy holds the object in each case.
#[test]
fn an_export_tells_of_the_shaded_faces_in_symbols_as_their_opacities_show_them() {
    for (clear, change, want) in [
        ("nothing", None, 1),
        ("the layer", None, 0),
        ("the group", None, 0),
        ("the instance in the group", None, 0),
        ("the art of its symbol", None, 0),
        ("the instance in that art", None, 0),
        ("the object", None, 0),
        ("nothing", Some(0.0), 0),
        ("the instance in that art", Some(1.0), 1),
    ] {
        let (mut s, [first, ..]) = squares();
        s.edit("Set Up", |d, _| {
            let opacity = |part: &str| if part == clear { 0.0 } else { 1.0 };
            let mut object = d.remove(first).unwrap();
            let n = Arc::make_mut(&mut object);
            n.appearance.effects = with_graphic();
            n.opacity = opacity("the object");
            d.symbols.push(Symbol { name: "Raised Square".into(), art: object, dynamic: false });
            let mut inner = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Raised Square".into(), xf: Affine::IDENTITY });
            inner.opacity = opacity("the instance in that art");
            let mut art = Node::group(d.alloc_id(), vec![Arc::new(inner)]);
            art.opacity = opacity("the art of its symbol");
            d.symbols.push(Symbol { name: "Outer".into(), art: Arc::new(art), dynamic: true });
            let mut outer = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Outer".into(), xf: Affine::IDENTITY });
            outer.opacity = opacity("the instance in the group");
            outer.extras_mut().symbol_overrides.extend(change.map(|to| SymbolOverride { path: vec![0], opacity: Some(to), ..Default::default() }));
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(outer)]);
            group.opacity = opacity("the group");
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, group).unwrap();
            d.node_mut(layer).unwrap().opacity = opacity("the layer");
            Ok(())
        })
        .unwrap();
        for (params, want) in [(json!({"format": "svg"}), want), (json!({"format": "png", "artboard": 0}), want), (json!({"format": "ai"}), 1)] {
            let got = reasons(&s.execute("document.export", &params).unwrap());
            assert_eq!(got, [want, 0], "{params}, at 0%: {clear}, the change of the instance: {change:?}");
        }
    }
}

/// An object in an opacity mask gives no reason when it or the art of the mask is at 0% opacity, also when a symbol has
/// the object. An editing copy holds the object in each case. A file of version 7 has no opacity masks, so it gives no
/// reason in any case.
#[test]
fn an_export_does_not_tell_of_the_shaded_faces_at_0_opacity_in_a_mask() {
    for (case, root, member, want) in [("nothing", 1.0, 1.0, 1), ("the art of the mask", 0.0, 1.0, 0), ("the object in it", 1.0, 0.0, 0)] {
        for in_symbol in [false, true] {
            let (mut s, [first, second, _]) = squares();
            s.edit("Set Up", |d, _| {
                let mut object = d.remove(first).unwrap();
                let n = Arc::make_mut(&mut object);
                n.appearance.effects = with_graphic();
                // Over the object that gets the mask.
                n.transform(Affine::translate((90.0, 0.0)), false);
                if in_symbol {
                    d.symbols.push(Symbol { name: "Raised Square".into(), art: object, dynamic: false });
                    object = Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Raised Square".into(), xf: Affine::IDENTITY }));
                }
                Arc::make_mut(&mut object).opacity = member;
                let mut art = Node::group(d.alloc_id(), vec![object]);
                art.opacity = root;
                d.node_mut(second).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new(art, true)));
                Ok(())
            })
            .unwrap();
            for (params, want) in [(json!({"format": "svg"}), want), (json!({"format": "ai"}), 1), (json!({"format": "ai", "aiVersion": "7"}), 0)] {
                let got = reasons(&s.execute("document.export", &params).unwrap());
                assert_eq!(got, [want, 0], "{params}, at 0%: {case}, in a symbol: {in_symbol}");
            }
        }
    }
}

/// The steps of a blend can show a key that is hidden or at 0% opacity, so the key gives its reason. The same object in a
/// group gives none.
#[test]
fn an_export_tells_of_the_shaded_faces_of_the_key_of_a_blend_that_is_hidden_or_at_0_opacity() {
    for (blends, hidden, want) in [(true, false, 1), (true, true, 1), (false, false, 0), (false, true, 0)] {
        let (mut s, [first, second, _]) = squares();
        s.edit("Set Up", |d, _| {
            let mut keys = [first, second].map(|id| d.remove(id).unwrap());
            let key = Arc::make_mut(&mut keys[0]);
            key.appearance.effects = with_graphic();
            (key.visible, key.opacity) = if hidden { (false, 1.0) } else { (true, 0.0) };
            let (id, children) = (d.alloc_id(), Vec::from(keys));
            let both = if blends { Node::new(id, NodeKind::Blend { children, spec: Box::default() }) } else { Node::group(id, children) };
            d.insert(Some(d.layers[0].id), 0, both).unwrap();
            Ok(())
        })
        .unwrap();
        for params in [json!({"format": "svg"}), json!({"format": "png", "artboard": 0})] {
            let got = reasons(&s.execute("document.export", &params).unwrap());
            assert_eq!(got, [want, 0], "{params}, in a blend: {blends}, hidden: {hidden}");
        }
    }
}

/// `n` with a 3D effect whose mapped graphic keeps it from being drawn as an image. `part` says where the effect is: on the
/// object itself, on its fill, in the tile of its pattern or in the symbol of the instance that takes its place.
fn raised(d: &mut Document, mut n: Node, part: &str) -> Node {
    n.appearance = Appearance::default_art().into();
    match part {
        "itself" => n.appearance.effects = with_graphic(),
        "its fill" => *n.appearance.items[0].effects_mut() = with_graphic(),
        _ => {
            let mut art = n.clone();
            art.id = d.alloc_id();
            art.appearance.effects = with_graphic();
            if part == "its tile" {
                d.patterns.push(PatternDef::new("Tile", vec![Arc::new(art)]));
                n.appearance.set_fill(Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY });
            } else {
                d.symbols.push(Symbol { name: "Raised Square".into(), art: Arc::new(art), dynamic: false });
                n = Node::new(n.id, NodeKind::SymbolInstance { symbol: "Raised Square".into(), xf: Affine::IDENTITY });
            }
        }
    }
    n
}

/// The object `around` that holds `children`.
fn container(id: NodeId, around: &str, children: Vec<Arc<Node>>) -> Node {
    let mut n = match around {
        "repeat" => Node::new(id, NodeKind::Repeat(RepeatSpec::grid(children, 10.0, 10.0))),
        "envelope" => {
            let arc = EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
            let (kind, options) = (Box::new(arc), EnvelopeOptions::NEW);
            Node::new(id, NodeKind::Envelope { content: children, kind, fidelity: 50.0, editing: false, options, frame: Box::default() })
        }
        "compound path" => Node::new(id, NodeKind::Compound { children, rule: Default::default() }),
        _ => Node::group(id, children),
    };
    match around {
        "3D group" => n.appearance.effects = image(),
        "Pathfinder group" => n.appearance.effects = vec![Effect { id: "pathfinder.add".into(), params: json!({}), visible: true }],
        "compound path" | "compound shape" | "filled group" => n.appearance = Appearance::default_art().into(),
        _ => {}
    }
    n.extras_mut().compound_shape = around == "compound shape";
    n
}

/// An object gives no reason where the object around it does not draw its faces. A compound path and a compound shape draw
/// one area, a 3D effect on a group makes faces of its own from the members, and a Pathfinder effect keeps only the 3D
/// effects of their fills and strokes. A repeat and an envelope do not draw a hidden member. An editing copy and a file of
/// version 7 hold the hidden members of compound shapes and of groups with a Pathfinder effect.
#[test]
fn an_export_does_not_tell_of_shaded_faces_that_the_object_around_them_does_not_draw() {
    let exports = [
        json!({"format": "svg"}),
        json!({"format": "png", "artboard": 0}),
        json!({"format": "svg", "hiddenLayers": true}),
        json!({"format": "ai"}),
        json!({"format": "ai", "aiVersion": "7", "hiddenObjects": "layer"}),
    ];
    // Each row has the object around the member, whether the member is hidden, its part with the 3D effect and the counts.
    for (around, hidden, part, want) in [
        ("repeat", false, "itself", [1, 1, 1, 1, 1]),
        ("repeat", true, "itself", [0, 0, 0, 0, 0]),
        ("repeat", true, "its tile", [0, 0, 0, 0, 0]),
        ("envelope", true, "itself", [0, 0, 0, 0, 0]),
        ("compound path", false, "itself", [0, 0, 0, 0, 0]),
        ("compound path", false, "its tile", [0, 0, 0, 0, 0]),
        ("compound shape", false, "itself", [0, 0, 0, 0, 0]),
        ("compound shape", true, "itself", [0, 0, 0, 1, 1]),
        ("3D group", false, "itself", [0, 0, 0, 0, 0]),
        ("3D group", false, "its symbol", [0, 0, 0, 0, 0]),
        ("3D group", true, "itself", [0, 0, 0, 0, 0]),
        ("Pathfinder group", false, "itself", [0, 0, 0, 0, 0]),
        ("Pathfinder group", true, "itself", [0, 0, 0, 1, 1]),
        ("Pathfinder group", false, "its fill", [1, 1, 1, 1, 1]),
        ("filled group", false, "itself", [1, 1, 1, 1, 1]),
    ] {
        let (mut s, [first, second, _]) = squares();
        s.edit("Set Up", |d, _| {
            let plain = d.remove(first).unwrap();
            let member = Arc::unwrap_or_clone(d.remove(second).unwrap());
            let mut member = raised(d, member, part);
            member.visible = !hidden;
            let both = container(d.alloc_id(), around, vec![plain, Arc::new(member)]);
            d.insert(Some(d.layers[0].id), 0, both).unwrap();
            Ok(())
        })
        .unwrap();
        for (params, want) in exports.iter().zip(want) {
            let got = reasons(&s.execute("document.export", params).unwrap());
            assert_eq!(got, [want, 0], "{around}, hidden: {hidden}, {part}, {params}");
        }
    }
}

/// A symbol gives the reasons of its objects when an instance shows it. An object and a document that have the name of the
/// symbol do not show it.
#[test]
fn an_export_does_not_tell_of_a_symbol_for_its_name_alone() {
    let (mut s, [first, second, _]) = squares();
    s.edit("Set Up", |d, _| {
        let mut art = d.remove(first).unwrap();
        Arc::make_mut(&mut art).appearance.effects = with_graphic();
        d.symbols.push(Symbol { name: "Raised Square".into(), art, dynamic: false });
        d.node_mut(second).unwrap().name = Some("Raised Square".into());
        d.title = "Raised Square".into();
        Ok(())
    })
    .unwrap();
    for (shown, want) in [(false, [0, 0]), (true, [1, 0])] {
        if shown {
            s.edit("Set Up", |d, _| {
                let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Raised Square".into(), xf: Affine::IDENTITY });
                d.insert(Some(d.layers[0].id), 0, instance).unwrap();
                Ok(())
            })
            .unwrap();
        }
        for params in [json!({"format": "svg"}), json!({"format": "png", "artboard": 0})] {
            assert_eq!(reasons(&s.execute("document.export", &params).unwrap()), want, "{params}, with an instance: {shown}");
        }
    }
}
