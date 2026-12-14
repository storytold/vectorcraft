//! The import scan reads optional content groups, their states and nesting, and marked content group membership.
//! It also reads path and text overprint parameters, Separation and DeviceN ink names, image transfer
//! functions, and font names from the PDF.
//!
//! hayro-interpret reports a marked-content sequence by its tag alone and skips the content of
//! groups that are off. So each page's content is walked here in the interpreter's order (page
//! content, then form XObjects as they are drawn, skipping what it skips): the k-th `BDC`/`BMC` it
//! reports is the k-th one found here (its tag checks that), and the k-th path it fills or strokes
//! is the k-th one painted here (the page's count checks that). To import content that is off as
//! hidden layers, [`all_on`] gives the file an update that turns every group on.

use std::collections::{HashMap, HashSet};

use siphasher::sip128::{Hasher128, SipHasher13};

use crate::import_color::items;
use craft::pdf::interpret::font::Glyph;
use craft::pdf::interpret::{
    BlendMode, CacheKey, ClipPath, Context, Device, GlyphDrawMode, Image, InterpreterCache, InterpreterSettings, Paint, PathDrawMode, SoftMask,
};
use craft::pdf::syntax::Pdf;
use craft::pdf::syntax::content::TypedIter;
use craft::pdf::syntax::content::ops::TypedInstruction;
use craft::pdf::syntax::object::{Array, Dict, FromBytes, MaybeRef, Name, Object, ObjectIdentifier, Stream, dict_or_stream};
use craft::pdf::syntax::page::{Page, Resources};
use kurbo::{Affine, BezPath, Rect};

use crate::PdfError;
use crate::import_color::ink_names;

/// The interpreter's limit on nested form XObjects.
pub(crate) const MAX_DEPTH: u32 = 50;

/// The most graphics states saved at once (PDF's own limit for nesting is 28; files nest far deeper).
const MAX_STATES: usize = 65_536;
/// The most content operators walked per page (a guard against forms drawn within each other
/// many times over): the art past it can't be told apart by group. A drawing of a million paths
/// takes a few million; the walk reads about 15 million a second, twice as fast as the
/// interpreter draws them.
const MAX_OPS: usize = 64_000_000;
/// The most bytes of form XObject content walked per page, a form drawn again counted again:
/// [`MAX_OPS`] guards content that is mostly operators, this content that isn't (a form of long
/// strings, inline image data or spaces). An operator takes some 10 to 40 bytes (a curve's six
/// numbers about 40), so a page of ordinary content within `MAX_OPS` walks up to about this much;
/// a page that draws a form decoding to 64 MiB a thousand times (#3569, which hung) stops at its
/// 33rd reading. The interpreter reads every form again too, and nothing else bounds what it
/// decodes. (2 GiB: within a 32-bit `usize`, for the web build.)
const MAX_FORM_CONTENT: usize = 2 << 30;
/// The most marked-content sequences noted per page (24 bytes each): past it the rest of the
/// page isn't told apart either.
const MAX_TAGS: usize = 4_000_000;
/// The most groups read.
const MAX_GROUPS: usize = 10_000;
/// Match the interpreter's ordinary content window and maximum incomplete instruction.
const CONTENT_WINDOW: usize = 64 << 10;
const MAX_WINDOW: usize = 256 << 20;
/// The most Separation and DeviceN inks noted per page.
const MAX_INKS: usize = 4096;
/// The most named image declarations kept by nested diagnostic reads on one page.
const MAX_NESTED_IMAGE_NOTES: usize = 1 << 17;
/// The most changes of ink noted per page in the paths, and in the text (24 bytes each).
const MAX_INK_CHANGES: usize = 2_000_000;
/// The deepest layers nest in the configuration's `/Order`.
pub(crate) const MAX_NESTING: usize = 32;

/// An optional content group: a layer.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Ocg {
    pub name: String,
    /// On in the file's default configuration (shown by viewers).
    pub on: bool,
    /// Printed (its print usage isn't off).
    pub print: bool,
    pub locked: bool,
    /// The group it is listed under in the layer order (a sublayer of it).
    pub parent: Option<usize>,
}

/// The file's optional content groups.
#[derive(Default)]
pub(crate) struct Ocgs {
    pub list: Vec<Ocg>,
    index: HashMap<ObjectIdentifier, usize>,
    /// The groups that are off (as the interpreter decides it).
    off: HashSet<ObjectIdentifier>,
    /// The groups whose view state applies when the file opens (an `/AS` entry for viewing).
    view_auto: HashSet<ObjectIdentifier>,
    /// The groups placed in the layer order.
    placed: HashSet<usize>,
}

impl Ocgs {
    /// The groups listed in the catalog's `/OCProperties`, with their default states.
    pub fn read(pdf: &Pdf) -> Self {
        let mut o = Self::default();
        let xref = pdf.xref();
        let Some(props) = xref.get::<Dict<'_>>(xref.root_id()).and_then(|c| c.get::<Dict<'_>>(b"OCProperties")) else {
            return o;
        };
        let config = props.get::<Dict<'_>>(b"D").unwrap_or_default();
        let refs = |d: &Dict<'_>, key: &[u8]| -> Vec<ObjectIdentifier> {
            d.get::<Array<'_>>(key)
                .map(|a| items(&a).filter_map(|i| i.as_obj_ref()).map(ObjectIdentifier::from).take(MAX_GROUPS).collect())
                .unwrap_or_default()
        };
        let all = refs(&props, b"OCGs");
        if config.get::<Name<'_>>(b"BaseState").is_some_and(|n| n.as_ref() == b"OFF") {
            o.off.extend(all.iter().copied());
        }
        for id in refs(&config, b"ON") {
            o.off.remove(&id);
        }
        o.off.extend(refs(&config, b"OFF"));
        let auto = config.get::<Array<'_>>(b"AS").map(|a| a.iter::<Dict<'_>>().take(MAX_GROUPS).collect::<Vec<_>>()).unwrap_or_default();
        for d in auto.iter().filter(|d| d.get::<Name<'_>>(b"Event").is_some_and(|e| e.as_ref() == b"View")) {
            o.view_auto.extend(refs(d, b"OCGs"));
        }
        let locked: HashSet<_> = refs(&config, b"Locked").into_iter().collect();
        for id in all {
            if let Some(d) = xref.get::<Dict<'_>>(id) {
                o.add(id, &d, locked.contains(&id));
            }
        }
        if let Some(order) = config.get::<Array<'_>>(b"Order") {
            o.nest(&order, None, 0, xref, &mut 0);
        }
        o
    }

    /// Read the layer order `order` (listed under group `parent`): a group followed by an array
    /// lists that array's groups as its sublayers; an array starting with a label lists its
    /// groups under the label, which isn't a group (they go under `parent`). A group listed twice
    /// stays where it is first listed. `seen`: the entries read so far.
    fn nest(&mut self, order: &Array<'_>, parent: Option<usize>, depth: usize, xref: &craft::pdf::syntax::xref::XRef, seen: &mut usize) {
        let mut prev = None;
        for item in items(order) {
            *seen += 1;
            if *seen > 4 * MAX_GROUPS {
                return;
            }
            let sub = match item {
                MaybeRef::Ref(r) => {
                    let id = ObjectIdentifier::from(r);
                    let sub = xref.get::<Array<'_>>(id);
                    if sub.is_none() {
                        prev = self.place(id, parent);
                    }
                    sub
                }
                MaybeRef::NotRef(o) => o.into_array(),
            };
            if let Some(sub) = sub
                && depth < MAX_NESTING
            {
                let label = matches!(items(&sub).next(), Some(MaybeRef::NotRef(Object::String(_))));
                let under = prev.take().filter(|_| !label).or(parent);
                self.nest(&sub, under, depth + 1, xref, seen);
            }
        }
    }

    /// Put group `id` under `parent` in the layer order → its index, unless it isn't a group or
    /// is already placed. Each group is placed after its parent, so the nesting has no cycles.
    fn place(&mut self, id: ObjectIdentifier, parent: Option<usize>) -> Option<usize> {
        let i = *self.index.get(&id)?;
        let placed = self.placed.insert(i);
        let g = self.list.get_mut(i).filter(|_| placed)?;
        g.parent = parent;
        Some(i)
    }

    /// Note group `id` (its dictionary `d`) → its index.
    fn add(&mut self, id: ObjectIdentifier, d: &Dict<'_>, locked: bool) -> usize {
        if let Some(i) = self.index.get(&id) {
            return *i;
        }
        let name = d.get::<craft::pdf::syntax::object::String<'_>>(b"Name").map(|s| text_string(s.as_bytes())).unwrap_or_default();
        let print = usage(d, b"Print", b"PrintState") != Some(false);
        // A view state applies when the configuration says so on opening; an off one hides the
        // group all the same (it says how the group is meant to be seen).
        let view = usage(d, b"View", b"ViewState");
        let on = match view {
            Some(v) if self.view_auto.contains(&id) => v,
            Some(false) => false,
            _ => !self.off.contains(&id),
        };
        let name = if name.is_empty() { format!("Layer {}", self.list.len() + 1) } else { name };
        self.list.push(Ocg { name, on, print, locked, parent: None });
        self.index.insert(id, self.list.len() - 1);
        self.list.len() - 1
    }

    /// Does the interpreter leave out the art of some group (off in the default configuration)?
    pub fn skips_any(&self) -> bool {
        self.index.keys().any(|id| self.off.contains(id))
    }

    /// The group content marked with `/OC` (`d`: the group or membership dictionary, `id` its
    /// object) belongs to: a membership dictionary's first group.
    fn group_of(&mut self, d: &Dict<'_>, id: ObjectIdentifier, xref: &craft::pdf::syntax::xref::XRef) -> Option<usize> {
        if d.get::<Name<'_>>(b"Type").is_some_and(|t| t.as_ref() == b"OCMD") {
            let first = d.get::<Array<'_>>(b"OCGs").and_then(|a| items(&a).find_map(|i| i.as_obj_ref())).or_else(|| d.get_ref(b"OCGs"))?;
            let id = ObjectIdentifier::from(first);
            return self.note(id, &xref.get::<Dict<'_>>(id)?);
        }
        self.note(id, d)
    }

    /// The index of group `id` (dictionary `d`), noted if new (up to [`MAX_GROUPS`]).
    fn note(&mut self, id: ObjectIdentifier, d: &Dict<'_>) -> Option<usize> {
        match self.index.get(&id) {
            Some(i) => Some(*i),
            None => (self.list.len() < MAX_GROUPS).then(|| self.add(id, d, false)),
        }
    }
}

/// The state (`ON` → true, `OFF` → false) group `d`'s usage `category` gives in `key`.
fn usage(d: &Dict<'_>, category: &[u8], key: &[u8]) -> Option<bool> {
    let state = d.get::<Dict<'_>>(b"Usage")?.get::<Dict<'_>>(category)?.get::<Name<'_>>(key)?;
    match state.as_ref() {
        b"ON" => Some(true),
        b"OFF" => Some(false),
        _ => None,
    }
}

