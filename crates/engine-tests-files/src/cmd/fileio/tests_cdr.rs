//! `.cdr` drawings: Open, Place and New from Template, by extension and by content, mapped to
//! artboards, layers, guides, live shapes, solid paint and strokes.

use super::*;
use craft_cdr::synth::{self};
use serde_json::json;
use vectorcraft_doc::{LiveShape, Node, NodeKind};

include!("../../../../engine/src/tests/support/cmd/fileio/tests_cdr.rs");

#[test]
fn every_version_opens_as_editable_art() {
    // Versions 14 on are ZIP packages.
    for version in [500, 600, 700, 800, 900, 1000, 1100, 1200, 1300, 1400, 1500, 1600, 2000, 2700] {
        let mut s = Session::new();
        let r = open_bytes(&mut s, "drawing.cdr", &synth::sample_file(version, version >= 700), None).unwrap();
        assert_eq!(r["format"], "cdr", "{version}");
        let w: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(|w| w.as_str()).collect();
        assert!(w.iter().any(|w| w.contains("CDR blends, drop shadows")), "{version}: {w:?}");
        let doc = &s.doc().unwrap().doc;
        assert_eq!(doc.artboards.len(), 1);
        assert_eq!((doc.artboards[0].rect.width().round(), doc.artboards[0].rect.height().round()), (612.0, 792.0));
        // The page's layer "Art", above the master page's desktop layer.
        let names: Vec<String> = doc.layers.iter().map(|l| l.name.clone().unwrap_or_default()).collect();
        assert_eq!(names.last().map(String::as_str), Some("Art"), "{version}: {names:?}");
        let p = paths(doc);
        // Five shapes on the page and one on the desktop.
        assert_eq!(p.len(), 6, "{version}");
        let rect = p.iter().find(
            |n| matches!(&n.kind, NodeKind::Path { live: Some(l), .. } if matches!(**l, LiveShape::Rectangle { w, .. } if (w - 100.0).abs() < 0.1)),
        );
        let rect = rect.unwrap_or_else(|| panic!("{version}: no live rectangle"));
        let NodeKind::Path { live: Some(live), .. } = &rect.kind else { unreachable_in_test() };
        let LiveShape::Rectangle { radii, .. } = **live else { unreachable_in_test() };
        assert!(radii.iter().all(|r| (r - 5.0).abs() < 0.1), "{version}: {radii:?}");
        assert!(p.iter().any(|n| matches!(&n.kind, NodeKind::Path { live: Some(l), .. } if matches!(**l, LiveShape::Ellipse { .. }))));
        // The rectangle is filled red and stroked 2 pt with round caps.
        let a = &rect.appearance;
        assert_eq!(a.items.len(), 2, "{version}");
        // The master page's vertical guideline at 36 pt right of the page centre, a ruler guide
        // on the top layer.
        if version >= 600 {
            let guides = doc.ruler_guides();
            let top = doc.layers.last().map(|l| l.id);
            assert!(
                guides.iter().any(|g| g.vertical && (g.pos - (306.0 + 36.0)).abs() < 0.05 && g.artboard == Some(1) && g.layer == top),
                "{version}: {guides:?}"
            );
        }
    }
}

