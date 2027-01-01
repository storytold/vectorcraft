// PLAN: assumed `GlyphCell`, `CellInfo`, `AlternatePick`, the `GlyphSource` trait, `GlyphsPanelSettings`, `VcGlyphs`, `Fit`, `Pick`,
// `activate`, `pick_alternate`, `marked_cell`, `menu_rows`, `menu_states` and `run` reach this module through `use super::*`
// (type-w15 imports them in `glyphs.rs`).
use craft::font_manager::glyphs::RecentGlyph;
use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_text::FontDb;

use super::*;

include!("../../tests/support/panels/glyphs/tests.rs");

fn undo_len(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// The plain text of the text object `id`.
fn plain_of(app: &VectorcraftApp, id: u64) -> String {
    match &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.plain_text(),
        _ => panic!("text"),
    }
}

/// The face the panel browses: the chosen font, else the selected text's.
fn browsed(app: &VectorcraftApp) -> (String, String) {
    app.ui
        .glyphs_font
        .clone()
        .or_else(|| crate::panels::character::text_style(app).map(|(s, _)| (s.font_family, s.font_style)))
        .unwrap_or_else(|| (vectorcraft_text::FALLBACK_FAMILY.to_string(), "Regular".to_string()))
}

/// The panel's cell source, as the panel builds it.
fn source(app: &mut VectorcraftApp) -> VcGlyphs {
    VcGlyphs::of(app)
}

/// The cells the panel lists for `category` of the browsed face.
fn listed(app: &mut VectorcraftApp, category: &str) -> Vec<GlyphCell> {
    let (family, style) = browsed(app);
    source(app).cells(&family, &style, category)
}

/// What the source says about `cell` of the browsed face.
fn cell_info(app: &mut VectorcraftApp, cell: GlyphCell) -> CellInfo {
    let (family, style) = browsed(app);
    source(app).describe(&family, &style, cell)
}

/// The cells of the popup of `cell`, its own glyph first.
fn popup_of(app: &mut VectorcraftApp, cell: GlyphCell) -> Vec<GlyphCell> {
    let (family, style) = browsed(app);
    source(app).alternates(&family, &style, cell)
}

/// Use the popup of `cell` of the browsed face to pick `glyph`.
fn pick(app: &mut VectorcraftApp, cell: GlyphCell, glyph: GlyphCell) {
    pick_alternate(app, cell, glyph, None);
}

/// A double-click on `cell` of the browsed face.
fn activate(app: &mut VectorcraftApp, cell: GlyphCell) {
    super::activate(app, cell, None);
}

/// The insertion of `ch` from a cell of the browsed face.
fn insert(app: &mut VectorcraftApp, ch: char) -> Option<Value> {
    super::insert(app, ch, None)
}

/// A recent `glyph` that was picked from `family` Regular.
fn recent_of(glyph: &str, family: &str) -> RecentGlyph {
    RecentGlyph::new(glyph, GlyphFont::new(family, "Regular"))
}

/// The text color the cells of color glyphs are drawn in.
const INK: Color32 = Color32::from_rgb(20, 90, 200);

/// The app with the panel showing `family`, a font of these tests.
fn browsing(family: &str, font: Option<Vec<u8>>) -> VectorcraftApp {
    FontDb::global().add_font(font.expect("the test font builds"));
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.ui.glyphs_font = Some((family.to_string(), "Regular".to_string()));
    app
}

/// Whether the cell of `ch` has colors of its own in the font the panel shows, and its picture with [`INK`] as the text color.
fn drawn_cell(app: &mut VectorcraftApp, ch: char) -> (bool, ColorImage) {
    let (family, style) = browsed(app);
    let source = source(app).in_ink(INK);
    let cell = GlyphCell::Char(ch);
    (source.own_colors(&family, &style, cell), source.glyph(&family, &style, cell, 128).expect("the font has the character"))
}

/// Whether a pixel of `image` is `color`, give or take the rounding of a renderer.
fn shows_color(image: &ColorImage, color: Color32) -> bool {
    image.pixels.iter().any(|p| p.to_array().iter().zip(color.to_array()).all(|(a, b)| a.abs_diff(b) <= 2))
}

/// A color bitmap is drawn in its colors on a clear cell, and a letter of the same font that has none is a mask for the panel's tint.
#[test]
fn a_color_bitmap_is_drawn_in_its_own_colors() {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, COLOUR_LARGE, colour_bitmap_family, colour_bitmap_font};
    let [r, g, b, _] = COLOUR_LARGE;
    let bitmap = Color32::from_rgb(r, g, b);
    for sbix in [true, false] {
        let mut app = browsing(colour_bitmap_family(sbix), colour_bitmap_font(sbix));
        let (own, image) = drawn_cell(&mut app, COLOUR_CHAR);
        assert!(own, "sbix {sbix}");
        assert!(shows_color(&image, bitmap), "sbix {sbix}: the bitmap");
        assert!(!shows_color(&image, INK) && !shows_color(&image, Color32::WHITE), "sbix {sbix}: not the outline below it");
        assert_eq!(image.pixels[0], Color32::TRANSPARENT, "sbix {sbix}: clear beside the bitmap");
        let (own, image) = drawn_cell(&mut app, 'F');
        assert!(!own, "sbix {sbix}: a plain letter");
        assert!(shows_color(&image, Color32::WHITE), "sbix {sbix}: a plain letter is a mask");
    }
}

/// A bitmap that type leaves out for its compressed metadata gives the outline in the text color, as
/// type draws it. One whose pixels do not decode leaves the cell clear, as type draws nothing for it.
#[test]
fn an_unreadable_bitmap_is_shown_as_type_draws_it() {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, COLOUR_LARGE, COLOUR_PPEM, colour_bitmap_font_as, solid_png};
    let good = solid_png(COLOUR_PPEM.into(), COLOUR_LARGE);
    // The signature (8 bytes) and the IHDR chunk (25 bytes).
    let (header, rest) = good.split_at(33);
    let metadata = [header, &[0, 0, 0, 2], b"zTXt", &[0; 6], rest].concat();
    for sbix in [true, false] {
        let family = format!("Metadata Emoji {sbix}");
        let mut app = browsing(&family, colour_bitmap_font_as(&family, sbix, &metadata));
        let (own, image) = drawn_cell(&mut app, COLOUR_CHAR);
        assert!(own && shows_color(&image, INK), "{family}: the outline in the text color");
        let family = format!("Cut Emoji {sbix}");
        let mut app = browsing(&family, colour_bitmap_font_as(&family, sbix, header));
        let (own, image) = drawn_cell(&mut app, COLOUR_CHAR);
        assert!(own, "{family}");
        assert_eq!(image, ColorImage::filled([128, 128], Color32::TRANSPARENT), "{family}: a clear cell");
    }
}

/// A glyph of COLR layers is drawn in the font's palette, and its layer in the foreground color in the text color.
#[test]
fn a_layered_glyph_is_drawn_in_the_palette_and_the_text_color() {
    use vectorcraft_text::test_fonts::{COLOUR_CHAR, COLR_RED, colr_family, colr_font};
    let [r, g, b, _] = COLR_RED;
    let mut app = browsing(colr_family(false), colr_font(false));
    let (own, image) = drawn_cell(&mut app, COLOUR_CHAR);
    assert!(own);
    assert!(shows_color(&image, Color32::from_rgb(r, g, b)), "the palette's layer");
    assert!(shows_color(&image, INK), "the foreground layer");
    assert!(!drawn_cell(&mut app, 'F').0, "a letter without layers");
}

/// A glyph whose paint the app has no form for, a sweep gradient from red to blue, is drawn from its picture.
#[test]
fn a_glyph_painted_with_a_sweep_shows_its_colors() {
    use vectorcraft_text::test_fonts::{COLR_SWEEP_CHAR, colr_family, colr_font};
    let mut app = browsing(colr_family(true), colr_font(true));
    let (own, image) = drawn_cell(&mut app, COLR_SWEEP_CHAR);
    assert!(own);
    let mostly = |of: fn(Color32) -> [u8; 2]| image.pixels.iter().any(|&p| p.a() == 255 && of(p)[0] > 200 && of(p)[1] < 60);
    assert!(mostly(|p| [p.r(), p.b()]), "the red end");
    assert!(mostly(|p| [p.b(), p.r()]), "the blue end");
}

/// A glyph of an SVG document is drawn as the document draws it. One whose document does not read is its outline in the text color.
#[test]
fn an_svg_glyph_is_drawn_from_its_document_or_as_its_outline() {
    use vectorcraft_text::test_fonts::{SVG_CHAR, source_sans_gid, svg_font};
    let g = source_sans_gid(SVG_CHAR).unwrap();
    let green = format!("<svg xmlns=\"http://www.w3.org/2000/svg\"><g id=\"glyph{g}\"><path fill=\"#00ff00\" d=\"M0-700H600V0H0Z\"/></g></svg>");
    for (family, document, color) in [("Svgtest Cell", green.as_str(), Color32::GREEN), ("Svgtest Broken Cell", "<svg", INK)] {
        let mut app = browsing(family, svg_font(family, &[(g, g, document)]));
        let (own, image) = drawn_cell(&mut app, SVG_CHAR);
        assert!(own, "{family}");
        assert!(shows_color(&image, color), "{family}");
    }
}

/// The pictures of a font with color glyphs are made again when the text color changes. Those of another font are masks, which
/// any text color tints.
#[test]
fn the_revision_follows_the_text_color_for_color_fonts_only() {
    use vectorcraft_text::test_fonts::{alternates_family, alternates_font, colr_family, colr_font};
    let revisions = |family: &str, font| {
        let mut app = browsing(family, font);
        [INK, INK, Color32::WHITE].map(|ink| source(&mut app).in_ink(ink).revision())
    };
    let [first, same, other] = revisions(colr_family(false), colr_font(false));
    assert_eq!(first, same, "the same text color keeps the pictures");
    assert_ne!(first, other, "another text color");
    let [first, _, other] = revisions(alternates_family(true), alternates_font(true));
    assert_eq!(first, other, "a font without color glyphs");

    // The recent glyphs are drawn in their own fonts, whatever font the panel shows.
    let mut app = browsing(alternates_family(true), alternates_font(true));
    app.ui.glyphs_panel.recent = vec![recent_of("F", "Inter"), recent_of("F", colr_family(false))];
    let first = source(&mut app).in_ink(INK).revision();
    assert_ne!(source(&mut app).in_ink(Color32::WHITE).revision(), first, "a recent glyph of a color font");
    app.ui.glyphs_panel.recent.reverse();
    assert_eq!(source(&mut app).in_ink(INK).revision(), first, "another order of the recent glyphs keeps the pictures");
    app.ui.glyphs_panel.recent = vec![recent_of("F", "Inter")];
    let plain = source(&mut app).in_ink(INK).revision();
    assert_eq!(source(&mut app).in_ink(Color32::WHITE).revision(), plain, "recent glyphs without colors");
}

/// The selected character's instance of a variable font draws the recent glyphs of the style it is set in. The pictures are
/// made again when a character of another style is selected, and another order of the recent glyphs keeps them.
#[test]
fn the_revision_tells_which_face_draws_each_recent_font() {
    use vectorcraft_text::test_fonts::{UNLISTED_VARIABLE_FAMILY as FAMILY, unlisted_variable_font};
    FontDb::global().add_font(unlisted_variable_font().expect("the test font builds"));
    let styles = ["Regular", "Unavailable Style"];
    let (mut app, id) = editing("aa");
    for (start, style) in styles.into_iter().enumerate() {
        let font = json!({"id": id, "start": start, "end": start + 1, "font": FAMILY, "style": style, "fontAxes": {"wght": 650}});
        app.run("text.setRangeStyle", font).unwrap();
    }
    app.ui.glyphs_font = Some(("Inter".into(), "Regular".into()));
    app.ui.glyphs_panel.recent = styles.into_iter().map(|style| RecentGlyph::new("a", GlyphFont::new(FAMILY, style))).collect();
    let faces = |source: &VcGlyphs| styles.map(|style| source.face_in(FAMILY, style).expect("a face").id());

    select(&mut app, 0, 1);
    let first = source(&mut app);
    let [instance, base] = faces(&first);
    assert_ne!(instance, base, "the selected character has an instance of its own");
    select(&mut app, 1, 2);
    let second = source(&mut app);
    assert_eq!(faces(&second), [base, instance], "the instance belongs to the other style");
    assert_ne!(second.revision(), first.revision(), "the pictures are made again");
    app.ui.glyphs_panel.recent.reverse();
    assert_eq!(source(&mut app).revision(), second.revision(), "another order of the recent glyphs");
}

/// The pictures of a font with color glyphs are made again when the color settings they are shown through change. The active
/// color settings are the whole process's, so the test runs in its own.
#[test]
fn the_revision_of_a_color_font_follows_the_color_settings() {
    use vectorcraft_color::cms;
    use vectorcraft_text::test_fonts::{colr_family, colr_font};
    if !crate::testing::in_own_process("panels::glyphs::tests::the_revision_of_a_color_font_follows_the_color_settings") {
        return;
    }
    let mut app = browsing(colr_family(false), colr_font(false));
    let before = source(&mut app).in_ink(INK).revision();
    cms::set_active(&cms::ColorSettings { rgb: cms::DISPLAY_P3.into(), ..Default::default() }).unwrap();
    assert_ne!(source(&mut app).in_ink(INK).revision(), before);
}

/// The panel draws the foreground layer of a color glyph in the text color of the interface, also after the theme changes.
#[test]
fn the_panel_draws_color_glyphs_in_the_text_color_of_the_theme() {
    use vectorcraft_text::test_fonts::{colr_family, colr_font};
    let mut app = browsing(colr_family(false), colr_font(false));
    show_category(&mut app, "Latin");
    // Large enough for the strokes to have pixels that no edge softens.
    app.ui.glyphs_panel.zoom = 2.5;
    app.session.prefs.ui_brightness = "light".into();
    let mut panel = crate::tests::panel_harness::Panel::recording(app, super::show);
    for (brightness, dark_text) in [("mediumDark", false), ("light", true)] {
        panel.app().session.prefs.ui_brightness = brightness.into();
        let mut drawn = Vec::new();
        for _ in 0..4 {
            let (_, uploads) = panel.paint_at(1.0);
            drawn.extend(uploads.into_iter().filter(|(id, _)| *id != egui::TextureId::default()).map(|(_, delta)| delta.image));
        }
        let text = |p: &Color32| {
            let [r, g, b, a] = p.to_array();
            a == 255 && r.abs_diff(g) < 40 && g.abs_diff(b) < 40 && (g < 128) == dark_text
        };
        let shows = |image: &egui::ImageData| match image {
            egui::ImageData::Color(image) => shows_color(image, Color32::RED) && image.pixels.iter().any(text),
        };
        assert!(drawn.iter().any(shows), "{brightness}: the glyph is drawn again in the text color");
    }
}

fn show_category(app: &mut VectorcraftApp, category: &str) {
    app.ui.glyphs_panel.category = category.into();
}

/// The glyph ids of the text `id`, in the order of its characters.
fn glyph_ids(app: &VectorcraftApp, id: &Value) -> Vec<u32> {
    drawn_glyphs(app, id).into_iter().map(|(_, gid)| gid).collect()
}

/// The face and glyph ids of the glyphs of text `id`, in the order of its characters.
fn drawn_glyphs(app: &VectorcraftApp, id: &Value) -> Vec<(u32, u32)> {
    let NodeKind::Text(text) = &app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind else { panic!("text") };
    let mut glyphs = vectorcraft_text::layout(FontDb::global(), text).glyphs;
    glyphs.sort_by_key(|g| g.byte);
    glyphs.iter().map(|g| (g.font_id, g.gid)).collect()
}

/// The Type tool editing `text` set in the alternates test font.
fn basic_latin_of_the_alternates_font(text: &str) -> (VectorcraftApp, Value) {
    use vectorcraft_text::test_fonts::{alternates_family, alternates_font};
    FontDb::global().add_font(alternates_font(true).expect("the test font builds"));
    let (mut app, id) = editing(text);
    app.run("text.setRangeStyle", json!({"id": id, "font": alternates_family(true)})).unwrap();
    (app, id)
}

/// A story of three threaded frames in the alternates test font, the Type tool editing the first with everything selected.
fn threaded(text: &str, area: Value, frames: &[Value]) -> (VectorcraftApp, Vec<u64>) {
    use vectorcraft_text::test_fonts::{alternates_family, alternates_font};
    FontDb::global().add_font(alternates_font(true).expect("the test font builds"));
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 900, "height": 300})).unwrap();
    let first = app.run("text.create", json!({"x": 10, "y": 10, "text": text, "size": 12, "area": area})).unwrap()["id"].as_u64().unwrap();
    let mut ids = vec![first];
    for rect in frames {
        let from = *ids.last().unwrap_or(&first);
        ids.push(app.run("text.thread.add", json!({"from": from, "rect": rect})).unwrap()["id"].as_u64().unwrap());
    }
    for id in &ids {
        app.run("text.setRangeStyle", json!({"id": id, "font": alternates_family(true)})).unwrap();
    }
    app.run("select.set", json!({"ids": [first]})).unwrap();
    app.session.select_tool("type", Default::default()).unwrap();
    (app, ids)
}

/// What activating glyph `gid` of `face` would do to the selection ([`Fit::pick`], [`Fit::why`]).
fn verdict(app: &mut VectorcraftApp, face: &vectorcraft_text::FontFace, gid: u32) -> Result<Pick, String> {
    let fit = Fit::of(app);
    fit.pick(face, gid).ok_or_else(|| fit.why(face, gid))
}

/// The Kufi Murabba PIIIX Heavy (`~/Library/Fonts`), in the app's font database; `None` when it is not installed. A file that is
/// there but gives no face is a failure.
fn kufi_heavy() -> Option<std::sync::Arc<vectorcraft_text::FontFace>> {
    let path = std::path::Path::new(&std::env::var_os("HOME")?).join("Library/Fonts/KufiMurabbaPIIIX-Heavy.ttf");
    if !path.exists() {
        eprintln!("skipped: {} is not installed", path.display());
        return None;
    }
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{} exists but cannot be read: {e}", path.display()));
    FontDb::global().add_font(bytes);
    let face = FontDb::global().face("Kufi Murabba PIIIX", "Heavy").unwrap_or_else(|| panic!("{} exists but its face is missing", path.display()));
    assert_eq!((face.family.as_str(), face.style.as_str()), ("Kufi Murabba PIIIX", "Heavy"), "the installed font, not a fallback");
    Some(face)
}

fn gid_named(face: &vectorcraft_text::FontFace, name: &str) -> u32 {
    (0..face.glyph_count()).find(|g| face.glyph_name(*g).as_deref() == Some(name)).unwrap_or_else(|| panic!("{name} missing"))
}

/// The word al-Khwarizmi ending in `letter`, in Kufi Murabba PIIIX Heavy.
fn khwarizmi_in_heavy(letter: char) -> (VectorcraftApp, Value, usize) {
    let word = format!("\u{627}\u{644}\u{62E}\u{648}\u{627}\u{631}\u{632}\u{645}{letter}");
    let (mut app, id) = editing(&word);
    app.run("text.setRangeStyle", json!({"id": id, "font": "Kufi Murabba PIIIX", "style": "Heavy"})).unwrap();
    (app, id, word.len() - letter.len_utf8())
}

