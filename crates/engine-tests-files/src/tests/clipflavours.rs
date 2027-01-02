//! Clipboard flavours (M4.57): PNG, PDF and plain text out; bitmaps, plain text and PDF in; the
//! Clipboard Handling preferences.

use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_doc::{NodeKind, TextObject};
use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};

use crate::cmd::clipboard::{
    AI, BITMAP, EMF, EPS, FILE_HEAD, PASTE_ORDER, PDF, PNG, SVG, TEXT, file_flavour, put_metafile_after_picture, table_before_picture,
};
use crate::*;

use crate::cmd::clipboard::{AICB, FREEHAND_8, FREEHAND_9, art_command, read_art, types_after};

include!("../../../engine/src/tests/support/clipflavours.rs");

fn copy_text(s: &mut Session, texts: &[&str]) {
    let ids: Vec<Value> =
        texts.iter().enumerate().map(|(i, t)| run(s, "text.create", json!({"x": 20, "y": 40 + 30 * i, "text": t}))["id"].clone()).collect();
    run(s, "select.set", json!({ "ids": ids }));
    run(s, "edit.copy", json!({}));
}

/// The pasted objects (the selection after a paste).
fn pasted(s: &Session) -> Vec<vectorcraft_doc::Node> {
    let st = s.doc().unwrap();
    st.selection.objects.iter().map(|id| st.doc.node(*id).unwrap().clone()).collect()
}

fn text_of(n: &vectorcraft_doc::Node) -> &TextObject {
    match &n.kind {
        NodeKind::Text(t) => t,
        k => panic!("not type: {k:?}"),
    }
}

/// Each import has a number of its own, larger than the last one's; a failed import leaves it, and
/// a Copy has none.
#[test]
fn an_import_is_numbered_until_a_copy_replaces_it() {
    let mut s = session();
    let number = |s: &Session| s.clipboard.import.number();
    run(&mut s, "clipboard.importText", json!({"text": "Words"}));
    let first = number(&s).expect("an import");
    s.execute("clipboard.importText", &json!({"text": "  "})).unwrap_err();
    assert_eq!(number(&s), Some(first));
    run(&mut s, "clipboard.importSvg", json!({"svg": "<svg xmlns='http://www.w3.org/2000/svg'><rect width='5' height='5'/></svg>"}));
    assert!(number(&s).is_some_and(|second| second > first));
    copy_red_square(&mut s);
    assert_eq!(number(&s), None);
}

#[test]
fn exported_png_of_a_red_square_is_red() {
    let mut s = session();
    assert!(run(&mut s, "clipboard.exportPng", json!({}))["dataBase64"].is_null(), "nothing copied");
    copy_red_square(&mut s);
    let r = run(&mut s, "clipboard.exportPng", json!({"scale": 2}));
    assert_eq!((r["width"].as_u64(), r["height"].as_u64()), (Some(80), Some(80)));
    let img = craft_image_codecs::decode(&decode(&r))
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap()
        .to_rgba8();
    assert_eq!(img.dimensions(), (80, 80));
    assert_eq!(img.get_pixel(40, 40).0, [255, 0, 0, 255]);
    assert_eq!(img.get_pixel(2, 77).0, [255, 0, 0, 255], "cropped to the square");
    for bad in [json!({"scale": 0}), json!({"scale": -1}), json!({"scale": 65})] {
        assert!(s.execute("clipboard.exportPng", &bad).is_err(), "{bad}");
    }
}

#[test]
fn exported_png_reports_the_dimensions_of_the_file() {
    for (width, height, scale) in [(200, 100, 0.005), (30, 30, 0.45)] {
        let mut s = session();
        run(&mut s, "shape.rectangle", json!({"x": 10, "y": 20, "width": width, "height": height}));
        run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
        run(&mut s, "paint.setStroke", json!({"none": true}));
        run(&mut s, "edit.copy", json!({}));

        let r = run(&mut s, "clipboard.exportPng", json!({"scale": scale}));
        let (width, height) = craft_image_codecs::decode(&decode(&r)).unwrap().dimensions();
        if scale < 0.01 {
            assert_eq!((width, height), (2, 1));
        }
        assert_eq!(r["width"], json!(width), "scale {scale}");
        assert_eq!(r["height"], json!(height), "scale {scale}");
    }
}

#[test]
fn exported_pdf_pastes_back_as_vectors() {
    let mut s = session();
    assert!(run(&mut s, "clipboard.exportPdf", json!({}))["dataBase64"].is_null());
    copy_red_square(&mut s);
    let pdf = run(&mut s, "clipboard.exportPdf", json!({}));
    assert!(decode(&pdf).starts_with(b"%PDF"));
    // Plain PDF: no native document inside (the default PDF preset embeds one).
    let has_native = |b: &[u8]| b.windows(13).any(|w| w == b"/EmbeddedFile");
    assert!(!has_native(&decode(&pdf)));
    let saved = run(&mut s, "document.exportPdf", json!({}));
    assert!(has_native(&decode(&saved)), "the check finds the native document");
    let mut t = session();
    let r = run(&mut t, "clipboard.importPdf", json!({"dataBase64": pdf["dataBase64"], "center": [200, 150]}));
    assert!(r["count"].as_u64().unwrap() >= 1, "{r}");
    run(&mut t, "edit.pasteInPlace", json!({}));
    let st = t.doc().unwrap();
    let b = st.doc.bounds_of(&st.selection.in_paint_order(&st.doc), false).unwrap();
    assert!((b.center().x - 200.0).abs() < 0.5 && (b.center().y - 150.0).abs() < 0.5, "{b:?}");
    assert!((b.width() - 40.0).abs() < 0.5 && (b.height() - 40.0).abs() < 0.5, "{b:?}");
    let mut red = false;
    for n in pasted(&t) {
        n.walk(&mut |c| red |= c.appearance.fill_paint().color().is_some_and(|c| c.to_hex() == "#ff0000"));
    }
    assert!(red, "the square keeps its red fill");
    assert!(t.execute("clipboard.importPdf", &json!({"dataBase64": vectorcraft_format::base64_encode(b"not a pdf")})).is_err());
    assert!(t.execute("clipboard.importPdf", &json!({})).is_err());
}

/// The copied PDF is drawn with the copied document's color mode and raster effects resolution, also
/// when the copy comes from another VectorCraft: its transparency blends in CMYK for a CMYK document,
/// and a drop shadow has the document's pixels per inch. The document pasted into keeps its own.
#[test]
fn a_copied_pdf_has_the_documents_color_mode_and_effect_resolution() {
    let shadowed = |mode: &str, ppi: u32| {
        let mut s = Session::new();
        run(&mut s, "file.new", json!({"width": 400, "height": 300, "colorMode": mode, "rasterEffectsPpi": ppi}));
        run(&mut s, "shape.rectangle", json!({"x": 100, "y": 100, "width": 60, "height": 40}));
        run(&mut s, "effect.apply", json!({"effect": "stylize.dropShadow"}));
        run(&mut s, "edit.copy", json!({}));
        s
    };
    // The PDF's text, and the width of the widest image in it.
    let read = |bytes: &[u8]| {
        let text = String::from_utf8_lossy(bytes).into_owned();
        let digits = |t: &str| t.chars().take_while(char::is_ascii_digit).collect::<String>();
        let widest = text.split("/Width ").skip(1).map(|t| digits(t).parse::<u32>().expect("a width")).max().expect("the shadow's image");
        (text, widest)
    };
    let pdf = |s: &mut Session| read(&decode(&run(s, "clipboard.exportPdf", json!({}))));
    const CMYK_GROUP: &str = "/S/Transparency/CS/DeviceCMYK";
    let (rgb, coarse) = pdf(&mut shadowed("rgb", 72));
    assert!(!rgb.contains(CMYK_GROUP));
    let mut s = shadowed("cmyk", 300);
    let (cmyk, fine) = pdf(&mut s);
    assert!(cmyk.contains(CMYK_GROUP));
    assert!(fine > 3 * coarse, "{fine} px at 300 ppi, {coarse} px at 72 ppi");
    // Through the private flavour, as another VectorCraft reads the copy.
    let mut other = session();
    other.clipboard = Clipboard::from_private(&s.clipboard.to_private()).unwrap();
    let (again, width) = pdf(&mut other);
    assert!(again.contains(CMYK_GROUP));
    assert_eq!(width, fine);
    run(&mut other, "edit.paste", json!({}));
    let doc = &other.doc().unwrap().doc;
    assert_eq!((doc.color_mode, doc.raster_effects_ppi), (vectorcraft_doc::ColorMode::Rgb, 72.0));
}

