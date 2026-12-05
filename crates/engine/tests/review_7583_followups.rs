//! Public-command witnesses for the new #7583 review findings.
//! CONTROL failures invalidate a fixture; REGRESSION failures are the final bug oracles.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Value, json};
use vectorcraft_color::cms;
use vectorcraft_color::{Color, Gradient, GradientGeom, GradientKind, GradientPaint, GradientStop, Paint, Swatch};
use vectorcraft_doc::{Appearance, CompositeFont, Document, Node, NodeId, NodeKind, PatternDef, Symbol, SymbolOverride};
use vectorcraft_engine::{Prefs, Session};
use vectorcraft_geom::{Affine, Point, Rect, shapes};
use vectorcraft_text::FontDb;

struct FixtureContext {
    fonts: Vec<CompositeFont>,
    working: cms::ColorSettings,
    active: cms::ColorSettings,
    _lock: MutexGuard<'static, ()>,
}

impl FixtureContext {
    fn hold() -> Self {
        static LOCK: Mutex<()> = Mutex::new(());
        let lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let db = FontDb::global();
        let fonts = db.composite_font_names().iter().map(|name| (*db.composite_font(name).unwrap()).clone()).collect();
        let guard = Self { fonts, working: cms::working_settings(), active: cms::active_settings(), _lock: lock };
        cms::set_active(&cms::ColorSettings::default()).expect("CONTROL: builtin color context is available");
        guard
    }
}

impl Drop for FixtureContext {
    fn drop(&mut self) {
        let db = FontDb::global();
        for name in db.composite_font_names() {
            if CompositeFont::named(&self.fonts, &name).is_none() {
                db.remove_composite_font(&name);
            }
        }
        for font in &self.fonts {
            db.set_composite_font(font);
        }
        cms::set_active(&self.working).unwrap();
        cms::use_document_profiles(Some(&self.active.rgb), Some(&self.active.cmyk));
    }
}

struct TestDirectory(PathBuf);

impl TestDirectory {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        std::fs::create_dir_all(&base).unwrap();
        // An interrupted earlier process may leave the same PID/counter name behind.
        // Only retry collisions; never remove a directory this attempt did not create.
        for _ in 0..64 {
            let name = format!("vc-review-7583-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
            let path = base.join(name);
            match std::fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => panic!("CONTROL: create this test's unique directory: {error}"),
            }
        }
        panic!("CONTROL: no unused test directory after 64 attempts")
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).canonicalize().unwrap();
        if let Ok(path) = self.0.canonicalize() {
            assert_eq!(path.parent(), Some(base.as_path()), "cleanup stays directly inside the test temporary root");
            assert!(path.file_name().unwrap().to_string_lossy().starts_with("vc-review-7583-"));
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

fn document(session: &Session) -> &Document {
    &session.doc().expect("CONTROL: an active document exists").doc
}

fn put(d: &mut Document, node: Node) {
    Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().push(Arc::new(node));
    d.fix_next_id();
}

fn rectangle(d: &mut Document, fill: Paint) -> Node {
    Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 8.0, 6.0)), Appearance::basic(fill, Paint::None, 0.0))
}

fn write_native(path: &Path, d: &Document) -> Document {
    let options = vectorcraft_format::SaveOptions { include_linked: true, precision: None, ..Default::default() };
    let bytes = vectorcraft_format::save_with(d, &options).expect("CONTROL: serialize the small typed native fixture");
    std::fs::write(path, &bytes).unwrap();
    vectorcraft_format::load(&bytes).expect("CONTROL: native format reads its own fixture bytes")
}

fn restarted(session: &Session) -> Session {
    let prefs: Prefs = serde_json::from_slice(&serde_json::to_vec(&session.prefs).unwrap()).unwrap();
    let mut fresh = Session::new();
    fresh.apply_prefs(prefs);
    fresh
}

fn font_document(font: &CompositeFont) -> Document {
    let mut session = Session::new();
    session.add_document(Document::new(80.0, 60.0), None);
    session.execute("type.compositeFonts.set", &json!({"fonts": [font]})).expect("CONTROL: ordinary source font is valid");
    session.execute("text.create", &json!({"x": 4, "y": 16, "text": "Ab", "font": font.name})).expect("CONTROL: source lettering is created");
    document(&session).clone()
}

/// Native adoption ignores an individually unusable font, so keep both definitions usable
/// on their own and fail the planner's duplicate-name check for a family the art actually uses.
fn duplicate_composite_definition(d: &mut Document) -> String {
    assert_eq!(d.composite_fonts.len(), 1, "CONTROL: one definition before introducing the duplicate");
    let original = &d.composite_fonts[0];
    let mut duplicate = original.clone();
    duplicate.parts.roman.size += 1.0;
    assert_ne!(duplicate.parts, original.parts, "CONTROL: the two definitions name different font settings");
    for font in [original, &duplicate] {
        font.check().expect("CONTROL: the individual font passes the adoption filter");
        assert!(!FontDb::global().has_installed_family(&font.name), "CONTROL: no installed family shadows the fixture");
    }
    let reason = format!("two incoming composite fonts are named `{}`", duplicate.name);
    d.composite_fonts.push(duplicate);
    reason
}

fn placed_family(session: &Session, result: &Value) -> String {
    assert_eq!(result["linked"], false, "CONTROL: this is native adoption, not a linked-file placeholder");
    let id = NodeId(result["ids"][0].as_u64().expect("CONTROL: placement returns one root"));
    let root = document(session).node(id).expect("CONTROL: returned root exists");
    let mut families = Vec::new();
    root.walk(&mut |node| {
        if let NodeKind::Text(text) = &node.kind {
            families.extend(text.runs.iter().filter(|run| run.text == "Ab").map(|run| run.style.font_family.clone()));
        }
    });
    assert_eq!(families.len(), 1, "CONTROL: one original source lettering run is placed");
    families.pop().unwrap()
}

fn repeat_alias_case(conflict: bool) -> (String, String, usize, usize) {
    let directory = TestDirectory::new();
    let path = directory.0.join("lettering.vectorcraft");
    let incoming = CompositeFont::new("ReviewRepeatLettering", "Source Sans 3", "Regular");
    let loaded = write_native(&path, &font_document(&incoming));
    assert_eq!(CompositeFont::named(&loaded.composite_fonts, &incoming.name), Some(&incoming));
    let mut destination = incoming.clone();
    if conflict {
        destination.parts.roman.size = 125.0;
    }
    let mut session = Session::new();
    session.add_document(Document::new(100.0, 80.0), None);
    let mut destination_fonts = Vec::new();
    if !conflict {
        // An earlier equivalent font with a different name must not steal an exact-name match.
        destination_fonts.push(CompositeFont { name: "ReviewEquivalentOtherName".into(), ..destination.clone() });
    }
    destination_fonts.push(destination.clone());
    session.execute("type.compositeFonts.set", &json!({"fonts": destination_fonts})).unwrap();
    let existing = session.execute("text.create", &json!({"x": 2, "y": 12, "text": "Destination", "font": destination.name})).unwrap();
    let existing_id = NodeId(existing["id"].as_u64().unwrap());
    let existing_node = document(&session).node(existing_id).unwrap().clone();
    let first =
        session.execute("file.place", &json!({"path": path, "link": false, "at": [30, 25]})).expect("CONTROL: first ordinary import succeeds");
    let first_family = placed_family(&session, &first);
    let first_count = document(&session).composite_fonts.len();
    assert_eq!(first_count, 2, "CONTROL: first import creates only a needed definition or keeps the two existing named definitions");
    assert_eq!(CompositeFont::same_name(&first_family, &incoming.name), !conflict);
    let held = CompositeFont::named(&document(&session).composite_fonts, &first_family).unwrap();
    assert_eq!(held.parts, incoming.parts, "CONTROL: imported family means the source's parts");
    assert_eq!(held.custom, incoming.custom);
    let first_definition = held.clone();
    let second =
        session.execute("file.place", &json!({"path": path, "link": false, "at": [60, 45]})).expect("CONTROL: repeated small import succeeds");
    let second_family = placed_family(&session, &second);
    assert_eq!(
        CompositeFont::named(&document(&session).composite_fonts, &destination.name),
        Some(&destination),
        "CONTROL: destination definition is preserved"
    );
    assert_eq!(document(&session).node(existing_id), Some(&existing_node), "CONTROL: destination lettering is unchanged");
    assert_eq!(
        CompositeFont::named(&document(&session).composite_fonts, &first_family),
        Some(&first_definition),
        "CONTROL: first imported definition remains intact"
    );
    (first_family, second_family, first_count, document(&session).composite_fonts.len())
}

#[test]
fn review7583_repeat_native_import_reuses_existing_conflict_alias() {
    let _context = FixtureContext::hold();
    let (first, second, first_count, second_count) = repeat_alias_case(true);
    assert_eq!(
        (second, second_count),
        (first, first_count),
        "REGRESSION: repeating identical art reuses its existing alias without another definition"
    );
}

#[test]
fn review7583_repeat_equal_native_font_is_control() {
    let _context = FixtureContext::hold();
    let (first, second, first_count, second_count) = repeat_alias_case(false);
    assert_eq!((second, second_count), (first, first_count), "CONTROL: equal original-name definitions already reuse normally");
}

fn queue_names(reply: &Value) -> Vec<String> {
    reply["files"].as_array().unwrap().iter().map(|file| file["name"].as_str().unwrap().to_string()).collect()
}

#[test]
fn review7583_thumbnail_queue_skips_one_rejected_native_file_and_continues() {
    let _context = FixtureContext::hold();
    let directory = TestDirectory::new();
    let first = directory.0.join("first.vectorcraft");
    let rejected = directory.0.join("rejected.vectorcraft");
    let last = directory.0.join("last.vectorcraft");
    let mut valid = Document::new(20.0, 20.0);
    let art = rectangle(&mut valid, Paint::solid(Color::rgb8(30, 80, 120)));
    put(&mut valid, art);
    write_native(&first, &valid);
    write_native(&last, &valid);
    let font = CompositeFont::new("ReviewRejectedLettering", "Source Sans 3", "Regular");
    let mut bad = font_document(&font);
    let expected_error = duplicate_composite_definition(&mut bad);
    let loaded = write_native(&rejected, &bad);
    assert_eq!(loaded.composite_fonts, bad.composite_fonts, "CONTROL: native reading retains both distinct definitions");
    let mut session = Session::new();
    session.add_document(Document::new(80.0, 60.0), None);
    let info = session
        .execute("file.place.info", &json!({"path": rejected, "link": false}))
        .expect("CONTROL: metadata load succeeds before thumbnail adoption");
    assert!(info["width"].as_f64().unwrap() > 0.0 && info["height"].as_f64().unwrap() > 0.0);
    let thumbnail_error = session
        .execute("file.place.info", &json!({"path": rejected, "link": false, "thumbnail": 8}))
        .expect_err("CONTROL: public thumbnail reaches font validation in native build");
    assert!(
        thumbnail_error.to_string().contains(&expected_error),
        "CONTROL: error must be the chosen font check, not an unrelated renderer/read error: {thumbnail_error}"
    );
    let ordinary = session
        .execute("file.place.queue", &json!({"paths": [first, last], "link": false, "thumbnail": 8}))
        .expect("CONTROL: ordinary small native thumbnails render");
    assert_eq!(queue_names(&ordinary), ["first.vectorcraft", "last.vectorcraft"]);
    assert_eq!(ordinary["count"], 2);
    assert!(ordinary["skipped"].as_array().unwrap().is_empty());
    let metadata = session
        .execute("file.place.queue", &json!({"paths": [first, rejected, last], "link": false}))
        .expect("CONTROL: the same three files remain readable without thumbnail adoption");
    assert_eq!(metadata["count"], 3);
    let result = session.execute("file.place.queue", &json!({"paths": [first, rejected, last], "link": false, "thumbnail": 8}));
    let reply = match result {
        Ok(reply) => reply,
        Err(error) => panic!("REGRESSION: one rejected thumbnail aborts the valid/rejected/valid queue: {error}"),
    };
    assert_eq!(
        queue_names(&reply),
        ["first.vectorcraft", "last.vectorcraft"],
        "REGRESSION: valid files before and after the rejected file remain ordered"
    );
    assert_eq!(reply["count"], 2);
    let skipped = reply["skipped"].as_array().unwrap();
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0]["name"], "rejected.vectorcraft");
    assert!(skipped[0]["error"].as_str().unwrap().contains(&expected_error));
    assert_eq!(session.tool_id(), "place", "CONTROL: the public queue loads the Place cursor");
    let options = session.tool_options();
    let queued = options["names"].as_array().expect("Place tool exposes queued file names");
    assert_eq!(options["count"], 2, "REGRESSION: a thumbnail rejection leaves no stale cursor entry");
    assert_eq!(queued.iter().map(|name| name.as_str().unwrap()).collect::<Vec<_>>(), ["first.vectorcraft", "last.vectorcraft"]);

    review_598368_all_skipped_queue(&mut session, &directory.0, &bad, &rejected, &expected_error);
}

