use std::io::Cursor;

use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;

use super::*;

include!("../../tests/support/cmd/fileio/tests.rs");

/// A document that no program can open again, because its shared masks make too many objects, is refused with the
/// reason before its preview and its PDF copy are made, and nothing is written.
#[test]
fn a_native_file_with_too_many_objects_in_shared_masks_is_refused_before_its_preview_is_made() {
    let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
    let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
    let square = vectorcraft_doc::Node::path(doc.alloc_id(), square, vectorcraft_doc::Appearance::default_art());
    let levels = vectorcraft_doc::shared_mask_art::LEVELS;
    doc.layers = vec![vectorcraft_doc::shared_mask_art::nested(&mut doc, square, levels).into()];
    let why = vectorcraft_format::FormatError::TooMuchArt.to_string();
    for id in ["vectorcraft", "template"] {
        let mut out = Vec::new();
        let params = json!({"preview": true, "pdfCompatible": true});
        let err = encode_native_into(&mut out, &doc, format(id).unwrap(), &params, crate::cmd::links::LinkBase::default()).err().unwrap();
        assert!(err.to_string().contains(&why), "{id}: {err}");
        assert!(out.is_empty(), "{id}");
    }
}

/// A path outside a confined request's read roots shows as its file name, after the last `/` or `\`
/// on every platform; one that ends in no name shows as nothing. Without roots it shows whole.
#[test]
fn a_hidden_path_shows_as_its_file_name_on_every_platform() {
    let windows = "C:\\Users\\someone\\art\\red.png";
    crate::file_access::confine(Some(&crate::file_access::AutomationRoots::none()), || {
        for (path, name) in [("/home/someone/art/red.png", "red.png"), (windows, "red.png"), ("/home/someone/..", ""), ("C:\\Users\\someone\\", "")] {
            assert_eq!(shown_path(path), name, "{path}");
        }
    });
    assert_eq!(shown_path(windows), windows);
}

/// A planar TIFF whose header claims more strips than the decoder can count (here 2^31 + 1 rows
/// a strip each, times 5 planes) is refused as too large to draw, without a panic.
#[test]
fn planar_tiffs_with_more_strips_than_can_be_counted_are_too_large() {
    let plane = |v: u16| vec![v; 6];
    let mut file = hand_tiff(5, 8, &[0], true, &[plane(200), plane(40), plane(10), plane(0), plane(90)]);
    // ImageLength (the directory's second entry, its value at offset 30) and RowsPerStrip (the
    // eighth, at offset 102).
    file[30..34].copy_from_slice(&(1u32 << 31 | 1).to_le_bytes());
    file[102..106].copy_from_slice(&1u32.to_le_bytes());
    let e = raster_image(&file).err().expect("refused");
    assert!(e.to_string().contains("an image of 3 × 2147483649 pixels is too large to draw"), "{e}");
    assert!(load::too_large_note(&file).is_some());
    assert_eq!(vectorcraft_doc::cmyk::oversized_tiff(&file), Some((3, 1 << 31 | 1)));
}

#[cfg(target_pointer_width = "64")]
#[test]
fn a_large_tiff_reports_omitted_photoshop_layers_from_disk_and_bytes() {
    use tiff::encoder::{TiffEncoder, colortype::RGB8};
    use tiff::tags::Tag;
    use vectorcraft_doc::source::{OpenFile, Source, with_free};

    let mut file = Cursor::new(Vec::new());
    let mut encoder = TiffEncoder::new(&mut file).unwrap();
    let mut image = encoder.new_image::<RGB8>(64, 64).unwrap();
    image.rows_per_strip(8).unwrap();
    image.encoder().write_tag(Tag::Unknown(37724), vec![51u8; (16 << 20) + 1].as_slice()).unwrap();
    image.write_data(&[90; 64 * 64 * 3]).unwrap();
    let bytes = file.into_inner();
    let dir = vectorcraft_testkit::TempDir::new("tiff-layer-warning");
    let path = dir.join("layers.tiff");
    std::fs::write(&path, &bytes).unwrap();
    let file = OpenFile::open(&path).unwrap();

    with_free(Some(1 << 40), None, || {
        vectorcraft_doc::with_max_raster_alloc(8_000, || {
            for source in [Source::File(&file), Source::Borrowed(&bytes)] {
                let opened = load::load_source("layers.tiff", source).unwrap();
                assert!(opened.warnings.iter().any(|note| note == "this TIFF image is too large to read transparency from its layers"));
            }
        });
    });
    assert!(!file.is_held_whole());
}

/// `vectorcraft-import` has its own list of the image formats it reads, since [`FORMATS`] is above it.
#[test]
fn the_image_reader_reads_the_formats_listed_as_readable_images() {
    use vectorcraft_import::test_access::load::reads_kind;
    for kind in craft_image_codecs::Format::ALL {
        let listed = kind.extensions().iter().find_map(|e| format(e)).is_some_and(|f| f.read && f.raster);
        assert_eq!(reads_kind(kind), listed, "{kind:?}");
    }
}

#[test]
fn open_exts_cover_every_readable_format() {
    for f in FORMATS.iter().filter(|f| f.read) {
        for e in read_extensions(f) {
            assert!(OPEN_EXTS.contains(e), "OPEN_EXTS lacks .{e} ({})", f.label);
        }
    }
    for e in open_exts() {
        assert!(readable_format(e).is_some(), ".{e} in open_exts() is no readable format");
    }
    assert!(readable_format("txt").is_none(), "text documents open through their own reader, not a graphic format");
    let filters: Vec<_> = open_filters().collect();
    assert_eq!(filters[0], ("All readable files", &[open_exts(), TEXT_DOCUMENT_EXTS].concat()[..]));
    assert_eq!(
        filters.len(),
        17 + FORMATS.iter().filter(|f| formats::reads(f)).count(),
        "and text, RTF and Word, swatch and graphic style libraries, libraries, flattener, PDF, print, perspective grid and export \
         presets, composite fonts, Mojikumi sets, shortcut sets, scripts, plug-ins"
    );
    let at = |label: &str| filters.iter().position(|f| f.0 == label).unwrap_or_else(|| panic!("File › Open has no {label} filter"));
    let styles: &[&str] = &[vectorcraft_doc::style_libs::STYLES_EXT];
    assert_eq!(filters[at("Graphic Style Libraries")].1, styles, "File › Open opens graphic style libraries");
    assert_eq!(filters[at("Perspective grid presets")].1, crate::cmd::perspgrid::PRESET_EXTS, "File › Open imports perspective grid presets");
    for e in [vectorcraft_doc::style_libs::STYLES_EXT].iter().chain(crate::cmd::perspgrid::PRESET_EXTS) {
        assert!(!filters[0].1.contains(e), "All readable files lists documents only, not .{e}");
    }
    assert!(filters.contains(&("Export presets", SCREEN_EXPORT_PRESET_EXTS)), "File › Open imports export presets");
    assert!(filters.contains(&("Scripts", crate::cmd::scripts::EXTS)), "File › Open checks scripts");
    assert!(filters.contains(&("Plug-ins", crate::cmd::plugin::EXTS)), "File › Open installs plug-ins");
}

/// Letter case does not change the order, and a plug-in named like the native format is sorted by
/// name: only the native format comes first.
#[test]
fn dialog_order_puts_only_the_native_format_first() {
    let filters: [DialogFilter; 4] =
        [("VectorCraft", &["xyz"]), ("SVG", &["svg"]), ("VectorCraft", &["vectorcraft", "drawcraft"]), ("cut file", &["cut"])];
    let sorted = formats::in_dialog_order(filters);
    assert_eq!(sorted.iter().map(|f| f.1[0]).collect::<Vec<_>>(), ["vectorcraft", "cut", "svg", "xyz"]);
}

/// What the sublayer of [`dressed_layer`] is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Sublayer {
    /// An ordinary layer that holds a blue square.
    Art,
    /// A template layer that holds the blue square.
    Template,
    /// A template layer that holds nothing.
    EmptyTemplate,
}

/// A 100×80 pt page with one layer dressed by `look`, a fill or an effect of its own. It holds a
/// green square and a sublayer. → the document, the layer and the blue square.
fn dressed_layer(look: &str, sublayer: Sublayer) -> (vectorcraft_doc::Document, vectorcraft_doc::NodeId, vectorcraft_doc::NodeId) {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, Effect, LayerColor, Node, NodeKind};

    let mut doc = Document::new(100.0, 80.0);
    let square = |doc: &mut Document, r: Rect, c: Color| {
        Node::path(doc.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(c), Paint::None, 0.0))
    };
    let green = square(&mut doc, Rect::new(10.0, 10.0, 30.0, 30.0), Color::rgb(0.0, 1.0, 0.0));
    let blue = square(&mut doc, Rect::new(60.0, 40.0, 80.0, 60.0), Color::rgb(0.0, 0.0, 1.0));
    let mut notes = Node::layer(doc.alloc_id(), "Notes", LayerColor::Preset(1));
    let mut art = Node::layer(doc.alloc_id(), "Art", LayerColor::Preset(0));
    let ids = (art.id, blue.id);
    if let NodeKind::Layer { children, template, .. } = &mut notes.kind {
        *template = sublayer != Sublayer::Art;
        if sublayer != Sublayer::EmptyTemplate {
            children.push(std::sync::Arc::new(blue));
        }
    }
    *art.children_mut().unwrap() = vec![std::sync::Arc::new(green), std::sync::Arc::new(notes)];
    if look == "fill" {
        art.appearance.set_fill(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    } else {
        // Scales about the center of all the art it reads.
        art.appearance.effects.push(Effect { id: look.into(), params: json!({"scaleH": 50, "scaleV": 50}), visible: true });
    }
    doc.layers = vec![std::sync::Arc::new(art)];
    (doc, ids.0, ids.1)
}

/// The looks of [`dressed_layer`]: a fill, which paints the shapes of its sublayers, and a geometry
/// effect, which measures them.
const LOOKS: [&str; 2] = ["fill", "distort.transform"];

/// The formats [`drawn_file`] is compared in: those that only draw the art, and EPS and SVG.
const DRAWN_FORMATS: [&str; 12] = ["png", "jpg", "tiff", "psd", "svg", "eps", "emf", "wmf", "pict", "dxf", "hpgl", "cmx"];

/// The bytes of `doc` as a `format` file that draw the page. In an EPS those are the preview and the
/// PostScript without its comments, which hold the dates and the document. A plot is HP-GL/2, which
/// holds the pens' colors; HP-GL holds only their numbers.
fn drawn_file(doc: &vectorcraft_doc::Document, format: &str) -> Vec<u8> {
    let params = if format == "hpgl" { json!({"hpglVersion": "hpgl2"}) } else { json!({}) };
    let bytes = super::encode::encode(doc, format, &params).unwrap_or_else(|e| panic!("{format}: {e}"));
    if format != "eps" {
        return bytes;
    }
    let (ps, preview) = vectorcraft_eps::sections(&bytes).unwrap();
    let mut drawn: Vec<u8> = ps.split_inclusive(|b| *b == b'\n').filter(|l| !l.starts_with(b"%")).flatten().copied().collect();
    drawn.extend_from_slice(preview.expect("a preview"));
    drawn
}

