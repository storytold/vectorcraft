use super::{
    Affine, Arc, BezPath, ClipPath, Context, Device, Glyph, GlyphDrawMode, HashMap, HashSet, Image, Page, PathDrawMode, PathEl, Rect, Shape, SoftMask,
};

/// How many paths the interpreter draws on `page` (each fill and each stroke), leaving out those
/// of soft masks, pattern cells and type 3 glyphs, which [`Builder`] reads nested. `None` when the
/// interpreter fails.
pub(super) fn drawn_paths<'a>(page: &'a Page<'a>, mut ctx: Context<'a>) -> Option<usize> {
    struct Count(usize);
    impl<'a> Device<'a> for Count {
        fn set_soft_mask(&mut self, _: Option<SoftMask<'a>>) {}
        fn set_blend_mode(&mut self, _: craft::pdf::interpret::BlendMode) {}
        // As `Builder::draw_path` takes them: each fill and each stroke.
        fn draw_path(&mut self, _: &BezPath, _: Affine, _: &craft::pdf::interpret::Paint<'a>, _: &PathDrawMode) {
            self.0 += 1;
        }
        fn push_clip_path(&mut self, _: &ClipPath) {}
        fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: craft::pdf::interpret::BlendMode) {}
        fn draw_glyph(&mut self, _: &Glyph<'a>, _: Affine, _: Affine, _: &craft::pdf::interpret::Paint<'a>, _: &GlyphDrawMode) {}
        fn draw_image(&mut self, _: Image<'a, '_>, _: Affine) {}
        fn pop_clip_path(&mut self) {}
        fn pop_transparency_group(&mut self) {}
    }
    let mut count = Count(0);
    craft::pdf::interpret_page(page, &mut ctx, &mut count).ok()?;
    Some(count.0)
}

/// The characters of a CID-keyed CFF font embedded without a ToUnicode map (as macOS writes
/// Hiragino): each glyph's CID from the font's charset, then Adobe's CID → Unicode table of its
/// character collection (Japan1, GB1, CNS1, Korea1).
pub(crate) struct CidText {
    /// CID of each glyph.
    cids: Vec<u16>,
    table: craft::pdf::interpret::hayro_cmap::CMap,
}

impl CidText {
    pub(crate) fn of(data: &[u8]) -> Option<Self> {
        // An embedded CFF of a few CJK glyphs is kilobytes; whole fonts are some megabytes.
        if data.len() > 64 << 20 {
            return None;
        }
        use craft::pdf::interpret::hayro_cmap::{CMap, CMapName, load_embedded};
        use skrifa::raw::ps::cff::{CffFontRef, dict, v1::Cff};
        use skrifa::raw::{FontData, FontRead};
        let cff = Cff::read(FontData::new(data)).ok()?;
        let top = cff.top_dicts().get(0)?;
        let ordering = dict::entries(top, None).filter_map(Result::ok).find_map(|e| match e {
            dict::Entry::Ros { ordering, .. } => Some(ordering),
            _ => None,
        })?;
        let name = match cff.string(ordering)? {
            b"Japan1" => CMapName::AdobeJapan1Ucs2,
            b"GB1" => CMapName::AdobeGb1Ucs2,
            b"CNS1" => CMapName::AdobeCns1Ucs2,
            b"Korea1" => CMapName::AdobeKorea1Ucs2,
            _ => return None,
        };
        let table = CMap::parse(load_embedded(name)?, load_embedded)?;
        let charset = CffFontRef::new(data, 0, None).ok()?.charset()?;
        let cids = (0..charset.num_glyphs().min(65_536)).map(|g| charset.string_id(skrifa::GlyphId::new(g)).map_or(0, |s| s.to_u16())).collect();
        Some(Self { cids, table })
    }

    pub(super) fn unicode(&self, glyph: u32) -> Option<craft::pdf::interpret::hayro_cmap::BfString> {
        let cid = *self.cids.get(glyph as usize)?;
        self.table.lookup_bf_string(u32::from(cid))
    }
}

/// A ToUnicode value that names no character: U+FFFD alone (#708).
pub(crate) fn replacement(u: &craft::pdf::interpret::hayro_cmap::BfString) -> bool {
    use craft::pdf::interpret::hayro_cmap::BfString;
    match u {
        BfString::Char(c) => *c == char::REPLACEMENT_CHARACTER,
        BfString::String(s) => !s.is_empty() && s.chars().all(|c| c == char::REPLACEMENT_CHARACTER),
    }
}

