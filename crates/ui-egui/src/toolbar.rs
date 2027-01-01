//! The Tools panel. Default: Illustrator 2026's categorized single-column toolbar (Select, Shapes,
//! Draw, Modify, Type, Navigate, Color). Window → Toolbars → Advanced shows every tool group; the
//! double arrow at the top (or Window → Toolbars → Double Column, `window.toolbarColumns`) lays the
//! tools out in one or two columns.
//! Bottom: fill/stroke proxy, colour/gradient/none, drawing modes, screen mode, Search and Edit
//! Toolbar. Edit opens the native All Tools drawer (`edit_toolbar`).
//!
//! The dock draws the rail ([`rail_view`]) for the Tools panel, for each toolbar made with New
//! Toolbar and for each group torn off either of them (a `strip:` panel).

use craft::behavior::dock::{Action, DockEdge};
use craft::behavior::geometry::BoxState;
use craft::behavior::overlay::Side;
use craft::behavior::{EditEvent, IconId, Mixed};
use craft::color_ui::ui::{PaintChip, PaintChipSize};
use craft::draw::ui::transform::{TransformField, TransformFields, TransformGroups, TransformRow, TransformSource};
use craft::ui::buttons::{Button, ControlPlace, IconButton, PopupMark, RibbonLook, ToggleButton};
use craft::ui::choice::Checkbox;
use craft::ui::contract::{
    Bind, BodyCx, Entry, Gap, MemoKey, MemoProps, MemoView, Outbox, PanelRules, PopupKind, Props as _, Show as _, ShowContainer as _, TooltipSpec,
    Tracked, Trigger,
};
use craft::ui::display::Divider;
use craft::ui::docking::{DockGrid, DockSizes, GroupAt};
use craft::ui::form::Field;
use craft::ui::layout_components::Row;
use craft::ui::menu::{Menu, MenuItem};
use craft::ui::pickers::{Anchor9, Select};
use craft::ui::rails::{LastUsed, RailDensity, RailFooter, RailTool, SlotId, ToolRail, ToolSlot};
use craft::ui::runtime::commands::{self, CommandRef};
use craft::ui::runtime::env::{Env, with_env, with_values};
use craft::ui::style::{StyleCx, Variant};
use craft::ui::text::{NumberField, RangeAlert};
use craft_geom::Point;
use egui::{Pos2, Ui, Vec2};
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_tools::{Mods, TOOL_GROUPS, ToolInfo, ToolKey, tool_info};

use crate::VectorcraftApp;
use crate::paint_preview::well_paint;
use crate::panels::learn::locate::{self, Home};
use crate::state::{CustomToolbar, UiState};

/// The Tools panel's key in the dock layout.
pub(crate) const TOOLS: &str = "tools";

/// What a rail draws the tools of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Owner {
    /// The Tools panel.
    Tools,
    /// The toolbar made with New Toolbar with this id.
    Toolbar(u32),
    /// The group of the owner whose first tool is the string, torn off as its own panel.
    Strip(Box<Owner>, String),
}

impl Owner {
    /// The part of a `strip:` key that names the toolbar the strip was torn off.
    fn part(&self) -> String {
        match self {
            Owner::Tools => TOOLS.to_string(),
            Owner::Toolbar(id) => id.to_string(),
            Owner::Strip(parent, _) => parent.part(),
        }
    }

    /// The owner's panel key in the dock layout.
    pub(crate) fn panel(&self) -> String {
        match self {
            Owner::Tools => TOOLS.to_string(),
            Owner::Toolbar(id) => format!("toolbar:{id}"),
            Owner::Strip(parent, first) => strip_id(parent, first),
        }
    }

    /// The name of the owner's rail and of its panel in the dock: a toolbar made with New Toolbar has its own, which
    /// `toolbar` gives for its id, and a strip has its group's, such as Pen Tool Group after the group's first tool. The
    /// bar that drags a strip is a button with this name, so it differs from the names of the strip's tool buttons.
    /// `None` for a toolbar that is gone. A strip whose key names no tool has the name of the toolbar it was torn off.
    pub(crate) fn name(&self, toolbar: &impl Fn(u32) -> Option<String>) -> Option<String> {
        match self {
            Owner::Tools => Some(tl!("Tools").to_string()),
            Owner::Toolbar(id) => toolbar(*id),
            Owner::Strip(parent, first) => match tool_info(first) {
                Some(tool) => Some(crate::i18n::fmt(tl!("{tool} Group"), &[("tool", &crate::i18n::tool_name(crate::i18n::current(), tool))])),
                None => parent.name(toolbar),
            },
        }
    }
}

/// The panel key of the group of `owner` whose first tool is `first`, torn off.
pub(crate) fn strip_id(owner: &Owner, first: &str) -> String {
    format!("strip:{}:{first}", owner.part())
}

/// Whether the Tools panel is open (Window › Tools): the layout is the one store of it.
pub(crate) fn shown(ui: &UiState) -> bool {
    crate::panel_docking::layout_of(ui).contains(&TOOLS.to_owned())
}

/// Opens (back where it was) or closes the Tools panel; a refusal goes to the status bar.
pub(crate) fn set_shown(app: &mut VectorcraftApp, on: bool) {
    if !on {
        strips_follow(app, &Owner::Tools, false);
    }
    let done = if on {
        crate::panel_docking::reveal_panel(app, TOOLS).map(drop)
    } else {
        let ctx = app.ui_ctx.clone();
        crate::panel_docking::apply(app, ctx.as_ref(), vec![Action::close(TOOLS.to_owned())]).map(drop)
    };
    if let Err(e) = done {
        app.status(e);
    }
    if on {
        strips_follow(app, &Owner::Tools, true);
    }
}

/// The strips torn off the rail `owner` hide with it and reopen if their groups still qualify.
pub(crate) fn strips_follow(app: &mut VectorcraftApp, owner: &Owner, shown: bool) {
    let rail = owner.panel();
    if shown {
        let hidden = app.ui.strips_hidden_with.remove(&rail).unwrap_or_default();
        let held = held_strips(app, owner);
        for strip in hidden.into_iter().filter(|strip| held.contains(strip)) {
            if crate::panel_docking::layout_of(&app.ui).contains(&strip) {
                continue;
            }
            app.run("window.panel.dock", json!({ "panel": strip })).ok();
        }
        return;
    }
    let layout = crate::panel_docking::layout_of(&app.ui);
    let open: Vec<String> =
        groups_of(app, owner).iter().filter_map(|g| g.first()).map(|first| strip_id(owner, first)).filter(|id| layout.contains(id)).collect();
    if open.is_empty() {
        return;
    }
    let ctx = app.ui_ctx.clone();
    match crate::panel_docking::apply(app, ctx.as_ref(), open.iter().cloned().map(Action::close).collect()) {
        Ok(_) => {
            app.ui.strips_hidden_with.insert(rail, open);
        }
        Err(e) => app.status(e),
    }
}

