use crate::cmd::{bad, fileio};
use crate::font_export::{Features, GlyphMetrics, KEY, artboard_to_font};
use craft_geom::{Affine, BezPath, PathData, Rect, Shape};
use serde_json::{Value, json};
use skrifa::{
    FontRef, GlyphId, MetadataProvider,
    instance::{LocationRef, Size},
    outline::{DrawSettings, OutlinePen},
    raw::{
        TableProvider,
        tables::{
            glyf::{CompositeGlyphFlags, Glyph},
            loca::LocaGlyph,
        },
    },
};
use std::collections::BTreeMap;
use vectorcraft_doc::{Appearance, Document, Node};

#[cfg(any(not(target_arch = "wasm32"), feature = "material-archives"))]
mod source;
#[cfg(all(target_arch = "wasm32", not(feature = "material-archives")))]
#[path = "font_import/source_unavailable.rs"]
mod source;
mod woff2;

pub const MAX_FONT_IMPORT_BYTES: usize = 32 * 1024 * 1024;
/// The most characters and named glyphs in one import.
pub const MAX_IMPORT_GLYPHS: usize = 256;
/// The most characters of a UFO source that its coverage lists, as for the other fonts.
const MAX_LISTED_CHARACTERS: usize = 131_072;
/// The most path elements of one imported outline.
const MAX_OUTLINE_ELEMENTS: usize = 32_000;
/// The most path elements of all outlines in one import.
const MAX_IMPORT_ELEMENTS: usize = 150_000;
const CMD: &str = "document.importFontOutlines";
const LIST_CMD: &str = "document.fontCollectionFaces";
const COVERAGE_CMD: &str = "document.fontFileCoverage";
const STANDALONE: &str = "Choose a standalone TTF, OTF, WOFF, or WOFF2 font.";
const NO_FACE: &str = "The font file has no face at that index.";

/// An immutable, bounded font selected for browsing its physical faces, nominal mappings and named glyphs.
/// Browsing uses the contents that were read once. An inline outline import uses the same bytes.
#[derive(Clone)]
pub struct FontOutlineBrowse {
    name: String,
    bytes: std::sync::Arc<Vec<u8>>,
    faces: Option<std::sync::Arc<Vec<craft_font_store::FontCollectionFace>>>,
    /// The parsed UFO source, when the font is one.
    source: Option<std::sync::Arc<source::ReadSource>>,
    /// Where a UFO source was read from. An import reads it there again. A folder has no `bytes`.
    source_path: Option<String>,
}

impl std::fmt::Debug for FontOutlineBrowse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontOutlineBrowse").field("name", &self.name).field("size", &self.bytes.len()).finish_non_exhaustive()
    }
}

/// Nominal mappings available for browsing, before outline validation at import.
#[derive(Clone)]
pub struct FontOutlineCoverage {
    pub characters: std::sync::Arc<Vec<char>>,
    /// The names of the glyphs without a character. Only a UFO source lists them.
    pub glyphs: std::sync::Arc<Vec<String>>,
    pub partial: bool,
}

impl std::fmt::Debug for FontOutlineCoverage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontOutlineCoverage")
            .field("characters", &self.characters.len())
            .field("glyphs", &self.glyphs.len())
            .field("partial", &self.partial)
            .finish()
    }
}

impl FontOutlineBrowse {
    /// Read a picked font with the same limit and file-or-inline input accepted by outline import.
    pub fn read(params: &Value) -> crate::Result<Self> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .or_else(|| {
                params.get("path").and_then(Value::as_str).and_then(|path| std::path::Path::new(path).file_name()).and_then(|name| name.to_str())
            })
            .unwrap_or("Font")
            .to_owned();
        if let Some(path) = source::folder(params) {
            let source = source::read_folder(path).map_err(|error| bad(COVERAGE_CMD, error))?;
            let source = Some(std::sync::Arc::new(source));
            return Ok(Self { name, bytes: Default::default(), faces: None, source, source_path: Some(path.to_owned()) });
        }
        let mut font = Self::from_captured(name, read_input(COVERAGE_CMD, params)?)?;
        if font.source.is_some() {
            font.source_path = params.get("path").and_then(Value::as_str).map(str::to_owned);
        }
        Ok(font)
    }

    /// Adopt bytes that the browser picker already read. Keep one snapshot without an inline encoding.
    pub fn from_captured(name: String, bytes: Vec<u8>) -> crate::Result<Self> {
        if name.trim().is_empty() {
            return Err(bad(COVERAGE_CMD, "Choose a font file."));
        }
        if bytes.len() > MAX_FONT_IMPORT_BYTES {
            return Err(bad(COVERAGE_CMD, "Choose a font file of at most 32 MiB."));
        }
        if bytes.starts_with(b"wOF2") && bytes.get(4..8) == Some(&b"ttcf"[..]) {
            return Err(bad(COVERAGE_CMD, STANDALONE));
        }
        let faces = bytes
            .starts_with(b"ttcf")
            .then(|| craft_font_store::list_collection_faces(&bytes))
            .transpose()
            .map_err(|e| bad(COVERAGE_CMD, e.to_string()))?;
        let source = source::from_archive(&bytes).transpose().map_err(|error| bad(COVERAGE_CMD, error))?.map(std::sync::Arc::new);
        Ok(Self { name, bytes: std::sync::Arc::new(bytes), faces: faces.map(std::sync::Arc::new), source, source_path: None })
    }

    /// Whether the font is an editable UFO source.
    pub fn is_source(&self) -> bool {
        self.source.is_some()
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn faces(&self) -> Option<&[craft_font_store::FontCollectionFace]> {
        self.faces.as_ref().map(|faces| faces.as_slice())
    }

    /// The same collection identity that the existing native face chooser verifies at import.
    pub fn collection_sha256(&self) -> Option<String> {
        self.faces.as_ref().map(|_| craft_font_store::sha256_hex(&self.bytes))
    }

    /// The mapped characters of a face, and the glyphs without a character of a UFO source.
    pub fn coverage(&self, face_index: u32) -> crate::Result<FontOutlineCoverage> {
        if self.faces.as_ref().is_some_and(|faces| faces.get(face_index as usize).is_none_or(|face| face.sfnt_format.is_none())) {
            return Err(bad(COVERAGE_CMD, "Choose a supported face from the font collection."));
        }
        if let Some(source) = &self.source {
            if face_index != 0 {
                return Err(bad(COVERAGE_CMD, NO_FACE));
            }
            let (characters, partial) = source::characters(&source.font, MAX_LISTED_CHARACTERS);
            return Ok(FontOutlineCoverage {
                characters: std::sync::Arc::new(characters),
                glyphs: std::sync::Arc::new(source::unencoded(&source.font)),
                partial,
            });
        }
        let coverage = craft_font_store::font_character_coverage(&self.bytes, face_index, MAX_FONT_IMPORT_BYTES)
            .map_err(|error| bad(COVERAGE_CMD, error.to_string()))?;
        Ok(FontOutlineCoverage {
            characters: std::sync::Arc::new(coverage.mappings.into_iter().map(|mapping| mapping.character).collect()),
            glyphs: Default::default(),
            partial: coverage.coverage_partial,
        })
    }

    /// Encode the captured bytes only when the user is ready to import selected outlines. A UFO source from a path is
    /// read there again. `glyphs` names the glyphs without a character.
    pub fn import_params(&self, face_index: u32, characters: &str, glyphs: &[String]) -> serde_json::Map<String, Value> {
        let mut params = match (&self.source_path, &self.source) {
            (Some(path), Some(source)) => serde_json::Map::from_iter([("path".into(), json!(path)), ("sourceSha256".into(), json!(source.sha256))]),
            _ => serde_json::Map::from_iter([
                ("name".into(), json!(self.name)),
                ("dataBase64".into(), json!(vectorcraft_format::base64_encode(&self.bytes))),
            ]),
        };
        params.insert("characters".into(), json!(characters));
        if !glyphs.is_empty() {
            params.insert("glyphs".into(), json!(glyphs));
        }
        if self.faces.is_some() {
            params.insert("faceIndex".into(), json!(face_index));
        }
        params
    }
}

