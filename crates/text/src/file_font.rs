//! Fonts files carried for type whose fonts aren't available here ([`vectorcraft_doc::FileFonts`]):
//! a TrueType font built from the glyphs a file drew, each with the outline and advance the file
//! gave it, for the character it shows. Built from outlines, it is the same whatever the file's
//! font program was (Type 1, CFF or TrueType, simple or CID-keyed): CFF's cubic curves become
//! quadratic ones within a quarter of a thousandth of an em. A glyph the file drew for several
//! characters (a ligature) goes in with a ligature substitution, so the type draws it where the
//! file did and stays editable text.

use kurbo::{BezPath, PathEl, Shape};
use write_fonts::FontBuilder;
use write_fonts::tables::cmap::{Cmap, CmapSubtable, EncodingRecord, PlatformId, SequentialMapGroup};
use write_fonts::tables::glyf::{Bbox, GlyfLocaBuilder, Glyph, SimpleGlyph};
use write_fonts::tables::head::{Flags, Head, MacStyle};
use write_fonts::tables::hhea::Hhea;
use write_fonts::tables::hmtx::{Hmtx, LongMetric};
use write_fonts::tables::maxp::Maxp;
use write_fonts::tables::os2::{Os2, SelectionFlags};
use write_fonts::tables::post::Post;
use write_fonts::types::{FWord, Fixed, GlyphId, Tag, UfWord, Version16Dot16};

/// Units per em of the fonts built: two per thousandth of an em, the unit of PDF glyph space, so
/// the widths a file gives in whole and half thousandths stay exact.
pub const FILE_FONT_UPEM: u16 = 2000;
/// Font units per thousandth of an em.
const SCALE: f64 = FILE_FONT_UPEM as f64 / 1000.0;
/// How far a quadratic curve may stray from the cubic it stands for (font units).
const ACCURACY: f64 = 0.5;
/// The most glyphs a font is built with: TrueType counts them in 16 bits, `.notdef` included.
pub const MAX_FILE_GLYPHS: usize = 65_534;
/// The exclusive coordinate limit for the curve's bounds, in font units.
const MAX_COORD: f64 = 30_000.0;

/// A glyph a file drew: the character it shows, its outline (thousandths of an em, y up, as PDF
/// glyph space measures) and its advance (thousandths of an em).
#[derive(Clone, Debug)]
pub struct FileGlyph {
    pub ch: char,
    pub outline: BezPath,
    pub advance: f64,
}

/// A glyph a file drew for several characters (a ligature such as `fi`): the characters it stands
/// for in logical order, its outline (thousandths of an em, y up) and its advance (thousandths of
/// an em). A font built with it draws it wherever those characters follow one another.
#[derive(Clone, Debug)]
pub struct FileLigature {
    pub text: String,
    pub outline: BezPath,
    pub advance: f64,
}

/// The most characters a [`FileLigature`] stands for: a longer one is left out (its characters take
/// their own glyphs).
pub const MAX_LIGATURE_CHARS: usize = 16;
/// The most bytes of ligatures, as estimated, in one subtable of the font's `GSUB`: well inside
/// the 16-bit offsets of its sets and their ligatures.
const LIGATURE_SUBTABLE_BYTES: usize = 30_000;

/// What a font built from a file's glyphs is called and how it is set.
#[derive(Clone, Debug, Default)]
pub struct FileFontInfo {
    pub family: String,
    pub style: String,
    /// The PostScript name of the file's font (without a subset's tag). The font built is named
    /// from `family` and `style` when this has characters outside ASCII, or none that a PostScript
    /// name can hold.
    pub postscript: String,
    /// Ascent and descent (thousandths of an em, the descent below the baseline negative).
    pub ascent: f64,
    pub descent: f64,
    /// The file's font's licence flags (OS/2 `fsType`) when it says; else 4, print and preview,
    /// which lets an export embed it as the file did.
    pub fs_type: Option<u16>,
}

/// A TrueType font of `glyphs` (the first glyph of each character; at most [`MAX_FILE_GLYPHS`])
/// named and set as `info` says. A glyph whose outline can't be written is left out: its character
/// takes the substitute. `None` when no glyph can be written.
pub fn build_file_font(info: &FileFontInfo, glyphs: &[FileGlyph]) -> Option<Vec<u8>> {
    build_merged_file_font(info, &[], glyphs, &[])
}

/// The `name` table's first font-specific name id: each other PostScript name of a font built from
/// several of a file's fonts is stored from it on ([`crate::FontFace::merged_postscript_names`]).
pub(crate) const MERGED_NAME_ID: u16 = 256;
/// The first and exclusive last glyph IDs of the empty ligature components.
pub(crate) const LIGATURE_COMPONENTS_TAG: &[u8; 4] = b"VCLG";
/// The most other PostScript names stored with a font built from several of a file's fonts.
pub const MAX_MERGED_NAMES: usize = 16;

