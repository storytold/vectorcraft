//! Export for Screens: sizes (factor, width, height, resolution), presets and sub-folders, Full
//! Document, Include Bleed, per-format settings, ZIP downloads and the settings the document keeps.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::screens::ScreenSize;
use super::*;

include!("../../../../engine/src/tests/support/cmd/fileio/tests_screens.rs");

fn names(r: &Value) -> Vec<String> {
    files(r).into_iter().map(|(n, _)| n).collect()
}

fn size(png: &[u8]) -> (u32, u32) {
    craft_image_codecs::decode(png)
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
        .to_rgba8()
        .dimensions()
}

#[test]
fn sizes_parse_as_factor_width_height_or_resolution() {
    assert_eq!(ScreenSize::parse("2x"), Some(ScreenSize::Scale(2.0)));
    assert_eq!(ScreenSize::parse(" 0.5 "), Some(ScreenSize::Scale(0.5)));
    assert_eq!(ScreenSize::parse("100W"), Some(ScreenSize::Width(100.0)));
    assert_eq!(ScreenSize::parse("64h"), Some(ScreenSize::Height(64.0)));
    assert_eq!(ScreenSize::parse("144ppi"), Some(ScreenSize::Ppi(144.0)));
    for bad in ["", "x", "-2x", "0w", "NaNx", "infh", "2y"] {
        assert_eq!(ScreenSize::parse(bad), None, "{bad}");
    }
    assert_eq!((ScreenSize::Scale(1.0).suffix(), ScreenSize::Scale(1.5).suffix()), (String::new(), "@1.5x".into()));
    assert_eq!(
        (ScreenSize::Width(100.0).suffix(), ScreenSize::Ppi(144.0).suffix(), ScreenSize::Ppi(144.0).label()),
        ("@100w".into(), "@2x".into(), "2x".into())
    );
}

#[test]
fn sizes_read_digits_of_other_scripts() {
    assert_eq!(ScreenSize::parse("२x"), Some(ScreenSize::Scale(2.0)));
    assert_eq!(ScreenSize::parse("૧૦૦W"), Some(ScreenSize::Width(100.0)));
    assert_eq!(ScreenSize::parse("१४४ppi"), Some(ScreenSize::Ppi(144.0)));
    // One digit set per number, and the same grammar as ASCII digits.
    for bad in ["1२x", "१.5x", "-२x", "०w"] {
        assert_eq!(ScreenSize::parse(bad), None, "{bad}");
    }
}

#[test]
fn a_width_or_height_row_gives_that_many_pixels() {
    let mut s = session(1);
    let r = export(
        &mut s,
        json!({"formats": [{"format": "png", "scale": "100w"}, {"format": "png", "height": 60}, {"format": "jpg", "scale": "80ppi"}]}),
    );
    assert_eq!(names(&r), ["Artboard-1@100w.png", "Artboard-1@60h.png", "Artboard-1@1.111x.jpg"]);
    let f = files(&r);
    assert_eq!(size(&f[0].1), (100, 75));
    assert_eq!(size(&f[1].1), (80, 60));
    assert_eq!(size(&f[2].1), (44, 33));
    // Width or height win over scale, and a bad size is refused.
    let r = export(&mut s, json!({"formats": [{"format": "png", "scale": 3, "width": 20}]}));
    assert_eq!(size(&files(&r)[0].1), (20, 15));
    for bad in [json!({"scale": "big"}), json!({"width": -5}), json!({"height": "tall"})] {
        assert!(s.execute("document.exportForScreens", &json!({"formats": [bad]})).is_err(), "{bad}");
    }
    // Vector rows ignore sizes and their suffixes.
    let r = export(&mut s, json!({"formats": [{"format": "svg", "scale": "100w", "suffix": "@100w"}]}));
    assert_eq!(names(&r), ["Artboard-1.svg"]);
}

#[test]
fn density_buckets_go_into_sub_folders() {
    let mut s = session(2);
    let r = export(&mut s, json!({"preset": "density", "range": "1"}));
    assert_eq!(
        names(&r),
        [
            "ldpi/Artboard-1.png",
            "mdpi/Artboard-1.png",
            "hdpi/Artboard-1.png",
            "xhdpi/Artboard-1.png",
            "xxhdpi/Artboard-1.png",
            "xxxhdpi/Artboard-1.png"
        ]
    );
    let widths: Vec<u32> = files(&r).iter().map(|(_, b)| size(b).0).collect();
    assert_eq!(widths, [30, 40, 60, 80, 120, 160]);
    let r = export(&mut s, json!({"preset": "mobile", "artboards": [1]}));
    assert_eq!(names(&r), ["1x/Artboard-2.png", "2x/Artboard-2@2x.png", "3x/Artboard-2@3x.png"]);
    assert!(s.execute("document.exportForScreens", &json!({"preset": "mobile", "formats": [{}]})).is_err(), "a preset or formats");
    assert!(s.execute("document.exportForScreens", &json!({"preset": "tablet"})).is_err());
    // Sub-folders by size for raster rows, by format for vector rows, or the row's own (made safe).
    let r = export(
        &mut s,
        json!({"range": "2", "subfolders": true, "formats": [{"format": "png", "scale": 2}, {"format": "svg"}, {"format": "pdf", "folder": "../print"}]}),
    );
    assert_eq!(names(&r), ["2x/Artboard-2@2x.png", "SVG/Artboard-2.svg", "..-print/Artboard-2.pdf"]);
    // A prefix names files, not folders.
    let r = export(&mut s, json!({"range": "2", "prefix": "../a\\b:", "formats": [{"format": "svg"}]}));
    assert_eq!(names(&r), ["..-a-b-Artboard-2.svg"]);
    // So does a suffix: it can't open a folder or climb out of the export folder.
    let r = export(&mut s, json!({"range": "2", "formats": [{"format": "svg", "suffix": "/../x\\..\\y"}, {"format": "png", "suffix": "-ok"}]}));
    assert_eq!(names(&r), ["Artboard-2-..-x-..-y.svg", "Artboard-2-ok.png"]);
}

/// Windows does not allow `<`, `>`, `"`, `|`, `?`, `*` or control characters in a file name
/// (<https://learn.microsoft.com/en-us/windows/win32/fileio/naming-a-file>): Export for Screens
/// writes them as `-` in a prefix and a suffix, on every platform.
#[test]
fn a_prefix_or_suffix_writes_the_characters_windows_does_not_allow_as_dashes() {
    let mut s = session(1);
    let r = export(&mut s, json!({"prefix": "a<b>c\"", "formats": [{"format": "svg", "suffix": "|d?e*f\u{1}\t"}]}));
    assert_eq!(names(&r), ["a-b-c-Artboard-1-d-e-f--.svg"]);
}

/// A file or folder named after a Windows device (`CON`, `NUL`, `COM1`…, alone or before an
/// extension) gets a `-` after the device name, and a folder loses a trailing period, on every
/// platform.
#[test]
fn device_names_and_trailing_periods_follow_windows_naming_rules() {
    let mut s = session(3);
    for (index, name) in ["CON", "CON-", "lpt1"].iter().enumerate() {
        s.execute("artboard.setProps", &json!({"index": index, "name": name})).unwrap();
    }
    let r = export(&mut s, json!({"formats": [{"format": "svg"}]}));
    assert_eq!(names(&r), ["CON-.svg", "CON--2.svg", "lpt1-.svg"]);
    let r =
        export(&mut s, json!({"range": "1", "subfolders": true, "formats": [{"format": "svg", "folder": "aux"}, {"format": "pdf", "folder": "x."}]}));
    assert_eq!(names(&r), ["aux-/CON-.svg", "x/CON-.pdf"]);
    let r = export(&mut s, json!({"range": "3", "folders": "item", "formats": [{"format": "svg"}]}));
    assert_eq!(names(&r), ["lpt1-/lpt1-.svg"]);
    // A name pattern, with an extension after the device name, and the document's own name.
    let r = export(&mut s, json!({"range": "1", "name": "<name>.tar", "formats": [{"format": "svg"}]}));
    assert_eq!(names(&r), ["CON-.tar.svg"]);
    s.execute("file.new", &json!({"width": 40, "height": 30, "name": "nul"})).unwrap();
    let r = export(&mut s, json!({"fullDocument": true, "folders": "item", "formats": [{"format": "pdf"}]}));
    assert_eq!(names(&r), ["nul-/nul-.pdf"]);
    let r = s.execute("document.exportForScreens", &json!({"zip": true, "formats": [{"format": "svg"}]})).unwrap();
    assert_eq!(r["name"], "nul-.zip");
}

/// A dot in an artboard's name stays a dot (`example.artboard.png`, #6143); a name of only dots, or
/// ending in one, still can't name another folder or end in a period, a leading dot is a dash (no
/// hidden `.draft.png`), and `/` and `:` are dashes.
#[test]
fn an_artboard_name_keeps_its_dots() {
    let mut s = session(7);
    for (index, name) in ["example.artboard", "v1.2.final", "..", "a/b:c", "trail.", ".draft", "..x.y"].iter().enumerate() {
        s.execute("artboard.setProps", &json!({"index": index, "name": name})).unwrap();
    }
    let r = export(&mut s, json!({"formats": [{"format": "png"}]}));
    assert_eq!(names(&r), ["example.artboard.png", "v1.2.final.png", "Artboard-3.png", "a-b-c.png", "trail.png", "-draft.png", "--x.y.png"]);
}

/// `first_file` names the file the export writes first, for the same params: the item's file name,
/// a prefix and a suffix with characters Windows does not allow, a range, a Windows device name,
/// every kind of folder, presets, size suffixes, a name pattern with its counter and date, an
/// export preset, a ZIP, Full Document, a single-file PDF of several artboards, Include Bleed,
/// assets, layers and the selection. It also refuses what the export refuses.
#[test]
fn the_first_file_is_the_file_the_export_writes_first() {
    let mut s = session(3);
    s.execute("artboard.setProps", &json!({"index": 1, "name": "CON"})).unwrap();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    let square = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id.0;
    let asset = s.execute("assets.add", &json!({"ids": [square], "name": "Logo?"})).unwrap()["assets"][0].as_u64().unwrap();
    s.execute("shape.ellipse", &json!({"x": 2, "y": 2, "width": 10, "height": 10})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    let written = |r: &Value| r["files"][0].as_str().or_else(|| r["files"][0]["name"].as_str()).unwrap_or_default().to_string();
    let cases = [
        json!({}),
        json!({"prefix": "a?b/", "formats": [{"format": "png", "suffix": "<x>"}]}),
        json!({"range": "2-3", "folders": "item"}),
        json!({"range": "2", "folders": "itemFormat", "formats": [{"format": "svg", "scale": "2x", "suffix": "@2x"}]}),
        json!({"preset": "mobile"}),
        json!({"preset": "density"}),
        json!({"subfolders": true, "formats": [{"format": "png", "scale": "144ppi", "folder": "a b"}]}),
        json!({"folders": "format", "formats": [{"format": "jpg", "quality": 50}]}),
        json!({
            "name": "<filename>-<name>-<scale>-<index>-###-YYYYMMDD",
            "counterStart": 7,
            "counterPer": "file",
            "date": "2026-10-17",
            "formats": [{"format": "png", "scale": "2x"}]
        }),
        json!({"name": "<suffix>", "formats": [{"format": "png", "suffix": ""}]}),
        json!({"exportPreset": "Logo Package"}),
        json!({"zip": true, "formats": [{"format": "svg"}, {"format": "png"}]}),
        json!({"fullDocument": true, "folders": "item", "formats": [{"format": "pdf"}]}),
        json!({"range": "1-2", "pdfs": "single", "formats": [{"format": "pdf"}, {"format": "png"}]}),
        json!({"range": "1-2", "pdfs": "single", "formats": [{"format": "png"}, {"format": "pdf"}]}),
        json!({"range": "1-2", "pdfs": "single", "folders": "item", "formats": [{"format": "pdf"}]}),
        json!({"fullDocument": true, "formats": [{"format": "png"}]}),
        json!({"includeBleed": true}),
        json!({"assets": [asset], "formats": [{"format": "svg"}]}),
        json!({"layers": [layer], "folders": "item"}),
        json!({"selection": "one"}),
        json!({"selection": "each", "name": "<name>"}),
    ];
    for p in cases {
        let first = super::screens::first_file(&s, &p).unwrap();
        assert_eq!(first, written(&export(&mut s, p.clone())), "{p}");
    }
    for p in [json!({"layers": [layer], "assets": [asset]}), json!({"selection": "all"}), json!({"counterPer": "row"})] {
        assert!(super::screens::first_file(&s, &p).is_err() && s.execute("document.exportForScreens", &p).is_err(), "{p}");
    }
    // A document named after a Windows device.
    s.execute("file.new", &json!({"width": 40, "height": 30, "name": "nul"})).unwrap();
    for p in [json!({"fullDocument": true, "folders": "item", "formats": [{"format": "pdf"}]}), json!({"name": "<filename>"})] {
        let first = super::screens::first_file(&s, &p).unwrap();
        assert_eq!(first, written(&export(&mut s, p.clone())), "{p}");
    }
}

/// A saved document's `<filename>`, Full Document file and ZIP are named after its file without the
/// extension, as Save names it, whatever its File Info title says.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_saved_document_exports_under_its_file_name() {
    let mut s = session(1);
    s.execute("file.info", &json!({"title": "Logo: final version"})).unwrap();
    let dir = std::env::temp_dir().join(format!("vc-screens-filename-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    s.execute("document.save", &json!({"path": dir.join("my-logo.vectorcraft").to_string_lossy()})).unwrap();
    for (p, name) in [
        (json!({"name": "<filename>__<name>", "formats": [{"format": "png"}]}), "my-logo__Artboard 1.png"),
        (json!({"fullDocument": true, "formats": [{"format": "png"}]}), "my-logo.png"),
    ] {
        assert_eq!(names(&export(&mut s, p.clone())), [name], "{p}");
        assert_eq!(super::screens::first_file(&s, &p).unwrap(), name, "{p}");
    }
    assert_eq!(export(&mut s, json!({"zip": true, "formats": [{"format": "svg"}]}))["name"], "my-logo.zip");
    let _ = std::fs::remove_dir_all(dir);
}

/// A document that has not been saved has no file: `<filename>` is its title.
#[test]
fn an_unsaved_document_exports_under_its_title() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 40, "height": 30, "name": "Poster"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 20, "height": 20})).unwrap();
    s.execute("file.info", &json!({"title": "Spring poster"})).unwrap();
    let p = json!({"name": "<filename>", "formats": [{"format": "png"}]});
    assert_eq!(names(&export(&mut s, p.clone())), ["Spring-poster.png"]);
    assert_eq!(super::screens::first_file(&s, &p).unwrap(), "Spring-poster.png");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn sub_folders_are_made_in_the_export_folder() {
    let mut s = session(1);
    let dir = std::env::temp_dir().join(format!("vc-screens-sub-{}", std::process::id()));
    let folder = dir.to_string_lossy().replace('\\', "/");
    let r = export(&mut s, json!({"folder": folder, "preset": "mobile"}));
    let written: Vec<&str> = r["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect();
    assert_eq!(written, [format!("{folder}/1x/Artboard-1.png"), format!("{folder}/2x/Artboard-1@2x.png"), format!("{folder}/3x/Artboard-1@3x.png")]);
    assert_eq!(size(&std::fs::read(dir.join("3x").join("Artboard-1@3x.png")).unwrap()), (120, 90));
    let _ = std::fs::remove_dir_all(dir);
}

/// #1713: whatever a suffix or prefix says (`..`, an absolute path, a drive, a share), every file
/// lands directly in the export folder.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_hostile_suffix_or_prefix_stays_in_the_export_folder() {
    let mut s = session(1);
    let top = std::env::temp_dir().join(format!("vc-screens-escape-{}", std::process::id()));
    let dir = top.join("out");
    let folder = dir.to_string_lossy().replace('\\', "/");
    for text in ["/../../up", "\\..\\up", "/etc/x", "C:\\Windows\\x", "\\\\server\\share\\x", "/..", ".."] {
        for key in ["suffix", "prefix"] {
            let mut p = json!({"folder": folder, "formats": [{"format": "svg"}]});
            if key == "suffix" {
                p["formats"][0][key] = json!(text);
            } else {
                p[key] = json!(text);
            }
            let r = export(&mut s, p);
            let written = std::path::PathBuf::from(r["files"][0].as_str().unwrap());
            assert!(written.is_file(), "{key} {text}");
            assert_eq!(written.parent().unwrap().canonicalize().unwrap(), dir.canonicalize().unwrap(), "{key} {text}");
        }
    }
    // Nothing beside the export folder, no folder inside it.
    assert_eq!(std::fs::read_dir(&top).unwrap().count(), 1);
    assert!(std::fs::read_dir(&dir).unwrap().all(|e| e.unwrap().path().is_file()));
    let _ = std::fs::remove_dir_all(top);
}

