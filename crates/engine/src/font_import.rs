use crate::cmd::{bad, fileio};
use crate::font_export::{Features, KEY, artboard_to_font};
use crate::font_letters::LetterArt;
use crate::font_metadata::stored_fs_type;
use craft_geom::{Affine, BezPath, FillRule, PathData, Rect, Shape};
use serde_json::{Map, Value, json};
use std::sync::Arc;
use vectorcraft_doc::{Appearance, Document, Node};
use vectorcraft_text::embed::stricter_fs_type;

mod face;
mod several;
#[cfg(any(not(target_arch = "wasm32"), feature = "material-archives"))]
mod source;
#[cfg(all(target_arch = "wasm32", not(feature = "material-archives")))]
#[path = "font_import/source_unavailable.rs"]
mod source;
mod vertical;
mod woff2;

use face::{NO_FACE, STANDALONE};

pub const MAX_FONT_IMPORT_BYTES: usize = 32 * 1024 * 1024;
/// The most bytes in the files of one import with several fonts.
pub const MAX_IMPORT_BYTES: usize = 256 * 1024 * 1024;
/// The most fonts in one import.
pub const MAX_IMPORT_SOURCES: usize = 64;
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
const NAMED: &str = "Choose glyphs by name only from a UFO font source.";
/// What an import of a TrueType or OpenType face leaves out.
const FACE_LIMITATIONS: &str =
    "The drawing contains selected outlines with their horizontal and vertical metrics. Import omits layout rules, color layers and variable axes.";
/// The warning of an import with glyphs that [`face::Face::misplaces_strokes`] names.
const MISPLACED_STROKES: &str = "Some glyphs may have misplaced strokes. The instructions in their font, which place the strokes, could not be run.";

/// A font file or folder that was read for an outline import. Browsing uses the contents that were read once. An import
/// reads a font with a path there again, and any other font uses the same bytes.
#[derive(Clone)]
pub struct FontOutlineBrowse {
    name: String,
    /// Where the font was read from.
    path: Option<String>,
    contents: Arc<Contents>,
    faces: Option<Arc<Vec<craft_font_store::FontCollectionFace>>>,
}

impl std::fmt::Debug for FontOutlineBrowse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontOutlineBrowse").field("name", &self.name).field("size", &self.contents.size).finish_non_exhaustive()
    }
}

/// The glyphs of a font that an import can choose from.
#[derive(Clone)]
pub struct FontOutlineCoverage {
    pub characters: Arc<Vec<char>>,
    /// The names of the glyphs without a character. Only a UFO source lists them.
    pub glyphs: Arc<Vec<String>>,
    pub partial: bool,
}

/// The glyphs that one step of a [`FontOutlineScan`] draws.
const SCAN_STEP: usize = 500;

/// A search for the glyphs with a visible outline that has steps, for a program without background work
/// ([`FontOutlineBrowse::scan`]).
#[derive(Clone, Default)]
pub struct FontOutlineScan {
    unread: std::collections::VecDeque<FontGlyph>,
    characters: Vec<char>,
    glyphs: Vec<String>,
    partial: bool,
}

impl FontOutlineScan {
    /// The glyphs found so far.
    pub fn coverage(self) -> FontOutlineCoverage {
        FontOutlineCoverage { characters: Arc::new(self.characters), glyphs: Arc::new(self.glyphs), partial: self.partial }
    }
}

/// A glyph of a font to import.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FontGlyph {
    /// The glyph of a character.
    Character(char),
    /// A glyph of a UFO source without a character, by its name.
    Named(String),
}

