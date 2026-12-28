//! Make Numbers Sequence's dialog: the start, end and step, zeros, the order the type objects are
//! numbered in and what each number replaces. It previews on the canvas and runs
//! `addon.type.numbers` on OK.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, Param, ParamDialog, ParamKind};
use serde_json::{Value, json};

use crate::VectorcraftApp;
use crate::addons::dialogs::{self, Spec};

/// The command the dialog runs.
pub const COMMAND: &str = "addon.type.numbers";
const ORDERS: [(&str, &str); 3] = [("stacking", "By Stacking Order"), ("rows", "By Rows"), ("columns", "By Columns")];
const REPLACES: [(&str, &str); 3] = [("all", "Whole Text"), ("numbers", "Numbers in Text"), ("placeholder", "Only {%n} Placeholder")];
/// The seeds the dialog offers.
const SEEDS: u64 = 1_000_000;
/// The largest start, end or step, as the command takes it.
const MAX_VALUE: f64 = 1e12;

/// How the dialog's values reach the command.
pub(crate) static SPEC: Spec = Spec { command: COMMAND, params, found: None, pin_opening_artboard: false };

/// The command's parameters from the dialog's fields.
pub(crate) fn params(fields: &DialogFields) -> Value {
    let to_last = fields.bool("toLast").unwrap_or(true);
    let mut p = json!({
        "start": fields.number("start").unwrap_or(1.0),
        "step": fields.number("step").unwrap_or(1.0),
        "order": fields.text("order").unwrap_or("stacking"),
        "replace": fields.text("replace").unwrap_or("all"),
        "shuffle": fields.bool("shuffle").unwrap_or(false),
        "seed": fields.int("seed").unwrap_or(0),
        "leadingZeros": fields.bool("leadingZeros").unwrap_or(true),
        "trailingZeros": fields.bool("trailingZeros").unwrap_or(false),
    });
    if !to_last {
        p["end"] = json!(fields.number("end").unwrap_or(10.0));
        p["removeUnused"] = json!(fields.bool("removeUnused").unwrap_or(false));
    }
    if fields.bool("leadingZeros").unwrap_or(true) && fields.bool("fixedDigits").unwrap_or(false) {
        p["digits"] = json!(fields.int("digits").unwrap_or(3));
    }
    p
}

/// The radio choice over `list`'s `(id, label)` pairs, on its first.
fn radio(list: &[(&str, &'static str)]) -> ParamKind {
    ParamKind::radio(list.iter().map(|&(id, label)| (id.to_string(), tl!(label).into())).collect(), list.first().map(|(id, _)| id.to_string()))
}

/// Opens the dialog numbering from 1 by 1 to the last type object, in stacking order, replacing the
/// whole text, with a new seed each time the document has changed.
pub(crate) fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let seed = app.session.active().map_or(0, |st| st.revision % SEEDS);
    let fields = DialogFields::from_pairs([
        ("start", FieldValue::Number(1.0)),
        ("step", FieldValue::Number(1.0)),
        ("toLast", FieldValue::Bool(true)),
        ("end", FieldValue::Number(10.0)),
        ("removeUnused", FieldValue::Bool(false)),
        ("shuffle", FieldValue::Bool(false)),
        ("seed", FieldValue::Int(i64::try_from(seed).unwrap_or(0))),
        ("leadingZeros", FieldValue::Bool(true)),
        ("fixedDigits", FieldValue::Bool(false)),
        ("digits", FieldValue::Int(3)),
        ("trailingZeros", FieldValue::Bool(false)),
        ("order", FieldValue::Text("stacking".into())),
        ("replace", FieldValue::Text("all".into())),
    ]);
    dialogs::open(app, &SPEC, fields, |fields| {
        let value = |key: &'static str, label, start| Param::number(key, label, start, 1.0, 6).bounds(Some(-MAX_VALUE), Some(MAX_VALUE));
        let last = FieldValue::Bool(false);
        let rows = vec![
            Param::section(tl!("Numbers")),
            value("start", tl!("Start:"), 1.0).beside_next(),
            value("step", tl!("Step:"), 1.0),
            Param::new("toLast", tl!("Number to Last Text"), ParamKind::bool(true)),
            value("end", tl!("End:"), 10.0).enabled_when("toLast", last.clone()),
            Param::new("removeUnused", tl!("Remove Unused Texts"), ParamKind::bool(false)).enabled_when("toLast", last),
            Param::new("shuffle", tl!("Shuffle Numbers"), ParamKind::bool(false)),
            Param::new("seed", tl!("Seed:"), ParamKind::int(Some(0), Some(i64::try_from(SEEDS - 1).unwrap_or(i64::MAX)), 0))
                .enabled_when("shuffle", FieldValue::Bool(true)),
            Param::section(tl!("Zeros")),
            Param::new("leadingZeros", tl!("Leading Zeros"), ParamKind::bool(true)),
            Param::new("fixedDigits", tl!("Fixed Number of Digits"), ParamKind::bool(false)).enabled_when("leadingZeros", FieldValue::Bool(true)),
            Param::new("digits", tl!("Digits:"), ParamKind::int(Some(1), Some(30), 3))
                .enabled_when("fixedDigits", FieldValue::Bool(true))
                .and_enabled_when_in("leadingZeros", [FieldValue::Bool(true)]),
            Param::new("trailingZeros", tl!("Trailing Zeros"), ParamKind::bool(false)),
            Param::new("order", tl!("Order:"), radio(&ORDERS)).enabled_when("shuffle", FieldValue::Bool(false)),
            Param::new("replace", tl!("Replace:"), radio(&REPLACES)).beside_previous(),
        ];
        ParamDialog::new(COMMAND, tl!("Make Numbers Sequence"), rows).values(Bind::bound(fields)).previews(true)
    })
}

#[cfg(test)]
mod tests;