/// A PDF text string: UTF-16 (with its byte order mark), UTF-8 (with one) or PDFDocEncoding
/// (ISO 32000-1 Annex D, Table D.2).
pub(crate) fn text_string(b: &[u8]) -> String {
    if let Some(rest) = b.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = rest.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect();
        return String::from_utf16_lossy(&units);
    }
    if let Some(rest) = b.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    b.iter().map(|&c| pdf_doc_char(c)).collect()
}

/// Byte `c` of a PDFDocEncoding string. It matches Latin-1 except at 0x18 to 0x1F (accents) and
/// 0x80 to 0xA0 (punctuation, ligatures, letters and the euro sign); 0x9F has no character and
/// stays as it is.
fn pdf_doc_char(c: u8) -> char {
    const ACCENTS: [char; 8] = ['\u{2D8}', '\u{2C7}', '\u{2C6}', '\u{2D9}', '\u{2DD}', '\u{2DB}', '\u{2DA}', '\u{2DC}'];
    const HIGH: [char; 33] = [
        '\u{2022}', '\u{2020}', '\u{2021}', '\u{2026}', '\u{2014}', '\u{2013}', '\u{192}', '\u{2044}', '\u{2039}', '\u{203A}', '\u{2212}',
        '\u{2030}', '\u{201E}', '\u{201C}', '\u{201D}', '\u{2018}', '\u{2019}', '\u{201A}', '\u{2122}', '\u{FB01}', '\u{FB02}', '\u{141}', '\u{152}',
        '\u{160}', '\u{178}', '\u{17D}', '\u{131}', '\u{142}', '\u{153}', '\u{161}', '\u{17E}', '\u{9F}', '\u{20AC}',
    ];
    let mapped = match c {
        0x18..=0x1F => ACCENTS.get(usize::from(c - 0x18)),
        0x80..=0xA0 => HIGH.get(usize::from(c - 0x80)),
        _ => None,
    };
    mapped.copied().unwrap_or(char::from(c))
}

/// Calculate a 128-bit siphash of a value, matching hayro-interpret's `hash128`.
pub(crate) fn hash128<T: std::hash::Hash + ?Sized>(value: &T) -> u128 {
    let mut state = SipHasher13::new();
    value.hash(&mut state);
    state.finish128().as_u128()
}

/// An image's dictionary and object identity. Separate XObjects may have byte-identical
/// dictionaries while holding different samples. Inline samples are added by the caller.
pub(crate) fn image_key(st: &Stream<'_>) -> u128 {
    let key = st.cache_key();
    st.dict().obj_id().map_or(key, |id| hash128(&(key, id)))
}

/// Named mixed-ink images found in a pattern cell, and the shallowest scan depth.
pub(crate) struct PatternImages {
    depth: u32,
    pub images: HashSet<u128>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ImageScope {
    Pattern(u128),
    Type3(u128),
    Mask(ObjectIdentifier),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum NestedImageRead {
    Type3Procedure(u128, u128),
    Mask(usize),
}

/// One image can recur in more than one form under the same outer scope.
#[derive(Default)]
struct ScopedImageSpaces {
    mixed: HashSet<u128>,
    other: HashSet<u128>,
}

#[derive(Clone)]
struct SelectedType3<'p> {
    font: Dict<'p>,
    select: Vec<u8>,
    resources: Resources<'p>,
}

#[derive(Clone)]
struct MaskReading<'p> {
    id: ObjectIdentifier,
    luminosity: bool,
    stream: Stream<'p>,
    resources: Resources<'p>,
}

#[derive(Clone, Copy, Default)]
struct ImageState {
    font: Option<u128>,
    mask: Option<(usize, u32)>,
    text_mode: i64,
}

#[derive(Default)]
struct NestedImageWarnings {
    mixed: HashSet<u128>,
    conflicting: HashSet<u128>,
}

impl NestedImageWarnings {
    fn record(&mut self, spaces: ScopedImageSpaces) {
        for key in spaces.mixed {
            if spaces.other.contains(&key) {
                self.conflicting.insert(key);
            } else {
                self.mixed.insert(key);
            }
        }
    }

    fn warning(&self, key: u128) -> Option<&'static str> {
        nested_image_note(self.mixed.contains(&key) || self.conflicting.contains(&key), self.conflicting.contains(&key))
    }
}

struct Type3ImageFont<'p> {
    /// Use the same font selection that the page or nested artwork uses.
    select: Vec<u8>,
    resources: Resources<'p>,
    encoding: HashMap<u8, Name<'p>>,
    procedures: HashMap<u128, NestedImageWarnings>,
}

/// One page as the interpreter walks it.
#[derive(Default)]
pub(crate) struct Scan<'p> {
    /// Each marked-content sequence: its tag ([`tag_key`]) and the group (index into
    /// [`Ocgs::list`]) it marks.
    pub tags: Vec<(u64, Option<usize>)>,
    /// Content was incomplete or a scan limit was reached. No document may be returned from
    /// this scan, since its routing no longer describes every object the interpreter draws.
    pub cut: bool,
    /// Each fill and each stroke of a path the interpreter draws (a fill-and-stroke operator is
    /// a fill, then a stroke; `sh` is a fill): whether it overprints.
    pub paints: Vec<bool>,
    /// How the text shown before each of [`Self::paints`] (since the one before it) overprints,
    /// and last the text after them all: one more entry than `paints`.
    pub texts: Vec<TextOverprint>,
    /// Something on the page overprints (when nothing does, the overprint flags in `paints` and
    /// `texts` aren't read).
    pub overprints: bool,
    /// Something overprints with overprint mode 0, where a `DeviceCMYK` colour's zero components
    /// knock out; the document's overprint is the nonzero one (mode 1).
    pub zero_mode: bool,
    /// The images the page draws (image XObjects by object, inline images as `None`), each with
    /// whether it is drawn where a `/DefaultCMYK` is in scope, which replaces DeviceCMYK there
    /// (ISO 32000-2 §8.6.5.6). An image drawn both ways is `true`.
    pub cmyk_defaults: HashMap<Option<ObjectIdentifier>, bool>,
    /// Named image spaces resolved in their resource scopes, by stream key. A conflicting
    /// resolution is left to the interpreter rather than preserving inks from the wrong scope.
    pub image_spaces: HashMap<u128, Option<Object<'p>>>,
    /// Mixed images drawn by each tiling cell, resolved in the cell and form resource scopes.
    /// Diagnostic only: these readings never enter the page's paint or image caches.
    pub pattern_mixed_images: HashMap<u128, PatternImages>,
    // A mask group can be selected in several resource scopes. Classify only the selections
    // that reach a paint before combining warnings for the page's import report.
    mask_image_warnings: HashMap<ObjectIdentifier, NestedImageWarnings>,
    type3_image_spaces: HashMap<u128, Type3ImageFont<'p>>,
    /// Interpreter glyph key to font and glyph procedure.
    type3_image_glyphs: HashMap<u128, (u128, u128)>,
    /// An Indexed color space is incomplete, possibly preventing any image callback.
    pub incomplete_indexed_images: bool,
    /// Images require transfer-aware decoding on this page.
    pub has_transfer_images: bool,
    /// The colorant names of the Separation and DeviceN spaces the page sets (`cs`, `CS`), and of
    /// those of the shading patterns it sets (`scn`, `SCN`) and of the shadings it draws (`sh`),
    /// each once (none when the page uses more than [`MAX_INKS`] inks or changes ink more than
    /// [`MAX_INK_CHANGES`] times).
    pub inks: Vec<Vec<String>>,
    /// The inks each of [`Self::paints`] is painted in.
    paint_inks: Changes<Inks>,
    /// The inks of the text before each of [`Self::paints`], counted as [`Self::texts`] is: of its
    /// fills and of its strokes (indices into [`Self::inks`]), where all of its text shown in an
    /// ink is shown in the same one.
    text_inks: Changes<[Option<u32>; 2]>,
    /// Type 3 glyph cache key -> (font cache key, whether font has /ToUnicode).
    pub type3_cache_map: HashMap<u128, (u128, bool)>,
}

impl Scan<'_> {
    pub(crate) fn nested_image_warning(&self, scope: Option<ImageScope>, key: u128) -> Option<&'static str> {
        match scope? {
            ImageScope::Pattern(pattern) => self.pattern_mixed_images.get(&pattern)?.images.contains(&key).then_some(MIXED_NESTED_IMAGE),
            ImageScope::Mask(mask) => self.mask_image_warnings.get(&mask)?.warning(key),
            ImageScope::Type3(glyph) => {
                let (font, procedure) = self.type3_image_glyphs.get(&glyph)?;
                self.type3_image_spaces.get(font)?.procedures.get(procedure)?.warning(key)
            }
        }
    }
}

impl<'p> Scan<'p> {
    /// Type 3 glyph IDs are assigned by the interpreter as names are encountered. Ask the
    /// same font cache for the keys of encoded procedures before drawing the page. The probe
    /// receives glyph callbacks without interpreting any glyph artwork.
    pub(crate) fn bind_type3_image_glyphs(
        &mut self,
        xref: &'p craft::pdf::syntax::xref::XRef,
        cache: &InterpreterCache<'p>,
        settings: &InterpreterSettings,
    ) {
        if self.type3_image_spaces.is_empty() {
            return;
        }
        let settings =
            InterpreterSettings { warning_sink: std::sync::Arc::new(|_| {}), extended_warning_sink: std::sync::Arc::new(|_| {}), ..settings.clone() };
        let mut ctx = Context::new(Affine::IDENTITY, Rect::new(0.0, 0.0, 1.0, 1.0), cache, xref, settings);
        for (&font, reading) in &self.type3_image_spaces {
            if reading.procedures.is_empty() || reading.select.is_empty() {
                continue;
            }
            let mut codes: Vec<_> = reading.encoding.iter().collect();
            codes.sort_unstable_by_key(|&(&code, _)| code);
            let Some(keys) = probe_glyph_keys(&reading.select, codes.iter().map(|&(&code, _)| code), &reading.resources, &mut ctx) else { continue };
            for ((_, name), key) in codes.into_iter().zip(keys) {
                if let Some(key) = key {
                    self.type3_image_glyphs.insert(key, (font, hash128(name.as_str())));
                }
            }
        }
    }
}

