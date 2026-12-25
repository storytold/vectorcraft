//! Lab alternate spaces for spot colours defined in Lab.
//!
//! The PDF writer gives Separation and DeviceN colour spaces no Lab alternate, so the export writes
//! Lab spot colours with their CMYK equivalent and [`lab_alternates`] then rewrites those spaces
//! to `[/Separation /Name [/Lab …] <tint function>]`, the tint function running from paper white
//! (L 100, a = b = 0) to the colour's Lab values, and moves the cross-reference offsets after the
//! rewritten bytes. A DeviceN space has one alternate for all of its inks: it is Lab when every ink
//! of the space is a Lab spot colour, and stays CMYK with a process ink or another spot ink in it.

use vectorcraft_color::cms::Lab;
use vectorcraft_color::cms::lab::{D50, lab_to_roots};

use crate::PdfError;
use crate::device_n::{DeviceN, mix_function, starts_with_any};
use crate::patch::{Patch, Xref, number};
use crate::syntax::indirect;

/// A spot ink with a Lab alternate: its colorant name and its Lab values at 100%.
pub(crate) type LabSpot = (String, Lab);

/// The intervals of L, a and b.
const RANGE: &str = "0 100 -128 127 -128 127";

/// `name` as the PDF writer writes a name object (`/` then the bytes, irregular ones as `#XX`).
pub(crate) fn pdf_name(name: &str) -> Vec<u8> {
    let mut out = vec![b'/'];
    for &b in name.as_bytes() {
        let regular = !b"\0\t\n\x0C\r ()<>[]{}/%".contains(&b);
        if b != b'#' && (b'!'..=b'~').contains(&b) && regular {
            out.push(b);
        } else {
            out.extend(format!("#{b:02X}").bytes());
        }
    }
    out
}

/// A number for PDF syntax: at most 4 decimals, no trailing zeros.
fn num(v: f32) -> String {
    let s = format!("{:.4}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

/// The Lab colour space, for PDF syntax.
fn lab_space() -> String {
    let [x, y, z] = D50.map(num);
    format!("[/Lab<</WhitePoint[{x} {y} {z}]/Range[-128 127 -128 127]>>]")
}

/// `lab` as a tint function takes it. A color past [`RANGE`] stays as it is, since the function's
/// result is clipped to the range and a tint can be within it. A file can hold a component of any
/// size, an infinite one included, so it stops at one that PDF can hold.
fn written(lab: Lab) -> Lab {
    let [l, a, b] = [lab.l, lab.a, lab.b].map(|v| v.clamp(-1000.0, 1000.0));
    Lab::new(l, a, b)
}

/// The function from the tint of one ink to Lab: from paper white at 0 to `lab` at 1.
fn tint_function(lab: Lab) -> String {
    let Lab { l, a, b } = written(lab);
    let [l, a, b] = [l, a, b].map(num);
    format!("<</FunctionType 2/Domain[0 1]/Range[{RANGE}]/C0[100 0 0]/C1[{l} {a} {b}]/N 1>>")
}

/// The Separation array of spot colour `name` with a Lab alternate.
fn lab_separation(name: &str, lab: Lab) -> Vec<u8> {
    let mut out = b"[/Separation".to_vec();
    out.extend(pdf_name(name));
    out.extend(format!("{}{}]", lab_space(), tint_function(lab)).bytes());
    out
}

/// Turns the cube roots x, y, z of the light relative to paper white, on top of the stack, into
/// L = 116y - 16, a = 500(x - y) and b = 200(y - z), as
/// [`vectorcraft_color::cms::lab::roots_to_lab`] does.
const FROM_ROOTS: &str = " 1 index exch sub 200 mul 3 1 roll dup 116 mul 16 sub 3 1 roll sub 500 mul 3 -1 roll";

/// The tint function of a DeviceN space of `inks`: each ink filters the light (X, Y and Z relative
/// to paper white) that the others leave. Lab is linear in the cube roots of that light
/// ([`lab_to_roots`]), so the roots multiply too, and one ink printed alone runs from paper white
/// to its colour as in its Separation space. The canvas mixes two Lab inks of a gradient the same
/// way ([`vectorcraft_color::Gradient::with_spot_mixes`]).
fn device_n_function(inks: &[LabSpot]) -> String {
    match inks {
        [(_, lab)] => tint_function(*lab),
        _ => {
            let taken: Vec<[f32; 3]> = inks.iter().map(|(_, lab)| lab_to_roots(written(*lab)).map(|root| 1.0 - root)).collect();
            mix_function(&taken, FROM_ROOTS, RANGE)
        }
    }
}

pub(crate) fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    hay.get(from..)?.windows(needle.len()).position(|w| w == needle).map(|i| i + from)
}

/// Whether `rest`, the bytes of a Separation space after its colorant name, has a CMYK alternate:
/// DeviceCMYK, or a reference to an ICC-based space (tagged colors) with a tint function of four
/// components.
fn cmyk_alternate(rest: &[u8]) -> bool {
    if rest.starts_with(b"/DeviceCMYK<<") {
        return true;
    }
    let function = number(rest, 0).and_then(|(_, at)| number(rest, at)).and_then(|(_, at)| rest.get(at..)?.strip_prefix(b" R<<"));
    function.is_some_and(|f| find(f, b"/Range[0 1 0 1 0 1 0 1]", 0).is_some())
}

/// `pdf` (as the export writes it: uncompressed objects, a cross-reference table) with a Lab
/// alternate in the CMYK Separation spaces of `spots` and in the DeviceN spaces of those inks
/// alone. Separation spaces written another way are left as they are.
pub(crate) fn lab_alternates(pdf: Vec<u8>, spots: &[LabSpot]) -> Result<Vec<u8>, PdfError> {
    let failed = |why: &str| PdfError::Write(format!("can't write a spot color's Lab alternate: {why}"));
    let xref = Xref::read(&pdf).ok_or_else(|| failed("no cross-reference table"))?;
    let mut patch = Patch::new(&xref);
    let mut any = false;
    for (name, lab) in spots {
        let mut head = b"[/Separation".to_vec();
        head.extend(pdf_name(name));
        let mut from = 0;
        while let Some(start) = find(&pdf, &head, from) {
            let Some(end) = find(&pdf, b">>]", start).map(|e| e + 3) else { break };
            from = start + head.len();
            if pdf.get(from..end).is_some_and(cmyk_alternate) {
                patch.replace(start, end, lab_separation(name, *lab));
                any = true;
                from = end;
            }
        }
    }
    let spot = |name: &[u8]| spots.iter().find(|(s, _)| pdf_name(s).get(1..) == Some(name)).cloned();
    for (_, at) in xref.objects(&pdf) {
        if !starts_with_any(&pdf, at, &[b"[/DeviceN"]) {
            continue;
        }
        let o = indirect(&pdf, at).ok_or_else(|| failed("a color space can't be read"))?;
        let Some(space) = DeviceN::read(&o, spot) else { continue };
        let function = device_n_function(&space.inks);
        space.replace_alternate(&mut patch, (&pdf, &xref), &lab_space(), |(name, _)| name, function).ok_or_else(|| failed("no tint function"))?;
        any = true;
    }
    if !any {
        return Ok(pdf);
    }
    patch.apply(&pdf, &xref)
}

pub(crate) fn rfind(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).rposition(|w| w == needle)
}

