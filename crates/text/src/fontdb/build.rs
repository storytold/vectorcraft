use super::face::{FontBytes, FontFace, Variation};
use super::names::{name, norm};
use super::traits::FaceStyle;
use super::{HashMap, Location, MetadataProvider, NEXT_ID, Ordering, Size, StringId, Tag};

/// `face` at the axis settings `variations` (user units), as face `id`: its names, kind, italic,
/// file and file stamp, and its weight the `wght` setting when there is one.
pub(super) fn instanced(face: &FontFace, variations: Vec<Variation>, id: u32) -> Option<FontFace> {
    let weight = variations.iter().find(|(t, _)| t == b"wght").map_or(face.weight, |(_, v)| *v);
    let spec = FaceStyle {
        family: face.family.clone(),
        native_family: face.native_family.clone(),
        style: face.style.clone(),
        keys: face.keys.clone(),
        variations,
        weight: Some(weight),
        italic: face.italic,
        traits: face.traits,
    };
    let mut f = make_face(face.bytes.clone(), face.index, spec, face.path.clone())?;
    f.id = id;
    f.file_stamp = face.file_stamp;
    Some(f)
}

/// The most coverage entries the mark glyph sets of a font's `GDEF` table may list in all.
/// Harfrust reads each set's coverage table separately when it builds its shaping data, so many
/// offsets to one large table multiply the work by the number of sets. A font has a few dozen sets
/// of a few hundred glyphs: this is a thousand times that, and a font past it is not made a face.
const MAX_MARK_SET_ENTRIES: u64 = 1 << 24;

/// Whether the mark glyph sets of `font` are within [`MAX_MARK_SET_ENTRIES`].
fn mark_sets_within_budget(font: &skrifa::FontRef<'_>) -> bool {
    use skrifa::raw::TableProvider;
    use skrifa::raw::tables::layout::CoverageTable;
    let Ok(gdef) = font.gdef() else { return true };
    let Some(Ok(sets)) = gdef.mark_glyph_sets_def() else { return true };
    let mut entries = 0u64;
    for coverage in sets.coverages().iter().flatten() {
        entries += match coverage {
            CoverageTable::Format1(t) => u64::from(t.glyph_count()),
            CoverageTable::Format2(t) => {
                for range in t.range_records() {
                    let start = u64::from(range.start_glyph_id().to_u32());
                    let end = u64::from(range.end_glyph_id().to_u32());
                    entries += end.saturating_sub(start) + 1;
                    if entries > MAX_MARK_SET_ENTRIES {
                        return false;
                    }
                }
                0
            }
        };
        if entries > MAX_MARK_SET_ENTRIES {
            return false;
        }
    }
    true
}

/// The face `index` of the font `bytes`, styled as `spec`, read from the file `path` when known. Its
/// [`FontFace::file_stamp`] is `None`: a caller that read the bytes from `path` sets the stamp it
/// took before reading them.
pub(super) fn make_face(bytes: FontBytes, index: u32, spec: FaceStyle, path: Option<std::path::PathBuf>) -> Option<FontFace> {
    let data: &[u8] = match &bytes {
        FontBytes::Static(b) => b,
        FontBytes::Owned(v) => v.as_slice(),
        FontBytes::Shared(b) => b,
    };
    let f = skrifa::FontRef::from_index(data, index).ok()?;
    let FaceStyle { family, native_family, style, keys, variations, weight, italic, traits } = spec;
    let version = name(&f, &[StringId::VERSION_STRING]).unwrap_or_default();
    // A named instance: outlines, metrics and advances at its axis settings.
    let location = if variations.is_empty() { Location::default() } else { f.axes().location(variations.iter().map(|(t, v)| (Tag::new(t), *v))) };
    let m = f.metrics(Size::unscaled(), &location);
    let a = f.attributes();
    if !mark_sets_within_budget(&f) {
        return None;
    }
    let hb = harfrust::FontRef::from_index(data, index).ok()?;
    let shaper = harfrust::ShaperData::new(&hb);
    let instance =
        (!variations.is_empty()).then(|| harfrust::ShaperInstance::from_variations(&hb, variations.iter().map(|(t, v)| (harfrust::Tag::new(t), *v))));
    let upem = m.units_per_em.max(1) as f64;
    let x_height = m.x_height.map(|v| v as f64).filter(|v| *v > 0.0).unwrap_or(m.ascent as f64 * 0.5);
    let decoration = |d: Option<skrifa::metrics::Decoration>, fallback: (f64, f64)| {
        d.map(|d| (f64::from(d.offset), f64::from(d.thickness))).filter(|(o, t)| o.is_finite() && *t > 0.0 && t.is_finite()).unwrap_or(fallback)
    };
    let underline = decoration(m.underline, (-0.075 * upem, 0.05 * upem));
    let strikeout = decoration(m.strikeout, (x_height * 0.5 + 0.025 * upem, 0.05 * upem));
    let colour_bitmaps = crate::bitmap::has_colour_bitmaps(&f);
    let colour_layers = crate::colr::has_colour_layers(&f);
    let svg_glyphs = crate::svg_glyph::has_svg_glyphs(&f);
    Some(FontFace {
        keys,
        traits,
        id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
        family,
        native_family,
        style,
        version,
        weight: weight.unwrap_or(a.weight.value()),
        italic: italic || !matches!(a.style, skrifa::attribute::Style::Normal),
        variations,
        location,
        instance,
        upem,
        ascent: m.ascent as f64,
        descent: -(m.descent as f64),
        cap_height: m.cap_height.map(|v| v as f64).filter(|v| *v > 0.0).unwrap_or(m.ascent as f64 * 0.72),
        x_height,
        underline,
        strikeout,
        shaper,
        bytes,
        index,
        path,
        file_stamp: None,
        plans: std::sync::Mutex::new(Vec::new()),
        ideographic_centre: std::sync::OnceLock::new(),
        icf_margins: std::sync::OnceLock::new(),
        path_align: std::sync::OnceLock::new(),
        colour_bitmaps,
        colour_layers,
        svg_glyphs,
        gsub: std::sync::OnceLock::new(),
        unencoded: std::sync::OnceLock::new(),
        char_list: std::sync::OnceLock::new(),
        named_chars: std::sync::OnceLock::new(),
        glyph_names: std::sync::OnceLock::new(),
    })
}

