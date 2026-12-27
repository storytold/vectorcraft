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
fn error_over_itself(folder: &str, name: &str, file: &str) -> Option<String> {
    let d = dir(folder);
    let src = d.join(name);
    std::fs::write(&src, file).unwrap();
    let mut s = Session::new();
    s.execute("document.open", &json!({ "path": src.to_string_lossy() })).unwrap();
    let format = name.rsplit('.').next().unwrap();
    let error = s.execute("document.export", &json!({ "path": src.to_string_lossy(), "format": format })).err().map(|e| e.to_string());
    let unchanged = std::fs::read(&src).unwrap() == file.as_bytes();
    assert_eq!(unchanged, error.is_some(), "{name}: {error:?}");
    std::fs::remove_dir_all(d).ok();
    error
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
        let error = error_over_itself(&format!("cmap-eps-{i}"), "type.eps", &eps(cmap, uses));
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
        let error = error_over_itself(&format!("cmap-ai-{i}"), "type.ai", &ai(cmap, chars));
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