/// Ask the interpreter for its own base encoding. In a synthetic font, assign
/// procedure names to half the codes with Differences and compare their glyph
/// keys to the untouched half. Swap the halves to cover all 256 base codes.
fn base_procedures<'p>(base: &Name<'_>, names: &[Name<'p>], xref: &craft::pdf::syntax::xref::XRef, parent: &Resources<'_>) -> HashMap<u8, Name<'p>> {
    use std::io::Write as _;

    const HALF: usize = 128;
    let mut encoding = HashMap::new();
    for (assigned, untouched) in [(0..=127, 128..=255), (128..=255, 0..=127)] {
        let start = assigned.start();
        for names in names.chunks(HALF) {
            let mut dict = b"<< /Font << /Probe << /Subtype /Type3 /FirstChar 0 /LastChar 0 /Widths [1000] /Encoding << /BaseEncoding /".to_vec();
            dict.extend_from_slice(base.as_ref());
            if write!(dict, " /Differences [{start}").is_err() {
                continue;
            }
            for name in names {
                dict.extend_from_slice(b" /");
                escape_name(&mut dict, name.as_ref());
            }
            dict.extend_from_slice(b"] >> >> >> >>");
            let Some(dict) = Dict::from_bytes(&dict) else { continue };
            let resources = Resources::from_scope(Some(dict), parent.clone());
            let cache = InterpreterCache::new();
            let mut ctx = Context::new(Affine::IDENTITY, Rect::new(0.0, 0.0, 1.0, 1.0), &cache, xref, InterpreterSettings::default());
            let assigned = assigned.clone().take(names.len());
            let Some(keys) = probe_glyph_keys(b"BT /Probe 1 Tf", assigned.chain(untouched.clone()), &resources, &mut ctx) else { continue };
            let (assigned, keys) = keys.split_at(names.len());
            let names_by_key: HashMap<_, _> = assigned.iter().zip(names).filter_map(|(&key, name)| Some((key?, name))).collect();
            for (code, key) in untouched.clone().zip(keys) {
                if let Some(&name) = key.and_then(|key| names_by_key.get(&key)) {
                    encoding.insert(code, name.clone());
                }
            }
        }
    }
    encoding
}

fn probe_glyph_keys<'p>(
    select: &[u8],
    codes: impl Iterator<Item = u8>,
    resources: &Resources<'p>,
    ctx: &mut Context<'p>,
) -> Option<Vec<Option<u128>>> {
    use std::io::Write as _;

    let mut content = select.to_vec();
    content.extend_from_slice(b" <");
    let mut count = 0;
    for code in codes {
        write!(content, "{code:02X}").ok()?;
        count += 1;
    }
    content.extend_from_slice(b"> Tj ET");
    let mut probe = GlyphKeys(Vec::with_capacity(count));
    craft::pdf::interpret::interpret(TypedIter::new(&content), resources, ctx, &mut probe);
    (probe.0.len() == count).then_some(probe.0)
}

struct GlyphKeys(Vec<Option<u128>>);

impl<'p> Device<'p> for GlyphKeys {
    fn set_soft_mask(&mut self, _: Option<SoftMask<'p>>) {}
    fn set_blend_mode(&mut self, _: BlendMode) {}
    fn draw_path(&mut self, _: &BezPath, _: Affine, _: &Paint<'p>, _: &PathDrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'p>>, _: BlendMode) {}
    fn draw_glyph(&mut self, glyph: &Glyph<'p>, _: Affine, _: Affine, _: &Paint<'p>, _: &GlyphDrawMode) {
        self.0.push(match glyph {
            Glyph::Type3(glyph) => Some(glyph.cache_key()),
            Glyph::Outline(_) => None,
        });
    }
    fn draw_image(&mut self, _: Image<'p, '_>, _: Affine) {}
    fn pop_clip_path(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

const MIXED_NESTED_IMAGE: &str = "mixed DeviceN images with unsupported graphics state use their alternate appearance";

fn nested_image_note(mixed: bool, other: bool) -> Option<&'static str> {
    match (mixed, other) {
        (true, true) => Some("an image has conflicting nested resource color spaces; its inks could not be preserved"),
        (true, false) => Some(MIXED_NESTED_IMAGE),
        (false, _) => None,
    }
}

impl Scan<'_> {
    /// The colorant names of the ink the walk found `at` painted in: a path's, or the fills' (the
    /// `stroke`s') of the text before a path. `pattern`: the interpreter paints with a pattern,
    /// whose shading's ink it is (text painted with one isn't followed); else the color space's.
    pub fn ink(&self, at: Walked, stroke: bool, pattern: bool) -> Option<&[String]> {
        let i = match at {
            Walked::Path(k) => {
                let inks = self.paint_inks.at(k);
                if pattern { inks.pattern } else { inks.space }
            }
            Walked::Text(_) if pattern => None,
            Walked::Text(k) => self.text_inks.at(k)[usize::from(stroke)],
        }?;
        self.inks.get(usize::try_from(i).ok()?).map(Vec::as_slice)
    }
}

/// The inks a fill or a stroke paints in (indices into [`Scan::inks`]): that of the color space
/// set last (`cs`, `CS`), and that of the shading of the pattern named last (`scn`, `SCN`). The
/// interpreter's paint, a color or a pattern, says which of the two it is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Inks {
    space: Option<u32>,
    pattern: Option<u32>,
}

/// What the interpreter draws, counted as the walk counts it.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Walked {
    /// The `k`-th path ([`Scan::paints`]).
    Path(usize),
    /// The text shown before the `k`-th path ([`Scan::texts`]).
    Text(usize),
}

/// A value for each index from 0, kept as the indices where it changes (the default before the
/// first).
#[derive(Default)]
struct Changes<T>(Vec<(usize, T)>);

impl<T: Copy + Default + PartialEq> Changes<T> {
    /// The value is `v` from index `at` on (`at` past the indices set before). `false`: the value
    /// changes there and [`MAX_INK_CHANGES`] changes are kept already, so this one isn't kept.
    fn set(&mut self, at: usize, v: T) -> bool {
        if self.0.last().map_or(T::default(), |(_, last)| *last) == v {
            return true;
        }
        if self.0.len() >= MAX_INK_CHANGES {
            return false;
        }
        self.0.push((at, v));
        true
    }

    /// The value at index `k`.
    fn at(&self, k: usize) -> T {
        let n = self.0.partition_point(|(at, _)| *at <= k);
        n.checked_sub(1).and_then(|i| self.0.get(i)).map_or(T::default(), |(_, v)| *v)
    }
}

/// The ink of the text shown between two painted paths: of its fills, or of its strokes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum RunInk {
    /// No text is shown in an ink.
    #[default]
    None,
    /// All of the text shown in an ink is shown in this one.
    One(u32),
    /// Text is shown in several inks, which can't be told apart by glyph.
    Several,
}

impl RunInk {
    /// With more text shown in `ink` (`None`: in no ink).
    fn and(self, ink: Option<u32>) -> Self {
        match (self, ink) {
            (_, None) => self,
            (Self::None, Some(i)) => Self::One(i),
            (Self::One(j), Some(i)) if i == j => self,
            _ => Self::Several,
        }
    }

    fn ink(self) -> Option<u32> {
        match self {
            Self::One(i) => Some(i),
            _ => None,
        }
    }
}

/// How the text shown between two painted paths overprints.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum TextOverprint {
    /// No text is shown there.
    #[default]
    None,
    /// All of it is shown with these parameters.
    All { fill: bool, stroke: bool },
    /// Text is shown with different parameters, which can't be told apart by glyph.
    Mixed,
}

/// This tracks overprint parameters (ISO 32000-1 §8.6.7; `OP`, `op` and `OPM` in Table 58),
/// fill and stroke inks, and transfer functions for images.
#[derive(Clone, Copy, Default)]
struct State {
    stroke: bool,
    fill: bool,
    /// Overprint mode 1 (nonzero overprint).
    nonzero: bool,
    /// The inks of fills and of strokes.
    inks: [Inks; 2],
    transfer: bool,
    variable_storage: bool,
    images: ImageState,
}

/// A marked-content tag as [`Scan::tags`] keeps it: its FNV-1a hash (the tags are only compared,
/// and a page can have millions).
pub(crate) fn tag_key(tag: &[u8]) -> u64 {
    tag.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// [`MAX_OPS`], lowered by tests that need a page past it.
#[cfg(not(test))]
fn max_ops() -> usize {
    MAX_OPS
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_MAX_OPS: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_OPS) };
}

#[cfg(test)]
fn max_ops() -> usize {
    TEST_MAX_OPS.with(std::cell::Cell::get)
}

#[cfg(not(test))]
fn max_window() -> usize {
    MAX_WINDOW
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_MAX_WINDOW: std::cell::Cell<usize> = const { std::cell::Cell::new(MAX_WINDOW) };
}

#[cfg(test)]
fn max_window() -> usize {
    TEST_MAX_WINDOW.with(std::cell::Cell::get)
}

pub(crate) fn incomplete_content() -> PdfError {
    PdfError::Parse("PDF content is incomplete or exceeds the reader's limits; no document was imported".into())
}

/// Whitespace and comments after the final instruction do not make an incomplete tail.
fn blank_tail(mut bytes: &[u8]) -> bool {
    loop {
        let first = bytes.iter().position(|b| !matches!(b, 0 | 9 | 10 | 12 | 13 | 32)).unwrap_or(bytes.len());
        bytes = bytes.get(first..).unwrap_or_default();
        if bytes.first() == Some(&b'%') {
            let end = bytes.iter().position(|b| matches!(b, b'\r' | b'\n')).unwrap_or(bytes.len());
            bytes = bytes.get(end..).unwrap_or_default();
        } else {
            return bytes.is_empty();
        }
    }
}

fn resource_key(res: &Resources<'_>) -> u128 {
    hash128(&(
        res.color_spaces.cache_key(),
        res.x_objects.cache_key(),
        res.fonts.cache_key(),
        res.patterns.cache_key(),
        res.ext_g_states.cache_key(),
        res.parent().map(resource_key),
    ))
}

fn paints_under_mask(op: &TypedInstruction<'_, '_>) -> bool {
    matches!(
        op,
        TypedInstruction::InlineImage(_)
            | TypedInstruction::FillPathEvenOdd(_)
            | TypedInstruction::FillPathNonZero(_)
            | TypedInstruction::FillPathNonZeroCompatibility(_)
            | TypedInstruction::StrokePath(_)
            | TypedInstruction::CloseAndStrokePath(_)
            | TypedInstruction::FillAndStrokeEvenOdd(_)
            | TypedInstruction::FillAndStrokeNonZero(_)
            | TypedInstruction::CloseFillAndStrokeEvenOdd(_)
            | TypedInstruction::CloseFillAndStrokeNonZero(_)
            | TypedInstruction::Shading(_)
    )
}

