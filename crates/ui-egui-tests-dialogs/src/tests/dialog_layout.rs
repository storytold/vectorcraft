//! Where the parameter dialogs draw their rows: option rows stand beside or under the choice they belong to, and
//! every check box and picker shows its name.

use egui::{Pos2, Rect};
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_ui_egui::testing::steps::AppSteps;

use crate::VectorcraftApp;

include!("../../../ui-egui/src/tests/support/tests/dialog_layout.rs");

/// The texts the window paints with `command` run, each with where it was drawn, a field label's colon left off.
fn texts(command: &str, params: Value) -> Vec<(String, Rect)> {
    let mut h = window();
    crate::menus::invoke(h.state_mut(), command, params);
    for _ in 0..6 {
        step(&mut h);
    }
    drawn(&h)
}

/// The texts the window's last frame painted, as [`texts`] gives them.
fn drawn(h: &Window) -> Vec<(String, Rect)> {
    crate::tests_labels::text_shapes(h.output())
        .into_iter()
        .map(|(t, transform)| (t.galley.text().trim().trim_end_matches(':').to_owned(), transform * t.visual_bounding_rect()))
        .collect()
}

/// Where each painted `label` was drawn, top to bottom.
fn all(texts: &[(String, Rect)], label: &str) -> Vec<Rect> {
    let mut found: Vec<Rect> = texts.iter().filter(|(t, _)| t == label).map(|(_, r)| *r).collect();
    found.sort_by(|a, b| a.top().total_cmp(&b.top()));
    found
}

/// The one painted `label`.
fn one(texts: &[(String, Rect)], label: &str) -> Rect {
    let found = all(texts, label);
    assert_eq!(found.len(), 1, "`{label}` drawn {} times in {:?}", found.len(), texts.iter().map(|t| &t.0).collect::<Vec<_>>());
    found[0]
}

/// `b` stands on `a`'s line, to its right.
fn beside(a: Rect, b: Rect) -> bool {
    (a.center().y - b.center().y).abs() < a.height() / 2.0 && b.left() > a.right()
}

/// The Transform effect names its Reflect X, Reflect Y and Random check boxes.
#[test]
fn the_transform_effect_names_its_reflect_options() {
    let shown = texts("effect.dialog", json!({"effect": "distort.transform"}));
    for label in ["Reflect X", "Reflect Y", "Random"] {
        one(&shown, label);
    }
}

/// Transform Each names its reference point picker.
#[test]
fn transform_each_names_its_reference_point() {
    let shown = texts("object.transformEach", json!({}));
    one(&shown, "Reference Point");
}

/// Smart Punctuation draws Replace In once, over its two choices.
#[test]
fn smart_punctuation_names_its_scope_once() {
    let shown = texts("type.smartPunctuation", json!({}));
    let heading = one(&shown, "Replace In");
    for choice in ["Selected Text Only", "Entire Document"] {
        assert!(heading.bottom() <= one(&shown, choice).top(), "`{choice}` under Replace In");
    }
}

/// Rearrange All Artboards draws and names its Move Artwork with Artboard check box, beside Options.
#[test]
fn rearrange_artboards_names_its_move_artwork_check_box() {
    const NAME: &str = "Move Artwork with Artboard";
    let mut h = window();
    let (id, params) = crate::menus::click_target("Rearrange All Artboards…", "artboard.rearrange", &Value::Null);
    crate::menus::invoke(h.state_mut(), &id, params);
    for _ in 0..6 {
        step(&mut h);
    }
    let shown = drawn(&h);
    let caption = one(&shown, NAME);
    assert!(all(&shown, "Options").into_iter().any(|options| beside(options, caption)), "`{NAME}` beside Options");
    assert_eq!(h.query_all_by_role_and_label(egui::accesskit::Role::CheckBox, NAME).count(), 1, "one check box named `{NAME}`");
}

/// The effects that take a texture file caption its path row with what the row holds.
#[test]
fn texture_effects_caption_their_file_row() {
    for effect in ["distort.glass", "texture.texturizer", "artistic.roughPastels"] {
        let shown = texts("effect.dialog", json!({"effect": effect}));
        assert_eq!(all(&shown, "Texture File").len(), 1, "{effect}");
        assert!(shown.iter().all(|(t, _)| !t.contains("Load Texture")), "{effect}");
    }
}

