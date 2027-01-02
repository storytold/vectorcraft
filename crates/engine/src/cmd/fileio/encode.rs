//! One encoder per writable format. Each format's options are parsed, typed, from the export params
//! (unknown keys are ignored, so one params object can carry the options of several formats).

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use craft_geom::Rect;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use vectorcraft_doc::color::{Color, Paint};
use vectorcraft_doc::open_fills::with_closed_parts;
use vectorcraft_doc::symbol_overrides::root_shown;
use vectorcraft_doc::{Artboard, CanvasKind, Document, Node, NodeId, NodeKind, SYMBOL_SIZES, SymbolOverride};
use vectorcraft_render::AntiAlias;
use vectorcraft_render::addons::halftone::uncut_strokes;
use vectorcraft_render::effects::stroke::{STROKE_OUTLINE_LOBES, with_lobe_fallback};
use vectorcraft_render::encode::jpeg::{self, JpegOptions};
use vectorcraft_render::encode::quantize::{Dither, PaletteOptions, Reduction};
use vectorcraft_render::encode::tiff::{ByteOrder, TiffOptions};
use vectorcraft_render::encode::{RasterExportOptions, RasterFormat, bmp, psd, tga};

use super::super::fileinfo::{JPEG_PACKET_TOO_LONG, fits_jpeg, xmp_packet};
use super::super::links::LinkBase;
use super::super::{EngineError, Result, bad, color_value, parse_range};
use super::Format;
use super::imagemap::{self, MapKind};
use super::screens::ScreenSize;

const C: &str = "document.export";

/// The most characters of an object's name that a PSD export's warning quotes.
const MAX_NOTE_NAME: usize = 40;

/// The params that pick artboards (the fields of [`ArtboardPick`]).
pub const ARTBOARD_PARAMS: [&str; 3] = ["artboard", "artboards", "range"];

/// Which artboards an export covers: `range` (`"1-3, 5"`, 1-based, or `"all"`) wins over
/// `artboards` (0-based), which wins over `artboard`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ArtboardPick {
    pub artboard: Option<usize>,
    pub artboards: Option<Vec<usize>>,
    pub range: Option<String>,
}

impl ArtboardPick {
    /// The named artboards (`None`: none named), checked against the document's `count`.
    pub fn resolve(&self, count: usize) -> std::result::Result<Option<Vec<usize>>, String> {
        let v = match (&self.range, &self.artboards, self.artboard) {
            (Some(r), _, _) if r.trim().eq_ignore_ascii_case("all") => (0..count).collect(),
            (Some(r), _, _) => parse_range(r, count)?,
            (None, Some(a), _) => a.clone(),
            (None, None, Some(a)) => vec![a],
            (None, None, None) => return Ok(None),
        };
        if v.is_empty() {
            return Err("no artboards named".into());
        }
        match v.iter().find(|i| **i >= count) {
            Some(i) => Err(format!("no artboard {i} (0-based; the document has {count})")),
            None => Ok(Some(v)),
        }
    }

    /// The one artboard a single-image format writes (default: the first).
    pub fn one(&self, count: usize) -> std::result::Result<usize, String> {
        match self.resolve(count)?.as_deref() {
            None if count > 0 => Ok(0),
            None => Err("the document has no artboard".into()),
            Some([i]) => Ok(*i),
            Some(_) => Err("this format holds one artboard: export several as PDF or with document.exportForScreens".into()),
        }
    }
}

/// What an export writes: its files (one, or one per artboard for an SVG of several artboards)
/// and the image files an SVG links to.
#[derive(Default)]
pub struct Encoded {
    /// `(artboard, bytes)`; the artboard names the file when there are several.
    pub files: Vec<(Option<usize>, Vec<u8>)>,
    /// Images to write next to the file(s) (SVG `images: "link"`).
    pub linked: Vec<vectorcraft_svg::LinkedImage>,
    /// Image maps, each written beside its image under the image's name (raster `imageMap`).
    pub maps: Vec<imagemap::Map>,
    /// The encoder's warnings: what the file leaves out of the document or writes differently
    /// ([`NoteKind::Loss`]).
    pub warnings: Vec<String>,
    /// The encoder's notes on the options: options not applied yet or applied another way, and
    /// what an option turns off ([`NoteKind::Setting`]). A reply gives them after the warnings
    /// ([`Self::notes`]).
    pub setting_notes: Vec<String>,
    /// What joins the file's stem and the artboard name when there is a file per artboard
    /// (default `-`; EPS uses `_`, as the reference app names them).
    pub joiner: Option<&'static str>,
    /// The areas of the document whose objects the files hold, for the checks of their type's fonts, of the
    /// linked files they draw from previews, of incomplete effects and of shaded 3D faces; `None`: the whole
    /// of it. The area of an image is that of its whole pixels. The area of an EPS page includes the 1 pt
    /// around it, unless stroke trimming crops the art to the page.
    pub(super) areas: Option<Vec<Rect>>,
    /// The art the files can hold besides shown objects, for the incomplete-effect check.
    pub(super) held: super::HeldArt,
    /// The art that the layer records of each PSD draw ([`psd::LayerReport::art`]), hidden layers included, in the
    /// order of [`Self::areas`]. Empty for a PSD without records, and the list is empty for the other formats.
    pub(super) layer_art: Vec<Vec<Arc<Node>>>,
    /// An EMF, WMF or PICT that differs from the art in a way that can be seen
    /// ([`vectorcraft_metafile::Output::changes_look`]); `false` for the other formats.
    pub(crate) metafile_changes_look: bool,
}

/// What a note an export gives with its file is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteKind {
    /// Something of the document (its art, type, layers or artboards) that the file leaves out or
    /// that reaches it changed: the format, its version or a limit can't hold it, or the export
    /// couldn't write it.
    Loss,
    /// An option the export didn't apply or applied another way while the art reaches the file as
    /// it looks, or something left out because an option turns it off.
    Setting,
}

/// A note an export gives with its file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    /// What the note is about.
    pub kind: NoteKind,
    /// The note, in English.
    pub text: String,
}

impl Note {
    /// A note about what the file loses ([`NoteKind::Loss`]).
    pub fn loss(text: impl Into<String>) -> Self {
        Self { kind: NoteKind::Loss, text: text.into() }
    }

    /// A note on the options ([`NoteKind::Setting`]).
    pub fn setting(text: impl Into<String>) -> Self {
        Self { kind: NoteKind::Setting, text: text.into() }
    }
}

/// The texts of `notes` in the order a reply gives them: the losses first, then the notes on the
/// options, each kind in the order given (the status bar names the first).
pub fn note_texts(notes: &[Note]) -> Vec<String> {
    let of = |kind| notes.iter().filter(move |n| n.kind == kind).map(|n| n.text.clone());
    of(NoteKind::Loss).chain(of(NoteKind::Setting)).collect()
}

/// How the warning starts that a file was written without its native editing data. The reason comes after it.
pub const EDITING_LEFT_OUT: &str = "Editing data was left out: ";

/// Return the editing bytes and report any loss, or why the attachment was left out.
pub(super) fn editing_attachment(saved: super::native::SavedAttachment, warn: impl FnOnce(String)) -> Option<Vec<u8>> {
    match saved {
        Ok((bytes, warning)) => {
            if let Some(warning) = warning {
                warn(warning.to_owned());
            }
            Some(bytes)
        }
        Err(error) => {
            warn(format!("{EDITING_LEFT_OUT}{error}"));
            None
        }
    }
}

/// Add `note` to `notes` unless a note with its text is there already.
pub(super) fn add_note(notes: &mut Vec<Note>, note: Note) {
    if !notes.iter().any(|n| n.text == note.text) {
        notes.push(note);
    }
}

/// Whether `\` separates folders in a path: on Windows and on the web, where paths may come from
/// Windows. On other platforms `\` is a character of a file name.
const BACKSLASH_SEPARATES: bool = cfg!(any(windows, target_arch = "wasm32"));

/// The length of `path`'s folder part, its last separator included.
fn dir_len(path: &str, backslash: bool) -> usize {
    let at = if backslash { path.rfind(['/', '\\']) } else { path.rfind('/') };
    at.map_or(0, |i| i + 1)
}

/// The folder part of `path`, its last separator included; empty for a file name.
pub(crate) fn folder_of(path: &str) -> &str {
    &path[..dir_len(path, BACKSLASH_SEPARATES)]
}

#[cfg(test)]
mod dir_tests {
    #[test]
    fn a_backslash_is_part_of_a_file_name_where_it_does_not_separate_folders() {
        assert_eq!(super::dir_len("out/a\\b.svg", false), 4, "the file a\\b.svg is in out/");
        assert_eq!(super::dir_len("a\\b.svg", false), 0);
        assert_eq!(super::dir_len("out\\a\\b.svg", true), 6);
        assert_eq!(super::dir_len("b.svg", true), 0);
    }
}

impl Encoded {
    pub(super) fn one(bytes: Vec<u8>) -> Self {
        Self { files: vec![(None, bytes)], ..Self::default() }
    }

    /// The file `bytes` with `notes`, each in the list of its kind, in the order given.
    pub(super) fn one_with_notes(bytes: Vec<u8>, notes: Vec<Note>) -> Self {
        let mut enc = Self::one(bytes);
        for n in notes {
            match n.kind {
                NoteKind::Loss => enc.warnings.push(n.text),
                NoteKind::Setting => enc.setting_notes.push(n.text),
            }
        }
        enc
    }

