//! Gradient panel: the gradient thumbnail (drag it onto art or the Swatches panel; its menu lists
//! the document's gradient swatches and Save to Swatches), type buttons, the Fill/Stroke proxy,
//! angle and aspect ratio fields with preset menus, Reverse, the gradient slider and the selected
//! stop's fields.
//!
//! The slider is the framework's gradient editor: click below the ramp to add a stop, drag a stop
//! to move it (Alt drags a copy; Alt-dropping it on another stop swaps their colours), drag it off
//! to remove it, double-click it for the stop popover, and drag a diamond to move a midpoint (a
//! selected diamond's midpoint shows in Location). Dropping a colour swatch on the ramp adds a
//! stop of that colour, or recolours the stop it lands on; a global or spot colour (or a tint of
//! one) stays linked, so editing the swatch recolours the stop. The thumbnail menu marks the
//! gradient swatch the gradient was applied from. Hide Options leaves the thumbnail, the proxy
//! and the slider. Cmd/Ctrl-click on the thumbnail (the Gradient Fill box) or on the Tools
//! panel's Gradient button resets the active proxy's gradient to the linear White, Black gradient.
//!
//! With the Stroke proxy in front, the Stroke buttons lay a linear or radial gradient within the
//! stroke (placed on the page like a fill's), along it or across it (angle and aspect ratio then
//! don't apply).
//!
//! A freeform gradient shows its section instead of the angle, aspect and slider: the Draw
//! toggle (Points or Lines: how the Gradient tool adds points) and the selected point's colour
//! (click: its popover, as a stop's), opacity and spread, with Delete Point.
//!
//! The Presets menu lists ready-made gradients by theme (the built-in gradient libraries), then
//! the gradients saved with the panel menu's Save Gradient Preset…; choosing one applies it to the
//! gradient behind the active proxy, keeping its placement (`gradient.presets.*`). Hide Presets in
//! the panel menu leaves the row out.

use std::cell::RefCell;
use std::sync::{Arc, Weak};

use craft::behavior::{CancelReason, ColumnWidth, EditEvent, EditEvents, GestureId, IconId, Mixed};
use craft::color_ui::gradient::stops::AltDrop;
use craft::color_ui::ui::DropperButton;
use craft::color_ui::ui::gradient::{ColorStop, GradientEditor, GradientStops, StopDrop, StopRef, StopRow, StopRows, StopRules};
use craft::theme::Srgba;
use craft::theme::variant::Tone;
use craft::ui::buttons::{Button, IconButton};
use craft::ui::choice::{Checkbox, Radio, RadioGroup, Segmented, Swatch};
use craft::ui::contract::{Bind, Entry, MemoProps, Politeness, Props as _, Show as _, ShowContainer as _, Sizing, Trigger, announce};
use craft::ui::display::{Divider, Icon, Shade, Text};
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout::CellAlign;
use craft::ui::layout_components::{Grid, Row, Stack};
use craft::ui::list::ThumbAspect;
use craft::ui::menu::{Menu, MenuItem, PanelRow};
use craft::ui::notices::Notice;
use craft::ui::patterns::presets::{PresetPicker, PresetRow, PresetRowMenu};
use craft::ui::pickers::Select;
use craft::ui::primitives::IconSpec;
use craft::ui::runtime::access::PopupKind;
use craft::ui::runtime::commands::{CommandRef, CommandState, CommandStates};
use craft::ui::runtime::env::UnitKind;
use craft::ui::text::{NumberField, NumberPick};
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_color::gradient::{MAX_REPEATS, MIDPOINT_RANGE, MIN_STOPS, add_stop, insert_stop, move_stop, remove_stop};
use vectorcraft_color::{
    Color, ContourCorners, ContourDirection, ContourGradient, Freeform, FreeformMode, Gradient, GradientKind, GradientMethod, GradientPaint,
    GradientSpread, GradientStop, MidpointCurve, Paint,
};
use vectorcraft_doc::inks::SpotInks;
use vectorcraft_doc::{Document, Selection, StrokeGradientMode};
use vectorcraft_engine::{GradientEditPaints, GradientSelections, StopOwner};
use vectorcraft_tools::params::stops_json;

// PLAN: assumed hub-w2's `panels::{proxy(app, ui), part_hidden(app, key), set_part_hidden(app, key, on), live_run, Live}` (co.A2, op.A5).
use super::color::{indicator_color, indicator_gradient};
use super::rename_key::fixed_presets;
use super::{Live, active_paint, live_run, option_rows, part_hidden, set_part_hidden};
use crate::VectorcraftApp;
// PLAN: assumed color-w18's `dialogs::gradient_stop::{open_at(app, index, at: Anchor), Anchor::Opener(Rect)}` (co.A5).
use crate::dialogs::gradient_stop::{self, Anchor};
use crate::edits::{EditPath, apply_edits, apply_event, apply_number};
// PLAN: assumed widgets-w13's `paint_preview::{paint_face(&GradientPaint) -> FacePaint, paint_rect(&ContentPainterCx, Rect, &Paint)}` (wg.S6).
use crate::paint_preview::{paint_face, printable_rect_face};
// PLAN: assumed widgets-w13's `panel_drag::PanelDrag` with `Paint { params, .. }` and `color(&self) -> Option<Color>` (wg.S7).
use crate::panel_drag::PanelDrag;

mod ramp_edits;

/// The Angle field's preset menu, degrees.
const ANGLE_PRESETS: [f64; 9] = [-180.0, -135.0, -90.0, -45.0, 0.0, 45.0, 90.0, 135.0, 180.0];
/// The header's columns: the thumbnail with its swatch menu, and the type buttons with Edit Gradient, each as wide
/// as its content.
const BESIDE: [ColumnWidth; 2] = [ColumnWidth::Content, ColumnWidth::Content];
/// The Aspect Ratio field's preset menu, percent.
const ASPECT_PRESETS: [f64; 9] = [10.0, 25.0, 50.0, 75.0, 100.0, 150.0, 200.0, 300.0, 400.0];
// PLAN: the sheet drops `HIDE_OPTIONS` and `HIDE_PRESETS`, but each key is read by `show`, `menu_states` and `run`; kept as the op.A5 hide-store keys.
/// The hide-store key of Show/Hide Options (`panels::part_hidden`), shared with the panel's display sizes.
const HIDE_OPTIONS: &str = "gradient-hide-options";
/// The hide-store key of Show/Hide Presets.
const HIDE_PRESETS: &str = "gradient-hide-presets";

/// The panel menu's command ids (`ui.gradient.<row>`), which [`menu_rows`], [`menu_states`] and
/// [`run`] share.
const MENU_OPTIONS: &str = "ui.gradient.toggleOptions";
const MENU_ADD_TO_SWATCHES: &str = "ui.gradient.addToSwatches";
const MENU_REVERSE: &str = "ui.gradient.reverse";
const MENU_RESET: &str = "ui.gradient.resetWhiteBlack";
const MENU_PRESETS: &str = "ui.gradient.togglePresets";
const MENU_SAVE_PRESET: &str = "ui.gradient.savePreset";
const MENU_DELETE_PRESET: &str = "ui.gradient.deletePreset";

// PLAN: assumed hub-w1's `UiState::gradient_panel: panels::gradient::GradientUi` (`#[serde(skip)]`, co.A11).
/// The panel's view state that lives only while the app runs (`app.ui.gradient_panel`).
#[derive(Clone, Debug, Default)]
pub struct GradientUi {
    /// The stops of the gradient the slider's open gesture began from, from its `Begin` until its
    /// `Commit` or `Cancel`. Every preview restarts from the interaction's snapshot and
    /// `paint.editGradient` sorts the stops, so the gradient shown mid-gesture is the last preview
    /// re-sorted: the editor's tags name stops of this one.
    pub(crate) begun: Option<Vec<GradientStop>>,
    /// The editor's stops the open gesture last previewed, tagged against `begun`. The slider gives
    /// them back to the editor while the gradient still shows that preview: stops tagged afresh
    /// from the previewed gradient differ from them after an Alt copy (two stops with one tag), and
    /// the editor would take the difference for a change by the app and cancel the gesture.
    pub(crate) previewed: Option<GradientStops>,
    /// The ramp gesture's pending selection and whether removal committed its preview.
    pub(crate) ramp: Option<RampGesture>,
    /// The Location field's open gesture on the selected stop (a scrub or steps), from its `Begin` until its
    /// `Commit` or `Cancel`, or until the end of another edit's preview it joined. When its recorded interaction is
    /// no longer open, the record stays retired to discard the gesture's remaining events.
    pub(crate) location_scrub: Option<LocationScrub>,
    /// The Location gesture on a midpoint, whose late events must not edit a newly selected marker.
    midpoint_location: Option<MidpointLocation>,
    /// The stop the open preview's last step moves, which the next move of it replaces, and that preview.
    moved: Option<(MovedStop, PreviewCommand)>,
    /// A Location gesture's stop was lost and the selection cleared outside a panel pass; the next pass announces it.
    pub(crate) location_lost: bool,
    /// View synchronization restored a stop; the next panel pass announces it once.
    pub(crate) location_restored: bool,
    /// A Location gesture's stop was lost in another edit's preview it joined and the selection was cleared: the stop
    /// selected when it began, selected again if that preview is canceled or undone.
    pub(crate) location_restore: Option<LocationRestore>,
}

/// The ramp's open gesture, from its `Begin` until its `Commit`, `Cancel` or removal.
#[derive(Clone, Debug)]
pub(crate) struct RampGesture {
    /// The gesture's id.
    pub(crate) id: GestureId,
    /// The gradient the gesture began on ([`vectorcraft_engine::Session::gradient_owner`]).
    owner: StopOwner,
    /// The stop or midpoint the ramp shows selected, which lands when the gesture's preview commits.
    selected: Option<StopRef>,
    /// The session's selected-stop write count when the ramp began.
    stop_writes: u64,
    /// The selected stop and its gradient when the ramp began.
    stop_mark: Option<(usize, StopOwner)>,
    /// The session's selected-midpoint write count when the ramp began.
    midpoint_writes: u64,
    /// The selected midpoint and its gradient when the ramp began.
    mid_mark: Option<(usize, StopOwner)>,
    /// Stop and midpoint selection commands on the gesture's gradient.
    selection_watch: GradientSelections,
    /// The watched selection count when the ramp began.
    selections: u64,
    /// The gradient's stops after the ramp's last preview.
    stops: Vec<GradientStop>,
    /// The interaction open when the gesture began and its preview, which a move of the dragged stop runs after while
    /// that interaction stays open.
    joined: Option<((u64, u64), PreviewCommand)>,
    /// Whether the gesture was removed after its preview was committed, by [`crate::edits::end_removed`] or by another
    /// edit before it.
    pub(crate) committed_on_removal: bool,
}

/// Finds the ramp's last preview marker in the current stops. A midpoint is found only while the lists are the same.
/// When the lists differ, a color stop must be the only one equal to it in both lists.
fn kept_ramp_selection(app: &VectorcraftApp, ramp: &RampGesture) -> Option<StopRef> {
    let stops = current(app)?.gradient.stops;
    match ramp.selected {
        Some(_) if stops == ramp.stops => ramp.selected,
        Some(StopRef::Color(i)) => ramp
            .stops
            .get(i)
            .filter(|stop| unique_stop_at(stop, &ramp.stops).is_some())
            .and_then(|stop| unique_stop_at(stop, &stops))
            .map(StopRef::Color),
        _ => None,
    }
}

/// Clears a removed ramp gesture and settles its selection when its preview was committed and its owner is active.
pub(crate) fn end_removed_ramp(app: &mut VectorcraftApp, removed: &[GestureId]) {
    if app.ui.gradient_panel.ramp.as_ref().is_some_and(|ramp| removed.contains(&ramp.id))
        && let Some(ramp) = app.ui.gradient_panel.ramp.take()
    {
        app.ui.gradient_panel.begun = None;
        app.ui.gradient_panel.previewed = None;
        if ramp.committed_on_removal {
            let selected = kept_ramp_selection(app, &ramp);
            if ramp_selection_unchanged(app, &ramp, selected) {
                select_ramp_stop(app, selected);
            }
        }
    }
}

/// A pending ramp selection can replace only the unchanged selection it began with on the same gradient.
fn ramp_selection_unchanged(app: &VectorcraftApp, ramp: &RampGesture, selected: Option<StopRef>) -> bool {
    app.session.gradient_owner() == ramp.owner
        && ramp.selection_watch.count() == ramp.selections
        && match selected {
            Some(StopRef::Color(_)) => {
                let mark = app.session.selected_midpoint_mark();
                app.session.gradient_stop_writes() == ramp.stop_writes
                    && app.session.selected_stop_mark() == ramp.stop_mark
                    && (mark == ramp.mid_mark
                        || (mark.is_none_or(|(_, owner)| owner != ramp.owner) && ramp.mid_mark.is_none_or(|(_, owner)| owner != ramp.owner)))
            }
            Some(StopRef::Midpoint(..)) => {
                let mark = app.session.selected_stop_mark();
                app.session.gradient_midpoint_writes() == ramp.midpoint_writes
                    && app.session.selected_midpoint_mark() == ramp.mid_mark
                    && (mark == ramp.stop_mark
                        || (mark.is_none_or(|(_, owner)| owner != ramp.owner) && ramp.stop_mark.is_none_or(|(_, owner)| owner != ramp.owner)))
            }
            _ => true,
        }
}

/// Selects the stop or midpoint `selected` names, as the ramp shows it; `None` leaves the selection unchanged.
fn select_ramp_stop(app: &mut VectorcraftApp, selected: Option<StopRef>) {
    if let Some(location) = app.ui.gradient_panel.midpoint_location.as_ref()
        && match selected {
            Some(StopRef::Color(_)) => true,
            Some(StopRef::Midpoint(_, i)) => i != location.index && midpoint_selectable(app),
            _ => false,
        }
    {
        settle_midpoint_location(app);
    }
    match selected {
        // The diamonds are hidden while `gradient.selectMidpoint` would refuse, and a gesture begun on a diamond
        // before then selects nothing.
        Some(StopRef::Midpoint(_, m)) if midpoint_selectable(app) => {
            select_midpoint(app, Some(m));
        }
        Some(StopRef::Color(i)) if app.session.selected_stop() != Some(i) || app.session.selected_gradient_midpoint().is_some() => {
            select_stop(app, Some(i));
        }
        _ => {}
    }
}

/// The midpoint Location field's gesture target and the interaction receiving its updates, if any.
#[derive(Clone, Debug)]
struct MidpointLocation {
    id: GestureId,
    owner: StopOwner,
    index: usize,
    selection_watch: GradientSelections,
    interaction: Option<(u64, u64)>,
    preview: u64,
}

fn open_interaction(app: &VectorcraftApp) -> Option<(u64, u64)> {
    let state = app.session.active()?;
    Some((state.uid, state.interaction.as_ref()?.id))
}

/// Keep the last typed value before changing markers, but only end the preview this field opened
/// and still owns. Even a gesture that joined another preview must discard its remaining values.
fn settle_midpoint_location(app: &mut VectorcraftApp) {
    if let Some(location) = app.ui.gradient_panel.midpoint_location.take() {
        crate::edits::settle_open_preview(app, location.id);
        app.settled_previews.insert(location.id);
    }
}

/// The selection a Location gesture cleared in a joined preview, and the preview whose rollback restores it.
#[derive(Clone, Debug)]
pub(crate) struct LocationRestore {
    owner: StopOwner,
    from: usize,
    /// The stop at `from` when the gesture began; another stop at that index is not selected.
    stop: GradientStop,
    interaction: LocationInteraction,
}

/// A Location gesture on a stop. The stop stays selected by its index when the gesture began, while every value the
/// gesture gives moves the stop at `at`, so the stop passes its neighbors as a typed location does and the neighbors
/// keep their locations. The recorded index identifies the stop only while the whole stop list is unchanged;
/// a changed list must contain exactly one stop equal to the recorded stop. A retired gesture only tracks
/// its identity so its remaining events can be discarded.
#[derive(Clone, Debug)]
pub(crate) struct LocationScrub {
    /// The gesture whose values move the stop at `at`, as do outside values while its preview is live.
    id: GestureId,
    /// Whether the gesture's remaining events must be discarded because its interaction ended or its stop was lost.
    retired: bool,
    /// The gradient the gesture began on ([`vectorcraft_engine::Session::gradient_owner`]).
    owner: StopOwner,
    /// The interaction the gesture's preview runs in, recorded after its first write; `None` until then.
    interaction: Option<LocationInteraction>,
    /// Whether the gesture opened the interaction that received its first write.
    opened: bool,
    /// The selected stop's index when the gesture began, the selected stop until the gesture ends.
    from: usize,
    /// The selected stop when the first Location gesture in the same preview began, which a canceled joined preview
    /// selects again; `None` when that index was past the end of the stops.
    origin: Option<GradientStop>,
    /// The moved stop's index when the gesture began. It differs from `from` when the gesture began inside a preview
    /// an earlier gesture joined, where the field shows that gesture's moved stop.
    start: usize,
    /// The stop's index in the stops the gesture shows now.
    at: usize,
    /// The stop stored at `at` after the gesture's last write, or when it began.
    stop: GradientStop,
    /// The whole stop list when the gesture began.
    began: Vec<GradientStop>,
    /// The whole stop list after the gesture's last write, or when it began.
    stops: Vec<GradientStop>,
    /// The earlier gesture's `start` and `began` when this gesture took over its interaction, used to settle the
    /// selection until this gesture writes.
    inherited: Option<(usize, Vec<GradientStop>)>,
    /// The earlier gesture's preview record to take over on the first preview write in the inherited interaction.
    previous_preview: Option<GestureId>,
}

/// The preview's document revision, starting and written documents, and selection snapshot unique to its interaction.
#[derive(Clone, Debug)]
struct LocationInteraction {
    document: (u64, u64),
    selection: Weak<Selection>,
    started: Weak<Document>,
    wrote: Weak<Document>,
}

/// Whether the active document's interaction is the one the Location gesture's preview runs in.
fn owns_location_interaction(s: &LocationScrub, app: &VectorcraftApp) -> bool {
    s.interaction.as_ref().is_some_and(|owner| is_open_interaction(owner, app))
}

