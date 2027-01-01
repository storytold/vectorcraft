//! File → New (`file.new`, `file.newPresets*`): artboard layouts, orientation, bleed, colour mode,
//! raster effects resolution, background, presets, Recent and Saved.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::{Background, ColorMode, Unit};

use crate::*;

include!("../../../engine/src/tests/support/newdoc.rs");

fn new_doc(p: Value) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &p).unwrap();
    s
}

fn boards(s: &Session) -> Vec<Rect> {
    s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect()
}

fn presets(s: &mut Session, category: &str) -> Vec<Value> {
    let r = s.execute("file.newPresets", &json!({ "category": category })).unwrap();
    r["categories"][0]["presets"].as_array().unwrap().clone()
}

#[test]
fn four_artboards_in_two_columns_make_a_two_by_two_grid() {
    let s = new_doc(json!({"width": 100, "height": 50, "artboards": 4, "artboardLayout": {"columns": 2, "spacing": 10}}));
    let origins: Vec<(f64, f64)> = boards(&s).iter().map(|r| (r.x0, r.y0)).collect();
    assert_eq!(origins, [(0.0, 0.0), (110.0, 0.0), (0.0, 60.0), (110.0, 60.0)]);
    assert!(boards(&s).iter().all(|r| r.width() == 100.0 && r.height() == 50.0));
    let names: Vec<String> = s.doc().unwrap().doc.artboards.iter().map(|a| a.name.clone()).collect();
    assert_eq!(names, ["Artboard 1", "Artboard 2", "Artboard 3", "Artboard 4"]);
    // Grid by Column fills down first; Right-to-Left starts at the right.
    let s = new_doc(json!({"width": 100, "height": 50, "artboards": 4, "artboardLayout": {"layout": "gridByColumn", "columns": 2, "spacing": 10}}));
    assert_eq!(boards(&s).iter().map(|r| (r.x0, r.y0)).collect::<Vec<_>>(), [(0.0, 0.0), (0.0, 60.0), (110.0, 0.0), (110.0, 60.0)]);
    let s = new_doc(json!({"width": 100, "height": 50, "artboards": 3, "artboardLayout": {"layout": "row", "rightToLeft": true}}));
    assert_eq!(boards(&s).iter().map(|r| r.x0).collect::<Vec<_>>(), [240.0, 120.0, 0.0]);
    let s = new_doc(json!({"width": 100, "height": 50, "artboards": 3, "artboardLayout": "column"}));
    assert_eq!(boards(&s).iter().map(|r| r.y0).collect::<Vec<_>>(), [0.0, 70.0, 140.0]);
    // Without a layout: one row, 20 pt apart (as before).
    let s = new_doc(json!({"width": 100, "height": 50, "artboards": 2}));
    assert_eq!(boards(&s)[1].x0, 120.0);
}

#[test]
fn orientation_swaps_width_and_height() {
    let s = new_doc(json!({"width": 612, "height": 792, "orientation": "landscape"}));
    assert_eq!((boards(&s)[0].width(), boards(&s)[0].height()), (792.0, 612.0));
    let s = new_doc(json!({"width": 792, "height": 612, "orientation": "Portrait"}));
    assert_eq!((boards(&s)[0].width(), boards(&s)[0].height()), (612.0, 792.0));
    let s = new_doc(json!({"preset": "HDTV 1080p", "orientation": "portrait"}));
    assert_eq!((boards(&s)[0].width(), boards(&s)[0].height()), (1080.0, 1920.0));
}

#[test]
fn every_setting_reaches_the_document() {
    let mut s = Session::new();
    let r = s
        .execute(
            "file.new",
            &json!({"name": "Poster", "width": "210 mm", "height": "297mm", "units": "Millimeters", "bleed": [9, 9, 4.5, 4.5],
                "backgroundContents": "white", "colorMode": "cmyk", "rasterEffectsPpi": 150}),
        )
        .unwrap();
    assert_eq!(r["previewMode"], "default");
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.title, "Poster");
    assert_eq!(d.units, Unit::Millimeters);
    assert!((d.artboards[0].rect.width() - 595.2756).abs() < 1e-3);
    assert_eq!(d.setup.bleed, [9.0, 9.0, 4.5, 4.5]);
    assert_eq!(d.setup.background, Background::White);
    assert_eq!(d.color_mode, ColorMode::Cmyk);
    assert_eq!(d.raster_effects_ppi, 150.0);
    // Saved and reopened, the settings stay.
    let back = vectorcraft_format::load(&vectorcraft_format::save_file(d)).unwrap();
    assert_eq!((back.raster_effects_ppi, back.setup.bleed, back.setup.background), (150.0, d.setup.bleed, Background::White));
}

#[test]
fn a_length_with_a_percentage_is_a_share_of_the_value_before_it() {
    let s = new_doc(json!({"width": "200mm*50%", "height": "100mm+25%", "units": "Millimeters"}));
    let r = boards(&s)[0];
    assert!((r.width() - Unit::Millimeters.to_pt(100.0)).abs() < 1e-9, "{}", r.width());
    assert!((r.height() - Unit::Millimeters.to_pt(125.0)).abs() < 1e-9, "{}", r.height());
}

#[test]
fn a_white_background_exports_opaque() {
    let alpha = |bg: &str| {
        let mut s = new_doc(json!({"width": 20, "height": 20, "backgroundContents": bg}));
        let r = s.execute("document.export", &json!({"format": "png"})).unwrap();
        let png = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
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
            .to_rgba8()
            .get_pixel(10, 10)
            .0
    };
    assert_eq!(alpha("white"), [255, 255, 255, 255]);
    assert_eq!(alpha("transparent")[3], 0);
}

#[test]
fn a_preset_starts_the_document_and_params_change_it() {
    let s = new_doc(json!({"preset": "a4"}));
    let d = &s.doc().unwrap().doc;
    assert_eq!((d.units, d.color_mode, d.raster_effects_ppi), (Unit::Points, ColorMode::Cmyk, 300.0), "print sizes in prefs unitsGeneral");
    assert!((d.artboards[0].rect.height() - 841.89).abs() < 0.01);
    let s = new_doc(json!({"preset": "Web 1920×1080", "colorMode": "cmyk", "artboards": 2}));
    let d = &s.doc().unwrap().doc;
    assert_eq!((d.units, d.color_mode, d.artboards.len()), (Unit::Pixels, ColorMode::Cmyk, 2));
    assert!(Session::new().execute("file.new", &json!({"preset": "Napkin"})).is_err());
    // Print presets and plain sizes start in Preferences ▸ Units ▸ General; screen presets in pixels.
    let mut s = Session::new();
    s.execute("prefs.set", &json!({"key": "unitsGeneral", "value": "millimeters"})).unwrap();
    s.execute("file.new", &json!({"preset": "A4"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.units, Unit::Millimeters);
    assert_eq!(presets(&mut s, "Print")[4]["size"], "210 × 297 mm");
    s.execute("file.new", &json!({"width": 100})).unwrap();
    assert_eq!(s.doc().unwrap().doc.units, Unit::Millimeters);
    s.execute("file.new", &json!({"preset": "HDTV 720p"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.units, Unit::Pixels);
}

#[test]
fn a_bad_preset_or_preset_category_is_an_error() {
    let s = new_doc(json!({"preset": "A4", "presetCategory": "print"}));
    assert!((s.doc().unwrap().doc.artboards[0].rect.height() - 841.89).abs() < 0.01);
    for p in [
        json!({"preset": "A4", "presetCategory": "Napkins"}),
        json!({"preset": "A4", "presetCategory": 5}),
        json!({"preset": "A4", "presetCategory": ""}),
        json!({"preset": "A4", "presetCategory": " Print "}),
        json!({"presetCategory": "Print"}),
        json!({"presetCategory": "Napkins"}),
        json!({"preset": 5}),
        json!({"preset": true, "presetCategory": "Print"}),
    ] {
        assert!(Session::new().execute("file.new", &p).is_err(), "file.new {p}");
        let mut save = p.clone();
        save["name"] = json!("Mine");
        assert!(Session::new().execute("file.newPresets.save", &save).is_err(), "file.newPresets.save {save}");
    }
    let e = Session::new().execute("file.new", &json!({"preset": "A4", "presetCategory": "Napkins"})).unwrap_err().to_string();
    assert!(e.contains("unknown category `Napkins`"), "{e}");
    // A null is refused too.
    assert!(Session::new().execute("file.new", &json!({"preset": null})).is_err());
    // A step this version took replays, and one an earlier version took still plays as it did then.
    let recorded = new_doc(json!({"preset": "A4", "presetCategory": "print"}));
    let mut s = Session::new();
    for (id, p) in &recorded.journal {
        s.replay(id, p).unwrap();
    }
    assert_eq!(boards(&s), boards(&recorded));
    let mut recorded = new_doc(json!({}));
    recorded.journal.last_mut().unwrap().1["presetCategory"] = json!("Print");
    let mut s = Session::new();
    for (id, p) in &recorded.journal {
        s.replay(id, p).unwrap();
    }
    assert_eq!(boards(&s), boards(&recorded));
}

#[test]
fn ppi_overprint_preview_and_bad_params() {
    // Overprint Preview is process-wide.
    let _view = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = new_doc(json!({"rasterEffectsPpi": 300, "previewMode": "overprint"}));
    assert_eq!(s.doc().unwrap().doc.raster_effects_ppi, 300.0);
    let overprint = |s: &mut Session| s.execute("view.proofSetup", &json!({})).unwrap()["overprintPreview"].clone();
    assert_eq!(overprint(&mut s), true);
    s.execute("view.overprintPreview", &json!({"on": false})).unwrap();
    let r = s.execute("file.new", &json!({"previewMode": "pixel"})).unwrap();
    assert_eq!(r["previewMode"], "pixel", "for the app's Pixel Preview");
    assert_eq!(overprint(&mut s), false);
    for p in [
        json!({"orientation": "sideways"}),
        json!({"width": -5}),
        json!({"width": "wide"}),
        json!({"bleed": 100}),
        json!({"backgroundContents": "plaid"}),
        json!({"colorMode": "lab"}),
        json!({"rasterEffectsPpi": 0}),
        json!({"previewMode": "xray"}),
        json!({"artboardLayout": {"layout": "spiral"}}),
        json!({"artboardLayout": {"columns": 0}}),
        json!({"artboardLayout": {"rows": 0}}),
        json!({"artboardLayout": {"layout": "gridByColumn", "rows": 0.4}}),
        json!({"artboardLayout": {"layout": "gridByColumn", "rows": 1001}}),
        json!({"artboardLayout": {"tiles": 2}}),
        json!({"units": "furlongs"}),
        json!({"width": 160000, "artboards": 1000}),
    ] {
        let mut s = Session::new();
        assert!(s.execute("file.new", &p).is_err(), "{p}");
        assert!(s.active().is_none(), "{p}: no document on an error");
    }
}

/// Artboard counts, columns and rows are whole numbers in range: a fraction or a count outside
/// 1 to 1000 is an error, not rounded or clamped to one.
#[test]
fn counts_that_are_not_whole_or_out_of_range_are_errors() {
    for p in [
        json!({"artboards": 2.4}),
        json!({"artboards": 0}),
        json!({"artboards": -0.5}),
        json!({"artboards": 1001}),
        json!({"artboardLayout": {"columns": 2.4}}),
        json!({"artboardLayout": {"columns": 1001}}),
        json!({"artboardLayout": {"layout": "gridByColumn", "rows": 2.4}}),
        json!({"artboardLayout": {"layout": "gridByColumn", "rows": 0.6}}),
        json!({"artboardLayout": {"layout": "gridByColumn", "rows": 1000.4}}),
    ] {
        let mut s = Session::new();
        assert!(s.execute("file.new", &p).is_err(), "{p}");
        assert!(s.active().is_none(), "{p}: no document on an error");
    }
    let s = new_doc(json!({"artboards": 6.0, "artboardLayout": {"layout": "gridByColumn", "rows": 2.0}}));
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 6, "a whole number written 6.0 is a count");
}

#[test]
fn replaying_a_journal_rounds_an_older_artboard_count() {
    let mut recorded = new_doc(json!({"artboards": 2}));
    recorded.journal.last_mut().unwrap().1["artboards"] = json!(2.4);
    let mut s = Session::new();
    for (id, p) in &recorded.journal {
        s.replay(id, p).unwrap();
    }
    assert_eq!(boards(&s), boards(&recorded));
    assert_eq!(boards(&s).len(), 2);
    assert!(s.execute("file.new", &json!({"artboards": 2.4})).is_err());
}

#[test]
fn replayed_counts_keep_their_rounding_and_range_rules() {
    for (key, value, expected) in [
        ("artboards", 0.0, 1),
        ("artboards", 1001.0, 1000),
        ("columns", 2.4, 2),
        ("columns", 1001.0, 1000),
        ("rows", 2.4, 2),
        ("rows", 0.6, 1),
        ("rows", 1000.4, 1000),
        ("rows", 1000.6, 1000),
        ("rows", 5000.0, 1000),
    ] {
        let mut p = json!({"width": 10, "height": 10, "artboards": 4,
            "artboardLayout": {"layout": "gridByColumn", "spacing": 0}});
        if key == "artboards" {
            p[key] = json!(value);
        } else {
            p["artboardLayout"][key] = json!(value);
        }
        let mut s = Session::new();
        s.replay("file.new", &p).unwrap();
        assert!(s.execute("file.new", &p).is_err(), "{p}");
        if key == "artboards" {
            p[key] = json!(expected);
        } else {
            p["artboardLayout"][key] = json!(expected);
        }
        assert_eq!(boards(&s), boards(&new_doc(p)));
        if key == "rows" {
            assert_eq!(presets(&mut s, "Recent")[0]["artboardLayout"]["rows"], json!(expected), "{value}");
        }
    }
    for layout in [json!({"columns": 0.6}), json!({"rows": 0.4})] {
        let mut p = json!({"artboardLayout": layout});
        p["artboardLayout"]["layout"] = json!("gridByColumn");
        let mut s = Session::new();
        assert!(s.replay("file.new", &p).is_err(), "{p}");
        assert!(s.active().is_none(), "{p}");
    }
}

#[test]
fn categories_list_generated_presets_with_neutral_names() {
    let mut s = Session::new();
    let r = s.execute("file.newPresets", &json!({})).unwrap();
    let names: Vec<&str> = r["categories"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Recent", "Saved", "Mobile", "Web", "Print", "Film & Video", "Art & Illustration", "Branding", "Social"]);
    let print = presets(&mut s, "print");
    let letter = print.iter().find(|p| p["name"] == "Letter").unwrap();
    assert_eq!(
        (letter["size"].as_str(), letter["colorMode"].as_str(), letter["orientation"].as_str()),
        (Some("612 × 792 pt"), Some("cmyk"), Some("portrait"))
    );
    assert_eq!(presets(&mut s, "Film & Video").iter().find(|p| p["name"] == "4K UHD").unwrap()["size"], "3840 × 2160 px");
    for c in ["Mobile", "Web", "Print", "Film & Video", "Art & Illustration", "Branding", "Social"] {
        assert!(!presets(&mut s, c).is_empty(), "{c}");
    }
    // A listed preset can be passed straight back to file.new.
    let story = presets(&mut s, "Social").into_iter().find(|p| p["name"] == "Social Story 1080×1920").unwrap();
    s.execute("file.new", &story).unwrap();
    assert_eq!(boards(&s)[0], Rect::new(0.0, 0.0, 1080.0, 1920.0));
    assert!(s.execute("file.newPresets", &json!({"category": "Furniture"})).is_err());
}

/// Branding has the Japanese business card, 91 × 55 mm, after the 85 × 55 mm one (#3828).
#[test]
fn branding_has_the_japanese_business_card() {
    let mut s = Session::new();
    let branding = presets(&mut s, "Branding");
    let names: Vec<&str> = branding.iter().map(|p| p["name"].as_str().unwrap()).collect();
    let at = names.iter().position(|n| *n == "Business Card 91 × 55 mm").unwrap_or_else(|| panic!("{names:?}"));
    assert_eq!(names[at - 1], "Business Card 85 × 55 mm");
    s.execute("file.new", &json!({"preset": "Business Card 91 × 55 mm"})).unwrap();
    let b = boards(&s)[0];
    let mm = 72.0 / 25.4;
    assert!((b.width() - 91.0 * mm).abs() < 1e-6 && (b.height() - 55.0 * mm).abs() < 1e-6, "{b:?}");
}

/// The width and height in millimetres of the first artboard `file.new` makes from `p`.
fn new_doc_mm(s: &mut Session, p: Value) -> (f64, f64) {
    s.execute("file.new", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
    let b = boards(s)[0];
    let mm = |pt: f64| (pt * 25.4 / 72.0 * 1000.0).round() / 1000.0;
    (mm(b.width()), mm(b.height()))
}

/// Print lists the ISO and JIS B3, B4 and B5 by name after A5, and the B4 and B5 of earlier versions
/// still name the ISO sizes.
#[test]
fn print_has_iso_and_jis_b3_through_b5() {
    let mut s = Session::new();
    let print = presets(&mut s, "Print");
    let names: Vec<&str> = print.iter().map(|p| p["name"].as_str().unwrap()).collect();
    let at = names.iter().position(|n| *n == "A5").unwrap_or_else(|| panic!("{names:?}"));
    assert_eq!(names[at + 1..at + 7], ["B3 (ISO)", "B4 (ISO)", "B5 (ISO)", "B3 (JIS)", "B4 (JIS)", "B5 (JIS)"]);
    assert!(!names.contains(&"B4") && !names.contains(&"B5"), "{names:?}");
    assert_eq!(new_doc_mm(&mut s, json!({"preset": "B3 (ISO)", "presetCategory": "Print"})), (353.0, 500.0));
    assert_eq!(new_doc_mm(&mut s, json!({"preset": "B3 (JIS)", "presetCategory": "Print"})), (364.0, 515.0));
    assert_eq!(new_doc_mm(&mut s, json!({"preset": "B4 (JIS)"})), (257.0, 364.0));
    assert_eq!(new_doc_mm(&mut s, json!({"preset": "b5 (jis)"})), (182.0, 257.0));
    assert_eq!(new_doc_mm(&mut s, json!({"preset": "B4 (ISO)"})), (250.0, 353.0));
    // The old names, with and without the category, any case.
    assert_eq!(new_doc_mm(&mut s, json!({"preset": "B4"})), (250.0, 353.0));
    assert_eq!(new_doc_mm(&mut s, json!({"preset": "b5", "presetCategory": "Print"})), (176.0, 250.0));
    assert_eq!(presets(&mut s, "Recent")[0]["name"], "B5 (ISO)");
    // A saved preset called B4 comes before the old name.
    s.execute("file.newPresets.save", &json!({"name": "B4", "width": 300, "height": 200})).unwrap();
    s.execute("file.new", &json!({"preset": "B4"})).unwrap();
    assert_eq!((boards(&s)[0].width(), boards(&s)[0].height()), (300.0, 200.0));
}

#[test]
fn recent_remembers_the_last_sizes() {
    let mut s = Session::new();
    assert!(presets(&mut s, "Recent").is_empty());
    s.execute("file.new", &json!({"preset": "A4"})).unwrap();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    s.execute("file.new", &json!({"preset": "A4", "orientation": "landscape"})).unwrap();
    let recent = presets(&mut s, "Recent");
    let names: Vec<&str> = recent.iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["A4", "Custom", "A4"], "newest first; a turned preset keeps its name");
    // The same size again moves to the front instead of repeating.
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    assert_eq!(presets(&mut s, "Recent").len(), 3);
    assert_eq!(presets(&mut s, "Recent")[0]["size"], "300 × 200 pt");
    for i in 0..20 {
        s.execute("file.new", &json!({"width": 100 + i, "height": 100})).unwrap();
    }
    assert_eq!(presets(&mut s, "Recent").len(), 12);
}

#[test]
fn recent_keeps_both_canvas_kinds_for_the_same_size_and_units() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"preset": "Letter", "canvas": "infinite"})).unwrap();
    s.execute("file.new", &json!({"preset": "Letter", "canvas": "standard"})).unwrap();
    let recent = presets(&mut s, "Recent");
    assert_eq!(recent.len(), 2);
    assert_eq!(recent[0]["name"], "Letter");
    assert_eq!(recent[1]["name"], "Letter");
    assert_eq!(recent[0]["size"], recent[1]["size"]);
    assert_eq!(recent[0]["units"], recent[1]["units"]);
    assert_eq!(recent[0]["canvas"], "standard");
    assert_eq!(recent[1]["canvas"], "infinite");
}

