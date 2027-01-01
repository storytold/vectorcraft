//! The fonts an imported document's type names that aren't available or have no glyph for some of its
//! characters, and the notes importers give on them.

use std::borrow::Cow;
#[cfg(not(target_arch = "wasm32"))]
use std::collections::BTreeSet;
use std::collections::{HashMap, HashSet};
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
use std::sync::Arc;

use vectorcraft_doc::{Document, Node, NodeKind, TextObject};

#[cfg(not(target_arch = "wasm32"))]
use super::type1::{Type1Names, installed_type1_fonts, names_regular, style_name, type1_for};
use super::{FontDb, FontFace, FontMatch};

/// The start of the note on families that aren't available, before ": " and their names.
pub const MISSING_FONTS_NOTE: &str = "fonts that aren't available show in the fallback font until they are";
/// The start of the note on families that aren't available whose type is drawn in fonts the file
/// carries, before ": " and their names.
pub const CARRIED_FONTS_NOTE: &str =
    "fonts that aren't available show as the file draws them, in the fonts it carries, until their text is edited (then in the fallback font)";
/// The start of the note on styles that aren't available in a family that is, before ": " and
/// their names.
pub const MISSING_STYLES_NOTE: &str = "font styles that aren't available show in the closest style of their family until they are";
/// The start of the note on styles that aren't available in a family that is, whose type is drawn
/// in fonts the file carries, before ": " and their names.
pub const CARRIED_STYLES_NOTE: &str = "font styles that aren't available show as the file draws them, in the fonts it carries, until their text is edited (then in the closest style of their family)";
/// The start of the note on unavailable fonts whose names are close to an installed font's,
/// before ": " and their PostScript names, each with the font it shows in.
pub const OTHER_FACES_NOTE: &str = "fonts that aren't available show in an installed font of a similar name until their font is changed";
/// The start of the note on fonts type names that are installed as Type 1 fonts, which can't be
/// read, before ": " and the family and style each with the Type 1 font's PostScript name. It says
/// nothing of what the type shows in: the other notes on the same fonts do (the fonts the file
/// carries, or another font).
pub const TYPE1_FONTS_NOTE: &str = "fonts installed only as Type 1 files (.pfb, .pfa, .t1), which can't be read yet";
/// The start of the note on available fonts that have no glyph for some of the characters set in
/// them, before ": " and their families and styles.
pub const LACKING_GLYPHS_NOTE: &str =
    "type in fonts without a glyph for some of its characters shows those characters in another font, when one has them";

/// Most fonts each note names.
const MAX_NAMED: usize = 64;

/// The family, style and version type names, and the available face it is drawn in: `None` when the
/// family isn't available, or once the face is listed in [`UnavailableFonts::lacking`].
type DrawnFaces = HashMap<(String, String, Option<String>), Option<Arc<FontFace>>>;

/// The fonts a document's type names that aren't available or lack glyphs for it
/// ([`FontDb::unavailable_fonts`]), each once a list, in the order the type comes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnavailableFonts {
    /// Families whose type is drawn in fonts the file carries.
    pub carried: Vec<String>,
    /// Families whose type is drawn in the fallback font.
    pub missing: Vec<String>,
    /// Families with their styles, where the family is available and the style isn't, whose type is
    /// drawn in fonts the file carries.
    pub carried_styles: Vec<String>,
    /// Families with their styles, where the family is available and the style isn't, whose type is
    /// drawn in the closest style of the family.
    pub missing_styles: Vec<String>,
    /// PostScript names a file gave fonts that aren't installed, each with the family and style of
    /// the installed font of a similar name that its type is drawn in
    /// ([`vectorcraft_doc::CharStyle::font_postscript`]): `Machine-Bold (Machine Bold)`.
    pub other_faces: Vec<String>,
    /// The family and style of type listed above whose font is installed as a Type 1 font
    /// (read only for that note), each with that font's PostScript name: `Machine Bold (Machine-Bold)`.
    pub type1: Vec<String>,
    /// Families with their styles of the available fonts type is drawn in that have no glyph for
    /// some of its characters, which are drawn in a fallback font.
    pub lacking: Vec<String>,
}

impl UnavailableFonts {
    /// A note for each list that names a font. A name that holds a comma and a space is in quotation
    /// marks.
    pub fn notes(&self) -> Vec<String> {
        [
            (CARRIED_FONTS_NOTE, &self.carried),
            (MISSING_FONTS_NOTE, &self.missing),
            (CARRIED_STYLES_NOTE, &self.carried_styles),
            (MISSING_STYLES_NOTE, &self.missing_styles),
            (OTHER_FACES_NOTE, &self.other_faces),
            (TYPE1_FONTS_NOTE, &self.type1),
            (LACKING_GLYPHS_NOTE, &self.lacking),
        ]
        .into_iter()
        .filter(|(_, names)| !names.is_empty())
        .map(|(note, names)| format!("{note}: {}", names.iter().map(|name| listed(name)).collect::<Vec<_>>().join(", ")))
        .collect()
    }

    /// Is `warning` one of [`Self::notes`]?
    pub fn is_note(warning: &str) -> bool {
        [CARRIED_FONTS_NOTE, MISSING_FONTS_NOTE, CARRIED_STYLES_NOTE, MISSING_STYLES_NOTE, OTHER_FACES_NOTE, TYPE1_FONTS_NOTE, LACKING_GLYPHS_NOTE]
            .iter()
            .any(|note| warning.starts_with(note))
    }
}