/// A layer's own fill and geometry effect draw the same file whether or not a template sublayer
/// holds art, in every format that only draws the art and on the page of an EPS and SVG.
#[test]
fn a_layers_appearance_leaves_out_its_template_sublayers() {
    let mut wrong = vec![];
    for look in LOOKS {
        let [art, template, empty] = [Sublayer::Art, Sublayer::Template, Sublayer::EmptyTemplate].map(|s| dressed_layer(look, s).0);
        for format in DRAWN_FORMATS {
            let without = drawn_file(&empty, format);
            if drawn_file(&template, format) != without {
                wrong.push((look, format, "draws the template"));
            }
            if drawn_file(&art, format) == without {
                wrong.push((look, format, "leaves out an ordinary sublayer"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// A 100×80 pt page with a rectangle filled with a pattern. The tile's one object is a layer that
/// holds a sublayer, with a blue square in the middle of the tile, below two green squares in
/// opposite corners, so the tile's art has the same bounds with and without the blue one.
fn patterned_doc(sublayer: Sublayer) -> vectorcraft_doc::Document {
    use craft_geom::{Rect, shapes};
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, LayerColor, Node, PatternDef, pattern::pattern_paint};

    let mut doc = Document::new(100.0, 80.0);
    let square = |doc: &mut Document, at: f64, c: Color| {
        let path = shapes::rectangle(Rect::new(at, at, at + 5.0, at + 5.0));
        Arc::new(Node::path(doc.alloc_id(), path, Appearance::basic(Paint::solid(c), Paint::None, 0.0)))
    };
    let mut notes = Node::layer(doc.alloc_id(), "Notes", LayerColor::Preset(1));
    let blue = square(&mut doc, 8.0, Color::rgb(0.0, 0.0, 1.0));
    if let NodeKind::Layer { children, template, .. } = &mut notes.kind {
        *template = sublayer != Sublayer::Art;
        if sublayer != Sublayer::EmptyTemplate {
            children.push(blue);
        }
    }
    let mut art = Node::layer(doc.alloc_id(), "Art", LayerColor::Preset(0));
    let greens = [0.0, 15.0].map(|at| square(&mut doc, at, Color::rgb(0.0, 1.0, 0.0)));
    *art.children_mut().unwrap() = std::iter::once(Arc::new(notes)).chain(greens).collect();
    let tile = Rect::new(0.0, 0.0, 20.0, 20.0);
    doc.patterns.push(PatternDef { tile, ..PatternDef::new("Tile", vec![Arc::new(art)]) });
    let page = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 80.0));
    let filled = Node::path(doc.alloc_id(), page, Appearance::basic(pattern_paint("Tile"), Paint::None, 0.0));
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, filled).unwrap();
    doc
}

/// A pattern draws the same file whether or not a template layer in its art holds anything: in its
/// tiles, and in the one color that stands for it in the formats without tiles.
#[test]
fn pattern_tiles_leave_out_their_template_layers() {
    let [art, template, empty] = [Sublayer::Art, Sublayer::Template, Sublayer::EmptyTemplate].map(patterned_doc);
    let mut wrong = vec![];
    for format in DRAWN_FORMATS {
        let without = drawn_file(&empty, format);
        if drawn_file(&template, format) != without {
            wrong.push((format, "draws the template"));
        }
        if drawn_file(&art, format) == without {
            wrong.push((format, "leaves out an ordinary sublayer"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// The one color that stands for a pattern in a format without tiles is one its art paints: a fill
/// that is hidden or at 0% opacity, or that a guide holds, is passed over.
#[test]
fn the_one_color_of_a_pattern_is_a_fill_its_art_paints() {
    use std::sync::Arc;
    use vectorcraft_doc::Node;

    /// Changes the tile's blue square so that it paints nothing.
    type Unpaint = fn(&mut Node);
    let unpainted: [(&str, Unpaint); 5] = [
        ("a hidden object", |n| n.visible = false),
        ("an object at 0% opacity", |n| n.opacity = 0.0),
        ("a hidden fill", |n| n.appearance.fill_mut().unwrap().visible = false),
        ("a fill at 0% opacity", |n| n.appearance.fill_mut().unwrap().opacity = 0.0),
        ("a guide", |n| {
            if let NodeKind::Path { guide, .. } = &mut n.kind {
                *guide = true;
            }
        }),
    ];
    let green = patterned_doc(Sublayer::EmptyTemplate);
    let mut wrong = vec![];
    for (what, change) in unpainted {
        let mut doc = patterned_doc(Sublayer::Art);
        let art = Arc::make_mut(&mut doc.patterns[0].art[0]);
        let notes = Arc::make_mut(&mut art.children_mut().unwrap()[0]);
        change(Arc::make_mut(&mut notes.children_mut().unwrap()[0]));
        for format in ["wmf", "pict", "dxf", "hpgl", "cmx"] {
            if drawn_file(&doc, format) != drawn_file(&green, format) {
                wrong.push((format, what));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

#[test]
fn save_for_web_ignores_slices_in_temporary_edit_layers() {
    use crate::cmd::webexport::{SliceScope, WebFormat, WebSettings, export_files};
    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, MaskEdit, Node, SymbolEdit};

    for mask in [false, true] {
        let mut doc = Document::new(32.0, 32.0);
        let square = |id, rect| Node::path(id, shapes::rectangle(rect), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        let owner = doc.alloc_id();
        doc.insert(Some(doc.layers[0].id), 0, square(owner, Rect::new(2.0, 2.0, 30.0, 30.0))).unwrap();
        let layer = doc.add_layer(Some("Editing"));
        let mut sliced = square(doc.alloc_id(), Rect::new(10.0, 10.0, 20.0, 20.0));
        sliced.extras_mut().slice = Some(Box::default());
        doc.insert(Some(layer), 0, sliced).unwrap();
        if mask {
            doc.mask_edit = Some(MaskEdit { object: owner, layer });
        } else {
            doc.symbol_edit = Some(SymbolEdit {
                symbol: "Artwork".into(),
                layer,
                instance: None,
                xf: Affine::IDENTITY,
                group: false,
                changed: false,
                back_isolation: None,
                back_layer: None,
            });
        }
        assert_eq!(doc.object_slices().len(), 1);
        assert!(vectorcraft_render::encode::output_slice_layout(&doc).is_empty());
        for clip_to_artboard in [false, true] {
            let settings = WebSettings { format: WebFormat::Png24, slices: SliceScope::All, clip_to_artboard, ..Default::default() };
            let saved = export_files(&doc, &[], &settings, false, ("drawing", "drawing"), [2026, 12, 28, 0, 0, 0]).unwrap();
            assert_eq!(saved.files.len(), 1, "mask {mask}, clip to artboard {clip_to_artboard}");
            assert!(saved.files[0].whole);
        }
    }
}

/// Save for Web, the pictures drawn as a PNG export draws them, the embedded preview, the bounds of
/// the art and the crop of a selection leave template sublayers out of a layer's own appearance too.
#[test]
fn pictures_and_bounds_leave_template_sublayers_out_of_a_layers_appearance() {
    use crate::cmd::{rasterfx::with_png_export_warnings, webexport};

    for look in LOOKS {
        let [art, template, empty] = [Sublayer::Art, Sublayer::Template, Sublayer::EmptyTemplate].map(|s| dressed_layer(look, s));
        let web = |doc: &vectorcraft_doc::Document| webexport::render(doc, &webexport::WebSettings::default(), false).unwrap().rgba;
        assert_eq!(web(&template.0), web(&empty.0), "{look}: Save for Web");
        let preview = |doc: &vectorcraft_doc::Document| vectorcraft_render::encode::first_artboard(doc, 100).unwrap().pixels;
        assert_eq!(preview(&template.0), preview(&empty.0), "{look}: embedded preview");
        let holds = |doc: &vectorcraft_doc::Document| {
            with_png_export_warnings(doc, Default::default(), 0, doc.artboards[0].rect, None, |d| d.node(template.2).is_some()).0
        };
        assert!(!holds(&template.0) && holds(&art.0), "{look}: a picture drawn as a PNG export");
        let bounds = |doc: &vectorcraft_doc::Document| super::encode::export_art_bounds(doc, "png");
        assert_eq!(bounds(&template.0), bounds(&empty.0), "{look}: bounds of the art");
        let crop = |doc: &vectorcraft_doc::Document| super::export::export_crop(doc, &[template.1]);
        assert_eq!(crop(&template.0), crop(&empty.0), "{look}: crop of a selection");
        assert_ne!(crop(&art.0), crop(&empty.0), "{look}: an ordinary sublayer counts");
        // The crops that CSS rules use, of the layer and of an object of the template.
        for id in [template.1, template.2] {
            let drawn = template.0.without_template_sublayers();
            let expected = super::export::export_crop(&template.0, &[id]);
            assert!(expected.is_some(), "{look}: {id:?}");
            let crop = super::export::ObjectCrops::new(&template.0, &drawn).get(id, false).map(|(crop, _)| crop);
            assert_eq!(crop, expected, "{look}: {id:?}");
        }
        let exported = |doc: &vectorcraft_doc::Document, id| super::export::isolated(doc, &[id], "Part", Default::default()).unwrap().0;
        assert!(exported(&template.0, template.1).node(template.2).is_some(), "{look}: the layer keeps its template for editing");
        assert!(exported(&template.0, template.2).node(template.2).is_some(), "{look}: an object of the template, chosen itself");
    }
}

/// A session whose document is `doc`.
fn session_of(doc: &vectorcraft_doc::Document) -> Session {
    let mut s = session(100.0, 80.0, 1);
    s.edit("Art", |d, _| {
        *d = doc.clone();
        Ok(())
    })
    .unwrap();
    s
}

/// Fit to Artwork Bounds measures a layer's appearance without its template sublayers.
#[test]
fn fit_to_artwork_bounds_leaves_template_sublayers_out_of_a_layers_appearance() {
    for look in LOOKS.into_iter().chain(["pathfinder.add"]) {
        let [art, template, empty] = [Sublayer::Art, Sublayer::Template, Sublayer::EmptyTemplate].map(|sublayer| {
            let mut s = session_of(&dressed_layer(look, sublayer).0);
            s.execute("artboard.fitToArt", &json!({"index": 0})).unwrap();
            s.doc().unwrap().doc.artboards[0].rect
        });
        assert_eq!(template, empty, "{look}: a template sublayer is left out");
        assert_ne!(art, empty, "{look}: an ordinary sublayer counts");
    }
}

/// The page of the art's bounds, which a legacy version 7 `.ai` file is written from, is measured
/// without the template sublayers of a layer with an appearance.
#[test]
fn a_page_of_the_arts_bounds_measures_no_template_sublayers() {
    for look in LOOKS {
        let page = |sublayer| {
            let doc = dressed_layer(look, sublayer).0;
            let p = json!({"useArtboards": false});
            let (art, _) = super::encode::art_page("document.export", "ai", &doc, &p, Default::default(), false, |_| false).unwrap().unwrap();
            art.artboards[0].rect
        };
        assert_eq!(page(Sublayer::Template), page(Sublayer::EmptyTemplate), "{look}: a template sublayer is left out");
        assert_ne!(page(Sublayer::Template), page(Sublayer::Art), "{look}: an ordinary sublayer counts");
    }
}

/// A path that [`file_paths`] reads: its sRGB color, its bounds and whether it is visible.
type FilePath = ([u8; 3], craft_geom::Rect, bool);

/// Whether a path is the blue square of [`dressed_layer`].
fn is_blue((color, _, _): &FilePath) -> bool {
    color[2] > 100 && color[2] > color[0] && color[2] > color[1]
}

/// The filled paths and the images that the legacy version 7 `.ai` file `bytes` holds, the paths
/// back to front, with their bounds on its page.
fn file_paths(bytes: &[u8]) -> (Vec<FilePath>, Vec<Vec<u8>>) {
    use vectorcraft_color::Paint;

    let read = vectorcraft_eps::import(bytes).unwrap().document;
    let mut paths = vec![];
    read.walk(|n| {
        if let (NodeKind::Path { path, .. }, Some(Paint::Solid { color, .. })) = (&n.kind, n.appearance.fill().map(|f| &f.paint)) {
            let [r, g, b, _] = color.to_rgba8(1.0);
            paths.push(([r, g, b], path.bounds().unwrap(), read.is_visible(n.id)));
        }
    });
    let mut images: Vec<_> = read.images.values().map(|blob| blob.bytes.to_vec()).collect();
    images.sort();
    (paths, images)
}

/// The paths of [`file_paths`] in a legacy version 7 `.ai` file of the artboard of `doc`.
fn legacy_paths(doc: &vectorcraft_doc::Document) -> Vec<FilePath> {
    file_paths(&super::encode::encode(doc, "ai", &json!({"aiVersion": "7"})).unwrap()).0
}

/// A legacy version 7 `.ai` file of the art's bounds, from Export and from Full Document in Export
/// for Screens, holds the art of a template sublayer that touches those bounds and leaves out
/// template art that is off them.
#[test]
fn a_legacy_file_of_the_arts_bounds_leaves_out_template_art_off_its_page() {
    use craft_geom::Rect;

    for look in LOOKS {
        for (at, held) in [(Rect::new(60.0, 40.0, 80.0, 60.0), false), (Rect::new(20.0, 20.0, 40.0, 40.0), true)] {
            let (mut doc, _, blue) = dressed_layer(look, Sublayer::Template);
            if let NodeKind::Path { path, .. } = &mut doc.node_mut(blue).unwrap().kind {
                *path = craft_geom::shapes::rectangle(at);
            }
            let mut s = session_of(&doc);
            let direct = s.execute("document.export", &json!({"format": "ai", "aiVersion": "7", "useArtboards": false})).unwrap();
            let screens = json!({"fullDocument": true, "formats": [{"format": "ai", "aiVersion": "7"}]});
            let screens = s.execute("document.exportForScreens", &screens).unwrap();
            for file in [&direct, &screens["files"][0]] {
                let paths = file_paths(&b64(file)).0;
                assert_eq!(paths.iter().any(is_blue), held, "{look}: {at:?} {paths:?}");
                assert!(!paths.iter().all(is_blue), "{look}: the art of the layer");
            }
        }
    }
}

/// A legacy version 7 `.ai` file of the art's bounds holds the art that a Transform effect of its
/// own or of its layer moves onto the page, with and without art in a template sublayer.
#[test]
fn a_legacy_file_of_the_arts_bounds_holds_art_that_an_effect_moves_onto_its_page() {
    for on_layer in [true, false] {
        for sublayer in [Sublayer::Template, Sublayer::EmptyTemplate] {
            let (mut doc, layer, _) = dressed_layer("distort.transform", sublayer);
            let art = doc.node_mut(layer).unwrap();
            let mut effect = art.appearance.effects.pop().unwrap();
            effect.params = json!({"moveH": 100});
            let green = art.children().unwrap()[0].id;
            let moved = if on_layer { layer } else { green };
            doc.node_mut(moved).unwrap().appearance.effects.push(effect);
            let options = json!({"format": "ai", "aiVersion": "7", "useArtboards": false});
            let paths = file_paths(&b64(&session_of(&doc).execute("document.export", &options).unwrap())).0;
            let [path] = paths.as_slice() else { panic!("layer {on_layer}: one path: {paths:?}") };
            assert!(!is_blue(path), "layer {on_layer}: the green square");
            assert!((path.1.width() - 20.0).abs() < 0.01 && (path.1.height() - 20.0).abs() < 0.01, "layer {on_layer}: {:?}", path.1);
        }
    }
}

/// A legacy version 7 `.ai` file of the art's bounds holds a group that its Transform effect moves
/// onto the page, where the effect puts it without the art of the template sublayer in the group.
#[test]
fn a_legacy_file_of_the_arts_bounds_holds_a_moved_group_with_a_template_sublayer() {
    let (mut doc, layer, _) = dressed_layer("distort.transform", Sublayer::Template);
    let art = doc.node_mut(layer).unwrap();
    let mut effect = art.appearance.effects.pop().unwrap();
    // About the center of the green square alone it lands left of where both squares put it.
    effect.params = json!({"scaleH": 50, "scaleV": 50, "moveH": 200});
    let children = std::mem::take(art.children_mut().unwrap());
    let mut group = vectorcraft_doc::Node::group(doc.alloc_id(), children);
    group.appearance.effects.push(effect);
    doc.node_mut(layer).unwrap().children_mut().unwrap().push(std::sync::Arc::new(group));
    let options = json!({"format": "ai", "aiVersion": "7", "useArtboards": false});
    let paths = file_paths(&b64(&session_of(&doc).execute("document.export", &options).unwrap())).0;
    let green: Vec<_> = paths.iter().filter(|p| !is_blue(p)).collect();
    let [path] = green.as_slice() else { panic!("one green square: {paths:?}") };
    assert!((path.1.width() - 10.0).abs() < 0.01 && (path.1.height() - 10.0).abs() < 0.01, "{:?}", path.1);
}

/// A legacy version 7 `.ai` file leaves out the art of a template sublayer that the sublayer's own
/// Transform effect moves off the page, and holds it where the effect leaves it on the page.
#[test]
fn a_legacy_file_leaves_out_template_art_that_its_own_effect_moves_off_the_page() {
    for (dx, held) in [(5, true), (100, false)] {
        let (mut doc, _, blue) = dressed_layer("fill", Sublayer::Template);
        let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": dx}), visible: true };
        let template = doc.parent_of(blue).unwrap();
        doc.node_mut(template).unwrap().appearance.effects.push(effect);
        let paths = legacy_paths(&doc);
        assert_eq!(paths.iter().any(is_blue), held, "moved by {dx}: {paths:?}");
        assert!(!paths.iter().all(is_blue), "moved by {dx}: the art of the layer");
    }
}

/// How the layer of [`dressed_layer`] is held in a document.
#[derive(Clone, Copy, Debug)]
enum Held {
    /// A top-level layer.
    Alone,
    /// A top-level template layer.
    Template,
    /// A template sublayer of a layer with a fill of its own and a green square.
    InFilledLayer,
}

/// A legacy version 7 `.ai` file holds the art of a template sublayer as the document holds it, and
/// the own fill or effect of the layer around it is expanded as if the sublayer were empty, also
/// when that layer is a template itself.
#[test]
fn a_legacy_file_expands_a_layers_appearance_without_its_template_sublayers() {
    let looks = [
        ("fill", json!({})),
        ("distort.transform", json!({"scaleH": 50, "scaleV": 50})),
        ("distort.transform", json!({"moveH": 5, "copies": 1})),
        ("pathfinder.add", json!({})),
        ("stylize.feather", json!({"radius": 2})),
    ];
    let blue = craft_geom::Rect::new(60.0, 40.0, 80.0, 60.0);
    for (look, params) in looks {
        for held in [Held::Alone, Held::Template, Held::InFilledLayer] {
            let file = |sublayer| {
                let (mut doc, layer, _) = dressed_layer(look, sublayer);
                let dressed = doc.node_mut(layer).unwrap();
                if let Some(effect) = dressed.appearance.effects.first_mut() {
                    effect.params = params.clone();
                }
                if let NodeKind::Layer { template, .. } = &mut dressed.kind {
                    *template = !matches!(held, Held::Alone);
                }
                if matches!(held, Held::InFilledLayer) {
                    let mut around = dressed_layer("fill", Sublayer::EmptyTemplate).0.layers.remove(0);
                    let around = std::sync::Arc::make_mut(&mut around);
                    // New ids beside those of the layer it holds.
                    around.id = doc.alloc_id();
                    let children = around.children_mut().unwrap();
                    std::sync::Arc::make_mut(&mut children[0]).id = doc.alloc_id();
                    children[1] = doc.layers.remove(0);
                    doc.layers = vec![std::sync::Arc::new(around.clone())];
                }
                file_paths(&super::encode::encode(&doc, "ai", &json!({"aiVersion": "7"})).unwrap())
            };
            let (paths, images) = file(Sublayer::Template);
            let (template, rest): (Vec<_>, Vec<_>) = paths.into_iter().partition(is_blue);
            let [(_, bounds, true)] = template.as_slice() else { panic!("{look} {params} {held:?}: {template:?}") };
            let moved = [bounds.x0 - blue.x0, bounds.y0 - blue.y0, bounds.x1 - blue.x1, bounds.y1 - blue.y1];
            assert!(moved.iter().all(|d| d.abs() < 0.01), "{look} {params} {held:?}: {bounds:?}");
            if matches!(held, Held::Alone) {
                assert_eq!(images.is_empty(), look != "stylize.feather", "{look} {params}: an image of the layer");
            }
            assert_eq!((rest, images), file(Sublayer::EmptyTemplate), "{look} {params} {held:?}: the rest of the layer");
        }
    }
}

/// A template sublayer of a clipping layer that an effect makes into an image stays clipped, and
/// one in a hidden sublayer stays hidden.
#[test]
fn a_legacy_file_keeps_the_clip_and_visibility_of_template_sublayers() {
    use vectorcraft_doc::{Appearance, Effect, LayerColor, Node};

    let (mut doc, layer, blue) = dressed_layer("fill", Sublayer::Template);
    let clip = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 70.0, 80.0)), Appearance::default());
    let art = doc.node_mut(layer).unwrap();
    art.appearance = Default::default();
    art.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 2}), visible: true });
    art.children_mut().unwrap().insert(0, std::sync::Arc::new(clip));
    art.set_clips(true);
    let written = |doc: &vectorcraft_doc::Document| {
        let mut d = doc.clone();
        super::legacy_ai::expand_appearances(&mut d, Default::default());
        d
    };
    let shown = written(&doc);
    let around = shown.ancestry(blue).unwrap();
    assert!(!shown.node(layer).unwrap().clips(), "the layer holds the image");
    assert!(around.iter().any(|id| shown.node(*id).unwrap().clips()), "the template is clipped");
    assert!(shown.is_visible(blue));

    let mut hidden = Node::layer(doc.alloc_id(), "Hidden", LayerColor::Preset(2));
    hidden.visible = false;
    let notes = doc.node_mut(layer).unwrap().children_mut().unwrap().pop().unwrap();
    *hidden.children_mut().unwrap() = vec![notes];
    doc.insert(Some(layer), usize::MAX, hidden).unwrap();
    let out = written(&doc);
    assert!(out.node(blue).is_some() && !out.is_visible(blue));
}

fn assert_bounds(actual: craft_geom::Rect, expected: craft_geom::Rect) {
    let delta = [actual.x0 - expected.x0, actual.y0 - expected.y0, actual.x1 - expected.x1, actual.y1 - expected.y1];
    assert!(delta.iter().all(|d| d.abs() < 0.01), "{actual:?}, expected {expected:?}");
}

fn clips(doc: &vectorcraft_doc::Document, id: vectorcraft_doc::NodeId) -> Vec<craft_geom::Rect> {
    use craft_geom::Shape;

    doc.ancestry(id)
        .unwrap()
        .iter()
        .filter_map(|id| doc.node(*id))
        .filter(|n| n.clips())
        .map(|n| {
            let (outline, _) = vectorcraft_render::effects::clip_outline(n.clipping_path().unwrap()).unwrap();
            outline.bounding_box()
        })
        .collect()
}

/// A template sublayer keeps its original clipping region and stacking order when its layer's effect moves the clip.
#[test]
fn a_legacy_file_keeps_the_original_clip_of_template_sublayers() {
    use craft_geom::Rect;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node};

    let original_clip = Rect::new(0.0, 0.0, 70.0, 80.0);
    for look in LOOKS {
        let (mut doc, layer, blue) = dressed_layer(look, Sublayer::Template);
        let clip = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(original_clip), Appearance::default());
        let red = Node::path(
            doc.alloc_id(),
            craft_geom::shapes::rectangle(Rect::new(50.0, 30.0, 75.0, 55.0)),
            Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0),
        );
        let red_id = red.id;
        let art = doc.node_mut(layer).unwrap();
        if let Some(effect) = art.appearance.effects.first_mut() {
            effect.params = json!({"moveH": 5});
        }
        let green = art.children().unwrap()[0].id;
        art.children_mut().unwrap().insert(0, std::sync::Arc::new(clip));
        if look == "distort.transform" {
            art.children_mut().unwrap().push(std::sync::Arc::new(red));
        }
        art.set_clips(true);
        let ancestry = doc.ancestry(blue).unwrap();
        super::legacy_ai::expand_appearances(&mut doc, Default::default());

        let NodeKind::Path { path, .. } = &doc.node(blue).unwrap().kind else { panic!("the blue square") };
        assert_bounds(path.bounds().unwrap(), Rect::new(60.0, 40.0, 80.0, 60.0));
        assert!(doc.is_visible(blue));
        let template_clips = clips(&doc, blue);
        assert_eq!(template_clips.len(), 1);
        assert_bounds(template_clips[0], original_clip);
        if look == "fill" {
            assert_eq!(doc.ancestry(blue).unwrap(), ancestry);
        } else {
            for id in [green, red_id] {
                assert!(doc.is_visible(id));
                let art_clips = clips(&doc, id);
                assert_eq!(art_clips.len(), 1);
                assert_bounds(art_clips[0], Rect::new(5.0, 0.0, 75.0, 80.0));
            }
            let members = doc.node(layer).unwrap().children().unwrap();
            let template_ancestry = doc.ancestry(blue).unwrap();
            assert_eq!(template_ancestry[2..], ancestry[1..]);
            assert_eq!(members.len(), 3);
            for (member, id) in members.iter().zip([green, blue, red_id]) {
                assert!(member.clips());
                assert_eq!(doc.ancestry(id).unwrap()[1], member.id);
            }
        }
    }
}

#[test]
fn a_legacy_file_paints_a_released_clip_once_around_template_sublayers() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node};

    let (mut doc, layer, _) = dressed_layer("distort.transform", Sublayer::Template);
    let fill = Paint::solid(Color::rgb(1.0, 1.0, 0.0));
    let stroke = Paint::solid(Color::rgb(0.0, 0.0, 0.0));
    let mut clip =
        Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 70.0, 80.0)), Appearance::basic(fill.clone(), stroke.clone(), 2.0));
    clip.set_clipping_path(true);
    let red = Node::path(
        doc.alloc_id(),
        shapes::rectangle(Rect::new(50.0, 30.0, 75.0, 55.0)),
        Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    let red_id = red.id;
    let art = doc.node_mut(layer).unwrap();
    art.appearance.effects[0].params = json!({"moveH": 5});
    let green = art.children().unwrap()[0].id;
    art.children_mut().unwrap().insert(0, std::sync::Arc::new(clip));
    art.children_mut().unwrap().push(std::sync::Arc::new(red));
    art.set_clips(true);
    super::legacy_ai::expand_appearances(&mut doc, Default::default());

    let mut order = vec![];
    let mut fills = vec![];
    let mut strokes = vec![];
    doc.walk(|n| {
        order.push(n.id);
        if n.clips() {
            assert!(!vectorcraft_render::effects::clip_paints(n.clipping_path().unwrap()));
        }
        if n.appearance.fill().is_some_and(|f| f.paint == fill) {
            assert!(!n.is_clipping_path());
            fills.push(n.id);
        }
        if n.appearance.stroke().is_some_and(|s| s.paint == stroke) {
            assert!(!n.is_clipping_path());
            strokes.push(n.id);
        }
    });
    let [fill_id] = fills.as_slice() else { panic!("one fill: {fills:?}") };
    let [stroke_id] = strokes.as_slice() else { panic!("one stroke: {strokes:?}") };
    let at = |id| order.iter().position(|n| *n == id).unwrap();
    assert!(at(*fill_id) < at(green));
    assert!(at(red_id) < at(*stroke_id));
    assert_eq!(clips(&doc, *fill_id).len(), 1);
    assert!(clips(&doc, *stroke_id).is_empty());
}

