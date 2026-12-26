//! Reading Photoshop documents (#918): the merged image of every colour mode, depth and
//! compression, PSB files, transparency, the resolution, the clipping path, and damaged files
//! refused without a panic.

use serde_json::{Value, json};
use vectorcraft_doc::{Document, ImageBlob, NodeId, NodeKind};

use super::psdread::{clipping_path, decode};
use super::*;

include!("../../tests/support/cmd/fileio/tests_psdread.rs");

#[test]
fn layered_tiff_resource_scan_respects_allocation_allowance() {
    let bytes = layered_tiff(&[240, 32, 16, 128], &[255, 255, 255, 255, 247, 143, 135, 255]);
    let ((flat, _), tags) = vectorcraft_doc::decode::decode_tiff_with_photoshop_layers(&bytes, 1 << 30).unwrap();
    let flat = flat.to_rgb8();
    let tags = tags.unwrap();
    let resources = tiff_resource(true, 2000, b"Path", &[1, 2, 3]);
    let recover = |layers: &[u8], resources: Option<&[u8]>, allowance| psdread::tiff_layer_transparency(&flat, layers, resources, allowance);
    let recovered = recover(&tags.layers, Some(&resources), 1 << 30).unwrap();
    assert_eq!(recovered.get_pixel(1, 0).0, [240, 32, 16, 128]);
    assert!(recover(&tags.layers, Some(&resources), 0).is_none());
    // Leave enough room for the canvas and tags, but none for decoded layer planes.
    let used = flat.len() as u64 / 3 * 7 + resources.len() as u64 + tags.layers.len() as u64 * 32;
    assert!(recover(&tags.layers, Some(&resources), used).is_none());
    assert!(recover(b"cut short", Some(&resources), 1 << 30).is_none());
}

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
fn cmyk_psd_native_budget_keeps_the_rgba_fallback_available() {
    let bytes = psd(1, 4, (2, 1), 16, 4, &[], &[], &[], &raw(&[&[0xff; 4], &[0xff; 4], &[0xff; 4], &[0; 4]]));
    assert!(super::psdread::decode_cmyk(&bytes, 24).unwrap().is_none());
    assert_eq!(decode(&bytes, 24, naive).unwrap().into_raw(), [0, 0, 0, 255, 0, 0, 0, 255]);
    assert!(decode(&bytes, 1, naive).is_err());
}

/// PSD files and their layers are refused as too large when there isn't enough memory for their
/// samples, however they are compressed, or for the RGBA pixels made of them. A CMYK one isn't
/// read as RGB, without its inks.
#[test]
fn a_psd_without_the_memory_for_its_samples_is_refused() {
    use vectorcraft_doc::cmyk::with_image_room;
    // Two pixels of four inks: a sample is a row of its own.
    let samples = [191u8, 255, 127, 0, 63, 127, 223, 0];
    let zipped = {
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut z, &samples).unwrap();
        z.finish().unwrap()
    };
    // PackBits: every row's byte count, 2, then its rows of one literal byte.
    let packed = [[0u8, 2].repeat(8), samples.iter().flat_map(|&v| [0, v]).collect()].concat();
    for (method, data) in [(0u16, samples.to_vec()), (1, packed), (2, zipped)] {
        let data = [method.to_be_bytes().to_vec(), data].concat();
        let file = psd(1, 4, (1, 2), 8, 4, &[], &[], &[], &data);
        let e = with_image_room(7, || raster_image(&file)).err().expect("refused");
        assert_eq!(e.to_string(), "the image is too large to read", "compression {method}");
        let read = with_image_room(8, || raster_image(&file)).unwrap();
        assert_eq!(read.blob.cmyk().unwrap().data, [64, 128, 192, 32, 0, 255, 128, 255], "compression {method}");
        let layer = |room| with_image_room(room, || super::psdread::layer_channel(&data, 8, 1, false, 8));
        assert_eq!(layer(7), Err("the image is too large to read".to_string()), "layer, compression {method}");
        assert_eq!(layer(8), Ok(samples.to_vec()), "layer, compression {method}");
        // The layer reader tries a plane again after a lack of memory, not after damaged data.
        assert!(super::psdread::no_memory(&layer(7).unwrap_err()), "compression {method}");
        let cut = super::psdread::layer_channel(&data[..6], 8, 1, false, 8);
        assert!(cut.is_err_and(|e| !super::psdread::no_memory(&e)), "compression {method}");
    }
    // Two gray pixels take 2 bytes, their RGBA pixels 8.
    let gray = psd(1, 1, (2, 1), 8, 1, &[], &[], &[], &raw(&[&[10, 200]]));
    let e = with_image_room(7, || raster_image(&gray)).err().expect("refused");
    assert_eq!(e.to_string(), "the PSD image is too large to read (2 × 1 pixels)");
    assert!(with_image_room(8, || raster_image(&gray)).is_ok());
}