/// The characters of `face` a grid lists: no control or white space characters.
fn listed_chars(face: &vectorcraft_text::FontFace) -> Vec<(char, u32)> {
    face.chars().into_iter().filter(|(c, _)| !c.is_control() && !c.is_whitespace()).collect()
}

/// The command rows of the panel menu.
fn rows(app: &VectorcraftApp) -> Vec<CommandRef> {
    menu_rows(app)
        .into_iter()
        .filter_map(|row| match row {
            PanelRow::Command(command) => Some(command),
            _ => None,
        })
        .collect()
}

/// Choose the panel menu row of `form`: what a click on it runs.
fn choose(app: &mut VectorcraftApp, form: GlyphForm) {
    let row = form_ref(form);
    assert!(rows(app).contains(&row), "{form:?} missing from the menu");
    run(app, &row.id, &row.params).unwrap();
}

/// Whether the row of `form` is checked and enabled.
fn row_state(app: &VectorcraftApp, form: GlyphForm) -> (bool, bool) {
    let mut states = CommandStates::new();
    menu_states(app, &mut states);
    let state = states.get(&form_ref(form)).unwrap_or_else(|| panic!("no state for {form:?}"));
    (state.is_checked() == Some(true), state.is_enabled())
}

#[test]
fn the_selected_character_is_the_range_start_or_the_one_before_the_caret() {
    let (mut app, id) = editing("aHé");
    select(&mut app, 1, 2);
    assert_eq!(selected_char(&app), Some('H'));
    select(&mut app, 2, 2);
    assert_eq!(selected_char(&app), Some('H'));
    select(&mut app, 4, 1);
    assert_eq!(selected_char(&app), Some('H'), "a backward range starts at its lower end");
    select(&mut app, 0, 0);
    assert_eq!(selected_char(&app), None, "nothing before the caret");
    // Across runs: a style on `H` alone splits the text into three runs.
    app.run("text.setRangeStyle", json!({"id": id, "start": 1, "end": 2, "kerning": 50})).unwrap();
    select(&mut app, 1, 1);
    assert_eq!(selected_char(&app), Some('a'));
    select(&mut app, 2, 2);
    assert_eq!(selected_char(&app), Some('H'));
    select(&mut app, 2, 4);
    assert_eq!(selected_char(&app), Some('é'));
    app.session.select_tool("select", Default::default()).unwrap();
    assert_eq!(selected_char(&app), None, "only the Type tool's selection counts");
}

/// With Show East Asian Options, the panel menu lists the East Asian glyph forms; running one draws the Type tool's selected
/// characters in it, checks it, and Revert To Default Forms takes it away. A form the font has no feature for is disabled. The
/// second half needs craft-fonts' BIZ UDMincho, which has JIS 78 forms and no JIS 04 forms (skipped without it).
#[test]
fn east_asian_glyph_forms_in_the_panel_menu_set_the_selected_characters_form() {
    let (mut app, id) = editing("亜唖");
    app.session.prefs.show_east_asian_options = false;
    assert!(!rows(&app).contains(&form_ref(GlyphForm::Jis78)), "hidden without Show East Asian Options");
    app.session.prefs.show_east_asian_options = true;
    let shown = rows(&app);
    assert!(shown.contains(&form_ref(GlyphForm::Jis78)), "shown with Show East Asian Options: {shown:?}");
    const FAMILY: &str = "BIZ UDMincho";
    if FontDb::global().face(FAMILY, "Regular").is_none_or(|f| f.family != FAMILY) {
        eprintln!("skipped: built without craft-fonts (set CRAFT_FONTS_DIR to a craft-fonts checkout to run it)");
        return;
    }
    app.run("text.setRangeStyle", json!({"id": id, "font": FAMILY})).unwrap();
    let forms = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap_or(0))).unwrap().kind {
        NodeKind::Text(t) => t.runs.iter().map(|r| (r.text.clone(), r.style.glyph_form)).collect::<Vec<_>>(),
        _ => panic!("text"),
    };
    select(&mut app, 3, 6);
    choose(&mut app, GlyphForm::Jis78);
    assert_eq!(forms(&app), [("亜".to_string(), GlyphForm::Default), ("唖".to_string(), GlyphForm::Jis78)]);
    assert_eq!(row_state(&app, GlyphForm::Jis78), (true, true), "checked");
    // A selection whose first font has no JIS 83 forms, and whose second one does, takes them.
    let fallback = vectorcraft_text::FALLBACK_FAMILY;
    if FontDb::global().face(fallback, "Regular").is_some_and(|f| !f.has_substitution_feature(*b"jp83")) {
        app.run("text.setRangeStyle", json!({"id": id, "start": 0, "end": 3, "font": fallback})).unwrap();
        select(&mut app, 0, 6);
        choose(&mut app, GlyphForm::Jis83);
        assert_eq!(in_form(&forms(&app), GlyphForm::Jis83), "亜唖", "{:?}", forms(&app));
        app.run("text.setRangeStyle", json!({"id": id, "start": 0, "end": 3, "font": FAMILY})).unwrap();
        app.run("text.setRangeStyle", json!({"id": id, "glyphForm": "default"})).unwrap();
        select(&mut app, 3, 6);
        choose(&mut app, GlyphForm::Jis78);
    }
    // Choosing it again changes nothing, and the font has no JIS 04 forms: that row is disabled.
    let n = undo_len(&app);
    choose(&mut app, GlyphForm::Jis78);
    assert_eq!(row_state(&app, GlyphForm::Jis04), (false, false), "no feature for it");
    assert_eq!(undo_len(&app), n);
    assert_eq!(forms(&app)[1].1, GlyphForm::Jis78);
    choose(&mut app, GlyphForm::Default);
    assert_eq!(in_form(&forms(&app), GlyphForm::Default), "亜唖", "{:?}", forms(&app));
}

/// The characters of `runs` (text and form) drawn in `form`, in order.
fn in_form(runs: &[(String, GlyphForm)], form: GlyphForm) -> String {
    runs.iter().filter(|(_, f)| *f == form).map(|(text, _)| text.as_str()).collect()
}

/// At a caret the glyph form rows act on all the text of the object, so they are checked, and skipped as changing nothing, by
/// every character's form, not the caret's: with the caret in text of the default form and other text in JIS 78 forms, Revert To
/// Default Forms reverts that text.
#[test]
fn glyph_form_items_at_a_caret_follow_all_the_text() {
    let (mut app, id) = editing("亜唖");
    app.session.prefs.show_east_asian_options = true;
    let node = NodeId(id.as_u64().unwrap_or(0));
    let forms = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(node).unwrap().kind {
        NodeKind::Text(t) => t.runs.iter().map(|r| (r.text.clone(), r.style.glyph_form)).collect::<Vec<_>>(),
        _ => panic!("text"),
    };
    app.run("text.setRangeStyle", json!({"id": id, "start": 0, "end": 3, "glyphForm": "jis78"})).unwrap();
    select(&mut app, 6, 6);
    assert_eq!(selection_glyph_form(&app), None, "the caret's form is not every character's");
    choose(&mut app, GlyphForm::Default);
    assert_eq!(in_form(&forms(&app), GlyphForm::Default), "亜唖", "{:?}", forms(&app));
    app.run("text.setRangeStyle", json!({"id": id, "glyphForm": "jis78"})).unwrap();
    select(&mut app, 6, 6);
    assert_eq!(selection_glyph_form(&app), Some(GlyphForm::Jis78));
}

/// Choosing the form every character already has is skipped as changing nothing, unless a character has a glyph choice: a form
/// other than the default takes it away, and Revert To Default Forms keeps it.
#[test]
fn a_glyph_choice_lets_the_current_form_be_chosen_again() {
    use vectorcraft_text::test_fonts::{alternates_family, alternates_font, unencoded_glyphs};
    FontDb::global().add_font(alternates_font(false).expect("the test font builds"));
    let [u1, ..] = unencoded_glyphs().expect("unencoded glyphs");
    let (mut app, id) = editing("xay");
    app.run("text.setRangeStyle", json!({"id": id, "font": alternates_family(false), "glyphForm": "jis78"})).unwrap();
    select(&mut app, 3, 3);
    assert!(!glyph_form_changes(&app, GlyphForm::Jis78), "every character has it");
    assert!(glyph_form_changes(&app, GlyphForm::Default));
    app.run("text.setGlyphAlternate", json!({"id": id, "start": 1, "gid": u1})).unwrap();
    select(&mut app, 3, 3);
    assert!(glyph_form_changes(&app, GlyphForm::Jis78), "it takes away the glyph choice");
    app.run("text.setRangeStyle", json!({"id": id, "glyphForm": "default"})).unwrap();
    select(&mut app, 3, 3);
    assert!(!glyph_form_changes(&app, GlyphForm::Default), "Revert To Default Forms keeps the glyph choice");
}

/// Show › Alternates for Selection lists the selected character's alternates from the font of its text, whatever font the panel
/// browses; a pick draws the character with one. A character without alternates lists nothing, and Show stays on the alternates.
#[test]
fn alternates_for_current_selection_lists_and_replaces_the_selected_character() {
    use vectorcraft_text::test_fonts::unencoded_glyphs;
    let [u1, ..] = unencoded_glyphs().expect("unencoded glyphs");
    let (mut app, id) = basic_latin_of_the_alternates_font("xay");
    select(&mut app, 2, 2);
    let entire = listed(&mut app, "Entire Font").len();
    show_category(&mut app, "Alternates for Selection");
    let list = listed(&mut app, "Alternates for Selection");
    assert_eq!(list.len(), 7, "a, its six alternates and nothing else (the whole font lists {entire})");
    assert_eq!(marked_cell(&mut app), list.first().copied(), "the default glyph is the one drawn");
    app.run("text.setRangeStyle", json!({"id": id, "start": 1, "end": 2, "allCaps": true})).unwrap();
    assert_eq!(marked_cell(&mut app), None, "All Caps draws a different glyph, so no alternate of a is marked");
    app.run("text.setRangeStyle", json!({"id": id, "start": 1, "end": 2, "allCaps": false})).unwrap();
    assert_eq!(marked_cell(&mut app), list.first().copied());

    // The panel's own font does not change what is listed.
    app.ui.glyphs_font = Some(("Source Serif 4".into(), "Regular".into()));
    assert_eq!(listed(&mut app, "Alternates for Selection").len(), 7);
    app.ui.glyphs_font = Some(("Unavailable Panel Font".into(), "Regular".into()));
    assert_eq!(listed(&mut app, "Alternates for Selection").len(), 7, "the selected text's face still supplies alternates");
    app.ui.glyphs_font = None;

    // A double-click on the second cell draws the a with that glyph, as one undo step.
    let undo = undo_len(&app);
    activate(&mut app, list[1]);
    assert_eq!(undo_len(&app), undo + 1, "status: {}", app.ui.status);
    assert_eq!(plain_of(&app, id.as_u64().unwrap()), "xay");
    assert_eq!(glyph_ids(&app, &id)[1], u1, "the a is drawn with the chosen glyph");
    assert_eq!(marked_cell(&mut app), Some(list[1]), "the chosen glyph is marked");

    select(&mut app, 1, 1);
    assert!(listed(&mut app, "Alternates for Selection").is_empty(), "x has no alternates");
    assert_eq!(app.ui.glyphs_panel.category, "Alternates for Selection", "Show stays on the alternates");
    app.run("text.setRangeStyle", json!({"id": id, "font": "No Such Font Family"})).unwrap();
    select(&mut app, 2, 2);
    assert!(listed(&mut app, "Alternates for Selection").is_empty(), "the selected character's font is not available");
    app.session.select_tool("select", Default::default()).unwrap();
    assert!(listed(&mut app, "Alternates for Selection").is_empty(), "no Type tool selection");

    // Back to Entire Font: the font's characters again.
    show_category(&mut app, "Entire Font");
    assert!(listed(&mut app, "Entire Font").len() > 7);
}

/// A ligature a feature makes of the selected character and the next one is listed after the character's own glyph: a double-click
/// draws both with it as one undo step, and one on the separate glyph takes it apart. A contextual form is listed the same way.
#[test]
fn a_double_click_makes_a_ligature_and_takes_it_apart() {
    use vectorcraft_text::test_fonts::{SUBSTITUTIONS_IN_TEXT_FAMILY, substitutions_in_text_font};
    FontDb::global().add_font(substitutions_in_text_font().expect("the test font builds"));
    let face = FontDb::global().face(SUBSTITUTIONS_IN_TEXT_FAMILY, "Regular").expect("the test face");
    let cell = |c| GlyphCell::Glyph(face.glyph_for(c));
    let g = |c| face.glyph_for(c);
    let (mut app, id) = editing("fiab");
    app.run("text.setRangeStyle", json!({"id": id, "font": SUBSTITUTIONS_IN_TEXT_FAMILY})).unwrap();
    show_category(&mut app, "Alternates for Selection");
    let drawn = glyph_ids(&app, &id);
    assert_eq!(drawn, [g('f'), g('i'), g('C'), g('b')]);

    select(&mut app, 0, 1);
    assert_eq!(listed(&mut app, "Alternates for Selection"), [cell('f'), cell('W')]);
    let undo = undo_len(&app);
    let start = app.session.journal.len();
    activate(&mut app, cell('W'));
    assert_eq!(undo_len(&app), undo + 1, "one undo step; status: {}", app.ui.status);
    let journal = app.session.journal.since(start);
    assert_eq!(journal[0].0, "text.setRangeStyle");
    assert_eq!(journal[0].1["typeSelection"], true);
    assert_eq!(journal[0].1["glyphSpan"], json!([0, 1]));
    assert_eq!(glyph_ids(&app, &id), [g('W'), g('C'), g('b')], "one glyph for the f and the i");
    assert_eq!(plain_of(&app, id.as_u64().unwrap()), "fiab", "the text keeps its characters");
    assert_eq!(listed(&mut app, "Alternates for Selection"), [cell('W'), cell('f')], "the ligature, then the f by itself");
    assert_eq!(marked_cell(&mut app), Some(cell('W')));
    activate(&mut app, cell('f'));
    assert_eq!(undo_len(&app), undo + 2);
    assert_eq!(glyph_ids(&app, &id), drawn, "the letters apart again");

    // The a before b is drawn with its contextual form; the plain a turns that off for it alone.
    select(&mut app, 2, 3);
    assert_eq!(listed(&mut app, "Alternates for Selection"), [cell('C'), cell('a')]);
    let start = app.session.journal.len();
    activate(&mut app, cell('a'));
    assert_eq!(glyph_ids(&app, &id), [g('f'), g('i'), g('a'), g('b')], "status: {}", app.ui.status);
    assert_eq!(app.session.journal.since(start)[0].1.get("glyphSpan"), None);
}

/// The ligature of a stylistic set comes apart from its second character too, on both characters, in one undo step.
#[test]
fn a_stylistic_sets_ligature_comes_apart_from_its_last_character() {
    use vectorcraft_text::test_fonts::{SUBSTITUTIONS_IN_TEXT_FAMILY, substitutions_in_text_font};
    FontDb::global().add_font(substitutions_in_text_font().expect("the test font builds"));
    let face = FontDb::global().face(SUBSTITUTIONS_IN_TEXT_FAMILY, "Regular").expect("the test face");
    let (d, i, joined) = (face.glyph_for('d'), face.glyph_for('i'), face.glyph_for('U'));
    let (mut app, id) = editing("di");
    app.run("text.setRangeStyle", json!({"id": id, "font": SUBSTITUTIONS_IN_TEXT_FAMILY, "features": ["ss04"]})).unwrap();
    show_category(&mut app, "Alternates for Selection");
    assert_eq!(glyph_ids(&app, &id), [joined]);
    select(&mut app, 1, 2);
    assert_eq!(listed(&mut app, "Alternates for Selection"), [GlyphCell::Glyph(i)]);
    let undo = undo_len(&app);
    let start = app.session.journal.len();
    activate(&mut app, GlyphCell::Glyph(i));
    assert_eq!(undo_len(&app), undo + 1, "one undo step; status: {}", app.ui.status);
    assert_eq!(app.session.journal.since(start)[0].1["glyphSpan"], json!([1, 0]));
    assert_eq!(glyph_ids(&app, &id), [d, i]);
    let NodeKind::Text(text) = &app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind else { panic!("text") };
    assert_eq!(text.runs.iter().map(|r| r.style.features.len()).sum::<usize>(), 0, "the set is off on both characters");
}

/// The ligature that is drawn already stays as it is, with no undo step: the other stylistic set of its characters, which the
/// change that draws the ligature turns off, stays on. From the Alternates list, from Entire Font and from a cell's pop-up alike.
#[test]
fn a_ligature_that_is_drawn_already_is_left_as_it_is() {
    use vectorcraft_text::test_fonts::{SUBSTITUTIONS_IN_TEXT_FAMILY, substitutions_in_text_font};
    FontDb::global().add_font(substitutions_in_text_font().expect("the test font builds"));
    let face = FontDb::global().face(SUBSTITUTIONS_IN_TEXT_FAMILY, "Regular").expect("the test face");
    let (d, joined) = (face.glyph_for('d'), face.glyph_for('U'));
    let (mut app, id) = editing("di");
    app.run("text.setRangeStyle", json!({"id": id, "font": SUBSTITUTIONS_IN_TEXT_FAMILY, "features": ["ss03", "ss04"]})).unwrap();
    let features = |app: &VectorcraftApp| {
        let NodeKind::Text(text) = &app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind else { panic!("text") };
        text.runs.iter().map(|r| (r.text.clone(), r.style.features.clone())).collect::<Vec<_>>()
    };
    let both = [("di".to_string(), vec!["ss03".to_string(), "ss04".to_string()])];
    assert_eq!(features(&app), both);
    assert_eq!(glyph_ids(&app, &id), [joined]);
    show_category(&mut app, "Alternates for Selection");
    select(&mut app, 0, 1);
    assert_eq!(listed(&mut app, "Alternates for Selection"), [GlyphCell::Glyph(d), GlyphCell::Glyph(joined)]);
    let Ok(Pick::Change(change)) = verdict(&mut app, &face, joined) else { panic!("the ligature is drawn by a feature change") };
    assert_eq!(change.changes, ["-ss03", "ss04"]);

    let undo = undo_len(&app);
    for (category, popup) in [("Alternates for Selection", false), ("Entire Font", false), ("Entire Font", true)] {
        show_category(&mut app, category);
        if popup {
            pick(&mut app, GlyphCell::Char('d'), GlyphCell::Glyph(joined));
        } else {
            activate(&mut app, GlyphCell::Glyph(joined));
        }
        assert_eq!(undo_len(&app), undo, "{category}, pop-up {popup}: no undo step; status: {}", app.ui.status);
        assert_eq!(features(&app), both, "{category}, pop-up {popup}");
    }
}

