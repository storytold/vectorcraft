//! The choices of Preferences › Smart Guides that menus also offer: the Smart Guides menu of the Control and status bars
//! and the View › Smart Guides submenu show the same rows from [`SECTIONS`], and the Snapping menus show [`Group::Allow`]
//! and [`Group::Scope`]. Each choice is a command that flips the preference itself, so the menus, the Preferences window,
//! `prefs.get` and `prefs.set` share one value.

use craft::behavior::IconId;
use vectorcraft_engine::Prefs;

use super::{Node, Sep, Value, VectorcraftApp, c, heading, json};

/// The command that turns Smart Guides on and off.
pub(crate) const SMART_GUIDES: &str = "view.smartGuides";

/// The command that opens Preferences at its Smart Guides page.
pub(crate) const PREFERENCES: &str = "view.smartGuides.preferences";

/// The label of [`PREFERENCES`].
pub(crate) const PREFERENCES_LABEL: &str = "Smart Guides Preferences…";

/// Where the menus show an option.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Group {
    /// The first row of the Snapping menus.
    Allow,
    /// The Snapping menus' limits on what art snaps to.
    Scope,
    /// Smart Guides: the guides a drag shows.
    Guides,
    /// Smart Guides: outlines, names and readouts.
    Labels,
    /// Smart Guides: ticks and levels while something turns.
    Angles,
    /// Smart Guides: extra places to snap to.
    Snapping,
}

/// The sections of the Smart Guides menus after the Smart Guides switch, each with its heading.
pub(crate) const SECTIONS: [(Group, &str); 4] =
    [(Group::Guides, "Guides"), (Group::Labels, "Highlights and Labels"), (Group::Angles, "Angles"), (Group::Snapping, "Snapping")];

/// The heading over the [`Group::Scope`] rows of the Snapping menus.
pub(crate) const SCOPE_HEADING: &str = "Snapping Scope";

/// A Smart Guides preference that a command turns on and off.
#[derive(Clone, Copy, Debug)]
pub(crate) struct GuideOption {
    /// The command.
    pub id: &'static str,
    /// The preference it flips.
    pub key: &'static str,
    /// The label of its rows, in English.
    pub label: &'static str,
    /// The menu section its row is in.
    pub group: Group,
    /// Whether it does nothing while View › Smart Guides is off.
    needs_guides: bool,
    on: fn(&Prefs) -> bool,
}

impl GuideOption {
    /// Whether the preference is on.
    pub(crate) fn is_on(&self, prefs: &Prefs) -> bool {
        (self.on)(prefs)
    }

    /// Why the option has no effect now, in English: it needs Smart Guides, and `guides` says they are off.
    pub(crate) fn idle_reason(&self, guides: bool) -> Option<&'static str> {
        (self.needs_guides && !guides).then_some(tl_later!("Has no effect while Smart Guides is off."))
    }

    /// The tooltip of its rows and its button, translated: what the preference does, as the Preferences window says it,
    /// then [`Self::idle_reason`].
    pub(crate) fn tip(&self, guides: bool) -> String {
        let what = crate::prefs_dialog::description(self.key).map(|sentence| tl!(sentence));
        let lines: Vec<&str> = what.into_iter().chain(self.idle_reason(guides).map(|reason| tl!(reason))).collect();
        lines.join("\n")
    }
}

/// An option of `group` that works with Smart Guides on or off.
const fn always(id: &'static str, key: &'static str, label: &'static str, group: Group, on: fn(&Prefs) -> bool) -> GuideOption {
    GuideOption { id, key, label, group, needs_guides: false, on }
}

/// An option of `group` that has no effect while Smart Guides is off.
const fn with_guides(id: &'static str, key: &'static str, label: &'static str, group: Group, on: fn(&Prefs) -> bool) -> GuideOption {
    GuideOption { id, key, label, group, needs_guides: true, on }
}

/// Angle Ticks While Rotating, which the Rotate tool's Control bar also shows.
pub(crate) const ANGLE_TICKS: GuideOption =
    with_guides("view.smartGuides.rotationAngleTicks", "rotationAngleTicks", "Angle Ticks While Rotating", Group::Angles, |p| p.rotation_angle_ticks);

/// Level Guides While Rotating, which the Rotate tool's Control bar also shows.
pub(crate) const LEVEL_GUIDES: GuideOption =
    with_guides("view.smartGuides.rotationLevelGuides", "rotationLevelGuides", "Level Guides While Rotating", Group::Angles, |p| {
        p.rotation_level_guides
    });

