//! `document.open` PDF options (pages, Crop To, password) and `document.pdfInfo`.

use serde_json::{Value, json};
use vectorcraft_testkit::pdf::{PdfPage, pdf};

use super::*;

fn b64(bytes: &[u8]) -> String {
    vectorcraft_format::base64_encode(bytes)
}

/// Three pages of widths 100, 200 and 300 pt, the second with every box set.
fn three_pages() -> Vec<u8> {
    let mut second = PdfPage::new(200.0, 400.0, "0 0 1 rg 20 30 40 50 re f");
    second.crop = Some([10.0, 10.0, 190.0, 390.0]);
    second.bleed = Some([5.0, 5.0, 195.0, 395.0]);
    second.trim = Some([15.0, 15.0, 185.0, 385.0]);
    second.art = Some([20.0, 20.0, 120.0, 220.0]);
    pdf(&[PdfPage::new(100.0, 100.0, "0 g 0 0 10 10 re f"), second, PdfPage::new(300.0, 100.0, "")], None)
}

fn open(s: &mut Session, bytes: &[u8], extra: Value) -> crate::Result<Value> {
    let mut p = json!({"name": "pages.pdf", "dataBase64": b64(bytes)});
    if let (Some(o), Value::Object(e)) = (p.as_object_mut(), extra) {
        o.extend(e);
    }
    s.execute("document.open", &p)
}

fn sizes(s: &Session) -> Vec<(f64, f64)> {
    s.active().unwrap().doc.artboards.iter().map(|a| (a.rect.width(), a.rect.height())).collect()
}

#[test]
fn document_open_imports_the_pages_named() {
    let bytes = three_pages();
    let mut s = Session::new();
    open(&mut s, &bytes, json!({"pages": "2-3"})).unwrap();
    assert_eq!(sizes(&s), [(180.0, 380.0), (300.0, 100.0)]);
    let layers: Vec<String> = s.active().unwrap().doc.layers.iter().map(|l| l.name.clone().unwrap_or_default()).collect();
    assert_eq!(layers, ["Page 2", "Page 3"]);
    open(&mut s, &bytes, json!({"page": 1})).unwrap();
    assert_eq!(sizes(&s), [(100.0, 100.0)]);
    open(&mut s, &bytes, json!({"pages": "all"})).unwrap();
    assert_eq!(sizes(&s).len(), 3);
    let e = open(&mut s, &bytes, json!({"pages": "4"})).unwrap_err().to_string();
    assert!(e.contains("pages") && e.contains("1 to 3"), "{e}");
    assert!(open(&mut s, &bytes, json!({"pages": true})).is_err());
}

/// The miter limit and weight of each stroke of `d`, on paths and on type, and the opacity of each
/// object, fill and stroke.
fn stroke_numbers(d: &vectorcraft_doc::Document) -> (Vec<[f64; 2]>, Vec<[f64; 2]>, Vec<f32>) {
    let (mut paths, mut text, mut opacities) = (vec![], vec![], vec![]);
    d.walk(|n| {
        opacities.push(n.opacity);
        for item in &n.appearance.items {
            opacities.push(item.opacity());
            if let vectorcraft_doc::AppearanceItem::Stroke(s) = item {
                paths.push([s.miter_limit, s.width]);
            }
        }
        if let vectorcraft_doc::NodeKind::Text(t) = &n.kind {
            text.extend(t.runs.iter().map(|r| [r.style.stroke_miter_limit, r.style.stroke_width]));
        }
    });
    (paths, text, opacities)
}

/// A PDF whose graphics state holds numbers too large to read as finite ones (a miter limit, a
/// dash phase, and an opacity on a shading, a tiling pattern and a transparency group) opens as a
/// document that saves and opens again as it was.
#[test]
fn a_pdf_with_huge_graphics_state_numbers_opens_as_a_document_that_reopens() {
    use vectorcraft_testkit::pdf::{first_extra, pdf_with};
    let huge = format!("1{}", "0".repeat(40));
    let first = first_extra(1);
    let stream = |dict: &str, data: &str| format!("<< {dict} /Length {} >>\nstream\n{data}\nendstream", data.len());
    let tile = stream("/PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 10 10] /XStep 10 /YStep 10 /Resources << >>", "1 0 0 rg 0 0 5 5 re f");
    let group = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 300 200] /Group << /S /Transparency /CS /DeviceRGB >>",
        "0 0 1 rg 200 100 40 40 re f 0 1 0 rg 220 120 40 40 re f",
    );
    let shading = "<< /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 100 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [1 0 0] /C1 [0 0 1] /N 1 >> /Extend [true true] >>";
    // The group's blend mode keeps it a group of its own, which holds the opacity it is drawn with.
    let resources = format!(
        "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> \
         /ExtGState << /G << /ca {huge} /CA {huge} >> /M << /BM /Multiply /ca {huge} /CA {huge} >> >> \
         /Pattern << /S << /PatternType 2 /Shading {shading} >> /T {first} 0 R >> /XObject << /X {} 0 R >>",
        first + 1
    );
    let content = format!(
        "0 0 0 RG 2 w q {huge} M 20 100 m 280 100 l S BT 1 Tr /F1 40 Tf 20 20 Td (WA) Tj ET Q \
         q [4 2] {huge} d 20 120 m 280 120 l S Q \
         q /G gs /Pattern cs /S scn 20 140 40 40 re f /T scn 80 140 40 40 re f Q q /M gs /X Do Q"
    );
    let bytes = pdf_with(&[PdfPage { resources, ..PdfPage::new(300.0, 200.0, content.as_str()) }], &[&tile, &group], None);
    let mut s = Session::new();
    open(&mut s, &bytes, json!({})).unwrap();
    let opened = s.active().unwrap().doc.clone();
    let (paths, text, opacities) = stroke_numbers(&opened);
    assert_eq!(paths, [[500.0, 2.0], [10.0, 2.0]]);
    assert_eq!(text, [[500.0, 2.0]]);
    assert!(opacities.len() > 6, "{opacities:?}");
    for opacity in &opacities {
        assert_eq!(*opacity, 1.0, "{opacities:?}");
    }
    let mut groups = vec![];
    opened.walk(|n| {
        if n.blend == vectorcraft_color::BlendMode::Multiply {
            groups.push((n.children().map(|c| c.len()), n.opacity));
        }
    });
    assert_eq!(groups, [(Some(2), 1.0)]);
    let again = vectorcraft_format::load(&vectorcraft_format::save_file(&opened)).unwrap();
    assert_eq!(stroke_numbers(&again), (paths, text, opacities));
}

