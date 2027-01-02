//! PDF and .ai files that reopen as they were: Preserve Editing embeds the native document, which
//! `document.open` restores unless the pages changed elsewhere; `.ai` saves always carry it and
//! `.ait` templates open from it untitled.

use super::tests_svgedit::{comparable, rich};
use super::*;
use serde_json::{Value, json};

include!("../../tests/support/cmd/fileio/tests_pdfedit.rs");

/// Type whose layout box lies on an artboard is not measured by its outlines to find art outside the
/// artboards. Type whose box crosses an edge or lies outside is.
#[test]
fn only_type_whose_box_crosses_an_edge_is_measured_by_its_outlines() {
    use super::pdf::{DRAWN_BOXES, has_pasteboard_art};

    let outside = |x: f64, y: f64, grouped: bool| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let id = s.execute("text.create", &json!({"x": x, "y": y, "text": "xxx", "size": 24})).unwrap()["id"].clone();
        if grouped {
            let square = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 10, "height": 10})).unwrap()["id"].clone();
            s.execute("object.group", &json!({"ids": [id, square]})).unwrap();
        }
        DRAWN_BOXES.set(0);
        (has_pasteboard_art(&s.doc().unwrap().doc), DRAWN_BOXES.get())
    };
    for grouped in [false, true] {
        assert_eq!(outside(40.0, 60.0, grouped), (false, 0), "inside, grouped: {grouped}");
        assert_eq!(outside(190.0, 60.0, grouped), (true, 1), "over the right edge, grouped: {grouped}");
        assert_eq!(outside(300.0, 60.0, grouped), (true, 1), "outside, grouped: {grouped}");
    }
}

/// Type grouped with a brushed line is measured with the art of the brush, also when its box lies on the
/// artboard.
#[test]
fn type_grouped_with_brushed_art_is_measured_with_the_brush_art() {
    use super::pdf::{DRAWN_BOXES, has_pasteboard_art};

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let id = s.execute("text.create", &json!({"x": 40, "y": 60, "text": "xxx", "size": 24})).unwrap()["id"].clone();
    let line = s.execute("shape.line", &json!({"x1": 50, "y1": 80, "x2": 150, "y2": 80})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [line]})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("brush.apply", &json!({"name": "3 pt. Round"})).unwrap();
    s.execute("object.group", &json!({"ids": [id, line]})).unwrap();

    DRAWN_BOXES.set(0);
    assert!(!has_pasteboard_art(&s.doc().unwrap().doc));
    assert_eq!(DRAWN_BOXES.get(), 1);
}

#[test]
fn a_text_effect_can_paint_on_the_pasteboard() {
    use super::pdf::has_pasteboard_art;

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let id = s.execute("text.create", &json!({"x": 40, "y": 60, "text": "xxx", "size": 24})).unwrap()["id"].clone();
    assert!(!has_pasteboard_art(&s.doc().unwrap().doc));

    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("effect.apply", &json!({"item": null, "effect": "distort.transform", "params": {"moveH": 300}})).unwrap();
    assert!(has_pasteboard_art(&s.doc().unwrap().doc), "ungrouped type");

    s.execute("object.group", &json!({})).unwrap();
    assert!(has_pasteboard_art(&s.doc().unwrap().doc), "grouped type");
}

#[test]
fn type_with_a_smaller_cached_box_is_measured_by_its_outlines() {
    use super::pdf::{DRAWN_BOXES, has_pasteboard_art};

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let created = s.execute("text.create", &json!({"x": 40, "y": 60, "text": "xxx", "size": 24})).unwrap();
    let id = vectorcraft_doc::NodeId(created["id"].as_u64().unwrap());
    let mut doc = s.doc().unwrap().doc.as_ref().clone();
    let vectorcraft_doc::NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("expected type") };
    let bounds = t.cached_bounds.unwrap();
    t.cached_bounds = Some(craft_geom::Rect::new(bounds.x0, bounds.y0, bounds.center().x, bounds.y1));

    DRAWN_BOXES.set(0);
    assert!(!has_pasteboard_art(&doc));
    assert_eq!(DRAWN_BOXES.get(), 1);
}

#[test]
fn color_glyph_art_is_measured_even_when_the_cached_box_fits() {
    use super::pdf::{DRAWN_BOXES, has_pasteboard_art};
    use vectorcraft_doc::{CharStyle, Document, Node, NodeKind, TextObject};
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, colour_bitmap_family, colour_bitmap_font, colr_family, colr_font};

    let db = vectorcraft_text::FontDb::global();
    for (family, font) in [(colr_family(false), colr_font(false)), (colour_bitmap_family(true), colour_bitmap_font(true))] {
        db.add_font(font.unwrap());
        let mut doc = Document::new(200.0, 100.0);
        let style = CharStyle { font_family: family.into(), size: 24.0, ..Default::default() };
        let mut t = TextObject::point(craft_geom::Point::new(40.0, 60.0), &COLOUR_CHAR.to_string(), style);
        let layout = vectorcraft_text::laid_out(&t);
        assert!(layout.glyphs.iter().any(|g| g.colour.is_some() || g.image.is_some()), "{family}");
        t.cached_bounds = Some(layout.bounds);
        let node = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(t)));
        doc.insert(doc.default_layer(), 0, node).unwrap();

        DRAWN_BOXES.set(0);
        assert!(!has_pasteboard_art(&doc), "{family}");
        assert_eq!(DRAWN_BOXES.get(), 1, "{family}");
    }
}

/// PDF, SVG, and EPS export visible artwork when the native attachment cannot be saved.
#[test]
fn oversized_editing_data_is_omitted_with_a_warning() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 28, "width": 40, "height": 32})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 220, "y": 28, "width": 25, "height": 32})).unwrap();

    let warning = format!("Editing data was left out: {}", vectorcraft_format::FormatError::TooMuchArt);
    for (format, params) in [
        ("pdf", json!({"format": "pdf", "preserveEditing": true})),
        ("svg", json!({"format": "svg", "preserveEditing": true})),
        ("eps", json!({"format": "eps", "editableEps": true, "previewFormat": "none", "thumbnails": false})),
        ("eps", json!({"format": "eps", "includeLinkedFiles": true, "previewFormat": "none", "thumbnails": false})),
    ] {
        let out = vectorcraft_format::with_save_node_budget(0, || s.execute("document.serialize", &params)).unwrap();
        assert!(out["warnings"].as_array().unwrap().iter().any(|w| w.as_str() == Some(warning.as_str())), "{format}: {}", out["warnings"]);
        let bytes = match format {
            "svg" => out["text"].as_str().unwrap().as_bytes().to_vec(),
            _ => b64(&out),
        };
        let opened = load::load_with(&format!("drawing.{format}"), &bytes, &LoadOptions::default()).unwrap();
        assert!(!opened.restored && !opened.editing_data && !opened.native_editable_eps, "{format}");
        assert!(opened.doc.art_bounds().is_some(), "{format}");
        match format {
            "pdf" => {
                assert!(vectorcraft_pdf::editing(&bytes).is_none());
                assert!(!vectorcraft_pdf::has_illustrator_data(&bytes, None));
            }
            "svg" => assert!(vectorcraft_svg::editing(std::str::from_utf8(&bytes).unwrap()).is_none()),
            _ => {
                let source = vectorcraft_doc::source::Source::Borrowed(&bytes);
                assert!(!vectorcraft_eps::EpsFile::open(source).unwrap().has_native().unwrap());
            }
        }
    }
}

