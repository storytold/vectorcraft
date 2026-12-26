use std::sync::Arc;
use std::time::SystemTime;

use craft::behavior::{EditEvent, Mixed, Preview};
use craft::font_manager::picker::{FontFilters, FontPickerSettings, FontPickerStore};

use crate::VectorcraftApp;

/// An app with a new document holding type set in each of `fonts`, one text object each.
fn app_with_type(fonts: &[&str]) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", serde_json::json!({})).unwrap();
    for (i, font) in fonts.iter().enumerate() {
        app.run("text.create", serde_json::json!({"x": 20, "y": 40 + 30 * i, "text": "Type", "font": font})).unwrap();
    }
    app
}

/// The Document set's families, sorted.
fn used(app: &mut VectorcraftApp) -> Vec<String> {
    let mut names = super::document_family_set(app).to_vec();
    names.sort();
    names
}

/// A pick of `after` over `before`, as the picker raises it.
fn set(before: &str, after: &str) -> EditEvent<String> {
    EditEvent::set(Mixed::Same(before.to_string()), after.to_string(), "Font Family".into(), None)
}

/// The Document set agrees with the families the document's type uses (hidden and locked type included, a missing
/// family left out of nothing: it is named as it is), and gives the same set again when nothing changed.
#[test]
fn the_document_filter_lists_the_families_the_documents_type_uses() {
    let mut app = app_with_type(&["Source Serif 4", "Inter"]);
    app.run("object.hide", serde_json::json!({})).unwrap();
    app.run("text.create", serde_json::json!({"x": 20, "y": 120, "text": "Locked", "font": "Source Sans 3"})).unwrap();
    app.run("object.lock", serde_json::json!({})).unwrap();
    app.run("text.create", serde_json::json!({"x": 20, "y": 150, "text": "Missing", "font": "Missing Family 7059"})).unwrap();
    let db = vectorcraft_text::FontDb::global();
    // Tests running alongside register composite fonts and load fonts in the process-wide database;
    // their changes wait until this test ends, so both listings of every family are the same.
    let _steady = vectorcraft_text::test_fonts::steady_fonts(db);
    let used_by_doc = super::document_families(db, &app.session.active().unwrap().doc);
    let mut names: Vec<_> = used_by_doc.iter().cloned().collect();
    names.sort();
    assert_eq!(names, ["inter", "missing family 7059", "source sans 3", "source serif 4"], "each run's family, as named");
    assert_eq!(used(&mut app), names, "the set the picker reads is the document's");
    assert_eq!(used(&mut app), names, "the same set back when nothing changed");
}

/// Type kept in a graph design counts as the document's type, as type in a symbol does.
#[test]
fn the_document_filter_counts_type_in_graph_designs() {
    let mut app = app_with_type(&["Inter"]);
    let id = app.run("text.create", serde_json::json!({"x": 20, "y": 90, "text": "Bar", "font": "JetBrains Mono"})).unwrap()["id"].as_u64().unwrap();
    let art = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).cloned().expect("the new type");
    app.run("edit.undo", serde_json::json!({})).unwrap();
    let mut doc = (*app.session.active().unwrap().doc).clone();
    let db = vectorcraft_text::FontDb::global();
    assert!(!super::document_families(db, &doc).contains("jetbrains mono"));
    doc.graph_designs.push(vectorcraft_doc::GraphDesign { name: "Bars".into(), art: std::sync::Arc::new(art) });
    let mut names: Vec<_> = super::document_families(db, &doc).into_iter().collect();
    names.sort();
    assert_eq!(names, ["inter", "jetbrains mono"]);
}