/// A file saved with an infinite miter limit, which JSON holds as null, opens with the largest one,
/// on paths and on type.
#[test]
fn a_file_with_a_null_miter_limit_opens() {
    let content = "0 0 0 RG 2 w 20 100 m 280 100 l S BT 1 Tr /F1 40 Tf 20 20 Td (WA) Tj ET";
    let resources = "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>";
    let bytes = pdf(&[PdfPage { resources: resources.into(), ..PdfPage::new(300.0, 200.0, content) }], None);
    let mut s = Session::new();
    open(&mut s, &bytes, json!({})).unwrap();
    let mut doc = (*s.active().unwrap().doc).clone();
    let mut ids = vec![];
    doc.walk(|n| ids.push(n.id));
    for id in ids {
        let Some(n) = doc.node_mut(id) else { continue };
        if let Some(st) = n.appearance.stroke_mut() {
            st.miter_limit = f64::INFINITY;
        }
        if let vectorcraft_doc::NodeKind::Text(t) = &mut n.kind {
            t.runs.iter_mut().for_each(|r| r.style.stroke_miter_limit = f64::INFINITY);
        }
    }
    let (paths, text, _) = stroke_numbers(&doc);
    assert_eq!((paths, text), (vec![[f64::INFINITY, 2.0]], vec![[f64::INFINITY, 2.0]]));
    let (paths, text, _) = stroke_numbers(&vectorcraft_format::load(&vectorcraft_format::save_file(&doc)).unwrap());
    assert_eq!((paths, text), (vec![[500.0, 2.0]], vec![[500.0, 2.0]]));
}

#[test]
fn document_open_crops_each_page_to_the_box_asked_for() {
    let bytes = three_pages();
    let mut s = Session::new();
    for (crop, size) in [
        ("media", (200.0, 400.0)),
        ("crop", (180.0, 380.0)),
        ("bleed", (190.0, 390.0)),
        ("trim", (170.0, 370.0)),
        ("art", (100.0, 200.0)),
        ("bounding", (40.0, 50.0)),
    ] {
        open(&mut s, &bytes, json!({"page": 2, "cropTo": crop})).unwrap();
        assert_eq!(sizes(&s), [size], "{crop}");
    }
    // `crop` is an alias (the file.place name); case doesn't matter.
    open(&mut s, &bytes, json!({"page": 2, "crop": "Art"})).unwrap();
    assert_eq!(sizes(&s), [(100.0, 200.0)]);
    let e = open(&mut s, &bytes, json!({"cropTo": "page"})).unwrap_err().to_string();
    assert!(e.contains("bounding, art, crop, trim, bleed, media"), "{e}");
}

#[test]
fn an_encrypted_pdf_needs_its_password() {
    let bytes = pdf(&[PdfPage::new(100.0, 50.0, "1 0 0 rg 0 0 20 20 re f"), PdfPage::new(100.0, 50.0, "")], Some("open sesame"));
    let mut s = Session::new();
    let e = open(&mut s, &bytes, json!({})).unwrap_err().to_string();
    assert!(e.contains("password-protected"), "{e}");
    let e = open(&mut s, &bytes, json!({"password": "nope"})).unwrap_err().to_string();
    assert!(e.contains("password is wrong"), "{e}");
    assert!(s.active().is_none(), "nothing opened");
    let r = open(&mut s, &bytes, json!({"password": "open sesame", "pages": "1"})).unwrap();
    assert_eq!(r["format"], "pdf");
    assert_eq!(sizes(&s), [(100.0, 50.0)]);
    assert_eq!(s.active().unwrap().doc.node_count(), 2, "the layer and its decrypted rectangle");
}

#[test]
fn pdf_info_lists_pages_boxes_and_a_thumbnail() {
    let bytes = three_pages();
    let mut s = Session::new();
    let v = s.execute("document.pdfInfo", &json!({"dataBase64": b64(&bytes), "thumbnail": 2, "thumbnailSize": 100, "cropTo": "art"})).unwrap();
    assert_eq!(v["pages"], 3);
    assert_eq!(v["needsPassword"], false);
    let p2 = &v["pageInfo"][1];
    assert_eq!((p2["width"].as_f64(), p2["height"].as_f64()), (Some(180.0), Some(380.0)));
    assert_eq!(p2["boxes"]["trim"], json!([15.0, 15.0, 185.0, 385.0]));
    assert_eq!(p2["boxes"]["media"], json!([0.0, 0.0, 200.0, 400.0]));
    let png = vectorcraft_format::base64_decode(v["thumbnail"].as_str().unwrap()).unwrap();
    let img = craft_image_codecs::decode(&png)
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
    assert_eq!((img.width(), img.height()), (50, 100), "the art box at 100 px on its longest side");
    assert!(s.execute("document.pdfInfo", &json!({"dataBase64": b64(&bytes), "thumbnail": 4})).is_err());
    // Locked: no pages until the password is given.
    let locked = pdf(&[PdfPage::new(10.0, 10.0, "")], Some("pw"));
    let v = s.execute("document.pdfInfo", &json!({"dataBase64": b64(&locked)})).unwrap();
    assert_eq!((v["pages"].as_u64(), v["needsPassword"].as_bool(), v["wrongPassword"].as_bool()), (Some(0), Some(true), Some(false)));
    let v = s.execute("document.pdfInfo", &json!({"dataBase64": b64(&locked), "password": "x"})).unwrap();
    assert_eq!(v["wrongPassword"], true);
    let v = s.execute("document.pdfInfo", &json!({"dataBase64": b64(&locked), "password": "pw"})).unwrap();
    assert_eq!((v["pages"].as_u64(), v["needsPassword"].as_bool()), (Some(1), Some(false)));
    assert!(s.execute("document.pdfInfo", &json!({"dataBase64": b64(b"not a pdf")})).is_err());
    assert!(s.execute("document.pdfInfo", &json!({})).is_err());
}