/// [`build_file_font`] of `glyphs` from several of a file's fonts: the one `info` names and those of
/// PostScript names `others` (at most [`MAX_MERGED_NAMES`] are stored), with the file's `ligatures`
/// ([`ligature_glyphs`]).
pub fn build_merged_file_font(info: &FileFontInfo, others: &[String], glyphs: &[FileGlyph], ligatures: &[FileLigature]) -> Option<Vec<u8>> {
    let mut seen = std::collections::HashSet::new();
    let mut made: Vec<(char, Glyph, u16)> = vec![];
    for g in glyphs {
        if made.len() >= MAX_FILE_GLYPHS {
            break;
        }
        if seen.contains(&g.ch) {
            continue;
        }
        let Some(glyph) = glyph(&g.outline) else { continue };
        seen.insert(g.ch);
        made.push((g.ch, glyph, font_advance(g.advance)));
    }
    let standalone = made.len();
    let drawn: std::collections::HashSet<char> = glyphs.iter().map(|g| g.ch).collect();
    let ligatures = ligature_glyphs(&mut made, &drawn, ligatures);
    if made.is_empty() {
        return None;
    }
    let notdef = (Glyph::Empty, FILE_FONT_UPEM / 2);
    let all = std::iter::once((&notdef.0, notdef.1)).chain(made.iter().map(|(_, g, a)| (g, *a))).chain(ligatures.iter().map(|(_, g, a)| (g, *a)));
    let mut glyf = GlyfLocaBuilder::new();
    let mut metrics = vec![];
    let mut bounds: Option<Bbox> = None;
    let (mut max_points, mut max_contours) = (0usize, 0usize);
    let (mut min_lsb, mut min_rsb, mut max_extent, mut max_advance) = (i16::MAX, i16::MAX, i16::MIN, 0u16);
    for (g, advance) in all {
        glyf.add_glyph(g).ok()?;
        let b = match g {
            Glyph::Simple(s) => {
                max_points = max_points.max(s.contours.iter().map(|c| c.len()).sum());
                max_contours = max_contours.max(s.contours.len());
                Some(s.bbox)
            }
            _ => None,
        };
        let lsb = b.map_or(0, |b| b.x_min);
        if let Some(b) = b {
            bounds = Some(bounds.map_or(b, |u| u.union(b)));
            min_lsb = min_lsb.min(b.x_min);
            min_rsb = min_rsb.min((i32::from(advance) - i32::from(b.x_max)).clamp(i16::MIN.into(), i16::MAX.into()) as i16);
            max_extent = max_extent.max(b.x_max);
        }
        max_advance = max_advance.max(advance);
        metrics.push(LongMetric::new(advance, lsb));
    }
    let (glyf, loca, loca_format) = glyf.build();
    let count = u16::try_from(metrics.len()).ok()?;
    let bounds = bounds.unwrap_or_default();
    let units = |v: f64| {
        let v = (v * SCALE).round();
        if v.is_finite() { v.clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16 } else { 0 }
    };
    // A font without them stands on an em from 0.88 up to 0.12 down, as PDF's vertical metrics do.
    let ascent = if info.ascent > 0.0 { units(info.ascent) } else { units(880.0) };
    let descent = if info.descent < 0.0 { units(info.descent) } else { units(-120.0) };
    let bold = info.style.to_ascii_lowercase().contains("bold");
    let italic = ["italic", "oblique"].iter().any(|s| info.style.to_ascii_lowercase().contains(s));
    let head = Head {
        font_revision: Fixed::from_f64(1.0),
        flags: Flags::from_bits_truncate(0b1011),
        units_per_em: FILE_FONT_UPEM,
        x_min: bounds.x_min,
        y_min: bounds.y_min,
        x_max: bounds.x_max,
        y_max: bounds.y_max,
        mac_style: MacStyle::from_bits_truncate(u16::from(bold) | (u16::from(italic) << 1)),
        lowest_rec_ppem: 6,
        index_to_loc_format: loca_format as i16,
        ..Head::default()
    };
    let hhea = Hhea {
        ascender: FWord::new(ascent),
        descender: FWord::new(descent),
        line_gap: FWord::new(0),
        advance_width_max: UfWord::new(max_advance),
        min_left_side_bearing: FWord::new(if min_lsb == i16::MAX { 0 } else { min_lsb }),
        min_right_side_bearing: FWord::new(if min_rsb == i16::MAX { 0 } else { min_rsb }),
        x_max_extent: FWord::new(if max_extent == i16::MIN { 0 } else { max_extent }),
        caret_slope_rise: 1,
        caret_slope_run: 0,
        caret_offset: 0,
        number_of_h_metrics: count,
    };
    let maxp = Maxp {
        num_glyphs: count,
        max_points: Some(u16::try_from(max_points).unwrap_or(u16::MAX)),
        max_contours: Some(u16::try_from(max_contours).unwrap_or(u16::MAX)),
        max_composite_points: Some(0),
        max_composite_contours: Some(0),
        max_zones: Some(1),
        max_twilight_points: Some(0),
        max_storage: Some(0),
        max_function_defs: Some(0),
        max_instruction_defs: Some(0),
        max_stack_elements: Some(0),
        max_size_of_instructions: Some(0),
        max_component_elements: Some(0),
        max_component_depth: Some(0),
    };
    let chars: Vec<u32> = made.iter().map(|(c, ..)| u32::from(*c)).collect();
    let first = chars.iter().copied().min().unwrap_or(0).min(0xffff) as u16;
    let last = chars.iter().copied().max().unwrap_or(0).min(0xffff) as u16;
    let advances: Vec<u32> = metrics.iter().skip(1).map(|m| u32::from(m.advance)).filter(|a| *a > 0).collect();
    let avg = advances.iter().sum::<u32>().checked_div(advances.len() as u32).unwrap_or(0);
    let selection = if bold || italic {
        u16::from(italic) | (u16::from(bold) << 5)
    } else {
        // Regular, and the typographic ascent and descent are the line's.
        0x40 | 0x80
    };
    let os2 = Os2 {
        x_avg_char_width: i16::try_from(avg).unwrap_or(i16::MAX),
        us_weight_class: if bold { 700 } else { 400 },
        us_width_class: 5,
        fs_type: info.fs_type.unwrap_or(4),
        y_strikeout_size: units(50.0),
        y_strikeout_position: units(250.0),
        ach_vend_id: Tag::new(b"NONE"),
        fs_selection: SelectionFlags::from_bits_truncate(selection),
        us_first_char_index: first,
        us_last_char_index: last,
        s_typo_ascender: ascent,
        s_typo_descender: descent,
        s_typo_line_gap: 0,
        us_win_ascent: u16::try_from(ascent.max(bounds.y_max)).unwrap_or(0),
        us_win_descent: u16::try_from(-i32::from(descent.min(bounds.y_min))).unwrap_or(0),
        ul_code_page_range_1: Some(0),
        ul_code_page_range_2: Some(0),
        sx_height: Some(0),
        s_cap_height: Some(0),
        us_default_char: Some(0),
        us_break_char: Some(32),
        us_max_context: Some(ligatures.iter().map(|(chars, ..)| ligature_context(chars)).fold(1, u16::max)),
        ..Os2::default()
    };
    let post = Post {
        version: Version16Dot16::VERSION_3_0,
        underline_position: FWord::new(units(-75.0)),
        underline_thickness: FWord::new(units(50.0)),
        ..Post::default()
    };
    let cmap = character_table(made.iter().zip(1..).map(|((c, ..), gid)| (*c, gid)).collect())?;
    let hmtx = Hmtx::new(metrics, vec![]);
    let full = if info.style.is_empty() { info.family.clone() } else { format!("{} {}", info.family, info.style) };
    let postscript = postscript_name(info);
    let others: Vec<String> = others.iter().take(MAX_MERGED_NAMES).map(|n| written_name(n).unwrap_or_else(|| name_part("Font", n))).collect();
    let mut records = vec![(1, info.family.as_str()), (2, &info.style), (4, &full), (5, "Version 1.0"), (6, &postscript)];
    records.extend((MERGED_NAME_ID..).zip(others.iter().map(String::as_str)));
    let name = name_table(&records)?;
    let mut b = FontBuilder::new();
    b.add_table(&head).ok()?;
    b.add_table(&hhea).ok()?;
    b.add_table(&maxp).ok()?;
    b.add_table(&os2).ok()?;
    b.add_table(&hmtx).ok()?;
    b.add_table(&cmap).ok()?;
    b.add_table(&post).ok()?;
    b.add_table(&glyf).ok()?;
    b.add_table(&loca).ok()?;
    if let Some(gsub) = ligature_table(&made, &ligatures)
        && b.add_table(&gsub).is_err()
    {
        // Ligatures that can't be written leave the rest of the font as it would be without them.
        return build_merged_file_font(info, &others, glyphs, &[]);
    }
    if standalone != made.len() {
        let first = u16::try_from(standalone + 1).ok()?.to_be_bytes();
        let end = u16::try_from(made.len() + 1).ok()?.to_be_bytes();
        b.add_raw(Tag::new(LIGATURE_COMPONENTS_TAG), vec![first[0], first[1], end[0], end[1]]);
    }
    b.add_raw(Tag::new(b"name"), name);
    Some(b.build())
}

/// The most groups of characters in a row, with glyph IDs in a row, that a format 4 subtable is sure to
/// hold: its 16-bit length counts 16 bytes, and at most 8 for each group and for the closing segment.
const MAX_SHORT_GROUPS: usize = (u16::MAX as usize - 16) / 8 - 1;

/// The character map of `mappings`, each character once with its glyph ID. Uses only format 12 if
/// the groups starting at or below U+FFFF exceed [`MAX_SHORT_GROUPS`] or one has a glyph ID more than
/// `i16::MAX` above its character code.
fn character_table(mut mappings: Vec<(char, u32)>) -> Option<Cmap> {
    mappings.sort_unstable();
    let mut groups: Vec<SequentialMapGroup> = vec![];
    for &(c, gid) in &mappings {
        let code = u32::from(c);
        match groups.last_mut() {
            Some(group) if group.end_char_code + 1 == code && group.start_glyph_id + (code - group.start_char_code) == gid => {
                group.end_char_code = code
            }
            _ => groups.push(SequentialMapGroup::new(code, code, gid)),
        }
    }
    let mut short_groups = groups.iter().take_while(|group| group.start_char_code <= 0xFFFF);
    if short_groups.clone().count() <= MAX_SHORT_GROUPS && short_groups.all(|group| group.start_glyph_id <= group.start_char_code + i16::MAX as u32) {
        return Cmap::from_mappings(mappings.into_iter().map(|(c, gid)| (c, GlyphId::new(gid)))).ok();
    }
    let table = CmapSubtable::format_12(0, groups);
    // The full repertoire of Unicode on each platform.
    Some(Cmap::new(vec![EncodingRecord::new(PlatformId::Unicode, 4, table.clone()), EncodingRecord::new(PlatformId::Windows, 10, table)]))
}

/// `advance` (thousandths of an em) in font units: 0 when it isn't a number.
fn font_advance(advance: f64) -> u16 {
    let advance = (advance * SCALE).round();
    if advance.is_finite() { advance.clamp(0.0, f64::from(u16::MAX)) as u16 } else { 0 }
}

