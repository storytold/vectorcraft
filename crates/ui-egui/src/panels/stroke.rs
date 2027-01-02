//! Stroke panel: the weight field, the framework stroke editor (cap, corner, align, dashes), arrowheads with
//! rendered previews, arrow scale and align, width profiles.
// PLAN: import paths of craft_ui / craft_draw items are assumed from the crates' own module layout (craft_draw is
// not yet a dependency of ui-egui; its owner adds it to Cargo.toml).

use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::LazyLock;

use profile_picker::{ProfileAction, ProfileActions, ProfileOption, ProfileSample, ProfileSelect};
use vectorcraft_ui_dialogs::panels::stroke::profile_picker;

use craft::behavior::{CancelReason, Codec, ColumnWidth, EditEvent, EditEvents, GestureId, IconId, Mixed, NumberCodec};
use craft::draw::ui::stroke::{self as draw, StrokeEditor, StrokeField, StrokeSections};
use craft::keymap::CommandRef;
use craft::ui::buttons::IconButton;
use craft::ui::choice::Segmented;
use craft::ui::contract::{
    Bind, Entry, FieldLabelRole, Inner, LeastWidth, Props as _, Show as _, ShowContainer as _, SideLabel, Sizing, TooltipSpec,
};
use craft::ui::display::Divider;
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout_components::{Grid, Row, Stack};
use craft::ui::list::{ChosenOption, ThumbAspect, ThumbSize};
use craft::ui::menu::PanelRow;
use craft::ui::pickers::Select;
use craft::ui::popover::Popover;
use craft::ui::primitives::{ContentPainterCx, Revision, ThumbPaint, ThumbRender, ThumbRequest, ThumbSource, ThumbnailOptions, Thumbnails};
use craft::ui::runtime::commands::{CommandState, CommandStates};
use craft::ui::runtime::env::{LengthUnits, UnitKind, with_values};
use craft::ui::style::DataColor;
use craft::ui::text::{LinkMode, LinkedFields};
use craft::ui::text::{NumberField, NumberOutput, NumberPick, StepArrows};
use egui::{Rect, Response, Ui, pos2};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{
    Appearance, ArrowAlign, Arrowhead, Dash, Document, LineCap, LineJoin, Node, NodeId, StrokeAlign, StrokeLayer, Unit, WidthProfile,
};
use vectorcraft_engine::inspect::StrokeMixed;
use vectorcraft_tools::PaintDefaults;

use super::{Live, character, current_stroke, live_run, stroke_mixed};
use crate::VectorcraftApp;
// PLAN: assumed `crate::edits::{apply_edits, EditPath}` (wg.A16).
use crate::edits::{EditPath, apply_event, apply_number, blank_commit, restart_scope};

/// The Arrowheads row's columns: the start and end heads share the width, and Swap keeps its own.
const ARROWHEAD_COLUMNS: [ColumnWidth; 3] = [ColumnWidth::fill(1.0), ColumnWidth::fill(1.0), ColumnWidth::Content];

/// The width and height ratio of an arrowhead picture on a closed Arrowheads field, which shows the picture alone.
const ARROWHEAD_ASPECT: (u16, u16) = (2, 1);

/// The key of [`StrokePanel::brushed`]: (document uid, revision, active Appearance row).
type BrushedKey = (u64, u64, Option<usize>);

#[derive(Clone, Debug, Default)]
struct FieldGesture {
    held: Option<(EditTarget, EditTarget)>,
    serial: u64,
}

impl FieldGesture {
    /// Ends the gesture if it edits the closed document `uid`.
    fn forget_document(&mut self, uid: u64) {
        if let Some((start, last)) = &self.held
            && [start, last].into_iter().any(|target| target.as_ref().is_some_and(|target| target.doc == uid))
        {
            self.held = None;
            self.serial = self.serial.wrapping_add(1);
        }
    }
}

/// Global Edit members in propagation order, with the transforms that place each member.
type GlobalEditTarget = Option<Vec<(NodeId, [u64; 6])>>;

/// What the Stroke panel remembers between frames; `UiState::stroke_panel` holds it.
#[derive(Clone, Debug, Default)]
pub(crate) struct StrokePanel {
    /// Hide Options: only the weight shows.
    pub hide_options: bool,
    /// The pattern and corner alignment of the dashes last turned off, for turning them back on.
    pub dash_last: Option<(Vec<f64>, bool)>,
    /// The two arrowhead scales move together.
    pub scale_linked: bool,
    /// The cache of [`brush_keeps_size`], keyed by (document uid, revision, active Appearance row).
    pub brushed: Option<(BrushedKey, Option<bool>)>,
    /// The cache of [`selected_strokes_flip`], with the same key.
    flips: Option<(BrushedKey, Option<bool>)>,
    /// The running gesture of a Stroke panel control that edits the strokes in an undo scope.
    pub control_gesture: Option<ControlGesture>,
    /// A Profile list gesture runs that no document's edit scope holds: the last document closed under it, or it began
    /// with no document open.
    profile_orphaned: bool,
    /// The key of the Profile select. A document opened after [`Self::profile_orphaned`] changes it, which closes the
    /// list and drops the gesture.
    profile_generation: u64,
    /// The editor gesture's starting target and targeting state.
    editor_gesture: FieldGesture,
    /// The arrow scale gesture's starting target and targeting state.
    scale_gesture: FieldGesture,
    /// The starting target and targeting state of the panel's weight field.
    weight_gesture: FieldGesture,
    /// The same of the weight field in the Control bar.
    bar_weight_gesture: FieldGesture,
    /// The same of the weight field in the Properties panel.
    properties_weight_gesture: FieldGesture,
}

impl StrokePanel {
    /// Ends the gestures of the fields that edit the closed document `uid`.
    pub(crate) fn forget_document(&mut self, uid: u64) {
        for gesture in [
            &mut self.editor_gesture,
            &mut self.scale_gesture,
            &mut self.weight_gesture,
            &mut self.bar_weight_gesture,
            &mut self.properties_weight_gesture,
        ] {
            gesture.forget_document(uid);
        }
    }

    /// The gesture of the weight field at `place`.
    fn weight_gesture(&mut self, place: WeightPlace) -> &mut FieldGesture {
        match place {
            WeightPlace::Panel => &mut self.weight_gesture,
            WeightPlace::Bar => &mut self.bar_weight_gesture,
            WeightPlace::Properties => &mut self.properties_weight_gesture,
        }
    }
}

/// Where a weight field shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WeightPlace {
    /// The Stroke panel, or its body in a pop-up, whose gestures [`PopupView`] holds.
    Panel,
    /// The Control bar.
    Bar,
    /// The Properties panel.
    Properties,
}

/// The Stroke panel's settings in a pop-up ([`super::popup_view`]), with the gestures of the fields drawn there.
/// While its options are hidden, the panel drops the gestures of its own option fields and keeps that of its weight
/// field, which it still shows.
#[derive(Clone, Debug, Default)]
pub(crate) struct PopupView {
    hide_options: bool,
    editor_gesture: FieldGesture,
    scale_gesture: FieldGesture,
    weight_gesture: FieldGesture,
}

impl PopupView {
    /// Ends the gestures of the pop-up's fields that edit the closed document `uid`.
    pub(crate) fn forget_document(&mut self, uid: u64) {
        for gesture in [&mut self.editor_gesture, &mut self.scale_gesture, &mut self.weight_gesture] {
            gesture.forget_document(uid);
        }
    }

    /// Exchanges the settings with those of `panel`.
    pub(crate) fn exchange(&mut self, panel: &mut StrokePanel) {
        std::mem::swap(&mut self.hide_options, &mut panel.hide_options);
        std::mem::swap(&mut self.editor_gesture, &mut panel.editor_gesture);
        std::mem::swap(&mut self.scale_gesture, &mut panel.scale_gesture);
        std::mem::swap(&mut self.weight_gesture, &mut panel.weight_gesture);
    }
}

/// The stroke a weight edit goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WeightTarget {
    /// The stroke the panels show, or the next object's with nothing selected.
    Shown,
    /// The Appearance panel's stroke row at this item index.
    Item(usize),
}

/// Stroke weight dropdown presets in points, from the ladder of `unit` (Units > Stroke): each
/// unit has its own ladder of round values in that unit, so the dropdown reads `0.25 mm`, not the
/// `0.088 mm` a converted pt ladder gives. Feet, yards and meters, which no stroke is measured
/// in, keep the pt ladder.
pub fn weight_presets(unit: Unit) -> [f64; 22] {
    let native = match unit {
        Unit::Millimeters => MM_PRESETS,
        Unit::Centimeters => CM_PRESETS,
        Unit::Inches => IN_PRESETS,
        Unit::Pixels => PX_PRESETS,
        Unit::Picas => return PC_PRESETS,
        Unit::Points | Unit::FeetInches | Unit::Feet | Unit::Meters | Unit::Yards | Unit::Q | Unit::Ha => return PT_PRESETS,
    };
    native.map(|v| unit.to_pt(v))
}

const PT_PRESETS: [f64; 22] =
    [0.25, 0.5, 0.75, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0, 100.0];
const MM_PRESETS: [f64; 22] = [0.1, 0.25, 0.35, 0.5, 0.75, 1.0, 1.5, 2.0, 2.5, 3.0, 3.5, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 15.0, 20.0, 25.0, 30.0];
const CM_PRESETS: [f64; 22] = [0.01, 0.02, 0.03, 0.05, 0.06, 0.07, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0, 1.5, 2.0, 2.5, 3.0, 4.0, 5.0];
const IN_PRESETS: [f64; 22] =
    [0.0078, 0.0156, 0.0313, 0.0625, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875, 1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 3.5, 4.0, 4.5, 5.0];
const PX_PRESETS: [f64; 22] =
    [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 13.0, 14.0, 15.0, 16.0, 17.0, 18.0, 19.0, 20.0, 30.0, 40.0];
/// The pica ladder (0p1 … 5p) in points, so every entry is an exact pt weight. The dropdown shows
/// them as decimal picas (`0.083 p`) until [`Unit::number`] writes `0p1` notation.
const PC_PRESETS: [f64; 22] =
    [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 15.0, 18.0, 21.0, 24.0, 27.0, 30.0, 33.0, 36.0, 48.0, 60.0];

/// A profile's points as its silhouette: none (the plain bar) for the uniform stroke.
fn silhouette(points: &[(f64, f64, f64)]) -> Option<&[(f64, f64, f64)]> {
    (points != WidthProfile::PRESETS[0].points).then_some(points)
}

/// The Arrowheads Align buttons: (alignment, `stroke.set` value, icon, tooltip).
const ARROW_ALIGN: [(ArrowAlign, &str, &str, &str); 2] = [
    (ArrowAlign::Extend, "extend", "dc-arrow-extend", tl_later!("Tip extends past the end point")),
    (ArrowAlign::Tip, "tip", "dc-arrow-tip", tl_later!("Tip on the end point")),
];

/// Whether any edited stroke has an arrowhead at an end.
fn any_arrowhead(mixed: &StrokeMixed) -> bool {
    mixed.has_arrowhead.0 || mixed.has_arrowhead.1
}

/// Whether the first selected object has no stroke and another selected one has a stroke with an arrowhead. The
/// alignment and the scales of that arrowhead then show no value.
fn head_without_shown_stroke(st: Option<&StrokeLayer>, mixed: &StrokeMixed) -> bool {
    st.is_none() && any_arrowhead(mixed)
}

/// The start and end arrowhead that the selects show, each mixed while the edited strokes differ in it or only an
/// object after the first, which has no stroke, has one there.
fn shown_arrowheads(st: Option<&StrokeLayer>, mixed: &StrokeMixed) -> [Mixed<Option<Arrowhead>>; 2] {
    let start = (mixed.start_arrow, mixed.has_arrowhead.0, st.and_then(|s| s.start_arrow.clone()));
    let end = (mixed.end_arrow, mixed.has_arrowhead.1, st.and_then(|s| s.end_arrow.clone()));
    [start, end].map(|(differs, any, head)| if differs || (any && st.is_none()) { Mixed::Mixed } else { Mixed::Same(head) })
}

/// Which Align button is on (none while the edited strokes differ in it or [`head_without_shown_stroke`] holds), and
/// whether the Align buttons and the Scale fields are usable. Only a stroke with a head can be scaled and aligned: the
/// shown stroke `st`, or another edited one.
fn arrow_align_state(st: Option<&StrokeLayer>, mixed: &StrokeMixed) -> (Mixed<ArrowAlign>, bool) {
    let align = if mixed.arrow_align || head_without_shown_stroke(st, mixed) {
        Mixed::Mixed
    } else {
        Mixed::Same(st.map(|s| s.arrow_align).unwrap_or_default())
    };
    let has_head = any_arrowhead(mixed) || st.is_some_and(|s| s.start_arrow.is_some() || s.end_arrow.is_some());
    (align, has_head)
}

/// The start and end scale that the Scale fields show, each blank while the edited strokes differ in it or
/// [`head_without_shown_stroke`] holds.
fn shown_arrow_scales(st: Option<&StrokeLayer>, mixed: &StrokeMixed) -> [Mixed<Option<f64>>; 2] {
    let (scale, differs) = (st.map_or((100.0, 100.0), |s| s.arrow_scale), mixed.arrow_scale);
    let blank = head_without_shown_stroke(st, mixed);
    [(scale.0, differs.0), (scale.1, differs.1)].map(|(scale, differs)| if differs || blank { Mixed::Mixed } else { Mixed::Same(Some(scale)) })
}

/// The full pattern and alignment the Dashed Line section shows: the stroke's dashes, or with
/// dashes off the last ones turned off (`last`), at first 12 pt dashes fitted to corners.
fn dash_state(dash: Option<&Dash>, last: Option<(Vec<f64>, bool)>) -> (Vec<f64>, bool) {
    match dash {
        Some(d) => (d.pattern.clone(), d.align_corners),
        None => last.unwrap_or((vec![12.0, 12.0], true)),
    }
}

fn arrow_label(a: Option<&Arrowhead>) -> &'static str {
    a.map_or("None", Arrowhead::label)
}

/// The name an arrowhead menu shows for `a`: a built-in head's in the interface language, a
/// custom head's own.
fn arrow_name(a: Option<&Arrowhead>) -> String {
    match a {
        Some(Arrowhead::Custom(c)) => c.name.clone(),
        _ => builtin_arrow_name(arrow_label(a)).to_string(),
    }
}

/// The name the closed arrowhead select shows for `a` when its list does not hold it: the head's own name, or
/// Custom when that name is blank.
fn unlisted_arrow_name(a: Option<&Arrowhead>) -> String {
    let name = arrow_name(a);
    if name.trim().is_empty() { tl!("Custom").to_owned() } else { name }
}

/// A built-in arrowhead's name `label` in the interface language. Its `arrowhead` row comes first,
/// so a name that is also an effect's (Feather) can be translated for each one.
pub(crate) fn builtin_arrow_name(label: &str) -> &str {
    crate::i18n::tr_ctx(crate::i18n::current(), "arrowhead", label)
}

