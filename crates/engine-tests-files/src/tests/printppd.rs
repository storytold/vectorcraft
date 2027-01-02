//! Printing with a PostScript Printer Description: `print.ppd` lists what a PPD offers, and the
//! print settings' `ppd` makes one of its page sizes the paper, with its imageable area's edges;
//! `graphics.postscript` and `graphics.dataFormat` set the level and image data of a PostScript
//! file, and print presets keep all three.

use serde_json::{Value, json};

use crate::*;

/// A PPD with an off-center imageable area on Letter, A4 without one, at level `level`.
fn ppd_text(level: u32) -> String {
    format!(
        "*PPD-Adobe: \"4.3\"\n*NickName: \"Test Setter\"\n*LanguageLevel: \"{level}\"\n*DefaultResolution: 2400dpi\n*DefaultPageSize: Letter\n\
         *PageSize Letter/US Letter: \"<</PageSize[612 792]>>setpagedevice\"\n*PageSize A4/A4: \"<</PageSize[595 842]>>setpagedevice\"\n\
         *ImageableArea Letter/US Letter: \"18 36 570 720\"\n*PaperDimension Letter/US Letter: \"612 792\"\n*PaperDimension A4/A4: \"595 842\"\n"
    )
}

/// Write `text` inside the test's automatically cleaned fixture directory.
fn temp_file(dir: &vectorcraft_testkit::TempDir, name: &str, text: &[u8]) -> String {
    let path = dir.join(name);
    std::fs::write(&path, text).unwrap();
    path.to_string_lossy().into_owned()
}

/// A 300 × 200 document with a rectangle.
fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();
    s
}

fn nums(v: &Value) -> Vec<f64> {
    v.as_array().unwrap().iter().map(|n| n.as_f64().unwrap()).collect()
}

#[test]
fn print_ppd_lists_the_page_sizes_level_and_resolution() {
    let dir = vectorcraft_testkit::TempDir::new("printppd");
    let mut s = Session::new();
    let path = temp_file(&dir, "list.ppd", ppd_text(2).as_bytes());
    let v = s.execute("print.ppd", &json!({"path": path})).unwrap();
    assert_eq!((v["nickname"].clone(), v["languageLevel"].clone(), v["resolution"].clone()), (json!("Test Setter"), json!(2), json!([2400, 2400])));
    assert_eq!(v["defaultPageSize"], "Letter");
    let sizes = v["pageSizes"].as_array().unwrap();
    assert_eq!(sizes.len(), 2);
    assert_eq!((sizes[0]["label"].clone(), nums(&sizes[0]["edges"])), (json!("US Letter"), vec![18.0, 72.0, 42.0, 36.0]));
    assert_eq!((sizes[1]["name"].clone(), sizes[1]["width"].clone(), sizes[1]["edges"].clone()), (json!("A4"), json!(595.0), Value::Null));
    // A missing path, a file that is no PPD, and one larger than 4 MB are refused.
    assert!(s.execute("print.ppd", &json!({})).unwrap_err().to_string().contains("path"));
    let not = temp_file(&dir, "not.ppd", b"%!PS-Adobe-3.0\n");
    assert!(s.execute("print.ppd", &json!({"path": not})).unwrap_err().to_string().contains("not a PPD file"));
    let big = temp_file(&dir, "big.ppd", &vec![b' '; vectorcraft_eps::MAX_PPD_BYTES + 1]);
    assert!(s.execute("print.ppd", &json!({"path": big})).unwrap_err().to_string().contains("larger than 4 MB"));
    let missing = dir.join("missing.ppd");
    assert!(s.execute("print.ppd", &json!({"path": missing.to_string_lossy()})).is_err());
}

