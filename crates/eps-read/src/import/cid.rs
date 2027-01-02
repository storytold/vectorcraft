//! CID-keyed fonts (PLRM 3rd ed., §5.11): CMaps built with the operators of the `CIDInit`
//! procedure set (and the predefined `Identity-H` and `Identity-V`), `composefont`, Type 0
//! fonts with `FMapType` 9 that map a show string's codes through their CMap to CIDs, and the
//! glyphs of the CIDFonts they select: Type 0 CIDFonts (Type 1 charstrings in the binary data
//! `StartData` reads, or in a `GlyphDirectory`: PLRM 3rd ed., §5.11.3, and Adobe Technical Note
//! #5014, "Adobe CMap and CIDFont Files Specification") and Type 2 CIDFonts (TrueType glyphs in
//! `sfnts`, picked through `CIDMap`). CIDs carry no characters: the glyphs are drawn from the
//! font's outlines, as a composite font's are. The CIDs of a CIDFont the file names without its
//! glyphs are read as characters through its character collection's CID → Unicode CMap.

use std::rc::Rc;

use craft_geom::BezPath;
use craft_pdf::interpret::hayro_cmap::{CMap as CarriedCMap, CMap as CidUnicode, CMapName, CidFamily};
use skrifa::raw::ps::cff::index::Index;
use skrifa::raw::ps::cff::v1::Cff as CffTable;
use skrifa::raw::ps::cff::{CffFontRef, dict};
use skrifa::raw::ps::cs::{CharstringContext, CharstringKind, CommandSink, NopFilterSink, TransformSink};
use skrifa::raw::ps::error::Error as CsError;
use skrifa::raw::types::{Fixed, GlyphId};
use skrifa::raw::{FontData, FontRead};

use super::interp::{Interp, matrix_obj};
use super::obj::{Dict, DictRef, Key, Obj, Op, PsError, Res, Shared, ps_err};
use super::predefined_cmap::ParentCMap;
use super::text::Draw;
use super::type1::Embedded;

/// Most codespace ranges, character and notdef mappings a CMap may hold.
const MAX_RANGES: usize = 1 << 16;
/// Most bytes of glyph data a Type 0 CIDFont may carry.
const MAX_GLYPH_DATA: usize = 64 << 20;
/// Most CMaps whose mappings are kept read between shows.
const MAX_CMAPS: usize = 8;
/// Longest code a codespace range may give (PLRM 3rd ed., §5.11.5: the bytes of an integer).
const MAX_CODE: usize = 4;

/// The CMap entries the CIDInit operators fill: codespace ranges (`[lo hi …]`, strings), and
/// character and notdef mappings to CIDs (`[lo hi cid font …]`, the codes as strings).
const CODESPACE: &str = "CodeSpaceRange";
const CIDS: &str = "CIDRange";
const NOTDEFS: &str = "NotDefRange";
/// Mappings to a base font's character codes or glyph names (`[lo hi dst font …]`: `dst` a
/// string, a name, or an array of them, one a code).
const BASES: &str = "BFRange";
/// The name of the predefined CMap that a CMap extends, itself or through the CMaps it takes its
/// mappings from: the codes it has no mapping for are looked up there ([`ParentCMap`]).
const PARENT: &str = "UseCMap";
/// The ranges a code's lookup in a [`ParentCMap`] counts as compared: a binary search of a few
/// thousand in each of up to three CMaps.
const PARENT_WORK: u64 = 32;

/// The entries that hold a CIDFont's glyphs.
const GLYPHS: [&str; 4] = ["GlyphData", "GlyphDirectory", "sfnts", "BuildGlyph"];
/// The entry of a CIDFont from a FontSet that stands for its Compact Font Format data: a dictionary
/// of its own, which scaled copies of the CIDFont share ([`Interp::cff`]).
const CFF_DATA: &str = "CFFData";
/// Longest registry or ordering string of a character collection that is read.
const MAX_COLLECTION_NAME: usize = 64;
/// Most names of CIDFonts looked for among the installed fonts for their character collection.
const MAX_COLLECTIONS: usize = 256;

/// The character collections of the CIDFonts a file only names ([`Interp::missing_cid_unicode`]).
#[derive(Default)]
pub(super) struct Collections {
    /// The CID → Unicode CMap for each CIDFont name looked for among the installed fonts.
    named: std::collections::BTreeMap<Rc<str>, Option<CMapName<'static>>>,
    /// The CID → Unicode CMaps read (`None` for one that can't be read).
    tables: Vec<(CMapName<'static>, Option<Rc<CidUnicode>>)>,
    /// The carried CMaps read for the predefined CMaps that the file's own extend, by name (`None`
    /// for one that can't be read).
    parents: Vec<(String, Option<Rc<CarriedCMap>>)>,
}

/// The mappings of the CMaps shown with so far, the most recent last.
pub(super) type CMaps = Vec<(CMapKey, Rc<CMap>)>;

/// What a CMap's mappings were read from: its character mapping, codespace, notdef mapping and
/// base-font mapping arrays, and the name of the predefined CMap it extends.
pub(super) struct CMapKey {
    arrays: [Option<Shared<Obj>>; 4],
    parent: Option<Rc<str>>,
}

impl CMapKey {
    /// Whether both are the same arrays, over the same predefined CMap.
    fn same(&self, other: &Self) -> bool {
        let same = |(a, b): (&Option<Shared<Obj>>, &Option<Shared<Obj>>)| match (a, b) {
            (Some(a), Some(b)) => a.same(b),
            (None, None) => true,
            _ => false,
        };
        self.parent == other.parent && self.arrays.iter().zip(&other.arrays).all(same)
    }
}

/// A CMap's mappings, read from its dictionary.
pub(super) struct CMap {
    /// The predefined CMap it extends.
    parent: Option<ParentCMap>,
    /// Codespace ranges: each byte's bounds.
    space: Vec<Vec<(u8, u8)>>,
    /// Character mappings (code length, first code, last code, first CID, font), latest first.
    cids: Vec<(usize, u32, u32, u32, usize)>,
    /// Notdef mappings, latest first.
    notdefs: Vec<(usize, u32, u32, u32, usize)>,
    /// Mappings to base-font codes or glyph names (code length, first code, last code, what
    /// the first code maps to, font), latest first.
    bases: Vec<(usize, u32, u32, Obj, usize)>,
}

/// What a code maps to in a base font (`beginbfchar`, `beginbfrange`).
#[derive(Clone)]
pub(super) enum Base {
    Code(u8),
    Name(Rc<str>),
}

/// A character of an `FMapType` 9 font: its code's descendant font and CID, and the notdef
/// mapping's descendant font and CID for when the character has no glyph.
pub(super) struct CidChar {
    pub font: usize,
    pub cid: Option<u32>,
    /// The character encoded by a code whose CID comes from a predefined Unicode CMap.
    pub unicode: Option<char>,
    pub notdef: Option<(usize, u32)>,
    /// The base-font code or glyph name a `bfchar` or `bfrange` mapping gives it, instead of a
    /// CID.
    pub base: Option<Base>,
    /// The value of its code (`<8001>` is 32769).
    pub value: u32,
    /// How well its CID is known.
    pub known: Known,
}

/// How well the CID of a character is known.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Known {
    /// It is the one the file's CMap, or the predefined CMap it extends, gives the code.
    Exactly,
    /// A stand-in gives the CID, which may select a different character or glyph form.
    /// For a Unicode CMap, the code identifies the character and only the glyph form may differ.
    Nearly,
    /// VectorCraft doesn't have the CIDs of the predefined CMap, which may map the code.
    Not,
}

/// Which characters among some may differ from the file's or are left out, as VectorCraft doesn't have
/// the predefined CMap they are in, or has no outline to draw them with.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Unsure {
    /// Some are read by a stand-in for the CMap ([`Known::Nearly`]).
    pub near: bool,
    /// Some are shown as missing glyphs ([`Known::Not`]).
    pub unmapped: bool,
    /// Some have outlines that can't be drawn, added to a path ([`super::text::OTHER_OUTLINES`]).
    pub undrawn: bool,
    /// Some are in a CMap that can't be read and are left out ([`super::text::UNREAD_CMAP`]).
    pub unread: bool,
    /// Some are left out because the file doesn't carry their CIDFont and their CIDs stand for no known
    /// characters ([`super::text::MISSING_CID_FONT`]).
    pub no_font: bool,
    /// Some are left out because their font has no glyph for them or for missing characters
    /// ([`super::text::NO_NOTDEF`]).
    pub no_glyph: bool,
    /// Some have a glyph name that says no character ([`super::text::UNREAD_NAMES`]).
    pub unread_name: bool,
    /// Some have outlines whose strokes may be misplaced ([`super::text::SCATTERED_STROKES`]).
    pub scattered: bool,
}

