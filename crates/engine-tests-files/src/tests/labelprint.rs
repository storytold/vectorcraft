//! Tests for label printing: `labelPrint.preview` and `labelPrint.dryRun`.

use serde_json::{Value, json};
use vectorcraft_engine::cmd::labelprint::{NO_LENGTH, WIDE_RECEIPT};

use crate::*;

/// A page of 72 × 72 pt whose left half is black, which fills a label of 400 × 400 dots.
fn half_black() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 72, "height": 72})).unwrap();
    filled(&mut s, (-10.0, -10.0, 46.0, 92.0), "#000000");
    s
}

/// A rectangle at `x`, `y` of `width` × `height`, filled with `color` and selected.
fn filled(s: &mut Session, (x, y, width, height): (f64, f64, f64, f64), color: &str) -> Value {
    let id = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": width, "height": height})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("paint.setFill", &json!({ "color": color })).unwrap();
    id
}

/// The part of the label's dots that print black, for the preview of `params`.
fn black(s: &mut Session, params: Value) -> f64 {
    let out = s.execute("labelPrint.preview", &params).unwrap();
    out["black"].as_f64().unwrap() / (out["width"].as_f64().unwrap() * out["length"].as_f64().unwrap())
}

#[test]
fn a_preview_and_a_dry_run_describe_one_label_and_change_nothing() {
    let mut s = half_black();
    let doc = std::sync::Arc::clone(&s.doc().unwrap().doc);
    let undo = s.doc().unwrap().history.undo.len();
    let preview = s.execute("labelPrint.preview", &json!({"image": true})).unwrap();
    assert_eq!((&preview["language"], &preview["width"], &preview["length"]), (&json!("tspl"), &json!(400), &json!(400)));
    assert_eq!(preview["warnings"], json!([NO_LENGTH]));
    // The left half, and half the width of its stroke.
    let count = preview["black"].as_u64().unwrap();
    assert!((80_000..84_000).contains(&count), "{count}");
    let png = vectorcraft_format::base64_decode(preview["dataBase64"].as_str().unwrap()).unwrap();
    let picture = image::load_from_memory(&png).unwrap().into_luma8();
    assert_eq!(picture.dimensions(), (400, 400));
    assert_eq!(picture.pixels().filter(|p| p.0[0] == 0).count() as u64, count);
    assert_eq!((picture.get_pixel(10, 200).0, picture.get_pixel(390, 200).0), ([0], [255]), "the picture stands as the art does");

    let dry = s.execute("labelPrint.dryRun", &json!({"data": true, "copies": 2})).unwrap();
    let job = vectorcraft_format::base64_decode(dry["dataBase64"].as_str().unwrap()).unwrap();
    assert_eq!(dry["bytes"], job.len());
    assert!(job.starts_with(b"SIZE 50 mm,50 mm\r\n"));
    let transcript = dry["transcript"].as_array().unwrap();
    assert_eq!((&transcript[0], transcript.last().unwrap()), (&json!("SIZE 50 mm,50 mm"), &json!("PRINT 1,2")));

    assert!(std::sync::Arc::ptr_eq(&doc, &s.doc().unwrap().doc));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo);
}

#[test]
fn a_label_shows_the_chosen_art_that_prints() {
    let mut s = half_black();
    let half = black(&mut s, json!({}));
    // A layer that does not print covers the page.
    s.execute("layer.new", &json!({"printable": false})).unwrap();
    filled(&mut s, (-10.0, -10.0, 92.0, 92.0), "#000000");
    assert_eq!(black(&mut s, json!({})), half);
    // The selection alone, which fills its own label, and an empty artboard.
    s.execute("layer.new", &json!({})).unwrap();
    filled(&mut s, (200.0, 0.0, 20.0, 10.0), "#000000");
    assert!(black(&mut s, json!({"selection": true})) > 0.99);
    s.execute("artboard.new", &json!({"x": 500, "y": 0, "width": 72, "height": 72})).unwrap();
    assert_eq!(black(&mut s, json!({"artboard": 0})), half);
    let empty = s.execute("labelPrint.preview", &json!({"artboard": 1, "length": 50})).unwrap();
    assert_eq!(empty["black"], 0);
    assert_eq!(empty["warnings"].as_array().unwrap().len(), 1, "{empty}");
    let refused = s.execute("labelPrint.dryRun", &json!({"artboard": 1})).unwrap_err().to_string();
    assert!(refused.contains("the label is blank"), "{refused}");
}

#[test]
fn selected_art_that_does_not_print_does_not_change_the_label() {
    let mut s = half_black();
    let logo = filled(&mut s, (0.0, 0.0, 30.0, 10.0), "#000000");
    let preview = |s: &mut Session, ids: &[&Value]| {
        s.execute("select.set", &json!({ "ids": ids })).unwrap();
        s.execute("labelPrint.preview", &json!({"selection": true}))
    };
    let alone = preview(&mut s, &[&logo]).unwrap();
    // A wide object on a layer that does not print, and one on a sublayer of that layer.
    s.execute("layer.new", &json!({"printable": false})).unwrap();
    let wide = filled(&mut s, (0.0, 40.0, 2000.0, 10.0), "#000000");
    s.execute("layer.newSublayer", &json!({})).unwrap();
    let nested = filled(&mut s, (0.0, 60.0, 3000.0, 10.0), "#000000");
    for other in [&wide, &nested] {
        assert_eq!(preview(&mut s, &[&logo, other]).unwrap(), alone);
        let refused = preview(&mut s, &[other]).unwrap_err().to_string();
        assert!(refused.contains("the selected art is on layers that do not print"), "{refused}");
    }
    let nothing = preview(&mut s, &[]).unwrap_err().to_string();
    assert!(nothing.contains("select something to print"), "{nothing}");
}