impl FontDb {
    /// The fonts that the type of `d` ([`for_each_text`]) names and that aren't available as named
    /// ([`Self::resolve`]), at most 64 a list. Type drawn in a font the file carries (bound to that
    /// type) is listed apart from type in a substitute; a font both happen to is in both lists. Type
    /// that keeps the PostScript name a file gave its font ([`vectorcraft_doc::CharStyle::font_postscript`])
    /// and isn't drawn in the fonts the file carries is listed by that name when its family and style
    /// resolve exactly to a face whose PostScript names all differ from it, ignoring ASCII case.
    /// Runs without text and inline graphics name none. An available font that layout takes a
    /// fallback font beside, because it has no glyph for a visible character of its type, is listed too.
    /// Type in any of the lists above it whose font is an
    /// installed Type 1 font (by name, see the `type1` module) is also listed apart, with that font
    /// (type in an installed face by its kept PostScript name alone), unless an installed face that
    /// can be read has that font's PostScript name ([`Self::find_postscript`]), or its family has
    /// the style spelled out and the kept name didn't find the font: the Type 1 fonts are looked
    /// for only then, and kept until the font folders or the catalog change.
    pub fn unavailable_fonts(&self, d: &Document) -> UnavailableFonts {
        let mut out = UnavailableFonts::default();
        let mut faces = DrawnFaces::new();
        // The family, style and kept PostScript name of each listed run, once.
        // With whether only the PostScript name may find its Type 1 font: type set in an installed
        // face of its family and style (listed by its kept name) is in no other Type 1 font.
        let mut listed: Vec<(&str, &str, Option<&str>, bool)> = Vec::new();
        let mut listed_once = HashSet::new();
        // Each family and style's match, and the displayed version's PostScript names.
        let mut matches = HashMap::new();
        for_each_text(d, |t| {
            let file_faces = self.file_faces(t);
            for (i, run) in t.runs.iter().enumerate() {
                let (family, style) = (run.style.font_family.as_str(), run.style.font_style.as_str());
                if family.is_empty() || run.text.is_empty() || run.inline.is_some() {
                    continue;
                }
                let carried = file_faces.get(i).is_some_and(Option::is_some);
                let version = run.style.font_version.as_deref().filter(|_| run.style.font_postscript.is_some());
                let resolved = matches.entry((family, style, version)).or_insert_with(|| {
                    self.resolve(family, style).map(|(face, found)| {
                        let face = if version.is_some() && found == FontMatch::Exact {
                            self.face_version(family, style, version).unwrap_or(face)
                        } else {
                            face
                        };
                        let names = face.postscript_names();
                        (found, face, names)
                    })
                });
                let found = resolved.as_ref().map_or(FontMatch::Missing, |(found, _, _)| *found);
                let other_face = run
                    .style
                    .font_postscript
                    .as_ref()
                    .zip(resolved.as_ref())
                    .filter(|(name, (_, _, aliases))| !aliases.iter().any(|alias| alias.eq_ignore_ascii_case(name)));
                let (list, name) = match (found, carried, other_face) {
                    (FontMatch::Exact | FontMatch::Missing, true, _) => (&mut out.carried, family.to_string()),
                    (FontMatch::Exact, _, Some((name, (_, face, _)))) => (&mut out.other_faces, format!("{name} ({} {})", face.family, face.style)),
                    (FontMatch::Exact, _, _) => continue,
                    (FontMatch::Missing, false, _) => (&mut out.missing, family.to_string()),
                    (FontMatch::Style, true, _) => (&mut out.carried_styles, format!("{family} {style}")),
                    (FontMatch::Style, false, _) => (&mut out.missing_styles, format!("{family} {style}")),
                };
                if list.len() < MAX_NAMED && !list.contains(&name) {
                    list.push(name);
                }
                let key = (family, style, run.style.font_postscript.as_deref(), found == FontMatch::Exact);
                if listed_once.insert(key) {
                    listed.push(key);
                }
            }
            self.list_lacking_faces(t, &mut faces, &mut out.lacking);
        });
        #[cfg(not(target_arch = "wasm32"))]
        if !listed.is_empty() {
            let fonts = self.type1_fonts();
            for (family, style, postscript, name_only) in listed {
                if out.type1.len() >= MAX_NAMED || vectorcraft_doc::cancel::check().is_err() {
                    break;
                }
                let Some(font) = self.unread_type1(&fonts, family, style, postscript, name_only) else { continue };
                // Type in an installed face is named by its kept name, which is the Type 1 font's.
                let name = if name_only { font.postscript.clone() } else { format!("{} ({})", format!("{family} {style}").trim(), font.postscript) };
                if !out.type1.contains(&name) {
                    out.type1.push(name);
                }
            }
        }
        // The web has no font folders to look in.
        #[cfg(target_arch = "wasm32")]
        let _ = listed;
        out
    }

    /// The font of `fonts` that is the font of type in `family` and `style`, whose file kept the
    /// PostScript name `postscript` for it ([`type1_for`]), and `None` when that font can be read
    /// from another file.
    #[cfg(not(target_arch = "wasm32"))]
    fn unread_type1<'a>(
        &self,
        fonts: &'a [Type1Names],
        family: &str,
        style: &str,
        postscript: Option<&str>,
        name_only: bool,
    ) -> Option<&'a Type1Names> {
        let (font, by_name) = type1_for(fonts, family, style, postscript, name_only)?;
        // The font is installed in a format that can be read too.
        if self.find_postscript(&font.postscript).is_some() {
            return None;
        }
        // So is the style, spelled out (`Bold It` is Bold Italic; Regular for Roman or
        // Normal), under another PostScript name, unless the name the file kept is the
        // Type 1 font's.
        let spelled = style_name(style);
        let installed = |style: &str| matches!(self.resolve(family, style), Some((_, FontMatch::Exact)));
        let readable = !by_name && (installed(&spelled) || (names_regular(&spelled) && installed("Regular")));
        (!readable).then_some(font)
    }

    /// For each family and style of `fonts`, which the type of `d` names and which aren't available as
    /// named: the PostScript name of the installed Type 1 font that is that font and can't be read, as
    /// [`TYPE1_FONTS_NOTE`] names it. A PostScript name the file kept for type in that family and
    /// style finds the font first. All `None` on the web, which has no font folders to look in.
    pub fn type1_names(&self, d: &Document, fonts: &[(&str, &str)]) -> Vec<Option<String>> {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = d;
            vec![None; fonts.len()]
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if fonts.is_empty() {
                return Vec::new();
            }
            let type1 = self.type1_fonts();
            if type1.is_empty() {
                return vec![None; fonts.len()];
            }
            let mut kept: HashMap<(&str, &str), BTreeSet<&str>> = HashMap::new();
            for_each_text(d, |t| {
                for run in t.runs.iter().filter(|run| !run.text.is_empty() && run.inline.is_none()) {
                    if let Some(name) = run.style.font_postscript.as_deref() {
                        kept.entry((run.style.font_family.as_str(), run.style.font_style.as_str())).or_default().insert(name);
                    }
                }
            });
            fonts
                .iter()
                .map(|&(family, style)| {
                    // Every kept name is looked up before the family and style, which another font can answer.
                    let mut names = kept.get(&(family, style)).into_iter().flatten().copied();
                    let by_name = names.find_map(|name| self.unread_type1(&type1, family, style, Some(name), true));
                    let found = by_name.or_else(|| self.unread_type1(&type1, family, style, None, false));
                    found.map(|font| font.postscript.clone())
                })
                .collect()
        }
    }

    /// Bring the notes on unavailable fonts ([`UnavailableFonts::notes`]) among `warnings`, given when
    /// `d` was read, up to date after fonts were added. Recompute the lists from the document's
    /// text, then append still-unavailable families from the original notes, including those
    /// named by type imported as outlines, up to the same limit per list. The refreshed notes
    /// replace the original notes at the position of the first one.
    pub fn refresh_unavailable_notes(&self, warnings: &mut Vec<String>, d: &Document) {
        let Some(at) = warnings.iter().position(|w| UnavailableFonts::is_note(w)) else { return };
        let mut fonts = self.unavailable_fonts(d);
        let append = |note: &str, list: &mut Vec<String>| {
            for names in warnings.iter().filter_map(|w| w.strip_prefix(note)?.strip_prefix(": ")) {
                for family in names_in(names) {
                    if list.len() >= MAX_NAMED {
                        return;
                    }
                    if !family.is_empty() && !list.iter().any(|name| *name == family) && !self.has_family(&family) {
                        list.push(family.into_owned());
                    }
                }
            }
        };
        append(CARRIED_FONTS_NOTE, &mut fonts.carried);
        append(MISSING_FONTS_NOTE, &mut fonts.missing);
        warnings.retain(|w| !UnavailableFonts::is_note(w));
        warnings.splice(at..at, fonts.notes());
    }

    /// Adds to `lacking` the available faces that have no glyph for a character `t` sets in them, by
    /// the family and style of each face. The text is taken as layout shapes it: runs in a font the
    /// file carries keep that font and are left out, a composite font's runs are set in the fonts of
    /// its parts, and adjacent runs that shape alike are one piece.
    fn list_lacking_faces(&self, t: &TextObject, faces: &mut DrawnFaces, lacking: &mut Vec<String>) {
        if lacking.len() >= MAX_NAMED {
            return;
        }
        let carried = crate::layout::in_file_fonts(self, t);
        let t = carried.as_ref().map_or(t, |(set, _)| set);
        let split = self.composite_split(t);
        let runs = split.as_ref().map_or(&t.runs, |(split, _)| &split.runs);
        let mirrored = crate::MirroredBytes::of(t);
        for piece in crate::shape::shaped_pieces(runs).iter().filter(|piece| !piece.inline) {
            if lacking.len() >= MAX_NAMED {
                return;
            }
            let style = piece.st;
            if style.font_family.is_empty() || style.file_font_id.is_some() {
                continue;
            }
            let (family, name, version) = (&style.font_family, &style.font_style, &style.font_version);
            let drawn_in = faces.entry((family.clone(), name.clone(), version.clone())).or_insert_with(|| {
                let (face, found) = self.resolve(family, name)?;
                (found != FontMatch::Missing).then(|| self.face_version(family, name, version.as_deref()).unwrap_or(face))
            });
            if let Some(face) = drawn_in.take_if(|face| crate::shape::lacks_a_glyph(face, piece, &mirrored)) {
                let name = format!("{} {}", face.family, face.style);
                if !lacking.contains(&name) {
                    lacking.push(name);
                }
            }
        }
    }
}

