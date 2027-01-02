//! Fonts carried by exported documents (SVG `@font-face`): what a font's licence allows (its
//! OS/2 `fsType` flags) and font files holding only the characters a document uses.

use std::borrow::Cow;

use craft_font_cmap::{CharacterMap, Mapping, is_variation_selector};
use skrifa::charmap::MapVariant;
use skrifa::instance::{LocationRef, Size};
use skrifa::raw::TableProvider;
use skrifa::raw::tables::cmap::{CmapSubtable, PlatformId};
use skrifa::raw::tables::head::MacStyle;
use skrifa::raw::types::Tag;
use skrifa::{GlyphId, MetadataProvider};
use unicode_normalization::char::{decompose_canonical, is_combining_mark};
use unicode_script::{Script, UnicodeScript};
use write_fonts::dump_table;
use write_fonts::tables::os2::{Os2, SelectionFlags};
use write_fonts::tables::post::Post;
use write_fonts::types::{FWord, Version16Dot16};

use crate::FontFace;
use crate::coverage::selects_glyph;
pub(crate) use crate::sfnt::cmap;
use crate::sfnt::{os2_for, sfnt};
use crate::table_order;

/// What a font's licence lets a document do with it (OS/2 `fsType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Embedding {
    /// The font may be embedded, as a subset.
    Subset,
    /// The font may be embedded whole only (no subsetting).
    Whole,
    /// Restricted licence, bitmap embedding only, or a font that may be embedded whole only of which
    /// just a part is at hand ([`FontFace::embedding`]): the outlines may not be embedded.
    Forbidden,
}

impl Embedding {
    /// The permission an OS/2 `fsType` value grants. Bits 0–3 are the usage permissions (none:
    /// installable; 2: restricted; 4: preview and print; 8: editable), the most permissive one
    /// winning when several are set; bit 8 forbids subsetting and bit 9 allows bitmaps only.
    pub fn from_fs_type(fs: u16) -> Self {
        let restricted = fs & 0x0002 != 0 && fs & 0x000c == 0;
        if restricted || fs & 0x0200 != 0 {
            Self::Forbidden
        } else if fs & 0x0100 != 0 {
            Self::Whole
        } else {
            Self::Subset
        }
    }
}

/// The license flags (OS/2 `fsType`) of a font with glyphs of a font with flags `a` and of one with
/// flags `b`, in either order: the usage permission that allows less (restricted, then preview and
/// print, then editable, then installable), read as [`Embedding::from_fs_type`] reads it, with the
/// limits of both on subsetting (bit 8) and to bitmaps (bit 9). A font without flags reads as
/// preview and print (4), as a font built from it does ([`crate::build_file_font`]); equal flags
/// stay as they are.
pub fn stricter_fs_type(a: Option<u16>, b: Option<u16>) -> Option<u16> {
    if a == b {
        return a;
    }
    let (a, b) = (a.unwrap_or(4), b.unwrap_or(4));
    // The most permissive bit set; the lower the bit, the less it allows. None for installable.
    let usage = |fs: u16| [0x0008, 0x0004, 0x0002].into_iter().find(|bit| fs & bit != 0);
    let stricter = [usage(a), usage(b)].into_iter().flatten().min().unwrap_or(0);
    Some(stricter | ((a | b) & 0x0300))
}

/// A font file a document carries.
#[derive(Clone, Debug)]
pub struct EmbeddedFont {
    /// An OpenType file of the one face (`cmap`, `OS/2` and the other tables a viewer needs).
    pub data: Vec<u8>,
    /// CFF outlines (`font/otf`) rather than TrueType ones (`font/ttf`).
    pub cff: bool,
    /// Only the glyphs of the characters asked for; false: the whole face, as its licence asks,
    /// for its layout features ([`FontFace::needs_layout_for`], [`FontFace::needs_layout_for_cluster`])
    /// or as it can't be subset.
    pub subset: bool,
}

