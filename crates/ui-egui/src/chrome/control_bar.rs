use craft::behavior::IconId;
use craft::draw::ui::transform::TransformGroups;
use craft::ui::bars::{Bar, BarKind};
use craft::ui::buttons::{Button, IconButton, PopupMark, ToggleButton};
use craft::ui::contract::{Bind, Gap, LeastWidth, MemoProps, PopupKind, Props as _, Show as _, ShowContainer as _, SideLabel, Trigger};
use craft::ui::display::{Divider, Elide, Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::popover::Popover;
use craft::ui::runtime::env::Label;
use craft::ui::shell::{BarGrip, OptionsBarPlace};
use craft::ui::style::SurfaceKind;
use craft::ui::text::NumberField;
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;

use crate::VectorcraftApp;
use crate::edits::keep_events;
use crate::menus::smart_guides::{self, Group};
use crate::panels::stroke as stroke_panel;
use crate::panels::transform::TransformEach;

/// The ranks of the Control bar's members. A narrow bar drops the lowest rank first and, within a rank, the
/// member that comes last; a row with no rank never leaves by rank.
pub(crate) mod rank {
    /// The other fields of the selected live shapes with the Selection tool (arc, roundness, Reset), the last field
    /// first. They leave before every other member; the shape's own tool shows them too.
    pub const SHAPE_DETAIL: u8 = 0;
    /// Keep Bounding Box Square to the Page, which leaves after [`SHAPE_DETAIL`] and before every other member: the
    /// Transform link's panel and the View menu also have it.
    pub const SQUARE_BOX: u8 = 1;
    /// The Select Similar button and its menu: the first to leave after [`SQUARE_BOX`].
    pub const SELECT_SIMILAR: u8 = 2;
    /// The Artboard tool's Include Locked and Hidden, the first to leave with that tool, which never shows Select
    /// Similar.
    pub const LOCKED_ART: u8 = 2;
    /// The Smart Guides menu, which leaves before the Snapping menu.
    pub const SMART_GUIDES: u8 = 3;
    /// The Snapping menu.
    pub const SNAPPING: u8 = 4;
    /// The object's inline reference point, X/Y fields and Width/Height fields, in that order, while the type groups
    /// show: they leave after Select Similar, Smart Guides and Snapping and before the tool's options menu and the type
    /// groups, the reference point first.
    pub const TYPE_FIELDS: [u8; 3] = [5, 6, 7];
    /// The active tool's options menu (Selection Options or New Type Options), or its main settings and the button that
    /// opens them all: they leave after Select Similar, Smart Guides and Snapping, and take no room from the controls of
    /// the selected objects, except the X/Y/W/H fields while the type groups show ([`TYPE_FIELDS`]), which leave first.
    pub const TOOL_MENU: u8 = 8;
    /// The type groups (Character, Paragraph and area type's vertical alignment) and the Align buttons after them:
    /// they leave after Select Similar, Smart Guides, Snapping, the X/Y/W/H fields that show with them
    /// ([`TYPE_FIELDS`]) and the tool's options menu, and before every other member, so Opacity, the Style chip and
    /// Recolor Artwork show while type is selected.
    pub const TYPE: u8 = 9;
    /// The parts of a group that its other members work without: the width profile, Recolor Artwork, Global Edit
    /// Options, Document Setup, an image's Edit Original, the label of the selected anchor points' Interpolate switch.
    pub const DETAIL: u8 = 10;
    /// The Opacity link and field: they leave before the groups, so the narrower Style link and chip after them
    /// can show without them.
    pub const OPACITY: u8 = 11;
    /// The main fields of the selected live shapes with the Selection tool: corner radii, points or sides with the
    /// star's ratio, a spiral's segments and a 3D box's angles. They leave before the reference point, the Align buttons
    /// and the X/Y and Width/Height fields.
    pub const SHAPE: u8 = 12;
    /// The inline reference point for an object, or the full set of artboard fields.
    pub const FIELDS: u8 = 13;
    /// The object's inline reference point, X/Y fields and Width/Height fields, in that order, while a shape tool's
    /// fields show, which have the rank of the ordinary groups: the object's fields leave after Opacity and before those
    /// groups, the reference point first.
    pub const SHAPE_TOOL_FIELDS: [u8; 3] = [13, 14, 15];
    /// The ordinary control groups, including the object's X/Y fields and the fields of a shape tool.
    pub const GROUP: u8 = 16;
    /// The Transform Each button while the selection has no key object: it leaves after the ordinary groups and before
    /// the object's Width and Height. While the object's fields leave earlier ([`TYPE_FIELDS`], [`SHAPE_TOOL_FIELDS`]),
    /// it has the rank of the reference point and leaves before Width and Height there too.
    pub const TRANSFORM_EACH: u8 = 17;
    /// The object's Width, Height and aspect ratio lock.
    pub const SIZE: u8 = 18;
    /// The Envelope mode buttons keep the way back to editing the envelope or its contents, and the Transform Each switch
    /// of a selection with a key object keeps the way back to transforming the selection as one.
    pub const EDIT_MODE: u8 = 19;
}

/// The ranks of the object's inline reference point, X/Y fields and Width/Height fields. They leave a narrow bar before
/// the type groups while those show (`type_groups`), and before the fields of the shape tool in use.
fn transform_ranks(app: &VectorcraftApp, type_groups: bool) -> [u8; 3] {
    if type_groups {
        rank::TYPE_FIELDS
    } else if group_on(app, "toolOptions") && crate::addons::shapes::has_tool_fields(app.session.tool_id()) {
        rank::SHAPE_TOOL_FIELDS
    } else {
        [rank::FIELDS, rank::GROUP, rank::SIZE]
    }
}

/// The rank of the Transform Each button while the selection has no key object ([`rank::TRANSFORM_EACH`]).
fn unkeyed_transform_each_rank(app: &VectorcraftApp, type_groups: bool) -> u8 {
    match transform_ranks(app, type_groups) {
        [.., rank::SIZE] => rank::TRANSFORM_EACH,
        [reference, ..] => reference,
    }
}

/// An anchor button: icon, tooltip, command and the convert command's `to`.
type AnchorButton<'a> = (&'a str, &'a str, &'a str, Option<&'a str>);

/// The anchor controls the Control bar and the Properties panel show.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AnchorControls {
    None,
    /// Paths or blends selected as a whole with a tool that edits anchors (Direct Selection, the
    /// Pen…), which shows all their anchors selected: "Convert:" only, as removing or cutting at
    /// every anchor isn't what they're for. A blend converts the points of its spine.
    Convert,
    /// Anchors direct-selected: "Convert:" and "Anchors:".
    All,
}

/// Which anchor controls show for the selection and the active tool.
pub fn anchor_controls(app: &VectorcraftApp) -> AnchorControls {
    let Some(st) = app.session.active() else {
        return AnchorControls::None;
    };
    if !st.selection.anchors.is_empty() {
        return AnchorControls::All;
    }
    let paths =
        st.selection.objects.iter().any(|id| st.doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Path { .. } | NodeKind::Blend { .. })));
    if paths && vectorcraft_tools::catalog::edits_anchors(app.session.tool_id()) { AnchorControls::Convert } else { AnchorControls::None }
}

/// A row of the bar that leaves it whole when the bar is too narrow, by `rank`.
fn ranked(ui: &mut Ui, rank: u8, mut members: impl FnMut(&mut Ui)) {
    Row::new().fit_rank(rank).show(ui, |ui, _| members(ui));
}

/// A [`ranked`] row that starts with its own rule, so the rule leaves with the group.
fn group(ui: &mut Ui, rank: u8, mut members: impl FnMut(&mut Ui)) {
    ranked(ui, rank, |ui| {
        Divider::vertical().show(ui);
        members(ui);
    });
}

