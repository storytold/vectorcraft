//! Menu long-tail commands (Object/Edit/Select/Type/View/File), driven through `Session::execute`.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeKind};

use crate::*;

include!("support/menucmds.rs");

/// Change Case over every frame of a threaded story looks up which frame follows which once for the
/// command, not once for each frame.
#[test]
fn change_case_goes_through_the_threads_once_for_many_frames() {
    let mut s = session();
    let story = "the quick brown fox jumps over the lazy dog and keeps running far beyond the first frame ".repeat(6);
    let area = json!({"x": 10, "y": 10, "text": story, "size": 12, "area": {"width": 150, "height": 60}});
    let a = id_of(&s.execute("text.create", &area).unwrap());
    let mut frames = vec![a];
    for k in 0..5 {
        frames.push(rect(&mut s, 200.0 + 160.0 * f64::from(k), 10.0, 150.0, 60.0));
    }
    sel(&mut s, &frames);
    s.execute("text.thread.create", &json!({})).unwrap();
    assert!(!plain(&s, frames[3]).trim().is_empty(), "the story runs on into the fourth frame");
    let ids: Vec<u64> = frames.iter().map(|f| f.0).collect();
    let scans = crate::cmd::threads::thread_scans();
    s.execute("type.changeCase", &json!({"case": "sentence", "ids": ids})).unwrap();
    assert_eq!(crate::cmd::threads::thread_scans() - scans, 1, "the threads are gone through once");
    let mut expected = story.clone();
    expected[..1].make_ascii_uppercase();
    let read: String = frames.iter().map(|f| plain(&s, *f)).collect();
    assert_eq!(read, expected[..read.len()], "the frames read as one text");
}

/// Unlock All, Show All and Paste select the art they unlock, show or paste, except guide paths
/// while Lock Guides is on.
#[test]
fn unlock_all_show_all_and_paste_leave_locked_guide_paths_deselected() {
    let mut s = session();
    let (g, h) = (guide_path(&mut s, 0.0), guide_path(&mut s, 20.0));
    sel(&mut s, &[g]);
    s.execute("edit.copy", &json!({})).unwrap();
    s.execute("object.lock", &json!({})).unwrap();
    sel(&mut s, &[h]);
    s.execute("object.hide", &json!({})).unwrap();
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    assert_eq!(s.execute("object.unlockAll", &json!({})).unwrap()["count"], 1);
    assert!(selected(&s).is_empty(), "after Unlock All");
    assert_eq!(s.execute("object.showAll", &json!({})).unwrap()["count"], 1);
    assert!(selected(&s).is_empty(), "after Show All");
    s.execute("edit.paste", &json!({})).unwrap();
    assert!(selected(&s).is_empty(), "after Paste");
    // Lock Guides off: the pasted guide is selected.
    s.execute("view.guides.lock", &json!({"locked": false})).unwrap();
    s.execute("edit.paste", &json!({})).unwrap();
    let [copy] = selected(&s)[..] else { panic!("the pasted guide is selected") };
    assert!(crate::is_guide_path(&s.doc().unwrap().doc, copy));
}

