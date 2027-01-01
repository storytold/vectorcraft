//! Arrange Tools in the interface: its submenu (Object › Plug-ins › Arrange Tools); the dialogs of
//! Arrange in Grid, Offset Objects, Replace with Top Object, Set Size of Each, Match Objects, Group by Row, Randomize
//! Opacity, Sort Objects, Add Artboard Guides and Mark Bounds of Each, which preview on the canvas and run their
//! `addon.arrange.*` command on OK; Group Overlapping Objects; and Zoom to Selection ([`ZOOM`]), which fits the active
//! view to the selection.

use std::borrow::Cow;

use craft::menu::Node;
use craft::ui::canvas::ViewCommands;
use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, Param, ParamDialog, ParamKind};
use craft::ui::runtime::env::{LengthUnits, UnitKind};
use serde_json::{Map, Value, json};

use super::dialogs::Spec;
use crate::VectorcraftApp;
use crate::canvas::rulers::general_lengths;
use crate::dialogs::form::{self, RecordedColors};
use crate::dialogs::row_color::ColorForm;
use crate::dialogs::tool_options::reference_param;
use crate::menus::{Sep, c, cp};

/// Zoom to Selection: a view command, since the view is the interface's.
pub const ZOOM: &str = "addon.arrange.zoomSelection";
const GRID: &str = "addon.arrange.grid";
const OFFSET: &str = "addon.arrange.offset";
const REPLACE: &str = "addon.arrange.replace";
const SIZE: &str = "addon.arrange.size";
const MATCH: &str = "addon.arrange.match";
const ROWS: &str = "addon.arrange.groupRows";
const OPACITY: &str = "addon.arrange.randomizeOpacity";
const SORT: &str = "addon.arrange.sort";
const GUIDES: &str = "addon.arrange.artboardGuides";
const MARKS: &str = "addon.arrange.markBounds";
/// Each dialog's command and heading.
const DIALOGS: [(&str, &str); 10] = [
    (GRID, "Arrange in Grid"),
    (OFFSET, "Offset Objects"),
    (REPLACE, "Replace with Top Object"),
    (SIZE, "Set Size of Each"),
    (MATCH, "Match Objects"),
    (ROWS, "Group by Row"),
    (OPACITY, "Randomize Opacity"),
    (SORT, "Sort Objects"),
    (GUIDES, "Add Artboard Guides"),
    (MARKS, "Mark Bounds of Each"),
];
/// The artboards Add Artboard Guides puts guides around: `all` false or true.
const SCOPES: [(&str, &str); 2] = [("active", "Active Artboard"), ("all", "All Artboards")];
/// The mark lengths (pt) Mark Bounds of Each takes, and its stroke weights.
const MARK_LENGTHS: std::ops::RangeInclusive<f64> = 0.001..=1e6;
const WEIGHTS: std::ops::RangeInclusive<f64> = 0.01..=1000.0;
/// The widths and heights Set Size of Each takes (pt), and the gaps Arrange in Grid and Offset Objects take.
const SIZES: std::ops::RangeInclusive<f64> = 0.001..=1e6;
const GAPS: std::ops::RangeInclusive<f64> = -1e6..=1e6;
/// The seeds the Randomize Opacity dialog offers.
const SEEDS: u64 = 1_000_000;
/// The units a command's params are in; a row's shown unit does not change them.
const POINTS: LengthUnits = LengthUnits::new(UnitKind::Points, UnitKind::Points, 72.0);
/// The attributes Sort Objects sorts by and applies.
const ATTRIBUTES: [(&str, &str); 7] = [
    ("width", "Width"),
    ("height", "Height"),
    ("area", "Area"),
    ("x", "X Position"),
    ("y", "Y Position"),
    ("opacity", "Opacity"),
    ("stacking", "Stacking Order"),
];

/// Object › Plug-ins › Arrange Tools.
pub fn menu() -> Vec<Node> {
    vec![
        c("Arrange in Grid…", GRID),
        c("Offset Objects…", OFFSET),
        cp("Swap Objects", "addon.arrange.swap", json!({})),
        cp("Swap Objects and Sizes", "addon.arrange.swap", json!({ "size": true })),
        c("Replace with Top Object…", REPLACE),
        c("Set Size of Each…", SIZE),
        c("Match Objects…", MATCH),
        cp("Group Overlapping Objects", "addon.arrange.groupOverlapping", json!({})),
        c("Group by Row…", ROWS),
        c("Randomize Opacity…", OPACITY),
        c("Sort Objects…", SORT),
        c("Add Artboard Guides…", GUIDES),
        c("Mark Bounds of Each…", MARKS),
        Sep,
        cp("Zoom to Selection", ZOOM, json!({})),
    ]
}

