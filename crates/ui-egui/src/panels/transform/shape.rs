//! The Transform panel's live-shape rows: the Rectangle, Polygon, Star, Heart, Arrow, Gear, Ellipse and Line
//! Properties, also shown by the Properties panel and the Contextual Task Bar.

use std::ops::RangeInclusive;

use craft::behavior::Mixed;
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, Bracket, Props as _, Show as _, ShowContainer as _, Sizing};
use craft::ui::form::Field;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::pickers::Select;
use craft::ui::text::{NumberField, link_toggle};
use craft::ui::value_drag::Slider;
use craft_geom::shapes::CornerKind;
use egui::{IdSalt, Ui};
use serde_json::{Value, json};
use vectorcraft_doc::{Figure, LiveShape, Node, NodeKind};

use crate::VectorcraftApp;
use crate::canvas::rulers::general_lengths;
use crate::edits::{EditPath, apply_edits};
use crate::panels::{apply_corner_kind, corner_entries, corner_radius_field, corner_radius_row, corner_style};

/// What a number row counts, which sets its unit, decimals and range.
#[derive(Clone, Copy)]
enum Quantity {
    /// Counterclockwise degrees, one decimal.
    Degrees,
    /// A length in the document's general unit.
    Length,
    /// A fraction from 0.001 to 1, three decimals.
    Ratio,
    /// A percentage from `lo` to `hi`, one decimal.
    Percent { lo: f64, hi: f64 },
}

/// The side counts Polygon Properties' Sides slider spans; the field beside it takes 3 to 1000.
const SIDES_SLIDER: RangeInclusive<f64> = 3.0..=20.0;

/// A live rectangle's, polygon's, star's, heart's, arrow's, gear's, ellipse's or line's properties (Transform and
/// Properties panels, and but for a line's the Contextual Task Bar). `headed` adds the Rectangle, Polygon, Star,
/// Heart, Arrow and Gear Properties headings; an
/// ellipse's and a line's heading always show. Returns false, drawing nothing, for other live shapes, and for a line unless
/// every selected object is one.
pub(crate) fn live_shape_rows(app: &mut VectorcraftApp, ui: &mut Ui, n: &Node, live: &LiveShape, headed: bool) -> bool {
    match live {
        LiveShape::Rectangle { .. } => under_heading(ui, headed.then(|| tl!("Rectangle Properties:")), |ui| {
            let target = shape_edit_target(app);
            angle_row(app, ui, live, "rectangleAngle", target);
            corner_radius_row(app, ui, n);
        }),
        LiveShape::Polygon { .. } => under_heading(ui, headed.then(|| tl!("Polygon Properties:")), |ui| {
            let target = shape_edit_target(app);
            polygon_rows(app, ui, n, live, target);
        }),
        LiveShape::Star { .. } => under_heading(ui, headed.then(|| tl!("Star Properties:")), |ui| {
            let target = shape_edit_target(app);
            star_rows(app, ui, live, target);
        }),
        LiveShape::Ellipse { pie, .. } => under_heading(ui, Some(tl!("Ellipse Properties:")), |ui| {
            let target = shape_edit_target(app);
            angle_row(app, ui, live, "ellipseAngle", target);
            pie_rows(app, ui, *pie, target);
        }),
        LiveShape::Figure { figure, .. } => under_heading(ui, headed.then(|| figure_heading(*figure)), |ui| {
            let target = shape_edit_target(app);
            figure_rows(app, ui, n, *figure, target);
        }),
        LiveShape::Line { .. } => return line_rows(app, ui, live),
        _ => return false,
    }
    true
}

/// The edit target of the live shape number fields: the active document, how many times File › Revert replaced its
/// content, how many times Undo or Redo restored an older snapshot, how many times another rollback put one back
/// (`DocState::rollbacks`; after either, the same node ID can name another object), and the selected objects in
/// selection order, which `object.setLiveShape` changes. The first selected object picks the rows, so the same objects
/// in another order can put another property's field in the same place. A field drops a value typed and not yet
/// committed when this changes, even where the newly selected shape shows the same value. Hashed once per (document
/// uid, revision): the panels read it every frame, and Select All can select hundreds of thousands of shapes. The
/// revision is not part of the target, so an edit that leaves the selection as it is keeps the value typed so far.
pub(crate) fn shape_edit_target(app: &mut VectorcraftApp) -> IdSalt {
    let Some(st) = app.session.active() else { return IdSalt::new(None::<()>) };
    let key = (st.uid, st.revision);
    if let Some((k, target)) = app.canvas.shape_edit_target
        && k == key
    {
        return target;
    }
    let target = IdSalt::new(Some((st.uid, st.reverts, st.history_restores, st.rollbacks, st.selection.objects.as_slice())));
    app.canvas.shape_edit_target = Some((key, target));
    target
}