    /// Add each of `texts` to [`Self::warnings`] unless it is there already.
    pub(super) fn add_warnings<'a>(&mut self, texts: impl IntoIterator<Item = &'a str>) {
        for t in texts {
            if !self.warnings.iter().any(|w| w == t) {
                self.warnings.push(t.to_owned());
            }
        }
    }

    /// Add each of `texts` to [`Self::setting_notes`] unless a note with its text is there already.
    pub(super) fn add_setting_notes(&mut self, texts: impl IntoIterator<Item = String>) {
        for t in texts {
            if !self.warnings.contains(&t) && !self.setting_notes.contains(&t) {
                self.setting_notes.push(t);
            }
        }
    }

    /// Every note with its kind: the warnings, then the notes on the options that aren't also
    /// warnings.
    pub fn kinded_notes(&self) -> Vec<Note> {
        let settings = self.setting_notes.iter().filter(|t| !self.warnings.contains(t)).map(Note::setting);
        self.warnings.iter().map(Note::loss).chain(settings).collect()
    }

    /// The notes' texts in the order a reply gives them ([`note_texts`]): the warnings, then the
    /// notes on the options, each once.
    pub fn notes(&self) -> Vec<String> {
        note_texts(&self.kinded_notes())
    }

    /// Every file to write for the destination `path` (a path or a file name): the file itself
    /// when there is one, else `{stem}-{artboard name}.{ext}` beside it (see `joiner`; a file of no artboard
    /// among several, as Save's master file, is the file itself), then the linked images beside it
    /// under their own names, then the image maps as `{image stem}.html` or `.map`.
    pub fn named<'a>(&'a self, doc: &Document, path: &str) -> Vec<(String, Cow<'a, [u8]>)> {
        // Siblings keep the path's own separators (this runs on every platform and on the web).
        let dir = folder_of(path);
        let sibling = |name: &str| format!("{dir}{name}");
        let mut out: Vec<(String, Cow<[u8]>)> = match self.files.as_slice() {
            [(_, bytes)] => vec![(path.to_string(), Cow::Borrowed(bytes.as_slice()))],
            files => {
                let boards: Vec<usize> = files.iter().filter_map(|(b, _)| *b).collect();
                let file = std::path::Path::new(&path[dir.len()..]);
                let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let ext = file.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
                let mut names = super::artboard_file_names(doc, &boards).into_iter();
                files
                    .iter()
                    .map(|(b, bytes)| {
                        let name = match b {
                            None => path.to_string(),
                            Some(_) => sibling(&format!("{stem}{}{}{ext}", self.joiner.unwrap_or("-"), names.next().unwrap_or_default())),
                        };
                        (name, Cow::Borrowed(bytes.as_slice()))
                    })
                    .collect()
            }
        };
        let maps: Vec<(String, Cow<[u8]>)> = self
            .maps
            .iter()
            .filter_map(|m| {
                let image = std::path::Path::new(&out.get(m.file)?.0);
                let name = image.file_name()?.to_string_lossy();
                Some((image.with_extension(m.kind.ext()).to_string_lossy().into_owned(), Cow::Owned(m.text(&name).into_bytes())))
            })
            .collect();
        out.extend(self.linked.iter().map(|l| (sibling(&l.name), Cow::Borrowed(l.bytes.as_slice()))));
        out.extend(maps);
        out
    }

    /// The one file and the notes, when the export wrote nothing else.
    fn single(self, f: &Format) -> Result<(Vec<u8>, Vec<Note>)> {
        if !self.linked.is_empty() || !self.maps.is_empty() {
            return Err(bad(C, format!("{} with linked images or an image map writes several files: use document.export", f.label)));
        }
        let notes = self.kinded_notes();
        match <[_; 1]>::try_from(self.files) {
            Ok([(_, bytes)]) => Ok((bytes, notes)),
            Err(_) => Err(bad(C, format!("{} writes one file per artboard here: use document.export, or name one artboard", f.label))),
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RasterOptions {
    #[serde(flatten)]
    boards: ArtboardPick,
    scale: Option<f64>,
    /// Pixels per inch (wins over `scale`).
    ppi: Option<f64>,
    /// The width of each file in pixels (wins over `height`, `ppi` and `scale`).
    width: Option<f64>,
    /// The height of each file in pixels (wins over `ppi` and `scale`).
    height: Option<f64>,
    /// JPEG and lossy WebP quality, read by [`RasterOptions::quality`].
    quality: Option<Value>,
    background: Option<Value>,
    anti_alias: Option<String>,
    interlaced: Option<bool>,
    color_model: Option<String>,
    method: Option<String>,
    scans: Option<u8>,
    embed_icc: Option<bool>,
    image_map: Option<String>,
    colors: Option<u16>,
    reduction: Option<String>,
    dither: Option<String>,
    dither_amount: Option<u8>,
    transparency: Option<bool>,
    /// GIF and PNG-8 with `transparency`: none, diffusion, pattern or noise, read by
    /// [`RasterOptions::transparency_dither`] (other formats do not check it).
    transparency_dither: Option<Value>,
    /// The diffusion transparency dither's strength, 0–100, read as `transparency_dither` is.
    transparency_dither_amount: Option<Value>,
    matte: Option<Value>,
    lossless: Option<bool>,
    lzw: Option<bool>,
    byte_order: Option<String>,
    /// BMP and Targa bits per pixel.
    depth: Option<u8>,
    /// BMP layout: `windows` or `os2`.
    file_format: Option<String>,
    rle: Option<bool>,
    flip_rows: Option<bool>,
    /// PSD: Write Layers.
    layers: Option<bool>,
    max_editability: Option<bool>,
    /// PSD: Preserve Text Editability (with layers).
    preserve_text: Option<bool>,
    hidden_layers: Option<bool>,
    /// Appearance of Black › Printing / Exporting (`prefs.blackOutput`); agents can set it here too.
    rich_black: Option<bool>,
}

/// `ppi` with its scale kept within 0.01–64 pixels per point.
pub(super) fn clamped_ppi(ppi: f64) -> f64 {
    (ppi / 72.0).clamp(0.01, 64.0) * 72.0
}

/// How a note names the limit that `scale` pixels per point is past; `None` within 0.01–64.
fn passed_limit(scale: f64) -> Option<&'static str> {
    if scale > 64.0 {
        Some("more than 64")
    } else if scale < 0.01 {
        Some("less than 0.01")
    } else {
        None
    }
}

impl RasterOptions {
    /// `quality` as given: `None` when absent or null, else a whole number 0–255 (JPEG caps it at
    /// 100; WebP refuses more than 100), or an error naming it.
    fn quality(&self) -> Result<Option<u8>> {
        match &self.quality {
            None | Some(Value::Null) => Ok(None),
            Some(v) => v
                .as_u64()
                .and_then(|q| u8::try_from(q).ok())
                .map(Some)
                .ok_or_else(|| bad(C, format!("quality must be a whole number from 0 to 100, not {v}"))),
        }
    }

    /// GIF and PNG-8: `transparencyDither` (absent: none, which cuts at half opacity, not
    /// `Dither`'s own default) and `transparencyDitherAmount` (0–100, default 100), or an error.
    fn transparency_dither(&self) -> Result<(Dither, u8)> {
        const IDS: &str = "none, diffusion, pattern or noise";
        let method = match &self.transparency_dither {
            None | Some(Value::Null) => PaletteOptions::default().transparency_dither,
            Some(Value::String(s)) => parse(Some(s), Dither::from_id, "transparencyDither", IDS)?,
            Some(v) => return Err(bad(C, format!("transparencyDither must be {IDS}, not {v}"))),
        };
        let amount = match &self.transparency_dither_amount {
            None | Some(Value::Null) => 100,
            Some(v) => v
                .as_u64()
                .filter(|n| *n <= 100)
                .and_then(|n| u8::try_from(n).ok())
                .ok_or_else(|| bad(C, format!("transparencyDitherAmount must be a whole number from 0 to 100, not {v}")))?,
        };
        Ok((method, amount))
    }

    /// The pixel size each file is scaled to: `width`, else `height`; `None` when neither is set.
    fn pixel_size(&self) -> Result<Option<ScreenSize>> {
        let checked = |key: &str, n: f64| {
            if n.is_finite() && n > 0.0 { Ok(n) } else { Err(bad(C, format!("{key} must be a positive number, not {n}"))) }
        };
        match (self.width, self.height) {
            (Some(w), _) => checked("width", w).map(|w| Some(ScreenSize::Width(w))),
            (None, Some(h)) => checked("height", h).map(|h| Some(ScreenSize::Height(h))),
            (None, None) => Ok(None),
        }
    }

    /// The render and encoder settings: `ppi`, else 72 × `scale`, else the document's resolution,
    /// within 0.01–64 pixels per point (a `ppi` or `scale` that isn't positive is an error);
    /// `background`, else `page` (the document's background).
    fn settings(&self, page: Option<[u8; 3]>, document_ppi: f64) -> Result<RasterExportOptions> {
        if let Some(ppi) = self.ppi.filter(|p| !(p.is_finite() && *p > 0.0)) {
            return Err(bad(C, format!("ppi must be a positive number, not {ppi}")));
        }
        if let Some(scale) = self.scale.filter(|s| !(s.is_finite() && *s > 0.0)) {
            return Err(bad(C, format!("scale must be a positive number, not {scale}")));
        }
        let ppi = self.ppi.unwrap_or_else(|| self.scale.map_or(document_ppi, |scale| 72.0 * scale));
        let color_model = parse(self.color_model.as_deref(), jpeg::ColorModel::from_id, "colorModel", "rgb, cmyk or gray")?;
        let embed_icc = self.embed_icc.unwrap_or(true);
        Ok(RasterExportOptions {
            ppi: clamped_ppi(ppi),
            background: match &self.background {
                Some(v) => background(v).map_err(|e| bad(C, e))?,
                None => page,
            },
            anti_alias: self.anti_alias.as_deref().map(anti_alias).transpose().map_err(|e| bad(C, e))?.unwrap_or_default(),
            interlaced: self.interlaced.unwrap_or(false),
            quality: self.quality()?.unwrap_or(90).min(100),
            webp_lossless: self.lossless.unwrap_or(true),
            webp_embed_icc: embed_icc,
            jpeg: JpegOptions {
                color_model,
                method: parse(self.method.as_deref(), jpeg::Method::from_id, "method", "baseline, optimized or progressive")?,
                scans: self.scans.unwrap_or(3).clamp(*jpeg::SCANS.start(), *jpeg::SCANS.end()),
                embed_icc,
            },
            palette: PaletteOptions {
                colors: self.colors.unwrap_or(256).clamp(2, 256),
                reduction: parse(
                    self.reduction.as_deref(),
                    Reduction::from_id,
                    "reduction",
                    "perceptual, selective, adaptive, web, blackWhite or gray",
                )?,
                dither: parse(self.dither.as_deref(), Dither::from_id, "dither", "none, diffusion, pattern or noise")?,
                dither_amount: self.dither_amount.unwrap_or(100).min(100),
                transparency: self.transparency.unwrap_or(true),
                matte: match &self.matte {
                    Some(v) => background(v).map_err(|e| bad(C, format!("matte: {e}")))?,
                    None => Some([255; 3]),
                },
                ..PaletteOptions::default()
            },
            tiff: TiffOptions {
                color_model,
                lzw: self.lzw.unwrap_or(true),
                byte_order: parse(self.byte_order.as_deref(), ByteOrder::from_id, "byteOrder", "little or big")?,
                embed_icc,
            },
            bmp: bmp::BmpOptions {
                os2: parse(self.file_format.as_deref(), bmp_layout, "fileFormat", "windows or os2")?,
                depth: self.depth.unwrap_or(24),
                rle: self.rle.unwrap_or(false),
                top_down: self.flip_rows.unwrap_or(false),
                gray: color_model == jpeg::ColorModel::Gray,
            },
            tga: {
                let gray = color_model == jpeg::ColorModel::Gray;
                tga::TgaOptions { depth: self.depth.unwrap_or_else(|| tga::TgaOptions::default_depth(gray)), gray }
            },
            psd: psd::PsdOptions {
                color_model,
                layers: self.layers.unwrap_or(true),
                max_editability: self.max_editability.unwrap_or(false),
                preserve_text: self.preserve_text.unwrap_or(false),
                hidden_layers: self.hidden_layers.unwrap_or(false),
                embed_icc,
            },
            rich_black: self.rich_black.unwrap_or(false),
            xmp: None,
        })
    }
}

/// The BMP layout by name: `true` for OS/2.
fn bmp_layout(s: &str) -> Option<bool> {
    match s.to_ascii_lowercase().as_str() {
        "windows" => Some(false),
        "os2" | "os/2" => Some(true),
        _ => None,
    }
}

/// Refuse options `format` can't write together: BMP and Targa depths and layouts, and colour
/// models (BMP and Targa are RGB or grey).
fn check_options(format: RasterFormat, o: &RasterExportOptions) -> Result<()> {
    let model = o.jpeg.color_model;
    let r = match format {
        RasterFormat::Bmp if model == jpeg::ColorModel::Cmyk => Err("BMP files are RGB or grayscale: colorModel rgb or gray".to_string()),
        RasterFormat::Tga if model == jpeg::ColorModel::Cmyk => Err("Targa files are RGB or grayscale: colorModel rgb or gray".to_string()),
        RasterFormat::Psd if o.psd.preserve_text && !o.psd.layers => Err("preserveText writes type layers: it needs layers: true".to_string()),
        RasterFormat::Bmp => o.bmp.check(),
        RasterFormat::Tga => o.tga.check(),
        _ => Ok(()),
    };
    r.map_err(|e| bad(C, e))
}

/// An enum option by id (its default when absent).
fn parse<T: Default>(v: Option<&str>, from_id: fn(&str) -> Option<T>, name: &str, ids: &str) -> Result<T> {
    v.map(|s| from_id(s).ok_or_else(|| bad(C, format!("{name} `{s}`: {ids}")))).transpose().map(Option::unwrap_or_default)
}

/// A raster background: `transparent` (also `none` or null), `white`, `black` or a colour
/// (`"#rrggbb"`, `[r, g, b]` 0–1, `{c, m, y, k}`, `{gray}`) → opaque RGB, `None` = transparent.
pub(crate) fn background(v: &Value) -> std::result::Result<Option<[u8; 3]>, String> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) if s.eq_ignore_ascii_case("transparent") || s.eq_ignore_ascii_case("none") => Ok(None),
        Value::String(s) if s.eq_ignore_ascii_case("white") => Ok(Some([255; 3])),
        Value::String(s) if s.eq_ignore_ascii_case("black") => Ok(Some([0; 3])),
        other => color_value(other)
            .map(|c| {
                let [r, g, b, _] = c.to_rgba8(1.0);
                Some([r, g, b])
            })
            .ok_or_else(|| format!("background {other}: transparent, white, black or a colour such as \"#ff8800\"")),
    }
}

/// An anti-aliasing mode by id: `none`, `art` or `type`.
pub(crate) fn anti_alias(id: &str) -> std::result::Result<AntiAlias, String> {
    AntiAlias::from_id(id).ok_or_else(|| format!("antiAlias `{id}`: none, art or type"))
}

/// The `useArtboards` param of a PDF, AI, DXF or raster export (SVG has its own): `true` writes every
/// chosen artboard (default all), `false` the bounds of the visible art instead, absent one
/// artboard (raster, DXF) or the chosen pages (PDF, AI). Errors name the command `cmd`.
pub(super) fn use_artboards(cmd: &str, p: &Value) -> Result<Option<bool>> {
    match p.get("useArtboards") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(v) => Err(bad(cmd, format!("useArtboards must be true or false, not {v}"))),
    }
}

/// Set beside `useArtboards: false` for a document whose first artboard is the page of its art
/// already, as a selection's is ([`super::export::selection_page_params`]).
pub(super) const ART_PAGE_IS_ARTBOARD: &str = "_artPageIsArtboard";

/// With `useArtboards: false` in `p`: `doc` without its opacity-mask or symbol editing layer and
/// with one artboard, the bounds of its visible art (or its first artboard, with
/// [`ART_PAGE_IS_ARTBOARD`]), and `p` without the artboard choice. `None`
/// when `useArtboards` is absent, null or true. The objects that `left_out` picks (layers or
/// objects the format leaves out, see [`hidden_nodes`]) are not measured, and a document with no
/// other visible art is refused. `objects` says whether `left_out` can pick more than layers. The
/// bounds hold the brush art that the format's page does ([`page_bounds`]). A layer's
/// own appearance is measured without its template sublayers
/// ([`Document::without_template_sublayers`]). The document returned keeps their art, on the page or
/// off it. For a format whose encoder prepares placed files ([`prepares_its_files`]), the files of the
/// links are looked for from `base`.
pub(super) fn art_page(
    cmd: &str,
    format: &str,
    doc: &Document,
    p: &Value,
    base: LinkBase<'_>,
    objects: bool,
    left_out: impl Fn(&Node) -> bool,
) -> Result<Option<(Document, Value)>> {
    if use_artboards(cmd, p)? != Some(false) {
        return Ok(None);
    }
    let doc = &*doc.without_edit_modes();
    let measure = |doc: &Document| bounds_without(&doc.with_open_fills_hidden().without_template_sublayers(), format, objects, &left_out);
    let bounds = if prepares_its_files(format) { crate::cmd::place::document::measured_full(doc, base, measure) } else { measure(doc) };
    let mut bounds = bounds.ok_or_else(|| bad(cmd, "nothing to export: the document has no visible art"))?;
    if p.get(ART_PAGE_IS_ARTBOARD).and_then(Value::as_bool) == Some(true)
        && let Some(artboard) = doc.artboards.first()
    {
        bounds = artboard.rect;
    }
    let mut q = super::export::without_artboards(p);
    if let Some(o) = q.as_object_mut() {
        o.remove("useArtboards");
        o.remove(ART_PAGE_IS_ARTBOARD);
    }
    Ok(Some((single_artboard(doc, bounds, "Art"), q)))
}

/// The bounds of the visible art of `doc` that a `format` file of the art's bounds draws, as
/// [`art_page`] measures it with that format's default options: for HP-GL without what a plot
/// leaves out ([`vectorcraft_cad::hpgl::write::plots_nothing`]), for other formats all of it (the
/// non-printing layers a PDF leaves out depend on options chosen after the save panel). A native
/// template file keeps its template sublayers, so they count for it. `None` when there is none,
/// which such an export refuses.
pub fn export_art_bounds(doc: &Document, format: &str) -> Option<Rect> {
    let doc = &*doc.without_edit_modes();
    let doc = &*if format == "template" { Cow::Borrowed(doc) } else { doc.without_template_sublayers() };
    let doc = &*doc.with_open_fills_hidden();
    let brushes = vectorcraft_brush::BrushLookup::default();
    let plot = format == "hpgl";
    bounds_without(doc, format, plot, &|n| plot && vectorcraft_cad::hpgl::write::plots_nothing(doc, &brushes, n))
}

/// Whether a `format` file of `doc` that leaves placed images out draws anything: an HP-GL plot, a CMX
/// file, or a DXF or DWG drawing without images.
pub(super) fn draws_without_images(doc: &Document, format: &str) -> bool {
    let doc = &*doc.without_edit_modes();
    let doc = &*doc.without_template_sublayers();
    let doc = &*doc.with_open_fills_hidden();
    let brushes = vectorcraft_brush::BrushLookup::default();
    let plot = format == "hpgl";
    let left_out = |n: &Node| draws_only_images(doc, &brushes, n) || (plot && vectorcraft_cad::hpgl::write::plots_nothing(doc, &brushes, n));
    bounds_without(doc, format, true, &left_out).is_some()
}

/// Whether `n` is a placed image without a paint, crop marks or halftone dots of its own, or a group of
/// only such images, whose clipping path paints nothing. What is hidden in the group does not count.
fn draws_only_images(doc: &Document, brushes: &vectorcraft_brush::BrushLookup, n: &Node) -> bool {
    use vectorcraft_cad::hpgl::write::{paints, plots_nothing};
    if paints(doc, brushes, n) {
        return false;
    }
    match &n.kind {
        NodeKind::Image(_) => plots_nothing(doc, brushes, n),
        NodeKind::Group { children, .. } => {
            let clip = n.clipping_path_index();
            !n.appearance.effects.iter().any(|e| e.visible)
                && n.clipping_path().is_none_or(|c| !vectorcraft_render::effects::clip_paints(c))
                && children.iter().enumerate().all(|(i, c)| clip == Some(i) || !c.visible || draws_only_images(doc, brushes, c))
        }
        _ => false,
    }
}

/// [`export_art_bounds`] with the files of linked art back, looked for from `base`, as the page of the
/// exported file is measured.
pub fn output_art_bounds(doc: &Document, format: &str, base: LinkBase<'_>) -> Option<Rect> {
    crate::cmd::place::document::measured_full(doc, base, |full| export_art_bounds(full, format))
}

/// [`export_art_bounds`] of `doc` as [`encode_all_with_base`] encodes it: the files of its links are
/// looked for from `base`.
pub(super) fn full_art_bounds(doc: &Document, format: &str, base: LinkBase<'_>) -> Option<Rect> {
    let (full, _) = crate::cmd::place::document::full_documents(doc, base);
    let _reads = full.use_prepared_placed_reads();
    export_art_bounds(&full, format)
}

/// The bounds of the art of `doc` as it is held for a `format` file. HP-GL draws a brushed stroke along
/// its path alone, in live objects and symbols too, so its page has no brush art. DXF and DWG, which use
/// the region to set the drawing's origin, hold the brush art of the strokes in live objects and on the
/// path of type, which they write, and measure other brushed strokes by their width
/// ([`vectorcraft_render::effect_bounds`]). The other formats hold all brush art, that of placed files
/// not read yet too.
fn page_bounds(doc: &Document, format: &str) -> Option<Rect> {
    match format {
        "hpgl" => vectorcraft_render::encode::plain_art_bounds_as_held(doc),
        "dxf" | "dwg" => vectorcraft_render::encode::art_bounds_as_held(doc),
        _ => vectorcraft_render::encode::read_output_bounds_as_held(doc),
    }
}

/// Whether the encoder of a format takes the original document, for its editing data, and prepares
/// the placed files of what it draws itself.
fn prepares_its_files(format: &str) -> bool {
    matches!(format, "vectorcraft" | "template" | "ai" | "pdf" | "eps" | "svg" | "svgz")
}

