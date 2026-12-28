//! Fonts carried by exported documents (SVG `@font-face`): what a font's licence allows (its
//! OS/2 `fsType` flags) and font files holding only the characters a document uses.

use std::borrow::Cow;

use craft_font_cmap::CharacterMap;
use skrifa::MetadataProvider;
use skrifa::raw::TableProvider;
use skrifa::raw::types::Tag;

use crate::FontFace;
pub(crate) use crate::sfnt::cmap;
use crate::sfnt::{os2_for, sfnt};

/// What a font's licence lets a document do with it (OS/2 `fsType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Embedding {
    /// The font may be embedded, as a subset.
    Subset,
    /// The font may be embedded whole only (no subsetting).
    Whole,
    /// Restricted licence, or bitmap embedding only: the outlines may not be embedded.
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

/// A font file a document carries.
#[derive(Clone, Debug)]
pub struct EmbeddedFont {
    /// An OpenType file of the one face (`cmap`, `OS/2` and the other tables a viewer needs).
    pub data: Vec<u8>,
    /// CFF outlines (`font/otf`) rather than TrueType ones (`font/ttf`).
    pub cff: bool,
    /// Only the glyphs of the characters asked for; false: the whole face, as its licence asks
    /// (or when it can't be subset).
    pub subset: bool,
}

const CMAP: Tag = Tag::new(b"cmap");
const OS2: Tag = Tag::new(b"OS/2");

impl FontFace {
    /// What the face's licence allows (a face without an `OS/2` table states no restriction).
    pub fn embedding(&self) -> Embedding {
        self.skrifa().and_then(|f| f.os2().ok()).map_or(Embedding::Subset, |os2| Embedding::from_fs_type(os2.fs_type()))
    }

    /// The face as a font file to embed: the glyphs of `chars` alone when its licence allows
    /// subsetting, else the whole face. Ligatures, kerning and other layout features are left out
    /// of subsets (viewers draw each character's own glyph). A named instance of a variable font
    /// ([`FontFace::variations`]) is embedded as a static font of that instance (the variable file
    /// would show its default instance), CFF2 outlines becoming TrueType ones. A face that maps its
    /// characters only in a Mac Roman table, which browsers refuse, gets a Unicode `cmap`, also
    /// when it is embedded whole. `None` when the licence forbids embedding or the font can't be
    /// read.
    pub fn embed(&self, chars: &[char]) -> Option<EmbeddedFont> {
        let font = self.skrifa()?;
        let cff = [b"CFF ", b"CFF2"].iter().any(|t| font.table_data(Tag::new(t)).is_some());
        let whole = || Some(EmbeddedFont { data: sfnt(font.table_directory.sfnt_version(), whole_tables(&font))?, cff, subset: false });
        let instance = !self.variations().is_empty();
        match self.embedding() {
            Embedding::Forbidden => None,
            // Every glyph of the instance, keeping their ids.
            Embedding::Whole if instance => {
                let all: Vec<char> = CharacterMap::new(&font).mappings().filter_map(|(c, _)| char::from_u32(c)).collect();
                subset(self, &font, &all, true).map(|(data, cff)| EmbeddedFont { data, cff, subset: false })
            }
            Embedding::Whole => whole(),
            Embedding::Subset => match subset(self, &font, chars, false) {
                Some((data, cff)) => Some(EmbeddedFont { data, cff, subset: true }),
                // Outlines the subsetter can't read: what the licence allows anyway (a named
                // instance can't be embedded whole, which would show the default instance).
                None if !instance => whole(),
                None => None,
            },
        }
    }
}

/// Every table of `font`, by tag.
fn tables<'a>(font: &skrifa::FontRef<'a>) -> Vec<([u8; 4], Cow<'a, [u8]>)> {
    let records = font.table_directory.table_records().iter();
    records.filter_map(|r| font.table_data(r.tag()).map(|d| (r.tag().to_be_bytes(), Cow::Borrowed(d.as_bytes())))).collect()
}

/// The tables of `font` for a copy with all its glyphs: its own, with a Unicode `cmap` in place of
/// one that maps characters only in a Mac Roman table. A character mapped to a glyph past the font's
/// last is left out.
fn whole_tables<'a>(font: &skrifa::FontRef<'a>) -> Vec<([u8; 4], Cow<'a, [u8]>)> {
    let mut out = tables(font);
    if !font.charmap().has_map() {
        let count = font.maxp().map_or(0, |m| m.num_glyphs());
        let pairs = CharacterMap::new(font).mappings().filter_map(|(c, g)| Some((c, u16::try_from(g.to_u32()).ok().filter(|g| *g < count)?)));
        if let (Some(unicode), Some(slot)) = (cmap(&pairs.collect::<Vec<_>>()), out.iter_mut().find(|(tag, _)| *tag == CMAP.to_be_bytes())) {
            slot.1 = Cow::Owned(unicode);
        }
    }
    out
}

/// `face` reduced to the glyphs of `chars` (every glyph, keeping their ids, when `all`), with a
/// `cmap` mapping them and the face's `OS/2`; a named instance instanced. Returns the font and
/// whether its outlines are CFF ones.
fn subset(face: &FontFace, font: &skrifa::FontRef<'_>, chars: &[char], all: bool) -> Option<(Vec<u8>, bool)> {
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
    let data = if face.variations().is_empty() {
        subsetter::subset(face.data(), face.index(), &remapper).ok()?
    } else {
        let coords: Vec<(subsetter::Tag, f32)> = face.variations().iter().map(|(t, v)| (subsetter::Tag::new(t), *v)).collect();
        subsetter::subset_with_variations(face.data(), face.index(), &coords, &remapper).ok()?
    };
    let sub = skrifa::FontRef::new(&data).ok()?;
    let cff = [b"CFF ", b"CFF2"].iter().any(|t| sub.table_data(Tag::new(t)).is_some());
    let (cmap_tag, os2_tag) = (CMAP.to_be_bytes(), OS2.to_be_bytes());
    let mut t: Vec<_> = tables(&sub).into_iter().filter(|(tag, _)| *tag != cmap_tag && *tag != os2_tag).collect();
    t.push((cmap_tag, Cow::Owned(cmap(&map)?)));
    if let Some(os2) = font.table_data(OS2) {
        t.push((os2_tag, Cow::Owned(os2_for(os2.as_bytes(), &map))));
    }
    Some((sfnt(sub.table_directory.sfnt_version(), t)?, cff))
}