/// The default glyph that is drawn already stays as it is as well, a ligature (`cb` in `liga`, which is on by default)
/// too: the stylistic set of the character, which draws no other glyph there, stays on.
#[test]
fn a_default_glyph_that_is_drawn_already_is_left_as_it_is() {
    use vectorcraft_text::test_fonts::{SUBSTITUTIONS_IN_TEXT_FAMILY, substitutions_in_text_font};
    FontDb::global().add_font(substitutions_in_text_font().expect("the test font builds"));
    let face = FontDb::global().face(SUBSTITUTIONS_IN_TEXT_FAMILY, "Regular").expect("the test face");
    let joined = face.glyph_for('V');
    let (mut app, id) = editing("cb");
    app.run("text.setRangeStyle", json!({"id": id, "font": SUBSTITUTIONS_IN_TEXT_FAMILY, "features": ["ss03"]})).unwrap();
    let features = |app: &VectorcraftApp| {
        let NodeKind::Text(text) = &app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind else { panic!("text") };
        text.runs.iter().map(|r| (r.text.clone(), r.style.features.clone())).collect::<Vec<_>>()
    };
    let set = [("cb".to_string(), vec!["ss03".to_string()])];
    assert_eq!((glyph_ids(&app, &id), features(&app)), (vec![joined], set.to_vec()));
    show_category(&mut app, "Alternates for Selection");
    select(&mut app, 0, 1);
    assert_eq!(listed(&mut app, "Alternates for Selection"), [GlyphCell::Glyph(joined), GlyphCell::Glyph(face.glyph_for('c'))]);

    let undo = undo_len(&app);
    for (category, popup) in [("Alternates for Selection", false), ("Entire Font", false), ("Entire Font", true)] {
        show_category(&mut app, category);
        if popup {
            pick(&mut app, GlyphCell::Char('c'), GlyphCell::Glyph(joined));
        } else {
            activate(&mut app, GlyphCell::Glyph(joined));
        }
        assert_eq!(undo_len(&app), undo, "{category}, pop-up {popup}: no undo step; status: {}", app.ui.status);
        assert_eq!(features(&app), set, "{category}, pop-up {popup}");
    }
}

/// The alternates and the glyph drawn are found once per document revision: a change that does not count as an edit leaves what
/// was found as it was, and the next revision finds them again.
#[test]
fn alternates_are_found_once_per_revision() {
    use vectorcraft_text::test_fonts::{alternates_family, unencoded_glyphs};
    let [u1, ..] = unencoded_glyphs().expect("unencoded glyphs");
    let (mut app, id) = basic_latin_of_the_alternates_font("xay");
    select(&mut app, 2, 2);
    show_category(&mut app, "Alternates for Selection");
    let key = |app: &mut VectorcraftApp| {
        listed(app, "Alternates for Selection");
        // PLAN: assumed `FoundKey: Clone + PartialEq + Debug`.
        app.canvas.glyphs_found.as_ref().map(|(k, _)| *k).expect("the alternates were found")
    };
    let first = key(&mut app);
    let first_found = app.canvas.glyphs_found.as_ref().and_then(|(_, found)| found.clone()).expect("the selected character has alternates");
    let read = alternates_found(&mut app, first.2, first.3, first.4).expect("the cached alternates are available");
    assert!(std::sync::Arc::ptr_eq(&first_found, &read), "readers share the cached alternates without copying them");
    assert_eq!(marked_cell(&mut app), listed(&mut app, "Alternates for Selection").first().copied(), "the default glyph is drawn");
    let face = FontDb::global().face(alternates_family(true), "Regular").expect("the test face");
    let node = NodeId(id.as_u64().unwrap());
    let state = app.session.active_mut().unwrap();
    let Some(NodeKind::Text(text)) = std::sync::Arc::make_mut(&mut state.doc).node_mut(node).map(|n| &mut n.kind) else { panic!("text") };
    vectorcraft_text::edit::style_range(&mut text.runs, 1, 2, |st| st.glyph_alternate = Some(face.choice('a', u1)));
    assert_eq!(key(&mut app), first, "the same revision keeps what was found");
    app.session.active_mut().unwrap().revision += 1;
    assert_ne!(key(&mut app), first, "the next revision finds the chosen glyph");
    let after = app.canvas.glyphs_found.as_ref().and_then(|(_, found)| found.as_ref()).expect("the refreshed alternates");
    assert!(!std::sync::Arc::ptr_eq(&first_found, after), "the next revision replaces the cached allocation");
}

/// A font whose `aalt` does not list the default glyph (here no `aalt` at all) still lists it, first, so a chosen alternate can
/// be put back.
#[test]
fn the_default_glyph_is_listed_when_the_font_leaves_it_out() {
    use vectorcraft_text::test_fonts::{alternates_family, alternates_font, unencoded_glyphs};
    FontDb::global().add_font(alternates_font(false).expect("the test font builds"));
    let [u1, ..] = unencoded_glyphs().expect("unencoded glyphs");
    let (mut app, id) = editing("xay");
    app.run("text.setRangeStyle", json!({"id": id, "font": alternates_family(false)})).unwrap();
    select(&mut app, 2, 2);
    show_category(&mut app, "Alternates for Selection");
    let list = listed(&mut app, "Alternates for Selection");
    assert_eq!(list.len(), 7, "the default glyph and the six alternates");
    assert_eq!(marked_cell(&mut app), list.first().copied(), "the default glyph is first and drawn");
    let face = FontDb::global().face(alternates_family(false), "Regular").expect("the test face");
    assert_eq!(cell_info(&mut app, list[0]).gid, Some(face.glyph_for('a')), "describe names the default glyph");
    app.run("text.setGlyphAlternate", json!({"id": id, "start": 1, "gid": u1})).unwrap();
    let list = listed(&mut app, "Alternates for Selection");
    assert_eq!(list.len(), 7);
    assert_eq!(marked_cell(&mut app), Some(list[5]), "the chosen glyph, after b, u2, u4 and u3");
}

/// For the selected medial letter of an Arabic word the panel lists that form's alternates, and activating one applies the
/// feature that draws it to that letter alone, as one undo step: the word keeps its joining forms and the text its characters;
/// undo takes it back.
#[test]
fn a_double_click_applies_a_feature_value_to_one_letter_of_a_joined_word() {
    use vectorcraft_text::test_fonts::{JOINING_ALTERNATES_FAMILY, joining_alternates_font, source_sans_gid};
    FontDb::global().add_font(joining_alternates_font().expect("the test font builds"));
    let g = |c| u32::from(source_sans_gid(c).expect("a glyph"));
    let (mut app, id) = editing("\u{628}\u{62A}\u{646}");
    app.run("text.setRangeStyle", json!({"id": id, "font": JOINING_ALTERNATES_FAMILY})).unwrap();
    assert_eq!(glyph_ids(&app, &id), [g('B'), g('u'), g('M')]);
    select(&mut app, 2, 4);
    show_category(&mut app, "Alternates for Selection");
    let list = listed(&mut app, "Alternates for Selection");
    assert_eq!(list.len(), 4, "the medial teh and its three alternates, not the isolated form's");
    assert_eq!(marked_cell(&mut app), list.first().copied(), "the form the letter has is first and drawn");
    let undo = undo_len(&app);
    activate(&mut app, list[2]);
    assert_eq!(undo_len(&app), undo + 1, "one undo step; status: {}", app.ui.status);
    let NodeKind::Text(text) = &app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind else { panic!("text") };
    assert_eq!(text.plain_text(), "\u{628}\u{62A}\u{646}", "the text keeps its characters");
    let features: Vec<(String, Vec<String>)> = text.runs.iter().map(|r| (r.text.clone(), r.style.features.clone())).collect();
    assert_eq!(
        features,
        [("\u{628}".to_string(), vec![]), ("\u{62A}".to_string(), vec!["salt=2".to_string()]), ("\u{646}".to_string(), vec![])],
        "the feature is on exactly that letter"
    );
    assert!(text.runs.iter().all(|r| r.style.glyph_alternate.is_none()));
    assert_eq!(glyph_ids(&app, &id), [g('B'), g('x'), g('M')], "the neighbours keep their initial and final forms");
    assert_eq!(marked_cell(&mut app), Some(list[2]), "the applied variant is the one drawn");
    // The default glyph takes the feature off again, and undo takes each step back.
    activate(&mut app, list[0]);
    assert_eq!(glyph_ids(&app, &id), [g('B'), g('u'), g('M')]);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(glyph_ids(&app, &id), [g('B'), g('x'), g('M')]);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(glyph_ids(&app, &id), [g('B'), g('u'), g('M')]);
    let NodeKind::Text(text) = &app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind else { panic!("text") };
    assert!(!text.runs.is_empty());
    assert!(text.runs.iter().all(|r| r.style.features.is_empty()), "undo restores the features");
}

/// A variant no feature draws is still enabled: it replaces the glyph (`text.setGlyphAlternate`).
#[test]
fn a_variant_no_feature_draws_replaces_the_glyph() {
    use vectorcraft_text::test_fonts::alternates_family;
    let (mut app, id) = basic_latin_of_the_alternates_font("xay");
    select(&mut app, 2, 2);
    show_category(&mut app, "Alternates for Selection");
    let list = listed(&mut app, "Alternates for Selection");
    let face = FontDb::global().face(alternates_family(true), "Regular").expect("the test face");
    // The last cell is cv01's glyph c, which the style has no tag for.
    activate(&mut app, list[list.len() - 1]);
    assert_eq!(glyph_ids(&app, &id)[1], face.glyph_for('c'));
    let NodeKind::Text(text) = &app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind else { panic!("text") };
    assert!(text.runs.iter().any(|r| r.style.glyph_alternate.is_some()));
    // A feature variant afterwards takes the choice away in the same step.
    let undo = undo_len(&app);
    activate(&mut app, list[2]);
    assert_eq!(undo_len(&app), undo + 1);
    let NodeKind::Text(text) = &app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind else { panic!("text") };
    assert!(text.runs.iter().all(|r| r.style.glyph_alternate.is_none()), "the choice is gone");
}

/// A positional alternate without a supported feature still goes through the engine's glyph choice validation, even though the
/// isolated character has different alternates.
#[test]
fn a_positional_variant_no_feature_draws_replaces_the_glyph() {
    use vectorcraft_text::test_fonts::{JOINING_ALTERNATES_FAMILY, joining_alternates_font, source_sans_gid};
    FontDb::global().add_font(joining_alternates_font().expect("the test font builds"));
    let face = FontDb::global().face(JOINING_ALTERNATES_FAMILY, "Regular").expect("the test face");
    let gid = u32::from(source_sans_gid('d').expect("a glyph"));
    assert!(face.alternates('\u{646}').is_empty(), "the isolated noon has no alternates");
    assert!(!face.is_unlisted_alternate('\u{646}', gid), "cv01 reaches the glyph");
    for view in ["Alternates for Selection", "Entire Font"] {
        let (mut app, id) = editing("\u{628}\u{646}\u{62A}");
        app.run("text.setRangeStyle", json!({"id": id, "font": JOINING_ALTERNATES_FAMILY})).unwrap();
        let plain = glyph_ids(&app, &id);
        select(&mut app, 2, 4);
        show_category(&mut app, view);
        let cell = if view == "Entire Font" {
            GlyphCell::Glyph(gid)
        } else {
            let list = listed(&mut app, view);
            assert_eq!(list.len(), 2, "the medial noon and its cv01 alternate");
            list[1]
        };
        let undo = undo_len(&app);
        activate(&mut app, cell);
        assert_eq!(undo_len(&app), undo + 1, "{view}: {}", app.ui.status);
        assert_eq!(glyph_ids(&app, &id)[1], gid, "{view}");
        assert_eq!(plain_of(&app, id.as_u64().unwrap()), "\u{628}\u{646}\u{62A}", "the characters stay unchanged");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(glyph_ids(&app, &id), plain, "{view}: undo restores the word");
    }
}

/// A cell whose glyph has alternates has a popup of the glyph and its alternates in the font's order, and picking an alternate
/// inserts the character at the caret drawn with it, as one undo step.
#[test]
fn a_cells_corner_triangle_opens_its_alternates_and_a_pick_inserts_one() {
    use vectorcraft_text::test_fonts::{alternates_family, unencoded_glyphs};
    let [u1, u2, ..] = unencoded_glyphs().expect("unencoded glyphs");
    let (mut app, id) = basic_latin_of_the_alternates_font("xy");
    let face = FontDb::global().face(alternates_family(true), "Regular").expect("the test face");
    let a = face.glyph_for('a');
    assert!(face.has_alternates(a));
    let cell = GlyphCell::Char('a');
    assert!(cell_info(&mut app, cell).has_alternates, "the cell has the corner action");
    assert!(!cell_info(&mut app, GlyphCell::Char('x')).has_alternates);
    select(&mut app, 1, 1);
    let popup = popup_of(&mut app, cell);
    assert_eq!(popup.len(), 7, "a and its six alternates");
    let plain = glyph_ids(&app, &id);
    let undo = undo_len(&app);
    // a, u1, b, u2: the fourth cell is ss01's u2.
    pick(&mut app, cell, popup[3]);
    assert_eq!(plain_of(&app, id.as_u64().unwrap()), "xay", "status: {}", app.ui.status);
    assert_eq!(glyph_ids(&app, &id), [plain[0], u2, plain[1]], "the inserted a is drawn with the pick");
    assert_eq!(undo_len(&app), undo + 1, "one undo step");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(glyph_ids(&app, &id), plain, "undo takes the character back out");
    // The cell's own glyph inserts the plain character, as an activation does.
    select(&mut app, 1, 1);
    pick(&mut app, cell, popup[0]);
    assert_eq!(glyph_ids(&app, &id), [plain[0], a, plain[1]]);
    // An alternate with no feature that draws it here (u1 is listed by aalt) still goes on.
    select(&mut app, 2, 2);
    pick(&mut app, cell, popup[1]);
    assert_eq!(glyph_ids(&app, &id), [plain[0], a, u1, plain[1]], "status: {}", app.ui.status);
}

/// The text object `id`.
fn text_object<'a>(app: &'a VectorcraftApp, id: &Value) -> &'a vectorcraft_doc::TextObject {
    match &app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind {
        NodeKind::Text(text) => text,
        _ => panic!("text"),
    }
}

/// The face and glyph ids of the character at `byte` of text `id`.
fn drawn_at(app: &VectorcraftApp, id: &Value, byte: usize) -> Option<(u32, u32)> {
    vectorcraft_text::glyph_drawn_at(FontDb::global(), text_object(app, id), byte).map(|(font, gid, _)| (font, gid))
}

/// The variable test font's default instance, with the glyph of its `l` and the alternate `l.a`.
fn variable_l() -> (Arc<FontFace>, u32, u32) {
    use vectorcraft_text::test_fonts::{VARIABLE_FAMILY, variable_font};
    FontDb::global().add_font(variable_font().expect("the test font builds"));
    let base = FontDb::global().face(VARIABLE_FAMILY, "Regular").expect("the test face");
    let (plain, alternate) = (base.glyph_for('l'), gid_named(&base, "l.a"));
    assert_ne!(plain, alternate);
    (base, plain, alternate)
}

/// Before the first character, after a character and in empty text, the panel shows the instance of a variable font that the
/// text has, and an alternate from a cell's pop-up goes in with the axes of the text, as one undo step. So does one from the
/// pop-up of a recent glyph of that font while the panel shows another font.
#[test]
fn a_pick_at_the_caret_keeps_the_variable_axes_of_the_text() {
    use vectorcraft_text::test_fonts::VARIABLE_FAMILY as FAMILY;
    let (base, plain, alternate) = variable_l();
    let (cell, picked) = (GlyphCell::Char('l'), GlyphCell::Glyph(alternate));
    for (text, caret) in [("nn", 0), ("nn", 1), ("", 0)] {
        for recent in [false, true] {
            let case = format!("{text:?} at {caret}, a recent glyph: {recent}");
            let (mut app, id) = editing("nn");
            app.run("text.setRangeStyle", json!({"id": id, "font": FAMILY, "fontAxes": {"wght": 700}})).unwrap();
            if text.is_empty() {
                app.run("text.editRange", json!({"id": id, "start": 0, "end": 2, "insert": ""})).unwrap();
            }
            select(&mut app, caret, caret);
            let node = NodeId(id.as_u64().unwrap());
            assert_eq!(crate::panels::character::text_editing(&app), Some((node, caret, caret)), "{case}");
            assert_eq!(text_object(&app, &id).plain_text(), text, "{case}");
            let instance = FontDb::global().style_face(&text_object(&app, &id).runs[0].style).expect("the variable instance").id();
            assert_ne!(instance, base.id(), "{case}: the text has an instance of its own");

            if recent {
                app.ui.glyphs_font = Some(("Inter".into(), "Regular".into()));
                app.ui.glyphs_panel.recent = vec![recent_of("l", FAMILY)];
            }
            let shown = source(&mut app);
            assert_eq!(shown.face_in(FAMILY, "Regular").map(|face| face.id()), Some(instance), "{case}: the face of the cells");
            let popup = shown.alternates(FAMILY, "Regular", cell);
            assert_eq!(popup.first(), Some(&GlyphCell::Glyph(plain)), "{case}");
            assert!(popup.contains(&picked), "{case}: {popup:?}");

            let undo = undo_len(&app);
            let font = recent.then(|| GlyphFont::new(FAMILY, "Regular"));
            pick_alternate(&mut app, cell, picked, font.as_ref());
            let mut with_l = text.to_string();
            with_l.insert(caret, 'l');
            assert_eq!(text_object(&app, &id).plain_text(), with_l, "{case}: {}", app.ui.status);
            assert_eq!(drawn_at(&app, &id, caret), Some((instance, alternate)), "{case}");
            let axes: Vec<_> = text_object(&app, &id).runs.iter().map(|run| run.style.font_axes.get("wght").copied()).collect();
            assert_eq!(axes, vec![Some(700.0); axes.len()], "{case}: every run keeps the axes");
            assert_eq!(undo_len(&app), undo + 1, "{case}: one undo step");
            app.run("edit.undo", json!({})).unwrap();
            assert_eq!(text_object(&app, &id).plain_text(), text, "{case}: undo takes the character back out");
        }
    }
}