/// The bounds ([`page_bounds`]) of the visible art of `doc` with the objects that `left_out` picks hidden
/// ([`hidden_nodes`]) and the ones in the art of the symbols that instances show taken out
/// ([`without_nodes`]: symbol art is measured with its hidden objects). An instance of a symbol
/// whose art is all picked or hidden inside its root is hidden too, and so is a repeat of only such
/// objects ([`all_left_out`]). The drawn instances of a dynamic symbol that
/// make the same appearance changes to its art are measured on a copy of the symbol of their own,
/// in which each object is judged with those changes ([`as_drawn`]); the objects taken out of
/// a dynamic symbol's art leave empty groups in their places, by which instances find the objects
/// they change. Each copy keeps its symbol's 9-slice guides and natural size. An instance whose art
/// goes through 9-slice guides at any depth is measured as its art placed through them
/// ([`placed_instances`]), with the objects `left_out` picks hidden after placing: the guides cut
/// the box of the whole art. Where an instance stays one, the art of a symbol with 9-slice guides,
/// and of the symbols whose instances are in that art at any depth ([`sliced_art`]), is measured
/// whole. A Repeater that places its sources by their boxes is measured as the copies it draws, each
/// placed by its symbol's whole art ([`with_placed_copies`]). Where it stays a Repeater, the
/// instances in its sources ([`boxed_art`]) show a copy of their symbol with its whole art. With
/// `objects`, `left_out` can pick more than layers. Clip groups, clipping layers
/// ([`hidden_clipping_layers`]), blends, envelopes, intertwined objects and placed files
/// ([`placed_file_left_out`]) of only such objects are then hidden too. An
/// instance whose own effect uses its art, or whose art a compound shape or an effect around it is
/// made from, is then measured on a copy of its symbol ([`with_used_symbols`]) with only picked
/// layers taken out, and stays an instance when its symbol has 9-slice guides. The open subpaths
/// that Document Setup leaves unfilled in a path with closed ones too, which a plot draws, are then
/// measured as well ([`with_open_parts`]).
fn bounds_without(doc: &Document, format: &str, objects: bool, left_out: &dyn Fn(&Node) -> bool) -> Option<Rect> {
    let transformed = matches!(format, "pdf" | "hpgl").then(|| transformed_symbols_for_bounds(doc, left_out)).flatten();
    let doc = transformed.as_ref().unwrap_or(doc);
    let brushes = vectorcraft_brush::BrushLookup::default();
    let (with_used, used) = objects.then(|| with_used_symbols(doc, &brushes)).flatten().unzip();
    let (doc, used) = (with_used.as_ref().unwrap_or(doc), used.unwrap_or_default());
    let with_copies = with_placed_copies(doc, &brushes, left_out, &used);
    let doc = with_copies.as_ref().unwrap_or(doc);
    let files = FileArt::default();
    let left_out = &|n: &Node| left_out(n) || (objects && placed_file_left_out(doc, &brushes, n, left_out, &files));
    let separator = free_separator(doc);
    let is_used = |name: &str| used.contains(name) || name.rsplit_once(separator.as_str()).is_some_and(|(base, _)| used.contains(base));
    // The symbols instances show (the first of each name).
    let mut names = HashSet::new();
    let shown: Vec<usize> = doc.symbols.iter().enumerate().filter(|(_, s)| names.insert(s.name.as_str())).map(|(i, _)| i).collect();
    // The sets of appearance changes the drawn instances of each dynamic symbol make to its art;
    // `None` for a symbol with more than `MAX_ART_COPIES`, which is measured whole.
    let mut sets: HashMap<&str, Option<Vec<Vec<&SymbolOverride>>>> =
        shown.iter().filter_map(|i| doc.symbols.get(*i)).filter(|s| s.dynamic).map(|s| (s.name.as_str(), Some(Vec::new()))).collect();
    if !sets.is_empty() {
        let mut walked = HashSet::new();
        for l in &doc.layers {
            drawn_changes(doc, l, left_out, true, &mut walked, &mut sets);
        }
    }
    // Each set of changes gets a copy of its symbol, appended after the symbols, which the instances
    // that make those changes show instead.
    let variant = |symbol: &str, n: &Node| -> Option<String> {
        let k = sets.get(symbol)?.as_ref()?.iter().position(|c| *c == own_changes(n))?;
        Some(format!("{symbol}{separator}{k}"))
    };
    let mut copies: Vec<(usize, &[&SymbolOverride])> = Vec::new();
    let remapped_doc = sets.values().flatten().any(|v| !v.is_empty()).then(|| {
        let mut d = doc.clone();
        for l in &mut d.layers {
            if let Some(n) = remapped(l, &variant) {
                *l = n;
            }
        }
        for s in &mut d.symbols {
            if let Some(n) = remapped(&s.art, &variant) {
                s.art = n;
            }
        }
        for i in &shown {
            let Some(s) = d.symbols.get(*i).cloned() else { continue };
            for (k, c) in sets.get(s.name.as_str()).into_iter().flatten().flatten().enumerate() {
                copies.push((d.symbols.len(), c.as_slice()));
                let name = format!("{}{separator}{k}", s.name);
                copy_placement(&mut d, &s.name, &name);
                d.symbols.push(vectorcraft_doc::Symbol { name, ..s.clone() });
            }
        }
        d
    });
    let src = remapped_doc.as_ref().unwrap_or(doc);
    let whole = sliced_art(src);
    // The symbols to measure with the changes their instances make (`None` for a static symbol),
    // without the dynamic symbols measured whole.
    let entries: Vec<(usize, Option<&[&SymbolOverride]>)> = shown
        .iter()
        .filter_map(|i| src.symbols.get(*i).map(|s| (*i, s)))
        .filter(|(_, s)| !s.dynamic || sets.get(s.name.as_str()).is_some_and(Option::is_some))
        .map(|(i, s)| (i, s.dynamic.then_some(&[][..])))
        .chain(copies.iter().map(|(i, c)| (*i, Some(*c))))
        .collect();
    // The symbols whose art `left_out` leaves nothing of, those that only hold instances of such
    // symbols included. An instance draws the art whatever the visibility of its root.
    let mut empty: HashSet<&str> = HashSet::new();
    while let Some(s) = entries.iter().find_map(|(i, c)| {
        src.symbols.get(*i).filter(|s| {
            !is_used(&s.name)
                && !empty.contains(s.name.as_str())
                && all_left_out(src, &brushes, &root_shown(&s.art), left_out, &empty, *c, &mut Vec::new())
        })
    }) {
        empty.insert(&s.name);
    }
    // An instance of one of them is picked too, and so is a repeat, and with `objects` another live object
    // or a clip group, of only what `left_out` leaves nothing of.
    let nothing_left = |n: &Node| all_left_out(src, &brushes, n, left_out, &empty, None, &mut Vec::new());
    // `changed` are the clip groups with members that an instance's changes can paint.
    let picks = |n: &Node, changed: &HashSet<NodeId>| {
        left_out(n)
            || match &n.kind {
                NodeKind::SymbolInstance { symbol, .. } => empty.contains(symbol.as_str()) && !has_effects(src, &brushes, n),
                NodeKind::Repeat(_) => nothing_left(n),
                NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Intertwine { .. } => objects && nothing_left(n),
                NodeKind::Group { clip: true, .. } => objects && !changed.contains(&n.id) && nothing_left(n),
                _ => false,
            }
    };
    let unchanged = HashSet::new();
    let left_out = &|n: &Node| picks(n, &unchanged);
    // The instances whose art goes through 9-slice guides, at any depth, are measured as their art
    // placed by those guides without the objects `left_out` picks, and without a clip group that
    // holds only such objects.
    let layers = hidden_nodes(src, &brushes, &src.layers, left_out, MemberUse::Nothing);
    let hidden = if objects { hidden_clipping_layers(src, &brushes, layers.as_deref().unwrap_or(&src.layers), &nothing_left) } else { None };
    let layers = hidden.or(layers);
    let mut placing = holding(src, &whole);
    placing.retain(|name| !is_used(name));
    let layers = if placing.is_empty() {
        layers
    } else {
        let picked = &|n: &Node| {
            left_out(n)
                || matches!(n.kind, NodeKind::Group { clip: true, .. }) && all_left_out(src, &brushes, n, left_out, &empty, None, &mut Vec::new())
        };
        let mut budget = 0;
        let from = layers.as_deref().unwrap_or(&src.layers);
        Some(from.iter().map(|l| placed_instances(src, &brushes, l, &placing, picked, &mut budget, 0).unwrap_or_else(|| l.clone())).collect())
    };
    // An effect around an instance of an `empty` symbol can keep the instance shown.
    let picked_layer = |n: &Node| matches!(n.kind, NodeKind::Layer { .. }) && left_out(n);
    let symbols: Vec<(usize, Arc<Node>)> = entries
        .iter()
        .filter_map(|(i, c)| {
            let s = src.symbols.get(*i).filter(|s| !whole.contains(s.name.as_str()))?;
            let layers_only = is_used(&s.name) || empty.contains(s.name.as_str());
            let changed = changed_clip_groups(&s.art, *c);
            let picked_object = |n: &Node| picks(n, &changed);
            let picked: &dyn Fn(&Node) -> bool = if layers_only { &picked_layer } else { &picked_object };
            let art = without_nodes(src, &brushes, &s.art, picked, MemberUse::Nothing, *c, &mut Vec::new());
            // An instance's changes can paint what a clipping layer holds.
            let clipping = (objects && !layers_only && c.is_none_or(<[_]>::is_empty))
                .then(|| hidden_clipping_layers(src, &brushes, std::slice::from_ref(art.as_ref().unwrap_or(&s.art)), &nothing_left))
                .flatten()
                .and_then(|mut art| art.pop());
            clipping.or(art).map(|art| (*i, art))
        })
        .collect();
    let copy = |symbol: &str| format!("{symbol}{separator}placed");
    let boxed = if symbols.is_empty() { HashSet::new() } else { boxed_art(src) };
    // A whole copy of each `boxed` symbol, after the symbol's name, when any of them loses objects.
    let changes = symbols.iter().any(|(i, _)| src.symbols.get(*i).is_some_and(|s| boxed.contains(s.name.as_str())));
    let mut names = HashSet::new();
    let placed: Vec<(String, vectorcraft_doc::Symbol)> = src
        .symbols
        .iter()
        .filter(|s| changes && boxed.contains(s.name.as_str()) && names.insert(s.name.as_str()))
        .map(|s| {
            let art = remapped(&s.art, &|symbol, _| Some(copy(symbol))).unwrap_or_else(|| s.art.clone());
            (s.name.clone(), vectorcraft_doc::Symbol { name: copy(&s.name), art, ..s.clone() })
        })
        .collect();
    // The changes that instances make to the art of each of these copies.
    let changes_of: HashMap<&str, Option<&[&SymbolOverride]>> = if placed.is_empty() {
        HashMap::new()
    } else {
        entries.iter().rev().filter_map(|(i, c)| src.symbols.get(*i).map(|s| (s.name.as_str(), *c))).collect()
    };
    let changed: Vec<Option<&[&SymbolOverride]>> = placed.iter().map(|(from, _)| changes_of.get(from.as_str()).copied().flatten()).collect();
    let mut entries = entries;
    let mut d = remapped_doc.map_or(Cow::Borrowed(doc), Cow::Owned);
    if let Some(layers) = layers {
        d.to_mut().layers = layers;
    }
    if !symbols.is_empty() {
        // Type that shows a symbol inline is laid out by the symbol's whole art.
        d.to_mut().keep_inline_sizes_of(doc);
    }
    for (i, art) in symbols {
        if let Some(s) = d.to_mut().symbols.get_mut(i) {
            s.art = art;
        }
    }
    if !placed.is_empty() {
        let d = d.to_mut();
        for n in d.layers.iter_mut().chain(d.symbols.iter_mut().map(|s| &mut s.art)) {
            if let Some(new) = with_boxed_sources(n, &copy) {
                *n = new;
            }
        }
        for ((from, s), changes) in placed.into_iter().zip(changed) {
            copy_placement(d, &from, &s.name);
            entries.push((d.symbols.len(), changes));
            d.symbols.push(s);
        }
    }
    let with_open = objects.then(|| with_open_parts(&d, &brushes, &entries)).flatten();
    page_bounds(with_open.as_ref().unwrap_or(&d), format)
}

/// Materialize a plain symbol's own Transform before measuring its printable layers. The
/// writer transforms the full symbol, using its unfiltered box, then leaves the layers out.
fn transformed_symbols_for_bounds(doc: &Document, left_out: &dyn Fn(&Node) -> bool) -> Option<Document> {
    use vectorcraft_render::effects;

    fn plain(n: &Node) -> bool {
        if n.projection().is_some() || n.extras().mask.is_some() || n.appearance.effects.iter().any(|e| e.visible) {
            return false;
        }
        match &n.kind {
            NodeKind::Group { children, clip: false } | NodeKind::Layer { children, clip: false, .. } => {
                n.appearance.items.is_empty() && children.iter().all(|c| plain(c))
            }
            NodeKind::Path { guide: false, .. } => {
                !vectorcraft_brush::has_brush(n) && n.appearance.items.iter().all(|i| !i.effects().iter().any(|e| e.visible))
            }
            _ => false,
        }
    }

    fn measured(doc: &Document, n: &Node, left_out: &dyn Fn(&Node) -> bool, symbols: &mut HashMap<String, Option<Arc<Node>>>) -> Option<Arc<Node>> {
        if !n.visible || n.opacity <= 0.0 || n.projection().is_some() || left_out(n) {
            return None;
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
            let mut active = n.appearance.effects.iter().filter(|e| e.visible);
            if !active.next().is_some_and(|e| e.id == "distort.transform")
                || active.next().is_some()
                || !n.appearance.items.is_empty()
                || effects::has_transform_copies(n)
                || doc.symbol_nine_slice(symbol).is_some()
            {
                return None;
            }
            let definition = symbols
                .entry(symbol.clone())
                .or_insert_with(|| {
                    let art = &doc.symbol(symbol)?.art;
                    let picked = |n: &Node| matches!(n.kind, NodeKind::Layer { .. }) && left_out(n);
                    let has_picked_layer = art
                        .try_walk(&mut |n| {
                            if picked(n) { std::ops::ControlFlow::Break(()) } else { std::ops::ControlFlow::Continue(()) }
                        })
                        .is_break();
                    (has_picked_layer && plain(art)).then(|| art.clone())
                })
                .as_ref()?;
            let art = vectorcraft_doc::symbol_overrides::instance_art(definition, n);
            if !n.extras().symbol_overrides.is_empty() && !plain(&art) {
                return None;
            }
            return effects::try_whole_effects(|| effects::reshape(Some(doc), n, Some(&art))).ok().flatten().map(Arc::new);
        }
        // Leave the sources of other live objects and clipping paths in their authored form.
        let container = matches!(n.kind, NodeKind::Layer { clip: false, .. } | NodeKind::Group { clip: false, .. });
        if !container || n.appearance.effects.iter().any(|e| e.visible) || !n.appearance.items.is_empty() {
            return None;
        }
        with_children(n, &mut |c| measured(doc, c, left_out, symbols))
    }

    let mut symbols = HashMap::new();
    let layers: Vec<_> = doc.layers.iter().map(|n| measured(doc, n, left_out, &mut symbols)).collect();
    if layers.iter().all(Option::is_none) {
        return None;
    }
    let mut out = doc.clone();
    for (layer, changed) in out.layers.iter_mut().zip(layers) {
        if let Some(changed) = changed {
            *layer = changed;
        }
    }
    Some(out)
}

/// `doc`, a document as it is drawn, with the open subpaths of its paths with closed ones too filled
/// where Document Setup › Don't Fill Open Paths took a fill that showed a color from them
/// and no stroke draws them ([`vectorcraft_cad::hpgl::write::plots_open_parts`]), in the layers and
/// in symbol art; `None` when there are none. Each path in the art of the symbols of `entries` (their
/// places and the changes the instances make to their art) is judged with those changes
/// ([`as_drawn`]).
fn with_open_parts(doc: &Document, brushes: &vectorcraft_brush::BrushLookup, entries: &[(usize, Option<&[&SymbolOverride]>)]) -> Option<Document> {
    fn painted(
        doc: &Document,
        brushes: &vectorcraft_brush::BrushLookup,
        n: &Arc<Node>,
        changed: Option<&[&SymbolOverride]>,
        at: &mut Vec<u32>,
    ) -> Option<Arc<Node>> {
        if matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
            return vectorcraft_cad::hpgl::write::plots_open_parts(doc, brushes, &as_drawn(n, changed, at)).then(|| {
                let mut m = (**n).clone();
                m.appearance.paint_open_parts(Paint::solid(Color::BLACK));
                Arc::new(m)
            });
        }
        let mut i = 0;
        with_children(n, &mut |c| {
            at.push(i);
            i += 1;
            let new = painted(doc, brushes, c, changed, at);
            at.pop();
            new
        })
    }
    if !doc.hides_open_fills() {
        return None;
    }
    let changes: HashMap<usize, &[&SymbolOverride]> = entries.iter().filter_map(|(i, c)| Some((*i, (*c)?))).collect();
    let layers: Vec<_> = doc.layers.iter().map(|l| painted(doc, brushes, l, None, &mut Vec::new())).collect();
    let arts: Vec<_> =
        doc.symbols.iter().enumerate().map(|(i, s)| painted(doc, brushes, &s.art, changes.get(&i).copied(), &mut Vec::new())).collect();
    if layers.iter().chain(&arts).all(Option::is_none) {
        return None;
    }
    let mut d = doc.clone();
    for (l, new) in d.layers.iter_mut().zip(layers) {
        if let Some(n) = new {
            *l = n;
        }
    }
    for (s, new) in d.symbols.iter_mut().zip(arts) {
        if let Some(n) = new {
            // test-lint: allow lost-symbol-size the paint of an open part does not change the box of the art
            s.art = n;
        }
    }
    Some(d)
}

/// The shortest run of NUL characters that no symbol name of `doc` holds: a symbol's name followed
/// by it and a suffix is a name that no symbol of `doc` has.
fn free_separator(doc: &Document) -> String {
    let longest = |name: &str| name.split(|c| c != '\0').map(str::len).max().unwrap_or(0);
    "\0".repeat(doc.symbols.iter().map(|s| longest(&s.name)).max().unwrap_or(0) + 1)
}