/// List a file's nominal coverage without creating a drawing or installing fonts.
pub(crate) fn coverage_query(_: &mut crate::Session, params: &Value) -> crate::Result<Value> {
    let fields = params.as_object().ok_or_else(|| bad(COVERAGE_CMD, "Specify the font file."))?;
    if fields.keys().any(|key| !matches!(key.as_str(), "path" | "name" | "dataBase64" | "faceIndex")) {
        return Err(bad(COVERAGE_CMD, "Unknown font file option."));
    }
    let browse = FontOutlineBrowse::read(params)?;
    let index = params
        .get("faceIndex")
        .map(|value| {
            value.as_u64().and_then(|index| u32::try_from(index).ok()).ok_or_else(|| bad(COVERAGE_CMD, "Choose a nonnegative font face index."))
        })
        .transpose()?;
    if browse.faces().is_some() && index.is_none() {
        return Err(bad(COVERAGE_CMD, "Choose a face from the font collection."));
    }
    let index = index.unwrap_or(0);
    let coverage = browse.coverage(index)?;
    let mut result = json!({
        "faceIndex": index,
        "characters": coverage.characters.iter().collect::<String>(),
        "glyphs": coverage.glyphs.as_slice(),
        "coveragePartial": coverage.partial,
    });
    if let Some(source) = &browse.source {
        result["sourceSha256"] = json!(source.sha256);
    }
    Ok(result)
}

#[derive(Default)]
struct Outline {
    path: BezPath,
    truncated: bool,
}

impl Outline {
    fn accept(&mut self) -> bool {
        self.truncated |= self.path.elements().len() >= MAX_OUTLINE_ELEMENTS;
        !self.truncated
    }
}

impl OutlinePen for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        if self.accept() {
            self.path.move_to((f64::from(x), f64::from(y)));
        }
    }

    fn line_to(&mut self, x: f32, y: f32) {
        if self.accept() {
            self.path.line_to((f64::from(x), f64::from(y)));
        }
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        if self.accept() {
            self.path.quad_to((f64::from(x1), f64::from(y1)), (f64::from(x), f64::from(y)));
        }
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        if self.accept() {
            self.path.curve_to((f64::from(x1), f64::from(y1)), (f64::from(x2), f64::from(y2)), (f64::from(x), f64::from(y)));
        }
    }

    fn close(&mut self) {
        if self.accept() {
            self.path.close_path();
        }
    }
}

/// Checks that an import can draw `ch`, which `repeated` tells it already has.
fn check_character(ch: char, repeated: bool) -> Result<(), String> {
    if ch.is_whitespace() || ch.is_control() || matches!(ch, '\u{fffe}' | '\u{ffff}') || repeated {
        return Err(format!("Enter distinct characters with visible outlines.\nU+{:04X}", u32::from(ch)));
    }
    Ok(())
}

/// The contours of `outline` that enclose an area, and whether others were left out.
fn visible_contours(outline: &BezPath) -> (BezPath, bool) {
    let mut path = BezPath::new();
    let mut removed = false;
    for contour in outline.subpaths() {
        if contour.bounding_box().is_zero_area() {
            removed = true;
        } else {
            path.extend(contour.iter().copied());
        }
    }
    (path, removed)
}

/// The part of the family name `name` that Create Font can store.
fn family_name(name: &str) -> String {
    let family: String = name.chars().filter(|ch| ch.is_ascii_alphanumeric() || *ch == ' ' || *ch == '-').take(48).collect();
    let family = family.trim();
    if family.is_empty() { "Imported Font".into() } else { family.to_owned() }
}

/// The baseline nearest to `ascender` that keeps the center of every outline on its artboard. `centers` are heights in a
/// font of 1,000 units per em.
fn common_baseline(centers: impl Iterator<Item = f64>, ascender: f64) -> Result<u16, String> {
    let (low, high) = centers.fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), center| (low.min(center), high.max(center)));
    let least = (high + 0.001).ceil().max(0.);
    let most = (1000. + low - 0.001).floor().min(1000.);
    if least > most {
        return Err("Import a smaller character set with a common baseline.".into());
    }
    Ok(ascender.round().clamp(least, most) as u16)
}

/// A new drawing with rows of glyph artboards, 1,000 units high.
struct GlyphSheet {
    doc: Document,
    template: vectorcraft_doc::Artboard,
    layer: vectorcraft_doc::NodeId,
    baseline: u16,
    row_height: f64,
    /// Where the next artboard goes.
    next: craft_geom::Point,
}

impl GlyphSheet {
    /// A drawing for outlines that are `height` units high together.
    fn new(baseline: u16, height: f64) -> Result<Self, String> {
        let mut doc = Document::new(600., 1000.);
        let template = doc.artboards.pop().ok_or("The drawing has no artboard.")?;
        let layer = doc.layers.first().ok_or("The drawing has no layer.")?.id;
        Ok(Self { doc, template, layer, baseline, row_height: height.max(1000.) + 40., next: craft_geom::Point::ZERO })
    }

    /// Adds an artboard. `left` and `right` are how far its outline reaches past its sides.
    fn board(&mut self, name: String, width: f64, left: f64, right: f64) -> Rect {
        let index = self.doc.artboards.len();
        if index.is_multiple_of(16) && index > 0 {
            self.next = craft_geom::Point::new(0., self.next.y + self.row_height);
        }
        let x = self.next.x + left;
        let mut board = self.template.clone();
        board.id = (index + 1) as u32;
        board.name = name;
        board.rect = Rect::new(x, self.next.y, x + width, self.next.y + 1000.);
        let rect = board.rect;
        self.doc.artboards.push(board);
        self.next.x = x + width + right + 40.;
        rect
    }

    /// Places an outline in font units on the artboard at `rect`, moved `shift` units sideways.
    #[cfg(any(not(target_arch = "wasm32"), feature = "material-archives"))]
    fn font_to_artboard(&self, rect: Rect, shift: f64) -> Affine {
        Affine::new([1., 0., 0., -1., rect.x0 + shift, rect.y0 + f64::from(self.baseline)])
    }