/// A copy read by another VectorCraft pastes an image without a distortion that can't be used, and the
/// paste warns.
#[test]
fn a_pasted_copy_that_lost_settings_warns() {
    let mut s = session();
    let png = vectorcraft_trace::Raster::from_fn(10, 10, |_, _| [128, 128, 128, 255]).encode_png();
    run(&mut s, "file.place", json!({"name": "photo.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false}));
    run(&mut s, "edit.copy", json!({}));
    let whole = s.clipboard.to_private();
    let image = s.doc().unwrap().selection.objects[0];
    s.edit("Distort", |d, _| {
        // Two corners swapped, so the sides cross.
        let crossed = [(0.0, 0.0), (10.0, 0.0), (0.0, 10.0), (10.0, 10.0)].map(Point::from);
        d.node_mut(image).unwrap().extras_mut().image_quad = Some(Box::new(crossed));
        Ok(())
    })
    .unwrap();
    run(&mut s, "edit.copy", json!({}));
    let note = vectorcraft_doc::lost::Lost { distortions: 1, ..Default::default() }.notes().concat();
    for (copy, warns) in [(whole, false), (s.clipboard.to_private(), true)] {
        let mut other = session();
        other.clipboard = Clipboard::from_private(&copy).unwrap();
        let reply = run(&mut other, "edit.paste", json!({}));
        assert_eq!(reply.to_string().contains(&note), warns, "{reply}");
        let pasted = pasted(&other);
        assert!(matches!(pasted[..], [ref image] if matches!(image.kind, NodeKind::Image(_)) && image.extras().image_quad.is_none()));
    }
}

/// The PNG and SVG of a copy show its colors through the profile they showed through in the document
/// it came from, here a working space, whichever document is in front while they are made and whatever
/// the working space is then.
#[test]
fn a_copys_png_and_svg_show_colors_through_the_documents_own_profile() {
    use vectorcraft_color::cms;
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100, "colorMode": "cmyk"}));
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
    run(&mut s, "paint.setFill", json!({"color": {"c": 0.9, "m": 0.2, "y": 0.1, "k": 0.1}}));
    run(&mut s, "edit.copy", json!({}));
    // The document has no profile of its own.
    assert_eq!(s.clipboard.source_settings.color_profiles.cmyk, None);
    let [_, cmyk] = s.clipboard.source_profiles.as_mut().unwrap();
    *cmyk = cms::FOGRA51_CMYK.into();
    let made = |front: &str| {
        cms::with_active(cms::for_document(None, Some(front)), || {
            let (png, ..) = s.clipboard.png(1.0).unwrap().unwrap();
            (png, s.clipboard.svg().unwrap())
        })
    };
    let own = made(cms::FOGRA51_CMYK);
    assert_eq!(made(cms::GENERIC_CMYK), own);
    let hex = |name: &str| cms::with_active(cms::for_document(None, Some(name)), || vectorcraft_color::Color::cmyk(0.9, 0.2, 0.1, 0.1).to_hex());
    assert_ne!(hex(cms::FOGRA51_CMYK), hex(cms::GENERIC_CMYK), "the profiles show the color differently");
    assert!(own.1.contains(&hex(cms::FOGRA51_CMYK)), "{}", own.1);
}

/// A copy brings the profile that its document's own file carried to a VectorCraft that doesn't have it,
/// which then shows the colors through that profile and keeps it as long as the copy. A copy without
/// room for the profile goes without it.
#[test]
fn a_copy_brings_the_profile_its_documents_file_carried() {
    // Whether the profile is registered depends on the other tests in the process.
    if !super::in_own_process("tests::clipflavours::a_copy_brings_the_profile_its_documents_file_carried") {
        return;
    }
    use vectorcraft_color::cms;
    let icc = vectorcraft_testkit::pdf::made_up_cmyk_profile("Profile CPY");
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100, "colorMode": "cmyk"}));
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
    run(&mut s, "paint.setFill", json!({"color": {"c": 0.9, "m": 0.2, "y": 0.1, "k": 0.1}}));
    run(&mut s, "edit.copy", json!({}));
    let (info, owner) = cms::register_document_icc(&icc, "Profile CPY").unwrap();
    s.clipboard.source_settings.color_profiles.cmyk = Some(info.name.clone());
    s.clipboard.source_settings.profile_owners.extend(owner);
    s.clipboard.source_profiles.as_mut().unwrap()[1] = info.name.clone();
    let bytes = s.clipboard.to_private();
    let short = s.clipboard.to_private_bounded(bytes.len() - 1).expect("the copy fits without the profile");
    drop(s);

    assert!(cms::profile(&info.name).is_none(), "setup: the profile is not here any more");
    let without = Clipboard::from_private(&short).unwrap();
    assert!(cms::profile(&info.name).is_none(), "{} of {} bytes", short.len(), bytes.len());
    assert_eq!(without.nodes.len(), 1);

    let copy = Clipboard::from_private(&bytes).unwrap();
    assert_eq!(cms::icc_bytes(&info.name).unwrap().as_ref(), icc.as_slice());
    let hex = |name: &str| cms::with_active(cms::for_document(None, Some(name)), || vectorcraft_color::Color::cmyk(0.9, 0.2, 0.1, 0.1).to_hex());
    let (own, other) = (hex(&info.name), hex(cms::GENERIC_CMYK));
    assert_ne!(own, other, "the profiles show the color differently");
    let svg = cms::with_active(cms::for_document(None, Some(cms::GENERIC_CMYK)), || copy.svg().unwrap());
    assert!(svg.contains(&own), "{svg}");
    drop(copy);
    assert!(cms::profile(&info.name).is_none(), "nothing else keeps it");
}

/// The image an effect draws in the PDF of a copy has its colors converted through the profile of
/// the document it came from too, not the front document's.
#[test]
fn an_effects_image_in_a_copied_pdf_ignores_the_front_documents_profile() {
    use vectorcraft_color::cms;
    let mut s = Session::new();
    run(&mut s, "file.new", json!({"width": 200, "height": 100, "colorMode": "cmyk"}));
    run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20}));
    run(&mut s, "paint.setFill", json!({"color": {"c": 0.9, "m": 0.2, "y": 0.1, "k": 0.1}}));
    run(&mut s, "effect.apply", json!({"effect": "sharpen.unsharpMask"}));
    run(&mut s, "edit.copy", json!({}));
    let images = |front: &str| -> Vec<String> {
        let (pdf, _) = cms::with_active(cms::for_document(None, Some(front)), || s.clipboard.pdf()).unwrap().unwrap();
        let text = String::from_utf8_lossy(&pdf).into_owned();
        text.split("/Subtype/Image").skip(1).map(|t| t.split("endstream").next().unwrap_or(t).to_string()).collect()
    };
    let generic = images(cms::GENERIC_CMYK);
    assert!(!generic.is_empty(), "the effect is an image");
    assert_eq!(images(cms::FOGRA51_CMYK), generic);
}

#[test]
fn the_png_and_pdf_say_when_an_image_or_a_font_is_missing() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let warnings = |r: &Value| -> Vec<String> { r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).map(str::to_string).collect() };
    let mut s = session();
    copy_red_square(&mut s);
    assert_eq!(run(&mut s, "clipboard.exportPng", json!({}))["warnings"], json!([]));
    assert_eq!(run(&mut s, "clipboard.exportPdf", json!({}))["warnings"], json!([]));
    // Type in a family that isn't installed: the PNG and the PDF each name it.
    let text = run(&mut s, "text.create", json!({"x": 5, "y": 20, "text": "Ab", "font": "Nonexistent Sans Probe"}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [text]}));
    run(&mut s, "edit.copy", json!({}));
    let png = warnings(&run(&mut s, "clipboard.exportPng", json!({})));
    assert!(png.iter().any(|w| w.contains("Nonexistent Sans Probe")), "{png:?}");
    let pdf = warnings(&run(&mut s, "clipboard.exportPdf", json!({})));
    assert!(pdf.iter().any(|w| w.contains("Nonexistent Sans Probe")), "{pdf:?}");
    // Copy's formats carry the notes of both, each once.
    let (flavours, notes) = s.clipboard.flavours_with_warnings(false, true, false);
    assert_eq!(flavours.iter().map(|f| f.mime).collect::<Vec<_>>(), [PDF, PNG, TEXT]);
    for w in png.iter().chain(&pdf) {
        assert_eq!(notes.iter().filter(|n| *n == w).count(), 1, "{w} in {notes:?}");
    }
    // An image the renderer can't decode: the PNG leaves it out and says so.
    let image = crate::tests_menucmds::place_undecodable_png(&mut s);
    run(&mut s, "select.set", json!({"ids": [image.0]}));
    run(&mut s, "edit.copy", json!({}));
    assert_eq!(warnings(&run(&mut s, "clipboard.exportPng", json!({}))), [NOTE]);
    let (flavours, notes) = s.clipboard.flavours_with_warnings(false, false, false);
    assert_eq!(flavours.iter().map(|f| f.mime).collect::<Vec<_>>(), [PNG]);
    assert_eq!(notes, [NOTE]);
}

/// SVG has no conic gradients: the clipboard's SVG lists the warning an SVG export gives, and so do
/// the formats Copy makes, only when the SVG is one of them.
#[test]
fn the_clipboard_svg_says_what_it_changes() {
    const NOTE: &str = "conic gradients are written as solid wedges clipped to their shapes";
    let mut s = session();
    assert_eq!(run(&mut s, "clipboard.exportSvg", json!({})), json!({"svg": null}), "nothing copied");
    copy_red_square(&mut s);
    let plain = run(&mut s, "clipboard.exportSvg", json!({}));
    assert!(plain["svg"].as_str().unwrap().contains("<svg"), "{plain}");
    assert_eq!(plain["warnings"], json!([]));

    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]);
    run(&mut s, "paint.setFill", json!({"gradient": {"kind": "conic", "stops": stops}}));
    run(&mut s, "edit.copy", json!({}));
    assert_eq!(run(&mut s, "clipboard.exportSvg", json!({}))["warnings"], json!([NOTE]));
    for (svg, times) in [(true, 1), (false, 0)] {
        let (flavours, notes) = s.clipboard.flavours_with_warnings(svg, false, false);
        assert_eq!(flavours.iter().any(|f| f.mime == SVG), svg);
        assert_eq!(notes.iter().filter(|n| *n == NOTE).count(), times, "SVG offered: {svg}, {notes:?}");
    }
}