/// A JPEG XL row that would be one pixel wide is refused before the folder is made or the PNG row
/// before it is written.
#[test]
fn a_jpeg_xl_row_too_small_to_write_leaves_no_files() {
    let mut s = session(1);
    let dir = std::env::temp_dir().join(format!("vc-screens-jxl-{}", std::process::id()));
    let folder = dir.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
    let mut run = |width: u32| {
        s.execute("document.exportForScreens", &json!({"folder": folder, "formats": [{"format": "png"}, {"format": "jxl", "width": width}]}))
    };
    let e = run(1).unwrap_err().to_string();
    assert!(e.contains("too small for JPEG XL") && !dir.exists(), "{e}");
    assert_eq!(run(10).unwrap()["files"].as_array().unwrap().len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
    // A resolution past the limits is checked at the scale the writer keeps it to: art this narrow
    // stays too small at the most pixels per point, and a large artboard isn't at the fewest.
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 1000, "height": 1000})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 0.02, "height": 1})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let mut run = |ppi: f64, selection: Value| {
        let formats = json!([{"format": "png"}, {"format": "jxl", "ppi": ppi}]);
        s.execute("document.exportForScreens", &json!({"folder": folder, "formats": formats, "selection": selection}))
    };
    let e = run(10000.0, json!("one")).unwrap_err().to_string();
    assert!(e.contains("too small for JPEG XL") && !dir.exists(), "{e}");
    assert_eq!(run(0.1, Value::Null).unwrap()["files"].as_array().unwrap().len(), 2);
    let _ = std::fs::remove_dir_all(dir);
}

/// A raster file with a side past the limit of every format, or of its own, is refused before the folder is made and
/// before an earlier row or artboard is written. Rows that fit are all written. A row that writes the bounds of the art
/// is checked with those, and not with the artboard.
#[test]
fn a_raster_row_too_large_to_write_leaves_no_files() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 10, "height": 2})).unwrap();
    s.execute("artboard.new", &json!({"x": 20, "y": 0, "width": 1000, "height": 2})).unwrap();
    let dir = vectorcraft_testkit::TempDir::new("screens-too-large");
    let folder = dir.join("out");
    let run = |s: &mut Session, rows: &Value| s.execute("document.exportForScreens", &json!({"folder": folder.to_string_lossy(), "formats": rows}));
    let written = |r: crate::Result<Value>| r.unwrap()["files"].as_array().map(Vec::len);
    let limited = "raster exports are limited";
    for (row, text) in [
        (json!({"format": "png", "scale": 40}), limited),
        (json!({"format": "jpg", "ppi": 10000}), limited),
        (json!({"format": "tiff", "scale": 33}), limited),
        (json!({"format": "webp", "scale": 20}), "too large for WebP"),
        (json!({"format": "psd", "scale": 31}), "too large for PSD"),
    ] {
        for rows in [json!([{"format": "png"}, row]), json!([row])] {
            let e = run(&mut s, &rows).unwrap_err().to_string();
            assert!(e.contains(text) && e.contains("document.exportForScreens"), "{rows}: {e}");
            assert!(!folder.exists(), "{rows}: {e}");
        }
    }
    let malformed = json!([{"format": "png"}, {"format": "webp", "rect": [0, 0, 10]}]);
    let e = run(&mut s, &malformed).unwrap_err().to_string();
    assert!(e.contains("rect and artboard contradict each other") && !folder.exists(), "{e}");
    let rows = json!([{"format": "png"}, {"format": "webp", "scale": 2}, {"format": "psd", "ppi": 144}]);
    assert_eq!(written(run(&mut s, &rows)), Some(6));

    std::fs::remove_dir_all(&folder).unwrap();
    let of_art = json!([{"format": "png"}, {"format": "webp", "scale": 20, "useArtboards": false}]);
    s.execute("shape.rectangle", &json!({"x": 1, "y": 0, "width": 4, "height": 2})).unwrap();
    assert_eq!(written(run(&mut s, &of_art)), Some(4));
    std::fs::remove_dir_all(&folder).unwrap();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 0, "width": 1000, "height": 2})).unwrap();
    let e = run(&mut s, &of_art).unwrap_err().to_string();
    assert!(e.contains("too large for WebP") && !folder.exists(), "{e}");
}

/// A raster row that draws the art's bounds includes the reach of a placed file recovered
/// beside the document. If that row is too large, no earlier row is written.
#[test]
fn a_raster_row_too_large_with_a_relative_placed_file_leaves_no_files() {
    use craft_geom::{Affine, Rect};
    use std::sync::Arc;
    use vectorcraft_doc::color::{Color, Paint};
    use vectorcraft_doc::links::hash_bytes;
    use vectorcraft_doc::placed_document::key_for;
    use vectorcraft_doc::{Appearance, Document, Effect, ImageBlob, LinkInfo, Node, NodeKind, PlacedDocument};

    let dir = vectorcraft_testkit::TempDir::new("screens-relative-placed-bounds");
    let source_name = "shadow.vectorcraft";
    let mut source = Document::new(20.0, 2.0);
    let id = source.alloc_id();
    let layer = source.layers[0].id;
    let shape = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 2.0));
    let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    source.insert(Some(layer), 0, Node::path(id, shape, look)).unwrap();
    Arc::make_mut(&mut source.layers[0]).appearance.effects.push(Effect {
        id: "stylize.dropShadow".into(),
        params: json!({"x": 20, "y": 0, "blur": 0, "opacity": 100}),
        visible: true,
    });
    let bytes = vectorcraft_format::save_file(&source);
    std::fs::write(dir.join(source_name), &bytes).unwrap();

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 20, "height": 2})).unwrap();
    s.execute("document.save", &json!({"path": dir.join("parent.vectorcraft")})).unwrap();
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let hash = hash_bytes(&bytes);
    let key = key_for(&hash, 1, true, Default::default());
    let mut png = Vec::new();
    image::RgbImage::from_pixel(20, 2, image::Rgb([0, 0, 0])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let mut proxy = ImageBlob::new("image/png", png);
    proxy.proxy = Some(proxy.bytes.clone());
    d.images.insert(key.clone(), proxy);
    let placed = PlacedDocument {
        link: LinkInfo {
            path: dir.join("missing").join(source_name).to_string_lossy().into_owned(),
            relative: Some(source_name.into()),
            hash: Some(hash),
            size: Some(bytes.len() as u64),
            ..LinkInfo::default()
        },
        key,
        width: 20.0,
        height: 2.0,
        xf: Affine::scale(15.0),
        bounding: true,
        page_box: Default::default(),
        placement: Default::default(),
    };
    let id = d.alloc_id();
    d.insert(Some(d.layers[0].id), 0, Node::new(id, NodeKind::PlacedDocument(Box::new(placed)))).unwrap();

    let folder = dir.join("out");
    let rows = json!([{"format": "png"}, {"format": "webp", "scale": 40, "useArtboards": false}]);
    let e = s.execute("document.exportForScreens", &json!({"folder": folder, "formats": rows})).unwrap_err().to_string();
    assert!(e.contains("too large for WebP") && !folder.exists(), "{e}");
}

/// A prepared export uses the trimming preference captured before encoding.
#[test]
fn a_prepared_export_keeps_its_stroke_trimming_setting() {
    use craft_geom::{BezPath, PathData, Point, kurbo};
    use vectorcraft_doc::color::{Color, Paint};
    use vectorcraft_doc::{Appearance, LineCap, Node};
    use vectorcraft_render::effects::stroke::with_trim_inner_lobes;

    let mut s = session(1);
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let center = Point::new(20.0, 15.0);
    let mut arc = BezPath::new();
    arc.move_to(center + (3.0, 0.0));
    kurbo::Arc::new(center, (3.0, 3.0), 0.0, 1.5 * std::f64::consts::PI, 0.0).to_cubic_beziers(0.01, |a, b, c| arc.curve_to(a, b, c));
    let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 15.0);
    ap.stroke_mut().unwrap().cap = LineCap::Butt;
    let art = Node::path(d.alloc_id(), PathData::from_bezpath(&arc), ap);
    d.insert(Some(d.layers[0].id), usize::MAX, art).unwrap();

    let p = json!({"formats": [{"format": "svg"}]});
    let full = with_trim_inner_lobes(false, || export(&mut s, p.clone()));
    let trimmed = with_trim_inner_lobes(true, || export(&mut s, p.clone()));
    let prepared = with_trim_inner_lobes(true, || s.prepare_screen_export("document.exportForScreens", &p)).unwrap();
    let (written, _) = with_trim_inner_lobes(false, || write_prepared(prepared));
    assert_ne!(files(&full), files(&trimmed));
    assert_eq!(files(&written), files(&trimmed));
}

#[test]
fn a_prepared_export_holds_the_document_as_it_was() {
    let mut s = session(1);
    let p = json!({"formats": [{"format": "svg"}]});
    let want = export(&mut s, p.clone());
    let prepared = s.prepare_screen_export("document.exportForScreens", &p).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    assert_ne!(export(&mut s, p), want, "the edit changes the file");
    assert_eq!(write_prepared(prepared).0, want);
}

/// Output All Blacks as Rich Black (Appearance of Black › Printing / Exporting) makes the RGB files
/// draw a CMYK black as RGB black, prepared or not.
#[test]
fn rich_black_reaches_the_files() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 40, "height": 30, "colorMode": "cmyk"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": {"c": 0, "m": 0, "y": 0, "k": 1}})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 40, "height": 30})).unwrap();
    let p = json!({"formats": [{"format": "png"}]});
    let px = |r: &Value| {
        craft_image_codecs::decode(&files(r)[0].1)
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
            .to_rgba8()
            .get_pixel(10, 10)
            .0
    };
    s.execute("prefs.set", &json!({"key": "blackOutput", "value": "accurate"})).unwrap();
    let accurate = px(&export(&mut s, p.clone()));
    assert!(accurate[0] > 10, "accurate: dark grey, {accurate:?}");
    s.execute("prefs.set", &json!({"key": "blackOutput", "value": "rich"})).unwrap();
    assert_eq!(px(&export(&mut s, p.clone())), [0, 0, 0, 255]);
    let (prepared, _) = write_prepared(s.prepare_screen_export("document.exportForScreens", &p).unwrap());
    assert_eq!(px(&prepared), [0, 0, 0, 255]);
}