/// The character of each glyph of an embedded TrueType or OpenType font program, from its own
/// `cmap` (the first character mapped to each glyph); `None` for a bare CFF or a font without one.
pub(crate) fn font_chars(data: &[u8]) -> Option<HashMap<u32, char>> {
    use skrifa::MetadataProvider;
    // As for CidText: whole fonts are some megabytes.
    if data.len() > 64 << 20 {
        return None;
    }
    let font = skrifa::FontRef::new(data).ok()?;
    let mut chars = HashMap::new();
    for (c, g) in font.charmap().mappings() {
        if let Some(c) = char::from_u32(c).filter(|c| !c.is_control()) {
            chars.entry(g.to_u32()).or_insert(c);
        }
    }
    (!chars.is_empty()).then_some(chars)
}

/// The ideographs of the Kangxi radicals U+2F00–U+2FD5 (their NFKC forms): the CID → Unicode
/// tables of some PDFs map 龍 to the radical ⿓, which looks the same but isn't the character.
const KANGXI: &str = "一丨丶丿乙亅二亠人儿入八冂冖冫几凵刀力勹匕匚匸十卜卩厂厶又口囗土士夂夊夕大女子宀寸小尢尸屮山巛工己巾干幺广廴廾弋弓彐彡彳心戈戶手支攴文斗斤方无日曰月木欠止歹殳毋比毛氏气水火爪父爻爿片牙牛犬玄玉瓜瓦甘生用田疋疒癶白皮皿目矛矢石示禸禾穴立竹米糸缶网羊羽老而耒耳聿肉臣自至臼舌舛舟艮色艸虍虫血行衣襾見角言谷豆豕豸貝赤走足身車辛辰辵邑酉釆里金長門阜隶隹雨靑非面革韋韭音頁風飛食首香馬骨高髟鬥鬯鬲鬼魚鳥鹵鹿麥麻黃黍黑黹黽鼎鼓鼠鼻齊齒龍龜龠";

/// How far the PDF's glyph for `c` is from the installed `face`'s glyph for it: the
/// largest difference between their boxes, in thousandths of an em. A letter that joins others is
/// compared in each of its forms, and the closest counts. `None` when they are clearly
/// different glyphs (or the face lacks the character). Two blank glyphs match, but give no evidence
/// of the style.
fn glyph_deviation(face: &vectorcraft_text::FontFace, c: char, embedded: &BezPath) -> Option<f64> {
    vectorcraft_text::letter_forms(face, c).into_iter().filter_map(|gid| form_deviation(face, gid, embedded)).min_by(f64::total_cmp)
}

/// [`glyph_deviation`] of the outline `embedded` from glyph `gid` of `face`.
fn form_deviation(face: &vectorcraft_text::FontFace, gid: u32, embedded: &BezPath) -> Option<f64> {
    let installed = vectorcraft_text::FontDb::global().outline(face, gid);
    match (embedded.elements().is_empty(), installed.elements().is_empty()) {
        (true, true) => Some(0.0),
        (false, false) => {
            let e = embedded.bounding_box();
            let k = 1000.0 / face.units_per_em();
            // Installed outlines are y-down; the PDF's glyph space is y-up.
            let i = installed.bounding_box();
            let i = Rect::new(i.x0 * k, -i.y1 * k, i.x1 * k, -i.y0 * k);
            let off = [(e.x0, i.x0), (e.x1, i.x1), (e.y0, i.y0), (e.y1, i.y1)].iter().fold(0.0f64, |m, (a, b)| m.max((a - b).abs()));
            (off <= 100.0).then_some(off)
        }
        _ => None,
    }
}

/// How far a glyph may be from the named style's (thousandths of an em) and still be that style's:
/// another version of a font redraws letters a little, and one letter's box barely tells styles
/// apart.
const OWN_STYLE_TOLERANCE: f64 = 5.0;

/// How close another style's glyph must be to count as the very glyph the file draws.
const EXACT_GLYPH: f64 = 0.5;

/// The face to take, each given with its [`glyph_deviation`]: the closest of the named face (`own`)
/// and the other `versions` of its style. One of the other `styles` wins only if it is closer and
/// either that face is beyond [`OWN_STYLE_TOLERANCE`] or the style's glyph is exact.
fn closest_face<T>(own: Option<(f64, T)>, versions: impl Iterator<Item = (f64, T)>, styles: impl Iterator<Item = (f64, T)>) -> Option<T> {
    let named = versions.fold(own, nearer_face);
    let other = styles.fold(None, nearer_face);
    match (named, other) {
        (Some((n, f)), Some((o, g))) => Some(if o < n && (n > OWN_STYLE_TOLERANCE || o <= EXACT_GLYPH) { g } else { f }),
        (named, other) => named.or(other).map(|(_, f)| f),
    }
}

/// The face with the smaller deviation, keeping the earlier face on a tie.
pub(super) fn nearer_face<T>(best: Option<(f64, T)>, next: (f64, T)) -> Option<(f64, T)> {
    if best.as_ref().is_none_or(|(off, _)| next.0 < *off) { Some(next) } else { best }
}

