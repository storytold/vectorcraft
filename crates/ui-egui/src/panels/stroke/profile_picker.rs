//! The Variable Width Profile dropdown (`ProfileSelect`): a combo box whose popup shows the width
//! profile list with built-in labels and captionless user-added thumbnails, rows that drag to a new
//! place below Uniform, a right-click Rename… (in place) and Delete Profile on saved rows, and a
//! footer bar with Add to Profiles…, Delete Profile, and Reset Profiles.

use std::borrow::Cow;
use std::collections::HashSet;

use craft::behavior::nav::{StepResult, ValueAxes, ValueSteps};
use craft::behavior::overlay::MinWidth;
use craft::behavior::{
    CancelReason, ColumnKey, ColumnWidth, DisplayOrder, EditEvent, GesturePhase, HitLevel, HitPriority, IconId, ItemSource, Metrics, NavMove,
    PartKey, Proposal, Selection, Sense, TypeAhead, WheelPhase, wheel_step,
};
use craft::ui::contract::overlay::OverlayFit;
use craft::ui::contract::{
    Access, ActivateOn, Bind, BindMut, CollectionEvent, ColumnSpec, Common, Component, Cx, Edit as _, EditResponse, Focus as _, HoverLead, Input,
    LeadOnOpen, LeadSource, MeasureCx, Numeric, Outcome, Overlay, OverlayUi, Overlays as _, PaintUi, PartsCx, Pointer as _, Popup, PopupHandle,
    Props, ReorderRule, Role, Show as _, ShowCollection as _, ShowContainer as _, WordSetCx as _, request_rename,
};
use craft::ui::layout_components::Stack;
use craft::ui::list::{List, ListRow, RowEvent, ThumbAspect, ThumbSize};
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::pickers::{SelectFace, toggle_on_key};
use craft::ui::primitives::ContentPainterCx;
use craft::ui::runtime::env::{InBar, Label};
use craft::ui::runtime::focus::{FocusMove, KeyUse};
use craft::ui::runtime::memory::Remember as _;
use craft::ui::runtime::overlay::CloseReason;
use craft::ui::sections::{FooterAction, FooterBar};
use craft::ui::style::{ComponentStyle, StyleCx, SurfaceLook};
use egui::{Rect, Response, Vec2};

const PROFILE_COL: ColumnKey = ColumnKey::new("profile");
/// The narrowest the closed control and the open list get, in points: room for a built-in's thumbnail and its
/// longest English label.
const DROPDOWN_MIN_WIDTH: f32 = 132.0;
/// The widest a saved profile's name makes the closed control, in points, however long the name. A built-in's label
/// widens it as far as the label needs, up to a field length.
const CLOSED_MAX_WIDTH: f32 = 145.0;
/// The rows Page Up and Page Down step the closed control by.
const PAGE_ROWS: isize = 12;
/// The size of a saved profile's thumbnail in the open list, in points.
const SAVED_THUMB: Vec2 = Vec2::new(80.0, 20.0);
/// The space left above and below a saved profile's thumbnail inside its row, in points.
const SAVED_THUMB_INSET: f32 = 2.0;
const FACE: PartKey = PartKey::new("face");
const POPUP: &str = "list";
const LIST_SALT: &str = "items";
/// The id of the Uniform row, the list's first.
const UNIFORM_ID: &str = "uniform";
/// The rows above the first one a drag can move or land before: Uniform and the divider under it.
const PINNED_ROWS: usize = 2;

/// Row identity in the profile list, keeping the non-interactive divider distinct from any
/// user-saved profile name (even a literal `"__profile_separator__"`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum ProfileRowKey {
    Profile(String),
    Separator,
}

impl ProfileRowKey {
    fn profile(&self) -> Option<&str> {
        match self {
            ProfileRowKey::Profile(id) => Some(id.as_str()),
            ProfileRowKey::Separator => None,
        }
    }