static GRID_SPEC: Spec = Spec { command: GRID, params: grid_params, found: None, pin_opening_artboard: false };
static OFFSET_SPEC: Spec = Spec { command: OFFSET, params: offset_params, found: None, pin_opening_artboard: false };
static REPLACE_SPEC: Spec = Spec { command: REPLACE, params: replace_params, found: None, pin_opening_artboard: false };
static SIZE_SPEC: Spec = Spec { command: SIZE, params: size_params, found: None, pin_opening_artboard: false };
static MATCH_SPEC: Spec = Spec { command: MATCH, params: match_params, found: None, pin_opening_artboard: false };
static ROWS_SPEC: Spec = Spec { command: ROWS, params: group_rows_params, found: None, pin_opening_artboard: false };
static OPACITY_SPEC: Spec = Spec { command: OPACITY, params: opacity_params, found: None, pin_opening_artboard: false };
static SORT_SPEC: Spec = Spec { command: SORT, params: sort_params, found: None, pin_opening_artboard: false };
static GUIDES_SPEC: Spec = Spec { command: GUIDES, params: guides_params, found: None, pin_opening_artboard: false };
static MARKS_SPEC: Spec = Spec { command: MARKS, params: marks_params, found: None, pin_opening_artboard: false };

/// The dialog over `rows`, titled by the heading of `command`.
fn dialog<'a>(command: &str, rows: Vec<Param>) -> ParamDialog<'a> {
    let heading = DIALOGS.iter().find(|(c, _)| *c == command).map_or("", |&(_, h)| h);
    ParamDialog::new(command, tl!(heading), Cow::Owned(rows)).previews(true)
}

fn choice(key: &str, label: &'static str, options: &[(&str, &'static str)], default: &str) -> Param {
    let options = options.iter().map(|&(id, text)| (id.to_string(), tl!(text).into())).collect();
    Param::new(key, tl!(label), ParamKind::choice(options, Some(default.into())))
}

fn check(key: &str, label: &'static str, default: bool) -> Param {
    Param::new(key, tl!(label), ParamKind::bool(default))
}

fn length(key: &str, label: &'static str, default: f64, bounds: std::ops::RangeInclusive<f64>, lengths: LengthUnits) -> Param {
    Param::number(key, tl!(label), default, 1.0, 2).bounds(Some(*bounds.start()), Some(*bounds.end())).length(lengths)
}

fn percent(key: &str, label: &'static str, default: f64) -> Param {
    Param::number(key, tl!(label), default, 1.0, 0).bounds(Some(0.0), Some(100.0)).unit(UnitKind::Percent)
}

fn seed() -> Param {
    Param::new("seed", tl!("Seed:"), ParamKind::int(Some(0), Some(SEEDS as i64 - 1), 0))
}

fn scale_strokes() -> Param {
    check("scaleStrokes", "Scale Strokes & Effects", false)
}

fn grid_rows(lengths: LengthUnits) -> Vec<Param> {
    let layouts = [("grid", "Grid by Row"), ("row", "Arrange by Row"), ("column", "Arrange by Column")];
    vec![
        choice("layout", "Layout:", &layouts, "grid"),
        Param::new("columns", tl!("Columns:"), ParamKind::int(Some(1), Some(10_000), 1)).enabled_when("layout", "grid"),
        length("gapX", "H Spacing:", 10.0, GAPS, lengths).beside_next(),
        length("gapY", "V Spacing:", 10.0, GAPS, lengths),
        check("centerOnArtboard", "Center on Artboard", false),
    ]
}

fn offset_rows(lengths: LengthUnits) -> Vec<Param> {
    let directions = [("row", "Row (Left to Right)"), ("column", "Column (Top to Bottom)")];
    let orders = [("stacking", "Stacking Order"), ("position", "Position")];
    vec![
        choice("direction", "Direction:", &directions, "row"),
        length("gap", "Gap:", 10.0, GAPS, lengths),
        choice("order", "Order:", &orders, "stacking"),
        check("reverse", "Reverse Order", false),
    ]
}