/// `name` as a note lists it: in quotation marks when it holds the list's separator or starts with a
/// quotation mark, with each closing mark inside it doubled, so that [`names_in`] reads it whole.
fn listed(name: &str) -> Cow<'_, str> {
    if name.contains(", ") || name.starts_with('“') { format!("“{}”", name.replace('”', "””")).into() } else { name.into() }
}

/// The names of a note's `list` of names, as [`listed`] writes them.
fn names_in(list: &str) -> impl Iterator<Item = Cow<'_, str>> {
    let mut rest = Some(list);
    std::iter::from_fn(move || {
        let list = rest?;
        let (name, after) = quoted(list).unwrap_or_else(|| match list.split_once(", ") {
            Some((name, after)) => (name.into(), Some(after)),
            None => (list.into(), None),
        });
        rest = after;
        Some(name)
    })
}

/// The name in quotation marks that `list` starts with, and the list after it.
fn quoted(list: &str) -> Option<(Cow<'_, str>, Option<&str>)> {
    let text = list.strip_prefix('“')?;
    let mut marks = text.match_indices('”').map(|(at, mark)| (at, at + mark.len()));
    // A doubled mark is part of the name.
    let (end, next) = loop {
        let (at, next) = marks.next()?;
        if !text[next..].starts_with('”') {
            break (at, next);
        }
        marks.next();
    };
    let after = &text[next..];
    let after = if after.is_empty() { None } else { Some(after.strip_prefix(", ")?) };
    Some((text[..end].replace("””", "”").into(), after))
}

#[cfg(not(target_arch = "wasm32"))]
impl FontDb {
    /// The folders and files the Type 1 search reads ([`installed_type1_fonts`]): the database's
    /// own folders ([`FontDb::with_font_dirs`]), else those of the font scan
    /// ([`super::dirs::type1_roots`]).
    fn type1_roots(&self) -> Vec<(PathBuf, Option<PathBuf>)> {
        match &self.type1_dirs {
            Some(dirs) => dirs.iter().map(|dir| (dir.clone(), None)).collect(),
            None => super::dirs::type1_roots(),
        }
    }

    /// The Type 1 fonts in the folders the search reads ([`installed_type1_fonts`]), kept until
    /// the catalog scans again ([`craft::font_catalog::Catalog::completed_scans`]: a change in the
    /// font folders leads to a scan) or VectorCraft's own folders change
    /// ([`super::dirs::font_dirs_changes`]), so a file with many placed files that name missing
    /// fonts reads the folders once, and the folders are listed only then. A search cut short by a
    /// cancel isn't kept. A Type 1 file written again in place, which changes no folder, is read
    /// again only after the next scan.
    pub(super) fn type1_fonts(&self) -> Arc<Vec<Type1Names>> {
        self.type1_fonts_keyed((self.catalog.completed_scans(), super::dirs::font_dirs_changes()), || self.type1_roots())
    }

    /// [`Self::type1_fonts`] kept by `key`; `roots` gives the folders and files to read when it
    /// isn't the key kept.
    fn type1_fonts_keyed(&self, key: (u64, u64), roots: impl FnOnce() -> Vec<(PathBuf, Option<PathBuf>)>) -> Arc<Vec<Type1Names>> {
        if let Some((kept, fonts)) = &*self.type1_cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
            && *kept == key
        {
            return fonts.clone();
        }
        let fonts = Arc::new(installed_type1_fonts(&roots()));
        if vectorcraft_doc::cancel::check().is_ok() {
            *self.type1_cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some((key, fonts.clone()));
        }
        fonts
    }
}

/// Calls `f` with each text object in the layers, symbols, graph designs, patterns and mounted art of `d`.
/// Includes text in opacity masks.
pub fn for_each_text<'a>(d: &'a Document, mut f: impl FnMut(&'a TextObject)) {
    let mut visit = |n: &'a Node| {
        if let NodeKind::Text(t) = &n.kind {
            f(t);
        }
    };
    let resources = d.symbols.iter().map(|s| &s.art).chain(d.graph_designs.iter().map(|g| &g.art)).chain(d.patterns.iter().flat_map(|p| &p.art));
    for root in d.layers.iter().chain(resources).chain(d.mounted_art.iter().map(|(art, _)| art)) {
        vectorcraft_doc::swatches::walk_with_masks(root, &mut visit);
    }
}

#[cfg(test)]
mod tests {
    use kurbo::{Point, Rect, Shape};
    use vectorcraft_doc::{CharStyle, FILE_FONT_MIME, FileFont, FileFonts, ImageBlob, NodeId};

    use super::*;
    #[cfg(not(target_arch = "wasm32"))]
    use crate::fontdb::type1::type1_font;
    use crate::{FileFontInfo, FileGlyph, build_file_font};

    /// A document with one point type object for each (family, style, text) of `type_in`.
    fn document(type_in: &[(&str, &str, &str)]) -> Document {
        let mut d = Document::new(100.0, 100.0);
        d.layers.clear();
        for (i, (family, style, text)) in type_in.iter().enumerate() {
            let style = CharStyle { font_family: (*family).into(), font_style: (*style).into(), ..Default::default() };
            let t = TextObject::point(Point::ZERO, text, style);
            d.layers.push(Arc::new(Node::new(NodeId(100 + i as u64), NodeKind::Text(Box::new(t)))));
        }
        d
    }

    fn db() -> FontDb {
        let db = FontDb::with_font_dirs(vec![]);
        let face = crate::test_fonts::named_copy(false, ("Unavtest Sans", "Regular", "1.0", "UnavtestSans-Regular")).unwrap();
        assert_eq!(db.add_font(face), 1);
        db
    }

    #[test]
    fn a_style_its_family_lacks_is_listed_apart_from_a_missing_family() {
        let d = document(&[
            ("Unavtest Sans", "Condensed Black", "Headline"),
            ("Unavtest Sans", "Regular", "Body"),
            ("Unavtest Nowhere", "Bold", "Note"),
            ("Unavtest Sans", "Condensed Black", "Again"),
        ]);
        let fonts = db().unavailable_fonts(&d);
        let want = UnavailableFonts {
            missing: vec!["Unavtest Nowhere".into()],
            missing_styles: vec!["Unavtest Sans Condensed Black".into()],
            ..Default::default()
        };
        assert_eq!(fonts, want);
        let notes = fonts.notes();
        assert_eq!(notes, [format!("{MISSING_FONTS_NOTE}: Unavtest Nowhere"), format!("{MISSING_STYLES_NOTE}: Unavtest Sans Condensed Black")]);
        assert!(notes.iter().all(|n| UnavailableFonts::is_note(n)));
        assert!(!UnavailableFonts::is_note("the file draws nothing"));
    }

    /// A font with one bracket of a pair draws the other one where it is set right to left, so it is listed
    /// as lacking a glyph only for text set left to right.
    #[test]
    fn a_font_with_the_mirrored_bracket_lacks_no_glyph_of_right_to_left_text() {
        let db = db();
        let font = crate::test_fonts::remapped_source_sans("Unavtest Bracket", "UnavtestBracket-Regular", &[('א', 'A'), ('a', 'a'), ('(', '(')]);
        assert_eq!(db.add_font(font.unwrap()), 1);
        let lacking = |text| db.unavailable_fonts(&document(&[("Unavtest Bracket", "Regular", text)])).lacking;
        assert_eq!(lacking("א)"), Vec::<String>::new());
        assert_eq!(lacking("a)"), ["Unavtest Bracket Regular"]);
    }