/// Roughen's Relative and Absolute stand on one line, and so do Smooth and Corner.
#[test]
fn roughen_puts_each_choice_on_one_line() {
    let shown = texts("effect.dialog", json!({"effect": "distort.roughen"}));
    assert!(beside(one(&shown, "Relative"), one(&shown, "Absolute")), "Relative, then Absolute on its line");
    // The Properties panel also shows a Corner row; the dialog's Corner is the one on Smooth's line.
    let smooth = one(&shown, "Smooth");
    assert!(all(&shown, "Corner").into_iter().any(|corner| beside(smooth, corner)), "Smooth, then Corner on its line");
}

/// The raster settings put White and Transparent on the line of their Background caption.
#[test]
fn raster_backgrounds_stand_on_the_line_of_their_caption() {
    for (command, params) in [("effect.dialog", json!({"effect": "rasterize"})), ("document.rasterEffectsSettings", json!({}))] {
        let shown = texts(command, params);
        assert!(beside(one(&shown, "Background"), one(&shown, "White")), "{command}: Background, then White");
        assert!(beside(one(&shown, "White"), one(&shown, "Transparent")), "{command}: White, then Transparent on its line");
    }
}

/// The Corners dialog's Relative and Absolute stand on one line.
#[test]
fn corners_puts_relative_and_absolute_on_one_line() {
    let shown = texts("ui.corners", json!({}));
    assert!(beside(one(&shown, "Relative"), one(&shown, "Absolute")), "Relative, then Absolute on its line");
}

/// The texts painted with the menu row `label` of `command` clicked in a window `width` points wide.
fn texts_at(width: f32, label: &str, command: &str, params: &Value) -> Vec<(String, Rect)> {
    let mut h = window_in(egui::vec2(width, 900.0));
    let (id, params) = crate::menus::click_target(label, command, params);
    crate::menus::invoke(h.state_mut(), &id, params);
    for _ in 0..6 {
        step(&mut h);
    }
    drawn(&h)
}

/// Whether some painted `right` stands on the line of a painted `left`, to its right.
fn on_one_line(texts: &[(String, Rect)], left: &str, right: &str) -> bool {
    all(texts, left).into_iter().any(|a| all(texts, right).into_iter().any(|b| beside(a, b)))
}

/// Two short rows that belong together share a line in a wide window, and stand one under the other, the first above,
/// where the dialog has no room for both. A dialog of each source of rows: a command's parameters, an effect's, a
/// written list.
#[test]
fn rows_that_belong_together_share_a_line_with_room_for_both() {
    let mesh = json!({"rows": 4, "cols": 4, "appearance": "flat", "highlight": 100});
    for (label, command, params, left, right) in [
        ("Create Gradient Mesh…", "object.mesh.create", mesh, "Rows", "Columns"),
        ("Ellipse…", "effect.dialog", json!({"effect": "convertToShape.ellipse"}), "Extra W", "Extra H"),
        ("Transform Each…", "object.transformEach", json!({}), "Transform Objects", "Transform Patterns"),
        ("Rectangular Grid Tool Options", "tool.options", json!({"tool": "rectangularGrid"}), "Width", "Height"),
        ("Dimension Tool Options", "tool.options", json!({"tool": "dimension"}), "Line Weight", "Line Type"),
    ] {
        assert!(on_one_line(&texts_at(1200.0, label, command, &params), left, right), "{command}: `{right}` after `{left}` in a wide window");
        let narrow = texts_at(420.0, label, command, &params);
        assert!(!on_one_line(&narrow, left, right), "{command}: `{left}` and `{right}` on a line each in a narrow window");
        let (upper, lower) = (all(&narrow, left), all(&narrow, right));
        assert!(upper.iter().any(|a| lower.iter().any(|b| a.bottom() <= b.top())), "{command}: `{left}` above `{right}`");
    }
}

/// Adjust Colors keeps its short check boxes Fill and Stroke on one line, also in a narrow window.
#[test]
fn adjust_colors_keeps_fill_and_stroke_on_one_line() {
    for width in [1200.0, 420.0] {
        let shown = texts_at(width, "Adjust Color Balance…", "ui.colorBalanceDialog", &json!({}));
        assert!(on_one_line(&shown, "Fill", "Stroke"), "in a window {width} wide");
    }
}

/// The window with `command`'s dialog open over a selected column graph, `width` points wide.
fn over_a_graph(width: f32, command: &str) -> Window {
    let mut h = window_in(egui::vec2(width, 900.0));
    h.state_mut().run("graph.create", json!({"type": "column", "x": 0, "y": 0, "width": 200, "height": 150, "csv": ",a,b\nQ1,1,2\nQ2,3,4"})).unwrap();
    crate::menus::invoke(h.state_mut(), command, json!({}));
    for _ in 0..6 {
        step(&mut h);
    }
    h
}