#[test]
fn file_place_crops_a_pdf_page_to_any_box_and_takes_its_password() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let place = |s: &mut Session, bytes: &[u8], extra: Value| {
        let mut p = json!({"name": "pages.pdf", "dataBase64": b64(bytes)});
        if let (Some(o), Value::Object(e)) = (p.as_object_mut(), extra) {
            o.extend(e);
        }
        s.execute("file.place", &p)
    };
    let bytes = three_pages();
    for (crop, size) in
        [("trim", (170.0, 370.0)), ("art", (100.0, 200.0)), ("media", (200.0, 400.0)), ("crop", (180.0, 380.0)), ("bounding", (40.0, 50.0))]
    {
        let r = place(&mut s, &bytes, json!({"page": 2, "crop": crop})).unwrap();
        assert_eq!((r["width"].as_f64(), r["height"].as_f64()), (Some(size.0), Some(size.1)), "{crop}");
    }
    let info = s.execute("file.place.info", &json!({"name": "pages.pdf", "dataBase64": b64(&bytes), "page": 2, "crop": "bleed"})).unwrap();
    assert_eq!((info["width"].as_f64(), info["height"].as_f64()), (Some(190.0), Some(390.0)));
    let locked = pdf(&[PdfPage::new(60.0, 30.0, "0 g 0 0 10 10 re f")], Some("pw"));
    assert!(place(&mut s, &locked, json!({})).unwrap_err().to_string().contains("password-protected"));
    assert_eq!(place(&mut s, &locked, json!({"password": "pw"})).unwrap()["width"].as_f64(), Some(60.0));
}

#[test]
fn load_options_read_pages_crop_and_password() {
    let o = LoadOptions::from_params("x", &json!({"page": 3, "crop": "trim", "password": "p"})).unwrap();
    assert_eq!(o, LoadOptions { pages: Some("3".into()), crop: vectorcraft_pdf::CropTo::Trim, password: Some("p".into()), ..Default::default() });
    // `pages` wins over `page`; an empty password is none.
    let o = LoadOptions::from_params("x", &json!({"pages": "1-2", "page": 3, "password": ""})).unwrap();
    assert_eq!((o.pages.as_deref(), o.password), (Some("1-2"), None));
    assert_eq!(LoadOptions::from_params("x", &Value::Null).unwrap(), LoadOptions::default());
}

/// `cropTo` (and `crop`), `password`, `colorMode` and `textAs` given as anything but a string are an
/// error naming the param: `document.open` opens nothing and `file.place` places nothing and records
/// no undo step. Null is the same as leaving the param out.
#[test]
fn pdf_options_of_the_wrong_type_are_refused() {
    let bytes = three_pages();
    let wrong = [
        ("cropTo", json!(5)),
        ("crop", json!(true)),
        ("password", json!(123)),
        ("colorMode", json!(5)),
        ("textAs", json!(true)),
        ("textAs", json!(["outlines"])),
    ];
    let one = |key: &str, v: &Value| {
        let mut p = json!({});
        p[key] = v.clone();
        p
    };
    let mut s = Session::new();
    for (key, v) in &wrong {
        let e = open(&mut s, &bytes, one(key, v)).unwrap_err().to_string();
        assert!(e.contains(&format!("`{key}` must be a string")), "{key}: {e}");
        assert!(s.active().is_none(), "{key}: nothing opened");
    }
    // A wrong `cropTo` is refused even when `crop` is a box, and a wrong `crop` when `cropTo` is.
    let e = open(&mut s, &bytes, json!({"cropTo": 2, "crop": "art"})).unwrap_err().to_string();
    assert!(e.contains("`cropTo` must be a string"), "{e}");
    let e = open(&mut s, &bytes, json!({"cropTo": "art", "crop": 2})).unwrap_err().to_string();
    assert!(e.contains("`crop` must be a string"), "{e}");
    assert!(s.active().is_none(), "nothing opened");
    s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    let nodes = s.doc().unwrap().doc.node_count();
    for (key, v) in &wrong {
        let mut p = json!({"name": "pages.pdf", "dataBase64": b64(&bytes)});
        p[*key] = v.clone();
        let e = s.execute("file.place", &p).unwrap_err().to_string();
        assert!(e.contains(&format!("`{key}` must be a string")), "{key}: {e}");
        assert_eq!((s.doc().unwrap().history.undo.len(), s.doc().unwrap().doc.node_count()), (undo, nodes), "{key}: nothing placed");
    }
    // Null is refused; keys left out take their defaults, and valid strings read as before.
    for key in ["cropTo", "crop", "password", "colorMode", "textAs"] {
        let mut p = json!({});
        p[key] = serde_json::Value::Null;
        let e = LoadOptions::from_params("x", &p).unwrap_err().to_string();
        assert!(e.contains(&format!("`{key}` must be a string")), "{key}: {e}");
    }
    assert_eq!(LoadOptions::from_params("x", &json!({})).unwrap(), LoadOptions::default());
    let o = LoadOptions::from_params("x", &json!({"crop": "Bleed", "colorMode": "CMYK", "textAs": "outlines"})).unwrap();
    assert_eq!(
        (o.crop, o.color_mode, o.text_as),
        (vectorcraft_pdf::CropTo::Bleed, Some(vectorcraft_doc::ColorMode::Cmyk), vectorcraft_pdf::TextAs::Outlines)
    );
}