/// Save is an error where Export leaves the editing data out: the file at the path stays as it was, and the
/// document has its unsaved changes.
#[test]
fn a_save_whose_editing_data_cannot_be_written_is_an_error() {
    let scratch = vectorcraft_testkit::TempDir::new("pdfedit");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 28, "width": 40, "height": 32})).unwrap();
    let why = vectorcraft_format::FormatError::TooMuchArt.to_string();
    for format in ["eps", "pdf", "svg", "svgz"] {
        let path = tmp(&scratch, &format!("drawing.{format}"));
        std::fs::write(&path, b"before").unwrap();
        let params = json!({"path": path, "preserveEditing": true});
        let error = vectorcraft_format::with_save_node_budget(0, || s.execute("document.save", &params)).unwrap_err();
        assert!(matches!(&error, EngineError::BadParams { msg, .. } if *msg == why), "{format}: {error}");
        assert_eq!(std::fs::read(&path).unwrap(), b"before", "{format}");
        assert!(s.doc().unwrap().is_dirty(), "{format}");
    }
    s.execute("document.save", &json!({"path": tmp(&scratch, "drawing.eps")})).unwrap();
    assert!(!s.doc().unwrap().is_dirty());
}

/// `pdf` with `from` replaced by `to` (the same length).
fn patched(pdf: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    assert_eq!(from.len(), to.len());
    let at = pdf.windows(from.len()).position(|w| w == from).unwrap_or_else(|| panic!("no {:?}", String::from_utf8_lossy(from)));
    let mut out = pdf.to_vec();
    out[at..at + to.len()].copy_from_slice(to);
    out
}

#[test]
fn an_editable_pdf_keeps_pasteboard_art_outside_its_page() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 28, "width": 40, "height": 32})).unwrap();
    let inside = s.doc().unwrap().doc.art_bounds().unwrap();
    let inside_pdf = b64(&s.execute("document.exportPdf", &json!({"preserveEditing": true})).unwrap());
    assert!(vectorcraft_pdf::editing(&inside_pdf).is_some());
    assert!(!vectorcraft_pdf::has_illustrator_data(&inside_pdf, None));
    s.execute("shape.rectangle", &json!({"x": 220, "y": 28, "width": 25, "height": 32})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let frame = doc.artboards[0].rect;
    let artwork = doc.art_bounds().unwrap();
    assert!(inside.x1 < frame.x1 && frame.x1 < artwork.x1);

    let pdf = b64(&s.execute("document.exportPdf", &json!({"preserveEditing": true})).unwrap());
    let editor = load::load_with("pasteboard.pdf", &pdf, &LoadOptions { native: false, ..Default::default() }).unwrap();
    assert!(editor.editing_data, "{:?}", editor.warnings);
    assert_eq!(editor.doc.artboards.len(), 1);
    assert_eq!(editor.doc.artboards[0].rect, frame);
    assert_eq!(editor.doc.art_bounds(), Some(artwork));
    let mut paths = 0;
    editor.doc.walk(|node| paths += usize::from(matches!(node.kind, vectorcraft_doc::NodeKind::Path { .. })));
    assert_eq!(paths, 2);

    let pages = vectorcraft_pdf::import(&pdf).unwrap();
    assert_eq!(pages.artboards.len(), 1);
    assert_eq!(pages.artboards[0].rect, frame);
    assert_eq!(pages.art_bounds(), Some(inside));

    let plain = b64(&s.execute("document.exportPdf", &json!({"preserveEditing": false})).unwrap());
    assert!(!vectorcraft_pdf::has_illustrator_data(&plain, None));
    assert!(vectorcraft_pdf::editing(&plain).is_none());

    assert_eq!(open(&mut s, "pasteboard.pdf", &pdf)["restored"], true);
    assert_eq!(s.doc().unwrap().doc.art_bounds(), Some(artwork));
}

/// A brushed line in a repeat or a symbol instance, near the top edge of the page: art that ends on the
/// page is not pasteboard art, and art that reaches past the edge is.
#[test]
fn a_repeat_and_an_instance_reach_the_pasteboard_where_their_brush_art_does() {
    use vectorcraft_doc::NodeKind;
    let cases = [("object.repeat.grid", json!({"rows": 1, "cols": 1})), ("symbol.new", json!({"name": "Nib"}))];
    // The 3 pt nib paints 1.5 pt on each side of the line.
    for ((command, params), (y, outside)) in cases.iter().flat_map(|case| [(case, (2.0, false)), (case, (0.5, true))]) {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let line = s.execute("shape.line", &json!({"x1": 50, "y1": y, "x2": 150, "y2": y})).unwrap()["id"].clone();
        s.execute("select.set", &json!({"ids": [line]})).unwrap();
        s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
        s.execute("stroke.set", &json!({"weight": 1})).unwrap();
        s.execute("brush.apply", &json!({"name": "3 pt. Round"})).unwrap();
        s.execute(command, params).unwrap();
        let doc = &s.doc().unwrap().doc;
        let made = doc.layers[0].children().unwrap()[0].as_ref();
        assert!(matches!(made.kind, NodeKind::Repeat(_) | NodeKind::SymbolInstance { .. }), "{command}");
        let room = vectorcraft_render::drawn_bounds(doc, made).unwrap();
        assert!(room.y0 < doc.artboards[0].rect.y0, "{command}: the room for a brush crosses the edge at {y}: {room:?}");
        assert_eq!(super::pdf::has_pasteboard_art(doc), outside, "{command}: a line at {y}");
    }
}

#[test]
fn an_editable_pdf_keeps_art_a_layer_effect_moves_to_the_pasteboard() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 28, "width": 40, "height": 32})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let frame = doc.artboards[0].rect;
    let layer = doc.layers[0].id;
    assert!(frame.contains_rect(doc.art_bounds().unwrap()));
    s.execute("effect.apply", &json!({"ids": [layer.0], "effect": "distort.transform", "params": {"moveH": 220}})).unwrap();

    let pdf = b64(&s.execute("document.exportPdf", &json!({"preserveEditing": true})).unwrap());
    let editor = load::load_with("moved.pdf", &pdf, &LoadOptions { native: false, ..Default::default() }).unwrap();
    assert!(editor.editing_data, "{:?}", editor.warnings);
    assert!(editor.doc.art_bounds().unwrap().x0 > frame.x1);
}

#[test]
fn an_editable_pdf_keeps_hidden_pasteboard_art_in_groups_and_layers() {
    for (grouped, hide_group) in [(true, false), (false, false), (true, true)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
        let inside = s.execute("shape.rectangle", &json!({"x": 20, "y": 28, "width": 40, "height": 32})).unwrap()["id"].clone();
        let outside = s.execute("shape.rectangle", &json!({"x": 220, "y": 28, "width": 25, "height": 32})).unwrap()["id"].clone();
        let layer = s.doc().unwrap().doc.layers[0].id;
        let hidden = if grouped {
            let group = s.execute("object.group", &json!({"ids": [inside, outside]})).unwrap()["id"].clone();
            if hide_group { group } else { outside }
        } else {
            s.execute("effect.apply", &json!({"ids": [layer.0], "effect": "blur.gaussian", "params": {"radius": 1}})).unwrap();
            outside
        };
        s.execute("object.setProps", &json!({"ids": [hidden], "visible": false})).unwrap();

        let pdf = b64(&s.execute("document.exportPdf", &json!({"preserveEditing": true})).unwrap());
        // The PDF page rasterizes the blur. Explicitly read the companion in that case
        // so the page comparison does not hide whether the stored path survived.
        let options = LoadOptions { native: false, trust_editing_data: !grouped, ..Default::default() };
        let editor = load::load_with("hidden.pdf", &pdf, &options).unwrap();
        assert!(editor.editing_data, "grouped={grouped}, hide_group={hide_group}: {:?}", editor.warnings);
        let frame = editor.doc.artboards[0].rect;
        let mut recovered = false;
        editor.doc.walk(|node| {
            if matches!(node.kind, vectorcraft_doc::NodeKind::Path { .. }) {
                recovered |= node.geometric_bounds().is_some_and(|bounds| bounds.x0 > frame.x1);
            }
        });
        assert!(recovered, "grouped={grouped}, hide_group={hide_group}");
    }
}

