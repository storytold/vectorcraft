//! Fonts and type: fonts are found by name (their programs aren't run) and type becomes point
//! type in the app's font of that name, sized and turned as the font matrix and the current
//! transform say.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::ops::Range;
use std::rc::Rc;
use std::str::Chars;

use std::sync::Arc;
use vectorcraft_color::Paint;

use craft_geom::{Affine, Point, Rect, Vec2};
use vectorcraft_doc::clipnest::Clip;
use vectorcraft_doc::{CharStyle, Node, NodeId, NodeKind, TextObject};
use vectorcraft_text::{FileFontInfo, FileGlyph, TextLayout};

use super::cid::{Base, Known, Unsure, extends_unicode};
use super::graphics::{ColorCounts, GState, MAX_APART, ends_key, paint_bytes};
use super::interp::{Interp, matrix_obj, matrix_of};
use super::obj::{Dict, DictRef, Key, Live, Obj, Op, PsError, Res, ps_err};
use super::predefined_cmap::Decoded;
use super::type1::Embedded;
use super::typed::{Typed, code_groups, mark_codes};

/// The font a program uses before it sets one.
const DEFAULT_FONT: &str = "Helvetica";

/// A word of a style as PostScript names abbreviate it (`AkzidenzGroteskPro-BoldCnIt`), in full.
fn style_word(w: &str) -> String {
    match w {
        "Lt" => "Light",
        "Md" | "Med" => "Medium",
        "Bd" => "Bold",
        "XBd" => "Extra Bold",
        "Blk" => "Black",
        "Hv" => "Heavy",
        "Th" => "Thin",
        "Rg" => "Regular",
        "Sb" | "Smbd" => "Semibold",
        "Cn" | "Cond" => "Condensed",
        "Ext" | "Ex" => "Extended",
        "It" => "Italic",
        "Obl" => "Oblique",
        w => w,
    }
    .to_string()
}

/// Longest font name read: that of a PostScript name (PLRM 3rd ed., appendix B, "name").
pub(super) const MAX_FONT_NAME: usize = 127;

/// The font name `name` gives; `None` when it is longer than a PostScript name with a subset tag
/// (`ABCDEF+`). A file can give a string of megabytes, every show copies the name, and each run of
/// type keeps it.
pub(super) fn font_name(name: &Obj) -> Option<Rc<str>> {
    if name.text_len() > MAX_FONT_NAME + "ABCDEF+".len() {
        return None;
    }
    name.text()
}

/// A font's PostScript name without a subset prefix (`ABCDEF+`).
pub(super) fn without_subset_tag(name: &str) -> &str {
    match name.split_once('+') {
        Some((prefix, rest)) if prefix.len() == 6 && prefix.bytes().all(|b| b.is_ascii_uppercase()) => rest,
        _ => name,
    }
}

/// A font's PostScript name without a subset prefix (`ABCDEF+`) or the `*1` of a re-encoded copy
/// (`ABCDEF+RollerBabyBV*1` is `RollerBabyBV`).
pub(super) fn bare_name(name: &str) -> &str {
    let name = without_subset_tag(name);
    match name.rsplit_once('*') {
        Some((base, n)) if !base.is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => base,
        _ => name,
    }
}

/// The font of type that a text document's font record names: by `name`, its PostScript name, and
/// `version`, the version string (name ID 5) the record keeps, if any; `widths`, the widths the
/// file's page gives the font's characters, if it has them ([`postscript_face`]). An installed face
/// of that name gives its font ([`named_font`]). Without one, [`fallback_font`] supplies the family,
/// style and the chosen face's version. → (family, style, version).
pub(crate) fn document_font(name: &str, version: Option<&str>, widths: Option<&vectorcraft_pdf::FontWidths>) -> (String, String, Option<String>) {
    let (family, style, version, _) = document_font_kept(name, version, widths);
    (family, style, version)
}

/// [`document_font`], and the PostScript name type keeps when no installed
/// face has `name` and the family and style split from it are another installed font's or don't
/// give the name back ([`fallback_font`]). →
/// (family, style, version, PostScript name).
pub fn document_font_kept(
    name: &str,
    version: Option<&str>,
    widths: Option<&vectorcraft_pdf::FontWidths>,
) -> (String, String, Option<String>, Option<String>) {
    document_font_with_fallback(name, version, widths, name)
}

/// Resolves the full PostScript name and uses `fallback_name` when no installed face has it.
pub(super) fn document_font_with_fallback(
    name: &str,
    version: Option<&str>,
    widths: Option<&vectorcraft_pdf::FontWidths>,
    fallback_name: &str,
) -> (String, String, Option<String>, Option<String>) {
    match named_font(name, version, widths) {
        Some((family, style, version)) => (family, style, version, None),
        None => fallback_font(fallback_name),
    }
}

/// The bare PostScript name type keeps when the chosen fallback has no matching alias.
fn kept_postscript(name: &str, face: &vectorcraft_text::FontFace) -> Option<String> {
    (!name.is_empty() && !face.postscript_names().iter().any(|alias| alias.eq_ignore_ascii_case(name))).then(|| name.to_string())
}

/// The font of type set in the installed face of PostScript name `name` (a subset prefix and a
/// re-encoded copy's `*1` aside) in `version`, or that sets the characters at `widths`
/// ([`postscript_face`]): that face's own family and style, and its version when the family and
/// style alone resolve to another installed copy of the font. A library can keep two copies under
/// one family and style that differ in their PostScript names or their versions, and draw the same
/// text at different widths. → (family, style, version); `None` when no installed face has the name.
fn named_font(name: &str, version: Option<&str>, widths: Option<&vectorcraft_pdf::FontWidths>) -> Option<(String, String, Option<String>)> {
    let face = postscript_face(bare_name(name), version, widths)?;
    Some(font_family_style_version(&face))
}

fn font_family_style_version(face: &vectorcraft_text::FontFace) -> (String, String, Option<String>) {
    // As the PDF import names a version: only one that the family and style don't resolve to.
    let default = vectorcraft_text::FontDb::global().face(&face.family, &face.style);
    let version = default.filter(|d| d.version != face.version).map(|_| face.version.clone());
    (face.family.clone(), face.style.clone(), version)
}

/// How far an installed face's advance may be from the width a page gives a character, in
/// thousandths of an em, for the face to set it at that width: files write widths rounded.
const PAGE_WIDTH_SLACK: f64 = 1.0;

/// The most characters of a page's font [`sets_page_widths`] compares.
const MAX_WIDTHS_COMPARED: usize = 512;

/// Does installed `face` set the characters of `widths` (a page's, [`vectorcraft_pdf::FontWidths`])
/// at their widths, each within [`PAGE_WIDTH_SLACK`]? The first [`MAX_WIDTHS_COMPARED`] characters
/// in code-point order are compared; a character the face has no glyph for isn't set at its width.
fn sets_page_widths(face: &vectorcraft_text::FontFace, widths: &vectorcraft_pdf::FontWidths) -> bool {
    let k = 1000.0 / face.units_per_em();
    widths.iter().take(MAX_WIDTHS_COMPARED).all(|(c, w)| {
        let gid = face.glyph_for(*c);
        gid != 0 && (face.advance(gid) * k - f64::from(*w)).abs() <= PAGE_WIDTH_SLACK
    })
}

/// The start of the note on installed fonts that set the file's type at other widths than its pages
/// do, before ": " and their names.
const OTHER_WIDTHS_NOTE: &str =
    "type in these fonts can be longer or shorter than on the file's page, as the installed fonts set its characters at other widths";
/// Most fonts that note names.
const MAX_OTHER_WIDTHS: usize = 64;
/// The share of the type's width on the page by which an installed font's characters can differ from
/// it, all together, before the note names the font.
const OTHER_WIDTHS_SHARE: f64 = 0.01;

/// The note on the installed fonts that the horizontal type of `d`
/// ([`vectorcraft_text::for_each_text`]) is set in, available as named, whose characters' widths
/// differ from those `page`, the file's pages, gives the font of the same PostScript name: by more
/// than 1% of the type's width on the page, adding up every character's difference over 1/1000 em.
/// `None` when no font's do. Type drawn in other glyphs than its characters' own (capitals, small
/// capitals, OpenType features, a variable font's settings) isn't compared, nor are characters the
/// font has no glyph for or the pages give no width.
pub fn page_widths_note(d: &vectorcraft_doc::Document, page: &vectorcraft_pdf::PageWidths) -> Option<String> {
    /// An installed font, the widths the pages give its characters, and the sums over its type.
    struct Compared {
        name: String,
        face: Arc<vectorcraft_text::FontFace>,
        widths: Arc<vectorcraft_pdf::FontWidths>,
        on_page: f64,
        apart: f64,
    }
    let db = vectorcraft_text::FontDb::global();
    let mut fonts: Vec<Compared> = vec![];
    // Each font type names, looked up once: where it is in `fonts`, when the pages have its widths.
    let mut known: std::collections::HashMap<(String, String, Option<String>), Option<usize>> = Default::default();
    vectorcraft_text::for_each_text(d, |t| {
        if t.vertical {
            return;
        }
        let Some(scale) = t.style_scale() else { return };
        let carried = db.file_faces(t);
        for (i, run) in t.runs.iter().enumerate() {
            let s = &run.style;
            let weight = s.size * s.position.scale_shift(s.size).0 * (s.h_scale / 100.0) * scale.points * scale.horizontal;
            if !weight.is_finite() || weight <= 0.0 {
                continue;
            }
            let own_glyphs = !s.all_caps && s.small_caps.is_none() && s.features.is_empty() && s.font_axes.is_empty();
            if run.text.is_empty() || run.inline.is_some() || !own_glyphs || carried.get(i).is_some_and(Option::is_some) {
                continue;
            }
            let font = *known.entry((s.font_family.clone(), s.font_style.clone(), s.font_version.clone())).or_insert_with(|| {
                let (face, found) = db.resolve(&s.font_family, &s.font_style)?;
                if found != vectorcraft_text::FontMatch::Exact {
                    return None;
                }
                let face = match &s.font_version {
                    Some(version) => db.face_version(&s.font_family, &s.font_style, Some(version))?,
                    None => face,
                };
                let widths = page.widths(&face.postscript_name())?.clone();
                fonts.push(Compared { name: format!("{} {}", s.font_family, s.font_style), face, widths, on_page: 0.0, apart: 0.0 });
                Some(fonts.len() - 1)
            });
            let Some(font) = font.and_then(|i| fonts.get_mut(i)) else { continue };
            let k = 1000.0 / font.face.units_per_em();
            for c in run.text.chars() {
                let (Some(width), gid) = (font.widths.get(&c), font.face.glyph_for(c)) else { continue };
                if gid == 0 {
                    continue;
                }
                let width = f64::from(*width);
                let apart = (font.face.advance(gid) * k - width).abs();
                font.on_page += width * weight;
                font.apart += if apart > PAGE_WIDTH_SLACK { apart * weight } else { 0.0 };
            }
        }
    });
    let mut names: Vec<String> = vec![];
    for f in fonts.into_iter().filter(|f| f.apart > OTHER_WIDTHS_SHARE * f.on_page) {
        if names.len() < MAX_OTHER_WIDTHS && !names.contains(&f.name) {
            names.push(f.name);
        }
    }
    (!names.is_empty()).then(|| format!("{OTHER_WIDTHS_NOTE}: {}", names.join(", ")))
}

/// The installed face for PostScript name `name` (without a subset prefix). The initial lookup's
/// face wins if its primary PostScript name matches exactly and it matches what is supplied of
/// `version` and the page's `widths`. With neither, the name suffices. Otherwise, among [`FontDb::postscript_faces`], prefer faces with any exact PostScript name
/// match, then faces with any match ignoring ASCII case. If neither group exists, a name that
/// differs in punctuation is another font (`Machine-Bold` isn't the face named `MachineBold`):
/// admit only faces that match `version` or match nonempty page `widths` ([`sets_page_widths`],
/// which compares up to 512 characters). In the selected group, take the first face in `version`
/// if available. A later face of that version can replace it if it alone matches `widths` and the
/// candidate search is complete and its family, style, and version resolve to that face
/// ([`only_on_page`]). When no version is supplied, take the first face matching `widths`.
/// If neither rule picks a face, take the first face in the group.
/// Returns `None` if no face qualifies.
///
/// [`FontDb::postscript_faces`]: vectorcraft_text::FontDb::postscript_faces
pub fn postscript_face(name: &str, version: Option<&str>, widths: Option<&vectorcraft_pdf::FontWidths>) -> Option<Arc<vectorcraft_text::FontFace>> {
    postscript_face_in(vectorcraft_text::FontDb::global(), name, version, widths)
}

/// [`postscript_face`] among the fonts of `db`.
pub(super) fn postscript_face_in(
    db: &vectorcraft_text::FontDb,
    name: &str,
    version: Option<&str>,
    widths: Option<&vectorcraft_pdf::FontWidths>,
) -> Option<Arc<vectorcraft_text::FontFace>> {
    let found = db.find_postscript(name)?;
    let page = widths.filter(|w| !w.is_empty());
    let on_page = |f: &vectorcraft_text::FontFace| page.is_none_or(|w| sets_page_widths(f, w));
    if found.postscript_name() == name && version.is_none_or(|v| v == found.version) && on_page(&found) {
        return Some(found);
    }
    let candidates = db.postscript_candidates(name);
    let faces = candidates.faces();
    let named: Vec<_> = faces.iter().filter(|f| f.postscript_names().iter().any(|n| n == name)).cloned().collect();
    let in_case: Vec<_> = faces.iter().filter(|f| f.postscript_names().iter().any(|n| n.eq_ignore_ascii_case(name))).cloned().collect();
    let pool = if !named.is_empty() {
        named
    } else if !in_case.is_empty() {
        in_case
    } else {
        let same_font = |f: &vectorcraft_text::FontFace| version.is_some_and(|v| v == f.version) || page.is_some_and(|w| sets_page_widths(f, w));
        let confirmed: Vec<_> = faces.iter().filter(|f| same_font(f)).cloned().collect();
        if confirmed.is_empty() {
            return None;
        }
        confirmed
    };
    let chosen = match version {
        Some(version) => {
            let in_version: Vec<_> = pool.iter().filter(|f| f.version == version).collect();
            page.and_then(|w| only_on_page(db, &in_version, w, || candidates.is_complete(db))).or_else(|| in_version.first().copied().cloned())
        }
        None => pool.iter().find(|f| on_page(f)).cloned(),
    };
    chosen.or_else(|| pool.into_iter().next())
}

/// The only one of `faces` that sets the characters at the page's `widths` ([`sets_page_widths`]).
/// Returns a later face only when its family, style, and version resolve to that face in `db`
/// and the search is `complete` ([`vectorcraft_text::PostscriptCandidates::is_complete`]).
fn only_on_page(
    db: &vectorcraft_text::FontDb,
    faces: &[&Arc<vectorcraft_text::FontFace>],
    widths: &vectorcraft_pdf::FontWidths,
    complete: impl FnOnce() -> bool,
) -> Option<Arc<vectorcraft_text::FontFace>> {
    let (first, others) = faces.split_first()?;
    let mut fitting = others.iter().filter(|f| sets_page_widths(f, widths));
    let only = fitting.next()?;
    if fitting.next().is_some() || sets_page_widths(first, widths) {
        return None;
    }
    let resolved = db.face_version(&only.family, &only.style, Some(&only.version))?;
    (resolved.id() == only.id() && complete()).then(|| Arc::clone(only))
}

/// A font's family and style from its PostScript name, without a subset prefix (`ABCDEF+`) or the
/// `*1` of a re-encoded copy (`ABCDEF+RollerBabyBV*1`). A matching installed or bundled face
/// gives its own family and style, ignoring case and punctuation in the lookup (a family can hold
/// hyphens: `rounded-x-mplus-1c-black` is Rounded-X M+ 1c, black). Otherwise, the name is split
/// into family and style ([`split_name`]).
pub fn family_style(name: &str) -> (String, String) {
    let name = bare_name(name);
    if let Some(face) = vectorcraft_text::FontDb::global().find_postscript(name) {
        return (face.family.clone(), face.style.clone());
    }
    split_name(name)
}

/// Splits the bare PostScript name into family and style, before its first part that names a style
/// ([`vectorcraft_pdf::style_split`]), as a family can hold hyphens: `Helvetica-BoldOblique` gives
/// `Helvetica` and `Bold Oblique`, `TimesNewRomanPS-BoldMT` gives `Times New Roman` and `Bold`, and
/// `28-Days-Later-Regular` gives `28 Days Later` and `Regular`. A name with no such part splits at
/// its hyphen when it has just one (`MyriadPro-BoldCond`); otherwise the whole name is the family,
/// in Regular (`Black-Ops-One` is Black Ops One). The family's hyphens become spaces.
pub(super) fn split_name(name: &str) -> (String, String) {
    let one_hyphen = || name.find('-').filter(|_| name.matches('-').count() == 1);
    let (family, style) = match vectorcraft_pdf::style_split(name).or_else(one_hyphen) {
        Some(i) => (name.get(..i).unwrap_or(name), name.get(i + 1..).unwrap_or("")),
        None => (name, ""),
    };
    let trim = |s: &str| -> String {
        let s = ["PSMT", "MT", "PS"].iter().find_map(|suffix| s.strip_suffix(suffix)).unwrap_or(s);
        // Words: a capital after a small letter starts one.
        let mut out = String::with_capacity(s.len() + 4);
        let mut prev_lower = false;
        for ch in s.chars() {
            if ch.is_ascii_uppercase() && prev_lower {
                out.push(' ');
            }
            prev_lower = ch.is_ascii_lowercase();
            out.push(ch);
        }
        out
    };
    let style = match trim(style).as_str() {
        "" | "Roman" | "Regular" | "Book" | "Normal" => "Regular".to_string(),
        s => s.split(' ').map(style_word).collect::<Vec<_>>().join(" "),
    };
    (trim(family).split('-').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" "), style)
}

/// Splits the bare PostScript name into a family and style, using the installed family's spelling
/// when available. If the split does not resolve exactly within that family, the family and style
/// and version of the face whose PostScript name matches ignoring case and punctuation. The type
/// keeps the file's name when it draws in a different face. Otherwise it uses the split name, and
/// the type keeps the file's name when the family and style don't give it back
/// ([`postscript_form`]): `MissingMinchoPS` is split into `Missing Mincho`, Regular.
fn fallback_font(name: &str) -> (String, String, Option<String>, Option<String>) {
    let db = vectorcraft_text::FontDb::global();
    let name = bare_name(name);
    let (family, style) = split_name(name);
    let family = db.find_family(&family).unwrap_or(family);
    if let Some((face, vectorcraft_text::FontMatch::Exact)) = db.resolve(&family, &style)
        && face.family == family
    {
        return (family, style, None, kept_postscript(name, &face));
    }
    if let Some(face) = db.find_postscript(name) {
        let (family, style, version) = font_family_style_version(&face);
        return (family, style, version, kept_postscript(name, &face));
    }
    let kept = (postscript_word(name) && name != postscript_form(&family, &style)).then(|| name.to_string());
    (family, style, None, kept)
}

/// The PostScript name of a font that isn't installed, from its family and style: `Family-Style`,
/// or the family alone for Regular, with their ASCII letters and digits only.
pub fn postscript_form(family: &str, style: &str) -> String {
    let squeeze = |s: &str| -> String { s.chars().filter(|c| c.is_ascii_alphanumeric()).collect() };
    let (family, style) = (squeeze(family), squeeze(style));
    if style.is_empty() || style == "Regular" { family } else { format!("{family}-{style}") }
}

/// Can `name` be a font's PostScript name: 1 to 127 printable ASCII characters other than spaces
/// and PostScript's delimiters?
pub fn postscript_word(name: &str) -> bool {
    (1..=127).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_graphic() && !b"()<>[]{}/%".contains(&b))
}

/// The operations that finding a font by a name of `bytes` bytes counts for its length: none for a
/// PostScript name's.
fn long_name(bytes: usize) -> u64 {
    if bytes > MAX_FONT_NAME { bytes as u64 } else { 0 }
}

