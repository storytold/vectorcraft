//! Reading Photoshop documents (#918): the merged image of every colour mode, depth and
//! compression, PSB files, transparency, the resolution, the clipping path, and damaged files
//! refused without a panic.

use super::psdread::{clipping_path, decode};
use super::*;
use serde_json::{Value, json};
use vectorcraft_doc::{Document, ImageBlob, NodeId, NodeKind};

include!("../../tests/support/cmd/fileio/tests_psdread.rs");
include!("../../tests/support/cmd/fileio/tests_psdread_import.rs");

#[test]
fn multichannel_files_open_and_place_as_their_merged_image() {
    let res = [&144u32.to_be_bytes()[2..], &[0, 0, 0, 1, 0, 1], &144u32.to_be_bytes()[2..], &[0, 0, 0, 1, 0, 1]].concat();
    let resources = [display_info(&[CYAN, MAGENTA]), resource(1005, b"", &res)].concat();
    // A negative layer count means transparency in the modes that have it.
    let f = psd(1, 2, (2, 1), 8, 7, &[], &resources, &layer_count(-1, false), &raw(&[&[0, 255], &[255, 0]]));
    let params = json!({"name": "inks.psd", "dataBase64": vectorcraft_format::base64_encode(&f)});
    let check = |doc: &Document, id: NodeId| {
        let NodeKind::Image(im) = &doc.node(id).unwrap().kind else { panic!("the merged image") };
        let decoded = craft_image_codecs::decode(&doc.images.get(&im.key).unwrap().bytes).unwrap().to_rgba8();
        assert_eq!(decoded.as_chunks::<4>().0, [[0, 255, 255, 255], [255, 0, 255, 255]]);
    };
    let mut s = Session::new();
    assert_eq!(s.execute("document.psdInfo", &params).unwrap()["layers"], 0);
    // Opening and placing say that the plates are gone.
    let note = json!([super::psdread::MULTICHANNEL_NOTE]);
    for layers in [false, true] {
        let r = s.execute("document.open", &merge(params.clone(), json!({"layers": layers}))).unwrap();
        assert_eq!(r["warnings"], note, "layers {layers}: {r}");
        let doc = &s.doc().unwrap().doc;
        check(doc, doc.layers[0].children().unwrap()[0].id);
    }
    s.execute("file.new", &json!({"width": 40, "height": 20})).unwrap();
    for layers in [false, true] {
        let r = s.execute("file.place", &merge(params.clone(), json!({"layers": layers}))).unwrap();
        assert_eq!((r["width"].as_f64(), r["height"].as_f64()), (Some(1.0), Some(0.5)), "2 × 1 pixels at 144 ppi: {r}");
        assert_eq!(r["warnings"], note, "layers {layers}: {r}");
        check(&s.doc().unwrap().doc, NodeId(r["ids"][0].as_u64().unwrap()));
    }
    // Writing over the file it was opened from needs `acknowledgeLoss`.
    let path = std::env::temp_dir().join(format!("vc-multichannel-{}.psd", std::process::id()));
    let f = multichannel(&display_info(&[CYAN, MAGENTA]), &[&[0, 255], &[255, 0]]);
    std::fs::write(&path, &f).unwrap();
    s.execute("document.open", &json!({"path": path.to_string_lossy()})).unwrap();
    let over = json!({"path": path.to_string_lossy(), "format": "psd"});
    let e = s.execute("document.export", &over).unwrap_err().to_string();
    assert!(e.contains("acknowledgeLoss"), "{e}");
    assert_eq!(std::fs::read(&path).unwrap(), f);
    s.execute("document.export", &merge(over, json!({"acknowledgeLoss": true}))).unwrap();
    std::fs::remove_file(path).unwrap();
}

#[test]
fn named_multichannel_printing_channels_survive_open_place_and_pdf_export() {
    let dir = vectorcraft_testkit::TempDir::new("psd-multichannel-spots");
    let names = ["Cyan", "Selection", "Blue Ink"];
    let display = display_info(&[(2, [0, FULL, FULL, FULL], 0, 2), (0, [0; 4], 0, 1), (0, [0, 0, FULL, 0], 0, 2)]);
    let legacy = resource(1006, b"", b"\x04Cyan\x09Selection\x08Blue Ink");
    let mut unicode = Vec::new();
    for name in names {
        let units: Vec<u16> = name.encode_utf16().collect();
        unicode.extend((units.len() as u32).to_be_bytes());
        unicode.extend(units.into_iter().flat_map(u16::to_be_bytes));
    }
    for (label, names) in [("pascal", legacy), ("unicode", resource(1045, b"", &unicode))] {
        let f = multichannel(&[display.clone(), names].concat(), &[&[0, 255], &[0, 0], &[255, 64]]);
        let path = write_file(&dir, &format!("{label}.psd"), &f);
        let mut s = Session::new();
        let note = s.execute("document.open", &json!({"path": path, "layers": false})).unwrap();
        assert_eq!(note["warnings"], json!([]));
        let check = |s: &Session| {
            let d = &s.doc().unwrap().doc;
            let image = d.images.values().find_map(|im| im.separated()).unwrap();
            assert_eq!(image.coverage("Cyan", &|_| true), [255, 0]);
            assert_eq!(image.coverage("Blue Ink", &|_| true), [0, 191]);
            assert_eq!(image.spots().map(|ink| ink.name.as_str()).collect::<Vec<_>>(), ["Blue Ink"]);
        };
        check(&s);
        let pdf = exported(&mut s, json!({"format":"pdf", "preserveEditing":false}));
        let imported = vectorcraft_pdf::import(&pdf).unwrap();
        let spots: Vec<_> = imported.swatches_iter().filter(|s| s.spot).map(|s| s.name.as_str()).collect();
        assert_eq!(spots, ["Blue Ink"]);
        s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let placed = s.execute("file.place", &json!({"path": path, "link": true})).unwrap();
        assert_eq!(placed["linked"], true);
        assert_eq!(placed["warnings"], json!([]));
        check(&s);
    }
}

#[test]
fn cmyk_psd_links_keep_inks_profile_resolution_and_clipping() {
    let profile = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::GENERIC_CMYK).unwrap();
    let mut res = Vec::new();
    res.extend((144u32 << 16).to_be_bytes());
    res.extend([0, 1, 0, 1]);
    res.extend((144u32 << 16).to_be_bytes());
    res.extend([0, 1, 0, 1]);
    let make = |clip: &[u8], ink: u8| {
        let resources = [resource(1039, b"", &profile), resource(1005, b"", &res), clip.to_vec()].concat();
        psd(1, 4, (2, 1), 8, 4, &[], &resources, &[], &raw(&[&[255 - ink; 2], &[127; 2], &[63; 2], &[223; 2]]))
    };
    let dir = vectorcraft_testkit::TempDir::new("psd-cmyk-links");
    let cut = write_file(&dir, "cut.psd", &make(&triangle_resources(), 64));
    let square = write_file(&dir, "square.psd", &make(&square_resources(), 96));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 20, "height": 10, "colorMode": "cmyk"})).unwrap();
    assert_eq!(s.execute("file.place.info", &json!({"path": cut})).unwrap()["colorMode"], "CMYK");
    let r = s.execute("file.place", &json!({"path": cut, "at": [0.5, 0.25]})).unwrap();
    let group = NodeId(r["ids"][0].as_u64().unwrap());
    let id = r["image"].as_u64().unwrap();
    assert_eq!(r["width"], 1.0);
    assert_eq!(r["height"], 0.5);
    let check = |s: &mut Session, ink, linked| {
        let info = s.execute("links.info", &json!({"id": id})).unwrap();
        assert_eq!(info["colorMode"], "CMYK");
        assert_eq!(info["linked"], linked);
        assert_eq!(info["ppi"], json!([144.0, 144.0]));
        let d = &s.doc().unwrap().doc;
        let NodeKind::Image(im) = &d.node(NodeId(id)).unwrap().kind else { panic!("placed image") };
        let blob = d.images.get(&im.key).unwrap();
        assert_eq!(blob.cmyk().unwrap().data, [ink, 128, 192, 32, ink, 128, 192, 32]);
        assert_eq!(blob.cmyk_icc_profile().as_deref(), Some(profile.as_ref()));
        assert_eq!(
            super::load::image_clip(blob),
            Some(clipping_path(&make(&if ink == 64 { triangle_resources() } else { square_resources() }, ink)).unwrap())
        );
    };
    check(&mut s, 64, true);
    let triangle = clip_group(&s.doc().unwrap().doc, group);
    s.execute("links.relink", &json!({"ids": [id], "path": square})).unwrap();
    check(&mut s, 96, true);
    assert_ne!(clip_group(&s.doc().unwrap().doc, group).0, triangle.0);
    std::fs::write(&square, make(&triangle_resources(), 64)).unwrap();
    s.execute("links.update", &json!({"ids": [id]})).unwrap();
    check(&mut s, 64, true);
    assert_eq!(clip_group(&s.doc().unwrap().doc, group), triangle);
    s.execute("links.embed", &json!({"ids": [id]})).unwrap();
    check(&mut s, 64, false);
}

#[test]
fn psd_exports_open_and_place_again() {
    let mut s = art();
    let png = craft_image_codecs::decode(&exported(&mut s, json!({"format": "png"})))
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
    for (options, what) in [(json!({}), "layered RGB"), (json!({"layers": false}), "flat RGB"), (json!({"colorModel": "gray"}), "grey")] {
        let f = exported(&mut s, merge(json!({"format": "psd"}), options));
        let back = decode(&f, 1 << 30, naive).unwrap();
        assert_eq!(back.dimensions(), png.dimensions(), "{what}");
        let (red, clear, blue) = (back.get_pixel(10, 20).0, back.get_pixel(35, 20).0, back.get_pixel(50, 20).0);
        if what == "layered RGB" {
            assert_eq!((red, clear[3]), ([255, 0, 0, 255], 0), "{what}");
            assert!(blue[2] >= 250 && blue[0] <= 3 && (blue[3] as i32 - png.get_pixel(50, 20).0[3] as i32).abs() <= 1, "{what}: {blue:?}");
        } else if what == "flat RGB" {
            assert_eq!((red, clear), ([255, 0, 0, 255], [255, 255, 255, 255]), "{what}: flat files are on white");
        } else {
            assert!(red[0] == red[1] && red[3] == 255, "{what}: {red:?}");
        }
        // Open and Place take it by its content, whatever its name.
        let r = s.execute("document.open", &json!({"name": "back.bin", "dataBase64": vectorcraft_format::base64_encode(&f)})).unwrap();
        assert_eq!(r["format"], "psd", "{what}");
        let d = &s.doc().unwrap().doc;
        assert!((d.artboards[0].rect.width() - 60.0).abs() < 1e-6, "{what}");
    }
    let r = s.execute("document.formats", &json!({})).unwrap();
    assert!(r["readable"].as_array().unwrap().iter().any(|v| v == "psd"));
    assert!(PLACE_EXTS.contains(&"psd") && PLACE_EXTS.contains(&"psb") && OPEN_EXTS.contains(&"psb"));
}

/// A 100 × 50 pixel PSD document that names a triangle as its clipping path.
pub(crate) fn clipped_psd() -> Vec<u8> {
    red_psd(&triangle_resources())
}

/// `parent` puts the clip group a PSD file comes in as, whole, on top of the layer or group it
/// names, whatever the current layer; one that takes no art, and `parent` with `replace` or
/// `template`, are refused with nothing changed.
#[test]
fn place_with_parent_puts_a_clipped_psd_whole_in_the_layer_or_group() {
    let data = vectorcraft_format::base64_encode(&clipped_psd());
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let layer = s.doc().unwrap().doc.layers[0].id;
    let made = |v: Value| NodeId(v["id"].as_u64().unwrap());
    let rect = made(s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap());
    let group = made(s.execute("object.newGroup", &json!({"parent": layer.0})).unwrap());
    let other = made(s.execute("layer.new", &json!({})).unwrap());
    for parent in [group, layer] {
        let r = s.execute("file.place", &json!({"name": "cut.psd", "dataBase64": data, "parent": parent.0})).unwrap();
        let id = NodeId(r["ids"][0].as_u64().unwrap());
        let d = &s.doc().unwrap().doc;
        assert_eq!(r["image"], clip_group(d, id).2.0, "{r}");
        assert_eq!(d.node(parent).unwrap().children().unwrap().last().unwrap().id, id);
        assert_eq!(d.node(other).unwrap().children().unwrap().len(), 0);
    }
    let layers = |s: &Session| format!("{:?}", s.doc().unwrap().doc.layers);
    s.execute("layer.setProps", &json!({"id": other.0, "locked": true})).unwrap();
    s.execute("select.set", &json!({"ids": [rect.0]})).unwrap();
    let before = layers(&s);
    for (more, says) in [
        (json!({"parent": rect.0}), "is not a layer or group"),
        (json!({"parent": 999_999}), "no layer or group 999999"),
        (json!({"parent": "x"}), "`parent` must be a whole number"),
        (json!({"parent": other.0}), "the layer or group is hidden or locked"),
        (json!({"parent": layer.0, "replace": true}), "drop parent"),
        (json!({"parent": layer.0, "template": true}), "drop parent"),
    ] {
        let e = s.execute("file.place", &merge(json!({"name": "cut.psd", "dataBase64": data}), more.clone())).unwrap_err().to_string();
        assert!(e.contains(says), "{more}: {e}");
        assert_eq!(layers(&s), before, "{more}");
    }
}

/// `file.place` with `parent` refuses an image that would go first in an ordinary group named as a
/// tracing, which would make the group one. A clip group goes in, and then so does the image.
#[test]
fn place_with_parent_never_makes_a_group_a_tracing() {
    let plain = vectorcraft_format::base64_encode(&red_psd(&[]));
    let clipped = vectorcraft_format::base64_encode(&clipped_psd());
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let group = NodeId(s.execute("object.newGroup", &json!({})).unwrap()["id"].as_u64().unwrap());
    s.execute("object.setProps", &json!({"ids": [group.0], "name": crate::cmd::TRACE_NAME})).unwrap();
    let state = |s: &Session| {
        let st = s.doc().unwrap();
        (format!("{:?}", st.doc.layers), st.history.undo.len())
    };
    let before = state(&s);
    let e = s.execute("file.place", &json!({"name": "plain.psd", "dataBase64": plain, "parent": group.0})).unwrap_err().to_string();
    assert!(e.contains("Only Image Trace can make a tracing"), "{e}");
    assert_eq!(state(&s), before);
    for (name, data) in [("cut.psd", &clipped), ("plain.psd", &plain)] {
        let r = s.execute("file.place", &json!({"name": name, "dataBase64": data, "parent": group.0})).unwrap();
        let g = s.doc().unwrap().doc.node(group).unwrap();
        assert_eq!(g.children().unwrap().last().unwrap().id.0, r["ids"][0], "{name}");
        assert!(!crate::cmd::is_trace_group(g), "{name}");
    }
}

