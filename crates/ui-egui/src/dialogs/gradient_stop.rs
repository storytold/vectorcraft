//! The gradient stop popover: double-clicking a stop on the Gradient tool's annotator (or the
//! Gradient panel's slider) edits it next to its chip — its colour (the Color panel's controls,
//! or a document swatch, which stays linked when it is a global or spot colour), opacity and
//! location. It edits the selected stop (`gradient.selectStop`) through `paint.editGradient`, and
//! closes on Escape or a press elsewhere. On a freeform gradient it edits the selected point
//! (`paint.freeform.selectPoint`) instead: its colour, opacity and spread, through
//! `paint.freeform.setPoint`.
//!
//! Dragging its title bar moves it (#862); it stays where it was dropped while it is open, and the
//! next opening places it from its anchor again.
//!
//! The popover is a `StackDialog` on the dialog host. It holds plain data that `pump` pushes each
//! frame (the target's values, the swatches, what the Color panel shows, where it goes) and files what
//! the user did for `pump` to apply, since `show` has no app.
//!
//! Fields: `tab` (`color` or `swatches`). Agents can set `color` (hex), `opacity` and `location` (a
//! point: `spread`) as percentages, and confirm; confirming reports no stop index. A stop refuses
//! `spread`, and a point refuses `location`.

use std::sync::Arc;

use craft::behavior::{EditEvent, GestureId, IconId};
use craft::color_ui::palette::SwatchKind;
use craft::color_ui::ui::{
    ColorPanel, ColorPanelLayout, ColorPanelMode, ColorPanelOutput, ColorPanelShown, ColorPanelState, ColorPanelWords, DropperButton, PickedColor,
    SwatchPalette,
};
use craft::keymap::CommandRef;
use craft::theme::variant::Tone;
use craft::theme::{ModelValues, Srgba};
use craft::ui::buttons::Button;
use craft::ui::choice::Segmented;
use craft::ui::contract::overlay::Anchor as OverlayAnchor;
use craft::ui::contract::{Bind, EditResponse, Entry, LeastWidth, PopupKind, Scroll, Show as _, ShowContainer as _, Trigger};
use craft::ui::dialog::{DialogId, DialogResult, DialogStack, FieldRefusal, StackDialog, dialog_id};
use craft::ui::form::Field;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::notices::Notice;
use craft::ui::popover::Popover;
use craft::ui::runtime::env::{Env, Label, UnitKind};
use craft::ui::runtime::measure;
use craft::ui::runtime::overlay::CloseReason;
use craft::ui::runtime::windows::WindowHost;
use craft::ui::sections::{HeaderAction, HeaderStrength, TitleRow};
use craft::ui::text::NumberField;
use craft_geom::{Point, Rect};
use egui::{Pos2, Ui, vec2};
use serde_json::{Value, json};
use vectorcraft_color::gradient::move_stop;
use vectorcraft_color::value::hex_with_alpha;
use vectorcraft_color::{Color, FreeformPoint, GradientKind, GradientPaint, Paint};
use vectorcraft_doc::NodeId;
use vectorcraft_engine::GradientEditPaints;
use vectorcraft_tools::params::color_json;

use crate::VectorcraftApp;
use crate::edits::apply_number;
use crate::panels::color::indicator_color;
use crate::panels::gradient::{edit_stop, edits_points, retire_ended_location_scrub, select_stop, shown_proxy_points, try_edit_point};
use crate::panels::{HeldSize, Live, active_paint, c32, held_size};

/// The dialog kind of the gradient stop popover.
pub const KIND: &str = "gradientStop";

/// Where the popover opens: under the Gradient panel's control that opened it, or beside the art, from the chip of
/// a stop on the canvas (a document point).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Anchor {
    /// The screen rect of the panel control that opened it (a stop on the slider, a color chip): the press that
    /// opens it from that control does not close it.
    Opener(egui::Rect),
    /// A stop's or point's chip on the canvas, in document coordinates.
    Chip(Point),
}

/// What the popover edits: the selected stop of the gradient behind the active proxy (with all
/// its stops), or the selected point of a freeform gradient.
enum Target {
    Stop(Box<GradientPaint>, usize),
    Point(Box<GradientPaint>, FreeformPoint, usize),
}

/// The paint target and selected stop or point shown when the popover opened.
#[derive(Clone, PartialEq, Eq)]
struct TargetKey {
    /// The document's uid and revert count: File > Revert keeps the uid and replaces the content.
    document: (u64, u64),
    objects: Vec<NodeId>,
    item: Option<usize>,
    fill: bool,
    tool_paint: bool,
    point: bool,
    index: usize,
}

impl TargetKey {
    fn of(app: &VectorcraftApp, target: &Target) -> Option<Self> {
        let doc = app.session.active()?;
        let fill = app.session.fill_active;
        let (point, index) = match target {
            Target::Stop(_, index) => (false, *index),
            Target::Point(_, _, index) => (true, *index),
        };
        Some(Self {
            document: (doc.uid, doc.reverts),
            objects: doc.selection.objects.clone(),
            item: app.session.appearance_item(),
            fill,
            tool_paint: app.session.tool_paints(!fill),
            point,
            index,
        })
    }

    fn matches(&self, app: &VectorcraftApp, target: &Target) -> bool {
        Self::of(app, target).as_ref() == Some(self)
    }
}

/// The swatch last picked in the Swatches view and the stop or point it is picked for.
#[derive(Clone)]
struct PickedSwatch {
    target: TargetKey,
    name: String,
}

impl PickedSwatch {
    /// The active document's swatch `name`, picked for `target`.
    fn of(app: &VectorcraftApp, target: &Target, name: &str) -> Option<Self> {
        let key = TargetKey::of(app, target)?;
        app.session.active()?.doc.swatch(name)?;
        Some(Self { target: key, name: name.to_owned() })
    }
}

/// The gradient in that slot as the popover last saw it, including any live edits it applied.
#[derive(Clone)]
struct TargetOwner {
    key: TargetKey,
    paints: Arc<TargetPaints>,
    /// The history step when the popover took `paints`.
    step: Option<(u64, u64)>,
    /// The document's count of Undo and Redo steps as of the popover's last pass.
    restores: Option<u64>,
    /// The paints the popover owned before its own later edits, newest last, each with the history step it was
    /// current at and the stop or point it edited then, so that Undo and Redo of those edits keep it open on the
    /// same stop or point.
    earlier: Vec<Earlier>,
}

#[derive(Clone)]
struct Earlier {
    step: Option<(u64, u64)>,
    key: TargetKey,
    paints: Arc<TargetPaints>,
}

struct TargetPaints {
    shown: GradientPaint,
    edited: GradientEditPaints,
}

impl TargetOwner {
    /// The most earlier paints kept.
    const EARLIER: usize = 32;

    fn new(key: TargetKey, paints: Arc<TargetPaints>, step: Option<(u64, u64)>, restores: Option<u64>) -> Self {
        Self { key, paints, step, restores, earlier: Vec::new() }
    }

    fn matches(&self, app: &VectorcraftApp, target: &Target) -> bool {
        self.key.matches(app, target) && self.owns(app, target, &self.paints)
    }

    /// The earlier owned paint and stop or point that the target shows now after Undo or Redo of one of the popover's
    /// own edits. A stop selected after Undo that is not the one that paint belonged to matches nothing, and so does
    /// an earlier paint set again by anything other than Undo or Redo.
    fn owned_earlier(&self, app: &VectorcraftApp, target: &Target, restores: Option<u64>) -> Option<TargetKey> {
        if restores == self.restores {
            return None;
        }
        self.earlier.iter().rev().find(|e| e.key.matches(app, target) && self.owns(app, target, &e.paints)).map(|e| e.key.clone())
    }

    fn owns(&self, app: &VectorcraftApp, target: &Target, paints: &TargetPaints) -> bool {
        paints.shown == *target.paint() && app.session.gradient_edit_paints(!self.key.fill).is_ok_and(|now| now == paints.edited)
    }

    /// The popover now owns `paints`, taken at history step `step`; the paints it owned until now are kept as earlier
    /// ones, with `was`, the stop or point they belonged to.
    fn adopt(&mut self, paints: Arc<TargetPaints>, was: TargetKey, step: Option<(u64, u64)>) {
        let old = std::mem::replace(&mut self.paints, paints);
        let old_step = std::mem::replace(&mut self.step, step);
        self.earlier.retain(|e| !Arc::ptr_eq(&e.paints, &old));
        // Undo and Redo return only to the first or the last paints of one history step. The samples of a live drag
        // between them replace each other, so a long drag does not push out the paints before it.
        if let [.., before, last] = self.earlier.as_slice()
            && before.step == old_step
            && last.step == old_step
        {
            self.earlier.pop();
        }
        self.earlier.push(Earlier { step: old_step, key: was, paints: old });
        if self.earlier.len() > Self::EARLIER {
            self.earlier.remove(0);
        }
    }
}

impl Target {
    fn paint(&self) -> &GradientPaint {
        match self {
            Self::Stop(paint, _) | Self::Point(paint, _, _) => paint,
        }
    }

    fn color(&self) -> Color {
        match self {
            Target::Stop(paint, i) => paint.gradient.stops[*i].color,
            Target::Point(_, p, _) => p.color,
        }
    }
    fn opacity(&self) -> f32 {
        match self {
            Target::Stop(paint, i) => paint.gradient.stops[*i].opacity,
            Target::Point(_, p, _) => p.opacity,
        }
    }
    /// The location of a stop or the spread of a point, 0 to 1.
    fn amount(&self) -> f32 {
        match self {
            Target::Stop(paint, i) => paint.gradient.stops[*i].offset,
            Target::Point(_, p, _) => p.spread,
        }
    }

    /// The stop or point as what the embedded Color panel edits and shows.
    fn panel_target(&self, app: &VectorcraftApp) -> crate::panels::color::Target {
        match self {
            Target::Stop(paint, i) => crate::panels::color::Target::stop(app, Paint::Gradient(paint.clone()), *i),
            Target::Point(_, p, i) => crate::panels::color::Target::Point { index: *i, color: p.color },
        }
    }
}

/// The selected freeform point, or the stop shown as selected ([`vectorcraft_engine::Session::shown_stop`]): while a
/// preview moves the selected stop to another index, the stop the Color and Gradient panels show and edit.
fn selected(app: &VectorcraftApp) -> Option<Target> {
    let Paint::Gradient(g) = active_paint(app) else { return None };
    if edits_points(app, &g) {
        let f = shown_proxy_points(app, &g);
        let i = app.session.selected_freeform_point().filter(|i| *i < f.points.len())?;
        let point = f.points[i];
        return Some(Target::Point(g, point, i));
    }
    let i = app.session.shown_stop().filter(|i| *i < g.gradient.stops.len())?;
    Some(Target::Stop(g, i))
}

/// The stop or point the open popover edits, for a Color mode command that names the popover as its target.
pub(crate) fn mode_target(app: &VectorcraftApp) -> Result<crate::panels::color::Target, String> {
    let target = selected(app).ok_or_else(|| tl!("A gradient stop or point must be selected").to_string())?;
    let open = app.dialogs().is_some_and(|dialogs| {
        dialogs.with(|host| host.get_by_id::<GradientStopPopover>(dialog_id(KIND)).is_some_and(|popover| popover.target.matches(app, &target)))
    });
    if !open {
        return Err(tl!("The gradient stop popover target has changed").into());
    }
    Ok(target.panel_target(app))
}

/// Solid colors of the document's swatches (groups included), with their names, and the entry the target's color
/// comes from: a linked color's tint swatch for that tint, or its global swatch at 100%; an unlinked color's process
/// swatch of that very color. Where several entries qualify, `picked`, the swatch last picked in the popover for this
/// target, is the one.
fn swatch_colors(app: &VectorcraftApp, target: &Target, picked: Option<&PickedSwatch>) -> (Vec<(String, Color)>, Vec<SwatchKind>, Option<usize>) {
    let Some(st) = app.session.active() else { return (vec![], vec![], None) };
    let picked = picked.filter(|p| p.target.matches(app, target));
    let (link, color) = match target {
        Target::Stop(paint, i) => {
            let stop = &paint.gradient.stops[*i];
            (stop.swatch.as_deref().map(|base| (base, stop.tint)), stop.color)
        }
        Target::Point(_, point, _) => (None, point.color),
    };
    let mut colors = Vec::new();
    let mut kinds = Vec::new();
    let index = crate::panels::swatches::index_of(app);
    let mut selected = None;
    for swatch in st.doc.swatches_iter() {
        let is_picked = picked.is_some_and(|p| p.name == swatch.name);
        let Some(own) = swatch.paint.color() else { continue };
        // Picking this swatch would give the target the color and link it has now.
        let source = match (link, swatch.tint_of()) {
            (Some((base, tint)), Some((of, own_tint))) => of == base && same_tint(tint, own_tint),
            (Some((base, tint)), None) => swatch.global && swatch.name == base && same_tint(tint, 1.0),
            (None, _) => !swatch.global && matches!(swatch.paint, Paint::Solid { color: c, swatch: None, .. } if c == color),
        };
        if source && (selected.is_none() || is_picked) {
            selected = Some(colors.len());
        }
        colors.push((swatch.name.clone(), own));
        let (_, global, spot) = crate::panels::swatches::shown(&st.doc, &index, swatch);
        kinds.push(if spot {
            SwatchKind::Spot
        } else if global {
            SwatchKind::Global
        } else {
            SwatchKind::Process
        });
    }
    (colors, kinds, selected)
}

/// Whether two tints are the same: stop commands carry a tint as a floating-point percentage.
fn same_tint(first: f32, second: f32) -> bool {
    (first - second).abs() <= 2.0 * f32::EPSILON
}

/// The popover's two views.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tab {
    /// The Color panel's controls.
    #[default]
    Color,
    /// The document's swatches.
    Swatches,
}

impl Tab {
    /// The tab's name in the `tab` field.
    fn id(self) -> &'static str {
        match self {
            Tab::Color => "color",
            Tab::Swatches => "swatches",
        }
    }
}

/// The fields set from outside the popover or edited in it, as percentages where the field is one; each `None` is
/// a field left alone.
#[derive(Clone, Debug, Default, PartialEq)]
struct PopoverFields {
    color: Option<Color>,
    opacity: Option<f64>,
    location: Option<f64>,
    spread: Option<f64>,
}

pub(crate) struct PopoverAnswer {
    target: TargetOwner,
    fields: PopoverFields,
}

/// The target's values and what the Color panel shows, as `pump` last pushed them.
#[derive(Clone)]
struct Feed {
    /// A freeform point (spread) rather than a stop (location).
    point: bool,
    color: Color,
    /// The colour as the panel and the swatches show it.
    current: Srgba,
    /// Percent.
    opacity: f64,
    /// Percent: the stop's location or the point's spread.
    amount: f64,
    swatches: Vec<(String, Color)>,
    /// The kinds of the solid swatches, in the same order as the swatch values and tiles.
    swatch_kinds: Vec<SwatchKind>,
    /// The entry of `swatches` the target's color comes from.
    selected_swatch: Option<usize>,
    /// Picking the displayed swatch changes at least one edited paint.
    displayed_swatch_changes_paints: bool,
    /// `swatches` as the palette draws them, in the same order: each color as [`indicator_color`] gives it.
    tiles: Vec<(Label, Srgba)>,
    shown: ColorPanelShown,
    /// The color's values in the rows `shown` names ([`crate::panels::color::shown_values`]).
    values: ModelValues,
}

/// What the user did in the popover since `pump` last took it.
#[derive(Default)]
struct Filed {
    fields: PopoverFields,
    /// The edits of the Opacity field's slider, in percent, in order.
    opacity_slides: Vec<EditResponse<Option<f64>>>,
    /// The running gesture of the Opacity field's slider or of its arrow, kept from pass to pass.
    opacity_gesture: Option<GestureId>,
    swatch: Option<(String, Color)>,
    /// Whether the pending swatch pick applies paint.
    swatch_changes_paints: bool,
    eyedropper: bool,
    color_picker: bool,
    panels: Vec<ColorPanelOutput>,
    /// A local mode choice: a Shift-cycle, or the point's Color mode menu.
    mode: Option<ColorPanelMode>,
}

/// The gradient stop popover.
pub(crate) struct GradientStopPopover {
    target: TargetOwner,
    /// Where it opened.
    pub(crate) anchor: Anchor,
    /// The view it shows.
    pub(crate) tab: Tab,
    /// The screen rect it hangs from (a point for an empty rect), as `pump` last placed it.
    at: egui::Rect,
    panel: ColorPanelState,
    feed: Option<Feed>,
    /// The swatch last picked in the Swatches view and the stop or point it was picked for.
    picked_swatch: Option<PickedSwatch>,
    /// The fields set from outside, applied at confirm.
    set: PopoverFields,
    filed: Filed,
    /// The Hide Options setting last applied to Color and the size reserved after the first real pass.
    view_size: Option<(bool, HeldSize)>,
}

impl GradientStopPopover {
    fn new(anchor: Anchor, target: TargetOwner) -> Self {
        Self {
            target,
            anchor,
            tab: Tab::default(),
            at: egui::Rect::from_min_size(Pos2::ZERO, egui::Vec2::ZERO),
            panel: ColorPanelState::default(),
            feed: None,
            picked_swatch: None,
            set: PopoverFields::default(),
            filed: Filed::default(),
            view_size: None,
        }
    }

    fn take_filed(&mut self) -> Filed {
        let next = Filed { opacity_gesture: self.filed.opacity_gesture, ..Filed::default() };
        std::mem::replace(&mut self.filed, next)
    }
}

fn rejects(field: &str, value: &Value) -> String {
    FieldRefusal::Rejects(value).message(field)
}

impl StackDialog for GradientStopPopover {
    type Result = PopoverAnswer;

    fn id(&self) -> DialogId {
        dialog_id(KIND)
    }

    /// A popover rather than a window: opening it leaves open the popover it was opened from (a Fill or Stroke chip's
    /// popover, or an Appearance row's Gradient popover).
    fn modeless(&self) -> bool {
        true
    }

    fn show(&mut self, ui: &mut Ui, _stack: &DialogStack) -> Option<DialogResult<PopoverAnswer>> {
        let Self { feed: Some(feed), tab, panel, filed, at, view_size, .. } = self else { return None };
        let mut open = true;
        let shown = Popover::new(tl!("Gradient stop"), Bind::bound(&mut open))
            .overlay(|overlay| overlay.anchor(OverlayAnchor::Rect(*at)))
            // A title bar the popover is moved by: only the bar moves it, never a press on a control in the body.
            .header(|ui, cx| {
                let shown = TitleRow::new(tl!("Gradient")).strength(HeaderStrength::Bar).actions([HeaderAction::Close]).show(ui);
                if shown.action == Some(HeaderAction::Close) {
                    cx.request_close();
                }
            })
            .close_on_enter(true)
            .show(ui, |ui, _| body(ui, feed, tab, panel, filed, view_size));
        if shown.inner == Some(true) {
            return Some(DialogResult::Cancel);
        }
        match shown.output.closed {
            Some(CloseReason::Enter) => self.confirm(ui.ctx()).map(DialogResult::Ok),
            Some(_) => Some(DialogResult::Cancel),
            None => None,
        }
    }

    fn json_fields(&self) -> Option<Value> {
        let mut fields = json!({ "tab": self.tab.id() });
        if let Some(feed) = &self.feed {
            let (key, set) = if feed.point { ("spread", self.set.spread) } else { ("location", self.set.location) };
            fields["color"] = json!(self.set.color.unwrap_or(feed.color).to_hex());
            fields["opacity"] = json!(self.set.opacity.unwrap_or(feed.opacity));
            fields[key] = json!(set.unwrap_or(feed.amount));
        }
        Some(fields)
    }

    super::batch::sets_all_or_none!(tab, set);

    fn set_json_field(&mut self, _ctx: &egui::Context, field: &str, value: Value) -> Result<(), String> {
        let number = || value.as_f64().ok_or_else(|| rejects(field, &value));
        match field {
            "tab" => {
                self.tab = match value.as_str() {
                    Some("color") => Tab::Color,
                    Some("swatches") => Tab::Swatches,
                    _ => return Err(rejects(field, &value)),
                }
            }
            "color" => {
                let hex = value.as_str().ok_or_else(|| rejects(field, &value))?;
                // Hex digits without an alpha part: `Color::from_hex` also takes a few colour names, and drops the alpha.
                let color = Srgba::from_hex(hex).filter(|_| !hex_with_alpha(hex)).and_then(|_| Color::from_hex(hex));
                self.set.color = Some(color.ok_or_else(|| format!("bad colour `{hex}` (#rrggbb)"))?);
            }
            "opacity" => self.set.opacity = Some(number()?),
            // The one of the two that the target has, as `json_fields` lists it.
            "location" if !self.target.key.point => self.set.location = Some(number()?),
            "spread" if self.target.key.point => self.set.spread = Some(number()?),
            _ => return Err(FieldRefusal::Unknown.message(field)),
        }
        Ok(())
    }

    /// OK (agents): the fields that were set, which `pump` applies; an untouched popover confirms to no change.
    fn confirm(&mut self, _ctx: &egui::Context) -> Option<PopoverAnswer> {
        Some(PopoverAnswer { target: self.target.clone(), fields: self.set.clone() })
    }
}

/// The popover's body: the tabs, the eyedropper and the Color panel or the swatches ([`show_view`]), then opacity and
/// location (a point: spread). What the user edits is filed in `filed`. On the first pass the view that is not shown is
/// measured without drawing it, and the shown view keeps the larger size of the two and the largest it takes later
/// (`view_size`), so switching views does not move the popover's edges or the opacity and location fields. A color mode with
/// more rows can grow the reserved size once. Hide Options lets the Color view settle at a new height, keeping its width.
fn body(ui: &mut Ui, feed: &Feed, tab: &mut Tab, panel: &mut ColorPanelState, filed: &mut Filed, view_size: &mut Option<(bool, HeldSize)>) -> bool {
    let mut outside = false;
    Stack::new().show(ui, |ui, _| {
        let hide_options = panel.hide_options;
        let color = *tab == Tab::Color;
        let (sized_for, mut size) = match *view_size {
            Some(saved) => {
                // Keep the real view's widget IDs after the measuring child is no longer needed.
                ui.skip_ahead_auto_ids(1);
                saved
            }
            None => {
                let mut hidden_tab = match *tab {
                    Tab::Color => Tab::Swatches,
                    Tab::Swatches => Tab::Color,
                };
                let mut hidden_panel = *panel;
                let ctx = ui.ctx().clone();
                let size = measure::run(&ctx, || {
                    let mut child = ui.new_child(egui::UiBuilder::new().id_salt("hidden gradient stop view").sizing_pass().invisible());
                    show_view(&mut child, feed, &mut hidden_tab, &mut hidden_panel, &mut Filed::default(), true);
                    child.min_rect().size()
                });
                (hide_options, HeldSize::with_minimum(size))
            }
        };
        if color && sized_for != hide_options {
            size.restart_height();
        }
        if *tab == Tab::Swatches {
            size.keep_height();
        }
        outside = held_size(ui, &mut size, |ui| show_view(ui, feed, tab, panel, filed, false));
        if !ui.is_sizing_pass() && !measure::active(ui.ctx()) {
            // A tab picked inside show_view takes its pending height change on the next pass.
            *view_size = Some((if color && *tab == Tab::Color { hide_options } else { sized_for }, size));
        }
        Row::new().show(ui, |ui, _| {
            use crate::panels::gradient::named;

            // The names of the Gradient panel's fields.
            opacity_field(ui, named(tl!("Opacity:")).to_owned(), feed.opacity, filed);
            let (label, amount) =
                if feed.point { (tl!("Spread:"), &mut filed.fields.spread) } else { (tl!("Location:"), &mut filed.fields.location) };
            *amount = percent_field(ui, named(label).to_owned(), feed.amount).or(*amount);
        });
    });
    outside
}