const NATIVE_DOTS: &str = "ReviewNativeDots";
const NATIVE_TILE: &str = "Review native tile";

fn native_override_document() -> (Document, PatternDef) {
    let mut d = Document::new(40.0, 30.0);
    d.swatches.clear();
    d.swatch_groups.clear();
    let dots = rectangle(&mut d, Paint::solid(Color::rgb8(31, 81, 123)));
    let definition = PatternDef::new(NATIVE_DOTS, vec![Arc::new(dots)]);
    d.patterns.push(definition.clone());
    let base = Node::path(
        d.alloc_id(),
        shapes::rectangle(Rect::new(0.0, 0.0, 8.0, 6.0)),
        Appearance::basic(Paint::solid(Color::BLACK), Paint::solid(Color::BLACK), 1.0),
    );
    d.symbols.push(Symbol { name: "Review native dynamic".into(), art: Arc::new(base), dynamic: true });
    let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Review native dynamic".into(), xf: Affine::IDENTITY });
    instance.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
    instance.extras_mut().symbol_overrides.push(SymbolOverride {
        path: vec![],
        fill: Some(Paint::Pattern { pattern: NATIVE_DOTS.into(), xf: Affine::IDENTITY }),
        stroke: Some(Paint::Pattern { pattern: NATIVE_DOTS.into(), xf: Affine::scale(2.0) }),
        opacity: Some(0.65),
        blend: None,
    });
    put(&mut d, instance);
    (d, definition)
}

fn pattern_matches(actual: &PatternDef, expected: &PatternDef) -> bool {
    actual.tile == expected.tile
        && actual.art.len() == 1
        && expected.art.len() == 1
        && actual.art[0].appearance == expected.art[0].appearance
        && actual.art[0].kind == expected.art[0].kind
}

fn native_override_case(directory: &Path, collision: bool) -> Vec<String> {
    let path = directory.join(if collision { "native-collision.vectorcraft" } else { "native-blank.vectorcraft" });
    let (native, expected) = native_override_document();
    let loaded = write_native(&path, &native);
    assert!(pattern_matches(loaded.pattern(NATIVE_DOTS).unwrap(), &expected), "CONTROL: native input contains the intended pattern");
    assert!(loaded.swatch(NATIVE_DOTS).is_none(), "CONTROL: no visible swatch seeds this pattern dependency");
    let instance = loaded.layers[0].children().unwrap().first().unwrap();
    let NodeKind::SymbolInstance { symbol, .. } = &instance.kind else { panic!("CONTROL: input is a dynamic instance") };
    let base = loaded.symbols.iter().find(|entry| &entry.name == symbol).unwrap();
    assert!(base.dynamic);
    assert!(matches!(base.art.appearance.fill_paint(), Paint::Solid { .. }));
    assert!(matches!(base.art.appearance.stroke().unwrap().paint, Paint::Solid { .. }));
    assert!(instance.appearance.fill_paint().is_none(), "CONTROL: no instance stain hides the override");
    assert_eq!(instance.extras().symbol_overrides.len(), 1);
    let effective = vectorcraft_doc::symbol_overrides::instance_art(&base.art, instance);
    assert_eq!(Some(effective.appearance.fill_paint()), instance.extras().symbol_overrides[0].fill);
    assert_eq!(Some(effective.appearance.stroke().unwrap().paint.clone()), instance.extras().symbol_overrides[0].stroke);
    let mut outer = Document::new(80.0, 60.0);
    outer.swatches.clear();
    outer.swatch_groups.clear();
    let existing = if collision {
        let art = rectangle(&mut outer, Paint::solid(Color::rgb8(190, 20, 30)));
        let pattern = PatternDef::new(NATIVE_DOTS, vec![Arc::new(art)]);
        outer.patterns.push(pattern.clone());
        outer.swatches.push(Swatch {
            name: "Existing dots".into(),
            paint: Paint::Pattern { pattern: NATIVE_DOTS.into(), xf: Affine::IDENTITY },
            global: false,
            spot: false,
        });
        Some(pattern)
    } else {
        None
    };
    let mut source = Session::new();
    source.add_document(outer, None);
    let placed = source.execute("file.place", &json!({"path": path, "link": true})).expect("CONTROL: linked native placement succeeds");
    assert_eq!(placed["linked"], true);
    let id = placed["ids"][0].as_u64().unwrap();
    assert!(matches!(document(&source).node(NodeId(id)).unwrap().kind, NodeKind::PlacedDocument(_)));
    assert_eq!(document(&source).pattern(NATIVE_DOTS).is_some(), collision, "CONTROL: native-only pattern has not already been adopted");
    source.execute("object.pattern.make", &json!({"ids": [id], "name": NATIVE_TILE, "edit": false})).unwrap();
    source.execute("select.set", &json!({"ids": [id]})).unwrap();
    source.execute("edit.clear", &json!({})).unwrap();
    let original = document(&source).clone();
    source.execute("swatch.defaults.save", &json!({})).expect("CONTROL: capture completes before the retained-resource oracle");
    assert_eq!(document(&source), &original, "CONTROL: capture does not edit the source document");
    std::fs::remove_file(&path).expect("CONTROL: remove only this case's original native file");
    assert!(!path.exists());
    let mut fresh = restarted(&source);
    fresh
        .execute("file.new", &json!({"profile": null}))
        .expect("CONTROL: reopen completes after removing the source, before retained-resource oracles");
    let d = document(&fresh);
    if let Some(existing) = existing {
        assert!(
            pattern_matches(d.pattern(NATIVE_DOTS).expect("CONTROL: existing pattern survives"), &existing),
            "CONTROL: original colliding definition keeps its payload"
        );
    }
    let tile = match &d.swatch(NATIVE_TILE).expect("CONTROL: saved tile swatch exists").paint {
        Paint::Pattern { pattern, .. } => d.pattern(pattern).expect("CONTROL: saved tile resolves"),
        _ => panic!("CONTROL: saved tile remains a pattern"),
    };
    let mut instances = Vec::new();
    for root in &tile.art {
        root.walk(&mut |node| {
            if matches!(node.kind, NodeKind::SymbolInstance { .. }) {
                instances.push(node.clone());
            }
        });
    }
    assert_eq!(instances.len(), 1, "CONTROL: native expansion retained one original dynamic instance");
    let overrides = &instances[0].extras().symbol_overrides;
    assert_eq!(overrides.len(), 1, "CONTROL: the original override record remains");
    let mut regressions = Vec::new();
    for (kind, paint, expected_xf) in [("fill", &overrides[0].fill, Affine::IDENTITY), ("stroke", &overrides[0].stroke, Affine::scale(2.0))] {
        let valid = match paint {
            Some(Paint::Pattern { pattern, xf }) => *xf == expected_xf && d.pattern(pattern).is_some_and(|actual| pattern_matches(actual, &expected)),
            _ => false,
        };
        if !valid {
            regressions.push(format!("collision={collision}: {kind} override lost its native-only original pattern payload/placement"));
        }
    }
    regressions
}

#[test]
fn review7583_native_override_patterns_survive_linked_tile_capture_and_restart() {
    let _context = FixtureContext::hold();
    let directory = TestDirectory::new();
    let mut regressions = Vec::new();
    for collision in [false, true] {
        regressions.extend(native_override_case(&directory.0, collision));
    }
    assert!(regressions.is_empty(), "REGRESSION: native override fill/stroke dependency or remapping failed: {regressions:?}");
}

const RAMP: &str = "Review ramp";
const GRADIENT_ART: &str = "Review gradient art";

fn ramp(changed: bool) -> Gradient {
    let end = if changed { Color::rgb8(20, 180, 90) } else { Color::rgb8(180, 30, 80) };
    Gradient::new(GradientKind::Linear, vec![GradientStop::new(0.0, Color::rgb8(10, 40, 120)), GradientStop::new(1.0, end)])
}

fn ramp_swatch(gradient: Gradient) -> Swatch {
    Swatch { name: RAMP.into(), paint: Paint::Gradient(Box::new(GradientPaint::new(gradient))), global: false, spot: false }
}

fn gradient_profile_with(gradient: Gradient) -> (Document, GradientPaint) {
    let mut d = Document::new(80.0, 60.0);
    d.swatches = vec![ramp_swatch(gradient.clone())].into();
    d.swatch_groups.clear();
    let mut paint = GradientPaint::new(gradient);
    paint.swatch = Some(RAMP.into());
    paint.geom = Some(GradientGeom { start: Point::new(1.5, 2.5), end: Point::new(7.5, 4.5), aspect: 1.0, focal: None });
    paint.angle = 17.0;
    let mut art = rectangle(&mut d, Paint::Gradient(Box::new(paint.clone())));
    art.name = Some(GRADIENT_ART.into());
    put(&mut d, art);
    (d, paint)
}

fn gradient_profile() -> (Document, GradientPaint) {
    gradient_profile_with(ramp(false))
}

fn gradient_art(d: &Document) -> GradientPaint {
    let mut paints = Vec::new();
    d.visit_stored(|node, _| {
        if node.name.as_deref() == Some(GRADIENT_ART)
            && let Paint::Gradient(gradient) = node.appearance.fill_paint()
        {
            paints.push(*gradient);
        }
    });
    assert_eq!(paints.len(), 1, "CONTROL: one named original gradient object remains");
    paints.pop().unwrap()
}

// These fixtures have ordinary existing global-stop links. Compare their cached colors
// in the document's public global-color context, rather than raw Lab versus CMYK caches.
fn logical_gradient_in_document(d: &Document, gradient: &Gradient) -> Gradient {
    let mut normalized = gradient.clone();
    for stop in &mut normalized.stops {
        if let Some(name) = stop.swatch.as_deref()
            && let Some(base) = d.global_color(name)
        {
            stop.color = base.tinted(stop.tint);
        }
    }
    normalized
}

fn valid_gradient_link(d: &Document, paint: &GradientPaint) -> bool {
    match paint.swatch.as_deref() {
        None => true,
        Some(name) => match d.swatch(name).map(|swatch| &swatch.paint) {
            Some(Paint::Gradient(swatch)) => logical_gradient_in_document(d, &swatch.gradient) == logical_gradient_in_document(d, &paint.gradient),
            _ => false,
        },
    }
}

fn created_from_profile(profile: &Document, palette: Document) -> Document {
    const RESOURCE: &str = "Review retained category gradient";
    let directory = TestDirectory::new();
    let mut category = profile.clone();
    assert!(category.symbols.is_empty(), "CONTROL: no other symbol resource seeds this fixture");
    assert_eq!(category.layers.len(), 1, "CONTROL: one ordinary source layer");
    let art = category.layers[0]
        .children()
        .unwrap()
        .iter()
        .find(|node| node.name.as_deref() == Some(GRADIENT_ART))
        .cloned()
        .expect("CONTROL: original gradient becomes the retained category resource");
    category.symbols.push(Symbol { name: RESOURCE.into(), art, dynamic: false });
    // Category profiles intentionally discard layer art, while keeping symbol definitions.
    Arc::make_mut(&mut category.layers[0]).children_mut().unwrap().clear();
    let loaded = write_native(&directory.0.join("Print.vectorcraft"), &category);
    assert_eq!(loaded.symbols.len(), 1, "CONTROL: native profile actually carries the symbol paint consumer");
    let mut source = Session::new();
    source.add_document(palette, None);
    source.execute("swatch.defaults.save", &json!({})).expect("CONTROL: save a small ordinary replacement palette");
    let mut fresh = restarted(&source);
    fresh.attach_new_doc_profiles(directory.0.clone());
    // Match the fixture's RGB mode, so category conversion is not the payload-change oracle.
    fresh.execute("file.new", &json!({"profile": "Print", "colorMode": "rgb"})).expect("CONTROL: normal customized-category new document is created");
    let d = document(&fresh);
    assert_eq!(d.color_mode, category.color_mode, "CONTROL: no unrelated profile color-mode conversion");
    assert!(d.symbols.iter().any(|symbol| symbol.name == RESOURCE), "CONTROL: file.new retains the intended resource");
    assert!(
        d.layers.iter().all(|layer| layer.children().is_some_and(|children| children.is_empty())),
        "CONTROL: category starts with empty layer art"
    );
    d.clone()
}

