//! Colors that a mask was given in sRGB, and what new pixels do to the pixels that a mask hides.

use std::sync::Arc;

use image::{DynamicImage, GrayImage, Luma, Rgb, RgbImage, Rgba, RgbaImage};
use serde_json::json;
use vectorcraft_addons::image::ALLOWANCE;
use vectorcraft_addons::image::mask::NOTHING_SHOWN;
use vectorcraft_color::cms::{DISPLAY_P3, Intent, WIDE_GAMUT_RGB, icc_bytes};
use vectorcraft_doc::color_mask::ColorMask;
use vectorcraft_doc::{Document, ImageBlob, LinkedPixels, NodeId, NodeKind};

use super::super::super::REMOVE_BACKGROUND;
use super::super::super::tests::{linear_gray, tagged};
use super::super::{COLOR_MASK, MASK_NOT_MADE, REMOVE_COLOR_MASK};
use super::{
    RED, WHITE, doc, drawn, framed, hide_green, hide_white, image_of, linked, mask_of, masked_then_recolored, on_color, open, open_turned_jpeg,
    own_pixel, png, undo_len,
};
use crate::Session;

/// 12 × 10 gray pixels: the number `back`, with a block of the number `block` from (3, 3) to (9, 7).
fn gray_on(back: u8, block: u8) -> DynamicImage {
    DynamicImage::ImageLuma8(GrayImage::from_fn(12, 10, |x, y| Luma([if (3..9).contains(&x) && (3..7).contains(&y) { block } else { back }])))
}

/// Put the pixels of the file `blob` in the place of those of image `id`, as a relinked file does.
fn swap(s: &mut Session, id: NodeId, blob: ImageBlob) {
    s.edit("Swap", |d, _| {
        let key = blob.content_key();
        d.images.insert(key.clone(), blob);
        if let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind {
            im.key = key;
        }
        Ok(())
    })
    .unwrap();
}

/// The alpha that image `id` shows in its background and in its block.
fn back_and_block(d: &Document, id: NodeId) -> (u8, u8) {
    (drawn(d, id, 1, 1)[3], drawn(d, id, 4, 4)[3])
}

/// Whether `a` and `b` are at most one level apart on each channel.
fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 1)
}

/// A color given in sRGB hides the pixels that show it. The settings reported in sRGB have the color
/// as it was given, also once the document is saved and opened, though the 8-bit numbers that the
/// image has for it show as a color beside it. Giving these settings back changes nothing.
#[test]
fn a_color_given_in_srgb_is_reported_as_it_was_given() {
    let p3 = icc_bytes(DISPLAY_P3).unwrap();
    for (file, given, own) in
        [(tagged(on_color([90, 187, 86]), Some(&p3)), "#1ebe46", [90, 187, 86]), (tagged(gray_on(1, 128), Some(&linear_gray())), "#0a0a0a", [1; 3])]
    {
        let (mut s, id) = open(&file);
        let p = json!({"background": "colors", "colors": given, "colorSpace": "srgb", "tolerance": 1, "softness": 0});
        s.execute(COLOR_MASK, &p).unwrap();
        assert_eq!(back_and_block(doc(&s), id), (0, 255), "{given}");
        let colors = mask_of(doc(&s), id).unwrap().colors;
        assert!(colors.len() == 1 && near(colors[0], own), "{given}: {colors:?}, not {own:?}");
        let [r, g, b] = colors[0];
        assert_eq!(s.execute(COLOR_MASK, &json!({})).unwrap()["colors"], format!("#{r:02x}{g:02x}{b:02x}"), "the numbers of the image's pixels");

        let saved = vectorcraft_format::base64_encode(&vectorcraft_format::save_file(doc(&s)));
        let mut opened = Session::new();
        opened.execute("document.open", &json!({"name": "art.vectorcraft", "dataBase64": saved})).unwrap();
        for s in [&mut s, &mut opened] {
            s.execute("select.all", &json!({})).unwrap();
            let steps = undo_len(s);
            let mut settings = s.execute(COLOR_MASK, &json!({"colorSpace": "srgb"})).unwrap();
            assert_eq!(settings["colors"], given);
            settings.as_object_mut().unwrap().remove("masked");
            settings["colorSpace"] = json!("srgb");
            assert_eq!(s.execute(COLOR_MASK, &settings).unwrap()["changed"], 0, "{given}");
            assert_eq!(undo_len(s), steps, "{given}: no undo step");
        }
    }
}

