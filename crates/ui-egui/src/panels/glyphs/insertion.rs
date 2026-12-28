//! What a double-click on a glyph no character maps puts into the text at the Type tool's caret or
//! over its selection: the characters that a ligature of the font joins into the glyph
//! ([`FontFace::ligature_texts`]), or one character drawn with it as a glyph choice
//! ([`CharStyle::glyph_alternate`]). The character is the letter the glyph is a form of (the one its
//! substitutions start from, or the one its name gives), or [`PLACEHOLDER`] for a glyph of its own.
//! An insertion is tried on a copy of the document first. When the text around it or its style
//! keeps the glyph from being drawn, the status says so and nothing changes.

use vectorcraft_doc::Document;
use vectorcraft_engine::Session;
use vectorcraft_text::{LigatureText, MAX_STYLE_FEATURES, OtFeatures, edit, glyph_drawn_at, shaped_features};

use super::*;

/// The character that holds the place of a glyph no character stands for. Copied text and searches
/// have it, and it is what a font without the glyph draws.
pub(super) const PLACEHOLDER: char = char::REPLACEMENT_CHARACTER;

/// The most ligature spellings tried for one glyph.
const MAX_TRIED: usize = 4;

/// How the text holds a glyph no character maps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Way {
    /// As the characters of a ligature.
    Ligature,
    /// As one character with a glyph choice.
    Choice(char),
}

impl Way {
    /// How glyph `gid` of `face` goes into the text. `None` for a glyph a character maps and for a
    /// letter's form in one place of a word (`init`, `medi`, `fina`, `isol`), which the letter takes
    /// by itself there.
    pub(super) fn of(face: &FontFace, gid: u32) -> Option<Self> {
        face.unencoded_glyphs().binary_search(&gid).ok()?;
        if !face.ligature_texts(gid).is_empty() {
            return Some(Self::Ligature);
        }
        let Some(origin) = face.glyph_origin(gid) else {
            return Some(Self::Choice(face.name_owner(gid).unwrap_or(PLACEHOLDER)));
        };
        if origin.features.is_empty() || origin.position().is_some() {
            return None;
        }
        // `ccmp` can take a character apart into several glyphs, none of which stands for it.
        Some(Self::Choice(if origin.features.contains(b"ccmp") { PLACEHOLDER } else { origin.ch }))
    }

    /// What the tooltip of glyph `gid` of `face` says a double-click inserts.
    pub(super) fn tip(self, face: &FontFace, gid: u32) -> String {
        match (self, face.ligature_texts(gid).first()) {
            (Self::Ligature, Some(ligature)) => crate::i18n::fmt(tl!("Double-click to insert {text}"), &[("text", &ligature.text)]),
            (Self::Choice(PLACEHOLDER), _) => {
                format!("{}\n{}", tl!("Double-click to insert"), tl!("No character stands for this glyph: copied text has U+FFFD in its place."))
            }
            _ => tl!("Double-click to insert").to_string(),
        }
    }

    /// The runs to try for glyph `gid` of `face` in text of style `style`, the ones that change the
    /// style least first.
    fn runs(self, face: &FontFace, gid: u32, style: &CharStyle) -> Vec<(String, CharStyle)> {
        // Capitals and another numeral system draw other characters than the typed ones.
        let as_typed = |st: &CharStyle| CharStyle { all_caps: false, small_caps: None, digits: Default::default(), ..st.clone() };
        let mut out: Vec<(String, CharStyle)> = vec![];
        let mut add = |text: &str, st: CharStyle| {
            if !out.iter().any(|(t, s)| t == text && *s == st) {
                out.push((text.to_string(), st));
            }
        };
        match self {
            Self::Choice(c) => {
                let typed = c.to_string();
                for tag in listed_features(face, c, gid) {
                    let mut featured = style.clone();
                    let other = |f: &String| !vectorcraft_text::is_alternate_feature(f) && OtFeatures::tag_name(f) != OtFeatures::tag_name(&tag);
                    featured.features.retain(other);
                    if featured.features.len() >= MAX_STYLE_FEATURES {
                        featured.features = shaped_features(&style.features);
                        featured.features.retain(other);
                    }
                    featured.features.push(tag);
                    add(&typed, featured);
                }
                let chosen = CharStyle { glyph_alternate: Some(face.choice(c, gid)), ..style.clone() };
                let plain = as_typed(&chosen);
                add(&typed, chosen);
                add(&typed, plain);
            }
            Self::Ligature => {
                for ligature in face.ligature_texts(gid).iter().take(MAX_TRIED) {
                    add(&ligature.text, style.clone());
                    add(&ligature.text, CharStyle { features: with_features(&style.features, ligature), ..style.clone() });
                    add(&ligature.text, CharStyle { features: with_features(&[], ligature), ..as_typed(style) });
                }
            }
        }
        out
    }
}

