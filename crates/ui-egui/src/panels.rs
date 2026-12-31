//! Panels. Each panel reads engine state and acts only through `app.run(...)` (slider drags
//! preview through the session's interaction so one drag is one undo step).
//!
//! Every icon panel has a body (`show_icon_panel`); its panel (≡) menu rows come from `panel_rows`.

pub mod action_studio;
pub mod actions;
pub mod align;
pub mod appearance;
pub mod artboards;
pub mod asset_export;
pub mod attributes;
pub mod blend;
pub mod brushes;
pub mod character;
pub mod color;
pub mod color_guide;
pub mod color_themes;
pub mod color_wheel;
pub mod concept_vector;
pub mod css_properties;
pub mod discover;
pub mod doc_info;
pub mod find_replace_art;
pub mod flattener_preview;
#[cfg(not(target_arch = "wasm32"))]
pub mod fonts;
pub mod glyphs;
pub mod gradient;
pub mod graphic_styles;
pub mod history;
pub mod image_trace;
pub mod info;
pub mod layers;
pub mod learn;
pub mod libraries;
pub mod library_panel;
pub mod links;
pub mod magic_wand;
pub(crate) use vectorcraft_ui_dialogs::panels::memo;
pub(crate) mod menu_options;
pub mod mockup;
pub mod navigator;
pub mod opentype;
pub(crate) mod option_rows;
pub mod paragraph;
pub mod path_length;
pub mod pathfinder;
pub mod pattern_options;
pub mod plugin_panel;
pub(crate) mod popup_view;
pub mod preflight;
pub mod properties;
pub(crate) mod rename_key {
    pub use vectorcraft_ui_dialogs::panels::rename_key::*;
}
pub mod repeater;
pub mod retype;
pub mod script_console;
pub mod search_replace;
pub mod separations;
pub mod stroke;
pub mod svg_interactivity;
pub(crate) mod svg_source;
pub mod swatch_strip;
pub mod swatches;
pub mod symbols;
pub mod tabs;
pub mod text_styles;
pub mod three_d;
pub mod transform;
pub mod transparency;
pub mod variables;

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
pub(crate) use vectorcraft_ui_dialogs::panels::{
    c32, color_key, label_or_name, paint_params, picture_key, picture_key_of, section, srgba, whole_steps,
};

use craft::behavior::{CancelReason, EditEvent, GestureId, IconId, Mixed, Selection};
use craft::color_ui::GrayModel;
use craft::color_ui::ui::{ChannelRule, DropperButton, HarmonyCommand};
use craft::color_ui::ui::{PaintChip, PaintChipSize, PairWell, SwatchPair, SwatchPairOutput, Well};
use craft::keymap::CommandRef;
use craft::theme::Srgba;
use craft::theme::variant::Tone;
use craft::ui::buttons::{IconButton, Link, PopupMark};
use craft::ui::choice::{Radio, RadioGroup, Swatch, SwatchRows, SwatchSpacing, SwatchTable};
use craft::ui::contract::{
    ActivateOn, Bind, CaptionColumn, CommandSet as _, EditResponse, Entry, Gap, LabelScheme, LeastWidth, ListDrag, Pad, Props as _, Show as _,
    ShowCollection as _, ShowContainer as _, Sizing, SpaceAction, Trigger,
};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::menu::PanelRow;
use craft::ui::notices::{Notice, NoticeIcon, NoticeLayout};
use craft::ui::pickers::Select;
use craft::ui::popover::Popover;
use craft::ui::primitives::{IconSpec, MixedMark};
use craft::ui::runtime::commands::CommandStates;
use craft::ui::runtime::env::{Label, with_env};
use craft::ui::sections::{HeaderStrength, Section};
use craft::ui::text::{NumberField, link_toggle};
use craft_geom::shapes::CornerKind;
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::{LiveCorners, LiveShape, Node, NodeId, NodeKind, StrokeLayer};
use vectorcraft_engine::inspect::StrokeMixed;
use vectorcraft_tools::addons::corner_tool;

use crate::VectorcraftApp;
use crate::canvas::rulers::general_lengths;
use crate::edits::{EditPath, apply_event, settle_other_preview};
use crate::paint_preview::well_paint;
use crate::panel_drag::PanelDrag;

/// The first selected node, as the `Arc` the document holds, if any. It does not change with later
/// edits: read it again after one.
pub fn first_selected(app: &VectorcraftApp) -> Option<Arc<Node>> {
    let st = app.session.active()?;
    st.selection.objects.first().and_then(|id| layers::node_arc(&st.doc, *id))
}

/// The radius the Live Corners of path `n` show in the panels: that of the corners the panels set
/// (the Direct-Selected ones, else every corner), blank when they differ.
pub(crate) fn corner_radius(app: &VectorcraftApp, n: &Node) -> Option<f64> {
    corner_style(app, n).0
}

/// The radius and kind of the corners [`corner_radius`] reads, each None when they differ. The
/// radius is a document length ([`corner_length`]).
pub(crate) fn corner_style(app: &VectorcraftApp, n: &Node) -> (Option<f64>, Option<CornerKind>) {
    let partial = app.session.active().and_then(|d| d.selection.partial(n.id));
    let Some(c) = LiveCorners::of(n) else { return (None, None) };
    let corners = c.picked(partial);
    let mut radii = corners.iter().map(|k| corner_length(&c, *k));
    let radius = radii.next().filter(|first| radii.all(|r| (r - first).abs() < 1e-9));
    (radius, c.style(&corners).1)
}

/// The radius asked for at corner `k`, as a document length, even where it draws smaller. A
/// relative radius is stored as a fraction of the corner's largest; the fields and
/// `object.setLiveShape` take lengths.
pub(crate) fn corner_length(c: &LiveCorners, k: usize) -> f64 {
    if c.radii_relative() { c.radius(k) * c.corner(k).map_or(0.0, |c| c.max_radius()) } else { c.radius(k) }
}

/// What a corner field edits, as its edit target: the active document's uid, how many times
/// File › Revert, Undo or Redo and other rollbacks (`DocState::rollbacks`) replaced its content
/// (after which a node id can name another object), the selected objects in id order, and `corners`, the corners the field sets (a picked
/// corner as its [`CornerPlace`]). A field drops a value typed and not yet committed when this
/// changes, even where the new corners have the same radius, and keeps it when the same objects
/// are selected in another order. Rounding a corner replaces its anchors without changing the
/// corner, so a scrub that rounds a Direct-Selected corner keeps its target. The Layers panel's
/// target is not part of it.
pub(crate) fn corner_target(app: &VectorcraftApp, corners: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    app.session
        .active()
        .map(|st| {
            let mut objects = st.selection.objects.to_vec();
            objects.sort_unstable();
            (st.uid, st.reverts, st.history_restores, st.rollbacks, objects)
        })
        .hash(&mut hasher);
    corners.hash(&mut hasher);
    hasher.finish()
}

/// One entry per corner kind, labelled as the Corners dialog labels them.
pub(crate) fn corner_entries() -> Vec<Entry<CornerKind>> {
    CornerKind::ALL.iter().map(|k| Entry::new(*k, crate::dialogs::corners::kind_label(*k))).collect()
}

/// The Corner Radius row of a live rectangle's properties: [`corner_radius_field`] and the link
/// behind it, the `singleCornerRadius` preference. On, a Corner row follows that sets the kind of
/// all four corners; off, the field goes and a radius field and a Corner select follow for each of
/// the four corners, each setting its own corner.
pub(crate) fn corner_radius_row(app: &mut VectorcraftApp, ui: &mut Ui, n: &Node) {
    let single = app.session.prefs.single_corner_radius;
    let mut toggled = None;
    Field::new(tl!("Corner Radius")).show(ui, |ui, _| {
        Row::new().show(ui, |ui, _| {
            if single {
                corner_radius_field(app, ui, n);
            }
            toggled = link_toggle(tl!("Single Corner Radius"), Bind::given(single)).show(ui).value().copied();
        });
    });
    if let Some(on) = toggled {
        transform::set_pref(app, "singleCornerRadius", on);
    }
    if single {
        corner_kind_row(app, ui, n);
    } else {
        corner_fields(app, ui, n);
    }
}

/// The Corner select of a live rectangle whose corners share one radius field: the kind of all
/// four corners, also while some of them are Direct-Selected, blank when they differ. It is as
/// wide as its widest kind, so each kind's name shows whole. A pick sets it on every corner of each
/// selected live rectangle ([`set_rectangle_kinds`]).
fn corner_kind_row(app: &mut VectorcraftApp, ui: &mut Ui, n: &Node) {
    let Some(lc) = LiveCorners::of(n) else { return };
    let entries = corner_entries();
    let current = lc.style(&lc.all()).1.map_or(Mixed::Mixed, Mixed::Same);
    let picked = Field::new(tl!("Corner"))
        .show(ui, |ui, _| Select::new(tl!("Corner"), Bind::given(current), &entries).sizing(Sizing::Content).show(ui).events.committed().copied())
        .inner
        .flatten();
    if let Some(kind) = picked {
        set_rectangle_kinds(app, kind, None);
    }
}

/// A select of the corner kinds named `name`, showing `current` (blank for None), as wide as its
/// widest kind, so it fits beside a corner's radius field. Returns the kind chosen, not one only
/// highlighted in the open list.
fn corner_select(ui: &mut Ui, name: &'static str, current: Option<CornerKind>, entries: &[Entry<CornerKind>]) -> Option<CornerKind> {
    Select::new(name, Bind::given(current.map_or(Mixed::Mixed, Mixed::Same)), entries).sizing(Sizing::Content).show(ui).events.committed().copied()
}

/// Set `kind` on corner `corner` (every corner for None) of each selected live rectangle
/// ([`set_rectangle_corners`]); the Corner Tool can take it over ([`keep_corner_kind`]).
fn set_rectangle_kinds(app: &mut VectorcraftApp, kind: CornerKind, corner: Option<usize>) {
    if set_rectangle_corners(app, json!({"kind": kind}), corner) {
        keep_corner_kind(app, kind);
    }
}

/// Run `object.setLiveShape` with `p` (a `kind` or `radius`) on corner `corner` (every corner for
/// None) of each selected live rectangle, leaving other selected objects as they are: one undo
/// step, or none when nothing changes. Returns whether the command succeeded.
fn set_rectangle_corners(app: &mut VectorcraftApp, mut p: Value, corner: Option<usize>) -> bool {
    p["corners"] = corner.map_or(json!([0, 1, 2, 3]), |k| json!([k]));
    // The edit the tool computes on another thread comes first: the rectangles are the ones
    // selected after it.
    match app.session.finish_tool_edit() {
        Ok(reqs) => crate::canvas::apply_requests(app, Ok(reqs)),
        Err(e) => {
            app.status(e.to_string());
            return false;
        }
    }
    if app.session.active().is_none() {
        return false;
    }
    // The live rectangles of the selection when it runs, so an action that records it acts on the
    // rectangles selected when it plays.
    p["rectanglesOnly"] = json!(true);
    match app.run("object.setLiveShape", p) {
        Ok(_) => true,
        Err(e) => {
            app.status(e);
            false
        }
    }
}

/// The corners of a live rectangle in the order their fields show, with their labels (which name their radius
/// fields) and the names of their Corner selects.
fn rectangle_corners() -> [(usize, &'static str, &'static str); 4] {
    [
        (0, tl!("Top Left"), tl!("Top Left Corner")),
        (1, tl!("Top Right"), tl!("Top Right Corner")),
        (2, tl!("Bottom Right"), tl!("Bottom Right Corner")),
        (3, tl!("Bottom Left"), tl!("Bottom Left Corner")),
    ]
}

/// One Corner Radius field and one Corner select per corner of a live rectangle, each pair on its
/// own row after the corner's label, the labels in one column at its start; in a panel too narrow
/// for that, each select wraps under its field. A value typed or a kind picked is set on that
/// corner alone, of each selected live rectangle ([`set_rectangle_corners`]).
fn corner_fields(app: &mut VectorcraftApp, ui: &mut Ui, n: &Node) {
    let Some(lc) = LiveCorners::of(n) else { return };
    let lengths = general_lengths(app);
    let rectangles = selected_rectangles(app);
    let target = corner_target(app, rectangles);
    let entries = corner_entries();
    let mut radii = Vec::new();
    let mut kinds = Vec::new();
    // An inline form whose captions share one column: each label starts the column and the fields
    // after the labels line up.
    with_env(
        ui,
        |scope| {
            scope.values.set(CaptionColumn::SHARED);
        },
        |ui| {
            FieldGroup::new(tl!("Corners")).labels(LabelScheme::Inline).show(ui, |ui, _| {
                for (k, label, corner) in rectangle_corners() {
                    Field::new(label).show(ui, |ui, _| {
                        Row::new().wrap(true).show(ui, |ui, _| {
                            let field = NumberField::length(label, Bind::given(Some(corner_length(&lc, k))), lengths).edit_target(target);
                            let out = field.show(ui);
                            radii.push((k, out.invalid, out.edit));
                            if let Some(kind) = corner_select(ui, corner, Some(lc.kind(k)), &entries) {
                                kinds.push((k, kind));
                            }
                        });
                    });
                }
            });
        },
    );
    for (k, unreadable, edit) in &radii {
        apply_radius_edits(app, edit, |app, r| set_rectangle_corners(app, json!({"radius": r}), Some(*k)));
        note_radius_draft(app, edit.response.id, *unreadable);
    }
    for (k, kind) in kinds {
        set_rectangle_kinds(app, kind, Some(k));
    }
}

/// [`corner_radius_row`]'s field: [`corner_radius`], which a new value sets on those corners.
pub(crate) fn corner_radius_field(app: &mut VectorcraftApp, ui: &mut Ui, n: &Node) {
    let corners = radius_corners(app);
    let target = corner_target(app, corners);
    let out = NumberField::length(tl!("Corner Radius"), Bind::given(corner_radius(app, n)), general_lengths(app)).edit_target(target).show(ui);
    apply_radius_edits(app, &out.edit, |app, r| app.run("object.setLiveShape", json!({"radius": r})).is_ok());
    note_radius_draft(app, out.edit.response.id, out.invalid);
}

/// Applies the events of a corner radius field ([`apply_corner_radius`]) and keeps which field the edit in progress is
/// typed in, for [`note_radius_draft`].
fn apply_radius_edits(app: &mut VectorcraftApp, edit: &EditResponse<Option<f64>>, mut set: impl FnMut(&mut VectorcraftApp, f64) -> bool) {
    for event in &edit.events {
        apply_corner_radius(app, event, &mut set);
        if let EditEvent::Update { id, .. } = event
            && let Some(open) = app.corner_edit.as_mut().filter(|open| open.id == *id)
        {
            open.field = Some(edit.response.id);
        }
    }
}

/// Notes whether the text now in the corner radius field `field` is no radius, for the edit in progress in it: the
/// field refuses such text when it ends and puts back the radii the edit began with.
pub(crate) fn note_radius_draft(app: &mut VectorcraftApp, field: egui::Id, unreadable: bool) {
    if let Some(open) = app.corner_edit.as_mut().filter(|open| open.field == Some(field)) {
        open.unreadable = unreadable;
    }
}

/// Applies one event of a polygon's corner kind select in an undo scope ([`apply_corner_edit`]):
/// `set` sets a kind on its corners and returns whether it did.
pub(crate) fn apply_corner_kind(
    app: &mut VectorcraftApp,
    event: &EditEvent<CornerKind>,
    mut set: impl FnMut(&mut VectorcraftApp, CornerKind) -> bool,
) {
    apply_corner_edit(app, event, "kind", |app, kind| set(app, *kind).then(|| json!(kind)));
}

/// Applies one event of a corner radius field in an undo scope ([`apply_corner_edit`]): `set` sets a
/// radius on the field's corners and returns whether it did. A field left blank puts back the radii
/// the edit began with, and a negative radius typed in is 0, as the command takes 0 or more.
fn apply_corner_radius(app: &mut VectorcraftApp, event: &EditEvent<Option<f64>>, mut set: impl FnMut(&mut VectorcraftApp, f64) -> bool) {
    let blank = match event {
        EditEvent::Commit { id, after: None, .. } => Some(EditEvent::cancel(*id, CancelReason::Dismissed, None)),
        _ => None,
    };
    let event = blank.as_ref().unwrap_or(event);
    apply_corner_edit(app, event, "radius", |app, v| v.map(|r| r.max(0.0)).filter(|r| set(app, *r)).map(|r| json!(r)));
    if let EditEvent::Update { id, value, .. } = event
        && let Some(edit) = app.corner_edit.as_mut().filter(|edit| edit.id == *id)
    {
        edit.blank = value.is_none();
    }
}

/// Applies one event of a corner field in an undo scope: `set` sets a value on the field's corners
/// and returns what it set, for the Corner Tool's option `key`. The tool can take over the value the
/// edit leaves on the corners when it ends ([`keep_for_corner_tool`]).
fn apply_corner_edit<V: Clone>(
    app: &mut VectorcraftApp,
    event: &EditEvent<V>,
    key: &'static str,
    mut set: impl FnMut(&mut VectorcraftApp, &V) -> Option<Value>,
) {
    let mut applied = None;
    apply_event(app, event, &EditPath::Scope, &mut |app, v: &V, _| applied = set(app, v));
    match event {
        // An update that set nothing leaves the last value, also that of another gesture that settled
        // this one.
        EditEvent::Update { id, .. } => {
            if let (Some(value), Some(st)) = (applied, app.session.active()) {
                app.corner_edit = Some(CornerEdit { id: *id, key, value, document: restores(st), field: None, blank: false, unreadable: false });
            }
        }
        EditEvent::Set { .. } => {
            if let Some(value) = applied {
                keep_for_corner_tool(app, key, value);
            }
        }
        // A commit that set nothing leaves the value of the edit's last update.
        EditEvent::Commit { id, .. } => {
            let updated = take_corner_edit(app, *id);
            if let Some(value) = applied.or(updated.map(|edit| edit.value)) {
                keep_for_corner_tool(app, key, value);
            }
        }
        EditEvent::Cancel { id, reason: CancelReason::HostChanged, .. } => keep_settled_corner_edit(app, *id),
        EditEvent::Cancel { id, .. } => drop(take_corner_edit(app, *id)),
        _ => {}
    }
}