pub(crate) struct Walker<'w, 'p> {
    ocgs: &'w mut Ocgs,
    /// The groups that are off for the interpreter (none once [`all_on`] turned them on).
    off: HashSet<ObjectIdentifier>,
    xref: &'p craft::pdf::syntax::xref::XRef,
    pub(crate) fonts: &'w mut FontNames,
    /// The font dictionaries ([`Dict::cache_key`]) whose fonts were noted: a form drawn again with
    /// the same resources isn't read for its fonts again.
    pub(crate) font_dicts: HashSet<u128>,
    visible: Vec<bool>,
    ops: usize,
    max_ops: usize,
    max_form_bytes: usize,
    /// The bytes of form content walked so far ([`MAX_FORM_CONTENT`]).
    form_content: usize,
    /// Separate budgets keep nested-image diagnostics out of the page alignment walk.
    nested_content: usize,
    nested_ops: usize,
    nested_image_notes: usize,
    /// Deduplicate nested readings in a resource scope, including recursive masks and fonts.
    nested_image_reads: HashMap<(NestedImageRead, u128), u32>,
    selected_fonts: HashMap<u128, SelectedType3<'p>>,
    type3_base_names: usize,
    mask_indices: HashMap<(ObjectIdentifier, bool, u128), usize>,
    masks: Vec<MaskReading<'p>>,
    out: Scan<'p>,
    /// A form XObject hidden by its own optional content was met.
    hidden_form: bool,
    /// The saved graphics states' overprint parameters and inks, the current one last, pushed and
    /// popped as the interpreter does its states.
    states: Vec<State>,
    /// The `q`s past [`MAX_STATES`] whose `Q` has not come.
    unkept: usize,
    transfer_seen: bool,
    transfer_restore_uncertain: bool,
    /// The text shown since the last painted path.
    text: TextOverprint,
    /// The inks of the text shown since the last painted path: of its fills, of its strokes.
    text_inks: [RunInk; 2],
    /// The index in [`Scan::inks`] of each list of colorant names.
    ink_index: HashMap<Vec<String>, u32>,
    /// More inks or changes of ink than are kept: the page's inks are left out.
    inks_cut: bool,
}