impl Interp<'_> {
    pub fn text_op(&mut self, op: Op) -> Res {
        use Op::*;
        match op {
            FindFont => {
                let k = self.pop()?;
                let font = self.find_font(&k)?;
                self.push(Obj::Dict(font))?;
            }
            DefineFont => {
                let font = self.pop_dict()?;
                let k = self.pop()?;
                let key = self.key_of(&k)?.ok_or(PsError::Ps("typecheck", "definefont".into()))?;
                // Kept as the font's name when it has none, and among the fonts when it is new there.
                if !font.borrow().contains_key(&Key::name("FontName")) || !self.fonts.borrow().contains_key(&key) {
                    self.keep_key(&k, &key)?;
                }
                font.borrow_mut().entry(Key::name("FontName")).or_insert_with(|| key.obj());
                self.fonts.borrow_mut().insert(key, Obj::Dict(font.clone()));
                self.push(Obj::Dict(font))?;
            }
            UndefineFont => {
                let k = self.pop()?;
                let k = self.key_of(&k)?.ok_or(PsError::Ps("typecheck", "undefinefont".into()))?;
                self.fonts.borrow_mut().remove(&k);
            }
            ScaleFont | MakeFont => {
                let m = if op == ScaleFont {
                    let s = self.pop_num()?;
                    Affine::scale(s)
                } else {
                    self.pop_matrix()?
                };
                let font = self.pop_dict()?;
                let scaled = self.transformed(&font, m)?;
                self.push(Obj::Dict(scaled))?;
            }
            SetFont => {
                let font = self.pop_dict()?;
                self.g.font = Some(font);
            }
            SelectFont => {
                let m = match self.pop()? {
                    Obj::Array { items, .. } => matrix_of(&items.borrow()).ok_or(PsError::Ps("typecheck", "selectfont".into()))?,
                    o => Affine::scale(o.as_num().ok_or(PsError::Ps("typecheck", "selectfont".into()))?),
                };
                let k = self.pop()?;
                let font = self.find_font(&k)?;
                self.g.font = Some(self.transformed(&font, m)?);
            }
            CurrentFont => {
                let font = match self.g.font.clone() {
                    Some(f) => f,
                    None => self.find_font(&Obj::name(DEFAULT_FONT))?,
                };
                self.push(Obj::Dict(font))?;
            }
            FindResource => {
                let category = self.pop()?;
                let k = self.pop()?;
                if category.is("Font") {
                    let font = self.find_font(&k)?;
                    return self.push(Obj::Dict(font));
                }
                let key = self.key_of(&k)?.ok_or(PsError::Ps("typecheck", "findresource".into()))?;
                let v = self.category(&category)?.borrow().get(&key).cloned();
                self.push(v.ok_or_else(|| PsError::Ps("undefinedresource", k.text().map(|t| t.to_string()).unwrap_or_default()))?)?;
            }
            DefineResource => {
                let category = self.pop()?;
                let v = self.pop()?;
                let k = self.pop()?;
                let key = self.key_of(&k)?.ok_or(PsError::Ps("typecheck", "defineresource".into()))?;
                // A category is defined by its implementation dictionary.
                if category.is("Category") && !matches!(v, Obj::Dict(_)) {
                    return ps_err("typecheck", "defineresource");
                }
                let instances = self.instances(&category)?;
                if !instances.borrow().contains_key(&key) {
                    self.keep_key(&k, &key)?;
                }
                instances.borrow_mut().insert(key, v.clone());
                self.push(v)?;
            }
            UndefineResource => {
                let category = self.pop()?;
                let k = self.pop()?;
                let k = self.key_of(&k)?.ok_or(PsError::Ps("typecheck", "undefineresource".into()))?;
                self.instances(&category)?.borrow_mut().remove(&k);
            }
            ResourceStatus => {
                let category = self.pop()?;
                let k = self.pop()?;
                let k = self.key_of(&k)?.ok_or(PsError::Ps("typecheck", "resourcestatus".into()))?;
                let known = self.instances(&category)?.borrow().contains_key(&k);
                if known {
                    self.push(Obj::Int(1))?;
                    self.push(Obj::Int(0))?;
                }
                self.push(Obj::Bool(known))?;
            }
            ResourceForAll => self.resource_for_all()?,
            Show | AShow | WidthShow | AWidthShow | XShow | YShow | XYShow | KShow => {
                let (s, spacing) = self.show_operands(op)?;
                self.holding_codes(&s, |it| {
                    if let Some(named) = it.named_cid_type(&s)? {
                        return it.show_named_cid(&named, &spacing, Draw::Fill);
                    }
                    if let Some(glyphs) = it.composite_glyphs(&s)? {
                        return it.show_composite(&glyphs, &spacing);
                    }
                    match it.type3_font() {
                        Some(font) => it.show_type3(&font, &s, &spacing),
                        None => it.show_plain(&s, &spacing),
                    }
                })?;
            }
            CShow => {
                let s = self.pop_shown()?;
                let proc = self.pop_proc()?;
                self.holding_codes(&s, |it| it.cshow(&s, &proc))?;
            }
            GlyphShow => self.glyph_show()?,
            StringWidth => {
                let s = self.pop_shown()?;
                let v = self.width_of(&s)?;
                self.push_num(v.x)?;
                self.push_num(v.y)?;
            }
            CharPath => {
                self.pop_bool()?;
                let s = self.pop_shown()?;
                self.char_path(&s)?;
            }
            // A glyph procedure gives its width (`w0x w0y` first).
            SetCacheDevice => {
                let [x, y, ..] = self.nums::<6>()?;
                self.glyph_width = Some([x, y]);
            }
            SetCharWidth => self.glyph_width = Some(self.nums::<2>()?),
            SetCacheDevice2 => {
                let [x, y, ..] = self.nums::<10>()?;
                self.glyph_width = Some([x, y]);
            }
            RootFont => {
                // Inside a `cshow` procedure the composite font, unless the procedure set a font.
                let root = match (&self.cshow, &self.g.font) {
                    (Some(c), Some(f)) if f.same(&c.selected) => Some(c.root.clone()),
                    _ => None,
                };
                let font = match root.or_else(|| self.g.font.clone()) {
                    Some(f) => f,
                    None => self.find_font(&Obj::name(DEFAULT_FONT))?,
                };
                self.push(Obj::Dict(font))?;
            }
            op if op == ComposeFont || Op::PROCSET.contains(&op) => self.cid_op(op)?,
            _ => return ps_err("undefined", op.name()),
        }
        Ok(())
    }

    /// Show a glyph by its PostScript name.
    fn glyph_show(&mut self) -> Res {
        let name = self.pop()?;
        self.spend_bytes(name.text_len())?;
        let name = name.text().unwrap_or_else(|| Rc::from(""));
        if let Some(font) = self.type3_font() {
            let start = self.out.drawn.len();
            let at = self.user_point()?;
            let w = self.type3_glyph(&font, Glyph::Name(name.clone()), at, true)?;
            self.g.cur = Some(self.xf() * (at + w));
            self.group_glyphs(start, &name);
            return Ok(());
        }
        let said = any_text(0, &name);
        self.glyph_shown = Some(name.clone());
        // A named CID font shows these characters without mapping them through the CMap.
        let shown = self.holding_codes(&[0], |it| {
            it.holding_glyph_chars(said.as_deref(), |it| {
                let Some(mut named) = it.named_cid_font()? else { return it.show_glyph(&name, said.as_deref()) };
                if said.is_none() && &*name != ".notdef" {
                    it.user_point()?;
                    it.note_unnamed(&name, false);
                    return Ok(());
                }
                named.codes.push(0, shown_chars(said.as_deref()));
                it.show_named_cid(&named, &Spacing::Plain, Draw::Fill)
            })
        });
        self.glyph_shown = None;
        shown
    }

    /// `f` run with what the show operators hold of string `s` in the current font counted against
    /// the memory budget until `f` returns: the copy of the string, its decoded codes and their
    /// moves, which stay during `cshow` or `kshow`. Reserve one character per byte before decoding.
    /// [`Self::with_named_chars`] accounts for expanded glyph names.
    fn holding_codes<T>(&mut self, s: &[u8], f: impl FnOnce(&mut Self) -> Res<T>) -> Res<T> {
        let composite = self.g.font.as_ref().is_some_and(|font| font_type(&font.borrow()) == Some(0.0));
        let (code, copy) = match self.named_cid_parts() {
            // Over a predefined CMap, with the copy of the composite font ([`Self::named_cid_font`]).
            Some((_, font, ..)) => (DECODED_BYTES, font_bytes(&font)),
            None if composite => (std::mem::size_of::<Mapped>() + DECODED_BYTES, 0),
            None => (0, 0),
        };
        let held = s.len().saturating_mul(1 + SHOWN_BYTES + code).saturating_add(copy);
        self.alloc(held)?;
        let r = f(self);
        self.unalloc(held);
        r
    }

    /// Hold the extra characters of a glyph shown by name.
    fn holding_glyph_chars<T>(&mut self, text: Option<&str>, f: impl FnOnce(&mut Self) -> Res<T>) -> Res<T> {
        let bytes = extra_char_bytes(shown_chars(text).count());
        if bytes == 0 {
            return f(self);
        }
        self.alloc(bytes)?;
        let result = f(self);
        self.unalloc(bytes);
        result
    }

    /// `cshow`: procedure `proc` run for each character of `s`, which it shows or places: it gets
    /// the character's code and width.
    fn cshow(&mut self, s: &[u8], proc: &Obj) -> Res {
        // In a CIDFont only named, a code may be several bytes: the procedure runs once for
        // each code.
        if let Some(named) = self.named_cid_type(s)? {
            let root = self.g.font.clone();
            let before = self.cshow.take();
            let r = self.named_cshow(named, proc, root.clone());
            self.cshow = before;
            self.g.font = root;
            return r;
        }
        // In a composite font the file carries, once for each character it maps.
        if let Some(glyphs) = self.composite_glyphs(s)? {
            let root = self.g.font.clone();
            let before = self.cshow.take();
            let r = self.composite_cshow(&glyphs, proc, root.clone());
            self.cshow = before;
            self.g.font = root;
            return r;
        }
        for &b in s {
            let v = self.width_of(&[b])?;
            self.push(Obj::Int(i64::from(b)))?;
            self.push_num(v.x)?;
            self.push_num(v.y)?;
            if !self.body(proc)? {
                break;
            }
        }
        Ok(())
    }

    /// Count looking glyph name `name` up in an `Encoding` ([`encoding_code`]), which compares it with
    /// up to 256 entries. One too long to name a glyph isn't looked up.
    fn spend_encoding(&mut self, name: &str) -> Res {
        self.spend_bytes(if too_long(name) { 0 } else { 256 * name.len() })
    }

    /// The string operand of an operator that sets or measures type: a copy, counted before it is
    /// made, since a Type 3 glyph's procedure may change the string.
    fn pop_shown(&mut self) -> Res<Vec<u8>> {
        let s = self.pop_str()?;
        self.spend_bytes(s.len())?;
        Ok(s.to_vec())
    }

    /// The string of a show operator and how it spaces its glyphs.
    fn show_operands(&mut self, op: Op) -> Res<(Vec<u8>, Spacing)> {
        use Op::*;
        let num_vec = |[x, y]: [f64; 2]| Vec2::new(x, y);
        if matches!(op, XShow | YShow | XYShow) {
            // A number array (an encoded number string spaces glyphs by their widths).
            let widths = match self.pop()? {
                Obj::Array { items, .. } => {
                    self.spend_items(items.len())?;
                    items.borrow().iter().filter_map(Obj::as_num).collect()
                }
                _ => vec![],
            };
            let s = self.pop_shown()?;
            return Ok((s, Spacing::Widths(widths, op)));
        }
        let s = self.pop_shown()?;
        let spacing = match op {
            AShow => Spacing::Add(num_vec(self.nums()?), None),
            WidthShow => {
                let ch = self.pop_int()?;
                Spacing::Add(Vec2::ZERO, Some((ch, num_vec(self.nums()?))))
            }
            AWidthShow => {
                let a = num_vec(self.nums()?);
                let ch = self.pop_int()?;
                Spacing::Add(a, Some((ch, num_vec(self.nums()?))))
            }
            KShow => Spacing::Kern(self.pop_proc()?),
            _ => Spacing::Plain,
        };
        Ok((s, spacing))
    }

    /// The current font when it is a Type 3 font: its glyphs are drawn by its own procedures.
    fn type3_font(&self) -> Option<DictRef> {
        let font = self.g.font.clone()?;
        let f = font.borrow();
        let builds = f.contains_key(&Key::name("BuildGlyph")) || f.contains_key(&Key::name("BuildChar"));
        let type3 = f.get(&Key::name("FontType")).and_then(Obj::as_num) == Some(3.0) && builds;
        drop(f);
        type3.then_some(font)
    }

    /// How far `s` moves the current point (user space).
    fn width_of(&mut self, s: &[u8]) -> Res<Vec2> {
        self.holding_codes(s, |it| it.codes_width(s))
    }

    /// [`Self::width_of`], its codes counted against the memory budget.
    fn codes_width(&mut self, s: &[u8]) -> Res<Vec2> {
        if let Some(named) = self.named_cid_type(s)? {
            return self.named_cid_width(&named, &named.codes);
        }
        if let Some(glyphs) = self.composite_glyphs(s)? {
            let mut w = Vec2::ZERO;
            let mut rest = glyphs.as_slice();
            while let Some(g) = rest.first() {
                let run = missing_cid_run(rest);
                w += match &run {
                    Some((named, _)) => self.named_cid_width(named, &named.codes)?,
                    None => self.composite_glyph(g, Point::new(w.x, w.y), Draw::No)?,
                };
                rest = rest.get(run.map_or(1, |(_, n)| n)..).unwrap_or_default();
            }
            return Ok(w);
        }
        let Some(font) = self.type3_font() else {
            if let Some((_, glyphs)) = self.type42_plain(s)? {
                let (_, f1) = self.font()?;
                return Ok(glyphs.iter().map(|g| f1 * Point::new(g.width, 0.0) - f1 * Point::ZERO).sum());
            }
            return self.set_type(s, Point::ZERO, Draw::No);
        };
        let mut w = Vec2::ZERO;
        for &code in s {
            w += self.type3_glyph(&font, Glyph::Code(code), Point::new(w.x, w.y), false)?;
        }
        Ok(w)
    }

    /// `s` shown in Type 3 font `font`, glyph by glyph, spaced as `spacing` says.
    fn show_type3(&mut self, font: &DictRef, s: &[u8], spacing: &Spacing) -> Res {
        let start = self.out.drawn.len();
        let mut kerned = Vec::new();
        for (i, &code) in s.iter().enumerate() {
            let at = self.user_point()?;
            let w = self.type3_glyph(font, Glyph::Code(code), at, true)?;
            let d = spacing.advance(i, i64::from(code), w);
            self.g.cur = Some(self.xf() * (at + d));
            self.kern_apart(spacing, s, i, at + d, &mut kerned)?;
        }
        let text: String = s.iter().map(|b| char::from(*b)).filter(|c| !c.is_control()).collect();
        self.group_shown(start, kerned, &text);
        Ok(())
    }

    /// Glyph `glyph` of Type 3 font `font` drawn by its `BuildGlyph` (or `BuildChar`) procedure at
    /// user point `at` (only measured unless `paint`) → its width (user space).
    fn type3_glyph(&mut self, font: &DictRef, glyph: Glyph, at: Point, paint: bool) -> Res<Vec2> {
        self.type3_glyph_in(font, glyph, at, paint, Affine::IDENTITY)
    }

    /// [`Self::type3_glyph`] for a descendant of a composite font whose matrix is `outer`.
    fn type3_glyph_in(&mut self, font: &DictRef, glyph: Glyph, at: Point, paint: bool, outer: Affine) -> Res<Vec2> {
        let (fm, build_glyph, build_char, encoding) = {
            let f = font.borrow();
            let get = |k: &str| f.get(&Key::name(k)).cloned();
            let fm = outer * font_matrix(&f, 0.001);
            (fm, get("BuildGlyph"), get("BuildChar"), get("Encoding"))
        };
        let (name, code) = match glyph {
            Glyph::Code(c) => (encoding_name(encoding.as_ref(), c), Some(c)),
            Glyph::Name(n) => {
                // Of the name as given: the standard encodings are all `.notdef` here, so its code
                // there says nothing.
                self.spend_encoding(&n)?;
                let code = encoding_code(encoding.as_ref(), &n);
                (if too_long(&n) { Rc::from(".notdef") } else { n }, code)
            }
        };
        let arg = match (build_glyph, build_char, code) {
            (Some(p), ..) => Some((p, Obj::Name(name))),
            (None, Some(p), Some(c)) => Some((p, Obj::Int(i64::from(c)))),
            _ => None,
        };
        let Some((proc, arg)) = arg else { return Ok(Vec2::ZERO) };
        // A glyph that shows type in its own font would draw itself without end.
        if self.out.apart >= MAX_APART {
            return ps_err("limitcheck", "a Type 3 glyph");
        }
        self.gsave()?;
        let depth = self.saved.len();
        self.g.ctm = self.g.ctm * Affine::translate(at.to_vec2()) * fm;
        self.take_path();
        self.g.null |= !paint;
        self.glyph_width = None;
        self.out.apart += 1;
        let r = self.push(Obj::Dict(font.clone())).and_then(|()| self.push(arg)).and_then(|()| self.call(proc));
        self.out.apart -= 1;
        let [wx, wy] = self.glyph_width.take().unwrap_or_default();
        self.end_gsave(depth);
        r?;
        Ok(fm * Point::new(wx, wy) - fm * Point::ZERO)
    }

    /// The glyphs one show drew since `start` in a group ([`Self::group_glyphs`]), and what `kshow`'s
    /// procedure drew between them (`kerned`, from [`Self::kern_apart`]) after them, outside it.
    fn group_shown(&mut self, start: usize, kerned: Vec<Range<usize>>, text: &str) {
        let before = self.out.drawn.len();
        let art = self.out.take_runs(start, kerned);
        self.group_glyphs(start, text);
        self.out.drawn.extend(art);
        self.out.regrouped(before);
    }

    /// The objects drawn since `start` (one show's glyphs) as one group named `text`, when they
    /// are several under the same clips. A clip at the ends of the gradient some of them are painted
    /// with goes around the group.
    fn group_glyphs(&mut self, start: usize, text: &str) {
        let here = self.out.chain(&self.g.clips);
        let ends = self.out.ends_clip();
        let Some(drawn) = self.out.drawn.get(start..) else { return };
        let same = |chain: &[Arc<Clip>]| chain.iter().map(|c| c.id).eq(here.iter().map(|c| c.id));
        let cut = |chain: &[Arc<Clip>]| chain.split_last().is_some_and(|(last, rest)| ends.as_ref().is_some_and(|c| c.id == last.id) && same(rest));
        if drawn.len() < 2 || !drawn.iter().all(|(c, _)| same(c) || cut(c)) {
            return;
        }
        let around = ends.clone().filter(|_| drawn.iter().any(|(c, _)| cut(c)));
        // Its clip is for art in that gradient: glyphs that draw in another color too stay apart.
        if around.is_some() && !drawn.iter().all(|(_, n)| painted_with(n, &self.g.paint)) {
            return;
        }
        let children: Vec<Arc<Node>> = self.out.drawn.drain(start..).map(|(_, n)| Arc::new(n)).collect();
        let mut group = Node::group(NodeId(0), children);
        group.name = Some(text.chars().take(64).collect());
        let mut clips = self.g.clips.clone();
        clips.extend(around);
        self.out.push(group, &clips);
    }

    /// The font named `k`: one the program defined; else, for a name `CIDFont-CMap` whose CMap
    /// is a predefined CMap, the CID-keyed font of those two (the usual name of a CID-keyed font,
    /// as `composefont` makes them: PLRM 3rd ed., chapter 8; the CMaps are Adobe's public CMap
    /// resources, <https://github.com/adobe-type-tools/cmap-resources>); else a font of that name.
    /// A name that ends in a predefined CMap other than a Unicode CMap and that an installed face
    /// has is that face's ([`Self::predefined_split`]), as is one that ends in an Identity CMap or a
    /// CMap the file defines ([`Self::file_cmap_split`]).
    fn find_font(&mut self, k: &Obj) -> Res<DictRef> {
        let key = self.key_of(k)?.ok_or(PsError::Ps("typecheck", "findfont".into()))?;
        if let Some(Obj::Dict(d)) = self.fonts.borrow().get(&key) {
            return Ok(d.clone());
        }
        // The font made below keeps it as its name.
        self.keep_key(k, &key)?;
        let text = k.text().map(|t| t.to_string()).unwrap_or_default();
        let unicode = text
            .match_indices('-')
            .map(|(i, _)| i)
            // No predefined CMap name is longer than 32 bytes.
            .filter(|&i| text.len() - i <= 33)
            .find(|&i| i > 0 && super::predefined_cmap::unicode_cmap(text.get(i + 1..).unwrap_or_default()).is_some())
            .and_then(|i| Some((text.get(..i)?, text.get(i + 1..)?)));
        let split = match unicode {
            Some(split) => Some(split),
            None => match self.predefined_split(&text) {
                Some(split) => Some(split),
                None => self.file_cmap_split(&text)?,
            },
        };
        if let Some((cid_font, cmap)) = split {
            // The two parts may have a double hyphen between them (Technical Note #5014, A.4).
            let cid_font = cid_font.strip_suffix('-').filter(|n| !n.is_empty()).unwrap_or(cid_font);
            let cmap = self.find_cmap(&Obj::name(cmap))?;
            // As a string, so that a descendant made here counts its copy of the name, and one the
            // program defined counts none.
            let dep = self.find_cid_font(&Obj::string(cid_font.as_bytes().to_vec()))?;
            return self.composed(key, cmap, vec![Obj::Dict(dep)]);
        }
        // Kept for each name asked for: six entries, the 256 names of the encoding, the four numbers
        // of the box and the six of the matrix. `char_strings` counts its own.
        self.alloc(6 * std::mem::size_of::<(Key, Obj)>() + (256 + 4 + 6) * std::mem::size_of::<Obj>())?;
        let mut d = Dict::new();
        d.insert(Key::name("FontName"), key.obj());
        d.insert(Key::name("FontType"), Obj::Int(1));
        d.insert(Key::name("FontMatrix"), matrix_obj(Affine::scale(0.001)));
        d.insert(Key::name("FontBBox"), Obj::array(vec![Obj::Int(0), Obj::Int(-250), Obj::Int(1000), Obj::Int(1000)]));
        d.insert(Key::name("Encoding"), Obj::array(vec![Obj::name(".notdef"); 256]));
        d.insert(Key::name("CharStrings"), Obj::Dict(self.char_strings(&text)?));
        // Finding the font is counted again, as `char_strings` counts it, and this dictionary against
        // the memory (the encoding is counted above).
        self.spend(300 + long_name(text.len()))?;
        // The names in it are copies of the font's.
        self.alloc(text.len().saturating_mul(8).saturating_add(1024))?;
        d.insert(Key::name("FontInfo"), Obj::dict(super::font_info::entries(&text)));
        // Found again only once it is whole.
        let font = DictRef::new(d);
        // A longer name isn't read when the font sets type.
        if font_name(k).is_some() && super::symbol::has_encoding(&text) {
            // Looking the font up, and about 200 names, each with text of its own.
            self.spend(300)?;
            self.alloc(256 * 64)?;
            if let Some(encoding) = super::symbol::encoding(&text) {
                let mut font = font.borrow_mut();
                font.insert(Key::name("Encoding"), encoding);
                font.insert(Key::name(super::symbol::BUILT_IN), key.obj());
            }
        }
        self.fonts.borrow_mut().insert(key, Obj::Dict(font.clone()));
        Ok(font)
    }

    /// `CharStrings` for a font of name `name` whose program isn't in the file: programs look a glyph
    /// up there to learn whether the font has it (`/CharStrings get /Agrave known`). It lists
    /// `.notdef` and the names of [`GlyphNames`] whose character the face type in the font is set in
    /// has a glyph for, each with an empty string. Each font has a dictionary of its own, as a
    /// program can change it. The thousands of names that only the Adobe Glyph List has are found when a
    /// program asks for one ([`Self::glyph_listed`]).
    fn char_strings(&mut self, name: &str) -> Res<DictRef> {
        // Finding the font costs about what it does when type is laid out in it (`set_text_in`), and
        // finding the family and the style in its name reads each byte many times.
        self.spend(300 + long_name(name.len()))?;
        let (family, style, version, _) = document_font_kept(name, None, None);
        let face = vectorcraft_text::FontDb::global().face_version(&family, &style, version.as_deref());
        let names = GlyphNames::of(name);
        let key = (face.as_ref().map(|f| f.id()), names);
        let d = self.char_strings.entry(key).or_insert_with(|| {
            let listed = READ_NAMES.iter().filter(|(n, c)| names.has(n) && face.as_ref().is_some_and(|f| f.covers(*c)));
            let none = Obj::string(vec![]);
            std::iter::once(".notdef").chain(listed.map(|(n, _)| *n)).map(|n| (Key::name(n), none.clone())).collect()
        });
        let d = d.clone();
        self.alloc(d.capacity() * std::mem::size_of::<(Key, Obj)>())?;
        let d = DictRef::new(d);
        if let Some(face) = face.filter(|_| names == GlyphNames::Any) {
            self.alloc(std::mem::size_of::<(DictRef, Arc<vectorcraft_text::FontFace>, DictRef)>())?;
            self.named_faces.push((d.clone(), face, DictRef::new(Dict::new())));
        }
        Ok(d)
    }

    /// Does dictionary `d`, which lacks key `key`, stand for the `CharStrings` of a font that the file only
    /// names ([`Self::char_strings`]) and that has a glyph of that name in the Adobe Glyph List? `known`,
    /// `get`, `load` and `where` find such a name; `forall` and `length` don't count it. The dictionary returned is where
    /// `undef` puts the name to remove it.
    pub(super) fn glyph_listed(&mut self, d: &DictRef, key: &Key) -> Res<Option<DictRef>> {
        let Key::Name(name) = key else { return Ok(None) };
        if self.named_faces.is_empty() || too_long(name) {
            return Ok(None);
        }
        self.spend(1 + self.named_faces.len().div_ceil(16) as u64)?;
        let Some((_, face, removed)) = self.named_faces.iter().find(|(strings, ..)| strings.same(d)) else { return Ok(None) };
        // The dictionary was made with those of these names that the font has: one it lacks, the font
        // lacks or the program has removed.
        let made_with = READ_NAMES.binary_search_by(|(listed, _)| (*listed).cmp(&**name)).is_ok();
        let listed = !made_with && !removed.borrow().contains_key(key) && super::glyph_list::char_named(name).is_some_and(|c| face.covers(c));
        Ok(listed.then(|| removed.clone()))
    }

    /// Font name `name` as a CIDFont's name and the name of a predefined CMap other than a Unicode
    /// CMap ([`super::predefined_cmap::composite_font`]), unless an installed face has the whole
    /// name. A name that ends in the row-and-cell CMap `H` or `V` splits only when the part before
    /// it names a CIDFont the file defines, one of the Japanese CIDFonts a printer carries
    /// (`Ryumin-Light`, `GothicBBB-Medium`: Adobe Technical Note #5014, appendix A.2,
    /// <https://adobe-type-tools.github.io/font-tech-notes/pdfs/5014.CIDFont_Spec.pdf>), or has a
    /// hyphen and names an installed face that covers Japanese; otherwise it stays a font of the
    /// whole name (`Futura-H`, `Foo-Bold-H`), its strings read byte by byte.
    fn predefined_split<'a>(&mut self, name: &'a str) -> Option<(&'a str, &'a str)> {
        let (cid_font, cmap) = super::predefined_cmap::composite_font(name)?;
        let db = vectorcraft_text::FontDb::global();
        // Here and below, not a font an open document uses from a file of its own.
        if db.installed_postscript(name).is_some() {
            return None;
        }
        if matches!(cmap, "H" | "V") {
            let key = Key::name(cid_font);
            // As a CIDFont resource, or as a font (`definefont`), as `composefont` finds it.
            let cid_font_in = |d: &DictRef| matches!(d.borrow().get(&key), Some(Obj::Dict(f)) if f.borrow().contains_key(&Key::name("CIDFontType")));
            let defined = self.instances(&Obj::name("CIDFont")).is_ok_and(|d| d.borrow().contains_key(&key)) || cid_font_in(&self.fonts);
            // 日 is in the row-and-cell CMaps' character set (JIS X 0208).
            let installed = || db.installed_postscript(cid_font).is_some_and(|face| face.covers('日'));
            let printer = matches!(cid_font, "Ryumin-Light" | "GothicBBB-Medium");
            if !(defined || printer || (cid_font.contains('-') && installed())) {
                return None;
            }
        }
        Some((cid_font, cmap))
    }

    /// Font name `name` as a CIDFont's name and the name of an Identity CMap or a CMap the file
    /// defines (Adobe Technical Note #5014, appendix A.4), the longest CMap name that fits, unless
    /// an installed face has the whole name.
    fn file_cmap_split<'a>(&mut self, name: &'a str) -> Res<Option<(&'a str, &'a str)>> {
        let cmaps = self.instances(&Obj::name("CMap"))?;
        let split = name
            .match_indices('-')
            .filter(|&(at, _)| at > 0 && name.len() - at <= MAX_CMAP_NAME)
            .filter_map(|(at, _)| Some((name.get(..at)?, name.get(at + 1..)?)))
            .find(|(_, cmap)| !matches!(*cmap, "H" | "V") && cmaps.borrow().contains_key(&Key::name(cmap)));
        Ok(split.filter(|_| vectorcraft_text::FontDb::global().installed_postscript(name).is_none()))
    }

    /// The current font's name (the default font's when it has none that can be read:
    /// [`font_name`]) and its matrix for a font of one unit (user space).
    fn font(&mut self) -> Res<(String, Affine)> {
        let font = match self.g.font.clone() {
            Some(f) => f,
            None => self.find_font(&Obj::name(DEFAULT_FONT))?,
        };
        let f = font.borrow();
        let name = f.get(&Key::name("FontName")).and_then(font_name).map_or_else(|| DEFAULT_FONT.to_string(), |n| n.to_string());
        // A composite font's glyphs are its descendants', in their glyph space under its matrix
        // (PLRM 3rd ed., §5.10 "Composite Fonts"): the first descendant stands for them all.
        if font_type(&f) == Some(0.0) {
            let first = f.get(&Key::name("FDepVector")).and_then(|v| v.items()?.get(0));
            if let Some(Obj::Dict(d)) = first {
                let d = d.borrow();
                return Ok((name, font_matrix(&f, 1.0) * em_matrix(&d)));
            }
        }
        Ok((name, font_matrix(&f, 0.001) * Affine::scale(units(&f))))
    }

    /// Measure or outline named-font text, keeping groups in the file's order. It moves the point as far as
    /// showing the text does, which measures the letters as they join.
    fn set_type(&mut self, s: &[u8], at: Point, draw: Draw) -> Res<Vec2> {
        self.spend(s.len() as u64)?;
        self.with_named_chars(s, |it, codes| {
            it.note_drawn(Unsure { unread_name: !codes.unread_names.is_empty(), ..Unsure::default() }, draw);
            let typed = Typed::of(&codes.text, &codes.codes, false);
            if typed.in_place {
                return it.set_type_part(&typed, at, draw);
            }
            let (t, layout, moved) = it.set_text(&typed, at)?;
            if draw == Draw::No {
                return Ok(moved);
            }
            // Each group is outlined alone, where `show` places it: past the joined letters before it.
            let (_, f1) = it.font()?;
            let size = t.runs.first().map_or(1.0, |r| r.style.size);
            let natural = advances(&typed, &layout, None, size);
            drop(layout);
            let mut pen = at;
            let mut natural = natural.iter();
            let mut chars = codes.text.chars();
            for (range, n) in code_groups(&codes.text, &codes.codes) {
                let part = take_chars(&mut chars, n);
                let own = codes.codes.get(range).unwrap_or_default();
                it.set_type_part(&Typed::of(part, own, false), pen, draw)?;
                let along = natural.by_ref().take(n).sum::<f64>() / size;
                pen += f1 * Point::new(along, 0.0) - f1 * Point::ZERO;
            }
            it.g.cur = Some(it.xf() * (at + moved));
            Ok(moved)
        })
    }

    /// Lay out one part and add its outlines when requested.
    fn set_type_part(&mut self, typed: &Typed, at: Point, draw: Draw) -> Res<Vec2> {
        let set = self.set_text(typed, at)?;
        let moved = set.2;
        if draw == Draw::Path {
            self.outline_type(set, at)?;
        }
        Ok(moved)
    }

    /// Hold decoded characters and their buffers until the operation returns.
    fn with_named_chars<T>(&mut self, s: &[u8], f: impl FnOnce(&mut Self, &Decoded) -> Res<T>) -> Res<T> {
        let mut extra = 0;
        let result = self.named_chars(s, &mut extra).and_then(|codes| f(self, &codes));
        self.unalloc(extra);
        result
    }

    /// The codes of `s` with the characters each stands for in the current font (one found by name, whose
    /// program isn't in the file): those its glyph name says ([`any_text`]; the standard encodings by
    /// their codes' names), none for the name of a character that never shows
    /// ([`super::glyph_list::never_shows`]), else the code read as Latin-1. Control characters are left out.
    fn named_chars(&mut self, s: &[u8], extra: &mut usize) -> Res<Decoded> {
        let mut codes = Decoded { text: String::with_capacity(s.len()), codes: Vec::with_capacity(s.len()), unread_names: vec![] };
        let latin = |code: u8| Some(char::from(code)).filter(|c| !c.is_control());
        let Some(font) = self.g.font.clone() else {
            for &code in s {
                codes.push(u32::from(code), latin(code));
            }
            return Ok(codes);
        };
        let f = font.borrow();
        let standard = f.get(&Key::name("Encoding")).and_then(|e| self.standard_encoding(e));
        // Symbol and ITC Zapf Dingbats show nothing for the codes their encoding leaves out.
        let left_out = super::symbol::left_out(&f);
        for &code in s {
            let mut name = glyph_name(&f, code);
            if &*name == ".notdef"
                && let Some(iso) = standard
            {
                name = Rc::from(standard_name(code, iso));
            }
            let value = u32::from(code);
            match &*name {
                ".notdef" if left_out.is_some_and(|gaps| gaps.get(usize::from(code)) == Some(&true)) => codes.push(value, None),
                ".notdef" => codes.push(value, latin(code)),
                n => match any_text(code, n) {
                    Some(text) => {
                        let chars = shown_chars(Some(&text));
                        let bytes = extra_char_bytes(chars.clone().count());
                        if bytes != 0 {
                            self.alloc(bytes)?;
                            *extra += bytes;
                        }
                        codes.push(value, chars);
                    }
                    // The name says a character, but none that shows.
                    None if glyph_char(n).is_some() => codes.push(value, None),
                    None => {
                        if !super::glyph_list::names_nothing(n) {
                            codes.unread_names.push(codes.codes.len());
                        }
                        codes.push(value, latin(code));
                    }
                },
            }
        }
        Ok(codes)
    }

    /// Lay out the characters for measuring or outlining.
    fn set_text(&mut self, typed: &Typed, at: Point) -> Res<(TextObject, TextLayout, Vec2)> {
        // Match how `show` places reordered letters and letters that share a code.
        let placed = typed.is_turned() || typed.codes.iter().any(|&(_, n)| n > 1);
        let (mut t, layout, moved) = if placed { self.set_placed_text(typed, at, false) } else { self.set_text_in(typed, at, false) }?;
        // The layout sets the spaces at the left end of a right-to-left line before its start.
        let left = layout.glyphs.iter().map(|g| g.origin.x).fold(0.0, f64::min);
        if typed.is_right_to_left() && left < 0.0 {
            t.xf *= Affine::translate((-left, 0.0));
        }
        Ok((t, layout, moved))
    }

    /// The characters `typed` as [`Self::set_text`] sets them, as vertical type when `vertical`: a column
    /// anchored at `at`, the top
    /// center of its first em box, that moves the current point down the column by the layout's
    /// advances. In vertical writing the current point is a glyph's origin 1, by default half its
    /// width across and 880 units of 1000 above its origin 0 (PDF Reference 1.7, §5.6.3 "Glyph
    /// Metrics in CIDFonts", `DW2`).
    fn set_text_in(&mut self, typed: &Typed, at: Point, vertical: bool) -> Res<(TextObject, TextLayout, Vec2)> {
        let text = typed.text.as_str();
        self.spend(layout_work(text.len()))?;
        self.spend_bytes(super::graphics::paint_bytes(&self.g.paint))?;
        let (name, f1) = self.font()?;
        // Text space (y down, `size` points an em) onto the document.
        let m = self.xf() * Affine::translate(at.to_vec2()) * f1;
        let Some(size) = type_size(m) else { return ps_err("undefinedresult", "a font size") };
        // The installed face of that PostScript name, as type from a text document takes it; else
        // the available family's own spelling: `MicrosoftYaHei` is Microsoft YaHei, not "Microsoft Ya Hei".
        let (font_family, font_style, font_version, font_postscript) = document_font_kept(&name, None, None);
        let fill = if self.g.paint.is_none() { Paint::solid(vectorcraft_color::Color::BLACK) } else { self.g.paint.clone() };
        let style = CharStyle { font_family, font_style, font_version, font_postscript, size, fill, stroke: Paint::None, ..CharStyle::default() };
        let mut t = TextObject::point(Point::ZERO, text, style);
        t.vertical = vertical;
        typed.direct(&mut t);
        self.choose_signs(typed, &mut t)?;
        let layout = self.lay_out(&mut t)?;
        t.xf = m * Affine::scale_non_uniform(1.0 / size, -1.0 / size);
        t.cached_bounds = Some(layout.bounds);
        let moved = layout_move(f1, &layout, size, vertical);
        Ok((t, layout, moved))
    }

    /// Gives each character of `t` for which its font has another sign in its place the glyph of its own
    /// sign ([`FontFace::symbol_sign`](vectorcraft_text::FontFace::symbol_sign)), in a run of its own. The
    /// new runs and their copies of the paint count while they are made. What keeps the runs then counts
    /// them ([`Self::keep`]). `typed` is the text of `t`, with the forms of its signs or the codes that tell
    /// them ([`Self::sign_form`]).
    fn choose_signs(&mut self, typed: &Typed, t: &mut TextObject) -> Res {
        let form = |c: char, code: Option<u32>| match typed.forms {
            Some(forms) => forms.get(&code?).copied(),
            None => self.sign_form(c, code),
        };
        let signs: Vec<(Range<usize>, char)> = typed
            .text
            .char_indices()
            .zip(typed.code_values().chain(std::iter::repeat(None)))
            .filter(|&((_, c), _)| vectorcraft_text::symbol_sign_of(c).is_some())
            .map(|((at, c), code)| (at..at + c.len_utf8(), form(c, code).unwrap_or(c)))
            .collect();
        if signs.is_empty() {
            return Ok(());
        }
        let Some(face) = vectorcraft_text::FontDb::global().style_face(&t.first_style()) else { return Ok(()) };
        let (ranges, choices): (Vec<_>, Vec<_>) = signs.into_iter().filter_map(|(range, c)| Some((range, face.symbol_sign(c)?))).unzip();
        if ranges.is_empty() {
            return Ok(());
        }
        let mut choices = choices.into_iter();
        let choose = |style: &mut CharStyle| style.glyph_alternate = choices.next();
        let mut held = 0;
        let runs = with_style(self, std::mem::take(&mut t.runs), &ranges, choose, &mut held);
        self.unalloc(held);
        t.runs = runs?;
        Ok(())
    }

    /// The form, serif or sans serif, in which the glyph of `code` in the current font, or the one that is
    /// shown by its name, has registered, copyright or trademark sign `c`, as the character for private use
    /// that the Adobe Glyph List gives the glyph's name. `None` when the name tells no form of `c`.
    fn sign_form(&self, c: char, code: Option<u32>) -> Option<char> {
        let name = match (&self.glyph_shown, &self.g.font) {
            (Some(name), _) => name.clone(),
            (None, Some(font)) => glyph_name(&font.borrow(), u8::try_from(code?).ok()?),
            (None, None) => return None,
        };
        let form = match &*name {
            "registerserif" => '\u{F6DA}',
            "copyrightserif" => '\u{F6D9}',
            "trademarkserif" => '\u{F6DB}',
            "registersans" => '\u{F8E8}',
            "copyrightsans" => '\u{F8E9}',
            "trademarksans" => '\u{F8EA}',
            _ => return None,
        };
        (vectorcraft_text::symbol_sign_of(form) == Some(c)).then_some(form)
    }

    /// The form of each sign of `typed` whose glyph's name tells one ([`Self::sign_form`]), by code.
    fn sign_forms(&self, typed: &Typed) -> BTreeMap<u32, char> {
        let signs = typed.text.chars().zip(typed.code_values()).filter(|&(c, _)| vectorcraft_text::symbol_sign_of(c).is_some());
        signs.filter_map(|(c, code)| Some((code?, self.sign_form(c, code)?))).collect()
    }

    /// The layout of point type `t` with each character as wide as its font says: a font program's
    /// widths, which `show` and `stringwidth` move by, never kern (PLRM 3rd ed., §5.4 "Glyph Metric
    /// Information"). `t` takes a Kerning of 0 when its font would kern any of it, and stays
    /// automatic otherwise, as PDF import leaves type. Down a column every character moves an em.
    fn lay_out(&mut self, t: &mut TextObject) -> Res<TextLayout> {
        let db = vectorcraft_text::FontDb::global();
        let layout = vectorcraft_text::layout(db, t);
        if t.vertical || t.runs.iter().any(|r| r.style.kerning.is_some()) || !kerned(&layout, t) {
            return Ok(layout);
        }
        // Laid out twice: paid for again.
        self.spend(layout_work(t.runs.iter().map(|r| r.text.len()).sum()))?;
        set_kerning(t, Some(0.0));
        Ok(vectorcraft_text::layout(db, t))
    }

    /// [`Self::set_text_in`] for codes the file places one by one: characters of different codes that the
    /// layout joins in a ligature are set without it, so each code has its own advance. A ligature of one
    /// code's characters stays.
    fn set_placed_text(&mut self, typed: &Typed, at: Point, vertical: bool) -> Res<(TextObject, TextLayout, Vec2)> {
        let (mut t, mut layout, mut moved) = self.set_text_in(typed, at, vertical)?;
        let size = t.runs.first().map_or(1.0, |run| run.style.size);
        if self.split_ligatures(typed, &mut t, &mut layout, true)? {
            t.cached_bounds = Some(layout.bounds);
            moved = layout_move(self.font()?.1, &layout, size, vertical);
        }
        Ok((t, layout, moved))
    }

    /// Set the characters of `t`, type `typed` laid out as `layout`, without the ligatures that join
    /// characters of different codes, and lay it out again, with the widths of the font ([`Self::lay_out`])
    /// when `unkerned`. Were there any? The new runs and their copies of the paint count while they are
    /// made. What keeps the runs then counts them ([`Self::keep`]).
    fn split_ligatures(&mut self, typed: &Typed, t: &mut TextObject, layout: &mut TextLayout, unkerned: bool) -> Res<bool> {
        let mut held = 0;
        let split = self.split_ligatures_holding(typed, t, layout, unkerned, &mut held);
        self.unalloc(held);
        split
    }

    /// [`Self::split_ligatures`], with the bytes of runs and paint it still counts in `held`, also when it fails.
    fn split_ligatures_holding(&mut self, typed: &Typed, t: &mut TextObject, layout: &mut TextLayout, unkerned: bool, held: &mut usize) -> Res<bool> {
        let mut split = false;
        for feature in ["-liga", "-rlig"] {
            let joined = ligatures_across_codes(typed, layout);
            if joined.is_empty() {
                break;
            }
            self.spend(layout_work(typed.text.len()))?;
            t.runs = with_style(self, std::mem::take(&mut t.runs), &joined, |style| style.features.push(feature.into()), held)?;
            *layout = if unkerned { self.lay_out(t)? } else { vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t) };
            split = true;
        }
        Ok(split)
    }

    /// `show`: point type at the current point, which moves past it.
    fn show(&mut self, s: &[u8]) -> Res {
        self.show_plain(s, &Spacing::Plain)
    }

    /// `s` shown in a font that isn't a Type 3 or composite font, spaced as `spacing` says: point
    /// type at the current point, which moves past it as far as the file says, each character
    /// where the file puts it. A Type 42 font that carries its TrueType font gives each code its
    /// character (by its glyph name, else the character its glyph stands for in the font's own
    /// character map) and its glyph's width; type in a font found by name is spaced by the
    /// installed font's advances. Where the file's spacing differs from the advances of the
    /// installed (or fallback) font, each character's tracking makes up the difference, so type
    /// in a font that isn't installed keeps the file's line lengths and justified lines don't
    /// drift, as PDF import does. Glyphs that stand for no character are drawn from the font's
    /// outlines (the whole string, as one group).
    fn show_plain(&mut self, s: &[u8], spacing: &Spacing) -> Res {
        // Every code gets a move, also the control codes left out of the type.
        self.spend(s.len() as u64)?;
        let plain = self.type42_plain(s)?;
        // Each code's character, if it has one that shows (control codes don't).
        if let Some((_, glyphs)) = &plain {
            let codes = plain_codes(glyphs, s);
            return self.show_chars(plain, &codes, s, spacing);
        }
        self.with_named_chars(s, |it, codes| it.show_chars(None, codes, s, spacing))
    }

    /// `glyphshow` of glyph `name`, which says characters `text`, in a font that isn't a Type 3 font:
    /// the glyph of that name in the font program the file carries, else `text` as it is. A name that says no
    /// character is left out there, with a warning.
    fn show_glyph(&mut self, name: &str, text: Option<&str>) -> Res {
        self.spend(16)?;
        let carried = match self.g.font.clone() {
            Some(font) => self.embedded(&font)?.map(|data| (font, data)),
            None => None,
        };
        let Some((font, data)) = carried else {
            self.show_chars(None, &one_code(text), &[0], &Spacing::Plain)?;
            self.note_unnamed(name, text.is_some());
            return Ok(());
        };
        let said = named_char(0, name);
        let gid = {
            let f = font.borrow();
            char_string(&f, name).or_else(|| said.and_then(|c| data.gid_of(c))).or_else(|| char_string(&f, ".notdef")).unwrap_or(0)
        };
        let glyph = Plain { ch: said.or_else(|| data.char_of(gid)), gid, width: data.advance(gid) };
        self.spend(data.take_work())?;
        let glyphs = vec![glyph];
        let codes = plain_codes(&glyphs, &[0]);
        self.show_chars(Some((data, glyphs)), &codes, &[0], &Spacing::Plain)
    }

    /// Glyph `name`, shown by name in a font that the file only names, is left out unless it says a character
    /// (`said`). `.notdef` gives no warning.
    fn note_unnamed(&mut self, name: &str, said: bool) {
        if !said && name != ".notdef" {
            self.note_left_out(Unsure { no_glyph: true, ..Unsure::default() }, Draw::Fill);
        }
    }

    /// [`Self::show_plain`] for `codes`, which are those of `s` with their characters, with the glyphs of the font
    /// program the font carries, if it carries one.
    fn show_chars(&mut self, plain: Option<(Embedded, Vec<Plain>)>, codes: &Decoded, s: &[u8], spacing: &Spacing) -> Res {
        let at = self.user_point()?;
        let (_, f1) = self.font()?;
        if let Some((data, glyphs)) = &plain
            && self.draws_glyphs_without_characters(data, glyphs)?
        {
            return self.show_type42_outlines(data, glyphs, s, spacing, at, f1);
        }
        // Type in a font the file carries whose family isn't installed is drawn in a font made of
        // the file's glyphs (see `file_fonts`), spaced by their own advances. A character whose
        // glyph that font can't hold, or differs from the one it has, keeps the string as outlines.
        let kept = match &plain {
            Some((data, glyphs)) => match self.keep_file_glyphs(data, glyphs)? {
                KeptGlyphs::Font(kept) => Some(kept),
                KeptGlyphs::Outlines => return self.show_type42_outlines(data, glyphs, s, spacing, at, f1),
                KeptGlyphs::No => None,
            },
            None => None,
        };
        let widths: Option<Vec<Option<f64>>> = plain.map(|(_, glyphs)| glyphs.iter().map(|g| Some(g.width)).collect());
        let mut shown = vec![];
        let made = Made { draw: Draw::Fill, shown: &mut shown };
        let result = self.show_codes(codes, widths.as_deref().map(|of| Widths { of, kept: kept.as_deref() }), spacing, false, s, made).map(drop);
        let unread_in = |r: &Range<usize>| codes.unread_names.get(codes.unread_names.partition_point(|i| *i < r.start)).is_some_and(|i| *i < r.end);
        self.out.warn_unsure(Unsure { unread_name: shown.iter().any(unread_in), ..Unsure::default() });
        result
    }

    /// Whether some of `glyphs` in font program `data` stand for no character, so that only their
    /// outlines show them. Glyph 0, which a font shows for missing characters, counts when it has an outline.
    fn draws_glyphs_without_characters(&mut self, data: &Embedded, glyphs: &[Plain]) -> Res<bool> {
        let mut missing = false;
        for g in glyphs.iter().filter(|g| g.ch.is_none()) {
            if g.gid != 0 {
                return Ok(true);
            }
            missing = true;
        }
        Ok(missing && self.carried_glyph(data, 0, Draw::Fill)?.is_some_and(|(outline, _)| !outline.elements().is_empty()))
    }

    /// The glyphs of codes `glyphs` in font program `data` (the current font's) gathered for the
    /// font kept from the file for their family and style, when that family isn't installed and
    /// the type shows. Characters whose outlines aren't supported are left out of that font, with a
    /// warning, and show in the fallback font.
    fn keep_file_glyphs(&mut self, data: &Embedded, glyphs: &[Plain]) -> Res<KeptGlyphs> {
        if self.g.paint.is_none() || self.g.null || self.out.apart > 0 {
            return Ok(KeptGlyphs::No);
        }
        let (name, _) = self.font()?;
        let (family, style) = family_style(&name);
        let db = vectorcraft_text::FontDb::global();
        if family.is_empty() || db.find_family(&family).is_some_and(|name| db.has_installed_family(&name) || db.composite_font(&name).is_some()) {
            return Ok(KeptGlyphs::No);
        }
        let mut held = 0;
        let file = match self.file_glyphs(data, glyphs, &mut held) {
            Ok(Some(file)) => file,
            none => {
                self.unalloc(held);
                return none.map(|_| KeptGlyphs::No);
            }
        };
        let postscript = match name.split_once('+') {
            Some((tag, rest)) if tag.len() == 6 && tag.bytes().all(|b| b.is_ascii_uppercase()) => rest.to_string(),
            _ => name.clone(),
        };
        let (fs_type, metrics) = data.facts();
        let (ascent, descent) = metrics.unwrap_or_default();
        let info = || FileFontInfo { family: family.clone(), style: style.clone(), postscript, ascent, descent, fs_type };
        let font = self.out.file_glyphs.font(&family, &style, info);
        let left_out: HashSet<char> = glyphs.iter().filter(|g| !data.drawn(g.gid)).filter_map(|g| g.ch.filter(|c| !c.is_control())).collect();
        let both = file.iter().any(|g| left_out.contains(&g.ch));
        if both || mixed_file_clusters(glyphs, &left_out) || !self.out.file_glyphs.fits(font, &file) {
            self.unalloc(held);
            return Ok(KeptGlyphs::Outlines);
        }
        // Spaces alone only move the point ([`Self::show_codes`]): no type is drawn in their font.
        if file.iter().all(|g| g.ch.is_whitespace()) {
            self.unalloc(held);
            return Ok(KeptGlyphs::No);
        }
        // Beside a font kept from the file, characters fall back to a regular or bold face, upright or
        // italic. In another style that is not the face their widths are measured in.
        if !left_out.is_empty() && !["Regular", "Italic", "Bold", "Bold Italic"].contains(&style.as_str()) {
            self.unalloc(held);
            return Ok(KeptGlyphs::No);
        }
        if !self.out.file_glyphs.leave_out(font, left_out) {
            self.unalloc(held);
            return Ok(KeptGlyphs::Outlines);
        }
        self.out.file_glyphs.restrict(font, fs_type, &file);
        for g in file {
            let bytes = std::mem::size_of_val(g.outline.elements());
            if !self.out.file_glyphs.add(font, g) {
                self.unalloc(bytes);
            }
        }
        Ok(KeptGlyphs::Font(glyphs.iter().map(|g| g.ch.is_some_and(|ch| self.out.file_glyphs.has(font, ch))).collect()))
    }

    /// The glyphs of the characters that codes `glyphs` in font program `data` stand for, each
    /// character and glyph once, but for those whose outlines aren't supported, which give a warning;
    /// `None` when there is none or one can't be read. `held` goes up by
    /// the bytes of the compact outlines, which are counted against the memory limit.
    fn file_glyphs(&mut self, data: &Embedded, glyphs: &[Plain], held: &mut usize) -> Res<Option<Vec<FileGlyph>>> {
        let mut file = vec![];
        let mut read = HashSet::new();
        for g in glyphs {
            let Some(ch) = g.ch.filter(|c| !c.is_control()) else { continue };
            if !read.insert((ch, g.gid)) {
                continue;
            }
            if !data.drawn(g.gid) {
                if !ch.is_whitespace() {
                    self.out.warn(OTHER_OUTLINES);
                }
                continue;
            }
            let Some((mut outline, advance)) = self.carried_glyph(data, g.gid, Draw::Fill)? else { return Ok(None) };
            self.spend_outline(outline.elements().len())?;
            let bytes = std::mem::size_of_val(outline.elements());
            self.alloc(bytes)?;
            *held += bytes;
            // Ems, y up, onto thousandths of an em. The stored path has room for just its elements.
            outline.apply_affine(Affine::scale(1000.0));
            let outline = craft_geom::BezPath::from_vec(outline.elements().to_vec());
            file.push(FileGlyph { ch, outline, advance: advance * 1000.0 });
        }
        Ok((!file.is_empty()).then_some(file))
    }

    /// The codes `codes` (each standing for some of its characters, or none) shown in the current
    /// font as [`Self::show_plain`] shows a string's, spaced as `spacing` says, each code `widths`
    /// wide when given (in glyph space, one unit an em), else as wide as its characters' advances;
    /// as vertical type when `vertical`, the codes moving the point down the column. `kern` holds
    /// the codes `kshow` gives its procedure, one for each code. When `made` draws [`Draw::Path`] the
    /// type's glyph outlines are added to the current path, placed as the type would be
    /// (`charpath`). Moves along the baseline are kept as tracking, in one text object, but for
    /// those tracking doesn't reach over ([`TRACKING`]), after which another starts. Each letter is a
    /// text object when `kshow`'s procedure gives letters that show another matrix, paint or clip. →
    /// whether type shows: a mesh pattern doesn't paint type.
    fn show_codes<C: Copy + Into<i64>>(
        &mut self,
        codes: &Decoded,
        widths: Option<Widths>,
        spacing: &Spacing,
        vertical: bool,
        kern: &[C],
        made: Made,
    ) -> Res<bool> {
        let Made { draw, shown } = made;
        let kept = widths.is_some_and(|w| w.kept.is_some());
        let at = self.user_point()?;
        let (_, f1) = self.font()?;
        let text = &codes.text;
        let xf = self.xf();
        let typed = Typed::of(text, &codes.codes, vertical);
        // The signs keep the forms they have here when `kshow`'s procedure changes the encoding of the font.
        let forms = self.sign_forms(&typed);
        let typed = typed.with_forms(&forms);
        let (mut t, layout, _) = self.set_placed_text(&typed, at, vertical)?;
        if kept && !widths.is_some_and(|w| w.falls_back(&codes.codes)) {
            // The font kept from the file has its glyphs' widths and no kerning. Characters shown in
            // the fallback font keep the Kerning of 0 their widths are measured with.
            set_kerning(&mut t, None);
        }
        let paints = !self.g.paint.is_none() && !self.g.null;
        let size = t.runs.first().map_or(1.0, |r| r.style.size);
        let natural = MeasuredCodes::new(&typed, &layout, widths, size);
        // Not held while `kshow`'s procedure runs.
        drop(layout);
        // What `kshow`'s procedure draws goes after the type.
        let start = self.out.drawn.len();
        // The type stays while the procedure runs, which can show more type in the same way: its runs and
        // their copies of the paint count until then. Placing the type counts what it keeps of them.
        let held = if spacing.runs_between(codes) { size_of_val(t.runs.as_slice()) + run_paint_bytes(&t) } else { 0 };
        self.keep(held)?;
        let moved = self.code_moves(codes, widths, spacing, kern, &natural, &CodeStart { at, f1, size, vertical });
        self.unalloc(held);
        let (moves, appearances) = moved?;
        let total: Vec2 = moves.iter().map(|m| m.0).sum();
        if !(total.x.is_finite() && total.y.is_finite()) {
            return ps_err("undefinedresult", "a show");
        }
        let apart = appearances.differ() || moves.iter().any(|m| m.2.abs() > size * 1e-3);
        // Nothing shows on the null device (`nulldevice`, a Type 3 glyph only measured);
        // `charpath` adds the outlines there too.
        let mut painted = draw == Draw::Path || paints || (!self.g.paint.is_none() && !self.g.null);
        let line = CodeLine { at, vertical, widths, moves: &moves, forms: &forms, xf };
        let pushed = if apart {
            drop(t);
            self.place_codes_apart(codes, line, appearances, Made { draw, shown }, &mut painted)?
        } else {
            let (visible, first) = appearances.into_visibility(draw);
            // Codes without a character, and unread names read as spaces, count where they have paint. The
            // other codes count once the type they are in is made.
            let mut chars = text.chars();
            for (i, &(_, n)) in codes.codes.iter().enumerate() {
                let blank = take_chars(&mut chars, n).trim().is_empty();
                if (n == 0 || (blank && codes.is_unread(i))) && visible.get(i).copied().unwrap_or(painted) {
                    shown.push(i..i + 1);
                }
            }
            if painted && !text.trim().is_empty() {
                KernAppearance::apply_if(first, self, |interp| {
                    interp.place_code_stretches(line, (t, natural, typed), &visible, Made { draw, shown })
                })?
            } else {
                0
            }
        };
        if let Some(after) = self.out.drawn.get_mut(start..) {
            after.rotate_right(pushed);
        }
        self.g.cur = Some(self.xf() * (at + total));
        Ok(painted)
    }

    /// How far each of `codes` moves the point from `start`, spaced as `spacing` says, with the state each
    /// letter is drawn in when `kshow`'s procedure runs between them. `widths` and `kern` are those of
    /// [`Self::show_codes`], and `natural` has the advances of the characters.
    fn code_moves<C: Copy + Into<i64>>(
        &mut self,
        codes: &Decoded,
        widths: Option<Widths>,
        spacing: &Spacing,
        kern: &[C],
        natural: &MeasuredCodes,
        start: &CodeStart,
    ) -> Res<(Vec<Move>, KernAppearances)> {
        let &CodeStart { at, f1, size, vertical } = start;
        // Each code's move (user space) and that move in text space, along the baseline (down the
        // column) and across.
        let em = |x: f64| f1 * if vertical { Point::new(0.0, -x) } else { Point::new(x, 0.0) } - f1 * Point::ZERO;
        let inv = f1.inverse();
        let mut moves = Vec::with_capacity(codes.codes.len());
        let mut appearances = KernAppearances::new();
        let kerned = spacing.runs_between(codes);
        let mut chars = codes.text.chars();
        let mut k = 0;
        let mut pen = at;
        for (i, &(code, n)) in codes.codes.iter().enumerate() {
            let own = match widths.and_then(|w| w.of.get(i).copied().flatten()) {
                Some(width) => width,
                None => natural.advances.get(k..k + n).map_or(0.0, |w| w.iter().sum::<f64>()) / size,
            };
            k += n;
            let mut d = spacing.advance(i, i64::from(code), em(own));
            if kerned {
                appearances.capture(self)?;
                self.note_kshow_letter(take_chars(&mut chars, n), pen, f1)?;
            }
            d += self.kern(spacing, kern, i, pen + d)?;
            pen += d;
            let e = inv * Point::new(d.x, d.y) - inv * Point::ZERO;
            let (along, across) = if vertical { (-e.y * size, e.x * size) } else { (e.x * size, e.y * size) };
            if ![d.x, d.y, along, across].iter().all(|v| v.is_finite()) {
                return ps_err("undefinedresult", "a show");
            }
            moves.push((d, along, across));
        }
        Ok((moves, appearances))
    }

    /// Note `letter`, which `kshow` paints at `pen` before its procedure runs, though it is placed later. `em`
    /// takes text space to user space. Glyphs are looked for as far as an em around their em square.
    fn note_kshow_letter(&mut self, letter: &str, pen: Point, em: Affine) -> Res {
        if !self.awaits_first_art() || letter.trim().is_empty() || self.g.paint.is_none() {
            return Ok(());
        }
        let xf = self.xf() * Affine::translate(pen.to_vec2()) * em;
        self.painted_clips(xf.transform_rect_bbox(Rect::new(-1.0, -1.0, 2.0, 2.0))).map(drop)
    }

    /// Place each code as type of its own, in the state its letter was shown in: codes whose moves cross the
    /// baseline, or whose letters differ ([`KernAppearances::differ`]).
    fn place_codes_apart(
        &mut self,
        codes: &Decoded,
        line: CodeLine<'_>,
        mut appearances: KernAppearances,
        made: Made,
        painted: &mut bool,
    ) -> Res<usize> {
        let CodeLine { at, vertical, widths, moves, forms, .. } = line;
        let Made { draw, shown } = made;
        let kept = widths.is_some_and(|w| w.kept.is_some());
        let noted = !appearances.states.is_empty();
        let mut pushed = 0;
        // Where the file puts the next character.
        let mut pen = at;
        let mut chars = codes.text.chars();
        for (i, ((d, ..), &(code, n))) in moves.iter().zip(&codes.codes).enumerate() {
            let c: String = chars.by_ref().take(n).collect();
            let place = |interp: &mut Self| -> Res<bool> {
                let visible = draw == Draw::Path || (!interp.g.paint.is_none() && !interp.g.null);
                *painted |= visible;
                if !visible || c.trim().is_empty() {
                    return Ok(visible && (n == 0 || codes.is_unread(i)));
                }
                let own = [(code, n)];
                let (mut t, ..) = interp.set_text_in(&Typed::of(&c, &own, vertical).with_forms(forms), pen, vertical)?;
                if draw == Draw::Path {
                    interp.type_path(&t)?;
                    return Ok(true);
                }
                if kept {
                    super::file_fonts::mark(&mut t);
                }
                let bytes = run_paint_bytes(&t);
                interp.keep(bytes)?;
                let added = interp.push_type(t, noted)?;
                if added {
                    pushed += 1;
                } else {
                    interp.unalloc(bytes);
                }
                Ok(added)
            };
            let placed = KernAppearance::apply_if(appearances.next(), self, place)?;
            if placed {
                shown.push(i..i + 1);
            }
            pen += *d;
        }
        Ok(pushed)
    }

    /// Place stretches along the baseline, in the state in force: for a `kshow`, that of its first letter.
    fn place_code_stretches(&mut self, line: CodeLine<'_>, set: (TextObject, MeasuredCodes, Typed<'_>), visible: &[bool], made: Made) -> Res<usize> {
        let CodeLine { vertical, widths, moves, forms, xf, .. } = line;
        let Made { draw, shown } = made;
        let kept = widths.is_some_and(|w| w.kept.is_some());
        let (t, natural, typed) = set;
        let size = t.runs.first().map_or(1.0, |r| r.style.size);
        let typed_text = typed.shown();
        let codes = typed.codes;
        let stretches = ordered_stretches(&typed, moves, visible, &natural.advances, size, vertical, kept);
        let mut pushed = 0;
        // The whole type, or its style and transform for each stretch.
        let (mut whole, blank) = if stretches.len() == 1 {
            (Some((t, natural, typed)), None)
        } else {
            let mut t = t;
            t.runs.truncate(1);
            for run in &mut t.runs {
                run.text.clear();
                // Those of [`Self::split_ligatures`], which each stretch has for its own characters.
                run.style.features.clear();
                // That of [`Self::choose_signs`], as the features.
                run.style.glyph_alternate = None;
            }
            (None, Some(t))
        };
        // Each stretch has a copy of the paint.
        let copied = whole.as_ref().map(|(t, ..)| t).or(blank.as_ref()).map_or(0, run_paint_bytes);
        let mut chars = typed_text.chars();
        for stretch in stretches {
            let part = take_chars(&mut chars, stretch.chars);
            if stretch.hidden || part.trim().is_empty() {
                continue;
            }
            let own = codes.get(stretch.codes.clone()).unwrap_or_default();
            self.keep(copied)?;
            let (mut t, natural, typed) = match (whole.take(), &blank) {
                (Some(set), _) => set,
                (None, Some(blank)) => {
                    self.spend(layout_work(part.len()))?;
                    self.spend_bytes(copied)?;
                    let mut t = blank.clone();
                    let typed = Typed::of(part, own, vertical).with_forms(forms);
                    if let Some(run) = t.runs.first_mut() {
                        run.text.clone_from(&typed.text);
                    }
                    typed.direct(&mut t);
                    self.choose_signs(&typed, &mut t)?;
                    let mut layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t);
                    self.split_ligatures(&typed, &mut t, &mut layout, false)?;
                    t.cached_bounds = Some(layout.bounds);
                    let widths = widths.map(|w| w.part(stretch.codes.clone()));
                    let natural = MeasuredCodes::new(&typed, &layout, widths, size);
                    (t, natural, typed)
                }
                (None, None) => break,
            };
            // The type of a stretch has more runs than its blank when it has split ligatures.
            let mut kept_bytes = run_paint_bytes(&t);
            self.keep(kept_bytes.saturating_sub(copied))?;
            let own_moves = moves.get(stretch.codes.clone()).unwrap_or_default();
            if kept {
                super::file_fonts::mark(&mut t);
            }
            let over_spaces = typed.before_start(own_moves.iter().map(|m| m.0));
            let lead = stretch.lead + over_spaces + track(self, &mut t, &typed, own_moves, &natural, size, &mut kept_bytes)?;
            if lead != Vec2::ZERO {
                t.xf = Affine::translate(xf * Point::new(lead.x, lead.y) - xf * Point::ZERO) * t.xf;
            }
            let added = if draw == Draw::Path {
                self.type_path(&t)?;
                // The path has only the outlines of the type.
                self.unalloc(kept_bytes);
                true
            } else if self.push_type(t, !visible.is_empty())? {
                pushed += 1;
                true
            } else {
                self.unalloc(kept_bytes);
                false
            };
            if added {
                if visible.is_empty() {
                    shown.push(stretch.codes);
                } else {
                    shown.extend(stretch.codes.filter(|&i| visible.get(i) == Some(&true)).map(|i| i..i + 1));
                }
            }
        }
        Ok(pushed)
    }

    /// Adds type `t`, painted as in the document, to the art: the gradients and patterns of
    /// characters are placed in the type's own space. `noted`: whether its letters were noted as art
    /// when they were painted ([`Self::code_moves`]). Whether it was added.
    fn push_type(&mut self, mut t: TextObject, noted: bool) -> Res<bool> {
        // All of its runs are in the same paint.
        let colors = t.runs.first().map(|run| ColorCounts::of_paint(&run.style.fill)).unwrap_or_default();
        let to_type = t.xf.inverse();
        if to_type.is_finite() {
            for run in &mut t.runs {
                run.style.transform_placed_paints(to_type);
            }
        }
        // Its glyphs can reach past the bounds of its layout.
        let [a, b, c, d, ..] = t.xf.as_coeffs();
        let reach = t.first_style().size * a.hypot(b).max(c.hypot(d));
        let node = Node::new(NodeId(0), NodeKind::Text(Box::new(t)));
        let clips = match node.visual_bounds() {
            Some(area) => {
                let transfer = self.g.transfer.clone();
                // The functions set now can be newer than the letters.
                if noted {
                    self.g.transfer = None;
                }
                let clips = self.painted_clips(area.inflate(reach, reach));
                self.g.transfer = transfer;
                clips?
            }
            None => Some(self.g.clips.clone()),
        };
        let Some(clips) = clips else { return Ok(false) };
        Ok(self.out.push_colored(node, &clips, colors).is_some())
    }

    /// The glyph outlines of point type `t` added to the current path (`charpath`).
    fn type_path(&mut self, t: &TextObject) -> Res {
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        for g in &layout.glyphs {
            let mut o = g.outline.clone();
            o.apply_affine(t.xf);
            self.extend_path(o)?;
        }
        Ok(())
    }

    /// Glyph outline `o` added to the current path, unless the path would pass its most points. A
    /// `moveto` right before it only says where the type starts: the outline's own first move
    /// replaces it (PLRM 3rd ed., `moveto`), so it leaves no lone point in the path.
    fn extend_path(&mut self, o: craft_geom::BezPath) -> Res {
        use craft_geom::PathEl::MoveTo;
        if self.g.path.elements().len().saturating_add(o.elements().len()) > super::graphics::MAX_PATH {
            return Err(PsError::Limit("a path has too many points"));
        }
        if let (Some(MoveTo(_)), Some(MoveTo(_))) = (self.g.path.elements().last(), o.elements().first()) {
            self.g.path.pop();
        }
        self.g.path.extend(o);
        Ok(())
    }

    /// `kshow` between character `i` of `s` (its codes) and the next: its procedure run with the
    /// two codes and the current point at user point `pen` (PLRM 3rd ed., `kshow`: the procedure
    /// may change the current point, as kerning does) → how far it moved the point (user space).
    /// Nothing for other show operators or after the last character.
    fn kern<C: Copy + Into<i64>>(&mut self, spacing: &Spacing, s: &[C], i: usize, pen: Point) -> Res<Vec2> {
        let (Spacing::Kern(p), Some(&code), Some(&next)) = (spacing, s.get(i), s.get(i + 1)) else { return Ok(Vec2::ZERO) };
        self.g.cur = Some(self.xf() * pen);
        self.push(Obj::Int(code.into()))?;
        self.push(Obj::Int(next.into()))?;
        // The procedure sees the font the file set, not the one type in a CIDFont only named is
        // set in, and the current font is restored when it completes (PLRM 3rd ed., `kshow`).
        // A `kshow` the procedure runs sees the font the procedure set.
        let outer = self.kshow_font.take();
        let inner = match outer.clone() {
            Some(outer) => self.g.font.replace(outer),
            None => self.g.font.clone(),
        };
        let pending = self.out.swap_merge(None);
        let before = self.out.drawn.len();
        let r = self.call(p.clone());
        // Restore the pending path only if the procedure added no objects.
        let _ = self.out.swap_merge(if self.out.drawn.len() == before { pending } else { None });
        self.kshow_font = outer;
        self.g.font = inner;
        r?;
        Ok(self.user_point()? - pen)
    }

    /// [`Self::kern`] where glyphs are drawn as art: `kerned` gets where in the objects drawn the
    /// procedure put its own, for [`Self::group_shown`].
    fn kern_apart<C: Copy + Into<i64>>(&mut self, spacing: &Spacing, s: &[C], i: usize, pen: Point, kerned: &mut Vec<Range<usize>>) -> Res<Vec2> {
        let before = self.out.drawn.len();
        let moved = self.kern(spacing, s, i, pen);
        let after = self.out.drawn.len();
        if after > before {
            kerned.push(before..after);
        }
        moved
    }

    /// `s` in a font the file carries, drawn from the font's outlines at the current point (one
    /// group), spaced as `spacing` says: some of its glyphs stand for no character, or can't go into
    /// the font kept from the file ([`Self::keep_file_glyphs`]).
    fn show_type42_outlines(&mut self, data: &Embedded, glyphs: &[Plain], s: &[u8], spacing: &Spacing, at: Point, f1: Affine) -> Res {
        // The moves, checked before anything is painted: moves that overflow (two `1e308`
        // numbers in `xshow`) are an error, as in `show_plain`, not glyphs at infinity.
        let mut pen = at;
        for (i, (g, &code)) in glyphs.iter().zip(s).enumerate() {
            pen += spacing.advance(i, i64::from(code), f1 * Point::new(g.width, 0.0) - f1 * Point::ZERO);
            if !(pen.x.is_finite() && pen.y.is_finite()) {
                return ps_err("undefinedresult", "a show");
            }
        }
        let start = self.out.drawn.len();
        let mut kerned = Vec::new();
        let mut text = String::new();
        let mut pen = at;
        for (i, (g, &code)) in glyphs.iter().zip(s).enumerate() {
            if g.draws()
                && let Some((outline, _)) = self.carried_glyph(data, g.gid, Draw::Fill)?
            {
                self.type42_paint(outline, pen, f1, Draw::Fill)?;
            }
            let d = spacing.advance(i, i64::from(code), f1 * Point::new(g.width, 0.0) - f1 * Point::ZERO);
            // `kshow`'s procedure moves the point as it runs, so its moves are checked as they come.
            let d = d + self.kern_apart(spacing, s, i, pen + d, &mut kerned)?;
            pen += d;
            if !(pen.x.is_finite() && pen.y.is_finite()) {
                return ps_err("undefinedresult", "a show");
            }
            text.extend(g.ch);
        }
        self.g.cur = Some(self.xf() * pen);
        let name = self.glyph_group_name(text);
        self.group_shown(start, kerned, &name);
        Ok(())
    }

    /// The name of a group of glyphs that show `text`: `text`, or the current font's name when no character is known.
    fn glyph_group_name(&self, text: String) -> String {
        if !text.trim().is_empty() {
            return text;
        }
        let name = self.g.font.as_ref().and_then(|f| f.borrow().get(&Key::name("FontName")).and_then(font_name));
        name.map_or(text, |name| name.to_string())
    }

    /// Glyph outline `outline` (glyph space) under font matrix `fm` at user point `at`: filled, or
    /// added to the current path (`charpath`).
    fn type42_paint(&mut self, outline: craft_geom::BezPath, at: Point, fm: Affine, paint: Draw) -> Res {
        // Measuring a glyph reads its outline too, so `stringwidth` in a loop pays for it.
        self.spend_outline(outline.elements().len())?;
        self.paint_outline(outline, at, fm, paint)
    }

    /// Glyph `gid` of font program `data`: its outline and advance width, in ems (y up), or `None`
    /// when it can't be read. Unsupported TrueType outlines are empty and warn when a
    /// glyph needs its outline: for a fill that puts art in the document ([`Self::paints`]), or for
    /// the current path once that is painted, measured or used ([`GState::path_unsure`]).
    /// What reading it goes through is counted against the operation budget:
    /// a TrueType glyph's components and points before it is drawn ([`super::type42::glyph_ops`]),
    /// since its outline doesn't show the components that draw nothing, and the bytes of a Type 1
    /// glyph's charstrings after they are run. The outline's own elements are counted by
    /// [`Self::spend_outline`].
    pub(super) fn carried_glyph(&mut self, data: &Embedded, gid: u32, draw: Draw) -> Res<Option<(craft_geom::BezPath, f64)>> {
        if let Embedded::TrueType(font) = data {
            if font.drawn(gid) {
                self.spend(super::type42::glyph_ops(&font.data, gid, self.ops_left()))?;
            } else {
                self.note_drawn(Unsure { undrawn: true, ..Unsure::default() }, draw);
            }
        }
        let glyph = data.glyph(gid);
        self.spend(data.take_work())?;
        Ok(glyph)
    }

    /// Count a glyph outline of `elements` path elements against the operation budget.
    pub(super) fn spend_outline(&mut self, elements: usize) -> Res {
        self.spend((elements as u64).saturating_add(16))
    }

    /// [`Self::type42_paint`] for an outline that is already counted ([`Self::cid_glyph`]).
    fn paint_outline(&mut self, mut outline: craft_geom::BezPath, at: Point, fm: Affine, paint: Draw) -> Res {
        if paint == Draw::No {
            return Ok(());
        }
        outline.apply_affine(self.xf() * Affine::translate(at.to_vec2()) * fm);
        if paint == Draw::Fill {
            return self.fill_path(outline, craft_geom::FillRule::NonZero);
        }
        self.extend_path(outline)
    }

    /// `charpath`: the glyph outlines of `s` added to the path.
    fn char_path(&mut self, s: &[u8]) -> Res {
        self.holding_codes(s, |it| it.codes_path(s))
    }

    /// [`Self::char_path`], its codes counted against the memory budget.
    fn codes_path(&mut self, s: &[u8]) -> Res {
        if let Some(named) = self.named_cid_type(s)? {
            return self.show_named_cid(&named, &Spacing::Plain, Draw::Path);
        }
        if let Some(glyphs) = self.composite_glyphs(s)? {
            let mut rest = glyphs.as_slice();
            while let Some(g) = rest.first() {
                let mut n = 1;
                if let Some((named, run)) = missing_cid_run(rest) {
                    self.show_named_cid(&named, &Spacing::Plain, Draw::Path)?;
                    n = run;
                } else {
                    let at = self.user_point()?;
                    let w = self.composite_glyph(g, at, Draw::Path)?;
                    self.g.cur = Some(self.xf() * (at + w));
                }
                rest = rest.get(n..).unwrap_or_default();
            }
            return Ok(());
        }
        if let Some((data, glyphs)) = self.type42_plain(s)? {
            let (_, f1) = self.font()?;
            let mut pen = self.user_point()?;
            for g in &glyphs {
                if g.draws()
                    && let Some((outline, _)) = self.carried_glyph(&data, g.gid, Draw::Path)?
                {
                    self.type42_paint(outline, pen, f1, Draw::Path)?;
                }
                pen += f1 * Point::new(g.width, 0.0) - f1 * Point::ZERO;
            }
            self.g.cur = Some(self.xf() * pen);
            return Ok(());
        }
        let at = self.user_point()?;
        self.set_type(s, at, Draw::Path).map(drop)
    }

    /// The glyph outlines of type set at user point `at` ([`Self::set_text`]) added to the path, and the current
    /// point moved past it.
    fn outline_type(&mut self, (t, layout, moved): (TextObject, TextLayout, Vec2), at: Point) -> Res {
        for g in &layout.glyphs {
            let mut o = g.outline.clone();
            o.apply_affine(t.xf);
            self.extend_path(o)?;
        }
        self.g.cur = Some(self.xf() * (at + moved));
        Ok(())
    }
}