/// How many glyphs of a font that [tell no style](FaceMatch::Unsure) are compared before the font takes the
/// face nearest to any of them.
pub(super) const MAX_UNSURE_GLYPHS: usize = 8;

/// What the glyphs of an embedded font have told so far of the installed face it is, until one of them tells it.
#[derive(Default)]
pub(super) struct Undecided {
    /// How many glyphs that [tell no style](FaceMatch::Unsure) were compared.
    pub(super) unsure: usize,
    /// The face nearest to one of those glyphs, with [how far](glyph_deviation) it is from it.
    pub(super) nearest: Option<(f64, Arc<vectorcraft_text::FontFace>)>,
    /// The installed versions of one style that draw the glyphs so far, without those that none of them draws.
    /// The type takes the first one. Empty until a glyph is drawn by one.
    pub(super) versions: Vec<Arc<vectorcraft_text::FontFace>>,
    /// The glyphs that were compared with the versions.
    pub(super) compared: HashSet<u32>,
    /// Whether a character [told](matching_face) that the font is in the style of those versions. Ligatures and
    /// the forms of vertical type leave open whether it is in another style of the family.
    pub(super) style_told: bool,
}

/// What a glyph tells of the face its font is ([`matching_face`]).
pub(super) enum FaceMatch {
    /// It is this one.
    Face(Arc<vectorcraft_text::FontFace>),
    /// The glyph matches a blank form, which gives no evidence of the style.
    Blank,
    /// The glyph is a form of a joining letter that no style draws just so, such as one the font has for a
    /// pair of letters. The next glyph may tell. The nearest face, and [how far](glyph_deviation) it is.
    Unsure(f64, Arc<vectorcraft_text::FontFace>),
    /// No style of the family has that glyph, so the font isn't the installed one.
    Unlike,
}

/// The other installed versions of the family and style of `face` (a font library keeps old ones).
pub(super) fn other_versions(face: &Arc<vectorcraft_text::FontFace>) -> impl Iterator<Item = Arc<vectorcraft_text::FontFace>> {
    let db = vectorcraft_text::FontDb::global();
    // Listing the versions loads every file of the family.
    let versions = if db.may_have_versions(face) { db.versions(face) } else { vec![] };
    versions.into_iter().skip(1).take(16).filter(move |version| !db.is_document_face(version.id()))
}

/// The face of `face`'s family that draws the PDF glyph for `c`: `face` itself (or another version
/// of it), or the style [`closest_face`] prefers (a variable font's named instances, or a family
/// whose PostScript names don't tell its styles apart, draw a character differently in each style).
/// A glyph that a face gives for `c` with its OpenType features (an old style figure, a small
/// capital), which `in_form` tells, is that face's too.
pub(super) fn matching_face(
    face: &Arc<vectorcraft_text::FontFace>,
    c: char,
    embedded: &BezPath,
    in_form: impl Fn(&Arc<vectorcraft_text::FontFace>) -> bool,
) -> FaceMatch {
    let matched = |face| if embedded.elements().is_empty() { FaceMatch::Blank } else { FaceMatch::Face(face) };
    let own = glyph_deviation(face, c, embedded);
    if own == Some(0.0) || in_form(face) {
        return matched(face.clone());
    }
    let db = vectorcraft_text::FontDb::global();
    // Other installed versions of its family and style, then the family's other styles.
    let versions = other_versions(face);
    let styles =
        db.styles(&face.family).into_iter().filter(|s| !s.eq_ignore_ascii_case(&face.style)).take(64).filter_map(|s| db.face(&face.family, &s));
    let measured = |f: Arc<vectorcraft_text::FontFace>| {
        if db.is_document_face(f.id()) {
            return None;
        }
        let off = if in_form(&f) { Some(0.0) } else { glyph_deviation(&f, c, embedded) };
        off.map(|d| (d, f))
    };
    let told = |(off, face)| (off, (off, face));
    let own = own.map(|off| told((off, face.clone())));
    match closest_face(own, versions.filter_map(measured).map(told), styles.filter_map(measured).map(told)) {
        Some((off, face)) if off > OWN_STYLE_TOLERANCE && vectorcraft_text::joins_letters(c) => FaceMatch::Unsure(off, face),
        Some((_, face)) => matched(face),
        None => FaceMatch::Unlike,
    }
}

/// The characters a glyph no mapping names is looked for among (#811): those single-byte fonts
/// encode (ASCII, Latin-1, Latin Extended-A, general punctuation, the euro and trade mark signs,
/// the fi and fl ligatures).
const IDENTIFIABLE: [std::ops::RangeInclusive<u32>; 6] =
    [0x21..=0x7E, 0xA1..=0x17F, 0x2010..=0x2044, 0x20AC..=0x20AC, 0x2122..=0x2122, 0xFB01..=0xFB02];