#[test]
fn import_image_then_paste_gives_an_image() {
    let mut s = session();
    copy_red_square(&mut s);
    let png = run(&mut s, "clipboard.exportPng", json!({}));
    let r = run(&mut s, "clipboard.importImage", json!({"dataBase64": png["dataBase64"], "mime": "image/png", "center": [100, 100]}));
    assert_eq!((r["count"].as_u64(), r["pixelWidth"].as_u64(), r["width"].as_f64()), (Some(1), Some(40), Some(40.0)));
    let r = run(&mut s, "edit.paste", json!({"center": [300, 200]}));
    assert_eq!(r["ids"].as_array().unwrap().len(), 1);
    let n = &pasted(&s)[0];
    let NodeKind::Image(im) = &n.kind else { panic!("not an image: {:?}", n.kind) };
    assert!(im.link.is_none(), "embedded");
    assert!(s.doc().unwrap().doc.images.contains_key(&im.key), "the blob came along");
    let b = n.geometric_bounds().unwrap();
    assert!((b.center().x - 300.0).abs() < 1e-6 && (b.center().y - 200.0).abs() < 1e-6 && (b.width() - 40.0).abs() < 1e-6, "{b:?}");
    // Not a bitmap.
    assert!(s.execute("clipboard.importImage", &json!({"dataBase64": png["dataBase64"], "mime": "image/svg+xml"})).is_err());
    assert!(s.execute("clipboard.importImage", &json!({"dataBase64": vectorcraft_format::base64_encode(b"hello")})).is_err());
    assert!(s.execute("clipboard.importImage", &json!({"dataBase64": "!!"})).is_err());
}

/// An EPS that could only be read as its preview says so, and only art made of pictures alone is a
/// picture.
#[test]
fn a_read_tells_a_preview_and_a_picture_from_art() {
    let preview = read_art(EPS, PREVIEW_EPS).unwrap();
    assert!(preview.is_preview() && preview.is_picture());
    assert!(preview.warnings().iter().any(|w| w.contains("frobnicate")), "{:?}", preview.warnings());
    let paths = read_art(AICB, LEGACY_PATHS).unwrap();
    assert!(!paths.is_preview() && !paths.is_picture());
    let drawing = read_art(FREEHAND_9, &vectorcraft_freehand::synth::demo()).unwrap();
    assert!(!drawing.is_preview() && !drawing.is_picture());
}

/// The clipboard has no folder to look for the file in, so its name is said once.
#[test]
fn a_linked_picture_in_freehand_data_is_named() {
    let read = read_art(FREEHAND_9, &vectorcraft_freehand::synth::linked_image("logo.tif", b"", 9)).unwrap();
    assert!(matches!(read.warnings(), [w] if w.contains("'logo.tif'")), "{:?}", read.warnings());
}

/// FreeHand clipboard data and legacy `.ai` paths paste as paths.
#[test]
fn freehand_data_and_legacy_paths_paste_as_paths() {
    for (mime, bytes) in [(FREEHAND_9, vectorcraft_freehand::synth::demo()), (AICB, LEGACY_PATHS.to_vec())] {
        let mut s = session();
        let r = run(&mut s, art_command(mime).unwrap(), json!({"dataBase64": vectorcraft_format::base64_encode(&bytes)}));
        run(&mut s, "edit.paste", json!({}));
        let (mut paths, mut images) = (0, 0);
        for n in pasted(&s) {
            n.walk(&mut |n| match &n.kind {
                NodeKind::Path { .. } => paths += 1,
                NodeKind::Image(_) => images += 1,
                _ => {}
            });
        }
        assert!(paths > 0 && images == 0, "{mime}: {paths} paths, {images} images: {r}");
    }
}

/// The filled path of one anchor that marks an ellipse's center in a legacy `.ai` program paints
/// nothing and isn't pasted, nor is a group of such marks. A closed one stroked with a round cap
/// is a dot, and stays; an open one draws nothing. A program of marks alone has nothing to paste.
#[test]
fn center_marks_in_legacy_paths_are_not_pasted() {
    let program = |art: &str| {
        format!(
            "%!PS-Adobe-3.0\n%%BoundingBox: 0 0 100 100\n%AI3_TemplateBox: 50 50 50 50\n%%EndComments\n%%BeginSetup\n%%EndSetup\n0 0 0 1 k\n0 0 0 1 K\n{art}%%Trailer\n%%EOF\n"
        )
    };
    let triangle = "10 10 m\n90 10 L\n90 90 L\nf\n";
    let mark = "50 50 m\nF\n";
    let anchors = |art: &str| {
        let mut s = session();
        run(&mut s, "clipboard.importEps", json!({"dataBase64": vectorcraft_format::base64_encode(program(art).as_bytes())}));
        run(&mut s, "edit.paste", json!({}));
        let mut anchors = vec![];
        for n in pasted(&s) {
            n.walk(&mut |n| anchors.extend(n.path_data().map(|p| p.anchor_count())));
        }
        (anchors, pasted(&s).len())
    };
    assert_eq!(anchors(&format!("u\n{triangle}{mark}U\nu\n{mark}U\n")), (vec![3], 1));
    assert_eq!(anchors(&format!("{triangle}1 J\n8 w\n50 50 m\ns\n")), (vec![3, 1], 2));
    assert_eq!(anchors(&format!("{triangle}1 J\n8 w\n50 50 m\nS\n")), (vec![3], 1));
    assert!(read_art(AICB, program(mark).as_bytes()).err().unwrap().to_string().contains("no objects"));
}

/// After FreeHand's own data its paths come ahead of its EPS. For any other app the types keep
/// their order, and the paths come after every vector format that was read before them.
#[test]
fn the_types_asked_for_next_follow_the_format_passed_over() {
    let after = types_after(&PASTE_ORDER, FREEHAND_9);
    assert_eq!(after, [FREEHAND_8, SVG, PDF, AICB, EPS, EMF, TEXT, BITMAP]);
    // Passed over in turn, each type is asked for once.
    let after = types_after(&after, FREEHAND_8);
    assert_eq!(after, [SVG, PDF, AICB, EPS, EMF, TEXT, BITMAP]);
    assert_eq!(types_after(&after, AICB), [EPS, EMF, TEXT, BITMAP]);
    assert_eq!(types_after(&PASTE_ORDER, EPS), [EMF, AICB, TEXT, BITMAP]);
    assert!(types_after(&PASTE_ORDER, BITMAP).is_empty() && types_after(&PASTE_ORDER, "image/png").is_empty());
}

/// A pasted PNG cut to half its length (a copied file still downloading) has a header but not
/// all its pixels: importing it is an error, and the clipboard keeps what it held.
#[test]
fn a_bitmap_whose_pixels_cant_be_read_is_not_pasted() {
    let mut s = session();
    copy_red_square(&mut s);
    let held = s.clipboard.clone();
    let cut = crate::tests_links::cut_png(600, 300);
    let e = s.execute("clipboard.importImage", &json!({"dataBase64": vectorcraft_format::base64_encode(&cut), "mime": "image/png"})).unwrap_err();
    assert!(e.to_string().ends_with("the image's pixels can't be read"), "{e}");
    assert_eq!(crate::cmd::clipboard::read_image(&cut).err().map(|e| e.to_string()), Some(e.to_string()));
    assert_eq!(s.clipboard.nodes, held.nodes);
}

/// The pixels `clipboard.importImage` decodes to check a pasted bitmap are kept in the renderers'
/// image store, so the first render of the pasted image draws them without decoding it again.
#[test]
fn a_pasted_bitmap_is_drawn_without_decoding_it_again() {
    // The image has pixels no other test uses, since every test shares the image store.
    let img = image::RgbImage::from_fn(300, 200, |x, y| image::Rgb([(x % 253) as u8, (y % 233) as u8, 17]));
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let mut s = session();
    run(&mut s, "clipboard.importImage", json!({"dataBase64": vectorcraft_format::base64_encode(&png), "mime": "image/png"}));
    run(&mut s, "edit.paste", json!({}));
    let n = &pasted(&s)[0];
    let NodeKind::Image(im) = &n.kind else { panic!("not an image: {:?}", n.kind) };
    let d = s.doc().unwrap().doc.clone();
    assert!(vectorcraft_render::image_cached(&d.images[&im.key]), "kept before it is drawn");
    let decodes = vectorcraft_render::image_decodes();
    let r = vectorcraft_render::Renderer::new().render(&d, 400, 300, craft_geom::Affine::IDENTITY, &Default::default());
    assert_eq!(vectorcraft_render::image_decodes(), decodes, "drawn without a decode");
    let at = im.xf * Point::new(150.0, 100.0);
    let px = r.pixel(at.x as u32, at.y as u32);
    assert!(px[3] > 0 && px[2] < 100, "the image is drawn at its middle: {px:?}");
}