/// What a corner field's gesture in progress has set on its corners.
pub(crate) struct CornerEdit {
    id: GestureId,
    /// The Corner Tool's option that `value` is for.
    key: &'static str,
    value: Value,
    /// The document and its restore counts ([`restores`]) when the value was set.
    document: (u64, u64, u64, u64),
    /// The radius field the edit is typed in.
    field: Option<egui::Id>,
    /// Whether the field is blank now, so its end puts back what the edit began with.
    blank: bool,
    /// Whether the text in the field now is no radius ([`note_radius_draft`]), so its end does the same.
    unreadable: bool,
}

/// A document's identity and the counts that advance when an older state of it comes back.
fn restores(st: &vectorcraft_engine::DocState) -> (u64, u64, u64, u64) {
    (st.uid, st.reverts, st.history_restores, st.rollbacks)
}

/// Takes the edit of gesture `id`, if it is the latest one of a corner field.
fn take_corner_edit(app: &mut VectorcraftApp, id: GestureId) -> Option<CornerEdit> {
    app.corner_edit.take_if(|edit| edit.id == id)
}

/// Gesture `id` ended without a commit and its edits stay, as when another field's edit settles it
/// or its field goes away: the value it set, if it is a corner field's, is one the Corner Tool can
/// take over, unless an undo or a revert has taken it off the corners. A radius field cleared by then
/// has kept the last radius typed on its corners, so the tool takes that one unless it is 0.
pub(crate) fn keep_settled_corner_edit(app: &mut VectorcraftApp, id: GestureId) {
    if let Some(edit) = take_corner_edit(app, id)
        && app.session.documents().iter().any(|st| restores(st) == edit.document)
    {
        keep_for_corner_tool(app, edit.key, edit.value);
    }
}

/// Before a press on the canvas that the Corner Tool takes with Use Last Corner Radius on, settles
/// the corner field's gesture in progress ([`settle_other_preview`]): a typed field commits only
/// after the press, which already cuts with the tool's values and can load a cut corner's. A field
/// that is blank at the press, or holds text that is no radius, puts its corners' radii back first,
/// before the press can edit the document, and leaves the tool nothing.
pub(crate) fn settle_corner_edit_before_press(app: &mut VectorcraftApp) {
    if !app.session.corner_tool_uses_last_radius() {
        return;
    }
    if let Some(edit) = app.corner_edit.take_if(|edit| edit.blank || edit.unreadable) {
        let cancel = EditEvent::cancel(edit.id, CancelReason::Dismissed, None);
        apply_event(app, &cancel, &EditPath::Scope, &mut |_, _: &Option<f64>, _| {});
        app.settled_previews.insert(edit.id);
    } else if app.corner_edit.is_some() {
        settle_other_preview(app, None);
    }
}

/// Makes `kind`, set on corners in a panel or bar, the Corner Tool's ([`keep_for_corner_tool`]).
pub(crate) fn keep_corner_kind(app: &mut VectorcraftApp, kind: CornerKind) {
    keep_for_corner_tool(app, "kind", json!(kind));
}

/// Sets the Corner Tool's option `key` to `value`, set on corners in a panel or bar, when it is
/// active with Use Last Corner Radius on ([`vectorcraft_engine::Session::corner_tool_uses_last_radius`]),
/// so its next click cuts with it. The document and its undo steps stay as they are. The tool cuts
/// nothing visible with a radius of 0, so it keeps its radius then, as it does past its range.
fn keep_for_corner_tool(app: &mut VectorcraftApp, key: &'static str, value: Value) {
    let cuts = key != "radius" || value.as_f64().is_some_and(|r| r > 0.0 && r <= corner_tool::MAX_RADIUS);
    if cuts && app.session.corner_tool_uses_last_radius() {
        app.run("tool.setOption", json!({"tool": corner_tool::ID, "key": key, "value": value})).ok();
    }
}

/// The icon the command catalog gives command `id`: the Align panel's distribute and Align To
/// buttons' (its align buttons' as the Control bar draws them, [`align::bar_glyph`], and the outside-edge
/// ones as the panel draws them, [`align::panel_glyph`]) and the
/// Pathfinder panel's, so a bar or menu row of the command shows the panel's glyph, and each
/// tool's in the set `tools` (Tool Icons), which the tool rail and its flyouts show. `None` for every other command.
pub(crate) fn command_icon(id: &str, tools: crate::icons::ToolIcons) -> Option<&'static str> {
    use align::{AlignTo, Button};
    if let Some(tool) = id.strip_prefix("tool:") {
        return vectorcraft_tools::tool_info(tool).map(|t| tools.tool_icon(t.icon));
    }
    if let Some(op) = id.strip_prefix("object.pathfinder.") {
        return pathfinder::SHAPE_MODES.iter().chain(&pathfinder::PATHFINDERS).find(|(_, _, o)| *o == op).map(|(icon, _, _)| *icon);
    }
    if let Some(to) = align::align_to_command(id) {
        return Some(match to {
            AlignTo::Selection => "dc-alignto-selection",
            AlignTo::Key => "dc-alignto-key",
            AlignTo::Artboard => "dc-alignto-artboard",
        });
    }
    let in_table = |table: &[(&'static str, &str, &str, &str)], axis: &str, v: &str| table.iter().find(|r| r.2 == axis && r.3 == v).map(|r| r.0);
    match align::button(id)? {
        b @ Button::Align(..) => align::bar_glyph(b).or_else(|| align::panel_glyph(b)),
        Button::AlignCenters => Some("dc-al-center"),
        Button::Distribute(axis, v) => in_table(&align::DISTRIBUTE, axis, v),
        Button::Spacing("vertical") => Some("dc-dist-vspace"),
        Button::Spacing(_) => Some("dc-dist-hspace"),
        Button::Push(axis) => align::PUSH.iter().find(|r| r.1 == axis).map(|r| r.0),
    }
}

/// The corners that the Corners link, its pop-up and the Corner Radius field beside it edit:
/// [`picked_corners`].
pub(crate) struct PickedCorners {
    /// `object.setLiveShape`'s `items`: `{id, corners}` for each path.
    pub items: Vec<Value>,
    /// The same corners as `items`: each path's id and its [`CornerPlace`]s.
    pub corners: Vec<(NodeId, Vec<CornerPlace>)>,
    /// The radius the corners share, as a document length; None when they differ.
    pub radius: Option<f64>,
    /// The kind the corners share; None when they differ.
    pub kind: Option<CornerKind>,
    /// Whether their paths store relative radii; None when the paths differ.
    pub relative: Option<bool>,
}

/// A corner: its anchor index, counted across subpaths, and a hash of what the index is counted
/// in. A live rectangle's, polygon's or star's corners keep their order, so the hash covers only
/// their number, and moving, rotating or scaling the shape keeps it. On any other path the hash
/// covers the corner's subpath of the unrounded path: its first anchor index, whether it is closed,
/// and each anchor's position and handles relative to the subpath's first anchor, in millionths of
/// a point. Moving the path, or changing another subpath without changing the subpath's first
/// anchor index, keeps it. Reversing, rotating or scaling the subpath, or changing its anchors,
/// changes it. Rounding a corner leaves the unrounded path as it is.
pub(crate) type CornerPlace = (usize, u64);

/// Each corner of node `n`'s Live Corners `lc` as its [`CornerPlace`], hashing each subpath once.
fn corner_places(n: &Node, lc: &LiveCorners, corners: &BTreeSet<usize>) -> Vec<CornerPlace> {
    if matches!(n.live_shape(), Some(LiveShape::Rectangle { .. } | LiveShape::Polygon { .. } | LiveShape::Star { .. })) {
        let mut hasher = DefaultHasher::new();
        lc.corners.len().hash(&mut hasher);
        let shape = hasher.finish();
        return corners.iter().map(|&k| (k, shape)).collect();
    }
    let mut places = Vec::with_capacity(corners.len());
    let mut first = 0;
    for subpath in &lc.base.subpaths {
        let end = first + subpath.anchors.len();
        let mut picked = corners.range(first..end).peekable();
        if picked.peek().is_some()
            && let Some(origin) = subpath.anchors.first().map(|a| a.p)
        {
            let mut hasher = DefaultHasher::new();
            first.hash(&mut hasher);
            subpath.closed.hash(&mut hasher);
            subpath.anchors.len().hash(&mut hasher);
            for anchor in &subpath.anchors {
                for p in [anchor.p, anchor.h_in, anchor.h_out] {
                    [((p.x - origin.x) * 1e6).round() as i64, ((p.y - origin.y) * 1e6).round() as i64].hash(&mut hasher);
                }
            }
            let shape = hasher.finish();
            places.extend(picked.map(|&k| (k, shape)));
        }
        first = end;
    }
    places
}

/// The selected live rectangles, as one hash, for (document uid, File › Revert count, revision).
fn selected_rectangles(app: &mut VectorcraftApp) -> u64 {
    let Some(st) = app.session.active() else { return 0 };
    let key = (st.uid, st.reverts, st.revision);
    if let Some((k, id)) = app.canvas.selected_rectangles
        && k == key
    {
        return id;
    }
    // The live rectangles among the selected objects, the ones `set_rectangle_corners` sets.
    let mut hasher = DefaultHasher::new();
    let mut objects = st.selection.objects.to_vec();
    objects.sort_unstable();
    for id in objects {
        if st.doc.node(id).is_some_and(|n| matches!(n.live_shape(), Some(LiveShape::Rectangle { .. }))) {
            id.hash(&mut hasher);
        }
    }
    let rectangles = hasher.finish();
    app.canvas.selected_rectangles = Some((key, rectangles));
    rectangles
}

/// The corners that `object.setLiveShape` with a `radius` and no `items` sets, as one hash: each
/// selected object with Live Corners and its [`LiveCorners::picked`] corners. Measured once per
/// (document uid, File › Revert count, revision): the panels read it every frame, and Select All
/// can select hundreds of thousands of shapes.
fn radius_corners(app: &mut VectorcraftApp) -> u64 {
    let Some(st) = app.session.active() else { return 0 };
    let key = (st.uid, st.reverts, st.revision);
    if let Some((k, id)) = app.canvas.radius_corners
        && k == key
    {
        return id;
    }
    let mut hasher = DefaultHasher::new();
    let mut objects = st.selection.objects.to_vec();
    objects.sort_unstable();
    for id in objects {
        let Some(n) = st.doc.node(id) else { continue };
        let Some(lc) = LiveCorners::of(n) else { continue };
        let corners = lc.picked(st.selection.partial(id));
        if !corners.is_empty() {
            (id, corner_places(n, &lc, &corners)).hash(&mut hasher);
        }
    }
    let corners = hasher.finish();
    app.canvas.radius_corners = Some((key, corners));
    corners
}

/// The picked corners of the selection: for each selected path with Live Corners, the corners
/// holding a Direct-Selected anchor, or every corner of a path selected whole. A path whose
/// selected anchors hold no corner adds none. None when no path adds a corner.
pub(crate) fn picked_corners(app: &VectorcraftApp) -> Option<PickedCorners> {
    fn shared<T: Copy>(values: &[T], same: impl Fn(T, T) -> bool) -> Option<T> {
        let (&first, rest) = values.split_first()?;
        rest.iter().all(|v| same(*v, first)).then_some(first)
    }
    let st = app.session.active()?;
    let (mut items, mut picked, mut radii, mut kinds, mut relative) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for &id in &st.selection.objects {
        let Some(n) = st.doc.node(id) else { continue };
        let Some(lc) = LiveCorners::of(n) else { continue };
        let corners = st.selection.partial(id).map_or_else(|| lc.all(), |anchors| lc.corners_of(anchors));
        if corners.is_empty() {
            continue;
        }
        for &k in &corners {
            radii.push(corner_length(&lc, k));
            kinds.push(lc.kind(k));
        }
        relative.push(lc.radii_relative());
        items.push(json!({"id": id, "corners": corners}));
        picked.push((id, corner_places(n, &lc, &corners)));
    }
    if items.is_empty() {
        return None;
    }
    picked.sort_unstable_by_key(|(id, _)| *id);
    Some(PickedCorners {
        items,
        corners: picked,
        radius: shared(&radii, |a, b| (a - b).abs() < 1e-9),
        kind: shared(&kinds, |a, b| a == b),
        relative: shared(&relative, |a, b| a == b),
    })
}

/// Run `object.setLiveShape` with `p` (a `kind`, `radius` or `relativeRadii`) on `picked`'s
/// corners: one undo step, or none when nothing changes. `App::run` reports a failure in the
/// status bar. Returns whether the command succeeded.
pub(crate) fn set_picked_corners(app: &mut VectorcraftApp, picked: &PickedCorners, mut p: Value) -> bool {
    p["items"] = json!(picked.items);
    app.run("object.setLiveShape", p).is_ok()
}

/// Sets `kind` on `picked`'s corners ([`set_picked_corners`]); the Corner Tool can take it over
/// ([`keep_corner_kind`]).
pub(crate) fn set_picked_kind(app: &mut VectorcraftApp, picked: &PickedCorners, kind: CornerKind) {
    if set_picked_corners(app, picked, json!({"kind": kind})) {
        keep_corner_kind(app, kind);
    }
}

/// Applies the edits of a corner radius field showing [`PickedCorners::radius`] to `picked`'s corners: every value of a
/// scrub, a wheel run or typing sets them, and the gesture is one undo step. A field left blank puts back the radii the
/// edit began with. The Control bar's field, the Properties panel's and the Corners pop-up's share it.
pub(crate) fn apply_picked_radius(app: &mut VectorcraftApp, picked: &PickedCorners, edit: &EditResponse<Option<f64>>) {
    apply_radius_edits(app, edit, |app, r| set_picked_corners(app, picked, json!({"radius": r})));
}

/// The Corners link of the Control bar and the Properties panel: a click on it opens or closes
/// [`corners_popup`] under it.
pub(crate) fn corners_link(app: &mut VectorcraftApp, ui: &mut Ui) {
    let link = option_link(tl!("Corners")).tooltip(tl!("Corner options")).show(ui).response;
    Popover::new(tl!("Corner options"), Bind::kept())
        .overlay(|overlay| overlay.opened_by(&link, Trigger::Click))
        .show(ui, |ui, _| corners_popup(app, ui));
}

/// The Corners pop-up: the corner kind, the radius (blank while the picked corners differ) and
/// the rounding, Relative or Absolute (neither while their paths differ), of the picked corners
/// ([`picked_corners`]). Each change sets them on those corners alone, in one undo step.
fn corners_popup(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some(picked) = picked_corners(app) else { return };
    let lengths = general_lengths(app);
    let target = corner_target(app, &picked.corners);
    let (mut kind, mut relative, mut radius) = (None, None, None);
    Stack::new().show(ui, |ui, _| {
        Field::new(tl!("Corner")).show(ui, |ui, _| {
            let group = RadioGroup::new(tl!("Corner"), Bind::given(picked.kind)).show(ui, |ui, _| {
                Stack::new().show(ui, |ui, _| {
                    for k in CornerKind::ALL {
                        Radio::new(Some(k)).label(crate::dialogs::corners::kind_label(k)).show(ui);
                    }
                });
            });
            if let Some(Some(k)) = group.output.events.committed() {
                kind = Some(*k);
            }
        });
        Field::new(tl!("Radius")).show(ui, |ui, _| {
            radius = Some(NumberField::length(tl!("Radius"), Bind::given(picked.radius), lengths).edit_target(target).show(ui));
        });
        let rounding = RadioGroup::new(tl!("Rounding"), Bind::given(picked.relative)).show(ui, |ui, _| {
            Row::new().show(ui, |ui, _| {
                Radio::new(Some(true)).label(tl!("Relative")).show(ui);
                Radio::new(Some(false)).label(tl!("Absolute")).show(ui);
            });
        });
        if let Some(Some(on)) = rounding.output.events.committed() {
            relative = Some(*on);
        }
    });
    // Applied after the Stack, whose body runs twice (measure, then real).
    if let Some(radius) = radius {
        apply_picked_radius(app, &picked, &radius.edit);
        note_radius_draft(app, radius.edit.response.id, radius.invalid);
    }
    if let Some(kind) = kind {
        set_picked_kind(app, &picked, kind);
    }
    if let Some(on) = relative {
        set_picked_corners(app, &picked, json!({"relativeRadii": on}));
    }
}

/// The Fonts panel. The web build has no font store, so it has no such panel.
pub(crate) const FONTS_ID: &str = "fonts";

/// Number of selected objects.
pub(crate) fn selection_len(app: &VectorcraftApp) -> usize {
    app.session.active().map(|d| d.selection.len()).unwrap_or(0)
}

/// Whether the panel part `key` is hidden by its panel's menu.
pub(crate) fn part_hidden(app: &VectorcraftApp, key: &str) -> bool {
    app.ui.hidden_parts.contains(key)
}

/// Hides or shows the panel part `key`.
pub(crate) fn set_part_hidden(app: &mut VectorcraftApp, key: &'static str, on: bool) {
    if on {
        app.ui.hidden_parts.insert(key);
    } else {
        app.ui.hidden_parts.remove(key);
    }
}

pub fn show_icon_panel(app: &mut VectorcraftApp, ui: &mut Ui, id: &str) {
    match id {
        properties::QUICK_ACTIONS_ID => properties::show_quick_actions(app, ui),
        "swatches" => swatches::show(app, ui),
        swatch_strip::ID => swatch_strip::show(app, ui),
        "color" => color::show(app, ui),
        "colorGuide" => color_guide::show(app, ui),
        "stroke" => stroke::show(app, ui),
        "transparency" => transparency::show(app, ui),
        "appearance" => appearance::show(app, ui),
        "graphicStyles" => graphic_styles::show(app, ui),
        "align" => align::show(app, ui),
        "pathfinder" => pathfinder::show(app, ui),
        blend::ID => blend::show(app, ui),
        "transform" => transform::show(app, ui),
        path_length::ID => path_length::show(app, ui),
        "history" => history::show(app, ui),
        "actions" => actions::show(app, ui),
        action_studio::ID => action_studio::show(app, ui),
        "info" => info::show(app, ui),
        "separations" => separations::show(app, ui),
        "artboards" => artboards::show(app, ui),
        "gradient" => gradient::show(app, ui),
        "character" => character::show(app, ui),
        "paragraph" => paragraph::show(app, ui),
        "glyphs" => glyphs::show(app, ui),
        #[cfg(not(target_arch = "wasm32"))]
        FONTS_ID => fonts::show(app, ui),
        "navigator" => navigator::show(app, ui),
        "brushes" => brushes::show(app, ui),
        "symbols" => symbols::show(app, ui),
        "patternOptions" => pattern_options::show(app, ui),
        repeater::ID => repeater::show(app, ui),
        mockup::ID => mockup::show(app, ui),
        "imageTrace" => image_trace::show(app, ui),
        "openType" => opentype::show(app, ui),
        "docInfo" => doc_info::show(app, ui),
        "charStyles" => text_styles::show(app, ui, text_styles::Kind::Char),
        "paraStyles" => text_styles::show(app, ui, text_styles::Kind::Para),
        "magicWand" => magic_wand::show(app, ui),
        "tabs" => tabs::show(app, ui),
        find_replace_art::ID => find_replace_art::show(app, ui),
        search_replace::ID => search_replace::show(app, ui),
        flattener_preview::ID => flattener_preview::show(app, ui),
        "attributes" => attributes::show(app, ui),
        svg_interactivity::ID => svg_interactivity::show(app, ui),
        svg_source::ID => svg_source::show(app, ui),
        variables::ID => variables::show(app, ui),
        "colorThemes" => color_themes::show(app, ui),
        color_wheel::ID => color_wheel::show(app, ui),
        concept_vector::ID => concept_vector::show(app, ui),
        links::ID => links::show(app, ui),
        preflight::ID => preflight::show(app, ui),
        asset_export::ID => asset_export::show(app, ui),
        css_properties::ID => css_properties::show(app, ui),
        three_d::ID => three_d::show(app, ui),
        script_console::ID => script_console::show(app, ui),
        learn::ID => learn::show(app, ui),
        discover::ID => discover::show(app, ui),
        retype::ID => retype::show(app, ui),
        crate::addons::cleanup::ID => crate::addons::cleanup::show(app, ui),
        crate::addons::color::ID => crate::addons::color::show(app, ui),
        crate::addons::packaging::ID => crate::addons::packaging::show(app, ui),
        crate::addons::packaging::preview::ID => crate::addons::packaging::preview::show(app, ui),
        crate::addons::pathtools::ID => crate::addons::pathtools::show(app, ui),
        crate::addons::pathtools::shape::ID => crate::addons::pathtools::shape::show(app, ui),
        crate::addons::pathtools::parallel_offset::ID => crate::addons::pathtools::parallel_offset::show(app, ui),
        crate::addons::pen::ID => crate::addons::pen::show(app, ui),
        crate::addons::units::ID => crate::addons::units::show(app, ui),
        id if library_panel::parse(id).is_some() => library_panel::show(app, ui, id),
        id if plugin_panel::parse(id).is_some() => plugin_panel::show(app, ui, id),
        _ => {
            Text::new(tl!("This panel is on the roadmap (see the parity plan).")).shade(Shade::Muted).show(ui);
        }
    }
}

/// Carries out one of a panel menu's commands; `None` for a command the panel does not run itself.
type PanelRun = fn(&mut VectorcraftApp, &str, &Value) -> Option<Result<Value, String>>;

/// A panel's menu: its rows, the states of its commands and the commands it runs itself, all from
/// the panel's module.
struct PanelMenuSource {
    id: &'static str,
    rows: fn(&VectorcraftApp) -> Vec<PanelRow>,
    states: fn(&VectorcraftApp, &mut CommandStates),
    run: PanelRun,
}

/// For a panel whose menu rows are commands that run elsewhere (engine, UI or add-on commands, or
/// the framework's own rows).
fn runs_none(_: &mut VectorcraftApp, _: &str, _: &Value) -> Option<Result<Value, String>> {
    None
}

/// Lists a panel's menu from its module's `menu_rows`, `menu_states` and `run`; a module that serves
/// two panels takes the panel's kind.
macro_rules! menu {
    ($id:expr, $module:ident) => {
        menu!($id, $module, run: $module::run)
    };
    ($id:expr, $module:ident, run: $run:expr) => {
        PanelMenuSource { id: $id, rows: $module::menu_rows, states: $module::menu_states, run: $run }
    };
    ($id:expr, $module:ident, $kind:expr) => {
        PanelMenuSource {
            id: $id,
            rows: |app| $module::menu_rows(app, $kind),
            states: |app, states| $module::menu_states(app, $kind, states),
            run: runs_none,
        }
    };
}

/// Every panel with a menu of its own.
static PANEL_MENUS: &[PanelMenuSource] = &[
    menu!("swatches", swatches),
    menu!("color", color),
    PanelMenuSource {
        id: "colorGuide",
        rows: |_| color_guide::menu_rows(),
        states: |app, states| {
            for (command, state) in color_guide::menu_states(app) {
                states.set(command, state);
            }
        },
        run: |app, id, _| {
            let command = HarmonyCommand::from_ref(&CommandRef::new(id))?;
            Some(color_guide::run(app, command).map(|()| Value::Null))
        },
    },
    menu!("stroke", stroke),
    menu!("transparency", transparency),
    menu!("appearance", appearance),
    menu!("graphicStyles", graphic_styles, run: |app, id, p| id.starts_with("ui.graphicStyles.").then(|| graphic_styles::run(app, id, p))),
    menu!("align", align),
    menu!("pathfinder", pathfinder),
    menu!("transform", transform),
    menu!("history", history),
    menu!(action_studio::ID, action_studio),
    menu!("info", info),
    menu!("separations", separations),
    menu!("artboards", artboards),
    menu!("gradient", gradient),
    menu!("character", character),
    menu!("paragraph", paragraph),
    menu!("glyphs", glyphs, run: |app, id, p| id.starts_with("ui.glyphs.").then(|| glyphs::run(app, id, p).map(|()| Value::Null))),
    #[cfg(not(target_arch = "wasm32"))]
    menu!(FONTS_ID, fonts),
    menu!("navigator", navigator, run: runs_none),
    menu!("brushes", brushes),
    menu!("symbols", symbols),
    menu!("patternOptions", pattern_options),
    menu!(repeater::ID, repeater),
    menu!("imageTrace", image_trace),
    menu!("openType", opentype),
    menu!("docInfo", doc_info),
    menu!("charStyles", text_styles, text_styles::Kind::Char),
    menu!("paraStyles", text_styles, text_styles::Kind::Para),
    menu!("magicWand", magic_wand),
    menu!(search_replace::ID, search_replace),
    menu!("tabs", tabs),
    menu!("libraries", libraries),
    menu!(flattener_preview::ID, flattener_preview),
    menu!("attributes", attributes),
    menu!(svg_interactivity::ID, svg_interactivity),
    menu!("colorThemes", color_themes),
    menu!(color_wheel::ID, color_wheel),
    PanelMenuSource {
        id: "layers",
        rows: |app| layers::menu_rows(app),
        states: |app, states| layers::menu_states(app, states),
        run: |app, id, p| layers::run(app, id, p),
    },
    menu!(links::ID, links),
    menu!(asset_export::ID, asset_export),
    menu!(css_properties::ID, css_properties),
    menu!(variables::ID, variables),
    menu!(script_console::ID, script_console),
    menu!(retype::ID, retype, run: retype::command),
    menu!("actions", actions_menu),
    menu!("properties", quick_actions_menu, run: quick_actions_menu::command),
    menu!(crate::addons::packaging::ID, packaging_menu, run: runs_none),
];

/// The check boxes that a panel draws and that are commands of its module's `run`, by the panel's id. A panel's menu can
/// have a row for one of them.
static PANEL_CHECKS: &[(&str, &[transform::OptionCheck])] = &[("transform", &transform::OPTION_CHECKS)];

use crate::addons::packaging as packaging_menu;
use actions::menu as actions_menu;
use properties::quick_actions as quick_actions_menu;

/// The rows of panel `id`'s (≡) menu; none for a panel without a menu of its own.
pub(crate) fn panel_rows(app: &VectorcraftApp, id: &str) -> Vec<PanelRow> {
    if library_panel::parse(id).is_some() {
        return library_panel::menu_rows(app, id);
    }
    PANEL_MENUS.iter().find(|m| m.id == id).map_or_else(Vec::new, |m| (m.rows)(app))
}

/// The ids of the open library panels.
fn open_library_panels(app: &VectorcraftApp) -> Vec<String> {
    let layout = crate::panel_docking::layout_of(&app.ui);
    app.ui.library_panels.iter().map(|l| library_panel::panel_id(&l.kind, &l.id)).filter(|panel| layout.contains(panel)).collect()
}

/// Sets the states of every panel menu's commands, the open library panels' included, and of the
/// Contextual Task Bar's and the Edit Toolbar drawer's.
pub(crate) fn panel_menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    for menu in PANEL_MENUS {
        (menu.states)(app, states);
    }
    for panel in open_library_panels(app) {
        library_panel::menu_states(app, &panel, states);
    }
    crate::canvas::task_bar::menu_states(app, states);
    crate::edit_toolbar::menu_states(app, states);
}