/// Give symbol `to` of `d` the 9-slice guides and the natural size that symbol `from` has.
fn copy_placement(d: &mut Document, from: &str, to: &str) {
    if let Some(guides) = d.symbol_nine_slice(from) {
        d.set_symbol_nine_slice(to, Some(guides));
    }
    if let Some(size) = d.unknown.get(SYMBOL_SIZES).and_then(|m| m.get(from)).cloned()
        && let Some(sizes) = d.unknown.get_mut(SYMBOL_SIZES).and_then(Value::as_object_mut)
    {
        sizes.insert(to.to_string(), size);
    }
}

/// The names of the symbols of `doc` with 9-slice guides, and of the symbols whose instances are in
/// the art of those at any depth.
fn sliced_art(doc: &Document) -> HashSet<&str> {
    nested_symbol_art(doc, doc.symbols.iter().map(|s| s.name.as_str()).filter(|name| doc.symbol_nine_slice(name).is_some()).collect())
}

/// The most objects [`with_placed_copies`] makes for one document.
const MAX_PLACED_COPIES: usize = 100_000;

/// `doc` with each Repeater that places its sources by their boxes
/// ([`vectorcraft_doc::RepeatSpec::places_sources_by_box`]) made a group of the copies it draws
/// ([`PlacedCopies::placed`]), when a source shows a symbol whose art, or the art of a symbol in it, holds
/// an object that `left_out` picks or that the changes of an instance can make it pick. The copies
/// are laid out by the whole art, as the file draws them, so taking objects out of the art afterwards
/// does not move them. Repeaters in the art of a dynamic symbol, of a symbol in `used`
/// ([`with_used_symbols`]), of one placed through 9-slice guides ([`sliced_art`]) and of one that such
/// a Repeater places ([`boxed_art`]) stay Repeaters: instances find the objects they change by their
/// places, and the others are placed by the box of their art. So do the Repeaters of symbols whose
/// art goes through 9-slice guides at any depth, since each copy would hold that art placed anew.
/// `None` when there is no such Repeater.
fn with_placed_copies(
    doc: &Document,
    brushes: &vectorcraft_brush::BrushLookup,
    left_out: &dyn Fn(&Node) -> bool,
    used: &HashSet<String>,
) -> Option<Document> {
    let boxed = boxed_art(doc);
    if boxed.is_empty() {
        return None;
    }
    let mut names = HashSet::new();
    let mut losing = HashSet::new();
    for s in doc.symbols.iter().filter(|s| names.insert(s.name.as_str())) {
        let mut picked = false;
        s.art.walk(&mut |n| picked = picked || left_out(n));
        if picked {
            losing.insert(s.name.as_str());
        }
    }
    // An instance's changes can make `left_out` pick objects that it does not pick in the art itself.
    for n in doc.layers.iter().chain(doc.symbols.iter().map(|s| &s.art)) {
        n.walk(&mut |n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
                && !own_changes(n).is_empty()
            {
                losing.insert(symbol.as_str());
            }
        });
    }
    let sliced = sliced_art(doc);
    let guided = holding(doc, &sliced);
    let mut losing = holding(doc, &losing);
    if losing.is_disjoint(&boxed) {
        return None;
    }
    losing.retain(|name| !guided.contains(name));
    // The symbols shown on the layers that are drawn, whose art takes from the most objects made.
    let mut shown = Vec::new();
    for l in doc.layers.iter().filter(|l| l.visible && !left_out(l)) {
        l.walk(&mut |n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                shown.push(symbol.as_str());
            }
        });
    }
    let shown = nested_symbol_art(doc, shown);
    let mut copies = PlacedCopies { doc, brushes, left_out, losing, guided, left: MAX_PLACED_COPIES };
    let layers: Vec<_> = doc.layers.iter().map(|l| copies.placed(l)).collect();
    let arts: Vec<_> = doc
        .symbols
        .iter()
        .map(|s| {
            let name = s.name.as_str();
            if s.dynamic || !shown.contains(name) || used.contains(name) || sliced.contains(name) || boxed.contains(name) {
                return None;
            }
            // An instance draws the art whatever the visibility of its root.
            copies.placed(&root_shown(&s.art))
        })
        .collect();
    if layers.iter().chain(&arts).all(Option::is_none) {
        return None;
    }
    let mut d = doc.clone();
    d.keep_inline_sizes_of(doc);
    for (n, new) in d.layers.iter_mut().chain(d.symbols.iter_mut().map(|s| &mut s.art)).zip(layers.into_iter().chain(arts)) {
        if let Some(new) = new {
            *n = new;
        }
    }
    Some(d)
}

/// What [`with_placed_copies`] makes the copies of Repeaters with.
struct PlacedCopies<'a> {
    doc: &'a Document,
    brushes: &'a vectorcraft_brush::BrushLookup,
    left_out: &'a dyn Fn(&Node) -> bool,
    /// The symbols whose art can lose objects.
    losing: HashSet<&'a str>,
    /// The symbols whose art goes through 9-slice guides at any depth.
    guided: HashSet<&'a str>,
    /// How many more objects the copies can take.
    left: usize,
}

impl PlacedCopies<'_> {
    /// `n` with each drawn Repeater in it, and in its layers and groups at any depth, that places
    /// instances of the `losing` symbols by their boxes made a group of the copies it draws; `None`
    /// when it holds none. A clipped Repeater, which is measured by its boundary, one that its
    /// boundary's effects distort, one with an effect or paint of its own or in a layer or group with
    /// either ([`has_effects`]), one in a Shaper group, a clipping path or another live object, one
    /// that shows a `guided` symbol, and one whose copies would take more objects than are `left`
    /// stay Repeaters.
    fn placed(&mut self, n: &Arc<Node>) -> Option<Arc<Node>> {
        if !n.visible || (self.left_out)(n) || n.extras().shaper.is_some() || has_effects(self.doc, self.brushes, n) {
            return None;
        }
        match &n.kind {
            NodeKind::Repeat(spec) => {
                let clipped = matches!(&spec.kind, vectorcraft_doc::RepeatKind::Repeater(grid) if grid.clipped);
                if clipped || spec.distorted() || !spec.places_sources_by_box() {
                    return None;
                }
                let (mut loses, mut guided) = (false, false);
                for source in spec.repeated() {
                    source.walk(&mut |n| {
                        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                            loses |= self.losing.contains(symbol.as_str());
                            guided |= self.guided.contains(symbol.as_str());
                        }
                    });
                }
                if !loses || guided {
                    return None;
                }
                // Each copy is a group of every source, or of one of them.
                let sources = spec.repeated().iter().map(|source| source.count_with_masks());
                let most = if spec.draws_sources_apart() { sources.max().unwrap_or(0) } else { sources.fold(0, usize::saturating_add) };
                self.left = self.left.checked_sub(spec.instances(Some(self.doc)).saturating_mul(most.saturating_add(1)))?;
                let mut group = (**n).clone();
                group.kind = NodeKind::Group { children: spec.expand(Some(self.doc)).into_iter().map(Arc::new).collect(), clip: false };
                Some(Arc::new(group))
            }
            NodeKind::Layer { .. } | NodeKind::Group { .. } => {
                let clipping = n.clipping_path().map(|c| c.id);
                with_children(n, &mut |c| if clipping == Some(c.id) { None } else { self.placed(c) })
            }
            _ => None,
        }
    }
}

/// The names of the symbols of `doc` whose instances are in the sources of a Repeater that places
/// its copies by the box of its sources ([`vectorcraft_doc::RepeatSpec::places_sources_by_box`]), and
/// of the symbols whose instances are in the art of those at any depth. Taking objects out of that
/// art would move the copies.
fn boxed_art(doc: &Document) -> HashSet<&str> {
    let mut names = Vec::new();
    for n in doc.layers.iter().chain(doc.symbols.iter().map(|s| &s.art)) {
        n.walk(&mut |n| {
            let NodeKind::Repeat(spec) = &n.kind else { return };
            if !spec.places_sources_by_box() {
                return;
            }
            for source in spec.repeated() {
                source.walk(&mut |n| {
                    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                        names.push(symbol.as_str());
                    }
                });
            }
        });
    }
    nested_symbol_art(doc, names)
}

/// `n` with the instances in the sources of its Repeaters that place their copies by those sources'
/// box ([`boxed_art`]) made instances of the symbol `copy` names; `None` when it has none.
fn with_boxed_sources(n: &Arc<Node>, copy: &dyn Fn(&str) -> String) -> Option<Arc<Node>> {
    let boxed = matches!(&n.kind, NodeKind::Repeat(spec) if spec.places_sources_by_box());
    with_children(n, &mut |c| if boxed { remapped(c, &|symbol, _| Some(copy(symbol))) } else { with_boxed_sources(c, copy) })
}

/// What the layers and groups around an object draw with besides what the object draws itself, each
/// taking in the ones before it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum MemberUse {
    /// Nothing.
    Nothing,
    /// The closed subpaths of its [`Self::Shapes`], which a fill paints that Document Setup › Don't
    /// Fill Open Paths keeps to them.
    ClosedShapes,
    /// The shapes of its paths, type and live objects, which a fill or stroke paints. An image or a
    /// symbol instance adds none.
    Shapes,
    /// Its box too, which a geometry effect and Crop Marks place their result by. The box of a symbol
    /// instance is there its placed 20 × 20 square ([`Node::geometric_bounds`]), whatever its art.
    Boxes,
    /// The art of symbol instances too, which a compound shape and a Pathfinder, 3D, Vector
    /// Halftone or Vector Bevel effect are made from.
    SymbolArt,
}

impl MemberUse {
    /// What is drawn with the members of `n`, a layer or group that `self` is drawn with, or what
    /// an instance's own appearance uses when `self` is `Nothing`. Raster effects and color
    /// adjustments take nothing. A compound shape without paint of its own draws only for the
    /// paint or effect of what is around it.
    fn inside(self, doc: &Document, brushes: &vectorcraft_brush::BrushLookup, n: &Node) -> Self {
        use vectorcraft_cad::hpgl::write::{paints, paints_only_closed};
        use vectorcraft_render::effects;
        let combined = n.appearance.effects.iter().any(|e| e.visible && effects::is_pathfinder(&e.id));
        let own = if combined
            || effects::has_revolve(n)
            || effects::has_solid(n)
            || effects::addons::halftone::has_halftone(n)
            || effects::has_vector_bevel(n)
        {
            Self::SymbolArt
        } else if effects::has_geometry(&n.appearance.effects) || effects::has_crop_marks(n) {
            Self::Boxes
        } else if has_painting_rows(n) {
            Self::Shapes
        } else if !paints(doc, brushes, n) {
            Self::Nothing
        } else if paints_only_closed(doc, brushes, n) {
            Self::ClosedShapes
        } else {
            Self::Shapes
        };
        let used = self.max(own);
        if n.is_compound_shape() && used != Self::Nothing { Self::SymbolArt } else { used }
    }

    /// Whether a member `n` that draws nothing itself adds nothing to what `self` draws, whatever
    /// its subpaths.
    fn leaves_out(self, n: &Node) -> bool {
        match self {
            Self::Nothing => true,
            Self::ClosedShapes | Self::Shapes => matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Image(_) | NodeKind::SymbolInstance { .. }),
            Self::Boxes | Self::SymbolArt => matches!(n.kind, NodeKind::Layer { .. }),
        }
    }
}

/// `doc` with each instance whose art its own effects use ([`MemberUse::Boxes`],
/// [`MemberUse::SymbolArt`] or [`has_painting_rows`]), or whose art the layers and groups around it
/// draw with ([`MemberUse::SymbolArt`]), or that has a Repeater color, made an instance of a copy
/// of its symbol, in whose art the instances at any depth show such copies too, and the names of
/// the copies. Compound shapes in dynamic symbol art use the art of their instances, since an
/// override can give them paint.
/// `None` when there is no such instance.
fn with_used_symbols(doc: &Document, brushes: &vectorcraft_brush::BrushLookup) -> Option<(Document, HashSet<String>)> {
    let separator = free_separator(doc);
    let copy = |symbol: &str| format!("{symbol}{separator}used");
    let mut used = HashSet::new();
    let layers: Vec<_> = doc.layers.iter().map(|l| used_instances(doc, brushes, l, MemberUse::Nothing, &copy, &mut used)).collect();
    let arts: Vec<_> = doc
        .symbols
        .iter()
        .map(|s| {
            // An override can paint any compound shape in dynamic symbol art.
            let around = if s.dynamic { MemberUse::Shapes } else { MemberUse::Nothing };
            // An instance draws the art whatever the visibility of its root.
            used_instances(doc, brushes, &root_shown(&s.art), around, &copy, &mut used)
        })
        .collect();
    if used.is_empty() {
        return None;
    }
    let mut d = doc.clone();
    for (l, new) in d.layers.iter_mut().zip(layers) {
        if let Some(n) = new {
            *l = n;
        }
    }
    for (s, new) in d.symbols.iter_mut().zip(arts) {
        if let Some(n) = new {
            // test-lint: allow lost-symbol-size a copy that an instance shows has the art of its symbol
            s.art = n;
        }
    }
    let names = nested_symbol_art(doc, used.iter().map(String::as_str).collect());
    let mut copies = HashSet::new();
    for s in doc.symbols.iter().filter(|s| names.contains(s.name.as_str())) {
        let name = copy(&s.name);
        // The first symbol of a name is the one instances show.
        if copies.insert(name.clone()) {
            copy_placement(&mut d, &s.name, &name);
            let art = remapped(&s.art, &|symbol, _| Some(copy(symbol))).unwrap_or_else(|| s.art.clone());
            d.symbols.push(vectorcraft_doc::Symbol { name, art, ..s.clone() });
        }
    }
    Some((d, copies))
}

/// `n`, which `around` is drawn with, with the visible instances in it whose own effects use their
/// art ([`MemberUse::Boxes`], [`MemberUse::SymbolArt`] or [`has_painting_rows`]), or whose
/// surroundings draw with their art ([`MemberUse::SymbolArt`]), or that have or receive a Repeater
/// color, made instances of the symbol `copy` names, and the names of their own symbols added to
/// `used`; `None` when there is none.
fn used_instances(
    doc: &Document,
    brushes: &vectorcraft_brush::BrushLookup,
    n: &Arc<Node>,
    around: MemberUse,
    copy: &dyn Fn(&str) -> String,
    used: &mut HashSet<String>,
) -> Option<Arc<Node>> {
    use vectorcraft_doc::RepeatKind;
    use vectorcraft_doc::repeater::{BackdropMode, RepeaterGeometry};
    if !n.visible {
        return None;
    }
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
        if around != MemberUse::SymbolArt
            && MemberUse::Nothing.inside(doc, brushes, n) < MemberUse::Boxes
            && !has_painting_rows(n)
            && n.extras().repeater_color.is_none()
        {
            return None;
        }
        used.insert(symbol.clone());
        return remapped(n, &|symbol, _| Some(copy(symbol)));
    }
    // A Repeater that samples colors paints its copies with them, a clear gradient included.
    if let NodeKind::Repeat(spec) = &n.kind
        && matches!(&spec.kind, RepeatKind::Repeater(g) if g.backdrop.colorizer == BackdropMode::BackdropContent
            || (g.geometry == RepeaterGeometry::Recursion && g.recursion_options.sample_colors))
    {
        return with_children(n, &mut |c| {
            let around = if spec.boundary().is_some_and(|b| Arc::ptr_eq(b, c)) { around } else { MemberUse::SymbolArt };
            used_instances(doc, brushes, c, around, copy, used)
        });
    }
    let container = matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. });
    let around = if container { around.inside(doc, brushes, n) } else { around };
    with_children(n, &mut |c| used_instances(doc, brushes, c, around, copy, used))
}

/// The named symbols and those whose instances are in their art at any depth.
fn nested_symbol_art<'a>(doc: &'a Document, mut todo: Vec<&'a str>) -> HashSet<&'a str> {
    let mut arts: HashMap<&str, &Arc<Node>> = HashMap::new();
    for s in &doc.symbols {
        arts.entry(s.name.as_str()).or_insert(&s.art);
    }
    let mut found = HashSet::new();
    while let Some(name) = todo.pop() {
        if !found.insert(name) {
            continue;
        }
        if let Some(&art) = arts.get(name) {
            art.walk(&mut |n| {
                if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                    todo.push(symbol.as_str());
                }
            });
        }
    }
    found
}

/// The names of the symbols of `doc` in `sliced`, and of the symbols whose art holds an instance of
/// one of those at any depth.
fn holding<'a>(doc: &'a Document, sliced: &HashSet<&'a str>) -> HashSet<&'a str> {
    let mut held_by: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut seen = HashSet::new();
    for s in doc.symbols.iter().filter(|s| seen.insert(s.name.as_str())) {
        s.art.walk(&mut |n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                held_by.entry(symbol.as_str()).or_default().push(s.name.as_str());
            }
        });
    }
    let mut found = HashSet::new();
    let mut todo: Vec<&str> = sliced.iter().copied().collect();
    while let Some(name) = todo.pop() {
        if found.insert(name) {
            todo.extend(held_by.get(name).into_iter().flatten().copied());
        }
    }
    found
}

