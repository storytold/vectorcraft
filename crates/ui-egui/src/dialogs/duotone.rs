//! Duotone's dialog (Effect › Color Effects › Duotone…): a row per tone (on or off, its swatch or
//! process colour), the curve of the tone picked under Curve (the graph, its points as text and
//! the Reset buttons) and Skip Objects with Spot Colors.
//!
//! Fields: `tones` (the effect's, always [`MAX_TONES`] while the dialog is open, the ones after
//! the first off), `skipSpot`, and `__tone`, the tone whose curve shows.

use craft::behavior::ColumnWidth;
use craft::theme::Rgba;
use craft::ui::buttons::Button;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::Picture;
use craft::ui::form::Field;
use craft::ui::layout::empty_cell;
use craft::ui::layout_components::{Grid, Row, Stack};
use craft::ui::list::ThumbAspect;
use craft::ui::patterns::form_dialogs::{CustomContext, DialogFields, FieldValue, Param, ParamKind};
use craft::ui::pickers::Select;
use craft::ui::text::HexField;
use egui::{Response, Ui};
use serde_json::{Map, Value, json};
use vectorcraft_color::Color;
use vectorcraft_effects::addons::duotone::{MAX_TONES, tone_curve_points};

use super::effect_adjust::{curve_body, json_value};
// PLAN: assumed `EffectCx` is declared in `effect_params.rs` (ef.C3, effects-w4).
use super::effect_params::EffectCx;
use crate::panels::srgba;

/// A curve's text: linear, inverse.
const LINEAR: &str = "0,0 100,100";
const INVERSE: &str = "0,100 100,0";

/// The dialog-only field that holds the tone whose curve shows.
pub(super) const TONE: &str = "__tone";

/// A tone row's columns: its switch, color chip, swatch and hex value, each as wide as its widest cell.
const TONE_COLUMNS: [ColumnWidth; 4] = [ColumnWidth::Content; 4];

/// A tone's colour (black when it has none that reads).
fn tone_color(tone: &Value) -> Color {
    match tone.get("color") {
        Some(Value::String(s)) => Color::from_hex(s),
        Some(v @ Value::Object(_)) => serde_json::from_value(v.clone()).ok(),
        _ => None,
    }
    .unwrap_or(Color::BLACK)
}

/// Fills `params["tones"]` up to [`MAX_TONES`] with tones that are off, once, as the dialog opens:
/// the rows write only what the user edits.
pub(super) fn pad_tones(params: &mut Map<String, Value>) {
    let mut tones: Vec<Value> = params.get("tones").and_then(Value::as_array).cloned().unwrap_or_default();
    tones.truncate(MAX_TONES);
    while tones.len() < MAX_TONES {
        tones.push(json!({"color": "#000000", "curve": LINEAR, "active": false}));
    }
    params.insert("tones".into(), Value::Array(tones));
}

/// The key of the row that holds the tones.
pub(super) const TONES_ROW: &str = "tones";

/// The names of the tones, in order.
pub(super) fn tone_labels() -> [&'static str; MAX_TONES] {
    [tl!("Tone 1"), tl!("Tone 2"), tl!("Tone 3"), tl!("Tone 4")]
}

/// The tones in `fields`.
fn tones(fields: &DialogFields) -> Vec<Value> {
    match json_value(fields, "tones") {
        Some(Value::Array(tones)) => tones,
        _ => Vec::new(),
    }
}

/// The rows of the Duotone dialog: the tones, the curve of one of them and the option.
pub(super) fn params(cx: &EffectCx, _fields: &DialogFields) -> Vec<Param> {
    let swatches = cx.swatches.clone();
    let profiles = cx.profiles.clone();
    vec![
        Param::custom(TONES_ROW, tl!("Tones"), move |ui, fields, cx| profiles.scoped(|| tones_row(ui, fields, &swatches, cx))).full_width(),
        Param::section(tl!("Curve")),
        Param::custom(TONE, tl!("Curve"), |ui, fields, _| curve_rows(ui, fields)).companions(["tones"]).full_width(),
        Param::new("skipSpot", tl!("Skip Objects with Spot Colors"), ParamKind::bool(false)),
    ]
}