    /// Every profile row but Uniform's, which stays first, drags to a new place.
    fn is_reorderable(&self) -> bool {
        self.profile().is_some_and(|id| id != UNIFORM_ID)
    }
}

/// One silhouette sample `(t, left_offset, right_offset)` returned by `stroke::silhouette`.
pub(super) type ProfileSample = (f64, f64, f64);

fn profile_thumb_aspect() -> ThumbAspect {
    ThumbAspect::new(14, 5)
}

#[derive(Clone, Debug, PartialEq, ComponentStyle)]
struct ProfileGraphicStyle {
    #[style(metrics)]
    metrics: Metrics,
}

/// Passive width-profile graphic for captionless user-added rows (`Sense::empty()` lets clicks and
/// reorder drags go straight through to the list row).
#[derive(Component, Props)]
#[component(content_painter, sample = ProfileGraphic::sample)]
struct ProfileGraphic {
    #[common]
    common: Common,
    points: Option<Vec<ProfileSample>>,
    paint: ProfilePaint,
    size: Vec2,
}

impl ProfileGraphic {
    fn new(paint: ProfilePaint, points: Option<Vec<ProfileSample>>, size: Vec2) -> Self {
        Self { common: Common::new(), points, paint, size }
    }

    fn sample() -> Self {
        Self::new(|_, _, _| {}, None, SAVED_THUMB)
    }
}

impl Component for ProfileGraphic {
    const ROLE: Role = Role::None;
    const PARTS: bool = false;
    const STOPS: bool = false;
    const OVERLAYS: bool = false;
    type Style = ProfileGraphicStyle;
    type Output = Response;

    fn style(_: &StyleCx<'_>, _: ProfileGraphicStyleKey) -> ProfileGraphicStyle {
        ProfileGraphicStyle { metrics: Metrics::new() }
    }

    fn sense(&self) -> Sense {
        Sense::empty()
    }

    fn measure(&mut self, _: &MeasureCx<'_, Self>) -> Vec2 {
        self.size
    }

    fn paint(&mut self, ui: &mut PaintUi<'_>, cx: &Cx<'_, Self>) {
        let painter = ui.content_painter(cx);
        (self.paint)(&painter, cx.rect.shrink2(Vec2::new(0.0, SAVED_THUMB_INSET)), self.points.as_deref());
    }

    fn finish(self, cx: Cx<'_, Self>) -> Response {
        cx.response.clone()
    }
}

/// One entry in the Variable Width Profile dropdown.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ProfileOption {
    /// Engine preset id (`"uniform"`, `"lens"`, …) or saved profile name.
    pub id: String,
    /// Display label shown in the closed face, and in the dropdown row for built-in profiles.
    pub label: String,
    /// Profile silhouette samples (`None` for Uniform).
    pub points: Option<Vec<ProfileSample>>,
    /// Built-in profiles keep their text captions in the dropdown and cannot be renamed or deleted.
    pub built_in: bool,
}

/// Enable state for the management controls inside the dropdown footer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct ProfileActions {
    pub can_add: bool,
    pub can_delete: bool,
    pub can_reset: bool,
}

/// A management action requested by the dropdown footer, a saved row's menu, a saved row's rename field or a row drag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ProfileAction {
    Add,
    Delete(Option<String>),
    Rename {
        name: String,
        to: String,
    },
    Reset,
    /// Move the profile `name` to place `to` among the rows after Uniform (`stroke.widthProfile.move`).
    Move {
        name: String,
        to: usize,
    },
}

/// Output of [`ProfileSelect`]: the underlying profile pick/preview edit and any management action.
#[derive(Debug)]
pub(super) struct ProfileSelectOutput {
    pub edit: EditResponse<String>,
    pub action: Option<ProfileAction>,
}

impl Outcome for ProfileSelectOutput {
    type Value = String;

    fn response(&self) -> &Response {
        &self.edit.response
    }
}