fn replace_rows() -> Vec<Param> {
    let fits = [("keep", "Actual Size"), ("bounds", "Bounds"), ("proportional", "Bounds (Fit Proportionally)")];
    vec![choice("fit", "Size:", &fits, "keep"), check("keep", "Keep Original", false), scale_strokes()]
}

fn size_rows(lengths: LengthUnits) -> Vec<Param> {
    vec![
        check("widthOn", "Width:", true),
        length("width", "Width:", 100.0, SIZES, lengths).hide_caption().enabled_when("widthOn", true),
        check("heightOn", "Height:", true),
        length("height", "Height:", 100.0, SIZES, lengths).hide_caption().enabled_when("heightOn", true),
        // Only one size given: the other can follow it.
        check("proportional", "Constrain Width and Height Proportions", false).enabled_when_differs("widthOn", "heightOn"),
        reference_param("reference", tl!("Reference Point")),
        scale_strokes(),
    ]
}

fn group_rows_rows() -> Vec<Param> {
    let directions = [("row", "Rows"), ("column", "Columns")];
    vec![choice("direction", "Group By:", &directions, "row")]
}

fn match_rows() -> Vec<Param> {
    let sources = [("key", "Key Object"), ("top", "Top Object"), ("bottom", "Bottom Object")];
    let sizes = [("none", "None"), ("width", "Width"), ("height", "Height"), ("both", "Width and Height")];
    vec![
        choice("source", "Match To:", &sources, "key"),
        choice("size", "Size:", &sizes, "both"),
        check("rotate", "Rotation", false),
        check("stacking", "Stacking Order", false),
        reference_param("reference", tl!("Reference Point")),
        scale_strokes().enabled_when_in("size", ["width", "height", "both"]),
        check("patterns", "Transform Patterns", false),
    ]
}

fn opacity_rows() -> Vec<Param> {
    vec![percent("min", "Minimum:", 30.0).beside_next(), percent("max", "Maximum:", 100.0), seed()]
}

fn sort_rows() -> Vec<Param> {
    let orders = [("ascending", "Small to Large"), ("descending", "Large to Small"), ("random", "Random")];
    // Stacking order only trades places; only sizes scale strokes.
    let sizes = ["width", "height", "area"];
    let placed = ATTRIBUTES.iter().map(|a| a.0).filter(|key| *key != "stacking");
    vec![
        choice("by", "Sort By:", &ATTRIBUTES, "area"),
        choice("apply", "Apply To:", &ATTRIBUTES, "stacking"),
        choice("order", "Order:", &orders, "ascending"),
        check("distribute", "Distribute Evenly", false).enabled_when_in("apply", placed),
        scale_strokes().enabled_when_in("apply", sizes),
    ]
}

fn guides_rows(lengths: LengthUnits) -> Vec<Param> {
    // More than 0 outside the artboard, less than 0 inside it.
    vec![length("offset", "Offset:", 0.0, GAPS, lengths), choice("scope", "Artboards:", &SCOPES, "active")]
}

fn marks_rows(lengths: LengthUnits) -> Vec<Param> {
    let styles = [("corners", "Corner Marks"), ("rectangle", "Rectangle")];
    let bounds = [("geometric", "Geometric Bounds"), ("visual", "Visual Bounds")];
    vec![
        choice("style", "Draw:", &styles, "corners"),
        choice("bounds", "Bounds:", &bounds, "geometric"),
        length("length", "Length:", 10.0, MARK_LENGTHS, lengths).enabled_when("style", "corners"),
        Param::number("weight", tl!("Weight:"), 1.0, 0.25, 2).bounds(Some(*WEIGHTS.start()), Some(*WEIGHTS.end())).unit(UnitKind::Points),
        Param::new("color", tl!("Color:"), ParamKind::color(Some([1.0, 0.0, 0.0]))),
    ]
}

/// The values Mark Bounds of Each opens on.
fn marks_opening() -> Map<String, Value> {
    let values =
        [("style", json!("corners")), ("bounds", json!("geometric")), ("length", json!(10)), ("weight", json!(1)), ("color", json!("#ff0000"))];
    values.map(|(key, value)| (key.to_owned(), value)).into_iter().collect()
}

/// Mark Bounds of Each's params from the dialog, with the opening color until the row shows another.
fn marks_params(fields: &DialogFields) -> Value {
    let rows = marks_rows(POINTS);
    let mut params = form::json_of(&rows, fields);
    RecordedColors::of(ColorForm::Working, &rows, &marks_opening()).restore(&mut params, fields);
    Value::Object(params)
}