/// At the start of a paragraph, typed text takes the font and the axes of that paragraph's style. The panel shows that instance
/// of the font and a pick goes in with it, also over the paragraph's first character. Where the paragraph is in another font
/// than the one the panel shows, the status names that font and nothing changes.
#[test]
fn a_pick_at_the_start_of_a_paragraph_follows_its_paragraph_style() {
    use vectorcraft_text::test_fonts::VARIABLE_FAMILY as FAMILY;
    let (base, _, alternate) = variable_l();
    let (cell, picked) = (GlyphCell::Char('l'), GlyphCell::Glyph(alternate));
    let heavy = json!({"font_family": FAMILY, "font_style": "Regular", "fontAxes": {"wght": 700}});
    let other = json!({"font_family": "Inter", "font_style": "Regular"});
    for (second, end, goes_in) in [(&heavy, 2, true), (&heavy, 3, true), (&other, 2, false)] {
        let case = format!("{second}, 2..{end}");
        let (mut app, id) = editing("n\nn");
        let light = json!({"font_family": FAMILY, "font_style": "Regular"});
        for (name, attrs, start, end) in [("First", &light, 0, 1), ("Second", second, 2, 3)] {
            app.run("paraStyle.new", json!({"name": name, "attrs": {}, "charAttrs": attrs})).unwrap();
            app.run("paraStyle.apply", json!({"name": name, "id": id, "start": start, "end": end})).unwrap();
        }
        let face_at = |app: &VectorcraftApp, byte: usize| {
            let style = style_at(text_object(app, &id), byte).expect("a style");
            FontDb::global().style_face(style).expect("a face").id()
        };
        let own = face_at(&app, 2);
        assert_eq!(face_at(&app, 0), base.id(), "{case}: the first paragraph has the default instance");
        assert_ne!(own, base.id(), "{case}: the second paragraph has another face");
        select(&mut app, 2, end);
        app.ui.glyphs_font = Some((FAMILY.into(), "Regular".into()));
        let shown = source(&mut app).face_in(FAMILY, "Regular").map(|face| face.id());
        assert_eq!(shown, Some(if goes_in { own } else { base.id() }), "{case}: the face of the cells");

        let undo = undo_len(&app);
        pick(&mut app, cell, picked);
        if goes_in {
            let expected = if end == 2 { "n\nln" } else { "n\nl" };
            assert_eq!(text_object(&app, &id).plain_text(), expected, "{case}: {}", app.ui.status);
            assert_eq!(drawn_at(&app, &id, 2), Some((own, alternate)), "{case}");
            assert_eq!(undo_len(&app), undo + 1, "{case}: one undo step");
        } else {
            assert_eq!(text_object(&app, &id).plain_text(), "n\nn", "{case}");
            assert_eq!(undo_len(&app), undo, "{case}: no undo step");
            assert!(app.ui.status.ends_with("(Inter Regular)."), "{case}: {}", app.ui.status);
        }
    }
}

/// At the start of a paragraph whose style asks for a style that the variable font does not have, a recent glyph of that font
/// is inserted in the instance its cell shows, and the paragraph's axes stay.
#[test]
fn a_recent_glyph_keeps_the_axes_of_a_paragraph_in_an_unavailable_style() {
    use vectorcraft_text::test_fonts::VARIABLE_FAMILY as FAMILY;
    let (base, plain, _) = variable_l();
    let (mut app, id) = editing("n\nn");
    let first = json!({"font_family": "Inter", "font_style": "Regular"});
    let second = json!({"font_family": FAMILY, "font_style": "Missing", "fontAxes": {"wght": 700}});
    for (name, attrs, start, end) in [("First", &first, 0, 1), ("Second", &second, 2, 3)] {
        app.run("paraStyle.new", json!({"name": name, "attrs": {}, "charAttrs": attrs})).unwrap();
        app.run("paraStyle.apply", json!({"name": name, "id": id, "start": start, "end": end})).unwrap();
    }
    select(&mut app, 2, 2);
    let font = GlyphFont::new(FAMILY, "Missing");
    app.ui.glyphs_panel.recent = vec![RecentGlyph::new("l", font.clone())];
    let shown = source(&mut app).face_in(FAMILY, "Missing").expect("a face").id();
    assert_ne!(shown, base.id(), "the axes of the paragraph");
    super::activate(&mut app, GlyphCell::Char('l'), Some(&font));
    assert_eq!(text_object(&app, &id).plain_text(), "n\nln", "status: {}", app.ui.status);
    assert_eq!(drawn_at(&app, &id, 2), Some((shown, plain)));
    let style = style_at(text_object(&app, &id), 2).expect("a style");
    assert_eq!((style.font_style.as_str(), style.font_axes.get("wght").copied()), ("Missing", Some(700.0)));
}

/// With a type object selected and no caret, the panel shows the instance of a variable font that the end of the object has,
/// which a double-click adds to the text, also when the object starts in another instance, or when the panel shows a style that the
/// font does not have and draws the closest one.
#[test]
fn the_panel_shows_the_variable_axes_at_the_end_of_a_selected_type_object() {
    use vectorcraft_text::test_fonts::VARIABLE_FAMILY as FAMILY;
    let (base, plain, _) = variable_l();
    for (heavy_from, first_style) in [(0, "Regular"), (1, "Regular"), (1, "Missing")] {
        let case = format!("heavy from {heavy_from}, first in {first_style}");
        let (mut app, id) = editing("nn");
        app.run("text.setRangeStyle", json!({"id": id, "font": FAMILY, "style": "Regular"})).unwrap();
        app.run("text.setRangeStyle", json!({"id": id, "start": heavy_from, "end": 2, "fontAxes": {"wght": 700}})).unwrap();
        app.session.select_tool("select", Default::default()).unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        assert_eq!(crate::panels::character::text_editing(&app), None);
        app.ui.glyphs_font = Some((FAMILY.into(), first_style.into()));
        let shown = source(&mut app).face_in(FAMILY, first_style).expect("a face").id();
        assert_ne!(shown, base.id(), "{case}: the axes at the end of the text");
        activate(&mut app, GlyphCell::Char('l'));
        assert_eq!(text_object(&app, &id).plain_text(), "nnl", "{case}: {}", app.ui.status);
        assert_eq!(drawn_at(&app, &id, 2), Some((shown, plain)), "{case}");
    }
}

/// With the Type tool's selection exactly the cell's character, a pick draws that character with the glyph and keeps the text;
/// picking the glyph it already has adds no undo step. Without the Type tool, and with text in another font, the status says
/// why and nothing changes.
#[test]
fn a_pick_replaces_the_selected_character_and_says_why_when_it_cannot() {
    use vectorcraft_text::test_fonts::{alternates_family, unencoded_glyphs};
    let [_, u2, ..] = unencoded_glyphs().expect("unencoded glyphs");
    let (mut app, id) = basic_latin_of_the_alternates_font("xay");
    let cell = GlyphCell::Char('a');
    let plain = glyph_ids(&app, &id);
    select(&mut app, 1, 2);
    let undo = undo_len(&app);
    let popup = popup_of(&mut app, cell);
    pick(&mut app, cell, popup[3]);
    assert_eq!(plain_of(&app, id.as_u64().unwrap()), "xay", "the selected a stays: status {}", app.ui.status);
    assert_eq!(glyph_ids(&app, &id), [plain[0], u2, plain[2]]);
    assert_eq!(undo_len(&app), undo + 1);
    select(&mut app, 1, 2);
    pick(&mut app, cell, popup[3]);
    assert_eq!(undo_len(&app), undo + 1, "the glyph it already has changes nothing");
    assert_eq!(glyph_ids(&app, &id), [plain[0], u2, plain[2]]);

    // Text set in another font than the one the panel browses.
    app.ui.glyphs_font = Some((alternates_family(true).to_string(), "Regular".to_string()));
    app.run("text.setRangeStyle", json!({"id": id, "font": vectorcraft_text::FALLBACK_FAMILY})).unwrap();
    select(&mut app, 3, 3);
    let undo = undo_len(&app);
    let before = glyph_ids(&app, &id);
    let popup = popup_of(&mut app, cell);
    pick(&mut app, cell, popup[3]);
    assert_eq!(glyph_ids(&app, &id), before);
    assert_eq!(undo_len(&app), undo);
    assert!(app.ui.status.contains("not of the font the selected text is set in"), "{}", app.ui.status);

    // No Type tool caret.
    app.session.select_tool("select", Default::default()).unwrap();
    app.ui.status.clear();
    pick(&mut app, cell, popup[3]);
    assert_eq!(glyph_ids(&app, &id), before);
    assert_eq!(undo_len(&app), undo);
    assert_eq!(app.ui.status, "Select text or click into text with the Type tool to insert glyphs");
}

/// A pick the inserted character cannot be drawn with (All Caps keeps a glyph choice from being drawn) takes the character back
/// out and keeps the status that says why: on its own, and inside an undo group that is already open, which stays open with its
/// earlier edit and takes a pick that can be drawn in place of the selection.
#[test]
fn a_pick_that_cannot_be_drawn_leaves_the_text_as_it_was() {
    let [_, u2, ..] = vectorcraft_text::test_fonts::unencoded_glyphs().expect("unencoded glyphs");
    let (mut app, id) = basic_latin_of_the_alternates_font("xy");
    let n = id.as_u64().unwrap();
    let cell = GlyphCell::Char('a');
    let popup = popup_of(&mut app, cell);
    app.run("text.setFormat", json!({"ids": [id], "allCaps": true})).unwrap();
    // A step to redo, which the failed pick keeps.
    app.run("text.setFormat", json!({"ids": [id], "underline": true})).unwrap();
    app.run("edit.undo", json!({})).unwrap();
    let undo = undo_len(&app);
    select(&mut app, 1, 1);
    app.ui.status.clear();
    pick(&mut app, cell, popup[1]);
    assert_eq!(plain_of(&app, n), "xy");
    assert_eq!(undo_len(&app), undo, "no undo step is left");
    assert_eq!(app.session.active().unwrap().history.redo.len(), 1, "the redo step stays");
    assert!(!app.ui.status.is_empty(), "the status says why");

    // In an open group with no edit yet, the failed pick leaves the group with nothing to undo.
    app.run("edit.undoGroup.begin", json!({})).unwrap();
    select(&mut app, 0, 1);
    pick(&mut app, cell, popup[1]);
    assert_eq!(plain_of(&app, n), "xy");
    assert!(!app.ui.status.is_empty(), "the status says why");
    app.run("edit.undoGroup.end", json!({})).unwrap();
    assert_eq!(undo_len(&app), undo, "the empty group adds no step");

    app.run("edit.undoGroup.begin", json!({})).unwrap();
    app.run("text.setFormat", json!({"ids": [id], "underline": true})).unwrap();
    select(&mut app, 0, 1);
    app.ui.status.clear();
    pick(&mut app, cell, popup[1]);
    assert_eq!(plain_of(&app, n), "xy", "the replaced x is back: status {}", app.ui.status);
    assert!(!app.ui.status.is_empty(), "the status says why");
    assert!(app.session.active().unwrap().undo_group.is_some(), "the group stays open");
    // A pick that can be drawn replaces the selection inside the group.
    app.run("text.setFormat", json!({"ids": [id], "allCaps": false})).unwrap();
    select(&mut app, 0, 1);
    let plain = glyph_ids(&app, &id);
    pick(&mut app, cell, popup[3]);
    assert_eq!(plain_of(&app, n), "ay", "status {}", app.ui.status);
    assert_eq!(glyph_ids(&app, &id), [u2, plain[1]]);
    assert!(app.session.active().unwrap().undo_group.is_some(), "the group stays open");
    app.run("edit.undoGroup.end", json!({})).unwrap();
    assert_eq!(undo_len(&app), undo + 1, "the group is one step");
}

/// After Select All in a threaded story, a pick replaces the whole story's text, as typing does: the character drawn with the
/// glyph stays, in one undo step.
#[test]
fn a_pick_replaces_a_threaded_story_that_select_all_selected() {
    let [_, u2, ..] = vectorcraft_text::test_fonts::unencoded_glyphs().expect("unencoded glyphs");
    let story = "a bad cab ".repeat(30);
    let (mut app, ids) = threaded(&story, json!({"width": 150, "height": 60}), &[json!([200, 10, 150, 60]), json!([400, 10, 150, 200])]);
    let a = ids[0];
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 0, "caret": 0}));
    app.run("select.all", json!({})).unwrap();
    assert_eq!(crate::panels::character::text_story(&app).map(|s| s.len()), Some(3), "the whole story is selected");
    let undo = undo_len(&app);
    let cell = GlyphCell::Char('a');
    let popup = popup_of(&mut app, cell);
    pick(&mut app, cell, popup[3]);
    let texts: String = ids.iter().map(|id| plain_of(&app, *id)).collect();
    assert_eq!(texts, "a", "status: {}", app.ui.status);
    let first = ids.iter().copied().find(|id| !plain_of(&app, *id).is_empty()).expect("a frame with the character");
    assert_eq!(glyph_ids(&app, &json!(first)), [u2]);
    assert_eq!(undo_len(&app), undo + 1, "one undo step");
}

/// After Select All in a threaded story whose first frame holds only the picked character, a pick still replaces the whole
/// story's text: the other frames' text goes too.
#[test]
fn a_pick_replaces_a_threaded_story_whose_first_frame_holds_one_character() {
    let [_, u2, ..] = vectorcraft_text::test_fonts::unencoded_glyphs().expect("unencoded glyphs");
    // The first frame is wide enough for the "a" only; the ideographs flow on to the second.
    let (mut app, ids) = threaded("a中中中", json!({"width": 16, "height": 16}), &[json!([200, 10, 150, 60])]);
    let (a, b) = (ids[0], ids[1]);
    assert_eq!((plain_of(&app, a), plain_of(&app, b)), ("a".to_string(), "中中中".to_string()));
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 0, "caret": 0}));
    app.run("select.all", json!({})).unwrap();
    assert_eq!(crate::panels::character::text_editing(&app), Some((NodeId(a), 0, 1)), "the selection is the one character");
    assert_eq!(crate::panels::character::text_story(&app).map(|s| s.len()), Some(2), "the whole story is selected");
    let undo = undo_len(&app);
    let cell = GlyphCell::Char('a');
    let popup = popup_of(&mut app, cell);
    pick(&mut app, cell, popup[3]);
    let texts: String = [a, b].iter().map(|id| plain_of(&app, *id)).collect();
    assert_eq!(texts, "a", "status: {}", app.ui.status);
    assert_eq!(glyph_ids(&app, &json!(a)), [u2]);
    assert_eq!(undo_len(&app), undo + 1, "one undo step");
}

/// A pick at the caret at the end of a full frame of threaded text puts the character in, and the text flows it on to the next
/// frame: it is drawn with the glyph there, and the Type tool edits that frame with the caret after it.
#[test]
fn a_pick_at_the_end_of_a_full_frame_follows_the_character_to_the_next_frame() {
    use vectorcraft_text::test_fonts::{alternates_family, alternates_font, unencoded_glyphs};
    let [_, u2, ..] = unencoded_glyphs().expect("unencoded glyphs");
    FontDb::global().add_font(alternates_font(true).expect("the test font builds"));
    let face = FontDb::global().face(alternates_family(true), "Regular").expect("the test face");
    let gid = |c| face.chars().into_iter().find(|(x, _)| *x == c).map(|(_, g)| g).expect("a glyph");
    let pt = |c| face.advance(gid(c)) * 12.0 / face.units_per_em();
    // The first frame holds the line "a xx " and not the next word. Every character is in the test font, so no fallback face
    // measures the line.
    let width = pt('a') + 2.0 * pt(' ') + 2.0 * pt('x') + pt('x') / 2.0;
    let (mut app, ids) = threaded("a xx xx", json!({"width": width, "height": 16}), &[json!([200, 10, 150, 60])]);
    let (a, b) = (ids[0], ids[1]);
    assert_eq!((plain_of(&app, a), plain_of(&app, b)), ("a xx ".to_string(), "xx".to_string()));
    let end = "a xx ".len();
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": end, "caret": end}));
    let undo = undo_len(&app);
    let cell = GlyphCell::Char('a');
    let popup = popup_of(&mut app, cell);
    pick(&mut app, cell, popup[3]);
    assert_eq!((plain_of(&app, a), plain_of(&app, b)), ("a xx ".to_string(), "axx".to_string()), "status: {}", app.ui.status);
    assert_eq!(glyph_ids(&app, &json!(b))[0], u2);
    assert_eq!(crate::panels::character::text_editing(&app), Some((NodeId(b), 1, 1)), "the caret is after the character");
    assert_eq!(undo_len(&app), undo + 1, "one undo step");
}

/// A pick on the selected last character of a full frame of threaded text, with a glyph wider than the one it had, flows the
/// character on to the next frame: the Type tool edits that frame with the character still selected.
#[test]
fn a_wider_pick_on_the_selected_character_moves_the_selection_with_it() {
    use vectorcraft_text::test_fonts::{alternates_family, alternates_font};
    FontDb::global().add_font(alternates_font(true).expect("the test font builds"));
    let face = FontDb::global().face(alternates_family(true), "Regular").expect("the test face");
    let gid = |c| face.chars().into_iter().find(|(x, _)| *x == c).map(|(_, g)| g).expect("a glyph");
    let plain_a = gid('a');
    // The popup's glyphs in its order: the cell's own glyph, then the alternates.
    let mut list = vec![plain_a];
    for alt in face.alternates('a') {
        if !list.contains(&alt.gid) {
            list.push(alt.gid);
        }
    }
    let (index, wide) =
        list.iter().copied().enumerate().max_by(|x, y| face.advance(x.1).total_cmp(&face.advance(y.1))).expect("the popup lists glyphs");
    assert!(face.advance(wide) > face.advance(plain_a), "an alternate wider than the a");
    // The first frame holds "x a" with the plain a, and not with the wider glyph.
    let pt = |g: u32| face.advance(g) * 12.0 / face.units_per_em();
    let width = pt(gid('x')) + pt(gid(' ')) + (pt(plain_a) + pt(wide)) / 2.0;
    let (mut app, ids) = threaded("x a", json!({"width": width, "height": 16}), &[json!([200, 10, 150, 60])]);
    let (a, b) = (ids[0], ids[1]);
    assert_eq!((plain_of(&app, a), plain_of(&app, b)), ("x a".to_string(), String::new()));
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 2, "caret": 3}));
    let undo = undo_len(&app);
    let cell = GlyphCell::Char('a');
    let popup = popup_of(&mut app, cell);
    pick(&mut app, cell, popup[index]);
    assert_eq!((plain_of(&app, a), plain_of(&app, b)), ("x ".to_string(), "a".to_string()), "status: {}", app.ui.status);
    assert_eq!(glyph_ids(&app, &json!(b)), [wide]);
    assert_eq!(crate::panels::character::text_editing(&app), Some((NodeId(b), 0, 1)), "the character stays selected");
    assert_eq!(undo_len(&app), undo + 1, "one undo step");
}

/// In Entire Font, a glyph no character maps whose substitutions give other glyphs has a popup too: it lists the glyph and those
/// glyphs, and a pick goes on the selected character as activating that glyph's cell would put it.
#[test]
fn an_unencoded_glyphs_corner_triangle_applies_its_alternates_to_the_selection() {
    use vectorcraft_text::test_fonts::{JOINING_ALTERNATES_FAMILY, joining_alternates_font, source_sans_gid};
    FontDb::global().add_font(joining_alternates_font().expect("the test font builds"));
    let g = |c| u32::from(source_sans_gid(c).expect("a glyph"));
    let (mut app, id) = editing("\u{628}\u{62A}\u{646}");
    app.run("text.setRangeStyle", json!({"id": id, "font": JOINING_ALTERNATES_FAMILY})).unwrap();
    select(&mut app, 2, 4);
    show_category(&mut app, "Entire Font");
    let face = FontDb::global().face(JOINING_ALTERNATES_FAMILY, "Regular").expect("the test face");
    let medial = g('u');
    assert!(face.unencoded_glyphs().contains(&medial) && face.has_alternates(medial), "the medial teh is unencoded and has alternates");
    let cell = GlyphCell::Glyph(medial);
    assert!(cell_info(&mut app, cell).has_alternates, "the cell has the corner action");
    let popup = popup_of(&mut app, cell);
    assert_eq!(popup.len(), 4, "the medial teh and its three alternates");
    let undo = undo_len(&app);
    pick(&mut app, cell, popup[2]);
    assert_eq!(glyph_ids(&app, &id), [g('B'), g('x'), g('M')], "status: {}", app.ui.status);
    assert_eq!(undo_len(&app), undo + 1, "one undo step");
}