#[test]
fn the_clipping_path_clips_the_merged_image_on_place_and_open() {
    let f = red_psd(&triangle_resources());
    let triangle = vec![[50.0, 0.0], [100.0, 50.0], [0.0, 50.0]];
    let data = vectorcraft_format::base64_encode(&f);
    // Place: one clip group of the named path, not the other, at 100 % (72 ppi: a pixel a point).
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    let r = s.execute("file.place", &json!({"name": "cut.psd", "dataBase64": data, "at": [50, 25]})).unwrap();
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    let (anchors, even_odd, image) = clip_group(&s.doc().unwrap().doc, id);
    assert_eq!((anchors, even_odd), (triangle.clone(), true));
    assert_eq!(r["image"], image.0, "{r}");
    assert_eq!((r["width"].as_f64(), r["height"].as_f64()), (Some(100.0), Some(50.0)));
    // Open with layers off, and a flat file opened with layers on, as its merged image.
    for params in [json!({"layers": false}), json!({})] {
        s.execute("document.open", &merge(json!({"name": "cut.psd", "dataBase64": data}), params.clone())).unwrap();
        let d = &s.doc().unwrap().doc;
        let top = d.layers[0].children().unwrap();
        assert_eq!(top.len(), 1, "{params}");
        assert_eq!(top[0].name.as_deref(), Some("cut.psd"), "{params}");
        let group = top[0].id;
        let (anchors, even_odd, _) = clip_group(d, group);
        assert_eq!((anchors, even_odd), (triangle.clone(), true), "{params}");
        // The corner outside the triangle draws nothing; its middle draws red.
        let png = image::load_from_memory(&exported(&mut s, json!({"format": "png"}))).unwrap().to_rgba8();
        assert_eq!((png.get_pixel(2, 2).0[3], png.get_pixel(50, 40).0), (0, [255, 0, 0, 255]), "{params}");
        // The clipping path is an ordinary path: releasing the clipping mask leaves the image whole.
        s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
        s.execute("object.clippingMask.release", &json!({})).unwrap();
        let png = image::load_from_memory(&exported(&mut s, json!({"format": "png"}))).unwrap().to_rgba8();
        assert_eq!(png.get_pixel(2, 2).0, [255, 0, 0, 255], "{params}");
    }
}

/// links.relink follows the clipping path of a linked PSD file for an image changed by Perspective
/// Distort or Free Distort too: the new file's clipping path is mapped through the image's corners,
/// a clip group of the old file's clipping path loses it when the new file names none, and a later
/// file's clipping path clips it again.
#[test]
fn relink_follows_the_clipping_path_of_a_distorted_psd() {
    let dir = vectorcraft_testkit::TempDir::new("psd-relink-distorted");
    let cut = write_file(&dir, "cut.psd", &red_psd(&triangle_resources()));
    let square = write_file(&dir, "square.psd", &red_psd(&square_resources()));
    let plain = write_file(&dir, "plain.psd", &red_psd(&[]));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    let r = s.execute("file.place", &json!({"path": cut, "at": [50, 25]})).unwrap();
    let (group, image) = (NodeId(r["ids"][0].as_u64().unwrap()), NodeId(r["image"].as_u64().unwrap()));
    s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
    s.execute("object.distort", &json!({"corners": [[0, 0], [100, 8], [90, 50], [6, 44]]})).unwrap();
    let node = |s: &Session| s.doc().unwrap().doc.node(image).unwrap().clone();
    assert!(node(&s).is_distorted_image());
    let corners = node(&s).image_corners().unwrap();
    // A path's anchors (in the image's pixels) where the image's corners put them.
    let mapped = |s: &Session, pixels: &[[f64; 2]]| -> Vec<[f64; 2]> {
        let map = node(s).image_map().unwrap();
        pixels.iter().map(|[x, y]| map.apply(craft_geom::Point::new(*x, *y)).unwrap()).map(|p| [p.x, p.y]).collect()
    };
    let near =
        |a: &[[f64; 2]], b: &[[f64; 2]]| a.len() == b.len() && a.iter().zip(b).all(|(p, q)| (p[0] - q[0]).abs() < 1e-6 && (p[1] - q[1]).abs() < 1e-6);
    let (anchors, even_odd, held) = clip_group(&s.doc().unwrap().doc, group);
    let triangle = mapped(&s, &[[50.0, 0.0], [100.0, 50.0], [0.0, 50.0]]);
    assert!(near(&anchors, &triangle) && even_odd && held == image, "{anchors:?} vs {triangle:?}");
    s.execute("links.relink", &json!({"ids": [image.0], "path": square})).unwrap();
    let (anchors, even_odd, held) = clip_group(&s.doc().unwrap().doc, group);
    let squared = mapped(&s, &[[25.0, 12.5], [75.0, 12.5], [75.0, 37.5], [25.0, 37.5]]);
    assert!(near(&anchors, &squared) && even_odd && held == image, "the new file's clipping path: {anchors:?} vs {squared:?}");
    assert_eq!(node(&s).image_corners().unwrap(), corners);
    s.execute("links.relink", &json!({"ids": [image.0], "path": plain})).unwrap();
    match s.doc().unwrap().doc.node(group).map(|n| &n.kind) {
        Some(NodeKind::Group { children, clip: false }) => assert_eq!(children.iter().map(|c| c.id).collect::<Vec<_>>(), [image]),
        other => panic!("a plain group of the image: {other:?}"),
    }
    s.execute("links.relink", &json!({"ids": [image.0], "path": cut})).unwrap();
    let (anchors, _, held) = clip_group(&s.doc().unwrap().doc, group);
    assert!(near(&anchors, &triangle) && held == image, "clipped again: {anchors:?} vs {triangle:?}");
    assert!(node(&s).is_distorted_image());
    assert_eq!(node(&s).image_corners().unwrap(), corners);
}

/// For the question File › Open asks, an RGB file's image embeds the profile the file has, and is
/// missing one only when the file has none that can be used. There is nothing to ask about grays.
#[test]
fn an_rgb_psd_is_missing_a_profile_only_when_the_file_has_none() {
    use super::imagepolicy::ImageProfile;
    use vectorcraft_doc::ColorMode;
    let profile = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::WIDE_GAMUT_RGB).unwrap();
    let rgb = |resources: &[u8]| psd(1, 3, (2, 1), 8, 3, &[], resources, &[], &raw(&[&[10; 2], &[20; 2], &[30; 2]]));
    let gray = psd(1, 1, (2, 1), 8, 1, &[], &[], &[], &raw(&[&[90; 2]]));
    let says = |file: &[u8]| super::load::load_with("a.psd", file, &super::pdfimport::LoadOptions::default()).unwrap().image_profile;
    let missing = |file: &[u8]| matches!(says(file), Some(ImageProfile::Missing(ColorMode::Rgb)));
    assert!(missing(&rgb(&[])), "no profile");
    assert!(missing(&rgb(&resource(1039, b"", &[7; 200]))), "a damaged one");
    let Some(ImageProfile::Embedded { model: ColorMode::Rgb, icc, .. }) = says(&rgb(&resource(1039, b"", &profile))) else {
        panic!("the file's profile")
    };
    assert!(icc.as_slice() == &*profile, "the profile's bytes");
    assert!(matches!(says(&gray), Some(ImageProfile::Unasked)), "grays");
}

/// A scanner's RGB profile whose eight corners show as sRGB numbers from 0.3 to 1.0, so each of its
/// numbers shows a color of its own. It has no table from Lab, so nothing converts into it.
pub(in crate::cmd) fn one_way_color_profile() -> Vec<u8> {
    let corner = |i: u8| {
        let rgb = [4, 2, 1].map(|bit| if i & bit == 0 { 0.3 } else { 1.0 });
        let lab = vectorcraft_color::cms::lab::srgb_to_lab(rgb);
        [lab.l * 2.55, lab.a + 128.0, lab.b + 128.0].map(|v| v.round() as u8)
    };
    let to_lab = lookup_table(3, 3, (0..8).flat_map(corner).collect());
    table_profile(b"scnrRGB Lab ", &[([b"A2B0", b"A2B1"], to_lab)])
}

/// A gray profile whose lookup table gives its lighter samples a red tint.
pub(super) fn tinted_gray_profile() -> Vec<u8> {
    let to_lab = lookup_table(1, 3, vec![0, 128, 128, 220, 188, 148]);
    table_profile(b"scnrGRAYLab ", &[([b"A2B0", b"A2B1"], to_lab)])
}

/// Two gray profiles, each with the sRGB grays that 64 and 128 are in it: a gamma of 1.8, and the
/// curve of a press whose dots grow, which reflects 0, 10, 30, 60 and 100 percent of the light at
/// even steps from black to white.
pub(super) fn gray_profiles() -> [(&'static str, Vec<u8>, [u8; 2]); 2] {
    [("gamma 1.8", gray_profile(&[461]), [81, 146]), ("dot gain", gray_profile(&[0, 6554, 19661, 39321, 65535]), [89, 149])]
}

/// The grays of a Grayscale file show as its profile says, for one with a gamma and one with a dot
/// gain curve: opened, saved and opened again, placed, and linked, also after the linked file was
/// saved with the other profile.
#[test]
fn a_gray_psd_shows_the_tones_of_its_profile() {
    let file = |icc: &[u8]| {
        let row = [[64u8; 4], [128; 4]].concat();
        psd(1, 1, (8, 4), 8, 1, &[], &icc_resource(icc), &[], &raw(&[&row.repeat(4)]))
    };
    let shown = |s: &mut Session| {
        let img = image::load_from_memory(&exported(s, json!({"format": "png"}))).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (8, 4));
        [2, 6].map(|x| img.get_pixel(x, 2).0)
    };
    let check = |what: &str, got: [[u8; 4]; 2], want: [u8; 2]| {
        for (got, v) in got.into_iter().zip(want) {
            assert!(near(got, [v, v, v, 255], 1), "{what}: {got:?}, not {v}");
        }
    };
    let dir = vectorcraft_testkit::TempDir::new("psd-gray");
    for ((what, icc, want), (_, other, others)) in gray_profiles().into_iter().zip(gray_profiles().into_iter().rev()) {
        let data = vectorcraft_format::base64_encode(&file(&icc));
        let mut s = Session::new();
        s.execute("document.open", &json!({"name": "gray.psd", "dataBase64": data})).unwrap();
        check(&format!("{what}, opened"), shown(&mut s), want);
        let saved = dir.join("gray.vectorcraft").to_string_lossy().into_owned();
        s.execute("document.save", &json!({"path": saved})).unwrap();
        let mut s = Session::new();
        s.execute("document.open", &json!({"path": saved})).unwrap();
        check(&format!("{what}, saved and opened"), shown(&mut s), want);
        let new = || {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 8, "height": 4})).unwrap();
            s
        };
        let mut s = new();
        s.execute("file.place", &json!({"name": "gray.psd", "dataBase64": data, "at": [4, 2]})).unwrap();
        check(&format!("{what}, placed"), shown(&mut s), want);
        let mut s = new();
        let linked = format!("{what}.psd");
        let path = write_file(&dir, &linked, &file(&icc));
        let r = s.execute("file.place", &json!({"path": path, "at": [4, 2]})).unwrap();
        assert_eq!(r["linked"], json!(true), "{r}");
        check(&format!("{what}, linked"), shown(&mut s), want);
        write_file(&dir, &linked, &file(&other));
        s.execute("links.update", &json!({"ids": [r["ids"][0]]})).unwrap();
        check(&format!("{what}, linked and updated"), shown(&mut s), others);
    }
}

/// An opened PSD tagged with a profile exports its colors converted from it, and its native file
/// keeps the profile and the numbers.
#[test]
fn a_tagged_psd_exports_its_own_colors_and_saves_its_profile() {
    let icc = swapped_rgb_profile();
    let f = psd(1, 3, (4, 4), 8, 3, &[], &icc_resource(&icc), &[], &raw(&[&[200; 16], &[40; 16], &[90; 16]]));
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "tagged.psd", "dataBase64": vectorcraft_format::base64_encode(&f)})).unwrap();
    let shown = |s: &mut Session| image::load_from_memory(&exported(s, json!({"format": "png"}))).unwrap().to_rgba8().get_pixel(2, 2).0;
    let before = shown(&mut s);
    assert!(near(before, [40, 200, 90, 255], 1), "{before:?}");
    let dir = vectorcraft_testkit::TempDir::new("psd-tagged");
    let path = dir.join("tagged.vectorcraft").to_string_lossy().into_owned();
    s.execute("document.save", &json!({"path": path})).unwrap();
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": path})).unwrap();
    let blobs: Vec<_> = s.doc().unwrap().doc.images.values().map(tagged_png).collect();
    assert_eq!(blobs.len(), 1);
    assert!(blobs[0].0.as_ref() == Some(&icc), "the profile is saved");
    assert_eq!(blobs[0].1.get_pixel(2, 2).0, [200, 40, 90, 255]);
    let after = shown(&mut s);
    assert!(near(after, [40, 200, 90, 255], 1), "{after:?}");
}

/// Opaque CMYK files, `width` × 1 pixels large, whose profile can't be used, each with a name and the
/// one warning it gives: a damaged profile, one of RGB colors, one that lists a tag twice, and a
/// well-formed one too large for the color engine, which the image keeps.
fn unusable_ink_files(width: u32) -> [(&'static str, Vec<u8>, String); 4] {
    let row = vec![128; width as usize];
    let inks = black_ink_only_profile();
    let not = "it is damaged or isn't a profile of CMYK colors";
    let cases = [
        ("cut.psd", inks[..inks.len() - 1].to_vec(), not),
        ("rgb.psd", swapped_rgb_profile(), not),
        ("twice.psd", repeated_tag_ink_profile(), "invalid ICC profile: its tag table lists the `A2B0` tag more than once"),
        ("large.psd", large_ink_profile(), "invalid ICC profile: it takes 10 MB or more"),
    ];
    cases.map(|(name, icc, why)| {
        let file = psd(1, 4, (width, 1), 8, 4, &[], &icc_resource(&icc), &[], &raw(&[row.as_slice(); 4]));
        let warning = format!("the profile the file embeds can't be used for its CMYK colors ({why}), so they show as those of a file without one");
        (name, file, warning)
    })
}

/// The default color settings with `policy` for RGB and CMYK images.
fn under_policy(policy: vectorcraft_color::cms::Policy) -> std::sync::Arc<vectorcraft_color::cms::Cms> {
    let settings = vectorcraft_color::cms::ColorSettings { rgb_policy: policy, cmyk_policy: policy, ..Default::default() };
    std::sync::Arc::new(vectorcraft_color::cms::Cms::new(&settings).unwrap())
}

/// Under Convert to Working Space, a merged image that keeps its inks gives one warning for a profile
/// that can't be used: opened, placed, put in the place of another image and read for the clipboard,
/// and also pasted or opened when it was read under Preserve Embedded Profiles.
#[test]
fn a_merged_image_that_keeps_its_inks_warns_once_of_an_unusable_profile() {
    use vectorcraft_color::cms::{Policy, with_active};

    let session = || {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 20, "height": 20})).unwrap();
        s
    };
    for (name, file, warning) in unusable_ink_files(1) {
        assert!(raster_image(&file).unwrap().blob.is_cmyk(), "{name}: the image keeps its inks");
        let want = json!([warning]);
        let data = json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&file), "layers": false});
        let image = json!({"dataBase64": data["dataBase64"]});
        with_active(under_policy(Policy::Convert), || {
            let mut s = session();
            let r = s.execute("file.place", &data).unwrap();
            assert_eq!(r["warnings"], want, "{name}: placed");
            let r = s.execute("links.replaceEmbedded", &merge(image.clone(), json!({"ids": r["ids"]}))).unwrap();
            assert_eq!(r["warnings"], want, "{name}: put in the place of another image");
            assert_eq!(s.execute("clipboard.importImage", &image).unwrap()["warnings"], want, "{name}: read for the clipboard");
            assert_eq!(s.execute("document.open", &data).unwrap()["warnings"], want, "{name}: opened");
        });

        let mut s = session();
        let read = with_active(under_policy(Policy::PreserveEmbedded), || {
            assert_eq!(s.execute("clipboard.importImage", &image).unwrap()["warnings"], want, "{name}: read before the policy changed");
            let mut read = read_for_open(name, &file, None, &json!({}), false, false).unwrap();
            read.finish_read().unwrap();
            read
        });
        with_active(under_policy(Policy::Convert), || {
            assert_eq!(s.execute("edit.paste", &json!({})).unwrap()["warnings"], want, "{name}: pasted after the policy changed");
            assert_eq!(open_read(&mut s, read).unwrap()["warnings"], want, "{name}: opened after the policy changed");
        });
    }
}