/// The bytes of the characters of `typed` that share a glyph of `layout` with a letter of another code, in
/// order, with neighboring ones together.
fn ligatures_across_codes(typed: &Typed, layout: &TextLayout) -> Vec<Range<usize>> {
    use vectorcraft_text::retype::is_nonspacing_mark;

    let starts: HashSet<usize> = layout.glyphs.iter().map(|g| g.byte).collect();
    let mut found: Vec<Range<usize>> = Vec::new();
    let mut add = |bytes: Range<usize>| match found.last_mut() {
        Some(last) if last.end == bytes.start => last.end = bytes.end,
        _ => found.push(bytes),
    };
    // The first byte of the characters that share a glyph, whether a code starts inside them, and
    // whether a letter follows that start.
    let (mut from, mut crossed, mut joined) = (0, false, false);
    for ((byte, c), start) in typed.text.char_indices().zip(typed.code_starts()) {
        if byte == 0 || starts.contains(&byte) {
            if joined {
                add(from..byte);
            }
            (from, crossed, joined) = (byte, false, false);
        } else {
            crossed |= start;
            joined |= crossed && !is_nonspacing_mark(c);
        }
    }
    if joined {
        add(from..typed.text.len());
    }
    found
}

/// `runs` with the style of the characters in `ranges`, which are in order and don't overlap, changed by
/// `change`, which is called once for each of them in a run. The room for the new runs and then each copy of
/// their paint are counted ([`Interp::keep`]) before they are made, and added to `held`. When `held` counts
/// `runs`, the paint of each of them stops counting once its copies replace it, and their room at the end.
fn with_style(
    interp: &mut Interp<'_>,
    runs: Vec<vectorcraft_doc::TextRun>,
    ranges: &[Range<usize>],
    mut change: impl FnMut(&mut CharStyle),
    held: &mut usize,
) -> Res<Vec<vectorcraft_doc::TextRun>> {
    // What still counts of `runs`.
    let mut replaced = *held;
    let counted = replaced > 0;
    let most = runs.len() + ranges.len() * 2;
    let room = most * size_of::<vectorcraft_doc::TextRun>();
    interp.keep(room)?;
    *held += room;
    let mut out = Vec::with_capacity(most);
    let mut ranges = ranges.iter().peekable();
    let mut at = 0;
    for run in runs {
        let paint = paint_bytes(&run.style.fill);
        let copied = size_of::<vectorcraft_doc::TextRun>() + paint;
        let end = at + run.text.len();
        let mut from = at;
        while from < end {
            while ranges.next_if(|r| r.end <= from).is_some() {}
            let (to, inside) = match ranges.peek() {
                Some(r) if r.start <= from => (r.end.min(end), true),
                Some(r) => (r.start.min(end), false),
                None => (end, false),
            };
            interp.spend_bytes(copied)?;
            interp.keep(paint)?;
            *held += paint;
            let mut style = run.style.clone();
            if inside {
                change(&mut style);
            }
            let text = run.text.get(from - at..to - at).unwrap_or_default().to_string();
            out.push(vectorcraft_doc::TextRun { text, style, inline: run.inline.clone() });
            from = to;
        }
        at = end;
        drop(run);
        if counted {
            interp.unalloc(paint);
            *held -= paint;
            replaced -= paint;
        }
    }
    interp.unalloc(replaced);
    *held -= replaced;
    Ok(out)
}

