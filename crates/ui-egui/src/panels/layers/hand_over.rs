//! The clicks in the Layers panel that leave the keys with the canvas, and what Delete, Enter and F2 act on after one.
//!
//! A press on a row gives the rows key focus, so the arrow keys move the highlight through them. Two kinds of click
//! give the keys back to the canvas, where the arrow keys nudge the selected art:
//!
//! - A click that selects art, always: a selection square, a target circle, or a layer's or sublayer's name with Alt.
//! - Any other click in the rows, while the preference `arrowKeysNudgeAfterLayersClick` is on.
//!
//! The last of these clicks decides what Delete and Backspace delete. After one that selects art they go to the canvas
//! with the arrow keys and delete the selected art. After any other they delete the rows the panel shows as chosen,
//! through the same commands and the same question as while the rows have the keys, and leave the selected art alone:
//! this module holds the two keys, so the canvas never gets a press the rows acted on. Enter opens the options of the
//! row clicked and F2 its name field, as they do in the rows. Every other key is the canvas's.
//!
//! A click on the circle or the square of a row with no art to select (a locked or hidden row, an empty layer), or a
//! Shift-click whose range holds only such rows, changes only the row Enter and F2 act on. An Alt-click on the name of
//! such a layer is a click on the name.
//!
//! As while the rows have the keys, art selected since by a command or a key (Select All, Paste) does not change what
//! Delete deletes.
//!
//! This lasts until a press outside the panel, until a control takes key focus (Tab into the rows and a name field
//! included, and the rows have the keys once a name is entered), or until the document changes or the panel is put away
//! or moves to another window. A menu, a dialog, text being typed on the canvas and an open value box have the keys
//! while they last.

use craft::behavior::{EditEvent, SelectionChange};
use craft::keymap::{Chord, Key};
use craft::layers::ui::panel::{LayerSelect, LayersEvent};
use craft::layers::ui::tree::{LayerRowKey, LayerTree as _};
use craft::ui::contract::Activation;
use craft::ui::runtime::{focus, keys};
use egui::{Context, LayerId, Order, Rect, ViewportId};

use super::model::{DocLayers, RowId};
use super::{NodeId, VectorcraftApp, json, rows};

/// The last click in the rows that left the keys with the canvas.
#[derive(Clone, Copy, Debug)]
pub(super) struct Handed {
    /// The document's `uid` and `reverts`.
    document: (u64, u64),
    /// The window the panel shows in.
    viewport: ViewportId,
    /// The layer the panel is drawn on there.
    layer: LayerId,
    /// The panel's rect in that window.
    rect: Rect,
    /// The row clicked, which Enter and F2 act on.
    pub(super) row: RowId,
    /// Delete deletes the chosen rows. Off, the click selected art, and Delete is the canvas's.
    pub(super) deletes_rows: bool,
    /// The pass of the click: the rows still have the focus until it ends.
    pass: u64,
}

/// A click in the rows that leaves the keys with the canvas.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Click {
    row: RowId,
    selects_art: bool,
}

/// The click of this pass that leaves the keys with the canvas: one of a target circle or a selection square (`cell`,
/// with the rows it takes, several for a Shift-click range) when one of those rows gives art to select, else one the
/// rows reported in `events`. A cell activated by a screen reader counts only while a click before it left the keys
/// with the canvas (`handed`). A click that selects no art counts with `names_too`, the preference, and so does any
/// other act on the rows (a right-click, an eye, a triangle, a drag) while the rows do not have the keys themselves
/// (`unfocused`).
pub(super) fn click(
    tree: &DocLayers<'_>,
    events: &[LayersEvent<RowId>],
    cell: Option<(NodeId, Activation, Vec<NodeId>)>,
    handed: bool,
    names_too: bool,
    unfocused: bool,
) -> Option<Click> {
    if let Some((id, activation, taken)) = cell {
        let counts = (handed || !activation.by_key) && rows::gives_art(tree.state(), &taken);
        return counts.then_some(Click { row: RowId::Node(id), selects_art: true });
    }
    events.iter().rev().find_map(|event| match event {
        LayersEvent::Select(select) => {
            let st = tree.state();
            let gives_art = || matches!(clicked_row(select), Some(RowId::Node(id)) if rows::gives_art(st, &[id]));
            let selects_art = select.click && rows::selects_art(st, select) && gives_art();
            let counts = selects_art || (names_too && (select.click || unfocused));
            clicked_row(select).filter(|_| counts).map(|row| Click { row, selects_art })
        }
        // A click on the row that is already the only highlighted one is reported too (`reselect_on_click`); a
        // right-click on a highlighted row changes nothing and is not.
        // An eye, a lock, a triangle and a drop pick no row: the keys act on the rows already chosen.
        LayersEvent::Toggle(_)
        | LayersEvent::Open(_)
        | LayersEvent::CellClick { .. }
        | LayersEvent::ShowOnly(_)
        | LayersEvent::Drop(EditEvent::Set { .. })
            if names_too && unfocused =>
        {
            tree.selection().layers.last().map(|row| Click { row: *row, selects_art: false })
        }
        _ => None,
    })
}

/// The row a click or a right-click picked: the last of the rows set, or the row toggled.
fn clicked_row(select: &LayerSelect<RowId>) -> Option<RowId> {
    match &select.change {
        SelectionChange::Set(rows) => rows.last().copied(),
        SelectionChange::Toggle(row) => Some(*row),
        _ => None,
    }
}