/// A cancel stops a prepared export before its next file; the file written before it stays.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_canceled_export_stops_before_its_next_file() {
    let mut s = session(3);
    let dir = std::env::temp_dir().join(format!("vc-screens-cancel-{}", std::process::id()));
    let folder = dir.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
    let prepared = s.prepare_screen_export("document.exportForScreens", &json!({"folder": folder, "formats": [{"format": "svg"}]})).unwrap();
    let progress = super::progress::Progress::new();
    let mut written = vec![];
    let r = super::progress::scope(&progress, || {
        prepared.write(&mut |path: &str, _: &[u8]| {
            written.push(path.to_string());
            progress.cancel();
            Ok(())
        })
    });
    assert!(matches!(r, Err(crate::EngineError::Cancelled)), "{r:?}");
    assert_eq!(written, [format!("{folder}/Artboard-1.svg")]);
    let _ = std::fs::remove_dir_all(dir);
}

/// A prepared export reports one progress step per file, and the raster encoders' artboard steps
/// are not reported.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_prepared_export_counts_its_files() {
    let mut s = session(3);
    let dir = std::env::temp_dir().join(format!("vc-screens-steps-{}", std::process::id()));
    let folder = dir.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
    let rows = json!([{"format": "png"}, {"format": "png", "scale": "2x"}]);
    let prepared = s.prepare_screen_export("document.exportForScreens", &json!({"folder": folder, "formats": rows})).unwrap();
    let progress = super::progress::Progress::of_files();
    let mut seen = vec![];
    let r = super::progress::scope(&progress, || {
        prepared.write(&mut |_: &str, _: &[u8]| {
            seen.push(progress.counts());
            Ok(())
        })
    });
    assert!(r.is_ok(), "{r:?}");
    assert_eq!(seen, (0..6).map(|n| (n, 6)).collect::<Vec<_>>());
    assert!(progress.counts_files());
    let _ = std::fs::remove_dir_all(dir);
}

/// The warnings in `r` that contain `text`.
fn warned<'a>(r: &'a Value, text: &str) -> Vec<&'a str> {
    r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).filter(|w| w.contains(text)).collect()
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn every_reply_says_once_when_an_image_could_not_be_decoded() {
    let mut s = session(1);
    let rows = json!([{"format": "png"}, {"format": "jpg", "scale": "2x"}]);
    assert_eq!(export(&mut s, json!({ "formats": rows }))["warnings"], json!([]));
    // The renderer can't decode the placed image and draws nothing in its place.
    crate::tests_menucmds::place_undecodable_png(&mut s);
    let dir = std::env::temp_dir().join(format!("vc-screens-undecoded-{}", std::process::id()));
    let folder = dir.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
    for p in [
        json!({ "formats": rows }),
        json!({ "formats": rows, "zip": true }),
        json!({ "formats": rows, "folder": folder }),
        json!({ "formats": rows, "folder": folder, "zip": true }),
        json!({ "formats": rows, "fullDocument": true }),
    ] {
        let r = export(&mut s, p.clone());
        assert_eq!(warned(&r, "couldn't be decoded").len(), 1, "{p}: {}", r["warnings"]);
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3, "the files are still written");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn type_in_a_missing_family_is_named_once_for_every_format() {
    let mut s = session(2);
    s.execute("text.create", &json!({"x": 5, "y": 20, "text": "Ab", "font": "Nonexistent Sans Probe"})).unwrap();
    let r = export(&mut s, json!({"formats": [{"format": "png"}, {"format": "pdf"}, {"format": "eps"}]}));
    let fallback = warned(&r, "fallback font");
    assert_eq!(fallback.len(), 1, "{}", r["warnings"]);
    assert!(fallback[0].contains("Nonexistent Sans Probe"), "{fallback:?}");
}

/// What a later file loses comes before a note on the options: the second artboard's WebP says
/// its type doesn't fit, before the note on the row's option that WebP doesn't read.
#[test]
fn what_any_file_loses_comes_before_the_notes_on_the_options() {
    let mut s = session(2);
    let second = s.doc().unwrap().doc.artboards[1].rect;
    let area = json!({"width": 30, "height": 8});
    s.execute("text.create", &json!({"x": second.x0 + 2.0, "y": second.y0 + 2.0, "size": 12, "area": area, "text": "Ab\nCd\nEf\nGh"})).unwrap();
    let r = export(&mut s, json!({"formats": [{"format": "webp", "interlaced": true}]}));
    let warnings: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings[0].contains("doesn't fit its frame"), "{warnings:?}");
    assert!(warnings[1].starts_with("`formats[0].interlaced` was not used"), "{warnings:?}");
}

#[test]
fn full_document_gives_one_file_per_format() {
    let mut s = session(3);
    let r = export(
        &mut s,
        json!({"fullDocument": true, "range": "2", "prefix": "x-", "formats": [{"format": "pdf"}, {"format": "png", "scale": 2}, {"format": "svg"}]}),
    );
    let f = files(&r);
    let title = super::file_stem(&s.doc().unwrap().doc.title);
    assert_eq!(names(&r), [format!("x-{title}.pdf"), format!("x-{title}@2x.png"), format!("x-{title}.svg")]);
    assert_eq!(vectorcraft_pdf::import(&f[0].1).unwrap().artboards.len(), 3, "one page per artboard, whatever the range");
    // The bounds of the art: the square and its 1 pt stroke.
    assert_eq!(size(&f[1].1), (42, 42));
    // Nothing visible: nothing to export but the PDF.
    let mut empty = session(1);
    empty.execute("edit.undo", &json!({})).unwrap();
    assert!(empty.execute("document.exportForScreens", &json!({"fullDocument": true, "formats": [{"format": "png"}]})).is_err());
    assert_eq!(files(&export(&mut empty, json!({"fullDocument": true, "formats": [{"format": "pdf"}]}))).len(), 1);
}

#[test]
fn include_bleed_grows_each_artboard() {
    let mut s = session(1);
    s.execute("document.setup", &json!({"bleed": [2, 4, 6, 8]})).unwrap();
    let r = export(&mut s, json!({"includeBleed": true, "formats": [{"format": "png"}, {"format": "png", "scale": "108w", "suffix": "-w"}]}));
    let f = files(&r);
    assert_eq!(size(&f[0].1), (54, 36), "40 + 6 + 8 by 30 + 2 + 4");
    assert_eq!(size(&f[1].1), (108, 72), "the width counts the bleed");
    let r = export(&mut s, json!({"formats": [{"format": "png"}]}));
    assert_eq!(size(&files(&r)[0].1), (40, 30), "without it, the artboard alone");
}

/// Include Bleed puts the bleed on a PDF/X row's page, so the row doesn't warn that it leaves the
/// bleed out, unless the row sets a bleed of 0 itself.
#[test]
fn include_bleed_pdfx_rows_do_not_warn_about_the_bleed() {
    let mut s = session(1);
    s.execute("document.setup", &json!({"bleed": 6})).unwrap();
    let warned = |r: &Value| r["warnings"].as_array().unwrap().iter().any(|w| w == super::pdf::BLEED_LEFT_OUT);
    let row = json!([{"format": "pdf", "standard": "pdfX4"}]);
    assert!(warned(&export(&mut s, json!({"formats": row}))));
    assert!(!warned(&export(&mut s, json!({"includeBleed": true, "formats": row}))));
    let zero = json!([{"format": "pdf", "standard": "pdfX4", "bleed": {"top": 0, "bottom": 0, "left": 0, "right": 0}}]);
    assert!(warned(&export(&mut s, json!({"includeBleed": true, "formats": zero}))), "the row's own bleed of 0 leaves the bleed out");
    // A selection is written on a page of its own bounds, which Include Bleed doesn't grow.
    s.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 10, "height": 10})).unwrap();
    assert!(warned(&export(&mut s, json!({"includeBleed": true, "selection": "one", "formats": row}))));
}

/// A PDF row with a bleed warns about art that reaches an artboard's edge and stops short of the
/// bleed, with or without Include Bleed: the page's trim is the artboard either way. It doesn't
/// warn about art that reaches the bleed, or on a page of a selection's bounds.
#[test]
fn pdf_rows_warn_about_art_short_of_the_bleed_on_artboard_pages_only() {
    let warned = |r: &Value| r["warnings"].as_array().unwrap().iter().any(|w| super::pdf::is_short_of_bleed(w.as_str().unwrap()));
    let row = json!([{"format": "pdf", "bleed": {"useDocument": true}}]);
    let mut s = session(1);
    s.execute("document.setup", &json!({"bleed": 6})).unwrap();
    // Against the artboard's top edge.
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 40, "height": 10})).unwrap();
    assert!(warned(&export(&mut s, json!({"formats": row}))));
    assert!(warned(&export(&mut s, json!({"includeBleed": true, "formats": row}))));
    assert!(warned(&export(&mut s, json!({"includeBleed": true, "formats": [{"format": "pdf"}]}))), "the row takes the document's bleed");
    assert!(!warned(&export(&mut s, json!({"selection": "one", "formats": row}))));
    assert!(!warned(&export(&mut s, json!({"includeBleed": true, "selection": "one", "formats": row}))));
    // Out to the bleed edge on the top, left and right.
    let mut s = session(1);
    s.execute("document.setup", &json!({"bleed": 6})).unwrap();
    s.execute("shape.rectangle", &json!({"x": -6, "y": -6, "width": 52, "height": 16})).unwrap();
    assert!(!warned(&export(&mut s, json!({"formats": row}))));
    assert!(!warned(&export(&mut s, json!({"includeBleed": true, "formats": row}))));
    // Without a document bleed, a row's own bleed warns.
    let mut s = session(1);
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 40, "height": 10})).unwrap();
    let row = json!([{"format": "pdf", "bleed": {"top": 6, "bottom": 6, "left": 6, "right": 6}}]);
    assert!(warned(&export(&mut s, json!({"includeBleed": true, "formats": row}))));
}

/// Each `[x0 y0 x1 y1]` that follows `key` in a PDF's bytes, in the order the file has them, read
/// as text without VectorCraft's PDF reader (PDF 32000-1:2008, 14.11.2, Page Boundaries).
fn raw_boxes(pdf: &[u8], key: &str) -> Vec<[f64; 4]> {
    let text = String::from_utf8_lossy(pdf);
    text.match_indices(key)
        .map(|(at, _)| {
            let mut words = text[at + key.len()..].split(|c: char| c.is_whitespace() || matches!(c, '[' | ']')).filter(|w| !w.is_empty());
            std::array::from_fn(|_| words.next().and_then(|w| w.parse().ok()).unwrap_or(f64::NAN))
        })
        .collect()
}

/// A page's MediaBox, BleedBox and TrimBox sizes `(width, height)` in points, and the trim's
/// distance from the bleed box's left and bottom edges.
type PageSizes = ((f64, f64), (f64, f64), (f64, f64), (f64, f64));

/// [`PageSizes`] of each page of `pdf`.
fn page_sizes(pdf: &[u8]) -> Vec<PageSizes> {
    let size = |b: &[f64; 4]| (b[2] - b[0], b[3] - b[1]);
    let (media, bleed, trim) = (raw_boxes(pdf, "/MediaBox"), raw_boxes(pdf, "/BleedBox"), raw_boxes(pdf, "/TrimBox"));
    assert!(!trim.is_empty() && media.len() == trim.len() && bleed.len() == trim.len(), "a MediaBox, BleedBox and TrimBox per page");
    (0..trim.len()).map(|i| (size(&media[i]), size(&bleed[i]), size(&trim[i]), (trim[i][0] - bleed[i][0], trim[i][1] - bleed[i][1]))).collect()
}