/// The glyphs of `ligatures` (the first of each text) that a font of the characters `made` can
/// draw: each with its characters, its glyph and its advance (font units). A ligature is left out
/// when it stands for fewer than two or more than [`MAX_LIGATURE_CHARS`] characters, holds a
/// control character, its outline can't be written, or a character of it that the file drew
/// (`drawn`) has no glyph in the font (an outline that can't be written). A character the file
/// drew only inside ligatures gets an empty glyph in `made`, so that the font maps it and the
/// ligature can form; while ligatures are on, it does not draw alone in the file's text. The
/// font's glyph count, ligatures included, stays within [`MAX_FILE_GLYPHS`].
fn ligature_glyphs(
    made: &mut Vec<(char, Glyph, u16)>,
    drawn: &std::collections::HashSet<char>,
    ligatures: &[FileLigature],
) -> Vec<(Vec<char>, Glyph, u16)> {
    let mut out: Vec<(Vec<char>, Glyph, u16)> = vec![];
    let mut mapped: std::collections::HashSet<char> = made.iter().map(|(c, ..)| *c).collect();
    let mut texts = std::collections::HashSet::new();
    for l in ligatures {
        let chars: Vec<char> = l.text.chars().collect();
        if chars.len() < 2 || chars.len() > MAX_LIGATURE_CHARS || chars.iter().any(|c| c.is_control()) || texts.contains(&chars) {
            continue;
        }
        let mut missing: Vec<char> = chars.iter().copied().filter(|c| !mapped.contains(c)).collect();
        missing.sort_unstable();
        missing.dedup();
        if missing.iter().any(|c| drawn.contains(c)) || made.len() + out.len() + missing.len() + 1 > MAX_FILE_GLYPHS {
            continue;
        }
        let Some(glyph) = glyph(&l.outline) else { continue };
        mapped.extend(missing.iter().copied());
        made.extend(missing.into_iter().map(|c| (c, Glyph::Empty, 0)));
        texts.insert(chars.clone());
        out.push((chars, glyph, font_advance(l.advance)));
    }
    out
}

/// The scripts with a shaping model that sets signs before their consonant, in the order of their
/// tags. But for Khmer, the shaper uses it only for a font without a `GSUB` table or with the script
/// in it. For the scripts of India, the tags that end in 3 choose the model that applies `ccmp` before
/// it moves the signs.
const REORDERED_SCRIPTS: [&[u8; 4]; 12] =
    [b"bng3", b"dev3", b"gjr3", b"gur3", b"khmr", b"knd3", b"mlm3", b"mym2", b"ory3", b"sinh", b"tel3", b"tml3"];

/// The left part of the Khmer vowel signs in two parts.
const KHMER_VOWEL_E: char = '\u{17C1}';

/// Whether `c` is a Khmer vowel sign that the shaper sets as [`KHMER_VOWEL_E`] and itself, in a font
/// that has a glyph for both.
fn khmer_split_vowel(c: char) -> bool {
    matches!(c, '\u{17BE}'..='\u{17C0}' | '\u{17C4}'..='\u{17C5}')
}

/// The most glyphs that a lookup matches for a ligature of `chars`.
fn ligature_context(chars: &[char]) -> u16 {
    u16::try_from(chars.len() + chars.iter().filter(|c| khmer_split_vowel(**c)).count()).unwrap_or(u16::MAX)
}

/// The characters `chars` of a ligature in the order the Khmer shaper has their glyphs in when it
/// applies `ccmp` and `locl`: in each syllable a left-side vowel sign and a subjoined Ro come before
/// the base letter (<https://learn.microsoft.com/en-us/typography/script-development/khmer>).
/// `mapped`: whether the font has a glyph for a character. `None` when that is the order they are
/// read in.
fn khmer_drawn_order(chars: &[char], mapped: impl Fn(char) -> bool) -> Option<Vec<char>> {
    const COENG: char = '\u{17D2}';
    const RO: char = '\u{179A}';
    let split = mapped(KHMER_VOWEL_E);
    let mut drawn = Vec::with_capacity(chars.len());
    for &c in chars {
        if split && khmer_split_vowel(c) {
            drawn.push(KHMER_VOWEL_E);
        }
        drawn.push(c);
    }
    let sign = |c| matches!(c, '\u{17B4}'..='\u{17D3}' | '\u{17DD}' | '\u{200C}'..='\u{200D}');
    for syllable in drawn.chunk_by_mut(|&before, &c| before == COENG || sign(c)) {
        let (mut i, mut subjoined) = (1, 0);
        while i < syllable.len() {
            // The shaper looks for the Ro among the first three subjoined letters.
            if syllable[i] == COENG && subjoined <= 2 && i + 1 < syllable.len() {
                subjoined += 1;
                if syllable[i + 1] == RO {
                    syllable[..i + 2].rotate_right(2);
                    subjoined = 2;
                }
            } else if matches!(syllable[i], KHMER_VOWEL_E..='\u{17C3}') {
                syllable[..=i].rotate_right(1);
            }
            i += 1;
        }
    }
    (drawn != chars).then_some(drawn)
}

/// A `GSUB` table that draws each of `ligatures` (as [`ligature_glyphs`] gives them, numbered after
/// `made`, the font's other glyphs, and `.notdef`) for its characters, in any script. In
/// [`REORDERED_SCRIPTS`] the ligatures form with `ccmp` and `locl` too, while the characters are in
/// the order they are read. The Khmer shaper applies these after it moves the signs, so `khmr` has
/// lookups of its own when a ligature holds a sign that moves ([`khmer_drawn_order`]). Standard
/// ligatures (`liga`) apply by default. A separate discretionary lookup (`dlig`) lets imported text
/// preserve the boundary between adjacent ligatures. Each lookup tries the longest ligatures first.
fn ligature_table(made: &[(char, Glyph, u16)], ligatures: &[(Vec<char>, Glyph, u16)]) -> Option<write_fonts::tables::gsub::Gsub> {
    use write_fonts::tables::gsub::{Gsub, SubstitutionLookupList};
    use write_fonts::tables::layout::{Feature, FeatureList, FeatureRecord, LangSys, Script, ScriptList, ScriptRecord};
    let index: std::collections::HashMap<char, usize> = made.iter().enumerate().map(|(i, (c, ..))| (*c, i + 1)).collect();
    let first = made.len() + 1;
    let read = ligature_lookup(&index, first, ligatures.iter().map(|(chars, ..)| chars.as_slice()))?;
    let drawn: Vec<Option<Vec<char>>> = ligatures.iter().map(|(chars, ..)| khmer_drawn_order(chars, |c| index.contains_key(&c))).collect();
    let khmer = if drawn.iter().any(Option::is_some) {
        ligature_lookup(&index, first, ligatures.iter().zip(&drawn).map(|((chars, ..), drawn)| drawn.as_deref().unwrap_or(chars)))
    } else {
        None
    };
    let script = |tag: &[u8; 4], features| ScriptRecord::new(Tag::new(tag), Script::new(Some(LangSys::new(features)), vec![]));
    let feature = |tag: &[u8; 4], lookup| FeatureRecord::new(Tag::new(tag), Feature::new(None, vec![lookup]));
    // Features by tag, as OpenType requires, with those of Khmer after the others' of the same tag.
    let (features, lookups, [default, reordered, khmr]) = match khmer {
        Some(khmer) => {
            let pair = |tag, lookup| [feature(tag, lookup), feature(tag, lookup + 2)];
            let features: Vec<_> = [pair(b"ccmp", 0), pair(b"dlig", 1), pair(b"liga", 0), pair(b"locl", 1)].into_iter().flatten().collect();
            (features, vec![read.clone(), read, khmer.clone(), khmer], [vec![2, 4], vec![0, 2, 4, 6], vec![1, 3, 5, 7]])
        }
        None => {
            let features = vec![feature(b"ccmp", 0), feature(b"dlig", 1), feature(b"liga", 0), feature(b"locl", 1)];
            (features, vec![read.clone(), read], [vec![1, 2], vec![0, 1, 2, 3], vec![0, 1, 2, 3]])
        }
    };
    let scripts = REORDERED_SCRIPTS.into_iter().map(|tag| script(tag, if tag == b"khmr" { khmr.clone() } else { reordered.clone() }));
    Some(Gsub::new(
        ScriptList::new(std::iter::once(script(b"DFLT", default)).chain(scripts).collect()),
        FeatureList::new(features),
        SubstitutionLookupList::new(lookups),
    ))
}