/// Embed Image reads the file of a linked image that shows its saved preview, and warns once of what
/// the image leaves out of that file, also when the file was read ahead of the command. Convert to
/// Working Space adds no warning of its own for a CMYK profile the reader named.
#[test]
fn embedding_an_image_that_shows_its_preview_warns_once_of_what_its_file_loses() {
    use vectorcraft_color::cms::{Policy, with_active};

    let dir = vectorcraft_testkit::TempDir::new("psd-embed-preview");
    let document = dir.join("linked.vectorcraft").to_string_lossy().into_owned();
    // Larger than a preview, so that the document saves one.
    let row = [128_u8; 300];
    let mut cases = unusable_ink_files(300).to_vec();
    cases.push(("plates.psd", multichannel(&[], &[&row, &row]), psdread::MULTICHANNEL_NOTE.to_owned()));
    with_active(under_policy(Policy::Convert), || {
        for (name, file, warning) in cases {
            // Embed Image takes several files, so it names the one each warning is about.
            let want = json!([format!("{name}: {warning}")]);
            let path = write_file(&dir, name, &file);
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
            let r = s.execute("file.place", &json!({"path": path, "link": true})).unwrap();
            assert_eq!(r["warnings"], json!([warning]), "{name}: placed");
            s.execute("file.saveAs", &json!({"path": document})).unwrap();
            for ahead in [false, true] {
                std::fs::remove_file(&path).unwrap();
                let mut s = Session::new();
                s.execute("document.open", &json!({"path": document})).unwrap();
                let doc = &s.doc().unwrap().doc;
                assert!(doc.images.values().any(ImageBlob::is_proxy), "{name}: the preview shows");
                let mut linked = vec![];
                doc.visit_images(|n, _| linked.push(n.id.0));
                assert_eq!(linked.len(), 1, "{name}");
                let ids = json!({"ids": linked});
                write_file(&dir, name, &file);
                if ahead {
                    let read = s.prepare_embed(&ids).unwrap().read().unwrap();
                    s.hand_in_embed(Some(read));
                }
                let r = s.execute("links.embed", &ids).unwrap();
                assert_eq!(r["embedded"], ids["ids"], "{name}, read ahead: {ahead}");
                assert_eq!(r["warnings"], want, "{name}, read ahead: {ahead}");
            }
        }
    });
}

/// Synthetic RGB PSD with two spot inks and a saved selection between them.
fn spot_psd(blue: [u8; 2]) -> Vec<u8> {
    let resources = spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue");
    psd(1, 6, (2, 1), 8, 3, &[], &resources, &[], &raw(&[&[255; 2], &[255; 2], &[255; 2], &[0, 64], &[255, 0], &blue]))
}

fn spot_resources(names: &[u8]) -> Vec<u8> {
    let mut display = 1u32.to_be_bytes().to_vec();
    for (rgb, kind) in [([65535u16, 65535, 65535], 2), ([65535, 0, 0], 1), ([0, 0, 65535], 2)] {
        display.extend([0, 0]);
        display.extend(rgb.into_iter().flat_map(u16::to_be_bytes));
        display.extend([0, 0, 0, 100, kind]);
    }
    [resource(1077, b"", &display), resource(1006, b"", names)].concat()
}

/// [`spot_psd`] with its two pixels repeated to a width of 400, for which a linked image has a preview.
pub(super) fn wide_spot_psd(blue: [u8; 2]) -> Vec<u8> {
    let resources = spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue");
    let planes = [[255; 2], [255; 2], [255; 2], [0, 64], [255, 0], blue].map(|pair| pair.repeat(200));
    psd(1, 6, (400, 1), 8, 3, &[], &resources, &[], &raw(&planes.each_ref().map(Vec::as_slice)))
}

/// A spot PSD with the channels of [`spot_psd`], 400 pixels wide, each with one of `samples` throughout. Its
/// `resources` follow those of the channels.
fn even_spot_psd(samples: [u8; 6], resources: &[u8]) -> Vec<u8> {
    let resources = [&spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue")[..], resources].concat();
    let planes = samples.map(|sample| [sample; 400]);
    psd(1, 6, (400, 1), 8, 3, &[], &resources, &[], &raw(&planes.each_ref().map(<[u8; 400]>::as_slice)))
}

/// Whether each spot ink of [`spot_psd`] has a swatch in `d`, and whether that is a spot swatch.
pub(super) fn spot_inks(d: &Document) -> [Option<bool>; 2] {
    ["TestUnderbase", "TestBlue"].map(|name| d.swatch(name).map(|swatch| swatch.spot))
}

/// A document with a linked image of the spot PSD `file` at `path`, as a version of the app that read only
/// the merged image of such a file saved it: with the preview of that image, and without spot swatches.
pub(super) fn with_an_older_preview(path: &str, file: &[u8], s: &mut Session) -> NodeId {
    with_an_older_image(path, psd_composite(file).unwrap().blob, s)
}

/// [`with_an_older_preview`] of a file whose merged image that version stored as `merged`.
fn with_an_older_image(path: &str, merged: ImageBlob, s: &mut Session) -> NodeId {
    let placed = s.execute("file.place", &json!({"path": path, "link": true})).unwrap();
    let id = NodeId(placed["ids"][0].as_u64().unwrap());
    assert!(!merged.is_separated());
    s.edit("Earlier version", |d, _| {
        store_an_unmarked_preview(d, id, merged);
        d.swatches.retain(|swatch| !swatch.spot);
        Ok(())
    })
    .unwrap();
    id
}

/// Linked image `id` of `d` shows `image` as earlier versions of the app stored it: by its preview, which
/// doesn't tell whether the image had spot plates.
fn store_an_unmarked_preview(d: &mut Document, id: NodeId, image: ImageBlob) {
    let key = image.content_key();
    let preview = ImageBlob { proxy: None, ..image }.with_proxy().proxy.unwrap();
    assert!(!preview_had_spot_plates(&preview));
    d.images.insert(key.clone(), ImageBlob { bytes: preview.clone(), proxy: Some(preview), ..ImageBlob::png(vec![]) });
    let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind else { panic!("a linked image") };
    im.key = key;
}

/// Canceling a read of the spot planes stops a flattened open.
#[test]
fn canceling_the_spot_planes_stops_a_flattened_open() {
    use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};
    use vectorcraft_doc::source::READ_STEP;

    let plane = vec![255; 1024 * 1024];
    let resources = spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue");
    let f = psd(1, 6, (1024, 1024), 8, 3, &[], &resources, &[], &raw(&[plane.as_slice(); 6]));
    let dir = vectorcraft_testkit::TempDir::new("psd-cancel-spot-planes");
    let path = write_file(&dir, "spots.psd", &f);
    let token = CancelToken::new();
    let stop = token.clone();
    let sink: ProgressSink = std::rc::Rc::new(move |done, total, what| {
        if what == READ_STEP && done < total {
            stop.cancel();
        }
    });
    let mut s = Session::new();
    let opened = scope(&token, Some(sink), || s.execute("document.open", &json!({"path": path, "layers": false})));
    assert_eq!(opened.unwrap_err().to_string(), crate::EngineError::Cancelled.to_string());
    assert_eq!(s.documents().len(), 0);
}

/// Canceling while the plates of a spot PSD are stored stops before the next plate, and the file doesn't
/// come in as its merged image.
#[test]
fn canceling_the_plates_of_a_spot_psd_stops_open_and_place() {
    use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};

    let dir = vectorcraft_testkit::TempDir::new("psd-cancel-plates");
    let path = write_file(&dir, "spots.psd", &spot_psd([127, 255]));
    for (command, params) in [
        ("document.open", json!({"path": path, "layers": false})),
        ("document.open", json!({"path": path, "layers": true})),
        ("file.place", json!({"path": path, "link": true})),
        ("file.place", json!({"path": path, "layers": true})),
    ] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 24, "height": 24})).unwrap();
        let token = CancelToken::new();
        let plates = std::rc::Rc::new(std::cell::Cell::new(0));
        let (stop, stored) = (token.clone(), plates.clone());
        let sink: ProgressSink = std::rc::Rc::new(move |_, _, what| {
            if what == "Reading image plates" {
                stored.set(stored.get() + 1);
                stop.cancel();
            }
        });
        let read = scope(&token, Some(sink), || s.execute(command, &params));
        assert!(matches!(read, Err(crate::EngineError::Cancelled)), "{command} {params}: {read:?}");
        assert_eq!(plates.get(), 1, "{command} {params}");
        assert_eq!((s.documents().len(), s.doc().unwrap().doc.images.len()), (1, 0), "{command} {params}");
    }
}