/// A failed batch, a batch whose step panics and a canceled undo group bring back the selection from
/// before them, without the guide paths that Lock Guides locked inside them.
#[test]
fn a_failed_batch_and_a_canceled_undo_group_leave_locked_guides_deselected() {
    let mut s = session();
    let g = guide_path(&mut s, 0.0);
    sel(&mut s, &[g]);
    let steps = json!([{"command": "view.guides.lock", "params": {"locked": true}}, {"command": "object.isolate", "params": {}}]);
    assert!(s.execute("command.batch", &json!({"commands": steps})).is_err());
    assert!(s.guides_locked());
    assert!(selected(&s).is_empty(), "after the failed batch");
    s.execute("view.guides.lock", &json!({"locked": false})).unwrap();
    sel(&mut s, &[g]);
    let steps = json!([{"command": "view.guides.lock", "params": {"locked": true}}, {"command": "view.capsLock", "params": {"on": true}}]);
    crate::cmd::PANIC_IN.set(Some("view.capsLock"));
    assert!(matches!(s.execute("command.batch", &json!({"commands": steps})), Err(EngineError::Internal { .. })));
    assert!(s.guides_locked());
    assert!(selected(&s).is_empty(), "after the panic");
    s.execute("view.guides.lock", &json!({"locked": false})).unwrap();
    sel(&mut s, &[g]);
    s.execute("edit.undoGroup.begin", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": 10, "dy": 0})).unwrap();
    s.execute("view.guides.lock", &json!({"locked": true})).unwrap();
    s.execute("edit.undoGroup.end", &json!({"cancel": true})).unwrap();
    assert_eq!(bounds(&s, g).x0, 0.0);
    assert!(selected(&s).is_empty(), "after the canceled undo group");
}

/// A crop on the pixel grid and a trim keep the samples as the file stores them (gray or color, 8
/// or 16 bits), its compatible ICC profile and its resolution; a pixel-grid crop resampled to a
/// resolution keeps the compatible profile and gray. Undo brings the image back.
#[test]
fn crop_and_trim_keep_the_samples_depth_and_icc_profile() {
    use image::{DynamicImage, ImageEncoder as _, imageops::crop_imm};
    // A made-up ICC profile for color space `space`.
    let profile = |space: &[u8; 4]| {
        let mut icc = vec![7u8; 588];
        icc[..4].copy_from_slice(&588u32.to_be_bytes());
        icc[12..16].copy_from_slice(b"mntr");
        icc[16..20].copy_from_slice(space);
        icc[36..40].copy_from_slice(b"acsp");
        icc
    };
    // 40 × 30 px, transparent past the block at (10, 5)–(30, 25) px, its left column barely there.
    let v = |x: u32, y: u32| u16::try_from(0x1234 + x * 0x0403 + y * 0x0211).unwrap();
    let alpha = |x: u32, y: u32| match ((10..30).contains(&x) && (5..25).contains(&y), x) {
        (false, _) => 0,
        (true, 10) => 1,
        (true, _) => u16::MAX,
    };
    let rgba16 = image::ImageBuffer::from_fn(40, 30, |x, y| image::Rgba([v(x, y), v(y, x), u16::MAX - v(x, y), alpha(x, y)]));
    let graya16 = image::ImageBuffer::from_fn(40, 30, |x, y| image::LumaA([v(x, y), alpha(x, y)]));
    let rgba8 = image::RgbaImage::from_fn(40, 30, |x, y| image::Rgba([(v(x, y) >> 8) as u8, 9, 200, alpha(x, y).min(255) as u8]));
    let graya8 = image::GrayAlphaImage::from_fn(40, 30, |x, y| image::LumaA([(v(x, y) >> 8) as u8, alpha(x, y).min(255) as u8]));
    let rgb16 = image::ImageBuffer::from_fn(40, 30, |x, y| image::Rgb([v(x, y), v(y, x), 0x00FF]));
    let gray16 = image::ImageBuffer::from_fn(40, 30, |x, y| image::Luma([v(x, y)]));
    // (what, the pixels, the block cut out of them)
    let cases = [
        ("RGBA 16", DynamicImage::ImageRgba16(rgba16.clone()), DynamicImage::ImageRgba16(crop_imm(&rgba16, 10, 5, 20, 20).to_image())),
        ("gray and alpha 16", DynamicImage::ImageLumaA16(graya16.clone()), DynamicImage::ImageLumaA16(crop_imm(&graya16, 10, 5, 20, 20).to_image())),
        ("RGBA 8", DynamicImage::ImageRgba8(rgba8.clone()), DynamicImage::ImageRgba8(crop_imm(&rgba8, 10, 5, 20, 20).to_image())),
        ("gray and alpha 8", DynamicImage::ImageLumaA8(graya8.clone()), DynamicImage::ImageLumaA8(crop_imm(&graya8, 10, 5, 20, 20).to_image())),
        ("RGB 16", DynamicImage::ImageRgb16(rgb16.clone()), DynamicImage::ImageRgb16(crop_imm(&rgb16, 10, 5, 20, 20).to_image())),
        ("gray 16", DynamicImage::ImageLuma16(gray16.clone()), DynamicImage::ImageLuma16(crop_imm(&gray16, 10, 5, 20, 20).to_image())),
    ];
    for (what, px, want) in cases {
        let icc = profile(if px.color().has_color() { b"RGB " } else { b"GRAY" });
        let mut png = Vec::new();
        let mut enc = image::codecs::png::PngEncoder::new(&mut png);
        enc.set_icc_profile(icc.clone()).unwrap();
        px.write_with_encoder(enc).unwrap();
        let png = crate::cmd::fileio::ppi::with_png_resolution(&png, (144.0, 144.0));
        let mut s = Session::new();
        s.execute("document.open", &json!({"name": "art.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
        s.execute("select.all", &json!({})).unwrap();
        let img = selected(&s)[0];
        let stored = |s: &Session| {
            let NodeKind::Image(im) = node(s, img).kind else { panic!("an image") };
            s.doc().unwrap().doc.images[&im.key].bytes.clone()
        };
        let opened = stored(&s);
        let b = bounds(&s, img);
        let pt = b.width() / 40.0;
        let block = Rect::new(b.x0 + 10.0 * pt, b.y0 + 5.0 * pt, b.x0 + 30.0 * pt, b.y0 + 25.0 * pt);
        let rect = json!([block.x0, block.y0, block.width(), block.height()]);
        // Only an image with alpha has anything to trim.
        let runs = [(json!({ "rect": rect }), "crop"), (json!({"trim": true}), "trim")];
        for (p, run) in runs.into_iter().take(if px.color().has_alpha() { 2 } else { 1 }) {
            let case = format!("{what}, {run}");
            s.execute("object.cropImage", &p).unwrap();
            let bytes = stored(&s);
            let (cut, kept) = vectorcraft_doc::decode::decode_within(&bytes, crate::cmd::fileio::MAX_RASTER_ALLOC).unwrap().unwrap();
            assert!(cut == want, "{case}: {:?} pixels of {:?}", (cut.width(), cut.height()), cut.color());
            assert_eq!(kept.as_deref(), Some(icc.as_slice()), "{case}: the ICC profile");
            let ppi = crate::cmd::fileio::ppi::resolution(&bytes).unwrap_or_default();
            assert!((ppi.0 - 144.0).abs() < 0.1 && (ppi.1 - 144.0).abs() < 0.1, "{case}: {ppi:?} ppi");
            let c = bounds(&s, img);
            assert!(close(c.x0, block.x0) && close(c.y0, block.y0) && close(c.x1, block.x1) && close(c.y1, block.y1), "{case}: {c:?}");
            s.execute("edit.undo", &json!({})).unwrap();
            assert!(stored(&s) == opened, "{case}: undone");
        }
        s.execute("object.cropImage", &json!({"rect": rect, "ppi": 18.0 / pt})).unwrap();
        let bytes = stored(&s);
        let (cut, kept) = vectorcraft_doc::decode::decode_within(&bytes, crate::cmd::fileio::MAX_RASTER_ALLOC).unwrap().unwrap();
        assert_eq!((cut.width(), cut.height(), cut.color().has_color()), (5, 5, px.color().has_color()), "{what}, resampled");
        assert_eq!(kept.as_deref(), Some(icc.as_slice()), "{what}, resampled: the ICC profile");
    }
}

#[test]
fn crop_image_resampling_is_held_to_the_raster_allowance() {
    use crate::cmd::menucmds::check_resample_size;
    let max = crate::cmd::fileio::MAX_RASTER_ALLOC;
    // 40 bytes a pixel resampled to the same size (12 + 16 + 12).
    let side = ((max / 40) as f64).sqrt() as u32;
    assert!(check_resample_size(side, side, side, side).is_ok());
    let e = check_resample_size(side + 1, side + 1, side + 1, side + 1).unwrap_err().to_string();
    assert!(e.contains(&format!("an image of {0} × {0} pixels is too large to resample", side + 1)), "{e}");
    // A large source counts even when the result is small.
    let wide = ((max / 12) as f64).sqrt() as u32 + 1;
    assert!(check_resample_size(wide, wide, 1, 1).is_err());
    assert!(check_resample_size(u32::MAX, u32::MAX, u32::MAX, u32::MAX).is_err());
    assert!(check_resample_size(100, 100, 50, 50).is_ok());
}

/// Menus ask every frame whether the selection holds a path. Selected guides of one compound path look through it once
/// together.
#[test]
fn selected_guides_of_a_compound_path_look_through_it_once() {
    thread_local! {
        static COMPOUNDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    let mut s = session();
    let guides = ["M10 10 L90 10 L90 90 Z", "M30 30 L60 30 L60 60 Z"].map(|d| id_of(&s.execute("path.create", &json!({ "d": d })).unwrap()));
    sel(&mut s, &guides);
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    assert_eq!(s.execute("view.guides.make", &json!({})).unwrap()["count"], 2);
    sel(&mut s, &guides);
    let found = crate::cmd::has_selected_path_where(&s, |n| {
        COMPOUNDS.set(COMPOUNDS.get() + usize::from(matches!(n.kind, NodeKind::Compound { .. })));
        false
    });
    assert_eq!((found.unwrap_err().as_str(), COMPOUNDS.get()), ("select a path", 1));
}
