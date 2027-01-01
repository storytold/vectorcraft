//! Pathfinder panel: Shape Modes (+ Expand) and Pathfinders, with icons drawn for VectorCraft.
//! Alt-clicking a Shape Mode makes a compound shape; with members of one selected, a Shape Mode
//! sets theirs.

use std::sync::Arc;

use craft::behavior::{IconId, Mixed};
use craft::keymap::{Chord, CommandRef};
use craft::theme::{ColorToken, Srgba};
use craft::ui::buttons::{Button, IconButton, ToggleButton};
use craft::ui::contract::{Bind, Gap, MemoProps, Props as _, Show as _, ShowContainer as _, TooltipSpec};
use craft::ui::layout_components::Row;
use craft::ui::menu::PanelRow;
use craft::ui::primitives::{Glyph, IconSpec, paint_icon};
use craft::ui::runtime::commands::{CommandState, CommandStates};
use craft::ui::runtime::env::Direction;
use craft::ui::style::UiTokens;
use egui::{Align2, Color32, FontId, Painter, Rect, Stroke, Ui, vec2};
use serde_json::{Value, json};
use vectorcraft_engine::cmd::{OperandTaker, operand_count};
use vectorcraft_engine::doc::ShapeMode;

use crate::VectorcraftApp;

pub const SHAPE_MODES: [(&str, &str, &str); 4] = [
    ("dc-pf-unite", "Unite", "unite"),
    ("dc-pf-minus-front", "Minus Front", "minusFront"),
    ("dc-pf-intersect", "Intersect", "intersect"),
    ("dc-pf-exclude", "Exclude", "exclude"),
];

pub const PATHFINDERS: [(&str, &str, &str); 6] = [
    ("dc-pf-divide", "Divide", "divide"),
    ("dc-pf-trim", "Trim", "trim"),
    ("dc-pf-merge", "Merge", "merge"),
    ("dc-pf-crop", "Crop", "crop"),
    ("dc-pf-outline", "Outline", "outline"),
    ("dc-pf-minus-back", "Minus Back", "minusBack"),
];

/// Returns the minimum number of operands required by a Pathfinder operation.
pub(crate) fn minimum_operands(op: &str) -> usize {
    if matches!(op, "unite" | "outline" | "divide") { 1 } else { 2 }
}

/// The panel name for one of the ten repeatable Shape Mode or Pathfinder operations.
pub fn operation_label(op: &str) -> Option<&'static str> {
    SHAPE_MODES.into_iter().chain(PATHFINDERS).find(|(_, _, id)| *id == op).map(|(_, label, _)| label)
}

/// [`operation_label`] in the UI language: the `@id` row of the operation's command, else the row of
/// its English name. Outline is also the name of a view mode, which some languages call by another
/// word.
pub(crate) fn operation_name(op: &str) -> Option<&'static str> {
    operation_label(op).map(|label| crate::i18n::t_id(&format!("object.pathfinder.{op}"), label))
}

fn run_op(app: &mut VectorcraftApp, op: &str) {
    // The command path reports a failed operation in the status bar.
    let _ = app.run(&format!("object.pathfinder.{op}"), json!({}));
}

/// Repeat the last successful Shape Mode or Pathfinder operation on the current selection.
pub fn repeat(app: &mut VectorcraftApp) -> Result<Value, String> {
    match app.last_pathfinder.clone() {
        Some(op) => {
            let min = minimum_operands(&op);
            if operands_for(app, &op) < min {
                return Err(selection_hint(min).into());
            }
            app.run(&format!("object.pathfinder.{op}"), json!({}))
        }
        None => Err("no Pathfinder operation applied yet".into()),
    }
}

/// How many operands the selection gives a Shape Mode, counted up to two for several objects. A
/// single object contributes the shapes the operation takes from it, including the leaves of nested groups
/// (#1450, #1635). Hidden objects give none.
pub(crate) fn operands(app: &VectorcraftApp) -> usize {
    count_operands(app, OperandTaker::ShapeMode)
}