#[test]
fn a_legacy_file_clips_the_paint_of_a_nested_clip_around_template_sublayers() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, LayerColor, Node};

    let (mut doc, layer, blue) = dressed_layer("distort.transform", Sublayer::Template);
    let outer = Rect::new(0.0, 0.0, 70.0, 80.0);
    let inner = Rect::new(10.0, 0.0, 90.0, 70.0);
    let fill = Paint::solid(Color::rgb(1.0, 1.0, 0.0));
    let outer_clip = Node::path(doc.alloc_id(), shapes::rectangle(outer), Appearance::default());
    let inner_clip = Node::path(doc.alloc_id(), shapes::rectangle(inner), Appearance::basic(fill.clone(), Paint::None, 0.0));
    let mut sublayer = Node::layer(doc.alloc_id(), "Inner", LayerColor::Preset(2));
    let art = doc.node_mut(layer).unwrap();
    art.appearance.effects[0].params = json!({"moveH": 5});
    let children = art.children_mut().unwrap();
    let members = sublayer.children_mut().unwrap();
    members.push(std::sync::Arc::new(inner_clip));
    members.append(children);
    sublayer.set_clips(true);
    children.extend([std::sync::Arc::new(outer_clip), std::sync::Arc::new(sublayer)]);
    art.set_clips(true);
    super::legacy_ai::expand_appearances(&mut doc, Default::default());

    let mut fills = vec![];
    doc.walk(|n| {
        if n.appearance.fill().is_some_and(|f| f.paint == fill) {
            fills.push(n.id);
        }
    });
    let [fill_id] = fills.as_slice() else { panic!("one fill: {fills:?}") };
    let fill_clips = clips(&doc, *fill_id);
    assert_eq!(fill_clips.len(), 2);
    assert_bounds(fill_clips[0], Rect::new(5.0, 0.0, 75.0, 80.0));
    assert_bounds(fill_clips[1], Rect::new(15.0, 0.0, 95.0, 70.0));
    let template_clips = clips(&doc, blue);
    assert_eq!(template_clips.len(), 2);
    assert_bounds(template_clips[0], outer);
    assert_bounds(template_clips[1], inner);
}

fn feathered_template_container(
    above: bool,
    group: bool,
) -> (vectorcraft_doc::Document, vectorcraft_doc::NodeId, vectorcraft_doc::NodeId, vectorcraft_doc::NodeId) {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::{Appearance, Effect, LayerColor, Node};

    let (mut doc, layer, blue) = dressed_layer("distort.transform", Sublayer::Template);
    let clip = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 70.0, 80.0)), Appearance::default());
    let mut inner = if group { Node::group(doc.alloc_id(), vec![]) } else { Node::layer(doc.alloc_id(), "Inner", LayerColor::Preset(2)) };
    let inner_id = inner.id;
    inner.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 2}), visible: true });
    let art = doc.node_mut(layer).unwrap();
    art.appearance.effects[0].params = json!({"moveH": 5});
    let children = art.children_mut().unwrap();
    if above {
        children.swap(0, 1);
    }
    *inner.children_mut().unwrap() = std::mem::take(children);
    children.extend([std::sync::Arc::new(clip), std::sync::Arc::new(inner)]);
    art.set_clips(true);
    (doc, layer, blue, inner_id)
}

#[test]
fn a_legacy_file_restores_template_sublayers_inside_surviving_layers() {
    use craft_geom::Rect;

    for above in [false, true] {
        let (mut doc, layer, blue, inner_id) = feathered_template_container(above, false);
        let outer = Rect::new(0.0, 0.0, 70.0, 80.0);
        super::legacy_ai::expand_appearances(&mut doc, Default::default());

        assert_eq!(doc.ancestry(inner_id).unwrap(), vec![layer, inner_id]);
        let ancestry = doc.ancestry(blue).unwrap();
        assert_eq!(ancestry[..2], [layer, inner_id]);
        let members = doc.node(inner_id).unwrap().children().unwrap();
        assert_eq!(members.len(), 2);
        assert_eq!(members[usize::from(!above)].id, ancestry[2]);
        let mut images = vec![];
        members[usize::from(above)].walk(&mut |n| {
            if matches!(n.kind, NodeKind::Image(_)) {
                images.push(n.id);
            }
        });
        let [image] = images.as_slice() else { panic!("one image: {images:?}") };
        let image_clips = clips(&doc, *image);
        assert_eq!(image_clips.len(), 1);
        assert_bounds(image_clips[0], Rect::new(5.0, 0.0, 75.0, 80.0));
        let template_clips = clips(&doc, blue);
        assert_eq!(template_clips.len(), 1);
        assert_bounds(template_clips[0], outer);
    }
}