    #[test]
    fn notes_drop_the_fonts_that_became_available() {
        let d = document(&[
            ("Unavtest Sans", "Regular", "Body"),
            ("Unavtest Never, Display", "Regular", "Else"),
            ("Unavtest Never, Display, Tall", "Bold", "Note"),
        ]);
        let db = db();
        // `Unavtest Outlined` is named by type that came in as outlines.
        let read = |missing: &[&str]| UnavailableFonts { missing: missing.iter().map(|f| (*f).to_string()).collect(), ..Default::default() }.notes();
        let mut warnings = vec!["one".to_string()];
        warnings.extend(read(&["Unavtest Never, Display", "Unavtest Never, Display, Tall", "Unavtest Outlined"]));
        warnings.push("two".into());
        let face = crate::test_fonts::named_copy(false, ("Unavtest Never, Display, Tall", "Regular", "1.0", "UnavtestLate-Regular")).unwrap();
        assert_eq!(db.add_font(face), 1);
        db.refresh_unavailable_notes(&mut warnings, &d);
        let styles = format!("{MISSING_STYLES_NOTE}: “Unavtest Never, Display, Tall Bold”");
        assert_eq!(
            warnings,
            ["one".to_string(), format!("{MISSING_FONTS_NOTE}: “Unavtest Never, Display”, Unavtest Outlined"), styles, "two".into()]
        );

        let mut none = vec!["one".to_string()];
        db.refresh_unavailable_notes(&mut none, &d);
        assert_eq!(none, ["one"], "a file read without notes on fonts gets none");
    }

    /// Type that came in as outlines names its family in the note alone.
    #[test]
    fn refreshed_notes_keep_the_outlined_families_whose_names_hold_a_comma() {
        let names = ["Unavtest Gone, Unavtest Sans", "“Unavtest Quoted”", "Unavtest “Display”, Sans", "Unavtest Plain"];
        let missing = names.map(String::from).to_vec();
        let mut warnings = UnavailableFonts { missing, ..Default::default() }.notes();
        let read = warnings.clone();
        // `Unavtest Sans` alone is available.
        db().refresh_unavailable_notes(&mut warnings, &document(&[("Unavtest Sans", "Regular", "Body")]));
        assert_eq!(warnings, read);
    }

    #[test]
    fn refreshed_notes_include_families_beyond_the_original_limit() {
        let families: Vec<String> = (0..MAX_NAMED).map(|i| format!("Unavtest Missing {i}")).collect();
        let mut type_in = vec![("Unavtest Late", "Regular", "x")];
        type_in.extend(families.iter().map(|family| (family.as_str(), "Regular", "x")));
        let d = document(&type_in);
        let db = db();
        let mut warnings = db.unavailable_fonts(&d).notes();
        assert!(!warnings[0].contains(families.last().unwrap().as_str()));

        let face = crate::test_fonts::named_copy(false, ("Unavtest Late", "Regular", "1.0", "UnavtestLate-Regular")).unwrap();
        assert_eq!(db.add_font(face), 1);
        db.refresh_unavailable_notes(&mut warnings, &d);
        assert_eq!(warnings, [format!("{MISSING_FONTS_NOTE}: {}", families.join(", "))]);
    }