impl<'p> Walker<'_, 'p> {
    fn is_visible(&self) -> bool {
        self.visible.last().copied().unwrap_or(true)
    }

    fn begin(&mut self, on: bool) {
        let v = self.is_visible() && on;
        self.visible.push(v);
    }

    /// Enter optional content `d` (object `id`): a group, or a membership dictionary whose policy
    /// decides from its groups.
    fn begin_oc(&mut self, d: &Dict<'_>, id: Option<ObjectIdentifier>) {
        let membership = id.is_none() || d.get::<Name<'_>>(b"Type").is_some_and(|t| t.as_ref() == b"OCMD");
        let on = match id {
            Some(id) if !membership => !self.off.contains(&id),
            _ => {
                let ids: Vec<ObjectIdentifier> = match d.get::<Array<'_>>(b"OCGs") {
                    Some(a) => items(&a).filter_map(|i| i.as_obj_ref()).map(ObjectIdentifier::from).collect(),
                    None => d.get_ref(b"OCGs").map(ObjectIdentifier::from).into_iter().collect(),
                };
                let on = |i: &ObjectIdentifier| !self.off.contains(i);
                ids.is_empty()
                    || match d.get::<Name<'_>>(b"P").as_deref() {
                        Some(b"AllOn") => ids.iter().all(on),
                        Some(b"AnyOff") => !ids.iter().all(on),
                        Some(b"AllOff") => !ids.iter().any(on),
                        _ => ids.iter().any(on),
                    }
            }
        };
        self.begin(on);
    }

    fn state(&self) -> State {
        self.states.last().copied().unwrap_or_default()
    }

    fn save(&mut self) {
        self.transfer_restore_uncertain |= self.states.len() >= 4096 || self.state().variable_storage;
        // Past this many nested states the new ones are not kept (a stream of `q` is cheap to write
        // and holds a state each); their `Q`s are counted off first.
        if self.states.len() >= MAX_STATES {
            self.unkept = self.unkept.saturating_add(1);
            return;
        }
        self.states.push(self.state());
    }

    /// The interpreter never pops its first state.
    fn restore(&mut self) {
        if self.unkept > 0 {
            self.unkept -= 1;
        } else if self.states.len() > 1 {
            self.states.pop();
        }
    }

    fn overprinting(&mut self, on: bool) {
        self.out.overprints |= on;
        self.out.zero_mode |= on && !self.state().nonzero;
    }

    /// The interpreter draws a path: a fill (or a `stroke`) of the current one.
    fn painted(&mut self, stroke: bool) {
        if !self.is_visible() {
            return;
        }
        let s = self.state();
        self.paint_mask(s.images);
        let on = if stroke { s.stroke } else { s.fill };
        self.overprinting(on);
        let k = self.out.paints.len();
        self.out.paints.push(on);
        self.out.texts.push(std::mem::take(&mut self.text));
        self.inks_cut |= !self.out.paint_inks.set(k, s.inks[usize::from(stroke)]);
        self.inks_cut |= !self.out.text_inks.set(k, std::mem::take(&mut self.text_inks).map(RunInk::ink));
    }

    /// The interpreter shows text.
    fn shown(&mut self, op: &TypedInstruction<'_, '_>, res: &Resources<'p>, depth: u32) {
        if !self.is_visible() {
            return;
        }
        let s = self.state();
        self.text_images(s.images, op, res, depth);
        self.overprinting(s.fill || s.stroke);
        let now = TextOverprint::All { fill: s.fill, stroke: s.stroke };
        self.text = if self.text == TextOverprint::None || self.text == now { now } else { TextOverprint::Mixed };
        // Text painted with a pattern isn't followed, so only the color spaces' inks count.
        for (run, inks) in self.text_inks.iter_mut().zip(s.inks) {
            *run = run.and(inks.space);
        }
    }

    /// The color space of fills (or of `stroke`s) is in ink `ink` from now on.
    fn set_space(&mut self, stroke: bool, ink: Option<u32>) {
        if let Some(s) = self.states.last_mut() {
            s.inks[usize::from(stroke)].space = ink;
        }
    }

    /// The pattern of fills (or of `stroke`s) is in ink `ink` from now on.
    fn set_pattern(&mut self, stroke: bool, ink: Option<u32>) {
        if let Some(s) = self.states.last_mut() {
            s.inks[usize::from(stroke)].pattern = ink;
        }
    }

    /// The ink of color space `name` (`cs`, `CS`): a Separation or DeviceN space of the resources.
    /// The names the interpreter reads as device and pattern spaces come first, as it reads them.
    fn space_ink(&mut self, name: &Name<'_>, res: &Resources<'_>) -> Option<u32> {
        if matches!(name.as_ref(), b"DeviceRGB" | b"RGB" | b"DeviceGray" | b"G" | b"DeviceCMYK" | b"CMYK" | b"CalCMYK" | b"Pattern") {
            return None;
        }
        self.ink_of(&res.get_color_space(name)?)
    }

    /// The ink pattern `name` paints in (`scn`, `SCN`): a shading pattern's (a dictionary, where a
    /// tiling pattern is a stream) is its shading's. Tiling cells are inspected only for image
    /// diagnostics, without adding their paint operations to the page sequence.
    fn pattern_ink(&mut self, name: &Name<'_>, res: &Resources<'p>) -> Option<u32> {
        match res.get_pattern(name)? {
            Object::Dict(p) => self.shading_ink(&p.get::<Object<'_>>(b"Shading")?),
            Object::Stream(p) => {
                self.pattern_images(&p, res, 0);
                None
            }
            _ => None,
        }
    }

    /// Inspect only image declarations in a tiling cell. Do not decode image samples or masks,
    /// and do not add the cell's paint operations to the page's alignment sequence.
    fn pattern_images(&mut self, pattern: &Stream<'p>, parent: &Resources<'p>, depth: u32) {
        if depth >= MAX_DEPTH {
            return;
        }
        let key = pattern.cache_key();
        if let Some(read) = self.out.pattern_mixed_images.get(&key) {
            if read.depth <= depth {
                return;
            }
        } else if self.out.pattern_mixed_images.len() >= MAX_INKS {
            return;
        }
        // Enter before descending to break cycles. A shallower visit can read forms that
        // the earlier visit reached at the depth limit.
        let previous = self.out.pattern_mixed_images.insert(key, PatternImages { depth, images: HashSet::new() });
        let resources = Resources::from_scope(Some(pattern.dict().get::<Dict<'_>>(b"Resources").unwrap_or_default()), parent.clone());
        let mut spaces = ScopedImageSpaces { mixed: previous.map_or_else(HashSet::new, |read| read.images), ..ScopedImageSpaces::default() };
        self.nested_stream_images(pattern, &resources, depth, &mut spaces, ImageState::default());
        self.out.pattern_mixed_images.insert(key, PatternImages { depth, images: spaces.mixed });
    }

    fn nested_stream_images(&mut self, stream: &Stream<'p>, res: &Resources<'p>, depth: u32, images: &mut ScopedImageSpaces, mut state: ImageState) {
        if depth >= MAX_DEPTH || self.nested_ops >= self.max_ops || self.nested_content >= MAX_FORM_CONTENT {
            return;
        }
        let remaining = MAX_FORM_CONTENT.saturating_sub(self.nested_content).min(self.max_form_bytes);
        let Ok(data) = stream.decoded_within(remaining) else {
            return;
        };
        // Unfiltered streams can borrow their full bytes even when the decode limit is smaller.
        if data.len() > remaining {
            return;
        }
        self.nested_content = self.nested_content.saturating_add(data.len());
        let mut saved = Vec::new();
        let mut skipped_saves = 0usize;
        let mut iter = TypedIter::new(&data);
        while let Some(op) = iter.next() {
            self.nested_ops += 1;
            if self.nested_ops > self.max_ops {
                return;
            }
            if paints_under_mask(&op) {
                self.paint_mask(state);
            }
            match op {
                TypedInstruction::InlineImage(i) => self.nested_image_inks(i.0, res, images),
                TypedInstruction::XObject(x) => self.nested_xobject_images(x.0, res, depth, images, state),
                TypedInstruction::NonStrokeColorNamed(c) => self.nested_pattern_images(c.1, res, depth),
                TypedInstruction::StrokeColorNamed(c) => self.nested_pattern_images(c.1, res, depth),
                TypedInstruction::SaveState(_) if saved.len() < MAX_STATES => saved.push(state),
                TypedInstruction::SaveState(_) => skipped_saves += 1,
                TypedInstruction::RestoreState(_) if skipped_saves > 0 => skipped_saves -= 1,
                TypedInstruction::RestoreState(_) => state = saved.pop().unwrap_or(state),
                TypedInstruction::TextFont(t) => state.font = self.select_type3(res.get_font(t.0), t.0, b" 1 Tf", res),
                TypedInstruction::TextRenderingMode(mode) => state.text_mode = mode.0.as_i64(),
                TypedInstruction::SetGraphicsState(gs) => {
                    if let Some(gs_dict) = res.get_ext_g_state(gs.0) {
                        self.graphics_state_images(&mut state, gs.0, &gs_dict, res, depth + 1);
                    }
                }
                TypedInstruction::ShowText(_)
                | TypedInstruction::ShowTexts(_)
                | TypedInstruction::NextLineAndShowText(_)
                | TypedInstruction::ShowTextWithParameters(_) => self.text_images(state, &op, res, depth + 1),
                _ => {}
            }
        }
    }

    fn nested_xobject_images(&mut self, name: &Name<'_>, res: &Resources<'p>, depth: u32, images: &mut ScopedImageSpaces, state: ImageState) {
        let Some(st) = res.get_x_object(name) else { return };
        let dict = st.dict();
        match dict.get::<Name<'_>>(b"Subtype").as_deref() {
            Some(b"Image") => {
                self.paint_mask(state);
                self.nested_image_inks(&st, res, images);
            }
            Some(b"Form") if dict.get::<[f32; 4]>(b"BBox").is_some() => {
                let resources = dict.contains_key(b"Resources").then(|| dict.get::<Dict<'_>>(b"Resources").unwrap_or_default());
                let inner = Resources::from_scope(resources, res.clone());
                self.nested_stream_images(&st, &inner, depth + 1, images, state);
            }
            _ => {}
        }
    }

    fn nested_pattern_images(&mut self, name: Option<&Name<'_>>, res: &Resources<'p>, depth: u32) {
        if let Some(Object::Stream(pattern)) = name.and_then(|name| res.get_pattern(name)) {
            self.pattern_images(&pattern, res, depth + 1);
        }
    }

    fn nested_image_inks(&mut self, st: &Stream<'_>, res: &Resources<'p>, images: &mut ScopedImageSpaces) {
        if self.nested_image_notes >= MAX_NESTED_IMAGE_NOTES {
            return;
        }
        let Some(name) = crate::import_image::resource_name(st) else { return };
        let space = res.get_color_space(&name);
        let key = image_key(st);
        let added = if crate::import_image::mixed_ink_space(space.as_ref()).is_some() { images.mixed.insert(key) } else { images.other.insert(key) };
        self.nested_image_notes += usize::from(added);
    }

    fn begin_nested_image_read(&mut self, scope: NestedImageRead, resources: u128, depth: u32) -> bool {
        if depth >= MAX_DEPTH {
            return false;
        }
        let at_capacity = self.nested_image_reads.len() >= MAX_INKS;
        match self.nested_image_reads.entry((scope, resources)) {
            std::collections::hash_map::Entry::Occupied(mut read) if *read.get() > depth => *read.get_mut() = depth,
            std::collections::hash_map::Entry::Vacant(read) if !at_capacity => {
                read.insert(depth);
            }
            _ => return false,
        }
        true
    }

    fn select_type3(&mut self, font: Option<Dict<'p>>, name: &Name<'_>, operator: &[u8], res: &Resources<'p>) -> Option<u128> {
        let font = font.filter(|font| font.get::<Name<'_>>(b"Subtype").as_deref() == Some(b"Type3"))?;
        let key = font.cache_key();
        if self.selected_fonts.len() < MAX_INKS {
            self.selected_fonts.entry(key).or_insert_with(|| SelectedType3 { font, select: font_selection(name, operator), resources: res.clone() });
        }
        self.selected_fonts.contains_key(&key).then_some(key)
    }

    fn graphics_state_images(&mut self, selection: &mut ImageState, name: &Name<'_>, state: &Dict<'p>, res: &Resources<'p>, depth: u32) {
        if state.contains_key(b"SMask") && state.get::<Name<'_>>(b"SMask").is_none_or(|name| name.as_ref() == b"None") {
            selection.mask = self.select_mask(state, res).map(|index| (index, depth));
        }
        let font = state.get::<Array<'_>>(b"Font").and_then(|font| {
            let mut entries = font.iter::<Object<'_>>();
            let dict = entries.next()?.into_dict()?;
            entries.next()?.into_number()?;
            Some(dict)
        });
        if let Some(font) = font {
            selection.font = self.select_type3(Some(font), name, b" gs", res);
        }
    }

    fn text_images(&mut self, state: ImageState, op: &TypedInstruction<'_, '_>, parent: &Resources<'p>, depth: u32) {
        // Type 3 glyphs ignore clipping-only mode and still draw. Invisible text
        // draws neither the glyph procedure nor its current mask.
        if state.text_mode == 3 || (state.font.is_none() && (state.mask.is_none() || state.text_mode == 7)) {
            return;
        }
        let mut codes = [false; 256];
        let mut unique = Vec::new();
        let mut has_text = false;
        let mut add_codes = |text: &[u8]| {
            has_text |= !text.is_empty();
            if state.font.is_some() && unique.len() < codes.len() {
                for &code in text {
                    if !std::mem::replace(&mut codes[usize::from(code)], true) {
                        unique.push(code);
                    }
                }
            }
        };
        match op {
            TypedInstruction::ShowText(text) => add_codes(text.0.as_bytes()),
            TypedInstruction::NextLineAndShowText(text) => add_codes(text.0.as_bytes()),
            TypedInstruction::ShowTextWithParameters(text) => add_codes(text.2.as_bytes()),
            TypedInstruction::ShowTexts(text) => {
                for item in text.0.iter::<Object<'_>>() {
                    if let Object::String(text) = item {
                        add_codes(text.as_bytes());
                    }
                }
            }
            _ => return,
        }
        if has_text {
            self.paint_mask(state);
            if let Some(font) = state.font {
                self.shown_type3(font, &unique, parent, depth);
            }
        }
    }

    fn shown_type3(&mut self, key: u128, codes: &[u8], parent: &Resources<'p>, depth: u32) {
        if depth >= MAX_DEPTH || self.nested_ops >= self.max_ops || self.nested_content >= MAX_FORM_CONTENT {
            return;
        }
        let Some(selected) = self.selected_fonts.get(&key).cloned() else { return };
        let Some(procedures) = selected.font.get::<Dict<'_>>(b"CharProcs") else { return };
        if !self.out.type3_image_spaces.contains_key(&key) {
            let encoding = self.type3_encoding(&selected.font, &procedures, &selected.resources);
            self.out
                .type3_image_spaces
                .insert(key, Type3ImageFont { select: selected.select, resources: selected.resources, encoding, procedures: HashMap::new() });
        }
        let font_resources = selected.font.get::<Dict<'_>>(b"Resources");
        for &code in codes {
            let Some(name) = self.out.type3_image_spaces.get(&key).and_then(|font| font.encoding.get(&code)).cloned() else { continue };
            let procedure = hash128(name.as_str());
            let Some(stream) = procedures.get::<Stream<'_>>(name.as_ref()) else { continue };
            let own = stream.dict().get::<Dict<'_>>(b"Resources").or_else(|| font_resources.clone());
            let resources = Resources::from_scope(own, parent.clone());
            if !self.begin_nested_image_read(NestedImageRead::Type3Procedure(key, procedure), resource_key(&resources), depth) {
                continue;
            }
            let mut spaces = ScopedImageSpaces::default();
            self.nested_stream_images(&stream, &resources, depth + 1, &mut spaces, ImageState::default());
            if !spaces.mixed.is_empty()
                && let Some(font) = self.out.type3_image_spaces.get_mut(&key)
            {
                font.procedures.entry(procedure).or_default().record(spaces);
            }
        }
    }

    fn type3_encoding(&mut self, font: &Dict<'p>, procedures: &Dict<'p>, res: &Resources<'p>) -> HashMap<u8, Name<'p>> {
        let Some(differences) = type3_differences(font) else { return HashMap::new() };
        let mut encoding = if let Some(base) = type3_base_encoding(font) {
            let limit = MAX_INKS.saturating_sub(self.type3_base_names).min(1024);
            let names: Vec<_> = procedures.keys().take(limit).filter(|name| name.as_ref().len() <= MAX_NAME_BYTES).collect();
            self.type3_base_names += names.len();
            base_procedures(&base, &names, self.xref, res)
        } else {
            let mut encoding = HashMap::new();
            if procedures.contains_key(b"notdef") {
                encoding.extend((1..=u8::MAX).map(|code| (code, Name::new_unescaped(b"notdef"))));
            }
            encoding.insert(0, Name::new_unescaped(b".notdef"));
            encoding
        };
        encoding.extend(differences);
        encoding
    }

    fn select_mask(&mut self, state: &Dict<'p>, res: &Resources<'p>) -> Option<usize> {
        let mask = state.get::<Dict<'_>>(b"SMask")?;
        let luminosity = match mask.get::<Name<'_>>(b"S").as_deref() {
            Some(b"Luminosity") => true,
            Some(b"Alpha") => false,
            _ => return None,
        };
        let id = ObjectIdentifier::from(mask.get_ref(b"G")?);
        let stream = mask.get::<Stream<'_>>(b"G")?;
        let dict = stream.dict();
        let resources = dict.contains_key(b"Resources").then(|| dict.get::<Dict<'_>>(b"Resources").unwrap_or_default());
        let resources = Resources::from_scope(resources, res.clone());
        let key = (id, luminosity, resource_key(&resources));
        if self.masks.len() >= MAX_INKS {
            return self.mask_indices.get(&key).copied();
        }
        Some(*self.mask_indices.entry(key).or_insert_with(|| {
            let index = self.masks.len();
            self.masks.push(MaskReading { id, luminosity, stream, resources });
            index
        }))
    }

    fn paint_mask(&mut self, state: ImageState) {
        let Some((index, depth)) = state.mask else { return };
        // As with the resources, the interpreter starts the mask from where it
        // was selected, even if a deeper form paints through it.
        if self.begin_nested_image_read(NestedImageRead::Mask(index), 0, depth) {
            let Some(reading) = self.masks.get(index).cloned() else { return };
            let mut spaces = ScopedImageSpaces::default();
            self.nested_stream_images(&reading.stream, &reading.resources, depth, &mut spaces, ImageState::default());
            // Still discover nested masks and fonts in alpha artwork. Only a luminosity
            // mask uses the colors of its own images.
            if reading.luminosity {
                self.out.mask_image_warnings.entry(reading.id).or_default().record(spaces);
            }
        }
    }

    fn note_type3_keys(&mut self, font: &Dict<'_>) {
        const MAX_TYPE3_CACHE_MAP: usize = 1 << 20;
        let key = font.cache_key();
        let first = hash128(&(key, skrifa::GlyphId::new(0)));
        if self.out.type3_cache_map.contains_key(&first) || self.out.type3_cache_map.len().saturating_add(257) > MAX_TYPE3_CACHE_MAP {
            return;
        }
        let to_unicode = font.get::<Object<'_>>(b"ToUnicode").is_some();
        for gid in 0..=256u32 {
            let hash = hash128(&(key, skrifa::GlyphId::new(gid)));
            self.out.type3_cache_map.insert(hash, (key, to_unicode));
        }
    }

    /// The ink of a shading (a dictionary or a stream): its color space's.
    fn shading_ink(&mut self, shading: &Object<'_>) -> Option<u32> {
        let (d, _) = dict_or_stream(shading)?;
        self.ink_of(&d.get::<Object<'_>>(b"ColorSpace")?)
    }

    /// The index in [`Scan::inks`] of color space `o` when it is a Separation or DeviceN array, its
    /// colorant names noted when new.
    fn ink_of(&mut self, o: &Object<'_>) -> Option<u32> {
        let Object::Array(a) = o else { return None };
        let (_, names) = ink_names(&mut a.flex_iter())?;
        if let Some(i) = self.ink_index.get(&names) {
            return Some(*i);
        }
        if self.out.inks.len() >= MAX_INKS {
            self.inks_cut = true;
            return None;
        }
        let i = u32::try_from(self.out.inks.len()).ok()?;
        self.ink_index.insert(names.clone(), i);
        self.out.inks.push(names);
        Some(i)
    }

    fn note_fonts(&mut self, res: &Resources<'_>) {
        if !self.font_dicts.insert(res.fonts.cache_key()) {
            return;
        }
        for key in res.fonts.keys() {
            if let Some(f) = res.fonts.get::<Dict<'_>>(key.as_ref())
                && let Some(name) = font_name(&f)
            {
                let is_type3 = f.get::<Name<'_>>(b"Subtype").is_some_and(|s| s.as_ref() == b"Type3");
                let f_key = f.cache_key();
                if is_type3 {
                    self.note_type3_keys(&f);
                }
                // A font is noted once for the document, so its glyph procedures are read only the
                // first time any page or form lists it.
                self.fonts.entry(f_key).or_insert_with(|| {
                    let embedded = embeds_glyphs(&f);
                    let is_colour = is_type3 && sets_glyph_colors(&f);
                    let to_unicode = f.get::<Object<'_>>(b"ToUnicode").is_some();
                    FontNote { name, embedded, vertical: vertical_metrics(&f, embedded), is_type3, to_unicode, is_colour }
                });
            }
        }
    }

    /// An image drawn with `res` in scope, as the interpreter looks up its `/DefaultCMYK`.
    fn drawn_image(&mut self, st: &Stream<'_>, res: &Resources<'p>) {
        let id = st.dict().obj_id();
        let name = crate::import_image::resource_name(st);
        let space = name.as_ref().and_then(|name| res.get_color_space(name));
        let original = st.dict().get::<Object<'_>>(b"ColorSpace").or_else(|| st.dict().get::<Object<'_>>(b"CS"));
        let cs = space.as_ref().or(original.as_ref());
        self.out.incomplete_indexed_images |=
            crate::import_image::is_indexed(cs) && matches!(cs, Some(Object::Array(a)) if a.iter::<Object<'_>>().take(4).count() < 4);
        if name.is_some() {
            self.out
                .image_spaces
                .entry(image_key(st))
                .and_modify(|previous| {
                    if previous.as_ref().map(CacheKey::cache_key) != space.as_ref().map(CacheKey::cache_key) {
                        *previous = None;
                    }
                })
                .or_insert(space);
        }
        let transfer = self.state().transfer;
        self.out.has_transfer_images |= transfer;
        let default = res.get_color_space(&Name::new_unescaped(b"DefaultCMYK")).is_some();
        *self.out.cmyk_defaults.entry(id).or_default() |= default;
    }

    fn walk(&mut self, data: &[u8], res: &Resources<'p>, depth: u32) {
        let mut iter = TypedIter::new(data);
        self.note_fonts(res);
        // The interpreter saves the state for each content stream, and restores what the stream
        // left saved when it ends.
        let saved = self.states.len();
        self.save();
        self.walk_ops(&mut iter, res, depth);
        self.out.cut |= !blank_tail(data.get(iter.committed()..).unwrap_or_default());
        self.states.truncate(saved);
    }

    /// Scan the same stream windows as the interpreter without materializing the page.
    /// Graphics and optional-content state live across windows; page state is saved once.
    fn page(&mut self, page: &Page<'p>) {
        let resources = page.resources();
        self.note_fonts(resources);
        let saved = self.states.len();
        self.save();
        let mut content = page.content_reader();
        let mut window = Vec::new();
        let limit = max_window();
        let mut exhausted = false;
        loop {
            let (committed, needs_more) = {
                let mut ops = TypedIter::new_window(&window, exhausted);
                self.walk_ops(&mut ops, resources, 0);
                (ops.committed(), ops.needs_more())
            };
            if committed > window.len() {
                self.out.cut = true;
                break;
            }
            window.drain(..committed);
            if self.out.cut {
                break;
            }
            if !needs_more || exhausted {
                // No success on an undecidable tail or on a parser stop before the source ends.
                // The typed iterator does not expose every malformed-operator failure.
                self.out.cut |= !exhausted || !blank_tail(&window);
                break;
            }
            if window.len() >= limit {
                self.out.cut = true;
                break;
            }
            let want = window.len().max(CONTENT_WINDOW).min(limit.saturating_sub(window.len()));
            if window.try_reserve(want).is_err() {
                self.out.cut = true;
                break;
            }
            if content.read_into(&mut window, want) == 0 {
                exhausted = true;
            }
        }
        self.out.cut |= content.truncated();
        self.states.truncate(saved);
    }

    fn walk_ops(&mut self, iter: &mut TypedIter<'_>, res: &Resources<'p>, depth: u32) {
        while let Some(op) = iter.next() {
            self.ops += 1;
            if self.ops > self.max_ops || self.out.tags.len() >= MAX_TAGS {
                self.out.cut = true;
                return;
            }
            match op {
                TypedInstruction::BeginMarkedContentWithProperties(bdc) => {
                    let oc = match bdc.1 {
                        Object::Name(n) => {
                            res.properties.get_ref(n.as_ref()).map(|r| (res.properties.get::<Dict<'_>>(n.as_ref()).unwrap_or_default(), r))
                        }
                        o => dict_or_stream(o)
                            .and_then(|(props, _)| props.get_ref(b"OC").map(|r| (props.get::<Dict<'_>>(b"OC").unwrap_or_default(), r))),
                    };
                    let group = match oc {
                        Some((d, r)) => {
                            let id = ObjectIdentifier::from(r);
                            self.begin_oc(&d, Some(id));
                            self.ocgs.group_of(&d, id, self.xref)
                        }
                        None => {
                            self.begin(true);
                            None
                        }
                    };
                    self.out.tags.push((tag_key(bdc.0.as_ref()), group));
                }
                TypedInstruction::BeginMarkedContent(bmc) => {
                    self.begin(true);
                    self.out.tags.push((tag_key(bmc.0.as_ref()), None));
                }
                TypedInstruction::EndMarkedContent(_) => {
                    self.visible.pop();
                }
                TypedInstruction::DashPattern(_) | TypedInstruction::ClipNonZero(_) | TypedInstruction::ClipEvenOdd(_) => {
                    if let Some(state) = self.states.last_mut() {
                        state.variable_storage = true;
                    }
                }
                TypedInstruction::TextRenderingMode(mode) => {
                    if let Some(state) = self.states.last_mut() {
                        state.images.text_mode = mode.0.as_i64();
                        state.variable_storage |= mode.0.as_f32() >= 4.0;
                    }
                }
                TypedInstruction::SaveState(_) => self.save(),
                TypedInstruction::RestoreState(_) => self.restore(),
                TypedInstruction::SetGraphicsState(gs) => {
                    if let Some(d) = res.get_ext_g_state(gs.0) {
                        let mut selection = self.state().images;
                        self.graphics_state_images(&mut selection, gs.0, &d, res, depth);
                        let Some(s) = self.states.last_mut() else { continue };
                        s.images = selection;
                        let stroke = d.get::<bool>(b"OP");
                        s.stroke = stroke.unwrap_or(s.stroke);
                        // Without `/op`, `/OP` sets both.
                        s.fill = d.get::<bool>(b"op").or(stroke).unwrap_or(s.fill);
                        s.nonzero = d.get::<u8>(b"OPM").map_or(s.nonzero, |m| m != 0);
                        s.variable_storage |= d.get::<Object<'_>>(b"D").is_some();
                        if let Some(transfer) = d.get::<Object<'_>>(b"TR2").or_else(|| d.get::<Object<'_>>(b"TR")) {
                            s.transfer = !matches!(transfer, Object::Name(_));
                            self.transfer_seen |= s.transfer;
                        }
                    }
                }
                TypedInstruction::TextFont(t) => {
                    let dict = res.get_font(t.0);
                    if let Some(font) = dict.as_ref().filter(|font| font.get::<Name<'_>>(b"Subtype").as_deref() == Some(b"Type3")) {
                        self.note_type3_keys(font);
                    }
                    let font = self.select_type3(dict, t.0, b" 1 Tf", res);
                    if let Some(state) = self.states.last_mut() {
                        state.images.font = font;
                    }
                }
                TypedInstruction::FillPathEvenOdd(_) | TypedInstruction::FillPathNonZero(_) | TypedInstruction::FillPathNonZeroCompatibility(_) => {
                    self.painted(false);
                }
                TypedInstruction::StrokePath(_) | TypedInstruction::CloseAndStrokePath(_) => self.painted(true),
                TypedInstruction::FillAndStrokeEvenOdd(_)
                | TypedInstruction::FillAndStrokeNonZero(_)
                | TypedInstruction::CloseFillAndStrokeEvenOdd(_)
                | TypedInstruction::CloseFillAndStrokeNonZero(_) => {
                    self.painted(false);
                    self.painted(true);
                }
                // Drawn when the interpreter can read the shading (the page's count tells), as a
                // fill in a state of its own, in the shading's ink.
                TypedInstruction::Shading(s) => {
                    if let Some(sh) = res.get_shading(s.0) {
                        let ink = self.shading_ink(&sh);
                        self.save();
                        self.set_pattern(false, ink);
                        self.painted(false);
                        self.restore();
                    }
                }
                TypedInstruction::ColorSpaceNonStroke(cs) => {
                    let ink = self.space_ink(cs.0, res);
                    self.set_space(false, ink);
                }
                TypedInstruction::ColorSpaceStroke(cs) => {
                    let ink = self.space_ink(cs.0, res);
                    self.set_space(true, ink);
                }
                // A pattern by name; without one, `scn` sets a color in the space set before.
                TypedInstruction::NonStrokeColorNamed(c) => {
                    if let Some(name) = c.1 {
                        let ink = self.pattern_ink(name, res);
                        self.set_pattern(false, ink);
                    }
                }
                TypedInstruction::StrokeColorNamed(c) => {
                    if let Some(name) = c.1 {
                        let ink = self.pattern_ink(name, res);
                        self.set_pattern(true, ink);
                    }
                }
                TypedInstruction::NonStrokeColorDeviceGray(_)
                | TypedInstruction::NonStrokeColorDeviceRgb(_)
                | TypedInstruction::NonStrokeColorCmyk(_) => {
                    self.set_space(false, None);
                }
                TypedInstruction::StrokeColorDeviceGray(_) | TypedInstruction::StrokeColorDeviceRgb(_) | TypedInstruction::StrokeColorCmyk(_) => {
                    self.set_space(true, None);
                }
                TypedInstruction::ShowText(_)
                | TypedInstruction::ShowTexts(_)
                | TypedInstruction::NextLineAndShowText(_)
                | TypedInstruction::ShowTextWithParameters(_) => self.shown(&op, res, depth),
                TypedInstruction::InlineImage(i) => {
                    if self.is_visible() {
                        self.paint_mask(self.state().images);
                    }
                    self.drawn_image(i.0, res);
                }
                TypedInstruction::XObject(x) => {
                    if !self.is_visible() {
                        continue;
                    }
                    let Some(s) = res.get_x_object(x.0) else { continue };
                    let d = s.dict();
                    if d.get::<Name<'_>>(b"Subtype").as_deref() == Some(b"Image") {
                        self.paint_mask(self.state().images);
                        self.drawn_image(&s, res);
                        continue;
                    }
                    if d.get::<Name<'_>>(b"Subtype").as_deref() != Some(b"Form") || d.get::<[f32; 4]>(b"BBox").is_none() {
                        continue;
                    }
                    if depth >= MAX_DEPTH {
                        self.out.cut = true;
                        return;
                    }
                    let Ok(data) = s.decoded() else {
                        self.out.cut = true;
                        return;
                    };
                    self.form_content = self.form_content.saturating_add(data.len());
                    if self.form_content > MAX_FORM_CONTENT {
                        self.out.cut = true;
                        return;
                    }
                    // Ordinary filtered form decoders may return a prefix at their limit.
                    // Reaching that bound cannot certify a complete form, even at an operator boundary.
                    if !s.filters().is_empty() && data.len() >= self.max_form_bytes {
                        self.out.cut = true;
                        return;
                    }
                    let oc = d.get::<Dict<'_>>(b"OC");
                    if let Some(oc) = &oc {
                        self.begin_oc(oc, d.get_ref(b"OC").map(ObjectIdentifier::from));
                        self.hidden_form |= !self.is_visible();
                    }
                    if self.is_visible() {
                        // (Its own resources, or without any those of what draws it: as the interpreter reads them.)
                        let own = d.contains_key(b"Resources").then(|| d.get::<Dict<'_>>(b"Resources").unwrap_or_default());
                        let inner = Resources::from_scope(own, res.clone());
                        self.save();
                        self.walk(data.as_ref(), &inner, depth + 1);
                        self.restore();
                        if self.out.cut {
                            return;
                        }
                    }
                    if oc.is_some() {
                        self.visible.pop();
                    }
                }
                _ => {}
            }
        }
    }
}

/// The fonts of a document by cache key.
pub(crate) type FontNames = HashMap<u128, FontNote>;

/// What a document says of one of its fonts.
#[derive(Debug)]
pub(crate) struct FontNote {
    /// Its base (PostScript) font name.
    pub name: String,
    /// The file carries its glyphs ([`embeds_glyphs`]).
    pub embedded: bool,
    /// A composite font written vertically: its descendant's metrics.
    pub vertical: Option<Vertical>,
    /// Whether this is a Type 3 font.
    pub is_type3: bool,
    /// Whether this font specifies a /ToUnicode map.
    pub to_unicode: bool,
    /// Whether this Type 3 font contains coloured glyph descriptions (d0/ColorGlyph).
    pub is_colour: bool,
}

/// The most CIDs a vertical font's widths are read for (the most a CID-keyed font has).
const MAX_CIDS: u32 = 65_536;

/// A vertical composite font's metrics (ISO 32000-1 §9.7.4.3), in glyph space (1000 units an em):
/// where each glyph's position vector puts the column's centre.
#[derive(Debug, Default)]
pub(crate) struct Vertical {
    /// The default width (`DW`, w0).
    default: f64,
    /// Widths by CID (`W`).
    widths: HashMap<u32, f64>,
    /// The position vector's x by CID (`W2`'s vx).
    vx: HashMap<u32, f64>,
    /// The CID of each glyph: `None` when they can't be told (a CID-keyed CFF font's charset
    /// decides, or a font the file doesn't carry is drawn with a stand-in's glyphs).
    cids: Option<Cids>,
}

/// How glyph ids map back to CIDs.
#[derive(Debug)]
enum Cids {
    /// The same (`CIDToGIDMap` `/Identity`, or none).
    Identity,
    /// The first CID of each glyph a `CIDToGIDMap` stream maps.
    Map(HashMap<u32, u32>),
}

impl Vertical {
    /// How far right of glyph `gid`'s origin (glyph space) the column's centre is: the position
    /// vector's vx from `W2`, else half the glyph's width (w0 from `W`, or `DW`).
    pub fn centre(&self, gid: u32) -> f64 {
        let cid = match &self.cids {
            Some(Cids::Identity) => Some(gid),
            Some(Cids::Map(m)) => m.get(&gid).copied(),
            None => None,
        };
        let w0 = |cid: Option<u32>| cid.and_then(|c| self.widths.get(&c)).copied().unwrap_or(self.default) * 0.5;
        cid.and_then(|c| self.vx.get(&c)).copied().unwrap_or_else(|| w0(cid))
    }
}

/// The vertical metrics of font `f` when it is a composite font written vertically (its CMap's
/// writing mode is 1), from its descendant CIDFont. `embedded`: the file carries its glyphs.
pub(crate) fn vertical_metrics(f: &Dict<'_>, embedded: bool) -> Option<Vertical> {
    if f.get::<Name<'_>>(b"Subtype")?.as_ref() != b"Type0" {
        return None;
    }
    let vertical = match f.get::<Name<'_>>(b"Encoding") {
        Some(n) => n.as_ref().ends_with(b"-V"),
        None => f.get::<Stream<'_>>(b"Encoding").is_some_and(|s| s.dict().get::<i32>(b"WMode") == Some(1)),
    };
    if !vertical {
        return None;
    }
    let d = f.get::<Array<'_>>(b"DescendantFonts").and_then(|a| a.iter::<Dict<'_>>().next())?;
    let finite = |v: f64| v.is_finite() && v.abs() < 1e5;
    let default = d.get::<f64>(b"DW").filter(|w| finite(*w)).unwrap_or(1000.0);
    let mut widths = HashMap::new();
    if let Some(w) = d.get::<Array<'_>>(b"W") {
        cid_ranges(&w, 1, |cid, v| {
            if let [w0] = v {
                widths.insert(cid, *w0);
            }
        });
    }
    let mut vx = HashMap::new();
    if let Some(w2) = d.get::<Array<'_>>(b"W2") {
        cid_ranges(&w2, 3, |cid, v| {
            if let [_, x, _] = v {
                vx.insert(cid, *x);
            }
        });
    }
    widths.retain(|_, w| finite(*w));
    vx.retain(|_, x| finite(*x));
    let true_type = d.get::<Name<'_>>(b"Subtype").is_some_and(|s| s.as_ref() == b"CIDFontType2");
    let cids = if !embedded || !true_type {
        None
    } else if let Some(s) = d.get::<Stream<'_>>(b"CIDToGIDMap") {
        // Two bytes a CID, the glyph it maps to.
        let data = s.decoded().ok()?;
        let mut m = HashMap::new();
        for (cid, g) in (0..MAX_CIDS).zip(data.as_chunks::<2>().0) {
            m.entry(u32::from(u16::from_be_bytes(*g))).or_insert(cid);
        }
        Some(Cids::Map(m))
    } else {
        Some(Cids::Identity)
    };
    Some(Vertical { default, widths, vx, cids })
}

