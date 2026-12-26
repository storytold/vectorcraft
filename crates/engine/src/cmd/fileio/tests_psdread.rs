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
            let want = json!([warning]);
            let path = write_file(&dir, name, &file);
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
            let r = s.execute("file.place", &json!({"path": path, "link": true})).unwrap();
            assert_eq!(r["warnings"], want, "{name}: placed");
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