/// Numbers of the image's own pixels replace a color given in sRGB, also when the mask has the same
/// numbers for that color. The color is then the one that they show: 1 in the linear gray image
/// shows as sRGB gray 13, which new pixels are compared with.
#[test]
fn numbers_of_the_pixels_replace_a_color_given_in_srgb() {
    let (mut s, id) = open(&tagged(gray_on(1, 200), Some(&linear_gray())));
    let mut p = json!({"background": "colors", "colors": "#0a0a0a", "colorSpace": "srgb", "tolerance": 0, "softness": 0});
    s.execute(COLOR_MASK, &p).unwrap();
    assert_eq!(mask_of(doc(&s), id).unwrap().colors, [[1; 3]]);

    p["colors"] = json!("#010101");
    p["colorSpace"] = json!("image");
    let steps = undo_len(&s);
    for (changed, added) in [(1, 1), (0, 1)] {
        assert_eq!(s.execute(COLOR_MASK, &p).unwrap()["changed"], changed);
        assert_eq!(undo_len(&s), steps + added);
    }
    assert_eq!(s.execute(COLOR_MASK, &json!({"colorSpace": "srgb"})).unwrap()["colors"], "#0d0d0d");
    swap(&mut s, id, ImageBlob::png(png(on_color([13; 3]))));
    assert_eq!(back_and_block(doc(&s), id), (0, 255));
}

/// A gray profile that only converts to sRGB gives a color the number that shows nearest to it. Its
/// lightness is 100 × the number, and sRGB gray 128 has a lightness of 53.585, which 137 of 255 is.
#[test]
fn a_gray_profile_nothing_converts_into_takes_the_number_nearest_to_the_color() {
    let icc = crate::cmd::fileio::tests_psdread::one_way_gray_profile();
    let profile = vectorcraft_doc::source_icc::source_profile(Some(&icc), false).unwrap();
    assert!(profile.from_srgb([0.5; 3], Intent::RelativeColorimetric).is_none(), "the fixture has no inverse");
    let (mut s, id) = open(&tagged(gray_on(137, 20), Some(&icc)));
    s.execute(COLOR_MASK, &json!({"background": "colors", "colors": "#808080", "colorSpace": "srgb", "tolerance": 1, "softness": 0})).unwrap();
    assert_eq!(back_and_block(doc(&s), id), (0, 255));
    let colors = mask_of(doc(&s), id).unwrap().colors;
    assert!(colors.len() == 1 && near(colors[0], [137; 3]), "{colors:?}");
}

/// New pixels in another color space keep hidden what shows as the mask's color, from and to gray
/// profiles too. The color stays the one that the mask was given: sRGB gray 10 is the number 1 in the
/// linear gray image, which shows as 13, and 10 again in the image after it. The pixels that the mask
/// was made from tell what its numbers stand for when the document lost the masked ones.
#[test]
fn a_mask_follows_its_color_through_images_of_different_profiles() {
    let (p3, wide) = (icc_bytes(DISPLAY_P3).unwrap(), icc_bytes(WIDE_GAMUT_RGB).unwrap());
    for lost in [false, true] {
        let (mut s, id) = open(&png(on_color([10; 3])));
        s.execute(COLOR_MASK, &json!({"background": "colors", "colors": "#0a0a0a", "tolerance": 0, "softness": 0})).unwrap();
        for (name, file) in [
            ("linear gray", tagged(gray_on(1, 200), Some(&linear_gray()))),
            ("Display P3", tagged(on_color([10; 3]), Some(&p3))),
            ("wide gamut", tagged(on_color([18; 3]), Some(&wide))),
        ] {
            if lost {
                let masked = mask_of(doc(&s), id).unwrap().key;
                assert!(Arc::make_mut(&mut s.doc_mut().unwrap().doc).images.remove(&masked).is_some());
            }
            swap(&mut s, id, ImageBlob::png(file));
            assert_eq!(back_and_block(doc(&s), id), (0, 255), "{name}, without the masked pixels: {lost}");
            let shown = s.execute(COLOR_MASK, &json!({"colorSpace": "srgb"})).unwrap();
            assert_eq!(shown["colors"], "#0a0a0a", "{name}, without the masked pixels: {lost}");
        }
    }
}

/// A color that sRGB has no room for stays what it is in new pixels of a space that nothing converts
/// into: the green of Display P3 is the green of a space with the same corners. Through sRGB it would
/// be about (48, 249, 51) there.
#[test]
fn a_color_outside_srgb_stays_outside_it_in_a_profile_nothing_converts_into() {
    let (p3, scanner) = (icc_bytes(DISPLAY_P3).unwrap(), crate::cmd::fileio::tests_psdread::one_way_wide_profile());
    let (mut s, id) = open(&tagged(on_color([0, 255, 0]), Some(&p3)));
    s.execute(COLOR_MASK, &json!({"background": "colors", "colors": "#00ff00", "tolerance": 3, "softness": 0})).unwrap();
    swap(&mut s, id, ImageBlob::png(tagged(on_color([0, 255, 0]), Some(&scanner))));
    assert_eq!(back_and_block(doc(&s), id), (0, 255));
    let colors = mask_of(doc(&s), id).unwrap().colors;
    assert!(colors.len() == 1 && colors[0].iter().zip([0u8, 255, 0]).all(|(c, green)| c.abs_diff(green) <= 3), "{colors:?}");
}

