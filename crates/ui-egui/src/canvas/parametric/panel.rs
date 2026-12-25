//! The same dock body for the icon flyout, a dock tab or a floating panel.
use super::overlays::Group;
use super::{
    Align2, CanvasSpace, Document, Pick, Rect, Sketch, Stage, Ui, VectorcraftApp, applicable, command, formatted, json, measurements, model, names,
    reset_document, selected, start, vec2,
};
use craft::behavior::IconId;
use craft::keymap::CommandRef;
use craft::ui::buttons::{Button, IconButton};
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout::RowAlign;
use craft::ui::layout_components::Row;
use craft::ui::menu::PanelRow;
use craft::ui::popover::Popover;
use craft::ui::runtime::commands::{CommandState, CommandStates};
use craft::ui::runtime::focus::{self, FocusTarget};
use craft::ui::text::TextField;

use craft::ui::style::TypeRole;

pub(crate) fn menu_rows(app: &VectorcraftApp) -> Vec<PanelRow> {
    if !app.session.prefs.parametric_relations {
        return Vec::new();
    }
    vec![PanelRow::Command(CommandRef::new("sketch.autoRelations"))]
}

pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    if !app.session.prefs.parametric_relations {
        return;
    }
    states.set(
        CommandRef::new("sketch.autoRelations"),
        CommandState::new().title(tl!("Auto Relations")).enabled(app.session.active().is_some()).checked(app.session.prefs.pen_auto_relations),
    );
}

pub(crate) fn auto_relations(app: &mut VectorcraftApp, ui: &mut Ui) {
    let on = app.session.prefs.pen_auto_relations;
    let out = Checkbox::new(Bind::given(on))
        .label(tl!("Auto Relations"))
        .tooltip(tl!("Save inferred relations as you draw with the Pen. Turning this off keeps existing relations."))
        .show(ui);
    if let Some(value) = out.value().copied()
        && value != on
        && let Err(e) = app.run("prefs.set", json!({"key":"penAutoRelations","value":value}))
    {
        app.status(e);
    }
}

fn heading(ui: &mut Ui, name: impl Into<String>) {
    Text::new(name.into()).role(TypeRole::BodyStrong).show(ui);
}

fn caption(ui: &mut Ui, text: impl Into<String>) {
    Text::new(text.into()).role(TypeRole::Caption).shade(Shade::Muted).show(ui);
}

fn remove(ui: &mut Ui, label: String) -> bool {
    IconButton::new(IconId::new("trash-2")).label(label.clone()).tooltip(label).show(ui).clicked()
}