/// What the Control bar's and the Properties panel's anchor buttons offer for selected anchors
/// ([`anchor_controls`]): "Convert:" corner or smooth, then "Anchors:" remove, connect (Join) and cut.
/// Each group is a row of its own: side by side in the Control bar's row, one under the other in a panel.
pub fn anchor_buttons(app: &mut VectorcraftApp, ui: &mut Ui, controls: AnchorControls) {
    let mut run = None;
    let groups: [(&str, &[AnchorButton]); 2] = [
        (
            tl!("Convert:"),
            &[
                ("dc-anchor", tl!("Convert Selected Anchor Points to Corner"), "path.convertAnchors", Some("corner")),
                ("dc-anchor-smooth", tl!("Convert Selected Anchor Points to Smooth"), "path.convertAnchors", Some("smooth")),
            ],
        ),
        (
            tl!("Anchors:"),
            &[
                ("dc-pen-delete", tl!("Remove Anchor Points"), "path.removeAnchors", None),
                ("dc-join", tl!("Connect Selected End Points"), "path.join", None),
                ("scissors", tl!("Cut Path at Selected Anchor Points"), "path.cutAtAnchors", None),
            ],
        ),
    ];
    let shown = match controls {
        AnchorControls::None => 0,
        AnchorControls::Convert => 1,
        AnchorControls::All => groups.len(),
    };
    for (label, buttons) in groups.into_iter().take(shown) {
        Row::new().show(ui, |ui, _| {
            Text::new(label).show(ui);
            for &(icon, tip, id, to) in buttons {
                let enabled = id != "path.join" || crate::menus::enabled(app, id);
                if IconButton::new(IconId::new(icon)).label(tip).enabled(enabled).show(ui).clicked() {
                    run = Some((id, to.map_or_else(|| json!({}), |to| json!({ "to": to }))));
                }
            }
        });
    }
    if let Some((id, p)) = run {
        crate::menus::invoke(app, id, p);
    }
}

/// Shows `switch` at `on`, the value of the on/off preference `key`; a click saves the other one.
pub(crate) fn preference_switch(app: &mut VectorcraftApp, ui: &mut Ui, key: &str, on: bool, switch: ToggleButton<'_>) {
    let picked = switch.show(ui).events.committed().copied();
    if let Some(value) = picked.filter(|value| *value != on)
        && let Err(e) = crate::prefs_dialog::save_switch(app, key, value)
    {
        app.status(e);
    }
}

/// Interpolate Control Points When Moving Anchors, after the anchor buttons while anchor points are selected: a label
/// that leaves a narrow bar before the switch does.
fn interpolate_switch(app: &mut VectorcraftApp, ui: &mut Ui) {
    const KEY: &str = "interpolateControlPoints";
    let on = app.session.prefs.interpolate_control_points;
    let name = tl!("Interpolate Control Points When Moving Anchors");
    let chords = crate::menus::command_chords(app)(&crate::shortcuts::switches::toggle_command(KEY));
    let tip = crate::keymap::with_keys(name, &chords);
    ranked(ui, rank::GROUP, |ui| {
        ranked(ui, rank::DETAIL, |ui| {
            Text::new(tl!("Interpolate:")).show(ui);
        });
        let switch = ToggleButton::new(name, Bind::given(on)).icon(IconId::new("dc-handles-interpolate")).icon_only().tooltip(tip.clone());
        preference_switch(app, ui, KEY, on, switch);
    });
}

/// The Direct Selection tool's Point Options menu, whose check rows run the commands of [`crate::menus::point_options`].
fn point_options_menu(app: &mut VectorcraftApp, ui: &mut Ui) {
    use crate::menus::point_options::{OPTIONS, states};
    let name = tl!("Point Options");
    let on = states(&app.session.prefs);
    let icon = crate::icons::ToolIcons::of(&app.session.prefs).of_tool("directSelection");
    let mut ran = None;
    group(ui, rank::GROUP, |ui| {
        let button = IconButton::new(IconId::new(icon)).label(name).tooltip(name).popup(PopupKind::Menu).popup_mark(PopupMark::Beside).show(ui);
        Menu::new(name).opened_by(&button, Trigger::Click).show(ui, |ui, _| {
            for (option, on) in OPTIONS.iter().zip(on) {
                if MenuItem::new(tl!(option.label)).check(on).tooltip(tl!(option.tip)).show(ui).ran {
                    ran = Some(option.id);
                }
            }
        });
    });
    if let Some(id) = ran {
        crate::menus::invoke(app, id, json!({}));
    }
}

/// The Corners link and the radius of the selected paths' picked corners
/// ([`crate::panels::picked_corners`]), beside the anchor controls. The link opens the Corners
/// pop-up for those corners; a narrow bar leaves out the link and the field together.
fn corner_radius(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some(picked) = crate::panels::picked_corners(app) else { return };
    let label = tl!("Corner Radius:");
    let lengths = crate::canvas::general_lengths(app);
    let target = crate::panels::corner_target(app, &picked.corners);
    let (mut edit, mut draft) = (None, None);
    group(ui, rank::GROUP, |ui| {
        crate::panels::corners_link(app, ui);
        let number = NumberField::length(label, Bind::given(picked.radius), lengths).edit_target(target).show(ui);
        draft = Some((number.edit.response.id, number.invalid));
        keep_events(&mut edit, number.edit);
    });
    if let Some(edit) = edit {
        crate::panels::apply_picked_radius(app, &picked, &edit);
    }
    if let Some((field, unreadable)) = draft {
        crate::panels::note_radius_draft(app, field, unreadable);
    }
}

/// One row of a menu that runs a command: its label, its check (`None`: no mark), whether it takes a click, the
/// command and its params.
struct CommandRow {
    label: &'static str,
    check: Option<bool>,
    enabled: bool,
    id: &'static str,
    params: Value,
}

/// Shows `rows` in the menu being built; returns the command of the one that ran.
fn command_rows(ui: &mut Ui, rows: &[CommandRow]) -> Option<(&'static str, Value)> {
    let mut ran = None;
    for row in rows {
        let item = MenuItem::new(row.label).enabled(row.enabled);
        let item = match row.check {
            Some(on) => item.check(on),
            None => item,
        };
        if with_shortcut(item, row.id, &row.params, ui).show(ui).ran {
            ran = Some((row.id, row.params.clone()));
        }
    }
    ran
}

/// The Control bar's Smart Guides and Snapping menus; every change uses its existing command. Pixel Snapping
/// Options… and Snap to Glyph Options… open the dialogs of `view.snapToPixel.options` and
/// `view.snapToGlyph.options`.
fn snapping_menus(app: &mut VectorcraftApp, ui: &mut Ui) {
    let checks = SnapChecks::of(app);
    for (menu, rank) in [(SnapMenu::SmartGuides, rank::SMART_GUIDES), (SnapMenu::Snapping, rank::SNAPPING)] {
        let mut ran = None;
        ranked(ui, rank, |ui| ran = menu.show(checks, ui));
        if let Some((id, params)) = ran {
            crate::menus::invoke(app, id, params);
        }
    }
}

/// A menu of snapping commands in the Control and status bars.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SnapMenu {
    /// The Smart Guides switch and what the guides show.
    SmartGuides,
    /// The snapping modes and their limits.
    Snapping,
}

