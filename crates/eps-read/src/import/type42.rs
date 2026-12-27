//! Type 42 fonts' glyphs drawn from the TrueType font they carry, for the type a composite font
//! shows: its glyphs are picked by glyph index, often in a subset font without a character map,
//! so they can't be set again as type in an installed font. The font is the `sfnts` strings
//! joined, each string of odd length ending in a padding byte that isn't part of it (Adobe
//! Technical Note #5012, "The Type 42 Font Format Specification", on the `sfnts` array); a glyph
//! name maps to its glyph index through `CharStrings`.

use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlineGlyphCollection, OutlineGlyphFormat, OutlinePen};
use skrifa::raw::TableProvider;
use skrifa::raw::tables::glyf::{Glyf, Glyph};
use skrifa::raw::tables::loca::Loca;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;

use craft_geom::BezPath;
use skrifa::{FontRef, GlyphId, MetadataProvider};

use super::obj::Obj;

/// Most bytes of TrueType data a Type 42 font may carry.
pub(super) const MAX_FONT: usize = 32 << 20;

/// Most tables a Type 42 font's TrueType font may list. Reading a glyph looks up several tables,
/// and each lookup can go through the whole list. VectorCraft's own limit.
pub(super) const MAX_TABLES: u16 = 256;

/// The TrueType font of a Type 42 font's `sfnts` strings, or `None` when an element isn't a
/// string or the font would be larger than [`MAX_FONT`].
pub(super) fn font_data(sfnts: &[Obj]) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    for s in sfnts {
        let Obj::Str(s) = s else { return None };
        let s = s.borrow();
        let len = s.len() - s.len() % 2;
        if data.len() + len > MAX_FONT {
            return None;
        }
        data.extend_from_slice(s.get(..len).unwrap_or_default());
    }
    Some(data)
}

/// Whether TrueType font `data` lists more than [`MAX_TABLES`] tables. The number of tables follows
/// the four-byte version (OpenType specification, "Table Directory":
/// <https://learn.microsoft.com/en-us/typography/opentype/spec/otff#table-directory>).
pub(super) fn too_many_tables(data: &[u8]) -> bool {
    data.get(4..6).and_then(|b| b.try_into().ok()).map_or(0, u16::from_be_bytes) > MAX_TABLES
}

/// What [`font_data`] visits for `sfnts`: the elements up to the first that isn't a string, and
/// the bytes of those strings (at most [`MAX_FONT`] and one string more).
pub(super) fn font_size(sfnts: &[Obj]) -> (usize, usize) {
    let mut bytes = 0usize;
    for (i, s) in sfnts.iter().enumerate() {
        let Obj::Str(s) = s else { return (i + 1, bytes) };
        bytes = bytes.saturating_add(s.borrow().len());
        if bytes > MAX_FONT {
            return (i + 1, bytes.min(2 * MAX_FONT));
        }
    }
    (sfnts.len(), bytes)
}

/// The TrueType font a Type 42 font carries, with the character each glyph stands for (read
/// when first asked).
pub(super) struct Font {
    pub data: Vec<u8>,
    chars: OnceCell<HashMap<u32, char>>,
    /// The characters glyph names give glyphs the character map doesn't reach, misses too:
    /// a custom `post` name is found by scanning the names before it, so each glyph is looked
    /// up once.
    names: RefCell<HashMap<u32, Option<char>>>,
    /// The work reading the character map did that is not yet counted against the operation
    /// budget (see [`Self::take_char_map_work`]).
    work: Cell<u64>,
}

impl Font {
    pub fn new(data: Vec<u8>) -> Self {
        Self { data, chars: OnceCell::new(), names: RefCell::new(HashMap::new()), work: Cell::new(0) }
    }

    /// Whether [`glyph`] draws glyph `gid`: a `glyf` outline, not glyph 0 or a glyph that the
    /// font's `VARC` table draws.
    pub fn drawn(&self, gid: u32) -> bool {
        FontRef::new(&self.data).is_ok_and(|font| in_glyf(&font, gid))
    }

    /// Whether glyph `gid` is past the last one of the font, as its `maxp` table counts them.
    pub fn is_past_end(&self, gid: u32) -> bool {
        FontRef::new(&self.data).is_ok_and(|font| font.maxp().is_ok_and(|maxp| gid >= u32::from(maxp.num_glyphs())))
    }

    /// The work reading the character map did since last asked: one operation for each mapping
    /// visited, and one for each 16 of its subtables gone through to look a character up.
    pub fn take_char_map_work(&self) -> u64 {
        self.work.take()
    }