/// A saved preset or a Recent entry whose size, artboards, spacing or bleed the preferences hold
/// outside the range `file.new` takes reads as the nearer end of that range (a size of 0 or less
/// reads as 1 pt), so `file.new` makes a document from it.
#[test]
fn a_saved_preset_with_values_out_of_range_reads_in_range() {
    let mut s = Session::new();
    let prefs = json!({
        "newDocPresets": [
            {"name": "Low", "width": -5, "height": 0, "artboards": 0, "spacing": -50, "bleed": [-5, -1, 0, 9]},
            {"name": "High", "width": f64::MAX, "height": 200000, "spacing": f64::MAX, "bleed": [100, f64::MAX, 72, 0]},
            {"name": "Many", "width": 10, "height": 10, "artboards": 5000, "spacing": 0},
        ],
        "recentNewDocs": [{"name": "Custom", "width": 100, "height": 50, "artboards": 3, "spacing": -50}],
    });
    s.apply_prefs(serde_json::from_value(prefs).unwrap());
    let read = |p: &Value| {
        let n = |v: &Value| v.as_f64().unwrap();
        let bleed: Vec<f64> = p["bleed"].as_array().unwrap().iter().map(n).collect();
        (n(&p["width"]), n(&p["height"]), n(&p["artboards"]), n(&p["artboardLayout"]["spacing"]), bleed)
    };
    let saved: Vec<_> = presets(&mut s, "Saved").iter().map(read).collect();
    assert_eq!(
        saved,
        [
            (1.0, 1.0, 1.0, 0.0, vec![0.0, 0.0, 0.0, 9.0]),
            (3_999_856.0, 200000.0, 1.0, 1.0e5, vec![72.0, 72.0, 72.0, 0.0]),
            (10.0, 10.0, 1000.0, 0.0, vec![0.0; 4]),
        ]
    );
    assert_eq!(read(&presets(&mut s, "Recent")[0]), (100.0, 50.0, 3.0, 0.0, vec![0.0; 4]));
    // file.new makes each one with those values.
    s.execute("file.new", &json!({"preset": "Low"})).unwrap();
    assert_eq!((boards(&s), s.doc().unwrap().doc.setup.bleed), (vec![Rect::new(0.0, 0.0, 1.0, 1.0)], [0.0, 0.0, 0.0, 9.0]));
    s.execute("file.new", &json!({"preset": "High"})).unwrap();
    assert_eq!((boards(&s), s.doc().unwrap().doc.setup.bleed), (vec![Rect::new(0.0, 0.0, 3_999_856.0, 200000.0)], [72.0, 72.0, 72.0, 0.0]));
    s.execute("file.new", &json!({"preset": "Many"})).unwrap();
    assert_eq!(boards(&s).len(), 1000);
    let custom = presets(&mut s, "Recent").into_iter().find(|p| p["name"] == "Custom").unwrap();
    s.execute("file.new", &custom).unwrap();
    assert_eq!(boards(&s).iter().map(|r| r.x0).collect::<Vec<_>>(), [0.0, 100.0, 200.0], "side by side, not overlapping");
}

/// A saved preset whose rows the preferences hold above the most `file.new` takes reads as that
/// most, so `file.new` takes the preset as `file.newPresets` lists it; no rows stay no rows.
#[test]
fn a_saved_preset_with_too_many_rows_reads_in_range() {
    let mut s = Session::new();
    let prefs = json!({
        "newDocPresets": [
            {"name": "Tall", "width": 10, "height": 10, "artboards": 4, "layout": "gridByColumn", "rows": 1001},
            {"name": "Plain", "width": 10, "height": 10, "artboards": 4, "layout": "gridByColumn", "rows": 0},
        ],
    });
    s.apply_prefs(serde_json::from_value(prefs).unwrap());
    let saved = presets(&mut s, "Saved");
    assert_eq!(saved[0]["artboardLayout"]["rows"], json!(1000), "{}", saved[0]);
    assert_eq!(saved[1]["artboardLayout"].get("rows"), None, "{}", saved[1]);
    s.execute("file.new", &saved[0]).unwrap();
    assert_eq!(boards(&s).len(), 4);
}

/// `file.new` and `artboard.new` take the same largest artboard side (the canvas less the largest
/// bleed on both sides) and refuse a side just past it, or of 0 or less, with an error that names
/// the limit in points and, when the document's units aren't points, in those units too.
#[test]
fn file_new_and_artboard_new_take_the_same_largest_side() {
    let max = 3_999_856.0;
    let in_meters = "at most 3999856 pt (1411.0603 m)";
    let s = new_doc(json!({"width": max, "height": 170078}));
    assert_eq!(boards(&s), [Rect::new(0.0, 0.0, max, 170078.0)]);
    let mut s = Session::new();
    let err = s.execute("file.new", &json!({"width": max + 1.0, "height": 100})).unwrap_err().to_string();
    assert!(err.contains("width and height must be more than 0 and at most 3999856 pt") && !err.contains('('), "{err}");
    let err = s.execute("file.new", &json!({"width": 100, "height": "1412 m", "units": "Meters"})).unwrap_err().to_string();
    assert!(err.contains(in_meters), "{err}");
    // The value in other units is rounded down, so it is one file.new takes.
    let err = s.execute("file.new", &json!({"width": 100, "height": "56000 in", "units": "Inches"})).unwrap_err().to_string();
    assert!(err.contains("at most 3999856 pt (55553.5555 in)"), "{err}");
    assert!(s.execute("file.new", &json!({"width": 0, "height": 100})).is_err());
    assert!(s.doc().is_err(), "no document was made");
    s.execute("file.new", &json!({"width": "55553.5555 in", "height": 100, "units": "Inches"})).unwrap();

    let mut s = new_doc(json!({"units": "Meters"}));
    s.execute("artboard.new", &json!({"x": -2_000_000, "y": 0, "width": max, "height": 100})).unwrap();
    assert_eq!(boards(&s)[1], Rect::new(-2_000_000.0, 0.0, max - 2_000_000.0, 100.0));
    for p in [
        json!({"x": -2_000_000, "y": 0, "width": max + 1.0, "height": 100}),
        json!({"x": 0, "y": 2000, "width": 100, "height": max + 1.0}),
        json!({"width": 0}),
        json!({"height": -1}),
    ] {
        let err = s.execute("artboard.new", &p).unwrap_err().to_string();
        assert!(err.contains(in_meters), "{p}: {err}");
    }
    assert_eq!(boards(&s).len(), 2, "the refused artboards were not added");
    // A size taken from a wider artboard is refused too.
    s.execute("artboard.setProps", &json!({"index": 1, "x": -2_000_000, "y": 0, "width": max + 1.0, "height": 100})).unwrap();
    for p in [json!({}), json!({"x": 0, "y": 5000, "height": 100}), json!({"side": "bottom", "beside": 1})] {
        let err = s.execute("artboard.new", &p).unwrap_err().to_string();
        assert!(err.contains(in_meters), "{p}: {err}");
    }
    assert_eq!(boards(&s).len(), 2);

    // A side below 1 pt is kept as given, as file.new keeps it, and a size taken from such an artboard keeps it too.
    let mut s = new_doc(json!({"width": 0.5, "height": 0.25}));
    assert_eq!(boards(&s), [Rect::new(0.0, 0.0, 0.5, 0.25)]);
    s.execute("artboard.new", &json!({"x": 0, "y": 10, "width": 0.5, "height": 0.75})).unwrap();
    s.execute("artboard.new", &json!({"x": 0, "y": 20})).unwrap();
    assert_eq!(boards(&s)[1..], [Rect::new(0.0, 10.0, 0.5, 10.75), Rect::new(0.0, 20.0, 0.5, 20.75)]);
    // artboard.setProps keeps such sides when it changes something else, on a locked artboard too,
    // and refuses another side below 1 pt. A saved step raises that side to 1 pt.
    s.execute("artboard.setProps", &json!({"index": 1, "name": "Small"})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 2, "locked": true})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 2, "name": "Small locked"})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 0, "height": 0.25})).unwrap();
    let short = json!({"index": 0, "height": 0.5});
    assert!(s.execute("artboard.setProps", &short).is_err());
    assert_eq!(boards(&s)[0], Rect::new(0.0, 0.0, 0.5, 0.25));
    s.replay("artboard.setProps", &short).unwrap();
    assert_eq!(boards(&s), [Rect::new(0.0, 0.0, 0.5, 1.0), Rect::new(0.0, 10.0, 0.5, 10.75), Rect::new(0.0, 20.0, 0.5, 20.75)]);
}

#[test]
fn saved_presets_live_in_the_preferences() {
    let mut s = Session::new();
    assert!(s.execute("file.newPresets.delete", &json!({"name": "Mine"})).is_err());
    let r = s
        .execute(
            "file.newPresets.save",
            &json!({"name": "Mine", "width": 400, "height": 300, "units": "Pixels", "artboards": 4, "artboardLayout": {"columns": 2}, "bleed": 9}),
        )
        .unwrap();
    assert_eq!(r, json!({"name": "Mine", "count": 1}));
    let saved = presets(&mut s, "Saved");
    assert_eq!(
        (saved[0]["name"].as_str(), saved[0]["size"].as_str(), saved[0]["artboardLayout"]["columns"].as_u64()),
        (Some("Mine"), Some("400 × 300 px"), Some(2))
    );
    // The same name replaces it.
    s.execute("file.newPresets.save", &json!({"name": "mine", "width": 500, "height": 300})).unwrap();
    assert_eq!(presets(&mut s, "Saved").len(), 1);
    s.execute("file.new", &json!({"preset": "Mine"})).unwrap();
    assert_eq!(boards(&s)[0].width(), 500.0);
    // Kept with the preferences, and by a reset.
    let prefs: crate::Prefs = serde_json::from_value(s.prefs.to_json()).unwrap();
    assert_eq!(prefs.new_doc_presets, s.prefs.new_doc_presets);
    s.execute("prefs.reset", &json!({})).unwrap();
    assert_eq!(s.prefs.new_doc_presets.len(), 1);
    assert_eq!(s.execute("file.newPresets.delete", &json!({"name": "MINE"})).unwrap(), json!({"deleted": "mine"}));
    assert!(presets(&mut s, "Saved").is_empty());
    assert!(s.execute("file.newPresets.save", &json!({"name": " "})).is_err());
}