#[test]
fn copied_svgz_files_paste_as_svg() {
    let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"40\" height=\"40\"><rect width=\"40\" height=\"40\" fill=\"#ff0000\"/></svg>";
    let svgz = vectorcraft_svg::compress(svg);
    let of = |name: &str, bytes: &[u8]| file_flavour(name, &bytes[..bytes.len().min(FILE_HEAD)], &PASTE_ORDER);
    assert_eq!(of("art.svgz", &svgz), Some(SVG));
    assert_eq!(of("art.gz", &svgz), Some(SVG), "the content tells");
    assert_eq!(file_flavour("art.svgz", &svgz, &[BITMAP]), None);
    // A file larger than FILE_HEAD: the head is a gzip stream cut short.
    let mut seed = 1u32;
    let mut big = String::from("<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\">");
    for _ in 0..2000 {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        big += &format!("<circle cx=\"{}\" cy=\"{}\" r=\"{}\"/>", seed >> 20, (seed >> 8) & 0xfff, seed & 0xff);
    }
    big += "</svg>";
    // UTF-16 after a byte order mark, as SVG Options' UTF-16 encoding writes it.
    let utf16 =
        |text: &str, unit: fn(u16) -> [u8; 2], bom: [u8; 2]| -> Vec<u8> { bom.into_iter().chain(text.encode_utf16().flat_map(unit)).collect() };
    assert_eq!(of("be.svgz", &vectorcraft_svg::compress_bytes(&utf16(svg, u16::to_be_bytes, [0xfe, 0xff]))), Some(SVG));
    assert_eq!(of("le.svgz", &vectorcraft_svg::compress_bytes(&utf16(svg, u16::to_le_bytes, [0xff, 0xfe]))), Some(SVG));
    // Stored without compression, the head unpacks to fewer than FILE_HEAD bytes (an odd number)
    // before it ends.
    let stored = |bytes: &[u8]| {
        let mut gz = flate2::write::GzEncoder::new(vec![], flate2::Compression::none());
        std::io::Write::write_all(&mut gz, bytes).unwrap();
        gz.finish().unwrap()
    };
    assert_eq!(of("stored.svgz", &stored(big.as_bytes())), Some(SVG));
    assert_eq!(of("stored16.svgz", &stored(&utf16(&big, u16::to_be_bytes, [0xfe, 0xff]))), Some(SVG));
    let big = vectorcraft_svg::compress(&big);
    assert!(big.len() > 2 * FILE_HEAD, "{}", big.len());
    assert_eq!(of("big.svgz", &big), Some(SVG));
    // Other gzip data, whole or cut short, pastes as nothing.
    let notes = vectorcraft_svg::compress("plain text, not SVG");
    assert_eq!(of("notes.txt.gz", &notes), None);
    assert_eq!(of("notes.svgz", &notes), None);
    let mut text = String::new();
    for i in 0..3000 {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        text += &format!("line {i}: {seed}\n");
    }
    let text = vectorcraft_svg::compress(&text);
    assert!(text.len() > FILE_HEAD, "{}", text.len());
    assert_eq!(of("log.gz", &text), None);
    // Cut within the gzip header (10 bytes) or at its end: nothing unpacks.
    for cut in [2, 5, 10] {
        assert_eq!(of("art.svgz", &svgz[..cut]), None, "{cut} bytes");
    }
    // The SVG flavor's command reads the SVGZ bytes: the red square pastes.
    let mut s = session();
    let r = run(&mut s, "clipboard.importSvg", json!({"dataBase64": vectorcraft_format::base64_encode(&svgz), "center": [200, 150]}));
    assert_eq!(r["count"], 1, "{r}");
    run(&mut s, "edit.paste", json!({}));
    let n = &pasted(&s)[0];
    assert_eq!(n.appearance.fill_paint().color().map(|c| c.to_hex()).as_deref(), Some("#ff0000"));
    let b = n.geometric_bounds().unwrap();
    assert!((b.width() - 40.0).abs() < 1e-6 && (b.height() - 40.0).abs() < 1e-6, "{b:?}");
}

#[test]
fn copied_files_paste_by_their_content() {
    let mut s = session();
    copy_red_square(&mut s);
    let png = decode(&run(&mut s, "clipboard.exportPng", json!({})));
    let pdf = decode(&run(&mut s, "clipboard.exportPdf", json!({})));
    let mut jpeg = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbImage::new(2, 2)).into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Jpeg, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| jpeg.extend_from_slice(&__b))
    }
    .unwrap();
    let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\"><rect width=\"4\" height=\"4\"/></svg>";
    let of = |name: &str, bytes: &[u8]| file_flavour(name, &bytes[..bytes.len().min(FILE_HEAD)], &PASTE_ORDER);
    assert_eq!(of("red.png", &png), Some(PNG));
    // The content tells, whatever the name says; bitmaps keep their own type.
    assert_eq!(of("photo.txt", &jpeg), Some("image/jpeg"));
    assert_eq!(of("art.svg", svg), Some(SVG));
    assert_eq!(of("doc.pdf", &pdf), Some(PDF));
    // Files that aren't art paste as nothing (not as their path).
    assert_eq!(of("notes.txt", b"hello"), None);
    assert_eq!(of("archive.zip", b"PK\x03\x04"), None);
    // Only what was asked for.
    assert_eq!(file_flavour("red.png", &png, &[TEXT, SVG]), None);
    assert_eq!(file_flavour("art.svg", svg, &[BITMAP]), None);
}

#[test]
fn copied_ai_files_paste_as_the_pdf_or_postscript_inside() {
    let mut s = session();
    copy_red_square(&mut s);
    let pdf = decode(&run(&mut s, "clipboard.exportPdf", json!({})));
    let ps = b"%!PS-Adobe-3.0\n%%BoundingBox: 0 0 40 40\n%%EndComments\n1 0 0 setrgbcolor\nnewpath 0 0 moveto 40 0 lineto 40 40 lineto closepath fill\nshowpage\n";
    let of = |name: &str, bytes: &[u8]| file_flavour(name, &bytes[..bytes.len().min(FILE_HEAD)], &PASTE_ORDER);
    for name in ["art.ai", "art.ait", "ART.AI"] {
        // Asked for as PDF; Paste reads it from its editing data (tests_aiimport).
        assert_eq!(of(name, &pdf), Some(AI), "{name}");
        assert_eq!(of(name, ps), Some(EPS), "{name}");
    }
    // Neither PDF nor PostScript: nothing to paste, whatever the name says.
    assert_eq!(of("art.ai", b"hello"), None);
    // Only what was asked for.
    assert_eq!(file_flavour("art.ai", &pdf, &[EPS]), None);
    assert_eq!(file_flavour("art.ait", ps, &[PDF]), None);
    // clipboard.importEps, the EPS flavor's command, reads the PostScript.
    let r = run(&mut s, "clipboard.importEps", json!({"dataBase64": vectorcraft_format::base64_encode(ps)}));
    assert_eq!(r["count"], 1, "{r}");
}

/// `clipboard.importSvg` says what reading the SVG left out, and so does each paste of its objects,
/// with formatting or without. A Copy of the pasted objects has nothing to say.
#[test]
fn a_paste_lists_what_reading_the_svg_left_out() {
    let mut s = session();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="20" height="10" fill="lab(50% 40 60)"/></svg>"#;
    let read = run(&mut s, "clipboard.importSvg", json!({ "svg": svg }))["warnings"].clone();
    assert!(read[0].as_str().is_some_and(|w| w.contains("lab(50% 40 60)")), "{read}");
    for paste in ["edit.paste", "edit.pasteInPlace", "edit.pasteWithoutFormatting"] {
        assert_eq!(run(&mut s, paste, json!({}))["warnings"], read, "{paste}");
    }
    run(&mut s, "edit.copy", json!({}));
    assert_eq!(run(&mut s, "edit.paste", json!({}))["warnings"], json!([]));
}

/// A paste lists the warnings the import of another format gave: here a plot whose label is left out.
#[test]
fn a_paste_lists_the_warnings_of_a_picture() {
    let mut s = session();
    let plot = vectorcraft_format::base64_encode(b"IN;SP1;PA0,0;PD1016,0;PU;LBwords\x03;");
    let read = run(&mut s, "clipboard.importCad", json!({"dataBase64": plot, "format": "hpgl"}))["warnings"].clone();
    assert!(read[0].as_str().is_some_and(|w| w.contains("labels")), "{read}");
    assert_eq!(run(&mut s, "edit.paste", json!({}))["warnings"], read);
}

#[test]
fn import_text_then_paste_gives_point_text() {
    let mut s = session();
    let r = run(&mut s, "clipboard.importText", json!({"text": "Hello\r\nworld\r\n"}));
    assert_eq!(r["count"], 1);
    run(&mut s, "edit.paste", json!({"center": [200, 150]}));
    let n = &pasted(&s)[0];
    let t = text_of(n);
    assert!(matches!(t.kind, vectorcraft_doc::TextKind::Point));
    assert_eq!(t.plain_text(), "Hello\nworld");
    let b = n.geometric_bounds().unwrap();
    assert!((b.center().x - 200.0).abs() < 1.0 && (b.center().y - 150.0).abs() < 1.0, "{b:?}");
    for bad in [json!({}), json!({"text": " \n\n"}), json!({"text": "x".repeat((1 << 20) + 1)})] {
        assert!(s.execute("clipboard.importText", &bad).is_err());
    }
}

#[test]
fn spreadsheet_cells_paste_as_a_table_of_type_over_gridlines() {
    let mut s = session();
    // As Excel puts three rows of two columns on the clipboard, an empty cell included.
    let r = run(&mut s, "clipboard.importText", json!({"text": "Fruit\tQty\r\nApples\t3\r\nPears\t\r\n"}));
    assert_eq!((r["count"].clone(), r["rows"].clone(), r["columns"].clone()), (json!(1), json!(3), json!(2)));
    run(&mut s, "edit.paste", json!({"center": [200, 150]}));
    let first = pasted(&s);
    assert_eq!(first.len(), 1);
    let table = &first[0];
    assert_eq!(table.name.as_deref(), Some("Table"));
    let kids = table.children().unwrap();
    let grid = &kids[0];
    assert_eq!(grid.name.as_deref(), Some("Gridlines"));
    assert_eq!(grid.children().unwrap().len(), 4 + 3, "four row lines, three column lines");
    // One type object a cell that holds text, each inside its own cell.
    let cells: Vec<_> = kids[1..].iter().map(|n| (text_of(n).plain_text(), n.geometric_bounds().unwrap())).collect();
    let texts: Vec<&str> = cells.iter().map(|(t, _)| t.as_str()).collect();
    assert_eq!(texts, ["Fruit", "Qty", "Apples", "3", "Pears"]);
    let at = |t: &str| cells.iter().find(|c| c.0 == t).unwrap().1;
    assert!(at("Qty").x0 > at("Apples").x1, "the second column starts past the widest of the first");
    assert!((at("Qty").x0 - at("3").x0).abs() < 1e-6 && (at("Fruit").x0 - at("Pears").x0).abs() < 1e-6, "columns line up");
    assert!(at("Apples").y0 > at("Fruit").y1 && at("Pears").y0 > at("Apples").y1, "rows go down: {cells:?}");
    let b = table.geometric_bounds().unwrap();
    assert!((b.center().x - 200.0).abs() < 1.0 && (b.center().y - 150.0).abs() < 1.0, "{b:?}");
    // table: false, and text that isn't a spreadsheet's, paste as one point type object.
    for (text, table) in [("a\tb\nc\td", json!(false)), ("\tindented\n\tcode", Value::Null), ("x\ty\nz", Value::Null)] {
        run(&mut s, "clipboard.importText", json!({"text": text, "table": table}));
        run(&mut s, "edit.paste", json!({}));
        let p = pasted(&s);
        assert_eq!((p.len(), text_of(&p[0]).plain_text()), (1, text.to_string()), "{text:?}");
    }
    assert!(s.execute("clipboard.importText", &json!({"text": "a\tb", "table": "yes"})).is_err());
}