/// The preview cache key of `a`: its name, and for a custom head its art and where the stroke ends.
fn arrow_key(a: Option<&Arrowhead>) -> String {
    match a {
        Some(Arrowhead::Custom(c)) => {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            for s in &c.path.subpaths {
                (s.anchors.len(), s.closed).hash(&mut h);
                for p in s.anchors.iter().flat_map(|a| [a.p, a.h_in, a.h_out]) {
                    (p.x.to_bits(), p.y.to_bits()).hash(&mut h);
                }
            }
            c.stop().to_bits().hash(&mut h);
            format!("custom:{}:{:x}", c.name, h.finish())
        }
        _ => format!("{a:?}"),
    }
}

/// Apply Stroke panel options (`stroke.set` params): while the Type tool edits text, to the
/// selected characters' stroke. An error goes to the status line.
fn set(app: &mut VectorcraftApp, p: Value) {
    if character::text_editing(app).is_some() {
        character::range_style(app, json!({ "strokeOptions": p }));
    } else {
        super::run_or_report(app, "stroke.set", p);
    }
}

/// A running gesture of a Stroke panel control that edits the strokes in an undo scope: a select, a number field of the
/// stroke editor or an arrowhead scale.
#[derive(Clone, Debug)]
pub(crate) struct ControlGesture {
    id: GestureId,
    /// The stroke option the control edits: `profile`, `startArrow`, `endArrow`, `arrowScale`, `miterLimit` or `dash`.
    control: &'static str,
    /// The new-art defaults from before the gesture.
    before: PaintDefaults,
    /// The new-art defaults after the gesture last changed them.
    applied: Option<PaintDefaults>,
    /// Something other than the gesture changed the new-art defaults while it ran.
    moved: bool,
    /// That change was to more than the fill, stroke and weight ([`same_template`]).
    template_moved: bool,
    /// What [`brush_keeps_size`] answered when the gesture began.
    brushed: Option<bool>,
    /// The parts of the new-art stroke's option that the gesture changed.
    edited: EditedParts,
}

impl ControlGesture {
    /// Notes whether something else changed the new-art defaults since the gesture last did. `was` holds them just before
    /// the gesture applies a value.
    fn note_others(&mut self, was: &PaintDefaults) {
        let left = self.applied.as_ref().unwrap_or(&self.before);
        let moved = was != left;
        self.template_moved |= moved && !same_template(was, left);
        self.moved |= moved;
    }

    /// Notes that a value of the gesture turned the new-art defaults `was` into `now`.
    fn note_own(&mut self, was: &PaintDefaults, now: &PaintDefaults) {
        if was != now {
            self.edited.note(&template_stroke(was), &template_stroke(now));
            self.applied = Some(now.clone());
        }
    }
}

/// The parts of a stroke's arrowhead scale and dashes that a gesture changed. A command can change another part of the same
/// option while the gesture runs.
#[derive(Clone, Debug, Default)]
struct EditedParts {
    /// The scale of the start and the end arrowhead.
    scales: (bool, bool),
    /// The places of the changed, added and removed lengths in the dash pattern.
    lengths: BTreeSet<usize>,
    offset: bool,
    align_corners: bool,
}

impl EditedParts {
    /// Adds the parts in which `was` and `now` differ.
    fn note(&mut self, was: &StrokeLayer, now: &StrokeLayer) {
        self.scales.0 |= was.arrow_scale.0 != now.arrow_scale.0;
        self.scales.1 |= was.arrow_scale.1 != now.arrow_scale.1;
        let (was, now) = (was.dash.clone().unwrap_or_default(), now.dash.clone().unwrap_or_default());
        let (old, new) = (&was.pattern, &now.pattern);
        self.lengths.extend((0..old.len().max(new.len())).filter(|&at| old.get(at) != new.get(at)));
        self.offset |= was.offset != now.offset;
        self.align_corners |= was.align_corners != now.align_corners;
    }

    /// Puts the changed parts of `dash` that are still as in `last`, the gesture's last dashes, back to those in `held`, the
    /// dashes from before it. A length that the gesture added stays when one of a command comes after it. The lengths that the
    /// gesture removed from the end come back unless a command changed how many there are. Dashed lengths stay as they are
    /// when the lengths put back would mix with a command's to a pattern that draws solid.
    fn restore_dash(&self, dash: &mut Dash, last: &Dash, held: &Dash) {
        let mut mixed = Dash { pattern: dash.pattern.clone(), ..*dash };
        for at in (held.pattern.len()..dash.pattern.len()).rev() {
            if !self.lengths.contains(&at) || dash.pattern.get(at) != last.pattern.get(at) {
                break;
            }
            mixed.pattern.truncate(at);
        }
        if dash.pattern.len() == last.pattern.len() {
            let after = held.pattern.iter().enumerate().skip(last.pattern.len());
            mixed.pattern.extend(after.take_while(|(at, _)| self.lengths.contains(at)).map(|(_, length)| *length));
        }
        for &at in &self.lengths {
            if let (Some(length), Some(last), Some(held)) = (mixed.pattern.get_mut(at), last.pattern.get(at), held.pattern.get(at))
                && *length == *last
            {
                *length = *held;
            }
        }
        if mixed.is_drawn() || !dash.is_drawn() || mixed.pattern == held.pattern {
            dash.pattern = mixed.pattern;
        }
        if self.offset && dash.offset == last.offset {
            dash.offset = held.offset;
        }
        if self.align_corners && dash.align_corners == last.align_corners {
            dash.align_corners = held.align_corners;
        }
    }
}

/// The top stroke of the new-art template `p` holds, in use or not, or a new stroke without one.
fn template_stroke(p: &PaintDefaults) -> StrokeLayer {
    p.appearance.as_ref().and_then(Appearance::stroke).cloned().unwrap_or_else(|| StrokeLayer::new(Paint::None, 1.0))
}

/// The top stroke of the new-art template `p` holds, in use or not.
fn template_stroke_mut(p: &mut PaintDefaults) -> Option<&mut StrokeLayer> {
    p.appearance.as_mut().and_then(Appearance::stroke_mut)
}

/// Whether `a` and `b` differ in nothing but their fill, stroke and stroke weight, which a template of new art's own
/// holds too.
fn same_template(a: &PaintDefaults, b: &PaintDefaults) -> bool {
    let mut a = PaintDefaults { fill: b.fill.clone(), stroke: b.stroke.clone(), places: b.places, stroke_width: b.stroke_width, ..a.clone() };
    if let (Some(st), Some(other)) = (template_stroke_mut(&mut a), b.appearance.as_ref().and_then(Appearance::stroke)) {
        st.width = other.width;
    }
    a == *b
}

/// Puts back the new-art defaults that the canceled `gesture` changed: all of them while they are still as the gesture
/// left them; all but the fill, stroke and weight while only those changed otherwise, so a look inherited from a
/// selection comes back; else only the option of the new-art stroke that the control edits, and that only while it still
/// holds the gesture's value. Of the arrowhead scales and the dashes, each part that the gesture changed comes back on its
/// own ([`EditedParts`]). A template that replaced one inherited from a selection takes none of the inherited one's options.
fn restore_defaults(paint: &mut PaintDefaults, gesture: &ControlGesture) {
    let Some(applied) = &gesture.applied else { return };
    let before = &gesture.before;
    let replaced = before.inherited && !paint.inherited;
    if !gesture.moved && *paint == *applied {
        *paint = before.clone();
        return;
    }
    if !gesture.template_moved && same_template(paint, applied) {
        let weight = template_stroke_mut(paint).map(|st| st.width);
        *paint = PaintDefaults {
            fill: paint.fill.clone(),
            stroke: paint.stroke.clone(),
            places: paint.places,
            stroke_width: paint.stroke_width,
            patterns: std::mem::take(&mut paint.patterns),
            ..before.clone()
        };
        // An inherited template that new art's own had replaced keeps its own weight.
        if !replaced && let (Some(st), Some(weight)) = (template_stroke_mut(paint), weight) {
            st.width = weight;
        }
        return;
    }
    // A template without a stroke from before gives a new stroke's option.
    let held = template_stroke(before);
    let old = if replaced { StrokeLayer::new(Paint::None, 1.0) } else { held.clone() };
    let (Some(last), Some(st)) = (applied.appearance.as_ref().and_then(Appearance::stroke), template_stroke_mut(paint)) else { return };
    let edited = &gesture.edited;
    // A scale that still is the one of a replaced template becomes that of a new stroke.
    let scale = |now: &mut f64, edited: bool, last: f64, held: f64, old: f64| {
        if (edited && *now == last) || *now == held {
            *now = old;
        }
    };
    match gesture.control {
        "profile" if st.profile == last.profile => st.profile = old.profile,
        "startArrow" if st.start_arrow == last.start_arrow => st.start_arrow = old.start_arrow,
        "endArrow" if st.end_arrow == last.end_arrow => st.end_arrow = old.end_arrow,
        "arrowScale" => {
            scale(&mut st.arrow_scale.0, edited.scales.0, last.arrow_scale.0, held.arrow_scale.0, old.arrow_scale.0);
            scale(&mut st.arrow_scale.1, edited.scales.1, last.arrow_scale.1, held.arrow_scale.1, old.arrow_scale.1);
        }
        "miterLimit" if st.miter_limit == last.miter_limit => st.miter_limit = old.miter_limit,
        "dash" => {
            if let (Some(dash), Some(last), Some(held)) = (&mut st.dash, &last.dash, &held.dash) {
                edited.restore_dash(dash, last, held);
            } else if st.dash == last.dash {
                st.dash.clone_from(&held.dash);
            }
            if st.dash == held.dash {
                st.dash = old.dash;
            }
        }
        _ => {}
    }
}

/// Applies `events` of a Stroke panel control through `apply`, each as [`apply_control_event`] does.
fn apply_control<V: Clone>(app: &mut VectorcraftApp, control: &'static str, events: &EditEvents<V>, mut apply: impl FnMut(&mut VectorcraftApp, &V)) {
    for event in events {
        apply_control_event(app, control, event, &mut apply);
    }
}

/// Applies one event of the Stroke panel control that edits the stroke option `control` through `apply`. Each row the
/// keys preview in a list, each digit typed and each step of a scrub is applied, and the gesture is one undo step. A
/// cancel takes back what the gesture applied to the document and to the new-art defaults ([`restore_defaults`]), so a
/// value no row lists comes back too. A cancel whose reason reports `document_moved()` keeps both, and so does the cancel
/// of a gesture that another edit has settled ([`crate::edits::settle_other_preview`]).
fn apply_control_event<V: Clone>(
    app: &mut VectorcraftApp,
    control: &'static str,
    event: &EditEvent<V>,
    apply: &mut impl FnMut(&mut VectorcraftApp, &V),
) {
    let id = event.id();
    let settled = id.is_some_and(|id| app.settled_previews.contains(&id));
    match event {
        EditEvent::Begin { id, .. } => {
            let shown = current_stroke(app);
            let brushed = brush_keeps_size(app, shown.as_ref());
            let before = app.session.paint.clone();
            app.ui.stroke_panel.control_gesture = Some(ControlGesture {
                id: *id,
                control,
                before,
                applied: None,
                moved: false,
                template_moved: false,
                brushed,
                edited: EditedParts::default(),
            });
        }
        EditEvent::Commit { id, .. } if app.ui.stroke_panel.control_gesture.as_ref().is_some_and(|gesture| gesture.id == *id) => {
            app.ui.stroke_panel.control_gesture = None;
        }
        _ => {}
    }
    apply_event(app, event, &EditPath::Scope, &mut |app, value: &V, _| {
        let was = app.session.paint.clone();
        if let Some(gesture) = app.ui.stroke_panel.control_gesture.as_mut().filter(|gesture| Some(gesture.id) == id) {
            gesture.note_others(&was);
        }
        apply(app, value);
        if let Some(gesture) = app.ui.stroke_panel.control_gesture.as_mut().filter(|gesture| Some(gesture.id) == id) {
            gesture.note_own(&was, &app.session.paint);
        }
    });
    if let EditEvent::Cancel { id, reason, .. } = event
        && let Some(gesture) = app.ui.stroke_panel.control_gesture.take_if(|gesture| gesture.id == *id)
        && !settled
        && !reason.document_moved()
    {
        restore_defaults(&mut app.session.paint, &gesture);
    }
}

/// Takes back what gesture `id` of a Stroke panel field has applied, for a field that is blank while it is typed in: the
/// strokes and the new-art defaults are as they were when the gesture began, and the gesture goes on.
fn take_back_control(app: &mut VectorcraftApp, id: GestureId) {
    if restart_scope(app, id)
        && let Some(gesture) = app.ui.stroke_panel.control_gesture.as_ref().filter(|gesture| gesture.id == id)
    {
        restore_defaults(&mut app.session.paint, gesture);
    }
}

/// A gesture of the Stroke panel select for the stroke option `control` is running: begun, and neither ended nor dropped
/// with its undo step.
fn select_running(app: &VectorcraftApp, control: &str) -> bool {
    app.ui.stroke_panel.control_gesture.as_ref().is_some_and(|gesture| gesture.control == control && app.edit_scopes.contains_key(&gesture.id))
}

/// The weight the Stroke panel, Control bar and Properties panel show: blank where the selected
/// objects differ, the default for new art without a stroke.
pub(crate) fn shown_weight(app: &VectorcraftApp, st: Option<&StrokeLayer>, mixed: &StrokeMixed) -> Option<f64> {
    (!mixed.weight).then(|| st.map_or(app.session.paint.stroke_width, |s| s.width))
}

/// The style the stroke editor shows for `st` (the defaults without a stroke). Dashes count document units, so the
/// pattern is the stroke's own numbers.
pub(crate) fn style_of(st: Option<&StrokeLayer>) -> draw::StrokeStyle {
    let base = draw::StrokeStyle { dash_unit: draw::DashUnit::Document, ..Default::default() };
    let Some(s) = st else { return base };
    let (dashes, offset, corners) =
        s.dash.as_ref().map_or((vec![], 0.0, false), |d| (d.pattern.iter().map(|v| *v as f32).collect(), d.offset, d.align_corners));
    draw::StrokeStyle {
        width: s.width as f32,
        align: match s.align {
            StrokeAlign::Center => draw::StrokeAlign::Center,
            StrokeAlign::Inside => draw::StrokeAlign::Inside,
            StrokeAlign::Outside => draw::StrokeAlign::Outside,
        },
        cap: match s.cap {
            LineCap::Butt => draw::LineCap::Butt,
            LineCap::Round => draw::LineCap::Round,
            LineCap::Square => draw::LineCap::Square,
        },
        join: match s.join {
            LineJoin::Miter => draw::LineJoin::Miter,
            LineJoin::Round => draw::LineJoin::Round,
            LineJoin::Bevel => draw::LineJoin::Bevel,
        },
        miter_limit: s.miter_limit as f32,
        dashes,
        dash_offset: offset as f32,
        dash_align: if corners { draw::DashAlign::Corners } else { draw::DashAlign::Exact },
        ..base
    }
}

/// The editor's mixed flags for the engine's. Offset and alignment are kept per stroke by the command, so only the
/// pattern is ever shown as mixed.
fn mixed_of(m: &StrokeMixed) -> draw::StrokeMixed {
    let mut mixed = draw::StrokeMixed::default();
    (mixed.align, mixed.cap, mixed.join, mixed.miter_limit, mixed.dashes) = (m.align, m.cap, m.join, m.miter_limit, m.dash);
    mixed
}