/// With Include Bleed, a PDF page keeps the artboard as its TrimBox and puts the bleed around it
/// once (PDF 32000-1:2008, 14.11.2: the trim box is the finished page, the bleed box holds it): the
/// document's bleed when the row asks for it or sets none, else the row's own values.
#[test]
fn include_bleed_pdf_pages_trim_at_the_artboard() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100, "artboards": 2})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    s.execute("document.setup", &json!({"bleed": 9})).unwrap();
    let pages = |s: &mut Session, p: Value| -> Vec<PageSizes> {
        let r = export(s, p);
        files(&r).iter().filter(|(n, _)| n.ends_with(".pdf")).flat_map(|(_, b)| page_sizes(b)).collect()
    };
    let one = |media: f64, bleed: f64, trim: f64| ((media, media), (bleed, bleed), (trim, trim), ((bleed - trim) / 2.0, (bleed - trim) / 2.0));
    let document = json!({"format": "pdf", "bleed": {"useDocument": true}});
    let sides = |b: f64| json!({"top": b, "bottom": b, "left": b, "right": b});
    for (p, want) in [
        (json!({"includeBleed": true, "artboard": 0, "formats": [document]}), one(118.0, 118.0, 100.0)),
        (json!({"includeBleed": true, "artboard": 0, "formats": [{"format": "pdf"}]}), one(118.0, 118.0, 100.0)),
        (json!({"includeBleed": true, "artboard": 0, "formats": [{"format": "pdf", "preset": "High Quality Print"}]}), one(118.0, 118.0, 100.0)),
        (json!({"includeBleed": true, "artboard": 0, "formats": [{"format": "pdf", "bleed": sides(3.0)}]}), one(106.0, 106.0, 100.0)),
        (json!({"includeBleed": true, "artboard": 0, "formats": [{"format": "pdf", "bleed": sides(0.0)}]}), one(100.0, 100.0, 100.0)),
        (json!({"artboard": 0, "formats": [document]}), one(118.0, 118.0, 100.0)),
        (json!({"artboard": 0, "formats": [{"format": "pdf"}]}), one(100.0, 100.0, 100.0)),
    ] {
        assert_eq!(pages(&mut s, p.clone()), [want], "{p}");
    }
    // Every page of a single file and of the Full Document, each artboard its own trim.
    for p in [
        json!({"includeBleed": true, "pdfs": "single", "formats": [document]}),
        json!({"includeBleed": true, "fullDocument": true, "formats": [document]}),
    ] {
        assert_eq!(pages(&mut s, p.clone()), [one(118.0, 118.0, 100.0); 2], "{p}");
    }
    // A row with printer's marks: the sheet grows past the bleed box for them, around the same trim.
    let marked = pages(
        &mut s,
        json!({"includeBleed": true, "artboard": 0, "formats": [{"format": "pdf", "bleed": {"useDocument": true}, "marks": {"trim": true}}]}),
    );
    let [(media, bleed, trim, at)] = marked[..] else { panic!("one page: {marked:?}") };
    assert_eq!((bleed, trim, at), ((118.0, 118.0), (100.0, 100.0), (9.0, 9.0)));
    assert!(media.0 > 118.0 && media.1 > 118.0, "{media:?}");
    // A row that sets no bleed writes the same file as one that asks for the document's: one file.
    let r = export(&mut s, json!({"includeBleed": true, "artboard": 0, "formats": [{"format": "pdf"}, document]}));
    assert_eq!(names(&r).len(), 1, "{:?}", names(&r));
    // So does it with a top-level anti-aliasing mode, which both rows take.
    let r = export(&mut s, json!({"includeBleed": true, "artboard": 0, "antiAlias": "art", "formats": [{"format": "pdf"}, document]}));
    assert_eq!(names(&r).len(), 1, "{:?}", names(&r));
    // And with a saved PDF preset, which writes out every bleed value for both rows.
    s.execute("pdf.preset.save", &json!({"name": "Saved Default"})).unwrap();
    let saved = |bleed: Option<Value>| {
        let mut row = json!({"format": "pdf", "preset": "Saved Default"});
        if let Some(b) = bleed {
            row["bleed"] = b;
        }
        row
    };
    let r = export(&mut s, json!({"includeBleed": true, "artboard": 0, "formats": [saved(None), saved(Some(json!({"useDocument": true})))]}));
    assert_eq!(names(&r).len(), 1, "{:?}", names(&r));
    assert_eq!(pages(&mut s, json!({"includeBleed": true, "artboard": 0, "formats": [saved(None)]})), [one(118.0, 118.0, 100.0)]);
    // A raster row of the same export still holds the bleed in its pixels.
    let r = export(&mut s, json!({"includeBleed": true, "artboard": 0, "formats": [document, {"format": "png"}]}));
    let png = files(&r).into_iter().find(|(n, _)| n.ends_with(".png")).unwrap().1;
    assert_eq!(size(&png), (118, 118));
}

#[test]
fn png_8_rows_write_indexed_colour() {
    let mut s = session(1);
    let r = export(&mut s, json!({"formats": [{"format": "png8"}, {"format": "png"}]}));
    let f = files(&r);
    // The IHDR colour type: 3 (indexed) for PNG 8, 6 (RGBA) for PNG; both are .png, the PNG 8 row
    // written first.
    assert_eq!(names(&r), ["Artboard-1.png", "Artboard-1-2.png"], "the same file name: the second row's file is numbered");
    assert_eq!((f[0].1[25], f[1].1[25]), (3, 6));
    let r = export(&mut s, json!({"formats": [{"format": "png8", "suffix": "-8"}, {"format": "png"}]}));
    let f = files(&r);
    assert_eq!((f[0].1[25], f[1].1[25]), (3, 6));
}

/// Without a name pattern, a row that writes a different file under a name another row's file
/// already has gets `-2`, `-3`… as a name pattern's files do, compared without case; the first
/// file keeps its name, and two identical rows still write one file.
#[test]
fn a_second_file_with_a_taken_name_is_numbered() {
    let mut s = session(1);
    let px = |png: &[u8]| {
        craft_image_codecs::decode(png)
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
            .to_rgba8()
            .get_pixel(1, 1)
            .0
    };
    let rows = json!([{"format": "png", "background": "black"}, {"format": "png", "background": "white"}, {"format": "png", "background": "black"}]);
    let r = export(&mut s, json!({ "formats": rows }));
    assert_eq!(names(&r), ["Artboard-1.png", "Artboard-1-2.png"]);
    let f = files(&r);
    assert_eq!((px(&f[0].1), px(&f[1].1)), ([0, 0, 0, 255], [255, 255, 255, 255]));
    // Row folders that differ only in case are one folder, spelled as the first row spells it.
    let rows = json!([{"format": "png", "folder": "Print"}, {"format": "png", "folder": "print", "scale": 2, "suffix": ""}, {"format": "svg", "folder": "PRINT"}]);
    let r = export(&mut s, json!({"subfolders": true, "formats": rows}));
    assert_eq!(names(&r), ["Print/Artboard-1.png", "Print/Artboard-1-2.png", "Print/Artboard-1.svg"]);
    assert_eq!(size(&files(&r)[1].1), (80, 60));
}

/// Distinct raster scales that display the same rounded suffix still need distinct files.
#[test]
fn distinct_exact_scales_with_the_same_label_export_two_files() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 4000, "height": 20})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 10, "height": 10})).unwrap();
    let p = json!({"formats": [
        {"format": "png", "scale": "1.2341x"},
        {"format": "png", "scale": "1.2344x"},
        {"format": "png", "scale": "1.2341x"}
    ]});
    let expected = ["Artboard-1@1.234x.png", "Artboard-1@1.234x-2.png"];
    assert_eq!(super::screen_file_names(&s, &p).unwrap(), expected);
    let r = export(&mut s, p);
    assert_eq!(names(&r), expected);
    let f = files(&r);
    assert_eq!(size(&f[0].1), (4936, 25));
    assert_eq!(size(&f[1].1), (4938, 25));
}

/// Fractional pixel-size requests can straddle a whole-pixel rounding boundary.
#[test]
fn distinct_exact_widths_and_heights_with_the_same_label_export_separate_files() {
    let mut s = session(1);
    let p = json!({"formats": [
        {"format": "png", "scale": "100.4999w"},
        {"format": "png", "scale": "100.5001w"},
        {"format": "png", "scale": "50.4999h"},
        {"format": "png", "scale": "50.5001h"},
        {"format": "png", "scale": "100.4999w"},
        {"format": "png", "scale": "50.4999h"}
    ]});
    let expected = ["Artboard-1@100.5w.png", "Artboard-1@100.5w-2.png", "Artboard-1@50.5h.png", "Artboard-1@50.5h-2.png"];
    assert_eq!(super::screen_file_names(&s, &p).unwrap(), expected);
    let r = export(&mut s, p);
    assert_eq!(names(&r), expected);
    let f = files(&r);
    assert_eq!((size(&f[0].1).0, size(&f[1].1).0), (100, 101));
    assert_eq!((size(&f[2].1).1, size(&f[3].1).1), (50, 51));
}

/// Scale and ppi aliases with the same effective resolution still denote one file.
#[test]
fn equivalent_scale_and_ppi_rows_still_export_one_file() {
    let mut s = session(1);
    let p = json!({"formats": [
        {"format": "png", "scale": "2x"},
        {"format": "png", "scale": "144ppi"},
        {"format": "png", "scale": "2x"}
    ]});
    let expected = ["Artboard-1@2x.png"];
    assert_eq!(super::screen_file_names(&s, &p).unwrap(), expected);
    let r = export(&mut s, p);
    assert_eq!(names(&r), expected);
    assert_eq!(size(&files(&r)[0].1), (80, 60));
    // 72 × 0.3 is not exactly 21.6 in floating point.
    let p = json!({"formats": [{"format": "png", "scale": "0.3x"}, {"format": "png", "scale": "21.6ppi"}]});
    assert_eq!(super::screen_file_names(&s, &p).unwrap(), ["Artboard-1@0.3x.png"]);
}

#[test]
fn out_of_range_resolutions_are_clamped_and_scales_are_refused() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 160, "height": 8})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 2, "y": 2, "width": 4, "height": 4})).unwrap();

    let p = json!({"formats": [{"format": "png", "scale": "7200ppi"}, {"format": "png", "scale": "100x"}]});
    assert_eq!(super::screen_file_names(&s, &p).unwrap(), ["Artboard-1@100x.png", "Artboard-1@100x-2.png"]);

    let r = export(&mut s, json!({"formats": [{"format": "png", "scale": "0.36ppi"}]}));
    assert_eq!(size(&files(&r)[0].1), (2, 1));
    assert_eq!(warned(&r, "ppi 0.36").len(), 1, "{}", r["warnings"]);

    let r = export(&mut s, json!({"formats": [{"format": "png", "scale": "7200ppi"}]}));
    assert_eq!(size(&files(&r)[0].1), (10240, 512));
    assert_eq!(warned(&r, "ppi 7200").len(), 1, "{}", r["warnings"]);

    for scale in ["100x", "0.005x"] {
        let p = json!({"formats": [{"format": "png", "scale": scale}]});
        assert!(s.execute("document.exportForScreens", &p).is_err(), "{scale}");
    }
}

/// Names and folders that differ only in case match when a letter's lower case depends on where
/// it stands: Greek `ΟΣ` lower-cases to `ος`, which a case-insensitive file system treats as `οσ`.
#[test]
fn names_that_differ_only_in_greek_sigmas_are_numbered() {
    let mut s = session(2);
    s.execute("artboard.setProps", &json!({"index": 0, "name": "ΟΣ"})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 1, "name": "οσ"})).unwrap();
    let r = export(&mut s, json!({"name": "<name>", "formats": [{"format": "svg"}]}));
    assert_eq!(names(&r), ["ΟΣ.svg", "οσ-2.svg"]);
    let rows = json!([{"format": "png", "folder": "ΟΣ"}, {"format": "svg", "folder": "οσ"}]);
    let r = export(&mut s, json!({"range": "1", "subfolders": true, "formats": rows}));
    assert_eq!(names(&r), ["ΟΣ/ΟΣ.png", "ΟΣ/ΟΣ.svg"]);
    // Each item still gets a folder of its own.
    let r = export(&mut s, json!({"folders": "item", "formats": [{"format": "svg"}]}));
    assert_eq!(names(&r), ["ΟΣ/ΟΣ.svg", "οσ-2/οσ-2.svg"]);
    // Letters whose full upper case is two characters still match their other case.
    s.execute("artboard.setProps", &json!({"index": 0, "name": "ᾀ"})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 1, "name": "ᾈ"})).unwrap();
    let r = export(&mut s, json!({"name": "<name>", "formats": [{"format": "svg"}]}));
    assert_eq!(names(&r), ["ᾀ.svg", "ᾈ-2.svg"]);
    // So do names whose lower case is longer than the name: `İ` lower-cases to `i̇`.
    s.execute("artboard.setProps", &json!({"index": 0, "name": "İ"})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 1, "name": "i\u{307}"})).unwrap();
    let r = export(&mut s, json!({"name": "<name>", "formats": [{"format": "svg"}]}));
    assert_eq!(names(&r), ["İ.svg", "i\u{307}-2.svg"]);
}

/// Dotless `ı` and dotted `İ` are letters of their own, as on NTFS and in Unicode case folding
/// outside Turkic languages: names and folders spelled with them keep their own files, while `i`
/// and `I` still match.
#[test]
fn dotless_and_dotted_i_are_not_plain_i() {
    let mut s = session(4);
    for (index, name) in ["i", "ı", "İ", "I"].into_iter().enumerate() {
        s.execute("artboard.setProps", &json!({"index": index, "name": name})).unwrap();
    }
    let r = export(&mut s, json!({"name": "<name>", "formats": [{"format": "svg"}]}));
    assert_eq!(names(&r), ["i.svg", "ı.svg", "İ.svg", "I-2.svg"]);
    let rows = json!([{"format": "svg", "folder": "i"}, {"format": "svg", "folder": "ı"}, {"format": "svg", "folder": "İ"}, {"format": "svg", "folder": "I"}]);
    let r = export(&mut s, json!({"range": "1", "subfolders": true, "formats": rows}));
    assert_eq!(names(&r), ["i/i.svg", "ı/i.svg", "İ/i.svg"]);
}

/// A fresh folder for one test, emptied first and removed when dropped (also when an assertion
/// fails).
#[cfg(not(target_arch = "wasm32"))]
struct Folder(std::path::PathBuf);