/// An axis of a BASE table: its default baseline values for Han ideographs (`hani`), else kana
/// (`kana`), else its first script, by tag, in font units.
pub(super) fn base_values(axis: skrifa::raw::tables::base::Axis<'_>) -> Option<HashMap<[u8; 4], f64>> {
    let tags = axis.base_tag_list()?.ok()?;
    let list = axis.base_script_list().ok()?;
    let records = list.base_script_records();
    let record =
        [b"hani", b"kana"].into_iter().find_map(|t| records.iter().find(|r| r.base_script_tag() == Tag::new(t))).or_else(|| records.first())?;
    let values = record.base_script(list.offset_data()).ok()?.base_values()?.ok()?;
    let mut out = HashMap::new();
    for (tag, coord) in tags.baseline_tags().iter().zip(values.base_coords().iter()) {
        if let Ok(c) = coord {
            out.insert(tag.get().to_be_bytes(), f64::from(c.coordinate()));
        }
    }
    Some(out)
}

/// Weight implied by a style name (400 = regular). Japanese faces number their weights W0–W9
/// (Hiragino, Morisawa…), W6 weighing 600 as its weight class does (#2873).
pub fn style_weight(style: &str) -> f32 {
    let numbered = style.split(|c: char| !c.is_ascii_alphanumeric()).find_map(|part| match part.as_bytes() {
        [b'W' | b'w', d @ b'0'..=b'9'] => Some(f32::from(d - b'0') * 100.0),
        _ => None,
    });
    if let Some(w) = numbered {
        return w.max(100.0);
    }
    let s = norm(style);
    const TABLE: &[(&str, f32)] = &[
        ("extralight", 200.0),
        ("ultralight", 200.0),
        ("semibold", 600.0),
        ("demibold", 600.0),
        ("extrabold", 800.0),
        ("ultrabold", 800.0),
        ("hairline", 100.0),
        ("thin", 100.0),
        ("light", 300.0),
        ("medium", 500.0),
        ("bold", 700.0),
        ("black", 900.0),
        ("heavy", 900.0),
    ];
    TABLE.iter().find(|(k, _)| s.contains(k)).map(|(_, w)| *w).unwrap_or(400.0)
}

pub(super) fn style_italic(style: &str) -> bool {
    let s = norm(style);
    s.contains("italic") || s.contains("oblique") || s == "it"
}

/// How far `face` is from the style asked for: its weight difference, and a penalty for the wrong
/// slant. The penalty is less than the weight gap between Regular and Bold (and Bold and Black),
/// so Bold Italic asked of a family with Bold and Italic faces only gets the Bold (#2491).
pub(super) fn style_distance(face: &FontFace, weight: f32, italic: bool) -> f32 {
    weight_distance(face.weight, face.italic, weight, italic)
}