fn replacement_gradient_case(changed: bool) -> (Document, GradientPaint) {
    let (profile, original) = gradient_profile();
    assert!(valid_gradient_link(&profile, &original), "CONTROL: the original named link matches its profile palette");
    let mut palette = Document::new(80.0, 60.0);
    palette.swatches = vec![ramp_swatch(ramp(changed))].into();
    palette.swatch_groups.clear();
    let d = created_from_profile(&profile, palette);
    let paint = gradient_art(&d);
    let Paint::Gradient(replacement) = &d.swatch(RAMP).expect("CONTROL: replacement ramp exists").paint else {
        panic!("CONTROL: replacement is still a gradient")
    };
    assert_eq!(replacement.gradient, ramp(changed), "CONTROL: the selected saved palette is actually installed");
    assert_eq!(replacement.gradient == original.gradient, !changed, "CONTROL: changed and equal cases have the intended logical definitions");
    assert_eq!(paint.geom, original.geom, "CONTROL: replacing a palette does not move the original gradient vector");
    assert_eq!(paint.angle, original.angle);
    assert_eq!(paint.freeform, original.freeform);
    (d, paint)
}

#[test]
fn review7583_gradient_replacement_never_keeps_an_invalid_named_link() {
    let _context = FixtureContext::hold();
    let (d, paint) = replacement_gradient_case(true);
    // The first oracle identifies the invalid link without depending on the repair choice.
    assert!(valid_gradient_link(&d, &paint), "REGRESSION: a gradient still names the replacement swatch while carrying different stops");
    // Root selected the existing unlink-on-changed-payload contract after reviewing its helpers.
    assert!(paint.swatch.is_none(), "REGRESSION: a stale palette link is cleared");
    assert_eq!(paint.gradient, ramp(false), "REGRESSION: unlinking preserves all original stops and their metadata");
}

#[test]
fn review7583_gradient_equal_definition_and_native_placement_are_controls() {
    let _context = FixtureContext::hold();
    let (equal, paint) = replacement_gradient_case(false);
    assert!(valid_gradient_link(&equal, &paint));
    assert_eq!(paint.swatch.as_deref(), Some(RAMP), "CONTROL: an equal definition retains its legitimate link");
    let directory = TestDirectory::new();
    let path = directory.0.join("gradient.vectorcraft");
    let (profile, _) = gradient_profile();
    write_native(&path, &profile);
    let mut destination = Document::new(80.0, 60.0);
    destination.swatches = vec![ramp_swatch(ramp(true))].into();
    destination.swatch_groups.clear();
    let mut session = Session::new();
    session.add_document(destination, None);
    session
        .execute("file.place", &json!({"path": path, "link": false, "at": [40, 30]}))
        .expect("CONTROL: ordinary native placement with a same-name ramp collision succeeds");
    let placed = gradient_art(document(&session));
    assert_eq!(placed.gradient, ramp(false), "CONTROL: placement preserves the incoming art's gradient payload");
    assert!(valid_gradient_link(document(&session), &placed), "CONTROL: normal placement renames or unlinks an incompatible palette link");
}

#[test]
fn review7583_gradient_stop_edit_is_an_existing_unlink_control() {
    let _context = FixtureContext::hold();
    let (profile, original) = gradient_profile();
    let id = profile.layers[0].children().unwrap()[0].id.0;
    let mut session = Session::new();
    session.add_document(profile, None);
    session
        .execute(
            "paint.editGradient",
            &json!({"ids": [id], "keepModel": true, "stops": [{"offset": 0, "color": "#123456"}, {"offset": 1, "color": "#fedcba"}]}),
        )
        .expect("CONTROL: normal public gradient stop edit succeeds");
    let edited = gradient_art(document(&session));
    assert!(edited.swatch.is_none(), "CONTROL: the existing gradient-edit contract unlinks a changed payload");
    assert_ne!(edited.gradient, original.gradient);
    assert_eq!(edited.geom, original.geom);
}

#[test]
fn review7583_equivalent_lab_spot_gradient_is_compared_after_color_refresh_control() {
    let _context = FixtureContext::hold();
    const SPOT: &str = "Review gradient spot";
    let base = Color::lab(55.0, 38.0, -12.0);
    let mut stop = GradientStop::new(0.0, base.tinted(0.4));
    stop.swatch = Some(SPOT.into());
    stop.tint = 0.4;
    let logical = Gradient::new(GradientKind::Linear, vec![stop, GradientStop::new(1.0, Color::rgb8(10, 30, 80))]);
    let spot = Swatch { name: SPOT.into(), paint: Paint::solid(base), global: true, spot: true };
    let (mut profile, original) = gradient_profile_with(logical.clone());
    profile.swatches = vec![spot.clone(), ramp_swatch(logical.clone())].into();
    profile.spot_use_lab = false;
    profile.color_profiles.cmyk = Some(cms::DEVICE_CMYK.into());
    let mut palette = Document::new(80.0, 60.0);
    palette.swatches = vec![spot, ramp_swatch(logical.clone())].into();
    palette.swatch_groups.clear();
    let d = created_from_profile(&profile, palette);
    assert!(!d.spot_use_lab, "CONTROL: category keeps its ordinary Spot Colors policy");
    cms::use_document_profiles(d.color_profiles.rgb.as_deref(), d.color_profiles.cmyk.as_deref());
    let paint = gradient_art(&d);
    let refreshed = d.global_color(SPOT).expect("CONTROL: ordinary linked Lab spot resolves").tinted(0.4);
    assert_ne!(refreshed, logical.stops[0].color, "CONTROL: this context distinguishes a refreshed cache from raw Lab");
    assert_eq!(paint.gradient.stops[0].color, refreshed, "CONTROL: ordinary existing stop-color refresh actually ran");
    let Paint::Gradient(saved) = &d.swatch(RAMP).unwrap().paint else { panic!("CONTROL: saved gradient remains a gradient") };
    assert_eq!(saved.gradient, logical, "CONTROL: authoritative saved palette keeps raw logical values");
    assert!(valid_gradient_link(&d, &paint), "CONTROL: the two caches describe the same refreshed logical definition");
    assert_eq!(paint.swatch.as_deref(), Some(RAMP), "CONTROL: equivalent refreshed payload retains its named link");
    assert_eq!(paint.geom, original.geom);
    assert_eq!(paint.angle, original.angle);
    assert_eq!(paint.freeform, original.freeform);
    assert_eq!(paint.gradient.stops[0].swatch.as_deref(), Some(SPOT));
    assert_eq!(paint.gradient.stops[0].tint, 0.4);
    assert!(paint.gradient.stops.iter().all(|stop| stop.plates.is_none()), "CONTROL: this does not exercise or change mixed-ink policy");
}

#[test]
fn review7583_mixed_spot_and_process_gradient_survives_palette_restart() {
    use vectorcraft_doc::separated::{InkPlate, Separated};
    use vectorcraft_doc::{GraphicStyle, TextStyleDef};

    let _context = FixtureContext::hold();
    const SPOT: &str = "Review plated Brand";
    const GRAPHIC: &str = "Review plated graphic style";
    const TEXT: &str = "Review plated text style";
    const INSTALLED: &str = "Review saved palette marker";
    let base = Color::cmyk(0.8, 0.25, 0.0, 0.1);
    let tint = 128.0 / 255.0;
    let plates = [51.0 / 255.0, 0.0, 102.0 / 255.0, 0.0];
    let mut plated = GradientStop::new(0.0, Color::rgb8(255, 0, 255));
    plated.swatch = Some(SPOT.into());
    plated.tint = tint;
    plated.plates = Some(plates);
    let mut plain = GradientStop::new(1.0, base.tinted(tint));
    plain.swatch = Some(SPOT.into());
    plain.tint = tint;
    let logical = Gradient::new(GradientKind::Linear, vec![plated, plain]);
    let spot = Swatch { name: SPOT.into(), paint: Paint::solid(base), global: true, spot: true };
    let (mut profile, original) = gradient_profile_with(logical.clone());
    profile.swatches = vec![spot.clone(), ramp_swatch(logical.clone())].into();
    profile.spot_use_lab = false;
    profile.color_profiles.cmyk = Some(cms::DEVICE_CMYK.into());

    let linked = Paint::Gradient(Box::new(original.clone()));
    let mut style = GraphicStyle::new(GRAPHIC, Appearance::basic(linked.clone(), Paint::None, 0.0));
    style.id = profile.next_graphic_style_id();
    profile.graphic_styles.push(style);
    for styles in [&mut profile.char_styles, &mut profile.para_styles] {
        styles.push(TextStyleDef { name: TEXT.into(), attrs: json!({"fill": linked}).as_object().unwrap().clone() });
    }

    let mut palette = Document::new(80.0, 60.0);
    let marker = Swatch { name: INSTALLED.into(), paint: Paint::solid(Color::rgb8(17, 85, 153)), global: false, spot: false };
    palette.swatches = vec![spot, ramp_swatch(logical.clone()), marker].into();
    palette.swatch_groups.clear();
    let d = created_from_profile(&profile, palette);
    assert!(d.swatch(INSTALLED).is_some(), "CONTROL: file.new installed the saved palette rather than falling back");
    assert!(!d.spot_use_lab, "CONTROL: category retains the CMYK alternate policy");
    let Paint::Gradient(saved) = &d.swatch(RAMP).unwrap().paint else { panic!("CONTROL: saved palette retains its gradient") };
    assert_eq!(saved.gradient, logical, "CONTROL: the palette preserves the authored stop records");

    cms::use_document_profiles(d.color_profiles.rgb.as_deref(), d.color_profiles.cmyk.as_deref());
    let color = cms::active();
    let intent = color.settings().intent;
    let equivalent = color.to_cmyk(&base, intent);
    let ordinary_tint = d.global_color(SPOT).expect("CONTROL: the installed spot is an ordinary global link").tinted(tint);
    let expected = Separated::new(
        1,
        1,
        vec![
            InkPlate { name: "Cyan".into(), cmyk: [1.0, 0.0, 0.0, 0.0], data: vec![51] },
            InkPlate { name: "Yellow".into(), cmyk: [0.0, 0.0, 1.0, 0.0], data: vec![102] },
            InkPlate { name: SPOT.into(), cmyk: equivalent, data: vec![128] },
        ],
    )
    .unwrap()
    .composite();
    let graphic = d.graphic_styles.iter().find(|style| style.name == GRAPHIC).expect("CONTROL: category graphic style remains");
    let mut consumers = vec![("symbol", Paint::Gradient(Box::new(gradient_art(&d)))), ("graphic style", graphic.appearance.fill_paint())];
    for (name, styles) in [("character style", &d.char_styles), ("paragraph style", &d.para_styles)] {
        let style = styles.iter().find(|style| style.name == TEXT).expect("CONTROL: category text style remains");
        consumers.push((name, serde_json::from_value(style.attrs["fill"].clone()).unwrap()));
    }
    for (name, paint) in consumers {
        let Paint::Gradient(gradient) = paint else { panic!("CONTROL: {name} retains the gradient paint") };
        assert_eq!(gradient.swatch.as_deref(), Some(RAMP), "REGRESSION: {name} retains the named gradient link");
        let stop = &gradient.gradient.stops[0];
        assert_eq!((stop.swatch.as_deref(), stop.tint, stop.plates), (Some(SPOT), tint, Some(plates)), "{name} retains physical inks");
        let Color::Cmyk { c, m, y, k } = stop.color else { panic!("REGRESSION: {name} uses a CMYK mixed-ink display cache") };
        for (channel, byte) in [c, m, y, k].into_iter().zip(&expected.data) {
            assert!((channel - f32::from(*byte) / 255.0).abs() <= 0.5 / 255.0 + 1e-6, "REGRESSION: {name} displays all plates");
        }
        assert_eq!(gradient.gradient.stops[1].color, ordinary_tint, "CONTROL: {name} keeps ordinary unplated tint");
    }
}

mod review_5972993766_adoption {
    use super::*;
    use vectorcraft_doc::{CharStyle, Effect, InlineArt, TextObject, TextRun};

    const BADGE: &str = "Review adopted Badge";
    const LOGO: &str = "Review mapped Logo";
    const TILE: &str = "Review adopted native tile";

    fn adoption_same_node(actual: &Node, expected: &Node) -> bool {
        let mut expected = expected.clone();
        expected.id = actual.id;
        serde_json::to_value(actual).unwrap() == serde_json::to_value(expected).unwrap()
    }