/// How far type at size `size` in a font of matrix `f1`, laid out as `layout`, moves the current point (user
/// space): by its advances, down the column when `vertical`.
fn layout_move(f1: Affine, layout: &TextLayout, size: f64, vertical: bool) -> Vec2 {
    let adv = layout.glyphs.iter().map(|g| g.advance).sum::<f64>() / size;
    let moved = if vertical { Point::new(0.0, -adv) } else { Point::new(adv, 0.0) };
    f1 * moved - f1 * Point::ZERO
}

/// The operations laying out type of `len` bytes counts as. It costs about as much as 300, and 64
/// more a character (measured), so `{ (a) stringwidth pop pop } loop` or `cshow` on a long string
/// ends within the budget like any other loop instead of running for minutes.
fn layout_work(len: usize) -> u64 {
    (len as u64).saturating_mul(64).saturating_add(300)
}

/// Is any glyph of `layout`, type `t` laid out, wider or narrower than its font says: did the font
/// kern it? Glyphs that take no room (combining marks) and stand-ins for missing ones aren't kerned.
fn kerned(layout: &TextLayout, t: &TextObject) -> bool {
    let db = vectorcraft_text::FontDb::global();
    let mut face: Option<Arc<vectorcraft_text::FontFace>> = None;
    layout.glyphs.iter().any(|g| {
        if g.gid == 0 || g.advance == 0.0 {
            return false;
        }
        if face.as_ref().is_none_or(|f| f.id() != g.font_id) {
            face = db.face_by_id(g.font_id);
        }
        let (Some(f), Some(run)) = (&face, t.runs.get(g.run)) else { return false };
        let size = run.style.size;
        (f.advance(g.gid) * size / f.units_per_em().max(1e-9) - g.advance).abs() > size * 1e-6
    })
}