/// Keep the field anchored to the drawing, even across a pan or zoom. The
/// click supplies a location only. A failed solve never creates a draft rule.
pub(super) fn inline_dimension(app: &mut VectorcraftApp, ui: &mut Ui, space: &CanvasSpace, doc: &Document, sketch: &Sketch) {
    let Some(Stage::Inline(point)) = app.sketch.editor.as_ref().map(|e| e.stage) else { return };
    let Some(mut ed) = app.sketch.editor.take() else { return };
    if ed.index.is_some_and(|i| sketch.rules.get(i).is_none_or(|r| r.picks != ed.picks || r.kind != ed.kind))
        || model::measure(doc, ed.kind, &ed.picks).is_err()
    {
        app.sketch.cancel();
        return;
    }
    let at = space.view.to_screen(point);
    let bounds = space.view.rect;
    if let Some(anchor) = model::label_point(doc, &ed.picks) {
        let cutout = Rect::from_center_size(at, vec2(122., 30.));
        measurements::paint(&ui.painter().with_clip_rect(bounds), space, ed.guide(doc, sketch), space.view.to_screen(anchor), cutout);
    }
    let mut save = false;
    let mut cancel = false;
    let area = egui::Area::new(egui::Id::unique("dimension entry"))
        .order(egui::Order::Foreground)
        .fixed_pos(at)
        .default_size(vec2(120., 28.))
        .pivot(Align2::CENTER_CENTER)
        .movable(false)
        .constrain_to(bounds)
        .show(ui.ctx(), |ui| {
            let out = TextField::new(tl!("Dimension value"), Bind::given(ed.field.clone()))
                .id_salt("inline-dimension-value")
                .edit_target((ed.kind.label(), ed.index, &ed.picks))
                .compact()
                .width_chars(14)
                .centred()
                .select_all(ed.focus)
                .select_on_focus()
                .submits()
                .limit(256_usize)
                .show(ui);
            // The press that placed the field may also land on it. Set the
            // selection on release, before routing the first typed character.
            if ed.focus && focus::request(ui.ctx(), FocusTarget::Id(out.response.id)) {
                ed.focus = ui.input(|i| i.pointer.primary_down()) || ui.is_sizing_pass() || ed.panel_opened;
            }
            if let Some(value) = out.events.value()
                && ed.field != *value
            {
                app.sketch.error.clear();
                ed.field.clone_from(value);
            }
            save = out.submitted;
            cancel = out.escaped;
        });
    if cancel || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.sketch.cancel();
        app.sketch.manual = None;
        app.sketch.error.clear();
        // Drop the overlay's hit region in this frame too, so the very
        // next click can place another measurement in the same spot.
        ui.ctx().request_discard("cancel on-canvas dimension");
        return;
    }
    if save {
        // The stored label origin is 28 screen points below its text.
        let position = space.view.to_doc(at + vec2(0., 28.));
        ui.ctx().request_repaint();
        if ed.submit(app, Some(position)) {
            ui.ctx().request_discard("show solved dimension");
            return;
        }
    }
    if !app.sketch.error.is_empty() {
        let below = area.response.rect.bottom() + 68. < bounds.bottom();
        let edge = if below { area.response.rect.center_bottom() + vec2(0., 4.) } else { area.response.rect.center_top() - vec2(0., 4.) };
        egui::Area::new(egui::Id::unique("dimension entry error"))
            .order(egui::Order::Foreground)
            .fixed_pos(edge)
            .pivot(if below { Align2::CENTER_TOP } else { Align2::CENTER_BOTTOM })
            .constrain_to(bounds)
            .movable(false)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width(285.);
                    Text::new(app.sketch.error.clone()).show(ui);
                });
            });
    }
    app.sketch.editor = Some(ed);
}

fn edit_dimension(app: &mut VectorcraftApp, ui: &mut Ui, doc: &Document, sketch: &Sketch) {
    let Some(mut ed) = app.sketch.editor.take() else { return };
    if let Some(i) = ed.index
        && sketch.rules.get(i).is_none_or(|r| r.picks != ed.picks || r.kind != ed.kind)
    {
        return;
    }
    heading(ui, tl!(ed.kind.title(doc, &ed.picks)));
    caption(ui, names(&ed.picks));
    if matches!(ed.stage, Stage::Inline(_)) {
        // The dock assigns initial focus as it opens a flyout. Transfer it
        // back to the on-canvas field after the flyout has actually drawn.
        if ed.panel_opened && !ui.is_sizing_pass() {
            ed.focus = true;
            ed.panel_opened = false;
            ui.ctx().request_repaint();
        }
        caption(ui, tl!("Type on the canvas. Return applies the value. Esc cancels."));
        if Button::new(tl!("Cancel")).show(ui).clicked() {
            app.sketch.manual = None;
            app.sketch.error.clear();
        } else {
            app.sketch.editor = Some(ed);
        }
        return;
    }
    if matches!(ed.stage, Stage::Preview) {
        caption(ui, tl!("Click on the canvas to place and type a value."));
    }
    if matches!(ed.stage, Stage::Place) {
        Text::new(tl!("Click to place the dimension. Esc cancels.")).show(ui);
        if Button::new(tl!("Back")).show(ui).clicked() {
            ed.stage = Stage::Preview;
            ed.focus = true;
        }
        app.sketch.editor = Some(ed);
        return;
    }
    let mut save = false;
    let mut cancel = false;
    Field::new(tl!("Value")).show(ui, |ui, _| {
        let out = TextField::new(tl!("Value"), Bind::given(ed.field.clone()))
            .id_salt("dimension-value")
            .edit_target((ed.kind.label(), ed.index, &ed.picks))
            .select_on_focus()
            .submits()
            .limit(256_usize)
            .enabled(!ed.reference)
            .tooltip(tl!("Enter a length, angle or formula, such as 25 mm or width / 2."))
            .show(ui);
        if ed.focus && !ed.reference && focus::request(ui.ctx(), FocusTarget::Id(out.response.id)) {
            ed.focus = false;
        }
        if let Some(value) = out.events.value() {
            ed.typed |= ed.field != *value;
            ed.field.clone_from(value);
        }
        save |= out.submitted;
        cancel |= out.escaped;
    });
    if let Some(v) = Checkbox::new(Bind::given(ed.reference))
        .label(tl!("Reference only"))
        .tooltip(tl!("Measure the artwork without changing its geometry."))
        .show(ui)
        .value()
        .copied()
    {
        ed.reference = v;
        ed.focus = !v;
    }
    Row::new().wrap(true).show(ui, |ui, _| {
        save |= Button::new(tl!("Apply")).show(ui).clicked();
        if ed.index.is_none() && Button::new(tl!("Place on canvas")).show(ui).clicked() {
            ed.stage = Stage::Place;
        }
        cancel |= Button::new(tl!("Cancel")).show(ui).clicked();
    });
    if save && ed.submit(app, None) {
        return;
    }
    if !cancel {
        app.sketch.editor = Some(ed)
    }
}