/// Each CID a `W` or `W2` array (`per` numbers a CID) gives values for, and its values: `c [v…]`
/// gives CIDs from c on their values in turn, `c_first c_last v…` the same values to each of the
/// range. At most [`MAX_CIDS`] CIDs are read, and a list's values only as far as they take; `per`
/// is 1 or 3.
pub(crate) fn cid_ranges(a: &Array<'_>, per: usize, mut each: impl FnMut(u32, &[f64])) {
    let mut it = a.flex_iter();
    let mut read = 0;
    loop {
        if let Some((first, list)) = it.next::<(u32, Array<'_>)>() {
            // Read as they are given, no more than the CIDs read take.
            let mut values = list.iter::<f64>();
            let mut v = [0.0; 3];
            for cid in first..=u32::MAX {
                let Some(group) = v.get_mut(..per) else { return };
                if group.iter_mut().any(|slot| values.next().map(|x| *slot = x).is_none()) {
                    break;
                }
                read += 1;
                if read > MAX_CIDS {
                    return;
                }
                each(cid, group);
            }
        } else if per == 1
            && let Some((first, last, w)) = it.next::<(u32, u32, f64)>()
        {
            for cid in first..=last.min(first.saturating_add(MAX_CIDS)) {
                read += 1;
                if read > MAX_CIDS {
                    return;
                }
                each(cid, &[w]);
            }
        } else if per == 3
            && let Some((first, last, w, x, y)) = it.next::<(u32, u32, f64, f64, f64)>()
        {
            for cid in first..=last.min(first.saturating_add(MAX_CIDS)) {
                read += 1;
                if read > MAX_CIDS {
                    return;
                }
                each(cid, &[w, x, y]);
            }
        } else {
            return;
        }
    }
}

