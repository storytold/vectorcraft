//! Repeater panel (Window › Repeater): the Grid layout of the selected Repeater. Every control runs
//! `object.repeater.options`, so a change shows on the canvas at once as one undo step: Extent
//! (the cell's width and height, linked by the Constrain Width and Height Proportions link),
//! Space, Shift, Content, Angle, Fixed Tile Count, Vertical First, Clipped Content and the four
//! buttons that flip every other row or column. The footer runs Make (`object.repeater.make`, two
//! or more objects selected), the Repeater tool (`object.repeater.tool`), Expand
//! (`object.repeat.expand`) and Release (`object.repeat.release`). With no Repeater selected the
//! panel shows how to make one.

use craft::behavior::IconId;
use craft::ui::buttons::{Button, ToggleButton};
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Bracket, Entry, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::pickers::Select;
use craft::ui::runtime::env::LengthUnits;
use craft::ui::text::{NumberField, link_toggle};
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_doc::repeater::MIN_FIXED_SEGMENT_GAP;

use super::attributes::side_name;
use super::selection_len;
use crate::VectorcraftApp;
use crate::canvas::rulers::general_lengths;

pub const ID: &str = "repeater";

/// The flip buttons: (options key, label, icon).
const FLIPS: [(&str, &str, &str); 4] = [
    ("flipRowsHorizontal", "Flip Alternate Rows Horizontally", "flip-horizontal-2"),
    ("flipRowsVertical", "Flip Alternate Rows Vertically", "flip-vertical-2"),
    ("flipColumnsHorizontal", "Flip Alternate Columns Horizontally", "flip-horizontal-2"),
    ("flipColumnsVertical", "Flip Alternate Columns Vertically", "flip-vertical-2"),
];