#[test]
fn a_saved_preset_with_the_resolution_out_of_range_reads_in_range() {
    let mut s = Session::new();
    let saved = json!({"newDocPresets": [{"name": "Zero", "rasterEffectsPpi": 0}, {"name": "Huge", "rasterEffectsPpi": 5000}]});
    s.apply_prefs(serde_json::from_value(saved).unwrap());
    let ppi: Vec<Option<f64>> = presets(&mut s, "Saved").iter().map(|p| p["rasterEffectsPpi"].as_f64()).collect();
    assert_eq!(ppi, [Some(1.0), Some(2400.0)]);
    s.execute("file.new", &json!({"preset": "Zero"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.raster_effects_ppi, 1.0);
}

/// Advanced Options › Align New Objects to Pixel Grid starts on in the Mobile and Web presets and
/// off in the others and without a preset; a `file.new` param overrides the preset; the document
/// takes the value; saved presets and Recent keep it, and a saved preset from before it reads off.
#[test]
fn align_new_objects_to_pixel_grid_follows_the_preset() {
    let align = |s: &Session| s.doc().unwrap().doc.setup.align_new_objects_to_pixel_grid;
    let mut s = Session::new();
    for category in ["Mobile", "Web"] {
        assert!(presets(&mut s, category).iter().all(|p| p["alignNewObjectsToPixelGrid"] == true), "{category}");
    }
    for category in ["Print", "Film & Video", "Art & Illustration", "Branding", "Social"] {
        assert!(presets(&mut s, category).iter().all(|p| p["alignNewObjectsToPixelGrid"] == false), "{category}");
    }
    s.execute("file.new", &json!({"preset": "Web 1920×1080"})).unwrap();
    assert!(align(&s));
    assert_eq!(presets(&mut s, "Recent")[0]["alignNewObjectsToPixelGrid"], true);
    s.execute("file.new", &json!({"preset": "Phone 390×844"})).unwrap();
    assert!(align(&s));
    s.execute("file.new", &json!({"preset": "Letter"})).unwrap();
    assert!(!align(&s));
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    assert!(!align(&s));
    s.execute("file.new", &json!({"preset": "Web 1920×1080", "alignNewObjectsToPixelGrid": false})).unwrap();
    assert!(!align(&s));
    s.execute("file.new", &json!({"preset": "A4", "alignNewObjectsToPixelGrid": true})).unwrap();
    assert!(align(&s));
    assert!(Session::new().execute("file.new", &json!({"alignNewObjectsToPixelGrid": "on"})).is_err());
    // A Recent entry passed back makes the document it was made as.
    let recent = presets(&mut s, "Recent")[0].clone();
    assert_eq!((recent["name"].as_str(), recent["alignNewObjectsToPixelGrid"].as_bool()), (Some("A4"), Some(true)));
    s.execute("file.new", &recent).unwrap();
    assert!(align(&s));
    // Saved presets keep it.
    s.execute("file.newPresets.save", &json!({"name": "Icons", "width": 64, "height": 64, "alignNewObjectsToPixelGrid": true})).unwrap();
    s.execute("file.newPresets.save", &json!({"name": "Banner", "preset": "Web 1920×1080", "alignNewObjectsToPixelGrid": false})).unwrap();
    let saved: Vec<Value> = presets(&mut s, "Saved").iter().map(|p| p["alignNewObjectsToPixelGrid"].clone()).collect();
    assert_eq!(saved, [json!(true), json!(false)]);
    s.execute("file.new", &json!({"preset": "Icons"})).unwrap();
    assert!(align(&s));
    s.execute("file.new", &json!({"preset": "Banner"})).unwrap();
    assert!(!align(&s));
    let prefs: crate::Prefs = serde_json::from_value(s.prefs.to_json()).unwrap();
    assert_eq!(prefs.new_doc_presets, s.prefs.new_doc_presets);
    // A saved preset from before the setting reads off, whatever its name.
    let mut old = Session::new();
    old.apply_prefs(serde_json::from_value(json!({"newDocPresets": [{"name": "My Web", "width": 100, "height": 100}]})).unwrap());
    assert_eq!(presets(&mut old, "Saved")[0]["alignNewObjectsToPixelGrid"], false);
    old.execute("file.new", &json!({"preset": "My Web"})).unwrap();
    assert!(!align(&old));
}

/// A document of the shipped Film & Video profile starts with the transparency grid shown; the
/// other shipped profiles and the defaults inherit the preference. An edited profile's own setting
/// wins, either way, and a profile file that can't be read leaves the shipped setting.
#[test]
fn film_and_video_documents_start_with_the_transparency_grid_shown() {
    let grid = |s: &Session| s.doc().unwrap().transparency_grid_enabled(s.prefs.transparency_grid_by_default);
    let mut s = Session::new();
    s.execute("file.new", &json!({"preset": "HDTV 1080p"})).unwrap();
    assert!(grid(&s));
    // Recent and saved presets keep the profile, and so the grid.
    let recent = presets(&mut s, "Recent")[0].clone();
    s.execute("file.new", &recent).unwrap();
    assert!(grid(&s));
    s.execute("file.newPresets.save", &json!({"name": "Reel", "preset": "4K UHD"})).unwrap();
    s.execute("file.new", &json!({"preset": "Reel"})).unwrap();
    assert!(grid(&s));
    s.execute("file.new", &json!({"width": 300, "height": 200, "profile": "film & video"})).unwrap();
    assert!(grid(&s));
    s.execute("file.new", &json!({"preset": "HDTV 1080p", "profile": null})).unwrap();
    assert!(!grid(&s));
    s.execute("file.new", &json!({"preset": "Letter"})).unwrap();
    assert!(!grid(&s));
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    assert!(!grid(&s));

    s.execute("prefs.set", &json!({"key": "transparencyGridByDefault", "value": true})).unwrap();
    for params in [json!({"preset": "Letter"}), json!({"preset": "HDTV 1080p", "profile": null})] {
        s.execute("file.new", &params).unwrap();
        assert!(!s.doc().unwrap().transparency_grid_enabled(false), "{params} must inherit the preference");
        assert!(grid(&s));
    }

    // The shipped profile file has it on; hiding it there and saving starts its documents without it,
    // and Reset brings it back.
    let (mut s, dir, _root) = with_profiles("video-grid");
    s.execute("file.newProfiles.edit", &json!({"name": "Film & Video"})).unwrap();
    assert!(grid(&s));
    s.execute("view.transparencyGrid", &json!({"on": false})).unwrap();
    s.execute("document.save", &json!({})).unwrap();
    s.execute("prefs.set", &json!({"key": "transparencyGridByDefault", "value": true})).unwrap();
    s.execute("file.new", &json!({"preset": "4K UHD"})).unwrap();
    assert!(!grid(&s));
    s.execute("prefs.set", &json!({"key": "transparencyGridByDefault", "value": false})).unwrap();
    s.execute("file.newProfiles.reset", &json!({"name": "Film & Video"})).unwrap();
    s.execute("file.new", &json!({"preset": "4K UHD"})).unwrap();
    assert!(grid(&s));
    // Another profile edited to show it starts its documents with it shown.
    s.execute("file.newProfiles.edit", &json!({"name": "Print"})).unwrap();
    assert!(!grid(&s));
    s.execute("view.transparencyGrid", &json!({"on": true})).unwrap();
    s.execute("document.save", &json!({})).unwrap();
    s.execute("file.new", &json!({"preset": "Letter"})).unwrap();
    assert!(grid(&s));
    // A damaged Film & Video profile is reported and leaves the shipped setting.
    std::fs::write(dir.join("Film & Video.vectorcraft"), b"not a document").unwrap();
    let r = s.execute("file.new", &json!({"preset": "4K UHD"})).unwrap();
    assert_eq!(r["profileError"]["profile"], "Film & Video", "{r}");
    assert!(grid(&s));
}

/// A pixel preset made into an inch or millimeter document does not align new objects to the pixel
/// grid (#11134): a rectangle with a 1 pt stroke drawn between guides stays on them, and a position
/// typed for it stays as typed. In pixels, or with the setting given along with the units, new
/// objects are still aligned.
#[test]
fn a_pixel_preset_in_other_units_does_not_align_new_objects() {
    let align = |s: &Session| s.doc().unwrap().doc.setup.align_new_objects_to_pixel_grid;
    let side = Unit::Millimeters.to_pt(50.0);
    for units in ["Inches", "Millimeters"] {
        let mut s = new_doc(json!({"preset": "Web 1920×1080", "units": units}));
        assert!(!align(&s), "{units}");
        let id = NodeId(s.execute("shape.rectangle", &json!({"x": 72, "y": 72, "width": side, "height": side})).unwrap()["id"].as_u64().unwrap());
        s.execute("stroke.set", &json!({"weight": 1})).unwrap();
        let bounds = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap();
        let b = bounds(&s);
        assert!((b.x0 - 72.0).abs() < 1e-9 && (b.y0 - 72.0).abs() < 1e-9 && (b.width() - side).abs() < 1e-9, "{units}: {b:?}");
        s.execute("object.setBounds", &json!({"x": 36, "y": 36, "reference": 0})).unwrap();
        let b = bounds(&s);
        assert!((b.x0 - 36.0).abs() < 1e-9 && (b.y0 - 36.0).abs() < 1e-9, "{units}: {b:?}");
    }
    assert!(align(&new_doc(json!({"preset": "Web 1920×1080"}))));
    assert!(align(&new_doc(json!({"preset": "Web 1920×1080", "units": "Inches", "alignNewObjectsToPixelGrid": true}))));
    // Units changed between two units other than pixels leave the setting as it is.
    assert!(align(&new_doc(json!({"preset": "A4", "units": "Inches", "alignNewObjectsToPixelGrid": true}))));
}

#[test]
fn saved_rows_past_the_limit_read_as_the_limit_and_others_stay() {
    let mut s = Session::new();
    let saved = json!({"newDocPresets": [
        {"name": "Many", "width": 100, "height": 100, "artboards": 2, "layout": "gridByColumn", "rows": 1001},
        {"name": "Four", "width": 100, "height": 100, "artboards": 2, "layout": "gridByColumn", "rows": 4},
    ]});
    s.apply_prefs(serde_json::from_value(saved).unwrap());
    for (name, rows) in [("Many", 1000), ("Four", 4)] {
        let layout = presets(&mut s, "Saved").iter().find(|p| p["name"] == name).unwrap()["artboardLayout"].clone();
        assert_eq!(layout["rows"], json!(rows), "{name}");
        // `file.new` takes the layout `file.newPresets` lists.
        s.execute("file.new", &json!({"preset": name, "artboardLayout": layout})).unwrap();
    }
}

#[test]
fn rearrange_keeps_its_grid() {
    let mut s = new_doc(json!({"width": 100, "height": 50, "artboards": 3}));
    s.execute("artboard.rearrange", &json!({"columns": 2, "spacing": 5})).unwrap();
    assert_eq!(boards(&s).iter().map(|r| (r.x0, r.y0)).collect::<Vec<_>>(), [(0.0, 0.0), (105.0, 0.0), (0.0, 55.0)]);
}

/// #681: the layouts and orders of Rearrange All Artboards (one column from bottom to top has its own
/// tests), five 100 × 50 artboards 10 pt apart with Columns (the rows of a grid by column) 2: each
/// artboard lands in its (row, column) cell, counted from the first artboard, which stays where it is;
/// the art on each rides along, and it all undoes in one step.
#[test]
fn rearrange_lays_out_by_layout_and_order() {
    type Cells = [(u32, u32); 5];
    let cells: [(&str, &str, Cells); 9] = [
        ("gridByRow", "leftToRight", [(0, 0), (0, 1), (1, 0), (1, 1), (2, 0)]),
        ("gridByRow", "rightToLeft", [(0, 1), (0, 0), (1, 1), (1, 0), (2, 1)]),
        ("gridByColumn", "leftToRight", [(0, 0), (1, 0), (0, 1), (1, 1), (0, 2)]),
        ("gridByColumn", "rightToLeft", [(0, 2), (1, 2), (0, 1), (1, 1), (0, 0)]),
        ("row", "leftToRight", [(0, 0), (0, 1), (0, 2), (0, 3), (0, 4)]),
        ("row", "rightToLeft", [(0, 4), (0, 3), (0, 2), (0, 1), (0, 0)]),
        ("column", "leftToRight", [(0, 0), (1, 0), (2, 0), (3, 0), (4, 0)]),
        ("column", "rightToLeft", [(0, 0), (1, 0), (2, 0), (3, 0), (4, 0)]),
        ("column", "topToBottom", [(0, 0), (1, 0), (2, 0), (3, 0), (4, 0)]),
    ];
    for (layout, order, want) in cells {
        // One row, 20 pt apart; a 10 pt square 10 pt into each artboard.
        let mut s = new_doc(json!({"width": 100, "height": 50, "artboards": 5}));
        let art: Vec<u64> = boards(&s)
            .iter()
            .map(|r| {
                s.execute("shape.rectangle", &json!({"x": r.x0 + 10.0, "y": r.y0 + 10.0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap()
            })
            .collect();
        let before = boards(&s);
        let undo = s.doc().unwrap().history.undo.len();
        let p = json!({"layout": layout, "order": order, "columns": 2, "spacing": 10});
        let r = s.execute("artboard.rearrange", &p).unwrap();
        let (rows, cols) = want.iter().fold((0, 0), |(r, c), (wr, wc)| (r.max(wr + 1), c.max(wc + 1)));
        assert_eq!(r, json!({"artboards": 5, "rows": rows, "columns": cols}), "{layout} {order}");
        let got: Vec<(f64, f64)> = boards(&s).iter().map(|r| (r.x0, r.y0)).collect();
        let first = f64::from(want[0].1);
        let cells: Vec<(f64, f64)> = want.iter().map(|&(r, c)| ((f64::from(c) - first) * 110.0, f64::from(r) * 60.0)).collect();
        assert_eq!(got, cells, "{layout} {order}");
        assert!(boards(&s).iter().all(|r| r.width() == 100.0 && r.height() == 50.0));
        for (id, (x, y)) in art.iter().zip(&got) {
            let b = s.doc().unwrap().doc.node(NodeId(*id)).unwrap().geometric_bounds().unwrap();
            assert_eq!((b.x0, b.y0), (x + 10.0, y + 10.0), "{layout} {order}: the art moves with its artboard");
        }
        assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(boards(&s), before);
    }
}

/// #14244: one column from bottom to top stacks artboards of unequal heights with the spacing between
/// each two, the last artboard at the column's top-left, in one undo step. A locked artboard stays
/// where it is and keeps its place in the column, and running it again records no undo step.
#[test]
fn rearrange_stacks_a_column_from_bottom_to_top() {
    let mut s = new_doc(json!({"width": 100, "height": 50, "artboards": 3}));
    s.execute("artboard.setProps", &json!({"index": 1, "height": 80})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 2, "width": 60, "height": 30})).unwrap();
    let before = boards(&s);
    let undo = s.doc().unwrap().history.undo.len();
    let p = json!({"layout": "column", "order": "bottomToTop", "spacing": 10, "at": [500, 200]});
    let r = s.execute("artboard.rearrange", &p).unwrap();
    assert_eq!(r, json!({"artboards": 3, "rows": 3, "columns": 1}));
    let stacked = [Rect::new(500.0, 330.0, 600.0, 380.0), Rect::new(500.0, 240.0, 600.0, 320.0), Rect::new(500.0, 200.0, 560.0, 230.0)];
    assert_eq!(boards(&s), stacked);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    s.execute("artboard.rearrange", &p).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "nothing moved");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(boards(&s), before);
    s.execute("artboard.setProps", &json!({"index": 1, "locked": true})).unwrap();
    s.execute("artboard.rearrange", &p).unwrap();
    assert_eq!(boards(&s), [stacked[0], before[1], stacked[2]], "the locked artboard's place stays empty");
}

/// #14244: without `at`, one column from bottom to top goes up from the first artboard, which stays
/// where it is with its art, so running it again moves nothing and a locked first artboard is not
/// covered.
#[test]
fn rearrange_stacks_a_column_up_from_the_first_artboard() {
    let mut s = new_doc(json!({"width": 100, "height": 50, "artboards": 3}));
    let before = boards(&s);
    let r = before[2];
    let art = s.execute("shape.rectangle", &json!({"x": r.x0 + 10.0, "y": r.y0 + 10.0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    let p = json!({"layout": "column", "order": "bottomToTop", "spacing": 10});
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("artboard.rearrange", &p).unwrap();
    let stacked = [Rect::new(0.0, 0.0, 100.0, 50.0), Rect::new(0.0, -60.0, 100.0, -10.0), Rect::new(0.0, -120.0, 100.0, -70.0)];
    assert_eq!(boards(&s), stacked);
    let b = s.doc().unwrap().doc.node(NodeId(art)).unwrap().geometric_bounds().unwrap();
    assert_eq!((b.x0, b.y0), (10.0, -110.0), "the art moves with its artboard");
    s.execute("artboard.rearrange", &p).unwrap();
    assert_eq!((boards(&s), s.doc().unwrap().history.undo.len()), (stacked.to_vec(), undo + 1), "nothing moves again");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
    s.execute("artboard.rearrange", &p).unwrap();
    assert_eq!(boards(&s), stacked);
}

/// Without `at`, right to left lays a grid or a row out to the left of the first artboard, which stays
/// where it is, so running it again records no undo step and a locked first artboard is not covered.
/// `at` is still the grid's top-left, with the first artboard's column at the right.
#[test]
fn rearrange_right_to_left_keeps_the_first_artboard_in_place() {
    for layout in ["gridByRow", "gridByColumn", "row"] {
        let mut s = new_doc(json!({"width": 100, "height": 50, "artboards": 4}));
        s.execute("artboard.setProps", &json!({"index": 0, "x": 300, "y": 40})).unwrap();
        s.execute("artboard.setProps", &json!({"index": 2, "width": 160})).unwrap();
        let before = boards(&s);
        let undo = s.doc().unwrap().history.undo.len();
        let p = json!({"layout": layout, "order": "rightToLeft", "columns": 2, "spacing": 10});
        s.execute("artboard.rearrange", &p).unwrap();
        let placed = boards(&s);
        assert_eq!(placed[0], before[0], "{layout}: the first artboard stays");
        assert!(placed[1..].iter().all(|r| r.x0 <= before[0].x0), "{layout}: no other artboard is to its right: {placed:?}");
        s.execute("artboard.rearrange", &p).unwrap();
        assert_eq!((boards(&s), s.doc().unwrap().history.undo.len()), (placed.clone(), undo + 1), "{layout}: nothing moves again");

        s.execute("edit.undo", &json!({})).unwrap();
        s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
        s.execute("artboard.rearrange", &p).unwrap();
        let locked = boards(&s);
        assert_eq!(locked, placed, "{layout}: a locked first artboard changes nothing");
        assert!(locked[1..].iter().all(|r| r.intersect(locked[0]).area() == 0.0), "{layout}: nothing covers it: {locked:?}");
    }
    let mut s = new_doc(json!({"width": 100, "height": 50, "artboards": 3}));
    s.execute("artboard.rearrange", &json!({"layout": "row", "order": "rightToLeft", "spacing": 10, "at": [500, 200]})).unwrap();
    assert_eq!(boards(&s).iter().map(|r| (r.x0, r.y0)).collect::<Vec<_>>(), [(720.0, 200.0), (610.0, 200.0), (500.0, 200.0)]);
}

/// Rearranging only some artboards from right to left without `at` starts from the first of those.
#[test]
fn rearrange_selected_right_to_left_keeps_the_first_selected_artboard_in_place() {
    let mut s = new_doc(json!({"width": 100, "height": 50, "artboards": 3}));
    // Out of the way of the selected ones.
    s.execute("artboard.setProps", &json!({"index": 0, "x": 1000})).unwrap();
    let before = boards(&s);
    let p = json!({"indices": [1, 2], "layout": "row", "order": "rightToLeft", "spacing": 10});
    let r = s.execute("artboard.rearrange", &p).unwrap();
    assert_eq!(r["moved"], 1);
    let placed = boards(&s);
    assert_eq!(placed[..2], before[..2]);
    assert_eq!((placed[2].x1, placed[2].y0), (before[1].x0 - 10.0, before[1].y0), "the other one is to its left");
    let undo = s.doc().unwrap().history.undo.len();
    assert_eq!(s.execute("artboard.rearrange", &p).unwrap()["moved"], 0);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo, "nothing moves again");
}

/// #14244: a step along one column is the spacing plus the height of the artboard it leaves from top
/// to bottom, and plus the height of the next one from bottom to top. A negative sum reverses it.
#[test]
fn rearrange_reverses_a_column_step_by_the_height_it_covers() {
    for (order, tops) in [("topToBottom", [0.0, -100.0, 0.0]), ("bottomToTop", [0.0, -100.0, 50.0])] {
        let mut s = new_doc(json!({"width": 100, "height": 100, "artboards": 3}));
        s.execute("artboard.setProps", &json!({"index": 1, "height": 300})).unwrap();
        s.execute("artboard.setProps", &json!({"index": 2, "height": 50})).unwrap();
        s.execute("artboard.rearrange", &json!({"layout": "column", "order": order, "spacing": -200})).unwrap();
        let placed: Vec<f64> = boards(&s).iter().map(|r| r.y0).collect();
        assert_eq!(placed, tops, "{order}");
    }
}

/// #14244: the orders along a column are refused with every other layout, the default one included,
/// and nothing moves.
#[test]
fn rearrange_takes_a_vertical_order_only_for_one_column() {
    let mut s = new_doc(json!({"width": 100, "height": 50, "artboards": 3}));
    let before = (boards(&s), s.doc().unwrap().history.undo.len());
    for p in [
        json!({"order": "bottomToTop"}),
        json!({"layout": "row", "order": "topToBottom"}),
        json!({"layout": "gridByRow", "order": "bottomToTop"}),
        json!({"byColumn": true, "order": "bottomToTop"}),
    ] {
        let err = s.execute("artboard.rearrange", &p).unwrap_err().to_string();
        assert!(err.contains("with layout column also topToBottom or bottomToTop"), "{p}: {err}");
        assert_eq!((boards(&s), s.doc().unwrap().history.undo.len()), before, "{p}");
    }
}

/// Art centered on an artboard's right or bottom edge moves with that artboard, and art centered on
/// the edge two artboards share, away from its ends, moves with the artboard to the right of it.
#[test]
fn rearrange_moves_art_centered_on_an_artboard_edge() {
    let mut s = new_doc(json!({"width": 100, "height": 50, "artboards": 2, "artboardLayout": {"layout": "row", "spacing": 0}}));
    assert_eq!(boards(&s), [Rect::new(0.0, 0.0, 100.0, 50.0), Rect::new(100.0, 0.0, 200.0, 50.0)]);
    let mut line = |x1: f64, y1: f64, x2: f64, y2: f64| {
        NodeId(s.execute("shape.line", &json!({"x1": x1, "y1": y1, "x2": x2, "y2": y2})).unwrap()["id"].as_u64().unwrap())
    };
    let (bottom, right, shared) = (line(10.0, 50.0, 40.0, 50.0), line(200.0, 10.0, 200.0, 40.0), line(100.0, 10.0, 100.0, 40.0));
    // Right to left, artboard 0 moves 100 pt right and artboard 1 moves 100 pt left.
    s.execute("artboard.rearrange", &json!({"layout": "row", "order": "rightToLeft", "spacing": 0, "at": [0, 0]})).unwrap();
    assert_eq!(boards(&s), [Rect::new(100.0, 0.0, 200.0, 50.0), Rect::new(0.0, 0.0, 100.0, 50.0)]);
    let x0 = |id: NodeId| s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().x0;
    assert_eq!((x0(bottom), x0(right), x0(shared)), (110.0, 100.0, 0.0));
}

/// `byColumn: true` is Grid by Column; without `moveArtwork` the art stays; bad values are errors.
#[test]
fn rearrange_aliases_and_rejects_bad_values() {
    let mut s = new_doc(json!({"width": 100, "height": 50, "artboards": 3}));
    let id = s.execute("shape.rectangle", &json!({"x": 130, "y": 10, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("artboard.rearrange", &json!({"byColumn": true, "columns": 2, "spacing": 0, "moveArtwork": false})).unwrap();
    assert_eq!(boards(&s).iter().map(|r| (r.x0, r.y0)).collect::<Vec<_>>(), [(0.0, 0.0), (0.0, 50.0), (100.0, 0.0)]);
    assert_eq!(s.doc().unwrap().doc.node(NodeId(id)).unwrap().geometric_bounds().unwrap().x0, 130.0, "the art stays");
    let before = boards(&s);
    for p in [json!({"layout": "diagonal"}), json!({"order": "upward"}), json!({"layout": 3}), json!({"order": true})] {
        assert!(s.execute("artboard.rearrange", &p).is_err(), "{p}");
    }
    assert_eq!(boards(&s), before, "nothing moved");
}

/// Rearrange All Artboards with the artboards already where it puts them, or with no artboard,
/// records no undo step: the step to redo stays, the document stays unmodified, and the reply is the
/// same.
#[test]
fn rearrange_that_moves_no_artboard_records_no_undo_step() {
    let mut s = new_doc(json!({"width": 100, "height": 50, "artboards": 3}));
    let p = json!({"columns": 2, "spacing": 5});
    let reply = s.execute("artboard.rearrange", &p).unwrap();
    let placed = boards(&s);
    // A rectangle drawn and undone leaves a step to redo, and the document is marked saved.
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    s.doc_mut().unwrap().mark_saved();
    let history = |s: &Session| {
        let st = s.doc().unwrap();
        (st.history.undo.len(), st.history.redo.len(), st.is_dirty())
    };
    let before = history(&s);
    assert_eq!((before.1, before.2), (1, false));
    assert_eq!(s.execute("artboard.rearrange", &p).unwrap(), reply);
    assert_eq!((history(&s), boards(&s)), (before, placed));
    // A file can hold no artboard.
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).artboards.clear();
    s.doc_mut().unwrap().mark_saved();
    let before = history(&s);
    assert_eq!(s.execute("artboard.rearrange", &p).unwrap(), json!({"artboards": 0, "rows": 1, "columns": 1}));
    assert_eq!(history(&s), before);
}

/// Rearrange with `indices` lays out only those artboards, in document order whatever order they
/// are listed in, with the grid's top-left at `at`: their art and guides go along, and the other
/// artboards, their art and their guides stay where they are, all in one undo step.
#[test]
fn rearrange_lays_out_only_the_listed_artboards() {
    let mut s = new_doc(json!({"width": 100, "height": 50, "artboards": 4}));
    let before = boards(&s);
    let art: Vec<NodeId> = before
        .iter()
        .map(|r| {
            NodeId(
                s.execute("shape.rectangle", &json!({"x": r.x0 + 10.0, "y": r.y0 + 10.0, "width": 10, "height": 10})).unwrap()["id"]
                    .as_u64()
                    .unwrap(),
            )
        })
        .collect();
    for i in [0, 1] {
        s.execute("guide.add", &json!({"vertical": true, "pos": before[i].x0 + 5.0, "artboard": i})).unwrap();
    }
    let undo = s.doc().unwrap().history.undo.len();
    let p = json!({"indices": [3, 1], "layout": "row", "spacing": 10, "at": [500, 400]});
    let r = s.execute("artboard.rearrange", &p).unwrap();
    assert_eq!(r, json!({"artboards": 4, "indices": [1, 3], "moved": 2, "rows": 1, "columns": 2}));
    let after = boards(&s);
    assert_eq!((after[0], after[2]), (before[0], before[2]), "the artboards not listed stay");
    assert_eq!((after[1], after[3]), (Rect::new(500.0, 400.0, 600.0, 450.0), Rect::new(610.0, 400.0, 710.0, 450.0)));
    let d = &s.doc().unwrap().doc;
    for (id, r) in art.iter().zip(&after) {
        let b = d.node(*id).unwrap().geometric_bounds().unwrap();
        assert_eq!((b.x0, b.y0), (r.x0 + 10.0, r.y0 + 10.0), "the art is on its artboard");
    }
    let guides: Vec<f64> = d.ruler_guides().iter().map(|g| g.pos).collect();
    assert_eq!(guides, [before[0].x0 + 5.0, 505.0]);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1, "one undo step");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(boards(&s), before);
}

/// Without `at`, the grid of the listed artboards starts at the first one's top-left; one listed
/// artboard is laid out alone; a listed locked artboard stays and keeps its cell; when every listed
/// artboard is locked, nothing moves, no undo step is recorded and `moved` is 0.
#[test]
fn rearrange_of_listed_artboards_starts_at_the_first_and_keeps_locked_ones() {
    let mut s = new_doc(json!({"width": 100, "height": 50, "artboards": 4, "artboardLayout": {"layout": "row", "spacing": 20}}));
    let before = boards(&s);
    // Artboards 1 and 3 in one column, from artboard 1's corner.
    let r = s.execute("artboard.rearrange", &json!({"indices": [1, 3], "layout": "column", "spacing": 10})).unwrap();
    assert_eq!(r["moved"], 1);
    let after = boards(&s);
    assert_eq!(after[1], before[1]);
    assert_eq!(after[3], Rect::new(before[1].x0, before[1].y1 + 10.0, before[1].x1, before[1].y1 + 60.0));
    // One artboard goes to `at`.
    s.execute("artboard.rearrange", &json!({"indices": [2], "at": [-300, -200]})).unwrap();
    assert_eq!(boards(&s)[2], Rect::new(-300.0, -200.0, -200.0, -150.0));
    // Artboard 0 locked keeps its place and its cell: artboard 2 goes to the second cell from 0's.
    s.execute("artboard.setProps", &json!({"index": 0, "locked": true})).unwrap();
    let r = s.execute("artboard.rearrange", &json!({"indices": [0, 2], "layout": "row", "spacing": 5, "at": [1000, 0]})).unwrap();
    assert_eq!(r["moved"], 1);
    assert_eq!((boards(&s)[0], boards(&s)[2]), (before[0], Rect::new(1105.0, 0.0, 1205.0, 50.0)));
    // Every listed artboard locked: nothing moves.
    let placed = boards(&s);
    let undo = s.doc().unwrap().history.undo.len();
    let r = s.execute("artboard.rearrange", &json!({"indices": [0], "at": [3000, 3000]})).unwrap();
    assert_eq!(r, json!({"artboards": 4, "indices": [0], "moved": 0, "rows": 1, "columns": 1}));
    assert_eq!((boards(&s), s.doc().unwrap().history.undo.len()), (placed, undo));
}

/// Rearrange refuses `indices` that are not a non-empty list of artboards, and an `at` that is not
/// [x, y], before anything moves, and leaves the document as it was when `at` would put an
/// artboard past the canvas; a listed index given twice counts once.
#[test]
fn rearrange_refuses_bad_indices_and_at() {
    let mut s = new_doc(json!({"width": 100, "height": 50, "artboards": 3}));
    let before = (boards(&s), s.doc().unwrap().history.undo.len());
    for (p, msg) in [
        (json!({"indices": []}), "invalid parameters for `artboard.rearrange`: `indices` must be a non-empty list of artboard indices"),
        (json!({"indices": 1}), "invalid parameters for `artboard.rearrange`: `indices` must be a list of artboard indices"),
        (json!({"indices": [1.5]}), "invalid parameters for `artboard.rearrange`: `indices` must contain whole numbers"),
        (json!({"indices": [-1]}), "invalid parameters for `artboard.rearrange`: `indices` must contain whole numbers"),
        (json!({"indices": ["1"]}), "invalid parameters for `artboard.rearrange`: `indices` must contain whole numbers"),
        (json!({"indices": [0, 3]}), "no such artboard"),
        (json!({"indices": [0, 1], "at": [1]}), "invalid parameters for `artboard.rearrange`: `at` must be [x, y]"),
        (json!({"indices": [0, 1], "at": "0,0"}), "invalid parameters for `artboard.rearrange`: `at` must be [x, y]"),
        (json!({"at": [0, "1"]}), "invalid parameters for `artboard.rearrange`: `at` must be [x, y]"),
        (json!({"indices": [0], "at": [1e20, 0]}), crate::ARTBOARD_OFF_DRAWING_AREA_ERR),
        (json!({"at": [0, -4.000001e6]}), crate::ARTBOARD_OFF_DRAWING_AREA_ERR),
    ] {
        let err = s.execute("artboard.rearrange", &p).unwrap_err().to_string();
        assert_eq!(err, msg, "{p}");
        assert_eq!((boards(&s), s.doc().unwrap().history.undo.len()), before, "{p}");
    }
    let r = s.execute("artboard.rearrange", &json!({"indices": [2, 2], "at": [0, 500]})).unwrap();
    assert_eq!((r["indices"].clone(), boards(&s)[2]), (json!([2]), Rect::new(0.0, 500.0, 100.0, 550.0)));
}

/// A session whose New Document profiles are in a fresh folder for test `name` (not made yet),
/// inside the returned temporary folder, which is removed when dropped, also when the test fails.
fn with_profiles(name: &str) -> (Session, std::path::PathBuf, vectorcraft_testkit::TempDir) {
    let root = vectorcraft_testkit::TempDir::new(&format!("newdoc-profiles-{name}"));
    let dir = root.join(format!("vc-newdoc-profiles-{name}"));
    let mut s = Session::new();
    s.attach_new_doc_profiles(dir.clone());
    (s, dir, root)
}

fn swatch_names(s: &Session) -> Vec<String> {
    s.doc().unwrap().doc.swatches.iter().map(|w| w.name.clone()).collect()
}

/// Edit the Print profile: Brand Red, the Brand Box style, the Badge and Logo symbols (Logo's art an
/// embedded image) and an image left on its layer, saved.
fn edit_print_profile(s: &mut Session, dir: &std::path::Path) {
    // Edit writes the shipped profile and opens it.
    s.execute("file.newProfiles.edit", &json!({"name": "print"})).unwrap();
    assert!(dir.join("Print.vectorcraft").is_file());
    assert_eq!(s.doc().unwrap().doc.color_mode, ColorMode::Cmyk);
    s.execute("swatch.new", &json!({"name": "Brand Red", "color": "#cc2200"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    s.execute("graphicStyle.new", &json!({"name": "Brand Box"})).unwrap();
    s.execute("symbol.new", &json!({"name": "Badge"})).unwrap();
    // One embedded image becomes a symbol's art, another stays on the profile's layer.
    let png = |rgb: [u8; 3]| {
        let mut out = vec![];
        {
            let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(4, 4, image::Rgba([rgb[0], rgb[1], rgb[2], 255]))).into();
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
        vectorcraft_format::base64_encode(&out)
    };
    s.execute("file.place", &json!({"name": "red.png", "dataBase64": png([255, 0, 0]), "link": false})).unwrap();
    s.execute("symbol.new", &json!({"name": "Logo"})).unwrap();
    s.execute("file.place", &json!({"name": "blue.png", "dataBase64": png([0, 0, 255]), "link": false})).unwrap();
    assert_eq!(s.doc().unwrap().doc.images.len(), 2);
    s.execute("document.save", &json!({})).unwrap();
    assert_eq!(s.execute("file.newProfiles", &json!({})).unwrap()["profiles"][2]["customized"], true);
}

#[test]
fn an_edited_profile_starts_the_documents_of_its_category() {
    let (mut s, dir, _root) = with_profiles("edited");
    let listed = s.execute("file.newProfiles", &json!({})).unwrap();
    let names: Vec<&str> = listed["profiles"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Mobile", "Web", "Print", "Film & Video", "Art & Illustration", "Branding", "Social"]);
    assert!(listed["profiles"].as_array().unwrap().iter().all(|p| p["customized"] == false), "{listed}");
    edit_print_profile(&mut s, &dir);

    let r = s.execute("file.new", &json!({"preset": "A4"})).unwrap();
    assert_eq!(r["profile"], "Print", "{r}");
    assert!(swatch_names(&s).contains(&"Brand Red".to_string()));
    let d = &s.doc().unwrap().doc;
    assert!(d.graphic_styles.iter().any(|g| g.name == "Brand Box"));
    let badge = d.symbols.iter().find(|y| y.name == "Badge").expect("the profile's symbol");
    assert!(d.symbols.iter().any(|y| y.name == "Logo"));
    assert_eq!(d.images.len(), 1, "only the symbol's image comes along");
    // The profile's art stays behind: one empty layer, with an id the symbol's art doesn't use.
    assert_eq!(d.layers.len(), 1);
    assert!(d.layers[0].children().is_none_or(Vec::is_empty));
    let mut symbol_ids = vec![];
    badge.art.walk(&mut |n| symbol_ids.push(n.id));
    assert!(!symbol_ids.contains(&d.layers[0].id), "{symbol_ids:?}");
    assert_eq!(d.artboards[0].rect.width().round(), 595.0);
    let red = d.swatches.iter().find(|w| w.name == "Brand Red").cloned().unwrap();
    assert!(matches!(red.paint, vectorcraft_color::Paint::Solid { color: vectorcraft_color::Color::Cmyk { .. }, .. }), "{:?}", red.paint);
    // In RGB the profile's colors are converted, as Document Color Mode converts them.
    s.execute("file.new", &json!({"preset": "A4", "colorMode": "rgb"})).unwrap();
    let red = s.doc().unwrap().doc.swatches.iter().find(|w| w.name == "Brand Red").cloned().expect("converted, not dropped");
    assert!(matches!(red.paint, vectorcraft_color::Paint::Solid { color: vectorcraft_color::Color::Rgb { .. }, .. }), "{:?}", red.paint);
}

#[test]
fn a_legacy_profile_uses_process_defaults_and_keeps_custom_styles() {
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, ColorMode, DEFAULT_GRAPHIC_STYLE, Document, Node, Symbol, pattern::PatternDef};
    let mut profile = Document::new(100.0, 100.0);
    profile.color_mode = ColorMode::Cmyk;
    let settings = crate::cmd::newdoc::DocSettings { color_mode: ColorMode::Cmyk, ..Default::default() };
    let index = profile.graphic_style_index(DEFAULT_GRAPHIC_STYLE).unwrap();
    let mut path =
        Node::path(profile.alloc_id(), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 12.0, 12.0)), Appearance::default_art());
    path.extras_mut().graphic_style = Some(profile.graphic_styles[index].id);
    profile.symbols.push(Symbol { name: "Linked".into(), art: Arc::new(path.clone()), dynamic: false });
    path.id = profile.alloc_id();
    let edited = Paint::solid(Color::rgb8(240, 140, 90));
    path.appearance.set_fill(edited.clone());
    profile.symbols.push(Symbol { name: "Edited".into(), art: Arc::new(path), dynamic: false });
    let pattern_art = [0, 1]
        .into_iter()
        .map(|i| {
            let mut node = (*profile.symbols[i].art).clone();
            node.id = profile.alloc_id();
            Arc::new(node)
        })
        .collect();
    profile.patterns.push(PatternDef::new("Profile Pattern", pattern_art));
    let base = settings.document_from_profile(profile.clone());
    let expected = Appearance::default_art_for_mode(ColorMode::Cmyk);
    assert_eq!(base.graphic_styles[index].appearance, expected);
    assert_eq!(*base.symbols[0].art.appearance, expected);
    assert_eq!(base.symbols[0].art.extras().graphic_style, Some(base.graphic_styles[index].id));
    assert_eq!(base.symbols[1].art.appearance.fill_paint(), edited);
    let art = &base.patterns[0].art;
    assert_eq!(*art[0].appearance, expected);
    assert_eq!(art[0].extras().graphic_style, Some(base.graphic_styles[index].id));
    assert_eq!(art[1].appearance.fill_paint(), edited);
    let mut rgb_profile = base;
    rgb_profile.color_mode = ColorMode::Rgb;
    let rgb_settings = crate::cmd::newdoc::DocSettings { color_mode: ColorMode::Rgb, ..Default::default() };
    let rgb = rgb_settings.document_from_profile(rgb_profile);
    assert_eq!(rgb.graphic_styles[index].appearance, Appearance::default_art());
    profile.graphic_styles[index].appearance.stroke_mut().unwrap().width = 3.0;
    let expected = profile.graphic_styles[index].clone();
    let customized = settings.document_from_profile(profile);
    assert_eq!(customized.graphic_styles[index], expected);
}

#[test]
fn only_inherited_profile_text_keeps_its_implicit_normal_fill() {
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{CharStyle, ColorMode, Document, Node, NodeKind, Symbol, TextObject};
    let settings = crate::cmd::newdoc::DocSettings { color_mode: ColorMode::Cmyk, ..Default::default() };
    let black = Color::cmyk(0.0, 0.0, 0.0, 1.0);
    for (fill, normal) in [(Color::rgb8(200, 50, 20), Some(black)), (Color::BLACK, None)] {
        let mut profile = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
        let style = CharStyle { fill: Paint::solid(fill), ..Default::default() };
        let text = TextObject::point(craft_geom::Point::ZERO, "Symbol text", style);
        let art = Arc::new(Node::new(profile.alloc_id(), NodeKind::Text(Box::new(text))));
        profile.symbols.push(Symbol { name: "Text".into(), art, dynamic: false });
        let doc = settings.document_from_profile(profile);
        assert_eq!(doc.normal_char_default_color, normal, "retained text fill {fill:?}");
        let NodeKind::Text(text) = &doc.symbols[0].art.kind else { panic!("expected text") };
        assert_eq!(text.runs[0].style.fill, Paint::solid(fill));
    }
}

#[test]
fn a_new_document_resets_a_changed_stroke_weight() {
    use vectorcraft_color::{Color, Paint};
    let mut s = new_doc(json!({"colorMode": "rgb"}));
    s.execute("stroke.set", &json!({"weight": 3})).unwrap();
    s.execute("file.new", &json!({"colorMode": "cmyk"})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 60, "height": 60})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(look(&s, id), (Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0)), Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)), Some(1.0)));
}

/// Choosing the shipped colors by hand is a choice like any other: the new document's own color
/// mode decides what new art starts with.
#[test]
fn a_new_document_resets_an_explicit_choice_of_the_shipped_rgb_paints() {
    use vectorcraft_color::{Color, Paint};
    let mut s = new_doc(json!({"colorMode": "rgb"}));
    let rgb = vectorcraft_tools::PaintDefaults::default();
    let (white, black) = (Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0)), Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)));
    s.execute("paint.setFill", &json!({"color": "#ffffff", "keepModel": true})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#000000", "keepModel": true})).unwrap();
    s.execute("file.new", &json!({"colorMode": "cmyk"})).unwrap();
    assert_eq!((&s.paint.fill, &s.paint.stroke), (&white, &black));
    let rect = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 60, "height": 60})).unwrap();
    assert_eq!(look(&s, rect["id"].as_u64().unwrap()), (white, black, Some(1.0)));
    s.execute("paint.default", &json!({})).unwrap();
    s.execute("file.new", &json!({"colorMode": "rgb"})).unwrap();
    assert_eq!(s.paint, rgb, "Default Fill and Stroke of a CMYK document does not carry its colors into an RGB one");
}