/// `features` with the features of `ligature` on. Standard ligatures are named, so that tracking
/// does not turn them off ([`vectorcraft_text::explicit_ligatures`]).
fn with_features(features: &[String], ligature: &LigatureText) -> Vec<String> {
    // A style's `liga` stands for both features of standard ligatures.
    let name = |tag: &str| if tag == "clig" { "liga" } else { tag }.to_string();
    let on: Vec<String> = ligature.features.iter().map(|tag| name(tag)).filter(|tag| OtFeatures::known_tag(tag)).collect();
    let mut out = if features.len() + on.len() > MAX_STYLE_FEATURES { shaped_features(features) } else { features.to_vec() };
    out.retain(|tag| !on.iter().any(|new| OtFeatures::tag_name(new) == name(OtFeatures::tag_name(tag))));
    out.extend(on);
    out
}

/// Put glyph `gid` of `face` into the text at the Type tool's caret or in place of its selection
/// (with the rest of a threaded story that Select All selected), as `way` says and in the font the
/// panel shows, and leave the caret after it: one undo step. When the glyph is not drawn there, the
/// status says why and nothing changes.
pub(super) fn insert_glyph(app: &mut VectorcraftApp, face: &FontFace, gid: u32, way: Way) {
    // Typing in progress stays a step of its own.
    if crate::panels::character::try_end_typing(app).is_err() {
        return;
    }
    let Some((id, a, b)) = crate::panels::character::text_editing(app) else {
        app.status("Select text or click into text with the Type tool to insert glyphs");
        return;
    };
    let (lo, hi) = (a.min(b), a.max(b));
    let clear: Vec<NodeId> = crate::panels::character::text_story(app).unwrap_or_default().into_iter().filter(|f| *f != id).collect();
    let (family, style) = inserted_font(app);
    let Some(doc) = app.session.active().map(|st| &st.doc) else { return };
    let Some(NodeKind::Text(text)) = doc.node(id).map(|n| &n.kind) else { return };
    let style = edit::with_insert_font(edit::insertion_style(&text.runs, lo, hi), family, style);
    // The first character's place in the story: a full frame of threaded text flows it on.
    let at = story_start(doc, id, &clear) + lo;
    let clear: Vec<u64> = clear.iter().map(|f| f.0).collect();
    for (text, style) in way.runs(face, gid, &style) {
        let edit = json!({"id": id.0, "start": lo, "end": hi, "clear": clear, "runs": [{"text": text, "style": style}]});
        match draws_on_a_copy(app, &edit, (id, at), &text, (face.id(), gid)) {
            Ok(true) => return put_run(app, edit, (id, at), &text),
            Ok(false) => {}
            Err(e) => return app.status(e),
        }
    }
    app.status(crate::i18n::fmt(
        tl!("{glyph} is not drawn here: the characters around it or their style give other glyphs."),
        &[("glyph", &glyph_label(face, gid))],
    ));
}

/// The style feature values that list glyph `gid` for character `c`, with `aalt` last.
fn listed_features(face: &FontFace, c: char, gid: u32) -> Vec<String> {
    let Some(own) = gid_of(face, c) else { return vec![] };
    let mut features = vec![];
    for sub in face.substitutions(own) {
        let Some(value) = sub.value_for(gid) else { continue };
        let Ok(name) = std::str::from_utf8(&sub.feature) else { continue };
        let tag = if value == 1 { name.to_string() } else { format!("{name}={value}") };
        if OtFeatures::known_tag(&tag) && !features.contains(&tag) {
            features.push(tag);
        }
    }
    features.sort_by_key(|tag| OtFeatures::tag_name(tag) == "aalt");
    features
}

/// Run `edit` (`text.editRange`), which puts `text` at byte `at` of the story of text `id`, and put
/// the caret after it, in the frame the text flows to.
fn put_run(app: &mut VectorcraftApp, edit: Value, (id, at): (NodeId, usize), text: &str) {
    if let Err(e) = app.run("text.editRange", edit) {
        app.status(e.to_string());
        return;
    }
    if let Some(last) = text.chars().next_back() {
        let n = last.len_utf8();
        select_in_story(app, (id, at + text.len() - n), last, (n, n));
    }
}

/// Whether `edit` (`text.editRange`), run on a copy of the active document in a session of its own,
/// draws `text`, which it puts at byte `at` of the story of text `id`, as the one glyph `glyph` (its
/// face and id). The error of an edit that fails.
fn draws_on_a_copy(app: &VectorcraftApp, edit: &Value, (id, at): (NodeId, usize), text: &str, glyph: (u32, u32)) -> Result<bool, String> {
    let (Some(st), Some(first)) = (app.session.active(), text.chars().next()) else { return Ok(false) };
    let mut copy = Session::new();
    copy.add_document(Document::clone(&st.doc), None);
    copy.execute("text.editRange", edit).map_err(|e| e.to_string())?;
    let Some(doc) = copy.active().map(|st| &st.doc) else { return Ok(false) };
    let Some((frame, byte)) = story_place(doc, id, at, first) else { return Ok(false) };
    let Some(NodeKind::Text(t)) = doc.node(frame).map(|n| &n.kind) else { return Ok(false) };
    let drawn = glyph_drawn_at(FontDb::global(), t, byte);
    Ok(drawn.is_some_and(|(font, gid, bytes)| (font, gid) == glyph && bytes == (byte..byte + text.len())))
}