    fn adoption_named_symbol<'a>(d: &'a Document, name: &str) -> &'a Symbol {
        d.symbols.iter().find(|s| s.name == name).expect("CONTROL: fixture symbol exists")
    }

    fn adoption_seed_symbol(d: &mut Document, name: &str, aligned: bool) -> Symbol {
        let art = rectangle(d, Paint::solid(Color::rgb8(190, 20, 30)));
        let symbol = Symbol { name: name.into(), art: Arc::new(art), dynamic: false };
        d.symbols.push(symbol.clone());
        d.set_symbol_pixel_aligned(name, aligned);
        // A separate retained palette consumer keeps the destination definition and option alive.
        let user = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::translate((2.0, 3.0)) });
        let tile = format!("Existing {name} tile");
        d.patterns.push(PatternDef::new(&tile, vec![Arc::new(user)]));
        d.swatches.push(Swatch { name: tile.clone(), paint: Paint::Pattern { pattern: tile, xf: Affine::IDENTITY }, global: false, spot: false });
        symbol
    }

    fn adoption_assert_existing(d: &Document, expected: &Symbol, aligned: bool) {
        let actual = adoption_named_symbol(d, &expected.name);
        assert!(adoption_same_node(&actual.art, &expected.art), "CONTROL: existing destination symbol payload is unchanged");
        assert_eq!(actual.dynamic, expected.dynamic);
        assert_eq!(d.symbol_pixel_aligned(&expected.name), aligned, "CONTROL: existing destination option is unchanged");
        // Resource import can rename definitions while the panel swatch name stays stable.
        let swatch = d.swatch(&format!("Existing {} tile", expected.name)).expect("CONTROL: existing destination palette consumer is retained");
        let Paint::Pattern { pattern, xf } = &swatch.paint else { panic!("CONTROL: existing destination palette consumer remains a pattern") };
        assert_eq!(*xf, Affine::IDENTITY, "CONTROL: existing destination pattern paint keeps its transform");
        let tile = d.pattern(pattern).expect("CONTROL: existing destination palette consumer resolves to its pattern");
        assert!(
            matches!(&tile.art[0].kind, NodeKind::SymbolInstance { symbol, xf } if symbol == &expected.name && *xf == Affine::translate((2.0, 3.0))),
            "CONTROL: existing destination user is unchanged"
        );
    }

    fn adoption_capture_native(directory: &Path, label: &str, native: &Document, mut outer: Document) -> Vec<Document> {
        let path = directory.join(format!("{label}.vectorcraft"));
        write_native(&path, native);
        outer.fix_next_id();
        let mut source = Session::new();
        source.add_document(outer, None);
        let placed = source.execute("file.place", &json!({"path": path, "link": true})).expect("CONTROL: native link placement succeeds");
        assert_eq!(placed["linked"], true);
        let id = placed["ids"][0].as_u64().unwrap();
        assert!(matches!(document(&source).node(NodeId(id)).unwrap().kind, NodeKind::PlacedDocument(_)));
        source.execute("object.pattern.make", &json!({"ids": [id], "name": TILE, "edit": false})).unwrap();
        source.execute("select.set", &json!({"ids": [id]})).unwrap();
        source.execute("edit.clear", &json!({})).unwrap();
        let original = document(&source).clone();
        source.execute("swatch.defaults.save", &json!({})).expect("CONTROL: capture reaches retained-resource oracles");
        assert_eq!(document(&source), &original, "CONTROL: capture leaves its source document unchanged");
        let prefs = source.prefs.to_json();
        let bytes = vectorcraft_format::base64_decode(prefs["defaultSwatches"]["data"].as_str().unwrap()).unwrap();
        let capsule = vectorcraft_format::load_file(&bytes).expect("CONTROL: saved native capsule loads").doc;
        std::fs::remove_file(&path).unwrap();
        assert!(!path.exists(), "CONTROL: source file is unavailable before restart");
        let mut fresh = restarted(&source);
        fresh.execute("file.new", &json!({"profile": null})).expect("CONTROL: new document loads before resource oracles");
        vec![capsule, document(&fresh).clone()]
    }

    fn adoption_tile_user(d: &Document, inline: bool) -> Node {
        let Paint::Pattern { pattern, .. } = &d.swatch(TILE).expect("CONTROL: saved native tile swatch exists").paint else {
            panic!("CONTROL: saved tile remains a pattern")
        };
        let tile = d.pattern(pattern).expect("CONTROL: saved tile pattern resolves");
        let mut users = Vec::new();
        for root in &tile.art {
            root.walk(&mut |n| {
                if matches!(&n.kind, NodeKind::Text(_) if inline) || matches!(&n.kind, NodeKind::SymbolInstance { .. } if !inline) {
                    users.push(n.clone());
                }
            });
        }
        assert_eq!(users.len(), 1, "CONTROL: one native symbol consumer survives expansion");
        users.remove(0)
    }

    fn adoption_user_name(user: &Node) -> &str {
        match &user.kind {
            NodeKind::Text(t) => {
                assert_eq!(t.runs.len(), 1);
                &t.runs[0].inline.as_ref().expect("CONTROL: native inline graphic survives").symbol
            }
            NodeKind::SymbolInstance { symbol, .. } => symbol,
            _ => panic!("CONTROL: native symbol consumer kind is unchanged"),
        }
    }

    fn adoption_mapped_effect(art: &Node, paint: bool) -> &Effect {
        let effects = if paint { art.appearance.items[0].effects() } else { &art.appearance.effects };
        assert_eq!(effects.len(), 1, "CONTROL: one native mapped effect survives");
        &effects[0]
    }

    #[test]
    fn review_597299_adoption_mapped_inline_symbols_survive_capture_and_collision() {
        let _context = FixtureContext::hold();
        let directory = TestDirectory::new();
        let mut regressions = Vec::new();
        for paint in [false, true] {
            for collision in [false, true] {
                let mut native = Document::new(80.0, 60.0);
                let logo = rectangle(&mut native, Paint::solid(Color::rgb8(29, 71, 113)));
                native.symbols.push(Symbol { name: LOGO.into(), art: Arc::new(logo), dynamic: false });
                let mut badge = rectangle(&mut native, Paint::solid(Color::rgb8(90, 140, 40)));
                let effect =
                    Effect { id: vectorcraft_render::effects::ROTATE.into(), params: json!({"graphics": [{"symbol": LOGO}]}), visible: true };
                vectorcraft_render::effects::validate_three_d_at_in(Some(&native), &badge, &effect.id, &effect.params, (paint.then_some(0), 0))
                    .expect("CONTROL: the small native graphic is valid on this actual appearance location");
                if paint {
                    badge.appearance.items[0].effects_mut().push(effect)
                } else {
                    badge.appearance.effects.push(effect)
                }
                native.symbols.push(Symbol { name: BADGE.into(), art: Arc::new(badge), dynamic: false });
                let mut text = TextObject::point(Point::new(12.0, 16.0), "", CharStyle::default());
                text.runs = vec![TextRun::inline(InlineArt::new(BADGE), CharStyle::default())];
                let text = Node::new(native.alloc_id(), NodeKind::Text(Box::new(text)));
                put(&mut native, text);
                let path = directory.0.join(format!("mapped-input-{paint}-{collision}.vectorcraft"));
                let loaded = write_native(&path, &native);
                let expected_badge = adoption_named_symbol(&loaded, BADGE);
                let expected_logo = adoption_named_symbol(&loaded, LOGO);
                let input_effect = adoption_mapped_effect(&expected_badge.art, paint);
                assert_eq!(input_effect.params["graphics"][0]["symbol"], LOGO);
                vectorcraft_render::effects::validate_three_d_at_in(
                    Some(&loaded),
                    &expected_badge.art,
                    &input_effect.id,
                    &input_effect.params,
                    (paint.then_some(0), 0),
                )
                .expect("CONTROL: native reading retains valid supported mapped art and its effect location");
                assert_eq!(vectorcraft_render::effects::appearance_graphic_symbols(&expected_badge.art.appearance), vec![LOGO.to_string()]);
                assert_eq!(loaded.symbols.len(), 2, "CONTROL: Logo has no independent symbol-instance seed");
                let mut outer = Document::new(80.0, 60.0);
                outer.swatches.clear();
                outer.swatch_groups.clear();
                let existing = collision.then(|| adoption_seed_symbol(&mut outer, LOGO, true));
                for (stage, d) in
                    adoption_capture_native(&directory.0, &format!("mapped-{paint}-{collision}"), &loaded, outer).into_iter().enumerate()
                {
                    if let Some(existing) = &existing {
                        adoption_assert_existing(&d, existing, true);
                    }
                    let user = adoption_tile_user(&d, true);
                    let Some(adopted) = d.symbols.iter().find(|s| s.name == adoption_user_name(&user)) else {
                        regressions.push(format!("paint={paint}, collision={collision}, stage={stage}: inline Badge missing"));
                        continue;
                    };
                    let effect = adoption_mapped_effect(&adopted.art, paint);
                    let name = effect.params["graphics"][0]["symbol"].as_str().expect("CONTROL: native mapped symbol name survives");
                    let kept = d.symbols.iter().find(|s| s.name == name);
                    if kept.is_none_or(|s| !adoption_same_node(&s.art, &expected_logo.art)) || (name == LOGO) == collision {
                        regressions.push(format!(
                            "paint={paint}, collision={collision}, stage={stage}: mapped Logo missing or resolves to wrong source payload/name"
                        ));
                    }
                    let mut expected = expected_badge.art.as_ref().clone();
                    let effects = if paint { expected.appearance.items[0].effects_mut() } else { &mut expected.appearance.effects };
                    effects[0].params["graphics"][0]["symbol"] = json!(name);
                    assert!(
                        adoption_same_node(&adopted.art, &expected),
                        "CONTROL: only allocated ID and verified mapped resource name differ in native Badge"
                    );
                }
            }
        }
        assert!(regressions.is_empty(), "REGRESSION: native mapped-symbol dependency/remap failed: {regressions:?}");
    }

    #[test]
    fn review_597299_adoption_symbol_pixel_options_survive_capture_and_collision() {
        let _context = FixtureContext::hold();
        let directory = TestDirectory::new();
        let mut regressions = Vec::new();
        for aligned in [false, true] {
            for collision in [false, true] {
                let mut native = Document::new(80.0, 60.0);
                let badge = rectangle(&mut native, Paint::solid(Color::rgb8(29, 71, 113)));
                native.symbols.push(Symbol { name: BADGE.into(), art: Arc::new(badge), dynamic: false });
                native.set_symbol_pixel_aligned(BADGE, aligned);
                let instance = Node::new(native.alloc_id(), NodeKind::SymbolInstance { symbol: BADGE.into(), xf: Affine::translate((12.0, 16.0)) });
                put(&mut native, instance);
                let path = directory.0.join(format!("pixel-input-{aligned}-{collision}.vectorcraft"));
                let loaded = write_native(&path, &native);
                assert_eq!(loaded.symbol_pixel_aligned(BADGE), aligned, "CONTROL: native read retains the actual source option");
                let expected = adoption_named_symbol(&loaded, BADGE);
                let mut outer = Document::new(80.0, 60.0);
                outer.swatches.clear();
                outer.swatch_groups.clear();
                let existing = collision.then(|| adoption_seed_symbol(&mut outer, BADGE, !aligned));
                for (stage, d) in
                    adoption_capture_native(&directory.0, &format!("pixel-{aligned}-{collision}"), &loaded, outer).into_iter().enumerate()
                {
                    if let Some(existing) = &existing {
                        adoption_assert_existing(&d, existing, !aligned);
                    }
                    let user = adoption_tile_user(&d, false);
                    let name = adoption_user_name(&user);
                    let adopted = adoption_named_symbol(&d, name);
                    assert!(adoption_same_node(&adopted.art, &expected.art), "CONTROL: source Badge art is retained independently of its option");
                    assert_eq!(name == BADGE, !collision, "CONTROL: only a real name collision allocates an alias");
                    if d.symbol_pixel_aligned(name) != aligned {
                        regressions.push(format!(
                            "aligned={aligned}, collision={collision}, stage={stage}: native option lost at actual adopted name {name}"
                        ));
                    }
                }
            }
        }
        assert!(regressions.is_empty(), "REGRESSION: native adopted symbol pixel-alignment option failed: {regressions:?}");
    }
}

fn review_batch_font_registry() -> Vec<CompositeFont> {
    let db = FontDb::global();
    let mut fonts: Vec<_> = db.composite_font_names().iter().map(|name| (*db.composite_font(name).unwrap()).clone()).collect();
    fonts.sort_by(|a, b| a.name.cmp(&b.name));
    fonts
}

fn review_batch_font_destination(font: &CompositeFont) -> (Session, NodeId, Node) {
    let mut old = font.clone();
    old.parts.roman.size = 100.0;
    let mut session = Session::new();
    session.add_document(Document::new(100.0, 80.0), None);
    session.execute("type.compositeFonts.set", &json!({"fonts": [old]})).unwrap();
    let result = session.execute("text.create", &json!({"x": 2, "y": 12, "text": "Destination", "font": font.name})).unwrap();
    let id = NodeId(result["id"].as_u64().unwrap());
    let node = document(&session).node(id).unwrap().clone();
    (session, id, node)
}

fn review_batch_font_geometry_contrast(source: &Document, font: &CompositeFont) {
    let mut text = None;
    source.layers[0].walk(&mut |node| {
        if let NodeKind::Text(value) = &node.kind {
            assert!(text.is_none(), "CONTROL: one source lettering object");
            text = Some((**value).clone());
        }
    });
    let text = text.unwrap();
    let db = FontDb::global();
    let intended = {
        let _loan = db.lend_document_composite_fonts(std::slice::from_ref(font));
        vectorcraft_text::layout(db, &text)
    };
    let fallback = {
        let _loan = db.lend_document_composite_fonts(&[]);
        vectorcraft_text::layout(db, &text)
    };
    assert!(!intended.glyphs.is_empty() && !fallback.glyphs.is_empty(), "CONTROL: both layouts produce real glyphs");
    assert!(
        (intended.bounds.width() - fallback.bounds.width()).abs() > 0.1,
        "CONTROL: the valid 125% composite has observably different geometry from a missing-family fallback"
    );
}