/// [`operands`] for operation `op`, one of [`SHAPE_MODES`] or [`PATHFINDERS`].
pub(crate) fn operands_for(app: &VectorcraftApp, op: &str) -> usize {
    let pathfinder = matches!(op, "divide" | "trim" | "merge" | "crop" | "outline");
    count_operands(app, if pathfinder { OperandTaker::Pathfinder } else { OperandTaker::ShapeMode })
}

/// The count that the Shape Mode buttons are on by. A click that makes a compound shape, with Alt held or by
/// the Compound Shapes setting but not both, takes two selected objects whether they show or not. Another
/// click takes the [`operands`].
pub(crate) fn button_operands(app: &VectorcraftApp, ui: &Ui) -> usize {
    let makes_compound = ui.input(|i| i.modifiers.alt) != app.ui.shape_modes_compound;
    let selected = if makes_compound { super::selection_len(app).min(2) } else { 0 };
    operands(app).max(selected)
}

/// The operands that the selection gives `taker`.
fn count_operands(app: &VectorcraftApp, taker: OperandTaker) -> usize {
    app.session.active().map_or(0, |d| operand_count(&d.doc, &d.selection.objects, taker))
}

/// A Shape Mode's icon. While `mixed` (the selected members' modes differ) a question mark sits on a
/// disc of the panel color in its lower right corner, so it reads over the icon.
#[derive(MemoProps)]
struct ShapeModeGlyph {
    icon: IconId,
    mixed: bool,
}

impl Glyph for ShapeModeGlyph {
    fn paint(&self, painter: &Painter, tokens: &UiTokens, rect: Rect, _color: Color32, _mirrored: bool) {
        // The icon has no reading direction, so left to right draws it as it is.
        paint_icon(painter, tokens, Direction::Ltr, rect, &IconSpec::svg(self.icon.clone()));
        if !self.mixed {
            return;
        }
        let token = |t: ColorToken| Color32::from(Srgba::from(tokens.tokens().color(t)));
        let side = (rect.width() * 0.42).round();
        let mark = Rect::from_min_size(rect.right_bottom() - vec2(side, side), vec2(side, side));
        let painter = painter.with_clip_rect(rect);
        painter.circle_filled(mark.center(), side * 0.5, token(ColorToken::SurfacePanel));
        painter.circle_stroke(mark.center(), side * 0.5, Stroke::new(1.0, token(ColorToken::LineBorder)));
        painter.text(mark.center(), Align2::CENTER_CENTER, "?", FontId::proportional(side * 0.8), token(ColorToken::TextNormal));
    }
}

/// The tooltip of an operation button: `name`, as shown, and what operation `op` needs while it is off.
fn tip(name: &str, op: &str) -> TooltipSpec {
    TooltipSpec::new(name.to_string()).disabled_text(tl!(selection_hint(minimum_operands(op))).to_string())
}

const UNITE_ALT_HINT: &str = tl_later!("Hold Alt to unite a single path");

fn selection_hint(minimum: usize) -> &'static str {
    if minimum == 1 { "Select Art" } else { "Select two or more objects, or a group" }
}

/// A Shape Mode button activated: Alt makes a compound shape of the selection in `mode`; with
/// members of compound shapes selected they take `mode`, and an explanatory status appears when they all have it
/// already; otherwise operation `op` runs. With the Compound Shapes add-on's setting on, a click on
/// the selection (not on members) makes the compound shape and Alt gives the permanent result.
/// Every Shape Mode button goes through here: this panel's, the Properties panel's and the
/// Contextual Task Bar's Unite (#6333).
pub(crate) fn shape_mode(app: &mut VectorcraftApp, op: &str, mode: ShapeMode, members: bool, alt: bool) {
    if members {
        if alt {
            crate::menus::invoke(app, "object.compoundShape.make", json!({"mode": mode.name()}));
        } else if !vectorcraft_engine::cmd::selected_member_modes(&app.session).iter().all(|m| *m == mode) {
            crate::menus::invoke(app, "object.compoundShape.setMode", json!({"mode": mode.name()}));
        } else {
            app.status("Members already use this mode. For a permanent result, select their containing compound shapes and choose Expand Compound Shape in the Pathfinder panel.");
        }
    } else if alt != app.ui.shape_modes_compound {
        if super::selection_len(app) >= 2 {
            crate::menus::invoke(app, "object.compoundShape.make", json!({"mode": mode.name()}));
        } else {
            app.status(selection_hint(2));
        }
    } else {
        run_op(app, op);
    }
}

