//! VectorCraft's private clipboard flavour: a copy as bytes another VectorCraft process pastes
//! exactly.
//!
//! Layout: [`MAGIC`], the format version (`u32`), the side record's length and the document's
//! length (`u64`s), then the side record (JSON) and the document (a native `.vectorcraft` file).
//! All numbers are little-endian. The lengths let a read ignore the zero bytes a Windows read may
//! return past the data.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::sync::Arc;

use craft_geom::Rect;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use vectorcraft_doc::{Artboard, CanvasKind, Document, Guide, NodeId, SymbolVariant, TypeFragment, Unit};
use vectorcraft_format::FormatError;

#[cfg(feature = "craft-objects")]
use craft_objects::Report;

use super::{Clipboard, NormalType, SourceLayer, SourceSettings, SymbolOptions};
#[cfg(feature = "craft-objects")]
use super::{OBJECTS, objects};
use crate::cmd::repeater::stored_art_has_wrap;
use crate::cmd::textwrap::{refresh_stored_alone_after_measurement, track_rewrapped_designs};
use crate::cmd::{Result, bad};

/// The private flavour's MIME type.
pub const PRIVATE: &str = "application/x-vectorcraft-clip-v1";

const MAGIC: &[u8; 8] = b"VCCLIP\r\n";
/// The version this build writes and the newest it reads.
const VERSION: u32 = 1;
/// The bytes before the side record.
const HEADER: usize = MAGIC.len() + 4 + 8 + 8;
/// The largest side record read (the copied type and the Symbol Set densities are its large parts).
const MAX_SIDE: u64 = 64 << 20;
/// The most the document's JSON, and the images and profiles after it, each unpack to: the Craft clipboard's
/// limit on an app type's flavour (`ClipboardLimits::app_bytes`), as the bytes come from another
/// process.
const MAX_DOCUMENT: u64 = 128 << 20;
const CMD: &str = "clipboard.private";
/// What Copy says when the art is more than this format or the clipboard takes.
const TOO_MUCH_FOR_PRIVATE: &str =
    "The art is too large to copy in VectorCraft's own format: a paste in another VectorCraft window may not be the same as the art";
/// What Copy says when this format could not be written for a reason other than the size of the art.
const NOT_MADE_PRIVATE: &str =
    "The art could not be copied in VectorCraft's own format: a paste in another VectorCraft window may not be the same as the art";

/// What a copy holds besides the document [`Clipboard::own_document`] makes.
#[derive(Serialize, Deserialize)]
struct Side {
    /// The symbols whose Symbol Options the document keeps.
    symbol_options: Vec<String>,
    /// Which symbols are variants of a dynamic symbol; missing from a copy that holds none.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    symbol_variants: BTreeMap<String, SymbolVariant>,
    source_artboard: Option<Rect>,
    source_layers: Vec<Option<(Vec<NodeId>, Vec<String>)>>,
    /// The process [`Self::source_doc`] belongs to ([`process_tag`](super::process_tag)).
    process: u64,
    source_doc: Option<u64>,
    artboards: Vec<Artboard>,
    guides: Vec<Guide>,
    set_densities: BTreeMap<NodeId, Value>,
    /// Missing from a copy whose resources hold no symbol set with a density.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    stored_set_densities: BTreeMap<NodeId, Value>,
    source_profiles: Option<[String; 2]>,
    colors_converted: bool,
    units: Unit,
    type_range: Option<TypeFragment>,
    /// Left out by versions that do not write it.
    #[serde(default)]
    normal_type: NormalType,
    /// Standard in a copy from a version that did not write it.
    #[serde(default)]
    source_canvas: CanvasKind,
    /// The document gives each object a mask of its own. 0 in a copy from a version that did not write
    /// it.
    #[serde(default)]
    shared_mask_objects: usize,
    /// Like `shared_mask_objects`, for the symbols, patterns and graph designs.
    #[serde(default)]
    shared_definition_masks: usize,
    /// A new document's in a copy from a version that did not write them.
    #[serde(default)]
    source_settings: SourceSettings,
    /// Graph designs whose instances need to redraw on paste.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    rewrapped_designs: BTreeSet<String>,
}

/// Returning an error stops serialization instead of allocating data that the clipboard must drop.
struct ClipboardWriter {
    bytes: Vec<u8>,
    max_bytes: usize,
    /// A write went over [`Self::max_bytes`].
    full: bool,
}