#[test]
fn the_rgb_profile_of_a_spot_psd_converts_only_the_process_base() {
    use vectorcraft_color::cms::PROCESS_PLATES;
    let read = |r, g, icc: &[u8]| {
        let resources = [spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue"), icc.to_vec()].concat();
        let bytes = psd(1, 6, (2, 1), 8, 3, &[], &resources, &[], &raw(&[&[r, 255], &[g, 255], &[90, 255], &[0, 64], &[255, 0], &[128, 255]]));
        let img = raster_image(&bytes).unwrap();
        let inks = img.blob.separated().unwrap();
        let coverage = |name| inks.coverage(name, &|_| true);
        assert_eq!(coverage("TestBlue"), [127, 0]);
        assert_eq!(coverage("TestUnderbase"), [255, 191]);
        let process = PROCESS_PLATES.map(|name| coverage(name)[0]);
        for name in PROCESS_PLATES {
            assert_eq!(coverage(name)[1], 0, "white stays clear of {name}");
        }
        (process, img.note)
    };
    let (reference, _) = read(40, 200, &[]);
    let (plain, _) = read(200, 40, &[]);
    assert_ne!(plain, reference);
    let (tagged, note) = read(200, 40, &icc_resource(&swapped_rgb_profile()));
    assert!(note.is_none());
    assert!(tagged.iter().zip(reference).all(|(v, w)| v.abs_diff(w) <= 2), "{tagged:?} versus {reference:?}");
    let (damaged, note) = read(200, 40, &icc_resource(b"damaged"));
    assert_eq!(damaged, plain);
    assert!(note.is_some_and(|n| n.contains("RGB profile")));
}

#[test]
fn a_spot_psd_keeps_its_plates_and_warns_when_a_policy_would_change_its_cmyk_profile() {
    use vectorcraft_color::cms::{self, Policy};
    let profile = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
    let resources = [spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue"), icc_resource(&profile)].concat();
    let bytes = psd(1, 7, (1, 1), 8, 4, &[], &resources, &[], &raw(&[&[128], &[255], &[16], &[255], &[0], &[255], &[64]]));
    let img = raster_image(&bytes).unwrap();
    let mut d = Document::new(10.0, 10.0);
    d.color_profiles.cmyk = Some(cms::GENERIC_CMYK.into());
    for cmyk_policy in Policy::CMYK {
        let settings = cms::ColorSettings { cmyk_policy, ..Default::default() };
        let policies = ImagePolicies::of_settings(&d, &settings);
        let linked = policies.linked_note(&img.blob);
        let (made, note) = policies.embedded(img.clone()).unwrap();
        assert_eq!(made.key, img.key);
        assert_eq!(note, linked);
        assert_eq!(note.is_some(), cmyk_policy != Policy::PreserveEmbedded, "{cmyk_policy:?}");
    }
    d.color_profiles.cmyk = Some(cms::FOGRA52_CMYK.into());
    let settings = cms::ColorSettings { cmyk_policy: Policy::Convert, ..Default::default() };
    assert!(ImagePolicies::of_settings(&d, &settings).linked_note(&img.blob).is_none());
}

#[test]
fn psd_spot_plate_samples_survive_open_place_relink_and_update() {
    use vectorcraft_pdf::{PrintOptions, PrintSettings, plan, print_inks};
    let dir = vectorcraft_testkit::TempDir::new("psd-spot-links");
    let input = write_file(&dir, "spot.psd", &spot_psd([127, 255]));
    let replacement = write_file(&dir, "replacement.psd", &spot_psd([64, 0]));
    let mut s = Session::new();
    let check = |s: &Session, blue: [u8; 2]| {
        let d = &s.doc().unwrap().doc;
        let settings: PrintSettings = serde_json::from_value(json!({"output":{"mode":"separations"}})).unwrap();
        let names = print_inks(d, &settings).0.into_iter().map(|i| i.name).collect::<Vec<_>>();
        let output = plan(d, &PrintOptions { settings, ..Default::default() }).unwrap();
        assert_eq!(output.plates.len(), 6, "one print plate per process or spot ink");
        for (plate, name) in output.plates.iter().zip(names) {
            let expected = match name.as_str() {
                "TestUnderbase" => [255, 191],
                "TestBlue" => blue,
                "Cyan" | "Magenta" | "Yellow" | "Black" => [0, 0],
                _ => panic!("unexpected print ink {name}"),
            };
            let mut samples = Vec::new();
            plate.visit_images(|_, im| samples.push(plate.image_blob(im).unwrap().coverage().unwrap().2));
            assert_eq!(samples, [expected], "{name}");
        }
    };
    s.execute("document.open", &json!({"path":input})).unwrap();
    check(&s, [128, 0]);
    let check_pdf = |s: &mut Session, overprint: &str| {
        let pdf = exported(s, json!({"format":"pdf","preserveEditing":false,"advanced":{"overprint":overprint}}));
        let roundtrip = vectorcraft_pdf::import(&pdf).unwrap();
        let mut images = Vec::new();
        let mut base = None;
        roundtrip.walk(|n| {
            if let NodeKind::Image(im) = &n.kind {
                let blob = roundtrip.image_blob(im).unwrap();
                let Some(paint) = n.extras().colorize.as_deref() else {
                    assert!(base.replace(blob.cmyk().unwrap().data).is_none(), "one opaque process image");
                    return;
                };
                let vectorcraft_color::Paint::Solid { swatch: Some(ink), .. } = paint else {
                    panic!("an image colored by a named spot ink");
                };
                assert!(n.colorize_overprints(), "{ink} overprints");
                images.push((ink.clone(), blob.coverage().unwrap().2));
            }
        });
        images.sort();
        assert_eq!(images, [("TestBlue".to_string(), vec![128, 0]), ("TestUnderbase".to_string(), vec![255, 191])]);
        assert_eq!(base.unwrap(), [0; 8]);
    };
    check_pdf(&mut s, "preserve");
    check_pdf(&mut s, "discard");
    s.execute("file.new", &json!({"width":2, "height":1})).unwrap();
    let placed = s.execute("file.place", &json!({"path":input, "link":true})).unwrap();
    assert_eq!(placed["linked"], true);
    let id = placed["ids"][0].as_u64().unwrap();
    check(&s, [128, 0]);
    check_pdf(&mut s, "preserve");
    s.execute("links.relink", &json!({"ids":[id], "path":replacement})).unwrap();
    check(&s, [191, 255]);
    std::fs::write(&replacement, spot_psd([0, 255])).unwrap();
    s.execute("links.update", &json!({"ids":[id]})).unwrap();
    check(&s, [255, 0]);
}

#[test]
fn psd_spot_names_remain_distinct_from_process_and_default_swatches() {
    for (names, expected) in [
        (b"\x05White\x09Selection\x03Red".as_slice(), ["White", "Red"]),
        (b"\x04Cyan\x09Selection\x09Cyan Spot".as_slice(), ["Cyan Spot 2", "Cyan Spot"]),
        (b"\x0e[Registration]\x09Selection\x01X".as_slice(), ["[Registration] Spot", "X"]),
        (b"\x06[None]\x09Selection\x01X".as_slice(), ["[None] Spot", "X"]),
        (b"\0\x09Selection\x0cSpot Color 1".as_slice(), ["Spot Color 1 2", "Spot Color 1"]),
    ] {
        let f = psd(1, 6, (1, 1), 8, 3, &[], &spot_resources(names), &[], &raw(&[&[255], &[255], &[255], &[0], &[255], &[64]]));
        let mut s = Session::new();
        s.execute("document.open", &json!({"name":"spots.psd", "dataBase64":vectorcraft_format::base64_encode(&f)})).unwrap();
        let doc = &s.doc().unwrap().doc;
        assert!(doc.swatch("[None]").unwrap().paint.is_none());
        for name in expected {
            assert!(doc.swatch(name).is_some_and(|swatch| swatch.spot), "{name}");
        }
    }
}

#[test]
fn short_psd_packbits_spot_row_leaves_out_spots_with_a_warning() {
    // Valid two-sample rows up to the final spot; its literal packet claims two samples.
    let data = [0, 1, 0, 2, 0, 2, 0, 2, 0, 2, 0, 2, 0, 2, 255, 255, 255, 255, 255, 255, 255, 0, 255, 255, 1, 127];
    let bytes = psd(1, 6, (2, 1), 8, 3, &[], &spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue"), &[], &data);
    let dir = vectorcraft_testkit::TempDir::new("psd-short-spot-row");
    let input = write_file(&dir, "short-row.psd", &bytes);
    let mut s = Session::new();
    for (command, params) in [("document.open", json!({"path":input})), ("file.place", json!({"path":input, "link":true}))] {
        let result = s.execute(command, &params).unwrap();
        assert!(result["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("PSD spot channels were left out")), "{result}");
        assert!(!s.doc().unwrap().doc.swatches_iter().any(|swatch| swatch.name == "TestBlue" && swatch.spot));
    }
}

/// A PSD file with a color row that ends early comes in with a warning, blank where the row has no samples,
/// and isn't written over without a choice.
#[test]
fn a_psd_with_a_short_color_row_warns_and_is_not_written_over() {
    let short = super::psdread::MERGED_ROWS_SHORT;
    let dir = vectorcraft_testkit::TempDir::new("psd-short-color-row");
    // The literal packet of the red row gives one sample of two. The other rows are runs of two.
    let rgb = psd(1, 3, (2, 1), 8, 3, &[], &[], &[], &[0, 1, 0, 2, 0, 2, 0, 2, 0, 7, 255, 7, 255, 7]);
    let spots = [0, 1, 0, 2, 0, 2, 0, 2, 0, 2, 0, 2, 0, 2, 0, 7, 255, 7, 255, 7, 255, 255, 255, 255, 255, 255];
    let spots = psd(1, 6, (2, 1), 8, 3, &[], &spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue"), &[], &spots);
    for (name, file, has_spots) in [("rgb.psd", rgb, false), ("spots.psd", spots, true)] {
        let path = write_file(&dir, name, &file);
        let mut s = Session::new();
        for (command, params) in [("file.place", json!({"path": path, "link": true})), ("document.open", json!({"path": path, "layers": true}))] {
            if command == "file.place" {
                s.execute("file.new", &json!({"width": 24, "height": 24})).unwrap();
            }
            let reply = s.execute(command, &params).unwrap();
            let said = reply["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap()).collect::<Vec<_>>().join(". ");
            assert!(said.contains(short), "{command} {name}: {said}");
            assert_eq!(said.contains(super::psdread::PSD_SPOTS_LEFT_OUT), has_spots, "{command} {name}: {said}");
            let d = &s.doc().unwrap().doc;
            let image = d.images.values().next().unwrap();
            assert_eq!(tagged_png(image).1.into_raw(), [7, 7, 7, 255, 255, 7, 7, 255], "{command} {name}");
        }
        let over = json!({"path": path, "format": "psd"});
        let refused = s.execute("document.export", &over).unwrap_err().to_string();
        assert!(refused.contains(short) && refused.contains("acknowledgeLoss"), "{refused}");
        assert_eq!(std::fs::read(&path).unwrap(), file);
    }
}

#[test]
fn placing_a_flat_spot_psd_with_layers_enabled_has_no_merge_warning() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":30, "height":30})).unwrap();
    let p = json!({"name":"spots.psd", "dataBase64":vectorcraft_format::base64_encode(&spot_psd([127, 255])), "layers":true});
    let r = s.execute("file.place", &p).unwrap();
    assert_eq!(r["warnings"], json!([]));
    assert!(s.doc().unwrap().doc.swatch("TestBlue").is_some_and(|s| s.spot));
}

#[test]
fn cmyk_psd_with_spots_keeps_its_profile_and_honors_output_conversion() {
    let mut profile = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::GENERIC_CMYK).unwrap().to_vec();
    // Its LUT tags are also valid in ICC 4.2, which the PDF 1.7 writer can embed.
    profile[9] = 0x20;
    let resources = [spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue"), resource(1039, b"", &profile)].concat();
    let make = |ink: u8| psd(1, 7, (1, 1), 8, 4, &[], &resources, &[], &raw(&[&[255 - ink], &[127], &[255], &[255], &[0], &[255], &[64]]));
    let dir = vectorcraft_testkit::TempDir::new("psd-profile-with-spots");
    let first = write_file(&dir, "first.psd", &make(64));
    let second = write_file(&dir, "second.psd", &make(96));
    let mut s = Session::new();
    let check = |s: &mut Session, ink| {
        let mut profiles = Vec::new();
        let doc = &s.doc().unwrap().doc;
        doc.visit_images(|_, im| profiles.push(doc.image_blob(im).unwrap().cmyk_icc_profile().unwrap()));
        assert!(profiles == [profile.clone()], "the blob keeps the PSD's source profile");
        for output in [json!({"profiles":"taggedSource"}), json!({"conversion":"destination","destination":vectorcraft_color::cms::SRGB})] {
            let pdf = exported(s, json!({"format":"pdf","preserveEditing":false,"output":output}));
            let doc = vectorcraft_pdf::import(&pdf).unwrap();
            assert!(doc.swatch("TestBlue").is_some_and(|s| s.spot));
            let mut base = None;
            doc.visit_images(|n, im| {
                if n.extras().colorize.is_none() {
                    assert!(base.replace(doc.image_blob(im).unwrap()).is_none());
                }
            });
            let base = base.unwrap();
            if output["profiles"] == "taggedSource" {
                assert!(base.cmyk_icc_profile().as_deref() == Some(profile.as_slice()), "the base image is tagged with the PSD's profile");
                assert_eq!(base.cmyk().unwrap().data, [ink, 128, 0, 0]);
            } else {
                assert!(!base.is_cmyk());
            }
        }
    };
    s.execute("document.open", &json!({"path":first})).unwrap();
    check(&mut s, 64);
    s.execute("file.new", &json!({"width":10, "height":10, "colorMode":"cmyk"})).unwrap();
    let r = s.execute("file.place", &json!({"path":first,"link":true})).unwrap();
    check(&mut s, 64);
    s.execute("links.relink", &json!({"ids":r["ids"],"path":second})).unwrap();
    check(&mut s, 96);
}

#[test]
fn a_spot_psd_warns_and_uses_document_cmyk_when_its_profile_is_unusable() {
    // A version 2 output profile with a single copyright tag and consistent lengths.
    let mut profile = vec![0; 156];
    profile[0..4].copy_from_slice(&156u32.to_be_bytes());
    profile[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
    profile[12..24].copy_from_slice(b"prtrCMYKLab ");
    profile[36..40].copy_from_slice(b"acsp");
    profile[128..144].copy_from_slice(b"\0\0\0\x01cprt\0\0\0\x90\0\0\0\x0c");
    profile[144..156].copy_from_slice(b"text\0\0\0\0VC\0\0");
    use vectorcraft_color::cms;
    assert!(cms::working().with_cmyk_icc(&profile).is_err());
    let make = |profile: &[u8]| {
        let resources = [spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue"), profile.to_vec()].concat();
        psd(1, 7, (1, 1), 8, 4, &[], &resources, &[], &raw(&[&[191], &[127], &[255], &[255], &[0], &[255], &[64]]))
    };
    let img = raster_image(&make(&resource(1039, b"", &profile))).unwrap();
    let untagged = raster_image(&make(&[])).unwrap();
    assert!(img.blob.cmyk_icc_profile().is_none());
    assert_eq!(img.blob.separated(), untagged.blob.separated());
    assert_eq!(img.blob.cmyk().unwrap().data, untagged.blob.cmyk().unwrap().data);
    assert!(img.note.unwrap().contains("document's CMYK space"));

    let mut s = Session::new();
    let data = vectorcraft_format::base64_encode(&make(&resource(1039, b"", &profile)));
    for (command, extra) in [("document.open", json!({})), ("file.place", json!({"layers": true}))] {
        let report = s.execute(command, &merge(json!({"name": "spots.psd", "dataBase64": data}), extra)).unwrap();
        assert!(report["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("profile could not be used")));
        assert!(s.doc().unwrap().doc.swatch("TestBlue").is_some_and(|w| w.spot));
    }
}

#[test]
fn a_spot_psd_over_a_backdrop_knocks_out_process_inks() {
    let dir = vectorcraft_testkit::TempDir::new("psd-white-knockout");
    let resources = spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue");
    let white = psd(1, 6, (1, 1), 8, 3, &[], &resources, &[], &raw(&[&[255][..]; 6]));
    let input = write_file(&dir, "white.psd", &white);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":48, "height":48, "colorMode":"cmyk"})).unwrap();
    s.execute("paint.setFill", &json!({"color":{"mode":"cmyk","c":0,"m":1,"y":0,"k":0}})).unwrap();
    s.execute("paint.setStroke", &json!({"none":true})).unwrap();
    s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":48,"height":48})).unwrap();
    s.execute("file.place", &json!({"path":input,"link":true,"rect":[8,8,32,32]})).unwrap();
    for mode in ["preserve", "discard"] {
        let pdf = exported(&mut s, json!({"format":"pdf","preserveEditing":false,"advanced":{"overprint":mode}}));
        let back = vectorcraft_pdf::import(&pdf).unwrap();
        let drawing = vectorcraft_testkit::raster::render_artboard(&back);
        let inside = drawing.over_white(20, 20);
        let outside = drawing.over_white(4, 4);
        assert_eq!(inside, [255; 3], "white image knocks out the backdrop ({mode})");
        assert_ne!(inside, outside, "the backdrop remains outside the image ({mode})");
    }
}

#[test]
fn a_linked_spot_psd_is_reported_and_embedded_as_a_psd() {
    let dir = vectorcraft_testkit::TempDir::new("psd-not-dcs");
    let path = write_file(&dir, "spots.psd", &spot_psd([127, 255]));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":24,"height":24})).unwrap();
    let placed = s.execute("file.place", &json!({"path":path,"link":true})).unwrap();
    let ids = &placed["ids"];
    s.execute("transparency.set", &json!({"ids":ids,"opacity":50})).unwrap();
    let report = s.execute("document.info", &json!({"category":"linkedImages"})).unwrap();
    let row = &s.execute("links.list", &json!({"dcsTransparency":true})).unwrap()["links"][0];
    assert_eq!(report["imageObjects"][0]["format"], row["format"]);
    assert_eq!(row["format"], "PSD");
    assert!(row.get("dcsTransparency").is_none());
    let embedded = s.execute("links.embed", &json!({"ids":ids})).unwrap();
    assert_eq!(embedded["embedded"], *ids);
    assert!(embedded.get("warnings").is_none(), "{embedded}");
    let pdf = exported(&mut s, json!({"format":"pdf","preserveEditing":false}));
    assert!(vectorcraft_pdf::import(&pdf).unwrap().swatch("TestBlue").is_some_and(|s| s.spot));
}

#[test]
fn reembedding_a_preview_reports_spots_left_out_of_the_changed_psd() {
    let dir = vectorcraft_testkit::TempDir::new("psd-embed-damaged");
    let resources = spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue");
    let f = psd(1, 6, (400, 1), 8, 3, &[], &resources, &[], &raw(&[&[255; 400][..]; 6]));
    let path = write_file(&dir, "spots.psd", &f);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 24, "height": 24})).unwrap();
    let placed = s.execute("file.place", &json!({"path": path, "link": true})).unwrap();
    let saved = dir.join("linked.vectorcraft");
    s.execute("document.save", &json!({"path": saved})).unwrap();
    let mut damaged = f;
    damaged.pop();
    std::fs::write(&path, damaged).unwrap();

    s.execute("prefs.set", &json!({"key": "updateLinks", "value": "askWhenModified"})).unwrap();
    let reopened = s.execute("document.open", &json!({"path": saved})).unwrap();
    assert_eq!(reopened["modifiedLinks"][0]["ids"], placed["ids"]);
    assert_eq!(s.execute("links.list", &json!({})).unwrap()["links"][0]["preview"], true);
    let result = s.execute("links.embed", &json!({"ids": placed["ids"]})).unwrap();
    assert_eq!(result["embedded"], placed["ids"]);
    assert!(result["warnings"][0].as_str().is_some_and(|w| w.contains("spots.psd") && w.contains("PSD spot channels were left out")), "{result}");
}

/// Gives the plate TestBlue of linked image `id` another name in its link.
fn rename_linked_plate(s: &mut Session, id: NodeId) {
    s.edit("Stored plate name", |d, _| {
        let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind else { panic!("a linked image") };
        im.link.as_mut().unwrap().plate_names.insert("TestBlue".into(), "Renamed".into());
        Ok(())
    })
    .unwrap();
}

/// What `run` gives with a cancel at plate `at`, and how many plates it read and wrote. A thread keeps the plates of
/// the image that it read last, so those of another image are read first: each call then reads all of its plates.
fn canceled_at_plate<T>(at: Option<usize>, run: impl FnOnce() -> T) -> (T, usize) {
    use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};
    use vectorcraft_doc::separated::{InkPlate, Separated};

    let plate = InkPlate { name: "Other".into(), cmyk: [0.0, 1.0, 0.0, 0.0], data: vec![7] };
    let other = Separated::new(1, 1, vec![plate]).unwrap();
    assert_eq!(ImageBlob::separated_tiff(&other, None, &[]).unwrap().separated().as_deref(), Some(&other));

    let token = CancelToken::new();
    let plates = std::rc::Rc::new(std::cell::Cell::new(0));
    let (stop, seen) = (token.clone(), plates.clone());
    let sink: ProgressSink = std::rc::Rc::new(move |_, _, what| {
        if what == "Reading image plates" {
            seen.set(seen.get() + 1);
            if Some(seen.get()) == at {
                stop.cancel();
            }
        }
    });
    let result = scope(&token, Some(sink), run);
    (result, plates.get())
}

/// Embed reads the files of two images that show their preview, and writes the plates of the second one with the
/// name that its link gives one of them. A cancel at any plate, read or written, leaves both images linked.
#[test]
fn canceling_an_embed_at_any_plate_leaves_every_image_linked() {
    let dir = vectorcraft_testkit::TempDir::new("psd-cancel-embed");
    let files = [("one.psd", [127, 255]), ("two.psd", [0, 255])].map(|(name, blue)| {
        let bytes = wide_spot_psd(blue);
        (write_file(&dir, name, &bytes), bytes)
    });
    let linked = |renamed: bool| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 40})).unwrap();
        let ids = files.each_ref().map(|(path, bytes)| with_an_older_preview(path, bytes, &mut s));
        if renamed {
            rename_linked_plate(&mut s, ids[1]);
        }
        (s, ids.map(|id| id.0))
    };
    let embed = |s: &mut Session, ids: [u64; 2], at: Option<usize>| canceled_at_plate(at, || s.execute("links.embed", &json!({"ids": ids})));
    let all_plates = |renamed: bool| {
        let (mut s, ids) = linked(renamed);
        let (reply, plates) = embed(&mut s, ids, None);
        let reply = reply.unwrap();
        assert_eq!((&reply["embedded"], &reply["missing"]), (&json!(ids), &json!([])), "{reply}");
        plates
    };
    let plates = all_plates(true);
    assert!(plates > all_plates(false), "the plates are written again with the new name");

    let (mut s, ids) = linked(true);
    let before = s.doc().unwrap().doc.clone();
    for at in 1..=plates {
        let (reply, seen) = embed(&mut s, ids, Some(at));
        assert!(matches!(reply, Err(crate::EngineError::Cancelled)), "plate {at} of {plates}: {reply:?}");
        assert_eq!(seen, at, "the last plate before the embed stopped, of {plates}");
        assert!(std::sync::Arc::ptr_eq(&before, &s.doc().unwrap().doc), "plate {at} of {plates}: the document changed");
    }
}

/// The file of an image is read ahead of Update Link, and its plates are written again with the name that its link
/// gives one of them. A cancel at any plate, read or written, ends the read with the cancel: it gives no files to the
/// command, and no warning that the names can't be used.
#[test]
fn canceling_an_update_read_ahead_at_any_plate_gives_no_files() {
    let dir = vectorcraft_testkit::TempDir::new("psd-cancel-update");
    let bytes = wide_spot_psd([0, 255]);
    let path = write_file(&dir, "spots.psd", &bytes);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 40})).unwrap();
    let id = with_an_older_preview(&path, &bytes, &mut s);
    let read = |s: &Session, at: Option<usize>| {
        let job = s.prepare_update(&json!({"ids": [id.0]})).unwrap();
        canceled_at_plate(at, || job.read())
    };
    let all_plates = |s: &Session| {
        let (read, plates) = read(s, None);
        assert!(read.unwrap().has_targets(s.doc().unwrap()));
        plates
    };
    let first = all_plates(&s);
    rename_linked_plate(&mut s, id);
    let plates = all_plates(&s);
    assert!(plates > first, "the plates are written again with the new name");

    for at in 1..=plates {
        let (read, seen) = read(&s, Some(at));
        assert!(matches!(read, Err(crate::EngineError::Cancelled)), "plate {at} of {plates}");
        assert_eq!(seen, at, "the last plate before the read stopped, of {plates}");
    }
}