impl Unsure {
    /// Count the characters of `other` with these.
    pub fn include(&mut self, other: Self) {
        self.near |= other.near;
        self.unmapped |= other.unmapped;
        self.undrawn |= other.undrawn;
        self.unread |= other.unread;
        self.no_font |= other.no_font;
        self.no_glyph |= other.no_glyph;
        self.unread_name |= other.unread_name;
        self.scattered |= other.scattered;
    }

    /// Those whose outlines a path of these characters doesn't have.
    pub fn without_outlines(self) -> Self {
        Self { near: false, unmapped: false, unread_name: false, scattered: false, ..self }
    }

    /// The characters of `each` counted together.
    pub fn together(each: &[Self]) -> Self {
        let mut all = Self::default();
        each.iter().for_each(|u| all.include(*u));
        all
    }
}

impl CMap {
    /// The mappings of CMap dictionary `d`, which extends predefined CMap `parent`.
    fn read(d: &Dict, parent: Option<ParentCMap>) -> Self {
        let items = |k: &str| d.get(&Key::name(k)).and_then(|a| a.items().map(|i| i.to_vec())).unwrap_or_default();
        let bytes = |o: &Obj| match o {
            // A longer code is none, and isn't copied.
            Obj::Str(s) if s.len() <= MAX_CODE => Some(s.to_vec()),
            _ => None,
        };
        let space = items(CODESPACE)
            .as_chunks::<2>()
            .0
            .iter()
            .filter_map(|[lo, hi]| {
                let (lo, hi) = (bytes(lo)?, bytes(hi)?);
                (!lo.is_empty() && lo.len() == hi.len() && lo.len() <= MAX_CODE).then(|| lo.into_iter().zip(hi).collect())
            })
            .chain(parent.iter().flat_map(ParentCMap::ranges))
            .collect();
        let maps = |k: &str| -> Vec<(usize, u32, u32, u32, usize)> {
            items(k)
                .as_chunks::<4>()
                .0
                .iter()
                .rev()
                .filter_map(|[lo, hi, cid, font]| {
                    let (lo, hi) = (bytes(lo)?, bytes(hi)?);
                    let cid = cid.as_num().filter(|c| (0.0..=f64::from(u32::MAX)).contains(c))? as u32;
                    let font = font.as_num().filter(|f| (0.0..=255.0).contains(f))? as usize;
                    (!lo.is_empty() && lo.len() == hi.len() && lo.len() <= MAX_CODE).then(|| (lo.len(), code(&lo), code(&hi), cid, font))
                })
                .collect()
        };
        let bases = items(BASES)
            .as_chunks::<4>()
            .0
            .iter()
            .rev()
            .filter_map(|[lo, hi, dst, font]| {
                let (lo, hi) = (bytes(lo)?, bytes(hi)?);
                let font = font.as_num().filter(|f| (0.0..=255.0).contains(f))? as usize;
                (!lo.is_empty() && lo.len() == hi.len() && lo.len() <= MAX_CODE).then(|| (lo.len(), code(&lo), code(&hi), dst.clone(), font))
            })
            .collect();
        Self { parent, space, cids: maps(CIDS), notdefs: maps(NOTDEFS), bases }
    }

    /// The CIDs the predefined CMap it extends gives the code of `n` bytes with value `c`: of its
    /// character mapping, and of its notdef mapping (those of the codes below 0x20).
    fn inherited(&self, c: u32, n: usize) -> (Option<u32>, Option<u32>) {
        let cid = self.parent.as_ref().and_then(|p| p.cid(c, n));
        if c < 0x20 { (None, cid) } else { (cid, None) }
    }

    /// The characters of show string `s` (PLRM 3rd ed., §5.11.5 "CMap Mapping" and "Handling
    /// Undefined Characters"), and how many ranges and mappings were compared to find them. It
    /// stops once that passes `limit` (the characters found so far, and the work done).
    pub fn decode(&self, s: &[u8], limit: u64) -> (Vec<CidChar>, u64) {
        let mut out = Vec::with_capacity(s.len() / 2);
        let mut work = 0u64;
        let mut i = 0;
        while let Some(rest) = s.get(i..).filter(|r| !r.is_empty() && work <= limit) {
            let matched = (1..=MAX_CODE.min(rest.len())).find(|&n| {
                work += self.space.len() as u64;
                self.space.iter().any(|r| r.len() == n && fits(r, rest))
            });
            let n = match matched {
                Some(n) => n,
                // An invalid code: as many bytes as the best partly matching range's codes.
                None => self.partial(rest),
            };
            let n = n.clamp(1, rest.len());
            let c = code(rest.get(..n).unwrap_or_default());
            let find = |maps: &[(usize, u32, u32, u32, usize)], work: &mut u64| {
                let at = maps.iter().position(|m| m.0 == n && (m.1..=m.2).contains(&c));
                *work += at.map_or(maps.len(), |k| k + 1) as u64;
                at.and_then(|k| maps.get(k)).map(|m| (m.4, m.3.saturating_add(c - m.1), m.3))
            };
            // The codes the CMap itself has no mapping for take those of the predefined CMap it
            // extends, in font 0.
            let (inherited, inherited_notdef) = self.inherited(c, n);
            work += if self.parent.is_some() { PARENT_WORK } else { 0 };
            let notdef = find(&self.notdefs, &mut work).map(|(font, _, cid)| (font, cid)).or(inherited_notdef.map(|cid| (0, cid)));
            let at = self.bases.iter().position(|m| m.0 == n && (m.1..=m.2).contains(&c));
            work += at.map_or(self.bases.len(), |k| k + 1) as u64;
            let base = at.and_then(|k| self.bases.get(k)).and_then(|m| Some((m.4, base_of(&m.3, c - m.1)?)));
            let own = find(&self.cids, &mut work).map(|(font, cid, _)| (font, cid));
            let cid = own.or(inherited.filter(|_| base.is_none()).map(|cid| (0, cid)));
            let known = match &self.parent {
                Some(p) if cid.is_none() && base.is_none() && inherited_notdef.is_none() && p.unread(c, n) => Known::Not,
                Some(p) if own.is_none() && cid.is_some() && !p.exact() => Known::Nearly,
                _ => Known::Exactly,
            };
            let none = CidChar { font: 0, cid: None, unicode: None, notdef: None, base: None, value: c, known };
            out.push(match (matched.is_some(), cid, base) {
                (true, Some((font, cid)), _) => {
                    let unicode = self.parent.as_ref().filter(|_| own.is_none()).and_then(|p| p.character(c, n));
                    CidChar { font, cid: Some(cid), unicode, notdef, ..none }
                }
                (true, None, Some((font, base))) => CidChar { font, base: Some(base), ..none },
                // No character mapping: the notdef mapping's CID, else font 0's CID 0.
                (true, None, None) => CidChar { notdef, ..none },
                (false, ..) => none,
            });
            i += n;
        }
        (out, work)
    }

    /// How many bytes an invalid code at the start of `rest` takes: the length of the codes of
    /// the range matching the most of its first bytes (the shortest of those), or of the
    /// shortest range when none matches its first byte.
    fn partial(&self, rest: &[u8]) -> usize {
        let prefix = |r: &[(u8, u8)]| r.iter().zip(rest).take_while(|((lo, hi), b)| (lo..=hi).contains(b)).count();
        let best = self.space.iter().map(|r| prefix(r)).max().unwrap_or(0);
        let pick = self.space.iter().filter(|r| best == 0 || prefix(r) == best).map(Vec::len).min();
        pick.unwrap_or(1)
    }
}