/// The offset `startxref` gives, when it points at a cross-reference table.
pub(crate) fn xref_offset(pdf: &[u8]) -> Option<usize> {
    let sx = rfind(pdf, b"startxref")?;
    let off: usize = std::str::from_utf8(&pdf[sx + 9..]).ok()?.split_whitespace().next()?.parse().ok()?;
    pdf.get(off..)?.starts_with(b"xref").then_some(off)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A component too large to store is read as an infinity, which PDF has no number for.
    #[test]
    fn an_infinite_component_is_written_as_a_number() {
        let endless = Lab::new(55.0, f32::INFINITY, f32::NEG_INFINITY);
        assert!(tint_function(endless).contains("/C1[55 1000 -1000]"), "{}", tint_function(endless));
        let mix = device_n_function(&[("Endless".into(), endless), ("Sage".into(), Lab::new(70.0, -30.0, 25.0))]);
        assert!(!mix.contains("inf") && !mix.contains("NaN"), "{mix}");
    }

    #[test]
    fn only_cmyk_alternates_are_rewritten() {
        let cmyk = "/FunctionType 2/Domain[0 1]/Range[0 1 0 1 0 1 0 1]/C0[0 0 0 0]/C1[0 1 1 0]/N 1>>]";
        let rgb = "/FunctionType 2/Domain[0 1]/Range[0 1 0 1 0 1]/C0[1 1 1]/C1[1 0 0]/N 1>>]";
        for (rest, rewritten) in [
            (format!("/DeviceCMYK<<{cmyk}"), true),
            (format!(" 12 0 R<<{cmyk}"), true),
            (format!(" 12 0 R<<{rgb}"), false),
            (format!("/DeviceRGB<<{rgb}"), false),
            (format!("[/Lab<<>>]<<{cmyk}"), false),
            (" 12 0".to_string(), false),
            (String::new(), false),
        ] {
            assert_eq!(cmyk_alternate(rest.as_bytes()), rewritten, "{rest}");
        }
    }

    /// A file whose spaces can't be rewritten is an error, not a file with the CMYK alternates.
    #[test]
    fn a_file_without_a_cross_reference_table_is_an_error() {
        let spots = [("Ink".to_string(), Lab::new(55.0, 60.0, 40.0))];
        assert!(matches!(lab_alternates(b"%PDF-1.7\n%%EOF".to_vec(), &spots), Err(PdfError::Write(_))));
    }

    #[test]
    fn names_are_written_like_the_pdf_writer_writes_them() {
        assert_eq!(pdf_name("Ink"), b"/Ink");
        assert_eq!(pdf_name("PMSish 123"), b"/PMSish#20123");
        assert_eq!(pdf_name("A#(b)"), b"/A#23#28b#29");
        assert_eq!((num(0.5), num(-0.0), num(100.0), num(-12.34567)), ("0.5".into(), "0".into(), "100".into(), "-12.3457".into()));
    }
}