#[test]
fn a_legacy_file_restores_template_sublayers_next_to_rasterized_groups() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node};

    for above in [false, true] {
        let (mut doc, layer, blue, image) = feathered_template_container(above, true);
        let square = |doc: &mut vectorcraft_doc::Document, rect| {
            Node::path(doc.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0))
        };
        let before = square(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0));
        let after = square(&mut doc, Rect::new(40.0, 40.0, 50.0, 50.0));
        let (before_id, after_id) = (before.id, after.id);
        doc.insert(Some(layer), 1, before).unwrap();
        doc.insert(Some(layer), usize::MAX, after).unwrap();
        super::legacy_ai::expand_appearances(&mut doc, Default::default());

        assert!(matches!(doc.node(image).unwrap().kind, NodeKind::Image(_)));
        let image_clips = clips(&doc, image);
        assert_eq!(image_clips.len(), 1);
        assert_bounds(image_clips[0], Rect::new(5.0, 0.0, 75.0, 80.0));
        let template_clips = clips(&doc, blue);
        assert_eq!(template_clips.len(), 1);
        assert_bounds(template_clips[0], Rect::new(0.0, 0.0, 70.0, 80.0));
        let members = doc.node(layer).unwrap().children().unwrap();
        assert_eq!(members.len(), 4);
        let order = if above { [before_id, blue, image, after_id] } else { [before_id, image, blue, after_id] };
        for (member, id) in members.iter().zip(order) {
            assert_eq!(doc.ancestry(id).unwrap()[1], member.id);
        }
    }
}

#[test]
fn a_legacy_file_leaves_out_template_art_hidden_by_an_empty_clip() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::{Appearance, LayerColor, Node};

    let (mut doc, layer, blue) = dressed_layer("distort.transform", Sublayer::Template);
    let template = doc.parent_of(blue).unwrap();
    let outer = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 80.0)), Appearance::default());
    let a = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 80.0)), Appearance::default());
    let b = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(50.0, 0.0, 90.0, 80.0)), Appearance::default());
    let mut clip = Node::group(doc.alloc_id(), vec![std::sync::Arc::new(a), std::sync::Arc::new(b)]);
    clip.extras_mut().clip_intersect = true;
    assert!(vectorcraft_render::effects::clip_outline(&clip).is_none());
    let mut inner = Node::layer(doc.alloc_id(), "Inner", LayerColor::Preset(2));
    let art = doc.node_mut(layer).unwrap();
    art.appearance.effects[0].params = json!({"moveH": 5});
    let children = art.children_mut().unwrap();
    let members = inner.children_mut().unwrap();
    members.push(std::sync::Arc::new(clip));
    members.append(children);
    inner.set_clips(true);
    children.extend([std::sync::Arc::new(outer), std::sync::Arc::new(inner)]);
    art.set_clips(true);
    super::legacy_ai::expand_appearances(&mut doc, Default::default());

    assert!(doc.node(blue).is_none());
    let template = doc.node(template).unwrap();
    assert!(template.is_template());
    assert!(template.visible);
    assert!(template.children().unwrap().is_empty());
}

/// The art of a template sublayer goes above the image that an effect makes of the layer around it
/// when only templates were above it, and below the image when other art was, also art above a
/// container of the template.
#[test]
fn a_legacy_file_keeps_template_sublayers_under_the_art_above_them() {
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    use vectorcraft_doc::{Effect, LayerColor, Node};

    let clear = [0.0, 1.0].map(|at| GradientStop { opacity: 0.0, ..GradientStop::new(at, Color::BLACK) });
    let clear = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, clear.to_vec()))));
    for above in [false, true] {
        let (mut doc, layer, blue) = dressed_layer("fill", Sublayer::Template);
        let mut inner = Node::layer(doc.alloc_id(), "Inner", LayerColor::Preset(2));
        let art = doc.node_mut(layer).unwrap();
        // The fill of a layer that holds only a template has no shape to paint.
        inner.appearance = std::mem::take(&mut art.appearance);
        art.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 2}), visible: true });
        let children = art.children_mut().unwrap();
        *inner.children_mut().unwrap() = vec![children.pop().unwrap()];
        children.insert(if above { 0 } else { children.len() }, std::sync::Arc::new(inner));
        if !above {
            // A group that holds only a template, hidden art, a path without paint and one with a
            // gradient of clear stops are no art above the first one.
            let bare = Node::path(
                doc.alloc_id(),
                craft_geom::shapes::rectangle(craft_geom::Rect::new(60.0, 40.0, 70.0, 50.0)),
                vectorcraft_doc::Appearance::default(),
            );
            let mut faded = doc.reid(&bare);
            faded.appearance.set_fill(clear.clone());
            let template = doc.node(doc.parent_of(blue).unwrap()).unwrap().clone();
            let more = doc.reid(&template);
            let group = Node::group(doc.alloc_id(), vec![std::sync::Arc::new(more)]);
            let green = doc.node(layer).unwrap().children().unwrap()[0].clone();
            let mut hidden = doc.reid(&green);
            hidden.visible = false;
            let more = [group, hidden, bare, faded].map(std::sync::Arc::new);
            doc.node_mut(layer).unwrap().children_mut().unwrap().extend(more);
        }
        super::legacy_ai::expand_appearances(&mut doc, Default::default());
        let members = doc.node(layer).unwrap().children().unwrap();
        let notes = doc.ancestry(blue).unwrap()[1];
        let at = members.iter().position(|c| c.id == notes).unwrap();
        assert_eq!((members.len(), at), if above { (2, 0) } else { (3, 1) }, "art above: {above}");
    }
}

/// The art of a template sublayer goes below the image that an effect makes of the layer around it
/// when that layer paints a fill or the stroke of its clipping path over its contents.
#[test]
fn a_legacy_file_keeps_template_sublayers_under_the_paint_of_the_layer_around_them() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    use vectorcraft_doc::{Appearance, Effect, Node};

    let clear = [0.0, 1.0].map(|at| GradientStop { opacity: 0.0, ..GradientStop::new(at, Color::BLACK) });
    let clear = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, clear.to_vec()))));
    // A gradient with only clear stops paints nothing (`faded`).
    for (fill, stroke, faded) in [(false, false, false), (true, false, false), (false, true, false), (false, false, true)] {
        let (mut doc, layer, blue) = dressed_layer("fill", Sublayer::Template);
        let paint = match (stroke, faded) {
            (true, _) => Paint::solid(Color::rgb(0.0, 0.0, 0.0)),
            (false, true) => clear.clone(),
            (false, false) => Paint::None,
        };
        let clip = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 70.0, 80.0)), Appearance::basic(Paint::None, paint, 2.0));
        let art = doc.node_mut(layer).unwrap();
        if !fill {
            art.appearance = Default::default();
        }
        if faded {
            art.appearance.set_fill(clear.clone());
        }
        art.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 2}), visible: true });
        art.children_mut().unwrap().insert(0, std::sync::Arc::new(clip));
        art.set_clips(true);
        super::legacy_ai::expand_appearances(&mut doc, Default::default());

        let (mut order, mut images) = (vec![], vec![]);
        doc.walk(|n| {
            if matches!(n.kind, NodeKind::Image(_)) {
                images.push(order.len());
            }
            order.push(n.id);
        });
        let [image] = images.as_slice() else { panic!("one image: {images:?}") };
        let at = order.iter().position(|id| *id == blue).unwrap();
        assert_eq!(at < *image, fill || stroke, "fill {fill}, stroke {stroke}, faded {faded}");
    }
}

/// Copies of a layer keep its hidden art. A template sublayer goes below them when hidden art was
/// above it and the file shows hidden art (`hiddenObjects`), and above them otherwise.
#[test]
fn a_legacy_file_keeps_template_sublayers_under_hidden_art_in_copies() {
    use vectorcraft_doc::{ImageBlob, ImageObject, Node};
    use vectorcraft_eps::HiddenObjects;

    let shown = [(false, HiddenObjects::Visible), (true, HiddenObjects::Visible), (true, HiddenObjects::Layer)];
    for (above, shown, image) in shown.into_iter().flat_map(|(above, shown)| [false, true].map(|image| (above, shown, image))) {
        let (mut doc, layer, blue) = dressed_layer("distort.transform", Sublayer::Template);
        let mut hidden = if image {
            let png = vectorcraft_render::Rendered { width: 2, height: 2, pixels: [90, 90, 90, 255].repeat(4) }.to_png().unwrap();
            doc.images.insert("gray".into(), ImageBlob::new("image/png", png));
            let xf = craft_geom::Affine::scale_non_uniform(10.0, 10.0);
            let image = ImageObject { key: "gray".into(), width: 2, height: 2, xf, link: None, placement: Default::default(), pixels: None };
            Node::new(doc.alloc_id(), NodeKind::Image(Box::new(image)))
        } else {
            doc.reid(&doc.node(layer).unwrap().children().unwrap()[0].clone())
        };
        hidden.visible = false;
        let art = doc.node_mut(layer).unwrap();
        art.appearance.effects[0].params = json!({"moveH": 5, "copies": 1});
        let children = art.children_mut().unwrap();
        children.insert(if above { children.len() } else { 0 }, std::sync::Arc::new(hidden));
        super::legacy_ai::expand_appearances(&mut doc, shown);

        let members = doc.node(layer).unwrap().children().unwrap();
        let notes = doc.ancestry(blue).unwrap()[1];
        let at = members.iter().position(|c| c.id == notes).unwrap();
        let below = above && shown == HiddenObjects::Visible;
        assert_eq!(at, if below { 0 } else { members.len() - 1 }, "hidden art above: {above}, {shown:?}, image: {image}");
        let mut kept = 0;
        doc.walk(|n| kept += usize::from(!n.visible && !n.is_template()));
        assert!(kept > 0, "the copies hold the hidden art");
    }
}

/// A brush can draw art in its own colors on a stroke whose gradient has only clear stops, so a
/// template sublayer stays below a brushed path.
#[test]
fn a_legacy_file_keeps_template_sublayers_under_a_brush_on_a_clear_gradient() {
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    use vectorcraft_doc::{Appearance, Effect, Node};

    let clear = [0.0, 1.0].map(|at| GradientStop { opacity: 0.0, ..GradientStop::new(at, Color::BLACK) });
    let clear = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, clear.to_vec()))));
    for brushed in [false, true] {
        let (mut doc, layer, blue) = dressed_layer("fill", Sublayer::Template);
        let mut look = Appearance::basic(Paint::None, clear.clone(), 2.0);
        look.stroke_mut().unwrap().brush = brushed.then(|| "3 pt. Round".into());
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(60.0, 40.0, 70.0, 50.0));
        let path = Node::path(doc.alloc_id(), square, look);
        let art = doc.node_mut(layer).unwrap();
        art.appearance = Default::default();
        art.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 2}), visible: true });
        art.children_mut().unwrap().push(std::sync::Arc::new(path));
        super::legacy_ai::expand_appearances(&mut doc, Default::default());

        let members = doc.node(layer).unwrap().children().unwrap();
        let notes = doc.ancestry(blue).unwrap()[1];
        let at = members.iter().position(|c| c.id == notes).unwrap();
        assert_eq!((members.len(), at), (2, usize::from(!brushed)), "brushed: {brushed}");
    }
}

/// The image that an effect makes of a hidden group in copies holds none of the group's hidden art,
/// so the template sublayer that was under that art goes above the copies.
#[test]
fn a_legacy_file_keeps_template_sublayers_above_the_images_of_hidden_groups() {
    use vectorcraft_doc::{Effect, Node};
    use vectorcraft_eps::HiddenObjects;

    let (mut doc, layer, blue) = dressed_layer("distort.transform", Sublayer::Template);
    let mut hidden = doc.reid(&doc.node(layer).unwrap().children().unwrap()[0].clone());
    hidden.visible = false;
    let id = doc.alloc_id();
    let art = doc.node_mut(layer).unwrap();
    art.appearance.effects[0].params = json!({"moveH": 5, "copies": 1});
    let children = art.children_mut().unwrap();
    let mut group = Node::group(id, std::mem::take(children));
    group.children_mut().unwrap().push(std::sync::Arc::new(hidden));
    group.visible = false;
    group.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 2}), visible: true });
    children.push(std::sync::Arc::new(group));
    super::legacy_ai::expand_appearances(&mut doc, HiddenObjects::Visible);

    let members = doc.node(layer).unwrap().children().unwrap();
    let notes = doc.ancestry(blue).unwrap()[1];
    assert_eq!(members.iter().position(|c| c.id == notes), Some(members.len() - 1));
}

/// A template sublayer stays between the art around it, under the stroke of a clipping path whose
/// own effect expands, also when an effect of the layer moves the clip.
#[test]
fn a_legacy_file_keeps_template_sublayers_under_the_stroke_of_an_expanded_clip() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Effect, Node};

    for look in LOOKS {
        let (mut doc, layer, blue) = dressed_layer(look, Sublayer::Template);
        let stroke = Paint::solid(Color::rgb(0.0, 0.0, 0.0));
        let mut clip =
            Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 70.0, 80.0)), Appearance::basic(Paint::None, stroke.clone(), 2.0));
        clip.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true });
        let red = Node::path(
            doc.alloc_id(),
            shapes::rectangle(Rect::new(50.0, 30.0, 75.0, 55.0)),
            Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0),
        );
        let red_id = red.id;
        let art = doc.node_mut(layer).unwrap();
        if let Some(effect) = art.appearance.effects.first_mut() {
            effect.params = json!({"moveH": 5});
        }
        let green = art.children().unwrap()[0].id;
        art.children_mut().unwrap().insert(0, std::sync::Arc::new(clip));
        art.children_mut().unwrap().push(std::sync::Arc::new(red));
        art.set_clips(true);
        super::legacy_ai::expand_appearances(&mut doc, Default::default());

        let (mut order, mut strokes) = (vec![], vec![]);
        doc.walk(|n| {
            if n.appearance.stroke().is_some_and(|s| s.paint == stroke) {
                strokes.push(order.len());
            }
            order.push(n.id);
        });
        let [stroke_at] = strokes.as_slice() else { panic!("{look}: one stroke: {strokes:?}") };
        let at = |id| order.iter().position(|n| *n == id).unwrap();
        assert!(at(green) < at(blue) && at(blue) < at(red_id) && at(red_id) < *stroke_at, "{look}: the template keeps its place");
        assert!(doc.is_visible(blue), "{look}");
        let template_clips = clips(&doc, blue);
        assert_eq!(template_clips.len(), 1, "{look}");
        assert_bounds(template_clips[0], Rect::new(5.0, 0.0, 75.0, 80.0));
    }
}