/// Whether a strip torn off `owner` can show `group`: any group of the Tools panel, since Edit Toolbar leaves a strip
/// cut to one tool open, and a group of several tools of a toolbar made with New Toolbar.
fn holds_strip(owner: &Owner, group: &[&'static str]) -> bool {
    !matches!(owner, Owner::Toolbar(_)) || group.len() > 1
}

/// The strips of `owner` whose groups are in its toolbar now ([`holds_strip`]), open or not.
fn held_strips(app: &VectorcraftApp, owner: &Owner) -> Vec<String> {
    groups_of(app, owner).iter().filter(|g| holds_strip(owner, g)).filter_map(|g| g.first()).map(|first| strip_id(owner, first)).collect()
}

/// The strips torn off `owner` that are open in the layout, including those whose group has gone.
pub(crate) fn open_strips(app: &VectorcraftApp, owner: &Owner) -> Vec<String> {
    let prefix = strip_id(owner, "");
    crate::panel_docking::layout_of(&app.ui).panels().into_iter().filter(|p| p.starts_with(&prefix)).cloned().collect()
}

/// Close the open strips torn off `owner` whose group its toolbar no longer has ([`held_strips`]): such a strip would
/// draw no tools.
pub(crate) fn close_gone_strips(app: &mut VectorcraftApp, owner: &Owner) {
    let held = held_strips(app, owner);
    let ctx = app.ui_ctx.clone();
    let mut count = 0;
    for strip in open_strips(app, owner).into_iter().filter(|strip| !held.contains(strip)) {
        if let Ok(closed) = crate::panel_docking::apply(app, ctx.as_ref(), vec![Action::close(strip.clone())]) {
            if closed.is_empty() {
                app.dock_rt.pending_strip_closures.push(strip);
            }
            count += closed.len();
        }
    }
    announce_closed_strips(app, count);
}

/// Report in the status bar, a live region, that `count` strips closed because their group has gone; with none it
/// reports nothing. The status keeps the English text, which the status bar translates when it shows it.
pub(crate) fn announce_closed_strips(app: &mut VectorcraftApp, count: usize) {
    match count {
        0 => {}
        1 => app.status("Closed a tool strip whose group is no longer in the toolbar."),
        _ => app.status("Closed tool strips whose groups are no longer in the toolbar."),
    }
}

/// The Basic toolbar: (category, slots); each slot is a flyout group (first = default).
pub const BASIC: &[(&str, &[&[&str]])] = &[
    (
        "Select",
        &[
            &["selection"],
            &["directSelection", "groupSelection", vectorcraft_tools::shared::ID, "selectByPath"],
            &["lasso", "enclosingLasso", "polygonalLasso", "magicWand"],
        ],
    ),
    (
        "Shapes",
        &[
            &["rectangle", "roundedRectangle", "star", "lineSegment", "arc", "threePointArc", "spiral", "rectangularGrid", "polarGrid", "flare"],
            &["ellipse"],
            &["circle", "curvatureCircle"],
            &["polygon"],
        ],
    ),
    (
        "Draw",
        &[
            &["pencil", "shaper", "smooth", "pathEraser", "join"],
            &["eraser", "scissors", "knife", "trimAtCrossings", "mirrorCut", "lineCut", "rectCut"],
            &["paintbrush", "blobBrush"],
            &["pen", "addAnchor", "deleteAnchor", "anchorPoint", "quickPen", "smartPen"],
            &["curvature"],
        ],
    ),
    (
        "Modify",
        &[
            &["width", "warp", "twirl", "pucker", "bloat", "scallop", "crystallize", "wrinkle"],
            &["rotate", "reflect", "scale", "shear", "reshape", "freeTransform", "puppetWarp"],
            &["shapeBuilder", "livePaintBucket", "fillArea", "livePaintSelection", "blend"],
            &["dimension", "smartConnector"],
        ],
    ),
    ("Type", &[&["areaType", "typeOnPath", "verticalAreaType", "verticalTypeOnPath"], &["type", "verticalType", "touchType"]]),
    ("Navigate", &[&["zoom"], &["hand", "printTiling"], &["rotateView"]]),
    ("Color", &[&["gradient", "mesh"], &["eyedropper", "measure"]]),
];

/// A tool's name with every key that picks it in the window of `ctx`, as its button's tip shows it.
pub(crate) fn tip(ctx: &egui::Context, t: &ToolInfo) -> String {
    let name = crate::i18n::tool_name(crate::i18n::current(), t);
    crate::keymap::with_keys(&name, &commands::chords(ctx, &CommandRef::new(format!("tool:{}", t.id))))
}

/// Slots of the current layout, as Edit Toolbar left it: (category label for the first slot of a
/// category, tool ids).
pub(crate) fn slots(app: &VectorcraftApp) -> Vec<(Option<&'static str>, Vec<&'static str>)> {
    crate::edit_toolbar::edited_slots(app).unwrap_or_else(|| shipped_slots(app.ui.toolbar_advanced))
}

/// The slots of the Basic toolbar, or of the Advanced one, nobody edited: the tools of the installed
/// plug-ins end the slot of the tool whose group they join, and a toolbar without that tool has them
/// in its All Tools drawer only.
pub(crate) fn shipped_slots(advanced: bool) -> Vec<(Option<&'static str>, Vec<&'static str>)> {
    let mut slots: Vec<(Option<&'static str>, Vec<&'static str>)> = if advanced {
        TOOL_GROUPS.iter().map(|g| (None, g.iter().map(|t| t.id).collect())).collect()
    } else {
        BASIC.iter().flat_map(|(cat, ss)| ss.iter().enumerate().map(move |(i, s)| (if i == 0 { Some(*cat) } else { None }, s.to_vec()))).collect()
    };
    for (group, tool) in vectorcraft_tools::plugin_tool::joining() {
        if let Some((_, slot)) = slots.iter_mut().find(|(_, s)| s.contains(&group)) {
            slot.push(tool);
        }
    }
    slots
}

/// The slot a group of tools is in the rail's last-used memory: the index of its first tool in the
/// catalog, which stays put while the user edits the toolbar. The Circle tool's group counts as
/// coming right after the Ellipse tool, where its tools were before they had a group of their own,
/// so that saved slots keep their tools. The Shared Points tool, which joined a group in the middle
/// of the catalog, comes last for the same reason. A slot a plug-in's tool leads has an id made from the tool's
/// id, past the catalog's, installed or not. `None` for an id that names no tool.
pub(crate) fn saved_slot_id(first: &str) -> Option<SlotId> {
    if vectorcraft_tools::plugin_tool::plugin_id(first).is_some() {
        // FNV-1a, written out because the ids are saved and so must not change with the toolchain.
        let hash = first.bytes().fold(0x811c_9dc5_u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
        return Some((hash | 1 << 31).min(SlotId::MAX - 1));
    }
    static IDS: std::sync::OnceLock<std::collections::HashMap<&'static str, SlotId>> = std::sync::OnceLock::new();
    let ids = IDS.get_or_init(|| {
        let circles = vectorcraft_tools::catalog::group_of(vectorcraft_tools::circle::ID).map_or(&[][..], |g| vectorcraft_tools::TOOL_GROUPS[g]);
        let mut order = Vec::new();
        let shared = vectorcraft_tools::shared::ID;
        for tool in vectorcraft_tools::catalog::all_tools().filter(|t| t.id != shared && !circles.iter().any(|c| c.id == t.id)) {
            order.push(tool.id);
            if tool.id == "ellipse" {
                order.extend(circles.iter().map(|t| t.id));
            }
        }
        order.push(shared);
        let mut ids = std::collections::HashMap::new();
        for (i, id) in order.into_iter().enumerate() {
            ids.entry(id).or_insert_with(|| SlotId::try_from(i).unwrap_or(SlotId::MAX));
        }
        ids
    });
    ids.get(first).copied()
}

/// [`saved_slot_id`], or `SlotId::MAX` for an id that names no tool.
pub(crate) fn slot_id(first: &str) -> SlotId {
    saved_slot_id(first).unwrap_or(SlotId::MAX)
}

/// A rail tool that selects `id`: the tool's command in the catalog, which gives the button its name, its icon and
/// its shortcut.
pub(crate) fn rail_tool(id: &str) -> RailTool<String> {
    RailTool::new(id.to_string(), crate::keymap::command_of(&format!("tool:{id}")))
}

/// [`rail_tool`] on a rail that shows menus: a right click on its button offers the tool's settings, when it has any
/// ([`has_settings`]).
fn menu_tool(id: &str) -> RailTool<String> {
    let tool = rail_tool(id);
    if has_settings(id) { tool.settings(crate::dialogs::tool_options::settings_entry(id)) } else { tool }
}

/// The rail's slots for `slots`: a category's first slot carries its caption, and its last ends the
/// group.
pub(crate) fn rail_slots(slots: &[(Option<&'static str>, Vec<&'static str>)]) -> Vec<ToolSlot<String>> {
    #[cfg(test)]
    SLOT_BUILDS.with(|n| n.set(n.get() + slots.len()));
    slots
        .iter()
        .enumerate()
        .map(|(i, (cat, tools))| {
            let id = slot_id(tools.first().copied().unwrap_or_default());
            let tools = tools.iter().map(|tool| menu_tool(tool)).collect();
            let ends = slots.get(i + 1).is_none_or(|next| next.0.is_some());
            let slot = if ends { ToolSlot::ending_group(id, tools) } else { ToolSlot::new(id, tools) };
            match cat {
                Some(cat) => slot.captioned(tl!(cat)),
                None => slot,
            }
        })
        .collect()
}

/// The tool a slot's button shows: the active tool when the slot holds it, else the one chosen
/// last from the slot's group, else its first.
pub(crate) fn shown_tool(app: &VectorcraftApp, slot: &[&'static str]) -> &'static str {
    let active = app.session.tool_id();
    if slot.contains(&active) {
        return active;
    }
    let first = slot.first().copied().unwrap_or_default();
    app.ui.tools_last_used.get(slot_id(first)).and_then(|id| slot.iter().copied().find(|s| *s == id.as_str())).unwrap_or(first)
}

/// The toolbar made with New Toolbar with this id.
fn bar_of(ui: &UiState, id: u32) -> Option<&CustomToolbar> {
    ui.custom_toolbars.iter().find(|bar| bar.id == id)
}

/// The owner of the toolbar named `toolbar` (none: the Tools panel's); none when there is no such
/// toolbar.
fn owner_of(ui: &UiState, toolbar: Option<&str>) -> Option<Owner> {
    match toolbar {
        None => Some(Owner::Tools),
        Some(name) => crate::custom_toolbars::find(ui, name).map(|bar| Owner::Toolbar(bar.id)),
    }
}

/// The tool groups of `owner`'s toolbar (a strip's are those of the toolbar it was torn off).
fn groups_of(app: &VectorcraftApp, owner: &Owner) -> Vec<Vec<&'static str>> {
    match owner {
        Owner::Tools => slots(app).into_iter().map(|(_, s)| s).collect(),
        Owner::Toolbar(id) => bar_of(&app.ui, *id)
            .map(|bar| bar.slots.iter().map(|s| s.iter().filter_map(|id| tool_info(id).map(|t| t.id)).collect::<Vec<_>>()))
            // A slot that held only the tool of a plug-in that isn't installed now has none to show.
            .map(|slots| slots.filter(|s| !s.is_empty()).collect())
            .unwrap_or_default(),
        Owner::Strip(parent, _) => groups_of(app, parent),
    }
}

/// The tools of the group of `parent` whose first tool is `first`, a strip's; none once the group has gone.
fn strip_tools(app: &VectorcraftApp, parent: &Owner, first: &str) -> Vec<&'static str> {
    groups_of(app, parent).into_iter().find(|g| g.first().is_some_and(|f| *f == first)).unwrap_or_default()
}

/// Whether `owner` has a rail to draw: the Tools panel, a toolbar the UI state holds, or a strip whose group its toolbar
/// still has ([`held_strips`]).
pub(crate) fn has_rail(app: &VectorcraftApp, owner: &Owner) -> bool {
    match owner {
        Owner::Tools => true,
        Owner::Toolbar(id) => bar_of(&app.ui, *id).is_some(),
        Owner::Strip(parent, _) => held_strips(app, parent).contains(&owner.panel()),
    }
}

/// The dock grid of the rail panel `owner`: a cell for each tool slot and command button, and for a custom toolbar's
/// Edit Toolbar and + buttons, so the widest toolbar of icons holds all of them in one row. The Tools panel keeps its
/// actions in the host footer. The rail draws at the chrome's density.
pub(crate) fn dock_grid(app: &VectorcraftApp, owner: &Owner) -> DockGrid {
    let cells = match owner {
        Owner::Strip(parent, first) => strip_tools(app, parent, first).len(),
        Owner::Tools => groups_of(app, owner).len(),
        Owner::Toolbar(id) => groups_of(app, owner).len() + 2 + bar_of(&app.ui, *id).map_or(0, |bar| bar.commands.len()),
    };
    DockGrid::rail(cells).density(rail_density(app, owner))
}

/// How tightly the rail of `owner` packs its buttons and how large they are. The Tools panel's packs them tight under
/// Window › Toolbars › Compact. User Interface › Tool Icon Size enlarges the buttons of every rail, a compact one's too,
/// which stays the tighter one at each size.
fn rail_density(app: &VectorcraftApp, owner: &Owner) -> RailDensity {
    let density = if matches!(owner, Owner::Tools) && app.ui.toolbar_compact { RailDensity::Dense } else { RailDensity::Regular };
    density.scaled(match app.session.prefs.tool_icon_size.as_str() {
        "large" => 125,
        "extraLarge" => 150,
        _ => 100,
    })
}

/// The side of a glyph that is `glyph` at the regular size, at `density`'s size on a button `button` on a side: a whole
/// number of points, with the same whole margin on every side of it.
fn sized_glyph(glyph: f32, density: RailDensity, button: f32) -> u8 {
    let side = |points: f32| points.round().clamp(1.0, f32::from(u8::MAX)) as u8;
    if density.percent() == 100 {
        return side(glyph);
    }
    let scaled = glyph * f32::from(density.percent()) / 100.0;
    side(button - 2.0 * ((button - scaled) / 2.0).floor())
}

/// The side of a tool button's glyph in `ui`'s scope on a rail at `density`: two points under `size.icon.lg` (18 in the
/// compact set, 20 in the comfortable set) at the regular size, whole pixels at 1x, 1.5x and 2x. A larger size takes a
/// whole number of points ([`sized_glyph`]), whole pixels at 1x and 2x.
fn rail_glyph(ui: &Ui, density: RailDensity) -> u8 {
    let env = Env::of(ui);
    sized_glyph(env.tokens.size.icon.lg - 2.0, density, density.button(&env.tokens))
}

/// Runs `body`, the tools of a rail at `density`, with its icon buttons drawing [`rail_glyph`] glyphs. The side goes
/// through a ribbon place's small icon side (`RibbonLook::small`), the one glyph side an icon button reads per scope, so
/// `size.icon.lg` stays the side of the icon column's glyphs and the base side of the Fill and Stroke wells, which grow
/// from it in a rail of two or more columns or with enlarged tools.
fn with_rail_glyph<R>(ui: &mut Ui, density: RailDensity, body: impl FnOnce(&mut Ui) -> R) -> R {
    let glyph = rail_glyph(ui, density);
    with_env(
        ui,
        |env| {
            env.values.set(ControlPlace::Ribbon);
            env.values.set(RibbonLook::new(0, glyph));
        },
        body,
    )
}

/// Runs `body`, the controls under a rail's tools, in the standard place and look that [`with_rail_glyph`] changed.
fn with_standard_place<R>(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> R) -> R {
    with_env(
        ui,
        |env| {
            env.values.set(ControlPlace::Standard);
            env.values.set(RibbonLook::default());
        },
        body,
    )
}

/// Runs `body`, icon buttons among the controls under a rail's tools, with the buttons and their glyphs as much larger
/// as the rail's tools are ([`rail_density`]). At the regular size they keep the standard look. The buttons show in `ui`
/// itself at every size: the id of a child `Ui` would depend on whether the memoized controls above it ran or replayed
/// in the pass, so a replayed rail would not match a fresh run.
pub(crate) fn with_rail_size<R>(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> R) -> R {
    let env = Env::of(ui);
    let density = env.get::<RailDensity>();
    if density.percent() == 100 {
        return body(ui);
    }
    let regular = StyleCx::of_env(ui.ctx(), &env).control().height;
    let height = (regular * f32::from(density.percent()) / 100.0).round();
    with_button_side(ui, &env, height, body)
}

/// Shows `body`, icon buttons in the footer of a toolbar made with New Toolbar, as large as the rail's own buttons, so
/// they stand in its columns and in its row.
pub(crate) fn with_cell_size<R>(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> R) -> R {
    let env = Env::of(ui);
    let side = env.get::<RailDensity>().button(&env.tokens);
    with_button_side(ui, &env, side, body)
}

/// Shows `body` with its icon buttons `height` on a side.
fn with_button_side<R>(ui: &mut Ui, env: &Env, height: f32, body: impl FnOnce(&mut Ui) -> R) -> R {
    // A rail's footer draws its glyphs at the rail's own side, `size.icon.lg`.
    let glyph = sized_glyph(env.tokens.size.icon.lg, env.get::<RailDensity>(), height);
    let row = height.clamp(1.0, f32::from(u8::MAX)) as u8;
    with_values(
        ui,
        |values| {
            values.set(ControlPlace::Ribbon);
            values.set(RibbonLook::new(0, glyph).row(row));
        },
        body,
    )
}

/// The groups of the Tools panel's toolbar (`toolbar` none) or of the toolbar made with New Toolbar
/// called `toolbar` that float as their own panel: on the Tools panel a group of one tool too
/// ([`holds_strip`]).
pub(crate) fn strips(app: &VectorcraftApp, toolbar: Option<&str>) -> Vec<Vec<&'static str>> {
    let Some(owner) = owner_of(&app.ui, toolbar) else { return vec![] };
    let layout = crate::panel_docking::layout_of(&app.ui);
    groups_of(app, &owner)
        .into_iter()
        .filter(|g| holds_strip(&owner, g) && g.first().is_some_and(|first| layout.contains(&strip_id(&owner, first))))
        .collect()
}

/// Whether the group whose first tool is `key`, of the Tools panel's toolbar (`toolbar` none) or of
/// the toolbar made with New Toolbar called `toolbar`, floats as its own panel.
pub(crate) fn is_floating(app: &VectorcraftApp, toolbar: Option<&str>, key: &str) -> bool {
    strips(app, toolbar).iter().any(|g| g.first() == Some(&key))
}

/// Float the group `first` of `owner` as a strip at `at`. Without `at` the strip opens at the canvas's corner, or,
/// before a view has been laid out, beside `owner`'s docked rail, else beside the Tools panel's. A strip that was not
/// open lays its tools out in one row under User Interface › Torn-Off Tool Groups in a Row, else in one column; an
/// open strip keeps its layout.
fn place_strip(app: &mut VectorcraftApp, owner: &Owner, first: &str, at: Option<Pos2>) -> Result<(), String> {
    let id = strip_id(owner, first);
    let opening = !crate::panel_docking::layout_of(&app.ui).contains(&id);
    let at = at
        .or_else(|| app.canvas_view().map(|v| v.rect.min))
        .or_else(|| crate::panel_docking::float_origin_beside(app, &id, &owner.panel()))
        .or_else(|| crate::panel_docking::float_origin_beside(app, &id, TOOLS))
        .unwrap_or(Pos2::ZERO);
    // A width of 0 leaves the window's width to the panel's grid.
    crate::panel_docking::place_floating(app, &id, at, 0.0)?;
    let tools = strip_tools(app, owner, first).len();
    if opening && app.session.prefs.tool_strips_in_row && tools > 1 {
        // A column with a step for each tool lays them out side by side; the dock fits the window to that row.
        let steps = u16::try_from(tools).unwrap_or(u16::MAX);
        let ctx = app.ui_ctx.clone();
        crate::panel_docking::apply(app, ctx.as_ref(), vec![Action::set_column_steps(id, steps)])?;
    }
    Ok(())
}

/// Float the toolbar group (of the current layout) holding `tool` as a strip of tool buttons, put
/// it back in the toolbar, or toggle (`floating` omitted), as a flyout's tear-off bar and the
/// strip's × do (`window.floatTools`; `toolbar`: the group of the toolbar made with New Toolbar
/// called that). A new strip needs a group of several tools; an open strip that Edit Toolbar left
/// with one tool can still be put back. Returns the new state.
pub fn float_group(app: &mut VectorcraftApp, tool: &str, floating: Option<bool>, toolbar: Option<&str>) -> Result<bool, String> {
    let owner = owner_of(&app.ui, toolbar).ok_or_else(|| format!("no toolbar named `{}`", toolbar.unwrap_or_default()))?;
    let Some(group) = groups_of(app, &owner).into_iter().find(|s| s.contains(&tool) && (s.len() > 1 || is_floating(app, toolbar, tool))) else {
        return Err(format!("{tool} isn't in a toolbar group of several tools"));
    };
    let first = group.first().copied().unwrap_or_default();
    let was = is_floating(app, toolbar, first);
    let on = floating.unwrap_or(!was);
    if on && !was {
        place_strip(app, &owner, first, None)?;
    } else if !on && was {
        let ctx = app.ui_ctx.clone();
        crate::panel_docking::apply(app, ctx.as_ref(), vec![Action::close(strip_id(&owner, first))])?;
    }
    Ok(on)
}

/// Whether `owner`'s Edit Toolbar drawer is open on it.
fn editing(app: &VectorcraftApp, owner: &Owner) -> bool {
    let target = crate::custom_toolbars::drawer_target(&app.ui);
    app.ui.tools_drawer
        && match owner {
            Owner::Tools => target.is_none(),
            Owner::Toolbar(id) => {
                target.zip(bar_of(&app.ui, *id)).is_some_and(|(t, bar)| crate::custom_toolbars::key(t) == crate::custom_toolbars::key(&bar.name))
            }
            Owner::Strip(..) => false,
        }
}

/// The side flyouts and the drawer open on: toward the canvas.
fn opens(app: &VectorcraftApp, owner: &Owner) -> Side {
    let layout = crate::panel_docking::layout_of(&app.ui);
    match crate::panel_docking::column_of(layout, &owner.panel()) {
        Some((Some((DockEdge::End, _)), _)) => Side::Start,
        _ => Side::End,
    }
}

/// The rail of `owner`, drawn by the dock: measured at a width, or shown in a rect. Returns the
/// height it takes.
pub(crate) fn rail_view(app: &mut VectorcraftApp, ui: &mut Ui, owner: Owner, at: GroupAt, _cx: &mut BodyCx<'_>) -> f32 {
    let panel = owner.panel();
    // The model leaves the app for the pass, which lends the app to the footer.
    let mut model = app.dock_rt.rail_models.remove(&panel).unwrap_or_default();
    let height = show_rail(app, ui, owner, at, &mut model);
    app.dock_rt.rail_models.insert(panel, model);
    height
}

/// The version of what the docked rail of `owner` shows, as the dock asks for it: the column of the rail replays while
/// it holds. It holds [`RailInputs`] and what the controls under the tools read. `None`, for a rail that runs in every
/// pass, for a toolbar with command buttons: they show the states of any commands. While the Edit Toolbar drawer is
/// open on the rail, which draws it, the version differs in every pass.
pub(crate) fn rail_version(app: &VectorcraftApp, ctx: &egui::Context, owner: &Owner) -> Option<u64> {
    let inputs = RailInputs::of(app, owner)?;
    if inputs.editing {
        return Some(crate::dock::every_pass(ctx));
    }
    let mut key = MemoKey::new();
    inputs.key(&mut key);
    match owner {
        Owner::Tools => {
            let show = app.ui.toolbar_show;
            if show.fill_stroke {
                key.write(&crate::panels::proxy_key(app, ctx).to_le_bytes());
            }
            if show.coloring {
                ColorChips::of(app, &mut Vec::new()).key(&mut key);
            }
            // The columns follow the width of the dock column, which its place holds.
            DrawModes::of(app, false, &mut Vec::new()).key(&mut key);
            (app.ui.palette_open, crate::menus::enabled(app, "window.editToolbar")).key(&mut key);
        }
        Owner::Toolbar(id) => {
            if !bar_of(&app.ui, *id)?.commands.is_empty() {
                return None;
            }
        }
        Owner::Strip(..) => {}
    }
    Some(crate::dock::version_of(&key))
}

#[cfg(test)]
thread_local! {
    /// How many times this thread showed a rail, measuring runs left out.
    pub(crate) static RAIL_RUNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What a rail shows besides the controls under its tools. [`show_rail`] draws from it and [`rail_version`] holds it.
#[derive(MemoProps)]
struct RailInputs {
    /// The rail's name ([`Owner::name`]).
    name: String,
    #[memo_props(hash = "tool ids, captions and the language")]
    source: SlotSource,
    /// The tool each slot showed last.
    last_used: LastUsed<String>,
    /// The active tool.
    current: &'static str,
    #[memo_props(hash = "preferences: two flags and the icon set")]
    cards: card::Cards,
    /// The side flyouts and the drawer open on.
    opens: Side,
    /// The tool a Learn link located on this rail, which wears the mark.
    located: Option<String>,
    /// The located tool is still to be revealed.
    reveal: bool,
    density: RailDensity,
    /// User Interface › Show Tool Group Labels.
    captions: bool,
    /// User Interface › Panel Dividers: the look of the rule above the controls under the tools.
    rules: PanelRules,
    /// The Edit Toolbar drawer is open on the rail.
    editing: bool,
}

impl RailInputs {
    /// What the rail of `owner` shows now; `None` for a toolbar that is gone.
    fn of(app: &VectorcraftApp, owner: &Owner) -> Option<RailInputs> {
        let lang = crate::i18n::current();
        let plugins = crate::menus::plugin_revision();
        let (source, last_used) = match owner {
            Owner::Tools => (SlotSource { strip: false, lang, plugins, groups: slots(app) }, app.ui.tools_last_used.clone()),
            Owner::Toolbar(id) => {
                let bar = bar_of(&app.ui, *id)?;
                let groups = groups_of(app, owner).into_iter().map(|g| (None, g)).collect();
                (SlotSource { strip: false, lang, plugins, groups }, bar.last_used.clone())
            }
            // One slot per tool, so a strip has no flyouts. A group no longer in the toolbar draws
            // nothing; `keep_strips` closes its panel.
            Owner::Strip(parent, first) => {
                let groups = vec![(None, strip_tools(app, parent, first))];
                (SlotSource { strip: true, lang, plugins, groups }, Default::default())
            }
        };
        let located = locate::wanted(&app.ui, &Home::Rail(owner));
        Some(RailInputs {
            name: owner.name(&|id| bar_of(&app.ui, id).map(|bar| bar.name.clone()))?,
            source,
            last_used,
            current: app.session.tool_id(),
            cards: card::Cards::new(app),
            opens: opens(app, owner),
            reveal: located.is_some() && locate::reveals(&app.ui),
            located,
            density: rail_density(app, owner),
            captions: app.session.prefs.tool_group_labels,
            rules: crate::theme::panel_rules(&app.session.prefs),
            editing: editing(app, owner),
        })
    }
}

/// The tool groups a rail's slots are built from, with the language their captions are in.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct SlotSource {
    /// A strip's slots hold one tool each.
    strip: bool,
    /// The UI language.
    lang: crate::i18n::Lang,
    /// The revision of the installed plug-ins, whose tools have settings when their manifests declare parameters.
    plugins: u64,
    /// Each slot's caption and tools.
    groups: Vec<(Option<&'static str>, Vec<&'static str>)>,
}

impl SlotSource {
    /// The rail's slots for these groups.
    fn slots(&self) -> Vec<ToolSlot<String>> {
        if !self.strip {
            return rail_slots(&self.groups);
        }
        #[cfg(test)]
        SLOT_BUILDS.with(|n| n.set(n.get() + self.groups.len()));
        self.groups.iter().flat_map(|(_, tools)| tools).map(|tool| ToolSlot::new(slot_id(tool), vec![menu_tool(tool)])).collect()
    }
}

#[cfg(test)]
thread_local! {
    /// How many rail slots this thread has built.
    pub(crate) static SLOT_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What a rail reads across passes: its slots and the tools they showed last, each edited only when
/// it changed, so a pass where neither changed reads neither. The slots are built again only when
/// the groups they come from change.
#[derive(Default)]
pub(crate) struct RailModel {
    source: Option<SlotSource>,
    slots: Tracked<Vec<ToolSlot<String>>>,
    last_used: Tracked<LastUsed<String>>,
}

impl RailModel {
    /// Brings the model up to `source` and `last_used`.
    fn refresh(&mut self, source: SlotSource, last_used: LastUsed<String>) {
        if self.source.as_ref() != Some(&source) {
            let slots = source.slots();
            if *self.slots != slots {
                self.slots.edit(|kept| *kept = slots);
            }
            self.source = Some(source);
        }
        if *self.last_used != last_used {
            self.last_used.edit(|kept| *kept = last_used);
        }
    }
}

/// [`rail_view`] over `model`, the rail's own.
fn show_rail(app: &mut VectorcraftApp, ui: &mut Ui, owner: Owner, at: GroupAt, model: &mut RailModel) -> f32 {
    #[cfg(test)]
    if matches!(at, GroupAt::Show(_)) && !craft::ui::runtime::measure::active(ui.ctx()) {
        RAIL_RUNS.with(|n| n.set(n.get() + 1));
    }
    // What the rail reads of the app goes through `RailInputs`, so that its version holds it.
    // PLAN: the sheet's `Cards<'a> { app }` cannot be held beside the footer's `&mut app`; Cards copies the two prefs.
    let Some(inputs) = RailInputs::of(app, &owner) else { return 0.0 };
    let RailInputs { name, source, last_used, current, cards, opens, located, reveal: _, density, captions, rules, editing: edited } = inputs;
    model.refresh(source, last_used);
    let current = current.to_string();
    let tools_panel = owner == Owner::Tools;
    let own_bar = !matches!(owner, Owner::Strip(..));
    let bar = match &owner {
        Owner::Toolbar(id) => Some(*id),
        _ => None,
    };
    let looks = bar.map(|id| crate::custom_toolbars::command_looks(app, ui, id)).unwrap_or_default();
    // A Learn link's tool on this rail wears the mark; the pass that shows the rail scrolls its slot into view and opens
    // its flyout, once.
    let home = Home::Rail(&owner);
    let holds = |tool: &str| model.slots.iter().any(|slot| slot.tools.iter().any(|t| t.id == tool));
    // The dock also measures a column by showing it: such a run leaves the reveal, and what the rail reports, to the run
    // that shows the rail.
    let measuring = craft::ui::runtime::measure::active(ui.ctx());
    let reveal = (matches!(at, GroupAt::Show(_)) && !measuring).then(|| locate::take_reveal(&mut app.ui, &home, holds)).flatten();
    // The current tool shows on as every other icon button does. A rail too short for its tools shows its scroll bar
    // with the pointer away too, so the hidden tools can be found.
    let mut rail = ToolRail::new(name, &model.slots, &current, &model.last_used)
        .opens(opens)
        .tips(&cards)
        .active_look(crate::theme::active_look(&app.session.prefs, Some(ui.ctx())))
        .density(density)
        .rules(rules)
        .bar_at_rest();
    if let Some(tool) = &located {
        rail = rail.mark(tool);
    }
    if let Some(tool) = &reveal {
        rail = rail.reveal(tool);
    }
    if captions {
        rail = rail.captions();
    }
    // The controls under the tools scroll with them, so a short window shows more tools and reaches every command
    // button of a toolbar made with New Toolbar.
    if own_bar {
        rail = rail.footer_scrolls().tear_off();
        if !tools_panel {
            rail = rail.edit_toolbar(tl!("Edit Toolbar"));
        }
    }
    if edited {
        rail = rail.editing();
    }
    // The buttons under a custom toolbar's tools count for its columns, and stand in its row where that holds them all.
    if bar.is_some() {
        let (cells, only_cells) = crate::custom_toolbars::footer_cells(&looks);
        rail = rail.footer_cells(cells);
        if only_cells {
            rail = rail.footer_in_row();
        }
    }
    let measured = matches!(at, GroupAt::Measure(_));
    // Where the dock shows the toolbar, for an Add Tool… menu that opens beside it.
    let placed = match at {
        GroupAt::Show(rect) => Some(rect),
        GroupAt::Measure(_) => None,
    };
    let mut tools_edit = None;
    let footer = |ui: &mut Ui, footer: RailFooter| {
        with_standard_place(ui, |ui| {
            if tools_panel {
                bottom_controls(app, ui, footer);
                tools_edit = search_and_edit_buttons(app, ui, footer);
            } else if let Some(id) = bar {
                crate::custom_toolbars::add_menu(app, ui, id, &looks, footer.columns, measured, placed);
            }
        });
    };
    let rect = match at {
        GroupAt::Measure(width) => {
            let height = with_rail_glyph(ui, density, |ui| rail.measure_rail(ui, width, footer)).y;
            // The dock lays a group out at least a tab strip and its least body tall, while a strip's window is as tall
            // as the measured rail: a strip of one row measures that tall too, so its window holds the whole group.
            let sizes = DockSizes::of_scope(ui);
            return if own_bar { height } else { height.max(sizes.strip + sizes.least) };
        }
        GroupAt::Show(rect) => rect,
    };
    let mut out = with_rail_glyph(ui, density, |ui| rail.show_rail(ui, footer));
    if measuring {
        return rect.height();
    }
    if tools_panel {
        // The native footer opener follows the same drawer, focus and customization path.
        out.edit_toolbar = tools_edit;
    }
    if let Some(tool) = out.select.as_deref().filter(|tool| *tool != app.session.tool_id()) {
        // Not an error to report: a tool the command refuses stays unselected.
        app.run("tool.select", json!({ "tool": tool })).ok();
    }
    // A refusal, such as the one while the Home screen covers the document, is shown in the status bar.
    if let Some(tool) = &out.double_clicked {
        double_click_options(app, tool);
    }
    if let Some(tool) = &out.settings
        && let Err(e) = app.run("tool.settings", json!({ "tool": tool }))
    {
        app.status(e);
    }
    if out.edit_toolbar.as_ref().is_some_and(|button| button.clicked()) {
        let params = match &owner {
            Owner::Toolbar(id) => json!({ "toolbar": bar_of(&app.ui, *id).map(|bar| bar.name.clone()) }),
            _ => json!({}),
        };
        app.run("window.editToolbar", params).ok();
    }
    if let Some(torn) = &out.torn_off
        && let Some(first) = model.slots.iter().find(|slot| slot.id == torn.grabbed).and_then(|slot| slot.tools.first())
    {
        // The strip floats inside this window: an OS window would never see the held press move.
        match place_strip(app, &owner, &first.id, Some(torn.pointer)) {
            // The window shows at the pointer, so the press holds it by its corner.
            Ok(()) => crate::panel_docking::continue_move(app, &strip_id(&owner, &first.id), Vec2::ZERO),
            Err(e) => app.status(e),
        }
    }
    if let Some(next) = out.last_used.clone() {
        match &owner {
            Owner::Tools => app.ui.tools_last_used = next,
            Owner::Toolbar(id) => {
                if let Some(bar) = app.ui.custom_toolbars.iter_mut().find(|bar| bar.id == *id) {
                    bar.last_used = next;
                }
            }
            Owner::Strip(..) => {}
        }
    }
    if editing(app, &owner) {
        crate::edit_toolbar::drawer(app, ui, &out, opens);
    }
    rect.height()
}

/// The reason a tool's options give while the Home screen covers the document ([`not_under_home`]).
pub(crate) const UNDER_HOME: &str = "the Home screen covers the document";

/// An error when the Home screen covers the document and holds command `id` back ([`crate::menus::hidden_by_home`]),
/// so the tool's options refuse before acting on the document.
fn not_under_home(app: &VectorcraftApp, id: &str) -> Result<(), String> {
    if crate::menus::hidden_by_home(app, id) { Err(UNDER_HOME.into()) } else { Ok(()) }
}

/// Open a tool's options (`tool.options`, a double-click on its button): the Gradient tool's are
/// the Gradient panel, the Eyedropper's the Eyedropper Options dialog, a Liquify tool's its Tool
/// Options dialog, the Blend tool's Blend
/// Options; the Print Tiling tool's resets the print tiling and the Rotate View tool's the view's rotation. As in the reference app, the Hand
/// tool's fits the artboard in the window, the Zoom tool's shows it at 100%, the Rotate, Scale,
/// Reflect and Shear tools' are their Object › Transform dialogs, the selection tools' are the
/// Move dialog, and the Pencil, Paintbrush, Smooth, Blob Brush, Eraser, Shape Builder and Objects
/// on Path tools' are their Tool Options, as are the Line Segment, Arc, Rectangular Grid, Polar Grid and Ellipse
/// tools' ([`crate::dialogs::shapes::open_options`]), the Circle tool's ([`crate::dialogs::circle_options::open`]) and the
/// Curvature Circle tool's ([`crate::dialogs::curvature_circle_options::open`]). The Type on a Path and Vertical Type on a Path
/// tools' are Type on a Path Options for the selected type on a path. Of the add-ons' tools, the
/// Anchor Eraser Brush, Extend Path and Tangent Circle tools' are their options dialogs; the Corner
/// and Shared Edge Merge tools' are the Anchor Inspector, the Parametric Shape tool's the
/// Parametric Shape panel and the Smart Pen tool's the Smart Pen panel; the panel shows the first
/// of the tool's options with the keyboard focus on it ([`crate::addons::options_focus`]). The Width tool's option is a
/// switch in the Control bar ([`show_width_options`]).
pub fn open_options(app: &mut VectorcraftApp, tool: &str) -> Result<serde_json::Value, String> {
    use crate::addons::options_focus;
    use vectorcraft_tools::addons::{corner_tool, parametric_shape, shared_edge, smart_pen};
    match tool {
        "dimension" => crate::dialogs::dimension::open(app),
        "hand" | "zoom" | "rotateView" => {
            let id = match tool {
                "hand" => "view.fitArtboard",
                "zoom" => "view.actualSize",
                _ => "view.rotateReset",
            };
            not_under_home(app, id)?;
            app.run(id, json!({}))
        }
        "rotate" | "scale" | "reflect" | "shear" | "selection" | "directSelection" | "groupSelection" | vectorcraft_tools::shared::ID => {
            let dialog = if vectorcraft_tools::catalog::is_selection_tool(tool) { "move" } else { tool };
            let id = format!("object.{dialog}");
            not_under_home(app, &id)?;
            if let Some(c) = vectorcraft_engine::find_command(&id)
                && let Err(why) = (c.enabled)(&app.session)
            {
                if tool != "rotate" {
                    return Err(why);
                }
                if app.ui_ctx.is_none() {
                    return Err("no window".into());
                }
                // With nothing to rotate, the dialog still sets the preferences it holds.
                crate::dialogs::transform::open(app, crate::dialogs::transform::Kind::Rotate, &json!({}));
                return Ok(json!({ "dialog": dialog }));
            }
            crate::menus::invoke(app, &id, json!({}));
            Ok(json!({ "dialog": dialog }))
        }
        vectorcraft_tools::select_by_path::ID => crate::dialogs::select_by_path_options::open(app),
        // The Gradient and Magic Wand tools: their panels.
        "gradient" | "magicWand" => crate::panel_docking::reveal_tool_panel(app, tool),
        WIDTH => show_width_options(app),
        "artboard" => crate::dialogs::artboard_options::open(app),
        "eyedropper" => {
            crate::dialogs::eyedropper::open(app);
            Ok(json!({ "dialog": crate::dialogs::eyedropper::KIND }))
        }
        "blend" => {
            if crate::menus::home_covers_document(app) && !app.session.selected_blend_ids().is_empty() {
                return Err(UNDER_HOME.into());
            }
            crate::dialogs::blend_options::open(app)?;
            Ok(json!({ "dialog": crate::dialogs::blend_options::KIND }))
        }
        "perspectiveGrid" => {
            crate::dialogs::perspective_options::open(app);
            Ok(json!({ "dialog": crate::dialogs::perspective_options::KIND }))
        }
        // Fill Area uses the Shape Builder's Gap Detection and open-filled-path options.
        "shapeBuilder" | "fillArea" => Ok(crate::dialogs::shape_builder_options::open(app)),
        // The Objects on Path tool: the Pivot and Rotate of the objects it attaches next.
        "objectsOnPath" => Ok(crate::dialogs::objects_on_path_options::open(app)),
        // The Line Segment, Arc, grid and Ellipse tools: their Tool Options, the options of their
        // next drag and click.
        _ if crate::dialogs::shapes::OPTION_TOOLS.contains(&tool) => crate::dialogs::shapes::open_options(app, tool),
        // The Circle tool: what it shows while a circle is drawn, where its anchors go and how
        // the third point is placed.
        vectorcraft_tools::circle::ID => Ok(crate::dialogs::circle_options::open(app)),
        // The Curvature Circle tool: how near a path pulls the pointer, the radius label, where
        // the circle's anchors go and whether a circular arc gives its own radius.
        vectorcraft_tools::curvature_circle::ID => crate::dialogs::curvature_circle_options::open(app),
        // The Three-Point Arc tool: whether the third point gives a direction.
        vectorcraft_tools::three_point_arc::ID => Ok(crate::dialogs::three_point_arc_options::open(app)),
        // The Flare tool: its options, which draw the next flare (OK draws none); with flares
        // selected, the first one's settings, and OK draws the selected flares again.
        "flare" => {
            if crate::menus::home_covers_document(app) && crate::dialogs::flare_options::selected_flares(app).is_some() {
                not_under_home(app, "shape.editFlare")?;
            }
            Ok(crate::dialogs::flare_options::open(app, None))
        }
        // A double click on the Print Tiling tool puts the pages back where the placement puts them.
        "printTiling" => {
            not_under_home(app, "print.tiling.set")?;
            app.run("print.tiling.set", json!({ "reset": true }))
        }
        // The Liquify tools: their Tool Options (the Global Brush Dimensions and the tool's own).
        _ if vectorcraft_tools::settings::LIQUIFY.contains(&tool) => crate::dialogs::liquify::open(app, tool),
        // The freehand tools: their Tool Options (Fidelity, fill, the tolerances, the brush size).
        _ if crate::dialogs::freehand::TOOLS.contains(&tool) => crate::dialogs::freehand::open(app, tool),
        // The Live Paint Selection tool: its Tool Options (what a click selects, the highlight).
        "livePaintSelection" => crate::dialogs::live_paint_selection::open(app),
        // The Live Paint Bucket: its options (what a click paints, the highlight).
        "livePaintBucket" => crate::dialogs::live_paint_bucket::open(app),
        // The Symbolism tools: the brush they share.
        _ if vectorcraft_tools::settings::SYMBOLISM.contains(&tool) => {
            if crate::menus::home_covers_document(app) && !crate::dialogs::symbolism_options::selected_sets(app).is_empty() {
                not_under_home(app, "symbol.setDensity")?;
            }
            Ok(crate::dialogs::symbolism_options::open(app, tool))
        }
        // The graph tools: Graph Type for the selected graph.
        _ if vectorcraft_tools::extra::is_graph_tool(tool) => {
            not_under_home(app, "graph.setType")?;
            crate::menus::graph_dialog(app, "graph.setType")
        }
        // The Type on a Path tools: Type on a Path Options for the selected type on a path, as
        // Type › Type on a Path › Type on a Path Options… opens it.
        "typeOnPath" | "verticalTypeOnPath" => {
            let id = "type.pathOptions";
            not_under_home(app, id)?;
            if let Some(c) = vectorcraft_engine::find_command(id) {
                (c.enabled)(&app.session)?;
            }
            app.session.execute(id, &json!({})).map_err(|e| e.to_string())?;
            crate::menus::invoke(app, id, json!({}));
            Ok(json!({ "dialog": "command" }))
        }
        // The add-ons' tools.
        _ if crate::addons::pathtools::has_options(tool) => crate::addons::pathtools::open_options(app, tool),
        // The add-on tools whose options are in a panel: the Corner and Shared Edge Merge tools' in
        // the Anchor Inspector, the Parametric Shape tool's in the Parametric Shape panel and the
        // Smart Pen tool's in the Smart Pen panel, the panels their menu items show. The first of
        // the tool's options takes the keyboard focus.
        corner_tool::ID => options_focus::show(app, corner_tool::ID, crate::addons::pathtools::ID),
        shared_edge::ID => options_focus::show(app, shared_edge::ID, crate::addons::pathtools::ID),
        parametric_shape::ID => options_focus::show(app, parametric_shape::ID, crate::addons::pathtools::shape::ID),
        vectorcraft_tools::addons::parallel_offset::ID => {
            options_focus::show(app, vectorcraft_tools::addons::parallel_offset::ID, crate::addons::pathtools::parallel_offset::ID)
        }
        smart_pen::ID => options_focus::show(app, smart_pen::ID, crate::addons::pen::ID),
        // A plug-in's tool: the parameters its manifest declares.
        _ if plugin_options(tool) => crate::dialogs::plugin::open_tool(app, tool),
        _ if vectorcraft_tools::tool_info(tool).is_none() => Err(format!("unknown tool `{tool}`")),
        _ => Err(no_options(tool)),
    }
}

/// The Width tool's id.
pub(crate) const WIDTH: &str = "width";

/// Why the Control bar can't show the Width tool's option: it shows a tool's options only with a document in view, and
/// Presentation Mode hides the bar.
pub(crate) fn width_options_off(app: &VectorcraftApp) -> Option<&'static str> {
    if app.session.active().is_none() {
        Some("no document")
    } else if crate::menus::home_covers_document(app) {
        Some(UNDER_HOME)
    } else {
        app.ui.presenting().then_some("the Control bar can't be shown in Presentation Mode")
    }
}

/// Selects the Width tool and shows its option, Start Arrow, in the Control bar: the bar and its Tool Options group
/// come back if they are hidden, and what Tab or Full Screen Mode hides shows. An error where the bar can't show it
/// ([`width_options_off`]).
fn show_width_options(app: &mut VectorcraftApp) -> Result<serde_json::Value, String> {
    if let Some(why) = width_options_off(app) {
        return Err(why.into());
    }
    app.run("tool.select", json!({ "tool": WIDTH }))?;
    app.ui.control_bar = true;
    app.ui.control_bar_hidden_groups.remove("toolOptions");
    crate::panel_docking::show_bars(app);
    Ok(json!({ "controlBar": true }))
}

/// Whether `tool` is an installed plug-in's tool that declares parameters.
fn plugin_options(tool: &str) -> bool {
    let id = vectorcraft_tools::plugin_tool::plugin_id(tool);
    id.and_then(|id| vectorcraft_plugins::tool::named(id).ok()).is_some_and(|p| !p.manifest().params.is_empty())
}

/// The error [`open_options`] gives for a tool without options.
fn no_options(tool: &str) -> String {
    format!("the {tool} tool has no options")
}

/// A double click on `tool`'s button: opens its options ([`open_options`]). A tool without options does nothing more;
/// any other error, such as the Artboard tool's with no document open, goes to the status line.
pub(crate) fn double_click_options(app: &mut VectorcraftApp, tool: &str) {
    if let Err(e) = app.run("tool.options", json!({ "tool": tool }))
        && e != no_options(tool)
    {
        app.status(e);
    }
}

/// Whether [`open_options`] opens a dialog of `tool`'s own options that needs no selection: the Liquify, freehand,
/// Symbolism, Line Segment, Arc, grid and Ellipse tools' Tool Options, and those of the Circle, Curvature Circle, Three-Point
/// Arc, Flare, Eyedropper, Blend, Perspective Grid, Dimension, Select by Path, Live Paint, Shape Builder, Fill Area and
/// Objects on Path tools, of the add-on tools that have them and of the plug-ins' tools that declare parameters. The
/// tools whose options are a panel, a view command, an Object › Transform dialog or a dialog of the selection are left
/// out, as is the Artboard tool, whose Artboard Options button is in the Properties panel's own Artboards section.
pub fn has_options_dialog(tool: &str) -> bool {
    vectorcraft_tools::settings::LIQUIFY.contains(&tool)
        || vectorcraft_tools::settings::SYMBOLISM.contains(&tool)
        || crate::dialogs::freehand::TOOLS.contains(&tool)
        || crate::dialogs::shapes::OPTION_TOOLS.contains(&tool)
        || crate::addons::pathtools::has_options(tool)
        || plugin_options(tool)
        || [
            vectorcraft_tools::circle::ID,
            vectorcraft_tools::curvature_circle::ID,
            vectorcraft_tools::three_point_arc::ID,
            vectorcraft_tools::select_by_path::ID,
            "flare",
            "eyedropper",
            "blend",
            "perspectiveGrid",
            "dimension",
            "livePaintSelection",
            "livePaintBucket",
            "shapeBuilder",
            "fillArea",
            "objectsOnPath",
        ]
        .contains(&tool)
}

/// Whether a right click on `tool`'s button offers its settings ([`open_settings`]): the tools with a dialog of their own
/// options ([`has_options_dialog`]), the Selection and Rotate tools, and the tools whose options are in a panel of their
/// own. A tool whose double-click runs a view command or a one-time command has none, and neither has one whose
/// double-click only opens the options of what is selected.
pub(crate) fn has_settings(tool: &str) -> bool {
    use vectorcraft_tools::addons::{corner_tool, parallel_offset, parametric_shape, shared_edge, smart_pen};
    has_options_dialog(tool)
        || ["selection", "rotate", "magicWand", corner_tool::ID, shared_edge::ID, parametric_shape::ID, parallel_offset::ID, smart_pen::ID]
            .contains(&tool)
}

/// `tool.settings {tool?}`: opens the settings of the tool that `params` names, or of the active tool when they name none
/// ([`open_settings`]). Any other parameter is refused.
pub(crate) fn run_settings(app: &mut VectorcraftApp, params: &serde_json::Value) -> Result<serde_json::Value, String> {
    use serde_json::Value;
    let named = match params {
        Value::Null => None,
        Value::Object(given) => {
            if let Some(key) = given.keys().find(|key| *key != "tool") {
                return Err(format!("unknown parameter `{key}`; the command takes: tool"));
            }
            given.get("tool")
        }
        got => return Err(format!("the params must be an object, not {got}")),
    };
    let tool = match named {
        None => app.session.tool_id().to_owned(),
        Some(Value::String(tool)) => tool.clone(),
        Some(_) => return Err("`tool` must be a string".into()),
    };
    open_settings(app, &tool)
}

/// Opens `tool`'s settings (`tool.settings`, the row of the menu that a right click on its button opens): the Selection
/// tool's are a dialog of its preferences ([`crate::dialogs::selection_tool_settings`]), while its double-click opens
/// Move, and another tool's are what its double-click opens ([`open_options`]).
pub fn open_settings(app: &mut VectorcraftApp, tool: &str) -> Result<serde_json::Value, String> {
    if has_settings(tool) && app.ui_ctx.is_none() {
        return Err("no window".into());
    }
    match tool {
        "selection" => crate::dialogs::selection_tool_settings::open(app),
        _ if has_settings(tool) => open_options(app, tool),
        _ if vectorcraft_tools::tool_info(tool).is_none() => Err(format!("unknown tool `{tool}`")),
        _ => Err(format!("the {tool} tool has no settings")),
    }
}

/// The active tool's options in the Control bar: a shape tool's fields ([`crate::addons::shapes::control_bar`]), the
/// Selection tool's Selection Options menu ([`selection_options`]) and the fields of the selected live shapes
/// ([`crate::addons::shapes::selection_control_bar`]), the Type tools' New Type Options menu ([`new_type_options`]), Mirror & Cut's axis and
/// the side it keeps, Puppet Warp's mesh and pins, the Circle tool's From Center, the Trim at Crossings Tool's Join,
/// and Select by Path's Ignore Fill Areas (set through `tool.setOption`), and the preferences of the Width tool (Start
/// Arrow), the Pen (the Pen Options menu), the Curvature tool, the Scissors and the Rotate tool (Angle Ticks and
/// Level Guides). Another tool with settings shows the main ones and a button that opens them all ([`bar_options`]).
/// The Artboard tool's options are drawn by [`crate::panels::artboards::control_bar`]. A bar too
/// narrow for its controls leaves the rows with a `crate::chrome::rank` out.
pub fn control_bar_options(app: &mut VectorcraftApp, ui: &mut Ui) {
    // PLAN: assumed `addons::shapes::control_bar(app, ui)` and `dimension::controls(app, ui)` lose their `reserve` (chrome-w16 ranks).
    if crate::addons::shapes::control_bar(app, ui) {
        return;
    }
    if app.session.tool_id() == "selection" {
        selection_options(app, ui);
        return crate::addons::shapes::selection_control_bar(app, ui);
    }
    if crate::canvas::task_bar::TYPE_TOOLS.contains(&app.session.tool_id()) {
        return new_type_options(app, ui);
    }
    if app.session.tool_id() == "dimension" {
        crate::dialogs::dimension::controls(app, ui);
        return;
    }
    if app.session.tool_id() == vectorcraft_tools::connector::ID {
        return connector_options(app, ui, false);
    }
    /// (value, label) of each choice.
    type Choices = &'static [(&'static str, &'static str)];
    const MIRROR: [(&str, &str, Choices); 2] = [
        ("axis", "Axis:", &[("free", "Free"), ("vertical", "Vertical"), ("horizontal", "Horizontal")]),
        ("keep", "Keep:", &[("left", "Left"), ("right", "Right"), ("top", "Top"), ("bottom", "Bottom")]),
    ];
    if app.session.tool_id() == "puppetWarp" {
        return puppet_warp_options(app, ui);
    }
    if app.session.tool_id() == vectorcraft_tools::cropimage::ID {
        return crop_options(app, ui);
    }
    if app.session.tool_id() == vectorcraft_tools::circle::ID {
        return circle_options(app, ui);
    }
    if app.session.tool_id() == vectorcraft_tools::select_by_path::ID {
        return select_by_path_options(app, ui);
    }
    if app.session.tool_id() == vectorcraft_tools::addons::trim::ID {
        return trim_options(app, ui);
    }
    if app.session.tool_id() == WIDTH {
        return width_options(app, ui);
    }
    match app.session.tool_id() {
        "pen" => return pen_options(app, ui),
        "curvature" => return tool_switch(app, ui, "curvatureOptions.rubberBand", "dc-rubber-band"),
        "scissors" => return tool_switch(app, ui, "scissorsOptions.nearestCutPoint", "dc-nearest-cut-point"),
        "rotate" => return rotate_options(app, ui),
        _ => {}
    }
    if app.session.tool_id() != "mirrorCut" {
        return bar_options::show(app, ui);
    }
    let opts = app.session.tool_options();
    for (key, label, choices) in MIRROR {
        let entries: Vec<Entry<&'static str>> = choices.iter().map(|&(value, name)| Entry::new(value, tl!(name))).collect();
        let current = opts[key].as_str().and_then(|v| choices.iter().find(|(value, _)| *value == v)).map(|(value, _)| *value);
        let picked = Field::new(tl!(label))
            .show(ui, |ui, _| {
                Select::new(tl!(label), Bind::given(current.map_or(Mixed::Mixed, Mixed::Same)), &entries).show(ui).events.committed().copied()
            })
            .inner
            .flatten();
        if let Some(value) = picked {
            app.run("tool.setOption", json!({ "key": key, "value": value })).ok();
        }
    }
}

/// The Rotate tool's Control bar: Angle Ticks and Level Guides, the choices of the Smart Guides menu that show and snap
/// while the tool turns art. Each button runs the menu row's command. The buttons are flat while off, so the filled one
/// is the one that is on.
fn rotate_options(app: &mut VectorcraftApp, ui: &mut Ui) {
    use crate::menus::smart_guides::{ANGLE_TICKS, LEVEL_GUIDES};
    for (option, label, icon) in [
        (ANGLE_TICKS, tl!("Angle Ticks"), IconId::new("dc-rotation-angle-ticks")),
        (LEVEL_GUIDES, tl!("Level Guides"), IconId::new("dc-rotation-level-guides")),
    ] {
        let on = option.is_on(&app.session.prefs);
        let tip = option.tip(app.ui.view.smart_guides);
        let button = ToggleButton::new(label, Bind::given(on)).variant(Variant::GHOST).icon(icon);
        let name = crate::menus::name_with_keys(app, tl!(option.label), option.id);
        let button = button.tooltip(format!("{name}\n{tip}")).description(tip);
        if button.show(ui).events.committed().is_some() {
            crate::menus::invoke(app, option.id, json!({}));
        }
    }
}

/// The Selection tool's Control bar: the Selection Options menu, whose rows run the commands of
/// [`crate::menus::selection_options`]. The box's rules carry a radio mark, and the switches a check mark.
fn selection_options(app: &mut VectorcraftApp, ui: &mut Ui) {
    use crate::menus::selection_options::{OPTIONS, SECTIONS, Section, states};
    let on = states(&app.session.prefs);
    options_menu(app, ui, tl!("Selection Options"), |ui| {
        let mut ran = None;
        for (section, heading) in SECTIONS {
            match heading {
                Some(heading) => {
                    MenuItem::heading(tl!(heading)).show(ui);
                }
                None => {
                    Divider::horizontal().show(ui);
                }
            }
            for (option, on) in OPTIONS.iter().zip(on).filter(|(option, _)| option.section == section) {
                let row = MenuItem::new(tl!(option.label));
                let row = if section == Section::SelectionBox { row.radio_mark(on) } else { row.check(on) };
                if option_row(ui, row, option.tip()) {
                    ran = Some(option.id);
                }
            }
        }
        ran
    });
}

/// The Type tools' Control bar: the New Type Options menu, whose check rows run the commands of
/// [`crate::menus::new_type_options`].
fn new_type_options(app: &mut VectorcraftApp, ui: &mut Ui) {
    use crate::menus::new_type_options::OPTIONS;
    let on = OPTIONS.each_ref().map(|option| option.is_on(&app.session.prefs));
    options_menu(app, ui, tl!("New Type Options"), |ui| {
        let mut ran = None;
        for (option, on) in OPTIONS.iter().zip(on) {
            if option_row(ui, MenuItem::new(tl!(option.label)).check(on), option.tip()) {
                ran = Some(option.id);
            }
        }
        ran
    });
}

/// The active tool's options menu in the Control bar: a small button named `name` with the tool's icon, and the menu
/// `rows` draws, which returns the command of the row that ran. A narrow bar leaves the menu out after Snapping, and
/// before the controls of the selection other than the X/Y/W/H fields that show beside the type groups
/// ([`crate::chrome::rank::TOOL_MENU`]).
fn options_menu(app: &mut VectorcraftApp, ui: &mut Ui, name: &'static str, mut rows: impl FnMut(&mut Ui) -> Option<&'static str>) {
    let icons = crate::icons::ToolIcons::of(&app.session.prefs);
    let icon = tool_info(app.session.tool_id()).map_or("square-dashed", |tool| icons.tool_icon(tool.icon));
    let mut ran = None;
    Row::new().fit_rank(crate::chrome::rank::TOOL_MENU).show(ui, |ui, _| {
        Divider::vertical().show(ui);
        let button = IconButton::new(IconId::new(icon)).label(name).tooltip(name).popup(PopupKind::Menu).popup_mark(PopupMark::Beside).show(ui);
        Menu::new(name).opened_by(&button, Trigger::Click).show(ui, |ui, _| {
            if let Some(id) = rows(ui) {
                ran = Some(id);
            }
        });
    });
    if let Some(id) = ran {
        crate::menus::invoke(app, id, json!({}));
    }
}

/// Shows a row of an options menu and returns whether it ran. `tip` is the English text of its tooltip, which shows
/// translated.
fn option_row(ui: &mut Ui, row: MenuItem<'_>, tip: Option<&'static str>) -> bool {
    let row = match tip {
        Some(tip) => row.tooltip(tl!(tip)),
        None => row,
    };
    row.show(ui).ran
}

/// The Trim at Crossings Tool's Control bar: Join (the stretches a trimmed path keeps side by side
/// stay one path), set through `tool.setOption`.
pub(crate) fn trim_options(app: &mut VectorcraftApp, ui: &mut Ui) {
    let on = app.session.tool_options()["join"].as_bool().unwrap_or(true);
    let picked = Checkbox::new(Bind::given(on)).label(tl!("Join")).id_salt("trimJoin").show(ui).value().copied();
    if let Some(value) = picked.filter(|value| *value != on) {
        app.run("tool.setOption", json!({ "key": "join", "value": value })).ok();
    }
}

/// The Properties panel's Smart Connector Tool section, shown while the tool is active: the options the next
/// connector is drawn with. The Control bar shows the same options where a workspace has it.
pub fn connector_tool_section(app: &mut VectorcraftApp, ui: &mut Ui) {
    if app.session.tool_id() != vectorcraft_tools::connector::ID {
        return;
    }
    crate::panels::section(tl!("Smart Connector Tool")).show(ui, |ui, _| connector_options(app, ui, true));
}

/// The routes a connector can take: the `connector.create` and `connector.set` value, and its name.
const CONNECTOR_ROUTES: [(&str, &str); 4] = [("straight", "Straight"), ("curved", "Curved"), ("elbow", "Elbow"), ("rounded", "Rounded Elbow")];

/// The routes as a row of icons, each named by its route for a tip and a screen reader.
fn connector_route_icons() -> Vec<Entry<&'static str>> {
    let icons = ["dc-connector-straight", "dc-connector-curved", "dc-connector-elbow", "dc-connector-rounded"];
    CONNECTOR_ROUTES.iter().zip(icons).map(|(&(key, name), icon)| Entry::new(key, tl!(name)).icon(IconId::new(icon))).collect()
}