#[test]
fn automatic_psd_link_updates_and_embed_report_conflicting_swatches() {
    let dir = vectorcraft_testkit::TempDir::new("psd-auto-update-conflict");
    let original = psd(1, 3, (400, 1), 8, 3, &[], &[], &[], &raw(&[&[255; 400][..]; 3]));
    let path = write_file(&dir, "spots.psd", &original);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 24, "height": 24})).unwrap();
    s.execute("swatch.new", &json!({"name": "TestBlue", "color": {"mode": "cmyk", "c": 0, "m": 0, "y": 1, "k": 0}})).unwrap();
    let placed = s.execute("file.place", &json!({"path": path, "link": true})).unwrap();
    let saved = dir.join("linked.vectorcraft");
    s.execute("document.save", &json!({"path": saved})).unwrap();
    std::fs::write(&path, spot_psd([127, 255])).unwrap();

    s.execute("prefs.set", &json!({"key": "updateLinks", "value": "automatically"})).unwrap();
    let result = s.execute("document.open", &json!({"path": saved})).unwrap();
    assert_eq!(result["updatedLinks"][0]["ids"], placed["ids"]);
    assert!(result["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("TestBlue")), "{result}");
    assert!(!s.doc().unwrap().doc.swatch("TestBlue").unwrap().spot);

    s.execute("prefs.set", &json!({"key": "updateLinks", "value": "askWhenModified"})).unwrap();
    s.execute("document.open", &json!({"path": saved})).unwrap();
    assert_eq!(s.execute("links.list", &json!({})).unwrap()["links"][0]["preview"], true);
    let result = s.execute("links.embed", &json!({"ids": placed["ids"]})).unwrap();
    assert_eq!(result["embedded"], placed["ids"]);
    assert!(result["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("TestBlue")), "{result}");
    assert!(!s.doc().unwrap().doc.swatch("TestBlue").unwrap().spot);
}

#[test]
fn a_document_that_read_a_spot_psd_without_its_plates_gets_their_swatches_once() {
    let dir = vectorcraft_testkit::TempDir::new("psd-older-preview");
    let bytes = wide_spot_psd([127, 255]);
    let path = write_file(&dir, "spots.psd", &bytes);
    let (older, saved) = (dir.join("older.vectorcraft"), dir.join("saved.vectorcraft"));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 40})).unwrap();
    let id = with_an_older_preview(&path, &bytes, &mut s);
    s.execute("document.save", &json!({"path": older})).unwrap();

    s.execute("document.open", &json!({"path": older})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(spot_inks(d), [Some(true); 2]);
    let NodeKind::Image(im) = &d.node(id).unwrap().kind else { panic!("a linked image") };
    assert_eq!(d.image_blob(im).unwrap().separated().unwrap().coverage("TestBlue", &|_| true), [128, 0].repeat(200));
    let pdf = exported(&mut s, json!({"format": "pdf", "preserveEditing": false}));
    assert_eq!(spot_inks(&vectorcraft_pdf::import(&pdf).unwrap()), [Some(true); 2]);

    // The swatch of a plate that the document has had stays deleted.
    s.execute("swatch.delete", &json!({"name": "TestBlue"})).unwrap();
    s.execute("document.save", &json!({"path": saved})).unwrap();
    s.execute("document.open", &json!({"path": saved})).unwrap();
    let d = &s.doc().unwrap().doc;
    let NodeKind::Image(im) = &d.node(id).unwrap().kind else { panic!("a linked image") };
    assert!(d.image_blob(im).unwrap().is_psd_separated());
    assert_eq!(spot_inks(d), [Some(true), None]);

    // The file was gone when the document opened, and is back for the export.
    let away = dir.join("away.psd");
    std::fs::rename(&path, &away).unwrap();
    let opened = s.execute("document.open", &json!({"path": older})).unwrap();
    assert_eq!(opened["missingLinks"][0]["ids"], json!([id.0]));
    std::fs::rename(&away, &path).unwrap();
    let pdf = exported(&mut s, json!({"format": "pdf", "preserveEditing": false}));
    assert_eq!(spot_inks(&vectorcraft_pdf::import(&pdf).unwrap()), [Some(true); 2]);
    assert_eq!(spot_inks(&s.doc().unwrap().doc), [None; 2]);
}

/// Another working CMYK space gives the pixels of a linked RGB file other process inks. The swatch of a
/// plate that the document has had stays deleted then too, in the document and in an export of it. The
/// document can also come from an earlier version of the app: from one that read only the merged image of
/// the file, or from one whose preview of the plates doesn't tell of them.
#[test]
fn a_deleted_spot_swatch_stays_deleted_in_another_working_cmyk_space() {
    if !crate::tests::in_own_process("cmd::fileio::tests_psdread::a_deleted_spot_swatch_stays_deleted_in_another_working_cmyk_space") {
        return;
    }
    use vectorcraft_color::cms;

    let dir = vectorcraft_testkit::TempDir::new("psd-recolored-plates");
    let bytes = even_spot_psd([35, 132, 203, 127, 255, 64], &[]);
    let path = write_file(&dir, "spots.psd", &bytes);
    let (saved, away) = (dir.join("saved.vectorcraft"), dir.join("away.psd"));
    let shown = |d: &Document, id: NodeId| {
        let NodeKind::Image(im) = &d.node(id).unwrap().kind else { panic!("a linked image") };
        d.image_blob(im).unwrap().clone()
    };
    let plates = |s: &Session, id: NodeId| shown(&s.doc().unwrap().doc, id).separated().unwrap();
    let previews = [("of this version", false, false), ("made without the plates", true, false), ("that doesn't tell of its plates", false, true)];
    for (preview, merged_only, unmarked) in previews {
        let mut s = Session::new();
        s.execute("edit.colorSettings", &json!({"cmyk": cms::GENERIC_CMYK})).unwrap();
        s.execute("file.new", &json!({"width": 400, "height": 40})).unwrap();
        let id = if merged_only {
            let id = with_an_older_preview(&path, &bytes, &mut s);
            s.execute("document.save", &json!({"path": saved})).unwrap();
            s.execute("document.open", &json!({"path": saved})).unwrap();
            id
        } else {
            NodeId(s.execute("file.place", &json!({"path": path, "link": true})).unwrap()["ids"][0].as_u64().unwrap())
        };
        assert_eq!(spot_inks(&s.doc().unwrap().doc), [Some(true); 2], "a preview {preview}");
        s.execute("swatch.delete", &json!({"name": "TestBlue"})).unwrap();
        let before = plates(&s, id);
        if unmarked {
            s.edit("Earlier version", |d, _| {
                let image = shown(d, id);
                store_an_unmarked_preview(d, id, image);
                Ok(())
            })
            .unwrap();
        }
        s.execute("document.save", &json!({"path": saved})).unwrap();

        s.execute("edit.colorSettings", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
        s.execute("document.open", &json!({"path": saved})).unwrap();
        assert_ne!(plates(&s, id), before, "the other space gives other process inks");
        assert_eq!(spot_inks(&s.doc().unwrap().doc), [Some(true), None], "a preview {preview}");

        // The file was gone when the document opened, and is back for the export.
        std::fs::rename(&path, &away).unwrap();
        s.execute("document.open", &json!({"path": saved})).unwrap();
        assert!(shown(&s.doc().unwrap().doc, id).is_proxy(), "a preview {preview}");
        std::fs::rename(&away, &path).unwrap();
        let pdf = exported(&mut s, json!({"format": "pdf", "preserveEditing": false}));
        assert_eq!(spot_inks(&vectorcraft_pdf::import(&pdf).unwrap()), [Some(true), None], "an export, a preview {preview}");
    }
}

/// Versions of the app up to 0.27 stored the merged image of a linked spot PSD without the profile of the
/// file. A document that has that image gets the swatches of the plates when it opens, also when other
/// links show the same file with its plates.
#[test]
fn a_spot_psd_stored_without_its_profile_gets_its_swatches() {
    let dir = vectorcraft_testkit::TempDir::new("psd-older-untagged");
    let bytes = even_spot_psd([200, 40, 90, 127, 255, 64], &icc_resource(&swapped_rgb_profile()));
    let path = write_file(&dir, "spots.psd", &bytes);
    let saved = dir.join("older.vectorcraft");
    let mut untagged = vec![];
    image::RgbaImage::from_pixel(400, 1, image::Rgba([200, 40, 90, 255]))
        .write_with_encoder(image::codecs::png::PngEncoder::new(&mut untagged))
        .unwrap();
    let untagged = ImageBlob::png(untagged);
    assert_ne!(untagged.content_key(), psd_composite(&bytes).unwrap().key, "the merged image has the profile now");
    for beside_others in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 40})).unwrap();
        // One link below the older image and one above it, so that a link with the plates is read first.
        if beside_others {
            s.execute("file.place", &json!({"path": path, "link": true})).unwrap();
        }
        let id = with_an_older_image(&path, untagged.clone(), &mut s);
        if beside_others {
            s.execute("file.place", &json!({"path": path, "link": true})).unwrap();
        }
        s.edit("Earlier version", |d, _| {
            d.swatches.retain(|swatch| !swatch.spot);
            Ok(())
        })
        .unwrap();
        s.execute("document.save", &json!({"path": saved})).unwrap();

        s.execute("document.open", &json!({"path": saved})).unwrap();
        let d = &s.doc().unwrap().doc;
        let NodeKind::Image(im) = &d.node(id).unwrap().kind else { panic!("a linked image") };
        assert!(d.image_blob(im).unwrap().is_psd_separated(), "beside others: {beside_others}");
        assert_eq!(spot_inks(d), [Some(true); 2], "beside others: {beside_others}");
    }
}

#[test]
fn a_process_swatch_named_like_a_plate_stays_when_an_older_preview_is_read_again() {
    let dir = vectorcraft_testkit::TempDir::new("psd-older-preview-conflict");
    let bytes = wide_spot_psd([127, 255]);
    let path = write_file(&dir, "spots.psd", &bytes);
    let saved = dir.join("older.vectorcraft");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 40})).unwrap();
    s.execute("swatch.new", &json!({"name": "TestBlue", "color": "#ff00ff"})).unwrap();
    with_an_older_preview(&path, &bytes, &mut s);
    s.execute("document.save", &json!({"path": saved})).unwrap();

    let opened = s.execute("document.open", &json!({"path": saved})).unwrap();
    let warnings = opened["warnings"].as_array().unwrap();
    assert_eq!(warnings.iter().filter(|w| w.as_str().unwrap().contains("`TestBlue` is kept")).count(), 1, "{warnings:?}");
    assert_eq!(spot_inks(&s.doc().unwrap().doc), [Some(true), Some(false)]);
}