/// Whether the active document's interaction is `owner`.
fn is_open_interaction(owner: &LocationInteraction, app: &VectorcraftApp) -> bool {
    app.session.active().is_some_and(|state| {
        (state.uid, state.reverts) == owner.document
            && state.interaction.as_ref().is_some_and(|interaction| owner.selection.as_ptr() == Arc::as_ptr(&interaction.selection))
    })
}

/// Whether ending the tracked Location gesture may select its moved stop: it is not retired, and it has written no
/// preview yet or its preview is still the open interaction.
fn location_scrub_may_select(app: &VectorcraftApp) -> bool {
    app.ui.gradient_panel.location_scrub.as_ref().is_some_and(|s| !s.retired && (s.interaction.is_none() || owns_location_interaction(s, app)))
}

/// Whether removing the Location gesture `s` commits its preview: the gesture opened it, it is still the open
/// interaction, and no other preview or tool drag wrote to it after the gesture's last write.
fn removed_location_may_commit(s: &LocationScrub, app: &VectorcraftApp) -> bool {
    s.opened && owns_location_interaction(s, app) && crate::edits::removed_preview_may_commit(app, s.id)
}

/// The Location field's tracked gesture.
pub(crate) fn location_gesture(app: &VectorcraftApp) -> Option<GestureId> {
    app.ui.gradient_panel.location_scrub.as_ref().map(|s| s.id)
}

/// Whether a replacement Location gesture is inheriting the previous gesture's preview record.
pub(crate) fn inherits_location_preview(app: &VectorcraftApp, id: GestureId, previous: GestureId) -> bool {
    app.ui.gradient_panel.location_scrub.as_ref().is_some_and(|s| s.id == id && s.previous_preview == Some(previous))
}

/// Selects the moved stop, or clears the selection if it cannot be identified, and drops the Location gesture's
/// tracking when its gesture is among `removed`. When its recorded interaction is no longer open, only a uniquely
/// identified moved stop replaces its starting selection. A retired gesture leaves selection unchanged. A preview the
/// gesture opened is committed while [`removed_location_may_commit`] holds. A gesture that joined another
/// edit's preview still open keeps its tracking and the selection while its moved stop is found, and so does a gesture
/// whose preview another edit or a tool drag wrote to after the gesture's last write.
pub(crate) fn end_removed_location_scrub(app: &mut VectorcraftApp, removed: &[GestureId]) {
    if app.ui.gradient_panel.midpoint_location.as_ref().is_some_and(|location| removed.contains(&location.id)) {
        // The generic removed-preview path commits only a preview still owned by this gesture.
        app.ui.gradient_panel.midpoint_location = None;
    }
    retire_selected_location_scrub(app);
    // When another edit continued the inherited preview, the replacement leaves it to that edit.
    if app.ui.gradient_panel.location_scrub.as_ref().is_some_and(|s| {
        s.opened
            && owns_location_interaction(s, app)
            && s.previous_preview.is_some_and(|id| removed.contains(&id) && !crate::edits::removed_preview_may_commit(app, id))
    }) && let Some(s) = app.ui.gradient_panel.location_scrub.as_mut()
    {
        s.opened = false;
        s.previous_preview = None;
    }
    // A replacement that has not written still tracks the opener's preview record.
    if app.ui.gradient_panel.location_scrub.as_ref().is_some_and(|s| {
        s.opened
            && owns_location_interaction(s, app)
            && s.previous_preview.is_some_and(|id| removed.contains(&id) && crate::edits::removed_preview_may_commit(app, id))
    }) {
        let may_select = location_scrub_may_select(app);
        if let Err(e) = app.session.commit_interaction() {
            app.status(e.to_string());
        }
        app.sync_views();
        if may_select {
            select_location_scrub_stop(app);
        }
        let stops = current(app).map(|g| g.gradient.stops).unwrap_or_default();
        let at = app.session.selected_stop().filter(|i| may_select && *i < stops.len());
        if let Some(s) = app.ui.gradient_panel.location_scrub.as_mut() {
            if let Some(at) = at {
                s.interaction = None;
                s.opened = false;
                s.from = at;
                s.origin = Some(stops[at].clone());
                s.start = at;
                s.at = at;
                s.stop = stops[at].clone();
                s.began = stops.clone();
                s.stops = stops;
                s.inherited = None;
                s.previous_preview = None;
            } else {
                s.retired = true;
            }
        }
    }
    if app.ui.gradient_panel.location_scrub.as_ref().is_some_and(|s| removed.contains(&s.id)) {
        // A preview the gesture opened that another edit or a tool drag wrote to later stays open for that edit, as a
        // joined preview does.
        let continued = app
            .ui
            .gradient_panel
            .location_scrub
            .as_ref()
            .is_some_and(|s| s.opened && owns_location_interaction(s, app) && !removed_location_may_commit(s, app));
        if continued && let Some(s) = app.ui.gradient_panel.location_scrub.as_mut() {
            s.opened = false;
        }
        // A gesture that joined another edit's preview still open keeps its tracking and the selection while its moved
        // stop is found, so the selection follows that preview's commit or cancel; a lost stop clears the selection.
        let joined =
            location_scrub_may_select(app) && app.ui.gradient_panel.location_scrub.as_ref().is_some_and(|s| s.interaction.is_some() && !s.opened);
        if joined && let Some(s) = scrub_of(app) {
            if current(app).is_some_and(|g| scrub_at(s, &g.gradient.stops).is_some()) {
                return;
            }
            clear_joined_location_stop(app);
        } else if location_scrub_may_select(app) {
            if app.ui.gradient_panel.location_scrub.as_ref().is_some_and(|s| removed_location_may_commit(s, app)) {
                if let Err(e) = app.session.commit_interaction() {
                    app.status(e.to_string());
                }
                app.sync_views();
            }
            select_location_scrub_stop(app);
        } else if app.ui.gradient_panel.location_scrub.as_ref().is_some_and(|s| s.retired && removed_location_may_commit(s, app))
            && !app.session.previews_stop()
        {
            if let Err(e) = app.session.commit_interaction() {
                app.status(e.to_string());
            }
            app.sync_views();
        } else {
            let stops = current(app).map(|g| g.gradient.stops).unwrap_or_default();
            settle_lost_location_scrub(app, &stops);
        }
        app.ui.gradient_panel.location_scrub = None;
    }
}

/// Selects the tracked Location gesture's moved stop in the gradient currently shown, or clears the selection
/// if the stop cannot be uniquely identified. Leaves the selection unchanged when no gesture tracks the current owner.
fn select_location_scrub_stop(app: &mut VectorcraftApp) {
    let Some(s) = scrub_of(app) else { return };
    let at = current(app).and_then(|g| scrub_at(s, &g.gradient.stops));
    if app.session.selected_stop() != at {
        select_stop(app, at);
    }
}

/// Selects the uniquely identified moved stop when a non-retired Location gesture's recorded interaction is no longer
/// open and its starting stop is still selected on the same owner. A missing or ambiguous stop in a kept preview
/// clears the selection. An undone or canceled preview leaves selection unchanged, as do restored starting stops unless
/// the gesture began on another stop than the selected one, which is then selected when it is unique.
/// [`rolled_back`] tells a canceled or undone preview.
/// Returns true when the selection was cleared.
fn settle_lost_location_scrub(app: &mut VectorcraftApp, stops: &[GradientStop]) -> bool {
    let Some(s) = scrub_of(app).filter(|s| s.interaction.is_some() && !owns_location_interaction(s, app)) else { return false };
    let s = s.clone();
    if let Some(tracked) = app.ui.gradient_panel.location_scrub.as_mut() {
        tracked.retired = true;
    }
    settle_ended_location_stop(app, stops, &s)
}

/// Settle a captured gesture after retiring its tracking, so selection commands cannot settle it recursively.
fn settle_ended_location_stop(app: &mut VectorcraftApp, stops: &[GradientStop], s: &LocationScrub) -> bool {
    let Some(interaction) = &s.interaction else { return false };
    if app.session.active().is_none() {
        return false;
    }
    if rolled_back(interaction, app) {
        // A canceled preview of the tool's paints is not tied to a document, so a later edit may have changed the
        // restored stops. A selected stop that differs from the one at its index when the canceled interaction began
        // clears the selection.
        let paints_only = interaction.started.as_ptr() == interaction.wrote.as_ptr();
        let restored = app.session.active().and_then(|state| state.canceled_paints(&interaction.selection)).is_some_and(|(fill, stroke)| {
            matches!(if app.session.fill_active { fill } else { stroke }, Paint::Gradient(g) if g.gradient.stops.get(s.from) == stops.get(s.from))
        });
        if !paints_only || restored {
            return false;
        }
        select_stop(app, None);
        let lost = app.session.selected_stop().is_none();
        app.ui.gradient_panel.location_lost |= lost;
        return lost;
    }
    let at = scrub_at(s, stops);
    // Restored starting stops, or the unchanged starting stop back at its starting index, mean the move was rolled
    // back before a later edit. A gesture begun on another index than the selected one selects the restored stop, or
    // clears the selection when the starting or the changed list holds that stop more than once.
    // Any other missing stop clears the selection rather than leave another stop selected.
    // A gesture that has not written yet settles with the starting state it took over from the earlier gesture.
    let (start, began) = s.inherited.as_ref().map_or((s.start, s.began.as_slice()), |(start, began)| (*start, began.as_slice()));
    if stops == began || (at.is_none() && stops.get(start) == began.get(start)) {
        if start == s.from {
            return false;
        }
        let once = |list: &[GradientStop]| list.iter().filter(|stop| Some(*stop) == began.get(start)).count() == 1;
        let unique = stops == began || (once(began) && once(stops));
        let pick = unique.then_some(start);
        select_stop(app, pick);
        let lost = pick.is_none() && app.session.selected_stop().is_none();
        app.ui.gradient_panel.location_lost |= lost;
        return lost;
    }
    select_stop(app, at);
    let lost = at.is_none() && app.session.selected_stop().is_none();
    app.ui.gradient_panel.location_lost |= lost;
    lost
}

/// Whether the ended `interaction` was canceled or undone. When the gesture's write replaced the document, a preview
/// is canceled when the document, or the start of the interaction open now, is the one the interaction started from.
/// When the write left the document in place (a preview of the tool's paints), the preview is canceled when its
/// interaction is among those the document canceled. Only a replaced document can be undone.
fn rolled_back(interaction: &LocationInteraction, app: &VectorcraftApp) -> bool {
    let Some(state) = app.session.active() else { return false };
    let replaced_document = interaction.started.as_ptr() != interaction.wrote.as_ptr();
    let canceled = if replaced_document {
        interaction.started.as_ptr() == Arc::as_ptr(&state.doc)
            || state.interaction.as_ref().is_some_and(|open| interaction.started.as_ptr() == Arc::as_ptr(&open.doc))
    } else {
        state.was_canceled(&interaction.selection)
    };
    let undone = replaced_document && state.history.redo.iter().any(|entry| interaction.wrote.as_ptr() == Arc::as_ptr(&entry.doc));
    canceled || undone
}

/// Clears the selection when a Location gesture's stop is lost in another edit's preview it joined, which stays open.
/// The next panel pass reports the loss, and the stop the gesture began on is selected again if that preview is
/// canceled or undone.
fn clear_joined_location_stop(app: &mut VectorcraftApp) {
    let restore = scrub_of(app)
        .and_then(|s| Some(LocationRestore { owner: s.owner, from: s.from, stop: s.origin.clone()?, interaction: s.interaction.clone()? }));
    select_stop(app, None);
    if app.session.selected_stop().is_none() {
        app.ui.gradient_panel.location_lost = true;
        if restore.is_some() {
            app.ui.gradient_panel.location_restore = restore;
        }
    }
}

/// Once the preview a lost Location gesture joined has ended, selects the stop the gesture began on again if that
/// preview was canceled or undone, neither a stop nor a midpoint is selected, the same gradient is shown and that stop
/// is back at its index. A preview still open keeps the record. Returns true when the stop was selected again
/// and queues its announcement for the next panel pass.
fn settle_location_restore(app: &mut VectorcraftApp) -> bool {
    let Some(r) = app.ui.gradient_panel.location_restore.as_ref() else { return false };
    if is_open_interaction(&r.interaction, app) {
        return false;
    }
    let stops = current(app).map(|g| g.gradient.stops).unwrap_or_default();
    let restore = rolled_back(&r.interaction, app)
        && app.session.selected_stop().is_none()
        && selected_mid(app, stops.len()).is_none()
        && app.session.gradient_owner() == r.owner
        && stops.get(r.from) == Some(&r.stop);
    let from = r.from;
    app.ui.gradient_panel.location_restore = None;
    if restore {
        select_stop(app, Some(from));
    }
    let restored = restore && app.session.selected_stop() == Some(from);
    app.ui.gradient_panel.location_restored |= restored;
    restored
}

/// Settles lost and restored Location selections for this panel pass and announces each change.
fn announce_location_changes(app: &mut VectorcraftApp, ui: &Ui) {
    settle_location_restore(app);
    let lost = end_lost_location_scrub(app);
    if craft::ui::runtime::measure::active(ui.ctx()) {
        // A run that only measures the panel announces nothing: the run that draws it finds what changed.
        app.ui.gradient_panel.location_lost |= lost;
        return;
    }
    if lost {
        announce(ui.ctx(), tl!("The stop was changed by another edit. No stop is selected."), Politeness::Polite);
    } else if std::mem::take(&mut app.ui.gradient_panel.location_restored) {
        announce(ui.ctx(), tl!("Another edit was canceled. The stop is selected again."), Politeness::Polite);
    }
}

/// For a gradient, settles Location selections with [`announce_location_changes`] and returns the gradient read again
/// afterwards, so the stops editor and the fields draw the stops the selection was settled against, even when an edit
/// earlier in the pass (Reverse Gradient, a preset) changed them. Without a gradient, or when none is shown after
/// settlement, `g` is returned unchanged.
fn settle_location_changes(app: &mut VectorcraftApp, ui: &Ui, g: GradientPaint, is_grad: bool) -> GradientPaint {
    if !is_grad {
        return g;
    }
    announce_location_changes(app, ui);
    current(app).unwrap_or(g)
}

/// Ends tracking of a non-retired Location gesture whose `event` belongs to it but must not write: its recorded
/// interaction is no longer open, or the gradient it began on is no longer shown. In the first case the gesture
/// settles its selection and retires. In the second case a preview the gesture opened and still owns ends on `Commit`
/// or `Cancel`. Returns true when `event` is to be discarded.
fn end_stale_location_scrub(app: &mut VectorcraftApp, event: &EditEvent<Option<f64>>, stops: &[GradientStop]) -> bool {
    let owner = app.session.gradient_owner();
    let Some(s) = app.ui.gradient_panel.location_scrub.as_ref().filter(|s| !s.retired && event.id() == Some(s.id)) else { return false };
    if s.interaction.is_some() && !owns_location_interaction(s, app) {
        settle_lost_location_scrub(app, stops);
        if let Some(s) = app.ui.gradient_panel.location_scrub.as_mut() {
            s.retired = true;
        }
        return true;
    }
    if s.owner == owner {
        return false;
    }
    let ends = matches!(event, EditEvent::Commit { .. } | EditEvent::Cancel { .. });
    if ends && s.opened && s.interaction.is_some() {
        if matches!(event, EditEvent::Commit { .. }) {
            if let Err(e) = app.session.commit_interaction() {
                app.status(e.to_string());
            }
            app.sync_views();
        } else {
            apply_event(app, event, &EditPath::Preview, &mut |_: &mut VectorcraftApp, _: &Option<f64>, _| {});
        }
    }
    true
}

/// Settle ended joined Location previews before any panel reads the selection, even with this panel closed.
/// Open previews remain owned by their edit; this path never ends an interaction.
pub(crate) fn settle_ended_location_scrub(app: &mut VectorcraftApp) {
    settle_location_restore(app);
    if app.ui.gradient_panel.location_scrub.as_ref().is_some_and(|s| !s.opened) {
        retire_selected_location_scrub(app);
    }
    let ended = app
        .ui
        .gradient_panel
        .location_scrub
        .as_ref()
        .is_some_and(|s| !s.opened && !s.retired && s.interaction.is_some() && !owns_location_interaction(s, app));
    if ended {
        let tracked = scrub_of(app).cloned();
        if let Some(s) = app.ui.gradient_panel.location_scrub.as_mut() {
            s.retired = true;
        }
        if let Some(s) = tracked {
            let stops = current(app).map(|g| g.gradient.stops).unwrap_or_default();
            settle_ended_location_stop(app, &stops, &s);
        }
    }
}

/// Retires tracking when the Location gesture has written a preview and that interaction is no longer open, selecting
/// its uniquely identified moved stop if its starting stop is still selected on the same owner, and leaving every
/// interaction unchanged. An already retired gesture is left alone. In its recorded interaction, a stop no longer
/// found in the current gradient clears the selection and discards the gesture's later events. The preview is
/// committed only if the gesture opened the interaction that received its first write; a joined interaction stays open.
/// Returns true when the stop is lost and no stop is selected, now or since the last call. No current gradient
/// leaves tracking unchanged.
pub(crate) fn end_lost_location_scrub(app: &mut VectorcraftApp) -> bool {
    settle_location_restore(app);
    let lost = end_lost_location_scrub_now(app);
    let pending = std::mem::take(&mut app.ui.gradient_panel.location_lost);
    (pending && app.session.selected_stop().is_none()) || lost
}

/// [`end_lost_location_scrub`] for the current pass alone.
fn end_lost_location_scrub_now(app: &mut VectorcraftApp) -> bool {
    retire_selected_location_scrub(app);
    let Some(s) = app.ui.gradient_panel.location_scrub.as_ref().filter(|s| !s.retired && s.interaction.is_some()) else { return false };
    let Some(g) = current(app) else { return false };
    let stops = &g.gradient.stops;
    if !owns_location_interaction(s, app) {
        let lost = settle_lost_location_scrub(app, stops);
        if let Some(s) = app.ui.gradient_panel.location_scrub.as_mut() {
            s.retired = true;
        }
        return lost;
    }
    if !scrub_of(app).is_some_and(|s| scrub_at(s, stops).is_none()) {
        return false;
    }
    if s.opened {
        if let Err(e) = app.session.commit_interaction() {
            app.status(e.to_string());
        }
        app.sync_views();
        select_stop(app, None);
    } else {
        clear_joined_location_stop(app);
    }
    if let Some(s) = app.ui.gradient_panel.location_scrub.as_mut() {
        s.retired = true;
    }
    app.session.selected_stop().is_none()
}