/// Whether the selection holds a smart connector, which the Properties panel then shows a section for.
pub fn connector_selected(app: &VectorcraftApp) -> bool {
    app.session
        .active()
        .is_some_and(|st| st.selection.objects.iter().any(|id| st.doc.node(*id).is_some_and(|node| node.extras().connector.is_some())))
}

/// The Properties panel's Smart Connector section: the route of the selected connectors and, with one connector
/// selected, the port each end holds on to. Every change runs `connector.set`.
pub fn connector_section(app: &mut VectorcraftApp, ui: &mut Ui) {
    use vectorcraft_doc::connector::Port;
    const PORTS: [(&str, &str); 6] =
        [("auto", "Automatic Side"), ("top", "Top"), ("right", "Right"), ("bottom", "Bottom"), ("left", "Left"), ("center", "Center")];
    const DETACH: &str = "free";
    // An end placed on the outline by the tool: shown as the current choice, and kept until another is picked.
    const OUTLINE: &str = "outline";
    let Some(st) = app.session.active() else { return };
    let connectors: Vec<_> = st
        .selection
        .objects
        .iter()
        .filter_map(|id| {
            let node = st.doc.node(*id)?;
            let anchors = &node.path_data()?.subpaths.first()?.anchors;
            Some((node.id, node.extras().connector?, [anchors.first()?.p, anchors.last()?.p]))
        })
        .collect();
    let Some(&(first, connector, points)) = connectors.first() else { return };
    // The line's own look is its stroke. The switches change it only while nothing but connectors is selected.
    let only_connectors = connectors.len() == st.selection.objects.len();
    // The stroke `stroke.set` changes, and whether the other connectors' strokes agree with it.
    let stroke = app.session.shown_stroke();
    let ids: Vec<_> = connectors.iter().map(|&(id, ..)| id).collect();
    let item = app.session.appearance_item();
    let state = |on: fn(&vectorcraft_doc::StrokeLayer) -> bool| connectors_share(st, stroke.as_ref(), &ids, item, on);
    let look = [
        ("startArrow", tl!("Start Arrowhead"), state(|s| s.start_arrow.is_some()), json!("Triangle")),
        ("endArrow", tl!("End Arrowhead"), state(|s| s.end_arrow.is_some()), json!("Triangle")),
        ("dash", tl!("Dashed"), state(|s| s.dash.is_some()), json!([6, 4])),
    ];
    let mut restyle = None;
    let route_key = |route| serde_json::to_value(route).ok().and_then(|v| CONNECTOR_ROUTES.iter().map(|&(key, _)| key).find(|key| v == *key));
    let route = match route_key(connector.route) {
        Some(key) if connectors.iter().all(|(_, other, _)| other.route == connector.route) => Mixed::Same(key),
        _ => Mixed::Mixed,
    };
    let port_key = |port: Port| match port {
        Port::Outline { .. } => Some(OUTLINE),
        _ => serde_json::to_value(port).ok().and_then(|v| PORTS.iter().map(|&(key, _)| key).find(|key| v == *key)),
    };
    let single =
        (connectors.len() == 1).then_some([("start", tl!("Start:"), connector.start, points[0]), ("end", tl!("End:"), connector.end, points[1])]);
    let mut set = None;
    // The Corner Radius field's edit: one undo step for a scrub or for typing, and Escape puts the radius back.
    let mut radius_edit = None;
    let target = crate::panels::stroke::edit_target(app, ui.ctx());
    crate::panels::section(tl!("Smart Connector")).show(ui, |ui, _| {
        let entries = connector_route_icons();
        let picked = Field::new(tl!("Route:"))
            .show(ui, |ui, _| craft::ui::choice::Segmented::new(tl!("Route:"), Bind::given(route), &entries).show(ui).events.committed().copied())
            .inner
            .flatten();
        if let Some(value) = picked.filter(|value| route != Mixed::Same(*value)) {
            set = Some(json!({"route": value}));
        }
        // The corners of a rounded elbow, where its legs are long enough for them.
        if connectors.iter().all(|(_, other, _)| other.route == vectorcraft_doc::connector::Route::Rounded) {
            let radius = connector.radius.unwrap_or(vectorcraft_doc::connector::CORNER_RADIUS);
            let same = connectors.iter().all(|(_, other, _)| other.radius.unwrap_or(vectorcraft_doc::connector::CORNER_RADIUS) == radius);
            radius_edit = Field::new(tl!("Corner Radius:"))
                .show(ui, |ui, _| {
                    let field = NumberField::new(tl!("Corner Radius:"), Bind::given(same.then_some(radius))).range(0.0..=1000.0).edit_target(&target);
                    field.show(ui).edit
                })
                .inner;
        }
        for (key, label, binding, at) in single.into_iter().flatten() {
            let Some((binding, current)) = binding.and_then(|binding| Some((binding, port_key(binding.port)?))) else {
                Field::new(label).show(ui, |ui, _| craft::ui::display::Text::new(tl!("Not attached")).show(ui));
                continue;
            };
            let mut entries: Vec<_> = PORTS.iter().map(|&(port, name)| Entry::new(port, tl!(name))).collect();
            if current == OUTLINE {
                entries.insert(0, Entry::new(OUTLINE, tl!("On Outline")));
            }
            entries.push(Entry::new(DETACH, tl!("Detach")));
            let picked = Field::new(label)
                .show(ui, |ui, _| Select::new(label, Bind::given(Mixed::Same(current)), &entries).id_salt(key).show(ui).events.committed().copied())
                .inner
                .flatten();
            match picked {
                Some(DETACH) => set = Some(json!({"id": first, key: [at.x, at.y]})),
                Some(port) if port != current => set = Some(json!({"id": first, key: {"object": binding.object, "port": port}})),
                _ => {}
            }
        }
        if only_connectors {
            for (key, label, on, value) in &look {
                // A switch the connectors differ in shows a dash, and a click turns it on for all of them.
                let picked = Checkbox::new(Bind::given(*on)).label(*label).id_salt(*key).show(ui).events.committed().copied();
                if let Some(now) = picked.filter(|now| Mixed::Same(*now) != *on) {
                    // An arrowhead's tip sits on the connector's end, so that it touches the attached shape.
                    let mut params = json!({ *key: if now { value.clone() } else { Value::Null } });
                    if now && *key != "dash" {
                        params["arrowAlign"] = json!("tip");
                    }
                    restyle = Some(params);
                }
            }
        }
    });
    if let Some(params) = restyle
        && let Err(e) = app.run("stroke.set", params)
    {
        app.status(e);
    }
    if let Some(edit) = radius_edit {
        apply_corner_radius(app, &edit);
    }
    if let Some(params) = set
        && let Err(e) = app.run("connector.set", params)
    {
        app.status(e);
    }
}

