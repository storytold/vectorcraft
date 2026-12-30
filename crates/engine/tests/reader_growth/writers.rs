//! The objects and the memory that writing a document takes stay within the limit on generated objects.
//!
//! Effects, symbols, blends, repeats, patterns and brushes multiply each other, so a document of a few
//! objects can stand for many millions. A writer has to stop at the limit
//! ([`vectorcraft_doc::live::MAX_GENERATED`]) while it makes them: counting them afterwards is too late.
//!
//! Each test here writes one such document with every exporter, Save and the commands that make plain
//! art of the selection. A number sets how many copies an effect in the document makes. The document is
//! written with two numbers of copies that both take it past a limit lowered to [`LIMIT`]. The second
//! makes four times the copies, so a writer that stops in time takes about the same for both, and one
//! that makes the copies first takes about four times as much.
//!
//! A test names the writers that still pass the limit with its document. It also fails when one of them
//! no longer does, so that the name is removed with the fix. The raster exports, and the previews in
//! other files, are not checked: the renderer limits the art it draws by its path elements.

use std::sync::Arc;

use craft_geom::{Affine, Rect, shapes};
use serde_json::json;
use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization, Scatter};
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientSpread, GradientStop, Paint};
use vectorcraft_doc::live::{MAX_GENERATED, max_generated, with_max_generated};
use vectorcraft_doc::repeater::BoundaryDistortion;
use vectorcraft_doc::{
    Appearance, AppearanceItem, BlendSpacing, BlendSpec, Document, Effect, FillLayer, Node, NodeKind, PatternDef, RepeatKind, RepeatSpec,
    StrokeLayer, Symbol,
};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::expand::FILLS_INCOMPLETE;
use vectorcraft_engine::cmd::{APPEARANCE_INCOMPLETE, fileio};
use vectorcraft_flatten::testing::EFFECT_INCOMPLETE;
use vectorcraft_render::effects::TILES_TOO_DETAILED;

use crate::counting::Counts;
use crate::{measuring, set_up};

/// The limit on generated objects that the documents are written with.
const LIMIT: usize = 3_000;

/// The copies of each square that fit the limit in every document, and two numbers that do not.
const FITS: usize = 2;
const PAST: [usize; 2] = [100, 400];

/// The most times the objects or the memory that the second number of copies may take: in proportion
/// to the copies is 4. Work that does not grow past the limit's worth is never too much.
const MOST_GROWTH: f64 = 2.0;

/// The memory that [`LIMIT`] objects take, with room to spare: work that holds less is not too much.
const LIMIT_BYTES: usize = LIMIT * 2048;

/// The memory that drawing the most copies of one image takes, with room to spare. The copies past the
/// limit are drawn into one image for each object.
const DRAWN_BYTES: usize = 16 << 20;

/// Save to a native file, and the commands that make plain art of the selection.
const COMMANDS: [&str; 4] = ["document.save", "object.expand", "effect.expandAppearance", "object.flattenTransparency"];

/// The formats that hold drawn art, and [`COMMANDS`]. `svgz` and `template` are written as `svg` and
/// `vectorcraft` are.
fn writers() -> impl Iterator<Item = &'static str> {
    let same = ["txt", "svgz", "template"];
    fileio::FORMATS.iter().filter(move |f| f.write && !f.raster && !same.contains(&f.id)).map(|f| f.id).chain(COMMANDS)
}

/// What writing one document took: the objects made, and the most bytes held at once.
struct Work {
    objects: usize,
    peak: usize,
    /// Why it was refused, if it was.
    refused: Option<String>,
}

/// Writes `doc` in the format `writer`, or runs that command of [`COMMANDS`] with everything selected.
fn write(doc: Document, writer: &str) -> Work {
    let mut s = Session::new();
    s.add_document(doc.clone(), None);
    s.execute("select.all", &json!({})).unwrap();
    if writer == "effect.expandAppearance" {
        // The command takes only objects with an effect, fill or stroke of their own to expand.
        s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveV": 1}})).unwrap();
    }
    let dir = vectorcraft_testkit::TempDir::new("writer-growth");
    let params = match writer {
        "document.save" => json!({"path": dir.join("saved.vectorcraft"), "preview": false}),
        "vectorcraft" => json!({"preview": false}),
        "eps" => json!({"previewFormat": "none", "thumbnails": false, "useArtboards": true}),
        _ => json!({}),
    };
    let counts = Counts::start();
    let done = with_max_generated(LIMIT, || {
        if COMMANDS.contains(&writer) { s.execute(writer, &params).map(|_| ()) } else { fileio::encode(&doc, writer, &params).map(|_| ()) }
    });
    Work { objects: counts.objects(), peak: counts.peak(), refused: done.err().map(|e| e.to_string()) }
}

