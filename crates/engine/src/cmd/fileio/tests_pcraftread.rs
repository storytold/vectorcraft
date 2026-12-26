//! Reading `.pcraft` documents built here from scratch (a hand-written manifest, PNG previews
//! encoded here and layers whose surfaces are one default pixel, one with a tile over it, in a
//! stored ZIP archive). The full-size composite is used when the bundle has one. Otherwise,
//! visible Normal raster layers are combined at the canvas's size if possible. The preview is
//! the fallback, with a note when it is smaller than the canvas. Damaged and unreadable bundles
//! are refused with a message.

use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};

use super::*;

/// A surface of one `pixel` (hex of its bytes) everywhere, in `sample` (U8 or U16).
fn surface(sample: &str, mode: &str, alpha: bool, pixel: &str) -> String {
    format!(r#"{{"format":{{"mode":"{mode}","sample":"{sample}","alpha":{alpha}}},"default":"{pixel}","tiles":[]}}"#)
}

/// An 8-bit RGBA surface of one pixel everywhere.
fn rgba8(p: [u8; 4]) -> String {
    surface("U8", "Rgb", true, &p.iter().map(|b| format!("{b:02x}")).collect::<String>())
}

/// Effects that are on, with none in the list.
const NO_EFFECTS: &str = r#"{"enabled":true,"items":[],"psd_raw":null}"#;

/// A layer: `visible`, `blend`, `opacity`, `content`, its `mask` and `effects` (JSON), and `extra`
/// members (each `,"key":value`).
fn layer_with(visible: bool, blend: &str, opacity: f32, content: &str, mask: &str, effects: &str, extra: &str) -> String {
    format!(
        r#"{{"id":1,"name":"L","visible":{visible},"locks":{{}},"blend":"{blend}","opacity":{opacity},"fill_opacity":1.0,"clipped":false,
            "mask":{mask},"effects":{effects},"label":"None","content":{content},"psd_blocks":[],"psd_id":null,"fill_cache":null{extra}}}"#
    )
}

/// [`layer_with`] without a mask or effects.
fn layer(visible: bool, blend: &str, opacity: f32, content: &str, extra: &str) -> String {
    layer_with(visible, blend, opacity, content, "null", NO_EFFECTS, extra)
}

fn raster(surface: &str) -> String {
    format!(r#"{{"kind":"raster","surface":{surface}}}"#)
}

/// A visible Normal raster layer of `pixel` at `opacity`.
fn plain(pixel: [u8; 4], opacity: f32) -> String {
    layer(true, "Normal", opacity, &raster(&rgba8(pixel)), "")
}

/// A `w` × `h` PNG of `pixel`.
fn png(w: u32, h: u32, pixel: [u8; 4]) -> Vec<u8> {
    let mut out = vec![];
    image::RgbaImage::from_pixel(w, h, image::Rgba(pixel)).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
    out
}

/// What a test bundle holds besides its layers.
struct Bundle<'a> {
    size: (u32, u32),
    dpi: f32,
    mode: &'a str,
    depth: &'a str,
    /// The document's `icc_profile` member (JSON).
    icc: &'a str,
    version: u32,
    layers: Vec<String>,
    /// The full-size composite's entry, when the manifest names it (`None` bytes: not in the archive).
    full: Option<Option<Vec<u8>>>,
    /// The preview's entry, likewise.
    preview: Option<Option<Vec<u8>>>,
}

impl Bundle<'_> {
    fn new(layers: Vec<String>) -> Self {
        let preview = Some(Some(png(30, 20, [9, 9, 9, 255])));
        Bundle { size: (300, 200), dpi: 150.0, mode: "Rgb", depth: "U8", icc: "null", version: 1, layers, full: None, preview }
    }

    fn bytes(&self) -> Vec<u8> {
        let (w, h) = self.size;
        let named = |m: &Option<Option<Vec<u8>>>, path: &str| if m.is_some() { format!(r#""{path}""#) } else { "null".into() };
        let mut manifest = format!(
            r#"{{"format_version":{},"generator":"test 0.1.0",
                "document":{{"id":1,"name":"Untitled","size":{{"width":{w},"height":{h}}},"resolution_dpi":{},"mode":"{}","depth":"{}",
                  "icc_profile":{},"layers":[{}],"channels":[],"guides":{{}},"selection":null,"metadata":{{}},"global_light":{{}}}},
                "thumbnail":null,"composite":{}"#,
            self.version,
            self.dpi,
            self.mode,
            self.depth,
            self.icc,
            self.layers.join(","),
            named(&self.preview, "composite/preview.png"),
        );
        if self.full.is_some() {
            manifest.push_str(r#","full_composite":"composite/full.png""#);
        }
        manifest.push('}');
        let mut files: Vec<(&str, Vec<u8>)> = vec![("manifest.json", manifest.into_bytes())];
        if let Some(Some(b)) = &self.preview {
            files.push(("composite/preview.png", b.clone()));
        }
        if let Some(Some(b)) = &self.full {
            files.push(("composite/full.png", b.clone()));
        }
        super::zip::store(&files).unwrap()
    }
}

/// Place `file` (named `art.pcraft`) in a new document: the reply and the placed image's (natural
/// width in points, its stored pixels).
fn place(file: &[u8]) -> (Value, f64, image::DynamicImage) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 500, "height": 500})).unwrap();
    let r = s.execute("file.place", &json!({"name": "art.pcraft", "dataBase64": vectorcraft_format::base64_encode(file)})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let node = doc.node(NodeId(r["ids"][0].as_u64().unwrap())).unwrap();
    let NodeKind::Image(im) = &node.kind else { panic!("an image, got {:?}", node.kind) };
    let width = node.geometric_bounds().map(|b| b.width()).unwrap();
    let pixels = image::load_from_memory(&doc.images[&im.key].bytes).unwrap();
    (r, width, pixels)
}