fn grid_params(fields: &DialogFields) -> Value {
    Value::Object(form::json_of(&grid_rows(POINTS), fields))
}

fn offset_params(fields: &DialogFields) -> Value {
    Value::Object(form::json_of(&offset_rows(POINTS), fields))
}

fn replace_params(fields: &DialogFields) -> Value {
    Value::Object(form::json_of(&replace_rows(), fields))
}

/// Of Set Size of Each's width and height, those ticked.
fn size_params(fields: &DialogFields) -> Value {
    let mut params = form::json_of(&size_rows(POINTS), fields);
    for side in ["width", "height"] {
        let tick = format!("{side}On");
        params.remove(&tick);
        if fields.bool(&tick) != Some(true) {
            params.remove(side);
        }
    }
    Value::Object(params)
}

fn group_rows_params(fields: &DialogFields) -> Value {
    Value::Object(form::json_of(&group_rows_rows(), fields))
}

fn match_params(fields: &DialogFields) -> Value {
    Value::Object(form::json_of(&match_rows(), fields))
}

fn opacity_params(fields: &DialogFields) -> Value {
    Value::Object(form::json_of(&opacity_rows(), fields))
}

fn sort_params(fields: &DialogFields) -> Value {
    Value::Object(form::json_of(&sort_rows(), fields))
}

/// Add Artboard Guides' offset, and `all` for All Artboards, else the artboard active when the dialog opened.
fn guides_params(fields: &DialogFields) -> Value {
    let mut params = form::json_of(&guides_rows(POINTS), fields);
    let all = fields.text("scope") == Some("all");
    params.remove("scope");
    if all {
        params.remove("artboardId");
    }
    params.insert("all".into(), json!(all));
    Value::Object(params)
}

pub(super) fn resolve_guides_artboard(app: &VectorcraftApp, params: &mut Value) -> Result<(), String> {
    if params["all"] == true {
        return Ok(());
    }
    let id = params["artboardId"].as_u64();
    let index = app.session.active().and_then(|st| st.doc.artboards.iter().position(|a| Some(u64::from(a.id)) == id));
    let Some(index) = index else { return Err("The artboard no longer exists.".into()) };
    if let Some(params) = params.as_object_mut() {
        params.remove("artboardId");
        params.insert("artboard".into(), json!(index));
    }
    Ok(())
}