#[test]
fn versions_1_and_2_open_and_place_as_editable_art() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::appearance::AppearanceItem;
    for marker in *b"elm" {
        let bytes = synth::wl_sample(marker);
        let mut s = Session::new();
        for name in ["drawing.cdr", "renamed.bin"] {
            let r = open_bytes(&mut s, name, &bytes, None).unwrap();
            assert_eq!(r["format"], "cdr", "{name}");
            let w: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(|w| w.as_str()).collect();
            assert!(w.len() == 1 && w[0].contains("CDR blends, drop shadows"), "{w:?}");
        }
        assert_eq!(detect("drawing.cdt", &bytes).map(|f| f.id), Some("cdt"));
        let doc = &s.doc().unwrap().doc;
        assert_eq!(doc.artboards.len(), 1);
        assert_eq!((doc.artboards[0].rect.width().round(), doc.artboards[0].rect.height().round()), (612.0, 792.0));
        assert_eq!(doc.layers.len(), 1);
        // Bottom first in the document: the curve, the ellipse, then the rectangle in front.
        let p = paths(doc);
        assert_eq!(p.len(), 3);
        assert!(matches!(&p[1].kind, NodeKind::Path { live: Some(l), .. } if matches!(**l, LiveShape::Ellipse { .. })));
        let rect = sample_rect(doc);
        assert_eq!(rect.id, p[2].id);
        let NodeKind::Path { path, .. } = &rect.kind else { unreachable_in_test() };
        let b = path.bounds().unwrap();
        assert!((b.x0 - 206.0).abs() < 0.2 && (b.y1 - 296.0).abs() < 0.2 && (b.height() - 50.0).abs() < 0.2, "{b:?}");
        let [AppearanceItem::Fill(fill), AppearanceItem::Stroke(stroke)] = rect.appearance.items.as_slice() else {
            panic!("{:?}", rect.appearance.items)
        };
        assert_eq!(fill.paint, Paint::solid(Color::cmyk(0.0, 1.0, 1.0, 0.0)));
        assert_eq!(stroke.paint, Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 1.0)));
        assert!((stroke.width - 2.0).abs() < 0.05, "{}", stroke.width);
        // The curve is drawn at twice its size by its matrix: 100 pt wide.
        let NodeKind::Path { path, .. } = &p[0].kind else { panic!("{:?}", p[0].kind) };
        assert!((path.bounds().unwrap().width() - 100.0).abs() < 0.2);
        assert_eq!(doc.color_mode, vectorcraft_doc::ColorMode::Cmyk);
        s.execute("file.new", &json!({"width":100,"height":100})).unwrap();
        s.execute("file.place", &json!({"name":"art.cdr", "dataBase64":vectorcraft_format::base64_encode(&bytes)})).unwrap();
        assert!(s.doc().unwrap().doc.layers.iter().any(|l| !l.children().unwrap().is_empty()));
    }
    // The two letters alone are not taken for a drawing.
    assert_eq!(detect("notes.bin", b"WLAN settings, exported as plain text for the help desk").map(|f| f.id), None);
}

#[test]
fn detection_by_content_place_and_template() {
    let bytes = synth::sample(1100, true);
    let mut s = Session::new();
    // A renamed drawing is found by its content.
    assert_eq!(open_bytes(&mut s, "renamed.bin", &bytes, None).unwrap()["format"], "cdr");
    assert_eq!(detect("drawing.cdt", &bytes).map(|f| f.id), Some("cdt"));
    assert_eq!(detect("drawing.png", &bytes).map(|f| f.id), Some("cdr"));
    // So is a package of version 14 or later, and other ZIP archives are not taken for one.
    for version in [1400, 2700] {
        let package = synth::sample_file(version, true);
        assert_eq!(open_bytes(&mut s, "renamed.zip", &package, None).unwrap()["format"], "cdr", "{version}");
        assert_eq!(detect("drawing.cdt", &package).map(|f| f.id), Some("cdt"));
    }
    let other = synth::zip(&[synth::Member { name: "content/other.dat".into(), data: vec![1, 2, 3], deflate: false }], b"");
    assert_eq!(detect("archive.zip", &other).map(|f| f.id), None);
    let r = open_bytes(&mut s, "letter.cdt", &bytes, Some("/t/letter.cdt".into())).unwrap();
    assert_eq!(r["format"], "cdt");
    assert!(s.doc().unwrap().path.is_none(), "a template opens untitled");
    s.execute("file.new", &json!({"width":100,"height":100})).unwrap();
    s.execute("file.place", &json!({"name":"art.cdr", "dataBase64":vectorcraft_format::base64_encode(&bytes)})).unwrap();
    assert!(s.doc().unwrap().doc.layers.iter().any(|l| !l.children().unwrap().is_empty()));
    // Packages place too.
    for version in [1400, 2700] {
        s.execute("file.new", &json!({"width":100,"height":100})).unwrap();
        let package = synth::sample_file(version, true);
        s.execute("file.place", &json!({"name":"art.cdr", "dataBase64":vectorcraft_format::base64_encode(&package)})).unwrap();
        assert!(s.doc().unwrap().doc.layers.iter().any(|l| !l.children().unwrap().is_empty()), "{version}");
    }
    for ext in ["cdr", "cdt"] {
        let f = format(ext).unwrap();
        assert!(f.read && !f.write);
        assert!(OPEN_EXTS.contains(&ext) && PLACE_EXTS.contains(&ext) && UNASSOCIATED_EXTS.contains(&ext), "{ext}");
        assert!(!SAVE_FORMATS.contains(&ext));
    }
}

