//! Create Screen Print Marks in the interface (Object › Plug-ins › Color Effects › Create Screen
//! Print Marks…): a dialog for where the registration targets go, their size, stroke weight, inset
//! and ink, the spot ink and file lines with their type size and place, and whether every artboard
//! gets marks. It previews on the canvas and runs `addon.color.screenMarks` on OK.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, Param, ParamDialog, ParamKind};
use serde_json::{Value, json};
use vectorcraft_color::swatch::REGISTRATION;

use crate::VectorcraftApp;
use crate::addons::dialogs::{self, Spec};
use crate::canvas::rulers::{general_lengths, stroke_lengths, type_lengths};

/// The command.
pub const COMMAND: &str = "addon.color.screenMarks";
/// The target positions: (the command's name, the dialog's label), in the command's order.
pub const POSITIONS: [(&str, &str); 8] = [
    ("topLeft", "Top Left"),
    ("top", "Top Center"),
    ("topRight", "Top Right"),
    ("left", "Left Center"),
    ("right", "Right Center"),
    ("bottomLeft", "Bottom Left"),
    ("bottom", "Bottom Center"),
    ("bottomRight", "Bottom Right"),
];
/// The lines of the dialog's position check boxes, as places in [`POSITIONS`]: the top corners, the bottom corners,
/// the top and bottom centers, then the left and right centers.
const LINES: [[usize; 2]; 4] = [[0, 2], [5, 7], [1, 6], [3, 4]];
/// The positions ticked when the dialog opens: the command's default.
const TICKED: [&str; 4] = ["top", "bottom", "left", "right"];

/// How the dialog's values reach the command.
pub(crate) static SPEC: Spec = Spec { command: COMMAND, params, found: None, pin_opening_artboard: false };

/// The positions ticked in `fields`, in the command's order.
fn ticked(fields: &DialogFields) -> Vec<&'static str> {
    POSITIONS.iter().filter(|(key, _)| fields.bool(key).unwrap_or(false)).map(|(key, _)| *key).collect()
}

/// Whether `fields` ask for anything to be drawn: a target, the file line, or the spot ink line of a document
/// that has spot inks (`spots`).
fn draws(fields: &DialogFields, spots: bool) -> bool {
    !ticked(fields).is_empty() || (spots && fields.bool("inks").unwrap_or(false)) || fields.bool("info").unwrap_or(false)
}

/// The command's params from the dialog's fields.
pub(crate) fn params(fields: &DialogFields) -> Value {
    json!({
        "positions": ticked(fields),
        "size": fields.number("size").unwrap_or(36.0),
        "weight": fields.number("weight").unwrap_or(1.0),
        "inset": fields.number("inset").unwrap_or(18.0),
        "ink": fields.text("ink").unwrap_or(REGISTRATION),
        "inks": fields.bool("inks").unwrap_or(false),
        "info": fields.bool("info").unwrap_or(false),
        "textSize": fields.number("textSize").unwrap_or(9.0),
        "textPlace": fields.text("textPlace").unwrap_or("bottom"),
        "textAlign": fields.text("textAlign").unwrap_or("left"),
        "allArtboards": fields.bool("allArtboards").unwrap_or(false),
    })
}

/// Opens Create Screen Print Marks' dialog on the command's defaults. The ink list is [Registration] and the
/// document's spot swatches, read once, when it opens.
pub(crate) fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let mut inks = vec![REGISTRATION.to_string()];
    if let Some(st) = app.session.active() {
        inks.extend(
            st.doc
                .swatches_iter()
                .filter(|w| w.spot && w.name != REGISTRATION && w.tint_of().is_none() && w.paint.color().is_some())
                .map(|w| w.name.clone()),
        );
    }
    let mut fields = DialogFields::from_pairs([
        ("size", FieldValue::Number(36.0)),
        ("weight", FieldValue::Number(1.0)),
        ("inset", FieldValue::Number(18.0)),
        ("ink", FieldValue::Text(REGISTRATION.into())),
        ("inks", FieldValue::Bool(false)),
        ("info", FieldValue::Bool(false)),
        ("textSize", FieldValue::Number(9.0)),
        ("textPlace", FieldValue::Text("bottom".into())),
        ("textAlign", FieldValue::Text("left".into())),
        ("allArtboards", FieldValue::Bool(false)),
    ]);
    for (key, _) in POSITIONS {
        fields.set(key, FieldValue::Bool(TICKED.contains(&key)));
    }
    let (lengths, strokes, types) = (general_lengths(app), stroke_lengths(app), type_lengths(app));
    dialogs::open(app, &SPEC, fields, move |fields| {
        let ink_choices = inks.iter().map(|name| (name.clone(), name.clone().into())).collect();
        let places = vec![("bottom".to_string(), tl!("Bottom").into()), ("top".to_string(), tl!("Top").into())];
        let aligns = vec![("left".to_string(), tl!("Left").into()), ("right".to_string(), tl!("Right").into())];
        let mut rows = vec![Param::section(tl!("Targets:"))];
        // Two opposite positions on each line.
        rows.extend(LINES.concat().into_iter().map(|at| {
            let (key, label) = POSITIONS[at];
            let row = Param::new(key, tl!(label), ParamKind::bool(TICKED.contains(&key)));
            if LINES.iter().any(|[first, _]| *first == at) { row } else { row.beside_previous() }
        }));
        rows.extend([
            Param::number("size", tl!("Size:"), 36.0, 1.0, 2).length(lengths).bounds(Some(4.0), Some(1000.0)).beside_next(),
            Param::number("weight", tl!("Weight:"), 1.0, 0.1, 2).length(strokes).bounds(Some(0.1), Some(20.0)),
            Param::number("inset", tl!("Inset:"), 18.0, 1.0, 2).length(lengths).bounds(Some(-1000.0), Some(1000.0)),
            Param::new("ink", tl!("Ink:"), ParamKind::choice(ink_choices, Some(REGISTRATION.into()))),
            Param::section(tl!("Text:")),
            Param::new("inks", tl!("Spot Ink Names"), ParamKind::bool(false)),
            Param::new("info", tl!("File Name and Date"), ParamKind::bool(false)).beside_previous(),
            Param::number("textSize", tl!("Type Size:"), 9.0, 1.0, 1).length(types).bounds(Some(4.0), Some(72.0)),
            Param::new("textPlace", tl!("Place:"), ParamKind::choice(places, Some("bottom".into()))).beside_next(),
            Param::new("textAlign", tl!("Align:"), ParamKind::choice(aligns, Some("left".into()))),
            Param::new("allArtboards", tl!("All Artboards"), ParamKind::bool(false)),
        ]);
        let ok = draws(fields, inks.len() > 1);
        ParamDialog::new(COMMAND, tl!("Create Screen Print Marks"), rows)
            .ok_enabled(ok)
            .ok_reason(tl!("Tick a target or a line of text.").into())
            .values(Bind::bound(fields))
            .previews(true)
    })
}

#[cfg(test)]
mod tests;