/// The index in `stops` of the stop the gesture moves: `at` while the whole list equals the recorded list,
/// otherwise the only stop equal to the recorded stop. No match, multiple matches, or a recorded list that held
/// more than one stop equal to the recorded stop returns `None`.
fn scrub_at(s: &LocationScrub, stops: &[GradientStop]) -> Option<usize> {
    let matches = |stop: &GradientStop| *stop == s.stop;
    if stops == s.stops {
        return Some(s.at);
    }
    if s.stops.iter().filter(|stop| matches(stop)).count() > 1 {
        return None;
    }
    unique_stop_at(&s.stop, stops)
}

/// The index of the only stop equal to `stop`, or `None` when it is missing or ambiguous.
fn unique_stop_at(stop: &GradientStop, stops: &[GradientStop]) -> Option<usize> {
    let mut found = stops.iter().enumerate().filter(|(_, candidate)| *candidate == stop).map(|(i, _)| i);
    let at = found.next()?;
    found.next().is_none().then_some(at)
}

/// The non-retired Location gesture on the selected stop, on the gradient the active proxy shows. A gesture whose open
/// preview no longer shows a stop of its own, because a stop was selected during it, is left out.
fn scrub_of(app: &VectorcraftApp) -> Option<&LocationScrub> {
    let sel = app.session.selected_stop();
    let owner = app.session.gradient_owner();
    app.ui
        .gradient_panel
        .location_scrub
        .as_ref()
        .filter(|s| !s.retired && sel == Some(s.from) && s.owner == owner && !(owns_location_interaction(s, app) && !app.session.previews_stop()))
}

/// Discards a written Location gesture's remaining events when a selection clears its open preview's stop choice.
/// The app also calls it after every command, so a stop selected during the preview stays selected when a later
/// command commits the preview before the next panel pass.
pub(crate) fn retire_selected_location_scrub(app: &mut VectorcraftApp) {
    if app.ui.gradient_panel.location_scrub.as_ref().is_some_and(|s| owns_location_interaction(s, app) && !app.session.previews_stop())
        && let Some(s) = app.ui.gradient_panel.location_scrub.as_mut()
    {
        s.retired = true;
    }
}

/// Discards the remaining events of a Location gesture whose written preview is no longer open, leaving the selection to
/// the edit that ended the preview.
pub(crate) fn retire_ended_location_scrub(app: &mut VectorcraftApp) {
    if app.ui.gradient_panel.location_scrub.as_ref().is_some_and(|s| s.interaction.is_some() && !owns_location_interaction(s, app))
        && let Some(s) = app.ui.gradient_panel.location_scrub.as_mut()
    {
        s.retired = true;
    }
}

/// The stop the panel shows as selected among `stops`: while a Location gesture's preview is the open interaction
/// (or the gesture has written none yet during an open interaction), the moved stop's index, or `None` if it cannot be
/// uniquely identified. Otherwise, the stop the session shows as selected ([`vectorcraft_engine::Session::shown_stop`])
/// when it is in bounds.
fn shown_stop(app: &VectorcraftApp, stops: &[GradientStop]) -> Option<usize> {
    let live = |s: &&LocationScrub| app.session.in_interaction() && (s.interaction.is_none() || owns_location_interaction(s, app));
    if let Some(s) = scrub_of(app).filter(live) {
        return scrub_at(s, stops);
    }
    app.session.shown_stop().filter(|i| *i < stops.len())
}

/// Select stop `i` (the session's selected stop, shared with the Gradient tool's annotator, the
/// Color panel and agents), or none.
pub(crate) fn select_stop(app: &mut VectorcraftApp, i: Option<usize>) {
    app.run("gradient.selectStop", json!({ "index": i })).ok();
}

/// Select the midpoint diamond after stop `i`, which clears the selected stop, or select no diamond.
fn select_midpoint(app: &mut VectorcraftApp, i: Option<usize>) {
    app.run("gradient.selectMidpoint", json!({ "index": i })).ok();
}

/// Can a midpoint diamond be selected? Not while a part of a symbol instance's art is picked or for a freeform gradient,
/// unless the proxy in front shows the default paint of the active painting tool. The ramp shows no diamonds while it
/// cannot.
fn midpoint_selectable(app: &VectorcraftApp) -> bool {
    let s = &app.session;
    if s.tool_paints(!s.fill_active) {
        return true;
    }
    let symbol_part = s.active().is_some_and(|st| st.selection.symbol_part.is_some());
    !symbol_part && current(app).is_none_or(|g| g.gradient.kind != GradientKind::Freeform)
}

/// The swatch link a dropped paint's params give a stop: `{swatch, tint?}` of a global or spot
/// colour or a tint swatch (a proxy's tint carries its percentage); none for other colours.
pub(crate) fn dropped_link(app: &VectorcraftApp, params: &Value) -> Option<(String, f32)> {
    let name = params.get("swatch")?.as_str()?;
    let d = &app.session.active()?.doc;
    let (base, own) = d.swatch_link(name)?;
    let tint = params.get("tint").and_then(Value::as_f64).map_or(own, |t| (t / 100.0).clamp(0.0, 1.0) as f32);
    Some((base, tint))
}

/// The swatch link `drag` dropped on the slider gives a stop in the active document ([`dropped_link`]): none
/// for a color linked to a swatch of another document, whose name may stand for another color here.
fn drag_link(app: &VectorcraftApp, drag: &PanelDrag) -> Option<(String, f32)> {
    let params = drag.paint_drop_params(app.session.active().map(|st| (st.uid, st.reverts)))?;
    dropped_link(app, &params)
}

/// Recolor the selected stop of the gradient behind the active proxy with `c`, as dropping the
/// paint of `params` on the stop does (fully opaque, linked by [`dropped_link`]), or the selected
/// point of a freeform gradient; the stop or point stays selected and keeps the color's model.
/// The stop is the one shown as selected ([`vectorcraft_engine::Session::shown_stop`]).
/// Returns false, and changes nothing, when the active paint is not a gradient or no stop or point
/// is selected; an edit that fails returns its error.
pub(crate) fn recolor_selected(app: &mut VectorcraftApp, c: Color, params: &Value) -> Result<bool, String> {
    let Paint::Gradient(g) = active_paint(app) else { return Ok(false) };
    if edits_points(app, &g) {
        let Some(i) = app.session.selected_freeform_point().filter(|i| *i < shown_proxy_points(app, &g).points.len()) else { return Ok(false) };
        let params = json!({ "index": i, "color": super::color_json(&c), "keepModel": true, "stroke": !app.session.fill_active });
        return beside_committed_preview(app, |app| try_edit_point(app, "Gradient", params, Live::Released)).map(|()| true);
    }
    let Some(i) = app.session.shown_stop().filter(|i| *i < g.gradient.stops.len()) else { return Ok(false) };
    let link = dropped_link(app, params);
    recolor_stop(app, i, c, link).map(|()| true)
}

/// The fields of a `stop` edit that give a stop the dropped color `c` at full opacity, linked to `link` (a global swatch
/// and tint) when given.
fn dropped_fields(c: Color, link: Option<(String, f32)>) -> Value {
    let mut fields = json!({ "color": super::color_json(&c), "opacity": 1.0 });
    if let Some((name, tint)) = link {
        fields["swatch"] = json!(name);
        fields["tint"] = json!(f64::from(tint) * 100.0);
    }
    fields
}

/// Recolor stop `i` of each targeted gradient with `c` at full opacity, linked to `link`, and select it; an edit that
/// fails returns its error.
fn recolor_stop(app: &mut VectorcraftApp, i: usize, c: Color, link: Option<(String, f32)>) -> Result<(), String> {
    let patch = dropped_fields(c, link);
    beside_committed_preview(app, |app| edit_stop(app, i, patch, true, Some(i), Live::Released))
}

/// Add a stop of the dropped color `c` at `offset` to each targeted gradient, as [`recolor_stop`] colors one, and select
/// it; `stops` are those of the gradient shown. An edit that fails returns its error.
fn add_dropped(app: &mut VectorcraftApp, stops: &[GradientStop], offset: f32, c: Color, link: Option<(String, f32)>) -> Result<(), String> {
    let mut stop = dropped_fields(c, link);
    stop["action"] = json!("add");
    stop["offset"] = json!(offset);
    let steps = preview_steps(joined_preview(app));
    beside_committed_preview(app, |app| run_stop_edits(app, steps, vec![stop], Live::Released))?;
    select_written_stop(app, Some(add_stop(stops, GradientStop::new(offset, c)).1), Live::Released);
    Ok(())
}

/// Run `write`, the edit of a clicked or dropped paint. A canvas press in the same pass may have committed a field's
/// preview; that mark is for the field's own release, so `write` neither uses it up nor is skipped for it.
fn beside_committed_preview(app: &mut VectorcraftApp, write: impl FnOnce(&mut VectorcraftApp) -> Result<(), String>) -> Result<(), String> {
    let committed = std::mem::take(&mut app.canvas.committed_preview);
    let written = write(app);
    app.canvas.committed_preview = committed;
    written
}

/// Whether the Location gesture whose preview is open moves stop `index` of the gradient behind the active proxy.
pub(crate) fn location_scrub_moves(app: &VectorcraftApp, index: usize) -> bool {
    let Some(stops) = current(app).map(|g| g.gradient.stops) else { return false };
    scrub_of(app).is_some_and(|s| owns_location_interaction(s, app) && scrub_at(s, &stops) == Some(index))
}

/// After stop `index`, which the open Location gesture moves ([`location_scrub_moves`]), is recolored, the gesture
/// tracks the recolored stop, so its later passes and values find the stop instead of treating it as lost.
pub(crate) fn follow_recolored_location_stop(app: &mut VectorcraftApp, index: usize) {
    let Some(stops) = current(app).map(|g| g.gradient.stops) else { return };
    let Some(stop) = stops.get(index).cloned() else { return };
    if let Some(s) = app.ui.gradient_panel.location_scrub.as_mut() {
        s.at = index;
        s.stop = stop;
        s.stops = stops;
    }
}

/// Whether the held ramp drag's marker is stop `index` of the gradient behind the active proxy.
pub(crate) fn ramp_marks(app: &VectorcraftApp, index: usize) -> bool {
    app.ui
        .gradient_panel
        .ramp
        .as_ref()
        .is_some_and(|ramp| app.session.gradient_owner() == ramp.owner && kept_ramp_selection(app, ramp) == Some(StopRef::Color(index)))
}

/// Whether the held ramp drag owns the active document's open interaction.
pub(crate) fn ramp_owns_open_preview(app: &VectorcraftApp) -> bool {
    app.ui.gradient_panel.ramp.as_ref().and_then(|ramp| app.edit_previews.get(&ramp.id)).is_some_and(|open| crate::edits::is_open(open, app))
}

/// After stop `index`, which the held ramp drag marks ([`ramp_marks`]), is recolored, the drag tracks the recolored
/// stop, so its end can still select it. A recolor that committed the drag's preview with the color settles the drag.
pub(crate) fn follow_recolored_ramp_stop(app: &mut VectorcraftApp, index: usize) {
    let Some(stops) = current(app).map(|g| g.gradient.stops) else { return };
    let Some(ramp) = app.ui.gradient_panel.ramp.as_mut() else { return };
    ramp.selected = Some(StopRef::Color(index));
    ramp.stops = stops;
    let id = ramp.id;
    if app.edit_previews.get(&id).is_some_and(|open| !crate::edits::is_open(open, app)) {
        crate::edits::settle_open_preview(app, id);
    }
}

// ---------- shared edits ----------

/// The icon segments of `entries`: value, icon and tooltip (also the segment's name).
fn icon_entries<T>(entries: impl IntoIterator<Item = (T, &'static str, &'static str)>) -> Vec<Entry<T>> {
    entries.into_iter().map(|(v, icon, tip)| Entry::new(v, tip).icon(IconId::new(icon))).collect()
}

/// `value` as a segmented row's binding: `None` lights no segment.
fn lit<T>(value: Option<T>) -> Bind<'static, T>
where
    T: Clone + PartialEq + Send + Sync + 'static,
{
    Bind::given(value.map_or(Mixed::Mixed, Mixed::Same))
}

