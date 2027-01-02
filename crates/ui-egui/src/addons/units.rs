//! Unit Converter in the interface: its submenu (Object › Plug-ins › Unit Converter), which shows or
//! hides the panel, and the panel. The panel shows one length in every unit of
//! [`Unit::EAST_ASIAN`], one number field each. A value typed in any field (units and arithmetic,
//! as every number field reads them) updates the others; a length too large to show in every unit
//! leaves them as they were. From Selection reads the selection's width and height
//! (`addon.units.selectionSize`), and Width or Height picks which of the two the fields show; the
//! size read is dropped when the document, its selection or the bounds measure changes. A notice says
//! when the length shown is an estimate, for a selection whose measurement reached its work limit,
//! until the length is changed in a field (typed or stepped, it is the user's own length) or an exact
//! size is read. Apply gives the selection that
//! width or height through `object.setBounds` as the Transform panel's W or H field does (its
//! reference point, Constrain Width and Height Proportions and Transform Object Only, Pattern
//! Only or Both), as one undo step. Each field's copy button puts its value on the clipboard, with
//! its unit when Copy with Units is on.

use craft::behavior::{EditEvent, IconId, NavShape};
use craft::menu::Node;
use craft::theme::variant::Tone;
use craft::ui::buttons::{Button, IconButton};
use craft::ui::choice::{Checkbox, Radio, RadioGroup};
use craft::ui::contract::{Bind, FieldLayout, Politeness, Props as _, Show as _, ShowContainer as _, Sizing};
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout_components::Row;
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::runtime::env::{LengthUnits, UnitKind};
use craft::ui::text::NumberField;
use egui::Ui;
use serde_json::json;
use vectorcraft_doc::{Unit, finite_in_every_unit};

use crate::VectorcraftApp;
use crate::caches::SelectionBoxKey;
use crate::canvas::rulers::unit_kind;
use crate::field_grid::{NARROW_PANEL, halves};
use crate::menus::cp;
use crate::panels::empty_state;
use crate::panels::transform;

/// The panel's id (`window.panel {panel: "unitConverter"}`).
pub const ID: &str = "unitConverter";
/// The command that measures the selection.
pub const SELECTION_SIZE: &str = "addon.units.selectionSize";

/// Object › Plug-ins › Unit Converter.
pub fn menu() -> Vec<Node> {
    vec![cp("Unit Converter Panel", "window.panel", json!({ "panel": ID, "toggle": true }))]
}

/// The selection's side the fields show and Apply sets.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(crate) enum Side {
    #[default]
    Width,
    Height,
}

impl Side {
    /// `object.setBounds`'s param for this side.
    fn key(self) -> &'static str {
        match self {
            Side::Width => "width",
            Side::Height => "height",
        }
    }
}

/// The panel's length and choices.
#[derive(Clone, Default, Debug, PartialEq)]
pub(crate) struct Converter {
    /// The length (points), none until one is typed or read from the selection.
    pub points: Option<f64>,
    /// The estimate From Selection put in [`Converter::points`], kept while an edit in a field
    /// changes the length: Escape puts the estimate back.
    pub estimate: Option<f64>,
    /// The edit under way in a field has changed the length, also when the length is back at the
    /// number it started from.
    pub edited: bool,
    /// The selection's width and height (points) From Selection last read.
    pub size: Option<(f64, f64)>,
    /// The width and the height as From Selection read them, each while it is an estimate that no
    /// edit replaced.
    pub estimates: (Option<f64>, Option<f64>),
    /// The active document's key when [`Converter::size`] was read.
    pub read_at: Option<SelectionBoxKey>,
    /// Which of them the fields show, and the side Apply sets.
    pub side: Side,
    /// Copy puts the unit after the number.
    pub with_units: bool,
}

impl Converter {
    /// Show `side`: the fields take that side of the size From Selection read, if any.
    pub fn pick(&mut self, side: Side) {
        self.side = side;
        if let Some((w, h)) = self.size {
            let (points, estimate) = if side == Side::Width { (w, self.estimates.0) } else { (h, self.estimates.1) };
            self.points = Some(points);
            self.estimate = estimate;
            self.edited = false;
        }
    }