#[test]
fn an_unresolved_pdf_attachment_falls_back_to_the_pages_by_default() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 28, "width": 40, "height": 32})).unwrap();
    let inside = s.doc().unwrap().doc.art_bounds().unwrap();
    s.execute("shape.rectangle", &json!({"x": 220, "y": 28, "width": 25, "height": 32})).unwrap();
    let artwork = s.doc().unwrap().doc.art_bounds().unwrap();
    let pdf = b64(&s.execute("document.exportPdf", &json!({"preserveEditing": true})).unwrap());
    // Leave the file specification and its name readable, but remove its embedded-file entry.
    let damaged = patched(&pdf, b"/EF", b"/XX");
    let opened = vectorcraft_pdf::open_pdf(&damaged, None).unwrap();
    assert!(opened.has_editing_file() && opened.editing().is_none());

    let default = load::load_with("damaged.pdf", &damaged, &LoadOptions::default()).unwrap();
    assert_eq!(default.warnings.first().map(String::as_str), Some(load::EDITING_DAMAGED));
    assert!(!default.restored && !default.editing_data);
    assert_eq!(default.doc.art_bounds(), Some(inside));

    let editor = load::load_with("damaged.pdf", &damaged, &LoadOptions { native: false, ..Default::default() }).unwrap();
    assert!(editor.editing_data, "{:?}", editor.warnings);
    assert_eq!(editor.doc.art_bounds(), Some(artwork));
}

#[test]
fn pages_changed_elsewhere_open_as_artwork_with_a_warning() {
    let mut s = rich();
    s.execute("shape.rectangle", &json!({"x": 320, "y": 20, "width": 20, "height": 20})).unwrap();
    let pdf = b64(&s.execute("document.exportPdf", &json!({"compression": {"compressText": false}})).unwrap());
    assert!(vectorcraft_pdf::has_illustrator_data(&pdf, None));
    // Another app changes the artboard's height (300 × 200 pt).
    let edited = patched(&pdf, b"/MediaBox[0 0 300 200]", b"/MediaBox[0 0 300 201]");
    let r = open(&mut s, "edited.pdf", &edited);
    assert_eq!((&r["warnings"][0], &r["restored"]), (&json!(load::EDITING_STALE), &json!(false)), "{r}");
    assert!(s.doc().unwrap().doc.symbols.is_empty(), "plain import: no symbols");
    assert_eq!(s.doc().unwrap().doc.artboards[0].rect.height(), 201.0, "the edited page's crop");
    // Editing data that isn't a native document can't be read.
    let damaged = patched(&pdf, b"{\"format\":\"vectorcraft\"", b"{\"format\":\"vectorcrafX\"");
    let r = open(&mut s, "damaged.pdf", &damaged);
    assert_eq!(r["warnings"][0], load::EDITING_DAMAGED, "{r}");
}

/// `pdf` with its editing file's description rewritten by another app in UTF-16BE with a byte
/// order mark: "hash " and the hash it held, padded with spaces to its length.
fn utf16_described(pdf: &[u8]) -> Vec<u8> {
    // A `.ai` file's description says the active artboard before the hash.
    let from = b"(VectorCraft editing data; ";
    let at = pdf.windows(from.len()).position(|w| w == from).unwrap_or_else(|| panic!("no description"));
    let len = 1 + pdf[at..].iter().position(|b| *b == b')').unwrap();
    let hash = &pdf[at + len - 17..at + len - 1];
    let mut desc = b"(\xFE\xFF".to_vec();
    desc.extend(b"hash ".iter().chain(hash).flat_map(|&c| [0, c]));
    desc.push(b')');
    desc.resize(len, b' ');
    patched(pdf, &pdf[at..at + len], &desc)
}

#[test]
fn pages_changed_elsewhere_are_noticed_with_a_utf16_description() {
    let mut s = rich();
    let pdf = b64(&s.execute("document.exportPdf", &json!({"compression": {"compressText": false}})).unwrap());
    let ai = b64(&s.execute("document.export", &json!({"format": "ai", "compress": false})).unwrap());
    for (name, file) in [("edited.pdf", pdf), ("edited.ai", ai)] {
        let r = open(&mut s, name, &utf16_described(&file));
        assert_eq!((&r["warnings"], &r["restored"]), (&json!([]), &json!(true)), "{name}: the same pages: {r}");
        let edited = patched(&file, b"/MediaBox[0 0 300 200]", b"/MediaBox[0 0 300 201]");
        let r = open(&mut s, name, &utf16_described(&edited));
        assert_eq!((&r["warnings"][0], &r["restored"]), (&json!(load::EDITING_STALE), &json!(false)), "{name}: {r}");
    }
}

/// A page that a PDF 1.3 file can't hold (a side past 32,767 pt that isn't a whole number of
/// points) fails the export before the thumbnails, the editing data and the flattening: the editing data is never asked for, and the flattener options, which the
/// flattening would refuse, are never read.
#[test]
fn a_page_too_long_for_pdf_1_3_fails_before_the_flattening() {
    let doc = vectorcraft_doc::Document::new(40_000.5, 300.0);
    let p = json!({"compatibility": "1.3", "thumbnails": true, "preserveEditing": true, "flattener": {"balance": 500}});
    let asked = std::cell::Cell::new(false);
    let native = || {
        asked.set(true);
        Ok(vec![])
    };
    let e = super::pdf::encode_carrying("document.exportPdf", &doc, &p, native, || Ok(None)).unwrap_err();
    assert!(
        e.to_string().contains("PDF 1.3 files hold real numbers up to 32,767, and the page of artboard 1, 40001 pt long, needs larger ones"),
        "{e}"
    );
    assert!(!asked.get(), "the editing data is not made");
}

/// Two artboards, a visible 30 × 20 pt rectangle outside them at (180, 100) and a hidden one.
fn art_outside_the_artboards() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 80, "artboards": 2})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 180, "y": 100, "width": 30, "height": 20})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 1000, "y": 1000, "width": 50, "height": 40})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    s
}

/// Whether the `.ai` file `bytes` carries the editing copy of its art for other apps.
fn carries_private_data(bytes: &[u8]) -> bool {
    let opts = LoadOptions { native: false, ..Default::default() };
    load::load_with("a.ai", bytes, &opts).unwrap().editing_data
}

#[test]
fn an_ai_of_the_arts_bounds_carries_no_editing_data() {
    let mut s = art_outside_the_artboards();
    let before = comparable(&s.doc().unwrap().doc);
    let left_out = |v: &Value| v["warnings"].as_array().unwrap().iter().any(|w| w == super::save::AI_EDITING_NEEDS_THE_ARTBOARDS);
    let scratch = vectorcraft_testkit::TempDir::new("pdfedit");
    let path = tmp(&scratch, "art-bounds.ai");
    for extra in [json!({}), json!({"range": "2"}), json!({"editingData": false}), json!({"path": path})] {
        let mut params = json!({"format": "ai", "useArtboards": false});
        params.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let r = s.execute("document.export", &params).unwrap();
        let bytes = if params.get("path").is_some() { std::fs::read(&path).unwrap() } else { b64(&r) };
        // One page, the visible art's bounds, whatever range names.
        let pages = vectorcraft_pdf::import(&bytes).unwrap();
        assert_eq!(pages.artboards.len(), 1, "{params}");
        assert_eq!((pages.artboards[0].rect.width(), pages.artboards[0].rect.height()), (30.0, 20.0), "{params}");
        assert!(vectorcraft_pdf::editing(&bytes).is_none(), "{params}");
        assert!(!carries_private_data(&bytes), "{params}");
        assert!(left_out(&r), "{params}: {r}");
        assert_eq!(comparable(&s.doc().unwrap().doc), before);
    }
    // The artboards keep both editing copies, without the warning.
    for params in [json!({"format": "ai"}), json!({"format": "ai", "useArtboards": true})] {
        let r = s.execute("document.export", &params).unwrap();
        let bytes = b64(&r);
        let editing = vectorcraft_pdf::editing(&bytes).expect("editing data");
        assert_eq!(vectorcraft_format::load(&editing.data).unwrap().artboards.len(), 2, "{params}");
        assert!(carries_private_data(&bytes), "{params}");
        assert!(!left_out(&r), "{params}: {r}");
    }
    assert!(s.execute("document.export", &json!({"format": "ai", "useArtboards": "yes"})).is_err());
}