/// The name of the control captioned `caption`: the caption without its colon. Its [`Field`] draws one where the label
/// scheme has it. The word alone can have another translation ("Type" is also the word for text).
pub(crate) fn named(caption: &'static str) -> &'static str {
    caption.trim_end_matches([':', '：', ' ', '\u{a0}', '\u{202f}'])
}

/// The Type row: Linear, Radial, Conic, Diamond and Freeform for the paint behind the active
/// proxy (one of them lit when editing existing gradients). Contour follows them while Show
/// Contour Gradient Type is on, or while the paint is a contour gradient, so its type shows. The
/// Gradient panel's and the Properties panel's.
pub(crate) fn type_row(app: &mut VectorcraftApp, ui: &mut Ui) {
    let kind = if fill_draft(app).is_some() { None } else { current(app).map(|g| g.gradient.kind) };
    let mut entries = icon_entries([
        (GradientKind::Linear, "dc-grad-linear", tl!("Linear Gradient")),
        (GradientKind::Radial, "dc-grad-radial", tl!("Radial Gradient")),
        (GradientKind::Conic, "dc-grad-conic", tl!("Conic Gradient")),
        (GradientKind::Diamond, "dc-grad-diamond", tl!("Diamond Gradient")),
        (GradientKind::Freeform, "dc-grad-freeform", tl!("Freeform Gradient")),
    ]);
    if app.session.prefs.show_contour_gradient || kind == Some(GradientKind::Contour) {
        entries.push(Entry::new(GradientKind::Contour, tl!("Contour Gradient")).icon(IconId::new("dc-contour")));
    }
    let name = named(tl!("Type:"));
    Field::new(name).show(ui, |ui, _| {
        // In a row the buttons keep to one line, so the header puts them under the thumbnail before they would wrap.
        let pick = Row::new().show(ui, |ui, _| Segmented::new(name, lit(kind), &entries).show(ui)).inner;
        if let Some(k) = pick.as_ref().and_then(|pick| pick.events.committed()) {
            if kind.is_none()
                && *k != GradientKind::Freeform
                && let Some(draft) = fill_draft(app)
            {
                let mut ramp = draft.ramp(app);
                ramp.gradient.kind = *k;
                live_run(app, "Gradient", "paint.setFill", super::swatch_paint_params(&Paint::Gradient(Box::new(ramp))), Live::Released);
            } else {
                edit(app, json!({"kind": k.label().to_lowercase()}), Live::Released);
            }
        }
    });
}

/// Set how the Gradient tool adds the points of the freeform gradient behind the active proxy.
fn set_draw_mode(app: &mut VectorcraftApp, mode: FreeformMode) {
    edit(app, json!({ "mode": mode.label().to_lowercase() }), Live::Released);
}

/// The Properties panel's Draw row for a freeform gradient: Points and Lines as radio buttons.
pub(crate) fn draw_radios(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some(g) = current(app).filter(|g| g.gradient.kind == GradientKind::Freeform) else { return };
    let mode = shown_points(&g).mode;
    let name = named(tl!("Draw:"));
    Field::new(name).show(ui, |ui, _| {
        let group = RadioGroup::new(name, Bind::given(mode)).show(ui, |ui, _| {
            Row::new().show(ui, |ui, _| {
                Radio::new(FreeformMode::Points).label(tl!("Points")).show(ui);
                Radio::new(FreeformMode::Lines).label(tl!("Lines")).show(ui);
            });
        });
        if let Some(m) = group.output.events.committed() {
            set_draw_mode(app, *m);
        }
    });
}

/// Do the panel, the stop popover and swatch drops edit the points of `g`, the gradient behind
/// the active proxy ([`proxy_edits_points`])?
pub(crate) fn edits_points(app: &VectorcraftApp, g: &GradientPaint) -> bool {
    proxy_edits_points(app, g, !app.session.fill_active)
}

/// Does a color picked for `g`, the gradient behind the Fill (`stroke` false) or Stroke proxy, go
/// to one of its points? Only for a freeform gradient on art: the one the active tool paints with,
/// and the default for new art, shown with no art selected (a targeted empty layer has none), lie
/// on no object, so their stops stand for their colors, as in the Color panel.
pub(crate) fn proxy_edits_points(app: &VectorcraftApp, g: &GradientPaint, stroke: bool) -> bool {
    let s = &app.session;
    // With no objects, a targeted layer's own appearance row can still be the proxy's source.
    let on_art = || s.active().is_some_and(|st| !st.selection.objects.is_empty()) || s.proxy_source_id(stroke).is_some();
    g.gradient.kind == GradientKind::Freeform && !s.tool_paints(stroke) && on_art()
}

/// The gradient behind the active proxy.
pub(crate) fn current(app: &VectorcraftApp) -> Option<GradientPaint> {
    match active_paint(app) {
        Paint::Gradient(g) => Some(*g),
        _ => None,
    }
}

enum FillDraft {
    Solid(Box<GradientPaint>),
    Mixed,
}

impl FillDraft {
    fn ramp(self, app: &VectorcraftApp) -> GradientPaint {
        match self {
            Self::Solid(ramp) => *ramp,
            // Applying the last gradient fits it to each object, discarding its old placement.
            Self::Mixed => GradientPaint { geom: None, shape: None, freeform: None, ..app.session.last_gradient.clone() },
        }
    }
}

fn fill_draft(app: &VectorcraftApp) -> Option<FillDraft> {
    let session = &app.session;
    if !session.fill_active || session.tool_paints(false) || session.active().is_none_or(|st| st.selection.is_empty()) {
        return None;
    }
    // Compare the fills represented by the panel, including each swatch and tint.
    let (paint, paints) = session.gradient_fill_paints().ok()?;
    if !paints.all_paints_match(|p| p == &paint) {
        // Different existing gradients still expose their stops and freeform points for editing.
        // Only a selection containing other paint types needs a replacement ramp.
        let gradients = matches!(paint, Paint::Gradient(_)) && paints.all_paints_match(|paint| matches!(paint, Paint::Gradient(_)));
        return (!gradients).then_some(FillDraft::Mixed);
    }
    session.gradient_from_fill_color(&paint).map(|ramp| FillDraft::Solid(Box::new(ramp)))
}

fn apply_fill_draft(app: &mut VectorcraftApp) {
    match fill_draft(app) {
        Some(FillDraft::Solid(ramp)) => {
            super::run_or_report(app, "paint.setFill", super::swatch_paint_params(&Paint::Gradient(ramp)));
        }
        Some(FillDraft::Mixed) => super::run_or_report(app, "paint.lastGradient", json!({ "stroke": false })),
        None => edit(app, json!({}), Live::Released),
    }
}

/// Edit the gradient behind the active proxy (`paint.editGradient` params).
fn edit(app: &mut VectorcraftApp, params: Value, phase: Live) {
    let mut p = params;
    p["stroke"] = json!(!app.session.fill_active);
    live_run(app, "Gradient", "paint.editGradient", p, phase);
}

/// Change each target's own midpoint without copying the stops from the ramp on display.
fn edit_midpoint(app: &mut VectorcraftApp, index: usize, midpoint: f32, phase: Live) {
    if let Err(error) = edit_stop(app, index, json!({"midpoint": midpoint}), true, None, phase) {
        app.status(error);
    }
}

/// Write `stops` to the gradient behind the active proxy (live while dragging) and, once
/// released, select stop `select` (the panel, the stop popover and the Color panel share this).
pub(crate) fn set_stops(app: &mut VectorcraftApp, stops: &[GradientStop], select: Option<usize>, phase: Live) {
    write_stops(app, json!({ "stops": stops_json(stops) }), select, phase);
}

/// [`set_stops`] with `keepModel`, for colors copied from existing paint (a swatch, a dropped
/// color, a sample of the gradient) and for the Color panel's sliders, which work in the model
/// picked there: the stops keep the color models given, in a CMYK document too.
pub(crate) fn set_stops_keeping_models(app: &mut VectorcraftApp, stops: &[GradientStop], select: Option<usize>, phase: Live) {
    write_stops(app, json!({ "stops": stops_json(stops), "keepModel": true }), select, phase);
}

/// An open preview's command and params.
type PreviewCommand = (String, Value);

/// The open preview that an edit of a stop runs after: one that shows a stop, or one that only edits or reverses the
/// stops of the active proxy and names no target.
fn joined_preview(app: &VectorcraftApp) -> Option<PreviewCommand> {
    let preview = app.session.active()?.interaction.as_ref()?.preview.clone()?;
    (app.session.previews_stop() || ramp_preview(&preview.0, &preview.1, !app.session.fill_active)).then_some(preview)
}

/// The steps of `preview`, after the batch params that hold them.
fn preview_steps(preview: Option<PreviewCommand>) -> (Value, Vec<Value>) {
    match preview {
        Some((command, params)) if command == "command.batch" => {
            let steps = params["commands"].as_array().cloned().unwrap_or_default();
            (params, steps)
        }
        Some((command, params)) => (json!({}), vec![json!({"command": command, "params": params})]),
        None => (json!({}), Vec::new()),
    }
}

/// Edit one stop on each targeted paint, selecting `select` when the gesture ends. In a preview whose last step moves a
/// stop, an edit of the other fields runs before that step, at the stop's index before the move: the move can give the
/// stop another index on each paint.
pub(crate) fn edit_stop(
    app: &mut VectorcraftApp,
    index: usize,
    mut patch: Value,
    keep_model: bool,
    select: Option<usize>,
    phase: Live,
) -> Result<(), String> {
    let stroke = !app.session.fill_active;
    let previous = joined_preview(app).or_else(|| {
        if ramp_owns_open_preview(app) && ramp_marks(app, index) {
            return app.session.active()?.interaction.as_ref()?.preview.clone();
        }
        None
    });
    let moves = patch.get("offset").is_some();
    // Each of these edits starts from the color that the one before it gave.
    let recolors = patch.get("recolor").is_some();
    // The last stop takes no midpoint, so a midpoint edit runs on the stops as the move leaves them.
    let moved = previous.as_ref().filter(|_| !moves && patch.get("midpoint").is_none()).and_then(|preview| open_move(app, preview));
    patch["index"] = json!(moved.map_or(index, |moved| moved.index_before(index)));
    patch["matching"] = json!(true);
    patch["skipFreeform"] = json!(true);
    let params = json!({"stop": patch, "keepModel": keep_model, "stroke": stroke});
    if previous.is_some() {
        let (mut batch, mut steps) = preview_steps(previous);
        let last_move = moved.and_then(|_| steps.pop());
        let fields = |params: &Value| {
            let mut fields = params.clone();
            // The engine adds it to a previewed step.
            if let Some(object) = fields.as_object_mut() {
                object.remove("countIn");
            }
            if let Some(stop) = fields.get_mut("stop").and_then(Value::as_object_mut) {
                for (key, value) in stop {
                    if key != "index" {
                        *value = Value::Null;
                    }
                }
            }
            fields
        };
        if !moves
            && !recolors
            && steps.last().is_some_and(|last| {
                last["command"] == "paint.editGradient" && last["params"].get("stop").is_some() && fields(&last["params"]) == fields(&params)
            })
        {
            steps.pop();
        }
        steps.push(json!({"command": "paint.editGradient", "params": params}));
        steps.extend(last_move);
        batch["commands"] = json!(steps);
        super::try_live_run(app, "Gradient", "command.batch", batch, phase)?;
        if moved.is_some() {
            keep_move(app, moved);
        }
    } else {
        super::try_live_run(app, "Gradient", "paint.editGradient", params, phase)?;
    }
    select_written_stop(app, select, phase);
    Ok(())
}

/// The stop that the last step of an open preview moves.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MovedStop {
    /// The document and the interaction the preview runs in.
    interaction: (u64, u64),
    /// The stop's index before the move, which the step names.
    from: usize,
    /// The stop's location before the move, in the gradient shown.
    offset: f32,
    /// The stop's index in the gradient shown.
    at: usize,
    /// Whether the step edits the stroke's gradient.
    stroke: bool,
}

impl MovedStop {
    /// The index before the move of the stop shown at `index`.
    fn index_before(self, index: usize) -> usize {
        if index == self.at {
            return self.from;
        }
        let other = if index > self.at { index - 1 } else { index };
        if other >= self.from { other + 1 } else { other }
    }

    /// `stops`, those shown, as they are before the move.
    fn stops_before(self, stops: &[GradientStop]) -> Vec<GradientStop> {
        let mut before = stops.to_vec();
        if self.at < before.len() && self.from < before.len() {
            let stop = before.remove(self.at);
            before.insert(self.from, GradientStop { offset: self.offset, ..stop });
        }
        before
    }
}

/// The stop [`run_move`] moved with the last step of `preview`, the active document's open preview. `None` for a preview
/// that differs in any step from the one the move was kept with, since other steps can give the stops shown other indices.
fn open_move(app: &VectorcraftApp, preview: &PreviewCommand) -> Option<MovedStop> {
    let (moved, kept) = app.ui.gradient_panel.moved.as_ref()?;
    (open_interaction(app) == Some(moved.interaction) && moved.stroke != app.session.fill_active && kept == preview).then_some(*moved)
}

/// Keep `moved` as the stop that the last step of the open preview moves, with that preview.
fn keep_move(app: &mut VectorcraftApp, moved: Option<MovedStop>) {
    let preview = app.session.active().and_then(|st| st.interaction.as_ref()?.preview.clone());
    app.ui.gradient_panel.moved = moved.zip(preview);
}

/// Move the stop shown at `index` of `stops`, the gradient's stops now, to `offset`. Each targeted paint moves the stop of
/// its own that goes with it and keeps its other stops. In a preview whose last step moved the same stop, the move takes that
/// step's place. Returns the stop's new index in the gradient shown.
fn move_shown_stop(app: &mut VectorcraftApp, stops: &[GradientStop], index: usize, offset: f32, phase: Live) -> usize {
    let previous = joined_preview(app);
    let moved = previous.as_ref().and_then(|preview| open_move(app, preview)).filter(|moved| moved.at == index);
    match moved {
        Some(moved) => {
            let (batch, mut steps) = preview_steps(previous);
            steps.pop();
            run_move(app, (batch, steps), &moved.stops_before(stops), moved.from, offset, phase)
        }
        None => run_move(app, preview_steps(previous), stops, index, offset, phase),
    }
}

/// Run the `stop` edits `edits` of the active proxy's paint after the steps `joined` ([`preview_steps`]). Each targeted
/// gradient changes the stop of its own that goes with the one named (`matching`), and freeform art stays as it is. With
/// no step to run, the preview of a drag shows the document as it was, and the release ends it without an undo step.
fn run_stop_edits(app: &mut VectorcraftApp, joined: (Value, Vec<Value>), edits: Vec<Value>, phase: Live) -> Result<(), String> {
    let stroke = !app.session.fill_active;
    let (mut batch, mut steps) = joined;
    steps.extend(edits.into_iter().map(|mut stop| {
        stop["matching"] = json!(true);
        stop["skipFreeform"] = json!(true);
        json!({"command": "paint.editGradient", "params": {"stop": stop, "keepModel": true, "stroke": stroke}})
    }));
    if steps.is_empty() && phase == Live::Released {
        // A canvas press in the same pass can have ended the preview already (`committed_preview`).
        if !std::mem::take(&mut app.canvas.committed_preview) {
            crate::edits::end_preview(app, CancelReason::Unchanged);
        }
        return Ok(());
    }
    if let [step] = steps.as_mut_slice()
        && batch == json!({})
        && let Some(command) = step["command"].as_str().map(str::to_owned)
    {
        return super::try_live_run(app, "Gradient", &command, step["params"].take(), phase);
    }
    batch["commands"] = json!(steps);
    super::try_live_run(app, "Gradient", "command.batch", batch, phase)
}

/// [`run_stop_edits`] with its error on the status line.
fn run_or_report_stop_edits(app: &mut VectorcraftApp, joined: (Value, Vec<Value>), edits: Vec<Value>, phase: Live) {
    if let Err(error) = run_stop_edits(app, joined, edits, phase)
        && (phase == Live::Released || app.session.active().is_some())
        && app.ui.status != error
    {
        app.status(error);
    }
}

/// Run the move of stop `index` of `before` to `offset` after the steps `joined` ([`preview_steps`]), which show
/// `before`, and keep it as the preview's [`MovedStop`]. An error goes to the status line. Returns the stop's new index.
fn run_move(app: &mut VectorcraftApp, joined: (Value, Vec<Value>), before: &[GradientStop], index: usize, offset: f32, phase: Live) -> usize {
    let stroke = !app.session.fill_active;
    let offset = offset.clamp(0.0, 1.0);
    run_or_report_stop_edits(app, joined, vec![json!({"index": index, "offset": offset})], phase);
    let at = move_stop(before, index, offset).1;
    let moved = open_interaction(app).zip(before.get(index)).map(|(interaction, stop)| MovedStop {
        interaction,
        from: index,
        offset: stop.offset,
        at,
        stroke,
    });
    keep_move(app, moved);
    at
}

/// The params that aim a gradient edit at something other than what the panel edits.
const PREVIEW_TARGET_KEYS: [&str; 5] = ["id", "ids", "item", "target", "defaultsOnly"];

/// Whether a preview only edits or reverses the stops of the active proxy, the stroke with `stroke`. The engine
/// adds the proxy a preview edited to params that name none.
fn ramp_preview(command: &str, params: &Value, stroke: bool) -> bool {
    if command == "command.batch" {
        return params["commands"].as_array().is_some_and(|commands| {
            commands.iter().all(|entry| entry["command"].as_str().is_some_and(|command| ramp_preview(command, &entry["params"], stroke)))
        });
    }
    command == "paint.editGradient"
        && params["stroke"].as_bool().unwrap_or(false) == stroke
        && (params.get("stops").is_some() || params.get("stop").is_some() || params["reverse"] == true)
        && params.get("typePath").is_none()
        && PREVIEW_TARGET_KEYS.iter().all(|key| params.get(*key).is_none())
}

/// Whether a preview holds only edits of freeform point `index` of the active proxy.
fn point_preview(command: &str, params: &Value, index: usize, stroke: bool) -> bool {
    if command == "command.batch" {
        return params["commands"].as_array().filter(|commands| !commands.is_empty()).is_some_and(|commands| {
            commands.iter().all(|entry| entry["command"].as_str().is_some_and(|command| point_preview(command, &entry["params"], index, stroke)))
        });
    }
    command == "paint.freeform.setPoint"
        && params["index"].as_u64() == Some(index as u64)
        && params["stroke"].as_bool().unwrap_or(false) == stroke
        && PREVIEW_TARGET_KEYS.iter().all(|key| params.get(*key).is_none())
}

/// Edit the stops with `params` (live while dragging) and, once released, select stop `select`.
fn write_stops(app: &mut VectorcraftApp, params: Value, select: Option<usize>, phase: Live) {
    edit(app, params, phase);
    select_written_stop(app, select, phase);
}

fn select_written_stop(app: &mut VectorcraftApp, select: Option<usize>, phase: Live) {
    if phase == Live::Released
        && let Some(i) = select
        && app.session.selected_stop() != Some(i)
    {
        select_stop(app, Some(i));
    }
}

/// Fade just the selected stop, preserving each gradient's other stops and color links.
pub(crate) fn set_stop_opacity(app: &mut VectorcraftApp, index: usize, opacity: f32, phase: Live) -> Result<(), String> {
    super::color::recolor_stop(app, index, |app| edit_stop(app, index, json!({"opacity": opacity.clamp(0.0, 1.0)}), true, None, phase))
}

/// Paint the active proxy with the linear White, Black gradient, as one undo step (a solid or no
/// paint becomes that gradient). It runs `paint.setFill` or `paint.setStroke`, so characters
/// selected with the Type tool take it alone and an unpainted stroke gets its 1 pt weight. With
/// nothing selected it sets the default. Cmd/Ctrl-click on the Gradient Fill box or on the Tools
/// panel's Gradient button runs it. An error goes to the status line.
pub(crate) fn reset_to_linear_white_black(app: &mut VectorcraftApp) {
    let cmd = if app.session.fill_active { "paint.setFill" } else { "paint.setStroke" };
    super::run_or_report(app, cmd, json!({ "gradient": { "kind": "linear", "stops": stops_json(&Gradient::default().stops) } }));
}

/// Save the gradient as a swatch; its stops keep their color models.
fn save_to_swatches(app: &mut VectorcraftApp, g: &GradientPaint) -> Result<(), String> {
    app.run("swatch.new", super::stored_paint_params(&Paint::Gradient(Box::new(g.clone())))).map(drop)
}

/// The document's gradient swatches (groups included): name and gradient.
fn gradient_swatches(app: &VectorcraftApp) -> Vec<(&str, &GradientPaint)> {
    let Some(st) = app.session.active() else { return vec![] };
    let d = &st.doc;
    d.swatches
        .iter()
        .chain(d.swatch_groups.iter().flat_map(|g| g.swatches.iter()))
        .filter_map(|s| match &s.paint {
            Paint::Gradient(g) => Some((s.name.as_str(), g.as_ref())),
            _ => None,
        })
        .collect()
}

/// The selected midpoint diamond: kept for the gradient it was picked on, as a selected stop is
/// ([`vectorcraft_engine::Session::selected_gradient_midpoint`]), and given up when a stop is selected.
fn selected_mid(app: &VectorcraftApp, stops: usize) -> Option<usize> {
    let i = app.session.selected_gradient_midpoint()?;
    (app.session.selected_stop().is_none() && i + 1 < stops).then_some(i)
}

/// What the panel's number fields edit: the gradient behind the active proxy
/// ([`vectorcraft_engine::Session::gradient_owner`], which names the selected part of a symbol instance) on the selected
/// objects, with how many times File › Revert and Undo or Redo replaced the document's content (after which the same
/// node id can name another object, or the object another gradient). Each field passes it to
/// [`NumberField::edit_target`], with the stop, midpoint or point it shows, so a value left unfinished in the field is
/// dropped when another one is selected or the content is replaced.
fn field_target(app: &VectorcraftApp) -> egui::IdSalt {
    let objects = app.session.active().map(|st| (&st.selection.objects, st.reverts, st.history_restores));
    egui::IdSalt::new((app.session.gradient_owner(), objects))
}

/// A stored fraction as the percent a field shows, without the `f32` noise (`0.3` is `30`, not `30.000001`).
pub(crate) fn percent(v: f32) -> f64 {
    (f64::from(v) * 1e6).round() / 1e4
}

// ---------- UI ----------

pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    Stack::new().fill_width().show(ui, |ui, _| body(app, ui));
}

/// The active proxy and the direct controls that can change without a document edit.
pub(crate) fn memo_inputs(app: &VectorcraftApp, ctx: &egui::Context) -> impl PartialEq + Send + Sync + use<> {
    use crate::dock::inputs;

    let session = &app.session;
    let edit = inputs::text_context(app, ctx);
    let proxy = inputs::derived(
        ctx,
        "gradient-proxy",
        (
            session.active().map(|st| (st.uid, st.reverts, st.revision)),
            inputs::selection(app, ctx),
            inputs::editing(app, ctx),
            inputs::tool_options(app, ctx),
            session.tool_id(),
            session.fill_active,
            super::color_key(),
            edit,
        ),
        || {
            let draft = fill_draft(app).map(|draft| match draft {
                FillDraft::Solid(paint) => Some(paint),
                FillDraft::Mixed => None,
            });
            let current = draft.is_none().then(|| current(app)).flatten();
            let stroke = (!session.fill_active && current.is_some()).then(|| session.proxy_stroke_mode()).flatten();
            let shared = current.as_ref().map(|g| shared_settings(app, g));
            (draft, current, stroke, shared, session.gradient_owner())
        },
    );
    (
        (part_hidden(app, HIDE_OPTIONS), part_hidden(app, HIDE_PRESETS), session.prefs.show_contour_gradient),
        (session.selected_stop_mark(), session.shown_stop(), session.selected_midpoint_mark()),
        session.selected_freeform_point(),
        proxy,
    )
}

