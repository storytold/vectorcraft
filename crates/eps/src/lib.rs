//! Encapsulated PostScript: a hand-written EPS writer, PostScript Level 2 and 3.
//!
//! [`export`] writes the visible art of a document as one EPS file: a DSC header with the
//! `%%BoundingBox` and `%%HiResBoundingBox` of [`EpsOptions::region`] (y up, from
//! [`EpsOptions::origin`]), paths filled and stroked with their caps, joins and dashes (strokes
//! a plain line can't draw as their filled outlines, brushed strokes as their brush art), clipping
//! groups, linear and radial gradients (smooth shadings at Level 3, stepped fills at Level 2 or
//! with compatible gradient printing), pattern fills as their tiles, freeform gradients and placed
//! images as images, type as glyph outlines, spot colours as Separation colour spaces and
//! overprints when preserved. RGB colours are written as CMYK in CMYK documents and, with
//! [`EpsOptions::cmyk`], in RGB ones.
//!
//! PostScript has no transparency: callers flatten it first. What is left (opacity, blending
//! modes, opacity masks, raster effects) is written opaque, and each such loss comes back as a
//! warning.
//!
//! The file can carry a TIFF preview ([`Preview`]) behind a binary header, a PNG thumbnail and the
//! native document, both in comments that PostScript interpreters skip ([`native`],
//! [`thumbnail`] read them back).
//!
//! [`import`] reads EPS and PostScript files back: the native document when the file carries one
//! is [`native`]'s job; other files are run through a small PostScript interpreter, or come in as
//! their TIFF preview. The reader is `vectorcraft-eps-read`, whose functions this crate exports again,
//! with the modules both halves use: `ps` (numbers, strings, paths and data encodings), `tiff` (the
//! TIFF preview), `ai_ops` (the path and line style operators of both `.ai` writers), `ai_graph`
//! (the records of a live graph those two write around its group) and `gradient_key` (the key those
//! two find gradient definitions by).
//!
//! - `scene`: the document walk that writes the page.
//! - `print`: print jobs as PostScript files ([`print()`]), their pages drawn by `scene`.
//! - `ppd`: PostScript Printer Description files ([`parse_ppd`]): page sizes and imageable areas.
//! - `ppd_names`: the names in those files, read in the encoding the file states.
//! - `legacy_ai`: legacy `.ai` files of version 7 ([`export_legacy_ai`]), with their layers and groups.
//! - `ai_editing`: the editing copy of the art a PDF-compatible `.ai` file carries
//!   ([`export_ai_editing`], [`ai_private_data`]).
//! - `gradient_midpoints`: the midpoints of the gradients those two write.
//! - [`dcs`]: DCS files, an EPS file with one program per printing plate, read for placing.
#![doc(test(attr(deny(unsafe_code))))]

mod ai_editing;
#[cfg(test)]
mod brush_samples;
mod colorants;
mod gradient_midpoints;
mod legacy_ai;
pub mod mojikumi_file;
mod object_data;
mod ppd;
mod ppd_names;
mod print;
mod scene;

/// The reader's module, without the function of the same name.
mod import {
    pub(crate) use vectorcraft_eps_read::import::*;
}
use vectorcraft_eps_read::{BEGIN_DATA, END_DATA, NATIVE, THUMBNAIL, ai_graph, ai_ops, dos_eps, gradient_key, latin, ps, symbol_guides, tiff};

