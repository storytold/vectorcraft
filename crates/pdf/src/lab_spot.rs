//! Lab alternate spaces for spot colours defined in Lab.
//!
//! The PDF writer gives Separation and DeviceN colour spaces no Lab alternate, so the export writes
//! Lab spot colours with their CMYK equivalent and [`lab_alternates`] then rewrites those spaces
//! to `[/Separation /Name [/Lab …] <tint function>]`, the tint function running from paper white
//! (L 100, a = b = 0) to the colour's Lab values, and moves the cross-reference offsets after the
//! rewritten bytes. A DeviceN space has one alternate for all of its inks: it is Lab when every ink
//! of the space is a Lab spot colour, and stays CMYK with a process ink or another spot ink in it.
//! A CMYK document's canvas mixes two spot inks in CMYK, so a space of several Lab inks stays CMYK
//! there too: its tint function is the PDF writer's, which mixes them the same way.

use vectorcraft_color::cms::lab::{D50, lab_to_roots};
use vectorcraft_color::cms::{Lab, PROCESS_PLATES};

use crate::PdfError;
use crate::device_n::{DeviceN, ink_spaces, mix_function};
use crate::patch::{Patch, Xref, number};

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

/// The Lab alternate space of a spot color of `lab`, and the tint function to it.
fn lab_alternate(lab: Lab) -> String {
    lab_space() + &tint_function(lab)
}

/// The Separation array of spot colour `name` with a Lab alternate.
fn lab_separation(name: &str, lab: Lab) -> Vec<u8> {
    let mut out = b"[/Separation".to_vec();
    out.extend(pdf_name(name));
    out.extend(lab_alternate(lab).bytes());
    out.push(b']');
    out
}

/// Turns the cube roots x, y, z of the light relative to paper white, on top of the stack, into
/// L = 116y - 16, a = 500(x - y) and b = 200(y - z), as
/// [`vectorcraft_color::cms::lab::roots_to_lab`] does.
const FROM_ROOTS: &str = " 1 index exch sub 200 mul 3 1 roll dup 116 mul 16 sub 3 1 roll sub 500 mul 3 -1 roll";