/// Continue processing the ramp and Location field until the gesture or its restoration settles.
pub(crate) fn memo_pending(app: &VectorcraftApp) -> bool {
    let panel = &app.ui.gradient_panel;
    panel.ramp.is_some()
        || panel.location_scrub.as_ref().is_some_and(|scrub| !scrub.retired)
        || panel.midpoint_location.is_some()
        || panel.location_lost
        || panel.location_restored
        || panel.location_restore.is_some()
}

/// The panel's rows, top to bottom. Hide Options leaves the thumbnail, the proxy and the slider;
/// a freeform gradient shows its section in place of the angle, aspect and slider.
fn body(app: &mut VectorcraftApp, ui: &mut Ui) {
    let draft = fill_draft(app);
    let has_draft = draft.is_some();
    let gp = if has_draft { None } else { current(app) };
    let is_grad = gp.is_some();
    let g = gp.unwrap_or_else(|| draft.map_or_else(|| GradientPaint::new(Gradient::default()), |draft| draft.ramp(app)));
    let kind = g.gradient.kind;
    let hidden = part_hidden(app, HIDE_OPTIONS);
    // Header: the thumbnail and its swatch menu, the type buttons and Edit Gradient.
    if hidden {
        Row::new().show(ui, |ui, _| {
            fill_box(app, ui, &g, is_grad);
            super::proxy(app, ui);
        });
    } else {
        // The type buttons go beside the thumbnail, level with its top, or under it in a narrow panel.
        Grid::new(&BESIDE).cells(CellAlign::Top).show(ui, |ui, _| {
            Row::new().show(ui, |ui, _| fill_box(app, ui, &g, is_grad));
            Stack::new().show(ui, |ui, _| {
                type_row(app, ui);
                if kind != GradientKind::Contour && Button::new(tl!("Edit Gradient")).show(ui).clicked() {
                    app.select_tool("gradient");
                }
            });
        });
    }
    let freeform = is_grad && kind == GradientKind::Freeform;
    let contour = g.contour().filter(|_| is_grad);
    let points = is_grad && edits_points(app, &g);
    if hidden {
        if !points {
            let g = settle_location_changes(app, ui, g, is_grad);
            stops_editor(app, ui, &g, is_grad);
        }
        return;
    }
    // How the gradient lies on the stroke behind the Stroke proxy (a linear or radial one).
    let stroke_mode = (!app.session.fill_active && is_grad && !freeform && contour.is_none()).then(|| app.session.proxy_stroke_mode()).flatten();
    FieldGroup::new(tl!("Gradient")).show(ui, |ui, _| {
        if !part_hidden(app, HIDE_PRESETS) {
            presets_picker(app, ui, is_grad.then_some(&g));
        }
        stroke_mode_row(app, ui, stroke_mode);
        if !points && !freeform {
            ramp_settings(app, ui, &g, is_grad);
        }
    });
    // Along and across, the gradient follows the path: its angle and aspect ratio don't apply.
    let placed = stroke_mode.is_none_or(|m| m == StrokeGradientMode::Within) && kind != GradientKind::Freeform;
    let placement_draft = has_draft.then_some(&g);
    if points {
        freeform_rows(app, ui, &g);
        return;
    }
    // A freeform gradient the active tool paints with: the proxy and the Draw toggle, its stops and
    // their fields.
    if freeform {
        draw_row(app, ui, shown_points(&g).mode);
        let g = settle_location_changes(app, ui, g, is_grad);
        stops_editor(app, ui, &g, is_grad);
        host_fields(app, ui, &g.gradient, is_grad);
        return;
    }
    // The proxy beside the angle and aspect ratio fields.
    Row::new().show(ui, |ui, _| {
        super::proxy(app, ui);
        Stack::new().show(ui, |ui, _| {
            Row::new().show(ui, |ui, _| {
                if contour.is_none() {
                    angle_field(app, ui, &g, placed, placement_draft);
                }
                let reverse = IconButton::new(IconId::new("dc-reverse"))
                    .label(tl!("Reverse Gradient"))
                    .tooltip(tl!("Reverse Gradient"))
                    .enabled(is_grad)
                    .show(ui);
                if reverse.clicked() {
                    edit(app, json!({"reverse": true}), Live::Released);
                }
            });
            if contour.is_none() {
                aspect_field(app, ui, &g, placed, placement_draft);
            }
        });
    });
    let g = settle_location_changes(app, ui, g, is_grad);
    stops_editor(app, ui, &g, is_grad);
    host_fields(app, ui, &g.gradient, is_grad);
    // Dither applies to gradient fills only: off and dimmed behind the Stroke proxy.
    let fill = app.session.fill_active;
    let dither = is_grad && fill && g.gradient.dither;
    let check = Checkbox::new(Bind::given(dither))
        .label(tl!("Dither"))
        .tooltip(tl!("Fine noise hides banding in the gradient fill"))
        .enabled(is_grad && fill)
        .show(ui);
    if let Some(on) = check.events.committed() {
        edit(app, json!({"dither": on}), Live::Released);
    }
    if !is_grad {
        Notice::new(Tone::Neutral, tl!("Click the ramp or a type button to apply a gradient.")).show(ui);
    }
}

/// The Stroke row: how the gradient lies on the stroke behind the Stroke proxy, dimmed while `mode` is `None`.
fn stroke_mode_row(app: &mut VectorcraftApp, ui: &mut Ui, mode: Option<StrokeGradientMode>) {
    let modes = icon_entries([
        (StrokeGradientMode::Within, "dc-grad-stroke-within", tl!("Gradient within stroke")),
        (StrokeGradientMode::Along, "dc-grad-stroke-along", tl!("Gradient along stroke")),
        (StrokeGradientMode::Across, "dc-grad-stroke-across", tl!("Gradient across stroke")),
    ]);
    let name = named(tl!("Stroke:"));
    Field::new(name).enabled(mode.is_some()).show(ui, |ui, _| {
        let pick = Segmented::new(name, lit(mode), &modes).enabled(mode.is_some()).show(ui);
        if let Some(m) = pick.events.committed() {
            edit(app, json!({"strokeMode": m.name()}), Live::Released);
        }
    });
}

/// The Method, Midpoints and Spread rows of the gradient `g`, with the contour rows in Spread's place for a contour
/// gradient. The menus are dimmed when `is_grad` is off.
fn ramp_settings(app: &mut VectorcraftApp, ui: &mut Ui, g: &GradientPaint, is_grad: bool) {
    let (method, midpoints, spread) =
        if is_grad { shared_settings(app, g) } else { (Some(g.gradient.method), Some(g.gradient.midpoints), Some(g.gradient.spread)) };
    method_select(app, ui, method, is_grad);
    midpoints_select(app, ui, midpoints, is_grad);
    if let Some(contour) = g.contour().filter(|_| is_grad) {
        contour_fields(app, ui, contour);
    } else {
        spread_select(app, ui, g, spread, is_grad);
    }
}

/// The Direction row of a contour gradient, with the corners of an outward one, and its Distance row.
fn contour_fields(app: &mut VectorcraftApp, ui: &mut Ui, contour: ContourGradient) {
    let directions = [Entry::new(ContourDirection::Inward, tl!("Inward")), Entry::new(ContourDirection::Outward, tl!("Outward"))];
    Field::new(tl!("Direction")).show(ui, |ui, _| {
        Row::new().wrap(true).show(ui, |ui, _| {
            let pick = Segmented::new(tl!("Direction"), Bind::given(contour.direction), &directions).show(ui);
            if let Some(direction) = pick.events.committed() {
                edit(app, json!({"contour": {"direction": direction}}), Live::Released);
            }
            // An inward ramp meets in a sharp line at every corner.
            if contour.direction == ContourDirection::Outward {
                let corners = icon_entries([
                    (ContourCorners::Round, "dc-join-round", tl!("Round Corners")),
                    (ContourCorners::Sharp, "dc-join-miter", tl!("Sharp Corners")),
                ]);
                let pick = Segmented::new(tl!("Corners"), Bind::given(contour.corners), &corners).show(ui);
                if let Some(corners) = pick.events.committed() {
                    edit(app, json!({"contour": {"corners": corners}}), Live::Released);
                }
            }
        });
    });
    Field::new(tl!("Distance")).show(ui, |ui, _| {
        let field = NumberField::length(tl!("Distance"), Bind::given(Some(contour.distance)), crate::canvas::general_lengths(app))
            .range(0.001..=ContourGradient::MAX_DISTANCE)
            .edit_target(field_target(app))
            .show(ui);
        apply_number(app, &field.edit, |app, distance, phase| edit(app, json!({"contour": {"distance": distance}}), phase));
    });
}

/// A number field's preset rows: each number with its unit.
fn number_presets(values: &[f64], unit: &str) -> Vec<Entry<NumberPick>> {
    values.iter().map(|v| Entry::new(NumberPick::Number(*v), format!("{v}{unit}"))).collect()
}

/// The Angle field with its icon, dimmed for freeform gradients or while the gradient follows a stroke.
fn angle_field(app: &mut VectorcraftApp, ui: &mut Ui, g: &GradientPaint, placed: bool, draft: Option<&GradientPaint>) {
    Icon::new(IconSpec::svg(IconId::new("dc-angle"))).tooltip(tl!("Angle")).enabled(placed).show(ui);
    let angle = g.geom.map_or(g.angle, |x| x.angle_deg());
    let presets = number_presets(&ANGLE_PRESETS, "°");
    let field = NumberField::new(tl!("Angle"), Bind::given(Some((angle * 10.0).round() / 10.0)))
        .unit_kind(UnitKind::Degrees)
        .range(-180.0..=180.0)
        .presets(&presets)
        .enabled(placed)
        .edit_target(field_target(app))
        .show(ui);
    apply_number(app, &field.edit, |app, a, phase| edit_placement(app, "angle", a, phase, draft));
}

/// The Aspect Ratio field with its icon. The default gradient (with nothing selected, or the Live
/// Paint Bucket's) fits each object and has an aspect only when a gradient swatch gives it one: the
/// field shows that one and is dimmed for the default gradient, and for a gradient that is not
/// centred or follows a stroke.
fn aspect_field(app: &mut VectorcraftApp, ui: &mut Ui, g: &GradientPaint, placed: bool, draft: Option<&GradientPaint>) {
    let kind = g.gradient.kind;
    let radial = kind.is_centered() && placed && app.session.gradient_edit_has_objects(!app.session.fill_active);
    Row::new().show(ui, |ui, _| {
        Icon::new(IconSpec::svg(IconId::new("scaling"))).tooltip(tl!("Aspect Ratio")).enabled(radial).show(ui);
        // A mirrored conic's negative aspect shows as its size; an edit keeps the mirror.
        let shape = g.geom.or(g.shape);
        let mirror = shape.map_or(1.0, |x| if x.is_mirrored() && kind == GradientKind::Conic { -1.0 } else { 1.0 });
        let asp = shape.map_or(100.0, |x| (x.aspect.abs() * 1000.0).round() / 10.0);
        let presets = number_presets(&ASPECT_PRESETS, "%");
        let field = NumberField::new(tl!("Aspect Ratio"), Bind::given(Some(asp)))
            .unit("%")
            .range(0.5..=f64::MAX)
            .presets(&presets)
            .enabled(radial)
            .edit_target(field_target(app))
            .show(ui);
        apply_number(app, &field.edit, |app, a, phase| edit_placement(app, "aspect", a * mirror, phase, draft));
    });
}

/// A number scrub reapplies its edit to the original paint on every preview. Keep the draft
/// from the first edit even after the preview itself is displayed as a gradient.
fn edit_placement(app: &mut VectorcraftApp, key: &str, value: f64, phase: Live, draft: Option<&GradientPaint>) {
    let preview = app.session.active().and_then(|state| state.interaction.as_ref()).and_then(|interaction| interaction.preview.as_ref());
    let params = preview
        .filter(|(command, params)| command == "paint.setFill" && params.get("gradient").is_some_and(|g| g.get(key).is_some()))
        .map(|(_, params)| params.clone())
        .or_else(|| draft.map(|ramp| super::swatch_paint_params(&Paint::Gradient(Box::new(ramp.clone())))));
    if let Some(mut params) = params {
        params["gradient"][key] = json!(value);
        live_run(app, "Gradient", "paint.setFill", params, phase);
    } else {
        edit(app, json!({key: value}), phase);
    }
}

/// The method, midpoint curve and spread that every gradient an edit changes has: each is `None`
/// where they differ, so its menu shows none of its entries and a pick sets it on all of them.
type SharedSettings = (Option<GradientMethod>, Option<MidpointCurve>, Option<GradientSpread>);

/// The [`SharedSettings`] while the panel shows gradient `g`.
fn shared_settings(app: &VectorcraftApp, g: &GradientPaint) -> SharedSettings {
    fn shared<T: PartialEq>(edited: Option<&GradientEditPaints>, g: &GradientPaint, read: impl Fn(&Gradient) -> T) -> Option<T> {
        let shown = read(&g.gradient);
        let same = |p: &Paint| !matches!(p, Paint::Gradient(other) if read(&other.gradient) != shown);
        edited.is_none_or(|paints| paints.all_paints_match(same)).then_some(shown)
    }
    let edited = app.session.gradient_edit_paints(!app.session.fill_active).ok();
    let edited = edited.as_ref();
    (shared(edited, g, |g| g.method), shared(edited, g, |g| g.midpoints), shared(edited, g, |g| g.spread))
}

/// The Method menu: how a linear or radial gradient mixes the colours between its stops, Classic
/// or Perceptual, or around the hue wheel one way or the other (Hue Clockwise and Hue
/// Counterclockwise, VectorCraft's own methods). `current` is the method of the gradients edited,
/// `None` when they differ.
fn method_select(app: &mut VectorcraftApp, ui: &mut Ui, current: Option<GradientMethod>, is_grad: bool) {
    let methods = [
        (GradientMethod::Classic, tl!("Classic")),
        (GradientMethod::Perceptual, tl!("Perceptual")),
        (GradientMethod::HueClockwise, tl!("Hue Clockwise")),
        (GradientMethod::HueCounterclockwise, tl!("Hue Counterclockwise")),
    ]
    .map(|(m, label)| Entry::new(m, label));
    let name = named(tl!("Method:"));
    Field::new(name).enabled(is_grad).show(ui, |ui, _| {
        let pick = Select::new(name, lit(current), &methods).enabled(is_grad).show(ui);
        if let Some(m) = pick.events.committed().filter(|m| Some(**m) != current) {
            edit(app, json!({"method": m.id()}), Live::Released);
        }
    });
}

/// The Midpoints menu: whether the colors on each side of a moved midpoint mix evenly (Straight) or
/// along one curve through it (Smooth). It is saved with the gradient. `current` is the setting of
/// the gradients edited, `None` when they differ.
fn midpoints_select(app: &mut VectorcraftApp, ui: &mut Ui, current: Option<MidpointCurve>, is_grad: bool) {
    let curves = [(MidpointCurve::Straight, tl!("Straight")), (MidpointCurve::Smooth, tl!("Smooth"))].map(|(c, label)| Entry::new(c, label));
    let name = named(tl!("Midpoints:"));
    Field::new(name).enabled(is_grad).show(ui, |ui, _| {
        let pick = Select::new(name, lit(current), &curves).enabled(is_grad).show(ui);
        if let Some(c) = pick.events.committed().filter(|c| Some(**c) != current) {
            edit(app, json!({"midpoints": c.id()}), Live::Released);
        }
    });
}

/// The Spread row: what a linear, radial, conic or diamond gradient paints past the ends of its
/// stops (Pad, Repeat or Reflect), and how many times Repeat and Reflect run the stops along the
/// vector (1 to [`MAX_REPEATS`]; dimmed with Pad). `current` is the spread of the gradients edited,
/// `None` when they differ.
fn spread_select(app: &mut VectorcraftApp, ui: &mut Ui, g: &GradientPaint, current: Option<GradientSpread>, is_grad: bool) {
    let spreads = [(GradientSpread::Pad, tl!("Pad")), (GradientSpread::Repeat, tl!("Repeat")), (GradientSpread::Reflect, tl!("Reflect"))]
        .map(|(s, label)| Entry::new(s, label));
    let presets = number_presets(&REPEAT_PRESETS, "");
    let name = named(tl!("Spread:"));
    Field::new(name).enabled(is_grad).show(ui, |ui, _| {
        Row::new().wrap(true).show(ui, |ui, _| {
            let pick = Select::new(name, lit(current), &spreads).enabled(is_grad).show(ui);
            if let Some(s) = pick.events.committed().filter(|s| Some(**s) != current) {
                edit(app, json!({"spread": s.label().to_lowercase()}), Live::Released);
            }
            let repeats = NumberField::new(tl!("Repeats"), Bind::given(Some(f64::from(g.gradient.repeat_count()))))
                .range(1.0..=f64::from(MAX_REPEATS))
                .commit_decimals(0)
                .presets(&presets)
                .enabled(is_grad && !g.gradient.spread.is_pad())
                .edit_target(field_target(app))
                .show(ui);
            apply_number(app, &repeats.edit, |app, r, phase| edit(app, json!({"repeats": r.round()}), phase));
        });
    });
}

/// The Repeats field's menu.
const REPEAT_PRESETS: [f64; 6] = [1.0, 2.0, 3.0, 4.0, 5.0, 10.0];