/// The most instances deep [`placed_instances`] places symbol art.
const MAX_PLACED_DEPTH: usize = 32;

/// `n` with each instance of the `placing` symbols in it, and in its layers and groups at any depth,
/// made a group with the instance's appearance that holds the instance's art (with its changes and
/// stain) as `doc` places it, through the symbol's 9-slice guides when it has them, without the
/// objects `picked` picks ([`without_nodes`]; hidden when it picks the whole art); `None` when `n`
/// holds no such instance, or is hidden. An instance on a perspective grid, one
/// [`MAX_PLACED_DEPTH`] instances deep, one in another kind of object (a blend, for example), one in
/// a clipping path, where instances add nothing to the region ([`Node::clip_shapes`]), and one whose
/// art would take the objects placed in all (`budget`) past [`vectorcraft_doc::MAX_SYMBOL_NODES`]
/// stay instances.
/// Their symbols' art is measured whole, as taking objects out of it would change the box the
/// guides cut, and the page can come out larger than the plot.
fn placed_instances(
    doc: &Document,
    brushes: &vectorcraft_brush::BrushLookup,
    n: &Arc<Node>,
    placing: &HashSet<&str>,
    picked: &dyn Fn(&Node) -> bool,
    budget: &mut u64,
    depth: usize,
) -> Option<Arc<Node>> {
    // Hidden art is not plotted, and placing it would take from the budget of the art that is.
    if !n.visible {
        return None;
    }
    match &n.kind {
        NodeKind::SymbolInstance { symbol, xf } => {
            if !placing.contains(symbol.as_str()) || depth >= MAX_PLACED_DEPTH || n.projection().is_some() {
                return None;
            }
            let sym = doc.symbols.iter().find(|s| s.name == *symbol)?;
            let art = vectorcraft_doc::symbol_overrides::instance_art(&sym.art, n);
            let most = doc.symbol_slice_map(symbol, *xf).map_or(art.count_with_masks() as u64, |m| m.most_placed(&art, doc));
            if budget.saturating_add(most) > vectorcraft_doc::MAX_SYMBOL_NODES {
                return None;
            }
            let art = Arc::new(doc.place_symbol_art(symbol, &art, *xf)?);
            *budget = budget.saturating_add(art.count_with_masks() as u64);
            let art = placed_instances(doc, brushes, &art, placing, picked, budget, depth + 1).unwrap_or(art);
            let art = if picked(&art) {
                let mut hidden = (*art).clone();
                hidden.visible = false;
                Arc::new(hidden)
            } else {
                without_nodes(doc, brushes, &art, picked, MemberUse::Nothing, None, &mut Vec::new()).unwrap_or(art)
            };
            let mut g = (**n).clone();
            g.appearance.effects = vectorcraft_doc::symbol_overrides::art_effects(n);
            g.kind = NodeKind::Group { children: vec![art], clip: false };
            Some(Arc::new(g))
        }
        NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => {
            let mut out: Option<Vec<Arc<Node>>> = None;
            let clip = n.clipping_path_index();
            for (i, c) in children.iter().enumerate().filter(|(i, _)| clip != Some(*i)) {
                if let Some(new) = placed_instances(doc, brushes, c, placing, picked, budget, depth)
                    && let Some(slot) = out.get_or_insert_with(|| children.clone()).get_mut(i)
                {
                    *slot = new;
                }
            }
            out.map(|c| {
                let mut m = (**n).clone();
                if let Some(children) = m.children_mut() {
                    *children = c;
                }
                Arc::new(m)
            })
        }
        _ => None,
    }
}

/// The appearance changes instance `n` makes to its symbol's art, without those that change nothing.
fn own_changes(n: &Node) -> Vec<&SymbolOverride> {
    n.extras().symbol_overrides.iter().filter(|o| !o.is_empty()).collect()
}

/// `n` with each instance at any depth that `variant` gives another symbol (from the instance's
/// symbol and the instance) made an instance of that symbol, keeping its Template Repeater name;
/// `None` when none is.
fn remapped(n: &Arc<Node>, variant: &dyn Fn(&str, &Node) -> Option<String>) -> Option<Arc<Node>> {
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
        let name = variant(symbol, n)?;
        let mut m = (**n).clone();
        if m.name.as_deref().is_none_or(str::is_empty) {
            m.name = Some(symbol.clone());
        }
        if let NodeKind::SymbolInstance { symbol, .. } = &mut m.kind {
            *symbol = name;
        }
        return Some(Arc::new(m));
    }
    with_children(n, &mut |c| remapped(c, variant))
}

/// `n` with each child that `change` gives another object for replaced by that object; `None` when
/// it gives none.
fn with_children(n: &Node, change: &mut dyn FnMut(&Arc<Node>) -> Option<Arc<Node>>) -> Option<Arc<Node>> {
    let children = n.children()?;
    let mut out: Option<Vec<Arc<Node>>> = None;
    for (i, c) in children.iter().enumerate() {
        if let Some(new) = change(c)
            && let Some(slot) = out.get_or_insert_with(|| children.clone()).get_mut(i)
        {
            *slot = new;
        }
    }
    out.map(|c| {
        let mut m = n.clone();
        if let Some(children) = m.children_mut() {
            *children = c;
        }
        Arc::new(m)
    })
}

/// Whether `n` is hidden, picked by `left_out`, an instance of one of the `empty` symbols, or a
/// layer or a group holding only such objects (its clipping path among them when it clips), or a
/// repeat whose copies, in the colors they sample, are only such objects, or an envelope, an intertwined
/// object or a blend of only such objects whose steps show nothing ([`step_can_show`]). A Shaper group, a Repeater
/// distorted by its boundary's effects, or a layer, group, repeat or instance whose own effect or
/// fill or stroke draws with its members ([`has_effects`]), is none of these unless it is hidden or
/// picked, or is a layer or group that draws only with their closed subpaths
/// ([`MemberUse::ClosedShapes`]) and holds nothing else that draws and no such subpath ([`is_bare`]).
/// In the art of a dynamic symbol (`changed`, the changes an instance makes to it; `n` is at place
/// `at`), each object is judged with those changes ([`as_drawn`]); none of them names an object in a
/// live object.
fn all_left_out(
    doc: &Document,
    brushes: &vectorcraft_brush::BrushLookup,
    n: &Node,
    left_out: &dyn Fn(&Node) -> bool,
    empty: &HashSet<&str>,
    changed: Option<&[&SymbolOverride]>,
    at: &mut Vec<u32>,
) -> bool {
    let m = as_drawn(n, changed, at);
    let bare = || {
        let shows_none = |c: &Node| matches!(&c.kind, NodeKind::SymbolInstance { symbol, .. } if empty.contains(symbol.as_str()));
        let picked = &|c: &Node| left_out(c) || (shows_none(c) && !has_effects(doc, brushes, c));
        let root = Arc::new(n.clone());
        is_bare(&without_nodes(doc, brushes, &root, picked, MemberUse::Nothing, changed, &mut at.clone()).unwrap_or(root))
    };
    !n.visible
        || left_out(&m)
        || uses_closed_only(doc, brushes, &m) && bare()
        || !has_effects(doc, brushes, &m)
            && n.extras().shaper.is_none()
            && match &n.kind {
                NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => children.iter().enumerate().all(|(i, c)| {
                    at.push(i as u32);
                    let out = all_left_out(doc, brushes, c, left_out, empty, changed, at);
                    at.pop();
                    out
                }),
                NodeKind::SymbolInstance { symbol, .. } => empty.contains(symbol.as_str()),
                NodeKind::Repeat(spec) => {
                    !spec.distorted()
                        && spec.repeated_as_painted().iter().all(|c| all_left_out(doc, brushes, c, left_out, empty, None, &mut Vec::new()))
                }
                NodeKind::Blend { children, .. } => {
                    children.iter().all(|c| !step_can_show(c, empty) && all_left_out(doc, brushes, c, left_out, empty, None, &mut Vec::new()))
                }
                NodeKind::Envelope { content: children, .. } | NodeKind::Intertwine { children } => {
                    children.iter().all(|c| all_left_out(doc, brushes, c, left_out, empty, None, &mut Vec::new()))
                }
                _ => false,
            }
}

/// The clip groups in the symbol art `art` that hold an object the changes `changed` name.
fn changed_clip_groups(art: &Node, changed: Option<&[&SymbolOverride]>) -> HashSet<NodeId> {
    let mut found = HashSet::new();
    for change in changed.unwrap_or_default() {
        let mut n = art;
        for i in &change.path {
            if matches!(n.kind, NodeKind::Group { clip: true, .. }) {
                found.insert(n.id);
            }
            let Some(child) = n.children().and_then(|c| c.get(*i as usize)) else { break };
            n = child;
        }
    }
    found
}

/// Whether a step of a blend can show a color, a visible effect or an object that its key `n` holds
/// but does not draw: the steps between a hidden or clear key and another one lie between their looks.
/// An image without visible effects shows nothing, and an instance shows what the art of its symbol
/// has, nothing for the `empty` ones.
fn step_can_show(n: &Node, empty: &HashSet<&str>) -> bool {
    use vectorcraft_doc::AppearanceItem;
    use vectorcraft_doc::coverage::draws_color;
    use vectorcraft_doc::open_fills::OpenFill;
    let shows = |a: &vectorcraft_doc::Appearance| {
        a.effects.iter().any(|e| e.visible)
            || a.items.iter().any(|i| {
                i.effects().iter().any(|e| e.visible)
                    || draws_color(i.paint())
                    || match i {
                        // The mark of an open path that Document Setup leaves unfilled: a plot can draw it as a line.
                        AppearanceItem::Fill(f) => f.open != OpenFill::Kept,
                        AppearanceItem::Stroke(s) => s.brush.is_some(),
                    }
            })
    };
    shows(&n.appearance)
        || match &n.kind {
            NodeKind::Path { .. } | NodeKind::Image(_) => false,
            NodeKind::SymbolInstance { symbol, .. } => !empty.contains(symbol.as_str()) || !n.extras().symbol_overrides.is_empty(),
            NodeKind::Text(t) => {
                t.type_path_appearance().is_some_and(shows)
                    || t.runs.iter().any(|r| r.inline.is_some() || draws_color(&r.style.fill) || draws_color(&r.style.stroke))
            }
            NodeKind::Layer { children, .. }
            | NodeKind::Group { children, .. }
            | NodeKind::Compound { children, .. }
            | NodeKind::Blend { children, .. }
            | NodeKind::Envelope { content: children, .. }
            | NodeKind::Intertwine { children } => children.iter().any(|c| step_can_show(c, empty)),
            NodeKind::Mesh(m) => m.points.iter().any(|p| p.opacity > 0.0),
            _ => true,
        }
}

/// The art of the placed files looked at, by its address, and whether [`placed_file_left_out`] finds
/// nothing in it that draws. The art is held so that its address stays its own.
type FileArt = std::cell::RefCell<HashMap<*const Node, (Arc<Node>, bool)>>;

/// Whether `n` is a placed file whose art `left_out` leaves nothing of, without an effect or paint of its
/// own that draws ([`has_effects`]). A file that `doc` does not hold, or only the preview of, counts as
/// drawn, and so does one with a symbol instance, another placed file or a visible brushed stroke: what
/// those draw depends on the file. A visible effect counts as drawn on an object, and on a group or
/// layer when it draws with the members ([`has_effects`]), which raster effects and color adjustments do
/// not. Brushed strokes count anywhere in the art, including on type paths. `files` keeps the answer for
/// the art of each file.
fn placed_file_left_out(
    doc: &Document,
    brushes: &vectorcraft_brush::BrushLookup,
    n: &Node,
    left_out: &dyn Fn(&Node) -> bool,
    files: &FileArt,
) -> bool {
    let NodeKind::PlacedDocument(p) = &n.kind else { return false };
    if has_effects(doc, brushes, n) {
        return false;
    }
    let Some(read) = p.art_read(Some(doc)).0.filter(|read| !read.is_preview()) else { return false };
    let art = read.shown_art();
    if let Some((_, nothing)) = files.borrow().get(&Arc::as_ptr(art)) {
        return *nothing;
    }
    let picked = &|n: &Node| left_out(n) && !n.appearance.effects.iter().any(|e| e.visible);
    let nothing = all_left_out(doc, brushes, art, picked, &HashSet::new(), None, &mut Vec::new()) && !holds_brushed_stroke(art);
    files.borrow_mut().insert(Arc::as_ptr(art), (art.clone(), nothing));
    nothing
}

/// Whether `art` holds a visible brushed stroke, on an object or on the path of type.
fn holds_brushed_stroke(art: &Node) -> bool {
    let mut brushed = false;
    art.walk(&mut |n| {
        brushed = brushed
            || vectorcraft_brush::has_brush(n)
            || matches!(&n.kind, NodeKind::Text(t) if t.type_path_appearance().is_some_and(|a| {
                a.items.iter().any(|i| matches!(i, vectorcraft_doc::AppearanceItem::Stroke(s) if s.visible && s.brush.is_some()))
            }));
    });
    brushed
}

/// `layers`, or the art of a symbol, with the visible clipping layers that `nothing_left` finds nothing in
/// hidden and emptied, in layers and groups that neither clip nor draw with their members, at any depth;
/// `None` when there are none. A clipping layer is measured by its clipping path, whatever it clips.
fn hidden_clipping_layers(
    doc: &Document,
    brushes: &vectorcraft_brush::BrushLookup,
    layers: &[Arc<Node>],
    nothing_left: &dyn Fn(&Node) -> bool,
) -> Option<Vec<Arc<Node>>> {
    let mut out: Option<Vec<Arc<Node>>> = None;
    for (i, l) in layers.iter().enumerate().filter(|(_, l)| l.visible) {
        let (NodeKind::Layer { children, clip, .. } | NodeKind::Group { children, clip }) = &l.kind else { continue };
        let new = if *clip {
            (l.is_layer() && nothing_left(l)).then(|| {
                let mut n = (**l).clone();
                n.visible = false;
                if let Some(children) = n.children_mut() {
                    children.clear();
                }
                n
            })
        } else if l.extras().shaper.is_some() || has_effects(doc, brushes, l) {
            None
        } else {
            hidden_clipping_layers(doc, brushes, children, nothing_left).map(|members| {
                let mut n = (**l).clone();
                if let Some(children) = n.children_mut() {
                    *children = members;
                }
                n
            })
        };
        if let Some(new) = new
            && let Some(slot) = out.get_or_insert_with(|| layers.to_vec()).get_mut(i)
        {
            *slot = Arc::new(new);
        }
    }
    out
}

/// Add the sets of appearance changes that the instances in `n` and its subtree make to the art of
/// the symbols `sets` names, each set once, and those of the instances in the art of the symbols the
/// instances show (`walked`, the symbols already looked in). With `hidden` (in a layer), the
/// instances that are hidden or that `left_out` picks, and those in such an object, are left out.
/// In symbol art every instance counts, since an instance of the symbol can change the objects
/// that hold it. A symbol with more than [`MAX_ART_COPIES`] sets gets `None`.
fn drawn_changes<'a>(
    doc: &'a Document,
    n: &'a Node,
    left_out: &dyn Fn(&Node) -> bool,
    hidden: bool,
    walked: &mut HashSet<&'a str>,
    sets: &mut HashMap<&'a str, Option<Vec<Vec<&'a SymbolOverride>>>>,
) {
    if hidden && (!n.visible || left_out(n)) {
        return;
    }
    if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
        let changes = own_changes(n);
        if let Some(entry) = sets.get_mut(symbol.as_str())
            && !changes.is_empty()
        {
            let full = match entry {
                Some(list) if !list.contains(&changes) && list.len() < MAX_ART_COPIES => {
                    list.push(changes);
                    false
                }
                Some(list) => !list.contains(&changes),
                None => false,
            };
            if full {
                *entry = None;
            }
        }
        if walked.insert(symbol.as_str())
            && let Some(s) = doc.symbols.iter().find(|s| s.name == *symbol)
        {
            drawn_changes(doc, &s.art, left_out, false, walked, sets);
        }
    }
    for c in n.children().into_iter().flatten() {
        drawn_changes(doc, c, left_out, hidden, walked, sets);
    }
}

/// The most copies of one dynamic symbol's art [`bounds_without`] measures, one for each set of
/// appearance changes its instances make; a symbol whose instances make more sets is measured whole.
const MAX_ART_COPIES: usize = 64;