/// A font's PostScript name without its subset's six-letter tag (`ABCDEF+Name` is `Name`, ISO
/// 32000-1 §9.6.4).
pub(crate) fn without_subset_tag(name: &str) -> &str {
    match name.split_once('+') {
        Some((tag, rest)) if tag.len() == 6 && tag.bytes().all(|b| b.is_ascii_uppercase()) => rest,
        _ => name,
    }
}

/// The PostScript name of font `f`: its `BaseFont`. A composite (Type 0) font's `BaseFont` is its
/// CIDFont's name, a hyphen and its CMap's (`Name-Identity-H`, ISO 32000-1 §9.7.6.1), so its
/// descendant CIDFont's `BaseFont` is taken, the font program's own name (§9.7.4.1); without one,
/// the `BaseFont` without the CMap's name on its end.
pub(crate) fn font_name(f: &Dict<'_>) -> Option<String> {
    if f.get::<Name<'_>>(b"Subtype").is_some_and(|s| s.as_ref() == b"Type3") {
        if let Some(base) = f.get::<Name<'_>>(b"BaseFont") {
            return Some(String::from_utf8_lossy(base.as_ref()).into_owned());
        }
        if let Some(name) = f.get::<Name<'_>>(b"Name") {
            return Some(String::from_utf8_lossy(name.as_ref()).into_owned());
        }
        return Some("Type3".to_string());
    }
    let base = String::from_utf8_lossy(f.get::<Name<'_>>(b"BaseFont")?.as_ref()).into_owned();
    if f.get::<Name<'_>>(b"Subtype").is_none_or(|s| s.as_ref() != b"Type0") {
        return Some(base);
    }
    let descendant = f.get::<Array<'_>>(b"DescendantFonts").and_then(|a| a.iter::<Dict<'_>>().next());
    if let Some(name) = descendant.and_then(|d| d.get::<Name<'_>>(b"BaseFont")).filter(|n| !n.as_ref().is_empty()) {
        return Some(String::from_utf8_lossy(name.as_ref()).into_owned());
    }
    let cmap = f.get::<Name<'_>>(b"Encoding").map(|n| String::from_utf8_lossy(n.as_ref()).into_owned());
    let stripped = cmap.and_then(|c| base.strip_suffix(c.as_str())?.strip_suffix('-').filter(|b| !b.is_empty()).map(str::to_string));
    Some(stripped.unwrap_or(base))
}