/// Gives every run of `t` the Kerning `kerning` (automatic when `None`).
fn set_kerning(t: &mut TextObject, kerning: Option<f64>) {
    for run in &mut t.runs {
        run.style.kerning = kerning;
    }
}

/// Do letters with `tracking` (thousandths of an em) after each stand evenly apart, give or take
/// the rounding of the file's numbers? What follows the last moves none of them.
fn even(tracking: &[f64]) -> bool {
    let between = tracking.split_last().map_or(tracking, |(_, b)| b);
    let (min, max) = between.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), t| (lo.min(*t), hi.max(*t)));
    between.is_empty() || max - min <= 4.0
}

/// Do letters with `tracking` after each stand as if they had none, give or take the rounding of
/// the file's numbers?
fn untracked(tracking: &[f64]) -> bool {
    tracking.split_last().is_none_or(|(_, between)| between.iter().all(|t| t.abs() <= 2.0))
}

/// How often `tracking` changes from one letter to the next, but for what follows the last.
fn changes(tracking: &[f64]) -> usize {
    let between = tracking.split_last().map_or(tracking, |(_, b)| b);
    between.windows(2).filter(|w| w[0] != w[1]).count()
}

/// The state a glyph sees before `kshow` runs the procedure for the following glyph.
struct KernAppearance {
    _live: Live,
    ctm: Affine,
    paint: Paint,
    shading: Option<(DictRef, Affine)>,
    clips: Vec<Arc<Clip>>,
    null: bool,
}

impl KernAppearance {
    fn capture(interp: &mut Interp<'_>) -> Res<Self> {
        let copied = paint_bytes(&interp.g.paint) + std::mem::size_of_val(interp.g.clips.as_slice());
        interp.spend_bytes(copied)?;
        let live = Live::new(copied);
        interp.tick()?;
        Ok(Self {
            _live: live,
            ctm: interp.g.ctm,
            paint: interp.g.paint.clone(),
            shading: interp.g.shading.clone(),
            clips: interp.g.clips.clone(),
            null: interp.g.null,
        })
    }

    /// Does a letter drawn in this state show?
    fn shows(&self) -> bool {
        !self.paint.is_none() && !self.null
    }

    /// Are the matrix, the paint, the ends of its gradient and the clips of this state those of `other`?
    fn draws_as(&self, other: &Self) -> bool {
        let ends = |state: &Self| state.shading.as_ref().map(|(sh, m)| (ends_key(sh), *m));
        self.ctm == other.ctm
            && self.paint == other.paint
            && ends(self) == ends(other)
            && self.clips.iter().map(|c| c.id).eq(other.clips.iter().map(|c| c.id))
    }

    /// Run `f` in the state `appearance`, or in the state `interp` is in when that is `None`.
    fn apply_if<'a, R>(appearance: Option<Self>, interp: &mut Interp<'a>, f: impl FnOnce(&mut Interp<'a>) -> R) -> R {
        match appearance {
            Some(appearance) => appearance.apply(interp, f),
            None => f(interp),
        }
    }

    fn apply<'a, R>(mut self, interp: &mut Interp<'a>, f: impl FnOnce(&mut Interp<'a>) -> R) -> R {
        self.swap(&mut interp.g);
        let result = f(interp);
        self.swap(&mut interp.g);
        result
    }

    fn swap(&mut self, state: &mut GState) {
        std::mem::swap(&mut self.ctm, &mut state.ctm);
        std::mem::swap(&mut self.paint, &mut state.paint);
        std::mem::swap(&mut self.shading, &mut state.shading);
        std::mem::swap(&mut self.clips, &mut state.clips);
        std::mem::swap(&mut self.null, &mut state.null);
    }
}

/// The states of the letters of a `kshow`, taken out first letter first.
pub(super) struct KernAppearances {
    states: VecDeque<KernAppearance>,
    /// Counts the room of `states`, which stays whole when a state is taken out.
    room: Live,
}

impl KernAppearances {
    pub(super) fn new() -> Self {
        Self { states: VecDeque::new(), room: Live::new(0) }
    }

    /// Whether each code has paint or adds an outline, and the state of the first letter. The other states
    /// are released.
    fn into_visibility(mut self, draw: Draw) -> (Vec<bool>, Option<KernAppearance>) {
        let visible = self.states.iter().map(|state| draw == Draw::Path || state.shows()).collect();
        (visible, self.states.pop_front())
    }

    /// Does a letter that shows have another matrix, paint or clip than the first one, or is the first one
    /// hidden? Letters in one text object have the state of the first.
    fn differ(&self) -> bool {
        let Some(first) = self.states.front() else { return false };
        self.states.iter().any(|letter| letter.shows() && !(first.shows() && letter.draws_as(first)))
    }

    /// Keep the state that `interp` is in for the next letter.
    pub(super) fn capture(&mut self, interp: &mut Interp<'_>) -> Res {
        // Full, the room doubles. It counts before it is made: the capture checks the memory limit.
        let more = if self.states.len() == self.states.capacity() { self.states.len().max(4) } else { 0 };
        self.room.grow(more * std::mem::size_of::<KernAppearance>());
        let state = KernAppearance::capture(interp)?;
        self.states.reserve_exact(more);
        self.states.push_back(state);
        Ok(())
    }

    /// Take out the state of the next letter.
    fn next(&mut self) -> Option<KernAppearance> {
        self.states.pop_front()
    }

    /// Take out the states of all letters but keep their room → how many there were.
    #[cfg(test)]
    pub(super) fn take_all(&mut self) -> usize {
        std::iter::from_fn(|| self.next()).count()
    }
}

/// How a show operator spaces its glyphs (Type 3 fonts; type in other fonts is laid out as point
/// type).
enum Spacing {
    /// By their widths.
    Plain,
    /// `ashow`, `widthshow`, `awidthshow`: by their widths plus a displacement, and another for one
    /// character code.
    Add(Vec2, Option<(i64, Vec2)>),
    /// `xshow`, `yshow`, `xyshow` (the operator): by the numbers given.
    Widths(Vec<f64>, Op),
    /// `kshow`: by their widths, the procedure run between each two.
    Kern(Obj),
}

/// A glyph of a Type 3 font, by character code or by name (`glyphshow`).
enum Glyph {
    Code(u8),
    Name(Rc<str>),
}

impl Spacing {
    /// Does `kshow`'s procedure run between two of `codes`?
    fn runs_between(&self, codes: &Decoded) -> bool {
        matches!(self, Self::Kern(_)) && codes.codes.len() > 1
    }

    /// How far glyph `i` (character code `code`, width `w`) moves the current point.
    fn advance(&self, i: usize, code: i64, w: Vec2) -> Vec2 {
        match self {
            Self::Plain | Self::Kern(_) => w,
            Self::Add(a, c) => w + *a + c.filter(|(ch, _)| *ch == code).map_or(Vec2::ZERO, |(_, v)| v),
            Self::Widths(v, op) => {
                let n = |k: usize| v.get(k).copied();
                match op {
                    Op::XShow => n(i).map(|x| Vec2::new(x, 0.0)),
                    Op::YShow => n(i).map(|y| Vec2::new(0.0, y)),
                    _ => n(2 * i).zip(n(2 * i + 1)).map(|(x, y)| Vec2::new(x, y)),
                }
                .unwrap_or(w)
            }
        }
    }
}

/// A character of a composite font: the descendant font that draws it, its code there (its last
/// byte for a CID), its CID and the notdef mapping's (`FMapType` 9), the composite font's matrix
/// (over the descendant's own) and whether it is set vertically (`WMode` 1).
#[derive(Clone)]
struct Mapped {
    font: DictRef,
    /// The byte that picked the descendant (the font number).
    pick: u8,
    code: u8,
    /// The glyph name a CMap maps the character to, when the font's encoding has no code for it.
    name: Option<Rc<str>>,
    cid: Option<(u32, Option<(DictRef, u32)>)>,
    /// The characters shown in a CIDFont the file only names, with the fallback font if used
    /// ([`Interp::missing_cid_unicode`]).
    text: Option<(Option<DictRef>, String)>,
    outer: Affine,
    vertical: bool,
    /// The value of the character's code in the shown string (what `kshow` gives its procedure).
    value: u32,
    /// Whether the character may differ from the file's.
    unsure: Unsure,
}

impl Mapped {
    /// The descendant whose name and metrics are used when setting this character as type.
    fn text_font(&self) -> &DictRef {
        self.text.as_ref().and_then(|(font, _)| font.as_ref()).unwrap_or(&self.font)
    }

    /// Whether named type uses a different descendant from the character's own.
    fn uses_fallback_text(&self) -> bool {
        !self.text_font().same(&self.font)
    }

    /// The last byte of the character's code in the shown string (what `cshow` gives its procedure).
    fn last(&self) -> u8 {
        (self.value & 0xff) as u8
    }
}

/// Type in a CIDFont only named ([`Interp::named_cid_type`]): its codes with their characters, the
/// font it is set in, whether it runs down a column, which of its codes move the point one em, and
/// whether the characters of each code may differ from the file's.
struct NamedCid {
    codes: Decoded,
    font: DictRef,
    vertical: bool,
    ems: Ems,
    unsure: Vec<Unsure>,
}

impl NamedCid {
    /// Combine uncertainty for the codes [`Interp::show_codes`] gives as `shown`: those in the text
    /// objects or outlines made of these, and those that stand for no character where they would
    /// show. Spaces count only when an object keeps them, because whitespace alone adds none.
    fn drawn_unsure(&self, shown: &[Range<usize>]) -> Unsure {
        let mut unsure = Unsure::default();
        for codes in shown {
            unsure.include(Unsure::together(self.unsure.get(codes.clone()).unwrap_or_default()));
        }
        unsure
    }
}

/// The codes of type in a CIDFont only named that move the point one em, the default displacement
/// of a CIDFont whose metrics the file doesn't give (PDF Reference 1.7, §5.6.3, `DW` and `DW2`).
/// The others move it by their characters' advances.
#[derive(Clone, Copy, PartialEq)]
enum Ems {
    /// None (over a predefined CMap, where a code without a character doesn't move the point).
    None,
    /// Those without a character (over the Identity CMaps and the file's own).
    Blank,
    /// All (down a column, or in a CMap VectorCraft can't read).
    All,
}

impl Ems {
    /// The width in ems of a code standing for `n` characters, `None` for its characters' advances.
    fn width(self, n: usize) -> Option<f64> {
        (self == Self::All || (self == Self::Blank && n == 0)).then_some(1.0)
    }
}

/// A `cshow` procedure running over a composite font's type ([`Interp::named_cshow`],
/// [`Interp::composite_cshow`]): the descendant it sees as current, the composite font `rootfont`
/// gives while that descendant is current, and the code it was given: over a CIDFont only named,
/// its type; over a composite font the file carries, the character it maps to.
pub(super) struct CShowFont {
    selected: DictRef,
    root: DictRef,
    code: Option<NamedCid>,
    mapped: Option<Mapped>,
}

/// What drawing a glyph does with it.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Draw {
    /// Uses its outline for fill (`show`), including when keeping it in the file's font.
    Fill,
    /// Adds its outline to the current path (`charpath`).
    Path,
    /// Reads the glyph for measurement (`stringwidth`) or checks that it exists.
    No,
}

/// Is all of `n` painted with `paint`?
fn painted_with(n: &Node, paint: &Paint) -> bool {
    match n.children() {
        Some(children) => children.iter().all(|c| painted_with(c, paint)),
        // Type has its gradient placed in its own space.
        None => match &n.kind {
            NodeKind::Text(t) => t.runs.iter().all(|r| {
                let mut placed = CharStyle { fill: r.style.fill.clone(), ..CharStyle::default() };
                placed.transform_placed_paints(t.xf);
                placed.snap_placed_paints(&CharStyle { fill: paint.clone(), ..CharStyle::default() });
                placed.fill == *paint
            }),
            // An image or a mesh has colors of its own, and no items.
            _ => !n.appearance.items.is_empty() && n.appearance.items.iter().all(|i| i.paint() == paint),
        },
    }
}

/// The size of type whose em `m` maps onto the document; `None` when it is out of the range type
/// is set at.
fn type_size(m: Affine) -> Option<f64> {
    Some(m.determinant().abs().sqrt()).filter(|size| size.is_finite() && *size > 1e-3 && *size < 1e5)
}

/// The characters at the start of `glyphs` that are in one CIDFont the file only names and have
/// characters to set, as type, and how many they are.
fn missing_cid_run(glyphs: &[Mapped]) -> Option<(NamedCid, usize)> {
    let first = glyphs.first()?;
    let n = glyphs
        .iter()
        .take_while(|g| g.text.is_some() && g.text_font().same(first.text_font()) && g.uses_fallback_text() == first.uses_fallback_text())
        .count();
    Some((missing_cid_text(glyphs.get(..n)?)?, n))
}

/// `glyphs`, all in one CIDFont the file only names, as type in that CIDFont under the composite
/// font's matrix; `None` when there are none.
fn missing_cid_text(glyphs: &[Mapped]) -> Option<NamedCid> {
    let g = glyphs.first()?;
    let descendant = g.text_font();
    let mut font = Dict::new();
    {
        let f = descendant.borrow();
        if let Some(name) = f.get(&Key::name("CIDFontName")).or_else(|| f.get(&Key::name("FontName"))) {
            font.insert(Key::name("FontName"), name.clone());
        }
    }
    font.insert(Key::name("FontType"), Obj::Int(0));
    font.insert(Key::name("FMapType"), Obj::Int(9));
    font.insert(Key::name("FontMatrix"), matrix_obj(g.outer));
    font.insert(Key::name("FDepVector"), Obj::array(vec![Obj::Dict(descendant.clone())]));
    let ems = if g.vertical { Ems::All } else { Ems::Blank };
    let mut codes = Decoded::default();
    let mut unsure = Vec::with_capacity(glyphs.len());
    for g in glyphs {
        codes.push(g.value, g.text.iter().flat_map(|(_, t)| t.chars()));
        unsure.push(Unsure { no_font: g.text.is_none(), ..g.unsure });
    }
    Some(NamedCid { codes, font: DictRef::new(font), vertical: g.vertical, ems, unsure })
}

/// Font `f`'s `FontType`.
fn font_type(f: &Dict) -> Option<f64> {
    f.get(&Key::name("FontType")).and_then(Obj::as_num)
}

/// Font `f`'s matrix, `default` times the identity when it has none.
fn font_matrix(f: &Dict, default: f64) -> Affine {
    f.get(&Key::name("FontMatrix")).and_then(|o| o.items().and_then(|i| matrix_of(&i.borrow()))).unwrap_or(Affine::scale(default))
}

/// The entry of a scaled copy of a CIDFont that holds the glyph units an em of the CIDFont it was
/// made from ([`cid_units`]): the copy's matrix has the size in it too.
const GLYPH_UNITS: &str = "GlyphUnits";

/// Font `f`'s glyph units in its matrix's space: Type 1 glyphs are in 1000-unit space; a Type 42
/// font's glyph space is one unit an em (its FontMatrix, usually the identity, is already the
/// em's). For a CIDFont, see [`cid_units`].
fn units(f: &Dict) -> f64 {
    if font_type(f) == Some(42.0) {
        1.0
    } else if f.contains_key(&Key::name("CIDFontType")) {
        cid_units(f)
    } else {
        1000.0
    }
}

/// CIDFont `f`'s matrix, or the one of its type when it has none: Type 2 CIDFonts, like Type 42
/// fonts, are in ems, Type 0 in 1000-unit space.
fn cid_matrix(f: &Dict) -> Affine {
    let type2 = f.get(&Key::name("CIDFontType")).and_then(Obj::as_num) == Some(2.0);
    font_matrix(f, if type2 { 1.0 } else { 0.001 })
}

/// The glyph units an em of CIDFont `f`: those its matrix makes one unit of text space (one for a
/// Type 2 CIDFont, its units an em for one from a FontSet's Compact Font Format data), or for a
/// scaled copy those of the CIDFont it was made from ([`GLYPH_UNITS`]).
fn cid_units(f: &Dict) -> f64 {
    if let Some(units) = f.get(&Key::name(GLYPH_UNITS)).and_then(Obj::as_num).filter(|u| (1e-9..=1e9).contains(u)) {
        return units;
    }
    let scale = cid_matrix(f).determinant().abs().sqrt();
    if scale.is_finite() && scale > 1e-9 {
        1.0 / scale
    } else if f.get(&Key::name("CIDFontType")).and_then(Obj::as_num) == Some(2.0) {
        1.0
    } else {
        1000.0
    }
}

/// Font `f`'s matrix over its em: without a matrix, a Type 42 font or a Type 2 CIDFont is in ems.
fn em_matrix(f: &Dict) -> Affine {
    let units = units(f);
    font_matrix(f, if units == 1.0 { 1.0 } else { 0.001 }) * Affine::scale(units)
}

/// A descendant that can provide a CID glyph.
fn cid_descendant(font: &Obj) -> Option<&DictRef> {
    let Obj::Dict(d) = font else { return None };
    d.borrow().contains_key(&Key::name("CIDFontType")).then_some(d)
}

