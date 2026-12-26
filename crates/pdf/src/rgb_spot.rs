//! RGB alternate colors for spot inks defined in RGB, where RGB fills stay RGB.
//!
//! The PDF writer gives a spot ink's own Separation space an RGB alternate, but a DeviceN space
//! only a CMYK one, with CMYK Separation spaces under its `/Colorants`. [`rgb_alternates`]
//! rewrites those spaces, so a gradient or image in the ink shows the color its flat fills show.
//! A DeviceN space has one alternate for all of its inks: it is RGB when every ink of the space is
//! a spot ink defined in RGB, and stays CMYK with a process ink or another spot ink in it.

use craft::pdf::write::{self, backend as krilla};
use krilla::configure::PdfVersion;

use crate::PdfError;
use crate::encrypt::Obj;
use crate::lab_spot::{find, pdf_name};
use crate::patch::{Patch, Xref};
use crate::syntax::{Indirect, indirect};

/// A spot ink with an RGB alternate: its colorant name and its color at 100%, as a plain RGB fill
/// of that color is written.
pub(crate) type RgbSpot = (String, [u8; 3]);

/// How far into an object the start of its array is looked for: past `4294967295 65535 obj`.
const HEAD: usize = 48;

/// A color component from 0 to 1, for PDF syntax.
fn unit(v: u8) -> f32 {
    f32::from(v) / 255.0
}

/// The function from the tint of one ink to RGB: from white at 0 to `rgb` at 1.
fn tint_function([r, g, b]: [u8; 3]) -> String {
    format!("<</FunctionType 2/Domain[0 1]/Range[0 1 0 1 0 1]/C0[1 1 1]/C1[{} {} {}]/N 1>>", unit(r), unit(g), unit(b))
}

/// The function (a stream) from the tints of `inks` to RGB: each ink filters the light that the
/// others leave, so a component is the product of what each tint lets through.
fn mix_function(inks: &[[u8; 3]]) -> String {
    let n = inks.len();
    let mut code = String::from("{");
    // The stack holds the tints; each pass leaves one component above them.
    for component in 0..3 {
        code.push_str("1 ");
        for (i, ink) in inks.iter().enumerate() {
            let taken = 1.0 - ink.get(component).copied().map_or(1.0, unit);
            if taken > 0.0 {
                code.push_str(&format!("{} index {taken} mul 1 exch sub mul ", n - i + component));
            }
        }
    }
    code.push_str(&format!("{} 3 roll", n + 3));
    code.push_str(&" pop".repeat(n));
    code.push('}');
    let domain = vec!["0 1"; n].join(" ");
    format!("<</FunctionType 4/Domain[{domain}]/Range[0 1 0 1 0 1]/Length {}>>stream\n{code}\nendstream", code.len())
}

/// The objects of `pdf` that are Separation or DeviceN spaces; `None` for one that can't be read.
pub(crate) fn ink_spaces<'a>(pdf: &'a [u8], xref: &Xref) -> impl Iterator<Item = Option<Indirect<'a>>> + use<'a> {
    let is_space = move |at: usize| {
        let head = pdf.get(at..pdf.len().min(at + HEAD)).unwrap_or_default();
        find(head, b"[/Separation", 0).is_some() || find(head, b"[/DeviceN", 0).is_some()
    };
    xref.objects(pdf).into_iter().filter(move |&(_, at)| is_space(at)).map(move |(_, at)| indirect(pdf, at))
}

/// A Separation or DeviceN space of spot inks with RGB alternates.
enum Space {
    /// A Separation space whose alternate is RGB already: that alternate's reference, or `None`
    /// for DeviceRGB.
    Rgb(Option<(u32, u16)>),
    /// A Separation space of the ink with a CMYK alternate.
    Separation(RgbSpot),
    /// A DeviceN space of the inks: the object of its tint function, and the span of its
    /// attributes dictionary.
    DeviceN(Vec<RgbSpot>, u32, Option<(usize, usize)>),
}