/// A template sublayer keeps the opacity and opacity mask of a group around it when an effect of the
/// layer around the group makes an image of it. One without opacity stays out of the file, also with
/// hidden objects written as visible.
#[test]
fn a_legacy_file_keeps_the_transparency_of_a_group_around_template_sublayers() {
    use vectorcraft_doc::{Effect, Node, OpacityMask};

    for opacity in [0.0, 0.5, 1.0] {
        let (mut doc, layer, blue) = dressed_layer("fill", Sublayer::Template);
        let template = doc.parent_of(blue).unwrap();
        let mut group = Node::group(doc.alloc_id(), vec![]);
        group.opacity = opacity;
        let mask = (*doc.node(layer).unwrap().children().unwrap()[0]).clone();
        group.extras_mut().mask = Some(Box::new(OpacityMask::new(doc.reid(&mask), false)));
        let art = doc.node_mut(layer).unwrap();
        art.appearance = Default::default();
        art.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 2}), visible: true });
        let children = art.children_mut().unwrap();
        *group.children_mut().unwrap() = vec![children.pop().unwrap()];
        children.push(std::sync::Arc::new(group));
        let file = super::encode::encode(&doc, "ai", &json!({"aiVersion": "7", "hiddenObjects": "visible"})).unwrap();
        assert_eq!(file_paths(&file).0.iter().any(is_blue), opacity > 0.0, "opacity {opacity}");
        super::legacy_ai::expand_appearances(&mut doc, Default::default());
        let kept = doc.node(template).unwrap();
        assert_eq!(kept.opacity, opacity);
        assert!(kept.extras().mask.is_some(), "opacity {opacity}");
    }
}

/// A template sublayer keeps the blending mode and opacity mask of each of the two groups around it
/// when an effect of the layer around them makes an image of both.
#[test]
fn a_legacy_file_keeps_the_blending_modes_and_masks_of_nested_groups_around_template_sublayers() {
    use std::sync::Arc;
    use vectorcraft_color::BlendMode;
    use vectorcraft_doc::{Effect, Node, OpacityMask};

    for masked in [false, true] {
        let (mut doc, layer, blue) = dressed_layer("fill", Sublayer::Template);
        let green = doc.node(layer).unwrap().children().unwrap()[0].clone();
        let mut held = doc.node_mut(layer).unwrap().children_mut().unwrap().pop().unwrap();
        for blend in [BlendMode::Multiply, BlendMode::Screen] {
            let mut group = Node::group(doc.alloc_id(), vec![held]);
            if masked {
                group.extras_mut().mask = Some(Box::new(OpacityMask::new(doc.reid(&green), blend == BlendMode::Screen)));
            } else {
                group.blend = blend;
            }
            held = Arc::new(group);
        }
        let art = doc.node_mut(layer).unwrap();
        art.appearance = Default::default();
        art.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 2}), visible: true });
        art.children_mut().unwrap().push(held);
        super::legacy_ai::expand_appearances(&mut doc, Default::default());

        let around: Vec<_> = doc.ancestry(blue).unwrap().into_iter().filter(|id| *id != blue).map(|id| doc.node(id).unwrap()).collect();
        let blends: Vec<_> = around.iter().map(|n| n.blend).filter(|b| *b != BlendMode::Normal).collect();
        assert_eq!(blends, if masked { vec![] } else { vec![BlendMode::Screen, BlendMode::Multiply] });
        let clips: Vec<_> = around.iter().filter_map(|n| n.extras().mask.as_ref().map(|m| m.clip)).collect();
        assert_eq!(clips, if masked { vec![true, false] } else { vec![] });
    }
}

/// A path without opacity still shapes the fill of the group around it: a template sublayer below
/// that group goes below the image made of them, and above it when the group has no fill.
#[test]
fn a_legacy_file_keeps_template_sublayers_under_a_fill_shaped_by_a_path_without_opacity() {
    use std::sync::Arc;
    use vectorcraft_doc::{Effect, Node};

    for filled in [false, true] {
        let (mut doc, layer, blue) = dressed_layer("fill", Sublayer::Template);
        let art = doc.node_mut(layer).unwrap();
        let appearance = std::mem::take(&mut art.appearance);
        art.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 2}), visible: true });
        let mut clear = doc.reid(&doc.node(layer).unwrap().children().unwrap()[0].clone());
        clear.opacity = 0.0;
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(clear)]);
        if filled {
            group.appearance = appearance;
        }
        doc.node_mut(layer).unwrap().children_mut().unwrap().push(Arc::new(group));
        super::legacy_ai::expand_appearances(&mut doc, Default::default());

        let (mut order, mut images) = (vec![], vec![]);
        doc.walk(|n| {
            if matches!(n.kind, NodeKind::Image(_)) {
                images.push(order.len());
            }
            order.push(n.id);
        });
        let [image] = images.as_slice() else { panic!("one image: {images:?}") };
        let at = order.iter().position(|id| *id == blue).unwrap();
        assert_eq!(at < *image, filled, "filled {filled}");
    }
}

/// Full Document in Export for Screens writes the same legacy `.ai` art as Export does for the art's
/// bounds.
#[test]
fn legacy_full_document_screens_export_draws_the_art_that_export_does() {
    let mut s = session_of(&dressed_layer("distort.transform", Sublayer::Template).0);
    let direct = b64(&s.execute("document.export", &json!({"format": "ai", "aiVersion": "7", "useArtboards": false})).unwrap());
    let screens = s.execute("document.exportForScreens", &json!({"fullDocument": true, "formats": [{"format": "ai", "aiVersion": "7"}]})).unwrap();
    let screens = b64(&screens["files"][0]);
    let operators = |bytes: &[u8]| bytes.split(|b| *b == b'\n').filter(|l| !l.starts_with(b"%")).map(<[u8]>::to_vec).collect::<Vec<_>>();
    assert_eq!(operators(&screens), operators(&direct));
    let imported = vectorcraft_eps::import(&screens).unwrap().document;
    let mut has_visible_path = false;
    imported.walk(|n| has_visible_path |= matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. }) && imported.is_visible(n.id));
    assert!(has_visible_path);
}

/// A document whose only art is in a template sublayer has no visible art to measure, whatever the
/// layer around it paints: Full Document and an export of the art's bounds refuse it as a legacy
/// `.ai` file, as they do in the other formats.
#[test]
fn legacy_exports_of_the_arts_bounds_refuse_only_template_art() {
    for look in LOOKS {
        let (mut doc, layer, _) = dressed_layer(look, Sublayer::Template);
        doc.node_mut(layer).unwrap().children_mut().unwrap().remove(0);
        let mut s = session_of(&doc);
        for format in [json!({"format": "ai", "aiVersion": "7"}), json!({"format": "png"})] {
            let screens = s.execute("document.exportForScreens", &json!({"fullDocument": true, "formats": [format]}));
            assert!(screens.unwrap_err().to_string().contains("no visible art"), "{look}: {format}");
        }
        let page = s.execute("document.export", &json!({"format": "ai", "aiVersion": "7", "useArtboards": false}));
        assert!(page.unwrap_err().to_string().contains("no visible art"), "{look}");
    }
}

/// A document whose one object is an instance of a symbol with the art of [`dressed_layer`]. → the
/// document, the instance and the blue square.
fn dressed_instance(look: &str, sublayer: Sublayer) -> (vectorcraft_doc::Document, vectorcraft_doc::NodeId, vectorcraft_doc::NodeId) {
    use vectorcraft_doc::{LayerColor, Node, Symbol};

    let (mut doc, _, blue) = dressed_layer(look, sublayer);
    let art = doc.layers.pop().unwrap();
    doc.symbols.push(Symbol { name: "S".into(), art, dynamic: false });
    let layer = Node::layer(doc.alloc_id(), "Instances", LayerColor::Preset(0));
    let layer_id = layer.id;
    doc.layers.push(std::sync::Arc::new(layer));
    let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: Default::default() });
    let id = instance.id;
    doc.insert(Some(layer_id), 0, instance).unwrap();
    (doc, id, blue)
}

/// A legacy version 7 `.ai` file writes symbol art as the document holds it, template sublayers
/// included. The art that an instance's own effect is expanded into, and an image flattened with the
/// instance under it, are drawn without them.
#[test]
fn a_legacy_file_expands_and_flattens_symbol_art_without_its_template_sublayers() {
    use vectorcraft_doc::{Effect, ImageBlob, ImageObject, Node};

    let blue = craft_geom::Rect::new(60.0, 40.0, 80.0, 60.0);
    let plain = legacy_paths(&dressed_instance("fill", Sublayer::Template).0);
    assert!(plain.iter().any(|(_, r, _)| (r.x0 - blue.x0).abs() < 0.01 && (r.y1 - blue.y1).abs() < 0.01), "{plain:?}");

    let expanded = |sublayer| {
        let (mut doc, id, _) = dressed_instance("fill", sublayer);
        let effect = Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true };
        doc.node_mut(id).unwrap().appearance.effects.push(effect);
        legacy_paths(&doc)
    };
    assert_eq!(expanded(Sublayer::Template), expanded(Sublayer::EmptyTemplate));
    assert_ne!(expanded(Sublayer::Art), expanded(Sublayer::EmptyTemplate));

    let flattened = |sublayer| {
        let (mut doc, _, _) = dressed_instance("fill", sublayer);
        let png = vectorcraft_render::Rendered { width: 2, height: 2, pixels: [90, 90, 90, 255].repeat(4) }.to_png().unwrap();
        doc.images.insert("gray".into(), ImageBlob::new("image/png", png));
        let xf = craft_geom::Affine::scale_non_uniform(50.0, 40.0);
        let image = ImageObject { key: "gray".into(), width: 2, height: 2, xf, link: None, placement: Default::default(), pixels: None };
        let mut image = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(image)));
        image.opacity = 0.5;
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), usize::MAX, image).unwrap();
        let bytes = super::encode::encode(&doc, "ai", &json!({"aiVersion": "7"})).unwrap();
        let read = vectorcraft_eps::import(&bytes).unwrap().document;
        read.images.values().map(|blob| blob.bytes.to_vec()).collect::<Vec<_>>()
    };
    let empty = flattened(Sublayer::EmptyTemplate);
    assert_eq!(empty.len(), 1);
    assert_eq!(flattened(Sublayer::Template), empty);
    assert_ne!(flattened(Sublayer::Art), empty);
}

/// The art that an instance's effect is expanded into leaves out the template sublayers of a symbol
/// that a repeat also shows, whose art keeps them.
#[test]
fn a_legacy_file_expands_an_instance_without_templates_when_a_repeat_shows_its_symbol() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Effect, Node, RepeatSpec};

    let (mut doc, id, _) = dressed_instance("fill", Sublayer::Template);
    std::sync::Arc::make_mut(&mut doc.symbols[0].art).appearance = Default::default();
    let source = doc.reid(&doc.node(id).unwrap().clone());
    let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![std::sync::Arc::new(source)], 5.0, 5.0)));
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), usize::MAX, repeat).unwrap();
    let effect = Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true };
    doc.node_mut(id).unwrap().appearance.effects.push(effect);
    assert!(matches!(doc.with_read_symbols_apart(), std::borrow::Cow::Owned(_)), "the instance and the repeat show the symbol apart");
    super::legacy_ai::expand_appearances(&mut doc, Default::default());

    let filled = |c: Color| {
        let mut found = 0;
        // The repeat is above the instance.
        doc.layers[0].children().unwrap()[0].walk(&mut |n| {
            found += usize::from(matches!(n.appearance.fill_paint(), Paint::Solid { color, .. } if color == c));
        });
        found
    };
    assert_eq!((filled(Color::rgb(0.0, 1.0, 0.0)), filled(Color::rgb(0.0, 0.0, 1.0))), (1, 0), "the green square and no template");
}

/// The guide path that takes the room of a template sublayer in the art of a symbol with 9-slice
/// guides is not in the art that an instance's effect is expanded into.
#[test]
fn a_legacy_file_expands_an_instance_with_nine_slice_guides_without_guide_paths() {
    use vectorcraft_doc::{Effect, SymbolNineSlice};

    let (mut doc, id, _) = dressed_instance("fill", Sublayer::Template);
    doc.set_symbol_nine_slice("S", Some(SymbolNineSlice::default()));
    let effect = Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true };
    doc.node_mut(id).unwrap().appearance.effects.push(effect);
    let mut read = 0;
    doc.without_template_sublayers().symbols[0].art.walk(&mut |n| read += usize::from(n.is_guide()));
    assert_eq!(read, 1, "the art that the effect reads has the guide path");
    super::legacy_ai::expand_appearances(&mut doc, Default::default());
    let mut expanded = 0;
    doc.walk(|n| expanded += usize::from(n.is_guide()));
    assert_eq!(expanded, 0, "guide paths in the expanded art");
}

/// Whether the art of the first symbol of `doc` holds the object `id`.
fn symbol_holds(doc: &vectorcraft_doc::Document, id: vectorcraft_doc::NodeId) -> bool {
    let mut holds = false;
    doc.symbols[0].art.walk(&mut |n| holds |= n.id == id);
    holds
}

/// An exported selection, in Export Selection and in Export for Screens, draws a symbol without its
/// template sublayers, and the document that the file carries for editing keeps their art. A legacy
/// version 7 `.ai` file, which carries no such document, leaves the art out.
#[test]
fn an_exported_selection_keeps_template_sublayers_for_editing_only() {
    for look in LOOKS {
        let [art, template, empty] = [Sublayer::Art, Sublayer::Template, Sublayer::EmptyTemplate].map(|s| dressed_instance(look, s));
        let blue = template.2;
        let export = |(doc, instance, _): &(vectorcraft_doc::Document, vectorcraft_doc::NodeId, vectorcraft_doc::NodeId), p: &Value| {
            let mut s = session_of(doc);
            s.execute("select.set", &json!({"ids": [instance.0]})).unwrap();
            let one = b64(&s.execute("document.exportSelection", p).unwrap());
            let screens = s.execute("document.exportForScreens", &json!({"selection": "one", "formats": [p]})).unwrap();
            [one, b64(&screens["files"][0])]
        };
        let native = |bytes: &[u8], format: &str| match format {
            "svg" => vectorcraft_format::base64_decode(&vectorcraft_svg::editing(std::str::from_utf8(bytes).unwrap()).unwrap().data).unwrap(),
            "eps" => vectorcraft_eps::native(bytes).unwrap(),
            _ => bytes.to_vec(),
        };
        for p in [json!({"format": "vectorcraft"}), json!({"format": "svg", "svg": {"preserveEditing": true}}), json!({"format": "eps"})] {
            for bytes in export(&template, &p) {
                let carried = vectorcraft_format::load(&native(&bytes, p["format"].as_str().unwrap())).unwrap();
                assert!(symbol_holds(&carried, blue), "{look}: {p} carries the template");
            }
        }
        let png = json!({"format": "png"});
        assert_eq!(export(&template, &png), export(&empty, &png), "{look}: the picture");
        // The operators of the file, without the comments, which hold the dates.
        let legacy = |part| {
            export(part, &json!({"format": "ai", "aiVersion": "7"}))
                .map(|bytes| bytes.split(|b| *b == b'\n').filter(|l| !l.starts_with(b"%")).map(<[u8]>::to_vec).collect::<Vec<_>>())
        };
        assert_eq!(legacy(&template), legacy(&empty), "{look}: version 7");
        assert_ne!(legacy(&art), legacy(&empty), "{look}: version 7 with an ordinary sublayer");
    }
}