const CMAP: Tag = Tag::new(b"cmap");
const OS2: Tag = Tag::new(b"OS/2");
const POST: Tag = Tag::new(b"post");
const GDEF: Tag = Tag::new(b"GDEF");
const GPOS: Tag = Tag::new(b"GPOS");
const GSUB: Tag = Tag::new(b"GSUB");
/// The tables of a font for Apple systems that take the place of `GSUB` and `GPOS`, and those they read.
/// `mort` is the older form of `morx`.
const MORX: Tag = Tag::new(b"morx");
const MORT: Tag = Tag::new(b"mort");
const KERX: Tag = Tag::new(b"kerx");
const ANKR: Tag = Tag::new(b"ankr");
const FEAT: Tag = Tag::new(b"feat");
/// The tables with a font's layout features.
const LAYOUT_FEATURES: [Tag; 5] = [GSUB, GPOS, MORX, MORT, KERX];
/// The length of a version 0 `OS/2` table.
const OS2_LEN: usize = 78;
/// The length of the header of a `post` table.
const POST_LEN: usize = 32;
/// The version of a `post` table with a list of glyph names.
const POST_V2: [u8; 4] = [0, 2, 0, 0];
/// The most variation sequences that are read from a font for a copy with all its glyphs. A damaged
/// table can list billions.
const MAX_SEQUENCES: usize = 1 << 20;

/// The variation sequences in `text`: each character that a variation selector follows, and the selector.
pub fn variation_sequences(text: &str) -> impl Iterator<Item = (char, char)> + '_ {
    text.chars().zip(text.chars().skip(1)).filter(|&(c, selector)| selects_glyph(selector) && !selects_glyph(c))
}

/// The embedding permissions (`fsType`) of `font`'s `OS/2` table, also of one that ends before the
/// last field of version 0, as those of some old Mac fonts do. `None` when it has no such table or
/// the table ends before them.
pub fn fs_type_of(font: &skrifa::FontRef<'_>) -> Option<u16> {
    let table = font.table_data(OS2)?;
    Some(u16::from_be_bytes(table.as_bytes().get(8..10)?.try_into().ok()?))
}

impl FontFace {
    /// What the face's licence allows (a face without an `OS/2` table states no restriction). A font
    /// kept with a document ([`crate::FontDb::keep_file_font`]) has only the glyphs its file shows,
    /// so one that may be embedded whole only may not be embedded.
    pub fn embedding(&self) -> Embedding {
        match Embedding::from_fs_type(self.fs_type()) {
            Embedding::Whole if self.partial => Embedding::Forbidden,
            allowed => allowed,
        }
    }

    /// The face as a font file to embed: the glyphs of `chars` alone when its licence allows
    /// subsetting, else the whole face. Ligatures, kerning and other layout features are left out
    /// of subsets (viewers draw each character's own glyph), so a face that sets some of `chars` by them
    /// ([`Self::needs_layout_for`]) is embedded whole. A named instance of a variable font
    /// ([`FontFace::variations`]) is embedded as a static font of that instance (the variable file
    /// would show its default instance), CFF2 outlines becoming TrueType ones. A face that maps its
    /// characters only in a Mac Roman table, which browsers refuse, gets a Unicode `cmap`, also
    /// when it is embedded whole. One without an `OS/2` or `post` table, or with one too short,
    /// gets that table: browsers refuse a font without them. `None` when the licence forbids
    /// embedding, a kept partial font's licence forbids subsetting ([`Self::embedding`]), or the
    /// font can't be read.
    pub fn embed(&self, chars: &[char]) -> Option<EmbeddedFont> {
        self.embed_with(chars, &[], self.needs_layout_for(chars))
    }

    /// [`Self::embed`] for a file that may not hold the whole face, or whose type is set without the
    /// face's layout features: a face that [`Self::needs_layout_for`] `chars` is subset too, without
    /// those features. A subset also has the glyphs that the face has for `sequences`
    /// ([`variation_sequences`]). The answer is still the whole face ([`EmbeddedFont::subset`] is false)
    /// when the licence forbids subsetting or the outlines can't be subset.
    pub fn embed_subset(&self, chars: &[char], sequences: &[(char, char)]) -> Option<EmbeddedFont> {
        self.embed_with(chars, sequences, false)
    }

    /// [`Self::embed`] for type that needs the face's layout features whatever `chars` are
    /// ([`Self::needs_layout_for_cluster`]): the whole face, or a subset where its licence allows one
    /// and the whole face can't be written, with the glyphs for `sequences` as in [`Self::embed_subset`].
    pub fn embed_with_layout(&self, chars: &[char], sequences: &[(char, char)]) -> Option<EmbeddedFont> {
        self.embed_with(chars, sequences, true)
    }