#[test]
fn an_ai_of_the_arts_bounds_without_pdf_is_refused() {
    let mut s = art_outside_the_artboards();
    let before = comparable(&s.doc().unwrap().doc);
    for extra in [json!({}), json!({"editingData": false}), json!({"editingData": true})] {
        for command in ["document.export", "document.serialize"] {
            let mut params = json!({"format": "ai", "useArtboards": false, "pdfCompatible": false});
            params.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            let e = s.execute(command, &params).unwrap_err().to_string();
            assert!(e.contains(super::save::ART_PAGE_NEEDS_PDF), "{command} {params}: {e}");
            assert_eq!(comparable(&s.doc().unwrap().doc), before);
        }
    }
    // A document with no visible art is still refused for that.
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
    let e = s.execute("document.export", &json!({"format": "ai", "useArtboards": false})).unwrap_err().to_string();
    assert!(e.contains("no visible art"), "{e}");
}

/// The layers of `doc` as their names and the kinds and bounds of what they hold, rounded.
fn outline(doc: &vectorcraft_doc::Document) -> Vec<String> {
    fn walk(nodes: &[std::sync::Arc<vectorcraft_doc::Node>], depth: usize, out: &mut Vec<String>) {
        for n in nodes {
            let b = n.visual_bounds().map(|b| [b.x0, b.y0, b.x1, b.y1].map(|v| v.round() as i64));
            let kind = match &n.kind {
                vectorcraft_doc::NodeKind::Layer { .. } => "layer",
                vectorcraft_doc::NodeKind::Group { .. } => "group",
                vectorcraft_doc::NodeKind::Path { .. } => "path",
                _ => "other",
            };
            out.push(format!("{depth} {kind} {:?} {} {b:?}", n.name, n.visible));
            walk(n.children().map(Vec::as_slice).unwrap_or_default(), depth + 1, out);
        }
    }
    let mut out = vec![];
    walk(&doc.layers, 0, &mut out);
    out
}

/// A `.ai` also carries the editing copy of its art that other apps read: opened without the
/// VectorCraft document it carries, it gives back the same layers, groups and paths, its page
/// matching them. `editingData: false` leaves the copy out.
#[test]
fn ai_files_carry_an_editing_copy_for_other_apps() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 30})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 60, "y": 10, "width": 50, "height": 30})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("layer.new", &json!({"name": "Top"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 120, "y": 50, "width": 60, "height": 40})).unwrap();
    let before = outline(&s.doc().unwrap().doc);
    let bytes = b64(&s.execute("document.export", &json!({"format": "ai"})).unwrap());
    let private = vectorcraft_pdf::illustrator_data(&bytes, None).expect("the editing copy for other apps");
    assert!(private.starts_with(b"%AI24_ZStandard_Data"));
    let opts = LoadOptions { native: false, ..Default::default() };
    let l = load::load_with("art.ai", &bytes, &opts).unwrap();
    assert!(l.editing_data && !l.restored);
    assert!(!l.warnings.iter().any(|w| w.contains("editing data")), "{:?}", l.warnings);
    assert_eq!(outline(&l.doc), before);
    let r = s.execute("document.export", &json!({"format": "ai", "editingData": false})).unwrap();
    assert_eq!(vectorcraft_pdf::illustrator_data(&b64(&r), None), None);
    assert!(s.execute("document.export", &json!({"format": "ai", "editingData": "no"})).is_err());
}

/// The size in bytes of the ICC profile that the editing copy for other apps of the file `bytes`
/// carries, if any.
fn editing_copy_profile(bytes: &[u8]) -> Option<usize> {
    let private = vectorcraft_pdf::illustrator_data(bytes, None).expect("the editing copy for other apps");
    let program = vectorcraft_eps::decode_ai_private(private.as_slice()).unwrap();
    let program = String::from_utf8_lossy(&program);
    let (before, _) = program.split_once(" /Int (AI12 Document Profile Size)")?;
    assert!(before.contains("(AI12 Document Profile Data)"));
    Some(before.rsplit("%_").next().unwrap().parse().unwrap())
}

/// Saving a `.ai` file with `embedProfiles` on writes the profile assigned for the document's color
/// mode into the editing copy for other apps, which still reads back, and off leaves it out.
#[test]
fn embed_profiles_reaches_the_editing_copy_for_other_apps() {
    // An assigned profile becomes the process-wide active one: assign it in a separate test process.
    if !crate::tests::in_own_process("cmd::fileio::tests_pdfedit::embed_profiles_reaches_the_editing_copy_for_other_apps") {
        return;
    }
    use vectorcraft_color::cms;
    let scratch = vectorcraft_testkit::TempDir::new("pdfedit");
    for (mode, name) in [("rgb", cms::DISPLAY_P3), ("cmyk", cms::GENERIC_CMYK)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100, "colorMode": mode})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 40, "height": 30})).unwrap();
        s.execute("edit.assignProfile", &json!({mode: name})).unwrap();
        let before = outline(&s.doc().unwrap().doc);
        let size = Some(cms::icc_bytes(name).unwrap().len());
        let path = tmp(&scratch, &format!("{mode}.ai"));
        for (options, want) in [
            (json!({"embedProfiles": true}), size),
            (json!({"embedProfiles": false}), None),
            (json!({"embedProfiles": true, "aiVersion": "14"}), size),
            (json!({"embedProfiles": false, "aiVersion": "14"}), None),
            (json!({"embedProfiles": true, "pdfCompatible": false}), size),
        ] {
            let mut p = options.clone();
            p["path"] = json!(path);
            s.execute("document.save", &p).unwrap();
            let bytes = std::fs::read(&path).unwrap();
            assert_eq!(editing_copy_profile(&bytes), want, "{mode} {options}");
            let copy = editing_copy(&bytes);
            assert_eq!(outline(&copy), before, "{mode} {options}");
            // The copy opens tagged with the profile it holds. One without a CMYK profile takes the
            // PDF part's.
            if mode == "rgb" {
                assert_eq!(copy.color_profiles.rgb.as_deref(), want.map(|_| name), "{options}");
            } else if want.is_some() {
                assert_eq!(copy.color_profiles.cmyk.as_deref(), Some(name), "{options}");
            }
        }
        let exported = s.execute("document.export", &json!({"format": "ai"})).unwrap();
        assert_eq!(editing_copy_profile(&b64(&exported)), size, "{mode}: on by default");
        // No profile assigned: the working space isn't written as one.
        s.execute("edit.assignProfile", &json!({mode: null})).unwrap();
        let untagged = s.execute("document.export", &json!({"format": "ai"})).unwrap();
        assert_eq!(editing_copy_profile(&b64(&untagged)), None, "{mode}");
        s.execute("edit.assignProfile", &json!({mode: name})).unwrap();
        // Art outside the artboard gives a PDF an editing copy too.
        s.execute("shape.rectangle", &json!({"x": 220, "y": 20, "width": 40, "height": 30})).unwrap();
        let pdf = s.execute("document.exportPdf", &json!({"preserveEditing": true})).unwrap();
        assert_eq!(editing_copy_profile(&b64(&pdf)), None, "{mode}: a PDF has output.profiles");
    }
}