/// The lookup that draws a ligature for each of `ligatures`, its characters in the order their glyphs
/// are in: glyph `first` for the first of them, and so on. `index`: the glyph of each character.
/// `None` without ligatures.
fn ligature_lookup<'a>(
    index: &std::collections::HashMap<char, usize>,
    first: usize,
    ligatures: impl Iterator<Item = &'a [char]>,
) -> Option<write_fonts::tables::gsub::SubstitutionLookup> {
    use write_fonts::tables::gsub::{Ligature, LigatureSet, LigatureSubst, LigatureSubstFormat1, SubstitutionLookup};
    use write_fonts::tables::layout::{Lookup, LookupFlag};
    use write_fonts::types::GlyphId16;
    let gid = |c: char| index.get(&c).and_then(|i| u16::try_from(*i).ok()).map(GlyphId16::new);
    // Each ligature: its first glyph, the rest of its characters' glyphs and its own glyph, by first
    // glyph and then longest first.
    let mut all: Vec<(GlyphId16, Vec<GlyphId16>, GlyphId16)> = vec![];
    for (i, chars) in ligatures.enumerate() {
        let Some(glyphs) = chars.iter().map(|c| gid(*c)).collect::<Option<Vec<_>>>() else { continue };
        let Some((start, rest)) = glyphs.split_first() else { continue };
        let Ok(id) = u16::try_from(first + i) else { continue };
        all.push((*start, rest.to_vec(), GlyphId16::new(id)));
    }
    if all.is_empty() {
        return None;
    }
    all.sort_by_key(|(first, rest, _)| (*first, std::cmp::Reverse(rest.len())));
    // Subtables of at most about LIGATURE_SUBTABLE_BYTES each, whose offsets fit in 16 bits; a
    // first glyph's ligatures may go on into the next, which the lookup tries when none of the
    // first's matched.
    let mut subtables: Vec<std::collections::BTreeMap<GlyphId16, Vec<Ligature>>> = vec![];
    let mut bytes = usize::MAX;
    for (first, rest, id) in all {
        let size = 8 + 2 * rest.len();
        let set = subtables.last().is_some_and(|s| s.contains_key(&first));
        let size = if set { size } else { size + 6 };
        if bytes.saturating_add(size) > LIGATURE_SUBTABLE_BYTES {
            subtables.push(Default::default());
            bytes = 0;
        }
        bytes += size;
        if let Some(s) = subtables.last_mut() {
            s.entry(first).or_default().push(Ligature::new(id, rest));
        }
    }
    let subtables = subtables
        .into_iter()
        .map(|s| {
            let coverage = s.keys().copied().collect();
            LigatureSubst::Format1(LigatureSubstFormat1::new(coverage, s.into_values().map(LigatureSet::new).collect()))
        })
        .collect();
    Some(SubstitutionLookup::Ligature(Lookup::new(LookupFlag::empty(), subtables)))
}

/// The largest coordinate of a glyph outline read from a file, in the file's units (thousandths of
/// an em). Far past any glyph; a curve control point beyond it leaves the glyph out.
const MAX_INPUT: f64 = 1e6;

/// Whether the outline can be written into a font built from file glyphs.
pub fn can_write_file_glyph(outline: &BezPath) -> bool {
    glyph(outline).is_some()
}

/// Whether `advance` (thousandths of an em) fits after conversion to font units and rounding.
/// The font stores the nearest width for finite widths outside its range, and 0 for nonfinite widths.
pub fn can_write_file_advance(advance: f64) -> bool {
    (0.0..=f64::from(u16::MAX)).contains(&(advance * SCALE).round())
}

/// Whether the glyph's contour count, point count, and coordinate steps fit the glyph table writer.
fn simple_glyph_fits(glyph: &SimpleGlyph) -> bool {
    // The writer requires fewer than i16::MAX contours and casts the point count to u16
    // before subtracting one for each contour's end point index.
    if glyph.contours.len() >= i16::MAX as usize || glyph.contours.iter().map(|c| c.len()).sum::<usize>() > u16::MAX as usize {
        return false;
    }
    let mut last = (0i16, 0i16);
    glyph.contours.iter().flat_map(|c| c.iter()).all(|p| {
        let (x, y) = std::mem::replace(&mut last, (p.x, p.y));
        p.x.checked_sub(x).is_some() && p.y.checked_sub(y).is_some()
    })
}

/// `outline` (thousandths of an em, y up) as a TrueType glyph in font units: its cubic curves as
/// quadratic ones, its contours that draw nothing (a lone point) left out. `Glyph::Empty` for a
/// glyph without ink (a space); `None` when it can't be written (points that aren't numbers or lie
/// too far out, a malformed path).
fn glyph(outline: &BezPath) -> Option<Glyph> {
    let at = |p: kurbo::Point| kurbo::Point::new(p.x * SCALE, p.y * SCALE);
    let mut out = BezPath::new();
    // The contour being read: its start, and its drawing commands (font units).
    let mut contour: Option<(kurbo::Point, Vec<PathEl>)> = None;
    let mut last = kurbo::Point::ZERO;
    let flush = |c: Option<(kurbo::Point, Vec<PathEl>)>, out: &mut BezPath| {
        if let Some((start, els)) = c.filter(|(_, els)| !els.is_empty()) {
            out.move_to(start);
            for e in els {
                out.push(e);
            }
            out.close_path();
        }
    };
    // A point that isn't a number can't be written (nor bounded: `min`/`max` skip NaN), and one
    // far outside any glyph would make the curve subdivision below enormous.
    let sane = |p: kurbo::Point| p.is_finite() && p.x.abs() <= MAX_INPUT && p.y.abs() <= MAX_INPUT;
    let finite = |el: &PathEl| match *el {
        PathEl::MoveTo(p) | PathEl::LineTo(p) => sane(p),
        PathEl::QuadTo(a, p) => sane(a) && sane(p),
        PathEl::CurveTo(a, b, p) => sane(a) && sane(b) && sane(p),
        PathEl::ClosePath => true,
    };
    if !outline.elements().iter().all(finite) {
        return None;
    }
    for el in outline.elements() {
        let p = match *el {
            PathEl::MoveTo(p) => {
                flush(contour.take(), &mut out);
                last = at(p);
                contour = Some((last, vec![]));
                continue;
            }
            PathEl::ClosePath => {
                if let Some((start, _)) = &contour {
                    last = *start;
                }
                flush(contour.take(), &mut out);
                continue;
            }
            PathEl::LineTo(p) | PathEl::QuadTo(_, p) | PathEl::CurveTo(_, _, p) => at(p),
        };
        // A drawing command without a move goes on from where the pen is.
        let (_, els) = contour.get_or_insert((last, vec![]));
        match *el {
            PathEl::QuadTo(c, _) => els.push(PathEl::QuadTo(at(c), p)),
            PathEl::CurveTo(c1, c2, _) => {
                let cubic = kurbo::CubicBez::new(last, at(c1), at(c2), p);
                els.extend(cubic.to_quads(ACCURACY).map(|(.., q)| PathEl::QuadTo(q.p1, q.p2)));
            }
            _ => els.push(PathEl::LineTo(p)),
        }
        last = p;
    }
    flush(contour.take(), &mut out);
    if out.elements().is_empty() {
        return Some(Glyph::Empty);
    }
    let b = out.bounding_box();
    if !(b.is_finite() && b.x0 > -MAX_COORD && b.y0 > -MAX_COORD && b.x1 < MAX_COORD && b.y1 < MAX_COORD) {
        return None;
    }
    // Control points are stored too and can lie outside the curve bounds.
    let b = out.control_box();
    let coordinates = f64::from(i16::MIN)..=f64::from(i16::MAX);
    if ![b.x0, b.y0, b.x1, b.y1].iter().all(|v| coordinates.contains(v)) {
        return None;
    }
    SimpleGlyph::from_bezpath(&out).ok().filter(simple_glyph_fits).map(Glyph::Simple)
}