/// The procedure named by each explicit Encoding entry. ToUnicode describes extraction
/// and may give distinct procedures the same text.
fn type3_differences<'p>(font: &Dict<'p>) -> Option<HashMap<u8, Name<'p>>> {
    const MAX_DIFFERENCES: usize = 1024;
    let Some(differences) = font.get::<Dict<'_>>(b"Encoding").and_then(|enc| enc.get::<Array<'_>>(b"Differences")) else {
        return Some(HashMap::new());
    };
    let mut procedures = HashMap::new();
    let mut code = 0i64;
    for (index, item) in differences.iter::<Object<'_>>().enumerate() {
        if index == MAX_DIFFERENCES {
            return None;
        }
        match item {
            Object::Number(value) => code = value.as_i64(),
            Object::Name(name) => {
                if let Ok(code) = u8::try_from(code) {
                    procedures.insert(code, name);
                }
                code = code.saturating_add(1);
            }
            _ => {}
        }
    }
    Some(procedures)
}

fn type3_base_encoding<'p>(font: &Dict<'p>) -> Option<Name<'p>> {
    let base = if let Some(encoding) = font.get::<Dict<'_>>(b"Encoding") {
        encoding.get::<Name<'_>>(b"BaseEncoding")
    } else {
        font.get::<Name<'_>>(b"Encoding")
    }?;
    matches!(base.as_ref(), b"StandardEncoding" | b"WinAnsiEncoding" | b"MacRomanEncoding" | b"MacExpertEncoding").then_some(base)
}

const MAX_NAME_BYTES: usize = 1024;

fn escape_name(out: &mut Vec<u8>, name: &[u8]) {
    const HEX: &[u8] = b"0123456789ABCDEF";
    for &byte in name {
        out.extend([b'#', HEX[usize::from(byte >> 4)], HEX[usize::from(byte & 15)]]);
    }
}

fn font_selection(name: &Name<'_>, operator: &[u8]) -> Vec<u8> {
    if name.as_ref().len() > MAX_NAME_BYTES {
        return Vec::new();
    }
    let mut select = b"BT /".to_vec();
    escape_name(&mut select, name.as_ref());
    select.extend(operator);
    select
}

/// The most bytes of a Type 3 font's glyph procedures decoded to look for colored glyphs.
const MAX_CHARPROC_BYTES: usize = 16 << 20;

// The glyph procedures decoded by `sets_glyph_colors` on this thread.
#[cfg(test)]
thread_local! {
    pub(crate) static TEST_CHARPROC_DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether Type 3 font `f` has a glyph procedure that sets its own color (`d0`, ISO 32000-1
/// §9.6.5): its procedures are read until one starts with `d0`, each up to its `d0` or `d1`. Past
/// [`MAX_CHARPROC_BYTES`] of them the font is taken to have one.
fn sets_glyph_colors(f: &Dict<'_>) -> bool {
    let Some(char_procs) = f.get::<Dict<'_>>(b"CharProcs") else { return false };
    let mut seen_streams = HashSet::new();
    let mut decoded_bytes = 0usize;
    for key in char_procs.keys() {
        if let Some(stream) = char_procs.get::<Stream<'_>>(key.as_ref()) {
            if !seen_streams.insert(stream.cache_key()) {
                continue;
            }
            if decoded_bytes >= MAX_CHARPROC_BYTES {
                return true;
            }
            #[cfg(test)]
            TEST_CHARPROC_DECODES.with(|n| n.set(n.get() + 1));
            if let Ok(data) = stream.decoded_within(MAX_CHARPROC_BYTES.saturating_sub(decoded_bytes)) {
                decoded_bytes = decoded_bytes.saturating_add(data.len());
                let mut iter = TypedIter::new(data.as_ref());
                while let Some(op) = iter.next() {
                    match op {
                        TypedInstruction::ColorGlyph(_) => return true,
                        TypedInstruction::ShapeGlyph(_) => break,
                        _ => {}
                    }
                }
            }
        }
    }
    false
}

/// Whether font `f` carries its own glyphs: a font program in its descriptor (a composite font's in
/// its descendant's), or a Type 3 font's glyph procedures. A font that doesn't is drawn with a
/// stand-in, whose glyphs say nothing about which installed face the document means.
fn embeds_glyphs(f: &Dict<'_>) -> bool {
    if f.get::<Name<'_>>(b"Subtype").is_some_and(|s| s.as_ref() == b"Type3") {
        return true;
    }
    // A font program is a stream, so always an indirect object.
    let program = |d: &Dict<'_>| {
        d.get::<Dict<'_>>(b"FontDescriptor").is_some_and(|fd| [&b"FontFile"[..], b"FontFile2", b"FontFile3"].iter().any(|k| fd.get_ref(*k).is_some()))
    };
    program(f) || f.get::<Array<'_>>(b"DescendantFonts").and_then(|a| a.iter::<Dict<'_>>().next()).is_some_and(|d| program(&d))
}

/// Walk `page` as the interpreter will: `all_on` when [`all_on`] turned every group on. Fonts
/// found are noted in `fonts` (their cache key → base font name, and whether the file carries its
/// glyphs).
pub(crate) fn scan_page<'p>(
    page: &Page<'p>,
    ocgs: &mut Ocgs,
    all_on: bool,
    fonts: &mut FontNames,
    max_form_bytes: usize,
) -> Result<Scan<'p>, PdfError> {
    let walked = walk_page(page, ocgs, all_on, fonts, max_form_bytes);
    #[cfg(any(test, feature = "read-count"))]
    FORM_CONTENT_WALKED.with(|n| n.set(n.get().saturating_add(walked.form_content)));
    let scan = walked.out;
    if scan.cut { Err(incomplete_content()) } else { Ok(scan) }
}

#[cfg(any(test, feature = "read-count"))]
thread_local! {
    /// The bytes of form content [`scan_page`] walked on this thread (tests).
    pub(crate) static FORM_CONTENT_WALKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The bytes of form content a page's scan walks before it refuses the page (tests).
#[cfg(any(test, feature = "read-count"))]
pub fn form_content_limit() -> usize {
    MAX_FORM_CONTENT
}

pub(crate) fn walk_page<'w, 'p>(
    page: &Page<'p>,
    ocgs: &'w mut Ocgs,
    all_on: bool,
    fonts: &'w mut FontNames,
    max_form_bytes: usize,
) -> Walker<'w, 'p> {
    let off = if all_on { HashSet::new() } else { ocgs.off.clone() };
    let mut w = Walker {
        ocgs,
        off,
        xref: page.xref(),
        fonts,
        font_dicts: HashSet::new(),
        visible: vec![],
        ops: 0,
        max_ops: max_ops(),
        max_form_bytes,
        form_content: 0,
        nested_content: 0,
        nested_ops: 0,
        nested_image_notes: 0,
        nested_image_reads: HashMap::new(),
        selected_fonts: HashMap::new(),
        type3_base_names: 0,
        mask_indices: HashMap::new(),
        masks: Vec::new(),
        out: Scan::default(),
        hidden_form: false,
        states: vec![State::default()],
        unkept: 0,
        transfer_seen: false,
        transfer_restore_uncertain: false,
        text: TextOverprint::None,
        text_inks: [RunInk::None; 2],
        ink_index: HashMap::new(),
        inks_cut: false,
    };
    w.page(page);
    w.out.has_transfer_images |= w.transfer_seen && w.transfer_restore_uncertain;
    w.inks_cut |= !w.out.text_inks.set(w.out.paints.len(), w.text_inks.map(RunInk::ink));
    if w.inks_cut {
        w.out.inks.clear();
    }
    w.out.texts.push(w.text);
    w
}

/// Does `page` draw a form XObject that is off by its own optional content (not a marked-content
/// sequence)? Its art couldn't be told apart by group once every group is on.
pub(crate) fn hides_forms(page: &Page<'_>, ocgs: &mut Ocgs, max_form_bytes: usize) -> Result<bool, PdfError> {
    let mut fonts = HashMap::new();
    let walk = walk_page(page, ocgs, false, &mut fonts, max_form_bytes);
    if walk.out.cut { Err(incomplete_content()) } else { Ok(walk.hidden_form) }
}

/// `bytes` with an update appended that drops the catalog's `/OCProperties`, so every group
/// draws; `None` when the file's structure can't take one.
pub(crate) fn all_on(bytes: &[u8], pdf: &Pdf) -> Option<Vec<u8>> {
    let root = pdf.xref().root_id();
    let catalog = pdf.xref().get::<Dict<'_>>(root)?;
    let body = catalog.data().strip_suffix(b">>")?;
    let prev = last_xref(bytes)?;
    let trailer = trailer_at(bytes, prev)?;
    let inner = trailer.strip_prefix(b"<<")?.strip_suffix(b">>")?;
    let mut out = bytes.to_vec();
    if !out.ends_with(b"\n") {
        out.push(b'\n');
    }
    let at = out.len();
    out.extend(format!("{} {} obj\n", root.obj_number, root.gen_number).bytes());
    out.extend_from_slice(body);
    // A later key wins: the groups' configuration is gone, so the interpreter draws them all.
    out.extend_from_slice(b" /OCProperties null >>\nendobj\n");
    let xref = out.len();
    out.extend(format!("xref\n{} 1\n{at:010} {:05} n \ntrailer\n<<", root.obj_number, root.gen_number).bytes());
    out.extend_from_slice(inner);
    out.extend(format!(" /Prev {prev} >>\nstartxref\n{xref}\n%%EOF\n").bytes());
    Some(out)
}

/// The offset the file's last `startxref` points to.
fn last_xref(bytes: &[u8]) -> Option<usize> {
    let at = bytes.windows(9).rposition(|w| w == b"startxref")?;
    let rest = bytes.get(at + 9..)?;
    let digits: String = rest.iter().skip_while(|c| c.is_ascii_whitespace()).take_while(|c| c.is_ascii_digit()).map(|&c| c as char).collect();
    digits.parse().ok().filter(|&p: &usize| p < bytes.len())
}

/// The trailer dictionary of the cross-reference section at `at` (a table's `trailer`, or a
/// cross-reference stream's dictionary), as written.
fn trailer_at(bytes: &[u8], at: usize) -> Option<&[u8]> {
    let rest = bytes.get(at..)?;
    let from = if rest.trim_ascii_start().starts_with(b"xref") { rest.windows(7).position(|w| w == b"trailer")? } else { 0 };
    let open = from + rest.get(from..)?.windows(2).position(|w| w == b"<<")?;
    let d = Dict::from_bytes(rest.get(open..)?)?;
    Some(d.data())
}