/// Adjust Colors shows its channels under their heading, from the edge where the heading starts, so the heading takes
/// no width from the sliders in a narrow window.
#[test]
fn adjust_colors_shows_its_channels_under_their_heading() {
    let shown = texts_at(420.0, "Adjust Color Balance…", "ui.colorBalanceDialog", &json!({}));
    let (heading, red) = (one(&shown, "Channels"), one(&shown, "Red"));
    assert!(heading.bottom() <= red.top(), "Red under Channels: {heading:?}, {red:?}");
    assert!((heading.left() - red.left()).abs() < 2.0, "Red starts where Channels does: {heading:?}, {red:?}");
}

/// The text fields of File Info end at one edge, and so do the fields of its Copyright box.
#[test]
fn file_info_fields_end_in_one_line() {
    let mut h = window();
    crate::menus::invoke(h.state_mut(), "ui.fileInfoDialog", json!({}));
    for _ in 0..6 {
        step(&mut h);
    }
    let end = |label: &str| h.get_by_label(label).rect().right();
    for (first, others) in [
        ("Document Title:", ["Author:", "Author Title:", "Description:", "Keywords:"].as_slice()),
        ("Copyright Info URL:", ["Copyright Status:", "Copyright Notice:"].as_slice()),
    ] {
        for label in others {
            assert!((end(label) - end(first)).abs() < 1.0, "`{label}` ends at {}, `{first}` at {}", end(label), end(first));
        }
    }
}

/// The captions in a box of Dimension Tool Options end in one column, and each color well has one.
#[test]
fn dimension_options_caption_their_colors_in_the_label_column() {
    let shown = texts_at(1200.0, "Dimension Tool Options", "tool.options", &json!({"tool": "dimension"}));
    // A caption of a box and a later one in the same column, each with its place among the captions that read the same.
    for (upper, lower) in [(("Line Weight", 0), ("Color", 0)), (("Line Weight", 1), ("Color", 1)), (("Font Style", 0), ("Color", 2))] {
        let at = |(label, nth): (&str, usize)| all(&shown, label)[nth];
        assert!((at(upper).right() - at(lower).right()).abs() < 2.0, "{lower:?} ends at {:?}, {upper:?} at {:?}", at(lower), at(upper));
    }
}