/// Whether `writer` makes more than the limit of the documents that `doc` gives, or holds more than
/// `most_bytes` for them, and what it took.
fn passes_the_limit(doc: fn(usize) -> Document, writer: &str, most_bytes: usize) -> (bool, String) {
    // What the process makes once is made here, by a document that fits.
    let fits = write(doc(FITS), writer);
    assert_eq!(fits.refused, None, "{writer} with {FITS} copies");
    let [small, large] = PAST.map(|copies| {
        let work = write(doc(copies), writer);
        // These commands refuse art past the limit when they can change nothing else. The others leave
        // its effects out.
        let expected = |e: &str| match writer {
            "object.flattenTransparency" => e.contains(EFFECT_INCOMPLETE),
            "object.expand" | "effect.expandAppearance" => e.contains(APPEARANCE_INCOMPLETE),
            _ => false,
        };
        assert!(work.refused.as_deref().is_none_or(expected), "{writer} with {copies} copies: {:?}", work.refused);
        work
    });
    let grows = |small: usize, large: usize, most: usize| large > most && large as f64 > MOST_GROWTH * small as f64;
    let over = grows(small.objects, large.objects, LIMIT) || grows(small.peak, large.peak, most_bytes);
    let took = |w: &Work| format!("{} objects and {} KiB", w.objects, w.peak >> 10);
    (over, format!("{writer}: {} for {} copies, {} for {}", took(&small), PAST[0], took(&large), PAST[1]))
}

/// Draws on the calling thread alone until dropped: each drawing thread keeps memory of its own, so
/// their number would change what is measured.
struct OneThread(Option<u16>);

impl OneThread {
    fn start() -> Self {
        let before = vectorcraft_render::default_threads_override();
        vectorcraft_render::set_default_threads(Some(0));
        Self(before)
    }
}

impl Drop for OneThread {
    fn drop(&mut self) {
        vectorcraft_render::set_default_threads(self.0);
    }
}

/// Writes the documents that `doc` gives with every writer: those named in `over` pass the limit on
/// generated objects, and the others stay within it.
fn check(doc: fn(usize) -> Document, over: &[&str]) {
    check_with_memory(doc, over, LIMIT_BYTES);
}