/// Applies the edits of a Corner Radius field to the selected connectors: the art shows each value of a scrub, a wheel
/// run and typing as it comes, the gesture is one undo step, and Escape leaves the radius as it was.
fn apply_corner_radius(app: &mut VectorcraftApp, edit: &craft::ui::contract::EditResponse<Option<f64>>) {
    crate::edits::apply_number(app, edit, |app, radius, phase| {
        crate::panels::live_run(app, "Corner Radius", "connector.set", json!({"radius": radius}), phase);
    });
}

/// The stroke of `node` that `stroke.set` changes: the stroke on the active Appearance row `item` where the object
/// has one there, else its top stroke.
fn targeted_stroke(node: &vectorcraft_doc::Node, item: Option<usize>) -> Option<&vectorcraft_doc::StrokeLayer> {
    let row = item.and_then(|index| node.appearance.item_of_kind(Some(index), false));
    row.and_then(|row| node.appearance.stroke_at(Some(row))).or_else(|| node.appearance.stroke())
}

/// Whether `on` holds for the stroke the controls show (`shown`, the first selected object's) and for the stroke
/// that `stroke.set` changes on each of the other connectors `ids` ([`targeted_stroke`] with the active row `item`):
/// mixed when they differ.
fn connectors_share(
    st: &vectorcraft_engine::DocState,
    shown: Option<&vectorcraft_doc::StrokeLayer>,
    ids: &[vectorcraft_doc::NodeId],
    item: Option<usize>,
    on: fn(&vectorcraft_doc::StrokeLayer) -> bool,
) -> Mixed<bool> {
    let first = shown.is_some_and(on);
    let agree = ids.iter().skip(1).all(|id| st.doc.node(*id).and_then(|node| targeted_stroke(node, item)).is_some_and(on) == first);
    if agree { Mixed::Same(first) } else { Mixed::Mixed }
}

