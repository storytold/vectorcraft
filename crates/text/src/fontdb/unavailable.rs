//! The fonts an imported document's type names that aren't available, and the notes importers give
//! on them.

use std::borrow::Cow;
use std::collections::HashMap;

use vectorcraft_doc::{Document, Node, NodeKind, TextObject};

use super::{FontDb, FontMatch};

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

/// Most fonts each note names.
const MAX_NAMED: usize = 64;

/// The fonts a document's type names that aren't available ([`FontDb::unavailable_fonts`]), each
/// once a list, in the order the type comes.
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
        ]
        .into_iter()
        .filter(|(_, names)| !names.is_empty())
        .map(|(note, names)| format!("{note}: {}", names.iter().map(|name| listed(name)).collect::<Vec<_>>().join(", ")))
        .collect()
    }

    /// Is `warning` one of [`Self::notes`]?
    pub fn is_note(warning: &str) -> bool {
        [CARRIED_FONTS_NOTE, MISSING_FONTS_NOTE, CARRIED_STYLES_NOTE, MISSING_STYLES_NOTE, OTHER_FACES_NOTE]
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
    /// Runs without text and inline graphics name none.
    pub fn unavailable_fonts(&self, d: &Document) -> UnavailableFonts {
        let mut out = UnavailableFonts::default();
        // Each family and style's match, and the displayed version's PostScript names.
        let mut matches = HashMap::new();
        for_each_text(d, |t| {
            let faces = self.file_faces(t);
            for (i, run) in t.runs.iter().enumerate() {
                let (family, style) = (run.style.font_family.as_str(), run.style.font_style.as_str());
                if family.is_empty() || run.text.is_empty() || run.inline.is_some() {
                    continue;
                }
                let carried = faces.get(i).is_some_and(Option::is_some);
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
            }
        });
        out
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

/// Calls `f` with each text object in the layers, symbols, graph designs and patterns of `d`, those
/// in opacity masks included.
pub fn for_each_text<'a>(d: &'a Document, mut f: impl FnMut(&'a TextObject)) {
    let mut visit = |n: &'a Node| {
        if let NodeKind::Text(t) = &n.kind {
            f(t);
        }
    };
    let resources = d.symbols.iter().map(|s| &s.art).chain(d.graph_designs.iter().map(|g| &g.art)).chain(d.patterns.iter().flat_map(|p| &p.art));
    for root in d.layers.iter().chain(resources) {
        vectorcraft_doc::swatches::walk_with_masks(root, &mut visit);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use kurbo::{Point, Rect, Shape};
    use vectorcraft_doc::{CharStyle, FILE_FONT_MIME, FileFont, FileFonts, ImageBlob, NodeId};

    use super::*;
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
    }
}
