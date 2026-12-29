//! Naming faces in CSS. A CSS font declaration gives a family with a weight, a slant and a width, and
//! viewers pick the family's face nearest to them, so a style CSS has no word for (Skinny, Inline)
//! needs a family name of its own: the face's legacy family name (name ID 1) or its PostScript name.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use craft::font_catalog::{FaceInfo, Source};
use vectorcraft_doc::CharStyle;

use super::build::{WEIGHT_WORDS, css_style_name, face_width, numbered_weight};
use super::face::{FontFace, Variation, VariationAxis};
use super::names::{name, norm};
use super::traits::FontMatch;
use super::{Arc, FontDb, StringId};

#[derive(Default)]
pub(super) struct FileAxes {
    generation: u64,
    ranges: HashMap<(PathBuf, u32), Vec<VariationAxis>>,
}
const FILE_AXES_MAX: usize = 4096;

#[cfg(test)]
thread_local! {
    static AXIS_FILE_READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Why a CSS font declaration can lead to a different face ([`FontDb::css_face`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CssFaceGap {
    /// Another face of the family fits the weight, slant and width as well or better, and neither
    /// the face's legacy family name nor its PostScript name tells the two apart.
    Shared,
    /// Only the PostScript name tells the face from another style of the family.
    PostscriptOnly,
    /// The style isn't installed, and its name says more than a weight and a slant.
    NotInstalled,
}

/// How a CSS font declaration names the face of a character style ([`FontDb::css_face`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CssFace {
    /// `font-style: italic`.
    pub italic: bool,
    /// The names to list before the family, the first one first. Empty when the family, weight,
    /// slant and width lead to the face.
    pub names: Vec<String>,
    /// Why the declaration can lead to another face; `None` when family matching or a legacy
    /// family name identifies this one.
    pub gap: Option<CssFaceGap>,
    /// No name of its own can be listed, and SVG import would read another installed style of the
    /// family from the family, weight and slant.
    pub style_unsaid: bool,
}

/// The face a CSS font declaration asks a family for.
#[derive(Clone, Copy)]
struct Asked {
    weight: f32,
    /// Percent of the normal width.
    width: f32,
    italic: bool,
}

/// How far a face is from the one [`Asked`] for: its width first, then its slant, then its weight.
type Rank = ((bool, f32), bool, (u8, f32));

impl Asked {
    /// The order of CSS Fonts 4 §5.2 (<https://www.w3.org/TR/css-fonts-4/#font-style-matching>):
    /// widths on the asked side of normal before the others, and for a weight of 400 to 500 the
    /// heavier ones up to 500, then the lighter ones, then the rest.
    fn rank(&self, weight: f32, width: f32, italic: bool) -> Rank {
        let other_side = if self.width <= 100.0 { width > self.width } else { width < self.width };
        let heavier = weight >= self.weight;
        let group = match self.weight {
            w if (400.0..=500.0).contains(&w) => match (heavier, weight <= 500.0) {
                (true, true) => 0,
                (false, _) => 1,
                (true, false) => 2,
            },
            w if w < 400.0 => u8::from(weight > self.weight),
            _ => u8::from(!heavier),
        };
        ((other_side, (width - self.width).abs()), italic != self.italic, (group, (weight - self.weight).abs()))
    }
}

/// The order of two [`Rank`]s, the nearer first.
fn nearer(a: &Rank, b: &Rank) -> Ordering {
    let ((side_a, width_a), slant_a, (group_a, weight_a)) = a;
    let ((side_b, width_b), slant_b, (group_b, weight_b)) = b;
    side_a.cmp(side_b).then(width_a.total_cmp(width_b)).then(slant_a.cmp(slant_b)).then(group_a.cmp(group_b)).then(weight_a.total_cmp(weight_b))
}

/// The width a declaration with the Variable Font settings `axes` asks for: `wdth`, else normal.
fn asked_width(axes: &BTreeMap<String, f64>) -> f32 {
    axes.get("wdth").filter(|w| w.is_finite() && **w > 0.0).map_or(100.0, |w| *w as f32)
}

/// A face of a family, loaded or only cataloged.
enum Member {
    Loaded(Arc<FontFace>),
    Cataloged(Box<FaceInfo>, Vec<VariationAxis>),
}

impl Member {
    fn style(&self) -> &str {
        match self {
            Member::Loaded(f) => &f.style,
            Member::Cataloged(f, _) => &f.style,
        }
    }

    /// Its weight, width and slant, with those of the Variable Font settings `axes` it has an axis
    /// for in place of its own.
    fn looks(&self, axes: &BTreeMap<String, f64>) -> (f32, f32, bool) {
        let set = |tag: &[u8; 4], own: f32, ranges: &[VariationAxis]| {
            let requested = axes.iter().find(|(key, value)| key.as_bytes() == tag && value.is_finite());
            match (requested, ranges.iter().find(|axis| &axis.tag == tag)) {
                (Some((_, value)), Some(axis)) => (*value as f32).clamp(axis.min.min(axis.max), axis.max.max(axis.min)),
                _ => own,
            }
        };
        match self {
            Member::Loaded(f) => {
                let ranges = f.axes();
                (set(b"wght", f.weight, &ranges), set(b"wdth", face_width(f), &ranges), f.italic)
            }
            Member::Cataloged(f, ranges) => (set(b"wght", f.weight, ranges), set(b"wdth", f.width, ranges), f.italic),
        }
    }

    fn rank(&self, asked: &Asked, axes: &BTreeMap<String, f64>) -> Rank {
        let (weight, width, italic) = self.looks(axes);
        asked.rank(weight, width, italic)
    }

    /// Its settings on axes other than weight, width and those of `axes`.
    fn other_settings(&self, axes: &BTreeMap<String, f64>) -> Vec<Variation> {
        let own: &[Variation] = match self {
            Member::Loaded(f) => &f.variations,
            Member::Cataloged(f, _) => &f.variations,
        };
        let set = |tag: &[u8; 4]| axes.iter().any(|(k, v)| k.as_bytes() == tag && v.is_finite());
        own.iter().filter(|(tag, _)| tag != b"wght" && tag != b"wdth" && !set(tag)).copied().collect()
    }

    /// Whether both are named instances of one variable font that `axes` set to the same design.
    fn same_design(&self, other: &Member, axes: &BTreeMap<String, f64>) -> bool {
        let file = |m: &Member| match m {
            Member::Loaded(f) => (f.path.clone(), if f.path.is_some() { 0 } else { f.bytes.metadata().as_ptr() as usize }, f.index),
            Member::Cataloged(f, _) => (f.path.clone(), 0, f.index),
        };
        !axes.is_empty()
            && file(self) == file(other)
            && self.looks(axes) == other.looks(axes)
            && self.other_settings(axes) == other.other_settings(axes)
    }

    /// Its legacy family name (name ID 1) when it isn't the family's; `None` for a named instance,
    /// whose file has only the default face's.
    fn legacy_family(&self) -> Option<String> {
        let (family, legacy) = match self {
            Member::Loaded(f) if f.variations.is_empty() => (&f.family, f.metadata().and_then(|font| name(&font, &[StringId::FAMILY_NAME]))),
            Member::Cataloged(f, _) if f.variations.is_empty() => (&f.family, f.legacy_family.clone()),
            _ => return None,
        };
        legacy.filter(|n| !n.eq_ignore_ascii_case(family))
    }

    /// The first of its PostScript names that finds it ([`FontDb::canonical`]), when the font gives one.
    fn postscript(&self) -> Option<String> {
        match self {
            Member::Loaded(f) => f.postscript_names().into_iter().find(|n| f.keys.postscript.contains(&norm(n))),
            Member::Cataloged(f, _) => f.postscript_name.clone(),
        }
        .filter(|n| !n.is_empty())
    }

    /// Whether both, of one family and style, are the same installed face or go by the same legacy
    /// family and PostScript names.
    fn same_names(&self, other: &Member) -> bool {
        let file = |m: &Member| match m {
            Member::Loaded(f) => f.path.clone().map(|path| (path, f.index)),
            Member::Cataloged(f, _) => f.path.clone().map(|path| (path, f.index)),
        };
        let same = |a: Option<String>, b: Option<String>| a.map(|n| norm(&n)) == b.map(|n| norm(&n));
        file(self).is_some_and(|f| Some(f) == file(other))
            || (same(self.legacy_family(), other.legacy_family()) && same(self.postscript(), other.postscript()))
    }

    /// Whether `key` (normalized) is one of its PostScript names or full names.
    fn answers(&self, key: &str) -> bool {
        match self {
            Member::Loaded(f) => f.keys.postscript.iter().chain(&f.keys.full_names).any(|k| k == key),
            Member::Cataloged(f, _) => f.postscript_name.iter().chain(&f.full_name).any(|n| norm(n) == key),
        }
    }
}

/// Whether each [`FontDb::family_members`] face, asked in order, is the first version of its style:
/// the one drawn when no version is asked for.
fn first_versions() -> impl FnMut(&Member) -> bool {
    let mut styles = HashSet::new();
    move |m| styles.insert(norm(m.style()))
}

/// Whether style name `style` says more than a weight and a slant, which a CSS declaration then
/// leaves out: Skinny, or Condensed Bold.
fn beyond_css(style: &str) -> bool {
    let mut rest: String = style.split(|c: char| !c.is_alphanumeric()).filter(|part| numbered_weight(part).is_none()).map(norm).collect();
    if let Some((word, _)) = WEIGHT_WORDS.iter().find(|(word, _)| rest.contains(word)) {
        rest = rest.replacen(word, "", 1);
    }
    for word in ["italic", "oblique", "regular", "normal", "roman", "book"] {
        rest = rest.replacen(word, "", 1);
    }
    !rest.is_empty()
}

impl FontDb {
    /// The faces of `family` (its own name), loaded or installed: each style once, and again for
    /// each version of it that goes by other names.
    fn family_members(&self, family: &str, axes: &BTreeMap<String, f64>) -> Vec<Member> {
        let mut members: Vec<Member> = Vec::new();
        // The places in `members` of each style's versions.
        let mut styles: HashMap<String, Vec<usize>> = HashMap::new();
        let mut is_new = |member: &Member, members: &[Member]| {
            let versions = styles.entry(norm(member.style())).or_default();
            let new = !versions.iter().any(|i| members.get(*i).is_some_and(|known| known.same_names(member)));
            if new {
                versions.push(members.len());
            }
            new
        };
        let mut file_axes = HashMap::new();
        for f in self.read_faces().iter().filter(|f| f.family.eq_ignore_ascii_case(family)) {
            let member = Member::Loaded(f.clone());
            if is_new(&member, &members) {
                members.push(member);
            }
        }
        for f in self.lookup_catalog().styles(family) {
            if !f.family.eq_ignore_ascii_case(family) {
                continue;
            }
            let member = Member::Cataloged(Box::new(f), Vec::new());
            if is_new(&member, &members)
                && let Member::Cataloged(f, _) = member
            {
                // Read axis ranges only when settings matter.
                let ranges = if f.variable && !axes.is_empty() {
                    f.path.as_ref().map_or_else(Vec::new, |path| {
                        if let Some(Member::Loaded(face)) = members
                            .iter()
                            .find(|member| matches!(member, Member::Loaded(face) if face.path.as_ref() == Some(path) && face.index == f.index))
                        {
                            return face.axes();
                        }
                        // Remember empty ranges until the next family lookup.
                        file_axes
                            .entry((path.clone(), f.index))
                            .or_insert_with(|| self.cataloged_axes(&f, f.file_bytes.unwrap_or(0).min(256 << 20)))
                            .clone()
                    })
                } else {
                    Vec::new()
                };
                members.push(Member::Cataloged(f, ranges));
            }
        }
        members
    }

    /// Add to `members`, [`Self::family_members`] of `family`, the faces that documents use from files
    /// of their own ([`Self::use_document_fonts`]), after the loaded and installed ones, which draw a
    /// style both have.
    fn add_document_members(&self, family: &str, members: &mut Vec<Member>) {
        for f in self.document_faces().into_iter().filter(|f| f.family.eq_ignore_ascii_case(family)) {
            let member = Member::Loaded(f);
            if !members.iter().any(|known| norm(known.style()) == norm(member.style()) && known.same_names(&member)) {
                members.push(member);
            }
        }
    }

    /// Read the axis ranges of `face`, a cataloged face, without loading the font into the database.
    pub(super) fn cataloged_axes(&self, face: &FaceInfo, max_len: u64) -> Vec<VariationAxis> {
        let Some(path) = &face.path else { return Vec::new() };
        let index = face.index;
        let mut cache = self.file_axes.lock().unwrap_or_else(|e| e.into_inner());
        let generation = self.catalog.generation();
        if cache.generation != generation {
            cache.ranges.clear();
            cache.generation = generation;
        }
        let cache = &mut cache.ranges;
        let key = (path.clone(), index);
        if let Some(ranges) = cache.get(&key) {
            return ranges.clone();
        }
        if cache.len() >= FILE_AXES_MAX {
            cache.clear();
        }
        #[cfg(test)]
        AXIS_FILE_READS.with(|c| c.set(c.get() + 1));
        let file = self.read_file_axes(face, max_len);
        let ranges = file.iter().find(|(i, _)| *i == index).map_or_else(Vec::new, |(_, ranges)| ranges.clone());
        // Retry reads that yield no ranges.
        if !ranges.is_empty() {
            cache.insert(key, ranges.clone());
        }
        for (i, ranges) in file {
            if cache.len() >= FILE_AXES_MAX {
                break;
            }
            if i != index && !ranges.is_empty() {
                cache.entry((path.clone(), i)).or_insert(ranges);
            }
        }
        ranges
    }

    /// How a CSS declaration of weight `weight`, slant `italic` and the width of `st`'s `wdth`
    /// setting (else normal) names the face of character style `st`. The family alone does when
    /// those lead to the face among the family's installed faces and import resolves the CSS style
    /// name without choosing another face. Otherwise the names are the face's
    /// legacy family name, when the declaration leads to the face among the faces sharing it, and
    /// its PostScript name, each left out when it finds another face. A face that is italic though
    /// its style name doesn't say so is asked for as italic when needed to identify it. When no
    /// legacy family name identifies the face and CSS matching alone cannot, a gap is reported,
    /// even when its PostScript name is listed. The requested font version supplies the names.
    ///
    /// A face a document uses from a file of its own ([`Self::use_document_fonts`]) is told from the
    /// other faces of such files too. They don't change how an installed face is named.
    ///
    /// A composite font and a generic family have no names and no gap.
    pub fn css_face(&self, st: &CharStyle, weight: u16, italic: bool) -> CssFace {
        let plain = CssFace { italic, names: Vec::new(), gap: None, style_unsaid: false };
        if super::is_generic_family(&st.font_family) || self.composite_font(&st.font_family).is_some() {
            return plain;
        }
        let Some((face, FontMatch::Exact)) = self.resolve(&st.font_family, &st.font_style) else {
            return CssFace { gap: beyond_css(&st.font_style).then_some(CssFaceGap::NotInstalled), ..plain };
        };
        let face = if let Some(version) = st.font_version.as_deref() {
            self.face_version(&st.font_family, &st.font_style, Some(version)).unwrap_or(face)
        } else {
            face
        };
        let axes = &st.font_axes;
        let width = asked_width(axes);
        let (family, own) = (face.family.clone(), norm(&face.style));
        let slants_unsaid = face.italic && !italic;
        let mut others = self.family_members(&family, axes);
        let documents = self.is_document_face(face.id);
        if documents {
            self.add_document_members(&family, &mut others);
        }
        let target = Member::Loaded(face);
        let mut drawn = first_versions();
        others.retain(|m| drawn(m) && norm(m.style()) != own && !m.same_design(&target, axes));
        let leads = |italic: bool, among: &[&Member]| {
            let asked = Asked { weight: f32::from(weight), width, italic };
            let rank = target.rank(&asked, axes);
            among.iter().all(|m| nearer(&m.rank(&asked, axes), &rank).is_gt())
        };
        let slants: &[bool] = if slants_unsaid { &[false, true] } else { &[italic] };
        let all: Vec<&Member> = others.iter().collect();
        if let Some(italic) = slants.iter().copied().find(|&slant| {
            leads(slant, &all)
                && !self.resolve(&family, &css_style_name(weight, slant)).is_some_and(|(face, _)| {
                    let style = norm(&face.style);
                    others.iter().any(|m| norm(m.style()) == style)
                })
        }) {
            return CssFace { italic, ..plain };
        }
        let finds_face = |name: &str, slant| {
            self.css_named_face_among(name, weight, slant, axes, documents)
                .is_some_and(|(found_family, style)| found_family.eq_ignore_ascii_case(&family) && norm(&style) == own)
        };
        let mut names = Vec::new();
        let mut italic = italic || slants_unsaid;
        if let Some(legacy) = target.legacy_family() {
            let sharing: Vec<&Member> = others.iter().filter(|m| m.legacy_family().is_some_and(|l| l.eq_ignore_ascii_case(&legacy))).collect();
            if let Some(slant) = slants.iter().find(|i| leads(**i, &sharing) && finds_face(&legacy, **i)) {
                italic = *slant;
                names.push(legacy);
            }
        }
        let has_legacy = !names.is_empty();
        if let Some(postscript) = target.postscript().filter(|name| finds_face(name, italic)) {
            let key = norm(&postscript);
            let shared = others.iter().any(|m| m.postscript().is_some_and(|p| norm(&p) == key));
            if !shared && !names.iter().any(|n: &String| n.eq_ignore_ascii_case(&postscript)) {
                names.push(postscript);
            }
        }
        if names.is_empty()
            && let Some(italic) = slants.iter().copied().find(|&slant| leads(slant, &all))
        {
            return CssFace { italic, style_unsaid: true, ..plain };
        }
        let gap = if names.is_empty() {
            Some(CssFaceGap::Shared)
        } else if !has_legacy && !slants.iter().any(|&slant| leads(slant, &all)) {
            Some(CssFaceGap::PostscriptOnly)
        } else {
            None
        };
        CssFace { italic, style_unsaid: names.is_empty(), names, gap }
    }

    /// The family and style of the installed face that a CSS declaration of family `name`, `weight`,
    /// `italic` and the Variable Font settings `axes` leads to when `name` is a face's PostScript
    /// name, legacy family name or full name. [`Self::css_face`] lists legacy family and PostScript
    /// names. This function also accepts full names. `None` for a family's own name and for an
    /// unknown name.
    ///
    /// A name of a face that is its family's too, in another spelling or language (`TimesNewRoman`),
    /// gives the style that `weight` and `italic` name. When the family has no such style, it gives
    /// the face, if that has the weight and slant.
    ///
    /// A face's own PostScript name gives that face, also when it reads as another family's name
    /// without the spaces and hyphens (`ExampleSans-Inline` beside a family `Example Sans Inline`).
    ///
    /// The faces that documents use from files of their own ([`Self::use_document_fonts`]) are found
    /// too. Of faces a name fits equally well, a loaded or installed one comes first.
    pub fn css_named_face(&self, name: &str, weight: u16, italic: bool, axes: &BTreeMap<String, f64>) -> Option<(String, String)> {
        self.css_named_face_among(name, weight, italic, axes, true)
    }

    /// [`Self::css_named_face`], among the loaded and installed faces alone unless `documents`.
    fn css_named_face_among(&self, name: &str, weight: u16, italic: bool, axes: &BTreeMap<String, f64>, documents: bool) -> Option<(String, String)> {
        if self.composite_font(name).is_some() {
            return None;
        }
        let (mut family, mut style) = self.canonical(name, "");
        if family.eq_ignore_ascii_case(name) {
            return None;
        }
        let mut members = self.family_members(&family, axes);
        let written = |own: Option<String>| own.is_some_and(|n| n.eq_ignore_ascii_case(name));
        let named = |members: &[Member]| members.iter().any(|m| written(m.postscript()) || written(m.legacy_family()));
        let mut installed = named(&members);
        if !installed && let Some(face) = self.exact_postscript(name) {
            installed = true;
            if !face.0.eq_ignore_ascii_case(&family) {
                (family, style) = face;
                members = self.family_members(&family, axes);
            }
        }
        if documents {
            self.add_document_members(&family, &mut members);
            // As above, among the documents' faces when no loaded or installed one has the name.
            if !installed
                && !named(&members)
                && let Some(face) = self.document_faces().into_iter().find(|f| written(Member::Loaded(f.clone()).postscript()))
            {
                (family, style) = (face.family.clone(), face.style.clone());
                members = self.family_members(&family, axes);
                self.add_document_members(&family, &mut members);
            }
        }
        let key = norm(name);
        let asked = Asked { weight: f32::from(weight), width: asked_width(axes), italic };
        // Later versions answer only to a name that none of the first ones has.
        let mut drawn = first_versions();
        let (drawn, others): (Vec<&Member>, Vec<&Member>) = members.iter().partition(|m| drawn(m));
        let by_legacy_name = || {
            [&drawn, &others].into_iter().find_map(|versions| {
                let sharing = versions.iter().copied().filter(|m| m.legacy_family().is_some_and(|l| norm(&l) == key));
                sharing.min_by(|a, b| nearer(&a.rank(&asked, axes), &b.rank(&asked, axes)))
            })
        };
        let found = drawn
            .iter()
            .copied()
            .find(|m| m.postscript().is_some_and(|p| p.eq_ignore_ascii_case(name)))
            .or_else(by_legacy_name)
            .or_else(|| members.iter().find(|m| m.answers(&key)));
        match found {
            Some(member) => {
                let loaded_family = |m: &Member| matches!(m, Member::Loaded(f) if f.keys.families.contains(&key));
                if self.lookup_catalog().family(name).is_some_and(|f| f.eq_ignore_ascii_case(&family)) || members.iter().any(loaded_family) {
                    let style = css_style_name(weight, italic);
                    let wanted = norm(&style);
                    if let Some(member) = members.iter().find(|m| norm(m.style()) == wanted) {
                        return Some((family, member.style().to_string()));
                    }
                    let (own_weight, _, own_slant) = member.looks(axes);
                    if own_weight != asked.weight || own_slant != italic {
                        return Some((family, style));
                    }
                }
                Some((family, member.style().to_string()))
            }
            None if !style.is_empty() => Some((family, style)),
            None => None,
        }
    }

    /// The family and style of the loaded or installed face whose PostScript name is `name`,
    /// ignoring only ASCII case: a bundled one when no installed one has it.
    pub fn exact_postscript(&self, name: &str) -> Option<(String, String)> {
        let key = norm(name);
        let loaded = self
            .read_faces()
            .iter()
            .filter(|f| f.keys.postscript.contains(&key))
            .find(|f| Member::Loaded((*f).clone()).postscript().is_some_and(|p| p.eq_ignore_ascii_case(name)))
            .map(|f| (f.family.clone(), f.style.clone()));
        loaded.or_else(|| {
            let catalog = self.lookup_catalog();
            // The catalog finds one face of all whose names differ only in spaces and hyphens.
            catalog.by_postscript_name(name)?;
            let faces = catalog.faces();
            let named = faces.iter().filter(|f| f.postscript_name.as_ref().is_some_and(|p| p.eq_ignore_ascii_case(name)));
            named.min_by_key(|f| f.source == Source::Bundled).map(|f| (f.family.clone(), f.style.clone()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variable_face_looks_use_supported_axis_ranges() {
        let db = FontDb::with_font_dirs(vec![]);
        let bytes = crate::test_fonts::variable_font().expect("synthetic variable font");
        assert!(db.add_font(bytes) > 0);
        let face = db.face(crate::test_fonts::VARIABLE_FAMILY, "Regular").expect("regular face");
        let bold = db.face(crate::test_fonts::VARIABLE_FAMILY, "Bold").expect("bold face");
        let axes = BTreeMap::from([("wght".to_string(), 900.0), ("wdth".to_string(), 75.0)]);
        let instanced = db.instance(&face, &axes);
        let width = face_width(&face);
        let member = Member::Loaded(face);
        let bold = Member::Loaded(bold);
        assert_eq!(member.looks(&axes), (instanced.axis_value(*b"wght").unwrap(), width, instanced.italic));
        assert!(member.same_design(&bold, &axes));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn cataloged_variable_axis_ranges_are_cached() {
        use crate::test_fonts::{VARIABLE_FAMILY, variable_font};
        let dir = std::env::temp_dir().join(format!("vc-css-axes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut bytes = variable_font().unwrap();
        let path = dir.join("Variable.ttf");
        std::fs::write(&path, &bytes).unwrap();
        let db = FontDb::with_font_dirs(vec![dir.clone()]);
        let face = db.catalog().styles(VARIABLE_FAMILY).into_iter().find(|face| face.variable).unwrap();
        let axes = BTreeMap::from([("wght".to_string(), 650.0)]);
        let reads = || AXIS_FILE_READS.with(std::cell::Cell::get);
        let before = reads();
        assert!(db.cataloged_axes(&face, 1).is_empty());
        assert!(!db.cataloged_axes(&face, bytes.len() as u64).is_empty());
        assert_eq!(reads(), before + 2);
        let members = db.family_members(VARIABLE_FAMILY, &axes);
        assert!(members.iter().any(|m| matches!(m, Member::Cataloged(_, ranges) if !ranges.is_empty())));
        assert_eq!(reads(), before + 2);
        db.family_members(VARIABLE_FAMILY, &axes);
        assert_eq!(reads(), before + 2);
        // Trailing padding changes the file length without changing its faces.
        bytes.extend_from_slice(&[0; 4]);
        std::fs::write(&path, &bytes).unwrap();
        db.catalog().rescan();
        let members = db.family_members(VARIABLE_FAMILY, &axes);
        assert!(members.iter().any(|m| matches!(m, Member::Cataloged(_, ranges) if !ranges.is_empty())));
        assert_eq!(reads(), before + 3);
        db.family_members(VARIABLE_FAMILY, &axes);
        assert_eq!(reads(), before + 3);
        db.changed();
        db.family_members(VARIABLE_FAMILY, &axes);
        assert_eq!(reads(), before + 4);
        // Keep the catalog entries while the font file is invalid.
        std::fs::write(&path, b"invalid font").unwrap();
        db.changed();
        let members = db.family_members(VARIABLE_FAMILY, &axes);
        let unread = members.iter().filter(|m| matches!(m, Member::Cataloged(f, ranges) if f.variable && ranges.is_empty()));
        assert!(unread.count() > 1);
        assert_eq!(reads(), before + 5);
        db.family_members(VARIABLE_FAMILY, &axes);
        assert_eq!(reads(), before + 6);
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    /// Of two installed faces, neither loaded, whose PostScript names differ only in a hyphen, each
    /// name gives its own face, whichever file is scanned first.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_postscript_name_gives_its_own_face_of_two_spelled_alike() {
        use crate::test_fonts::named_copy;
        let hyphened = ("Aliketest Sans", "Inline", "Version 1.000", "AliketestSans-Inline");
        let plain = ("Aliketest Sans Inline", "Regular", "Version 1.000", "AliketestSansInline");
        for (order, files) in [("first", [hyphened, plain]), ("last", [plain, hyphened])] {
            let dir = std::env::temp_dir().join(format!("vc-css-alike-{order}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            for (file, names) in ["a.ttf", "b.ttf"].into_iter().zip(files) {
                std::fs::write(dir.join(file), named_copy(false, names).unwrap()).unwrap();
            }
            let db = FontDb::with_font_dirs(vec![dir.clone()]);
            for (family, style, _, postscript) in files {
                assert_eq!(db.exact_postscript(postscript), Some((family.to_string(), style.to_string())), "{order} {postscript}");
            }
            let found = db.css_named_face("AliketestSans-Inline", 400, false, &BTreeMap::new());
            assert_eq!(found, Some(("Aliketest Sans".to_string(), "Inline".to_string())), "{order}");
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn style_names_that_css_words_cover_say_nothing_more() {
        for (style, beyond) in [("", false), ("Semi Bold Italic", false), ("W3", false), ("Book", false), ("Skinny", true), ("Condensed Bold", true)]
        {
            assert_eq!(beyond_css(style), beyond, "{style}");
        }
    }

    /// A Regular asked of a family of Book (350) and Medium (500) gets the Medium, and a Black gets
    /// the lighter face only when none is as heavy.
    #[test]
    fn weights_are_matched_in_the_order_css_gives() {
        let first = |asked: f32, weights: &[f32]| {
            let asked = Asked { weight: asked, width: 100.0, italic: false };
            weights.iter().copied().min_by(|a, b| nearer(&asked.rank(*a, 100.0, false), &asked.rank(*b, 100.0, false)))
        };
        assert_eq!(first(400.0, &[350.0, 500.0, 600.0]), Some(500.0));
        assert_eq!(first(400.0, &[350.0, 600.0]), Some(350.0));
        assert_eq!(first(300.0, &[100.0, 350.0]), Some(100.0));
        assert_eq!(first(600.0, &[500.0, 900.0]), Some(900.0));
    }
}