pub use ai_editing::{
    AiEditingOptions, AiEditingOutput, AiVersion, CREATOR_VERSION, EpsEditingData, eps_editing_data, export_ai_editing,
    private_data as ai_private_data,
};
pub use legacy_ai::{
    HIDDEN, HiddenObjects, LIVE as LEGACY_AI_LIVE, LegacyAiOptions, LegacyAiOutput, can_copy_legacy_paths, export_legacy_ai, keep_hidden_in,
    keep_hidden_members, writes_image_mask,
};
pub use ppd::{MAX_PPD_BYTES, Ppd, PpdPageSize, parse_ppd};
pub use print::{DataFormat, DeviceInk, PrintFonts, PrintJob, PrintPage, print, print_preparing};
/// The reader's function, without its module of the same name.
pub use vectorcraft_eps_read::import::import;
pub use vectorcraft_eps_read::{
    AiLayers, DOS_HEADER, DOS_MAGIC, EpsFile, Imported, LINKED_PAGE_PICTURES, LINKED_PLACEHOLDERS, LINKED_PREVIEWS, NameEncoding,
    PLACED_COPIES_LEFT_OUT, POSTSCRIPT_ERRORS, PageFonts, Raster, ReadError, STYLES_UNREAD, Sections, UNKNOWN_OPERATORS, UNKNOWN_PART, UNREAD_KINDS,
    ai_alone, ai_alone_decoded, ai_alone_decoded_with_fonts, ai_alone_on_page, ai_alone_on_page_decoded, ai_alone_with, ai_layers_alone,
    ai_layers_alone_decoded, ai_layers_alone_decoded_with_fonts, ai_named_artboard, ai_opened_artboard, ai_opened_artboard_decoded,
    ai_pdf_part_again, dcs, decode_ai_private, family_style, has_editable_eps_data, has_native, holds_sized_type, import_ai, import_file,
    import_names, import_trusting, import_with, is_eps, is_graphic_style_tile_loss, is_loss, is_page_picture, layered_ai, layered_ai_from,
    layered_ai_with_mismatch, metafile_preview, native, page, page_picture_key, page_widths_note, recover_ai_page_sizes, sections, thumbnail,
};
#[cfg(any(test, feature = "work-count"))]
pub use vectorcraft_eps_read::{ai_decodes, blend_work, included_eps_reads, with_ai_decode_limits};

use craft_geom::{Point, Rect};
use vectorcraft_doc::Document;

/// The PostScript language level the file needs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Gradients as stepped fills, images run-length encoded, image transparency written white.
    Two,
    /// Smooth shadings, Flate-compressed images, transparent image pixels masked out.
    #[default]
    Three,
}

impl Level {
    pub const ALL: [Self; 2] = [Self::Two, Self::Three];

    /// The `level` param value.
    pub fn id(self) -> &'static str {
        match self {
            Self::Two => "2",
            Self::Three => "3",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Two => "Language Level 2",
            Self::Three => "Language Level 3",
        }
    }

    /// A level by id (`2`, `3`, `level2`, `LanguageLevel 3`), any case.
    pub fn from_id(s: &str) -> Option<Self> {
        let digits: String = s.chars().filter(char::is_ascii_digit).collect();
        Self::ALL.into_iter().find(|l| l.id() == digits)
    }
}

/// The preview other apps show for the file: none, or a TIFF image behind a binary header.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Preview {
    None,
    /// One bit per pixel: black where the art is darker than mid-grey.
    TiffBlackWhite,
    /// 8 bits per channel, on white or with transparency ([`EpsOptions::transparent_preview`]).
    #[default]
    TiffColor,
}

impl Preview {
    pub const ALL: [Self; 3] = [Self::None, Self::TiffBlackWhite, Self::TiffColor];

    /// The `preview` param value.
    pub fn id(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::TiffBlackWhite => "tiffBw",
            Self::TiffColor => "tiffColor",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::TiffBlackWhite => "TIFF (Black & White)",
            Self::TiffColor => "TIFF (8-bit Color)",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| s.trim().eq_ignore_ascii_case(p.id()))
    }
}

/// What happens to overprinting fills and strokes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Overprint {
    /// They overprint on press (`setoverprint`).
    #[default]
    Preserve,
    /// They knock out like any other art.
    Discard,
}

impl Overprint {
    pub const ALL: [Self; 2] = [Self::Preserve, Self::Discard];

    /// The `overprints` param value.
    pub fn id(self) -> &'static str {
        match self {
            Self::Preserve => "preserve",
            Self::Discard => "discard",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Preserve => "Preserve",
            Self::Discard => "Discard",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|o| s.trim().eq_ignore_ascii_case(o.id()))
    }
}

/// The EPS export settings.
#[derive(Clone, Debug, Default)]
pub struct EpsOptions {
    pub level: Level,
    pub preview: Preview,
    /// A colour preview keeps the art's transparency (else it is on white).
    pub transparent_preview: bool,
    pub overprint: Overprint,
    /// Write RGB colours as CMYK (CMYK documents always are).
    pub cmyk: bool,
    /// Gradients as stepped fills at Level 3 too (for devices without smooth shading).
    pub compatible_gradients: bool,
    /// The area of the document the bounding box covers (document space, y down).
    pub region: Rect,
    /// The document point PostScript's origin is at (y up from it).
    pub origin: Point,
    /// `%%Title`.
    pub title: String,
    /// `%%CreationDate` as Unix seconds (UTC); `None`: left out.
    pub created: Option<i64>,
    /// The native document the file carries, for reopening it as it was.
    pub native: Option<Vec<u8>>,
    /// The optional editing copy for other applications.
    pub editing: Option<EpsEditingData>,
}