#[cfg(not(target_arch = "wasm32"))]
impl Folder {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("vc-screens-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        Self(dir)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The numbered file is written beside the first one, and the reply lists both paths.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_numbered_file_is_written_into_the_first_rows_folder() {
    let mut s = session(1);
    let tmp = Folder::new("taken");
    let dir = &tmp.0;
    let folder = dir.to_string_lossy().replace('\\', "/");
    let rows = json!([{"format": "png", "folder": "Print"}, {"format": "png", "folder": "print", "background": "white"}]);
    let r = export(&mut s, json!({"folder": folder, "subfolders": true, "formats": rows}));
    let written: Vec<&str> = r["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect();
    assert_eq!(written, [format!("{folder}/Print/Artboard-1.png"), format!("{folder}/Print/Artboard-1-2.png")]);
    let entries: Vec<String> = std::fs::read_dir(dir.join("Print")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(entries.len(), 2, "{entries:?}");
    assert_eq!(std::fs::read_dir(dir).unwrap().count(), 1, "one sub-folder");
}

/// An export into the folder an export preset keeps, for a client whose read roots don't hold that
/// folder: the reply leaves out the ZIP's path and names the files relative to the folder. A folder
/// inside the read roots, and one the client gives, stay whole.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_presets_folder_outside_the_read_root_is_left_out_of_the_reply() {
    use crate::file_access::{AutomationRoots, confine};

    let mut s = session(1);
    let tmp = Folder::new("preset-roots");
    let (inside, out) = (tmp.0.join("in"), tmp.0.join("out"));
    for f in [&inside, &out] {
        std::fs::create_dir_all(f).unwrap();
    }
    let folder = out.to_string_lossy().replace('\\', "/");
    let settings = json!({"formats": [{"format": "png", "folder": "1x"}], "subfolders": true, "folder": folder});
    s.execute("document.exportPresets.save", &json!({"name": "Kept", "settings": settings})).unwrap();
    let write_only = AutomationRoots::new(&[inside.as_path()], &[out.as_path()]).unwrap();
    let both = AutomationRoots::new(&[inside.as_path(), out.as_path()], &[out.as_path()]).unwrap();
    let run = |s: &mut Session, roots: &Option<std::sync::Arc<AutomationRoots>>, p: Value| confine(roots.as_ref(), || export(s, p));

    let r = run(&mut s, &write_only, json!({"exportPreset": "Kept"}));
    assert_eq!(r["files"], json!(["1x/Artboard-1.png"]), "{r}");
    assert!(out.join("1x/Artboard-1.png").is_file());
    let r = run(&mut s, &write_only, json!({"exportPreset": "Kept", "zip": true}));
    assert_eq!((r.get("path"), &r["files"]), (None, &json!(["1x/Artboard-1.png"])), "{r}");
    assert!(!r.to_string().contains(&folder), "{r}");
    // Inside the read roots, or given by the client: whole.
    assert_eq!(run(&mut s, &both, json!({"exportPreset": "Kept"}))["files"], json!([format!("{folder}/1x/Artboard-1.png")]));
    s.replace_check = Some(std::sync::Arc::new(|_| true));
    let r = run(&mut s, &write_only, json!({"exportPreset": "Kept"}));
    assert_eq!(r["replaces"], json!(["1x/Artboard-1.png"]));
    assert!(!r.to_string().contains(&folder));
    assert_eq!(run(&mut s, &both, json!({"exportPreset": "Kept"}))["replaces"], json!([format!("{folder}/1x/Artboard-1.png")]));
    let r = run(&mut s, &write_only, json!({"exportPreset": "Kept", "zip": true}));
    assert!(r["replaces"].as_array().unwrap().iter().any(|p| p.as_str().unwrap().ends_with(".zip")));
    assert!(!r.to_string().contains(&folder), "ZIP replacement names also hide the preset folder");
    let r = run(&mut s, &write_only, json!({"exportPreset": "Kept", "folder": folder}));
    assert_eq!(r["replaces"], json!([format!("{folder}/1x/Artboard-1.png")]), "an explicitly supplied folder stays whole");
    s.replace_check = None;
    let r = run(&mut s, &write_only, json!({"exportPreset": "Kept", "folder": folder, "zip": true}));
    assert!(r["path"].as_str().is_some_and(|p| p.starts_with(&format!("{folder}/")) && p.ends_with(".zip")), "{r}");
}

/// An export into the folder an export preset keeps, refused because that folder is outside the
/// client's read and write roots: the error names the folder by its name only. A folder the client
/// gives stays whole in the error.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_refused_export_into_a_presets_folder_outside_the_read_root_names_it_by_its_name() {
    use crate::file_access::{AutomationRoots, confine};

    let mut s = session(1);
    let tmp = Folder::new("preset-refused");
    let (inside, out) = (tmp.0.join("in"), tmp.0.join("kept-out"));
    for f in [&inside, &out] {
        std::fs::create_dir_all(f).unwrap();
    }
    let folder = out.to_string_lossy().replace('\\', "/");
    let settings = json!({"formats": [{"format": "png"}], "folder": folder});
    s.execute("document.exportPresets.save", &json!({"name": "Kept", "settings": settings})).unwrap();
    let confined = AutomationRoots::new(&[inside.as_path()], &[inside.as_path()]).unwrap();
    let mut run = |p: Value| confine(confined.as_ref(), || s.execute("document.exportForScreens", &p)).unwrap_err().to_string();

    let e = run(json!({"exportPreset": "Kept"}));
    assert!(e.contains("outside the write root") && e.contains("kept-out") && !e.contains(&folder), "{e}");
    let e = run(json!({"exportPreset": "Kept", "folder": folder}));
    assert!(e.contains(&folder), "{e}");
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 0, "nothing written");
    // A preset folder that holds the write root: the root stays whole in the error.
    let parent = tmp.0.to_string_lossy().replace('\\', "/");
    let settings = json!({"formats": [{"format": "png"}], "folder": parent});
    s.execute("document.exportPresets.save", &json!({"name": "Parent", "settings": settings})).unwrap();
    let e = confine(confined.as_ref(), || s.execute("document.exportForScreens", &json!({"exportPreset": "Parent"}))).unwrap_err().to_string();
    let root = crate::cmd::findfiles::plain(inside.canonicalize().unwrap()).display().to_string();
    let name = tmp.0.file_name().unwrap().to_string_lossy().into_owned();
    assert!(e.contains(&format!("root {root}: {name}")), "{e}");
}

/// A prepared export into the folder an export preset keeps, prepared for a client whose read roots
/// don't hold that folder and written later outside that client's scope (as on the background
/// thread): its reply leaves out the ZIP's path and names the files relative to the folder, and a
/// refused write names the folder by its name. A folder inside the read roots, and one the client
/// gives, stay whole.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_prepared_export_into_a_presets_folder_outside_the_read_root_leaves_it_out() {
    use crate::file_access::{AutomationRoots, confine};

    let mut s = session(1);
    let tmp = Folder::new("prepared-roots");
    let (inside, out) = (tmp.0.join("in"), tmp.0.join("kept-out"));
    for f in [&inside, &out] {
        std::fs::create_dir_all(f).unwrap();
    }
    let folder = out.to_string_lossy().replace('\\', "/");
    let settings = json!({"formats": [{"format": "png", "folder": "1x"}], "subfolders": true, "folder": folder});
    s.execute("document.exportPresets.save", &json!({"name": "Kept", "settings": settings})).unwrap();
    let write_only = AutomationRoots::new(&[inside.as_path()], &[out.as_path()]).unwrap();
    let both = AutomationRoots::new(&[inside.as_path(), out.as_path()], &[out.as_path()]).unwrap();
    let prepare = |s: &mut Session, roots: &Option<std::sync::Arc<AutomationRoots>>, p: Value| {
        confine(roots.as_ref(), || s.prepare_screen_export("document.exportForScreens", &p)).unwrap()
    };

    let (r, files) = write_prepared(prepare(&mut s, &write_only, json!({"exportPreset": "Kept"})));
    assert_eq!(r["files"], json!(["1x/Artboard-1.png"]), "{r}");
    assert!(files.contains_key(&format!("{folder}/1x/Artboard-1.png")), "the files are written into the folder");
    let (r, _) = write_prepared(prepare(&mut s, &write_only, json!({"exportPreset": "Kept", "zip": true})));
    assert_eq!((r.get("path"), &r["files"]), (None, &json!(["1x/Artboard-1.png"])), "{r}");
    assert!(!r.to_string().contains(&folder), "{r}");
    // A refused write names the folder by its name.
    let refused = prepare(&mut s, &write_only, json!({"exportPreset": "Kept"}));
    let e = refused.write(&mut |path, _| Err(crate::EngineError::Other(format!("{path}: access denied")))).unwrap_err().to_string();
    assert!(e.contains("kept-out/1x/Artboard-1.png: access denied") && !e.contains(&folder), "{e}");
    // Inside the read roots, or given by the client: whole.
    let (r, _) = write_prepared(prepare(&mut s, &both, json!({"exportPreset": "Kept"})));
    assert_eq!(r["files"], json!([format!("{folder}/1x/Artboard-1.png")]), "{r}");
    let (r, _) = write_prepared(prepare(&mut s, &write_only, json!({"exportPreset": "Kept", "folder": folder, "zip": true})));
    assert!(r["path"].as_str().is_some_and(|p| p.starts_with(&format!("{folder}/")) && p.ends_with(".zip")), "{r}");
    let given = prepare(&mut s, &write_only, json!({"exportPreset": "Kept", "folder": folder}));
    let e = given.write(&mut |path, _| Err(crate::EngineError::Other(format!("{path}: access denied")))).unwrap_err().to_string();
    assert!(e.contains(&folder), "{e}");
}

/// [`Session::screen_export_folder`]: the client's folder, else the one the export preset keeps,
/// with its own name when the request's read roots don't hold it; none without a folder, for an
/// unknown preset or for `assets.export`, which takes no preset.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_export_folder_is_the_clients_else_the_presets() {
    use crate::file_access::{AutomationRoots, confine};

    let mut s = session(1);
    let tmp = Folder::new("export-folder");
    let (inside, out) = (tmp.0.join("in"), tmp.0.join("kept-out"));
    for f in [&inside, &out] {
        std::fs::create_dir_all(f).unwrap();
    }
    let folder = out.to_string_lossy().replace('\\', "/");
    let settings = json!({"formats": [{"format": "png"}], "folder": folder});
    s.execute("document.exportPresets.save", &json!({"name": "Kept", "settings": settings})).unwrap();
    let confined = AutomationRoots::new(&[inside.as_path()], &[inside.as_path()]).unwrap();
    let ask = |id: &str, p: Value| confine(confined.as_ref(), || s.screen_export_folder(id, &p));

    let screens = "document.exportForScreens";
    assert_eq!(ask(screens, json!({"exportPreset": "Kept"})), Some((folder.clone(), Some("kept-out".to_string()))));
    assert_eq!(ask(screens, json!({"exportPreset": "Kept", "folder": "/x/y"})), Some(("/x/y".to_string(), None)));
    assert_eq!(ask(screens, json!({"exportPreset": "Kept", "folder": ""})), None);
    assert_eq!(ask(screens, json!({"exportPreset": "Nope"})), None);
    assert_eq!(ask(screens, json!({})), None);
    assert_eq!(ask("assets.export", json!({"exportPreset": "Kept"})), None);
    assert_eq!(s.screen_export_folder(screens, &json!({"exportPreset": "Kept"})), Some((folder, None)), "unconfined: whole");
}

/// The export settings the document keeps and the saved presets, read by a client whose read roots
/// don't hold their folder: `document.exportSettings`, `document.exportPresets.list` and
/// `document.exportPresets.export` (as data and as a file) leave out that folder and keep the rest.
/// Inside the read roots the folder stays.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn kept_settings_leave_out_a_folder_outside_the_read_root() {
    use crate::file_access::{AutomationRoots, confine};

    let mut s = session(1);
    let tmp = Folder::new("settings-roots");
    let (inside, out) = (tmp.0.join("in"), tmp.0.join("out"));
    for f in [&inside, &out] {
        std::fs::create_dir_all(f).unwrap();
    }
    let folder = out.to_string_lossy().replace('\\', "/");
    let settings = json!({"formats": [{"format": "svg"}], "folder": folder});
    s.execute("document.exportPresets.save", &json!({"name": "Kept", "settings": settings})).unwrap();
    export(&mut s, json!({"exportPreset": "Kept"}));
    let confined = AutomationRoots::new(&[inside.as_path()], &[inside.as_path()]).unwrap();
    let both = AutomationRoots::new(&[inside.as_path(), out.as_path()], &[inside.as_path()]).unwrap();
    let ask = |s: &mut Session, roots: &Option<std::sync::Arc<AutomationRoots>>, cmd: &str, p: Value| {
        confine(roots.as_ref(), || s.execute(cmd, &p).unwrap())
    };
    let saved = |list: &Value| list["presets"].as_array().unwrap().iter().find(|p| p["name"] == "Kept").unwrap()["settings"].clone();

    let r = ask(&mut s, &confined, "document.exportSettings", json!({}));
    assert_eq!((r["settings"].get("folder"), &r["settings"]["formats"]), (None, &json!([{"format": "svg"}])), "{r}");
    let r = ask(&mut s, &confined, "document.exportPresets.list", json!({}));
    assert_eq!(saved(&r), json!({"formats": [{"format": "svg"}]}), "{r}");
    let r = ask(&mut s, &confined, "document.exportPresets.export", json!({"names": ["Kept"]}));
    let data = r["data"].as_str().unwrap();
    assert!(!data.contains(&folder) && data.contains("svg"), "{data}");
    let file = inside.join("kept.vcexportpresets");
    let path = file.to_string_lossy().replace('\\', "/");
    ask(&mut s, &confined, "document.exportPresets.export", json!({"names": ["Kept"], "path": path}));
    assert!(!std::fs::read_to_string(&file).unwrap().contains(&folder));

    // Inside the read roots: whole.
    assert_eq!(ask(&mut s, &both, "document.exportSettings", json!({}))["settings"]["folder"], json!(folder));
    assert_eq!(saved(&ask(&mut s, &both, "document.exportPresets.list", json!({})))["folder"], json!(folder));
    assert!(ask(&mut s, &both, "document.exportPresets.export", json!({"names": ["Kept"]}))["data"].as_str().unwrap().contains(&folder));
}

#[test]
fn format_settings_apply_to_their_rows_and_rows_win() {
    let mut s = session(1);
    let px = |png: &[u8]| {
        craft_image_codecs::decode(png)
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
            .to_rgba8()
            .get_pixel(1, 1)
            .0
    };
    let r = export(
        &mut s,
        json!({"settings": {"png": {"background": "black", "scale": 9, "artboard": 7}, "jpg": {"quality": 5}}, "formats": [{"format": "png"}, {"format": "png", "suffix": "-w", "background": "white"}, {"format": "jpg"}, {"format": "jpg", "quality": 100, "suffix": "-100"}]}),
    );
    let f = files(&r);
    assert_eq!(px(&f[0].1), [0, 0, 0, 255], "the PNG settings' background");
    assert_eq!(size(&f[0].1), (40, 30), "settings don't pick sizes or artboards");
    assert_eq!(px(&f[1].1), [255, 255, 255, 255], "the row's own wins");
    assert!(f[2].1.len() < f[3].1.len(), "quality 5 is smaller than quality 100");
}

