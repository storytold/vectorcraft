//! Lab alternate spaces for spot colours defined in Lab.
//!
//! The PDF writer gives a Separation colour space a device alternate only, so the export writes
//! Lab spot colours with their CMYK equivalent and [`lab_alternates`] then rewrites those spaces
//! to `[/Separation /Name [/Lab …] <tint function>]`, the tint function running from paper white
//! (L 100, a = b = 0) to the colour's Lab values, and moves the cross-reference offsets after the
//! rewritten bytes. The DeviceN space of an image in such an ink alone gets the same alternate.

use vectorcraft_color::cms::lab::D50;
use vectorcraft_color::cms::{Lab, PROCESS_PLATES};

use crate::encrypt::Obj;
use crate::patch::{Patch, Xref};
use crate::rgb_spot::ink_spaces;
use crate::syntax::Indirect;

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

/// The Lab alternate space of a spot color of `lab`, and the tint function to it.
fn lab_alternate(lab: Lab) -> String {
    let [x, y, z] = D50.map(num);
    let (l, a, b) = (num(lab.l.clamp(0.0, 100.0)), num(lab.a.clamp(-128.0, 127.0)), num(lab.b.clamp(-128.0, 127.0)));
    format!(
        "[/Lab<</WhitePoint[{x} {y} {z}]/Range[-128 127 -128 127]>>]\
         <</FunctionType 2/Domain[0 1]/Range[0 100 -128 127 -128 127]/C0[100 0 0]/C1[{l} {a} {b}]/N 1>>"
    )
}

/// The color space array of `o` with a Lab alternate for a matching Separation or one-ink DeviceN
/// space, unless the DeviceN colorant has a process plate name.
fn lab_space(pdf: &[u8], o: &Indirect, spots: &[(String, Lab)]) -> Option<Vec<u8>> {
    let Obj::Array(items) = &o.value else { return None };
    let (separation, name, attributes) = match items.as_slice() {
        [Obj::Name(b"Separation"), Obj::Name(name), _, _] => (true, *name, None),
        [Obj::Name(b"DeviceN"), Obj::Array(names), _, _, rest @ ..] => match (names.as_slice(), rest.first()) {
            ([Obj::Name(name)], Some(Obj::Dict { start, end, .. })) => (false, *name, pdf.get(*start..*end)),
            ([Obj::Name(name)], _) => (false, *name, None),
            _ => return None,
        },
        _ => return None,
    };
    if !separation && PROCESS_PLATES.iter().any(|plate| plate.as_bytes() == name) {
        return None;
    }
    let (ink, lab) = spots.iter().map(|(ink, lab)| (pdf_name(ink), *lab)).find(|(ink, _)| ink.get(1..) == Some(name))?;
    let mut out = if separation { b"[/Separation".to_vec() } else { b"[/DeviceN[".to_vec() };
    out.extend(ink);
    if !separation {
        out.push(b']');
    }
    out.extend(lab_alternate(lab).bytes());
    out.extend(attributes.unwrap_or_default());
    out.push(b']');
    Some(out)
}

pub(crate) fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    hay.get(from..)?.windows(needle.len()).position(|w| w == needle).map(|i| i + from)
}

/// Rewrite the Separation spaces of `spots` (colorant name, Lab values) in `pdf` (as written by the
/// export: uncompressed objects, a cross-reference table), whose alternate is DeviceCMYK or a CMYK
/// profile's space, to Lab alternates, along with single-spot DeviceN spaces for images.
pub(crate) fn lab_alternates(pdf: Vec<u8>, spots: &[(String, Lab)]) -> Vec<u8> {
    let Some(xref) = Xref::read(&pdf) else { return pdf };
    let mut patch = Patch::new(&xref);
    let mut any = false;
    for o in ink_spaces(&pdf, &xref).flatten() {
        if let Some(space) = lab_space(&pdf, &o, spots) {
            patch.replace(o.value_span.0, o.value_span.1, space);
            any = true;
        }
    }
    if !any {
        return pdf;
    }
    match patch.apply(&pdf, &xref) {
        Ok(out) => out,
        Err(_) => pdf,
    }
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

    #[test]
    fn names_are_written_like_the_pdf_writer_writes_them() {
        assert_eq!(pdf_name("Ink"), b"/Ink");
        assert_eq!(pdf_name("PMSish 123"), b"/PMSish#20123");
        assert_eq!(pdf_name("A#(b)"), b"/A#23#28b#29");
        assert_eq!((num(0.5), num(-0.0), num(100.0), num(-12.34567)), ("0.5".into(), "0".into(), "100".into(), "-12.3457".into()));
    }

    #[test]
    fn lab_alternates_skip_process_devicen_colorants() {
        let lab = Lab::new(50.0, 20.0, -30.0);
        let spots = [("Cyan".into(), lab), ("Ink".into(), lab)];
        let process = b"4 0 obj\n[/DeviceN[/Cyan]/DeviceCMYK 5 0 R]\nendobj\n";
        let spot = b"4 0 obj\n[/DeviceN[/Ink]/DeviceCMYK 5 0 R]\nendobj\n";
        let separation = b"4 0 obj\n[/Separation/Cyan/DeviceCMYK 5 0 R]\nendobj\n";

        assert!(lab_space(process, &crate::syntax::indirect(process, 0).unwrap(), &spots).is_none());
        assert!(lab_space(spot, &crate::syntax::indirect(spot, 0).unwrap(), &spots).is_some());
        assert!(lab_space(separation, &crate::syntax::indirect(separation, 0).unwrap(), &spots).is_some());
    }
}
