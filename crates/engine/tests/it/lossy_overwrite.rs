//! A file whose import left something out isn't written over silently: its hidden text, art or
//! layers would be gone for good.

use serde_json::json;
use vectorcraft_engine::Session;

fn ascii85(data: &[u8]) -> String {
    let mut out = String::new();
    for chunk in data.chunks(4) {
        let mut x = chunk.iter().enumerate().fold(0u32, |v, (i, b)| v | u32::from(*b) << (24 - 8 * i));
        let mut d = [0u8; 5];
        for c in d.iter_mut().rev() {
            *c = (x % 85) as u8 + b'!';
            x /= 85;
        }
        out.extend(d.iter().take(chunk.len() + 1).map(|c| char::from(*c)));
    }
    out.push_str("~>");
    out
}

/// A square drawn with an operator the layers' reader doesn't know and flat on the page: the file
/// comes in as its page, and its hidden layer is left out.
fn lossy_eps() -> Vec<u8> {
    let layer = |name: &str, visible: u8, body: &str| {
        format!("%AI5_BeginLayer\n{visible} 1 1 1 0 0 1 0 79 128 255 0 50 0 Lb\n({name}) Ln\n{body}\nLB\n%AI5_EndLayer--\n")
    };
    let editing = format!(
        "%!PS-Adobe-3.0 \n%%BoundingBox: 0 0 100 100\n%%HiResBoundingBox: 0 0 100 100\n%AI3_Cropmarks: 0 0 100 100\n{}{}%%Trailer\n",
        layer("Art", 1, "1 0 0 0 1 0 Zq\n0 0 1 0 k\n10 10 m\n14 10 L\n14 14 L\n10 14 L\nf"),
        layer("Hidden", 0, "0 0 1 0 k\n50 50 m\n54 50 L\n54 54 L\n50 54 L\nf"),
    );
    let packed = ruzstd::encoding::compress_to_vec(editing.as_bytes(), ruzstd::encoding::CompressionLevel::Fastest);
    let lines: Vec<String> = ascii85(&packed).as_bytes().chunks(60).map(|c| format!("%{}", String::from_utf8_lossy(c))).collect();
    format!(
        "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n0 0 1 0 setcmykcolor 10 10 moveto 14 10 lineto 14 14 lineto 10 14 lineto closepath fill\nshowpage\n%%EOF\n%AI9_PrivateDataBegin\n%AI24_DataStream\n{}\n%AI9_PrivateDataEnd\n",
        lines.join("\n")
    )
    .into_bytes()
}

fn dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("vc-lossy-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn a_file_the_import_left_things_out_of_is_not_written_over_unasked() {
    let d = dir("a");
    let src = d.join("art.eps");
    let original = lossy_eps();
    std::fs::write(&src, &original).unwrap();
    let mut s = Session::new();
    let opened = s.execute("document.open", &json!({ "path": src.to_string_lossy() })).unwrap();
    assert!(opened["warnings"].to_string().contains("layers weren't read"), "{opened}");

    // Over the same file: refused, and the file is as it was.
    let e = s.execute("document.export", &json!({ "path": src.to_string_lossy(), "format": "eps" })).unwrap_err().to_string();
    assert!(e.contains("left things out") && e.contains("acknowledgeLoss"), "{e}");
    assert_eq!(std::fs::read(&src).unwrap(), original);
    // However the path is spelled.
    let spelled = d.join(".").join("art.eps");
    assert!(s.execute("document.export", &json!({ "path": spelled.to_string_lossy(), "format": "eps" })).is_err());

    // Another name is fine, and so is replacing the file when asked to.
    let other = d.join("art copy.eps");
    s.execute("document.export", &json!({ "path": other.to_string_lossy(), "format": "eps" })).unwrap();
    assert!(other.exists());
    s.execute("document.export", &json!({ "path": src.to_string_lossy(), "format": "eps", "acknowledgeLoss": true })).unwrap();
    assert_ne!(std::fs::read(&src).unwrap(), original);
    std::fs::remove_dir_all(d).ok();
}