impl SnapMenu {
    /// Shows the menu and the button that opens it, with the rows checked as `checks` has them. Returns the command
    /// and params of the row chosen.
    pub(super) fn show(self, checks: SnapChecks, ui: &mut Ui) -> Option<(&'static str, Value)> {
        // The status bar also has a Smart Guides switch, so the menu's button has a name of its own, which starts with
        // the label it paints in every language.
        let (name, label, icon) = match self {
            SnapMenu::SmartGuides => {
                let label = tl!("Smart Guides");
                (format!("{label} {}", tl!("Options")), label, IconId::new("dc-smart-guides"))
            }
            SnapMenu::Snapping => (tl!("Snapping").to_string(), tl!("Snapping"), IconId::new("dc-snapping")),
        };
        let button = Button::new(name.clone()).painted(label).icon(icon).trailing_icon(IconId::new("chevron-down")).show(ui);
        let mut ran = None;
        Menu::new(name).opened_by(&button, Trigger::Click).show(ui, |ui, _| {
            ran = match self {
                SnapMenu::SmartGuides => smart_guides_menu_contents(checks, ui),
                SnapMenu::Snapping => snapping_menu_contents(checks, ui),
            };
        });
        ran
    }
}

/// What the Smart Guides and Snapping menus' rows show: the View menu's snapping toggles, the snapping preferences and
/// whether resizes snap to a marked size.
#[derive(Clone, Copy, PartialEq, MemoProps)]
pub(super) struct SnapChecks {
    /// Whether each of [`smart_guides::OPTIONS`] is on.
    options: smart_guides::States,
    /// The place in [`smart_guides::ANGLE_SETS`] of the construction guides' angles.
    angle_set: usize,
    /// The rotation steps in use ([`smart_guides::steps`]).
    steps: [f64; 2],
    /// The current document has a marked size and the snap to it is on, so Clear Size Reference has something to turn
    /// off. A reset or an import of the preferences can turn the snap off and leave the mark.
    snaps_to_marked_size: bool,
    /// View › Smart Guides.
    pub(super) smart_guides: bool,
    /// View › Snap to Point.
    pub(super) snap_to_point: bool,
    /// View › Snap to Grid.
    pub(super) snap_to_grid: bool,
    /// View › Snap to Pixel.
    snap_to_pixel: bool,
    /// View › Snap to Glyph.
    snap_to_glyph: bool,
    /// The Snap Moved Objects by Nearest Point preference.
    snap_moved_nearest: bool,
    /// The Snap to Tangent preference.
    snap_tangent: bool,
    /// The Snap Moved Objects Tangent to Paths preference.
    snap_moved_tangent: bool,
    /// The Snap to Perpendicular preference.
    snap_perpendicular: bool,
    /// The Snap to Slices preference.
    snap_to_slices: bool,
}

impl SnapChecks {
    /// The checks as `app` has them.
    pub(super) fn of(app: &VectorcraftApp) -> SnapChecks {
        let (view, prefs) = (&app.ui.view, &app.session.prefs);
        SnapChecks {
            options: smart_guides::states(prefs),
            angle_set: smart_guides::angle_set(prefs),
            steps: smart_guides::steps(prefs),
            snaps_to_marked_size: prefs.snap_to_size_reference && app.session.active().is_some_and(|st| st.has_size_reference()),
            smart_guides: view.smart_guides,
            snap_to_point: view.snap_to_point,
            snap_to_grid: view.snap_to_grid,
            snap_to_pixel: view.snap_to_pixel,
            snap_to_glyph: view.snap_to_glyph,
            snap_moved_nearest: prefs.snap_moved_nearest,
            snap_tangent: prefs.snap_tangent,
            snap_moved_tangent: prefs.snap_moved_tangent,
            snap_perpendicular: prefs.snap_perpendicular,
            snap_to_slices: prefs.snap_to_slices,
        }
    }
}

/// `item` with `icon` before its label, when it has one.
fn with_icon(item: MenuItem<'_>, icon: Option<IconId>) -> MenuItem<'_> {
    match icon {
        Some(icon) => item.icon(icon),
        None => item,
    }
}

/// Adds the current shortcut of command `id` with `params` to the end of the row.
pub(crate) fn with_shortcut<'a>(item: MenuItem<'a>, id: &str, params: &Value, ui: &Ui) -> MenuItem<'a> {
    let command = craft::keymap::CommandRef::with_params(id, params.clone());
    match craft::ui::runtime::commands::chord(ui.ctx(), &command) {
        Some(chord) => item.shortcut(chord.display(crate::keymap::platform())),
        None => item,
    }
}

/// Shows the rows of the options of `group`, with their icons while `icons`, the angles under Construction Guides and the
/// rotation steps ([`smart_guides::step_under`]); returns the command and params of the one that ran.
fn option_rows(group: Group, icons: bool, checks: &SnapChecks, ui: &mut Ui) -> Option<(&'static str, Value)> {
    let mut ran = None;
    for (i, option) in smart_guides::of_group(group) {
        let item = MenuItem::new(tl!(option.label)).check(checks.options[i]).tooltip(option.tip(checks.smart_guides));
        let icon = smart_guides::icon(option.id).filter(|_| icons);
        if with_shortcut(with_icon(item, icon), option.id, &json!({}), ui).show(ui).ran {
            ran = Some((option.id, json!({})));
        }
        if option.id == smart_guides::CONSTRUCTION {
            ran = angle_rows(checks.options[i], checks, ui).or(ran);
        }
        if let Some(step) = smart_guides::step_under(option.id) {
            // The ticks' step has nothing to space while the ticks are off.
            let enabled = step.id != smart_guides::TICK_STEP || checks.options[i];
            ran = step_rows(step, enabled, checks, ui).or(ran);
        }
    }
    ran
}

/// Shows the submenu of `step`: the ready steps, the one in use checked, and the row that asks for another. Its row is
/// dimmed unless `enabled`. Returns the command and params of the row chosen.
fn step_rows(step: &'static smart_guides::StepOption, enabled: bool, checks: &SnapChecks, ui: &mut Ui) -> Option<(&'static str, Value)> {
    let label = tl!(step.label);
    let in_use = smart_guides::STEPS.iter().position(|s| s.id == step.id).map(|i| checks.steps[i]);
    let head = MenuItem::submenu(label).enabled(enabled).tooltip(step.tip(checks.smart_guides)).show(ui);
    let mut ran = None;
    Menu::show_submenu_for(ui, label, head, |ui, _| {
        for (name, degrees) in smart_guides::STEP_CHOICES {
            let on = in_use.is_some_and(|step| smart_guides::same_step(step, f64::from(degrees)));
            // The rows dim too when the ticks go off while the submenu is open.
            let row = MenuItem::new(tl!(name)).check(on).enabled(enabled);
            let params = json!({ "angle": degrees });
            if with_shortcut(row, step.id, &params, ui).show(ui).ran {
                ran = Some((step.id, params));
            }
        }
        Divider::horizontal().show(ui);
        let other = MenuItem::new(tl!(step.other)).enabled(enabled);
        if with_shortcut(other, step.id, &json!({}), ui).show(ui).ran {
            ran = Some((step.id, json!({})));
        }
    });
    ran
}

/// Shows the submenu of the angles the construction guides follow, the set in use checked. Its row is dimmed while
/// Construction Guides (`construction`) is off. Returns the command and params of the set chosen.
fn angle_rows(construction: bool, checks: &SnapChecks, ui: &mut Ui) -> Option<(&'static str, Value)> {
    let label = tl!(smart_guides::ANGLES_LABEL);
    let head = MenuItem::submenu(label).enabled(construction).tooltip(smart_guides::angles_tip(checks.smart_guides));
    let head = with_icon(head, smart_guides::icon(smart_guides::ANGLES)).show(ui);
    let mut ran = None;
    Menu::show_submenu_for(ui, label, head, |ui, _| {
        for (i, (set, name)) in smart_guides::ANGLE_SETS.iter().enumerate() {
            // A single `&` in a row's label marks its letter key.
            // The rows dim too when Construction Guides goes off while the submenu is open.
            let row = MenuItem::new(tl!(name).replace('&', "&&")).check(i == checks.angle_set).enabled(construction);
            let params = json!({ "angles": set });
            if with_shortcut(row, smart_guides::ANGLES, &params, ui).show(ui).ran {
                ran = Some((smart_guides::ANGLES, params));
            }
        }
    });
    ran
}