/// A written file.
#[derive(Clone, Debug, Default)]
pub struct EpsOutput {
    pub bytes: Vec<u8>,
    /// What was approximated or left out.
    pub warnings: Vec<String>,
    /// Notes on the options: the preview or thumbnail asked for that was left out.
    pub setting_notes: Vec<String>,
}

/// The `%%BoundingBox` of `region` with PostScript's origin at document point `origin`: whole
/// points enclosing it, y up (`[llx, lly, urx, ury]`).
pub fn bounding_box(region: Rect, origin: Point) -> [i64; 4] {
    let [x0, y0, x1, y1] = hires_box(region, origin);
    [x0.floor() as i64, y0.floor() as i64, x1.ceil() as i64, y1.ceil() as i64]
}

/// The `%%HiResBoundingBox` of `region` (see [`bounding_box`]).
fn hires_box(region: Rect, origin: Point) -> [f64; 4] {
    let r = region.abs();
    [r.x0 - origin.x, origin.y - r.y1, r.x1 - origin.x, origin.y - r.y0]
}

/// The document rect a preview must show: the whole-point [`bounding_box`], which it covers.
pub fn preview_rect(region: Rect, origin: Point) -> Rect {
    let [x0, y0, x1, y1] = bounding_box(region, origin).map(|v| v as f64);
    Rect::new(origin.x + x0, origin.y - y1, origin.x + x1, origin.y - y0)
}

/// Write `doc` as EPS with `opts`. `preview` is the art of [`preview_rect`] when
/// [`EpsOptions::preview`] asks for one, and `thumbnail` a small image of it to embed. Live
/// geometry effects are applied first; template layers, guides and hidden objects are left out.
pub fn export(doc: &Document, opts: &EpsOptions, preview: Option<&Raster>, thumbnail: Option<&Raster>) -> Result<EpsOutput, String> {
    use vectorcraft_effects::stroke::{STROKE_OUTLINE_LOBES, with_lobe_fallback};

    let _profiles = vectorcraft_render::keep_cmyk_profiles();
    let (out, fallback) = with_lobe_fallback(|| export_inner(doc, opts, preview, thumbnail));
    let mut out = out?;
    if fallback {
        out.warnings.push(STROKE_OUTLINE_LOBES.into());
    }
    Ok(out)
}

/// Bake the live effects and write the EPS and its previews.
fn export_inner(doc: &Document, opts: &EpsOptions, preview: Option<&Raster>, thumbnail: Option<&Raster>) -> Result<EpsOutput, String> {
    let r = opts.region;
    if ![r.x0, r.y0, r.x1, r.y1, opts.origin.x, opts.origin.y].iter().all(|v| v.is_finite()) {
        return Err("the export region is not finite".into());
    }
    // Type in the document's composite fonts is drawn in them, whether or not an app has the document open.
    let _lent = vectorcraft_text::FontDb::global().lend_composite_fonts(&doc.composite_fonts);
    // The page holds pattern tiles, and leaves opacity masks out.
    let layers = vectorcraft_effects::WrittenLayers { non_printing: true, tiles: true, ..Default::default() };
    let drawn = doc.with_open_fills_hidden();
    let doc: &Document = &drawn;
    let baked = vectorcraft_doc::symbol_overrides::with_source_inks(|| {
        vectorcraft_effects::bake_document_placing_symbols(&vectorcraft_brush::with_placed_brushes(doc), true, layers)
    });
    let doc = baked.as_ref().unwrap_or(doc);
    let page = scene::Scene::new(doc, opts).run();
    let mut setting_notes = vec![];
    let thumb = thumbnail.and_then(|t| match tiff::png(t) {
        Ok(png) => Some(png),
        Err(e) => {
            setting_notes.push(format!("the thumbnail was left out: {e}"));
            None
        }
    });
    let ps = document(opts, &page.setup, &page.body, &page.custom, thumb.as_deref());
    let bytes = match (opts.preview, preview) {
        (Preview::None, _) => ps.into_bytes(),
        (_, None) => {
            setting_notes.push("the preview was left out: nothing was rendered for it".into());
            ps.into_bytes()
        }
        (kind, Some(img)) => {
            let tiff = tiff::encode(img, kind == Preview::TiffBlackWhite, opts.transparent_preview && kind == Preview::TiffColor)?;
            dos_eps(ps.as_bytes(), &tiff)?
        }
    };
    let mut warnings = page.warnings;
    warnings.extend(colorants::shortened_warnings(&page.shortened));
    Ok(EpsOutput { bytes, warnings, setting_notes })
}