/// Paint callback shared between the closed face and list rows.
pub(super) type ProfilePaint = fn(&ContentPainterCx, Rect, Option<&[ProfileSample]>);

#[derive(Clone, Debug, PartialEq, ComponentStyle)]
pub(super) struct ProfileSelectStyle {
    #[style(surface)]
    surface: SurfaceLook,
    #[style(metrics)]
    metrics: Metrics,
}

#[derive(Clone, Default)]
struct PickerMemory {
    /// Target key of an open per-row context menu.
    menu: Option<String>,
    /// Pre-typed query buffered on focus while closed.
    type_ahead: TypeAhead,
    /// Pending lead override when opening from closed type-ahead.
    reveal_on_open: Option<String>,
    /// Whether a preview proposal was issued during this open popup session.
    previewed: bool,
    /// Whether a row of the list drew with its rename field open in this pass.
    renaming: bool,
    /// The old and new names of a rename committed in the last pass that had list events: once the rename is applied,
    /// the lead moves to the new name's row.
    renamed: Option<(String, String)>,
}

/// The Profile drop-down: the width profile list, with a footer that adds the stroke's profile, deletes a saved one
/// and resets the list.
#[derive(Component, Props)]
#[component(overlay, sample = ProfileSelect::sample)]
pub(super) struct ProfileSelect {
    #[common]
    common: Common,
    value: Bind<'static, String>,
    entries: Vec<ProfileOption>,
    unlisted_label: Option<String>,
    unlisted_points: Option<Vec<ProfileSample>>,
    paint: ProfilePaint,
    actions: ProfileActions,
    action: Option<ProfileAction>,
}

impl ProfileSelect {
    pub(super) fn new(
        label: impl Into<craft::ui::runtime::env::Label>,
        value: Bind<'static, String>,
        entries: Vec<ProfileOption>,
        paint: ProfilePaint,
        actions: ProfileActions,
    ) -> Self {
        Self { common: Common::new(), value, entries, unlisted_label: None, unlisted_points: None, paint, actions, action: None }.label(label)
    }

    pub(super) fn unlisted(mut self, label: String, points: Option<Vec<ProfileSample>>) -> Self {
        self.unlisted_label = Some(label);
        self.unlisted_points = points;
        self
    }

    fn sample() -> Self {
        Self::new(
            "Profile",
            Bind::given("uniform".to_owned()),
            vec![ProfileOption { id: "uniform".to_owned(), label: "Uniform".to_owned(), points: None, built_in: true }],
            |_, _, _| {},
            ProfileActions::default(),
        )
    }

    fn option(&self, id: &str) -> Option<&ProfileOption> {
        self.entries.iter().find(|e| e.id == id)
    }

    fn display_for(&self, current: Option<&String>) -> (String, Option<Vec<ProfileSample>>, bool) {
        let Some(id) = current else {
            return (tl!("Mixed").to_owned(), None, true);
        };
        if let Some(opt) = self.option(id) {
            return (opt.label.clone(), opt.points.clone(), false);
        }
        if let Some(label) = &self.unlisted_label {
            return (label.clone(), self.unlisted_points.clone(), false);
        }
        (tl!("Mixed").to_owned(), None, true)
    }