    /// Draws `path` on the artboard at `rect`. Returns the outline that an export reads there.
    fn draw(&mut self, rect: Rect, path: BezPath) -> Result<BezPath, String> {
        let extent = rect.union(path.control_box());
        if [extent.x0, extent.x1, extent.y0, extent.y1].into_iter().any(|edge| !edge.is_finite() || edge.abs() > vectorcraft_doc::MAX_COORD) {
            return Err("Import fewer glyphs to keep the drawing within the canvas limits.".into());
        }
        let path = PathData::from_bezpath(&path);
        let drawn = artboard_to_font(rect, self.baseline, 1000. / rect.height()) * path.to_bezpath();
        let fill = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
        let appearance = Appearance::basic(fill, vectorcraft_color::Paint::None, 0.);
        let node = Node::path(self.doc.alloc_id(), path, appearance);
        let index = self.doc.children(Some(self.layer)).map_or(0, Vec::len);
        self.doc.insert(Some(self.layer), index, node).map_err(|e| e.to_string())?;
        Ok(drawn)
    }
}

fn import_face(bytes: &[u8], characters: &str, face_index: Option<u32>) -> Result<Document, String> {
    let decoded = bytes.starts_with(b"wOFF").then(|| craft_font_store::decode_woff(bytes, MAX_FONT_IMPORT_BYTES)).transpose().map_err(|error| {
        if error == craft_font_store::WoffDecodeError::TooLarge {
            "Choose a WOFF font that expands to at most 32 MiB.".into()
        } else {
            error.to_string()
        }
    })?;
    let decoded = match decoded {
        None if bytes.starts_with(b"wOF2") => Some(woff2::decode(bytes, MAX_FONT_IMPORT_BYTES)?),
        decoded => decoded,
    };
    let bytes = decoded.as_deref().unwrap_or(bytes);
    let index = match bytes.get(..4) {
        Some(b"ttcf") => {
            let index = face_index.ok_or("Choose a face from the font collection.")?;
            // Direct imports and the face chooser accept the same bounded collection directories.
            let faces = craft_font_store::list_collection_faces(bytes).map_err(|error| error.to_string())?;
            let face = faces.get(index as usize).ok_or(NO_FACE)?;
            if face.sfnt_format.is_none() {
                return Err("The selected face has no supported TrueType or OpenType outlines.".into());
            }
            index
        }
        Some(b"OTTO" | b"\0\x01\0\0" | b"true") if face_index.unwrap_or(0) == 0 => 0,
        Some(b"OTTO" | b"\0\x01\0\0" | b"true") => return Err(NO_FACE.into()),
        _ => return Err(STANDALONE.into()),
    };
    let face = ttf_parser::Face::parse(bytes, index).map_err(|e| e.to_string())?;
    let font = FontRef::from_index(bytes, index).map_err(|_| "Choose a readable font face.")?;
    let true_type_bearings = font.table_directory().sfnt_version() != 0x4f54_544f;
    let outlines = font.outline_glyphs();
    let glyf_tables = font.loca(None).ok().zip(font.glyf().ok());
    let family = face
        .names()
        .into_iter()
        .find(|record| record.name_id == ttf_parser::name_id::FAMILY && record.is_unicode())
        .and_then(|record| record.to_string())
        .unwrap_or_default();
    let family = family_name(&family);
    let mut glyphs = Vec::new();
    let mut metrics = BTreeMap::new();
    let mut upper = 0.0_f64;
    let mut lower = 0.0_f64;
    let mut elements = 0;
    for ch in characters.chars() {
        vectorcraft_doc::cancel::check().map_err(|e| e.to_string())?;
        check_character(ch, metrics.contains_key(&ch))?;
        let id = face.glyph_index(ch).ok_or_else(|| format!("The font does not map this character.\n{ch}"))?;
        let glyph_id = GlyphId::new(u32::from(id.0));
        let mut outline = Outline::default();
        let adjusted = outlines
            .get(glyph_id)
            .ok_or_else(|| format!("The font has no outline for this character.\n{ch}"))?
            .draw(DrawSettings::unhinted(Size::unscaled(), LocationRef::default()), &mut outline)
            .map_err(|_| format!("The font outline could not be read.\n{ch}"))?;
        elements += outline.path.elements().len();
        if outline.truncated || elements > MAX_IMPORT_ELEMENTS {
            return Err("Import fewer or simpler glyphs.".into());
        }
        let (path, removed_contour) = visible_contours(&outline.path);
        let bounds = path.bounding_box();
        if !bounds.is_finite() || bounds.is_zero_area() || !crate::font_design::has_fill(&path)? {
            return Err(format!("The font has no outline for this character.\n{ch}"));
        }
        upper = upper.max(bounds.y1);
        lower = lower.min(bounds.y0);
        let table = face.tables().hmtx.ok_or("The font has no horizontal metrics.")?;
        let raw_advance = table.advance(id).ok_or("The font has no horizontal advance.")?;
        let raw_bearing = table.side_bearing(id).ok_or("The font has no horizontal side bearing.")?;
        let inherits_metrics = glyf_tables
            .as_ref()
            .and_then(|(loca, glyf)| loca.get(glyph_id, glyf))
            .is_some_and(|entry| {
                matches!(entry, LocaGlyph::Glyph(Glyph::Composite(composite)) if composite.components().any(|component| component.flags.contains(CompositeGlyphFlags::USE_MY_METRICS)))
            });
        let (advance, bearing) = if inherits_metrics {
            (adjusted.advance_width.map_or_else(|| f64::from(raw_advance), f64::from), path.control_box().x0)
        } else {
            // Keep the retained ink at its original position if a removed point set the left edge.
            let bearing_shift = if true_type_bearings && removed_contour { path.control_box().x0 - outline.path.control_box().x0 } else { 0. };
            (f64::from(raw_advance), f64::from(raw_bearing) + bearing_shift)
        };
        metrics.insert(ch, (advance, bearing));
        glyphs.push((ch, path, bounds));
    }
    let scale = 1000. / f64::from(face.units_per_em());
    let centers = glyphs.iter().map(|(_, _, bounds)| bounds.center().y * scale);
    let baseline = common_baseline(centers, f64::from(face.ascender()) * scale)?;
    let mut sheet = GlyphSheet::new(baseline, (upper - lower) * scale)?;
    let mut features = Features { true_type_bearings: Some(true_type_bearings), ..Features::default() };
    for (ch, mut path, bounds) in glyphs {
        let (advance, left) = metrics[&ch];
        let advance = (advance * scale).round();
        let left = (left * scale).round();
        let width = (bounds.width() * scale + 40.).max(80.);
        if !(0. ..=16000.).contains(&advance) || !(-16000. ..=16000.).contains(&left) || width > 16000. {
            return Err(format!("The imported glyph exceeds the editor's coordinate limit.\n{ch}"));
        }
        let rect = sheet.board(format!("U+{:04X}", u32::from(ch)), width, 0., 0.);
        path.apply_affine(Affine::new([scale, 0., 0., -scale, rect.x0 + 20. - bounds.x0 * scale, rect.y0 + f64::from(baseline)]));
        let normalized = sheet.draw(rect, path)?;
        let bearing = left as i16;
        let positioned = if true_type_bearings {
            crate::font_design::outline(&normalized).and_then(|glyph| {
                let offset = crate::font_design::bearing_translation(&glyph, bearing);
                crate::font_design::translate_glyph(glyph, offset).map(|_| ())
            })
        } else {
            crate::font_formats::cubic_bounds(&normalized).and_then(|bounds| {
                let offset = i32::from(bearing) - i32::from(bounds.x_min);
                crate::font_formats::cff_glyph(&normalized, advance as u16, offset).map(|_| ())
            })
        };
        positioned.map_err(|error| format!("The imported glyph cannot be exported with its original metrics.\n{ch} {error}"))?;
        features.glyph_metrics.insert(ch, GlyphMetrics { advance: advance as u16, left_bearing: left as i16 });
    }
    let mut doc = sheet.doc;
    doc.unknown.insert(KEY.into(), json!({"family": family, "baseline": baseline, "features": features}));
    Ok(doc)
}