impl Interp<'_> {
    /// The characters of `s` in the current font when it is a composite font with the 8/8 mapping
    /// (`FMapType` 2: a byte picking the descendant through `Encoding` and `FDepVector`, then the
    /// code in it: PLRM 3rd ed., §5.10.1 "Type 0 Font Dictionaries") or a CMap (`FMapType` 9:
    /// codes mapped to a descendant and a CID, §5.11.5); `None` for other fonts and mappings,
    /// which are set as type in the font of the composite font's name.
    fn composite_glyphs(&mut self, s: &[u8]) -> Res<Option<Vec<Mapped>>> {
        // Inside a `cshow` procedure over a composite font the file carries, with the descendant
        // it selected current, the one byte the procedure was given stands for the character its
        // code maps to: a CMap's CID, base-font code or glyph name. In a CIDFont any other string
        // is a `rangecheck` error (PLRM 3rd ed., `cshow`: the glyph of the selected CID); in a
        // base font it is shown as it is.
        if let Some(c) = self.cshow.as_ref()
            && let Some(mapped) = c.mapped.as_ref()
            && self.g.font.as_ref().is_some_and(|f| f.same(&c.selected))
        {
            if s == [mapped.last()] {
                return Ok(Some(vec![mapped.clone()]));
            }
            if mapped.cid.is_some() {
                return ps_err("rangecheck", "a string shown in cshow");
            }
        }
        let Some(font) = self.g.font.clone() else { return Ok(None) };
        let map = {
            let f = font.borrow();
            if font_type(&f) != Some(0.0) {
                return Ok(None);
            }
            f.get(&Key::name("FMapType")).and_then(Obj::as_num)
        };
        if map == Some(9.0) {
            return self.cid_chars(&font, s).map(Some);
        }
        if map != Some(2.0) {
            return Ok(None);
        }
        // The scan visits every byte pair, also those that map to no glyph and so cost nothing
        // further: charged by the string's length first, so a long string of unmapped characters
        // shown in a loop runs out of the budget.
        self.spend(s.len() as u64)?;
        let f = font.borrow();
        let (Some(encoding), Some(fonts)) =
            (f.get(&Key::name("Encoding")).and_then(|e| e.items().cloned()), f.get(&Key::name("FDepVector")).and_then(|e| e.items().cloned()))
        else {
            return Ok(None);
        };
        let (encoding, fonts) = (encoding.borrow(), fonts.borrow());
        let outer = font_matrix(&f, 1.0);
        let mut out = Vec::with_capacity(s.len() / 2);
        for &[pick, code] in s.as_chunks::<2>().0 {
            let index = encoding.get(usize::from(pick)).and_then(Obj::as_num).filter(|i| *i >= 0.0 && i.fract() == 0.0);
            // A character whose descendant is missing (or not a base font) shows nothing.
            if let Some(Obj::Dict(d)) = index.and_then(|i| fonts.get(i as usize))
                && font_type(&d.borrow()) != Some(0.0)
            {
                let value = u32::from(pick) * 256 + u32::from(code);
                out.push(Mapped {
                    font: d.clone(),
                    pick,
                    code,
                    name: None,
                    cid: None,
                    text: None,
                    outer,
                    vertical: false,
                    value,
                    unsure: Unsure::default(),
                });
            }
        }
        Ok(Some(out))
    }

    /// The characters of `s` in `FMapType` 9 font `font`: its CMap's codes, each a CID in the
    /// descendant `FDepVector` gives its font number (PLRM 3rd ed., §5.11.5), with the characters
    /// it stands for in a descendant the file only names.
    fn cid_chars(&mut self, font: &DictRef, s: &[u8]) -> Res<Vec<Mapped>> {
        let (cmap, fonts, outer, wmode) = {
            let f = font.borrow();
            let fonts = f.get(&Key::name("FDepVector")).and_then(Obj::items);
            self.spend(fonts.map_or(0, |i| i.len()) as u64)?;
            let fonts = fonts.map(|i| i.to_vec()).unwrap_or_default();
            let wmode = f.get(&Key::name("WMode")).and_then(Obj::as_num);
            (f.get(&Key::name("CMap")).cloned(), fonts, font_matrix(&f, 1.0), wmode)
        };
        let Some(Obj::Dict(cmap)) = cmap else { return Ok(vec![]) };
        let vertical = wmode.or_else(|| cmap.borrow().get(&Key::name("WMode")).and_then(Obj::as_num)) == Some(1.0);
        let map = self.cmap(&cmap)?;
        // Decoding stops when it would pass the budget left, which `spend` then reports.
        let (mut chars, work) = map.decode(s, self.ops_left().saturating_mul(64));
        // Each code is compared with the CMap's ranges and mappings until one matches.
        self.spend((s.len() as u64).saturating_add(work / 64))?;
        for c in &mut chars {
            if let Some(Base::Name(name)) = &c.base {
                self.spend_encoding(name)?;
            }
            if c.cid.is_none()
                && let Some((number, cid)) = c.notdef.take()
                && matches!(fonts.get(number), Some(Obj::Dict(_)))
            {
                c.font = number;
                c.cid = Some(cid);
            }
        }
        // Each descendant the string uses that the file only names, with its CID → Unicode CMap. One
        // without that CMap still sets the characters that a Unicode CMap's codes are.
        let mut tables = std::collections::BTreeMap::new();
        let used = chars.iter().filter(|c| c.base.is_none()).flat_map(|c| std::iter::once(c.font).chain(c.notdef.map(|(font, _)| font)));
        for number in used {
            if let std::collections::btree_map::Entry::Vacant(slot) = tables.entry(number)
                && let Some(Obj::Dict(d)) = fonts.get(number)
            {
                // At a size type isn't set at (0, say), its characters are left out.
                let sets = {
                    let d = d.borrow();
                    type_size(self.xf() * outer * em_matrix(&d)).is_some()
                };
                slot.insert(if sets && self.missing_cid_font(d) { Some(self.missing_cid_unicode(d, &cmap, number)?) } else { None });
            }
        }
        let text_for = |font: usize, cid: u32, source: Option<char>| {
            let unicode = tables.get(&font)?.as_ref()?;
            match source {
                Some(c) => (!c.is_control()).then(|| c.to_string()),
                None => super::predefined_cmap::cid_text(unicode.as_ref()?, cid),
            }
        };
        let mut glyphs = Vec::with_capacity(chars.len());
        let mut all_unsure = Unsure { unmapped: chars.iter().any(|c| c.known == Known::Not), ..Unsure::default() };
        let notdef_name: Rc<str> = Rc::from(".notdef");
        for c in chars {
            // Set below, once the font its text is in is known.
            let unsure = Unsure::default();
            let glyph = match (fonts.get(c.font), c.base) {
                // A base font's code, or its glyph name (at the code its encoding gives it, if any).
                (Some(Obj::Dict(d)), Some(Base::Code(code))) => {
                    Some(Mapped { font: d.clone(), pick: 0, code, name: None, cid: None, text: None, outer, vertical, value: c.value, unsure })
                }
                (Some(Obj::Dict(d)), Some(Base::Name(name))) => {
                    let code = encoded(&d.borrow(), &name);
                    let name = code.is_none().then_some(name);
                    let code = code.unwrap_or(0);
                    Some(Mapped { font: d.clone(), pick: 0, code, name, cid: None, text: None, outer, vertical, value: c.value, unsure })
                }
                // A code without a character mapping in a base font takes its `.notdef` glyph.
                (Some(Obj::Dict(d)), None) if !d.borrow().contains_key(&Key::name("CIDFontType")) => Some(Mapped {
                    font: d.clone(),
                    pick: 0,
                    code: 0,
                    name: Some(notdef_name.clone()),
                    cid: None,
                    text: None,
                    outer,
                    vertical,
                    value: c.value,
                    unsure,
                }),
                (Some(Obj::Dict(d)), None) => {
                    let notdef = c.notdef.and_then(|(number, cid)| Some((cid_descendant(fonts.get(number)?)?.clone(), cid)));
                    let cid = c.cid.unwrap_or(0);
                    let text = text_for(c.font, cid, c.unicode).map(|t| (None, t)).or_else(|| {
                        let (number, cid) = c.notdef?;
                        Some((Some(notdef.as_ref()?.0.clone()), text_for(number, cid, None)?))
                    });
                    Some(Mapped {
                        font: d.clone(),
                        pick: 0,
                        code: (cid & 0xff) as u8,
                        name: None,
                        cid: Some((cid, notdef)),
                        text,
                        outer,
                        vertical,
                        value: c.value,
                        unsure,
                    })
                }
                _ => None,
            };
            let Some(mut g) = glyph else { continue };
            self.resolve_cid_notdef(&mut g, c.notdef.and_then(|(number, _)| fonts.get(number)), &notdef_name)?;
            // Text from a notdef descendant still needs the stand-in warning.
            let own_unicode = c.unicode.is_some() && matches!(&g.text, Some((None, _)));
            g.unsure = Unsure { near: c.known == Known::Nearly && !own_unicode, unmapped: c.known == Known::Not, ..Unsure::default() };
            all_unsure.include(g.unsure);
            glyphs.push(g);
        }
        self.note_read(all_unsure);
        Ok(glyphs)
    }

    /// A missing CID can use named fallback text or a base font's `.notdef` glyph.
    fn resolve_cid_notdef(&mut self, g: &mut Mapped, notdef_font: Option<&Obj>, notdef_name: &Rc<str>) -> Res<()> {
        let Some((cid, _)) = &g.cid else { return Ok(()) };
        if matches!(&g.text, Some((Some(_), _))) && self.cid_glyph(&g.font, *cid, Draw::No)?.is_some() {
            g.text = None;
        } else if g.text.is_none()
            && let Some(Obj::Dict(d)) = notdef_font
            && !d.borrow().contains_key(&Key::name("CIDFontType"))
            && self.cid_glyph(&g.font, *cid, Draw::No)?.is_none()
        {
            g.font = d.clone();
            g.code = 0;
            g.name = Some(notdef_name.clone());
            g.cid = None;
        }
        Ok(())
    }

    /// The codes of `s` with the characters each stands for, the font to set them in and whether
    /// they run down a column, when the current font is a CID-keyed font over a predefined CMap
    /// the file doesn't define (`UniJIS-UCS2-H`, `90ms-RKSJ-H`), whose mappings to CIDs the file
    /// doesn't give: a Unicode CMap's codes are the characters, another CMap's are read by the CMap
    /// of that name and its character collection's CID → Unicode CMap (a code it doesn't map
    /// stands for none), set as type in the font of its CIDFont's name, vertical over a vertical
    /// CMap (`WMode` 1). Control codes stand for no character. Type in a CMap VectorCraft can't
    /// read is left out, with a warning where it shows, each of its codes moving the point one em.
    /// Over other CMaps, see [`Self::missing_cid_type`].
    /// Inside a `cshow` procedure over such type, with the CIDFont current, the string must be the
    /// one byte the procedure was given, else a `rangecheck` error, and it stands for the code
    /// the procedure was given (PLRM 3rd ed., `cshow`: the glyph of the selected CID).
    fn named_cid_type(&mut self, s: &[u8]) -> Res<Option<NamedCid>> {
        if let Some(named) = self.cshow_code(true) {
            let given = named.codes.codes.first().map(|&(code, _)| code & 0xff);
            if s.len() != 1 || given != s.first().map(|&b| u32::from(b)) {
                return ps_err("rangecheck", "a string shown in cshow");
            }
            return Ok(Some(named));
        }
        let Some(cmap) = self.named_cid_parts().map(|(cmap, ..)| cmap) else { return self.missing_cid_type(s) };
        // Each code is looked up in the CMap's mappings.
        self.spend(s.len() as u64)?;
        let (decoded, read) = match self.predefined_codes(&cmap) {
            Some(codes) => (codes.codes(s), true),
            None => (super::predefined_cmap::unread_codes(&cmap, s), false),
        };
        let near = read && super::predefined_cmap::read_by_near(&cmap);
        let Some(mut named) = self.named_cid_font()? else { return Ok(None) };
        let mut chars = decoded.text.chars();
        for &(code, n) in &decoded.codes {
            named.codes.push(code, chars.by_ref().take(n).filter(|c| !c.is_control()));
            // Control codes are the same characters in the stand-in. Without one, they and a space draw nothing.
            let byte = u8::try_from(code).ok();
            let control = byte.is_some_and(|b| b.is_ascii_control());
            let unread = !read && !control && byte != Some(b' ');
            named.unsure.push(Unsure { near: near && !control, unread, ..Unsure::default() });
        }
        self.note_read(Unsure::together(&named.unsure));
        if !read {
            named.ems = Ems::All;
        }
        Ok(Some(named))
    }

    /// [`Self::named_cid_type`] when the current font is a CID-keyed font over a CMap whose
    /// mappings to CIDs are known (`Identity-H`, one the file defines) and every character of `s`
    /// is in one CIDFont that the file only names, whose character collection is known: each code
    /// stands for the characters its CID has in the collection's CID → Unicode CMap. The codes a CMap
    /// takes from a Unicode CMap stand for their characters in any collection. A code whose
    /// CID has none moves the point one em, with a warning. `None` when no code stands for a
    /// character or the characters are in several descendants: [`missing_cid_run`] then gives each
    /// stretch of characters.
    fn missing_cid_type(&mut self, s: &[u8]) -> Res<Option<NamedCid>> {
        let Some(font) = self.g.font.clone() else { return Ok(None) };
        let (cmap, deps) = {
            let f = font.borrow();
            if font_type(&f) != Some(0.0) || f.get(&Key::name("FMapType")).and_then(Obj::as_num) != Some(9.0) {
                return Ok(None);
            }
            let Some(Obj::Dict(cmap)) = f.get(&Key::name("CMap")).cloned() else { return Ok(None) };
            // A CMap's font numbers are one byte.
            let deps: Vec<Obj> =
                f.get(&Key::name("FDepVector")).and_then(|v| v.items().map(|i| i.borrow().iter().take(256).cloned().collect())).unwrap_or_default();
            (cmap, deps)
        };
        // Looking for a descendant's character collection costs about as much as 32 operations.
        self.spend((deps.len() as u64).saturating_mul(32))?;
        let unicode = extends_unicode(&cmap.borrow());
        let mut missing = false;
        for (i, dep) in deps.iter().enumerate() {
            if let Obj::Dict(d) = dep
                && (unicode && self.missing_cid_font(d) || self.missing_cid_unicode(d, &cmap, i)?.is_some())
            {
                missing = true;
                break;
            }
        }
        if !missing {
            return Ok(None);
        }
        let glyphs = self.cid_chars(&font, s)?;
        let Some(first) = glyphs.first() else { return Ok(None) };
        if !glyphs.iter().any(|g| g.text.is_some()) || !glyphs.iter().all(|g| g.cid.is_some() && g.font.same(&first.font) && !g.uses_fallback_text())
        {
            return Ok(None);
        }
        let named = missing_cid_text(&glyphs);
        if let Some(named) = &named {
            self.note_read(Unsure::together(&named.unsure));
        }
        Ok(named)
    }

    /// Characters that `unsure` says may differ from the file's or are left out were read, to be shown,
    /// measured or added to a path. The notes stay only when none of them is shown
    /// ([`drop_unshown_note`]).
    fn note_read(&mut self, unsure: Unsure) {
        if unsure.near || unsure.unmapped || unsure.unread {
            self.out.warn(UNSHOWN_CMAP);
        }
        if unsure.no_font || unsure.no_glyph {
            self.out.warn(UNSHOWN_GLYPHS);
        }
    }

    /// Characters that `unsure` says are left out are drawn, or only measured, as `draw` says.
    fn note_left_out(&mut self, unsure: Unsure, draw: Draw) {
        self.note_read(unsure);
        self.note_drawn(unsure, draw);
    }

    /// Characters that `unsure` says may differ from the file's or are left out are drawn as `draw`
    /// says. Those that are painted are in the document, or missing from it. The outlines of those
    /// added to the current path are there once the path is painted or used ([`super::graphics::GState::path_unsure`]).
    fn note_drawn(&mut self, unsure: Unsure, draw: Draw) {
        match draw {
            Draw::Fill if self.paints() => self.out.warn_unsure(unsure),
            Draw::Path => self.g.path_unsure.include(unsure),
            Draw::Fill | Draw::No => {}
        }
    }

    /// The font [`Self::named_cid_type`] sets type in, with no codes yet, when the current font is
    /// a CID-keyed font over a predefined CMap the file doesn't define.
    fn named_cid_font(&mut self) -> Res<Option<NamedCid>> {
        if let Some(named) = self.cshow_code(false) {
            return Ok(Some(named));
        }
        let Some((_, font, name, vertical)) = self.named_cid_parts() else { return Ok(None) };
        // The composite font is copied under the CIDFont's name for every string: charged by
        // its size, so a huge font dictionary shown in a loop runs out of the budget.
        self.spend_entries(&font)?;
        let mut named = copied(&font.borrow());
        named.insert(Key::name("FontName"), name);
        let ems = if vertical { Ems::All } else { Ems::None };
        Ok(Some(NamedCid { codes: Decoded::default(), font: DictRef::new(named), vertical, ems, unsure: vec![] }))
    }

    /// The type of the code a running `cshow` procedure was given ([`Self::named_cshow`]), with
    /// that code when `code` and with none otherwise, while the CIDFont it selected is current.
    fn cshow_code(&self, code: bool) -> Option<NamedCid> {
        let c = self.cshow.as_ref()?;
        let given = c.code.as_ref()?;
        if !self.g.font.as_ref().is_some_and(|f| f.same(&c.selected)) {
            return None;
        }
        let mut codes = Decoded::default();
        let mut unsure = vec![];
        if code {
            let mut chars = given.codes.text.chars();
            for &(value, n) in &given.codes.codes {
                codes.push(value, chars.by_ref().take(n));
            }
            unsure.clone_from(&given.unsure);
        }
        Some(NamedCid { codes, font: given.font.clone(), vertical: given.vertical, ems: given.ems, unsure })
    }

    /// The CMap's name, the composite font, the CIDFont's name and the writing mode of
    /// [`Self::named_cid_type`].
    fn named_cid_parts(&self) -> Option<(String, DictRef, Obj, bool)> {
        let font = self.g.font.clone()?;
        let f = font.borrow();
        if font_type(&f) != Some(0.0) || f.get(&Key::name("FMapType")).and_then(Obj::as_num) != Some(9.0) {
            return None;
        }
        let Some(Obj::Dict(cmap)) = f.get(&Key::name("CMap")) else { return None };
        let cmap = cmap.borrow();
        // A CMap the file built has mappings of its own.
        if cmap.contains_key(&Key::name("CodeSpaceRange")) {
            return None;
        }
        // No predefined CMap name is longer than 32 bytes: a longer one isn't copied.
        let cmap_name = cmap.get(&Key::name("CMapName")).filter(|n| n.text_len() <= 32).and_then(Obj::text)?.to_string();
        if !super::predefined_cmap::known(&cmap_name) {
            return None;
        }
        let wmode = f.get(&Key::name("WMode")).or_else(|| cmap.get(&Key::name("WMode"))).and_then(Obj::as_num);
        let Some(Obj::Dict(dep)) = f.get(&Key::name("FDepVector")).and_then(|v| v.items()?.get(0)) else { return None };
        let name = {
            let d = dep.borrow();
            d.get(&Key::name("CIDFontName")).or_else(|| d.get(&Key::name("FontName"))).cloned()?
        };
        Some((cmap_name, font.clone(), name, wmode == Some(1.0)))
    }

    /// How strings in predefined CMap `cmap` decode (a CMap other than a Unicode CMap read once a
    /// file); `None` when VectorCraft can't read it.
    fn predefined_codes(&mut self, cmap: &str) -> Option<Rc<super::predefined_cmap::CMapCodes>> {
        if let Some(form) = super::predefined_cmap::unicode_cmap(cmap) {
            return Some(Rc::new(super::predefined_cmap::CMapCodes::Unicode(form)));
        }
        if let Some((_, codes)) = self.predefined_cmaps.iter().find(|(n, _)| **n == *cmap) {
            return codes.clone();
        }
        let codes = super::predefined_cmap::codes(cmap).map(Rc::new);
        // Only the names of the other predefined CMaps reach here (`named_cid_parts`), so the
        // list stays short.
        self.predefined_cmaps.push((Rc::from(cmap), codes.clone()));
        codes
    }

    /// Type `named` (see [`Self::named_cid_type`]) set as point type at the current point in its
    /// font, running down a column when it is vertical, which moves past it, spaced as `spacing`
    /// says, as [`Self::show_codes`] shows codes. `widthshow` and `awidthshow` match a code by its
    /// value (font number 0 times 256 plus the code: PLRM 3rd ed., `widthshow` in chapter 8), and
    /// `kshow`'s procedure gets the values of the two codes it runs between. With `draw`
    /// [`Draw::Path`] the outlines go on the current path (`charpath`).
    fn show_named_cid(&mut self, named: &NamedCid, spacing: &Spacing, draw: Draw) -> Res {
        let widths: Option<Vec<Option<f64>>> = (named.ems != Ems::None).then(|| named.codes.codes.iter().map(|&(_, n)| named.ems.width(n)).collect());
        let kern: Vec<u32> = match spacing {
            Spacing::Kern(_) => named.codes.codes.iter().map(|&(code, _)| code).collect(),
            _ => Vec::new(),
        };
        let saved = self.g.font.replace(named.font.clone());
        let before = std::mem::replace(&mut self.kshow_font, saved.clone());
        let mut shown = vec![];
        let made = Made { draw, shown: &mut shown };
        let r = self.show_codes(&named.codes, widths.as_deref().map(|of| Widths { of, kept: None }), spacing, named.vertical, &kern, made);
        self.kshow_font = before;
        self.g.font = saved;
        // What was made before an error stays in the document.
        if r == Ok(true) || !shown.is_empty() {
            let unsure = named.drawn_unsure(&shown);
            if draw == Draw::Fill {
                // Type shows, also when `kshow`'s procedure has since set a state that paints nothing.
                self.out.warn_unsure(unsure);
            } else {
                self.note_drawn(unsure, draw);
            }
        }
        r.map(drop)
    }

    /// `cshow`'s procedure `proc` run for each code of type `named` in composite font `root`, with
    /// the code's last byte and its width (PLRM 3rd ed., `cshow`). While it runs the CIDFont, at the
    /// size the composite font sets it, is the current font and `rootfont` gives `root`; a show
    /// operator in the CIDFont shows the code's character (see [`Self::named_cid_type`]). The
    /// current font is restored when the procedure completes.
    fn named_cshow(&mut self, named: NamedCid, proc: &Obj, root: Option<DictRef>) -> Res {
        let Some(composite) = root.clone() else { return Ok(()) };
        let dep = named.font.borrow().get(&Key::name("FDepVector")).and_then(|v| v.items()?.get(0));
        let selected = match dep {
            Some(Obj::Dict(d)) => {
                let outer = font_matrix(&named.font.borrow(), 1.0);
                self.transformed(&d, outer)?
            }
            _ => named.font.clone(),
        };
        let mut chars = named.codes.text.chars();
        for (i, &(code, n)) in named.codes.codes.iter().enumerate() {
            let unsure = named.unsure.get(i).copied().into_iter().collect();
            let mut one = NamedCid { codes: Decoded::default(), font: named.font.clone(), vertical: named.vertical, ems: named.ems, unsure };
            one.codes.push(code, chars.by_ref().take(n));
            let v = self.named_cid_width(&one, &one.codes)?;
            self.push(Obj::Int(i64::from(code & 0xff)))?;
            self.push_num(v.x)?;
            self.push_num(v.y)?;
            self.cshow = Some(CShowFont { selected: selected.clone(), root: composite.clone(), code: Some(one), mapped: None });
            self.g.font = Some(selected.clone());
            let go = self.body(proc);
            self.g.font = root.clone();
            if !go? {
                break;
            }
        }
        Ok(())
    }

    /// `cshow`'s procedure `proc` run for each character `glyphs` of composite font `root` maps,
    /// with the last byte of its code and its width (PLRM 3rd ed., `cshow`). While it runs the
    /// descendant that draws the character, at the size the composite font sets it, is the current
    /// font and `rootfont` gives `root`. The current font is restored when the procedure completes.
    fn composite_cshow(&mut self, glyphs: &[Mapped], proc: &Obj, root: Option<DictRef>) -> Res {
        let Some(composite) = root.clone() else { return Ok(()) };
        for g in glyphs {
            let (v, descendant) = match &g.cid {
                Some((cid, notdef)) if g.text.is_none() => self.cid_glyph_at(g, *cid, notdef.as_ref(), Point::ZERO, Draw::No)?,
                _ => (self.composite_glyph(g, Point::ZERO, Draw::No)?, g.text_font()),
            };
            self.push(Obj::Int(i64::from(g.last())))?;
            self.push_num(v.x)?;
            self.push_num(v.y)?;
            let selected = self.transformed(descendant, g.outer)?;
            self.cshow = Some(CShowFont { selected: selected.clone(), root: composite.clone(), code: None, mapped: Some(g.clone()) });
            self.g.font = Some(selected);
            let go = self.body(proc);
            self.g.font = root.clone();
            if !go? {
                break;
            }
        }
        Ok(())
    }

    /// A copy of `font` scaled or transformed by `m`: what `scalefont` and `makefont` make, and a
    /// composite font's descendant at the size a composite font of matrix `m` sets it.
    fn transformed(&mut self, font: &DictRef, m: Affine) -> Res<DictRef> {
        // The program may scale a font for every string or character and keep each copy: charged
        // by the dictionary's entries and memory, so a huge one in a loop runs out of the budgets.
        self.spend_entries(font)?;
        self.alloc(font_bytes(font))?;
        let f = font.borrow();
        // Without a matrix, a Type 42 font or a Type 2 CIDFont is in ems, as `composite_glyph` and
        // `cid_glyph_at` draw it.
        let default = if units(&f) == 1.0 { 1.0 } else { 0.001 };
        let mut d = copied(&f);
        d.insert(Key::name("FontMatrix"), matrix_obj(m * font_matrix(&f, default)));
        if f.contains_key(&Key::name("CIDFontType")) {
            d.insert(Key::name(GLYPH_UNITS), Obj::Real(cid_units(&f)));
        }
        Ok(DictRef::new(d))
    }

    /// How far codes `codes` of type `named` move the current point (user space) when
    /// [`Self::show_named_cid`] shows them with no extra spacing.
    fn named_cid_width(&mut self, named: &NamedCid, codes: &Decoded) -> Res<Vec2> {
        let saved = self.g.font.replace(named.font.clone());
        let r = self.named_cid_moved(codes, named.vertical, named.ems);
        self.g.font = saved;
        r
    }

    /// [`Self::named_cid_width`] in the current font: codes `codes`, vertical when `vertical`,
    /// those `ems` says one em each.
    fn named_cid_moved(&mut self, codes: &Decoded, vertical: bool, ems: Ems) -> Res<Vec2> {
        let (_, f1) = self.font()?;
        let n = codes.codes.len() as f64;
        let moved = match (vertical, ems) {
            (true, _) => Point::new(0.0, -n),
            (false, Ems::All) => Point::new(n, 0.0),
            (false, _) => {
                let blank: f64 = codes.codes.iter().filter_map(|&(_, n)| ems.width(n)).sum();
                let (t, layout, _) = self.set_placed_text(&Typed::of(&codes.text, &codes.codes, false), Point::ZERO, false)?;
                let size = t.runs.first().map_or(1.0, |r| r.style.size);
                Point::new(layout.glyphs.iter().map(|g| g.advance).sum::<f64>() / size + blank, 0.0)
            }
        };
        Ok(f1 * moved - f1 * Point::ZERO)
    }

    /// The characters of a composite font shown at the current point, spaced as `spacing` says.
    fn show_composite(&mut self, glyphs: &[Mapped], spacing: &Spacing) -> Res {
        let start = self.out.drawn.len();
        let mut text = String::new();
        let kern: Vec<u32> = match spacing {
            Spacing::Kern(_) => glyphs.iter().map(|g| g.value).collect(),
            _ => Vec::new(),
        };
        // Where in the objects drawn each run of `kshow`'s procedure put its art.
        let mut kerned = Vec::new();
        // The characters already shown, by a run of type in a CIDFont the file only names.
        let mut shown = 0;
        for (i, g) in glyphs.iter().enumerate() {
            if i < shown {
                continue;
            }
            // The operators that space every character alike keep such a run as one line of type.
            if matches!(spacing, Spacing::Plain | Spacing::Add(..))
                && let Some((named, n)) = missing_cid_run(glyphs.get(i..).unwrap_or_default())
            {
                self.show_named_cid(&named, spacing, Draw::Fill)?;
                text.push_str(&named.codes.text);
                shown = i + n;
                continue;
            }
            let at = self.user_point()?;
            let w = self.composite_glyph(g, at, Draw::Fill)?;
            // `widthshow` and `awidthshow` use the string's code value for CIDs and named `.notdef` glyphs.
            // Other composite glyphs use the font number times 256 plus the code (PLRM 3rd ed., chapter 8).
            let code = if g.cid.is_some() || g.name.as_deref() == Some(".notdef") {
                i64::from(g.value)
            } else {
                i64::from(g.pick) * 256 + i64::from(g.code)
            };
            let d = spacing.advance(i, code, w);
            self.g.cur = Some(self.xf() * (at + d));
            // `kshow`'s procedure runs between each two characters with the values of their codes.
            self.kern_apart(spacing, &kern, i, at + d, &mut kerned)?;
            if let Some((_, t)) = &g.text {
                text.push_str(t);
                continue;
            }
            // A CID stands for no character (its code is only the CID's low byte).
            if g.cid.is_none() {
                text.extend(g.name.as_deref().map_or_else(|| code_text(&g.font.borrow(), g.code), |name| any_text(0, name)));
            }
        }
        let name = self.glyph_group_name(text);
        self.group_shown(start, kerned, &name);
        Ok(())
    }

    /// Character `g` of a composite font at user point `at`, drawn by its descendant: a Type 3
    /// font's procedure, a Type 42 font's TrueType outline, else as type in the font of the
    /// descendant's name (the character its glyph name stands for, or its CID in a CIDFont the file
    /// only names) → its width (user space).
    fn composite_glyph(&mut self, g: &Mapped, at: Point, paint: Draw) -> Res<Vec2> {
        let builds = {
            let f = g.font.borrow();
            font_type(&f) == Some(3.0) && (f.contains_key(&Key::name("BuildGlyph")) || f.contains_key(&Key::name("BuildChar")))
        };
        // In a CIDFont the file only names: type of its own.
        if let Some((named, _)) = missing_cid_run(std::slice::from_ref(g)) {
            if paint == Draw::No {
                return self.named_cid_width(&named, &named.codes);
            }
            self.g.cur = Some(self.xf() * at);
            self.show_named_cid(&named, &Spacing::Plain, paint)?;
            return Ok(self.user_point()? - at);
        }
        self.note_drawn(g.unsure, paint);
        if let Some((cid, notdef)) = &g.cid {
            return self.cid_glyph_at(g, *cid, notdef.as_ref(), at, paint).map(|(width, _)| width);
        }
        if builds {
            let Some(glyph) = self.type3_mapped_glyph(g)? else {
                self.note_left_out(Unsure { no_glyph: true, ..Unsure::default() }, paint);
                return Ok(Vec2::ZERO);
            };
            return self.type3_glyph_in(&g.font, glyph, at, paint == Draw::Fill, g.outer);
        }
        // An em of the descendant's glyphs: a Type 42 font's matrix maps ems, a Type 1 font's
        // its 1000-unit glyph space.
        let fm = {
            let f = g.font.borrow();
            if units(&f) == 1.0 { g.outer * font_matrix(&f, 1.0) } else { g.outer * font_matrix(&f, 0.001) * Affine::scale(units(&f)) }
        };
        if let Some((outline, advance)) = self.type42_glyph(&g.font, g.code, g.name.as_deref(), paint)? {
            self.type42_paint(outline, at, fm, paint)?;
            return Ok(fm * Point::new(advance, 0.0) - fm * Point::ZERO);
        }
        if g.name.as_deref() == Some(".notdef") {
            self.note_left_out(Unsure { no_glyph: true, ..Unsure::default() }, paint);
            return Ok(Vec2::ZERO);
        }
        // Set as type in the descendant's font, under the composite font's matrix: the characters that the
        // glyph name says, else those that the descendant's encoding gives the code.
        let said = g.name.as_deref().map(|name| any_text(0, name));
        if said == Some(None) {
            self.note_left_out(Unsure { no_glyph: true, ..Unsure::default() }, paint);
            return Ok(Vec2::ZERO);
        }
        let sized = self.transformed(&g.font, g.outer)?;
        let held = font_bytes(&g.font);
        let saved = self.g.font.replace(sized);
        let r = match said.flatten() {
            Some(text) => {
                let outer = std::mem::replace(&mut self.glyph_shown, g.name.clone());
                let drawn = self.holding_glyph_chars(Some(&text), |it| it.named_glyph(&text, at, paint));
                self.glyph_shown = outer;
                drawn
            }
            None => self.coded_glyph(g.code, at, paint),
        };
        self.g.font = saved;
        // The copy goes with the character.
        self.unalloc(held);
        r
    }

    /// Code `code` of the current font as type at user point `at` → its width (user space).
    fn coded_glyph(&mut self, code: u8, at: Point, paint: Draw) -> Res<Vec2> {
        match paint {
            Draw::Fill => {
                self.g.cur = Some(self.xf() * at);
                self.show(&[code])?;
            }
            Draw::Path => {
                self.g.cur = Some(self.xf() * at);
                self.char_path(&[code])?;
            }
            Draw::No => return self.set_type(&[code], at, Draw::No),
        }
        Ok(self.user_point()? - at)
    }

    /// [`Self::coded_glyph`] for a glyph of characters `text`, which the font's encoding may have no code for.
    fn named_glyph(&mut self, text: &str, at: Point, paint: Draw) -> Res<Vec2> {
        let codes = one_code(Some(text));
        if paint == Draw::Fill {
            self.g.cur = Some(self.xf() * at);
            self.show_chars(None, &codes, &[0], &Spacing::Plain)?;
            return Ok(self.user_point()? - at);
        }
        let set = self.set_text(&Typed::of(&codes.text, &codes.codes, false), at)?;
        let moved = set.2;
        if paint == Draw::Path {
            self.outline_type(set, at)?;
        }
        Ok(moved)
    }

    /// BuildChar can draw the notdef glyph only if the font's encoding gives it a code.
    fn type3_mapped_glyph(&mut self, g: &Mapped) -> Res<Option<Glyph>> {
        let Some(name) = &g.name else { return Ok(Some(Glyph::Code(g.code))) };
        if &**name == ".notdef" && !g.font.borrow().contains_key(&Key::name("BuildGlyph")) {
            self.spend_encoding(name)?;
            return Ok(encoded(&g.font.borrow(), name).map(Glyph::Code));
        }
        Ok(Some(Glyph::Name(name.clone())))
    }

    /// Glyph `cid` of CIDFont `g.font` at user point `at`. If missing, try the notdef mapping's CID
    /// and CID 0 in its descendant, then CID 0 in `g.font`. Returns the displacement in user space
    /// and the descendant that supplies the glyph. In writing mode 1, the glyph's origin is half
    /// its width left of the point and 0.88 em above it, and the next point is an em below it
    /// (the defaults in ISO 32000-1 §9.7.4.3).
    /// A CID with no glyph or known character draws nothing, an em wide.
    fn cid_glyph_at<'a>(&mut self, g: &'a Mapped, cid: u32, notdef: Option<&'a (DictRef, u32)>, at: Point, paint: Draw) -> Res<(Vec2, &'a DictRef)> {
        let mut font = &g.font;
        let mut glyph = self.cid_glyph(font, cid, paint)?;
        if glyph.is_none()
            && let Some((other, cid)) = notdef
        {
            glyph = self.cid_glyph(other, *cid, paint)?;
            if glyph.is_none() {
                glyph = self.cid_glyph(other, 0, paint)?;
            }
            if glyph.is_some() {
                font = other;
            }
        }
        if glyph.is_none() {
            glyph = self.cid_glyph(font, 0, paint)?;
        }
        let (em, fm) = {
            let f = font.borrow();
            (cid_units(&f), g.outer * cid_matrix(&f))
        };
        let (outline, w) = match glyph {
            Some(g) => g,
            None => {
                let carried = !self.missing_cid_font(font);
                self.note_left_out(Unsure { no_glyph: carried, no_font: !carried, ..Unsure::default() }, paint);
                (craft_geom::BezPath::new(), em)
            }
        };
        if g.vertical {
            self.paint_outline(outline, at, fm * Affine::translate((-w / 2.0, -0.88 * em)), paint)?;
            return Ok((fm * Point::new(0.0, -em) - fm * Point::ZERO, font));
        }
        self.paint_outline(outline, at, fm, paint)?;
        Ok((fm * Point::new(w, 0.0) - fm * Point::ZERO, font))
    }

    /// Glyph `code` (or the glyph named `name`) of font `font` from the font program it carries
    /// (a Type 42 or Type 1 font): its outline and width in ems, or `None` when it carries none.
    fn type42_glyph(&mut self, font: &DictRef, code: u8, name: Option<&str>, draw: Draw) -> Res<Option<(craft_geom::BezPath, f64)>> {
        let Some(data) = self.embedded(font)? else { return Ok(None) };
        let standard = font.borrow().get(&Key::name("Encoding")).and_then(|e| self.standard_encoding(e));
        let gid = match name {
            Some(n) => {
                let f = font.borrow();
                char_string(&f, n).or_else(|| named_char(0, n).and_then(|c| data.gid_of(c))).or_else(|| char_string(&f, ".notdef")).unwrap_or(0)
            }
            None => type42_code(&font.borrow(), &data, code, standard).1,
        };
        // Reading the font's character map (once) visits each of its mappings.
        self.spend(data.take_work())?;
        self.spend(64)?;
        // A control code without a glyph of its own only moves the point.
        if gid == 0 && name.is_none() && char::from(code).is_control() && &*glyph_name(&font.borrow(), code) == ".notdef" {
            let width = data.advance(gid);
            self.spend(data.take_work())?;
            return Ok(Some((craft_geom::BezPath::new(), width)));
        }
        self.carried_glyph(&data, gid, draw)
    }

    /// The codes of `s` in the current font when it is a font that carries its font program (a
    /// Type 42 font's TrueType font, a Type 1 font's encrypted part), not a descendant of a
    /// composite font: the font program, and each code's glyph.
    fn type42_plain(&mut self, s: &[u8]) -> Res<Option<(Embedded, Vec<Plain>)>> {
        let Some(font) = self.g.font.clone() else { return Ok(None) };
        let Some(data) = self.embedded(&font)? else { return Ok(None) };
        self.spend((s.len() as u64).saturating_mul(16))?;
        let f = font.borrow();
        let standard = f.get(&Key::name("Encoding")).and_then(|e| self.standard_encoding(e));
        let mut glyphs = Vec::with_capacity(s.len());
        for &code in s {
            let (ch, gid) = type42_code(&f, &data, code, standard);
            let width = data.advance(gid);
            // Reading the font's character map (once) visits each of its mappings; measuring a
            // Type 1 glyph runs its charstrings. Paid for code by code, so that a long string of
            // a costly glyph stops at the budget instead of running every glyph first.
            self.spend(data.take_work())?;
            glyphs.push(Plain { ch, gid, width });
        }
        drop(f);
        Ok(Some((data, glyphs)))
    }

    /// The font program font `font` carries: a Type 42 font's TrueType font, or the Type 1 font
    /// read from its encrypted part (see `type1`).
    fn embedded(&mut self, font: &DictRef) -> Res<Option<Embedded>> {
        if let Some(d) = self.type42_data(font)? {
            return Ok(Some(Embedded::TrueType(d)));
        }
        let strings = match font.borrow().get(&Key::name("CharStrings")) {
            Some(Obj::Dict(d)) if font_type(&font.borrow()) == Some(1.0) => d.clone(),
            _ => return Ok(None),
        };
        Ok(self.type1.iter().find(|(k, _)| k.same(&strings)).map(|(_, f)| Embedded::Type1(f.clone())))
    }

    /// Whether another embedded Type 1 font can still be kept (see [`Self::attach_type1`]).
    pub(super) fn type1_room(&self) -> bool {
        self.type1.len() < MAX_TYPE1
    }

    /// Give font dictionary `d` the glyphs of the Type 1 font whose encrypted part is
    /// `encrypted`: a `CharStrings` dictionary naming each glyph's index, by which it is drawn.
    pub(super) fn attach_type1(&mut self, d: &DictRef, encrypted: &[u8]) -> Res {
        if self.type1.len() >= MAX_TYPE1 {
            return Ok(());
        }
        self.alloc(encrypted.len())?;
        self.spend((encrypted.len() / 256) as u64)?;
        let Some(font) = super::type1::parse(encrypted) else { return Ok(()) };
        // Its charstrings are kept a second time, to be run here.
        self.alloc(font.size())?;
        let strings: Dict = font.font.glyph_names().map(|(g, n)| (Key::name(n), Obj::Int(i64::from(g.to_u32())))).collect();
        let strings = DictRef::new(strings);
        d.borrow_mut().insert(Key::name("CharStrings"), Obj::Dict(strings.clone()));
        self.type1.push((strings, Rc::new(font)));
        Ok(())
    }

    /// The TrueType font Type 42 font `font` carries (read once for each `sfnts` array), or
    /// `None` when it isn't a Type 42 font with one.
    pub(super) fn type42_data(&mut self, font: &DictRef) -> Res<Option<Rc<super::type42::Font>>> {
        let sfnts = {
            let f = font.borrow();
            // Type 42 fonts and Type 2 CIDFonts (FontType 11) carry TrueType fonts.
            let cid2 = f.get(&Key::name("CIDFontType")).and_then(Obj::as_num) == Some(2.0);
            if font_type(&f) != Some(42.0) && !cid2 {
                return Ok(None);
            }
            let Some(Obj::Array { items: sfnts, .. }) = f.get(&Key::name("sfnts")).cloned() else { return Ok(None) };
            sfnts
        };
        // The least recently used font goes first: a hit moves to the end.
        if let Some(i) = self.type42.iter().position(|(k, _)| k.same(&sfnts)) {
            let hit = self.type42.remove(i);
            let data = hit.1.clone();
            self.type42.push(hit);
            return Ok(data);
        }
        // Joining the strings visits each element and copies its bytes, whether or not the font
        // can then be read: charged first, as other bulk copies are.
        let (elements, bytes) = super::type42::font_size(&sfnts.borrow());
        self.spend_bytes(bytes)?;
        self.spend((elements / 16) as u64)?;
        // Fonts whose data can't be read are kept too, so they are copied only once.
        let mut data = super::type42::font_data(&sfnts.borrow());
        if data.as_ref().is_some_and(|d| super::type42::too_many_tables(d)) {
            self.out.warn(TOO_MANY_TABLES);
            data = None;
        }
        let data = data.map(|d| Rc::new(super::type42::Font::new(d)));
        if let Some(d) = &data
            && !self.type42_counted.contains(&sfnts)
        {
            self.alloc(d.data.len())?;
            self.type42_counted.insert(sfnts.clone());
        }
        if self.type42.len() >= MAX_TYPE42 {
            self.type42.remove(0);
        }
        self.type42.push((sfnts, data.clone()));
        Ok(data)
    }
}