/// Type in the art of a stored scatter brush counts as the document's type, as a scatter stroke
/// draws it, after a malformed library entry too. Type in an art or pattern brush's art does not,
/// as those brushes leave type out when they bend their art.
#[test]
fn the_document_filter_counts_type_in_scatter_brushes() {
    let mut app = app_with_type(&["Inter"]);
    let mut art = |font: &str| {
        let id = app.run("text.create", serde_json::json!({"x": 20, "y": 90, "text": "Dot", "font": font})).unwrap()["id"].as_u64().unwrap();
        let node = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).cloned().expect("the new type");
        app.run("edit.undo", serde_json::json!({})).unwrap();
        node
    };
    let (scatter, bent, tiled) = (art("JetBrains Mono"), art("Source Serif 4"), art("Source Sans 3"));
    let brush = |name: &str, kind| serde_json::to_value(vectorcraft_brush::Brush { name: name.into(), kind }).unwrap();
    let library = serde_json::json!([
        {"name": "Broken", "type": "scatter", "art": 7},
        brush("Art", vectorcraft_brush::BrushKind::Art(vectorcraft_brush::ArtBrush { art: bent, ..Default::default() })),
        brush("Pattern", vectorcraft_brush::BrushKind::Pattern(vectorcraft_brush::PatternBrush { side: tiled, ..Default::default() })),
        brush("Dots", vectorcraft_brush::BrushKind::Scatter(vectorcraft_brush::Scatter { art: scatter, ..Default::default() })),
    ]);
    let mut doc = (*app.session.active().unwrap().doc).clone();
    doc.unknown.insert(vectorcraft_brush::DOC_KEY.into(), library);
    let db = vectorcraft_text::FontDb::global();
    let mut names: Vec<_> = super::document_families(db, &doc).into_iter().collect();
    names.sort();
    assert_eq!(names, ["inter", "jetbrains mono"]);
}

/// A scatter brush made of type keeps its family in the Document filter after the type is deleted;
/// deleting the brush takes the family out, and undoing the deletion brings it back.
#[test]
fn the_document_filter_follows_a_scatter_brushs_edits_and_undo() {
    let mut app = app_with_type(&["Inter"]);
    let id = app.run("text.create", serde_json::json!({"x": 20, "y": 90, "text": "Dot", "font": "JetBrains Mono"})).unwrap()["id"].clone();
    let name = app.run("brush.new", serde_json::json!({"type": "scatter", "name": "Type Dots"})).unwrap()["name"].clone();
    app.run("edit.clear", serde_json::json!({"ids": [id]})).unwrap();
    // The set is cached in `app.canvas.document_families`, so each edit has to get past what the cache keeps.
    assert_eq!(used(&mut app), ["inter", "jetbrains mono"], "the brush's type");
    app.run("brush.delete", serde_json::json!({"name": name})).unwrap();
    assert_eq!(used(&mut app), ["inter"], "the brush deleted");
    app.run("edit.undo", serde_json::json!({})).unwrap();
    assert_eq!(used(&mut app), ["inter", "jetbrains mono"], "the deletion undone");
}

/// A run whose family and style were split from a PostScript name (as an importer without the font
/// splits one) counts under the family of the installed font of that name, found with its style.
#[test]
fn the_document_filter_finds_a_postscript_name_split_into_family_and_style() {
    let mut app = app_with_type(&[]);
    let id = app.run("text.create", serde_json::json!({"x": 20, "y": 90, "text": "Split", "font": "Inter"})).unwrap()["id"].as_u64().unwrap();
    let mut art = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).cloned().expect("the new type");
    app.run("edit.undo", serde_json::json!({})).unwrap();
    let vectorcraft_doc::NodeKind::Text(t) = &mut art.kind else { panic!("type") };
    for r in &mut t.runs {
        // SourceSans3-Semibold, split after "Semi".
        r.style.font_family = "SourceSans3Semi".into();
        r.style.font_style = "bold".into();
    }
    let mut doc = (*app.session.active().unwrap().doc).clone();
    doc.graph_designs.push(vectorcraft_doc::GraphDesign { name: "Split".into(), art: std::sync::Arc::new(art) });
    let db = vectorcraft_text::FontDb::global();
    let names: Vec<_> = super::document_families(db, &doc).into_iter().collect();
    assert_eq!(names, ["source sans 3"]);
}

/// The one filter store: a filter set through one picker is on in the next one, and `store` keeps it in
/// `app.ui.font_filters`, where every picker's binding reads it.
#[test]
fn a_filter_chosen_in_one_panels_menu_is_on_in_the_others() {
    let mut app = app_with_type(&[]);
    let before = super::picker_settings(&app);
    let mut first = super::hold(&mut app);
    assert!(!first.filters.favorites && !first.filters.variable, "off by default");
    first.filters.favorites = true;
    first.filters.variable = true;
    first.store(&mut app, &before);
    assert!(app.ui.font_filters.favorites && app.ui.font_filters.variable, "kept in the shared store");
    let second = super::hold(&mut app);
    assert!(second.filters.favorites && second.filters.variable, "on in the next picker");
    let mut third = super::hold(&mut app);
    third.filters.clear();
    third.store(&mut app, &before);
    assert!(!super::hold(&mut app).filters.any(), "cleared everywhere");
}