/// `rows` under a sub-heading, or bare when there is none.
fn under_heading(ui: &mut Ui, heading: Option<&'static str>, mut rows: impl FnMut(&mut Ui)) {
    match heading {
        Some(title) => {
            crate::panels::subheading(title).show(ui, |ui, _| rows(ui));
        }
        None => rows(ui),
    }
}

/// Runs `object.setLiveShape` with `params`, reporting a refusal in the status bar. Returns whether it succeeded.
fn set_live_shape(app: &mut VectorcraftApp, params: Value) -> bool {
    match app.run("object.setLiveShape", params) {
        Ok(_) => true,
        Err(e) => {
            app.status(e);
            false
        }
    }
}

/// One labelled number field whose edits send `params(number)` to `object.setLiveShape`; a scrub is one undo step.
/// `target` is the field's [`shape_edit_target`].
fn number_row(
    app: &mut VectorcraftApp,
    ui: &mut Ui,
    label: &'static str,
    value: Option<f64>,
    quantity: Quantity,
    target: IdSalt,
    params: impl Fn(f64) -> Value,
) {
    let mut edit = None;
    Field::new(label).show(ui, |ui, _| {
        let bind = Bind::given(value);
        let field = match quantity {
            Quantity::Length => NumberField::length(label, bind, general_lengths(app)),
            Quantity::Degrees => NumberField::new(label, bind).unit("°").commit_decimals(1),
            Quantity::Ratio => NumberField::new(label, bind).range(0.001..=1.0).step(0.001).commit_decimals(3),
            Quantity::Percent { lo, hi } => NumberField::new(label, bind).unit("%").range(lo..=hi).commit_decimals(1),
        };
        edit = Some(field.edit_target(target).show(ui).edit);
    });
    if let Some(edit) = edit {
        // `Scope`, not `Preview`: `Preview` names one command, and each field sends its own params.
        apply_edits(app, &edit, EditPath::Scope, |app, v, _| {
            if let Some(v) = v {
                set_live_shape(app, params(*v));
            }
        });
    }
}

/// A live rectangle's, ellipse's or polygon's Angle row (counterclockwise): the angle the selected shapes of its
/// kind share, blank when they differ. `key` is the `object.setLiveShape` param an edit sets, which turns each of
/// them about its own center.
fn angle_row(app: &mut VectorcraftApp, ui: &mut Ui, live: &LiveShape, key: &'static str, target: IdSalt) {
    let angle = shared_shape_angle(app, live);
    number_row(app, ui, tl!("Angle"), angle, Quantity::Degrees, target, |a| json!({ key: a }));
}

/// The angle ([`LiveShape::shape_angle`]) every selected live shape of `live`'s kind shares, `None` when they
/// differ. Measured once per (document uid, revision) and kind: the panels read it every frame, and Select All can
/// select hundreds of thousands of shapes.
fn shared_shape_angle(app: &mut VectorcraftApp, live: &LiveShape) -> Option<f64> {
    let st = app.session.active()?;
    let key = (st.uid, st.revision, std::mem::discriminant(live));
    if let Some((k, angle)) = &app.canvas.shape_angle
        && *k == key
    {
        return *angle;
    }
    let mut angles = st
        .selection
        .objects
        .iter()
        .filter_map(|id| st.doc.node(*id)?.live_shape())
        .filter(|l| std::mem::discriminant(*l) == key.2)
        .filter_map(LiveShape::shape_angle);
    // With no shape of its kind selected, the panel shows `live`'s own angle.
    let angle = match angles.next() {
        None => live.shape_angle(),
        Some(first) => angles
            .all(|a| {
                let d = (a - first).rem_euclid(360.0);
                d.min(360.0 - d) < 1e-9
            })
            .then_some(first),
    };
    app.canvas.shape_angle = Some((key, angle));
    angle
}

/// Whether every selected object is a live line (and one is selected).
fn only_lines_selected(app: &VectorcraftApp) -> bool {
    let Some(st) = app.session.active() else { return false };
    let line = |n: &Node| matches!(&n.kind, NodeKind::Path { live: Some(l), .. } if matches!(**l, LiveShape::Line { .. }));
    !st.selection.objects.is_empty() && st.selection.objects.iter().all(|o| st.doc.node(*o).is_some_and(line))
}