/// Full Document in Export for Screens keeps template sublayers for editing and measures the
/// artboard without them.
#[test]
fn an_exported_full_document_keeps_template_sublayers_for_editing_only() {
    let (doc, _, blue) = dressed_layer("distort.transform", Sublayer::Template);
    let mut s = session_of(&doc);
    let screens = s.execute("document.exportForScreens", &json!({"fullDocument": true, "formats": [{"format": "vectorcraft"}]})).unwrap();
    let carried = vectorcraft_format::load(&b64(&screens["files"][0])).unwrap();
    assert!(carried.node(blue).is_some());
    let held = vectorcraft_render::encode::art_bounds(&dressed_layer("distort.transform", Sublayer::Art).0).unwrap();
    let page = carried.artboards[0].rect;
    assert!(page.width() < held.width() && page.height() < held.height());
}

/// The crop of an exported symbol instance leaves template sublayers out of its symbol art's
/// appearance, and the exported definition keeps them.
#[test]
fn symbol_instance_crops_leave_template_sublayers_out_of_symbol_art() {
    for look in LOOKS {
        let crop = |sublayer| {
            let (doc, id, blue) = dressed_instance(look, sublayer);
            let (exported, _) = super::export::isolated(&doc, &[id], "Part", Default::default()).unwrap();
            assert_eq!(symbol_holds(&exported, blue), sublayer != Sublayer::EmptyTemplate, "{look}: the exported symbol art");
            super::export::export_crop(&doc, &[id]).unwrap()
        };
        let [art, template, empty] = [Sublayer::Art, Sublayer::Template, Sublayer::EmptyTemplate].map(crop);
        assert_eq!(template, empty, "{look}: template art leaves the crop unchanged");
        assert_ne!(art, empty, "{look}: an ordinary sublayer counts");
    }
}

/// An instance of a symbol whose only art is in a template sublayer has no crop, with and without an
/// appearance that reads the sublayer, so it can't be exported alone, also from a clipping group.
#[test]
fn an_instance_of_template_art_alone_has_no_crop() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Node};

    for (dressed, clipped) in [(true, false), (false, false), (true, true), (false, true)] {
        for (sublayer, exported) in [(Sublayer::Art, true), (Sublayer::Template, false), (Sublayer::EmptyTemplate, false)] {
            let (mut doc, id, _) = dressed_instance("fill", sublayer);
            let art = Arc::make_mut(&mut doc.symbols[0].art);
            art.children_mut().unwrap().remove(0);
            if !dressed {
                art.appearance = Default::default();
            }
            if clipped {
                let region = craft_geom::shapes::rectangle(craft_geom::Rect::new(50.0, 30.0, 90.0, 70.0));
                let path = Arc::new(Node::path(doc.alloc_id(), region, Appearance::default()));
                let (group, clip) = (doc.alloc_id(), path.id);
                let members = Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap();
                let instance = members.remove(0);
                members.push(Arc::new(Node::new(group, NodeKind::Group { children: vec![path, instance], clip: true })));
                // The clipping path itself has the box of its region, also when it is one of a group.
                let box_of_clip = Some(craft_geom::Rect::new(50.0, 30.0, 90.0, 70.0));
                assert_eq!(super::export::export_crop(&doc, &[clip]), box_of_clip, "{sublayer:?}: the clipping path");
                assert_eq!(super::export::export_crop(&doc, &[clip, id]), box_of_clip, "{sublayer:?}: the clipping path and the instance");
                let mut grouped = doc.clone();
                let mask = grouped.alloc_id();
                let first = grouped.node_mut(group).unwrap().children_mut().unwrap().first_mut().unwrap();
                *first = Arc::new(Node::group(mask, vec![first.clone()]));
                assert_eq!(super::export::export_crop(&grouped, &[clip]), box_of_clip, "{sublayer:?}: a path of the clipping group");
            }
            let what = format!("{sublayer:?}, with a fill: {dressed}, in a clipping group: {clipped}");
            assert_eq!(super::export::isolated(&doc, &[id], "Part", Default::default()).is_some(), exported, "{what}");

            // CSS has a rule for the instance only when it draws. Alone and without one, it is an error.
            let mut s = session_of(&doc);
            let square = s.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
            let picked = json!({"ids": [id.0, square], "rasterize": true, "unnamed": true});
            for p in [json!({"scope": "all", "rasterize": true, "unnamed": true}), picked] {
                let css = s.execute("css.export", &p).unwrap();
                assert_eq!(css["rules"], 1 + usize::from(exported), "{what}: css.export {p}");
            }
            let alone = s.execute("css.export", &json!({"ids": [id.0], "rasterize": true, "unnamed": true}));
            assert_eq!(alone.is_ok(), exported, "{what}: css.export of the instance alone");
        }
    }
}

/// The bleed check measures symbol art without its template sublayers: art that ends at the trim edge
/// is short of the bleed although template art reaches past it, and symbol art that is all template
/// art draws nothing.
#[test]
fn the_bleed_check_measures_symbol_art_as_the_page_draws_it() {
    let short = |doc: &vectorcraft_doc::Document| super::pdf::short_of_bleed(doc, [9.0; 4], None, false);
    for (sublayer, count) in [(Sublayer::Art, 0), (Sublayer::Template, 1), (Sublayer::EmptyTemplate, 1)] {
        let mut doc = dressed_instance("fill", sublayer).0;
        // The green square ends at the right edge, and the blue one is past the bleed.
        doc.artboards[0].rect = craft_geom::Rect::new(0.0, 0.0, 30.0, 80.0);
        assert_eq!(short(&doc), count, "{sublayer:?}");
    }
    let mut doc = dressed_instance("fill", Sublayer::Template).0;
    std::sync::Arc::make_mut(&mut doc.symbols[0].art).children_mut().unwrap().remove(0);
    // The right edge is at the side of the square that measures an instance without art.
    doc.artboards[0].rect = craft_geom::Rect::new(-100.0, -100.0, vectorcraft_doc::SYMBOL_HALF, 100.0);
    assert_eq!(short(&doc), 0, "symbol art that is all template art");
}

/// 9-slice guides cut the box of all of a symbol's art, template art included. The bleed check
/// measures an instance where those guides place it, without the template art, which can also lie in
/// a symbol that the art shows.
#[test]
fn the_bleed_check_places_9_slice_art_by_the_box_with_the_template_art() {
    use craft_geom::{Affine, Point, Rect};
    use std::sync::Arc;
    use vectorcraft_doc::{Node, Symbol, SymbolNineSlice};

    // The green square lies in the top left cell, which keeps its size.
    let guides = SymbolNineSlice::new(0.3, 0.45, 0.1, 0.1).unwrap();
    for nested in [false, true] {
        for (sublayer, count) in [(Sublayer::Art, 0), (Sublayer::Template, 1)] {
            let (mut doc, id, _) = dressed_instance("fill", sublayer);
            let art = Arc::make_mut(&mut doc.symbols[0].art);
            art.appearance = Default::default();
            if nested {
                let notes = art.children_mut().unwrap().remove(1);
                let (group, inner) = (doc.alloc_id(), doc.alloc_id());
                doc.symbols.push(Symbol { name: "Notes".into(), art: Arc::new(Node::group(group, vec![notes])), dynamic: false });
                let shown = Node::new(inner, NodeKind::SymbolInstance { symbol: "Notes".into(), xf: Affine::IDENTITY });
                Arc::make_mut(&mut doc.symbols[0].art).children_mut().unwrap().push(Arc::new(shown));
            }
            doc.set_symbol_nine_slice("S", Some(guides));
            let wide = Affine::scale_non_uniform(3.0, 1.0);
            if let NodeKind::SymbolInstance { xf, .. } = &mut doc.node_mut(id).unwrap().kind {
                *xf = wide;
            }
            // The right edge of the page is where the page draws that of the green square.
            let edge = doc.symbol_slice_map("S", wide).unwrap().map_point(Point::new(30.0, 20.0)).x;
            assert!((edge - 50.0).abs() < 1e-6, "{sublayer:?}, nested: {nested}: {edge}");
            doc.artboards[0].rect = Rect::new(0.0, 0.0, edge, 80.0);
            assert_eq!(super::pdf::short_of_bleed(&doc, [9.0; 4], None, false), count, "{sublayer:?}, nested: {nested}");
        }
    }
}

/// Type in a missing font on a template sublayer, which no page draws, gives no substitution warning.
#[test]
fn template_type_in_a_missing_font_gives_no_substitution_warning() {
    use vectorcraft_doc::{CharStyle, Node, RepeatKind, RepeatSpec, TextObject};

    for look in ["none", "fill", "repeat"] {
        for (sublayer, warned) in [(Sublayer::Art, true), (Sublayer::Template, false)] {
            let (mut doc, layer, blue) = dressed_layer("fill", sublayer);
            if look != "fill" {
                doc.node_mut(layer).unwrap().appearance = Default::default();
            }
            let style = CharStyle { font_family: "No Such Font Family".into(), ..Default::default() };
            let text = TextObject::point(craft_geom::Point::new(40.0, 40.0), "x", style);
            *doc.node_mut(blue).unwrap() = Node::new(blue, NodeKind::Text(Box::new(text)));
            if look == "repeat" {
                // Its box places the copies of the square, so the repeat keeps the template layer.
                let source = std::mem::take(doc.node_mut(layer).unwrap().children_mut().unwrap());
                let center = craft_geom::Point::new(50.0, 40.0);
                let kind = RepeatKind::Radial { instances: 3, radius: 20.0, center, reverse_overlap: false, start_angle: 0.0, end_angle: 360.0 };
                let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec { kind, source }));
                doc.insert(Some(layer), 0, repeat).unwrap();
            }
            let named = |warnings: &[String]| warnings.iter().any(|w| w.contains("No Such Font Family"));
            for (format, params) in [("png", json!({})), ("pdf", json!({"preserveEditing": false})), ("eps", json!({}))] {
                let (_, warnings) = super::encode::encode_with_warnings(&doc, format, &params).unwrap();
                assert_eq!(named(&warnings), warned, "{format}, {sublayer:?}, look {look}: {warnings:?}");
            }
            let area = doc.artboards[0].rect;
            let (_, warnings) = crate::cmd::rasterfx::with_png_export_warnings(&doc, Default::default(), 0, area, None, |_| ());
            assert_eq!(named(&warnings), warned, "a picture, {sublayer:?}, look {look}: {warnings:?}");
        }
    }
}

/// The crop of an exported instance that has an effect leaves the template sublayer of its symbol out,
/// as the file does, also when an instance without one, which isn't exported, shows the symbol, on its
/// own or in a repeat that its box places. The CSS rule of the instance's picture has the crop's size.
#[test]
fn a_symbol_instance_crop_leaves_out_template_art_that_another_instance_keeps() {
    let crop = |sublayer, beside: &str| {
        let (mut doc, id, _) = dressed_instance("fill", sublayer);
        // Nothing in the symbol's art reads its template sublayer.
        std::sync::Arc::make_mut(&mut doc.symbols[0].art).appearance = Default::default();
        let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true };
        doc.node_mut(id).unwrap().appearance.effects.push(effect);
        if beside != "nothing" {
            let mut other = vectorcraft_doc::Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: Default::default() });
            if beside == "a repeat" {
                let spec = vectorcraft_doc::RepeatSpec::radial(vec![std::sync::Arc::new(other)], 3, Some(40.0));
                other = vectorcraft_doc::Node::new(doc.alloc_id(), NodeKind::Repeat(spec));
            }
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), 0, other).unwrap();
        }
        let css = session_of(&doc).execute("css.selection", &json!({"ids": [id.0], "rasterize": true})).unwrap()["css"].clone();
        (super::export::export_crop(&doc, &[id]).unwrap(), css)
    };
    let (empty, empty_css) = crop(Sublayer::EmptyTemplate, "nothing");
    let (art, art_css) = crop(Sublayer::Art, "nothing");
    assert_ne!(art, empty, "an ordinary sublayer counts");
    assert_ne!(art_css, empty_css, "an ordinary sublayer counts in the CSS rule");
    for beside in ["nothing", "an instance", "a repeat"] {
        let (template, template_css) = crop(Sublayer::Template, beside);
        assert_eq!(template, empty, "beside it: {beside}");
        assert_eq!(template_css, empty_css, "the CSS rule, beside it: {beside}");
    }
}

/// The crop of exported type that shows a symbol as an inline graphic goes by the file, which holds
/// the type alone: an effect on an instance that isn't exported reads the symbol without its template
/// sublayer, but the graphic keeps its place, and so do the letters after it.
#[test]
fn an_inline_graphic_crop_is_the_same_beside_an_instance_with_an_effect() {
    use vectorcraft_doc::{
        CharStyle, Node, TextObject,
        text::{InlineArt, TextRun},
    };

    let (mut doc, beside, _) = dressed_instance("fill", Sublayer::Template);
    // Nothing in the symbol's art reads its template sublayer.
    std::sync::Arc::make_mut(&mut doc.symbols[0].art).appearance = Default::default();
    let mut text = TextObject::point(craft_geom::Point::new(10.0, 50.0), "A", CharStyle::default());
    let style = text.runs[0].style.clone();
    let after = TextRun { text: "HOME".into(), ..text.runs[0].clone() };
    text.runs.extend([TextRun::inline(InlineArt::new("S"), style), after]);
    let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
    let id = text.id;
    doc.insert(Some(doc.layers[0].id), 0, text).unwrap();
    doc.resolve_inline_art();

    let alone = super::export::export_crop(&doc, &[id]).unwrap();
    let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true };
    doc.node_mut(beside).unwrap().appearance.effects.push(effect);
    assert_eq!(super::export::export_crop(&doc, &[id]), Some(alone));
}