/// The whole look of new art, chosen as a graphic style with nothing selected or inherited from the
/// last selection, stays out of a new document.
#[test]
fn a_new_document_resets_styles_effects_transparency_and_stroke_options() {
    use vectorcraft_color::{BlendMode, Color, Paint};
    let print = (Color::cmyk(0.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
    for (mode, (white, black)) in [("rgb", (Color::WHITE, Color::BLACK)), ("cmyk", print)] {
        for inherited in [false, true] {
            let mut s = new_doc(json!({}));
            let mut run = |cmd: &str, p: Value| s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd}: {e}"));
            run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40}));
            run("paint.setFill", json!({"color": "#ff0000"}));
            run("paint.setStroke", json!({"color": "#0000ff"}));
            run("stroke.set", json!({"weight": 5, "cap": "round", "dash": [4, 2]}));
            run("effect.apply", json!({"effect": "stylize.dropShadow"}));
            run("transparency.set", json!({"opacity": 50, "blend": "multiply"}));
            run("graphicStyle.new", json!({"name": "Shadowed"}));
            if inherited {
                run("appearance.setNewArtBasic", json!({"on": false}));
            } else {
                run("select.none", json!({}));
            }
            run("graphicStyle.apply", json!({"name": "Shadowed"}));
            let context = format!("{mode}, inherited: {inherited}");
            assert_eq!((s.paint.style.as_deref(), s.paint.inherited), (Some("Shadowed"), inherited), "{context}");
            assert_eq!((s.paint.opacity, s.paint.blend), (0.5, BlendMode::Multiply), "{context}");

            s.execute("file.new", &json!({"colorMode": mode})).unwrap();
            let (fill, stroke) = (Paint::solid(white), Paint::solid(black));
            let starting = vectorcraft_tools::PaintDefaults { fill: fill.clone(), stroke: stroke.clone(), ..Default::default() };
            assert_eq!(s.paint, starting, "{context}");
            let id = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 60, "height": 60})).unwrap()["id"].as_u64().unwrap();
            assert_eq!(look(&s, id), (fill, stroke, Some(1.0)), "{context}");
            let n = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap();
            assert!(n.appearance.effects.is_empty() && n.extras().graphic_style.is_none(), "{context}");
            assert_eq!((n.opacity, n.blend), (1.0, BlendMode::Normal), "{context}");
            let line = n.appearance.stroke().unwrap();
            assert_eq!((line.cap, line.dash.is_none()), (vectorcraft_doc::LineCap::Butt, true), "{context}");
        }
    }
}