/// The Contextual Task Bar's controls for selected smart connectors: the route, a rounded elbow's corner radius, the
/// start and end arrowheads, the line's weight and Dashed. The route and the radius run `connector.set`; the rest
/// change the line's stroke, as the Stroke panel does.
pub(crate) fn connector_bar(app: &mut VectorcraftApp, ui: &mut Ui) {
    use vectorcraft_doc::connector::{CORNER_RADIUS, Route};
    let Some(st) = app.session.active() else { return };
    let connectors: Vec<_> = st.selection.objects.iter().filter_map(|id| Some((*id, st.doc.node(*id)?.extras().connector?))).collect();
    let Some(&(_, connector)) = connectors.first() else { return };
    // The stroke `stroke.set` changes, and whether the other connectors' strokes agree with it.
    let stroke = app.session.shown_stroke();
    let item = app.session.appearance_item();
    let ids: Vec<_> = connectors.iter().map(|&(id, _)| id).collect();
    let same = |on: &dyn Fn(&vectorcraft_doc::StrokeLayer, &vectorcraft_doc::StrokeLayer) -> bool| {
        stroke.as_ref().is_none_or(|shown| {
            ids.iter().skip(1).all(|id| st.doc.node(*id).and_then(|node| targeted_stroke(node, item)).is_some_and(|other| on(shown, other)))
        })
    };
    // Blank when the selected connectors differ, as the Stroke panel's weight is.
    let same_weight = same(&|a, b| a.width == b.width);
    let mixed_heads = [!same(&|a, b| a.start_arrow == b.start_arrow), !same(&|a, b| a.end_arrow == b.end_arrow)];
    let dashed = connectors_share(st, stroke.as_ref(), &ids, item, |s| s.dash.is_some());
    let route_key = |route| serde_json::to_value(route).ok().and_then(|v| CONNECTOR_ROUTES.iter().map(|&(key, _)| key).find(|key| v == *key));
    let route = match route_key(connector.route) {
        Some(key) if connectors.iter().all(|(_, other)| other.route == connector.route) => Mixed::Same(key),
        _ => Mixed::Mixed,
    };
    let rounded = connectors.iter().all(|(_, other)| other.route == Route::Rounded);
    let radius = connector.radius.unwrap_or(CORNER_RADIUS);
    let same_radius = connectors.iter().all(|(_, other)| other.radius.unwrap_or(CORNER_RADIUS) == radius);
    let mut set = None;
    let picked = craft::ui::choice::Segmented::new(tl!("Route:"), Bind::given(route), &connector_route_icons())
        .id_salt("connectorBarRoute")
        .show(ui)
        .events
        .committed()
        .copied();
    if let Some(value) = picked.filter(|value| route != Mixed::Same(*value)) {
        set = Some(json!({"route": value}));
    }
    if rounded {
        craft::ui::display::Text::new(tl!("Radius:")).show(ui);
        let target = crate::panels::stroke::edit_target(app, ui.ctx());
        let field = NumberField::new(tl!("Corner Radius:"), Bind::given(same_radius.then_some(radius)))
            .range(0.0..=1000.0)
            .id_salt("connectorBarRadius")
            .edit_target(&target);
        let edit = field.show(ui).edit;
        apply_corner_radius(app, &edit);
    }
    crate::panels::stroke::arrow_selects(app, ui, stroke.as_ref(), true, mixed_heads);
    if let Some(stroke) = &stroke {
        let target = crate::panels::stroke::edit_target(app, ui.ctx());
        let out = crate::panels::stroke::weight_number(app, same_weight.then_some(stroke.width), &target).show(ui);
        crate::panels::stroke::apply_weight(app, &out, crate::panels::stroke::WeightTarget::Shown);
    }
    let picked = Checkbox::new(Bind::given(dashed)).label(tl!("Dashed")).id_salt("connectorBarDashed").show(ui).events.committed().copied();
    if let Some(now) = picked.filter(|now| Mixed::Same(*now) != dashed)
        && let Err(e) = app.run("stroke.set", json!({"dash": if now { json!([6, 4]) } else { Value::Null }}))
    {
        app.status(e);
    }
    if let Some(params) = set
        && let Err(e) = app.run("connector.set", params)
    {
        app.status(e);
    }
}

