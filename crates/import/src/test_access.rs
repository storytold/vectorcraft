//! The readers with the items that `vectorcraft-engine`'s own tests reach in them, for tests that
//! need a session as well. Each module here has everything its reader makes public.

/// [`crate::jp2read`], with its boxes.
pub mod jp2read {
    pub use crate::jp2read::*;

    /// The boxes of a JP2 file or superbox: each one's type and content.
    pub fn boxes(b: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
        crate::jp2read::boxes(b)
    }
}

/// Private items of [`crate::load`].
pub mod load {
    /// Is this one of the formats [`crate::load::raster_image`] reads? A build without a format's
    /// decoder still refuses its files.
    pub fn reads_kind(kind: craft_image_codecs::Format) -> bool {
        crate::load::reads_kind(kind)
    }

    /// Why the image in `bytes` is too large to draw, if it is.
    pub fn too_large_note(bytes: &[u8]) -> Option<String> {
        crate::load::too_large_note(bytes)
    }
}

/// [`crate::pcraftread`], with its image.
pub mod pcraftread {
    pub use crate::pcraftread::*;

    /// The image of a `.pcraft` document.
    pub fn image(bytes: &[u8]) -> crate::Result<crate::load::RasterImage> {
        crate::pcraftread::image(bytes)
    }

    /// The image of a `.pcraft` document read within `limits`, its layers combined only when that
    /// takes at most `max_work`.
    pub fn image_within(bytes: &[u8], limits: &craft_doc::Limits, max_work: u64) -> crate::Result<crate::load::RasterImage> {
        crate::pcraftread::image_within(bytes, limits, max_work)
    }

    /// The limits a `.pcraft` document is read within.
    pub fn limits() -> craft_doc::Limits {
        crate::pcraftread::limits()
    }
}

/// [`crate::pcxread`], with its decoder.
pub mod pcxread {
    pub use crate::pcxread::*;

    /// Is this a PCX file?
    pub fn is_pcx(bytes: &[u8]) -> bool {
        crate::pcxread::is_pcx(bytes)
    }

    /// The pixels of a PCX file.
    pub fn decode(bytes: &[u8], max_alloc: u64) -> Result<image::RgbaImage, String> {
        crate::pcxread::decode(vectorcraft_doc::source::Source::Borrowed(bytes), max_alloc).map_err(|e| e.to_string())
    }
}

/// [`crate::pxrread`], with its decoder.
pub mod pxrread {
    pub use crate::pxrread::*;

    /// The pixels of a Pixar picture file.
    pub fn decode(bytes: &[u8], max_alloc: u64) -> Result<image::RgbaImage, String> {
        crate::pxrread::decode(vectorcraft_doc::source::Source::Borrowed(bytes), max_alloc).map_err(|e| e.to_string())
    }
}

/// [`crate::psdlayers`], with its limit on nested groups. Its counters are public in a build with
/// this feature.
pub mod psdlayers {
    pub use crate::psdlayers::*;

    /// Most layer groups inside one another.
    pub const MAX_DEPTH: usize = crate::psdlayers::MAX_DEPTH;
}