fn warnings(r: &Value) -> Vec<String> {
    r["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap().to_string()).collect()
}

fn place_error(file: &[u8]) -> String {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 500, "height": 500})).unwrap();
    s.execute("file.place", &json!({"name": "art.pcraft", "dataBase64": vectorcraft_format::base64_encode(file)})).unwrap_err().to_string()
}

#[test]
fn the_full_size_composite_is_placed_rather_than_the_layers_or_the_preview() {
    // The red layer could be combined, and the preview the manifest names is not in the archive.
    let mut b = Bundle::new(vec![plain([255, 0, 0, 255], 1.0)]);
    b.full = Some(Some(png(300, 200, [0, 200, 0, 255])));
    b.preview = Some(None);
    let file = b.bytes();
    assert!(super::pcraftread::is_pcraft(&file));
    assert_eq!(detect("art.zip", &file).map(|f| f.id), Some("pcraft"), "by its content");
    let (r, width, pixels) = place(&file);
    assert_eq!(r["format"], "pcraft");
    assert!(warnings(&r).is_empty(), "{r}");
    assert_eq!((pixels.width(), pixels.height()), (300, 200));
    assert_eq!(pixels.to_rgba8().get_pixel(5, 5).0, [0, 200, 0, 255]);
    // Sized by the document's resolution: 300 px at 150 ppi are 144 pt (the PNG keeps the
    // resolution in whole pixels per meter).
    assert!((width - 144.0).abs() < 0.5, "{width}");
}

/// A full-size image turned by its EXIF orientation is stored without a profile that is not one of
/// RGB colors. Opening the document says so when Color Settings' RGB policy converts colors.
#[test]
fn a_turned_composite_with_a_damaged_profile_warns_when_the_policy_converts() {
    use image::ImageEncoder as _;
    use vectorcraft_color::cms;
    let mut full = vec![];
    let mut encoder = image::codecs::png::PngEncoder::new(&mut full);
    encoder.set_icc_profile(vec![7; 200]).unwrap();
    // Orientation 3: a half turn.
    let exif = [b"II\x2a\0\x08\0\0\0\x01\0".as_slice(), &[0x12, 0x01, 3, 0, 1, 0, 0, 0, 3, 0, 0, 0], &[0; 4]].concat();
    encoder.set_exif_metadata(exif).unwrap();
    encoder.write_image(&[0, 200, 0].repeat(300 * 200), 300, 200, image::ExtendedColorType::Rgb8).unwrap();
    let mut b = Bundle::new(vec![plain([255, 0, 0, 255], 1.0)]);
    b.full = Some(Some(full));
    let file = b.bytes();
    for (policy, count) in [(cms::Policy::Off, 0), (cms::Policy::Convert, 1)] {
        let settings = cms::ColorSettings { rgb_policy: policy, ..Default::default() };
        let active = std::sync::Arc::new(cms::Cms::new(&settings).unwrap());
        let mut s = Session::new();
        let p = json!({"name": "art.pcraft", "dataBase64": vectorcraft_format::base64_encode(&file)});
        let r = cms::with_active(active, || s.execute("document.open", &p)).unwrap();
        let says = warnings(&r);
        assert_eq!(says.len(), count, "{policy:?}: {says:?}");
        for warning in &says {
            assert!(warning.contains("isn't a profile of RGB colors"), "{policy:?}: {warning}");
        }
    }
}