/// The editing copy's colors are in the saved document's own spaces, whichever document is in front
/// while it is written.
#[test]
fn the_editing_copy_converts_colors_in_the_documents_own_spaces() {
    use vectorcraft_color::{Color, Paint, cms};
    let mut doc = vectorcraft_doc::Document::new(200.0, 100.0);
    doc.color_profiles.rgb = Some(cms::DISPLAY_P3.into());
    // Lab is written as RGB numbers.
    let paint = Paint::solid(Color::lab(60.0, 40.0, 20.0));
    doc.swatches.push(vectorcraft_color::Swatch { name: "Lab".into(), paint, global: false, spot: false });
    let written = |front: &str| {
        cms::with_active(cms::for_document(Some(front), None), || {
            let (data, _) = super::pdf::editor_data("test", &doc, vectorcraft_eps::AiVersion::Current, true).unwrap();
            let program = String::from_utf8_lossy(&vectorcraft_eps::decode_ai_private(data.data.as_slice()).unwrap()).into_owned();
            // From the palette on: the header has the time of writing.
            program.split_once("%AI5_BeginPalette").expect("a palette").1.to_string()
        })
    };
    assert_eq!(written(cms::WIDE_GAMUT_RGB), written(cms::DISPLAY_P3));
}

/// A `.ai` whose editing copy for other apps differs from the VectorCraft document it carries (the
/// copy leaves the live effect out) opens in VectorCraft from the VectorCraft document.
#[test]
fn an_ai_file_opens_from_its_vectorcraft_document_when_the_editing_copy_differs() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 30})).unwrap()["id"].as_u64().unwrap();
    // The copy has no setting for a blur in linear light.
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "params": {"linear": true}, "ids": [id]})).unwrap();
    let r = s.execute("document.export", &json!({"format": "ai"})).unwrap();
    assert!(r["warnings"].to_string().contains("live effects"), "{r}");
    let bytes = b64(&r);
    let effects = |doc: &vectorcraft_doc::Document| {
        let mut out = vec![];
        doc.walk(|n| {
            if matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. }) {
                out.push(n.appearance.effects.len());
            }
        });
        out
    };
    let copy = load::load_with("art.ai", &bytes, &LoadOptions { native: false, trust_editing_data: true, ..Default::default() }).unwrap();
    assert!(copy.editing_data && !copy.restored);
    assert_eq!(effects(&copy.doc), [0]);
    let opened = load::load_with("art.ai", &bytes, &LoadOptions::default()).unwrap();
    assert!(opened.restored);
    assert_eq!(effects(&opened.doc), [1]);
}

/// The layers, groups, compound paths and paths of `doc` with their names, visibility, geometric
/// bounds (rounded), transparency, clipping and opacity masks, one line each; a mask's art after
/// its object.
fn see_through_outline(doc: &vectorcraft_doc::Document) -> Vec<String> {
    use vectorcraft_doc::NodeKind;
    fn walk(nodes: &[std::sync::Arc<vectorcraft_doc::Node>], depth: usize, out: &mut Vec<String>) {
        for n in nodes {
            let kind = match &n.kind {
                NodeKind::Layer { clip, .. } => format!("layer clip={clip}"),
                NodeKind::Group { clip, .. } => format!("group clip={clip}"),
                NodeKind::Compound { .. } => "compound".into(),
                NodeKind::Path { clipping, .. } => format!("path clipping={clipping}"),
                _ => "other".into(),
            };
            let b = n.geometric_bounds().map(|b| [b.x0, b.y0, b.x1, b.y1].map(|v| v.round() as i64));
            let mask = n.extras().mask.clone();
            out.push(format!(
                "{depth} {kind} {:?} {} {b:?} {} {:?} isolate={} {:?} shape={} mask={:?}",
                n.name,
                n.visible,
                (n.opacity * 100.0).round(),
                n.blend,
                n.isolate,
                n.knockout,
                n.knockout_shape,
                mask.as_ref().map(|m| (m.clip, m.invert, m.disabled, m.linked))
            ));
            if let Some(m) = mask {
                walk(std::slice::from_ref(&m.art), depth + 1, out);
            }
            walk(n.children().map(Vec::as_slice).unwrap_or_default(), depth + 1, out);
        }
    }
    let mut out = vec![];
    walk(&doc.layers, 0, &mut out);
    out
}