/// The rows of the Smart Guides menu: the switch, the choices of [`smart_guides::SECTIONS`] and the way to their
/// Preferences page.
fn smart_guides_menu_contents(checks: SnapChecks, ui: &mut Ui) -> Option<(&'static str, Value)> {
    let switch = MenuItem::new(tl!("Smart Guides")).check(checks.smart_guides);
    let switch = with_icon(switch, smart_guides::icon(smart_guides::SMART_GUIDES));
    let switch = with_shortcut(switch, smart_guides::SMART_GUIDES, &json!({}), ui).show(ui);
    let mut ran = switch.ran.then(|| (smart_guides::SMART_GUIDES, json!({})));
    for (group, title) in smart_guides::SECTIONS {
        Divider::horizontal().show(ui);
        MenuItem::heading(tl!(title)).show(ui);
        ran = option_rows(group, true, &checks, ui).or(ran);
    }
    Divider::horizontal().show(ui);
    let preferences = with_icon(MenuItem::new(tl!(smart_guides::PREFERENCES_LABEL)), smart_guides::icon(smart_guides::PREFERENCES));
    if with_shortcut(preferences, smart_guides::PREFERENCES, &json!({}), ui).show(ui).ran {
        ran = Some((smart_guides::PREFERENCES, json!({})));
    }
    ran
}

/// The rows of the Snapping menu.
fn snapping_menu_contents(checks: SnapChecks, ui: &mut Ui) -> Option<(&'static str, Value)> {
    let toggle = |label, id, on| CommandRow { label, check: Some(on), enabled: true, id, params: json!({}) };
    let preference = |label, key: &'static str, on: bool| CommandRow {
        label,
        check: Some(on),
        enabled: true,
        id: "prefs.set",
        params: json!({"key": key, "value": !on}),
    };
    let action = |label, id, enabled| CommandRow { label, check: None, enabled, id, params: json!({}) };
    let mut ran = option_rows(Group::Allow, false, &checks, ui);
    let modes = [
        vec![
            toggle(tl!("Snap to Point"), "view.snapToPoint", checks.snap_to_point),
            toggle(tl!("Snap to Grid"), "view.snapToGrid", checks.snap_to_grid),
            toggle(tl!("Snap to Pixel"), "view.snapToPixel", checks.snap_to_pixel),
            toggle(tl!("Snap to Glyph"), "view.snapToGlyph", checks.snap_to_glyph),
            action(tl!("Pixel Snapping Options…"), "view.snapToPixel.options", true),
            action(tl!("Snap to Glyph Options…"), "view.snapToGlyph.options", true),
        ],
        vec![
            preference(tl!("Snap Moved Objects by Nearest Point"), "snapMovedNearest", checks.snap_moved_nearest),
            preference(tl!("Snap to Tangent"), "snapTangent", checks.snap_tangent),
            preference(tl!("Snap Moved Objects Tangent to Paths"), "snapMovedTangent", checks.snap_moved_tangent),
            preference(tl!("Snap to Perpendicular"), "snapPerpendicular", checks.snap_perpendicular),
            preference(tl!("Snap to Slices"), "snapToSlices", checks.snap_to_slices),
        ],
    ];
    for rows in &modes {
        Divider::horizontal().show(ui);
        ran = command_rows(ui, rows).or(ran);
    }
    Divider::horizontal().show(ui);
    MenuItem::heading(tl!(smart_guides::SCOPE_HEADING)).show(ui);
    ran = option_rows(Group::Scope, false, &checks, ui).or(ran);
    Divider::horizontal().show(ui);
    let size = [
        action(tl!("Mark Size Reference"), "select.markSizeReference", true),
        action(tl!("Clear Size Reference"), "select.clearSizeReference", checks.snaps_to_marked_size),
    ];
    command_rows(ui, &size).or(ran)
}

/// The Control bar's isolation action: icon, name and command. In isolation mode it is Exit Isolation Mode,
/// except while a pattern is edited (the isolation bar's Done and Cancel end that), and Exit Symbol Editing Mode
/// while a symbol's art is the isolated layer. Otherwise, with one object selected that
/// [`vectorcraft_tools::select::isolates`], it is Isolate Selected Object, which also isolates a
/// path inside a group that Direct Selection selected. An envelope's contents get no button: the
/// envelope's Edit Envelope and Edit Contents buttons show instead.
fn isolation_action(app: &VectorcraftApp) -> Option<(&'static str, &'static str, &'static str)> {
    let st = app.session.active()?;
    if st.isolation.is_some() {
        if st.doc.pattern_edit.is_some() {
            return None;
        }
        return Some(if st.doc.symbol_edit.as_ref().is_some_and(|e| st.isolation == Some(e.layer)) {
            ("chevron-left", tl!("Exit Symbol Editing Mode"), "symbol.exitEditing")
        } else {
            ("chevron-left", tl!("Exit Isolation Mode"), "object.exitIsolation")
        });
    }
    let [one] = st.selection.objects[..] else { return None };
    let isolates =
        st.doc.node(one).is_some_and(|n| vectorcraft_tools::select::isolates(&n.kind)) && vectorcraft_doc::live::envelope_of(&st.doc, one).is_none();
    isolates.then_some(("dc-isolate", tl!("Isolate Selected Object"), "object.isolate"))
}

/// The Control bar's isolation button ([`isolation_action`]).
fn isolation_button(app: &mut VectorcraftApp, ui: &mut Ui) {
    let Some((icon, name, id)) = isolation_action(app) else { return };
    let mut clicked = false;
    group(ui, rank::GROUP, |ui| clicked |= IconButton::new(IconId::new(icon)).label(name).show(ui).clicked());
    if clicked {
        crate::menus::invoke(app, id, json!({}));
    }
}

/// The Control bar's Transform Each switch (`object.transformEachByKey`), shown for the selections of several objects that
/// [`TransformEach::of`] names. It looks pressed while it is on and a key object is set. Without a key object, a click
/// makes the topmost object the key object and turns the switch on. The Transform panel and the Properties panel have it
/// as a check box ([`crate::panels::transform::transform_each_check`]).
fn transform_each_switch(app: &mut VectorcraftApp, ui: &mut Ui, type_groups: bool) {
    const ICON: &str = "dc-transform-each";
    let Some(shown) = TransformEach::of(app) else { return };
    match shown {
        TransformEach::Keyed { on } => group(ui, rank::EDIT_MODE, |ui| {
            let button = IconButton::command(IconId::new(ICON), TRANSFORM_EACH_BY_KEY).label(tl!("Transform Each"));
            button.tooltip(shown.tip()).selected(on).show(ui);
        }),
        TransformEach::Unkeyed(_) => {
            let mut clicked = false;
            group(ui, unkeyed_transform_each_rank(app, type_groups), |ui| {
                let button = IconButton::new(IconId::new(ICON)).label(tl!("Transform Each"));
                clicked |= button.tooltip(shown.tip()).selected(false).show(ui).clicked();
            });
            if clicked {
                shown.turn(app, true);
            }
        }
    }
}

/// The command of [`transform_each_switch`].
const TRANSFORM_EACH_BY_KEY: &str = "object.transformEachByKey";