/// The tabs, the eyedropper and the Color panel or the swatches. With `measure_only` it shows no Color mode menu.
fn show_view(ui: &mut Ui, feed: &Feed, tab: &mut Tab, panel: &mut ColorPanelState, filed: &mut Filed, measure_only: bool) -> bool {
    let mut outside = false;
    Stack::new().show(ui, |ui, _| {
        Row::new().show(ui, |ui, _| {
            let tabs = [
                Entry::new(Tab::Color, tl!("Color").to_owned()).icon(IconId::new("palette")),
                Entry::new(Tab::Swatches, tl!("Swatches").to_owned()).icon(IconId::new("dc-swatches-panel")),
            ];
            Segmented::new("View", Bind::bound(&mut *tab), &tabs).show(ui);
            let tip = if feed.point {
                tl!("Eyedropper: click the art to sample the point's colour")
            } else {
                tl!("Eyedropper: click the art to sample the stop's colour")
            };
            filed.eyedropper |= DropperButton::new(tip.to_owned(), Bind::given(false)).show(ui).edit.value() == Some(&true);
            if *tab == Tab::Color {
                let (closed, picked) = mode_menu(ui, &feed.shown, panel.mode, feed.point, measure_only);
                outside |= closed;
                // The linear stop's rows run their commands themselves.
                if feed.point {
                    filed.mode = picked.or(filed.mode);
                }
            }
        });
        match *tab {
            // The Color panel edits the selected stop (or point) of the active gradient.
            Tab::Color => {
                // Shift-click on the spectrum moves from the shown mode to the next one, which may be the one picked last.
                let last = panel.mode;
                if let ColorPanelShown::Mode(shown) = &feed.shown {
                    panel.mode = *shown;
                }
                let before = panel.mode;
                filed.panels.push(
                    ColorPanel::new(Bind::bound(&mut *panel), [feed.current; 2])
                        .layout(ColorPanelLayout::FillStroke)
                        // The rows show and edit the stop's values in the shown mode (CMYK %, working RGB), not values
                        // derived again from its sRGB on every frame.
                        .edited(Some(PickedColor::in_model(feed.current, feed.values)))
                        .shown(feed.shown.clone())
                        .show(ui),
                );
                if panel.mode != before {
                    filed.mode = Some(panel.mode);
                } else {
                    panel.mode = last;
                }
                filed.color_picker |= Button::new(tl!("Color Picker...")).show(ui).clicked();
            }
            // The scrolling body takes at most its room; the grid wraps at the same width when measured or shown.
            Tab::Swatches => {
                Stack::new()
                    .width(LeastWidth::Points(POPOVER_WIDTH))
                    .scroll(Scroll::vertical())
                    .room_height(SWATCHES_ROOM)
                    .show(ui, |ui, _| swatches(ui, feed, filed));
            }
        }
    });
    outside
}

/// The Color panel's five modes. A freeform point's rows report the choice to the owning popover;
/// the linear stop's rows still fire their Color panel commands. Native menu ownership keeps the
/// parent open on a pick and gives the menu the first Escape, even when its rows extend outside the parent.
fn mode_menu(ui: &mut Ui, shown: &ColorPanelShown, fallback: ColorPanelMode, point: bool, measure_only: bool) -> (bool, Option<ColorPanelMode>) {
    let words = Env::of(ui).words::<ColorPanelWords>();
    let label = match shown {
        ColorPanelShown::Mode(mode) => mode.label(&words),
        ColorPanelShown::Tint(_) => words.tint.clone(),
        _ => fallback.label(&words),
    };
    let button = Button::new(label).popup(PopupKind::Menu).show(ui);
    if measure_only {
        return (false, None);
    }
    let mut picked = None;
    let menu = Menu::new(tl!("Color mode")).opened_by(&button, Trigger::Click).show(ui, |ui, _| {
        for mode in ColorPanelMode::FILL_STROKE {
            let checked = matches!(shown, ColorPanelShown::Mode(current) if *current == mode);
            let item =
                if point { MenuItem::new(mode.label(&words)).check(checked) } else { MenuItem::command(mode_command(mode)).radio_mark(checked) };
            if item.show(ui).ran {
                picked = Some(mode);
            }
        }
    });
    // The child absorbs an outside press before its parent sees it. Close both for that event only.
    (menu.output.closed == Some(CloseReason::Outside), picked)
}

fn mode_command(mode: ColorPanelMode) -> CommandRef {
    let mut command = CommandRef::from(mode.command());
    command.params = json!({"target": "gradientStop"});
    command
}

/// Document swatches as tiles: a pick gives the stop (or point) that colour.
fn swatches(ui: &mut Ui, feed: &Feed, filed: &mut Filed) {
    if feed.tiles.is_empty() {
        Notice::new(Tone::Info, tl!("The document has no colour swatches.").to_owned()).show(ui);
        return;
    }
    // Only the entry the target's color comes from is selected, and none when no entry is: a swatch that only draws
    // the same color, such as a spot ink an unlinked stop has the color of, is not.
    let shown = SwatchPalette::new("Swatches", Bind::given(feed.current), &feed.tiles)
        .swatch_kinds(&feed.swatch_kinds)
        .selected_swatch(feed.selected_swatch)
        .select_by_color(false)
        .show(ui);
    // Every click remembers the pick. The displayed swatch applies only when an edited paint differs at this stop or point.
    // Other swatches apply even when they have the same color.
    if let Some(i) = shown.picked_swatch
        && let Some(swatch) = feed.swatches.get(i)
    {
        filed.swatch = Some(swatch.clone());
        filed.swatch_changes_paints = feed.displayed_swatch_changes_paints || Some(i) != feed.selected_swatch;
    }
}

/// A percent field named `label` over `value`; the number the user entered in this pass, or the number a canceled
/// typing gives back.
fn percent_field(ui: &mut Ui, label: String, value: f64) -> Option<f64> {
    let field = Field::new(label.clone()).show(ui, |ui, _| percent_number(label.clone(), value).show(ui));
    field.inner?.edit.events.landed().copied().flatten()
}

/// The number field of [`percent_field`].
fn percent_number<'a>(label: String, value: f64) -> NumberField<'a> {
    NumberField::new(label, Bind::given(Some(value))).unit_kind(UnitKind::Percent).range(0.0..=100.0).step(1.0)
}

/// The Opacity field: a [`percent_field`] whose arrow opens a slider. The edits of the slider and of a drag on its arrow
/// are filed as they come, the cancel of such a drag included, so that `pump` previews the drag and makes it one undo
/// step or takes it back.
fn opacity_field(ui: &mut Ui, label: String, value: f64, filed: &mut Filed) {
    let field = Field::new(label.clone()).show(ui, |ui, _| percent_number(label.clone(), value).popup_slider(0.0..=100.0).show(ui));
    let Some(number) = field.inner else { return };
    let events = &number.edit.events;
    // The pass that cancels a drag on the arrow does not report `arrow_dragged`.
    let goes_on = filed.opacity_gesture.is_some() && events.iter().any(|event| event.id() == filed.opacity_gesture);
    if number.slid || number.arrow_dragged || goes_on {
        filed.opacity_gesture = match events.last() {
            Some(EditEvent::Begin { id, .. } | EditEvent::Update { id, .. }) => Some(*id),
            _ => None,
        };
        filed.opacity_slides.push(number.edit);
    } else if let Some(opacity) = number.edit.events.landed().copied().flatten() {
        filed.fields.opacity = Some(opacity);
    }
}

/// The most height the Swatches view's tiles take before they scroll, in points: VectorCraft's own value.
const SWATCHES_ROOM: f32 = 240.0;

/// The Swatches view's width and the popover's estimated width before it has been drawn.
const POPOVER_WIDTH: u16 = 272;

/// The popover's size before it has been drawn, for placing it.
const POPOVER_SIZE: egui::Vec2 = vec2(POPOVER_WIDTH as f32, 360.0);

/// The selected art's box on the screen, `quad` taking a document box to its corners on the screen.
fn selection_on_screen(app: &VectorcraftApp, quad: impl Fn(Rect) -> [Pos2; 4]) -> Option<egui::Rect> {
    let st = app.session.active()?;
    let b = st.doc.bounds_of(&st.selection.objects, false)?;
    Some(egui::Rect::from_points(&quad(b)))
}

/// Where the popover opened from a stop's chip at `chip` hangs: beside the selected `art` on the
/// first side of it with room for a popover of `size` in `room` (the end side, the start side,
/// below, above), so the art it recolors stays in view (#862); else beside the chip. The popover
/// hangs from its top corner on the start side: the top left, or the top right when `rtl`.
fn beside_art(chip: egui::Pos2, art: egui::Rect, size: egui::Vec2, room: egui::Rect, rtl: bool) -> egui::Pos2 {
    const GAP: f32 = 12.0;
    let x = (chip.x - size.x / 2.0).clamp(room.left(), (room.right() - size.x).max(room.left()));
    let y = (chip.y - size.y / 2.0).clamp(room.top(), (room.bottom() - size.y).max(room.top()));
    let (right, left) = (egui::pos2(art.right() + GAP, y), egui::pos2(art.left() - GAP - size.x, y));
    let (end, start) = if rtl { (left, right) } else { (right, left) };
    [end, start, egui::pos2(x, art.bottom() + GAP), egui::pos2(x, art.top() - GAP - size.y)]
        .into_iter()
        .find(|p| room.contains_rect(egui::Rect::from_min_size(*p, size)))
        .map_or_else(|| beside_chip(chip, rtl), |p| if rtl { p + vec2(size.x, 0.0) } else { p })
}

/// Where the popover hangs from with no art to go beside: down and toward the end side of `chip`.
fn beside_chip(chip: egui::Pos2, rtl: bool) -> egui::Pos2 {
    chip + vec2(if rtl { -14.0 } else { 14.0 }, 14.0)
}

/// The screen rect the popover hangs from: its opener's rect, else an empty rect at the point beside the art.
fn place(app: &VectorcraftApp, ctx: &egui::Context, anchor: Anchor) -> egui::Rect {
    let at = match anchor {
        Anchor::Opener(rect) => return rect,
        // PLAN: assumed `CanvasView::{to_screen(Point) -> Pos2, quad(Rect) -> [Pos2; 4]}` and its `rect` field (cv.S4 gives names only).
        Anchor::Chip(chip) => match app.canvas_view() {
            Some(view) => {
                let at = view.to_screen(chip);
                let rtl = app.ui_direction().is_rtl();
                selection_on_screen(app, |b| view.quad(b)).map_or(beside_chip(at, rtl), |art| beside_art(at, art, POPOVER_SIZE, view.rect, rtl))
            }
            None => ctx.content_rect().center(),
        },
    };
    egui::Rect::from_min_size(at, egui::Vec2::ZERO)
}

/// `target`'s values, the document's swatches with the one `picked` for it selected, and what the Color panel shows,
/// for the popover's body.
fn feed(app: &VectorcraftApp, target: &Target, picked: Option<&PickedSwatch>) -> Feed {
    let shown = crate::panels::color::shown(app, &target.panel_target(app));
    let (swatches, swatch_kinds, selected_swatch) = swatch_colors(app, target, picked);
    Feed {
        point: matches!(target, Target::Point(..)),
        color: target.color(),
        current: Srgba::from(c32(&target.color())),
        opacity: f64::from(target.opacity()) * 100.0,
        amount: f64::from(target.amount()) * 100.0,
        tiles: swatches.iter().map(|(name, c)| (Label::from(name.clone()), Srgba::from(c32(&indicator_color(app, *c))))).collect(),
        swatches,
        swatch_kinds,
        selected_swatch,
        displayed_swatch_changes_paints: app.session.gradient_edit_paints(!app.session.fill_active).map_or(true, |paints| !match target {
            Target::Stop(shown, i) => paints.all_paints_match(|paint| {
                let Paint::Gradient(paint) = paint else { return false };
                paint.gradient.stops.get(*i).is_some_and(|stop| {
                    let shown = &shown.gradient.stops[*i];
                    stop.swatch == shown.swatch && stop.tint == shown.tint && stop.color == shown.color
                })
            }),
            Target::Point(_, shown, i) => paints.all_freeform_point_colors_match(*i, app.session.added_freeform_point_tag(*i), shown.color),
        }),
        values: crate::panels::color::shown_values(app, &shown, &target.color()),
        shown,
    }
}

/// Pushes `target`'s values, the swatches, what the Color panel shows and the place into the open popover `id`.
fn refresh(app: &VectorcraftApp, ctx: &egui::Context, id: DialogId, target: &Target) {
    let Some(dialogs) = app.dialogs() else { return };
    let Some((anchor, picked)) =
        dialogs.with(|host| host.get_by_id::<GradientStopPopover>(id).map(|popover| (popover.anchor, popover.picked_swatch.clone())))
    else {
        return;
    };
    let feed = feed(app, target, picked.as_ref());
    let at = place(app, ctx, anchor);
    dialogs.with(|host| {
        if let Some(popover) = host.get_mut_by_id::<GradientStopPopover>(id) {
            (popover.at, popover.feed) = (at, Some(feed));
            popover.panel = crate::panels::color::Place::Popup.settings(&app.ui);
            // This panel edits the active stop/point, never the other paint behind the proxy.
            popover.panel.background = false;
        }
    });
}

/// A lost identity event makes a remembered swatch pick unverifiable.
pub(crate) fn forget_swatch_pick(app: &VectorcraftApp) {
    if let Some(dialogs) = app.dialogs() {
        dialogs.with(|host| {
            if let Some(popover) = host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND)) {
                popover.picked_swatch = None;
            }
        });
    }
}

/// After the swatch `from` of the document `uid` was renamed `to`, the open popover's remembered pick takes the new name
/// when it is that swatch, picked for the selected stop or point.
pub(crate) fn follow_swatch_rename(app: &VectorcraftApp, uid: u64, from: &str, to: &str) {
    let Some(target) = selected(app) else { return };
    let Some(dialogs) = app.dialogs() else { return };
    dialogs.with(|host| {
        if let Some(popover) = host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND))
            && let Some(picked) = &mut popover.picked_swatch
            && picked.target.document.0 == uid
            && picked.target.matches(app, &target)
            && picked.name == from
        {
            picked.name = to.to_owned();
        }
    });
}

/// Selects the stop at `index` as shown when the popover opens. A preview that shows a stop choice or belongs to a held
/// ramp drag is kept first as its own undo step. The new selection takes precedence over the drag's pending selection.
/// A preview that a tool drag began or joined stays open and shows this stop until the popover makes an edit, which
/// keeps the preview and the edit as one undo step.
/// An error means the preview could not be kept, and the selected stop and the shown one stay as they were, or the stop
/// could not be selected, as while a plug-in run holds the documents; a preview kept before that stays kept.
fn select_shown(app: &mut VectorcraftApp, index: usize) -> Result<(), String> {
    let interaction = |app: &VectorcraftApp| app.session.active().and_then(|st| Some((st.uid, st.interaction.as_ref()?.id)));
    let previewed = interaction(app).filter(|_| app.session.previews_stop() || crate::panels::gradient::ramp_owns_open_preview(app));
    if let Some(previewed) = previewed {
        let gestures: Vec<_> = app.edit_previews.keys().copied().collect();
        crate::edits::settle_other_preview(app, None);
        // Still open: the preview of an edit without a gesture, one that another edit wrote to after its gesture, or one
        // whose commit failed.
        if interaction(app) == Some(previewed) && !app.session.interaction_joined_by_tool() {
            app.session.commit_interaction().map_err(|e| e.to_string())?;
            // The gestures that wrote to it apply no more values, and a Location gesture among them no longer selects
            // the stop it moved.
            app.settled_previews.extend(gestures);
            retire_ended_location_scrub(app);
            app.sync_views();
        }
    }
    let previewing = app.session.previews_stop();
    if previewed.is_some() || app.session.selected_stop() != Some(index) || app.session.shown_stop() != Some(index) {
        app.run("gradient.selectStop", json!({ "index": index }))?;
    }
    if previewing {
        // Selecting ended the open preview's choice of a stop. Showing this stop there keeps the popover's edits, which
        // name it by its index in the preview, on top of what the preview moved.
        app.session.preview_stop(Some(index));
    }
    Ok(())
}

/// Opens the popover on the stop at `index` of the active gradient, which it selects, or on a freeform gradient's
/// selected point. Nothing opens without a window or a stop to edit, or when a preview of the stops could not be kept
/// or the stop could not be selected, whose error the status line shows.
pub(crate) fn open_at(app: &mut VectorcraftApp, index: usize, anchor: Anchor) {
    let Some(ctx) = app.ui_ctx.clone() else { return };
    let Some(dialogs) = app.dialogs() else { return };
    if let Paint::Gradient(g) = active_paint(app)
        && !edits_points(app, &g)
    {
        if index >= g.gradient.stops.len() {
            return;
        }
        if let Err(e) = select_shown(app, index) {
            app.status(e);
            return;
        }
    }
    // Panel controls report local points, while the dialog host draws in the main window's points.
    let host = WindowHost::of(&ctx);
    let source = host.current();
    let anchor = if let Anchor::Opener(rect) = anchor
        && source != egui::ViewportId::ROOT
        && let Some(source) = host.facts(source)
        && let Some(root) = host.facts(egui::ViewportId::ROOT)
    {
        Anchor::Opener(rect.translate(source.inner.min - root.inner.min))
    } else {
        anchor
    };
    let Some(target) = selected(app) else { return };
    let Some(key) = TargetKey::of(app, &target) else { return };
    let Ok(edited) = app.session.gradient_edit_paints(!key.fill) else { return };
    let paints = Arc::new(TargetPaints { shown: target.paint().clone(), edited });
    let step = app.session.active().map(|st| st.history.step());
    let restores = app.session.active().map(|st| st.history_restores);
    dialogs.with(|host| {
        host.open(GradientStopPopover::new(anchor, TargetOwner::new(key, paints, step, restores)));
    });
    refresh(app, &ctx, dialog_id(KIND), &target);
}

/// Once per frame: applies what the user did in the popover and its confirmed answer, closes it when its stop or
/// point goes away, and pushes the target's values for the next frame. One line of `dialogs::host::pump`.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    super::color_picker::follow_swatch_renames(app);
    crate::panels::color::forget_passed_view(app);
    let Some(dialogs) = app.dialogs() else { return };
    let id = dialog_id(KIND);
    match dialogs.with(|host| host.take_by_id::<GradientStopPopover>(id)) {
        Some(DialogResult::Ok(PopoverAnswer { target: owner, fields })) => {
            if fields != PopoverFields::default()
                && let Some(target) = selected(app)
                && owner.matches(app, &target)
            {
                apply(app, &target, &fields);
            }
            return;
        }
        Some(_) => return,
        None => {}
    }
    let restores = app.session.active().map(|st| st.history_restores);
    let Some(mut owner) = dialogs.with(|host| host.get_by_id::<GradientStopPopover>(id).map(|popover| popover.target.clone())) else {
        return;
    };
    let accepted = selected(app).and_then(|target| {
        if owner.matches(app, &target) { Some((target, None)) } else { owner.owned_earlier(app, &target, restores).map(|key| (target, Some(key))) }
    });
    let Some((target, earlier)) = accepted else {
        dialogs.with(|host| host.cancel_by_id(ctx, id));
        return;
    };
    // The stop or point the paints owned until now belong to, before Undo or Redo or this pass's edits move it.
    let owned_key = owner.key.clone();
    if let Some(key) = earlier {
        owner.key = key;
    }
    owner.restores = restores;
    let filed = dialogs.with(|host| host.get_mut_by_id::<GradientStopPopover>(id).map(GradientStopPopover::take_filed)).unwrap_or_default();
    if filed.fields != PopoverFields::default() {
        apply(app, &target, &filed.fields);
    }
    for edit in &filed.opacity_slides {
        apply_number(app, edit, |app, percent, phase| {
            apply_live(app, &target, &PopoverFields { opacity: Some(percent), ..Default::default() }, phase);
        });
    }
    if filed.fields.location.is_some() && !owner.key.point {
        let Some(index) = app.session.shown_stop() else {
            dialogs.with(|host| host.cancel_by_id(ctx, id));
            return;
        };
        // The stop can cross its neighbor when its location changes. A swatch picked for it moves with it.
        let moved = owner.key.clone();
        owner.key.index = index;
        dialogs.with(|host| {
            if let Some(popover) = host.get_mut_by_id::<GradientStopPopover>(id)
                && let Some(picked) = &mut popover.picked_swatch
                && picked.target == moved
            {
                picked.target.index = index;
            }
        });
    }
    if let Some((name, color)) = filed.swatch
        && let Some(target) = selected(app)
    {
        let applied = if filed.swatch_changes_paints { pick_swatch(app, &target, &name, color) } else { Ok(()) };
        match applied {
            Ok(()) => {
                // Swatches of one color draw alike: the Swatches view shows the one picked, not the first of them.
                let picked = selected(app).and_then(|target| PickedSwatch::of(app, &target, &name));
                dialogs.with(|host| {
                    if let Some(popover) = host.get_mut_by_id::<GradientStopPopover>(id) {
                        popover.picked_swatch = picked;
                    }
                });
            }
            Err(e) => app.status(e),
        }
    }
    // The panel edits the popover's stop or point as it is after the edits before it, never the active proxy's paint.
    for output in &filed.panels {
        let Some(target) = selected(app).filter(|now| owner.key.matches(app, now)) else { break };
        crate::panels::color::apply_output(app, &target.panel_target(app), output);
    }
    if let Some(mode) = filed.mode
        && let Some(target) = selected(app).filter(|now| owner.key.matches(app, now))
    {
        crate::panels::color::set_mode(app, &target.panel_target(app), mode);
    }
    if filed.eyedropper {
        dialogs.with(|host| host.cancel_by_id(ctx, id));
        match target {
            Target::Stop(..) => crate::panels::gradient::stop_eyedropper(app),
            Target::Point(..) => crate::panels::gradient::point_eyedropper(app),
        }
        return;
    }
    if filed.color_picker {
        let stroke = !owner.key.fill;
        dialogs.with(|host| host.cancel_by_id(ctx, id));
        if let Err(e) = super::color_picker::open(app, &json!({ "stroke": stroke })) {
            app.status(e);
        }
        return;
    }
    let updated = selected(app).filter(|target| owner.key.matches(app, target)).zip(app.session.gradient_edit_paints(!owner.key.fill).ok());
    let Some((target, edited)) = updated else {
        dialogs.with(|host| host.cancel_by_id(ctx, id));
        return;
    };
    // The popover can continue with the paints resulting from its own edits in this pass.
    let step = app.session.active().map(|st| st.history.step());
    if owner.paints.shown != *target.paint() || owner.paints.edited != edited {
        owner.adopt(Arc::new(TargetPaints { shown: target.paint().clone(), edited }), owned_key, step);
    } else {
        // The release of a drag makes a history step and can leave the paints as the last preview showed them.
        owner.step = step;
    }
    dialogs.with(|host| {
        if let Some(popover) = host.get_mut_by_id::<GradientStopPopover>(id) {
            popover.target = owner;
        }
    });
    refresh(app, ctx, id, &target);
}

