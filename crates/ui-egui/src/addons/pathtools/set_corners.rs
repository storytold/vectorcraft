//! Set Corners in the interface: its dialog (radius, corner kind, which anchors: all, the
//! odd-numbered or the even-numbered ones, and the range of corner angles to round), which
//! previews on the canvas and runs `addon.pathtools.cornerSet` on OK, one undo step. It opens on
//! the Corner Tool's radius and kind, every corner angle (0° to 180°).

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, Param, ParamDialog, ParamKind};
use craft::ui::runtime::env::UnitKind;
use serde_json::{Value, json};
use vectorcraft_tools::addons::corner_tool::{ID, MAX_RADIUS, RADIUS};

use crate::VectorcraftApp;
use crate::addons::dialogs::{self, Spec};
use crate::canvas::rulers::general_lengths;

/// The command.
pub const COMMAND: &str = "addon.pathtools.cornerSet";
/// The corner kinds, as the command names them, and their labels.
const KINDS: [(&str, &str); 3] = [("round", "Round"), ("invertedRound", "Inverted Round"), ("chamfer", "Chamfer")];
/// Which anchors, as the command's `every` names them, and their labels.
const EVERY: [(&str, &str); 3] = [("all", "All Anchors"), ("odd", "Odd-Numbered Anchors"), ("even", "Even-Numbered Anchors")];
/// The corner angles the command takes (degrees).
const ANGLES: std::ops::RangeInclusive<f64> = 0.0..=180.0;

/// How the dialog's values reach the command.
pub(crate) static SPEC: Spec = Spec { command: COMMAND, params, found: None, pin_opening_artboard: false };

/// The command's parameters from the dialog's fields.
pub(crate) fn params(fields: &DialogFields) -> Value {
    json!({
        "radius": fields.number("radius").unwrap_or(RADIUS),
        "kind": fields.text("kind").unwrap_or("round"),
        "every": fields.text("every").unwrap_or("all"),
        "minAngle": fields.number("minAngle").unwrap_or(*ANGLES.start()),
        "maxAngle": fields.number("maxAngle").unwrap_or(*ANGLES.end()),
    })
}

/// The choice options of `list`, as `(id, label)`.
fn choice(list: &[(&str, &'static str)]) -> ParamKind {
    ParamKind::choice(list.iter().map(|&(id, label)| (id.to_string(), tl!(label).into())).collect(), list.first().map(|(id, _)| id.to_string()))
}

/// Opens Set Corners' dialog on the Corner Tool's radius and kind, every anchor and every corner angle.
pub(crate) fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let options = app.session.tool_options_of(ID);
    let radius = options["radius"].as_f64().unwrap_or(RADIUS);
    let kind = options["kind"].as_str().unwrap_or("round").to_string();
    let fields = DialogFields::from_pairs([
        ("radius", FieldValue::Number(radius)),
        ("kind", FieldValue::Text(kind)),
        ("every", FieldValue::Text("all".into())),
        ("minAngle", FieldValue::Number(*ANGLES.start())),
        ("maxAngle", FieldValue::Number(*ANGLES.end())),
    ]);
    let lengths = general_lengths(app);
    dialogs::open(app, &SPEC, fields, move |fields| {
        // Only the corners whose sides meet at an angle in this range: small for a sharp spike, near 180° for a
        // shallow bend. Each end is bounded by the other, so a typed end past the other clamps.
        let (min, max) = (fields.number("minAngle").unwrap_or(*ANGLES.start()), fields.number("maxAngle").unwrap_or(*ANGLES.end()));
        let rows = vec![
            Param::number("radius", tl!("Radius:"), RADIUS, 1.0, 2).length(lengths).bounds(Some(0.0), Some(MAX_RADIUS)),
            Param::new("kind", tl!("Corner:"), choice(&KINDS)),
            Param::new("every", tl!("Anchors:"), choice(&EVERY)),
            Param::number("minAngle", tl!("Angle:"), *ANGLES.start(), 1.0, 1).unit(UnitKind::Degrees).bounds(Some(*ANGLES.start()), Some(max)),
            Param::number("maxAngle", tl!("to"), *ANGLES.end(), 1.0, 1).unit(UnitKind::Degrees).bounds(Some(min), Some(*ANGLES.end())),
        ];
        ParamDialog::new(COMMAND, tl!("Set Corners"), rows).values(Bind::bound(fields)).previews(true)
    })
}
