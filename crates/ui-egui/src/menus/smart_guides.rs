//! The choices of Preferences › Smart Guides that menus also offer: the Smart Guides menu of the Control and status bars
//! and the View › Smart Guides submenu show the same rows from [`SECTIONS`], and the Snapping menus show [`Group::Allow`]
//! and [`Group::Scope`]. Each choice is a command that flips the preference itself, so the menus, the Preferences window,
//! `prefs.get` and `prefs.set` share one value.

use craft::behavior::IconId;
use vectorcraft_engine::Prefs;
pub(crate) use vectorcraft_engine::cmd::prefscmds::CONSTRUCTION_ANGLES as ANGLE_SETS;
use vectorcraft_ui_dialogs::menus::smart_guides::tip;
pub(crate) use vectorcraft_ui_dialogs::menus::smart_guides::{
    ANGLE_TICKS, ANGLES, CONSTRUCTION, Group, GuideOption, LEVEL_GUIDES, OPTIONS, SHIFT_STEP, STEP_CHOICES, STEPS, StepOption, TICK_STEP,
    idle_reason, option, step,
};

use super::{Node, Sep, Value, VectorcraftApp, c, cp, heading, json, sub};

/// The command that turns Smart Guides on and off.
pub(crate) const SMART_GUIDES: &str = "view.smartGuides";

/// The command that opens Preferences at its Smart Guides page.
pub(crate) const PREFERENCES: &str = "view.smartGuides.preferences";

/// The label of [`PREFERENCES`].
pub(crate) const PREFERENCES_LABEL: &str = "Smart Guides Preferences…";

/// The label of the submenu of [`ANGLES`], under Construction Guides.
pub(crate) const ANGLES_LABEL: &str = "Construction Guide Angles";

/// The sections of the Smart Guides menus after the Smart Guides switch, each with its heading.
pub(crate) const SECTIONS: [(Group, &str); 4] =
    [(Group::Guides, "Guides"), (Group::Labels, "Highlights and Labels"), (Group::Angles, "Angles"), (Group::Snapping, "Snapping")];

/// The heading over the [`Group::Scope`] rows of the Snapping menus.
pub(crate) const SCOPE_HEADING: &str = "Snapping Scope";

/// The preference [`ANGLES`] sets.
const ANGLES_KEY: &str = "constructionAngles";

/// The tooltip of the Construction Guide Angles submenu's row in the Smart Guides menu, translated ([`tip`]). What the
/// Preferences window says of the angles names Construction Guides, so a row dimmed while they are off is explained.
pub(crate) fn angles_tip(guides: bool) -> String {
    tip(ANGLES, ANGLES_KEY, guides)
}

/// Why the rows of command `id` are dimmed, in English: Construction Guides is off for [`ANGLES`], or Angle Ticks While
/// Rotating for [`TICK_STEP`].
pub(crate) fn off_reason(prefs: &Prefs, id: &str) -> Option<&'static str> {
    match id {
        ANGLES if !prefs.construction_guides => Some("turn on Construction Guides first"),
        TICK_STEP if !prefs.rotation_angle_ticks => Some("turn on Angle Ticks While Rotating first"),
        _ => None,
    }
}

/// Whether the submenu with the rows `children` is one whose rows are dimmed ([`off_reason`]).
pub(super) fn dims_submenu(prefs: &Prefs, children: &[Node]) -> bool {
    matches!(children.first(), Some(Node::Item(it)) if off_reason(prefs, &it.command.id).is_some())
}

/// The place in [`ANGLE_SETS`] of the set in use. A name that is none of them, as a hand-edited preferences file can
/// hold, stands for the default, as it does for the guides ([`vectorcraft_tools::guides::construction_angles`]).
pub(crate) fn angle_set(prefs: &Prefs) -> usize {
    ANGLE_SETS.iter().position(|(set, _)| *set == prefs.construction_angles).unwrap_or(0)
}

/// Whether each of [`OPTIONS`] is on, in their order.
pub(crate) type States = [bool; OPTIONS.len()];

/// [`States`] as `prefs` has them.
pub(crate) fn states(prefs: &Prefs) -> States {
    std::array::from_fn(|i| OPTIONS[i].is_on(prefs))
}

/// The steps of [`STEPS`] in use, in their order, in degrees.
pub(crate) fn steps(prefs: &Prefs) -> [f64; 2] {
    std::array::from_fn(|i| STEPS[i].step(prefs))
}

/// The option of [`STEPS`] whose submenu comes right under the row of option `id`: the ticks' step under Angle Ticks While
/// Rotating, and Shift's, which needs no guides, under the last row of the Angles section.
pub(crate) fn step_under(id: &str) -> Option<&'static StepOption> {
    if id == ANGLE_TICKS.id {
        return step(TICK_STEP);
    }
    let last = OPTIONS.iter().rfind(|option| option.group == Group::Angles)?;
    step(SHIFT_STEP).filter(|_| id == last.id)
}