/// Gives the target the swatch `name`'s colour, which keeps its model. A stop stays linked to a global or spot color (or
/// a tint of one); a freeform point takes `color` without a link. Returns the edit's error.
fn pick_swatch(app: &mut VectorcraftApp, target: &Target, name: &str, color: Color) -> Result<(), String> {
    match target {
        Target::Stop(_, i) => edit_stop(app, *i, json!({"swatch": name}), true, Some(*i), Live::Released),
        Target::Point(_, _, i) => {
            let params = json!({ "index": i, "color": color_json(&color), "keepModel": true, "stroke": !app.session.fill_active });
            try_edit_point(app, "Gradient", params, Live::Released)
        }
    }
}

fn common_moved_index(app: &VectorcraftApp, paint: &GradientPaint, index: usize, offset: f32) -> Option<usize> {
    let moved_index = |paint: &GradientPaint| {
        let stops = &paint.gradient.stops;
        stops.get(index).map(|stop| if stop.offset == offset { index } else { move_stop(stops, index, offset).1 })
    };
    let shown = moved_index(paint)?;
    let edited = app.session.gradient_edit_paints(!app.session.fill_active).ok()?;
    edited
        .all_paints_match(|paint| match paint {
            Paint::Gradient(g) if g.gradient.kind != GradientKind::Freeform => match moved_index(g) {
                Some(index) => index == shown,
                None => g.gradient.stops.get(shown).is_none(),
            },
            _ => true,
        })
        .then_some(shown)
}

/// Apply the `color`, `opacity` and `location` or `spread` (percentages) set in `f` to the target as one edit. An error
/// goes to the status line.
fn apply(app: &mut VectorcraftApp, target: &Target, f: &PopoverFields) {
    apply_live(app, target, f, Live::Released);
}