/// A live line's Line Properties, under its heading: its length, end to end, and its angle (counterclockwise from
/// 3 o'clock, from its first end to its second). A new length keeps each selected line's first end in place, and a
/// new angle turns each one about its midpoint. Returns false, drawing nothing, unless every selected object is a
/// live line.
fn line_rows(app: &mut VectorcraftApp, ui: &mut Ui, live: &LiveShape) -> bool {
    if !only_lines_selected(app) {
        return false;
    }
    let target = shape_edit_target(app);
    under_heading(ui, Some(tl!("Line Properties:")), |ui| {
        number_row(app, ui, tl!("Line Length"), live.line_length(), Quantity::Length, target, |l| json!({ "lineLength": l }));
        let angle = Some(live.line_angle().unwrap_or(0.0));
        number_row(app, ui, tl!("Line Angle"), angle, Quantity::Degrees, target, |a| json!({ "lineAngle": a }));
    });
    true
}

/// An ellipse's Pie Start and End Angle (degrees, counterclockwise from 3 o'clock; 0 to 360 is the whole
/// ellipse), the Constrain Pie Angle link beside them, and Invert Pie, which shows the other part of it. With the
/// link on, a typed angle moves the other one by as much, so each selected ellipse keeps its span.
fn pie_rows(app: &mut VectorcraftApp, ui: &mut Ui, pie: (f64, f64), target: IdSalt) {
    let constrain = app.ui.constrain_pie_angle;
    // The link sits halfway between the two fields, with no bracket drawn to them.
    Row::new().bracket(Bracket::Unlinked).show(ui, |ui, _| {
        Stack::new().show(ui, |ui, _| {
            for (label, key, v) in [(tl!("Pie Start Angle"), "pieStart", pie.0), (tl!("Pie End Angle"), "pieEnd", pie.1)] {
                number_row(app, ui, label, Some(v), Quantity::Degrees, target, |a| {
                    if constrain { json!({ key: a, "constrainPie": true }) } else { json!({ key: a }) }
                });
            }
        });
        link_toggle(tl!("Constrain Pie Angle"), Bind::bound(&mut app.ui.constrain_pie_angle)).show(ui);
    });
    if Button::new(tl!("Invert Pie")).show(ui).clicked() {
        set_live_shape(app, json!({"invertPie": true}));
    }
}

/// A live polygon's Polygon Properties: its side count (a field and a slider), angle (counterclockwise), corner
/// type and radius, radius (center to vertex) and side length, and Make Sides Equal, which an uneven scale enables.
fn polygon_rows(app: &mut VectorcraftApp, ui: &mut Ui, n: &Node, live: &LiveShape, target: IdSalt) {
    let LiveShape::Polygon { sides, .. } = live else { return };
    let radius = live.polygon_radius();
    let side = radius.map(|r| 2.0 * r * (std::f64::consts::PI / f64::from((*sides).max(3))).sin());
    sides_row(app, ui, *sides, target);
    angle_row(app, ui, live, "polygonAngle", target);
    corner_kind_row(app, ui, corner_style(app, n).1);
    Field::new(tl!("Corner Radius")).show(ui, |ui, _| corner_radius_field(app, ui, n));
    number_row(app, ui, tl!("Radius"), radius, Quantity::Length, target, |r| json!({ "polygonRadius": r }));
    number_row(app, ui, tl!("Side Length"), side, Quantity::Length, target, |l| json!({ "sideLength": l }));
    if Button::new(tl!("Make Sides Equal")).enabled(!live.polygon_sides_equal()).show(ui).clicked() {
        set_live_shape(app, json!({"makeSidesEqual": true}));
    }
}

/// Polygon Properties' Sides row for a polygon of `sides` sides: a field that takes 3 to 1000, and after it a slider
/// over [`SIDES_SLIDER`]. A typed count is one undo step. A slider drag previews the count and its release records
/// one undo step; Escape during the drag puts the count back. A click on the rail or an arrow key sets the count in
/// one undo step. A count above 20 puts the thumb at the rail's right end, and screen readers read the real count.
fn sides_row(app: &mut VectorcraftApp, ui: &mut Ui, sides: u32, target: IdSalt) {
    count_row(app, ui, tl!("Sides"), "sides", sides, 3.0, target);
}