/// What [`Interp::keep_file_glyphs`] did with the glyphs of a string's codes.
enum KeptGlyphs {
    /// The font kept from the file has them: whether it has the character of each code.
    Font(Vec<bool>),
    /// They are drawn as outlines: a character's glyph differs from the one that font has for it, isn't
    /// supported while another one for it is, has no
    /// room there or can't be written there ([`super::file_fonts::FileFontGlyphs::fits`]).
    Outlines,
    /// None is kept: the family is available, the type draws nothing or is drawn apart, or no
    /// visible character has a glyph that can be read and whose outline is supported.
    No,
}

/// The widths of the codes [`Interp::show_codes`] shows (glyph space, one unit an em), `None` for
/// a code as wide as its characters' advances. With `kept`, the type is drawn in a font kept from
/// the file (see `file_fonts`): where it says that the font has a code's character, the code's width
/// is that character's advance, and the layout's is not. The other characters show in the fallback font.
#[derive(Clone, Copy)]
struct Widths<'a> {
    of: &'a [Option<f64>],
    kept: Option<&'a [bool]>,
}

impl Widths<'_> {
    /// Whether the font kept from the file lacks a character of codes `codes`, each with its number of characters.
    fn falls_back(self, codes: &[(u32, usize)]) -> bool {
        self.kept.is_some_and(|kept| kept.iter().zip(codes).any(|(has, &(_, n))| !has && n > 0))
    }

    /// Those of the codes in `codes` alone.
    fn part(self, codes: Range<usize>) -> Self {
        let kept = self.kept.map(|k| k.get(codes.clone()).unwrap_or_default());
        Self { of: self.of.get(codes).unwrap_or_default(), kept }
    }
}

/// What [`Interp::show_codes`] makes of codes: it draws them as `draw` says and adds to `shown` the
/// codes of each text object or outline once it is made, so they are known also when it fails later,
/// and each code that would show and has no character, or a space for a glyph name that says none.
struct Made<'a> {
    draw: Draw,
    shown: &'a mut Vec<Range<usize>>,
}

/// How far a code [`Interp::show_codes`] shows moves the point: in user space, and in text space
/// along the baseline and across it.
type Move = (Vec2, f64, f64);

/// Where the codes of a show operator start, and how they are set from there.
struct CodeStart {
    at: Point,
    /// The font's matrix for a font of one unit (user space).
    f1: Affine,
    size: f64,
    vertical: bool,
}

/// The geometry of a show operator after its code moves are known.
struct CodeLine<'a> {
    at: Point,
    vertical: bool,
    widths: Option<Widths<'a>>,
    moves: &'a [Move],
    /// The forms of the signs when they are shown ([`Typed::forms`]).
    forms: &'a BTreeMap<u32, char>,
    xf: Affine,
}

/// Count the bytes of paint in a copy of the runs.
fn run_paint_bytes(t: &TextObject) -> usize {
    t.runs.iter().map(|r| super::graphics::paint_bytes(&r.style.fill)).sum()
}

/// Codes [`Interp::show_codes`] sets as one text object ([`stretches`]).
struct Stretch {
    codes: std::ops::Range<usize>,
    /// How many characters they stand for.
    chars: usize,
    /// How far the codes before them move the point (user space).
    lead: Vec2,
    /// Do they paint nothing? `kshow`'s procedure can hide a letter.
    hidden: bool,
}

/// The codes `codes` (each a value and how many characters it stands for), moving the point as
/// `moves` says, in stretches whose characters tracking keeps in their places at size `size`:
/// another starts at a character farther from the one before it than [`TRACKING`] reaches, and
/// where characters that show meet hidden ones (`visible`: whether each code of a `kshow` shows).
/// In text with right-to-left characters, split after a backward move.
fn stretches(typed: &Typed, moves: &[Move], visible: &[bool], natural: &[f64], size: f64) -> Vec<Stretch> {
    let mut out = Vec::new();
    let mut stretch = Stretch { codes: 0..0, chars: 0, lead: Vec2::ZERO, hidden: false };
    let mut pen = Vec2::ZERO;
    // The characters before this code, and how far the last one's place is from its advance.
    let (mut k, mut extra) = (0, 0.0);
    let mut group_along = 0.0;
    for (i, ((n, mark), &(d, along, _))) in mark_codes(typed.shown(), typed.codes).zip(moves).enumerate() {
        if n > 0 {
            let joins_mark = typed.is_turned() && mark;
            let back = typed.is_turned() && !mark && group_along < 0.0;
            let hidden = visible.get(i) == Some(&false);
            if stretch.chars > 0 && (back || hidden != stretch.hidden || !TRACKING.contains(&tracking(extra, size))) {
                out.push(std::mem::replace(&mut stretch, Stretch { codes: i..i, chars: 0, lead: pen, hidden }));
            }
            stretch.hidden = hidden;
            if !joins_mark || stretch.chars == 0 {
                (group_along, extra) = (0.0, 0.0);
            }
            group_along += along;
            extra += along - natural.get(k..k + n).map_or(0.0, |w| w.iter().sum::<f64>());
            stretch.chars += n;
            k += n;
        } else {
            extra += along;
        }
        stretch.codes.end = i + 1;
        pen += d;
    }
    out.push(stretch);
    out
}

/// Split reordered stretches into groups that can keep their drawn order.
fn ordered_stretches(typed: &Typed, moves: &[Move], visible: &[bool], natural: &[f64], size: f64, vertical: bool, kept: bool) -> Vec<Stretch> {
    let stretches = stretches(typed, moves, visible, natural, size);
    if !typed.is_turned() {
        return stretches;
    }
    let mut chars = typed.shown().chars();
    let mut ordered = Vec::with_capacity(stretches.len());
    for stretch in stretches {
        let part = take_chars(&mut chars, stretch.chars);
        let own = typed.codes.get(stretch.codes.clone()).unwrap_or_default();
        let typed = Typed::of(part, own, vertical);
        if typed.in_place && !(kept && typed.mirrors) {
            ordered.push(stretch);
        } else {
            ordered.extend(one_by_one(stretch, part, own, moves));
        }
    }
    ordered
}

/// Take up to `n` characters as a slice of the original string.
fn take_chars<'a>(chars: &mut Chars<'a>, n: usize) -> &'a str {
    let rest = chars.as_str();
    chars.by_ref().take(n).for_each(drop);
    rest.get(..rest.len() - chars.as_str().len()).unwrap_or_default()
}

/// Split a stretch into groups without joining codes across its boundaries.
fn one_by_one<'a>(stretch: Stretch, part: &'a str, codes: &'a [(u32, usize)], moves: &'a [Move]) -> impl Iterator<Item = Stretch> + 'a {
    let mut lead = stretch.lead;
    let start = stretch.codes.start;
    code_groups(part, codes).map(move |(own, chars)| {
        let codes = start + own.start..start + own.end;
        let moved: Vec2 = moves.get(codes.clone()).unwrap_or_default().iter().map(|m| m.0).sum();
        let group = Stretch { codes, chars, lead, hidden: stretch.hidden };
        lead += moved;
        group
    })
}

/// `extra` (text space) as tracking of type at size `size`, in hundredths of a thousandth of an
/// em: no drift along a line, no noise in the panels.
fn tracking(extra: f64, size: f64) -> f64 {
    (extra / size * 1000.0 * 100.0).round() / 100.0
}

/// The advance of each character of `typed` in its layout `layout` (text space), at size `size`, in the
/// order the characters are shown in;
/// for a code of one character, its width in `widths` when that character is drawn in a
/// font kept from the file ([`Widths`]).
fn advances(typed: &Typed, layout: &TextLayout, widths: Option<Widths>, size: f64) -> Vec<f64> {
    let starts: Vec<usize> = typed.text.char_indices().map(|(b, _)| b).collect();
    let mut natural = vec![0.0; starts.len()];
    for g in &layout.glyphs {
        if let Some(n) = starts.binary_search(&g.byte).ok().and_then(|k| natural.get_mut(k)) {
            *n += g.advance;
        }
    }
    let mut natural = typed.as_shown(natural);
    if let Some(Widths { of, kept: Some(kept) }) = widths {
        let mut k = 0;
        for (i, &(_, n)) in typed.codes.iter().enumerate() {
            if n == 1
                && kept.get(i) == Some(&true)
                && let Some(slot) = natural.get_mut(k)
            {
                *slot = of.get(i).copied().flatten().unwrap_or(0.0) * size;
            }
            k += n;
        }
    }
    natural
}

/// A measured cluster of several characters, in typing order (bytes) and file order (characters).
struct SharedCluster {
    bytes: Range<usize>,
    shown: Range<usize>,
}

/// The advances and shared glyph clusters of the layout that tracking is measured against.
struct MeasuredCodes {
    advances: Vec<f64>,
    shared: Vec<SharedCluster>,
}

impl MeasuredCodes {
    fn new(typed: &Typed, layout: &TextLayout, widths: Option<Widths>, size: f64) -> Self {
        let advances = advances(typed, layout, widths, size);
        let mut spans: Vec<_> = layout
            .glyphs
            .iter()
            .filter(|g| typed.text.get(g.byte..g.byte + g.len).is_some_and(|s| s.chars().nth(1).is_some()))
            .map(|g| (g.byte, g.byte + g.len))
            .collect();
        spans.sort_unstable();
        spans.dedup();
        if spans.is_empty() {
            return Self { advances, shared: vec![] };
        }
        let starts: Vec<_> = typed.text.char_indices().map(|(b, _)| b).chain([typed.text.len()]).collect();
        let code_starts: Vec<_> = typed.code_starts().collect();
        // The interpreter's memory limit keeps these character indices exactly representable.
        let shown = typed.as_typed((0..advances.len()).map(|i| i as f64).collect());
        let shared = spans
            .into_iter()
            .filter_map(|(start, end)| {
                let chars = starts.binary_search(&start).ok()?..starts.binary_search(&end).ok()?;
                // Only characters from one PostScript code share tracking.
                if code_starts.get(chars.start + 1..chars.end)?.contains(&true) {
                    return None;
                }
                let (lo, hi) = shown.get(chars.clone())?.iter().fold((usize::MAX, 0), |(lo, hi), &i| (lo.min(i as usize), hi.max(i as usize)));
                (hi + 1 - lo == chars.len()).then_some(SharedCluster { bytes: start..end, shown: lo..hi + 1 })
            })
            .collect();
        Self { advances, shared }
    }

    /// Tracking for each measured cluster, such as a ligature or a letter and its marks, copied to its
    /// characters so they shape in one style. The shaper reads tracking from the first typed character
    /// and adds it once per cluster.
    fn tracks(&self, target: &[f64], end: Option<usize>, size: f64) -> Vec<f64> {
        let mut tracks: Vec<_> = target.iter().zip(&self.advances).map(|(want, has)| want - has).collect();
        let mut last = end.map(|i| i..i + 1);
        for cluster in &self.shared {
            if let Some(moves) = tracks.get_mut(cluster.shown.clone()) {
                let extra = moves.iter().sum();
                moves.fill(extra);
                if end.is_some_and(|i| cluster.shown.contains(&i)) {
                    last = Some(cluster.shown.clone());
                }
            }
        }
        for extra in &mut tracks {
            *extra = tracking(*extra, size);
        }
        if let Some(last) = last.and_then(|last| tracks.get_mut(last))
            && last.first().is_some_and(|t| !TRACKING.contains(t))
        {
            last.fill(0.0);
        }
        tracks
    }
}

/// Type `t`, the characters `typed` at size `size`, tracked so that the codes they come from move the
/// point as `moves` says → how far the codes before its first character move it (user space).
/// A move past [`TRACKING`] after the last cluster is left out of the type because no character
/// follows it. The paint of the replacement runs is counted ([`Interp::keep`]) in `kept_bytes`.
fn track(
    it: &mut Interp<'_>,
    t: &mut TextObject,
    typed: &Typed,
    moves: &[Move],
    natural: &MeasuredCodes,
    size: f64,
    kept_bytes: &mut usize,
) -> Res<Vec2> {
    let (lead, target, end) = tracking_targets(typed, moves, &natural.advances);
    let mut tracks = natural.tracks(&target, end, size);
    let mut shared = natural.shared.as_slice();
    let kerned;
    // Letters the file placed as the font kerns them keep the font's kerning, as in PDF import, when
    // that takes less tracking than their plain widths do. `advances` measures them in the installed or
    // fallback font alone, not in one kept from the file.
    if t.file_fonts.is_none() && !untracked(&tracks) && t.runs.iter().any(|r| r.style.kerning.is_some()) {
        it.spend(layout_work(typed.text.len()))?;
        set_kerning(t, None);
        let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
        kerned = MeasuredCodes::new(typed, &layout, None, size);
        let over = kerned.tracks(&target, end, size);
        let fewer = untracked(&over) || (!even(&tracks) && (even(&over) || changes(&over) < changes(&tracks)));
        if fewer && over.iter().all(|t| TRACKING.contains(t)) {
            tracks = over;
            shared = &kerned.shared;
            t.cached_bounds = Some(layout.bounds);
        } else {
            set_kerning(t, Some(0.0));
        }
    }
    apply_tracking(it, t, typed, tracks, shared, kept_bytes)?;
    Ok(lead)
}

/// Assign each code move to its characters in drawn order.
fn tracking_targets(typed: &Typed, moves: &[Move], natural: &[f64]) -> (Vec2, Vec<f64>, Option<usize>) {
    // The moves of codes before the first character move the type; those of codes after a
    // character, before the next, are that character's.
    let mut lead = Vec2::ZERO;
    let mut target: Vec<f64> = Vec::with_capacity(natural.len());
    // The character at the right end of the codes so far.
    let mut end = None;
    for (&(d, along, _), &(_, n)) in moves.iter().zip(typed.codes) {
        if n > 0 {
            // A code of several characters: those before the one at its right end keep their advances.
            let own = target.len()..target.len() + n;
            let at = typed.right_end(own.clone());
            let advances = natural.get(own).unwrap_or_default();
            target.extend(advances);
            if let Some(slot) = target.get_mut(at) {
                *slot += along - advances.iter().sum::<f64>();
            }
            end = Some(at);
        } else if let Some(last) = end.and_then(|at| target.get_mut(at)) {
            *last += along;
        } else {
            lead += d;
        }
    }
    (lead, target, end)
}

/// Apply tracking in typing order and count copied paint.
fn apply_tracking(it: &mut Interp<'_>, t: &mut TextObject, typed: &Typed, tracks: Vec<f64>, shared: &[SharedCluster], kept_bytes: &mut usize) -> Res {
    if tracks.iter().any(|t| *t != 0.0) {
        let before = run_paint_bytes(t);
        let mut runs: Vec<vectorcraft_doc::TextRun> = Vec::new();
        let letters = t.runs.iter().flat_map(|run| run.text.chars().map(move |c| (run, c)));
        let mut shared = shared.iter().peekable();
        for (((run, c), tr), (byte, _)) in letters.zip(typed.as_typed(tracks)).zip(typed.text.char_indices()) {
            while shared.next_if(|cluster| cluster.bytes.end <= byte).is_some() {}
            // The other characters are within reach, but for how the stretch is laid out alone.
            let tr = tr.clamp(*TRACKING.start(), *TRACKING.end());
            let features = &run.style.features;
            // Tracking also suppresses standard ligatures. Keep those enabled over a measured
            // cluster so its measured advance and glyph positions still apply.
            let keep_liga = shared.peek().is_some_and(|cluster| cluster.bytes.contains(&byte)) && vectorcraft_text::ligatures_suppressed_by(tr) && {
                let (features, explicit) = vectorcraft_text::OtFeatures::for_style(&run.style, run.style.file_font_id.is_some());
                features.ligatures && !explicit
            };
            let same_features = |previous: &[String]| {
                if keep_liga {
                    previous.split_last().is_some_and(|(tag, rest)| tag == "+liga" && rest == features.as_slice())
                } else {
                    previous == features.as_slice()
                }
            };
            // A chosen glyph is that of the first character of its run.
            let chosen = |style: &CharStyle| style.glyph_alternate.is_some();
            match runs.last_mut() {
                Some(last) if last.style.tracking == tr && same_features(&last.style.features) && !chosen(&last.style) && !chosen(&run.style) => {
                    last.text.push(c);
                }
                _ => {
                    let copied = super::graphics::paint_bytes(&run.style.fill);
                    it.keep(copied)?;
                    it.spend_bytes(copied)?;
                    *kept_bytes += copied;
                    let mut style = CharStyle { tracking: tr, ..run.style.clone() };
                    if keep_liga {
                        style.features.push("+liga".to_string());
                    }
                    runs.push(vectorcraft_doc::TextRun { text: c.to_string(), style, inline: run.inline.clone() });
                }
            }
        }
        t.runs = runs;
        // The runs they replace no longer count.
        it.unalloc(before);
        *kept_bytes -= before;
        t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).bounds);
    }
    Ok(())
}