/// The Control bar's Global Edit Options dropdown, shown while `select.globalEdit` can run. The help
/// page places the options in the Control panel as well as in Properties
/// (<https://helpx.adobe.com/illustrator/desktop/manage-objects/edit-objects/edit-similar-objects.html>).
/// It opens the Properties panel's Global Edit Options, which set the same session options, and is
/// off and closed while Global Edit is on, as that panel's dropdown is.
fn global_edit_options(app: &mut VectorcraftApp, ui: &mut Ui) {
    if !crate::menus::enabled(app, "select.globalEdit") {
        return;
    }
    let on = app.session.active().is_some_and(|d| d.global_edit.is_some());
    let label = tl!("Global Edit Options");
    ranked(ui, rank::DETAIL, |ui| {
        let options = IconButton::new(IconId::new("chevron-down")).label(label).enabled(!on).show(ui);
        // Properties' popover with the bar's own flag: closed while Global Edit is on, and it stays closed after.
        let mut open = app.ui.bar_popovers.global_edit;
        crate::panels::properties::global_edit_popover(app, ui, &options.response, &mut open);
        app.ui.bar_popovers.global_edit = open;
        note_popover_opener(app, ui, BarOpener::GlobalEdit);
    });
}

/// A control of the Control bar whose popover's open state the app keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BarOpener {
    /// The Fill or Stroke chip with this response id, the one its open palette keeps.
    PaintChip(egui::Id),
    /// The "Stroke:" link.
    Stroke,
    /// The "Opacity:" link.
    Opacity,
    /// The Global Edit Options dropdown.
    GlobalEdit,
    /// The Transform link.
    Transform,
}

/// The open popovers of the Control bar, and which of the controls that open them the bar drew in this pass.
/// `UiState::paint_popover` holds the Fill and Stroke chips' popover, and the Transform panel's state the Transform
/// link's.
#[derive(Clone, Debug, Default)]
pub(crate) struct BarPopovers {
    /// The Stroke panel is open under the "Stroke:" link.
    pub(crate) stroke: bool,
    /// The Transparency panel is open under the "Opacity:" link.
    pub(crate) transparency: bool,
    /// The Global Edit Options are open.
    pub(crate) global_edit: bool,
    /// Whether the bar last ran floating.
    floating: bool,
    /// The controls drawn in this pass.
    drawn: Vec<BarOpener>,
    /// The bar ran in this pass to be drawn.
    ran: bool,
    /// The bar ran in this pass to be measured.
    measured: bool,
}

impl BarPopovers {
    /// Whether a popover kept here is open.
    fn any_open(&self) -> bool {
        self.stroke || self.transparency || self.global_edit
    }
}

/// Notes that the Control bar draws `opener` in this pass. A run that only measures the bar notes nothing: it also runs
/// the members that a narrow bar leaves out.
pub(crate) fn note_popover_opener(app: &mut VectorcraftApp, ui: &Ui, opener: BarOpener) {
    let drawn = &mut app.ui.bar_popovers.drawn;
    if !crate::panels::measuring(ui) && !drawn.contains(&opener) {
        drawn.push(opener);
    }
}

/// Closes each popover of the Control bar whose control the bar did not draw in this pass: the bar is hidden or too
/// narrow for the control, or the selection, the tool or the bar's panel menu took the control away. A popover left
/// open would open again with its control. Runs after the shell's pass. A pass that only measured the bar closes
/// nothing here. While one of these popovers is open the bar's slot runs in every pass ([`control_version`]), so a bar on
/// screen always notes its controls.
pub(crate) fn close_hidden_bar_popovers(app: &mut VectorcraftApp) {
    let popovers = &mut app.ui.bar_popovers;
    let drawn = std::mem::take(&mut popovers.drawn);
    let (ran, measured) = (std::mem::take(&mut popovers.ran), std::mem::take(&mut popovers.measured));
    if measured && !ran {
        return;
    }
    let shows = |opener| drawn.contains(&opener);
    popovers.stroke &= shows(BarOpener::Stroke);
    popovers.transparency &= shows(BarOpener::Opacity);
    popovers.global_edit &= shows(BarOpener::GlobalEdit);
    app.ui.transform_panel.popover &= shows(BarOpener::Transform);
    crate::panels::close_hidden_bar_palette(app, |chip| shows(BarOpener::PaintChip(chip)));
}

/// The Control bar's Fill and Stroke group: the fill and stroke chips, the Stroke link with the weight, and
/// the width profile. A narrow bar leaves out the width profile first, then the Stroke link with the weight,
/// then the two chips.
fn fill_and_stroke(app: &mut VectorcraftApp, ui: &mut Ui) {
    let shown_stroke = crate::panels::current_stroke(app);
    let mixed = crate::panels::stroke_mixed(app, ui.ctx());
    let weight = stroke_panel::shown_weight(app, shown_stroke.as_ref(), &mixed);
    group(ui, rank::GROUP, |ui| {
        crate::panels::paint_chip(app, ui, false);
        crate::panels::paint_chip(app, ui, true);
    });
    ranked(ui, rank::GROUP, |ui| {
        stroke_panel::link_field(app, ui, tl!("Stroke:"), weight);
    });
    ranked(ui, rank::DETAIL, |ui| stroke_panel::profile_select(app, ui));
}

/// The Control bar's Opacity group: its link, which opens the Transparency panel in a popover anchored to it
/// and scrubs the field, and the field, showing `opacity`. Only a selection takes the edit. The popover's body is a
/// dock column wide, as the docked panel is.
fn opacity_field(app: &mut VectorcraftApp, ui: &mut Ui, opacity: f32, selected: bool) {
    let label = tl!("Opacity:");
    let (mut link, mut edit) = (false, None);
    let target = crate::panels::transparency_target(app);
    group(ui, rank::OPACITY, |ui| {
        let field = Field::new(label).side(SideLabel::new().link().scrub(true)).show(ui, |ui, _| {
            let number = NumberField::new(label, Bind::given(Some(f64::from(opacity) * 100.0)))
                .enabled(selected)
                .range(0.0..=100.0)
                .unit("%")
                .scrub_by_label()
                .edit_target(&target)
                .show(ui);
            link |= number.link;
            keep_events(&mut edit, number.edit);
        });
        let mut open = app.ui.bar_popovers.transparency;
        if link {
            open = !open;
        }
        Popover::new(tl!("Transparency"), Bind::bound(&mut open)).opened_by(&field.output).show(ui, |ui, _| {
            Stack::new().width(LeastWidth::DockColumn).show(ui, |ui, _| crate::panels::popup_view::show(app, ui, crate::panels::transparency::show));
        });
        app.ui.bar_popovers.transparency = open;
        note_popover_opener(app, ui, BarOpener::Opacity);
    });
    if let Some(edit) = edit {
        crate::panels::transparency::apply_opacity(app, &edit, selected);
    }
}

/// The Control bar's Graphic Style group for a selection: the Style link and chip, then Recolor Artwork and
/// Global Edit Options. A narrow bar leaves out Global Edit Options first, then Recolor Artwork, then the Style
/// link with its chip.
fn style_group(app: &mut VectorcraftApp, ui: &mut Ui) {
    ranked(ui, rank::GROUP, |ui| crate::panels::graphic_styles::style_control(app, ui));
    // Recolor Artwork, when the selection has colours to recolour.
    let colored = app.session.active().is_some_and(|st| crate::canvas::has_colors(&st.doc, &st.selection.objects));
    if colored {
        let mut recolor = false;
        ranked(ui, rank::DETAIL, |ui| recolor |= IconButton::new(IconId::new("palette")).label(tl!("Recolor Artwork")).show(ui).clicked());
        if recolor {
            crate::menus::invoke(app, "ui.recolorDialog", json!({}));
        }
    }
    global_edit_options(app, ui);
}