/// New from Template makes a new document too, with the look its own Default Graphic Style gives.
/// Opening a file, the template included, and New Document from State keep the current look.
#[test]
fn new_from_template_resets_new_art_and_opening_a_file_keeps_it() {
    use vectorcraft_color::Paint;
    let mut s = new_doc(json!({}));
    let shipped = s.execute("document.serialize", &json!({"format": "template"})).unwrap()["dataBase64"].clone();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#ff0000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 0.25})).unwrap();
    s.execute("graphicStyle.redefine", &json!({"name": "Default Graphic Style"})).unwrap();
    let red = s.paint.stroke.clone();
    let redefined = s.execute("document.serialize", &json!({"format": "template"})).unwrap()["dataBase64"].clone();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 4})).unwrap();
    let chosen = s.paint.clone();
    // A document made from a history state goes on with the work of that state.
    s.execute("edit.newDocumentFromState", &json!({})).unwrap();
    assert_eq!(s.paint, chosen, "a history state keeps the look");

    let file = |data: &Value| json!({"name": "look.vctemplate", "dataBase64": data});
    for data in [&shipped, &redefined] {
        s.execute("document.open", &file(data)).unwrap();
        assert_eq!(s.paint, chosen, "opening a file keeps the look");
    }
    s.execute("file.newFromTemplate", &file(&redefined)).unwrap();
    assert_eq!((&s.paint.fill, &s.paint.stroke, s.paint.stroke_width), (&Paint::None, &red, 0.25));
    s.execute("file.newFromTemplate", &file(&shipped)).unwrap();
    assert_eq!(s.paint, vectorcraft_tools::PaintDefaults::default());
    // A template that does not read makes no document, so the look stays.
    s.paint = chosen.clone();
    assert!(s.execute("file.newFromTemplate", &json!({"name": "look.vctemplate", "dataBase64": "AAAA"})).is_err());
    assert_eq!(s.paint, chosen);
}

/// The look belongs to the app: going back to an older document neither brings back the look it was
/// left with nor a pattern taken out of it. The default look takes that document's color mode.
#[test]
fn a_new_document_resets_a_pattern_fill_and_going_back_does_not_bring_it_back() {
    use vectorcraft_color::{Color, Paint};
    let mut s = new_doc(json!({"colorMode": "rgb"}));
    let white = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0));
    s.execute("swatch.library.add", &json!({"library": "geometric-patterns", "names": ["Polka Dots"], "apply": "fill"})).unwrap();
    assert!(matches!(&s.paint.fill, Paint::Pattern { pattern, .. } if pattern == "Polka Dots"));
    s.execute("file.new", &json!({"colorMode": "cmyk"})).unwrap();
    assert_eq!(s.paint.fill, white, "not the paint kept behind the pattern");
    assert!(s.set_active(0));
    assert_eq!(s.paint, vectorcraft_tools::PaintDefaults::default());
}

#[test]
fn the_normal_character_style_starts_with_process_black_unless_its_fill_was_chosen() {
    use vectorcraft_color::{Color, Paint};
    let mut s = new_doc(json!({"colorMode": "cmyk"}));
    let black = Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    let rgb_black = Paint::solid(Color::BLACK);
    let made = s.execute("text.create", &json!({"x": 20, "y": 40, "text": "Print"})).unwrap();
    assert_eq!(first_run(&s, &made["id"]).fill, black);
    s.execute("charStyle.setAttrs", &json!({"name": "[Normal Character Style]", "attrs": {"size": 18}})).unwrap();
    let made = s.execute("text.create", &json!({"x": 20, "y": 80, "text": "Size"})).unwrap();
    let st = first_run(&s, &made["id"]);
    assert_eq!((st.fill, st.size), (black.clone(), 18.0));
    let made = s.execute("text.create", &json!({"x": 20, "y": 120, "text": "RGB", "color": "#000000", "keepModel": true})).unwrap();
    assert_eq!(first_run(&s, &made["id"]).fill, rgb_black);
    s.execute("charStyle.redefine", &json!({"name": "[Normal Character Style]", "id": made["id"]})).unwrap();
    let made = s.execute("text.create", &json!({"x": 20, "y": 160, "text": "Chosen RGB"})).unwrap();
    assert_eq!(first_run(&s, &made["id"]).fill, rgb_black);
    s.execute("paint.default", &json!({})).unwrap();
    assert_eq!(first_run(&s, &made["id"]).fill, black);
    s.execute("file.new", &json!({"colorMode": "rgb"})).unwrap();
    let made = s.execute("text.create", &json!({"x": 20, "y": 40, "text": "Screen"})).unwrap();
    assert_eq!(first_run(&s, &made["id"]).fill, rgb_black);
}