/// A PDF of the art's bounds draws a layer's own appearance without its template sublayers, as the
/// bounds measure it.
#[test]
fn a_pdf_of_the_arts_bounds_leaves_out_template_sublayers() {
    for look in LOOKS {
        let [template, empty] = [Sublayer::Template, Sublayer::EmptyTemplate].map(|s| dressed_layer(look, s).0);
        let p = json!({"useArtboards": false});
        let page = |doc: &vectorcraft_doc::Document| super::pdf::art_page("document.export", doc, &p, Default::default()).unwrap().unwrap().0;
        let (drawn, without) = (page(&template), page(&empty));
        assert_eq!(drawn.artboards[0].rect, without.artboards[0].rect, "{look}");
        assert_eq!(super::encode::encode(&drawn, "png", &json!({})).unwrap(), super::encode::encode(&without, "png", &json!({})).unwrap(), "{look}");
        let notes = drawn.layers[0].children().unwrap()[1].clone();
        assert!(notes.is_template() && notes.children().unwrap().is_empty(), "{look}: the page holds no template art");
    }
}

/// Export As offers a native template file of a document whose only art is in a template sublayer
/// that a layer effect reads, as the file keeps that art, and no format that draws nothing of it.
#[test]
fn only_a_native_template_exports_template_sublayers_alone() {
    let (mut doc, layer, blue) = dressed_layer("distort.transform", Sublayer::Template);
    doc.node_mut(layer).unwrap().children_mut().unwrap().remove(0);
    for (format, exports) in [("template", true), ("png", false), ("svg", false), ("pdf", false)] {
        assert_eq!(super::encode::export_art_bounds(&doc, format).is_some(), exports, "{format}");
    }
    let file = super::encode::encode(&doc, "template", &json!({})).unwrap();
    assert!(vectorcraft_format::load(&file).unwrap().node(blue).is_some());
}

/// The bleed check of a PDF measures a group and symbol art without their template sublayers, which
/// the page does not draw.
#[test]
fn the_bleed_check_leaves_out_template_sublayers() {
    let grouped = |sublayer| {
        let (mut doc, layer, _) = dressed_layer("fill", sublayer);
        let id = doc.alloc_id();
        let layer = doc.node_mut(layer).unwrap();
        layer.appearance = Default::default();
        let held = layer.children_mut().unwrap();
        let group = vectorcraft_doc::Node::group(id, std::mem::take(held));
        held.push(std::sync::Arc::new(group));
        doc
    };
    let placed = |sublayer| dressed_instance("fill", sublayer).0;
    let short = |mut doc: vectorcraft_doc::Document| {
        // The blue square reaches the right edge.
        doc.artboards[0].rect = craft_geom::Rect::new(0.0, 0.0, 80.0, 80.0);
        super::pdf::short_of_bleed(&doc, [9.0; 4], None, false)
    };
    assert_eq!([Sublayer::Art, Sublayer::Template].map(|s| short(grouped(s))), [1, 0], "a group");
    assert_eq!([Sublayer::Art, Sublayer::Template].map(|s| short(placed(s))), [1, 0], "symbol art");
    // Symbol art that is all template art draws nothing. The right edge is at the side of the square
    // that measures an instance without art.
    let mut doc = placed(Sublayer::Template);
    std::sync::Arc::make_mut(&mut doc.symbols[0].art).children_mut().unwrap().remove(0);
    doc.artboards[0].rect = craft_geom::Rect::new(-100.0, -100.0, vectorcraft_doc::SYMBOL_HALF, 100.0);
    assert_eq!(super::pdf::short_of_bleed(&doc, [9.0; 4], None, false), 0, "symbol art that is all template art");
    // The same through another symbol, also when no fill reads the template sublayer.
    let instance = |symbol: &str| NodeKind::SymbolInstance { symbol: symbol.into(), xf: Default::default() };
    let outer = vectorcraft_doc::Node::new(doc.alloc_id(), instance("S"));
    doc.symbols.push(vectorcraft_doc::Symbol { name: "Outer".into(), art: std::sync::Arc::new(outer), dynamic: false });
    let placed = doc.layers[0].children().unwrap()[0].id;
    doc.node_mut(placed).unwrap().kind = instance("Outer");
    for fill in ["with a fill", "without a fill"] {
        // The right edge is at the side of the template art, then at the side of that square.
        for edge in [80.0, vectorcraft_doc::SYMBOL_HALF] {
            doc.artboards[0].rect = craft_geom::Rect::new(-100.0, -100.0, edge, 100.0);
            let short = super::pdf::short_of_bleed(&doc, [9.0; 4], None, false);
            assert_eq!(short, 0, "a symbol of a symbol that is all template art, {fill}, edge at {edge}");
        }
        std::sync::Arc::make_mut(&mut doc.symbols[0].art).appearance = Default::default();
    }
    // An ordinary sublayer that is hidden draws nothing either. Shown, its square reaches the edge.
    let sublayer = std::sync::Arc::make_mut(&mut doc.symbols[0].art).children_mut().unwrap();
    if let NodeKind::Layer { template, .. } = &mut std::sync::Arc::make_mut(&mut sublayer[0]).kind {
        *template = false;
    }
    std::sync::Arc::make_mut(&mut sublayer[0]).visible = false;
    assert_eq!(super::pdf::short_of_bleed(&doc, [9.0; 4], None, false), 0, "a symbol of a symbol that is all hidden art");
    std::sync::Arc::make_mut(&mut std::sync::Arc::make_mut(&mut doc.symbols[0].art).children_mut().unwrap()[0]).visible = true;
    doc.artboards[0].rect = craft_geom::Rect::new(0.0, 0.0, 80.0, 80.0);
    assert_eq!(super::pdf::short_of_bleed(&doc, [9.0; 4], None, false), 1, "a symbol of a symbol with art");
}

/// The pages of a PDF of the artboards draw a layer's own appearance, on the page and in symbol art,
/// without its template sublayers.
#[test]
fn pdf_pages_leave_out_template_sublayers() {
    for look in LOOKS {
        for dressed in [dressed_layer, dressed_instance] {
            let page = |sublayer| {
                let pdf = super::encode::encode(&dressed(look, sublayer).0, "pdf", &json!({"preserveEditing": false})).unwrap();
                let read = load::load_with("page.pdf", &pdf, &LoadOptions { native: false, ..Default::default() }).unwrap();
                // The PNG file also holds the PDF's creation date, so only its pixels are compared.
                image::load_from_memory(&super::encode::encode(&read.doc, "png", &json!({})).unwrap()).unwrap().to_rgba8()
            };
            let empty = page(Sublayer::EmptyTemplate);
            assert_eq!(page(Sublayer::Template), empty, "{look}");
            assert_ne!(page(Sublayer::Art), empty, "{look}: an ordinary sublayer is drawn");
        }
    }
}

/// The thumbnail that a PDF page carries draws a layer's own appearance, on the page and in symbol
/// art, without its template sublayers.
#[test]
fn pdf_page_thumbnails_leave_out_template_sublayers() {
    for look in LOOKS {
        for dressed in [dressed_layer, dressed_instance] {
            let picture = |sublayer| {
                let doc = dressed(look, sublayer).0;
                let opts = super::pdf::options("document.export", &doc, &json!({})).unwrap();
                super::pdf::thumbnails(&doc, &opts).unwrap().remove(0).rgb
            };
            let empty = picture(Sublayer::EmptyTemplate);
            assert_eq!(picture(Sublayer::Template), empty, "{look}");
            assert_ne!(picture(Sublayer::Art), empty, "{look}: an ordinary sublayer is drawn");
        }
    }
}

/// A black page whose opacity mask is the layer of [`dressed_layer`].
fn masked_page(look: &str, sublayer: Sublayer) -> vectorcraft_doc::Document {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, LayerColor, Node, OpacityMask};

    let mut doc = dressed_layer(look, sublayer).0;
    let art = doc.layers.pop().unwrap();
    let layer = Node::layer(doc.alloc_id(), "Masked", LayerColor::Preset(0));
    let layer_id = layer.id;
    doc.layers.push(std::sync::Arc::new(layer));
    let page = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 80.0));
    let mut page = Node::path(doc.alloc_id(), page, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    page.extras_mut().mask = Some(Box::new(OpacityMask::new((*art).clone(), true)));
    doc.insert(Some(layer_id), 0, page).unwrap();
    doc
}

/// Objects that share the art of an opacity mask share it in the shown art too. In nested masks a copy for
/// each object doubles the art at each level.
#[test]
fn shown_art_preserves_sharing_in_nested_opacity_masks() {
    use craft_geom::{Rect, shapes};
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node, OpacityMask};

    const LEVELS: usize = 16;
    let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
    let square = |doc: &mut vectorcraft_doc::Document| {
        let path = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0));
        Node::path(doc.alloc_id(), path, Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0))
    };
    let mut art = square(&mut doc);
    let leaf = art.id;
    for _ in 0..LEVELS {
        art.visible = false;
        let mask = OpacityMask::new(art, true);
        let children = [mask.clone(), mask].into_iter().map(|mask| Arc::new(square(&mut doc).with_mask(Some(Box::new(mask))))).collect();
        art = Node::group(doc.alloc_id(), children);
    }
    doc.insert(doc.default_layer(), 0, art).unwrap();

    let board = [doc.artboards[0].rect];
    for regions in [board.as_slice(), &[]] {
        let shown = shown_art(&doc, regions, HiddenArtwork::Omitted);
        let mut level = &shown.layers[0].children().unwrap()[0];
        for depth in 0..LEVELS {
            let [first, second] = level.children().unwrap().as_slice() else { panic!("expected two paths at level {depth}") };
            let first_art = &first.extras().mask.as_ref().unwrap().art;
            let second_art = &second.extras().mask.as_ref().unwrap().art;
            assert!(Arc::ptr_eq(first_art, second_art), "mask art at level {depth}");
            assert!(first_art.visible, "the root of the mask art at level {depth}");
            level = first_art;
        }
        assert_eq!(level.id, leaf);
    }
}

/// An object on the artboard shows nothing there when its opacity mask lies beside the artboard and hides what is
/// outside its art, as a mask with either Clip or Invert Mask on does. It shows without the mask when both are on or
/// off, when the mask is disabled, and in a file that leaves out opacity masks. The art of the mask counts also when
/// it is in layers.
#[test]
fn shown_art_drops_objects_hidden_by_an_opacity_mask_outside_the_artboard() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, LayerColor, Node, OpacityMask};

    let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
    let square = |doc: &mut vectorcraft_doc::Document, x| {
        let path = shapes::rectangle(Rect::new(x, 10.0, x + 10.0, 20.0));
        Node::path(doc.alloc_id(), path, Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0))
    };
    let beside = square(&mut doc, 110.0);
    let mut in_layers = square(&mut doc, 110.0);
    for name in ["Sublayer", "Layer"] {
        let mut layer = Node::layer(doc.alloc_id(), name, LayerColor::Preset(0));
        layer.children_mut().unwrap().push(std::sync::Arc::new(in_layers));
        in_layers = layer;
    }
    let cases =
        [(true, false, false, false), (true, true, false, true), (true, false, true, true), (false, false, false, true), (false, true, false, false)];
    let mut objects = vec![];
    for (art, place) in [(beside, "alone"), (in_layers, "in layers")] {
        for (clip, invert, disabled, stays) in cases {
            let mut object = square(&mut doc, 10.0);
            objects.push((object.id, stays, format!("mask art {place}, clip {clip}, invert {invert}, disabled {disabled}")));
            object.extras_mut().mask = Some(Box::new(OpacityMask { invert, disabled, ..OpacityMask::new(art.clone(), clip) }));
            doc.insert(doc.default_layer(), usize::MAX, object).unwrap();
        }
    }
    for masked in [true, false] {
        let shown = super::export::shown_art_in(&doc, &[doc.artboards[0].rect], HiddenArtwork::Omitted, masked);
        for (id, stays, what) in &objects {
            let object = shown.node(*id);
            assert_eq!(object.is_some(), *stays || !masked, "masks drawn {masked}, {what}");
            if let Some(object) = object {
                assert!(object.extras().mask.is_none(), "masks drawn {masked}, {what}");
            }
        }
    }
}

/// The check for incomplete effects looks at the art over the areas of an image, at all art when the areas are not
/// given, and at none when the list is empty.
#[test]
fn an_incomplete_effect_is_looked_for_in_the_given_areas_or_in_the_whole_document() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Effect, Node};
    use vectorcraft_render::effects::INCOMPLETE_EFFECTS;

    let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
    let square = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0));
    let mut square = Node::path(doc.alloc_id(), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    square.appearance.effects.push(Effect { id: "plugin.test.engine.exportabsent".into(), params: json!({}), visible: true });
    doc.insert(doc.default_layer(), 0, square).unwrap();

    let [over, beside] = [0.0, 50.0].map(|x| [Rect::new(x, 0.0, x + 50.0, 50.0)]);
    for (areas, want) in [(None, 1), (Some(over.as_slice()), 1), (Some(beside.as_slice()), 0), (Some(&over[..0]), 0)] {
        let mut warnings = vec![];
        super::export::note_incomplete_effects(&doc, areas, super::HeldArt::default(), &mut warnings);
        assert_eq!(warnings, vec![INCOMPLETE_EFFECTS; want], "{areas:?}");
    }
}

/// Turns the template layers of `doc` into ordinary layers whose Print option is off.
fn with_print_off(mut doc: vectorcraft_doc::Document) -> vectorcraft_doc::Document {
    let is_template = |n: &vectorcraft_doc::Node| matches!(n.kind, NodeKind::Layer { template: true, .. });
    assert!(doc.any_node(is_template), "a layer to change");
    doc.edit_nodes_where(is_template, |n| {
        if let NodeKind::Layer { template, printable, .. } = &mut n.kind {
            (*template, *printable) = (false, false);
        }
    });
    doc
}