/// The label of each attribute of [`vectorcraft_engine::cmd::SIMILAR`] in the Select Similar Options
/// menu, translated.
fn similar_label(by: &str) -> &'static str {
    match by {
        "all" => tl!("All"),
        "fillColor" => tl!("Fill Color"),
        "fillAndStroke" => tl!("Fill & Stroke"),
        "strokeColor" => tl!("Stroke Color"),
        "strokeWeight" => tl!("Stroke Weight"),
        "opacity" => tl!("Opacity"),
        "blendingMode" => tl!("Blending Mode"),
        "appearance" => tl!("Appearance"),
        "graphicStyle" => tl!("Graphic Style"),
        "shapeType" => tl!("Shape"),
        _ => tl!("Symbol Instance"),
    }
}

/// The Control bar's Select Similar Objects button and, beside it, the Select Similar Options menu
/// (<https://help.adobe.com/archive/en_US/illustrator/cs5/illustrator_cs5_help.pdf#page=165>). The
/// button runs `select.similar`, which selects the objects like the first selected one by the
/// attribute kept for the session; a menu item runs it by that item's attribute, which is kept from
/// then on, and the kept one is checked. Both are off while `select.similar` cannot run. They show
/// together at the right end of the bar while something is selected and the panel menu has Object
/// Options on, and are the first members a narrow bar leaves out.
fn trailing_select_similar(app: &mut VectorcraftApp, ui: &mut Ui) {
    let selected = app.session.active().is_some_and(|st| !st.selection.objects.is_empty());
    if !selected || !group_on(app, "objectOptions") {
        return;
    }
    let enabled = crate::menus::enabled(app, "select.similar");
    let kept: Vec<(&str, bool)> = vectorcraft_engine::cmd::SIMILAR.iter().map(|entry| (entry.0, app.session.select_similar == entry.0)).collect();
    let mut params = None;
    group(ui, rank::SELECT_SIMILAR, |ui| {
        if IconButton::new(IconId::new("copy")).label(tl!("Select Similar Objects")).enabled(enabled).show(ui).clicked() {
            params = Some(json!({}));
        }
        let label = tl!("Select Similar Options");
        let options = IconButton::new(IconId::new("chevron-down")).label(label).enabled(enabled).popup(PopupKind::Menu).show(ui);
        Menu::new(label).opened_by(&options, Trigger::Click).show(ui, |ui, _| {
            for &(by, on) in &kept {
                // A menu row reads `&` as its mnemonic marker: `&&` is the character.
                if MenuItem::new(similar_label(by).replace('&', "&&")).check(on).show(ui).ran {
                    params = Some(json!({ "by": by }));
                }
            }
        });
    });
    if let Some(params) = params {
        crate::menus::invoke(app, "select.similar", params);
    }
}

/// The places the Control bar goes to (`window.control.dock {edge}`): docked to the top or the
/// bottom of the window, or floating over it.
pub const CONTROL_BAR_EDGES: [&str; 3] = ["top", "bottom", "float"];

/// The entry of [`CONTROL_BAR_EDGES`] the Control bar is at in `ui`.
pub fn control_bar_placement(ui: &crate::state::UiState) -> &'static str {
    CONTROL_BAR_EDGES[if ui.control_bar_floating { 2 } else { usize::from(ui.control_bar_bottom) }]
}

/// Where the Control bar sits, as the shell's options slot takes it.
pub(crate) fn control_bar_place(ui: &crate::state::UiState) -> OptionsBarPlace {
    OptionsBarPlace::new(ui.control_bar_bottom, ui.control_bar_floating, ui.control_bar_float_pos)
}

/// Keeps the place the shell moved the Control bar to in the pass it drew at `drawn`; `place` equal to `drawn` is no move,
/// and leaves a place that a command set during the pass (`window.control.dock`, a workspace) as it is. Floating keeps
/// the edge and docking keeps the floating corner, as `window.control.dock` does; a corner that is not finite counts as
/// unset. A bar that moved during the pass shows at its new place in the next one, which this asks for.
pub(crate) fn keep_control_bar_place(ui: &mut crate::state::UiState, ctx: &egui::Context, drawn: OptionsBarPlace, place: OptionsBarPlace) {
    if place != drawn {
        ui.control_bar_bottom = place.bottom;
        ui.control_bar_floating = place.floating;
        ui.control_bar_float_pos = place.at.filter(|at| at.iter().all(|v| v.is_finite()));
    }
    if control_bar_place(ui) != drawn {
        ctx.request_repaint();
    }
}

/// The groups of the Control bar's options that its panel menu turns on or off
/// (`window.control.options {group, visible?}`), by id, in the menu's order. Every group is on
/// until it is turned off. A group that is off stays out of the bar even while its tool or object
/// is selected; one that is on still shows only while the selection or the tool calls for it.
pub const CONTROL_BAR_GROUPS: [&str; 15] = [
    "snapping",
    "anchors",
    "toolOptions",
    "objectOptions",
    "imageOptions",
    "fillStroke",
    "opacity",
    "graphicStyle",
    "character",
    "paragraph",
    "verticalAlignment",
    "alignDistribute",
    "transform",
    "artboardOptions",
    "documentOptions",
];

/// The panel menu's label for group `group` of [`CONTROL_BAR_GROUPS`], translated.
fn group_label(group: &str) -> &'static str {
    match group {
        "snapping" => tl!("Snapping"),
        "anchors" => tl!("Anchor Points"),
        "toolOptions" => tl!("Tool Options"),
        "objectOptions" => tl!("Object Options"),
        "imageOptions" => tl!("Image Options"),
        "fillStroke" => tl!("Fill and Stroke"),
        "opacity" => tl!("Opacity"),
        "graphicStyle" => tl!("Graphic Style"),
        "character" => tl!("Character"),
        "paragraph" => tl!("Paragraph"),
        "verticalAlignment" => tl!("Vertical Text Alignment"),
        "alignDistribute" => tl!("Align and Distribute"),
        "transform" => tl!("Transform"),
        "artboardOptions" => tl!("Artboard Options"),
        _ => tl!("Document Options"),
    }
}

/// Whether group `group` of [`CONTROL_BAR_GROUPS`] is on, so its controls may show in the bar.
pub(crate) fn group_on(app: &VectorcraftApp, group: &str) -> bool {
    !app.ui.control_bar_hidden_groups.contains(group)
}

/// Reads the groups of [`CONTROL_BAR_GROUPS`] that are off, as kept in the preferences and in a
/// workspace. Ids the list does not hold are dropped, and a value that is not a list of strings
/// reads as no group off, so every group shows.
pub fn read_hidden_groups<'de, D: serde::Deserializer<'de>>(d: D) -> Result<std::collections::BTreeSet<String>, D::Error> {
    let value = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
    let ids = value.as_array().into_iter().flatten().filter_map(serde_json::Value::as_str);
    Ok(ids.filter(|id| CONTROL_BAR_GROUPS.contains(id)).map(str::to_string).collect())
}

/// The rows of the panel menu: an item for each group of [`CONTROL_BAR_GROUPS`], checked while the group is
/// on, then Dock to Top and Dock to Bottom, the edge the bar is docked to checked, and neither while it floats.
fn panel_menu_rows(app: &VectorcraftApp) -> [Vec<CommandRow>; 2] {
    let groups = CONTROL_BAR_GROUPS
        .iter()
        .map(|&group| CommandRow {
            label: group_label(group),
            check: Some(group_on(app, group)),
            enabled: true,
            id: "window.control.options",
            params: json!({ "group": group }),
        })
        .collect();
    let placed = control_bar_placement(&app.ui);
    let docks = [tl!("Dock to Top"), tl!("Dock to Bottom")]
        .into_iter()
        .zip(CONTROL_BAR_EDGES)
        .map(|(label, edge)| CommandRow {
            label,
            check: Some(placed == edge),
            enabled: true,
            id: "window.control.dock",
            params: json!({ "edge": edge }),
        })
        .collect();
    [groups, docks]
}