/// Crop Image between pixels draws the image, in sRGB. The color of the mask is then the one of the
/// drawn pixels.
#[test]
fn a_drawn_crop_gives_the_mask_the_color_in_srgb() {
    let p3 = icc_bytes(DISPLAY_P3).unwrap();
    let (mut s, id) = linked("art", ImageBlob::png(tagged(on_color([90, 187, 86]), Some(&p3))));
    s.execute(COLOR_MASK, &json!({"background": "colors", "colors": "#1ebe46", "colorSpace": "srgb", "tolerance": 1, "softness": 0})).unwrap();
    s.execute("object.cropImage", &json!({"rect": [0.5, 0.5, 6, 5]})).unwrap();
    let d = doc(&s);
    let [r, g, b, _] = own_pixel(d, id, 1, 1);
    assert!(near([r, g, b], [31, 190, 70]), "the background as it showed: {:?}", [r, g, b]);
    assert_eq!(mask_of(d, id).unwrap().colors, [[30, 190, 70]]);
    assert_eq!(back_and_block(d, id), (0, 255));
}

/// Remove Background clears the pixels that a color mask shows as it clears the image's own. The
/// hidden ones stay hidden, also when a recolor took their color away from the mask's, and a copy of
/// the image without the mask shows them. It is one undo step.
#[test]
fn remove_background_keeps_the_hidden_pixels_hidden() {
    let columns = RgbaImage::from_fn(12, 10, |x, _| Rgba([[5, 250, 5, 255], WHITE, RED][x as usize / 4]));
    let (mut s, id) = masked_then_recolored(columns, &hide_green(), &[json!({"#05fa05": "#0000ff"})]);
    s.execute("edit.duplicate", &json!({})).unwrap();
    let copy = s.doc().unwrap().selection.objects[0];
    s.execute(REMOVE_COLOR_MASK, &json!({"ids": [copy.0]})).unwrap();
    let (before, steps) = (doc(&s).clone(), undo_len(&s));

    let mut p = hide_white();
    p["ids"] = json!([copy.0, id.0]);
    assert_eq!(s.execute(REMOVE_BACKGROUND, &p).unwrap()["changed"], 2);
    assert_eq!(undo_len(&s), steps + 1);
    let d = doc(&s);
    assert_eq!((own_pixel(d, id, 2, 5), own_pixel(d, id, 6, 5)[3]), ([0, 0, 255, 255], 0), "the image's own pixels");
    assert_eq!((image_of(d, copy).key, mask_of(d, copy)), (image_of(d, id).key, None), "the copy has the same");
    let (m, old) = (mask_of(d, id).unwrap(), mask_of(&before, id).unwrap());
    let (_, _, shown) = d.images[&m.key].rgba().unwrap();
    assert_eq!([2, 6, 10].map(|x| shown[(5 * 12 + x) * 4 + 3]), [0, 0, 255], "what the mask shows");
    assert_eq!(m.from, image_of(d, id).key);
    assert_eq!(ColorMask { key: old.key.clone(), from: old.from.clone(), ..m }, old, "the mask's settings");

    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(doc(&s).layers, before.layers);
}

/// Objects that show one image keep the pixels hidden that their own masks hide when Remove
/// Background clears the image for all of them.
#[test]
fn remove_background_keeps_each_mask_of_one_image() {
    let columns = RgbaImage::from_fn(16, 10, |x, _| Rgba([[0, 255, 0, 255], [0, 0, 255, 255], WHITE, RED][x as usize / 4]));
    let (mut s, id) = open(&png(DynamicImage::ImageRgba8(columns)));
    s.execute("edit.duplicate", &json!({})).unwrap();
    let ids = [id, s.doc().unwrap().selection.objects[0]];
    for (id, color) in ids.into_iter().zip(["#00ff00", "#0000ff"]) {
        let p = json!({"ids": [id.0], "background": "colors", "colors": color, "tolerance": 0, "softness": 0});
        s.execute(COLOR_MASK, &p).unwrap();
    }
    let mut p = hide_white();
    p["ids"] = json!(ids.map(|id| id.0));
    assert_eq!(s.execute(REMOVE_BACKGROUND, &p).unwrap()["ids"], p["ids"]);
    let d = doc(&s);
    let shown = ids.map(|id| {
        let (_, _, shown) = d.images[&mask_of(d, id).unwrap().key].rgba().unwrap();
        [2, 6, 10, 14].map(|x| shown[(5 * 16 + x) * 4 + 3])
    });
    assert_eq!(shown, [[0, 255, 0, 255], [255, 0, 0, 255]]);
}

/// Remove Background clears pixels that the color mask hides already, though the image shows the same
/// before and after. They stay clear when the mask is taken off.
#[test]
fn remove_background_clears_pixels_that_are_hidden_already() {
    let (mut s, id) = open(&png(on_color([0, 255, 0])));
    s.execute(COLOR_MASK, &hide_green()).unwrap();
    let p = json!({"background": "colors", "colors": "#00ff00", "contiguous": false, "tolerance": 0, "softness": 0});
    assert_eq!(s.execute(REMOVE_BACKGROUND, &p).unwrap()["changed"], 1);
    assert_eq!(back_and_block(doc(&s), id), (0, 255), "with the mask");
    s.execute(REMOVE_COLOR_MASK, &json!({})).unwrap();
    assert_eq!((mask_of(doc(&s), id), back_and_block(doc(&s), id)), (None, (0, 255)), "without it");
}