/// `document.pdfInfo`'s `thumbnailSize` given as anything but a number is an error, with or without
/// a `thumbnail`, null included; left out, it is 160 px.
#[test]
fn pdf_info_refuses_a_thumbnail_size_that_is_not_a_number() {
    let bytes = three_pages();
    let mut s = Session::new();
    for v in [json!("100"), json!(true), json!(null)] {
        for p in [json!({"dataBase64": b64(&bytes), "thumbnail": 1, "thumbnailSize": v}), json!({"dataBase64": b64(&bytes), "thumbnailSize": v})] {
            let e = s.execute("document.pdfInfo", &p).unwrap_err().to_string();
            assert!(e.contains("`thumbnailSize` must be a number"), "{v}: {e}");
        }
    }
    let e = s.execute("document.pdfInfo", &json!({"dataBase64": b64(&bytes), "colorMode": 1})).unwrap_err().to_string();
    assert!(e.contains("`colorMode` must be a string"), "{e}");
    let v = s.execute("document.pdfInfo", &json!({"dataBase64": b64(&bytes), "thumbnail": 1})).unwrap();
    let png = vectorcraft_format::base64_decode(v["thumbnail"].as_str().unwrap()).unwrap();
    assert_eq!(
        craft_image_codecs::decode(&png)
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
            .width(),
        160
    );
}

#[test]
fn a_postscript_ai_file_says_it_cannot_be_opened_yet() {
    // PostScript opens through the EPS reader now (tests_epsimport.rs): a program it can't read,
    // with no preview to fall back on, still says so.
    let ps = b"%!PS-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n0 0 moveto 100 100 frobnicate stroke\nshowpage\n%%EOF\n";
    let mut s = Session::new();
    for name in ["legacy.ai", "art.eps", "named.pdf", "template.ait"] {
        let e = s.execute("document.open", &json!({"name": name, "dataBase64": b64(ps)})).unwrap_err().to_string();
        assert!(e.contains(name) && e.contains("PostScript") && e.contains("save it as PDF"), "{name}: {e}");
    }
    // An EPS with a binary header too, and the PDF info of each. The plain program's PDF info gives
    // its page, and its thumbnail gives the reader's error; the binary file's header points at no
    // PostScript, so its PDF info is an error.
    let mut binary = vec![0xC5, 0xD0, 0xD3, 0xC6];
    binary.extend_from_slice(&[0; 28]);
    binary.extend_from_slice(ps);
    assert!(s.execute("document.open", &json!({"name": "x.eps", "dataBase64": b64(&binary)})).unwrap_err().to_string().contains("PostScript"));
    assert!(s.execute("document.pdfInfo", &json!({"dataBase64": b64(&binary)})).unwrap_err().to_string().contains("PostScript"));
    let v = s.execute("document.pdfInfo", &json!({"dataBase64": b64(ps)})).unwrap();
    assert_eq!((v["pages"].as_u64(), v["pageInfo"][0]["width"].as_f64()), (Some(1), Some(100.0)), "{v}");
    let e = s.execute("document.pdfInfo", &json!({"dataBase64": b64(ps), "thumbnail": 1})).unwrap_err().to_string();
    assert!(e.contains("PostScript") && e.contains("frobnicate"), "{e}");
    assert!(s.active().is_none());
}

/// PostScript given where a PDF is read (`clipboard.importPdf`) is refused with an error that
/// names File › Open and File › Place, and both of those read the file.
#[test]
fn postscript_read_as_a_pdf_names_open_and_place() {
    let ps = b"%!PS-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n1 0 0 setrgbcolor 10 10 50 50 rectfill\nshowpage\n%%EOF\n";
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    let e = s.execute("clipboard.importPdf", &json!({"dataBase64": b64(ps)})).unwrap_err().to_string();
    assert!(e.contains("PostScript") && e.contains("not a PDF: File › Open and File › Place read it as EPS"), "{e}");
    assert!(!e.contains("can't be opened"), "{e}");
    for name in ["legacy.ai", "art.eps"] {
        let r = s.execute("document.open", &json!({"name": name, "dataBase64": b64(ps)})).unwrap();
        assert_eq!(r["warnings"], json!([]), "{name}: {r}");
        let r = s.execute("file.place", &json!({"name": name, "dataBase64": b64(ps)})).unwrap();
        assert_eq!(r["ids"].as_array().map(Vec::len), Some(1), "{name}: {r}");
    }
}

/// `document.pdfInfo` reads PostScript (an EPS, a `.ai` in PostScript form, a `.ps` file) as one
/// page, its bounding box or a letter page without one, and its thumbnail shows that page. Each
/// file here opens on that page with `editingData: false`.
#[test]
fn pdf_info_reads_postscript_as_one_page() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();
    let data = |r: Value| vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
    let eps = data(s.execute("document.exportEps", &json!({"useArtboards": true})).unwrap());
    let ai = data(s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7"})).unwrap());
    assert!(eps.starts_with(&[0xC5, 0xD0, 0xD3, 0xC6]) && ai.starts_with(b"%!PS"));
    let hires = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 101 41\n%%HiResBoundingBox: 0 0 100.5 40.25\n%%EndComments\n0 0 1 setrgbcolor 0 0 50 20 rectfill\n";
    let letter = b"%!PS\n1 0 0 setrgbcolor 72 72 144 72 rectfill\nshowpage\n";
    let bare = b"%!\n0 0 1 setrgbcolor 100 100 50 50 rectfill\nshowpage\n";
    for (name, bytes, size) in [
        ("art.eps", &eps[..], (300.0, 200.0)),
        ("legacy.ai", &ai, (101.0, 51.0)),
        ("hires.eps", hires, (100.5, 40.25)),
        ("page.ps", letter, (612.0, 792.0)),
        ("bare.ps", bare, (612.0, 792.0)),
    ] {
        let v = s.execute("document.pdfInfo", &json!({"dataBase64": b64(bytes), "thumbnail": 1, "thumbnailSize": 100})).unwrap();
        let png = vectorcraft_format::base64_decode(v["thumbnail"].as_str().unwrap()).unwrap();
        let img = craft_image_codecs::decode(&png)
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
        assert_eq!(img.width().max(img.height()), 100, "{name}");
        let mut v = v;
        v["thumbnail"] = json!("png");
        let page = json!({"width": size.0, "height": size.1, "rotation": 0, "boxes": {}});
        assert_eq!(v, json!({"pages": 1, "needsPassword": false, "pageInfo": [page], "thumbnail": "png"}), "{name}");
        s.execute("document.open", &json!({"name": name, "dataBase64": b64(bytes), "editingData": false})).unwrap();
        let board = s.doc().unwrap().doc.artboards[0].rect;
        assert_eq!((board.width(), board.height()), size, "{name}: the page document.open reads");
    }
    let e = s.execute("document.pdfInfo", &json!({"dataBase64": b64(&eps), "thumbnail": 2})).unwrap_err().to_string();
    assert!(e.contains("no page 2"), "{e}");
}