/// A document of two artboards (the art on the first) with a compound path at 70% in Screen, a
/// clipping group at 50% in Multiply, a named group (isolated, knockout on, knockout shape) and a
/// square with an opacity mask that doesn't clip on layer `Layer 1`, and layer `Cut` (40%,
/// clipping) holding two squares.
fn see_through_session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200, "artboards": 2})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let id = |v: serde_json::Value| v["id"].as_u64().unwrap();
    let rect = |s: &mut Session, x: f64, y: f64, w: f64, h: f64| {
        id(s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap())
    };
    // A compound path at 70% in Screen.
    let (a, b) = (rect(&mut s, 10.0, 10.0, 40.0, 40.0), rect(&mut s, 20.0, 20.0, 20.0, 20.0));
    s.execute("select.set", &json!({"ids": [a, b]})).unwrap();
    s.execute("object.compoundPath.make", &json!({})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 70, "blend": "Screen"})).unwrap();
    // A clipping group at 50% in Multiply.
    let (art, clip) = (rect(&mut s, 60.0, 10.0, 60.0, 40.0), rect(&mut s, 70.0, 20.0, 30.0, 20.0));
    s.execute("select.set", &json!({"ids": [art, clip]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50, "blend": "Multiply"})).unwrap();
    // A named group, isolated, knockout on, whose opacity defines the knockout shape.
    let (a, b) = (rect(&mut s, 60.0, 60.0, 30.0, 30.0), rect(&mut s, 75.0, 75.0, 30.0, 30.0));
    let g = id(s.execute("object.group", &json!({"ids": [a, b]})).unwrap());
    s.execute("object.setProps", &json!({"ids": [g], "name": "Knock", "opacity": 80, "isolate": true, "knockout": "on", "knockoutShape": true}))
        .unwrap();
    // A square with an opacity mask that doesn't clip.
    let masked = rect(&mut s, 130.0, 10.0, 40.0, 40.0);
    s.execute("paint.setFill", &json!({"color": "#808080"})).unwrap();
    let mask = rect(&mut s, 140.0, 20.0, 20.0, 20.0);
    s.execute("select.set", &json!({"ids": [masked, mask]})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({"clip": false})).unwrap();
    // A clipping layer at 40%.
    let cut = id(s.execute("layer.new", &json!({"name": "Cut"})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    rect(&mut s, 10.0, 100.0, 80.0, 60.0);
    rect(&mut s, 30.0, 110.0, 40.0, 40.0);
    s.execute("layer.clippingMask.toggle", &json!({})).unwrap();
    s.execute("object.setProps", &json!({"ids": [cut], "opacity": 40})).unwrap();
    s
}

/// The editing copy of `bytes` read alone, checked against its page.
fn editing_copy(bytes: &[u8]) -> vectorcraft_doc::Document {
    let l = load::load_with("art.ai", bytes, &LoadOptions { native: false, ..Default::default() }).unwrap();
    assert!(l.editing_data && !l.restored, "{:?}", l.warnings);
    assert!(!l.warnings.iter().any(|w| w.contains("editing data")), "{:?}", l.warnings);
    l.doc
}

/// Transparency, a compound path, a clipping group, an opacity mask and a clipping layer come back
/// from the editing copy for other apps alone, its page matching it, with every save option that
/// writes the copy; the version 7 `.ai` keeps the compound path and the clipping group.
#[test]
fn transparency_clipping_and_opacity_masks_come_back_from_the_editing_copy() {
    let scratch = vectorcraft_testkit::TempDir::new("pdfedit");
    let mut s = see_through_session();
    let before = (*s.doc().unwrap().doc).clone();
    // The mask's art is one path, and it reads back as that path.
    let mut arts = vec![];
    before.walk(|n| arts.extend(n.extras().mask.as_ref().map(|m| matches!(m.art.kind, vectorcraft_doc::NodeKind::Path { .. }))));
    assert_eq!(arts, [true]);
    // The editing copy keeps each clipping path first, as files do (opening it puts it on top).
    let want = {
        let mut first = before.clone();
        first.put_clipping_paths(vectorcraft_doc::ClippingPathAt::First);
        see_through_outline(&first)
    };
    for opts in [json!({"format": "ai"}), json!({"format": "ai", "compress": false}), json!({"format": "ai", "pdfCompatible": true})] {
        let bytes = b64(&s.execute("document.export", &opts).unwrap());
        assert_eq!(see_through_outline(&editing_copy(&bytes)), want, "{opts}");
    }
    // Each artboard in a file of its own: the first holds all the art.
    let path = tmp(&scratch, "see-through.ai");
    let r = s.execute("document.save", &json!({"path": path, "separateArtboards": true})).unwrap();
    let files: Vec<String> = r["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap().to_string()).collect();
    assert_eq!(files.len(), 3, "{r}");
    for f in &files {
        let copy = editing_copy(&std::fs::read(f).unwrap());
        if f.ends_with("-2.ai") {
            assert_eq!(copy.layers.len(), 2, "{f}");
            assert!(copy.layers.iter().all(|l| l.children().is_none_or(Vec::is_empty)), "{f} {:#?}", see_through_outline(&copy));
        } else {
            assert_eq!(see_through_outline(&copy), want, "{f}");
        }
    }
    // Version 7 has no transparency; it keeps the compound path and the clipping group.
    let r = s.execute("document.export", &json!({"format": "ai", "aiVersion": 7})).unwrap();
    let legacy = load::load_with("art.ai", &b64(&r), &LoadOptions::default()).unwrap();
    let kinds = see_through_outline(&legacy.doc);
    assert!(kinds.iter().any(|l| l.contains(" compound ")) && kinds.iter().any(|l| l.contains("group clip=true")), "{kinds:#?}");
}

/// The paths and compound paths of `doc`'s art and of its patterns' tiles with their geometric
/// bounds (rounded) and fills and strokes, one line each, then its gradient and pattern swatches: a
/// gradient by its kind, its swatch link (`-` when it names no gradient swatch of `doc`), its stops
/// (place, color, opacity, midpoint, swatch link and tint) and the gradient's place at the corners and
/// center of the paint's bounds (rounded to hundredths); a pattern by its name and placement.
fn paint_outline(doc: &vectorcraft_doc::Document) -> Vec<String> {
    use std::sync::Arc;
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{AppearanceItem, Node, NodeKind};
    let link = |name: &Option<String>| match name.as_deref().and_then(|n| doc.swatch(n)) {
        Some(sw) if matches!(sw.paint, Paint::Gradient(_)) => sw.name.clone(),
        _ => "-".into(),
    };
    let drawn = |p: &Paint, b: craft_geom::Rect| match p {
        Paint::Gradient(g) => {
            let geom = g.resolve(b);
            let at: Vec<f64> = [(b.x0, b.y0), (b.x1, b.y0), (b.x0, b.y1), (b.x1, b.y1), (b.center().x, b.center().y)]
                .map(|(x, y)| (geom.param_at(g.gradient.kind, (x, y).into()) * 100.0).round() / 100.0)
                .to_vec();
            let stops: Vec<String> = g
                .gradient
                .stops
                .iter()
                .map(|s| {
                    let rgb = s.color.to_rgb().map(|v| (v * 100.0).round());
                    format!("{:.3} {rgb:?} {:.2} mid {:.2} {:?} {:.2}", s.offset, s.opacity, s.midpoint, s.swatch, s.tint)
                })
                .collect();
            format!("{:?} link {} {stops:?} {at:?}", g.gradient.kind, link(&g.swatch))
        }
        Paint::Pattern { pattern, xf } => format!("pattern {pattern} {:?}", xf.as_coeffs().map(|v| (v * 1000.0).round() / 1000.0)),
        Paint::Solid { color, .. } => format!("{:?}", color.to_rgb().map(|v| (v * 100.0).round())),
        Paint::None => "none".into(),
    };
    // A compound path's paint is its own: its members' paint isn't drawn (Release gives them the
    // compound path's), so a compound path's line lists only its members' bounds.
    fn walk(nodes: &[Arc<Node>], f: &mut dyn FnMut(&Node)) {
        for n in nodes {
            f(n);
            if !matches!(n.kind, NodeKind::Compound { .. }) {
                walk(n.children().map(Vec::as_slice).unwrap_or_default(), f);
            }
        }
    }
    let bounds = |n: &Node| n.geometric_bounds().map(|b| [b.x0, b.y0, b.x1, b.y1].map(|v| v.round() as i64));
    let lines = |nodes: &[Arc<Node>]| {
        let mut lines = vec![];
        walk(nodes, &mut |n| {
            if !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
                return;
            }
            let Some(b) = n.geometric_bounds() else { return };
            let kind = match n.children() {
                Some(members) => format!("compound of {:?}", members.iter().map(|m| bounds(m)).collect::<Vec<_>>()),
                None => "path".into(),
            };
            let mut line = format!("{kind} {:?}", [b.x0, b.y0, b.x1, b.y1].map(|v| v.round() as i64));
            for it in n.appearance.items.iter().filter(|i| !i.paint().is_none()) {
                line += &match it {
                    AppearanceItem::Fill(f) => format!(" fill {}", drawn(&f.paint, b)),
                    AppearanceItem::Stroke(st) => format!(" stroke {} {}", st.width, drawn(&st.paint, st.paint_bounds(b))),
                };
            }
            lines.push(line);
        });
        lines
    };
    let mut out = lines(&doc.layers);
    for p in doc.patterns.iter() {
        out.push(format!("pattern {} tile {:?}", p.name, [p.tile.x0, p.tile.y0, p.tile.x1, p.tile.y1]));
        out.extend(lines(&p.art));
    }
    for sw in doc.swatches_iter() {
        match &sw.paint {
            // A gradient swatch reads back linked to itself.
            Paint::Gradient(g) => {
                let own = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(g.gradient.clone())));
                out.push(format!("swatch {} {}", sw.name, drawn(&own, craft_geom::Rect::ZERO)));
            }
            Paint::Pattern { pattern, .. } => out.push(format!("swatch {} pattern {pattern}", sw.name)),
            _ => {}
        }
    }
    out
}

