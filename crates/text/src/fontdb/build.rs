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
        family_names: face.family_names.clone(),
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
    f.real_path.clone_from(&face.real_path);
    // Programs run at one location, so only their absence holds for the new one.
    f.programs = face.programs.get().filter(|p| !p.are_needed()).cloned().map(Into::into).unwrap_or_default();
    Some(f)
}

/// The face `index` of the font `bytes`, styled as `spec`, read from the file `path` when known. Its
/// [`FontFace::file_stamp`] is `None`: a caller that read the bytes from `path` sets the stamp it
/// took before reading them.
pub(super) fn make_face(bytes: FontBytes, index: u32, spec: FaceStyle, path: Option<std::path::PathBuf>) -> Option<FontFace> {
    let data = bytes.as_slice();
    let f = skrifa::FontRef::from_index(data, index).ok()?;
    let FaceStyle { family, family_names, style, keys, variations, weight, italic, traits } = spec;
    let version = name(&f, &[StringId::VERSION_STRING]).unwrap_or_default();
    // A named instance: outlines, metrics and advances at its axis settings.
    let location = if variations.is_empty() { Location::default() } else { f.axes().location(variations.iter().map(|(t, v)| (Tag::new(t), *v))) };
    let m = f.metrics(Size::unscaled(), &location);
    let a = f.attributes();
    let sorted_kern = super::kern_order::for_shaping(&bytes, &f);
    let hb = harfrust::FontRef::from_index(sorted_kern.as_ref().map_or(data, |copy| copy.data()), index).ok()?;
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
        family_names,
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
        sorted_kern,
        path,
        file_stamp: None,
        real_path: None,
        programs: std::sync::OnceLock::new(),
        partial: false,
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

/// The words of a style name that give its weight, normalized ([`norm`]): a longer word before the
/// one it holds.
pub(super) const WEIGHT_WORDS: &[(&str, f32)] = &[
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

/// The weight a part of a style name numbers it with: 600 for `W6`, at least 100.
pub(super) fn numbered_weight(part: &str) -> Option<f32> {
    match part.as_bytes() {
        [b'W' | b'w', d @ b'0'..=b'9'] => Some((f32::from(d - b'0') * 100.0).max(100.0)),
        _ => None,
    }
}

/// Weight implied by a style name (400 = regular). Japanese faces number their weights W0–W9
/// (Hiragino, Morisawa…), W6 weighing 600 as its weight class does (#2873).
pub fn style_weight(style: &str) -> f32 {
    if let Some(w) = style.split(|c: char| !c.is_ascii_alphanumeric()).find_map(numbered_weight) {
        return w;
    }
    let s = norm(style);
    WEIGHT_WORDS.iter().find(|(k, _)| s.contains(k)).map(|(_, w)| *w).unwrap_or(400.0)
}

/// Style name for a CSS weight (rounded to the nearest hundred) and slant.
pub fn css_style_name(weight: u16, italic: bool) -> String {
    const NAMES: [&str; 9] = ["Thin", "ExtraLight", "Light", "Regular", "Medium", "SemiBold", "Bold", "ExtraBold", "Black"];
    let name = NAMES.get((weight.clamp(100, 900) as usize + 50) / 100 - 1).copied().unwrap_or("Regular");
    match (name, italic) {
        ("Regular", true) => "Italic".into(),
        (n, true) => format!("{n} Italic"),
        (n, false) => n.into(),
    }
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

/// Whether `style` asks for a family's regular face: no style, Regular, or a name a family gives
/// that face instead (DejaVu Sans calls it Book; others Roman or Normal).
pub(super) fn is_regular_style(style: &str) -> bool {
    matches!(norm(style).as_str(), "" | "regular" | "book" | "roman" | "normal")
}

/// Whether a face named `face` is the style `asked`: the same name once normalized, or, for no
/// style or Regular, a regular face's other name ([`is_regular_style`]: Book). Only that way round:
/// a family can have a Book face apart from its Regular, so Book asked of a family without one is
/// a substitute.
pub(super) fn answers_style(face: &str, asked: &str) -> bool {
    let asked = norm(asked);
    norm(face) == asked || (matches!(asked.as_str(), "" | "regular") && is_regular_style(face))
}

/// A loaded face's width in percent of normal, as the font catalog measures a cataloged face's: a
/// named instance's `wdth` setting, else the face's OS/2 width class, else the width its style
/// name implies.
pub(super) fn face_width(face: &FontFace) -> f32 {
    use craft::font_catalog::style_width;
    if !face.variations.is_empty() {
        return face.variations.iter().find(|(t, _)| t == b"wdth").map_or_else(|| style_width(&face.style), |(_, w)| w.clamp(25.0, 400.0));
    }
    const PERCENT: [f32; 9] = [50.0, 62.5, 75.0, 87.5, 100.0, 112.5, 125.0, 150.0, 200.0];
    usize::from(face.traits.likeness.width).checked_sub(1).and_then(|i| PERCENT.get(i).copied()).unwrap_or_else(|| style_width(&face.style))
}

/// A style asked of a family that has no face of that name, to rank the family's faces by
/// ([`StyleAsked::rank`]).
pub(super) struct StyleAsked<'a> {
    style: &'a str,
    weight: f32,
    italic: bool,
    width: f32,
    regular: bool,
}

/// How far a face is from a [`StyleAsked`]; the lower, the nearer ([`rank_order`]).
pub(super) type StyleRank = (bool, f32, f32, bool);

impl<'a> StyleAsked<'a> {
    pub(super) fn new(style: &'a str) -> Self {
        Self {
            style,
            weight: style_weight(style),
            italic: style_italic(style),
            width: craft::font_catalog::style_width(style),
            regular: is_regular_style(style),
        }
    }

    /// How far a face of width `width` (percent of normal), `weight` and slant `italic`, named
    /// `name`, is from the style. A regular face is asked for by slant first, then width, so an
    /// italic doesn't stand in for an upright face and a condensed face doesn't stand in for the
    /// family's face of normal width whatever its weight; other styles by [`weight_distance`]
    /// (which weighs slant too) first, width breaking ties. Last, a face named for the style
    /// ([`answers_style`]: Book for Regular) before one that isn't.
    pub(super) fn rank(&self, width: f32, weight: f32, italic: bool, name: &str) -> StyleRank {
        let slant = self.regular && italic != self.italic;
        let (width, weight) = ((width - self.width).abs(), weight_distance(weight, italic, self.weight, self.italic));
        let (first, second) = if self.regular { (width, weight) } else { (weight, width) };
        (slant, first, second, !answers_style(name, self.style))
    }

    /// [`Self::rank`] for a loaded face.
    pub(super) fn face_rank(&self, face: &FontFace) -> StyleRank {
        self.rank(face_width(face), face.weight, face.italic, &face.style)
    }
}

/// The order of two [`StyleRank`]s, the nearer first.
pub(super) fn rank_order(a: &StyleRank, b: &StyleRank) -> std::cmp::Ordering {
    a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.total_cmp(&b.2)).then(a.3.cmp(&b.3))
}