/// [`check`] where work that holds less than `most_bytes` is not too much.
fn check_with_memory(doc: fn(usize) -> Document, over: &[&str], most_bytes: usize) {
    let _one = measuring();
    set_up();
    let _drawing = OneThread::start();
    let known: Vec<&str> = writers().filter(|w| over.contains(w)).collect();
    assert_eq!(known.len(), over.len(), "{over:?} names something that writes no art");
    let mut wrong = vec![];
    for writer in writers() {
        let (passes, took) = passes_the_limit(doc, writer, most_bytes);
        match (passes, over.contains(&writer)) {
            (true, false) => wrong.push(format!("past the limit: {took}")),
            (false, true) => wrong.push(format!("within the limit now, so remove its name: {took}")),
            _ => {}
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Flattening before EPS export holds the paths of the Repeater's copies, which are not counted.
#[test]
fn a_distorted_repeater_is_written_within_the_limit() {
    check(distorted_repeater, &["eps"]);
}

#[test]
fn a_grid_repeat_is_written_within_the_limit() {
    check(grid_repeat, &[]);
}

#[test]
fn nested_symbols_are_written_within_the_limit() {
    check(nested_symbols, &[]);
}

#[test]
fn a_blend_of_blends_is_written_within_the_limit() {
    check(nested_blends, &[]);
}

/// EPS export draws all the copies of the group's members as one path, which no limit counts.
#[test]
fn copies_of_copies_are_written_within_the_limit() {
    check(copies_of_copies, &["eps"]);
}

/// An export that leaves the copies of clipping paths out does not make them again for the regions. The
/// formats named here first measure what each clip group shows, with the effects of its clipping path,
/// and the editing data of `ai` holds the region with them too. No limit counts either.
#[test]
fn copied_clipping_paths_are_written_within_the_limit() {
    check(copied_clips, &["vectorcraft", "svg", "pdf", "ai", "eps", "emf", "wmf", "hpgl", "cmx", "pict", "document.save"]);
}

#[test]
fn copied_images_are_written_within_the_limit() {
    check_with_memory(copied_images, &[], DRAWN_BYTES);
}

#[test]
fn expand_appearance_leaves_art_that_exceeds_the_object_limit() {
    let _one = measuring();
    set_up();
    let d = holding(|d| square(d, 400));
    let layer = d.default_layer().unwrap();
    let large = d.node(layer).unwrap().children().unwrap()[0].clone();
    let mut s = Session::new();
    s.add_document(d, None);
    let before = s.doc().unwrap().doc.clone();
    let err = with_max_generated(300, || s.execute("effect.expandAppearance", &json!({"ids": [large.id.0]}))).unwrap_err();
    assert!(err.to_string().contains(APPEARANCE_INCOMPLETE), "{err}");
    assert_eq!(s.doc().unwrap().doc, before);

    let small = s
        .edit("Add a small square", |d, _| {
            let n = square(d, 2);
            let id = n.id;
            d.insert(Some(layer), 1, n).unwrap();
            Ok(id)
        })
        .unwrap();
    let result = with_max_generated(300, || s.execute("effect.expandAppearance", &json!({"ids": [large.id.0, small.0]}))).unwrap();
    assert!(result["warning"].is_string(), "{result}");
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.node(large.id), Some(large.as_ref()));
    d.node(small).unwrap().walk(&mut |n| {
        assert!(n.appearance.effects.is_empty());
        assert!(n.appearance.items.iter().all(|item| item.effects().is_empty()));
    });
}

#[test]
fn expand_appearance_leaves_raster_placements_that_exceed_the_object_limit() {
    let _one = measuring();
    set_up();
    let d = holding(|d| {
        let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let params = json!({"useDocumentResolution": false, "resolution": 72, "background": "white"});
        n.appearance.effects = vec![Effect { id: "rasterize".into(), params, visible: true }, copying(12)];
        n
    });
    let id = d.layers[0].children().unwrap()[0].id;
    let mut s = Session::new();
    s.add_document(d, None);
    let before = s.doc().unwrap().doc.clone();
    let params = json!({"ids": [id.0]});
    let err = with_max_generated(10, || s.execute("effect.expandAppearance", &params)).unwrap_err();
    assert!(err.to_string().contains(APPEARANCE_INCOMPLETE), "{err}");
    assert_eq!(s.doc().unwrap().doc, before);

    with_max_generated(100, || s.execute("effect.expandAppearance", &params)).unwrap();
    let mut images = 0;
    s.doc().unwrap().doc.walk(|n| images += usize::from(matches!(n.kind, NodeKind::Image(_))));
    assert_eq!(images, 13);
}

/// Expand also leaves the gradient and pattern fills of art whose effects are past the object limit, with
/// Object on, where Expand Appearance left the art before, and off. Fills whose effects fit expand.
/// With Object on, it leaves a stroke whose effect makes the copies, and the gradient fill beside it.
#[test]
fn expand_keeps_the_fills_and_strokes_of_art_that_exceeds_the_object_limit() {
    let _one = measuring();
    set_up();
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::rgb(1.0, 0.0, 0.0))];
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let pattern = Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY };
    // The fill, whether the stroke makes the copies in place of the fill, and Object.
    let cases = [
        (&gradient, false, true),
        (&gradient, false, false),
        (&pattern, false, true),
        (&pattern, false, false),
        (&gradient, true, true),
        (&Paint::None, true, true),
    ];
    for (paint, stroked, object) in cases {
        let expand = |copies: &[usize]| {
            let mut d = Document::new(200.0, 200.0);
            let tile = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), Appearance::default_art());
            d.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
            let layer = d.default_layer().unwrap();
            let squares: Vec<Node> = copies.iter().map(|copies| square(&mut d, *copies)).collect();
            let squares: Vec<Node> = squares
                .into_iter()
                .map(|mut n| {
                    let fill = n.appearance.fill_mut().unwrap();
                    fill.paint = paint.clone();
                    if stroked {
                        let effects = std::mem::take(&mut fill.effects);
                        let stroke = StrokeLayer { effects, ..StrokeLayer::new(Paint::solid(Color::BLACK), 1.0) };
                        n.appearance.items.push(AppearanceItem::Stroke(stroke));
                    }
                    d.insert(Some(layer), usize::MAX, n.clone()).unwrap();
                    n
                })
                .collect();
            let mut s = Session::new();
            s.add_document(d, None);
            s.execute("select.all", &json!({})).unwrap();
            let result = with_max_generated(300, || s.execute("object.expand", &json!({"object": object, "steps": 20})));
            let d = &s.doc().unwrap().doc;
            let stays: Vec<bool> = squares.iter().map(|n| d.node(n.id) == Some(n)).collect();
            (result, stays)
        };
        let (result, stays) = expand(&[400]);
        let case = format!("{paint:?}, stroked {stroked}, object {object}");
        assert!(result.is_err(), "{case}: {result:?}");
        assert_eq!(stays, [true], "{case}");
        let (result, stays) = expand(&[400, 2]);
        assert!(result.unwrap()["warning"].is_string(), "{case}");
        assert_eq!(stays, [true, false], "{case}");
    }
}

