//! What an import warning says about the file: that it holds something the document doesn't, or
//! only how the document holds it.

use super::{colors, convert, files, prepass, variables};

/// The ending of the warning when the nearest live fallback changes how the document draws a filter,
/// including when the fallback leaves no effect.
pub(super) const APPROXIMATED_FILTER: &str = "approximated: the document draws it differently";

/// A part of the text of each warning that says the file has something the document left out or
/// changed. Writing the document over the file loses that.
const LOSSES: &[&str] = &[
    "left out",
    crate::read::REPLACED_BYTES,
    "a placeholder keeps its place until it is relinked",
    "images can't be shown: ",
    files::EXTRA_CHANNELS,
    "text inside an SVG image isn't imported",
    "JavaScript files are linked: only the first",
    " in a clip path ignored",
    "nested mask on ",
    "clip paths nested more than ",
    convert::CLIP_NOT_CUT,
    "isn't supported; drawn without it",
    APPROXIMATED_FILTER,
    " counts by its luminance",
    ": focal radius ignored",
    "non-scaling stroke on ",
    "paint-order on ",
    "on vertical text spaces the characters out instead",
    ": textPath has no usable path",
    ": rotated text on this textPath may shift from its original positions",
    "unicode-bidi",
    "the rest show their text without the properties the <use> passes on",
    "doesn't take the properties the <use> passes on",
    "scaled more in one direction than in the other came in with one width",
    "the style sheet is too large to match against every element",
    "CSS rules that select by an attribute with a variable may not apply",
    "CSS variables set on or around a <use> don't change what it shows",
    "an SVG of zero size is shown: ",
    "an SVG of zero size may be shown: ",
    "style rules may not apply beside art of zero size",
    "deep were merged into the group around them",
    variables::UNRESOLVED,
    prepass::ONE_LOOK,
    colors::UNCHANGED,
];

/// The fixed ending of the warning for text kept as separate objects with the same appearance.
const SPLIT_TEXT_END: &str = " point type objects in a group, since one object cannot put every character on its own x";

/// Does the import warning `note` say that the file has something the document doesn't? `None` for
/// text that is no warning of this crate's import. Check the split-text warning before looking for
/// loss wording that its quoted ID might contain. Its ending is longer than a single color or CSS
/// variable name can be in a warning. Its opening also distinguishes it from loss warnings ending
/// in lists of quoted values or other file text. The files embedded in filters are in the document,
/// whatever their names contain.
pub(super) fn loses(note: &str) -> Option<bool> {
    if note.starts_with(files::EMBEDDED_IN_FILTERS) {
        return Some(false);
    }
    if note.ends_with(SPLIT_TEXT_END) && (note.starts_with("a text: imported as ") || note.starts_with("text '")) {
        return Some(false);
    }
    (vectorcraft_doc::BeyondCanvas::is_removal(note) || LOSSES.iter().any(|part| note.contains(part))).then_some(true)
}

/// Does the import warning `note` say that the SVG has something the document doesn't, so that
/// writing the document over the SVG loses it?
pub fn is_loss(note: &str) -> bool {
    loses(note) == Some(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The warnings of importing `body` in a 200 × 120 SVG.
    fn warnings(body: &str) -> Vec<String> {
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="120">{body}</svg>"#);
        crate::import_with_report(&svg).unwrap().1
    }

    #[test]
    fn art_read_with_a_change_is_a_loss() {
        for (body, says) in [
            (r#"<rect width="9" height="9" fill="lab(1 2 3)"/>"#, "lab(1 2 3)"),
            (r#"<image href="/abs/photo.png" width="10" height="10"/>"#, "photo.png"),
            (r#"<symbol id="s"><rect width="9" height="9"/></symbol><rect width="9" height="9"/>"#, "unused symbol"),
            (r##"<clipPath id="c"><rect width="9" height="9"/><g><text y="9">a</text></g></clipPath>"##, "in a clip path ignored"),
        ] {
            let notes = warnings(body);
            let note = notes.iter().find(|n| n.contains(says)).unwrap_or_else(|| panic!("{body}: {notes:?}"));
            assert!(is_loss(note), "{note}");
        }
        assert!(is_loss(&vectorcraft_doc::depth::merged_note()));
        assert!(is_loss(&vectorcraft_doc::depth::symbols_note()));
    }

    #[test]
    fn a_page_or_guide_removed_beyond_the_canvas_is_a_loss() {
        let page = r#"<i:page xmlns:i="http://www.inkscape.org/namespaces/inkscape" x="3000000000" width="100" height="100"/>"#;
        let guide = concat!(
            r#"<metadata><vc:settings xmlns:vc="urn:vectorcraft:editing">"#,
            r#"<vc:guide orientation="vertical" position="3000000000"/>"#,
            "</vc:settings></metadata>",
        );
        for (body, kind) in [(page, "artboard"), (guide, "guide")] {
            let notes = warnings(body);
            let note = notes.iter().find(|n| n.contains(kind) && vectorcraft_doc::BeyondCanvas::is_removal(n));
            assert!(note.is_some_and(|n| is_loss(n)), "{kind}: {notes:?}");
        }
    }

    #[test]
    fn a_color_quoting_the_split_text_ending_is_a_loss() {
        let notes = warnings(&format!(r#"<rect width="9" height="9" fill="unknown{SPLIT_TEXT_END}"/>"#));
        let note = notes.iter().find(|n| n.contains("unknown point type objects")).unwrap_or_else(|| panic!("{notes:?}"));
        assert!(!note.ends_with(SPLIT_TEXT_END), "{note}");
        assert!(is_loss(note), "{note}");
        assert!(is_loss(&format!("colors that can't be read were left out: unknown{SPLIT_TEXT_END}")));
    }

    #[test]
    fn text_kept_as_several_objects_is_no_loss() {
        let notes = warnings(r#"<text id="unicode-bidi" x="100 160 220" y="80" direction="rtl" font-size="20">אbג</text>"#);
        let note = notes.iter().find(|n| n.ends_with(SPLIT_TEXT_END)).unwrap_or_else(|| panic!("{notes:?}"));
        assert!(note.contains("unicode-bidi"), "{note}");
        assert_eq!(loses(note), Some(false));
    }

    #[test]
    fn other_notes_have_no_kind() {
        assert_eq!(loses("the image is shown at reduced size"), None);
        assert!(!is_loss("the image is shown at reduced size"));
    }
}