/// The plate names of a link can give two plates one name. When the document opens, the image keeps its
/// preview then, and a warning names the file and the reason, also when the file has changed.
#[test]
fn reopening_an_older_psd_preview_warns_when_plate_names_conflict() {
    use crate::cmd::links::{LinkBase, resolve};

    let dir = vectorcraft_testkit::TempDir::new("psd-older-preview-rename");
    let bytes = wide_spot_psd([127, 255]);
    let path = write_file(&dir, "spots.psd", &bytes);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 40})).unwrap();
    let id = with_an_older_preview(&path, &bytes, &mut s);
    s.edit("Stored plate name", |d, _| {
        let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind else { panic!("a linked image") };
        im.link.as_mut().unwrap().plate_names.insert("TestBlue".into(), "TestUnderbase".into());
        Ok(())
    })
    .unwrap();

    for modified in [false, true] {
        if modified {
            std::fs::write(&path, wide_spot_psd([0, 255])).unwrap();
            std::fs::File::options().write(true).open(&path).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
        }
        let mut doc = s.doc().unwrap().doc.as_ref().clone();
        let resolved = resolve(&mut doc, LinkBase::file(None), true, false);
        assert_eq!(resolved.missing.len(), 1, "modified: {modified}");
        assert_eq!(resolved.missing[0]["ids"], json!([id.0]), "modified: {modified}");
        assert_eq!(resolved.updated.len(), 0, "modified: {modified}");
        assert_eq!(resolved.warnings, ["spots.psd: image plate names cannot be stored"], "modified: {modified}");
        let NodeKind::Image(im) = &doc.node(id).unwrap().kind else { panic!("a linked image") };
        assert!(doc.image_blob(im).unwrap().is_proxy(), "modified: {modified}");
    }
}

/// A spot PSD that was gone when its document opened is back for the output, which reads its plates. An
/// export, a print job and the export of a document that places it say once that a process swatch has the
/// name of a plate.
#[test]
fn output_warns_once_of_a_swatch_conflict_when_a_spot_psd_returns() {
    let dir = vectorcraft_testkit::TempDir::new("psd-output-swatch-conflict");
    let bytes = wide_spot_psd([127, 255]);
    let path = write_file(&dir, "spots.psd", &bytes);
    let away = dir.join("away.psd");
    let saved = dir.join("older.vectorcraft");
    let mut direct = Session::new();
    direct.execute("file.new", &json!({"width": 400, "height": 40})).unwrap();
    direct.execute("swatch.new", &json!({"name": "TestBlue", "color": "#ff00ff"})).unwrap();
    with_an_older_preview(&path, &bytes, &mut direct);
    direct.execute("document.save", &json!({"path": saved})).unwrap();

    std::fs::rename(&path, &away).unwrap();
    direct.execute("document.open", &json!({"path": saved})).unwrap();
    assert_eq!(spot_inks(&direct.doc().unwrap().doc), [None, Some(false)]);
    let mut nested = Session::new();
    nested.execute("file.new", &json!({"width": 400, "height": 40})).unwrap();
    let placed = nested.execute("file.place", &json!({"path": saved, "link": true})).unwrap();
    assert_eq!(placed["linked"], true, "{placed}");
    std::fs::rename(&away, &path).unwrap();

    let export =
        |s: &mut Session, name| s.execute("document.export", &json!({"format": "pdf", "path": dir.join(name), "preserveEditing": false})).unwrap();
    let exported = export(&mut direct, "direct.pdf");
    let printed = direct.execute("file.print", &json!({"format": "pdf"})).unwrap();
    let placed_export = export(&mut nested, "nested.pdf");
    for (how, result) in [("export", exported), ("print", printed), ("placed export", placed_export)] {
        let warnings = result["warnings"].as_array().unwrap();
        let conflicts = warnings.iter().filter(|w| w.as_str().is_some_and(|w| w.contains("`TestBlue` is kept")));
        assert_eq!(conflicts.count(), 1, "{how}: {warnings:?}");
    }
}

/// A document that is read twice while it opens keeps what the first read showed of a file that is gone
/// by the second.
#[test]
fn a_second_read_gets_the_spot_swatches_that_the_first_one_added() {
    use crate::cmd::links::{LinkBase, give_back, resolve, resolve_with_first_read};

    let dir = vectorcraft_testkit::TempDir::new("psd-second-read");
    let bytes = wide_spot_psd([127, 255]);
    let path = write_file(&dir, "spots.psd", &bytes);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 40})).unwrap();
    with_an_older_preview(&path, &bytes, &mut s);
    let older = s.doc().unwrap().doc.as_ref().clone();
    let base = LinkBase::file(None);
    let mut first = older.clone();
    assert_eq!(resolve(&mut first, base, false, false).missing.len(), 0);
    assert_eq!(spot_inks(&first), [Some(true); 2]);

    std::fs::remove_file(&path).unwrap();
    let mut second = older;
    let mut links = resolve_with_first_read(&mut second, base, false, false, Some(&first));
    assert_eq!((links.missing.len(), spot_inks(&second)), (1, [None; 2]));
    assert_eq!(give_back(&mut second, &first, |id| [id], &mut links, false, None).len(), 1);
    assert_eq!((links.missing.len(), spot_inks(&second)), (0, [Some(true); 2]));
}

#[test]
fn unembed_leaves_a_deleted_spot_swatch_out() {
    let dir = vectorcraft_testkit::TempDir::new("psd-unembed-swatch");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 24, "height": 24})).unwrap();
    let file = json!({"name": "spots.psd", "dataBase64": vectorcraft_format::base64_encode(&spot_psd([127, 255]))});
    let placed = s.execute("file.place", &file).unwrap();
    assert_eq!(spot_inks(&s.doc().unwrap().doc), [Some(true); 2]);
    s.execute("swatch.delete", &json!({"name": "TestBlue"})).unwrap();
    s.execute("links.unembed", &json!({"ids": placed["ids"], "path": dir.join("plates.tif")})).unwrap();
    let d = &s.doc().unwrap().doc;
    let NodeKind::Image(im) = &d.node(NodeId(placed["ids"][0].as_u64().unwrap())).unwrap().kind else { panic!("a linked image") };
    assert!(im.link.is_some() && d.image_blob(im).unwrap().is_psd_separated());
    assert_eq!(spot_inks(d), [Some(true), None]);
}

#[test]
fn a_raster_opacity_mask_on_a_spot_psd_preserves_its_named_inks() {
    let dir = vectorcraft_testkit::TempDir::new("psd-raster-mask");
    let resources = spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue");
    let art = psd(1, 7, (2, 1), 8, 4, &[], &resources, &[], &raw(&[&[255; 2], &[255; 2], &[255; 2], &[255; 2], &[0; 2], &[255; 2], &[64; 2]]));
    let art = write_file(&dir, "art.psd", &art);
    let mask = psd(1, 3, (2, 1), 8, 3, &[], &[], &[], &raw(&[&[255, 0][..]; 3]));
    let mask = write_file(&dir, "mask.psd", &mask);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":48,"height":48,"colorMode":"cmyk"})).unwrap();
    let mut ids = Vec::new();
    for path in [art, mask] {
        let placed = s.execute("file.place", &json!({"path":path,"link":true,"rect":[8,8,32,32]})).unwrap();
        ids.push(placed["ids"][0].clone());
    }
    s.execute("transparency.makeOpacityMask", &json!({"ids":ids,"clip":true})).unwrap();
    for distort in [false, true] {
        if distort {
            s.execute("object.distort", &json!({"ids":[ids[0]],"corners":[[8,8],[38,10],[40,36],[12,40]]})).unwrap();
        }
        let pdf = exported(&mut s, json!({"format":"pdf","preserveEditing":false}));
        let back = vectorcraft_pdf::import(&pdf).unwrap();
        for name in ["TestUnderbase", "TestBlue"] {
            assert!(back.swatch(name).is_some_and(|s| s.spot), "{name} survives with distort={distort}");
        }
    }
}

#[test]
fn opening_a_spot_psd_uses_working_cmyk_and_placing_uses_document_cmyk() {
    if !crate::tests::in_own_process("cmd::fileio::tests_psdread::opening_a_spot_psd_uses_working_cmyk_and_placing_uses_document_cmyk") {
        return;
    }
    use vectorcraft_color::cms;
    let profile = cms::icc_bytes(cms::GENERIC_CMYK).unwrap();
    let resources = [spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue"), resource(1039, b"", &profile)].concat();
    let bytes = psd(1, 7, (1, 1), 8, 4, &[], &resources, &[], &raw(&[&[255], &[255], &[255], &[255], &[255], &[255], &[0]]));
    let dir = vectorcraft_testkit::TempDir::new("psd-open-color");
    let path = write_file(&dir, "profiled.psd", &bytes);
    let mut s = Session::new();
    s.execute("edit.colorSettings", &json!({"cmyk":cms::GENERIC_CMYK})).unwrap();
    s.execute("document.open", &json!({"path":path})).unwrap();
    let spot_color = |s: &Session| s.doc().unwrap().doc.swatch("TestBlue").unwrap().paint.color().unwrap();
    let working = spot_color(&s);

    s.execute("file.new", &json!({"width":24,"height":24,"colorMode":"cmyk"})).unwrap();
    s.execute("edit.assignProfile", &json!({"cmyk":cms::DEVICE_CMYK})).unwrap();
    s.execute("file.place", &json!({"path":path,"link":true})).unwrap();
    assert_ne!(spot_color(&s), working, "placing uses the assigned document profile");
    s.execute("document.open", &json!({"path":path})).unwrap();
    assert_eq!(spot_color(&s), working, "opening uses the new document's working space");
    let doc = &s.doc().unwrap().doc;
    assert!(doc.color_profiles.cmyk.is_none());
    doc.visit_images(|_, im| assert_eq!(doc.image_blob(im).unwrap().cmyk_icc_profile().as_deref(), Some(&*profile)));
}

#[test]
fn an_async_spot_psd_place_uses_the_destination_cmyk_profile() {
    if !crate::tests::in_own_process("cmd::fileio::tests_psdread::an_async_spot_psd_place_uses_the_destination_cmyk_profile") {
        return;
    }
    use vectorcraft_color::cms;
    let f = spot_psd([127, 255]);
    let mut s = Session::new();
    s.execute("edit.colorSettings", &json!({"cmyk": cms::GENERIC_CMYK})).unwrap();
    for layers in [false, true] {
        let new = json!({"width": 24, "height": 24, "colorMode": "cmyk"});
        s.execute("file.new", &new).unwrap();
        let params = json!({"name": "spots.psd", "dataBase64": vectorcraft_format::base64_encode(&f), "layers": layers});
        s.execute("file.place", &params).unwrap();
        let ink = |s: &Session| s.doc().unwrap().doc.swatch("TestBlue").unwrap().paint.color().unwrap();
        let generic = ink(&s);
        let target = s.execute("file.new", &new).unwrap()["index"].clone();
        let job = s.prepare_place(&params).unwrap();
        s.execute("file.new", &new).unwrap();
        s.execute("edit.assignProfile", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
        s.execute("file.place", &params).unwrap();
        assert_ne!(ink(&s), generic, "the other document uses a different profile");
        let read = job.read().unwrap();
        s.execute("document.activate", &json!({"index": target})).unwrap();
        s.place_read(read).unwrap();
        assert_eq!(ink(&s), generic, "layers: {layers}");

        s.execute("file.new", &new).unwrap();
        let read = s.prepare_place(&params).unwrap().read().unwrap();
        s.execute("edit.assignProfile", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
        let error = s.place_read(read).unwrap_err().to_string();
        assert!(error.contains("color settings changed"), "{error}");
        assert!(s.doc().unwrap().doc.swatch("TestBlue").is_none());
        s.execute("file.place", &params).unwrap();
        assert_ne!(ink(&s), generic, "layers: {layers}; retried under the new profile");
    }
}

#[test]
fn an_async_cmyk_psd_with_alpha_follows_a_changed_profile() {
    if !crate::tests::in_own_process("cmd::fileio::tests_psdread::an_async_cmyk_psd_with_alpha_follows_a_changed_profile") {
        return;
    }
    use vectorcraft_color::cms;
    let file = psd(1, 5, (1, 1), 8, 4, &[], &[], &layer_count(-1, false), &raw(&[&[0], &[255], &[255], &[255], &[128]]));
    let mut s = Session::new();
    s.execute("edit.colorSettings", &json!({"cmyk": cms::GENERIC_CMYK})).unwrap();
    let new = json!({"width": 24, "height": 24, "colorMode": "cmyk"});
    let params = json!({"name": "alpha.psd", "dataBase64": vectorcraft_format::base64_encode(&file)});
    let images = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let mut images = vec![];
        d.visit_images(|_, im| images.push(d.image_blob(im).unwrap().bytes.clone()));
        images
    };
    s.execute("file.new", &new).unwrap();
    s.execute("file.place", &params).unwrap();
    let generic = images(&s);
    s.execute("file.new", &new).unwrap();
    s.execute("edit.assignProfile", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
    s.execute("file.place", &params).unwrap();
    let assigned = images(&s);
    assert_eq!(assigned.len(), 1);
    assert_ne!(assigned, generic, "the profile changes the pixels");

    s.execute("file.new", &new).unwrap();
    let read = s.prepare_place(&params).unwrap().read().unwrap();
    s.execute("edit.assignProfile", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
    s.place_read(read).unwrap();
    assert_eq!(images(&s), assigned, "the pixels of a place under the new profile");
}

#[test]
fn an_async_rgb_psd_without_spots_places_after_a_cmyk_profile_change() {
    if !crate::tests::in_own_process("cmd::fileio::tests_psdread::an_async_rgb_psd_without_spots_places_after_a_cmyk_profile_change") {
        return;
    }
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 8, "height": 8})).unwrap();
    let f = psd(1, 3, (1, 1), 8, 3, &[], &[], &[], &raw(&[&[128], &[64], &[32]]));
    let read = s.prepare_place(&json!({"name": "rgb.psd", "dataBase64": vectorcraft_format::base64_encode(&f)})).unwrap().read().unwrap();
    s.execute("edit.assignProfile", &json!({"cmyk":vectorcraft_color::cms::DEVICE_CMYK})).unwrap();
    let placed = s.place_read(read).unwrap();
    assert_eq!(placed["ids"].as_array().unwrap().len(), 1);
}

#[test]
fn reopening_a_preview_linked_to_a_spot_psd_uses_the_links_document_profile() {
    if !crate::tests::in_own_process("cmd::fileio::tests_psdread::reopening_a_preview_linked_to_a_spot_psd_uses_the_links_document_profile") {
        return;
    }
    use vectorcraft_color::cms;

    let dir = vectorcraft_testkit::TempDir::new("psd-reopen-color");
    let pixels = [vec![35; 400], vec![132; 400], vec![203; 400], vec![127; 400], vec![255; 400], vec![64; 400]];
    let bytes = psd(
        1,
        6,
        (400, 1),
        8,
        3,
        &[],
        &spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue"),
        &[],
        &raw(&pixels.each_ref().map(Vec::as_slice)),
    );
    let psd = write_file(&dir, "spots.psd", &bytes);
    let saved = dir.join("spots.vectorcraft");
    let mut s = Session::new();
    s.execute("edit.colorSettings", &json!({"cmyk": cms::GENERIC_CMYK})).unwrap();
    s.execute("file.new", &json!({"width": 400, "height": 40, "colorMode": "cmyk"})).unwrap();
    s.execute("edit.assignProfile", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
    s.execute("file.place", &json!({"path": psd, "link": true})).unwrap();
    let plates = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let mut data = None;
        d.visit_images(|_, im| {
            let blob = d.image_blob(im).unwrap();
            assert!(blob.proxy.is_some(), "saving the link can keep just a preview");
            data = blob.separated();
        });
        data.unwrap()
    };
    let before = plates(&s);
    s.execute("document.save", &json!({"path": saved})).unwrap();
    s.execute("file.new", &json!({"width": 24, "height": 24, "colorMode": "cmyk"})).unwrap();
    s.execute("document.open", &json!({"path": saved})).unwrap();
    assert_eq!(plates(&s), before, "the linked PSD is decoded again in the reopened document's CMYK space");
}

#[test]
fn placing_art_linked_to_a_spot_psd_uses_the_receiving_documents_cmyk_profile() {
    if !crate::tests::in_own_process("cmd::fileio::tests_psdread::placing_art_linked_to_a_spot_psd_uses_the_receiving_documents_cmyk_profile") {
        return;
    }
    use vectorcraft_color::cms;

    let dir = vectorcraft_testkit::TempDir::new("placed-art-with-spot-psd");
    let psd = write_file(&dir, "spots.psd", &spot_psd([255, 127]));
    // A generated PostScript AI fixture names the local PSD without embedding its pixels.
    let ai = b"%!PS-Adobe-3.0 EPSF-3.0\n%%Creator: VectorCraft test\n%AI5_FileFormat 4.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n\
        %%BeginProlog\n/Lb {10 {pop} repeat} def /Ln {pop} def /LB {} def /A {pop} def /k {setcmykcolor} def\n\
        /XG {pop pop} def /XF {13 {pop} repeat} def\n/m {moveto} def /L {lineto} def /f {closepath fill} def\n%%EndProlog\n\
        %AI5_BeginLayer\n1 1 1 1 0 0 0 79 128 255 Lb\n(Front) Ln\n0 A\n0 0 0 1 k\n10 10 m 15 15 L 15 10 L f\n\
        %AI5_File:\n%AI5_BeginRaster\n(spots.psd) 0 XG\n[2 0 0 3 20 80] 0 0 2 1 2 1 8 3 0 0 0 0 XF\n%AI5_EndRaster\n\
        LB\n%AI5_EndLayer--\nshowpage\n%%EOF\n";
    let ai = write_file(&dir, "front.ai", ai);
    let mut s = Session::new();
    s.execute("edit.colorSettings", &json!({"cmyk": cms::GENERIC_CMYK})).unwrap();
    let new = json!({"width": 100, "height": 100, "colorMode": "cmyk"});
    let print_planes = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let mut plates = vec![];
        d.visit_images(|_, im| plates.push(d.image_blob(im).unwrap().separated().unwrap()));
        plates
    };
    s.execute("file.new", &new).unwrap();
    s.execute("file.place", &json!({"path": psd, "link": false})).unwrap();
    let working = print_planes(&s);
    s.execute("file.new", &new).unwrap();
    s.execute("edit.assignProfile", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
    s.execute("file.place", &json!({"path": psd, "link": false})).unwrap();
    let assigned = print_planes(&s);
    assert_ne!(assigned, working);
    s.execute("file.new", &new).unwrap();
    s.execute("edit.assignProfile", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
    s.execute("file.place", &json!({"path": ai, "link": false})).unwrap();
    assert_eq!(print_planes(&s), assigned);

    // Both editable art and linked documents must retry under the current profile.
    for link in [false, true] {
        s.execute("file.new", &new).unwrap();
        let params = json!({"path": ai, "link": link});
        let read = s.prepare_place(&params).unwrap().read().unwrap();
        s.execute("edit.assignProfile", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
        let error = s.place_read(read).unwrap_err().to_string();
        assert!(error.contains("color settings changed"), "{error}");
        assert!(s.doc().unwrap().selection.objects.is_empty());
        s.execute("file.place", &params).unwrap();
        if link {
            let d = &s.doc().unwrap().doc;
            let mut nested = vec![];
            d.visit_placed(|_, placed| {
                let blob = &d.images[&placed.key];
                let source = vectorcraft_doc::placed_document::read(placed, &blob.bytes).unwrap();
                nested.extend(source.doc.images.values().filter_map(|b| b.separated()));
            });
            assert_eq!(nested, assigned);
        } else {
            assert_eq!(print_planes(&s), assigned);
        }
    }
}

#[test]
fn applying_profile_defaults_reads_linked_spot_art_in_the_receiving_profile() {
    if !crate::tests::in_own_process("cmd::fileio::tests_psdread::applying_profile_defaults_reads_linked_spot_art_in_the_receiving_profile") {
        return;
    }
    use vectorcraft_color::cms;

    let dir = vectorcraft_testkit::TempDir::new("profile-linked-spot-psd");
    let samples = [vec![255; 400], vec![255; 400], vec![255; 400], vec![0; 400], vec![255; 400], vec![127; 400]];
    let file = psd(
        1,
        6,
        (400, 1),
        8,
        3,
        &[],
        &spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue"),
        &[],
        &raw(&samples.each_ref().map(Vec::as_slice)),
    );
    let psd = write_file(&dir, "spots.psd", &file);
    let mut s = Session::new();
    s.attach_new_doc_profiles(dir.join("profiles"));
    s.execute("edit.colorSettings", &json!({"cmyk": cms::GENERIC_CMYK})).unwrap();
    s.execute("file.newProfiles.edit", &json!({"name": "Print"})).unwrap();
    s.execute("edit.assignProfile", &json!({"cmyk": cms::DEVICE_CMYK})).unwrap();
    let image = s.execute("file.place", &json!({"path": psd, "link": true})).unwrap()["ids"][0].clone();
    s.execute("object.pattern.make", &json!({"ids": [image], "name": "Spot Tile", "edit": false})).unwrap();
    let shape = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 72, "height": 72})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"ids": [shape], "swatch": "Spot Tile"})).unwrap();
    s.execute("graphicStyle.redefine", &json!({"name": "Default Graphic Style"})).unwrap();
    s.execute("document.save", &json!({})).unwrap();
    let new = json!({"width": 100, "height": 100, "colorMode": "cmyk"});
    let plates = |s: &Session| {
        let mut images = s.doc().unwrap().doc.images.values().filter_map(|image| image.separated());
        let first = images.next().unwrap();
        assert!(images.next().is_none());
        first
    };
    s.execute("file.new", &new).unwrap();
    s.execute("file.place", &json!({"path": psd, "link": false})).unwrap();
    let direct = plates(&s);
    s.execute("file.new", &new).unwrap();
    s.execute("file.newProfiles.applyDefaults", &json!({"name": "Print"})).unwrap();
    assert_eq!(plates(&s), direct);
}