#[test]
fn selected_art_prints_while_a_symbol_or_an_opacity_mask_is_edited() {
    for mask in [false, true] {
        let mut s = half_black();
        if mask {
            filled(&mut s, (0.0, 0.0, 20.0, 20.0), "#ffffff");
            s.execute("select.all", &json!({})).unwrap();
            s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
            s.execute("transparency.editOpacityMask", &json!({})).unwrap();
        } else {
            s.execute("symbol.new", &json!({"name": "Box"})).unwrap();
            s.execute("symbol.edit", &json!({"name": "Box"})).unwrap();
        }
        let doc = &s.doc().unwrap().doc;
        assert_eq!((doc.mask_edit.is_some(), doc.symbol_edit.is_some()), (mask, !mask));
        // Away from the other art, and black all over.
        filled(&mut s, (200.0, 0.0, 20.0, 10.0), "#000000");
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        assert!(black(&mut s, json!({"selection": true})) > 0.99, "mask: {mask}");
        s.execute("labelPrint.dryRun", &json!({"selection": true})).unwrap();
        let doc = &s.doc().unwrap().doc;
        assert_eq!((doc.mask_edit.is_some(), doc.symbol_edit.is_some()), (mask, !mask), "the editing goes on");
    }
}

#[test]
fn grays_become_dots_by_the_threshold_or_a_dither() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 72, "height": 72})).unwrap();
    filled(&mut s, (-10.0, -10.0, 92.0, 92.0), "#808080");
    for (threshold, expected) in [(90, 0.0), (170, 1.0)] {
        assert_eq!(black(&mut s, json!({"dither": "none", "threshold": threshold})), expected, "{threshold}");
    }
    for dither in ["diffusion", "pattern"] {
        let share = black(&mut s, json!({"dither": dither}));
        assert!((0.3..0.7).contains(&share), "{dither}: {share}");
    }
}

#[test]
fn a_missing_length_and_a_wide_receipt_are_warned_about() {
    let mut s = half_black();
    for (params, expected) in [
        (json!({}), json!([NO_LENGTH])),
        (json!({"stock": "gap"}), json!([NO_LENGTH])),
        (json!({"stock": "gap", "length": 30}), json!([])),
        (json!({"stock": "continuous"}), json!([])),
        // A ZPL printer measures separate labels itself, and a receipt has no length to keep.
        (json!({"language": "zpl", "stock": "gap"}), json!([])),
        (json!({"language": "escpos", "width": 128}), json!([])),
        (json!({"language": "escpos", "width": 128.2}), json!([WIDE_RECEIPT])),
        (json!({"language": "zpl", "width": 128.2}), json!([])),
    ] {
        for command in ["labelPrint.preview", "labelPrint.dryRun"] {
            assert_eq!(s.execute(command, &params).unwrap()["warnings"], expected, "{command} {params}");
        }
    }
}

#[test]
fn a_wrong_parameter_is_refused_by_both_commands() {
    let mut s = half_black();
    let rows = [
        (json!({"language": "epl"}), "`language` must be one of"),
        (json!({"dpi": 50}), "from 100 to 1,200 dots per inch"),
        (json!({"width": 1}), "width must be from 3 to 2,000 mm"),
        (json!({"length": 0}), "length must be from 3 to 2,000 mm"),
        (json!({"stock": "roll"}), "`stock` must be one of"),
        (json!({"stock": "gap", "gap": 30}), "gap between labels must be from 0.5 to 25 mm"),
        (json!({"copies": 0}), "copies must be from 1 to 1,000"),
        (json!({"copies": 5_000_000_000_u64}), "copies must be from 1 to 1,000"),
        (json!({"darkness": 16}), "darkness must be from 0 to 15"),
        (json!({"darkness": 300, "language": "zpl"}), "darkness must be from 0 to 30"),
        (json!({"darkness": 1, "language": "escpos"}), "does not set the darkness"),
        (json!({"size": "large"}), "`size` must be one of"),
        (json!({"size": "actual", "width": 20}), "does not fit"),
        (json!({"turn": 45}), "`turn` must be 0, 90, 180 or 270"),
        (json!({"dither": "noise"}), "`dither` must be one of"),
        (json!({"threshold": 0, "dither": "none"}), "`threshold` must be from 1 to 255"),
        (json!({"threshold": 256, "dither": "none"}), "`threshold` must be from 1 to 255"),
        (json!({"artboard": 7}), "no such artboard"),
        (json!({"artboard": 0, "selection": true}), "not both"),
    ];
    for (params, expected) in rows {
        for command in ["labelPrint.preview", "labelPrint.dryRun"] {
            let error = s.execute(command, &params).unwrap_err().to_string();
            assert!(error.contains(expected), "{command} {params}: {error}");
        }
    }
    let picture = s.execute("labelPrint.dryRun", &json!({"image": true})).unwrap_err().to_string();
    assert!(picture.contains("`image` is for labelPrint.preview"), "{picture}");
}