/// The most characters of a PostScript name.
const MAX_POSTSCRIPT_NAME: usize = 63;

/// The PostScript name of the font `info` describes: the file's name for it, or one made from its
/// family and style when that can't be written ([`written_name`]).
fn postscript_name(info: &FileFontInfo) -> String {
    written_name(&info.postscript).unwrap_or_else(|| {
        let family = name_part("Font", &info.family);
        if info.style.is_empty() { family } else { format!("{family}-{}", name_part("Style", &info.style)) }
    })
}

/// Keeps the PostScript names of `fonts`, those of one file, apart. Two families that differ only in
/// their spaces or hyphens can make one name, and it can be the file's name for another font. A font that
/// the file gives no name that can be written then takes a hash of its family and style in place of its
/// family. Names are compared by their ASCII letters and digits in any case, as readers find a family by them.
pub fn separate_file_font_names<'a>(fonts: impl IntoIterator<Item = &'a mut FileFontInfo>) {
    let key = |name: &str| name.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect::<String>();
    let (named, unnamed): (Vec<_>, Vec<_>) = fonts.into_iter().partition(|info| written_name(&info.postscript).is_some());
    let mut taken: std::collections::HashSet<String> = named.iter().map(|info| key(&postscript_name(info))).collect();
    for info in unnamed {
        let mut name = postscript_name(info);
        let mut again = String::new();
        while !taken.insert(key(&name)) {
            let hash = vectorcraft_doc::text::text_hash([info.family.as_str(), info.style.as_str(), again.as_str()]);
            name = postscript_name(&FileFontInfo { family: format!("Font{hash:016x}"), style: info.style.clone(), ..Default::default() });
            again.push('+');
            info.postscript.clone_from(&name);
        }
    }
}

/// `name` as a PostScript name: its printable characters other than those PostScript reserves, at
/// most [`MAX_POSTSCRIPT_NAME`] of them. `None` when none is left, or when it has characters
/// outside ASCII: without those, two fonts could have one name.
fn written_name(name: &str) -> Option<String> {
    let kept: String = name.chars().filter(|c| c.is_ascii_graphic() && !"[](){}<>/%".contains(*c)).take(MAX_POSTSCRIPT_NAME).collect();
    (name.is_ascii() && !kept.is_empty()).then_some(kept)
}

/// `text` as a part of a PostScript name: its written form ([`written_name`]) when that leaves out
/// only whitespace and is short enough for two parts and a hyphen, else `prefix` and a hash of
/// `text`.
fn name_part(prefix: &str, text: &str) -> String {
    written_name(text)
        .filter(|name| name.len() <= MAX_POSTSCRIPT_NAME / 2 && text.chars().filter(|c| !c.is_whitespace()).eq(name.chars()))
        .unwrap_or_else(|| format!("{prefix}{:016x}", vectorcraft_doc::text::text_hash([text])))
}

/// A `name` table of Windows English (US) records (name id, string).
pub(crate) fn name_table(records: &[(u16, &str)]) -> Option<Vec<u8>> {
    localized_name_table(&records.iter().map(|&(id, s)| (0x0409, id, s)).collect::<Vec<_>>())
}

/// A `name` table of Windows records (language id, name id, string).
pub(crate) fn localized_name_table(records: &[(u16, u16, &str)]) -> Option<Vec<u8>> {
    let mut records = records.to_vec();
    records.sort_by_key(|r| (r.0, r.1));
    let n = u16::try_from(records.len()).ok()?;
    let (mut head, mut strings) = (Vec::new(), Vec::new());
    for v in [0, n, 6 + 12 * n] {
        head.extend_from_slice(&v.to_be_bytes());
    }
    for (language, id, s) in records {
        let bytes: Vec<u8> = s.encode_utf16().flat_map(u16::to_be_bytes).collect();
        for v in [3, 1, language, id, u16::try_from(bytes.len()).ok()?, u16::try_from(strings.len()).ok()?] {
            head.extend_from_slice(&v.to_be_bytes());
        }
        strings.extend(bytes);
    }
    head.extend(strings);
    Some(head)
}

#[cfg(test)]
mod tests {
    use kurbo::{Affine, Rect};
    use skrifa::MetadataProvider;
    use vectorcraft_doc::CharStyle;

    use super::*;
    use crate::FontDb;

    /// Source Serif 4's glyphs of `text` as a PDF draws them (thousandths of an em, y up).
    fn glyphs(text: &str) -> Vec<FileGlyph> {
        let db = FontDb::global();
        let face = db.face("Source Serif 4", "Regular").unwrap();
        let k = 1000.0 / face.units_per_em();
        text.chars()
            .map(|ch| {
                let gid = face.glyph_for(ch);
                // The database's outlines run y down.
                let outline = Affine::scale_non_uniform(k, -k) * db.outline(&face, gid).as_ref().clone();
                FileGlyph { ch, outline, advance: face.advance(gid) * k }
            })
            .collect()
    }

    fn info() -> FileFontInfo {
        FileFontInfo { family: "Kept Serif".into(), style: "Regular".into(), postscript: "KeptSerif-Regular".into(), ..Default::default() }
    }

    fn near(a: Rect, b: Rect, tol: f64) -> bool {
        (a.x0 - b.x0).abs() < tol && (a.x1 - b.x1).abs() < tol && (a.y0 - b.y0).abs() < tol && (a.y1 - b.y1).abs() < tol
    }

    /// Every second character is a group of its own, and so is each character of a row with the glyph
    /// IDs in the other order. Format 4 holds 8,188 groups and needs a glyph ID offset it can write.
    #[test]
    fn a_font_with_thousands_of_scattered_characters_maps_them_all() {
        use skrifa::raw::TableProvider;
        use skrifa::raw::tables::cmap::CmapSubtable;

        let scattered = |count: u32| (0..count).map(|i| 0x4E00 + 2 * i).collect::<Vec<_>>();
        for (codes, short, absent) in [
            (scattered(8_188), true, '\u{4DFF}'),
            (scattered(8_189), false, '\u{4DFF}'),
            ((0x4E00..0xCE00).rev().collect(), false, '\u{4DFF}'),
            ((0x3000..0x3000 + 33_000).chain([u32::from('A')]).collect(), false, '\u{2FFF}'),
        ] {
            let count = codes.len();
            let chars: Vec<char> = codes.into_iter().filter_map(char::from_u32).collect();
            assert_eq!(chars.len(), count);
            let from: Vec<_> = chars.iter().map(|&ch| FileGlyph { ch, outline: BezPath::new(), advance: 1000.0 }).collect();
            let bytes = build_file_font(&info(), &from).unwrap();
            let font = skrifa::FontRef::new(&bytes).unwrap();
            let cmap = font.cmap().unwrap();
            let formats: Vec<bool> =
                cmap.encoding_records().iter().map(|r| matches!(r.subtable(cmap.offset_data()).unwrap(), CmapSubtable::Format4(_))).collect();
            assert_eq!(formats, [short; 2], "{count} characters");
            let db = FontDb::with_font_dirs(vec![]);
            let face = db.keep_file_font(&vectorcraft_doc::ImageBlob::new(vectorcraft_doc::FILE_FONT_MIME, bytes)).unwrap();
            let unmapped = chars.iter().zip(1..).find(|&(&c, gid)| face.glyph_for(c) != gid);
            assert_eq!(unmapped, None, "{count} characters");
            assert_eq!(face.glyph_for(absent), 0);
        }
    }