/// Remove Background is refused when all that the color mask shows is background, and when the mask
/// hides every pixel already, as after a crop to hidden ones: only hidden pixels would be left.
#[test]
fn remove_background_refuses_an_image_that_would_show_nothing() {
    let (green, near_green) = ([0, 255, 0, 255], [5, 250, 5, 255]);
    for (columns, cropped, cleared) in [([green, green, WHITE], false, "#ffffff"), ([near_green, green, RED], true, "#05fa05")] {
        let (mut s, _) = open(&png(DynamicImage::ImageRgba8(RgbaImage::from_fn(12, 10, |x, _| Rgba(columns[x as usize / 4])))));
        s.execute(COLOR_MASK, &hide_green()).unwrap();
        if cropped {
            s.execute("object.cropImage", &json!({"rect": [0, 0, 8, 10]})).unwrap();
        }
        let (before, steps) = (doc(&s).clone(), undo_len(&s));
        let p = json!({"background": "colors", "colors": cleared, "contiguous": false, "tolerance": 0, "softness": 0});
        let e = s.execute(REMOVE_BACKGROUND, &p).unwrap_err().to_string();
        assert!(e.contains(NOTHING_SHOWN), "{cleared}: {e}");
        assert_eq!((&doc(&s).layers, undo_len(&s)), (&before.layers, steps), "{cleared}");
    }
}

/// The bytes that 12 × 10 pixels of 8-bit RGBA take to change, less one: 22 for each pixel. Pixels
/// without an alpha channel take one byte less each.
const TOO_FEW_BYTES: u64 = 12 * 10 * 22 - 1;

/// Remove Background is refused when the image is small enough to change and the pixels that its mask
/// shows, which have an alpha channel, are not.
#[test]
fn remove_background_refuses_masked_pixels_that_are_too_large() {
    let columns = RgbImage::from_fn(12, 10, |x, _| Rgb([[0, 255, 0], [255; 3], [200, 0, 0]][x as usize / 4]));
    let (mut s, _) = open(&png(DynamicImage::ImageRgb8(columns)));
    s.execute(COLOR_MASK, &hide_green()).unwrap();
    let (before, steps) = (doc(&s).clone(), undo_len(&s));
    ALLOWANCE.set(Some(TOO_FEW_BYTES));
    let refused = s.execute(REMOVE_BACKGROUND, &hide_white());
    ALLOWANCE.set(None);
    let e = refused.unwrap_err().to_string();
    assert!(e.contains("an image of 12 × 10 pixels is too large to change"), "{e}");
    assert_eq!((&doc(&s).layers, undo_len(&s)), (&before.layers, steps));
    assert_eq!(s.execute(REMOVE_BACKGROUND, &hide_white()).unwrap()["changed"], 1, "within the allowance");
}

/// An image whose color mask can't follow a recolor, because its pixels are too many to mask, is not
/// recolored: it would show the pixels that the mask hides.
#[test]
fn a_recolor_that_a_mask_cannot_follow_is_refused() {
    let (mut s, id) = open(&png(on_color([0, 255, 0])));
    s.execute(COLOR_MASK, &hide_green()).unwrap();
    let (before, steps) = (doc(&s).clone(), undo_len(&s));
    ALLOWANCE.set(Some(TOO_FEW_BYTES));
    let refused = s.execute("edit.colors.invert", &json!({}));
    ALLOWANCE.set(None);
    let e = refused.unwrap_err().to_string();
    assert!(e.contains("an image of 12 × 10 pixels is too large for its color mask to follow the new colors"), "{e}");
    assert_eq!((&doc(&s).layers, undo_len(&s)), (&before.layers, steps));
    s.execute("edit.colors.invert", &json!({})).unwrap();
    assert_eq!((back_and_block(doc(&s), id), undo_len(&s)), ((0, 255), steps + 1), "within the allowance");
}

/// A recolor reads what the mask hides of an image with an EXIF orientation from the mask's settings.
/// The masked pixels, which it does not read then, can be too large to change.
#[test]
fn a_recolor_does_not_count_masked_pixels_that_it_does_not_read() {
    let (mut s, id) = open_turned_jpeg();
    s.execute(COLOR_MASK, &hide_green()).unwrap();
    // A byte less than the masked pixels take. The JPEG and the indexed image have no transparency and
    // take less.
    ALLOWANCE.set(Some(32 * 16 * 22 - 1));
    let recolored = s.execute("edit.colors.toIndexed", &json!({"reduction": "gray", "dither": "none"}));
    ALLOWANCE.set(None);
    assert_eq!(recolored.unwrap()["changed"], 1);
    assert_eq!([4, 28].map(|x| drawn(doc(&s), id, x, 4)[3]), [255, 0]);
}

/// The RGB PNG `png` with `color` as its transparent color, which is decoded as an alpha channel.
fn with_transparent_color(png: &[u8], color: [u8; 3]) -> Vec<u8> {
    let chunk = [&b"tRNS"[..], &color.map(|v| [0, v]).concat()[..]].concat();
    let crc = crc32fast::hash(&chunk).to_be_bytes();
    // The chunk follows the signature and the header.
    [&png[..33], &6u32.to_be_bytes()[..], &chunk[..], &crc[..], &png[33..]].concat()
}