/// `document.pdfInfo`'s `thumbnail` is a page number from 1, for a PDF and for PostScript alike:
/// any other value is an error that names the pages, and an absent or null one gives no thumbnail.
#[test]
fn pdf_info_refuses_a_thumbnail_that_is_not_a_page_number() {
    let ps = b"%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 50\n%%EndComments\n0 0 1 setrgbcolor 0 0 50 20 rectfill\n";
    let mut s = Session::new();
    for (bytes, pages) in [(&three_pages()[..], "(the PDF has 3)"), (ps, "(the file has 1)")] {
        for n in [json!(-1), json!(0), json!(1.5), json!("1"), json!(true)] {
            let e = s.execute("document.pdfInfo", &json!({"dataBase64": b64(bytes), "thumbnail": n})).unwrap_err().to_string();
            assert!(e.contains(&format!("thumbnail: no page {n} {pages}")), "{n}: {e}");
        }
        for none in [json!({"dataBase64": b64(bytes)}), json!({"dataBase64": b64(bytes), "thumbnail": null})] {
            assert!(s.execute("document.pdfInfo", &none).unwrap().get("thumbnail").is_none(), "{pages}");
        }
        let v = s.execute("document.pdfInfo", &json!({"dataBase64": b64(bytes), "thumbnail": 1, "thumbnailSize": 64})).unwrap();
        let png = vectorcraft_format::base64_decode(v["thumbnail"].as_str().unwrap()).unwrap();
        let img = craft_image_codecs::decode(&png)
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
        assert_eq!(img.width().max(img.height()), 64, "{pages}");
    }
}

/// A page showing only text, with an editor's private data when `private`.
fn text_page(private: bool, also: &str) -> PdfPage {
    PdfPage {
        resources: "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>".into(),
        entries: if private { "/PieceInfo << /Editor << /Private << /AIPrivateData1 7 /RoundTripVersion 24 >> >> >>".into() } else { String::new() },
        ..PdfPage::new(300.0, 100.0, &format!("BT /F1 12 Tf 10 50 Td (Saved without PDF content) Tj ET {also}"))
    }
}

#[test]
fn a_placeholder_only_pdf_part_is_detected() {
    let mut s = Session::new();
    let e = open(&mut s, &pdf(&[text_page(true, "")], None), json!({})).unwrap_err().to_string();
    assert!(e.contains("placeholder page") && e.contains("PDF compatibility"), "{e}");
    assert!(s.active().is_none());
    // Text without private data, and private data with art, are ordinary files.
    open(&mut s, &pdf(&[text_page(false, "")], None), json!({})).unwrap();
    open(&mut s, &pdf(&[text_page(true, "0 g 0 0 10 10 re f")], None), json!({})).unwrap();
    // One real page among the pages picked is enough.
    let two = pdf(&[text_page(true, ""), text_page(true, "0 g 0 0 10 10 re f")], None);
    assert!(open(&mut s, &two, json!({"pages": "1"})).is_err());
    open(&mut s, &two, json!({})).unwrap();
}