/// A style number as the document's number, without the `f32` noise (`0.1` stays `0.1`).
fn num(v: f32) -> f64 {
    (f64::from(v) * 1e4).round() / 1e4
}

/// The `stroke.set` params of an edit of `field` that turned `old` into `new`: only what the field changes, so
/// each selected stroke keeps its other options (its dash offset and alignment included).
pub(crate) fn params_of(old: &draw::StrokeStyle, new: &draw::StrokeStyle, field: StrokeField) -> Value {
    let dash = if new.dashes.is_empty() { Value::Null } else { json!(new.dashes.iter().map(|v| num(*v)).collect::<Vec<_>>()) };
    let corners = new.dash_align == draw::DashAlign::Corners;
    match field {
        StrokeField::Align => json!({"align": new.align}),
        StrokeField::Cap => json!({"cap": new.cap}),
        StrokeField::Join => json!({"join": new.join}),
        StrokeField::MiterLimit => json!({"miterLimit": num(new.miter_limit).clamp(1.0, 500.0)}),
        StrokeField::Dashed => json!({"dash": dash, "alignDashes": corners}),
        StrokeField::Dash(_) => json!({"dash": dash}),
        StrokeField::DashOffset => json!({"dashOffset": num(new.dash_offset)}),
        StrokeField::DashAlign => json!({"alignDashes": corners}),
        StrokeField::Preset if old.dash_align != new.dash_align => json!({"dash": dash, "alignDashes": corners}),
        StrokeField::Preset => json!({"dash": dash}),
        // The panel shows no opacity row.
        _ => json!({}),
    }
}

/// Sends an editor edit of `field` (`old` to `new`) to the strokes. Turning dashes off remembers the pattern; turning
/// them on brings back the remembered one, or 12 pt dashes fitted to corners.
fn apply_style(app: &mut VectorcraftApp, old: &draw::StrokeStyle, mut new: draw::StrokeStyle, field: StrokeField) {
    if matches!(field, StrokeField::Dashed) {
        if old.dashes.is_empty() {
            let (pattern, corners) = dash_state(None, app.ui.stroke_panel.dash_last.clone());
            new.dashes = pattern.iter().map(|v| *v as f32).collect();
            new.dash_align = if corners { draw::DashAlign::Corners } else { draw::DashAlign::Exact };
        } else {
            let pattern = old.dashes.iter().map(|v| f64::from(*v)).collect();
            app.ui.stroke_panel.dash_last = Some((pattern, old.dash_align == draw::DashAlign::Corners));
            new.dashes.clear();
        }
    }
    let params = params_of(old, &new, field);
    if params.as_object().is_some_and(|o| !o.is_empty()) {
        set(app, params);
    }
}

/// The unit a weight shows in. Feet, yards and meters, which no stroke is measured in, show points like the ladder.
fn shown_kind(unit: Unit) -> UnitKind {
    match unit {
        Unit::Millimeters => UnitKind::Millimetres,
        Unit::Centimeters => UnitKind::Centimetres,
        Unit::Inches => UnitKind::Inches,
        Unit::Pixels => UnitKind::Pixels,
        Unit::Picas => UnitKind::Picas,
        _ => UnitKind::Points,
    }
}

/// A weight ladder: its stops in points and the rows of the presets list.
struct Ladder {
    stops: Vec<f64>,
    rows: Vec<Entry<NumberPick>>,
}

/// Every unit a stroke can show in, with its ladder.
static LADDERS: LazyLock<Vec<(Unit, Ladder)>> = LazyLock::new(|| {
    use Unit::*;
    [Millimeters, Centimeters, Inches, Pixels, Picas, Points]
        .into_iter()
        .map(|unit| {
            let stops = weight_presets(unit).to_vec();
            let rows = stops.iter().map(|pt| Entry::new(NumberPick::Number(*pt), unit.format(*pt))).collect();
            (unit, Ladder { stops, rows })
        })
        .collect()
});

/// The stops a blank weight steps through, in points: it steps from the first.
static BLANK_WEIGHT_STOPS: [f64; 2] = [0.25, 0.5];

/// The weight field (Stroke panel, Control bar, Properties panel): Units > Stroke, the presets list, step arrows and
/// scrubbing by its label, blank when mixed. A plain step stops at the next distinct preset or grid point. Shift or
/// Page steps the grid by ten. The field makes room for the widest weight in the shown unit, such as "352.7778 mm".
// PLAN: the sheet names `NumberField<'static, f64>`; `NumberField::length` takes `Option<f64>`.
pub(crate) fn weight_number(app: &VectorcraftApp, weight: Option<f64>, target: &EditTarget) -> NumberField<'static> {
    let field = steps_weight(app, weight, target, None).sizing(Sizing::Content);
    match weight_ladder(app) {
        Some(l) => field.presets(&l.rows),
        None => field,
    }
}

/// The document edit state and session destination before a preview.
/// A field drops its unfinished value when either changes.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub(crate) struct Target {
    /// The document.
    doc: u64,
    /// How many times File > Revert replaced the document's content.
    reverts: u64,
    /// The revision of the document that the next preview builds on.
    revision: u64,
    /// The pre-preview new-art paint state.
    new_art: u64,
    /// Whether new art uses a basic appearance.
    new_art_basic: bool,
    /// The selected objects and subjects, in targeting order.
    objects: Vec<NodeId>,
    subjects: Vec<NodeId>,
    /// The active appearance row.
    row: Option<usize>,
    /// The selected object inside a dynamic symbol instance: its instance and path through the symbol's art.
    symbol_part: Option<(NodeId, Vec<u32>)>,
    /// Whether the Live Paint Bucket's stroke is edited.
    bucket: bool,
    /// The type object the Type tool edits and the characters it has selected. `None` characters is a caret, where an
    /// edit changes the whole object's text wherever the caret is.
    characters: Option<(NodeId, Option<(usize, usize)>)>,
    /// The frame ids in thread order when the Type tool has selected the whole story.
    story: Option<Vec<NodeId>>,
    /// The members and placement transforms used to propagate Global Edit changes.
    global_edit: GlobalEditTarget,
    /// Distinguishes a canceled gesture from a replacement with the same starting content.
    gesture: u64,
}

/// The edit target of the Stroke panel's fields, `None` without a document.
pub(crate) type EditTarget = Option<Target>;

/// The [`EditTarget`] of the active document.
pub(crate) fn edit_target(app: &VectorcraftApp, _ctx: &egui::Context) -> EditTarget {
    let st = app.session.active()?;
    Some(Target {
        doc: st.uid,
        reverts: st.reverts,
        revision: st.interaction.as_ref().map_or(st.revision, |it| it.revision),
        new_art: if may_edit_new_art(app) {
            paint_digest(vectorcraft_engine::inspect::new_art_paint_before_preview(&app.session))
        } else {
            vectorcraft_engine::inspect::new_art_paint_before_preview(&app.session).stroke_width.to_bits()
        },
        new_art_basic: app.session.prefs.new_art_basic,
        objects: st.selection.objects.clone(),
        subjects: st.selection.subjects().to_vec(),
        row: app.session.appearance_item(),
        symbol_part: st.selection.symbol_part.as_ref().map(|part| (part.instance, part.path.clone())),
        bucket: app.session.tool_paints(true),
        characters: character::text_editing(app).map(|(id, start, end)| (id, (start != end).then_some((start, end)))),
        story: character::text_story(app),
        global_edit: st.global_edit.as_ref().map(|ge| ge.members.iter().map(|(id, xf)| (*id, xf.as_coeffs().map(f64::to_bits))).collect()),
        gesture: 0,
    })
}

pub(crate) fn target_key(target: &EditTarget) -> u64 {
    let mut hasher = DefaultHasher::new();
    target.hash(&mut hasher);
    hasher.finish()
}

/// Whether the fields can edit the new-art paint. A selected path the Stroke panel edits directly
/// (not a guide, a clipping path or a Live Paint part) is always a target, so with one selected
/// the fields edit objects and the target skips formatting the new-art paint.
fn may_edit_new_art(app: &VectorcraftApp) -> bool {
    use vectorcraft_tools::builder::{SOURCES_NAME, is_live_paint};
    let Some(st) = app.session.active() else { return true };
    if app.session.tool_paints(true) {
        return true;
    }
    let d = &st.doc;
    let edited_path = |id: NodeId| {
        d.node(id).is_some_and(|n| matches!(n.kind, vectorcraft_doc::NodeKind::Path { guide: false, clipping: false, .. }) && !n.is_ruler_guide())
            && d.parent_of(id).and_then(|p| d.node(p)).is_none_or(|p| !is_live_paint(p) && p.name.as_deref() != Some(SOURCES_NAME))
    };
    !st.selection.objects.iter().any(|id| edited_path(*id))
}

pub(crate) fn paint_digest(paint: &impl std::fmt::Debug) -> u64 {
    use std::fmt::Write as _;

    struct HashSink(DefaultHasher);
    impl std::fmt::Write for HashSink {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            self.0.write(s.as_bytes());
            Ok(())
        }
    }

    let mut sink = HashSink(DefaultHasher::new());
    let _ = write!(sink, "{paint:?}");
    sink.0.finish()
}

/// [`weight_number`] without the presets list. A plain step skips a preset with the current display text. Fine steps
/// compare the underlying point values.
pub(crate) fn steps_weight(
    app: &VectorcraftApp,
    weight: Option<f64>,
    target: &impl egui::AsIdSalt,
    compact_decimals: Option<fn(f64, f64) -> usize>,
) -> NumberField<'static> {
    let unit = app.session.stroke_unit();
    let shown = shown_kind(unit);
    let lengths = crate::fields::bare_points(LengthUnits::new(UnitKind::Points, shown, 72.0), app.session.prefs.numbers_without_units_are_points);
    let ladder = weight_ladder(app);
    let field = NumberField::length(tl!("Weight"), Bind::given(weight), lengths)
        .range(0.0..=1000.0)
        .step_arrows(StepArrows::Leading)
        .scrub_by_label()
        .edit_target(target);
    let step_unit = if shown == UnitKind::Points { Unit::Points } else { unit };
    let one_point = step_unit.from_pt(1.0);
    let compact_decimals = compact_decimals.filter(|_| weight.is_some()).map(|decimals| move |shown| decimals(shown, one_point));
    let field = match (weight, compact_decimals) {
        (Some(pt), Some(decimals)) => field.max_decimals(decimals(step_unit.from_pt(pt))).scrub_decimals(8),
        _ => field,
    };
    // The stepper steps the number the field shows; the ladders are in points.
    let in_points = move |stops: &'static [f64], blank: bool| {
        // The unit and locale are the same for both values, so compare their numbers in the codec's default locale.
        let step = crate::fields::stops_stepper(1.0, stops, move |pt| {
            if let Some(decimals) = compact_decimals {
                let shown = step_unit.from_pt(pt);
                NumberCodec::new(Default::default(), decimals(shown)).format(&Some(shown))
            } else {
                step_unit.format(pt)
            }
        });
        move |from: f64, direction: i32, scale: f64| {
            let from = if blank { stops[0] } else { step_unit.to_pt(from) };
            let next = if scale < 1.0 {
                crate::fields::step_through(from, scale, f64::from(direction), stops, |a, b| (a - b).abs() <= scale * 1e-6)
            } else {
                step(from, direction, scale)
            };
            step_unit.from_pt(next)
        }
    };
    match ladder {
        // A blank weight (the selected objects differ) steps in points from 0.25 pt, whatever the unit's ladder: up
        // gives 0.5 pt, down 0 pt (#5349).
        Some(_) if weight.is_none() => field.stepper(in_points(&BLANK_WEIGHT_STOPS, true)),
        Some(l) => field.stepper(in_points(&l.stops, false)),
        None => field,
    }
}

/// The ladder of the stroke unit the session shows, or of points.
fn weight_ladder(app: &VectorcraftApp) -> Option<&'static Ladder> {
    let unit = app.session.stroke_unit();
    LADDERS.iter().find(|(u, _)| *u == unit).or_else(|| LADDERS.iter().find(|(u, _)| *u == Unit::Points)).map(|(_, l)| l)
}

/// Sends a weight edit of `out` to `target`: a scrub or slider drag is one undo step, a typed, stepped or picked
/// value commits at once, and while the Type tool edits text the weight goes to the selected characters.
pub(crate) fn apply_weight(app: &mut VectorcraftApp, out: &NumberOutput, target: WeightTarget) {
    apply_number(app, &out.edit, |app, w, phase| match target {
        WeightTarget::Shown if character::text_editing(app).is_some() => {
            if matches!(phase, Live::Released) {
                set(app, json!({"weight": w}));
            }
        }
        WeightTarget::Shown => live_run(app, tl!("Stroke Weight"), "stroke.set", json!({"weight": w}), phase),
        WeightTarget::Item(index) => {
            let params = super::appearance::aligned(app, json!({"index": index, "weight": w}));
            live_run(app, tl!("Stroke Weight"), "appearance.setItem", params, phase);
        }
    });
}

/// The weight field in a row labelled `label` with the side label `side`: the field response and the output of
/// the number field when the row's body ran. The field's gesture is the one kept for `place`.
fn weight_row(
    app: &mut VectorcraftApp,
    ui: &mut Ui,
    label: &'static str,
    side: SideLabel,
    weight: Option<f64>,
    place: WeightPlace,
) -> Inner<Response, NumberOutput> {
    let mut gesture = app.ui.stroke_panel.weight_gesture(place).clone();
    let target = gesture_target(&mut gesture, edit_target(app, ui.ctx()));
    let field = Field::new(label).side(side).id_salt("weight").sizing(Sizing::Content).show(ui, |ui, _| weight_number(app, weight, &target).show(ui));
    if let Some(out) = &field.inner
        && !out.edit.events.is_empty()
    {
        apply_weight(app, out, WeightTarget::Shown);
        remember_weight_target(&mut gesture, &target, &out.edit.events, edit_target(app, ui.ctx()));
    }
    if !super::measuring(ui) {
        *app.ui.stroke_panel.weight_gesture(place) = gesture;
    }
    field
}

/// The field's own committed revision still belongs to the same edit destination. Retain its
/// key until outside artwork or selection changes; otherwise a finished wheel run appears to the
/// shared input as a changed target and its following wheel turns are blocked.
fn remember_weight_target<T>(gesture: &mut FieldGesture, target: &EditTarget, events: &craft::behavior::EditEvents<T>, produced: EditTarget) {
    for event in events.iter() {
        match event {
            EditEvent::Begin { .. } | EditEvent::Update { .. } | EditEvent::Commit { .. } | EditEvent::Set { .. } => {
                gesture.held = Some((target.clone(), produced.clone()));
            }
            EditEvent::Cancel { .. } => gesture.held = None,
            _ => {}
        }
    }
}

/// The weight field whose link side label (`label`: the Control bar's "Stroke:", the Properties panel's "Stroke")
/// opens the Stroke panel in a popover anchored to it, and whose drag scrubs the weight. The field keeps its name,
/// Weight: the label beside the Stroke chip says which paint it is the weight of. The popover's body is a dock column
/// wide, as the docked panel is, so the arrowhead row that fills the width does not widen it (#11320). Returns whether
/// the popover is open after this pass.
pub(crate) fn link_field(app: &mut VectorcraftApp, ui: &mut Ui, label: &'static str, weight: Option<f64>) -> bool {
    link_field_for(app, ui, label, weight, false)
}