#[test]
fn visible_normal_raster_layers_are_combined_at_the_canvas_size() {
    let file = Bundle::new(vec![
        plain([255, 0, 0, 255], 1.0),
        // Half its alpha and half its opacity: a quarter over the red.
        plain([0, 0, 255, 128], 0.5),
        // Hidden layers draw nothing, whatever they are.
        layer(false, "Normal", 1.0, &raster(&rgba8([0, 255, 0, 255])), ""),
        layer(false, "Screen", 1.0, r#"{"kind":"text","text":"A","cache":null}"#, r#","advanced":{"knockout":"deep"}"#),
    ])
    .bytes();
    let (r, width, pixels) = place(&file);
    assert!(warnings(&r).is_empty(), "{r}");
    assert_eq!((pixels.width(), pixels.height()), (300, 200), "the canvas's size, not the 30 × 20 preview's");
    let [red, green, blue, alpha] = pixels.to_rgba8().get_pixel(150, 100).0;
    assert!(red > blue && blue > 0 && green == 0 && alpha == 255, "{:?}", [red, green, blue, alpha]);
    assert!((width - 144.0).abs() < 0.5, "{width}");

    // A 16-bit document's layers combine into 16-bit samples.
    let mut b = Bundle::new(vec![layer(true, "Normal", 1.0, &raster(&surface("U16", "Rgb", true, "ffff000000000080")), "")]);
    b.depth = "U16";
    let (_, _, pixels) = place(&b.bytes());
    assert!(matches!(pixels, image::DynamicImage::ImageRgba16(_)), "{:?}", pixels.color());
}

#[test]
fn a_layer_mask_hides_by_its_density_unless_it_is_off() {
    // A mask that hides everything, at half density.
    let mask = |enabled: bool, feather: f32| {
        format!(r#"{{"surface":{},"enabled":{enabled},"linked":true,"density":0.5,"feather":{feather}}}"#, surface("U8", "Grayscale", false, "00"))
    };
    let blue_at = |mask: &str| {
        let top = layer_with(true, "Normal", 1.0, &raster(&rgba8([0, 0, 255, 255])), mask, NO_EFFECTS, "");
        let (r, _, pixels) = place(&Bundle::new(vec![plain([255, 0, 0, 255], 1.0), top]).bytes());
        (warnings(&r), pixels.to_rgba8().get_pixel(0, 0).0)
    };
    let (w, [red, _, blue, _]) = blue_at(&mask(true, 0.0));
    assert!(w.is_empty() && red > 100 && blue > 100, "half hidden: {red} {blue}");
    let (w, [red, _, blue, _]) = blue_at(&mask(false, 0.0));
    assert!(w.is_empty() && red == 0 && blue == 255, "a mask that is off hides nothing: {red} {blue}");
    // The pixels of a mask that is off are not read, so a color mode masks aren't read in is no error.
    let unread = mask(false, 0.0).replace(r#""Grayscale""#, r#""Cmyk""#).replace(r#""default":"00""#, r#""default":"00000000""#);
    let (w, [red, _, blue, _]) = blue_at(&unread);
    assert!(w.is_empty() && red == 0 && blue == 255, "a mask that is off is not read: {red} {blue}");
    let (w, [red, ..]) = blue_at(&mask(true, 4.0));
    assert!(w.iter().any(|w| w.contains("feathered layer mask")) && red == 9, "a feathered mask leaves the preview: {w:?}");
}

/// Two layers that name the same tile file are both drawn with it.
#[test]
fn layers_that_share_a_tile_are_each_drawn_with_it() {
    // A tile of 256 × 256 RGBA pixels of 128, half opaque: a zstd frame (its size, then two blocks
    // that each repeat one byte 131,072 times) and the BLAKE3 hash of its samples.
    let frame = b"\x28\xb5\x2f\xfd\xa0\x00\x00\x04\x00\x02\x00\x10\x80\x03\x00\x10\x80";
    let hash = "35279805f2762d7ec270e30492b2005fae8dce0b82b00ee801a429270dfbcfd8";
    let tiled = rgba8([0; 4]).replace(r#""tiles":[]"#, &format!(r#""tiles":[{{"tx":0,"ty":0,"hash":"{hash}"}}]"#));
    let alpha = |layers: usize| {
        let file = Bundle::new(vec![layer(true, "Normal", 1.0, &raster(&tiled), ""); layers]).bytes();
        let mut files = super::zip::entries(&file).unwrap();
        files.push((format!("tiles/{hash}.zst"), frame.to_vec()));
        let (r, _, pixels) = place(&super::zip::store(&files).unwrap());
        assert!(warnings(&r).is_empty(), "{r}");
        let pixels = pixels.to_rgba8();
        assert_eq!(pixels.get_pixel(290, 5).0, [0; 4], "right of the tile");
        let [gray @ .., alpha] = pixels.get_pixel(5, 5).0;
        assert_eq!(gray, [128; 3]);
        alpha
    };
    let (one, two) = (alpha(1), alpha(2));
    assert!(one == 128 && two > one, "{one}, then {two}");
}

/// A document whose layers are all hidden is a transparent canvas, also when a hidden layer's
/// samples are of a type this version doesn't read. It has no layers to read, so nothing counts
/// toward the file's allowance.
#[test]
fn a_document_without_visible_layers_is_transparent() {
    use super::pcraftread::{image_within, limits};
    let odd = rgba8([255; 4]).replace(r#""sample":"U8""#, r#""sample":"U24""#);
    let file = Bundle::new(vec![layer(false, "Normal", 1.0, &raster(&odd), "")]).bytes();
    let (r, _, pixels) = place(&file);
    assert!(warnings(&r).is_empty() && pixels.width() == 300, "{r}");
    assert_eq!(pixels.to_rgba8().get_pixel(150, 100).0, [0; 4]);
    assert_eq!(image_within(&file, &limits(), 0).unwrap().width, 300);
}

/// Each layer may take the bytes of one read: layers that are larger together are combined, and one
/// that is larger alone is refused, also when the layers below it took less.
#[test]
fn each_layer_may_take_the_bytes_of_one_read() {
    use super::pcraftread::{image_within, limits};
    let read = |layers: Vec<String>| {
        let mut limits = limits();
        limits.max_total = 280_000;
        image_within(&Bundle::new(layers).bytes(), &limits, u64::MAX).map(|img| img.width).map_err(|e| e.to_string())
    };
    // A layer of the 300 × 200 canvas is 240,000 bytes, and its layer mask 60,000.
    let red = || plain([255, 0, 0, 255], 1.0);
    let mask = format!(r#"{{"surface":{},"enabled":true,"linked":true,"density":1.0,"feather":0.0}}"#, surface("U8", "Grayscale", false, "ff"));
    let masked = layer_with(true, "Normal", 1.0, &raster(&rgba8([0; 4])), &mask, NO_EFFECTS, "");
    assert_eq!(read(vec![red(), red(), red()]), Ok(300));
    let refused = read(vec![red(), masked]);
    assert!(refused.as_ref().is_err_and(|e| e.contains("limit exceeded")), "{refused:?}");
}

/// Opening the file again for a layer counts toward the file's allowance: past it the preview is
/// read.
#[test]
fn reopening_a_reader_counts_against_the_work_limit() {
    use super::pcraftread::{image_within, limits};
    let red = || plain([255, 0, 0, 255], 1.0);
    let name = "n".repeat(20_000);
    let hidden = layer(false, "Normal", 1.0, &raster(&rgba8([0; 4])), "").replacen(r#""name":"L""#, &format!(r#""name":"{name}""#), 1);
    let file = Bundle::new(vec![red(), red(), red(), hidden]).bytes();
    let max_work = 3 * 512 * 256 + 40_000;
    let mut limits = limits();
    let combined = image_within(&file, &limits, max_work).unwrap();
    assert_eq!((combined.width, combined.note), (300, None));

    // Each layer needs 240,000 bytes. The 40,000 allowance covers one opening of more than
    // 20,000 bytes. The next opening exceeds the work limit.
    limits.max_total = 280_000;
    let preview = image_within(&file, &limits, max_work).unwrap();
    assert_eq!(preview.width, 30);
    assert!(preview.note.as_deref().is_some_and(|note| note.contains("too many to combine")));
}

#[test]
fn layers_that_cant_be_combined_leave_the_preview_with_a_note() {
    let file = Bundle::new(vec![plain([255, 0, 0, 255], 1.0), layer(true, "Multiply", 1.0, &raster(&rgba8([0, 0, 255, 255])), "")]).bytes();
    let (r, width, pixels) = place(&file);
    assert_eq!((pixels.width(), pixels.height()), (30, 20));
    let w = warnings(&r);
    assert!(w.len() == 1 && w[0].contains("30 × 20 preview") && w[0].contains("300 × 200") && w[0].contains("Normal"), "{w:?}");
    // The preview covers the canvas, at the same size as the full image.
    assert!((width - 144.0).abs() < 0.5, "{width}");

    // Each other setting that changes how a layer draws leaves the preview too.
    let pixels = raster(&rgba8([0; 4]));
    let shadow = r#"{"enabled":true,"items":[{"DropShadow":{}}],"psd_raw":null}"#;
    for (content, effects, extra, said) in [
        (pixels.as_str(), shadow, "", "layer effects"),
        (&pixels, NO_EFFECTS, r#","blend_if":{"ranges":[1]}"#, "advanced blending"),
        (&pixels, NO_EFFECTS, r#","excluded_channels":2"#, "advanced blending"),
        (&pixels, NO_EFFECTS, r#","vector_mask":{"enabled":true,"path":{}}"#, "vector mask"),
        (&pixels, NO_EFFECTS, r#","frame":{"path":{}}"#, "frame"),
        (&pixels, NO_EFFECTS, r#","a_new_setting":true"#, "a_new_setting"),
        (r#"{"kind":"group","children":[],"expanded":true}"#, NO_EFFECTS, "", "layer group"),
        (r#"{"kind":"text","text":"A","cache":null}"#, NO_EFFECTS, "", "type layer"),
    ] {
        let l = layer_with(true, "Normal", 1.0, content, "null", effects, extra);
        let (r, _, pixels) = place(&Bundle::new(vec![l]).bytes());
        let w = warnings(&r);
        assert!(pixels.width() == 30 && w.len() == 1 && w[0].contains(said), "{said}: {w:?}");
    }

    // A canvas whose combined pixels would take more memory than one image may use leaves the
    // preview, saying so before any layer is read.
    let mut b = Bundle::new(vec![layer(true, "Multiply", 1.0, &raster(&rgba8([0; 4])), "")]);
    b.size = (12_000, 12_000);
    let (r, _, pixels) = place(&b.bytes());
    let w = warnings(&r);
    assert!(pixels.width() == 30 && w.len() == 1 && w[0].contains("too large to combine"), "{w:?}");

    // A preview of the canvas's own size is not reduced, so nothing is said.
    let mut b = Bundle::new(vec![layer(true, "Multiply", 1.0, &raster(&rgba8([0; 4])), "")]);
    b.size = (30, 20);
    let (r, _, pixels) = place(&b.bytes());
    assert!(warnings(&r).is_empty() && pixels.width() == 30, "{r}");
}

/// The visible layers of a file share one allowance, checked before any of them is read: past it
/// the preview is read, with a note that says why.
#[test]
fn layers_past_the_files_allowance_leave_the_preview() {
    use super::pcraftread::{image_within, limits};
    // Room for three layers over the two 256-pixel tiles of a 300 × 200 canvas, without the bytes
    // that opening the file reads.
    let allowance = 3 * 512 * 256;
    let read = |file: &[u8]| {
        let img = image_within(file, &limits(), allowance).unwrap();
        (img.width, img.note.unwrap_or_default())
    };
    let left = |(width, note): (u32, String)| assert!(width == 30 && note.contains("too many to combine"), "{width}: {note}");
    let red = || plain([255, 0, 0, 255], 1.0);
    let hidden = |name: &str| layer(false, "Normal", 1.0, &raster(&rgba8([0; 4])), "").replace(r#""name":"L""#, &format!(r#""name":"{name}""#));

    let two = Bundle::new(vec![red(), red(), hidden("L"), hidden("L")]).bytes();
    assert_eq!(read(&two), (300, String::new()), "hidden layers don't count");
    let three = Bundle::new(vec![red(), red(), red()]).bytes();
    left(read(&three));
    assert_eq!(super::pcraftread::image(&three).unwrap().width, 300, "the allowance of an opened file has room for it");

    // A layer whose tile is missing is an error once the layers are read, and is not met before.
    let missing = rgba8([0; 4]).replace(r#""tiles":[]"#, &format!(r#""tiles":[{{"tx":0,"ty":0,"hash":"{}"}}]"#, "0".repeat(64)));
    let broken = Bundle::new(vec![layer(true, "Normal", 1.0, &raster(&missing), ""), red(), red()]).bytes();
    assert!(super::pcraftread::image(&broken).is_err());
    left(read(&broken));

    // A layer mask counts as a layer does while it is on. One that is off is not read.
    let masked = |on: bool| {
        let gray = surface("U8", "Grayscale", false, "00");
        let mask = format!(r#"{{"surface":{gray},"enabled":{on},"linked":true,"density":1.0,"feather":0.0}}"#);
        let top = layer_with(true, "Normal", 1.0, &raster(&rgba8([0; 4])), &mask, NO_EFFECTS, "");
        read(&Bundle::new(vec![red(), top]).bytes())
    };
    left(masked(true));
    assert_eq!(masked(false), (300, String::new()));

    // The manifest, hidden layers included, and the archive's list of files count once for all
    // layers. Two layers leave room for about 130,000 bytes.
    let named = |bytes: usize| Bundle::new(vec![red(), red(), hidden(&"n".repeat(bytes))]).bytes();
    assert_eq!(read(&named(70_000)), (300, String::new()), "twice that would be too long");
    let long = named(140_000);
    left(read(&long));
    // A file named as the manifest is in another case isn't the one read.
    let mut files = super::zip::entries(&long).unwrap();
    files.insert(0, ("MANIFEST.JSON".into(), b"{}".to_vec()));
    left(read(&super::zip::store(&files).unwrap()));
    // The list is gone through twice, so one of 80,000 bytes is too long.
    let mut files = super::zip::entries(&two).unwrap();
    files.push(("a".repeat(40_000), vec![]));
    assert_eq!(read(&super::zip::store(&files).unwrap()), (300, String::new()));
    files.push(("b".repeat(40_000), vec![]));
    left(read(&super::zip::store(&files).unwrap()));

    // What the archive's files are larger packed than the archive says they are unpacked counts for
    // each layer, as layers may share files: 80,000 bytes are too many for two layers.
    let mut files = super::zip::entries(&two).unwrap();
    files.push(("pad".into(), vec![0; 80_000]));
    let mut padded = super::zip::store(&files).unwrap();
    assert_eq!(read(&padded).0, 300);
    // The size of the last file, 24 bytes into its record: a 46-byte header and the name.
    let at = padded.len() - 22 - (46 + "pad".len()) + 24;
    padded[at..at + 4].fill(0);
    left(read(&padded));
}

/// A bundle whose list of files may not be the one craft-doc reads leaves the preview.
#[test]
fn a_bundle_whose_files_cant_be_measured_is_not_combined() {
    // The archive's comment is itself an end record, of the same files in a list of no bytes.
    let mut commented = Bundle::new(vec![plain([255, 0, 0, 255], 1.0)]).bytes();
    let n = commented.len();
    let mut second = commented[n - 22..].to_vec();
    second[12..16].fill(0);
    commented[n - 2..].copy_from_slice(&22u16.to_le_bytes());
    commented.extend_from_slice(&second);
    let (r, _, pixels) = place(&commented);
    let w = warnings(&r);
    assert!(pixels.width() == 30 && w.len() == 1 && w[0].contains("sizes of the files"), "{w:?}");
}

/// A canceled read says it was canceled, wherever the image was asked for.
#[test]
fn a_canceled_read_stops_as_canceled() {
    use crate::EngineError::Cancelled;
    use vectorcraft_doc::cancel::{CancelToken, scope};
    let file = Bundle::new(vec![plain([255, 0, 0, 255], 1.0)]).bytes();
    let token = CancelToken::new();
    token.cancel();
    assert!(super::pcraftread::image(&file).is_ok());
    assert!(matches!(scope(&token, None, || super::pcraftread::image(&file)), Err(Cancelled)));
    assert!(matches!(scope(&token, None, || crate::cmd::clipboard::read_image(&file)), Err(Cancelled)));
}

/// A layer that was read is not laid over the ones below it once the read is canceled.
#[test]
fn a_canceled_read_stops_while_layers_are_combined() {
    use super::pcraftread::{Levels, lay};
    use vectorcraft_doc::cancel::{CancelToken, scope};
    let red = Levels::U8(&[255, 0, 0, 255, 255, 0, 0, 255]);
    let mut out = [[0.0; 4]; 2];
    let token = CancelToken::new();
    token.cancel();
    let laid = scope(&token, None, || lay(&mut out, 1, &red, None, 1.0));
    assert!(matches!(laid, Err(crate::EngineError::Cancelled)));
    assert_eq!(out, [[0.0; 4]; 2]);
    lay(&mut out, 1, &red, None, 1.0).unwrap();
    assert_eq!(out, [[1.0, 0.0, 0.0, 1.0]; 2]);
}

/// Relink, a data set, an effect's texture and Embed stopped while they read their file change
/// nothing: the file is neither missing nor refused.
#[test]
fn a_canceled_read_of_a_linked_file_changes_nothing() {
    use vectorcraft_doc::cancel::{CancelToken, scope};
    let dir = vectorcraft_testkit::TempDir::new("pcraft-cancel");
    let at = |name: &str| dir.join(name).to_string_lossy().into_owned();
    let (art, doc) = (at("art.pcraft"), at("poster.vectorcraft"));
    // Larger than the preview a document saves of a linked image.
    let file = Bundle::new(vec![plain([255, 0, 0, 255], 1.0)]).bytes();
    std::fs::write(&art, &file).unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 500, "height": 500})).unwrap();
    let r = s.execute("file.place", &json!({"path": art, "link": true})).unwrap();
    let id = r["ids"][0].clone();
    s.execute("document.save", &json!({"path": doc})).unwrap();
    // Opened without its file, the image shows that preview; Embed then reads the file.
    std::fs::remove_file(&art).unwrap();
    s.execute("document.open", &json!({"path": doc})).unwrap();
    std::fs::write(&art, &file).unwrap();
    s.execute("variable.define", &json!({"name": "Photo", "kind": "image"})).unwrap();
    s.execute("variable.bind", &json!({"variable": "Photo", "ids": [id]})).unwrap();
    s.execute("dataset.new", &json!({"name": "A", "values": {"Photo": art}})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let token = CancelToken::new();
    token.cancel();
    for (command, params) in [
        ("links.relink", json!({"ids": [id], "path": art})),
        ("dataset.select", json!({"name": "A"})),
        ("effect.apply", json!({"effect": "distort.glass", "params": {"textureImage": {"path": art}}})),
        ("links.embed", json!({"ids": [id]})),
    ] {
        let undo = s.doc().unwrap().history.undo.len();
        let r = scope(&token, None, || s.execute(command, &params));
        assert!(matches!(r, Err(crate::EngineError::Cancelled)), "{command}: {r:?}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo, "{command}");
    }
    let r = s.execute("links.embed", &json!({"ids": [id]})).unwrap();
    assert_eq!(r["embedded"], json!([id]), "{r}");
}

/// A linked preview keeps its size when it is read again: the resolution it was placed at is the
/// one its stored PNG gives back, at least 1 ppi when the canvas is far larger than the preview.
#[test]
fn a_linked_preview_keeps_its_size_when_it_is_updated() {
    let dir = vectorcraft_testkit::TempDir::new("pcraft-preview-size");
    for (size, dpi) in [((300, 200), 150.0), ((300, 200), 72.0), ((3000, 2000), 10.0)] {
        let mut b = Bundle::new(vec![layer(true, "Multiply", 1.0, &raster(&rgba8([0; 4])), "")]);
        (b.size, b.dpi) = (size, dpi);
        let path = dir.join("art.pcraft");
        std::fs::write(&path, b.bytes()).unwrap();
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 500, "height": 500})).unwrap();
        let r = s.execute("file.place", &json!({"path": path.to_string_lossy(), "link": true})).unwrap();
        let id = NodeId(r["ids"][0].as_u64().unwrap());
        let width = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().geometric_bounds().unwrap().width();
        let placed = width(&s);
        for preserve in ["transforms", "bounds"] {
            s.execute("links.relink", &json!({"ids": [id.0], "path": path.to_string_lossy(), "preserve": preserve})).unwrap();
            s.execute("links.update", &json!({"ids": [id.0]})).unwrap();
            assert!((width(&s) - placed).abs() < 1e-6, "{size:?} at {dpi} ppi, {preserve}: {} then {placed}", width(&s));
        }
        // The 30 px preview places at the canvas's width, or at 1 ppi when that would take less.
        let ppi = (f64::from(dpi) * 30.0 / f64::from(size.0)).max(1.0);
        assert!((placed - 30.0 * 72.0 / ppi).abs() < 0.5, "{size:?} at {dpi} ppi: {placed}");
    }
}

/// For the question File › Open asks, the full-size image of a document that is RGB and names no
/// profile is missing one. There is nothing to ask about the untagged image of a document in another
/// mode or with a profile.
#[test]
fn only_an_rgb_document_without_a_profile_is_missing_one() {
    use super::imagepolicy::ImageProfile;
    for (mode, icc, missing) in [("Rgb", "null", true), ("Rgb", r#""profile.icc""#, false), ("Cmyk", "null", false)] {
        let mut b = Bundle::new(vec![plain([255, 0, 0, 255], 1.0)]);
        (b.mode, b.icc) = (mode, icc);
        b.full = Some(Some(png(300, 200, [0, 200, 0, 255])));
        let loaded = super::load::load_with("art.pcraft", &b.bytes(), &super::pdfimport::LoadOptions::default()).unwrap();
        let says = loaded.image_profile.unwrap();
        assert_eq!(matches!(says, ImageProfile::Missing(vectorcraft_doc::ColorMode::Rgb)), missing, "{mode}, {icc}");
    }
}

#[test]
fn damaged_or_unreadable_bundles_are_refused() {
    let multiply = || vec![layer(true, "Multiply", 1.0, &raster(&rgba8([0; 4])), "")];
    // The full-size composite the manifest names is missing, or not the canvas's size: never the preview.
    let mut b = Bundle::new(multiply());
    b.full = Some(None);
    assert!(place_error(&b.bytes()).contains("composite/full.png"));
    b.full = Some(Some(png(30, 20, [0; 4])));
    assert!(place_error(&b.bytes()).contains("not 300 × 200"));
    b.full = Some(Some(b"not a png".to_vec()));
    assert!(place_error(&b.bytes()).contains("isn't a PNG"));
    // No preview and layers that can't be combined.
    let mut b = Bundle::new(multiply());
    b.preview = None;
    assert!(place_error(&b.bytes()).contains("no full-size image or preview"));
    // A newer format version.
    let mut b = Bundle::new(multiply());
    b.version = 99;
    assert!(place_error(&b.bytes()).contains("newer"));
}

#[test]
fn pcraft_files_open_and_place_linked_and_updates_read_them_again() {
    let b64 = vectorcraft_format::base64_encode;
    let red = Bundle::new(vec![plain([255, 0, 0, 255], 1.0)]).bytes();
    let blue = Bundle::new(vec![plain([0, 0, 255, 255], 1.0)]).bytes();
    let mut s = Session::new();
    let r = s.execute("document.open", &json!({"name": "art.pcraft", "dataBase64": b64(&red)})).unwrap();
    assert_eq!((&r["format"], &r["warnings"]), (&json!("pcraft"), &json!([])), "{r}");
    let multiply = Bundle::new(vec![layer(true, "Multiply", 1.0, &raster(&rgba8([0; 4])), "")]).bytes();
    let r = s.execute("document.open", &json!({"name": "art.pcraft", "dataBase64": b64(&multiply)})).unwrap();
    assert!(r["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("preview")), "Open says so too: {r}");

    let dir = vectorcraft_testkit::TempDir::new("pcraft-link");
    let path = dir.join("art.pcraft");
    std::fs::write(&path, &red).unwrap();
    s.execute("file.new", &json!({"width": 500, "height": 500})).unwrap();
    let r = s.execute("file.place", &json!({"path": path.to_string_lossy(), "link": true})).unwrap();
    let id = r["ids"][0].as_u64().unwrap();
    let shown = |s: &Session| {
        let doc = &s.doc().unwrap().doc;
        let NodeKind::Image(im) = &doc.node(NodeId(id)).unwrap().kind else { panic!("an image") };
        assert!(im.link.is_some(), "linked");
        image::load_from_memory(&doc.images[&im.key].bytes).unwrap().to_rgba8().get_pixel(0, 0).0
    };
    assert_eq!(shown(&s), [255, 0, 0, 255]);
    std::fs::write(&path, &blue).unwrap();
    s.execute("links.update", &json!({"ids": [id]})).unwrap();
    assert_eq!(shown(&s), [0, 0, 255, 255], "the update reads the file again");
    // A file that now has only its preview to show says so.
    std::fs::write(&path, &multiply).unwrap();
    let r = s.execute("links.update", &json!({"ids": [id]})).unwrap();
    let w = warnings(&r);
    assert!(w.len() == 1 && w[0].starts_with("art.pcraft: only the 30 × 20 preview"), "{r}");
    // A preview whose header reads but whose pixels don't is not taken: the link counts as missing.
    let mut damaged = png(30, 20, [9, 9, 9, 255]);
    let n = damaged.len();
    damaged[40..n - 12].fill(0xff);
    let mut b = Bundle::new(vec![layer(true, "Multiply", 1.0, &raster(&rgba8([0; 4])), "")]);
    b.preview = Some(Some(damaged));
    let damaged = b.bytes();
    let e = s.execute("document.open", &json!({"name": "art.pcraft", "dataBase64": b64(&damaged)})).unwrap_err();
    assert!(e.to_string().contains("pixels can't be read"), "{e}");
    std::fs::write(&path, damaged).unwrap();
    let r = s.execute("links.update", &json!({"ids": [id]})).unwrap();
    assert_eq!(r["missing"], json!([id]), "{r}");
    let r = s.execute("links.replaceEmbedded", &json!({"ids": [id], "dataBase64": b64(&multiply)})).unwrap();
    assert!(warnings(&r).iter().any(|w| w.contains("preview")), "{r}");

    // The dialogs list it; the desktop packaging doesn't associate it; nothing writes it.
    assert!(OPEN_EXTS.contains(&"pcraft") && PLACE_EXTS.contains(&"pcraft") && UNASSOCIATED_EXTS.contains(&"pcraft"));
    let r = s.execute("document.formats", &json!({})).unwrap();
    let f = r["formats"].as_array().unwrap().iter().find(|f| f["id"] == "pcraft").unwrap().clone();
    assert_eq!((f["read"].as_bool(), f["write"].as_bool()), (Some(true), Some(false)));
}