/// `n`, the object at place `at` of a symbol's art, with the appearance changes `changed` that an
/// instance makes to it applied in their order; `n` itself for the art of a symbol that is not
/// dynamic (`changed` is `None`) and when no change names `at`.
fn as_drawn<'a>(n: &'a Node, changed: Option<&[&SymbolOverride]>, at: &[u32]) -> Cow<'a, Node> {
    let here: Vec<SymbolOverride> =
        changed.into_iter().flatten().filter(|o| o.path == at).map(|o| SymbolOverride { path: Vec::new(), ..(*o).clone() }).collect();
    if here.is_empty() {
        return Cow::Borrowed(n);
    }
    let mut m = n.clone();
    vectorcraft_doc::symbol_overrides::apply(&mut m, &here);
    Cow::Owned(m)
}

/// Whether a fill or stroke of `n` has a visible live-effect plug-in that paints the pieces it
/// returns, even with clear paint. A symbol instance uses only its topmost fill and stroke, each
/// when visible and above 0% opacity.
fn has_painting_rows(n: &Node) -> bool {
    use vectorcraft_plugins::effect::{paints_output, plugin_id};
    let paints = |i: &[vectorcraft_doc::Effect]| i.iter().any(|e| e.visible && plugin_id(&e.id).is_some_and(paints_output));
    if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
        n.appearance.fill().is_some_and(|f| f.visible && f.opacity > 0.0 && paints(&f.effects))
            || n.appearance.stroke().is_some_and(|s| s.visible && s.opacity > 0.0 && paints(&s.effects))
    } else {
        n.appearance.items.iter().any(|i| vectorcraft_render::effects::draws_effects(n, i) && paints(i.effects()))
    }
}

/// Whether `n` has a visible effect that draws with the objects it holds ([`MemberUse::inside`]), or
/// a fill or stroke of its own that paints or whose plug-in does. Raster effects and color
/// adjustments draw nothing for an object that draws nothing. The fill of a symbol instance only
/// stains the solid colors of its art and its stroke draws nothing, so neither paints on its own.
fn has_effects(doc: &Document, brushes: &vectorcraft_brush::BrushLookup, n: &Node) -> bool {
    let used = MemberUse::Nothing.inside(doc, brushes, n);
    if matches!(n.kind, NodeKind::SymbolInstance { .. }) { used >= MemberUse::Boxes || has_painting_rows(n) } else { used != MemberUse::Nothing }
}

/// Whether `n`, a layer or group, draws with its members only by fills that paint their closed
/// subpaths ([`MemberUse::ClosedShapes`]), and has no visible effect.
fn uses_closed_only(doc: &Document, brushes: &vectorcraft_brush::BrushLookup, n: &Node) -> bool {
    matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. })
        && !n.appearance.effects.iter().any(|e| e.visible)
        && n.extras().shaper.is_none()
        && MemberUse::Nothing.inside(doc, brushes, n) == MemberUse::ClosedShapes
}

/// Whether `n` is hidden, a path without subpaths, or a layer, group or compound path that holds only
/// such objects.
fn is_bare(n: &Node) -> bool {
    !n.visible
        || match &n.kind {
            NodeKind::Path { path, .. } => path.subpaths.is_empty(),
            NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } | NodeKind::Compound { children, .. } => {
                children.iter().all(|c| is_bare(c))
            }
            _ => false,
        }
}

/// `n` without the objects that `left_out` picks in it, when it is a layer or a group, and in the
/// layers and groups in it at any depth; `None` when it picks none of them. A clipping layer or
/// group keeps its clipping path, with all but the sublayers `left_out` picks in
/// it, and a Shaper group and a layer or group with an effect or a fill or stroke that draws with
/// its members ([`has_effects`]) keep all they hold. When that fill, or one around `n` (`around`),
/// draws only with their closed subpaths ([`uses_closed_only`]), the picked sublayers, images and
/// symbol instances are taken out, and a picked path or compound path keeps its closed subpaths
/// ([`with_closed_parts`]). In the art of a dynamic symbol (`changed`, the changes an instance makes
/// to it, as for [`all_left_out`]; `n` is at place `at`), each object is judged with those changes
/// ([`as_drawn`]), and an object taken out leaves an empty group in its place.
fn without_nodes(
    doc: &Document,
    brushes: &vectorcraft_brush::BrushLookup,
    n: &Arc<Node>,
    left_out: &dyn Fn(&Node) -> bool,
    around: MemberUse,
    changed: Option<&[&SymbolOverride]>,
    at: &mut Vec<u32>,
) -> Option<Arc<Node>> {
    let (NodeKind::Layer { children, clip, .. } | NodeKind::Group { children, clip }) = &n.kind else { return None };
    let drawn = as_drawn(n, changed, at);
    let closed = around.inside(doc, brushes, &drawn) == MemberUse::ClosedShapes && !drawn.appearance.effects.iter().any(|e| e.visible);
    if n.extras().shaper.is_some() || (!closed && (around != MemberUse::Nothing || has_effects(doc, brushes, &drawn))) {
        return None;
    }
    let clip_at = vectorcraft_doc::clipping_path_in(children).filter(|_| *clip);
    let around = if closed { MemberUse::ClosedShapes } else { MemberUse::Nothing };
    let mut taken = false;
    let kept: Vec<Arc<Node>> = children
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            at.push(i as u32);
            let out = if clip_at == Some(i) {
                // An object that paints nothing still shapes the region.
                let sublayers = |n: &Node| n.is_layer() && left_out(n);
                Some(without_nodes(doc, brushes, c, &sublayers, around, changed, at).inspect(|_| taken = true).unwrap_or_else(|| c.clone()))
            } else if !left_out(&as_drawn(c, changed, at)) {
                Some(without_nodes(doc, brushes, c, left_out, around, changed, at).inspect(|_| taken = true).unwrap_or_else(|| c.clone()))
            } else if closed && !around.leaves_out(c) {
                Some(with_closed_parts(c).inspect(|_| taken = true).map_or_else(|| c.clone(), Arc::new))
            } else {
                taken = true;
                changed.map(|_| Arc::new(Node::group(c.id, Vec::new())))
            };
            at.pop();
            out
        })
        .collect();
    taken.then(|| {
        let mut new = (**n).clone();
        if let NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } = &mut new.kind {
            *children = kept;
        }
        Arc::new(new)
    })
}

/// The `rect` param of a raster export: `[x, y, width, height]` in points, y down. `None` when
/// absent; an error when it is not four finite numbers with a positive size, when the format isn't
/// a raster one, or when it comes with an artboard choice (`rect` is the area, so those would
/// contradict it). The image size limits are checked with the scale, as for an artboard.
pub(super) fn page_rect(f: &Format, p: &Value) -> Result<Option<Rect>> {
    let v = match p.get("rect") {
        None | Some(Value::Null) => return Ok(None),
        Some(v) => v,
    };
    if !f.raster {
        return Err(bad(C, format!("rect applies to raster formats, not {}", f.label)));
    }
    if let Some(k) = ARTBOARD_PARAMS.iter().chain(["useArtboards"].iter()).find(|k| p.get(**k).is_some_and(|v| !v.is_null())) {
        return Err(bad(C, format!("rect and {k} contradict each other: give the area or the artboards")));
    }
    let nums: Option<Vec<f64>> = v.as_array().filter(|a| a.len() == 4).and_then(|a| a.iter().map(Value::as_f64).collect());
    let Some(&[x, y, w, h]) = nums.as_deref() else {
        return Err(bad(C, "rect is [x, y, width, height] in points"));
    };
    let (x1, y1) = (x + w, y + h);
    if !(x.is_finite() && y.is_finite() && w > 0.0 && h > 0.0 && x1.is_finite() && y1.is_finite()) {
        return Err(bad(C, "rect needs finite numbers and a positive width and height"));
    }
    Ok(Some(Rect::new(x, y, x1, y1)))
}

/// The artboards a raster export writes of a document with `count` of them: with `use_artboards` on,
/// the ones `pick` names (default all), one file each; else the one it names (default the first).
fn raster_boards(pick: &ArtboardPick, use_artboards: Option<bool>, count: usize) -> std::result::Result<Vec<usize>, String> {
    match use_artboards {
        Some(true) => Ok(pick.resolve(count)?.unwrap_or_else(|| (0..count).collect())),
        _ => Ok(vec![pick.one(count)?]),
    }
}

/// The areas of the page that an export of `doc` in the raster format `f` with the params `p` draws:
/// its `rect`, else its artboards. `None` when it draws the bounds of all visible art
/// (`useArtboards: false`) and when the params do not read.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn raster_regions(doc: &Document, f: &Format, p: &Value) -> Option<Vec<Rect>> {
    let use_artboards = use_artboards(C, p).ok()?;
    if use_artboards == Some(false) {
        return None;
    }
    if let Some(rect) = page_rect(f, p).ok()? {
        return Some(vec![rect]);
    }
    let pick: ArtboardPick = options(f, p).ok()?;
    let chosen = raster_boards(&pick, use_artboards, doc.artboards.len()).ok()?;
    chosen.into_iter().map(|b| doc.artboards.get(b).map(|board| board.rect)).collect()
}

/// A copy of `doc` with one artboard, `rect`(exports of the art's or the selection's bounds).
pub(super) fn single_artboard(doc: &Document, rect: Rect, name: &str) -> Document {
    with_single_artboard(doc.clone(), rect, name)
}

/// `d` with one artboard, `rect`.
pub(crate) fn with_single_artboard(mut d: Document, rect: Rect, name: &str) -> Document {
    if !CanvasKind::Standard.contains_rect(rect) {
        d.canvas = CanvasKind::Infinite;
    }
    d.artboards = vec![Artboard {
        id: 1,
        name: name.into(),
        rect,
        locked: false,
        show_center_mark: false,
        show_cross_hairs: false,
        show_video_safe_areas: false,
        video_ruler_pixel_aspect_ratio: 1.0,
        color: None,
        guide_label: None,
    }];
    d
}

/// `nodes` with the visible objects that `left_out` picks hidden, in layers, sublayers and groups
/// that don't clip, at any depth (what an object it picks holds is not looked at); `None` when it
/// picks none of them. Clipping layers are looked in too, as their sublayers can be picked. In
/// their clipping paths only layers are hidden: a hidden member does not shape the region
/// ([`Node::clip_shapes`]), and an object that paints nothing does. What the layers and groups
/// around `nodes` draw with (`around`) stays: only picked sublayers, images and symbol instances
/// are hidden in one that paints its members' shapes, and only picked sublayers in one that takes
/// more of them. A picked path or compound path in one that paints only its members' closed subpaths
/// keeps those alone ([`with_closed_parts`]).
fn hidden_nodes(
    doc: &Document,
    brushes: &vectorcraft_brush::BrushLookup,
    nodes: &[Arc<Node>],
    left_out: &dyn Fn(&Node) -> bool,
    around: MemberUse,
) -> Option<Vec<Arc<Node>>> {
    let mut out: Option<Vec<Arc<Node>>> = None;
    for (i, l) in nodes.iter().enumerate() {
        let new = if around.leaves_out(l) && left_out(l) {
            l.visible.then(|| {
                let mut n = (**l).clone();
                n.visible = false;
                Arc::new(n)
            })
        } else if around == MemberUse::ClosedShapes && matches!(l.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
            left_out(l).then(|| with_closed_parts(l).map(Arc::new)).flatten()
        } else {
            let (NodeKind::Layer { children, .. } | NodeKind::Group { children, clip: false }) = &l.kind else { continue };
            let around = around.inside(doc, brushes, l);
            // The clipping path stays where it is among the members: what is under it, the clipping
            // path and what is over it are looked in apart. Without one, all are under it.
            let at = l.clipping_path_index().unwrap_or(children.len());
            let (below, rest) = children.split_at(at);
            let (clip, above) = rest.split_at(rest.len().min(1));
            let layers = |n: &Node| n.is_layer() && left_out(n);
            let parts = [(below, left_out), (clip, &layers as &dyn Fn(&Node) -> bool), (above, left_out)]
                .map(|(members, left_out)| (members, hidden_nodes(doc, brushes, members, left_out, around)));
            parts.iter().any(|(_, new)| new.is_some()).then(|| {
                let mut n = (**l).clone();
                if let NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } = &mut n.kind {
                    *children = parts.iter().flat_map(|(old, new)| new.as_deref().unwrap_or(old)).cloned().collect();
                }
                Arc::new(n)
            })
        };
        if let Some(slot) = new.and_then(|new| Some((out.get_or_insert_with(|| nodes.to_vec()).get_mut(i)?, new))) {
            *slot.0 = slot.1;
        }
    }
    out
}

fn boards<T>(r: std::result::Result<T, String>) -> Result<T> {
    r.map_err(|e| bad(C, e))
}

pub(super) fn options<T: DeserializeOwned + Default>(f: &Format, p: &Value) -> Result<T> {
    if !p.is_object() {
        return Ok(T::default());
    }
    T::deserialize(p).map_err(|e| bad(C, format!("{} options: {e}", f.label)))
}

/// The option in which an export of many files gives the encoder the bytes of the files it holds.
pub(super) const HELD_BYTES: &str = "_heldBytes";

/// Most pixels a side of a WebP image can have (its sizes are stored in 14 bits).
const WEBP_SIDE: f64 = 16383.0;

/// Fewest pixels a side the JPEG XL encoder writes.
const JXL_MIN_SIDE: u32 = 2;

/// Refuse a JPEG XL export of `width` × `height` pixels its encoder can't write.
pub(super) fn check_jxl_size(f: &Format, width: u32, height: u32) -> Result<()> {
    if f.id == "jxl" && width.min(height) < JXL_MIN_SIDE {
        return Err(bad(
            C,
            format!("{width} × {height} pixels is too small for {} (at least {JXL_MIN_SIDE} pixels a side): raise the scale or the size", f.label),
        ));
    }
    Ok(())
}

/// Refuse a raster export its format can't store (instead of writing an empty file). The
/// renderer's own size limits are [`RasterExportOptions::pixel_size`]'s.
fn check_format_size(f: &Format, w: f64, h: f64) -> Result<()> {
    let max = match f.id {
        "webp" => WEBP_SIDE,
        "psd" => f64::from(psd::MAX_SIDE),
        _ => return Ok(()),
    };
    if w.round() > max || h.round() > max {
        return Err(bad(
            C,
            format!("{} × {} pixels is too large for {} (at most {max} pixels a side): lower the scale", w.round(), h.round(), f.label),
        ));
    }
    Ok(())
}

/// Encode `doc` as `format` (an id or extension from [`super::FORMATS`]) with that format's
/// options from `p` (see `document.formats`) into one file. Raster formats leave template layers
/// out, and no format writes the opacity-mask editing layer. Exports that write several files (an
/// SVG per artboard, linked images) go through [`encode_all`].
pub fn encode(doc: &Document, format: &str, p: &Value) -> Result<Vec<u8>> {
    encode_with_warnings(doc, format, p).map(|(bytes, _)| bytes)
}

/// Like [`encode`], also returning the encoder's warnings (PDF and SVG: options not applied yet,
/// features approximated or left out; every format that draws type: fonts written in the fallback
/// font; PDF, EPS, SVG, EMF, WMF and the raster formats: type that doesn't fit its frame, and type
/// that runs over the edge of an artboard the export crops to), what the file loses first
/// ([`note_texts`]).
pub fn encode_with_warnings(doc: &Document, format: &str, p: &Value) -> Result<(Vec<u8>, Vec<String>)> {
    encode_with_notes(doc, format, p).map(|(bytes, notes)| (bytes, note_texts(&notes)))
}

/// Like [`encode_with_warnings`], with each note's kind ([`Encoded::kinded_notes`]).
pub fn encode_with_notes(doc: &Document, format: &str, p: &Value) -> Result<(Vec<u8>, Vec<Note>)> {
    encode_with_notes_and_base(doc, format, p, LinkBase::default())
}

/// [`encode_with_warnings`] of a document whose links are looked for from `base`.
pub(crate) fn encode_with_warnings_and_base(doc: &Document, format: &str, p: &Value, base: LinkBase<'_>) -> Result<(Vec<u8>, Vec<String>)> {
    encode_with_notes_and_base(doc, format, p, base).map(|(bytes, notes)| (bytes, note_texts(&notes)))
}

/// [`encode_with_notes`] of a document whose links are looked for from `base`.
pub(crate) fn encode_with_notes_and_base(doc: &Document, format: &str, p: &Value, base: LinkBase<'_>) -> Result<(Vec<u8>, Vec<Note>)> {
    let f = super::writable(C, Some(format), None)?;
    single_file(encode_all_with_base(doc, f.id, p, base)?, f, p)
}

/// The one file of `enc`, made in the format `f` with options `p`, and its notes ([`Encoded::single`]).
fn single_file(enc: Encoded, f: &Format, p: &Value) -> Result<(Vec<u8>, Vec<Note>)> {
    // The error for a version 7 .ai of several artboards names the legacy .ai.
    let legacy = f.id == "ai" && super::legacy_ai::wanted(C, f, p)?;
    enc.single(&if legacy { super::legacy_ai::named(f) } else { *f })
}