/// The Width tool's Control bar: Start Arrow, the `widthToolStartArrow` preference. The switch has no other place, so
/// its row has no rank: it stays when the bar is narrow, and the ranked groups leave.
fn width_options(app: &mut VectorcraftApp, ui: &mut Ui) {
    const KEY: &str = "widthToolStartArrow";
    let on = app.session.prefs.width_tool_start_arrow;
    let help = tl!(
        "With the Width tool, shows an arrow beside a selected or hovered closed path whose stroke has a width profile; drag it to move where the profile starts."
    );
    let tip = crate::menus::help_with_keys(app, tl!("Start Arrow"), help, &crate::shortcuts::switches::toggle_command(KEY));
    Row::new().show(ui, |ui, _| {
        Divider::vertical().show(ui);
        let switch = ToggleButton::new(tl!("Start Arrow"), Bind::given(on))
            .icon(IconId::new("dc-width-start-arrow"))
            .variant(Variant::GHOST)
            .tooltip(tip.clone());
        crate::chrome::preference_switch(app, ui, KEY, on, switch);
    });
}

/// The Pen tool's Control bar: the Pen Options menu, a check row for each of its [`crate::menus::tool_switches`].
fn pen_options(app: &mut VectorcraftApp, ui: &mut Ui) {
    let name = tl!("Pen Options");
    let icon = crate::icons::ToolIcons::of(&app.session.prefs).of_tool("pen");
    let mut ran = None;
    Row::new().fit_rank(crate::chrome::rank::GROUP).show(ui, |ui, _| {
        Divider::vertical().show(ui);
        let button = IconButton::new(IconId::new(icon)).label(name).tooltip(name).popup(PopupKind::Menu).popup_mark(PopupMark::Beside).show(ui);
        Menu::new(name).opened_by(&button, Trigger::Click).show(ui, |ui, _| {
            for switch in crate::menus::tool_switches::of_tool("pen") {
                let item = MenuItem::new(tl!(switch.label)).check(switch.is_on(&app.session.prefs)).tooltip(tl!(switch.tip));
                if crate::chrome::with_shortcut(item, switch.id, &json!({}), ui).show(ui).ran {
                    ran = Some(switch.id);
                }
            }
        });
    });
    if let Some(id) = ran {
        crate::menus::invoke(app, id, json!({}));
    }
}