impl Write for ClipboardWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() > self.max_bytes.saturating_sub(self.bytes.len()) {
            self.full = true;
            return Err(io::Error::other("private clipboard data exceeds the byte limit"));
        }
        // The buffer doubles as usual, but never past the limit.
        let needed = self.bytes.len() + buf.len();
        if needed > self.bytes.capacity() {
            let target = needed.max(self.bytes.capacity().saturating_mul(2)).min(self.max_bytes);
            self.bytes.reserve_exact(target - self.bytes.len());
        }
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The error of a side record or header that could not be written.
fn encode_error(e: impl std::fmt::Display) -> FormatError {
    FormatError::Encode(e.to_string())
}

/// What Copy says when the private flavour fails with `e`. `full`: its bytes went over the writer's limit.
fn private_note(full: bool, e: &FormatError) -> &'static str {
    if full || matches!(e, FormatError::TooBig | FormatError::TooBigToCompress(_) | FormatError::TooMuchArt) {
        TOO_MUCH_FOR_PRIVATE
    } else {
        NOT_MADE_PRIVATE
    }
}

/// Writes the private flavour of `side` and the document `d` to `out`, in at most `max_bytes` bytes.
/// `max_document`: as in [`Clipboard::private_with_profiles`].
fn write_private(
    out: &mut ClipboardWriter,
    side: &Side,
    d: &Document,
    options: &vectorcraft_format::SaveOptions,
    (max_bytes, max_document): (usize, u64),
) -> std::result::Result<(), FormatError> {
    out.write_all(&[0; HEADER]).map_err(encode_error)?;
    serde_json::to_writer(&mut *out, side).map_err(encode_error)?;
    let side_len = out.bytes.len() - HEADER;
    out.max_bytes = max_bytes;
    vectorcraft_format::save_to_capped(d, options, max_document, &mut *out)?;
    let doc_len = out.bytes.len() - HEADER - side_len;
    let mut header = &mut out.bytes[..HEADER];
    header.write_all(MAGIC).map_err(encode_error)?;
    header.write_all(&VERSION.to_le_bytes()).map_err(encode_error)?;
    header.write_all(&(side_len as u64).to_le_bytes()).map_err(encode_error)?;
    header.write_all(&(doc_len as u64).to_le_bytes()).map_err(encode_error)
}

impl Clipboard {
    /// The clipboard as the private flavour's bytes ([`PRIVATE`]); none when it holds more than a read takes.
    pub fn to_private(&self) -> Vec<u8> {
        self.private_from(super::process_tag())
    }

    /// [`Self::to_private`] as the process tagged `process` ([`process_tag`](super::process_tag)) writes it.
    fn private_from(&self, process: Option<u64>) -> Vec<u8> {
        self.private_with_limit(process, usize::MAX).unwrap_or_default()
    }

    /// Encodes the private clipboard flavour up to the system clipboard's byte limit. `None` past it, and
    /// for a copy that holds more than [`Self::from_private`] takes, or that would hold the opacity masks
    /// the objects share too many times ([`Self::check_document_masks`]).
    pub fn to_private_bounded(&self, max_bytes: usize) -> Option<Vec<u8>> {
        self.private_or_note(max_bytes).ok()
    }

    /// [`Self::to_private_bounded`], or the note of a Copy that goes without it.
    pub fn private_or_note(&self, max_bytes: usize) -> std::result::Result<Vec<u8>, String> {
        self.private_with_limit(super::process_tag(), max_bytes)
    }

    fn private_with_limit(&self, process: Option<u64>, max_bytes: usize) -> std::result::Result<Vec<u8>, String> {
        if let Some(note) = self.mask_note() {
            return Err(note);
        }
        let mut profiles = self.source_settings.carried_profiles();
        // A read takes the images and the profiles together up to a limit.
        let unpacked = self.images.values().map(|i| i.bytes.len()).chain(profiles.values().map(Vec::len)).fold(0_u64, |sum, n| sum + n as u64);
        if unpacked > MAX_DOCUMENT {
            profiles.clear();
        }
        let carries = !profiles.is_empty();
        let limits = (max_bytes, MAX_DOCUMENT);
        let mut made = self.private_with_profiles(process, limits, profiles);
        // Without room for the profiles, the copy goes without them.
        if made.is_err() && carries {
            made = self.private_with_profiles(process, limits, BTreeMap::new());
        }
        made.map_err(str::to_string)
    }

