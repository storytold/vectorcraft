//! Path Length panel: the selection's total path length (every path in it summed — a compound
//! path's and a selected group's paths included), editable to uniformly scale the selection, about
//! its centre, to a new length (`object.setLength`). Unlike Illustrator's Document Info, which only
//! reports a path's length, this field can be typed into.

use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::{Shade, Text};
use craft::ui::form::Field;
use craft::ui::text::NumberField;
use egui::Ui;
use serde_json::json;

use crate::VectorcraftApp;
use crate::canvas::general_lengths;

pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some(st) = app.session.active() else {
        Text::new(tl!("No document")).shade(Shade::Muted).show(ui);
        return;
    };
    let ids = st.selection.objects.clone();
    let len = app.session.selection_length(&ids).filter(|l| *l > 1e-9);
    let has = !ids.is_empty() && len.is_some();
    Field::new(tl!("Length:")).enabled(has).show(ui, |ui, _| {
        let out = NumberField::length(tl!("Length:"), Bind::given(len), general_lengths(app)).enabled(has).show(ui);
        if let Some(v) = out.events.committed().copied().flatten()
            && v > 0.0
            && let Err(e) = app.run("object.setLength", json!({"length": v}))
        {
            app.status(e);
        }
    });
    if !ids.is_empty() && len.is_none() {
        Text::new(tl!("Selection has no length to scale")).shade(Shade::Muted).show(ui);
    }
}
