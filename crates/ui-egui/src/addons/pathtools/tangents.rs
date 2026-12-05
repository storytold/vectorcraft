//! Common Tangents in the interface: one dialog for the tangent lines of two shapes and for circles joined by a smooth
//! bridge. It picks the kind of tangent, the centerline and Connect tangents (the two tangents of each kind joined into
//! one closed shape). With External, Straight keeps the tangent lines and Curved joins the circles along concave arcs
//! instead (the arcs' radius as a percentage of the smaller circle's radius, or with Constant Gap that radius plus a
//! gap; the reach, unavailable with two circles selected; Keep Originals), as `addon.pathtools.bridge` does. It
//! previews on the canvas and runs `addon.pathtools.commonTangents` on OK. Smooth Bridge's command id opens the same
//! dialog with External and Curved on.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, Param, ParamDialog, ParamKind};
use craft::ui::runtime::env::UnitKind;
use serde_json::{Value, json};

use crate::VectorcraftApp;
use crate::addons::dialogs::{self, Spec};
use crate::canvas::rulers::general_lengths;

use super::{COMMON_TANGENTS, TANGENT_KINDS};

/// Smooth Bridge's command, which opens this dialog with External and Curved on.
pub const BRIDGE: &str = "addon.pathtools.bridge";
/// The kind of tangent the dialog opens with.
const TANGENTS: &str = "all";
/// The tangents that Curved replaces with arcs.
const EXTERNAL: &str = "external";
/// What joins the circles with External, and its labels; the first is the default.
const SIDES: [(&str, &str); 2] = [("straight", "Straight"), ("curved", "Curved")];
/// The radius the command takes (%), and its default.
const RADII: std::ops::RangeInclusive<f64> = 1.0..=1000.0;
const RADIUS: f64 = 100.0;
/// The gap the command takes (pt), and the dialog's first one.
const GAPS: std::ops::RangeInclusive<f64> = 0.0..=1000.0;
const GAP: f64 = 4.0;
/// The reach the command takes (pt), and its default.
const REACHES: std::ops::RangeInclusive<f64> = 0.0..=10000.0;
const REACH: f64 = 10.0;

/// How the dialog's values reach the command.
pub(crate) static SPEC: Spec = Spec { command: COMMON_TANGENTS, params, found: None, pin_opening_artboard: false };

/// Whether the fields ask for a curved bridge: External with Curved.
fn curved(fields: &DialogFields) -> bool {
    fields.text("tangents") == Some(EXTERNAL) && fields.text("sides") == Some("curved")
}

/// The command's parameters from the dialog's fields: the tangent lines' kind, centerline and Connect tangents, or for
/// a curved bridge the radius (or with Constant Gap the gap), the reach and Keep Originals.
fn params(fields: &DialogFields) -> Value {
    if !curved(fields) {
        return json!({
            "tangents": fields.text("tangents").unwrap_or(TANGENTS),
            "centerline": fields.bool("centerline").unwrap_or(false),
            "connect": fields.bool("connect").unwrap_or(false),
        });
    }
    let (reach, keep) = (fields.number("reach").unwrap_or(REACH), fields.bool("keepOriginals").unwrap_or(false));
    if fields.bool("constantGap").unwrap_or(false) {
        json!({ "tangents": EXTERNAL, "curved": true, "gap": fields.number("gap").unwrap_or(GAP), "reach": reach, "keepOriginals": keep })
    } else {
        json!({ "tangents": EXTERNAL, "curved": true, "radius": fields.number("radius").unwrap_or(RADIUS), "reach": reach, "keepOriginals": keep })
    }
}

/// Opens Common Tangents' dialog for the tangent lines.
pub(crate) fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    open_with(app, false)
}

/// Opens Common Tangents' dialog with External and Curved on, for Smooth Bridge's command.
pub(crate) fn open_connected(app: &mut VectorcraftApp) -> Result<Value, String> {
    open_with(app, true)
}