    /// The private flavour in at most `max_bytes` bytes, with `profiles`, or what Copy says when it goes
    /// without it. `max_document`: the most the document's JSON, and the images and profiles after it, may
    /// each unpack to.
    fn private_with_profiles(
        &self,
        process: Option<u64>,
        (max_bytes, max_document): (usize, u64),
        profiles: BTreeMap<String, Vec<u8>>,
    ) -> std::result::Result<Vec<u8>, &'static str> {
        let mut d = self.own_document();
        d.images = self.images.clone();
        for (name, options) in &self.symbol_options {
            options.give(&mut d, name);
        }
        let [set_densities, stored_set_densities] = self.set_densities_from(&d, &self.brushes);
        let side = Side {
            symbol_options: self.symbol_options.keys().cloned().collect(),
            symbol_variants: self.symbol_variants.clone(),
            source_artboard: self.source_artboard,
            source_layers: self.source_layers.iter().map(|l| l.as_ref().map(|l| (l.ids.clone(), l.names.clone()))).collect(),
            process: process.unwrap_or_default(),
            // Without a tag, no process can tell that the document is its own.
            source_doc: self.source_doc.filter(|_| process.is_some()),
            artboards: self.artboards.clone(),
            guides: self.guides.clone(),
            set_densities,
            stored_set_densities,
            source_profiles: self.source_profiles.clone(),
            colors_converted: self.colors_converted,
            units: self.units,
            type_range: self.type_range.as_deref().cloned(),
            normal_type: self.normal_type.clone(),
            source_canvas: self.source_canvas,
            shared_mask_objects: self.shared_mask_objects,
            shared_definition_masks: self.shared_definition_masks,
            source_settings: self.source_settings.clone(),
            rewrapped_designs: self.rewrapped_designs.clone(),
        };
        // A read takes a side record up to a limit of its own.
        let max_side = usize::try_from(MAX_SIDE).map_or(usize::MAX, |side| side.saturating_add(HEADER));
        let mut out = ClipboardWriter { bytes: Vec::new(), max_bytes: max_bytes.min(max_side), full: false };
        let options = vectorcraft_format::SaveOptions {
            compress: true,
            include_linked: true,
            version: vectorcraft_format::version_for(&d),
            profiles,
            ..Default::default()
        };
        match write_private(&mut out, &side, &d, &options, (max_bytes, max_document)) {
            Ok(()) => Ok(out.bytes),
            Err(e) => {
                log::warn!("clipboard VectorCraft copy: {e}");
                Err(private_note(out.full, &e))
            }
        }
    }

    /// The clipboard the private flavour's `bytes` hold. Refused when they are not one, come from
    /// a newer version, or unpack to more than the clipboard carries. A copy from another process
    /// has no source document here.
    pub fn from_private(bytes: &[u8]) -> Result<Self> {
        let rest = bytes.strip_prefix(MAGIC).ok_or_else(|| bad(CMD, "not a VectorCraft copy"))?;
        let (version, rest) = rest.split_first_chunk::<4>().ok_or_else(|| bad(CMD, "the copy is cut short"))?;
        let version = u32::from_le_bytes(*version);
        if version > VERSION {
            return Err(bad(CMD, format!("the copy comes from a newer VectorCraft (version {version})")));
        }
        let (side_len, rest) = rest.split_first_chunk::<8>().ok_or_else(|| bad(CMD, "the copy is cut short"))?;
        let (doc_len, rest) = rest.split_first_chunk::<8>().ok_or_else(|| bad(CMD, "the copy is cut short"))?;
        let (side_len, doc_len) = (u64::from_le_bytes(*side_len), u64::from_le_bytes(*doc_len));
        if side_len > MAX_SIDE {
            return Err(bad(CMD, "the copy's details are too large"));
        }
        let side_len = usize::try_from(side_len).map_err(|_| bad(CMD, "the copy is cut short"))?;
        let (side, rest) = rest.split_at_checked(side_len).ok_or_else(|| bad(CMD, "the copy is cut short"))?;
        let doc_len = usize::try_from(doc_len).map_err(|_| bad(CMD, "the copy is cut short"))?;
        let doc = rest.get(..doc_len).ok_or_else(|| bad(CMD, "the copy is cut short"))?;
        let side: Side = serde_json::from_slice(side).map_err(|e| bad(CMD, e.to_string()))?;
        let fonts = crate::cmd::fonts::generation();
        let file = vectorcraft_format::load_file_capped(doc, MAX_DOCUMENT).map_err(|e| bad(CMD, e.to_string()))?;
        let mut read_warnings = file.depth_notes;
        let mut source_settings = side.source_settings.within_limits();
        source_settings.adopt_profiles(&file.profiles);
        let mut d = file.doc;
        // An Auto Size frame grows within the limit of the canvas it was copied from.
        if side.source_canvas == CanvasKind::Infinite {
            d.canvas = CanvasKind::Infinite;
        }
        // The copy stores no bounds for its type, which a paste centers on. The objects' own type keeps
        // its wrap shapes: the copy holds objects of several layers in one. Symbols, graph designs,
        // patterns and opacity masks are copied whole, so the type in them wraps in the fonts now.
        let mut rewrapped_designs = side.rewrapped_designs;
        let kept_shapes = {
            let _limit = vectorcraft_doc::canvas::CoordLimit::set(d.coord_limit());
            let own = d.composite_fonts.clone();
            let _fonts = vectorcraft_text::FontDb::global().lend_document_composite_fonts(&own);
            let before = stored_art_has_wrap(&d).then(|| d.clone());
            crate::Session::refresh_text_bounds_keeping_wrap(&mut d, false);
            before.and_then(|before| track_rewrapped_designs(&mut d, &mut rewrapped_designs, |d| refresh_stored_alone_after_measurement(&before, d)))
        };
        read_warnings.extend(kept_shapes.map(str::to_string));
        d.type_measured.set(fonts);
        let symbol_options = side.symbol_options.into_iter().map(|name| (SymbolOptions::of(&d, &name), name)).map(|(o, n)| (n, o)).collect();
        let here = Clipboard {
            images: d.images.clone(),
            symbol_options,
            symbol_variants: side.symbol_variants,
            source_artboard: side.source_artboard,
            source_layers: side.source_layers.into_iter().map(|l| l.map(|(ids, names)| SourceLayer { ids, names })).collect(),
            source_doc: side.source_doc.filter(|_| super::process_tag() == Some(side.process)),
            artboards: side.artboards,
            guides: side.guides,
            set_densities: side.set_densities,
            stored_set_densities: side.stored_set_densities,
            source_profiles: side.source_profiles,
            colors_converted: side.colors_converted,
            units: side.units,
            dont_fill_open_paths: d.setup.dont_fill_open_paths,
            type_range: side.type_range.map(Arc::new),
            normal_type: side.normal_type,
            type_measured: d.type_measured.clone(),
            rewrapped_designs,
            source_canvas: side.source_canvas,
            shared_mask_objects: side.shared_mask_objects,
            shared_definition_masks: side.shared_definition_masks,
            source_settings,
            read_warnings,
            ..Clipboard::default()
        };
        // Copies of earlier versions have the densities in the side record only.
        for densities in [&here.set_densities, &here.stored_set_densities] {
            d.add_set_densities(densities.clone());
        }
        Ok(here.with_document(&d))
    }
}