#[test]
fn cmyk_psd_depth_and_compression_preserve_exact_samples() {
    for version in [1, 2] {
        for depth in [8, 16] {
            let values = if depth == 8 { [191u16, 127, 63, 223] } else { [0xcdef, 0x89ab, 0x4567, 0x0123] };
            let planes: Vec<Vec<u8>> = values.iter().map(|v| if depth == 8 { vec![*v as u8] } else { v.to_be_bytes().to_vec() }).collect();
            let uncompressed = planes.concat();
            for method in 0..=3u16 {
                let mut data = method.to_be_bytes().to_vec();
                match method {
                    0 => data.extend(&uncompressed),
                    1 => {
                        for p in &planes {
                            let count = (p.len() + 1) as u32;
                            if version == 2 { data.extend(count.to_be_bytes()) } else { data.extend((count as u16).to_be_bytes()) }
                        }
                        for p in &planes {
                            data.push((p.len() - 1) as u8);
                            data.extend(p);
                        }
                    }
                    _ => {
                        // One sample per row has the same bytes with or without prediction.
                        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
                        std::io::Write::write_all(&mut z, &uncompressed).unwrap();
                        data.extend(z.finish().unwrap());
                    }
                }
                let bytes = psd(version, 4, (1, 1), depth, 4, &[], &[], &[], &data);
                let img = raster_image(&bytes).unwrap();
                assert!(img.blob.is_cmyk(), "version {version}, depth {depth}, compression {method}");
                assert_eq!(img.blob.is_cmyk16(), depth == 16);
                let decoded = craft_image_codecs::decode(&img.blob.bytes).unwrap();
                let expected: Vec<u8> =
                    values.iter().flat_map(|v| if depth == 8 { vec![255 - *v as u8] } else { (65535 - v).to_ne_bytes().to_vec() }).collect();
                assert_eq!(decoded.data(), expected);
                assert!(super::psdread::decode_cmyk(&bytes, 1).unwrap().is_none());
                assert!(super::psdread::decode_cmyk(&bytes[..bytes.len() - data.len() + 2], 1 << 30).is_err());
            }
        }
    }
    let planes: [&[u8]; 5] = [&[255], &[255], &[255], &[255], &[128]];
    let saved = psd(1, 5, (1, 1), 8, 4, &[], &[], &[], &raw(&planes));
    assert!(raster_image(&saved).unwrap().blob.is_cmyk(), "a saved selection is not transparency");
    let alpha = psd(1, 5, (1, 1), 8, 4, &[], &[], &layer_count(-1, false), &raw(&planes));
    let img = raster_image(&alpha).unwrap();
    assert!(!img.blob.is_cmyk());
    assert_eq!(craft_image_codecs::decode(&img.blob.bytes).unwrap().to_rgba8()[3], 128);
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

/// The PNG a PSD file's merged image is kept as holds the clipping path the file names, and only a
/// text chunk within the size limit that reads as a path gives one back.
#[test]
fn the_kept_png_holds_the_clipping_path_within_bounds() {
    let img = raster_image(&red_psd(&triangle_resources())).unwrap();
    let (path, rule) = img.clip.clone().expect("the file's clipping path");
    assert_eq!(rule, craft_geom::FillRule::EvenOdd);
    assert_eq!(super::load::png_clip(&img.blob.bytes), Some(path));
    let plain = raster_image(&red_psd(&[])).unwrap();
    assert!(plain.clip.is_none() && super::load::png_clip(&plain.blob.bytes).is_none());
    let with = |text: String| vectorcraft_render::encode::png::with_text(plain.blob.bytes.to_vec(), &[("VectorCraft clip", text.into())]);
    assert_eq!(super::load::png_clip(&with("not a path".into())), None);
    assert_eq!(super::load::png_clip(&with(" ".repeat((16 << 20) + 1))), None, "a chunk past the limit is not read");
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

/// An RGB profile of sRGB's curves with its red and green primaries swapped: the numbers (200, 40,
/// 90) are the sRGB color (40, 200, 90).
pub(super) fn swapped_rgb_profile() -> Vec<u8> {
    let mut icc = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::SRGB).unwrap().to_vec();
    let tags = u32::from_be_bytes(icc[128..132].try_into().unwrap()) as usize;
    let mut swapped = 0;
    for tag in icc[132..132 + tags * 12].as_chunks_mut::<12>().0 {
        let to: &[u8; 4] = match &tag[..4] {
            b"rXYZ" => b"gXYZ",
            b"gXYZ" => b"rXYZ",
            _ => continue,
        };
        tag[..4].copy_from_slice(to);
        swapped += 1;
    }
    assert_eq!(swapped, 2);
    icc
}

/// An 8-bit ICC lookup table from `inputs` to `outputs` channels with two grid points each, `clut`
/// the output of every corner, the last input channel varying fastest.
fn lookup_table(inputs: u8, outputs: u8, clut: Vec<u8>) -> Vec<u8> {
    let mut lut = [b"mft1\0\0\0\0".as_slice(), &[inputs, outputs, 2, 0]].concat();
    for v in [1u32, 0, 0, 0, 1, 0, 0, 0, 1] {
        lut.extend((v << 16).to_be_bytes());
    }
    let ramp: Vec<u8> = (0..=255).collect();
    lut.extend(ramp.repeat(usize::from(inputs)));
    assert_eq!(clut.len(), (1 << inputs) * usize::from(outputs));
    lut.extend(clut);
    lut.extend(ramp.repeat(usize::from(outputs)));
    lut.resize(lut.len().next_multiple_of(4), 0);
    lut
}

/// A profile whose header names `spaces` (class, color space, connection space) and whose
/// `tables`, each under its two tags, stand before a D50 white point.
fn table_profile(spaces: &[u8; 12], tables: &[([&[u8; 4]; 2], Vec<u8>)]) -> Vec<u8> {
    let d50 = [0x0000_F6D6u32, 0x0001_0000, 0x0000_D32D].map(u32::to_be_bytes).concat();
    let mut icc = vec![0; 128];
    icc[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
    icc[12..24].copy_from_slice(spaces);
    icc[36..40].copy_from_slice(b"acsp");
    icc[68..80].copy_from_slice(&d50);
    let tags = tables.len() * 2 + 1;
    icc.extend((tags as u32).to_be_bytes());
    let mut at = 132 + tags * 12;
    let mut data = vec![];
    let mut tag = |sig: &[u8; 4], at: usize, len: usize| {
        icc.extend(sig);
        icc.extend((at as u32).to_be_bytes());
        icc.extend((len as u32).to_be_bytes());
    };
    for (sigs, table) in tables {
        for sig in sigs {
            tag(sig, at, table.len());
        }
        at += table.len();
        data.extend_from_slice(table);
    }
    tag(b"wtpt", at, 20);
    icc.extend([data, b"XYZ \0\0\0\0".to_vec(), d50].concat());
    let len = icc.len() as u32;
    icc[..4].copy_from_slice(&len.to_be_bytes());
    icc
}

/// A CMYK profile of 8-bit lookup tables whose lightness is 100 × (1 − K), neutral, whatever the
/// other inks are; from Lab, it prints 1 − L / 100 of black ink alone.
pub(super) fn black_ink_only_profile() -> Vec<u8> {
    // L, a and b of no black ink, then of all of it.
    let to_lab = lookup_table(4, 3, [255, 128, 128, 0, 128, 128].repeat(8));
    // C, M, Y and K of L 0 (each a and b), then of L 100.
    let to_inks = lookup_table(3, 4, [[0, 0, 0, 255].repeat(4), vec![0; 16]].concat());
    table_profile(b"prtrCMYKLab ", &[([b"A2B0", b"A2B1"], to_lab), ([b"B2A0", b"B2A1"], to_inks)])
}

/// A well-formed CMYK profile at the color engine's 10 MiB size limit.
pub(super) fn large_ink_profile() -> Vec<u8> {
    let len = 10 << 20;
    let mut icc = black_ink_only_profile();
    icc.resize(len, 0);
    icc[..4].copy_from_slice(&(len as u32).to_be_bytes());
    icc
}

/// A sound CMYK profile under the size limit whose two tags share a table of 41⁴ colors, which
/// together hold more values than the color engine takes.
fn large_table_ink_profile() -> Vec<u8> {
    let mut lut = lookup_table(4, 3, vec![128; 48]);
    // The table's points along each ink, and its colors after the four 256-byte input ramps.
    lut[10] = 41;
    lut.splice(48 + 1024..48 + 1024 + 48, vec![128; 41usize.pow(4) * 3]);
    lut.resize(lut.len().next_multiple_of(4), 0);
    let icc = table_profile(b"prtrCMYKLab ", &[([b"A2B0", b"A2B1"], lut)]);
    assert!(icc.len() < 10 << 20);
    icc
}

/// [`black_ink_only_profile`] with its second tag, `A2B1`, named `A2B0` like the first one.
fn repeated_tag_ink_profile() -> Vec<u8> {
    let mut icc = black_ink_only_profile();
    assert_eq!((&icc[132..136], &icc[144..148]), (b"A2B0".as_slice(), b"A2B1".as_slice()));
    icc[144..148].copy_from_slice(b"A2B0");
    icc
}

/// [`black_ink_only_profile`] without its table from Lab, so nothing converts into it.
pub(super) fn one_way_ink_profile() -> Vec<u8> {
    let to_lab = lookup_table(4, 3, [255, 128, 128, 0, 128, 128].repeat(8));
    table_profile(b"prtrCMYKLab ", &[([b"A2B0", b"A2B1"], to_lab)])
}

/// A scanner's RGB profile whose lightness is 100 × red, neutral, whatever green and blue are. It
/// has no table from Lab, so nothing converts into it.
pub(in crate::cmd) fn one_way_rgb_profile() -> Vec<u8> {
    let to_lab = lookup_table(3, 3, [[0, 128, 128].repeat(4), [255, 128, 128].repeat(4)].concat());
    table_profile(b"scnrRGB Lab ", &[([b"A2B0", b"A2B1"], to_lab)])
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

/// A gray profile whose light for a gray number is `curve`: the gamma in 256ths when it holds one
/// value, else samples (0 to 65535) at even steps from black to white.
pub(super) fn gray_profile(curve: &[u16]) -> Vec<u8> {
    let mut icc = table_profile(b"mntrGRAYXYZ ", &[]);
    let mut trc = [b"curv\0\0\0\0".as_slice(), &(curve.len() as u32).to_be_bytes()].concat();
    trc.extend(curve.iter().flat_map(|v| v.to_be_bytes()));
    trc.resize(trc.len().next_multiple_of(4), 0);
    // A second tag before the data, which moves the white point 12 bytes on.
    let (at, len) = (icc.len() as u32 + 12, trc.len() as u32);
    icc[128..132].copy_from_slice(&2u32.to_be_bytes());
    let white = u32::from_be_bytes(icc[136..140].try_into().unwrap()) + 12;
    icc[136..140].copy_from_slice(&white.to_be_bytes());
    icc.splice(144..144, [b"kTRC".as_slice(), &at.to_be_bytes(), &len.to_be_bytes()].concat());
    icc.extend(trc);
    let len = icc.len() as u32;
    icc[..4].copy_from_slice(&len.to_be_bytes());
    icc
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

/// The image resource that embeds `icc`.
pub(super) fn icc_resource(icc: &[u8]) -> Vec<u8> {
    resource(1039, b"", icc)
}

/// The ICC profile and the pixels of the PNG `blob` holds.
pub(super) fn tagged_png(blob: &ImageBlob) -> (Option<Vec<u8>>, image::RgbaImage) {
    use image::ImageDecoder as _;
    assert_eq!(blob.mime, "image/png");
    let mut d = image::codecs::png::PngDecoder::new(std::io::Cursor::new(blob.bytes.as_slice())).unwrap();
    let icc = d.icc_profile().unwrap();
    (icc, image::DynamicImage::from_decoder(d).unwrap().to_rgba8())
}

/// Whether each channel of `a` is within `by` of the same channel of `b`.
pub(super) fn near(a: [u8; 4], b: [u8; 4], by: u8) -> bool {
    a[0].abs_diff(b[0]) <= by && a[1].abs_diff(b[1]) <= by && a[2].abs_diff(b[2]) <= by && a[3].abs_diff(b[3]) <= by
}

/// The merged image of an RGB file, PSD and PSB, 8 and 16 bits, with and without transparency, and
/// of an Indexed one keeps the file's color numbers and carries the profile the file embeds.
#[test]
fn rgb_merged_images_carry_the_embedded_profile() {
    let icc = swapped_rgb_profile();
    let r = icc_resource(&icc);
    let flat: [&[u8]; 3] = [&[200], &[40], &[90]];
    let wide: [&[u8]; 3] = [&[200, 200], &[40, 40], &[90, 90]];
    let clear: [&[u8]; 4] = [&[200], &[40], &[90], &[255]];
    let mut palette = vec![0; 768];
    (palette[1], palette[257], palette[513]) = (200, 40, 90);
    let files = [
        ("PSD", psd(1, 3, (1, 1), 8, 3, &[], &r, &[], &raw(&flat))),
        ("PSB", psd(2, 3, (1, 1), 8, 3, &[], &r, &[], &raw(&flat))),
        ("16 bits", psd(1, 3, (1, 1), 16, 3, &[], &r, &[], &raw(&wide))),
        ("transparency", psd(1, 4, (1, 1), 8, 3, &[], &r, &layer_count(-1, false), &raw(&clear))),
        ("Indexed", psd(1, 1, (1, 1), 8, 2, &palette, &r, &[], &raw(&[&[1]]))),
    ];
    for (what, f) in files {
        let (stored, px) = tagged_png(&raster_image(&f).unwrap().blob);
        assert!(stored.as_ref() == Some(&icc), "{what}: carries the profile");
        assert_eq!(px.get_pixel(0, 0).0, [200, 40, 90, 255], "{what}: keeps the numbers");
    }
}

/// The merged image of a Grayscale file, PSD and PSB, 8 and 16 bits, with and without transparency,
/// and of a Duotone one keeps the file's gray numbers and carries the gray profile the file embeds.
#[test]
fn gray_merged_images_carry_the_embedded_profile() {
    let icc = gray_profile(&[461]);
    let r = icc_resource(&icc);
    let flat: [&[u8]; 1] = [&[90, 200]];
    // Half transparent, 90 is stored on white as 90 × 128 / 255 + 127 = 172.
    let clear: [&[u8]; 2] = [&[172, 200], &[128, 255]];
    let files = [
        ("PSD", psd(1, 1, (2, 1), 8, 1, &[], &r, &[], &raw(&flat)), 255),
        ("PSB", psd(2, 1, (2, 1), 8, 1, &[], &r, &[], &raw(&flat)), 255),
        ("16 bits", psd(1, 1, (2, 1), 16, 1, &[], &r, &[], &raw(&[&[90, 90, 200, 200]])), 255),
        ("transparency", psd(1, 2, (2, 1), 8, 1, &[], &r, &layer_count(-1, false), &raw(&clear)), 128),
        ("Duotone", psd(1, 1, (2, 1), 8, 8, &[7; 40], &r, &[], &raw(&flat)), 255),
    ];
    for (what, f, alpha) in files {
        let blob = raster_image(&f).unwrap().blob;
        let (stored, px) = tagged_png(&blob);
        assert!(stored.as_ref() == Some(&icc), "{what}: carries the profile");
        let [left, right] = [0, 1].map(|x| px.get_pixel(x, 0).0);
        assert!(near(left, [90, 90, 90, alpha], 1), "{what}: keeps the numbers: {left:?}");
        assert_eq!(right, [200, 200, 200, 255], "{what}: keeps the numbers");
    }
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

/// The linear colors of a 32-bit RGB file get sRGB's curve, and the image carries a profile of that
/// curve and the primaries of the one the file embeds, here ProPhoto RGB, whose own gamma is 1.8,
/// and Display P3. Those of a Grayscale file and of a file whose profile has sRGB's primaries come
/// in as they do without one.
#[test]
fn thirty_two_bit_colors_keep_the_primaries_of_the_profile() {
    use vectorcraft_color::cms::{self, IccProfile, Intent};
    let resource_of = |name: &str| icc_resource(&cms::icc_bytes(name).unwrap());
    let [half, quarter] = [0.5f32, 0.25].map(f32::to_be_bytes);
    let rgb = |r: &[u8]| psd(1, 3, (1, 1), 32, 3, &[], r, &[], &raw(&[&half, &quarter, &quarter]));
    let read = |f: &[u8]| {
        let (stored, px) = tagged_png(&raster_image(f).unwrap().blob);
        (stored.map(|icc| IccProfile::from_bytes(None, &icc).unwrap()), px.get_pixel(0, 0).0)
    };
    let shown = |p: &IccProfile, [r, g, b, a]: [u8; 4]| {
        let [r, g, b] = p.to_srgb(&[r, g, b].map(|v| f32::from(v) / 255.0), Intent::RelativeColorimetric).unwrap();
        let [r, g, b] = [r, g, b].map(|v| (v * 255.0).round() as u8);
        [r, g, b, a]
    };
    // sRGB's curve gives 188 for a half and 137 for a quarter.
    let plain = [188, 137, 137, 255];
    let (none, px) = read(&rgb(&[]));
    assert!(none.is_none() && px == plain, "{px:?}");
    let (none, px) = read(&rgb(&resource_of(cms::SRGB)));
    assert!(none.is_none() && px == plain, "sRGB's primaries: {px:?}");
    let (p3, px) = read(&rgb(&resource_of(cms::DISPLAY_P3)));
    assert_eq!(px, plain, "Display P3: the numbers");
    // In sRGB's primaries, the linear color is (0.556, 0.240, 0.245).
    let got = shown(&p3.expect("a profile"), px);
    assert!(near(got, [197, 134, 136, 255], 1), "{got:?}");
    let (wide, px) = read(&rgb(&resource_of(cms::PROPHOTO_RGB)));
    assert_eq!(px, plain, "ProPhoto RGB: the numbers");
    let gray = shown(&wide.expect("a profile"), [188, 188, 188, 255]);
    assert!(near(gray, [188, 188, 188, 255], 1), "sRGB's curve, not a gamma of 1.8: {gray:?}");

    // The profile keeps the swapped colorants and uses a perceptual lookup table in place of the tone curves.
    let mut icc = swapped_rgb_profile();
    let lut = lookup_table(3, 3, vec![0; 24]);
    let count = u32::from_be_bytes(icc[128..132].try_into().unwrap()) as usize;
    let mut tags = Vec::new();
    for tag in icc[132..132 + count * 12].as_chunks::<12>().0 {
        if !matches!(&tag[..4], b"rTRC" | b"gTRC" | b"bTRC") {
            tags.extend_from_slice(tag);
        }
    }
    tags.extend_from_slice(b"A2B0");
    tags.extend((icc.len() as u32).to_be_bytes());
    tags.extend((lut.len() as u32).to_be_bytes());
    icc[128..132].copy_from_slice(&((tags.len() / 12) as u32).to_be_bytes());
    icc[132..132 + tags.len()].copy_from_slice(&tags);
    icc.extend(lut);
    let len = icc.len() as u32;
    icc[..4].copy_from_slice(&len.to_be_bytes());
    let original = IccProfile::from_bytes(None, &icc).unwrap();
    assert!(original.to_srgb(&[1.0; 3], Intent::RelativeColorimetric).is_none(), "the perceptual table cannot serve the relative intent");
    let (rebuilt, px) = read(&rgb(&icc_resource(&icc)));
    assert_eq!(px, plain, "the encoded samples");
    let got = shown(&rebuilt.expect("a profile rebuilt from the colorants"), px);
    assert!(near(got, [137, 188, 137, 255], 1), "the swapped primaries: {got:?}");

    let gray = |r: &[u8]| raster_image(&psd(1, 1, (1, 1), 32, 1, &[], r, &[], &raw(&[&half]))).unwrap().blob;
    assert!(gray(&icc_resource(&gray_profile(&[461]))).bytes == gray(&[]).bytes, "linear grays");
}

/// A gray profile that is cut short, or one of another color space, is left out of a Grayscale file,
/// whose grays come in as sRGB ones.
#[test]
fn unusable_profiles_leave_gray_images_untagged() {
    let icc = gray_profile(&[461]);
    let make = |r: &[u8]| psd(1, 1, (1, 1), 8, 1, &[], r, &[], &raw(&[&[90]]));
    let plain = raster_image(&make(&[])).unwrap().blob;
    assert!(raster_image(&make(&icc_resource(&icc))).unwrap().blob.bytes != plain.bytes, "the profile is used");
    for (what, bad) in [("cut short", icc[..icc.len() - 1].to_vec()), ("RGB", swapped_rgb_profile()), ("CMYK", black_ink_only_profile())] {
        let blob = raster_image(&make(&icc_resource(&bad))).unwrap().blob;
        assert!(blob.bytes == plain.bytes, "{what}: the image without a profile");
    }
}

/// A profile that is cut short, of another class or color space, without its signature or too large
/// is left out, as are a grayscale file's RGB profile and, in a 32-bit file, one that has its colors
/// in a table alone: the image comes in as it does without a profile.
#[test]
fn unusable_profiles_leave_the_merged_image_untagged() {
    let icc = swapped_rgb_profile();
    let with = |at: usize, v: &[u8]| {
        let mut p = icc.clone();
        p[at..at + v.len()].copy_from_slice(v);
        p
    };
    let sized = |len: usize| {
        let mut p = icc.clone();
        p.resize(len, 0);
        p[..4].copy_from_slice(&(len as u32).to_be_bytes());
        p
    };
    let flat: [&[u8]; 3] = [&[200], &[40], &[90]];
    let rgb = |r: &[u8]| psd(1, 3, (1, 1), 8, 3, &[], r, &[], &raw(&flat));
    let bad = [
        ("cut short", icc[..icc.len() - 1].to_vec()),
        ("header only", icc[..100].to_vec()),
        ("empty", vec![]),
        ("device link", with(12, b"link")),
        ("abstract", with(12, b"abst")),
        ("CMYK", with(16, b"CMYK")),
        ("GRAY", with(16, b"GRAY")),
        ("no signature", with(36, b"none")),
        ("no tags", with(128, &[0; 4])),
        ("10 MiB", sized(10 << 20)),
        ("over 16 MiB", sized((16 << 20) + 1)),
    ];
    let plain = raster_image(&rgb(&[])).unwrap().blob;
    for (what, p) in bad {
        let blob = raster_image(&rgb(&icc_resource(&p))).unwrap_or_else(|e| panic!("{what}: {e}")).blob;
        assert!(blob.bytes == plain.bytes, "{what}: the image without a profile");
    }
    let half = 0.5f32.to_be_bytes();
    for (what, icc, make) in [
        ("grayscale", icc, &(|r: &[u8]| psd(1, 1, (1, 1), 8, 1, &[], r, &[], &raw(&[&[90]]))) as &dyn Fn(&[u8]) -> Vec<u8>),
        ("32 bits", one_way_rgb_profile(), &|r: &[u8]| psd(1, 3, (1, 1), 32, 3, &[], r, &[], &raw(&[&half, &half, &half]))),
    ] {
        let [tagged, plain] = [icc_resource(&icc), vec![]].map(|r| raster_image(&make(&r)).unwrap().blob);
        assert!(tagged.bytes == plain.bytes, "{what}: the image without a profile");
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

#[test]
fn a_cmyk_file_with_tagged_transparency_is_not_read_as_opaque_inks() {
    let planes: [&[u8]; 5] = [&[255], &[255], &[255], &[255], &[128]];
    let file = |layers: &[u8]| psd(1, 5, (1, 1), 8, 4, &[], &[], layers, &raw(&planes));
    let read = |f: &[u8]| super::psdread::decode_cmyk(f, 1 << 30).unwrap();
    assert!(read(&file(&tagged_layers(1, &[(b"8BIM", b"Mt32", &[])], false))).is_none());
    // The fifth channel of a file without the tag is a saved selection.
    assert!(read(&file(&tagged_layers(1, &[], false))).is_some());
}

/// The merged image of a CMYK file with transparency converts its inks through the CMYK profile the
/// file embeds, and through the active color settings with a damaged one or none.
#[test]
fn cmyk_with_transparency_converts_through_the_embedded_profile() {
    let icc = black_ink_only_profile();
    // All cyan, then black ink at 128 of 255 (L 49.8, sRGB gray 118), then nothing.
    let planes: [&[u8]; 5] = [&[0, 255, 255], &[255; 3], &[255; 3], &[255, 127, 255], &[255, 255, 0]];
    let make = |r: &[u8]| psd(1, 5, (3, 1), 8, 4, &[], r, &layer_count(-1, false), &raw(&planes));
    let read = |r: &[u8]| tagged_png(&raster_image(&make(r)).unwrap().blob);
    let (stored, px) = read(&icc_resource(&icc));
    assert_eq!(stored, None, "the pixels are sRGB");
    let [cyan, gray, clear] = [0, 1, 2].map(|x| px.get_pixel(x, 0).0);
    assert!(near(cyan, [255; 4], 1), "the profile's cyan prints nothing: {cyan:?}");
    assert!(near(gray, [118, 118, 118, 255], 2), "{gray:?}");
    assert_eq!(clear[3], 0);
    let (_, active) = read(&[]);
    assert!(active.get_pixel(0, 0).0[0] < 128, "cyan in the active settings: {:?}", active.get_pixel(0, 0));
    let mut broken = icc.clone();
    broken[36] = b'x';
    for (what, bad) in [("no signature", broken), ("cut short", icc[..icc.len() - 1].to_vec()), ("RGB", swapped_rgb_profile())] {
        assert!(read(&icc_resource(&bad)).1 == active, "{what}: the active settings");
    }
}

/// A CMYK profile that nothing converts into can't show the inks of a merged image that comes in as
/// RGB, and the image says so. A readable profile with trailing padding also gives a note on
/// conversion. An image that keeps its inks carries either profile with no note. Even under Convert
/// to Working Space, the reader keeps a well-formed profile that exceeds the color engine's size
/// limit and warns about it.
/// A damaged profile is left out with a note, also one whose only fault is a tag listed twice.
#[test]
fn a_cmyk_profile_that_cannot_convert_the_inks_is_noted() {
    use vectorcraft_color::cms::{Cms, ColorSettings, Policy, with_active};

    let planes: [&[u8]; 5] = [&[0], &[255], &[255], &[255], &[128]];
    let make = |icc: &[u8]| psd(1, 5, (1, 1), 8, 4, &[], &icc_resource(icc), &layer_count(-1, false), &raw(&planes));
    assert_eq!(raster_image(&make(&one_way_ink_profile())).unwrap().note.as_deref(), Some(psdread::UNUSABLE_INK_PROFILE));
    assert_eq!(raster_image(&make(&black_ink_only_profile())).unwrap().note, None);
    let opaque = |icc: &[u8]| psd(1, 4, (1, 1), 8, 4, &[], &icc_resource(icc), &[], &raw(&planes[..4]));
    let img = raster_image(&opaque(&one_way_ink_profile())).unwrap();
    assert_eq!((img.blob.is_cmyk(), img.blob.icc_of_cmyk_image().is_some(), img.note), (true, true, None));
    let mut padded = black_ink_only_profile();
    padded.extend_from_slice(&[0; 4]);
    let img = raster_image(&opaque(&padded)).unwrap();
    assert!(img.blob.is_cmyk());
    assert_eq!(img.blob.icc_of_cmyk_image().as_deref(), Some(padded.as_slice()));
    assert_eq!(img.note, None);
    assert_eq!(raster_image(&make(&padded)).unwrap().note.as_deref(), Some(psdread::DAMAGED_INK_PROFILE));
    let large = large_ink_profile();
    let settings = ColorSettings { cmyk_policy: Policy::Convert, ..Default::default() };
    let cms = std::sync::Arc::new(Cms::new(&settings).unwrap());
    let img = with_active(cms, || raster_image(&opaque(&large))).unwrap();
    assert!(img.blob.is_cmyk());
    assert!(img.blob.icc_of_cmyk_image().as_deref() == Some(large.as_slice()), "the image keeps its profile");
    let why = "invalid ICC profile: it takes 10 MB or more";
    let want = format!("the profile the file embeds can't be used for its CMYK colors ({why}), so they show as those of a file without one");
    assert_eq!(img.note.as_deref(), Some(want.as_str()));
    let tables = large_table_ink_profile();
    let img = raster_image(&opaque(&tables)).unwrap();
    assert!(img.blob.icc_of_cmyk_image().as_deref() == Some(tables.as_slice()), "the image keeps a sound profile");
    let note = img.note.expect("a note");
    assert!(note.contains("its lookup tables are too large"), "{note}");
    let plain = raster_image(&psd(1, 4, (1, 1), 8, 4, &[], &[], &[], &raw(&planes[..4]))).unwrap();
    let mut large_and_repeated = large;
    large_and_repeated[144..148].copy_from_slice(b"A2B0");
    let not = "it is damaged or isn't a profile of CMYK colors";
    let twice = "its tag table lists the `A2B0` tag more than once";
    for (icc, why) in [(b"\0\0\0\0not a profile".to_vec(), not), (repeated_tag_ink_profile(), twice), (large_and_repeated, twice)] {
        let bad = opaque(&icc);
        let native = psdread::decode_cmyk(&bad, 1 << 30).unwrap().unwrap();
        let img = raster_image(&bad).unwrap();
        assert_eq!((img.blob.is_cmyk(), img.blob.icc_of_cmyk_image().is_some()), (true, false));
        assert!(img.blob.bytes == plain.blob.bytes, "the image without a profile");
        assert_eq!(img.note, native.note);
        let note = img.note.expect("a note");
        assert!(note.starts_with("the profile the file embeds can't be used for its CMYK colors") && note.contains(why), "{note}");
    }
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

/// A profile whose resource block says it is longer than the resources are is a damaged one, and an
/// empty block, or another block cut short, is a file without a profile.
#[test]
fn a_cut_short_profile_block_is_noted() {
    let note = |r: &[u8]| raster_image(&psd(1, 3, (1, 1), 8, 3, &[], r, &[], &raw(&[&[200], &[40], &[90]]))).unwrap().note;
    let whole = icc_resource(&swapped_rgb_profile());
    let said = note(&whole[..whole.len() - 40]).expect("a note");
    assert!(said.contains("it is damaged or isn't a profile of RGB colors"), "{said}");
    let other = resource(1005, b"", &[0; 16]);
    for (what, r) in [("whole", whole), ("empty", icc_resource(&[])), ("another block", other[..other.len() - 4].to_vec())] {
        assert_eq!(note(&r), None, "{what}");
    }
}