#[test]
fn legacy_print_documents_keep_their_original_normal_character_baseline() {
    use vectorcraft_color::{Color, Paint};
    let mut s = Session::new();
    let legacy = vectorcraft_doc::Document::new_with_mode(200.0, 200.0, ColorMode::Cmyk);
    let reopened = vectorcraft_format::load(&vectorcraft_format::save_file(&legacy)).unwrap();
    s.add_document(reopened, None);
    let inherited = s.execute("text.create", &json!({"x": 20, "y": 40, "text": "Normal"})).unwrap()["id"].clone();
    assert_eq!(first_run(&s, &inherited).fill, Paint::solid(Color::BLACK));
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    s.execute("charStyle.setAttrs", &json!({"name": "[Normal Character Style]", "attrs": {"fill": cyan}})).unwrap();
    assert_eq!(first_run(&s, &inherited).fill, cyan);
    s.execute("charStyle.setAttrs", &json!({"name": "[Normal Character Style]", "attrs": {}})).unwrap();
    assert_eq!(first_run(&s, &inherited).fill, Paint::solid(Color::BLACK));

    s.execute("file.new", &json!({"colorMode": "cmyk"})).unwrap();
    let reopened = vectorcraft_format::load(&vectorcraft_format::save_file(&s.doc().unwrap().doc)).unwrap();
    s.add_document(reopened, None);
    let made = s.execute("text.create", &json!({"x": 20, "y": 40, "text": "Print"})).unwrap();
    assert_eq!(first_run(&s, &made["id"]).fill, Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)));
}

#[test]
fn normal_style_baseline_follows_mode_conversion_only_when_art_is_converted() {
    use vectorcraft_color::cms::Model;
    use vectorcraft_color::{Color, Paint};
    for convert in [false, true] {
        let mut s = new_doc(json!({"colorMode": "rgb"}));
        let id = s.execute("text.create", &json!({"x": 20, "y": 40, "text": "Normal"})).unwrap()["id"].clone();
        let cms = crate::cmd::colormgmt::doc_cms(&s.doc().unwrap().doc);
        let expected =
            if convert { Paint::solid(cms.convert(&Color::BLACK, Model::Cmyk, cms.settings().intent)) } else { Paint::solid(Color::BLACK) };
        s.execute("file.documentColorMode", &json!({"mode": "cmyk", "convert": convert})).unwrap();
        assert_eq!(first_run(&s, &id).fill, expected);
        let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        s.execute("charStyle.setAttrs", &json!({"name": "[Normal Character Style]", "attrs": {"fill": cyan}})).unwrap();
        assert_eq!(first_run(&s, &id).fill, cyan);
        s.execute("charStyle.setAttrs", &json!({"name": "[Normal Character Style]", "attrs": {}})).unwrap();
        assert_eq!(first_run(&s, &id).fill, expected);
    }
}

#[test]
fn a_legacy_profile_keeps_the_normal_baseline_of_its_symbol_text() {
    use vectorcraft_color::{Color, Paint};
    let mut s = Session::new();
    let legacy = vectorcraft_doc::Document::new_with_mode(200.0, 200.0, ColorMode::Cmyk);
    s.add_document(legacy, None);
    s.execute("text.create", &json!({"x": 20, "y": 40, "text": "Symbol"})).unwrap();
    s.execute("symbol.new", &json!({"name": "Text Symbol"})).unwrap();
    let profile = (*s.doc().unwrap().doc).clone();
    let settings = crate::cmd::newdoc::DocSettings { color_mode: ColorMode::Cmyk, ..Default::default() };
    let new = settings.document_from_profile(profile);
    s.add_document(new, None);
    let made = s.execute("text.create", &json!({"x": 20, "y": 80, "text": "New from profile"})).unwrap();
    assert_eq!(first_run(&s, &made["id"]).fill, Paint::solid(Color::BLACK), "new type uses the customized profile baseline too");
    let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
    s.execute("charStyle.setAttrs", &json!({"name": "[Normal Character Style]", "attrs": {"fill": cyan}})).unwrap();
    let symbol = s.doc().unwrap().doc.symbols.iter().find(|symbol| symbol.name == "Text Symbol").unwrap();
    let mut fills = Vec::new();
    symbol.art.walk(&mut |node| {
        if let vectorcraft_doc::NodeKind::Text(text) = &node.kind {
            fills.extend(text.runs.iter().map(|run| run.style.fill.clone()));
        }
    });
    assert!(!fills.is_empty());
    assert!(fills.iter().all(|fill| fill == &cyan));
    assert_eq!(first_run(&s, &made["id"]).fill, cyan);
}

#[test]
fn normal_style_redefinition_and_clear_overrides_share_the_document_default_color() {
    use vectorcraft_color::{Color, Paint};
    for (mode, black) in [("cmyk", Color::cmyk(0.0, 0.0, 0.0, 1.0)), ("rgb", Color::BLACK)] {
        let mut s = new_doc(json!({"colorMode": mode}));
        let inherited = s.execute("text.create", &json!({"x": 20, "y": 40, "text": "Normal"})).unwrap()["id"].clone();
        let explicit =
            s.execute("text.create", &json!({"x": 20, "y": 80, "text": "Override", "color": "#00ff00", "keepModel": true})).unwrap()["id"].clone();
        let green = Paint::solid(Color::rgb8(0, 255, 0));
        let own = Paint::solid(black);
        let cyan = Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0));
        assert_eq!(first_run(&s, &inherited).fill, own);
        s.execute("charStyle.setAttrs", &json!({"name": "[Normal Character Style]", "attrs": {"fill": cyan}})).unwrap();
        assert_eq!(first_run(&s, &inherited).fill, cyan);
        assert_eq!(first_run(&s, &explicit).fill, green);
        s.execute("charStyle.setAttrs", &json!({"name": "[Normal Character Style]", "attrs": {}})).unwrap();
        assert_eq!(first_run(&s, &inherited).fill, own);
        assert_eq!(first_run(&s, &explicit).fill, green);
        s.execute("charStyle.apply", &json!({"name": "[Normal Character Style]", "id": explicit, "clearOverrides": true})).unwrap();
        assert_eq!(first_run(&s, &explicit).fill, own);
    }
}