/// The check Paste makes before it takes text in place of a picture agrees with what
/// `clipboard.importText` makes of the text: a table of two or more rows goes before the picture. One
/// row is still a table to `clipboard.importText`.
#[test]
fn table_before_picture_counts_the_rows_import_text_makes_of_the_text() {
    let mut s = session();
    let over_the_cell_limit = vec![vec!["c"; 100].join("\t"); 201].join("\n");
    for (text, rows) in [
        ("Fruit\tQty\r\nApples\t3\r\n", Some(2)),
        ("Fruit\tQty\rApples\t3\r\r", Some(2)),
        ("\"Two\r\nlines\"\t2\r\nApples\t3", Some(2)),
        ("Fruit\tQty", Some(1)),
        ("Fruit\tQty\r\n", Some(1)),
        ("Fruit\tQty\n\n", Some(1)),
        ("\"Two\r\nlines\"\t2\r\n", Some(1)),
        ("one\r\ntwo\r\n", None),
        ("\tindented\r\n\tcode", None),
        ("a\tb\r\nc", None),
        (over_the_cell_limit.as_str(), None),
    ] {
        let imported = run(&mut s, "clipboard.importText", json!({ "text": text }));
        let start = &text[..text.len().min(20)];
        assert_eq!(imported["rows"].as_u64(), rows, "importText: {start:?}");
        assert_eq!(table_before_picture(text), rows >= Some(2), "table_before_picture: {start:?}");
    }
    // Text importText refuses is no table either: nothing in it, or more than it takes.
    for text in ["\t\r\n\t".to_string(), format!("a\tb\nc\t{}", "x".repeat(1 << 20))] {
        assert!(s.execute("clipboard.importText", &json!({ "text": text })).is_err());
        assert!(!table_before_picture(&text));
    }
}

#[test]
fn type_only_copies_offer_their_text() {
    let mut s = session();
    assert!(run(&mut s, "clipboard.exportText", json!({}))["text"].is_null());
    copy_text(&mut s, &["One", "Two"]);
    assert_eq!(run(&mut s, "clipboard.exportText", json!({}))["text"], "One\nTwo");
    // A group of type is type.
    run(&mut s, "object.group", json!({}));
    run(&mut s, "edit.copy", json!({}));
    assert_eq!(run(&mut s, "clipboard.exportText", json!({}))["text"], "One\nTwo");
    // Type with a path is not.
    copy_red_square(&mut s);
    run(&mut s, "select.all", json!({}));
    run(&mut s, "edit.copy", json!({}));
    assert!(run(&mut s, "clipboard.exportText", json!({}))["text"].is_null());
}

/// A forced line break (U+2028) is a line feed in the plain text other apps get; the copy's own
/// text keeps it.
#[test]
fn copied_plain_text_writes_forced_line_breaks_as_line_feeds() {
    let mut s = session();
    copy_text(&mut s, &["One\u{2028}Two"]);
    let flavours = s.clipboard_flavours();
    assert_eq!(flavours.iter().find(|f| f.mime == TEXT).map(|f| f.data.as_slice()), Some("One\nTwo".as_bytes()));
    assert_eq!(run(&mut s, "clipboard.exportText", json!({}))["text"], "One\u{2028}Two");
}

/// Art too large to fit the clipboard's PNG side at the encoder's smallest scale gets no PNG,
/// instead of a picture hundreds of megabytes large.
#[test]
fn copy_leaves_out_the_png_of_art_too_large_to_scale_down() {
    let mut s = session();
    let id = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 1_000_000, "height": 1_000_000}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [id]}));
    run(&mut s, "edit.copy", json!({}));
    assert!(!s.clipboard.flavour_types(false, false, false).contains(&PNG), "not offered either");
    let (flavours, notes) = s.clipboard.flavours_with_warnings(false, false, false);
    assert!(flavours.iter().all(|f| f.mime != PNG));
    assert!(notes.iter().any(|n| n.contains("too large to copy as a picture")), "{notes:?}");
    // Art that fits at that scale still gets its PNG, at most 4096 pixels a side.
    let id = run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 200_000, "height": 100}))["id"].clone();
    run(&mut s, "select.set", json!({"ids": [id]}));
    run(&mut s, "edit.copy", json!({}));
    let png = s.clipboard.flavours(false, false, false).into_iter().find(|f| f.mime == PNG).expect("a PNG");
    let img = craft_image_codecs::decode(&png.data)
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap();
    assert!(img.width() <= 4096 && img.height() <= 4096, "{}x{}", img.width(), img.height());
}

#[test]
fn copy_offers_flavours_by_the_preferences() {
    let mut s = session();
    assert!(s.clipboard_flavours().is_empty());
    assert_eq!(run(&mut s, "clipboard.flavours", json!({}))["flavours"], json!([]));
    copy_red_square(&mut s);
    let mimes = |s: &Session| s.clipboard_flavours().iter().map(|f| f.mime).collect::<Vec<_>>();
    // Defaults: Include SVG Code on, PDF on.
    assert_eq!(mimes(&s), [SVG, PDF, PNG, TEXT]);
    assert_eq!(run(&mut s, "clipboard.flavours", json!({}))["flavours"], json!([SVG, PDF, PNG, TEXT]));
    let f = s.clipboard_flavours();
    assert!(String::from_utf8_lossy(&f[0].data).contains("<svg") && f[0].data == f[3].data);
    assert!(f[1].data.starts_with(b"%PDF"));
    assert!(f[2].data.starts_with(b"\x89PNG"));
    run(&mut s, "prefs.set", json!({"key": "copyAsPdf", "value": false}));
    assert_eq!(mimes(&s), [SVG, PNG, TEXT]);
    run(&mut s, "prefs.set", json!({"values": {"copyAsSvg": false, "copyAsPdf": false}}));
    assert_eq!(mimes(&s), [PNG]);
    // Type only: its text is the plain text, even without SVG.
    copy_text(&mut s, &["Words"]);
    assert_eq!(mimes(&s), [PNG, TEXT]);
    assert_eq!(s.clipboard_flavours()[1].data, b"Words");
    run(&mut s, "prefs.set", json!({"key": "copyAsSvg", "value": true}));
    let f = s.clipboard_flavours();
    assert_eq!((f[0].mime, f[2].data.as_slice()), (SVG, b"Words".as_slice()));
}

/// Where the system clipboard carries enhanced metafiles, Copy offers an EMF of the copied objects
/// after the PDF and before the PNG, and pasting that EMF gives the copied path back, not a picture.
#[test]
fn copy_offers_a_metafile_where_the_system_clipboard_carries_one() {
    let mut s = session();
    copy_red_square(&mut s);
    let mimes = |s: &Session| s.clipboard_flavour_types();
    assert!(!mimes(&s).contains(&EMF) && !mimes(&s).contains(&AICB), "off by default");
    s.clipboard_metafile = true;
    run(&mut s, "prefs.set", json!({"key": "copyAsPdf", "value": true}));
    assert_eq!(mimes(&s), [SVG, PDF, AICB, EMF, PNG, TEXT]);
    assert_eq!(run(&mut s, "clipboard.flavours", json!({}))["flavours"], json!([SVG, PDF, AICB, EMF, PNG, TEXT]));
    let emf = s.clipboard_flavours().into_iter().find(|f| f.mime == EMF).expect("an EMF");
    let r = run(&mut s, "clipboard.importEmf", json!({"dataBase64": vectorcraft_format::base64_encode(&emf.data), "center": [200, 150]}));
    assert_eq!(r["count"], 1);
    run(&mut s, "edit.paste", json!({"center": [200, 150]}));
    let pasted = pasted(&s);
    assert_eq!(pasted.len(), 1);
    let node = &pasted[0];
    let (mut paths, mut images) = (0, 0);
    node.walk(&mut |n| match n.kind {
        NodeKind::Path { .. } => paths += 1,
        NodeKind::Image(_) => images += 1,
        _ => {}
    });
    assert_eq!((paths, images), (1, 0), "a path, not a picture");
    let b = node.geometric_bounds().unwrap();
    assert!((b.width() - 40.0).abs() < 0.05 && (b.height() - 40.0).abs() < 0.05, "{b:?}");
}

/// The EMF of a transparent square is opaque, so `clipboard.flavours` and the formats Copy makes
/// both put it after the PNG; back at full opacity it is before the PNG again.
#[test]
fn a_metafile_that_changes_the_look_is_offered_after_the_png() {
    let mut s = session();
    s.clipboard_metafile = true;
    copy_red_square(&mut s);
    for (opacity, order) in [(50, vec![SVG, PDF, PNG, EMF, TEXT]), (100, vec![SVG, PDF, AICB, EMF, PNG, TEXT])] {
        run(&mut s, "transparency.set", json!({"opacity": opacity}));
        run(&mut s, "edit.copy", json!({}));
        assert_eq!(run(&mut s, "clipboard.flavours", json!({}))["flavours"], json!(order), "{opacity}%");
        assert_eq!(s.clipboard_flavours().iter().map(|f| f.mime).collect::<Vec<_>>(), order, "{opacity}%");
    }
}