pub(super) fn properties_link_field(app: &mut VectorcraftApp, ui: &mut Ui, label: &'static str, weight: Option<f64>) -> bool {
    link_field_for(app, ui, label, weight, true)
}

fn link_field_for(app: &mut VectorcraftApp, ui: &mut Ui, label: &'static str, weight: Option<f64>, properties: bool) -> bool {
    let side = SideLabel::new().scrub(true).link().role(FieldLabelRole::Describes).tooltip(TooltipSpec::new(tl!("Stroke options")));
    let place = if properties { WeightPlace::Properties } else { WeightPlace::Bar };
    let field = weight_row(app, ui, label, side, weight, place);
    let mut open = if properties { app.ui.properties_panel.stroke_popover_open } else { app.ui.bar_popovers.stroke };
    if let Some(out) = field.inner {
        open ^= out.link;
    }
    Popover::new(tl!("Stroke"), Bind::bound(&mut open)).opened_by(&field.output).show(ui, |ui, _| {
        Stack::new().width(LeastWidth::DockColumn).show(ui, |ui, _| super::popup_view::show(app, ui, show));
    });
    if !properties {
        app.ui.bar_popovers.stroke = open;
        crate::chrome::note_popover_opener(app, ui, crate::chrome::BarOpener::Stroke);
    }
    open
}

/// The Stroke panel: the weight, the stroke editor (cap, corner, align, dashes), arrowheads, scale, align and the
/// width profile. The panel's rows and the editor's rows share one label column, so their controls start at one x.
pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    use craft::ui::runtime::env::{WordRows, WordsOverride, with_env};

    let group = |app: &mut VectorcraftApp, ui: &mut Ui| {
        FieldGroup::new(tl!("Stroke Options")).show(ui, |ui, _| rows(app, ui));
    };
    // The words are set outside the group, whose measuring run may not set them.
    if let Some(translated) = miter_limit_override(app.ui_language()) {
        with_env(ui, |env| env.words = Some(WordsOverride::Overlay(WordRows::new().row(MITER_LIMIT, translated))), |ui| group(app, ui));
    } else {
        group(app, ui);
    }
}

/// The stroke editor's name for its miter limit field.
pub(crate) const MITER_LIMIT: craft::i18n::Word = craft::i18n::Word::keyed("strokeEditor.miterLimit", "Miter limit");

/// The app catalog's translation that replaces the editor's [`MITER_LIMIT`] in `lang`, where the editor's own word has
/// none: VectorCraft's catalog calls the field "Miter Limit".
pub(crate) fn miter_limit_override(lang: crate::i18n::Lang) -> Option<&'static str> {
    let translated = crate::i18n::tr(lang, "Miter Limit");
    (translated != "Miter Limit" && crate::i18n::tr_id(lang, MITER_LIMIT.id, MITER_LIMIT.english) == MITER_LIMIT.english).then_some(translated)
}

/// Keeps a group's starting key while its own gesture runs in the same targeting state.
fn gesture_target(gesture: &mut FieldGesture, target: EditTarget) -> EditTarget {
    let changed = gesture.held.as_ref().is_some_and(|(_, produced)| produced != &target);
    if changed {
        gesture.held = None;
        gesture.serial = gesture.serial.wrapping_add(1);
    }
    let mut target = gesture.held.as_ref().map_or(target, |(target, _)| target.clone());
    if let Some(target) = &mut target {
        target.gesture = gesture.serial;
    }
    target
}

/// Keeps the starting target and the content produced after the component's edits are applied.
fn remember_gesture<T>(gesture: &mut FieldGesture, target: &EditTarget, events: &craft::behavior::EditEvents<T>, produced: EditTarget) {
    for event in events.iter() {
        match event {
            EditEvent::Begin { .. } => gesture.held = Some((target.clone(), produced.clone())),
            EditEvent::Commit { .. } | EditEvent::Cancel { .. } => gesture.held = None,
            _ => {}
        }
    }
    if let Some((_, last)) = &mut gesture.held {
        *last = produced;
    }
}

/// Draws `f` dimmed unless `on`.
fn dimmed<R>(ui: &mut Ui, on: bool, f: impl FnOnce(&mut Ui) -> R) -> R {
    if on { f(ui) } else { craft::ui::runtime::env::with_env(ui, |env| env.enabled = Some(false), f) }
}

/// The rows of [`show`]. With no document open `stroke.set` can't run, and every control but the Profile menu, whose
/// saved profiles can still be renamed and reordered, is dimmed. A profile picked from it then shows the error in the
/// status line.
fn rows(app: &mut VectorcraftApp, ui: &mut Ui) {
    let on = crate::menus::control_enabled(app, "stroke.set");
    let st = current_stroke(app);
    let mixed = stroke_mixed(app, ui.ctx());
    let weight = shown_weight(app, st.as_ref(), &mixed);
    dimmed(ui, on, |ui| weight_row(app, ui, tl!("Weight"), SideLabel::new().scrub(true), weight, WeightPlace::Panel));
    let mut target = edit_target(app, ui.ctx());
    if app.ui.stroke_panel.hide_options {
        app.ui.stroke_panel.editor_gesture.held = None;
        app.ui.stroke_panel.scale_gesture.held = None;
        return;
    }
    let style = style_of(st.as_ref());
    let mut gesture = app.ui.stroke_panel.editor_gesture.clone();
    let editor_target = gesture_target(&mut gesture, target.clone());
    let editor = StrokeEditor::new(tl!("Stroke"), Bind::given(style.clone()))
        .sections(StrokeSections::PANEL | StrokeSections::DASH_ALIGN)
        .closed(mixed.can_align)
        .caps_on_closed(true)
        .mixed(&mixed_of(&mixed))
        .host_labels(true)
        .edit_target(&editor_target);
    let output = dimmed(ui, on, |ui| editor.show(ui));
    if let Some(field) = output.field {
        // The Miter limit, the dashes and their offset run gestures; each other control sets one value. A field that is
        // emptied proposes the number from before the typing, so the strokes have it again before the commit.
        let control = if matches!(field, StrokeField::MiterLimit) { "miterLimit" } else { "dash" };
        apply_control(app, control, &output.events, |app, new| apply_style(app, &style, new.clone(), field));
        target = edit_target(app, ui.ctx());
    }
    remember_gesture(&mut gesture, &editor_target, &output.events, target.clone());
    if !super::measuring(ui) {
        app.ui.stroke_panel.editor_gesture = gesture;
    }
    Divider::horizontal().show(ui);
    dimmed(ui, on, |ui| arrow_rows(app, ui, st.as_ref(), &mixed, target));
    Divider::horizontal().show(ui);
    Field::new(tl!("Profile")).show(ui, |ui, _| {
        Row::new().wrap(true).show(ui, |ui, _| {
            profile_select(app, ui);
            dimmed(ui, on, |ui| flip_buttons(app, ui, st.as_ref()));
        });
    });
}

/// The scales that an edit of the Scale fields sets, as `stroke.setAdvanced` takes them: none for an end without a number,
/// where each stroke keeps its own. `None` when neither end has one. A field that is emptied proposes the number from
/// before the typing, so the strokes have it again before the commit, where the end has no number.
fn typed_scales(ends: [Mixed<Option<f64>>; 2]) -> Option<[Option<f64>; 2]> {
    let ends = ends.map(|end| end.same().copied().flatten().map(|scale| scale.clamp(1.0, 1000.0)));
    ends.iter().any(Option::is_some).then_some(ends)
}

/// The arrowhead rows for the shown stroke `st`: the start and end heads with Swap, the two scales with their link, and
/// the alignment. A head and the alignment show mixed, and a scale shows blank, while `mixed` says that the edited
/// strokes differ in it, or that one has a head while `st` is `None`. `target` is the current edit target used to track
/// scale gestures.
fn arrow_rows(app: &mut VectorcraftApp, ui: &mut Ui, st: Option<&StrokeLayer>, mixed: &StrokeMixed, target: EditTarget) {
    let mut gesture = app.ui.stroke_panel.scale_gesture.clone();
    let scale_target = gesture_target(&mut gesture, target.clone());
    let mut updated = false;
    let entries: Vec<Entry<Option<Arrowhead>>> = std::iter::once(None)
        .chain(Arrowhead::ALL.iter().cloned().map(Some))
        .chain(app.session.arrowheads.heads().iter().cloned().map(Arrowhead::Custom).map(Some))
        .map(|a| {
            let name = arrow_name(a.as_ref());
            Entry::new(a, name)
        })
        .collect();
    let [start_head, end_head] = shown_arrowheads(st, mixed);
    let heads = [(start_head, true, tl!("Start arrowhead"), "startArrow"), (end_head, false, tl!("End arrowhead"), "endArrow")];
    Field::new(tl!("Arrowheads")).show(ui, |ui, _| {
        // The two heads share the width the Swap button leaves, on one line.
        Grid::new(&ARROWHEAD_COLUMNS).sizing(Sizing::FillWidth).show(ui, |ui, _| {
            for (head, start, label, key) in &heads {
                let (start, key) = (*start, *key);
                let select = Select::new(*label, Bind::given(head.clone()), &entries)
                    .picture(move |a, cx, rect| arrow_thumb(cx, rect, a.as_ref(), start))
                    .picture_only()
                    .picture_aspect(ThumbAspect::new(ARROWHEAD_ASPECT.0, ARROWHEAD_ASPECT.1))
                    // The rows' pictures are a size up from a picker's usual, so the heads are told apart at a glance (#13762).
                    .decorate(move |a, row| {
                        let head = a.clone();
                        row.thumb_aspect(ThumbSize::Medium, ThumbAspect::new(ARROWHEAD_ASPECT.0, ARROWHEAD_ASPECT.1), move |cx, rect| {
                            arrow_thumb(cx, rect, head.as_ref(), start)
                        })
                    });
                // A head outside the list (one an opened file brought) is drawn and named on the face, not listed.
                let unlisted = head.same().filter(|head| !entries.iter().any(|entry| entry.value() == Some(*head)));
                let select = match unlisted {
                    Some(head) => select.unlisted_label(unlisted_arrow_name(head.as_ref())),
                    None => select,
                };
                let out = with_values(
                    ui,
                    |values| {
                        values.set(ChosenOption::Accent);
                    },
                    |ui| select.show(ui),
                );
                // A custom head goes with its art, as document.inspect reports it.
                apply_control(app, key, &out.events, |app, a| set(app, json!({ key: a })));
                updated |= out.events.iter().next().is_some();
            }
            let can_swap = st.is_some() || any_arrowhead(mixed);
            let swap = IconButton::new(IconId::new("arrow-left-right")).label(tl!("Swap start and end arrowheads")).enabled(can_swap).show(ui);
            if swap.clicked() {
                super::run_or_report(app, "stroke.setAdvanced", json!({"swapArrows": true}));
                updated = true;
            }
        });
    });
    let (arrow_align, has_head) = arrow_align_state(st, mixed);
    let shown = shown_arrow_scales(st, mixed);
    let linked = app.ui.stroke_panel.scale_linked;
    let out = Field::new(tl!("Scale"))
        .enabled(has_head)
        .show(ui, |ui, _| {
            LinkedFields::new(tl!("Scale"), Bind::given(shown), Bind::given(linked))
                .mode(LinkMode::Equal)
                .unit_kind(UnitKind::Percent)
                .enabled(has_head)
                .edit_target(&scale_target)
                .show(ui)
        })
        .inner;
    if let Some(on) = out.as_ref().and_then(|out| out.link.landed()) {
        app.ui.stroke_panel.scale_linked = *on;
    }
    if let Some(out) = &out {
        for event in out.edit.events.clone().map(typed_scales) {
            let event = blank_commit(&event).unwrap_or(event);
            let id = event.id();
            apply_control_event(app, "arrowScale", &event, &mut |app, scales: &Option<[Option<f64>; 2]>| match (scales, id) {
                (Some(scales), _) => super::run_or_report(app, "stroke.setAdvanced", json!({ "arrowScale": scales })),
                (None, Some(id)) => take_back_control(app, id),
                (None, None) => {}
            });
            updated = true;
        }
        let produced = if updated { edit_target(app, ui.ctx()) } else { target };
        remember_gesture(&mut gesture, &scale_target, &out.edit.events, produced);
    } else {
        gesture.held = None;
    }
    // A measuring run (a floating panel measures itself again after an edit) shows no field, but the field still holds
    // its typing: dropping the gesture there would move its target and cancel the text being typed.
    if !super::measuring(ui) {
        app.ui.stroke_panel.scale_gesture = gesture;
    }
    let aligns: Vec<Entry<ArrowAlign>> = ARROW_ALIGN.iter().map(|(v, _, icon, tip)| Entry::new(*v, tl!(*tip)).icon(IconId::new(icon))).collect();
    let out = Field::new(tl!("Align"))
        .enabled(has_head)
        .show(ui, |ui, _| Segmented::new(tl!("Align"), Bind::given(arrow_align), &aligns).enabled(has_head).show(ui))
        .inner;
    if let Some(v) = out.as_ref().and_then(|out| out.events.landed())
        && let Some((_, name, _, _)) = ARROW_ALIGN.iter().find(|(a, ..)| a == v)
    {
        set(app, json!({"arrowAlign": name}));
    }
}

/// Can Flip Along and Flip Across flip the width profile of an edited stroke? A profile that the stroke's brush does not
/// take does not count. The selection's strokes answer ([`selected_strokes_flip`]). Without one that a flip edits, and while
/// the panel shows one stroke ([`super::one_stroke_shown`]), the shown stroke `shown` answers, such as the next object's.
fn can_flip(app: &mut VectorcraftApp, shown: Option<&StrokeLayer>) -> bool {
    let selected = if super::one_stroke_shown(app).is_some() { None } else { selected_strokes_flip(app) };
    selected.unwrap_or_else(|| shown.is_some_and(|s| WidthProfile::id_of(s.profile.as_ref()) != "uniform" && !ignores_profile(app, s)))
}

/// [`vectorcraft_engine::Session::can_flip_profile`], cached per document revision and active Appearance row in
/// [`StrokePanel::flips`]. Ask only while no tool paints with the stroke for new art: the key leaves the tool out.
fn selected_strokes_flip(app: &mut VectorcraftApp) -> Option<bool> {
    let st = app.session.active()?;
    let key = (st.uid, st.revision, app.session.appearance_item());
    if let Some((k, v)) = app.ui.stroke_panel.flips
        && k == key
    {
        return v;
    }
    let v = app.session.can_flip_profile();
    app.ui.stroke_panel.flips = Some((key, v));
    v
}

