//! Pattern Options panel: active in pattern editing mode (Object → Pattern → Make / Edit
//! Pattern). Name, Tile Type, Brick Offset, Width/Height with the W/H link, Size Tile to Art with
//! H/V spacing, Move Tile with Art, Overlap, Copies, Dim Copies, Show Tile Edge, Show Swatch
//! Bounds; Save a Copy / Done / Cancel. Outside editing mode it lists the document's patterns with
//! an Edit button.

use craft::behavior::IconId;
use craft::keymap::CommandRef;
use craft::theme::variant::Tone;
use craft::ui::buttons::Button;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Bracket, EditResponse, Entry, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::{Divider, Shade, Text};
use craft::ui::form::{Field, FieldGroup};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::menu::PanelRow;
use craft::ui::notices::{Notice, NoticeIcon, NoticeLayout};
use craft::ui::pickers::Select;
use craft::ui::runtime::commands::{CommandState, CommandStates};
use craft::ui::runtime::focus::{self, FocusTarget};
use craft::ui::text::{NumberField, TextField, link_toggle};
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_doc::pattern::{PatternDef, RepeatKind, TileType};
use vectorcraft_doc::{NodeId, NodeKind};

use super::attributes::side_name;
use super::{Live, live_run};
use crate::VectorcraftApp;
use crate::canvas::rulers::general_lengths;
use crate::edits::apply_number;

const TILE_LABELS: [&str; 5] = ["Grid", "Brick by Row", "Brick by Column", "Hex by Column", "Hex by Row"];
const BRICK: [(&str, f64); 4] = [("1/2", 0.5), ("1/3", 1.0 / 3.0), ("1/4", 0.25), ("1/5", 0.2)];
const COPIES: [(&str, u32); 4] = [("3 x 3", 3), ("5 x 5", 5), ("7 x 7", 7), ("9 x 9", 9)];
/// The engine commands of the footer buttons and the panel menu, in order.
const COMMANDS: [&str; 3] = ["object.pattern.saveCopy", "object.pattern.done", "object.pattern.cancel"];

/// The Pattern Options panel's own state, kept while the app runs.
#[derive(Clone, Debug, Default)]
pub(crate) struct PatternOptionsPanel {
    /// The pattern picked to edit outside pattern editing mode (the first one until one is).
    pub(crate) chosen: String,
}

fn editing(app: &VectorcraftApp) -> Option<(&PatternDef, (u64, NodeId))> {
    let st = app.session.active()?;
    let pe = st.doc.pattern_edit.as_ref()?;
    Some((st.doc.pattern(&pe.pattern)?, (st.uid, pe.layer)))
}

fn set(app: &mut VectorcraftApp, name: &str, mut p: Value) {
    p["name"] = json!(name);
    if let Err(e) = app.run("pattern.options", p) {
        app.status(e);
    }
}

/// The `pattern.options` parameters of a number field's value in its phase (`None`: the tiling stays at the last value it
/// showed). A field drops what is typed when its value changes under it, so a refused value does not put the tiling back.
type NumberParams = dyn Fn(f64, Live) -> Option<Value>;

/// Applies a number field's edits to pattern `name`: the tiling shows each value of a scrub or a wheel run as it
/// comes, and the gesture is one undo step.
fn set_number(app: &mut VectorcraftApp, name: &str, edit: &EditResponse<Option<f64>>, params: &NumberParams) {
    apply_number(app, edit, |app, v, phase| {
        if let Some(mut p) = params(v, phase) {
            p["name"] = json!(name);
            live_run(app, "Pattern Options", "pattern.options", p, phase);
        }
    });
}

/// Runs an engine command of the panel; its error shows in the status bar.
fn command(app: &mut VectorcraftApp, id: &str, params: Value) {
    if let Err(e) = app.run(id, params) {
        app.status(e);
    }
}

/// A row of the panel's form: `label` (a catalog string with its colon) names the row and, as
/// `body`'s second argument, its control.
fn row(ui: &mut Ui, label: &str, mut body: impl FnMut(&mut Ui, &str)) {
    let name = side_name(label);
    Field::new(name.clone()).show(ui, |ui, _| body(ui, &name));
}

/// A select over `labels` named `name`, showing item `current`; the index picked this pass. `salt`
/// keeps two selects of one name apart.
fn choose(ui: &mut Ui, name: &str, salt: &'static str, current: usize, labels: &[&'static str], enabled: bool) -> Option<usize> {
    let entries: Vec<Entry<usize>> = labels.iter().enumerate().map(|(i, l)| Entry::new(i, *l)).collect();
    let pick = Select::new(name.to_owned(), Bind::given(current), &entries).id_salt(salt).keeps_name(true).enabled(enabled).show(ui);
    pick.events.committed().copied()
}

/// A check box named `label`: the value it was set to this pass.
fn check(ui: &mut Ui, label: &'static str, on: bool) -> Option<bool> {
    Checkbox::new(Bind::given(on)).label(label).show(ui).events.committed().copied()
}