#[test]
fn a_file_the_import_read_whole_is_written_over_as_before() {
    let d = dir("b");
    let src = d.join("plain.eps");
    let original = "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n0 0 1 0 setcmykcolor 10 10 moveto 14 10 lineto 14 14 lineto closepath fill\nshowpage\n%%EOF\n";
    std::fs::write(&src, original).unwrap();
    let mut s = Session::new();
    let opened = s.execute("document.open", &json!({ "path": src.to_string_lossy() })).unwrap();
    assert_eq!(opened["warnings"], json!([]), "{opened}");
    s.execute("document.export", &json!({ "path": src.to_string_lossy(), "format": "eps" })).unwrap();
    let written = std::fs::read(&src).unwrap();
    assert_ne!(written, original.as_bytes(), "the export wrote over the file");
    let mut again = Session::new();
    again.execute("document.open", &json!({ "path": src.to_string_lossy() })).unwrap();
    let doc = &again.doc().unwrap().doc;
    assert!(doc.layers.iter().any(|l| l.children().is_some_and(|c| !c.is_empty())), "the square is in the file written");
    std::fs::remove_dir_all(d).ok();
}

/// After Save As from an EPS, a revert reads the SVG that is the document's own file by then: a
/// write over either asks.
#[test]
fn a_file_read_again_after_save_as_asks_beside_the_first() {
    let d = dir("d");
    let (src, own) = (d.join("art.eps"), d.join("art.svg"));
    let original = lossy_eps();
    std::fs::write(&src, &original).unwrap();
    let mut s = Session::new();
    s.execute("document.open", &json!({ "path": src.to_string_lossy() })).unwrap();
    s.execute("file.saveAs", &json!({ "path": own.to_string_lossy() })).unwrap();
    s.execute("shape.ellipse", &json!({ "x": 1, "y": 1, "width": 5, "height": 5 })).unwrap();
    let edited = r#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48"><rect width="9" height="9" fill="lab(1 2 3)"/></svg>"#;
    std::fs::write(&own, edited).unwrap();
    s.execute("file.revert", &json!({})).unwrap();
    s.execute("shape.ellipse", &json!({ "x": 1, "y": 1, "width": 5, "height": 5 })).unwrap();

    let e = s.execute("document.save", &json!({})).unwrap_err().to_string();
    assert!(e.contains("lab(1 2 3)") && e.contains("acknowledgeLoss"), "{e}");
    let e = s.execute("document.export", &json!({ "path": src.to_string_lossy(), "format": "eps" })).unwrap_err().to_string();
    assert!(e.contains("layers weren't read") && e.contains("acknowledgeLoss"), "{e}");
    assert_eq!(std::fs::read_to_string(&own).unwrap(), edited);
    assert_eq!(std::fs::read(&src).unwrap(), original);
    std::fs::remove_dir_all(d).ok();
}

/// What opening `file`, named `name` in a folder of its own, and exporting it over itself in its own
/// format gives: the error, or `None` when the file was written over.
fn error_over_itself(folder: &str, name: &str, file: impl AsRef<[u8]>) -> Option<String> {
    let file = file.as_ref();
    let d = dir(folder);
    let src = d.join(name);
    std::fs::write(&src, file).unwrap();
    let mut s = Session::new();
    s.execute("document.open", &json!({ "path": src.to_string_lossy() })).unwrap();
    let format = name.rsplit('.').next().unwrap();
    let error = s.execute("document.export", &json!({ "path": src.to_string_lossy(), "format": format })).err().map(|e| e.to_string());
    let unchanged = std::fs::read(&src).unwrap() == file;
    assert_eq!(unchanged, error.is_some(), "{name}: {error:?}");
    std::fs::remove_dir_all(d).ok();
    error
}