/// A mask hides nothing while its image is too large to mask. Crop Image, and a recolor to pixels
/// that take fewer bytes, make the image small enough, and the mask hides its colors again. RGB
/// pixels with a transparent color, and those of a GIF without one, take as many bytes as ones with
/// an alpha channel.
#[test]
fn a_mask_returns_when_its_image_is_no_longer_too_large() {
    let mut dotted = on_color([0, 255, 0]).into_rgba8();
    dotted.put_pixel(5, 5, Rgba([0, 0, 200, 255]));
    let palette: [[u8; 3]; 3] = [[0, 255, 0], [200, 0, 0], [0, 0, 200]];
    let indices: Vec<u8> = dotted.pixels().map(|p| palette.iter().position(|c| c[..] == p.0[..3]).unwrap() as u8).collect();
    let gif = craft_image_codecs::web::encode_gif_indexed(12, 10, &indices, &palette, None, false).unwrap();
    let gif = ImageBlob::new("image/gif", gif);
    let dotted = DynamicImage::ImageRgba8(dotted);
    let keyed = ImageBlob::png(with_transparent_color(&png(DynamicImage::ImageRgb8(dotted.to_rgb8())), [1, 2, 3]));
    let dotted = ImageBlob::png(png(dotted));
    let (crop, index) = (json!({"rect": [0, 0, 6, 5]}), json!({"reduction": "gray", "dither": "none"}));
    for (case, file, command, params) in [
        ("cropped", &dotted, "object.cropImage", &crop),
        ("recolored", &dotted, "edit.colors.toIndexed", &index),
        ("with a transparent color, cropped", &keyed, "object.cropImage", &crop),
        ("a GIF, cropped", &gif, "object.cropImage", &crop),
    ] {
        let (mut s, id) = open(&png(on_color([0, 255, 0])));
        s.execute(COLOR_MASK, &hide_green()).unwrap();
        ALLOWANCE.set(Some(TOO_FEW_BYTES));
        swap(&mut s, id, file.clone());
        let large = back_and_block(doc(&s), id);
        let made = s.execute(command, params);
        ALLOWANCE.set(None);
        made.unwrap();
        assert_eq!((large, back_and_block(doc(&s), id)), ((255, 255), (0, 255)), "{case}");
    }
}

/// Masked pixels without the profile of the image's own, as earlier versions saved them for some files, have the
/// mask's colors in their numbers. Remove Background leaves the color that the mask reports as it is.
#[test]
fn remove_background_keeps_the_color_of_a_mask_in_another_profile() {
    let p3 = icc_bytes(DISPLAY_P3).unwrap();
    let column = |x: u32| [[90, 187, 86], [255; 3], [200, 0, 0]][(x as usize / 4).min(2)];
    let (mut s, id) = open(&tagged(DynamicImage::ImageRgb8(RgbImage::from_fn(12, 10, |x, _| Rgb(column(x)))), Some(&p3)));
    s.execute(COLOR_MASK, &json!({"background": "colors", "colors": "#5abb56", "tolerance": 1, "softness": 0})).unwrap();
    let masked = mask_of(doc(&s), id).unwrap().key;
    s.edit("Masked pixels in sRGB", |d, _| {
        let (_, _, shown) = d.images[&masked].rgba().unwrap();
        let plain = RgbaImage::from_raw(12, 10, shown.to_vec()).unwrap();
        *d.images.get_mut(&masked).unwrap() = ImageBlob::png(png(DynamicImage::ImageRgba8(plain)));
        // Display P3 (90, 187, 86) shows as this sRGB color.
        d.node_mut(id).unwrap().extras_mut().color_mask.as_deref_mut().unwrap().colors = vec![[30, 190, 70]];
        Ok(())
    })
    .unwrap();
    let report = |s: &mut Session| s.execute(COLOR_MASK, &json!({"ids": [id.0]})).unwrap()["colors"].clone();
    let before = report(&mut s);
    assert_eq!(before, "#5abb56");
    assert_eq!(s.execute(REMOVE_BACKGROUND, &hide_white()).unwrap()["changed"], 1);
    assert_eq!(report(&mut s), before);
    let d = doc(&s);
    let (_, _, shown) = d.images[&mask_of(d, id).unwrap().key].rgba().unwrap();
    assert_eq!([2, 6, 10].map(|x| shown[(5 * 12 + x) * 4 + 3]), [0, 0, 255]);
}