    #[test]
    fn a_font_built_from_a_files_glyphs_draws_them_with_their_widths() {
        let from = glyphs("Hamburg é&Q ");
        let bytes = build_file_font(&info(), &from).unwrap();
        let font = skrifa::FontRef::new(&bytes).unwrap();
        assert_eq!(font.metrics(skrifa::instance::Size::unscaled(), skrifa::instance::LocationRef::default()).units_per_em, FILE_FONT_UPEM);
        let db = FontDb::with_font_dirs(vec![]);
        let face = db.keep_file_font(&vectorcraft_doc::ImageBlob::new(vectorcraft_doc::FILE_FONT_MIME, bytes)).unwrap();
        assert_eq!((face.family.as_str(), face.style.as_str()), ("Kept Serif", "Regular"));
        assert_eq!(face.postscript_name(), "KeptSerif-Regular");
        // Kept apart: no family name finds it.
        assert!(!db.has_family("Kept Serif"));
        let k = 1000.0 / face.units_per_em();
        for g in &from {
            let gid = face.glyph_for(g.ch);
            assert_ne!(gid, 0, "{}", g.ch);
            assert!((face.advance(gid) * k - g.advance).abs() < 0.5, "{}: the file's width", g.ch);
            let drawn = Affine::scale_non_uniform(k, -k) * db.outline(&face, gid).as_ref().clone();
            if g.outline.elements().is_empty() {
                assert!(drawn.elements().is_empty());
            } else {
                assert!(
                    near(drawn.bounding_box(), g.outline.bounding_box(), 0.6),
                    "{}: {:?} vs {:?}",
                    g.ch,
                    drawn.bounding_box(),
                    g.outline.bounding_box()
                );
            }
        }
    }

    /// A font whose file gives it no PostScript name that can be written is named from its family
    /// and style, so that no two of them share a name.
    #[test]
    fn a_font_without_a_postscript_name_is_named_from_its_family_and_style() {
        let name = |family: &str, style: &str, postscript: &str, others: &[String]| {
            let info = FileFontInfo { family: family.into(), style: style.into(), postscript: postscript.into(), ..Default::default() };
            let bytes = build_merged_file_font(&info, others, &[boxed('x', 400.0, 500.0)], &[]).unwrap();
            let db = FontDb::with_font_dirs(vec![]);
            let face = db.keep_file_font(&vectorcraft_doc::ImageBlob::new(vectorcraft_doc::FILE_FONT_MIME, bytes)).unwrap();
            (face.postscript_name(), face.merged_postscript_names())
        };
        let named = |family: &str, style: &str, postscript: &str| name(family, style, postscript, &[]).0;
        assert_eq!(named("Kept Serif", "Bold Italic", ""), "KeptSerif-BoldItalic");
        assert_eq!(named("Kept Serif", "", "()"), "KeptSerif");
        assert_eq!(named("Kept Serif", "Bold", "Kept (Serif)"), "KeptSerif", "the file's name, without what PostScript reserves");
        assert_eq!(named("Nova Sans", "Regular", "NovaSans甲-Regular"), "NovaSans-Regular");
        let long = "Long Family Name ".repeat(5);
        let names = [
            named("宋体", "Bold", "宋体-Bold"),
            named("黑体", "Bold", "黑体-Bold"),
            named("黑体", "太い", "黑体-太い"),
            named("Nova Text", "Bold", ""),
            named("Nova (Text)", "Bold", ""),
            named(&format!("{long}One"), "Bold", ""),
            named(&format!("{long}Two"), "Bold", ""),
        ];
        for (i, name) in names.iter().enumerate() {
            assert!(name.is_ascii() && name.len() <= MAX_POSTSCRIPT_NAME, "{name}");
            assert_eq!(name.ends_with("-Bold"), i != 2, "{name}");
            assert!(!names[..i].contains(name), "{names:?}");
        }
        // The other names of a merged font stay apart too.
        let (_, others) = name("Kept Serif", "Bold", "KeptSerif-Bold", &["宋体-Bold".into(), "黑体-Bold".into(), "Other-Bold".into()]);
        assert_eq!(others.len(), 3, "{others:?}");
        assert!(others[0] != others[1] && others[2] == "Other-Bold", "{others:?}");
    }

    /// The file's font's licence flags travel with the font built from its glyphs, so an export
    /// treats it as the file's font was treated (#4568): a restricted licence keeps its outlines
    /// out of an SVG's `@font-face`, a missing one reads as print and preview, which may embed. One
    /// that allows only the whole font keeps them out too, as the font built has just some of its
    /// glyphs. The same bytes loaded as a font of their own may be embedded whole.
    #[test]
    fn a_file_fonts_licence_flags_carry_over_to_the_font_built_from_it() {
        use crate::embed::Embedding;
        let from = glyphs("Hamburg");
        for (fs_type, want) in [
            (Some(2), Embedding::Forbidden),
            (Some(0x0200), Embedding::Forbidden),
            (Some(4), Embedding::Subset),
            (Some(0x0108), Embedding::Forbidden),
            (None, Embedding::Subset),
        ] {
            let bytes = build_file_font(&FileFontInfo { fs_type, ..info() }, &from).unwrap();
            let db = FontDb::with_font_dirs(vec![]);
            let face = db.keep_file_font(&vectorcraft_doc::ImageBlob::new(vectorcraft_doc::FILE_FONT_MIME, bytes.clone())).unwrap();
            assert_eq!(face.embedding(), want, "fsType {fs_type:?}");
            assert_eq!(face.embed(&['H']).is_some(), want == Embedding::Subset, "fsType {fs_type:?}");
            assert_eq!(face.fs_type(), fs_type.unwrap_or(4));

            assert_eq!(db.add_font(bytes), 1);
            let loaded = db.face("Kept Serif", "Regular").unwrap();
            assert_eq!(loaded.embedding(), Embedding::from_fs_type(face.fs_type()), "fsType {fs_type:?}");
        }
    }

    /// A curve whose control point is absurdly far out is left out before it is subdivided
    /// (CodeRabbit, #4569); a glyph of ordinary size still builds.
    #[test]
    fn a_curve_with_an_absurd_control_point_is_left_out() {
        let mut from = glyphs("a");
        let mut wild = BezPath::new();
        wild.move_to((0.0, 0.0));
        wild.curve_to((1e12, 0.0), (0.0, 1e12), (10.0, 10.0));
        wild.line_to((10.0, 0.0));
        wild.close_path();
        from.push(FileGlyph { ch: 'w', outline: wild, advance: 500.0 });
        let bytes = build_file_font(&info(), &from).unwrap();
        let db = FontDb::with_font_dirs(vec![]);
        let face = db.keep_file_font(&vectorcraft_doc::ImageBlob::new(vectorcraft_doc::FILE_FONT_MIME, bytes)).unwrap();
        assert_ne!(face.glyph_for('a'), 0);
        assert_eq!(face.glyph_for('w'), 0);
    }

    /// Every stored point, also a control point outside the curve, and every step from the point
    /// before it fits 16 bits.
    #[test]
    fn an_outline_with_a_point_or_step_past_16_bits_cannot_be_written() {
        let rect = |x0: f64, y0: f64, x1: f64, y1: f64| Rect::new(x0, y0, x1, y1).to_path(0.1);
        assert!(can_write_file_glyph(&rect(-7000.0, 0.0, 7000.0, 500.0)));
        assert!(!can_write_file_glyph(&rect(-14000.0, 0.0, 14000.0, 500.0)));
        assert!(!can_write_file_glyph(&rect(0.0, -14000.0, 500.0, 14000.0)));
        // The step from one contour to the next.
        let mut apart = rect(-14000.0, 0.0, -13000.0, 500.0);
        apart.extend(rect(13000.0, 0.0, 14000.0, 500.0));
        assert!(!can_write_file_glyph(&apart));
        for (control, fits) in [(16000.0, true), (20000.0, false)] {
            let mut curve = BezPath::new();
            curve.move_to((0.0, 0.0));
            curve.quad_to((0.0, control), (500.0, 0.0));
            curve.close_path();
            assert_eq!(can_write_file_glyph(&curve), fits, "{control}");
        }
    }

    #[test]
    fn an_outline_with_too_many_contours_cannot_be_written() {
        let contour = [PathEl::MoveTo((0.0, 0.0).into()), PathEl::LineTo((1.0, 1.0).into()), PathEl::ClosePath];
        let mut outline = BezPath::new();
        for _ in 0..i16::MAX - 1 {
            outline.extend(contour);
        }
        assert!(can_write_file_glyph(&outline));
        outline.extend(contour);
        assert!(!can_write_file_glyph(&outline));
    }

    #[test]
    fn an_outline_with_too_many_points_cannot_be_written() {
        let mut outline = BezPath::new();
        outline.move_to((0.0, 0.0));
        for point in 1..u16::MAX {
            outline.line_to((f64::from(point % 2), 1.0));
        }
        assert!(can_write_file_glyph(&outline));
        outline.line_to((1.0, 1.0));
        assert!(!can_write_file_glyph(&outline));
    }