/// The format ids `text` lists as `a|b|c` after `start`, up to `end`, sorted.
fn listed(text: &str, start: &str, end: char) -> Vec<String> {
    let (_, rest) = text.split_once(start).unwrap_or_else(|| panic!("no `{start}` in {text}"));
    let mut ids: Vec<String> = rest.split(end).next().unwrap_or_default().split('|').map(|f| f.trim().to_string()).collect();
    ids.sort();
    ids
}

/// The params text (a row's `format` and the keys of `settings`) and the refusal of a format a row
/// can't have list exactly the formats a row writes.
#[test]
fn the_params_and_the_refusal_list_every_format_a_row_writes() {
    vectorcraft_cad::dwg::allow_in_process();
    let mut s = session(1);
    let (mut written, mut refusals) = (vec![], vec![]);
    for f in FORMATS.iter().filter(|f| f.write) {
        match s.execute("document.exportForScreens", &json!({"formats": [{"format": f.id}]})) {
            Ok(r) => {
                assert_eq!(files(&r).len(), 1, "{}", f.id);
                written.push(f.id.to_string());
            }
            Err(crate::EngineError::BadParams { msg, .. }) => refusals.push(msg),
            Err(e) => panic!("{}: {e}", f.id),
        }
    }
    written.sort();
    let params = crate::cmd::find_command("document.exportForScreens").unwrap().params;
    // The text is the same in builds that can't write DWG.
    let named = |before: &str, end: char| {
        let mut ids = listed(params, before, end);
        ids.retain(|id| vectorcraft_cad::dwg::DECODES || id != "dwg");
        ids
    };
    assert_eq!(named("[{format: ", ','), written, "a row's format");
    assert_eq!(named("settings?: {", ':'), written, "the keys of settings");
    assert!(!refusals.is_empty());
    for msg in refusals {
        let list = msg.strip_prefix("Export for Screens writes ").unwrap_or_else(|| panic!("{msg}"));
        let mut ids: Vec<String> = list.replace(" or ", ", ").split(", ").map(str::to_string).collect();
        ids.sort();
        assert_eq!(ids, written, "{msg}");
    }
}

/// `deflate` asks `stop` before each chunk of a file and drops the archive when it answers true.
#[test]
fn zip_deflating_stops_between_chunks() {
    let big = vec![7u8; 3 * super::zip::DEFLATE_CHUNK];
    let files = [("a.bin", big.clone()), ("b.bin", big)];
    let asked = std::cell::Cell::new(0);
    let all = super::zip::deflate(&files, super::zip::FIXED_TIME, || {
        asked.set(asked.get() + 1);
        false
    });
    assert!(all.is_ok());
    assert_eq!(asked.get(), 6, "once per chunk of each file");
    asked.set(0);
    let r = super::zip::deflate(&files, super::zip::FIXED_TIME, || {
        asked.set(asked.get() + 1);
        asked.get() == 2
    });
    assert!(r.is_err(), "stopped");
    assert_eq!(asked.get(), 2, "nothing more is deflated after the stop");
}