fn review_batch_font_steps(path: &Path) -> Vec<Value> {
    vec![
        json!({"command": "file.place", "params": {"path": path, "link": false, "at": [50, 40]}}),
        json!({"command": "type.createOutlines", "params": {}}),
    ]
}

fn review_batch_font_rollback(session: &mut Session, path: &Path, font: &CompositeFont, alias: &str) {
    let before = document(session).clone();
    let selection = session.doc().unwrap().selection.clone();
    let history = session.doc().unwrap().history.clone();
    let registry = review_batch_font_registry();
    let mut bad = font.clone();
    bad.parts.roman.size = 9.0;
    let expected = bad.check().expect_err("CONTROL: the final batch step has a real font validation error");
    let mut steps = review_batch_font_steps(path);
    steps.push(json!({"command": "type.compositeFonts.set", "params": {"fonts": [bad]}}));
    let error = session.execute("command.batch", &json!({"commands": steps})).expect_err("CONTROL: the last step rejects the batch");
    assert!(error.to_string().contains(&expected), "CONTROL: intended validation failure: {error}");
    assert_eq!(document(session), &before, "CONTROL: failed batch restores the whole document");
    let state = session.doc().unwrap();
    assert_eq!(state.selection, selection, "CONTROL: failed batch restores selection");
    assert_eq!((state.history.undo.len(), state.history.redo.len()), (history.undo.len(), history.redo.len()));
    for (actual, expected) in state.history.undo.iter().chain(&state.history.redo).zip(history.undo.iter().chain(&history.redo)) {
        assert_eq!(actual.label, expected.label);
        assert_eq!(actual.doc, expected.doc, "CONTROL: original history document meanings remain");
        assert_eq!(actual.selection, expected.selection);
        assert_eq!(actual.bytes, expected.bytes);
    }
    assert_eq!(review_batch_font_registry(), registry, "CONTROL: failed batch restores all registered font meanings");
    assert!(FontDb::global().composite_font(alias).is_none(), "CONTROL: rollback leaves no unused imported alias");
}

fn review_batch_font_paths(session: &Session, outlined: &Value) -> Vec<vectorcraft_geom::PathData> {
    let mut paths = vec![];
    let ids = outlined["ids"].as_array().unwrap();
    assert_eq!(ids.len(), 1, "CONTROL: only the placed source lettering was outlined");
    let node = document(session).node(NodeId(ids[0].as_u64().unwrap())).unwrap();
    node.walk(&mut |node| {
        if let NodeKind::Path { path, .. } = &node.kind {
            paths.push(path.clone());
        }
    });
    assert!(!paths.is_empty(), "CONTROL: outlining produced actual path geometry");
    paths
}

fn review_batch_font_keeps_destination(session: &Session, id: NodeId, node: &Node, font: &CompositeFont) {
    let mut old = font.clone();
    old.parts.roman.size = 100.0;
    assert_eq!(document(session).node(id), Some(node), "CONTROL: existing destination lettering is exact");
    assert_eq!(CompositeFont::named(&document(session).composite_fonts, &font.name), Some(&old));
}

#[test]
fn review_597299_batch_adoption_registers_fonts_before_outlining() {
    let _context = FixtureContext::hold();
    let directory = TestDirectory::new();
    let path = directory.0.join("batch-lettering.vectorcraft");
    let mut incoming = CompositeFont::new("ReviewBatchStepLettering", "Source Sans 3", "Regular");
    incoming.parts.roman.size = 125.0;
    incoming.check().expect("CONTROL: the source definition is valid");
    let source = write_native(&path, &font_document(&incoming));
    review_batch_font_geometry_contrast(&source, &incoming);
    let (mut batch, old_id, old_node) = review_batch_font_destination(&incoming);
    let alias = format!("{} 2", incoming.name);
    let db = FontDb::global();
    assert!(!db.has_installed_family(&alias) && db.composite_font(&alias).is_none(), "CONTROL: the first collision alias is cold");
    review_batch_font_rollback(&mut batch, &path, &incoming, &alias);
    let cold_registry = review_batch_font_registry();
    let result = batch.execute("command.batch", &json!({"commands": review_batch_font_steps(&path)})).unwrap();
    assert_eq!(result["results"][0]["linked"], false, "CONTROL: the real native placement is editable");
    let actual = review_batch_font_paths(&batch, &result["results"][1]);
    review_batch_font_keeps_destination(&batch, old_id, &old_node, &incoming);
    let imported = CompositeFont::named(&document(&batch).composite_fonts, &alias).expect("CONTROL: the conflict creates the fresh alias");
    assert_eq!(imported.parts, incoming.parts);
    assert_eq!(imported.custom, incoming.custom);
    assert!(!cold_registry.iter().any(|font| CompositeFont::same_name(&font.name, &imported.name)));
    assert_eq!(*db.composite_font(&alias).unwrap(), *imported, "CONTROL: the outer command eventually registers the imported meaning");
    // Only now run the ordinary control: it cannot prewarm the batch's alias.
    let (mut ordinary, old_id, old_node) = review_batch_font_destination(&incoming);
    let placed = ordinary.execute("file.place", &json!({"path": path, "link": false, "at": [50, 40]})).unwrap();
    assert_eq!(placed_family(&ordinary, &placed), alias);
    assert_eq!(*db.composite_font(&alias).unwrap(), *imported, "CONTROL: the ordinary placement registers the correct alias before outlining");
    let outlined = ordinary.execute("type.createOutlines", &json!({})).unwrap();
    let expected = review_batch_font_paths(&ordinary, &outlined);
    review_batch_font_keeps_destination(&ordinary, old_id, &old_node, &incoming);
    assert_eq!(actual, expected, "REGRESSION: the batch must outline in the adopted composite, before its top-level sync");
}

#[test]
fn review_597299_cancelled_previews_cannot_choose_application_swatch_defaults() {
    let _context = FixtureContext::hold();
    // Ordinary application choices remain supported even with an interaction open.
    // These are immediate commands, not preview calls or scripts.
    let mut control = Session::new();
    control.add_document(Document::new(80.0, 60.0), None);
    control.execute("swatch.new", &json!({"name": "Ordinary saved choice", "color": "#2468ac"})).unwrap();
    let ordinary_palette = document(&control).swatches.clone();
    let ordinary_groups = document(&control).swatch_groups.clone();
    control.begin_interaction("Ordinary Save control").unwrap();
    control.execute("swatch.defaults.save", &json!({})).expect("CONTROL: immediate Save is allowed during an interaction");
    control.cancel_interaction().unwrap();
    control.execute("file.new", &json!({"profile": null})).unwrap();
    assert_eq!(document(&control).swatches, ordinary_palette, "CONTROL: immediate Save selects the actual palette");
    assert_eq!(document(&control).swatch_groups, ordinary_groups);
    control.begin_interaction("Ordinary Reset control").unwrap();
    control.execute("swatch.defaults.reset", &json!({})).expect("CONTROL: immediate Reset is allowed during an interaction");
    control.cancel_interaction().unwrap();
    control.execute("file.new", &json!({"profile": null})).unwrap();
    assert!(document(&control).swatch("Ordinary saved choice").is_none(), "CONTROL: immediate Reset restores factory defaults");

    for batch in [false, true] {
        for command in ["swatch.defaults.save", "swatch.defaults.reset"] {
            let mut session = Session::new();
            session.add_document(Document::new(80.0, 60.0), None);
            session.execute("swatch.new", &json!({"name": "Previously chosen palette", "color": "#2468ac"})).unwrap();
            session.execute("swatch.defaults.save", &json!({})).unwrap();
            let chosen_palette = document(&session).swatches.clone();
            let chosen_groups = document(&session).swatch_groups.clone();
            let chosen_prefs = session.prefs.to_json();
            // The current document now differs from the earlier explicit application choice.
            session.execute("swatch.new", &json!({"name": "Tentative current palette", "color": "#ac6824"})).unwrap();
            let art = session.execute("shape.rectangle", &json!({"x": 2, "y": 3, "width": 12, "height": 9})).unwrap();
            session.execute("select.set", &json!({"ids": [art["id"]]})).unwrap();
            let original = session.doc().unwrap().doc.clone();
            let selection = session.doc().unwrap().selection.clone();
            let undo = session.doc().unwrap().history.undo.len();
            let redo = session.doc().unwrap().history.redo.len();
            assert!(undo > 0 && !selection.objects.is_empty(), "CONTROL: cancellation preserves real selected art and existing history");
            assert_ne!(document(&session).swatches, chosen_palette, "CONTROL: Save would select a genuinely different palette");
            assert_eq!(session.prefs.to_json(), chosen_prefs, "CONTROL: ordinary document edits do not select application defaults");
            let (id, params) =
                if batch { ("command.batch", json!({"commands": [{"command": command, "params": {}}]})) } else { (command, json!({})) };
            session.begin_interaction("Cancellable application-default preview").unwrap();
            let preview = session.preview(id, &params);
            session.cancel_interaction().unwrap();
            // Check cancellation's real state FIRST, before checking the new refusal policy.
            // Before must expose the leaked preference, not just an expected-error assertion.
            assert_eq!(session.doc().unwrap().doc, original, "{command}, batch={batch}: cancellation preserves the document");
            assert_eq!(session.doc().unwrap().selection, selection);
            assert_eq!(session.doc().unwrap().history.undo.len(), undo);
            assert_eq!(session.doc().unwrap().history.redo.len(), redo);
            assert!(!session.in_interaction());
            assert_eq!(
                session.prefs.to_json(),
                chosen_prefs,
                "REGRESSION: {command}, batch={batch}: a cancelled preview must retain the earlier application palette"
            );
            session.execute("file.new", &json!({"profile": null})).unwrap();
            assert_eq!(
                document(&session).swatches,
                chosen_palette,
                "REGRESSION: {command}, batch={batch}: the next document retains the earlier choice"
            );
            assert_eq!(document(&session).swatch_groups, chosen_groups);
            assert!(document(&session).swatch("Tentative current palette").is_none());
            assert!(preview.is_err(), "{command}, batch={batch}: application preference changes do not support preview");
            assert!(preview.unwrap_err().to_string().contains("cannot be previewed"));
        }
    }
}

// Append inside review_7583_followups.rs; existing prefix remains byte-exact.
mod review_597585_adoption_mapping {
    use super::*;
    use vectorcraft_doc::Effect;

    const SYMBOL: &str = "Review597585 ignored mapping symbol";
    const FONT: &str = "Review597585 ignored mapping font";

    fn review597585_mapping_source(classic: bool, accepted: bool, valid_font: bool) -> (Document, Option<String>) {
        let mut font = CompositeFont::new(FONT, "Source Sans 3", "Regular");
        font.parts.roman.size = 125.0;
        let mut d = font_document(&font);
        let text = Arc::make_mut(&mut d.layers[0]).children_mut().unwrap().remove(0);
        assert!(matches!(text.kind, NodeKind::Text(_)), "CONTROL: the only lettering becomes symbol art");
        assert!(d.layers[0].children().unwrap().is_empty());
        d.symbols.push(Symbol { name: SYMBOL.into(), art: text, dynamic: false });
        let expected_error = (!valid_font).then(|| duplicate_composite_definition(&mut d));
        let entry = if classic {
            if accepted { json!({"surface": 1, "symbol": SYMBOL}) } else { json!({"surface": 1, "symbol": SYMBOL, "scaleX": 0}) }
        } else if accepted {
            json!({"symbol": SYMBOL})
        } else {
            json!({"symbol": SYMBOL, "scale": 0})
        };
        let effect = Effect {
            id: if classic { vectorcraft_render::effects::CLASSIC_EXTRUDE } else { vectorcraft_render::effects::ROTATE }.into(),
            params: if classic { json!({"mapArt": [entry]}) } else { json!({"graphics": [entry]}) },
            visible: true,
        };
        let mut carrier = rectangle(&mut d, Paint::solid(Color::rgb8(31, 71, 111)));
        carrier.appearance.effects.push(effect);
        assert_eq!(vectorcraft_render::effects::appearance_graphic_symbols(&carrier.appearance).len(), usize::from(accepted));
        put(&mut d, carrier);
        (d, expected_error)
    }

    fn review597585_mapping_effect(d: &Document) -> Effect {
        let mut found = Vec::new();
        for layer in &d.layers {
            layer.walk(&mut |n| found.extend(n.appearance.effects.iter().cloned()));
        }
        assert_eq!(found.len(), 1, "CONTROL: one original carrier effect survives");
        found.remove(0)
    }