/// Remove Background makes the mask again for the cleared image when the saved masked pixels can't be
/// used, as they can't be read or are of another size than the image. The pixels that the mask was
/// made from tell its numbers when the masked ones can't be read.
#[test]
fn remove_background_makes_masked_pixels_it_cannot_use_again() {
    let p3 = icc_bytes(DISPLAY_P3).unwrap();
    let columns = |width| {
        let column = |x: u32| [[90, 187, 86], [255; 3], [200, 0, 0]][(x as usize / 4).min(2)];
        tagged(DynamicImage::ImageRgb8(RgbImage::from_fn(width, 10, |x, _| Rgb(column(x)))), Some(&p3))
    };
    for (case, unusable) in [("not an image", b"not an image".to_vec()), ("a wider image", columns(13))] {
        let (mut s, id) = open(&columns(12));
        s.execute(COLOR_MASK, &json!({"background": "colors", "colors": "#5abb56", "tolerance": 1, "softness": 0})).unwrap();
        let masked = mask_of(doc(&s), id).unwrap().key;
        s.edit("Damage", |d, _| {
            *d.images.get_mut(&masked).unwrap() = ImageBlob::png(unusable);
            Ok(())
        })
        .unwrap();
        assert_eq!(s.execute(REMOVE_BACKGROUND, &hide_white()).unwrap()["changed"], 1, "{case}");
        let d = doc(&s);
        let m = mask_of(d, id).unwrap();
        assert_eq!(m.from, image_of(d, id).key, "{case}");
        let (_, _, shown) = d.images[&m.key].rgba().unwrap();
        assert_eq!([2, 6, 10].map(|x| shown[(5 * 12 + x) * 4 + 3]), [0, 0, 255], "{case}");
    }
}