    /// Whether the whole face can be embedded with its layout features.
    pub fn can_embed_with_layout(&self) -> bool {
        self.embed_with_layout(&[], &[]).is_some_and(|font| !font.subset)
    }

    /// Whether the face has one of the characters in `chars` that fonts set by layout features
    /// ([`is_set_by_layout`]), and such features: without them, tone marks and the vowels above and
    /// below overlap the consonant or one another, and consonants don't form conjuncts. A font kept
    /// with a document has just some of its font's glyphs and doesn't count.
    pub fn needs_layout_for(&self, chars: &[char]) -> bool {
        if !chars.iter().any(|c| is_set_by_layout(*c)) || !self.has_layout_features() {
            return false;
        }
        let Some(map) = self.character_map() else { return false };
        chars.iter().any(|c| is_set_by_layout(*c) && map.map(*c).is_some())
    }

    /// Whether the face draws `cluster`, a grapheme cluster in the numeral system and case it is drawn in
    /// ([`crate::cased_text`]), with a part beside its letter that layout features put in its place, and has
    /// such features. An accent is such a part where the face has no letter composed with it, as on an `x`,
    /// and so are the jamo of an old Korean syllable. A font kept with a document doesn't count, as in
    /// [`Self::needs_layout_for`].
    pub fn needs_layout_for_cluster(&self, cluster: &str) -> bool {
        self.leaves_parts_apart(cluster) && self.has_layout_features()
    }

    /// Whether the face has layout features that an embedded copy can keep.
    fn has_layout_features(&self) -> bool {
        !self.partial && self.skrifa().is_some_and(|font| LAYOUT_FEATURES.iter().any(|t| font.table_data(*t).is_some()))
    }

    /// Whether the static font that [`Self::embed`] makes of the face, a named instance of a variable
    /// font, can place marks elsewhere than the face does: its layout tables change along the axes, and
    /// the static font has them as they are in the default instance ([`static_layout_table`]).
    pub fn marks_vary(&self) -> bool {
        let Some(font) = self.skrifa().filter(|_| !self.variations().is_empty() && !self.location().is_default()) else { return false };
        let varies = |tag: Tag| font.table_data(tag).is_some_and(|t| static_layout_table(tag, t.as_bytes()) != t.as_bytes());
        [GDEF, GPOS, GSUB].into_iter().any(varies)
    }

    /// The face as a font file to embed, whole when its licence asks for that or `layout` is set: a face
    /// then keeps its layout features.
    fn embed_with(&self, chars: &[char], sequences: &[(char, char)], layout: bool) -> Option<EmbeddedFont> {
        let font = self.skrifa()?;
        let cff = [b"CFF ", b"CFF2"].iter().any(|t| font.table_data(Tag::new(t)).is_some());
        let instance = !self.variations().is_empty();
        let whole = || {
            if instance {
                return whole_instance(self, &font, layout);
            }
            Some(EmbeddedFont { data: sfnt(font.table_directory.sfnt_version(), whole_tables(&font))?, cff, subset: false })
        };
        match self.embedding() {
            Embedding::Forbidden => None,
            Embedding::Whole => whole(),
            Embedding::Subset => {
                let kept = if layout { whole() } else { None };
                kept.or_else(|| subset(self, &font, chars, sequences, false).map(|(data, cff)| EmbeddedFont { data, cff, subset: true }))
                    // Outlines the subsetter can't read, so it can't make the static font of a named
                    // instance either: what the licence allows anyway.
                    .or_else(|| if instance { None } else { whole() })
            }
        }
    }

    /// The font file to take a subset of the face from, and the face's index in it: the face's own
    /// file ([`Self::file_data`]), or a copy of the face alone when its tables are listed
    /// out of order or its `post` table is damaged: cut inside its header, or of version 2 without a
    /// name index for every glyph. The subsetter can fail on such a file. The copy has its tables in
    /// order, and a `post` table without glyph names, which keeps the header's whole fields, in place
    /// of a damaged one. `None` when the copy can't be made.
    pub fn subset_source(&self) -> Option<(Cow<'_, [u8]>, u32)> {
        let font = self.skrifa()?;
        let glyphs = font.maxp().map_or(0, |m| m.num_glyphs());
        let whole_post = font.table_data(POST).is_none_or(|post| post_is_whole(post.as_bytes(), glyphs));
        if whole_post && table_order::in_order(&font) {
            return Some((Cow::Borrowed(self.data()), self.index()));
        }
        let mut tables = tables(&font);
        if !whole_post {
            put(&mut tables, POST, Cow::Owned(nameless_post(&font)?));
        }
        Some((Cow::Owned(sfnt(font.table_directory.sfnt_version(), tables)?), 0))
    }
}