    #[test]
    fn review_597585_adoption_ignores_renderer_rejected_native_mapping() {
        let _context = FixtureContext::hold();
        let directory = TestDirectory::new();
        let mut regressions = Vec::new();
        for classic in [false, true] {
            // Both legitimate routes precede the ignored-record regression for this effect kind.
            for (accepted, valid_font) in [(true, true), (true, false), (false, false)] {
                let (native, expected_error) = review597585_mapping_source(classic, accepted, valid_font);
                let path = directory.0.join(format!("ignored-{classic}-{accepted}-{valid_font}.vectorcraft"));
                let loaded = write_native(&path, &native);
                let input = review597585_mapping_effect(&loaded);
                let key = if classic { "mapArt" } else { "graphics" };
                let entry = &input.params[key][0];
                let parsed = if classic {
                    vectorcraft_render::effects::SurfaceMap::from_value(entry).is_ok()
                } else {
                    vectorcraft_render::effects::MappedGraphic::from_value(entry).is_ok()
                };
                assert_eq!(parsed, accepted, "CONTROL: native reading preserves the intended typed renderer acceptance");
                assert_eq!(loaded.composite_fonts, native.composite_fonts, "CONTROL: native reading retains the intended definitions");
                assert_eq!(CompositeFont::named(&loaded.composite_fonts, FONT).unwrap().parts.roman.size, 125.0);
                let carrier = loaded.layers[0].children().unwrap().first().unwrap();
                assert_eq!(
                    vectorcraft_render::effects::appearance_graphic_symbols(&carrier.appearance),
                    if accepted { vec![SYMBOL.to_string()] } else { vec![] }
                );
                if accepted && valid_font {
                    vectorcraft_render::effects::validate_three_d_at_in(Some(&loaded), carrier, &input.id, &input.params, (None, 0))
                        .expect("CONTROL: the ordinary valid native mapping passes the effect's real validation");
                }
                let mut target = Document::new(80.0, 60.0);
                let existing = rectangle(&mut target, Paint::solid(Color::rgb8(190, 20, 30)));
                target.symbols.push(Symbol { name: SYMBOL.into(), art: Arc::new(existing.clone()), dynamic: false });
                let mut session = Session::new();
                session.add_document(target, None);
                let before = document(&session).clone();
                let job = session.prepare_place(&json!({"path": path, "link": false})).expect("CONTROL: normal native placement prepares");
                let read = job.read().expect("CONTROL: real native metadata/art reading succeeds before adoption");
                let result = session.place_read(read);
                if let Some(expected_error) = expected_error.filter(|_| accepted) {
                    let error = result.expect_err("CONTROL: a renderer-accepted reference still validates its fonts");
                    assert!(error.to_string().contains(&expected_error), "CONTROL: this is the duplicate definition error: {error}");
                    assert_eq!(document(&session), &before, "CONTROL: font rejection preserves the destination");
                    continue;
                }
                if !accepted && let Err(error) = &result {
                    regressions.push(format!("classic={classic}: ignored record rejected visible rectangle: {error}"));
                    continue;
                }
                let placed = result.expect("CONTROL: valid mapped native placement succeeds");
                assert_eq!(placed["linked"], false);
                let d = document(&session);
                assert_eq!(
                    *d.symbols.iter().find(|s| s.name == SYMBOL).unwrap().art,
                    existing,
                    "CONTROL: destination's colliding definition is unchanged"
                );
                let actual = review597585_mapping_effect(d);
                if accepted {
                    let name = actual.params[key][0]["symbol"].as_str().unwrap();
                    assert_ne!(name, SYMBOL, "CONTROL: a valid reference follows the imported alias");
                    assert!(d.symbols.iter().any(|s| s.name == name));
                    assert!(CompositeFont::named(&d.composite_fonts, FONT).is_some());
                } else {
                    if actual.params[key][0] != *entry || d.symbols.len() != 1 || !d.composite_fonts.is_empty() {
                        regressions.push(format!("classic={classic}: ignored raw record was renamed or imported unused resources"));
                    }
                }
            }
        }
        assert!(regressions.is_empty(), "REGRESSION: renderer-ignored native mapping is not an adoption dependency: {regressions:?}");
    }
}

// Append inside review_7583_followups.rs; independent of the other new fragment.
mod review_597585_adoption_options {
    use super::*;
    use vectorcraft_engine::cmd::clipboard::{Clipboard, SymbolOptions};

    const SYMBOL: &str = "Review597585 sliced symbol";
    const TILE: &str = "Review597585 sliced native tile";

    fn review597585_options(d: &Document, name: &str) -> SymbolOptions {
        let mut probe = d.clone();
        let user = Node::new(probe.alloc_id(), NodeKind::SymbolInstance { symbol: name.into(), xf: Affine::IDENTITY });
        put(&mut probe, user);
        Clipboard::from_document(&probe).symbol_options.get(name).expect("CONTROL: public clipboard reader finds the symbol options").clone()
    }

    fn review597585_options_source(sliced: bool) -> Document {
        let mut d = Document::new(80.0, 60.0);
        let art = rectangle(&mut d, Paint::solid(Color::rgb8(29, 71, 113)));
        if sliced {
            // Stored natural size describes the app's normalized20x20 symbol space. Use
            // the real constructor so Align to Pixel Grid sees its original8x6 geometry.
            let id = art.id;
            put(&mut d, art);
            let mut builder = Session::new();
            builder.add_document(d, None);
            builder.execute("select.set", &json!({"ids": [id.0]})).expect("CONTROL: the source rectangle is selected for New Symbol");
            builder
                .execute("symbol.new", &json!({"name": SYMBOL, "ids": [id.0], "keepArt": true}))
                .expect("CONTROL: the public symbol constructor normalizes the sliced source");
            d = document(&builder).clone();
            d.remove(id).unwrap();
        } else {
            d.symbols.push(Symbol { name: SYMBOL.into(), art: Arc::new(art), dynamic: false });
        }
        let user = Node::new(
            d.alloc_id(),
            NodeKind::SymbolInstance { symbol: SYMBOL.into(), xf: Affine::translate((12.0, 16.0)) * Affine::scale_non_uniform(2.0, 1.5) },
        );
        put(&mut d, user);
        let mut session = Session::new();
        session.add_document(d, None);
        session
            .execute("symbol.options", &json!({"name": SYMBOL, "nineSlice": sliced, "alignToPixelGrid": true}))
            .expect("CONTROL: ordinary source options are accepted");
        if sliced {
            session
                .execute(
                    "symbol.options",
                    &json!({"name": SYMBOL, "registration": 0, "exportType": "graphic", "nineSliceGuides": [0.2, 0.3, 0.25, 0.15]}),
                )
                .expect("CONTROL: non-default registration/export/guides are accepted");
        }
        document(&session).clone()
    }

    fn review597585_options_capture(directory: &Path, label: &str, native: &Document, mut outer: Document) -> Vec<Document> {
        let path = directory.join(format!("{label}.vectorcraft"));
        write_native(&path, native);
        outer.fix_next_id();
        let mut source = Session::new();
        source.add_document(outer, None);
        let placed = source.execute("file.place", &json!({"path": path, "link": true})).expect("CONTROL: linked native placement succeeds");
        assert_eq!(placed["linked"], true);
        let id = placed["ids"][0].as_u64().unwrap();
        source.execute("object.pattern.make", &json!({"ids": [id], "name": TILE, "edit": false})).unwrap();
        source.execute("select.set", &json!({"ids": [id]})).unwrap();
        source.execute("edit.clear", &json!({})).unwrap();
        let original = document(&source).clone();
        source.execute("swatch.defaults.save", &json!({})).expect("CONTROL: palette capture expands the native link");
        assert_eq!(document(&source), &original, "CONTROL: capture preserves its source");
        let prefs = source.prefs.to_json();
        let bytes = vectorcraft_format::base64_decode(prefs["defaultSwatches"]["data"].as_str().unwrap()).unwrap();
        let capsule = vectorcraft_format::load_file(&bytes).expect("CONTROL: native palette capsule reads").doc;
        std::fs::remove_file(&path).unwrap();
        assert!(!path.exists(), "CONTROL: original link is gone before restart");
        let mut fresh = restarted(&source);
        fresh.execute("file.new", &json!({"profile": null})).expect("CONTROL: restarted palette creates its document");
        vec![capsule, document(&fresh).clone()]
    }

    fn review597585_options_user(d: &Document) -> (String, Affine) {
        let Paint::Pattern { pattern, .. } = &d.swatch(TILE).expect("CONTROL: new native tile swatch survives").paint else {
            panic!("CONTROL: tile remains a pattern")
        };
        let mut users = Vec::new();
        for root in &d.pattern(pattern).unwrap().art {
            root.walk(&mut |n| {
                if let NodeKind::SymbolInstance { symbol, xf } = &n.kind {
                    users.push((symbol.clone(), *xf));
                }
            });
        }
        assert_eq!(users.len(), 1, "CONTROL: one actual scaled native symbol consumer survives");
        users.remove(0)
    }

    /// Read the expectation from the original native file, before capture or alias adoption.
    fn review597585_native_instance_xf(d: &Document) -> Affine {
        assert_eq!(d.artboards.len(), 1, "CONTROL: one native source frame");
        assert_eq!(d.artboards[0].rect, Rect::new(0.0, 0.0, 80.0, 60.0));
        let mut users = Vec::new();
        for layer in &d.layers {
            layer.walk(&mut |node| {
                if let NodeKind::SymbolInstance { symbol, xf } = &node.kind {
                    users.push((symbol.clone(), *xf));
                }
            });
        }
        assert_eq!(users.len(), 1, "CONTROL: one independently loaded source instance");
        let (name, xf) = users.remove(0);
        assert_eq!(name, SYMBOL);
        xf
    }

    #[test]
    fn review_597585_adoption_native_symbol_options_and_slice_coordinates_survive_restart() {
        let _context = FixtureContext::hold();
        let directory = TestDirectory::new();
        let mut regressions = Vec::new();
        // Unsliced defaults are legitimate controls before either sliced regression.
        for sliced in [false, true] {
            for collision in [false, true] {
                let native = review597585_options_source(sliced);
                let loaded = write_native(&directory.0.join(format!("options-source-{sliced}-{collision}.vectorcraft")), &native);
                let expected = review597585_options(&loaded, SYMBOL);
                let expected_xf = review597585_native_instance_xf(&loaded);
                assert_eq!(expected.nine_slice.is_some(), sliced, "CONTROL: source read retains guide policy");
                assert!(expected.pixel_aligned);
                assert_eq!(expected.size, sliced.then_some((8.0, 6.0)), "CONTROL: non-default stored size survives native reading");
                let mut outer = Document::new(80.0, 60.0);
                assert_eq!(outer.artboards[0].rect, loaded.artboards[0].rect, "CONTROL: placement has no source-to-target frame offset");
                outer.swatches.clear();
                outer.swatch_groups.clear();
                let existing = if collision {
                    let art = rectangle(&mut outer, Paint::solid(Color::rgb8(190, 20, 30)));
                    outer.symbols.push(Symbol { name: SYMBOL.into(), art: Arc::new(art.clone()), dynamic: false });
                    let old_user = Node::new(outer.alloc_id(), NodeKind::SymbolInstance { symbol: SYMBOL.into(), xf: Affine::IDENTITY });
                    outer.patterns.push(PatternDef::new("Review597585 existing symbol tile", vec![Arc::new(old_user)]));
                    outer.swatches.push(Swatch {
                        name: "Review597585 existing symbol tile".into(),
                        paint: Paint::Pattern { pattern: "Review597585 existing symbol tile".into(), xf: Affine::IDENTITY },
                        global: false,
                        spot: false,
                    });
                    let options = review597585_options(&outer, SYMBOL);
                    Some((art, options))
                } else {
                    None
                };
                for (stage, d) in
                    review597585_options_capture(&directory.0, &format!("options-{sliced}-{collision}"), &loaded, outer).into_iter().enumerate()
                {
                    if let Some((old_art, old_options)) = &existing {
                        let current = d.symbols.iter().find(|s| s.name == SYMBOL).unwrap();
                        let mut expected_art = old_art.clone();
                        expected_art.id = current.art.id;
                        assert_eq!(
                            serde_json::to_value(current.art.as_ref()).unwrap(),
                            serde_json::to_value(expected_art).unwrap(),
                            "CONTROL: destination definition stays intact"
                        );
                        assert_eq!(review597585_options(&d, SYMBOL), *old_options, "CONTROL: destination options stay intact");
                    }
                    let (name, xf) = review597585_options_user(&d);
                    assert_eq!(name == SYMBOL, !collision, "CONTROL: collision determines actual adopted name");
                    // Native source and destination both span (0,0)..(80,60): default Place
                    // has no offset. Pattern Make retains raw art coordinates, not a rendered
                    // tile-origin shift. Both stored instance transforms share that frame.
                    assert_eq!(xf, expected_xf, "CONTROL: capture/restart preserves the independently loaded native instance transform");
                    let adopted = d.symbols.iter().find(|s| s.name == name).unwrap();
                    let source = loaded.symbols.iter().find(|s| s.name == SYMBOL).unwrap();
                    let mut source_art = source.art.as_ref().clone();
                    source_art.id = adopted.art.id;
                    assert_eq!(
                        serde_json::to_value(adopted.art.as_ref()).unwrap(),
                        serde_json::to_value(source_art).unwrap(),
                        "CONTROL: source art remains unchanged independently of options"
                    );
                    let actual = review597585_options(&d, &name);
                    if !sliced {
                        assert_eq!(actual, expected, "CONTROL: ordinary unsliced options retain existing behavior");
                        assert!(loaded.symbol_slice_map(SYMBOL, xf).is_none() && d.symbol_slice_map(&name, xf).is_none());
                    } else {
                        let source_map =
                            loaded.symbol_slice_map(SYMBOL, expected_xf).expect("CONTROL: actual source instance has a nondegenerate9-slice map");
                        let probes = [Point::new(1.0, 1.0), Point::new(7.0, 5.0), Point::new(4.0, 3.0)];
                        assert!(
                            probes.iter().any(|p| source_map.map_point(*p).distance(expected_xf * *p) > 0.1),
                            "CONTROL: these coordinates distinguish sliced corners from ordinary scaling"
                        );
                        let target_map = d.symbol_slice_map(&name, xf);
                        let coordinates_match = probes.iter().all(|p| {
                            let placed = target_map.as_ref().map_or(xf * *p, |m| m.map_point(*p));
                            placed.distance(source_map.map_point(*p)) < 1e-7
                        });
                        if actual != expected || !coordinates_match {
                            regressions.push(format!("collision={collision}, stage={stage}: options or actual9-slice coordinates lost at {name}"));
                        }
                    }
                }
            }
        }
        assert!(regressions.is_empty(), "REGRESSION: native symbol options/9-slice mapping survive capture/restart: {regressions:?}");
    }
}