/// The Flip Along and Flip Across buttons, on while [`can_flip`] holds for the shown stroke `st`.
fn flip_buttons(app: &mut VectorcraftApp, ui: &mut Ui, st: Option<&StrokeLayer>) {
    let can_flip = can_flip(app, st);
    // On a path drawn from left to right, Flip Along mirrors the profile left to right and Flip Across top to bottom.
    for (icon, label, way) in [("dc-flip-left-right", tl!("Flip Along"), "along"), ("dc-flip-top-bottom", tl!("Flip Across"), "across")] {
        if IconButton::new(IconId::new(icon)).label(label).enabled(can_flip).show(ui).clicked() {
            super::run_or_report(app, "stroke.setAdvanced", json!({"flipProfile": way}));
        }
    }
}

/// The document an arrowhead preview renders: a `w`×`h` pt line with head `a` at its left
/// (`start`) or right end, its tip on the end point, drawn white (the preview is tinted). A custom
/// head is made smaller than the built-in ones when it would not fit (below the smallest head
/// weight, its outline is scaled down), and the line's end moves in by as much as the head reaches
/// past its tip.
pub(super) fn arrow_doc(mut a: Option<Arrowhead>, start: bool, w: f64, h: f64) -> Option<Document> {
    const WIDTH: f64 = 1.5;
    // The smallest weight `StrokeLayer::arrow_weight` gives a head.
    const LEAST: f64 = 0.25;
    // Heads of weight 2.5 pt: 10 pt long and wide.
    let mut scale: f64 = 500.0 / 3.0;
    let mut inset = 0.0;
    if let Some(Arrowhead::Custom(c)) = &a
        && let Some(b) = c.path.control_bounds()
    {
        let (long, half) = (b.x1.max(0.0) - b.x0.min(0.0), b.y0.abs().max(b.y1.abs()));
        let fit = |room: f64, units: f64| if units > 1e-9 { room.max(0.0) / units } else { f64::INFINITY };
        let weight = fit(w - 6.0, long).min(fit(h / 2.0 - 1.0, half)).min(2.5);
        inset = -b.x0.min(0.0) * weight;
        if weight < LEAST {
            let shrink = weight / LEAST;
            let path = c.path.transformed(craft_geom::Affine::scale(shrink));
            let mut head = vectorcraft_doc::CustomArrowhead::new(c.name.clone(), path);
            if let Some(stop) = c.stop {
                head = head.with_stop(stop * shrink);
            }
            a = Some(Arrowhead::Custom(std::sync::Arc::new(head)));
        }
        scale = scale.min(weight.max(LEAST) / WIDTH * 100.0);
    }
    let mut doc = Document::new(w, h);
    let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::WHITE), WIDTH);
    let st = ap.stroke_mut()?;
    st.arrow_scale = (scale, scale);
    st.arrow_align = ArrowAlign::Tip;
    if start {
        st.start_arrow = a
    } else {
        st.end_arrow = a
    }
    let (x0, x1) = if start { (3.0 + inset, w - 3.0) } else { (3.0, w - 3.0 - inset) };
    let mut bp = craft_geom::BezPath::new();
    bp.move_to((x0, h / 2.0));
    bp.line_to((x1, h / 2.0));
    let (id, l) = (doc.alloc_id(), doc.layers[0].id);
    doc.insert(Some(l), 0, Node::path(id, craft_geom::PathData::from_bezpath(&bp), ap)).ok()?;
    Some(doc)
}

/// The size of an arrowhead preview in points.
const ARROW_PREVIEW: (f64, f64) = (56.0, 22.0);

/// Renders [`arrow_doc`] for the thumbnails: the key is the head's [`arrow_key`] and the end, so the picture of a key
/// never changes.
struct ArrowSource<'a>(Option<&'a Arrowhead>);

impl ThumbSource<(String, bool)> for ArrowSource<'_> {
    fn revision(&self, key: &(String, bool), _: &ThumbRequest) -> Revision {
        Revision::of(key)
    }

    fn render(&self, key: &(String, bool), request: &ThumbRequest) -> ThumbRender {
        let (w, h) = ARROW_PREVIEW;
        let Some(doc) = arrow_doc(self.0.cloned(), key.1, w, h) else { return ThumbRender::Blank };
        let scale = f64::from(request.side.max(1)) / w;
        let (px, py) = ((w * scale).round().max(1.0) as u32, (h * scale).round().max(1.0) as u32);
        let (area, opts) = (craft_geom::Rect::new(0.0, 0.0, w, h), vectorcraft_render::RenderOptions::for_region_preview(false));
        let img = vectorcraft_render::Renderer::for_pictures().render_region_with(&doc, area, scale, &opts);
        let rgba: Vec<u8> = (0..py).flat_map(|y| (0..px).map(move |x| (x, y))).flat_map(|(x, y)| img.pixel(x, y)).collect();
        ThumbRender::Ready(egui::ColorImage::from_rgba_unmultiplied([px as usize, py as usize], &rgba))
    }
}

/// Draws an arrowhead preview (the head as the canvas draws it) in `rect`: a line with the head at the left (`start`)
/// or right end, in the ink of the surface.
pub(crate) fn arrow_thumb(cx: &ContentPainterCx, rect: Rect, arrow: Option<&Arrowhead>, start: bool) {
    let ctx = cx.painter.ctx().clone();
    let thumbs = Thumbnails::<(String, bool)>::in_context(&ctx, "stroke-arrows", ThumbnailOptions::default());
    let key = (arrow_key(arrow), start);
    let request = ThumbRequest::for_cell(rect.width().max(rect.height()), cx.pixels_per_point());
    let state = thumbs.state(&ctx, &ArrowSource(arrow), &key, &request, craft::ui::primitives::Priority::VISIBLE);
    thumbs.paint(cx, rect, &state, &ThumbPaint::default().checker(false).tint(DataColor::new(cx.ink())));
}

/// The widths entering and leaving one position in a thumbnail's stroke profile.
#[derive(Clone, Copy)]
struct ProfileKnot {
    t: f64,
    incoming: (f64, f64),
    outgoing: (f64, f64),
}

const PROFILE_KNOT_SPACING: f64 = 1e-9;