    /// The closed control's face for the pick `current`. In a bar (`in_bar`) it shows the profile's picture alone; the
    /// name stays the control's value, and the tooltip `profile_select` gives it names the profile.
    fn face(&self, current: Option<&String>, in_bar: bool) -> SelectFace<'static> {
        let (text, points, placeholder) = self.display_for(current);
        let paint = self.paint;
        let face = SelectFace::new(text).fit(true).thumb(profile_thumb_aspect(), move |cx, rect| paint(cx, rect, points.as_deref())).name(!in_bar);
        if placeholder { face.placeholder() } else { face }
    }

    fn has_separator(&self) -> bool {
        self.entries.len() > 1
    }

    fn step_entry(&self, current: Option<&String>, steps: isize) -> Option<String> {
        if self.entries.is_empty() {
            return None;
        }
        let cur = current.and_then(|id| self.entries.iter().position(|e| &e.id == id));
        let next = match cur {
            Some(at) => (at as isize + steps).clamp(0, (self.entries.len() - 1) as isize) as usize,
            None if steps >= 0 => 0,
            None => self.entries.len() - 1,
        };
        self.entries.get(next).map(|e| e.id.clone())
    }

    fn nav_target(&self, current: Option<&String>, mv: NavMove) -> Option<String> {
        match mv {
            NavMove::Up | NavMove::Back => self.step_entry(current, -1),
            NavMove::Down | NavMove::Forward => self.step_entry(current, 1),
            NavMove::Start => self.entries.first().map(|e| e.id.clone()),
            NavMove::End => self.entries.last().map(|e| e.id.clone()),
            NavMove::PageUp => self.step_entry(current, -PAGE_ROWS),
            NavMove::PageDown => self.step_entry(current, PAGE_ROWS),
            _ => None,
        }
    }
}

struct ProfileRows<'a> {
    entries: &'a [ProfileOption],
    separator: bool,
}

impl<'a> ProfileRows<'a> {
    fn entry_at(&self, at: usize) -> Option<&'a ProfileOption> {
        if at == 0 {
            return self.entries.first();
        }
        if self.separator { if at == 1 { None } else { self.entries.get(at - 1) } } else { self.entries.get(at) }
    }
}

impl DisplayOrder<ProfileRowKey> for ProfileRows<'_> {
    fn len(&self) -> usize {
        self.entries.len() + usize::from(self.separator)
    }

    fn key(&self, at: usize) -> ProfileRowKey {
        self.entry_at(at).map_or(ProfileRowKey::Separator, |e| ProfileRowKey::Profile(e.id.clone()))
    }

    fn is_section(&self, at: usize) -> bool {
        self.separator && at == 1
    }

    fn enabled(&self, at: usize) -> bool {
        !(self.separator && at == 1)
    }

    fn text(&self, at: usize) -> Option<Cow<'_, str>> {
        self.entry_at(at).map(|e| Cow::Borrowed(e.label.as_str()))
    }
}

impl ItemSource<ProfileRowKey> for ProfileRows<'_> {}

impl Component for ProfileSelect {
    const ROLE: Role = Role::COMBO_BOX;
    const INPUT: Input = Input::Pointer;
    const KEYS: KeyUse = KeyUse::of(Input::Pointer).with_moves().with_type_ahead();
    type Style = ProfileSelectStyle;
    type Output = ProfileSelectOutput;

    fn style(cx: &StyleCx<'_>, _: ProfileSelectStyleKey) -> ProfileSelectStyle {
        ProfileSelectStyle { surface: cx.dropdown(), metrics: Metrics::new() }
    }

    fn sense(&self) -> Sense {
        Sense::CLICK | Sense::FOCUS | Sense::TAKE_FOCUS | Sense::WHEEL_Y
    }

    fn measure(&mut self, cx: &MeasureCx<'_, Self>) -> Vec2 {
        let in_bar = cx.env.get::<InBar>().0;
        let mut size = cx.face(self.face(cx.value(), in_bar));
        // A picture alone is as wide for every pick, so a bar's control takes only its own width.
        if in_bar {
            return size;
        }
        // Only a saved profile's name is capped; the built-ins below keep the room their labels need in any language.
        size.x = size.x.min(CLOSED_MAX_WIDTH);
        let paint = self.paint;
        let aspect = profile_thumb_aspect();
        for entry in self.entries.iter().filter(|e| e.built_in) {
            let points = entry.points.clone();
            let mut face = SelectFace::new(entry.label.clone()).fit(true).thumb(aspect, move |painter, rect| paint(painter, rect, points.as_deref()));
            let measured = cx.child("option", &mut face, Proposal::Ideal);
            size.x = size.x.max(measured.x);
            size.y = size.y.max(measured.y);
        }
        Vec2::new(size.x.max(DROPDOWN_MIN_WIDTH), size.y)
    }