/// Gives the keys back to the canvas after `click` in the panel at `rect`. A name field being edited commits.
pub(super) fn hand(app: &mut VectorcraftApp, ctx: &Context, layer: LayerId, rect: Rect, click: Click) {
    let Some(document) = app.session.active().map(|st| (st.uid, st.reverts)) else { return };
    focus::release_keyboard(ctx);
    app.ui.layers_ui.focused = false;
    app.ui.layers_ui.handed = Some(Handed {
        document,
        viewport: ctx.viewport_id(),
        layer,
        rect,
        row: click.row,
        deletes_rows: !click.selects_art,
        pass: ctx.cumulative_pass_nr(),
    });
}

/// The panel shows at `rect` in the window of `ctx`. In a window other than the one clicked in, the keys that click gave
/// are let go: the window the panel left may show other panels.
pub(super) fn shown(app: &mut VectorcraftApp, ctx: &Context, rect: Rect) {
    let handed = &mut app.ui.layers_ui.handed;
    handed.take_if(|handed| handed.viewport != ctx.viewport_id());
    if let Some(handed) = handed {
        handed.rect = rect;
    }
}

/// Whether a press of this pass in the window of `ctx` is outside the panel: beside it, on something drawn over it, or
/// in another window. While a `popup` (a menu or a dialog) is open, a press on a layer over the window is the popup's.
fn pressed_outside(ctx: &Context, handed: &Handed, popup: bool) -> bool {
    let Some(at) = ctx.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos())) else { return false };
    let top = at.and_then(|at| ctx.layer_id_at(at));
    let own = ctx.viewport_id() == handed.viewport && top.is_none_or(|layer| layer == handed.layer);
    if own && at.is_some_and(|at| handed.rect.contains(at)) {
        return false;
    }
    own || !popup || top.is_none_or(|layer| layer.order == Order::Background)
}

/// A press in an OS window that runs no [`keys`], a document's or a toolbar's: it is outside the panel.
pub(crate) fn end_on_press(app: &mut VectorcraftApp, ctx: &Context) {
    if app.ui.layers_ui.handed.is_some_and(|handed| handed.viewport != ctx.viewport_id()) && ctx.input(|i| i.pointer.any_pressed()) {
        app.ui.layers_ui.handed = None;
    }
}

/// Each pass of a window, after its panels: the keys held after a click that left the keys with the canvas (see the
/// module). An arrow no canvas of the window took, as in a floating panel's OS window, gets the canvas's own rules.
pub(crate) fn keys(app: &mut VectorcraftApp, ctx: &Context) {
    let Some(handed) = app.ui.layers_ui.handed else { return };
    let document = app.session.active().map(|st| (st.uid, st.reverts));
    if document != Some(handed.document) || !crate::panel_docking::panel_body_shown(app, "layers") {
        app.ui.layers_ui.handed = None;
        return;
    }
    let popup = app.dialog_has_keys() || craft::menu::bar::is_open(ctx) || craft::menu::bar::is_focused(ctx);
    let here = ctx.viewport_id() == handed.viewport;
    let same_pass = here && ctx.cumulative_pass_nr() == handed.pass;
    if !same_pass && pressed_outside(ctx, &handed, popup) {
        app.ui.layers_ui.handed = None;
        return;
    }
    if popup || crate::menus::home_covers_document(app) || app.session.tool_wants_text() || app.session.tool_value_box_open() {
        return;
    }
    if here && !same_pass && ctx.memory(|m| m.focused()).is_some() {
        app.ui.layers_ui.handed = None;
        return;
    }
    if !here {
        return;
    }
    let row_there = app.session.active().is_some_and(|st| rows::row_there(st, &handed.row));
    if !row_there && !handed.deletes_rows {
        // The art is gone with its row, and the keys that named the row are the canvas's again.
        app.ui.layers_ui.handed = None;
        return;
    }
    let deletes = [Key::Delete, Key::Backspace].map(Chord::plain);
    let named = [Key::Enter, Key::F2].map(Chord::plain);
    let mut held = Vec::new();
    if handed.deletes_rows {
        held.extend(deletes);
    }
    if row_there {
        held.extend(named);
    }
    let owner = egui::Id::unique("vectorcraft.layers.handed");
    if let Some((chord, _)) = keys::take_first_claimed_placed(ctx, owner, &held) {
        match chord.key {
            Key::Enter => {
                if let RowId::Node(id) = handed.row {
                    crate::panels::run_or_report(app, "ui.layerOptions", json!({"ids": [id.0]}));
                }
            }
            Key::F2 => {
                if let RowId::Node(id) = handed.row
                    && let Err(e) = super::rename(app, &json!({"id": id.0}))
                {
                    app.status(e);
                }
            }
            _ => delete_chosen(app),
        }
    }
    let mut arrow = None;
    // A nudge is the arrow as pressed, whatever the reading direction.
    keys::with_window_intents(ctx, false, |window| {
        let patterns_only = window.nudge_held().contains(&Key::Backtick);
        arrow = window.take_nudge().map(|(direction, mods)| (direction, mods, patterns_only));
        arrow.is_some()
    });
    if let Some((direction, mods, patterns_only)) = arrow {
        crate::canvas::window_arrow(app, direction, mods, patterns_only);
    }
    // A capture lasts one pass.
    for chord in held {
        keys::capture(ctx, owner, chord);
    }
}

/// Deletes the rows the panel shows as chosen, through the command of Delete in the rows. A chosen row that the filter
/// or a closed row keeps out of the list stays, and with no chosen row in the list nothing is deleted.
fn delete_chosen(app: &mut VectorcraftApp) {
    let Some(st) = app.session.active() else { return };
    let tree = DocLayers::new(app, st);
    let listed = rows::listed_rows(&tree, &app.ui.layers_ui.filter);
    let chosen: Vec<_> = tree.chosen().into_iter().filter(|row| listed.contains(row)).map(LayerRowKey::Layer).collect();
    if !chosen.is_empty() {
        rows::apply(app, vec![LayersEvent::Delete(chosen)]);
    }
}
