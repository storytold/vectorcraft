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
const OBJECTS: [(&str, &str); 3] = [("none", "Do Not Move"), ("move", "Move All Objects"), ("copy", "Copy All Objects")];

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
    let objects = OBJECTS.iter().map(|(v, l)| (v.to_string(), (*l).into())).collect();
    vec![
        Param::number("location", tl!("Location:"), 0.0, 1.0, 3).length(lengths),
        Param::new("objects", "", ParamKind::radio(objects, Some("none".into()))),
    ]
}

fn build<'a>(title: &str, lengths: LengthUnits, _fields: &'a mut DialogFields) -> ParamDialog<'a> {
    ParamDialog::new(KIND, title.to_string(), params(lengths))
}

/// Open the options of `plane` (`{plane}`; default the active plane), filled in with its location.
pub fn open(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let state = app.session.active().ok_or("no document")?;
    let (document, reverts) = (state.uid, state.reverts);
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
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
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
        let Some(active) = app.session.active().filter(|state| Some(state.uid) == document) else {
            return Err(tl!("Perspective Plane Options can only change the document where it was opened.").to_owned());
        };
        let reverts = r.fields.text(OPENING_REVERTS).and_then(|value| value.parse::<u64>().ok());
        if reverts != Some(active.reverts) {
            return Err(tl!("The document was reverted. Reopen this dialog to continue.").to_owned());
        }
        let plane = r.fields.text("plane").ok_or_else(|| tl!("The perspective plane is missing").to_owned())?;
        let objects = r.fields.text("objects").unwrap_or("none");
        let p = json!({"plane": plane, "offset": r.fields.number("location").unwrap_or(0.0), "objects": objects});
        app.run("perspective.plane.move", p).map(|_| ())
    };
    open_held(app, dialog, ok).ok_or("no window")?;
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft::ui::dialog::DialogHost;
    use vectorcraft_engine::Session;
    use vectorcraft_tools::{PointerEvent, PointerKind};

    include!("../tests/support/dialogs/perspective_plane/tests.rs");

    #[test]
    fn double_clicking_a_plane_widget_opens_its_options_and_ok_moves_it() {
        let mut app = app();
        app.run("perspective.grid.preset", json!({"kind": 2})).unwrap();
        let id = app.run("shape.rectangle", json!({"x": 450, "y": 380, "width": 60, "height": 60})).unwrap()["id"].clone();
        app.run("perspective.attach", json!({"ids": [id], "plane": "right"})).unwrap();
        let g = PerspectiveGrid::current(&app.session.active().unwrap().doc);
        let (_, w) = g.plane_widgets().into_iter().find(|(p, _)| *p == Plane::Right).unwrap();
        app.select_tool("perspectiveGrid");
        let view = app.view_info();
        crate::canvas::dispatch(&mut app, &PointerEvent::new(PointerKind::DoubleClick, w.x, w.y), view);
        let (_, fields) = the_dialog(&app);
        assert_eq!((fields["plane"].as_str(), fields["location"].as_f64()), (Some("right"), Some(0.0)));
        set(&app, "location", json!(40.0));
        set(&app, "objects", json!("copy"));
        ok(&mut app);
        let doc = &app.session.active().unwrap().doc;
        assert_eq!(PerspectiveGrid::current(doc).right_offset, 40.0);
        assert_eq!(doc.layers[0].children().unwrap().len(), 2, "copied");
        // The UI command opens it too; unknown planes are refused.
        host(&app, |h| h.open_dialogs().iter().map(|d| d.id).collect::<Vec<_>>())
            .into_iter()
            .for_each(|id| drop(host(&app, |h| h.take_by_id::<HostedParamDialog>(id))));
        app.run("ui.perspectivePlane", json!({"plane": "ground"})).unwrap();
        assert_eq!(the_dialog(&app).1["plane"], "ground");
        assert_eq!(title(Plane::Ground), "Horizontal Plane");
        assert!(app.run("ui.perspectivePlane", json!({"plane": "up"})).is_err());
    }
}