/// Whether the `post` table `post` of a font with `glyphs` glyphs has every field of its header and,
/// in version 2, a name index for every glyph.
fn post_is_whole(post: &[u8], glyphs: u16) -> bool {
    if post.len() < POST_LEN {
        return false;
    }
    if !post.starts_with(&POST_V2) {
        return true;
    }
    let Some((count, indices)) = post.get(POST_LEN..).and_then(|names| names.split_first_chunk::<2>()) else { return false };
    let count = u16::from_be_bytes(*count);
    count >= glyphs && indices.len() >= 2 * usize::from(count)
}

/// Whether a font sets `c`, a character of a script written from left to right, by its layout features
/// wherever it stands: a combining mark of the script ([`is_mark_of_script`]), such as a vowel or tone mark
/// or the sign that joins two consonants, or a letter that decomposes canonically into parts that include
/// one. The shaper can use features such as `nukt` to form the letter from those parts. Thai and Lao sara am
/// also count because their compatibility decompositions start with a mark, and so do the controls that join
/// Egyptian hieroglyphs. Letters of Mongolian and Phags-pa count because they join.
/// An Inherited or Common combining mark counts when its script extensions explicitly include
/// Devanagari. An accent is another such mark, and it counts only on a letter that it doesn't compose with
/// ([`FontFace::needs_layout_for_cluster`]).
pub fn is_set_by_layout(c: char) -> bool {
    match c.script() {
        Script::Mongolian | Script::Phags_Pa if c.is_alphabetic() => true,
        Script::Inherited | Script::Common if is_combining_mark(c) => {
            let extensions = c.script_extension();
            !extensions.is_inherited() && !extensions.is_common() && extensions.contains_script(Script::Devanagari)
        }
        _ => {
            let mut set = matches!(c, '\u{0e33}' | '\u{0eb3}' | '\u{13430}'..='\u{1343f}');
            // A character without a decomposition is its own only part.
            decompose_canonical(c, |part| set |= is_mark_of_script(part));
            set
        }
    }
}

/// Whether `c` is a combining mark of one script, written from left to right: not a mark of the
/// right-to-left scripts that have some, nor one that scripts share (Inherited, Common) or whose script
/// isn't known.
fn is_mark_of_script(c: char) -> bool {
    is_combining_mark(c)
        && !matches!(
            c.script(),
            Script::Inherited
                | Script::Common
                | Script::Unknown
                | Script::Adlam
                | Script::Arabic
                | Script::Garay
                | Script::Hanifi_Rohingya
                | Script::Hebrew
                | Script::Kharoshthi
                | Script::Mandaic
                | Script::Manichaean
                | Script::Mende_Kikakui
                | Script::Nko
                | Script::Old_Uyghur
                | Script::Samaritan
                | Script::Sogdian
                | Script::Syriac
                | Script::Thaana
                | Script::Yezidi
        )
}

/// The variation sequences that `font` lists, as [`variation_sequences`] gives those of a text: at most
/// [`MAX_SEQUENCES`].
fn sequences_of(font: &skrifa::FontRef<'_>) -> Vec<(char, char)> {
    // `variant_mappings` of the font's `charmap` ends after as many sequences as the font has glyphs, and
    // several sequences can share a glyph. Of several tables, its `map_variant` reads the last one with the
    // encoding for sequences.
    let table = font.cmap().ok().and_then(|cmap| {
        let records = cmap.encoding_records().iter().rev();
        let mut tables = records.filter(|r| (r.platform_id(), r.encoding_id()) == (PlatformId::Unicode, 5));
        tables.find_map(|r| match r.subtable(cmap.offset_data()) {
            Ok(CmapSubtable::Format14(table)) => Some(table),
            _ => None,
        })
    });
    let listed = table.into_iter().flat_map(|table| table.iter()).take(MAX_SEQUENCES);
    listed.filter_map(|(c, selector, _)| Some((char::from_u32(c)?, char::from_u32(selector)?))).collect()
}