/// [`apply`], where `phase` tells a preview of a running drag from the edit that ends it.
fn apply_live(app: &mut VectorcraftApp, target: &Target, f: &PopoverFields, phase: Live) {
    if f == &PopoverFields::default() {
        return;
    }
    let pct = |v: Option<f64>| v.map(|v| (v / 100.0).clamp(0.0, 1.0));
    match target {
        Target::Stop(paint, i) => {
            let mut patch = json!({});
            if let Some(c) = f.color {
                patch["color"] = color_json(&c);
            }
            if let Some(o) = pct(f.opacity) {
                patch["opacity"] = json!(o);
            }
            let mut select = Some(*i);
            if let Some(l) = f.location {
                let offset = (l / 100.0).clamp(0.0, 1.0) as f32;
                patch["offset"] = json!(offset);
                select = common_moved_index(app, paint, *i, offset);
            }
            match edit_stop(app, *i, patch, false, select, phase) {
                Ok(()) if select.is_none() => select_stop(app, None),
                Ok(()) => {}
                Err(e) => app.status(e),
            }
        }
        Target::Point(_, _, i) => {
            let mut p = json!({ "index": i, "stroke": !app.session.fill_active });
            if let Some(c) = f.color {
                p["color"] = color_json(&c);
            }
            for (k, v) in [("opacity", pct(f.opacity)), ("spread", pct(f.spread))] {
                if let Some(v) = v {
                    p[k] = json!(v);
                }
            }
            if let Err(e) = try_edit_point(app, "Gradient", p, phase) {
                app.status(e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use craft::behavior::{Mixed, PartKey};
    use std::cell::RefCell;
    use std::rc::Rc;
    use vectorcraft_color::{GradientKind, GradientStop};

    use craft::color_ui::ui::{ColorPickerDialog, PanelTarget};
    use craft::ui::runtime::access::Role;
    use craft::ui::testing::Fixture;
    use craft::ui::testing::focus::AccessActionKind;
    use egui::{Key, Modifiers};
    use vectorcraft_engine::Session;

    use super::*;
    use crate::dialogs::host;
    use crate::panels::gradient::shown_points;

    /// A rectangle with a three-stop gradient from (100, 150) to (200, 150), the Gradient tool
    /// and stop 1 selected, in an app with the window context that hosts the popover.
    fn app() -> VectorcraftApp {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 300, "height": 300})).unwrap();
        app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 100, "height": 100})).unwrap();
        let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 0.5, "color": "#00ff00"}, {"offset": 1, "color": "#000000"}]);
        app.run("paint.setFill", json!({"gradient": {"stops": stops, "start": [100, 150], "end": [200, 150]}})).unwrap();
        app.select_tool("gradient");
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        app
    }

    fn ctx(app: &VectorcraftApp) -> egui::Context {
        app.ui_ctx.clone().unwrap()
    }

    /// A panel control's rect on the screen, for the popover to hang from.
    fn opener() -> Anchor {
        Anchor::Opener(egui::Rect::from_min_size(egui::pos2(200.0, 200.0), egui::vec2(16.0, 16.0)))
    }

    fn open_popover(app: &mut VectorcraftApp) {
        open_at(app, 1, opener());
        assert!(is_open(app), "the popover opened");
    }

    #[test]
    fn the_wide_freeform_gradient_opens_its_sixth_point() {
        let mut app = app();
        app.run("shape.rectangle", json!({"x": 10, "y": 20, "width": 120, "height": 40})).unwrap();
        app.run("paint.setFill", json!({"gradient": {"kind": "freeform"}})).unwrap();
        app.run("paint.freeform.selectPoint", json!({"index": 5})).unwrap();
        let fitted = app.session.proxy_freeform(false).unwrap().0;
        let expected = *fitted.points.get(5).expect("the wide rectangle fits at least six points");
        open_at(&mut app, 5, opener());
        assert!(is_open(&app));
        assert!(matches!(selected(&app), Some(Target::Point(_, point, 5)) if point == expected));
    }

    /// An app whose plug-in run holds the documents, with the swatch Ink and stop 1 selected on a rectangle's gradient,
    /// or point 1 on its freeform gradient.
    fn held(point: bool) -> VectorcraftApp {
        crate::tests::plugin_runs::held_by_a_run(|app| {
            app.run("swatch.new", json!({"name": "Ink", "color": "#0066cc", "spot": true})).unwrap();
            app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
            app.run("paint.setFill", json!({"gradient": {"stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]}})).unwrap();
            if point {
                app.run("paint.editGradient", json!({"kind": "freeform"})).unwrap();
            }
            app.run(if point { "paint.freeform.selectPoint" } else { "gradient.selectStop" }, json!({"index": 1})).unwrap();
        })
    }

    /// While a plug-in run holds the documents, a swatch, color, opacity, location or spread set in the popover is
    /// refused: the refusal shows in the status line, the paints stay, the popover stays open and the swatch is not
    /// remembered as the one picked.
    #[test]
    fn an_edit_refused_while_a_run_holds_the_documents_shows_its_error() {
        let busy = vectorcraft_engine::EngineError::PluginBusy.to_string();
        let ink = Color::from_hex("#0066cc").unwrap();
        let color = PopoverFields { color: Some(ink), ..Default::default() };
        let opacity = PopoverFields { opacity: Some(40.0), ..Default::default() };
        let location = PopoverFields { location: Some(70.0), ..Default::default() };
        let spread = PopoverFields { spread: Some(30.0), ..Default::default() };
        for (point, amount) in [(false, location), (true, spread)] {
            let mut app = held(point);
            open_popover(&mut app);
            let ctx = ctx(&app);
            let paints = crate::panels::current_paints(&app);
            let mut refused = |filed: Filed, what: &str| {
                app.dialogs().unwrap().with(|host| host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND)).expect("the popover").filed = filed);
                app.status("");
                pump(&mut app, &ctx);
                assert_eq!(app.ui.status, busy, "point: {point}, {what}: the refusal shows");
                assert_eq!(crate::panels::current_paints(&app), paints, "point: {point}, {what}: the paints stay");
                assert!(is_open(&app), "point: {point}, {what}: the popover stays open");
            };
            for fields in [color.clone(), opacity.clone(), amount] {
                let what = format!("{fields:?}");
                refused(Filed { fields, ..Default::default() }, &what);
            }
            refused(Filed { swatch: Some(("Ink".into(), ink)), swatch_changes_paints: true, ..Default::default() }, "swatch");
            let picked = app.dialogs().unwrap().with(|host| {
                host.get_by_id::<GradientStopPopover>(dialog_id(KIND)).expect("the popover").picked_swatch.as_ref().map(|picked| picked.name.clone())
            });
            assert_eq!(picked, None, "point: {point}: a refused swatch is not remembered");
        }
    }

    /// While a plug-in run holds the documents, another stop cannot be selected, so the popover does not open on the
    /// selected one in its place, and the refusal shows in the status line.
    #[test]
    fn the_popover_does_not_open_on_a_stop_whose_selection_is_refused() {
        let mut app = held(false);
        app.status("");
        open_at(&mut app, 0, opener());
        assert!(!is_open(&app));
        assert_eq!(app.ui.status, vectorcraft_engine::EngineError::PluginBusy.to_string());
        assert_eq!(app.session.selected_stop(), Some(1), "the selected stop stays");
    }

    /// A refused batch leaves every value of the stop alone, so none is set on it.
    #[test]
    fn a_refused_batch_sets_nothing_on_the_stop() {
        let mut app = app();
        open_popover(&mut app);
        let set = app.dialogs().unwrap().with(|host| {
            let popover = host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND)).unwrap();
            crate::dialogs::batch::refused(popover, &[("opacity", json!(40)), ("location", json!("middle"))]);
            popover.set.clone()
        });
        assert_eq!(set, PopoverFields::default());
    }

    /// The window system reports desktop rectangles, while each pass draws in its own local points.
    /// Click the actual Gradient panel chip, then measure the popover rendered by the main dialog host.
    fn panel_chip_popup(floating: bool, freeform: bool) -> (egui::Rect, egui::Rect) {
        use craft::ui::runtime::windows::WindowHost;
        use egui::{Event, PointerButton, ViewportId, ViewportInfo};

        let mut app = app();
        if freeform {
            app.run("paint.setFill", json!({"gradient": {"kind": "freeform"}})).unwrap();
            app.run("paint.freeform.addPoint", json!({"at": [150, 150], "color": "#0000ff"})).unwrap();
            app.run("paint.freeform.selectPoint", json!({"index": 0})).unwrap();
        }
        let ctx = ctx(&app);
        ctx.set_embed_viewports(false);
        let host = WindowHost::of(&ctx);
        host.keep_access_tree();
        let root = ViewportId::ROOT;
        let panel = ViewportId::from_hash_of("floating Gradient panel");
        let source = if floating { panel } else { root };
        let main = egui::Rect::from_min_size(egui::pos2(120.0, 80.0), vec2(1800.0, 1200.0));
        let palette = egui::Rect::from_min_size(egui::pos2(760.0, 280.0), vec2(400.0, 700.0));
        let input = |viewport, events| {
            let info = |rect, focused, parent| ViewportInfo {
                inner_rect: Some(rect),
                outer_rect: Some(rect),
                native_pixels_per_point: Some(1.0),
                focused: Some(focused),
                parent,
                ..Default::default()
            };
            let mut raw = egui::RawInput {
                viewport_id: viewport,
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, if viewport == root { main.size() } else { palette.size() })),
                events,
                focused: true,
                ..Default::default()
            };
            raw.viewports.insert(root, info(main, viewport == root, None));
            if floating {
                raw.viewports.insert(panel, info(palette, viewport == panel, Some(root)));
            }
            raw
        };
        let named_rect = |viewport, name: &str| {
            let tree = host.access_tree_view(viewport).expect("the window's access tree");
            tree.keys()
                .into_iter()
                .find_map(|key| (tree.name_of(key) == Some(name)).then(|| tree.bounds_of(key)).flatten())
                .unwrap_or_else(|| panic!("no {name:?} in viewport {viewport:?}"))
        };
        let draw_panel = |app: &mut VectorcraftApp, ui: &mut egui::Ui| {
            assert_eq!(WindowHost::of(ui.ctx()).current(), source);
            ui.allocate_ui_with_layout(vec2(320.0, 650.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_max_width(320.0);
                crate::panels::gradient::show(app, ui);
            });
        };
        // The main host has already drawn a frame when the floating panel opens.
        crate::testing::part_frame(&mut app, &ctx, input(root, vec![]), |_, _| {});
        for _ in 0..2 {
            crate::testing::part_frame(&mut app, &ctx, input(source, vec![]), draw_panel);
        }
        assert_eq!(host.facts(root).unwrap().inner, main);
        let origin = if floating { palette.min } else { main.min };
        assert_eq!(host.facts(source).unwrap().inner.min, origin);
        let chip = named_rect(source, if freeform { "Edit the point" } else { "Edit the stop" });
        let source_room = egui::Rect::from_min_size(Pos2::ZERO, if floating { palette.size() } else { main.size() });
        assert!(source_room.contains_rect(chip), "the opener {chip:?} is in the source window");
        let at = chip.center();
        for events in [
            vec![Event::PointerMoved(at)],
            vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }],
            vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }],
        ] {
            crate::testing::part_frame(&mut app, &ctx, input(source, events), draw_panel);
        }
        assert!(is_open(&app), "the panel chip opened the gradient stop popover");
        for _ in 0..4 {
            crate::testing::part_frame(&mut app, &ctx, input(root, vec![]), |app, ui| {
                app.dialogs().unwrap().with(|host| host.run(ui));
                host::pump(app, ui.ctx());
            });
        }
        let popup = named_rect(root, "Gradient stop");
        // Both measured rectangles are now expressed in desktop points for the assertion.
        (chip.translate(origin.to_vec2()), popup.translate(main.min.to_vec2()))
    }

    #[test]
    fn a_floating_gradient_stop_chip_anchors_the_main_popup() {
        let (root_chip, root_popup) = panel_chip_popup(false, false);
        assert!(root_popup.expand(24.0).intersects(root_chip), "root popup {root_popup:?} beside {root_chip:?}");
        let (floating_chip, floating_popup) = panel_chip_popup(true, false);
        assert!(floating_popup.expand(24.0).intersects(floating_chip), "floating popup {floating_popup:?} should be beside {floating_chip:?}");
    }

    #[test]
    fn a_floating_freeform_point_chip_anchors_the_main_popup() {
        let (root_chip, root_popup) = panel_chip_popup(false, true);
        assert!(root_popup.expand(24.0).intersects(root_chip), "root popup {root_popup:?} beside {root_chip:?}");
        let (floating_chip, floating_popup) = panel_chip_popup(true, true);
        assert!(floating_popup.expand(24.0).intersects(floating_chip), "floating popup {floating_popup:?} should be beside {floating_chip:?}");
    }

    fn is_open(app: &VectorcraftApp) -> bool {
        app.dialogs().unwrap().with(|host| host.is_open::<GradientStopPopover>())
    }

    fn file_fields(app: &VectorcraftApp, fields: PopoverFields) {
        app.dialogs().unwrap().with(|host| {
            if let Some(popover) = host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND)) {
                popover.filed.fields = fields;
            }
        });
    }

    fn set(app: &VectorcraftApp, field: &str, value: Value) -> Result<(), String> {
        app.dialogs().unwrap().with(|host| host.set_json_field(&ctx(app), dialog_id(KIND), field, value))
    }

    /// OK, then the frame that applies the answer.
    fn confirm(app: &mut VectorcraftApp) {
        let ctx = ctx(app);
        app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, dialog_id(KIND)));
        host::pump(app, &ctx);
    }

    /// #862: the popover goes beside the art, on the first side with room, not over it.
    #[test]
    fn the_popover_goes_beside_the_art_it_edits() {
        let room = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1200.0, 800.0));
        let size = egui::vec2(272.0, 360.0);
        let place = |art: egui::Rect| egui::Rect::from_min_size(beside_art(art.center(), art, size, room, false), size);
        // Room on the right.
        let art = egui::Rect::from_min_max(egui::pos2(300.0, 300.0), egui::pos2(500.0, 450.0));
        assert!(place(art).left() > art.right() && room.contains_rect(place(art)));
        // Against the right edge: on the left.
        let art = egui::Rect::from_min_max(egui::pos2(900.0, 300.0), egui::pos2(1150.0, 450.0));
        assert!(place(art).right() < art.left());
        // As wide as the room: below it, or above it near the bottom.
        let art = egui::Rect::from_min_max(egui::pos2(100.0, 20.0), egui::pos2(1100.0, 300.0));
        assert!(place(art).top() > art.bottom());
        let art = egui::Rect::from_min_max(egui::pos2(100.0, 420.0), egui::pos2(1100.0, 780.0));
        assert!(place(art).bottom() < art.top());
        // Nowhere to go: beside the chip, as before.
        let art = room.shrink(10.0);
        assert_eq!(beside_art(art.center(), art, size, room, false), art.center() + egui::vec2(14.0, 14.0));
    }

    /// The popover opened from a stop's chip on the canvas, drawn in an interface laid out left to right and in one
    /// laid out right to left: beside the art on the end side (right, then left), clear of the art it recolors.
    #[test]
    fn the_popover_from_a_chip_goes_beside_the_art_on_the_end_side() {
        for rtl in [false, true] {
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
            app.session.prefs.ui_direction = if rtl { "rtl" } else { "ltr" }.to_owned();
            app.run("file.new", json!({"width": 1200, "height": 800})).unwrap();
            app.run("shape.rectangle", json!({"x": 500, "y": 300, "width": 100, "height": 100})).unwrap();
            let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 0.5, "color": "#00ff00"}, {"offset": 1, "color": "#000000"}]);
            app.run("paint.setFill", json!({"gradient": {"stops": stops, "start": [500, 350], "end": [600, 350]}})).unwrap();
            app.select_tool("gradient");
            app.run("gradient.selectStop", json!({"index": 1})).unwrap();
            let mut panel = crate::tests::panel_harness::Panel::new(app, |app, ui| {
                app.dialogs().unwrap().with(|host| host.run(ui));
                host::pump(app, ui.ctx());
            });
            let window = vec2(2000.0, 900.0);
            panel.room(window);
            panel.app().view_mut().unwrap().rect = egui::Rect::from_min_size(egui::Pos2::ZERO, window);
            let view = panel.app().canvas_view().expect("the canvas view");
            let art = selection_on_screen(&panel.app(), |b| view.quad(b)).expect("the art on the screen");
            // Room for the popover as drawn, which is wider than POPOVER_SIZE, on both sides.
            let room = 2.0 * POPOVER_SIZE.x;
            assert!(art.left() > room && art.right() + room < window.x, "the art {art:?} leaves room for the popover on both sides");
            open_at(&mut panel.app(), 1, Anchor::Chip(Point::new(550.0, 350.0)));
            panel.frame();
            panel.frame();
            let popover = panel.rect("Gradient stop");
            assert!(!popover.intersects(art.shrink(1.0)), "rtl {rtl}: the popover {popover:?} is clear of the art {art:?}");
            if rtl {
                assert!(popover.right() <= art.left(), "rtl: the popover {popover:?} is left of the art {art:?}");
            } else {
                assert!(popover.left() >= art.right(), "ltr: the popover {popover:?} is right of the art {art:?}");
            }
        }
    }

    /// #862: dragging the title bar moves the popover, and it stays there while it is open; a drag that starts on a
    /// control in the body leaves it where it is. Closed and opened again, it hangs from its anchor again.
    #[test]
    fn dragging_the_title_bar_moves_the_popover_until_it_closes() {
        let mut panel = crate::tests::panel_harness::Panel::new(app(), |app, ui| {
            app.dialogs().unwrap().with(|host| host.run(ui));
            host::pump(app, ui.ctx());
        });
        panel.room(vec2(1400.0, 1000.0));
        let settle = |panel: &mut crate::tests::panel_harness::Panel| {
            for _ in 0..3 {
                panel.frame();
            }
            panel.rect("Gradient stop")
        };
        open_popover(&mut panel.app());
        let start = settle(&mut panel);
        // A press on the empty middle of the title bar, beside the Close action.
        let bar = egui::pos2(start.center().x, panel.rect("Close").center().y);
        assert!(start.contains(bar), "the title bar {bar:?} is in the popover {start:?}");
        let by = vec2(120.0, 40.0);
        panel.drag_between(bar, bar + by, Modifiers::NONE);
        assert!(is_open(&panel.app()), "a drag is not a press outside");
        let moved = settle(&mut panel);
        assert_eq!(moved.min, start.min + by, "the popover follows the title bar");
        assert_eq!(settle(&mut panel).min, moved.min, "it stays where it was dropped");
        // A drag from a button in the body does not move it.
        let button = panel.rect("Color Picker...").center();
        panel.drag_between(button, button + vec2(-90.0, 60.0), Modifiers::NONE);
        assert!(is_open(&panel.app()));
        assert_eq!(settle(&mut panel).min, moved.min, "only the title bar moves it");
        // Close closes it; opened again, it hangs from its anchor again.
        panel.click("Close");
        settle_closed(&mut panel);
        open_popover(&mut panel.app());
        assert_eq!(settle(&mut panel).min, start.min, "the next opening forgets the move");
    }

    fn settle_closed(panel: &mut crate::tests::panel_harness::Panel) {
        for _ in 0..3 {
            panel.frame();
        }
        assert!(!is_open(&panel.app()), "Close closed the popover");
    }

    fn stops(app: &VectorcraftApp) -> Vec<GradientStop> {
        match selected(app) {
            Some(Target::Stop(paint, _)) => paint.gradient.stops,
            _ => panic!("no stop selected"),
        }
    }

    /// The popover over `app`, drawn and pumped each frame, open on stop 1 at its Swatches view.
    fn swatches_view(app: VectorcraftApp) -> crate::tests::panel_harness::Panel {
        let mut panel = crate::tests::panel_harness::Panel::new(app, |app, ui| {
            app.dialogs().unwrap().with(|host| host.run(ui));
            host::pump(app, ui.ctx());
        });
        // The popover opens on the fixture's window, which the panel made the app's.
        open_popover(&mut panel.app());
        set(&panel.app(), "tab", json!("swatches")).unwrap();
        panel.frame();
        panel
    }

    /// In a CMYK document the Swatches view shows an out-of-gamut swatch as its nearest CMYK reproduction; picking it
    /// gives the stop the swatch's own color.
    #[test]
    fn a_cmyk_documents_swatches_view_shows_printable_colors() {
        use crate::tests::panel_harness::assert_shown_printable;

        let blue = Color::rgb8(0, 0, 255);
        let mut app = app();
        app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
        {
            let doc = Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
            doc.swatches.clear();
            doc.swatch_groups.clear();
        }
        app.run("swatch.new", json!({"name": "Vivid Blue", "color": "#0000ff", "keepModel": true})).unwrap();
        let mut panel = swatches_view(app);
        assert_shown_printable(&mut panel, blue, 1);
        panel.click("Vivid Blue");
        let Paint::Gradient(g) = active_paint(&panel.app()) else { panic!("a gradient fill") };
        assert_eq!(g.gradient.stops[1].color, blue, "the pick gives the stop the stored color");
    }

    /// Popup options can compact the Color view without moving an open Swatches view or changing its width.
    #[test]
    fn popup_options_resize_only_the_color_view() {
        let mut panel = swatches_view(app());
        set(&panel.app(), "tab", json!("color")).unwrap();
        for _ in 0..4 {
            panel.frame();
        }
        let full = panel.rect("Gradient stop");
        assert!(panel.app().run("ui.colorPanel", json!({"popup": true, "options": "invalid"})).is_err());
        panel.frame();
        assert_eq!(panel.rect("Gradient stop").size(), full.size(), "a rejected option keeps the size");
        panel.app().run("ui.colorPanel", json!({"options": false})).unwrap();
        for _ in 0..4 {
            panel.frame();
        }
        assert_eq!(panel.rect("Gradient stop").size(), full.size(), "docked options do not resize the popup");
        panel.app().run("ui.colorPanel", json!({"popup": true, "options": false})).unwrap();
        for _ in 0..4 {
            panel.frame();
        }
        let compact = panel.rect("Gradient stop");
        assert!(compact.height() < full.height(), "Hide Options compacts the Color view: {full:?} -> {compact:?}");
        assert!((compact.width() - full.width()).abs() < 0.5, "Hide Options keeps the width");
        set(&panel.app(), "tab", json!("swatches")).unwrap();
        for _ in 0..4 {
            panel.frame();
        }
        let swatches = panel.rect("Gradient stop");
        panel.app().run("ui.colorPanel", json!({"popup": true, "options": true})).unwrap();
        for _ in 0..4 {
            panel.frame();
        }
        assert_eq!(panel.rect("Gradient stop"), swatches, "pending Color options do not move Swatches");
        panel.click("Color");
        for _ in 0..4 {
            panel.frame();
        }
        let expanded = panel.rect("Gradient stop");
        assert!(expanded.height() > compact.height(), "Color applies the pending options");
        panel.click("Swatches");
        panel.app().run("ui.colorPanel", json!({"popup": true, "options": false})).unwrap();
        for _ in 0..4 {
            panel.frame();
        }
        panel.click("Color");
        for _ in 0..4 {
            panel.frame();
        }
        assert!(panel.rect("Gradient stop").height() < expanded.height(), "a Color click also applies pending Hide Options");
    }

    /// In German the popover names a stop's Location as the Gradient panel does: "Ort", not "Speicherort", the place
    /// a file is saved.
    #[test]
    fn the_location_field_has_the_name_the_gradient_panel_gives_it() {
        use crate::i18n::LangExt as _;

        crate::i18n::set_current(crate::i18n::Lang::from_code("de").unwrap());
        let mut panel = crate::tests::panel_harness::Panel::new(app(), |app, ui| {
            app.dialogs().unwrap().with(|host| host.run(ui));
            host::pump(app, ui.ctx());
        });
        open_popover(&mut panel.app());
        panel.frame();
        panel.frame();
        let shown = [panel.shows("Ort"), panel.shows("Speicherort")];
        crate::i18n::set_current(crate::i18n::Lang::EN);
        assert_eq!(shown, [true, false]);
    }

    /// Empty and short lists need no scrolling; an overflowing list keeps both fields in the window and lets its
    /// last tile be revealed and picked without moving those fields.
    #[test]
    fn swatches_scroll_without_pushing_the_stop_fields_out_of_view() {
        for count in [0, 2, 300] {
            let mut app = app();
            {
                let doc = Arc::make_mut(&mut app.session.doc_mut().unwrap().doc);
                doc.swatches.clear();
                doc.swatch_groups.clear();
            }
            for i in 0..count {
                app.run("swatch.new", json!({"name": format!("Scroll swatch {i:03}"), "color": "#008080"})).unwrap();
            }
            let mut panel = swatches_view(app);
            panel.room(vec2(1000.0, 600.0));
            panel.frame();
            panel.frame();
            let window = panel.ctx().content_rect();
            let fields = [panel.rect("Opacity"), panel.rect("Location")];
            for field in fields {
                assert!(window.contains_rect(field), "{count} swatches pushed a stop field out of view: {field:?} in {window:?}");
            }
            if count == 0 {
                assert!(panel.shows("The document has no colour swatches."));
                continue;
            }
            let last = format!("Scroll swatch {:03}", count - 1);
            let before = panel.rect(&last);
            if count == 300 {
                assert!(before.min.y > fields[0].min.y, "the last tile starts below the viewport");
            }
            panel.reveal(&last);
            if count == 300 {
                assert!(panel.rect(&last).min.y < before.min.y, "revealing the last tile scrolls the list");
            }
            panel.click(&last);
            assert_eq!(shown_swatch(&mut panel).as_deref(), Some(last.as_str()));
            for (before, after) in fields.into_iter().zip([panel.rect("Opacity"), panel.rect("Location")]) {
                assert!((before.min - after.min).length() < 0.5, "scrolling moved a stop field: {before:?} -> {after:?}");
            }
        }
    }

    /// The popover keeps its size, and the Opacity and Location fields their places, when its view changes between
    /// Color and Swatches: neither view moves the popover's edges or the fields under the pointer.
    #[test]
    fn the_popover_keeps_its_size_when_its_view_changes() {
        let mut app = app();
        for name in ["Teal", "Plum"] {
            app.run("swatch.new", json!({"name": name, "color": "#008080"})).unwrap();
        }
        let mut panel = swatches_view(app);
        let shown = |panel: &mut crate::tests::panel_harness::Panel, tab: &str| {
            set(&panel.app(), "tab", json!(tab)).unwrap();
            panel.frame();
            panel.frame();
            (panel.rect("Gradient stop"), panel.rect("Opacity"), panel.rect("Location"))
        };
        shown(&mut panel, "color");
        let color = shown(&mut panel, "color");
        let swatches = shown(&mut panel, "swatches");
        let again = shown(&mut panel, "color");
        for (name, (a, b, c)) in
            [("popover", (color.0, swatches.0, again.0)), ("Opacity", (color.1, swatches.1, again.1)), ("Location", (color.2, swatches.2, again.2))]
        {
            assert!((a.min - b.min).length() < 0.5 && (a.max - b.max).length() < 0.5, "Swatches moves the {name}: {a:?} -> {b:?}");
            assert!((a.min - c.min).length() < 0.5 && (a.max - c.max).length() < 0.5, "Color again moves the {name}: {a:?} -> {c:?}");
        }
    }

    /// A popover opened on the Swatches view keeps its size, and the Opacity field its place, the first time it
    /// changes to the Color view.
    #[test]
    fn the_popover_keeps_its_size_on_the_first_switch_from_swatches_to_color() {
        let mut app = app();
        app.run("swatch.new", json!({"name": "Teal", "color": "#008080"})).unwrap();
        let mut panel = swatches_view(app);
        panel.frame();
        let swatches = [panel.rect("Gradient stop"), panel.rect("Opacity")];

        set(&panel.app(), "tab", json!("color")).unwrap();
        for _ in 0..2 {
            panel.frame();
            let color = [panel.rect("Gradient stop"), panel.rect("Opacity")];
            for (name, (before, after)) in ["popover", "Opacity"].into_iter().zip(swatches.into_iter().zip(color)) {
                assert!(
                    (before.min - after.min).length() < 0.5 && (before.max - after.max).length() < 0.5,
                    "Color moves the {name}: {before:?} -> {after:?}"
                );
            }
        }
    }

    /// A popover opened on the Color view in a document with many swatches keeps its size, and the Opacity field its
    /// place, the first time it changes to the Swatches view.
    #[test]
    fn the_popover_keeps_its_size_on_the_first_switch_from_color_to_swatches() {
        let mut app = app();
        for i in 0..40 {
            app.run("swatch.new", json!({"name": format!("Test Swatch {i}"), "color": "#008080"})).unwrap();
        }
        let mut panel = crate::tests::panel_harness::Panel::new(app, |app, ui| {
            app.dialogs().unwrap().with(|host| host.run(ui));
            host::pump(app, ui.ctx());
        });
        panel.room(vec2(1000.0, 900.0));
        open_popover(&mut panel.app());
        panel.frame();
        panel.frame();
        assert!(panel.shows("Color Picker..."));
        let color = [panel.rect("Gradient stop"), panel.rect("Opacity")];

        set(&panel.app(), "tab", json!("swatches")).unwrap();
        for _ in 0..2 {
            panel.frame();
            assert!(!panel.shows("Color Picker..."));
            let swatches = [panel.rect("Gradient stop"), panel.rect("Opacity")];
            for (name, (before, after)) in ["popover", "Opacity"].into_iter().zip(color.into_iter().zip(swatches)) {
                assert!(
                    (before.min - after.min).length() < 0.5 && (before.max - after.max).length() < 0.5,
                    "Swatches moves the {name}: {before:?} -> {after:?}"
                );
            }
        }
    }

    // Same-color swatches must still expose their own kinds. The same palette is used for a freeform
    // point, so its ordered feed carries the kind of each solid swatch, including linked tints.
    #[test]
    fn the_gradient_palette_describes_each_solid_swatch_kind() {
        let mut app = app();
        app.run("swatch.new", json!({"name": "Ordinary teal", "color": "#008080"})).unwrap();
        app.run("swatch.new", json!({"name": "Linked teal", "color": "#008080", "global": true})).unwrap();
        app.run("swatch.new", json!({"name": "Teal ink", "color": "#008080", "spot": true})).unwrap();
        let tint = app.run("swatch.new", json!({"swatch": "Teal ink", "tint": 40})).unwrap()["name"].as_str().unwrap().to_owned();
        let linked_tint = app.run("swatch.new", json!({"swatch": "Linked teal", "tint": 40})).unwrap()["name"].as_str().unwrap().to_owned();
        let mut panel = swatches_view(app);
        panel.frame();
        panel.frame();
        let description = |name| panel.description(name).unwrap_or_default().to_lowercase();
        assert!(panel.shows("Ordinary teal"));
        assert!(!description("Ordinary teal").contains("global"));
        assert!(!description("Ordinary teal").contains("spot"));
        assert!(description("Linked teal").contains("global"));
        assert!(description("Teal ink").contains("spot"));
        assert!(description(&tint).contains("spot"));
        assert!(description(&linked_tint).contains("global"));
    }

    #[test]
    fn picking_one_of_two_spot_colors_of_one_color_links_the_stop_to_that_one() {
        let mut app = app();
        for name in ["First green ink", "Second green ink"] {
            app.run("swatch.new", json!({"name": name, "color": "#00ff00", "spot": true})).unwrap();
        }
        let target = selected(&app).unwrap();
        pick_swatch(&mut app, &target, "First green ink", Color::from_hex("#00ff00").unwrap()).unwrap();
        let mut panel = swatches_view(app);
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("First green ink"));
        panel.click("Second green ink");
        assert_eq!(stops(&panel.app())[1].swatch.as_deref(), Some("Second green ink"));
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("Second green ink"), "the view shows the swatch picked");
        panel.app().run("swatch.edit", json!({"name": "Second green ink", "color": "#123456"})).unwrap();
        assert_eq!(stops(&panel.app())[1].color.to_hex(), "#123456", "the stop follows the swatch it was given");
    }

    /// The swatch the open popover's Swatches view shows as the target's, after two fresh frames: the first one's pump
    /// feeds the view an edit made outside it, and the second draws that feed. The view draws that swatch's cell
    /// selected and no other, and no cell selected when it shows none.
    fn shown_swatch(panel: &mut crate::tests::panel_harness::Panel) -> Option<String> {
        panel.frame();
        panel.frame();
        let (names, shown) = panel.app().dialogs().unwrap().with(|host| {
            let feed = host.get_by_id::<GradientStopPopover>(dialog_id(KIND)).and_then(|popover| popover.feed.as_ref()).expect("the view's feed");
            let shown = feed.selected_swatch.and_then(|i| feed.swatches.get(i)).map(|(name, _)| name.clone());
            (feed.swatches.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>(), shown)
        });
        let drawn: Vec<String> =
            names.into_iter().filter(|name| panel.selected_role(name, craft::ui::contract::Role::LIST_BOX_OPTION) == Some(true)).collect();
        assert_eq!(drawn, shown.iter().cloned().collect::<Vec<_>>(), "the cells the view draws selected");
        shown
    }

    #[test]
    fn the_swatches_view_shows_the_process_swatch_picked_among_two_of_one_color() {
        let mut app = app();
        for name in ["First teal", "Second teal"] {
            app.run("swatch.new", json!({"name": name, "color": "#008080"})).unwrap();
        }
        let mut panel = swatches_view(app);
        assert_eq!(shown_swatch(&mut panel), None, "the stop's green is no swatch's");
        panel.click("Second teal");
        assert_eq!(stops(&panel.app())[1].color.to_hex(), "#008080");
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("Second teal"));
        let undo = panel.app().session.active().unwrap().history.undo.len();
        panel.click("First teal");
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("First teal"));
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo, "the same color again is no edit");
    }

    #[test]
    fn the_swatches_view_remembers_a_pick_of_the_fallback_swatch_after_reordering() {
        let mut app = app();
        for name in ["First teal", "Second teal"] {
            app.run("swatch.new", json!({"name": name, "color": "#008080"})).unwrap();
        }
        assert_eq!(crate::panels::gradient::recolor_selected(&mut app, Color::from_hex("#008080").unwrap(), &json!({})), Ok(true));
        let mut panel = swatches_view(app);
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("First teal"), "the first matching process swatch is the fallback");
        let undo = panel.app().session.active().unwrap().history.undo.len();
        panel.click("First teal");
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo, "the displayed swatch changes no paint");
        let first = panel.app().session.active().unwrap().doc.swatches_iter().position(|s| s.name == "First teal").unwrap();
        panel.app().run("swatch.move", json!({"name": "Second teal", "to": first})).unwrap();
        assert_eq!(
            shown_swatch(&mut panel).as_deref(),
            Some("First teal"),
            "the explicit pick stays selected after the other swatch moves before it"
        );
    }

    #[test]
    fn the_swatches_view_keeps_the_picked_process_swatch_through_a_rename() {
        let mut app = app();
        for name in ["First teal", "Second teal"] {
            app.run("swatch.new", json!({"name": name, "color": "#008080"})).unwrap();
        }
        let mut panel = swatches_view(app);
        panel.click("Second teal");
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("Second teal"));
        panel.app().run("swatch.edit", json!({"name": "Second teal", "newName": "Renamed teal"})).unwrap();
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("Renamed teal"), "the renamed swatch stays the one shown");
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("First teal"), "Undo of the rename falls back to the first qualifying swatch");
        panel.click("Second teal");
        panel.app().run("swatch.edit", json!({"name": "First teal", "newName": "Other teal"})).unwrap();
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("Second teal"), "a rename of the other swatch moves nothing");
        let first = panel.app().session.active().unwrap().doc.swatches_iter().position(|s| s.name == "Other teal").unwrap();
        panel.app().run("swatch.move", json!({"name": "Second teal", "to": first})).unwrap();
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("Second teal"), "the picked swatch moved before the other stays the one shown");
    }

    #[test]
    fn the_swatches_view_keeps_the_picked_swatch_when_the_popover_moves_its_stop_past_a_neighbor() {
        let mut app = app();
        let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 0.5, "color": "#008080"}, {"offset": 0.7, "color": "#000000"}]);
        app.run("paint.setFill", json!({"gradient": {"stops": stops, "start": [100, 150], "end": [200, 150]}})).unwrap();
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        for name in ["First teal", "Second teal"] {
            app.run("swatch.new", json!({"name": name, "color": "#008080"})).unwrap();
        }
        let mut panel = swatches_view(app);
        panel.click("Second teal");
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("Second teal"));
        panel.app().dialogs().unwrap().with(|host| {
            host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND)).expect("the popover").filed.fields.location = Some(90.0);
        });
        panel.frame();
        assert_eq!(panel.app().session.selected_stop(), Some(2), "the stop crossed its neighbor");
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("Second teal"), "the pick moved with its stop");
    }

    #[test]
    fn the_swatches_view_keeps_the_picked_swatch_through_a_rename_in_a_batch() {
        let mut app = app();
        for name in ["First teal", "Second teal"] {
            app.run("swatch.new", json!({"name": name, "color": "#008080"})).unwrap();
        }
        let mut panel = swatches_view(app);
        panel.click("Second teal");
        panel
            .app()
            .run("command.batch", json!({"commands": [{"command": "swatch.edit", "params": {"name": "Second teal", "newName": "Renamed teal"}}]}))
            .unwrap();
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("Renamed teal"));
    }

    #[test]
    fn the_swatches_view_keeps_the_pick_when_a_batch_renames_a_swatch_in_another_document() {
        let mut app = app();
        for name in ["First teal", "Second teal"] {
            app.run("swatch.new", json!({"name": name, "color": "#008080"})).unwrap();
        }
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        for name in ["First teal", "Second teal"] {
            app.run("swatch.new", json!({"name": name, "color": "#008080"})).unwrap();
        }
        app.run("document.activate", json!({"index": 0})).unwrap();
        let mut panel = swatches_view(app);
        panel.click("Second teal");
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("Second teal"));
        panel
            .app()
            .run(
                "command.batch",
                json!({"commands": [
                    {"command": "document.activate", "params": {"index": 1}},
                    {"command": "swatch.edit", "params": {"name": "Second teal", "newName": "Renamed teal"}},
                    {"command": "document.activate", "params": {"index": 0}}
                ]}),
            )
            .unwrap();
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("Second teal"));
        assert!(panel.app().session.documents()[1].doc.swatch("Renamed teal").is_some());
    }

    #[test]
    fn the_swatches_view_follows_renames_that_bypass_app_run() {
        let mut app = app();
        for name in ["First teal", "Second teal"] {
            app.run("swatch.new", json!({"name": name, "color": "#008080"})).unwrap();
        }
        let mut panel = swatches_view(app);
        panel.click("Second teal");
        panel.app().session.execute("swatch.edit", &json!({"name": "Second teal", "newName": "Renamed teal"})).unwrap();
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("Renamed teal"));
    }

    #[test]
    fn the_swatches_view_does_not_give_a_deleted_picked_swatch_to_its_neighbor() {
        let mut app = app();
        for name in ["First teal", "Second teal", "Third teal"] {
            app.run("swatch.new", json!({"name": name, "color": "#008080"})).unwrap();
        }
        let mut panel = swatches_view(app);
        panel.click("Second teal");
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("Second teal"));
        panel.app().run("swatch.delete", json!({"name": "Second teal"})).unwrap();
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("First teal"), "the swatch after the deleted one is not taken for it");
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("Second teal"), "Undo of the deletion shows the picked swatch again");
    }

    #[test]
    fn the_swatches_view_does_not_give_a_deleted_picked_swatch_to_a_replacement() {
        let mut app = app();
        for name in ["First teal", "Second teal"] {
            app.run("swatch.new", json!({"name": name, "color": "#008080"})).unwrap();
        }
        let mut panel = swatches_view(app);
        panel.click("Second teal");
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("Second teal"));
        panel.app().run("swatch.delete", json!({"name": "Second teal"})).unwrap();
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("First teal"));
        panel.app().run("swatch.new", json!({"name": "New teal", "color": "#008080"})).unwrap();
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("First teal"), "a new swatch in the deleted one's place is not taken for it");
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("First teal"));
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("Second teal"), "Undo of the deletion shows the picked swatch again");
    }

    #[test]
    fn the_swatches_view_does_not_follow_a_replacement_in_a_batch() {
        let mut app = app();
        for name in ["First teal", "Second teal"] {
            app.run("swatch.new", json!({"name": name, "color": "#008080"})).unwrap();
        }
        let mut panel = swatches_view(app);
        panel.click("Second teal");
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("Second teal"));
        panel
            .app()
            .run(
                "command.batch",
                json!({"commands": [
                    {"command": "swatch.delete", "params": {"name": "Second teal"}},
                    {"command": "swatch.new", "params": {"name": "New teal", "color": "#008080"}}
                ]}),
            )
            .unwrap();
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("First teal"), "the replacement does not inherit the pick");
    }

    #[test]
    fn the_swatches_view_shows_the_tint_swatch_picked_among_two_of_one_tint() {
        let mut app = app();
        app.run("swatch.new", json!({"name": "Green ink", "color": "#00ff00", "spot": true})).unwrap();
        let tints: Vec<String> =
            (0..2).map(|_| app.run("swatch.new", json!({"swatch": "Green ink", "tint": 40})).unwrap()["name"].as_str().unwrap().to_owned()).collect();
        assert_ne!(tints[0], tints[1]);
        let mut panel = swatches_view(app);
        panel.click(&tints[1]);
        let stop = stops(&panel.app())[1].clone();
        assert_eq!((stop.swatch.as_deref(), (stop.tint * 100.0).round()), (Some("Green ink"), 40.0));
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some(tints[1].as_str()));
        panel.click(&tints[0]);
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some(tints[0].as_str()));
        panel.click("Green ink");
        assert_eq!(stops(&panel.app())[1].tint, 1.0);
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("Green ink"));
    }

    #[test]
    fn a_spot_color_of_the_stop_color_links_the_stop_and_its_base_resets_a_tint() {
        let mut app = app();
        app.run("swatch.new", json!({"name": "Green ink", "color": "#00ff00", "spot": true})).unwrap();
        let mut panel = swatches_view(app);
        assert_eq!(shown_swatch(&mut panel), None, "the stop's green is not linked to the ink");
        panel.click("Green ink");
        assert_eq!(stops(&panel.app())[1].swatch.as_deref(), Some("Green ink"));
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("Green ink"));

        // Two spot inks of the stop's green: the unlinked stop shows neither, and a pick links the stop to that one.
        let mut app = self::app();
        for name in ["First green ink", "Second green ink"] {
            app.run("swatch.new", json!({"name": name, "color": "#00ff00", "spot": true})).unwrap();
        }
        let mut panel = swatches_view(app);
        assert_eq!(shown_swatch(&mut panel), None, "the stop's green is linked to neither ink");
        panel.click("Second green ink");
        assert_eq!(stops(&panel.app())[1].swatch.as_deref(), Some("Second green ink"));
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("Second green ink"));

        let mut app = self::app();
        app.run("swatch.new", json!({"name": "Green ink", "color": "#00ff00", "spot": true})).unwrap();
        let link = json!({"swatch": "Green ink", "tint": 40});
        assert_eq!(crate::panels::gradient::recolor_selected(&mut app, Color::from_hex("#00ff00").unwrap(), &link), Ok(true));
        assert_eq!((stops(&app)[1].tint * 100.0).round(), 40.0);
        let mut panel = swatches_view(app);
        assert_eq!(shown_swatch(&mut panel), None, "a 40% tint is not the ink at 100%");
        panel.click("Green ink");
        let stop = stops(&panel.app())[1].clone();
        assert_eq!((stop.swatch.as_deref(), stop.tint), (Some("Green ink"), 1.0));
    }

    #[test]
    fn picking_the_displayed_swatch_recolors_every_selected_objects_stop() {
        let mut app = app();
        let first = app.session.active().unwrap().selection.objects[0];
        let mut second_stops = stops(&app);
        second_stops[1].set_color(Color::from_hex("#0000ff").unwrap(), None);
        let second = app.run("shape.rectangle", json!({"x": 230, "y": 80, "width": 50, "height": 90})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"gradient": {"stops": vectorcraft_tools::params::stops_json(&second_stops)}})).unwrap();
        app.run("swatch.new", json!({"name": "Stop green", "color": "#00ff00"})).unwrap();
        app.run("select.set", json!({"ids": [first.0, second]})).unwrap();
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let mut panel = swatches_view(app);
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("Stop green"));
        panel.click("Stop green");
        let app = panel.app();
        let st = app.session.active().unwrap();
        for id in &st.selection.objects {
            let Paint::Gradient(paint) = st.doc.node(*id).unwrap().appearance.paint_at(None, true).unwrap() else {
                panic!("expected a gradient");
            };
            assert_eq!(paint.gradient.stops[1].color.to_hex(), "#00ff00");
        }
        assert_eq!(st.selection.objects.len(), 2);
    }

    #[test]
    fn picking_the_displayed_swatch_keeps_every_selected_objects_gradient_swatch_link() {
        let mut app = app();
        let first = app.session.active().unwrap().selection.objects[0];
        app.run("swatch.new", json!({"name": "Stop green", "color": stops(&app)[1].color.to_hex()})).unwrap();
        let mut params = crate::panels::swatch_paint_params(&active_paint(&app));
        params["name"] = json!("Linked gradient");
        app.run("swatch.new", params).unwrap();
        app.run("paint.setFill", json!({"swatch": "Linked gradient"})).unwrap();
        let second = app.run("shape.rectangle", json!({"x": 230, "y": 80, "width": 50, "height": 90})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"swatch": "Linked gradient"})).unwrap();
        app.run("select.set", json!({"ids": [first.0, second]})).unwrap();
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let mut panel = swatches_view(app);
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("Stop green"));
        let undo = panel.app().session.active().unwrap().history.undo.len();
        panel.click("Stop green");
        let app = panel.app();
        let st = app.session.active().unwrap();
        assert_eq!(st.selection.objects.len(), 2);
        for id in &st.selection.objects {
            let Paint::Gradient(paint) = st.doc.node(*id).unwrap().appearance.paint_at(None, true).unwrap() else {
                panic!("expected a gradient");
            };
            assert_eq!(paint.swatch.as_deref(), Some("Linked gradient"));
        }
        assert_eq!(st.history.undo.len(), undo, "the displayed swatch changes no paint");
    }

    #[test]
    fn picking_the_stop_swatch_again_keeps_the_gradient_swatch_link() {
        let mut app = app();
        app.run("swatch.new", json!({"name": "Green ink", "color": "#00ff00", "spot": true})).unwrap();
        let green = Color::from_hex("#00ff00").unwrap();
        let target = selected(&app).unwrap();
        pick_swatch(&mut app, &target, "Green ink", green).unwrap();
        let mut params = crate::panels::swatch_paint_params(&active_paint(&app));
        params["name"] = json!("Linked gradient");
        app.run("swatch.new", params).unwrap();
        app.run("paint.setFill", json!({"swatch": "Linked gradient"})).unwrap();
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        let mut panel = swatches_view(app);
        assert_eq!(shown_swatch(&mut panel).as_deref(), Some("Green ink"));
        panel.click("Green ink");
        let Paint::Gradient(paint) = active_paint(&panel.app()) else { panic!("expected a gradient") };
        assert_eq!(paint.swatch.as_deref(), Some("Linked gradient"));
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
    }

    #[test]
    fn confirm_applies_colour_opacity_and_location() {
        let mut app = app();
        open_popover(&mut app);
        for (field, value) in [("color", json!("#ff0000")), ("opacity", json!(40)), ("location", json!(80))] {
            set(&app, field, value).unwrap();
        }
        confirm(&mut app);
        let s = stops(&app);
        assert_eq!((s[1].color.to_hex(), s[1].opacity, (s[1].offset * 100.0).round()), ("#ff0000".to_string(), 0.4, 80.0));
        assert!(!is_open(&app));
        // Moving it onto the last stop's location keeps it before that stop.
        open_popover(&mut app);
        set(&app, "location", json!(100)).unwrap();
        confirm(&mut app);
        let s = stops(&app);
        assert_eq!((app.session.selected_stop(), s[1].color.to_hex(), s[1].offset), (Some(1), "#ff0000".to_string(), 1.0));
        assert_eq!((s[2].color.to_hex(), s[2].offset), ("#000000".to_string(), 1.0));
        // Moving it past the last stop keeps it selected at its new index.
        open_popover(&mut app);
        set(&app, "location", json!(80)).unwrap();
        confirm(&mut app);
        app.run("paint.editGradient", json!({"stop": {"index": 2, "offset": 0.9}})).unwrap();
        open_popover(&mut app);
        set(&app, "location", json!(100)).unwrap();
        confirm(&mut app);
        assert_eq!((app.session.selected_stop(), stops(&app)[2].color.to_hex()), (Some(2), "#ff0000".to_string()));
        // A colour that is not `#rrggbb` is refused when it is set.
        open_at(&mut app, 2, opener());
        assert!(set(&app, "color", json!("red")).is_err());
        assert!(set(&app, "color", json!("#ff000080")).is_err());
    }

    /// The gradient stop popover's fields in docs/control-protocol.md.
    const CONTROL_GRADIENT_STOP: [&str; 2] = [
        "which `ui.inspect` lists with key null and the fields `tab` (`color` or `swatches`), `color`, `opacity` and `location` for a stop (`spread` for the selected point of a freeform gradient on an object)",
        "set `color` (hex), `opacity` or `location` (percentages) and `ui.dialog.confirm` to apply them to the selected stop. For the selected point of a freeform gradient on an object, set `spread` (a percentage) instead of `location`",
    ];

    /// The popover answered with the requests docs/control-protocol.md gives, sent through the control channel: it is
    /// listed with the documented fields, refuses `index`, `x`, `y` and a point's `spread`, and confirm moves the
    /// selected stop.
    #[test]
    fn the_documented_gradient_stop_fields_are_the_ones_the_popover_lists() {
        crate::testing::assert_documented("docs/control-protocol.md", include_str!("../../../../docs/control-protocol.md"), &CONTROL_GRADIENT_STOP);
        let mut app = app();
        open_popover(&mut app);
        let listed = crate::control::inspect(&app, &ctx(&app))["dialogs"].as_array().and_then(|d| d.last().cloned()).expect("the popover is listed");
        assert_eq!(listed["key"], Value::Null, "{listed}");
        let mut fields: Vec<&str> = listed["fields"].as_object().expect("the popover lists its fields").keys().map(String::as_str).collect();
        fields.sort_unstable();
        assert_eq!(fields, ["color", "location", "opacity", "tab"], "{listed}");
        for field in ["index", "x", "y", "spread"] {
            let r = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": field, "value": 0}));
            assert_eq!(r["error"], format!("unknown field `{field}`"), "{r}");
        }
        for (method, params) in [
            ("ui.dialog.set", json!({"field": "tab", "value": "swatches"})),
            ("ui.dialog.set", json!({"field": "location", "value": 25})),
            ("ui.dialog.confirm", json!({})),
        ] {
            let r = crate::testing::control_reply(&mut app, method, params.clone());
            assert_eq!(r["ok"], true, "{method} {params} is refused: {r}");
        }
        assert_eq!((stops(&app)[1].offset * 100.0).round(), 25.0, "the selected stop moves to 25%");
        assert!(!is_open(&app));
    }

    /// Leaving Opacity or Location on text that is not a number cancels the typing, and OK then leaves the stop as it
    /// was.
    #[test]
    fn a_canceled_opacity_or_location_leaves_the_stop_as_it_was() {
        use craft::ui::contract::Role;
        use egui::{Key, Modifiers};

        use crate::tests::panel_harness::Panel;

        for name in ["Opacity", "Location"] {
            let mut panel = Panel::new(app(), crate::tests::picks::dialogs);
            panel.room(egui::vec2(1280.0, 1100.0));
            open_popover(&mut panel.app());
            panel.frame();
            let before = stops(&panel.app());
            panel.click_role(name, Role::SPIN_BUTTON);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("40");
            panel.type_text("x");
            panel.key(Key::Tab, Modifiers::NONE);
            panel.frame();
            assert!(is_open(&panel.app()), "leaving {name} keeps the popover open");
            confirm(&mut panel.app());
            assert_eq!(stops(&panel.app()), before, "OK after leaving {name} on text that is not a number leaves the stop as it was");
        }
    }

    /// The Opacity field's slider previews its drag on the stop or point, and the whole drag is one undo step. The
    /// popover stays open during the drag and after Undo.
    #[test]
    fn a_drag_on_the_opacity_slider_is_one_undo_step() {
        use craft::ui::contract::Role;

        use crate::tests::panel_harness::Panel;

        for point in [false, true] {
            let mut app = app();
            if point {
                app.run("paint.editGradient", json!({"kind": "freeform"})).unwrap();
                app.run("paint.freeform.selectPoint", json!({"index": 1})).unwrap();
                app.run("paint.freeform.setPoint", json!({"index": 1, "opacity": 0.5})).unwrap();
            } else {
                app.run("paint.editGradient", json!({"stop": {"index": 1, "opacity": 0.5}})).unwrap();
            }
            let mut panel = Panel::new(app, crate::tests::picks::dialogs);
            panel.room(egui::vec2(1280.0, 1100.0));
            open_popover(&mut panel.app());
            panel.frame();
            let state = |panel: &Panel| {
                let app = panel.app();
                assert!(is_open(&app), "point: {point}: the popover stays open");
                (selected(&app).expect("the stop or point").opacity(), app.session.active().unwrap().history.undo.len())
            };
            let (start, depth) = state(&panel);
            assert_eq!(start, 0.5, "point: {point}");
            panel.click_role("Opacity", Role::SPIN_BUTTON);
            panel.key(Key::ArrowDown, Modifiers::ALT);
            let track = panel.rect_role("Opacity", Role::SLIDER);
            panel.drag_hold_between(track.center(), egui::pos2(track.right() + 40.0, track.center().y));
            panel.frame();
            assert_eq!(state(&panel), (1.0, depth), "point: {point}: the gradient follows the drag");
            panel.release();
            panel.frame();
            assert_eq!(state(&panel), (1.0, depth + 1), "point: {point}: the drag is one undo step");

            let track = panel.rect_role("Opacity", Role::SLIDER);
            panel.drag_hold_between(track.center(), egui::pos2(track.left() - 40.0, track.center().y));
            panel.release();
            panel.frame();
            assert_eq!(state(&panel), (0.0, depth + 2), "point: {point}: the second drag is its own undo step");
            for (opacity, steps) in [(1.0, depth + 1), (0.5, depth)] {
                panel.app().run("edit.undo", json!({})).unwrap();
                panel.frame();
                assert_eq!(state(&panel), (opacity, steps), "point: {point}: Undo takes back one drag");
            }
        }
    }

    /// Escape during a drag on the arrow of the Opacity field gives the stop of each selected object its own opacity back.
    #[test]
    fn escape_during_a_drag_on_the_opacity_arrow_restores_every_selected_object() {
        use craft::ui::contract::Role;

        use crate::tests::panel_harness::Panel;

        let mut app = app();
        let first = app.session.active().unwrap().selection.objects[0];
        app.run("paint.editGradient", json!({"stop": {"index": 1, "opacity": 0.5}})).unwrap();
        let mut second_stops = stops(&app);
        second_stops[1].opacity = 0.25;
        let second = app.run("shape.rectangle", json!({"x": 230, "y": 80, "width": 50, "height": 90})).unwrap()["id"].as_u64().unwrap();
        app.run("paint.setFill", json!({"gradient": {"stops": vectorcraft_tools::params::stops_json(&second_stops)}})).unwrap();
        app.run("select.set", json!({"ids": [first.0, second]})).unwrap();
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let mut panel = Panel::new(app, crate::tests::picks::dialogs);
        panel.room(egui::vec2(1280.0, 1100.0));
        open_popover(&mut panel.app());
        panel.frame();
        let state = |panel: &Panel| {
            let app = panel.app();
            let opacity = |id| match node_fill(&app, id) {
                Paint::Gradient(paint) => paint.gradient.stops[1].opacity,
                _ => panic!("expected a gradient"),
            };
            ([opacity(first), opacity(NodeId(second))], app.session.active().unwrap().history.undo.len())
        };
        let start = state(&panel);
        assert_eq!(start.0, [0.5, 0.25]);
        let arrow = panel.part_rect_role("Opacity", Role::SPIN_BUTTON, PartKey::new("slider")).expect("the field shows its arrow").center();
        panel.drag_hold_between(arrow, arrow + egui::vec2(400.0, 0.0));
        panel.frame();
        assert_eq!(state(&panel), ([1.0, 1.0], start.1), "both stops follow the drag");
        panel.key(Key::Escape, Modifiers::NONE);
        panel.release();
        panel.frame();
        assert_eq!(state(&panel), start);
    }

    #[test]
    fn the_popover_discards_a_pending_edit_after_selecting_other_art() {
        let mut app = app();
        let first = app.session.doc().unwrap().selection.objects[0];
        let gradient = json!({"stops": [{"offset": 0, "color": "#000000"}, {"offset": 0.5, "color": "#0000ff"}, {"offset": 1, "color": "#ffffff"}]});
        let second = app.run("shape.rectangle", json!({"x": 230, "y": 80, "width": 50, "height": 90})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"gradient": gradient})).unwrap();
        app.run("select.set", json!({"ids": [first.0]})).unwrap();
        open_popover(&mut app);
        set(&app, "opacity", json!(25)).unwrap();
        app.run("select.set", json!({"ids": [second]})).unwrap();
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let before = app.session.doc().unwrap().doc.clone();
        confirm(&mut app);
        assert_eq!(app.session.doc().unwrap().doc, before);
        assert!(!is_open(&app));

        open_popover(&mut app);
        set(&app, "opacity", json!(25)).unwrap();
        confirm(&mut app);
        assert_eq!(stops(&app)[1].opacity, 0.25);
    }

    #[test]
    fn the_popover_discards_a_pending_edit_after_file_revert() {
        let mut app = app();
        let dir = vectorcraft_testkit::TempDir::new("gradient-stop-revert");
        app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
        app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
        let art = app.session.doc().unwrap().selection.objects[0];
        app.run("file.saveAs", json!({"path": dir.join("Art.vectorcraft")})).unwrap();
        open_popover(&mut app);
        set(&app, "opacity", json!(25)).unwrap();

        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        app.run("select.set", json!({"ids": [art.0]})).unwrap();
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let before = app.session.doc().unwrap().doc.clone();
        confirm(&mut app);
        assert_eq!(app.session.doc().unwrap().doc, before, "OK must leave the restored gradient as it is");
        assert!(!is_open(&app));

        open_popover(&mut app);
        set(&app, "opacity", json!(25)).unwrap();
        confirm(&mut app);
        assert_eq!(stops(&app)[1].opacity, 0.25);
    }

    #[test]
    fn the_popover_does_not_send_live_edits_to_another_stop() {
        let mut app = app();
        open_popover(&mut app);
        let dialogs = app.dialogs().unwrap();
        let ctx = ctx(&app);
        dialogs.with(|host| {
            host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND)).unwrap().filed.fields.opacity = Some(25.0);
        });
        app.run("gradient.selectStop", json!({"index": 2})).unwrap();
        host::pump(&mut app, &ctx);
        assert!(!is_open(&app));
        assert_eq!(stops(&app)[2].opacity, 1.0);
    }

    fn replace_gradient(app: &mut VectorcraftApp) {
        let stops = json!([{"offset": 0, "color": "#000000"}, {"offset": 0.5, "color": "#0000ff"}, {"offset": 1, "color": "#ffffff"}]);
        app.run("paint.setFill", json!({"gradient": {"stops": stops, "start": [100, 150], "end": [200, 150]}})).unwrap();
        assert_eq!(app.session.selected_stop(), Some(1));
    }

    #[test]
    fn the_popover_discards_confirmed_edits_to_a_replacement_gradient() {
        let mut app = app();
        open_popover(&mut app);
        set(&app, "opacity", json!(25)).unwrap();
        let ctx = ctx(&app);
        app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, dialog_id(KIND)));
        replace_gradient(&mut app);
        host::pump(&mut app, &ctx);
        assert_eq!(stops(&app)[1].opacity, 1.0, "the finished answer belongs to the original gradient");
    }

    #[test]
    fn the_popover_discards_live_edits_to_a_replacement_gradient() {
        let mut app = app();
        open_popover(&mut app);
        app.dialogs().unwrap().with(|host| {
            host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND)).unwrap().filed.fields.opacity = Some(25.0);
        });
        replace_gradient(&mut app);
        let ctx = ctx(&app);
        host::pump(&mut app, &ctx);
        assert_eq!(stops(&app)[1].opacity, 1.0, "the live edit belongs to the original gradient");
        assert!(!is_open(&app));
    }

    #[test]
    fn committing_an_unchanged_location_keeps_the_popover_on_its_coincident_stop() {
        let mut app = app();
        let coincident = json!([
            {"offset": 0, "color": "#ffffff"},
            {"offset": 0.37, "color": "#00ff00"},
            {"offset": 0.37, "color": "#0000ff"},
            {"offset": 1, "color": "#000000"}
        ]);
        app.run("paint.setFill", json!({"gradient": {"stops": coincident, "start": [100, 150], "end": [200, 150]}})).unwrap();
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        open_popover(&mut app);
        let before = stops(&app);
        let undo = app.session.active().unwrap().history.undo.len();
        let ctx = ctx(&app);
        let commit = |app: &mut VectorcraftApp, fields: PopoverFields| {
            app.dialogs().unwrap().with(|host| host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND)).unwrap().filed.fields = fields);
            host::pump(app, &ctx);
        };

        commit(&mut app, PopoverFields { location: Some(37.0), ..Default::default() });
        assert_eq!(stops(&app), before);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        commit(&mut app, PopoverFields { opacity: Some(25.0), ..Default::default() });
        let edited = stops(&app);
        assert_eq!(edited[1].opacity, 0.25, "the opacity edit reaches the selected green stop");
        assert_eq!(edited[2], before[2], "the coincident blue stop is unchanged");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(stops(&app), before);
    }

    #[test]
    fn undo_after_a_stop_crosses_its_neighbor_does_not_edit_the_neighbor() {
        let mut app = app();
        open_at(&mut app, 0, opener());
        assert!(is_open(&app));
        let ctx = ctx(&app);
        let edit = |app: &VectorcraftApp, fields: PopoverFields| {
            app.dialogs().unwrap().with(|host| host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND)).unwrap().filed.fields = fields);
        };
        edit(&app, PopoverFields { location: Some(75.0), ..PopoverFields::default() });
        host::pump(&mut app, &ctx);
        assert_eq!(app.session.selected_stop(), Some(1), "the stop crossed its neighbor");
        app.run("edit.undo", json!({})).unwrap();
        host::pump(&mut app, &ctx);
        if is_open(&app) {
            edit(&app, PopoverFields { opacity: Some(25.0), ..PopoverFields::default() });
            host::pump(&mut app, &ctx);
            let stops = stops(&app);
            assert!(stops[0].opacity < 1.0, "the edit reaches the stop the popover opened on");
            assert_eq!(stops[1].opacity, 1.0, "the neighbor is left alone");
        }
    }

    #[test]
    fn redo_after_a_stop_crosses_its_neighbor_does_not_reopen_on_the_neighbor() {
        let mut app = app();
        open_at(&mut app, 0, opener());
        let ctx = ctx(&app);
        app.dialogs().unwrap().with(|host| {
            host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND)).unwrap().filed.fields.location = Some(75.0);
        });
        host::pump(&mut app, &ctx);
        assert_eq!(app.session.selected_stop(), Some(1), "the stop crossed its neighbor");
        app.run("edit.undo", json!({})).unwrap();
        app.run("gradient.selectStop", json!({"index": 0})).unwrap();
        host::pump(&mut app, &ctx);
        assert!(is_open(&app), "Undo returns to the paint it owned on stop 0");
        app.run("edit.redo", json!({})).unwrap();
        app.run("gradient.selectStop", json!({"index": 0})).unwrap();
        host::pump(&mut app, &ctx);
        assert!(!is_open(&app), "after Redo, stop 0 is the neighbor");
    }

    #[test]
    fn its_earlier_paint_set_again_from_elsewhere_closes_the_popover() {
        let mut app = app();
        open_popover(&mut app);
        let ctx = ctx(&app);
        let queue = |app: &VectorcraftApp, opacity: f64| {
            app.dialogs().unwrap().with(|host| {
                host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND)).unwrap().filed.fields.opacity = Some(opacity);
            });
        };
        queue(&app, 25.0);
        host::pump(&mut app, &ctx);
        assert!(is_open(&app) && stops(&app)[1].opacity < 1.0, "the live edit applied");
        // The fixture's gradient again, set without Undo.
        let stops_json = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 0.5, "color": "#00ff00"}, {"offset": 1, "color": "#000000"}]);
        app.run("paint.setFill", json!({"gradient": {"stops": stops_json, "start": [100, 150], "end": [200, 150]}})).unwrap();
        assert_eq!(app.session.selected_stop(), Some(1));
        queue(&app, 50.0);
        host::pump(&mut app, &ctx);
        assert!(!is_open(&app), "a gradient from elsewhere closes it, even one it owned before");
        assert_eq!(stops(&app)[1].opacity, 1.0, "the pending edit is discarded");
    }

    #[test]
    fn undo_after_a_long_live_drag_keeps_the_popover_open() {
        let mut app = app();
        open_popover(&mut app);
        let ctx = ctx(&app);
        let dialogs = app.dialogs().unwrap();
        let gesture = GestureId::new(1);
        let pick = |hex: &str| PickedColor::rgb(Srgba::from_hex(hex).unwrap());
        let before = pick("#00ff00");
        let original = stops(&app)[1].color.to_hex();
        let samples = (0..2 * TargetOwner::EARLIER).map(|i| EditEvent::update(gesture, pick(&format!("#{:02x}0000", 40 + i))));
        for edit in samples.chain([EditEvent::commit(gesture, Mixed::Same(before), pick("#0000ff"))]) {
            let mut edit = Some(edit);
            ctx.run_ui(Default::default(), |ui| {
                let Some(edit) = edit.take() else { return };
                let mut state = ColorPanelState::default();
                let mut output = ColorPanel::new(Bind::bound(&mut state), [before.color; 2]).show(ui);
                output.edits.push((PanelTarget::Foreground, edit));
                dialogs.with(|host| {
                    host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND)).unwrap().filed.panels.push(output);
                });
            })
            .textures_delta
            .clear();
            host::pump(&mut app, &ctx);
        }
        assert_eq!(stops(&app)[1].color.to_hex(), "#0000ff");
        app.run("edit.undo", json!({})).unwrap();
        host::pump(&mut app, &ctx);
        assert_eq!(stops(&app)[1].color.to_hex(), original, "Undo returns to the paint before the drag");
        assert!(is_open(&app), "the paint before the drag is still the popover's own");
    }

    #[test]
    fn undo_of_its_own_edit_keeps_the_popover_open() {
        let mut app = app();
        open_popover(&mut app);
        app.dialogs().unwrap().with(|host| {
            host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND)).unwrap().filed.fields.opacity = Some(25.0);
        });
        let ctx = ctx(&app);
        host::pump(&mut app, &ctx);
        assert!(stops(&app)[1].opacity < 1.0, "the live edit applied");
        app.run("edit.undo", json!({})).unwrap();
        host::pump(&mut app, &ctx);
        assert_eq!(stops(&app)[1].opacity, 1.0);
        assert!(is_open(&app), "Undo returns to a paint the popover owned");
        app.run("edit.redo", json!({})).unwrap();
        host::pump(&mut app, &ctx);
        assert!(is_open(&app), "Redo returns to a paint the popover owned");
        replace_gradient(&mut app);
        host::pump(&mut app, &ctx);
        assert!(!is_open(&app), "a gradient from elsewhere still closes it");
    }

    #[test]
    fn discards_edits_when_only_a_secondary_selected_gradient_is_replaced() {
        let mut app = app();
        let first = app.session.active().unwrap().selection.objects[0];
        let second = app.run("shape.rectangle", json!({"x": 230, "y": 80, "width": 50, "height": 90})).unwrap()["id"].clone();
        let initial = json!({"stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 0.5, "color": "#00ff00"}, {"offset": 1, "color": "#000000"}],
            "start": [100, 150], "end": [200, 150]});
        app.run("paint.setFill", json!({"id": second, "gradient": initial})).unwrap();
        app.run("select.set", json!({"ids": [first.0, second]})).unwrap();
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        assert_eq!(app.session.active().unwrap().selection.objects[0], first);
        open_popover(&mut app);
        set(&app, "opacity", json!(25)).unwrap();
        let proxy = active_paint(&app);
        let selected = app.session.active().unwrap().selection.objects.clone();
        let gradient = json!({"stops": [{"offset": 0, "color": "#000000"}, {"offset": 0.5, "color": "#0000ff"}, {"offset": 1, "color": "#ffffff"}]});
        app.run("paint.setFill", json!({"id": second, "gradient": gradient})).unwrap();
        assert_eq!(app.session.active().unwrap().selection.objects, selected);
        assert_eq!(app.session.selected_stop(), Some(1));
        assert_eq!(active_paint(&app), proxy);
        let before = app.session.active().unwrap().doc.clone();
        confirm(&mut app);
        assert!(app.session.active().unwrap().doc == before, "the edit must not overwrite the secondary replacement");
    }

    #[test]
    fn its_live_color_drag_stays_open_and_commits_once() {
        let mut app = app();
        open_popover(&mut app);
        let undo = app.session.active().unwrap().history.undo.len();
        let ctx = ctx(&app);
        let dialogs = app.dialogs().unwrap();
        let gesture = GestureId::new(1);
        let pick = |hex| PickedColor::rgb(Srgba::from_hex(hex).unwrap());
        let before = pick("#00ff00");
        for (edit, expected) in
            [(EditEvent::update(gesture, pick("#ff0000")), "#ff0000"), (EditEvent::commit(gesture, Mixed::Same(before), pick("#0000ff")), "#0000ff")]
        {
            let mut edit = Some(edit);
            ctx.run_ui(Default::default(), |ui| {
                let Some(edit) = edit.take() else { return };
                let mut state = ColorPanelState::default();
                let mut output = ColorPanel::new(Bind::bound(&mut state), [before.color; 2]).show(ui);
                output.edits.push((PanelTarget::Foreground, edit));
                dialogs.with(|host| {
                    host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND)).unwrap().filed.panels.push(output);
                });
            })
            .textures_delta
            .clear();
            host::pump(&mut app, &ctx);
            assert!(is_open(&app));
            assert_eq!(stops(&app)[1].color.to_hex(), expected);
        }
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
    }

    fn preview_popover_color(app: &mut VectorcraftApp) {
        let ctx = ctx(app);
        let dialogs = app.dialogs().unwrap();
        let picked = PickedColor::rgb(Srgba::from_hex("#ff0000").unwrap());
        ctx.run_ui(Default::default(), |ui| {
            let mut state = ColorPanelState::default();
            let mut output = ColorPanel::new(Bind::bound(&mut state), [picked.color; 2]).show(ui);
            output.edits.push((PanelTarget::Foreground, EditEvent::update(GestureId::new(1), picked)));
            dialogs.with(|host| {
                host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND)).unwrap().filed.panels.push(output);
            });
        })
        .textures_delta
        .clear();
        host::pump(app, &ctx);
        assert!(is_open(app));
        assert!(app.session.in_interaction());
        assert_eq!(selected(app).unwrap().color().to_hex(), "#ff0000");
    }

    #[test]
    fn color_preview_survives_location_confirm() {
        let mut app = distinct_gradients();
        let before = fills(&app);
        let undo = app.session.active().unwrap().history.undo.len();
        open_popover(&mut app);
        preview_popover_color(&mut app);
        let mut expected = fills(&app);
        for paint in &mut expected {
            let Paint::Gradient(paint) = paint else { panic!("expected a gradient") };
            paint.gradient.stops[1].offset = 0.25;
        }
        let reply = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "location", "value": 25}));
        assert_eq!(reply["ok"], true, "{reply}");
        let reply = crate::testing::control_reply(&mut app, "ui.dialog.confirm", json!({}));
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(fills(&app), expected);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(fills(&app), before);
    }

    /// A Color mode command during a color preview shows the previewed color in that mode and leaves it as it is.
    fn assert_mode_shows_preview(app: &mut VectorcraftApp) {
        let before = fills(app);
        assert_ne!(selected(app).unwrap().color().to_hex(), "#ff0000");
        preview_popover_color(app);
        let previewed = fills(app);
        let command = mode_command(ColorPanelMode::GrayscaleSlider);
        let reply = crate::testing::control_reply(app, "ui.menu.invoke", json!({"command": command.id, "params": command.params}));
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(fills(app), previewed);
        let now = feed(app, &selected(app).unwrap(), None);
        assert_eq!((now.shown, now.values.model), (ColorPanelShown::Mode(ColorPanelMode::GrayscaleSlider), "gray"));
        assert!(is_open(app));
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(fills(app), before);
    }

    #[test]
    fn color_preview_is_used_for_stop_mode_command() {
        let mut app = app();
        open_popover(&mut app);
        assert_mode_shows_preview(&mut app);
    }

    #[test]
    fn color_preview_is_used_for_point_mode_command() {
        let mut app = app();
        app.run("paint.editGradient", json!({"kind": "freeform"})).unwrap();
        app.run("paint.freeform.addPoint", json!({"at": [150, 150], "color": "#0000ff"})).unwrap();
        let Some(Target::Point(_, point, index)) = selected(&app) else { panic!("expected a freeform point") };
        open_at(&mut app, index, Anchor::Chip(point.at));
        assert_mode_shows_preview(&mut app);
    }

    #[test]
    fn color_preview_survives_point_properties_and_subsequent_edit() {
        let mut app = distinct_gradients();
        app.run("paint.editGradient", json!({"kind": "freeform"})).unwrap();
        app.run("paint.freeform.selectPoint", json!({"index": 0})).unwrap();
        let before = fills(&app);
        let undo = app.session.active().unwrap().history.undo.len();
        open_at(&mut app, 0, opener());
        preview_popover_color(&mut app);
        let mut expected = fills(&app);
        for paint in &mut expected {
            let Paint::Gradient(paint) = paint else { panic!("expected a gradient") };
            let mut freeform = shown_points(paint).into_owned();
            freeform.points[0].opacity = 0.25;
            freeform.points[0].spread = 0.6;
            paint.set_freeform(freeform);
        }
        for (field, value) in [("opacity", 25), ("spread", 60)] {
            let reply = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": field, "value": value}));
            assert_eq!(reply["ok"], true, "{reply}");
        }
        let reply = crate::testing::control_reply(&mut app, "ui.dialog.confirm", json!({}));
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(fills(&app), expected);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
        open_at(&mut app, 0, opener());
        let reply = crate::testing::control_reply(&mut app, "ui.dialog.set", json!({"field": "opacity", "value": 75}));
        assert_eq!(reply["ok"], true, "{reply}");
        let reply = crate::testing::control_reply(&mut app, "ui.dialog.confirm", json!({}));
        assert_eq!(reply["ok"], true, "{reply}");
        let Some(Target::Point(_, point, _)) = selected(&app) else { panic!("expected a freeform point") };
        assert!(point.opacity > 0.25);
        assert_eq!(point.color.to_hex(), "#ff0000");
        assert_eq!(point.spread, 0.6);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 2);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(fills(&app), expected);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(fills(&app), before);
    }

    #[test]
    fn the_popover_keeps_editing_the_stop_after_moving_it() {
        let mut app = app();
        // The last stop is before 100 percent, so the move takes the edited stop past it.
        app.run("paint.editGradient", json!({"stop": {"index": 2, "offset": 0.9}})).unwrap();
        open_popover(&mut app);
        app.dialogs().unwrap().with(|host| {
            host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND)).unwrap().filed.fields.location = Some(100.0);
        });
        let ctx = ctx(&app);
        host::pump(&mut app, &ctx);
        assert!(is_open(&app));
        assert_eq!(app.session.selected_stop(), Some(2));
        set(&app, "opacity", json!(25)).unwrap();
        confirm(&mut app);
        assert_eq!(stops(&app)[1].opacity, 1.0);
        assert_eq!(stops(&app)[2].opacity, 0.25);
    }

    #[test]
    fn on_a_freeform_gradient_it_edits_the_selected_point() {
        let mut app = app();
        app.run("paint.editGradient", json!({"kind": "freeform"})).unwrap();
        app.run("paint.freeform.addPoint", json!({"at": [150, 150], "color": "#0000ff"})).unwrap();
        let point = |app: &VectorcraftApp| match selected(app) {
            Some(Target::Point(_, p, i)) => (p, i),
            _ => panic!("no point selected"),
        };
        let (p, i) = point(&app);
        open_at(&mut app, i, Anchor::Chip(p.at));
        assert!(is_open(&app), "the popover opened");
        // A point has a spread and no location.
        assert_eq!(set(&app, "location", json!(50)), Err("unknown field `location`".to_owned()));
        // Agents set its colour, opacity and spread.
        for (field, value) in [("color", json!("#ff0000")), ("opacity", json!(40)), ("spread", json!(25))] {
            set(&app, field, value).unwrap();
        }
        confirm(&mut app);
        let (p, _) = point(&app);
        assert_eq!((p.color.to_hex(), p.opacity, p.spread), ("#ff0000".to_string(), 0.4, 0.25));
        assert!(!is_open(&app));
    }

    #[test]
    fn a_freeform_point_popover_recolors_the_point_across_mixed_fills() {
        let mut app = app();
        let first = app.session.active().unwrap().selection.objects[0];
        let second = app.run("shape.rectangle", json!({"x": 160, "y": 100, "width": 80, "height": 90})).unwrap();
        let second = NodeId(second["id"].as_u64().unwrap());
        let ids = [first, second];
        for (id, x, neighbor) in [(first, 100.0, "#ffdf90"), (second, 160.0, "#f08030")] {
            let points = json!([
                {"at": [x + 10.0, 112.0], "color": neighbor},
                {"at": [x + 70.0, 170.0], "color": "#663399"}
            ]);
            app.run("paint.setFill", json!({"id": id.0, "keepModel": true, "gradient": {"kind": "freeform", "freeform": {"points": points}}}))
                .unwrap();
        }
        app.run("select.set", json!({"ids": [first.0, second.0]})).unwrap();
        app.run("paint.toggleActive", json!({"fill": true})).unwrap();
        // Adding a point also refreshes the stops used by the proxy's mixed-paint comparison.
        let added = app
            .run("paint.freeform.addPoint", json!({"at": [180, 145], "color": "#006633", "keepModel": true, "opacity": 0.7, "spread": 0.25}))
            .unwrap();
        let index = 2;
        assert_eq!(added["index"], json!(index));
        assert_eq!(app.session.selected_freeform_point(), Some(index));
        let before = ids.map(|id| node_fill(&app, id));
        assert_ne!(before[0], before[1], "the two gradients differ in color and placement");
        assert_eq!(app.session.proxy_mixed(), (true, false));
        assert!(matches!(crate::panels::color::target_now(&app), crate::panels::color::Target::Paint(None, None)));
        let undo = app.session.active().unwrap().history.undo.len();
        open_at(&mut app, index, opener());
        assert!(is_open(&app));

        let ctx = ctx(&app);
        let dialogs = app.dialogs().unwrap();
        let gesture = GestureId::new(1);
        let pick = |hex| PickedColor::rgb(Srgba::from_hex(hex).unwrap());
        let original = pick("#006633");
        let output = |event| {
            let mut event = Some(event);
            let mut output = None;
            ctx.run_ui(Default::default(), |ui| {
                let Some(event) = event.take() else { return };
                let mut state = ColorPanelState::default();
                let mut panel = ColorPanel::new(Bind::bound(&mut state), [original.color; 2]).show(ui);
                panel.edits.push((PanelTarget::Foreground, event));
                output = Some(panel);
            })
            .textures_delta
            .clear();
            output.unwrap()
        };
        let with_point_color = |color| {
            before.clone().map(|mut paint| {
                let Paint::Gradient(gradient) = &mut paint else { panic!("the original fill must be a gradient") };
                let mut freeform = gradient.freeform.clone().unwrap();
                assert_eq!(freeform.points.len(), 3);
                freeform.points[index].color = color;
                gradient.set_freeform(freeform);
                paint
            })
        };
        for (edit, color) in [
            (EditEvent::update(gesture, pick("#ff0000")), Color::rgb8(255, 0, 0)),
            (EditEvent::commit(gesture, Mixed::Same(original), pick("#0000ff")), Color::rgb8(0, 0, 255)),
        ] {
            let panel = output(edit);
            dialogs.with(|host| {
                host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND)).unwrap().filed.panels.push(panel);
            });
            host::pump(&mut app, &ctx);
            assert_eq!(ids.map(|id| node_fill(&app, id)), with_point_color(color), "only the same point's color changes on each gradient");
            assert!(is_open(&app));
            assert_eq!(app.session.selected_freeform_point(), Some(index));
        }
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
        app.run("edit.undo", json!({})).unwrap();
        host::pump(&mut app, &ctx);
        assert_eq!(ids.map(|id| node_fill(&app, id)), before);
        assert_eq!(app.session.selected_freeform_point(), Some(index));
        assert!(is_open(&app));

        let point_shown = |app: &VectorcraftApp| feed(app, &selected(app).unwrap(), None).shown;
        // A shift-cycle files a local mode choice, which edits no point.
        dialogs.with(|host| {
            host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND)).unwrap().filed.mode = Some(ColorPanelMode::CmykSliders);
        });
        host::pump(&mut app, &ctx);
        assert_eq!(ids.map(|id| node_fill(&app, id)), before);
        assert_eq!(point_shown(&app), ColorPanelShown::Mode(ColorPanelMode::CmykSliders));
        assert!(is_open(&app));
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);

        // The actual mode menu files the same local choice, without dispatching a whole-fill command.
        dialogs.with(|host| host.cancel_by_id(&ctx, dialog_id(KIND)));
        app.ui.color_panel.mode = ColorPanelMode::RgbSliders;
        let mut panel = crate::tests::panel_harness::Panel::new(app, |app, ui| {
            app.dialogs().unwrap().with(|host| host.run(ui));
            host::pump(app, ui.ctx());
        });
        open_at(&mut panel.app(), index, opener());
        panel.frame();
        panel.click("RGB Sliders");
        panel.click_role("CMYK Sliders", Role::MENU_ITEM_CHECK_BOX);
        assert_eq!(ids.map(|id| node_fill(&panel.app(), id)), before);
        assert_eq!(point_shown(&panel.app()), ColorPanelShown::Mode(ColorPanelMode::CmykSliders));
        assert_eq!(panel.app().session.selected_freeform_point(), Some(index));
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
        assert!(is_open(&panel.app()));

        // The standalone Color panel's mixed target still sets whole fills.
        let mut app = panel.app();
        app.dialogs().unwrap().with(|host| host.cancel_by_id(panel.ctx(), dialog_id(KIND)));
        let edit = output(EditEvent::commit(GestureId::new(2), Mixed::Mixed, pick("#ff0000")));
        let proxy = crate::panels::color::target_now(&app);
        crate::panels::color::apply_output(&mut app, &proxy, &edit);
        assert_eq!(ids.map(|id| node_fill(&app, id)), [Paint::solid(Color::rgb8(255, 0, 0)), Paint::solid(Color::rgb8(255, 0, 0))]);
    }

    fn point_sampling_panel() -> (crate::tests::panel_harness::Panel, NodeId, NodeId, usize) {
        let mut app = app();
        let target = app.session.active().unwrap().selection.objects[0];
        app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
        app.run("paint.editGradient", json!({"kind": "freeform"})).unwrap();
        app.run("paint.freeform.addPoint", json!({"at": [150, 150], "color": "#0000ff"})).unwrap();
        let index = app.session.selected_freeform_point().unwrap();
        let source = app.run("shape.rectangle", json!({"x": 230, "y": 80, "width": 60, "height": 80})).unwrap()["id"].as_u64().unwrap();
        app.run("paint.setFill", json!({"color": "#00aa5a", "keepModel": true})).unwrap();
        app.run("select.set", json!({"ids": [target.0]})).unwrap();
        app.run("paint.freeform.selectPoint", json!({"index": index})).unwrap();
        let panel = crate::tests::panel_harness::Panel::new(app, |app, ui| {
            app.dialogs().unwrap().with(|host| host.run(ui));
            host::pump(app, ui.ctx());
        });
        (panel, target, NodeId(source), index)
    }

    fn arm_point_sample(panel: &mut crate::tests::panel_harness::Panel, index: usize) {
        open_at(&mut panel.app(), index, opener());
        panel.frame();
        panel.click("Eyedropper: click the art to sample the point's colour");
        assert!(!is_open(&panel.app()));
        assert_eq!(panel.app().session.tool_id(), "eyedropper");
    }

    fn click_sample_source(app: &mut VectorcraftApp) {
        use vectorcraft_tools::{PointerEvent, PointerKind};
        let view = app.view_info();
        for kind in [PointerKind::Down, PointerKind::Up] {
            let requests = app.session.pointer(&PointerEvent::new(kind, 250.0, 115.0), view).unwrap();
            crate::canvas::apply_requests(app, Ok(requests));
        }
    }

    fn node_fill(app: &VectorcraftApp, id: NodeId) -> Paint {
        app.session.active().unwrap().doc.node(id).unwrap().appearance.fill_paint()
    }

    #[test]
    fn freeform_point_eyedropper_preserves_the_sample_model_and_undoes_once() {
        let (mut panel, target, source, index) = point_sampling_panel();
        let initial = node_fill(&panel.app(), target);
        let source_fill = node_fill(&panel.app(), source);
        let color = source_fill.color().unwrap();
        assert!(matches!(color, Color::Rgb { .. }), "the source stores RGB in a CMYK document");
        let points = |app: &VectorcraftApp| app.session.proxy_freeform(false).unwrap().0.points;
        let mut expected = points(&panel.app());
        assert_ne!(expected[index].color, color);

        arm_point_sample(&mut panel, index);
        click_sample_source(&mut panel.app());
        assert_eq!(panel.app().session.tool_id(), "gradient");
        expected[index].color = color;
        assert_eq!(points(&panel.app()), expected, "only the point's color changes");
        assert_eq!(node_fill(&panel.app(), source), source_fill);
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(node_fill(&panel.app(), target), initial);
    }

    #[test]
    fn freeform_point_eyedropper_cancels_and_skips_a_replaced_point() {
        let (mut panel, target, source, index) = point_sampling_panel();
        let initial = node_fill(&panel.app(), target);
        let source_fill = node_fill(&panel.app(), source);

        arm_point_sample(&mut panel, index);
        let escape = egui::Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        let ctx = ctx(&panel.app());
        crate::tests::synthetic::key_frame(&mut panel.app(), &ctx, vec![escape]);
        assert_eq!(panel.app().session.tool_id(), "gradient");
        assert_eq!(node_fill(&panel.app(), target), initial);

        arm_point_sample(&mut panel, index);
        panel.app().run("paint.freeform.deletePoint", json!({"index": index})).unwrap();
        let replacement = panel.app().run("paint.freeform.addPoint", json!({"at": [155, 150], "color": "#ffa000"})).unwrap();
        assert_eq!(replacement["index"].as_u64(), Some(index as u64), "the replacement uses the old index");
        let before_pick = node_fill(&panel.app(), target);
        assert_eq!(panel.app().session.tool_id(), "eyedropper");
        click_sample_source(&mut panel.app());
        assert_eq!(panel.app().session.tool_id(), "gradient");
        assert_eq!(node_fill(&panel.app(), target), before_pick);
        assert_eq!(node_fill(&panel.app(), source), source_fill);
    }

    #[test]
    fn the_popover_closes_when_its_stop_goes_away() {
        let mut app = app();
        open_popover(&mut app);
        app.run("gradient.selectStop", json!({"index": null})).unwrap();
        let ctx = ctx(&app);
        host::pump(&mut app, &ctx);
        assert!(!is_open(&app));
    }

    /// The popover's body over `app`'s selected stop in `mode`, drawn headless; each frame's Color panel output is
    /// applied to the stop as `pump` applies it.
    fn panel_body(app: Rc<RefCell<VectorcraftApp>>, mode: ColorPanelMode) -> Fixture {
        let mut tab = Tab::Color;
        let mut panel = ColorPanelState::default();
        panel.mode = mode;
        app.borrow_mut().ui.color_panel.mode = mode;
        let mut view_size = None;
        let mut fx = Fixture::new(move |ui| {
            let mut app = app.borrow_mut();
            let Some(target) = selected(&app) else { return };
            let feed = feed(&app, &target, None);
            let mut filed = Filed::default();
            body(ui, &feed, &mut tab, &mut panel, &mut filed, &mut view_size);
            for output in &filed.panels {
                let Some(target) = selected(&app).map(|t| t.panel_target(&app)) else { break };
                crate::panels::color::apply_output(&mut app, &target, output);
            }
        });
        fx.room(vec2(320.0, 640.0)).settle();
        fx
    }

    fn stop_cmyk(app: &VectorcraftApp) -> [f32; 4] {
        let Color::Cmyk { c, m, y, k } = stops(app)[1].color else { panic!("a CMYK stop: {:?}", stops(app)[1].color) };
        [c, m, y, k]
    }

    /// A CMYK value typed or set on one row of the popover changes only that channel: the others keep their
    /// exact values instead of being worked out again from the stop's RGB.
    #[test]
    fn a_cmyk_stop_keeps_its_other_channels_when_one_is_typed_or_dragged() {
        let mut app = app();
        app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
        let stops_json = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 0.5, "color": {"c": 10, "m": 20, "y": 30, "k": 5}}, {"offset": 1, "color": "#000000"}]);
        app.run("paint.setFill", json!({"gradient": {"stops": stops_json, "start": [100, 150], "end": [200, 150]}, "keepModel": true})).unwrap();
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let close = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4);
        assert!(close(stop_cmyk(&app), [0.10, 0.20, 0.30, 0.05]), "{:?}", stop_cmyk(&app));
        let app = Rc::new(RefCell::new(app));
        let mut fx = panel_body(app.clone(), ColorPanelMode::CmykSliders);
        let row = |fx: &Fixture, name: &str| {
            fx.by_role(Role::SLIDER).into_iter().find(|t| fx.tree().name_of(t.node) == Some(name)).unwrap_or_else(|| panic!("the {name} slider"))
        };
        // Typed: the Cyan field gets 40.
        let field = fx.by_role(Role::SPIN_BUTTON).into_iter().find(|t| fx.tree().name_of(t.node) == Some("Cyan")).expect("the Cyan field");
        fx.click(&field).key(Key::A, Modifiers::COMMAND).type_text("40").key(Key::Enter, Modifiers::NONE).settle();
        let typed = stop_cmyk(&app.borrow());
        assert!(close(typed, [0.40, 0.20, 0.30, 0.05]), "typed Cyan: {typed:?}");
        // Set as a screen reader sets it: the Magenta slider goes to 60.
        let magenta = row(&fx, "Magenta");
        fx.access(AccessActionKind::SetValue(60.0), &magenta).idle(2);
        let set = stop_cmyk(&app.borrow());
        assert!(close(set, [0.40, 0.60, 0.30, 0.05]), "Magenta set to 60: {set:?}");
        // Dragged with the pointer: the Yellow slider's thumb goes from a tenth to most of the way across.
        let yellow = row(&fx, "Yellow");
        let along = |f: f32| egui::pos2(yellow.rect.left() + f * yellow.rect.width(), yellow.rect.center().y);
        fx.drag_at(along(0.1), along(0.8) - along(0.1)).idle(2);
        let [c, m, y, k] = stop_cmyk(&app.borrow());
        assert!(close([c, m, k, 0.0], [0.40, 0.60, 0.05, 0.0]), "dragged Yellow kept the other channels: {:?}", [c, m, y, k]);
        assert!(y > 0.5, "the drag moved Yellow: {y}");
    }

    #[test]
    fn color_picker_button_closes_popover_and_opens_full_picker_for_stop() {
        let mut app = app();
        open_popover(&mut app);
        let ctx = ctx(&app);
        {
            let dialogs = app.dialogs().unwrap();
            dialogs.with(|host| {
                let popover = host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND)).unwrap();
                popover.filed.color_picker = true;
            });
        }
        host::pump(&mut app, &ctx);
        assert!(!is_open(&app), "the popover closes when opening the full Color Picker");
        assert!(super::super::color_picker::open_picker(&app).is_some(), "the full Color Picker opens");
    }

    /// The app while an edit's open preview has moved the selected green stop, stop 1, past its blue neighbor to
    /// index 2 and shows it there.
    fn app_previewing_a_moved_stop() -> VectorcraftApp {
        let mut app = app();
        let stops = json!([
            {"offset": 0, "color": "#ffffff"}, {"offset": 0.5, "color": "#00ff00"}, {"offset": 0.7, "color": "#0000ff"},
            {"offset": 1, "color": "#000000"},
        ]);
        app.run("paint.editGradient", json!({"stops": stops})).unwrap();
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        app.begin_interaction("Gradient").unwrap();
        preview_the_moved_stop(&mut app);
        app
    }

    /// Previews the green stop past its blue neighbor in the open interaction and shows it at index 2.
    fn preview_the_moved_stop(app: &mut VectorcraftApp) {
        let stops = json!([
            {"offset": 0, "color": "#ffffff"}, {"offset": 0.7, "color": "#0000ff"}, {"offset": 0.8, "color": "#00ff00"},
            {"offset": 1, "color": "#000000"},
        ]);
        app.session.preview("paint.editGradient", &json!({"stroke": false, "stops": stops})).unwrap();
        assert!(app.session.preview_stop(Some(2)));
        assert_eq!((app.session.selected_stop(), app.session.shown_stop()), (Some(1), Some(2)), "the preview shows the moved stop");
    }

    /// Each stop of the active gradient as its color, opacity and location in percent.
    fn listed(app: &VectorcraftApp) -> Vec<(String, f32, f32)> {
        let Paint::Gradient(g) = active_paint(app) else { panic!("a gradient fill") };
        g.gradient.stops.iter().map(|s| (s.color.to_hex(), s.opacity, (s.offset * 100.0).round())).collect()
    }

    fn listed_as(stops: [(&str, f32, f32); 4]) -> Vec<(String, f32, f32)> {
        stops.map(|(color, opacity, location)| (color.to_owned(), opacity, location)).to_vec()
    }

    /// Files `picked`, chosen in the popover's Color view over `before`, and applies it.
    fn pick_color(app: &mut VectorcraftApp, before: &str, picked: &str) {
        let ctx = ctx(app);
        let color = |hex| PickedColor::rgb(Srgba::from_hex(hex).unwrap());
        let (before, picked) = (color(before), color(picked));
        ctx.run_ui(Default::default(), |ui| {
            let mut state = ColorPanelState::default();
            let mut output = ColorPanel::new(Bind::bound(&mut state), [before.color; 2]).show(ui);
            output.edits.push((PanelTarget::Foreground, EditEvent::commit(GestureId::new(1), Mixed::Same(before), picked)));
            app.dialogs().unwrap().with(|host| {
                host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND)).unwrap().filed.panels = vec![output];
            });
        })
        .textures_delta
        .clear();
        host::pump(app, &ctx);
    }

    /// Opened on the stop a preview shows past its neighbor, the popover keeps the preview as an undo step of its own
    /// and edits that stop, staying open on it.
    #[test]
    fn the_popover_edits_the_stop_a_preview_moved_past_its_neighbor() {
        let mut app = app_previewing_a_moved_stop();
        let ctx = ctx(&app);
        let undo = app.session.active().unwrap().history.undo.len();
        open_at(&mut app, 2, opener());
        assert!(is_open(&app));
        assert_eq!((app.session.selected_stop(), app.session.shown_stop()), (Some(2), Some(2)), "the moved stop is the selected one");
        assert!(!app.session.in_interaction(), "opening the popover ends the preview");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1, "the preview is one undo step");

        file_fields(&app, PopoverFields { opacity: Some(25.0), ..Default::default() });
        host::pump(&mut app, &ctx);
        let faded = [("#ffffff", 1.0, 0.0), ("#0000ff", 1.0, 70.0), ("#00ff00", 0.25, 80.0), ("#000000", 1.0, 100.0)];
        assert_eq!(listed(&app), listed_as(faded), "the moved green stop takes the opacity");
        assert!(is_open(&app), "the popover stays on the stop it edited");

        pick_color(&mut app, "#00ff00", "#ff0000");
        let red = [("#ffffff", 1.0, 0.0), ("#0000ff", 1.0, 70.0), ("#ff0000", 0.25, 80.0), ("#000000", 1.0, 100.0)];
        assert_eq!(listed(&app), listed_as(red), "the moved stop takes the color");
        assert_eq!(app.session.selected_stop(), Some(2));
        assert!(is_open(&app));

        file_fields(&app, PopoverFields { location: Some(60.0), ..Default::default() });
        host::pump(&mut app, &ctx);
        let back = [("#ffffff", 1.0, 0.0), ("#ff0000", 0.25, 60.0), ("#0000ff", 1.0, 70.0), ("#000000", 1.0, 100.0)];
        assert_eq!(listed(&app), listed_as(back), "the moved stop goes back past its neighbor");
        assert_eq!(app.session.selected_stop(), Some(1));
        assert!(is_open(&app));
    }

    /// The Gradient panel's Color chip opens the popover on the stop a preview moved, and an edit there keeps the move.
    #[test]
    fn the_panel_color_chip_keeps_the_move_a_preview_shows() {
        let mut panel = gradient_panel(app_previewing_a_moved_stop());
        panel.click("Edit the stop");
        assert!(is_open(&panel.app()));
        file_fields(&panel.app(), PopoverFields { opacity: Some(25.0), ..Default::default() });
        panel.frame();
        let faded = [("#ffffff", 1.0, 0.0), ("#0000ff", 1.0, 70.0), ("#00ff00", 0.25, 80.0), ("#000000", 1.0, 100.0)];
        assert_eq!(listed(&panel.app()), listed_as(faded), "the moved green stop takes the opacity");
    }

    /// Opened on another stop than the shown one, the popover selects it, so the panels show the stop it edits. Its
    /// edit keeps what the preview moved.
    #[test]
    fn opening_the_popover_on_another_stop_than_the_shown_one_selects_it() {
        let mut app = app_previewing_a_moved_stop();
        open_at(&mut app, 1, opener());
        assert!(is_open(&app));
        assert_eq!((app.session.selected_stop(), app.session.shown_stop()), (Some(1), Some(1)), "the panels show the popover's stop");
        let ctx = ctx(&app);
        file_fields(&app, PopoverFields { opacity: Some(25.0), ..Default::default() });
        host::pump(&mut app, &ctx);
        let faded = [("#ffffff", 1.0, 0.0), ("#0000ff", 0.25, 70.0), ("#00ff00", 1.0, 80.0), ("#000000", 1.0, 100.0)];
        assert_eq!(listed(&app), listed_as(faded), "the blue stop takes the opacity and the green stop stays moved");
        assert_eq!(app.session.selected_stop(), Some(1));
    }

    /// Asked for a stop past the gradient's last one, the popover stays closed and the open preview goes on.
    #[test]
    fn the_popover_stays_closed_for_a_stop_the_gradient_does_not_have() {
        let mut app = app_previewing_a_moved_stop();
        let undo = app.session.active().unwrap().history.undo.len();
        open_at(&mut app, 4, opener());
        assert!(!is_open(&app));
        assert!(app.session.in_interaction(), "the preview stays open");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo, "nothing is kept as an undo step");
        assert_eq!((app.session.selected_stop(), app.session.shown_stop()), (Some(1), Some(2)), "the preview still shows the moved stop");
    }

    /// Opening the popover does not end a preview that a tool drag has joined: the drag keeps it, and the popover opens
    /// on the stop it shows. An edit there goes to that stop, and keeps the preview's move and itself as one undo step.
    #[test]
    fn opening_the_popover_leaves_a_preview_a_tool_drag_joined_open() {
        use vectorcraft_engine::ViewInfo;
        use vectorcraft_engine::tools::{PointerEvent, PointerKind};

        let mut app = app_previewing_a_moved_stop();
        let view = ViewInfo::default();
        app.session.select_tool("selection", view).unwrap();
        app.session.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 120.0), view).unwrap();
        app.session.pointer(&PointerEvent::new(PointerKind::Drag, 165.0, 125.0), view).unwrap();
        preview_the_moved_stop(&mut app);
        assert!(app.session.interaction_joined_by_tool(), "the tool drag joins the preview");
        let undo = app.session.active().unwrap().history.undo.len();
        open_at(&mut app, 2, opener());
        assert!(is_open(&app));
        assert!(app.session.interaction_joined_by_tool(), "the drag's preview stays open");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo, "opening the popover adds no undo step");
        assert_eq!((app.session.selected_stop(), app.session.shown_stop()), (Some(2), Some(2)), "the shown stop is the selected one");

        let ctx = ctx(&app);
        file_fields(&app, PopoverFields { opacity: Some(25.0), ..Default::default() });
        host::pump(&mut app, &ctx);
        let faded = [("#ffffff", 1.0, 0.0), ("#0000ff", 1.0, 70.0), ("#00ff00", 0.25, 80.0), ("#000000", 1.0, 100.0)];
        assert_eq!(listed(&app), listed_as(faded), "the moved green stop takes the opacity");
        assert!(!app.session.in_interaction(), "the edit ends the preview, whose next change would replace it");
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1, "the move and the edit are one undo step");
    }

    /// The Color Picker opened from the popover starts at the color of the stop a preview moved, and its OK recolors
    /// that stop.
    #[test]
    fn the_popover_color_picker_recolors_the_stop_a_preview_moved() {
        let mut app = app_previewing_a_moved_stop();
        let ctx = ctx(&app);
        open_at(&mut app, 2, opener());
        app.dialogs().unwrap().with(|host| {
            host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND)).unwrap().filed.color_picker = true;
        });
        host::pump(&mut app, &ctx);
        let id = super::super::color_picker::open_picker(&app).expect("the Color Picker opens");
        let fields = app.dialogs().unwrap().with(|host| host.get_by_id::<ColorPickerDialog>(id).and_then(StackDialog::json_fields));
        let green = Srgba::from(c32(&Color::rgb8(0, 255, 0))).to_hex();
        assert_eq!(fields.expect("the Color Picker's fields")["color"], green, "it starts at the moved stop's color");
        app.dialogs().unwrap().with(|host| host.set_json_field(&ctx, id, "color", json!("#ff0000"))).unwrap();
        app.dialogs().unwrap().with(|host| host.confirm_by_id(&ctx, id));
        host::pump(&mut app, &ctx);
        let red = [("#ffffff", 1.0, 0.0), ("#0000ff", 1.0, 70.0), ("#ff0000", 1.0, 80.0), ("#000000", 1.0, 100.0)];
        assert_eq!(listed(&app), listed_as(red), "OK recolors the moved stop");
    }

    /// The Gradient panel with the dialog host over `app`, drawn and pumped each frame as the window does.
    fn gradient_panel(app: VectorcraftApp) -> crate::tests::panel_harness::Panel {
        crate::tests::panel_harness::Panel::new(app, |app, ui| {
            crate::panels::gradient::show(app, ui);
            app.dialogs().unwrap().with(|host| host.run(ui));
            host::pump(app, ui.ctx());
        })
    }

    /// Opened from the Color chip while a drag on the panel's slider holds the stop, the popover keeps that stop when
    /// the drag ends past the stop's neighbor.
    #[test]
    fn the_popover_keeps_its_stop_when_a_held_slider_drag_ends_past_the_neighbor() {
        let mut app = app();
        let start = json!([
            {"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#00ff00"}, {"offset": 0.6, "color": "#0000ff"},
            {"offset": 1, "color": "#000000"},
        ]);
        app.run("paint.editGradient", json!({"stops": start})).unwrap();
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let mut panel = gradient_panel(app);
        panel.frame();
        let from = panel.rect("Color stop 2 of 4").center();
        let span = panel.rect("Color stop 3 of 4").center().x - from.x;
        panel.drag_hold_between(from, from + vec2(span * 0.5, 0.0));
        assert!(panel.app().session.in_interaction(), "the drag previews the stop short of its neighbor");
        panel.access_role("Edit the stop", craft::ui::contract::Role::COLOR_WELL, AccessActionKind::Click);
        assert!(is_open(&panel.app()), "the chip opens the popover during the drag");
        let kept = stops(&panel.app());

        panel.frame_with(vec![egui::Event::PointerMoved(from + vec2(span * 1.5, 0.0))]);
        assert!(panel.app().ui.gradient_panel.ramp.is_some(), "the drag is still held");
        panel.release();
        assert!(panel.app().ui.gradient_panel.ramp.is_none(), "the drag has ended");
        assert_eq!(stops(&panel.app()), kept, "the ended drag moves no stop");
        assert_eq!(panel.app().session.selected_stop(), Some(1), "the popover's stop stays selected");
        assert!(is_open(&panel.app()), "the popover stays open");
    }

    /// Opened on the neighbor a held slider drag has passed, the popover keeps that stop when the drag ends.
    #[test]
    fn the_popover_keeps_the_neighbor_selected_when_a_held_slider_drag_ends() {
        let mut app = app();
        let start = json!([
            {"offset": 0, "color": "#ffffff"}, {"offset": 0.4, "color": "#00ff00"}, {"offset": 0.6, "color": "#0000ff"},
            {"offset": 1, "color": "#000000"},
        ]);
        app.run("paint.editGradient", json!({"stops": start})).unwrap();
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let mut panel = gradient_panel(app);
        panel.frame();
        let from = panel.rect("Color stop 2 of 4").center();
        let span = panel.rect("Color stop 3 of 4").center().x - from.x;
        panel.drag_hold_between(from, from + vec2(span * 1.5, 0.0));
        assert_eq!(panel.app().session.shown_stop(), Some(2), "the preview moved the stop past its neighbor");
        let kept = stops(&panel.app());

        open_at(&mut panel.app(), 1, opener());
        panel.frame();
        panel.release();
        assert!(is_open(&panel.app()), "the popover stays open on the neighbor");
        assert_eq!(panel.app().session.selected_stop(), Some(1));
        assert_eq!(stops(&panel.app()), kept, "the previewed stops are kept");
    }

    /// Opened on a stop while a drag on a midpoint diamond is held, the popover keeps the preview and ends the drag's
    /// changes. Pressing the diamond selected it in place of the stop, and the popover's stop is selected again.
    #[test]
    fn the_popover_keeps_the_midpoint_preview_when_a_held_diamond_drag_ends() {
        let mut panel = gradient_panel(app());
        panel.frame();
        let from = panel.rect("Midpoint 1").center();
        let span = panel.rect("Color stop 2 of 3").center().x - panel.rect("Color stop 1 of 3").center().x;
        let before = stops(&panel.app());
        panel.drag_hold_between(from, from + vec2(span * 0.15, 0.0));
        assert_eq!(panel.app().session.selected_stop(), None, "pressing the diamond clears the selected stop");
        assert_eq!(panel.app().session.selected_gradient_midpoint(), Some(0), "pressing the diamond selects it");
        assert!(panel.app().session.in_interaction(), "the midpoint preview is open");
        let Paint::Gradient(shown) = active_paint(&panel.app()) else { panic!("a gradient is shown") };
        let kept = shown.gradient.stops.clone();
        assert_ne!(kept[0].midpoint, before[0].midpoint, "the drag moved the diamond");

        // The panel shows no Color chip while a diamond is selected, so the popover opens on the stop directly.
        open_at(&mut panel.app(), 1, opener());
        panel.frame();
        assert!(is_open(&panel.app()), "the popover opens during the drag");
        assert!(!panel.app().session.in_interaction(), "opening ends the midpoint preview");
        assert_eq!(stops(&panel.app()), kept, "opening keeps the midpoint preview");
        panel.frame_with(vec![egui::Event::PointerMoved(from + vec2(span * 0.3, 0.0))]);
        panel.release();
        assert!(is_open(&panel.app()), "the popover stays open");
        assert_eq!(panel.app().session.selected_stop(), Some(1), "the ended drag leaves the popover's stop selected");
        assert_eq!(panel.app().session.selected_gradient_midpoint(), None, "the ended drag does not select its diamond again");
        assert_eq!(stops(&panel.app()), kept, "the ended drag leaves the stops and midpoints as shown at opening");
    }

    /// Double-clicking a stop on the panel's slider opens the popover, and it stays open: the press that opens it
    /// lands on the stop, outside the popover. A drag in its color control then recolors the black stop of a CMYK
    /// document in one undo step.
    #[test]
    fn a_stop_double_clicked_on_the_panel_slider_keeps_its_popover_and_takes_a_color_drag() {
        let mut app = app();
        app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
        let mut panel = gradient_panel(app);
        panel.double_click("Color stop 3 of 3");
        panel.frame();
        assert!(is_open(&panel.app()), "the popover opened by the double click stays open");
        assert_eq!(panel.app().session.selected_stop(), Some(2));
        // The slider's own color popover would show its picker's HSB model menu; the stop popover shows CMYK Sliders.
        assert!(panel.painted("HSB").is_empty(), "the slider's own color popover does not show beside the stop popover");
        let undo = panel.app().session.active().unwrap().history.undo.len();
        let black = panel.rect_role("Black", craft::ui::contract::Role::SLIDER);
        let along = |f: f32| egui::pos2(black.left() + f * black.width(), black.center().y);
        panel.drag_between(along(0.95), along(0.05), Modifiers::NONE);
        panel.frame();
        assert!(is_open(&panel.app()), "the drag keeps the popover open");
        let color = stops(&panel.app())[2].color;
        let Color::Cmyk { k, .. } = color else { panic!("the stop keeps its CMYK model: {color:?}") };
        assert!(k < 0.5, "the drag lightened the black stop: {color:?}");
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1, "the drag is one undo step");
    }

    /// The fill of each object in the selection.
    fn fills(app: &VectorcraftApp) -> Vec<Paint> {
        let st = app.session.active().unwrap();
        st.selection.objects.iter().map(|id| st.doc.node(*id).unwrap().appearance.paint_at(None, true).unwrap().clone()).collect()
    }

    /// Drags the popover's Black slider most of the way down, lightening the color it edits.
    fn drag_black(panel: &mut crate::tests::panel_harness::Panel) {
        drag_black_between(panel, 0.95, 0.05);
    }

    /// Drags the popover's Black slider most of the way up, darkening the color it edits.
    fn drag_black_up(panel: &mut crate::tests::panel_harness::Panel) {
        drag_black_between(panel, 0.05, 0.95);
    }

    fn drag_black_between(panel: &mut crate::tests::panel_harness::Panel, from: f32, to: f32) {
        let black = panel.part_rect_role("Black", craft::ui::contract::Role::SLIDER, craft::behavior::PartKey::new("groove")).unwrap();
        let along = |f: f32| egui::pos2(black.left() + f * black.width(), black.center().y);
        panel.drag_between(along(from), along(to), Modifiers::NONE);
        panel.frame();
    }

    fn distinct_gradients() -> VectorcraftApp {
        let mut app = app();
        app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
        app.run("swatch.new", json!({"name": "Ink", "color": "#003399", "spot": true})).unwrap();
        let first = app.session.active().unwrap().selection.objects[0];
        app.run(
            "paint.editGradient",
            json!({"stops": [
                {"offset": 0, "swatch": "Ink", "tint": 35, "opacity": 0.4, "midpoint": 0.3, "plates": [0.1, 0.2, 0.3, 0.4]},
                {"offset": 0.3, "color": "#ff0000", "opacity": 0.6, "midpoint": 0.7},
                {"offset": 1, "color": "#00ff00", "opacity": 0.8}
            ]}),
        )
        .unwrap();
        let second = app.run("shape.rectangle", json!({"x": 220, "y": 100, "width": 60, "height": 100})).unwrap()["id"].clone();
        app.run(
            "paint.setFill",
            json!({"gradient": {"kind": "radial", "stops": [
                {"offset": 0, "color": "#ffff00", "opacity": 0.7, "midpoint": 0.6},
                {"offset": 0.7, "color": "#0000ff", "opacity": 0.2, "midpoint": 0.4},
                {"offset": 1, "swatch": "Ink", "tint": 75, "opacity": 0.3}
            ]}}),
        )
        .unwrap();
        app.run("select.set", json!({"ids": [first.0, second]})).unwrap();
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        app
    }

    fn assert_only_stop_colors_changed(before: &[Paint], after: &[Paint]) {
        for (before, after) in before.iter().zip(after) {
            let (Paint::Gradient(was), Paint::Gradient(now)) = (before, after) else { panic!("expected gradients") };
            assert_ne!(was.gradient.stops[1].color, now.gradient.stops[1].color);
            let mut expected = was.clone();
            expected.gradient.stops[1].set_color(now.gradient.stops[1].color, None);
            expected.swatch = None;
            assert_eq!(now, &expected, "each gradient keeps every unrelated field");
        }
    }

    #[test]
    fn mixed_stop_drag_preserves_each_gradient_and_undo() {
        let app = distinct_gradients();
        let before = fills(&app);
        let mut panel = gradient_panel(app);
        panel.double_click("Color stop 2 of 3");
        panel.frame();
        assert!(is_open(&panel.app()), "the stop's popover opened");
        assert_eq!(panel.app().session.selected_stop(), Some(1));
        let undo = panel.app().session.active().unwrap().history.undo.len();
        let black = panel.rect_role("Black", craft::ui::contract::Role::SLIDER);
        let along = |f: f32| egui::pos2(black.left() + f * black.width(), black.center().y);
        panel.drag_between(along(0.05), along(0.95), Modifiers::NONE);
        panel.frame();
        assert_only_stop_colors_changed(&before, &fills(&panel.app()));
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1);
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(fills(&panel.app()), before);
    }

    #[test]
    fn mixed_stop_swatch_preserves_each_gradient_and_undo() {
        let mut app = distinct_gradients();
        let before = fills(&app);
        let ink = app.session.active().unwrap().doc.global_color("Ink").unwrap();
        let undo = app.session.active().unwrap().history.undo.len();
        let target = selected(&app).unwrap();
        pick_swatch(&mut app, &target, "Ink", Color::BLACK).unwrap();
        for (was, now) in before.iter().zip(fills(&app)) {
            let (Paint::Gradient(was), Paint::Gradient(now)) = (was, now) else { panic!("expected gradients") };
            let mut expected = was.clone();
            expected.gradient.stops[1].set_color(ink, Some(("Ink".into(), 1.0)));
            assert_eq!(now.gradient.stops[1].swatch.as_deref(), Some("Ink"));
            assert_eq!(now.gradient.stops[1].offset, was.gradient.stops[1].offset);
            assert_eq!(now.gradient.stops[1].opacity, was.gradient.stops[1].opacity);
            assert_eq!(now, expected);
        }
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(fills(&app), before);
    }

    #[test]
    fn mixed_stop_fields_preserve_each_gradient_and_undo() {
        let mut app = distinct_gradients();
        let before = fills(&app);
        let undo = app.session.active().unwrap().history.undo.len();
        let target = selected(&app).unwrap();
        apply(&mut app, &target, &PopoverFields { opacity: Some(25.0), location: Some(80.0), ..Default::default() });
        for (was, now) in before.iter().zip(fills(&app)) {
            let Paint::Gradient(mut expected) = was.clone() else { panic!("the fixture must contain a gradient") };
            expected.gradient.stops[1].opacity = 0.25;
            expected.gradient.stops[1].offset = 0.8;
            expected.swatch = None;
            assert_eq!(now, Paint::Gradient(expected));
        }
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(fills(&app), before);
    }

    #[test]
    fn review_11354_move_keeps_the_popover_only_for_aligned_stop_indices() {
        for (second_neighbor, aligned) in [(0.75, true), (0.95, false)] {
            let mut app = distinct_gradients();
            let ids = app.session.active().unwrap().selection.objects.clone();
            for (id, offset, neighbor) in [(ids[0], 0.3, 0.4), (ids[1], 0.7, second_neighbor)] {
                app.run(
                    "paint.editGradient",
                    json!({"id": id.0, "stops": [
                        {"offset": 0, "color": "#ffffff"},
                        {"offset": offset, "color": "#ff0000"},
                        {"offset": neighbor, "color": "#0000ff"},
                        {"offset": 1, "color": "#000000"}
                    ]}),
                )
                .unwrap();
            }
            app.run("gradient.selectStop", json!({"index": 1})).unwrap();
            open_popover(&mut app);
            let before = fills(&app);
            let undo = app.session.active().unwrap().history.undo.len();
            let context = ctx(&app);
            file_fields(&app, PopoverFields { location: Some(80.0), ..Default::default() });
            host::pump(&mut app, &context);
            let moved = fills(&app);
            for (i, index) in [2, if aligned { 2 } else { 1 }].into_iter().enumerate() {
                let (Paint::Gradient(was), Paint::Gradient(now)) = (&before[i], &moved[i]) else { panic!("expected gradients") };
                assert_eq!(now.gradient.stops[index].offset, 0.8);
                assert_eq!(now.gradient.stops[index].color, was.gradient.stops[1].color);
            }
            assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
            file_fields(&app, PopoverFields { opacity: Some(25.0), ..Default::default() });
            host::pump(&mut app, &context);
            if aligned {
                for paint in fills(&app) {
                    let Paint::Gradient(g) = paint else { panic!("expected gradient") };
                    assert_eq!(g.gradient.stops[2].opacity, 0.25);
                    assert_eq!(g.gradient.stops[1].opacity, 1.0);
                }
                assert_eq!(app.session.selected_stop(), Some(2));
                assert!(is_open(&app));
                app.run("edit.undo", json!({})).unwrap();
                assert_eq!(fills(&app), moved);
            } else {
                assert_eq!(fills(&app), moved, "a later popover edit must leave the unrelated stop untouched");
                assert_eq!(app.session.selected_stop(), None);
                assert!(!is_open(&app));
            }
            app.run("edit.undo", json!({})).unwrap();
            assert_eq!(fills(&app), before);
            assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        }
    }

    #[test]
    fn moving_a_stop_does_not_retarget_a_gradient_that_lacked_it() {
        for (location, keep_open) in [(10.0, false), (45.0, true)] {
            let mut app = distinct_gradients();
            let ids = app.session.active().unwrap().selection.objects.clone();
            app.run(
                "paint.editGradient",
                json!({"id": ids[0].0, "stops": [
                    {"offset": 0, "color": "#ffffff"},
                    {"offset": 0.3, "color": "#ff0000"},
                    {"offset": 0.6, "color": "#00ff00"},
                    {"offset": 1, "color": "#0000ff"}
                ]}),
            )
            .unwrap();
            app.run("paint.editGradient", json!({"id": ids[1].0, "stops": [{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]}))
                .unwrap();
            open_at(&mut app, 3, opener());
            assert!(is_open(&app));
            assert_eq!(app.session.selected_stop(), Some(3));
            let before = fills(&app);
            let undo = app.session.active().unwrap().history.undo.len();
            let ctx = ctx(&app);
            file_fields(&app, PopoverFields { location: Some(location), ..Default::default() });
            host::pump(&mut app, &ctx);
            let moved = fills(&app);
            assert_eq!(moved[1], before[1]);
            let Paint::Gradient(long) = &moved[0] else { panic!("expected a gradient") };
            let index = if keep_open { 2 } else { 1 };
            assert_eq!(long.gradient.stops[index].offset, (location / 100.0) as f32);
            assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);

            file_fields(&app, PopoverFields { opacity: Some(25.0), ..Default::default() });
            host::pump(&mut app, &ctx);
            assert_eq!(fills(&app)[1], before[1], "the later edit must leave the skipped gradient untouched");
            assert_eq!(is_open(&app), keep_open);
            assert_eq!(app.session.selected_stop(), keep_open.then_some(index));
            if keep_open {
                let Paint::Gradient(long) = &fills(&app)[0] else { panic!("expected a gradient") };
                assert_eq!(long.gradient.stops[index].opacity, 0.25);
                app.run("edit.undo", json!({})).unwrap();
                assert_eq!(fills(&app), moved);
            } else {
                assert_eq!(fills(&app), moved);
            }
            app.run("edit.undo", json!({})).unwrap();
            assert_eq!(fills(&app), before);
            assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        }
    }

    #[test]
    fn review_11354_stop_popover_skips_a_secondary_freeform_gradient() {
        let mut app = distinct_gradients();
        let id = app.session.active().unwrap().selection.objects[1];
        app.run("paint.editGradient", json!({"id": id.0, "kind": "freeform"})).unwrap();
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        open_popover(&mut app);
        let before = fills(&app);
        let undo = app.session.active().unwrap().history.undo.len();
        let direct = app.run("paint.editGradient", json!({"id": id.0, "stop": {"index": 1, "opacity": 0.25}}));
        assert!(direct.unwrap_err().contains("freeform points on art require paint.freeform.setPoint"));
        app.dialogs().unwrap().with(|host| {
            host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND)).unwrap().filed.fields.opacity = Some(25.0);
        });
        let context = ctx(&app);
        host::pump(&mut app, &context);
        let after = fills(&app);
        let Paint::Gradient(mut expected) = before[0].clone() else { panic!("expected gradient") };
        expected.gradient.stops[1].opacity = 0.25;
        assert_eq!(after[0], Paint::Gradient(expected), "the linear stop edit must succeed");
        assert_eq!(after[1], before[1]);
        assert!(is_open(&app));
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1);
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(fills(&app), before);
    }

    #[test]
    fn a_color_mode_edits_nothing_when_one_gradient_lacks_the_selected_point() {
        let mut app = distinct_gradients();
        app.run("paint.editGradient", json!({"kind": "freeform"})).unwrap();
        let ids = app.session.active().unwrap().selection.objects.clone();
        let point = app.run("paint.freeform.addPoint", json!({"id": ids[0].0, "at": [130, 130], "color": "#ff0000"})).unwrap()["index"]
            .as_u64()
            .unwrap() as usize;
        let Paint::Gradient(second) = &fills(&app)[1] else { panic!("expected gradient") };
        for index in (point..shown_points(second).points.len()).rev() {
            app.run("paint.freeform.deletePoint", json!({"id": ids[1].0, "index": index})).unwrap();
        }
        app.run("paint.freeform.selectPoint", json!({"index": point})).unwrap();
        open_at(&mut app, point, opener());
        assert!(is_open(&app));
        let before = fills(&app);
        let undo = app.session.active().unwrap().history.undo.len();
        let command = mode_command(ColorPanelMode::GrayscaleSlider);
        app.run(&command.id, command.params).unwrap();
        let context = ctx(&app);
        host::pump(&mut app, &context);
        assert_eq!(fills(&app), before);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert_eq!(app.ui.color_panel.mode, ColorPanelMode::GrayscaleSlider);
        assert!(is_open(&app));
    }

    #[test]
    fn the_rendered_stop_mode_menu_shows_the_popovers_stop_and_edits_nothing() {
        let mut app = distinct_gradients();
        let before = fills(&app);
        let undo = app.session.active().unwrap().history.undo.len();
        let bare = CommandRef::from(ColorPanelMode::GrayscaleSlider.command());
        app.run(&bare.id, json!({})).unwrap();
        assert_eq!(fills(&app), before, "the real Color panel keeps its mixed-proxy semantics");
        let mut panel = gradient_panel(app);
        panel.room(egui::vec2(1280.0, 1100.0));
        open_popover(&mut panel.app());
        panel.click("CMYK Sliders");
        panel.click("Grayscale Slider");
        let mut app = panel.app();
        let context = ctx(&app);
        host::pump(&mut app, &context);
        assert_eq!(fills(&app), before);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        assert!(is_open(&app));
        assert_eq!(app.ui.color_panel.mode, ColorPanelMode::GrayscaleSlider);
        let target = selected(&app).unwrap();
        assert!(matches!(feed(&app, &target, None).shown, ColorPanelShown::Mode(ColorPanelMode::GrayscaleSlider)));
        app.dialogs().unwrap().with(|host| host.cancel_by_id(&context, dialog_id(KIND)));
        host::pump(&mut app, &context);
        let mode = app.ui.color_panel.mode;
        let stale = mode_command(ColorPanelMode::RgbSliders);
        assert!(app.run(&stale.id, stale.params).is_err());
        assert_eq!(app.ui.color_panel.mode, mode);
        assert_eq!(fills(&app), before);
        open_popover(&mut app);
        let command = mode_command(ColorPanelMode::GrayscaleSlider);
        app.run(&command.id, command.params).unwrap();
        app.run("paint.editGradient", json!({"angle": 45})).unwrap();
        let replacement = fills(&app);
        let undo = app.session.active().unwrap().history.undo.len();
        host::pump(&mut app, &context);
        assert!(!is_open(&app), "the mode command does not own a later gradient edit");
        assert_eq!(fills(&app), replacement);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    }

    /// After a mode pick, a slider edit sets the stop from the values the popover showed, in the picked model.
    #[test]
    fn a_slider_edit_after_a_mode_pick_starts_from_the_shown_values() {
        let mut panel = gradient_panel(app());
        open_popover(&mut panel.app());
        panel.frame();
        let before = stops(&panel.app());
        let command = mode_command(ColorPanelMode::CmykSliders);
        panel.app().run(&command.id, command.params).unwrap();
        panel.frame();
        assert_eq!(stops(&panel.app()), before, "the pick edits nothing");
        let target = selected(&panel.app()).unwrap();
        let inks = feed(&panel.app(), &target, None).values;
        assert_eq!(inks.model, "cmyk");
        // The frame above gave the popover the picked mode after it had drawn. This one draws it.
        panel.frame();
        assert!(!panel.painted("CMYK Sliders").is_empty(), "the popover shows the picked mode");
        assert!(panel.painted("RGB Sliders").is_empty(), "the popover no longer shows the mode before the pick");
        drag_black_up(&mut panel);
        let Color::Cmyk { c, m, y, k } = stops(&panel.app())[1].color else { panic!("the edit stores inks") };
        assert!(k > inks.values[3] / 100.0, "the dragged ink changed");
        for (now, shown) in [c, m, y].into_iter().zip(inks.values) {
            assert!((now - shown / 100.0).abs() < 1e-4, "the other inks keep the values shown");
        }
    }

    #[test]
    fn mixed_stop_mode_command_preserves_each_freeform_gradient_and_undo() {
        let mut app = distinct_gradients();
        app.run("paint.editGradient", json!({"kind": "freeform"})).unwrap();
        let ids = app.session.active().unwrap().selection.objects.clone();
        app.run("select.set", json!({"ids": [ids[0].0]})).unwrap();
        app.run("paint.freeform.setPoint", json!({"index": 0, "color": color_json(&Color::gray(0.5)), "keepModel": true})).unwrap();
        let mut preset = crate::panels::swatch_paint_params(&fills(&app)[0]);
        preset["name"] = json!("Point preset");
        app.run("swatch.new", preset).unwrap();
        app.run("paint.setFill", json!({"swatch": "Point preset"})).unwrap();
        app.run("select.set", json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
        app.run("paint.freeform.selectPoint", json!({"index": 0})).unwrap();
        let before = fills(&app);
        let Paint::Gradient(first) = &before[0] else { panic!("the fixture must contain a gradient") };
        assert_eq!(first.swatch.as_deref(), Some("Point preset"));
        assert!(matches!(shown_points(first).points[0].color, Color::Gray { .. }));
        open_at(&mut app, 0, opener());
        assert!(is_open(&app));
        let undo = app.session.active().unwrap().history.undo.len();
        let command = mode_command(ColorPanelMode::GrayscaleSlider);
        app.run(&command.id, command.params).unwrap();
        let context = ctx(&app);
        host::pump(&mut app, &context);
        assert_eq!(fills(&app), before, "the gradients keep their points and the swatch link");
        assert!(is_open(&app));
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
    }

    /// With two objects whose freeform gradients differ selected (the proxy shows "?"), a color dragged in the popover
    /// of the selected point recolors that point on each object: both keep their freeform gradients, in one undo step.
    #[test]
    fn a_point_color_on_two_different_freeform_gradients_keeps_both_gradients() {
        let mut app = app();
        app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
        let first = app.session.active().unwrap().selection.objects[0];
        app.run("paint.setFill", json!({"gradient": {"kind": "freeform"}})).unwrap();
        app.run("paint.freeform.addPoint", json!({"at": [150, 150], "color": "#0000ff"})).unwrap();
        let second = app.run("shape.rectangle", json!({"x": 220, "y": 100, "width": 60, "height": 100})).unwrap()["id"].clone();
        app.run("paint.setFill", json!({"gradient": {"kind": "freeform"}})).unwrap();
        app.run("paint.freeform.addPoint", json!({"at": [250, 180], "color": "#ff0000"})).unwrap();
        app.run("select.set", json!({"ids": [first.0, second]})).unwrap();
        app.run("paint.freeform.selectPoint", json!({"index": 0})).unwrap();
        let before = fills(&app);
        assert_ne!(before[0], before[1], "the two gradients differ");
        let point = |paint: &Paint| match paint {
            Paint::Gradient(g) if g.gradient.kind == GradientKind::Freeform => shown_points(g).points[0],
            other => panic!("a freeform gradient, not {other:?}"),
        };
        let mut panel = gradient_panel(app);
        panel.click("Edit the point");
        panel.frame();
        assert!(is_open(&panel.app()), "the point's popover opened");
        let undo = panel.app().session.active().unwrap().history.undo.len();
        drag_black(&mut panel);
        let after = fills(&panel.app());
        for (was, now) in before.iter().zip(&after) {
            let (Paint::Gradient(was_gradient), Paint::Gradient(now_gradient)) = (was, now) else { panic!("the fixture must contain gradients") };
            let mut expected = was_gradient.clone();
            let mut freeform = expected.freeform.clone().unwrap();
            freeform.points[0].color = point(now).color;
            expected.set_freeform(freeform);
            expected.swatch = None;
            assert_eq!(now_gradient, &expected, "each freeform gradient keeps its other points and fields");
            let (was, now) = (point(was), point(now));
            assert_ne!(now.color, was.color, "the point took the dragged color");
            assert_eq!(now.at, was.at, "the point stays where it was");
        }
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo + 1, "the drag is one undo step");
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_eq!(fills(&panel.app()), before);
    }

    /// With two objects whose linear gradients differ selected, a color dragged in the popover of the selected stop
    /// recolors the stop and leaves both objects with linear gradients, not a solid fill.
    #[test]
    fn a_stop_color_on_two_different_gradients_keeps_them_gradients() {
        let mut app = app();
        app.run("file.documentColorMode", json!({"mode": "cmyk"})).unwrap();
        let first = app.session.active().unwrap().selection.objects[0];
        let second = app.run("shape.rectangle", json!({"x": 220, "y": 100, "width": 60, "height": 100})).unwrap()["id"].clone();
        let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 0.5, "color": "#000000"}, {"offset": 1, "color": "#0000ff"}]);
        app.run("paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}})).unwrap();
        app.run("select.set", json!({"ids": [first.0, second]})).unwrap();
        app.run("gradient.selectStop", json!({"index": 1})).unwrap();
        let before = fills(&app);
        assert_ne!(before[0], before[1], "the two gradients differ");
        let mut panel = gradient_panel(app);
        panel.double_click("Color stop 2 of 3");
        panel.frame();
        assert!(is_open(&panel.app()), "the stop's popover opened");
        drag_black(&mut panel);
        for paint in fills(&panel.app()) {
            let Paint::Gradient(g) = paint else { panic!("the object keeps a gradient fill: {paint:?}") };
            assert_eq!(g.gradient.kind, GradientKind::Linear);
            assert_ne!(g.gradient.stops[1].color.to_hex(), "#000000", "the stop took the dragged color");
        }
    }

    /// With two objects whose linear gradients differ selected, a color mode picked in the popover shows the selected
    /// stop in that mode and leaves both gradients as they are.
    #[test]
    fn a_color_mode_on_two_different_gradients_edits_neither() {
        let mut app = app();
        let first = app.session.active().unwrap().selection.objects[0];
        let second = app.run("shape.rectangle", json!({"x": 220, "y": 100, "width": 60, "height": 100})).unwrap()["id"].clone();
        let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 0.5, "color": "#0000ff"}, {"offset": 1, "color": "#000000"}]);
        app.run("paint.setFill", json!({"gradient": {"kind": "linear", "stops": stops}})).unwrap();
        app.run("select.set", json!({"ids": [first.0, second]})).unwrap();
        let before = fills(&app);
        assert_ne!(before[0], before[1], "the two gradients differ");
        open_popover(&mut app);
        let ctx = ctx(&app);
        app.dialogs().unwrap().with(|host| {
            host.get_mut_by_id::<GradientStopPopover>(dialog_id(KIND)).unwrap().filed.mode = Some(ColorPanelMode::GrayscaleSlider);
        });
        host::pump(&mut app, &ctx);
        assert_eq!(fills(&app), before);
        assert_eq!(feed(&app, &selected(&app).unwrap(), None).shown, ColorPanelShown::Mode(ColorPanelMode::GrayscaleSlider));
    }
}