/// One file with the images it links to by name, which go into the same folder, and its notes.
pub(super) struct WithImages {
    /// The bytes of the main file alone.
    pub(super) bytes: Vec<u8>,
    /// The notes from encoding the file.
    pub(super) notes: Vec<Note>,
    /// The linked images, named relative to the main file's folder.
    pub(super) images: Vec<vectorcraft_svg::LinkedImage>,
}

/// [`encode_with_notes_and_base`] that gives the images a DXF or DWG drawing links to beside the
/// drawing. Other formats that link to images are refused, as they are there.
pub(super) fn encode_with_images(doc: &Document, format: &str, p: &Value, base: LinkBase<'_>) -> Result<WithImages> {
    let f = super::writable(C, Some(format), None)?;
    let mut enc = encode_all_with_base(doc, f.id, p, base)?;
    let images = if matches!(f.id, "dxf" | "dwg") { std::mem::take(&mut enc.linked) } else { Vec::new() };
    let (bytes, notes) = single_file(enc, f, p)?;
    Ok(WithImages { bytes, notes, images })
}

/// [`encode`], with every file the export writes.
pub fn encode_all(doc: &Document, format: &str, p: &Value) -> Result<Encoded> {
    encode_all_with_base(doc, format, p, LinkBase::default())
}

/// [`encode_all`] of a document whose links are looked for from `base`.
pub fn encode_all_with_base(doc: &Document, format: &str, p: &Value, base: LinkBase<'_>) -> Result<Encoded> {
    let _output = vectorcraft_doc::placed_document::OutputReads::begin();
    let _layouts = vectorcraft_text::OutputLayouts::begin();
    let format = super::writable(C, Some(format), None)?.id;
    // Formats with editing data prepare their drawn output separately from their original
    // document. Other formats only need the placed files' art.
    if !prepares_its_files(format) {
        let (full, previews) = crate::cmd::place::document::full_documents(doc, base);
        let _reads = full.use_prepared_placed_reads();
        let mut enc = encode_all_of(&full, format, p, base)?;
        let previews = drawn_previews(&enc, &full, format, previews);
        enc.warnings.extend(previews);
        return Ok(enc);
    }
    encode_all_of(doc, format, p, base)
}

/// Those of the warnings `all` ([`crate::cmd::place::document::full_documents`]) that hold for `enc`,
/// `doc` written in `format`: they count the previews its files draw.
fn drawn_previews(enc: &Encoded, doc: &Document, format: &str, all: Vec<String>) -> Vec<String> {
    use super::export::HiddenArtwork;
    use crate::cmd::fonts::EffectImages;

    // An exporter plug-in is given the whole document.
    if all.is_empty() || vectorcraft_plugins::export::by_format(format).is_some() {
        return all;
    }
    let hidden = match format {
        "txt" => return vec![],
        // These files hold no images.
        "hpgl" | "cmx" => return placed_without_file(enc, doc, &all, HiddenArtwork::Omitted),
        "dxf" | "dwg" if enc.linked.is_empty() => return placed_without_file(enc, doc, &all, HiddenArtwork::Layers),
        // Hidden layers are written, switched off, also those in symbols. The art of a placed file is
        // read without its hidden layers.
        "dxf" | "dwg" => HiddenArtwork::Layers,
        _ => HiddenArtwork::Omitted,
    };
    if matches!(format, "png" | "jpg" | "webp" | "jxl" | "gif" | "png8" | "tiff" | "bmp" | "tga" | "psd") {
        return crate::cmd::fonts::drawn_bitmap_preview_warnings(&all, doc, &enc.layer_art.concat(), enc.areas.as_deref(), hidden, None);
    }
    // DXF and DWG write art without its raster effects.
    let images = if matches!(format, "dxf" | "dwg") { EffectImages::Never } else { EffectImages::RasterEffects };
    let held = (super::HeldArt { hidden, ..enc.held }, images);
    crate::cmd::fonts::drawn_preview_warnings(&all, doc, &enc.layer_art.concat(), enc.areas.as_deref(), held)
}

/// [`drawn_previews`] of files that hold no images: only the warning about the placed documents whose files
/// are not in the document. These files hold the art of the others as vectors.
fn placed_without_file(enc: &Encoded, doc: &Document, all: &[String], hidden: super::export::HiddenArtwork) -> Vec<String> {
    use crate::cmd::place::document::{previews_counted, warn_placed_without_file};

    let tells = |w: &String| previews_counted(warn_placed_without_file, w).is_some();
    let all: Vec<String> = all.iter().filter(|w| tells(w)).cloned().collect();
    let held = (super::HeldArt { hidden, ..enc.held }, crate::cmd::fonts::EffectImages::Never);
    let mut drawn = crate::cmd::fonts::drawn_preview_warnings(&all, doc, &enc.layer_art.concat(), enc.areas.as_deref(), held);
    drawn.retain(tells);
    drawn
}

/// [`encode_all`] of `doc` as it is.
fn encode_all_of(doc: &Document, format: &str, p: &Value, base: LinkBase<'_>) -> Result<Encoded> {
    let f = super::writable(C, Some(format), None)?;
    if let Some(plugin) = vectorcraft_plugins::export::by_format(f.id) {
        return plugin_file(doc, &plugin, f, p);
    }
    with_drawing_notes(doc, f, base, || encode_files(doc, f, p, base))
}

/// Returns whether `f` is a native export format supported by [`encode_native_to`].
pub fn writes_native(f: &Format) -> bool {
    matches!(f.id, "vectorcraft" | "template")
}

/// [`encode_all`] of `doc` in the native format `f` ([`writes_native`]), with the file written to
/// `w` as it is made (give it a buffered writer) → the notes, without the file.
/// Unsupported formats are refused before writing. The document's links are looked for from `base`.
pub(super) fn encode_native_to(doc: &Document, f: &Format, p: &Value, base: LinkBase<'_>, w: &mut dyn std::io::Write) -> Result<Encoded> {
    if !writes_native(f) {
        return Err(bad(C, format!("{} is not a native export format", f.label)));
    }
    with_drawing_notes(doc, f, base, || {
        // Only raster formats take a `rect`: this refuses one.
        page_rect(f, p)?;
        let warnings = super::native::encode_to(C, f, doc, p, base, w)?;
        Ok(Encoded { warnings, ..Encoded::default() })
    })
}

/// Add to the warnings of `enc`, the files of `doc` in the format `format`, those for what baking its art
/// left out since `before` ([`crate::cmd::rasterfx::left_out_warnings`]). An effect left incomplete
/// counts in the art that the files hold: a writer bakes the whole document. Pictures are drawn without a
/// bake, and so are the placed documents of a vector file. The art that such files hold is baked here
/// ([`super::export::note_incomplete_effects`]). 3D effects in that
/// art that draw their shaded faces and not their image add the reason
/// ([`super::export::note_shaded_faces`]), but not for a text file, which holds no art. The layer records of
/// a PSD hold its hidden layers too ([`Encoded::layer_art`]), and each PSD counts with its own. The encoders
/// of `.ai` files give both warnings themselves, for the pages and the editing copy they write. The art on the
/// temporary layer of opacity mask or symbol editing is in none of the files. The document's links are looked
/// for from `base`.
pub(super) fn note_left_out_of_files(enc: &mut Encoded, doc: &Document, format: &str, base: LinkBase<'_>, before: crate::cmd::rasterfx::LeftOut) {
    let doc = &*doc.without_edit_modes();
    // The encoders of these formats are given the document without the files it links to. The art of those files counts.
    let prepares = prepares_its_files(format) && !matches!(format, "ai" | "ait") && enc.areas.as_ref().is_none_or(|areas| !areas.is_empty());
    let places = places_files(doc);
    let full = (prepares && (before.left_incomplete() || places)).then(|| crate::cmd::place::document::full_documents(doc, base).0);
    let _reads = full.as_deref().map(Document::use_prepared_placed_reads);
    let doc = full.as_deref().unwrap_or(doc);
    let raster = super::format(format).is_some_and(|f| f.raster);
    let held = if raster { enc.held.in_picture() } else { enc.held };
    let before = if matches!(format, "ai" | "ait") {
        before.incomplete_effects_over(doc, Some(&[]), held)
    } else if before.left_incomplete() {
        let _reads = full.is_none().then(|| doc.use_prepared_placed_reads());
        before.incomplete_effects_over(doc, enc.areas.as_deref(), held)
    } else {
        before
    };
    crate::cmd::rasterfx::note_left_out(before, &mut enc.warnings);
    if !matches!(format, "ai" | "ait" | "txt") {
        // The layer records of a PSD draw all of its shown art. Each PSD is checked with its own records.
        let areas = enc.areas.as_deref();
        let records = enc.layer_art.iter().zip(areas.unwrap_or_default()).filter(|(art, _)| !art.is_empty());
        let mut pictures: Vec<_> =
            records.map(|(art, area)| (Cow::<Document>::Owned(with_layers(doc, art.clone())), Some(std::slice::from_ref(area)))).collect();
        if pictures.is_empty() {
            pictures.push((Cow::Borrowed(doc), areas));
        }
        if raster || places {
            for (drawn, areas) in &pictures {
                super::export::note_incomplete_effects(drawn, *areas, held, &mut enc.warnings);
            }
        }
        for (drawn, areas) in &pictures {
            super::export::note_shaded_faces(drawn, *areas, held, &mut enc.warnings);
        }
    }
}

/// Does the art of `doc`, or that of its stored brushes, hold a placed document?
pub(crate) fn places_files(doc: &Document) -> bool {
    let places = |n: &Node| {
        let mut found = false;
        vectorcraft_doc::swatches::walk_with_masks_once(n, &mut HashSet::new(), &mut |c| {
            found = found || matches!(c.kind, NodeKind::PlacedDocument(_));
        });
        found
    };
    doc.any_node(|n| matches!(n.kind, NodeKind::PlacedDocument(_)))
        || doc.unknown.contains_key(vectorcraft_brush::DOC_KEY)
            && vectorcraft_brush::library(doc).iter().flat_map(vectorcraft_brush::Brush::art).any(places)
}

/// A copy of `doc` with `layers` in place of its own.
fn with_layers(doc: &Document, layers: Vec<Arc<Node>>) -> Document {
    let mut copy = doc.clone();
    copy.layers = layers;
    copy.drop_lookup_cache();
    copy
}

/// What `encode` makes of `doc` in the format `f`, with the warnings about what drawing it left out
/// or drew another way. Uses the drawing warnings reported by the format encoder when available.
/// The document's links are looked for from `base`.
fn with_drawing_notes(doc: &Document, f: &Format, base: LinkBase<'_>, encode: impl FnOnce() -> Result<Encoded>) -> Result<Encoded> {
    let failed = vectorcraft_render::decode_failures();
    let band_fallbacks = vectorcraft_render::rasterize_band_fallbacks();
    let contours = crate::cmd::rasterfx::contour_counts();
    let left_out = crate::cmd::rasterfx::LeftOut::so_far();
    let uncut_before = uncut_strokes();
    let cut_before = vectorcraft_brush::strokes_cut();
    let ((encoded, fallback), opened_clips) = crate::cmd::rasterfx::with_opened_clip_warning(|| with_lobe_fallback(encode));
    let mut enc = encoded?;
    // Baking, flattening and drawing stop early when cancelled and leave a truncated result.
    vectorcraft_doc::cancel::check()?;
    if fallback && !enc.warnings.iter().any(|w| w == STROKE_OUTLINE_LOBES) {
        enc.warnings.push(STROKE_OUTLINE_LOBES.into());
    }
    // A native file has no page the size of its art: only its PDF copy can have one. EPS gives this warning
    // itself, and not for a drawing without art.
    if let Some(w) = opened_clips.filter(|_| !writes_native(f) && f.id != "eps")
        && !enc.warnings.iter().any(|note| note == w)
    {
        enc.warnings.push(w.into());
    }
    // An image the renderer couldn't decode draws nothing: say so rather than write a picture
    // that silently lacks it. The other formats draw effects as pictures, which lack an image whose
    // inks there isn't enough memory for.
    if (f.raster || vectorcraft_render::DecodeFailures::since(failed).no_memory_for_inks())
        && let Some(w) = crate::cmd::rasterfx::undecoded_warning(failed)
        && !enc.warnings.iter().any(|note| note == w)
    {
        enc.warnings.push(w.into());
    }
    if let Some(w) = crate::cmd::rasterfx::rasterize_band_warning(band_fallbacks)
        && !enc.warnings.iter().any(|note| note.as_str() == w)
    {
        enc.warnings.push(w.into());
    }
    // The encoders of vector files add the notes for the contour gradients their files hold. What the
    // renderer draws besides them there can be a preview.
    if f.raster {
        enc.warnings.extend(crate::cmd::rasterfx::contour_warnings(contours).map(str::to_owned));
    }
    // A native file keeps the effects: only its PDF copy, whose warnings it does not give, lacks them.
    // The PDF encoder gives these warnings itself, for the pages it writes.
    if !matches!(f.id, "vectorcraft" | "template" | "pdf") {
        note_left_out_of_files(&mut enc, doc, f.id, base, left_out);
    }
    if let Some(w) = crate::cmd::rasterfx::uncut_strokes_warning(uncut_before)
        && !enc.warnings.iter().any(|note| note == w)
    {
        enc.warnings.push(w.into());
    }
    if !matches!(f.id, "vectorcraft" | "template" | "ai" | "ait" | "pdf" | "eps" | "svg" | "svgz") {
        enc.add_warnings(crate::cmd::rasterfx::cut_brush_warning(cut_before));
    }
    // Formats that draw type: missing fonts come out in the fallback font. The encoders of PSD, PDF,
    // SVG, EPS and legacy .ai check the type they write themselves.
    if (f.raster && f.id != "psd") || matches!(f.id, "emf" | "wmf" | "pict" | "hpgl" | "cmx") {
        let hidden = super::export::HiddenArtwork::Omitted;
        enc.warnings.extend(crate::cmd::fonts::export_font_warnings(doc, &doc.layers, enc.areas.as_deref(), hidden));
    }
    Ok(enc)
}

/// The file exporter plug-in `plugin` writes of `doc` in its format `f`
/// ([`vectorcraft_plugins::export`]). The plug-in is given the native file's JSON
/// ([`vectorcraft_format::json_part`]), without an Export for Screens folder outside the read roots
/// ([`super::access::for_native_file`]), also when a native file with it couldn't be opened again
/// ([`vectorcraft_format::SaveOptions::artboards_beyond_canvas`]), and `p`'s `params`, for the file
/// `p`'s `path` names (else one named after the document) with that path's extension when the plug-in lists it,
/// else its first. Its warnings come back with the file, as losses (the plug-in gives them no kind).
/// A document too large to hand over with its parameters is refused before the plug-in runs
/// ([`vectorcraft_plugins::export::TOO_LARGE`], [`too_large`]); an export
/// a limit stops names the plug-in and the limit, with its size for this export ([`stopped`]).
fn plugin_file(doc: &Document, plugin: &vectorcraft_plugins::Plugin, f: &Format, p: &Value) -> Result<Encoded> {
    use vectorcraft_plugins::{Error, export};
    let doc = doc.without_edit_modes();
    let doc = &*super::access::for_native_file(&doc, false);
    let version = vectorcraft_format::version_for(doc);
    let options = vectorcraft_format::SaveOptions { version, artboards_beyond_canvas: true, ..Default::default() };
    let file = vectorcraft_format::save_with(doc, &options).map_err(|e| EngineError::Other(e.to_string()))?;
    let path = p.get("path").and_then(Value::as_str);
    let listed = path.map(super::extension).and_then(|e| f.extensions.iter().copied().find(|x| *x == e));
    let extension = listed.or(f.extensions.first().copied()).unwrap_or_default();
    let unnamed = || super::default_name(&super::title_file_stem(&doc.title, false), extension);
    let file_name = path.or_else(|| p.get("_fileName").and_then(Value::as_str)).map_or_else(unnamed, str::to_string);
    let name = super::file_stem(&file_name);
    let params = p.get("params").cloned().unwrap_or(Value::Null);
    let target = export::Target { extension, name: &name };
    let input = vectorcraft_format::json_part(&file);
    let out = export::run(plugin, input, &params, target).map_err(|e| match e {
        Error::Cancelled => EngineError::Cancelled,
        Error::Params(why) => bad(C, why),
        Error::Limit(what) if what == export::TOO_LARGE => too_large(plugin),
        Error::Limit(what) => stopped(plugin, &what, input.len()),
        e => EngineError::Other(e.to_string()),
    })?;
    // The plug-in's output, so reported as its other output errors are.
    let invalid = || EngineError::Other(Error::Output("`dataBase64` is not valid base64".into()).to_string());
    let bytes = vectorcraft_format::base64_decode(&out.data_base64).ok_or_else(invalid)?;
    Ok(Encoded { warnings: out.warnings, ..Encoded::one(bytes) })
}