/// What the code `k` codes after the first of a base-font mapping to `dst` maps to: a string's
/// code with its last byte that much higher, the `k`th of an array of codes and names, or a
/// name (TN #5099, `beginbfrange`).
fn base_of(dst: &Obj, k: u32) -> Option<Base> {
    match dst {
        // An array's elements are read as codes and names only: an array may hold itself, so
        // reading its arrays in turn could recurse without end.
        Obj::Array { items, .. } => base_of_leaf(items.borrow().get(usize::try_from(k).ok()?)?, 0),
        _ => base_of_leaf(dst, k),
    }
}

/// [`base_of`] for a string or a name (one too long to name a glyph gives none).
fn base_of_leaf(dst: &Obj, k: u32) -> Option<Base> {
    match dst {
        Obj::Str(s) => {
            let last = u32::from(s.len().checked_sub(1).and_then(|i| s.get(i))?).checked_add(k)?;
            Some(Base::Code(u8::try_from(last).ok()?))
        }
        Obj::Name(n) if k == 0 && !super::text::too_long(n) => Some(Base::Name(n.clone())),
        _ => None,
    }
}

/// The name under `key` of CMap dictionary `d`. No predefined CMap name is longer than 32 bytes: a
/// longer one is none.
fn cmap_name(d: &Dict, key: &str) -> Option<Rc<str>> {
    match d.get(&Key::name(key)) {
        Some(Obj::Name(n)) if n.len() <= 32 => Some(n.clone()),
        _ => None,
    }
}

/// Whether CMap dictionary `d` extends a predefined Unicode CMap the file doesn't define.
pub(super) fn extends_unicode(d: &Dict) -> bool {
    cmap_name(d, PARENT).is_some_and(|name| super::predefined_cmap::unicode_cmap(&name).is_some())
}

/// The predefined CMap whose mappings a CMap takes with those of CMap dictionary `d`: `d` itself
/// when it stands for one the file doesn't define ([`Interp::find_cmap`]), else the one it extends.
fn predefined_parent(d: &Dict) -> Option<Rc<str>> {
    if d.contains_key(&Key::name(CODESPACE)) {
        return cmap_name(d, PARENT);
    }
    cmap_name(d, PARENT).or_else(|| cmap_name(d, "CMapName").filter(|name| super::predefined_cmap::known(name)))
}

/// The character collection `CIDSystemInfo` dictionary `info` gives (PLRM 3rd ed., §5.11.2).
fn collection(info: &Obj) -> Option<CidFamily> {
    let Obj::Dict(d) = info else { return None };
    let d = d.borrow();
    let part = |k: &str| match d.get(&Key::name(k)) {
        Some(Obj::Str(s)) if s.len() <= MAX_COLLECTION_NAME => Some(s.to_vec()),
        _ => None,
    };
    Some(CidFamily::from_registry_ordering(&part("Registry")?, &part("Ordering")?))
}

/// The character collection of the installed CID-keyed font with PostScript name `name`. A font an
/// open document uses from a file of its own isn't one: a file reads alike whatever is open.
fn installed_collection(name: &str) -> Option<CidFamily> {
    let face = vectorcraft_text::FontDb::global().installed_postscript(name)?;
    let font = skrifa::FontRef::from_index(face.file_data(), face.face_index()).ok()?;
    cff_collection(font.table_data(skrifa::Tag::new(b"CFF "))?.as_bytes())
}

/// The character collection of the CID-keyed font in Compact Font Format data `cff`, from its
/// `ROS` operator (Adobe Technical Note #5176, §18).
pub(super) fn cff_collection(cff: &[u8]) -> Option<CidFamily> {
    let cff = CffTable::read(FontData::new(cff)).ok()?;
    let top = cff.top_dicts().get(0)?;
    let (registry, ordering) = dict::entries(top, None).filter_map(Result::ok).find_map(|e| match e {
        dict::Entry::Ros { registry, ordering, .. } => Some((registry, ordering)),
        _ => None,
    })?;
    Some(CidFamily::from_registry_ordering(cff.string(registry)?, cff.string(ordering)?))
}

/// Does code `bytes` (as long as `range`, at least) start in codespace range `range`?
fn fits(range: &[(u8, u8)], bytes: &[u8]) -> bool {
    range.len() <= bytes.len() && range.iter().zip(bytes).all(|((lo, hi), b)| (lo..=hi).contains(&b))
}

/// The number a code's bytes make, the first byte highest.
fn code(bytes: &[u8]) -> u32 {
    bytes.iter().take(MAX_CODE).fold(0u32, |c, b| c << 8 | u32::from(*b))
}

/// The number `n` bytes at `at` of `data` make, the first byte highest.
fn number(data: &[u8], at: usize, n: usize) -> Option<u64> {
    let bytes = data.get(at..at.checked_add(n)?)?;
    (n <= 8).then(|| bytes.iter().fold(0u64, |v, b| v << 8 | u64::from(*b)))
}

/// A predefined Identity CMap: two-byte codes, each the CID of its own value; vertical for
/// `Identity-V`.
pub(super) fn identity(name: &str, vertical: bool) -> Obj {
    let full = || Obj::string(vec![0xff, 0xff]);
    let zero = || Obj::string(vec![0, 0]);
    let mut d = Dict::new();
    d.insert(Key::name("CMapName"), Obj::name(name));
    d.insert(Key::name("CMapType"), Obj::Int(1));
    d.insert(Key::name("WMode"), Obj::Int(i64::from(vertical)));
    d.insert(Key::name(CODESPACE), Obj::array(vec![zero(), full()]));
    d.insert(Key::name(CIDS), Obj::array(vec![zero(), full(), Obj::Int(0), Obj::Int(0)]));
    Obj::dict(d)
}