/// The images of `doc`'s art, one line each: its pixel size, where its corners land (rounded to
/// hundredths), its link's path and relative path, and its pixels (RGBA).
fn image_outline(doc: &vectorcraft_doc::Document) -> Vec<String> {
    use vectorcraft_doc::NodeKind;
    let mut out = vec![];
    doc.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            let r = craft_geom::Rect::new(0.0, 0.0, f64::from(im.width), f64::from(im.height));
            let corners = [(r.x0, r.y0), (r.x1, r.y0), (r.x0, r.y1)].map(|(x, y)| {
                let p = im.xf * craft_geom::Point::new(x, y);
                ((p.x * 100.0).round() / 100.0, (p.y * 100.0).round() / 100.0)
            });
            let link = im.link.as_ref().map(|l| (l.path.clone(), l.relative.clone()));
            let pixels = doc
                .image_blob(im)
                .and_then(|b| {
                    craft_image_codecs::decode(&b.bytes)
                        .map(|__cimg| {
                            let (__w, __h) = __cimg.dimensions();
                            match (__cimg.layout(), __cimg.sample_type()) {
                                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                                }
                                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                                }
                                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                                }
                                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
                            }
                        })
                        .ok()
                })
                .map(|i| i.to_rgba8().into_raw());
            out.push(format!("{}x{} {corners:?} {link:?} {pixels:?}", im.width, im.height));
        }
    });
    out
}

/// An embedded image (RGBA, part of it see-through, turned) and a linked one come back from the
/// editing copy for other apps alone, pixel for pixel, with every save option that writes the copy;
/// the linked image keeps its path and its path relative to the document's folder.
#[test]
fn images_come_back_from_the_editing_copy() {
    let scratch = vectorcraft_testkit::TempDir::new("pdfedit");
    let dir = tmp(&scratch, "ai-images");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(format!("{dir}/art")).unwrap();
    let png = |w: u32, h: u32, f: &dyn Fn(u32, u32) -> [u8; 4]| {
        let mut out = vec![];
        {
            let __dyn: image::DynamicImage = (image::RgbaImage::from_fn(w, h, |x, y| image::Rgba(f(x, y)))).into();
            let (__w, __h) = (__dyn.width(), __dyn.height());
            let (__layout, __sample, __raw) = match __dyn {
                image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
                image::DynamicImage::ImageLuma16(b) => (
                    craft_image_codecs::ChannelLayout::Gray,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageLumaA16(b) => (
                    craft_image_codecs::ChannelLayout::GrayA,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgb16(b) => (
                    craft_image_codecs::ChannelLayout::Rgb,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                image::DynamicImage::ImageRgba16(b) => (
                    craft_image_codecs::ChannelLayout::Rgba,
                    craft_image_codecs::SampleType::U16,
                    b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
                ),
                other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
            };
            let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
            craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
                .map(|__b| out.extend_from_slice(&__b))
        }
        .unwrap();
        out
    };
    let linked = format!("{dir}/art/linked.png");
    std::fs::write(&linked, png(5, 4, &|x, y| [(x * 50) as u8, (y * 60) as u8, 90, 255])).unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let data = vectorcraft_format::base64_encode(&png(6, 3, &|x, y| [200, (x * 40) as u8, (y * 80) as u8, if x < 2 { 100 } else { 255 }]));
    s.execute("file.place", &json!({"name": "embedded.png", "dataBase64": data})).unwrap();
    // The placed image is selected.
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    s.execute("file.place", &json!({"path": linked, "link": true})).unwrap();
    let path = format!("{dir}/images.ai");
    s.execute("document.save", &json!({"path": path})).unwrap();
    let before = image_outline(&s.doc().unwrap().doc);
    assert_eq!(before.len(), 2, "{before:#?}");
    assert!(before[1].contains("art/linked.png"), "{before:#?}");
    for opts in [
        json!({"format": "ai"}),
        json!({"format": "ai", "compress": false}),
        json!({"format": "ai", "embedProfiles": false}),
        json!({"format": "ai", "includeLinked": true}),
        json!({"format": "ai", "range": "all"}),
        json!({"format": "ai", "pdfCompatible": false}),
    ] {
        let r = s.execute("document.export", &opts).unwrap();
        assert!(!r["warnings"].to_string().contains("image"), "{r}");
        let copy = load::load_with(&path, &b64(&r), &LoadOptions { native: false, ..Default::default() }).unwrap();
        assert!(copy.editing_data && !copy.restored, "{opts} {:?}", copy.warnings);
        assert!(!copy.warnings.iter().any(|w| w.contains("editing data")), "{opts} {:?}", copy.warnings);
        assert_eq!(image_outline(&copy.doc), before, "{opts}");
    }
}

/// The type of `doc`'s art, one line each: its kind, point type's matrix or area type's frame on the
/// document (rounded to hundredths), its characters, and each run's font, size and fill.
fn type_outline(doc: &vectorcraft_doc::Document) -> Vec<String> {
    use vectorcraft_doc::{NodeKind, TextKind};
    let mut out = vec![];
    let round = |v: f64| (v * 100.0).round() / 100.0 + 0.0;
    doc.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            let (kind, xf) = match &t.kind {
                TextKind::Point => ("point", t.xf.as_coeffs().map(round).to_vec()),
                TextKind::Area { frame } => {
                    let b = frame.transformed(t.xf).bounds().unwrap();
                    ("area", vec![round(b.x0), round(b.y0), round(b.x1), round(b.y1)])
                }
                TextKind::OnPath { .. } => ("path", vec![]),
            };
            let runs: Vec<String> = t
                .runs
                .iter()
                .map(|r| format!("{:?} {} {} {} {:?}", r.text, r.style.font_family, r.style.font_style, round(r.style.size), r.style.fill))
                .collect();
            out.push(format!("{kind} {xf:?} {runs:?}"));
        }
    });
    out
}

/// Point type of two paragraphs, turned point type and area type come back from the editing copy
/// for other apps alone as type, with every save option that writes the copy.
#[test]
fn type_comes_back_from_the_editing_copy() {
    let scratch = vectorcraft_testkit::TempDir::new("pdfedit");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    s.execute("text.create", &json!({"x": 20, "y": 40, "text": "Hello\nWorld", "size": 24})).unwrap();
    s.execute("text.create", &json!({"x": 150, "y": 100, "text": "Turned"})).unwrap();
    // The new type is selected.
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    s.execute("text.create", &json!({"x": 20, "y": 120, "text": "Area type in a frame", "area": {"width": 120, "height": 60}})).unwrap();
    let path = tmp(&scratch, "type.ai");
    s.execute("document.save", &json!({"path": path})).unwrap();
    let before = type_outline(&s.doc().unwrap().doc);
    assert_eq!(before.len(), 3, "{before:#?}");
    for opts in [
        json!({"format": "ai"}),
        json!({"format": "ai", "compress": false}),
        json!({"format": "ai", "embedProfiles": false}),
        json!({"format": "ai", "includeLinked": true}),
        json!({"format": "ai", "range": "all"}),
        json!({"format": "ai", "pdfCompatible": false}),
    ] {
        let r = s.execute("document.export", &opts).unwrap();
        assert!(!r["warnings"].to_string().contains("type"), "{opts} {}", r["warnings"]);
        let copy = load::load_with(&path, &b64(&r), &LoadOptions { native: false, ..Default::default() }).unwrap();
        assert!(copy.editing_data && !copy.restored, "{opts} {:?}", copy.warnings);
        assert!(!copy.warnings.iter().any(|w| w.contains("editing data")), "{opts} {:?}", copy.warnings);
        assert_eq!(type_outline(&copy.doc), before, "{opts}");
    }
}