/// The DSC comments every file of ours has after its version line: creator, title, date,
/// language level, data, and the spot colours `custom` with their CMYK equivalents. Every line is at
/// most 255 characters: a longer title is cut, and the names of `custom` are within
/// [`NameLimit::POSTSCRIPT`](vectorcraft_doc::ink_names::NameLimit::POSTSCRIPT).
pub(crate) fn comments(s: &mut String, title: &str, created: Option<i64>, level: Level, custom: &[(String, [f32; 4])]) {
    use std::fmt::Write;
    let _ = writeln!(s, "%%Creator: VectorCraft {}", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(s, "{}", ps::comment("%%Title: ", title));
    if let Some(t) = created {
        let [y, mo, d, h, mi, se] = vectorcraft_doc::metadata::civil(t);
        let _ = writeln!(s, "%%CreationDate: ({y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{se:02} UTC)");
    }
    let _ = writeln!(s, "%%LanguageLevel: {}", level.id());
    s.push_str("%%DocumentData: Clean7Bit\n");
    // Each `%%+` line continues the comment right above it.
    for (i, (name, _)) in custom.iter().enumerate() {
        let _ = writeln!(s, "{}{}", if i == 0 { "%%DocumentCustomColors: " } else { "%%+ " }, ps::string(name));
    }
    for (i, (name, cmyk)) in custom.iter().enumerate() {
        let [c, m, y, k] = cmyk.map(|v| ps::num(f64::from(v)));
        let _ = writeln!(s, "{}{c} {m} {y} {k} {}", if i == 0 { "%%CMYKCustomColor: " } else { "%%+ " }, ps::string(name));
    }
}

/// The PostScript program: header comments, thumbnail, prolog, setup, the page and the trailer
/// with the native document.
fn document(o: &EpsOptions, setup: &str, body: &str, custom: &[(String, [f32; 4])], thumb: Option<&[u8]>) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(body.len() + setup.len() + 4096);
    let bb = bounding_box(o.region, o.origin);
    let hi = hires_box(o.region, o.origin);
    s.push_str("%!PS-Adobe-3.0 EPSF-3.0\n"); // brand-ok: the DSC version line every EPS file starts with
    comments(&mut s, &o.title, o.created, o.level, custom);
    let _ = writeln!(s, "%%BoundingBox: {} {} {} {}", bb[0], bb[1], bb[2], bb[3]);
    let _ = writeln!(s, "%%HiResBoundingBox: {} {} {} {}", ps::num(hi[0]), ps::num(hi[1]), ps::num(hi[2]), ps::num(hi[3]));
    s.push_str("%%Pages: 1\n");
    if o.editing.is_some() {
        let _ = writeln!(s, "%%AI8_CreatorVersion: {CREATOR_VERSION}\n%AI9_PrintingDataBegin");
    }
    s.push_str("%%EndComments\n");
    if let Some(png) = thumb {
        data_section(&mut s, THUMBNAIL, png);
    }
    s.push_str("%%BeginProlog\n");
    s.push_str(ps::PROLOG);
    s.push_str("%%EndProlog\n%%BeginSetup\n");
    if !setup.is_empty() {
        s.push_str("VCdict begin\n");
        s.push_str(setup);
        s.push_str("end\n");
    }
    s.push_str("%%EndSetup\n%%Page: 1 1\nVCdict begin\nq\n");
    // Document space (y down) onto the page (y up from the origin).
    let _ = writeln!(s, "[1 0 0 -1 {} {}] cm", ps::num(-o.origin.x), ps::num(o.origin.y));
    s.push_str(body);
    s.push_str("Q\nend\nshowpage\n%%PageTrailer\n%%Trailer\n");
    let mut s = ps::fold_lines(s);
    if let Some(native) = o.native.as_deref() {
        data_section(&mut s, NATIVE, &ps::deflate(native));
    }
    s.push_str("%%EOF\n");
    if let Some(editing) = &o.editing {
        s.push_str("%AI9_PrintingDataEnd\n");
        s.push_str(&editing.0);
    }
    s
}

/// A data section of comment lines carrying `bytes` (see [`BEGIN_DATA`]).
fn data_section(s: &mut String, name: &str, bytes: &[u8]) {
    s.push_str(BEGIN_DATA);
    s.push_str(name);
    s.push('\n');
    for line in ps::ascii85(bytes).lines() {
        s.push_str("% ");
        s.push_str(line);
        s.push('\n');
    }
    s.push_str(END_DATA);
    s.push('\n');
}

#[cfg(test)]
mod tests;