/// Show › Entire Font also lists the glyphs no character maps: the encoded characters first, then those.
#[test]
fn entire_font_lists_the_unencoded_glyphs() {
    use vectorcraft_text::test_fonts::{JOINING_ALTERNATES_FAMILY, joining_alternates_font};
    FontDb::global().add_font(joining_alternates_font().expect("the test font builds"));
    let (mut app, id) = editing("\u{628}");
    app.run("text.setRangeStyle", json!({"id": id, "font": JOINING_ALTERNATES_FAMILY})).unwrap();
    let face = FontDb::global().face(JOINING_ALTERNATES_FAMILY, "Regular").expect("the test face");
    let encoded = listed_chars(&face);
    let unencoded = face.unencoded_glyphs();
    assert!(unencoded.len() > 1000 && encoded.len() == 4, "{} unencoded, {} encoded", unencoded.len(), encoded.len());
    let list = listed(&mut app, "Entire Font");
    assert_eq!(list.len(), encoded.len() + unencoded.len());
    let expected: Vec<GlyphCell> = encoded.iter().map(|(c, _)| GlyphCell::Char(*c)).chain(unencoded.iter().map(|g| GlyphCell::Glyph(*g))).collect();
    assert_eq!(list, expected, "characters first, then the unencoded glyphs");
    let first = cell_info(&mut app, GlyphCell::Glyph(unencoded[0]));
    assert!(first.name.is_some(), "the font names its glyphs");
    assert_eq!(first.gid, Some(unencoded[0]));
}

/// The panel menu lists the browsed font's OpenType categories after the character categories, a stylistic set by the font's
/// name for it; showing one lists the glyphs its features give. A font without that category shows Entire Font.
#[test]
fn the_show_menu_lists_the_fonts_opentype_categories() {
    use vectorcraft_text::test_fonts::{CATEGORIES_FAMILY, HALF_FORM_FAMILY, categories_font, half_form_font};
    FontDb::global().add_font(categories_font().expect("the test font builds"));
    FontDb::global().add_font(half_form_font(false).expect("the test font builds"));
    let (mut app, _) = editing("a");
    app.ui.glyphs_font = Some((CATEGORIES_FAMILY.to_string(), "Regular".to_string()));
    let faces = source(&mut app).categories(CATEGORIES_FAMILY, "Regular");
    let names: Vec<&str> = faces.iter().map(|(_, name)| name.as_str()).collect();
    assert_eq!(names, ["Ligatures", "Round Dots", "Small Caps", "Figures"]);
    let id_of = |name: &str| faces.iter().find(|(_, n)| n == name).map(|(id, _)| id.clone()).expect("the category");
    let (figures, dots) = (id_of("Figures"), id_of("Round Dots"));
    run(&mut app, "ui.glyphs.show", &json!({"category": figures})).unwrap();
    assert_eq!(app.ui.glyphs_panel.category, figures);
    assert_eq!(listed(&mut app, &figures).len(), 2);
    run(&mut app, "ui.glyphs.show", &json!({"category": dots})).unwrap();
    assert_eq!(listed(&mut app, &dots).len(), 1);
    // A face without the category shows Entire Font.
    app.ui.glyphs_font = Some((HALF_FORM_FAMILY.to_string(), "Regular".to_string()));
    assert!(source(&mut app).categories(HALF_FORM_FAMILY, "Regular").is_empty(), "the half form font has no categories of its own");
    run(&mut app, "ui.glyphs.show", &json!({"category": dots})).unwrap();
    assert_eq!(app.ui.glyphs_panel.category, "Entire Font", "a category the face lacks leaves Entire Font shown");
}

/// Applying each alternate of the final letter of a word in Kufi Murabba PIIIX Heavy, with the letter selected as the Type tool
/// selects it (the UTF-8 byte range of the character, the last one of a right-to-left word), by activating its cell in
/// Alternates for Selection and in Entire Font: the same glyph, one undo step, the rest of the word as it was. Persian yeh,
/// Arabic yeh and alef maksura each have their own `.fina.alt1` to `.fina.alt6`.
#[test]
fn a_final_letters_alternates_apply_from_alternates_and_from_entire_font() {
    let Some(face) = kufi_heavy() else { return };
    for (letter, base) in [('\u{06CC}', "yehfarsi"), ('\u{064A}', "yeh"), ('\u{0649}', "alefmaksura")] {
        let (mut app, id, last) = khwarizmi_in_heavy(letter);
        let plain = glyph_ids(&app, &id);
        let ends = plain.len() - 1;
        assert_eq!(plain[ends], gid_named(&face, &format!("{base}.fina")), "{base}: the final form");
        select(&mut app, last, last + letter.len_utf8());
        assert_eq!(selected_char(&app), Some(letter), "{base}: the selection is the last letter");
        let alternates: Vec<u32> = (1..=6).map(|n| gid_named(&face, &format!("{base}.fina.alt{n}"))).collect();
        for view in ["Alternates for Selection", "Entire Font"] {
            show_category(&mut app, view);
            for (n, alt) in alternates.iter().enumerate() {
                let undo = undo_len(&app);
                let cell = if view == "Entire Font" {
                    assert!(!cell_info(&mut app, GlyphCell::Glyph(*alt)).dimmed, "{base} {view}: {alt} is not dimmed for its own letter");
                    GlyphCell::Glyph(*alt)
                } else {
                    let list = listed(&mut app, view);
                    assert_eq!(list.len(), 7, "{base}: the final form and its six alternates");
                    list[n + 1]
                };
                activate(&mut app, cell);
                let mut want = plain.clone();
                want[ends] = *alt;
                assert_eq!(glyph_ids(&app, &id), want, "{base} {view} alt{}: only the last letter changes; status: {}", n + 1, app.ui.status);
                assert_eq!(undo_len(&app), undo + 1, "{base} {view} alt{}: one undo step", n + 1);
                app.run("edit.undo", json!({})).unwrap();
                assert_eq!(glyph_ids(&app, &id), plain, "{base} {view}: undo");
            }
        }
    }
}

/// A glyph of another letter is dimmed in Entire Font and activating it changes nothing: the note names the glyph's letter,
/// where in a word it stands and the selected letter.
#[test]
fn a_glyph_that_cannot_go_on_the_selection_is_dimmed_and_says_why() {
    let Some(face) = kufi_heavy() else { return };
    let glyph = gid_named(&face, "yehfarsi.fina.alt2");
    assert_eq!(glyph, 820, "the owner's glyph");
    let cell = GlyphCell::Glyph(glyph);
    for (letter, selected) in [('\u{064A}', "ي (U+064A)"), ('\u{0649}', "ى (U+0649)")] {
        let (mut app, id, last) = khwarizmi_in_heavy(letter);
        let plain = glyph_ids(&app, &id);
        select(&mut app, last, last + letter.len_utf8());
        let why = verdict(&mut app, &face, glyph).err().expect("not applicable");
        assert_eq!(why, format!("yehfarsi.fina.alt2 belongs to ی (U+06CC) at the end of a word; your selection is {selected}."));
        let info = cell_info(&mut app, cell);
        assert!(info.dimmed, "{letter}: dimmed");
        assert_eq!(info.note.as_deref(), Some(why.as_str()), "the note says why");
        let (undo, status) = (undo_len(&app), app.ui.status.clone());
        activate(&mut app, cell);
        assert_eq!(glyph_ids(&app, &id), plain, "{letter}: nothing changes");
        assert_eq!(undo_len(&app), undo);
        assert_eq!(app.ui.status, status, "activating a dimmed cell leaves the status alone");
    }
    // The same glyph on Persian yeh applies.
    let (mut app, id, last) = khwarizmi_in_heavy('\u{06CC}');
    select(&mut app, last, last + 2);
    assert!(!cell_info(&mut app, cell).dimmed);
    activate(&mut app, cell);
    assert_eq!(glyph_ids(&app, &id).last(), Some(&glyph));
    // Nothing selected, and a variant of the letter's other form.
    select(&mut app, 0, 0);
    let why = "Select one character with the Type tool first.";
    assert_eq!(verdict(&mut app, &face, glyph).err().as_deref(), Some(why));
    let info = cell_info(&mut app, cell);
    assert!(info.dimmed, "dimmed without a selection");
    assert_eq!(info.note.as_deref(), Some(why));
    select(&mut app, last, last + 2);
    let medial = gid_named(&face, "yehfarsi.medi.alt1");
    assert_eq!(
        verdict(&mut app, &face, medial).err().as_deref(),
        Some("yehfarsi.medi.alt1 is not an alternate of ی (U+06CC) as it stands in its word."),
        "its own letter, another place in a word"
    );
}

/// A glyph no feature reaches (`a.a`, `a.b` of a font with no feature for them) is applied by Entire Font to the selected
/// character as a glyph choice, not dimmed; one the font's naming gives to another letter (`a.a` on `y`) stays dimmed. At a caret
/// that letter is inserted, drawn with the glyph.
#[test]
fn entire_font_applies_a_glyph_no_feature_reaches_to_its_letter() {
    use vectorcraft_text::test_fonts::alternates_family;
    let (mut app, id) = basic_latin_of_the_alternates_font("xay");
    let face = FontDb::global().face(alternates_family(true), "Regular").expect("the test face");
    let glyph = gid_named(&face, "a.a");
    assert!(face.feature_reaching(glyph).is_none() && face.glyph_origin(glyph).is_none(), "no feature reaches it");
    let cell = GlyphCell::Glyph(glyph);
    show_category(&mut app, "Entire Font");
    let plain = glyph_ids(&app, &id);
    // Another letter: dimmed, and activating changes nothing.
    select(&mut app, 2, 3);
    assert!(verdict(&mut app, &face, glyph).is_err());
    assert!(cell_info(&mut app, cell).dimmed);
    activate(&mut app, cell);
    assert_eq!(glyph_ids(&app, &id), plain);
    // A caret after another letter: the glyph's own letter goes in.
    select(&mut app, 3, 3);
    assert!(!cell_info(&mut app, cell).dimmed);
    activate(&mut app, cell);
    assert_eq!(plain_of(&app, id.as_u64().unwrap()), "xaya", "status: {}", app.ui.status);
    assert_eq!(glyph_ids(&app, &id), [plain[0], plain[1], plain[2], glyph]);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(glyph_ids(&app, &id), plain);
    // The letter itself: enabled, one undo step, drawn with that glyph.
    select(&mut app, 1, 2);
    assert!(matches!(verdict(&mut app, &face, glyph), Ok(Pick::Glyph(g)) if g == glyph));
    assert!(!cell_info(&mut app, cell).dimmed);
    let undo = undo_len(&app);
    activate(&mut app, cell);
    assert_eq!(undo_len(&app), undo + 1);
    assert_eq!(glyph_ids(&app, &id), [plain[0], glyph, plain[2]]);
}

/// The Type tool editing `text` set in the typed ligatures font with `features`, and the font's face.
fn typed_ligatures(text: &str, features: &[&str]) -> (VectorcraftApp, Value, Arc<FontFace>) {
    use vectorcraft_text::test_fonts::{TYPED_LIGATURES_FAMILY, typed_ligatures_font};
    FontDb::global().add_font(typed_ligatures_font(TYPED_LIGATURES_FAMILY).expect("the test font builds"));
    let (mut app, id) = editing(text);
    app.run("text.setRangeStyle", json!({"id": id, "font": TYPED_LIGATURES_FAMILY, "features": features})).unwrap();
    show_category(&mut app, "Entire Font");
    let face = FontDb::global().face(TYPED_LIGATURES_FAMILY, "Regular").expect("the test face");
    (app, id, face)
}

/// The glyph that Source Sans 3 has for `c`, which the typed ligatures font keeps.
fn sans(c: char) -> u32 {
    u32::from(vectorcraft_text::test_fonts::source_sans_gid(c).expect("a glyph"))
}

/// A double-click on a glyph that a ligature gives inserts the characters of the ligature at the caret or over the selection,
/// in one undo step, and leaves the caret after them.
#[test]
fn a_ligatures_glyph_inserts_the_characters_it_joins() {
    let (mut app, id, _) = typed_ligatures("ab", &[]);
    let text = id.as_u64().unwrap();
    let cell = GlyphCell::Glyph(sans('W'));
    select(&mut app, 1, 1);
    let info = cell_info(&mut app, cell);
    assert!(!info.dimmed);
    assert!(info.note.expect("a note").contains("/m5"), "the tooltip names the characters");
    let undo = undo_len(&app);
    activate(&mut app, cell);
    assert_eq!(plain_of(&app, text), "a/m5b", "status: {}", app.ui.status);
    assert_eq!(glyph_ids(&app, &id), [sans('a'), sans('W'), sans('b')]);
    assert_eq!(undo_len(&app), undo + 1, "one undo step");
    assert_eq!(crate::panels::character::text_editing(&app), Some((NodeId(text), 4, 4)), "the caret is after the characters");
    // The same glyph goes in once more after itself.
    activate(&mut app, cell);
    assert_eq!(glyph_ids(&app, &id), [sans('a'), sans('W'), sans('W'), sans('b')], "status: {}", app.ui.status);
    // Over a selection.
    select(&mut app, 7, 8);
    activate(&mut app, cell);
    assert_eq!(plain_of(&app, text), "a/m5/m5/m5");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(plain_of(&app, text), "a/m5/m5b");
}

/// The feature that makes the ligature is turned on for the inserted characters alone when the style there has it off.
#[test]
fn a_ligatures_glyph_turns_its_feature_on_for_its_characters() {
    let cases = [
        ('W', "/m5", vec!["-calt"], vec!["calt"]),
        ('Q', "qx", vec![], vec!["dlig"]),
        ('E', "/m5", vec![], vec!["calt", "salt=2"]),
        ('J', "jk", vec!["-calt"], vec!["calt"]),
    ];
    for (glyph, typed, off, on) in cases {
        let (mut app, id, _) = typed_ligatures("ab", &off);
        select(&mut app, 1, 1);
        activate(&mut app, GlyphCell::Glyph(sans(glyph)));
        assert_eq!(glyph_ids(&app, &id), [sans('a'), sans(glyph), sans('b')], "{typed}; status: {}", app.ui.status);
        let NodeKind::Text(text) = &app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind else { panic!("text") };
        let runs: Vec<_> = text.runs.iter().map(|r| (r.text.as_str(), r.style.features.clone())).collect();
        let tags = |list: &[&str]| list.iter().map(|f| f.to_string()).collect::<Vec<_>>();
        assert_eq!(runs, [("a", tags(&off)), (typed, tags(&on)), ("b", tags(&off))]);
    }
}

/// A retry disables an alternate that blocks the ligature and keeps the other feature settings.
#[test]
fn a_ligature_retry_keeps_unrelated_features() {
    let (mut app, id, _) = typed_ligatures("ab", &["salt", "ss01", "-liga"]);
    select(&mut app, 1, 1);
    activate(&mut app, GlyphCell::Glyph(sans('X')));
    assert_eq!(glyph_ids(&app, &id), [sans('a'), sans('X'), sans('b')], "{}", app.ui.status);
    let node_id = NodeId(id.as_u64().unwrap());
    let NodeKind::Text(text) = &app.session.active().unwrap().doc.node(node_id).unwrap().kind else { panic!("text") };
    let inserted = style_at(text, 1).expect("the inserted characters");
    let features = vectorcraft_text::OtFeatures::from_tags(inserted.features.iter().map(String::as_str));
    assert_eq!(features.feature_value("salt"), None);
    assert_eq!(features.feature_value("ss01"), Some(1));
    assert!(inserted.features.iter().any(|f| f == "-liga"));
}

/// Characters that the text around them joins into another glyph are not inserted: the status says why.
#[test]
fn a_ligatures_glyph_that_the_text_around_it_changes_is_not_inserted() {
    let (mut app, id, face) = typed_ligatures("x", &[]);
    select(&mut app, 0, 0);
    let undo = undo_len(&app);
    activate(&mut app, GlyphCell::Glyph(sans('W')));
    assert_eq!(plain_of(&app, id.as_u64().unwrap()), "x");
    assert_eq!(undo_len(&app), undo);
    let name = glyph_label(&face, sans('W'));
    assert_eq!(app.ui.status, format!("{name} is not drawn here: the characters around it or their style give other glyphs."));
}

/// The characters of a ligature go into vertical type and right-to-left text the same way.
#[test]
fn a_ligatures_glyph_goes_into_vertical_and_right_to_left_text() {
    let (mut app, id, _) = typed_ligatures("ab", &[]);
    app.run("type.orientation.vertical", json!({"ids": [id]})).unwrap();
    select(&mut app, 1, 1);
    activate(&mut app, GlyphCell::Glyph(sans('W')));
    assert_eq!(glyph_ids(&app, &id), [sans('a'), sans('W'), sans('b')], "vertical; status: {}", app.ui.status);

    let (mut app, id, _) = typed_ligatures("\u{5D0}\u{5D0}", &[]);
    select(&mut app, 2, 2);
    activate(&mut app, GlyphCell::Glyph(sans('R')));
    assert_eq!(plain_of(&app, id.as_u64().unwrap()), "\u{5D0}\u{5D0}\u{5D1}\u{5D0}", "status: {}", app.ui.status);
    // `M` and `R` are the glyphs of alef and of the ligature of alef and bet.
    assert_eq!(glyph_ids(&app, &id), [sans('M'), sans('R'), sans('M')]);
}

/// Characters inserted at the end of a full frame of threaded text flow on to the next frame, with the caret after them.
#[test]
fn a_ligatures_glyph_follows_its_characters_to_the_next_frame() {
    use vectorcraft_text::test_fonts::TYPED_LIGATURES_FAMILY;
    let (_, _, face) = typed_ligatures("x", &[]);
    let pt = |c| face.advance(sans(c)) * 12.0 / face.units_per_em();
    let width = pt('a') + 2.0 * pt(' ') + 2.0 * pt('x') + pt('x') / 2.0;
    let (mut app, ids) = threaded("a xx xx", json!({"width": width, "height": 16}), &[json!([200, 10, 150, 60])]);
    for id in &ids {
        app.run("text.setRangeStyle", json!({"id": id, "font": TYPED_LIGATURES_FAMILY})).unwrap();
    }
    show_category(&mut app, "Entire Font");
    let (a, b) = (ids[0], ids[1]);
    assert_eq!((plain_of(&app, a), plain_of(&app, b)), ("a xx ".to_string(), "xx".to_string()));
    let end = "a xx ".len();
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": end, "caret": end}));
    let undo = undo_len(&app);
    activate(&mut app, GlyphCell::Glyph(sans('Q')));
    assert_eq!((plain_of(&app, a), plain_of(&app, b)), ("a xx ".to_string(), "qxxx".to_string()), "status: {}", app.ui.status);
    assert_eq!(glyph_ids(&app, &json!(b)), [sans('Q'), sans('x'), sans('x')]);
    assert_eq!(crate::panels::character::text_editing(&app), Some((NodeId(b), 2, 2)), "the caret is after the characters");
    assert_eq!(undo_len(&app), undo + 1, "one undo step");
}