/// A document of two artboards (the art on the first): a rectangle filled with a linear gradient of
/// three stops placed across part of it, an ellipse filled with an elliptical radial gradient whose
/// focal point is off its center, a rectangle stroked with a gradient, rectangles filled and
/// stroked with the pattern `Dots`, one of them turned, an even-odd compound path filled with a
/// gradient of a gray, a CMYK color and the spot color `Ink` at 70%, and the gradient swatch `Dawn`.
fn gradient_session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200, "artboards": 2})).unwrap();
    let id = |v: serde_json::Value| v["id"].as_u64().unwrap();
    let rect = |s: &mut Session, x: f64, y: f64, w: f64, h: f64| {
        id(s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap())
    };
    // Smooth midpoints, as the copy draws them: Straight ones would be stops in it.
    let three = json!({"kind": "linear", "midpoints": "smooth", "stops": [
        {"offset": 0, "color": "#ff0000", "midpoint": 0.3},
        {"offset": 0.4, "color": "#00ff00", "opacity": 0.5},
        {"offset": 1, "color": "#0000ff"}
    ], "start": [20, 40], "end": [60, 17]});
    let a = rect(&mut s, 10.0, 10.0, 80.0, 40.0);
    s.execute("paint.setFill", &json!({"ids": [a], "gradient": three})).unwrap();
    let e = id(s.execute("shape.ellipse", &json!({"x": 100, "y": 10, "width": 80, "height": 40})).unwrap());
    let glow = json!({"kind": "radial", "stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#1a33cc"}],
        "start": [140, 30], "end": [180, 30], "aspect": 50, "focal": [150, 25]});
    s.execute("paint.setFill", &json!({"ids": [e], "gradient": glow})).unwrap();
    let c = rect(&mut s, 190.0, 10.0, 90.0, 40.0);
    let two = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#ffff00"}, {"offset": 1, "color": "#000000"}]});
    s.execute("paint.setStroke", &json!({"ids": [c], "gradient": two})).unwrap();
    let tile = rect(&mut s, 0.0, 0.0, 10.0, 10.0);
    s.execute("paint.setFill", &json!({"ids": [tile], "color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [tile], "none": true})).unwrap();
    s.execute("object.pattern.make", &json!({"ids": [tile], "name": "Dots", "edit": false})).unwrap();
    let p = rect(&mut s, 10.0, 70.0, 80.0, 40.0);
    s.execute("paint.setFill", &json!({"ids": [p], "swatch": "Dots"})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [p], "swatch": "Dots"})).unwrap();
    let turned = rect(&mut s, 100.0, 70.0, 80.0, 40.0);
    s.execute("paint.setFill", &json!({"ids": [turned], "swatch": "Dots"})).unwrap();
    // Turned 30° and scaled to half about (140, 90).
    let (c, k) = (30f64.to_radians().cos() * 0.5, 30f64.to_radians().sin() * 0.5);
    let m = [c, k, -k, c, 140.0 - 140.0 * c + 90.0 * k, 90.0 - 140.0 * k - 90.0 * c];
    s.execute("pattern.transform", &json!({"ids": [turned], "matrix": m})).unwrap();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#ff9900", "spot": true})).unwrap();
    let outer = rect(&mut s, 190.0, 70.0, 90.0, 40.0);
    let hole = rect(&mut s, 210.0, 80.0, 40.0, 20.0);
    let ring = id(s.execute("object.compoundPath.make", &json!({"ids": [outer, hole]})).unwrap());
    let mixed = json!({"kind": "linear", "midpoints": "smooth", "stops": [
        {"offset": 0, "color": {"gray": 0.8}},
        {"offset": 0.5, "color": {"c": 1, "m": 0, "y": 0, "k": 0}, "midpoint": 0.7},
        {"offset": 1, "swatch": "Ink", "tint": 70}
    ]});
    s.execute("paint.setFill", &json!({"ids": [ring], "gradient": mixed})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [ring], "none": true})).unwrap();
    let dawn = json!({"kind": "linear", "stops": [{"offset": 0, "color": "#ffcc00"}, {"offset": 1, "color": "#cc3300"}]});
    s.execute("swatch.new", &json!({"name": "Dawn", "gradient": dawn})).unwrap();
    s
}

/// Gradients and patterns come back from the editing copy for other apps alone (the native
/// document left out), with every save option that writes the copy; where the file has PDF pages,
/// the reader takes the copy only when it draws as its page does. The only warning about a gradient
/// or pattern is the one that earlier versions of the app mix Smooth midpoints in straight lines. The
/// version 7 `.ai` keeps each gradient.
#[test]
fn gradients_and_patterns_come_back_from_the_editing_copy() {
    let scratch = vectorcraft_testkit::TempDir::new("pdfedit");
    let mut s = gradient_session();
    let before = (*s.doc().unwrap().doc).clone();
    let want = paint_outline(&before);
    assert!(want.iter().filter(|l| l.starts_with("path") && l.contains("pattern Dots")).count() == 2, "{want:#?}");
    assert!(want.iter().any(|l| l.starts_with("compound") && l.contains("Ink") && l.contains(") 0.70")), "{want:#?}");
    assert!(want.iter().any(|l| l.contains("mid 0.30")) && want.iter().any(|l| l.starts_with("swatch Dawn")), "{want:#?}");
    for opts in [
        json!({"format": "ai"}),
        json!({"format": "ai", "compress": false}),
        json!({"format": "ai", "embedProfiles": false}),
        json!({"format": "ai", "includeLinked": true}),
        json!({"format": "ai", "range": "all"}),
        json!({"format": "ai", "pdfCompatible": false}),
    ] {
        let r = s.execute("document.export", &opts).unwrap();
        let warned: Vec<&str> = r["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap()).collect();
        let of_paints: Vec<&str> = warned.iter().copied().filter(|w| w.contains("gradient") || w.contains("pattern")).collect();
        assert_eq!(of_paints, [SMOOTH_MIDPOINTS], "{opts}: {warned:?}");
        let copy = editing_copy(&b64(&r));
        assert_eq!(paint_outline(&copy), want, "{opts}");
    }
    let path = tmp(&scratch, "gradients.ai");
    let r = s.execute("document.save", &json!({"path": path, "separateArtboards": true})).unwrap();
    let files: Vec<String> = r["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap().to_string()).collect();
    assert_eq!(files.len(), 3, "{r}");
    for f in files.iter().filter(|f| !f.ends_with("-2.ai")) {
        assert_eq!(paint_outline(&editing_copy(&std::fs::read(f).unwrap())), want, "{f}");
    }
    let r = s.execute("document.export", &json!({"format": "ai", "aiVersion": 7})).unwrap();
    let legacy = load::load_with("art.ai", &b64(&r), &LoadOptions::default()).unwrap();
    // Each gradient the art paints with, by its kind and its stops' places, and its stops' colors
    // within 5% (version 7 writes a gradient stroke as its filled outline, so the objects differ),
    // except a spot color's tint, which version 7 writes through its CMYK equivalent: 70% of that
    // equivalent displays about 7% off the tint of the spot color.
    let gradients = |doc: &vectorcraft_doc::Document| {
        let mut all = std::collections::BTreeMap::new();
        doc.walk(|node| {
            for it in node.appearance.items.iter() {
                if let vectorcraft_color::Paint::Gradient(g) = it.paint() {
                    let places: Vec<String> = g.gradient.stops.iter().map(|s| format!("{:.3}", s.offset)).collect();
                    let colors: Vec<([f32; 3], bool)> =
                        g.gradient.stops.iter().map(|s| (s.color.to_rgb(), s.swatch.is_some() && s.tint < 1.0)).collect();
                    all.insert(format!("{:?} {places:?}", g.gradient.kind), colors);
                }
            }
        });
        all
    };
    let (got, want) = (gradients(&legacy.doc), gradients(&before));
    assert_eq!(got.keys().collect::<Vec<_>>(), want.keys().collect::<Vec<_>>());
    for (key, stops) in &want {
        for (i, (rgb, spot)) in stops.iter().enumerate() {
            let back = got[key][i].0;
            let most = if *spot { 0.1 } else { 0.05 };
            assert!((0..3).all(|c| (back[c] - rgb[c]).abs() < most), "{key} stop {i}: {back:?} for {rgb:?}");
        }
    }
}