    /// The character glyph `gid` stands for: the one the font's character map maps to it
    /// (the lowest, when it maps several), else the one its `post` table's glyph name says
    /// (`uni20AC`, a single character). `None` for a glyph neither names, and for one a symbol
    /// font maps only from, or names only as, its private-use codes (U+F000–U+F0FF), which
    /// aren't characters.
    pub fn char_of(&self, gid: u32) -> Option<char> {
        let chars = self.chars.get_or_init(|| {
            let mut m = HashMap::new();
            if let Ok(font) = FontRef::new(&self.data) {
                for (c, g) in font.charmap().mappings() {
                    self.work.set(self.work.get().saturating_add(1));
                    let Some(c) = char::from_u32(c).filter(|c| is_char(*c)) else {
                        continue;
                    };
                    m.entry(g.to_u32()).and_modify(|e: &mut char| *e = (*e).min(c)).or_insert(c);
                }
            }
            m
        });
        if let Some(c) = chars.get(&gid) {
            return Some(*c);
        }
        if let Some(c) = self.names.borrow().get(&gid) {
            return *c;
        }
        // Finding a custom name reads the names before it: about one operation for every 16.
        self.work.set(self.work.get().saturating_add(u64::from(gid / 16) + 1));
        let c = FontRef::new(&self.data).ok().and_then(|font| {
            let name = font.glyph_names().get(GlyphId::new(gid))?;
            post_name_char(name.as_str())
        });
        self.names.borrow_mut().insert(gid, c);
        c
    }

    /// The glyph the font's character map gives `c`.
    pub fn gid_of(&self, c: char) -> Option<u32> {
        let font = FontRef::new(&self.data).ok()?;
        // Each lookup goes through the list of subtables for the one to read.
        let subtables = font.cmap().map_or(0, |cmap| cmap.encoding_records().len());
        self.work.set(self.work.get().saturating_add(subtables as u64 / 16));
        font.charmap().map(c).map(|g| g.to_u32()).filter(|g| *g != 0)
    }
}

/// Whether character `c`, read from a font's character map or glyph names, is one the glyph
/// stands for: not a symbol font's private-use codes, controls or the soft hyphen, which doesn't
/// show (a hyphen glyph mapped from it is the hyphen's).
fn is_char(c: char) -> bool {
    !('\u{F000}'..='\u{F0FF}').contains(&c) && !c.is_control() && c != '\u{AD}'
}

/// The character `post` table glyph name `name` says (`uni20AC`, a single character), when it
/// says one [`is_char`] accepts.
pub(super) fn post_name_char(name: &str) -> Option<char> {
    let c = super::text::glyph_char(name);
    (c != '\u{2022}' || name == "bullet").then_some(c).filter(|c| is_char(*c))
}

/// Most composite glyphs inside one another in a glyph the font reader (`skrifa`) draws.
const MAX_DEPTH: u32 = 32;
/// Most components with an outline in a glyph the font reader draws.
const MAX_PARTS: usize = 2048;
/// Most points in a glyph the font reader draws.
const MAX_POINTS: usize = 65_535;

/// The operations that reading glyph `gid` of TrueType font `data` counts for: one for each
/// component the glyph and its components list, also those without an outline, and one for each 4
/// points and contours of its simple glyphs, counted again for each composite glyph they are in,
/// which places them again. Known before the glyph is drawn, and also for a glyph that can't be
/// drawn: the count goes through the components as the font reader does and ends where that ends,
/// or as soon as it passes `most`.
pub(super) fn glyph_ops(data: &[u8], gid: u32, most: u64) -> u64 {
    if gid == 0 {
        return 0;
    }
    let Ok(font) = FontRef::new(data) else { return 0 };
    let (Ok(loca), Ok(glyf)) = (font.loca(None), font.glyf()) else { return 0 };
    let mut reading = Reading { loca, glyf, parts: 0, points: 0, work: 0, most: most.saturating_mul(4) };
    if let Some(found) = reading.loca.get(GlyphId::new(gid), &reading.glyf)
        && let Some(glyph) = found.glyph()
    {
        reading.count(glyph, 0);
    }
    reading.work.div_ceil(4)
}

/// A glyph whose data is being counted ([`glyph_ops`]).
struct Reading<'a> {
    loca: Loca<'a>,
    glyf: Glyf<'a>,
    /// Components with an outline so far.
    parts: usize,
    /// Points so far.
    points: usize,
    /// Quarters of an operation so far.
    work: u64,
    /// The quarters of an operation past which the count ends.
    most: u64,
}