/// "a bb bb" in two threaded frames, with bytes `anchor..caret` selected, while a Character panel gesture previews its
/// fourth character at 48 pt, which moves that character to the second frame.
fn moved_by_a_size_preview(anchor: usize, caret: usize) -> (VectorcraftApp, u64, u64) {
    use crate::panels::character::{apply_text_event, run_on_text, text_editing};
    use craft::behavior::{EditEvent, GestureId, Mixed};
    let (_, _, face) = typed_ligatures("a", &[]);
    let pt = |c| face.advance(face.glyph_for(c)) * 12.0 / face.units_per_em();
    let width = pt('a') + 2.0 * pt(' ') + 2.0 * pt('b') + pt('b') / 2.0;
    let story = "a bb bb";
    let (mut app, ids) = threaded(story, json!({"width": width, "height": 16}), &[json!([200, 10, 150, 100])]);
    let (a, b) = (ids[0], ids[1]);
    for id in ids {
        app.run("text.setRangeStyle", json!({"id": id, "font": face.family})).unwrap();
    }
    assert_eq!(plain_of(&app, a), "a bb ");
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": anchor, "caret": caret}));
    show_category(&mut app, "Entire Font");

    let gesture = GestureId::new(81);
    let apply = |app: &mut VectorcraftApp, size: &f64| {
        run_on_text(app, "text.setRangeStyle", json!({"id": a, "start": 3, "end": 4, "size": size})).unwrap();
    };
    apply_text_event(&mut app, &EditEvent::begin(gesture, Mixed::Same(12.0), "Character".into(), None), apply);
    apply_text_event(&mut app, &EditEvent::update(gesture, 48.0), apply);
    assert!(plain_of(&app, a).len() <= 3, "the selected character moved to the second frame");
    assert_eq!(text_editing(&app), Some((NodeId(a), anchor, caret)), "the gesture still uses the baseline range");
    (app, a, b)
}

/// Inserting after a Character preview follows the selection or the caret into its new frame. The preview stays as an undo
/// step of its own.
#[test]
fn a_ligature_replaces_the_selection_where_a_character_preview_moves_it() {
    for (anchor, expected) in [(3, "a bqx bb"), (4, "a bbqx bb")] {
        let (mut app, a, b) = moved_by_a_size_preview(anchor, 4);
        let story = |app: &VectorcraftApp| plain_of(app, a) + &plain_of(app, b);
        let previewed = (plain_of(&app, a), plain_of(&app, b));
        activate(&mut app, GlyphCell::Glyph(sans('Q')));
        assert_eq!(story(&app), expected, "{}", app.ui.status);
        assert_eq!(glyph_ids(&app, &json!(b)).iter().filter(|g| **g == sans('Q')).count(), 1, "from byte {anchor}");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!((plain_of(&app, a), plain_of(&app, b)), previewed, "Undo keeps the previewed size");
    }
}

/// A selection that a preview splits between two frames is not replaced in part, also when tried again, and the preview
/// stays open.
#[test]
fn a_ligature_does_not_replace_a_selection_that_a_preview_splits() {
    let (mut app, a, b) = moved_by_a_size_preview(0, 4);
    let previewed = (plain_of(&app, a), plain_of(&app, b));
    assert_eq!(previewed.0.clone() + &previewed.1, "a bb bb");
    let undo = undo_len(&app);
    for _ in 0..2 {
        app.status("");
        activate(&mut app, GlyphCell::Glyph(sans('Q')));
        assert_eq!((plain_of(&app, a), plain_of(&app, b)), previewed);
        assert_eq!(app.ui.status, vectorcraft_engine::TEXT_EDIT_OUTSIDE_ONE_FRAME);
        assert_eq!(undo_len(&app), undo);
        assert!(app.session.in_interaction(), "the preview stays open");
    }
}

/// A glyph inserted at the start of a paragraph takes the character attributes of that paragraph's style, not of the
/// paragraph before it.
#[test]
fn a_glyph_at_the_start_of_a_paragraph_takes_its_paragraph_style() {
    let (mut app, id, _) = typed_ligatures("a\nb", &[]);
    app.run("paraStyle.new", json!({"name": "Large", "attrs": {}, "charAttrs": {"size": 48.0}})).unwrap();
    app.run("paraStyle.apply", json!({"name": "Large", "id": id, "start": 2, "end": 3})).unwrap();
    let size_at = |app: &VectorcraftApp, byte: usize| {
        let NodeKind::Text(text) = &app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind else { panic!("text") };
        style_at(text, byte).expect("a style").size
    };
    assert_eq!(size_at(&app, 2), 48.0);
    assert_ne!(size_at(&app, 0), 48.0);
    select(&mut app, 2, 2);
    activate(&mut app, GlyphCell::Glyph(sans('Q')));
    assert_eq!(plain_of(&app, id.as_u64().unwrap()), "a\nqxb", "status: {}", app.ui.status);
    assert_eq!(size_at(&app, 2), 48.0, "the inserted characters");
}

/// At a caret, a glyph that no character stands for goes in as U+FFFD drawn with it, in the font the panel shows, which has no
/// glyph for U+FFFD; so does one that only a feature without a style tag gives. A form of a letter goes in as the letter.
#[test]
fn a_glyph_without_a_character_goes_in_at_the_caret() {
    for (glyph, typed) in [('S', '\u{FFFD}'), ('T', '\u{FFFD}'), ('B', 'b'), ('D', 'd')] {
        let (mut app, id, face) = typed_ligatures("ay", &[]);
        let text = id.as_u64().unwrap();
        assert!(!face.covers('\u{FFFD}'));
        select(&mut app, 1, 1);
        let cell = GlyphCell::Glyph(sans(glyph));
        assert!(!cell_info(&mut app, cell).dimmed, "{glyph}");
        let undo = undo_len(&app);
        activate(&mut app, cell);
        assert_eq!(plain_of(&app, text), format!("a{typed}y"), "{glyph}; status: {}", app.ui.status);
        assert_eq!(glyph_ids(&app, &id), [sans('a'), sans(glyph), sans('y')]);
        assert_eq!(undo_len(&app), undo + 1, "{glyph}: one undo step");
        let after = 1 + typed.len_utf8();
        assert_eq!(crate::panels::character::text_editing(&app), Some((NodeId(text), after, after)));
        activate(&mut app, cell);
        assert_eq!(glyph_ids(&app, &id), [sans('a'), sans(glyph), sans(glyph), sans('y')], "{glyph}: once more");
    }
}

/// A lowercase alternate uses its feature when it can, and a glyph choice when All Caps hides it.
#[test]
fn a_listed_alternate_goes_in_even_in_all_caps_text() {
    let [_, glyph, ..] = vectorcraft_text::test_fonts::unencoded_glyphs().expect("unencoded glyphs");
    for all_caps in [false, true] {
        let (mut app, id) = basic_latin_of_the_alternates_font("xy");
        app.run("text.setRangeStyle", json!({"id": id, "allCaps": all_caps})).unwrap();
        show_category(&mut app, "Entire Font");
        select(&mut app, 1, 1);
        let before = glyph_ids(&app, &id);
        let undo = undo_len(&app);
        activate(&mut app, GlyphCell::Glyph(glyph));
        let id_number = id.as_u64().unwrap();
        assert_eq!(plain_of(&app, id_number), "xay", "status: {}", app.ui.status);
        assert_eq!(glyph_ids(&app, &id), [before[0], glyph, before[1]]);
        assert_eq!(undo_len(&app), undo + 1);
        assert_eq!(crate::panels::character::text_editing(&app), Some((NodeId(id_number), 2, 2)));
        let NodeKind::Text(text) = &app.session.active().unwrap().doc.node(NodeId(id_number)).unwrap().kind else { panic!("text") };
        let style = style_at(text, 1).expect("the inserted character's style");
        assert_eq!(style.glyph_alternate.is_some(), all_caps);
        if !all_caps {
            assert!(style.features.iter().any(|tag| tag == "ss01"));
        }
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(plain_of(&app, id_number), "xy");
    }
}

/// A selected placeholder takes another glyph of its own in its place; the glyph it has already is no edit.
#[test]
fn a_selected_placeholder_takes_another_glyph() {
    let (mut app, id, _) = typed_ligatures("ay", &[]);
    select(&mut app, 1, 1);
    activate(&mut app, GlyphCell::Glyph(sans('S')));
    select(&mut app, 1, 4);
    let undo = undo_len(&app);
    activate(&mut app, GlyphCell::Glyph(sans('S')));
    assert_eq!(undo_len(&app), undo);
    activate(&mut app, GlyphCell::Glyph(sans('T')));
    assert_eq!(plain_of(&app, id.as_u64().unwrap()), "a\u{FFFD}y", "status: {}", app.ui.status);
    assert_eq!(glyph_ids(&app, &id), [sans('a'), sans('T'), sans('y')]);
    select(&mut app, 1, 4);
    assert!(on_canvas(&mut app).is_none(), "the canvas offers no sign for an unknown character");
    // The glyph with the same id in another font is another glyph.
    let other = "Typed Ligature Sans Two";
    FontDb::global().add_font(vectorcraft_text::test_fonts::typed_ligatures_font(other).expect("the test font builds"));
    app.ui.glyphs_font = Some((other.to_string(), "Regular".to_string()));
    activate(&mut app, GlyphCell::Glyph(sans('T')));
    assert_eq!(undo_len(&app), undo + 2, "status: {}", app.ui.status);
    let face = FontDb::global().face(other, "Regular").expect("the other face");
    let NodeKind::Text(text) = &app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind else { panic!("text") };
    assert_eq!(vectorcraft_text::glyph_drawn_at(FontDb::global(), text, 1), Some((face.id(), sans('T'), 1..4)));
}

/// Picking the placeholder's glyph again replaces a selection that includes more text.
#[test]
fn a_selection_that_starts_with_a_placeholder_is_replaced_by_its_glyph() {
    let (mut app, id, _) = typed_ligatures("ay", &[]);
    let id_number = id.as_u64().unwrap();
    let cell = GlyphCell::Glyph(sans('S'));
    select(&mut app, 1, 1);
    activate(&mut app, cell);
    assert_eq!(plain_of(&app, id_number), "a\u{FFFD}y");
    select(&mut app, 1, "a\u{FFFD}y".len());
    let undo = undo_len(&app);
    activate(&mut app, cell);
    assert_eq!(plain_of(&app, id_number), "a\u{FFFD}", "status: {}", app.ui.status);
    assert_eq!(glyph_ids(&app, &id), [sans('a'), sans('S')]);
    assert_eq!(undo_len(&app), undo + 1);
}

/// Picking the placeholder's glyph again replaces the entire selected story.
#[test]
fn a_selected_story_that_starts_with_a_placeholder_is_replaced_by_its_glyph() {
    let (_, _, face) = typed_ligatures("a", &[]);
    // An ideograph is 12 wide in a font that has it, and 7.8 as the test font's missing glyph. The first frame fits one of
    // either, but not the picked S (6.4) and one more.
    let (mut app, ids) = threaded("中中中", json!({"width": 13, "height": 16}), &[json!([200, 10, 150, 60])]);
    let (a, b) = (ids[0], ids[1]);
    for id in ids {
        app.run("text.setRangeStyle", json!({"id": id, "font": face.family})).unwrap();
    }
    show_category(&mut app, "Entire Font");
    app.session.set_tool_option("textSelection", &json!({"editing": a, "anchor": 0, "caret": 0}));
    let cell = GlyphCell::Glyph(sans('S'));
    activate(&mut app, cell);
    assert_eq!(plain_of(&app, a), "\u{FFFD}");
    assert_eq!(plain_of(&app, b), "中中中");
    app.run("select.all", json!({})).unwrap();
    assert_eq!(crate::panels::character::text_editing(&app), Some((NodeId(a), 0, PLACEHOLDER.len_utf8())));
    assert!(crate::panels::character::text_story(&app).is_some());
    let undo = undo_len(&app);
    activate(&mut app, cell);
    assert_eq!(plain_of(&app, a), "\u{FFFD}");
    assert!(plain_of(&app, b).is_empty(), "status: {}", app.ui.status);
    assert_eq!(glyph_ids(&app, &json!(a)), [sans('S')]);
    assert_eq!(undo_len(&app), undo + 1);
}

/// A presentation form activated in Entire Font (beh medial, U+FE92) with the caret before the last letter would be a fixed
/// shape that does not join the word: the letter (beh) is inserted, so the word is shaped as if it were typed, and the status
/// says so.
#[test]
fn a_presentation_form_inserts_its_letter_so_the_word_joins() {
    let Some(face) = kufi_heavy() else { return };
    let (mut app, id, last) = khwarizmi_in_heavy('\u{06CC}');
    let shaped = |word: &str| {
        let (mut other, other_id) = editing(word);
        other.run("text.setRangeStyle", json!({"id": other_id, "font": "Kufi Murabba PIIIX", "style": "Heavy"})).unwrap();
        glyph_ids(&other, &other_id)
    };
    let typed = shaped("\u{627}\u{644}\u{62E}\u{648}\u{627}\u{631}\u{632}\u{645}\u{628}\u{6CC}");
    // Typed as the presentation form itself, the same word is shaped differently: it does not join.
    let literal = shaped("\u{627}\u{644}\u{62E}\u{648}\u{627}\u{631}\u{632}\u{645}\u{FE92}\u{6CC}");
    assert_ne!(literal, typed, "the presentation form is not shaped like the letter");
    let gid_of = |c| face.chars().into_iter().find(|(ch, _)| *ch == c).expect("the character is in the font").1;
    assert_eq!(base_letter(&face, '\u{FE92}', gid_of('\u{FE92}')), Some('\u{0628}'), "medial beh is a form of beh");
    assert_eq!(base_letter(&face, '\u{0628}', gid_of('\u{0628}')), None, "beh itself inserts as it is");
    let tip = encoded_tip(&face, '\u{FE92}', gid_of('\u{FE92}'));
    assert!(tip.contains("(U+0628)"), "{tip}");
    select(&mut app, last, last);
    show_category(&mut app, "Entire Font");
    activate(&mut app, GlyphCell::Char('\u{FE92}'));
    let NodeKind::Text(text) = &app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind else { panic!("text") };
    assert!(text.plain_text().ends_with("\u{645}\u{628}\u{6CC}"), "the letter is in the text: {}", text.plain_text());
    assert_eq!(glyph_ids(&app, &id), typed, "shaped as the word typed with beh");
    assert!(app.ui.status.starts_with("Inserted ب (U+0628)"), "{}", app.ui.status);
}