/// The thumbnail of a PDF page leaves out a layer that does not print, also in the art of a symbol, a
/// pattern tile and an opacity mask, as the page does. It shows the layer when the page has it, with
/// the option to include non-printing layers or to create PDF layers on.
#[test]
fn pdf_page_thumbnails_leave_out_the_layers_that_do_not_print_in_art_the_page_uses() {
    type Made = fn(&str, Sublayer) -> vectorcraft_doc::Document;
    let places: [(&str, Made); _] = [
        ("a layer", |look, sublayer| dressed_layer(look, sublayer).0),
        ("a symbol", |look, sublayer| dressed_instance(look, sublayer).0),
        ("a pattern tile", |_, sublayer| patterned_doc(sublayer)),
        ("an opacity mask", masked_page),
    ];
    let picture = |doc: &vectorcraft_doc::Document, params: &Value| {
        let opts = super::pdf::options("document.export", doc, params).unwrap();
        super::pdf::thumbnails(doc, &opts).unwrap().remove(0).rgb
    };
    let mut wrong = vec![];
    for (place, made) in places {
        for look in LOOKS {
            let unprinted = with_print_off(made(look, Sublayer::Template));
            let [all, none] = [Sublayer::Art, Sublayer::EmptyTemplate].map(|sublayer| picture(&made(look, sublayer), &json!({})));
            assert_ne!(all, none, "{place}, {look}: an ordinary sublayer is drawn");
            for (params, want) in [(json!({}), &none), (json!({"includeNonPrinting": true}), &all), (json!({"createLayers": true}), &all)] {
                if picture(&unprinted, &params) != *want {
                    wrong.push(format!("{place}, {look}, {params}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A page shows an object with a raster effect as an image of all its art, with the layers that do not
/// print. The thumbnail shows them in that image too, and leaves them out of an instance of the same
/// symbol without the effect.
#[test]
fn a_pdf_page_thumbnail_shows_unprinted_layers_only_in_the_images_of_raster_effects() {
    use vectorcraft_doc::{Effect, Node};

    let mut doc = with_print_off(dressed_instance("fill", Sublayer::Template).0);
    // The art has no fill of its own, so the square on the sublayer is blue.
    std::sync::Arc::make_mut(&mut doc.symbols[0].art).appearance = Default::default();
    doc.artboards[0].rect = craft_geom::Rect::new(0.0, 0.0, 200.0, 80.0);
    let mut blurred = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: craft_geom::Affine::translate((100.0, 0.0)) });
    blurred.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 1}), visible: true });
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, blurred).unwrap();

    let opts = super::pdf::options("document.export", &doc, &json!({})).unwrap();
    let page = super::pdf::thumbnails(&doc, &opts).unwrap().remove(0);
    let squares = [(20.0, 20.0), (70.0, 50.0), (120.0, 20.0), (170.0, 50.0)].map(|at| thumbnail_color(&page, 200.0, at));
    assert_eq!(squares, ["green", "white", "green", "blue"]);
}

/// The color of `page`, the thumbnail of a page that is `width` pt wide, at the point `(x, y)` of the page.
fn thumbnail_color(page: &vectorcraft_pdf::Thumbnail, width: f64, (x, y): (f64, f64)) -> &'static str {
    let scale = f64::from(page.width) / width;
    let at = ((y * scale) as usize * page.width as usize + (x * scale) as usize) * 3;
    let [r, g, b] = [page.rgb[at], page.rgb[at + 1], page.rgb[at + 2]];
    if r > 200 && g > 200 && b > 200 {
        "white"
    } else if b > r.max(g) {
        "blue"
    } else if g > r.max(b) {
        "green"
    } else {
        "another color"
    }
}

/// The colors that the page thumbnail of `doc`, a page that is 100 pt wide, has at `points`: in a PDF without the layers
/// that do not print, in one that includes them and in one with PDF layers.
fn thumbnail_colors(doc: &vectorcraft_doc::Document, points: [(f64, f64); 2]) -> [[&'static str; 2]; 3] {
    [json!({}), json!({"includeNonPrinting": true}), json!({"createLayers": true})].map(|params| {
        let opts = super::pdf::options("document.export", doc, &params).unwrap();
        let page = super::pdf::thumbnails(doc, &opts).unwrap().remove(0);
        points.map(|at| thumbnail_color(&page, 100.0, at))
    })
}

/// The thumbnail of a PDF page leaves out a layer that does not print in a placed file, also in the art of a symbol, a
/// pattern tile and an opacity mask of that file, as the page does. It shows the layer when the page has it.
#[test]
fn pdf_page_thumbnails_leave_out_the_layers_that_do_not_print_in_a_placed_file() {
    use craft_geom::{Affine, Rect};
    use vectorcraft_doc::{Document, ImageBlob, LinkInfo, Node, NodeId, PlacedDocument};

    let plain = |mut doc: Document| {
        // The art has no fill of its own, so the square on the sublayer is blue.
        for art in doc.layers.iter_mut().chain(doc.symbols.iter_mut().map(|s| &mut s.art)) {
            std::sync::Arc::make_mut(art).appearance = Default::default();
        }
        doc
    };
    // A black page that shows in the two squares of its opacity mask.
    let mut masked = masked_page("fill", Sublayer::Template);
    let page = std::sync::Arc::make_mut(&mut std::sync::Arc::make_mut(&mut masked.layers[0]).children_mut().unwrap()[0]);
    let mask = page.extras_if_any().unwrap().mask.as_mut().unwrap();
    std::sync::Arc::make_mut(&mut mask.art).appearance.set_fill(vectorcraft_color::Paint::solid(vectorcraft_color::Color::WHITE));
    // In each file, a point on a square that prints and one on the square that does not.
    let squares = [(20.0, 20.0), (70.0, 50.0)];
    for (i, (place, file, points, want)) in [
        ("a layer", plain(dressed_layer("fill", Sublayer::Template).0), squares, ["green", "blue"]),
        ("a symbol", plain(dressed_instance("fill", Sublayer::Template).0), squares, ["green", "blue"]),
        ("a pattern tile", patterned_doc(Sublayer::Template), [(42.0, 42.0), (50.0, 50.0)], ["green", "blue"]),
        ("an opacity mask", masked, squares, ["another color", "another color"]),
    ]
    .into_iter()
    .enumerate()
    {
        let file = with_print_off(file);
        let frame = Rect::new(0.0, 0.0, 100.0, 80.0);
        let p = PlacedDocument {
            link: LinkInfo::new("unprinted.vectorcraft"),
            key: format!("engine-thumbnail-unprinted-{i}"),
            bounding: false,
            page_box: Default::default(),
            width: frame.width(),
            height: frame.height(),
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let blob = ImageBlob::new("application/json", format!("unprinted {i}").into_bytes());
        let art = Node::group(NodeId(90), file.layers.clone());
        vectorcraft_doc::placed_document::prime(&p, blob.bytes.clone(), (file, art, frame));
        let mut doc = Document::new(100.0, 80.0);
        doc.images.insert(p.key.clone(), blob);
        let placed = Node::new(doc.alloc_id(), NodeKind::PlacedDocument(Box::new(p)));
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, placed).unwrap();
        assert_eq!(thumbnail_colors(&doc, points), [[want[0], "white"], want, want], "{place}");
    }
}

/// The thumbnail of a PDF page leaves out a layer that does not print in the art of a brush, as the page does. It shows
/// the layer when the page has it.
#[test]
fn pdf_page_thumbnails_leave_out_the_layers_that_do_not_print_in_brush_art() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node};

    // A tile of 20 by 20 pt with a blue square in the middle and green ones in two corners.
    let tile = with_print_off(patterned_doc(Sublayer::Template));
    let art = Node::clone(&tile.patterns[0].art[0]);
    let mut doc = vectorcraft_doc::Document::new(100.0, 80.0);
    let kind = BrushKind::Art(ArtBrush { art, colorization: Colorization::None, ..Default::default() });
    vectorcraft_brush::store(&mut doc, &[Brush { name: "Noted".into(), kind }]);
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some("Noted".into());
    // The brush stretches the tile to the length of the line: 4 pt along the line for each pt of the tile.
    let [from, to] = [10.0, 90.0].map(|x| craft_geom::Point::new(x, 40.0));
    let line = Node::path(doc.alloc_id(), craft_geom::shapes::line(from, to), look);
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, line).unwrap();
    // The green square is at 0 to 5 pt of the tile, on one side of the line, and the blue one at 8 to 13 pt.
    let colors = thumbnail_colors(&doc, [(20.0, 32.5), (52.0, 40.5)]);
    assert_eq!(colors, [["green", "white"], ["green", "blue"], ["green", "blue"]]);
}

/// The document an EPS carries for editing keeps the art of its template sublayers.
#[test]
fn an_eps_carries_its_template_sublayers_for_editing() {
    let (doc, _, blue) = dressed_layer("fill", Sublayer::Template);
    let bytes = super::encode::encode(&doc, "eps", &json!({})).unwrap();
    let carried = vectorcraft_format::load(&vectorcraft_eps::native(&bytes).unwrap()).unwrap();
    let square = carried.node(blue).and_then(|n| n.geometric_bounds());
    assert_eq!(square, Some(craft_geom::Rect::new(60.0, 40.0, 80.0, 60.0)));
}

/// The editing copy of a `.ai` file and an EPS draws a layer's own appearance as the page does,
/// without its template sublayers, which it keeps. The layers of a `.ai` file match its page and are
/// used when they are compared with it.
#[test]
fn an_editing_copy_with_template_sublayers_matches_the_page() {
    use vectorcraft_doc::{Document, Node};

    // The boxes of the paths that print, to a tenth of a point, and those of the paths in the layer
    // `Notes`, which is a template layer.
    fn read(n: &Node, in_notes: bool, boxes: &mut [Vec<[i64; 4]>; 2]) {
        let notes = n.name.as_deref() == Some("Notes");
        assert!(!notes || n.is_template(), "Notes stays a template layer");
        let in_notes = in_notes || notes;
        if let (NodeKind::Path { .. }, Some(b)) = (&n.kind, n.geometric_bounds()) {
            boxes[usize::from(in_notes)].push([b.x0, b.y0, b.x1, b.y1].map(|v| (v * 10.0).round() as i64));
        }
        for c in n.children().into_iter().flatten() {
            read(c, in_notes, boxes);
        }
    }
    let open = |doc: &Document, format: &str| {
        let params = if format == "eps" { json!({"editableEps": true, "cmykPostScript": false}) } else { json!({}) };
        let bytes = super::encode::encode(doc, format, &params).unwrap();
        let (doc, notes) = if format == "eps" {
            let r = vectorcraft_eps::import_trusting(&bytes, true, true).unwrap();
            (r.document, r.warnings)
        } else {
            // With the page's box chosen, the layers are compared with the page.
            let opts = LoadOptions { native: false, explicit_crop_box: true, ..Default::default() };
            let r = load::load_with("a.ai", &bytes, &opts).unwrap();
            (r.doc, r.warnings)
        };
        let mut boxes = [vec![], vec![]];
        doc.layers.iter().for_each(|l| read(l, false, &mut boxes));
        let [printed, held] = boxes;
        (printed, held, notes)
    };
    for look in LOOKS {
        // The green square, which the page scales about its own center, and the template's blue one,
        // which the canvas scales about the center of both, (45, 35).
        let (green, blue) = if look == "fill" { ([100, 100, 300, 300], [600, 400, 800, 600]) } else { ([150, 150, 250, 250], [525, 375, 625, 475]) };
        for format in ["ai", "eps"] {
            let [template, empty] = [Sublayer::Template, Sublayer::EmptyTemplate].map(|s| open(&dressed_layer(look, s).0, format));
            // The layers are used. An EPS can come in on another page origin, so the blue square is
            // measured from the green one.
            let (x, y) = template.0.first().map_or((0, 0), |b| (b[0] - green[0], b[1] - green[1]));
            let held: Vec<_> = template.1.iter().map(|b| [b[0] - x, b[1] - y, b[2] - x, b[3] - y]).collect();
            assert_eq!(held, [blue], "{look}, {format}: the template's art, {:?}", template.2);
            assert_eq!(template.0, empty.0, "{look}, {format}: the art that prints");
            // A note says how much the layers differ from the page.
            assert_eq!(template.2, empty.2, "{look}, {format}: the template adds no difference");
        }
    }
}

#[test]
fn new_files_never_replace_a_file() {
    let d = tmp_dir("new-file");
    let path = d.join("Brand.ase").to_string_lossy().to_string();
    let _ = std::fs::remove_file(&path);
    write_new_file(&path, b"first").unwrap();
    let e = write_new_file(&path, b"second").unwrap_err().to_string();
    assert!(e.starts_with(&format!("{path}: ")), "{e}");
    assert_eq!(std::fs::read(&path).unwrap(), b"first");
    let _ = std::fs::remove_dir_all(d);
}

/// A CMYK TIFF with an alpha channel, chunky or planar, converts its inks through the CMYK profile
/// it embeds, and through the active color settings with a damaged one or none.
#[test]
fn cmyk_tiffs_with_alpha_convert_through_their_profile() {
    use super::tests_psdread::{black_ink_only_profile, near};
    let icc = black_ink_only_profile();
    let mut broken = icc.clone();
    broken[36] = b'x';
    // Cyan, then black ink at 128 of 255 (L 49.8, sRGB gray 118), then no ink.
    let none = vec![0; 6];
    let channels = [vec![255, 0, 0, 0, 0, 0], none.clone(), none, vec![0, 128, 0, 0, 0, 0], vec![255, 255, 0, 255, 255, 255]];
    for planar in [false, true] {
        let tiff = hand_tiff(5, 8, &[2], planar, &channels);
        let read = |bytes: &[u8]| {
            let (stored, _, px) = stored_pixels("a CMYK TIFF with alpha", &raster_image(bytes).unwrap());
            assert_eq!(stored, None, "the pixels are sRGB");
            px.to_rgba8()
        };
        let px = read(&tiff_with_icc(&tiff, &icc));
        let [cyan, gray, clear] = [0, 1, 2].map(|x| px.get_pixel(x, 0).0);
        assert!(near(cyan, [255; 4], 1), "planar {planar}: the profile's cyan prints nothing: {cyan:?}");
        assert!(near(gray, [118, 118, 118, 255], 2), "planar {planar}: {gray:?}");
        assert_eq!(clear[3], 0);
        let active = read(&tiff);
        assert!(active.get_pixel(0, 0).0[0] < 128, "cyan in the active settings: {:?}", active.get_pixel(0, 0));
        assert!(read(&tiff_with_icc(&tiff, &broken)) == active, "planar {planar}: a damaged profile");
    }
}

/// With `importer` named, a file up to the importer's limit is read whole and a larger one is an
/// error, whatever its content.
#[test]
fn read_path_for_a_named_importer_stops_at_the_limit() {
    let limit = vectorcraft_plugins::import::MAX_INPUT_BYTES as u64;
    let dir = tmp_dir("read-path-limit");
    let path = dir.join("drawing.tuv");
    let name = path.to_string_lossy().into_owned();
    let named = json!({"importer": "plugin.test.notinstalled"});
    let sized = |len: u64| {
        std::fs::write(&path, b"\x89PNG\r\n\x1a\n").unwrap();
        std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(len).unwrap();
    };
    for len in [8, 64 << 10, 70_000, limit] {
        sized(len);
        assert_eq!(importer::read_path(&name, &named).unwrap().len() as u64, len);
    }
    sized(limit + 1);
    let e = importer::read_path(&name, &named).unwrap_err();
    assert!(e.to_string().contains("larger than") && e.to_string().contains("drawing.tuv"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}
