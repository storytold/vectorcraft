//! Lab alternate spaces for spot colours defined in Lab.
//!
//! The PDF writer gives a Separation colour space no Lab alternate, so the export writes
//! Lab spot colours with their CMYK equivalent and [`lab_alternates`] then rewrites those spaces
//! to `[/Separation /Name [/Lab …] <tint function>]`, the tint function running from paper white
//! (L 100, a = b = 0) to the colour's Lab values, and moves the cross-reference offsets after the
//! rewritten bytes. The DeviceN space of an image in such an ink alone gets the same alternate.

use vectorcraft_color::cms::lab::D50;
use vectorcraft_color::cms::{Lab, PROCESS_PLATES};

use crate::encrypt::Obj;
use crate::patch::{Patch, Xref, number};
use crate::rgb_spot::ink_spaces;
use crate::syntax::{Indirect, indirect};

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

/// The Separation array of spot colour `name` with a Lab alternate.
fn lab_separation(name: &str, lab: Lab) -> Vec<u8> {
    let mut out = b"[/Separation".to_vec();
    out.extend(pdf_name(name));
    out.extend(lab_alternate(lab).bytes());
    out.push(b']');
    out
}

/// The array of `o` with a Lab alternate, when it is a DeviceN space of one ink of `spots` with a
/// CMYK alternate: DeviceCMYK, or a reference to an ICC-based space, with a tint function of four
/// components. A colorant named for a process plate is that plate's ink, which keeps its alternate.
fn lab_device_n(pdf: &[u8], xref: &Xref, o: &Indirect, spots: &[(String, Lab)]) -> Option<Vec<u8>> {
    let Obj::Array(items) = &o.value else { return None };
    let [Obj::Name(b"DeviceN"), Obj::Array(names), alternate, Obj::Ref(function, _), rest @ ..] = items.as_slice() else { return None };
    let [Obj::Name(name)] = names.as_slice() else { return None };
    let cmyk = matches!(alternate, Obj::Name(b"DeviceCMYK") | Obj::Ref(..));
    if !cmyk || PROCESS_PLATES.iter().any(|plate| plate.as_bytes() == *name) {
        return None;
    }
    let (ink, lab) = spots.iter().map(|(ink, lab)| (pdf_name(ink), *lab)).find(|(ink, _)| ink.get(1..) == Some(*name))?;
    let function = indirect(pdf, xref.offset(pdf, *function)?)?;
    // Two numbers a component.
    if !matches!(function.value.get(b"Range"), Some(Obj::Array(range)) if range.len() == 8) {
        return None;
    }
    let mut out = b"[/DeviceN[".to_vec();
    out.extend(ink);
    out.push(b']');
    out.extend(lab_alternate(lab).bytes());
    if let Some(Obj::Dict { start, end, .. }) = rest.first() {
        out.extend(pdf.get(*start..*end)?);
    }
    out.push(b']');
    Some(out)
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

/// Rewrite the CMYK Separation spaces of `spots` (colorant name, Lab values) in `pdf` (as
/// written by the export: uncompressed objects, a cross-reference table) to Lab alternates, and the
/// CMYK DeviceN spaces of one of those inks alone ([`lab_device_n`]). Spaces written another way are
/// left as they are.
pub(crate) fn lab_alternates(pdf: Vec<u8>, spots: &[(String, Lab)]) -> Vec<u8> {
    let Some(xref) = Xref::read(&pdf) else { return pdf };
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
    for o in ink_spaces(&pdf, &xref).flatten() {
        if let Some(space) = lab_device_n(&pdf, &xref, &o, spots) {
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

    #[test]
    fn names_are_written_like_the_pdf_writer_writes_them() {
        assert_eq!(pdf_name("Ink"), b"/Ink");
        assert_eq!(pdf_name("PMSish 123"), b"/PMSish#20123");
        assert_eq!(pdf_name("A#(b)"), b"/A#23#28b#29");
        assert_eq!((num(0.5), num(-0.0), num(100.0), num(-12.34567)), ("0.5".into(), "0".into(), "100".into(), "-12.3457".into()));
    }

    /// A file of `space` as object 1, a function of four components (CMYK) as object 2 and one of
    /// three (RGB) as object 3, after [`lab_alternates`] for the Lab inks Cyan and Ink.
    fn rewritten(space: &str) -> String {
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
        String::from_utf8(lab_alternates(pdf.into_bytes(), &[("Cyan".into(), lab), ("Ink".into(), lab)])).unwrap()
    }

    /// A DeviceN space of one Lab ink with a CMYK alternate gets a Lab one, and keeps its attributes.
    /// One with another alternate, of a process plate's ink or of more inks stays as it is.
    #[test]
    fn a_devicen_space_of_one_lab_ink_with_a_cmyk_alternate_is_rewritten() {
        for (space, start, end) in [
            ("[/DeviceN[/Ink]/DeviceCMYK 2 0 R]", "[/DeviceN[/Ink][/Lab<<", "/N 1>>]\nendobj"),
            ("[/DeviceN[/Ink] 9 0 R 2 0 R<</Colorants<</Ink 8 0 R>>>>]", "[/DeviceN[/Ink][/Lab<<", "/N 1>><</Colorants<</Ink 8 0 R>>>>]\nendobj"),
        ] {
            let pdf = rewritten(space);
            assert!(pdf.contains(start) && pdf.contains(end) && !pdf.contains(space), "{space}: {pdf}");
        }
        for space in [
            "[/DeviceN[/Ink] 9 0 R 3 0 R]",
            "[/DeviceN[/Ink]/DeviceRGB 3 0 R]",
            "[/DeviceN[/Cyan]/DeviceCMYK 2 0 R]",
            "[/DeviceN[/Ink/Cyan]/DeviceCMYK 2 0 R]",
        ] {
            let pdf = rewritten(space);
            assert!(pdf.contains(space) && !pdf.contains("/Lab"), "{space}: {pdf}");
        }
    }
}
