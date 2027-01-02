//! The small face that draws the language names on the web: the characters of 简体中文 and 한국어
//! that the compiled-in Japanese face lacks, cut from the Chinese face. With it, listing the
//! languages fetches neither the Chinese nor the Korean face. Shared by `build.rs`, which writes
//! the cut into `OUT_DIR`, and the crate's tests.

use std::borrow::Cow;

use subsetter::GlyphRemapper;
use ttf_parser::{Face, RawFace, Tag};

use crate::sfnt;

/// The craft-fonts face the characters come from (family, style).
pub const SOURCE: (&str, &str) = ("Noto Sans CJK SC", "Regular");

/// The characters of the language names (`@id language.name` in `crates/ui-egui/src/i18n`) that
/// BIZ UDPGothic lacks and a face over 1 MB would otherwise be fetched for.
pub const CHARS: &str = "简한국어";

/// Face `index` of `font` with only the glyphs of `chars`: a font file with their outlines,
/// metrics and `cmap`, the names and license of the source, and no layout features. An error when
/// the font can't be read or lacks one of the characters.
pub fn cut(font: &[u8], index: u32, chars: &str) -> Result<Vec<u8>, String> {
    let face = Face::parse(font, index).map_err(|e| e.to_string())?;
    let mut glyphs = GlyphRemapper::new();
    let mut map: Vec<(u32, u16)> = Vec::new();
    for c in chars.chars() {
        let glyph = face.glyph_index(c).ok_or_else(|| format!("the font has no {c}"))?;
        map.push((u32::from(c), glyphs.remap(glyph.0)));
    }
    map.sort_unstable();
    map.dedup();
    let data = subsetter::subset(font, index, &glyphs).map_err(|e| e.to_string())?;
    let cut = RawFace::parse(&data, 0).map_err(|e| e.to_string())?;
    let (cmap_tag, os2_tag) = (*b"cmap", *b"OS/2");
    let mut tables: Vec<([u8; 4], Cow<'_, [u8]>)> = cut
        .table_records
        .into_iter()
        .filter(|record| ![cmap_tag, os2_tag].contains(&record.tag.to_bytes()))
        .filter_map(|record| Some((record.tag.to_bytes(), Cow::Borrowed(cut.table(record.tag)?))))
        .collect();
    tables.push((cmap_tag, Cow::Owned(sfnt::cmap(&map, None).ok_or("no characters to keep")?)));
    if let Some(os2) = face.raw_face().table(Tag::from_bytes(&os2_tag)) {
        tables.push((os2_tag, Cow::Owned(sfnt::os2_for(os2, &map))));
    }
    let version = data.first_chunk::<4>().map(|v| u32::from_be_bytes(*v)).ok_or("an empty font")?;
    sfnt::sfnt(version, tables).ok_or_else(|| "the font file could not be written".to_owned())
}
