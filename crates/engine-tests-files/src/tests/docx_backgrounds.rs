//! The page background of a placed Word document, which is left out with a warning when the pages show
//! one.

use super::docx_notes::notes_part;
use super::docx_pictures::{RED, main_part, package, paragraph, place, session, words};
use super::links::png;

const LEFT_OUT: &str = "the Word document's page background was left out: placed type has no pages";
const SHOWN: &str = "<w:displayBackgroundShape/>";

/// The warnings of a placed document with the `w:background` element `background` and the settings
/// `settings`. Its text is placed whatever they are.
fn warnings(background: &str, settings: &str) -> Vec<String> {
    let main = main_part(&paragraph(&words("Text"))).replacen("<w:body>", &format!("{background}<w:body>"), 1);
    let settings = notes_part("settings", settings);
    let parts: [(&str, &[u8]); 2] = [("word/settings.xml", settings.as_bytes()), ("word/media/image1.png", &png(20, 10, RED))];
    let mut s = session();
    let (t, warnings) = place(&mut s, &package(&main, &[("rId1", "media/image1.png")], &parts));
    assert_eq!(t.plain_text(), "Text");
    let pictures = s.doc().unwrap().doc.symbols.iter().filter(|s| s.name.starts_with("Picture")).count();
    assert_eq!(pictures, 0, "the background isn't placed");
    warnings
}

/// The settings say whether the pages show the background; they don't when the element is left out or
/// off.
#[test]
fn a_page_background_has_a_warning_when_the_pages_show_it() {
    let background = r#"<w:background w:color="C0504D"/>"#;
    assert_eq!(warnings(background, SHOWN), [LEFT_OUT]);
    for off in ["", r#"<w:displayBackgroundShape w:val="0"/>"#, r#"<w:displayBackgroundShape w:val="false"/>"#] {
        assert_eq!(warnings(background, off), Vec::<String>::new(), "{off}");
    }
    assert_eq!(warnings("", SHOWN), Vec::<String>::new(), "no background");
}

/// A color, a theme color, a picture, a gradient and a drawing are backgrounds. Plain white, no color
/// and a fill that is off look like pages without one.
#[test]
fn a_plain_white_page_background_has_no_warning() {
    let vml = |attrs: &str, fill: &str| {
        format!(r#"<w:background w:color="FFFFFF"><v:background id="_x0000_s1025" {attrs}>{fill}</v:background></w:background>"#)
    };
    let picture = r#"<v:fill r:id="rId1" type="frame"/>"#;
    let cases = [
        (r#"<w:background w:color="DAEEF3" w:themeColor="accent5"/>"#.to_string(), true),
        (r#"<w:background w:themeColor="accent5"/>"#.to_string(), true),
        (r#"<w:background w:color="auto" w:themeColor="accent5"/>"#.to_string(), true),
        ("<w:background><w:drawing/></w:background>".to_string(), true),
        (vml("", picture), true),
        (vml("", r##"<v:fill type="gradient" color2="#fff"/>"##), true),
        (vml(r##"fillcolor="#c0504d [3205]""##, ""), true),
        (vml(r#"fillcolor="white""#, r#"<v:fill color="red"/>"#), true),
        ("<w:background/>".to_string(), false),
        (r#"<w:background w:color="auto"/>"#.to_string(), false),
        // The theme's color goes before the one written beside it.
        (r#"<w:background w:color="ffffff" w:themeColor="accent5"/>"#.to_string(), true),
        (r#"<w:background w:color="ffffff" w:themeColor="light1"/>"#.to_string(), false),
        (r#"<w:background w:color="ffffff" w:themeColor="none"/>"#.to_string(), false),
        // This theme's light color wasn't white when the document was saved.
        (r#"<w:background w:color="FFF2CC" w:themeColor="light1"/>"#.to_string(), true),
        (r#"<w:background w:themeColor="background1"/>"#.to_string(), false),
        // The theme's white is grey when it is shaded.
        (r#"<w:background w:themeColor="light1" w:themeShade="80"/>"#.to_string(), true),
        (r#"<w:background w:themeColor="background1" w:themeShade="F2"/>"#.to_string(), true),
        (r#"<w:background w:themeColor="light1" w:themeShade="FF"/>"#.to_string(), false),
        (r#"<w:background w:color="FFFFFF" w:themeColor="light1" w:themeShade="80"/>"#.to_string(), true),
        (vml(r#"fillcolor="white [3212]""#, "<v:fill/>"), false),
        (vml(r##"fillcolor="#FFF""##, r#"<v:fill type="solid"/>"#), false),
        (vml(r#"fill="f""#, picture), false),
        (vml("", r#"<v:fill r:id="rId1" type="frame" on="f"/>"#), false),
        // The fill's own `on` goes before that of the element.
        (vml(r#"fill="f""#, r#"<v:fill r:id="rId1" type="frame" on="t"/>"#), true),
        (vml(r#"filled="f""#, r#"<v:fill color="red" on="t"/>"#), true),
        (vml(r#"fill="t""#, r#"<v:fill r:id="rId1" type="frame" on="f"/>"#), false),
        (vml(r#"fill="f""#, r#"<v:fill color="white" on="t"/>"#), false),
    ];
    for (background, shows) in cases {
        let expected = if shows { vec![LEFT_OUT.to_string()] } else { vec![] };
        assert_eq!(warnings(&background, SHOWN), expected, "{background}");
    }
}

/// When the settings can't be read, the warning says why it isn't known whether the pages show the
/// background.
#[test]
fn a_page_background_with_unreadable_settings_has_a_warning() {
    let warned = warnings(r#"<w:background w:color="C0504D"/>"#, "<w:displayBackgroundShape>");
    let [warning] = &warned[..] else { panic!("not one warning: {warned:?}") };
    let start =
        "the Word document's page background was left out, and whether its pages show one isn't known: `word/settings.xml` in the Word document";
    assert!(warning.starts_with(start), "{warning}");
    assert_eq!(warnings(r#"<w:background w:color="FFFFFF"/>"#, "<w:displayBackgroundShape>"), Vec::<String>::new(), "the settings aren't read");
}