#[test]
fn a_ppd_page_size_is_the_paper_and_its_imageable_area_the_edges() {
    let dir = vectorcraft_testkit::TempDir::new("printppd");
    let mut s = session();
    let path = temp_file(&dir, "layout.ppd", ppd_text(3).as_bytes());
    // Letter upright (no auto-rotate), placed top left in the PPD's imageable area.
    let settings = json!({"ppd": {"path": path}, "autoRotate": false, "placement": {"origin": "topLeft"}});
    let v = s.execute("print.preview", &json!({"settings": settings})).unwrap();
    let sheet = &v["sheets"][0];
    assert_eq!((sheet["width"].clone(), sheet["height"].clone()), (json!(612.0), json!(792.0)));
    assert_eq!(nums(&sheet["imageable"]), [18.0, 72.0, 570.0, 756.0], "left 18, top 72, right 42, bottom 36");
    assert_eq!(nums(&sheet["trim"])[..2], [18.0, 72.0]);
    assert_eq!((v["ppd"]["pageSize"].clone(), v["ppd"]["label"].clone()), (json!("Letter"), json!("US Letter")));
    // The settings keep the PPD, not the paper it gave.
    assert_eq!((v["settings"]["media"].clone(), v["settings"]["ppd"]["path"].clone()), (json!("letter"), json!(path)));
    // The edges are the device's: a flipped page or one with the emulsion down keeps them where
    // the page prints, and the art moves inside them.
    for turned in [json!({"orientation": "portraitFlipped"}), json!({"output": {"emulsion": "down"}})] {
        let mut set = json!({"ppd": {"path": path}, "autoRotate": false});
        set.as_object_mut().unwrap().extend(turned.as_object().unwrap().clone());
        let v = s.execute("print.preview", &json!({"settings": set})).unwrap();
        assert_eq!(nums(&v["sheets"][0]["imageable"]), [18.0, 72.0, 570.0, 756.0], "{turned}");
        let trim = nums(&v["sheets"][0]["trim"]);
        assert!(trim[0] >= 18.0 && trim[1] >= 72.0 && trim[2] <= 570.0 && trim[3] <= 756.0, "{turned}: {trim:?}");
    }
    // Turned landscape, the bottom edge is the left one.
    let v = s.execute("print.preview", &json!({"settings": {"ppd": {"path": path}, "autoRotate": false, "orientation": "landscape"}})).unwrap();
    assert_eq!(nums(&v["sheets"][0]["imageable"]), [36.0, 18.0, 720.0, 570.0]);
    // A4 has no imageable area: the margin applies, and Fit to Page fills the rest.
    let v = s
        .execute(
            "print.preview",
            &json!({"settings": {"ppd": {"path": path, "pageSize": "A4"}, "margin": 10, "scaling": "fit", "autoRotate": false}}),
        )
        .unwrap();
    let sheet = &v["sheets"][0];
    assert_eq!((sheet["width"].clone(), nums(&sheet["imageable"])), (json!(595.0), vec![10.0, 10.0, 585.0, 832.0]));
    assert!((sheet["scale"][0].as_f64().unwrap() - 575.0 / 3.0).abs() < 1e-6, "{sheet}");
    // A page size the PPD doesn't have is refused, naming those it has.
    let e = s.execute("print.preview", &json!({"settings": {"ppd": {"path": path, "pageSize": "Tabloid"}}})).unwrap_err().to_string();
    assert!(e.contains("no page size `Tabloid`") && e.contains("Letter, A4"), "{e}");
    // Without a PPD the margin is the same on every side.
    let v = s.execute("print.preview", &json!({"settings": {"margin": 20, "autoRotate": false}})).unwrap();
    assert_eq!(nums(&v["sheets"][0]["imageable"]), [20.0, 20.0, 592.0, 772.0]);
    assert!(v.get("ppd").is_none());
}

#[test]
fn label_paper_under_an_inch_previews_from_the_settings_and_from_a_ppd() {
    let dir = vectorcraft_testkit::TempDir::new("printppd");
    let mut s = session();
    let size = |v: &Value| (v["sheets"][0]["width"].as_f64().unwrap(), v["sheets"][0]["height"].as_f64().unwrap());
    // A custom paper of 70 × 50 pt.
    let v = s.execute("print.preview", &json!({"settings": {"media": "custom", "width": 70, "height": 50, "autoRotate": false}})).unwrap();
    assert_eq!(size(&v), (70.0, 50.0));
    let e = s.execute("print.preview", &json!({"settings": {"media": "custom", "width": 2, "height": 50}})).unwrap_err().to_string();
    assert!(e.contains("width"), "{e}");
    // A PPD whose only size is 25 mm label stock: print.ppd lists it, and it becomes the paper.
    let text = "*PPD-Adobe: \"4.3\"\n*NickName: \"Label Printer\"\n*DefaultPageSize: L25\n\
         *PageSize L25/25 mm Label: \"<</PageSize[70.87 70.87]>>setpagedevice\"\n*PaperDimension L25/25 mm Label: \"70.87 70.87\"\n";
    let path = temp_file(&dir, "label.ppd", text.as_bytes());
    let listed = s.execute("print.ppd", &json!({"path": path})).unwrap();
    assert_eq!(listed["pageSizes"][0]["name"], "L25", "{listed}");
    let v = s.execute("print.preview", &json!({"settings": {"ppd": {"path": path}, "autoRotate": false}})).unwrap();
    assert_eq!(size(&v), (70.87, 70.87));
}

