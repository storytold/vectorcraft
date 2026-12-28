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
/// written list, a form's values.
#[test]
fn rows_that_belong_together_share_a_line_with_room_for_both() {
    let mesh = json!({"rows": 4, "cols": 4, "appearance": "flat", "highlight": 100});
    for (label, command, params, left, right) in [
        ("Create Gradient Mesh…", "object.mesh.create", mesh, "Rows", "Columns"),
        ("Ellipse…", "effect.dialog", json!({"effect": "convertToShape.ellipse"}), "Extra W", "Extra H"),
        ("Transform Each…", "object.transformEach", json!({}), "Transform Objects", "Transform Patterns"),
        ("Rectangular Grid Tool Options", "tool.options", json!({"tool": "rectangularGrid"}), "Width", "Height"),
    ] {
        assert!(on_one_line(&texts_at(1200.0, label, command, &params), left, right), "{command}: `{right}` after `{left}` in a wide window");
        let narrow = texts_at(420.0, label, command, &params);
        assert!(!on_one_line(&narrow, left, right), "{command}: `{left}` and `{right}` on a line each in a narrow window");
        let (upper, lower) = (all(&narrow, left), all(&narrow, right));
        assert!(upper.iter().any(|a| lower.iter().any(|b| a.bottom() <= b.top())), "{command}: `{left}` above `{right}`");
    }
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

/// Scroll the wheel down over `at` in small steps, far enough to reach the end of a window; the texts [`seen`] on
/// the way.
fn scroll_down(h: &mut Window, screen: Rect, at: Pos2) -> Vec<(String, Rect)> {
    let mut found = vec![];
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
            let scrolled = scroll_down(&mut h, screen, at);
            let end = seen(&h, screen);
            let reached = |label: &str| top.iter().chain(&scrolled).any(|(s, _)| s == label);
            for label in labels {
                if !reached(label) {
                    wrong.push(format!("{name} at {height}: {label} cannot be scrolled into view: {top:?} {end:?}"));
                }
            }
            let row_reached = |row: &str| top.iter().chain(&scrolled).any(|(s, _)| s.contains(row));
            if rows_seen && !rows.iter().any(|r| row_reached(r)) {
                wrong.push(format!("{name} at {height}: its lists or rows cannot be scrolled into view: {top:?} {end:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