/// A count row (Polygon Properties' Sides, Star Properties' Points, Gear Properties' Teeth) whose edits set `key`: a field that takes `min`
/// to 1000 and a slider over [`SIDES_SLIDER`], as [`sides_row`] describes. The field drops an unfinished value when
/// `target` changes.
fn count_row(app: &mut VectorcraftApp, ui: &mut Ui, label: &'static str, key: &'static str, sides: u32, min: f64, target: IdSalt) {
    let count = f64::from(sides);
    let (mut typed, mut slid) = (None, None);
    Field::new(label).show(ui, |ui, _| {
        Row::new().show(ui, |ui, _| {
            typed = Some(
                NumberField::new(label, Bind::given(Some(count)))
                    .range(min..=1000.0)
                    .fixed_decimals(0)
                    .id_salt("field")
                    .edit_target(target)
                    .show(ui)
                    .edit,
            );
            let (lo, hi) = (*SIDES_SLIDER.start(), *SIDES_SLIDER.end());
            slid = Some(
                Slider::new(Bind::given(count.clamp(lo, hi)), SIDES_SLIDER)
                    .step(1.0)
                    .short(true)
                    .value_text(sides.to_string())
                    .label(label)
                    .id_salt("slider")
                    .show(ui),
            );
        });
    });
    if let Some(edit) = typed {
        apply_edits(app, &edit, EditPath::Scope, |app, v, _| {
            if let Some(v) = v {
                set_live_shape(app, json!({ key: *v as u64 }));
            }
        });
    }
    if let Some(edit) = slid {
        apply_edits(app, &edit, EditPath::Preview, |app, v, phase| {
            crate::panels::live_run(app, "Live Shape Properties", "object.setLiveShape", json!({ key: v.round() as u64 }), phase);
        });
    }
}

/// A live star's Star Properties: its point count (a field that takes 2 to 1000 and a slider over 3 to 20) and its
/// ratio (inner radius over outer radius, 0.001 to 1). Its corners stay with Live Corners and Direct Selection, as any
/// path's do.
fn star_rows(app: &mut VectorcraftApp, ui: &mut Ui, live: &LiveShape, target: IdSalt) {
    let Some(points) = live.star_points() else { return };
    count_row(app, ui, tl!("Points"), "points", points, 2.0, target);
    number_row(app, ui, tl!("Ratio"), live.star_ratio(), Quantity::Ratio, target, |r| json!({ "ratio": r }));
}

/// The heading of a live heart's, arrow's or gear's rows.
fn figure_heading(figure: Figure) -> &'static str {
    match figure {
        Figure::Heart => tl!("Heart Properties:"),
        Figure::Arrow { .. } => tl!("Arrow Properties:"),
        Figure::Gear { .. } => tl!("Gear Properties:"),
    }
}

/// A live heart's, arrow's or gear's properties (#3865): an arrow's shaft (% of its height) and head (% of its
/// width), a gear's teeth (a field that takes 3 to 1000 and a slider over 3 to 20) and tooth depth (% of its
/// radius), and for each the Corner kind and the corner radius, as a polygon's.
fn figure_rows(app: &mut VectorcraftApp, ui: &mut Ui, n: &Node, figure: Figure, target: IdSalt) {
    // A value in percent, in the range `object.setLiveShape` takes for `key`.
    let percent = |key: &str| {
        let r = figure.ranges().into_iter().find(|(k, _)| *k == key).map(|(_, r)| r);
        r.map_or(Quantity::Percent { lo: 0.0, hi: 100.0 }, |r| Quantity::Percent { lo: r.min * 100.0, hi: r.max * 100.0 })
    };
    match figure {
        Figure::Heart => {}
        Figure::Arrow { shaft, head } => {
            number_row(app, ui, tl!("Shaft"), Some(shaft * 100.0), percent("shaft"), target, |v| json!({ "shaft": v }));
            number_row(app, ui, tl!("Head"), Some(head * 100.0), percent("head"), target, |v| json!({ "head": v }));
        }
        Figure::Gear { teeth, depth } => {
            count_row(app, ui, tl!("Teeth"), "teeth", teeth, 3.0, target);
            number_row(app, ui, tl!("Depth"), Some(depth * 100.0), percent("depth"), target, |v| json!({ "depth": v }));
        }
    }
    corner_kind_row(app, ui, corner_style(app, n).1);
    Field::new(tl!("Corner Radius")).show(ui, |ui, _| corner_radius_field(app, ui, n));
}

/// The polygon's Corner type select, blank while `kind` is `None` (the corners differ), as wide as its widest kind so
/// each kind's name shows whole. The Corner Tool can take over the kind picked ([`apply_corner_kind`]).
fn corner_kind_row(app: &mut VectorcraftApp, ui: &mut Ui, kind: Option<CornerKind>) {
    let entries = corner_entries();
    let mut edit = None;
    Field::new(tl!("Corner")).show(ui, |ui, _| {
        edit = Some(Select::new(tl!("Corner"), Bind::given(kind.map_or(Mixed::Mixed, Mixed::Same)), &entries).sizing(Sizing::Content).show(ui));
    });
    if let Some(edit) = edit {
        for event in &edit.events {
            apply_corner_kind(app, event, |app, k| set_live_shape(app, json!({ "kind": k })));
        }
    }
}

#[cfg(test)]
mod tests;