#[cfg(test)]
thread_local! { static SELECTED_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

/// The first selected Repeater's options as `object.repeater.info` reports them.
fn selected(app: &mut VectorcraftApp) -> Option<Value> {
    let st = app.session.active()?;
    let key = (st.uid, st.revision, st.selection.clone());
    let preview = app.session.in_interaction();
    if !preview
        && let Some((cached, value)) = &app.canvas.repeater_info
        && *cached == key
    {
        return value.clone();
    }
    app.canvas.repeater_info = None;
    #[cfg(test)]
    SELECTED_READS.with(|n| n.set(n.get() + 1));
    let value = app.session.execute("object.repeater.info", &json!({})).ok()?["repeaters"].as_array()?.first().cloned();
    if !preview {
        app.canvas.repeater_info = Some((key, value.clone()));
    }
    value
}

/// Whether a Repeater is selected.
pub(crate) fn any_selected(app: &mut VectorcraftApp) -> bool {
    selected(app).is_some()
}

/// Runs an engine command of the panel; its error shows in the status bar.
fn command(app: &mut VectorcraftApp, id: &str, params: Value) {
    if let Err(e) = app.run(id, params) {
        app.status(e);
    }
}

/// A labeled row: `label` (a catalog string with its colon) names the row and its control.
fn row(ui: &mut Ui, label: &str, mut body: impl FnMut(&mut Ui, &str)) {
    let name = side_name(label);
    Field::new(name.clone()).show(ui, |ui, _| body(ui, &name));
}

/// A percentage or angle field: the number committed this pass.
fn number(ui: &mut Ui, name: &str, value: f64, unit: &'static str, range: std::ops::RangeInclusive<f64>) -> Option<f64> {
    NumberField::new(name.to_owned(), Bind::given(Some(value))).unit(unit).range(range).show(ui).events.committed().copied().flatten()
}

fn show_path_options(ui: &mut Ui, layout: &str, options: &Value, lengths: LengthUnits, edits: &mut Vec<Value>) {
    // One undo step per patch, which can set several options together.
    let mut edit = |fields: Value| edits.push(json!({ "pathOptions": fields }));
    let value = |key: &str| options[key].as_f64().unwrap_or(0.0);
    let mode = options["mode"].as_str().unwrap_or("distance");
    let placement = [
        Entry::new("distance".to_owned(), tl!("Distance")),
        Entry::new("nodes".to_owned(), tl!("Path Nodes")),
        Entry::new("nodesAndSegments".to_owned(), tl!("Nodes and Segment Centers")),
    ];
    row(ui, tl!("Mode:"), |ui, name| {
        let pick = Select::new(name.to_owned(), Bind::given(mode.to_owned()), &placement).show(ui);
        if let Some(selected) = pick.events.committed() {
            edit(json!({ "mode": selected }));
        }
    });
    let wave = matches!(layout, "zigZag" | "waves");
    let shape = options["shape"].as_str().unwrap_or("default");
    if !wave {
        let presets = [
            Entry::new("default".to_owned(), tl!("Default")),
            Entry::new("line".to_owned(), tl!("Line")),
            Entry::new("ellipse".to_owned(), tl!("Ellipse")),
            Entry::new("rectangle".to_owned(), tl!("Rectangle")),
        ];
        row(ui, tl!("Shape:"), |ui, name| {
            let pick = Select::new(name.to_owned(), Bind::given(shape.to_owned()), &presets).show(ui);
            if let Some(selected) = pick.events.committed() {
                edit(json!({ "shape": selected }));
            }
        });
    }
    let along = layout == "alongPath";
    let fixed_gap = wave && options["fixedSegmentGap"] == true && value("fixedSegments") == 0.0;
    let distance_fields = [
        ("shift", tl!("Shift:"), mode == "distance", -1e6..=1e6),
        ("spacing", tl!("Spacing:"), mode == "distance" && value("fixedCount") == 0.0, 0.001..=1e6),
        ("gap", tl!("Gap:"), !along, if fixed_gap { MIN_FIXED_SEGMENT_GAP..=1e6 } else { 0.0..=1e6 }),
        ("amplitude", tl!("Amplitude:"), wave, 0.0..=1e6),
    ];
    for (key, heading, show, range) in distance_fields {
        if show {
            row(ui, heading, |ui, name| {
                let out = NumberField::length(name.to_owned(), Bind::given(Some(value(key))), lengths).range(range.clone()).show(ui);
                if let Some(v) = out.events.committed().copied().flatten() {
                    edit(json!({ key: v }));
                }
            });
        }
    }
    row(ui, tl!("Copy Scale:"), |ui, name| {
        if let Some(v) = number(ui, name, value("scaling"), "%", 0.0..=1000.0) {
            edit(json!({ "scaling": v }));
        }
    });
    if wave {
        row(ui, tl!("Frequency:"), |ui, name| {
            if let Some(v) = number(ui, name, value("frequency"), "", 0.1..=256.0) {
                edit(json!({ "frequency": v }));
            }
        });
    }
    for (key, heading, show, max) in [
        ("fixedCount", tl!("Fixed Count (0 = Auto):"), mode == "distance", 10_000.0),
        ("fixedStripes", tl!("Fixed Stripes (0 = Auto):"), layout == "offsetPath", 1024.0),
        ("fixedSegments", tl!("Fixed Segments (0 = Auto):"), wave, 1024.0),
    ] {
        if show {
            row(ui, heading, |ui, name| {
                if let Some(v) = number(ui, name, value(key), "", 0.0..=max) {
                    edit(json!({ key: v.round() as u32 }));
                }
            });
        }
    }
    for (key, heading, show) in [
        ("rotateByPath", tl!("Rotate by Path"), true),
        ("scaledPath", tl!("Scaled Path"), !wave && (!along || shape != "default")),
        ("proportionalScaling", tl!("Proportional Scaling"), !wave && matches!(shape, "ellipse" | "rectangle")),
        ("fixedSegmentGap", tl!("Fixed Segment Gap"), wave),
    ] {
        if show {
            let check = Checkbox::new(Bind::given(options[key] == true)).label(heading).id_salt(key).show(ui);
            // `object.repeater.options` raises a zero gap when Fixed Segment Gap makes it the distance between guide centers.
            if let Some(&on) = check.events.committed() {
                edit(json!({ key: on }));
            }
        }
    }
}

pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some(r) = selected(app) else {
        idle(app, ui);
        return;
    };
    let num = |key: &str| r[key].as_f64().unwrap_or(0.0);
    let flag = |key: &str| r[key].as_bool().unwrap_or(false);
    let lengths = general_lengths(app);
    let linked = app.session.prefs.constrain_proportions;
    let mut link = None;
    // The changes of this pass, applied in order once the rows are drawn.
    let mut edits: Vec<Value> = vec![];
    let mut run: Option<&'static str> = None;
    FieldGroup::new(tl!("Repeater")).id_salt(r["id"].as_u64()).show(ui, |ui, _| {
        let layout = r["geometry"].as_str().unwrap_or("grid");
        let layouts = [
            Entry::new("grid".to_owned(), tl!("Grid")),
            Entry::new("alongPath".to_owned(), tl!("Along Path")),
            Entry::new("offsetPath".to_owned(), tl!("Offset Path")),
            Entry::new("zigZag".to_owned(), tl!("ZigZag")),
            Entry::new("waves".to_owned(), tl!("Waves")),
        ];
        row(ui, tl!("Geometry:"), |ui, name| {
            let pick = Select::new(name.to_owned(), Bind::given(layout.to_owned()), &layouts).show(ui);
            edits.extend(pick.events.committed().map(|v| json!({ "geometry": v })));
        });
        if layout == "grid" {
            let (w, h) = (num("extentW"), num("extentH"));
            Row::new().bracket(Bracket::Unlinked).show(ui, |ui, _| {
                Stack::new().show(ui, |ui, _| {
                    for (key, label, value, other, ratio) in
                        [("extentW", tl!("Extent W:"), w, "extentH", h / w), ("extentH", tl!("Extent H:"), h, "extentW", w / h)]
                    {
                        row(ui, label, |ui, name| {
                            let out = NumberField::length(name.to_owned(), Bind::given(Some(value)), lengths).show(ui);
                            let keep = linked || out.submit_mods.cmd;
                            if let Some(v) = out.events.committed().copied().flatten() {
                                edits.push(if keep && ratio.is_finite() { json!({ key: v, other: v * ratio }) } else { json!({ key: v }) });
                            }
                        });
                    }
                });
                link = link_toggle(tl!("Constrain Width and Height Proportions"), Bind::given(linked)).show(ui).value().copied();
            });
            for (key, label) in [("spaceX", tl!("Space X:")), ("spaceY", tl!("Space Y:"))] {
                row(ui, label, |ui, name| {
                    let out = NumberField::length(name.to_owned(), Bind::given(Some(num(key))), lengths).show(ui);
                    edits.extend(out.events.committed().copied().flatten().map(|v| json!({ key: v })));
                });
            }
            for (key, label) in [("shiftX", tl!("Shift X:")), ("shiftY", tl!("Shift Y:"))] {
                row(ui, label, |ui, name| edits.extend(number(ui, name, num(key), "%", -1000.0..=1000.0).map(|v| json!({ key: v }))));
            }
            row(ui, tl!("Content:"), |ui, name| edits.extend(number(ui, name, num("content"), "%", 0.0..=1000.0).map(|v| json!({ "content": v }))));
            row(ui, tl!("Angle:"), |ui, name| edits.extend(number(ui, name, num("angle"), "°", -360.0..=360.0).map(|v| json!({ "angle": v }))));
            for (key, label) in [("fixedTileCount", tl!("Fixed Tile Count")), ("verticalFirst", tl!("Vertical First"))] {
                let out = Checkbox::new(Bind::given(flag(key))).label(label).id_salt(key).show(ui);
                edits.extend(out.events.committed().map(|on| json!({ key: on })));
            }
            Row::new().show(ui, |ui, _| {
                for (key, label, icon) in FLIPS {
                    let label = tl!(label);
                    let out = ToggleButton::new(label, Bind::given(flag(key))).icon(IconId::new(icon)).icon_only().tooltip(label).show(ui);
                    edits.extend(out.events.committed().map(|on| json!({ key: on })));
                }
            });
        } else {
            show_path_options(ui, layout, &r["pathOptions"], lengths, &mut edits);
            if layout != "alongPath" || r["pathOptions"]["shape"] != "default" {
                row(ui, tl!("Rotation:"), |ui, name| {
                    edits.extend(number(ui, name, num("angle"), "°", -360.0..=360.0).map(|v| json!({ "angle": v })));
                });
            }
        }
        let clip = Checkbox::new(Bind::given(flag("clipped"))).label(tl!("Clipped Content")).id_salt("clipped").show(ui);
        edits.extend(clip.events.committed().map(|on| json!({ "clipped": on })));
        let modes = [Entry::new("none", tl!("None")), Entry::new("backdropContent", tl!("Backdrop Content"))];
        for (key, heading) in [("colorizer", tl!("Colorizer:")), ("scaling", tl!("Scaling:"))] {
            row(ui, heading, |ui, name| {
                let mode = if r[key] == "backdropContent" { "backdropContent" } else { "none" };
                let selected = Select::new(name.to_owned(), Bind::given(mode), &modes).show(ui).events.committed().copied();
                edits.extend(selected.map(|v| json!({ key: v })));
            });
        }
        if r["scaling"] == "backdropContent" {
            for (key, heading) in [("scaleMin", tl!("Scale Min:")), ("scaleMax", tl!("Scale Max:"))] {
                row(ui, heading, |ui, name| {
                    edits.extend(number(ui, name, num(key), "%", 0.0..=1000.0).map(|v| json!({ key: v })));
                });
            }
        }
        let rotate = flag("rotateByTone");
        let out = Checkbox::new(Bind::given(rotate)).label(tl!("Rotate by Tone")).show(ui);
        edits.extend(out.events.committed().map(|on| json!({ "rotateByTone": on })));
        if rotate {
            row(ui, tl!("Tone Rotation:"), |ui, name| {
                edits.extend(number(ui, name, num("toneRotation"), "°", -360.0..=360.0).map(|v| json!({ "toneRotation": v })));
            });
        }
        let copies = r["copies"].as_u64().unwrap_or(0);
        Text::new(if copies == 1 { tl!("1 copy").to_owned() } else { format!("{copies} {}", tl!("copies")) }).shade(Shade::Muted).show(ui);
        Divider::horizontal().show(ui);
        Row::new().show(ui, |ui, _| {
            for (label, id) in [(tl!("Expand"), "object.repeat.expand"), (tl!("Release"), "object.repeat.release")] {
                if Button::new(label).show(ui).clicked() {
                    run = Some(id);
                }
            }
        });
    });
    for mut patch in edits {
        patch["ids"] = json!([r["id"]]);
        command(app, "object.repeater.options", patch);
    }
    if let Some(on) = link {
        super::transform::set_pref(app, "constrainProportions", on);
    }
    if let Some(id) = run {
        command(app, id, json!({"ids": [r["id"]]}));
    }
}