/// Whether a panel's menu lists the command `id`, which no command catalog has to hold.
pub(crate) fn in_panel_menu(app: &VectorcraftApp, id: &str) -> bool {
    let mut states = CommandStates::default();
    panel_menu_states(app, &mut states);
    states.get(&CommandRef::new(id)).is_some()
}

/// Names the panel menu rows `rows` in `states`, each by its English label shown in the UI language: a row the menu bar
/// and the keymap do not list has no catalog label, and shows its command id without one. The state set for a row
/// keeps its enabled and checked flags.
pub(crate) fn name_rows<'a>(states: &mut CommandStates, rows: impl IntoIterator<Item = (CommandRef, &'a str)>) {
    for (command, label) in rows {
        let state = states.get(&command).cloned().unwrap_or_default();
        states.set(command, state.title(crate::i18n::t(label)));
    }
}

/// Runs panel menu command `id` when a panel runs it itself; `None` otherwise.
pub(crate) fn run_menu_command(app: &mut VectorcraftApp, id: &str, params: &Value) -> Option<Result<Value, String>> {
    if id == "ui.libraryPanel.add" {
        return Some(library_panel::run(app, id, params));
    }
    option_rows::run(app, id, params).or_else(|| PANEL_MENUS.iter().find_map(|menu| (menu.run)(app, id, params)))
}

pub fn libraries(app: &mut VectorcraftApp, ui: &mut Ui) {
    libraries::show(app, ui);
}

// ---------- shared helpers ----------

/// The paint command of the active proxy (Fill or Stroke), or of the inactive one.
pub(crate) fn proxy_cmd(app: &VectorcraftApp, inactive: bool) -> &'static str {
    if app.session.fill_active != inactive { "paint.setFill" } else { "paint.setStroke" }
}

/// The first selected node, borrowed (for per-frame reads that need no copy of it).
fn first_node(app: &VectorcraftApp) -> Option<&Node> {
    let st = app.session.active()?;
    st.selection.objects.first().and_then(|id| st.doc.node(*id))
}

/// Is Alt held? A click on a colour then paints the inactive proxy.
pub(crate) fn alt_held(ui: &Ui) -> bool {
    ui.input(|i| i.modifiers.alt)
}

/// Apply a clicked colour, swatch or None (`params`: `{color}`, `{swatch}` or `{none}`) to the
/// active proxy, or with Alt held to the inactive one, which stays behind. An error goes to the status line.
pub(crate) fn apply_click(app: &mut VectorcraftApp, ui: &Ui, mut params: Value) {
    let alt = alt_held(ui);
    params["focus"] = json!(!alt);
    run_or_report(app, proxy_cmd(app, alt), params);
}

/// Runs command `id` with `params` for a click or drop, showing any error it returns in the status line, including the
/// errors that [`VectorcraftApp::run`] only returns: a UI command's own, such as `ui.colorPicker`'s.
pub(crate) fn run_or_report(app: &mut VectorcraftApp, id: &str, params: Value) {
    if let Err(e) = app.run(id, params) {
        app.status(e);
    }
}

/// Whether the Fill/Stroke proxy's wells and buttons and the Color panel's controls can paint: dimmed while
/// `paint.setFill` can't run, as with no document open.
pub(crate) fn paint_controls_enabled(app: &VectorcraftApp) -> bool {
    crate::menus::control_enabled(app, "paint.setFill")
}

/// Fill and stroke as the proxies show them ([`vectorcraft_engine::Session::proxy_paints`]: the
/// Appearance panel's active item for the proxy of its kind, else the first selected object's, a
/// group's first painted object's, else the defaults for new art).
/// Cached while the app has its interface context, per [`PaintInputs`].
pub(crate) fn current_paints(app: &VectorcraftApp) -> (Paint, Paint) {
    let Some(ctx) = &app.ui_ctx else { return app.session.proxy_paints() };
    if app.session.active().is_none() {
        return app.session.proxy_paints();
    }
    match pstate::<Option<Arc<(PaintInputs, (Paint, Paint))>>>(ctx, "proxy-paints") {
        Some(c) if c.0.same(app, true) => c.1.clone(),
        _ => {
            #[cfg(test)]
            PROXY_PAINT_WALKS.set(PROXY_PAINT_WALKS.get() + 1);
            let paints = app.session.proxy_paints();
            if let Some(inputs) = PaintInputs::of(app) {
                set_pstate(ctx, "proxy-paints", Some(Arc::new((inputs, paints.clone()))));
            }
            paints
        }
    }
}

/// What the proxies' fill and stroke and the mixed marks are read from: the document and its
/// revision, the selection, the Appearance panel's active item, whether the active tool paints with
/// the proxies' colors, and the defaults for new art. The picked mesh points and selected
/// characters can change without a document revision. Proxies, panels and menus
/// read these several times a frame, so they reuse the paints while the inputs match.
pub(crate) struct PaintInputs {
    uid: u64,
    revision: u64,
    /// The selected objects, the targeted object, and the symbol instance object or Objects on Path
    /// member chosen in them; selected anchors and segments do not change the paints.
    selection: (Vec<NodeId>, Option<NodeId>, Option<vectorcraft_doc::SymbolPart>, Option<NodeId>),
    item: Option<usize>,
    /// Whether the tool paints with the fill and the stroke for new art, and whether it is the Gradient tool, for which
    /// the proxies follow the gradient it shows.
    tool: (bool, bool, bool),
    /// Whether a selected object is a gradient mesh or could hold one, which the document revision
    /// and the selection settle.
    may_hold_mesh: bool,
    mesh_points: Option<PaintMeshPoints>,
    characters: Option<(NodeId, usize, usize, bool)>,
    defaults: (Paint, Paint, vectorcraft_tools::SwatchPlaces),
}

impl PaintInputs {
    fn tool(s: &vectorcraft_engine::Session) -> (bool, bool, bool) {
        (s.tool_paints(false), s.tool_paints(true), s.tool_id() == "gradient")
    }

    /// The inputs of the active document; `None` without one.
    fn of(app: &VectorcraftApp) -> Option<Self> {
        let s = &app.session;
        let st = s.active()?;
        let may_hold_mesh =
            st.selection.subjects().iter().any(|id| st.doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Mesh(_)) || n.is_container()));
        Some(Self {
            uid: st.uid,
            revision: st.revision,
            selection: (st.selection.objects.clone(), st.selection.target, st.selection.symbol_part.clone(), st.selection.on_path_member),
            item: s.appearance_item(),
            tool: Self::tool(s),
            may_hold_mesh,
            mesh_points: mesh_picks(app, may_hold_mesh),
            characters: s.proxy_text_selection(),
            defaults: (s.paint.fill.clone(), s.paint.stroke.clone(), s.paint.places),
        })
    }

    /// Whether the app's active document still has these inputs, the defaults for new art left out
    /// unless `defaults`. The document and selected objects are borrowed.
    fn same(&self, app: &VectorcraftApp, defaults: bool) -> bool {
        let s = &app.session;
        let Some(st) = s.active() else { return false };
        self.uid == st.uid
            && self.revision == st.revision
            && self.item == s.appearance_item()
            && self.tool == Self::tool(s)
            && self.selection.0 == st.selection.objects
            && self.selection.1 == st.selection.target
            && self.selection.2 == st.selection.symbol_part
            && self.selection.3 == st.selection.on_path_member
            && (!defaults || (self.defaults.0 == s.paint.fill && self.defaults.1 == s.paint.stroke && self.defaults.2 == s.paint.places))
            // The revision and selection match, so `may_hold_mesh` still holds.
            && self.mesh_points == mesh_picks(app, self.may_hold_mesh)
            && self.characters == s.proxy_text_selection()
    }
}