/// Expand counts the bands or tiles of every copy that a Transform effect makes. A path stays when
/// those objects pass the limit together, even if one copy fits.
#[test]
fn expand_keeps_fills_whose_bands_or_tiles_in_all_copies_exceed_the_object_limit() {
    let _one = measuring();
    set_up();
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::rgb(1.0, 0.0, 0.0))];
    let gradient = Gradient::new(GradientKind::Linear, stops);
    let repeating = |repeats| Gradient { spread: GradientSpread::Repeat, repeats, ..gradient.clone() };
    let paint = |gradient| Paint::Gradient(Box::new(GradientPaint::new(gradient)));
    let pattern = Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY };
    // A repeating fill needs at least one band per run. The pattern lays about 100 tiles per copy.
    let cases = [
        ("pad, 200 steps", paint(gradient.clone()), 200, true),
        ("pad, 20 steps", paint(gradient.clone()), 20, false),
        ("repeat, 100 runs", paint(repeating(100)), 20, true),
        ("repeat, two runs", paint(repeating(2)), 20, false),
        ("pattern", pattern, 20, true),
    ];
    for (case, paint, steps, stays) in cases {
        for (copies, stays) in [(0, false), (2, stays)] {
            let mut d = Document::new(200.0, 200.0);
            if matches!(paint, Paint::Pattern { .. }) {
                let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
                let tile = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 4.0)), look);
                d.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
            }
            let mut look = Appearance::basic(paint.clone(), Paint::None, 0.0);
            // Partly transparent copies are painted one by one, those of a pattern fill too.
            look.fill_mut().unwrap().opacity = 0.5;
            let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), look);
            n.appearance.effects = vec![Effect { id: "distort.transform".into(), params: json!({"moveH": 50, "copies": copies}), visible: true }];
            let layer = d.default_layer().unwrap();
            d.insert(Some(layer), usize::MAX, n.clone()).unwrap();
            let mut s = Session::new();
            s.add_document(d, None);
            s.execute("select.all", &json!({})).unwrap();
            let result = with_max_generated(250, || s.execute("object.expand", &json!({"object": false, "steps": steps})));
            assert_eq!((result.is_err(), s.doc().unwrap().doc.node(n.id) == Some(&n)), (stays, stays), "{case}, {copies} copies: {result:?}");
        }
    }
}

/// Expand counts the bands or tiles of every object that a live-effect plug-in paints. A path stays when they
/// pass the limit together, even if the fill of each object fits, and Expand reports the fills it left: as an
/// error, or as a warning when another path expands.
#[test]
fn expand_keeps_a_path_whose_plugin_objects_exceed_the_object_limit_together() {
    const PLUGIN: &str = "test.engine.expandpieces";
    let _one = measuring();
    set_up();
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::rgb(1.0, 0.0, 0.0))];
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let pattern = Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY };
    let manifest = format!(r#"{{"id":"{PLUGIN}","name":"Pieces","version":"1","kind":"effect","api":2,"paintOutput":true,"params":{{}}}}"#);
    let square = |x: f64, y: f64| shapes::rectangle(Rect::new(x, y, x + 40.0, y + 40.0));
    // Whether Expand gives a warning, or its error, and whether the path with the plug-in stays.
    let expand = |paint: &Paint, steps: u32, objects: u32, beside: bool| {
        let painted: Vec<_> = (0..objects).map(|i| json!({"path": square(20.0 + 50.0 * f64::from(i), 20.0), "fills": [paint]})).collect();
        let output = json!({"objects": painted}).to_string();
        let module = wat::parse_str(vectorcraft_plugins::wat::returning(&manifest, &output)).unwrap();
        vectorcraft_plugins::registry::install_bytes(&module).unwrap();

        let mut d = Document::new(200.0, 200.0);
        let black = || Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let tile = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 4.0)), black());
        d.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
        let layer = d.default_layer().unwrap();
        // The path has no gradient or pattern of its own.
        let mut n = Node::path(d.alloc_id(), square(20.0, 20.0), black());
        n.appearance.effects = vec![Effect { id: format!("plugin.{PLUGIN}"), params: json!({}), visible: true }];
        d.insert(Some(layer), usize::MAX, n.clone()).unwrap();
        if beside {
            let other = Node::path(d.alloc_id(), square(20.0, 100.0), Appearance::basic(gradient.clone(), Paint::None, 0.0));
            d.insert(Some(layer), usize::MAX, other).unwrap();
        }
        let mut s = Session::new();
        s.add_document(d, None);
        s.execute("select.all", &json!({})).unwrap();
        let result = with_max_generated(250, || s.execute("object.expand", &json!({"object": false, "steps": steps})));
        let stays = s.doc().unwrap().doc.node(n.id) == Some(&n);
        (result.map(|reply| reply["warning"].is_string()).map_err(|e| e.to_string()), stays)
    };
    // The pattern lays about 100 tiles in each object.
    let cases = [
        ("a gradient in 200 steps", &gradient, 200, 1, false),
        ("three gradients in 20 steps", &gradient, 20, 3, false),
        ("three gradients in 200 steps", &gradient, 200, 3, true),
        ("a pattern", &pattern, 20, 1, false),
        ("three patterns", &pattern, 20, 3, true),
    ];
    for (case, paint, steps, objects, stays) in cases {
        let alone = expand(paint, steps, objects, false);
        if stays {
            assert!(alone.0.as_ref().is_err_and(|e| e.contains(FILLS_INCOMPLETE)), "{case}: {alone:?}");
            assert!(alone.1, "{case}: the path stays");
        } else {
            assert_eq!(alone, (Ok(false), false), "{case}");
        }
        assert_eq!(expand(paint, steps, objects, true), (Ok(stays), stays), "{case}, beside another path");
    }
    vectorcraft_plugins::registry::remove(PLUGIN);
}