/// The ≡ button at the bar's reading end and its menu; `picked` takes the command of the row that ran.
fn panel_menu(ui: &mut Ui, rows: &[Vec<CommandRow>; 2], picked: &mut Option<(&'static str, Value)>) {
    let button = IconButton::new(IconId::new("menu")).label(tl!("Panel menu")).popup(PopupKind::Menu).show(ui);
    Menu::new(tl!("Control")).opened_by(&button, Trigger::Click).show(ui, |ui, _| {
        for (i, section) in rows.iter().enumerate() {
            if i > 0 {
                Divider::horizontal().show(ui);
            }
            if let Some(ran) = command_rows(ui, section) {
                *picked = Some(ran);
            }
        }
    });
}

/// The Control bar's name for the selection when it is not the appearance summary's: the Artboard tool's, the
/// anchor point's, an image's (the flag is true: its label is a link) or an Image Trace object's.
fn object_name(app: &VectorcraftApp, anchors: AnchorControls) -> Option<(&'static str, bool)> {
    if app.session.tool_id() == "artboard" {
        return Some((tl!("Artboard"), false));
    }
    let st = app.session.active()?;
    let [one] = st.selection.objects[..] else { return None };
    let node = st.doc.node(one)?;
    if anchors != AnchorControls::None {
        return Some((tl!("Anchor Point"), false));
    }
    match &node.kind {
        NodeKind::Image(im) => Some(if im.link.is_some() { (tl!("Linked File"), true) } else { (tl!("Embedded"), true) }),
        _ if crate::panels::image_trace::is_trace(node) => Some((tl!("Image Tracing"), false)),
        _ => None,
    }
}

/// Hover tooltip listing the selection's anchor point, closed path, and open path counts
/// (omitting any zero count), or `None` when the selection contains no paths (#15449).
fn selection_counts_tooltip(counts: crate::panels::appearance::PathCounts) -> Option<String> {
    let mut lines = Vec::with_capacity(3);
    if counts.anchors > 0 {
        let count = counts.anchors.to_string();
        lines.push(crate::i18n::fmt(tl!("Anchor Points: {count}"), &[("count", &count)]));
    }
    if counts.closed_paths > 0 {
        let count = counts.closed_paths.to_string();
        lines.push(crate::i18n::fmt(tl!("Closed Paths: {count}"), &[("count", &count)]));
    }
    if counts.open_paths > 0 {
        let count = counts.open_paths.to_string();
        lines.push(crate::i18n::fmt(tl!("Open Paths: {count}"), &[("count", &count)]));
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// The Control bar's object label, `label`. For one selected image (`image`: Linked File or Embedded) it is a
/// link, and a click opens the Links panel on the image with its Link Info.
fn object_label(app: &mut VectorcraftApp, ui: &mut Ui, label: Label, tooltip: Option<String>, image: bool) {
    if !image {
        let mut text = Text::new(label).elide(Elide::End);
        if let Some(tip) = tooltip {
            text = text.tooltip(tip);
        }
        text.show(ui);
    } else {
        let mut link = crate::panels::option_link(label);
        if let Some(tip) = tooltip {
            link = link.tooltip(tip);
        }
        if link.show(ui).clicked() {
            crate::panels::links::show_selected_image(app, ui.ctx());
        }
    }
}

/// The Control bar's members, after its grip, in the order of the bar.
fn members(app: &mut VectorcraftApp, ui: &mut Ui) {
    BarGrip::new().show(ui);
    let Some(st) = app.session.active() else {
        Text::new(tl!("No Document")).shade(Shade::Muted).show(ui);
        return;
    };
    let count = st.selection.objects.len();
    let has_first = st.selection.objects.first().is_some_and(|id| st.doc.node(*id).is_some());
    let show_count = app.session.prefs.show_selection_count_in_control_bar;
    if group_on(app, "snapping") {
        snapping_menus(app, ui);
    }
    let anchors = anchor_controls(app);
    let summary = crate::panels::appearance::summary(app);
    let tooltip = if show_count && app.session.tool_id() != "artboard" {
        summary.as_deref().and_then(|s| selection_counts_tooltip(s.path_counts(app)))
    } else {
        None
    };
    let (label, image): (Label, bool) = match object_name(app, anchors) {
        Some((name, image)) => (name.into(), image),
        None => {
            let name = tl!(summary.as_deref().map_or("No Selection", |s| s.label));
            let selected = summary.as_deref().map_or(0, |s| s.count);
            if show_count && selected > 1 {
                let count = selected.to_string();
                (crate::i18n::fmt(tl!("({count}) {name}"), &[("count", &count), ("name", name)]).into(), false)
            } else {
                (name.into(), false)
            }
        }
    };
    object_label(app, ui, label, tooltip, image);
    // With the Artboard tool in use, the bar shows the active artboard's controls in place
    // of the object controls.
    let (artboard_options, transform) = (group_on(app, "artboardOptions"), group_on(app, "transform"));
    if crate::panels::artboards::control_bar(app, ui, artboard_options, transform) {
        if group_on(app, "alignDistribute") {
            group(ui, rank::GROUP, |ui| crate::panels::align::control_bar_strip(app, ui));
        }
        return;
    }
    let anchor_group = anchors != AnchorControls::None && group_on(app, "anchors");
    if anchor_group {
        group(ui, rank::GROUP, |ui| {
            anchor_buttons(app, ui, anchors);
            if anchors == AnchorControls::All {
                interpolate_switch(app, ui);
            }
        });
    }
    if app.session.tool_id() == "directSelection" && group_on(app, "toolOptions") {
        point_options_menu(app, ui);
    }
    if anchor_group {
        corner_radius(app, ui);
    }
    let object_options = group_on(app, "objectOptions");
    if object_options {
        isolation_button(app, ui);
    }
    // An image, a placed document or an Image Trace object shows its own controls in place of
    // Fill and Stroke, and leaves Fill and Stroke out while the Image Options group is off too.
    let image = if group_on(app, "imageOptions") {
        crate::place::control_bar_details(app, ui) || crate::panels::image_trace::control_bar(app, ui)
    } else {
        crate::place::selected_file(app).is_some() || crate::panels::image_trace::selected_trace(app).is_some()
    };
    if group_on(app, "toolOptions") {
        crate::toolbar::control_bar_options(app, ui);
    }
    if object_options {
        crate::dialogs::envelope::control_bar(app, ui);
        crate::panels::symbols::control_bar(app, ui);
    }
    if !image && group_on(app, "fillStroke") {
        fill_and_stroke(app, ui);
    }
    if group_on(app, "opacity") {
        let transparency = has_first.then(|| crate::panels::bar_transparency(app, ui.ctx())).flatten();
        let opacity = transparency.map_or(1.0, |t| t.0);
        opacity_field(app, ui, opacity, count > 0 && transparency.is_some());
    }
    if group_on(app, "graphicStyle") && count > 0 {
        style_group(app, ui);
    }
    let (character, paragraph) = (group_on(app, "character"), group_on(app, "paragraph"));
    let typed = (character || paragraph) && crate::panels::character::text_style(app).is_some();
    // With a Type tool and no type selected, the Character group shows the settings new type gets.
    let type_tool = crate::canvas::task_bar::TYPE_TOOLS.contains(&app.session.tool_id());
    let new_type = character && !typed && type_tool && crate::panels::character::sets_new_type(app);
    if (typed && character) || new_type {
        ranked(ui, rank::TYPE, |ui| {
            crate::panels::character::control_bar(app, ui);
        });
    }
    if typed && paragraph {
        // The Paragraph group ranks its link and its Align buttons as two members, so the buttons leave first.
        crate::panels::paragraph::control_bar(app, ui);
    }
    let vertical = group_on(app, "verticalAlignment") && crate::panels::properties::vertical_align::shown(app).is_some();
    if vertical {
        group(ui, rank::TYPE, |ui| {
            crate::panels::properties::vertical_align::buttons(app, ui);
        });
    }
    if count == 0 {
        if group_on(app, "documentOptions") {
            document_buttons(app, ui);
        }
        return;
    }
    let type_groups = typed || new_type || vertical;
    if group_on(app, "alignDistribute") {
        // After the type groups, the Align buttons take their rank and, coming last, leave first.
        let rank = if type_groups { rank::TYPE } else { rank::GROUP };
        group(ui, rank, |ui| crate::panels::align::control_bar_strip(app, ui));
    }
    // After Align To, which sets the key object.
    if object_options {
        transform_each_switch(app, ui, type_groups);
    }
    if transform {
        // The Transform link opens the whole panel. The three inline groups keep their visual order as space changes.
        Divider::vertical().show(ui);
        crate::panels::transform::link(app, ui);
        if app.selection_box().is_some() {
            let [mut reference, mut position, mut size] = [TransformGroups::NONE; 3];
            reference.reference = true;
            position.position = true;
            size.size = true;
            let [reference_rank, position_rank, size_rank] = transform_ranks(app, type_groups);
            let groups = [
                ("transform-reference", reference_rank, reference),
                ("transform-position", position_rank, position),
                ("transform-size", size_rank, size),
            ];
            for (id, rank, group) in groups {
                Row::new().id_salt(id).fit_rank(rank).show(ui, |ui, _| {
                    crate::panels::transform::object_bar_fields(app, ui, group);
                });
            }
            // The tools that show the box as one to scale and turn the selection by.
            if matches!(app.session.tool_id(), "selection" | "freeTransform") {
                Row::new().id_salt("transform-square-box").fit_rank(rank::SQUARE_BOX).show(ui, |ui, _| {
                    crate::panels::transform::square_box_button(app, ui);
                });
            }
        }
    }
    // Select Similar Objects comes last: only Keep Bounding Box Square to the Page leaves a narrow bar before it.
    trailing_select_similar(app, ui);
}

/// The Document Setup and Preferences buttons, shown with nothing selected: a narrow bar leaves Document
/// Setup out first.
fn document_buttons(app: &mut VectorcraftApp, ui: &mut Ui) {
    let (mut setup, mut preferences) = (false, false);
    group(ui, rank::DETAIL, |ui| setup |= Button::new(tl!("Document Setup")).show(ui).clicked());
    ranked(ui, rank::GROUP, |ui| preferences |= Button::new(tl!("Preferences")).show(ui).clicked());
    if setup {
        crate::panels::run_or_report(app, "file.documentSetup", json!({}));
    }
    if preferences {
        crate::panels::run_or_report(app, "edit.preferences", json!({}));
    }
}

/// The Control slot's current inputs for ordinary path and document controls. Delegated
/// image, text, add-on and special editing controls can own state outside these inputs.
pub(crate) fn control_version(app: &VectorcraftApp, ctx: &egui::Context) -> Option<u64> {
    use crate::dock::inputs;

    let placement = control_bar_placement(&app.ui);
    let groups = &app.ui.control_bar_hidden_groups;
    let show_count = app.session.prefs.show_selection_count_in_control_bar;
    let rules = crate::theme::panel_rules(&app.session.prefs);
    let Some(st) = app.session.active() else {
        return Some(inputs::generation(ctx, "control-empty-slot", (placement, groups.clone(), rules, crate::i18n::current())));
    };
    let session = &app.session;
    let tool = session.tool_id();
    if !matches!(tool, "selection" | "directSelection" | vectorcraft_tools::shared::ID | "circle" | "selectByPath")
        || session.tool_editing()
        || session.tool_waiting()
        || !app.placing.pending.is_empty()
        || st.doc.pattern_edit.is_some()
        || st.doc.mask_edit.is_some()
        || st.doc.symbol_edit.is_some()
        || st.isolation.is_some()
    {
        return None;
    }
    match st.selection.objects.as_slice() {
        [] => {}
        [id] if st.doc.node(*id).is_some_and(|node| matches!(node.kind, NodeKind::Path { .. }) && !crate::panels::image_trace::is_trace(node)) => {}
        _ => return None,
    }
    // Keep the slot's scope while an ordinary field is editing. A fresh version on each
    // active pass lets it continue processing the gesture and its preview in that scope.
    let editing = session.in_interaction()
        || session.tool_busy()
        || st.undo_group.is_some()
        || !app.edit_scopes.is_empty()
        || !app.edit_previews.is_empty()
        || app.ui.paint_popover.is_some()
        || app.ui.bar_popovers.any_open()
        || app.ui.properties_panel.bar_tool_draft.is_some()
        || crate::panels::transform::memo_pending(app, ctx);
    let live = editing.then(|| ctx.cumulative_pass_nr());
    // This group owns a pass-scoped style popover and reads a private thumbnail preview
    // choice. Keep it live along with its Global Edit Options close handling.
    if !st.selection.objects.is_empty() && group_on(app, "graphicStyle") {
        return None;
    }
    Some(inputs::generation(
        ctx,
        "control-slot",
        (
            (st.uid, st.revision, st.reverts),
            (placement, groups.clone(), show_count, rules, ctx.input(|input| input.modifiers)),
            (tool, inputs::tool_options(app, ctx), session.select_similar, session.prefs.interpolate_control_points),
            inputs::editing(app, ctx),
            inputs::alignment(app),
            inputs::transform(app),
            (
                SnapChecks::of(app),
                crate::menus::point_options::states(&session.prefs),
                crate::menus::selection_options::states(&session.prefs),
                session.prefs.single_corner_radius,
                crate::icons::ToolIcons::of(&session.prefs),
                crate::i18n::current(),
            ),
            inputs::selection(app, ctx),
            (inputs::stroke_profiles(app, ctx), session.fill_active),
            (crate::panels::picture_key(), vectorcraft_text::layout_inputs()),
            (vectorcraft_render::effects::stroke::trim_key(), app.ui.paint_popover, live),
        ),
    ))
}

/// The Control bar (Window → Control), context-sensitive: the shell's options slot shows it docked to the top
/// or the bottom of the window, or floating over the body ([`control_bar_place`]). It starts with the grip that
/// moves it and ends with the panel menu; a bar too narrow for its members leaves them out by their [`rank`].
pub fn control_bar(app: &mut VectorcraftApp, ui: &mut Ui) {
    if crate::panels::measuring(ui) {
        app.ui.bar_popovers.measured = true;
    } else {
        app.ui.bar_popovers.ran = true;
    }
    let floating = control_bar_place(&app.ui).floating;
    if app.ui.bar_popovers.floating != floating {
        // The bar left the window's edge or docked: the popovers opened from it before close, as when it is hidden.
        let popovers = &mut app.ui.bar_popovers;
        popovers.floating = floating;
        (popovers.stroke, popovers.transparency, popovers.global_edit) = (false, false, false);
        app.ui.transform_panel.popover = false;
        crate::panels::close_hidden_bar_palette(app, |_| false);
    }
    let menu_rows = panel_menu_rows(app);
    let mut picked = None;
    // PLAN: Crop Image's Apply and Cancel are `Bar::commit_cancel`, but chrome-w10's `control_bar_options(app, ui)`
    // takes no bar to put them on; chrome-w10 draws them as members.
    let rules = crate::theme::panel_rules(&app.session.prefs);
    let mut bar = Bar::new(tl!("Control"), BarKind::Options).gap(Gap::Tight).rules(rules).trailing(|ui, _| panel_menu(ui, &menu_rows, &mut picked));
    if floating {
        bar = bar.surface(SurfaceKind::Floating);
    }
    bar.show(ui, |ui, _| members(app, ui));
    if let Some((id, params)) = picked {
        crate::menus::invoke(app, id, params);
    }
}