/// `linkPages` takes a PDF up to the largest file placed, and nothing else.
#[test]
fn pages_can_link_a_pdf_up_to_the_largest_file_placed() {
    let small = three_pages();
    assert!(pages_can_link("pages.pdf", &small));
    assert!(!pages_can_link("pages.svg", b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>"));
    let mut big = vec![0u8; crate::cmd::place::document::MAX_FILE + 1];
    big[..small.len()].copy_from_slice(&small);
    assert!(!pages_can_link("pages.pdf", &big), "over the limit");
    big.pop();
    assert!(pages_can_link("pages.pdf", &big), "at the limit");
}

/// The type objects of the active document.
fn type_objects(s: &Session) -> usize {
    let mut n = 0;
    s.active().unwrap().doc.walk(|node| n += usize::from(matches!(node.kind, vectorcraft_doc::NodeKind::Text(_))));
    n
}

/// File › Revert reads a PDF with the `textAs` it was opened with, and the document records
/// whether it was read from the file's PDF content.
#[test]
fn revert_reads_a_pdf_with_the_text_choice_it_opened_with() {
    let dir = vectorcraft_testkit::TempDir::new("revert-pdf-text-as");
    let path = dir.join("text.pdf").to_string_lossy().into_owned();
    std::fs::write(&path, pdf(&[text_page(false, "")], None)).unwrap();
    let mut s = Session::new();
    for (text_as, kept, types) in [("outlines", vectorcraft_pdf::TextAs::Outlines, 0), ("text", vectorcraft_pdf::TextAs::Text, 1)] {
        let opened = s.execute("document.open", &json!({"path": path, "textAs": text_as})).unwrap();
        assert_eq!(type_objects(&s), types, "{text_as}");
        s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        let reverted = s.execute("file.revert", &json!({})).unwrap();
        assert_eq!(type_objects(&s), types, "{text_as}: reverted as it opened");
        // Revert gives the notes of reading the file, as the open did.
        for note in opened["warnings"].as_array().into_iter().flatten() {
            assert!(reverted["warnings"].as_array().is_some_and(|w| w.contains(note)), "{text_as}: {note} in {reverted}");
        }
        let st = s.active().unwrap();
        assert_eq!(st.opened_text_as, kept);
        assert!(st.opened_from_pdf_content);
        s.execute("file.close", &json!({})).unwrap();
    }
    // Saved as another PDF, the document reverts to that file as it opens by default: its type
    // stays type.
    let copy = dir.join("copy.pdf").to_string_lossy().into_owned();
    s.execute("document.open", &json!({"path": path, "textAs": "outlines"})).unwrap();
    s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Ab"})).unwrap();
    s.execute("document.save", &json!({"path": copy, "preserveEditing": false})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    s.execute("file.revert", &json!({})).unwrap();
    assert!(type_objects(&s) > 0, "the saved file's type is read as type");
    assert_eq!(s.active().unwrap().opened_text_as, vectorcraft_pdf::TextAs::Text);
    s.execute("file.close", &json!({})).unwrap();
    // Pages opened as links show the file's own text.
    s.execute("document.open", &json!({"path": path, "linkPages": true})).unwrap();
    assert!(!s.active().unwrap().opened_from_pdf_content, "linked pages");
    s.execute("file.close", &json!({})).unwrap();
    // A PDF that carries an editor's copy of its art, read from its PDF content because a page is
    // picked: the PDF Text preference does not apply to it.
    let copy = dir.join("with-copy.pdf").to_string_lossy().into_owned();
    let page = PdfPage {
        resources: "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>".into(),
        entries: "/PieceInfo << /Illustrator << /Private << /AIPDFPrivateData1 7 /NumBlock 1 >> >> >>".into(),
        ..PdfPage::new(100.0, 100.0, "BT /F1 12 Tf 10 50 Td (Ab) Tj ET")
    };
    std::fs::write(&copy, pdf(&[page], None)).unwrap();
    s.execute("document.open", &json!({"path": copy, "page": 1})).unwrap();
    assert!(type_objects(&s) > 0, "read from its PDF content");
    assert!(!s.active().unwrap().opened_from_pdf_content);
    s.execute("file.close", &json!({})).unwrap();
    // Nor does it apply to one page of a PDF that carries its VectorCraft document, which opens
    // from that document when opened as a whole.
    let native_pdf = dir.join("native.pdf").to_string_lossy().into_owned();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Ab"})).unwrap();
    s.execute("document.save", &json!({"path": native_pdf, "preserveEditing": true})).unwrap();
    s.execute("file.close", &json!({})).unwrap();
    s.execute("document.open", &json!({"path": native_pdf, "page": 1})).unwrap();
    assert!(!s.active().unwrap().opened_from_pdf_content, "a page of a PDF with its VectorCraft document");
    s.execute("file.close", &json!({})).unwrap();
    // A native document is not read from PDF content.
    let native = dir.join("doc.vectorcraft").to_string_lossy().into_owned();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("document.save", &json!({"path": native})).unwrap();
    s.execute("file.close", &json!({})).unwrap();
    s.execute("document.open", &json!({"path": native})).unwrap();
    assert!(!s.active().unwrap().opened_from_pdf_content);
}

/// A one-page PDF whose page shows "Ab" in Helvetica and carries an editor's copy of its art.
fn page_with_editors_copy() -> Vec<u8> {
    let page = PdfPage {
        resources: "/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>".into(),
        entries: "/PieceInfo << /Illustrator << /Private << /AIPDFPrivateData1 7 /NumBlock 1 >> >> >>".into(),
        ..PdfPage::new(100.0, 100.0, "BT /F1 12 Tf 10 50 Td (Ab) Tj ET")
    };
    pdf(&[page], None)
}

/// `document.open`'s `textAsDefault` sets what a PDF's text becomes when no `textAs` is given,
/// except for a PDF that carries an editor's copy of its art, a `.ai` file and pages opened as
/// links; File › Revert reads the file again as it opened.
#[test]
fn text_as_default_opens_a_pdf_without_an_editors_copy() {
    let dir = vectorcraft_testkit::TempDir::new("open-text-as-default");
    let path = dir.join("text.pdf").to_string_lossy().into_owned();
    let plain = pdf(&[text_page(false, "")], None);
    std::fs::write(&path, &plain).unwrap();
    let mut s = Session::new();
    let mut opened = |p: Value| {
        s.execute("document.open", &p).unwrap();
        let st = s.active().unwrap();
        let r = (type_objects(&s), st.opened_text_as);
        s.execute("file.close", &json!({})).unwrap();
        r
    };
    use vectorcraft_pdf::TextAs::{Outlines, Text};
    assert_eq!(opened(json!({"path": path, "textAsDefault": "outlines"})), (0, Outlines));
    assert_eq!(opened(json!({"name": "pages", "dataBase64": b64(&plain), "textAsDefault": "outlines"})), (0, Outlines), "by its content");
    assert_eq!(opened(json!({"path": path})), (1, Text), "without it");
    assert_eq!(opened(json!({"path": path, "textAs": "text", "textAsDefault": "outlines"})), (1, Text), "textAs given");
    assert_eq!(opened(json!({"name": "text.ai", "dataBase64": b64(&plain), "textAsDefault": "outlines"})), (1, Text), "a .ai file");
    assert_eq!(opened(json!({"name": "text.ai", "dataBase64": b64(&plain), "textAsDefault": "outlines", "textAsDefaultForAi": true})), (0, Outlines));
    assert_eq!(
        opened(json!({"name": "text.ai", "dataBase64": b64(&plain), "textAs": "text", "textAsDefault": "outlines", "textAsDefaultForAi": true})),
        (1, Text)
    );
    let copy = page_with_editors_copy();
    assert_eq!(
        opened(json!({"name": "copy.ai", "dataBase64": b64(&copy), "page": 1, "textAsDefault": "outlines", "textAsDefaultForAi": true})).1,
        Outlines
    );
    assert_eq!(opened(json!({"name": "copy.pdf", "dataBase64": b64(&copy), "page": 1, "textAsDefault": "outlines"})).1, Text, "an editor's copy");
    // One page of a PDF that carries its VectorCraft document is read from its PDF content, and
    // keeps its text as type.
    let native = dir.join("native.pdf").to_string_lossy().into_owned();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Ab"})).unwrap();
    s.execute("document.save", &json!({"path": native, "preserveEditing": true})).unwrap();
    s.execute("file.close", &json!({})).unwrap();
    s.execute("document.open", &json!({"path": native, "page": 1, "textAsDefault": "outlines"})).unwrap();
    assert!(type_objects(&s) > 0, "a VectorCraft document");
    assert_eq!(s.active().unwrap().opened_text_as, Text);
    s.execute("file.close", &json!({})).unwrap();
    s.execute("document.open", &json!({"path": path, "linkPages": true, "textAsDefault": "outlines"})).unwrap();
    assert!(!s.active().unwrap().opened_from_pdf_content, "linked pages show the file's own text");
    s.execute("file.close", &json!({})).unwrap();
    // Revert reads the file with the text choice the default gave.
    s.execute("document.open", &json!({"path": path, "textAsDefault": "outlines"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    s.execute("file.revert", &json!({})).unwrap();
    assert_eq!(type_objects(&s), 0, "reverted as outlines");
    // A value that isn't a choice is refused, also beside a textAs that sets it aside.
    for p in [json!({"path": path, "textAsDefault": "glyphs"}), json!({"path": path, "textAs": "text", "textAsDefault": "glyphs"})] {
        let e = s.execute("document.open", &p).unwrap_err().to_string();
        assert!(e.contains("textAsDefault must be one of text, outlines"), "{p}: {e}");
    }
}

/// `file.place`'s `textAsDefault` sets what the text of a PDF placed embedded becomes when no
/// `textAs` is given, except for a PDF that carries an editor's copy of its art; a linked page
/// stays linked.
#[test]
fn text_as_default_applies_to_embedded_pdfs_without_an_editors_copy() {
    let dir = vectorcraft_testkit::TempDir::new("place-text-as-default");
    let path = dir.join("text.pdf").to_string_lossy().into_owned();
    let plain = pdf(&[text_page(false, "")], None);
    std::fs::write(&path, &plain).unwrap();
    let with_copy = page_with_editors_copy();
    let mut s = Session::new();
    let native = dir.join("native.pdf").to_string_lossy().into_owned();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("text.create", &json!({"x": 10, "y": 40, "text": "Ab"})).unwrap();
    s.execute("document.save", &json!({"path": native, "preserveEditing": true})).unwrap();
    let native = std::fs::read(&native).unwrap();
    let mut placed = |p: Value| {
        s.execute("file.new", &json!({})).unwrap();
        let r = s.execute("file.place", &p).unwrap();
        (type_objects(&s), r["linked"].as_bool() == Some(true))
    };
    for name in ["text.pdf", "pages"] {
        assert_eq!(placed(json!({"name": name, "dataBase64": b64(&plain), "textAsDefault": "outlines"})), (0, false), "{name}");
    }
    assert_eq!(placed(json!({"name": "text.pdf", "dataBase64": b64(&plain)})), (1, false), "without it");
    assert_eq!(placed(json!({"name": "text.ai", "dataBase64": b64(&plain), "textAsDefault": "outlines", "textAsDefaultForAi": true})), (0, false));
    assert_eq!(placed(json!({"name": "text.ai", "dataBase64": b64(&plain), "textAsDefault": "outlines"})), (1, false));
    assert_eq!(
        placed(json!({"name": "text.pdf", "dataBase64": b64(&plain), "textAs": "text", "textAsDefault": "outlines"})),
        (1, false),
        "textAs given"
    );
    assert_eq!(placed(json!({"path": path, "link": false, "textAsDefault": "outlines"})), (0, false), "from its path, embedded");
    assert!(placed(json!({"path": path, "textAsDefault": "outlines"})).1, "linked");
    assert_eq!(placed(json!({"name": "copy.pdf", "dataBase64": b64(&with_copy), "textAsDefault": "outlines"})), (1, false), "an editor's copy");
    // A PDF that carries its VectorCraft document keeps its text as type too.
    assert!(placed(json!({"name": "native.pdf", "dataBase64": b64(&native), "textAsDefault": "outlines"})).0 > 0, "a VectorCraft document");
    s.execute("file.new", &json!({})).unwrap();
    let e = s.execute("file.place", &json!({"name": "text.pdf", "dataBase64": b64(&plain), "textAsDefault": "glyphs"})).unwrap_err().to_string();
    assert!(e.contains("textAsDefault must be one of text, outlines"), "{e}");
}

#[test]
fn a_canceled_pdf_compatible_ai_opens_nothing() {
    use vectorcraft_doc::cancel::{self, CancelToken};
    use vectorcraft_testkit::ai;

    let bytes = ai::ai(&ai::sample_data(), ai::page_pdf());
    let mut s = Session::new();
    let token = CancelToken::new();
    token.cancel();
    let read = cancel::scope(&token, None, || open(&mut s, &bytes, json!({"name": "art.ai"})));
    assert!(matches!(read, Err(crate::EngineError::Cancelled)), "{read:?}");
    assert!(s.documents().is_empty());
}

/// A `.ai` whose PDF part can't be read opens from its editing data, unless the open was
/// cancelled: then nothing is read from the editing data.
#[test]
fn a_cancelled_open_does_not_recover_from_editing_data() {
    use vectorcraft_doc::cancel::{self, CancelToken};
    use vectorcraft_testkit::ai;
    let bytes = ai::ai(&ai::sample_data(), "0 0 1 rg 10 10 20 20 re f (unfinished");
    let pdf_error = vectorcraft_pdf::import(&bytes).unwrap_err();
    assert!(matches!(pdf_error, vectorcraft_pdf::PdfError::Parse(_)), "{pdf_error:?}");
    let opts = LoadOptions::default();
    assert!(super::load::without_pdf_part(&bytes, &opts, super::err(&pdf_error)).is_ok());
    let token = CancelToken::new();
    token.cancel();
    let read = cancel::scope(&token, None, || super::load::without_pdf_part(&bytes, &opts, super::err(&pdf_error)));
    assert!(matches!(read, Err(crate::EngineError::Cancelled)), "{read:?}");
}

/// A canceled read of the editing data of a `.ai` saved without PDF compatibility is a cancel, not
/// editing data that can't be read.
#[test]
fn a_canceled_read_of_editing_data_alone_is_a_cancel() {
    use vectorcraft_doc::cancel::{self, CancelToken};
    let decoded = Ok(vectorcraft_testkit::ai::sample_data());
    let read = || super::load::editing_copy_alone(&decoded, &LoadOptions::default(), Default::default(), None);
    assert!(read().is_ok());
    let token = CancelToken::new();
    token.cancel();
    let canceled = cancel::scope(&token, None, read);
    assert!(matches!(canceled, Err(crate::EngineError::Cancelled)), "{canceled:?}");
}

#[test]
fn a_canceled_page_read_does_not_retry_the_file() {
    use crate::EngineError;
    use vectorcraft_doc::cancel::{self, CancelToken};

    let bytes = three_pages();
    let opts = LoadOptions::default();
    let recover = |error| {
        let mark = vectorcraft_pdf::read_mark();
        let read = page_or_editing_data("pages.pdf", &bytes, None, &opts, 0, Err(error));
        assert_eq!(vectorcraft_pdf::reads_of_since(&bytes, mark), 0);
        assert!(matches!(read, Err(EngineError::Cancelled)), "{read:?}");
    };
    recover(EngineError::Cancelled);

    let token = CancelToken::new();
    token.cancel();
    cancel::scope(&token, None, || recover(super::err(vectorcraft_pdf::PdfError::PlaceholderOnly)));
}

#[test]
fn cancellation_during_a_page_retry_replaces_the_original_page_error() {
    use std::rc::Rc;
    use vectorcraft_doc::cancel::{self, CancelToken, ProgressSink};

    let bytes = three_pages();
    let opts = LoadOptions::default();
    let retry = || page_or_editing_data("pages.pdf", &bytes, None, &opts, 0, Err(super::err("original page error")));
    assert_eq!(retry().unwrap_err().to_string(), "original page error");

    let token = CancelToken::new();
    let stop = token.clone();
    let sink: ProgressSink = Rc::new(move |_, _, what| {
        if what == vectorcraft_pdf::PAGE_STEP {
            stop.cancel();
        }
    });
    let read = cancel::scope(&token, Some(sink), retry);
    assert!(token.is_cancelled());
    assert!(matches!(read, Err(crate::EngineError::Cancelled)), "{read:?}");
}

/// Opening a PDF's pages as art or links reports before each page and after the last page.
/// Cancel at any report returns [`crate::EngineError::Cancelled`] and opens nothing.
#[test]
fn opening_many_pages_counts_them_and_stops_between_them_once_cancelled() {
    use std::cell::RefCell;
    use std::rc::Rc;
    use vectorcraft_doc::cancel::{self, CancelToken, ProgressSink};
    let dir = vectorcraft_testkit::TempDir::new("pdf-open-cancel");
    let path = dir.join("pages.pdf").to_string_lossy().into_owned();
    let pages: Vec<PdfPage> = (0..5).map(|n| PdfPage::new(120.0, 90.0, &format!("0 0 1 rg {} 10 30 30 re f", 10 * n))).collect();
    std::fs::write(&path, pdf(&pages, None)).unwrap();
    // `document.open` of `params`, cancelled once `stop_at` pages are read → the result and the
    // page reports.
    let run = |params: Value, stop_at: Option<u64>| {
        let mut s = Session::new();
        let token = CancelToken::new();
        let seen = Rc::new(RefCell::new(vec![]));
        let sink: ProgressSink = {
            let (seen, token) = (seen.clone(), token.clone());
            Rc::new(move |done, total, what| {
                if what == vectorcraft_pdf::PAGE_STEP {
                    seen.borrow_mut().push((done, total));
                    if Some(done) == stop_at {
                        token.cancel();
                    }
                }
            })
        };
        let r = cancel::scope(&token, Some(sink), || s.execute("document.open", &params).map(|_| s.active().map(|d| d.doc.artboards.len())));
        let seen = seen.borrow().clone();
        (r, seen, s.documents().len())
    };
    let every: Vec<(u64, u64)> = (0..=5).map(|i| (i, 5)).collect();
    for link in [false, true] {
        let params = json!({"path": path, "linkPages": link});
        let (r, seen, _) = run(params.clone(), None);
        assert_eq!(r.unwrap(), Some(5), "linkPages {link}");
        assert_eq!(seen, every, "linkPages {link}");
        let (r, seen, _) = run(json!({"path": path, "linkPages": link, "pages": "1"}), None);
        assert_eq!(r.unwrap(), Some(1), "linkPages {link}");
        assert!(seen.is_empty(), "linkPages {link}, one page");
        for stop_at in [1, 5] {
            let (r, seen, open) = run(params.clone(), Some(stop_at));
            assert!(matches!(r, Err(crate::EngineError::Cancelled)), "linkPages {link}, stop at {stop_at}: {r:?}");
            assert_eq!(seen, every[..=stop_at as usize], "linkPages {link}, stop at {stop_at}");
            assert_eq!(open, 0, "linkPages {link}, stop at {stop_at}");
        }
    }
}
