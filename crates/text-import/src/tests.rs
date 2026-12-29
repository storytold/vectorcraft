//! What the tests of the readers share: small files, and readers of the pictures' files.

use std::io::Write;
use std::sync::Arc;

use craft_geom::Anchor;
use vectorcraft_doc::{Appearance, Document, Node};
use vectorcraft_metafile::Kind;

use crate::pictures::{LeftOut, Metafile, Readers};
use crate::{Format, Rect, shapes};

include!("../../engine/src/tests/support/textimport/compound_file.rs");
include!("../../engine/src/tests/support/textimport/doc_pictures.rs");

/// What `f` returns on a thread with a stack of `bytes`.
pub(crate) fn with_stack<T: Send>(bytes: usize, f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|s| std::thread::Builder::new().stack_size(bytes).spawn_scoped(s, f).unwrap().join().unwrap())
}

/// A `w`×`h` PNG of one color.
pub(crate) fn png(w: u32, h: u32, [r, g, b]: [u8; 3]) -> Vec<u8> {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType, encode};
    let pixels = [r, g, b, 255].repeat((w * h) as usize);
    let image = Image::from_raw(w, h, ChannelLayout::Rgba, SampleType::U8, pixels).unwrap();
    encode(&image, Format::Png, &EncodeOptions::default()).unwrap()
}

/// A metafile of a page `width` by `height` points that shows the rectangle `rect`.
pub(crate) fn rectangle_file((width, height): (f64, f64), rect: Rect, kind: Kind) -> Vec<u8> {
    let mut d = Document::new(width, height);
    let node = Node::path(d.alloc_id(), shapes::rectangle(rect), Appearance::default_art());
    let layer = d.layers.first().map(|l| l.id);
    d.insert(layer, usize::MAX, node).unwrap();
    vectorcraft_metafile::export(&d, Rect::new(0.0, 0.0, width, height), kind).unwrap().bytes
}

/// A metafile 60 by 40 points with one rectangle.
pub(crate) fn metafile(kind: Kind) -> Vec<u8> {
    let all = Rect::new(0.0, 0.0, 60.0, 40.0);
    rectangle_file((60.0, 40.0), all, kind)
}

const fn file(id: &'static str, raster: bool) -> Format {
    Format { id, label: "", extensions: &[], mime: "", read: true, write: false, raster, options: &[], reader: () }
}

static PNG: Format = file("png", true);
static EMF_FILE: Format = file("emf", false);
static WMF_FILE: Format = file("wmf", false);
static PICT_FILE: Format = file("pict", false);

/// The readers of the files in these tests: PNG images, and metafiles whose objects are all placed.
pub(crate) const READERS: Readers = Readers {
    detect: |bytes| match vectorcraft_metafile::sniff(bytes) {
        Some(Kind::Emf) => Some(&EMF_FILE),
        Some(Kind::Wmf) => Some(&WMF_FILE),
        _ if vectorcraft_metafile::is_pict(bytes) => Some(&PICT_FILE),
        _ => craft_image_codecs::detect(bytes).filter(|f| *f == craft_image_codecs::Format::Png).map(|_| &PNG),
    },
    metafile: |format, bytes| {
        let (mut doc, warnings) = if format.id == "pict" {
            vectorcraft_metafile::import_pict(bytes).map(|p| (p.document, p.warnings))
        } else {
            vectorcraft_metafile::import(bytes).map(|i| (i.document, i.warnings))
        }
        .map_err(|_| LeftOut::Unreadable)?;
        let frame = doc.artboards.first().map(|a| a.rect).ok_or(LeftOut::Unreadable)?;
        let layers = std::mem::take(&mut doc.layers);
        let nodes: Vec<Node> = layers.iter().filter_map(|l| l.children()).flatten().map(|n| Node::clone(Arc::as_ref(n))).collect();
        let copy = nodes.iter().map(|n| (size_of::<Node>() + n.path_data().map_or(0, |p| p.anchor_count()) * size_of::<Anchor>()) as u64).sum();
        Ok(Metafile { src: Box::new(doc), nodes, frame, copy, warnings })
    },
};