/// Expand counts the bands of a gradient in every place of its Rasterize image: a path with two such fills
/// stays when they pass the limit together, even if each fits.
#[test]
fn expand_keeps_two_rasterized_fills_whose_placed_bands_exceed_the_object_limit() {
    use vectorcraft_flatten::expand::draws_pieces;
    use vectorcraft_render::effects::PlacedImage;

    let _one = measuring();
    set_up();
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::rgb(1.0, 0.0, 0.0))];
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let rasterize = Effect { id: "rasterize".into(), params: json!({"useDocumentResolution": false, "resolution": 72}), visible: true };
    let transform = Effect { id: "distort.transform".into(), params: json!({"moveH": 50, "copies": 2, "patterns": true}), visible: true };
    let fill = AppearanceItem::Fill(FillLayer { effects: vec![rasterize, transform], ..FillLayer::new(paint) });
    let limit = 100;
    for (fills, cap, stays) in [(1, limit, false), (2, 2 * limit, false), (2, limit, true)] {
        let mut d = Document::new(200.0, 200.0);
        let look = Appearance { items: vec![fill.clone(); fills], ..Default::default() };
        let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), look);
        let layer = d.default_layer().unwrap();
        d.insert(Some(layer), usize::MAX, n.clone()).unwrap();
        let mut s = Session::new();
        s.add_document(d, None);
        s.execute("select.all", &json!({})).unwrap();
        let result = with_max_generated(cap, || {
            assert!(draws_pieces(&n));
            assert_eq!(PlacedImage::item_indices(&n), (0..fills).collect::<Vec<_>>());
            s.execute("object.expand", &json!({"object": false, "steps": 20}))
        });
        let state = s.doc().unwrap();
        if stays {
            let err = result.unwrap_err();
            assert!(err.to_string().contains(FILLS_INCOMPLETE), "{err}");
            assert_eq!(state.doc.node(n.id), Some(&n));
        } else {
            assert!(!result.unwrap()["warning"].is_string());
            assert_ne!(state.doc.node(n.id), Some(&n));
            let count: usize = state.selection.objects.iter().map(|&id| state.doc.node(id).unwrap().count_with_masks()).sum();
            assert_eq!(count > limit, fills == 2, "{fills} fills expand into {count} objects");
        }
    }
}

/// Expand stops at the object limit while it makes the bands of the copies in one Rasterize image, before it
/// places that image. The path stays, and Expand reports the fills it left.
#[test]
fn expand_stops_at_the_object_limit_in_the_copies_of_a_rasterize_image() {
    use vectorcraft_render::effects::{PlacedImage, images_transform_art};

    let _one = measuring();
    set_up();
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::rgb(1.0, 0.0, 0.0))];
    let mut look = Appearance::basic(Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops)))), Paint::None, 0.0);
    look.fill_mut().unwrap().opacity = 0.5;
    let rasterize = Effect { id: "rasterize".into(), params: json!({"useDocumentResolution": false, "resolution": 72}), visible: true };
    let place = Effect { id: "distort.transform".into(), params: json!({"moveV": 50, "copies": 1}), visible: true };
    let copies = 40;
    let mut d = Document::new(200.0, 200.0);
    let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), look);
    n.appearance.effects = vec![copying(copies), rasterize, place];
    let layer = d.default_layer().unwrap();
    d.insert(Some(layer), usize::MAX, n.clone()).unwrap();
    let image = PlacedImage::of(&n).expect("the last Transform effect places the image");
    assert!(images_transform_art(&image.art), "the copies in the image are objects of their own");

    let expand = |limit: usize| {
        let mut s = Session::new();
        s.add_document(d.clone(), None);
        s.execute("select.all", &json!({})).unwrap();
        let counts = Counts::start();
        let result = with_max_generated(limit, || s.execute("object.expand", &json!({"object": false, "steps": 200})));
        let made = counts.objects();
        (result, made, s.doc().unwrap().doc.node(n.id) == Some(&n))
    };
    let (result, made, stays) = expand(100_000);
    assert!(!result.unwrap()["warning"].is_string());
    assert!(!stays && made > 100 * copies, "with room, every copy gets its bands: {made} objects");
    // Two or three copies pass this limit. The bands of all of them are about 8,000 objects.
    let (result, made, stays) = expand(500);
    let err = result.unwrap_err();
    assert!(err.to_string().contains(FILLS_INCOMPLETE), "{err}");
    assert!(stays && made < 2_500, "{made} objects were made before Expand stopped");
}