#[test]
fn a_spot_psd_leaves_out_a_clipping_path_it_cannot_store() {
    let corner = [0.123456789, 0.87654321];
    for (subpaths, kept) in [(1, true), (8, false)] {
        let points = vec![corner; 60_000];
        let outline = saved_path(false, &vec![(true, points.as_slice()); subpaths]);
        let resources =
            [resource(2000, b"Outline", &outline), clipping_name(b"Outline"), spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue")].concat();
        let f = psd(1, 6, (1, 1), 8, 3, &[], &resources, &[], &raw(&[&[255], &[255], &[255], &[0], &[255], &[64]]));
        let img = raster_image(&f).unwrap();
        assert!(img.blob.is_psd_separated());
        let parsed = clipping_path(&f).unwrap();
        assert_eq!(serde_json::to_vec(&parsed).unwrap().len() <= 16 << 20, kept);
        let stored = img.blob.separated_clip();
        assert_eq!(stored.is_some(), kept);
        assert_eq!(img.clip.is_some(), kept);
        assert_eq!(img.clip.map(|(path, _)| path), stored);
        assert_eq!(img.note.as_deref().is_some_and(|note| note.contains("clipping path")), !kept);
    }
}

#[test]
fn a_psd_tiff_keeps_plates_when_its_clipping_path_needs_more_than_sixteen_mib_of_metadata() {
    let points = vec![[0.123456789, 0.87654321]; 50_000];
    let outline = saved_path(false, &[(true, points.as_slice()); 4]);
    let resources =
        [resource(2000, b"Outline", &outline), clipping_name(b"Outline"), spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue")].concat();
    let f = psd(1, 6, (24, 24), 8, 3, &[], &resources, &[], &raw(&[&[255; 576], &[255; 576], &[255; 576], &[0; 576], &[255; 576], &[64; 576]]));
    let parsed = clipping_path(&f).unwrap();
    assert!((8 << 20..=16 << 20).contains(&serde_json::to_vec(&parsed).unwrap().len()));

    let dir = vectorcraft_testkit::TempDir::new("psd-unembed-large-clip");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 24, "height": 24})).unwrap();
    let placed = s.execute("file.place", &json!({"name": "spots.psd", "dataBase64": vectorcraft_format::base64_encode(&f)})).unwrap();
    let path = dir.join("spots.tif");
    s.execute("links.unembed", &json!({"id": placed["image"], "path": path})).unwrap();

    let check = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let mut shown = 0;
        d.visit_images(|_, im| {
            let blob = d.image_blob(im).unwrap();
            assert_eq!(blob.separated_clip().as_ref(), Some(&parsed));
            assert_eq!(blob.separated().unwrap().spots().count(), 2);
            shown += 1;
        });
        assert_eq!(shown, 1);
    };
    check(&s);
    s.execute("document.open", &json!({"path": path})).unwrap();
    check(&s);
    s.execute("file.new", &json!({"width": 24, "height": 24})).unwrap();
    s.execute("file.place", &json!({"path": path})).unwrap();
    check(&s);
}

#[test]
fn only_a_psd_derived_tiff_imports_its_plate_names_as_swatches() {
    let psd = raster_image(&spot_psd([127, 255])).unwrap().blob;
    let plates = psd.separated().unwrap();
    let plain = ImageBlob::separated_tiff(&plates, None, &[]).unwrap();
    for (blob, from_psd) in [(plain, false), (psd, true)] {
        let file = json!({"name": "plates.tif", "dataBase64": vectorcraft_format::base64_encode(&blob.bytes)});
        let mut s = Session::new();
        s.execute("document.open", &file).unwrap();
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.swatch("TestBlue").map(|w| w.spot), from_psd.then_some(true));
        assert_eq!(d.images.values().next().unwrap().separated().unwrap().coverage("TestBlue", &|_| true), [128, 0]);

        s.execute("file.new", &json!({"width": 8, "height": 8})).unwrap();
        s.execute("swatch.new", &json!({"name": "TestBlue", "color": "#ff00ff"})).unwrap();
        let placed = s.execute("file.place", &file).unwrap();
        let warnings = placed["warnings"].as_array().unwrap();
        assert_eq!(warnings.iter().any(|w| w.as_str().unwrap().contains("TestBlue")), from_psd);
        let d = &s.doc().unwrap().doc;
        assert!(!d.swatch("TestBlue").unwrap().spot);
        assert_eq!(d.swatch("TestUnderbase").map(|w| w.spot), from_psd.then_some(true));
    }
}

#[test]
fn an_updated_or_relinked_tiff_adds_the_swatches_that_placing_it_adds() {
    let psd = raster_image(&spot_psd([127, 255])).unwrap().blob;
    let plain = ImageBlob::separated_tiff(&psd.separated().unwrap(), None, &[]).unwrap();
    let no_plates = ImageBlob::cmyk_tiff(&vectorcraft_doc::cmyk::Inks { width: 2, height: 1, data: vec![0; 8] }).unwrap();
    let dir = vectorcraft_testkit::TempDir::new("separated-tiff-links");
    for (blob, from_psd) in [(plain, false), (psd, true)] {
        for command in ["links.update", "links.relink"] {
            let path = write_file(&dir, "plates.tif", &no_plates.bytes);
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 8, "height": 8})).unwrap();
            let placed = s.execute("file.place", &json!({"path": path, "link": true})).unwrap();
            write_file(&dir, "plates.tif", &blob.bytes);
            let mut params = json!({"ids": placed["ids"]});
            if command == "links.relink" {
                params["path"] = json!(path);
            }
            s.execute(command, &params).unwrap();
            let d = &s.doc().unwrap().doc;
            let mut blue = vec![];
            d.visit_images(|_, im| blue = d.image_blob(im).unwrap().separated().unwrap().coverage("TestBlue", &|_| true));
            assert_eq!(blue, [128, 0], "{command} reads the plates");
            assert_eq!(spot_inks(d), [from_psd.then_some(true); 2], "{command}, from a PSD file: {from_psd}");
        }
    }
}

#[test]
fn a_tiff_with_a_cmyk_profile_at_the_limit_opens_and_places_with_both_spots() {
    use vectorcraft_doc::separated::{InkPlate, Separated};

    let size = vectorcraft_doc::cmyk::MAX_ICC;
    let mut profile = vec![0u8; size];
    profile[..4].copy_from_slice(&(size as u32).to_be_bytes());
    profile[12..16].copy_from_slice(b"prtr");
    profile[16..20].copy_from_slice(b"CMYK");
    profile[36..40].copy_from_slice(b"acsp");
    let plates = Separated::new(
        2,
        1,
        vec![
            InkPlate { name: "PressBlue".into(), cmyk: [1.0, 0.5, 0.0, 0.0], data: vec![37, 128] },
            InkPlate { name: "PressOrange".into(), cmyk: [0.0, 0.5, 1.0, 0.0], data: vec![191, 250] },
        ],
    )
    .unwrap();
    let blob = ImageBlob::psd_separated_tiff(&plates, None, None, Some(&profile)).unwrap();
    let dir = vectorcraft_testkit::TempDir::new("psd-tiff-icc-limit");
    let path = write_file(&dir, "plates.tif", &blob.bytes);
    for command in ["document.open", "file.place"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 8, "height": 8})).unwrap();
        s.execute(command, &json!({"path": path})).unwrap();
        let d = &s.doc().unwrap().doc;
        let mut found = None;
        d.visit_images(|_, im| found = d.image_blob(im).and_then(ImageBlob::separated));
        assert_eq!(found.as_deref(), Some(&plates), "{command} keeps the names and ink samples");
    }
}

#[test]
fn renaming_a_psd_image_plate_keeps_the_source_profile_and_equivalent() {
    let profile = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::GENERIC_CMYK).unwrap();
    let resources = [spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue"), resource(1039, b"", &profile)].concat();
    let art = psd(1, 7, (1, 1), 8, 4, &[], &resources, &[], &raw(&[&[255], &[255], &[255], &[255], &[0], &[255], &[64]]));
    let original = raster_image(&art).unwrap().blob;
    let original_plates = original.separated().unwrap();
    let equivalent = original_plates.psd_equivalent("TestBlue").unwrap();
    let names = std::collections::BTreeMap::from([("TestBlue".into(), "TestBlue 2".into())]);
    let renamed = crate::cmd::links::rename_image_plates(&original, &names).unwrap().unwrap();
    assert!(renamed.is_psd_separated());
    assert_eq!(renamed.cmyk_icc_profile().as_deref(), Some(profile.as_ref()));
    let renamed_plates = renamed.separated().unwrap();
    assert_eq!(renamed_plates.psd_equivalent("TestBlue 2"), Some(equivalent));
    assert_eq!(renamed_plates.coverage("TestBlue 2", &|_| true), original_plates.coverage("TestBlue", &|_| true));
}