/// The entries of `sequences` for the `cmap` of a copy of `font` that maps the characters of `map`
/// (sorted). `glyph` gives the copy's id of a glyph of the font. Sequences that the font doesn't list are
/// left out, and so are those with a glyph past the font's last, which browsers refuse, and those drawn with
/// the glyph of a character that the copy doesn't map.
fn sequence_entries(font: &skrifa::FontRef<'_>, sequences: &[(char, char)], map: &[(u32, u16)], mut glyph: impl FnMut(u16) -> u16) -> Vec<Mapping> {
    let charmap = font.charmap();
    let count = font.maxp().map_or(0, |m| m.num_glyphs());
    let entry = |&(base, selector): &(char, char)| {
        let listed = charmap.map_variant(base, selector).filter(|_| selects_glyph(selector) && !is_variation_selector(base))?;
        let glyph = match listed {
            MapVariant::UseDefault => {
                mapped(map, base).filter(|g| *g != 0)?;
                None
            }
            MapVariant::Variant(gid) => Some(glyph(u16::try_from(gid.to_u32()).ok().filter(|g| (1..count).contains(g))?)),
        };
        Some(Mapping { base, selector, glyph })
    };
    let mut entries: Vec<Mapping> = sequences.iter().filter_map(entry).collect();
    entries.sort_unstable_by_key(|m| (m.selector, m.base));
    entries.dedup_by_key(|m| (m.selector, m.base));
    entries
}

/// The glyph of `c` in `map` (sorted).
fn mapped(map: &[(u32, u16)], c: char) -> Option<u16> {
    let at = map.binary_search_by_key(&u32::from(c), |m| m.0).ok()?;
    map.get(at).map(|m| m.1)
}

/// A format 14 `cmap` subtable with `sequences` (one for each selector and character) for a font with
/// `glyph_count` glyphs that maps the characters of `map` (sorted). `None` when there are none, or when one
/// has no glyph in the font.
/// <https://learn.microsoft.com/en-us/typography/opentype/spec/cmap#format-14-unicode-variation-sequences>
pub(crate) fn sequence_subtable(map: &[(u32, u16)], sequences: Vec<Mapping>, glyph_count: u16) -> Option<Vec<u8>> {
    let selectors = craft_font_cmap::compile(sequences, glyph_count, |c| mapped(map, c)).ok().filter(|s| !s.is_empty())?;
    let u24 = |c: char| {
        let [_, bytes @ ..] = u32::from(c).to_be_bytes();
        bytes
    };
    // The header and the selector records, which the tables they point to follow.
    let start = 10 + 11 * selectors.len();
    let (mut records, mut tables) = (Vec::with_capacity(start), Vec::new());
    for selector in &selectors {
        let defaults = selector.defaults.iter().flat_map(|r| u24(r.start).into_iter().chain([r.additional_count])).collect::<Vec<u8>>();
        let glyphs = selector.non_defaults.iter().flat_map(|m| u24(m.base).into_iter().chain(m.glyph.to_be_bytes())).collect::<Vec<u8>>();
        records.extend(u24(selector.selector));
        for (count, rows) in [(selector.defaults.len(), defaults), (selector.non_defaults.len(), glyphs)] {
            // An offset of zero says that the selector has no such table.
            let offset = if rows.is_empty() { 0 } else { u32::try_from(start + tables.len()).ok()? };
            records.extend(offset.to_be_bytes());
            if !rows.is_empty() {
                tables.extend(u32::try_from(count).ok()?.to_be_bytes());
                tables.extend(rows);
            }
        }
    }
    let mut out = Vec::with_capacity(start + tables.len());
    out.extend(14u16.to_be_bytes());
    out.extend(u32::try_from(start + tables.len()).ok()?.to_be_bytes());
    out.extend(u32::try_from(selectors.len()).ok()?.to_be_bytes());
    out.extend(records);
    out.extend(tables);
    Some(out)
}