/// Expand also leaves the strokes and gradient fills of a path whose Crop Marks are past the object limit,
/// alone or in a group with them. The path after it, whose effects fit, still expands.
#[test]
fn expand_keeps_the_fills_and_strokes_of_art_whose_crop_marks_exceed_the_object_limit() {
    let _one = measuring();
    set_up();
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::rgb(1.0, 0.0, 0.0))];
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let marks = || vec![Effect { id: "cropMarks".into(), params: json!({}), visible: true }];
    for (fill, grouped) in [(Paint::solid(Color::BLACK), false), (gradient.clone(), false), (gradient, true)] {
        let mut d = Document::new(200.0, 200.0);
        let black = Paint::solid(Color::BLACK);
        let mut path = |fill: &Paint| {
            let look = Appearance::basic(fill.clone(), black.clone(), 1.0);
            Node::path(d.alloc_id(), shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), look)
        };
        let (mut marked, plain) = (path(&fill), path(&black));
        if grouped {
            marked = group(&mut d, vec![marked]);
        }
        marked.appearance.effects = marks();
        let layer = d.default_layer().unwrap();
        for n in [&marked, &plain] {
            d.insert(Some(layer), usize::MAX, n.clone()).unwrap();
        }
        let mut s = Session::new();
        s.add_document(d, None);
        s.execute("select.all", &json!({})).unwrap();
        // The marks alone are eight lines.
        let result = with_max_generated(5, || s.execute("object.expand", &json!({"object": true})));
        let d = &s.doc().unwrap().doc;
        let case = format!("{fill:?}, grouped {grouped}");
        assert!(result.unwrap()["warning"].is_string(), "{case}");
        assert_eq!([&marked, &plain].map(|n| d.node(n.id) == Some(n)), [true, false], "{case}");
    }
}

/// The limit is lowered in every thread, and back to what it was also after a panic.
#[test]
fn a_panic_restores_the_limit() {
    let _one = measuring();
    let panicked = std::panic::catch_unwind(|| {
        with_max_generated(LIMIT, || std::panic::panic_any(std::thread::spawn(max_generated).join().unwrap()));
    });
    assert_eq!(panicked.unwrap_err().downcast_ref::<usize>(), Some(&LIMIT));
    assert_eq!(max_generated(), MAX_GENERATED);
}

/// EPS and EMF export write the art of each tile again. A fill whose tiles hold too much is written as
/// one color.
#[test]
fn a_pattern_fill_is_written_within_the_limit() {
    check(pattern_fill, &[]);
    let _one = measuring();
    for format in ["eps", "emf"] {
        for (copies, one_color) in [(FITS, false), (PAST[0], true)] {
            let written = with_max_generated(LIMIT, || fileio::encode_with_warnings(&pattern_fill(copies), format, &json!({})));
            let (_, warnings) = written.unwrap();
            assert_eq!(warnings.iter().any(|w| w == TILES_TOO_DETAILED), one_color, "{format} with {copies} copies");
        }
    }
}

