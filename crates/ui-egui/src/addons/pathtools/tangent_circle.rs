//! Tangent Circle in the interface: its dialog (the diameter or the radius, with two shapes selected, and
//! which circle to draw, or all), which previews the circles on the canvas and runs
//! `addon.pathtools.tangentCircle` on OK.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind};
use craft::ui::runtime::env::LengthUnits;
use serde_json::{Value, json};

use crate::VectorcraftApp;
use crate::addons::dialogs::{self, Spec};
use crate::canvas::rulers::general_lengths;

/// The command.
pub const COMMAND: &str = "addon.pathtools.tangentCircle";
/// The radius the command takes (pt).
const RADII: std::ops::RangeInclusive<f64> = 0.01..=1e6;
/// The most circles the command lists.
const MAX_CIRCLES: u64 = 64;
/// The radius the dialog opens on (pt): a diameter of 72 pt.
const RADIUS: f64 = 36.0;

/// How the dialog's values reach the command; the preview's answer says how many circles were found.
pub(crate) static SPEC: Spec = Spec { command: COMMAND, params, found: Some(found), pin_opening_artboard: false };

/// The circle number the choice holds (an option id): 0 is every circle, `k` the k-th, counted from 1.
fn circle(fields: &DialogFields) -> u64 {
    fields.text("circle").and_then(|id| id.parse().ok()).unwrap_or(0)
}

/// The command's parameters: the radius only with two shapes.
fn params(fields: &DialogFields) -> Value {
    let mut p = json!({ "circle": circle(fields) });
    if fields.bool("twoShapes").unwrap_or(false) {
        p["radius"] = json!(fields.number("radius").unwrap_or(RADIUS));
    }
    p
}

/// Takes the preview's answer into the dialog: the circles found, which the Circle choice lists. A preview that
/// failed found none, so the choice goes back to All.
fn found(dialog: &mut HostedParamDialog, answer: Result<&Value, &str>) {
    match answer {
        Ok(result) => dialog.set_field("found", FieldValue::Int(result["found"].as_i64().unwrap_or(0))),
        Err(_) => {
            dialog.set_field("found", FieldValue::Int(0));
            dialog.set_field("circle", FieldValue::Text("0".into()));
        }
    }
}

/// The values of the two [`size_rows`] for a circle of `radius` (pt).
pub(crate) fn size_fields(radius: f64) -> [(&'static str, FieldValue); 2] {
    [("diameter", FieldValue::Number(2.0 * radius)), ("radius", FieldValue::Number(radius))]
}

/// The Diameter and Radius rows of the two Tangent Circle dialogs, which open on `radius` (pt). A change to either
/// row, typed or set through `ui.dialog.set`, updates the other.
pub(crate) fn size_rows(radius: f64, lengths: LengthUnits) -> [Param; 2] {
    let diameter = Param::number("diameter", tl!("Diameter:"), 2.0 * radius, 1.0, 2).length(lengths).on_change(|fields| {
        if let Some(diameter) = fields.number("diameter") {
            fields.set("radius", FieldValue::Number(diameter / 2.0));
        }
    });
    let radius = Param::number("radius", tl!("Radius:"), radius, 1.0, 2).length(lengths).on_change(|fields| {
        if let Some(radius) = fields.number("radius") {
            // The tool's dialog keeps any finite radius to show why it is refused, so doubling one stays finite.
            fields.set("diameter", FieldValue::Number((2.0 * radius).clamp(f64::MIN, f64::MAX)));
        }
    });
    [diameter, radius]
}

/// Opens Tangent Circle's dialog on a diameter of 72 pt and every circle.
pub(crate) fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    // The preview selects the circles it draws, so count the selection once. Three shapes determine the size.
    let two = app.session.active().is_some_and(|st| st.selection.objects.len() == 2);
    let [diameter, radius] = size_fields(RADIUS);
    let fields = DialogFields::from_pairs([
        diameter,
        radius,
        ("circle", FieldValue::Text("0".into())),
        ("twoShapes", FieldValue::Bool(two)),
        ("found", FieldValue::Int(0)),
    ]);
    let lengths = general_lengths(app);
    dialogs::open(app, &SPEC, fields, move |fields| {
        // The command lists at most 64 circles; the choice never holds more.
        let listed = u64::try_from(fields.int("found").unwrap_or(0)).unwrap_or(0).min(MAX_CIRCLES).max(circle(fields).min(MAX_CIRCLES));
        let options =
            std::iter::once(("0".to_string(), tl!("All").into())).chain((1..=listed).map(|n| (n.to_string(), n.to_string().into()))).collect();
        let [diameter, radius] = size_rows(RADIUS, lengths);
        let rows = vec![
            diameter.bounds(Some(2.0 * RADII.start()), Some(2.0 * RADII.end())).enabled_when("twoShapes", FieldValue::Bool(true)),
            radius.bounds(Some(*RADII.start()), Some(*RADII.end())).enabled_when("twoShapes", FieldValue::Bool(true)),
            Param::new("circle", tl!("Circle:"), ParamKind::choice(options, Some("0".into()))),
        ];
        ParamDialog::new(COMMAND, tl!("Tangent Circle"), rows).values(Bind::bound(fields)).previews(true)
    })
}