/// Graph Design keeps the whole labels of its buttons in a narrow window, and Graph Data keeps every control in it.
#[test]
fn graph_dialogs_keep_their_controls_in_a_narrow_window() {
    const WIDTH: f32 = 420.0;
    for (command, labels) in [
        ("graph.design", ["New Design", "Rename", "Delete Design", "Paste Design", "Select Unused"].as_slice()),
        ("graph.setData", ["Import Data…", "Transpose", "Switch x/y", "Revert", "Column Width"].as_slice()),
    ] {
        let h = over_a_graph(WIDTH, command);
        let shapes = crate::tests_labels::painted_shapes(&h.output().shapes);
        for label in labels {
            let (text, at, clip) = shapes
                .iter()
                .find_map(|(shape, transform, clip)| match shape {
                    egui::Shape::Text(t) if t.galley.text().trim().trim_end_matches(':') == *label => {
                        Some((t, *transform * t.visual_bounding_rect(), *clip))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{command}: `{label}` is drawn"));
            assert!(!text.galley.elided && clip.expand(1.0).contains_rect(at), "{command}: `{label}` is whole: {at:?} in {clip:?}");
        }
    }
}

/// In a narrow window Graph Data moves Column Width under Number of Decimals, and each caption keeps its number field on
/// its line.
#[test]
fn graph_data_keeps_number_fields_beside_their_captions() {
    for width in [420.0, 340.0, 280.0, 220.0] {
        let h = over_a_graph(width, "graph.setData");
        let shown = drawn(&h);
        for label in ["Number of Decimals", "Column Width"] {
            let caption = one(&shown, label);
            let field = h.get_by_role_and_label(egui::accesskit::Role::SpinButton, label).rect();
            assert!(beside(caption, field), "Graph Data at {width} points: `{label}` and its number field share a line: {caption:?}, {field:?}");
        }
        let (decimals, column_width) = (one(&shown, "Number of Decimals"), one(&shown, "Column Width"));
        assert!(column_width.top() > decimals.bottom(), "Graph Data at {width} points: Column Width under Number of Decimals");
    }
}

/// The captions of Graph Column's options end in one column.
#[test]
fn graph_column_options_share_a_label_column() {
    let shown = drawn(&over_a_graph(1200.0, "graph.column"));
    let column = one(&shown, "Each Design Represents").right();
    for label in ["Column Type", "For Fractions"] {
        assert!((one(&shown, label).right() - column).abs() < 2.0, "`{label}` ends at {column}");
    }
}

/// A 3D effect's dialog shows a slider on the line of its caption, on the Lighting page's light settings too.
#[test]
fn the_3d_dialogs_show_sliders_beside_their_captions() {
    let mut h = window();
    crate::menus::invoke(h.state_mut(), "effect.dialog", json!({"effect": "threeD.extrude"}));
    for _ in 0..6 {
        step(&mut h);
    }
    let beside_caption = |h: &Window, label: &str| {
        let caption = one(&drawn(h), label);
        h.query_all_by_role(egui::accesskit::Role::Slider).any(|slider| beside(caption, slider.rect()))
    };
    assert!(beside_caption(&h, "Depth"), "Depth's slider on its line");
    h.get_by_label("Lighting").click();
    for _ in 0..6 {
        step(&mut h);
    }
    assert!(beside_caption(&h, "Intensity"), "Intensity's slider on its line");
}

/// The three Convert to Shape effects ask for the width before the height, on one line, in absolute sizes too.
#[test]
fn convert_to_shape_asks_for_the_width_first() {
    for effect in ["convertToShape.rectangle", "convertToShape.roundedRectangle", "convertToShape.ellipse"] {
        let mut h = window();
        // The dialog opens on the values of the effect the object has.
        h.state_mut().run("effect.apply", json!({"effect": effect, "params": {"relative": false}})).unwrap();
        crate::menus::invoke(h.state_mut(), "effect.dialog", json!({"effect": effect, "index": 0}));
        for _ in 0..6 {
            step(&mut h);
        }
        assert!(on_one_line(&drawn(&h), "Width", "Height"), "{effect}: Width, then Height on its line");
    }
}

/// Create Screen Print Marks shows two opposite positions on each line, and each line starts where the others start.
#[test]
fn print_marks_show_opposite_positions_on_one_line() {
    let shown = texts_at(1200.0, "Create Screen Print Marks…", "addon.color.screenMarks", &json!({}));
    for (left, right) in
        [("Top Left", "Top Right"), ("Bottom Left", "Bottom Right"), ("Top Center", "Bottom Center"), ("Left Center", "Right Center")]
    {
        assert!(beside(one(&shown, left), one(&shown, right)), "`{left}`, then `{right}` on its line");
        assert!((one(&shown, left).left() - one(&shown, "Top Left").left()).abs() < 2.0, "`{left}` starts under Top Left");
    }
}

/// A line of two check boxes starts in the column of the check boxes that have a line of their own.
#[test]
fn a_line_of_check_boxes_starts_in_their_column() {
    let ink = json!({"remove": false, "percentage": 100, "fill": true, "stroke": true});
    let shown = texts_at(1200.0, "Overprint Black…", "edit.colors.overprintBlack", &ink);
    let alone = one(&shown, "Remove");
    let pair = all(&shown, "Fill").into_iter().find(|fill| all(&shown, "Stroke").into_iter().any(|stroke| beside(*fill, stroke)));
    let fill = pair.expect("Fill, then Stroke on its line");
    assert!((fill.left() - alone.left()).abs() < 2.0, "Fill starts under Remove: {fill:?}, {alone:?}");
}

/// Drop Shadow's color row stands under the Color choice, before Darkness, and the Darkness row under Darkness.
#[test]
fn drop_shadow_rows_stand_under_their_choice() {
    let shown = texts("effect.dialog", json!({"effect": "stylize.dropShadow"}));
    let mut order: Vec<(f32, &str)> = ["Color", "Darkness"].iter().flat_map(|l| all(&shown, l).into_iter().map(move |r| (r.top(), *l))).collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0));
    let labels: Vec<&str> = order.iter().map(|(_, l)| *l).collect();
    assert_eq!(labels, ["Color", "Color", "Darkness", "Darkness"], "each choice, then its row");
}

/// Tiling disables Gutter together with Copies per Sheet and preserves the grid setting.
#[test]
fn print_gutter_follows_copies_per_sheet_and_scaling() {
    let mut h = window();
    crate::menus::invoke(h.state_mut(), "file.print", json!({}));
    for _ in 0..6 {
        step(&mut h);
    }
    let ctx = h.ctx.clone();
    for (scaling, copies_per_sheet, enabled) in [("none", None, false), ("none", Some(true), true), ("tileFull", None, false), ("none", None, true)] {
        let dialogs = h.state_mut().dialogs().expect("the Print dialog is open");
        dialogs.with(|host| {
            let id = craft::automation::dialogs::dialog_id(host, &json!({"dialog": "top"})).unwrap();
            let mut settings = vec![("scaling".into(), json!(scaling))];
            if let Some(copies_per_sheet) = copies_per_sheet {
                settings.push(("copiesPerSheet".into(), json!(copies_per_sheet)));
            }
            host.set_json_fields(&ctx, id, &settings).unwrap();
        });
        step(&mut h);
        let input = h
            .query_all_by_role(egui::accesskit::Role::SpinButton)
            .find(|node| node.accesskit_node().label().is_some_and(|label| label.trim_end_matches(':') == "Gutter"))
            .expect("the Gutter input");
        assert_eq!(!input.accesskit_node().is_disabled(), enabled, "Gutter availability with {scaling} scaling");
    }
}

/// Print's Range field stands under the Range choice, before Ignore Artboards.
#[test]
fn print_range_stands_under_its_choice() {
    let shown = texts("file.print", json!({}));
    let ignore = one(&shown, "Ignore Artboards (all the art as one page)");
    let ranges = all(&shown, "Range");
    assert_eq!(ranges.len(), 2, "the choice and the field");
    assert!(ranges.iter().all(|r| r.bottom() <= ignore.top()), "the Range field before Ignore Artboards");
}

/// Export As's artboard range field is named Range for assistive technology, and the Range choice stays the only Range
/// drawn.
#[test]
fn export_as_names_its_range_field() {
    let mut h = window();
    crate::menus::invoke(h.state_mut(), "file.exportAs", json!({}));
    for _ in 0..6 {
        step(&mut h);
    }
    let fields: Vec<String> = h
        .query_all_by_role(egui::accesskit::Role::TextInput)
        .filter_map(|n| n.accesskit_node().label().map(|l| l.trim_end_matches(':').to_owned()))
        .collect();
    assert!(fields.iter().any(|l| l == "Range"), "no text field named Range in {fields:?}");
    let shown: Vec<(String, Rect)> = crate::tests_labels::text_shapes(h.output())
        .into_iter()
        .map(|(t, transform)| (t.galley.text().trim().trim_end_matches(':').to_owned(), transform * t.visual_bounding_rect()))
        .collect();
    one(&shown, "Range");
}

/// The texts painted wholly inside their clip and the screen, each with where it was drawn.
fn seen(h: &Window, screen: Rect) -> Vec<(String, Rect)> {
    let mut found = vec![];
    for (shape, transform, clip) in crate::tests_labels::painted_shapes(&h.output().shapes) {
        let egui::Shape::Text(t) = shape else { continue };
        let rect = transform * t.visual_bounding_rect();
        if clip.intersect(screen).expand(0.5).contains_rect(rect) {
            found.push((t.galley.text().trim().to_owned(), rect));
        }
    }
    found
}

/// Scroll the wheel down over `at` in small steps until `done` holds for the texts [`seen`] so far, or far enough to
/// reach the end of a window; the texts seen from the start on.
fn scroll_down(h: &mut Window, screen: Rect, at: Pos2, done: impl Fn(&[(String, Rect)]) -> bool) -> Vec<(String, Rect)> {
    let mut found = seen(h, screen);
    if done(&found) {
        return found;
    }
    h.input_mut().events.push(egui::Event::PointerMoved(at));
    for _ in 0..400 {
        h.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -10.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::default(),
            source: egui::MouseWheelSource::Unknown,
        });
        step(h);
        found.extend(seen(h, screen));
        if done(&found) {
            return found;
        }
    }
    for _ in 0..4 {
        step(h);
    }
    found.extend(seen(h, screen));
    found
}