fn review_597585_replace_destination() -> (Session, NodeId, NodeId) {
    let mut session = Session::new();
    session.add_document(Document::new(400.0, 300.0), None);
    let a = NodeId(session.execute("shape.rectangle", &json!({"x":10,"y":10,"width":20,"height":20})).unwrap()["id"].as_u64().unwrap());
    session.execute("paint.setFill", &json!({"color":"#cc2030"})).unwrap();
    let b = NodeId(session.execute("shape.rectangle", &json!({"x":200,"y":100,"width":20,"height":20})).unwrap()["id"].as_u64().unwrap());
    session.execute("paint.setFill", &json!({"color":"#2040cc"})).unwrap();
    session.execute("select.set", &json!({"ids":[a.0]})).unwrap();
    (session, a, b)
}

fn review_597585_replace_snapshot(session: &Session) -> Value {
    let st = session.doc().unwrap();
    json!({"doc":st.doc.as_ref(),"selection":st.selection,
        "undo":st.history.undo.iter().map(|entry|json!({"label":entry.label,"doc":entry.doc.as_ref(),"selection":entry.selection.as_ref()})).collect::<Vec<_>>(),
        "redo":st.history.redo.iter().map(|entry|json!({"label":entry.label,"doc":entry.doc.as_ref(),"selection":entry.selection.as_ref()})).collect::<Vec<_>>(),
        "step":st.history.step(),"journal":{"first":session.journal.first_kept(),"len":session.journal.len(),
            "held":session.journal.held(),"entries":session.journal.iter().cloned().collect::<Vec<_>>()}})
}

#[test]
fn review_597585_failed_async_replace_keeps_the_pre_completion_selection() {
    let _context = FixtureContext::hold();
    let directory = TestDirectory::new();
    let good_path = directory.0.join("replace-valid.vectorcraft");
    let bad_path = directory.0.join("replace-invalid-font.vectorcraft");
    let font = CompositeFont::new("Review597585ReplaceSource", "Source Sans 3", "Regular");
    let source = font_document(&font);
    let mut maker = Session::new();
    maker.add_document(Document::new(80.0, 60.0), None);
    maker.execute("shape.rectangle", &json!({"x":4,"y":4,"width":8,"height":6})).unwrap();
    let good = write_native(&good_path, document(&maker));
    assert!(good.composite_fonts.is_empty(), "CONTROL: ordinary successful replay has no global-font alias dependency");
    let mut bad = source.clone();
    let expected_error = duplicate_composite_definition(&mut bad);
    let loaded = write_native(&bad_path, &bad);
    assert_eq!(loaded.composite_fonts, bad.composite_fonts, "CONTROL: native reading preserves the duplicate definitions");

    // Successful completion still replaces captured A, not the newer selection B.
    let (mut success, a, b) = review_597585_replace_destination();
    let params = json!({"path":good_path,"replace":true,"link":false});
    let read = success.prepare_place(&params).unwrap().read().expect("CONTROL: the async native read succeeds");
    let b_before = document(&success).node(b).unwrap().clone();
    let undo = success.doc().unwrap().history.undo.len();
    success.execute("select.set", &json!({"ids":[b.0]})).unwrap();
    let reply = success.place_read(read).expect("CONTROL: ordinary successful Replace completes");
    assert_eq!(reply["linked"], false);
    assert!(document(&success).node(a).is_none(), "CONTROL: captured A is the replaced object");
    assert_eq!(document(&success).node(b), Some(&b_before), "CONTROL: newer selection B is untouched");
    assert_eq!(success.doc().unwrap().selection.objects, vec![NodeId(reply["ids"][0].as_u64().unwrap())]);
    assert_eq!(success.doc().unwrap().history.undo.len(), undo + 1);
    let journal: Vec<_> = success.journal.iter().rev().take(2).rev().cloned().collect();
    assert_eq!(
        journal.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(),
        ["select.set", "file.place"],
        "CONTROL: preserve the existing exact successful journal contract"
    );
    let (mut replay, replay_a, replay_b) = review_597585_replace_destination();
    assert_eq!((replay_a, replay_b), (a, b));
    replay.execute("select.set", &json!({"ids":[replay_b.0]})).unwrap();
    for (id, params) in &journal {
        replay.replay(id, params).unwrap();
    }
    let undated = |session: &Session| {
        let mut d = document(session).clone();
        d.metadata.created = None;
        d
    };
    assert_eq!(undated(&replay), undated(&success), "CONTROL: the successful journal replays the same captured target A");

    // With A still selected, an ordinary validation failure already rolls back fully.
    let (mut unchanged, a, _) = review_597585_replace_destination();
    let params = json!({"path":bad_path,"replace":true,"link":false});
    let read = unchanged.prepare_place(&params).unwrap().read().expect("CONTROL: read succeeds before the native adoption error");
    let before = review_597585_replace_snapshot(&unchanged);
    let paint = unchanged.paint.clone();
    let error = unchanged.place_read(read).expect_err("CONTROL: native placement rejects the duplicate composite definitions");
    assert!(error.to_string().contains(&expected_error), "the chosen adoption error, not a changed/deleted-target guard: {error}");
    assert_eq!(unchanged.doc().unwrap().selection.objects, vec![a]);
    assert_eq!(
        review_597585_replace_snapshot(&unchanged),
        before,
        "CONTROL: unchanged-A failure leaves no document, selection, history or journal change"
    );

    assert_eq!(unchanged.paint, paint, "CONTROL: unchanged-A failure preserves new-art paint");

    let (mut session, a, b) = review_597585_replace_destination();
    let read = session.prepare_place(&params).unwrap().read().expect("CONTROL: the actual async read succeeded");
    session.execute("select.set", &json!({"ids":[b.0]})).unwrap();
    let before = review_597585_replace_snapshot(&session);
    let selection = session.doc().unwrap().selection.clone();
    let paint = session.paint.clone();
    let fill_active = session.fill_active;
    let a_before = document(&session).node(a).unwrap().clone();
    let error = session.place_read(read).expect_err("the real Place completion reaches composite validation");
    assert!(error.to_string().contains(&expected_error), "read-success/error cause must be the chosen native validation: {error}");
    let after = review_597585_replace_snapshot(&session);
    assert_eq!(after["doc"], before["doc"], "failed completion changes no document resources or art");
    assert_eq!(document(&session).node(a), Some(&a_before), "captured A remains byte-equivalent");
    assert_eq!(after["undo"], before["undo"]);
    assert_eq!(after["redo"], before["redo"]);
    assert_eq!(after["step"], before["step"]);
    assert_eq!(session.doc().unwrap().selection, selection, "REGRESSION: a failed async Replace restores the complete pre-completion selection B");
    assert_eq!(session.paint, paint, "failed completion restores pre-completion new-art paint");
    assert_eq!(session.fill_active, fill_active);
    assert_eq!(after["journal"], before["journal"], "failed reselection/placement leaves no successful replay entry behind");
}

fn review_597585_rollback_font_destination(held: &CompositeFont) -> Session {
    let mut session = Session::new();
    session.add_document(Document::new(100.0, 80.0), None);
    session.execute("type.compositeFonts.set", &json!({"fonts":[held]})).unwrap();
    session.execute("shape.rectangle", &json!({"x":10,"y":10,"width":12,"height":9})).unwrap();
    assert_eq!(CompositeFont::named(&document(&session).composite_fonts, &held.name), Some(held));
    assert_eq!(*FontDb::global().composite_font(&held.name).unwrap(), *held);
    session
}

fn review_597585_rollback_menu_has(reply: &Value, name: &str) -> bool {
    reply["families"]
        .as_array()
        .expect("CONTROL: the real public font-list reply")
        .iter()
        .any(|family| family.as_str().is_some_and(|f| f.eq_ignore_ascii_case(name)))
}

fn review_597585_rollback_preview(session: &mut Session, path: &Path, incoming: &CompositeFont, held: &CompositeFont) {
    session.begin_interaction("Preview native font").unwrap();
    let reply = session
        .preview("command.batch", &json!({"commands":[{"command":"file.place","params":{"path":path,"link":false,"at":[50,40]}}]}))
        .expect("CONTROL: a real editable native placement previews successfully");
    assert_eq!(reply["results"][0]["linked"], false);
    assert_eq!(CompositeFont::named(&document(session).composite_fonts, &incoming.name), Some(incoming));
    assert_eq!(*FontDb::global().composite_font(&incoming.name).unwrap(), *incoming, "CONTROL: the preview genuinely registers the imported meaning");
    assert_eq!(CompositeFont::named(&document(session).composite_fonts, &held.name), Some(held));
    assert_eq!(*FontDb::global().composite_font(&held.name).unwrap(), *held);
}

