//! Perspective plane options: double-clicking a plane widget of the perspective grid (or
//! `ui.perspectivePlane {plane}`) moves that plane to an exact location, alone, with the objects on
//! it, or with copies of them. OK runs `perspective.plane.move`.
//!
//! Fields: `plane` (`left`, `right` or `ground`), `location` (points along the plane's normal; 0
//! is its place in the grid's definition), `objects` (`none`, `move` or `copy`).

use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::LengthUnits;
use serde_json::{Value, json};
use vectorcraft_tools::distort::perspective::{PerspectiveGrid, Plane};

use super::form;
use super::host::open_held;
use crate::VectorcraftApp;
// PLAN: assumed `crate::canvas::general_lengths(app: &VectorcraftApp) -> LengthUnits` (cv.B5b)
use crate::canvas::general_lengths;

/// The dialog kind of the plane options.
pub const KIND: &str = "perspectivePlane";

const OPENING_DOCUMENT: &str = "__openingDocument";
const OPENING_REVERTS: &str = "__openingReverts";

/// What becomes of the objects on the plane: (`objects` value, label).
const OBJECTS: [(&str, &str); 3] =
    [("none", tl_later!("Do Not Move")), ("move", tl_later!("Move All Objects")), ("copy", tl_later!("Copy All Objects"))];

/// The dialog's title: the plane it moves.
fn title(plane: Plane) -> String {
    match plane {
        Plane::Right => tl!("Right Plane"),
        Plane::Ground => tl!("Horizontal Plane"),
        _ => tl!("Left Plane"),
    }
    .into()
}

/// The rows: the location (stored in points, shown in the general unit) and what becomes of the objects.
fn params(lengths: LengthUnits) -> Vec<Param> {
    let objects = OBJECTS.iter().map(|(v, l)| (v.to_string(), tl!(*l).into())).collect();
    vec![
        Param::number("location", tl!("Location:"), 0.0, 1.0, 3).length(lengths),
        Param::new("objects", "", ParamKind::radio(objects, Some("none".into()))),
    ]
}

fn build<'a>(title: &str, lengths: LengthUnits, _fields: &'a mut DialogFields) -> ParamDialog<'a> {
    ParamDialog::new(KIND, title.to_string(), params(lengths))
}

/// Open the options of `plane` (the active plane by default), filled in with its location.
/// Returns an error when the document's grid can't be read.
pub fn open(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let state = app.session().active().ok_or("no document")?;
    let (document, reverts) = (state.uid, state.reverts);
    if let Some(cause) = PerspectiveGrid::unreadable(&state.doc) {
        return Err(cause);
    }
    let g = PerspectiveGrid::current(&state.doc);
    let plane = match p.get("plane").and_then(Value::as_str) {
        Some(s) => Plane::parse(s).ok_or("plane must be left, right or ground")?,
        None => g.plane,
    };
    if plane == Plane::None {
        return Err("no active perspective plane".into());
    }
    let offset = g.offset(plane);
    let lengths = general_lengths(app);
    let ctx = app.ui_ctx().ok_or("no window")?;
    let Value::Object(map) = json!({"plane": plane.id(), "location": offset, "objects": "none"}) else { return Err("no window".into()) };
    let mut fields = form::fields_of(&params(lengths), &map);
    // The held answer carries the drawing and plane from the same opening.
    fields.set(OPENING_DOCUMENT, document.to_string());
    fields.set(OPENING_REVERTS, reverts.to_string());
    let heading = title(plane);
    let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |f| build(&heading, lengths, f));
    // A refusal keeps the dialog open with the reason under its rows.
    let ok = |app: &mut VectorcraftApp, r: &ParamResult| {
        let document = r.fields.text(OPENING_DOCUMENT).and_then(|uid| uid.parse().ok());
        let Some(active) = app.session().active().filter(|state| Some(state.uid) == document) else {
            return Err(tl_later!("Perspective Plane Options can only change the document where it was opened.").to_owned());
        };
        let reverts = r.fields.text(OPENING_REVERTS).and_then(|value| value.parse::<u64>().ok());
        if reverts != Some(active.reverts) {
            return Err(tl_later!("The document was reverted. Reopen this dialog to continue.").to_owned());
        }
        let plane = r.fields.text("plane").ok_or_else(|| tl_later!("The perspective plane is missing").to_owned())?;
        let objects = r.fields.text("objects").unwrap_or("none");
        let p = json!({"plane": plane, "offset": r.fields.number("location").unwrap_or(0.0), "objects": objects});
        app.run("perspective.plane.move", p).map(|_| ())
    };
    open_held(app, dialog, ok).ok_or("no window")?;
    Ok(Value::Null)
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::Plane;

    /// `title` of this module.
    pub fn title(plane: Plane) -> String {
        super::title(plane)
    }
}