    fn parts(&mut self, rect: Rect, cx: &mut PartsCx<'_, Self>) {
        cx.part(FACE, rect)
            .sense(Sense::CLICK | Sense::HOVER | Sense::TAKE_FOCUS)
            .priority(HitPriority::new(HitLevel::Body, 0))
            .pointer_only("Enter, Space and Alt+Down open the list")
            .toggles(POPUP);
    }

    fn bind(&mut self) -> Option<BindMut<'_, String>> {
        Some(self.value.reborrow())
    }

    fn update(&mut self, cx: &mut Cx<'_, Self>) {
        let popup = cx.popup(POPUP);
        toggle_on_key(cx, popup);
        if !popup.is_open(cx) && !cx.in_wheel_run() && matches!(cx.gesture(), Some(GesturePhase::Begin | GesturePhase::Update)) {
            cx.cancel(CancelReason::Dismissed);
        }
        if let Some(wheel) = cx.take_wheel() {
            if matches!(wheel.phase, WheelPhase::End) {
                cx.wheel_run(wheel.phase, None);
            } else if let StepResult::Set(along) =
                wheel_step(&ValueSteps::new(0.0, -f64::MAX, f64::MAX, 1.0, 1.0).fine(1.0), ValueAxes::Both, &wheel, cx.env.direction().is_rtl())
                && along != 0.0
            {
                let steps = along.round() as isize;
                if let Some(target) = self.step_entry(cx.value().cloned().as_ref(), -steps) {
                    cx.wheel_run(wheel.phase, Some(target));
                }
            }
        }
        if popup.is_open(cx) {
            return;
        }
        // A screen reader sets the pick by its place in the list, and steps it with Increment and Decrement (moves),
        // without the keyboard focus, as the framework's `Select` takes them.
        if let Some(at) = cx.intents().take_set_value() {
            if cx.in_wheel_run() {
                cx.commit();
            }
            let to = (at.round().max(0.0) as usize).min(self.entries.len().saturating_sub(1));
            if let Some(entry) = self.entries.get(to) {
                cx.propose(entry.id.clone());
                cx.commit();
            }
        }
        while let Some((mv, _)) = cx.intents().take_move() {
            if cx.in_wheel_run() {
                cx.commit();
            }
            if let Some(target) = self.nav_target(cx.value().cloned().as_ref(), mv) {
                cx.propose(target);
                cx.commit();
            }
        }
        if !cx.is_focused() {
            return;
        }
        if let Some(typed) = cx.intents().take_text() {
            let folder = cx.env.folder();
            let now = cx.ctx.input(|i| i.time);
            let cur_idx = cx.value().and_then(|id| self.entries.iter().position(|e| &e.id == id));
            let matched = {
                let mem = cx.memory::<PickerMemory>();
                let mut prefix = String::new();
                for ch in typed.chars() {
                    prefix = mem.type_ahead.push(ch, now).to_owned();
                }
                TypeAhead::pick(&prefix, cur_idx, self.entries.len(), |at| Cow::Borrowed(self.entries[at].label.as_str()), |text| folder.key(text))
            };
            if let Some(at) = matched {
                let id = self.entries[at].id.clone();
                let mem = cx.memory::<PickerMemory>();
                mem.reveal_on_open = Some(id.clone());
                mem.previewed = true;
                cx.propose(id);
                popup.open(cx);
            }
        }
    }

    fn overlay(&mut self, ui: &mut OverlayUi<'_>, cx: &mut Cx<'_, Self>) {
        let popup = cx.popup(POPUP);
        let list_id = cx.id.with(LIST_SALT);
        let mut overlay = Overlay::dropdown()
            .fit(OverlayFit::Content)
            .min_width(MinWidth::None)
            .min_size(Vec2::new(DROPDOWN_MIN_WIDTH, 0.0))
            .body_scroll(false)
            .list(list_id);
        overlay.dismiss.on_activate = false;

        let fresh = Popup::opening(popup, cx);
        if fresh {
            let mem = cx.memory::<PickerMemory>();
            mem.menu = None;
            mem.renamed = None;
            if mem.reveal_on_open.is_none() {
                mem.previewed = false;
            }
        }

        let current = cx.value().cloned().filter(|id| !id.is_empty());
        let reveal =
            cx.memory::<PickerMemory>().reveal_on_open.take().or_else(|| fresh.then(|| current.clone()).flatten()).map(ProfileRowKey::Profile);
        let selection = current.as_ref().map_or_else(Selection::default, |id| Selection::single(ProfileRowKey::Profile(id.clone())));
        let saved: HashSet<String> = self.entries.iter().filter(|e| !e.built_in).map(|e| e.id.clone()).collect();
        let view = PopupView { list_id, selection: &selection, reveal: reveal.as_ref(), saved: &saved };

        let body_out = ui.show(popup, overlay, |ui, _| show_popup_body(ui, cx, self, view));

        if let Some((events, footer_action, menu_action)) = body_out {
            self.handle_list_events(cx, popup, &events);
            if let Some(act) = footer_action.or(menu_action) {
                if matches!(act, ProfileAction::Reset) {
                    popup.close(cx);
                }
                self.action = Some(act);
            }
        }

        if let Some(reason) = ui.closing(popup) {
            let mem = cx.memory::<PickerMemory>();
            mem.menu = None;
            if std::mem::take(&mut mem.previewed) && matches!(cx.gesture(), Some(GesturePhase::Begin | GesturePhase::Update)) {
                match reason {
                    CloseReason::FocusLeft(FocusMove::Keys) => cx.commit(),
                    CloseReason::FocusLeft(_) => cx.cancel(CancelReason::Blur),
                    CloseReason::Escape => cx.cancel(CancelReason::Escape),
                    _ => cx.cancel(CancelReason::Dismissed),
                }
            }
        }
    }

    /// The picked entry's place in the list, read as its label, so a screen reader steps and sets it. A value no
    /// entry holds reads as the label the face shows.
    fn access(&self, access: &mut Access, cx: &Cx<'_, Self>) {
        let (text, _, _) = self.display_for(cx.value());
        let range = 0.0..=self.entries.len().saturating_sub(1) as f64;
        let numeric = match cx.value().and_then(|id| self.entries.iter().position(|e| &e.id == id)) {
            Some(at) => Numeric::new(at as f64, range),
            None => Numeric::empty(range),
        };
        access.numeric(numeric.text(text).step(1.0));
    }

    fn paint(&mut self, ui: &mut PaintUi<'_>, cx: &Cx<'_, Self>) {
        ui.face(FACE, self.face(cx.value(), cx.env.get::<InBar>().0));
    }

    fn finish(mut self, cx: Cx<'_, Self>) -> ProfileSelectOutput {
        ProfileSelectOutput { edit: cx.edit_response(), action: self.action.take() }
    }
}