pub fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    if app.session.active().is_none() {
        Notice::new(Tone::Neutral, tl!("Open a document to edit its patterns."))
            .layout(NoticeLayout::Centred)
            .title(tl!("No document"))
            .icon(NoticeIcon::Custom(IconId::new("swatch-book").into()))
            .show(ui);
        return;
    }
    let Some((def, edit_scope)) = editing(app) else {
        idle(app, ui);
        return;
    };
    let mut name = def.name.clone();
    // A rename, Revert or history restore ends any number edit still in progress.
    let target = (edit_scope, &def.name, app.session.active().map(|st| (st.reverts, st.history_restores)));
    let lengths = general_lengths(app);
    // The patches of this pass, applied in order once the rows are drawn.
    let mut edits: Vec<Value> = Vec::new();
    // The number fields' edits of this pass, applied before the patches: a patch run inside a preview would go with it.
    let mut numbers: Vec<(EditResponse<Option<f64>>, Box<NumberParams>)> = Vec::new();
    let mut run_command: Option<&'static str> = None;
    let offset = match def.tile_type {
        TileType::BrickByRow { offset } | TileType::BrickByColumn { offset } => Some(offset),
        _ => None,
    };
    let sized = def.size_tile_to_art;
    // The Constrain Width and Height Proportions link: the preference the Transform panel's link sets.
    let linked = app.session.prefs.constrain_proportions;
    let mut link: Option<bool> = None;
    let canvas = crate::doc_windows::current(app).map(crate::canvas::canvas_id);
    // The temporary layer identifies this editing session even when the pattern is renamed.
    FieldGroup::new(tl!("Pattern Options")).id_salt(edit_scope).show(ui, |ui, _| {
        // Name commits on Enter or focus loss; Shift+Enter commits too and keeps the focus, so the
        // renamed pattern's name stays selected for the next edit. Enter ends the editing: the keys go
        // to the document canvas, as with nothing focused.
        row(ui, tl!("Name:"), |ui, label| {
            let edit = TextField::new(label.to_owned(), Bind::given(def.name.clone())).submits().select_on_focus().show(ui);
            if let Some(new) = edit.events.committed().map(|s| s.trim()).filter(|s| !s.is_empty() && *s != def.name) {
                edits.push(json!({ "newName": new }));
            }
            let next = if edit.submit_mods.shift { Some(edit.response.id) } else { canvas };
            if let Some(id) = next.filter(|_| edit.submitted) {
                focus::request(ui.ctx(), FocusTarget::Id(id));
            }
        });
        let tile = TileType::IDS.iter().position(|i| *i == def.tile_type.id()).unwrap_or(0);
        row(ui, tl!("Tile Type:"), |ui, label| {
            if let Some(id) = choose(ui, label, "po-tile", tile, &TILE_LABELS, true).and_then(|i| TileType::IDS.get(i)) {
                edits.push(json!({ "tileType": id }));
            }
        });
        let brick = BRICK.iter().position(|(_, v)| offset.is_some_and(|o| (o - v).abs() < 1e-6)).unwrap_or(0);
        row(ui, tl!("Brick Offset:"), |ui, label| {
            if let Some((_, v)) = choose(ui, label, "po-brick", brick, &BRICK.map(|(l, _)| l), offset.is_some()).and_then(|i| BRICK.get(i)) {
                edits.push(json!({ "brickOffset": v }));
            }
        });
        // Width and Height, with the link beside them, halfway between the two, and after them in Tab order. While it
        // is on, or when Ctrl/Cmd+Enter applies the value, a new width or height changes the other in proportion (#8566).
        Row::new().bracket(Bracket::Unlinked).show(ui, |ui, _| {
            Stack::new().show(ui, |ui, _| {
                for (key, label, value) in [("width", tl!("Width:"), def.tile.width()), ("height", tl!("Height:"), def.tile.height())] {
                    row(ui, label, |ui, label| {
                        let out =
                            NumberField::length(label.to_owned(), Bind::given(Some(value)), lengths).edit_target(target).enabled(!sized).show(ui);
                        let keep = linked || out.submit_mods.cmd;
                        // `pattern.options` refuses 0 and less: the "0" of a "0.5" being typed leaves the tile alone, and
                        // a 0 entered shows the refusal.
                        let params = move |v: f64, phase| (v > 0.0 || phase == Live::Released).then(|| json!({ key: v, "proportional": keep }));
                        numbers.push((out.edit, Box::new(params)));
                    });
                }
            });
            link = link_toggle(tl!("Constrain Width and Height Proportions"), Bind::given(linked)).enabled(!sized).show(ui).value().copied();
        });
        edits.extend(check(ui, tl!("Size Tile to Art"), sized).map(|on| json!({ "sizeTileToArt": on })));
        edits.extend(check(ui, tl!("Move Tile with Art"), def.move_tile_with_art).map(|on| json!({ "moveTileWithArt": on })));
        for (key, label, value) in [("hSpacing", tl!("H Spacing:"), def.h_spacing), ("vSpacing", tl!("V Spacing:"), def.v_spacing)] {
            row(ui, label, |ui, label| {
                let field = NumberField::length(label.to_owned(), Bind::given(Some(value)), lengths).edit_target(target).enabled(sized).show(ui);
                numbers.push((field.edit, Box::new(move |v, _| Some(json!({ key: v })))));
            });
        }
        row(ui, tl!("Overlap:"), |ui, label| {
            let caption = crate::i18n::colon(label);
            Row::new().show(ui, |ui, _| {
                let h = choose(
                    ui,
                    &format!("{caption} {}", tl!("Horizontal")),
                    "po-oh",
                    usize::from(def.overlap.right_in_front),
                    &["Left in Front", "Right in Front"],
                    true,
                );
                edits.extend(h.map(|i| json!({ "overlap": { "h": if i == 1 { "right" } else { "left" } } })));
                let v = choose(
                    ui,
                    &format!("{caption} {}", tl!("Vertical")),
                    "po-ov",
                    usize::from(def.overlap.bottom_in_front),
                    &["Top in Front", "Bottom in Front"],
                    true,
                );
                edits.extend(v.map(|i| json!({ "overlap": { "v": if i == 1 { "bottom" } else { "top" } } })));
            });
        });
        Divider::horizontal().show(ui);
        let copies = COPIES.iter().position(|(_, n)| *n == def.copies).unwrap_or(1);
        row(ui, tl!("Copies:"), |ui, label| {
            if let Some((_, n)) = choose(ui, label, "po-copies", copies, &COPIES.map(|(l, _)| l), true).and_then(|i| COPIES.get(i)) {
                edits.push(json!({ "copies": n }));
            }
        });
        row(ui, tl!("Dim Copies to:"), |ui, label| {
            let edit = NumberField::new(label.to_owned(), Bind::given(Some(def.dim_copies as f64))).edit_target(target).unit("%").show(ui);
            numbers.push((edit.edit, Box::new(|v, _| Some(json!({ "dimCopies": v.round() })))));
        });
        edits.extend(check(ui, tl!("Show Tile Edge"), def.show_tile_edge).map(|on| json!({ "showTileEdge": on })));
        edits.extend(check(ui, tl!("Show Swatch Bounds"), def.show_swatch_bounds).map(|on| json!({ "showSwatchBounds": on })));
        Divider::horizontal().show(ui);
        Row::new().show(ui, |ui, _| {
            for (label, id) in [tl!("Save a Copy"), tl!("Done"), tl!("Cancel")].into_iter().zip(COMMANDS) {
                if Button::new(label).show(ui).clicked() {
                    run_command = Some(id);
                }
            }
        });
    });
    for (edit, params) in &numbers {
        set_number(app, &name, edit, params);
    }
    for patch in edits {
        let renames = patch.get("newName").is_some();
        set(app, &name, patch);
        // Later patches of the pass (a blur that commits the name also clicks a box) name the pattern as it is now.
        if renames && let Some((now, _)) = editing(app) {
            name = now.name.clone();
        }
    }
    if let Some(on) = link {
        super::transform::set_pref(app, "constrainProportions", on);
    }
    if let Some(id) = run_command {
        command(app, id, json!({}));
    }
}