#[test]
fn ppd_preview_refuses_zero_and_subpoint_room_but_keeps_margin_fallback() {
    let dir = vectorcraft_testkit::TempDir::new("printppd");
    let mut s = session();
    for side in [70, 612] {
        for area in ["35 0 35 70", "0 35 70 35", "35 35 35 35", "35 0 35.5 70", "0 35 70 35.5"] {
            let text = format!("*PPD-Adobe: \"4.3\"\n*PageSize Test: \"/PageSize[{side} {side}]\"\n*ImageableArea Test: \"{area}\"\n");
            let path = temp_file(&dir, "no-room.ppd", text.as_bytes());
            for orientation in ["portrait", "landscape"] {
                let settings = json!({"ppd": {"path": path}, "autoRotate": false, "orientation": orientation, "margin": 5});
                let error = s.execute("print.preview", &json!({"settings": settings})).unwrap_err().to_string();
                assert!(error.contains("the PPD's imageable area leaves no room"), "{side}, {area}, {orientation}: {error}");
            }
        }
    }
    // Missing, inverted, nonfinite and out-of-paper areas still use the configured margin.
    // A valid area with room replaces that margin.
    for (area, expected) in [
        ("", vec![5.0, 5.0, 65.0, 65.0]),
        ("*ImageableArea Test: \"35 0 34 70\"\n", vec![5.0, 5.0, 65.0, 65.0]),
        ("*ImageableArea Test: \"0 35 70 34\"\n", vec![5.0, 5.0, 65.0, 65.0]),
        ("*ImageableArea Test: \"NaN 0 70 70\"\n", vec![5.0, 5.0, 65.0, 65.0]),
        ("*ImageableArea Test: \"0 0 71 70\"\n", vec![5.0, 5.0, 65.0, 65.0]),
        ("*ImageableArea Test: \"1 2 67 66\"\n", vec![1.0, 4.0, 67.0, 68.0]),
    ] {
        let text = format!("*PPD-Adobe: \"4.3\"\n*PageSize Test: \"/PageSize[70 70]\"\n{area}");
        let path = temp_file(&dir, "room.ppd", text.as_bytes());
        let v = s.execute("print.preview", &json!({"settings": {"ppd": {"path": path}, "autoRotate": false, "margin": 5}})).unwrap();
        assert_eq!(nums(&v["sheets"][0]["imageable"]), expected, "{area}");
    }
}

#[test]
fn the_tiling_pages_follow_the_ppd_edges() {
    let dir = vectorcraft_testkit::TempDir::new("printppd");
    let mut s = session();
    let path = temp_file(&dir, "tiling.ppd", ppd_text(3).as_bytes());
    s.execute("print.setup", &json!({"settings": {"ppd": {"path": path}, "autoRotate": false}})).unwrap();
    let pages = crate::cmd::printtiling::pages(&s, &s.doc().unwrap().doc).unwrap();
    let edges = |p: &vectorcraft_pdf::TilingPage| {
        let (page, im) = (p.page, p.imageable);
        [im[0] - page[0], im[1] - page[1], page[2] - im[2], page[3] - im[3]]
    };
    let near = |a: [f64; 4], b: [f64; 4]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6);
    assert!(near(edges(&pages[0]), [18.0, 72.0, 42.0, 36.0]), "{:?}", edges(&pages[0]));
    // Full-page tiles of a flipped page: the edges turn back onto the art with the page.
    let flipped = json!({"ppd": {"path": path}, "autoRotate": false, "orientation": "portraitFlipped", "scaling": "tileFull", "scale": {"width": 400, "height": 400}});
    s.execute("print.setup", &json!({"settings": flipped})).unwrap();
    let pages = crate::cmd::printtiling::pages(&s, &s.doc().unwrap().doc).unwrap();
    assert!(pages.len() > 1);
    // At 400% each document point is 4 pt on the paper; turned half a turn, the right edge is on the left.
    assert!(near(edges(&pages[0]), [42.0 / 4.0, 36.0 / 4.0, 18.0 / 4.0, 72.0 / 4.0]), "{:?}", edges(&pages[0]));
}