#[test]
fn an_unlisted_choice_without_gsub_can_be_reset_from_the_default_cell() {
    use vectorcraft_text::test_fonts::{UNLISTED_VARIABLE_FAMILY, unlisted_variable_font};
    let db = FontDb::global();
    db.add_font(unlisted_variable_font().expect("the test font builds"));
    let face = db.face(UNLISTED_VARIABLE_FAMILY, "Regular").expect("the test face");
    let glyph = gid_named(&face, "a.a");
    let (mut app, id) = editing("a");
    app.run("text.setRangeStyle", json!({"id": id, "font": UNLISTED_VARIABLE_FAMILY})).unwrap();
    select(&mut app, 0, 1);
    let plain = glyph_ids(&app, &id);
    app.run("text.setGlyphAlternate", json!({"id": id, "start": 0, "gid": glyph})).unwrap();
    assert_eq!(glyph_ids(&app, &id), [glyph]);
    show_category(&mut app, "Alternates for Selection");
    let list = listed(&mut app, "Alternates for Selection");
    assert_eq!(list.len(), 1, "the default remains available without any GSUB alternates");
    let undo = undo_len(&app);
    activate(&mut app, list[0]);
    assert_eq!(glyph_ids(&app, &id), plain);
    assert_eq!(undo_len(&app), undo + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(glyph_ids(&app, &id), [glyph]);
}

#[test]
fn entire_font_applies_an_unlisted_glyph_at_the_selections_variable_axes() {
    use vectorcraft_text::test_fonts::{UNLISTED_VARIABLE_FAMILY, unlisted_variable_font};
    let db = FontDb::global();
    db.add_font(unlisted_variable_font().expect("the test font builds"));
    let base = db.face(UNLISTED_VARIABLE_FAMILY, "Regular").expect("the test face");
    let glyph = gid_named(&base, "a.a");
    let (mut app, id) = editing("a");
    app.run("text.setRangeStyle", json!({"id": id, "font": UNLISTED_VARIABLE_FAMILY, "fontAxes": {"wght": 650}})).unwrap();
    select(&mut app, 0, 1);
    let target = selected_target(&app).expect("the selected character");
    let face = db.style_face(target.style).expect("the variable instance");
    assert_ne!(face.id(), base.id(), "a non-default setting has its own face id");
    show_category(&mut app, "Entire Font");
    let cell = GlyphCell::Glyph(glyph);
    assert!(!cell_info(&mut app, cell).dimmed, "the instance's alternate is enabled");
    activate(&mut app, cell);
    assert_eq!(glyph_ids(&app, &id), [glyph]);
    assert_eq!(selected_target(&app).unwrap().style.font_axes["wght"], 650.0);
    app.run("edit.undo", json!({})).unwrap();
    assert_ne!(glyph_ids(&app, &id), [glyph]);
}

#[test]
fn encoded_characters_normalize_only_arabic_presentation_forms() {
    use vectorcraft_text::test_fonts::{ALIASED_JOINING_FAMILY, aliased_joining_font};
    let db = FontDb::global();
    db.add_font(aliased_joining_font().expect("the test font builds"));
    let face = db.face(ALIASED_JOINING_FAMILY, "Regular").expect("the test face");
    let chars = listed_chars(&face);
    for (c, expected) in [('B', "B"), ('\u{FE91}', "\u{0628}")] {
        let (mut app, id) = editing("a");
        app.run("text.setRangeStyle", json!({"id": id, "font": ALIASED_JOINING_FAMILY})).unwrap();
        select(&mut app, 0, 1);
        let at = chars.iter().position(|(ch, _)| *ch == c).expect("an encoded character");
        let origin = face.glyph_origin(chars[at].1).expect("the shared positional glyph");
        assert_eq!(origin.ch, '\u{0628}');
        assert!(origin.position().is_some());
        app.ui.glyphs_font = Some((ALIASED_JOINING_FAMILY.to_string(), "Regular".to_string()));
        activate(&mut app, GlyphCell::Char(c));
        assert_eq!(plain_of(&app, id.as_u64().unwrap()), expected, "the encoded {c} cell inserts the intended character");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(plain_of(&app, id.as_u64().unwrap()), "a");
    }
}

#[test]
fn a_normalized_glyph_without_a_text_target_preserves_the_insertion_error() {
    use vectorcraft_text::test_fonts::{ALIASED_JOINING_FAMILY, aliased_joining_font};
    FontDb::global().add_font(aliased_joining_font().expect("the test font builds"));
    let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
    app.run("file.new", json!({"width": 400, "height": 200})).unwrap();
    let undo = undo_len(&app);
    app.ui.glyphs_font = Some((ALIASED_JOINING_FAMILY.to_string(), "Regular".to_string()));
    activate(&mut app, GlyphCell::Char('B'));
    let failed = app.ui.status.clone();
    assert!(!failed.is_empty(), "the ordinary character reports the missing text target");
    activate(&mut app, GlyphCell::Char('\u{FE91}'));
    assert_eq!(app.ui.status, failed, "normalization must not overwrite the insertion failure with a success");
    let state = app.session.active().unwrap();
    assert_eq!(state.history.undo.len(), undo);
    let mut texts = 0;
    state.doc.walk(|n| texts += usize::from(matches!(n.kind, NodeKind::Text(_))));
    assert_eq!(texts, 0, "neither glyph created or changed text");
}

/// The text, font and size of each run of text `id`.
fn runs_of(app: &VectorcraftApp, id: &Value) -> Vec<(String, String, f64)> {
    match &app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind {
        NodeKind::Text(t) => {
            t.runs.iter().map(|r| (r.text.clone(), format!("{} {}", r.style.font_family, r.style.font_style), r.style.size)).collect()
        }
        _ => panic!("text"),
    }
}

/// A glyph uses the panel's font and the text's size at a caret, over a selection, and when appended to a selected text object.
/// Picking the cell's own glyph from the pop-up uses the same font.
#[test]
fn a_character_goes_in_in_the_font_the_panel_shows() {
    use vectorcraft_text::test_fonts::{ALIASED_JOINING_FAMILY, aliased_joining_font};
    FontDb::global().add_font(aliased_joining_font().expect("the test font builds"));
    let shown = format!("{ALIASED_JOINING_FAMILY} Regular");
    let own = format!("{} Regular", vectorcraft_text::FALLBACK_FAMILY);
    let (mut app, id) = editing("xyz");
    app.run("text.setRangeStyle", json!({"id": id, "font": vectorcraft_text::FALLBACK_FAMILY, "style": "Regular", "size": 36})).unwrap();
    let before = vec![("xyz".to_string(), own.clone(), 36.0)];
    assert_eq!(runs_of(&app, &id), before);
    // `Semi` is no style of the font, so the panel shows its Regular.
    app.ui.glyphs_font = Some((ALIASED_JOINING_FAMILY.to_string(), "Semi".to_string()));
    let undo = undo_len(&app);
    let run = |text: &str, font: &str| (text.to_string(), font.to_string(), 36.0);
    let b = GlyphCell::Char('B');
    let wanted = [
        ((1, 1), vec![run("x", &own), run("B", &shown), run("yz", &own)]),
        ((1, 2), vec![run("x", &own), run("B", &shown), run("z", &own)]),
        ((0, 3), vec![run("B", &shown)]),
    ];
    for ((start, end), runs) in wanted {
        for from_the_popup in [false, true] {
            select(&mut app, start, end);
            if from_the_popup {
                pick(&mut app, b, b);
            } else {
                activate(&mut app, b);
            }
            assert_eq!(runs_of(&app, &id), runs, "{start}..{end}: {}", app.ui.status);
            assert_eq!(app.session.tool_options()["caret"], json!(start + 1), "{start}..{end}: the caret follows the character");
            crate::panels::character::end_typing(&mut app);
            assert_eq!(undo_len(&app), undo + 1, "{start}..{end}: one undo step");
            app.run("edit.undo", json!({})).unwrap();
            assert_eq!(runs_of(&app, &id), before);
        }
    }

    // A presentation form goes in as its letter, in the font too.
    select(&mut app, 3, 3);
    activate(&mut app, GlyphCell::Char('\u{FE91}'));
    assert_eq!(runs_of(&app, &id), [run("xyz", &own), run("\u{628}", &shown)]);
    app.run("edit.undo", json!({})).unwrap();

    app.session.select_tool("select", Default::default()).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    activate(&mut app, b);
    assert_eq!(runs_of(&app, &id), [run("xyz", &own), run("B", &shown)]);
    assert_eq!(undo_len(&app), undo + 1, "appending is one undo step");
    app.run("edit.undo", json!({})).unwrap();

    // With no font picked the panel shows the text's, and so does the text.
    app.ui.glyphs_font = None;
    activate(&mut app, GlyphCell::Char('w'));
    assert_eq!(runs_of(&app, &id), [run("xyzw", &own)]);
}

/// The center of the grid's cell of the recent glyph `name`. The row above the grid shows the glyph first.
fn grid_cell(panel: &mut crate::tests::panel_harness::Panel, name: &str) -> egui::Pos2 {
    panel.frame();
    let cells = panel.rects(name);
    let [_, cell] = cells.as_slice() else { panic!("the row and the grid show the glyph: {cells:?}") };
    cell.center()
}

/// A recent glyph is described, drawn and inserted in the font it was picked from while the panel shows the text's font: with a
/// double-click in the row above the grid, also over the alternates of a selected character and where it has none, and with
/// Insert Glyph in the menu of its cell in Recently Used. Each insertion is one undo step.
#[test]
fn a_recent_glyph_is_drawn_and_inserted_in_the_font_it_was_picked_from() {
    use vectorcraft_text::test_fonts::alternates_family;
    let (text, b) = ("ayz", GlyphCell::Char('B'));
    let inter = FontDb::global().face("Inter", "Regular").expect("the bundled font");
    let gid = inter.glyph_for('B');
    let run = |text: &str, family: &str| (text.to_string(), format!("{family} Regular"));
    for (category, caret) in [("Entire Font", 1), ("Alternates for Selection", 1), ("Alternates for Selection", 2), ("Recently Used", 1)] {
        let case = format!("{category} at {caret}");
        let (mut app, id) = basic_latin_of_the_alternates_font(text);
        select(&mut app, caret, caret);
        show_category(&mut app, category);
        app.ui.glyphs_panel.recent = vec![recent_of("B", "Inter")];
        let shown = source(&mut app);
        assert_eq!(shown.describe("Inter", "Regular", b).gid, Some(gid), "{case}");
        let drawn = shown.glyph("Inter", "Regular", b, 64);
        assert_eq!(drawn, Some(outline_image(&inter, gid, 64, Color32::WHITE)), "{case}: the B of Inter");
        assert_ne!(shown.glyph(alternates_family(true), "Regular", b, 64), drawn, "{case}: the panel's font has another B");
        let note = shown.describe("Inter", "Regular", GlyphCell::Glyph(gid)).note.expect("a tooltip");
        assert!(note.starts_with(&unencoded_tip(&inter, gid)), "{case}: the pop-up names a glyph of Inter: {note}");

        let undo = undo_len(&app);
        let mut panel = crate::tests::panel_harness::Panel::new(app, super::show);
        if category == "Recently Used" {
            let cell = grid_cell(&mut panel, "B, U+0042, Inter Regular");
            panel.secondary_click_at(cell);
            panel.click_menu_item("Insert Glyph");
        } else {
            panel.double_click("B, U+0042, Inter Regular");
        }
        let mut app = panel.app();
        crate::panels::character::end_typing(&mut app);
        let runs: Vec<_> = runs_of(&app, &id).into_iter().map(|(text, font, _)| (text, font)).collect();
        let (before, after) = text.split_at(caret);
        let own = alternates_family(true);
        assert_eq!(runs, [run(before, own), run("B", "Inter"), run(after, own)], "{case}: {}", app.ui.status);
        assert_eq!(undo_len(&app), undo + 1, "{case}: one undo step");
    }
}

/// In Alternates for Selection a recent glyph is drawn in the face it is inserted in, also where the listing's face has the same
/// family and style. Text in a style its font lacks is listed at its own axes under the closest style, and the recent glyphs of
/// that style have its default instance. Text that names the font by its PostScript name has one instance for both. A recent glyph
/// that was saved without a font has the one the panel shows, and keeps it once it is used.
#[test]
fn a_recent_glyph_over_a_listing_of_its_font_is_drawn_in_the_face_it_is_inserted_in() {
    use vectorcraft_text::test_fonts::{VARIABLE_FAMILY as FAMILY, variable_font};
    let db = FontDb::global();
    db.add_font(variable_font().expect("the test font builds"));
    let base = db.face(FAMILY, "Regular").expect("the test face");
    let (l, n) = (base.glyph_for('l'), base.glyph_for('n'));
    let picture = |face: &FontFace| outline_image(face, n, 64, Color32::WHITE);
    for (family, style, same_instance) in [(FAMILY, "Unavailable Style", false), ("VaritestSans-Regular", "Regular", true)] {
        for recent in [recent_of("n", FAMILY), RecentGlyph::from("n")] {
            let case = format!("{family} {style}, {recent:?}");
            let (mut app, id) = editing("l");
            app.run("text.setRangeStyle", json!({"id": id, "font": family, "style": style, "fontAxes": {"wght": 700}})).unwrap();
            select(&mut app, 1, 1);
            show_category(&mut app, "Alternates for Selection");
            app.ui.glyphs_panel.recent = vec![recent];
            let instance = db.style_face(selected_target(&app).expect("the character").style).expect("the variable instance");
            assert_ne!(picture(&instance), picture(&base), "{case}: the axes widen the n");
            let used = if same_instance { &instance } else { &base };

            let shown = source(&mut app);
            assert_eq!(shown.font(), (FAMILY, "Regular"), "{case}: the names of the listing's face");
            assert_eq!(shown.glyph(FAMILY, "Regular", GlyphCell::Glyph(n), 64), Some(picture(&instance)), "{case}: a cell of the listing");
            assert_eq!(shown.glyph(FAMILY, "Regular", GlyphCell::Char('n'), 64), Some(picture(used)), "{case}: the recent glyph");

            let mut panel = crate::tests::panel_harness::Panel::new(app, super::show);
            panel.double_click("n, U+006E");
            let mut app = panel.app();
            crate::panels::character::end_typing(&mut app);
            assert_eq!(drawn_glyphs(&app, &id), [(instance.id(), l), (used.id(), n)], "{case}: {}", app.ui.status);
            assert_eq!(app.ui.glyphs_panel.recent, [recent_of("n", FAMILY)], "{case}: the font it was used in");
        }
    }
}

/// A recent glyph of a font that is not installed goes in under that font's name with the usual warning, also where the font
/// that stands in for it has no glyph for the character: with a double-click and with Insert Glyph in the menu of its cell.
#[test]
fn a_recent_glyph_of_a_font_that_is_not_installed_is_inserted_with_a_warning() {
    let family = "Unavailable Glyph Family";
    let fallback = FontDb::global().face(family, "Regular").expect("a font stands in");
    assert!(gid_of(&fallback, 'B').is_some() && gid_of(&fallback, '\u{E01}').is_none(), "it has a B and no Thai letter");
    for (ch, by_menu) in [('B', false), ('\u{E01}', false), ('\u{E01}', true)] {
        let case = format!("{ch}, with the menu: {by_menu}");
        let (mut app, id) = editing("x");
        let check = |app: &mut VectorcraftApp| {
            assert!(app.ui.status.contains(family), "{case}: {}", app.ui.status);
            crate::panels::character::end_typing(app);
            let inserted = runs_of(app, &id).pop().map(|(text, font, _)| (text, font));
            assert_eq!(inserted, Some((ch.to_string(), format!("{family} Regular"))), "{case}");
        };
        select(&mut app, 1, 1);
        if by_menu {
            show_category(&mut app, "Recently Used");
            app.ui.glyphs_panel.recent = vec![recent_of(&ch.to_string(), family)];
            let mut panel = crate::tests::panel_harness::Panel::new(app, super::show);
            let cell = grid_cell(&mut panel, &format!("{ch}, U+0E01, {family} Regular"));
            panel.secondary_click_at(cell);
            panel.click_menu_item("Insert Glyph");
            check(&mut panel.app());
        } else {
            super::activate(&mut app, GlyphCell::Char(ch), Some(&GlyphFont::new(family, "Regular")));
            check(&mut app);
        }
    }
}

/// The pop-up of a recent glyph lists the alternates of the font it was picked from, and a pick draws the selected character of
/// that font with one, while the panel shows another font.
#[test]
fn the_pop_up_of_a_recent_glyph_offers_the_alternates_of_its_font() {
    use vectorcraft_text::test_fonts::{alternates_family, unencoded_glyphs};
    let [_, u2, ..] = unencoded_glyphs().expect("unencoded glyphs");
    let (mut app, id) = basic_latin_of_the_alternates_font("xay");
    let family = alternates_family(true);
    select(&mut app, 1, 2);
    app.ui.glyphs_font = Some(("Inter".into(), "Regular".into()));
    show_category(&mut app, "Recently Used");
    app.ui.glyphs_panel.recent = vec![recent_of("a", family)];
    let name = source(&mut app).describe(family, "Regular", GlyphCell::Glyph(u2)).name.expect("the glyph has a name");
    let (plain, undo) = (glyph_ids(&app, &id), undo_len(&app));
    let mut panel = crate::tests::panel_harness::Panel::new(app, super::show);
    let cell = grid_cell(&mut panel, &format!("a, U+0061, {family} Regular"));
    panel.frame_with(vec![egui::Event::PointerMoved(cell)]);
    panel.frame();
    panel.click("Show Alternates");
    panel.click(&format!("{name}, glyph {u2}"));
    let app = panel.app();
    assert_eq!(glyph_ids(&app, &id), [plain[0], u2, plain[2]], "status: {}", app.ui.status);
    assert_eq!(undo_len(&app), undo + 1, "one undo step");
}

/// A pick in the pop-up of a cell of Alternates for Selection is drawn in the face of the listing, also where the text asks for a
/// style its font lacks and the panel names the closest one: on the selected character, and in the text's own font at a caret
/// after a character that is drawn with the glyph already. Each pick is one undo step.
#[test]
fn a_pick_from_a_listed_alternate_is_drawn_in_the_face_of_the_listing() {
    use vectorcraft_text::test_fonts::{VARIABLE_FAMILY as FAMILY, variable_font};
    let db = FontDb::global();
    db.add_font(variable_font().expect("the test font builds"));
    let base = db.face(FAMILY, "Regular").expect("the test face");
    let (plain, alternate) = (base.glyph_for('l'), gid_named(&base, "l.a"));
    let (mut app, id) = editing("l");
    app.run("text.setRangeStyle", json!({"id": id, "font": FAMILY, "style": "Unavailable Style", "fontAxes": {"wght": 700}})).unwrap();
    select(&mut app, 0, 1);
    show_category(&mut app, "Alternates for Selection");
    let instance = db.style_face(selected_target(&app).expect("the selected character").style).expect("the variable instance").id();
    assert_ne!(instance, base.id(), "the text has an instance of its own");
    assert_eq!(source(&mut app).font(), (FAMILY, "Regular"), "the panel names the closest style");
    // The panel reports the font it names with a pick.
    let named = GlyphFont::new(FAMILY, "Regular");
    let undo = undo_len(&app);
    pick_alternate(&mut app, GlyphCell::Glyph(plain), GlyphCell::Glyph(alternate), Some(&named));
    assert_eq!(drawn_glyphs(&app, &id), [(instance, alternate)], "{}", app.ui.status);
    assert_eq!(undo_len(&app), undo + 1, "one undo step");
    select(&mut app, 1, 1);
    pick_alternate(&mut app, GlyphCell::Glyph(plain), GlyphCell::Glyph(alternate), Some(&named));
    assert_eq!(drawn_glyphs(&app, &id), [(instance, alternate); 2], "{}", app.ui.status);
    assert_eq!(undo_len(&app), undo + 2, "one more undo step");
}

#[test]
fn appending_a_presentation_form_preserves_the_font_warning() {
    use vectorcraft_text::test_fonts::{ALIASED_JOINING_FAMILY, aliased_joining_font};
    FontDb::global().add_font(aliased_joining_font().expect("the test font builds"));
    let (mut app, id) = editing("\u{628}");
    app.session.select_tool("select", Default::default()).unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("text.setRangeStyle", json!({"id": id, "font": ALIASED_JOINING_FAMILY, "style": "Unavailable Style"})).unwrap();
    app.ui.status.clear();

    activate(&mut app, GlyphCell::Char('\u{FE91}'));

    assert_eq!(plain_of(&app, id.as_u64().unwrap()), "\u{628}\u{628}");
    assert!(app.ui.status.contains("Unavailable Style is drawn in"), "{}", app.ui.status);
}

#[test]
fn glyph_insertion_keeps_the_type_tools_caret_and_replaces_its_preedit() {
    use vectorcraft_text::test_fonts::{ALIASED_JOINING_FAMILY, aliased_joining_font};
    FontDb::global().add_font(aliased_joining_font().expect("the test font builds"));
    let (mut app, id) = editing("BB");
    app.run("text.setRangeStyle", json!({"id": id, "font": vectorcraft_text::FALLBACK_FAMILY, "style": "Regular"})).unwrap();
    let before = runs_of(&app, &id);
    let own = &before[0];
    let inserted = ("B".to_string(), format!("{ALIASED_JOINING_FAMILY} Regular"), own.2);
    app.ui.glyphs_font = Some((ALIASED_JOINING_FAMILY.to_string(), "Regular".to_string()));
    let copied = vectorcraft_doc::TextRun::new("B", CharStyle { font_family: vectorcraft_text::FALLBACK_FAMILY.into(), ..Default::default() });
    app.session.set_tool_option("copy", &json!([copied]));
    select(&mut app, 1, 1);
    activate(&mut app, GlyphCell::Char('B'));
    let surrounding = ("B".to_string(), own.1.clone(), own.2);
    let after = [surrounding.clone(), inserted, surrounding];
    assert_eq!(runs_of(&app, &id), after, "the copied character's font does not affect insertion");
    crate::panels::character::end_typing(&mut app);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(runs_of(&app, &id), before);
    assert_eq!(app.session.tool_options()["caret"], json!(1));
    app.run("edit.redo", json!({})).unwrap();
    assert_eq!(runs_of(&app, &id), after);
    assert_eq!(app.session.tool_options()["caret"], json!(2));

    app.run("edit.undo", json!({})).unwrap();
    let view = app.view_info();
    app.session.tool_preedit("xy", None, view).unwrap();
    assert_eq!(plain_of(&app, id.as_u64().unwrap()), "BxyB");
    assert_eq!(app.session.tool_options()["composing"], json!(true));
    activate(&mut app, GlyphCell::Char('B'));
    assert_eq!(runs_of(&app, &id), after);
    assert_eq!(app.session.tool_options()["composing"], json!(false));
}

/// An insertion in the same font keeps the text's variable font settings and joins the typing session.
#[test]
fn a_character_in_the_texts_own_font_keeps_its_variable_axes() {
    use vectorcraft_text::test_fonts::{UNLISTED_VARIABLE_FAMILY, unlisted_variable_font};
    FontDb::global().add_font(unlisted_variable_font().expect("the test font builds"));
    let (mut app, id) = editing("a");
    app.run("text.setRangeStyle", json!({"id": id, "font": UNLISTED_VARIABLE_FAMILY, "fontAxes": {"wght": 650}})).unwrap();
    app.ui.glyphs_font = Some((UNLISTED_VARIABLE_FAMILY.to_string(), "Regular".to_string()));
    select(&mut app, 1, 1);
    let undo = undo_len(&app);
    let v = app.view_info();
    app.session.tool_text("a", v).unwrap();
    activate(&mut app, GlyphCell::Char('l'));
    crate::panels::character::end_typing(&mut app);
    assert_eq!(undo_len(&app), undo + 1, "the typing and the character share one undo step");
    let NodeKind::Text(text) = &app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind else { panic!("text") };
    assert_eq!(text.runs.len(), 1, "one style");
    assert_eq!((text.runs[0].text.as_str(), text.runs[0].style.font_axes["wght"]), ("aal", 650.0));
}

/// The panel lists, for Entire Font and for every category of a face, the cells of the face's own character list: the encoded
/// characters, then the glyphs no character maps. This holds across a change of face back and forth and for a font with no `cmap`.
#[test]
fn the_grid_lists_the_same_cells_from_the_character_list_read_once() {
    use vectorcraft_text::test_fonts::{CATEGORIES_FAMILY, CMAPLESS_FAMILY, categories_font, cmapless_font};

    /// The cells a face's character list gives: for a category, its glyphs mapped by a character first, then the rest; for
    /// Entire Font, every character and the unencoded glyphs.
    fn expected(face: &vectorcraft_text::FontFace, category: Option<usize>) -> Vec<GlyphCell> {
        match category.and_then(|i| face.glyph_categories().get(i)) {
            Some(c) => {
                let wanted: std::collections::HashSet<u32> = c.glyphs.iter().copied().collect();
                let mut mapped: std::collections::HashSet<u32> = std::collections::HashSet::new();
                let chars: Vec<GlyphCell> = listed_chars(face)
                    .into_iter()
                    .filter(|(_, g)| wanted.contains(g) && mapped.insert(*g))
                    .map(|(c, _)| GlyphCell::Char(c))
                    .collect();
                let rest = c.glyphs.iter().copied().filter(|g| !mapped.contains(g)).map(GlyphCell::Glyph);
                chars.into_iter().chain(rest).collect()
            }
            None => listed_chars(face)
                .into_iter()
                .map(|(c, _)| GlyphCell::Char(c))
                .chain(face.unencoded_glyphs().iter().map(|g| GlyphCell::Glyph(*g)))
                .collect(),
        }
    }

    let db = FontDb::global();
    db.add_font(categories_font().expect("the categories test font builds"));
    db.add_font(cmapless_font().expect("the cmapless test font builds"));
    let (mut app, _) = editing("a");
    let faces = [
        (vectorcraft_text::FALLBACK_FAMILY, "Regular"),
        ("Inter", "Regular"),
        (CATEGORIES_FAMILY, "Regular"),
        (vectorcraft_text::FALLBACK_FAMILY, "Regular"),
        (CMAPLESS_FAMILY, "Regular"),
        ("JetBrains Mono", "Regular"),
    ];
    let categories = db.face(CATEGORIES_FAMILY, "Regular").expect("the categories face");
    assert!(!categories.glyph_categories().is_empty(), "the test font has categories");
    let none = db.face(CMAPLESS_FAMILY, "Regular").expect("the cmapless face");
    assert!(none.mapped_chars().is_empty(), "no character is mapped");
    for (family, style) in faces {
        let face = db.face(family, style).unwrap_or_else(|| panic!("{family} {style} is loaded"));
        app.ui.glyphs_font = Some((family.to_string(), style.to_string()));
        assert_eq!(listed(&mut app, "Entire Font"), expected(&face, None), "{family} Entire Font");
        let ids = source(&mut app).categories(family, style);
        for (i, c) in face.glyph_categories().iter().enumerate() {
            let id = &ids.get(i).unwrap_or_else(|| panic!("{family}: category {:?} is listed", c.kind)).0;
            assert_eq!(listed(&mut app, id), expected(&face, Some(i)), "{family} {:?}", c.kind);
        }
    }
    // Entire Font lists every glyph of a font with no `cmap` by glyph id.
    app.ui.glyphs_font = Some((CMAPLESS_FAMILY.to_string(), "Regular".to_string()));
    let list = listed(&mut app, "Entire Font");
    assert!(list.iter().all(|c| matches!(c, GlyphCell::Glyph(_))), "no character is listed");
    assert!(!list.is_empty(), "the glyphs are listed by glyph id");
}

/// The name a glyph-id cell shows, as the grid names it.
fn glyph_cell_name(face: &vectorcraft_text::FontFace, gid: u32) -> String {
    let name = face.glyph_name(gid).unwrap_or_else(|| format!("gid {gid}"));
    format!("{name}, glyph {gid}")
}

/// A right-click on an encoded cell offers Insert Glyph, and choosing it inserts that character in one undo step.
#[test]
fn right_clicking_a_glyph_cell_offers_insert_glyph() {
    use vectorcraft_text::test_fonts::{ALIASED_JOINING_FAMILY, aliased_joining_font};
    FontDb::global().add_font(aliased_joining_font().expect("the test font builds"));
    let (mut app, id) = editing("a");
    let id = id.as_u64().unwrap();
    app.run("text.setRangeStyle", json!({"id": id, "font": ALIASED_JOINING_FAMILY})).unwrap();
    select(&mut app, 1, 1);
    crate::panels::character::end_typing(&mut app);
    app.ui.glyphs_font = Some((ALIASED_JOINING_FAMILY.to_string(), "Regular".to_string()));
    let undo = undo_len(&app);
    let mut panel = crate::tests::panel_harness::Panel::new(app, super::show);
    panel.secondary_click("B, U+0042");
    assert!(panel.menu_item_enabled("Insert Glyph"));
    assert!(!panel.shows("Apply Alternate"), "a character cell offers Insert Glyph");
    panel.click_menu_item("Insert Glyph");
    {
        let mut app = panel.app();
        crate::panels::character::end_typing(&mut app);
    }
    let app = panel.app();
    assert_eq!(plain_of(&app, id), "aB");
    assert_eq!(undo_len(&app), undo + 1, "one undo step");
    drop(app);
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(plain_of(&panel.app(), id), "a");
}

/// The context menu inserts an unencoded ligature at the caret in one undo step.
#[test]
fn right_clicking_an_unencoded_ligature_offers_insert_glyph() {
    let (mut app, id, face) = typed_ligatures("ab", &[]);
    let glyph = sans('W');
    let name = glyph_cell_name(&face, glyph);
    select(&mut app, 1, 1);
    let undo = undo_len(&app);
    let mut panel = crate::tests::panel_harness::Panel::new(app, super::show);
    panel.secondary_click(&name);
    assert!(panel.menu_item_enabled("Insert Glyph"));
    panel.click_menu_item("Insert Glyph");
    let mut app = panel.app();
    let node = id.as_u64().unwrap();
    assert_eq!(plain_of(&app, node), "a/m5b");
    assert_eq!(glyph_ids(&app, &id), [sans('a'), glyph, sans('b')]);
    assert_eq!(undo_len(&app), undo + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(plain_of(&app, node), "ab");
}

/// In Alternates for Selection a right-click offers Apply Alternate in one undo step.
#[test]
fn right_clicking_an_alternate_cell_offers_apply_alternate() {
    use vectorcraft_text::test_fonts::{JOINING_ALTERNATES_FAMILY, joining_alternates_font, source_sans_gid, thai_font};
    FontDb::global().add_font(joining_alternates_font().expect("the test font builds"));
    let g = |c| u32::from(source_sans_gid(c).expect("a glyph"));
    let (mut app, id) = editing("\u{628}\u{62A}\u{646}");
    let id = id.as_u64().unwrap();
    app.run("text.setRangeStyle", json!({"id": id, "font": JOINING_ALTERNATES_FAMILY})).unwrap();
    select(&mut app, 2, 4);
    show_category(&mut app, "Alternates for Selection");
    let list = listed(&mut app, "Alternates for Selection");
    let GlyphCell::Glyph(gid) = list[2] else { panic!("an alternate is a glyph") };
    let face = FontDb::global().face(JOINING_ALTERNATES_FAMILY, "Regular").expect("the test face");
    let name = glyph_cell_name(&face, gid);
    let undo = undo_len(&app);
    let mut panel = crate::tests::panel_harness::Panel::new(app, super::show);
    panel.secondary_click(&name);
    assert!(panel.menu_item_enabled("Apply Alternate"));
    assert!(!panel.shows("Insert Glyph"), "an alternate cell offers Apply Alternate");
    // Registering a different family between the menu's opening and the click
    // must leave its glyph-ID target valid.
    let unrelated = thai_font("VectorCraft Glyph Menu Unrelated Fixture", true).expect("the unrelated test font builds");
    assert!(FontDb::global().add_font(unrelated) > 0);
    panel.frame();
    assert!(panel.menu_item_enabled("Apply Alternate"));
    panel.click_menu_item("Apply Alternate");
    let app = panel.app();
    assert_eq!(undo_len(&app), undo + 1, "one undo step");
    assert_eq!(glyph_ids(&app, &json!(id)), [g('B'), g('x'), g('M')]);
    drop(app);
    panel.app().run("edit.undo", json!({})).unwrap();
    assert_eq!(glyph_ids(&panel.app(), &json!(id)), [g('B'), g('u'), g('M')]);
}

/// A glyph a double-click would only explain has a disabled menu item, and choosing it changes nothing.
#[test]
fn a_glyph_that_cannot_be_applied_disables_the_menu_item() {
    use vectorcraft_text::test_fonts::{JOINING_ALTERNATES_FAMILY, joining_alternates_font, source_sans_gid};
    FontDb::global().add_font(joining_alternates_font().expect("the test font builds"));
    let (mut app, id) = editing("\u{0627}");
    let id = id.as_u64().unwrap();
    app.run("text.setRangeStyle", json!({"id": id, "font": JOINING_ALTERNATES_FAMILY})).unwrap();
    select(&mut app, 0, 2);
    show_category(&mut app, "stylisticAlternates");
    let gid = u32::from(source_sans_gid('w').expect("a glyph"));
    let face = FontDb::global().face(JOINING_ALTERNATES_FAMILY, "Regular").expect("the test face");
    assert!(cell_info(&mut app, GlyphCell::Glyph(gid)).dimmed, "w is not an alternate of alef");
    let name = glyph_cell_name(&face, gid);
    let (undo, status, plain) = (undo_len(&app), app.ui.status.clone(), glyph_ids(&app, &json!(id)));
    let mut panel = crate::tests::panel_harness::Panel::new(app, super::show);
    panel.secondary_click(&name);
    assert!(!panel.menu_item_enabled("Apply Alternate"));
    panel.click_menu_item("Apply Alternate");
    let app = panel.app();
    assert_eq!(glyph_ids(&app, &json!(id)), plain);
    assert_eq!(undo_len(&app), undo);
    assert_eq!(app.ui.status, status);
}

/// The font list offers the font menus' families without the composite fonts, and still names a
/// family the menus leave out while the panel shows it.
#[test]
fn the_font_list_offers_the_font_menus_families() {
    let names = |list: &[&str]| list.iter().map(|f| f.to_string()).collect::<Vec<_>>();
    let menu = names(&["Zeta Mixed", "Inter", "Source Sans 3"]);
    let composites = names(&["Zeta Mixed"]);
    assert_eq!(glyph_families(&menu, &composites, "inter"), names(&["Inter", "Source Sans 3"]));
    assert_eq!(glyph_families(&menu, &composites, ".Hidden UI"), names(&["Inter", "Source Sans 3", ".Hidden UI"]));
    assert_eq!(glyph_families(&menu, &composites, ""), names(&["Inter", "Source Sans 3"]));
    assert!(matches!(glyph_families(&menu, &[], "inter"), Cow::Borrowed(families) if families == menu.as_slice()));
    assert_eq!(glyph_families(&menu, &[], ".Hidden UI"), names(&["Zeta Mixed", "Inter", "Source Sans 3", ".Hidden UI"]));
}

/// Font warnings survive presentation-form normalization, but successful available-font insertions stay quiet.
#[test]
fn type_tool_glyph_insertion_reports_font_substitution() {
    use vectorcraft_text::test_fonts::{ALIASED_JOINING_FAMILY, aliased_joining_font};
    FontDb::global().add_font(aliased_joining_font().expect("the test font builds"));
    for real_time in [false, true] {
        let (mut app, id) = editing("x");
        app.session.prefs.real_time_drawing = real_time;
        select(&mut app, 1, 1);
        app.ui.glyphs_font = Some(("Unavailable Glyph Family 11735".into(), "Regular".into()));
        let reply = insert(&mut app, 'B').unwrap();
        assert!(reply["warning"].as_str().unwrap().contains("Unavailable Glyph Family 11735"));
        assert_eq!(reply["warningDetails"], json!([reply["warning"]]));
        assert!(app.ui.status.contains("Unavailable Glyph Family 11735"), "{}", app.ui.status);
        let face = FontDb::global().face(ALIASED_JOINING_FAMILY, "Regular").unwrap();
        insert_character(&mut app, &face, '\u{FE91}', None);
        assert!(app.ui.status.contains("Unavailable Glyph Family 11735"), "{}", app.ui.status);
        assert!(!app.ui.status.contains("instead of a presentation form"));
        crate::panels::character::end_typing(&mut app);
        assert_eq!(plain_of(&app, id.as_u64().unwrap()), "xB\u{628}");

        app.ui.glyphs_font = Some((ALIASED_JOINING_FAMILY.into(), "Regular".into()));
        app.ui.status.clear();
        let reply = insert(&mut app, 'B').unwrap();
        assert!(reply.get("warning").is_none(), "{reply}");
        assert!(app.ui.status.is_empty(), "{}", app.ui.status);
        crate::panels::character::end_typing(&mut app);

        app.run("text.setRangeStyle", json!({"id": id, "font": ALIASED_JOINING_FAMILY, "style": "Unavailable Glyph Style"})).unwrap();
        app.ui.glyphs_font = None;
        app.ui.status.clear();
        activate(&mut app, GlyphCell::Char('\u{FE91}'));
        assert!(app.ui.status.contains("Unavailable Glyph Style is drawn in"), "{}", app.ui.status);
        assert!(!app.ui.status.contains("instead of a presentation form"));
    }
}

/// A rejected insertion preserves its error and document, and editing resumes after the busy state ends.
#[test]
fn type_tool_glyph_insertion_failure_preserves_the_error() {
    for family in ["Unavailable Glyph Family 11735", vectorcraft_text::FALLBACK_FAMILY] {
        let (mut app, id) = editing("x");
        app.run("text.setRangeStyle", json!({"id": id, "font": vectorcraft_text::FALLBACK_FAMILY, "style": "Regular"})).unwrap();
        app.ui.glyphs_font = Some((family.into(), "Regular".into()));
        app.session.script_frames = true;
        app.session.execute("script.run", &json!({"source": "1", "name": "glyph-insertion-test.js"})).unwrap();
        assert!(app.session.script_running());
        // Starting a script resets the editor; restore its caret to exercise the caret failure path.
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 1, "caret": 1}));
        assert!(app.session.tool_wants_text());
        assert!(insert(&mut app, 'B').is_none());
        assert_eq!(app.ui.status, vectorcraft_engine::EngineError::Busy.to_string());
        assert_eq!(plain_of(&app, id.as_u64().unwrap()), "x");
        assert!(app.session.script_abandon());
        app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": 1, "caret": 1}));
        let view = app.view_info();
        app.session.tool_text("B", view).unwrap();
        assert_eq!(plain_of(&app, id.as_u64().unwrap()), "xB");
        assert!(runs_of(&app, &id).iter().all(|(_, font, _)| !font.contains("Unavailable Glyph Family 11735")));
    }
}

