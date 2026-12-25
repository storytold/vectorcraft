//! The page background of a Word document (`w:background`, ECMA-376 Part 1 §17.2.1): a color, or a
//! drawing or the fill of a VML element, behind everything on each page.
//!
//! Placed type has no pages, so the background is left out. A warning names it when the pages show one:
//! the document's settings turn it on (`w:displayBackgroundShape`, §17.15.1.25, off when it is left
//! out) and it isn't plain white, which looks as pages without one do. That white doesn't count is
//! VectorCraft's own rule.
//!
//! - <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.documentbackground>
//! - <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.displaybackgroundshape>

use super::pictures::off;
use super::{Archive, El, Room, attr, child, local};

/// The warning that the background of the main part `main`, parsed as `doc`, is left out, when its pages
/// show one or the settings that say so can't be read. The settings are read, within `room`, only when
/// there is a background to show.
pub(super) fn warning(zip: &Archive, (main, doc): (&str, &El), room: &mut Room, cmd: &str) -> Option<String> {
    child(doc, "background").filter(|n| shows(n))?;
    let what = "the Word document's page background was left out";
    match room.settings(zip, main, cmd) {
        Ok(settings) => settings.background.then(|| format!("{what}: placed type has no pages")),
        Err(why) => Some(format!("{what}, and whether its pages show one isn't known: {why}")),
    }
}

/// Is the background `n` something other than plain white?
fn shows(n: &El) -> bool {
    // A theme color goes before `w:color`. A shade below FF makes the theme's white darker.
    let theme = attr(n, "themeColor").filter(|color| *color != "none");
    let themed = theme.is_some_and(|color| !matches!(color, "background1" | "light1") || shaded(n));
    // Beside a theme color it is what that color was when the document was saved: the one that is
    // usually white isn't in every theme.
    let colored = attr(n, "color").is_some_and(|v| !v.trim().eq_ignore_ascii_case("auto") && !white(v));
    // A drawing, and the VML element, can be in alternate content.
    themed || colored || n.descendants().any(|c| local(c) == Some("drawing") || (c.name == "v:background" && filled(c)))
}

/// Is the theme color of the background `n` darker than the theme's own (`w:themeShade`, a byte in
/// hexadecimal that is FF for the color itself)?
///
/// <https://learn.microsoft.com/en-us/dotnet/api/documentformat.openxml.wordprocessing.documentbackground.themeshade>
fn shaded(n: &El) -> bool {
    attr(n, "themeShade").and_then(|v| u8::from_str_radix(v.trim(), 16).ok()).is_some_and(|shade| shade < u8::MAX)
}

/// Is the VML background `n` filled with something other than plain white?
///
/// It says whether it is filled as `fill` instead of `filled`:
/// <https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/96eb7103-c671-4831-9281-22e64798c2e5>.
/// The `on` of its `v:fill` goes before that: <https://www.w3.org/TR/NOTE-VML>.
fn filled(n: &El) -> bool {
    let fill = n.elements().find(|c| c.name == "v:fill");
    let unfilled = match fill.and_then(|fill| fill.attr("on")) {
        Some(on) => off(Some(on)),
        None => ["fill", "filled"].into_iter().any(|name| off(n.attr(name))),
    };
    if unfilled {
        return false;
    }
    // A fill without a type is a solid color.
    let solid = |kind: &str| kind.trim().eq_ignore_ascii_case("solid");
    if fill.and_then(|fill| fill.attr("type")).is_some_and(|kind| !solid(kind)) {
        return true;
    }
    // The fill's own color goes before that of the element.
    [fill.and_then(|fill| fill.attr("color")), n.attr("fillcolor")].into_iter().flatten().next().is_some_and(|color| !white(color))
}

/// Is `color`, a color of WordprocessingML or VML, white? VML can write the number of a color of the
/// palette after it, as in `white [3212]`.
fn white(color: &str) -> bool {
    let color = color.split_whitespace().next().unwrap_or_default().trim_start_matches('#');
    ["ffffff", "fff", "white", "window"].iter().any(|white| color.eq_ignore_ascii_case(white))
}

#[cfg(test)]
mod tests {
    use super::super::{MAX_FILES, W, parse};
    use super::*;
    use crate::cmd::fileio::zip;

    /// The settings take their bytes of the room for the document's parts once, however often they are
    /// asked for, and none when the background would show nothing.
    #[test]
    fn the_settings_are_read_once_and_only_for_a_background() {
        let part = |root: &str, inside: &str| format!(r#"<w:{root} xmlns:w="{}">{inside}</w:{root}>"#, W[0]);
        let settings = part("settings", "<w:displayBackgroundShape/><w:evenAndOddHeaders/>");
        let main = "word/document.xml";
        // The warnings of two reads, and the bytes the settings took of `most` left by the main part.
        let read = |color: &str, most: usize| {
            let xml = part("document", &format!(r#"<w:background w:color="{color}"/><w:body/>"#));
            let zip = zip::store(&[(main, &xml), ("word/settings.xml", &settings)]).unwrap();
            let zip = Archive::open(&zip, MAX_FILES).unwrap();
            let doc = parse(&xml, main, "test").unwrap();
            let mut room = Room::after(&zip, main, xml.len() + most);
            let warnings = [(); 2].map(|()| warning(&zip, (main, &doc), &mut room, "test"));
            if color != "FFFFFF" {
                assert_eq!(room.settings(&zip, main, "test").map(|s| s.even_and_odd).ok(), (most >= settings.len()).then_some(true));
            }
            (warnings, most - room.left)
        };
        let left_out = "the Word document's page background was left out";
        let ([first, second], taken) = read("C0504D", settings.len());
        assert_eq!((first, taken), (Some(format!("{left_out}: placed type has no pages")), settings.len()));
        assert!(second.is_some_and(|w| w.ends_with("has no pages")));
        assert_eq!(read("FFFFFF", settings.len()), ([None, None], 0));
        let ([first, second], taken) = read("C0504D", settings.len() - 1);
        assert_eq!((&first, taken), (&second, 0));
        assert!(first.as_ref().is_some_and(|w| w.contains("isn't known: with the parts before it, `word/settings.xml` unpacks")), "{first:?}");
    }
}