enum PaintMeshPoints {
    Selection(vectorcraft_tools::meshedit::MeshPointSelection),
    Eyedropper(Value),
}

impl PartialEq for PaintMeshPoints {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Selection(before), Self::Selection(after)) => Arc::ptr_eq(before, after),
            (Self::Eyedropper(before), Self::Eyedropper(after)) => before == after,
            _ => false,
        }
    }
}

/// The point selection matters to the proxies only when selected artwork can hold a gradient mesh.
fn mesh_picks(app: &VectorcraftApp, may_hold_mesh: bool) -> Option<PaintMeshPoints> {
    if !may_hold_mesh {
        return None;
    }
    let session = &app.session;
    match session.tool_mesh_points() {
        Some(points) => Some(PaintMeshPoints::Selection(points.clone())),
        None if session.tool_id() == "eyedropper" => session.tool_options().get("meshPoints").cloned().map(PaintMeshPoints::Eyedropper),
        None => None,
    }
}

#[cfg(test)]
thread_local! {
    /// How many times [`current_paints`] walked the selection on this thread.
    pub(crate) static PROXY_PAINT_WALKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Whether the selected objects' fills and strokes differ (the proxies show "?"), cached per
/// [`PaintInputs`] other than the defaults for new art.
pub(crate) fn mixed_paints(app: &VectorcraftApp, ctx: &egui::Context) -> (bool, bool) {
    if app.session.active().is_none() {
        return (false, false);
    }
    match pstate::<Option<Arc<(PaintInputs, (bool, bool))>>>(ctx, "proxy-mixed") {
        Some(c) if c.0.same(app, false) => c.1,
        _ => {
            let mixed = walk_mixed_paints(app);
            if let Some(inputs) = PaintInputs::of(app) {
                set_pstate(ctx, "proxy-mixed", Some(Arc::new((inputs, mixed))));
            }
            mixed
        }
    }
}

/// [`mixed_paints`] for readers without a `Ui`, such as the panel menus' states: from the same cache while the app
/// has its interface context, else from a walk of the selection.
pub(crate) fn mixed_paints_now(app: &VectorcraftApp) -> (bool, bool) {
    match &app.ui_ctx {
        Some(ctx) => mixed_paints(app, ctx),
        None => walk_mixed_paints(app),
    }
}

/// [`vectorcraft_engine::Session::proxy_mixed`], which walks the selection.
fn walk_mixed_paints(app: &VectorcraftApp) -> (bool, bool) {
    #[cfg(test)]
    MIXED_PAINT_WALKS.set(MIXED_PAINT_WALKS.get() + 1);
    app.session.proxy_mixed()
}

#[cfg(test)]
thread_local! {
    /// How many times [`walk_mixed_paints`] walked the selection on this thread.
    pub(crate) static MIXED_PAINT_WALKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The stroke the Stroke panel, Control bar and Properties show: while the Type tool edits text,
/// the selected characters' stroke, else [`vectorcraft_engine::Session::shown_stroke`].
pub(crate) fn current_stroke(app: &VectorcraftApp) -> Option<StrokeLayer> {
    if character::text_editing(app).is_some() {
        return character::text_style(app).map(|(c, _)| c.stroke_layer());
    }
    app.session.shown_stroke()
}

/// Returns which Stroke panel values the edited strokes do not share and whether Align Stroke applies
/// ([`vectorcraft_engine::Session::stroke_mixed`]), cached by document revision and active Appearance row.
/// While the Type tool edits text, the selected characters' stroke shows as it is, and aligns to their glyphs.
/// While the Live Paint Bucket is active, the panel shows the one stroke it paints with, as it does
/// with nothing selected.
pub(crate) fn stroke_mixed(app: &VectorcraftApp, ctx: &egui::Context) -> StrokeMixed {
    if character::text_editing(app).is_some() {
        return StrokeMixed { can_align: true, ..Default::default() };
    }
    if app.session.tool_paints(true) {
        return StrokeMixed { can_align: true, ..Default::default() };
    }
    let Some(st) = app.session.active() else { return StrokeMixed::default() };
    let key = (st.uid, st.revision, app.session.appearance_item());
    match pstate::<Option<((u64, u64, Option<usize>), StrokeMixed)>>(ctx, "stroke-mixed") {
        Some((k, mixed)) if k == key => mixed,
        _ => {
            let mixed = app.session.stroke_mixed();
            set_pstate(ctx, "stroke-mixed", Some((key, mixed)));
            mixed
        }
    }
}

/// Opacity and blend mode as the Transparency panel and Control bar show them. The masked object
/// takes precedence during mask editing, and a selected symbol part's values come next (`None` when they differ).
/// Type paths without
/// an active row have no object transparency to edit. Otherwise: the Appearance
/// panel's active item's (including a selected type path's own row), else the first picked gradient mesh point's opacity (which
/// `transparency.set` changes then) with its object's blend mode, else the first selected object's.
pub(crate) fn current_transparency(app: &VectorcraftApp) -> Option<(f32, BlendMode)> {
    if app.session.active().is_some_and(|st| st.doc.mask_edit.is_some() || st.selection.symbol_part.is_some()) {
        let info = app.session.transparency_info();
        return info.opacity.zip(info.blend).map(|(opacity, blend)| ((opacity / 100.0) as f32, blend));
    }
    if let Some(values) = app.session.appearance_item_transparency() {
        return Some(values);
    }
    if app.session.active().is_some_and(|st| st.doc.mask_edit.is_none() && st.selection.is_type_paths()) {
        return None;
    }
    let n = first_node(app)?;
    let picked = app.session.mesh_points_picked().and_then(|points| {
        let (id, v) = points.first()?;
        let d = &app.session.active()?.doc;
        let m = match &d.node(*id)?.kind {
            NodeKind::Mesh(m) => m,
            _ => return None,
        };
        Some((m.points.get(*v.first()?)?.opacity, d.node(*id)?.blend))
    });
    Some(picked.unwrap_or((n.opacity, n.blend)))
}

/// [`current_transparency`] for the Control bar, which draws on every frame. A selected symbol part's values come from
/// a copy of its symbol's art with the instance's appearance changes applied, so they are worked out again only when
/// the document, its revision or the selected part changes.
pub(crate) fn bar_transparency(app: &VectorcraftApp, ctx: &egui::Context) -> Option<(f32, BlendMode)> {
    type Key = (std::sync::Weak<vectorcraft_doc::Document>, u64, NodeId, Vec<u32>);
    let Some((st, part)) = app.session.active().filter(|st| st.doc.mask_edit.is_none()).and_then(|st| Some((st, st.selection.symbol_part.as_ref()?)))
    else {
        return current_transparency(app);
    };
    let doc = Arc::downgrade(&st.doc);
    let fresh = |k: &Key| k.0.ptr_eq(&doc) && k.1 == st.revision && k.2 == part.instance && k.3 == part.path;
    if let Some((key, values)) = pstate::<Option<(Key, Option<(f32, BlendMode)>)>>(ctx, "bar-part-transparency")
        && fresh(&key)
    {
        return values;
    }
    let values = current_transparency(app);
    set_pstate(ctx, "bar-part-transparency", Some(((doc.clone(), st.revision, part.instance, part.path.clone()), values)));
    values
}

/// The objects a selection field edits, as a field's edit target: the document with how many times File › Revert,
/// Undo or Redo and other rollbacks (`DocState::rollbacks`) replaced its content (after which a node id can name
/// another object), the selected objects (or the object targeted in the Layers panel) in id order, and the selected
/// symbol part. A field with an unfinished value drops it when these change, and keeps it when the same objects are
/// selected in another order. Switching between whole objects and their type paths changes the target.
pub(crate) type SelectionTarget = (Option<(u64, u64, u64, u64)>, Vec<NodeId>, Option<(NodeId, Vec<u32>)>, bool);

/// The [`SelectionTarget`] of the active document.
pub(crate) fn selection_target(app: &VectorcraftApp) -> SelectionTarget {
    let Some(st) = app.session.active() else { return (None, vec![], None, false) };
    let part = st.selection.symbol_part.as_ref().map(|p| (p.instance, p.path.clone()));
    let mut subjects = st.selection.subjects().to_vec();
    subjects.sort_unstable();
    (Some((st.uid, st.reverts, st.history_restores, st.rollbacks)), subjects, part, st.selection.is_type_paths())
}

/// What the Transparency panel's and the Control bar's Opacity fields edit, as their edit target: the
/// [`SelectionTarget`], the masked object while its mask is edited, the Appearance panel's active item with the first
/// selected object, whose stack holds it, and the picked gradient mesh points (see [`current_transparency`]).
pub(crate) type TransparencyTarget = (SelectionTarget, Option<NodeId>, Option<(NodeId, usize)>, Option<Vec<(NodeId, Vec<usize>)>>);

/// The [`TransparencyTarget`] of the active document.
pub(crate) fn transparency_target(app: &VectorcraftApp) -> TransparencyTarget {
    let st = app.session.active();
    let masked = st.and_then(|st| st.doc.mask_edit.as_ref()).map(|m| m.object);
    let first = st.and_then(|st| st.selection.subjects().first().copied());
    let item = app.session.appearance_item().zip(first).map(|(index, object)| (object, index));
    (selection_target(app), masked, item, app.session.mesh_points_picked())
}

/// Is the active proxy "?" (the selected objects' paints differ)?
pub(crate) fn active_mixed(app: &VectorcraftApp, ctx: &egui::Context) -> bool {
    let (f, s) = mixed_paints(app, ctx);
    if app.session.fill_active { f } else { s }
}

/// The paint behind the active proxy.
pub(crate) fn active_paint(app: &VectorcraftApp) -> Paint {
    let (f, s) = current_paints(app);
    if app.session.fill_active { f } else { s }
}

/// A command's label and its current shortcuts in this window, as a tool's tip names its keys.
fn with_key(ctx: &egui::Context, label: &str, id: &str) -> String {
    crate::keymap::with_keys(label, &craft::ui::runtime::commands::chords(ctx, &crate::keymap::command_of(id)))
}

/// The two wells and the Swap and Default buttons, with their current keys and the wells' double-click action.
pub(crate) fn proxy_names(ctx: &egui::Context) -> [String; 4] {
    let well =
        |label| crate::i18n::fmt(tl!("{well}, double-click for the Color Picker"), &[("well", with_key(ctx, label, "paint.toggleActive").as_str())]);
    [
        well(tl!("Fill")),
        well(tl!("Stroke")),
        with_key(ctx, tl!("Swap Fill and Stroke"), "paint.swap"),
        with_key(ctx, tl!("Default Fill and Stroke"), "paint.default"),
    ]
}

/// The Fill and Stroke wells of a proxy, for this proxy and the Color panel's pair: a color, a
/// gradient or None drawn as itself, a pattern as the well's plain fill (no texture is supplied), "?"
/// when the selected objects' paints differ, and the stroke as a ring.
pub(crate) fn proxy_wells(app: &VectorcraftApp, ctx: &egui::Context) -> [PairWell; 2] {
    let (fill, stroke) = current_paints(app);
    let (fill, stroke) = (crate::panels::color::indicator_paint(app, &fill), crate::panels::color::indicator_paint(app, &stroke));
    paint_wells(&fill, &stroke, mixed_paints(app, ctx), &proxy_names(ctx))
}

/// The Fill and Stroke wells of `fill` and `stroke`, each "?" where `mixed` (the fill's and the stroke's) holds. The
/// stroke's "?" is in the open middle of its ring.
fn paint_wells(fill: &Paint, stroke: &Paint, mixed: (bool, bool), names: &[String; 4]) -> [PairWell; 2] {
    let well = |label: &str, paint: &Paint, mixed: bool| {
        PairWell::paint(label.to_owned(), if mixed { Mixed::Mixed } else { Mixed::Same(well_paint(paint, &|_| None)) })
            .mixed_mark(MixedMark::Question)
    };
    [well(&names[0], fill, mixed.0), well(&names[1], stroke, mixed.1).ring(true)]
}

/// The Fill/Stroke proxy ([`draw_proxy`]), whose clicks and drops run at once ([`run_proxy`]).
pub(crate) fn proxy(app: &mut VectorcraftApp, ui: &mut Ui) {
    let out = draw_proxy(app, ui);
    run_proxy(app, &out);
}

/// Draws the Fill/Stroke wells, with the active well in front, and the Swap and Default buttons, dimmed while
/// [`paint_controls_enabled`] is false. The caller can draw the pair while borrowing the app, then apply its actions
/// with [`run_proxy`].
pub(crate) fn draw_proxy(app: &VectorcraftApp, ui: &mut Ui) -> SwatchPairOutput<PanelDrag> {
    let mut picks = Vec::new();
    let props = ProxyInputs::of(app, ui.ctx(), &mut picks, false, false);
    draw_proxy_inputs(&props, ui)
}

/// Runs what [`draw_proxy`] reported: its clicks run commands ([`proxy_events`]), and a paint dropped on a well that
/// is not "?" paints that proxy.
pub(crate) fn run_proxy(app: &mut VectorcraftApp, out: &SwatchPairOutput<PanelDrag>) {
    proxy_events(app, out);
    if let Some((well, drag)) = &out.dropped {
        drop_paint(app, *well, drag);
    }
}

/// The Fill/Stroke proxy of [`proxy`], replayed while what it shows ([`ProxyInputs`]) holds still and nothing reaches
/// it (`MemoView`): the Tools panel shows it under the tools in every frame. `id` is the view's id among the memoized
/// views of its scroll area. Scrolled out of view, it still runs or replays, so its accessibility nodes stay. With
/// `fill_width` (a Tools rail of two or more columns or with enlarged tools) its wells grow to take the width `ui`
/// offers.
pub(crate) fn proxy_replayed(app: &mut VectorcraftApp, ui: &mut Ui, id: &'static str, fill_width: bool) {
    let mut picks = Vec::new();
    let props = ProxyInputs::of(app, ui.ctx(), &mut picks, true, fill_width);
    let _ = craft::ui::contract::MemoView::new(id, props, show_proxy).shown_out_of_view().show(ui);
    proxy_picks(app, picks);
}

/// The key of what [`proxy_replayed`] shows, for a view around it that replays while that holds still. How far the
/// wells grow follows the width of that view, which its own place holds.
pub(crate) fn proxy_key(app: &VectorcraftApp, ctx: &egui::Context) -> u128 {
    craft::ui::contract::MemoKey::of(&ProxyInputs::of(app, ctx, &mut Vec::new(), true, false))
}

/// What a Fill/Stroke proxy shows and reads: the fill's and stroke's paints, whether each is "?", which one is active,
/// and the active document its drags come from and its drops go to.
#[derive(craft::ui::contract::MemoProps)]
struct ProxyInputs<'a> {
    /// The fill and the stroke as `Debug` writes them, which differ whenever the paints differ; empty for a proxy that
    /// is not memoized ([`proxy`]), which has no key.
    paints: String,
    #[memo_props(covered_by = "paints", reason = "written out in full in paints")]
    fill: Paint,
    #[memo_props(covered_by = "paints", reason = "written out in full in paints")]
    stroke: Paint,
    /// The fill and the stroke as the wells show them: in a CMYK document their nearest CMYK
    /// reproduction, in a working-RGB paint. The paints above keep the stored values for drags.
    #[memo_props(covered_by = "paints", reason = "derived from fill, stroke and the document colour mode in paints")]
    fill_display: Paint,
    #[memo_props(covered_by = "paints", reason = "derived from fill, stroke and the document colour mode in paints")]
    stroke_display: Paint,
    /// The color settings the wells convert the paints with ([`color_key`]); 0 for a proxy that is not memoized.
    color: u64,
    /// The fill and the stroke the Default Fill and Stroke glyph shows ([`profile_default_colors`]).
    default_colors: [Option<Srgba>; 2],
    /// The selected objects' fills differ ("?").
    fill_mixed: bool,
    /// The selected objects' strokes differ ("?").
    stroke_mixed: bool,
    /// The fill is the active proxy.
    fill_active: bool,
    /// The proxy can paint ([`paint_controls_enabled`]); with no document open it is dimmed.
    enabled: bool,
    /// The active document's `uid` and `reverts`, which mark the drags and test the drops.
    current: Option<[u64; 2]>,
    #[memo_props(hash = "an interface language: an index into the languages offered")]
    lang: crate::i18n::Lang,
    /// Live labels also invalidate the replay when a shortcut is changed or removed.
    names: [String; 4],
    /// The wells grow to take the width the proxy is offered (a Tools rail of two or more columns or with enlarged
    /// tools).
    fill_width: bool,
    /// What the proxy reported in the pass.
    picked: craft::ui::contract::Outbox<'a, ProxyPick>,
}

impl<'a> ProxyInputs<'a> {
    /// The proxy's inputs as `app` has them, reporting into `picks`; `keyed` fills the inputs only a memoized proxy
    /// reads (`paints` and `color`); `fill_width` grows the wells to the width the proxy is offered.
    fn of(app: &VectorcraftApp, ctx: &egui::Context, picks: &'a mut Vec<ProxyPick>, keyed: bool, fill_width: bool) -> ProxyInputs<'a> {
        let (fill, stroke) = current_paints(app);
        let (fill_mixed, stroke_mixed) = mixed_paints(app, ctx);
        let cmyk = crate::panels::color::cmyk_document(app);
        let (paints, color) = if keyed { (format!("{cmyk}\n{fill:?}\n{stroke:?}"), color_key()) } else { (String::new(), 0) };
        let (fill_display, stroke_display) = (crate::panels::color::indicator_paint(app, &fill), crate::panels::color::indicator_paint(app, &stroke));
        ProxyInputs {
            paints,
            fill,
            stroke,
            fill_display,
            stroke_display,
            color,
            default_colors: profile_default_colors(app),
            fill_mixed,
            stroke_mixed,
            fill_active: app.session.fill_active,
            enabled: paint_controls_enabled(app),
            current: app.session.active().map(|st| [st.uid, st.reverts]),
            lang: crate::i18n::current(),
            names: proxy_names(ctx),
            fill_width,
            picked: craft::ui::contract::Outbox::new(picks),
        }
    }
}

/// The fill and the stroke that the Default Fill and Stroke glyph shows, the fill in front as in the wells: the solid
/// colors, or None, of the current document's Default Graphic Style, or the white and black of its color mode in a
/// document without that style. With no document open the glyph shows a white fill and a black stroke. A gradient or a
/// pattern has no single color, so white stands for such a fill and black for such a stroke.
fn profile_default_colors(app: &VectorcraftApp) -> [Option<Srgba>; 2] {
    use vectorcraft_doc::appearance::Appearance;

    let (white, black) = (Some(Srgba::WHITE), Some(Srgba::BLACK));
    let Some(st) = app.session.active() else {
        return [white, black];
    };
    let appearance = match st.doc.graphic_style(vectorcraft_doc::DEFAULT_GRAPHIC_STYLE) {
        Some(style) => Cow::Borrowed(&style.appearance),
        None => Cow::Owned(Appearance::default_art_for_mode(st.doc.color_mode)),
    };
    let cmyk = crate::panels::color::cmyk_document(app);
    let color = |paint: Option<&Paint>, standard| match paint {
        None | Some(Paint::None) => None,
        Some(Paint::Solid { color, .. }) => Some(srgba(&crate::panels::color::printable_color(cmyk, *color))),
        _ => standard,
    };
    let (fill, stroke) = (appearance.fill(), appearance.stroke());
    [color(fill.map(|fill| &fill.paint), white), color(stroke.map(|stroke| &stroke.paint), black)]
}

/// What a Fill/Stroke proxy reported in a pass.
enum ProxyPick {
    /// A command its clicks run ([`proxy_commands`]).
    Command(&'static str, Value),
    /// A paint dropped on a well.
    Dropped(Well, Box<PanelDrag>),
}

/// The Fill/Stroke proxy from [`ProxyInputs`].
fn show_proxy(p: &mut ProxyInputs<'_>, ui: &mut Ui) {
    #[cfg(test)]
    PROXY_RUNS.with(|n| n.set(n.get() + 1));
    let out = draw_proxy_inputs(p, ui);
    for (cmd, params) in proxy_commands(out.activated.then_some(out.active), out.double_clicked, out.swap, out.defaults) {
        p.picked.send(ProxyPick::Command(cmd, params));
    }
    if let Some((well, drag)) = out.dropped {
        p.picked.send(ProxyPick::Dropped(well, Box::new(drag)));
    }
}

/// Draws the proxy from the same inputs for deferred actions and replayed views.
fn draw_proxy_inputs(p: &ProxyInputs<'_>, ui: &mut Ui) -> SwatchPairOutput<PanelDrag> {
    let mixed = (p.fill_mixed, p.stroke_mixed);
    let wells = paint_wells(&p.fill_display, &p.stroke_display, mixed, &p.names);
    let active = if p.fill_active { Well::Primary } else { Well::Secondary };
    let current = p.current.map(|[uid, reverts]| (uid, reverts));
    SwatchPair::new(tl!("Fill and Stroke"), wells, Bind::given(active))
        .swap_button(p.names[2].clone())
        .default_button(p.names[3].clone())
        .default_button_colors(p.default_colors)
        .popover(false)
        .fill_width(p.fill_width)
        .enabled(p.enabled)
        .drags([Some(PanelDrag::paint_from(p.fill.clone(), current)), Some(PanelDrag::paint_from(p.stroke.clone(), current))])
        .accepts(move |well, drag| takes_drop(mixed, well, drag) && !drag.stale_rows(current))
        .show(ui)
}

/// Runs what a Fill/Stroke proxy reported, in order, showing a command's error in the status line.
fn proxy_picks(app: &mut VectorcraftApp, picks: Vec<ProxyPick>) {
    for pick in picks {
        match pick {
            ProxyPick::Command(cmd, params) => run_or_report(app, cmd, params),
            ProxyPick::Dropped(well, drag) => drop_paint(app, well, &drag),
        }
    }
}

#[cfg(test)]
thread_local! {
    /// How many times this thread drew the memoized Fill/Stroke proxy ([`show_proxy`]).
    pub(crate) static PROXY_RUNS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Runs what a Fill/Stroke proxy reported this pass ([`proxy_commands`]): this proxy's, or the
/// Color panel's, whose wells are the same two. A command's error goes to the status line.
pub(crate) fn proxy_events<P>(app: &mut VectorcraftApp, out: &SwatchPairOutput<P>) {
    for (cmd, params) in proxy_commands(out.activated.then_some(out.active), out.double_clicked, out.swap, out.defaults) {
        run_or_report(app, cmd, params);
    }
}

/// The commands a proxy's events run, in order: the other well made active brings that proxy
/// forward, Swap and Default, and a double click opens the Color Picker on that proxy's paint.
fn proxy_commands(activated: Option<Well>, double_clicked: Option<Well>, swap: bool, defaults: bool) -> Vec<(&'static str, Value)> {
    let mut commands = Vec::new();
    if let Some(well) = activated {
        commands.push(("paint.toggleActive", json!({ "fill": well == Well::Primary })));
    }
    if swap {
        commands.push(("paint.swap", json!({})));
    }
    if defaults {
        commands.push(("paint.default", json!({})));
    }
    if let Some(well) = double_clicked {
        commands.push(("ui.colorPicker", json!({ "stroke": well == Well::Secondary })));
    }
    commands
}

/// Whether a proxy well takes `drag`: a paint that paints something, dropped on a well that is not
/// "?" (`mixed`: the fill's and the stroke's).
fn takes_drop(mixed: (bool, bool), well: Well, drag: &PanelDrag) -> bool {
    let mixed = if well == Well::Primary { mixed.0 } else { mixed.1 };
    !mixed && matches!(drag, PanelDrag::Paint { params, .. } if !params.is_null())
}

/// Paints the fill (the primary well) or the stroke with the paint `drag` carries.
fn drop_paint(app: &mut VectorcraftApp, well: Well, drag: &PanelDrag) {
    let destination = app.session.active().map(|st| st.uid);
    if let PanelDrag::Paint { paint, rows: Some(rows), .. } = drag
        && !rows.unlinked_process_color
        && destination.is_some_and(|uid| uid != rows.document)
        && paint.color().is_some()
        && !paint.is_registration()
    {
        app.status(tl!("A linked color swatch can only be applied in its own document."));
        return;
    }
    let cmd = if well == Well::Primary { "paint.setFill" } else { "paint.setStroke" };
    if let Some(dragged) = drag.pattern_to_bring(destination) {
        let paint = |app: &mut VectorcraftApp, _: &str, swatch: &str| app.run(cmd, json!({ "swatch": swatch })).map(drop);
        if let Err(e) = crate::panel_drag::run_with_pattern(app, &dragged, paint) {
            app.status(e);
        }
    } else if let Some(mut params) = drag.paint_drop_params(app.session.active().map(|st| (st.uid, st.reverts))) {
        if well == Well::Secondary
            && let Some(gradient) = params.get_mut("gradient").and_then(Value::as_object_mut)
        {
            gradient.remove("dither");
        }
        run_or_report(app, cmd, params);
    }
}

/// The open Fill/Stroke chip popover: the chip it hangs from and the panel it shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaintPopover {
    /// The response id of the chip that opened it.
    chip: egui::Id,
    /// The panel it shows.
    view: ChipView,
    host: PaintPopoverHost,
}

/// The palette's host, so disappearing Properties rows and Task Bar chips close only their own palettes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PaintPopoverHost {
    Panel,
    Properties,
    TaskBar { document: u64, view: u32, viewport: egui::ViewportId, stroke: bool },
}

/// Puts away the palette opened from a Fill or Stroke chip of the Control bar that is not `drawn`.
pub(crate) fn close_hidden_bar_palette(app: &mut VectorcraftApp, drawn: impl Fn(egui::Id) -> bool) {
    if app.ui.paint_popover.is_some_and(|p| p.host == PaintPopoverHost::Panel && !drawn(p.chip)) {
        app.ui.paint_popover = None;
    }
}

pub(super) fn close_properties_paint_popover(app: &mut VectorcraftApp) {
    if app.ui.paint_popover.is_some_and(|p| p.host == PaintPopoverHost::Properties) {
        app.ui.paint_popover = None;
    }
}

pub(crate) fn retain_task_bar_paint_popover(app: &mut VectorcraftApp, ui: &Ui, fill_visible: bool, stroke_visible: bool) {
    if ui.is_sizing_pass() || craft::ui::runtime::measure::active(ui.ctx()) {
        return;
    }
    let hidden = match app.ui.paint_popover.map(|p| p.host) {
        Some(PaintPopoverHost::TaskBar { document, view, viewport, stroke }) => {
            let visible = if stroke { stroke_visible } else { fill_visible };
            !visible
                || app.session.fill_active == stroke
                || app.session.active().is_none_or(|st| st.uid != document)
                || crate::doc_windows::current(app).is_none_or(|(_, current)| current != view)
                || ui.ctx().viewport_id() != viewport
        }
        _ => false,
    };
    if hidden {
        app.ui.paint_popover = None;
    }
}

/// Whether the palette of a Contextual Task Bar chip is open.
pub(crate) fn task_bar_paint_popover_open(app: &VectorcraftApp) -> bool {
    app.ui.paint_popover.is_some_and(|p| matches!(p.host, PaintPopoverHost::TaskBar { .. }))
}

/// The panel a Fill/Stroke chip popover shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChipView {
    /// The Swatches panel.
    Swatches,
    /// The Color panel's mixer.
    Mixer,
    /// The Gradient panel: the stops of the proxy's gradient, each one's color editable.
    Gradient,
}

/// The Fill (or `stroke`) chip of the Control bar and the Properties panel: a small square of the proxy's paint, "?"
/// when the selected objects' paints differ, the stroke as a ring, as production drew both. A click brings that proxy
/// forward and opens a popover with the Swatches panel, or with the Gradient panel when the proxy is a gradient;
/// Shift-click (or the popover's toggle) shows the Color panel's mixer instead.
pub(crate) fn paint_chip(app: &mut VectorcraftApp, ui: &mut Ui, stroke: bool) {
    panel_paint_chip(app, ui, stroke, false);
}

pub(super) fn properties_paint_chip(app: &mut VectorcraftApp, ui: &mut Ui, stroke: bool) {
    panel_paint_chip(app, ui, stroke, true);
}

fn panel_paint_chip(app: &mut VectorcraftApp, ui: &mut Ui, stroke: bool, properties: bool) {
    let (fill, stroke_paint) = current_paints(app);
    let mixed = mixed_paints(app, ui.ctx());
    let (paint, mixed) = if stroke { (stroke_paint, mixed.1) } else { (fill, mixed.0) };
    paint_chip_with_host(app, ui, stroke, &paint, mixed, false, properties);
}

/// A chip using the supplied paint and mixed state, including the character-aware paint of the Task Bar.
pub(crate) fn paint_chip_for(app: &mut VectorcraftApp, ui: &mut Ui, stroke: bool, paint: &Paint, mixed: bool, task_bar: bool) {
    paint_chip_with_host(app, ui, stroke, paint, mixed, task_bar, false);
}

fn paint_chip_with_host(app: &mut VectorcraftApp, ui: &mut Ui, stroke: bool, paint: &Paint, mixed: bool, task_bar: bool, properties: bool) {
    let gradient = !mixed && matches!(paint, Paint::Gradient(_));
    let (label, tip) = match (stroke, gradient) {
        (true, false) => (tl!("Stroke"), tl!("Stroke: click for swatches, Shift-click for the color mixer")),
        (true, true) => (tl!("Stroke"), tl!("Stroke: click to edit the gradient, Shift-click for the color mixer")),
        (false, false) => (tl!("Fill"), tl!("Fill: click for swatches, Shift-click for the color mixer")),
        (false, true) => (tl!("Fill"), tl!("Fill: click to edit the gradient, Shift-click for the color mixer")),
    };
    let shown_paint = crate::panels::color::indicator_paint(app, paint);
    let shown = if mixed { Mixed::Mixed } else { Mixed::Same(well_paint(&shown_paint, &|_| None)) };
    let fallback = srgba(&shown_paint.color().unwrap_or(Color::BLACK));
    let out = PaintChip::new(label, Bind::given(shown), fallback)
        .chip_size(PaintChipSize::Compact)
        .popover(false)
        .ring(stroke)
        .mixed_mark(MixedMark::Question)
        .selected(task_bar && app.session.fill_active != stroke)
        .popup_mark(PopupMark::Menu)
        .tooltip(tip)
        .show(ui);
    // The Task Bar measures its members before drawing them at their actual location. Only the
    // drawn chip owns the palette, so a measuring chip must leave its state alone.
    if task_bar && (ui.is_sizing_pass() || craft::ui::runtime::measure::active(ui.ctx())) {
        return;
    }
    let chip = out.edit.response.id;
    if !task_bar && !properties {
        crate::chrome::note_popover_opener(app, ui, crate::chrome::BarOpener::PaintChip(chip));
    }
    if task_bar
        && app
            .ui
            .paint_popover
            .is_some_and(|p| matches!(p.host, PaintPopoverHost::TaskBar { stroke: opened, .. } if opened == stroke) && p.chip != chip)
    {
        app.ui.paint_popover = None;
    }
    if let Some(mods) = out.clicked {
        let view = match (mods.shift, gradient) {
            (true, _) => ChipView::Mixer,
            (false, true) => ChipView::Gradient,
            (false, false) => ChipView::Swatches,
        };
        // A click that asks for the panel this chip's open popover already shows closes it (#11338); a click asking
        // for another panel, or on the other chip, switches to that one.
        let host = if task_bar {
            let Some(st) = app.session.active() else { return };
            let Some((_, view)) = crate::doc_windows::current(app) else { return };
            PaintPopoverHost::TaskBar { document: st.uid, view, viewport: ui.ctx().viewport_id(), stroke }
        } else if properties {
            PaintPopoverHost::Properties
        } else {
            PaintPopoverHost::Panel
        };
        let wanted = PaintPopover { chip, view, host };
        if app.ui.paint_popover.is_none_or(|p| p.chip != chip) {
            app.ui.paint_popover_size = (app.ui.color_popup, HeldSize::default());
        }
        if app.ui.paint_popover == Some(wanted) {
            app.ui.paint_popover = None;
        } else {
            app.run("paint.toggleActive", json!({ "fill": !stroke })).ok();
            app.ui.paint_popover = Some(wanted);
        }
    }
    let mut open = app.ui.paint_popover.is_some_and(|p| p.chip == chip);
    if !open {
        return;
    }
    // The popover keeps its own open state: the Swatches body opens menus of its own (Swatch
    // Libraries, Show Swatch Kinds), which close with it (#536).
    // The Swatches body is one collection that scrolls inside the popover's room; the mixer and the Gradient panel
    // scroll with the popover.
    let popover = Popover::new(label, Bind::bound(&mut open)).opened_by(&out.edit.response);
    let popover = if app.ui.paint_popover.is_some_and(|p| p.view == ChipView::Swatches) { popover.collection_body() } else { popover };
    let _ = popover.show(ui, |ui, _| paint_popover(app, ui));
    if !open {
        app.ui.paint_popover = None;
    }
}

/// The body of a Fill/Stroke chip popover: a Swatches / Color Mixer / Gradient toggle above that panel's body.
/// The mixer is the Color panel, so its menu comes along: the color modes (Grayscale, RGB, HSB,
/// CMYK, Web Safe RGB), Invert, Complement and the rest (#4249). The mixer is a dock column wide and keeps its own
/// Hide Options and Show Recent Colors ([`color::Place`]). It edits the gradient stop selected in the Gradient view,
/// and a double-click on a stop there opens its color. Swatches keeps its own view, and the Gradient pop-up always
/// shows its options and presets ([`popup_view`]). The eyedropper of Swatches and the mixer ([`paint_dropper`]) closes
/// the popover.
fn paint_popover(app: &mut VectorcraftApp, ui: &mut Ui) {
    let view = app.ui.paint_popover.map_or(ChipView::Swatches, |p| p.view);
    let mixer = view == ChipView::Mixer;
    let mut picked = None;
    let mut sampled = None;
    Row::new().show(ui, |ui, _| {
        let views = [
            ("dc-swatches-panel", tl!("Swatches"), ChipView::Swatches),
            ("palette", tl!("Color Mixer (Shift-click the chip)"), ChipView::Mixer),
            ("dc-gradient", tl!("Gradient"), ChipView::Gradient),
        ];
        for (icon, tip, v) in views {
            if IconButton::new(IconId::new(icon)).label(tip).tooltip(tip).selected(view == v).show(ui).clicked() {
                picked = Some(v);
            }
        }
        sampled = paint_dropper(app, ui, view);
        match view {
            ChipView::Mixer => popup_view::menu_button(ui, color::popup_menu_rows),
            ChipView::Swatches => popup_view::menu_button(ui, swatches::popup_menu_rows),
            ChipView::Gradient => {}
        }
    });
    if let (Some(v), Some(open)) = (picked, &mut app.ui.paint_popover) {
        open.view = v;
    }
    Divider::horizontal().show(ui);
    // The views keep the largest size they have taken while the popover is open. Hide Options and Show Recent
    // Colors let the mixer's height follow its content again.
    let (sized_for, mut size) = app.ui.paint_popover_size;
    let popup_view = app.ui.color_popup;
    if mixer && sized_for != popup_view {
        size.restart_height();
    }
    if !mixer {
        size.keep_height();
    }
    held_size(ui, &mut size, |ui| match view {
        ChipView::Mixer => {
            Stack::new().width(LeastWidth::DockColumn).show(ui, |ui, _| color::show_popup(app, ui));
        }
        ChipView::Gradient => popup_view::show(app, ui, gradient::show),
        ChipView::Swatches => popup_view::show(app, ui, swatches::popover),
    });
    if !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx()) {
        app.ui.paint_popover_size = (if mixer { popup_view } else { sized_for }, size);
    }
    // After the body, which commits a field left by the click on the eyedropper.
    if let Some(target) = sampled {
        app.ui.paint_popover = None;
        sample_into(app, &target);
    }
}