/// Not editing: the document's patterns, one to pick and edit.
fn idle(app: &mut VectorcraftApp, ui: &mut Ui) {
    Text::new(tl!("Pattern options are available in pattern editing mode.")).shade(Shade::Muted).show(ui);
    let Some(st) = app.session.active().filter(|st| !st.doc.patterns.is_empty()) else {
        Text::new(tl!("Select art and choose Object › Pattern › Make.")).shade(Shade::Muted).show(ui);
        return;
    };
    // A pick that is no longer in the list falls back to the first pattern.
    let current = st.doc.patterns.iter().position(|p| p.name == app.ui.pattern_options_panel.chosen).unwrap_or(0);
    thread_local! {
        static ENTRIES: std::cell::RefCell<super::memo::Memo<vectorcraft_doc::Document, Vec<Entry<usize>>>> =
            std::cell::RefCell::new(super::memo::Memo::default());
    }
    let entries = ENTRIES.with(|memo| {
        memo.borrow_mut().get(&st.doc, st.revision, || st.doc.patterns.iter().enumerate().map(|(i, p)| Entry::new(i, p.name.clone())).collect())
    });
    let mut edit = false;
    let mut picked = None;
    Row::new().show(ui, |ui, _| {
        let pick = Select::new(side_name(tl!("Name:")), Bind::given(current), &entries).show(ui);
        picked = pick.events.committed().and_then(|i| st.doc.patterns.get(*i)).map(|p| p.name.clone());
        edit = Button::new(tl!("Edit Pattern")).show(ui).clicked();
    });
    let edit_params = st.doc.patterns.get(current).filter(|_| edit).map(|p| json!({ "name": p.name }));
    if let Some(name) = picked {
        app.ui.pattern_options_panel.chosen = name;
    }
    if let Some(params) = edit_params {
        command(app, "object.pattern.edit", params);
    }
}