/// A key of the Presets picker: a library (theme) heading its presets, or a preset by name.
#[derive(Clone, Debug, PartialEq, Eq, Hash, MemoProps)]
enum PresetKey {
    /// A built-in library, or (`None`) the presets saved with Save Gradient Preset….
    Library(Option<&'static str>),
    /// A preset, by its name.
    Preset(String),
}

/// The Presets picker: the preset gradients by library (theme), then the saved ones; a choice
/// applies to the gradient behind the active proxy, keeping its placement
/// (`gradient.presets.apply`; a solid or no paint becomes the gradient), as the panel's other
/// controls do: an active Appearance row takes the preset only when that row is a fill row with the
/// Fill proxy in front, or a stroke row with the Stroke proxy in front.
/// The picker shows the preset the gradient is, if any.
fn presets_picker(app: &mut VectorcraftApp, ui: &mut Ui, g: Option<&GradientPaint>) {
    let shown = g.and_then(|g| app.session.gradient_preset_name(&g.gradient)).map(PresetKey::Preset);
    let enabled = crate::menus::enabled(app, "gradient.presets.apply");
    let rows = preset_rows(app, ui.ctx());
    let source = fixed_presets(&rows.rows);
    let mut picked = None;
    let name = named(tl!("Presets:"));
    Field::new(name).enabled(enabled).show(ui, |ui, _| {
        picked = PresetPicker::new(name, Bind::given(shown.clone()), &source, Bind::kept()).row_menu(PresetRowMenu::Off).show(ui).picked;
    });
    if let Some(PresetKey::Preset(name)) = picked {
        let stroke = !app.session.fill_active;
        super::run_or_report(app, "gradient.presets.apply", json!({ "name": name, "stroke": stroke }));
    }
}

struct CachedPresetRows {
    key: (crate::i18n::Lang, bool, u64),
    saved: Vec<vectorcraft_engine::cmd::GradientPreset>,
    rows: Vec<PresetRow<PresetKey>>,
}

/// The Presets picker's rows: each library's heading over its presets, then the saved presets
/// under Saved. The rows and their preview faces stay current across gradient edits; they only depend on
/// the saved presets, language and color settings.
fn preset_rows(app: &VectorcraftApp, ctx: &egui::Context) -> Arc<CachedPresetRows> {
    let (cmyk, colors) = (super::color::cmyk_document(app), super::color_key());
    let key = (crate::i18n::current(), cmyk, colors);
    let saved = &app.session.prefs.gradient_presets;
    let id = egui::Id::unique(("gradient-preset-rows", ctx.viewport_id()));
    if let Some(cached) = ctx.data(|data| data.get_temp::<Arc<CachedPresetRows>>(id))
        && cached.key == key
        && &cached.saved == saved
    {
        return cached;
    }
    let mut rows = Vec::new();
    // The library of the rows added last (`Some(None)`: the saved presets).
    let mut library: Option<Option<&'static str>> = None;
    for e in app.session.gradient_presets() {
        if library != Some(e.library) {
            library = Some(e.library);
            rows.push(PresetRow::group(PresetKey::Library(e.library), e.library.map_or(tl!("Saved"), |l| tl!(l)), 0));
        }
        let paint = Paint::Gradient(Box::new(GradientPaint::new(e.gradient)));
        let face = printable_rect_face(cmyk, colors, &paint);
        rows.push(PresetRow::item(PresetKey::Preset(e.name.clone()), e.name, 1).preview_face(ThumbAspect::SQUARE, face));
    }
    let cached = Arc::new(CachedPresetRows { key, saved: saved.clone(), rows });
    ctx.data_mut(|data| data.insert_temp(id, cached.clone()));
    cached
}

/// The freeform points shown: the gradient's own, else (unplaced) as many as it places, coloured
/// along the stops.
pub(crate) fn shown_points(g: &GradientPaint) -> std::borrow::Cow<'_, Freeform> {
    g.freeform_on(craft_geom::Rect::new(0.0, 0.0, 1.0, 1.0))
}

/// Points behind the active proxy, fitted to the art when that proxy has an art source.
pub(crate) fn shown_proxy_points<'a>(app: &VectorcraftApp, g: &'a GradientPaint) -> std::borrow::Cow<'a, Freeform> {
    if let Some((f, _)) = app.session.proxy_freeform(!app.session.fill_active) {
        return std::borrow::Cow::Owned(f);
    }
    shown_points(g)
}

/// Run a `paint.freeform.*` command on the paint behind the active proxy. An error goes to the status line.
fn edit_point(app: &mut VectorcraftApp, cmd: &str, mut params: Value) {
    params["stroke"] = json!(!app.session.fill_active);
    if cmd == "paint.freeform.setPoint" {
        set_point(app, params, Live::Released);
        return;
    }
    live_run(app, "Gradient", cmd, params, Live::Released);
}

/// [`try_edit_point`] for the panel's own controls, showing its error in the status line.
fn set_point(app: &mut VectorcraftApp, params: Value, phase: Live) {
    if let Err(e) = try_edit_point(app, "Gradient", params, phase)
        && app.ui.status != e
    {
        app.status(e);
    }
}

/// A panel editing the displayed point follows the new point on each paint when its index differs.
pub(crate) fn point_edit_params(app: &VectorcraftApp, mut params: Value) -> Value {
    if params["index"].as_u64().is_some_and(|index| app.session.added_freeform_point_tag(index as usize).is_some())
        && let Some(params) = params.as_object_mut()
    {
        params.remove("index");
    }
    params
}

/// Edit a freeform point with the `paint.freeform.setPoint` params `params` (live while dragging) and return the edit's
/// error. Selected art without the point stays as it is. The edit joins the open preview of the same point, where it
/// replaces the last edit if that set the same fields. A recolor starts from the point's current color, so it adds a
/// step to the preview.
pub(crate) fn try_edit_point(app: &mut VectorcraftApp, label: &str, params: Value, phase: Live) -> Result<(), String> {
    let mut params = point_edit_params(app, params);
    params["skipMissing"] = json!(true);
    let previous = app.session.active().and_then(|state| state.interaction.as_ref()).and_then(|interaction| interaction.preview.clone());
    let previous = previous.filter(|(command, previous)| {
        let stroke = !app.session.fill_active;
        if let Some(index) = params["index"].as_u64() {
            point_preview(command, previous, index as usize, stroke)
        } else {
            point_preview_without_index(command, previous, stroke)
        }
    });
    if let Some((command, previous)) = previous {
        let mut commands = if command == "command.batch" {
            previous["commands"].as_array().cloned().unwrap_or_default()
        } else {
            vec![json!({"command": command, "params": previous})]
        };
        if params.get("recolor").is_none()
            && commands.last().is_some_and(|last| {
                last["params"].as_object().zip(params.as_object()).is_some_and(|(previous, current)| previous.keys().eq(current.keys()))
            })
        {
            commands.pop();
        }
        commands.push(json!({"command": "paint.freeform.setPoint", "params": params}));
        super::try_live_run(app, label, "command.batch", json!({"commands": commands}), phase)
    } else {
        super::try_live_run(app, label, "paint.freeform.setPoint", params, phase)
    }
}

fn point_preview_without_index(command: &str, params: &Value, stroke: bool) -> bool {
    if command == "command.batch" {
        return params["commands"].as_array().is_some_and(|commands| {
            commands
                .iter()
                .all(|entry| entry["command"].as_str().is_some_and(|command| point_preview_without_index(command, &entry["params"], stroke)))
        });
    }
    command == "paint.freeform.setPoint"
        && params["stroke"].as_bool().unwrap_or(false) == stroke
        && ["index", "ids", "id", "item", "target", "typePath"].iter().all(|key| params.get(*key).is_none())
}

/// The proxy beside the Draw toggle of a freeform gradient, whose mode is `mode`.
fn draw_row(app: &mut VectorcraftApp, ui: &mut Ui, mode: FreeformMode) {
    let modes = icon_entries([
        (FreeformMode::Points, "circle", tl!("Points: clicks add free points")),
        (FreeformMode::Lines, "spline", tl!("Lines: clicks add points joined by a line")),
    ]);
    Row::new().show(ui, |ui, _| {
        super::proxy(app, ui);
        let name = named(tl!("Draw:"));
        Field::new(name).show(ui, |ui, _| {
            let pick = Segmented::new(name, Bind::given(mode), &modes).show(ui);
            if let Some(m) = pick.events.committed() {
                set_draw_mode(app, *m);
            }
        });
    });
}

/// The freeform section: the proxy beside the Draw toggle, then the selected point's fields.
fn freeform_rows(app: &mut VectorcraftApp, ui: &mut Ui, g: &GradientPaint) {
    let f = shown_proxy_points(app, g);
    draw_row(app, ui, f.mode);
    let sel = app.session.selected_freeform_point().filter(|i| *i < f.points.len());
    FieldGroup::new(tl!("Gradient")).id_salt("point").show(ui, |ui, _| point_fields(app, ui, &f, sel));
    if sel.is_none() {
        Notice::new(Tone::Neutral, tl!("Click the art with the Gradient tool to add or select points.")).show(ui);
    }
}

/// The colour (click: its popover, as a stop's), opacity and spread of point `sel` of `f`, and Delete Point.
fn point_fields(app: &mut VectorcraftApp, ui: &mut Ui, f: &Freeform, sel: Option<usize>) {
    let point = sel.and_then(|i| f.points.get(i)).copied();
    Field::new(named(tl!("Color:"))).show(ui, |ui, _| {
        Row::new().show(ui, |ui, _| {
            let color = point.map_or(Mixed::Mixed, |p| Mixed::Same(srgba(&indicator_color(app, p.color), 1.0)));
            let chip = Swatch::new(tl!("Edit the point"), color).tooltip(tl!("Edit the point")).enabled(sel.is_some()).show(ui);
            // The selected point's popover, as a stop's swatch opens the stop's (#4953).
            if chip.clicked
                && let Some(i) = sel
            {
                gradient_stop::open_at(app, i, Anchor::Opener(chip.response.rect));
            }
            if let Some(p) = point {
                Text::new(p.color.to_hex().to_uppercase()).shade(Shade::Muted).show(ui);
            }
        });
    });
    let target = (field_target(app), sel);
    let number = |app: &mut VectorcraftApp, ui: &mut Ui, key: &str, name: &'static str, value: Option<f32>| {
        Field::new(name).sizing(Sizing::Content).enabled(sel.is_some()).show(ui, |ui, _| {
            // Blank while no point is selected.
            let shown = value.map(|v| (f64::from(v) * 1000.0).round() / 10.0);
            let field = NumberField::new(name, Bind::given(shown)).range(0.0..=100.0).unit("%").enabled(sel.is_some()).edit_target(target).show(ui);
            // An edit that clearing the point canceled still ends its preview.
            apply_number(app, &field.edit, |app, v, phase| {
                let Some(i) = sel else { return };
                let params = json!({ "index": i, key: v.clamp(0.0, 100.0) / 100.0, "stroke": !app.session.fill_active });
                set_point(app, params, phase);
            });
        });
    };
    // In a narrow panel Spread and Delete Point go under Opacity.
    Row::new().wrap(true).show(ui, |ui, _| {
        number(app, ui, "opacity", named(tl!("Opacity:")), point.map(|p| p.opacity));
        Row::new().show(ui, |ui, _| {
            number(app, ui, "spread", named(tl!("Spread:")), point.map(|p| p.spread));
            let can_del = sel.is_some() && f.points.len() > 1;
            let delete = IconButton::new(IconId::new("trash-2")).label(tl!("Delete Point")).tooltip(tl!("Delete Point")).enabled(can_del).show(ui);
            if delete.clicked()
                && let Some(i) = sel
            {
                let params = point_edit_params(app, json!({ "index": i }));
                edit_point(app, "paint.freeform.deletePoint", params);
            }
        });
    });
}

/// `c` at `opacity` as the framework's colour.
fn srgba(c: &Color, opacity: f32) -> Srgba {
    let [r, g, b] = c.to_rgb();
    Srgba::new(r, g, b, opacity)
}

/// The Gradient Fill box (click: apply a gradient; Cmd/Ctrl-click: reset to the linear White,
/// Black gradient; drag: the gradient onto art or the Swatches panel, without its placement) and,
/// beside it, the menu of gradient swatches with Save to Swatches. The box and the menu show each
/// gradient as [`indicator_gradient`] gives it; a drag or a click takes the gradient itself.
fn fill_box(app: &mut VectorcraftApp, ui: &mut Ui, g: &GradientPaint, is_grad: bool) {
    let shown = indicator_gradient(app, g);
    let first = shown.gradient.stops.first().map_or(Srgba::BLACK, |s| srgba(&s.color, s.opacity));
    let source = app.session.active().map(|st| (st.uid, st.reverts));
    let thumb = Swatch::new(tl!("Gradient Fill"), first)
        .face(paint_face(&shown))
        .tooltip(tl!("Gradient Fill: click to apply, drag onto art"))
        .drag(Some(PanelDrag::paint_from(Paint::Gradient(Box::new(g.clone())), source)))
        .show(ui);
    if thumb.clicked {
        if thumb.activation.is_some_and(|a| a.mods.cmd) {
            reset_to_linear_white_black(app);
        } else if !is_grad {
            apply_fill_draft(app);
        }
    }
    let chevron = IconButton::new(IconId::new("chevron-down"))
        .label(tl!("Gradient swatches"))
        .tooltip(tl!("Gradient swatches"))
        .popup(PopupKind::Menu)
        .show(ui);
    let mut chosen = None;
    let mut save = false;
    Menu::new(tl!("Gradient swatches")).opened_by(&chevron.response, Trigger::Press).show(ui, |ui, _| {
        let swatches = gradient_swatches(app);
        if swatches.is_empty() {
            MenuItem::new(tl!("No gradient swatches")).enabled(false).show(ui);
        }
        for (name, grad) in swatches {
            // The gradient swatch the gradient was applied from is checked.
            let face = paint_face(&indicator_gradient(app, grad));
            let row = MenuItem::new(name.to_owned()).sample(ThumbAspect::SQUARE, face).check(g.swatch.as_deref() == Some(name));
            if row.show(ui).ran {
                chosen = Some(name.to_owned());
            }
        }
        Divider::horizontal().show(ui);
        save = MenuItem::new(tl!("Save to Swatches")).enabled(is_grad && crate::menus::enabled(app, "swatch.new")).show(ui).ran;
    });
    if save && let Err(error) = save_to_swatches(app, g) {
        app.status(error);
    }
    if let Some(name) = chosen {
        super::apply_click(app, ui, json!({ "swatch": name }));
    }
}

/// The host fields under the slider, which share one caption column.
fn host_fields(app: &mut VectorcraftApp, ui: &mut Ui, g: &Gradient, is_grad: bool) {
    FieldGroup::new(tl!("Gradient")).id_salt("stop").show(ui, |ui, _| stop_fields(app, ui, g, is_grad));
}

/// The rows of [`host_fields`]: the selected stop's colour (click: its popover; the
/// eyedropper samples one from the art) and caption, its opacity and location (a selected
/// diamond's midpoint instead), and Delete Stop, which never goes below two stops.
fn stop_fields(app: &mut VectorcraftApp, ui: &mut Ui, g: &Gradient, is_grad: bool) {
    let stops = &g.stops;
    let selected = app.session.selected_stop().filter(|_| is_grad);
    let mid = selected_mid(app, stops.len()).filter(|_| is_grad);
    // While a Location gesture moves the selected stop, the row shows and edits that stop where the preview has put it.
    let shown_at = shown_stop(app, stops).filter(|_| selected.is_some());
    let stop = shown_at.and_then(|i| stops.get(i));
    if let (Some(i), Some(s)) = (shown_at, stop) {
        Field::new(named(tl!("Color:"))).show(ui, |ui, _| {
            Row::new().show(ui, |ui, _| {
                let color = srgba(&indicator_color(app, s.color), 1.0);
                let chip = Swatch::new(tl!("Edit the stop"), color).tooltip(tl!("Edit the stop")).show(ui);
                if chip.clicked {
                    open_popover(app, i, chip.response.rect);
                }
                // A linked stop names its swatch and tint.
                let caption = match &s.swatch {
                    Some(n) => format!("{n} {}%", vectorcraft_color::tint_percent(s.tint)),
                    None => s.color.to_hex().to_uppercase(),
                };
                Text::new(caption).shade(Shade::Muted).show(ui);
                let armed = app.session.tool_id() == "eyedropper" && app.session.tool_options()["stop"].is_string();
                let dropper = DropperButton::new(tl!("Eyedropper: click the art to sample the stop's colour"), Bind::given(armed)).show(ui);
                if dropper.request.is_some() {
                    sample_stop(app, i);
                }
            });
        });
    }
    let target = field_target(app);
    // In a narrow panel Location and Delete Stop go under Opacity.
    Row::new().wrap(true).show(ui, |ui, _| {
        let name = named(tl!("Opacity:"));
        Field::new(name).sizing(Sizing::Content).enabled(shown_at.is_some()).show(ui, |ui, _| {
            let shown = stop.map_or(100.0, |s| f64::from(s.opacity) * 100.0);
            let opacity = NumberField::new(name, Bind::given(Some(shown)))
                .range(0.0..=100.0)
                .unit("%")
                .enabled(shown_at.is_some())
                .edit_target((target, selected))
                .show(ui);
            apply_number(app, &opacity.edit, |app, v, phase| {
                let Some(i) = shown_at else { return };
                if let Err(error) = set_stop_opacity(app, i, (v / 100.0) as f32, phase) {
                    app.status(error);
                }
            });
        });
        Row::new().show(ui, |ui, _| {
            let on = shown_at.is_some() || mid.is_some();
            let name = named(tl!("Location:"));
            Field::new(name).sizing(Sizing::Content).enabled(on).show(ui, |ui, _| {
                let loc = match (mid, stop) {
                    (Some(m), _) => stops.get(m).map_or(0.0, |s| percent(s.midpoint)),
                    (None, Some(s)) => percent(s.offset),
                    _ => 0.0,
                };
                // A diamond's Location takes the midpoint range, so a keystroke outside it ("6" on the way to "60")
                // keeps its text while the field holds the value to the range.
                let range = if mid.is_some() { percent(*MIDPOINT_RANGE.start())..=percent(*MIDPOINT_RANGE.end()) } else { 0.0..=100.0 };
                let location =
                    NumberField::new(name, Bind::given(Some(loc))).range(range).unit("%").enabled(on).edit_target((target, selected, mid)).show(ui);
                apply_location(app, &location.edit.events, is_grad);
            });
            let can_del = shown_at.is_some() && stops.len() > MIN_STOPS;
            let delete = IconButton::new(IconId::new("trash-2")).label(tl!("Delete Stop")).tooltip(tl!("Delete Stop")).enabled(can_del).show(ui);
            if delete.clicked()
                && let Some(i) = shown_at
                && let Some(v) = remove_stop(stops, i)
            {
                let next = i.min(v.len().saturating_sub(1));
                let steps = preview_steps(joined_preview(app));
                run_or_report_stop_edits(app, steps, vec![json!({"action": "remove", "index": i})], Live::Released);
                select_written_stop(app, Some(next), Live::Released);
            }
        });
    });
}