/// A font previewed from the picker does not change what the Document set lists: the family the previewed text had
/// stays listed, though no other type uses it. A pick follows the document, and so does undo.
#[test]
fn a_preview_keeps_the_document_filters_families() {
    let owner = egui::Id::unique("font-test");
    let mut app = app_with_type(&["Source Serif 4", "Inter"]);
    assert_eq!(used(&mut app), ["inter", "source serif 4"]);
    // The selected text, the only type in Inter, previewed in Source Serif 4.
    super::apply_preview(&mut app, owner, Preview::Shows("Source Serif 4".into()), None);
    assert!(app.session.active().unwrap().interaction.is_some(), "the preview is open");
    assert_eq!(used(&mut app), ["inter", "source serif 4"], "the preview leaves the set as it was");
    super::apply_preview(&mut app, owner, Preview::Shows("Inter".into()), None);
    assert_eq!(used(&mut app), ["inter", "source serif 4"], "previewing back changes nothing");
    super::apply_family(&mut app, set("Inter", "Source Serif 4"), None);
    assert_eq!(used(&mut app), ["source serif 4"], "the pick is an edit: Inter is no longer used");
    app.run("edit.undo", serde_json::json!({})).unwrap();
    assert_eq!(used(&mut app), ["inter", "source serif 4"], "undo lists it again");
}

/// A document without type has an empty Document set.
#[test]
fn the_document_filter_on_an_empty_document_or_none() {
    let mut app = app_with_type(&[]);
    assert!(used(&mut app).is_empty());
}

/// The font list draws each family's sample in its own face, and egui hints text by default, so a TrueType face
/// without hinting instructions goes through the automatic hinter. A Hebrew letter in such a face that is a bar 20
/// by 700 thousandths of an em lays out. The layout runs on a thread of its own, and the test fails when it has not
/// ended after 300 s.
#[test]
fn a_face_without_hinting_instructions_lays_out_a_tall_hebrew_letter() {
    use egui::epaint::text::{FontData, FontDefinitions, FontFamily, FontId, FontTweak, Fonts, TextOptions};
    use vectorcraft_text::{FileFontInfo, FileGlyph, build_file_font};

    let mut glyph = FileGlyph { ch: '\u{5d1}', outline: Default::default(), advance: 300.0 };
    glyph.outline.move_to((0.0, 0.0));
    glyph.outline.line_to((0.0, 700.0));
    glyph.outline.line_to((20.0, 700.0));
    glyph.outline.line_to((20.0, 0.0));
    glyph.outline.close_path();
    let info = FileFontInfo { family: "Unhinted Bar".into(), style: "Regular".into(), ..Default::default() };
    let bytes = build_file_font(&info, &[glyph]).unwrap();
    let family = FontFamily::Name("Unhinted Bar".into());
    let mut definitions = FontDefinitions::empty();
    definitions.font_data.insert("Unhinted Bar".into(), Arc::new(FontData::from_owned(bytes).tweak(FontTweak::default())));
    definitions.families.insert(family.clone(), vec!["Unhinted Bar".into()]);
    let options = TextOptions::default();
    assert!(options.font_hinting, "egui hints text by default");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut fonts = Fonts::new(options, definitions);
        let mut view = fonts.with_pixels_per_point(1.0);
        let font_id = FontId::new(14.0, family);
        let in_face = view.has_glyph(&font_id, '\u{5d1}');
        let galley = view.layout_no_wrap("\u{5d1}".into(), font_id, egui::Color32::BLACK);
        tx.send((in_face, galley.size())).ok()
    });
    let (in_face, size) = rx.recv_timeout(std::time::Duration::from_secs(300)).unwrap_or_else(|e| panic!("laying out U+05D1: {e}"));
    assert!(in_face, "the face maps U+05D1");
    assert!(size.x > 0.0, "the letter is laid out with its advance: {size:?}");
}

/// A fixed time the Recently Added tests count from.
fn clock() -> SystemTime {
    SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000)
}