/// Extracts the knots to draw. Long profiles keep the largest steps and the knots furthest from
/// the line between their neighbors, along with those neighbors.
fn profile_knots(mut points: &[(f64, f64, f64)]) -> Vec<ProfileKnot> {
    const MAX_KNOTS: usize = 512;
    let knots: Vec<_> = std::iter::from_fn(|| {
        let (&(t, left, right), rest) = points.split_first()?;
        let joined = rest.iter().take_while(|point| point.0 - t <= PROFILE_KNOT_SPACING).count();
        let &(_, outgoing_left, outgoing_right) = &points[joined];
        points = &rest[joined..];
        Some(ProfileKnot { t, incoming: (left, right), outgoing: (outgoing_left, outgoing_right) })
    })
    .filter(|knot| (0.0..=1.0).contains(&knot.t))
    .collect();
    if knots.len() <= MAX_KNOTS {
        return knots;
    }

    let width_difference = |from: (f64, f64), to: (f64, f64)| (from.0 - to.0).abs().max((from.1 - to.1).abs());
    let mut steps = Vec::new();
    let mut bends = Vec::new();
    for (i, knot) in knots.iter().enumerate() {
        if knot.t == 0.0 || knot.t == 1.0 {
            continue;
        }
        let step = width_difference(knot.incoming, knot.outgoing);
        if step > 0.0 && step.is_finite() {
            steps.push((i, step));
        }
        if let Some((before, after)) = i.checked_sub(1).and_then(|prev| knots.get(prev).zip(knots.get(i + 1))) {
            let t = (knot.t - before.t) / (after.t - before.t);
            let interpolate = |a: f64, b: f64| (1.0 - t) * a + t * b;
            let line = (interpolate(before.outgoing.0, after.incoming.0), interpolate(before.outgoing.1, after.incoming.1));
            let bend = width_difference(knot.incoming, line).max(width_difference(knot.outgoing, line));
            if bend > 0.0 && bend.is_finite() {
                bends.push((i, bend));
            }
        }
    }
    let choose = |candidates: &mut Vec<(usize, f64)>| {
        if candidates.len() > MAX_KNOTS {
            candidates.select_nth_unstable_by(MAX_KNOTS, |a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            candidates.truncate(MAX_KNOTS);
        }
    };
    let mut keep = vec![false; knots.len()];
    choose(&mut steps);
    for &(i, _) in &steps {
        keep[i] = true;
    }
    // Steps already selected need no bend slot. An unselected step may still be a large bend.
    bends.retain(|&(i, _)| !keep[i]);
    choose(&mut bends);
    for candidates in [&steps, &bends] {
        for &(i, _) in candidates {
            let first = i.saturating_sub(1);
            let last = (i + 1).min(knots.len() - 1);
            keep[first..=last].fill(true);
        }
    }
    knots.into_iter().zip(keep).filter_map(|(knot, keep)| (keep || knot.t == 0.0 || knot.t == 1.0).then_some(knot)).collect()
}

/// Widest factor that occupies at least half a physical pixel in the piecewise-linear mesh.
fn profile_scale(widths: &[(f64, f64, f64)], pixel_width: f64) -> f64 {
    let maximum = widths.iter().flat_map(|&(_, left, right)| [left, right]).filter(|w| w.is_finite()).fold(1.0, f64::max);
    if maximum == 1.0 || pixel_width <= 0.0 {
        return 1.0;
    }
    let has_span = |factor: f64| {
        let mut length = [0.0; 2];
        for pair in widths.windows(2) {
            let [(from, left, right), (to, next_left, next_right)] = pair else { continue };
            let span = to - from;
            for (side, (&before, &after)) in [left, right].into_iter().zip([next_left, next_right]).enumerate() {
                let before = if before.is_finite() { before } else { 0.0 };
                let after = if after.is_finite() { after } else { 0.0 };
                let continues = after >= factor;
                length[side] = match (before >= factor, continues) {
                    (true, true) => length[side] + span,
                    (true, false) => length[side] + span * (before - factor) / (before - after),
                    (false, true) => span * (after - factor) / (after - before),
                    (false, false) => 0.0,
                };
                if length[side] * pixel_width >= 0.5 {
                    return true;
                }
                if !continues {
                    length[side] = 0.0;
                }
            }
        }
        false
    };
    if has_span(maximum) {
        return maximum;
    }
    // Search exponents so even a huge imported width at a subpixel spike cannot dominate the result.
    let (mut low, mut high) = (0.0, maximum.log2());
    for _ in 0..20 {
        let middle = (low + high) * 0.5;
        if has_span(middle.exp2()) {
            low = middle;
        } else {
            high = middle;
        }
    }
    low.exp2()
}

/// The silhouette of a width profile (its points; None: the plain bar) in `r` as its top and bottom edges.
/// A profile made with the Width tool can be many times the stroke's weight, so scale its silhouette to fit `r`.
fn profile_outline(r: Rect, pixels_per_point: f32, points: Option<&[(f64, f64, f64)]>) -> (Vec<egui::Pos2>, Vec<egui::Pos2>) {
    const SEGMENTS: usize = 32;
    let half = r.height() / 2.0 - 1.0;
    let mut widths = Vec::new();
    let mut covered = [false; SEGMENTS + 1];
    for knot in profile_knots(points.unwrap_or_default()) {
        let ProfileKnot { t, incoming: (left, right), outgoing: (outgoing_left, outgoing_right) } = knot;
        let nearby = (t * SEGMENTS as f64).round() as usize;
        let grid = nearby as f64 / SEGMENTS as f64;
        if t == grid || ((1..SEGMENTS).contains(&nearby) && (t - grid).abs() <= PROFILE_KNOT_SPACING) {
            covered[nearby] = true;
        }
        // The first point contributes only its outgoing width, the last only its incoming width.
        if t > 0.0 {
            widths.push((t, left, right));
        }
        if t == 0.0 || (t < 1.0 && knot.incoming != knot.outgoing) {
            widths.push((t, outgoing_left, outgoing_right));
        }
    }
    for (i, covered) in covered.into_iter().enumerate() {
        if !covered {
            let t = i as f64 / SEGMENTS as f64;
            let (l, r) = points.map_or((0.35, 0.35), |p| WidthProfile::at_points(p, t));
            widths.push((t, l, r));
        }
    }
    // Keep incoming and outgoing values in order where they share an x coordinate.
    widths.sort_by(|a, b| a.0.total_cmp(&b.0));
    let x = |t: f64| r.left() + t as f32 * r.width();
    let pixel_width = f64::from(r.width()) * f64::from(pixels_per_point);
    let widest = profile_scale(&widths, pixel_width);
    let side = |w: f64| if w.is_finite() { (w / widest).clamp(0.0, 1.0) as f32 * half } else { 0.0 };
    let top = widths.iter().map(|(t, left, _)| pos2(x(*t), r.center().y - side(*left))).collect();
    let bottom = widths.iter().map(|(t, _, right)| pos2(x(*t), r.center().y + side(*right))).collect();
    (top, bottom)
}

/// Draws a width profile's silhouette ([`profile_outline`]) into `rect` in the surface's ink, clipped to it.
pub fn paint_profile(cx: &ContentPainterCx, rect: Rect, points: Option<&[(f64, f64, f64)]>) {
    let (top, bottom) = profile_outline(rect, cx.pixels_per_point(), points);
    let ink = cx.ink();
    let mut mesh = egui::Mesh::default();
    for (t, b) in top.iter().zip(&bottom) {
        mesh.colored_vertex(*t, ink);
        mesh.colored_vertex(*b, ink);
    }
    for i in 0..top.len().saturating_sub(1) as u32 {
        let a = i * 2;
        mesh.add_triangle(a, a + 1, a + 2);
        mesh.add_triangle(a + 1, a + 3, a + 2);
    }
    cx.painter.with_clip_rect(rect).add(egui::Shape::mesh(mesh));
}

/// Does `stroke` draw with a brush of the active document that takes no width profile?
fn ignores_profile(app: &VectorcraftApp, stroke: &StrokeLayer) -> bool {
    let (Some(st), Some(name)) = (app.session.active(), stroke.brush.as_deref()) else { return false };
    super::brushes::document_brushes(st).iter().find(|b| b.name == name).is_some_and(|b| !b.takes_width_profile)
}

/// While a width profile changes none of the strokes the Profile list edits, because each draws
/// with a brush: whether any of them has a profile. None while a profile changes one of them.
/// With nothing selected, and while the Live Paint Bucket is active, the list sets up the next
/// object drawn, whose stroke is `shown` (the stroke the panels show). Otherwise it edits the
/// strokes `stroke.set` targets
/// ([`vectorcraft_engine::Session::brushed_strokes_profiled`], cached per document revision and
/// active Appearance row in [`StrokePanel::brushed`]), such as a selected group's own stroke while `shown` is its
/// first member's.
pub(crate) fn brush_keeps_size(app: &mut VectorcraftApp, shown: Option<&StrokeLayer>) -> Option<bool> {
    let st = app.session.active()?;
    let bucket = app.session.tool_paints(true);
    if bucket || (st.selection.objects.is_empty() && st.selection.subjects().is_empty()) {
        return shown.filter(|s| ignores_profile(app, s)).map(|s| s.profile.is_some());
    }
    let key = (st.uid, st.revision, app.session.appearance_item());
    if let Some((k, v)) = app.ui.stroke_panel.brushed
        && k == key
    {
        return v;
    }
    let v = app.session.brushed_strokes_profiled();
    app.ui.stroke_panel.brushed = Some((key, v));
    v
}

/// What [`profile_select`] shows and what picks in it can do, for a caller that shows it only when this changes: the
/// shown stroke, whether the edited strokes differ in their profile, the listed profiles, the brush state and the
/// commands that are on.
pub(crate) fn profile_select_inputs(app: &mut VectorcraftApp, ctx: &egui::Context) -> impl PartialEq + Send + Sync + use<> {
    let shown = current_stroke(app);
    let brushed = brush_keeps_size(app, shown.as_ref());
    let enabled = ["stroke.widthProfile.add", "stroke.widthProfile.delete", "stroke.widthProfile.reset"];
    (
        shown,
        stroke_mixed(app, ctx).profile,
        brushed,
        crate::dock::inputs::stroke_profiles(app, ctx),
        crate::menus::control_enabled(app, "stroke.set"),
        enabled.map(|id| crate::menus::enabled(app, id)),
        (app.ui.stroke_panel.profile_orphaned, app.ui.stroke_panel.profile_generation),
    )
}

/// The Profile select (Stroke panel, Properties panel, Control bar): each row shows its silhouette, the stroke's own
/// profile is picked, the built-in profiles come first and then the saved ones. While the strokes draw with a brush
/// ([`brush_keeps_size`]) the select says why; it is disabled while every one is uniform, and opens only the Uniform
/// row, which removes the profiles, while one has a profile. A profile no row shows is named on the closed face
/// (its row's name, or Custom for an unsaved one) without being added to the list. While the strokes differ in their
/// profile, the face reads Mixed, no row is picked, and there is no profile to add or delete.
pub(crate) fn profile_select(app: &mut VectorcraftApp, ui: &mut Ui) {
    // Closing the last document under a running gesture closes its edit scope and keeps the previewed defaults, as a
    // document change does, even when the picker sends no cancel.
    if app.session.active().is_none()
        && let Some(gesture) = app.ui.stroke_panel.control_gesture.take_if(|gesture| gesture.control == "profile")
    {
        let cancel = EditEvent::<()>::cancel(gesture.id, CancelReason::HostChanged, None);
        apply_event(app, &cancel, &EditPath::Scope, &mut |_, _, _| {});
        app.ui.stroke_panel.profile_orphaned = true;
    }
    let on = crate::menus::control_enabled(app, "stroke.set");
    // The picker keeps that gesture running, so a document opened under it, or under one begun with no document open,
    // draws the select under a new key, which closes the list and drops the gesture: it previews and picks nothing in
    // the new document.
    if on && std::mem::take(&mut app.ui.stroke_panel.profile_orphaned) {
        app.ui.stroke_panel.profile_generation += 1;
    }
    let shown = current_stroke(app);
    let differs = stroke_mixed(app, ui.ctx()).profile;
    let cur = shown.as_ref().filter(|_| !differs).and_then(|s| s.profile.as_ref());
    // While the select's gesture runs, the list, tooltip and enabled flag stay as the gesture found them, also while it
    // previews Uniform on a brushed stroke.
    let brushed = if select_running(app, "profile") {
        app.ui.stroke_panel.control_gesture.as_ref().and_then(|gesture| gesture.brushed)
    } else {
        brush_keeps_size(app, shown.as_ref())
    };
    let mut entries = vec![];
    let mut picked = String::new();
    for e in app.session.profile_entries().filter(|e| brushed != Some(true) || e.matches(None)) {
        if !differs && e.matches(cur) {
            picked = e.id.to_string();
        }
        // A saved profile's name is the user's.
        entries.push(ProfileOption {
            id: e.id.to_string(),
            label: super::label_or_name(e.label, e.built_in).to_string(),
            points: silhouette(e.points).map(<[ProfileSample]>::to_vec),
            built_in: e.built_in,
        });
    }
    let brush_tip = tl!("The stroke's brush keeps its own size, so a width profile does not change it. Remove the brush to use a profile.");
    // A profile no row shows (an unsaved one, or a listed one the brushed list leaves out) is drawn and named on the
    // face without a row of its own.
    let unlisted = match cur {
        Some(profile) if picked.is_empty() => {
            let label = app.session.profile_entry(Some(profile)).map_or(tl!("Custom"), |e| super::label_or_name(e.label, e.built_in)).to_owned();
            Some((label, silhouette(&profile.points).map(<[ProfileSample]>::to_vec)))
        }
        _ => None,
    };
    // The tooltip names the shown profile, which the Control bar's face draws without its name.
    let listed = entries.iter().find(|e| !picked.is_empty() && e.id == picked).map(|e| e.label.as_str());
    let shown_name = listed.or(unlisted.as_ref().map(|u| u.0.as_str())).or(differs.then(|| tl!("Mixed")));
    let named = shown_name.map_or_else(
        || tl!("Variable Width Profile").to_owned(),
        |name| crate::i18n::fmt(tl!("Variable Width Profile: {profile}"), &[("profile", name)]),
    );
    // The enabled and disabled tooltips for brushed strokes show the brush explanation below the profile name.
    let brushed_tip = format!("{named}\n{brush_tip}");
    let tip = TooltipSpec::new(if brushed == Some(true) { brushed_tip.clone() } else { named }).disabled_text(brushed_tip);
    let actions = ProfileActions {
        can_add: cur.is_some() && brushed != Some(true) && crate::menus::enabled(app, "stroke.widthProfile.add"),
        can_delete: cur.as_ref().and_then(|p| app.session.profile_entry(Some(p))).is_some_and(|e| !e.built_in)
            && brushed != Some(true)
            && crate::menus::enabled(app, "stroke.widthProfile.delete"),
        can_reset: crate::menus::enabled(app, "stroke.widthProfile.reset"),
    };
    let value = if differs { Mixed::Mixed } else { Mixed::Same(picked) };
    let select = ProfileSelect::new(tl!("Profile"), Bind::given(value), entries, paint_profile, actions);
    let select = match unlisted {
        Some((label, points)) => select.unlisted(label, points),
        None => select,
    };
    let out = select
        // Brushed strokes with a profile still open the list, to its Uniform row.
        .enabled(brushed != Some(false))
        .tooltip(tip)
        .id_salt(("stroke-profile", app.ui.stroke_panel.profile_generation))
        .show(ui);
    // A cancel puts back what the gesture changed instead of applying the empty id, which names no profile. With no
    // document open the list stays on for renaming and reordering: browsing it previews nothing, and only a confirmed
    // pick runs, to report why it can't apply.
    if on {
        apply_control(app, "profile", &out.edit.events, |app, id| set(app, json!({"profile": id})));
    } else {
        // A gesture the list runs with no document open is not applied, so a document opened under it resets the
        // select as well.
        if let Some(event) = out.edit.events.last() {
            app.ui.stroke_panel.profile_orphaned = matches!(event, EditEvent::Begin { .. } | EditEvent::Update { .. });
        }
        if let Some(EditEvent::Commit { after, .. } | EditEvent::Set { after, .. }) = out.edit.events.ended() {
            let id = after.clone();
            set(app, json!({"profile": id}));
        }
    }
    if let Some(action) = out.action {
        apply_profile_action(app, action);
    }
}

fn apply_profile_action(app: &mut VectorcraftApp, action: ProfileAction) {
    match action {
        // Asks for the new profile's name, as the ≡ menu's Add to Profiles… does.
        ProfileAction::Add => {
            let params = add_profile_params(app);
            crate::menus::invoke(app, "ui.paramDialog", params);
        }
        ProfileAction::Delete(Some(name)) => {
            crate::menus::invoke(app, "stroke.widthProfile.delete", json!({"name": name}));
        }
        ProfileAction::Delete(None) => {
            crate::menus::invoke(app, "stroke.widthProfile.delete", json!({}));
        }
        ProfileAction::Rename { name, to } => {
            crate::menus::invoke(app, "stroke.widthProfile.rename", json!({"name": name, "to": to}));
        }
        ProfileAction::Reset => {
            crate::dialogs::confirm::ask(app, tl!("Do you want to reset profiles?"), "", "stroke.widthProfile.reset", json!({}));
        }
        ProfileAction::Move { name, to } => {
            crate::menus::invoke(app, "stroke.widthProfile.move", json!({"name": name, "to": to}));
        }
    }
}

/// The `ui.paramDialog` params that ask for the name of a new saved profile.
fn add_profile_params(app: &VectorcraftApp) -> Value {
    json!({"command": "stroke.widthProfile.add", "label": "Variable Width Profile", "params": {"name": app.session.next_profile_name()}})
}

/// The command a ≡ menu row runs to ask for the name of a new saved profile.
fn add_profile(app: &VectorcraftApp) -> CommandRef {
    CommandRef::with_params("ui.paramDialog", add_profile_params(app))
}

/// The rows of the Stroke panel's ≡ menu; their titles and enabled flags come from [`menu_states`].
pub(crate) fn menu_rows(app: &VectorcraftApp) -> Vec<PanelRow> {
    vec![
        PanelRow::Command(CommandRef::new("ui.stroke.options")),
        PanelRow::Separator,
        PanelRow::Command(add_profile(app)),
        PanelRow::Command(CommandRef::new("stroke.widthProfile.delete")),
        PanelRow::Command(CommandRef::new("stroke.widthProfile.reset")),
        PanelRow::Separator,
        // Opens the arrowheads file, whose symbols are the custom heads; saving it reloads them.
        PanelRow::Command(CommandRef::new("stroke.arrowheads.edit")),
    ]
}

/// The titles and enabled flags of the ≡ menu's commands.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    let options = if app.ui.stroke_panel.hide_options { tl!("Show Options") } else { tl!("Hide Options") };
    states.set(CommandRef::new("ui.stroke.options"), CommandState::new().title(options));
    let enabled = |id: &str| crate::menus::enabled(app, id);
    // Add and Delete act on the profile that the Profile select shows, which is none while the edited strokes differ.
    let differs = super::stroke_mixed_now(app).profile;
    states.set(add_profile(app), CommandState::new().title(tl!("Add to Profiles…")).enabled(!differs && enabled("stroke.widthProfile.add")));
    let shown = current_stroke(app).filter(|_| !differs).and_then(|s| s.profile);
    let saved = shown.as_ref().and_then(|p| app.session.profile_entry(Some(p))).is_some_and(|e| !e.built_in);
    states.set(CommandRef::new("stroke.widthProfile.delete"), CommandState::new().title(tl!("Delete Profile")).enabled(saved));
    states.set(
        CommandRef::new("stroke.widthProfile.reset"),
        CommandState::new().title(tl!("Reset Profiles")).enabled(enabled("stroke.widthProfile.reset")),
    );
    states.set(
        CommandRef::new("stroke.arrowheads.edit"),
        CommandState::new().title(tl!("Edit Arrowheads…")).enabled(enabled("stroke.arrowheads.edit")),
    );
}