impl Interp<'_> {
    /// `composefont` and the operators of the `CIDInit` and `FontSetInit` procedure sets.
    pub fn cid_op(&mut self, op: Op) -> Res {
        use Op::*;
        match op {
            // A CMap's mappings take font 0 until its own `usefont` (Adobe Technical Note #5014).
            BeginCMap => self.cmap_font = 0,
            EndCMap | EndRearrangedFont => {}
            BeginCodeSpaceRange | BeginBfChar | BeginBfRange | BeginCidChar | BeginCidRange | BeginNotDefChar | BeginNotDefRange => {
                self.pop_int()?;
                self.push(Obj::Mark)?;
            }
            EndCodeSpaceRange => {
                let items = self.pop_mark_items()?;
                if items.len() % 2 != 0 || !items.iter().all(|o| matches!(o, Obj::Str(_))) {
                    return ps_err("typecheck", "endcodespacerange");
                }
                self.cmap_append(CODESPACE, items)?;
            }
            EndCidChar | EndCidRange | EndNotDefChar | EndNotDefRange => {
                let items = self.pop_mark_items()?;
                let per = if matches!(op, EndCidChar | EndNotDefChar) { 2 } else { 3 };
                if items.len() % per != 0 {
                    return ps_err("rangecheck", op.name());
                }
                let mut out = Vec::with_capacity(items.len() / per * 4);
                for m in items.chunks_exact(per) {
                    let (lo, hi, cid) = match m {
                        [lo, cid] => (lo, lo, cid),
                        [lo, hi, cid] => (lo, hi, cid),
                        _ => return ps_err("rangecheck", op.name()),
                    };
                    if !(matches!(lo, Obj::Str(_)) && matches!(hi, Obj::Str(_)) && cid.as_num().is_some()) {
                        return ps_err("typecheck", op.name());
                    }
                    out.extend([lo.clone(), hi.clone(), cid.clone(), Obj::Int(self.cmap_font)]);
                }
                self.cmap_append(if matches!(op, EndCidChar | EndCidRange) { CIDS } else { NOTDEFS }, out)?;
            }
            // Mappings to character codes or names in base fonts (TN #5099, §§3.3 and 4).
            EndBfChar | EndBfRange => {
                let items = self.pop_mark_items()?;
                let per = if op == EndBfChar { 2 } else { 3 };
                if items.len() % per != 0 {
                    return ps_err("rangecheck", op.name());
                }
                let mut out = Vec::with_capacity(items.len() / per * 4);
                for m in items.chunks_exact(per) {
                    let (lo, hi, dst) = match m {
                        [lo, dst] => (lo, lo, dst),
                        [lo, hi, dst] => (lo, hi, dst),
                        _ => return ps_err("rangecheck", op.name()),
                    };
                    if !(matches!(lo, Obj::Str(_)) && matches!(hi, Obj::Str(_)) && matches!(dst, Obj::Str(_) | Obj::Name(_) | Obj::Array { .. })) {
                        return ps_err("typecheck", op.name());
                    }
                    out.extend([lo.clone(), hi.clone(), dst.clone(), Obj::Int(self.cmap_font)]);
                }
                self.cmap_append(BASES, out)?;
            }
            UseFont => {
                let n = self.pop_int()?;
                self.cmap_font = n.clamp(0, 255);
            }
            UseCMap => {
                let name = self.pop()?;
                let parent = self.find_cmap(&name)?;
                let d = self.dicts.last().cloned().ok_or(PsError::Ps("dictstackunderflow", "usecmap".into()))?;
                // The mappings of a predefined CMap are not copied: its name is kept, and each code is
                // looked up in it when type is shown.
                let predefined = predefined_parent(&parent.borrow());
                for k in [CODESPACE, CIDS, NOTDEFS, BASES] {
                    // Both arrays are copied into a new one: charged by its size first, as
                    // `cmap_append` charges its copy, so `usecmap` of a large CMap in a loop runs
                    // out of the budgets instead of the memory.
                    let len = |c: &DictRef| c.borrow().get(&Key::name(k)).and_then(|a| a.items().map(|i| i.len())).unwrap_or(0);
                    let n = len(&parent).saturating_add(len(&d));
                    if n > MAX_RANGES * 4 {
                        return Err(PsError::Limit("a CMap has too many mappings"));
                    }
                    self.alloc(n.saturating_mul(std::mem::size_of::<Obj>()))?;
                    self.spend_bytes(n.saturating_mul(std::mem::size_of::<Obj>()))?;
                    let theirs = parent.borrow().get(&Key::name(k)).and_then(|a| a.items().map(|i| i.to_vec())).unwrap_or_default();
                    let ours = d.borrow().get(&Key::name(k)).and_then(|a| a.items().map(|i| i.to_vec())).unwrap_or_default();
                    // The parent's mappings first: the CMap's own come later and win.
                    let all: Vec<Obj> = theirs.into_iter().chain(ours).collect();
                    if all.len() > MAX_RANGES * 4 {
                        return Err(PsError::Limit("a CMap has too many mappings"));
                    }
                    self.insert(&d, Key::name(k), Some(Obj::array(all)))?;
                }
                if let Some(name) = predefined
                    && !d.borrow().contains_key(&Key::name(PARENT))
                {
                    self.insert(&d, Key::name(PARENT), Some(Obj::Name(name)))?;
                }
                let w = parent.borrow().get(&Key::name("WMode")).cloned();
                if let Some(w) = w
                    && !d.borrow().contains_key(&Key::name("WMode"))
                {
                    self.insert(&d, Key::name("WMode"), Some(w))?;
                }
            }
            BeginRearrangedFont => {
                self.pop()?;
                self.pop()?;
            }
            BeginUseMatrix => {
                self.pop_int()?;
            }
            EndUseMatrix => {
                self.pop()?;
            }
            StartData => self.start_data()?,
            ComposeFont => self.compose_font()?,
            _ => return ps_err("undefined", op.name()),
        }
        Ok(())
    }

    /// The operands down to the mark that a `begin…` operator pushed.
    fn pop_mark_items(&mut self) -> Res<Vec<Obj>> {
        self.spend_bytes(self.stack.len())?;
        let at = self.stack.iter().rposition(|o| matches!(o, Obj::Mark)).ok_or(PsError::Ps("unmatchedmark", String::new()))?;
        self.spend((self.stack.len() - at) as u64)?;
        let items = self.stack.split_off(at + 1);
        self.stack.pop();
        Ok(items)
    }

    /// `items` added to the CMap being defined (the current dictionary) under `key`.
    fn cmap_append(&mut self, key: &str, items: Vec<Obj>) -> Res {
        let d = self.dicts.last().cloned().ok_or(PsError::Ps("dictstackunderflow", key.into()))?;
        let old = d.borrow().get(&Key::name(key)).and_then(|a| a.items().cloned());
        let n = old.as_ref().map_or(0, Shared::len);
        if n.saturating_add(items.len()) > MAX_RANGES * 4 {
            return Err(PsError::Limit("a CMap has too many mappings"));
        }
        self.alloc(items.len() * std::mem::size_of::<Obj>())?;
        // The mappings so far are copied too: a CMap of many small blocks pays for each copy.
        self.spend_bytes(n.saturating_mul(std::mem::size_of::<Obj>()))?;
        let mut all = old.map(|i| i.to_vec()).unwrap_or_default();
        all.extend(items);
        self.insert(&d, Key::name(key), Some(Obj::array(all)))
    }

    /// CMap `name` (a name, or a CMap dictionary itself).
    pub(super) fn find_cmap(&mut self, name: &Obj) -> Res<DictRef> {
        if let Obj::Dict(d) = name {
            return Ok(d.clone());
        }
        let key = self.key_of(name)?.ok_or(PsError::Ps("typecheck", "CMap".into()))?;
        if let Some(Obj::Dict(d)) = self.instances(&Obj::name("CMap"))?.borrow().get(&key) {
            return Ok(d.clone());
        }
        let text = name.text().map(|t| t.to_string()).unwrap_or_default();
        // A predefined CMap the file doesn't define, without its mappings: its codes are read by
        // its name when type is set (see `text`).
        let predefined = super::predefined_cmap::known(&text).then(|| super::predefined_cmap::vertical(&text));
        match predefined {
            Some(vertical) => {
                // Made again each time it is named: three entries and the name.
                self.alloc(3 * std::mem::size_of::<(Key, Obj)>() + text.len())?;
                let mut d = Dict::new();
                d.insert(Key::name("CMapName"), Obj::name(&text));
                d.insert(Key::name("CMapType"), Obj::Int(1));
                d.insert(Key::name("WMode"), Obj::Int(i64::from(vertical)));
                Ok(DictRef::new(d))
            }
            None => Err(PsError::Ps("undefinedresource", text)),
        }
    }

    /// CIDFont `name` (a name, or a dictionary itself): one the program defined, in the CIDFont
    /// category or as a font, else a CIDFont of that name without glyphs (its characters are
    /// set as type when they are known: [`Self::missing_cid_unicode`]).
    pub(super) fn find_cid_font(&mut self, name: &Obj) -> Res<DictRef> {
        if let Obj::Dict(d) = name {
            return Ok(d.clone());
        }
        let key = self.key_of(name)?.ok_or(PsError::Ps("typecheck", "composefont".into()))?;
        if let Some(Obj::Dict(d)) = self.instances(&Obj::name("CIDFont"))?.borrow().get(&key) {
            return Ok(d.clone());
        }
        if let Some(Obj::Dict(d)) = self.fonts.borrow().get(&key) {
            return Ok(d.clone());
        }
        // Made again for each name asked for, and kept by the font over it: the name, four entries,
        // and the six numbers of the matrix.
        self.keep_key(name, &key)?;
        self.alloc(4 * std::mem::size_of::<(Key, Obj)>() + 6 * std::mem::size_of::<Obj>())?;
        let mut d = Dict::new();
        d.insert(Key::name("CIDFontName"), key.obj());
        d.insert(Key::name("CIDFontType"), Obj::Int(0));
        d.insert(Key::name("FontType"), Obj::Int(9));
        d.insert(Key::name("FontMatrix"), matrix_obj(craft_geom::Affine::scale(0.001)));
        Ok(DictRef::new(d))
    }

    /// Whether `font` is a CIDFont the file names without its glyphs.
    pub(super) fn missing_cid_font(&self, font: &DictRef) -> bool {
        let named = {
            let f = font.borrow();
            let has = |k: &str| f.contains_key(&Key::name(k));
            has("CIDFontType") && !GLYPHS.iter().any(|k| has(k))
        };
        named && self.cff_of(font).is_none()
    }

    /// The CID → Unicode CMap for the CIDs of descendant `number`, `font`, of a CID-keyed font over
    /// CMap `cmap`, when `font` is a [missing CIDFont](Self::missing_cid_font): that of the character
    /// collection its own `CIDSystemInfo` gives, else the CMap's (a dictionary, or an array of one a
    /// descendant: PLRM 3rd ed., §5.11) unless that is Adobe-Identity, else for descendant 0 that of
    /// the predefined CMap the CMap extends, else the one CIDFonts of its name have. Over a CMap that
    /// gives Adobe-Identity, the name goes before the predefined CMap. `None` when the file carries
    /// the glyphs, nothing tells the character collection, or the one given has no such CMap.
    pub(super) fn missing_cid_unicode(&mut self, font: &DictRef, cmap: &DictRef, number: usize) -> Res<Option<Rc<CidUnicode>>> {
        if !self.missing_cid_font(font) {
            return Ok(None);
        }
        let (own, name) = {
            let f = font.borrow();
            let name = f.get(&Key::name("CIDFontName")).or_else(|| f.get(&Key::name("FontName"))).and_then(super::text::font_name);
            (f.get(&Key::name("CIDSystemInfo")).and_then(collection), name)
        };
        let table = match own {
            Some(family) => family.ucs2_cmap(),
            None => {
                let info = match cmap.borrow().get(&Key::name("CIDSystemInfo")) {
                    Some(Obj::Array { items, .. }) => items.borrow().get(number).and_then(collection),
                    info => info.and_then(collection),
                };
                let identity = info == Some(CidFamily::AdobeIdentity);
                match info {
                    Some(family) if !identity => family.ucs2_cmap(),
                    // Adobe-Identity in a CMap says nothing of the characters.
                    _ => {
                        let parent = cmap_name(&cmap.borrow(), PARENT).filter(|_| number == 0);
                        let parent = parent.and_then(|parent| self.parent_cmap(&parent)?.family());
                        let named = match name {
                            Some(name) if identity || parent.is_none() => self.named_collection(super::text::without_subset_tag(&name))?,
                            _ => None,
                        };
                        named.or(parent.and_then(|family| family.ucs2_cmap()))
                    }
                }
            }
        };
        let Some(table) = table else { return Ok(None) };
        if let Some((_, read)) = self.cid_collections.tables.iter().find(|(t, _)| *t == table) {
            return Ok(read.clone());
        }
        let read = super::predefined_cmap::cid_unicode(table).map(Rc::new);
        // One of the four character collections' tables, so the list stays short.
        self.cid_collections.tables.push((table, read.clone()));
        Ok(read)
    }

    /// Predefined CMap `name`, for a CMap of the file that extends it (each carried CMap is read once
    /// a file).
    fn parent_cmap(&mut self, name: &str) -> Option<ParentCMap> {
        let parents = &mut self.cid_collections.parents;
        ParentCMap::new(name, |carried| {
            if let Some((_, read)) = parents.iter().find(|(n, _)| n == carried) {
                return read.clone();
            }
            let read = super::predefined_cmap::read_carried(carried).map(Rc::new);
            // Only the names of carried CMaps reach here, so the list stays short.
            parents.push((carried.to_string(), read.clone()));
            read
        })
    }

    /// The CID → Unicode CMap of the character collection of the CIDFonts named `name`: that of a
    /// known printer or reader font, else that of the installed CID-keyed font of that name.
    fn named_collection(&mut self, name: &str) -> Res<Option<CMapName<'static>>> {
        if let Some(family) = super::predefined_cmap::known_cid_font(name) {
            return Ok(family.ucs2_cmap());
        }
        if name.len() > super::text::MAX_FONT_NAME {
            return Ok(None);
        }
        if let Some(table) = self.cid_collections.named.get(name) {
            return Ok(*table);
        }
        // Once the list is full, other names are read as fonts that aren't installed.
        if self.cid_collections.named.len() >= MAX_COLLECTIONS {
            return Ok(None);
        }
        // Each new name is looked for among the installed fonts.
        self.spend(64)?;
        let table = installed_collection(name).and_then(|family| family.ucs2_cmap());
        self.cid_collections.named.insert(Rc::from(name), table);
        Ok(table)
    }

    /// `key cmap [fonts] composefont font`: a Type 0 font with `FMapType` 9 over `cmap` and the
    /// CIDFonts (or fonts) named, defined as a font (PLRM 3rd ed., `composefont` in chapter 8).
    fn compose_font(&mut self) -> Res {
        let fonts = self.pop()?;
        let cmap = self.pop()?;
        let name = self.pop()?;
        let key = self.key_of(&name)?.ok_or(PsError::Ps("typecheck", "composefont".into()))?;
        let names = fonts.items().ok_or(PsError::Ps("typecheck", "composefont".into()))?;
        // Found first: an unknown CMap makes no font to count.
        let cmap = self.find_cmap(&cmap)?;
        // The new font keeps it as its name.
        self.keep_key(&name, &key)?;
        // Each name makes or finds a font, which the new font keeps with a code for it.
        self.spend(names.len() as u64)?;
        self.alloc(names.len().saturating_mul(2 * std::mem::size_of::<Obj>()))?;
        let names = names.to_vec();
        let mut deps = Vec::with_capacity(names.len());
        for n in &names {
            deps.push(Obj::Dict(self.find_cid_font(n)?));
        }
        let font = self.composed(key, cmap, deps)?;
        self.push(Obj::Dict(font))
    }

    /// The Type 0 font `key` with `FMapType` 9 over CMap `cmap` and descendants `deps`, defined
    /// as a font.
    pub(super) fn composed(&mut self, key: Key, cmap: DictRef, deps: Vec<Obj>) -> Res<DictRef> {
        // Kept for each font made: eight entries, its own entry among the fonts, and the six
        // numbers of the matrix.
        self.alloc(9 * std::mem::size_of::<(Key, Obj)>() + 6 * std::mem::size_of::<Obj>())?;
        let mut d = Dict::new();
        d.insert(Key::name("FontName"), key.obj());
        d.insert(Key::name("FontType"), Obj::Int(0));
        d.insert(Key::name("FMapType"), Obj::Int(9));
        d.insert(Key::name("FontMatrix"), matrix_obj(craft_geom::Affine::IDENTITY));
        d.insert(Key::name("Encoding"), Obj::array((0..deps.len() as i64).map(Obj::Int).collect()));
        d.insert(Key::name("FDepVector"), Obj::array(deps));
        if let Some(w) = cmap.borrow().get(&Key::name("WMode")).cloned() {
            d.insert(Key::name("WMode"), w);
        }
        d.insert(Key::name("CMap"), Obj::Dict(cmap));
        let font = DictRef::new(d);
        self.fonts.borrow_mut().insert(key, Obj::Dict(font.clone()));
        Ok(font)
    }

    /// `StartData`: `(Binary) n StartData` in a Type 0 CIDFont file reads its binary data section
    /// (`n` bytes after the space that ends the name, or `n` bytes in hexadecimal for `(Hex)`)
    /// into the CIDFont's `GlyphData`, defines the CIDFont (the current dictionary) as a resource
    /// and ends it and the CIDInit dictionary under it (Adobe Technical Note #5014, §4.3). A
    /// FontSet's `/name n StartData` (Compact Font Format data: PLRM 3rd ed., §5.8.1) defines its
    /// CID-keyed fonts as CIDFonts (see [`Self::font_set`]); its other fonts are set as type by
    /// name.
    fn start_data(&mut self) -> Res {
        // Glyph data is often larger than the most other operators take (`pop_count`).
        let n = self.pop_int()?;
        let kind = self.pop()?;
        let f = self.running.last().cloned().unwrap_or_else(|| Rc::new(std::cell::RefCell::new(super::data::Stream::Current)));
        if n < 0 {
            return ps_err("rangecheck", "StartData");
        }
        let n = usize::try_from(n).unwrap_or(usize::MAX);
        if n > MAX_GLYPH_DATA {
            return Err(PsError::Limit("a font's data is too large"));
        }
        // Reading the data counts its bytes as operations.
        self.alloc(n)?;
        let hex = match &kind {
            Obj::Str(_) => kind.is("Hex"),
            _ => false,
        };
        let data = if hex {
            let d = self.read_hex(&f, n)?;
            // The data can end with the `>` of a hexadecimal string.
            self.skip_hex_end(&f)?;
            d
        } else {
            self.read(&f, n)?
        };
        if !matches!(kind, Obj::Str(_)) {
            return self.font_set(data);
        }
        let d = self.dicts.last().cloned().ok_or(PsError::Ps("dictstackunderflow", "StartData".into()))?;
        self.insert(&d, Key::name("GlyphData"), Some(Obj::string(data)))?;
        // A Type 0 CIDFont without a matrix of its own: the 1000-unit glyph space of Type 1
        // fonts, and each FDArray matrix scaled to it (PLRM 3rd ed., §5.11.3).
        // The changes go through the journal, so `restore` undoes them as it does the program's.
        if !d.borrow().contains_key(&Key::name("FontMatrix")) {
            self.insert(&d, Key::name("FontMatrix"), Some(matrix_obj(craft_geom::Affine::scale(0.001))))?;
            let fds = d.borrow().get(&Key::name("FDArray")).and_then(|a| a.items().cloned());
            self.spend(fds.as_ref().map_or(0, Shared::len) as u64)?;
            for fd in fds.map(|i| i.to_vec()).unwrap_or_default() {
                if let Obj::Dict(fd) = fd {
                    let m = fd.borrow().get(&Key::name("FontMatrix")).and_then(|o| o.items().and_then(|i| super::interp::matrix_of(&i.borrow())));
                    if let Some(m) = m {
                        self.insert(&fd, Key::name("FontMatrix"), Some(matrix_obj(craft_geom::Affine::scale(1000.0) * m)))?;
                    }
                }
            }
        }
        let name = d.borrow().get(&Key::name("CIDFontName")).cloned().unwrap_or(Obj::Null);
        if let Some(k) = self.key_of(&name)? {
            let fonts = self.instances(&Obj::name("CIDFont"))?;
            if !fonts.borrow().contains_key(&k) {
                self.keep_key(&name, &k)?;
            }
            fonts.borrow_mut().insert(k, Obj::Dict(d.clone()));
        }
        if self.dicts.len() > 3 && self.dicts.last().is_some_and(|t| t.same(&d)) {
            self.pop_dict_stack();
            let cid_init = self.instances(&Obj::name("ProcSet"))?.borrow().get(&Key::name("CIDInit")).cloned();
            if let (Some(Obj::Dict(p)), Some(top)) = (cid_init, self.dicts.last())
                && top.same(&p)
                && self.dicts.len() > 3
            {
                self.pop_dict_stack();
            }
        }
        Ok(())
    }

    /// The CID-keyed fonts of FontSet data `data` (Compact Font Format: Adobe Technical Note
    /// #5176, a top DICT with `ROS`), each defined as a Type 0 CIDFont of its name in the CFF's
    /// Name INDEX, in glyph space of its units an em, whose glyphs are its Type 2 charstrings
    /// picked by the CIDs its charset gives them.
    fn font_set(&mut self, data: Vec<u8>) -> Res {
        let data: Rc<[u8]> = data.into();
        for index in 0..MAX_FONT_SET {
            let Ok(font) = CffFontRef::new_cff(&data, index, None) else { break };
            let Some(name) = font.metadata().and_then(|m| m.name().map(str::to_string)) else { continue };
            if !font.is_cid() || self.cff.len() >= MAX_CFF {
                continue;
            }
            let upem = f64::from(font.upem());
            let upem = if upem.is_finite() && upem >= 1.0 { upem } else { 1000.0 };
            let mut d = Dict::new();
            d.insert(Key::name("CIDFontName"), Obj::name(&name));
            d.insert(Key::name("CIDFontType"), Obj::Int(0));
            d.insert(Key::name("FontType"), Obj::Int(9));
            d.insert(Key::name("FontMatrix"), matrix_obj(craft_geom::Affine::scale(1.0 / upem)));
            let key = DictRef::new(Dict::new());
            d.insert(Key::name(CFF_DATA), Obj::Dict(key.clone()));
            self.instances(&Obj::name("CIDFont"))?.borrow_mut().insert(Key::name(&name), Obj::Dict(DictRef::new(d)));
            self.cff.push((key, Rc::new(Cff::new(data.clone(), index))));
        }
        Ok(())
    }

    /// The Compact Font Format data of CIDFont `font`, when it is from a FontSet or is a copy of
    /// one that is.
    fn cff_of(&self, font: &DictRef) -> Option<Rc<Cff>> {
        let f = font.borrow();
        let Some(Obj::Dict(key)) = f.get(&Key::name(CFF_DATA)) else { return None };
        self.cff.iter().find(|(k, _)| k.same(key)).map(|(_, c)| c.clone())
    }

    /// The mappings of CMap dictionary `d` (read once while it stays the same).
    pub(super) fn cmap(&mut self, d: &DictRef) -> Res<Rc<CMap>> {
        let array = |k: &str| d.borrow().get(&Key::name(k)).and_then(|a| a.items().cloned());
        let key = CMapKey { arrays: [array(CIDS), array(CODESPACE), array(NOTDEFS), array(BASES)], parent: cmap_name(&d.borrow(), PARENT) };
        if let Some((_, m)) = self.cmaps.iter().find(|(k, _)| k.same(&key)) {
            return Ok(m.clone());
        }
        // Every entry of the arrays is copied and looked at, a mapping or not. A mapping has up to
        // four.
        self.spend(key.arrays.iter().flatten().map(Shared::len).sum::<usize>().div_ceil(4) as u64)?;
        let parent = key.parent.as_ref().and_then(|name| self.parent_cmap(name));
        let m = Rc::new(CMap::read(&d.borrow(), parent));
        if self.cmaps.len() >= MAX_CMAPS {
            self.cmaps.remove(0);
        }
        self.cmaps.push((key, m.clone()));
        Ok(m)
    }

    /// Glyph `cid` of CIDFont `font`: its outline in the CIDFont's glyph space and its width
    /// there, or `None` when the font has no glyph for it (or isn't a CIDFont with glyphs). Each call
    /// makes the outline again and counts its elements against the operation budget, also when the
    /// caller only asks whether the font has the glyph.
    pub(super) fn cid_glyph(&mut self, font: &DictRef, cid: u32, draw: Draw) -> Res<Option<(BezPath, f64)>> {
        let (kind, count) = {
            let f = font.borrow();
            let num = |k: &str| f.get(&Key::name(k)).and_then(Obj::as_num);
            (num("CIDFontType"), num("CIDCount"))
        };
        let glyph = match kind {
            _ if count.is_some_and(|c| f64::from(cid) >= c) => None,
            Some(2.0) => self.cid_type2(font, cid, draw)?,
            Some(0.0) => self.cid_type0(font, cid)?,
            _ => None,
        };
        self.spend_outline(glyph.as_ref().map_or(0, |(outline, _)| outline.elements().len()))?;
        // Widths from the font's `Metrics` override the glyph's own (PLRM 3rd ed., §5.9.2).
        Ok(glyph.map(|(outline, w)| {
            let m = font.borrow().get(&Key::name("Metrics")).cloned();
            let w = match m {
                Some(Obj::Dict(m)) => match m.borrow().get(&Key::Int(i64::from(cid))) {
                    Some(o) => match o.as_num() {
                        Some(v) => v,
                        None => o
                            .items()
                            .and_then(|i| match i.len() {
                                2 => i.get(1).and_then(|v| v.as_num()),
                                4 => i.get(2).and_then(|v| v.as_num()),
                                _ => None,
                            })
                            .unwrap_or(w),
                    },
                    None => w,
                },
                _ => w,
            };
            (outline, if w.is_finite() { w } else { 0.0 })
        }))
    }

    /// Glyph `cid` of a Type 2 CIDFont: the TrueType glyph its `CIDMap` gives it (a string, or
    /// strings, of `GDBytes`-byte glyph indices by CID; a dictionary; or an integer added to the
    /// CID: PLRM 3rd ed., §5.11.3), its width in ems.
    fn cid_type2(&mut self, font: &DictRef, cid: u32, draw: Draw) -> Res<Option<(BezPath, f64)>> {
        let Some(data) = self.type42_data(font)? else { return Ok(None) };
        let gid = {
            let f = font.borrow();
            let gd = f.get(&Key::name("GDBytes")).and_then(Obj::as_num).filter(|n| (1.0..=4.0).contains(n)).map_or(2, |n| n as usize);
            match f.get(&Key::name("CIDMap")) {
                None => Some(u64::from(cid)),
                Some(Obj::Int(off)) => u64::try_from(i64::from(cid).saturating_add(*off)).ok(),
                Some(Obj::Dict(d)) => d.borrow().get(&Key::Int(i64::from(cid))).and_then(Obj::as_num).filter(|g| *g >= 0.0).map(|g| g as u64),
                Some(Obj::Str(s)) => (cid as usize).checked_mul(gd).and_then(|at| number(&s.borrow(), at, gd)),
                Some(Obj::Array { items, .. }) => {
                    // The strings one after another, each a whole number of entries. Those before the
                    // one the CID is in are gone through for each glyph.
                    let Some(mut at) = (cid as usize).checked_mul(gd) else { return Ok(None) };
                    let mut found = None;
                    let mut seen = 0;
                    for s in items.borrow().iter() {
                        seen += 1;
                        let Obj::Str(s) = s else { continue };
                        let s = s.borrow();
                        let len = s.len() - s.len() % gd;
                        if at < len {
                            found = number(&s, at, gd);
                            break;
                        }
                        at -= len;
                    }
                    self.spend_items(seen)?;
                    found
                }
                Some(_) => None,
            }
        };
        let Some(gid) = gid.and_then(|g| u32::try_from(g).ok()).filter(|g| *g <= u32::from(u16::MAX)) else { return Ok(None) };
        if (gid == 0 && cid != 0) || data.is_past_end(gid) {
            return Ok(None);
        }
        self.carried_glyph(&Embedded::TrueType(data), gid, draw)
    }

    /// Glyph `cid` of a Type 0 CIDFont: the Type 1 charstring its `GlyphDirectory` entry or
    /// its binary data section's offset table gives it, run with the subroutines of its
    /// FDArray dictionary's `Private` dictionary, in the FDArray dictionary's glyph space under
    /// the CIDFont's; its width in the CIDFont's glyph space.
    fn cid_type0(&mut self, font: &DictRef, cid: u32) -> Res<Option<(BezPath, f64)>> {
        if let Some(cff) = self.cff_of(font) {
            self.spend(64)?;
            let read = cff.gids_read().is_some();
            let glyph = cff.glyph(cid);
            self.spend(cff.take_work())?;
            // Reading the charset visits each of its glyphs.
            if !read {
                self.spend(cff.gids_read().unwrap_or(0) as u64)?;
            }
            return Ok(glyph);
        }
        let f = font.borrow();
        let num = |k: &str, default: f64| f.get(&Key::name(k)).and_then(Obj::as_num).unwrap_or(default);
        let fd_bytes = num("FDBytes", 0.0);
        let gd_bytes = num("GDBytes", 0.0);
        if !(0.0..=4.0).contains(&fd_bytes) || !(0.0..=4.0).contains(&gd_bytes) {
            return Ok(None);
        }
        let (fd_bytes, gd_bytes) = (fd_bytes as usize, gd_bytes as usize);
        let data: Option<Shared<u8>> = match f.get(&Key::name("GlyphData")) {
            Some(Obj::Str(s)) => Some(s.clone()),
            _ => None,
        };
        // The FDArray index and the charstring.
        let found: Option<(usize, Vec<u8>)> = match f.get(&Key::name("GlyphDirectory")) {
            Some(dir @ (Obj::Array { .. } | Obj::Dict(_))) => {
                let entry = match dir {
                    Obj::Dict(d) => d.borrow().get(&Key::Int(i64::from(cid))).cloned(),
                    _ => dir.items().and_then(|i| i.get(cid as usize)),
                };
                match entry {
                    Some(Obj::Str(s)) => {
                        let s = s.borrow();
                        let fd = number(&s, 0, fd_bytes).unwrap_or(0) as usize;
                        Some((fd, s.get(fd_bytes..).unwrap_or_default().to_vec()))
                    }
                    _ => None,
                }
            }
            _ => data.as_ref().and_then(|data| {
                let data = data.borrow();
                let map = num("CIDMapOffset", 0.0);
                if !(0.0..=data.len() as f64).contains(&map) {
                    return None;
                }
                let at = (map as usize).checked_add((cid as usize).checked_mul(fd_bytes + gd_bytes)?)?;
                let fd = if fd_bytes == 0 { 0 } else { number(&data, at, fd_bytes)? as usize };
                let start = number(&data, at + fd_bytes, gd_bytes)? as usize;
                let end = number(&data, at + 2 * fd_bytes + gd_bytes, gd_bytes)? as usize;
                Some((fd, data.get(start..end)?.to_vec()))
            }),
        };
        let Some((fd, charstring)) = found.filter(|(_, c)| !c.is_empty()) else { return Ok(None) };
        // The charstring was copied, and is run when the font has the rest.
        self.spend((charstring.len() as u64).saturating_add(64))?;
        let Some(Obj::Dict(fd)) = f.get(&Key::name("FDArray")).and_then(|a| a.items().and_then(|i| i.get(fd))) else { return Ok(None) };
        drop(f);
        let fd = fd.borrow();
        let fdm = fd
            .get(&Key::name("FontMatrix"))
            .and_then(|o| o.items().and_then(|i| super::interp::matrix_of(&i.borrow())))
            .unwrap_or(craft_geom::Affine::IDENTITY);
        let Some(Obj::Dict(private)) = fd.get(&Key::name("Private")).cloned() else { return Ok(None) };
        drop(fd);
        let len_iv = private.borrow().get(&Key::name("lenIV")).and_then(Obj::as_num).unwrap_or(4.0);
        let subrs = self.cid_subrs(&private, data.as_ref(), len_iv)?;
        let charstring = decrypt(&charstring, len_iv);
        let (glyph, work) = type1_glyph(&charstring, &subrs);
        // The subroutines it ran, which the evaluator limits for each glyph, not for the file.
        self.spend(work)?;
        let Some((outline, width)) = glyph else { return Ok(None) };
        let mut outline = outline;
        outline.apply_affine(fdm);
        let w = fdm * craft_geom::Point::new(width, 0.0) - fdm * craft_geom::Point::ZERO;
        Ok(Some((outline, w.x)))
    }

    /// The subroutines of a Type 0 CIDFont's FDArray `Private` dictionary `private`, decrypted
    /// with `len_iv`: its `Subrs` array, else the subroutine table of the CIDFont's binary data
    /// `data` (Adobe Technical Note #5014). Read once while they stay the same, and counted
    /// against the budgets before they are copied.
    fn cid_subrs(&mut self, private: &DictRef, data: Option<&Shared<u8>>, len_iv: f64) -> Res<Rc<Vec<Vec<u8>>>> {
        let same_data = |d: &Option<Shared<u8>>| match (d, data) {
            (Some(a), Some(b)) => a.same(b),
            (None, None) => true,
            _ => false,
        };
        if let Some(i) = self.cid_subrs.iter().position(|(p, d, _)| p.same(private) && same_data(d)) {
            let hit = self.cid_subrs.remove(i);
            let subrs = hit.2.clone();
            self.cid_subrs.push(hit);
            return Ok(subrs);
        }
        let p = private.borrow();
        // Each subroutine's bytes: a string of `Subrs`, or a range of the binary data.
        let strings: Option<Vec<Option<Shared<u8>>>> = match p.get(&Key::name("Subrs")) {
            Some(Obj::Array { items, .. }) => Some(
                items
                    .borrow()
                    .iter()
                    .map(|s| match s {
                        Obj::Str(s) => Some(s.clone()),
                        _ => None,
                    })
                    .collect(),
            ),
            _ => None,
        };
        let mut ranges: Vec<Option<(usize, usize)>> = Vec::new();
        if strings.is_none() {
            let num = |k: &str| p.get(&Key::name(k)).and_then(Obj::as_num).filter(|n| *n >= 0.0);
            if let (Some(map), Some(sd), Some(count), Some(data)) = (num("SubrMapOffset"), num("SDBytes"), num("SubrCount"), data) {
                let data = data.borrow();
                let (map, sd, count) = (map as usize, (sd as usize).min(4), (count as usize).min(MAX_RANGES));
                for i in 0..count {
                    let at = map.saturating_add(i.saturating_mul(sd));
                    let range = number(&data, at, sd).zip(number(&data, at.saturating_add(sd), sd));
                    ranges.push(range.map(|(a, b)| (a as usize, b as usize)).filter(|(a, b)| a <= b && *b <= data.len()));
                }
            }
        }
        drop(p);
        let total = match &strings {
            Some(strings) => strings.iter().flatten().fold(0usize, |t, s| t.saturating_add(s.len())),
            None => ranges.iter().flatten().fold(0usize, |t, (a, b)| t.saturating_add(b - a)),
        };
        if total > MAX_GLYPH_DATA {
            return Err(PsError::Limit("a font's subroutines are too large"));
        }
        self.alloc(total)?;
        self.spend_bytes(total)?;
        self.spend((strings.as_ref().map_or(ranges.len(), Vec::len) / 16) as u64)?;
        let subrs: Vec<Vec<u8>> = match (&strings, data) {
            (Some(strings), _) => strings.iter().map(|s| s.as_ref().map(|s| decrypt(&s.borrow(), len_iv)).unwrap_or_default()).collect(),
            (None, Some(data)) => {
                let data = data.borrow();
                ranges.iter().map(|r| r.and_then(|(a, b)| data.get(a..b)).map(|s| decrypt(s, len_iv)).unwrap_or_default()).collect()
            }
            (None, None) => vec![],
        };
        let subrs = Rc::new(subrs);
        if self.cid_subrs.len() >= MAX_SUBR_SETS {
            self.cid_subrs.remove(0);
        }
        self.cid_subrs.push((private.clone(), data.cloned(), subrs.clone()));
        Ok(subrs)
    }
}