/// The options of `group`, each with its place in [`OPTIONS`] and [`States`].
pub(crate) fn of_group(group: Group) -> impl Iterator<Item = (usize, &'static GuideOption)> {
    OPTIONS.iter().enumerate().filter(move |(_, option)| option.group == group)
}

/// The icon of command `id` in the Smart Guides menu, the one its button on a custom toolbar shows.
pub(crate) fn icon(id: &str) -> Option<IconId> {
    crate::custom_toolbars::items::icon(id, crate::icons::ToolIcons::Current).map(IconId::new)
}

/// The submenu of `step`: the ready steps, then the row that asks for another.
fn step_menu(step: &StepOption) -> Node {
    let ready = STEP_CHOICES.iter().map(|(label, degrees)| cp(label, step.id, json!({ "angle": degrees })));
    sub(step.label, ready.chain([Sep, c(step.other, step.id)]).collect())
}

/// The rows of View › Smart Guides: the switch, the sections, with the angles under Construction Guides and the rotation
/// steps ([`step_under`]), and the way to the Preferences page.
pub(super) fn menu_items() -> Vec<Node> {
    let mut items = vec![c("Smart Guides", SMART_GUIDES)];
    for (group, title) in SECTIONS {
        items.extend([Sep, heading(title)]);
        for (_, option) in of_group(group) {
            items.push(c(option.label, option.id));
            if option.id == CONSTRUCTION {
                let sets = ANGLE_SETS.iter().map(|(set, label)| cp(label, ANGLES, json!({ "angles": set })));
                items.push(sub(ANGLES_LABEL, sets.collect()));
            }
            items.extend(step_under(option.id).map(step_menu));
        }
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

/// Sets the angles the construction guides follow to the set `angles` names, or with no parameters reads the set in use.
/// Returns that set. Construction Guides itself stays as it is, and a refused call changes nothing.
pub(super) fn run_angles(app: &mut VectorcraftApp, params: &Value) -> Result<Value, String> {
    if !params.is_null() && params.as_object().is_none_or(|p| !p.is_empty()) {
        let (set, _) = params
            .as_object()
            .filter(|p| p.len() == 1)
            .and_then(|p| p.get("angles"))
            .and_then(Value::as_str)
            .and_then(|wanted| ANGLE_SETS.iter().find(|(set, _)| *set == wanted))
            .ok_or_else(|| {
                let sets: Vec<&str> = ANGLE_SETS.iter().map(|(set, _)| *set).collect();
                format!("{ANGLES} takes only `angles`, one of {}", sets.join(", "))
            })?;
        app.run("prefs.set", json!({"key": ANGLES_KEY, "value": set}))?;
        crate::prefs_dialog::snapshot(app);
    }
    Ok(json!({"angles": ANGLE_SETS[angle_set(&app.session.prefs)].0}))
}

/// Whether the row of [`ANGLES`] with `params` names the set in use.
pub(super) fn is_angle_set(prefs: &Prefs, params: &Value) -> bool {
    params.get("angles").and_then(Value::as_str) == Some(ANGLE_SETS[angle_set(prefs)].0)
}

/// Sets `step` to `angle` degrees, or with no parameters reads it. Returns the step in use. The options that use it stay
/// as they are, and a refused call changes nothing.
pub(super) fn run_step(app: &mut VectorcraftApp, step: &StepOption, params: &Value) -> Result<Value, String> {
    if !params.is_null() && params.as_object().is_none_or(|p| !p.is_empty()) {
        let angle = params
            .as_object()
            .filter(|p| p.len() == 1)
            .and_then(|p| p.get("angle"))
            .filter(|angle| angle.is_number())
            .ok_or_else(|| format!("{} takes only `angle`, a number of degrees", step.id))?;
        app.run("prefs.set", json!({"key": step.key, "value": angle}))?;
        crate::prefs_dialog::snapshot(app);
    }
    Ok(json!({"angle": step.step(&app.session.prefs)}))
}

/// Whether a row of `step` with `params` names the step in use. An `angle` that is not a number names no step, and
/// [`run_step`] refuses it.
pub(super) fn is_step(prefs: &Prefs, step: &StepOption, params: &Value) -> bool {
    // test-lint: allow ignored-type this only marks the row, and `run_step` refuses an angle of another type
    params.get("angle").and_then(Value::as_f64).is_some_and(|angle| same_step(angle, step.step(prefs)))
}

/// Whether two steps are the same one, but for rounding.
pub(crate) fn same_step(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

/// The parameters of the dialog (`ui.paramDialog`) that asks for the values of command `id`, opened on the ones in use;
/// `None` for a command that is not [`ANGLES`] or one of [`STEPS`].
pub(crate) fn dialog(prefs: &Prefs, id: &str) -> Option<Value> {
    let (label, params) = match step(id) {
        Some(step) => (step.label, json!({"angle": step.step(prefs)})),
        None if id == ANGLES => (ANGLES_LABEL, json!({"angles": ANGLE_SETS[angle_set(prefs)].0})),
        None => return None,
    };
    Some(json!({"command": id, "label": label, "params": params}))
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