/// The options, in the order their menus show them.
pub(crate) static OPTIONS: [GuideOption; 16] = [
    always("view.allowSnapping", "allowSnapping", "Allow Snapping", Group::Allow, |p| p.allow_snapping),
    always("view.snapActiveArtboardOnly", "snapActiveArtboardOnly", "Snap Only to the Active Artboard", Group::Scope, |p| {
        p.snap_active_artboard_only
    }),
    always("view.snapIsolatedGroupOnly", "snapIsolatedGroupOnly", "Snap Only Inside the Isolated Group", Group::Scope, |p| {
        p.snap_isolated_group_only
    }),
    // Snap to Grid's marks and Snap to Glyph follow Alignment Guides with Smart Guides off too.
    always("view.smartGuides.alignment", "alignmentGuides", "Alignment Guides", Group::Guides, |p| p.alignment_guides),
    with_guides("view.smartGuides.construction", "constructionGuides", "Construction Guides", Group::Guides, |p| p.construction_guides),
    with_guides("view.smartGuides.spacing", "spacingGuides", "Spacing Guides", Group::Guides, |p| p.spacing_guides),
    with_guides("view.smartGuides.drawingSpacing", "drawingSpacingGuides", "Drawing Spacing Guides", Group::Guides, |p| p.drawing_spacing_guides),
    with_guides("view.smartGuides.distance", "distanceGuides", "Invoke Distance Guides", Group::Guides, |p| p.distance_guides),
    with_guides("view.smartGuides.objectHighlighting", "objectHighlighting", "Object Highlighting", Group::Labels, |p| p.object_highlighting),
    with_guides("view.smartGuides.anchorPathLabels", "anchorPathLabels", "Anchor/Path Labels", Group::Labels, |p| p.anchor_path_labels),
    always("view.smartGuides.measurementLabels", "measurementLabels", "Measurement Labels", Group::Labels, |p| p.measurement_labels),
    always("view.smartGuides.transformTools", "transformToolsGuides", "Transform Tools", Group::Labels, |p| p.transform_tools_guides),
    ANGLE_TICKS,
    LEVEL_GUIDES,
    with_guides("view.smartGuides.typePathAngleTicks", "typePathAngleTicks", "Angle Ticks for Type on a Path", Group::Angles, |p| {
        p.type_path_angle_ticks
    }),
    with_guides("view.smartGuides.snapToLastLocation", "snapToLastLocation", "Snap to Last Location", Group::Snapping, |p| p.snap_to_last_location),
];

/// Whether each of [`OPTIONS`] is on, in their order.
pub(crate) type States = [bool; 16];

/// [`States`] as `prefs` has them.
pub(crate) fn states(prefs: &Prefs) -> States {
    std::array::from_fn(|i| OPTIONS[i].is_on(prefs))
}

/// The option command `id` turns on and off.
pub(crate) fn option(id: &str) -> Option<&'static GuideOption> {
    OPTIONS.iter().find(|option| option.id == id)
}

/// The options of `group`, each with its place in [`OPTIONS`] and [`States`].
pub(crate) fn of_group(group: Group) -> impl Iterator<Item = (usize, &'static GuideOption)> {
    OPTIONS.iter().enumerate().filter(move |(_, option)| option.group == group)
}

/// The icon of command `id` in the Smart Guides menu, the one its button on a custom toolbar shows.
pub(crate) fn icon(id: &str) -> Option<IconId> {
    crate::custom_toolbars::items::icon(id, crate::icons::ToolIcons::Current).map(IconId::new)
}

/// The rows of View › Smart Guides: the switch, the sections and the way to the Preferences page.
pub(super) fn menu_items() -> Vec<Node> {
    let mut items = vec![c("Smart Guides", SMART_GUIDES)];
    for (group, title) in SECTIONS {
        items.push(heading(title));
        items.extend(rows(group));
    }
    items.extend([Sep, c(PREFERENCES_LABEL, PREFERENCES)]);
    items
}

/// The menu bar's rows for the options of `group`.
pub(super) fn rows(group: Group) -> impl Iterator<Item = Node> {
    of_group(group).map(|(_, option)| c(option.label, option.id))
}

/// Flips the preference of `option` and returns its new value. Smart Guides itself stays as it is.
pub(super) fn run(app: &mut VectorcraftApp, option: &GuideOption, params: &Value) -> Result<Value, String> {
    takes_no_parameters(option.id, params)?;
    let on = !option.is_on(&app.session.prefs);
    app.run("prefs.set", json!({"key": option.key, "value": on}))?;
    crate::prefs_dialog::snapshot(app);
    Ok(json!(on))
}

/// Opens Preferences at Smart Guides.
pub(super) fn open_preferences(app: &mut VectorcraftApp, params: &Value) -> Result<Value, String> {
    takes_no_parameters(PREFERENCES, params)?;
    app.run("edit.preferences", json!({"category": "Smart Guides"}))
}

/// Refuses parameters for command `id`, which takes none.
fn takes_no_parameters(id: &str, params: &Value) -> Result<(), String> {
    if params.is_null() || params.as_object().is_some_and(|p| p.is_empty()) { Ok(()) } else { Err(format!("{id} takes no parameters")) }
}