#[test]
fn review_597585_native_font_previews_restore_registry_on_cancel_and_replacement() {
    let _context = FixtureContext::hold();
    let directory = TestDirectory::new();
    let path = directory.0.join("rollback-preview-font.vectorcraft");
    let held = CompositeFont::new("Review597585KeptH", "Source Sans 3", "Regular");
    let mut incoming = CompositeFont::new("Review597585PreviewF", "Source Sans 3", "Regular");
    incoming.parts.roman.size = 125.0;
    incoming.check().unwrap();
    let mut maker = Session::new();
    maker.add_document(Document::new(80.0, 60.0), None);
    maker.execute("type.compositeFonts.set", &json!({"fonts":[incoming]})).unwrap();
    maker.execute("text.create", &json!({"x":4,"y":16,"text":"Ab","font":incoming.name})).unwrap();
    let loaded = write_native(&path, document(&maker));
    assert_eq!(CompositeFont::named(&loaded.composite_fonts, &incoming.name), Some(&incoming));
    // A normal public font edit makes the source name cold; no registry state is injected.
    maker.execute("type.compositeFonts.set", &json!({"fonts":[]})).unwrap();
    assert!(FontDb::global().composite_font(&incoming.name).is_none());

    // Commit is a legitimate positive control: it must keep the imported font.
    let mut committed = review_597585_rollback_font_destination(&held);
    let original = document(&committed).clone();
    let undo = committed.doc().unwrap().history.undo.len();
    let menu = committed.execute("text.fontList", &json!({})).unwrap();
    assert!(review_597585_rollback_menu_has(&menu, &held.name));
    assert!(!review_597585_rollback_menu_has(&menu, &incoming.name));
    review_597585_rollback_preview(&mut committed, &path, &incoming, &held);
    committed.commit_interaction().unwrap();
    assert_eq!(committed.doc().unwrap().history.undo.len(), undo + 1);
    assert_eq!(CompositeFont::named(&document(&committed).composite_fonts, &incoming.name), Some(&incoming));
    assert_eq!(*FontDb::global().composite_font(&incoming.name).unwrap(), incoming);
    assert_eq!(*FontDb::global().composite_font(&held.name).unwrap(), held);
    committed.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(document(&committed), &original, "CONTROL: one Undo restores the committed native preview");
    assert!(FontDb::global().composite_font(&incoming.name).is_none());
    assert_eq!(*FontDb::global().composite_font(&held.name).unwrap(), held);

    // Capture both boundary observations before the final leak assertions, so the
    // cancel failure cannot hide the independent replacement-preview consumer.
    let mut observations = Vec::new();
    for cancel in [true, false] {
        let mut session = review_597585_rollback_font_destination(&held);
        let before = review_597585_replace_snapshot(&session);
        let registry = review_batch_font_registry();
        let menu = session.execute("text.fontList", &json!({})).unwrap();
        assert!(review_597585_rollback_menu_has(&menu, &held.name));
        assert!(!review_597585_rollback_menu_has(&menu, &incoming.name));
        review_597585_rollback_preview(&mut session, &path, &incoming, &held);
        let (registry_restored, consumer_restored) = if cancel {
            session.cancel_interaction().unwrap();
            // Read immediately, before another command's usual post-sync could mask the leak.
            let restored = review_batch_font_registry() == registry;
            assert_eq!(review_597585_replace_snapshot(&session), before, "cancel restores the entire art/selection/history/journal first");
            let menu = session.execute("text.fontList", &json!({})).unwrap();
            (restored, !review_597585_rollback_menu_has(&menu, &incoming.name))
        } else {
            // This query is the FIRST consumer after resetting the prior preview.
            // Its result can reveal stale F even though execute's later sync removes F.
            let menu = session.preview("text.fontList", &json!({})).unwrap();
            assert!(review_597585_rollback_menu_has(&menu, &held.name));
            let consumer_restored = !review_597585_rollback_menu_has(&menu, &incoming.name);
            assert_eq!(review_597585_replace_snapshot(&session), before, "replacement restores art/selection/history/journal before the query");
            let restored = review_batch_font_registry() == registry;
            session.cancel_interaction().unwrap();
            (restored, consumer_restored)
        };
        assert_eq!(*FontDb::global().composite_font(&held.name).unwrap(), held, "the existing H definition remains registered");
        assert_eq!(CompositeFont::named(&document(&session).composite_fonts, &held.name), Some(&held));
        assert!(CompositeFont::named(&document(&session).composite_fonts, &incoming.name).is_none());
        observations.push((cancel, registry_restored, consumer_restored));
        // The public query's ordinary post-command sync also restores the old baseline.
        assert_eq!(review_batch_font_registry(), registry);
    }
    assert!(
        observations.iter().all(|(_, registry, consumer)| *registry && *consumer),
        "REGRESSION: cancel and replacement must restore fonts before returning or running another consumer: {observations:?}"
    );
}

fn review_598368_text(session: &Session, id: NodeId) -> String {
    let NodeKind::Text(text) = &document(session).node(id).expect("CONTROL: live text object").kind else {
        panic!("CONTROL: expected text");
    };
    text.plain_text()
}

/// Use the same public Type pointer/key route as the engine's text-editing regressions.
fn review_598368_type_at_end(session: &mut Session, id: NodeId) -> vectorcraft_engine::ViewInfo {
    use vectorcraft_tools::{Mods, PointerEvent, PointerKind, ToolKey};
    let view = vectorcraft_engine::ViewInfo::default();
    session.select_tool("type", view).unwrap();
    let bounds = document(session).bounds_of(&[id], false).expect("CONTROL: real text has hit bounds");
    for kind in [PointerKind::Down, PointerKind::Up] {
        session.pointer(&PointerEvent::new(kind, bounds.x1 - 1.0, bounds.center().y), view).unwrap();
    }
    session.tool_key(ToolKey::End, Mods::default(), view).unwrap();
    let options = session.tool_options();
    assert_eq!(options["editing"], id.0, "CONTROL: the actual Type tool owns this text");
    assert_eq!(options["caret"], review_598368_text(session, id).len());
    assert_eq!(options["start"], options["end"]);
    view
}

fn review_598368_sources(directory: &Path) -> (PathBuf, PathBuf, String) {
    let good = directory.join("replace-type-valid.vectorcraft");
    let bad = directory.join("replace-type-invalid.vectorcraft");
    let mut maker = Session::new();
    maker.add_document(Document::new(80.0, 60.0), None);
    maker.execute("shape.rectangle", &json!({"x":4,"y":4,"width":8,"height":6})).unwrap();
    write_native(&good, document(&maker));
    let font = CompositeFont::new("Review598368ReplaceSource", "Source Sans 3", "Regular");
    let mut invalid = font_document(&font);
    let reason = duplicate_composite_definition(&mut invalid);
    let loaded = write_native(&bad, &invalid);
    assert_eq!(loaded.composite_fonts, invalid.composite_fonts, "CONTROL: native reading preserves the duplicate definitions");
    (good, bad, reason)
}

/// Pending typing changes A even while A remains selected; validation must see the settled text.
#[test]
fn review_598368_same_selection_replace_settles_typing_before_target_validation() {
    let _context = FixtureContext::hold();
    let directory = TestDirectory::new();
    let (good, _, _) = review_598368_sources(&directory.0);
    for pending in [false, true] {
        let mut session = Session::new();
        session.add_document(Document::new(400.0, 300.0), None);
        session.prefs.real_time_drawing = false;
        let a = NodeId(
            session.execute("text.create", &json!({"x":40,"y":100,"text":"Alpha","font":"Source Sans 3","size":20})).unwrap()["id"].as_u64().unwrap(),
        );
        session.execute("select.set", &json!({"ids":[a.0]})).unwrap();
        let original = document(&session).node(a).unwrap().clone();
        let params = json!({"path":good,"replace":true,"link":false});
        let read = session.prepare_place(&params).unwrap().read().expect("CONTROL: valid native source reads before Type editing");
        let view = review_598368_type_at_end(&mut session, a);
        assert_eq!(document(&session).node(a), Some(&original), "CONTROL: opening the Type caret does not change the captured target");
        let undo = session.doc().unwrap().history.undo.len();
        if !pending {
            let reply = session.place_read(read).expect("CONTROL: unchanged selected text A still replaces normally");
            assert!(document(&session).node(a).is_none());
            assert!(document(&session).node(NodeId(reply["ids"][0].as_u64().unwrap())).is_some());
            assert_eq!(session.doc().unwrap().history.undo.len(), undo + 1);
            continue;
        }
        session.tool_text("!", view).unwrap();
        assert!(session.in_interaction(), "CONTROL: real typing has a pending interaction");
        assert_eq!(session.tool_options()["typing"], true);
        assert_eq!(session.doc().unwrap().selection.objects, vec![a]);
        assert_eq!(document(&session).node(a), Some(&original), "CONTROL: Real-time Drawing off leaves the stored target unchanged until settlement");
        assert_eq!(review_598368_text(&session, a), "Alpha");
        let error = session.place_read(read).expect_err("REGRESSION: settled typing changes the retained target even with the same selection");
        assert!(error.to_string().contains("replace: the object to replace was changed or deleted"));
        assert_eq!(review_598368_text(&session, a), "Alpha!", "typing is committed, not discarded or replaced");
        assert_eq!(session.doc().unwrap().selection.objects, vec![a]);
        assert!(!session.in_interaction());
        assert_eq!(session.doc().unwrap().history.undo.len(), undo + 1);
        assert_eq!(session.doc().unwrap().history.undo.last().unwrap().label, "Typing");
    }
}

/// A failed temporary reselection must preserve an unrelated real Type range, not only DocState.
#[test]
fn review_598368_failed_replace_preserves_live_type_range_and_typing() {
    let _context = FixtureContext::hold();
    let directory = TestDirectory::new();
    let (good, bad, reason) = review_598368_sources(&directory.0);
    for succeeds in [true, false] {
        let mut session = Session::new();
        session.add_document(Document::new(400.0, 300.0), None);
        let a = NodeId(session.execute("shape.rectangle", &json!({"x":10,"y":10,"width":20,"height":20})).unwrap()["id"].as_u64().unwrap());
        let b = NodeId(
            session.execute("text.create", &json!({"x":200,"y":100,"text":"Bravo","font":"Source Sans 3","size":20})).unwrap()["id"]
                .as_u64()
                .unwrap(),
        );
        session.execute("select.set", &json!({"ids":[a.0]})).unwrap();
        let params = json!({"path":if succeeds {&good} else {&bad},"replace":true,"link":false});
        let read = session.prepare_place(&params).unwrap().read().expect("CONTROL: actual async read succeeds before adoption");
        let (view, options) = review_598368_type_range(&mut session, b);
        let before = review_597585_replace_snapshot(&session);
        let b_before = document(&session).node(b).unwrap().clone();
        let result = session.place_read(read);
        if succeeds {
            result.expect("CONTROL: normal Replace finishes before the Type tool observes the final selection");
            review_598368_successful_type_replace(&session, a, b, &b_before);
            continue;
        }
        let error = result.expect_err("CONTROL: chosen native adoption validation fails after temporary reselection");
        assert!(error.to_string().contains(&reason), "CONTROL: the ordinary expected adoption cause: {error}");
        assert_eq!(review_597585_replace_snapshot(&session), before, "document, selection, history and journal roll back before tool-state oracles");
        assert_eq!(session.tool_id(), "type");
        assert_eq!(session.tool_options(), options, "REGRESSION: failure preserves the actual caret and selected character range B");
        assert!(session.tool_wants_text());
        session.tool_text("Z", view).unwrap();
        assert_eq!(review_598368_text(&session, b), "Zavo", "REGRESSION: real typing replaces the retained Br range");
        session.tool_text("!", view).unwrap();
        assert_eq!(review_598368_text(&session, b), "Z!avo", "continued typing uses the retained new caret");
        session.keep_typing().unwrap();
        assert_eq!(review_598368_text(&session, b), "Z!avo");
        assert!(document(&session).node(a).is_some(), "failed Replace never consumes A");
    }
}

fn review_598368_all_skipped_queue(session: &mut Session, directory: &Path, bad: &Document, rejected: &Path, expected_error: &str) {
    // Even when every file is rejected, the same async completion reports them all without
    // replacing the already loaded valid cursor. Keep the actual first validation cause.
    let rejected_last = directory.join("rejected-last.vectorcraft");
    let loaded = write_native(&rejected_last, bad);
    assert_eq!(loaded.composite_fonts, bad.composite_fonts, "CONTROL: the second copy retains the same rejected definitions");
    let before = review_597585_replace_snapshot(session);
    let cursor = session.tool_options();
    let loads = session.place_queue_loads();
    let params = json!({"paths": [rejected_last, rejected], "link": false, "thumbnail": 8});
    let read = session.prepare_place_queue(&params).unwrap().read().expect("CONTROL: all-skipped async read returns its per-file results");
    let error = session.place_queue_read(read).expect_err("CONTROL: all-skipped completion does not load an empty cursor").to_string();
    assert_eq!(review_597585_replace_snapshot(session), before);
    assert_eq!(session.tool_id(), "place");
    assert_eq!(session.tool_options(), cursor);
    assert_eq!(session.place_queue_loads(), loads);
    assert!(error.contains(expected_error), "the first existing cause is retained: {error}");
    let first = error.find("rejected-last.vectorcraft").expect("REGRESSION: first skipped file is named");
    let second = error.find("rejected.vectorcraft").expect("REGRESSION: later skipped file is named");
    assert!(first < second, "REGRESSION: skipped files retain input order: {error}");
    assert_eq!(error.matches(expected_error).count(), 2, "REGRESSION: both skipped reasons remain present: {error}");
}

fn review_598368_type_range(session: &mut Session, b: NodeId) -> (vectorcraft_engine::ViewInfo, Value) {
    use vectorcraft_tools::{Mods, ToolKey};
    let view = review_598368_type_at_end(session, b);
    session.tool_key(ToolKey::Home, Mods::default(), view).unwrap();
    for _ in 0..2 {
        session.tool_key(ToolKey::Right, Mods { shift: true, ..Mods::default() }, view).unwrap();
    }
    let options = session.tool_options();
    assert_eq!(options["editing"], b.0);
    assert_eq!((options["start"].clone(), options["end"].clone()), (json!(0), json!(2)), "CONTROL: actual keys select the first two characters");
    assert_eq!(options["typing"], false, "CONTROL: no pending typing can explain losing this edit");
    assert!(!session.in_interaction());
    assert_eq!(session.doc().unwrap().selection.objects, vec![b]);
    (view, options)
}

fn review_598368_successful_type_replace(session: &Session, a: NodeId, b: NodeId, b_before: &Node) {
    assert!(document(session).node(a).is_none());
    assert_eq!(document(session).node(b), Some(b_before));
    let journal: Vec<_> = session.journal.iter().rev().take(2).rev().map(|(id, _)| id.as_str()).collect();
    assert_eq!(journal, ["select.set", "file.place"], "CONTROL: successful command depth and two-entry journal stay intact");
    assert!(session.tool_options()["editing"].is_null(), "CONTROL: a successful replacement ends the old text edit normally");
}