const DAY: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// Runs `run` until the process-wide font database held still through it: tests running alongside add fonts to it,
/// and the cache under test is keyed by its generation.
fn while_fonts_hold_still<T>(mut run: impl FnMut() -> T) -> T {
    let db = vectorcraft_text::FontDb::global();
    for _ in 0..20 {
        // The font folders' first scan changes the generation: it runs before the generation is read.
        db.family_list();
        let generation = db.generation();
        let out = run();
        if db.generation() == generation {
            return out;
        }
    }
    panic!("the fonts kept changing");
}

/// Seeds the Recently Added cache with `seeded`, found at `found_at` and good until `recheck_at`.
fn seed_recently_added(app: &mut VectorcraftApp, found_at: SystemTime, recheck_at: Option<SystemTime>) {
    let generation = vectorcraft_text::FontDb::global().generation();
    app.canvas.recently_added = Some((generation, found_at, Arc::from(vec!["Seeded".to_string()]), recheck_at));
}

/// The cached list is kept until its recheck time and the database is read again from then on.
#[test]
fn the_recently_added_filter_drops_families_as_their_30_days_end() {
    let (cached, later) = while_fonts_hold_still(|| {
        let mut app = app_with_type(&[]);
        seed_recently_added(&mut app, clock(), Some(clock() + DAY));
        (super::recently_added_set(&mut app, clock()).to_vec(), super::recently_added_set(&mut app, clock() + DAY).to_vec())
    });
    assert_eq!(cached, ["Seeded"], "kept before its recheck time");
    assert!(!later.contains(&"Seeded".to_string()), "read again at its recheck time: {later:?}");
}

/// When the clock goes back before the time the list was found for (the system clock is set back), the
/// families are found again rather than the list kept.
#[test]
fn the_recently_added_filter_finds_its_families_again_when_the_clock_goes_back() {
    let (cached, earlier) = while_fonts_hold_still(|| {
        let mut app = app_with_type(&[]);
        seed_recently_added(&mut app, clock(), None);
        (super::recently_added_set(&mut app, clock()).to_vec(), super::recently_added_set(&mut app, clock() - DAY).to_vec())
    });
    assert_eq!(cached, ["Seeded"]);
    assert!(!earlier.contains(&"Seeded".to_string()), "found again a day earlier: {earlier:?}");
}

/// The recheck time is read only while the Recently Added filter is on, and it reports whether the clock is past it.
#[test]
fn the_recently_added_recheck_follows_the_filter_and_the_clock() {
    let mut app = app_with_type(&[]);
    seed_recently_added(&mut app, clock(), Some(clock() + DAY));
    assert_eq!(super::recently_added_recheck_at(&app, clock()), None, "the filter is off");
    app.ui.font_filters.sets.push(super::ADDED_SET.into());
    assert_eq!(super::recently_added_recheck_at(&app, clock()), Some((clock() + DAY, false)), "before the recheck time");
    assert_eq!(super::recently_added_recheck_at(&app, clock() + DAY), Some((clock() + DAY, false)), "at the recheck time");
    // A `SystemTime` counts in steps of 100 nanoseconds on Windows.
    let tick = std::time::Duration::from_nanos(100);
    assert_eq!(super::recently_added_recheck_at(&app, clock() + DAY + tick), Some((clock() + DAY, true)), "just after the recheck time");
    seed_recently_added(&mut app, clock(), None);
    assert_eq!(super::recently_added_recheck_at(&app, clock()), None, "a list with no recheck time");
}