/// EPS flattens a rotated pattern fill whose tiles hold a see-through square and a symbol. When the
/// symbol's art takes the tiles past what a page can hold, the fill is written as one color instead.
#[test]
fn a_see_through_pattern_fill_past_the_limit_is_not_flattened_for_eps() {
    let _one = measuring();
    set_up();
    let mut d = holding(|d| {
        let fill = Paint::Pattern { pattern: "tile".into(), xf: craft_geom::rotate_deg(90.0) };
        Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(fill, Paint::None, 0.0))
    });
    let black = |d: &mut Document| {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look)
    };
    let members = (0..50).map(|_| black(&mut d)).collect();
    let art = Arc::new(group(&mut d, members));
    d.symbols.push(Symbol { name: "squares".into(), art, dynamic: false });
    let mut clear = black(&mut d);
    clear.opacity = 0.5;
    let instance = node(&mut d, NodeKind::SymbolInstance { symbol: "squares".into(), xf: Affine::IDENTITY });
    let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
    d.patterns.push(PatternDef { tile, ..PatternDef::new("tile", vec![Arc::new(clear), Arc::new(instance)]) });

    for (limit, one_color) in [(MAX_GENERATED, false), (LIMIT, true)] {
        let (_, warnings) = with_max_generated(limit, || fileio::encode_with_warnings(&d, "eps", &json!({}))).unwrap();

        assert_eq!(warnings.iter().any(|w| w.contains("flattened")), !one_color, "limit {limit}: {warnings:?}");
        assert_eq!(warnings.iter().any(|w| w == TILES_TOO_DETAILED), one_color, "limit {limit}: {warnings:?}");
    }

    // The same when the symbol is what is see-through, and for a fill in a group.
    let mut see_through_symbol = d.clone();
    Arc::make_mut(&mut see_through_symbol.patterns[0].art[0]).opacity = 1.0;
    Arc::make_mut(&mut see_through_symbol.symbols[0].art).opacity = 0.5;
    let mut grouped = d.clone();
    let layer = Arc::make_mut(&mut grouped.layers[0]).children_mut().unwrap();
    let fill = layer.remove(0);
    let holder = group(&mut grouped, vec![(*fill).clone()]);
    let id = grouped.default_layer().unwrap();
    grouped.insert(Some(id), 0, holder).unwrap();
    // A second fill of the same pattern that fits is flattened.
    let mut beside_small = d.clone();
    let paint = Paint::Pattern { pattern: "tile".into(), xf: craft_geom::rotate_deg(90.0) };
    let look = Appearance::basic(paint, Paint::None, 0.0);
    let small = Node::path(beside_small.alloc_id(), shapes::rectangle(Rect::new(120.0, 120.0, 130.0, 130.0)), look);
    beside_small.insert(Some(id), 0, small).unwrap();
    let cases = [("see-through symbol", see_through_symbol, false), ("in a group", grouped, false), ("beside a small fill", beside_small, true)];
    for (case, d, flattened) in cases {
        for (limit, expected) in [(MAX_GENERATED, true), (LIMIT, flattened)] {
            let (_, warnings) = with_max_generated(limit, || fileio::encode_with_warnings(&d, "eps", &json!({}))).unwrap();

            assert_eq!(warnings.iter().any(|w| w.contains("flattened")), expected, "{case}, limit {limit}: {warnings:?}");
        }
    }
}

#[test]
fn an_art_brush_is_written_within_the_limit() {
    check(art_brush, &[]);
}

#[test]
fn a_scatter_brush_is_written_within_the_limit() {
    check(scatter_brush, &[]);
}

fn node(d: &mut Document, kind: NodeKind) -> Node {
    Node::new(d.alloc_id(), kind)
}

fn group(d: &mut Document, members: Vec<Node>) -> Node {
    node(d, NodeKind::Group { children: members.into_iter().map(Arc::new).collect(), clip: false })
}

/// A Transform effect that makes `copies` copies, each a little to the right of the one before.
fn copying(copies: usize) -> Effect {
    Effect { id: "distort.transform".into(), params: json!({"moveH": 0.01, "copies": copies}), visible: true }
}

/// A 10 pt square whose fill makes `copies` copies.
fn square(d: &mut Document, copies: usize) -> Node {
    let mut n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default());
    n.appearance.items = vec![AppearanceItem::Fill(FillLayer { effects: vec![copying(copies)], ..FillLayer::new(Paint::solid(Color::BLACK)) })];
    n
}

/// The document that `make` gives one object for.
fn holding(make: impl FnOnce(&mut Document) -> Node) -> Document {
    let mut d = Document::new(200.0, 200.0);
    let n = make(&mut d);
    let layer = d.default_layer().unwrap();
    d.insert(Some(layer), 0, n).unwrap();
    d
}

fn distorted_repeater(copies: usize) -> Document {
    holding(|d| {
        let boundary = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::default_art());
        let mut spec = RepeatSpec::repeater(vec![Arc::new(square(d, copies))], Arc::new(boundary));
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("not a Repeater") };
        grid.distorted = true;
        let effects = vec![Effect { id: "distort.transform".into(), params: json!({"moveH": 20}), visible: true }];
        grid.boundary_distortion = Some(Box::new(BoundaryDistortion { outline: None, effects }));
        node(d, NodeKind::Repeat(spec))
    })
}