/// The eyedropper of a Fill/Stroke chip popover. A click gives what the next click on the art recolors
/// ([`sample_into`]): in Swatches the active fill or stroke, as a click on a swatch there does, and in the mixer what its
/// sliders edit, which can be a gradient stop or a freeform point. The Gradient view shows none here: its stop row has
/// its own.
fn paint_dropper(app: &VectorcraftApp, ui: &mut Ui, view: ChipView) -> Option<color::Target> {
    let target = match view {
        ChipView::Swatches => color::Target::Paint(None, None),
        ChipView::Mixer => color::target_now(app),
        ChipView::Gradient => return None,
    };
    let tip = match &target {
        color::Target::Stop { .. } => tl!("Eyedropper: click the art to sample the stop's colour"),
        color::Target::Point { .. } => tl!("Eyedropper: click the art to sample the point's colour"),
        color::Target::Paint(..) => paint_dropper_tip(app.session.fill_active),
    };
    dropper_button(app, ui, tip).then_some(target)
}

/// The tooltip of an eyedropper that samples into a fill (`fill`) or a stroke.
fn paint_dropper_tip(fill: bool) -> &'static str {
    if fill { tl!("Eyedropper: click the art to sample the fill's color") } else { tl!("Eyedropper: click the art to sample the stroke's color") }
}