/// Most fonts read from one FontSet.
const MAX_FONT_SET: u32 = 64;
/// Most CIDFonts read from FontSets.
const MAX_CFF: usize = 256;

/// A CID-keyed font in Compact Font Format data: the data and the font's index in it, and the
/// glyph its charset gives each CID (read when first asked).
pub(super) struct Cff {
    data: Rc<[u8]>,
    index: u32,
    gids: std::cell::OnceCell<std::collections::HashMap<u16, GlyphId>>,
    /// The charstring bytes glyphs entered, not yet charged.
    work: std::cell::Cell<u64>,
}

impl Cff {
    pub(super) fn new(data: Rc<[u8]>, index: u32) -> Self {
        Self { data, index, gids: std::cell::OnceCell::new(), work: std::cell::Cell::new(0) }
    }

    /// Whether the CID-to-glyph map has been read, and the glyphs it holds.
    fn gids_read(&self) -> Option<usize> {
        self.gids.get().map(std::collections::HashMap::len)
    }

    /// Glyph `cid`: the glyph the charset gives that CID, drawn from its Type 2 charstring with
    /// the subroutines and widths of its FDSelect subfont, in font units; `None` when the font
    /// has no glyph for it.
    pub(super) fn glyph(&self, cid: u32) -> Option<(BezPath, f64)> {
        let font = CffFontRef::new_cff(&self.data, self.index, None).ok()?;
        // The charset read once into a map, instead of searched for each glyph.
        let gids = self.gids.get_or_init(|| font.charset().map(|c| c.iter().map(|(g, sid)| (sid.to_u16(), g)).collect()).unwrap_or_default());
        let gid = *gids.get(&u16::try_from(cid).ok()?)?;
        if gid.to_u32() == 0 && cid != 0 {
            return None;
        }
        let sub = font.subfont(font.subfont_index(gid)?, &[]).ok()?;
        // Run as `CffFontRef::draw` does, through the counting context, so the subroutines a
        // glyph enters (up to a million operations each time) are paid for.
        let subrs = match sub.subrs_offset() {
            0 => Index::Empty,
            at => Index::new(self.data.get(at as usize..)?, false).ok()?,
        };
        let charstrings = font.charstrings().clone();
        let data = charstrings.get(gid.to_u32() as usize)?;
        let ctx = (&self.data[..], &charstrings, font.global_subrs(), &subrs);
        let mut pen = super::type42::Pen(BezPath::new(), 1.0);
        let transform = font.transform(&sub, None);
        let mut filter = NopFilterSink::new(&mut pen);
        let mut sink = TransformSink::new(&mut filter, transform);
        let (w, work) = super::type1::evaluate(&ctx, data, &mut sink);
        self.work.set(self.work.get().saturating_add(work));
        let w = w.ok()?.map(|w| w + sub.nominal_width()).or(sub.default_width());
        let w = w.map_or(0.0, |w| f64::from(transform.transform_h_metric(w).to_f32().max(0.0)));
        Some((pen.0, if w.is_finite() { w } else { 0.0 }))
    }