/// The panel menu's rows: Save a Copy, Done and Cancel.
pub(crate) fn menu_rows(_app: &VectorcraftApp) -> Vec<PanelRow> {
    COMMANDS.into_iter().map(|id| PanelRow::Command(CommandRef::new(id))).collect()
}

/// The rows of [`menu_rows`] work only while a pattern is being edited.
pub(crate) fn menu_states(app: &VectorcraftApp, states: &mut CommandStates) {
    let editing = editing(app).is_some();
    for id in COMMANDS {
        states.set(CommandRef::new(id), CommandState::new().enabled(editing));
    }
}

/// The panel has no UI commands of its own: its menu rows are engine commands.
pub(crate) fn run(_app: &mut VectorcraftApp, _id: &str, _params: &Value) -> Option<Result<Value, String>> {
    None
}

/// The current selection's Repeat Options targets, with the first target's values for the dialog rows.
pub(crate) fn repeat_fields(app: &VectorcraftApp) -> Option<(Vec<NodeId>, Value)> {
    let ids = vectorcraft_engine::cmd::selected_repeats(&app.session);
    let fields = repeat_fields_for(app, *ids.first()?)?;
    Some((ids, fields))
}

/// Current Repeat Options fields for a specific repeat.
pub(crate) fn repeat_fields_for(app: &VectorcraftApp, id: NodeId) -> Option<Value> {
    let NodeKind::Repeat(spec) = &app.session.active()?.doc.node(id)?.kind else { return None };
    Some(match &spec.kind {
        RepeatKind::Radial { instances, radius, reverse_overlap, start_angle, end_angle, .. } => {
            json!({"instances": instances, "radius": radius, "startAngle": start_angle, "endAngle": end_angle, "reverseOverlap": reverse_overlap})
        }
        RepeatKind::Grid { h_spacing, v_spacing, rows, cols, grid_type, flip_rows, flip_cols } => {
            // The dialog has no brick offset, so the command keeps each selected repeat's own.
            json!({"hSpacing": h_spacing, "vSpacing": v_spacing, "rows": rows, "cols": cols, "gridType": grid_type.id(), "flipRows": flip_rows, "flipCols": flip_cols})
        }
        RepeatKind::Mirror { angle, .. } => json!({"angle": angle}),
        // The Repeater panel holds a Repeater's options.
        RepeatKind::Repeater(_) => return None,
    })
}