/// A PDF whose page draws a square and, `with_image`, an image whose data is in another file.
fn pdf(with_image: bool) -> String {
    pdf_drawing(if with_image { "10 10 20 20 re f /Im Do" } else { "10 10 20 20 re f" })
}

/// A PDF whose 100 × 100 pt page has the content stream `content`, in which `/Im` is an image whose data is
/// in another file.
pub fn pdf_drawing(content: &str) -> String {
    pdf_pages(content, 1, 100)
}

/// A PDF of `pages` square pages with sides of `side` pt, each with the content stream of [`pdf_drawing`].
pub fn pdf_pages(content: &str, pages: usize, side: u32) -> String {
    let page = format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {side} {side}] /Resources << /XObject << /Im 4 0 R >> >> /Contents 3 0 R >>");
    let kids: String = (0..pages).map(|i| format!("{} 0 R ", i + 5)).collect();
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {pages} >>"),
        format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
        "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray /F (art.raw) /Length 0 >>\nstream\n\nendstream"
            .to_string(),
    ];
    objects.extend(vec![page; pages]);
    let (mut out, mut table) = ("%PDF-1.7\n".to_string(), String::new());
    for (i, object) in objects.iter().enumerate() {
        table.push_str(&format!("{:010} 00000 n \n", out.len()));
        out.push_str(&format!("{} 0 obj\n{object}\nendobj\n", i + 1));
    }
    let (at, size) = (out.len(), objects.len() + 1);
    out.push_str(&format!("xref\n0 {size}\n0000000000 65535 f \n{table}trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{at}\n%%EOF\n"));
    out
}

/// A drawing with a line and, `with_unread`, an entity of a kind the import leaves out.
fn dxf(with_unread: bool) -> String {
    let unread = if with_unread { "0\nACAD_PROXY_ENTITY\n8\n0\n" } else { "" };
    format!("0\nSECTION\n2\nENTITIES\n0\nLINE\n8\n0\n10\n0\n20\n0\n11\n10\n21\n10\n{unread}0\nENDSEC\n0\nEOF\n")
}

/// A document with a square, exported in `format`.
fn exported(format: &str) -> Vec<u8> {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 40, "height": 40})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 20, "height": 20})).unwrap();
    let r = s.execute("document.export", &json!({ "format": format })).unwrap();
    vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()
}

/// A PDF, drawing, metafile or picture whose import left something out isn't written over unasked. The same
/// file read whole is.
#[test]
fn files_of_other_formats_with_left_out_content_are_not_written_over_unasked() {
    let (emf, png) = (exported("emf"), exported("png"));
    // Without its last record or chunk.
    let cut = |file: &[u8], end: usize| file[..file.len() - end].to_vec();
    // With bytes after its end, so that the file written over it is another one.
    let longer = |file: &[u8]| [file, &[0; 4]].concat();
    let cases = [
        ("art.pdf", pdf(false).into_bytes(), pdf(true).into_bytes(), "data is in another file"),
        ("art.dxf", dxf(false).into_bytes(), dxf(true).into_bytes(), "ACAD_PROXY_ENTITY"),
        ("art.emf", longer(&emf), cut(&emf, 20), "ends early"),
        ("art.png", longer(&png), cut(&png, 12), "ends early"),
    ];
    for (i, (name, whole, lossy, told)) in cases.into_iter().enumerate() {
        assert_eq!(error_over_itself(&format!("whole-{i}"), name, whole), None, "{name}");
        let error = error_over_itself(&format!("lossy-{i}"), name, lossy).unwrap_or_default();
        assert!(error.contains(told) && error.contains("acknowledgeLoss"), "{name}: {error}");
    }
}