    #[test]
    fn type_in_resources_and_opacity_masks_names_its_fonts() {
        let mut d = document(&[
            ("Unavtest Symbol", "Regular", "Symbol"),
            ("Unavtest Graph", "Regular", "Graph"),
            ("Unavtest Pattern", "Regular", "Pattern"),
            ("Unavtest Mask", "Regular", "Mask"),
        ]);
        let mask = d.layers.pop().unwrap();
        let pattern = d.layers.pop().unwrap();
        let graph = d.layers.pop().unwrap();
        let symbol = d.layers.pop().unwrap();
        d.symbols.push(vectorcraft_doc::Symbol { name: "Symbol".into(), art: symbol, dynamic: false });
        d.graph_designs.push(vectorcraft_doc::GraphDesign { name: "Graph".into(), art: graph });
        d.patterns.push(vectorcraft_doc::PatternDef::new("Pattern", vec![pattern]));
        let mut masked = Node::group(NodeId(104), vec![]);
        masked.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new((*mask).clone(), true)));
        d.layers.push(Arc::new(masked));
        assert_eq!(db().unavailable_fonts(&d).missing, ["Unavtest Mask", "Unavtest Symbol", "Unavtest Graph", "Unavtest Pattern"]);
    }

    #[test]
    fn a_style_drawn_in_the_files_own_font_is_listed_as_carried_until_the_text_changes() {
        let glyph = FileGlyph { ch: 'x', outline: Rect::new(0.0, 0.0, 400.0, 700.0).to_path(0.1), advance: 500.0 };
        let info = FileFontInfo { family: "Unavtest Sans".into(), style: "Black".into(), ..Default::default() };
        let blob = ImageBlob::new(FILE_FONT_MIME, build_file_font(&info, &[glyph]).unwrap());
        let mut d = document(&[("Unavtest Sans", "Black", "x")]);
        d.images.insert("carried".into(), blob);
        let set_text = |d: &mut Document, text: &str| {
            let NodeKind::Text(t) = &mut Arc::make_mut(d.layers.last_mut().unwrap()).kind else { panic!("text") };
            t.runs[0].text = text.into();
            if t.file_fonts.is_none() {
                let font = FileFont { family: "Unavtest Sans".into(), style: "Black".into(), key: "carried".into() };
                t.file_fonts = Some(Box::new(FileFonts::new(vec![font], text)));
            }
        };
        set_text(&mut d, "x");
        let db = db();
        assert_eq!(db.unavailable_fonts(&d).missing_styles, ["Unavtest Sans Black"], "the file's font isn't bound yet");
        assert!(db.bind_document_file_fonts(&mut d).is_empty());
        assert_eq!(db.unavailable_fonts(&d), UnavailableFonts { carried_styles: vec!["Unavtest Sans Black".into()], ..Default::default() });
        set_text(&mut d, "xx");
        assert_eq!(db.unavailable_fonts(&d), UnavailableFonts { missing_styles: vec!["Unavtest Sans Black".into()], ..Default::default() });
    }

    /// Type that keeps the PostScript name a file gave its font is listed by that name when its
    /// family and style are an installed face of another name, and only then: not when the face has
    /// that name in any ASCII case, nor apart from the family when the family isn't installed.
    #[test]
    fn a_kept_postscript_name_of_another_face_is_listed_with_the_face_it_shows_in() {
        let mut d = document(&[
            ("Unavtest Sans", "Regular", "Headline"),
            ("Unavtest Sans", "Regular", "Body"),
            ("Unavtest Sans", "Regular", "Caption"),
            ("Unavtest Nowhere", "Bold", "Note"),
        ]);
        let names = ["Unavtest-Sans-Regular", "UnavtestSans-Regular", "UNAVTESTSANS-REGULAR", "UnavtestNowhere-Bold"];
        for (node, name) in d.layers.iter_mut().zip(names) {
            let NodeKind::Text(t) = &mut Arc::make_mut(node).kind else { panic!("text") };
            t.runs[0].style.font_postscript = Some(name.into());
        }
        let fonts = db().unavailable_fonts(&d);
        let want = UnavailableFonts {
            missing: vec!["Unavtest Nowhere".into()],
            other_faces: vec!["Unavtest-Sans-Regular (Unavtest Sans Regular)".into()],
            ..Default::default()
        };
        assert_eq!(fonts, want);
        let notes = fonts.notes();
        assert_eq!(notes[1], format!("{OTHER_FACES_NOTE}: Unavtest-Sans-Regular (Unavtest Sans Regular)"));
        assert!(UnavailableFonts::is_note(&notes[1]));

        let db = db();
        let alternate = crate::test_fonts::named_copy(true, ("Unavtest Sans", "Regular", "2.0", "UnavtestSansAlternate")).unwrap();
        assert_eq!(db.add_font(alternate), 1);
        let NodeKind::Text(t) = &mut Arc::make_mut(&mut d.layers[1]).kind else { panic!("text") };
        t.runs[0].style.font_style = "regular".into();
        t.runs[0].style.font_version = Some("2.0".into());
        let font = FileFont { family: "Unavtest Sans".into(), style: "regular".into(), key: "carried-version".into() };
        t.file_fonts = Some(Box::new(FileFonts::new(vec![font], "Body")));
        let glyph = FileGlyph { ch: 'B', outline: Rect::new(0.0, 0.0, 400.0, 700.0).to_path(0.1), advance: 500.0 };
        let info = FileFontInfo { family: "Unavtest Sans".into(), style: "Regular".into(), ..Default::default() };
        d.images.insert("carried-version".into(), ImageBlob::new(FILE_FONT_MIME, build_file_font(&info, &[glyph]).unwrap()));
        assert!(db.bind_document_file_fonts(&mut d).is_empty());
        let NodeKind::Text(t) = &d.layers[1].kind else { panic!("text") };
        assert!(t.file_fonts.as_ref().unwrap().face("carried-version").is_some());
        assert!(db.file_faces(t).is_empty());
        let fonts = db.unavailable_fonts(&d);
        assert!(fonts.other_faces.iter().any(|face| face == "UnavtestSans-Regular (Unavtest Sans Regular)"), "{fonts:?}");
    }

    /// Type whose font is installed only as a Type 1 font (PFB or PFA), which the font scan can't
    /// read, is named in a note of its own with that font, found by the PostScript name the file
    /// kept, by its full name, or by its PostScript name split at any of its hyphens into the
    /// family (or its family name) and the style: a Book or Plain face for Regular, short style
    /// names (`It`, `Cn`) spelled out, and the `PS`, `MT` or `PSMT` that PDF import leaves out of
    /// a name left out too, or kept for a family that keeps it. Type in a family by its family name
    /// takes what a PostScript name adds to the family before its hyphen as style. A font named
    /// for its family alone, or with no hyphen, answers Regular, Roman or Normal but not Book. Type in a font that is nowhere isn't, nor is type in
    /// another style of an installed Type 1 family, nor a regular style of a family whose only
    /// Type 1 font has a PostScript name without a hyphen that isn't the family's.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn type_in_an_installed_type1_font_says_so() {
        let dir = std::env::temp_dir().join(format!("vc-unavailable-type1-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        // A name past the length kept, full of hyphens: the font is skipped.
        let long_name = format!("UnavtestLong{}", "-X".repeat(64));
        let fonts = [
            ("sub/UNAVT1.PFB", "UnavtestOne-Bold", "Unavtest One", "Unavtest One Bold"),
            ("Wide.pfa", "UnavtestWide", "Unavtest Wide", "Unavtest Wide"),
            ("full.pfb", "UTFullB", "", "Unavtest Full Bold"),
            ("thin.t1", "UnavtestThin-Roman", "Another Name", "Another Name"),
            ("fam.pfa", "Zzfam-Roman", "Unavtest Fam", ""),
            ("cmbx.pfb", "UnavtestCmbx", "Unavtest Cm", "Unavtest Cm Bold Extended"),
            ("book.pfb", "UnavtestBk-Book", "Unavtest Bk", "Unavtest Bk Book"),
            ("serif.pfa", "Unavtest-Serif-Roman", "", ""),
            ("short-it.pfb", "UnavtestShort-BoldIt", "", ""),
            ("short-cn.pfb", "UnavtestShort-Cn", "", ""),
            ("plain.pfa", "UnavtestPl-Plain", "", ""),
            ("bold-italic.pfa", "UnavtestFb-Bold-Italic", "Unavtest Fb", ""),
            ("caps-bdcn.pfb", "UnavtestCaps-BDCN", "", ""),
            ("caps-bdit.pfb", "UnavtestCaps-BDIT", "", ""),
            ("long.pfa", long_name.as_str(), "Unavtest Long", ""),
            ("pr-book.pfb", "UnavtestPr-Book", "", ""),
            ("pr-regular.pfb", "UnavtestPr-Regular", "", ""),
            ("nh.pfa", "UnavtestNh", "", ""),
            ("sp.pfb", "UnavtestSp-BoldIt", "", ""),
            ("mt.pfb", "UnavtestMtPS-BoldMT", "", ""),
            ("bare-mt.pfa", "UnavtestBareMT", "", ""),
            ("keep-mt.pfb", "UnavtestKeepMT-Bold", "", ""),
            ("fc.pfb", "UnavtestFcCondensed-Bold", "Unavtest Fc", ""),
            ("fc-cn.pfb", "UnavtestFcCn-Black", "Unavtest Fc", ""),
            ("fc-ex.pfa", "UnavtestFcExpanded-Roman", "Unavtest Fc", ""),
        ];
        for (file, postscript, family, full) in fonts {
            let pfb = file.to_ascii_lowercase().ends_with("pfb");
            std::fs::write(dir.join(file), type1_font(postscript, family, full, pfb)).unwrap();
        }
        let db = FontDb::with_font_dirs(vec![dir.clone()]);
        assert!(db.resolve("Unavtest One", "Bold").is_none_or(|(_, found)| found != FontMatch::Exact), "the scan reads no Type 1 font");
        let mut d = document(&[
            ("Unavtest Machine", "Bold", "Kept name"),
            ("Unavtest One", "Bold", "Full name"),
            ("Unavtest Wide", "Regular", "Regular style"),
            ("Unavtest Wide", "Bold", "Other style"),
            ("Unavtest Thin", "Regular", "Split name"),
            ("Unavtest Full", "Bold", "Full name only"),
            ("Unavtest Fam", "Regular", "Family name"),
            ("Unavtest Cm", "Regular", "No hyphen"),
            ("Unavtest Bk", "Regular", "Book face"),
            ("Unavtest Serif", "Regular", "Two hyphens"),
            ("Unavtest Short", "Bold Italic", "Short style"),
            ("Unavtest Short", "Condensed", "Short style"),
            ("Unavtest Pl", "Regular", "Plain face"),
            ("Unavtest Pl", "Plain", "Plain asked"),
            ("Unavtest Fb", "Italic", "Another style's tail"),
            ("Unavtest Caps", "Bold Condensed", "All capitals"),
            ("Unavtest Caps", "Bold Italic", "All capitals"),
            ("Unavtest Long", "Regular", "Long name"),
            ("Unavtest Pr", "Regular", "Regular before Book"),
            ("Unavtest Nh", "Regular", "No hyphen, no full name"),
            ("Unavtest Sp", "Bold It", "Style with a space"),
            ("Unavtest Mt", "Bold", "PS and MT left out"),
            ("Unavtest Bare", "Regular", "MT left out"),
            ("Unavtest Keep MT", "Bold", "MT kept in the family"),
            ("Unavtest Wide", "Book", "Book of a font named for its family"),
            ("Unavtest Nh", "Book", "Book of a hyphenless name"),
            ("Unavtest Nh", "Roman", "Roman of a hyphenless name"),
            ("Unavtest Fc", "Bold", "Another width by its family name"),
            ("Unavtest Fc", "Condensed Bold", "The width by its family name"),
            ("Unavtest Fc", "Condensed Black", "A short width by its family name"),
            ("Unavtest Fc", "Expanded", "A width of a regular face by its family name"),
            ("Unavtest Nowhere", "Bold", "Nowhere"),
        ]);
        let NodeKind::Text(t) = &mut Arc::make_mut(&mut d.layers[0]).kind else { panic!("text") };
        t.runs[0].style.font_postscript = Some("unavtestone-bold".into());
        // The long name kept by its type too, so only the length keeps the font out.
        for node in &mut d.layers {
            let NodeKind::Text(t) = &mut Arc::make_mut(node).kind else { panic!("text") };
            if t.runs[0].style.font_family == "Unavtest Long" {
                t.runs[0].style.font_postscript = Some(long_name.clone());
            }
        }
        let notes = db.unavailable_fonts(&d).notes();
        let _ = std::fs::remove_dir_all(&dir);
        let type1: Vec<&String> = notes.iter().filter(|n| n.starts_with(TYPE1_FONTS_NOTE)).collect();
        assert_eq!(type1.len(), 1, "{notes:?}");
        assert!(UnavailableFonts::is_note(type1[0]));
        for named in [
            "Unavtest Machine Bold (UnavtestOne-Bold)",
            "Unavtest One Bold (UnavtestOne-Bold)",
            "Unavtest Wide Regular (UnavtestWide)",
            "Unavtest Thin Regular (UnavtestThin-Roman)",
            "Unavtest Full Bold (UTFullB)",
            "Unavtest Fam Regular (Zzfam-Roman)",
            "Unavtest Bk Regular (UnavtestBk-Book)",
            "Unavtest Serif Regular (Unavtest-Serif-Roman)",
            "Unavtest Short Bold Italic (UnavtestShort-BoldIt)",
            "Unavtest Short Condensed (UnavtestShort-Cn)",
            "Unavtest Pl Regular (UnavtestPl-Plain)",
            "Unavtest Pl Plain (UnavtestPl-Plain)",
            "Unavtest Caps Bold Condensed (UnavtestCaps-BDCN)",
            "Unavtest Caps Bold Italic (UnavtestCaps-BDIT)",
            "Unavtest Pr Regular (UnavtestPr-Regular)",
            "Unavtest Nh Regular (UnavtestNh)",
            "Unavtest Sp Bold It (UnavtestSp-BoldIt)",
            "Unavtest Mt Bold (UnavtestMtPS-BoldMT)",
            "Unavtest Bare Regular (UnavtestBareMT)",
            "Unavtest Keep MT Bold (UnavtestKeepMT-Bold)",
            "Unavtest Nh Roman (UnavtestNh)",
            "Unavtest Fc Condensed Bold (UnavtestFcCondensed-Bold)",
            "Unavtest Fc Condensed Black (UnavtestFcCn-Black)",
            "Unavtest Fc Expanded (UnavtestFcExpanded-Roman)",
        ] {
            assert!(type1[0].contains(named), "{named} in {notes:?}");
        }
        for unnamed in [
            "Unavtest Wide Bold",
            "Unavtest Nowhere",
            "Unavtest Cm",
            "Unavtest Fb",
            "Unavtest Long",
            "UnavtestPr-Book",
            "Unavtest Wide Book",
            "Unavtest Nh Book",
            "Unavtest Fc Bold (",
        ] {
            assert!(!type1[0].contains(unnamed), "{unnamed} in {notes:?}");
        }
        assert!(notes.iter().any(|n| n.starts_with(MISSING_FONTS_NOTE) && n.contains("Unavtest Nowhere")), "{notes:?}");
    }

    /// Type drawn in a font the file carries, whose font is installed only as a Type 1 font, gets
    /// the carried note and the Type 1 note, and the two agree: the Type 1 note doesn't say the
    /// type shows in another font.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn carried_type_in_an_installed_type1_font_gets_notes_that_agree() {
        let dir = std::env::temp_dir().join(format!("vc-unavailable-type1-carried-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("carry.pfb"), type1_font("UnavtestCarry-Black", "Unavtest Carry", "Unavtest Carry Black", true)).unwrap();
        let glyph = FileGlyph { ch: 'x', outline: Rect::new(0.0, 0.0, 400.0, 700.0).to_path(0.1), advance: 500.0 };
        let info = FileFontInfo { family: "Unavtest Carry".into(), style: "Black".into(), ..Default::default() };
        let mut d = document(&[("Unavtest Carry", "Black", "x")]);
        d.images.insert("carried".into(), ImageBlob::new(FILE_FONT_MIME, build_file_font(&info, &[glyph]).unwrap()));
        let NodeKind::Text(t) = &mut Arc::make_mut(d.layers.last_mut().unwrap()).kind else { panic!("text") };
        let font = FileFont { family: "Unavtest Carry".into(), style: "Black".into(), key: "carried".into() };
        t.file_fonts = Some(Box::new(FileFonts::new(vec![font], "x")));
        let db = FontDb::with_font_dirs(vec![dir.clone()]);
        assert!(db.bind_document_file_fonts(&mut d).is_empty());
        let notes = db.unavailable_fonts(&d).notes();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(notes.iter().any(|n| n.starts_with(CARRIED_FONTS_NOTE) && n.contains("Unavtest Carry")), "{notes:?}");
        let type1 = notes.iter().find(|n| n.starts_with(TYPE1_FONTS_NOTE)).unwrap_or_else(|| panic!("{notes:?}"));
        assert!(type1.contains("Unavtest Carry Black (UnavtestCarry-Black)"), "{notes:?}");
        assert!(!type1.contains("show"), "the carried note says what the type shows in: {notes:?}");
    }

    /// Type set in an installed face of its family and style, whose kept PostScript name is another
    /// font's, is named in the Type 1 note only when a Type 1 font has that PostScript name, not
    /// when a Type 1 copy of the same family and style is installed too: that type doesn't show in
    /// another font.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn type_in_an_installed_face_names_a_type1_font_only_by_its_kept_name() {
        let dir = std::env::temp_dir().join(format!("vc-unavailable-type1-exact-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("copy.pfb"), type1_font("UnavtestSansCopy-Roman", "Unavtest Sans", "Unavtest Sans", true)).unwrap();
        std::fs::write(dir.join("kept.pfb"), type1_font("UnavtestKept-Regular", "Unavtest Kept", "Unavtest Kept", true)).unwrap();
        let db = FontDb::with_font_dirs(vec![dir.clone()]);
        let face = crate::test_fonts::named_copy(false, ("Unavtest Sans", "Regular", "1.0", "UnavtestSans-Regular")).unwrap();
        assert_eq!(db.add_font(face), 1);
        let mut d = document(&[("Unavtest Sans", "Regular", "Other name"), ("Unavtest Sans", "Regular", "Type 1 name")]);
        for (node, name) in d.layers.iter_mut().zip(["UnavtestSans-Elsewhere", "UnavtestKept-Regular"]) {
            let NodeKind::Text(t) = &mut Arc::make_mut(node).kind else { panic!("text") };
            t.runs[0].style.font_postscript = Some(name.into());
        }
        let fonts = db.unavailable_fonts(&d);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(fonts.other_faces.len(), 2, "{fonts:?}");
        assert_eq!(fonts.type1, ["UnavtestKept-Regular"], "{fonts:?}");
    }

    /// Each missing font is given with the PostScript name of the Type 1 font installed for it: by
    /// its family and style, or by the name the file kept, and with none for a font that has no
    /// Type 1 file or that an installed face has too.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_missing_font_is_given_the_installed_type1_font_of_its_name() {
        let dir = std::env::temp_dir().join(format!("vc-unavailable-type1-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (file, postscript, family) in [
            ("machine.pfb", "UnavtestMachine-Bold", "Unavtest Machine"),
            ("other.pfb", "UnavtestOtherName", "Unavtest Other"),
            ("both.pfb", "UnavtestBoth-BoldItalic", "Unavtest Both"),
        ] {
            std::fs::write(dir.join(file), type1_font(postscript, family, "", true)).unwrap();
        }
        let db = FontDb::with_font_dirs(vec![dir.clone()]);
        let face = crate::test_fonts::named_copy(false, ("Unavtest Both", "Bold Italic", "1.0", "UnavtestBoth-BoldItalic")).unwrap();
        assert_eq!(db.add_font(face), 1);
        let mut d = document(&[
            ("Unavtest Machine", "Bold", "By name"),
            ("Unavtest Kept", "Regular", "By the kept name"),
            ("Unavtest Both", "Bold It", "Both formats"),
            ("Unavtest Nowhere", "Regular", "No file"),
            ("Unavtest Mounted", "Regular", "In mounted artwork"),
        ]);
        let mut mounted = d.layers.pop().unwrap();
        for art in [&mut d.layers[1], &mut mounted] {
            let NodeKind::Text(t) = &mut Arc::make_mut(art).kind else { panic!("text") };
            t.runs[0].style.font_postscript = Some("UnavtestOtherName".into());
        }
        d.mounted_art.push((mounted, serde_json::Value::Null));
        let asked = [
            ("Unavtest Machine", "Bold"),
            ("Unavtest Kept", "Regular"),
            ("Unavtest Both", "Bold It"),
            ("Unavtest Nowhere", "Regular"),
            ("Unavtest Mounted", "Regular"),
        ];
        let names = db.type1_names(&d, &asked);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(names, [Some("UnavtestMachine-Bold".into()), Some("UnavtestOtherName".into()), None, None, Some("UnavtestOtherName".into())]);
    }

    /// Type in one family and style that kept two PostScript names is given the font that one of them names, also when
    /// the first name has no font and another font answers the family and style.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn each_kept_postscript_name_comes_before_the_family_and_style() {
        let dir = std::env::temp_dir().join(format!("vc-unavailable-type1-kept-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (file, postscript, family) in
            [("family.pfb", "UnavtestShared-Bold", "Unavtest Shared"), ("original.pfb", "UnavtestZOriginal-Bold", "Unavtest Original")]
        {
            std::fs::write(dir.join(file), type1_font(postscript, family, "", true)).unwrap();
        }
        let db = FontDb::with_font_dirs(vec![dir.clone()]);
        let asked = ("Unavtest Shared", "Bold");
        let name = |kept: [&str; 2]| {
            let mut d = document(&[(asked.0, asked.1, "One"), (asked.0, asked.1, "Two")]);
            for (layer, name) in d.layers.iter_mut().zip(kept) {
                let NodeKind::Text(t) = &mut Arc::make_mut(layer).kind else { panic!("text") };
                t.runs[0].style.font_postscript = Some(name.into());
            }
            db.type1_names(&d, &[asked])
        };
        let names = [name(["UnavtestAAbsent-Bold", "UnavtestZOriginal-Bold"]), name(["UnavtestAAbsent-Bold", "UnavtestBAbsent-Bold"])];
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(names, [[Some("UnavtestZOriginal-Bold".to_string())], [Some("UnavtestShared-Bold".to_string())]]);
    }

    /// Type whose PostScript name an installed OpenType face has is not named in the Type 1 note,
    /// though a Type 1 copy of that font is installed too and the type's own style misses the face:
    /// the font is installed in a format that can be read. Nor is type whose style, spelled out, an
    /// installed face of its family has under another PostScript name (Regular for Roman), unless
    /// the PostScript name the file kept is the Type 1 font's.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_type1_font_also_installed_as_opentype_gets_no_type1_note() {
        let dir = std::env::temp_dir().join(format!("vc-unavailable-type1-both-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("both.pfb"), type1_font("UnavtestBoth-BoldItalic", "Unavtest Both", "", true)).unwrap();
        std::fs::write(dir.join("both.pfa"), type1_font("UnavtestBoth-BoldItalic", "Unavtest Both", "", false)).unwrap();
        std::fs::write(dir.join("only.pfb"), type1_font("UnavtestOnly-BoldItalic", "Unavtest Only", "", true)).unwrap();
        std::fs::write(dir.join("ot.pfb"), type1_font("UnavtestOt-BoldItalic", "Unavtest Ot", "", true)).unwrap();
        std::fs::write(dir.join("rm.pfb"), type1_font("UnavtestRm-Roman", "Unavtest Rm", "", true)).unwrap();
        let db = FontDb::with_font_dirs(vec![dir.clone()]);
        let face = crate::test_fonts::named_copy(false, ("Unavtest Both", "Bold Italic", "1.0", "UnavtestBoth-BoldItalic")).unwrap();
        assert_eq!(db.add_font(face), 1);
        let face = crate::test_fonts::named_copy(false, ("Unavtest Ot", "Bold Italic", "1.0", "UnavtestOtOT-BoldItalic")).unwrap();
        assert_eq!(db.add_font(face), 1);
        let face = crate::test_fonts::named_copy(false, ("Unavtest Rm", "Regular", "1.0", "UnavtestRmOT-Regular")).unwrap();
        assert_eq!(db.add_font(face), 1);
        // As PDF import names the font of `Foo-BoldIt`.
        let mut d = document(&[
            ("Unavtest Both", "Bold It", "Both formats"),
            ("Unavtest Only", "Bold It", "Type 1 only"),
            ("Unavtest Ot", "Bold It", "Style installed under another name"),
            ("Unavtest Ot", "Bold It", "Type 1 name kept"),
            ("Unavtest Rm", "Roman", "Regular installed"),
        ]);
        let kept = ["UnavtestBoth-BoldIt", "UnavtestOnly-BoldIt", "UnavtestOt-BoldIt", "UnavtestOt-BoldItalic", "UnavtestRm-Rmn"];
        for (node, name) in d.layers.iter_mut().zip(kept) {
            let NodeKind::Text(t) = &mut Arc::make_mut(node).kind else { panic!("text") };
            t.runs[0].style.font_postscript = Some(name.into());
        }
        let fonts = db.unavailable_fonts(&d);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(fonts.type1, ["Unavtest Only Bold It (UnavtestOnly-BoldItalic)", "Unavtest Ot Bold It (UnavtestOt-BoldItalic)"], "{fonts:?}");
    }

    /// The Type 1 search reads the font folders once: a second check gives the fonts found then,
    /// until the catalog scans again or VectorCraft's own font folders change, the two parts of its
    /// key (given here, as other tests change VectorCraft's folders meanwhile).
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_type1_search_reads_the_folders_again_only_after_a_scan_or_a_change_of_the_folders() {
        let dir = std::env::temp_dir().join(format!("vc-unavailable-type1-cache-{}", std::process::id()));
        let other = dir.with_extension("other");
        for d in [&dir, &other] {
            let _ = std::fs::remove_dir_all(d);
            std::fs::create_dir_all(d).unwrap();
        }
        let font = dir.join("cache.pfb");
        let write = || std::fs::write(&font, type1_font("UnavtestCache-Bold", "Unavtest Cache", "", true)).unwrap();
        write();
        let db = FontDb::with_font_dirs(vec![]);
        let found = |key: (u64, u64)| db.type1_fonts_keyed(key, || vec![(dir.clone(), None), (other.clone(), None)]).len();
        assert_eq!(found((1, 1)), 1);
        std::fs::remove_file(&font).unwrap();
        assert_eq!(found((1, 1)), 1, "the folders aren't read again");
        assert_eq!(found((2, 1)), 0, "a scan has them read again");
        write();
        assert_eq!(found((2, 1)), 0, "the folders aren't read again");
        let changed = found((2, 2));
        let scans = db.catalog().completed_scans();
        db.catalog().rescan();
        let scanned = db.catalog().completed_scans();
        for d in [&dir, &other] {
            let _ = std::fs::remove_dir_all(d);
        }
        assert_eq!(changed, 1, "a change of VectorCraft's folders has them read again");
        assert!(scanned > scans, "each scan moves the key");
    }

    /// [`db`] with "Unavtest Few", whose only face, Regular, has glyphs for `characters` only.
    fn db_with_few(characters: &str) -> FontDb {
        let db = db();
        let few = crate::test_fonts::limited_font("Unavtest Few", "UnavtestFew-Regular", characters).unwrap();
        assert_eq!(db.add_font(few), 1);
        db
    }

    /// The text object of `d`'s first layer.
    fn first_text(d: &mut Document) -> &mut TextObject {
        let NodeKind::Text(t) = &mut Arc::make_mut(&mut d.layers[0]).kind else { panic!("text") };
        t
    }

    #[test]
    fn a_font_without_a_glyph_for_some_of_its_type_is_listed_once() {
        let db = db_with_few("ab");
        let mut d = document(&[
            ("Unavtest Few", "Regular", "ab"),
            ("Unavtest Few", "Regular", "abc"),
            ("Unavtest Few", "Regular", "c"),
            ("Unavtest Sans", "Regular", "abc"),
        ]);
        let fonts = db.unavailable_fonts(&d);
        assert_eq!(fonts, UnavailableFonts { lacking: vec!["Unavtest Few Regular".into()], ..Default::default() });
        let notes = fonts.notes();
        assert_eq!(notes, [format!("{LACKING_GLYPHS_NOTE}: Unavtest Few Regular")]);
        assert!(UnavailableFonts::is_note(&notes[0]));
        // Layout draws the character the font lacks, and only that one, in another face.
        let few = db.face("Unavtest Few", "Regular").unwrap().id();
        let NodeKind::Text(t) = &d.layers[1].kind else { panic!("text") };
        let in_few: Vec<bool> = crate::layout(&db, t).glyphs.iter().map(|g| g.font_id == few).collect();
        assert_eq!(in_few, [true, true, false]);

        d.layers.truncate(1);
        assert_eq!(db.unavailable_fonts(&d), UnavailableFonts::default());
    }

    #[test]
    fn only_visible_characters_as_drawn_count_as_lacking() {
        let db = db_with_few("AB");
        let few = vec!["Unavtest Few Regular".to_string()];
        // An ideographic space, a line break, a soft hyphen and a zero-width space.
        for text in ["A\u{3000}B", "A\nB", "A\u{AD}B", "A\u{200B}B"] {
            assert_eq!(db.unavailable_fonts(&document(&[("Unavtest Few", "Regular", text)])).lacking, Vec::<String>::new(), "{text:?}");
        }
        // A combining mark shows, though it has no width.
        assert_eq!(db.unavailable_fonts(&document(&[("Unavtest Few", "Regular", "A\u{301}")])).lacking, few);
        // It is part of the letter in a font with the composed letter.
        let composed = db_with_few("AÁ");
        assert_eq!(composed.unavailable_fonts(&document(&[("Unavtest Few", "Regular", "A\u{301}")])).lacking, Vec::<String>::new());
        // Capitals stand for the letters All Caps and Small Caps set.
        let mut d = document(&[("Unavtest Few", "Regular", "ab")]);
        assert_eq!(db.unavailable_fonts(&d).lacking, few);
        first_text(&mut d).runs[0].style.all_caps = true;
        assert_eq!(db.unavailable_fonts(&d).lacking, Vec::<String>::new());
        let style = &mut first_text(&mut d).runs[0].style;
        (style.all_caps, style.small_caps) = (false, Some(70.0));
        assert_eq!(db.unavailable_fonts(&d).lacking, Vec::<String>::new());
    }

    /// The face that stands in for a missing style is the one whose glyphs are looked for, until the
    /// type is drawn in the font its file carries. A missing family has no face of its own.
    #[test]
    fn a_stand_in_face_is_listed_as_lacking_unless_the_files_font_draws_the_type() {
        let db = db_with_few("x");
        let mut d = document(&[("Unavtest Few", "Black", "xy"), ("Unavtest Nowhere", "Regular", "\u{5D0}")]);
        let glyph = |ch| FileGlyph { ch, outline: Rect::new(0.0, 0.0, 400.0, 700.0).to_path(0.1), advance: 500.0 };
        let info = FileFontInfo { family: "Unavtest Few".into(), style: "Black".into(), ..Default::default() };
        d.images.insert("carried".into(), ImageBlob::new(FILE_FONT_MIME, build_file_font(&info, &[glyph('x'), glyph('y')]).unwrap()));
        let font = FileFont { family: "Unavtest Few".into(), style: "Black".into(), key: "carried".into() };
        first_text(&mut d).file_fonts = Some(Box::new(FileFonts::new(vec![font], "xy")));
        assert_eq!(db.unavailable_fonts(&d).lacking, ["Unavtest Few Regular"], "the file's font isn't bound yet");
        assert!(db.bind_document_file_fonts(&mut d).is_empty());
        assert_eq!(db.unavailable_fonts(&d).lacking, Vec::<String>::new());
    }

    #[test]
    fn a_composite_fonts_part_is_listed_for_the_characters_it_sets() {
        let db = db_with_few("x");
        let mut composite = vectorcraft_doc::CompositeFont::new("Unavtest Mixed", "Unavtest Few", "Regular");
        composite.parts.roman.font = "Unavtest Sans".into();
        db.set_composite_font(&composite);
        let lacking = |text| db.unavailable_fonts(&document(&[("Unavtest Mixed", "Regular", text)])).lacking;
        assert_eq!(lacking("AB"), Vec::<String>::new());
        assert_eq!(lacking("AB\u{56FD}"), ["Unavtest Few Regular"]);
    }

    #[test]
    fn type_in_available_fonts_and_runs_without_text_give_no_note() {
        let d = document(&[("Unavtest Sans", "Regular", "Body"), ("Unavtest Sans", "Black", ""), ("", "Black", "No family")]);
        assert_eq!(db().unavailable_fonts(&d).notes(), Vec::<String>::new());
    }

    #[test]
    fn each_list_names_a_limited_number_of_fonts() {
        let styles: Vec<String> = (0..MAX_NAMED + 5).map(|i| format!("Cut {i}")).collect();
        let type_in: Vec<(&str, &str, &str)> = styles.iter().map(|s| ("Unavtest Sans", s.as_str(), "x")).collect();
        assert_eq!(db().unavailable_fonts(&document(&type_in)).missing_styles.len(), MAX_NAMED);

        // The limit holds within one text object and from one to the next.
        let db = db();
        let families: Vec<String> = (0..MAX_NAMED + 2).map(|i| format!("Unavtest Few {i}")).collect();
        for (i, family) in families.iter().enumerate() {
            assert_eq!(db.add_font(crate::test_fonts::limited_font(family, &format!("UnavtestFew{i}-Regular"), "a").unwrap()), 1);
        }
        let mut d = document(&[("", "Regular", "b"), (&families[MAX_NAMED + 1], "Regular", "b")]);
        let run = |family: &String| vectorcraft_doc::TextRun::new("b", CharStyle { font_family: family.clone(), ..Default::default() });
        first_text(&mut d).runs = families[..MAX_NAMED + 1].iter().map(run).collect();
        assert_eq!(db.unavailable_fonts(&d).lacking.len(), MAX_NAMED);
    }
}
