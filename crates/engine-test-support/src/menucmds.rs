//! Placed images that can't be decoded or whose pixels are missing, and the warning about them.

use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeId, NodeKind};
use vectorcraft_engine::Session;

/// A placed 64 × 32 px PNG whose header reads but whose pixel data is cut short
/// ([`cut_pixels`]): the renderer can't decode it and draws nothing.
pub fn place_undecodable_png(s: &mut Session) -> NodeId {
    place_undecodable_png_sized(s, 64, 32)
}

/// Places a PNG like [`place_undecodable_png`] does, at `w` × `h` px. PNGs of different sizes are
/// different images, each stored under its own key.
pub fn place_undecodable_png_sized(s: &mut Session, w: u32, h: u32) -> NodeId {
    let id = place_png_sized(s, w, h);
    cut_pixels(s, id);
    id
}

/// Places an embedded red PNG of `w` × `h` px.
pub fn place_png_sized(s: &mut Session, w: u32, h: u32) -> NodeId {
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(w, h, image::Rgba([200, 30, 30, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let r = s.execute("file.place", &json!({"name": "cut.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
    NodeId(r["ids"][0].as_u64().unwrap())
}

/// Take the pixels of placed image `id` out of the document, which keeps the image.
pub fn drop_pixels(s: &mut Session, id: NodeId) {
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Some(NodeKind::Image(im)) = doc.node(id).map(|n| &n.kind) else { panic!("{id:?} is not an image") };
    let key = im.key.clone();
    assert!(doc.images.remove(&key).is_some(), "the document holds the pixels of {id:?}");
}

/// Cut the pixel data of the PNG that placed image `id` shows short, right after its first `IDAT`
/// chunk's type, as a document saved with a damaged image holds it: the header still reads, but
/// the renderer can't decode the image. Place refuses such a file, so tests cut a placed one. The
/// image is stored under the key of its new bytes.
pub fn cut_pixels(s: &mut Session, id: NodeId) {
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Some(NodeKind::Image(im)) = doc.node(id).map(|n| &n.kind) else { panic!("{id:?} is not an image") };
    let old = im.key.clone();
    let mut png = doc.images[&old].bytes.to_vec();
    let idat = png.windows(4).position(|w| w == b"IDAT").unwrap();
    png.truncate(idat + 8);
    let cut = vectorcraft_doc::ImageBlob::new("image/png", png);
    let key = cut.content_key();
    doc.images.insert(key.clone(), cut);
    if let Some(Node { kind: NodeKind::Image(im), .. }) = doc.node_mut(id) {
        im.key = key;
    }
    let mut shown = false;
    doc.visit_images(|_, im| shown |= im.key == old);
    if !shown {
        doc.images.remove(&old);
    }
}

/// Whether reply `r` warns that an image couldn't be decoded, as raster exports do.
pub fn warns_undecoded(r: &Value) -> bool {
    r["warning"].as_str() == Some("an image couldn't be decoded and is missing from the picture")
}