    /// The charstring bytes entered since the last call (see [`super::type1::evaluate`]).
    pub(super) fn take_work(&self) -> u64 {
        self.work.take()
    }
}

/// Most FDArray dictionaries whose subroutines are kept decrypted between glyphs.
const MAX_SUBR_SETS: usize = 32;

/// The decrypted subroutines of FDArray `Private` dictionaries, by the dictionary and the
/// CIDFont's binary data (see [`Interp::cid_subrs`]), the most recently used last.
pub(super) type CidSubrs = Vec<(DictRef, Option<Shared<u8>>, Rc<Vec<Vec<u8>>>)>;

/// Type 1 charstring `data` decrypted (the charstring key 4330, the first `len_iv` bytes
/// dropped: Adobe Type 1 Font Format, §7.2); as it is when `len_iv` is negative.
pub(super) fn decrypt(data: &[u8], len_iv: f64) -> Vec<u8> {
    if len_iv < 0.0 {
        return data.to_vec();
    }
    let mut r: u16 = 4330;
    let plain = data.iter().map(|&c| {
        let p = c ^ (r >> 8) as u8;
        r = (u16::from(c).wrapping_add(r)).wrapping_mul(52845).wrapping_add(22719);
        p
    });
    plain.skip(len_iv.min(64.0) as usize).collect()
}