/// Opens the dialog of command `id` on the active document; `None` for another command and without a document.
pub(crate) fn open(app: &mut VectorcraftApp, id: &str) -> Option<Result<Value, String>> {
    let &(command, _) = DIALOGS.iter().find(|(command, _)| *command == id)?;
    let st = app.session.active()?;
    if command == GUIDES && st.doc.artboards.is_empty() {
        return Some(Err("the document has no artboards".into()));
    }
    let strokes = app.session.prefs.scale_strokes;
    let key = st.selection.key.is_some();
    let lengths = general_lengths(app);
    let (rows, opening) = match command {
        // A square grid to start with: as many columns as the square root of the count.
        GRID => (
            grid_rows(lengths),
            json!({
                "layout": "grid", "columns": (st.selection.objects.len().max(1) as f64).sqrt().ceil() as u64,
                "gapX": 10, "gapY": 10, "centerOnArtboard": false,
            }),
        ),
        OFFSET => (offset_rows(lengths), json!({ "direction": "row", "gap": 10, "order": "stacking", "reverse": false })),
        REPLACE => (replace_rows(), json!({ "fit": "keep", "keep": false, "scaleStrokes": strokes })),
        ROWS => (group_rows_rows(), json!({ "direction": "row" })),
        // The key object while the selection has one, else the top object.
        MATCH => (
            match_rows(),
            json!({
                "source": if key { "key" } else { "top" }, "size": "both", "rotate": false, "stacking": false,
                "reference": 4, "scaleStrokes": strokes, "patterns": app.session.prefs.transform_pattern_tiles,
            }),
        ),
        // A new seed each time the document has changed, so running it again varies the result.
        OPACITY => (opacity_rows(), json!({ "min": 30, "max": 100, "seed": st.revision % SEEDS })),
        // The random order's seed (not shown): new whenever the document has changed, so each run
        // shuffles anew while Preview and OK agree.
        SORT => (
            sort_rows(),
            json!({
                "by": "area", "apply": "stacking", "order": "ascending", "distribute": false, "seed": st.revision % SEEDS, "scaleStrokes": strokes,
            }),
        ),
        GUIDES => (
            guides_rows(lengths),
            json!({
                "offset": 0, "scope": "active",
                "artboardId": st.doc.artboards.get(crate::panels::artboards::selected(app, st.doc.artboards.len())).map(|a| a.id),
            }),
        ),
        MARKS => (marks_rows(lengths), Value::Object(marks_opening())),
        // The first selected object's size, as the command measures it (a side it lacks: the least).
        _ => {
            let (w, h) = st.selection.objects.first().and_then(|id| app.session.transform_box(&[*id])).map_or((100.0, 100.0), |b| {
                (b.rect.width().clamp(*SIZES.start(), *SIZES.end()), b.rect.height().clamp(*SIZES.start(), *SIZES.end()))
            });
            (
                size_rows(lengths),
                json!({
                    "width": w, "height": h, "widthOn": true, "heightOn": true, "proportional": false, "reference": 4, "scaleStrokes": strokes,
                }),
            )
        }
    };
    let fields = form::fields_of(&rows, opening.as_object()?);
    let opened = match command {
        GRID => super::dialogs::open(app, &GRID_SPEC, fields, move |fields| dialog(GRID, grid_rows(lengths)).values(Bind::bound(fields))),
        OFFSET => super::dialogs::open(app, &OFFSET_SPEC, fields, move |fields| dialog(OFFSET, offset_rows(lengths)).values(Bind::bound(fields))),
        REPLACE => super::dialogs::open(app, &REPLACE_SPEC, fields, |fields| dialog(REPLACE, replace_rows()).values(Bind::bound(fields))),
        ROWS => super::dialogs::open(app, &ROWS_SPEC, fields, |fields| dialog(ROWS, group_rows_rows()).values(Bind::bound(fields))),
        MATCH => super::dialogs::open(app, &MATCH_SPEC, fields, move |fields| {
            let chosen = fields.text("size").is_some_and(|size| size != "none")
                || fields.bool("rotate") == Some(true)
                || fields.bool("stacking") == Some(true);
            let source = key || fields.text("source") != Some("key");
            let reason = if source { tl!("Choose Size, Rotation or Stacking Order.") } else { tl!("The selection has no key object.") };
            dialog(MATCH, match_rows()).ok_enabled(chosen && source).ok_reason(reason.into()).values(Bind::bound(fields))
        }),
        OPACITY => super::dialogs::open(app, &OPACITY_SPEC, fields, |fields| {
            let (min, max) = (fields.number("min").unwrap_or(0.0), fields.number("max").unwrap_or(100.0));
            dialog(OPACITY, opacity_rows()).ok_enabled(min <= max).values(Bind::bound(fields))
        }),
        SORT => super::dialogs::open(app, &SORT_SPEC, fields, |fields| dialog(SORT, sort_rows()).values(Bind::bound(fields))),
        GUIDES => super::dialogs::open(app, &GUIDES_SPEC, fields, move |fields| dialog(GUIDES, guides_rows(lengths)).values(Bind::bound(fields))),
        MARKS => super::dialogs::open(app, &MARKS_SPEC, fields, move |fields| dialog(MARKS, marks_rows(lengths)).values(Bind::bound(fields))),
        _ => super::dialogs::open(app, &SIZE_SPEC, fields, move |fields| {
            let either = fields.bool("widthOn").unwrap_or(true) || fields.bool("heightOn").unwrap_or(true);
            dialog(SIZE, size_rows(lengths)).ok_enabled(either).ok_reason(tl!("Tick Width or Height.").into()).values(Bind::bound(fields))
        }),
    };
    Some(opened)
}

/// Zoom to Selection: the active view zooms and centres so the selection's bounds fill the
/// window, with a margin. An error with nothing selected.
pub(crate) fn zoom(app: &mut VectorcraftApp) -> Result<Value, String> {
    let Some(st) = app.session.active().filter(|st| !st.selection.objects.is_empty()) else {
        return Err("nothing selected".into());
    };
    let bounds = st.doc.bounds_of(&st.selection.objects, true);
    // At once, as production fitted: a dialog's OK that selects and zooms shows the fit without another frame.
    app.view_now(ViewCommands::FitLayers, bounds);
    Ok(Value::Null)
}

#[cfg(test)]
mod tests;