/// The shortcuts for a Shape Mode while it runs its Pathfinder command.
pub(crate) fn shape_mode_shortcuts(app: &VectorcraftApp, command: &str, members: bool, alt: bool) -> Arc<[Chord]> {
    if members || alt != app.ui.shape_modes_compound {
        return Arc::default();
    }
    crate::menus::all_shortcuts_of(app, command)
}

/// The shortcut tooltip for a Shape Mode that runs its Pathfinder command.
pub(crate) fn shape_mode_shortcut_tip(app: &VectorcraftApp, command: &str, name: &str, members: bool, alt: bool) -> Option<String> {
    let chords = shape_mode_shortcuts(app, command, members, alt);
    (!chords.is_empty()).then(|| crate::keymap::with_keys(name, &chords))
}

/// The modifier, setting and shortcut inputs of the retained Shape Mode buttons.
pub(crate) fn shortcut_inputs(app: &VectorcraftApp, ctx: &egui::Context) -> impl PartialEq + Send + Sync + use<> {
    let chords = crate::menus::command_chords(app);
    (
        ctx.input(|i| i.modifiers.alt),
        app.ui.shape_modes_compound,
        SHAPE_MODES.map(|(_, _, op)| chords(&CommandRef::new(format!("object.pathfinder.{op}")))),
    )
}

/// The four Shape Mode buttons, in [`SHAPE_MODES`]'s order, each with the icon `icons` names for
/// it: the Pathfinder panel's and the Properties panel's. A click goes through [`shape_mode`].
pub(crate) fn shape_mode_buttons(app: &mut VectorcraftApp, ui: &mut Ui, icons: [&'static str; 4]) {
    let n = button_operands(app, ui);
    // The modes of the compound-shape members selected: their Shape Mode button lights when they
    // share one, and every Shape Mode button shows a question mark when they differ.
    let modes = vectorcraft_engine::cmd::selected_member_modes(&app.session);
    let shared = modes.first().copied().filter(|m| modes.iter().all(|x| x == m));
    let mixed = !modes.is_empty() && shared.is_none();
    // Selected members can always take a mode.
    let count = if modes.is_empty() { n } else { n.max(2) };
    let alt = ui.input(|i| i.modifiers.alt);
    for (((_, label, op), mode), icon) in SHAPE_MODES.into_iter().zip(ShapeMode::ALL).zip(icons) {
        let glyph = ShapeModeGlyph { icon: IconId::new(icon), mixed };
        // The glyph paints the icon in its own inks, so it is used only for the question mark (mixed modes
        // keep the buttons on). Otherwise the button paints the set icon, dimmed while it is off.
        let spec = if mixed { IconSpec::glyph(&glyph) } else { IconSpec::svg(IconId::new(icon)) };
        let value = if mixed { Mixed::Mixed } else { Mixed::Same(shared == Some(mode)) };
        let name = operation_name(op).unwrap_or(label);
        let tooltip = if op == "unite" && count == 1 && app.ui.shape_modes_compound && !alt {
            TooltipSpec::new(tl!(UNITE_ALT_HINT).to_string())
        } else {
            let shortcut = shape_mode_shortcut_tip(app, &format!("object.pathfinder.{op}"), name, !modes.is_empty(), alt);
            tip(shortcut.as_deref().unwrap_or(name), op)
        };
        let out = ToggleButton::new(name.to_string(), Bind::given(value))
            .icon(spec)
            .icon_only()
            .enabled(count >= minimum_operands(op))
            .tooltip(tooltip)
            .show(ui);
        if !out.events.is_empty() {
            shape_mode(app, op, mode, !modes.is_empty(), out.activation_mods.alt);
        }
    }
}

pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    crate::panels::subheading(tl!("Shape Modes:")).show(ui, |ui, _| {
        Row::new().gap(Gap::Item).show(ui, |ui, _| {
            shape_mode_buttons(app, ui, SHAPE_MODES.map(|(icon, _, _)| icon));
            Button::command(CommandRef::new("object.compoundShape.expand"))
                .label(tl!("Expand").to_string())
                .tooltip(TooltipSpec::new(tl!("Expand Compound Shape").to_string()))
                .show(ui);
        });
    });
    crate::panels::subheading(tl!("Pathfinders:")).show(ui, |ui, _| {
        Row::new().gap(Gap::Item).show(ui, |ui, _| {
            for (icon, label, op) in PATHFINDERS {
                IconButton::command(IconSpec::svg(IconId::new(icon)), CommandRef::new(format!("object.pathfinder.{op}")))
                    .tooltip(tip(operation_name(op).unwrap_or(label), op))
                    .show(ui);
            }
        });
    });
}