/// The outline (glyph space) and width of decrypted Type 1 charstring `data`, with
/// subroutines `subrs`, or `None` when it can't be run; and the bytes of the charstrings it
/// entered (see [`super::type1::evaluate`]).
pub(super) fn type1_glyph(data: &[u8], subrs: &[Vec<u8>]) -> (Option<(BezPath, f64)>, u64) {
    let ctx = Type1 { subrs };
    let mut sink = Sink(BezPath::new());
    let (w, work) = super::type1::evaluate(&ctx, data, &mut sink);
    (w.ok().map(|w| (sink.0, w.map_or(0.0, |w| f64::from(w.to_f32())))), work)
}

/// What a Type 1 charstring runs with: its font's subroutines (no `seac` accents: a CIDFont's
/// glyphs have no names to build them from).
struct Type1<'a> {
    subrs: &'a [Vec<u8>],
}

impl CharstringContext for Type1<'_> {
    fn kind(&self) -> CharstringKind {
        CharstringKind::Type1
    }
    fn seac_components(&self, base: i32, _accent: i32) -> Result<[&[u8]; 2], CsError> {
        Err(CsError::InvalidSeacCode(base))
    }
    fn global_subr(&self, _index: i32) -> Result<&[u8], CsError> {
        Err(CsError::MissingSubroutines)
    }
    fn subr(&self, index: i32) -> Result<&[u8], CsError> {
        usize::try_from(index).ok().and_then(|i| self.subrs.get(i)).map(Vec::as_slice).ok_or(CsError::MissingSubroutines)
    }
}

/// A charstring's path, in glyph space.
struct Sink(BezPath);

impl CommandSink for Sink {
    fn move_to(&mut self, x: Fixed, y: Fixed) {
        self.0.move_to((f64::from(x.to_f32()), f64::from(y.to_f32())));
    }
    fn line_to(&mut self, x: Fixed, y: Fixed) {
        self.0.line_to((f64::from(x.to_f32()), f64::from(y.to_f32())));
    }
    fn curve_to(&mut self, cx0: Fixed, cy0: Fixed, cx1: Fixed, cy1: Fixed, x: Fixed, y: Fixed) {
        let p = |a: Fixed, b: Fixed| (f64::from(a.to_f32()), f64::from(b.to_f32()));
        self.0.curve_to(p(cx0, cy0), p(cx1, cy1), p(x, y));
    }
    fn close(&mut self) {
        self.0.close_path();
    }
}