    #[test]
    fn a_width_the_font_cannot_hold_cannot_be_written() {
        for (advance, fits) in [(0.0, true), (32_767.0, true), (32_768.0, false), (-1.0, false), (f64::NAN, false)] {
            assert_eq!(can_write_file_advance(advance), fits, "{advance}");
        }
    }

    #[test]
    fn glyphs_that_cannot_be_written_are_left_out() {
        let mut from = glyphs("ab");
        // A second glyph for `a`: the first is kept.
        from.push(FileGlyph { ch: 'a', outline: glyphs("x").remove(0).outline, advance: 999.0 });
        let mut nan = BezPath::new();
        nan.move_to((0.0, 0.0));
        nan.line_to((f64::NAN, 10.0));
        nan.line_to((10.0, 10.0));
        from.push(FileGlyph { ch: 'c', outline: nan, advance: 500.0 });
        let mut far = BezPath::new();
        far.move_to((0.0, 0.0));
        far.line_to((1e9, 0.0));
        far.line_to((0.0, 10.0));
        from.push(FileGlyph { ch: 'd', outline: far, advance: 500.0 });
        // A lone point draws nothing; an advance that isn't a number is none.
        let mut dot = BezPath::new();
        dot.move_to((5.0, 5.0));
        from.push(FileGlyph { ch: 'e', outline: dot, advance: f64::NAN });
        let db = FontDb::with_font_dirs(vec![]);
        let blob = vectorcraft_doc::ImageBlob::new(vectorcraft_doc::FILE_FONT_MIME, build_file_font(&info(), &from).unwrap());
        let face = db.keep_file_font(&blob).unwrap();
        assert!(face.covers('a') && face.covers('b') && face.covers('e'));
        assert!(!face.covers('c') && !face.covers('d'));
        assert!((face.advance(face.glyph_for('a')) - from[0].advance * 2.0).abs() < 1.0, "the first glyph of a character");
        assert_eq!(face.advance(face.glyph_for('e')), 0.0);
        assert!(db.outline(&face, face.glyph_for('e')).elements().is_empty());
        assert!(build_file_font(&info(), &[]).is_none());
        // Bytes that aren't a font are kept by no one.
        assert!(db.keep_file_font(&vectorcraft_doc::ImageBlob::new(vectorcraft_doc::FILE_FONT_MIME, b"not a font".to_vec())).is_none());
    }

    /// A box glyph `width` thousandths of an em wide and as tall as `height`, for `ch`.
    fn boxed(ch: char, width: f64, height: f64) -> FileGlyph {
        FileGlyph { ch, outline: Rect::new(0.0, 0.0, width, height).to_path(0.1), advance: width + 50.0 }
    }

    /// The glyphs (glyph id, byte offset of its characters, advance in thousandths of an em) that
    /// `text` lays out in a font built from `glyphs` and `ligatures`, kept with the type as a file's.
    fn laid_out(glyphs: &[FileGlyph], ligatures: &[FileLigature], text: &str, style: CharStyle) -> Vec<(u32, usize, f64)> {
        use vectorcraft_doc::{FILE_FONT_MIME, FileFont, FileFonts, ImageBlob, TextObject};
        let bytes = build_merged_file_font(&info(), &[], glyphs, ligatures).unwrap();
        let blob = ImageBlob::new(FILE_FONT_MIME, bytes);
        let db = FontDb::with_font_dirs(vec![]);
        let style = CharStyle { font_family: "Kept Serif".into(), font_style: "Regular".into(), size: 1000.0, ..style };
        let mut t = TextObject::point(kurbo::Point::ZERO, text, style);
        t.file_fonts =
            Some(Box::new(FileFonts::new(vec![FileFont { family: "Kept Serif".into(), style: "Regular".into(), key: "kept".into() }], text)));
        assert!(db.bind_file_fonts(&mut t, |_| Some(&blob)));
        let lay = crate::layout(&db, &t);
        assert!(lay.glyphs.iter().all(|g| db.is_file_font(g.font_id)), "{text}: every glyph from the kept font");
        lay.glyphs.iter().map(|g| (g.gid, g.byte, (g.advance * 10.0).round() / 10.0)).collect()
    }

    fn fi() -> FileLigature {
        FileLigature { text: "fi".into(), outline: Rect::new(0.0, 0.0, 520.0, 700.0).to_path(0.1), advance: 570.0 }
    }

    /// A glyph the file drew for `fi` is drawn wherever `f` and `i` follow one another, with the
    /// file's width, as one glyph for both characters; the letters still draw alone elsewhere.
    #[test]
    fn a_files_ligature_glyph_draws_for_its_characters() {
        let letters = [boxed('f', 300.0, 700.0), boxed('i', 200.0, 600.0), boxed('l', 200.0, 700.0)];
        let got = laid_out(&letters, &[fi()], "filif", CharStyle::default());
        let advances: Vec<f64> = got.iter().map(|g| g.2).collect();
        assert_eq!(advances, [570.0, 250.0, 250.0, 350.0], "fi is one glyph of the file's width, i then f two: {got:?}");
        assert_eq!((got[0].1, got[1].1), (0, 2), "the ligature covers f and i: {got:?}");
        assert_ne!(got[0].0, got[3].0, "the ligature is not the f glyph");
        // Letterspaced type sets ligatures apart, as with an installed font.
        let apart = laid_out(&letters, &[fi()], "fil", CharStyle { tracking: 200.0, ..CharStyle::default() });
        assert_eq!(apart.len(), 3, "{apart:?}");
    }

    /// A vowel sign written after its consonant is drawn before it in a font with ligatures too, and
    /// the ligatures form before it moves: a conjunct with the sign after it, and a syllable drawn as
    /// one glyph with its sign.
    #[test]
    fn a_vowel_sign_is_drawn_before_its_consonant_in_a_font_with_ligatures() {
        // Ka, Ga and the vowel sign I, with glyphs for Ka, virama and Ssa and for Ga with the sign.
        let letters = [boxed('\u{0915}', 400.0, 500.0), boxed('\u{0917}', 350.0, 500.0), boxed('\u{093F}', 200.0, 700.0)];
        let ligature = |text: &str, width: f64| FileLigature {
            text: text.into(),
            outline: Rect::new(0.0, 0.0, width, 700.0).to_path(0.1),
            advance: width + 50.0,
        };
        let ligatures = [ligature("\u{0915}\u{094D}\u{0937}", 600.0), ligature("\u{0917}\u{093F}", 500.0)];
        let text = "\u{0915}\u{094D}\u{0937}\u{093F}\u{0915}\u{093F}\u{0917}\u{093F}";
        let got = laid_out(&letters, &ligatures, text, CharStyle::default());
        let advances: Vec<f64> = got.iter().map(|g| g.2).collect();
        assert_eq!(advances, [250.0, 650.0, 250.0, 450.0, 550.0], "the sign and the conjunct, the sign and Ka, then Ga with its sign: {got:?}");
    }

    /// A Khmer letter drawn as one glyph with its left-side vowel sign, with a vowel sign in two parts,
    /// or with a subjoined Ro is that glyph in the font, though the shaper moves these signs before the
    /// letter first. The same signs move before a letter without such a glyph.
    #[test]
    fn a_khmer_letter_is_one_glyph_with_the_signs_drawn_before_it() {
        // Ka, Kha and the vowel sign E.
        let letters = [boxed('\u{1780}', 400.0, 500.0), boxed('\u{1781}', 350.0, 500.0), boxed('\u{17C1}', 200.0, 700.0)];
        let ligature = |text: &str, width: f64| FileLigature {
            text: text.into(),
            outline: Rect::new(0.0, 0.0, width, 700.0).to_path(0.1),
            advance: width + 50.0,
        };
        let ligatures = [ligature("\u{1781}\u{17C1}", 500.0), ligature("\u{1780}\u{17C4}", 600.0), ligature("\u{1781}\u{17D2}\u{179A}", 700.0)];
        let advances = |letters: &[FileGlyph], ligatures: &[FileLigature], text: &str| -> Vec<f64> {
            laid_out(letters, ligatures, text, CharStyle::default()).iter().map(|g| g.2).collect()
        };
        assert_eq!(advances(&letters, &ligatures, "\u{1780}\u{17C1}"), [250.0, 450.0], "the sign, then Ka");
        assert_eq!(advances(&letters, &ligatures, "\u{1781}\u{17C1}"), [550.0], "Kha with the sign");
        assert_eq!(advances(&letters, &ligatures, "\u{1780}\u{17C4}"), [650.0], "Ka with the sign in two parts");
        assert_eq!(advances(&letters, &ligatures, "\u{1781}\u{17D2}\u{179A}\u{17C1}"), [250.0, 750.0], "the sign, then Kha with its Ro");
        // Without a glyph for its left part, the sign in two parts is not split.
        assert_eq!(advances(&letters[..1], &ligatures[1..2], "\u{1780}\u{17C4}"), [650.0]);
    }