/// Type in a CMap that VectorCraft reads with the nearest one it has (`78-RKSJ-H`) may be other
/// characters in the document, so writing over its EPS file asks. Type the file only measures is not
/// in the document, and `90ms-RKSJ-H` and `GB-H` give the file's own characters.
#[test]
fn an_eps_file_whose_type_was_read_with_a_stand_in_cmap_is_not_written_over_unasked() {
    let eps = |cmap: &str, uses: &str| {
        format!(
            "%!PS-Adobe-3.0 EPSF-3.0\n%%BoundingBox: 0 0 100 100\n%%EndComments\n0 0 5 5 rectfill\n\
             /X /{cmap} [/Ryumin-Light] composefont 20 scalefont setfont 10 20 moveto\n{uses}\nshowpage\n%%EOF\n"
        )
    };
    for (i, (cmap, uses, asks)) in [
        ("78-RKSJ-H", "<93fa> show", true),
        ("78-RKSJ-H", "<93fa> stringwidth pop pop", false),
        ("90ms-RKSJ-H", "<93fa> show", false),
        ("GB-H", "<5650> show", false),
    ]
    .into_iter()
    .enumerate()
    {
        let error = error_over_itself(&format!("cmap-eps-{i}"), "type.eps", eps(cmap, uses));
        assert_eq!(error.is_some(), asks, "{cmap} {uses}: {error:?}");
        if let Some(e) = error {
            assert!(e.contains("may show other characters") && e.contains("acknowledgeLoss"), "{e}");
        }
    }
}

/// The same for point type in a legacy `.ai` file.
#[test]
fn a_legacy_ai_file_whose_type_was_read_with_a_stand_in_cmap_is_not_written_over_unasked() {
    let ai = |cmap: &str, chars: &str| {
        format!(
            "%!PS-Adobe-3.0\n%%Creator: test\n%AI5_FileFormat 3.0\n%AI3_Cropmarks: 0 0 200 100\n%%EndComments\n%%BeginProlog\n%%EndProlog\n\
             %%BeginSetup\n%%EndSetup\n%AI5_BeginLayer\n1 1 1 1 0 0 1 0 79 128 255 0 50 0 Lb\n(L) Ln\n0 A\n0 Xw\n\
             0 To\n1 0 0 1 10 50 0 Tp\nTP\n0 Tr\n0 0 0 1 k\n/_Test-W3-{cmap} 12 Tf\n({chars}) Tx\nTO\n\
             LB\n%AI5_EndLayer--\n%%PageTrailer\ngsave annotatepage grestore showpage\n%%Trailer\n%%EOF\n"
        )
    };
    for (i, (cmap, chars, asks)) in
        [("78-RKSJ-H", "\\223\\372", true), ("90ms-RKSJ-H", "\\223\\372", false), ("GB-H", "VP", false)].into_iter().enumerate()
    {
        let error = error_over_itself(&format!("cmap-ai-{i}"), "type.ai", ai(cmap, chars));
        assert_eq!(error.is_some(), asks, "{cmap}: {error:?}");
        if let Some(e) = error {
            assert!(e.contains("may show other characters") && e.contains("acknowledgeLoss"), "{e}");
        }
    }
}

#[test]
fn the_other_ways_of_writing_a_file_ask_too() {
    let d = dir("c");
    let src = d.join("art.eps");
    let original = lossy_eps();
    std::fs::write(&src, &original).unwrap();
    let mut s = Session::new();
    s.execute("document.open", &json!({ "path": src.to_string_lossy() })).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    for (cmd, params) in [
        ("document.exportPdf", json!({})),
        ("document.exportSelection", json!({ "format": "eps" })),
        ("document.exportForOffice", json!({})),
        ("file.print", json!({ "format": "pdf" })),
    ] {
        let mut p = params;
        p["path"] = json!(src.to_string_lossy());
        let e = s.execute(cmd, &p).unwrap_err().to_string();
        assert!(e.contains("left things out"), "{cmd}: {e}");
        assert_eq!(std::fs::read(&src).unwrap(), original, "{cmd}");
    }
    std::fs::remove_dir_all(d).ok();
}