/// What the array of object `o` is to `spots`; `None` when it is another object.
fn space(o: &Indirect, spots: &[RgbSpot]) -> Option<Space> {
    let Obj::Array(items) = &o.value else { return None };
    let spot = |name: &[u8]| spots.iter().find(|(s, _)| pdf_name(s).get(1..) == Some(name)).cloned();
    match items.as_slice() {
        [Obj::Name(b"Separation"), Obj::Name(name), alternate, function] => {
            let spot = spot(name)?;
            // Two numbers a component.
            match function.get(b"Range") {
                Some(Obj::Array(range)) if range.len() == 6 => Some(Space::Rgb(match alternate {
                    Obj::Ref(n, generation) => Some((*n, *generation)),
                    _ => None,
                })),
                _ => Some(Space::Separation(spot)),
            }
        }
        [Obj::Name(b"DeviceN"), Obj::Array(names), _, Obj::Ref(function, _), rest @ ..] => {
            let inks = names
                .iter()
                .map(|n| match n {
                    Obj::Name(n) => spot(n),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()?;
            let attributes = match rest.first() {
                Some(Obj::Dict { start, end, .. }) => Some((*start, *end)),
                _ => None,
            };
            Some(Space::DeviceN(inks, *function, attributes))
        }
        _ => None,
    }
}

/// The stream of the sRGB profile that tags RGB colors in a PDF of `version`, as the PDF writer
/// writes it: read from a page with one tagged RGB fill, since the writer has the profile each
/// version can hold and doesn't give it out. `None` when that page has no such stream.
fn srgb_profile(version: PdfVersion) -> Result<Option<Vec<u8>>, PdfError> {
    let settings = krilla::SerializeSettings { no_device_cs: true, configuration: write::configuration(version, None)?, ..Default::default() };
    let mut writer = write::Writer::new(settings, write::Metadata::default());
    let sheet = krilla::geom::Rect::from_xywh(0.0, 0.0, 1.0, 1.0).zip(krilla::geom::Size::from_wh(1.0, 1.0));
    let Some((square, size)) = sheet else { return Ok(None) };
    let mut path = krilla::geom::PathBuilder::new();
    path.push_rect(square);
    let Some(path) = path.finish() else { return Ok(None) };
    let mut page = writer.document_mut().start_page_with(krilla::page::PageSettings::new(size));
    let mut surface = page.surface();
    surface.set_fill(Some(krilla::paint::Fill { paint: krilla::color::rgb::Color::black().into(), ..Default::default() }));
    surface.draw_path(&path);
    surface.finish();
    page.finish();
    let pdf = writer.finish()?;
    let Some(xref) = Xref::read(&pdf) else { return Ok(None) };
    let profile = xref.objects(&pdf).into_iter().filter_map(|(_, at)| indirect(&pdf, at)).find_map(|o| match &o.value {
        Obj::Array(items) => match items.as_slice() {
            [Obj::Name(b"ICCBased"), Obj::Ref(n, _)] => indirect(&pdf, xref.offset(&pdf, *n)?),
            _ => None,
        },
        _ => None,
    });
    Ok(profile.and_then(|p| pdf.get(p.value_span.0..p.endobj)).map(|p| p.trim_ascii_end().to_vec()))
}

/// `pdf` (as the export writes it: uncompressed objects, a cross-reference table) with an RGB
/// alternate in the CMYK Separation spaces of `spots` and in the DeviceN spaces of those inks
/// alone. With `tagged` colors the alternate is the sRGB space of the inks' other Separation
/// spaces, or one added to the file, for its PDF `version`, when it has none; otherwise it is
/// DeviceRGB.
pub(crate) fn rgb_alternates(pdf: Vec<u8>, spots: &[RgbSpot], tagged: bool, version: PdfVersion) -> Result<Vec<u8>, PdfError> {
    let failed = |why: &str| PdfError::Write(format!("can't write a spot color's RGB alternate: {why}"));
    let xref = Xref::read(&pdf).ok_or_else(|| failed("no cross-reference table"))?;
    let mut srgb = None;
    let mut found = vec![];
    for o in ink_spaces(&pdf, &xref) {
        let o = o.ok_or_else(|| failed("a color space can't be read"))?;
        match space(&o, spots) {
            Some(Space::Rgb(alternate)) => srgb = srgb.or(alternate),
            Some(other) => found.push((o.value_span, other)),
            None => {}
        }
    }
    if found.is_empty() {
        return Ok(pdf);
    }
    let mut patch = Patch::new(&xref);
    let alternate = match srgb {
        _ if !tagged => "/DeviceRGB".to_string(),
        Some((n, generation)) => format!(" {n} {generation} R"),
        None => {
            let profile = srgb_profile(version)?.ok_or_else(|| failed("no sRGB profile"))?;
            format!("[/ICCBased {} 0 R]", patch.add_object(profile))
        }
    };
    for ((start, end), space) in found {
        match space {
            Space::Rgb(_) => {}
            Space::Separation((name, rgb)) => {
                let mut array = b"[/Separation".to_vec();
                array.extend(pdf_name(&name));
                array.extend(format!("{alternate}{}]", tint_function(rgb)).bytes());
                patch.replace(start, end, array);
            }
            Space::DeviceN(inks, function, attributes) => {
                let mut array = b"[/DeviceN[".to_vec();
                inks.iter().for_each(|(name, _)| array.extend(pdf_name(name)));
                array.extend(format!("]{alternate} {function} 0 R").bytes());
                array.extend(attributes.and_then(|(s, e)| pdf.get(s..e)).unwrap_or_default());
                array.push(b']');
                patch.replace(start, end, array);
                // The PDF writer writes a tint function for each DeviceN space.
                let old = xref.offset(&pdf, function).and_then(|at| indirect(&pdf, at)).ok_or_else(|| failed("no tint function"))?;
                let colors: Vec<[u8; 3]> = inks.into_iter().map(|(_, rgb)| rgb).collect();
                let new = match colors.as_slice() {
                    [rgb] => tint_function(*rgb),
                    _ => mix_function(&colors),
                };
                patch.replace(old.value_span.0, old.endobj, (new + "\n").into_bytes());
            }
        }
    }
    patch.apply(&pdf, &xref)
}