/// A drawing whose open left things out is not written over unasked: the file stays as it was
/// until the write says `acknowledgeLoss`.
#[test]
fn a_drawing_the_open_left_things_out_of_is_not_written_over_unasked() {
    let d = std::env::temp_dir().join(format!("vc-cdr-lossy-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let src = d.join("drawing.cdr");
    let original = synth::sample_file(1300, true);
    std::fs::write(&src, &original).unwrap();
    let mut s = Session::new();
    let opened = s.execute("document.open", &json!({ "path": src.to_string_lossy() })).unwrap();
    assert!(opened["warnings"].to_string().contains("CDR blends, drop shadows"), "{opened}");
    let e = s.execute("document.export", &json!({ "path": src.to_string_lossy(), "format": "svg" })).unwrap_err().to_string();
    assert!(e.contains("acknowledgeLoss"), "{e}");
    assert_eq!(std::fs::read(&src).unwrap(), original);
    s.execute("document.export", &json!({ "path": src.to_string_lossy(), "format": "svg", "acknowledgeLoss": true })).unwrap();
    assert_ne!(std::fs::read(&src).unwrap(), original);
    std::fs::remove_dir_all(d).ok();
}

#[test]
fn other_versions_and_damaged_drawings_say_why() {
    let mut s = Session::new();
    // A RIFF file that names version 2: files of versions 1 and 2 are not RIFF files.
    let e = open_bytes(&mut s, "old.cdr", &synth::riff(200, &[]), None).unwrap_err().to_string();
    assert!(e.contains("can't be read (RIFF files of versions before 3 are not read)"), "{e}");
    let e = open_bytes(&mut s, "new.cdr", &synth::riff(2800, &[]), None).unwrap_err().to_string();
    assert!(e.contains("CDR 28 drawings can't be opened: VectorCraft reads versions 1 to 27"), "{e}");
    // A file that starts like one of version 1 or 2 but whose offsets don't fit it.
    let e = open_bytes(&mut s, "odd.cdr", b"WLe\0 and no more", None).unwrap_err().to_string();
    assert!(e.contains("can't be read (not a CDR drawing)"), "{e}");
    // A package cut short, and one whose drawing is encrypted (flag bit 0 of its directory entry).
    let package = synth::sample_file(1400, false);
    let e = open_bytes(&mut s, "cut.cdr", &package[..package.len() / 2], None).unwrap_err().to_string();
    assert!(e.contains("can't be read (damaged package directory)"), "{e}");
    let mut encrypted = package.clone();
    let dir = package.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    encrypted[dir + 8] |= 1;
    let e = open_bytes(&mut s, "locked.cdr", &encrypted, None).unwrap_err().to_string();
    assert!(e.contains("can't be read (encrypted packages are not read)"), "{e}");
    let mut big = synth::riff(1100, &[]);
    big[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    // A declared size past the end keeps what the file holds.
    assert!(open_bytes(&mut s, "cut.cdr", &big, None).is_ok());
}