impl ProfileSelect {
    fn handle_list_events(&mut self, cx: &mut Cx<'_, Self>, popup: PopupHandle, events: &[CollectionEvent<ProfileRowKey, RowEvent>]) {
        if events.is_empty() {
            return;
        }
        // While a row's rename field is open, and in the passes that open and end it, the keys belong to the field. Opening
        // it moves the lead to the row as an arrow key does, and in the pass after a rename the lead moves from the old
        // name to the new one; neither picks a profile. The list itself activates no row with the Enter that ends a
        // rename.
        let renaming = cx.memory::<PickerMemory>().renaming || events.iter().any(|event| matches!(event, CollectionEvent::Rename(_)));
        // A refused rename leaves the old name listed, and the lead has no new row to move to.
        let renamed = cx.memory::<PickerMemory>().renamed.take().filter(|(from, _)| self.option(from).is_none()).map(|(_, to)| to);
        for event in events {
            match event {
                CollectionEvent::LeadMoved { key: ProfileRowKey::Profile(key), by: LeadSource::Keys }
                    if !renaming && renamed.as_ref() != Some(key) =>
                {
                    cx.memory::<PickerMemory>().previewed = true;
                    cx.propose(key.clone());
                }
                CollectionEvent::Activate(ProfileRowKey::Profile(key))
                | CollectionEvent::Item(ProfileRowKey::Profile(key), RowEvent::ThumbClicked { .. }) => {
                    cx.propose(key.clone());
                    cx.commit();
                    cx.memory::<PickerMemory>().previewed = false;
                    popup.close(cx);
                }
                CollectionEvent::Rename(edit) => {
                    let ended = matches!(edit.phase(), Some(GesturePhase::Commit) | None);
                    if let Some(rename) = edit.value().filter(|_| ended)
                        && let ProfileRowKey::Profile(key) = &rename.key
                    {
                        let to = rename.name.trim();
                        if !to.is_empty() && to != key {
                            cx.memory::<PickerMemory>().renamed = Some((key.clone(), to.to_owned()));
                            self.action = Some(ProfileAction::Rename { name: key.clone(), to: to.to_owned() });
                        }
                    }
                }
                // `to` counts the rows left once the dragged one is out, Uniform and the divider among them.
                CollectionEvent::Reorder(EditEvent::Set { after, .. } | EditEvent::Commit { after, .. }) => {
                    if after.key.is_reorderable()
                        && let (Some(name), Some(to)) = (after.key.profile(), after.to.checked_sub(PINNED_ROWS))
                    {
                        self.action = Some(ProfileAction::Move { name: name.to_owned(), to });
                    }
                }
                _ => {}
            }
        }
    }
}