/// A glyph follows the text just typed in the same undo step, with Real-time Drawing on and off.
#[test]
fn glyph_insertion_after_typing_preserves_text_and_undo() {
    for real_time in [false, true] {
        let (mut app, id) = editing("x");
        app.session.prefs.real_time_drawing = real_time;
        select(&mut app, 1, 1);
        let before = undo_len(&app);
        let view = app.view_info();
        app.session.tool_text("y", view).unwrap();
        insert(&mut app, 'z').unwrap();
        crate::panels::character::end_typing(&mut app);
        assert_eq!(plain_of(&app, id.as_u64().unwrap()), "xyz");
        assert_eq!(undo_len(&app), before + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(plain_of(&app, id.as_u64().unwrap()), "x");
    }
}

/// Encoded and unencoded glyphs replace marked text with Real-time Drawing off.
#[test]
fn glyph_insertion_replaces_preedit() {
    for (cell, expected, drawn) in [(GlyphCell::Char('z'), "aza", sans('z')), (GlyphCell::Glyph(sans('W')), "a/m5a", sans('W'))] {
        let (mut app, id, _) = typed_ligatures("aba", &[]);
        app.session.prefs.real_time_drawing = false;
        select(&mut app, 1, 2);
        let before = undo_len(&app);
        let view = app.view_info();
        app.session.tool_preedit("xy", None, view).unwrap();
        let node = id.as_u64().unwrap();
        assert_eq!(plain_of(&app, node), "axya");
        activate(&mut app, cell);
        crate::panels::character::end_typing(&mut app);
        assert_eq!(plain_of(&app, node), expected);
        assert_eq!(glyph_ids(&app, &id), [sans('a'), drawn, sans('a')]);
        assert!(!app.session.tool_composing());
        assert_eq!(undo_len(&app), before + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(plain_of(&app, node), "aba");
    }
}

/// Explicit and implicit choices of the text's font preserve its instance, even with an unavailable style.
#[test]
fn matching_panel_font_preserves_variable_axes_with_an_unavailable_style() {
    use vectorcraft_text::test_fonts::{ALIASED_JOINING_FAMILY, UNLISTED_VARIABLE_FAMILY, aliased_joining_font, unlisted_variable_font};
    let db = FontDb::global();
    db.add_font(unlisted_variable_font().expect("the test font builds"));
    db.add_font(aliased_joining_font().expect("the test font builds"));
    for append in [false, true] {
        for explicit in [false, true] {
            for style in ["Regular", "Unavailable Style"] {
                let (mut app, id) = editing("a");
                app.run("text.setRangeStyle", json!({"id": id, "font": UNLISTED_VARIABLE_FAMILY, "style": style, "fontAxes": {"wght": 650}}))
                    .unwrap();
                if explicit {
                    app.ui.glyphs_font = Some((UNLISTED_VARIABLE_FAMILY.to_uppercase(), style.to_uppercase()));
                }
                if append {
                    app.session.select_tool("select", Default::default()).unwrap();
                    app.run("select.set", json!({"ids": [id]})).unwrap();
                } else {
                    select(&mut app, 1, 1);
                }
                let reply = insert(&mut app, 'l').unwrap();
                crate::panels::character::end_typing(&mut app);
                let NodeKind::Text(text) = &app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind else {
                    panic!("text")
                };
                assert_eq!(text.plain_text(), "al");
                assert_eq!(text.runs.len(), 1, "{append} {explicit} {style}: the instance stays unchanged");
                assert_eq!(text.runs[0].style.font_axes.get("wght"), Some(&650.0));
                assert_eq!(reply.get("warning").is_some(), style != "Regular", "{reply}");

                // A genuinely different panel font uses its own default instance and closest style.
                app.ui.glyphs_font = Some((ALIASED_JOINING_FAMILY.into(), style.into()));
                app.ui.status.clear();
                let reply = insert(&mut app, 'B').unwrap();
                crate::panels::character::end_typing(&mut app);
                let NodeKind::Text(text) = &app.session.active().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().kind else {
                    panic!("text")
                };
                let inserted = text.runs.last().unwrap();
                assert_eq!(inserted.style.font_family, ALIASED_JOINING_FAMILY);
                assert_eq!(inserted.style.font_style, "Regular");
                assert!(inserted.style.font_axes.is_empty());
                assert!(reply.get("warning").is_none(), "the available face shown in the panel is used: {reply}");
                assert!(app.ui.status.is_empty(), "{}", app.ui.status);
            }
        }
    }
}