/// The size a picker writes becomes Font Preview Size, which sizes every picker's rows, and the host is asked to
/// write the preferences file. The document is left as it was: a font previewed on the selected type stays
/// previewed, and the change adds no undo step.
#[test]
fn a_preview_size_asked_for_sets_the_preference_and_keeps_the_preview() {
    // PLAN: assumed `craft::font_manager::FontPreviewSize` is the picker's size enum
    use craft::font_manager::picker::FontPreviewSize;
    let owner = egui::Id::unique("font-test");
    let mut app = app_with_type(&[]);
    let id = app.run("text.create", serde_json::json!({"x": 20, "y": 90, "text": "Size", "font": "Inter"})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", serde_json::json!({"ids": [id]})).unwrap();
    let font = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => t.first_style().font_family,
        _ => String::new(),
    };
    super::apply_preview(&mut app, owner, Preview::Shows("Source Serif 4".into()), None);
    assert_eq!(font(&app), "Source Serif 4");
    assert!(!app.take_prefs_changed(), "nothing to write yet");
    let undo_depth = |app: &VectorcraftApp| app.session.doc().unwrap().history.undo.len();
    let depth = undo_depth(&app);
    // The size the rows have: nothing changes.
    let before = super::picker_settings(&app);
    super::store_picker_settings(&mut app, &before, before.clone());
    assert!(!app.take_prefs_changed(), "nothing to write for the size the rows have");
    let mut after = before.clone();
    after.preview = FontPreviewSize::Large;
    super::store_picker_settings(&mut app, &before, after);
    assert_eq!(app.session.prefs.font_preview_size, "large");
    assert_eq!(undo_depth(&app), depth, "the size is not an undo step");
    assert!(app.take_prefs_changed(), "the host is asked to write the preferences file");
    assert_eq!(app.ui.engine_prefs["fontPreviewSize"], "large");
    assert!(app.session.in_interaction(), "the preview is still open");
    assert_eq!(font(&app), "Source Serif 4", "the preview stays on the type");
    super::apply_preview(&mut app, owner, Preview::Ended, None);
    assert_eq!(font(&app), "Inter");
    app.run("edit.undo", serde_json::json!({})).unwrap();
    assert!(
        app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).is_none(),
        "undo takes the type away: no step was added for the size"
    );
}

/// The default picker preferences, for a table cell's picker that changes none of them.
struct DefaultStore;

impl FontPickerStore for DefaultStore {
    fn settings(&self) -> FontPickerSettings {
        FontPickerSettings::default()
    }

    fn filters(&self) -> FontFilters {
        FontFilters::default()
    }

    fn set_settings(&self, _: FontPickerSettings) {}

    fn set_filters(&self, _: FontFilters) {}
}

/// The family fields that share one dropdown size, the bars' and the Character controls' in the Properties panel, and
/// between them the picker of a Composite Fonts table cell. They are as wide as a docked panel in a window of any width.
fn family_fields(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    use craft::ui::contract::{Bind, Show as _};
    ui.set_width(crate::tests::panel_harness::ROOM.x);
    super::font_fields(app, ui);
    let library = crate::font_library::LibraryFonts::default();
    let sets = super::family_sets(None, &[], &library);
    super::family_picker_with_store("Table font", Bind::given("Inter".to_owned()), &DefaultStore, &sets).show(ui);
    crate::panels::character::controls(app, ui, craft::text::ui::character::CharacterRows::PROPERTIES);
}

/// A size dragged in the Properties panel's family dropdown is the size the bars' family dropdown opens at, and a
/// Composite Fonts table cell's dropdown does not take it.
#[test]
fn the_family_dropdowns_share_a_dragged_size_and_a_table_cells_does_not_take_it() {
    use craft::ui::runtime::overlay::open_popups;
    use egui::{Key, Modifiers, Vec2, vec2};

    use crate::tests::panel_harness::Panel;

    let mut app = app_with_type(&["Inter"]);
    app.run("select.all", serde_json::json!({})).unwrap();
    let mut panel = Panel::new(app, family_fields);
    // A drag may take a dropdown to the window's edge, while one that opens keeps a margin there. This window has room
    // for the dragged size and the margin, so the two sizes compare exactly.
    panel.room(vec2(1600.0, 1600.0));
    let popup = |panel: &Panel| {
        let popups = open_popups(panel.ctx());
        assert_eq!(popups.len(), 1, "the family dropdown is the one open popup: {popups:?}");
        popups[0].2
    };
    let open = |panel: &mut Panel, field: &str| {
        panel.focus(field);
        panel.key(Key::ArrowDown, Modifiers::ALT);
        for _ in 0..10 {
            panel.frame();
        }
        popup(panel)
    };
    let close = |panel: &mut Panel| {
        panel.key(Key::Escape, Modifiers::NONE);
        for _ in 0..12 {
            panel.frame();
        }
        assert!(open_popups(panel.ctx()).is_empty(), "Escape closes the dropdown");
    };
    let close_to = |a: Vec2, b: Vec2| (a - b).abs().max_elem() < 1.5;

    let start = open(&mut panel, "Font family");
    let corner = start.right_bottom() - Vec2::splat(3.0);
    panel.drag_between(corner, corner + vec2(120.0, 90.0), Modifiers::NONE);
    for _ in 0..3 {
        panel.frame();
    }
    let dragged = popup(&panel);
    assert!((dragged.size() - start.size()).min_elem() > 50.0, "the corner resizes the dropdown: {start:?} -> {dragged:?}");
    let window = panel.ctx().content_rect();
    assert!(
        window.shrink(20.0).contains(dragged.right_bottom()),
        "the dragged dropdown stays clear of the window's edges: {dragged:?} in {window:?}"
    );
    close(&mut panel);

    let bar = open(&mut panel, "Font Family");
    assert!(close_to(bar.size(), dragged.size()), "the bars' dropdown opens at the dragged size: {bar:?}, {dragged:?}");
    close(&mut panel);

    let table = open(&mut panel, "Table font");
    assert!(!close_to(table.size(), dragged.size()), "the table cell's dropdown keeps its own size: {table:?}, {dragged:?}");
}

