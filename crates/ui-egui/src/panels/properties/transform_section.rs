//! The Properties panel's Transform section (X, Y, W, H, Rotate, the flips, More Options and a live
//! shape's rows), the Corner rows of Direct-Selected corners and the Transform section of ruler
//! guides selected on their own.

use craft::behavior::{IconId, Mixed, Proposal};
use craft::draw::ui::TransformGroups;
use craft::ui::buttons::IconButton;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _, Sizing, clicked};
use craft::ui::display::{Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout_components::Row;
use craft::ui::pickers::Select;
use craft::ui::popover::Popover;
use craft::ui::text::NumberField;
use egui::Ui;
use vectorcraft_doc::{LiveCorners, LiveShape, NodeKind};

use crate::VectorcraftApp;
use crate::panels::{self, first_selected, transform};

/// The Transform section for the selection: its position and size about the reference point, the
/// rotation, the two flips, Keep Bounding Box Square to the Page and the More Options popover, then
/// Transform Each while a key object is set, then the rows of a selected live shape. In a panel too
/// narrow for the line of the rotation and the flips, More Options has Keep Bounding Box Square to the
/// Page.
/// "No Selection" in place of the section when nothing is selected.
pub fn transform_section(app: &mut VectorcraftApp, ui: &mut Ui) {
    if app.session.active().is_none() {
        return;
    }
    if app.selection_box().is_none() {
        Text::new(tl!("No Selection")).shade(Shade::Muted).show(ui);
        return;
    }
    super::section(tl!("Transform")).show(ui, |ui, _| {
        let mut groups = TransformGroups::NONE;
        groups.reference = true;
        groups.position = true;
        groups.size = true;
        transform::object_fields(app, ui, groups);
        // The row is measured in an invisible room as large as the window: measured in the panel, it is never wider
        // than the panel.
        let window = egui::Rect::from_min_size(ui.max_rect().min, ui.ctx().content_rect().size());
        let room = ui.new_child(egui::UiBuilder::new().max_rect(window).sizing_pass().invisible());
        let line = Row::new().id_salt("rotate-line").measure_in(&room, Proposal::Ideal, |ui, _| {
            transform::rotate_field_shape(app, ui);
            flip_buttons(ui);
            transform::square_box_button(app, ui);
            IconButton::new(MORE_ICON).label(tl!("More Options")).show(ui);
        });
        let fits = line.x <= ui.available_width();
        Row::new().show(ui, |ui, _| {
            let in_flyout = app.ui.open_panel.as_deref() == Some("properties");
            let focus = app.ui.properties_panel.focus_selection.as_mut().is_some_and(|request| request.ready(ui, in_flyout));
            if transform::rotate_field(app, ui, &[], focus) {
                app.ui.properties_panel.focus_selection = None;
            }
            flip_buttons(ui);
            if fits {
                transform::square_box_button(app, ui);
            }
            more_options(app, ui, !fits);
        });
        transform::transform_each_check(app, ui);
        if let Some(angle) = selected_segment_angle(app) {
            Field::new(tl!("Segment Angle")).show(ui, |ui, _| {
                Text::new(format!("{angle:.1}°")).show(ui);
            });
        }
        if let Some(n) = first_selected(app)
            && let NodeKind::Path { live: Some(live), .. } = &n.kind
        {
            transform::live_shape_rows(app, ui, &n, live, false);
        }
    });
}

/// The direction of one selected straight segment, in the document. A single-segment path
/// also has one unambiguous direction when selected whole.
fn selected_segment_angle(app: &VectorcraftApp) -> Option<f64> {
    let st = app.session.active()?;
    let &[id] = st.selection.objects.as_slice() else { return None };
    let path = st.doc.node(id)?.path_data()?;
    let (subpath, segment) = if let Some(picked) = st.selection.segments.get(&id) {
        if picked.len() != 1 {
            return None;
        }
        *picked.first()?
    } else {
        let [subpath] = path.subpaths.as_slice() else { return None };
        if st.selection.anchors.contains_key(&id) || subpath.segment_count() != 1 {
            return None;
        }
        (0, 0)
    };
    let subpath = path.subpaths.get(subpath)?;
    if segment >= subpath.segment_count() || !subpath.segment_is_line(segment) {
        return None;
    }
    let curve = subpath.segment(segment);
    let (length, angle, _, _) = vectorcraft_tools::xform::measure(curve.p0, curve.p3);
    (length > 1e-6).then_some(angle)
}

const MORE_ICON: IconId = IconId::new("ellipsis");

/// The two flips. The left-right one is the one the Properties panel calls Flip Along Horizontal Axis (#1910).
fn flip_buttons(ui: &mut Ui) {
    for ((flip, icon), label) in transform::FLIP_BUTTONS.into_iter().zip([tl!("Flip Along Horizontal Axis"), tl!("Flip Along Vertical Axis")]) {
        IconButton::command(IconId::new(icon), flip).label(label).show(ui);
    }
}

/// The More Options icon and its popover: the Transform panel's Scale Corners and Scale Strokes &
/// Effects, and with `square_box` Keep Bounding Box Square to the Page, whose button the row has no
/// room for. It stays open while they are toggled.
fn more_options(app: &mut VectorcraftApp, ui: &mut Ui, square_box: bool) {
    // A copy, so the popover's binding does not borrow `app` while its body runs commands.
    let mut open = app.ui.properties_panel.more_options_open;
    let more = IconButton::new(MORE_ICON).label(tl!("More Options")).expanded(open).show(ui);
    if clicked(&more.response) {
        open = !open;
    }
    let rows = transform::OPTION_CHECKS.each_ref().map(|check| (check.text(), check.key, check.is_on(app)));
    let on = app.session.prefs.bounding_box_stays_square;
    let square = square_box.then(|| (tl!("Keep Bounding Box Square to the Page"), "boundingBoxStaysSquare", on));
    Popover::new(tl!("More Options"), Bind::bound(&mut open)).opened_by(&more.response).show(ui, |ui, _| {
        for (label, key, on) in rows.into_iter().chain(square) {
            if let Some(on) = Checkbox::new(Bind::given(on)).label(label).show(ui).events.committed().copied() {
                transform::set_pref(app, key, on);
            }
        }
    });
    app.ui.properties_panel.more_options_open = open;
}

/// The Corners of the paths whose corners Direct Selection has selected: their kind, and their
/// radius with the Corners link beside it, which `object.setLiveShape` sets on those corners
/// ([`panels::picked_corners`]); the link opens the Corners pop-up for them. The Properties panel
/// overview shows the control while the Direct Selection tool is chosen and a corner of an object
/// is selected
/// (<https://helpx.adobe.com/illustrator/desktop/get-started/learn-the-basics/properties-panel-overview.html>),
/// and the Corners link opens the corner settings
/// (<https://web.archive.org/web/20200308215011/https://helpx.adobe.com/illustrator/using/reshape-with-live-corners.html>).
/// One live rectangle or live polygon selected alone has its own kind and radius rows, which
/// already set the selected corners: it shows the Corners link alone, also while it is selected
/// whole.
pub(super) fn corner_rows(app: &mut VectorcraftApp, ui: &mut Ui) {
    // The Shared Points tool selects corners as Direct Selection does.
    if !matches!(app.session.tool_id(), "directSelection" | vectorcraft_tools::shared::ID) {
        return;
    }
    let Some(st) = app.session.active() else { return };
    let own_rows = matches!(st.selection.objects[..], [id]
        if st.doc.node(id).is_some_and(|n| matches!(n.live_shape(), Some(LiveShape::Rectangle { .. } | LiveShape::Polygon { .. }))));
    // A corner of a path is Direct-Selected.
    let corner_selected = st.selection.objects.iter().any(|id| {
        st.doc.node(*id).and_then(LiveCorners::of).is_some_and(|lc| st.selection.partial(*id).is_some_and(|a| !lc.corners_of(a).is_empty()))
    });
    if !own_rows && !corner_selected {
        return;
    }
    let Some(picked) = panels::picked_corners(app) else { return };
    if own_rows {
        Row::new().show(ui, |ui, _| panels::corners_link(app, ui));
        return;
    }
    // The corners differ in kind: no entry is the value. The select is as wide as its widest kind,
    // so each kind's name shows whole.
    let kind = picked.kind.map_or(Mixed::Mixed, Mixed::Same);
    let entries = panels::corner_entries();
    let chosen = Field::new(tl!("Corner"))
        .show(ui, |ui, _| Select::new(tl!("Corner"), Bind::given(kind), &entries).sizing(Sizing::Content).show(ui).events.committed().copied())
        .inner;
    if let Some(Some(kind)) = chosen {
        panels::set_picked_kind(app, &picked, kind);
    }
    let lengths = crate::canvas::general_lengths(app);
    let target = panels::corner_target(app, &picked.corners);
    let mut radius = None;
    Field::new(tl!("Corner Radius")).show(ui, |ui, _| {
        Row::new().show(ui, |ui, _| {
            radius = Some(NumberField::length(tl!("Corner Radius"), Bind::given(picked.radius), lengths).edit_target(target).show(ui));
            panels::corners_link(app, ui);
        });
    });
    if let Some(radius) = radius {
        panels::apply_picked_radius(app, &picked, &radius.edit);
        panels::note_radius_draft(app, radius.edit.response.id, radius.invalid);
    }
}

/// Ruler guides selected on their own: a Transform section with the X of the vertical ones and
/// the Y of the horizontal ones, which move them, and a Rotate field, which turns them, as the
/// Transform panel shows them (#1597), then the Align section, whose buttons line the guides up
/// (`object.align`) as they do with objects selected.
pub(super) fn guide_sections(app: &mut VectorcraftApp, ui: &mut Ui, guides: (Option<f64>, Option<f64>)) {
    super::section(tl!("Transform")).show(ui, |ui, _| transform::guide_fields(app, ui, guides));
    super::selection_sections::align(app, ui);
}