fn selection(app: &mut VectorcraftApp, ui: &mut Ui, doc: &Document, picks: &[Pick]) {
    Row::new().fill_width().align(RowAlign::SpaceBetween).wrap(true).show(ui, |ui, _| {
        heading(ui, tl!("Selection"));
        if app.sketch.manual.is_some() {
            if Button::new(tl!("Use selection")).show(ui).clicked() {
                app.sketch.manual = None;
                app.sketch.awaiting = None;
            }
            if Button::new(tl!("Clear")).show(ui).clicked() {
                app.sketch.manual = Some(vec![]);
                app.sketch.awaiting = None;
            }
        } else if Button::new(tl!("Pick on canvas"))
            .tooltip(tl!("Pick points or segments in order. Esc returns to the selection."))
            .show(ui)
            .clicked()
        {
            app.sketch.manual = Some(vec![]);
        }
    });
    if !picks.is_empty() {
        caption(ui, names(picks));
    } else if app.sketch.manual.is_some() {
        Text::new(tl!("Click points or edges in order.")).show(ui);
    } else {
        caption(ui, tl!("Select paths with V or points with A. Shift adds to the selection."));
    }
    let options = applicable(doc, picks);
    if options.is_empty() && !picks.is_empty() {
        Text::new(tl!("Choose compatible paths, points or edges.")).show(ui);
    }
    let mut choose = None;
    for dims in [false, true] {
        if !options.iter().any(|k| k.dimension() == dims) {
            continue;
        }
        Divider::horizontal().show(ui);
        heading(ui, if dims { tl!("Dimensions") } else { tl!("Relations") });
        Row::new().wrap(true).show(ui, |ui, _| {
            for &kind in &options {
                if kind.dimension() == dims && Button::new(tl!(kind.title(doc, picks))).id_salt(kind.label()).show(ui).clicked() {
                    choose = Some(kind);
                }
            }
        });
    }
    if let Some(kind) = choose {
        start(app, kind, picks.to_vec(), None);
    }
}

fn rules(app: &mut VectorcraftApp, ui: &mut Ui, doc: &Document, sketch: &Sketch) {
    Row::new().fill_width().align(RowAlign::SpaceBetween).wrap(true).show(ui, |ui, _| {
        heading(ui, format!("{}  {}", tl!("Drawing rules"), sketch.rules.len()));
        Row::new().show(ui, |ui, _| {
            let view = &mut app.sketch.overlays;
            let (icon, label) = if view.hidden() { ("eye-off", tl!("Show All")) } else { ("eye", tl!("Hide All")) };
            if IconButton::new(IconId::new(icon)).label(label).tooltip(label).show(ui).clicked() {
                view.toggle_all();
                app.sketch.labels.clear();
            }
            let groups = tl!("Measurement groups");
            let more = IconButton::new(IconId::new("chevron-down")).label(groups).tooltip(groups).show(ui);
            Popover::new(groups, Bind::kept()).overlay(|overlay| overlay.opened_by(&more.response, Trigger::Click)).show(ui, |ui, _| {
                for group in Group::ALL {
                    if group == Group::Relations {
                        Divider::horizontal().show(ui);
                    }
                    let on = view.visible(group);
                    if let Some(checked) = Checkbox::new(Bind::given(on)).label(group.name()).show(ui).events.committed().copied() {
                        view.set(group, checked);
                        app.sketch.labels.clear();
                    }
                }
            });
        });
    });
    for (i, r) in sketch.rules.iter().enumerate() {
        Row::new().id_salt(("rule", i)).fill_width().align(RowAlign::SpaceBetween).wrap(true).show(ui, |ui, _| {
            if !r.matches_topology(doc) {
                Text::new(format!("{} · {}", tl!(r.kind.label()), tl!("Path changed. Remove and reapply this rule."))).show(ui);
            } else if r.kind.dimension() {
                if Button::new(formatted(doc, sketch, r)).tooltip(tl!("Edit dimension")).show(ui).clicked() {
                    app.sketch.cancel();
                    start(app, r.kind, r.picks.clone(), Some(i));
                }
            } else {
                Text::new(tl!(r.kind.label())).show(ui);
            }
            if remove(ui, format!("{} {} {}", tl!("Remove"), tl!(r.kind.label()), i + 1)) {
                command(app, json!({"action":"remove","index":i}));
                app.sketch.editor = None;
            }
        });
        let details = names(&r.picks);
        caption(
            ui,
            if r.reference {
                format!("{details}   {}", tl!("Reference"))
            } else if r.kind.dimension() {
                format!("{details}   = {}", r.expression)
            } else {
                details
            },
        );
    }
}