/// The Control bar of a tool with one switch of [`crate::menus::tool_switches`]: the switch that command `id` turns,
/// with `icon`.
fn tool_switch(app: &mut VectorcraftApp, ui: &mut Ui, id: &'static str, icon: &'static str) {
    let Some(switch) = crate::menus::tool_switches::switch(id) else { return };
    let on = switch.is_on(&app.session.prefs);
    let tip = crate::menus::help_with_keys(app, tl!(switch.label), tl!(switch.tip), &crate::keymap::command_of(id));
    let mut picked = None;
    Row::new().fit_rank(crate::chrome::rank::GROUP).show(ui, |ui, _| {
        Divider::vertical().show(ui);
        let button = ToggleButton::new(tl!(switch.label), Bind::given(on)).icon(IconId::new(icon)).variant(Variant::GHOST).tooltip(tip.clone());
        picked = button.show(ui).events.committed().copied();
    });
    if picked.is_some_and(|value| value != on) {
        crate::menus::invoke(app, id, json!({}));
    }
}

/// Connector routing and arrowhead options, set through `tool.setOption`.
///
/// `stacked` gives each option its own row, for a panel, with the route in a field of its own.
fn connector_options(app: &mut VectorcraftApp, ui: &mut Ui, stacked: bool) {
    let opts = app.session.tool_options();
    let choices = CONNECTOR_ROUTES.map(|(key, name)| (key, tl!(name)));
    let route = opts["route"].as_str().and_then(|r| choices.iter().map(|&(key, _)| key).find(|&key| key == r)).unwrap_or("straight");
    let entries: Vec<_> = choices.iter().map(|&(key, name)| Entry::new(key, name)).collect();
    let picked = if stacked {
        Field::new(tl!("Route:"))
            .show(ui, |ui, _| {
                craft::ui::choice::Segmented::new(tl!("Route:"), Bind::given(route), &connector_route_icons())
                    .id_salt("connectorToolRoute")
                    .show(ui)
                    .events
                    .committed()
                    .copied()
            })
            .inner
            .flatten()
    } else {
        Select::new(tl!("Route"), Bind::given(Mixed::Same(route)), &entries).show(ui).events.committed().copied()
    };
    // The route that is shown counts as chosen too when it is picked: the tool then keeps it, where it would take the
    // route of the selected connector.
    if let Some(value) = picked {
        app.run("tool.setOption", json!({"key":"route","value":value})).ok();
    }
    let arrow = opts["arrow"].as_bool().unwrap_or(false);
    if let Some(value) = Checkbox::new(Bind::given(arrow)).label(tl!("Arrowhead")).show(ui).value().copied() {
        app.run("tool.setOption", json!({"key":"arrow","value":value})).ok();
    }
    // The size and place of an arrowhead: without one there is nothing to enlarge.
    let large = opts["largeArrow"].as_bool().unwrap_or(false);
    let picked =
        Checkbox::new(Bind::given(large)).label(tl!("Large Arrowhead")).id_salt("connectorLargeArrow").enabled(arrow).show(ui).value().copied();
    if let Some(value) = picked.filter(|value| *value != large) {
        app.run("tool.setOption", json!({"key":"largeArrow","value":value})).ok();
    }
    let float = opts["float"].as_bool().unwrap_or(true);
    let picked = Checkbox::new(Bind::given(float)).label(tl!("Attach to Whole Shapes")).id_salt("connectorFloat").show(ui).value().copied();
    if let Some(value) = picked.filter(|value| *value != float) {
        app.run("tool.setOption", json!({"key":"float","value":value})).ok();
    }
    // Only an elbow turns, so only an elbow can pass around a shape.
    let around = opts["around"].as_bool().unwrap_or(false);
    let picked = Checkbox::new(Bind::given(around))
        .label(tl!("Route Around Shapes"))
        .id_salt("connectorAround")
        .enabled(matches!(route, "elbow" | "rounded"))
        .show(ui)
        .value()
        .copied();
    if let Some(value) = picked.filter(|value| *value != around) {
        app.run("tool.setOption", json!({"key":"around","value":value})).ok();
    }
}

/// The Circle tool's Control bar: From Center (the first point is the circle's center and the
/// outline passes through the second), with it on the size typed on the canvas (the Radius or the
/// Diameter), and Round Sizes, set through `tool.setOption`.
pub(crate) fn circle_options(app: &mut VectorcraftApp, ui: &mut Ui) {
    let opts = app.session.tool_options();
    let mut set = None;
    let mut switch = |ui: &mut Ui, key: &'static str, label: &'static str| {
        let on = opts[key].as_bool().unwrap_or(false);
        let picked = Checkbox::new(Bind::given(on)).label(label).id_salt(key).show(ui).value().copied();
        if let Some(value) = picked.filter(|value| *value != on) {
            set = Some(json!({ "key": key, "value": value }));
        }
        on
    };
    let from_center = switch(ui, "fromCenter", tl!("From Center"));
    switch(ui, "roundSizes", tl!("Round Sizes"));
    if from_center {
        let entries = [Entry::new("radius", tl!("Radius")), Entry::new("diameter", tl!("Diameter"))];
        let current = if opts["centerSize"] == "diameter" { "diameter" } else { "radius" };
        let picked = Field::new(tl!("Size:"))
            .show(ui, |ui, _| Select::new(tl!("Size:"), Bind::given(Mixed::Same(current)), &entries).show(ui).events.committed().copied())
            .inner
            .flatten();
        if let Some(value) = picked {
            set = Some(json!({ "key": "centerSize", "value": value }));
        }
    }
    if let Some(params) = set {
        app.run("tool.setOption", params).ok();
    }
}

/// The Select by Path tool's Control bar: Ignore Fill Areas, set through `tool.setOption`.
fn select_by_path_options(app: &mut VectorcraftApp, ui: &mut Ui) {
    let key = vectorcraft_tools::select_by_path::IGNORE_FILL_AREAS;
    let on = app.session.tool_options()[key].as_bool().unwrap_or(false);
    let picked = Checkbox::new(Bind::given(on)).label(tl!("Ignore Fill Areas")).id_salt(key).show(ui).value().copied();
    if let Some(value) = picked.filter(|value| *value != on) {
        app.run("tool.setOption", json!({ "key": key, "value": value })).ok();
    }
}

/// Crop Image's resolution: the `chosen` one, or `own`, the image's, for an image that can be cropped to at most `max`.
/// The list's choices above that are disabled. A typed value outside the range is held to it, and the status bar shows
/// the range; it shows the error of a value the tool refuses too. An unfinished value is dropped when `target`, the
/// selection, changes.
fn crop_resolution(app: &mut VectorcraftApp, ui: &mut Ui, chosen: Option<f64>, own: f64, max: f64, target: egui::IdSalt) {
    let ppi = chosen.unwrap_or(own);
    let label = |v: f64| crate::i18n::fmt(tl!("{n} ppi"), &[("n", &format!("{}", (v * 100.0).round() / 100.0))]);
    let choices: Vec<Entry<f64>> =
        vectorcraft_tools::cropimage::PPI_CHOICES.iter().map(|&v| Entry::new(v, label(v)).enabled(v <= max + 1e-6)).collect();
    let limit = max.max(1.0);
    // The `ppi` option when the field's edit began, which Escape puts back: none stays apart from the image's own.
    let began = ui.scope_id().with("crop-resolution-began");
    let (mut set, mut put_back, mut range) = (None, None, None);
    Field::new(tl!("PPI")).show(ui, |ui, _| {
        let select = Select::new(tl!("PPI"), Bind::given(ppi), &choices).placeholder(label(ppi)).edit_target(target);
        if let Some(v) = select.show(ui).events.committed().copied() {
            set = Some(json!(v));
        }
        // An image's own resolution above the limit (a linked image's, or one past 2400 ppi) still
        // shows as it is; an edit there sets at most the limit. The field holds it to the limit itself: a value
        // lowered here, after the field gave it, would end the edit as one changed from outside.
        let field = NumberField::new(tl!("Resolution"), Bind::given(Some(ppi))).range(1.0..=limit).fixed_decimals(2);
        let out = field.edit_target(target).show(ui);
        if out.events.began() {
            ui.data_mut(|data| data.insert_temp(began, Some((target, chosen))));
        }
        if let Some(EditEvent::Cancel { reason, .. }) = out.events.last() {
            let before = ui.data_mut(|data| data.remove_temp::<Option<(egui::IdSalt, Option<f64>)>>(began)).flatten();
            // A resolution set from outside during the edit stays, and another image gets none of this one's.
            put_back = before.filter(|(of, _)| *of == target && !reason.document_moved()).map(|(_, chosen)| chosen);
        } else if let Some(v) = out.value().copied().flatten() {
            set = Some(json!(v.min(limit)));
        }
        let typed = out.out_of_range.as_ref().map(|alert| alert.typed);
        // The field shows two decimals, so the limit typed as it is shown can be a little past it.
        let shown = (limit * 100.0).round() / 100.0;
        if let Some(v) = typed.filter(|v| *v < 1.0 || (*v > limit + 1e-6 && (*v - shown).abs() > 1e-9)) {
            let mut alert = RangeAlert::new(v, v.clamp(1.0, limit), 1.0..=(limit * 100.0 + 1e-6).floor() / 100.0);
            alert.decimals = 0..=2;
            range = Some(crate::panels::properties::range_message(&alert, &Env::of(ui)));
        }
    });
    // Straight to the tool: a resolution chosen for an image that allows more is put back too.
    if let Some(ppi) = put_back {
        app.session.set_tool_option("ppi", &json!(ppi));
    }
    let refused = set.and_then(|value| app.run("tool.setOption", json!({ "key": "ppi", "value": value })).err());
    if let Some(message) = refused.or(range) {
        app.status(message);
    }
}

/// Crop Image's cropping options: the cropped image's resolution ([`crop_resolution`]), the reference point, the
/// box's X and Y (that point) and size (W, H) with the link that keeps their
/// proportions, all set through the tool's options; then Apply (Enter) and Cancel (Escape). The
/// fields drop an unfinished value when another image is selected.
fn crop_options(app: &mut VectorcraftApp, ui: &mut Ui) {
    use crate::panels::transform;
    use vectorcraft_tools::cropimage as crop;
    let opts = app.session.tool_options();
    let set = opts["rect"].as_array().and_then(|v| match v.iter().filter_map(Value::as_f64).collect::<Vec<_>>()[..] {
        [x, y, w, h] => Some(craft_geom::Rect::new(x, y, x + w, y + h)),
        _ => None,
    });
    let Some((r, image, own, max)) = app.session.active().and_then(|st| {
        let (id, image, r) = crop::crop_box(&st.doc, &st.selection, set)?;
        let vectorcraft_doc::NodeKind::Image(im) = &st.doc.node(id)?.kind else { return None };
        let (own, max) = crop::image_ppi(im);
        Some((r, image, own, max.min(2400.0)))
    }) else {
        return;
    };
    let target = transform::selection_target(app);
    let reference = opts["reference"].as_u64().filter(|v| *v <= 8).map_or(crop::CENTER, |v| v as usize);
    let linked = opts["linked"].as_bool().unwrap_or(false);
    let mut edits = Vec::new();
    crop_resolution(app, ui, opts["ppi"].as_f64(), own, max, target);
    Divider::vertical().show(ui);
    let pivot = craft_geom::reference_point(r, reference);
    let state = BoxState::new([Point::new(r.x0, r.y0), Point::new(r.x1, r.y0), Point::new(r.x1, r.y1), Point::new(r.x0, r.y1)], pivot);
    let mut groups = TransformGroups::NONE;
    (groups.reference, groups.position, groups.size) = (true, true, true);
    let fields = TransformFields::new(tl!("Crop Box"), Bind::given(TransformRow::new(state, 0.0)), r, Bind::given(linked)).groups(groups).bar();
    let out = transform::show_fields(app, ui, fields, target, transform::SizeScope::Selection);
    if let Some(on) = out.linked {
        edits.push(("linked", json!(on)));
    }
    let as_option = |b: craft_geom::Rect| json!([b.x0, b.y0, b.width(), b.height()]);
    for (event, source) in out.events.iter().zip(&out.sources) {
        // A cancelled gesture puts back the box it began from.
        if let EditEvent::Cancel { before: Some(Mixed::Same(row)), .. } = event {
            edits.push(("rect", as_option(quad_bounds(&row.state.quad))));
            continue;
        }
        let Some(row) = event.value() else { continue };
        let (key, v) = match source {
            TransformSource::Reference => {
                if let Some(i) = row.state.anchor_of_pivot().and_then(|a| Anchor9::ALL.iter().position(|b| *b == a)) {
                    edits.push(("reference", json!(i)));
                }
                continue;
            }
            TransformSource::Field(TransformField::X) => ("x", row.state.pivot.x),
            TransformSource::Field(TransformField::Y) => ("y", row.state.pivot.y),
            TransformSource::Field(TransformField::W) => ("width", quad_bounds(&row.state.quad).width()),
            TransformSource::Field(TransformField::H) => ("height", quad_bounds(&row.state.quad).height()),
            _ => continue,
        };
        if let Some(b) = crop::edited_box(r, image, reference, linked, key, v) {
            edits.push(("rect", as_option(b)));
        }
    }
    for (key, value) in edits {
        crate::panels::run_or_report(app, "tool.setOption", json!({ "key": key, "value": value }));
    }
    Divider::vertical().show(ui);
    for (label, key) in [(tl!("Apply"), ToolKey::Enter), (tl!("Cancel"), ToolKey::Escape)] {
        if Button::new(label).show(ui).clicked() {
            let view = app.view_info();
            let r = app.session.tool_key(key, Mods::default(), view);
            crate::canvas::apply_requests(app, r);
        }
    }
    Divider::vertical().show(ui);
}

/// The axis-aligned bounds of a box's corners.
fn quad_bounds(quad: &[Point; 4]) -> craft_geom::Rect {
    quad[1..].iter().fold(craft_geom::Rect::from_points(quad[0], quad[0]), |b, p| b.union_pt(*p))
}