    /// Whether the length the fields show is an estimate as From Selection read it, not a length
    /// measured in full or changed in a field.
    pub fn approximate(&self) -> bool {
        self.estimate.is_some() && self.points == self.estimate
    }

    /// An edit in a field ended with its value kept: when it changed the length, the estimate it
    /// replaced, if any, can no longer come back, also when the length kept is the same number.
    pub fn committed(&mut self) {
        if std::mem::take(&mut self.edited) || !self.approximate() {
            self.estimate = None;
            *(if self.side == Side::Width { &mut self.estimates.0 } else { &mut self.estimates.1 }) = None;
        }
    }

    /// An edit in a field ended with nothing entered: a length still at the estimate stays marked.
    pub fn canceled(&mut self) {
        self.edited = false;
    }

    /// A length typed in a field: after From Selection it replaces the side shown, so picking the
    /// other side and back keeps it.
    pub fn set(&mut self, pt: f64) {
        self.points = Some(pt);
        if let Some((w, h)) = &mut self.size {
            *(if self.side == Side::Width { w } else { h }) = pt;
        }
    }

    /// The value a field now holds: a changed length that shows in every unit replaces the
    /// length; one too large for some unit (near the largest number, in Q and Ha) leaves the
    /// other fields as they were.
    pub fn typed(&mut self, value: Option<f64>) {
        if let Some(pt) = value
            && Some(pt) != self.points
            && finite_in_every_unit(pt)
        {
            self.set(pt);
            self.edited = true;
        }
    }

    /// Drop the size From Selection read when the active document is no longer the one it was
    /// read from or is measured another way (`now`: its uid and revision, which a change to the
    /// selection also moves, the bounds measure and stroke trimming for preview bounds).
    /// The length the fields show stays, as an estimate if it was one.
    pub fn follow(&mut self, now: Option<SelectionBoxKey>) {
        if self.size.is_some() && self.read_at != now {
            self.size = None;
            self.estimates = (None, None);
            self.read_at = None;
        }
    }

    /// What the copy button of the field in `unit` puts on the clipboard.
    pub fn copied(&self, unit: Unit) -> Option<String> {
        self.points.map(|pt| if self.with_units { unit.format(pt) } else { unit.number(pt) })
    }
}

/// The active document's key for the selection size.
pub(crate) fn document_now(app: &VectorcraftApp) -> Option<SelectionBoxKey> {
    let st = app.session.active()?;
    let measure = app.session.bounds_measure();
    Some((st.uid, st.revision, measure, measure.preview.then(vectorcraft_render::effects::stroke::trim_key)))
}

/// From Selection: read the selection's width and height into `st`, with whether they are
/// estimates (the command's `boundsApproximate`), and show the side picked.
pub(crate) fn from_selection(app: &mut VectorcraftApp, st: &mut Converter) -> Result<(), String> {
    let r = app.run(SELECTION_SIZE, json!({}))?;
    if let (Some(w), Some(h)) = (r["width"]["points"].as_f64(), r["height"]["points"].as_f64()) {
        st.size = Some((w, h));
        // The command gives the flag only for an estimate.
        st.estimates = if r["boundsApproximate"] == true { (Some(w), Some(h)) } else { (None, None) };
        st.read_at = document_now(app);
        st.pick(st.side);
    }
    Ok(())
}

/// Apply: give the selection the length as its width or height, as the Transform panel's W or H
/// field does: from its reference point (a symbol instance's registration point with Use
/// Registration Point for Symbol on), with the other side following under Constrain Width and
/// Height Proportions, and with the panel menu's Transform Object Only, Pattern Only or Both.
/// Without a length it does nothing.
pub(crate) fn apply(app: &mut VectorcraftApp, st: &Converter) -> Result<(), String> {
    let Some(pt) = st.points else { return Ok(()) };
    let proportional = app.session.prefs.constrain_proportions;
    let params = match app.selection_page_box() {
        Some(b) => transform::size_params(&transform::panel_reference(app, &b), st.side.key(), pt, proportional),
        // `object.setBounds` reports that nothing is selected.
        None => json!({ st.side.key(): pt }),
    };
    let params = transform::panel_params(app, params);
    app.run("object.setBounds", params)?;
    Ok(())
}

pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    if app.session.active().is_none() {
        empty_state(ui, "ruler", tl!("No document"), tl!("Open a document to convert lengths."));
        return;
    }
    let selected = app.session.active().is_some_and(|d| !d.selection.is_empty());
    let mut conv = std::mem::take(&mut app.addon_panels.units);
    conv.follow(document_now(app));

    let mut typed = conv.points;
    let (mut began, mut committed, mut canceled) = (false, false, false);
    let mut copy = None;
    // The number fields keep their ids in both layouts, so a resize ends no edit.
    let ids = ui.scope_id().with("unit-converter-field");
    let mut unit_fields = |ui: &mut Ui, layout: FieldLayout| {
        for unit in Unit::EAST_ASIAN {
            let lengths = LengthUnits::new(UnitKind::Points, unit_kind(unit), 72.0);
            Field::new(tl!(unit.label())).layout(layout).show(ui, |ui, _| {
                Row::new().fill_width().show(ui, |ui, _| {
                    let field = NumberField::length(tl!(unit.label()), Bind::bound(&mut typed), lengths).sizing(Sizing::FillWidth);
                    let out = field.id(ids.with(unit.label())).show(ui);
                    let events = &out.edit.events;
                    began |= events.began();
                    match events.ended() {
                        // A field emptied and left blank puts back the length from before the edit, as Escape does.
                        Some(EditEvent::Cancel { .. } | EditEvent::Commit { after: None, .. } | EditEvent::Set { after: None, .. }) => {
                            canceled = true
                        }
                        Some(_) => committed = true,
                        None => {}
                    }
                    // The button's name carries the field's unit ("Copy Millimeters").
                    let name = format!("{} {}", tl!("Copy"), tl!(unit.label()));
                    if IconButton::new(IconId::new("copy")).label(name).enabled(conv.points.is_some()).show(ui).clicks > 0 {
                        copy = conv.copied(unit);
                    }
                });
            });
        }
    };
    if ui.available_width() < NARROW_PANEL {
        FieldGroup::new(tl!("Unit Converter")).show(ui, |ui, _| unit_fields(ui, FieldLayout::Beside));
    } else {
        halves(ui, "unit-converter", |ui| unit_fields(ui, FieldLayout::Above));
    }
    if began {
        // The commit is of another field, whose edit ended as this one began. An edit that ended while
        // the panel was hidden reports no end.
        if committed {
            conv.committed();
        }
        conv.edited = false;
        conv.typed(typed);
    } else {
        conv.typed(typed);
        if committed {
            conv.committed();
        } else if canceled {
            conv.canceled();
        }
    }

    Checkbox::new(Bind::bound(&mut conv.with_units)).label(tl!("Copy with Units")).show(ui);

    let mut side = conv.side;
    let (mut read, mut set) = (false, false);
    crate::panels::section(tl!("Selection")).show(ui, |ui, _| {
        RadioGroup::new(tl!("Side"), Bind::bound(&mut side)).nav(NavShape::Spatial).show(ui, |ui, _| {
            Radio::new(Side::Width).label(tl!("Width")).show(ui);
            Radio::new(Side::Height).label(tl!("Height")).show(ui);
        });
        Row::new().show(ui, |ui, _| {
            read = Button::new(tl!("From Selection")).enabled(selected).show(ui).clicks > 0;
            set = Button::new(tl!("Apply")).enabled(selected && conv.points.is_some()).show(ui).clicks > 0;
        });
        if conv.approximate() {
            let text = tl!("Bounds measurement reached its work limit. The length shown is approximate.");
            Notice::new(Tone::Warn, text).layout(NoticeLayout::Inline).announce(Politeness::Polite).show(ui);
        }
    });
    if side != conv.side {
        conv.pick(side);
    }

    let mut failure = None;
    if let Some(text) = copy
        && let Err(e) = app.copy_text_now(&text)
    {
        failure = Some(e);
    }
    if read && let Err(e) = from_selection(app, &mut conv) {
        failure = Some(e);
    }
    if set && let Err(e) = apply(app, &conv) {
        failure = Some(e);
    }
    app.addon_panels.units = conv;
    if let Some(e) = failure {
        app.status(e);
    }
}

#[cfg(test)]
mod tests;