pub(crate) fn command(session: &mut crate::Session, params: &Value) -> crate::Result<Value> {
    let fields = params.as_object().ok_or_else(|| bad(CMD, "Specify font import options."))?;
    if fields.keys().any(|key| {
        !matches!(key.as_str(), "path" | "name" | "dataBase64" | "characters" | "glyphs" | "faceIndex" | "collectionSha256" | "sourceSha256")
    }) {
        return Err(bad(CMD, "Unknown font import option."));
    }
    let glyphs = glyph_names(params)?;
    let characters = params.get("characters").map_or(Some(""), Value::as_str);
    let characters = characters
        .filter(|s| (1..=MAX_IMPORT_GLYPHS).contains(&(s.chars().take(MAX_IMPORT_GLYPHS + 1).count() + glyphs.len())))
        .ok_or_else(|| {
            bad(
                CMD,
                if glyphs.is_empty() { "Enter 1 to 256 characters to import." } else { "Choose 1 to 256 characters and named glyphs to import." },
            )
        })?;
    let face_index = params
        .get("faceIndex")
        .map(|value| value.as_u64().and_then(|index| u32::try_from(index).ok()).ok_or_else(|| bad(CMD, "Choose a nonnegative font face index.")))
        .transpose()?;
    let source_hash =
        params.get("sourceSha256").map(|value| value.as_str().ok_or_else(|| bad(CMD, "Supply the font source's SHA-256 as text."))).transpose()?;
    let (bytes, source) = match source::folder(params) {
        Some(path) => (Vec::new(), Some(source::read_folder(path))),
        None => {
            let bytes = read_input(CMD, params)?;
            let source = source::from_archive(&bytes);
            (bytes, source)
        }
    };
    if let Some(value) = params.get("collectionSha256") {
        let hash = value.as_str().ok_or_else(|| bad(CMD, "Supply the font collection's SHA-256."))?;
        if !bytes.starts_with(b"ttcf") || craft_font_store::sha256_hex(&bytes) != hash {
            return Err(bad(CMD, "The selected font collection changed. Choose it again."));
        }
    }
    let (doc, limitations) = match source {
        Some(_) if face_index.unwrap_or(0) != 0 => return Err(bad(CMD, NO_FACE)),
        Some(source) => {
            let source = source.map_err(|error| bad(CMD, error))?;
            if source_hash.is_some_and(|hash| hash != source.sha256.as_str()) {
                return Err(bad(CMD, "The selected font source changed. Choose it again."));
            }
            (source::import(&source.font, characters, &glyphs), source::LIMITATIONS)
        }
        None if source_hash.is_some() => return Err(bad(CMD, "Supply sourceSha256 only for a UFO font source.")),
        None if !glyphs.is_empty() => return Err(bad(CMD, "Choose glyphs by name only from a UFO font source.")),
        None => (
            import_face(&bytes, characters, face_index),
            "The drawing contains selected outlines and horizontal metrics. Import omits layout rules, color layers and variable axes.",
        ),
    };
    let doc = doc.map_err(|e| bad(CMD, e))?;
    let count = doc.artboards.len();
    let index = session.add_document(doc, None);
    if let Some(state) = session.active_mut() {
        state.mark_unsaved();
        if let Some(source) = params.get("path").and_then(Value::as_str) {
            state.imported_from = Some(source.to_owned());
            state.import_losses = vec![limitations.into()];
        }
    }
    Ok(json!({"index": index, "glyphs": count, "warning": limitations}))
}

/// The distinct names in the `glyphs` list of an import.
fn glyph_names(params: &Value) -> crate::Result<Vec<String>> {
    let Some(value) = params.get("glyphs") else { return Ok(Vec::new()) };
    let names = value.as_array().and_then(|names| names.iter().map(|name| name.as_str().map(str::to_owned)).collect::<Option<Vec<_>>>());
    names
        .filter(|names| names.iter().collect::<std::collections::BTreeSet<_>>().len() == names.len())
        .ok_or_else(|| bad(CMD, "Supply a list of distinct glyph names."))
}

/// A picker can ask whether the chosen file is a collection and list its faces before creating a drawing.
pub(crate) fn list_faces(_: &mut crate::Session, params: &Value) -> crate::Result<Value> {
    let fields = params.as_object().ok_or_else(|| bad(LIST_CMD, "Specify the font file."))?;
    if fields.keys().any(|key| !matches!(key.as_str(), "path" | "name" | "dataBase64")) {
        return Err(bad(LIST_CMD, "Unknown font file option."));
    }
    // Avoid reading every byte of a normal desktop font before the existing import command reads it.
    if let (Some(path), None, None) = (params.get("path").and_then(Value::as_str), params.get("name"), params.get("dataBase64")) {
        if path.trim().is_empty() {
            return Err(bad(LIST_CMD, "Choose a font file."));
        }
        if source::folder(params).is_some() {
            return Ok(json!({"collection":false}));
        }
        if !fileio::read_file_head(path, 4)?.starts_with(b"ttcf") {
            return Ok(json!({"collection":false}));
        }
    }
    let bytes = read_input(LIST_CMD, params)?;
    if !bytes.starts_with(b"ttcf") {
        return Ok(json!({"collection":false}));
    }
    let faces = craft_font_store::list_collection_faces(&bytes).map_err(|error| bad(LIST_CMD, error.to_string()))?;
    let faces: Vec<_> = faces
        .into_iter()
        .map(|face| {
            json!({
                "index":face.index, "family":face.family, "style":face.style, "namesPartial":face.names_partial,
                "format":face.sfnt_format.map(|format| format.extension())
            })
        })
        .collect();
    Ok(json!({"collection":true,"sha256":craft_font_store::sha256_hex(&bytes),"faces":faces}))
}