    /// Each row: the characters of a ligature, and their order in the shaper with a glyph for the vowel
    /// sign E.
    #[test]
    fn khmer_signs_come_before_the_letters_of_their_own_syllable() {
        for (read, drawn) in [
            ("\u{1780}\u{17C1}", Some("\u{17C1}\u{1780}")),
            ("\u{1780}\u{17D2}\u{178F}\u{17C2}", Some("\u{17C2}\u{1780}\u{17D2}\u{178F}")),
            ("\u{1780}\u{17D2}\u{179A}\u{17C1}", Some("\u{17C1}\u{17D2}\u{179A}\u{1780}")),
            ("\u{1780}\u{17C5}", Some("\u{17C1}\u{1780}\u{17C5}")),
            ("\u{1781}\u{1780}\u{17C1}", Some("\u{1781}\u{17C1}\u{1780}")),
            ("\u{17D2}\u{179A}", None),
            ("\u{1780}\u{17B6}", None),
            ("fi", None),
        ] {
            let chars: Vec<char> = read.chars().collect();
            let got = khmer_drawn_order(&chars, |c| c == KHMER_VOWEL_E).map(|order| order.into_iter().collect::<String>());
            assert_eq!(got.as_deref(), drawn, "{read:?}");
        }
        assert_eq!(khmer_drawn_order(&['\u{1780}', '\u{17C5}'], |_| false), None, "no glyph for the left part");
    }

    #[test]
    fn retained_indic_ligatures_follow_standard_controls_without_import_tags() {
        let letters = [boxed('\u{0917}', 350.0, 500.0), boxed('\u{093F}', 200.0, 700.0)];
        let text = "\u{0917}\u{093F}";
        let ligatures = [FileLigature { text: text.into(), outline: letters[0].outline.clone(), advance: 550.0 }];
        assert_eq!(laid_out(&letters, &ligatures, text, CharStyle::default()).len(), 1);
        for style in [CharStyle { features: vec!["-liga".into()], ..Default::default() }, CharStyle { tracking: 200.0, ..Default::default() }] {
            let apart = laid_out(&letters, &ligatures, text, style);
            assert_eq!(apart.len(), 2, "{apart:?}");
        }
    }

    /// Longer ligatures win over the shorter ones they start with (ffi over ff), and a character the
    /// file drew only inside ligatures is mapped so the ligature forms.
    #[test]
    fn the_longest_ligature_forms_and_characters_drawn_only_in_ligatures_are_mapped() {
        let ff = FileLigature { text: "ff".into(), outline: Rect::new(0.0, 0.0, 500.0, 700.0).to_path(0.1), advance: 540.0 };
        let ffi = FileLigature { text: "ffi".into(), outline: Rect::new(0.0, 0.0, 700.0, 700.0).to_path(0.1), advance: 760.0 };
        // No glyph of its own for `f`: the file drew it only in ligatures.
        let letters = [boxed('o', 400.0, 500.0), boxed('i', 200.0, 600.0)];
        let got = laid_out(&letters, &[ff, ffi], "offioff", CharStyle::default());
        let advances: Vec<f64> = got.iter().map(|g| g.2).collect();
        assert_eq!(advances, [450.0, 760.0, 450.0, 540.0], "{got:?}");
        let bytes = build_merged_file_font(&info(), &[], &letters, &[fi()]).unwrap();
        let db = FontDb::with_font_dirs(vec![]);
        let face = db.keep_file_font(&vectorcraft_doc::ImageBlob::new(vectorcraft_doc::FILE_FONT_MIME, bytes)).unwrap();
        assert!(face.covers('f'), "f is mapped to form fi");
        assert!(db.outline(&face, face.glyph_for('f')).elements().is_empty(), "with no ink of its own");
    }

    /// Ligatures that can't go in are left out and the rest of the font still builds: one of a
    /// single character, one longer than the limit, one with a control character, a second glyph
    /// for a text already kept, one whose outline can't be written, and one with a letter the file
    /// drew whose own glyph couldn't be written.
    #[test]
    fn ligatures_that_cannot_go_in_are_left_out() {
        let shape = |w: f64| Rect::new(0.0, 0.0, w, 700.0).to_path(0.1);
        let mut nan = BezPath::new();
        nan.move_to((0.0, 0.0));
        nan.line_to((f64::NAN, 10.0));
        let mut bad_i = BezPath::new();
        bad_i.move_to((0.0, 0.0));
        bad_i.line_to((1e9, 0.0));
        bad_i.line_to((0.0, 10.0));
        let long: String = std::iter::repeat_n('a', MAX_LIGATURE_CHARS + 1).collect();
        let letters = [boxed('a', 300.0, 500.0), boxed('b', 300.0, 500.0), FileGlyph { ch: 'i', outline: bad_i, advance: 250.0 }];
        let ligatures = [
            FileLigature { text: "a".into(), outline: shape(100.0), advance: 900.0 },
            FileLigature { text: long, outline: shape(100.0), advance: 900.0 },
            FileLigature { text: "a\u{7}".into(), outline: shape(100.0), advance: 900.0 },
            FileLigature { text: "ab".into(), outline: shape(600.0), advance: 650.0 },
            FileLigature { text: "ab".into(), outline: shape(100.0), advance: 900.0 },
            FileLigature { text: "ba".into(), outline: nan, advance: 900.0 },
            FileLigature { text: "ai".into(), outline: shape(100.0), advance: 900.0 },
        ];
        let got = |text: &str| laid_out(&letters, &ligatures, text, CharStyle::default()).iter().map(|g| g.2).collect::<Vec<_>>();
        assert_eq!(got("ab"), [650.0], "the first glyph for ab");
        assert_eq!(got("ba"), [350.0, 350.0], "an outline that can't be written");
        assert_eq!(got("aa"), [350.0, 350.0]);
        let bytes = build_merged_file_font(&info(), &[], &letters, &ligatures).unwrap();
        let font = skrifa::FontRef::new(&bytes).unwrap();
        use skrifa::raw::TableProvider;
        // .notdef, a, b and the one ligature kept (i couldn't be written, so ai is left out).
        assert_eq!(font.maxp().unwrap().num_glyphs(), 4);
        assert_eq!(font.os2().unwrap().us_max_context(), Some(2));
        // Without ligatures the font has no substitutions.
        let plain = build_file_font(&info(), &letters).unwrap();
        assert!(skrifa::FontRef::new(&plain).unwrap().gsub().is_err());
    }

    #[test]
    fn extreme_negative_descent_does_not_overflow() {
        let mut i = info();
        i.descent = -100_000.0;
        let bytes = build_file_font(&i, &glyphs("a")).unwrap();
        // The descent stops at the lowest value the tables hold, and the Windows descent, its
        // magnitude, still fits.
        let font = skrifa::FontRef::new(&bytes).unwrap();
        let metrics = font.metrics(skrifa::instance::Size::unscaled(), skrifa::instance::LocationRef::default());
        assert_eq!(metrics.descent, f32::from(i16::MIN));
        assert_eq!(metrics.ascent, 1760.0, "the ascent is the default 0.88 em");
        use skrifa::raw::TableProvider;
        assert_eq!(font.os2().unwrap().us_win_descent(), 32_768);
    }
}