#[test]
fn embedding_a_reopened_psd_link_keeps_its_plate_rename() {
    let dir = vectorcraft_testkit::TempDir::new("embed-renamed-psd");
    let file = |blue: [u8; 2]| {
        let resources = spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue");
        let white = [255; 400];
        let blue = blue.repeat(200);
        psd(1, 6, (400, 1), 8, 3, &[], &resources, &[], &raw(&[&white, &white, &white, &white, &white, &blue]))
    };
    let path = write_file(&dir, "plates.psd", &file([127, 255]));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 8, "height": 8})).unwrap();
    let placed = s.execute("file.place", &json!({"path": path, "link": true})).unwrap();
    let id = NodeId(placed["ids"][0].as_u64().unwrap());
    let names = std::collections::BTreeMap::from([("TestBlue".into(), "TestBlue 2".into())]);
    s.edit("Rename linked ink", |doc, _| {
        let (key, mut link) = match &doc.node(id).unwrap().kind {
            NodeKind::Image(im) => (im.key.clone(), im.link.clone().unwrap()),
            _ => panic!("a linked image"),
        };
        let renamed = crate::cmd::links::rename_image_plates(&doc.images[&key], &names).unwrap().unwrap();
        link.plate_names = names;
        let key = renamed.content_key();
        doc.images.insert(key.clone(), renamed);
        let NodeKind::Image(im) = &mut doc.node_mut(id).unwrap().kind else { panic!("a linked image") };
        im.key = key;
        im.link = Some(link);
        Ok(())
    })
    .unwrap();

    let saved = dir.join("placed.vectorcraft").to_string_lossy().into_owned();
    s.execute("prefs.set", &json!({"key":"updateLinks", "value":"askWhenModified"})).unwrap();
    s.execute("document.save", &json!({"path": saved, "includeLinked":false, "pdfCompatible":false})).unwrap();
    std::fs::write(&path, file([64, 0])).unwrap();
    s.execute("document.open", &json!({"path": saved})).unwrap();
    assert_eq!(s.execute("links.list", &json!({})).unwrap()["links"][0]["preview"], true);
    let embedded = s.execute("links.embed", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(embedded["embedded"], json!([id.0]), "{embedded}");
    let d = &s.doc().unwrap().doc;
    let NodeKind::Image(im) = &d.node(id).unwrap().kind else { panic!("an embedded image") };
    assert!(im.link.is_none());
    let held = d.image_blob(im).unwrap().separated().unwrap();
    assert_eq!(held.coverage("TestBlue 2", &|_| true), [191, 255].repeat(200));
    assert_eq!(held.coverage("TestBlue", &|_| true), [0; 400]);
}

#[test]
fn process_equivalents_are_mixed_in_the_spot_psds_embedded_profile() {
    use vectorcraft_color::{
        Color,
        cms::{self, Cms, ColorSettings, IccProfile, Intent},
    };
    let document = Cms::new(&ColorSettings { cmyk: cms::DEVICE_CMYK.into(), ..Default::default() }).unwrap();
    // An actual transformable profile generated by VectorCraft from its own CMYK model.
    let mut profile = cms::icc_bytes(cms::GENERIC_CMYK).unwrap().to_vec();
    // The generated LUT tags are valid in ICC 4.2, which the PDF 1.7 writer can embed.
    profile[9] = 0x20;
    let embedded = IccProfile::from_bytes(None, &profile).unwrap();
    assert!(embedded.usable());
    let resources = [spot_resources(b"\x0cProcess Ink!\x09Selection\x08TestBlue"), resource(1039, b"", &profile)].concat();
    let bytes = psd(1, 7, (2, 1), 8, 4, &[], &resources, &[], &raw(&[&[255; 2], &[255; 2], &[255; 2], &[255; 2], &[0, 255], &[255; 2], &[255, 0]]));
    let swatch = Color::cmyk(0.8, 0.6, 0.0, 0.1);
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":12,"height":12,"colorMode":"cmyk"})).unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).color_profiles.cmyk = Some(cms::DEVICE_CMYK.into());
    s.execute("file.place", &json!({"name":"spots.psd","dataBase64":vectorcraft_format::base64_encode(&bytes)})).unwrap();
    s.execute("swatch.edit", &json!({"name":"Process Ink!","spot":false,"color":{"mode":"cmyk","c":0.8,"m":0.6,"y":0,"k":0.1}})).unwrap();
    s.execute("swatch.delete", &json!({"name":"TestBlue"})).unwrap();
    let pdf = exported(&mut s, json!({"format":"pdf","preserveEditing":false,"compatibility":"1.7","output":{"profiles":"taggedSource"}}));
    let back = vectorcraft_pdf::import(&pdf).unwrap();
    let byte = |v: f32| (v * 255.0).round() as u8;
    let expected: Vec<_> = [document.display_rgb(&swatch), [0.0, 0.0, 1.0]]
        .into_iter()
        .flat_map(|rgb| embedded.from_srgb_with_bpc(rgb, Intent::RelativeColorimetric, document.settings().bpc).unwrap().into_iter().map(byte))
        .collect();
    let mut images = 0;
    back.visit_images(|_, im| {
        let blob = back.image_blob(im).unwrap();
        assert_eq!(blob.cmyk_icc_profile().as_deref(), Some(&*profile));
        let inks = blob.cmyk().unwrap();
        assert_eq!(inks.data.len(), expected.len());
        assert!(inks.data.iter().zip(&expected).all(|(a, b)| a.abs_diff(*b) <= 1), "mixed samples {:?}, expected {:?}", inks.data, expected);
        images += 1;
    });
    assert_eq!(images, 1);
    let settings: vectorcraft_pdf::PrintSettings = serde_json::from_value(json!({"output":{"mode":"separations"}})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let names = vectorcraft_pdf::print_inks(doc, &settings).0;
    let print = vectorcraft_pdf::plan(doc, &vectorcraft_pdf::PrintOptions { settings, ..Default::default() }).unwrap();
    assert_eq!(names.len(), cms::PROCESS_PLATES.len());
    assert_eq!(print.plates.len(), names.len());
    for (index, (name, plate)) in names.iter().zip(&print.plates).enumerate() {
        assert_eq!(name.name, cms::PROCESS_PLATES[index]);
        let mut images = 0;
        plate.visit_images(|_, im| {
            let samples = plate.image_blob(im).unwrap().coverage().unwrap().2;
            assert!(samples[0].abs_diff(expected[index]) <= 1 && samples[1].abs_diff(expected[4 + index]) <= 1, "{}", name.name);
            images += 1;
        });
        assert_eq!(images, 1, "{}", name.name);
    }
}

#[test]
fn a_psd_spot_using_a_process_swatch_converts_to_the_output_profile_once() {
    // One spot on paper white, and a control with the equivalent inks in its process channels.
    let inks = [51, 179, 204, 26];
    let [c, m, y, k] = inks.map(|v| 255 - v);
    let control = psd(1, 4, (1, 1), 8, 4, &[], &[], &[], &raw(&[&[c], &[m], &[y], &[k]]));
    let resources = spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue");
    let spots = psd(1, 6, (1, 1), 8, 3, &[], &resources, &[], &raw(&[&[255], &[255], &[255], &[255], &[255], &[0]]));
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":10,"height":10,"colorMode":"cmyk"})).unwrap();
    let [c, m, y, k] = inks.map(|v| f32::from(v) / 255.0);
    s.execute("swatch.new", &json!({"name":"TestBlue","color":{"mode":"cmyk","c":c,"m":m,"y":y,"k":k}})).unwrap();
    s.execute("file.place", &json!({"name":"control.psd","dataBase64":vectorcraft_format::base64_encode(&control),"at":[0,0]})).unwrap();
    s.execute("file.place", &json!({"name":"spots.psd","dataBase64":vectorcraft_format::base64_encode(&spots),"at":[2,0]})).unwrap();
    let pdf = exported(
        &mut s,
        json!({"format":"pdf","preserveEditing":false,"output":{"conversion":"destination","destination":vectorcraft_color::cms::FOGRA52_CMYK}}),
    );
    let doc = vectorcraft_pdf::import(&pdf).unwrap();
    let mut process = Vec::new();
    doc.visit_images(|n, im| {
        if n.extras().colorize.is_none() {
            process.push(doc.image_blob(im).unwrap().cmyk().unwrap().data);
        }
    });
    assert_eq!(process.len(), 2);
    assert_eq!(process[0], process[1], "the same source CMYK gives the same destination inks");
    assert_ne!(process[0], inks);
}

#[test]
fn psd_spot_channels_warn_when_only_the_composite_can_be_opened() {
    let mut bytes = spot_psd([127, 255]);
    // The two complete spot records remain, but the record length no longer matches the file.
    let name = bytes.windows(b"TestBlue".len()).position(|s| s == b"TestBlue").unwrap();
    bytes[name - 1] = 255;
    let mut s = Session::new();
    for command in ["document.open", "file.place"] {
        let result = s.execute(command, &json!({"name":"damaged.psd", "dataBase64":vectorcraft_format::base64_encode(&bytes)})).unwrap();
        let warnings = result["warnings"].as_array().unwrap();
        assert!(warnings.iter().any(|w| w.as_str().unwrap().contains("PSD spot channels were left out")), "{result}");
    }
}

#[test]
fn incomplete_psd_display_records_warn_but_saved_selections_do_not() {
    let mut s = Session::new();
    for (kind, len, damaged) in [(2, 12, true), (1, 13, false)] {
        let mut display = 1u32.to_be_bytes().to_vec();
        let mut record = [0; 13];
        record[12] = kind;
        display.extend_from_slice(&record[..len]);
        let resources = resource(1077, b"", &display);
        let f = psd(1, 4, (1, 1), 8, 3, &[], &resources, &[], &raw(&[&[255][..]; 4]));
        let params = json!({"name": "display.psd", "dataBase64": vectorcraft_format::base64_encode(&f)});
        for command in ["document.open", "file.place"] {
            let result = s.execute(command, &params).unwrap();
            let warnings = result["warnings"].as_array().unwrap();
            assert_eq!(warnings.iter().any(|w| w.as_str().unwrap().contains("display information is incomplete")), damaged, "{result}");
            assert_eq!(warnings.is_empty(), !damaged, "{result}");
        }
    }
}

#[test]
fn unknown_psd_channel_display_version_reports_uncertainty_about_extra_channels() {
    let mut display = 2u32.to_be_bytes().to_vec();
    let mut selection = [0; 13];
    selection[12] = 1;
    display.extend(selection);
    let resources = resource(1077, b"", &display);
    let f = psd(1, 4, (1, 1), 8, 3, &[], &resources, &[], &raw(&[&[255][..]; 4]));
    let params = json!({"name":"selection.psd", "dataBase64":vectorcraft_format::base64_encode(&f)});
    let mut s = Session::new();
    for command in ["document.open", "file.place"] {
        let r = s.execute(command, &params).unwrap();
        assert_eq!(
            r["warnings"],
            json!(["The PSD's extra channels could not be identified because its channel display information uses an unsupported version"]),
            "{command}"
        );
    }
    let dir = vectorcraft_testkit::TempDir::new("psd-unknown-channels");
    let path = write_file(&dir, "selection.psd", &f);
    s.execute("document.open", &json!({"path":path})).unwrap();
    let error = s.execute("document.export", &json!({"path":path,"format":"psd"})).unwrap_err().to_string();
    assert!(error.contains("acknowledgeLoss"), "{error}");
    assert_eq!(std::fs::read(path).unwrap(), f);
}

/// A document saved without its linked files keeps a linked PSD file's image as a preview, smaller
/// than the file. Reopened after the file's clipping path changed, Update Links still knows the
/// clip group of the old clipping path as the file's and gives it the new one, for an image changed
/// by Perspective Distort or Free Distort and for one that is not.
#[test]
fn update_links_after_reopening_a_psd_preview_keeps_the_spot_plates_and_replaces_the_clip() {
    for (distorted, spots) in [(false, false), (true, false), (false, true), (true, true)] {
        let big = |clip: &[u8]| {
            let mut resources = clip.to_vec();
            let red = vec![255; 80_000];
            let zero = vec![0; 80_000];
            let mut planes = vec![red.as_slice(), zero.as_slice(), zero.as_slice()];
            if spots {
                resources.extend(spot_resources(b"\x0dTestUnderbase\x09Selection\x08TestBlue"));
                planes.extend([zero.as_slice(), red.as_slice(), zero.as_slice()]);
            }
            psd(1, planes.len() as u16, (400, 200), 8, 3, &[], &resources, &[], &raw(&planes))
        };
        let dir = vectorcraft_testkit::TempDir::new("psd-preview-clip");
        let cut = write_file(&dir, "cut.psd", &big(&triangle_resources()));
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
        let r = s.execute("file.place", &json!({"path": cut, "at": [200, 100]})).unwrap();
        let (group, image) = (NodeId(r["ids"][0].as_u64().unwrap()), NodeId(r["image"].as_u64().unwrap()));
        if distorted {
            s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
            s.execute("object.distort", &json!({"corners": [[0, 0], [400, 30], [360, 200], [20, 180]]})).unwrap();
        }
        let node = |s: &Session| s.doc().unwrap().doc.node(image).unwrap().clone();
        let NodeKind::Image(im) = &node(&s).kind else { panic!("an image") };
        assert_eq!(s.doc().unwrap().doc.images[&im.key].is_psd_separated(), spots);
        let corners = node(&s).image_corners().unwrap();
        let doc_path = dir.join("poster.vectorcraft").to_string_lossy().into_owned();
        s.execute("document.save", &json!({"path": doc_path})).unwrap();
        std::fs::write(&cut, big(&square_resources())).unwrap();
        s.execute("document.open", &json!({"path": doc_path})).unwrap();
        let d = &s.doc().unwrap().doc;
        let NodeKind::Image(im) = &d.node(image).unwrap().kind else { panic!("an image") };
        assert!(d.images[&im.key].is_proxy(), "the saved preview shows");
        let r = s.execute("links.update", &json!({"ids": [image.0]})).unwrap();
        assert_eq!(r["updated"], json!([image.0]), "{r}");
        let map = node(&s).image_map().unwrap();
        let squared: Vec<[f64; 2]> = [[100.0, 50.0], [300.0, 50.0], [300.0, 150.0], [100.0, 150.0]]
            .iter()
            .map(|[x, y]| map.apply(craft_geom::Point::new(*x, *y)).unwrap())
            .map(|p| [p.x, p.y])
            .collect();
        let (anchors, even_odd, held) = clip_group(&s.doc().unwrap().doc, group);
        let near =
            anchors.len() == squared.len() && anchors.iter().zip(&squared).all(|(p, q)| (p[0] - q[0]).abs() < 1e-6 && (p[1] - q[1]).abs() < 1e-6);
        assert!(near && even_odd && held == image, "distorted: {distorted}, spots: {spots}: {anchors:?} vs {squared:?}");
        assert_eq!(node(&s).image_corners().unwrap(), corners);
    }
}