impl Reading<'_> {
    /// Counts `glyph`, which is inside `depth` composite glyphs: whether the count goes on after it.
    fn count(&mut self, glyph: &Glyph, depth: u32) -> bool {
        if depth > MAX_DEPTH {
            return false;
        }
        match glyph {
            Glyph::Simple(simple) => {
                let points = simple.num_points();
                self.points += points;
                self.work += (points + simple.end_pts_of_contours().len()) as u64 * u64::from(depth + 1);
                self.points <= MAX_POINTS && self.work <= self.most
            }
            Glyph::Composite(composite) => {
                // The font reader counts the components before it reads any of them. One more than
                // there is work left for ends the count.
                let left = usize::try_from(self.most.saturating_sub(self.work) / 4 + 1).unwrap_or(usize::MAX);
                self.work += 4 * composite.component_glyphs_and_flags().take(left).count() as u64;
                if self.work > self.most {
                    return false;
                }
                for (component, _) in composite.component_glyphs_and_flags() {
                    let Some(found) = self.loca.get(component.into(), &self.glyf) else { return false };
                    let Some(part) = found.glyph() else { continue };
                    self.parts += 1;
                    if self.parts > MAX_PARTS || !self.count(part, depth + 1) {
                        return false;
                    }
                }
                true
            }
        }
    }
}

/// Whether glyph `gid` of `font` is drawn from its `glyf` table ([`Font::drawn`]).
fn in_glyf(font: &FontRef, gid: u32) -> bool {
    let varc = font.varc().and_then(|varc| varc.coverage());
    gid != 0 && font.glyf().is_ok() && !varc.is_ok_and(|coverage| coverage.get(GlyphId::new(gid)).is_some())
}

/// Glyph `gid` of TrueType font `data`: its outline and advance width, in ems (y up), or `None`
/// when the font can't be read. Outlines come from `glyf`. Glyph zero and glyphs covered by
/// `VARC` keep their advance width and draw nothing.
pub(super) fn glyph(data: &[u8], gid: u32) -> Option<(BezPath, f64)> {
    let font = FontRef::new(data).ok()?;
    let upem = f64::from(font.metrics(Size::unscaled(), LocationRef::default()).units_per_em);
    if upem <= 0.0 {
        return None;
    }
    let id = GlyphId::new(gid);
    let mut pen = Pen(BezPath::new(), 1.0 / upem);
    if in_glyf(&font, gid)
        && let Some(g) = OutlineGlyphCollection::with_format(&font, OutlineGlyphFormat::Glyf).and_then(|glyphs| glyphs.get(id))
    {
        // A glyph that can't be drawn draws nothing; its width still moves the next one.
        let _ = g.draw(DrawSettings::unhinted(Size::unscaled(), LocationRef::default()), &mut pen);
    }
    Some((pen.0, advance_units(&font, id) / upem))
}

/// The advance width of glyph `gid` of TrueType font `data`, in ems (0 when it can't be read).
pub(super) fn advance(data: &[u8], gid: u32) -> f64 {
    let Ok(font) = FontRef::new(data) else { return 0.0 };
    let upem = f64::from(font.metrics(Size::unscaled(), LocationRef::default()).units_per_em);
    let w = advance_units(&font, GlyphId::new(gid)) / upem;
    if w.is_finite() { w } else { 0.0 }
}

/// The advance width of glyph `id` of `font` in font units, 0 for a glyph the font doesn't have. The
/// `hmtx` table alone gives it: the font shows at its default instance, whose widths a variable
/// font's other tables don't change.
fn advance_units(font: &FontRef, id: GlyphId) -> f64 {
    let glyphs = font.maxp().map_or(0, |maxp| u32::from(maxp.num_glyphs()));
    if id.to_u32() >= glyphs {
        return 0.0;
    }
    font.hmtx().ok().and_then(|hmtx| hmtx.advance(id)).map_or(0.0, f64::from)
}

/// A pen drawing an outline scaled from font units to ems.
pub(super) struct Pen(pub BezPath, pub f64);

impl OutlinePen for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.0.move_to((f64::from(x) * self.1, f64::from(y) * self.1));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.0.line_to((f64::from(x) * self.1, f64::from(y) * self.1));
    }
    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let s = self.1;
        self.0.quad_to((f64::from(cx0) * s, f64::from(cy0) * s), (f64::from(x) * s, f64::from(y) * s));
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let s = self.1;
        self.0.curve_to((f64::from(cx0) * s, f64::from(cy0) * s), (f64::from(cx1) * s, f64::from(cy1) * s), (f64::from(x) * s, f64::from(y) * s));
    }
    fn close(&mut self) {
        self.0.close_path();
    }
}