/// An eyedropper button with the tooltip `tip`, dimmed while nothing can be painted; whether it was clicked.
fn dropper_button(app: &VectorcraftApp, ui: &mut Ui, tip: &str) -> bool {
    let dropper = DropperButton::new(tip.to_owned(), Bind::given(false));
    let out = if paint_controls_enabled(app) {
        dropper.show(ui)
    } else {
        craft::ui::runtime::env::with_env(ui, |env| env.enabled = Some(false), |ui| dropper.show(ui))
    };
    out.request.is_some()
}

/// Arms the Eyedropper for one pick into `target`. A stop or point the mixer shows without one selected is selected
/// first, for the pick to recolor it. When it can't be selected, as a stop of a picked part of a symbol instance's art
/// can't, the status line says why and no pick is armed.
fn sample_into(app: &mut VectorcraftApp, target: &color::Target) {
    match target {
        color::Target::Stop { index, .. } => gradient::sample_stop(app, *index),
        color::Target::Point { index, .. } => {
            let select = (app.session.selected_freeform_point() != Some(*index)).then(|| ("paint.freeform.selectPoint", json!({ "index": index })));
            gradient::arm_eyedropper(app, "freeformPoint", select);
        }
        color::Target::Paint(..) => gradient::arm_eyedropper(app, "paint", None),
    }
}

/// The largest size a popover body has taken, with an option to let its height settle again.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct HeldSize {
    size: egui::Vec2,
    settling: bool,
}

impl HeldSize {
    /// Starts with a measured minimum size.
    pub(crate) fn with_minimum(size: egui::Vec2) -> Self {
        Self { size, settling: false }
    }

    /// Stops following a folding Color view when a different view is shown.
    pub(crate) fn keep_height(&mut self) {
        self.settling = false;
    }

    /// Follows the body's height until two runs agree, then keeps the largest height again.
    pub(crate) fn restart_height(&mut self) {
        self.size.y = 0.0;
        self.settling = true;
    }
}

/// Runs `body` at least as large as the largest size it has taken before (`held`), then grows `held` to the size it
/// takes now. A popover body whose content changes with a view, a mode or a search keeps its size this way, so the
/// popover's edges and the controls after the body stay where they are.
pub(crate) fn held_size<R>(ui: &mut Ui, held: &mut HeldSize, body: impl FnOnce(&mut Ui) -> R) -> R {
    let least = egui::vec2(held.size.x, if held.settling { 0.0 } else { held.size.y });
    // Only the real run's own content counts: a measuring run is offered room the body does not keep.
    let real = !ui.is_sizing_pass() && !craft::ui::runtime::measure::active(ui.ctx());
    let (out, took) = ui
        .scope(|ui| {
            let out = body(ui);
            let took = ui.min_rect().size();
            // The held size is allocated from the body's top corner, so the layout around counts the room the body does
            // not take now, with no gap added after the body's last item.
            if least.x > took.x || least.y > took.y {
                ui.allocate_rect(egui::Rect::from_min_size(ui.min_rect().min, least.max(took)), egui::Sense::hover());
            }
            (out, took)
        })
        .inner;
    if real {
        held.size.x = held.size.x.max(took.x);
        if held.settling {
            // An animated change (options folding away) takes a few runs; the size is held once two runs agree.
            held.settling = (took.y - held.size.y).abs() >= 0.5;
            held.size.y = took.y;
        } else {
            held.size.y = held.size.y.max(took.y);
        }
    }
    out
}

/// Whether `ui` runs only to measure its content, which a container (a panel's group in the dock) does before the run
/// that shows it. The framework scrolls to no row, opens no name field and moves no key focus in such a run.
pub(crate) fn measuring(ui: &Ui) -> bool {
    ui.is_sizing_pass() || craft::ui::runtime::measure::active(ui.ctx())
}

/// Takes the one-time request in `slot` (a row to scroll to, a name field to open) in the run that shows the panel. A
/// [`measuring`] run leaves it for that run.
pub(crate) fn take_request<T: Default>(ui: &Ui, slot: &mut T) -> T {
    if measuring(ui) { T::default() } else { std::mem::take(slot) }
}

/// Where a live control's gesture stands this pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Live {
    /// The value is being dragged.
    Dragging,
    /// The drag ended this pass.
    Released,
}

/// The reply's main warning in the engine's English. When it is a summary of several warnings,
/// take the individual messages from `warningDetails`.
pub(crate) fn primary_warnings(answer: &Value) -> Vec<&str> {
    let details: Vec<_> =
        answer["warningDetails"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|note| !note.is_empty()).collect();
    if details.is_empty() { answer["warning"].as_str().into_iter().collect() } else { details }
}

/// The reply's main warnings, or those from the first of its steps that warned.
pub(crate) fn command_warnings(answer: &Value) -> Option<Vec<&str>> {
    std::iter::once(answer).chain(answer["results"].as_array().into_iter().flatten()).map(primary_warnings).find(|warnings| !warnings.is_empty())
}

/// Run `cmd` live: while dragging, preview on top of an interaction snapshot; on release, commit
/// it as one undo step. Falls back to a plain run when no document is open. An error shows in the status line,
/// the refusal while a plug-in run holds the documents included. With no document open a drag previews nothing and
/// shows no error, since its release can still run `cmd`.
pub(crate) fn live_run(app: &mut VectorcraftApp, label: &str, cmd: &str, params: Value, phase: Live) {
    let open = app.session.active().is_some();
    if let Err(e) = try_live_run(app, label, cmd, params, phase)
        && (open || phase == Live::Released)
        && app.ui.status != e
    {
        app.status(e);
    }
}

/// [`live_run`], returning the error. The status line does not show every error this returns: the caller shows it.
pub(crate) fn try_live_run(app: &mut VectorcraftApp, label: &str, cmd: &str, params: Value, phase: Live) -> Result<(), String> {
    // The canvas press that took the field's focus committed this gesture already (`committed_preview`).
    if phase == Live::Released && std::mem::take(&mut app.canvas.committed_preview) {
        return Ok(());
    }
    let setup = app.begin_interaction(label);
    if setup.is_ok() {
        let taking_over = app.session.active().and_then(|st| st.interaction.as_ref()).is_some_and(|it| it.dialog_preview && label != it.label);
        if taking_over {
            app.session.move_dialog_text_place_to_base();
        }
        // As the scrub's undo step was, the gesture's previews stay in their document when another becomes active.
        if let Some(it) = app.session.active_mut().and_then(|st| st.interaction.as_mut()) {
            it.keep_on_switch = true;
            // A drag that begins over a dialog's live preview takes its interaction over: the drag's preview replaces
            // the dialog's, so the step is named for the drag, and commands from outside run inside it as they do in
            // any panel's drag.
            if taking_over {
                it.label = label.to_string();
                it.dialog = false;
                it.dialog_preview = false;
            }
        }
        let edit = app.session.preview(cmd, &params).map_err(|e| e.to_string());
        match &edit {
            Ok(answer) => {
                let warnings = command_warnings(answer);
                let shown = app.ui.live_warning.take();
                if let Some(warnings) = warnings {
                    app.status_with_command_warnings(&warnings);
                    app.ui.live_warning = Some((cmd.to_string(), app.ui.status_sets, app.ui.status.clone()));
                } else if let Some((shown_cmd, sets, text)) = shown {
                    // Only a preview of the same command rechecks what warned, and only while
                    // nothing else has written the status line since.
                    if shown_cmd != cmd {
                        app.ui.live_warning = Some((shown_cmd, sets, text));
                    } else if app.ui.status_sets == sets && app.ui.status == text {
                        app.ui.status.clear();
                    }
                }
            }
            Err(e) => app.ui.status.clone_from(e),
        }
        let commit = if phase == Live::Released { app.session.commit_interaction().map_err(|e| e.to_string()) } else { Ok(()) };
        if let Err(e) = &commit {
            if e.contains(vectorcraft_engine::OFF_DRAWING_AREA_ERR) {
                crate::dialogs::confirm::tell(app, e, "");
            }
            app.ui.status.clone_from(e);
        }
        app.sync_views();
        edit.map(drop).and(commit)
    } else if phase == Live::Released {
        app.run(cmd, params).map(drop)
    } else {
        setup
    }
}

/// Per-panel UI state kept in egui memory (not document state).
pub(crate) fn pstate<T: Clone + Default + Send + Sync + 'static>(ctx: &egui::Context, key: &str) -> T {
    ctx.data(|d| d.get_temp::<T>(egui::Id::unique(("panel-state", key)))).unwrap_or_default()
}
/// Store per-panel UI state in egui temp memory under the `panel-state` namespace.
pub(crate) fn set_pstate<T: Clone + Send + Sync + 'static>(ctx: &egui::Context, key: &str, v: T) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique(("panel-state", key)), v));
}

/// `ui.panelView {panel, view?, popup?}`: set the view of the Swatches, Graphic Styles or Symbols
/// panel (`panel`: swatches, graphicStyles or symbols), as the view items of its panel menu do;
/// without `view`, answer the current one. With `popup` true, the view is the one of the Swatches or
/// Graphic Styles pop-up ([`popup_view`]). An unknown panel or view, or `popup` with symbols, which
/// has no pop-up, is an error, and then nothing changes. → {panel, view}
pub(crate) fn set_view(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    if crate::menus::opt_bool(p, "popup")? == Some(true) && p["panel"] == "symbols" {
        return Err("the Symbols panel has no pop-up; leave out `popup`".to_string());
    }
    popup_view::run(app, p, |app| set_shown_view(app, p))?
}

/// [`set_view`] for the settings in place, the panels' or the pop-ups'.
fn set_shown_view(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    fn given<T: serde::de::DeserializeOwned>(p: &Value, err: &str) -> Result<Option<T>, String> {
        match p.get("view") {
            None | Some(Value::Null) => Ok(None),
            Some(v) => serde_json::from_value(v.clone()).map(Some).map_err(|_| err.to_string()),
        }
    }
    let ui = &mut app.ui;
    let (panel, view) = match p.get("panel").and_then(Value::as_str) {
        Some("swatches") => {
            if let Some(v) = given(p, "`view` is smallThumb, mediumThumb, largeThumb, smallList or largeList")? {
                ui.swatches_view = v;
            }
            ("swatches", json!(ui.swatches_view))
        }
        Some("graphicStyles") => {
            if let Some(v) = given(p, "`view` is thumbnail, smallList or largeList")? {
                ui.graphic_styles_view = v;
            }
            ("graphicStyles", json!(ui.graphic_styles_view))
        }
        Some("symbols") => {
            if let Some(v) = given(p, "`view` is thumbnail, smallList or largeList")? {
                ui.symbols_view = v;
            }
            ("symbols", json!(ui.symbols_view))
        }
        _ => return Err("`panel` is swatches, graphicStyles or symbols".to_string()),
    };
    Ok(json!({ "panel": panel, "view": view }))
}

/// The Session's recent colors (which every paint command feeds) as a wrapping row of swatch cells named
/// "Recent Colors", at the cell size of the panel's swatch grid, `per_row` cells to a row where the caller takes its
/// width from its content (a popover) and as many as the width holds otherwise; returns the one clicked, for the caller
/// to apply. A secondary click must press and release the same cell. A cell shows its color as
/// [`color::indicator_color`] gives it, is named by the color's values in its own model ([`libraries::own_value`]), also
/// in its tooltip, and drags the color as a solid paint, which the Swatches panel makes a swatch of.
pub(crate) fn recent_colors(app: &VectorcraftApp, ui: &mut Ui, per_row: Option<usize>) -> Option<Color> {
    let stored: Vec<Color> = app.session.recent_colors.to_vec();
    let cells: Vec<(Label, Srgba)> = stored.iter().map(|c| (Label::from(libraries::own_value(c)), srgba(&color::indicator_color(app, *c)))).collect();
    let dragged = stored.clone();
    // The row holds no selection between frames, so every click is a pick.
    let mut current = Selection::default();
    let mut table = SwatchTable::new(tl!("Recent Colors"), &cells)
        .spacing(SwatchSpacing::Spaced)
        .activate(ActivateOn::Click)
        .space(SpaceAction::ActivateLead)
        .selection(Bind::bound(&mut current))
        .drag_payload(move |drag: &ListDrag<usize>| dragged.get(drag.grabbed).map(|c| PanelDrag::paint(Paint::solid(*c))));
    if let Some(n) = per_row {
        table = table.per_row(n);
    }
    // Use the table's actual cell rects, including wrapping and clipping, to match secondary presses and releases.
    let clip = ui.clip_rect();
    let mut hits = vec![None; stored.len()];
    let out = table.show_items(ui, &SwatchRows::new(&cells), &mut |at, cx| {
        // The drawing pass replaces any rect a measuring pass wrote for this cell.
        if let Some(hit) = hits.get_mut(*at) {
            *hit = Some(cx.rect.intersect(clip));
        }
        let (name, color) = &cells[*at];
        Swatch::new(name.clone(), *color).cell().tooltip(name.clone())
    });
    let mut picked = out.open;
    // A table context request checks the press against the table rather than the cell. Remember the cell's index and
    // original color, so a list changed while the button is down cannot pick a replacement color at the same index.
    // Recent colors are shared, but a press belongs to the document that was active when it began.
    let document = app.session.active().map(|st| st.uid);
    let press_id = ui.scope_id().with(("recent-colors", "secondary-press"));
    // Measuring passes share the row's ID and input; leave the remembered press for the drawing pass.
    if !ui.is_sizing_pass() {
        let mut pressed_on = secondary_press::<(Option<u64>, usize, Color)>(ui.ctx(), press_id);
        for event in ui.input(|i| i.events.clone()) {
            match event {
                egui::Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, .. } => {
                    let on_layer = out.response.enabled() && ui.ctx().layer_id_at(pos) == Some(ui.layer_id());
                    let cell = hits
                        .iter()
                        .position(|r| on_layer && r.is_some_and(|r| r.contains(pos)))
                        .and_then(|at| stored.get(at).map(|c| (document, at, *c)));
                    if pressed {
                        pressed_on = cell;
                    } else if let Some((pressed_document, at, color)) = pressed_on.take()
                        && cell == Some((pressed_document, at, color))
                        && out.context == Some(at)
                    {
                        picked = picked.or(Some(at));
                    }
                }
                egui::Event::PointerGone | egui::Event::WindowFocused(false) => pressed_on = None,
                _ => {}
            }
        }
        keep_secondary_press(ui.ctx(), press_id, pressed_on);
    }
    // The stored color of the cell clicked, in its own model: colors in two models can draw alike.
    picked.and_then(|i| stored.get(i).copied())
}