#[test]
fn document_setup_scrolls_to_the_last_general_option_above_its_footer() {
    let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(1280.0, 220.0));
    let mut h = window_in(screen.size());
    h.state_mut().run("file.documentSetup", json!({})).unwrap();
    for _ in 0..6 {
        step(&mut h);
    }
    let top = seen(&h, screen);
    assert!(top.iter().any(|(text, _)| text == "OK"), "the footer is initially in reach");
    let at = top.iter().find(|(text, _)| text.trim_end_matches(':') == "Units").expect("the General tab's first row").1.center();
    h.input_mut().events.push(egui::Event::PointerMoved(at));
    for _ in 0..30 {
        h.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -20.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::default(),
            source: egui::MouseWheelSource::Unknown,
        });
        step(&mut h);
    }
    let end = seen(&h, screen);
    assert!(end.iter().any(|(text, _)| text == "Don't Fill Open Paths"), "the last option scrolls into view");
    assert!(end.iter().any(|(text, _)| text == "OK"), "the footer stays in reach");
}

/// Dialogs whose lists or rows fit themselves to the screen stay on a short screen with every
/// button and their lists in reach, by scrolling when their lists or rows are at their smallest.
#[test]
fn dialogs_on_a_short_screen_keep_their_buttons_and_rows_in_reach() {
    const SET: &str = "/Menus {\n /Edit {\n  /Acme\\ Undo { /Context 0 /Modifiers 11 /Represent 0 /Key 902 }\n }\n}\n";
    type Open = fn(&mut VectorcraftApp);
    // A dialog, how it opens, its buttons, text in its lists or rows, screen heights with whether that
    // text is then in reach, and the text the wheel turns over when the dialog shows it (else the middle of
    // the screen).
    type Case = (&'static str, Open, &'static [&'static str], &'static [&'static str], &'static [(f32, bool)], Option<&'static str>);
    let opens: [Case; 2] = [
        (
            "Import Shortcut Set",
            |app| {
                let data = vectorcraft_format::base64_encode(SET.as_bytes());
                app.run("ui.shortcutImportDialog", json!({"name": "Set.kys", "dataBase64": data})).unwrap();
            },
            &["Import as New Set", "Cancel Import"],
            &["Acme Undo"],
            &[(600.0, true), (400.0, true), (300.0, false)],
            None,
        ),
        (
            "Transform Each",
            |app| crate::menus::invoke(app, "object.transformEach", json!({})),
            &["OK", "Cancel", "Copy"],
            // The last row, which shows only once the body has scrolled to its end.
            &["Reference Point"],
            // The two shortest screens leave room for the dialog's title row, the stack gap between it and the rule,
            // the rule and the buttons, and at 132 for a row of the body as well.
            &[(200.0, true), (150.0, true), (132.0, true), (96.0, false)],
            // On a 132 pt screen the body starts below the middle of the screen.
            Some("Horizontal:"),
        ),
    ];
    // The Keyboard Shortcuts window behind Import Shortcut Set lists the language commands in their own
    // scripts, which need the craft-fonts faces. A craft-fonts checkout without a Gujarati face (the one
    // CI pins) draws the Gujarati name as a box: this test checks where rows stand, not glyph coverage.
    let has = |script: &str| vectorcraft_text::CRAFT_FONTS.iter().any(|f| f.has_script(script));
    let mut wrong = vec![];
    for (name, open, labels, rows, heights, aim) in opens {
        if name == "Import Shortcut Set" && !has("Deva") {
            eprintln!("skipped Import Shortcut Set: built without craft-fonts (set CRAFT_FONTS_DIR to a craft-fonts checkout to run it)");
            continue;
        }
        for &(height, rows_seen) in heights {
            let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(1280.0, height));
            let mut h = window_in(screen.size());
            if name == "Import Shortcut Set" && !has("Gujr") {
                h.ctx.set_missing_glyph_policy(egui::MissingGlyphPolicy::Tofu);
            }
            open(h.state_mut());
            for _ in 0..6 {
                step(&mut h);
            }
            let top = seen(&h, screen);
            let at = aim.and_then(|aim| top.iter().find(|(s, _)| s == aim)).map_or(screen.center(), |(_, r)| r.center());
            let reached = |found: &[(String, Rect)], label: &str| found.iter().any(|(s, _)| s == label);
            let rows_reached = |found: &[(String, Rect)]| !rows_seen || rows.iter().any(|row| found.iter().any(|(s, _)| s.contains(row)));
            let found = scroll_down(&mut h, screen, at, |found| labels.iter().all(|label| reached(found, label)) && rows_reached(found));
            let end = seen(&h, screen);
            for label in labels {
                if !reached(&found, label) {
                    wrong.push(format!("{name} at {height}: {label} cannot be scrolled into view: {top:?} {end:?}"));
                }
            }
            if !rows_reached(&found) {
                wrong.push(format!("{name} at {height}: its lists or rows cannot be scrolled into view: {top:?} {end:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