/// `file.print` of a PostScript file → its bytes.
fn print_ps(s: &mut Session, p: Value) -> Vec<u8> {
    let mut p = p;
    p["format"] = json!("postscript");
    let v = s.execute("file.print", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap()
}

fn has(bytes: &[u8], s: &str) -> bool {
    bytes.windows(s.len()).any(|w| w == s.as_bytes())
}

#[test]
fn the_settings_set_the_postscript_level_and_data_format() {
    let dir = vectorcraft_testkit::TempDir::new("printppd");
    let mut s = session();
    let mut png = vec![];
    image::RgbaImage::from_fn(8, 8, |x, y| image::Rgba([(x * 31) as u8, (y * 29) as u8, 90, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    s.execute("file.place", &json!({"name": "grid.png", "dataBase64": vectorcraft_format::base64_encode(&png), "at": [150, 100]})).unwrap();
    let ps = print_ps(&mut s, json!({}));
    assert!(has(&ps, "%%LanguageLevel: 3") && has(&ps, "%%DocumentData: Clean7Bit") && has(&ps, "/ASCII85Decode"));
    let ps = print_ps(&mut s, json!({"settings": {"graphics": {"postscript": "2", "dataFormat": "binary"}}}));
    assert!(has(&ps, "%%LanguageLevel: 2") && has(&ps, "%%DocumentData: Binary") && has(&ps, "%%BeginData:") && !has(&ps, "/ASCII85Decode"));
    // The parameters win over the settings.
    let ps = print_ps(&mut s, json!({"level": 3, "dataFormat": "ascii", "settings": {"graphics": {"postscript": "2", "dataFormat": "binary"}}}));
    assert!(has(&ps, "%%LanguageLevel: 3") && has(&ps, "/ASCII85Decode"));
    // A PPD below level 3 prints at level 2, on its paper (turned to the wide artboard).
    let path = temp_file(&dir, "level2.ppd", ppd_text(2).as_bytes());
    let ps = print_ps(&mut s, json!({"settings": {"ppd": {"path": path, "pageSize": "A4"}}}));
    assert!(has(&ps, "%%LanguageLevel: 2") && has(&ps, "%%PageBoundingBox: 0 0 842 595"), "{}", String::from_utf8_lossy(&ps[..400]));
    // Unknown values are refused.
    let e = s.execute("file.print", &json!({"format": "postscript", "dataFormat": "hex"})).unwrap_err().to_string();
    assert!(e.contains("ascii or binary"), "{e}");
    let e = s.execute("file.print", &json!({"dataFormat": 7})).unwrap_err().to_string();
    assert!(e.contains("ascii or binary"), "{e}");
    assert!(s.execute("print.setup", &json!({"settings": {"graphics": {"dataFormat": "hex"}}})).is_err());
    assert!(s.execute("print.setup", &json!({"settings": {"graphics": {"postscript": "1"}}})).is_err());
}

#[test]
fn a_ppd_below_level_3_refuses_an_explicit_level_3() {
    let dir = vectorcraft_testkit::TempDir::new("printppd");
    let mut s = session();
    let path = temp_file(&dir, "level-override.ppd", ppd_text(2).as_bytes());
    let mut params = json!({"format": "postscript", "settings": {"ppd": {"path": path}}});
    for level in [json!(3), json!("LanguageLevel 3")] {
        params["level"] = level;
        let error = s.execute("file.print", &params).unwrap_err().to_string();
        assert!(error.contains("level 3: the PPD's printer reads PostScript Level 2"), "{error}");
    }
    params["level"] = json!(2);
    let ps = print_ps(&mut s, params);
    assert!(has(&ps, "%%LanguageLevel: 2"));
}

#[test]
fn print_presets_keep_the_ppd_level_and_data_format() {
    let dir = vectorcraft_testkit::TempDir::new("printppd");
    let mut s = session();
    let path = temp_file(&dir, "preset.ppd", ppd_text(3).as_bytes());
    let settings = json!({"ppd": {"path": path, "pageSize": "A4"}, "graphics": {"postscript": "2", "dataFormat": "binary"}});
    s.execute("print.presets.save", &json!({"name": "Setter", "settings": settings})).unwrap();
    let list = s.execute("print.presets.list", &json!({})).unwrap();
    let saved = list["presets"].as_array().unwrap().iter().find(|p| p["name"] == "Setter").unwrap();
    assert_eq!(saved["settings"]["ppd"], json!({"path": path, "pageSize": "A4"}));
    assert_eq!(
        (saved["settings"]["graphics"]["postscript"].clone(), saved["settings"]["graphics"]["dataFormat"].clone()),
        (json!("2"), json!("binary"))
    );
    let v = s.execute("print.preview", &json!({"preset": "Setter"})).unwrap();
    assert_eq!(v["ppd"]["pageSize"], "A4");
    // Saving the same settings with the document again records no undo step.
    let before = s.doc().unwrap().history.undo.len();
    s.execute("print.setup", &json!({"preset": "Setter"})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), before + 1);
    s.execute("print.setup", &json!({"preset": "Setter"})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), before + 1);
}

#[test]
fn square_ppd_paper_rotates_imageable_edges_and_fit_scale() {
    let dir = vectorcraft_testkit::TempDir::new("printppd");
    let mut s = session();
    let path =
        temp_file(&dir, "square.ppd", b"*PPD-Adobe: \"4.3\"\n*PageSize Square: \"/PageSize[600 600]\"\n*ImageableArea Square: \"10 40 570 580\"\n");
    for (orientation, transverse, expected) in [
        ("portrait", false, [10.0, 20.0, 570.0, 560.0]),
        ("landscape", false, [40.0, 10.0, 580.0, 570.0]),
        ("portrait", true, [40.0, 10.0, 580.0, 570.0]),
        ("landscape", true, [10.0, 20.0, 570.0, 560.0]),
    ] {
        let settings = json!({"ppd": {"path": path}, "autoRotate": false, "orientation": orientation, "transverse": transverse, "scaling": "fit"});
        let v = s.execute("print.preview", &json!({"settings": settings})).unwrap();
        assert_eq!(nums(&v["sheets"][0]["imageable"]), expected, "{orientation}, {transverse}");
    }
}

#[test]
fn out_of_paper_ppd_area_uses_the_configured_margin() {
    let dir = vectorcraft_testkit::TempDir::new("printppd");
    let mut s = session();
    let path = temp_file(&dir, "outside.ppd", ppd_text(3).replace("18 36 570 720", "10 10 612.4 780").as_bytes());
    let v = s.execute("print.preview", &json!({"settings": {"ppd": {"path": path}, "autoRotate": false, "margin": 25}})).unwrap();
    assert_eq!(nums(&v["sheets"][0]["imageable"]), [25.0, 25.0, 587.0, 767.0]);
}

#[test]
fn print_ppd_fixtures_are_isolated_and_cleaned_after_failure() {
    let path = std::cell::RefCell::new(std::path::PathBuf::new());
    let failed = vectorcraft_testkit::catch_quiet(|| {
        let dir = vectorcraft_testkit::TempDir::new("printppd-cleanup");
        let first = temp_file(&dir, "fixture.ppd", ppd_text(3).as_bytes());
        *path.borrow_mut() = std::path::PathBuf::from(&first);
        let other = vectorcraft_testkit::TempDir::new("printppd-cleanup");
        let second = temp_file(&other, "fixture.ppd", b"invalid");
        assert_ne!(first, second);
        assert!(std::fs::read(&first).unwrap().starts_with(b"*PPD"));
        panic!("simulate a failed fixture consumer");
    });
    assert_eq!(failed.unwrap_err(), "simulate a failed fixture consumer");
    assert!(!path.borrow().as_os_str().is_empty());
    assert!(!path.borrow().exists(), "fixtures must be removed during unwinding");
}