/// A repeat of [`square`] in 8 rows and 8 columns.
fn grid_repeat(copies: usize) -> Document {
    holding(|d| {
        let mut spec = RepeatSpec::grid(vec![Arc::new(square(d, copies))], 2.0, 2.0);
        let RepeatKind::Grid { rows, cols, .. } = &mut spec.kind else { panic!("not a grid") };
        (*rows, *cols) = (8, 8);
        node(d, NodeKind::Repeat(spec))
    })
}

/// Eight instances of a symbol that holds eight instances of another one.
fn nested_symbols(copies: usize) -> Document {
    fn eight(d: &mut Document, symbol: &str) -> Node {
        let instances = (0..8).map(|i| {
            let xf = Affine::translate((0.0, 12.0 * f64::from(i)));
            node(d, NodeKind::SymbolInstance { symbol: symbol.into(), xf })
        });
        let instances = instances.collect();
        group(d, instances)
    }
    holding(|d| {
        for name in ["inner", "outer"] {
            let art = if name == "inner" { square(d, copies) } else { eight(d, "inner") };
            d.symbols.push(Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
        }
        eight(d, "outer")
    })
}

fn nested_blends(copies: usize) -> Document {
    fn blend(d: &mut Document, keys: [Node; 2]) -> Node {
        let spec = BlendSpec { spacing: BlendSpacing::Steps(6), ..Default::default() };
        node(d, NodeKind::Blend { children: keys.map(Arc::new).into(), spec: Box::new(spec) })
    }
    holding(|d| {
        let keys = [(); 2].map(|()| {
            let keys = [(); 2].map(|()| square(d, copies));
            blend(d, keys)
        });
        blend(d, keys)
    })
}

/// A square with copies in a group with 63 copies.
fn copies_of_copies(copies: usize) -> Document {
    holding(|d| {
        let square = square(d, copies);
        let mut art = group(d, vec![square]);
        art.appearance.effects.push(copying(63));
        art
    })
}

/// 64 clip groups, whose clipping paths are groups that make `copies` copies of a square.
fn copied_clips(copies: usize) -> Document {
    holding(|d| {
        let clipped = |d: &mut Document| {
            let member = square(d, 0);
            let mut clip = group(d, vec![member]);
            clip.appearance.effects.push(copying(copies));
            let art = square(d, 0);
            let mut clipped = group(d, vec![clip, art]);
            clipped.set_clips(true);
            clipped
        };
        let groups = (0..64).map(|_| clipped(d)).collect();
        group(d, groups)
    })
}

/// 32 squares, each an image that a Transform effect makes `copies` copies of.
fn copied_images(copies: usize) -> Document {
    holding(|d| {
        let image = |d: &mut Document| {
            let mut n = square(d, 0);
            let params = json!({"useDocumentResolution": false, "resolution": 72, "background": "white"});
            n.appearance.effects = vec![Effect { id: "rasterize".into(), params, visible: true }, copying(copies)];
            n
        };
        let images = (0..32).map(|_| image(d)).collect();
        group(d, images)
    })
}

/// A square of 100 pt with a pattern of 10 pt tiles.
fn pattern_fill(copies: usize) -> Document {
    let mut d = holding(|d| {
        let fill = Paint::Pattern { pattern: "tile".into(), xf: Affine::IDENTITY };
        Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), Appearance::basic(fill, Paint::None, 0.0))
    });
    let art = square(&mut d, copies);
    d.patterns.push(PatternDef::new("tile", vec![Arc::new(art)]));
    d
}

/// 64 lines with the brush that `kind` makes of a square.
fn brushed(copies: usize, kind: fn(Node) -> BrushKind) -> Document {
    let mut d = holding(|d| {
        let lines = (0..64).map(|i| {
            let line = shapes::line((10.0, 3.0 * f64::from(i)).into(), (30.0, 3.0 * f64::from(i)).into());
            let mut n = Node::path(d.alloc_id(), line, Appearance::default());
            let stroke = StrokeLayer { brush: Some("brush".into()), ..StrokeLayer::new(Paint::solid(Color::BLACK), 1.0) };
            n.appearance.items = vec![AppearanceItem::Stroke(stroke)];
            n
        });
        let lines = lines.collect();
        group(d, lines)
    });
    let art = square(&mut d, copies);
    vectorcraft_brush::store(&mut d, &[Brush { name: "brush".into(), kind: kind(art) }]);
    d
}

fn art_brush(copies: usize) -> Document {
    brushed(copies, |art| BrushKind::Art(ArtBrush { art, colorization: Colorization::None, ..Default::default() }))
}

fn scatter_brush(copies: usize) -> Document {
    brushed(copies, |art| BrushKind::Scatter(Scatter { art, colorization: Colorization::None, ..Default::default() }))
}