/// `face`, a named instance of the variable font `font`, as a static font with every glyph, keeping
/// their ids; with `layout`, with the font's layout tables ([`static_layout_table`]) as well.
fn whole_instance(face: &FontFace, font: &skrifa::FontRef<'_>, layout: bool) -> Option<EmbeddedFont> {
    let all: Vec<char> = CharacterMap::new(font).mappings().filter_map(|(c, _)| char::from_u32(c)).collect();
    let (data, cff) = subset(face, font, &all, &sequences_of(font), true)?;
    if !layout {
        return Some(EmbeddedFont { data, cff, subset: false });
    }
    let instance = skrifa::FontRef::new(&data).ok()?;
    let mut with_layout = tables(&instance);
    for tag in [GDEF, GPOS, GSUB, MORX, MORT, KERX, ANKR, FEAT] {
        if let Some(table) = font.table_data(tag) {
            put(&mut with_layout, tag, Cow::Owned(static_layout_table(tag, table.as_bytes())));
        }
    }
    let data = sfnt(instance.table_directory.sfnt_version(), with_layout)?;
    Some(EmbeddedFont { data, cff, subset: false })
}

/// `table`, a layout table (`tag`) of a variable font, for a static font of the same glyphs: `GDEF`,
/// `GPOS` and `GSUB` without their offset to the data that changes them along the axes, which browsers
/// refuse in a font without an `fvar` table, and others as they are. Positions are those of the font's
/// default instance.
/// <https://learn.microsoft.com/en-us/typography/opentype/spec/gdef#gdef-header>
/// <https://learn.microsoft.com/en-us/typography/opentype/spec/gpos#gpos-header>
pub(crate) fn static_layout_table(tag: Tag, table: &[u8]) -> Vec<u8> {
    // The minor version that adds the offset, and where it is: `itemVarStoreOffset` in `GDEF`,
    // `featureVariationsOffset` in `GPOS` and `GSUB`.
    let mut out = table.to_vec();
    let (since, offset) = match tag {
        GDEF => (3, 14..18),
        GPOS | GSUB => (1, 10..14),
        _ => return out,
    };
    let minor = out.get(2..4).map_or(0, |v| v.iter().fold(0, |n, b| n << 8 | u16::from(*b)));
    if minor >= since
        && let Some(offset) = out.get_mut(offset)
    {
        offset.fill(0);
    }
    out
}

/// Every table of `font`, by tag.
fn tables<'a>(font: &skrifa::FontRef<'a>) -> Vec<([u8; 4], Cow<'a, [u8]>)> {
    let records = font.table_directory.table_records().iter();
    records.filter_map(|r| font.table_data(r.tag()).map(|d| (r.tag().to_be_bytes(), Cow::Borrowed(d.as_bytes())))).collect()
}

/// Puts `data` in `tables` as the table `tag`, in place of one already there.
fn put<'a>(tables: &mut Vec<([u8; 4], Cow<'a, [u8]>)>, tag: Tag, data: Cow<'a, [u8]>) {
    let tag = tag.to_be_bytes();
    tables.retain(|(t, _)| *t != tag);
    tables.push((tag, data));
}

/// The `OS/2` table for a copy of `font`: its own when that has every field of version 0, else a
/// version 0 table with the fields its own has and the others from [`default_os2`]. `None` when it
/// needs those and `font` has no readable `head` or `hhea` table.
pub(crate) fn os2_table<'a>(font: &skrifa::FontRef<'a>) -> Option<Cow<'a, [u8]>> {
    instance_os2_table(font, None)
}

/// [`os2_table`] for a copy of named instance `instance` of `font`. A table too short for version 0 gets
/// the average width, weight and style of the instance, as its own are the default instance's.
pub(crate) fn instance_os2_table<'a>(font: &skrifa::FontRef<'a>, instance: Option<&FontFace>) -> Option<Cow<'a, [u8]>> {
    let own = font.table_data(OS2).map_or(&[][..], |t| t.as_bytes());
    if own.len() >= OS2_LEN {
        return Some(Cow::Borrowed(own));
    }
    let mut out = dump_table(&default_os2(font, instance)?).ok()?;
    // All but the version, in whole 16-bit words, and for an instance without `xAvgCharWidth` and
    // `usWeightClass` (bytes 2 to 5) and `fsSelection` (bytes 62 and 63).
    let fields = if instance.is_some() { [6..62, 64..OS2_LEN] } else { [2..62, 62..OS2_LEN] };
    for field in fields {
        let kept = field.start..field.end.min(own.len() & !1);
        if let (Some(to), Some(from)) = (out.get_mut(kept.clone()), own.get(kept)) {
            to.copy_from_slice(from);
        }
    }
    Some(Cow::Owned(out))
}