fn read_input(command: &str, params: &Value) -> crate::Result<Vec<u8>> {
    match (params.get("path"), params.get("name"), params.get("dataBase64")) {
        (Some(path), None, None) => {
            let path = path.as_str().filter(|s| !s.trim().is_empty()).ok_or_else(|| bad(command, "Choose a font file."))?;
            fileio::with_read_limit(MAX_FONT_IMPORT_BYTES, || fileio::read_file(path))
        }
        (None, Some(name), Some(data)) if name.as_str().is_some_and(|s| !s.trim().is_empty()) => {
            let encoded = data
                .as_str()
                .filter(|s| s.len() <= MAX_FONT_IMPORT_BYTES.div_ceil(3) * 4)
                .ok_or_else(|| bad(command, "Choose a font file of at most 32 MiB."))?;
            vectorcraft_format::base64_decode(encoded)
                .filter(|b| b.len() <= MAX_FONT_IMPORT_BYTES)
                .ok_or_else(|| bad(command, "Invalid font file data."))
        }
        _ => Err(bad(command, "Supply a path or a file name and its bytes.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font_export::{Letters, collect, export};

    fn import(bytes: &[u8], characters: &str) -> Result<Document, String> {
        import_face(bytes, characters, None)
    }

    #[test]
    fn coverage_rejects_woff2_collections_like_outline_import() {
        let bytes = b"wOF2ttcf";
        let result = FontOutlineBrowse::from_captured("Family.woff2".into(), bytes.to_vec());
        assert!(result.is_err());
        assert_eq!(import(bytes, "A").err().as_deref(), Some(STANDALONE));
    }

    #[test]
    fn browses_nominal_characters_in_the_selected_physical_face_before_import() -> Result<(), String> {
        let first = export(&Letters::from([('A', (Rect::new(0., 0., 220., 500.).to_path(0.1), 300))]), "First Face", "", "ttf")?;
        let second = export(&Letters::from([('B', (Rect::new(50., -100., 520., 700.).to_path(0.1), 650))]), "Second Face", "", "ttf")?;
        let packed = craft_font_store::encode_font_collection(&[&first, &second], MAX_FONT_IMPORT_BYTES).map_err(|error| error.to_string())?;
        let source = json!({"name":"Family.ttc", "dataBase64":vectorcraft_format::base64_encode(&packed)});
        let snapshot = FontOutlineBrowse::read(&source).map_err(|error| error.to_string())?;
        assert_eq!(snapshot.name(), "Family.ttc");
        assert_eq!(snapshot.faces().map(|faces| faces.len()), Some(2));
        let first_coverage = snapshot.coverage(0).map_err(|error| error.to_string())?;
        let second_coverage = snapshot.coverage(1).map_err(|error| error.to_string())?;
        assert!(first_coverage.characters.contains(&'A') && !first_coverage.characters.contains(&'B'));
        assert!(second_coverage.characters.contains(&'B') && !second_coverage.characters.contains(&'A'));
        assert!(snapshot.coverage(2).is_err());
        let mut session = crate::Session::new();
        let before = session.documents().len();
        assert!(session.execute(COVERAGE_CMD, &source).is_err());
        let mut selected = source.clone();
        selected["faceIndex"] = json!(1);
        let query = session.execute(COVERAGE_CMD, &selected).map_err(|error| error.to_string())?;
        assert_eq!(query["faceIndex"], 1);
        assert_eq!(query["characters"], second_coverage.characters.iter().collect::<String>());
        assert_eq!(session.documents().len(), before);
        let imported = session.execute(CMD, &snapshot.import_params(1, "B", &[]).into()).map_err(|error| error.to_string())?;
        assert_eq!(imported["glyphs"], 1);
        assert_eq!(session.documents().len(), before + 1);
        let standalone = json!({"name":"First.ttf", "dataBase64":vectorcraft_format::base64_encode(&first)});
        let single = FontOutlineBrowse::read(&standalone).map_err(|error| error.to_string())?;
        assert!(single.faces().is_none());
        let coverage = single.coverage(0).map_err(|error| error.to_string())?;
        assert!(coverage.characters.contains(&'A') && !coverage.characters.contains(&'B'));
        assert!(single.coverage(1).is_err());
        assert!(single.import_params(0, "A", &[]).get("faceIndex").is_none());
        Ok(())
    }

    #[test]
    fn imports_the_selected_collection_face_with_its_own_metrics_and_outlines() -> Result<(), String> {
        for format in ["ttf", "otf"] {
            let first = export(&Letters::from([('A', (Rect::new(30., 0., 220., 500.).to_path(0.1), 300))]), "First Face", "", format)?;
            let second = export(&Letters::from([('A', (Rect::new(50., -100., 520., 700.).to_path(0.1), 650))]), "Second Face", "", format)?;
            let packed = craft_font_store::encode_font_collection(&[&first, &second], MAX_FONT_IMPORT_BYTES).map_err(|error| error.to_string())?;
            let name = if format == "ttf" { "Family.ttc" } else { "Family.otc" };
            let data = vectorcraft_format::base64_encode(&packed);
            let mut session = crate::Session::new();
            let before = session.documents().len();
            let listed = session.execute(LIST_CMD, &json!({"name":name,"dataBase64":data})).map_err(|error| error.to_string())?;
            assert_eq!(listed["collection"], true);
            assert_eq!(listed["faces"][0]["family"], "First Face");
            assert_eq!(listed["faces"][1]["family"], "Second Face");
            assert_eq!(listed["faces"][1]["index"], 1);
            assert_eq!(listed["faces"][1]["format"], format);
            assert_eq!(listed["sha256"], craft_font_store::sha256_hex(&packed));
            assert_eq!(session.documents().len(), before);
            let changed = session.execute(CMD, &json!({"name":name,"dataBase64":data,"characters":"A","faceIndex":1,"collectionSha256":"wrong"}));
            assert!(changed.is_err());
            assert_eq!(session.documents().len(), before);
            for index in [json!(null), json!(-1), json!(2), json!(1.5)] {
                let params = json!({"name":name,"dataBase64":data,"characters":"A","faceIndex":index});
                assert!(session.execute(CMD, &params).is_err());
                assert_eq!(session.documents().len(), before);
            }
            assert!(session.execute(CMD, &json!({"name":name,"dataBase64":data,"characters":"A"})).is_err());
            assert_eq!(session.documents().len(), before);
            for (index, source) in [first, second].iter().enumerate() {
                let expected = import(source, "A")?;
                session
                    .execute(CMD, &json!({"name":name,"dataBase64":data,"characters":"A","faceIndex":index,"collectionSha256":listed["sha256"]}))
                    .map_err(|e| e.to_string())?;
                let actual = &session.doc().map_err(|error| error.to_string())?.doc;
                assert_eq!(actual.unknown[KEY], expected.unknown[KEY], "{format} face {index}");
                let path = |doc: &Document| collect(doc, "", 800).map(|letters| letters[&'A'].0.to_svg());
                assert_eq!(path(actual)?, path(&expected)?, "{format} face {index}");
            }
        }
        Ok(())
    }

    #[test]
    fn direct_collection_import_respects_the_listing_limits_and_directory_validation() -> Result<(), String> {
        let source = export(&Letters::from([('A', (Rect::new(30., 0., 220., 500.).to_path(0.1), 300))]), "Family", "", "ttf")?;
        let mut malformed =
            craft_font_store::encode_font_collection(&[&source, &source], MAX_FONT_IMPORT_BYTES).map_err(|error| error.to_string())?;
        let second_directory = u32::from_be_bytes(malformed[16..20].try_into().map_err(|_| "Missing second face")?) as usize;
        // The requested first face remains intact; a different face has a table outside the file.
        malformed[second_directory + 20..second_directory + 24].copy_from_slice(&u32::MAX.to_be_bytes());
        let too_many =
            craft_font_store::encode_font_collection(&vec![source.as_slice(); 257], MAX_FONT_IMPORT_BYTES).map_err(|error| error.to_string())?;
        let mut session = crate::Session::new();
        let before = session.documents().len();
        for bytes in [malformed, too_many] {
            let data = vectorcraft_format::base64_encode(&bytes);
            assert!(session.execute(LIST_CMD, &json!({"name": "Family.ttc", "dataBase64": data})).is_err());
            assert!(session.execute(CMD, &json!({"name": "Family.ttc", "dataBase64": data, "characters": "A", "faceIndex": 0})).is_err());
            assert_eq!(session.documents().len(), before);
        }
        Ok(())
    }

    #[test]
    fn direct_collection_import_rejects_a_face_disabled_by_the_chooser() -> Result<(), String> {
        let source = export(&Letters::from([('A', (Rect::new(30., 0., 220., 500.).to_path(0.1), 300))]), "Family", "", "ttf")?;
        let mut packed = craft_font_store::encode_font_collection(&[&source, &source], MAX_FONT_IMPORT_BYTES).map_err(|error| error.to_string())?;
        let second_directory = u32::from_be_bytes(packed[16..20].try_into().map_err(|_| "Missing second face")?) as usize;
        let table_count =
            u16::from_be_bytes(packed[second_directory + 4..second_directory + 6].try_into().map_err(|_| "Missing table count")?) as usize;
        let loca = (0..table_count)
            .map(|index| second_directory + 12 + index * 16)
            .find(|&offset| &packed[offset..offset + 4] == b"loca")
            .ok_or("Missing loca table")?;
        // Leave the directory valid, with an empty loca table in only the second face.
        packed[loca + 12..loca + 16].copy_from_slice(&0_u32.to_be_bytes());
        let data = vectorcraft_format::base64_encode(&packed);
        let mut session = crate::Session::new();
        let listed = session.execute(LIST_CMD, &json!({"name":"Family.ttc","dataBase64":data})).map_err(|error| error.to_string())?;
        assert_eq!(listed["faces"][0]["format"], "ttf");
        assert!(listed["faces"][1]["format"].is_null());
        let before = session.documents().len();
        let error =
            session.execute(CMD, &json!({"name":"Family.ttc","dataBase64":data,"characters":"A","faceIndex":1})).expect_err("Unsupported face");
        assert!(error.to_string().contains("The selected face has no supported TrueType or OpenType outlines."));
        assert_eq!(session.documents().len(), before);
        session.execute(CMD, &json!({"name":"Family.ttc","dataBase64":data,"characters":"A","faceIndex":0})).map_err(|error| error.to_string())?;
        assert_eq!(session.documents().len(), before + 1);
        Ok(())
    }

    #[test]
    fn woff_outlines_and_metrics_are_editable() -> Result<(), String> {
        let glyph = Rect::new(30., -100., 320., 600.).to_path(0.1);
        let letters = Letters::from([('A', (glyph, 530))]);
        let bytes = export(&letters, "Web Font", "", "woff")?;
        let doc = import(&bytes, "A")?;
        assert_eq!(doc.unknown[KEY]["family"], "Web Font");
        assert_eq!(doc.unknown[KEY]["features"]["glyphMetrics"]["A"]["advance"], 530);
        assert_eq!(doc.unknown[KEY]["features"]["glyphMetrics"]["A"]["leftBearing"], 30);
        assert!(import(&bytes[..32], "A").is_err());
        Ok(())
    }

    #[test]
    fn woff2_outlines_and_metrics_match_the_source_font() -> Result<(), String> {
        let mut glyph = Rect::new(30., -100., 320., 600.).to_path(0.1);
        glyph.extend(Rect::new(90., 0., 260., 500.).to_path(0.1).reverse_subpaths());
        let letters = Letters::from([('A', (glyph, 530))]);
        for format in ["ttf", "otf"] {
            let source = export(&letters, "Web Font", "", format)?;
            let web = woff2::write::woff2(&source)?;
            assert_eq!(woff2::write::transforms(&web, b"glyf"), format == "ttf");
            let expected = import(&source, "A")?;
            let doc = import(&web, "A")?;
            assert_eq!(doc.unknown[KEY], expected.unknown[KEY], "{format}");
            assert_eq!(doc.unknown[KEY]["features"]["glyphMetrics"]["A"]["advance"], 530, "{format}");
            assert_eq!(doc.unknown[KEY]["features"]["glyphMetrics"]["A"]["leftBearing"], 30, "{format}");
            let path = |doc: &Document| collect(doc, "", 800).map(|letters| letters[&'A'].0.to_svg());
            assert_eq!(path(&doc)?, path(&expected)?, "{format}");
            assert_eq!(import(&web[..40], "A").err().as_deref(), Some("The WOFF2 file could not be decoded."), "{format}");
        }
        Ok(())
    }

    #[test]
    fn import_preflights_the_retained_contours_at_the_saved_bearing() -> Result<(), String> {
        let mut path = Rect::new(0., 0., 100., 200.).to_path(0.1);
        path.extend(Rect::new(150., 0., 250., 200.).to_path(0.1).reverse_subpaths());
        let canceled = Rect::new(700., 0., 800., 200.).to_path(0.1);
        path.extend(canceled.iter());
        path.extend(canceled.reverse_subpaths());
        assert_eq!(path.area(), 0.);
        let source = Letters::from([('A', (path, 520))]);
        for format in ["ttf", "otf"] {
            let mut bytes = export(&source, "Retained Contours", "", format)?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
            let id = face.glyph_index('A').ok_or("Missing source glyph")?;
            let hmtx = face.raw_face().table_records.into_iter().find(|table| table.tag.to_bytes() == *b"hmtx").ok_or("Missing hmtx")?;
            let offset = hmtx.offset as usize + 4 * usize::from(id.0) + 2;
            bytes[offset..offset + 2].copy_from_slice(&15200_i16.to_be_bytes());
            let doc = import(&bytes, "A")?;
            let features: Features = serde_json::from_value(doc.unknown[KEY]["features"].clone()).map_err(|error| error.to_string())?;
            let mut letters = crate::font_export::collect_with_metrics(&doc, "", 800, false, 50, &features, format)?;
            assert_eq!(letters[&'A'].0.subpaths().count(), 4);
            features.apply(&mut letters)?;
            let exported = export(&letters, "Retained Contours", "", format)?;
            let face = ttf_parser::Face::parse(&exported, 0).map_err(|error| error.to_string())?;
            let id = face.glyph_index('A').ok_or("Missing exported glyph")?;
            let bounds = face.glyph_bounding_box(id).ok_or("Missing exported bounds")?;
            assert_eq!((bounds.x_min, bounds.x_max), (15200, 16000), "{format}");

            bytes[offset..offset + 2].copy_from_slice(&15600_i16.to_be_bytes());
            let error = import(&bytes, "A").expect_err("The retained right edge exceeds the coordinate limit");
            assert!(error.contains("Keep outlines within 16,000 units"), "{format}: {error}");
        }
        Ok(())
    }

    #[test]
    fn removing_a_degenerate_true_type_contour_keeps_the_visible_ink_origin() -> Result<(), String> {
        use write_fonts::{
            FontBuilder,
            tables::glyf::{GlyfLocaBuilder, Glyph},
            types::Tag,
        };

        let mut path = Rect::new(0., 0., 200., 400.).to_path(0.1);
        path.extend(Rect::new(-100., 100., -99., 300.).to_path(0.1));
        let source = export(&Letters::from([('A', (path.clone(), 520))]), "Contour Origin", "", "ttf")?;
        let face = ttf_parser::Face::parse(&source, 0).map_err(|error| error.to_string())?;
        let id = face.glyph_index('A').ok_or("Missing A")?;
        assert_eq!(face.glyph_hor_side_bearing(id), Some(-100));

        let mut glyph = crate::font_design::outline(&path)?;
        let mut thin = Vec::from(std::mem::take(&mut glyph.contours[1]));
        for point in &mut thin {
            point.x = -100;
        }
        glyph.contours[1] = thin.into();
        let mut glyf = GlyfLocaBuilder::new();
        for _ in 0..id.0 {
            glyf.add_glyph(&Glyph::Empty).map_err(|error| error.to_string())?;
        }
        glyf.add_glyph(&glyph).map_err(|error| error.to_string())?;
        let (glyf, loca, format) = glyf.build();
        assert_eq!(format as i16, face.tables().head.index_to_location_format as i16);
        let raw = face.raw_face();
        let mut font = FontBuilder::new();
        for record in raw.table_records {
            let tag = record.tag.to_bytes();
            if !matches!(&tag, b"glyf" | b"loca") {
                font.add_raw(Tag::new(&tag), raw.table(record.tag).ok_or("Missing source table")?);
            }
        }
        font.add_table(&glyf).and_then(|font| font.add_table(&loca)).map_err(|error| error.to_string())?;
        let bytes = font.build();
        let doc = import(&bytes, "A")?;
        let features: Features = serde_json::from_value(doc.unknown[KEY]["features"].clone()).map_err(|error| error.to_string())?;
        let mut letters = collect(&doc, "", 800)?;
        assert_eq!(letters[&'A'].0.subpaths().count(), 1);
        features.apply(&mut letters)?;
        let bytes = export(&letters, "Contour Origin", "", "ttf")?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
        let id = face.glyph_index('A').ok_or("Missing exported A")?;
        let bounds = face.glyph_bounding_box(id).ok_or("Missing exported outline")?;
        assert_eq!((bounds.x_min, bounds.x_max, face.glyph_hor_advance(id)), (0, 200, Some(520)));
        Ok(())
    }

    #[test]
    fn import_checks_the_same_contours_that_the_drawing_keeps() -> Result<(), String> {
        let mut visible = Rect::new(0., 0., 80., 120.).to_path(0.1);
        visible.extend(Rect::new(120., 0., 200., 120.).to_path(0.1).reverse_subpaths());
        let mut with_thin_contours = visible.clone();
        let thin = Rect::new(240., 0., 241., 120.).to_path(0.1);
        with_thin_contours.extend(thin.iter());
        with_thin_contours.extend(thin.reverse_subpaths());

        let mut doc = Document::new(600., 1000.);
        let template = doc.artboards.pop().ok_or("Missing artboard")?;
        let layer = doc.layers[0].id;
        for (index, (character, path)) in [("A", visible), ("B", with_thin_contours)].into_iter().enumerate() {
            let x = 640. * index as f64;
            let mut board = template.clone();
            board.id = (index + 1) as u32;
            board.name = character.into();
            board.rect = Rect::new(x, 0., x + 600., 1000.);
            doc.artboards.push(board);
            let path = Affine::new([1., 0., 0., -1., x + 50., 800.]) * path;
            let node = Node::path(doc.alloc_id(), PathData::from_bezpath(&path), Appearance::default_art());
            doc.insert(Some(layer), index, node).map_err(|error| error.to_string())?;
        }

        let mut session = crate::Session::new();
        session.add_document(doc, None);
        let font = session
            .execute(
                "document.exportFont",
                &json!({
                    "format":"ttf","family":"Import Contours",
                    "features":{"glyphMetrics":{"A":{"advance":520,"leftBearing":0},"B":{"advance":520,"leftBearing":0}}}
                }),
            )
            .map_err(|error| error.to_string())?;
        let mut bytes = font["dataBase64"].as_str().and_then(vectorcraft_format::base64_decode).ok_or("Missing font bytes")?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
        let head = face.raw_face().table_records.into_iter().find(|table| table.tag == ttf_parser::Tag::from_bytes(b"head")).ok_or("Missing head")?;
        let upem = head.offset as usize + 18;
        bytes[upem..upem + 2].copy_from_slice(&4000_u16.to_be_bytes());
        let encoded = vectorcraft_format::base64_encode(&bytes);
        let import = |session: &mut crate::Session, character| {
            session.execute("document.importFontOutlines", &json!({"characters":character,"name":"Contours.ttf","dataBase64":encoded}))
        };
        import(&mut session, "A").map_err(|error| error.to_string())?;
        session.execute("document.exportFont", &json!({"format":"ttf"})).map_err(|error| error.to_string())?;

        let count = session.documents().len();
        let Err(error) = import(&mut session, "B") else {
            panic!("Reject the saved outline if its thin contours would collapse during export");
        };
        assert!(error.to_string().contains("Remove stray points and collapsed contours."), "{error}");
        assert_eq!(session.documents().len(), count);
        Ok(())
    }

    #[test]
    fn imported_true_type_source_exports_keep_the_outline_origin() -> Result<(), String> {
        let mut curve = BezPath::new();
        curve.move_to((40., 0.));
        curve.quad_to((-100., 150.), (40., 300.));
        curve.line_to((220., 300.));
        curve.line_to((220., 0.));
        curve.close_path();
        let source = Letters::from([('A', (curve, 520))]);
        let bytes = export(&source, "Origin", "", "ttf")?;
        let doc = import(&bytes, "A")?;
        let mut letters = collect(&doc, "", 800)?;
        let features: Features = serde_json::from_value(doc.unknown[KEY]["features"].clone()).map_err(|error| error.to_string())?;
        features.apply(&mut letters)?;

        let ttf = export(&letters, "Origin", "", "ttf")?;
        let face = ttf_parser::Face::parse(&ttf, 0).map_err(|error| error.to_string())?;
        let glyph = face.glyph_index('A').ok_or("Missing A")?;
        let font = FontRef::new(&ttf).map_err(|error| error.to_string())?;
        let mut expected = Outline::default();
        font.outline_glyphs()
            .get(GlyphId::new(u32::from(glyph.0)))
            .ok_or("Missing A outline")?
            .draw(DrawSettings::unhinted(Size::unscaled(), LocationRef::default()), &mut expected)
            .map_err(|error| format!("{error:?}"))?;
        let Some(craft_geom::PathEl::MoveTo(first)) = expected.path.elements().first() else { return Err("Missing contour start".into()) };
        let ink_left = expected.path.bounding_box().x0;
        assert_ne!(f64::from(face.glyph_hor_side_bearing(glyph).ok_or("Missing A side bearing")?), ink_left);

        let svg = String::from_utf8(export(&letters, "Origin", "", "svg")?).map_err(|error| error.to_string())?;
        let path_data = svg.split_once(" d=\"").and_then(|(_, tail)| tail.split_once('"')).ok_or("Missing SVG path")?.0;
        let svg_path = BezPath::from_svg(path_data).map_err(|error| format!("{error:?}"))?;
        assert!((svg_path.bounding_box().x0 - ink_left).abs() < 0.1, "SVG moved the ink relative to the font origin");

        let ufoz = export(&letters, "Origin", "", "ufoz")?;
        let archive = crate::cmd::fileio::zip::Archive::open(&ufoz, 20).map_err(|error| format!("{error:?}"))?;
        let glif = archive.read("Origin.ufo/glyphs/uni0041.glif", 8192).map_err(|error| format!("{error:?}"))?.ok_or("Missing UFO glyph")?;
        let glif = String::from_utf8(glif).map_err(|error| error.to_string())?;
        assert!(glif.contains(&format!("<contour><point x=\"{}\" y=\"{}\"", first.x, first.y)), "UFO moved the contour start: {glif}");
        Ok(())
    }

    #[test]
    fn imports_inherited_true_type_composite_advance_and_point_bearing() -> Result<(), String> {
        let mut curved = BezPath::new();
        curved.move_to((0., 0.));
        curved.line_to((200., 0.));
        curved.line_to((200., 400.));
        curved.line_to((0., 400.));
        curved.quad_to((-100., 200.), (0., 0.));
        curved.close_path();
        let mut block = Rect::new(20., 0., 200., 400.).to_path(0.1);
        block.extend(Rect::new(220., 0., 330., 400.).to_path(0.1));
        let accent = Rect::new(-140., 410., -40., 500.).to_path(0.1);
        let source = Letters::from([('A', (curved, 520)), ('B', (block, 610)), ('C', (accent, 0))]);
        let mut bytes = export(&source, "Import Proof", "", "ttf")?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
        let a = face.glyph_index('A').ok_or("Missing A")?.0;
        let b = face.glyph_index('B').ok_or("Missing B")?;
        let c = face.glyph_index('C').ok_or("Missing C")?.0;
        let glyf = face.raw_face().table_records.into_iter().find(|table| table.tag == ttf_parser::Tag::from_bytes(b"glyf")).ok_or("Missing glyf")?;
        let font = FontRef::new(&bytes).map_err(|e| e.to_string())?;
        let loca = font.loca(None).map_err(|e| e.to_string())?;
        let start = glyf.offset as usize + loca.get_raw(usize::from(b.0)).ok_or("Missing B outline")? as usize;
        for (offset, bearing) in [(0_i16, -140_i16), (60, -100)] {
            let composite = [-1_i16, bearing, 0, 200, 500, 0x0223, a as i16, 0, 0, 0x0003, c as i16, offset, 0];
            for (pair, word) in bytes[start..start + composite.len() * 2].as_chunks_mut::<2>().0.iter_mut().zip(composite) {
                *pair = word.to_be_bytes();
            }
            let doc = import(&bytes, "B")?;
            let features: Features = serde_json::from_value(doc.unknown[KEY]["features"].clone()).map_err(|e| e.to_string())?;
            let mut letters = collect(&doc, "", 800)?;
            features.apply(&mut letters)?;
            let exported = export(&letters, "Imported Proof", "", "ttf")?;
            let face = ttf_parser::Face::parse(&exported, 0).map_err(|e| e.to_string())?;
            let b = face.glyph_index('B').ok_or("Missing B")?;
            assert_eq!((face.glyph_hor_advance(b), face.glyph_hor_side_bearing(b)), (Some(520), Some(bearing)));
        }
        Ok(())
    }

    #[test]
    fn ttf_and_otf_outlines_become_editable_with_their_metrics() -> Result<(), String> {
        let block = Rect::new(-30., -60., 340., 680.).to_path(0.1);
        let source = Letters::from([('A', (block.clone(), 520)), ('B', (block, 610))]);
        for format in ["ttf", "otf"] {
            let mut bytes = export(&source, "Import Proof", "", format)?;
            let doc = import(&bytes, "BA")?;
            assert_eq!(doc.artboards.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), ["U+0042", "U+0041"]);
            let mut letters = collect(&doc, "", 800)?;
            let features: Features = serde_json::from_value(doc.unknown[KEY]["features"].clone()).map_err(|e| e.to_string())?;
            features.apply(&mut letters)?;
            assert_eq!(letters[&'A'].1, 520);
            let exported = export(&letters, "Imported Proof", "", format)?;
            let face = ttf_parser::Face::parse(&exported, 0).map_err(|e| e.to_string())?;
            let b = face.glyph_index('B').ok_or("Missing B")?;
            assert_eq!((face.glyph_hor_advance(b), face.glyph_hor_side_bearing(b)), (Some(610), Some(-30)));
            assert!(import(&bytes, "AA").is_err());
            assert!(import(&bytes, "Z").is_err());
            if format == "ttf" {
                let src = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
                let a = usize::from(src.glyph_index('A').ok_or("Missing A")?.0);
                let metrics =
                    src.raw_face().table_records.into_iter().find(|table| table.tag == ttf_parser::Tag::from_bytes(b"hmtx")).ok_or("Missing hmtx")?;
                let offset = metrics.offset as usize + 4 * a + 2;
                bytes[offset..offset + 2].copy_from_slice(&15900_i16.to_be_bytes());
                assert!(import(&bytes, "A").is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn imported_cff_bearing_uses_the_visible_curve_edge() -> Result<(), String> {
        let path = BezPath::from_svg("M0,0 L200,0 L200,400 L0,400 C-96,310 -96,90 0,0 Z").map_err(|error| error.to_string())?;
        let source = Letters::from([('A', (path, 610))]);
        let bytes = export(&source, "CFF Proof", "", "otf")?;
        let doc = import(&bytes, "A")?;
        let features: Features = serde_json::from_value(doc.unknown[KEY]["features"].clone()).map_err(|error| error.to_string())?;
        assert_eq!(features.true_type_bearings, Some(false));
        assert_eq!(features.glyph_metrics[&'A'].left_bearing, -72);
        let mut session = crate::Session::new();
        session.add_document(doc.clone(), None);
        session.execute("document.setFontSettings", &doc.unknown[KEY]).map_err(|error| error.to_string())?;
        let mut letters = collect(&doc, "", 800)?;
        features.apply(&mut letters)?;
        let bytes = export(&letters, "CFF Proof", "", "otf")?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
        let glyph = face.glyph_index('A').ok_or("Missing A")?;
        assert_eq!((face.glyph_hor_advance(glyph), face.glyph_hor_side_bearing(glyph)), (Some(610), Some(-72)));
        assert_eq!(face.glyph_bounding_box(glyph).map(|bounds| bounds.x_min), Some(-96));
        let svg = String::from_utf8(export(&letters, "CFF Proof", "", "svg")?).map_err(|error| error.to_string())?;
        let svg_path = svg.split_once(r#" d=""#).and_then(|(_, tail)| tail.split_once('"')).ok_or("Missing SVG outline")?.0;
        let path = BezPath::from_svg(svg_path).map_err(|error| error.to_string())?;
        assert!((path.bounding_box().x0 + 72.0).abs() < 0.01);
        assert!((path.control_box().x0 + 96.0).abs() < 0.01);
        Ok(())
    }
}