/// The tint function of a DeviceN space of several `inks`: each ink filters the light (X, Y and Z
/// relative to paper white) that the others leave. Lab is linear in the cube roots of that light
/// ([`lab_to_roots`]), so the roots multiply too, and one ink printed alone runs from paper white
/// to its colour as in its Separation space. An RGB document's canvas mixes two Lab inks of a
/// gradient the same way ([`vectorcraft_color::Gradient::with_spot_mixes`]).
fn device_n_function(inks: &[LabSpot]) -> String {
    let taken: Vec<[f32; 3]> = inks.iter().map(|(_, lab)| lab_to_roots(written(*lab)).map(|root| 1.0 - root)).collect();
    mix_function(&taken, FROM_ROOTS, RANGE)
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
/// alternate in the CMYK Separation spaces of `spots` and in the CMYK DeviceN spaces of those inks
/// alone. With `mixes_in_cmyk`, for a CMYK document, a DeviceN space of several inks keeps its CMYK
/// alternate. So does a space with a colorant named for a process plate, which is that plate's ink.
/// Spaces written another way are left as they are.
pub(crate) fn lab_alternates(pdf: Vec<u8>, spots: &[LabSpot], mixes_in_cmyk: bool) -> Result<Vec<u8>, PdfError> {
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
    let spot = |name: &[u8]| {
        let process = PROCESS_PLATES.iter().any(|plate| plate.as_bytes() == name);
        spots.iter().filter(|_| !process).find(|(s, _)| pdf_name(s).get(1..) == Some(name)).cloned()
    };
    for o in ink_spaces(&pdf, &xref) {
        let o = o.ok_or_else(|| failed("a color space can't be read"))?;
        let Some(space) = DeviceN::read(&o, spot) else { continue };
        if !space.has_cmyk_alternate(&pdf, &xref).ok_or_else(|| failed("no tint function"))? {
            continue;
        }
        match space.inks[..] {
            [(_, lab)] => space.replace_one_ink(&mut patch, &pdf, &lab_alternate(lab), |(name, _)| name),
            _ if mixes_in_cmyk => continue,
            _ => {
                let function = device_n_function(&space.inks);
                space
                    .replace_alternate(&mut patch, (&pdf, &xref), &lab_space(), |(name, _)| name, function)
                    .ok_or_else(|| failed("no tint function"))?;
            }
        }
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
        assert!(matches!(lab_alternates(b"%PDF-1.7\n%%EOF".to_vec(), &spots, false), Err(PdfError::Write(_))));
    }

    #[test]
    fn names_are_written_like_the_pdf_writer_writes_them() {
        assert_eq!(pdf_name("Ink"), b"/Ink");
        assert_eq!(pdf_name("PMSish 123"), b"/PMSish#20123");
        assert_eq!(pdf_name("A#(b)"), b"/A#23#28b#29");
        assert_eq!((num(0.5), num(-0.0), num(100.0), num(-12.34567)), ("0.5".into(), "0".into(), "100".into(), "-12.3457".into()));
    }

    /// A file of `space` as object 1, a function of four components (CMYK) as object 2 and one of
    /// three (RGB) as object 3, after [`lab_alternates`] for the Lab inks Cyan, Ink and Sage.
    fn rewritten(space: &str, mixes_in_cmyk: bool) -> String {
        let function = |range: &str| format!("<</FunctionType 4/Domain[0 1]/Range[{range}]/Length 2>>stream\n{{}}\nendstream");
        let mut pdf = String::from("%PDF-1.7\n");
        let mut entries = String::from("0000000000 65535 f \n");
        for (object, n) in [space.to_string(), function("0 1 0 1 0 1 0 1"), function("0 1 0 1 0 1")].iter().zip(1..) {
            entries.push_str(&format!("{:010} 00000 n \n", pdf.len()));
            pdf.push_str(&format!("{n} 0 obj\n{object}\nendobj\n"));
        }
        let at = pdf.len();
        pdf.push_str(&format!("xref\n0 4\n{entries}trailer\n<</Size 4>>\nstartxref\n{at}\n%%EOF"));
        let lab = Lab::new(50.0, 20.0, -30.0);
        let spots = ["Cyan", "Ink", "Sage"].map(|name| (name.to_string(), lab));
        String::from_utf8(lab_alternates(pdf.into_bytes(), &spots, mixes_in_cmyk).unwrap()).unwrap()
    }

    /// A DeviceN space of two Lab inks gets a Lab alternate and a function that mixes them, and in a
    /// CMYK document, whose canvas mixes them in CMYK, it stays as it is.
    #[test]
    fn a_devicen_space_of_two_lab_inks_is_rewritten_outside_cmyk_documents() {
        let space = "[/DeviceN[/Ink/Sage]/DeviceCMYK 2 0 R]";
        let lab = rewritten(space, false);
        assert!(lab.contains("[/DeviceN[/Ink/Sage][/Lab<<") && !lab.contains(space), "{lab}");
        assert_eq!(lab.matches("/FunctionType 4/Domain[0 1 0 1]/Range[0 100 -128 127 -128 127]").count(), 1, "{lab}");
        let cmyk = rewritten(space, true);
        assert!(cmyk.contains(space) && !cmyk.contains("/Lab"), "{cmyk}");
        assert_eq!(rewritten("[/DeviceN[/Ink]/DeviceCMYK 2 0 R]", true), rewritten("[/DeviceN[/Ink]/DeviceCMYK 2 0 R]", false), "one ink");
    }

    /// A DeviceN space of one Lab ink with a CMYK alternate gets a Lab one, and keeps its attributes.
    /// One with another alternate or with a process plate's ink stays as it is.
    #[test]
    fn a_devicen_space_of_one_lab_ink_with_a_cmyk_alternate_is_rewritten() {
        for (space, start, end) in [
            ("[/DeviceN[/Ink]/DeviceCMYK 2 0 R]", "[/DeviceN[/Ink][/Lab<<", "/N 1>>]\nendobj"),
            ("[/DeviceN[/Ink] 9 0 R 2 0 R<</Colorants<</Ink 8 0 R>>>>]", "[/DeviceN[/Ink][/Lab<<", "/N 1>><</Colorants<</Ink 8 0 R>>>>]\nendobj"),
        ] {
            let pdf = rewritten(space, false);
            assert!(pdf.contains(start) && pdf.contains(end) && !pdf.contains(space), "{space}: {pdf}");
        }
        for space in [
            "[/DeviceN[/Ink] 9 0 R 3 0 R]",
            "[/DeviceN[/Ink]/DeviceRGB 3 0 R]",
            "[/DeviceN[/Cyan]/DeviceCMYK 2 0 R]",
            "[/DeviceN[/Ink/Cyan]/DeviceCMYK 2 0 R]",
        ] {
            let pdf = rewritten(space, false);
            assert!(pdf.contains(space) && !pdf.contains("/Lab"), "{space}: {pdf}");
        }
    }
}