/// Route a midpoint gesture's events to its original marker, even if the field now shows a stop.
fn apply_midpoint_location(app: &mut VectorcraftApp, event: &EditEvent<Option<f64>>, is_grad: bool) -> bool {
    if !matches!(event, EditEvent::Begin { .. })
        && app.ui.gradient_panel.midpoint_location.as_ref().is_none_or(|location| event.id() != Some(location.id))
    {
        return false;
    }
    let stops = current(app).filter(|_| is_grad).map(|g| g.gradient.stops).unwrap_or_default();
    let mid = selected_mid(app, stops.len());
    if let EditEvent::Begin { id, .. } = event {
        settle_midpoint_location(app);
        if let Some(index) = mid {
            let owner = app.session.gradient_owner();
            app.ui.gradient_panel.midpoint_location = Some(MidpointLocation {
                id: *id,
                owner,
                index,
                selection_watch: app.session.gradient_selections_on(owner),
                interaction: None,
                preview: app.session.preview_count(),
            });
            return true;
        }
        return false;
    }
    let Some(location) = app.ui.gradient_panel.midpoint_location.clone().filter(|location| event.id() == Some(location.id)) else { return false };
    let ends = matches!(event, EditEvent::Commit { .. } | EditEvent::Cancel { .. });
    let owned = crate::edits::removed_preview_may_commit(app, location.id);
    let target_matches = mid == Some(location.index) && app.session.gradient_owner() == location.owner && location.selection_watch.count() == 0;
    let interaction_matches = location.interaction.is_none() || location.interaction == open_interaction(app);
    let continued = location.interaction.is_some() && location.preview != app.session.preview_count();
    if !target_matches || !interaction_matches || continued {
        if ends && matches!(event, EditEvent::Cancel { .. }) && owned {
            crate::edits::apply_number_event(app, event, &mut |_, _, _| {});
        } else {
            settle_midpoint_location(app);
            if ends {
                app.settled_previews.remove(&location.id);
            }
        }
    } else {
        crate::edits::apply_number_event(app, event, &mut |app, v, phase| {
            // A gesture that joined an existing interaction can preview its final value, but cannot close it.
            let phase = if !owned && app.session.in_interaction() { Live::Dragging } else { phase };
            edit_midpoint(app, location.index, (v / 100.0) as f32, phase);
        });
        let interaction = open_interaction(app);
        let preview = app.session.preview_count();
        if let Some(tracked) = app.ui.gradient_panel.midpoint_location.as_mut() {
            tracked.interaction = interaction;
            tracked.preview = preview;
        }
    }
    if ends {
        app.ui.gradient_panel.midpoint_location = None;
    }
    true
}

/// Apply the Location field's `events` in order to the gradient behind the active proxy: the selected stop's
/// location, or the selected diamond's midpoint. Each event reads the stops and the selection that the events before
/// it left. A gesture's values move the stop it began on wherever its preview has put it, so the stop passes its
/// neighbors as a typed value does; a value outside a gesture moves the stop shown in the field. The moved stop stays
/// selected when identified; ending a gesture that owns its open preview clears the selection if its stop cannot be
/// identified. Ending a gesture whose recorded interaction is no longer open leaves the selection unchanged;
/// a gesture with no recorded interaction can still select its stop.
/// A gesture that joined another edit's preview leaves that preview open when it ends, and its tracking stays until
/// that preview ends so the selection follows its commit or cancel; when its stop is lost there, the selection is
/// cleared and selected again if that preview is canceled. A gesture that begins while a tracked gesture's stop cannot
/// be identified moves nothing. Events belonging to a retired
/// gesture, to a gesture whose recorded interaction is no longer open, or to a gesture begun on a gradient no longer
/// shown are discarded, and its tracking ends on `Commit` or `Cancel`. A selection that retires a gesture leaves its
/// own preview open until that gesture's `Commit` or `Cancel` ends it without changing the explicit selection.
pub(crate) fn apply_location(app: &mut VectorcraftApp, events: &EditEvents<Option<f64>>, is_grad: bool) {
    for event in events.iter() {
        if let Some(id) = event.id()
            && app.settled_previews.contains(&id)
            && app.ui.gradient_panel.location_scrub.as_ref().is_none_or(|s| s.id != id)
        {
            apply_event(app, event, &EditPath::Preview, &mut |_, _, _| {});
            if app.ui.gradient_panel.midpoint_location.as_ref().is_some_and(|location| location.id == id) {
                app.ui.gradient_panel.midpoint_location = None;
            }
            continue;
        }
        if apply_midpoint_location(app, event, is_grad) {
            continue;
        }
        retire_selected_location_scrub(app);
        if app.ui.gradient_panel.location_scrub.as_ref().is_some_and(|s| s.retired && event.id() == Some(s.id)) {
            if let EditEvent::Commit { id, .. } | EditEvent::Cancel { id, .. } = event {
                crate::edits::forget_preview(app, *id);
                if app.ui.gradient_panel.location_scrub.as_ref().is_some_and(|s| s.opened && owns_location_interaction(s, app))
                    && !app.session.previews_stop()
                {
                    if matches!(event, EditEvent::Commit { .. }) {
                        if let Err(e) = app.session.commit_interaction() {
                            app.status(e.to_string());
                        }
                        app.sync_views();
                    } else {
                        apply_event(app, event, &EditPath::Preview, &mut |_: &mut VectorcraftApp, _: &Option<f64>, _| {});
                    }
                }
                app.settled_previews.remove(id);
                app.ui.gradient_panel.location_scrub = None;
            }
            continue;
        }
        let stops = current(app).filter(|_| is_grad).map(|g| g.gradient.stops).unwrap_or_default();
        if end_stale_location_scrub(app, event, &stops) {
            if let EditEvent::Commit { id, .. } | EditEvent::Cancel { id, .. } = event {
                crate::edits::forget_preview(app, *id);
                app.settled_previews.remove(id);
                app.ui.gradient_panel.location_scrub = None;
            }
            continue;
        }
        let sel = app.session.selected_stop().filter(|i| *i < stops.len());
        let shown = shown_stop(app, &stops);
        let mid = selected_mid(app, stops.len()).filter(|_| is_grad);
        let gesture = match event {
            EditEvent::Begin { id, .. } => {
                let owner = app.session.gradient_owner();
                // The field follows the preview's moved stop, even when its index differs from the selected stop's index.
                let live =
                    app.session.in_interaction() && scrub_of(app).is_some_and(|s| s.interaction.is_none() || owns_location_interaction(s, app));
                if live && shown.is_none() {
                    // Another edit changed the tracked stop since the last panel pass: the stop cannot be identified,
                    // so the loss check settles the selection and this gesture's events move nothing.
                    end_lost_location_scrub_now(app);
                    if let Some(s) = app.ui.gradient_panel.location_scrub.as_mut() {
                        s.id = *id;
                        s.retired = true;
                    }
                    continue;
                }
                let target = shown;
                // A gesture begun in a preview an earlier live gesture wrote into keeps that gesture's starting stop.
                let origin = match scrub_of(app).filter(|_| live) {
                    Some(s) => s.origin.clone(),
                    None => sel.map(|i| stops[i].clone()),
                };
                // It also keeps that gesture's interaction, so the owner's commit or cancel before this gesture writes
                // still settles the selection on the stop shown.
                let (interaction, opened, inherited) = scrub_of(app).filter(|s| live && s.interaction.is_some()).map_or((None, false, None), |s| {
                    (s.interaction.clone(), s.opened, Some(s.inherited.clone().unwrap_or_else(|| (s.start, s.began.clone()))))
                });
                let previous_preview = scrub_of(app).filter(|_| opened).map(|s| s.previous_preview.unwrap_or(s.id));
                // Keep the selected index for identity checks and track the shown stop as the movement target.
                app.ui.gradient_panel.location_scrub =
                    app.session.selected_stop().filter(|_| mid.is_none()).zip(target).map(|(i, at)| LocationScrub {
                        id: *id,
                        retired: false,
                        owner,
                        interaction,
                        opened,
                        from: i,
                        origin,
                        start: at,
                        at,
                        stop: stops[at].clone(),
                        began: stops.clone(),
                        stops,
                        inherited,
                        previous_preview,
                    });
                continue;
            }
            _ => scrub_of(app)
                .filter(|s| event.id() == Some(s.id) || (matches!(event, EditEvent::Set { .. }) && app.session.in_interaction()))
                .map(|s| scrub_at(s, &stops)),
        };
        let was_in_interaction = app.session.in_interaction();
        let can_select_scrub_stop = location_scrub_may_select(app);
        // A gesture that joined another edit's preview writes into it but leaves it open for its owner.
        let joined = gesture.is_some() && scrub_of(app).is_some_and(|s| s.interaction.is_some() && !s.opened);
        // Only a preview the gesture opened and still owns is the gesture's to commit when its stop is lost.
        let opened = gesture.is_some() && scrub_of(app).is_some_and(|s| s.opened && owns_location_interaction(s, app));
        // Its Cancel does not end the preview, which belongs to the edit that opened it; the gesture's writes stay in
        // that preview until its owner commits or cancels it.
        let joined_cancel = joined && matches!(event, EditEvent::Cancel { .. });
        let mut apply = |app: &mut VectorcraftApp, value: &Option<f64>, phase: Live| {
            let phase = if joined { Live::Dragging } else { phase };
            if gesture == Some(None) {
                if matches!(event, EditEvent::Commit { .. } | EditEvent::Set { .. }) {
                    if joined {
                        clear_joined_location_stop(app);
                        return;
                    }
                    if opened {
                        if let Err(e) = app.session.commit_interaction() {
                            app.status(e.to_string());
                        }
                        app.sync_views();
                    }
                    if can_select_scrub_stop {
                        select_location_scrub_stop(app);
                    }
                }
                return;
            }
            let Some(v) = *value else { return };
            let v = (v / 100.0) as f32;
            if let Some(m) = mid {
                edit_midpoint(app, m, v, phase);
            } else if let Some(i) = gesture.flatten().or(shown) {
                let before =
                    app.session.active().and_then(|state| state.interaction.as_ref()).map(|interaction| Arc::downgrade(&interaction.selection));
                let before_count = app.session.preview_count();
                let ni = move_shown_stop(app, &stops, i, v, phase);
                select_written_stop(app, Some(ni), phase);
                let same_interaction = scrub_of(app).is_some_and(|s| owns_location_interaction(s, app));
                // The Color panel, the Gradient tool and the commands on the selected stop follow the moved stop
                // while the preview runs.
                if gesture.is_some() && app.session.in_interaction() {
                    app.session.preview_stop(Some(ni));
                }
                if gesture.is_some()
                    && let Some(stops) = current(app).map(|g| g.gradient.stops)
                    && let Some(stop) = stops.get(ni).cloned()
                    && let Some(s) = app.ui.gradient_panel.location_scrub.as_mut()
                {
                    s.at = ni;
                    s.stop = stop;
                    s.stops = stops;
                    s.inherited = None;
                    s.interaction = app.session.active().and_then(|state| {
                        let interaction = state.interaction.as_ref()?;
                        if s.interaction.is_none() {
                            s.opened = before.as_ref().is_none_or(|selection| selection.as_ptr() != Arc::as_ptr(&interaction.selection));
                        }
                        Some(LocationInteraction {
                            document: (state.uid, state.reverts),
                            selection: Arc::downgrade(&interaction.selection),
                            started: Arc::downgrade(&interaction.doc),
                            wrote: Arc::downgrade(&state.doc),
                        })
                    });
                    // A preview write takes over only a record for the inherited interaction that is still open.
                    let id = s.id;
                    if before_count != app.session.preview_count()
                        && same_interaction
                        && let Some(previous) = s.previous_preview.take()
                        && app.edit_previews.get(&previous).is_some_and(|record| crate::edits::is_open(record, app))
                        && let Some(record) = app.edit_previews.remove(&previous)
                    {
                        app.edit_previews.insert(id, record);
                    }
                }
            }
        };
        if !joined_cancel {
            apply_event(app, event, &EditPath::Preview, &mut apply);
        } else if let EditEvent::Cancel { id, .. } = event {
            crate::edits::forget_preview(app, *id);
            if gesture == Some(None) && app.session.selected_stop().is_some() {
                clear_joined_location_stop(app);
            }
        }
        if let EditEvent::Cancel { reason, .. } = event
            && was_in_interaction
            && gesture.is_some()
            && !joined_cancel
            && can_select_scrub_stop
            && (reason.document_moved() || *reason == CancelReason::Removed)
        {
            select_location_scrub_stop(app);
        }
        // A joined preview's owner can still commit or cancel it, so tracking stays to settle the selection then.
        let keeps_tracking = joined && gesture.flatten().is_some() && !matches!(event, EditEvent::Update { .. });
        if matches!(event, EditEvent::Commit { .. } | EditEvent::Cancel { .. } | EditEvent::Set { .. }) && !keeps_tracking {
            app.ui.gradient_panel.location_scrub = None;
        }
    }
}

/// The editor's stops of `stops`, a gradient's in the colours the slider shows ([`shown_stops`]): each stop's tag is
/// its index plus one, which [`app_stops`] reads back; the opacity is the colour's alpha.
pub(crate) fn editor_stops(stops: &[GradientStop]) -> GradientStops {
    let stops = stops.iter().zip(1_u64..);
    GradientStops::new(stops.map(|(s, tag)| ColorStop::new(s.offset, srgba(&s.color, s.opacity)).with_midpoint(s.midpoint).with_tag(tag)).collect())
}

/// `stops` as the slider shows them: each colour as [`indicator_color`] gives it.
fn shown_stops(app: &VectorcraftApp, stops: &[GradientStop]) -> Vec<GradientStop> {
    stops.iter().map(|s| GradientStop { color: indicator_color(app, s.color), ..s.clone() }).collect()
}

/// The stops the slider gives the editor: `previewed`, the open gesture's last preview with the tags the editor gave
/// it, while the gradient, whose [`shown_stops`] are `shown`, still shows that preview; else `shown` tagged afresh.
fn given_stops(shown: &[GradientStop], previewed: Option<&GradientStops>) -> GradientStops {
    let untagged = |s: &GradientStops| s.color.iter().map(|c| c.with_tag(0)).collect::<Vec<_>>();
    let now = editor_stops(shown);
    match previewed {
        Some(p) if p.opacity == now.opacity && untagged(p) == untagged(&now) => p.clone(),
        _ => now,
    }
}

/// The app's stops for the editor's `s`, read by the tags [`editor_stops`] gave `base` (a stop of
/// gradient `g`'s stops when the gesture began, else of its stops now). A tagged stop keeps its
/// source's colour, model, swatch link and tint, and takes the editor's location, opacity and
/// midpoint; a tag that appears twice (an Alt copy) keeps its source's for both, and a colour swap
/// moves the tags with the colors. An added stop takes its unlinked color from the base gradient
/// at its location, including any overlap of `spots`, sampled in the document color mode.
/// The editor supplies its sampled opacity.
pub(crate) fn app_stops(g: &Gradient, base: &[GradientStop], s: &GradientStops, spots: Option<&SpotInks>) -> Vec<GradientStop> {
    app_stops_with_mix(g, base, s, spots).0
}

/// [`app_stops`], and whether a stop was added while `base` mixes two of the `spots`.
fn app_stops_with_mix(g: &Gradient, base: &[GradientStop], s: &GradientStops, spots: Option<&SpotInks>) -> (Vec<GradientStop>, bool) {
    let mut from = g.clone();
    from.stops = base.to_vec();
    let mut shown = None;
    let stops = s
        .color
        .iter()
        .map(|c| {
            let source = usize::try_from(c.tag).ok().and_then(|tag| tag.checked_sub(1)).and_then(|i| base.get(i)).cloned();
            let mut stop = source.unwrap_or_else(|| {
                let shown = shown.get_or_insert_with(|| spots.and_then(|spots| spots.mixed(&from)));
                let (added, i) = insert_stop(&from, c.location, shown.as_ref(), spots.is_some_and(SpotInks::is_cmyk));
                added.get(i).cloned().unwrap_or_else(|| GradientStop::new(c.location, Color::rgb(c.color.r, c.color.g, c.color.b)))
            });
            stop.offset = c.location;
            stop.opacity = c.color.a;
            stop.midpoint = c.midpoint;
            stop
        })
        .collect();
    (stops, shown.flatten().is_some())
}

/// The color and opacity at a location of a gradient slider's ramp. [`app_stops`] reads the same
/// tags from `stored` and `shown`. Spot mixes use the stored colors and sample in the document
/// color mode; other ramps use the shown colors, with added stops keeping any stored spot mix.
/// The ramp keeps the gradient until the stops change.
pub(crate) fn ramp_sampler(
    gradient: Gradient,
    stored: &[GradientStop],
    shown: Vec<GradientStop>,
    spots: Option<SpotInks>,
) -> impl Fn(&GradientStops, f32) -> (Color, f32) + use<> {
    let base_len = stored.len();
    let stored = spots.as_ref().map(|_| stored.to_vec());
    let kept = RefCell::new(None::<(GradientStops, Gradient, bool)>);
    move |stops, at| {
        let mut kept = kept.borrow_mut();
        let (_, shown, in_inks) = match kept.take() {
            Some(last) if last.0 == *stops => kept.insert(last),
            _ => {
                let given = spots.as_ref().zip(stored.as_ref()).map(|(inks, stored)| {
                    let (stops, base_mixed) = app_stops_with_mix(&gradient, stored, stops, Some(inks));
                    (Gradient { stops, ..gradient.clone() }, base_mixed)
                });
                let mixed = spots.as_ref().zip(given.as_ref()).and_then(|(inks, (given, _))| inks.mixed(given));
                let in_inks = mixed.is_some() && spots.as_ref().is_some_and(SpotInks::is_cmyk);
                let shown = mixed.unwrap_or_else(|| {
                    let mut visible = app_stops(&gradient, &shown, stops, spots.as_ref());
                    if let Some((given, true)) = given {
                        for ((visible, given), stop) in visible.iter_mut().zip(given.stops).zip(&stops.color) {
                            if usize::try_from(stop.tag).ok().is_none_or(|tag| tag == 0 || tag > base_len) {
                                visible.color = given.color;
                            }
                        }
                    }
                    Gradient { stops: visible, ..gradient.clone() }
                });
                kept.insert((stops.clone(), shown, in_inks))
            }
        };
        if *in_inks { shown.sample_keep_model(at) } else { shown.sample(at) }
    }
}