/// A row of cells per tone, so each control stands under the one above it; an edit writes the tones back.
fn tones_row(ui: &mut Ui, fields: &mut DialogFields, swatches: &[(String, Color, bool)], cx: &CustomContext) -> Response {
    let mut tones = tones(fields);
    let labels = tone_labels();
    // The first entry is a process colour, the rest are the document's swatches.
    let mut entries = vec![Entry::new(0usize, tl!("Process Color"))];
    entries.extend(swatches.iter().enumerate().map(|(k, (name, _, _))| Entry::new(k + 1, name.clone())));
    let mut changed = false;
    let shown = Grid::new(&TONE_COLUMNS).show(ui, |ui, _| {
        for (i, tone) in tones.iter_mut().enumerate().take(MAX_TONES) {
            changed |= tone_row(ui, (i, labels.get(i).copied().unwrap_or_default()), tone, swatches, &entries, cx);
        }
    });
    if changed {
        fields.set("tones", FieldValue::Json(Value::Array(tones)));
    }
    shown.output
}

/// Tone `i`'s (named `name`) cells of [`TONE_COLUMNS`]: its switch, color chip, swatch (or Process Color) and, as a
/// process color, its hex value. Returns whether it edited `tone`.
fn tone_row(
    ui: &mut Ui,
    (i, name): (usize, &'static str),
    tone: &mut Value,
    swatches: &[(String, Color, bool)],
    entries: &[Entry<usize>],
    cx: &CustomContext,
) -> bool {
    let color = tone_color(tone);
    let active = tone.get("active").and_then(Value::as_bool).unwrap_or(true);
    let swatch = tone.get("swatch").and_then(Value::as_str).filter(|s| !s.is_empty());
    let selected = swatch.and_then(|s| swatches.iter().enumerate().find(|(_, (name, _, _))| name == s));
    let picked = selected.map_or(0, |(k, _)| k + 1);
    let spot = selected.is_some_and(|(_, (_, _, spot))| *spot);
    let shown = srgba(&color);
    let chip = if !spot && matches!(color, Color::Rgb { .. } | Color::Lab { .. }) {
        egui::Color32::from(cx.drawn_color(shown))
    } else {
        egui::Color32::from(shown)
    };
    let hex = Rgba::from_hex(&format!("#{}", color.to_hex().trim_start_matches('#'))).unwrap_or(Rgba::BLACK);
    let (mut set_active, mut set_pick, mut set_hex) = (None, None, None);
    if let Some(on) = Checkbox::new(Bind::given(active)).label(name).id_salt(("tone-on", i)).show(ui).value() {
        set_active = Some(*on);
    }
    Picture::painter("", ThumbAspect::SQUARE, move |cx, rect| cx.data_shapes([egui::Shape::rect_filled(rect, 0.0, chip)])).show(ui);
    if let Some(k) = Select::new(name, Bind::given(picked), entries).id_salt(("tone-swatch", i)).show(ui).events.committed() {
        set_pick = Some(*k);
    }
    if picked == 0 {
        Field::new(name).side(HexField::hash_label()).id_salt(("tone-hex", i)).show(ui, |ui, _| {
            if let Some(c) = HexField::hex(name, Bind::given(hex)).id_salt(("tone-hex-digits", i)).show(ui).value() {
                set_hex = Some(*c);
            }
        });
    } else {
        empty_cell(ui);
    }
    let changed = set_active.is_some() || set_pick.is_some() || set_hex.is_some();
    let Some(t) = tone.as_object_mut() else { return false };
    if let Some(on) = set_active {
        t.insert("active".into(), json!(on));
    }
    if let Some(k) = set_pick {
        match k.checked_sub(1).and_then(|k| swatches.get(k)) {
            Some((name, c, _)) => {
                t.insert("swatch".into(), json!(name));
                t.insert("color".into(), serde_json::to_value(c).unwrap_or(Value::Null));
            }
            None => {
                t.remove("swatch");
            }
        }
    }
    if let Some(Rgba([r, g, b, _])) = set_hex {
        t.insert("color".into(), typed_color([r, g, b]));
        t.remove("swatch");
    }
    changed
}

/// The `color` of a tone whose hex field holds `rgb`, a display color as the field shows it: its hex code when the
/// document's RGB space gives those numbers that color, else the color in that space.
fn typed_color(rgb: [u8; 3]) -> Value {
    let color = Color::from_display_rgb(rgb.map(|v| f32::from(v) / 255.0));
    let [r, g, b] = rgb;
    if color == Color::rgb8(r, g, b) { json!(format!("#{r:02x}{g:02x}{b:02x}")) } else { json!(color) }
}

/// The picked tone's curve: which tone, the graph with its points as text, and Reset to Linear or to
/// Inverse.
fn curve_rows(ui: &mut Ui, fields: &mut DialogFields) -> Response {
    let picked = (fields.int(TONE).unwrap_or(0).max(0) as usize).min(MAX_TONES - 1);
    let mut tones = tones(fields);
    let pts = tone_curve_points(tones.get(picked).and_then(|t| t.get("curve")));
    let entries: Vec<Entry<usize>> = tone_labels().into_iter().enumerate().map(|(i, label)| Entry::new(i, label)).collect();
    let (mut set_tone, mut set_curve) = (None, None);
    let shown = Stack::new().fill_width().show(ui, |ui, _| {
        Field::new(tl!("Curve")).show(ui, |ui, _| {
            if let Some(i) = Select::new(tl!("Curve"), Bind::given(picked), &entries).id_salt("curve-tone").show(ui).events.committed() {
                set_tone = Some(*i);
            }
        });
        // PLAN: the sheet has Duotone call `curve_row(100, ..)`; that row reads a top-level key and a tone's curve lives inside `tones`, so the shared graph-and-text body is called.
        set_curve = curve_body(ui, 100, &pts).1;
        Row::new().show(ui, |ui, _| {
            for (label, curve) in [(tl!("Reset to Linear"), LINEAR), (tl!("Reset to Inverse"), INVERSE)] {
                if Button::new(label).id_salt(curve).show(ui).clicked() {
                    set_curve = Some(curve.to_owned());
                }
            }
        });
    });
    if let Some(i) = set_tone {
        fields.set(TONE, i as i64);
    }
    if let Some(curve) = set_curve
        && let Some(t) = tones.get_mut(picked).and_then(Value::as_object_mut)
    {
        t.insert("curve".into(), json!(curve));
        fields.set("tones", FieldValue::Json(Value::Array(tones)));
    }
    shown.output
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::VectorcraftApp;
    use crate::panels::c32;
    use crate::panels::color::printable_display;
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;
    use egui::{Key, Modifiers};
    use vectorcraft_doc::NodeId;
    use vectorcraft_effects::addons::duotone::DUOTONE;

    /// An app with a rectangle in a `mode` document, its Duotone effect's first tone on `color`.
    fn tones_app(color: Value, mode: &str) -> (VectorcraftApp, NodeId) {
        let mut app = crate::testing::windowed(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()));
        app.run("file.new", json!({"width": 200, "height": 200, "colorMode": mode})).unwrap();
        let id = NodeId(app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 80, "height": 50})).unwrap()["id"].as_u64().unwrap());
        app.run("swatch.new", json!({"name": "Ink", "color": "#e07020", "spot": true})).unwrap();
        app.run(
            "effect.apply",
            json!({"effect": DUOTONE, "item": null, "params": {"tones": [
                {"color": color, "curve": LINEAR, "active": true},
                {"color": "#654321", "curve": INVERSE, "active": false}
            ]}}),
        )
        .unwrap();
        (app, id)
    }

    fn panel(color: Value, mode: &str) -> (Panel, NodeId) {
        let (app, id) = tones_app(color, mode);
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(900.0, 900.0));
        (panel, id)
    }

    fn fields(app: &VectorcraftApp) -> Value {
        let id = app.effect_dialogs.effect.as_ref().unwrap().id;
        super::super::tests_warp::json_fields(app, id)
    }

    fn open(panel: &mut Panel) {
        panel.app().run("effect.dialog", json!({"effect": DUOTONE, "index": 0, "item": null})).unwrap();
        panel.frame();
    }

    fn chip_count(shapes: &[egui::Shape], fill: egui::Color32) -> usize {
        shapes.iter().filter(|shape| matches!(shape, egui::Shape::Rect(rect) if rect.fill == fill)).count()
    }

    #[test]
    fn tone_chip_draws_the_printable_color_in_cmyk() {
        let hex = "#0307fa";
        for mode in ["cmyk", "rgb"] {
            let (mut panel, id) = panel(json!(hex), mode);
            open(&mut panel);
            panel.frame();
            let color = Color::from_hex(hex).unwrap();
            let raw = c32(&color);
            let expected = if mode == "cmyk" {
                let printable = egui::Color32::from(printable_display(true, srgba(&color)));
                assert_ne!(printable, raw, "the process tone is outside the CMYK gamut");
                printable
            } else {
                raw
            };
            let (shapes, _) = panel.paint_at(1.0);
            assert_eq!(chip_count(&shapes, expected), 1, "the chip over a {mode} document");
            if mode == "cmyk" {
                assert_eq!(chip_count(&shapes, raw), 0, "the raw tone is absent from the painted chips");
            }
            assert_eq!(fields(&panel.app())["tones"][0]["color"], hex);
            let app = panel.app();
            let effect = &app.session.active().unwrap().doc.node(id).unwrap().appearance.effects[0];
            assert_eq!(effect.params["tones"][0]["color"], hex);
        }
    }

    #[test]
    fn open_tone_chip_follows_the_document_color_mode() {
        let hex = "#0307fa";
        let (mut panel, id) = panel(json!(hex), "rgb");
        let color = Color::from_hex(hex).unwrap();
        let raw = c32(&color);
        let printable = egui::Color32::from(printable_display(true, srgba(&color)));
        assert_ne!(raw, printable, "the process tone is outside the CMYK gamut");
        open(&mut panel);
        let (shapes, _) = panel.paint_at(1.0);
        assert_eq!(chip_count(&shapes, raw), 1, "the open dialog draws the RGB tone");

        panel.app().run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
        panel.frame();
        panel.frame();
        let (shapes, _) = panel.paint_at(1.0);
        assert_eq!(chip_count(&shapes, printable), 1, "the open dialog draws the printable tone");
        assert_eq!(chip_count(&shapes, raw), 0, "the RGB tone is absent from the painted chips");
        let app = panel.app();
        assert_eq!(fields(&app)["tones"][0]["color"], hex);
        let effect = &app.session.active().unwrap().doc.node(id).unwrap().appearance.effects[0];
        assert_eq!(effect.params["tones"][0]["color"], hex);
    }

    /// With another drawing in front, a tone's chip and hex field keep showing its color through its own drawing's
    /// profile.
    #[test]
    fn tones_show_through_their_own_drawings_profile() {
        use crate::tests::panel_harness::{behind_an_srgb_drawing, previews_of, shows_hex};
        use vectorcraft_color::cms;

        if !crate::testing::in_own_process("dialogs::duotone::tests::tones_show_through_their_own_drawings_profile") {
            return;
        }
        let tone = "#2a7b9d";
        let (mut panel, _) = panel(json!(tone), "rgb");
        panel.app().run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
        open(&mut panel);
        let [own, front] = behind_an_srgb_drawing(&mut panel.app(), Color::from_hex(tone).unwrap());
        panel.frame();
        panel.frame();
        assert_eq!([own, front].map(|color| previews_of(&mut panel, color)), [1, 0], "the tone's chip");
        assert_eq!([own, front].map(|color| shows_hex(&panel, color)), [true, false], "the tone's hex field");
    }

    /// A hex code typed in the window's first frame after another drawing came in front is read through the tone's own
    /// drawing.
    #[test]
    fn a_tone_typed_right_after_a_switch_reads_through_its_own_drawing() {
        use crate::tests::panel_harness::behind_an_srgb_drawing;
        use vectorcraft_color::cms;

        if !crate::testing::in_own_process("dialogs::duotone::tests::a_tone_typed_right_after_a_switch_reads_through_its_own_drawing") {
            return;
        }
        let mut panel = Panel::new(tones_app(json!("#123456"), "rgb").0, |app, ui| app.ui(ui));
        panel.room(egui::vec2(1440.0, 900.0));
        panel.app().run("edit.assignProfile", json!({"rgb": cms::DISPLAY_P3})).unwrap();
        open(&mut panel);
        let own = vectorcraft_engine::cmd::colormgmt::doc_cms(&panel.app().session.active().unwrap().doc);
        panel.click_role("Tone 1", Role::TEXT_INPUT);
        panel.key(Key::A, Modifiers::COMMAND);
        let typed = Color::from_hex("#2a7b9d").unwrap();
        behind_an_srgb_drawing(&mut panel.app(), typed);
        panel.frame_with(vec![egui::Event::Text("2a7b9d".into())]);
        let tone = tone_color(&fields(&panel.app())["tones"][0]);
        assert_eq!(cms::with_active(own, || tone.to_hex()), "#2a7b9d");
    }

    /// A hex code typed for a tone is the color the field and the chip then show, also where the document's RGB space
    /// gives those numbers another color.
    #[test]
    fn a_typed_tone_is_the_color_it_shows() {
        use vectorcraft_color::cms;

        if !crate::testing::in_own_process("dialogs::duotone::tests::a_typed_tone_is_the_color_it_shows") {
            return;
        }
        for profile in [cms::SRGB, cms::DISPLAY_P3] {
            let (mut panel, id) = panel(json!("#123456"), "rgb");
            panel.app().run("edit.assignProfile", json!({"rgb": profile})).unwrap();
            open(&mut panel);
            panel.click_role("Tone 1", Role::TEXT_INPUT);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("2a7b9d");
            panel.key(Key::Tab, Modifiers::NONE);
            assert_eq!(tone_color(&fields(&panel.app())["tones"][0]).to_hex(), "#2a7b9d", "{profile}: in the dialog");
            panel.click("OK");
            panel.frame();
            let app = panel.app();
            let effect = &app.session.active().unwrap().doc.node(id).unwrap().appearance.effects[0];
            assert_eq!(tone_color(&effect.params["tones"][0]).to_hex(), "#2a7b9d", "{profile}: in the effect");
        }
    }

    #[test]
    fn canceled_swatch_and_curve_choices_preserve_the_process_tone() {
        for commit in [false, true] {
            let (mut panel, id) = panel(json!("#123456"), "rgb");
            let original = panel.app().session.active().unwrap().doc.clone();
            let undo = panel.app().session.active().unwrap().history.undo.len();
            open(&mut panel);
            let opening = fields(&panel.app());
            let tones = fields(&panel.app())["tones"].clone();
            panel.click_role("Tone 1", Role::COMBO_BOX);
            panel.key(Key::ArrowDown, Modifiers::NONE);
            panel.key(Key::Escape, Modifiers::NONE);
            assert_eq!(fields(&panel.app())["tones"], tones, "canceled swatch navigation preserves the original process color");
            panel.click_role("Curve", Role::COMBO_BOX);
            panel.key(Key::ArrowDown, Modifiers::NONE);
            panel.key(Key::Escape, Modifiers::NONE);
            assert_eq!(fields(&panel.app())[TONE], opening[TONE], "the curve remains on Tone 1 without adding a field");
            assert_eq!(fields(&panel.app())["tones"], tones);
            if commit {
                panel.click_role("Tone 1", Role::COMBO_BOX);
                panel.click_role("Ink", Role::LIST_BOX_OPTION);
                panel.click_role("Curve", Role::COMBO_BOX);
                panel.key(Key::ArrowDown, Modifiers::NONE);
                panel.key(Key::Enter, Modifiers::NONE);
                assert_eq!(fields(&panel.app())[TONE], 1);
            }
            panel.click("OK");
            panel.frame();
            assert!(panel.app().effect_dialogs.effect.is_none());
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + usize::from(commit));
            if commit {
                {
                    let app = panel.app();
                    let effect = &app.session.active().unwrap().doc.node(id).unwrap().appearance.effects[0];
                    assert_eq!(effect.params["tones"][0]["swatch"], "Ink");
                    assert_eq!(tone_color(&effect.params["tones"][0]), Color::from_hex("#e07020").unwrap());
                }
                panel.app().run("edit.undo", json!({})).unwrap();
            }
            assert_eq!(panel.app().session.active().unwrap().doc, original);
        }
    }

    /// The tone rows' menus start at one x and their hex fields at another, whatever the widths of the tones' names. A
    /// tone with a swatch has no hex field and leaves the others where they are.
    #[test]
    fn tone_controls_stand_in_columns() {
        let (mut panel, _) = panel(json!("#123456"), "rgb");
        open(&mut panel);
        panel.frame();
        let aligned = |panel: &Panel, role: Role, names: &[&str]| {
            let lefts: Vec<(&str, f32)> = names.iter().map(|name| (*name, panel.rect_role(name, role).left())).collect();
            let (first, x) = lefts[0];
            for (name, left) in &lefts {
                assert!((left - x).abs() < 0.5, "{name}'s {role:?} starts at x {left}, {first}'s at x {x}");
            }
        };
        let names = tone_labels();
        aligned(&panel, Role::COMBO_BOX, &names);
        aligned(&panel, Role::TEXT_INPUT, &names);
        panel.click_role("Tone 2", Role::COMBO_BOX);
        panel.click_role("Ink", Role::LIST_BOX_OPTION);
        panel.frame();
        assert_eq!(fields(&panel.app())["tones"][1]["swatch"], "Ink");
        aligned(&panel, Role::COMBO_BOX, &names);
        aligned(&panel, Role::TEXT_INPUT, &["Tone 1", "Tone 3", "Tone 4"]);
    }

    #[test]
    fn hex_escape_discards_the_modal_preview_for_each_color_representation() {
        for color in [json!("#123456"), json!(Color::rgb(0.1, 0.2, 0.3)), json!(Color::cmyk(0.1, 0.2, 0.3, 0.4))] {
            let (mut panel, id) = panel(color, "rgb");
            let original = panel.app().session.active().unwrap().doc.clone();
            let undo = panel.app().session.active().unwrap().history.undo.len();
            open(&mut panel);
            let opening = fields(&panel.app());
            let live = panel.app().session.active().unwrap().doc.node(id).unwrap().appearance.effects[0].params.clone();
            panel.click_role("Tone 1", Role::TEXT_INPUT);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("abcdef");
            assert_ne!(fields(&panel.app()), opening, "the typed hex changes the color preview");
            assert_eq!(tone_color(&fields(&panel.app())["tones"][0]), Color::from_hex("#abcdef").unwrap());
            {
                let app = panel.app();
                let effect = &app.session.active().unwrap().doc.node(id).unwrap().appearance.effects[0];
                assert_ne!(effect.params, live, "the effect previews the typed color");
            }
            panel.key(Key::Escape, Modifiers::NONE);
            assert!(panel.app().effect_dialogs.effect.is_none(), "Escape discards the modal dialog");
            assert_eq!(panel.app().session.active().unwrap().doc, original);
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
            open(&mut panel);
            panel.click_role("Tone 1", Role::TEXT_INPUT);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("abcdef");
            panel.key(Key::Tab, Modifiers::NONE);
            assert_eq!(tone_color(&fields(&panel.app())["tones"][0]), Color::from_hex("#abcdef").unwrap());
            panel.click("OK");
            panel.frame();
            assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
            panel.app().run("edit.undo", json!({})).unwrap();
            assert_eq!(panel.app().session.active().unwrap().doc, original);
        }
    }
}