#[test]
fn hovering_a_font_style_previews_and_only_a_pick_enters_history() {
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};

    use crate::tests::panel_harness::Panel;

    let styles = vectorcraft_text::FontDb::global().styles("Source Sans 3");
    assert!(styles.len() >= 2, "{styles:?}");
    let mut app = app_with_type(&[]);
    let params = serde_json::json!({"x": 20, "y": 90, "text": "Style", "font": "Source Sans 3", "style": styles[0]});
    let id = app.run("text.create", params).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", serde_json::json!({"ids": [id]})).unwrap();
    let mut panel = Panel::new(app, super::font_fields);
    let state = |panel: &Panel| {
        let app = panel.app();
        let style = match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
            vectorcraft_doc::NodeKind::Text(t) => t.first_style().font_style,
            _ => String::new(),
        };
        (style, app.session.doc().unwrap().history.undo.len())
    };
    let before = state(&panel);
    assert_eq!(before.0, styles[0]);
    panel.click_role("Style", Role::COMBO_BOX);
    panel.hover(&styles[1]);
    panel.frame();
    assert_eq!(state(&panel), (styles[1].clone(), before.1), "hover previews the style without changing undo history");
    panel.key(Key::Escape, Modifiers::NONE);
    panel.frame();
    assert_eq!(state(&panel), before, "Escape leaves the style as it was");
    panel.click_role("Style", Role::COMBO_BOX);
    panel.hover(&styles[1]);
    panel.click(&styles[1]);
    panel.frame();
    let (style, undo) = state(&panel);
    assert_eq!(style, styles[1], "the picked style remains after the list closes");
    assert_eq!(undo, before.1 + 1, "the choice is one undo step");
}

#[test]
fn changing_selection_cancels_the_hover_preview_before_selecting() {
    let mut app = app_with_type(&[]);
    let other = app.run("text.create", serde_json::json!({"x": 20, "y": 100, "text": "Other"})).unwrap()["id"].as_u64().unwrap();
    let id = app.run("text.create", serde_json::json!({"x": 20, "y": 150, "text": "Preview", "font": "Inter"})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", serde_json::json!({"ids": [id]})).unwrap();
    let read_font = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(text) => text.first_style().font_family,
        _ => panic!("expected a text object"),
    };
    let owner = egui::Id::unique("changing selection");
    super::apply_preview(&mut app, owner, Preview::Shows("Source Serif 4".into()), None);
    assert_eq!(read_font(&app), "Source Serif 4");
    app.run("select.set", serde_json::json!({"ids": [other]})).unwrap();
    super::apply_preview(&mut app, owner, Preview::Ended, None);
    assert_eq!(read_font(&app), "Inter");
    assert!(!app.session.in_interaction());
    let state = app.session.active().unwrap();
    assert!(state.selection.contains(vectorcraft_doc::NodeId(other)));
    assert!(state.history.redo.is_empty());

    app.run("select.set", serde_json::json!({"ids": [id]})).unwrap();
    super::apply_preview(&mut app, owner, Preview::Shows("Source Serif 4".into()), None);
    app.run("document.find", serde_json::json!({"text": "Other"})).unwrap();
    assert_eq!(read_font(&app), "Source Serif 4");
    app.run("document.find", serde_json::json!({"text": "Other", "select": true})).unwrap();
    assert_eq!(read_font(&app), "Inter");
    assert!(app.session.active().unwrap().selection.contains(vectorcraft_doc::NodeId(other)));

    app.run("select.set", serde_json::json!({"ids": [id]})).unwrap();
    let undo = app.session.active().unwrap().history.undo.len();
    super::apply_preview(&mut app, owner, Preview::Shows("Source Serif 4".into()), None);
    app.run("command.batch", serde_json::json!({"commands": []})).unwrap();
    assert_eq!(read_font(&app), "Inter");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
}