/// The Fill/Stroke proxy, Color/Gradient/None, the drawing modes and screen mode under the rail's
/// tools: in two columns the proxy's wells grow to the rail's width and the three drawing modes
/// show, in one only the current mode, which cycles them. With enlarged tools the wells grow to the rail's width in one
/// column too, and the buttons grow as the tools do. A row the rail is too narrow for goes on in the next line. The All Tools drawer's Show
/// section hides any of them. The rail draws the rule that parts them from the tools, and they scroll with the tools
/// in a short rail. With no document open the paint chips and the drawing mode buttons are dimmed, and an error a
/// click gets goes to the status line.
fn bottom_controls(app: &mut VectorcraftApp, ui: &mut Ui, footer: RailFooter) {
    let show = app.ui.toolbar_show;
    // What the controls read of the app is in `rail_version` too.
    // Each part is replayed while what it reads holds still and nothing reaches it (`MemoView`), so frames that change
    // none of it, such as the frames of a pointer move over the canvas, do not lay the controls out again. A part the
    // rail scrolled out of view still runs or replays, as the tool buttons do, so its accessibility nodes stay.
    if show.fill_stroke {
        let enlarged = rail_density(app, &Owner::Tools).percent() > 100;
        crate::panels::proxy_replayed(app, ui, "rail-proxy", footer.columns > 1 || enlarged);
    }
    // Color (the last solid colour), Gradient (the last gradient) and None, as commands, in small chips.
    if show.coloring {
        let mut clicked = Vec::new();
        let chips = ColorChips::of(app, &mut clicked);
        let _ = MemoView::new("rail-color-chips", chips, show_color_chips).shown_out_of_view().show(ui);
        match clicked.pop() {
            // Cmd/Ctrl-click on Gradient resets the gradient to White, Black.
            Some(("paint.lastGradient", true)) => crate::panels::gradient::reset_to_linear_white_black(app),
            Some((cmd, _)) => crate::panels::run_or_report(app, cmd, json!({})),
            None => {}
        }
    }
    let mut run = Vec::new();
    let modes = DrawModes::of(app, footer.columns > 1, &mut run);
    let _ = with_rail_size(ui, |ui| MemoView::new("rail-draw-modes", modes, show_draw_modes).shown_out_of_view().show(ui));
    if let Some((cmd, params)) = run.pop() {
        crate::panels::run_or_report(app, cmd, params);
    }
}

/// The commands of the rail's Color, Gradient and None chips, in the order they show.
const CHIP_COMMANDS: [&str; 3] = ["paint.lastColor", "paint.lastGradient", "paint.none"];

/// What the rail's Color, Gradient and None chips show: the last solid color and the last gradient.
#[derive(MemoProps)]
struct ColorChips<'a> {
    /// The last solid color and the last gradient, as the document shows it, as `Debug` writes them, which differ
    /// whenever those differ.
    paints: String,
    #[memo_props(covered_by = "paints", reason = "written out in full in paints")]
    last_solid: vectorcraft_color::Color,
    #[memo_props(covered_by = "paints", reason = "written out in full in paints")]
    last_gradient: vectorcraft_color::GradientPaint,
    /// The color settings the chips convert the paints with (`panels::color_key`).
    color: u64,
    /// Whether each chip's command ([`CHIP_COMMANDS`]) can run: with no document open, the chips are dimmed.
    enabled: [bool; 3],
    /// Each chip's hover text: its name with every key of its command.
    tips: [String; 3],
    #[memo_props(hash = "an interface language: an index into the languages offered")]
    lang: crate::i18n::Lang,
    /// The command of the chip clicked in the pass, and whether Cmd/Ctrl was held.
    picked: Outbox<'a, (&'static str, bool)>,
}

impl<'a> ColorChips<'a> {
    /// The chips as `app` has them, reporting into `clicked`.
    fn of(app: &VectorcraftApp, clicked: &'a mut Vec<(&'static str, bool)>) -> ColorChips<'a> {
        let cmyk = crate::panels::color::cmyk_document(app);
        let last_solid = app.session.last_solid;
        let last_gradient = crate::panels::color::indicator_gradient(app, &app.session.last_gradient);
        let [color, gradient, none] = CHIP_COMMANDS;
        let chords = crate::menus::command_chords(app);
        ColorChips {
            paints: format!("{cmyk}\n{last_solid:?}\n{last_gradient:?}"),
            // The chip's indicator shows the nearest CMYK reproduction in a CMYK document; the
            // command still applies the unmodified last solid colour.
            last_solid: crate::panels::color::indicator_color(app, last_solid),
            last_gradient,
            color: crate::panels::color_key(),
            enabled: CHIP_COMMANDS.map(|cmd| crate::menus::control_enabled(app, cmd)),
            tips: [(tl!("Color"), color), (tl!("Gradient"), gradient), (tl!("None"), none)]
                .map(|(name, cmd)| crate::keymap::with_keys(name, &chords(&crate::keymap::command_of(cmd)))),
            lang: crate::i18n::current(),
            picked: Outbox::new(clicked),
        }
    }
}

/// The rail's Color, Gradient and None chips, from [`ColorChips`].
fn show_color_chips(p: &mut ColorChips<'_>, ui: &mut Ui) {
    #[cfg(test)]
    tests::CHIP_RUNS.with(|n| n.set(n.get() + 1));
    let [color, gradient, none] = CHIP_COMMANDS;
    let [color_tip, gradient_tip, none_tip] = &p.tips;
    let chips = [
        (tl!("Color"), color_tip, color, Paint::solid(p.last_solid)),
        (tl!("Gradient"), gradient_tip, gradient, Paint::Gradient(Box::new(p.last_gradient.clone()))),
        (tl!("None"), none_tip, none, Paint::None),
    ];
    let fallback = crate::panels::srgba(&p.last_solid);
    // A tight gap apart, as the drawing modes, so the three share one line in a one-column rail.
    Row::new().gap(Gap::Tight).wrap(true).show(ui, |ui, _| {
        for ((label, tip, cmd, paint), enabled) in chips.iter().zip(p.enabled) {
            let shown = Mixed::Same(well_paint(paint, &|_| None));
            let out = PaintChip::new(*label, Bind::given(shown), fallback)
                .popover(false)
                .chip_size(PaintChipSize::Swatch)
                .tooltip((*tip).clone())
                .enabled(enabled)
                .show(ui);
            if let Some(mods) = out.clicked {
                p.picked.send((*cmd, mods.cmd));
            }
        }
    });
}

/// The drawing modes: each mode, its icon, its name and its `view.drawMode` id.
const DRAW_MODES: [(vectorcraft_engine::DrawMode, &str, &str, &str); 3] = [
    (vectorcraft_engine::DrawMode::Normal, "dc-draw-normal", "Draw Normal", "normal"),
    (vectorcraft_engine::DrawMode::Behind, "dc-draw-behind", "Draw Behind", "behind"),
    (vectorcraft_engine::DrawMode::Inside, "dc-draw-inside", "Draw Inside", "inside"),
];

/// What the rail's drawing mode and screen mode buttons show.
#[derive(MemoProps)]
struct DrawModes<'a> {
    /// The rail has two columns: each drawing mode shows; in one, only the current one, which cycles them.
    two: bool,
    /// The current drawing mode, an index into [`DRAW_MODES`].
    current: Option<usize>,
    /// The All Tools drawer shows the drawing modes.
    draw_mode: bool,
    /// `view.drawMode` can run: with no document open, the drawing mode buttons are dimmed.
    draw_mode_enabled: bool,
    /// One path, compound path or text is selected, so Draw Inside can start; without it the Draw Inside button is
    /// dimmed, unless Draw Inside is the current mode.
    inside_target: bool,
    /// The All Tools drawer shows Change Screen Mode.
    screen_mode: bool,
    /// The hover text of each of [`DRAW_MODES`], its name with every key that cycles them.
    draw_tips: [String; 3],
    /// The screen mode button's hover text, with every key that changes the screen mode.
    screen_tip: String,
    #[memo_props(hash = "an interface language: an index into the languages offered")]
    lang: crate::i18n::Lang,
    /// The command and params of the button clicked in the pass.
    picked: Outbox<'a, (&'static str, Value)>,
}

impl<'a> DrawModes<'a> {
    /// The buttons as `app` has them in a rail of two columns (`two`) or one, reporting into `run`.
    fn of(app: &VectorcraftApp, two: bool, run: &'a mut Vec<(&'static str, Value)>) -> DrawModes<'a> {
        let show = app.ui.toolbar_show;
        let chords = crate::menus::command_chords(app);
        let [draw_keys, screen_keys] = ["view.drawMode", "view.screenMode"].map(|key| chords(&crate::keymap::command_of(key)));
        DrawModes {
            two,
            current: DRAW_MODES.iter().position(|m| m.0 == app.session.draw_mode),
            draw_mode: show.draw_mode,
            draw_mode_enabled: crate::menus::enabled(app, "view.drawMode"),
            inside_target: app.session.active().and_then(vectorcraft_engine::draw_inside_target).is_some(),
            screen_mode: show.screen_mode,
            draw_tips: DRAW_MODES.map(|(_, _, name, _)| crate::keymap::with_keys(tl!(name), &draw_keys)),
            screen_tip: crate::keymap::with_keys(tl!("Screen Mode"), &screen_keys),
            lang: crate::i18n::current(),
            picked: Outbox::new(run),
        }
    }
}

/// The rail's drawing mode and screen mode buttons, from [`DrawModes`].
fn show_draw_modes(p: &mut DrawModes<'_>, ui: &mut Ui) {
    #[cfg(test)]
    tests::MODE_RUNS.with(|n| n.set(n.get() + 1));
    // `on` is the pressed state of one of the three two-column buttons; the single one-column button has none. `reason`
    // dims the button and shows in its tip.
    let enabled = p.draw_mode_enabled;
    let tips = p.draw_tips.clone();
    let mode_button = |ui: &mut Ui, at: usize, on: Option<bool>, reason: Option<String>| {
        let (_, icon, name, _) = DRAW_MODES[at];
        let tip = tips[at].clone();
        let button = IconButton::new(IconId::new(icon)).label(tl!(name)).enabled(enabled && reason.is_none());
        let button = match reason {
            Some(reason) => button.tooltip(TooltipSpec::new(tip.clone()).disabled_text(format!("{tip}\n{reason}"))),
            None => button.tooltip(tip),
        };
        let button = match on {
            Some(on) => button.selected(on),
            None => button,
        };
        button.show(ui).clicked()
    };
    // A tight gap apart, as the tools, so two buttons share a line of a two-column rail at either density; a third
    // wraps under them.
    Row::new().gap(Gap::Tight).wrap(true).show(ui, |ui, _| {
        if p.draw_mode {
            if p.two {
                // Each mode one click away.
                for (i, (mode, _, _, id)) in DRAW_MODES.into_iter().enumerate() {
                    let on = p.current == Some(i);
                    let can_start = mode != vectorcraft_engine::DrawMode::Inside || p.inside_target;
                    let reason = (enabled && !on && !can_start).then(|| crate::i18n::msg(vectorcraft_engine::DRAW_INSIDE_NEEDS_TARGET));
                    // A click on the pressed Draw Inside button with nothing to draw into keeps the mode.
                    if mode_button(ui, i, Some(on), reason) && can_start {
                        p.picked.send(("view.drawMode", json!({ "mode": id })));
                    }
                }
            } else if let Some(at) = p.current
                && mode_button(ui, at, None, None)
            {
                // One column: the current mode's button, named for it, which cycles them; it is always the
                // current mode, so it has no pressed state.
                p.picked.send(("view.drawMode", json!({})));
            }
        }
        if p.screen_mode && IconButton::new(IconId::new("dc-screen-mode")).label(tl!("Screen Mode")).tooltip(p.screen_tip.clone()).show(ui).clicked()
        {
            p.picked.send(("view.screenMode", json!({})));
        }
    });
}

/// The Puppet Warp tool's Control bar: Expand (how far the mesh reaches past the art), Show Mesh
/// and Select All Pins.
fn puppet_warp_options(app: &mut VectorcraftApp, ui: &mut Ui) {
    let opts = app.session.tool_options();
    let lengths = crate::canvas::rulers::general_lengths(app);
    let mut set = None;
    Field::new(tl!("Expand:")).show(ui, |ui, _| {
        let field = NumberField::length(tl!("Expand"), Bind::given(opts["expand"].as_f64()), lengths).range(0.0..=1000.0);
        if let Some(v) = field.show(ui).value().copied().flatten() {
            set = Some(("expand", json!(v.clamp(0.0, 1000.0))));
        }
    });
    let show = opts["showMesh"].as_bool().unwrap_or(true);
    if let Some(on) = Checkbox::new(Bind::given(show)).label(tl!("Show Mesh")).show(ui).value().copied() {
        set = Some(("showMesh", json!(on)));
    }
    if Button::new(tl!("Select All Pins")).show(ui).clicked() {
        set = Some(("selectAllPins", json!(true)));
    }
    if let Some((key, value)) = set {
        app.run("tool.setOption", json!({ "key": key, "value": value })).ok();
    }
}

mod bar_options;
pub(crate) use bar_options::commit_bar_tool_draft;
pub(crate) mod card;
/// Search and Edit Toolbar share a row in a wide rail. A one-column rail shows Edit Toolbar alone, so the default
/// rail still fits a 1000 pt window; Search Commands stays in the title bar, the Help menu and on its shortcut.
fn search_and_edit_buttons(app: &VectorcraftApp, ui: &mut Ui, footer: RailFooter) -> Option<egui::Response> {
    let wide = footer.columns > 1;
    let mut edit = None;
    let buttons = |ui: &mut Ui, _: &mut BodyCx<'_>| {
        if wide {
            IconButton::command(IconId::new("search"), "help.commandPalette")
                .label(tl!("Search commands"))
                .tooltip(tl!("Search commands, tools, panels and effects"))
                .selected(app.ui.palette_open)
                .show(ui);
        }
        edit = Some(
            IconButton::new(IconId::new("more"))
                .label(tl!("Edit Toolbar"))
                .selected(editing(app, &Owner::Tools))
                .enabled(crate::menus::enabled(app, "window.editToolbar"))
                .show(ui)
                .response,
        );
    };
    with_rail_size(ui, |ui| Row::new().gap(Gap::Tight).id_salt("tools-footer-actions").show(ui, buttons));
    edit
}

#[cfg(test)]
pub(crate) mod tests;
