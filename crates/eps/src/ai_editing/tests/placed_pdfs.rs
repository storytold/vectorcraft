//! Placed PDFs that the reader takes apart, saved with the patterns and spot inks they paint with.

use kurbo::Point;

use super::*;

/// Editing data: header comments (crop marks 0 0 200 100), then `body`.
fn stream(body: &str) -> String {
    format!(
        "%!PS-Adobe-3.0\n%%Creator: test\n%AI5_FileFormat 14.0\n%AI3_Cropmarks: 0 0 200 100\n%%EndComments\n%%BeginProlog\n%%EndProlog\n%%BeginSetup\n%%EndSetup\n{body}\n%%PageTrailer\ngsave annotatepage grestore showpage\n%%Trailer\n%%EOF\n"
    )
}

/// One layer named `L` holding `art`.
fn layer(art: &str) -> String {
    format!("%AI5_BeginLayer\n1 1 1 1 0 0 1 0 79 128 255 0 50 0 Lb\n(L) Ln\n0 A\n0 Xw\n{art}\nLB\n%AI5_EndLayer--\n")
}

/// A PDF of 10 x 10 points with a rectangle painted with a tile of a blue, a red and a green square of
/// 1 point and a clear one, and one in the spot ink Harbor.
fn harbor_pdf() -> Vec<u8> {
    use vectorcraft_testkit::pdf::{PdfPage, first_extra, pdf_with};
    let squares = "0 0 1 rg 0 0 1 1 re f 1 0 0 rg 1 0 1 1 re f 0 1 0 rg 0 1 1 1 re f";
    let tile = format!(
        "<< /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 2 2] /XStep 2 /YStep 2 /Resources << >> /Length {} >>\nstream\n{squares}\nendstream",
        squares.len()
    );
    let tint = "<< /FunctionType 2 /Domain [0 1] /C0 [0 0 0 0] /C1 [0 1 0 0] /N 1 >>";
    let resources = format!("/Pattern << /P0 {} 0 R >> /ColorSpace << /CS0 [/Separation /Harbor /DeviceCMYK {tint}] >>", first_extra(1));
    let content = "/Pattern cs /P0 scn 1 2 4 3 re f /CS0 cs 1 scn 1 5 4 3 re f";
    pdf_with(&[PdfPage { resources, ..PdfPage::new(10.0, 10.0, content) }], &[&tile], None)
}

/// `bytes` as ASCII85 in comment lines of 60 characters, ending with `~>`.
fn ascii85_comment_lines(bytes: &[u8]) -> String {
    let mut text = String::new();
    for chunk in bytes.chunks(4) {
        let mut word = [0u8; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        let mut v = u32::from_be_bytes(word);
        let mut digits = [0u8; 5];
        for d in digits.iter_mut().rev() {
            *d = (v % 85) as u8 + b'!';
            v /= 85;
        }
        text.extend(digits.iter().take(chunk.len() + 1).map(|d| char::from(*d)));
    }
    let lines = text.as_bytes().chunks(60).map(|line| format!("%{}\n", std::str::from_utf8(line).unwrap()));
    format!("{}%~>\n", lines.collect::<String>())
}

/// The placed `pdf` whose origin is at (`tx`, `ty`) in art space.
fn placed_pdf(pdf: &[u8], tx: f64, ty: f64) -> String {
    let data = ascii85_comment_lines(pdf);
    format!(
        "/ForeignObject :\n1 /Version ,\n1 0 0 -1 {tx} {ty}  /RTransform ,\n10 20  /Origin ,\n1 2 5 8  /Bounds ,\n/Data ,\n{data};\n0 0 Xd\n6 () XW\n0 Ae\n"
    )
}

/// The symbol `Placed` that holds `art`, and a layer with an instance of it.
fn in_a_symbol(art: &str) -> String {
    let symbol = format!(
        "%AI14_BeginSymbol\n(Placed)\n0 A\n0 Xw\n0 Ae\nu\n{art}U\n%_/ArtDictionary :\n%_5 /Int (AI13PatternRegistrationType) ,\n%_;\n%_\n9 () XW\n%AI10_EndSymbol\n"
    );
    let instance = "/SymbolInstance :\n(Placed) /SymbolRef ,\n1 0 0 -1 20 50 /RTransformMatrix\n;\n";
    format!("%AI3_TemplateBox: 100.5 50.5 100.5 50.5\n%AI5_Begin_NonPrinting\n{symbol}%AI5_End_NonPrinting--\n{}", layer(instance))
}

/// The colors at the middle of the 24 squares of 1 point in the box from (1, 2) to (5, 8) of the PDF's
/// page, which `place` takes to where `doc` shows it.
fn placed_squares(doc: &Document, place: Affine) -> Vec<[u8; 3]> {
    let image = vectorcraft_testkit::raster::render_region(doc, Rect::new(0.0, 0.0, 200.0, 100.0), 8.0);
    let at = |x: u32, y: u32| {
        let p = place * Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
        image.over_white((p.x * 8.0) as u32, (p.y * 8.0) as u32)
    };
    (2..8).flat_map(|y| (1..5).map(move |x| (x, y))).map(|(x, y)| at(x, y)).collect()
}

/// A `.ai` saved from a document with a placed PDF's pattern and spot ink, on a layer and in a
/// symbol, opens again with both, in the same colors.
#[test]
fn a_placed_pdfs_patterns_and_spot_inks_save_and_open_again() {
    let pdf = harbor_pdf();
    let opts = AiEditingOptions { title: "Placed".into(), created: Some(0), ..Default::default() };
    for (what, body, place) in [
        ("on a layer", layer(&placed_pdf(&pdf, 100.0, 50.0)), Affine::translate((110.0, 60.0))),
        ("in a symbol", in_a_symbol(&placed_pdf(&pdf, -8104.0, 8257.0)), Affine::translate((17.0, 45.0))),
    ] {
        let doc = crate::ai_alone(stream(&body).as_bytes()).unwrap().0;
        let want = placed_squares(&doc, place);
        let kinds: std::collections::HashSet<_> = want.iter().collect();
        assert!(kinds.len() > 3, "{what}: the squares and the ink draw: {want:?}");
        let (private, notes) = private_data(&doc, &opts).unwrap();
        let back = crate::ai_alone(&private.data).unwrap().0;
        let got = placed_squares(&back, place);
        assert_eq!(got.len(), want.len(), "{what}");
        for (i, (got, want)) in got.iter().zip(&want).enumerate() {
            let off = got.iter().zip(want).map(|(a, b)| a.abs_diff(*b)).max();
            assert!(off.is_some_and(|off| off <= 8), "{what}: square {i} is {got:?}, not {want:?}");
        }
        assert_eq!(back.symbols.len(), doc.symbols.len(), "{what}: {notes:?}");
        assert!(back.pattern("Placed Pattern").is_some(), "{what}: {notes:?}");
        let inks: Vec<&str> = back.swatches_iter().filter(|s| s.spot).map(|s| s.name.as_str()).collect();
        assert_eq!(inks, ["Harbor"], "{what}: {notes:?}");
    }
}