/// A linked file whose new pixels would all be hidden shows them all. Update Links, Relink, Embed,
/// and opening a document that reads the file again all report it in their replies.
#[test]
fn new_pixels_that_a_mask_cannot_hide_give_a_warning() {
    let dir = crate::tests_links::Folder::new("color-mask-lost");
    let pic = dir.file("art.png");
    crate::tests_links::write(&pic, &halves());
    let mut s = crate::tests_links::session();
    let id = crate::tests_links::place(&mut s, &pic);
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    let saved = dir.file("art.vectorcraft");
    crate::tests_links::save(&mut s, &saved);

    let replacement = dir.file("white.png");
    crate::tests_links::write(&replacement, &all_white());
    let r = s.execute("links.relink", &json!({"ids": [id.0], "path": replacement})).unwrap();
    assert_eq!(r["warnings"], json!([MASK_NOT_MADE]), "{r}");
    assert_eq!(drawn(doc(&s), id, 1, 1), WHITE);
    crate::tests_links::open(&mut s, &saved);

    crate::tests_links::write(&pic, &all_white());
    let r = s.execute("links.update", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(r["warnings"], json!([MASK_NOT_MADE]), "{r}");
    assert_eq!(drawn(doc(&s), id, 1, 1), WHITE);

    s.execute("prefs.set", &json!({"key": "updateLinks", "value": "automatically"})).unwrap();
    let r = crate::tests_links::open(&mut s, &saved);
    assert!(r["warnings"].as_array().unwrap().contains(&json!(MASK_NOT_MADE)), "{r}");
    assert_eq!(drawn(doc(&s), id, 1, 1), WHITE);

    // Embed reads the file of an image that shows its preview.
    std::fs::remove_file(&pic).unwrap();
    crate::tests_links::open(&mut s, &saved);
    assert!(doc(&s).images[&image_of(doc(&s), id).key].is_proxy(), "the document shows the preview");
    assert_eq!(drawn(doc(&s), id, 1, 1)[3], 0);
    crate::tests_links::write(&pic, &all_white());
    let r = s.execute("links.embed", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(r["warnings"], json!([MASK_NOT_MADE]), "{r}");
    assert_eq!(drawn(doc(&s), id, 1, 1), WHITE);
}

/// Replace Image puts new pixels in an embedded image. Its reply warns too when the mask can't hide
/// them.
#[test]
fn replaced_pixels_that_a_mask_cannot_hide_give_a_warning() {
    let (mut s, id) = open(&framed());
    s.execute(COLOR_MASK, &hide_white()).unwrap();
    assert_eq!(drawn(doc(&s), id, 1, 1)[3], 0);
    let data = vectorcraft_format::base64_encode(&all_white());
    let r = s.execute("links.replaceEmbedded", &json!({"ids": [id.0], "dataBase64": data})).unwrap();
    assert_eq!(r["warning"], MASK_NOT_MADE, "{r}");
    assert_eq!(drawn(doc(&s), id, 1, 1), WHITE);
}

/// A mask that hides none of an image's pixels takes nothing away when it can't be made for the new
/// ones. The reply has no warning then, and the mask keeps its settings.
#[test]
fn new_pixels_under_a_mask_that_hid_nothing_give_no_warning() {
    let dir = crate::tests_links::Folder::new("color-mask-nothing-hidden");
    let pic = dir.file("art.png");
    crate::tests_links::write(&pic, &png(on_color([0, 0, 255])));
    let mut s = crate::tests_links::session();
    let id = crate::tests_links::place(&mut s, &pic);
    assert_eq!(s.execute(COLOR_MASK, &hide_white()).unwrap()["hidden"], 0);
    let mask = mask_of(doc(&s), id).unwrap();

    crate::tests_links::write(&pic, &all_white());
    let r = s.execute("links.update", &json!({"ids": [id.0]})).unwrap();
    assert_eq!((&r["updated"], r.get("warnings"), r.get("warning")), (&json!([id.0]), None, None), "{r}");
    let key = image_of(doc(&s), id).key;
    assert_eq!(mask_of(doc(&s), id).unwrap(), ColorMask { key: key.clone(), from: key, ..mask });
    assert_eq!(drawn(doc(&s), id, 1, 1), WHITE);
}

/// 300 × 10 pixels, white in the left half and red in the right half. They are larger than a preview,
/// so a document that links them is saved with one.
fn halves() -> Vec<u8> {
    png(DynamicImage::ImageRgba8(RgbaImage::from_fn(300, 10, |x, _| Rgba(if x < 150 { WHITE } else { RED }))))
}

/// 12 × 10 white pixels, which a mask that hides white can't be made for.
fn all_white() -> Vec<u8> {
    png(DynamicImage::ImageRgba8(RgbaImage::from_pixel(12, 10, Rgba(WHITE))))
}

/// Update Links gives the same warning for an image in the art of a stored brush, and for one in the
/// layers that it updates together with the brush.
#[test]
fn new_pixels_in_stored_brush_art_that_a_mask_cannot_hide_give_a_warning() {
    for in_layers in [true, false] {
        let dir = crate::tests_links::Folder::new("color-mask-lost-brush");
        let pic = dir.file("art.png");
        crate::tests_links::write(&pic, &framed());
        let mut s = crate::tests_links::session();
        let id = crate::tests_links::place(&mut s, &pic);
        s.execute(COLOR_MASK, &hide_white()).unwrap();
        s.execute("brush.new", &json!({"type": "scatter", "name": "Masked", "ids": [id.0]})).unwrap();
        if !in_layers {
            s.execute("edit.clear", &json!({"ids": [id.0]})).unwrap();
        }
        crate::tests_links::write(&pic, &all_white());
        let list = s.execute("links.list", &json!({})).unwrap();
        let ids: Vec<_> = list["links"].as_array().unwrap().iter().map(|row| row["id"].clone()).collect();
        assert_eq!(ids.len(), 1 + usize::from(in_layers), "{list}");
        let r = s.execute("links.update", &json!({"ids": ids})).unwrap();
        assert_eq!(r["warnings"], json!([MASK_NOT_MADE]), "in the layers too: {in_layers}: {r}");
    }
}

/// Unembed to a WebP file makes the mask again, as the image then has that file's bytes. An image
/// cropped to hidden pixels alone shows them, as a mask can't hide every pixel, and the reply says so.
/// Unembed to a folder says so too: the file of an image with an EXIF orientation has none, and the
/// image is too large to mask.
#[test]
fn unembedding_pixels_that_a_mask_cannot_hide_again_gives_a_warning() {
    let (mut s, id) = open(&png(on_color([0, 255, 0])));
    s.execute(COLOR_MASK, &hide_green()).unwrap();
    s.execute("object.cropImage", &json!({"rect": [0, 0, 2, 2]})).unwrap();
    assert_eq!(drawn(doc(&s), id, 1, 1)[3], 0, "only hidden pixels are left");
    let dir = crate::tests_links::Folder::new("color-mask-unembed");
    let r = s.execute("links.unembed", &json!({"id": id.0, "path": dir.file("green.webp")})).unwrap();
    assert_eq!(r["warnings"], json!([MASK_NOT_MADE]), "{r}");
    assert_eq!(drawn(doc(&s), id, 1, 1), [0, 255, 0, 255]);

    let (mut s, id) = open_turned_jpeg();
    s.execute(COLOR_MASK, &hide_green()).unwrap();
    assert_eq!(drawn(doc(&s), id, 28, 4)[3], 0, "the green is hidden");
    ALLOWANCE.set(Some(1));
    let unembedded = s.execute("links.unembed", &json!({"ids": [id.0], "folder": dir.0.to_str().unwrap()}));
    ALLOWANCE.set(None);
    let r = unembedded.unwrap();
    assert_eq!(r["warnings"], json!([MASK_NOT_MADE]), "{r}");
    assert_eq!(drawn(doc(&s), id, 28, 4)[3], 255);
}

/// Unembed in the format that the image is stored in, to a file or to a folder, keeps the mask as it
/// is. An image cropped to hidden pixels alone keeps them hidden, though no mask can be made for them
/// again.
#[test]
fn unembedding_an_image_as_it_is_stored_keeps_its_mask() {
    let dir = crate::tests_links::Folder::new("color-mask-unembed-stored");
    for to in [json!({"path": dir.file("green.png")}), json!({"folder": dir.0.to_str().unwrap()})] {
        let (mut s, id) = open(&png(on_color([0, 255, 0])));
        s.execute(COLOR_MASK, &hide_green()).unwrap();
        s.execute("object.cropImage", &json!({"rect": [0, 0, 2, 2]})).unwrap();
        let (own, mask) = (image_of(doc(&s), id).key, mask_of(doc(&s), id).unwrap());
        let mut p = to.clone();
        p["ids"] = json!([id.0]);
        let r = s.execute("links.unembed", &p).unwrap();
        assert_eq!(r.get("warnings"), None, "{r}");
        let key = image_of(doc(&s), id).key;
        assert_ne!(key, own, "{to}: the image has the key of its file");
        assert_eq!(mask_of(doc(&s), id).unwrap(), ColorMask { from: key, ..mask }, "{to}");
        assert_eq!(drawn(doc(&s), id, 1, 1)[3], 0, "{to}");
    }
}

/// A document can be left with no more than the preview of a linked file, which does not tell the
/// file's profile. A mask that hides none of its pixels then still reports its color, and hides what
/// shows as it in the pixels that the file has later. Numbers that show as the color in these, as
/// they do with the old profile, stay as they are.
#[test]
fn a_mask_knows_its_color_without_the_profile_of_the_file() {
    let p3 = icc_bytes(DISPLAY_P3).unwrap();
    // Larger than a preview, and red in the right half.
    let picture = |[r, g, b]: [u8; 3], icc: Option<&[u8]>| {
        tagged(DynamicImage::ImageRgba8(RgbaImage::from_fn(300, 10, |x, _| Rgba(if x < 150 { [r, g, b, 255] } else { RED }))), icc)
    };
    for (given, space, left, icc) in
        [("#1ebe46", "srgb", [30, 190, 70], None), ("#5abb56", "image", [30, 190, 70], None), ("#00ff00", "image", [0, 255, 0], Some(&*p3))]
    {
        let dir = crate::tests_links::Folder::new("color-mask-preview");
        let (pic, saved) = (dir.file("art.png"), dir.file("art.vectorcraft"));
        crate::tests_links::write(&pic, &picture([200, 0, 0], Some(&*p3)));
        let mut s = crate::tests_links::session();
        let id = crate::tests_links::place(&mut s, &pic);
        let mut p = json!({"background": "colors", "colors": given, "colorSpace": space, "tolerance": 1, "softness": 0});
        assert_eq!(s.execute(COLOR_MASK, &p).unwrap()["hidden"], 0, "{given}");
        crate::tests_links::save(&mut s, &saved);
        std::fs::remove_file(&pic).unwrap();
        crate::tests_links::open(&mut s, &saved);
        assert!(doc(&s).images[&image_of(doc(&s), id).key].is_proxy(), "the document shows the preview");
        p = json!({"ids": [id.0], "colorSpace": space});
        assert_eq!(s.execute(COLOR_MASK, &p).unwrap()["colors"], given);

        crate::tests_links::write(&pic, &picture(left, icc));
        s.execute("links.update", &json!({"ids": [id.0]})).unwrap();
        assert_eq!([1, 200].map(|x| drawn(doc(&s), id, x, 1)[3]), [0, 255], "{given}");
    }
}

/// An export reads a linked file that is back in place of the preview that the document shows. Two
/// links with different color rules share the preview, so one of them gets an image of its own, and
/// its mask is made again. The reply says once when that can't be done. A print job and its preview read the file in
/// the same way and say it too.
#[test]
fn an_export_warns_of_a_mask_that_it_cannot_make_again() {
    let dir = crate::tests_links::Folder::new("color-mask-export");
    let (photo, saved) = (dir.file("photo.png"), dir.file("art.vectorcraft"));
    crate::tests_links::write(&photo, &halves());
    let mut s = crate::tests_links::session();
    let ids = [(); 2].map(|()| crate::tests_links::place(&mut s, &photo));
    let mut p = hide_white();
    p["ids"] = json!(ids.map(|id| id.0));
    assert_eq!(s.execute(COLOR_MASK, &p).unwrap()["changed"], 2);
    let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let NodeKind::Image(im) = &mut d.node_mut(ids[1]).unwrap().kind else { panic!("an image") };
    im.link.as_mut().unwrap().pixels = LinkedPixels::Numbers { rgb: DISPLAY_P3.to_owned() };
    crate::tests_links::save(&mut s, &saved);
    std::fs::remove_file(&photo).unwrap();
    crate::tests_links::open(&mut s, &saved);
    assert_eq!(ids.map(|id| doc(&s).images[&image_of(doc(&s), id).key].is_proxy()), [true; 2], "the document shows the preview");
    crate::tests_links::write(&photo, &halves());

    for (allowance, warnings) in [(None, 0), (Some(300 * 10 * 22 - 1), 1)] {
        for (command, params) in [
            ("document.serialize", json!({"format": "pdf", "preserveEditing": false})),
            ("document.serialize", json!({"format": "vectorcraft", "version": vectorcraft_format::PLACED_SINCE - 1, "includeLinked": true})),
            ("document.serialize", json!({"format": "vectorcraft", "version": vectorcraft_format::PLACED_SINCE - 1, "includeLinked": false})),
            ("file.print", json!({"format": "pdf"})),
            ("file.print", json!({"format": "postscript"})),
            ("print.preview", json!({})),
        ] {
            ALLOWANCE.set(allowance);
            let exported = s.execute(command, &params);
            ALLOWANCE.set(None);
            let r = &exported.unwrap()["warnings"];
            let said = r.as_array().map_or(0, |all| all.iter().filter(|w| **w == MASK_NOT_MADE).count());
            assert_eq!(said, warnings, "{command} {params}, {allowance:?}: {r}");
        }
    }
}