/// A cancel that comes after the last file was encoded (here: during the last step, a row that
/// repeats the one before it and writes nothing) returns no files and no archive, as it writes no
/// archive into a folder.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_cancel_after_the_last_file_returns_nothing() {
    let mut s = session(1);
    let dir = std::env::temp_dir().join(format!("vc-screens-cancel-last-{}", std::process::id()));
    let folder = dir.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
    let rows = json!([{"format": "svg"}, {"format": "svg"}]);
    for p in [json!({ "formats": rows }), json!({ "formats": rows, "zip": true }), json!({ "formats": rows, "zip": true, "folder": folder })] {
        let prepared = s.prepare_screen_export("document.exportForScreens", &p).unwrap();
        let token = vectorcraft_doc::cancel::CancelToken::new();
        let on_last = token.clone();
        let sink: vectorcraft_doc::cancel::ProgressSink = std::rc::Rc::new(move |done, total, _| {
            if done + 1 == total {
                on_last.cancel();
            }
        });
        let mut written = vec![];
        let r = vectorcraft_doc::cancel::scope(&token, Some(sink), || {
            prepared.write(&mut |path: &str, _: &[u8]| {
                written.push(path.to_string());
                Ok(())
            })
        });
        assert!(matches!(r, Err(crate::EngineError::Cancelled)), "{p}: {r:?}");
        assert_eq!(written, Vec::<String>::new(), "{p}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// A folder export without a ZIP writes each file as it goes: a cancel during the last step, a
/// row that repeats the one before it and writes nothing, comes after every file was written, so
/// the export returns the written files instead of the cancelled error.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_cancel_after_the_last_file_keeps_a_finished_folder_export() {
    let mut s = session(1);
    let dir = std::env::temp_dir().join(format!("vc-screens-cancel-folder-{}", std::process::id()));
    let folder = dir.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
    let p = json!({ "formats": [{"format": "svg"}, {"format": "svg"}], "folder": folder });
    let prepared = s.prepare_screen_export("document.exportForScreens", &p).unwrap();
    let token = vectorcraft_doc::cancel::CancelToken::new();
    let on_last = token.clone();
    let sink: vectorcraft_doc::cancel::ProgressSink = std::rc::Rc::new(move |done, total, _| {
        if done + 1 == total {
            on_last.cancel();
        }
    });
    let mut written = vec![];
    let r = vectorcraft_doc::cancel::scope(&token, Some(sink), || {
        prepared.write(&mut |path: &str, _: &[u8]| {
            written.push(path.to_string());
            Ok(())
        })
    });
    let r = r.unwrap();
    assert_eq!(written.len(), 1, "{written:?}");
    assert_eq!(r["files"], json!(written));
    let _ = std::fs::remove_dir_all(dir);
}

/// A format row and the settings of a format refuse a value of the wrong type in an export, a saved
/// export preset and the document's settings. Null counts as left out.
#[test]
fn a_row_or_format_setting_of_the_wrong_type_is_refused() {
    let mut s = session(1);
    let preset_count = |s: &mut Session| s.execute("document.exportPresets.list", &json!({})).unwrap()["presets"].as_array().unwrap().len();
    let presets = preset_count(&mut s);
    for (p, want) in [
        (json!({"formats": [{"format": 5}]}), "`format`"),
        (json!({"formats": [{"format": "png", "suffix": 2}]}), "`suffix`"),
        (json!({"formats": [{"format": "png", "folder": ["a"]}]}), "`folder`"),
        (json!({"settings": "transparent"}), "`settings`"),
        (json!({"settings": {"png": "transparent"}}), "`settings.png`"),
        (json!({"formats": [{"format": "dxf", "suffix": 2}]}), "`suffix`"),
        (json!({"formats": [{"format": "emf", "folder": 3}]}), "`folder`"),
        (json!({"formats": [{"format": "hpgl"}], "settings": {"hpgl": 1}}), "`settings.hpgl`"),
        (json!({"formats": [{"format": "dxf", "selectedOnly": "yes"}]}), "`selectedOnly`"),
        (json!({"formats": [{"format": "cmx", "useArtboards": 1}]}), "useArtboards"),
        (json!({"formats": [{"format": "eps", "flattener": 5}]}), "`flattener`"),
        // The settings of a format are checked without a row of it too.
        (json!({"formats": [{"format": "png"}], "settings": {"pdf": {"flattener": "high"}}}), "`flattener`"),
    ] {
        for (command, p) in [
            ("document.exportForScreens", p.clone()),
            ("document.exportPresets.save", json!({"name": "Wrong", "settings": p})),
            ("assets.settings.set", p.clone()),
        ] {
            let error = s.execute(command, &p).unwrap_err().to_string();
            assert!(error.contains(want), "{command} {p}: {error}");
        }
    }
    assert_eq!(preset_count(&mut s), presets, "no preset is saved");
    assert!(s.doc().unwrap().doc.export_settings.is_empty(), "the document keeps no settings");
    let nulls = json!({"formats": [{"format": null, "suffix": null, "folder": null}], "settings": {"png": null}});
    assert_eq!(names(&export(&mut s, nulls)), ["Artboard-1.png"]);
    assert_eq!(names(&export(&mut s, json!({"settings": null}))), ["Artboard-1.png"]);
}

/// Settings that an older version kept with a value of the wrong type, in a saved export preset or in
/// the document, still export, with that value left out.
#[test]
fn kept_settings_of_the_wrong_type_still_export() {
    let mut s = session(1);
    let old = json!({"formats": [{"format": "png", "suffix": 2, "folder": 3}], "settings": {"png": "transparent", "jpg": {"quality": 80}}});
    let old = old.as_object().unwrap().clone();
    s.prefs.screen_export_presets.push(crate::cmd::fileio::ScreenExportPreset { name: "Old".into(), settings: old.clone() });
    assert_eq!(names(&export(&mut s, json!({"exportPreset": "Old"}))), ["Artboard-1.png"]);
    let error = s.execute("document.exportForScreens", &json!({"exportPreset": "Old", "settings": {"png": 1}})).unwrap_err().to_string();
    assert!(error.contains("`settings.png`"), "{error}");
    let read = json!({"formats": [{"format": "png"}], "settings": {"jpg": {"quality": 80}}});
    let error = s.execute("document.exportPresets.export", &json!({"path": 5})).unwrap_err().to_string();
    assert!(error.contains("`path` must be a string"), "{error}");
    let exported = s.execute("document.exportPresets.export", &json!({"path": null})).unwrap();
    let file: Value = serde_json::from_str(exported["data"].as_str().unwrap()).unwrap();
    assert_eq!(file["presets"][0]["settings"], read);
    let legacy_file = json!({"format": "vcexportpresets", "presets": [{"name": "Imported", "settings": old}]}).to_string();
    let imported = s.execute("document.exportPresets.import", &json!({"data": legacy_file})).unwrap();
    assert_eq!(imported["imported"], json!(["Imported"]));
    assert_eq!(&s.prefs.screen_export_presets[1].settings, read.as_object().unwrap());
    assert_eq!(names(&export(&mut s, json!({"exportPreset": "Imported"}))), ["Artboard-1.png"]);
    let st = s.doc_mut().unwrap();
    std::sync::Arc::make_mut(&mut st.doc).export_settings = old;
    assert_eq!(s.execute("document.exportSettings", &json!({})).unwrap()["settings"], read);
    s.execute("assets.settings.set", &json!({"prefix": "p-"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.export_settings["settings"], read["settings"]);
}

/// Options of a row and of a format's settings that are kept with a value of the wrong type are left out: EPS
/// transparency flattening and the choices of a drawing.
#[test]
fn kept_row_options_of_the_wrong_type_still_export() {
    for (format, wrong, file) in
        [("eps", json!({"flattener": 5}), "Artboard-1.eps"), ("dxf", json!({"useArtboards": "all", "selectedOnly": 1}), "Artboard-1.dxf")]
    {
        let mut row = wrong.clone();
        row["format"] = json!(format);
        let old = json!({"formats": [row], "settings": {format: wrong}});
        let mut s = session(1);
        s.prefs.screen_export_presets.push(crate::cmd::fileio::ScreenExportPreset { name: "Old".into(), settings: old.as_object().unwrap().clone() });
        assert_eq!(names(&export(&mut s, json!({"exportPreset": "Old"}))), [file]);
        let st = s.doc_mut().unwrap();
        std::sync::Arc::make_mut(&mut st.doc).export_settings = old.as_object().unwrap().clone();
        let read = json!({"formats": [{"format": format}], "settings": {format: {}}});
        assert_eq!(s.execute("document.exportSettings", &json!({})).unwrap()["settings"], read, "{format}");
    }
}

/// The import of an export presets file leaves out a `flattener` that older versions did not read, and refuses the
/// options of a drawing that they refused too, without adding any preset of the file.
#[test]
fn an_import_refuses_drawing_options_of_the_wrong_type() {
    let mut s = session(1);
    let file = |rows: Value| {
        let presets = json!([{"name": "Good", "settings": {}}, {"name": "Other", "settings": {"formats": rows}}]);
        json!({"data": json!({"format": "vcexportpresets", "presets": presets}).to_string()})
    };
    for (row, key) in
        [(json!({"format": "dxf", "selectedOnly": "yes"}), "`selectedOnly`"), (json!({"format": "cmx", "useArtboards": 1}), "useArtboards")]
    {
        let error = s.execute("document.exportPresets.import", &file(json!([row]))).unwrap_err().to_string();
        assert!(error.contains("`Other`") && error.contains(key), "{error}");
        assert_eq!(s.prefs.screen_export_presets.len(), 0, "{row}");
    }
    s.execute("document.exportPresets.import", &file(json!([{"format": "eps", "flattener": 5}]))).unwrap();
    assert_eq!(s.prefs.screen_export_presets[1].settings, *json!({"formats": [{"format": "eps"}]}).as_object().unwrap());
}

/// A saved step plays without the row values that are refused now, as it did when it was recorded.
#[test]
fn a_saved_export_step_plays_without_values_of_the_wrong_type() {
    let mut s = session(1);
    for (step, file) in [
        (json!({"formats": [{"format": "png", "suffix": 2, "folder": 3}], "settings": {"png": "transparent"}}), "Artboard-1.png"),
        (json!({"formats": [{"format": 5}], "settings": "transparent"}), "Artboard-1.png"),
        (json!({"formats": [{"format": "eps", "flattener": 5}]}), "Artboard-1.eps"),
    ] {
        let live = s.execute("document.exportForScreens", &step);
        assert!(matches!(live, Err(EngineError::BadParams { .. })), "{step}");
        assert_eq!(names(&s.replay("document.exportForScreens", &step).unwrap()), [file], "{step}");
    }
    // PNG does not read `flattener`, but it still makes the second row a file of its own.
    let step = json!({"formats": [{"format": "png"}, {"format": "png", "flattener": 5}]});
    let live = names(&export(&mut s, step.clone()));
    assert_eq!(live.len(), 2, "{live:?}");
    assert_eq!(names(&s.replay("document.exportForScreens", &step).unwrap()), live);
}

/// An EPS or PDF row of a saved step whose `flattener` has the wrong type is a file of its own, as when the
/// step was recorded. Rows with the same value, from the row or from the format's settings, are one file.
#[test]
fn a_flattener_of_the_wrong_type_in_a_saved_step_still_tells_two_rows_apart() {
    let mut s = session(1);
    for format in ["eps", "pdf"] {
        let plain = json!({"format": format});
        let wrong = json!({"format": format, "flattener": 5});
        let settings = json!({format: {"flattener": 5}});
        let object = json!({format: {"flattener": {"balance": 0}}});
        for (step, files) in [
            (json!({"formats": [plain, wrong]}), 2),
            (json!({"formats": [wrong, {"format": format, "flattener": "high"}]}), 2),
            (json!({"formats": [plain, wrong], "settings": object}), 2),
            (json!({"formats": [wrong, wrong]}), 1),
            (json!({"formats": [plain, wrong], "settings": settings}), 1),
        ] {
            assert!(matches!(s.execute("document.exportForScreens", &step), Err(EngineError::BadParams { .. })), "{step}");
            let expected = [format!("Artboard-1.{format}"), format!("Artboard-1-2.{format}")];
            assert_eq!(names(&s.replay("document.exportForScreens", &step).unwrap()), expected[..files], "{step}");
        }
        let live = export(&mut s, json!({"formats": [plain, plain]}));
        assert_eq!(names(&live), [format!("Artboard-1.{format}")]);
    }
}

/// A null among the format settings of a saved export preset leaves the document's own settings of that
/// format as they are.
#[test]
fn a_presets_null_format_settings_keep_the_documents_own() {
    let mut s = session(1);
    s.execute("document.exportPresets.save", &json!({"name": "Null", "settings": {"formats": [{"format": "png"}], "settings": {"png": null}}}))
        .unwrap();
    s.execute("assets.settings.set", &json!({"settings": {"png": {"background": "black"}}})).unwrap();
    s.execute("assets.settings.set", &json!({"exportPreset": "Null"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.export_settings["settings"], json!({"png": {"background": "black"}}));
}

#[test]
fn the_document_remembers_its_export_settings() {
    let mut s = session(2);
    assert_eq!(s.execute("document.exportSettings", &json!({})).unwrap()["settings"], json!({}));
    s.doc_mut().unwrap().mark_saved();
    let p = json!({"range": "2", "subfolders": true, "prefix": "p-", "zip": true, "openLocation": true, "formats": [{"format": "jpg", "quality": 80, "scale": "2x"}]});
    export(&mut s, p);
    let settings = s.execute("document.exportSettings", &json!({})).unwrap()["settings"].clone();
    assert_eq!(
        settings,
        json!({"range": "2", "subfolders": true, "prefix": "p-", "openLocation": true, "formats": [{"format": "jpg", "quality": 80, "scale": "2x"}]})
    );
    assert!(s.doc().unwrap().is_dirty(), "settings are document data");
    s.doc_mut().unwrap().mark_saved();
    export(
        &mut s,
        json!({"range": "2", "subfolders": true, "prefix": "p-", "openLocation": true, "formats": [{"format": "jpg", "quality": 80, "scale": "2x"}]}),
    );
    assert!(!s.doc().unwrap().is_dirty(), "the same settings change nothing");
    let undo_depth = s.doc().unwrap().history.undo.len();
    export(&mut s, json!({"range": "1"}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo_depth, "not an undo step");
    // A failed export keeps the last settings.
    assert!(s.execute("document.exportForScreens", &json!({"range": "9"})).is_err());
    assert_eq!(s.execute("document.exportSettings", &json!({})).unwrap()["settings"], json!({"range": "1"}));
    // Saved with the document (native round trip); older files have none.
    let doc = vectorcraft_format::load(&vectorcraft_format::save(&s.doc().unwrap().doc, false)).unwrap();
    assert_eq!(doc.export_settings, s.doc().unwrap().doc.export_settings);
    let plain = String::from_utf8(vectorcraft_format::save(&vectorcraft_doc::Document::new(5.0, 5.0), false)).unwrap();
    assert!(!plain.contains("export_settings") && !plain.contains("exportSettings"), "not written when empty");
    assert!(vectorcraft_format::load(plain.as_bytes()).unwrap().export_settings.is_empty());
}

/// Export PDFs As › Single file: with several artboards, a PDF row writes them as the pages of one
/// file named after the document (raster rows still write a file per artboard); with one artboard
/// the PDF is that artboard's, as Multiple files writes it.
#[test]
fn single_file_pdfs_hold_every_chosen_artboard() {
    let mut s = session(3);
    let title = s.doc().unwrap().doc.title.clone();
    let rows = json!([{"format": "png", "scale": "1x"}, {"format": "pdf"}]);
    let r = export(&mut s, json!({"range": "1-2", "pdfs": "single", "formats": rows}));
    let got = files(&r);
    let pdf: Vec<&(String, Vec<u8>)> = got.iter().filter(|(n, _)| n.ends_with(".pdf")).collect();
    assert_eq!(pdf.len(), 1, "{:?}", names(&r));
    assert_eq!(pdf[0].0, format!("{title}.pdf"));
    assert_eq!(vectorcraft_pdf::import(&pdf[0].1).unwrap().artboards.len(), 2, "one page per artboard");
    assert_eq!(got.iter().filter(|(n, _)| n.ends_with(".png")).count(), 2);
    let r = export(&mut s, json!({"range": "2", "pdfs": "single", "formats": [{"format": "pdf"}]}));
    assert_eq!(names(&r), ["Artboard-2.pdf"]);
    let r = export(&mut s, json!({"range": "1-2", "pdfs": "multiple", "formats": [{"format": "pdf"}]}));
    assert_eq!(names(&r), ["Artboard-1.pdf", "Artboard-2.pdf"]);
    assert!(s.execute("document.exportForScreens", &json!({"pdfs": "both", "formats": [{"format": "pdf"}]})).is_err());
}

/// Export PDFs As › Single file holds artboards: with assets, layers or a file per selected object,
/// whose files each hold one item's art, it is refused (the Example line too) instead of writing
/// the first item alone under the document's name; Multiple files writes a PDF of each item. The
/// selection as one file is one PDF either way.
#[test]
fn single_file_pdfs_are_refused_for_assets_layers_and_each_object() {
    let mut s = session(1);
    s.execute("layer.new", &json!({"name": "Second"})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 30, "y": 5, "width": 8, "height": 8})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let layers: Vec<u64> = doc.layers.iter().map(|l| l.id.0).collect();
    let art: Vec<u64> = doc.layers.iter().filter_map(|l| l.children()).flatten().map(|c| c.id.0).collect();
    assert_eq!((layers.len(), art.len()), (2, 2));
    let a = s.execute("assets.add", &json!({"ids": [art[0]], "name": "Square"})).unwrap()["assets"][0].as_u64().unwrap();
    let b = s.execute("assets.add", &json!({"ids": [art[1]], "name": "Dot"})).unwrap()["assets"][0].as_u64().unwrap();
    s.execute("select.all", &json!({})).unwrap();
    let pdf = json!([{"format": "pdf"}]);
    for source in [json!({"assets": [a, b]}), json!({"layers": layers}), json!({"selection": "each"})] {
        let mut p = source.clone();
        p["formats"] = pdf.clone();
        p["pdfs"] = json!("multiple");
        let r = export(&mut s, p.clone());
        assert_eq!(names(&r).len(), 2, "a PDF each: {:?} ({source})", names(&r));
        for (name, bytes) in files(&r) {
            assert_eq!(vectorcraft_pdf::import(&bytes).unwrap().artboards.len(), 1, "{name}");
        }
        p["pdfs"] = json!("single");
        let e = s.execute("document.exportForScreens", &p).unwrap_err().to_string();
        assert!(e.contains("pdfs `single`"), "{e} ({source})");
        assert!(super::screens::first_file(&s, &p).is_err(), "{source}");
    }
    let r = export(&mut s, json!({"selection": "one", "pdfs": "single", "formats": pdf}));
    assert_eq!(names(&r), ["Selection.pdf"]);
}

/// The warnings of reply `r` that name an option the file doesn't read.
fn unused(r: &Value) -> Vec<String> {
    r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).filter(|w| w.contains("was not used")).map(str::to_string).collect()
}

/// An option of a format row, or of a format's settings, that only another format reads is
/// accepted, and the reply's warnings name it as the request does, in the words of a save's note.
#[test]
fn a_row_option_only_another_format_reads_gets_a_note() {
    let mut s = session(1);
    let p = json!({
        "formats": [{"format": "png", "quality": 80}, {"format": "jpg", "quality": 80}, {"format": "ai", "aiVersion": "7", "compress": true}],
        "settings": {"png": {"quality": 50, "interlaced": true}, "svg": {"interlaced": true}},
    });
    let r = export(&mut s, p);
    assert_eq!(
        unused(&r),
        [
            "`formats[0].quality` was not used: PNG files don't read it",
            "`formats[2].compress` was not used: legacy .ai (version 7) files don't read it",
            "`settings.png.quality` was not used: PNG files don't read it",
            "`settings.svg.interlaced` was not used: SVG files don't read it"
        ],
        "{r}"
    );
    // A row's own keys, the keys every row takes and the artboard choices get none.
    let p = json!({"formats": [
        {"format": "png", "scale": "2x", "suffix": "@2x", "folder": "x", "includeArtboardFill": false, "artboard": 0, "useArtboards": true},
        {"format": "pdf", "marks": {"trim": true}, "preset": "High Quality Print"},
        {"format": "vectorcraft", "compress": true, "range": "1"},
    ]});
    let r = export(&mut s, p);
    assert!(unused(&r).is_empty(), "{r}");
    // A format's settings are read as each row of that format writes them: a row can name another
    // `.ai` version than the settings do.
    let r = export(&mut s, json!({"formats": [{"format": "ai", "aiVersion": "7"}], "settings": {"ai": {"marks": {"trim": true}}}}));
    assert_eq!(unused(&r), ["`settings.ai.marks` was not used: legacy .ai (version 7) files don't read it"], "{r}");
    let r = export(&mut s, json!({"formats": [{"format": "ai", "aiVersion": "pdf"}], "settings": {"ai": {"aiVersion": "7", "compress": true}}}));
    assert!(unused(&r).is_empty(), "{r}");
    // A setting another row of the format reads gets none; one no row reads names the first row's
    // file.
    let rows = json!([{"format": "ai", "aiVersion": "7"}, {"format": "ai"}]);
    let r = export(&mut s, json!({"formats": rows, "settings": {"ai": {"editingData": false}}}));
    assert!(unused(&r).is_empty(), "{r}");
    let r = export(&mut s, json!({"formats": rows, "settings": {"ai": {"quality": 80}}}));
    assert_eq!(unused(&r), ["`settings.ai.quality` was not used: legacy .ai (version 7) files don't read it"], "{r}");
    // A row that gives the key itself doesn't use the setting.
    let rows = json!([{"format": "ai", "aiVersion": "7"}, {"format": "ai", "editingData": true}]);
    let r = export(&mut s, json!({"formats": rows, "settings": {"ai": {"editingData": false}}}));
    assert_eq!(unused(&r), ["`settings.ai.editingData` was not used: legacy .ai (version 7) files don't read it"], "{r}");
    let rows = json!([{"format": "ai", "aiVersion": "7"}, {"format": "ai", "editingData": null}]);
    let r = export(&mut s, json!({"formats": rows, "settings": {"ai": {"editingData": false}}}));
    assert_eq!(unused(&r), ["`settings.ai.editingData` was not used: legacy .ai (version 7) files don't read it"], "{r}");
    // An export writes one file per row and item: a native row doesn't read `separateArtboards`.
    let r = export(&mut s, json!({"formats": [{"format": "vectorcraft", "separateArtboards": true}]}));
    assert_eq!(unused(&r), ["`formats[0].separateArtboards` was not used: VectorCraft files don't read it"], "{r}");
}

/// A resolution or size in a format's settings changes no file, and the reply says so. The same
/// resolution in a row sets the file's size and is stored in it.
#[test]
fn a_resolution_is_used_in_a_row_and_noted_in_a_formats_settings() {
    let mut s = session(1);
    let plain = files(&export(&mut s, json!({"formats": [{"format": "png"}]})));
    let r = export(&mut s, json!({"formats": [{"format": "png"}], "settings": {"png": {"ppi": 300, "scale": null}, "svg": {"width": 512}}}));
    assert_eq!(
        unused(&r),
        ["`settings.png.ppi` was not used: only a row of `formats` sets it", "`settings.svg.width` was not used: only a row of `formats` sets it"],
        "{r}"
    );
    assert_eq!(files(&r), plain);

    let r = export(&mut s, json!({"formats": [{"format": "png", "scale": "300ppi"}]}));
    assert!(unused(&r).is_empty(), "{r}");
    let png = &files(&r)[0].1;
    assert_eq!(size(png), (167, 125), "the 40 × 30 pt artboard at 300 ppi");
    let (x, y) = super::ppi::resolution(png).expect("the resolution is stored");
    assert!((x - 300.0).abs() < 0.1 && (y - 300.0).abs() < 0.1, "{x} × {y}");
}

/// The displayed scale and the pixel dimensions can agree while raster resolution metadata differs.
#[test]
fn distinct_exact_ppi_rows_keep_metadata_even_with_equal_pixel_dimensions() {
    let mut s = session(1);
    let p = json!({"formats": [
        {"format": "png", "ppi": 74.0},
        {"format": "png", "scale": "74.02ppi"},
        {"format": "png", "scale": "74ppi"}
    ]});
    let expected = ["Artboard-1@1.028x.png", "Artboard-1@1.028x-2.png"];
    assert_eq!(super::screen_file_names(&s, &p).unwrap(), expected);
    let r = export(&mut s, p);
    assert_eq!(names(&r), expected);
    let f = files(&r);
    for (_, png) in &f {
        assert_eq!(size(png), (41, 31));
    }
    let ppm = |png: &[u8]| {
        let (x, y) = super::ppi::resolution(png).expect("the resolution is stored");
        (vectorcraft_doc::ppi::pixels_per_metre(x), vectorcraft_doc::ppi::pixels_per_metre(y))
    };
    assert_eq!(ppm(&f[0].1), (2913, 2913));
    assert_eq!(ppm(&f[1].1), (2914, 2914));
}

/// Open Location set on its own keeps the last export's folder per format, and an asset export then writes into it. One
/// that turns Create Sub-folders off itself writes no folder.
#[test]
fn an_asset_export_keeps_a_saved_folder_per_format() {
    let mut s = session(1);
    s.execute("select.all", &json!({})).unwrap();
    s.execute("assets.add", &json!({"multiple": false})).unwrap();
    s.keep_screen_export(json!({"folders": "format", "subfolders": false, "formats": []}).as_object().cloned().unwrap());
    s.execute("assets.settings.set", &json!({"openLocation": false})).unwrap();
    let mut name = |params: Value| files(&s.execute("assets.export", &params).unwrap())[0].0.clone();
    let sorted = name(json!({"formats": [{"format": "svg"}]}));
    let flat = name(json!({"formats": [{"format": "svg"}], "subfolders": false}));
    assert_eq!(sorted, format!("svg/{flat}"));
    assert!(!flat.contains('/'), "{flat}");
}

/// The Asset Export panel's export notes the options of its request, not those of the settings
/// the document remembers.
#[test]
fn an_asset_export_notes_the_options_it_is_given() {
    let mut s = session(1);
    s.execute("select.all", &json!({})).unwrap();
    s.execute("assets.add", &json!({"multiple": false})).unwrap();
    s.execute("assets.settings.set", &json!({"formats": [{"format": "png", "quality": 80}]})).unwrap();
    let r = s.execute("assets.export", &json!({})).unwrap();
    assert!(unused(&r).is_empty(), "{r}");
    let r = s.execute("assets.export", &json!({"formats": [{"format": "svg", "quality": 80}]})).unwrap();
    assert_eq!(unused(&r), ["`formats[0].quality` was not used: SVG files don't read it"], "{r}");
    // Settings given are read as the remembered rows write them.
    s.execute("assets.settings.set", &json!({"formats": [{"format": "ai", "aiVersion": "7"}]})).unwrap();
    let r = s.execute("assets.export", &json!({"settings": {"ai": {"editingData": false}}})).unwrap();
    assert_eq!(unused(&r), ["`settings.ai.editingData` was not used: legacy .ai (version 7) files don't read it"], "{r}");
    s.execute("assets.settings.set", &json!({"formats": [{"format": "png", "quality": 80}]})).unwrap();
    // So does the export a client prepares.
    let p = json!({"formats": [{"format": "svg", "quality": 80}]});
    let r = s.prepare_screen_export("assets.export", &p).unwrap().write(&mut |_: &str, _: &[u8]| Ok(())).unwrap();
    assert_eq!(unused(&r), ["`formats[0].quality` was not used: SVG files don't read it"], "{r}");
}

/// A preset's options add no notes: Export for Screens notes the options of its request.
#[test]
fn an_export_preset_adds_no_notes() {
    let mut s = session(1);
    s.execute("document.exportPresets.save", &json!({"name": "Mixed", "settings": {"formats": [{"format": "png", "quality": 80}]}})).unwrap();
    let r = export(&mut s, json!({"exportPreset": "Mixed"}));
    assert!(unused(&r).is_empty(), "{r}");
}

/// Assets, layers and selected objects each write a native, `.ai` or EPS file of their own art:
/// every piece's file holds its own artboard, named after it, not the first piece's.
#[test]
fn each_piece_writes_its_own_native_document() {
    let mut s = session(1);
    s.execute("shape.ellipse", &json!({"x": 2, "y": 2, "width": 10, "height": 10})).unwrap();
    let ids: Vec<u64> = s.doc().unwrap().doc.layers[0].children().unwrap().iter().map(|n| n.id.0).collect();
    let mut assets = vec![];
    for (id, name) in ids.iter().zip(["Square", "Circle"]) {
        assets.push(s.execute("assets.add", &json!({"ids": [id], "name": name})).unwrap()["assets"][0].as_u64().unwrap());
    }
    let r = export(&mut s, json!({"assets": assets, "formats": [{"format": "vectorcraft"}, {"format": "eps"}]}));
    let written = files(&r);
    assert_eq!(written.len(), 4, "{r}");
    for (name, bytes) in written {
        let native = if name.ends_with(".eps") { vectorcraft_eps::native(&bytes).expect("native document") } else { bytes };
        let doc = vectorcraft_format::load(&native).unwrap();
        let board = doc.artboards[0].name.clone();
        assert!(name.contains(&board), "{name} holds the artboard {board}");
    }
}

/// With Include Bleed, a native, `.ai` or EPS file of an artboard holds the artboard grown by the
/// bleed, and no bleed of its own: opened again, a PDF with the document's bleed has the same page
/// as the export's own PDF row, not one grown by the bleed twice. A Full Document file keeps the
/// document's bleed around its art's bounds, which Include Bleed doesn't grow.
#[test]
fn include_bleed_native_files_hold_the_bleed_once() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    s.execute("document.setup", &json!({"bleed": 9})).unwrap();
    let r = export(&mut s, json!({"includeBleed": true, "artboard": 0, "formats": [{"format": "pdf"}]}));
    let [(_, pdf)] = &files(&r)[..] else { panic!("one PDF: {r}") };
    let [(media, bleed, ..)] = page_sizes(pdf)[..] else { panic!("one page") };
    let reopened = |name: &str, bytes: &[u8]| -> (Session, Vec<PageSizes>) {
        let mut t = Session::new();
        t.execute("document.open", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes)})).unwrap();
        let r = t.execute("document.exportPdf", &json!({"bleed": {"useDocument": true}, "preserveEditing": false})).unwrap();
        let pages = page_sizes(&b64(&r));
        (t, pages)
    };
    for format in ["vectorcraft", "ai", "eps"] {
        let r = export(&mut s, json!({"includeBleed": true, "artboard": 0, "formats": [{"format": format}]}));
        let [(name, bytes)] = &files(&r)[..] else { panic!("one {format} file: {r}") };
        let (t, pages) = reopened(name, bytes);
        let [(m, b, trim, _)] = pages[..] else { panic!("{format}: one page") };
        assert_eq!((m, b), (media, bleed), "{format}: the page of the PDF row");
        assert_eq!(trim, bleed, "{format}: the artboard holds the bleed");
        assert_eq!(t.doc().unwrap().doc.setup.bleed, [0.0; 4], "{format}: no second bleed");
    }
    // Full Document: the art's bounds, with the document's bleed around them.
    let r = export(&mut s, json!({"includeBleed": true, "fullDocument": true, "formats": [{"format": "vectorcraft"}]}));
    let [(name, bytes)] = &files(&r)[..] else { panic!("one file: {r}") };
    let (t, _) = reopened(name, bytes);
    assert_eq!(t.doc().unwrap().doc.setup.bleed, [9.0; 4]);
}