/// [`style_distance`] for a face known only by its weight and slant (a cataloged face).
pub(super) fn weight_distance(face_weight: f32, face_italic: bool, weight: f32, italic: bool) -> f32 {
    (face_weight - weight).abs() + if face_italic != italic { 250.0 } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A format 1 coverage table of 65,535 glyphs.
    fn glyph_coverage() -> Vec<u8> {
        let mut coverage = vec![0, 1];
        coverage.extend(65_535u16.to_be_bytes());
        coverage.extend((0..65_535u16).flat_map(u16::to_be_bytes));
        coverage
    }

    /// A format 2 coverage table of 65,535 range records that all span glyphs 0 to 511: as many
    /// records as [`glyph_coverage`] has glyphs, and 512 times the glyphs to walk.
    fn range_coverage() -> Vec<u8> {
        let mut coverage = vec![0, 2];
        coverage.extend(65_535u16.to_be_bytes());
        coverage.extend((0..65_535u16).flat_map(|i| [0, 511, i]).flat_map(u16::to_be_bytes));
        coverage
    }

    /// `font` with a `GDEF` table whose `sets` mark glyph sets all point at the one `coverage`
    /// table: a small file whose coverage work is `sets` times that table's.
    fn with_mark_sets(font: &[u8], sets: u32, coverage: &[u8]) -> Vec<u8> {
        let mut gdef = vec![0, 1, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 14];
        gdef.extend(1u16.to_be_bytes());
        gdef.extend((sets as u16).to_be_bytes());
        let coverage_at = 4 + 4 * sets;
        for _ in 0..sets {
            gdef.extend(coverage_at.to_be_bytes());
        }
        gdef.extend_from_slice(coverage);
        let f = skrifa::FontRef::new(font).unwrap();
        let mut tables: Vec<([u8; 4], Vec<u8>)> =
            f.table_directory.table_records().iter().map(|r| (r.tag().to_be_bytes(), f.table_data(r.tag()).unwrap().as_bytes().to_vec())).collect();
        tables.push((*b"GDEF", gdef));
        tables.sort_by_key(|(tag, _)| *tag);
        let mut out = vec![0, 1, 0, 0];
        out.extend((tables.len() as u16).to_be_bytes());
        out.extend([0; 6]);
        let mut at = 12 + 16 * tables.len();
        for (tag, data) in &tables {
            out.extend(tag);
            out.extend(0u32.to_be_bytes());
            out.extend((at as u32).to_be_bytes());
            out.extend((data.len() as u32).to_be_bytes());
            at += data.len().div_ceil(4) * 4;
        }
        for (_, data) in &tables {
            out.extend(data);
            out.resize(out.len().div_ceil(4) * 4, 0);
        }
        out
    }

    #[test]
    fn a_font_whose_mark_sets_multiply_one_coverage_table_is_not_a_face() {
        use crate::{FileFontInfo, FileGlyph, build_file_font};
        use kurbo::Shape;
        let info = FileFontInfo { family: "Mark Sets Regression".into(), style: "Regular".into(), ..Default::default() };
        let glyph = FileGlyph { ch: 'A', outline: kurbo::Rect::new(0.0, 0.0, 500.0, 700.0).to_path(0.1), advance: 600.0 };
        let font = build_file_font(&info, &[glyph]).unwrap();
        let few = with_mark_sets(&font, 4, &glyph_coverage());
        assert!(mark_sets_within_budget(&skrifa::FontRef::new(&few).unwrap()), "a few sets are fine");
        let many = with_mark_sets(&font, 400, &glyph_coverage());
        assert!(many.len() < 1 << 20, "the font itself stays small");
        assert!(!mark_sets_within_budget(&skrifa::FontRef::new(&many).unwrap()), "400 sets of 65,535 glyphs are refused");
    }

    /// Harfrust walks a format 2 range glyph by glyph, so the budget counts a range's glyphs, not
    /// the record: one set of 65,535 records that each span 512 glyphs is 33 million entries.
    #[test]
    fn a_font_whose_mark_set_ranges_overlap_is_counted_by_their_glyphs() {
        use crate::{FileFontInfo, FileGlyph, build_file_font};
        use kurbo::Shape;
        let info = FileFontInfo { family: "Mark Set Ranges Regression".into(), style: "Regular".into(), ..Default::default() };
        let glyph = FileGlyph { ch: 'A', outline: kurbo::Rect::new(0.0, 0.0, 500.0, 700.0).to_path(0.1), advance: 600.0 };
        let font = build_file_font(&info, &[glyph]).unwrap();
        let ranges = with_mark_sets(&font, 1, &range_coverage());
        assert!(ranges.len() < 1 << 20, "the font itself stays small");
        assert!(!mark_sets_within_budget(&skrifa::FontRef::new(&ranges).unwrap()), "one set of 65,535 overlapping ranges is refused");
    }
}