/// A character code of a font carrying its program: the character it stands for (`None` when
/// neither its glyph name nor the font says), its glyph and the glyph's width (ems).
struct Plain {
    ch: Option<char>,
    gid: u32,
    width: f64,
}

impl Plain {
    /// Whether its glyph is drawn: a control code without a glyph of its own only moves the point.
    fn draws(&self) -> bool {
        self.gid != 0 || !self.ch.is_some_and(char::is_control)
    }
}

/// Layout puts a whole grapheme cluster in the fallback font if the file's font lacks part of it.
/// When a character has both kinds of glyph, the caller already chooses outlines.
fn mixed_file_clusters(glyphs: &[Plain], left_out: &HashSet<char>) -> bool {
    if left_out.is_empty() {
        return false;
    }
    let text: String = glyphs.iter().filter_map(|g| g.ch.filter(|c| !c.is_control())).collect();
    let mut start = 0;
    vectorcraft_text::edit::cluster_starts(&text).skip(1).chain([text.len()]).any(|end| {
        let cluster = &text[start..end];
        start = end;
        cluster.chars().any(|c| left_out.contains(&c)) && cluster.chars().any(|c| !left_out.contains(&c))
    })
}

/// The glyph index `CharStrings` gives glyph name `name` in Type 42 font `f`.
fn char_string(f: &Dict, name: &str) -> Option<u32> {
    let Some(Obj::Dict(d)) = f.get(&Key::name("CharStrings")) else { return None };
    d.borrow().get(&Key::name(name)).and_then(Obj::as_num).filter(|g| (0.0..=f64::from(u16::MAX)).contains(g)).map(|g| g as u32)
}

/// The character and glyph of code `code` in font `f`, carrying font program `data`: by the
/// glyph name its `Encoding` gives it (a name such as `A`, `uni20AC` or `Euro` says the
/// character; else the glyph `CharStrings` gives it stands for one in the font's character map
/// or `post` names). The standard encodings (`standard`: whether ISO Latin-1's) have no names
/// here: the code's name in them is used (PLRM 3rd ed., Appendix E.5 and E.6). A code the
/// encoding leaves `.notdef` is read as Latin-1, drawn by that character's glyph.
fn type42_code(f: &Dict, data: &Embedded, code: u8, standard: Option<bool>) -> (Option<char>, u32) {
    let mut name = glyph_name(f, code);
    if &*name == ".notdef"
        && let Some(iso) = standard
    {
        name = Rc::from(standard_name(code, iso));
    }
    if &*name == ".notdef" {
        let c = char::from(code);
        // A font without a character map (an embedded Type 1 font) has that character's glyph
        // by its name. A copy of a standard encoding (`StandardEncoding 256 array copy`) comes
        // here too: its names are the empty systemdict array's.
        let latin = match code {
            0x27 => "quotesingle",
            0x2d => "hyphen",
            0x60 => "grave",
            _ => standard_name(code, true),
        };
        return (Some(c), data.gid_of(c).or_else(|| char_string(f, latin)).or_else(|| char_string(f, ".notdef")).unwrap_or(0));
    }
    let named = named_char(code, &name);
    let gid = char_string(f, &name).or_else(|| named.and_then(|c| data.gid_of(c))).or_else(|| char_string(f, ".notdef")).unwrap_or(0);
    (named.or_else(|| data.char_of(gid)), gid)
}

/// The name the standard encoding (or, when `iso`, the ISO Latin-1 encoding) gives code `code`:
/// the same names in the printable ASCII range but for ISO Latin-1's `minus`; ISO Latin-1's
/// upper half named as Windows-1252 names it, with its soft `hyphen`.
fn standard_name(code: u8, iso: bool) -> &'static str {
    use skrifa::raw::ps::encoding::PredefinedEncoding;
    match (iso, code) {
        (false, _) => PredefinedEncoding::Standard.name(code),
        (true, 0x2d) => "minus",
        (true, 0x20..=0x7e) => PredefinedEncoding::Standard.name(code),
        (true, 0xad) => "hyphen",
        (true, 0xa0) => "space",
        (true, 0xa1..=0xff) => crate::latin::high_name(code).unwrap_or(".notdef"),
        _ => ".notdef",
    }
}

/// How far tracking moves the next character from where the one before it ends, in thousandths of
/// an em: past it, the next character starts a text object of its own ([`stretches`]).
const TRACKING: std::ops::RangeInclusive<f64> = -1000.0..=10000.0;

/// Longest name of a CMap the file defines, with the hyphen before it, that a font name is split
/// at ([`Interp::file_cmap_split`]).
const MAX_CMAP_NAME: usize = 128;

/// The glyph names of the standard, Windows-1252, Mac Roman, Symbol and ITC Zapf Dingbats encodings
/// that type can be set by, with their characters.
static READ_NAMES: std::sync::LazyLock<Vec<(&str, char)>> = std::sync::LazyLock::new(|| {
    use skrifa::raw::ps::encoding::PredefinedEncoding;
    let standard = (0x20u8..=0xff).map(|c| PredefinedEncoding::Standard.name(c));
    let mut names: Vec<_> = standard.chain(crate::latin::names()).chain(super::symbol::names()).filter(|n| *n != ".notdef").collect();
    names.sort_unstable();
    names.dedup();
    names.into_iter().filter_map(|n| Some((n, any_char(n)?))).collect()
});

/// The character glyph name `name` says ([`named_char`]), also one of Symbol or ITC Zapf Dingbats.
fn any_char(name: &str) -> Option<char> {
    named_char(0, name).or_else(|| super::symbol::char_named(name))
}

/// The characters glyph name `name` says at code `code` of an encoding: the one [`named_char`], Symbol or
/// ITC Zapf Dingbats has, else those of a ligature's name and of a name with a suffix
/// ([`super::glyph_list::chars_named`]).
fn any_text(code: u8, name: &str) -> Option<String> {
    let one = named_char(code, name).or_else(|| super::symbol::char_named(name));
    one.map(String::from).or_else(|| super::glyph_list::chars_named(name))
}

/// The characters of `text` that show: control characters have no glyph.
fn shown_chars(text: Option<&str>) -> impl Iterator<Item = char> + Clone {
    text.unwrap_or_default().chars().filter(|c| !c.is_control())
}

/// One code of characters `text`, for a glyph shown by name.
fn one_code(text: Option<&str>) -> Decoded {
    let mut codes = Decoded::default();
    codes.push(0, shown_chars(text));
    codes
}

/// The codes of `s` with the characters of their glyphs `glyphs` in a font the file carries.
fn plain_codes(glyphs: &[Plain], s: &[u8]) -> Decoded {
    let mut codes = Decoded::default();
    for (glyph, &code) in glyphs.iter().zip(s) {
        codes.push(u32::from(code), glyph.ch.filter(|c| !c.is_control()));
    }
    codes
}

/// Which of [`READ_NAMES`] a font can have, by its name: Symbol and dingbats fonts have no Latin
/// letters, whatever font stands in for them. `Own` has the font's table in [`super::symbol`].
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum GlyphNames {
    Any,
    Own(&'static str),
    Dingbats,
}

impl GlyphNames {
    fn of(font: &str) -> Self {
        if let Some(table) = super::symbol::table(font) {
            return Self::Own(table);
        }
        let family = split_name(bare_name(font)).0.to_ascii_lowercase();
        if ["dingbats", "wingdings", "webdings"].iter().any(|d| family.contains(d)) { Self::Dingbats } else { Self::Any }
    }

    fn has(self, glyph: &str) -> bool {
        match self {
            Self::Any => true,
            Self::Own(table) => super::symbol::has_glyph(table, glyph),
            Self::Dingbats => glyph == "space",
        }
    }
}

/// Most Type 1 fonts read from their encrypted parts.
const MAX_TYPE1: usize = 256;

/// The warning for CID-keyed type in a CIDFont the file doesn't carry whose CIDs stand for no
/// characters, or whose character collection isn't known.
pub(super) const MISSING_CID_FONT: &str = "CID-keyed type in a font the file doesn't carry was left out";

/// The warning for characters whose font cannot draw the notdef glyph.
pub(super) const NO_NOTDEF: &str = "characters without a glyph were left out: their font has no glyph for missing characters";

/// Most bytes the decoded codes of [`Interp::named_cid_type`] take for each byte of a string: two
/// lists of codes (16 bytes a code) and their characters (up to 4 bytes a character, a few
/// characters a code).
const DECODED_BYTES: usize = 64;

/// Most bytes a show operator holds for each code it sets as type, in any font: the code with its
/// number of characters (16, twice that while the list grows), its character and glyph (up to 32),
/// its width (16), its move (40) and whether the font kept from the file has its character (1).
/// Reordered text shares this allowance between its character and layout preparation buffers.
const SHOWN_BYTES: usize = 128;

/// Reserve decoded UTF-8 and working buffers for characters beyond the first in a code.
fn extra_char_bytes(chars: usize) -> usize {
    chars.saturating_sub(1) * SHOWN_BYTES
}

/// The warning for type in a predefined CMap whose mappings VectorCraft doesn't have.
pub(super) const UNREAD_CMAP: &str = "type in a CMap that couldn't be read was left out";

/// The warning when a stand-in for a predefined CMap may change a character in the document or its
/// glyph form.
pub(super) const NEAR_CMAP: &str = "type in a CMap that VectorCraft doesn't have may show other characters, or other forms of them";

/// The warning for codes of a predefined CMap whose CIDs VectorCraft doesn't have, shown in the
/// document as the notdef glyph.
pub(super) const UNMAPPED_CMAP: &str = "characters in a CMap that VectorCraft doesn't have are shown as missing glyphs";

/// The warning in place of [`NEAR_CMAP`], [`UNMAPPED_CMAP`] and [`UNREAD_CMAP`] for a file that doesn't
/// show characters read that way: they are only measured, say, which can move what the file draws.
pub(super) const UNSHOWN_CMAP: &str =
    "type that isn't shown is in a CMap that VectorCraft doesn't have: what the file places by the size of that type may lie in other places";

/// The warning in place of [`MISSING_CID_FONT`] and [`NO_NOTDEF`] for a file that doesn't show the
/// characters without a glyph.
pub(super) const UNSHOWN_GLYPHS: &str =
    "type that isn't shown has characters without a glyph: what the file places by the size of that type may lie in other places";

/// Take [`UNSHOWN_CMAP`] and [`UNSHOWN_GLYPHS`] out of the warnings of a file, those of its page and of
/// its editing copy, when another of them says that shown characters may differ from the file's or are
/// left out.
pub(super) fn drop_unshown_note(warnings: &mut Vec<String>) {
    for (unshown, shown) in [(UNSHOWN_CMAP, &[NEAR_CMAP, UNMAPPED_CMAP, UNREAD_CMAP][..]), (UNSHOWN_GLYPHS, &[MISSING_CID_FONT, NO_NOTDEF][..])] {
        if warnings.iter().any(|w| shown.contains(&w.as_str())) {
            warnings.retain(|w| w != unshown);
        }
    }
}

/// The warnings that say the document lacks characters or glyphs the file shows, or may show other
/// ones ([`crate::is_loss`]).
pub(super) const LOSSES: [&str; 8] =
    [MISSING_CID_FONT, NO_NOTDEF, UNREAD_CMAP, NEAR_CMAP, UNMAPPED_CMAP, UNREAD_NAMES, TOO_MANY_TABLES, OTHER_OUTLINES];

/// The warning for type whose encoding has glyph names that say no letter, in an EPS or legacy `.ai` file.
pub(super) const UNREAD_NAMES: &str = "type whose glyph names couldn't be read may show other characters";

/// The warning for a TrueType font in the file past [`super::type42::MAX_TABLES`].
pub(super) const TOO_MANY_TABLES: &str =
    "a font in the file that lists more than 256 tables wasn't read: its type may show in another font or be left out";

/// The warning for a font in the file whose glyphs aren't TrueType outlines ([`super::type42::Font::drawn`]).
pub(super) const OTHER_OUTLINES: &str = "some glyph outlines in the file cannot be drawn, so those glyphs may show in another font or be left out";

/// Most Type 42 fonts whose TrueType data is kept between glyphs.
const MAX_TYPE42: usize = 16;

/// The characters code `code` of font `f` stands for: its glyph name's, or the code read as
/// Latin-1 when the font names no glyph for it (a font found by name, whose program isn't run).
/// `None` for a name that says no character and a code Symbol or ITC Zapf Dingbats leaves out.
fn code_text(f: &Dict, code: u8) -> Option<String> {
    match &*glyph_name(f, code) {
        ".notdef" => super::symbol::left_out(f).is_none_or(|gaps| gaps.get(usize::from(code)) != Some(&true)).then(|| String::from(char::from(code))),
        name => any_text(code, name),
    }
}

/// The code font `f`'s `Encoding` gives glyph name `name`, if any.
fn encoded(f: &Dict, name: &str) -> Option<u8> {
    encoding_code(f.get(&Key::name("Encoding")), name)
}

/// The glyph name font `f`'s `Encoding` gives code `code` (`.notdef` without one).
fn glyph_name(f: &Dict, code: u8) -> Rc<str> {
    encoding_name(f.get(&Key::name("Encoding")), code)
}

/// Most bytes a name has (PLRM 3rd ed., appendix B, table B.1). Glyph names are read for each
/// character shown: a longer one is not copied, hashed or compared, and names no glyph.
const MAX_NAME: usize = 127;

/// Is `name` longer than [`MAX_NAME`]? A byte that isn't UTF-8 is a U+FFFD of three bytes in the
/// text of a name (`cvn`), and counts as the one byte it was.
pub(super) fn too_long(name: &str) -> bool {
    let given = || name.chars().map(|c| if c == char::REPLACEMENT_CHARACTER { 1 } else { c.len_utf8() }).sum::<usize>();
    name.len() > MAX_NAME && (name.len() > 3 * MAX_NAME || given() > MAX_NAME)
}

/// The code encoding array `encoding` gives glyph name `name`, if any, read in place.
fn encoding_code(encoding: Option<&Obj>, name: &str) -> Option<u8> {
    let items = encoding?.items().filter(|_| !too_long(name))?.borrow();
    // A code is a byte: only the first 256 entries have one.
    items.iter().take(256).position(|o| o.is(name)).and_then(|i| u8::try_from(i).ok())
}

/// The glyph name encoding array `encoding` gives code `code` (`.notdef` without one).
fn encoding_name(encoding: Option<&Obj>, code: u8) -> Rc<str> {
    encoding
        .and_then(|e| e.items()?.get(usize::from(code)))
        .filter(|o| match o {
            Obj::Name(n) | Obj::Exec(n) => !too_long(n),
            o => o.text_len() <= MAX_NAME,
        })
        .and_then(|o| o.text())
        .unwrap_or_else(|| Rc::from(".notdef"))
}

/// Decode a glyph name directly or look it up in the printable ASCII range of the standard
/// encoding (PLRM 3rd ed., Appendix E.6), among the Windows-1252 names at code `code` or in the
/// Adobe Glyph List ([`super::glyph_list`]). A name of a character that never shows says none.
pub(super) fn named_char(code: u8, name: &str) -> Option<char> {
    if let Some(c) = glyph_char(name) {
        return Some(c).filter(|c| !super::glyph_list::never_shows(*c));
    }
    use skrifa::raw::ps::encoding::PredefinedEncoding;
    if let Some(c) = (0x20u8..0x7F).find(|c| PredefinedEncoding::Standard.name(*c) == name) {
        // The standard encoding has curly quotes where ASCII has the straight quote and the grave.
        return Some(match c {
            0x27 => '\u{2019}',
            0x60 => '\u{2018}',
            c => char::from(c),
        });
    }
    crate::latin::glyph(code, name).or_else(|| super::glyph_list::char_named(name))
}

/// The entries [`Interp::transformed`] and [`Interp::named_cid_font`] set in a font's copy.
const COPY_KEYS: [&str; 3] = ["FontMatrix", "FontName", GLYPH_UNITS];

/// Most entries of a copy of font dictionary `font`: its own and those of [`COPY_KEYS`] it lacks,
/// the glyph units only in a CIDFont.
fn copy_entries(font: &Dict) -> usize {
    let cid = font.contains_key(&Key::name("CIDFontType"));
    font.len() + COPY_KEYS.iter().filter(|k| (cid || **k != GLYPH_UNITS) && !font.contains_key(&Key::name(k))).count()
}

/// A copy of font dictionary `font` with room for the entries of [`COPY_KEYS`]. A clone of the map
/// would also take the room of the entries the program has removed from it.
fn copied(font: &Dict) -> Dict {
    let mut copy = Dict::with_capacity(copy_entries(font));
    copy.extend(font.iter().map(|(k, v)| (k.clone(), v.clone())));
    copy
}

/// The memory a copy of font dictionary `font` ([`copied`]) takes: a hash map has room for a power
/// of two of entries and uses at most 7/8 of it, and leaves one free in a small one.
fn font_bytes(font: &DictRef) -> usize {
    let entries = copy_entries(&font.borrow());
    (entries + (entries / 7).max(1)).next_power_of_two().max(4).saturating_mul(std::mem::size_of::<(Key, Obj)>())
}

/// The character a glyph name stands for (`A`, `space`, `uni20AC`), or `None` for a name that says no
/// character this way. Eight digits after `uni` are two characters
/// ([`chars_named`](super::glyph_list::chars_named)).
pub(super) fn glyph_char(name: &str) -> Option<char> {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return Some(c);
    }
    if name.strip_prefix("uni").is_some_and(|hex| hex.len() == 8) {
        return None;
    }
    if let Some(hex) = name.strip_prefix("uni").or_else(|| name.strip_prefix('u'))
        && hex.len() <= 8
        && hex.chars().all(|c| c.is_ascii_hexdigit())
        && let Some(c) = u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
    {
        return Some(c);
    }
    match name {
        "space" => Some(' '),
        "bullet" => Some('\u{2022}'),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        COPY_KEYS, Dict, DictRef, Key, Obj, Op, Point, PsError, SHOWN_BYTES, Typed, UNREAD_NAMES, copied, extra_char_bytes, font_bytes, glyph_char,
        paint_bytes,
    };
    use crate::import::tests_memory::GRADIENT;
    use crate::import::tests_strings::after;
    use crate::import::tests_type1::{helvetica_with, required_ligature_setup};

    /// The runs made to split ligatures, and those for the signs of a Symbol font, count with their copies of a
    /// gradient before each is made: type that would need too much memory ends the program before they are, and
    /// what was counted is released, also when a second feature replaces the runs.
    #[test]
    fn runs_made_for_ligatures_and_signs_count_with_their_paint_while_they_are_made() {
        use vectorcraft_text::test_fonts::{SYMBOL_CODES, symbol_map_font};

        let symbol = symbol_map_font("Symbol Counts", "Symbol,Counts", SYMBOL_CODES).unwrap();
        assert_eq!(vectorcraft_text::FontDb::global().add_font(symbol), 1);
        let signs = "/Symbol,Counts 20 selectfont".to_string();
        let latin = "/SourceSerif4-Regular 20 selectfont".to_string();
        // Each `fi` and each space after it is a run of its own. The required ligature of lam and alef takes a
        // second feature, whose runs replace the first ones one by one.
        let arabic = "\u{627}\u{644} \u{627}\u{644}".to_string();
        // There is room for the runs there are and two more for each ligature or sign. The rooms of the runs of
        // both features, 5 and 7, count together.
        for (font, text, runs, copies, room) in
            [(latin, "fi ".repeat(40), 80, 80, 81), (required_ligature_setup(), arabic, 3, 4, 12), (signs, "×".repeat(40), 40, 40, 81)]
        {
            let room = room * size_of::<vectorcraft_doc::TextRun>();
            let program = format!("{GRADIENT} {font}");
            let mut it = after(program.as_bytes());
            let paint = paint_bytes(&it.g.paint);
            assert!(paint > 100_000, "{paint}");
            let codes: Vec<(u32, usize)> = text.chars().map(|c| (u32::from(c), 1)).collect();
            let typed = Typed::of(&text, &codes, false);
            let before = it.allocated();
            it.peak = before;
            let (t, ..) = it.set_placed_text(&typed, Point::ZERO, false).unwrap();
            assert_eq!(t.runs.len(), runs, "{text}");
            assert_eq!((it.peak - before, it.allocated()), (copies * paint + room, before), "{text}");
            // Memory for all but one byte.
            it.alloc((1 << 30) - before - copies * paint - room + 1).unwrap();
            let before = it.allocated();
            let end = it.set_placed_text(&typed, Point::ZERO, false).map(drop);
            assert_eq!(end, Err(PsError::Limit("the program uses too much memory")), "{text}");
            assert_eq!(it.allocated(), before, "{text}");
            it.release();
        }
    }

    /// The runs of split ligatures count with their copies of a gradient while the procedure of `kshow` runs,
    /// so type shown from inside it needs memory for both. What was counted is released when that runs out.
    #[test]
    fn runs_that_split_ligatures_count_while_the_procedure_of_kshow_runs() {
        // Each string has 8 runs. The inner one is not painted, so only the outer one stays.
        let program = format!(
            "{GRADIENT} /SourceSerif4-Regular 20 selectfont 10 20 moveto \
             {{ pop pop gsave nulldevice 10 20 moveto {{ pop pop }} (fi fi fi fi ) kshow grestore }} (fi fi fi fi )"
        );
        let mut it = after(program.as_bytes());
        let paint = paint_bytes(&it.g.paint);
        assert!(paint > 100_000, "{paint}");
        let before = it.allocated();
        it.peak = before;
        assert_eq!(it.op(Op::KShow), Ok(()));
        // To whole copies: the strings and the runs themselves take less than one.
        assert_eq!(((it.peak - before) / paint, (it.allocated() - before) / paint), (16, 8));
        it.release();

        let mut it = after(program.as_bytes());
        it.alloc((1 << 30) - it.allocated() - 15 * paint - paint / 2).unwrap();
        let before = it.allocated();
        assert_eq!(it.op(Op::KShow), Err(PsError::Limit("the program uses too much memory")));
        // The path of the state that the procedure saved still counts, and no copy of the paint.
        assert_eq!((it.allocated() - before) / paint, 0);
        it.release();
    }

    /// A letter whose glyph name says no character is noted once its type is added: type past the ends of a
    /// gradient that paints from 0 to 100 is left out, and gives no warning for its letters.
    #[test]
    fn glyph_names_that_say_no_character_are_not_noted_for_type_left_out() {
        let cases = [
            ("10 20 moveto (\\310) show", 1),
            ("1000 20 moveto (\\310) show", 0),
            ("1000 20 moveto {pop pop} (A\\310) kshow", 0),
            ("1000 20 moveto (A\\310) [0 20 0 20] xyshow", 0),
            // Two pieces of type, one of them past the end.
            ("10 20 moveto (\\310A) [990 20] xshow", 1),
            ("10 20 moveto (A\\310) [990 20] xshow", 0),
        ];
        for (shown, notes) in cases {
            let r = helvetica_with("dup 200 /nosuchglyph put", &format!("{GRADIENT} {shown} 0 0 5 5 rectfill"));
            assert_eq!(r.warnings.iter().filter(|w| w.as_str() == UNREAD_NAMES).count(), notes, "{shown}: {:?}", r.warnings);
        }
    }

    /// Release the bytes charged for the first code when the second code cannot fit.
    #[test]
    fn expanded_glyph_names_release_memory_when_decoding_runs_out() {
        let mut it = after(
            b"/Helvetica findfont dup length dict begin { 1 index /FID ne { def } { pop pop } ifelse } forall\n\
              /Encoding StandardEncoding 256 array copy dup 200 /uni00410042 put def\n\
              currentdict end /TestEncoding exch definefont pop /TestEncoding 20 selectfont <c8c8>",
        );
        let room = 2 * (1 + SHOWN_BYTES) + extra_char_bytes(2);
        it.alloc((1 << 30) - it.allocated() - room).unwrap();
        let before = it.allocated();
        it.peak = before;
        assert_eq!(it.op(Op::StringWidth), Err(PsError::Limit("the program uses too much memory")));
        assert_eq!(it.peak, before + room);
        assert_eq!(it.allocated(), before);
        it.release();
    }

    /// A copy of a font's dictionary takes no more memory than [`font_bytes`] counts for it, also
    /// when the program has removed most of the dictionary's entries.
    #[test]
    fn copies_of_a_font_take_the_memory_counted_for_them() {
        let entries = |n: usize| {
            let own = (0..n).map(|i| Key::name(&format!("k{i}")));
            own.chain([Key::name("CIDFontType")]).map(|k| (k, Obj::Null)).collect::<Dict>()
        };
        let room = |font: &Dict| {
            let mut copy = copied(font);
            copy.extend(COPY_KEYS.map(|k| (Key::name(k), Obj::Null)));
            copy.capacity() * std::mem::size_of::<(Key, Obj)>()
        };
        for n in 0..200 {
            let font = entries(n);
            assert_eq!(copied(&font).len(), n + 1);
            assert!(room(&font) <= font_bytes(&DictRef::new(font)), "{n} entries");
        }
        let mut emptied = entries(4000);
        emptied.retain(|k, _| *k == Key::name("CIDFontType"));
        assert_eq!(emptied.len(), 1);
        assert!(room(&emptied) <= font_bytes(&DictRef::new(emptied)), "3999 entries removed");
    }

    #[test]
    fn glyph_char_rejects_plus_in_hex() {
        assert_eq!(glyph_char("uni20AC"), Some('€'));
        assert_eq!(glyph_char("u1F600"), Some('\u{1F600}'));
        assert_eq!(glyph_char("uni1F600"), Some('\u{1F600}'));
        assert_eq!(glyph_char("uni00010041"), None, "two groups of four digits");
        assert_eq!(glyph_char("uni+041"), None);
        assert_eq!(glyph_char("u+41"), None);
    }
}