/// No Repeater selected: how to make one.
fn idle(app: &mut VectorcraftApp, ui: &mut Ui) {
    Text::new(tl!(
        "Select the shapes to repeat and a path for them to fill, then click Make. Or select the shapes, choose the Repeater tool and click the path."
    ))
    .shade(Shade::Muted)
    .show(ui);
    let can_make = app.session.active().is_some() && selection_len(app) >= 2;
    let tool = app.session.active().is_some();
    let mut run = None;
    Row::new().show(ui, |ui, _| {
        if Button::new(tl!("Make")).enabled(can_make).show(ui).clicked() {
            run = Some("object.repeater.make");
        }
        if Button::new(tl!("Repeater Tool")).enabled(tool).show(ui).clicked() {
            run = Some("object.repeater.tool");
        }
    });
    if let Some(id) = run {
        command(app, id, json!({}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use vectorcraft_engine::Session;

    /// A panel over a non-square source and a 100 point boundary made into a Repeater.
    fn panel() -> Panel {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 150, "y": 0, "width": 20, "height": 10})).unwrap();
        app.run("select.all", json!({})).unwrap();
        app.run("object.repeater.make", json!({})).unwrap();
        Panel::new(app, show)
    }

    fn option(panel: &Panel, key: &str) -> Value {
        let mut app = panel.app();
        selected(&mut app).unwrap()[key].clone()
    }

    #[test]
    fn repeater_review_linked_edit_targets_only_the_displayed_repeater() {
        let mut panel = panel();
        let first = selected(&mut panel.app()).unwrap()["id"].as_u64().unwrap();
        panel.app().run("edit.duplicate", json!({"dx":200})).unwrap();
        let second = selected(&mut panel.app()).unwrap()["id"].as_u64().unwrap();
        panel.app().run("object.repeater.options", json!({"extentW":10,"extentH":20})).unwrap();
        panel.app().run("select.all", json!({})).unwrap();
        let displayed = selected(&mut panel.app()).unwrap()["id"].as_u64().unwrap();
        let other = if displayed == first { second } else { first };
        panel.app().session.prefs.constrain_proportions = true;
        let before = panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(other)).unwrap().clone();
        panel.frame();
        panel.type_into("Extent W", "30");
        assert_eq!(panel.app().session.active().unwrap().doc.node(vectorcraft_doc::NodeId(other)).unwrap(), &before);
        assert_eq!(option(&panel, "extentW"), json!(30.0));
    }

    #[test]
    fn repeater_review_repeat_options_keeps_a_visible_panel_open() {
        let panel = panel();
        let mut app = panel.app();
        crate::panel_docking::reveal_panel(&mut app, ID).unwrap();
        assert!(crate::panel_docking::visible(&app, ID));
        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        assert!(crate::panel_docking::visible(&app, ID));
        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        assert!(crate::panel_docking::visible(&app, ID));
    }

    #[test]
    fn repeater_review_info_cache_tracks_selection_revision_and_previews() {
        let panel = panel();
        let mut app = panel.app();
        let before = selected(&mut app).unwrap();
        assert!(app.canvas.repeater_info.is_some());
        let reads = SELECTED_READS.with(|n| n.get());
        assert_eq!(selected(&mut app), Some(before.clone()));
        SELECTED_READS.with(|n| assert_eq!(n.get(), reads));
        let id = vectorcraft_doc::NodeId(before["id"].as_u64().unwrap());
        app.session.active_mut().unwrap().selection.target = Some(id);
        assert_eq!(selected(&mut app), Some(before.clone()));
        SELECTED_READS.with(|n| assert!(n.get() > reads, "selection metadata invalidates the cache"));
        app.session.begin_interaction("spacing").unwrap();
        app.session.preview("object.repeater.options", &json!({"spaceX":200,"spaceY":200})).unwrap();
        assert_ne!(selected(&mut app).unwrap()["copies"], before["copies"]);
        assert!(app.canvas.repeater_info.is_none());
        app.session.cancel_interaction().unwrap();
        assert_eq!(selected(&mut app), Some(before));
        app.run("select.none", json!({})).unwrap();
        assert!(selected(&mut app).is_none());
        app.run("file.new", json!({"width":100,"height":100})).unwrap();
        assert!(selected(&mut app).is_none());
    }

    #[test]
    fn a_field_sets_the_selected_repeaters_option_as_one_undo_step() {
        let mut panel = panel();
        panel.frame();
        panel.type_into("Space X", "4");
        assert_eq!(option(&panel, "spaceX"), json!(4.0));
        panel.type_into("Shift X", "50");
        assert_eq!(option(&panel, "shiftX"), json!(50.0));
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(option(&panel, "shiftX"), json!(0.0), "one step undoes the shift alone");
        assert_eq!(option(&panel, "spaceX"), json!(4.0));
    }

    #[test]
    fn linked_extents_keep_a_non_square_sources_proportions_and_undo_together() {
        let mut panel = panel();
        panel.app().session.prefs.constrain_proportions = true;
        let steps = panel.app().session.active().unwrap().history.undo.len();
        panel.frame();
        let w = option(&panel, "extentW").as_f64().unwrap();
        let h = option(&panel, "extentH").as_f64().unwrap();
        panel.type_into("Extent W", "40");
        let new_w = option(&panel, "extentW").as_f64().unwrap();
        let new_h = option(&panel, "extentH").as_f64().unwrap();
        assert!(new_w > w && new_h > h);
        assert!((new_h / new_w - h / w).abs() < 1e-9);
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps + 1);
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(option(&panel, "extentW"), json!(w));
        assert_eq!(option(&panel, "extentH"), json!(h));
    }

    #[test]
    fn the_flip_buttons_and_check_boxes_toggle_their_options() {
        let mut panel = panel();
        panel.frame();
        panel.click("Flip Alternate Columns Vertically");
        assert_eq!(option(&panel, "flipColumnsVertical"), json!(true));
        assert_eq!(option(&panel, "flipRowsHorizontal"), json!(false));
        panel.click("Clipped Content");
        assert_eq!(option(&panel, "clipped"), json!(false));
    }

    #[test]
    fn geometry_select_shows_properties_of_the_selected_path_layout() {
        let mut panel = panel();
        panel.frame();
        panel.click("Geometry");
        panel.click("Offset Path");
        assert_eq!(option(&panel, "geometry"), json!("offsetPath"));
        panel.type_into("Spacing", "8");
        assert_eq!(option(&panel, "pathOptions")["spacing"], json!(8.0));
        panel.click("Rotate by Path");
        assert_eq!(option(&panel, "pathOptions")["rotateByPath"], json!(true));
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(option(&panel, "geometry"), json!("offsetPath"));
        assert_eq!(option(&panel, "pathOptions")["rotateByPath"], json!(false));
    }

    #[test]
    fn fixed_segment_gap_raises_a_zero_gap_in_the_same_undo_step() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({"geometry": "waves", "pathOptions": {"gap": 0}})).unwrap();
        let steps = panel.app().session.active().unwrap().history.undo.len();
        panel.frame();
        panel.click("Fixed Segment Gap");
        let path = option(&panel, "pathOptions");
        assert_eq!((path["fixedSegmentGap"].clone(), path["gap"].clone()), (json!(true), json!(MIN_FIXED_SEGMENT_GAP)));
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), steps + 1);
        panel.app().run("edit.undo", json!({})).unwrap();
        let path = option(&panel, "pathOptions");
        assert_eq!((path["fixedSegmentGap"].clone(), path["gap"].clone()), (json!(false), json!(0.0)));

        // A positive gap stays as it is.
        panel.app().run("object.repeater.options", json!({"pathOptions": {"gap": 7}})).unwrap();
        panel.frame();
        panel.click("Fixed Segment Gap");
        let path = option(&panel, "pathOptions");
        assert_eq!((path["fixedSegmentGap"].clone(), path["gap"].clone()), (json!(true), json!(7.0)));
    }

    #[test]
    fn fixed_segment_gap_keeps_a_zero_gap_while_a_fixed_count_sets_the_spacing() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({"geometry": "waves", "pathOptions": {"fixedSegments": 3, "gap": 0}})).unwrap();
        panel.frame();
        panel.click("Fixed Segment Gap");
        let path = option(&panel, "pathOptions");
        assert_eq!((path["fixedSegmentGap"].clone(), path["gap"].clone()), (json!(true), json!(0.0)));
    }

    #[test]
    fn offset_path_takes_a_zero_gap_with_fixed_segment_gap_left_on() {
        let mut panel = panel();
        panel.app().run("object.repeater.options", json!({"geometry": "offsetPath", "pathOptions": {"fixedSegmentGap": true, "gap": 5}})).unwrap();
        panel.frame();
        panel.type_into("Gap", "0");
        let path = option(&panel, "pathOptions");
        assert_eq!((path["fixedSegmentGap"].clone(), path["gap"].clone()), (json!(true), json!(0.0)));
    }

    #[test]
    fn the_backdrop_pickers_and_fields_edit_the_repeaters_options() {
        let mut panel = panel();
        panel.frame();
        panel.click("Scaling");
        panel.click("Backdrop Content");
        assert_eq!(option(&panel, "scaling"), json!("backdropContent"));
        panel.type_into("Scale Min", "32");
        assert_eq!(option(&panel, "scaleMin"), json!(32.0));
        panel.click("Rotate by Tone");
        panel.type_into("Tone Rotation", "90");
        assert_eq!(option(&panel, "toneRotation"), json!(90.0));
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(option(&panel, "toneRotation"), json!(45.0));
        assert_eq!(option(&panel, "rotateByTone"), json!(true));
    }

    #[test]
    fn release_gives_the_shapes_and_the_boundary_back() {
        let mut panel = panel();
        panel.frame();
        panel.click("Release");
        let app = panel.app();
        let st = app.session.active().unwrap();
        assert_eq!(st.selection.objects.len(), 2);
        assert!(st.selection.objects.iter().all(|id| matches!(st.doc.node(*id).unwrap().kind, vectorcraft_doc::NodeKind::Path { .. })));
    }

    #[test]
    fn with_no_repeater_selected_make_builds_one_from_the_selection() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 150, "y": 0, "width": 10, "height": 10})).unwrap();
        let mut panel = Panel::new(app, show);
        panel.frame();
        assert!(!panel.enabled("Make"), "one object selected");
        panel.app().run("select.all", json!({})).unwrap();
        panel.frame();
        panel.click("Make");
        let mut app = panel.app();
        assert!(selected(&mut app).is_some());
    }
}