fn open_with(app: &mut VectorcraftApp, bridge: bool) -> Result<Value, String> {
    // The reach applies to three or more circles; two are bridged at any distance. Counted once, before a preview
    // replaces the selection with its result, with a selected group counting the objects inside it.
    let many = app.session.doc().map(|doc| members(&doc.doc, &doc.selection.objects) > 2).unwrap_or(true);
    let fields = DialogFields::from_pairs([
        ("tangents", FieldValue::from(if bridge { EXTERNAL } else { TANGENTS })),
        ("centerline", FieldValue::Bool(false)),
        ("connect", FieldValue::Bool(bridge)),
        ("sides", FieldValue::from(if bridge { "curved" } else { "straight" })),
        ("constantGap", FieldValue::Bool(false)),
        ("radius", FieldValue::Number(RADIUS)),
        ("gap", FieldValue::Number(GAP)),
        ("reach", FieldValue::Number(REACH)),
        ("keepOriginals", FieldValue::Bool(false)),
        ("many", FieldValue::Bool(many)),
    ]);
    let lengths = general_lengths(app);
    dialogs::open(app, &SPEC, fields, move |fields| {
        let kinds = TANGENT_KINDS.iter().map(|(label, id)| ((*id).to_owned(), tl!(label).into())).collect();
        let sides = SIDES.iter().map(|(id, label)| ((*id).to_owned(), tl!(label).into())).collect();
        let curved = || ["curved"];
        // Picking another kind of tangent goes back to Straight, so Curved only holds while External does.
        let rows = vec![
            Param::new("tangents", tl!("Tangents:"), ParamKind::choice(kinds, Some(TANGENTS.to_owned()))).resets(["sides"]),
            Param::new("centerline", tl!("Centerline"), ParamKind::bool(false)).enabled_when("sides", "straight"),
            // A curved bridge is always connected.
            Param::new("connect", tl!("Connect tangents"), ParamKind::bool(false)).enabled_when("sides", "straight").disabled_value(true),
            Param::new("sides", tl!("Sides"), ParamKind::radio(sides, Some(SIDES[0].0.to_owned()))).visible_when("tangents", EXTERNAL),
            Param::new("constantGap", tl!("Constant Gap"), ParamKind::bool(false))
                .visible_when("tangents", EXTERNAL)
                .enabled_when_in("sides", curved()),
            Param::number("gap", tl!("Gap:"), GAP, 1.0, 2)
                .length(lengths)
                .bounds(Some(*GAPS.start()), Some(*GAPS.end()))
                .visible_when("tangents", EXTERNAL)
                .visible_when_in("constantGap", [true])
                .enabled_when_in("sides", curved()),
            Param::number("radius", tl!("Radius:"), RADIUS, 1.0, 0)
                .unit(UnitKind::Percent)
                .bounds(Some(*RADII.start()), Some(*RADII.end()))
                .visible_when("tangents", EXTERNAL)
                .visible_when_in("constantGap", [false])
                .enabled_when_in("sides", curved()),
            Param::number("reach", tl!("Reach:"), REACH, 1.0, 2)
                .length(lengths)
                .bounds(Some(*REACHES.start()), Some(*REACHES.end()))
                .visible_when("tangents", EXTERNAL)
                .enabled_when_in("sides", curved())
                .and_enabled_when_in("many", [true]),
            Param::new("keepOriginals", tl!("Keep Originals"), ParamKind::bool(false))
                .visible_when("tangents", EXTERNAL)
                .enabled_when_in("sides", curved()),
        ];
        ParamDialog::new(COMMON_TANGENTS, tl!("Common Tangents"), rows).previews(true).values(Bind::bound(fields))
    })
}

/// How many objects the command bridges for objects `ids`: each one, or for a group (a clipping group excepted) the
/// objects inside it, at any depth; an object given twice, or with its group, counts once.
fn members(doc: &vectorcraft_doc::Document, ids: &[vectorcraft_doc::NodeId]) -> usize {
    fn visit(n: &vectorcraft_doc::Node, out: &mut std::collections::BTreeSet<vectorcraft_doc::NodeId>) {
        match &n.kind {
            vectorcraft_doc::NodeKind::Group { children, clip: false } => children.iter().for_each(|c| visit(c, out)),
            _ => {
                out.insert(n.id);
            }
        }
    }
    let mut out = std::collections::BTreeSet::new();
    for n in ids.iter().filter_map(|&id| doc.node(id)) {
        visit(n, &mut out);
    }
    out.len()
}

#[cfg(test)]
mod tests;
