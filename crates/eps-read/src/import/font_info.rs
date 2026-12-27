//! `FontInfo` for the fonts a file only names: programs read the underline's place from it
//! (PLRM 3rd ed., §5.2 "Font Dictionaries").

use skrifa::instance::{LocationRef, Size};
use skrifa::{FontRef, MetadataProvider};
use vectorcraft_text::{FontDb, FontFace};

use super::obj::{Dict, Key, Obj};
use super::text::document_font_kept;

/// The underline of the standard fonts, for a face that has none: its middle and its thickness in
/// thousandths of an em.
const UNDERLINE: (f64, f64) = (-100.0, 50.0);

/// The `FontInfo` entries of the font of PostScript name `font`: its names, and the underline,
/// slant and pitch of the face its type is set in, which stands in for it when it isn't installed.
pub(super) fn entries(font: &str) -> Dict {
    let (family, style, version, _) = document_font_kept(font, None, None);
    let face = FontDb::global().face_version(&family, &style, version.as_deref());
    let metrics = face.as_deref().and_then(metrics);
    let em = metrics.map_or(1000.0, |m| f64::from(m.units_per_em)).max(1.0);
    // A font's own tables give the top of the underline, a Type 1 font its middle.
    let (middle, thickness) = metrics.and_then(|m| m.underline).filter(|u| u.thickness > 0.0).map_or(UNDERLINE, |u| {
        let (top, thickness) = (f64::from(u.offset) * 1000.0 / em, f64::from(u.thickness) * 1000.0 / em);
        (top - thickness / 2.0, thickness)
    });
    let text = |s: &str| Obj::string(s.as_bytes().to_vec());
    let weight: Vec<&str> = style.split(' ').filter(|w| !matches!(*w, "Italic" | "Oblique")).collect();
    let weight = if weight.is_empty() { "Regular".to_string() } else { weight.join(" ") };
    let full = if style == "Regular" { family.clone() } else { format!("{family} {style}") };
    Dict::from([
        (Key::name("FamilyName"), text(&family)),
        (Key::name("FullName"), text(&full)),
        (Key::name("Weight"), text(&weight)),
        (Key::name("ItalicAngle"), Obj::Real(metrics.map_or(0.0, |m| f64::from(m.italic_angle)))),
        (Key::name("isFixedPitch"), Obj::Bool(metrics.is_some_and(|m| m.is_monospace))),
        (Key::name("UnderlinePosition"), Obj::Real(middle)),
        (Key::name("UnderlineThickness"), Obj::Real(thickness)),
    ])
}

/// The metrics of `face`'s font, in its units (a variable font's at its default settings).
fn metrics(face: &FontFace) -> Option<skrifa::metrics::Metrics> {
    let font = FontRef::from_index(face.metadata_data(), face.face_index()).ok()?;
    Some(font.metrics(Size::unscaled(), LocationRef::default()))
}