/// A pass can include several keys. Use a one-stop patch only when this midpoint is the sole edit.
fn midpoint_edit(before: &GradientStops, after: &GradientStops, selected: Option<StopRef>) -> Option<(usize, f32)> {
    let Some(StopRef::Midpoint(StopRow::Color, index)) = selected else { return None };
    let midpoint = after.color.get(index)?.midpoint;
    let unchanged = after.color.len() == before.color.len()
        && after
            .color
            .iter()
            .zip(&before.color)
            .enumerate()
            .all(|(i, (after, before))| if i == index { after.with_midpoint(before.midpoint) == *before } else { after == before });
    unchanged.then_some((index, midpoint))
}

/// The stop of `before` that `after` moves, by its index in `before`, and its new location, when `after` moves only
/// `selected`, a stop of `after`. Its tag names it, since the move can change its index. An added, copied, removed or
/// swapped stop gives `None`, and so does an `after` that is the same as `before`.
fn location_edit(before: &GradientStops, after: &GradientStops, selected: Option<StopRef>) -> Option<(usize, f32)> {
    if after == before {
        return None;
    }
    let Some(StopRef::Color(at)) = selected else { return None };
    let moved = *after.color.get(at)?;
    let index = usize::try_from(moved.tag).ok()?.checked_sub(1)?;
    let mut put_back = moved;
    put_back.location = before.color.get(index)?.location;
    let others = |stops: &GradientStops, but: usize| {
        let mut stops = stops.color.clone();
        stops.remove(but);
        stops
    };
    (put_back == before.color[index] && others(after, at) == others(before, index)).then_some((index, moved.location))
}

/// The steps that the slider's edits run after. A drag's edits count from the stops it began with, so each pass runs
/// after the preview that was open then. The drag's start can commit that preview, whose stops are then the document's.
fn steps_before_ramp(app: &VectorcraftApp) -> (Value, Vec<Value>) {
    preview_steps(match &app.ui.gradient_panel.ramp {
        Some(ramp) => ramp.joined.clone().filter(|(interaction, _)| open_interaction(app) == Some(*interaction)).map(|(_, preview)| preview),
        None => joined_preview(app),
    })
}

/// What the colors of a changed stop on the slider come from.
struct RampColors<'a> {
    /// The spot inks that the gradient's stops mix.
    spots: Option<&'a SpotInks>,
    /// How the slider inserts a stop, with the color and opacity that it shows there.
    inserter: ramp_edits::Inserter<'a>,
}

/// Write the slider's stops `s`, tagged against `base`, whose selected marker is `selected`. Each targeted paint moves,
/// adds, copies or removes the same stop, or exchanges the colors of the same two, and keeps its other stops. A change
/// that edits of single stops do not make writes the whole ramp to each of them.
fn write_ramp(
    app: &mut VectorcraftApp,
    g: &Gradient,
    base: &[GradientStop],
    s: &GradientStops,
    colors: &RampColors,
    selected: Option<StopRef>,
    phase: Live,
) {
    let before = editor_stops(&shown_stops(app, base));
    if let Some((index, location)) = location_edit(&before, s, selected) {
        run_move(app, steps_before_ramp(app), base, index, location, phase);
    } else if let Some(edits) = ramp_edits::stop_edits(base, &before, s, colors.inserter) {
        run_or_report_stop_edits(app, steps_before_ramp(app), edits, phase);
        keep_move(app, None);
    } else {
        set_stops_keeping_models(app, &app_stops(g, base, s, colors.spots), None, phase);
    }
}

/// The gradient slider: the framework's editor over the stops (one row, colour stops with their
/// opacity, midpoint diamonds, Alt-drop swaps colours), with the panel's fields under it instead
/// of the editor's. Its edits keep the stops' models; a colour dropped on it recolours the stop it
/// lands on or adds one; a stop's colour request opens the stop popover.
fn stops_editor(app: &mut VectorcraftApp, ui: &mut Ui, g: &GradientPaint, is_grad: bool) {
    let stops = &g.gradient.stops;
    let stored = app.ui.gradient_panel.begun.as_ref().unwrap_or(stops);
    let shown = shown_stops(app, stored);
    // The ramp separates stored colors for spot mixes and otherwise uses the colors the slider shows.
    // The editor's sampler is a `'static` closure, so it owns its copy of the gradient.
    let spots = app.session.active().and_then(|st| SpotInks::of(&st.doc, &g.gradient));
    let ramp = ramp_sampler(g.gradient.clone(), stored, shown, spots.clone());
    let sampler = move |s: &GradientStops, t: f32| {
        let (c, o) = ramp(s, t);
        srgba(&c, o)
    };
    let selected = match selected_mid(app, stops.len()) {
        Some(m) => Some(StopRef::Midpoint(StopRow::Color, m)),
        None => shown_stop(app, stops).map(StopRef::Color),
    };
    let mut shared = selected;
    let clicked = ui.input(|i| i.raw.events.iter().any(|event| matches!(event, egui::Event::PointerButton { pressed: false, .. })));
    let midpoints = midpoint_selectable(app);
    let given = given_stops(&shown_stops(app, stops), app.ui.gradient_panel.previewed.as_ref());
    let out = GradientEditor::new(tl!("Gradient"), Bind::given(given.clone()))
        .rules(StopRules::new(StopRows::Combined).alt_drop(AltDrop::Swap).midpoint_range(MIDPOINT_RANGE))
        .fields(false)
        .midpoints(midpoints)
        .sampler(&sampler)
        .shared_selection(Bind::bound(&mut shared))
        .drop_target::<PanelDrag>()
        .show(ui);
    let events = &out.edit.events;
    if !is_grad {
        // Apply the displayed ramp with its edited stops in one undo step.
        if let Some(edited) = events.committed() {
            let stops = app_stops(&g.gradient, &g.gradient.stops, edited, spots.as_ref());
            if let Some(draft) = fill_draft(app) {
                let mut ramp = draft.ramp(app);
                if ramp.gradient.stops != stops {
                    ramp.swatch = None;
                }
                ramp.gradient.stops = stops;
                super::run_or_report(app, "paint.setFill", super::swatch_paint_params(&Paint::Gradient(Box::new(ramp))));
            } else {
                set_stops(app, &stops, None, Live::Released);
            }
        }
        return;
    }
    for event in events.iter() {
        if let EditEvent::Begin { id, .. } = event {
            app.ui.gradient_panel.begun = Some(stops.clone());
            let owner = app.session.gradient_owner();
            app.ui.gradient_panel.ramp = Some(RampGesture {
                id: *id,
                owner,
                selected: out.selected,
                stop_writes: app.session.gradient_stop_writes(),
                stop_mark: app.session.selected_stop_mark(),
                midpoint_writes: app.session.gradient_midpoint_writes(),
                mid_mark: app.session.selected_midpoint_mark(),
                selection_watch: app.session.gradient_selections_on(owner),
                selections: 0,
                stops: stops.clone(),
                joined: open_interaction(app).zip(joined_preview(app)),
                committed_on_removal: false,
            });
        }
    }
    // Another edit can keep a held drag's preview and end it. The drag then moves no stop, though the editor still
    // reports a marker for the pointer, so its end selects the marker the kept preview showed.
    let settled = app.ui.gradient_panel.ramp.as_ref().is_some_and(|ramp| app.settled_previews.contains(&ramp.id));
    // A cancel for a document that changed commits the preview below, so it ends the drag the same way.
    let keeps_owned_preview = app.ui.gradient_panel.ramp.as_ref().is_some_and(|ramp| {
        matches!(events.last(), Some(EditEvent::Cancel { id, reason, .. })
            if *id == ramp.id && (reason.document_moved() || *reason == CancelReason::Removed))
            && crate::edits::removed_preview_may_commit(app, ramp.id)
    });
    apply_edits(app, &out.edit, EditPath::Preview, |app, s: &GradientStops, phase| {
        let base = app.ui.gradient_panel.begun.clone().unwrap_or_else(|| stops.clone());
        // A diamond back at its place leaves the midpoint of every gradient as it was.
        let back = *s == editor_stops(&shown_stops(app, &base));
        let after = match selected {
            Some(StopRef::Color(i) | StopRef::Midpoint(_, i)) => Some(i),
            _ => None,
        };
        let inserter = ramp_edits::Inserter { sampler: &sampler, clicked, after };
        let colors = RampColors { spots: spots.as_ref(), inserter };
        match midpoint_edit(&given, s, out.selected) {
            Some((index, midpoint)) if !back => edit_midpoint(app, index, midpoint, phase),
            _ => write_ramp(app, &g.gradient, &base, s, &colors, out.selected, phase),
        }
        app.ui.gradient_panel.previewed = (phase == Live::Dragging).then(|| s.clone());
    });
    let settled = settled || (keeps_owned_preview && !app.session.in_interaction());
    let marked = match app.ui.gradient_panel.ramp.as_ref() {
        Some(ramp) if settled => kept_ramp_selection(app, ramp),
        _ => out.selected,
    };
    let ended = events.committed().is_some() || (settled && matches!(events.last(), Some(EditEvent::Cancel { .. })));
    let selection_allowed = app.ui.gradient_panel.ramp.as_ref().is_none_or(|ramp| ramp_selection_unchanged(app, ramp, marked));
    if matches!(events.last(), Some(EditEvent::Commit { .. } | EditEvent::Cancel { .. } | EditEvent::Set { .. })) {
        app.ui.gradient_panel.begun = None;
        app.ui.gradient_panel.previewed = None;
        app.ui.gradient_panel.ramp = None;
    }
    // A selection made mid-gesture lands with the gesture's commit, as the stops do. A pass
    // without an edit event can still report the held marker; defer it while the ramp is open.
    // Reconcile a temporary marker with stored selection only when a drag ends with its preview kept: an idle ramp can be
    // showing a Location scrub's temporary stop, whose starting selection must stay unchanged.
    if selection_allowed
        && (marked != selected || (ended && matches!(marked, Some(StopRef::Color(i)) if app.session.selected_stop() != Some(i))))
        && ((events.is_empty() && app.ui.gradient_panel.ramp.is_none()) || ended)
    {
        select_ramp_stop(app, marked);
    }
    if !settled
        && app.ui.gradient_panel.ramp.as_ref().is_some_and(|ramp| {
            events.iter().any(|event| matches!(event, EditEvent::Begin { id, .. } | EditEvent::Update { id, .. } if *id == ramp.id))
        })
        && let Some(g) = current(app)
        && let Some(ramp) = app.ui.gradient_panel.ramp.as_mut()
    {
        ramp.selected = out.selected;
        // Selection baselines belong to Begin. Later pointer updates must not adopt a selection
        // made by another caller, even when the ramp's stop snapshot changes again.
        ramp.stops = g.gradient.stops;
    }
    // Refresh the temporary marker against the current stops on every pass, including passes without events.
    // Selection commands end this choice for the rest of the gesture.
    if let Some(ramp) = app.ui.gradient_panel.ramp.as_ref()
        && ramp_selection_unchanged(app, ramp, out.selected)
        && crate::edits::removed_preview_may_commit(app, ramp.id)
        && let Some(StopRef::Color(i)) = out.selected
    {
        app.session.preview_stop(Some(i));
    }
    if let Some(request) = &out.color_requested {
        // Without `color_popover` the editor opens no color popover of its own, so the stop popover is the only one.
        open_popover(app, request.index, request.rect.unwrap_or(out.edit.response.rect));
    }
    // A colour swatch dropped on the slider: a global or spot colour (or a tint of one) stays linked,
    // except when the color comes from another document. Swatch rows held across File › Revert change
    // no stop.
    let current = app.session.active().map(|st| (st.uid, st.reverts));
    if let Some((place, drag)) = &out.dropped
        && !drag.stale_rows(current)
        && let Some(c) = drag.color()
    {
        let link = drag_link(app, drag);
        let written = match *place {
            StopDrop::OnStop(i) => recolor_stop(app, i, c, link),
            StopDrop::At(at) => add_dropped(app, stops, at, c, link),
            _ => Ok(()),
        };
        if let Err(e) = written {
            app.status(e);
        }
    }
}

/// The stop's eyedropper: the Eyedropper tool samples the next colour clicked on the art into the
/// selected stop, then hands back to the current tool (or, while a pick is already armed, to the
/// tool that armed it).
pub(crate) fn stop_eyedropper(app: &mut VectorcraftApp) {
    arm_eyedropper(app, "stop", None);
}

/// Selects the displayed stop if needed before arming its eyedropper.
pub(super) fn sample_stop(app: &mut VectorcraftApp, index: usize) {
    let select = (app.session.selected_stop() != Some(index)).then(|| ("gradient.selectStop", json!({ "index": index })));
    arm_eyedropper(app, "stop", select);
}

/// The freeform point's eyedropper: the Eyedropper tool samples the next colour clicked on the
/// art into the selected point, then hands back to the current tool (or, while a pick is already
/// armed, to the tool that armed it).
pub(crate) fn point_eyedropper(app: &mut VectorcraftApp) {
    arm_eyedropper(app, "freeformPoint", None);
}

/// Runs the target selection command if given, then chooses the Eyedropper for one pick and sets its `option`
/// to the tool to return to. If either step fails, the status line shows the error and no option is set.
pub(super) fn arm_eyedropper(app: &mut VectorcraftApp, option: &str, select: Option<(&str, Value)>) {
    if let Some((cmd, params)) = select
        && let Err(error) = app.run(cmd, params)
    {
        app.status(error);
        return;
    }
    let tool = app.session.tool_id();
    let back = (tool == "eyedropper").then(|| app.session.tool_returns_to()).flatten().unwrap_or_else(|| tool.to_string());
    match app.try_select_tool("eyedropper") {
        Ok(()) => app.session.set_tool_option(option, &json!(back)),
        Err(error) => app.status(error),
    }
}

/// Open the stop popover for stop `i`, which it selects, under `opener`, the screen rect of the control that opened it.
fn open_popover(app: &mut VectorcraftApp, i: usize, opener: egui::Rect) {
    gradient_stop::open_at(app, i, Anchor::Opener(opener));
}

/// Ends Hide Options, which takes away the Type row; returns whether it was on.
pub(super) fn show_options(app: &mut VectorcraftApp) -> bool {
    let hidden = part_hidden(app, HIDE_OPTIONS);
    set_part_hidden(app, HIDE_OPTIONS, false);
    hidden
}

/// The panel menu's rows, in the reference panel's order; each row is a `ui.gradient.*` command
/// whose label and enabled state [`menu_states`] gives and which [`run`] runs. Show Contour
/// Gradient Type is a command of [`option_rows`].
pub(crate) fn menu_rows(_app: &VectorcraftApp) -> Vec<PanelRow> {
    let row = |id: &str| PanelRow::Command(CommandRef::new(id));
    vec![
        row(MENU_OPTIONS),
        option_rows::row(option_rows::CONTOUR_GRADIENT),
        PanelRow::Separator,
        row(MENU_ADD_TO_SWATCHES),
        row(MENU_REVERSE),
        row(MENU_RESET),
        PanelRow::Separator,
        row(MENU_PRESETS),
        row(MENU_SAVE_PRESET),
        row(MENU_DELETE_PRESET),
    ]
}

/// The panel menu's labels and enabled states: Show/Hide Options and Show/Hide Presets name what
/// a click does; Add to Swatches and Reverse need a gradient behind the active proxy, and Delete
/// Gradient Preset a saved preset it is.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    let has = current(app).is_some();
    let toggle = |key: &str, show: &str, hide: &str| CommandState::new().title(if part_hidden(app, key) { show } else { hide });
    states.set(MENU_OPTIONS, toggle(HIDE_OPTIONS, tl!("Show Options"), tl!("Hide Options")));
    states.set(MENU_ADD_TO_SWATCHES, CommandState::new().title(tl!("Add to Swatches")).enabled(has && crate::menus::enabled(app, "swatch.new")));
    states.set(MENU_REVERSE, CommandState::new().title(tl!("Reverse Gradient")).enabled(has));
    states.set(MENU_RESET, CommandState::new().title(tl!("Reset to White, Black")));
    states.set(MENU_PRESETS, toggle(HIDE_PRESETS, tl!("Show Presets"), tl!("Hide Presets")));
    let save = crate::menus::enabled(app, "gradient.presets.save");
    states.set(MENU_SAVE_PRESET, CommandState::new().title(tl!("Save Gradient Preset…")).enabled(save));
    let delete = app.session.active_saved_gradient_preset().is_some();
    states.set(MENU_DELETE_PRESET, CommandState::new().title(tl!("Delete Gradient Preset")).enabled(delete));
}

/// Run the panel menu's row `id`; `None` for an id that is not this panel's.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, _params: &Value) -> Option<Result<Value, String>> {
    match id {
        MENU_OPTIONS | MENU_PRESETS => {
            let key = if id == MENU_OPTIONS { HIDE_OPTIONS } else { HIDE_PRESETS };
            let hide = !part_hidden(app, key);
            set_part_hidden(app, key, hide);
        }
        MENU_ADD_TO_SWATCHES => {
            let outcome = current(app).ok_or_else(|| tl!("No gradient to save").to_owned()).and_then(|g| save_to_swatches(app, &g));
            return Some(outcome.map(|()| Value::Null));
        }
        MENU_REVERSE => edit(app, json!({"reverse": true}), Live::Released),
        MENU_RESET => set_stops(app, &Gradient::default().stops, None, Live::Released),
        MENU_SAVE_PRESET => {
            let name = app.session.next_gradient_preset_name();
            let p = json!({"command": "gradient.presets.save", "label": "Gradient Preset", "params": {"name": name}});
            return Some(app.run("ui.paramDialog", p));
        }
        // Deletes the saved preset the gradient behind the active proxy is.
        MENU_DELETE_PRESET => return Some(app.run("gradient.presets.delete", json!({}))),
        _ => return None,
    }
    Some(Ok(Value::Null))
}

#[cfg(test)]
mod tests;