#[test]
fn a_redefined_default_graphic_style_in_a_profile_is_the_default_fill_and_stroke() {
    use vectorcraft_color::{Color, Paint};
    let (mut s, _, _root) = with_profiles("default-style");
    // The Print profile's Default Graphic Style becomes no fill and a 0.25 pt red stroke.
    s.execute("file.newProfiles.edit", &json!({"name": "Print"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#ff0000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 0.25})).unwrap();
    s.execute("graphicStyle.redefine", &json!({"name": "Default Graphic Style"})).unwrap();
    s.execute("document.save", &json!({})).unwrap();
    let style = s.doc().unwrap().doc.graphic_styles[0].clone();
    let red = style.appearance.stroke_paint();
    assert!(matches!(red, Paint::Solid { .. }), "{red:?}");
    assert_eq!(style.appearance.stroke().map(|st| st.width), Some(0.25), "{style:?}");
    // The Mobile profile is saved as shipped.
    s.execute("file.newProfiles.edit", &json!({"name": "Mobile"})).unwrap();
    s.execute("document.save", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();

    // A document from the Print profile starts with the style's fill, stroke and weight, and its art takes them.
    s.execute("file.new", &json!({"profile": "Print", "colorMode": "cmyk"})).unwrap();
    assert_eq!((s.paint.fill.clone(), s.paint.stroke.clone(), s.paint.stroke_width), (Paint::None, red.clone(), 0.25));
    let id = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 60, "height": 60})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(look(&s, id), (Paint::None, red.clone(), Some(0.25)));
    // Default Fill and Stroke gives the selection and the defaults that look again, as one undo step.
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 3})).unwrap();
    let steps = s.doc().unwrap().history.undo.len();
    s.execute("paint.default", &json!({})).unwrap();
    assert_eq!(look(&s, id), (Paint::None, red.clone(), Some(0.25)));
    assert_eq!((s.paint.fill.clone(), s.paint.stroke_width), (Paint::None, 0.25));
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1);
    // Nothing to change: no undo step.
    let step = s.doc().unwrap().history.step();
    s.execute("paint.default", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().history.step(), step);
    // The new art is not linked to the style.
    assert!(s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().extras().graphic_style.is_none());

    // A profile with the shipped style, here converted to CMYK, starts with white and 1 pt black,
    // whatever fill the user chose.
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#00ff00", "keepModel": true})).unwrap();
    s.execute("file.new", &json!({"profile": "Mobile", "colorMode": "cmyk"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.color_mode, ColorMode::Cmyk);
    let (white, black) = (Color::cmyk(0.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 0.0, 0.0, 1.0));
    assert_eq!((&s.paint.fill, &s.paint.stroke, s.paint.stroke_width), (&Paint::solid(white), &Paint::solid(black), 1.0));
    // So does a document without a profile.
    s.execute("paint.setFill", &json!({"color": "#00ff00", "keepModel": true})).unwrap();
    s.execute("file.new", &json!({})).unwrap();
    assert_eq!(s.paint, vectorcraft_tools::PaintDefaults::default());
}

#[test]
fn the_profile_follows_the_preset_access_and_reset() {
    let (mut s, dir, _root) = with_profiles("choice");
    edit_print_profile(&mut s, &dir);
    // A request that may not read the folder gets the defaults, and the reason; edit is refused
    // before anything is written.
    let elsewhere = dir.with_extension("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let roots = crate::file_access::AutomationRoots::new(&[elsewhere.as_path()], &[dir.as_path()]).unwrap().unwrap();
    let r = crate::file_access::confine(Some(&roots), || s.execute("file.new", &json!({"preset": "A4"}))).unwrap();
    assert!(r.get("profile").is_none() && r["profileError"]["profile"] == "Print", "{r}");
    // The reason does not say where the folder is.
    let reason = r["profileError"]["reason"].as_str().unwrap_or_default();
    let folder = dir.file_name().unwrap().to_string_lossy().to_string();
    assert!(!reason.is_empty() && !reason.contains(&folder), "{reason}");
    assert!(!swatch_names(&s).contains(&"Brand Red".to_string()));
    // Nothing tells such a request which profiles have files.
    let r = crate::file_access::confine(Some(&roots), || s.execute("file.new", &json!({"preset": "Web 1920×1080"}))).unwrap();
    assert_eq!(r["profileError"]["profile"], "Web", "{r}");
    let listed = crate::file_access::confine(Some(&roots), || s.execute("file.newProfiles", &json!({}))).unwrap();
    assert!(listed["profiles"].as_array().unwrap().iter().all(|p| p.get("customized").is_none() && p.get("path").is_none()), "{listed}");
    assert!(crate::file_access::confine(Some(&roots), || s.execute("file.newProfiles.edit", &json!({"name": "Web"}))).is_err());
    assert!(!dir.join("Web.vectorcraft").exists());
    let _ = std::fs::remove_dir_all(&elsewhere);
    // A saved preset made from a Print preset keeps the profile.
    s.execute("file.newPresets.save", &json!({"name": "Zine", "preset": "A5"})).unwrap();
    assert_eq!(presets(&mut s, "Saved")[0]["profile"], "Print");
    assert_eq!(s.execute("file.new", &json!({"preset": "Zine"})).unwrap()["profile"], "Print");

    // Other categories, no preset and `profile: null` start with the defaults.
    for p in [json!({"preset": "Web 1920×1080"}), json!({}), json!({"preset": "A4", "profile": null})] {
        let r = s.execute("file.new", &p).unwrap();
        assert!(r.get("profile").is_none() && !swatch_names(&s).contains(&"Brand Red".to_string()), "{p}: {r}");
    }
    // `profile` picks one for any settings.
    assert_eq!(s.execute("file.new", &json!({"width": 300, "height": 300, "profile": "PRINT"})).unwrap()["profile"], "Print");

    // Reset deletes the file, once; the shipped profile applies again.
    assert_eq!(s.execute("file.newProfiles.reset", &json!({"name": "Print"})).unwrap(), json!({"name": "Print", "reset": true}));
    assert_eq!(s.execute("file.newProfiles.reset", &json!({"name": "Print"})).unwrap(), json!({"name": "Print", "reset": false}));
    let r = s.execute("file.new", &json!({"preset": "A4"})).unwrap();
    assert!(r.get("profile").is_none() && !swatch_names(&s).contains(&"Brand Red".to_string()), "{r}");
}

/// The first run's style of text object `id`.
fn first_run(s: &Session, id: &Value) -> vectorcraft_doc::CharStyle {
    let n = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(id.as_u64().unwrap())).cloned().unwrap();
    let vectorcraft_doc::NodeKind::Text(t) = &n.kind else { panic!("not type: {n:?}") };
    t.runs[0].style.clone()
}

#[test]
fn a_profiles_normal_character_style_is_the_default_font() {
    let (mut s, _, _root) = with_profiles("default-font");
    // The Print profile's [Normal Character Style] becomes Source Serif 4 Regular at 9 pt.
    s.execute("file.newProfiles.edit", &json!({"name": "Print"})).unwrap();
    let attrs = json!({"font_family": "Source Serif 4", "font_style": "Regular", "size": 9, "charAlign": "emBoxBottom"});
    s.execute("charStyle.setAttrs", &json!({"name": "[Normal Character Style]", "attrs": attrs})).unwrap();
    s.execute("document.save", &json!({})).unwrap();

    // New type in a document from the profile takes the font, size and Character Alignment.
    s.execute("file.new", &json!({"preset": "A4"})).unwrap();
    let made = s.execute("text.create", &json!({"x": 20, "y": 40, "text": "Serif"})).unwrap();
    assert!(made.get("warning").is_none(), "{made}");
    let st = first_run(&s, &made["id"]);
    assert_eq!((st.font_family.as_str(), st.font_style.as_str(), st.size), ("Source Serif 4", "Regular", 9.0));
    assert_eq!(st.char_align, vectorcraft_doc::CharAlign::EmBoxBottom);
    // A font, size or Character Alignment given to the command still wins.
    let made = s
        .execute("text.create", &json!({"x": 20, "y": 80, "text": "Sans", "font": "Source Sans 3", "size": 14, "charAlign": "romanBaseline"}))
        .unwrap();
    let st = first_run(&s, &made["id"]);
    assert_eq!((st.font_family.as_str(), st.size, st.char_align), ("Source Sans 3", 14.0, vectorcraft_doc::CharAlign::RomanBaseline));
    // A family given alone starts in Regular, not the style's Bold, and without its axis settings.
    let attrs = json!({"font_style": "Bold", "fontAxes": {"wght": 700}});
    s.execute("charStyle.setAttrs", &json!({"name": "[Normal Character Style]", "attrs": attrs})).unwrap();
    let made = s.execute("text.create", &json!({"x": 20, "y": 120, "text": "Inter", "font": "Inter"})).unwrap();
    let st = first_run(&s, &made["id"]);
    assert_eq!((st.font_family.as_str(), st.font_style.as_str()), ("Inter", "Regular"));
    assert!(st.font_axes.is_empty(), "{:?}", st.font_axes);
    // A font of the style that isn't available is reported, as one given to the command is.
    s.execute("charStyle.setAttrs", &json!({"name": "[Normal Character Style]", "attrs": {"font_family": "No Such Family 7498"}})).unwrap();
    let made = s.execute("text.create", &json!({"x": 20, "y": 160, "text": "Missing"})).unwrap();
    assert!(made["warning"].as_str().is_some_and(|w| w.contains("No Such Family 7498")), "{made}");

    // A document from a profile left as shipped starts type in the default font and size.
    s.execute("file.new", &json!({"profile": "Web"})).unwrap();
    let made = s.execute("text.create", &json!({"x": 20, "y": 40, "text": "Default"})).unwrap();
    let st = first_run(&s, &made["id"]);
    let default = vectorcraft_doc::CharStyle::default();
    assert_eq!((st.font_family, st.size), (default.font_family, default.size));
}

#[test]
fn an_open_document_takes_another_profiles_default_fill_stroke_and_font() {
    use vectorcraft_color::Paint;
    let (mut s, _, _root) = with_profiles("apply-defaults");
    const GLOW: &str = r#"<filter id="Glow7653"><feOffset dx="3" dy="3"/></filter>"#;
    // The CMYK Print profile: no fill and a 0.25 pt stroke of the global swatch Laser Red, with
    // the SVG filter Glow7653, and red type in Source Serif 4 at 9 pt.
    s.execute("file.newProfiles.edit", &json!({"name": "Print"})).unwrap();
    s.execute("swatch.new", &json!({"name": "Laser Red", "color": "#ff0000", "global": true})).unwrap();
    s.execute("svgFilter.define", &json!({"xml": GLOW})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"swatch": "Laser Red"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 0.25})).unwrap();
    s.execute("svgFilter.apply", &json!({"name": "Glow7653"})).unwrap();
    s.execute("graphicStyle.redefine", &json!({"name": "Default Graphic Style"})).unwrap();
    let serif =
        s.execute("text.create", &json!({"x": 10, "y": 80, "text": "Serif", "font": "Source Serif 4", "size": 9, "color": "#ff0000"})).unwrap();
    s.execute("charStyle.redefine", &json!({"name": "[Normal Character Style]", "id": serif["id"]})).unwrap();
    s.execute("document.save", &json!({})).unwrap();

    // An RGB document made without a profile, with another filter named Glow7653, type in the
    // default font and a rectangle linked to its Default Graphic Style.
    s.execute("file.new", &json!({"colorMode": "rgb"})).unwrap();
    s.execute("svgFilter.define", &json!({"xml": r#"<filter id="Glow7653"><feOffset dx="9" dy="9"/></filter>"#})).unwrap();
    let before = s.execute("text.create", &json!({"x": 20, "y": 40, "text": "Before"})).unwrap();
    let linked = s.execute("shape.rectangle", &json!({"x": 20, "y": 80, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
    s.execute("graphicStyle.apply", &json!({"name": "Default Graphic Style"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    let default_font = first_run(&s, &before["id"]);

    let steps = s.doc().unwrap().history.undo.len();
    let r = s.execute("file.newProfiles.applyDefaults", &json!({"name": "print"})).unwrap();
    assert_eq!((r["name"].clone(), r["changed"].clone()), (json!("Print"), json!(true)), "{r}");
    assert_eq!(s.doc().unwrap().history.undo.len(), steps + 1, "one undo step");
    // The swatch comes along, in the document's color mode, and the style paints with it.
    let d = &s.doc().unwrap().doc;
    let red = d.swatches.iter().find(|w| w.name == "Laser Red").cloned().expect("the style's swatch");
    assert!(matches!(red.paint, Paint::Solid { color: vectorcraft_color::Color::Rgb { .. }, .. }), "{:?}", red.paint);
    let stroke = s.paint.stroke.clone();
    assert!(matches!(&stroke, Paint::Solid { swatch: Some(w), .. } if w == "Laser Red"), "{stroke:?}");
    // The profile's filter keeps its definition under a free name; the document's keeps its own.
    let style = d.graphic_style("Default Graphic Style").cloned().unwrap();
    let filter = style.appearance.effects.iter().find(|e| e.id == "svg.filter").cloned().expect("the style's filter");
    assert_ne!(filter.params["name"], "Glow7653", "{filter:?}");
    assert!(filter.params["xml"].as_str().is_some_and(|x| x.contains("dx=\"3\"")), "{filter:?}");
    assert!(d.svg_filters.iter().any(|f| f.name == "Glow7653" && f.xml.contains("dx=\"9\"")));
    // New art takes the profile's look; so does the rectangle linked to the style.
    assert_eq!((s.paint.fill.clone(), s.paint.stroke_width), (Paint::None, 0.25));
    let id = s.execute("shape.rectangle", &json!({"x": 60, "y": 80, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(look(&s, id), (Paint::None, stroke.clone(), Some(0.25)));
    assert_eq!(look(&s, linked), (Paint::None, stroke.clone(), Some(0.25)));
    // New type starts in the profile's font, and type in [Normal Character Style] follows it.
    let made = s.execute("text.create", &json!({"x": 20, "y": 160, "text": "After"})).unwrap();
    for id in [&made["id"], &before["id"]] {
        let st = first_run(&s, id);
        assert_eq!((st.font_family.as_str(), st.size), ("Source Serif 4", 9.0));
        // The profile's CMYK red is converted to the document's color mode.
        assert!(
            matches!(st.fill, Paint::Solid { color: vectorcraft_color::Color::Rgb { r, g, b }, .. } if r > 0.8 && g < 0.3 && b < 0.3),
            "a converted red: {:?}",
            st.fill
        );
    }
    // Again: nothing changes and no undo step is recorded.
    let step = s.doc().unwrap().history.step();
    let r = s.execute("file.newProfiles.applyDefaults", &json!({"name": "Print"})).unwrap();
    assert_eq!(r["changed"], false, "{r}");
    assert_eq!(s.doc().unwrap().history.step(), step);

    // A category without a profile file gives the shipped defaults back.
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    let print_paint = s.paint.clone();
    let r = s.execute("file.newProfiles.applyDefaults", &json!({"name": "Web"})).unwrap();
    assert_eq!(r["changed"], true, "{r}");
    assert_eq!(s.paint, vectorcraft_tools::PaintDefaults::default());
    let st = first_run(&s, &before["id"]);
    assert_eq!((st.font_family, st.size), (default_font.font_family.clone(), default_font.size));
    // Undo goes back to the Print profile's defaults in the document and for new art; Redo
    // brings the shipped ones again.
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(first_run(&s, &before["id"]).font_family, "Source Serif 4");
    assert_eq!(s.paint, print_paint);
    s.execute("edit.redo", &json!({})).unwrap();
    assert_eq!(s.paint, vectorcraft_tools::PaintDefaults::default());
    s.execute("edit.undo", &json!({})).unwrap();

    // An unknown profile is an error and changes nothing.
    let step = s.doc().unwrap().history.step();
    assert!(s.execute("file.newProfiles.applyDefaults", &json!({"name": "Posters"})).is_err());
    assert!(s.execute("file.newProfiles.applyDefaults", &json!({})).is_err());
    assert_eq!(s.doc().unwrap().history.step(), step);
}

/// With New Art Has Basic Appearance off, the selected object's look does not replace the profile's
/// defaults that Use Profile Defaults has just set.
#[test]
fn profile_defaults_stay_with_an_unrelated_object_selected() {
    use vectorcraft_color::Paint;
    let (mut s, _, _root) = with_profiles("apply-defaults-selected");
    s.execute("file.newProfiles.edit", &json!({"name": "Print"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    s.execute("stroke.set", &json!({"weight": 0.25})).unwrap();
    s.execute("graphicStyle.redefine", &json!({"name": "Default Graphic Style"})).unwrap();
    s.execute("document.save", &json!({})).unwrap();

    s.execute("file.new", &json!({})).unwrap();
    s.execute("prefs.set", &json!({"key": "newArtBasic", "value": false})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 30, "height": 30})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#00ff00"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 4})).unwrap();
    let r = s.execute("file.newProfiles.applyDefaults", &json!({"name": "Print"})).unwrap();
    assert_eq!(r["changed"], true, "{r}");
    assert_eq!((s.paint.fill.clone(), s.paint.stroke_width), (Paint::None, 0.25));
    let id = s.execute("shape.rectangle", &json!({"x": 60, "y": 80, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
    assert_eq!((look(&s, id).0, look(&s, id).2), (Paint::None, Some(0.25)));
}

/// The profile's default style replaces the effects of the objects linked to it, also by equal ones. An object
/// without the style keeps its own.
#[test]
fn profile_defaults_replace_the_effects_of_linked_objects() {
    let (mut s, _, _root) = with_profiles("apply-defaults-effects");
    let rotated = |s: &mut Session, fill: &str| {
        let square = json!({"x": 10, "y": 10, "width": 40, "height": 40});
        let id = s.execute("shape.rectangle", &square).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"color": fill})).unwrap();
        s.execute("effect.apply", &json!({"effect": "threeD.rotate", "item": null})).unwrap();
        id
    };
    s.execute("file.newProfiles.edit", &json!({"name": "Print"})).unwrap();
    rotated(&mut s, "#ff0000");
    s.execute("graphicStyle.redefine", &json!({"name": "Default Graphic Style"})).unwrap();
    s.execute("document.save", &json!({})).unwrap();

    s.execute("file.new", &json!({})).unwrap();
    let linked = rotated(&mut s, "#00ff00");
    s.execute("graphicStyle.redefine", &json!({"name": "Default Graphic Style"})).unwrap();
    let other = rotated(&mut s, "#0000ff");
    let uid = s.doc().unwrap().uid;
    let slots = [linked, other].map(|id| (uid, id, None, 0));
    let effects = |s: &Session| slots.map(|slot| effect_at(&s.doc().unwrap().doc, &slot).cloned());
    let before = effects(&s);
    assert_eq!(before.each_ref().map(Option::is_some), [true; 2], "{before:?}");
    slots.iter().for_each(|slot| s.watch_effect(*slot));
    assert_eq!(slots.map(|slot| s.watches_effect(&slot)), [true; 2]);
    let r = s.execute("file.newProfiles.applyDefaults", &json!({"name": "Print"})).unwrap();
    assert_eq!(r["changed"], true, "{r}");
    assert_eq!(effects(&s), before);
    assert_eq!(slots.map(|slot| s.watches_effect(&slot)), [false, true]);
}

/// A profile whose [Normal Character Style] is set in one of its composite fonts gives the open
/// document that composite font too, in place of the document's of the same name.
#[test]
fn profile_defaults_bring_the_composite_font_of_the_default_font() {
    let font = |roman: f64| {
        json!({"name": "CF Profile 7653", "parts": {
            "kanji": {"font": "Source Sans 3"},
            "roman": {"font": "JetBrains Mono", "size": roman},
        }})
    };
    let (mut s, _, _root) = with_profiles("apply-defaults-composite");
    s.execute("file.newProfiles.edit", &json!({"name": "Print"})).unwrap();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font(50.0)]})).unwrap();
    let t = s.execute("text.create", &json!({"x": 10, "y": 80, "text": "Ab", "font": "CF Profile 7653", "size": 12})).unwrap();
    s.execute("charStyle.redefine", &json!({"name": "[Normal Character Style]", "id": t["id"]})).unwrap();
    s.execute("document.save", &json!({})).unwrap();

    s.execute("file.new", &json!({"colorMode": "cmyk"})).unwrap();
    s.execute("type.compositeFonts.set", &json!({"fonts": [font(100.0)]})).unwrap();
    let profile = |s: &Session| s.doc().unwrap().doc.composite_fonts.iter().find(|f| f.name == "CF Profile 7653").map(|f| f.parts.roman.size);
    assert_eq!(profile(&s), Some(100.0));
    let r = s.execute("file.newProfiles.applyDefaults", &json!({"name": "Print"})).unwrap();
    assert_eq!(r["changed"], true, "{r}");
    assert_eq!(profile(&s), Some(50.0), "the profile's definition");
    let made = s.execute("text.create", &json!({"x": 20, "y": 160, "text": "Ab"})).unwrap();
    assert_eq!(first_run(&s, &made["id"]).font_family, "CF Profile 7653");
    let missing = s.execute("text.fonts", &json!({})).unwrap().as_array().unwrap().iter().filter(|f| f["missing"] == true).count();
    assert_eq!(missing, 0);
    // Again: nothing changes.
    let step = s.doc().unwrap().history.step();
    assert_eq!(s.execute("file.newProfiles.applyDefaults", &json!({"name": "Print"})).unwrap()["changed"], false);
    assert_eq!(s.doc().unwrap().history.step(), step);
    // Undone, the document's own definition is back.
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(profile(&s), Some(100.0));
}

#[test]
fn profile_errors_name_the_file_by_its_name_outside_the_read_roots() {
    let (mut s, dir, _root) = with_profiles("errors");
    let elsewhere = dir.with_extension("elsewhere");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    let whole = dir.join("Print.vectorcraft").to_string_lossy().to_string();
    let run = |s: &mut Session, roots: &std::sync::Arc<crate::file_access::AutomationRoots>, cmd: &str| {
        crate::file_access::confine(Some(roots), || s.execute(cmd, &json!({"name": "Print"}))).unwrap_err().to_string()
    };
    // No write access: edit and reset are refused before anything is written or deleted.
    let read_only = crate::file_access::AutomationRoots::new(&[elsewhere.as_path()], &[]).unwrap().unwrap();
    for cmd in ["file.newProfiles.edit", "file.newProfiles.reset"] {
        let e = run(&mut s, &read_only, cmd);
        assert!(e.ends_with(": Print.vectorcraft") && !e.contains(&whole), "{cmd}: {e}");
    }
    // Write access without read access: edit is refused, and nothing is written.
    let write_only = crate::file_access::AutomationRoots::new(&[elsewhere.as_path()], &[dir.as_path()]).unwrap().unwrap();
    let e = run(&mut s, &write_only, "file.newProfiles.edit");
    assert!(e.contains("outside the read root") && e.ends_with(": Print.vectorcraft") && !e.contains(&whole), "{e}");
    assert!(!dir.join("Print.vectorcraft").exists());
    // A file reset cannot delete (a folder in its place) is named by its file name too.
    std::fs::create_dir_all(dir.join("Print.vectorcraft")).unwrap();
    let e = run(&mut s, &write_only, "file.newProfiles.reset");
    assert!(e.starts_with("Print.vectorcraft: ") && !e.contains(&whole), "{e}");
    // Inside the read roots the error names the whole path.
    let inside = crate::file_access::AutomationRoots::new(&[dir.as_path()], &[dir.as_path()]).unwrap().unwrap();
    let e = run(&mut s, &inside, "file.newProfiles.reset");
    assert!(e.starts_with(&format!("{whole}: ")), "{e}");
}

/// The new document's links find their files from the profile's file, as a document opened from
/// that file does; a document without a profile has no such file.
#[test]
fn the_new_document_links_from_the_profile_file() {
    let (mut s, dir, _root) = with_profiles("links");
    edit_print_profile(&mut s, &dir);
    assert_eq!(s.execute("file.new", &json!({"preset": "A4"})).unwrap()["profile"], "Print");
    let file = dir.join("Print.vectorcraft").to_string_lossy().to_string();
    assert_eq!(s.doc().unwrap().links_from.as_deref(), Some(file.as_str()));
    s.execute("file.new", &json!({"preset": "Web 1920×1080"})).unwrap();
    assert_eq!(s.doc().unwrap().links_from, None);
}

/// The text made from a profile's path names another folder where the path is not valid Unicode. The
/// new document's links are not looked for there, and it keeps no file to look for them from.
#[test]
fn links_of_a_profile_whose_path_is_not_text_are_not_looked_for_beside_another_file() {
    use vectorcraft_engine_test_support::links::{BLUE, RED, place, png};
    #[cfg(unix)]
    let name: std::ffi::OsString = std::os::unix::ffi::OsStringExt::from_vec(b"Profiles-\xff".to_vec());
    #[cfg(windows)]
    let name: std::ffi::OsString = std::os::windows::ffi::OsStringExt::from_wide(&[0xd800]);
    let (mut s, dir, root) = with_profiles("links-not-text");
    s.execute("file.newProfiles.edit", &json!({"name": "Print"})).unwrap();
    let linked = dir.join("logo.png");
    std::fs::write(&linked, png(4, 4, RED)).unwrap();
    let id = place(&mut s, &linked.to_string_lossy());
    s.execute("symbol.new", &json!({"name": "Logo", "ids": [id.0]})).unwrap();
    s.execute("document.save", &json!({})).unwrap();

    // The folder gets the name that is not text, and another folder has the name made from it.
    let renamed = root.join(&name);
    match std::fs::rename(&dir, &renamed) {
        Ok(()) => {}
        // APFS refuses a name that isn't valid UTF-8 with EILSEQ (92 on macOS).
        Err(e) if cfg!(target_os = "macos") && e.raw_os_error() == Some(92) => {
            eprintln!("skipped: no folder with such a name can be made here: {e}");
            return;
        }
        Err(e) => panic!("{e}"),
    }
    let other = root.join(&*name.to_string_lossy());
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("logo.png"), png(4, 4, BLUE)).unwrap();

    let mut s = Session::new();
    s.attach_new_doc_profiles(renamed);
    let r = s.execute("file.new", &json!({"preset": "A4"})).unwrap();
    assert_eq!(r["profile"], "Print", "{r}");
    let state = s.doc().unwrap();
    assert_eq!(state.links_from, None);
    let mut paths = vec![];
    state.doc.visit_images(|_, im| paths.push(im.link.as_ref().map(|link| std::path::PathBuf::from(&link.path))));
    assert_eq!(paths, [Some(linked)], "the symbol's image");
}

/// A color profile the profile's file carries is installed when this machine lacks it, as opening
/// the file installs it, so the new document keeps it and a save carries it; one that can't be used
/// is a warning.
#[test]
fn a_profile_brings_the_color_profile_its_file_carries() {
    if !super::in_own_process("tests::newdoc::a_profile_brings_the_color_profile_its_file_carries") {
        return;
    }
    use vectorcraft_color::cms;
    let (mut s, dir, _root) = with_profiles("icc");
    let builtin = cms::profiles().into_iter().find(|p| p.kind == cms::ProfileKind::Rgb && p.builtin && p.name != cms::SRGB).unwrap();
    let icc = cms::icc_bytes(&builtin.name).unwrap().to_vec();
    let name = format!("Profile RGB {}", std::process::id());
    cms::register_icc(&icc, Some(name.clone())).unwrap();
    let bytes_of = |v: &Value| vectorcraft_format::base64_decode(v.as_str().expect("base64")).unwrap();
    s.execute("file.new", &json!({"preset": "Web 1920×1080", "profile": null})).unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).color_profiles.rgb = Some(name.clone());
    let file = String::from_utf8(bytes_of(&s.execute("file.saveCopy", &json!({"compress": false})).unwrap()["dataBase64"])).unwrap();
    cms::unregister_icc(&name);
    // A profile made on another machine names a color profile this one lacks.
    let elsewhere = format!("Profile RGB elsewhere {}", std::process::id());
    assert!(cms::profile(&elsewhere).is_none());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Web.vectorcraft"), file.replace(&name, &elsewhere)).unwrap();
    let r = s.execute("file.new", &json!({"preset": "Web 1920×1080"})).unwrap();
    assert!(r["profile"] == "Web" && r.get("warnings").is_none(), "{r}");
    assert_eq!(cms::profile(&elsewhere).map(|p| p.kind), Some(cms::ProfileKind::Rgb));
    assert_eq!(s.doc().unwrap().doc.color_profiles.rgb.as_deref(), Some(elsewhere.as_str()));
    let saved: Value = serde_json::from_slice(&bytes_of(&s.execute("file.saveCopy", &json!({"compress": false})).unwrap()["dataBase64"])).unwrap();
    assert_eq!(vectorcraft_format::base64_decode(saved["profiles"][&elsewhere]["data"].as_str().unwrap()).unwrap(), icc);
    cms::unregister_icc(&elsewhere);
    // Damaged profile data starts the document with a warning.
    let broken = format!("Profile RGB broken {}", std::process::id());
    let mut v: Value = serde_json::from_str(&file.replace(&name, &broken)).unwrap();
    v["profiles"][&broken]["data"] = json!("AAAA");
    std::fs::write(dir.join("Web.vectorcraft"), serde_json::to_vec(&v).unwrap()).unwrap();
    let r = s.execute("file.new", &json!({"preset": "Web 1920×1080"})).unwrap();
    assert!(r["profile"] == "Web" && r["warnings"][0].as_str().unwrap_or_default().contains(&broken), "{r}");
}

#[test]
fn a_damaged_or_oversized_profile_leaves_the_defaults_and_is_reported() {
    let (mut s, dir, _root) = with_profiles("damaged");
    s.execute("file.new", &json!({"preset": "Letter", "profile": null})).unwrap();
    let defaults = swatch_names(&s);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Print.vectorcraft"), b"not a document").unwrap();
    let r = s.execute("file.new", &json!({"preset": "Letter"})).unwrap();
    assert_eq!(r["profileError"]["profile"], "Print", "{r}");
    assert!(!r["profileError"]["reason"].as_str().unwrap_or("").is_empty(), "{r}");
    assert!(r.get("profile").is_none());
    assert_eq!(swatch_names(&s), defaults);
    // Past the limit the file is not read at all (a sparse file of that length).
    let big = std::fs::File::create(dir.join("Web.vectorcraft")).unwrap();
    big.set_len(crate::cmd::newdoc::MAX_PROFILE_BYTES + 1).unwrap();
    drop(big);
    let r = s.execute("file.new", &json!({"preset": "Web 1920×1080"})).unwrap();
    assert!(r["profileError"]["reason"].as_str().unwrap_or("").contains("larger than"), "{r}");
    assert_eq!(s.doc().unwrap().doc.artboards[0].rect.width(), 1920.0);
}

#[cfg(unix)]
#[test]
fn a_profile_that_is_a_link_is_not_followed() {
    let (mut s, dir, root) = with_profiles("link");
    s.execute("file.newProfiles.edit", &json!({"name": "Print"})).unwrap();
    // A profile the folder held, moved out and linked back in.
    let outside = root.join("outside.vectorcraft");
    std::fs::rename(dir.join("Print.vectorcraft"), &outside).unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("Print.vectorcraft")).unwrap();
    let r = s.execute("file.new", &json!({"preset": "Letter"})).unwrap();
    assert_eq!(r["profileError"]["reason"], "not a plain file", "{r}");
    assert!(r.get("profile").is_none(), "{r}");
}

/// The listing entry of profile `name`.
fn listed_profile(s: &mut Session, name: &str) -> Value {
    let listed = s.execute("file.newProfiles", &json!({})).unwrap();
    listed["profiles"].as_array().unwrap().iter().find(|p| p["name"] == name).cloned().unwrap()
}

#[cfg(unix)]
#[test]
fn a_linked_profile_is_listed_as_unusable_and_reset_removes_the_link() {
    use crate::cmd::newdoc::ProfileFile;
    let (mut s, dir, root) = with_profiles("linked-listing");
    s.execute("file.newProfiles.edit", &json!({"name": "Print"})).unwrap();
    assert_eq!(s.new_doc_profile_file("Print"), ProfileFile::Plain);
    assert!(listed_profile(&mut s, "Print").get("unusable").is_none());
    let outside = root.join("outside.vectorcraft");
    std::fs::rename(dir.join("Print.vectorcraft"), &outside).unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("Print.vectorcraft")).unwrap();

    // file.new does not read it, so the listing says so, and Edit does not open it.
    assert_eq!(s.new_doc_profile_file("Print"), ProfileFile::NotPlain);
    assert!(ProfileFile::NotPlain.resettable());
    let p = listed_profile(&mut s, "Print");
    assert_eq!((&p["customized"], &p["unusable"]), (&json!(true), &json!("not a plain file")), "{p}");
    let e = s.execute("file.newProfiles.edit", &json!({"name": "Print"})).unwrap_err().to_string();
    assert!(e.contains("not a plain file"), "{e}");
    // Reset removes the link and leaves the file it led to.
    assert_eq!(s.execute("file.newProfiles.reset", &json!({"name": "Print"})).unwrap()["reset"], true);
    assert!(std::fs::symlink_metadata(dir.join("Print.vectorcraft")).is_err() && outside.is_file());
    assert_eq!(s.new_doc_profile_file("Print"), ProfileFile::None);
}

#[cfg(unix)]
#[test]
fn a_profile_link_to_nothing_is_listed_and_edit_does_not_write_through_it() {
    let (mut s, dir, root) = with_profiles("dangling");
    std::fs::create_dir_all(&dir).unwrap();
    let outside = root.join("outside.vectorcraft");
    std::os::unix::fs::symlink(&outside, dir.join("Web.vectorcraft")).unwrap();
    let p = listed_profile(&mut s, "Web");
    assert_eq!((&p["customized"], &p["unusable"]), (&json!(true), &json!("not a plain file")), "{p}");
    assert!(s.execute("file.newProfiles.edit", &json!({"name": "Web"})).is_err());
    assert!(!outside.exists(), "Edit wrote the shipped profile where the link leads");
    assert_eq!(s.execute("file.newProfiles.reset", &json!({"name": "Web"})).unwrap()["reset"], true);
}

#[test]
fn a_folder_in_a_profiles_place_is_listed_as_unusable() {
    let (mut s, dir, _root) = with_profiles("folder");
    std::fs::create_dir_all(dir.join("Mobile.vectorcraft")).unwrap();
    let p = listed_profile(&mut s, "Mobile");
    assert_eq!((&p["customized"], &p["unusable"]), (&json!(true), &json!("not a plain file")), "{p}");
    let e = s.execute("file.newProfiles.edit", &json!({"name": "Mobile"})).unwrap_err().to_string();
    assert!(e.contains("not a plain file"), "{e}");
    let r = s.execute("file.new", &json!({"profile": "Mobile"})).unwrap();
    assert_eq!(r["profileError"]["reason"], "not a plain file", "{r}");
    // Reset does not delete a folder, and Manage Profiles turns it off.
    let file = s.new_doc_profile_file("Mobile");
    assert_eq!(file, crate::cmd::newdoc::ProfileFile::Folder);
    assert!(file.customized() && !file.resettable());
    let e = s.execute("file.newProfiles.reset", &json!({"name": "Mobile"})).unwrap_err().to_string();
    assert!(e.contains("a folder"), "{e}");
    assert!(dir.join("Mobile.vectorcraft").is_dir());
}

#[test]
fn profile_names_are_checked_and_editing_needs_the_folder() {
    let mut s = Session::new();
    for p in [json!({"profile": "Posters"}), json!({"profile": 5}), json!({"profile": ""})] {
        let e = s.execute("file.new", &p).unwrap_err().to_string();
        assert!(e.contains("no New Document profile called") && e.contains("Film & Video"), "{p}: {e}");
    }
    assert!(s.execute("file.newProfiles.edit", &json!({"name": "Posters"})).is_err());
    for cmd in ["file.newProfiles.edit", "file.newProfiles.reset"] {
        let e = s.execute(cmd, &json!({"name": "Print"})).unwrap_err().to_string();
        assert!(e.contains("preferences folder"), "{cmd}: {e}");
    }
    // Without a folder every profile is the shipped one and documents start with the defaults.
    let r = s.execute("file.newProfiles", &json!({})).unwrap();
    assert!(r["folder"].is_null() && r["profiles"][0].get("path").is_none(), "{r}");
    let r = s.execute("file.new", &json!({"preset": "A4"})).unwrap();
    assert!(r.get("profile").is_none() && r.get("profileError").is_none(), "{r}");
}

/// A profile is opened by its path as text. Where the folder's path is not valid Unicode, editing one writes
/// nothing and says why.
#[test]
fn editing_a_profile_needs_a_folder_whose_path_is_text() {
    #[cfg(unix)]
    let name: std::ffi::OsString = std::os::unix::ffi::OsStringExt::from_vec(b"Profiles-\xff".to_vec());
    #[cfg(windows)]
    let name: std::ffi::OsString = std::os::windows::ffi::OsStringExt::from_wide(&[0xd800]);
    let root = vectorcraft_testkit::TempDir::new("newdoc-profiles-not-text");
    let mut s = Session::new();
    s.attach_new_doc_profiles(root.join(name));
    let e = s.execute("file.newProfiles.edit", &json!({"name": "Print"})).unwrap_err().to_string();
    assert!(e.contains("not valid Unicode"), "{e}");
    assert_eq!(std::fs::read_dir(&*root).unwrap().count(), 0, "no folder is made");
}

#[test]
fn a_new_document_keeps_the_cmyk_profile_its_profile_document_carried() {
    // Opening it registers a profile, which changes the generation other tests read.
    if !super::in_own_process("tests::newdoc::a_new_document_keeps_the_cmyk_profile_its_profile_document_carried") {
        return;
    }
    // GUARDS: a New Document profile tagged with a profile its file carried passes the profile's
    // bytes on to the new document, not only its name.
    use vectorcraft_color::cms;
    let icc = vectorcraft_testkit::pdf::made_up_cmyk_profile("Profile CMY");
    let (info, owner) = cms::register_document_icc(&icc, "Profile CMY").unwrap();
    let settings = crate::cmd::newdoc::DocSettings::default();
    let mut profile = settings.document();
    profile.color_profiles.cmyk = Some(info.name.clone());
    profile.profile_owners.extend(owner);
    let d = settings.document_from_profile(profile);
    assert_eq!(d.color_profiles.cmyk.as_deref(), Some(info.name.as_str()));
    assert_eq!(cms::icc_bytes(&info.name).unwrap().as_ref(), icc.as_slice(), "the new document keeps the profile");
    drop(d);
    assert!(cms::profile(&info.name).is_none(), "nothing else keeps it");
}

#[test]
fn the_new_layer_takes_an_id_no_profile_art_has() {
    // A damaged profile whose symbol art has the id the new layer would otherwise take.
    let settings = crate::cmd::newdoc::DocSettings::default();
    let mut profile = settings.document();
    let next = settings.document().peek_next_id().max(profile.peek_next_id());
    let art = std::sync::Arc::new(vectorcraft_doc::Node::group(vectorcraft_doc::NodeId(next), vec![]));
    profile.symbols.push(vectorcraft_doc::Symbol { name: "Badge".into(), art, dynamic: false });
    let d = settings.document_from_profile(profile);
    assert_eq!(d.layers.len(), 1);
    assert_ne!(d.layers[0].id, vectorcraft_doc::NodeId(next));
    // Ids given out later skip the symbol's art too.
    assert!(d.peek_next_id() > d.layers[0].id.0 && d.peek_next_id() > next);
}

#[test]
fn a_saved_presets_rows_are_read_within_the_artboard_limit() {
    let rows = |n: u32| serde_json::from_value::<crate::cmd::newdoc::DocSettings>(json!({"rows": n})).unwrap().rows;
    assert_eq!(rows(1001), crate::cmd::newdoc::MAX_ARTBOARDS, "file.new takes the listed rows again");
    assert_eq!(rows(0), 0, "0 stays: columns in their place");
    assert_eq!(rows(12), 12, "more rows than artboards stay");
}

/// `file.newPresets` lists New Document's Clipboard preset, sized to the visual bounds of the copied
/// objects, only while `newDocumentClipboardPreset` is on and the clipboard holds objects.
#[test]
fn the_clipboard_preset_is_listed_only_with_the_preference_and_copied_objects() {
    let mut s = Session::new();
    s.execute("prefs.set", &json!({"key": "newDocumentClipboardPreset", "value": true})).unwrap();
    let listed = |s: &mut Session| s.execute("file.newPresets", &json!({})).unwrap().get("clipboard").cloned();
    assert_eq!(listed(&mut s), None, "an empty clipboard lists no Clipboard preset");

    s.execute("file.new", &json!({"preset": "Letter"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 300, "height": 500})).unwrap();
    s.execute("edit.copy", &json!({})).unwrap();
    let bounds = s.clipboard.bounds().unwrap();
    assert!(bounds.width() >= 300.0 && bounds.height() >= 500.0, "{bounds:?}");
    let clipboard = listed(&mut s).expect("the copied rectangle gives a Clipboard preset");
    assert_eq!((clipboard["width"].as_f64(), clipboard["height"].as_f64()), (Some(bounds.width()), Some(bounds.height())), "{clipboard}");
    assert_eq!(clipboard["name"], "Custom", "file.new knows no preset by that name");

    s.execute("prefs.set", &json!({"key": "newDocumentClipboardPreset", "value": false})).unwrap();
    assert_eq!(listed(&mut s), None, "the preference off lists none");
    assert!(crate::cmd::newdoc::clipboard_preset(&s).is_none());
}
