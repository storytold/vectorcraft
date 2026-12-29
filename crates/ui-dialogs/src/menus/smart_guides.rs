//! What the dialogs and panels of this crate use of the app's `menus::smart_guides`.

use vectorcraft_engine::Prefs;

/// The command that turns Construction Guides on and off.
pub const CONSTRUCTION: &str = "view.smartGuides.construction";

/// The command that sets the angles the construction guides follow to one of `ANGLE_SETS`.
pub const ANGLES: &str = "view.smartGuides.constructionAngles";

/// Where the menus show an option.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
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

/// A Smart Guides preference that a command turns on and off.
#[derive(Clone, Copy, Debug)]
pub struct GuideOption {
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
    pub fn is_on(&self, prefs: &Prefs) -> bool {
        (self.on)(prefs)
    }

    /// The tooltip of its rows and its button, translated ([`tip`]).
    pub fn tip(&self, guides: bool) -> String {
        tip(self.id, self.key, guides)
    }
}

/// Why command `id` has no effect now, in English: it is a choice that needs Smart Guides, and `guides` says they are
/// off.
pub fn idle_reason(id: &str, guides: bool) -> Option<&'static str> {
    let needs_guides = id == ANGLES || option(id).is_some_and(|option| option.needs_guides);
    (needs_guides && !guides).then_some(tl_later!("Has no effect while Smart Guides is off."))
}

/// The tooltip of command `id`, which sets preference `key`, translated: what the preference does, as the Preferences
/// window says it, then [`idle_reason`].
pub fn tip(id: &str, key: &str, guides: bool) -> String {
    let what = crate::prefs_dialog::description(key).map(|sentence| tl!(sentence));
    let lines: Vec<&str> = what.into_iter().chain(idle_reason(id, guides).map(|reason| tl!(reason))).collect();
    lines.join("\n")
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
pub const ANGLE_TICKS: GuideOption =
    with_guides("view.smartGuides.rotationAngleTicks", "rotationAngleTicks", "Angle Ticks While Rotating", Group::Angles, |p| p.rotation_angle_ticks);

/// Ctrl Locks the Rotation Line to an Axis: hold Ctrl while rotating to snap the pointer line to
/// the nearest horizontal or vertical axis.
pub const CTRL_AXIS_LOCK: GuideOption = with_guides(
    "view.smartGuides.rotationCtrlAxisLock",
    "rotationCtrlAxisLock",
    "Ctrl Locks the Rotation Line to an Axis",
    Group::Angles,
    |p| p.rotation_ctrl_axis_lock,
);

/// Level Guides While Rotating, which the Rotate tool's Control bar also shows.
pub const LEVEL_GUIDES: GuideOption =
    with_guides("view.smartGuides.rotationLevelGuides", "rotationLevelGuides", "Level Guides While Rotating", Group::Angles, |p| {
        p.rotation_level_guides
    });

/// The options, in the order their menus show them.
pub static OPTIONS: [GuideOption; 17] = [
    always("view.allowSnapping", "allowSnapping", "Allow Snapping", Group::Allow, |p| p.allow_snapping),
    always("view.snapActiveArtboardOnly", "snapActiveArtboardOnly", "Snap Only to the Active Artboard", Group::Scope, |p| {
        p.snap_active_artboard_only
    }),
    always("view.snapIsolatedGroupOnly", "snapIsolatedGroupOnly", "Snap Only Inside the Isolated Group", Group::Scope, |p| {
        p.snap_isolated_group_only
    }),
    // Snap to Grid's marks follow Alignment Guides with Smart Guides off too.
    always("view.smartGuides.alignment", "alignmentGuides", "Alignment Guides", Group::Guides, |p| p.alignment_guides),
    with_guides(CONSTRUCTION, "constructionGuides", "Construction Guides", Group::Guides, |p| p.construction_guides),
    with_guides("view.smartGuides.spacing", "spacingGuides", "Spacing Guides", Group::Guides, |p| p.spacing_guides),
    with_guides("view.smartGuides.drawingSpacing", "drawingSpacingGuides", "Drawing Spacing Guides", Group::Guides, |p| p.drawing_spacing_guides),
    with_guides("view.smartGuides.distance", "distanceGuides", "Invoke Distance Guides", Group::Guides, |p| p.distance_guides),
    with_guides("view.smartGuides.objectHighlighting", "objectHighlighting", "Object Highlighting", Group::Labels, |p| p.object_highlighting),
    with_guides("view.smartGuides.anchorPathLabels", "anchorPathLabels", "Anchor/Path Labels", Group::Labels, |p| p.anchor_path_labels),
    always("view.smartGuides.measurementLabels", "measurementLabels", "Measurement Labels", Group::Labels, |p| p.measurement_labels),
    always("view.smartGuides.transformTools", "transformToolsGuides", "Transform Tools", Group::Labels, |p| p.transform_tools_guides),
    ANGLE_TICKS,
    CTRL_AXIS_LOCK,
    LEVEL_GUIDES,
    with_guides("view.smartGuides.typePathAngleTicks", "typePathAngleTicks", "Angle Ticks for Type on a Path", Group::Angles, |p| {
        p.type_path_angle_ticks
    }),
    with_guides("view.smartGuides.snapToLastLocation", "snapToLastLocation", "Snap to Last Location", Group::Snapping, |p| p.snap_to_last_location),
];

/// The option command `id` turns on and off.
pub fn option(id: &str) -> Option<&'static GuideOption> {
    OPTIONS.iter().find(|option| option.id == id)
}