/// Where [`keep_secondary_press`] keeps a press.
fn secondary_press_slot() -> egui::Id {
    egui::Id::unique("chip-row-secondary-press")
}

/// The secondary press on a chip of the row `row`, as [`keep_secondary_press`] kept it.
pub(crate) fn secondary_press<T: Clone + Send + Sync + 'static>(ctx: &egui::Context, row: egui::Id) -> Option<T> {
    ctx.data(|d| d.get_temp::<(egui::Id, T)>(secondary_press_slot())).filter(|(of, _)| *of == row).map(|(_, pressed)| pressed)
}

/// Keeps the secondary press on a chip of the row `row`, or forgets that row's press. All rows of one kind share one
/// slot, as a row's id can change with the document or the window it shows in.
pub(crate) fn keep_secondary_press<T: Clone + Send + Sync + 'static>(ctx: &egui::Context, row: egui::Id, pressed: Option<T>) {
    if let Some(pressed) = pressed {
        ctx.data_mut(|d| d.insert_temp(secondary_press_slot(), (row, pressed)));
    } else if secondary_press::<T>(ctx, row).is_some() {
        ctx.data_mut(|d| d.remove::<(egui::Id, T)>(secondary_press_slot()));
    }
}

/// A colour as command JSON, keeping its model.
pub(crate) use vectorcraft_tools::params::color_json;

/// [`paint_params`] for a swatch made from paint the app shows: a color and a gradient's stops
/// and points keep their color models (`keepModel`), in a CMYK document too.
pub(crate) fn swatch_paint_params(p: &Paint) -> Value {
    let mut v = paint_params(p);
    if matches!(p, Paint::Solid { swatch: None, .. } | Paint::Gradient(_)) {
        v["keepModel"] = json!(true);
    }
    v
}

/// [`swatch_paint_params`] to store `p` in a swatch. A gradient that keeps an aspect ratio and focal
/// point without a vector ([`vectorcraft_color::GradientPaint::shape`]) is placed on the box swatches
/// are stored on, so that the params give its focal point beside a vector.
pub(crate) fn stored_paint_params(p: &Paint) -> Value {
    match p {
        Paint::Gradient(g) if g.geom.is_none() && g.own_shape().is_some() => {
            let mut placed = g.clone();
            placed.pin(vectorcraft_doc::GraphicStyle::UNIT_BOX);
            swatch_paint_params(&Paint::Gradient(placed))
        }
        _ => swatch_paint_params(p),
    }
}

/// A CMYK ink percent row's rule over `range`: [`whole_steps`], showing and taking the decimals that the scope's
/// `InkDecimals` gives an ink percent. The decimals come from the framework's rule for the Grayscale K, an ink percent
/// like C, M, Y and K, so rows the app builds itself read the same setting as the Color panel's.
pub(crate) fn ink_steps(ui: &Ui, range: std::ops::RangeInclusive<f64>) -> ChannelRule {
    use craft::theme::ColorModel as _;
    let mut rule = whole_steps(range);
    rule.typed_decimals = GrayModel.channels().first().and_then(|k| ChannelRule::in_scope(ui, &GrayModel, k).typed_decimals);
    rule
}

/// A sub-heading over a group of a panel's controls ("Align Objects:", "Shape Modes:"): label text in the normal ink,
/// with no rule, as the reference app drew them.
pub(crate) fn subheading<'a>(title: impl Into<Label>) -> Section<'a> {
    Section::fixed(title).strength(HeaderStrength::Subheading)
}

/// A link to a control's options ("Stroke", "Opacity:", "Character:"): underlined in the normal ink, as the reference
/// app drew them; links that leave the panel's subject (a file, more results) keep the accent.
pub(crate) fn option_link(label: impl Into<Label>) -> Link {
    Link::new(label).tone(Tone::Neutral)
}

/// The empty state of a panel with nothing to show: `icon` over the title and the message,
/// centred in the panel.
pub(crate) fn empty_state(ui: &mut Ui, icon: &'static str, title: &str, body: &str) {
    notice_frame(ui, |ui| {
        Notice::new(Tone::Neutral, body.to_owned())
            .layout(NoticeLayout::Centred)
            .title(title.to_owned())
            .icon(NoticeIcon::Custom(IconSpec::svg(IconId::new(icon))))
            .show(ui);
    });
}

/// Shows a panel's centred notice inside the roomy pad, so that it keeps its distance from the tab strip, the panel's
/// edges and the controls above it.
pub(crate) fn notice_frame<R>(ui: &mut Ui, mut body: impl FnMut(&mut Ui) -> R) -> Option<R> {
    let mut out = None;
    Stack::new().fill_width().pad(Pad::Roomy).show(ui, |ui, _| out = Some(body(ui)));
    out
}