// The Repeat Options tests incur the cost of a full hosted app session and dialog lifecycle to exercise Preview, OK, and Cancel.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use vectorcraft_engine::Session;

    fn brick_repeat(grid_type: TileType, offset: f64) -> (VectorcraftApp, NodeId) {
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let art = app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let repeat = app.run("object.repeat.grid", json!({"ids": [art], "rows": 2, "cols": 2})).unwrap();
        app.run("object.repeat.options", json!({"gridType": grid_type.id(), "brickOffset": offset})).unwrap();
        (app, NodeId(repeat["id"].as_u64().unwrap()))
    }

    fn stored_grid(app: &VectorcraftApp, id: NodeId) -> (u32, TileType) {
        let doc = &app.session.active().unwrap().doc;
        let NodeKind::Repeat(spec) = &doc.node(id).unwrap().kind else { panic!("expected a repeat") };
        let RepeatKind::Grid { cols, grid_type, .. } = &spec.kind else { panic!("expected a grid repeat") };
        (*cols, *grid_type)
    }

    fn pump_repeat_options(app: &mut VectorcraftApp, ctx: &egui::Context) {
        for _ in 0..2 {
            crate::dialogs::host::pump(app, ctx);
        }
    }

    #[test]
    fn repeat_options_keeps_custom_brick_offset_on_unchanged_ok() {
        let offset = 0.25;
        let tile = TileType::BrickByRow { offset };
        let (mut app, repeat) = brick_repeat(tile, offset);
        let (_, before) = stored_grid(&app, repeat);
        assert_eq!(before, tile, "the fixture has a custom row stagger");

        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        let dialog = crate::dialogs::host::top_dialog(&app).expect("Repeat Options opened");
        let ctx = app.ui_ctx.clone().unwrap();
        let host = app.dialogs().unwrap();
        host.with(|h| h.confirm_by_id(&ctx, dialog));
        pump_repeat_options(&mut app, &ctx);

        assert_eq!(host.with(|h| h.held_state(dialog)), Some(craft::ui::dialog::HeldOk::Accepted));
        assert_eq!(stored_grid(&app, repeat).1, before, "unchanged OK preserves the stored row stagger");
    }

    #[test]
    fn repeat_options_keeps_custom_brick_offset_during_preview_and_cancel() {
        let offset = 0.75;
        let tile = TileType::BrickByColumn { offset };
        let (mut app, repeat) = brick_repeat(tile, offset);
        let (cols, before_tile) = stored_grid(&app, repeat);
        assert_eq!(before_tile, tile, "the fixture has a custom column stagger");
        let before_doc = app.session.active().unwrap().doc.clone();

        crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
        let dialog = crate::dialogs::host::top_dialog(&app).expect("Repeat Options opened");
        let ctx = app.ui_ctx.clone().unwrap();
        let host = app.dialogs().unwrap();
        host.with(|h| h.set_json_field(&ctx, dialog, "preview", json!(true))).unwrap();
        pump_repeat_options(&mut app, &ctx);
        let edited_cols = cols + 1;
        host.with(|h| h.set_json_field(&ctx, dialog, "cols", json!(edited_cols))).unwrap();
        pump_repeat_options(&mut app, &ctx);
        let (live_cols, live_tile) = stored_grid(&app, repeat);

        host.with(|h| h.cancel_by_id(&ctx, dialog));
        pump_repeat_options(&mut app, &ctx);

        assert_eq!(live_cols, edited_cols, "the column edit reached the document during Preview");
        assert_eq!(live_tile, before_tile, "the live column edit preserves the stored stagger");
        assert_eq!(app.session.active().unwrap().doc, before_doc, "Cancel restores the original document");
    }

    /// Two selected brick-by-row repeats whose offsets differ.
    fn two_brick_repeats() -> (VectorcraftApp, [NodeId; 2], [TileType; 2]) {
        let tiles = [0.25, 0.75].map(|offset| TileType::BrickByRow { offset });
        let (mut app, first) = brick_repeat(tiles[0], 0.25);
        let art = app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
        let second = app.run("object.repeat.grid", json!({"ids": [art], "rows": 2, "cols": 2})).unwrap()["id"].as_u64().unwrap();
        app.run("object.repeat.options", json!({"gridType": "brickByRow", "brickOffset": 0.75})).unwrap();
        app.run("select.set", json!({"ids": [first.0, second]})).unwrap();
        let repeats = [first, NodeId(second)];
        assert_eq!(repeats.map(|r| stored_grid(&app, r).1), tiles, "the fixture has two offsets");
        (app, repeats, tiles)
    }

    /// Preview, with Grid Type switched to Grid and back, and OK leave each selected repeat its own brick offset, in one
    /// undo step; Cancel puts both repeats back.
    #[test]
    fn repeat_options_keeps_each_selected_repeats_brick_offset() {
        for accept in [true, false] {
            let (mut app, repeats, tiles) = two_brick_repeats();
            let before_doc = app.session.active().unwrap().doc.clone();
            let steps = app.session.active().unwrap().history.undo.len();

            crate::menus::invoke(&mut app, "object.repeat.options", json!({}));
            let dialog = crate::dialogs::host::top_dialog(&app).expect("Repeat Options opened");
            let ctx = app.ui_ctx.clone().unwrap();
            let host = app.dialogs().unwrap();
            for (field, value) in [("preview", json!(true)), ("gridType", json!("grid")), ("gridType", json!("brickByRow")), ("cols", json!(3))] {
                host.with(|h| h.set_json_field(&ctx, dialog, field, value)).unwrap();
                pump_repeat_options(&mut app, &ctx);
                if app.session.active().unwrap().doc != before_doc {
                    let shown = repeats.map(|r| stored_grid(&app, r).1);
                    assert!(shown == tiles || shown == [TileType::Grid; 2], "Preview after {field}: {shown:?}");
                }
            }
            let expected = [(3, tiles[0]), (3, tiles[1])];
            assert_eq!(repeats.map(|r| stored_grid(&app, r)), expected, "Preview keeps both offsets");

            host.with(|h| if accept { h.confirm_by_id(&ctx, dialog) } else { h.cancel_by_id(&ctx, dialog) });
            pump_repeat_options(&mut app, &ctx);
            let undo_steps = app.session.active().unwrap().history.undo.len();
            if accept {
                assert_eq!(repeats.map(|r| stored_grid(&app, r)), expected, "OK keeps both offsets");
                assert_eq!(undo_steps, steps + 1, "OK is one undo step");
                app.run("edit.undo", json!({})).unwrap();
                assert_eq!(repeats.map(|r| stored_grid(&app, r)), [(2, tiles[0]), (2, tiles[1])], "Undo restores both repeats");
            } else {
                assert_eq!(app.session.active().unwrap().doc, before_doc, "Cancel restores the original document");
                assert_eq!(undo_steps, steps, "Cancel records no undo step");
            }
        }
    }

    /// A panel over a document with one pattern, "Dots", in editing mode.
    fn editing_panel() -> Panel {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        app.run("object.pattern.make", json!({"name": "Dots"})).unwrap();
        Panel::new(app, show)
    }

    fn check_overlap_names_for_accessible_keyboard_edits(code: &str) {
        use crate::i18n::{Lang, LangExt};
        use craft::ui::contract::Role;
        use egui::{Key, Modifiers};

        let previous = crate::i18n::current();
        {
            let mut panel = editing_panel();
            panel.app().session.prefs.interface_language = code.into();
            crate::i18n::set_current(Lang::from_code(code).unwrap());
            panel.frame();
            let caption_stem = side_name(tl!("Overlap:"));
            let caption = crate::i18n::colon(&caption_stem);
            let horizontal = format!("{caption} {}", tl!("Horizontal"));
            let vertical = format!("{caption} {}", tl!("Vertical"));
            for name in [&horizontal, &vertical] {
                assert!(panel.shows_role(name, Role::COMBO_BOX), "the overlap axis has its own accessible name: {name}");
            }
            // The side label paints its colon in a separate text run.
            assert_eq!(panel.painted(&caption_stem).len(), 1, "the two controls keep one visible caption");
            let before = editing(&panel.app()).unwrap().0.overlap;
            for (name, was_front) in [(&horizontal, before.right_in_front), (&vertical, before.bottom_in_front)] {
                panel.focus(name);
                assert!(panel.focused_role(name, Role::COMBO_BOX), "accessible focus reaches {name}");
                panel.key(Key::Enter, Modifiers::NONE);
                panel.key(if was_front { Key::Home } else { Key::End }, Modifiers::NONE);
                panel.key(Key::Enter, Modifiers::NONE);
                let after = editing(&panel.app()).unwrap().0.overlap;
                assert_eq!(after.right_in_front, !before.right_in_front, "the horizontal choice changes only on its own edit");
                assert_eq!(after.bottom_in_front, if name == &horizontal { before.bottom_in_front } else { !before.bottom_in_front });
            }
        }
        crate::i18n::set_current(previous);
    }

    #[test]
    fn overlap_names_identify_the_axis_for_accessible_keyboard_edits_english() {
        check_overlap_names_for_accessible_keyboard_edits("en");
    }

    #[test]
    fn overlap_names_identify_the_axis_for_accessible_keyboard_edits_german() {
        check_overlap_names_for_accessible_keyboard_edits("de");
    }

    #[test]
    fn scrolling_a_short_docked_form_reaches_its_last_action() {
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        app.run("object.pattern.make", json!({"name": "Dots"})).unwrap();
        let mut panel = Panel::new(app, |app, ui| crate::dock::panel_body(app, ui, "patternOptions"));
        let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 200.0));
        panel.room(viewport.size());
        panel.frame();
        panel.frame();
        let before = panel.rect("Done");
        assert!(before.center().y > viewport.bottom(), "Done starts at {before:?} in {viewport:?}");
        for _ in 0..20 {
            panel.scroll_at(egui::pos2(30.0, 30.0), -120.0);
            panel.advance(0.2);
            panel.frame();
        }
        let after = panel.rect("Done");
        assert!(viewport.contains(after.center()), "Done moved from {before:?} to {after:?} in {viewport:?}");
        panel.click("Done");
        assert!(editing(&panel.app()).is_none());
    }

    /// Shift+Enter in the Name field renames the pattern and keeps the field active; Enter then
    /// renames it again and ends the editing.
    #[test]
    fn shift_enter_in_the_name_field_renames_the_pattern_and_keeps_the_focus() {
        let mut panel = editing_panel();
        let named = |panel: &Panel, name: &str| panel.app().session.active().unwrap().doc.pattern(name).is_some();
        panel.frame();
        panel.type_into_with("Name", "Stripes", egui::Modifiers::SHIFT);
        assert!(named(&panel, "Stripes"), "Shift+Enter applies the name");
        assert!(panel.focused("Name"), "the field keeps the focus");
        panel.type_into("Name", "Waves");
        assert!(named(&panel, "Waves"), "Enter applies the name");
        assert!(!panel.focused("Name"), "Enter ends the editing");
    }

    /// The Constrain Width and Height Proportions link sits right of the Width and Height fields,
    /// between them. A click turns it on (the preference the Transform panel's link sets), and then
    /// a new width changes the height in proportion (#8566). With the link off, Ctrl/Cmd+Enter in a
    /// field keeps the proportions too. While Size Tile to Art is on, the link is disabled with the
    /// fields.
    #[test]
    fn the_size_link_keeps_the_tile_proportions() {
        const LINK: &str = "Constrain Width and Height Proportions";
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        app.run("object.pattern.make", json!({"name": "Dots", "width": 20, "height": 10})).unwrap();
        let mut panel = Panel::new(app, show);
        let size = |panel: &Panel| {
            let tile = panel.app().session.active().unwrap().doc.pattern("Dots").unwrap().tile;
            (tile.width(), tile.height())
        };
        panel.frame();
        let (w, h, link) = (panel.rect("Width"), panel.rect("Height"), panel.rect(LINK));
        assert!(panel.enabled(LINK));
        assert!(link.left() >= w.right() && link.left() >= h.right(), "right of the fields: {link:?}, {w:?}, {h:?}");
        assert!(w.center().y < link.center().y && link.center().y < h.center().y, "between them: {link:?}, {w:?}, {h:?}");
        assert!(!panel.app().session.prefs.constrain_proportions);
        panel.click(LINK);
        assert!(panel.app().session.prefs.constrain_proportions, "the click turned the link on");
        panel.type_into("Width", "40");
        assert_eq!(size(&panel), (40.0, 20.0), "a new width changed the height in proportion");
        panel.app().run("prefs.set", json!({"key": "constrainProportions", "value": false})).unwrap();
        panel.type_into("Height", "30");
        assert_eq!(size(&panel), (40.0, 30.0), "with the link off a new height leaves the width");
        panel.type_into_with("Height", "15", egui::Modifiers::COMMAND);
        assert_eq!(size(&panel), (20.0, 15.0), "Ctrl/Cmd+Enter kept the proportions with the link off");
        panel.app().run("pattern.options", json!({"sizeTileToArt": true})).unwrap();
        panel.frame();
        assert!(!panel.enabled(LINK) && !panel.enabled("Width"), "disabled with Size Tile to Art");
    }

    #[test]
    fn a_name_draft_does_not_follow_pattern_options_to_the_next_document() {
        let mut panel = editing_panel();
        {
            let mut app = panel.app();
            app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
            app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
            app.run("object.pattern.make", json!({"name": "Dots"})).unwrap();
        }
        let source = panel.app().session.active().unwrap().uid;
        panel.click_role("Name", craft::ui::contract::Role::TEXT_INPUT);
        panel.type_text("Stripes");
        assert_eq!(panel.value("Name").as_deref(), Some("Stripes"));

        panel.app().run("window.nextDocument", json!({})).unwrap();
        panel.frame();
        assert_ne!(panel.app().session.active().unwrap().uid, source);
        assert_eq!(panel.value("Name").as_deref(), Some("Dots"));
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert!(panel.app().session.active().unwrap().doc.pattern("Dots").is_some());

        panel.app().run("window.previousDocument", json!({})).unwrap();
        panel.frame();
        assert_eq!(panel.app().session.active().unwrap().uid, source);
        assert_eq!(panel.value("Name").as_deref(), Some("Dots"));
        assert!(panel.app().session.active().unwrap().doc.pattern("Dots").is_some());
    }

    /// The tile's width and height of the pattern "Dots".
    fn tile_size(panel: &Panel) -> (f64, f64) {
        let app = panel.app();
        let tile = &app.session.active().unwrap().doc.pattern("Dots").unwrap().tile;
        (tile.width(), tile.height())
    }

    /// With the Width field focused, a wheel notch steps it only while the pointer is over it: over another control,
    /// or over the unfocused Height field, the wheel scrolls the panel and the tile keeps its size.
    #[test]
    fn the_wheel_steps_the_focused_number_field_only_under_the_pointer() {
        use craft::ui::contract::Role;
        let mut panel = editing_panel();
        panel.room(egui::vec2(220.0, 320.0));
        panel.frame();
        assert_eq!(tile_size(&panel), (10.0, 10.0));
        panel.click_role("Width", Role::SPIN_BUTTON);
        assert!(panel.focused("Width"), "the click focuses Width");

        // One whole notch at `at` (a value control counts point scroll in notches), then the frame after the wheel
        // gesture's gap, which ends the gesture.
        let notch_points = craft::behavior::wheel::WheelNotch::DEFAULT.points(0.0);
        let notch = |panel: &mut Panel, at: egui::Pos2| {
            panel.scroll_at(at, -notch_points);
            panel.advance(1.0);
            panel.frame();
        };

        let check = panel.rect("Size Tile to Art").center();
        notch(&mut panel, check);
        assert_eq!(tile_size(&panel), (10.0, 10.0), "a notch over Size Tile to Art leaves the focused Width alone");
        assert!(panel.focused("Width"), "Width keeps the focus");

        let height = panel.rect_role("Height", Role::SPIN_BUTTON).center();
        notch(&mut panel, height);
        assert_eq!(tile_size(&panel), (10.0, 10.0), "a notch over the unfocused Height steps neither field");

        let width = panel.rect_role("Width", Role::SPIN_BUTTON).center();
        notch(&mut panel, width);
        assert_eq!(tile_size(&panel), (9.0, 10.0), "a notch over the focused Width steps it");
    }

    /// A wheel run over a number field shows every value in the tiling before it ends, and is one undo step. With the
    /// link on, the height follows the width from the tile the run began with.
    #[test]
    fn a_wheel_run_shows_in_the_tiling_as_it_turns() {
        let steps = |panel: &Panel| panel.app().session.active().unwrap().history.undo.len();
        let mut panel = editing_panel();
        panel.app().run("prefs.set", json!({"key": "constrainProportions", "value": true})).unwrap();
        let before = steps(&panel);
        panel.wheel_field("Width", 2);
        assert_eq!(tile_size(&panel), (12.0, 12.0), "the tile follows the wheel");
        assert_eq!(steps(&panel), before, "the run is not over");
        panel.end_wheel();
        assert_eq!((tile_size(&panel), steps(&panel)), ((12.0, 12.0), before + 1), "one step for the run");
        panel.app().run("edit.undo", json!({})).unwrap();
        panel.frame();
        assert_eq!(tile_size(&panel), (10.0, 10.0));

        let dim = |panel: &Panel| panel.app().session.active().unwrap().doc.pattern("Dots").unwrap().dim_copies;
        let shown = dim(&panel);
        panel.click_role("Dim Copies to", craft::ui::contract::Role::SPIN_BUTTON);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text("30");
        assert_eq!(dim(&panel), 30.0, "the copies dim as the value is typed");
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        assert_eq!((dim(&panel), steps(&panel)), (shown, before), "Escape puts the value back, with no undo step");
    }

    /// Renaming a pattern during a wheel run keeps the width it showed and ends the run before more wheel input.
    #[test]
    fn a_rename_during_a_wheel_run_keeps_the_previewed_width() {
        let mut panel = editing_panel();
        panel.wheel_field("Width", 2);
        let width = tile_size(&panel).0;
        assert!(width > 10.0, "the wheel previews a wider tile");
        panel.app().run("pattern.options", json!({"name": "Dots", "newName": "Stripes"})).unwrap();
        panel.wheel_on("Width", 2);
        panel.end_wheel();
        let app = panel.app();
        let st = app.session.active().unwrap();
        assert_eq!(st.doc.pattern("Stripes").unwrap().tile.width(), width, "the rename keeps the previewed width");
        assert!(st.doc.pattern("Dots").is_none(), "the old name is gone");
    }

    /// Undo drops a Width typed and not yet entered, though it takes back another option and leaves the width as it was.
    #[test]
    fn undo_drops_an_unfinished_width() {
        use egui::{Key, Modifiers};
        let mut panel = editing_panel();
        panel.app().run("pattern.options", json!({"name": "Dots", "dimCopies": 30})).unwrap();
        panel.click_role("Width", craft::ui::contract::Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text("20+");
        panel.app().run("edit.undo", json!({})).unwrap();
        panel.frame();
        panel.type_text("1");
        panel.key(Key::Enter, Modifiers::NONE);
        assert_eq!(tile_size(&panel), (1.0, 10.0), "the width takes 1 pt, not 20+1");
    }

    /// Typing 0.5 over a width that showed goes on past its "0", and a 0 entered there puts back the width the edit began
    /// with and shows the refusal.
    #[test]
    fn a_width_of_zero_types_over_a_previewed_one() {
        use egui::{Key, Modifiers};
        let mut panel = editing_panel();
        let type_zero = |panel: &mut Panel| {
            panel.click_role("Width", craft::ui::contract::Role::SPIN_BUTTON);
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("30");
            assert_eq!(tile_size(panel).0, 30.0, "the typed width shows");
            panel.key(Key::A, Modifiers::COMMAND);
            panel.type_text("0");
            panel.frame();
        };
        type_zero(&mut panel);
        panel.type_text(".5");
        panel.key(Key::Enter, Modifiers::NONE);
        assert_eq!(tile_size(&panel), (0.5, 10.0));
        type_zero(&mut panel);
        panel.key(Key::Enter, Modifiers::NONE);
        assert_eq!(tile_size(&panel), (0.5, 10.0), "the width before the edit");
        assert!(panel.app().ui.status.contains("width must be"), "{}", panel.app().ui.status);
        assert!(!panel.app().session.in_interaction(), "no preview is open");
    }

    /// Typing a width under 1 leaves the tile as it is at the "0", without the refusal of a width of 0, which shows when
    /// a 0 is entered.
    #[test]
    fn a_width_under_one_types_without_a_refusal() {
        use egui::{Key, Modifiers};
        let mut panel = editing_panel();
        panel.click_role("Width", craft::ui::contract::Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        for text in ["0", ".", "5"] {
            panel.type_text(text);
            assert!(!panel.app().ui.status.contains("width must be"), "after {text:?}: {}", panel.app().ui.status);
        }
        panel.key(Key::Enter, Modifiers::NONE);
        assert_eq!(tile_size(&panel), (0.5, 10.0));
        panel.type_into("Width", "0");
        assert!(panel.app().ui.status.contains("width must be"), "{}", panel.app().ui.status);
        assert_eq!(tile_size(&panel), (0.5, 10.0), "a width of 0 changes nothing");
    }
}