#[derive(Clone, Copy)]
struct PopupView<'a> {
    list_id: egui::Id,
    selection: &'a Selection<ProfileRowKey>,
    reveal: Option<&'a ProfileRowKey>,
    saved: &'a HashSet<String>,
}

fn show_popup_body(
    ui: &mut egui::Ui,
    cx: &mut Cx<'_, ProfileSelect>,
    picker: &ProfileSelect,
    view: PopupView<'_>,
) -> (Vec<CollectionEvent<ProfileRowKey, RowEvent>>, Option<ProfileAction>, Option<ProfileAction>) {
    let mut footer_action = None;
    let mut events = Vec::new();
    let mut list_resp = None;
    let mut renaming_row = false;

    let label = cx.label();
    let rows = ProfileRows { entries: &picker.entries, separator: picker.has_separator() };
    let paint = picker.paint;
    let actions = picker.actions;
    let builtin_aspect = profile_thumb_aspect();

    Stack::new()
        .fill_width()
        .footer(|ui, _| {
            footer_action = show_footer(ui, actions);
        })
        .show(ui, |ui, _| {
            let mut list = List::<ProfileRowKey>::options(label.clone())
                .id(view.list_id)
                .header(false)
                .columns(vec![ColumnSpec::new(PROFILE_COL, Label::Empty, ColumnWidth::fill(1.0))])
                .hover_lead(HoverLead::Lead)
                .activate(ActivateOn::Click)
                .lead_on_open(LeadOnOpen::First)
                .selection(Bind::given(view.selection.clone()))
                .rename(true)
                .can_rename(|key: &ProfileRowKey| key.profile().is_some_and(|id| view.saved.contains(id)));
            if rows.separator {
                list = list
                    .can_drag(|key: &ProfileRowKey| key.is_reorderable())
                    .reorder(ReorderRule::new())
                    .accepts(|drag, _, insert| insert >= PINNED_ROWS && drag.keys.iter().all(ProfileRowKey::is_reorderable));
            }
            if let Some(key) = view.reveal {
                list = list.reveal(key.clone());
            }

            let out = list.show_items(ui, &rows, &mut |key, icx| {
                renaming_row |= icx.row.renaming;
                let ProfileRowKey::Profile(id) = key else {
                    return ListRow::separator();
                };
                let Some(entry) = picker.option(id) else {
                    return ListRow::spacer();
                };
                let points = entry.points.clone();
                if entry.built_in {
                    ListRow::new(entry.label.clone()).option().cells(icx.cells()).thumb_aspect(
                        ThumbSize::Small,
                        builtin_aspect,
                        move |painter, rect| paint(painter, rect, points.as_deref()),
                    )
                } else {
                    ListRow::new("").accessible_name(entry.label.clone()).option().cells(icx.cells()).cell_field(
                        PROFILE_COL,
                        ProfileGraphic::new(paint, points, SAVED_THUMB),
                        |_| {},
                    )
                }
            });
            events = out.events;
            list_resp = Some(out.response);
        });

    cx.memory::<PickerMemory>().renaming = renaming_row;
    let list_response = list_resp.unwrap_or_else(|| ui.response().clone());
    for event in &events {
        // Only a saved row has a menu, to rename or delete it: a built-in can't be renamed or deleted.
        if let CollectionEvent::ContextMenu(request) = event
            && let Some(id) = request.key.profile()
            && view.saved.contains(id)
        {
            cx.memory::<PickerMemory>().menu = Some(id.to_owned());
        }
    }
    let menu_action = show_row_menu(ui, cx, picker, &list_response, view.list_id);
    (events, footer_action, menu_action)
}