#[cfg(feature = "craft-objects")]
impl Clipboard {
    /// The clipboard as the Craft apps' objects ([`OBJECTS`]): a craft-objects bundle of
    /// [`objects::payload_or_note`]. `None` when it can't be encoded, or when a paste would refuse it
    /// under the clipboard's limits ([`craft_objects::Limits::DEFAULT`], which the paste decodes under).
    pub fn to_objects_bundle(&self) -> Option<Vec<u8>> {
        self.objects_bundle_or_note(usize::MAX).ok()
    }

    /// [`Self::to_objects_bundle`] of at most `offer_limit` bytes, or the note of a Copy that goes
    /// without it.
    pub fn objects_bundle_or_note(&self, offer_limit: usize) -> std::result::Result<Vec<u8>, String> {
        let payload = objects::payload_or_note(self, offer_limit)?;
        let bundle = craft_objects::bundle::encode(&payload, &craft_objects::Limits::DEFAULT)
            .inspect_err(|e| log::warn!("clipboard craft-objects: {e}"))
            .map_err(|e| objects::encode_note(&e).to_string())?;
        if bundle.len() > offer_limit { Err(objects::TOO_MUCH_FOR_OBJECTS.to_string()) } else { Ok(bundle) }
    }

    /// The clipboard a copy of type `mime` (one of [`COPIES`](super::COPIES)) holds, and what the
    /// paste drops or replaces (nothing for VectorCraft's own copy). An error when `bytes` don't
    /// decode within the format's limits, or hold no objects or artboards this app can paste: the
    /// paste then takes the next type on offer.
    pub fn from_copy(mime: &str, bytes: &[u8]) -> Result<(Self, Report)> {
        Self::from_copy_in(mime, bytes, &vectorcraft_color::cms::active())
    }