/// Preparing is not a successful export; completion belongs to its source tab and start order.
#[test]
fn prepared_exports_remember_only_successful_settings_in_start_order() {
    let mut s = session(1);
    let first_uid = s.active().unwrap().uid;
    let mut older = s.prepare_screen_export("document.exportForScreens", &json!({"prefix": "older-"})).unwrap();
    let old_settings = older.take_settings().unwrap();
    let mut newer = s.prepare_screen_export("document.exportForScreens", &json!({"prefix": "newer-"})).unwrap();
    let new_settings = newer.take_settings().unwrap();
    newer.write(&mut |_, _| Ok(())).unwrap();
    s.execute("file.new", &json!({})).unwrap();
    new_settings.remember(&mut s);
    assert!(s.active().unwrap().doc.export_settings.is_empty(), "the front tab keeps its settings");
    assert_eq!(s.document_mut(first_uid).unwrap().doc.export_settings["prefix"], "newer-");
    older.write(&mut |_, _| Ok(())).unwrap();
    old_settings.remember(&mut s);
    assert_eq!(s.document_mut(first_uid).unwrap().doc.export_settings["prefix"], "newer-", "late older completion cannot overwrite newer settings");
    let mut pending = s.prepare_screen_export("document.exportForScreens", &json!({"prefix": "pending-"})).unwrap();
    let pending_settings = pending.take_settings().unwrap();
    s.execute("assets.settings.set", &json!({"prefix": "chosen-"})).unwrap();
    pending_settings.remember(&mut s);
    assert_eq!(s.active().unwrap().doc.export_settings["prefix"], "chosen-", "a newer settings change wins too");
}

#[test]
fn prepared_exports_do_not_remember_after_revert_or_close() {
    for close in [false, true] {
        let mut s = session(1);
        let uid = s.active().unwrap().uid;
        let dir = vectorcraft_testkit::TempDir::new("prepared-settings-revert");
        s.execute("document.save", &json!({"path": dir.join("saved.vectorcraft").to_string_lossy()})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 2, "y": 3, "width": 4, "height": 5})).unwrap();
        let mut export = s.prepare_screen_export("document.exportForScreens", &json!({"prefix": "pending-"})).unwrap();
        let settings = export.take_settings().unwrap();
        if close {
            s.execute("file.close", &json!({})).unwrap();
        } else {
            s.execute("file.revert", &json!({})).unwrap();
        }
        settings.remember(&mut s);
        assert!(s.document_mut(uid).is_none_or(|st| st.doc.export_settings.is_empty()));
    }
}

/// A collision at preparation must not discard settings when the file disappears before writing.
#[test]
fn collision_bearing_prepared_exports_keep_settings_until_success() {
    for fail in [false, true] {
        let mut s = session(1);
        let dir = vectorcraft_testkit::TempDir::new("prepared-collision-settings");
        let path = dir.join("proof-Artboard-1.svg");
        std::fs::write(&path, b"old picture").unwrap();
        s.replace_check = Some(std::sync::Arc::new(|p| std::path::Path::new(p).exists()));
        let mut export = s
            .prepare_screen_export(
                "document.exportForScreens",
                &json!({
                    "folder": dir.to_string_lossy(), "formats": [{"format": "svg"}], "prefix": "proof-"
                }),
            )
            .unwrap();
        assert!(!export.replaced(s.replace_check.as_ref()).is_empty());
        let settings = export.take_settings().expect("settings survive the preparation collision");
        assert!(s.active().unwrap().doc.export_settings.is_empty());
        std::fs::remove_file(path).unwrap();
        assert!(export.replaced(s.replace_check.as_ref()).is_empty());
        let result = export.write(&mut |_, _| if fail { Err(EngineError::Other("disk full".into())) } else { Ok(()) });
        if result.is_ok() {
            settings.remember(&mut s);
        }
        assert_eq!(s.active().unwrap().doc.export_settings.is_empty(), fail);
        if !fail {
            assert_eq!(s.active().unwrap().doc.export_settings["prefix"], "proof-");
        }
    }
}

/// An unapproved destination appearing after preflight survives synchronous encoding.
#[test]
fn checked_synchronous_exports_preserve_files_created_after_preflight() {
    for mode in ["late", "approved", "unchecked", "failure"] {
        let dir = vectorcraft_testkit::TempDir::new("screens-sync-check");
        let target = dir.join("Artboard-1.svg");
        let mut s = session(1);
        if mode != "unchecked" {
            let late = target.clone();
            let first = std::sync::atomic::AtomicBool::new(true);
            s.replace_check = Some(std::sync::Arc::new(move |_| {
                if first.swap(false, std::sync::atomic::Ordering::SeqCst) {
                    if mode == "failure" {
                        std::fs::create_dir(&late).unwrap();
                    } else {
                        std::fs::write(&late, b"late artwork").unwrap();
                    }
                    return false;
                }
                mode == "late"
            }));
        } else {
            std::fs::write(&target, b"late artwork").unwrap();
        }
        let folder = dir.to_str().unwrap();
        let r = s.execute("document.exportForScreens", &json!({"folder": folder, "formats": [{"format": "svg"}]}));
        match mode {
            "late" => {
                assert_eq!(r.unwrap()["replaces"], json!([format!("{folder}/Artboard-1.svg")]));
                assert_eq!(std::fs::read(&target).unwrap(), b"late artwork");
                assert!(s.doc().unwrap().doc.export_settings.is_empty());
            }
            "failure" => {
                assert!(r.unwrap_err().to_string().contains("Artboard-1.svg"));
                assert!(target.is_dir());
            }
            _ => assert!(std::fs::read_to_string(&target).unwrap().contains("<svg")),
        }
    }
}