/// A version 0 `OS/2` table that allows installable embedding, with `font`'s ascent, descent and
/// line gap (`hhea`), bold and italic style (`head`), average advance width and first and last
/// character. The weight, style and advances of a named instance are those of `instance`, as `font`'s
/// tables have the default instance's. `None` when `font` has no readable `head` or `hhea` table.
fn default_os2(font: &skrifa::FontRef<'_>, instance: Option<&FontFace>) -> Option<Os2> {
    let (head, hhea) = (font.head().ok()?, font.hhea().ok()?);
    let (ascent, descent) = (hhea.ascender().to_i16(), hhea.descender().to_i16());
    let (weight, italic) = match instance {
        Some(face) => (face.weight.round().clamp(1.0, 1000.0) as u16, face.italic),
        None => (if head.mac_style().contains(MacStyle::BOLD) { 700 } else { 400 }, head.mac_style().contains(MacStyle::ITALIC)),
    };
    let bold = weight >= 700;
    let part = |n: u16| i16::try_from(head.units_per_em() / n).unwrap_or(i16::MAX);
    let metrics = font.glyph_metrics(Size::unscaled(), instance.map_or_else(LocationRef::default, FontFace::location));
    let glyphs = 0..font.maxp().map_or(0, |m| m.num_glyphs());
    let advances = glyphs.filter_map(|g| metrics.advance_width(GlyphId::from(g))).map(|a| a.round() as u64).filter(|a| *a > 0);
    let (sum, count) = advances.fold((0, 0), |(sum, count), a| (sum + a, count + 1));
    let chars = CharacterMap::new(font).mappings().map(|(c, _)| u16::try_from(c).unwrap_or(u16::MAX));
    let (first, last) = chars.fold((u16::MAX, 0), |(first, last), c| (c.min(first), c.max(last)));
    Some(Os2 {
        x_avg_char_width: i16::try_from(sum.checked_div(count).unwrap_or(0)).unwrap_or(i16::MAX),
        us_weight_class: weight,
        y_strikeout_size: part(20),
        y_strikeout_position: part(4),
        fs_selection: SelectionFlags::from_bits_truncate(if bold || italic { u16::from(italic) | (u16::from(bold) << 5) } else { 0x40 }),
        // A font that maps nothing has the first character after the last: 0 for both.
        us_first_char_index: first.min(last),
        us_last_char_index: last,
        s_typo_ascender: ascent,
        s_typo_descender: descent,
        s_typo_line_gap: hhea.line_gap().to_i16(),
        us_win_ascent: u16::try_from(ascent.max(head.y_max())).unwrap_or(0),
        us_win_descent: u16::try_from(-i32::from(descent.min(head.y_min()))).unwrap_or(0),
        ..Os2::default()
    })
}