/// The error of an export by `plugin` of `input_bytes` of document that the limit `what` stopped
/// ([`vectorcraft_plugins::Error::Limit`]): the plug-in by its name, the limit, and for the
/// instruction and time budgets what this export had of them. Nothing is written then. The
/// instructions are those `vc_run` gets ([`vectorcraft_plugins::Limits::run_fuel`]), "up to" them
/// because a `vc_alloc` call that runs out first had the base alone.
fn stopped(plugin: &vectorcraft_plugins::Plugin, what: &str, input_bytes: usize) -> EngineError {
    use vectorcraft_plugins::{INSTRUCTION_BUDGET, TIME_BUDGET, export};
    let name = exporter_name(plugin);
    let limits = export::limits(plugin);
    match what {
        INSTRUCTION_BUDGET => EngineError::Other(format!(
            "the exporter “{name}” stopped at its instruction budget (up to {} instructions for this export): no file was written",
            limits.run_fuel(input_bytes)
        )),
        TIME_BUDGET => EngineError::Other(format!(
            "the exporter “{name}” stopped at its time budget ({} s for this export): no file was written",
            seconds(limits.wall_time_ms)
        )),
        _ => EngineError::Other(format!("the exporter “{name}” stopped at its {what}: no file was written")),
    }
}

/// The error of an export by `plugin` of a document that, with its parameters, is larger than it
/// takes ([`vectorcraft_plugins::export::TOO_LARGE`]), which it is not handed. Nothing is written then.
fn too_large(plugin: &vectorcraft_plugins::Plugin) -> EngineError {
    let name = exporter_name(plugin);
    EngineError::Other(format!("the document is too large for the exporter “{name}”: no file was written"))
}

/// Exporter `plugin`'s name as errors show it.
fn exporter_name(plugin: &vectorcraft_plugins::Plugin) -> String {
    use vectorcraft_plugins::permissions;
    permissions::display_text(&plugin.manifest().name, permissions::MAX_SHOWN_NAME)
}

/// `ms` milliseconds as exact seconds, without trailing zeros: 300,000 reads `300`, 1,500 reads `1.5`.
fn seconds(ms: u64) -> String {
    let (whole, rest) = (ms / 1000, ms % 1000);
    if rest == 0 {
        return whole.to_string();
    }
    let rest = format!("{rest:03}");
    format!("{whole}.{}", rest.trim_end_matches('0'))
}

#[cfg(test)]
mod seconds_tests {
    /// Milliseconds read as exact seconds: whole ones without a point, the rest without trailing
    /// zeros, under one second with a leading zero.
    #[test]
    fn milliseconds_read_as_exact_seconds() {
        for (ms, read) in [(1_500, "1.5"), (300_000, "300"), (500, "0.5"), (1_001, "1.001")] {
            assert_eq!(super::seconds(ms), read, "{ms} ms");
        }
    }
}

/// [`encode_all`], with format-specific font substitution warnings.
fn encode_files(doc: &Document, f: &Format, p: &Value, base: LinkBase<'_>) -> Result<Encoded> {
    let doc = &*doc.without_edit_modes();
    // Formats that only draw the art leave out template sublayers before any layer's own fills,
    // strokes and effects read them. EPS and SVG do so after taking their editing data.
    let drawn = f.raster || matches!(f.id, "dxf" | "dwg" | "emf" | "wmf" | "pict" | "hpgl" | "cmx");
    let doc = &*if drawn { doc.without_template_sublayers() } else { Cow::Borrowed(doc) };
    // With Don't Fill Open Paths on, they draw the art without those fills. The other formats keep
    // the fills in the editing data they hold, and their writers leave them out of what they draw.
    let doc = &*if drawn { doc.with_open_fills_hidden() } else { Cow::Borrowed(doc) };
    let n = doc.artboards.len();
    // SVG reads its own `useArtboards` (an SVG option).
    let use_artboards =
        if f.raster || matches!(f.id, "pdf" | "ai" | "dxf" | "dwg" | "emf" | "wmf" | "pict" | "hpgl" | "cmx") { use_artboards(C, p)? } else { None };
    // `rect`: that area of the page, as if it were the only artboard (the document is not changed).
    if let Some(rect) = page_rect(f, p)? {
        let mut q = super::export::without_artboards(p);
        if let Some(o) = q.as_object_mut() {
            o.remove("rect");
            o.remove("useArtboards");
        }
        return encode_files(&single_artboard(doc, rect, "Rect"), f, &q, base);
    }
    // A PDF of the art's bounds carries no editing data (it would replace the artboards).
    if use_artboards == Some(false)
        && f.id == "pdf"
        && let Some((bytes, notes)) = super::pdf::encode_art_page(C, doc, p, base)?
    {
        return Ok(Encoded::one_with_notes(bytes, notes));
    }
    // So does a `.ai` file of the art's bounds (a legacy version 7 `.ai` file has none to leave out).
    if use_artboards == Some(false)
        && f.id == "ai"
        && let Some(enc) = super::save::encode_ai_art_page(C, f, doc, p, base)?
    {
        return Ok(enc);
    }
    let brushes = vectorcraft_brush::BrushLookup::default();
    let plot = f.id == "hpgl";
    let left_out = |n: &Node| plot && vectorcraft_cad::hpgl::write::plots_nothing(doc, &brushes, n);
    if use_artboards == Some(false)
        && let Some((art, q)) = art_page(C, f.id, doc, p, base, plot, left_out)?
    {
        return encode_files(&art, f, &q, base);
    }
    let bytes = match f.id {
        "vectorcraft" | "template" => return super::native::encode(C, f, doc, p, base),
        "txt" => super::text::encode(doc, p)?,
        "svg" | "svgz" => return super::svg::encode(doc, p, f.id == "svgz", base).map_err(|e| bad(C, e)),
        "dxf" | "dwg" => return super::dxf::encode(doc, p, use_artboards, f.id == "dwg"),
        // EPS reads its own `useArtboards` (the art's bounds unless asked).
        "eps" => return super::eps::encode(doc, p, base),
        "emf" => return super::metafile::encode(doc, p, use_artboards, vectorcraft_metafile::Kind::Emf),
        "wmf" => return super::metafile::encode(doc, p, use_artboards, vectorcraft_metafile::Kind::Wmf),
        "pict" => return super::metafile::encode(doc, p, use_artboards, vectorcraft_metafile::Kind::Pict),
        "hpgl" => return super::hpgl::encode(doc, p, use_artboards),
        "cmx" => return super::cmx::encode(doc, f, p, use_artboards),
        "ai" => return super::save::encode_ai(C, f, doc, p, base),
        "pdf" => {
            let (bytes, notes) = super::pdf::encode_with_base(C, doc, p, base)?;
            return Ok(Encoded::one_with_notes(bytes, notes));
        }
        "png" | "jpg" | "webp" | "jxl" | "gif" | "png8" | "tiff" | "bmp" | "tga" | "psd" => {
            let o: RasterOptions = options(f, p)?;
            // New Document → Background Contents: White makes the export opaque, unless `background`
            // says otherwise (JPEG has no alpha: white either way).
            let page = (doc.setup.background == vectorcraft_doc::Background::White).then_some([255; 3]);
            let mut settings = o.settings(page, doc.raster_ppi())?;
            let size = o.pixel_size()?;
            let format = match f.id {
                "png" => RasterFormat::Png,
                "jpg" => RasterFormat::Jpeg,
                "jxl" => RasterFormat::Jxl,
                "gif" => RasterFormat::Gif,
                "png8" => RasterFormat::Png8,
                "tiff" => RasterFormat::Tiff,
                "bmp" => RasterFormat::Bmp,
                "tga" => RasterFormat::Tga,
                "psd" => RasterFormat::Psd,
                _ => RasterFormat::WebP,
            };
            if format == RasterFormat::WebP
                && let Some(q) = o.quality()?.filter(|q| *q > 100)
            {
                return Err(bad(C, format!("quality {q}: WebP quality is 0–100")));
            }
            if matches!(format, RasterFormat::Gif | RasterFormat::Png8) {
                (settings.palette.transparency_dither, settings.palette.transparency_dither_amount) = o.transparency_dither()?;
            }
            check_options(format, &settings)?;
            // Use Artboards: one file per chosen artboard (default all); else the one chosen.
            let chosen = boards(raster_boards(&o.boards, use_artboards, n))?;
            // JPEG Options → Image Map.
            let map = match (format, o.image_map.as_deref()) {
                (RasterFormat::Jpeg, Some(m)) => MapKind::from_id(m).ok_or_else(|| bad(C, format!("imageMap `{m}`: none, client or server")))?,
                _ => MapKind::None,
            };
            // The artboards' background colors, behind the art (a transparent background too).
            let filled = super::export::with_artboard_fills(doc, p, chosen.iter().copied()).map_err(|e| bad(C, e))?;
            let doc = &*filled;
            let mut enc = Encoded::default();
            // File Info as an XMP packet (PNG and PNG-8 take text chunks instead, below).
            if matches!(format, RasterFormat::Jpeg | RasterFormat::Tiff | RasterFormat::WebP | RasterFormat::Psd) {
                settings.xmp = xmp_packet(doc.info_title(), &doc.metadata);
                if format == RasterFormat::Jpeg && settings.xmp.as_deref().is_some_and(|xmp| !fits_jpeg(xmp)) {
                    settings.xmp = None;
                    enc.warnings.push(JPEG_PACKET_TOO_LONG.into());
                }
            }
            let mut renderer = vectorcraft_render::Renderer::new();
            // The objects whose blending with the art below the PSD layers don't keep, once each.
            let (mut lost_blends, mut seen_blends) = (vec![], HashSet::new());
            // The fonts of the type in the PSD files.
            let mut psd_fonts = BTreeSet::new();
            // An image map leaves out an object because of its URL.
            let mut links_left_out = false;
            let total = chosen.len() as u64;
            // `ppi`, else `scale`, past a limit, with that limit (`width` and `height` win over both).
            let past_limit = match (size, o.ppi, o.scale) {
                (None, Some(ppi), _) => passed_limit(ppi / 72.0).map(|limit| ("ppi", ppi, limit)),
                (None, None, Some(scale)) => passed_limit(scale).map(|limit| ("scale", scale, limit)),
                _ => None,
            };
            // Every size is checked before the first artboard is drawn. The files before an image, and
            // those the caller holds, take from the memory it may use.
            let mut images = Vec::with_capacity(chosen.len());
            let mut held = p.get(HELD_BYTES).and_then(Value::as_u64).unwrap_or(0);
            for b in chosen {
                let region = doc.artboards.get(b).ok_or_else(|| bad(C, format!("no artboard {}", b + 1)))?.rect;
                // `width` or `height`: each file gets the scale that makes its region that size.
                let requested_scale = size.map(|size| size.scale_for(C, region)).transpose()?;
                if let Some(scale) = requested_scale {
                    settings.ppi = clamped_ppi(72.0 * scale);
                }
                let scale = settings.scale();
                check_format_size(f, region.width() * scale, region.height() * scale)?;
                let (width, height) = settings.pixel_size(region, format, held).map_err(|e| bad(C, e))?;
                check_jxl_size(f, width, height)?;
                // Only grayscale TIFFs are checked against `held`: a byte a pixel.
                held = held.saturating_add(u64::from(width) * u64::from(height));
                images.push((b, region, requested_scale, settings.ppi, (width, height)));
            }
            // What the pixels of each image show.
            let mut areas = Vec::with_capacity(images.len());
            for (done, (b, region, requested_scale, ppi, (width, height))) in images.into_iter().enumerate() {
                vectorcraft_doc::cancel::check()?;
                vectorcraft_doc::cancel::progress(done as u64, total, &format!("Rendering artboard {} of {total}", done + 1));
                settings.ppi = ppi;
                let scale = settings.scale();
                let area = vectorcraft_render::pixel_area(region, scale);
                if let Some(limit) = requested_scale.and_then(passed_limit) {
                    let dimension = match size {
                        Some(ScreenSize::Width(requested)) => Some(("width", requested, width, "wide")),
                        Some(ScreenSize::Height(requested)) => Some(("height", requested, height, "high")),
                        _ => None,
                    };
                    if let Some((axis, requested, written, direction)) = dimension
                        && f64::from(written) != requested
                    {
                        enc.add_setting_notes([format!(
                            "{axis} {requested} px needs {limit} pixels per point: artboard {} was written {written} px {direction}",
                            b + 1
                        )]);
                    }
                }
                if let Some((key, requested, limit)) = past_limit {
                    enc.add_setting_notes([format!(
                        "{key} {requested} needs {limit} pixels per point: artboard {} was written {width} × {height} px",
                        b + 1
                    )]);
                }
                let (image_map, left_out) = imagemap::build(doc, region, scale, map, enc.files.len());
                enc.maps.extend(image_map);
                links_left_out |= left_out;
                let file = if format == RasterFormat::Psd {
                    renderer.export_psd(doc, region, &settings).map(|(bytes, report)| (bytes, Some(report)))
                } else {
                    renderer.export_region(doc, region, format, &settings).map(|bytes| (bytes, None))
                };
                // A canceled export stops part way, or its render leaves art out.
                vectorcraft_doc::cancel::check()?;
                let (bytes, report) = file.map_err(EngineError::Other)?;
                if let Some(report) = report {
                    psd_fonts.extend(crate::cmd::fonts::psd_fonts(doc, area, &report.art));
                    lost_blends.extend(report.lost.into_iter().filter(|l| seen_blends.insert(l.id)).map(|l| l.name));
                    enc.layer_art.push(report.art);
                }
                // File Info as PNG text chunks.
                let bytes = if matches!(format, RasterFormat::Png | RasterFormat::Png8) {
                    vectorcraft_render::encode::png::with_text(bytes, &doc.metadata.png_text(doc.info_title()))
                } else {
                    bytes
                };
                // PNG: say the colours are sRGB (what the renderer draws), unless `embedIcc` is false.
                let bytes =
                    if format == RasterFormat::Png && settings.jpeg.embed_icc { vectorcraft_render::encode::png::with_srgb(bytes) } else { bytes };
                enc.files.push((Some(b), bytes));
                areas.push(area);
            }
            if enc.files.is_empty() {
                return Err(bad(C, "the document has no artboard"));
            }
            let regions: Vec<Rect> = enc.files.iter().filter_map(|(b, _)| b.and_then(|b| doc.artboards.get(b))).map(|a| a.rect).collect();
            enc.warnings.extend(crate::cmd::fonts::export_type_warnings(doc, &doc.layers, Some(&regions)));
            if links_left_out {
                enc.warnings.push(imagemap::LINKS_LEFT_OUT.into());
            }
            enc.warnings.extend(lost_blends_warning(&lost_blends));
            enc.warnings.extend(crate::cmd::fonts::export_font_warnings_of(psd_fonts));
            enc.areas = Some(areas);
            return Ok(enc);
        }
        _ => return Err(bad(C, format!("no encoder for {} yet", f.label))),
    };
    Ok(Encoded::one(bytes))
}

/// The warning about the layers `lost`, whose blend modes a PSD file does not keep; `None` when there are none. It is
/// one line, whatever the names hold.
fn lost_blends_warning(lost: &[String]) -> Option<String> {
    if lost.is_empty() {
        return None;
    }
    let breaks = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    let short = |name: &String| {
        let mut short: String = name.chars().take(MAX_NOTE_NAME).map(|c| if breaks(c) { ' ' } else { c }).collect();
        if name.chars().nth(MAX_NOTE_NAME).is_some() {
            short.push('…');
        }
        short
    };
    let names: Vec<String> = lost.iter().map(short).collect();
    Some(match super::listed_losses(&names) {
        (what, 0) => format!("blend modes were lost in the PSD layers: art in {what} no longer blends with the layers below it"),
        (what, n) => format!("blend modes were lost in the PSD layers: art in {what}; {n} more no longer blends with the layers below it"),
    })
}

#[cfg(test)]
mod lost_blends_tests {
    use super::lost_blends_warning;

    /// The warning names three layers, and says how many more there are.
    #[test]
    fn the_warning_names_three_layers_and_counts_the_rest() {
        assert_eq!(lost_blends_warning(&[]), None);
        for (count, listed) in [(3, "art in “a”; “b”; “c” no longer"), (5, "art in “a”; “b”; “c”; 2 more no longer")] {
            let lost: Vec<String> = ["a", "b", "c", "d", "e"].into_iter().take(count).map(String::from).collect();
            let warning = lost_blends_warning(&lost).unwrap();
            assert!(warning.contains(listed), "{warning}");
        }
    }
}