    /// Decode the shared copy into the destination's color spaces.
    pub fn from_copy_in(mime: &str, bytes: &[u8], destination: &vectorcraft_color::cms::Cms) -> Result<(Self, Report)> {
        let (clip, report) = match mime {
            PRIVATE => (Self::from_private(bytes)?, Report::default()),
            OBJECTS => {
                let decoded = craft_objects::bundle::decode(bytes, &craft_objects::Limits::DEFAULT).map_err(|e| bad(CMD, e.to_string()))?;
                objects::from_objects_in(decoded, destination)
            }
            _ => return Err(bad(CMD, format!("`{mime}` is not a copy"))),
        };
        if !clip.has_art() {
            return Err(bad(CMD, format!("the `{mime}` copy holds nothing to paste")));
        }
        Ok((clip, report))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::{Affine, PathData, Point, SubPath};
    use vectorcraft_brush::{Brush, BrushKind};
    use vectorcraft_doc::{ImageBlob, ImageObject, Node, NodeKind};

    fn copy() -> Clipboard {
        let png = {
            let mut out = Vec::new();
            image::RgbaImage::from_pixel(2, 2, image::Rgba([10, 20, 30, 255]))
                .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
                .unwrap();
            out
        };
        let corners = [Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 20.0)];
        let path = Node::path(NodeId(1), PathData::single(SubPath::polyline(&corners, true)), Default::default());
        let image = ImageObject {
            key: "img1".into(),
            width: 2,
            height: 2,
            xf: Affine::translate((30.0, 0.0)),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let image = Node::new(NodeId(2), NodeKind::Image(Box::new(image)));
        Clipboard {
            nodes: vec![path, image],
            images: BTreeMap::from([("img1".to_string(), ImageBlob::new("image/png", png))]),
            brushes: vec![Brush { name: "Nib 2".into(), kind: BrushKind::Calligraphic(Default::default()) }],
            brush_seeds: BTreeMap::from([("Nib 2".to_string(), "Nib".to_string())]),
            source_artboard: Some(Rect::new(0.0, 0.0, 100.0, 100.0)),
            source_layers: vec![Some(SourceLayer { ids: vec![NodeId(7)], names: vec!["Art".into()] }), None],
            source_doc: Some(3),
            symbol_variants: BTreeMap::from([(
                "Card [0: Star]".to_string(),
                SymbolVariant {
                    of: "Card".into(),
                    swaps: vec![vectorcraft_doc::SymbolSwap { path: vec![0], symbol: "Star".into(), scale: [0.5, 2.0] }],
                },
            )]),
            source_profiles: Some(["sRGB".into(), "FOGRA39".into()]),
            units: Unit::Millimeters,
            source_canvas: CanvasKind::Infinite,
            shared_mask_objects: 5,
            shared_definition_masks: 7,
            source_settings: SourceSettings {
                color_mode: vectorcraft_doc::ColorMode::Cmyk,
                color_profiles: vectorcraft_doc::ColorProfiles { rgb: None, cmyk: Some("FOGRA39".into()) },
                spot_use_lab: false,
                raster_effects: vectorcraft_doc::RasterEffectsSettings { add_around: 12.0, ..Default::default() },
                raster_effects_ppi: 150.0,
                ..Default::default()
            },
            ..Clipboard::default()
        }
    }

    #[test]
    fn bounded_private_copy_keeps_the_exact_limit_and_refuses_one_byte_less() {
        let clip = copy();
        let full = clip.to_private();
        let bounded = clip.to_private_bounded(full.len()).expect("the complete copy fits");
        assert!(bounded.capacity() <= full.len(), "the buffer grew to {} bytes past the {}-byte limit", bounded.capacity(), full.len());
        assert!(Clipboard::from_private(&bounded).is_ok());
        assert!(clip.to_private_bounded(full.len() - 1).is_none());
        assert_eq!(clip.private_or_note(full.len() - 1).err().as_deref(), Some(TOO_MUCH_FOR_PRIVATE));
    }

    /// Copy says that the art is too large only when a limit left the format out.
    #[test]
    fn a_private_copy_that_fails_is_noted_with_its_reason() {
        let failed = FormatError::Encode("a value has no JSON".into());
        assert_eq!(private_note(false, &failed), NOT_MADE_PRIVATE);
        assert_eq!(private_note(true, &failed), TOO_MUCH_FOR_PRIVATE);
        assert_eq!(private_note(false, &FormatError::TooMuchArt), TOO_MUCH_FOR_PRIVATE);
    }

    /// The layer that a copy's document puts the objects on takes no id of an object in an opacity mask: that
    /// object would get a new one, and a symbol set would lose its density with it.
    #[test]
    fn the_layer_of_a_copy_leaves_the_ids_in_opacity_masks() {
        let mut set = Node::group(NodeId(101), vec![]);
        set.name = Some(vectorcraft_doc::SYMBOL_SET.into());
        let mut masked = Node::path(NodeId(10), PathData::default(), Default::default());
        masked.extras_mut().mask =
            Some(Box::new(vectorcraft_doc::OpacityMask { art: Arc::new(set), clip: true, invert: false, disabled: false, linked: true }));
        let clip = Clipboard {
            nodes: vec![masked.clone()],
            set_densities: BTreeMap::from([(NodeId(101), Value::from(2.0))]),
            stored_set_densities: BTreeMap::from([(NodeId(100), Value::from(3.0))]),
            ..Clipboard::default()
        };
        let d = clip.own_document();
        assert_eq!(d.layers[0].id, NodeId(102));
        let copied = &*d.layers[0].children().unwrap()[0];
        assert_eq!(copied, &masked);
        assert_eq!(d.set_densities_of(std::slice::from_ref(copied)), clip.set_densities);
    }

    /// A copy is encoded only when its document fits the limit a read has. Profiles add to that document,
    /// so a copy with no room for them there is encoded without them.
    #[test]
    fn a_copy_counts_its_document_against_the_limit_of_a_read() {
        let clip = copy();
        let made = |limit: u64, profiles: BTreeMap<String, Vec<u8>>| clip.private_with_profiles(Some(1), (usize::MAX, limit), profiles);
        let (mut refused, mut taken) = (0, 1 << 20);
        while taken - refused > 1 {
            let limit = (refused + taken) / 2;
            if made(limit, BTreeMap::new()).is_ok() {
                taken = limit;
            } else {
                refused = limit;
            }
        }
        let bytes = made(taken, BTreeMap::new()).expect("the copy fits");
        let side: [u8; 8] = bytes[MAGIC.len() + 4..][..8].try_into().unwrap();
        let document = &bytes[HEADER + usize::try_from(u64::from_le_bytes(side)).unwrap()..];
        assert!(vectorcraft_format::load_file_capped(document, taken).is_ok(), "{taken}");
        assert!(vectorcraft_format::load_file_capped(document, refused).is_err(), "{refused}");
        let profile = BTreeMap::from([("Carried".to_string(), vec![7; 8])]);
        assert!(made(1 << 20, profile.clone()).is_ok());
        assert_eq!(made(taken, profile).err(), Some(TOO_MUCH_FOR_PRIVATE));
    }

    #[test]
    fn a_copy_round_trips_through_the_private_flavour() {
        let clip = copy();
        let mut bytes = clip.to_private();
        // A Windows read may return zero bytes past the data.
        bytes.extend([0; 16]);
        assert_eq!(Clipboard::from_private(&bytes).unwrap(), clip);
    }

    /// A symbol set with the id `id` of one path.
    fn symbol_set(id: u64, child: u64) -> Node {
        let corners = [Point::new(0.0, 0.0), Point::new(10.0, 0.0), Point::new(10.0, 20.0)];
        let path = Node::path(NodeId(child), PathData::single(SubPath::polyline(&corners, true)), Default::default());
        let mut set = Node::group(NodeId(id), vec![Arc::new(path)]);
        set.name = Some("Symbol Set".into());
        set
    }

    /// The document made of a clipboard gives a set a new id when an object before it has that id. The
    /// clipboard made of that document has the density of the set under the new id.
    #[test]
    fn a_set_with_a_repeated_id_keeps_its_density_under_its_new_id() {
        let rect = |id: u64| Node::clone(&symbol_set(100, id).children().unwrap()[0]);
        let row = vectorcraft_doc::Symbol { name: "Row".into(), art: Arc::new(symbol_set(5, 8)), dynamic: false };
        let clip = Clipboard {
            nodes: vec![rect(5), rect(6), symbol_set(6, 7)],
            symbols: vec![row],
            set_densities: BTreeMap::from([(NodeId(6), Value::from(3.0))]),
            stored_set_densities: BTreeMap::from([(NodeId(5), Value::from(2.0))]),
            ..Clipboard::default()
        };
        let same = |c: &vectorcraft_color::Color| *c;
        for (how, made) in [
            ("private", Clipboard::from_private(&clip.to_private()).unwrap()),
            ("colors", clip.with_colors(&same, &same, false)),
            ("type", clip.with_type_of(clip.measuring_document())),
        ] {
            let (placed, stored) = (made.nodes[2].id, made.symbols[0].art.id);
            assert_ne!(placed, NodeId(6), "{how}");
            assert_ne!(stored, NodeId(5), "{how}");
            assert_eq!(made.set_densities.get(&placed), Some(&Value::from(3.0)), "{how}");
            assert_eq!(made.set_densities.get(&NodeId(5)), None, "{how}: the density of the set in the symbol");
            assert_eq!(made.stored_set_densities, BTreeMap::from([(stored, Value::from(2.0))]), "{how}");
        }
    }

    /// An object in an opacity mask with the id of a stored set does not get the density of that set.
    #[test]
    fn an_object_in_a_mask_never_takes_the_density_of_a_stored_set() {
        let rect = |id: u64| Node::clone(&symbol_set(100, id).children().unwrap()[0]);
        let mut masked = rect(5);
        masked.extras_mut().mask =
            Some(Box::new(vectorcraft_doc::OpacityMask { art: Arc::new(rect(6)), clip: true, invert: false, disabled: false, linked: true }));
        let clip = Clipboard {
            nodes: vec![masked],
            symbols: vec![vectorcraft_doc::Symbol { name: "Row".into(), art: Arc::new(symbol_set(6, 8)), dynamic: false }],
            stored_set_densities: BTreeMap::from([(NodeId(6), Value::from(2.0))]),
            ..Clipboard::default()
        };
        let made = Clipboard::from_private(&clip.to_private()).unwrap();
        assert_eq!(made.set_densities, BTreeMap::new());
        assert_eq!(made.stored_set_densities, BTreeMap::from([(made.symbols[0].art.id, Value::from(2.0))]));
    }

    /// The opacity mask of a second object that shares it has new ids in the document of a copy. In the document that
    /// other apps get drawn, its random effect has the value it takes in the clipboard. It stays random where the
    /// objects are copied again, and in a copy that another process reads.
    #[test]
    fn a_shared_mask_is_drawn_alike_for_other_apps_and_stays_random_in_a_paste() {
        let given = serde_json::json!({"random": true, "moveH": 100});
        let mut random = Node::clone(&symbol_set(100, 20).children().unwrap()[0]);
        random.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: given.clone(), visible: true });
        let mask = vectorcraft_doc::OpacityMask::new(random, true);
        let masked = |id: u64| Node::clone(&symbol_set(100, id).children().unwrap()[0]).with_mask(Some(Box::new(mask.clone())));
        let clip = Clipboard { nodes: vec![masked(10), masked(11)], ..Clipboard::default() };
        let masks = |d: &Document| -> Vec<(NodeId, Value, Value)> {
            let art = d.layers[0].children().unwrap().iter().map(|n| &n.extras().mask.as_ref().unwrap().art);
            art.map(|art| (art.id, art.appearance.effects[0].params["random"].clone(), art.appearance.effects[0].params["moveH"].clone())).collect()
        };
        let read = Clipboard::from_private(&clip.to_private()).unwrap();
        for (how, d) in [("copied again", clip.to_document()), ("another process", read.to_document())] {
            let masks = masks(&d);
            let [(first, ..), (second, random, value)] = &masks[..] else { panic!("{how}: two masks") };
            assert_eq!(*first, NodeId(20), "{how}");
            assert_ne!(second, first, "{how}");
            assert_eq!((random, value), (&given["random"], &given["moveH"]), "{how}");
        }
        let drawn = serde_json::json!(100.0 * vectorcraft_doc::random_transform::share(20, 2));
        let shown = masks(&clip.shown_document());
        assert_eq!(shown[0], (NodeId(20), given["random"].clone(), given["moveH"].clone()));
        assert_ne!(shown[1].0, NodeId(20));
        assert_eq!((&shown[1].1, &shown[1].2), (&Value::from(false), &drawn));
    }

    /// A copy whose document has no densities, as earlier versions write it, gives those of its side record.
    #[test]
    fn a_copy_with_densities_in_its_side_record_only_keeps_them() {
        let clip =
            Clipboard { nodes: vec![symbol_set(5, 6)], set_densities: BTreeMap::from([(NodeId(5), Value::from(2.0))]), ..Clipboard::default() };
        let bytes = clip.to_private();
        let lengths = MAGIC.len() + 4;
        let side = u64::from_le_bytes(bytes[lengths..lengths + 8].try_into().unwrap());
        let document = HEADER + usize::try_from(side).unwrap();
        let mut d = vectorcraft_format::load_file(&bytes[document..]).unwrap().doc;
        assert!(d.unknown.remove(Document::SYMBOL_SET_DENSITY_KEY).is_some());
        let saved = vectorcraft_format::save_file(&d);
        let length = (saved.len() as u64).to_le_bytes();
        let earlier = [&bytes[..lengths + 8], &length[..], &bytes[HEADER..document], &saved[..]].concat();
        assert_eq!(Clipboard::from_private(&earlier).unwrap().set_densities, clip.set_densities);
    }

    #[test]
    fn older_source_settings_default_to_lab_spot_colors() {
        let settings: SourceSettings = serde_json::from_str(r#"{"color_mode":"Cmyk","raster_effects_ppi":150.0}"#).unwrap();
        assert!(settings.spot_use_lab);
        assert_eq!(settings.color_mode, vectorcraft_doc::ColorMode::Cmyk);
        assert_eq!(settings.raster_effects_ppi, 150.0);
    }

    /// A copy's raster effects settings are held to the limits a document's file is.
    #[test]
    fn a_copys_raster_effects_settings_are_kept_within_limits() {
        for ((ppi, around), want) in [((1e300, 1e9), (2400.0, 1000.0)), ((-300.0, -5.0), (1.0, 0.0))] {
            let mut clip = copy();
            clip.source_settings.raster_effects_ppi = ppi;
            clip.source_settings.raster_effects.add_around = around;
            let back = Clipboard::from_private(&clip.to_private()).unwrap().source_settings;
            assert_eq!((back.raster_effects_ppi, back.raster_effects.add_around), want);
        }
    }

    /// A copy holding an object past a standard canvas's limit keeps it through the private flavour;
    /// a copy within the limit is written as version 5.
    #[test]
    fn a_copy_of_far_art_round_trips_through_the_private_flavour() {
        let mut clip = copy();
        let near = clip.to_private();
        let far = [Point::new(9.0e8, 0.0), Point::new(9.0e8 + 10.0, 0.0), Point::new(9.0e8, 10.0)];
        clip.nodes.push(Node::path(NodeId(3), PathData::single(SubPath::polyline(&far, true)), Default::default()));
        let back = Clipboard::from_private(&clip.to_private()).unwrap();
        assert_eq!(back.nodes.len(), 3, "the far path is kept");
        assert_eq!(back, clip);
        let version = |bytes: &[u8]| {
            let side = u64::from_le_bytes(bytes[MAGIC.len() + 4..MAGIC.len() + 12].try_into().unwrap());
            let doc = &bytes[HEADER + usize::try_from(side).unwrap()..];
            vectorcraft_format::load_file(doc).unwrap().info.version
        };
        assert_eq!(version(&near), vectorcraft_format::LIVE_STAR_SINCE);
    }

    #[test]
    fn a_copy_from_another_process_has_no_source_document() {
        let clip = copy();
        let tag = super::super::process_tag().unwrap();
        assert_eq!(Clipboard::from_private(&clip.private_from(Some(tag))).unwrap(), clip);
        // `None` is a process without random numbers.
        for process in [Some(!tag), None] {
            let back = Clipboard::from_private(&clip.private_from(process)).unwrap();
            assert_eq!(back, Clipboard { source_doc: None, ..clip.clone() }, "{process:?}");
        }
    }

    #[test]
    fn a_newer_or_cut_short_copy_is_refused() {
        let bytes = copy().to_private();
        let mut newer = bytes.clone();
        newer[MAGIC.len()..MAGIC.len() + 4].copy_from_slice(&(VERSION + 1).to_le_bytes());
        assert!(Clipboard::from_private(&newer).is_err());
        assert!(Clipboard::from_private(&bytes[..bytes.len() - 1]).is_err());
    }

    /// A copy that decodes to nothing pastable is refused, so the paste takes the next type on offer.
    #[cfg(feature = "craft-objects")]
    #[test]
    fn a_copy_with_nothing_to_paste_is_refused() {
        let empty = craft_objects::Payload::new(craft_objects::model::Generator { app: "Test".into(), version: "1".into() });
        let bytes = craft_objects::bundle::encode(&empty, &craft_objects::Limits::DEFAULT).unwrap();
        assert!(Clipboard::from_copy(OBJECTS, &bytes).is_err());
        assert!(Clipboard::from_copy(PRIVATE, &Clipboard::default().to_private()).is_err());
        assert!(Clipboard::from_copy(OBJECTS, &copy().to_objects_bundle().unwrap()).is_ok());
    }
}