/// Moving the metafile leaves the other formats in their order, and does nothing without a PNG or
/// when the metafile is already after it.
#[test]
fn the_metafile_moves_to_right_after_the_png_only_from_before_it() {
    for (types, moved) in [
        (vec![SVG, EMF, PDF, PNG, TEXT], vec![SVG, PDF, PNG, EMF, TEXT]),
        (vec![PNG, EMF, TEXT], vec![PNG, EMF, TEXT]),
        (vec![PNG, TEXT, EMF], vec![PNG, TEXT, EMF]),
        (vec![EMF, TEXT], vec![EMF, TEXT]),
    ] {
        let mut order = types.clone();
        put_metafile_after_picture(&mut order, |mime| mime);
        assert_eq!(order, moved, "{types:?}");
    }
}

/// Original synthetic art: a stroked open cubic and a filled ring, grouped away from
/// the origin. Read just the ASCII payload, without any native document alongside it.
#[test]
fn ai3_clipboard_keeps_path_geometry_paint_and_grouping_at_one_to_one() {
    use craft_geom::{BezPath, FillRule, PathData, Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node, NodeId};

    let mut curve = BezPath::new();
    curve.move_to((-80.0, 40.0));
    curve.curve_to((-60.0, 5.0), (-20.0, 70.0), (-8.0, 30.0));
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    let line = Node::path(NodeId(1), PathData::from_bezpath(&curve), Appearance::basic(Paint::None, blue.clone(), 2.5));
    let outer = Node::path(NodeId(2), shapes::rectangle(Rect::new(10.0, 20.0, 50.0, 60.0)), Appearance::default());
    let inner = Node::path(NodeId(3), shapes::ellipse(Rect::new(20.0, 30.0, 40.0, 50.0)), Appearance::default());
    let mut ring = Node::new(NodeId(4), NodeKind::Compound { children: vec![outer.into(), inner.into()], rule: FillRule::EvenOdd });
    let red = Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0));
    ring.appearance = Appearance::basic(red.clone(), Paint::None, 0.0).into();
    let mut s = session();
    s.clipboard_metafile = true;
    s.clipboard.nodes = vec![Node::group(NodeId(5), vec![line.into(), ring.into()])];
    let data = s.clipboard.flavour_data(AICB, || None).data.unwrap();
    assert!(data.is_ascii() && data.starts_with(b"%!PS-") && data.ends_with(b"%%EOF\n"));
    let doc = vectorcraft_eps::import(&data).unwrap().document;
    let group = &doc.layers[0].children().unwrap()[0];
    let NodeKind::Group { children, clip: false } = &group.kind else { panic!("missing group") };
    assert_eq!(children.len(), 2);
    let line = &children[0];
    assert_eq!(line.appearance.stroke_paint().color(), blue.color());
    assert!((line.appearance.stroke().unwrap().width - 2.5).abs() < 0.001);
    let curve = &line.path_data().unwrap().subpaths[0];
    assert!(!curve.closed && curve.anchors.len() == 2);
    let (a, b) = (&curve.anchors[0], &curve.anchors[1]);
    assert!((b.p.x - a.p.x - 72.0).abs() < 0.001 && (b.p.y - a.p.y + 10.0).abs() < 0.001);
    assert!((a.h_out.y - a.p.y + 35.0).abs() < 0.001 && (b.h_in.y - b.p.y - 40.0).abs() < 0.001);
    let ring = &children[1];
    assert_eq!(ring.appearance.fill_paint().color(), red.color());
    let NodeKind::Compound { children, rule: FillRule::EvenOdd } = &ring.kind else { panic!("missing ring") };
    assert_eq!(children.len(), 2);
    assert!(children.iter().all(|n| n.path_data().unwrap().subpaths[0].closed));
    assert!((ring.geometric_bounds().unwrap().x0 - b.p.x - 18.0).abs() < 0.001);
}

#[test]
fn ai3_clipboard_keeps_a_horizontal_path_even_without_a_painted_area() {
    use craft_geom::{BezPath, PathData};
    use vectorcraft_doc::{Appearance, Node, NodeId};

    let mut line = BezPath::new();
    line.move_to((-72.0, 3.0));
    line.line_to((0.0, 3.0));
    let mut s = session();
    s.clipboard_metafile = true;
    s.clipboard.nodes = vec![Node::path(NodeId(1), PathData::from_bezpath(&line), Appearance::default())];
    assert!(s.clipboard_flavour_types().contains(&AICB));
    let data = s.clipboard.flavour_data(AICB, || None).data.unwrap();
    let doc = vectorcraft_eps::import(&data).unwrap().document;
    let path = doc.layers[0].children().unwrap()[0].path_data().unwrap();
    let sp = &path.subpaths[0];
    assert!(!sp.closed && sp.anchors.len() == 2);
    assert!((sp.anchors[1].p.x - sp.anchors[0].p.x - 72.0).abs() < 0.001);
}

#[test]
fn ai3_clipboard_omits_the_whole_format_for_mixed_or_transparent_art() {
    let mut s = session();
    s.clipboard_metafile = true;
    copy_red_square(&mut s);
    assert!(s.clipboard_flavour_types().contains(&AICB));
    let square = s.clipboard.nodes[0].clone();
    copy_text(&mut s, &["Type"]);
    s.clipboard.nodes.push(square.clone());
    assert!(!s.clipboard_flavour_types().contains(&AICB));
    assert!(s.clipboard.flavour_data(AICB, || None).data.is_none());
    s.clipboard.nodes[0] = vectorcraft_doc::Node { opacity: 0.5, ..square };
    assert!(!s.clipboard_flavour_types().contains(&AICB));
    assert!(s.clipboard_flavour_types().contains(&SVG));
}

/// A format listed by clipboard.flavours must also render, and vice versa.
fn legacy_paths_offered(clip: &crate::cmd::clipboard::Clipboard) -> bool {
    let advertised = clip.flavour_types(false, false, true).contains(&AICB);
    assert_eq!(advertised, clip.flavour_data(AICB, || None).data.is_some());
    advertised
}

#[test]
fn ai3_clipboard_does_not_turn_a_compound_shape_into_painted_members() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::{Appearance, Node, NodeId, ShapeMode};

    let square = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), Appearance::default_art());
    let mut hole = Node::path(NodeId(2), shapes::ellipse(Rect::new(10.0, 10.0, 30.0, 30.0)), Appearance::default_art());
    hole.extras_mut().shape_mode = ShapeMode::Subtract;
    let mut clip = crate::cmd::clipboard::Clipboard::default();
    clip.nodes.push(Node::group(NodeId(3), vec![square.into(), hole.into()]));
    assert!(legacy_paths_offered(&clip));
    clip.nodes[0].extras_mut().compound_shape = true;
    assert!(!legacy_paths_offered(&clip));
}

#[test]
fn ai3_clipboard_checks_only_the_spot_names_the_writer_uses() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint, Swatch};
    use vectorcraft_doc::{Appearance, Node, NodeId};

    let mut clip = crate::cmd::clipboard::Clipboard::default();
    let color = Color::lab(50.0, 65.0, 35.0);
    let spot = |name: &str| Swatch { name: name.into(), paint: Paint::solid(color), spot: true, global: true };
    clip.swatches.extend([spot("赤"), spot("Rosé")]);
    let linked = |name: &str| Paint::Solid { color, swatch: Some(name.into()), tint: 1.0 };
    let path = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0));
    clip.nodes.push(Node::path(NodeId(1), path, Appearance::basic(linked("Rosé"), Paint::None, 1.0)));
    assert!(legacy_paths_offered(&clip), "an unrelated swatch cannot veto a representable spot");
    let data = clip.flavour_data(AICB, || None).data.unwrap();
    let doc = vectorcraft_eps::import(&data).unwrap().document;
    assert!(doc.swatch("Rosé").is_some_and(|s| s.spot));
    for (fill, stroke) in [(linked("赤"), Paint::None), (Paint::None, linked("赤"))] {
        clip.nodes[0].appearance = Appearance::basic(fill, stroke, 1.0).into();
        assert!(!legacy_paths_offered(&clip));
    }
    // A named process ink writes just the colour, without the swatch's name.
    clip.swatches[0].spot = false;
    clip.swatches[0].paint = Paint::solid(Color::BLACK);
    let process = Paint::Solid { color: Color::BLACK, swatch: Some("赤".into()), tint: 1.0 };
    clip.nodes[0].appearance = Appearance::basic(process, Paint::None, 1.0).into();
    assert!(legacy_paths_offered(&clip));
}

/// The paths for older apps hold a Lab spot ink as the document it was copied from shows it: from its
/// Lab values or its CMYK equivalent, separated by the profile of that document.
#[test]
fn ai3_clipboard_uses_the_source_spot_color_setting() {
    use crate::cmd::clipboard::Clipboard;
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint, Swatch, cms};
    use vectorcraft_doc::{Appearance, ColorMode, Node, NodeId};

    let copy = |color, spot_use_lab| {
        let swatch = Swatch { name: "Ink".into(), paint: Paint::solid(color), spot: true, global: true };
        let fill = Paint::Solid { color, swatch: Some(swatch.name.clone()), tint: 1.0 };
        let path = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0));
        let mut clip = Clipboard::default();
        clip.nodes.push(Node::path(NodeId(1), path, Appearance::basic(fill, Paint::None, 1.0)));
        clip.swatches.push(swatch);
        clip.source_settings.color_mode = ColorMode::Rgb;
        clip.source_settings.spot_use_lab = spot_use_lab;
        clip
    };
    let write = |clip: &Clipboard| clip.flavour_data(AICB, || None).data.unwrap();
    let active = cms::active();
    let lab = Color::lab(60.0, 20.0, -30.0);
    let cmyk = active.convert(&lab, cms::Model::Cmyk, active.settings().intent);
    let written_as_cmyk = write(&copy(lab, false));
    assert_ne!(written_as_cmyk, write(&copy(lab, true)));
    assert_eq!(written_as_cmyk, write(&copy(cmyk, true)));

    let written_with = |profile: &str| {
        let mut clip = copy(lab, false);
        clip.source_profiles = Some([cms::SRGB.into(), profile.into()]);
        write(&clip)
    };
    assert_ne!(written_with(cms::FOGRA51_CMYK), written_with(cms::GENERIC_CMYK), "the profile of the copy separates the ink");
}