/// What a font calls itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FontNames {
    pub family: Option<String>,
    pub style: Option<String>,
    /// The format of its file, or of its outlines in a collection.
    pub kind: &'static str,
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
        let fields = params.as_object().ok_or_else(|| bad(COVERAGE_CMD, "Choose a font file."))?;
        let path = fields.get("path").and_then(Value::as_str);
        let name = fields
            .get("name")
            .and_then(Value::as_str)
            .or_else(|| path.and_then(|path| std::path::Path::new(path).file_name()).and_then(|name| name.to_str()))
            .unwrap_or("Font")
            .to_owned();
        let mut font = match source::folder(fields) {
            Some(path) => {
                let source = source::read_folder(path).map_err(|error| bad(COVERAGE_CMD, error))?;
                Self { name, path: None, contents: Arc::new(Contents::folder(source)), faces: None }
            }
            None => Self::from_captured(name, read_input(COVERAGE_CMD, fields)?)?,
        };
        font.path = path.map(str::to_owned);
        Ok(font)
    }

    /// Adopt bytes that the browser picker already read.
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
        let fonts: [&[u8]; 8] = [b"OTTO", b"\0\x01\0\0", b"true", b"ttcf", b"wOFF", b"wOF2", b"PK\x03\x04", b"PK\x05\x06"];
        if !fonts.iter().any(|start| bytes.starts_with(start)) {
            return Err(bad(COVERAGE_CMD, "This file is not a font that can be imported."));
        }
        let faces = bytes
            .starts_with(b"ttcf")
            .then(|| craft_font_store::list_collection_faces(&bytes))
            .transpose()
            .map_err(|e| bad(COVERAGE_CMD, e.to_string()))?;
        let contents = Contents::file(bytes).map_err(|error| bad(COVERAGE_CMD, error))?;
        Ok(Self { name, path: None, contents: Arc::new(contents), faces: faces.map(Arc::new) })
    }

    /// Whether the font is an editable UFO source.
    pub fn is_source(&self) -> bool {
        self.contents.source.is_some()
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The bytes read, plus the expanded size of a WOFF, WOFF2, or UFOZ file.
    pub fn size(&self) -> usize {
        self.contents.size
    }

    /// Whether both fonts are faces of one file that was read once.
    pub fn shares_file(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.contents, &other.contents)
    }

    pub fn faces(&self) -> Option<&[craft_font_store::FontCollectionFace]> {
        self.faces.as_ref().map(|faces| faces.as_slice())
    }

    /// The face to read: `index` for a collection, and the only one otherwise.
    fn face(&self, index: u32) -> Option<u32> {
        (self.faces.is_some() || index != 0).then_some(index)
    }

    /// The names of a face.
    pub fn names(&self, face_index: u32) -> FontNames {
        let outlines = |true_type: bool| if true_type { "TrueType" } else { "OpenType" };
        let file = match self.contents.bytes.get(..4) {
            Some(b"wOFF") => Some("WOFF"),
            Some(b"wOF2") => Some("WOFF2"),
            _ => None,
        };
        match Font::new(&self.contents, self.face(face_index)) {
            Ok(Font::Face(face)) => {
                let [family, style] = [ttf_parser::name_id::TYPOGRAPHIC_FAMILY, ttf_parser::name_id::TYPOGRAPHIC_SUBFAMILY].map(|id| face.name(id));
                FontNames {
                    family: family.or_else(|| face.name(ttf_parser::name_id::FAMILY)),
                    style: style.or_else(|| face.name(ttf_parser::name_id::SUBFAMILY)),
                    kind: file.unwrap_or(outlines(face.is_true_type())),
                }
            }
            Ok(Font::Source(source)) => {
                let (family, style) = source::names(source);
                FontNames { family, style, kind: "UFO" }
            }
            Err(_) => FontNames::default(),
        }
    }

    /// The glyphs of a face with a visible outline, which an import can add. It draws every glyph, so call it in the
    /// background. It stops with an error when the work is canceled.
    pub fn importable(&self, face_index: u32) -> crate::Result<FontOutlineCoverage> {
        let mut scan = self.start_scan(face_index)?;
        while !self.scan(face_index, &mut scan)? {}
        Ok(scan.coverage())
    }

    /// Starts to look for the glyphs of [`Self::importable`] in steps.
    pub fn start_scan(&self, face_index: u32) -> crate::Result<FontOutlineScan> {
        let font = Font::new(&self.contents, self.face(face_index)).map_err(|error| bad(COVERAGE_CMD, error))?;
        if self.path.is_some() {
            // An import passes the hash, which takes a while for a large font.
            self.contents.sha256();
        }
        let scan = match &font {
            Font::Source(source) => FontOutlineScan { unread: source::glyphs(source).collect(), ..Default::default() },
            Font::Face(face) => {
                let mut mapped = face.mapped();
                // The coverage checks more of the file than an import needs.
                let partial = match self.coverage(face_index) {
                    Ok(listed) => {
                        mapped.extend(listed.characters.iter());
                        listed.partial
                    }
                    Err(error) if mapped.is_empty() => return Err(error),
                    Err(_) => true,
                };
                FontOutlineScan { unread: mapped.into_iter().map(FontGlyph::Character).collect(), partial, ..Default::default() }
            }
        };
        vectorcraft_doc::cancel::check()?;
        Ok(scan)
    }

    /// Opens a face for drawing, using the collection directories already checked when the file was read.
    fn outline_font(&self, index: u32) -> Result<Font<'_>, String> {
        let Some(faces) = self.faces() else { return Font::new(&self.contents, self.face(index)) };
        let face = faces.get(index as usize).ok_or(NO_FACE)?;
        if face.sfnt_format.is_none() {
            return Err("The selected face has no supported TrueType or OpenType outlines.".into());
        }
        Ok(Font::Face(Box::new(face::Face::parse(self.contents.sfnt(), index)?)))
    }

    /// Draws the next glyphs of `scan`, which [`Self::start_scan`] started for the same face. → whether that was the
    /// last step.
    pub fn scan(&self, face_index: u32, scan: &mut FontOutlineScan) -> crate::Result<bool> {
        if scan.unread.is_empty() {
            return Ok(true);
        }
        let font = self.outline_font(face_index).map_err(|error| bad(COVERAGE_CMD, error))?;
        for glyph in scan.unread.drain(..scan.unread.len().min(SCAN_STEP)) {
            vectorcraft_doc::cancel::check()?;
            if matches!(glyph, FontGlyph::Character(ch) if check_character(ch, false).is_err()) || !font.draws(&glyph) {
                continue;
            }
            match glyph {
                FontGlyph::Character(ch) => scan.characters.push(ch),
                FontGlyph::Named(name) => scan.glyphs.push(name),
            }
        }
        Ok(scan.unread.is_empty())
    }

    /// The outlines of `glyph` for a small picture, or `None` when it is blank or cannot be read.
    pub fn picture(&self, face_index: u32, glyph: &FontGlyph) -> Option<LetterArt> {
        let outline = self.outline_font(face_index).ok()?.picture(glyph).ok()??;
        // The baseline is at four fifths of the height of an artboard.
        let outline = Affine::new([0.001, 0., 0., -0.001, 0., 0.8]) * outline;
        LetterArt::new(vec![(outline, FillRule::NonZero)])
    }

    /// The mapped characters of a face, and the glyphs without a character of a UFO source.
    pub fn coverage(&self, face_index: u32) -> crate::Result<FontOutlineCoverage> {
        if self.faces.as_ref().is_some_and(|faces| faces.get(face_index as usize).is_none_or(|face| face.sfnt_format.is_none())) {
            return Err(bad(COVERAGE_CMD, "Choose a supported face from the font collection."));
        }
        if let Some(source) = &self.contents.source {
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
        let coverage = craft_font_store::font_character_coverage(self.contents.sfnt(), face_index, MAX_FONT_IMPORT_BYTES)
            .map_err(|error| bad(COVERAGE_CMD, error.to_string()))?;
        Ok(FontOutlineCoverage {
            characters: std::sync::Arc::new(coverage.mappings.into_iter().map(|mapping| mapping.character).collect()),
            glyphs: Default::default(),
            partial: coverage.coverage_partial,
        })
    }

    /// The entry of `sources` that imports `characters`, and `glyphs` without a character by their names, from this font.
    /// A font with a path is read there again, and the entry has the hash of what was read before. `same_file` is the
    /// index of an earlier entry with the same file.
    pub fn import_source(&self, face_index: u32, characters: &str, glyphs: &[String], same_file: Option<usize>) -> Map<String, Value> {
        let mut params = match (same_file, &self.path) {
            (Some(index), _) => Map::from_iter([("sameFileAs".into(), json!(index))]),
            (None, Some(path)) => Map::from_iter([("path".into(), json!(path)), ("sha256".into(), json!(self.contents.sha256()))]),
            (None, None) => Map::from_iter([
                ("name".into(), json!(self.name)),
                ("dataBase64".into(), json!(vectorcraft_format::base64_encode(&self.contents.bytes))),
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
    if let Some(source) = &browse.contents.source {
        result["sourceSha256"] = json!(source.sha256);
    }
    Ok(result)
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

/// The contents of a font file or folder.
struct Contents {
    /// The bytes of the file. A folder has none.
    bytes: Vec<u8>,
    /// The TrueType or OpenType font of a compressed file.
    decoded: Option<Vec<u8>>,
    /// The parsed UFO source, when the font is one.
    source: Option<source::ReadSource>,
    /// The bytes read, plus the expanded size of a WOFF, WOFF2, or UFOZ file.
    size: usize,
    /// The hash of `bytes`, once it was asked for.
    hash: std::sync::OnceLock<String>,
}

impl Contents {
    /// The contents of the file `bytes`.
    fn file(bytes: Vec<u8>) -> Result<Self, String> {
        let source = source::from_archive(&bytes).transpose()?;
        let decoded = face::decoded(&bytes)?;
        let size = (bytes.len() + decoded.as_ref().map_or(0, Vec::len)).saturating_add(source.as_ref().map_or(0, |source| source.size));
        Ok(Self { size, bytes, decoded, source, hash: Default::default() })
    }

    /// The contents of a font folder.
    fn folder(source: source::ReadSource) -> Self {
        Self { bytes: Vec::new(), decoded: None, size: source.size, source: Some(source), hash: Default::default() }
    }

    /// The bytes of a font file that is not a UFO source.
    fn sfnt(&self) -> &[u8] {
        self.decoded.as_deref().unwrap_or(&self.bytes)
    }

    fn sha256(&self) -> &str {
        match &self.source {
            Some(source) => &source.sha256,
            None => self.hash.get_or_init(|| craft_font_store::sha256_hex(&self.bytes)),
        }
    }
}

/// Reads the file or folder that `fields` name, or takes the contents that they hold.
fn read_contents(fields: &Map<String, Value>) -> crate::Result<Contents> {
    if let Some(path) = source::folder(fields) {
        let source = source::read_folder(path).map_err(|error| bad(CMD, error))?;
        return Ok(Contents::folder(source));
    }
    Contents::file(read_input(CMD, fields)?).map_err(|error| bad(CMD, error))
}

/// A readable font of an import.
enum Font<'a> {
    Face(Box<face::Face<'a>>),
    Source(&'a source::FontSource),
}

impl<'a> Font<'a> {
    fn new(contents: &'a Contents, index: Option<u32>) -> Result<Self, String> {
        match &contents.source {
            Some(_) if index.unwrap_or(0) != 0 => Err(NO_FACE.into()),
            Some(source) => Ok(Self::Source(&source.font)),
            None => Ok(Self::Face(Box::new(face::Face::new(contents.sfnt(), index)?))),
        }
    }

    /// Whether an import can add `glyph`.
    fn draws(&self, glyph: &FontGlyph) -> bool {
        match (self, glyph) {
            (Self::Face(face), FontGlyph::Character(ch)) => face.draws(*ch),
            (Self::Face(_), FontGlyph::Named(_)) => false,
            (Self::Source(source), glyph) => source::draws(source, glyph),
        }
    }

    /// The visible outline of a glyph at 1,000 units per em, or `None` when it is blank.
    fn picture(&self, glyph: &FontGlyph) -> Result<Option<BezPath>, String> {
        match (self, glyph) {
            (Self::Face(face), FontGlyph::Character(ch)) => face.picture(*ch),
            (Self::Face(_), FontGlyph::Named(_)) => Err(NAMED.into()),
            (Self::Source(source), FontGlyph::Character(ch)) => source::glyph_of(source, *ch).map_or(Ok(None), |name| source::picture(source, name)),
            (Self::Source(source), FontGlyph::Named(name)) => source::picture(source, name),
        }
    }
}

/// The glyphs that an import takes from one font.
#[derive(Default)]
struct Selection {
    characters: String,
    names: Vec<String>,
}

/// The outlines of one font, until its glyphs are on the drawing.
enum Part<'a> {
    Face(face::FacePart),
    Source(source::SourcePart<'a>),
}

impl Part<'_> {
    fn fs_type(&self) -> u16 {
        match self {
            Self::Face(part) => part.fs_type,
            Self::Source(part) => part.fs_type(),
        }
    }

    fn heights(&self) -> Vec<(f64, f64)> {
        match self {
            Self::Face(part) => part.heights().collect(),
            Self::Source(part) => part.heights().collect(),
        }
    }
}

/// A drawing of the chosen glyphs of `fonts`, each with its number and its glyphs. `order` has the number of the font of
/// every artboard, first the characters and then the named glyphs. The first font sets the family, the baseline and, when it
/// is a UFO source, the font information. An error can name the font that it is about.
fn assemble(fonts: &[(usize, &Font<'_>, Selection)], order: &[usize]) -> Result<Document, (Option<usize>, String)> {
    let all = |error: String| (None, error);
    let (mut elements, mut rules) = (0, String::new());
    let mut parts = Vec::with_capacity(fonts.len());
    for (number, font, chosen) in fonts {
        let part = match font {
            Font::Face(_) if !chosen.names.is_empty() => Err(NAMED.into()),
            Font::Face(face) => face.read(&chosen.characters, &mut elements).map(Part::Face),
            Font::Source(source) => source::read(source, &chosen.characters, &chosen.names, &mut elements, &mut rules).map(Part::Source),
        };
        parts.push((*number, part.map_err(|error| (Some(*number), error))?));
    }
    let (ascender, family) = match parts.first() {
        Some((_, Part::Face(part))) => (part.ascender, part.family.clone()),
        Some((_, Part::Source(part))) => (part.ascender(), part.family()),
        None => return Err(all("Choose 1 to 256 characters and named glyphs to import.".into())),
    };
    let heights: Vec<(f64, f64)> = parts.iter().flat_map(|(_, part)| part.heights()).collect();
    let baseline = common_baseline(heights.iter().map(|(low, high)| f64::midpoint(*low, *high)), ascender).map_err(|error| {
        let misplaced = parts.iter().find_map(|(number, part)| match part {
            Part::Source(part) => Some((Some(*number), part.misplaced(ascender, &error)?)),
            Part::Face(_) => None,
        });
        misplaced.unwrap_or((None, error))
    })?;
    let (low, high) = heights.iter().fold((0_f64, 0_f64), |(low, high), (from, to)| (low.min(*from), high.max(*to)));
    let mut sheet = GlyphSheet::new(baseline, high - low).map_err(all)?;
    // The TrueType bearings of a drawing are for a drawing with TrueType outlines only.
    let true_type = parts.iter().all(|(_, part)| matches!(part, Part::Face(part) if part.true_type));
    let mut features = Features { true_type_bearings: Some(true_type), components: rules, ..Features::default() };
    let mut vertical = vertical::Import::default();
    let vertical_lines = parts.iter().find_map(|(number, part)| {
        let lines = match part {
            Part::Face(part) => part.vertical_lines,
            Part::Source(part) => part.vertical_lines(),
        };
        Some((*number, lines?))
    });
    for number in order {
        let Some((_, part)) = parts.iter_mut().find(|(other, _)| other == number) else { continue };
        let placed = match part {
            Part::Face(part) => part.place(&mut sheet, true_type, &mut features.glyph_metrics, &mut vertical),
            Part::Source(part) => part.place(&mut sheet, &mut features.glyph_metrics, &mut vertical),
        };
        placed.map_err(|error| (Some(*number), error))?;
    }
    if let Some((number, (line_gap, space))) = vertical_lines {
        vertical.set_lines(line_gap, space).map_err(|error| (Some(number), error))?;
    }
    let mut pairs = String::new();
    for (number, part) in &parts {
        if let Part::Source(part) = part {
            part.kern(&mut pairs, &mut features.kerning_classes).map_err(|error| (Some(*number), error))?;
        }
    }
    if let Some((_, Part::Source(first))) = parts.first() {
        first.describe(&mut features, baseline);
    }
    // Glyphs of several fonts make one font, so the restriction of each of them applies to it.
    let fs_type = parts.iter().map(|(_, part)| Some(part.fs_type())).reduce(stricter_fs_type).flatten().unwrap_or_default();
    features.metadata.fs_type = stored_fs_type(fs_type);
    let mut doc = sheet.doc;
    let composed = if vertical.has_composed_glyphs() {
        let margin = crate::font_export::default_margin();
        let mut letters = crate::font_export::collect_with_metrics(&doc, "", baseline, false, margin, &features, "otf").map_err(all)?;
        features.apply(&mut letters).map_err(all)?;
        Some(letters)
    } else {
        None
    };
    features.vertical_writing = vertical.settings(baseline, composed.as_ref()).map_err(|(ch, error)| {
        let font = fonts.iter().find(|(_, _, selection)| selection.characters.contains(ch)).map(|(number, _, _)| *number);
        (font, error)
    })?;
    let mut settings = json!({"family": family, "baseline": baseline});
    if parts.iter().any(|(_, part)| matches!(part, Part::Source(_))) {
        let letters = crate::font_export::validated_draft_letters(&doc, "", baseline, false, &features).map_err(all)?;
        crate::font_design::validate_settings(&letters, &family, &pairs).map_err(all)?;
        settings["pairs"] = json!(pairs);
    }
    settings["features"] = json!(features);
    doc.unknown.insert(KEY.into(), settings);
    doc.recenter_canvas();
    Ok(doc)
}

/// What an import of `fonts`, each with its characters, leaves out or may draw otherwise.
fn limitations<'a>(fonts: impl Iterator<Item = (&'a Font<'a>, &'a str)>) -> Vec<String> {
    let (mut faces, mut sources, mut misplaced) = (false, false, false);
    for (font, characters) in fonts {
        match font {
            Font::Face(face) => {
                faces = true;
                misplaced |= characters.chars().any(|ch| face.misplaces_strokes(ch));
            }
            Font::Source(_) => sources = true,
        }
    }
    let omitted = match (faces, sources) {
        (true, true) => mixed_import_warning(),
        (false, _) => source::LIMITATIONS.into(),
        (true, false) => FACE_LIMITATIONS.into(),
    };
    std::iter::once(omitted).chain(misplaced.then(|| MISPLACED_STROKES.into())).collect()
}

/// The warning of an import that takes glyphs from both font files and UFO sources.
pub fn mixed_import_warning() -> String {
    format!("{FACE_LIMITATIONS} {}", source::LIMITATIONS)
}

pub(crate) fn command(session: &mut crate::Session, params: &Value) -> crate::Result<Value> {
    let fields = params.as_object().ok_or_else(|| bad(CMD, "Specify font import options."))?;
    let (doc, warnings, paths) = if fields.contains_key("sources") { several::import(fields)? } else { import_one(fields)? };
    let mut paths = paths.into_iter();
    let count = doc.artboards.len();
    let warning = warnings.join(" ");
    let index = session.add_document(doc, None);
    if let Some(state) = session.active_mut() {
        state.mark_unsaved();
        if let Some(path) = paths.next() {
            state.imported_from = Some(path);
            state.also_imported_from = paths.collect();
            state.import_losses = warnings;
        }
    }
    Ok(json!({"index": index, "glyphs": count, "warning": warning}))
}

fn face_index(fields: &Map<String, Value>) -> crate::Result<Option<u32>> {
    let index = |value: &Value| value.as_u64().and_then(|index| u32::try_from(index).ok());
    fields.get("faceIndex").map(|value| index(value).ok_or_else(|| bad(CMD, "Choose a nonnegative font face index."))).transpose()
}

/// The form of the command for one font: its drawing, what it leaves out, and the file or folder it was read from.
fn import_one(fields: &Map<String, Value>) -> crate::Result<(Document, Vec<String>, Vec<String>)> {
    if fields.keys().any(|key| {
        !matches!(key.as_str(), "path" | "name" | "dataBase64" | "characters" | "glyphs" | "faceIndex" | "collectionSha256" | "sourceSha256")
    }) {
        return Err(bad(CMD, "Unknown font import option."));
    }
    let glyphs = glyph_names(fields)?;
    let characters = fields.get("characters").map_or(Some(""), Value::as_str);
    let characters = characters
        .filter(|s| (1..=MAX_IMPORT_GLYPHS).contains(&(s.chars().take(MAX_IMPORT_GLYPHS + 1).count() + glyphs.len())))
        .ok_or_else(|| {
            bad(
                CMD,
                if glyphs.is_empty() { "Enter 1 to 256 characters to import." } else { "Choose 1 to 256 characters and named glyphs to import." },
            )
        })?;
    let index = face_index(fields)?;
    let source_hash =
        fields.get("sourceSha256").map(|value| value.as_str().ok_or_else(|| bad(CMD, "Supply the font source's SHA-256 as text."))).transpose()?;
    let contents = read_contents(fields)?;
    if let Some(value) = fields.get("collectionSha256") {
        let hash = value.as_str().ok_or_else(|| bad(CMD, "Supply the font collection's SHA-256."))?;
        if !contents.bytes.starts_with(b"ttcf") || contents.sha256() != hash {
            return Err(bad(CMD, "The selected font collection changed. Choose it again."));
        }
    }
    match (&contents.source, source_hash) {
        (Some(source), Some(hash)) if hash != source.sha256 => {
            return Err(bad(CMD, "The selected font source changed. Choose it again."));
        }
        (None, Some(_)) => return Err(bad(CMD, "Supply sourceSha256 only for a UFO font source.")),
        _ => {}
    }
    let font = Font::new(&contents, index).map_err(|error| bad(CMD, error))?;
    let doc = draw_one(&font, characters, &glyphs).map_err(|error| bad(CMD, error))?;
    let path = fields.get("path").and_then(Value::as_str).map(str::to_owned);
    Ok((doc, limitations(std::iter::once((&font, characters))), path.into_iter().collect()))
}

/// A drawing of glyphs of one font.
fn draw_one(font: &Font<'_>, characters: &str, names: &[String]) -> Result<Document, String> {
    let order = vec![0; characters.chars().count() + names.len()];
    let chosen = [(0, font, Selection { characters: characters.to_owned(), names: names.to_vec() })];
    assemble(&chosen, &order).map_err(|(_, error)| error)
}

/// The distinct names in the `glyphs` list of an import.
fn glyph_names(fields: &Map<String, Value>) -> crate::Result<Vec<String>> {
    let Some(value) = fields.get("glyphs") else { return Ok(Vec::new()) };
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
        if source::folder(fields).is_some() {
            return Ok(json!({"collection":false}));
        }
        if !fileio::read_file_head(path, 4)?.starts_with(b"ttcf") {
            return Ok(json!({"collection":false}));
        }
    }
    let bytes = read_input(LIST_CMD, fields)?;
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

fn read_input(command: &str, fields: &Map<String, Value>) -> crate::Result<Vec<u8>> {
    match (fields.get("path"), fields.get("name"), fields.get("dataBase64")) {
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
    use super::face::Outline;
    use super::*;
    use crate::font_export::{GlyphMetrics, Letters, LocalizedField, LocalizedName, collect, export};
    use skrifa::{
        FontRef, GlyphId, MetadataProvider,
        instance::{LocationRef, Size},
        outline::DrawSettings,
        raw::TableProvider,
    };

    fn import(bytes: &[u8], characters: &str) -> Result<Document, String> {
        let decoded = face::decoded(bytes)?;
        let face = face::Face::new(decoded.as_deref().unwrap_or(bytes), None)?;
        draw_one(&Font::Face(Box::new(face)), characters, &[])
    }

    /// A font file with a box from `left` to `right` and up to `top` for each of `characters`.
    fn boxes(family: &str, characters: &str, [left, right, top]: [f64; 3], format: &str) -> Result<Vec<u8>, String> {
        let mut letters = Letters::from([]);
        letters.glyphs.extend(characters.chars().map(|ch| (ch, (Rect::new(left, 0., right, top).to_path(0.1), right as u16 + 50))));
        export(&letters, family, "", format)
    }

    fn entry(name: &str, bytes: &[u8], more: Value) -> Value {
        let mut entry = json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes)});
        for (key, value) in more.as_object().into_iter().flatten() {
            entry[key] = value.clone();
        }
        entry
    }

    /// The names of the artboards of the open drawing, and the saved metrics.
    fn imported(session: &crate::Session) -> Result<(Vec<String>, std::collections::BTreeMap<char, GlyphMetrics>), String> {
        let doc = &session.doc().map_err(|error| error.to_string())?.doc;
        let features: Features = serde_json::from_value(doc.unknown[KEY]["features"].clone()).map_err(|error| error.to_string())?;
        Ok((doc.artboards.iter().map(|board| board.name.clone()).collect(), features.glyph_metrics))
    }

    /// The font that is higher in the list gives a character that both have, an entry can claim a character for its own
    /// font, and the artboards keep the order of the characters. The drawing is one document.
    #[test]
    fn several_fonts_make_one_drawing_in_list_order() -> Result<(), String> {
        let first = boxes("First", "AB", [0., 100., 500.], "ttf")?;
        let second = boxes("Second", "BCD", [0., 300., 700.], "otf")?;
        let mut session = crate::Session::new();
        let sources = json!([entry("First.ttf", &first, json!({})), entry("Second.otf", &second, json!({"characters": "D"}))]);
        let result = session.execute(CMD, &json!({"sources": sources, "characters": "CBA"})).map_err(|error| error.to_string())?;
        assert_eq!((&result["glyphs"], session.documents().len()), (&json!(4), 1));
        let (boards, metrics) = imported(&session)?;
        assert_eq!(boards, ["U+0043", "U+0042", "U+0041", "U+0044"]);
        assert_eq!(metrics.iter().map(|(ch, metrics)| (*ch, metrics.advance)).collect::<Vec<_>>(), [('A', 150), ('B', 150), ('C', 350), ('D', 350)]);
        let doc = &session.doc().map_err(|error| error.to_string())?.doc;
        assert_eq!(doc.unknown[KEY]["family"], "First");
        assert_eq!(doc.unknown[KEY]["features"]["trueTypeBearings"], false, "one of the fonts has no TrueType outlines");
        let letters = collect(doc, "", doc.unknown[KEY]["baseline"].as_u64().ok_or("Missing baseline")? as u16)?;
        assert_eq!(letters[&'C'].0.bounding_box().height().round(), 700.);
        assert_eq!(letters[&'A'].0.bounding_box().height().round(), 500.);

        let sources = json!([entry("Second.otf", &second, json!({})), entry("First.ttf", &first, json!({}))]);
        session.execute(CMD, &json!({"sources": sources, "characters": "B"})).map_err(|error| error.to_string())?;
        assert_eq!(imported(&session)?.1[&'B'].advance, 350);
        let sources = json!([entry("Second.otf", &second, json!({})), entry("First.ttf", &first, json!({"characters": "B"}))]);
        session.execute(CMD, &json!({"sources": sources, "characters": "B"})).map_err(|error| error.to_string())?;
        assert_eq!(imported(&session)?.1[&'B'].advance, 150);
        Ok(())
    }

    /// `font` with this `fsType`.
    fn restricted(mut font: Vec<u8>, fs_type: u16) -> Result<Vec<u8>, String> {
        let table = FontRef::new(&font).map_err(|error| error.to_string())?.data_for_tag(skrifa::Tag::new(b"OS/2")).ok_or("Missing OS/2 table")?;
        let table = table.as_bytes().to_vec();
        let at = font.windows(table.len()).position(|bytes| bytes == table).ok_or("Missing OS/2 table")?;
        font[at + 8..at + 10].copy_from_slice(&fs_type.to_be_bytes());
        Ok(font)
    }

    fn fs_type(font: &[u8]) -> Result<u16, String> {
        Ok(FontRef::new(font).and_then(|font| font.os2()).map_err(|error| error.to_string())?.fs_type())
    }

    /// An export of imported glyphs has the restriction of their font. With several fonts, the strictest one counts.
    #[test]
    fn an_import_keeps_the_embedding_restriction_of_its_fonts() -> Result<(), String> {
        let font = |family, characters, fs_type| restricted(boxes(family, characters, [0., 100., 500.], "ttf")?, fs_type);
        // Two levels at once stand for the less strict one, and the reserved bits 0 and 4 say nothing.
        for (stored, kept) in [(0, 0), (0x2, 0x2), (0x104, 0x104), (0x208, 0x208), (0x6, 0x4), (0x11, 0)] {
            let doc = import(&font("Free", "A", stored)?, "A")?;
            for format in ["ttf", "otf"] {
                assert_eq!(fs_type(&crate::font_export::export_saved(&doc, format)?)?, kept, "{format} {stored:#x}");
            }
        }
        // The table of some old fonts ends before the last fields of its first version.
        let mut short = font("Short", "A", 0x2)?;
        let row = short.windows(4).position(|tag| tag == b"OS/2").ok_or("Missing OS/2 table")?;
        short[row + 12..row + 16].copy_from_slice(&68_u32.to_be_bytes());
        assert_eq!(fs_type(&crate::font_export::export_saved(&import(&short, "A")?, "ttf")?)?, 0x2);
        for (first, second, kept) in [(0, 0x4, 0x4), (0x8, 0x2, 0x2), (0x104, 0x8, 0x104), (0x8, 0x200, 0x208)] {
            let mut session = crate::Session::new();
            let sources =
                json!([entry("First.ttf", &font("First", "A", first)?, json!({})), entry("Second.ttf", &font("Second", "B", second)?, json!({}))]);
            session.execute(CMD, &json!({"sources": sources, "characters": "AB"})).map_err(|error| error.to_string())?;
            let doc = &session.doc().map_err(|error| error.to_string())?.doc;
            assert_eq!(fs_type(&crate::font_export::export_saved(doc, "ttf")?)?, kept, "{first:#x} {second:#x}");
        }
        Ok(())
    }

    #[cfg(any(not(target_arch = "wasm32"), feature = "material-archives"))]
    #[test]
    fn an_import_combines_embedding_restrictions_from_a_binary_font_and_a_source() -> Result<(), String> {
        let ttf = restricted(boxes("First", "A", [0., 100., 500.], "ttf")?, 0x4)?;
        let mut letters = Letters::from([('B', (Rect::new(0., 0., 100., 500.).to_path(0.1), 150))]);
        let mut features = Features::default();
        features.metadata.fs_type = 0x108;
        features.apply(&mut letters)?;
        let ufoz = export(&letters, "Second", "", "ufoz")?;
        let sources = [entry("First.ttf", &ttf, json!({})), entry("Second.ufoz", &ufoz, json!({}))];
        let mut session = crate::Session::new();
        session.execute(CMD, &json!({"sources": sources, "characters": "AB"})).map_err(|error| error.to_string())?;
        let doc = &session.doc().map_err(|error| error.to_string())?.doc;
        assert_eq!(fs_type(&crate::font_export::export_saved(doc, "ttf")?)?, 0x104);
        Ok(())
    }

    /// The faces of one collection file can be several entries, and each gives its own glyphs.
    #[test]
    fn faces_of_one_collection_are_separate_sources() -> Result<(), String> {
        let (first, second) = (boxes("First", "A", [0., 100., 500.], "ttf")?, boxes("Second", "AB", [0., 300., 700.], "ttf")?);
        let packed = craft_font_store::encode_font_collection(&[&first, &second], MAX_FONT_IMPORT_BYTES).map_err(|error| error.to_string())?;
        let mut session = crate::Session::new();
        let face = |index: u32| entry("Family.ttc", &packed, json!({"faceIndex": index, "sha256": craft_font_store::sha256_hex(&packed)}));
        session.execute(CMD, &json!({"sources": [face(0), face(1)], "characters": "AB"})).map_err(|error| error.to_string())?;
        let (_, metrics) = imported(&session)?;
        assert_eq!((metrics[&'A'].advance, metrics[&'B'].advance), (150, 350));

        let shared = json!([face(0), {"sameFileAs": 0, "faceIndex": 1, "characters": "A"}]);
        session.execute(CMD, &json!({"sources": shared})).map_err(|error| error.to_string())?;
        assert_eq!(imported(&session)?.1[&'A'].advance, 350, "the second entry reads the file of the first");
        Ok(())
    }

    /// An import leaves font features out, so an export over any of its fonts asks first.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_export_does_not_replace_any_of_the_imported_fonts_unasked() -> Result<(), String> {
        let folder = crate::tests_links::Folder::new("font-import-several");
        let mut session = crate::Session::new();
        let mut sources = Vec::new();
        for (name, characters) in [("First", "A"), ("Second", "B")] {
            let path = folder.file(&format!("{name}.ttf"));
            std::fs::write(&path, boxes(name, characters, [0., 100., 500.], "ttf")?).map_err(|error| error.to_string())?;
            sources.push(json!({"path": path, "characters": characters}));
        }
        session.execute(CMD, &json!({"sources": sources})).map_err(|error| error.to_string())?;
        for source in &sources {
            let export = json!({"path": source["path"], "format": "ttf"});
            let error = session.execute("document.exportFont", &export).err().ok_or("A source was replaced")?.to_string();
            assert!(error.contains("acknowledgeLoss"), "{error}");
        }
        Ok(())
    }

    /// A list that cannot be imported leaves the drawings alone, and the message names the font.
    #[test]
    fn a_list_of_fonts_is_checked_before_a_drawing_is_made() -> Result<(), String> {
        let font = boxes("First", "AB", [0., 100., 500.], "ttf")?;
        let good = entry("First.ttf", &font, json!({}));
        let own = |characters: &str| entry("First.ttf", &font, json!({"characters": characters}));
        let many: String = ('\u{4e00}'..).take(MAX_IMPORT_GLYPHS + 1).collect();
        let mut session = crate::Session::new();
        for (params, message) in [
            (json!({"sources": [], "characters": "A"}), "Supply a list of 1 to 64 fonts in sources."),
            (json!({"sources": vec![good.clone(); MAX_IMPORT_SOURCES + 1], "characters": "A"}), "Supply a list of 1 to 64 fonts in sources."),
            (json!({"sources": [good], "characters": "A", "path": "x.ttf"}), "Give the font options in the entries of sources."),
            (json!({"sources": [entry("First.ttf", &font, json!({"face": 1}))], "characters": "A"}), "Unknown font import option."),
            (json!({"sources": [{"sameFileAs": 0}], "characters": "A"}), "Give the index of an earlier font in sameFileAs."),
            (
                json!({"sources": [good, entry("First.ttf", &font, json!({"sameFileAs": 0}))], "characters": "A"}),
                "Give a font its own file or sameFileAs, not both.",
            ),
            (json!({"sources": [good]}), "Choose 1 to 256 characters and named glyphs to import."),
            (json!({"sources": [good], "characters": many}), "Choose 1 to 256 characters and named glyphs to import."),
            (json!({"sources": [good], "characters": "AA"}), "Enter distinct characters with visible outlines."),
            (json!({"sources": [good], "characters": "AZ"}), "No font in the list has an outline for this character.\nZ"),
            (json!({"sources": [good], "glyphs": ["a.alt"]}), "No font in the list has a glyph of this name.\na.alt"),
            (json!({"sources": [own("A"), own("A")]}), "Import each glyph from one font.\nA"),
            (json!({"sources": [good, own("C")]}), "The font does not map this character.\nC, First.ttf"),
            (
                json!({"sources": [good, entry("Text.ttf", b"text", json!({}))], "characters": "A"}),
                "Choose a standalone TTF, OTF, WOFF, or WOFF2 font.\nText.ttf",
            ),
            (
                json!({"sources": [entry("First.ttf", &font, json!({"sha256": "old"}))], "characters": "A"}),
                "The selected font changed. Choose it again.\nFirst.ttf",
            ),
        ] {
            let error = session.execute(CMD, &params).err().ok_or_else(|| format!("accepted: {message}"))?.to_string();
            assert!(error.contains(message), "{message}: {error}");
        }
        assert!(session.documents().is_empty());
        Ok(())
    }

    /// The glyphs offered for an import have visible outlines, and each has a picture that stands on the same baseline.
    /// A TrueType bearing is to a control point left of the curve. A drawing that also has other outlines saves the
    /// bearing to the curve, so the glyph stays where its font puts it.
    #[test]
    fn a_curve_beside_other_outlines_keeps_its_place() -> Result<(), String> {
        let mut curve = BezPath::new();
        curve.move_to((40., 0.));
        curve.quad_to((-100., 150.), (40., 300.));
        curve.line_to((220., 300.));
        curve.line_to((220., 0.));
        curve.close_path();
        let edge = curve.bounding_box().x0;
        let first = export(&Letters::from([('A', (curve, 520))]), "Curve", "", "ttf")?;
        let second = boxes("Box", "B", [0., 300., 700.], "otf")?;
        let mut session = crate::Session::new();
        let sources = json!([entry("Curve.ttf", &first, json!({})), entry("Box.otf", &second, json!({}))]);
        let mut bearing = |characters: &str| -> Result<f64, String> {
            session.execute(CMD, &json!({"sources": sources, "characters": characters})).map_err(|error| error.to_string())?;
            Ok(f64::from(imported(&session)?.1[&'A'].left_bearing))
        };
        assert_eq!(bearing("A")?, -100.);
        assert!((bearing("AB")? - edge).abs() <= 1., "the curve starts at {edge}");
        Ok(())
    }

    /// Two contours that cancel each other fill nothing. Such a glyph is not offered, and it comes from the next font.
    #[test]
    fn contours_that_cancel_each_other_are_not_visible() -> Result<(), String> {
        let square = Rect::new(0., 0., 200., 400.).to_path(0.1);
        assert_eq!(face::visible_bounds(&square)?, Some(Rect::new(0., 0., 200., 400.)));
        let mut canceled = square.clone();
        canceled.extend(square.reverse_subpaths());
        assert_eq!(face::visible_bounds(&canceled)?, None);
        Ok(())
    }

    #[test]
    fn browsing_offers_only_glyphs_with_outlines_and_draws_them() -> Result<(), String> {
        let font = FontOutlineBrowse::from_captured("Web.woff2".into(), boxes("Web Font", "AB", [0., 100., 500.], "woff2")?)
            .map_err(|error| error.to_string())?;
        let nominal = font.coverage(0).map_err(|error| error.to_string())?;
        assert!(nominal.characters.contains(&' '), "the font maps the space");
        let offered = font.importable(0).map_err(|error| error.to_string())?;
        assert_eq!((offered.characters.as_slice(), offered.partial), (&['A', 'B'][..], false));
        assert_eq!((font.names(0).family.as_deref(), font.names(0).kind), (Some("Web Font"), "WOFF2"));
        assert!(font.picture(0, &FontGlyph::Character('A')).is_some());
        assert!(font.picture(0, &FontGlyph::Character(' ')).is_none());
        assert!(font.picture(0, &FontGlyph::Named("A".into())).is_none());
        Ok(())
    }

    /// A German name comes before the US English one in a font file, and an Esperanto one needs a table with language tags.
    #[test]
    fn an_import_takes_the_us_english_family_of_a_font_with_localized_names() -> Result<(), String> {
        for language in ["de-DE", "eo"] {
            let mut letters = Letters::from([('A', (Rect::new(30., 0., 220., 500.).to_path(0.1), 300))]);
            let mut features = Features::default();
            let name = LocalizedName { language: language.into(), field: LocalizedField::Family, text: "Afiso".into() };
            assert!(features.metadata.set_localized_name(name)?);
            features.apply(&mut letters)?;
            for format in ["ttf", "otf", "woff", "woff2"] {
                let font = export(&letters, "Poster", "", format)?;
                assert_eq!(import(&font, "A")?.unknown[KEY]["family"], "Poster", "{format} {language}");
                let decoded = face::decoded(&font)?;
                let decoded = FontRef::new(decoded.as_deref().unwrap_or(&font)).map_err(|error| error.to_string())?;
                let localized = decoded.localized_strings(skrifa::string::StringId::FAMILY_NAME).find(|name| name.language() == Some(language));
                assert_eq!(localized.map(|name| name.to_string()).as_deref(), Some("Afiso"), "{format} {language}");
            }
        }
        Ok(())
    }

    /// Half of a surrogate pair stands in the US English family name, so the readable German one is taken.
    #[test]
    fn an_import_passes_over_a_damaged_family_name() -> Result<(), String> {
        let mut letters = Letters::from([('A', (Rect::new(30., 0., 220., 500.).to_path(0.1), 300))]);
        let mut features = Features::default();
        let name = LocalizedName { language: "de-DE".into(), field: LocalizedField::Family, text: "Plakat".into() };
        assert!(features.metadata.set_localized_name(name)?);
        features.apply(&mut letters)?;
        let mut font = export(&letters, "Poster", "", "ttf")?;
        assert_eq!(import(&font, "A")?.unknown[KEY]["family"], "Poster");
        let family: Vec<u8> = "Poster".encode_utf16().flat_map(u16::to_be_bytes).collect();
        while let Some(at) = font.windows(family.len()).position(|bytes| bytes == family) {
            font[at..at + 2].copy_from_slice(&[0xd8, 0]);
        }
        assert_eq!(import(&font, "A")?.unknown[KEY]["family"], "Plakat");
        Ok(())
    }

    /// `font` with trimmed mappings of A and B to these glyphs, and an unused table that is not on a multiple of 4 bytes.
    fn remapped(font: &[u8], mappings: &[[u16; 2]]) -> Result<Vec<u8>, String> {
        use write_fonts::{FontBuilder, types::Tag};
        const UNUSED: Tag = Tag::new(b"zzzz");
        let mut cmap: Vec<u16> = vec![0, mappings.len() as u16];
        for at in 0..mappings.len() {
            // Unicode, the basic plane, and the offset of the mapping after the list.
            cmap.extend([0, 3, 0, (4 + 8 * mappings.len() + 14 * at) as u16]);
        }
        for ids in mappings {
            cmap.extend([6, 14, 0, u16::from(b'A'), 2, ids[0], ids[1]]);
        }
        let cmap: Vec<u8> = cmap.into_iter().flat_map(u16::to_be_bytes).collect();
        let raw = ttf_parser::RawFace::parse(font, 0).map_err(|error| error.to_string())?;
        let mut builder = FontBuilder::new();
        for record in raw.table_records {
            let table = raw.table(record.tag).ok_or("Missing source table")?;
            builder.add_raw(Tag::new(&record.tag.to_bytes()), if record.tag.to_bytes() == *b"cmap" { &cmap } else { table });
        }
        let mut bytes = builder.add_raw(UNUSED, vec![0; 8]).build();
        // A record is 16 bytes with the tag first and the offset of its table 8 bytes in.
        let tables = usize::from(u16::from_be_bytes([bytes[4], bytes[5]]));
        let record = (0..tables).map(|at| 12 + 16 * at).find(|at| bytes[*at..].starts_with(b"zzzz")).ok_or("Missing record")?;
        bytes[record + 11] += 1;
        bytes[record + 15] = 4;
        Ok(bytes)
    }

    /// An import and the glyphs offered for it use every mapping of a font, and pass over glyph 0, which is the box for
    /// a missing character. A font whose table directory is not aligned can be imported and is offered too.
    #[test]
    fn a_character_mapped_to_the_missing_glyph_is_not_in_the_font() -> Result<(), String> {
        let font = boxes("Mapped", "AB", [0., 100., 500.], "ttf")?;
        let face = ttf_parser::Face::parse(&font, 0).map_err(|error| error.to_string())?;
        let id = |ch| face.glyph_index(ch).map(|id| id.0).ok_or("Missing glyph");
        let (a, b) = (id('A')?, id('B')?);
        let offered = |bytes: Vec<u8>| -> Result<_, String> {
            let font = FontOutlineBrowse::from_captured("Mapped.ttf".into(), bytes).map_err(|error| error.to_string())?;
            assert!(font.coverage(0).is_err(), "the strict check rejects the directory");
            font.importable(0).map(|offered| offered.characters.to_vec()).map_err(|error| error.to_string())
        };
        let one = remapped(&font, &[[a, 0]])?;
        assert_eq!(import(&one, "B").err().as_deref(), Some("The font does not map this character.\nB"));
        assert_eq!(import(&one, "A")?.artboards.len(), 1);
        assert_eq!(offered(one)?, ['A']);
        let two = remapped(&font, &[[a, 0], [0, b]])?;
        assert_eq!(import(&two, "AB")?.artboards.len(), 2);
        assert_eq!(offered(two)?, ['A', 'B']);
        Ok(())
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
        let chosen = json!({"sources": [snapshot.import_source(1, "B", &[], None), snapshot.import_source(0, "A", &[], Some(0))]});
        assert!(chosen["sources"][1].get("dataBase64").is_none(), "the bytes are passed once");
        let imported = session.execute(CMD, &chosen).map_err(|error| error.to_string())?;
        assert_eq!(imported["glyphs"], 2);
        assert_eq!(session.documents().len(), before + 1);
        let standalone = json!({"name":"First.ttf", "dataBase64":vectorcraft_format::base64_encode(&first)});
        let single = FontOutlineBrowse::read(&standalone).map_err(|error| error.to_string())?;
        assert!(single.faces().is_none());
        let coverage = single.coverage(0).map_err(|error| error.to_string())?;
        assert!(coverage.characters.contains(&'A') && !coverage.characters.contains(&'B'));
        assert!(single.coverage(1).is_err());
        assert!(single.import_source(0, "A", &[], None).get("faceIndex").is_none());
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
            let browse = FontOutlineBrowse::from_captured(format!("Wide.{format}"), bytes).map_err(|error| error.to_string())?;
            let offered = browse.importable(0).map_err(|error| error.to_string())?;
            assert!(!offered.characters.contains(&'A'), "{format}: the grid offers what an import accepts");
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
    fn removing_a_degenerate_cff_contour_keeps_the_visible_ink_origin() -> Result<(), String> {
        let mut path = Rect::new(0., 0., 200., 400.).to_path(0.1);
        path.extend(BezPath::from_svg("M-100,100 L-100,300 Z").map_err(|error| error.to_string())?);
        let source = export(&Letters::from([('A', (path, 520))]), "Contour Origin", "", "otf")?;
        let face = ttf_parser::Face::parse(&source, 0).map_err(|error| error.to_string())?;
        assert_eq!(face.glyph_hor_side_bearing(face.glyph_index('A').ok_or("Missing A")?), Some(-100));
        let doc = import(&source, "A")?;
        assert_eq!(doc.unknown[KEY]["features"]["glyphMetrics"]["A"]["leftBearing"], 0);
        let features: Features = serde_json::from_value(doc.unknown[KEY]["features"].clone()).map_err(|error| error.to_string())?;
        let mut letters = crate::font_export::collect_with_metrics(&doc, "", 800, false, 50, &features, "otf")?;
        features.apply(&mut letters)?;
        let bytes = export(&letters, "Contour Origin", "", "otf")?;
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

    /// The strokes of such a font are scattered in its stored points. `B` also starts right of the bearing in the font's
    /// table, and `C` takes the advance of its first part.
    #[test]
    fn strokes_that_instructions_place_are_imported_in_place() -> Result<(), String> {
        let bytes = vectorcraft_text::test_fonts::instructed_font().ok_or("Missing font")?;
        for (ch, strokes) in [('A', [0., 100., 300., 400.]), ('B', [50., 150., 300., 400.]), ('C', [0., 100., 300., 400.])] {
            let picture = face::Face::new(&bytes, None)?.picture(ch)?.ok_or("Missing picture")?;
            assert_eq!(picture.bounding_box(), Rect::new(strokes[0], 0., strokes[3], 100.), "{ch}");

            let doc = import(&bytes, &ch.to_string())?;
            let features: Features = serde_json::from_value(doc.unknown[KEY]["features"].clone()).map_err(|error| error.to_string())?;
            let mut letters = collect(&doc, "", 800)?;
            features.apply(&mut letters)?;
            let exported = export(&letters, "Placed Strokes", "", "ttf")?;
            let face = ttf_parser::Face::parse(&exported, 0).map_err(|error| error.to_string())?;
            let id = face.glyph_index(ch).ok_or("Missing exported glyph")?;
            let mut outline = Edges::default();
            face.outline_glyph(id, &mut outline).ok_or("Missing exported outline")?;
            outline.0.sort_by(f32::total_cmp);
            outline.0.dedup();
            assert_eq!(outline.0, strokes.map(|x| x as f32), "{ch}");
            assert_eq!(face.glyph_hor_advance(id), Some(500), "{ch}");
        }
        Ok(())
    }

    /// `D` has more parts than are drawn with instructions.
    #[test]
    fn an_import_warns_of_strokes_that_instructions_could_not_place() -> Result<(), String> {
        use vectorcraft_text::test_fonts::{ENDLESS_PROGRAM, INSTRUCTIONS_OFF_PROGRAM, instructed_font, instructed_font_with_prep};
        let font = instructed_font().ok_or("Missing font")?;
        let failing = instructed_font_with_prep(&ENDLESS_PROGRAM).ok_or("Missing font")?;
        let off = instructed_font_with_prep(&INSTRUCTIONS_OFF_PROGRAM).ok_or("Missing font")?;
        for (bytes, characters, warns) in [(&font, "ABC", false), (&font, "AD", true), (&failing, "A", true), (&off, "AD", false)] {
            let entry = json!({"name": "Strokes.ttf", "dataBase64": vectorcraft_format::base64_encode(bytes), "characters": characters});
            for params in [entry.clone(), json!({"sources": [entry]})] {
                let result = command(&mut crate::Session::default(), &params).map_err(|error| error.to_string())?;
                let warning = result["warning"].as_str().ok_or("Missing warning")?;
                assert!(warning.starts_with(FACE_LIMITATIONS), "{warning}");
                assert_eq!(warning.ends_with(MISPLACED_STROKES), warns, "{characters}: {warning}");
            }
        }
        Ok(())
    }

    /// The horizontal positions of an outline's points.
    #[derive(Default)]
    struct Edges(Vec<f32>);

    impl ttf_parser::OutlineBuilder for Edges {
        fn move_to(&mut self, x: f32, _: f32) {
            self.0.push(x);
        }
        fn line_to(&mut self, x: f32, _: f32) {
            self.0.push(x);
        }
        fn quad_to(&mut self, x1: f32, _: f32, x: f32, _: f32) {
            self.0.extend([x1, x]);
        }
        fn curve_to(&mut self, x1: f32, _: f32, x2: f32, _: f32, x: f32, _: f32) {
            self.0.extend([x1, x2, x]);
        }
        fn close(&mut self) {}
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

    #[test]
    fn import_recenters_drawing_area_on_glyph_artboards() -> std::result::Result<(), String> {
        let path = BezPath::from_svg("M0,0 L200,0 L200,400 L0,400 Z").map_err(|error| error.to_string())?;
        let chars = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
        let letters: [char; 26] = std::array::from_fn(|i| char::from(b'A' + i as u8));
        let source = Letters::from(letters.map(|ch| (ch, (path.clone(), 600))));
        let bytes = export(&source, "Recenter Proof", "", "otf")?;
        let doc = import(&bytes, chars)?;
        assert_eq!(doc.artboards.len(), chars.len());
        assert_eq!(doc.canvas_center, Some(doc.artboards_center()));
        assert!(doc.artboards.iter().all(|b| doc.artboard_fits_drawing_area(b.rect)));
        Ok(())
    }
}
