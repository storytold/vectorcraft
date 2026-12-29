//! File → Print: `print.setup` saves the settings with the document (one undo step, kept in the
//! native file), `print.preview` lists what would print, `file.print` writes the PDF.

use serde_json::{Value, json};

use crate::*;

include!("support/print.rs");

#[test]
fn printing_recovers_shared_raster_art_from_an_excluded_layer() {
    use crate::tests_links::{BLUE, Folder, RED, image, open, place, png, save, session, write};

    let dir = Folder::new("print-shared-raster-art");
    let missing = dir.file("missing.png");
    let alternate = dir.file("alternate.png");
    let saved = dir.file("parent.vectorcraft");
    let original = png(600, 300, RED);
    write(&missing, &original);
    write(&alternate, &original);

    let mut s = session();
    let printed = place(&mut s, &missing);
    let hidden = s.execute("layer.new", &json!({"top": true})).unwrap()["id"].as_u64().unwrap();
    s.execute("layer.setCurrent", &json!({"id": hidden})).unwrap();
    let excluded = place(&mut s, &alternate);
    s.execute("layer.setProps", &json!({"id": hidden, "visible": false})).unwrap();
    save(&mut s, &saved);
    std::fs::remove_file(&missing).unwrap();
    std::fs::remove_file(&alternate).unwrap();
    open(&mut s, &saved);

    let key = image(&s, printed).key;
    assert_eq!(key, image(&s, excluded).key);
    let preview = &s.doc().unwrap().doc.images[&key];
    assert!(preview.is_proxy());
    let (preview_width, _) = vectorcraft_doc::placed_document::image_size(&preview.bytes).unwrap();

    let fallback = "linked image output as its preview";
    write(&alternate, &png(600, 300, BLUE));
    for format in ["pdf", "postscript"] {
        let (_, reply) = print(&mut s, json!({"format": format}));
        assert!(reply["warnings"].to_string().contains(fallback), "{format}: {}", reply["warnings"]);
    }

    // Keep the header but remove the pixel data. The matching alternate must still be tried.
    let truncated = &original[..original.windows(4).position(|w| w == b"IDAT").unwrap() + 5];
    assert!(crate::cmd::place::dcs::raster(truncated, Some(&missing)).is_ok());
    write(&missing, truncated);
    write(&alternate, &original);
    for format in ["pdf", "postscript"] {
        let (bytes, reply) = print(&mut s, json!({"format": format}));
        assert!(!reply["warnings"].to_string().contains(fallback), "{format}: {}", reply["warnings"]);
        if format == "pdf" {
            let back = vectorcraft_pdf::import(&bytes).unwrap();
            let mut full_size = false;
            back.visit_images(|_, image| full_size |= image.width > preview_width);
            assert!(full_size, "the printed raster should be wider than its saved preview");
        }
    }
    std::fs::remove_file(&alternate).unwrap();
    for format in ["pdf", "postscript"] {
        let (_, reply) = print(&mut s, json!({"format": format}));
        assert!(reply["warnings"].to_string().contains(fallback), "{format}: {}", reply["warnings"]);
    }
    assert!(s.doc().unwrap().doc.images[&key].is_proxy(), "printing leaves the open document's preview intact");
}