fn show_footer(ui: &mut egui::Ui, actions: ProfileActions) -> Option<ProfileAction> {
    // End-edge placement lays out actions from the right edge inward, so index 0 (`Reset Profiles`)
    // sits rightmost, with `Delete Profile` and `Add to Profiles` to its left.
    let bar = FooterBar::actions([
        FooterAction::new(IconId::new("rotate-ccw"), tl!("Reset Profiles")).enabled(actions.can_reset),
        FooterAction::new(IconId::new("trash-2"), tl!("Delete Profile")).enabled(actions.can_delete),
        FooterAction::new(IconId::new("dc-new-item"), tl!("Add to Profiles")).enabled(actions.can_add),
    ])
    .show_footer(ui);

    match bar.picked {
        Some(0) => Some(ProfileAction::Reset),
        Some(1) => Some(ProfileAction::Delete(None)),
        Some(2) => Some(ProfileAction::Add),
        _ => None,
    }
}

fn show_row_menu(
    ui: &mut egui::Ui,
    cx: &mut Cx<'_, ProfileSelect>,
    picker: &ProfileSelect,
    anchor: &Response,
    list_id: egui::Id,
) -> Option<ProfileAction> {
    let target = cx.memory::<PickerMemory>().menu.clone()?;
    let Some(entry) = picker.option(&target).filter(|e| !e.built_in) else {
        cx.memory::<PickerMemory>().menu = None;
        return None;
    };
    let title = entry.label.clone();

    let mut action = None;
    let mut rename = false;
    let shown = Menu::context(title, anchor).show(ui, |ui, _| {
        rename = MenuItem::new(tl!("Rename…")).show(ui).ran;
        if MenuItem::new(tl!("Delete Profile")).show(ui).ran {
            action = Some(ProfileAction::Delete(Some(target.clone())));
        }
    });
    // The list opens the row's rename field at its next pass; the commit comes back as `CollectionEvent::Rename`.
    if rename {
        request_rename(ui.ctx(), list_id, &ProfileRowKey::Profile(target));
    }
    if action.is_some() || rename || shown.closed.is_some() {
        cx.memory::<PickerMemory>().menu = None;
    }
    action
}