fn parameters(app: &mut VectorcraftApp, ui: &mut Ui, sketch: &Sketch) {
    heading(ui, tl!("Parameters"));
    let values = sketch.values().unwrap_or_default();
    for (name, formula) in &sketch.parameters {
        Row::new().id_salt(("parameter", name)).fill_width().align(RowAlign::SpaceBetween).wrap(true).show(ui, |ui, _| {
            if Button::new(name.clone()).tooltip(tl!("Edit parameter")).show(ui).clicked() {
                app.sketch.name = name.clone();
                app.sketch.formula = formula.clone();
            }
            if let Some(v) = values.get(name) {
                Text::new(format!("{v:.3}")).show(ui);
            }
            if remove(ui, format!("{} {name}", tl!("Remove parameter"))) {
                command(app, json!({"action":"unset","name":name}));
            }
        });
        caption(ui, formula.clone());
    }
    FieldGroup::new(tl!("Parameters")).show(ui, |ui, _| {
        Field::new(tl!("Name")).show(ui, |ui, _| {
            TextField::new(tl!("Name"), Bind::bound(&mut app.sketch.name)).placeholder("width").limit(48_usize).select_on_focus().show(ui);
        });
        Field::new(tl!("Formula")).show(ui, |ui, _| {
            TextField::new(tl!("Formula"), Bind::bound(&mut app.sketch.formula)).placeholder("2 in").limit(256_usize).select_on_focus().show(ui);
        });
    });
    Row::new().fill_width().align(RowAlign::End).show(ui, |ui, _| {
        if Button::new(tl!("Set parameter")).show(ui).clicked()
            && command(app, json!({"action":"parameter","name":app.sketch.name.trim(),"expression":app.sketch.formula.trim()}))
        {
            app.sketch.name.clear();
            app.sketch.formula.clear();
        }
    });
}

pub(crate) fn show_panel(app: &mut VectorcraftApp, ui: &mut Ui) {
    if !app.session.prefs.parametric_relations {
        return;
    }
    reset_document(app);
    let Some(st) = app.session.active() else {
        Text::new(tl!("Open a drawing to use relations.")).shade(Shade::Muted).show(ui);
        return;
    };
    let doc = st.doc.clone();
    let picks = selected(app);
    let sketch = match Sketch::load(&doc) {
        Ok(data) => data,
        Err(e) => {
            Text::new(e.to_string()).show(ui);
            return;
        }
    };
    auto_relations(app, ui);
    Divider::horizontal().show(ui);
    if !app.sketch.error.is_empty() {
        Text::new(app.sketch.error.clone()).show(ui);
        if Button::new(tl!("Dismiss")).show(ui).clicked() {
            app.sketch.error.clear();
        }
    }
    if app.sketch.dimensioning() {
        heading(ui, tl!("Parametric Dimension"));
        if let Some(hint) = app.sketch.dimension_hint() {
            caption(ui, hint);
        }
        if Button::new(tl!("Done")).show(ui).clicked() {
            app.sketch.cancel();
        }
    } else if app.sketch.editor.is_some() {
        edit_dimension(app, ui, &doc, &sketch);
    } else {
        selection(app, ui, &doc, &picks);
    }
    Divider::horizontal().show(ui);
    parameters(app, ui, &sketch);
    Divider::horizontal().show(ui);
    rules(app, ui, &doc, &sketch);
}