#[test]
fn a_stale_font_picker_cannot_cancel_a_new_interaction() {
    let mut app = app_with_type(&[]);
    let id = app.run("text.create", serde_json::json!({"x": 20, "y": 160, "text": "Preview", "font": "Inter"})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", serde_json::json!({"ids": [id]})).unwrap();
    let owner = egui::Id::unique("stale picker");
    super::apply_preview(&mut app, owner, Preview::Shows("Source Serif 4".into()), None);
    assert!(super::owns_preview(&app));
    app.session.cancel_interaction().unwrap();
    app.begin_interaction("New edit").unwrap();
    super::apply_preview(&mut app, owner, Preview::Ended, None);
    assert_eq!(app.session.active().unwrap().interaction.as_ref().unwrap().label, "New edit");
}

/// Drawing catalog samples does not load their document families on the UI thread.
#[test]
fn catalog_menu_samples_do_not_load_document_families_while_painting() {
    use craft::ui::primitives::ContentPainterCx;
    use craft::ui::runtime::env::Env;
    use craft::ui::style::SurfaceKind;
    use craft::ui::testing::Fixture;

    let families = ["Inter", "Source Sans 3", "Source Serif 4"];
    let catalog = vectorcraft_text::FontDb::global().catalog();
    assert!(families.iter().all(|family| catalog.resolve(family, "Regular").is_some()));
    let mut fixture = Fixture::new(move |ui| {
        let env = Env::of(ui);
        let cx = ContentPainterCx::new(ui.painter().clone(), &env, SurfaceKind::Panel.ink());
        for (row, family) in families.iter().enumerate() {
            let at = ui.max_rect().min + egui::vec2(0.0, row as f32 * 30.0);
            let rect = egui::Rect::from_min_size(at, egui::vec2(160.0, 24.0));
            super::paint_family_sample(&cx, rect, family, "Regular", None, false);
        }
    });

    super::SAMPLE_DB_LOOKUPS.with(|count| count.set(0));
    fixture.settle();
    let ui_lookups = super::SAMPLE_DB_LOOKUPS.with(|count| count.replace(0));
    assert_eq!(ui_lookups, 0, "catalog previews need no document-family lookups while painting");
    assert_eq!(fixture.texts().iter().filter(|text| text.text == "Sample").count(), families.len());
}

/// Preview coverage is decided before painting, with the same supported-text and fallback results.
#[test]
fn custom_sample_coverage_is_not_checked_while_painting() {
    use craft::behavior::keyed;
    use craft::ui::contract::ShowCollection as _;
    use craft::ui::list::{List, ListRow, ThumbAspect, ThumbSize};
    use craft::ui::testing::Fixture;

    let mut fixture = Fixture::new(|ui| {
        let requests = [(0, "Latin"), (1, "雅楽")];
        let source = keyed(&requests, |(index, _)| *index);
        List::<usize>::new("Example Font List").show_items(ui, &source, &mut |index, row| {
            let text = requests.get(*index).map(|(_, text)| *text);
            let text = super::covered_sample(row, "Source Serif 4", "Regular", text);
            ListRow::new(format!("Row {index}")).thumb_aspect(ThumbSize::Medium, ThumbAspect::new(8, 1), move |cx, rect| {
                super::SAMPLE_COVERAGE_CHECKS.with(|count| count.set(0));
                super::paint_family_sample(cx, rect, "Source Serif 4", "Regular", text, false);
                let ui_checks = super::SAMPLE_COVERAGE_CHECKS.with(|count| count.replace(0));
                assert_eq!(ui_checks, 0, "the paint pass does not check the document face's character coverage");
            })
        });
    });
    let info = craft::host::AppInfo { id: "font-sample-test", name: "Font Sample Test", version: "1" };
    fixture.host(std::sync::Arc::new(craft::host::Host::builder(info).jobs(std::sync::Arc::new(craft::host::InlineJobs)).build()));
    fixture.settle();
    let texts = fixture.texts();
    assert!(texts.iter().any(|run| run.text == "Latin"), "supported text is shown: {texts:?}");
    assert!(texts.iter().any(|run| run.text == "Sample"), "unsupported text shows the generic sample: {texts:?}");
}