/// Runs the Stroke panel's own menu command: Hide or Show Options. `None` for any other id.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, _params: &Value) -> Option<Result<Value, String>> {
    if id != "ui.stroke.options" {
        return None;
    }
    app.ui.stroke_panel.hide_options ^= true;
    Some(Ok(Value::Null))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;

    include!("../tests/support/panels/stroke/tests.rs");

    /// The weight field shows its whole value and unit in the Appearance panel's stroke row, the Stroke panel, the
    /// Properties panel (each at the narrowest panel width) and the Control bar: 1 pt in millimeters (four decimals in
    /// the full-size fields), the range's widest weight in millimeters and in picas, and an inch weight, at UI scales 1
    /// and 2.
    #[test]
    fn the_weight_field_shows_its_whole_value_and_unit() {
        use crate::panel_docking::PANEL_MIN_WIDTH;
        type Draw = fn(&mut VectorcraftApp, &mut Ui);
        let views: [(&str, Draw, f32); 4] = [
            ("Appearance", crate::panels::appearance::show, PANEL_MIN_WIDTH),
            ("Stroke", show, PANEL_MIN_WIDTH),
            ("Properties", crate::panels::properties::show, PANEL_MIN_WIDTH),
            ("Control bar", crate::chrome::control_bar, 1600.0),
        ];
        for (unit, weight) in [("millimeters", 1.0), ("millimeters", 1000.0), ("picas", 1000.0), ("inches", 1.0)] {
            for (view, draw, width) in views {
                let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
                app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
                let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap()["id"].clone();
                app.run("select.set", json!({ "ids": [id] })).unwrap();
                app.session.prefs.units_stroke = unit.into();
                app.run("stroke.set", json!({"weight": weight})).unwrap();
                let mut panel = Panel::new(app, draw);
                panel.room(egui::vec2(width, 900.0)).frame();
                for scale in [1.0, 2.0] {
                    panel.paint_at(scale);
                    let role = craft::ui::contract::Role::SPIN_BUTTON;
                    let value = panel.value_role("Weight", role).unwrap_or_else(|| panic!("{view} shows a weight"));
                    let field = panel.rect_role("Weight", role);
                    let runs = panel.painted_runs(&value);
                    assert!(!runs.is_empty(), "{view} paints {value:?} at scale {scale}");
                    for (run, clip, elided) in runs {
                        let at = format!("{view}'s {value:?} at scale {scale}: run {run:?}, clip {clip:?}, field {field:?}");
                        assert!(!elided, "{at} is not cut to an ellipsis");
                        assert!(run.right() <= clip.right() + 0.5 && run.left() >= clip.left() - 0.5, "{at} shows whole");
                        assert!(field.contains_rect(run.shrink(0.5)), "{at} stands inside its field");
                    }
                }
            }
        }
    }

    /// The gesture of a weight field stays with the panel that shows it. Its ids can change with the document, so
    /// nothing is kept under them.
    #[test]
    fn a_weight_field_keeps_its_gesture_out_of_the_memory_by_id() {
        let (app, _) = profiled_line(None);
        let mut panel = crate::tests::panel_harness::Panel::new(app, |app, ui| {
            let stroke = current_stroke(app);
            let weight = shown_weight(app, stroke.as_ref(), &stroke_mixed(app, ui.ctx()));
            properties_link_field(app, ui, "Stroke", weight);
        });
        panel.wheel_field("Weight", 1);
        assert_eq!(panel.ctx().data(|data| data.count::<FieldGesture>()), 0);
        let app = panel.app();
        assert!(app.ui.stroke_panel.properties_weight_gesture.held.is_some(), "the wheel run's target is kept");
        assert!(app.ui.stroke_panel.weight_gesture.held.is_none() && app.ui.stroke_panel.bar_weight_gesture.held.is_none());
    }

    /// The weight field of a pop-up keeps its gesture apart from the docked panel's.
    #[test]
    fn a_pop_ups_weight_field_keeps_its_own_gesture() {
        let (app, _) = profiled_line(None);
        let mut panel = crate::tests::panel_harness::Panel::new(app, |app, ui| super::super::popup_view::show(app, ui, show));
        panel.wheel_field("Weight", 1);
        let mut app = panel.app();
        assert!(app.ui.stroke_panel.weight_gesture.held.is_none(), "the docked panel's field has no gesture");
        let held = super::super::popup_view::with(&mut app, |app| app.ui.stroke_panel.weight_gesture.held.is_some());
        assert!(held, "the pop-up's field keeps the wheel run's target");
    }

    #[test]
    fn closing_a_document_clears_its_stroke_gestures() {
        let (mut app, _) = profiled_line(None);
        let ctx = egui::Context::default();
        let first = edit_target(&app, &ctx);
        let hold = |app: &mut VectorcraftApp| {
            let panel = &mut app.ui.stroke_panel;
            for gesture in [&mut panel.editor_gesture, &mut panel.scale_gesture, &mut panel.weight_gesture] {
                gesture.held = Some((first.clone(), first.clone()));
            }
        };
        hold(&mut app);
        super::super::popup_view::with(&mut app, hold);
        app.ui.stroke_panel.properties_weight_gesture.held = Some((first.clone(), first.clone()));

        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        let second = edit_target(&app, &ctx);
        assert_ne!(first, second);
        let bar = Some((second.clone(), second));
        app.ui.stroke_panel.bar_weight_gesture.held = bar.clone();

        app.session.execute("file.close", &json!({"index": 0})).unwrap();
        app.sync_views();
        let check = |app: &mut VectorcraftApp| {
            let panel = &app.ui.stroke_panel;
            assert!(panel.editor_gesture.held.is_none());
            assert!(panel.scale_gesture.held.is_none());
            assert!(panel.weight_gesture.held.is_none());
        };
        check(&mut app);
        super::super::popup_view::with(&mut app, check);
        assert!(app.ui.stroke_panel.properties_weight_gesture.held.is_none());
        assert_eq!(app.ui.stroke_panel.bar_weight_gesture.held, bar);

        app.session.execute("file.close", &json!({"index": 0})).unwrap();
        app.sync_views();
        assert!(app.ui.stroke_panel.bar_weight_gesture.held.is_none());
    }

    #[test]
    fn measuring_the_panel_with_a_different_target_keeps_its_gestures() {
        use craft::ui::runtime::measure;

        let gestures = |app: &VectorcraftApp| {
            let panel = &app.ui.stroke_panel;
            [&panel.weight_gesture, &panel.editor_gesture, &panel.scale_gesture].map(|gesture| (gesture.held.clone(), gesture.serial))
        };
        let (mut app, _) = profiled_line(None);
        let ctx = egui::Context::default();
        let target = edit_target(&app, &ctx);
        let panel = &mut app.ui.stroke_panel;
        for gesture in [&mut panel.weight_gesture, &mut panel.editor_gesture, &mut panel.scale_gesture] {
            gesture.held = Some((target.clone(), target.clone()));
        }
        let before = gestures(&app);
        app.run("stroke.set", json!({"weight": 7.0})).unwrap();
        assert_ne!(edit_target(&app, &ctx), target);

        let panel = Panel::new(app, |app, ui| {
            let (ctx, width) = (ui.ctx().clone(), ui.available_width());
            measure::run(&ctx, || craft::ui::layout::measure_slot(ui, width, |unseen| show(app, unseen)));
        });
        assert_eq!(gestures(&panel.app()), before, "weight, editor and scale");
    }

    /// A canceled gesture puts back the arrowhead scales and the dash lengths that it changed, added or removed. The ones
    /// that a command changed between or after the gesture's edits stay, and so does a length that the gesture added when a
    /// command added another one after it. A dashed pattern stays when the lengths put back would leave only zeros.
    #[test]
    fn a_canceled_gesture_puts_back_the_scales_and_lengths_it_changed() {
        let (own, other, scales) = (true, false, (100.0, 100.0));
        for (control, start, edits, kept) in [
            (
                "arrowScale",
                vec![12.0],
                vec![(own, (2.0, 100.0), vec![12.0]), (other, (2.0, 70.0), vec![12.0]), (own, (25.0, 70.0), vec![12.0])],
                ((100.0, 70.0), vec![12.0]),
            ),
            ("arrowScale", vec![12.0], vec![(own, (25.0, 25.0), vec![12.0]), (other, (25.0, 70.0), vec![12.0])], ((100.0, 70.0), vec![12.0])),
            (
                "dash",
                vec![12.0, 12.0],
                vec![(own, scales, vec![2.0, 12.0]), (other, scales, vec![2.0, 30.0]), (own, scales, vec![25.0, 30.0])],
                (scales, vec![12.0, 30.0]),
            ),
            ("dash", vec![12.0, 12.0, 5.0, 5.0], vec![(own, scales, vec![12.0]), (other, scales, vec![20.0])], (scales, vec![20.0, 12.0, 5.0, 5.0])),
            ("dash", vec![12.0], vec![(own, scales, vec![12.0, 3.0]), (other, scales, vec![20.0, 3.0])], (scales, vec![20.0])),
            ("dash", vec![12.0], vec![(own, scales, vec![12.0, 3.0]), (other, scales, vec![12.0, 3.0, 9.0])], (scales, vec![12.0, 3.0, 9.0])),
            (
                "dash",
                vec![12.0],
                vec![(own, scales, vec![12.0, 3.0]), (other, scales, vec![12.0, 3.0, 9.0]), (own, scales, vec![12.0, 4.0, 9.0])],
                (scales, vec![12.0, 4.0, 9.0]),
            ),
            (
                "dash",
                vec![12.0, 12.0],
                vec![(own, scales, vec![12.0, 12.0, 0.0, 25.0]), (other, scales, vec![12.0, 12.0, 9.0, 25.0])],
                (scales, vec![12.0, 12.0, 9.0]),
            ),
            ("dash", vec![0.0, 12.0], vec![(own, scales, vec![25.0, 12.0]), (other, scales, vec![25.0, 0.0])], (scales, vec![25.0, 0.0])),
        ] {
            let case = format!("{control} {start:?}, then {edits:?}");
            let mut app = crate::testing::labels::app();
            app.run("stroke.set", json!({ "dash": start })).unwrap();
            let mut paint = app.session.paint.clone();
            let mut gesture = ControlGesture {
                id: GestureId::new(1),
                control,
                before: paint.clone(),
                applied: None,
                moved: false,
                template_moved: false,
                brushed: None,
                edited: EditedParts::default(),
            };
            for (by_gesture, scales, lengths) in edits {
                let was = paint.clone();
                let st = template_stroke_mut(&mut paint).unwrap();
                st.arrow_scale = scales;
                st.dash.as_mut().unwrap().pattern = lengths;
                if by_gesture {
                    gesture.note_others(&was);
                    gesture.note_own(&was, &paint);
                }
            }
            restore_defaults(&mut paint, &gesture);
            let st = template_stroke(&paint);
            assert_eq!((st.arrow_scale, st.dash.unwrap().pattern), kept, "{case}");
        }
    }

    #[test]
    fn weight_target_retains_committed_own_edit_and_resets_on_an_external_edit() {
        let (mut app, _) = profiled_line(None);
        let ctx = egui::Context::default();
        let mut gesture = FieldGesture::default();
        let start = gesture_target(&mut gesture, edit_target(&app, &ctx));
        app.run("stroke.set", json!({"weight": 7.0})).unwrap();
        let produced = edit_target(&app, &ctx);
        let events = craft::behavior::EditEvents::from(EditEvent::commit(GestureId::new(1), Mixed::Same(6.0), 7.0));
        remember_weight_target(&mut gesture, &start, &events, produced.clone());
        assert_eq!(gesture_target(&mut gesture, produced), start);
        app.run("stroke.set", json!({"weight": 8.0})).unwrap();
        assert_ne!(gesture_target(&mut gesture, edit_target(&app, &ctx)), start);
        assert!(gesture.held.is_none());
    }

    #[test]
    fn paint_digest_tracks_stroke_width() {
        let paint = PaintDefaults::default();
        let mut changed = paint.clone();
        assert_eq!(paint_digest(&paint), paint_digest(&changed));
        changed.stroke_width += 1.0;
        assert_ne!(paint_digest(&paint), paint_digest(&changed));
    }

    #[test]
    fn editing_an_extended_dash_keeps_other_stroke_options_and_is_undoable() {
        use vectorcraft_engine::Session;
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        app.session.execute("shape.line", &json!({"x1": 10, "y1": 50, "x2": 90, "y2": 50})).unwrap();
        set(&mut app, json!({"dash": [0, 6, 0, 7, 0, 8, 0, 9], "dashOffset": 3, "alignDashes": true, "cap": "round"}));
        let before = current_stroke(&app).unwrap();
        let old = style_of(Some(&before));
        let new = old.with_dash_pairs(&[(0.0, Some(6.0)), (0.0, Some(7.0)), (0.0, Some(10.0))]);
        set(&mut app, params_of(&old, &new, StrokeField::Dash(5)));
        let after = current_stroke(&app).unwrap();
        let mut expected = before.clone();
        expected.dash.as_mut().unwrap().pattern[5] = 10.0;
        assert_eq!(after, expected, "the tail, offset, alignment, cap and other options stay");
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(current_stroke(&app).unwrap(), before);
        app.run("edit.redo", json!({})).unwrap();
        assert_eq!(current_stroke(&app).unwrap(), after);
    }

    /// A field group's running gesture keeps the target it began with while its own edits change the stroke, and
    /// takes the current target again once the gesture ends or the selection changes.
    #[test]
    fn a_gesture_keeps_its_starting_target_until_it_ends() {
        let (mut app, path) = profiled_line(None);
        let other = app.run("shape.line", json!({"x1": 10, "y1": 80, "x2": 90, "y2": 80})).unwrap();
        app.run("select.set", json!({"ids": [path["id"]]})).unwrap();
        let ctx = egui::Context::default();
        let shown = |target: &EditTarget| format!("{target:?}");
        let event = |e: EditEvent<f64>| craft::behavior::EditEvents::from(e);
        let id = GestureId::new(1);
        let mut gesture = FieldGesture::default();

        let start = edit_target(&app, &ctx);
        remember_gesture(&mut gesture, &start, &event(EditEvent::begin(id, Mixed::Same(10.0), std::sync::Arc::from("Miter"), None)), start.clone());
        app.run("stroke.set", json!({"miterLimit": 22})).unwrap();
        let fresh = edit_target(&app, &ctx);
        assert_ne!(shown(&fresh), shown(&start), "the gesture's own edit changes the stroke's target");
        remember_gesture(&mut gesture, &start, &craft::behavior::EditEvents::<f64>::new(), fresh.clone());
        let held = gesture_target(&mut gesture, fresh.clone());
        assert_eq!(shown(&held), shown(&start), "the running gesture keeps its starting target");

        remember_gesture(&mut gesture, &held, &event(EditEvent::commit(id, Mixed::Same(10.0), 22.0)), fresh.clone());
        let fresh = edit_target(&app, &ctx);
        assert_eq!(shown(&gesture_target(&mut gesture, fresh)), shown(&edit_target(&app, &ctx)), "a commit ends it");

        let start = edit_target(&app, &ctx);
        remember_gesture(&mut gesture, &start, &event(EditEvent::begin(id, Mixed::Same(22.0), std::sync::Arc::from("Miter"), None)), start.clone());
        app.run("select.set", json!({"ids": [other["id"]]})).unwrap();
        let fresh = edit_target(&app, &ctx);
        let now = gesture_target(&mut gesture, fresh);
        assert_ne!(shown(&now), shown(&start), "another selection ends the held target");
        assert!(gesture.held.is_none());
    }

    /// A floating panel that measures itself again in the pass that drew it shows no Scale field in that sizing run,
    /// and the typing the field holds goes on (#11437).
    #[test]
    fn a_sizing_run_keeps_the_scale_gesture_the_shown_field_holds() {
        /// The arrowhead rows shown, then measured again in the same pass with the same scope id.
        fn shown_then_measured(app: &mut VectorcraftApp, ui: &mut Ui) {
            let st = current_stroke(app);
            let target = edit_target(app, ui.ctx());
            arrow_rows(app, ui, st.as_ref(), &StrokeMixed::default(), target.clone());
            let mut sizing = ui.new_child(egui::UiBuilder::new().scope_id(ui.scope_id()).sizing_pass().invisible());
            arrow_rows(app, &mut sizing, st.as_ref(), &StrokeMixed::default(), target);
        }

        let (mut app, _) = profiled_line(None);
        app.run("stroke.set", json!({"startArrow": Arrowhead::ALL[0]})).unwrap();
        let mut panel = Panel::new(app, shown_then_measured);
        let target = edit_target(&panel.app(), panel.ctx());
        let held = Some((target.clone(), target));
        panel.app().ui.stroke_panel.scale_gesture.held = held.clone();
        panel.frame();
        assert_eq!(panel.app().ui.stroke_panel.scale_gesture.held, held, "the sizing run ends no gesture");
    }

    /// #909: a profile many times the stroke's weight (made with the Width tool) draws inside its
    /// box, scaled by its widest point, and the plain bar keeps its look.
    #[test]
    fn wide_profiles_fit_their_preview() {
        let r = Rect::from_min_size(pos2(10.0, 10.0), egui::vec2(80.0, 16.0));
        let (top, bottom) = profile_outline(r, 1.0, Some(&[(0.0, 1.0, 1.0), (0.5, 10.0, 10.0), (1.0, 1.0, 1.0)]));
        let all: Vec<_> = top.iter().chain(&bottom).collect();
        let (highest, lowest) = all.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| (lo.min(p.y), hi.max(p.y)));
        assert!(highest >= r.top() && lowest <= r.bottom(), "the outline stays in its box: {all:?}");
        // How far the outline reaches from the box's middle line.
        let reach = |top: &[egui::Pos2], bottom: &[egui::Pos2]| top.iter().chain(bottom).map(|p| (p.y - r.center().y).abs()).fold(0.0, f32::max);
        let middle = reach(&top, &bottom);
        assert!((middle - (r.height() / 2.0 - 1.0)).abs() < 1e-3, "the widest point fills the box ({middle})");
        let (top, bottom) = profile_outline(r, 1.0, None);
        let plain = reach(&top, &bottom);
        assert!(plain > 0.0 && plain <= 0.35 * (r.height() / 2.0 - 1.0) + 1e-3, "the plain bar keeps its look ({plain})");
    }

    #[test]
    fn custom_arrowhead_thumbnails_preserve_where_the_stroke_ends() {
        use craft_geom::{PathData, Point, SubPath};
        use vectorcraft_doc::CustomArrowhead;

        let outline = PathData::single(SubPath::polyline(&[Point::new(0.0, -60.0), Point::new(4.0, 60.0), Point::new(4.0, -60.0)], true));
        let custom = CustomArrowhead::new("Wide Flag".into(), outline);
        let halfway = Arrowhead::Custom(std::sync::Arc::new(custom.clone()));
        let explicit_stop = Arrowhead::Custom(std::sync::Arc::new(custom.with_stop(0.75)));
        assert_ne!(arrow_key(Some(&halfway)), arrow_key(Some(&explicit_stop)), "each stroke attachment needs its own thumbnail");

        let preview = arrow_doc(Some(explicit_stop), true, 56.0, 22.0).unwrap();
        let node = preview.node(preview.selectable_art()[0]).unwrap();
        let Some(Arrowhead::Custom(head)) = &node.appearance.stroke().unwrap().start_arrow else {
            panic!("the preview should draw the custom arrowhead");
        };
        // The preview has 10 points above the line. At the minimum weight, 60 units would need 15.
        assert_eq!(head.stop, Some(0.5));
    }

    #[test]
    fn width_profile_thumbnails_keep_sharp_changes_and_visible_endpoints() {
        let r = Rect::from_min_size(pos2(10.0, 10.0), egui::vec2(80.0, 16.0));
        let pulse =
            [(0.0, 1.0, 1.0), (0.47, 1.0, 1.0), (0.47, 10.0, 10.0), (0.475, 10.0, 10.0), (0.49, 10.0, 10.0), (0.49, 1.0, 1.0), (1.0, 1.0, 1.0)];
        let long_pulse: Vec<_> = std::iter::once(pulse[0])
            .chain((1..=512).flat_map(|i| [(f64::from(i) / 1200.0, 1.0, 1.0); 2]))
            .chain(pulse[1..].iter().copied())
            .collect();
        for profile in [&pulse[..], long_pulse.as_slice()] {
            let (top, _) = profile_outline(r, 1.0, Some(profile));
            for t in [0.47, 0.49] {
                let x = r.left() + t * r.width();
                let edge: Vec<_> = top.iter().filter(|point| (point.x - x).abs() < 1e-3).collect();
                assert_eq!(edge.len(), 2, "both sides of each step remain");
                assert!((edge[1].y - edge[0].y).abs() > 5.0, "the step keeps its height");
            }
        }

        let with_taper: Vec<_> =
            long_pulse.iter().copied().filter(|p| p.0 < 0.47).chain([(0.475, 1.0, 1.0), (0.475, 10.0, 10.0), (0.485, 1.0, 1.0), pulse[6]]).collect();
        let (top, _) = profile_outline(r, 1.0, Some(&with_taper));
        let taper_end = r.left() + 0.485 * r.width();
        assert!(top.iter().any(|p| (p.x - taper_end).abs() < 1e-3 && p.y > r.top() + 5.0), "the continuous knot sets where the taper ends");

        let plateau = [(0.0, 1.0, 1.0), (0.4945, 1.0, 1.0), (0.4945, 10.0, 10.0), (0.502, 10.0, 10.0), (0.502, 1.0, 1.0), pulse[6]];
        let (top, _) = profile_outline(r, 1.0, Some(&plateau));
        assert!(top[0].y > r.top() + 5.0, "a grid sample cannot split a visible plateau for scaling");

        let narrow: Vec<_> = long_pulse
            .iter()
            .copied()
            .filter(|p| p.0 < 0.47)
            .chain([(0.47, 1.0, 1.0), (0.47, 100.0, 100.0), (0.4701, 100.0, 100.0), (0.4702, 1.0, 1.0), pulse[6]])
            .collect();
        let (top, _) = profile_outline(r, 1.0, Some(&narrow));
        assert!(top.iter().all(|p| (p.y - (r.top() + 1.0)).abs() < 1e-3), "adding distant knots cannot make a subpixel spike visible");

        let continuous: Vec<_> = long_pulse
            .iter()
            .copied()
            .filter(|p| p.0 < 0.47)
            .chain([(0.47, 1.0, 1.0), (0.4799, 1.1, 1.1), (0.48, 100.0, 100.0), (0.4801, 1.1, 1.1), (0.49, 1.0, 1.0), pulse[6]])
            .collect();
        let (top, _) = profile_outline(r, 1.0, Some(&continuous));
        assert!(top[0].y < r.top() + 3.0, "a subpixel continuous peak cannot shrink the whole stroke");

        let endpoints = [(0.0, 100.0, 100.0), (0.0, 1.0, 1.0), (1.0, 1.0, 1.0), (1.0, 100.0, 100.0)];
        let (top, bottom) = profile_outline(r, 1.0, Some(&endpoints));
        assert!(top.iter().all(|p| (p.y - (r.top() + 1.0)).abs() < 1e-3));
        assert!(!bottom.is_empty());
        assert!(bottom.iter().all(|p| (p.y - (r.bottom() - 1.0)).abs() < 1e-3));

        let cluster = [(0.0, 1.0, 1.0), (0.48, 1.0, 1.0), (0.48 + 2e-10, 100.0, 100.0), (0.48 + 5e-10, 1.0, 1.0), (1.0, 1.0, 1.0)];
        let (top, _) = profile_outline(r, 1.0, Some(&cluster));
        assert!(top.iter().all(|p| (p.y - (r.top() + 1.0)).abs() < 1e-3), "the preview samples the same exposed widths as the stroke");

        let nearby = [(0.0, 1.0, 1.0), (0.48, 1.0, 1.0), (0.48, 10.0, 10.0), (0.48000005, 10.0, 10.0), (0.48000005, 1.0, 1.0), (1.0, 1.0, 1.0)];
        let wide = Rect::from_min_size(r.min, egui::vec2(20_000_000.0, r.height()));
        let (top, _) = profile_outline(wide, 1.0, Some(&nearby));
        let falling = wide.left() + 0.48000005_f32 * wide.width();
        let outgoing = top.iter().rfind(|point| point.x == falling).unwrap();
        assert!(outgoing.y > wide.top() + 5.0, "the second step ends the pulse");
        for thumbnail in [r, r.translate(egui::vec2(1000.0, 0.0))] {
            let (top, _) = profile_outline(thumbnail, 1.0, Some(&nearby));
            assert!(top.iter().all(|p| (p.y - (r.top() + 1.0)).abs() < 1e-3), "a subpixel pulse cannot change the scale as the panel moves");
        }

        let collapsed = [(0.0, 1.0, 1.0), (0.48 - 2e-9, 1.0, 1.0), (0.48, 100.0, 100.0), (0.48 + 2e-9, 1.0, 1.0), (1.0, 1.0, 1.0)];
        let (top, _) = profile_outline(r, 1.0, Some(&collapsed));
        assert!(top.iter().all(|p| (p.y - (r.top() + 1.0)).abs() < 1e-3), "a peak collapsed to one x cannot scale the thumbnail");
    }

    #[test]
    fn width_profile_thumbnails_keep_a_late_peak() {
        let r = Rect::from_min_size(pos2(10.0, 10.0), egui::vec2(80.0, 16.0));
        let mut noisy: Vec<_> = (0..514)
            .map(|i| {
                let width = if i % 2 == 0 { 1.0 } else { 1.01 };
                (f64::from(i) / 1200.0, width, width)
            })
            .collect();
        noisy.extend([(0.474, 1.0, 1.0), (0.48, 10.0, 10.0), (0.486, 1.0, 1.0), (1.0, 1.0, 1.0)]);
        let (top, _) = profile_outline(r, 1.0, Some(&noisy));
        let peak_x = r.left() + 0.48 * r.width();
        assert!(top.iter().any(|p| (p.x - peak_x).abs() < 1e-3 && p.y < r.top() + 2.0), "the later peak survives the earlier small turns");
    }

    #[test]
    fn width_profile_thumbnails_keep_a_sharp_peak_with_a_small_step() {
        let r = Rect::from_min_size(pos2(10.0, 10.0), egui::vec2(80.0, 16.0));
        let mut noisy = Vec::new();
        // Fill both candidate budgets with small, frequent turns and steps.
        for i in 0..514 {
            let t = f64::from(i * 3) / 10000.0;
            noisy.extend([(t, 1.0, 1.0), (t, 1.1, 1.1), (t + 0.0001, 1.0, 1.0), (t + 0.0002, 1.0, 1.0)]);
        }
        // A later steep peak between regular samples, with a nearly invisible step at its tip.
        noisy.extend([
            (0.47399, 1.0, 1.0),
            (0.474, 1.0, 1.0),
            (0.48, 10.0, 10.0),
            (0.48, 10.000001, 10.000001),
            (0.486, 1.0, 1.0),
            (0.48601, 1.0, 1.0),
            (1.0, 1.0, 1.0),
        ]);
        let (top, _) = profile_outline(r, 1.0, Some(&noisy));
        let peak_x = r.left() + 0.48 * r.width();
        assert!(top.iter().any(|p| (p.x - peak_x).abs() < 1e-3 && p.y < r.top() + 2.0), "a small step must not hide the large bend");
    }

    #[test]
    fn width_profile_thumbnails_keep_continuous_peaks_after_selected_steps() {
        let r = Rect::from_min_size(pos2(10.0, 10.0), egui::vec2(80.0, 16.0));
        let mut profile = Vec::new();
        for i in 0..514 {
            let t = f64::from(i * 3 + 1) / 10000.0;
            let (before, after) = if i % 2 == 0 { (1.0, 3.0) } else { (3.0, 1.0) };
            profile.extend([(t - 0.0001, before, before), (t, before, before), (t, after, after), (t + 0.0001, after, after)]);
        }
        profile.extend([(0.474, 1.0, 1.0), (0.48, 1.8, 1.8), (0.486, 1.0, 1.0), (1.0, 1.0, 1.0)]);
        let (top, _) = profile_outline(r, 1.0, Some(&profile));
        let peak_x = r.left() + 0.48 * r.width();
        assert!(top.iter().any(|p| (p.x - peak_x).abs() < 1e-3 && p.y < top[0].y - 0.5), "selected steps must not crowd out the continuous peak");
    }

    #[test]
    fn width_profile_thumbnails_do_not_widen_a_short_taper() {
        let r = Rect::from_min_size(pos2(10.0, 10.0), egui::vec2(80.0, 16.0));
        let flat = (0..514).map(|i| (f64::from(i) / 1200.0, 1.0, 1.0));
        let short_taper: Vec<_> = flat
            .chain([(0.47, 1.0, 1.0), (0.47, 10.0, 10.0), (0.47001, 9.999, 9.999), (0.4702, 1.1, 1.1), (0.49, 1.02, 1.02), (1.0, 1.0, 1.0)])
            .collect();
        let (top, _) = profile_outline(r, 1.0, Some(&short_taper));
        assert!(top[0].y < r.top() + 3.0, "the short taper cannot shrink the baseline");
    }

    #[test]
    fn while_typing_the_panel_strokes_the_selected_characters() {
        use vectorcraft_doc::{LineJoin, NodeKind};
        use vectorcraft_engine::{Session, ViewInfo};
        use vectorcraft_tools::{PointerEvent, PointerKind};
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.session.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
        let v = ViewInfo::default();
        app.session.select_tool("type", v).unwrap();
        for k in [PointerKind::Down, PointerKind::Up] {
            app.session.pointer(&PointerEvent::new(k, 50.0, 200.0), v).unwrap();
        }
        app.session.tool_text("Make this bold", v).unwrap();
        app.session.set_tool_option("select", &json!({"start": 5, "end": 9}));
        set(&mut app, json!({"weight": 4, "join": "round"}));
        let id = app.session.active().unwrap().selection.objects[0];
        let NodeKind::Text(t) = &app.session.active().unwrap().doc.node(id).unwrap().kind else { panic!("type") };
        let joins: Vec<(&str, LineJoin, f64)> = t.runs.iter().map(|r| (r.text.as_str(), r.style.stroke_join, r.style.stroke_width)).collect();
        assert_eq!(joins, [("Make ", LineJoin::Miter, 0.0), ("this", LineJoin::Round, 4.0), (" bold", LineJoin::Miter, 0.0)]);
        // The panel shows the selected characters' stroke.
        assert_eq!(current_stroke(&app).map(|s| (s.join, s.width)), Some((LineJoin::Round, 4.0)));
        Panel::new(app, show).frame();
    }

    /// Closing the last document during a Uniform preview ends the gesture even though the picker still shows Uniform.
    /// A new document opened under the list closes it without changing its defaults and the old gesture does not resume;
    /// a preview in a list opened again runs in its own edit scope, and Escape puts its defaults back.
    #[test]
    fn closing_the_last_document_ends_a_keyboard_profile_preview() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        app.run("stroke.set", json!({"profile": "lens"})).unwrap();
        let before = app.session.new_art_stroke().profile;
        let mut panel = Panel::new(app, show);
        panel.focus(tl!("Profile"));
        panel.key(egui::Key::ArrowDown, egui::Modifiers::ALT);
        panel.key(egui::Key::ArrowUp, egui::Modifiers::NONE);
        let preview = panel.app().session.new_art_stroke().profile;
        assert_ne!(preview, before, "the key previews a different default profile");
        assert!(preview.is_none(), "the preview matches the Uniform value shown without a document");
        assert!(select_running(&panel.app(), "profile"), "the preview has an open scope");
        let id = panel.app().ui.stroke_panel.control_gesture.as_ref().unwrap().id;

        panel.app().session.execute("file.close", &json!({"index": 0})).unwrap();
        panel.frame();
        assert!(!select_running(&panel.app(), "profile"), "the preview no longer runs");
        assert!(panel.app().ui.stroke_panel.control_gesture.is_none(), "the gesture is cleared");
        assert!(!panel.app().edit_scopes.contains_key(&id), "the gesture's edit scope is closed");
        assert_eq!(panel.app().session.new_art_stroke().profile, preview, "the document change keeps the previewed default");

        panel.app().run("file.new", json!({"width": 100, "height": 100})).unwrap();
        let was = panel.app().session.paint.clone();
        panel.frame();
        assert_eq!(panel.app().session.paint, was, "the new document's first frame leaves its defaults as they were");
        assert!(!panel.shows_role(tl!("Lens"), craft::ui::contract::Role::LIST_BOX_OPTION), "the new document closes the profile list");
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        assert_eq!(panel.app().session.paint, was, "Escape leaves the new document's defaults as they were");
        assert!(panel.app().ui.stroke_panel.control_gesture.as_ref().is_none_or(|gesture| gesture.id != id), "the old gesture does not resume");

        panel.focus(tl!("Profile"));
        panel.key(egui::Key::ArrowDown, egui::Modifiers::ALT);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        assert_ne!(panel.app().session.paint, was, "the key previews a profile in the new document");
        assert!(select_running(&panel.app(), "profile"), "the preview runs in its own edit scope");
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        assert_eq!(panel.app().session.paint, was, "Escape puts back the defaults the preview changed");
    }

    /// A Profile list browsed with no document open runs a gesture that nothing applies, so a document opened under it
    /// draws the select under a new key; the new document's defaults stay as they were, Escape included.
    #[test]
    fn a_profile_list_browsed_with_no_document_previews_nothing_in_a_new_one() {
        let mut panel = Panel::new(VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default()), show);
        panel.focus(tl!("Profile"));
        panel.key(egui::Key::ArrowDown, egui::Modifiers::ALT);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        assert!(panel.shows_role(tl!("Lens"), craft::ui::contract::Role::LIST_BOX_OPTION), "the profile list is open");
        assert!(panel.app().ui.stroke_panel.profile_orphaned, "the browsing gesture runs with no document to hold it");
        let key = panel.app().ui.stroke_panel.profile_generation;

        panel.app().session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let was = panel.app().session.paint.clone();
        panel.frame();
        assert_ne!(panel.app().ui.stroke_panel.profile_generation, key, "the new document draws the select under a new key");
        assert!(!panel.shows_role(tl!("Lens"), craft::ui::contract::Role::LIST_BOX_OPTION), "the new document closes the profile list");
        assert_eq!(panel.app().session.paint, was, "the new document's first frame leaves its defaults as they were");
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        assert_eq!(panel.app().session.paint, was, "the new document's defaults are as they were");
        assert!(!select_running(&panel.app(), "profile"), "no profile gesture runs in the new document");
    }
}