/// The character whose glyph in installed `face` draws `embedded` (a glyph outline in thousandths
/// of an em, y up): the first of [`IDENTIFIABLE`] with the same outline, point for point. A subset
/// font embedded without a character map still carries the font's own outlines, so a glyph whose
/// subset code names nothing is found this way. `None` when no glyph matches (another version of
/// the font, or a glyph that is no character), and for empty glyphs, which every space draws.
pub(crate) fn identify_glyph(face: &vectorcraft_text::FontFace, embedded: &BezPath) -> Option<char> {
    if embedded.elements().is_empty() {
        return None;
    }
    let k = 1000.0 / face.units_per_em();
    // Installed outlines are y-down in font units.
    let to_pdf = Affine::new([k, 0.0, 0.0, -k, 0.0, 0.0]);
    let db = vectorcraft_text::FontDb::global();
    IDENTIFIABLE.iter().cloned().flatten().filter_map(char::from_u32).find(|c| {
        let gid = face.glyph_for(*c);
        // Within 2/1000 em.
        gid != 0 && same_shape(embedded, &(to_pdf * db.outline(face, gid).as_ref().clone()), 2.0)
    })
}

/// Do outlines `a` and `b` draw the same segments, every point within `reach` (closing commands
/// aside)?
pub(crate) fn same_shape(a: &BezPath, b: &BezPath, reach: f64) -> bool {
    let drawn = |p: &BezPath| p.elements().iter().filter(|e| !matches!(e, PathEl::ClosePath)).copied().collect::<Vec<_>>();
    let (a, b) = (drawn(a), drawn(b));
    let near = |p: kurbo::Point, q: kurbo::Point| (p - q).hypot() <= reach;
    a.len() == b.len()
        && a.iter().zip(&b).all(|(x, y)| match (x, y) {
            (PathEl::MoveTo(p), PathEl::MoveTo(q)) | (PathEl::LineTo(p), PathEl::LineTo(q)) => near(*p, *q),
            (PathEl::QuadTo(p1, p2), PathEl::QuadTo(q1, q2)) => near(*p1, *q1) && near(*p2, *q2),
            (PathEl::CurveTo(p1, p2, p3), PathEl::CurveTo(q1, q2, q3)) => near(*p1, *q1) && near(*p2, *q2) && near(*p3, *q3),
            _ => false,
        })
}

/// The character of glyph `text` when its outline can be compared with an installed font's: a
/// single character, and not CJK punctuation set vertically (its vertical form differs).
pub(super) fn comparable(text: &str, vertical: bool) -> Option<char> {
    let mut chars = text.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else { return None };
    if vertical && matches!(c as u32, 0x2014 | 0x2015 | 0x2025 | 0x2026 | 0x3000..=0x303F | 0x30FC | 0xFE30..=0xFE4F | 0xFF00..=0xFF65) {
        return None;
    }
    Some(c)
}

pub(crate) fn unify_radical(c: char) -> char {
    let i = (c as u32).wrapping_sub(0x2F00);
    if i < 214 { KANGXI.chars().nth(i as usize).unwrap_or(c) } else { c }
}

/// The font a PDF font draws with ([`Builder::font_name`]).
#[derive(Clone)]
pub(super) struct FontInfo {
    pub(super) family: String,
    pub(super) style: String,
    /// The face of its name. Fonts that the PDF carries use only installed faces here.
    pub(super) face: Option<Arc<vectorcraft_text::FontFace>>,
}

#[cfg(test)]
mod tests {
    use super::closest_face;

    fn pick(own: f64, versions: &[(f64, &'static str)], styles: &[(f64, &'static str)]) -> Option<&'static str> {
        closest_face(Some((own, "own")), versions.iter().copied(), styles.iter().copied())
    }

    #[test]
    fn the_named_style_wins_unless_another_clearly_fits_better() {
        // Another version of the font: a slightly closer style doesn't take the text.
        assert_eq!(pick(2.0, &[], &[(1.0, "bold")]), Some("own"));
        // The named style's glyph doesn't fit, or another style draws the very glyph.
        assert_eq!(pick(20.0, &[], &[(8.0, "medium"), (1.0, "bold")]), Some("bold"));
        assert_eq!(pick(4.0, &[], &[(0.0, "bold")]), Some("bold"));
        // The closest installed version of the named style is still taken.
        assert_eq!(pick(3.0, &[(1.0, "old")], &[(0.8, "bold")]), Some("old"));
        assert_eq!(closest_face(None, std::iter::empty(), [(30.0, "bold")].into_iter()), Some("bold"));
    }
}