/// Pathfinder panel › Trap…: the Trap dialog (`object.pathfinder.trap`'s options) for two or more
/// objects.
pub fn open_trap(app: &mut VectorcraftApp) {
    let params = vectorcraft_effects::trap::command_defaults();
    super::run_or_report(app, "ui.paramDialog", json!({"command": "object.pathfinder.trap","label": "Trap", "params": params}));
}

/// The rows of the panel menu; each is a command, which supplies its label, enabled state and action.
pub(crate) fn menu_rows(_app: &VectorcraftApp) -> Vec<PanelRow> {
    let row = |id: &str| PanelRow::Command(CommandRef::new(id));
    vec![
        row("ui.pathfinder.trap"),
        row("pathfinder.repeat"),
        row("object.pathfinder.options"),
        PanelRow::Separator,
        row("object.compoundShape.make"),
        row("object.compoundShape.release"),
        row("object.compoundShape.expand"),
    ]
}

/// The states of the panel's own menu commands; the others read the commands' own rules.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    let two = count_operands(app, OperandTaker::Trap) >= 2;
    states.set(CommandRef::new("ui.pathfinder.trap"), CommandState::new().enabled(two).title(tl!("Trap…")));
}

/// Runs the panel's own menu commands; `None` for any other id.
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, _params: &Value) -> Option<Result<Value, String>> {
    (id == "ui.pathfinder.trap").then(|| {
        open_trap(app);
        Ok(Value::Null)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use craft::automation::actions::{Action, ActionStep};
    use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog};
    use egui::Modifiers;
    use vectorcraft_engine::doc::{NodeId, NodeKind};

    include!("../tests/support/panels/pathfinder/tests.rs");

    /// #1635: a stroked object expanded inside a group leaves a group holding one group (its fill
    /// and its outlined stroke). The Shape Modes take the group's shapes, so they stay enabled, and
    /// Unite merges the fill and the stroke into one path.
    #[test]
    fn shape_modes_take_the_shapes_of_an_expanded_stroke_in_a_group() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        app.run("stroke.set", json!({"weight": 10})).unwrap();
        app.run("object.group", json!({})).unwrap();
        app.run("object.expand", json!({})).unwrap();
        let doc = &app.session.active().unwrap().doc;
        let group = doc.node(*app.session.active().unwrap().selection.objects.first().unwrap()).unwrap();
        let members = group.children().unwrap();
        assert_eq!(members.len(), 1, "one member: the expanded rectangle");
        assert!(matches!(members[0].kind, NodeKind::Group { .. }), "the fill and the outlined stroke, grouped");
        assert_eq!(operands(&app), 2, "the fill and the outlined stroke");
        let id = app.run("object.pathfinder.unite", json!({})).unwrap()["ids"][0].as_u64().unwrap();
        let united = app.session.active().unwrap().doc.node(NodeId(id)).unwrap();
        assert!(matches!(united.kind, NodeKind::Path { .. }), "one path, the stroke's inner edge gone: {:?}", united.kind);
        let b = united.geometric_bounds().unwrap();
        assert_eq!((b.x0, b.y0, b.x1, b.y1), (5.0, 5.0, 65.0, 65.0), "the stroke's outer edge");
    }

    /// A Shape Mode button names the shortcut of its command in its hover text while a click runs that command. It names
    /// none while a click makes a compound shape, which the shortcut does not do.
    #[test]
    fn a_shape_mode_names_its_shortcut_while_a_click_runs_the_command() {
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut panel = Panel::new(two_squares(), show);
        panel.app().run("shortcuts.set", json!({"id": "object.pathfinder.unite", "shortcut": "Shift+F11", "force": true})).unwrap();
        let named = crate::keymap::with_keys("Unite", &[craft::keymap::Chord::parse("Shift+F11").unwrap()]);
        for (compound, mods, wanted) in [
            (false, Modifiers::NONE, [1, 0]),
            (true, Modifiers::NONE, [0, 1]),
            // Alt turns what a click makes the other way.
            (true, Modifiers::ALT, [1, 0]),
            (false, Modifiers::ALT, [0, 1]),
        ] {
            panel.app().ui.shape_modes_compound = compound;
            panel.frame_with(vec![egui::Event::ModifiersChanged(mods)]);
            hover_unite(&mut panel);
            let shown = [named.as_str(), "Unite"].map(|text| panel.painted(text).len());
            assert_eq!(shown, wanted, "compound {compound}, {mods:?}: {:?}", panel.texts());
        }
    }

    fn hover_unite(panel: &mut Panel) {
        panel.hover("Unite");
        panel.advance(2.0);
        panel.frame();
        panel.frame();
    }

    #[test]
    fn a_shape_mode_omits_the_shortcut_for_a_selected_compound_shape_member() {
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = two_squares();
        app.run("object.compoundShape.make", json!({"mode": "subtract"})).unwrap();
        let st = app.session.active().unwrap();
        let shape = st.doc.node(st.selection.objects[0]).unwrap();
        let member = shape.children().unwrap().last().unwrap().id;
        app.run("select.set", json!({"ids": [member.0]})).unwrap();
        assert_eq!(vectorcraft_engine::cmd::selected_member_modes(&app.session), [ShapeMode::Subtract]);
        let mut panel = Panel::new(app, show);
        panel.app().run("shortcuts.set", json!({"id": "object.pathfinder.unite", "shortcut": "Shift+F11", "force": true})).unwrap();
        hover_unite(&mut panel);
        let named = crate::keymap::with_keys("Unite", &[craft::keymap::Chord::parse("Shift+F11").unwrap()]);
        assert!(!panel.painted("Unite").is_empty());
        assert!(panel.painted(&named).is_empty(), "{:?}", panel.texts());
    }

    #[test]
    fn unite_on_one_path_shows_the_alt_hint_and_then_the_shortcut() {
        crate::i18n::set_current(crate::i18n::Lang::EN);
        let mut app = two_squares();
        let path = app.session.active().unwrap().selection.objects[0];
        app.run("select.set", json!({"ids": [path.0]})).unwrap();
        app.ui.shape_modes_compound = true;
        let mut panel = Panel::new(app, show);
        panel.app().run("shortcuts.set", json!({"id": "object.pathfinder.unite", "shortcut": "Shift+F11", "force": true})).unwrap();
        hover_unite(&mut panel);
        assert!(!panel.painted(UNITE_ALT_HINT).is_empty(), "{:?}", panel.texts());
        panel.frame_with(vec![egui::Event::ModifiersChanged(Modifiers::ALT)]);
        hover_unite(&mut panel);
        let named = crate::keymap::with_keys("Unite", &[craft::keymap::Chord::parse("Shift+F11").unwrap()]);
        assert!(!panel.painted(&named).is_empty(), "{:?}", panel.texts());
        assert!(panel.painted(UNITE_ALT_HINT).is_empty());
    }

    /// Whether the panel menu's Trap… row is enabled, as the panel menu shows it.
    fn trap_enabled(app: &VectorcraftApp) -> bool {
        let mut states = CommandStates::new();
        menu_states(app, &mut states);
        states.get(&CommandRef::new("ui.pathfinder.trap")).is_some_and(CommandState::is_enabled)
    }

    /// The Shape Modes, Trap and Repeat each count what takes part in their own operation. A hidden square
    /// does not count. The copy that a group's Transform makes of its only square counts, except for Trap,
    /// whose traps go inside this group and are made from its shapes without the effect. A live compound shape
    /// still takes two selected objects.
    #[test]
    fn the_panel_counts_what_takes_part_in_each_operation() {
        let on = |app: &VectorcraftApp| [operands(app) >= 2, trap_enabled(app), crate::menus::enabled(app, "pathfinder.repeat")];
        let mut app = two_squares();
        app.run("object.pathfinder.minusFront", json!({})).unwrap();
        select_two_squares(&mut app, 110.0);
        assert_eq!(on(&app), [true; 3], "two squares");

        let squares = app.session.active().unwrap().selection.objects.clone();
        app.session
            .edit("Hide", |d, _| {
                d.node_mut(squares[1]).unwrap().visible = false;
                Ok(())
            })
            .unwrap();
        app.run("select.set", json!({"ids": squares.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
        assert_eq!(crate::panels::selection_len(&app), 2, "the hidden square stays selected");
        assert_eq!(on(&app), [false; 3], "one of the two is hidden");

        app.run("select.set", json!({"ids": [squares[0].0]})).unwrap();
        app.run("stroke.set", json!({"weight": 2})).unwrap();
        let group = app.run("object.group", json!({})).unwrap()["id"].clone();
        let copy = json!({"moveH": 20, "copies": 1});
        app.run("effect.apply", json!({"ids": [group], "effect": "distort.transform", "params": copy})).unwrap();
        assert_eq!(on(&app), [true, false, true], "the only square of a group and its copy");
        shape_mode(&mut app, "minusFront", ShapeMode::Subtract, false, true);
        assert_eq!(compound_shapes(&app), 0, "one object makes no compound shape");
    }

    /// With two objects selected, one of them hidden, the Shape Mode buttons of both panels are on while a
    /// click makes a compound shape, which takes hidden objects too: with Alt held, or without it when the
    /// Compound Shapes setting is on. They are off for the permanent result, which has only one shape.
    #[test]
    fn shape_modes_make_a_compound_shape_with_a_hidden_object() {
        let section: fn(&mut VectorcraftApp, &mut Ui) = crate::panels::properties::pathfinder_section;
        for (what, draw) in [("Pathfinder", show as fn(&mut VectorcraftApp, &mut Ui)), ("Properties", section)] {
            for by_setting in [false, true] {
                let mut app = two_squares();
                app.ui.shape_modes_compound = by_setting;
                let ids = app.session.active().unwrap().selection.objects.clone();
                app.session
                    .edit("Hide", |d, _| {
                        d.node_mut(ids[1]).unwrap().visible = false;
                        Ok(())
                    })
                    .unwrap();
                app.run("select.set", json!({"ids": ids.iter().map(|id| id.0).collect::<Vec<_>>()})).unwrap();
                let mut p = Panel::new(app, draw);
                p.frame();
                let on = ["Minus Front", "Intersect", "Exclude"].map(|name| p.enabled(name));
                assert_eq!(on, [by_setting; 3], "{what} without Alt, setting {by_setting}");
                let (permanent, compound) = if by_setting { (Modifiers::ALT, Modifiers::NONE) } else { (Modifiers::NONE, Modifiers::ALT) };
                let before = objects(&p.app());
                p.click_with("Minus Front", permanent);
                assert_eq!(objects(&p.app()), before, "{what}, permanent, setting {by_setting}");
                p.click_with("Minus Front", compound);
                assert_eq!(compound_shapes(&p.app()), 1, "{what}, compound, setting {by_setting}");
            }
        }
    }

    /// The panel menu's Trap… is enabled for two objects and opens the Trap options; OK adds the
    /// trap above them as one selected group in one undo step.
    #[test]
    fn trap_opens_its_options_and_ok_traps_the_selection() {
        let mut app = windowed();
        let mut rect = |x: f64, color: &str| {
            let id = app.run("shape.rectangle", json!({"x": x, "y": 10, "width": 50, "height": 50})).unwrap()["id"].clone();
            app.run("paint.setFill", json!({"color": color})).unwrap();
            id
        };
        let (a, b) = (rect(10.0, "#ffff00"), rect(60.0, "#0000ff"));
        app.run("select.set", json!({"ids": [a]})).unwrap();
        assert!(!trap_enabled(&app), "one object has nothing to trap with");
        app.run("select.set", json!({"ids": [a, b]})).unwrap();
        assert!(trap_enabled(&app));
        app.run("ui.pathfinder.trap", json!({})).unwrap();
        let id = open_dialog(&mut app);
        let fields = dialog_fields(&app, id);
        for key in ["thickness", "heightWidth", "tintReduction", "trapsWithProcessColor", "reverseTraps"] {
            assert!(fields.contains(key), "{key}");
        }
        let undo = app.session.doc().unwrap().history.undo.len();
        confirm_dialog(&mut app, id, &[("thickness", json!(2))]);
        let st = app.session.doc().unwrap();
        assert_eq!(st.history.undo.len(), undo + 1);
        let group = st.doc.node(*st.selection.objects.first().unwrap()).unwrap();
        let trap = &group.children().unwrap()[0];
        let bb = trap.geometric_bounds().unwrap();
        assert!((bb.x0 - 60.0).abs() < 0.02 && (bb.x1 - 62.0).abs() < 0.02, "2 pt into the blue: {bb:?}");
        assert!(trap.appearance.fill().is_some_and(|f| f.overprint));
    }

    /// The state the window's menus give the Repeat row, which the panel menu's row reads.
    fn repeat_row(p: &Panel) -> Option<CommandState> {
        crate::menus::model::refresh(&mut p.app(), p.ctx());
        p.app().menus.states.get(&CommandRef::new("pathfinder.repeat")).cloned()
    }

    /// Before an operation has run, the Repeat row reads Repeat Pathfinder and is dimmed; after Unite
    /// or Minus Front from the panel it names that operation.
    #[test]
    fn the_repeat_row_names_the_last_operation() {
        let mut p = Panel::new(two_squares(), show);
        let command = CommandRef::new("pathfinder.repeat");
        let off = crate::menus::model::off_reason(&p.app(), &command, "Repeat Pathfinder");
        assert_eq!(repeat_row(&p), Some(CommandState::new().enabled(false).hint(off)), "the plain label, dimmed");
        p.click("Unite");
        select_two_squares(&mut p.app(), 110.0);
        assert_eq!(repeat_row(&p), Some(CommandState::new().enabled(true).title("Repeat Unite")));
        p.click("Minus Front");
        select_two_squares(&mut p.app(), 210.0);
        assert_eq!(repeat_row(&p), Some(CommandState::new().enabled(true).title("Repeat Minus Front")));
    }

    /// Playing an action records its Pathfinder step for the repeat command.
    #[test]
    fn actions_panel_play_records_pathfinder_step() {
        let mut p = Panel::new(two_squares(), show);
        p.click("Intersect");
        let mut action = Action::new("Unite", vec![ActionStep::new("object.pathfinder.unite", json!({}))]);
        action.set = Some("Pathfinder".into());
        let (set, idx) = {
            let mut app = p.app();
            let flat = app.ui.actions.push(action).unwrap();
            crate::panels::actions::model::place(&app.ui.actions, flat).unwrap()
        };
        select_two_squares(&mut p.app(), 110.0);
        crate::panels::actions::playback::play(&mut p.app(), set, idx).unwrap();
        assert_eq!(p.app().last_pathfinder.as_deref(), Some("unite"));
        select_two_squares(&mut p.app(), 210.0);
        press_repeat(&mut p.app());
        assert_eq!(objects(&p.app()).last(), Some(&("path", [210.0, 10.0, 290.0, 90.0])));
    }

    /// #6333: the Properties panel's Shape Mode buttons act as the Pathfinder panel's. A click is
    /// permanent and Alt makes a compound shape; with the Compound Shapes setting on it is the
    /// other way round; selected members take the clicked mode.
    #[test]
    fn the_properties_panel_shape_modes_follow_alt_the_setting_and_selected_members() {
        let panel = |app| Panel::new(app, crate::panels::properties::pathfinder_section);
        let permanent = |p: &Panel| {
            let app = p.app();
            (objects(&app).len(), compound_shapes(&app))
        };
        let mut p = panel(two_squares());
        p.click("Unite");
        assert_eq!(permanent(&p), (1, 0), "a click is permanent");
        let mut p = panel(two_squares());
        p.click_with("Unite", Modifiers::ALT);
        assert_eq!(compound_shapes(&p.app()), 1, "Alt makes a compound shape");
        for (name, mode) in [("Minus Front", ShapeMode::Subtract), ("Intersect", ShapeMode::Intersect), ("Exclude", ShapeMode::Exclude)] {
            let mut p = panel(two_squares());
            p.click_with(name, Modifiers::ALT);
            assert_eq!(compound_shapes(&p.app()), 1, "Alt-click on {name} makes a compound shape");
            let shape = p.app().session.active().unwrap().selection.objects[0];
            let front = p.app().session.active().unwrap().doc.node(shape).unwrap().children().unwrap().last().unwrap().id;
            p.app().run("select.set", json!({"ids": [front.0]})).unwrap();
            assert_eq!(vectorcraft_engine::cmd::selected_member_modes(&p.app().session), [mode], "{name}'s mode");
        }

        let mut p = panel(two_squares());
        p.app().run("window.pathfinder.compoundShapes", json!({})).unwrap();
        p.click("Unite");
        assert_eq!(compound_shapes(&p.app()), 1, "with the setting on, a click makes a compound shape");
        let mut p = panel(two_squares());
        p.app().run("window.pathfinder.compoundShapes", json!({})).unwrap();
        p.click_with("Unite", Modifiers::ALT);
        assert_eq!(permanent(&p), (1, 0), "with the setting on, Alt is permanent");

        // Both members of a compound shape selected: they take Minus Front, no second shape.
        let select_members = |p: &Panel| {
            let mut app = p.app();
            let shape = app.session.active().unwrap().selection.objects[0];
            let members: Vec<_> = app.session.active().unwrap().doc.node(shape).unwrap().children().unwrap().iter().map(|n| n.id.0).collect();
            app.run("select.set", json!({"ids": members})).unwrap();
        };
        let mut p = panel(two_squares());
        p.click_with("Unite", Modifiers::ALT);
        select_members(&p);
        p.click("Minus Front");
        assert_eq!(compound_shapes(&p.app()), 1, "no second compound shape");
        assert_eq!(vectorcraft_engine::cmd::selected_member_modes(&p.app().session), [ShapeMode::Subtract, ShapeMode::Subtract]);
        assert_eq!(p.toggled("Minus Front"), LIT, "the members' mode is lit");
        assert_ne!(p.toggled("Unite"), LIT);
        // The mode they already have: no command runs, so none is recorded.
        let journal = p.app().session.journal.len();
        p.click("Minus Front");
        assert_eq!(p.app().session.journal.len(), journal, "no command for the mode the members have");

        // With the setting on, Alt-click on selected members makes a compound shape of them,
        // nested in the first, instead of the permanent operation.
        let mut p = panel(two_squares());
        p.click_with("Unite", Modifiers::ALT);
        select_members(&p);
        p.app().run("window.pathfinder.compoundShapes", json!({})).unwrap();
        p.click_with("Unite", Modifiers::ALT);
        assert_eq!(compound_shapes(&p.app()), 2, "a compound shape nested in the first");
    }
}