#[test]
fn ai3_clipboard_refuses_process_lab_and_registration_on_either_paint() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node, NodeId};

    let mut clip = crate::cmd::clipboard::Clipboard::default();
    let path = shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0));
    clip.nodes.push(Node::path(NodeId(1), path, Appearance::default_art()));
    assert!(legacy_paths_offered(&clip));
    for paint in [Paint::solid(Color::lab(42.0, 12.0, 7.0)), Paint::registration()] {
        for (fill, stroke) in [(paint.clone(), Paint::None), (Paint::None, paint)] {
            clip.nodes[0].appearance = Appearance::basic(fill, stroke, 2.0).into();
            assert!(!legacy_paths_offered(&clip));
        }
    }
}

/// A PNG of `side` × `side` noise pixels: noise keeps it about `side² × 3` bytes, as a photo.
fn noise_png(side: u32) -> Vec<u8> {
    let mut x: u32 = 0x9e37_79b9;
    let px = (0..side * side * 3)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 24) as u8
        })
        .collect();
    let mut out = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbImage::from_raw(side, side, px).unwrap()).into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| out.extend_from_slice(&__b))
    }
    .unwrap();
    out
}

/// #2213: a placed photo in the plain-text flavour made every paste read megabytes of SVG back
/// through the system clipboard. Past 1 MiB of embedded images the SVG goes out under its own type
/// and the PNG only; a small picture, vector art of any size and type keep their text.
#[test]
fn a_copy_with_a_large_image_offers_no_svg_text() {
    let mut s = session();
    let mimes = |s: &Session| s.clipboard_flavours().iter().map(|f| f.mime).collect::<Vec<_>>();
    for (side, text) in [(700, false), (64, true)] {
        let png = noise_png(side);
        assert_eq!(png.len() > 1 << 20, !text, "{} bytes", png.len());
        run(&mut s, "clipboard.importImage", json!({"dataBase64": vectorcraft_format::base64_encode(&png)}));
        run(&mut s, "edit.paste", json!({}));
        run(&mut s, "edit.copy", json!({}));
        let want: &[&str] = if text { &[SVG, PDF, PNG, TEXT] } else { &[SVG, PDF, PNG] };
        assert_eq!(mimes(&s), want, "{side} px");
        assert_eq!(run(&mut s, "clipboard.flavours", json!({}))["flavours"], json!(want), "{side} px");
        // The SVG still embeds the picture, for apps that read it.
        let svg = s.clipboard_flavours().into_iter().find(|f| f.mime == SVG).unwrap();
        assert!(String::from_utf8_lossy(&svg.data).contains("data:image/png;base64,"));
        run(&mut s, "edit.clear", json!({}));
    }
    // An effect drawn as pixels puts an image in the markup that the document doesn't hold: at a
    // high resolution it counts the same.
    for (ppi, text) in [(300, false), (72, true)] {
        let mut e = Session::new();
        run(&mut e, "file.new", json!({"width": 400, "height": 300, "rasterEffectsPpi": ppi}));
        let png = vectorcraft_format::base64_encode(&noise_png(300));
        run(&mut e, "clipboard.importImage", json!({"dataBase64": png}));
        run(&mut e, "edit.paste", json!({}));
        run(&mut e, "effect.apply", json!({"effect": "sharpen.unsharpMask"}));
        run(&mut e, "edit.copy", json!({}));
        let svg = e.clipboard_svg().unwrap();
        assert_eq!(svg.len() > 1_500_000, !text, "{ppi} ppi: {} bytes of SVG", svg.len());
        let made = mimes(&e);
        assert_eq!(made.contains(&TEXT), text, "{ppi} ppi");
        assert_eq!(run(&mut e, "clipboard.flavours", json!({}))["flavours"], json!(made), "{ppi} ppi");
    }
    // Vector art of more than 1 MiB of SVG keeps its text: only embedded images count.
    let rects: String =
        (0..30_000).map(|i| format!(r##"<rect x="{}.25" y="{}.75" width="3.5" height="3.5" fill="#{:06x}"/>"##, i % 400, i / 100, i * 977)).collect();
    run(&mut s, "clipboard.importSvg", json!({"svg": format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300">{rects}</svg>"#)}));
    run(&mut s, "edit.paste", json!({}));
    run(&mut s, "edit.copy", json!({}));
    let f = s.clipboard_flavours();
    let last = f.last().expect("a format");
    assert!(last.mime == TEXT && last.data.len() > 1 << 20, "{} bytes of {}", last.data.len(), last.mime);
}

/// A linked photo that the clipboard holds only as a preview: the clipboard's SVG embeds the photo
/// read from its file, as an SVG export does, and stays out of the plain text for its size. Without
/// the file the SVG holds the preview and says so.
#[test]
fn the_clipboard_svg_reads_a_linked_photo_shown_as_its_preview() {
    use crate::tests_links::{Folder, open, place, save, write};

    let dir = Folder::new("clip-svg-preview");
    let (photo, saved) = (dir.file("photo.png"), dir.file("poster.vectorcraft"));
    let png = noise_png(700);
    assert!(png.len() > 1 << 20, "{} bytes", png.len());
    write(&photo, &png);
    let mut s = session();
    let id = place(&mut s, &photo);
    save(&mut s, &saved);
    std::fs::remove_file(&photo).unwrap();
    open(&mut s, &saved);
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "edit.copy", json!({}));
    assert_eq!(s.clipboard.images.values().map(|b| b.is_proxy()).collect::<Vec<_>>(), [true]);

    let shown = run(&mut s, "clipboard.exportSvg", json!({}));
    let warnings = shown["warnings"].as_array().unwrap();
    assert!(warnings.len() == 1 && warnings[0].as_str().unwrap().contains("1 linked image output as its preview"), "{warnings:?}");
    assert!(shown["svg"].as_str().unwrap().len() < 1 << 20, "the preview is small");
    let mimes = |s: &Session| s.clipboard.flavours(true, false, false).iter().map(|f| f.mime).collect::<Vec<_>>();
    assert_eq!(mimes(&s), [SVG, PNG, TEXT]);

    write(&photo, &png);
    let read = run(&mut s, "clipboard.exportSvg", json!({}));
    assert_eq!(read["warnings"], json!([]));
    assert!(read["svg"].as_str().unwrap().len() > 1 << 20, "the photo from its file");
    assert_eq!(mimes(&s), [SVG, PNG]);
}

/// A copy made under read roots that leave out a linked photo's file: the SVG, PDF and PNG made from
/// it later, outside those roots, hold the preview.
#[test]
fn clipboard_encoders_keep_the_read_scope_of_a_copy() {
    use crate::file_access::{AutomationRoots, confine};
    use crate::tests_links::{Folder, open, place, save, write};

    let dir = Folder::new("clip-preview-read-scope");
    let (photo, saved) = (dir.file("photo.png"), dir.file("poster.vectorcraft"));
    let png = noise_png(700);
    write(&photo, &png);
    let mut s = session();
    let id = place(&mut s, &photo);
    save(&mut s, &saved);
    std::fs::remove_file(&photo).unwrap();
    open(&mut s, &saved);
    write(&photo, &png);
    run(&mut s, "select.set", json!({"ids": [id.0]}));

    confine(Some(&AutomationRoots::none()), || run(&mut s, "edit.copy", json!({})));
    assert_eq!(s.clipboard.images.values().map(|b| b.is_proxy()).collect::<Vec<_>>(), [true]);
    let confined = s.clipboard.clone();
    run(&mut s, "edit.copy", json!({}));

    for (clip, preview) in [(&confined, true), (&s.clipboard, false)] {
        let (svg, svg_warnings) = clip.svg_with_warnings().unwrap().unwrap();
        let (_, pdf_warnings) = clip.pdf().unwrap().unwrap();
        let (_, _, _, png_warnings) = clip.png(1.0).unwrap().unwrap();
        for (format, warnings) in [(SVG, svg_warnings), (PDF, pdf_warnings), (PNG, png_warnings)] {
            assert_eq!(warnings.iter().any(|w| w.contains("1 linked image output as its preview")), preview, "{format}: {warnings:?}");
        }
        assert_eq!(svg.len() < 1 << 20, preview, "{} bytes of SVG", svg.len());
    }
}

/// A document and its linked photo moved to another folder together: every format of the clipboard
/// holds the photo found by its relative path from where the document was at Copy, also after the
/// document is closed. For a caller that may not read that folder they hold the preview, with its note.
#[test]
fn clipboard_formats_find_a_linked_photo_by_its_relative_path() {
    use crate::file_access::{AutomationRoots, confine};
    use crate::tests_links::{Folder, open, place, save, write};

    let dir = Folder::new("clip-relative-link");
    let (photo, saved) = (dir.file("before/photo.png"), dir.file("before/poster.vectorcraft"));
    let (moved_photo, moved) = (dir.file("after/photo.png"), dir.file("after/poster.vectorcraft"));
    let png = noise_png(701);
    write(&photo, &png);
    let mut s = session();
    let id = place(&mut s, &photo);
    save(&mut s, &saved);
    write(&moved, &std::fs::read(&saved).unwrap());
    std::fs::remove_file(&photo).unwrap();
    // Opened before its photo is there, so the document has the preview only.
    open(&mut s, &moved);
    write(&moved_photo, &png);
    run(&mut s, "select.set", json!({"ids": [id.0]}));
    run(&mut s, "edit.copy", json!({}));
    assert_eq!(s.clipboard.images.values().map(|b| b.is_proxy()).collect::<Vec<_>>(), [true]);

    let check = |clip: &crate::cmd::clipboard::Clipboard, preview: bool, state: &str| {
        let (svg, svg_warnings) = clip.svg_with_warnings().unwrap().unwrap();
        let (pdf, pdf_warnings) = clip.pdf().unwrap().unwrap();
        let (_, _, _, png_warnings) = clip.png(1.0).unwrap().unwrap();
        let emf_warnings = clip.emf().unwrap().unwrap().warnings;
        for (format, warnings) in [(SVG, svg_warnings), (PDF, pdf_warnings), (PNG, png_warnings), (EMF, emf_warnings)] {
            let noted = warnings.iter().filter(|w| w.contains("1 linked image output as its preview")).count();
            assert_eq!(noted, usize::from(preview), "{state}, {format}: {warnings:?}");
        }
        assert_eq!(svg.len() < 1 << 20, preview, "{state}: {} bytes of SVG", svg.len());
        let mut widths = vec![];
        vectorcraft_pdf::import(&pdf).unwrap().visit_images(|_, image| widths.push(image.width));
        assert_eq!(widths.iter().any(|w| *w > vectorcraft_doc::links::PROXY_SIZE), !preview, "{state}: {widths:?}");
    };
    confine(Some(&AutomationRoots::none()), || check(&s.clipboard, true, "outside the read roots"));
    check(&s.clipboard, false, "open");
    run(&mut s, "file.close", json!({}));
    check(&s.clipboard, false, "closed");
}

/// The clipboard's notes count the previews its formats draw: a hidden linked photo in a copied
/// group whose file is missing gives none, and the same photo shown gives one.
#[test]
fn clipboard_formats_note_a_missing_photo_only_when_it_shows() {
    use crate::tests_links::{Folder, RED, open, place, png, save, write};

    let dir = Folder::new("clip-hidden-link");
    let (photo, saved) = (dir.file("photo.png"), dir.file("poster.vectorcraft"));
    write(&photo, &png(310, 150, RED));
    let mut s = session();
    let image = place(&mut s, &photo);
    let r = run(&mut s, "shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 20}));
    run(&mut s, "select.set", json!({"ids": [image.0, r["id"].clone()]}));
    let group = run(&mut s, "object.group", json!({}))["id"].clone();
    save(&mut s, &saved);
    std::fs::remove_file(&photo).unwrap();
    open(&mut s, &saved);
    for shown in [true, false] {
        if !shown {
            run(&mut s, "object.hide", json!({"ids": [image.0]}));
        }
        run(&mut s, "select.set", json!({"ids": [group]}));
        run(&mut s, "edit.copy", json!({}));
        let clip = &s.clipboard;
        let formats = [
            (SVG, clip.svg_with_warnings().unwrap().unwrap().1),
            (PDF, clip.pdf().unwrap().unwrap().1),
            (PNG, clip.png(1.0).unwrap().unwrap().3),
            (EMF, clip.emf().unwrap().unwrap().warnings),
        ];
        for (format, warnings) in formats {
            let noted = warnings.iter().filter(|w| w.contains("output as its preview")).count();
            assert_eq!(noted, usize::from(shown), "{format}, shown {shown}: {warnings:?}");
        }
    }
}

/// The Type tool pastes the text it copied with its formatting, unless pasted text is kept plain.
fn paste_copied_range(plain: bool) -> f64 {
    let mut s = session();
    let v = ViewInfo::default();
    let id = run(&mut s, "text.create", json!({"x": 100, "y": 100, "text": "Big small", "size": 10}))["id"].clone();
    run(&mut s, "text.setRangeStyle", json!({"id": id, "start": 0, "end": 3, "size": 40}));
    if plain {
        run(&mut s, "prefs.set", json!({"key": "pasteTextFormatting", "value": "plain"}));
    }
    s.select_tool("type", v).unwrap();
    let NodeKind::Text(t) = &s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind else { panic!() };
    let at = t.xf * Point::new(30.0, -3.0);
    for k in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(k, at.x, at.y), v).unwrap();
    }
    s.set_tool_option("select", &json!({"start": 0, "end": 3}));
    let r = run(&mut s, "text.getRange", json!({"id": id, "start": 0, "end": 3}));
    s.set_tool_option("copy", &r["runs"]);
    s.tool_key(ToolKey::End, Mods::default(), v).unwrap();
    s.tool_text("Big", v).unwrap();
    s.tool_key(ToolKey::Escape, Mods::default(), v).unwrap();
    let n = s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().clone();
    let t = text_of(&n);
    assert_eq!(t.plain_text(), "Big smallBig");
    t.runs.last().unwrap().style.size
}

#[test]
fn keep_plain_text_preference_drops_pasted_formatting() {
    assert_eq!(paste_copied_range(false), 40.0, "Keep Formatting");
    assert_eq!(paste_copied_range(true), 10.0, "Keep Plain Text");
}

/// #7975: pasted plain text is new type, filled as [Normal Character Style] is, not with the
/// current fill.
#[test]
fn pasted_plain_text_takes_the_normal_character_style_fill() {
    use vectorcraft_color::{Color, Paint};
    let mut s = session();
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "clipboard.importText", json!({"text": "Plain"}));
    run(&mut s, "edit.paste", json!({"center": [200, 150]}));
    assert_eq!(text_of(&pasted(&s)[0]).runs[0].style.fill, Paint::solid(Color::BLACK));
    let blue = Paint::solid(Color::rgb(0.0, 0.0, 1.0));
    let attrs = crate::cmd::textstyles::char_attrs(&vectorcraft_doc::CharStyle { fill: blue.clone(), ..Default::default() });
    run(&mut s, "charStyle.setAttrs", json!({"name": "[Normal Character Style]", "attrs": {"fill": attrs["fill"]}}));
    run(&mut s, "clipboard.importText", json!({"text": "Plain"}));
    run(&mut s, "edit.paste", json!({"center": [200, 150]}));
    assert_eq!(text_of(&pasted(&s)[0]).runs[0].style.fill, blue);
}

/// A separated raster carries its spot ink through paste and swatch conflicts.
#[test]
fn separated_raster_pastes_its_spot_plate_and_renames_conflicts() {
    use vectorcraft_doc::separated::{InkPlate, Separated};
    use vectorcraft_doc::{ImageBlob, ImageObject, Node};

    let separated = Separated::new(
        2,
        1,
        vec![
            InkPlate { name: "Black".into(), cmyk: [0.0, 0.0, 0.0, 1.0], data: vec![64, 192] },
            InkPlate { name: "SpotRed".into(), cmyk: [0.0, 1.0, 1.0, 0.0], data: vec![128, 32] },
        ],
    )
    .unwrap();
    let blob = ImageBlob::separated_tiff(&separated, None, &[]).unwrap();
    for conflict in ["blank", "add", "merge", "process"] {
        let mut s = session();
        run(&mut s, "swatch.new", json!({"name": "SpotRed", "color": "#ff0000", "global": true, "spot": true}));
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let id = doc.alloc_id();
        let layer = doc.default_layer().unwrap();
        let key = "ink".to_owned();
        doc.images.insert(key.clone(), blob.clone());
        let node = Node::new(
            id,
            NodeKind::Image(Box::new(ImageObject {
                key,
                width: 2,
                height: 1,
                xf: craft_geom::Affine::scale_non_uniform(40.0, 10.0),
                link: None,
                placement: Default::default(),
                pixels: None,
            })),
        );
        doc.insert(Some(layer), 0, node).unwrap();
        run(&mut s, "select.set", json!({"ids": [id.0]}));
        run(&mut s, "edit.copy", json!({}));
        run(&mut s, "file.new", json!({"width": 100, "height": 100}));
        if conflict != "blank" {
            run(&mut s, "swatch.new", json!({"name": "SpotRed", "color": "#0000ff", "global": true, "spot": conflict != "process"}));
        }
        let choice = match conflict {
            "blank" => json!({}),
            "process" => json!({"swatchConflict": "merge"}),
            choice => json!({"swatchConflict": choice}),
        };
        let paste = run(&mut s, "edit.paste", choice);
        if conflict == "process" {
            assert!(paste["warnings"][0].as_str().unwrap().contains("process swatch"), "{paste}");
        }
        let d = &s.doc().unwrap().doc;
        let mut names = Vec::new();
        d.walk(|n| {
            if let NodeKind::Image(im) = &n.kind {
                let separated = d.images[&im.key].separated().expect("native separated raster survives paste");
                assert_eq!(separated.plates[0].data, [64, 192]);
                assert_eq!(separated.plates[1].data, [128, 32]);
                let name = &separated.plates[1].name;
                assert_eq!(d.swatch(name).unwrap().spot, conflict != "process", "{conflict}: {name}");
                assert_eq!(vectorcraft_doc::inks::plates(d).iter().any(|p| p.spot && p.name == *name), conflict != "process");
                assert_eq!(name == "SpotRed", conflict != "add", "{conflict}");
                names.push(name.clone());
            }
        });
        assert_eq!(names.len(), 1, "{conflict}");
        if conflict == "process" {
            continue;
        }
        // Copying the pasted image again follows the rewritten dependency too.
        run(&mut s, "edit.copy", json!({}));
        run(&mut s, "file.new", json!({"width": 100, "height": 100}));
        run(&mut s, "edit.paste", json!({}));
        let d = &s.doc().unwrap().doc;
        assert!(d.swatch(&names[0]).is_some_and(|s| s.spot));
    }
}