/// Puts a `post` table without glyph names in `tables`, a copy of `font`, unless they have one with
/// every field of its header.
fn add_post(tables: &mut Vec<([u8; 4], Cow<'_, [u8]>)>, font: &skrifa::FontRef<'_>) {
    if tables.iter().any(|(tag, data)| *tag == POST.to_be_bytes() && data.len() >= POST_LEN) {
        return;
    }
    if let Some(data) = nameless_post(font) {
        put(tables, POST, Cow::Owned(data));
    }
}

/// A `post` table without glyph names for `font`, with the header fields its own table has in full.
fn nameless_post(font: &skrifa::FontRef<'_>) -> Option<Vec<u8>> {
    // Thousandths of an em.
    let em = font.head().map_or(1000, |h| i32::from(h.units_per_em()));
    let units = |n: i32| FWord::new(i16::try_from(em * n / 1000).unwrap_or(0));
    let post = Post { version: Version16Dot16::VERSION_3_0, underline_position: units(-75), underline_thickness: units(50), ..Post::default() };
    let mut out = dump_table(&post).ok()?;
    let own = font.table_data(POST).map_or(&[][..], |t| t.as_bytes());
    // Where each field after the version ends: a field that is cut in the middle is not kept.
    let ends = [8, 10, 12, 16, 20, 24, 28, POST_LEN];
    if let Some(end) = ends.into_iter().rfind(|end| *end <= own.len()) {
        let kept = POST_V2.len()..end;
        out.get_mut(kept.clone())?.copy_from_slice(own.get(kept)?);
    }
    Some(out)
}

/// The tables of `font` for a copy with all its glyphs: its own, with a Unicode `cmap` in place of
/// one that maps characters only in a Mac Roman table, and with the `OS/2` ([`os2_table`]) and
/// `post` ([`add_post`]) tables that browsers require. A character mapped to a glyph past the font's
/// last is left out of that `cmap`.
fn whole_tables<'a>(font: &skrifa::FontRef<'a>) -> Vec<([u8; 4], Cow<'a, [u8]>)> {
    let mut out = tables(font);
    if let Some(os2) = os2_table(font) {
        put(&mut out, OS2, os2);
    }
    add_post(&mut out, font);
    if !font.charmap().has_map() {
        let count = font.maxp().map_or(0, |m| m.num_glyphs());
        let pairs = CharacterMap::new(font).mappings().filter_map(|(c, g)| Some((c, u16::try_from(g.to_u32()).ok().filter(|g| *g < count)?)));
        let map: Vec<(u32, u16)> = pairs.collect();
        let sequences = sequence_entries(font, &sequences_of(font), &map, |g| g);
        let variations = sequence_subtable(&map, sequences, count);
        if let (Some(unicode), Some(slot)) = (cmap(&map, variations), out.iter_mut().find(|(tag, _)| *tag == CMAP.to_be_bytes())) {
            slot.1 = Cow::Owned(unicode);
        }
    }
    out
}

/// `face` reduced to the glyphs of `chars` and of the variation sequences `sequences` (every glyph, keeping
/// their ids, when `all`), with a `cmap` mapping them and the `OS/2` ([`instance_os2_table`]) and `post`
/// ([`add_post`]) tables that browsers require; a named instance instanced. Returns the font and whether its
/// outlines are CFF ones.
fn subset(face: &FontFace, font: &skrifa::FontRef<'_>, chars: &[char], sequences: &[(char, char)], all: bool) -> Option<(Vec<u8>, bool)> {
    let charmap = CharacterMap::new(font);
    let mut remapper = subsetter::GlyphRemapper::new();
    if all {
        for gid in 0..font.maxp().ok()?.num_glyphs() {
            remapper.remap(gid);
        }
    }
    let mut map: Vec<(u32, u16)> = chars
        .iter()
        .filter_map(|c| {
            let gid = u16::try_from(charmap.map(*c)?.to_u32()).ok().filter(|g| *g != 0)?;
            Some((*c as u32, remapper.remap(gid)))
        })
        .collect();
    map.sort_unstable();
    map.dedup_by_key(|m| m.0);
    let sequences = sequence_entries(font, sequences, &map, |g| remapper.remap(g));
    let variations = sequence_subtable(&map, sequences, remapper.num_gids());
    let (source, index) = face.subset_source()?;
    let data = if face.variations().is_empty() {
        subsetter::subset(&source, index, &remapper).ok()?
    } else {
        let coords: Vec<(subsetter::Tag, f32)> = face.variations().iter().map(|(t, v)| (subsetter::Tag::new(t), *v)).collect();
        subsetter::subset_with_variations(&source, index, &coords, &remapper).ok()?
    };
    let sub = skrifa::FontRef::new(&data).ok()?;
    let cff = [b"CFF ", b"CFF2"].iter().any(|t| sub.table_data(Tag::new(t)).is_some());
    let (cmap_tag, os2_tag) = (CMAP.to_be_bytes(), OS2.to_be_bytes());
    let mut t: Vec<_> = tables(&sub).into_iter().filter(|(tag, _)| *tag != cmap_tag && *tag != os2_tag).collect();
    t.push((cmap_tag, Cow::Owned(cmap(&map, variations)?)));
    if let Some(os2) = instance_os2_table(font, Some(face).filter(|f| !f.variations().is_empty())) {
        t.push((os2_tag, Cow::Owned(os2_for(&os2, &map))));
    }
    add_post(&mut t, font);
    Some((sfnt(sub.table_directory.sfnt_version(), t)?, cff))
}