/// The body of a popover holding a form: the regular pad around it and the stack gap between its rows.
pub(crate) fn popover_body<R>(ui: &mut Ui, mut body: impl FnMut(&mut Ui) -> R) -> Option<R> {
    let mut out = None;
    Stack::new().pad(Pad::Regular).gap(Gap::Stack).show(ui, |ui, _| out = Some(body(ui)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With no document open the proxy's controls are dimmed. A proxy command that fails, here the `ui.colorPicker`
    /// that a well's double click runs, shows its error in the status line. With a document the controls are on and
    /// the commands run.
    #[test]
    fn with_no_document_the_proxy_is_dimmed_and_reports_its_errors() {
        let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        assert!(!paint_controls_enabled(&app));
        proxy_picks(&mut app, vec![ProxyPick::Command("ui.colorPicker", json!({ "stroke": false }))]);
        assert_eq!(app.ui.status, "no document open");
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        assert!(paint_controls_enabled(&app));
        let stroke = app.session.paint.stroke.clone();
        proxy_picks(&mut app, vec![ProxyPick::Command("paint.swap", json!({}))]);
        assert_eq!(app.session.paint.fill, stroke, "the swap runs");
    }

    /// While a plug-in run holds the documents, a panel's live edit is refused, and the refusal shows in the status
    /// line, while dragging and on release.
    #[test]
    fn a_live_edit_refused_while_a_run_holds_the_documents_shows_its_error() {
        let mut app = crate::tests::plugin_runs::held_by_a_run(|app| {
            app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        });
        let doc = app.session.active().unwrap().doc.clone();
        for phase in [Live::Dragging, Live::Released] {
            app.status("");
            live_run(&mut app, "Stroke Weight", "stroke.set", json!({"weight": 7}), phase);
            assert_eq!(app.ui.status, vectorcraft_engine::EngineError::PluginBusy.to_string(), "{phase:?}");
            assert_eq!(app.session.active().unwrap().doc, doc, "{phase:?}: the document stays");
        }
        let sets = app.ui.status_sets;
        live_run(&mut app, "Stroke Weight", "stroke.set", json!({"weight": 7}), Live::Dragging);
        assert_eq!(app.ui.status_sets, sets, "the same refusal again does not write the status line");
    }

    /// With no document open, a drag previews nothing and shows no error.
    #[test]
    fn a_live_drag_with_no_document_shows_no_error() {
        let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.status("");
        live_run(&mut app, "Stroke Weight", "stroke.set", json!({"weight": 7}), Live::Dragging);
        assert_eq!(app.ui.status, "");
    }

    #[test]
    fn default_glyph_follows_the_documents_default_graphic_style() {
        let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let ctx = crate::testing::ui_context();
        app.adopt_context(&ctx);
        let standard = [Some(Srgba::WHITE), Some(Srgba::BLACK)];
        assert_eq!(profile_default_colors(&app), standard, "with no document open");
        app.run("file.new", json!({"width": 200, "height": 200, "colorMode": "rgb"})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
        app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
        app.run("paint.setStroke", json!({"none": true})).unwrap();
        assert_eq!(profile_default_colors(&app), standard, "selection paint does not change the default glyph");
        let before = proxy_key(&app, &ctx);
        app.run("graphicStyle.redefine", json!({"name": vectorcraft_doc::DEFAULT_GRAPHIC_STYLE})).unwrap();
        let expected = [Some(srgba(&Color::from_hex("#ff0000").unwrap())), None];
        assert_eq!(profile_default_colors(&app), expected);
        assert_ne!(proxy_key(&app, &ctx), before, "the glyph invalidates the memoized proxy");
        app.run("paint.setFill", json!({"color": "#00ff00"})).unwrap();
        assert_eq!(profile_default_colors(&app), expected, "the glyph still shows the profile default");
        app.run("paint.default", json!({})).unwrap();
        let (fill, stroke) = current_paints(&app);
        assert_eq!(fill.color(), Some(Color::from_hex("#ff0000").unwrap()));
        assert!(stroke.is_none());
        let stops = json!([{"offset": 0.0, "color": "#ff0000"}, {"offset": 1.0, "color": "#0000ff"}]);
        app.run("paint.setFill", json!({"gradient": {"stops": stops}})).unwrap();
        app.run("paint.setStroke", json!({"color": "#00ff00"})).unwrap();
        app.run("graphicStyle.redefine", json!({"name": vectorcraft_doc::DEFAULT_GRAPHIC_STYLE})).unwrap();
        let green = Some(srgba(&Color::from_hex("#00ff00").unwrap()));
        assert_eq!(profile_default_colors(&app), [standard[0], green], "white stands for a gradient fill beside the style's stroke");
        app.run("paint.setFill", json!({"color": "#00ff00"})).unwrap();
        app.run("paint.setStroke", json!({"gradient": {"stops": stops}})).unwrap();
        app.run("graphicStyle.redefine", json!({"name": vectorcraft_doc::DEFAULT_GRAPHIC_STYLE})).unwrap();
        assert_eq!(profile_default_colors(&app), [green, standard[1]], "black stands for a gradient stroke beside the style's fill");
    }

    /// In a document without a Default Graphic Style the glyph shows the paints that Default Fill and Stroke sets there,
    /// which are the white and black of the document's color mode.
    #[test]
    fn the_default_glyph_shows_what_a_click_sets_in_a_document_without_the_default_style() {
        for mode in ["rgb", "cmyk"] {
            let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.run("file.new", json!({"width": 200, "height": 200, "colorMode": mode})).unwrap();
            Arc::make_mut(&mut app.session.active_mut().unwrap().doc).graphic_styles.clear();
            app.run("paint.default", json!({})).unwrap();
            let (fill, stroke) = current_paints(&app);
            let shown = |paint: &Paint| paint.color().map(|color| srgba(&color::printable_color(mode == "cmyk", color)));
            assert_eq!(profile_default_colors(&app), [shown(&fill), shown(&stroke)], "{mode}");
        }
    }

    /// The Default Fill and Stroke buttons of the Fill/Stroke proxy and of the Color panel draw the fill that a click
    /// sets in front of the stroke it sets, for the white and black defaults and for a redefined Default Graphic Style.
    #[test]
    fn the_default_glyph_draws_the_fill_a_click_sets_over_the_stroke_it_sets() {
        use crate::tests::panel_harness::Panel;

        type Show = fn(&mut VectorcraftApp, &mut Ui);
        let surfaces: [(&str, Show); 2] = [("proxy", proxy), ("Color panel", color::show)];
        for (surface, show) in surfaces {
            for redefined in [None, Some(("#e61a4d", "#1ab34d"))] {
                let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
                app.run("file.new", json!({"width": 200, "height": 200, "colorMode": "rgb"})).unwrap();
                if let Some((fill, stroke)) = redefined {
                    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
                    app.run("paint.setFill", json!({"color": fill})).unwrap();
                    app.run("paint.setStroke", json!({"color": stroke})).unwrap();
                    app.run("graphicStyle.redefine", json!({"name": vectorcraft_doc::DEFAULT_GRAPHIC_STYLE})).unwrap();
                    app.run("select.none", json!({})).unwrap();
                }
                app.run("paint.setFill", json!({"color": "#336699"})).unwrap();
                app.run("paint.setStroke", json!({"color": "#996633"})).unwrap();
                let mut panel = Panel::new(app, show);
                let name = proxy_names(panel.ctx())[3].clone();
                let button = panel.rect(&name);
                let shapes = panel.clipped_shapes();
                panel.click(&name);
                let (fill, stroke) = current_paints(&panel.app());
                let square = |paint: &Paint| {
                    let color = egui::Color32::from(srgba(&paint.color().expect("a solid default")));
                    let square = shapes.iter().find_map(|(clip, shape)| match shape {
                        egui::Shape::Rect(rect) if rect.fill == color && button.contains_rect(rect.rect) => {
                            rect.rect.intersect(*clip).is_positive().then_some(rect.rect)
                        }
                        _ => None,
                    });
                    square.unwrap_or_else(|| panic!("{surface}: the button shows {color:?}"))
                };
                let (front, back) = (square(&fill), square(&stroke));
                assert!(front.min.x < back.min.x && front.min.y < back.min.y, "{surface}, {redefined:?}: {front:?} over {back:?}");
            }
        }
    }

    /// The panel menus' states (the Color and Color Wheel menus) read whether the fill and stroke differ from the
    /// proxies' cache: one walk of the selection for each revision, which the proxies read too.
    #[test]
    fn panel_menu_states_walk_the_mixed_paints_once_per_revision() {
        let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let ctx = crate::testing::ui_context();
        app.adopt_context(&ctx);
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        for x in [10, 60, 110] {
            app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 40, "height": 40})).unwrap();
        }
        app.run("select.all", json!({})).unwrap();
        let walks = || MIXED_PAINT_WALKS.get();
        let start = walks();
        let mut states = CommandStates::new();
        panel_menu_states(&app, &mut states);
        assert_eq!(walks(), start + 1, "the menus walk the selection once");
        panel_menu_states(&app, &mut states);
        assert_eq!(mixed_paints(&app, &ctx), (false, false));
        assert_eq!(walks(), start + 1, "the same revision is not walked again, by the menus or the proxies");
        app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
        panel_menu_states(&app, &mut states);
        assert_eq!(walks(), start + 2, "an edit is walked again");
    }

    /// The proxies, panels and menus read the shown fill and stroke many times a frame; the
    /// selection is walked once while nothing they depend on changes.
    #[test]
    fn proxy_paints_walk_the_selection_once_per_change() {
        let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let ctx = crate::testing::ui_context();
        app.adopt_context(&ctx);
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        for x in [10, 60, 110] {
            app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 40, "height": 40})).unwrap();
        }
        app.run("select.all", json!({})).unwrap();
        let walks = || PROXY_PAINT_WALKS.get();
        let start = walks();
        let first = current_paints(&app);
        for _ in 0..5 {
            assert_eq!(current_paints(&app), first);
            mixed_paints(&app, &ctx);
        }
        assert_eq!(walks(), start + 1, "five panel passes walk the selection once");
        app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
        assert_eq!(current_paints(&app).0.color().map(|c| c.to_hex()), Some("#ff0000".into()), "an edit shows at once");
        assert_eq!(walks(), start + 2, "an edit is walked again");
        app.run("select.none", json!({})).unwrap();
        current_paints(&app);
        app.run("paint.setFill", json!({"color": "#00ff00"})).unwrap();
        assert_eq!(current_paints(&app).0.color().map(|c| c.to_hex()), Some("#00ff00".into()), "a new default shows at once");
    }

    /// With the Gradient tool the proxies show the gradient the tool edits, so they are read again as it is picked and
    /// left, which changes nothing in the document.
    #[test]
    fn proxy_paints_follow_the_gradient_tool() {
        let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let ctx = crate::testing::ui_context();
        app.adopt_context(&ctx);
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        for (x, paint) in [(10, json!({"color": "#ff0000"})), (60, json!({"gradient": {"kind": "linear"}}))] {
            app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 40, "height": 40})).unwrap();
            app.run("paint.setFill", paint).unwrap();
        }
        app.run("select.all", json!({})).unwrap();
        for tool in ["selection", "gradient", "selection"] {
            app.select_tool(tool);
            assert_eq!(app.session.tool_id(), tool);
            assert_eq!(current_paints(&app), app.session.proxy_paints(), "{tool}");
        }
        app.select_tool("gradient");
        let shown = current_paints(&app);
        app.select_tool("selection");
        assert_ne!(current_paints(&app), shown, "the first object's solid fill shows again");
    }

    #[test]
    fn proxy_paints_follow_the_eyedropper_mesh_selection() {
        let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let ctx = crate::testing::ui_context();
        app.adopt_context(&ctx);
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
        let mesh = app.session.active().unwrap().selection.objects[0].0;
        app.run("paint.setFill", json!({"color": "#ff8500"})).unwrap();
        app.run("object.mesh.create", json!({"rows": 2, "cols": 2})).unwrap();
        app.run("object.mesh.setPointColor", json!({"id": mesh, "index": 0, "color": "#0000ff"})).unwrap();
        let whole = current_paints(&app);
        assert_eq!(mixed_paints(&app, &ctx), (false, false));

        let view = vectorcraft_engine::ViewInfo::default();
        app.session.select_tool("eyedropper", view).unwrap();
        app.session.set_tool_option("meshPoints", &json!([{"id": mesh, "index": 0}, {"id": mesh, "index": 1}]));
        assert_eq!(current_paints(&app).0.color().map(|c| c.to_hex()), Some("#0000ff".into()));
        assert_eq!(mixed_paints(&app, &ctx), (true, false));

        app.session.select_tool("selection", view).unwrap();
        assert_eq!(current_paints(&app), whole);
        assert_eq!(mixed_paints(&app, &ctx), (false, false));
    }

    /// Selecting other characters with the Type tool changes no revision, and the proxies and their
    /// "?" mark show the newly selected characters at once.
    #[test]
    fn proxy_paints_follow_the_selected_characters() {
        let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let ctx = crate::testing::ui_context();
        app.adopt_context(&ctx);
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let id = app.run("text.create", json!({"x": 10, "y": 100, "text": "Hello"})).unwrap()["id"].as_u64().unwrap();
        app.run("select.set", json!({"ids": [id]})).unwrap();
        app.run("paint.setFill", json!({"color": "#ffffff"})).unwrap();
        app.session.select_tool("type", Default::default()).unwrap();
        let pick = |app: &mut crate::VectorcraftApp, anchor: usize, caret: usize| {
            app.session.set_tool_option("textSelection", &json!({"editing": id, "anchor": anchor, "caret": caret}));
        };
        pick(&mut app, 2, 5);
        app.run("paint.setFill", json!({"color": "#800080"})).unwrap();
        pick(&mut app, 0, 2);
        let hex = |app: &crate::VectorcraftApp| current_paints(app).0.color().map(|c| c.to_hex());
        assert_eq!(hex(&app), Some("#ffffff".into()));
        assert_eq!(mixed_paints(&app, &ctx), (false, false));
        pick(&mut app, 2, 5);
        assert_eq!(hex(&app), Some("#800080".into()), "the purple characters' fill");
        assert_eq!(mixed_paints(&app, &ctx), (false, false));
        pick(&mut app, 1, 4);
        assert_eq!(mixed_paints(&app, &ctx), (true, false), "white and purple characters");
        pick(&mut app, 3, 3);
        assert_eq!(hex(&app), Some("#ffffff".into()), "a caret returns to the whole object's first color");
        assert_eq!(mixed_paints(&app, &ctx), (true, false), "a caret returns to whole-object comparison");
    }

    #[test]
    fn proxy_events_run_their_commands() {
        let ran = |activated, double, swap, defaults| -> Vec<(&'static str, Value)> { proxy_commands(activated, double, swap, defaults) };
        assert!(ran(None, None, false, false).is_empty(), "a pass with no event runs nothing");
        assert_eq!(ran(Some(Well::Primary), None, false, false), vec![("paint.toggleActive", json!({"fill": true}))]);
        assert_eq!(ran(Some(Well::Secondary), None, false, false), vec![("paint.toggleActive", json!({"fill": false}))]);
        assert_eq!(ran(None, None, true, false), vec![("paint.swap", json!({}))]);
        assert_eq!(ran(None, None, false, true), vec![("paint.default", json!({}))]);
        assert_eq!(ran(None, Some(Well::Secondary), false, false), vec![("ui.colorPicker", json!({"stroke": true}))]);
        assert_eq!(ran(None, Some(Well::Primary), false, false), vec![("ui.colorPicker", json!({"stroke": false}))]);

        let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
        app.run("paint.setFill", json!({"color": "#ff0000"})).unwrap();
        app.run("paint.setStroke", json!({"color": "#0000ff"})).unwrap();
        let green = PanelDrag::paint(Paint::solid(Color::from_hex("#00ff00").unwrap()));
        assert!(takes_drop((false, false), Well::Secondary, &green));
        assert!(!takes_drop((false, true), Well::Secondary, &green), "a mixed well takes no drop");
        assert!(takes_drop((false, true), Well::Primary, &green), "the other well still does");
        drop_paint(&mut app, Well::Secondary, &green);
        let (fill, stroke) = current_paints(&app);
        assert_eq!(stroke.color().map(|c| c.to_hex()), Some("#00ff00".into()), "{}", app.ui.status);
        assert_eq!(fill.color().map(|c| c.to_hex()), Some("#ff0000".into()), "a drop on the stroke leaves the fill");
        drop_paint(&mut app, Well::Primary, &green);
        assert_eq!(current_paints(&app).0.color().map(|c| c.to_hex()), Some("#00ff00".into()));
    }

    /// A swatch row held across File › Revert and dropped on a Fill/Stroke well applies nothing to the restored
    /// drawing; the same drop from the current contents still applies.
    #[test]
    fn a_proxy_drop_of_a_swatch_row_held_across_file_revert_applies_nothing() {
        use crate::panel_drag::SwatchRows;

        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        let name = "Held Swatch";
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
        app.run("swatch.new", json!({"name": name, "color": "#ff0000"})).unwrap();
        let folder = vectorcraft_testkit::TempDir::new("proxy-swatch-drop-revert");
        let path = folder.join("drawing.vectorcraft");
        app.run("file.saveAs", json!({"path": path.to_string_lossy()})).unwrap();
        let drag = |app: &VectorcraftApp| {
            let st = app.session.active().unwrap();
            let paint = st.doc.swatch(name).unwrap().paint.clone();
            let rows = SwatchRows {
                document: st.uid,
                reverts: st.reverts,
                grabbed: name.into(),
                names: vec![name.into()],
                groups: false,
                unlinked_process_color: false,
                held: Default::default(),
            };
            PanelDrag::Paint { paint, params: json!({"swatch": name}), rows: Some(rows), library: None, source: None }
        };
        app.run("swatch.edit", json!({"name": name, "color": "#00ff00"})).unwrap();
        let held = drag(&app);
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        app.run("select.all", json!({})).unwrap();
        let before = current_paints(&app).0;
        let undo = app.session.active().unwrap().history.undo.len();
        drop_paint(&mut app, Well::Primary, &held);
        assert_eq!(current_paints(&app).0, before, "the stale swatch row paints nothing");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo, "the stale drop makes no edit");

        let fresh = drag(&app);
        drop_paint(&mut app, Well::Primary, &fresh);
        assert_eq!(current_paints(&app).0, app.session.active().unwrap().doc.swatch(name).unwrap().paint, "a fresh drag applies");
    }

    /// A pattern dragged from another document's Fill/Stroke proxy onto a well paints with that document's pattern,
    /// added here in the same undo step, not with this document's pattern of the same name.
    #[test]
    fn a_pattern_dropped_on_a_well_from_another_document_brings_its_own_art() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let make = |app: &mut VectorcraftApp, color: &str| {
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
            app.run("paint.setFill", json!({"ids": [id], "color": color})).unwrap();
            app.run("object.pattern.make", json!({"ids": [id], "name": "Checks", "edit": false})).unwrap();
        };
        make(&mut app, "#ff0000");
        let source = app.session.active().map(|st| (st.uid, st.reverts));
        let drag = PanelDrag::paint_from(vectorcraft_doc::pattern::pattern_paint("Checks"), source);
        make(&mut app, "#0000ff");
        app.run("shape.rectangle", json!({"x": 50, "y": 50, "width": 40, "height": 40})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        drop_paint(&mut app, Well::Primary, &drag);
        let st = app.session.active().unwrap();
        let Paint::Pattern { pattern, .. } = current_paints(&app).0 else { panic!("a pattern fill: {}", app.ui.status) };
        let art = &st.doc.pattern(&pattern).unwrap().art[0];
        assert_eq!(art.appearance.fill_paint().color().map(|c| c.to_hex()), Some("#ff0000".into()), "the dragged pattern");
        assert_eq!(st.history.undo.len(), undo + 1, "added and applied in one step");
    }

    #[test]
    fn proxy_drops_keep_the_dragged_process_color_after_switching_documents() {
        use crate::panel_drag::SwatchRows;

        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let name = "Shared Swatch";
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
        app.run("swatch.new", json!({"name": name, "color": "#ff0000"})).unwrap();
        let source = app.session.active().unwrap();
        let paint = source.doc.swatch(name).unwrap().paint.clone();
        let rows = SwatchRows {
            document: source.uid,
            reverts: source.reverts,
            grabbed: name.into(),
            names: vec![name.into()],
            groups: false,
            unlinked_process_color: true,
            held: Default::default(),
        };
        let drag = PanelDrag::Paint { paint: paint.clone(), params: json!({"swatch": name}), rows: Some(rows), library: None, source: None };
        app.run("swatch.edit", json!({"name": name, "color": "#ff8800"})).unwrap();
        drop_paint(&mut app, Well::Primary, &drag);
        assert_eq!(current_paints(&app).0, app.session.active().unwrap().doc.swatch(name).unwrap().paint);

        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
        app.run("swatch.new", json!({"name": name, "color": "#0000ff"})).unwrap();
        let destination = app.session.active().unwrap().doc.swatch(name).unwrap().paint.clone();
        drop_paint(&mut app, Well::Primary, &drag);
        drop_paint(&mut app, Well::Secondary, &drag);
        assert_eq!(current_paints(&app), (paint.clone(), paint));
        assert_eq!(app.session.active().unwrap().doc.swatch(name).unwrap().paint, destination);
    }

    #[test]
    fn a_gradient_swatch_dropped_on_foreign_wells_keeps_its_gradient() {
        use crate::panel_drag::SwatchRows;

        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let name = "Shared Gradient";
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run(
            "swatch.new",
            json!({"name": name, "paint": {"gradient": {
                "kind": "radial", "start": [4, 5], "end": [4, 15], "aspect": 65, "focal": [6, 7], "dither": true,
                "stops": [{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#000000"}]
            }}}),
        )
        .unwrap();
        let st = app.session.active().unwrap();
        let original = st.doc.swatch(name).unwrap().paint.clone();
        let Paint::Gradient(source) = &original else { panic!("expected a radial gradient") };
        let origin = source.geom.unwrap();
        let drag = PanelDrag::Paint {
            paint: original.clone(),
            params: json!({"swatch": name}),
            rows: Some(SwatchRows {
                document: st.uid,
                reverts: st.reverts,
                grabbed: name.into(),
                names: vec![name.into()],
                groups: false,
                unlinked_process_color: false,
                held: Default::default(),
            }),
            library: None,
            source: None,
        };

        for (collision, selected) in [(false, true), (true, true), (true, false)] {
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            let rectangle = json!({"x": 40, "y": 40, "width": 70, "height": 50});
            if collision {
                app.run(
                    "swatch.new",
                    json!({"name": name, "paint": {"gradient": {
                        "stops": [{"offset": 0, "color": "#0000ff"}, {"offset": 1, "color": "#ffffff"}]
                    }}}),
                )
                .unwrap();
            }
            if selected {
                app.run("shape.rectangle", rectangle.clone()).unwrap();
            }
            drop_paint(&mut app, Well::Primary, &drag);
            drop_paint(&mut app, Well::Secondary, &drag);
            if !selected {
                app.run("shape.rectangle", rectangle).unwrap();
            }
            let (fill, stroke) = current_paints(&app);
            for (paint, dither) in [(fill, true), (stroke, false)] {
                let Paint::Gradient(g) = paint else { panic!("expected the dragged gradient") };
                let fit = g.geom.unwrap();
                assert_eq!(g.swatch, None);
                assert_eq!(g.gradient.kind, vectorcraft_color::GradientKind::Radial);
                assert_eq!(g.gradient.stops[0].color, Color::from_hex("#ff0000").unwrap());
                assert_eq!(g.gradient.dither, dither);
                assert!((fit.aspect - origin.aspect).abs() < 1e-9);
                assert!((fit.angle_deg() - origin.angle_deg()).abs() < 1e-9);
                let source_focal = origin.unit_frame().unwrap().inverse() * origin.focal.unwrap();
                let target_focal = fit.unit_frame().unwrap().inverse() * fit.focal.unwrap();
                assert!(source_focal.distance(target_focal) < 1e-9);
                assert_ne!(fit.start, origin.start);
            }
        }
    }

    #[test]
    fn proxy_linked_swatches_stay_in_their_source_drawing() {
        use crate::panel_drag::SwatchRows;

        let name = "Shared Swatch";
        for spot in [false, true] {
            for (different_drawing, collision) in [(false, false), (true, false), (true, true)] {
                let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
                app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
                app.run("swatch.new", json!({"name": name, "color": "#ff0000", "global": true, "spot": spot})).unwrap();
                let source = app.session.active().unwrap();
                let paint = source.doc.swatch(name).unwrap().paint.clone();
                let rows = SwatchRows {
                    document: source.uid,
                    reverts: source.reverts,
                    grabbed: name.into(),
                    names: vec![name.into()],
                    groups: false,
                    unlinked_process_color: false,
                    held: Default::default(),
                };
                let drag = PanelDrag::Paint { paint, params: json!({"swatch": name}), rows: Some(rows), library: None, source: None };
                if different_drawing {
                    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
                }
                if collision {
                    app.run("swatch.new", json!({"name": name, "color": "#0000ff", "global": true})).unwrap();
                }
                app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
                app.run("paint.setFill", json!({"color": "#00ff00"})).unwrap();
                app.run("paint.setStroke", json!({"color": "#ffff00"})).unwrap();

                let initial = current_paints(&app);
                let target = app.session.active().unwrap();
                let palette = target.doc.swatch(name).map(|swatch| swatch.paint.clone());
                let initial_undo = target.history.undo.len();
                drop_paint(&mut app, Well::Primary, &drag);
                drop_paint(&mut app, Well::Secondary, &drag);
                let target = app.session.active().unwrap();
                assert_eq!(target.doc.swatch(name).map(|swatch| swatch.paint.clone()), palette);
                if different_drawing {
                    assert_eq!(current_paints(&app), initial, "spot={spot}, collision={collision}");
                    assert_eq!(target.history.undo.len(), initial_undo);
                    assert_eq!(app.ui.status, tl!("A linked color swatch can only be applied in its own document."));
                } else {
                    let linked = target.doc.tint_paint(name, 1.0).unwrap();
                    assert_eq!(current_paints(&app), (linked.clone(), linked));
                }
            }
        }
    }

    #[test]
    fn paint_params_roundtrip_shapes() {
        assert_eq!(paint_params(&Paint::None), json!({"none": true}));
        let p = paint_params(&Paint::solid(Color::cmyk(0.1, 0.2, 0.3, 0.4)));
        assert!((p["color"]["k"].as_f64().unwrap() - 0.4).abs() < 1e-6);
        let g = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(Default::default())));
        let p = paint_params(&g);
        assert_eq!(p["gradient"]["kind"], "linear");
        assert_eq!(p["gradient"]["stops"].as_array().unwrap().len(), 2);
        // A shape kept without a vector is stored with a vector and its focal point, and applied as fractions.
        let mut oval = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::new(vectorcraft_color::GradientKind::Radial, vec![]));
        oval.pin(vectorcraft_doc::GraphicStyle::UNIT_BOX);
        if let Some(geom) = &mut oval.geom {
            geom.aspect = 0.5;
            geom.set_focal(Some(craft_geom::Point::new(0.6, 0.5)));
        }
        let shape = oval.own_shape();
        let fitted = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint { geom: None, shape, ..oval }));
        let stored = stored_paint_params(&fitted)["gradient"].clone();
        assert_eq!(stored["aspect"], json!(50.0));
        assert!((stored["focal"][0].as_f64().unwrap() - 0.6).abs() < 1e-9, "{stored}");
        let applied = swatch_paint_params(&fitted)["gradient"].clone();
        assert_eq!((applied.get("start"), applied.get("focal")), (None, None));
        assert!((applied["focalOffset"][0].as_f64().unwrap() - 0.2).abs() < 1e-9, "{applied}");
        assert_eq!(paint_params(&vectorcraft_doc::pattern::pattern_paint("Dots")), json!({"pattern": "Dots"}));
        assert_eq!(p["gradient"]["stops"][0]["midpoint"], json!(0.5));
        let tint = Paint::Solid { color: Color::gray(0.5), swatch: Some("Ink".into()), tint: 0.5 };
        assert_eq!(paint_params(&tint), json!({"swatch": "Ink", "tint": 50.0}), "a tint keeps its percentage");
    }
}
#[cfg(test)]
mod tests_access_names;
#[cfg(test)]
mod tests_appearance;
#[cfg(test)]
mod tests_asset_export;
#[cfg(test)]
mod tests_blend;
#[cfg(test)]
mod tests_brush_libraries;
#[cfg(test)]
mod tests_color_wheel;
#[cfg(test)]
mod tests_color_wheel_box;
#[cfg(test)]
mod tests_color_wheel_contrast;
#[cfg(test)]
mod tests_color_wheel_contrast_lines;
#[cfg(test)]
mod tests_color_wheel_copy;
#[cfg(test)]
mod tests_color_wheel_gamut;
#[cfg(test)]
mod tests_color_wheel_harmony;
#[cfg(test)]
mod tests_color_wheel_hex;
#[cfg(test)]
mod tests_color_wheel_opacity;
#[cfg(test)]
mod tests_color_wheel_vision;
#[cfg(test)]
mod tests_css_properties;
#[cfg(test)]
mod tests_effectedit;
#[cfg(test)]
mod tests_links;
#[cfg(test)]
mod tests_menu_names;
#[cfg(test)]
mod tests_picture_key;
#[cfg(test)]
mod tests_plugin_panel;
#[cfg(test)]
mod tests_removed_scrubs;
#[cfg(test)]
mod tests_script_console;
#[cfg(test)]
mod tests_stroke;
#[cfg(test)]
mod tests_strokedepth;
#[cfg(test)]
mod tests_strokeux;
#[cfg(test)]
mod tests_style_libraries;
#[cfg(test)]
mod tests_symbol_libraries;
#[cfg(test)]
mod tests_units;
