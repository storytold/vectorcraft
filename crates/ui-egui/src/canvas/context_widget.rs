//! Tap and hold on the canvas. A finger or a pen held still on an object in the Touch workspace opens the Context
//! widget: a floating bar beside the finger with actions for the object. Held anywhere else, or in another workspace,
//! it opens the canvas context menu there, as a right-click does.
//!
//! Public behavior: tapping and holding an object opens the Context widget
//! ([Touch workspace](https://helpx.adobe.com/illustrator/using/illustrator-touch-workspace.html)).
//! VectorCraft's own rules: which actions the bar holds, how long the hold is ([`MAX_CLICK_TIME`], after which a press is
//! no click), that the Contextual Task Bar gives way to it, the context menu everywhere else, and that Preferences ›
//! Devices › Enable Touch Gestures turns the hold off with the other gestures.

use std::sync::{Arc, Weak};

use craft::behavior::press::{MAX_CLICK_TIME, PressStart};
use craft::behavior::{IconId, PointerButton, PressCancel, PressPhase};
use craft::ui::bars::BarEdge;
use craft::ui::buttons::IconButton;
use craft::ui::canvas::{CanvasSpace, ToolHost};
use craft::ui::canvas_controls::{TaskBar, TaskBarHang};
use craft::ui::contract::{Gap, Props as _, Show as _};
use craft::ui::primitives::{IconSpec, cancel_press_of};
use craft_geom::Point;
use egui::Pos2;
use vectorcraft_doc::{Document, NodeKind, Selection};
use vectorcraft_engine::ViewInfo;
use vectorcraft_tools::ToolKey;

use super::{Ui, VectorcraftApp, context_menu, json};

/// How far from where it landed a held touch may be and still be held still, in points, where the pointer's own slop is
/// no more: the distance past which the canvas starts a drag.
const STILL: f32 = 6.0;

/// The bar's actions: each one's label, icon and command. The ones that do not fit the selection are left
/// out ([`offers`]).
const ACTIONS: [(&str, &str, &str); 10] = [
    (tl_later!("Cut"), "scissors", "edit.cut"),
    (tl_later!("Copy"), "copy", "edit.copy"),
    (tl_later!("Paste"), "clipboard-paste", "edit.paste"),
    (tl_later!("Duplicate"), "dc-duplicate", "edit.duplicate"),
    (tl_later!("Bring to Front"), "dc-bring-to-front", "object.arrange.bringToFront"),
    (tl_later!("Send to Back"), "dc-send-to-back", "object.arrange.sendToBack"),
    (tl_later!("Group"), "dc-group", "object.group"),
    (tl_later!("Ungroup"), "dc-ungroup", "object.ungroup"),
    (tl_later!("Lock"), "lock", "object.lock"),
    (tl_later!("Delete"), "trash-2", "edit.clear"),
];

/// What the canvas keeps of a touch held still on it.
#[derive(Debug, Default)]
pub struct TouchHold {
    /// What the touch that is down found, before the tool had its press. None when the tool got no press.
    landed: Option<Landed>,
    /// The document (uid) and the press of a held touch, from the pass that drops the press to the canvas's next one,
    /// which reports its end.
    held: Option<(u64, PressStart)>,
    /// The Context widget, while it is open.
    widget: Option<Widget>,
}

#[cfg(test)]
impl TouchHold {
    /// Whether a held touch waits for the end of its press.
    pub(crate) fn waits(&self) -> bool {
        self.held.is_some()
    }
}

/// The tool and the undo history as a touch lands.
#[derive(Debug)]
struct Landed {
    /// The serial of the newest undo step.
    step: Option<u64>,
    /// The tool goes on with something from earlier presses (the path the Pen draws, the Dimension tool's first point).
    drawing: bool,
}

/// The open Context widget: where it was asked for, and what it is for. It closes when any of the rest changes.
#[derive(Debug)]
struct Widget {
    at: Point,
    uid: u64,
    /// The document as it was: an edit may move the art from under the bar.
    doc: Weak<Document>,
    selection: Selection,
    tool: &'static str,
}

fn newest_step(app: &VectorcraftApp) -> Option<u64> {
    app.session.active()?.history.undo.last().map(|step| step.serial())
}

/// Notes the tool and the history right before the tool gets a touch's press, after the edits a press commits first (a
/// panel's preview).
pub(super) fn landed(app: &mut VectorcraftApp, ctx: &egui::Context, view: ViewInfo) {
    if !ctx.input(|i| i.any_touches()) {
        return;
    }
    // The Tangent Circle tool claims Escape for the segment it has picked; type being edited is no drawing.
    let drawing = !app.session.tool_wants_text()
        && (app.session.tool_busy()
            || app.session.tool_ends_on_escape(view)
            || (matches!(app.session.tool_id(), "tangentCircle" | "parallelOffset") && app.session.tool_claims_key(ToolKey::Escape, view)));
    app.canvas.touch_hold.landed = Some(Landed { step: newest_step(app), drawing });
}

/// Whether the tool keeps a press that is held still: it works on while its brush is held (Twirl, Pucker, Bloat, the
/// Zoom tool with Animated Zoom), it goes on with a path from earlier presses, or the press already made an edit (Delete
/// Anchor Point).
fn keeps_press(app: &VectorcraftApp) -> bool {
    let tool = app.session.tool_id();
    if super::tool_adapter::view_tool_held(app) {
        return true;
    }
    if super::tool_adapter::VIEW_TOOLS.contains(&tool) {
        return tool == "zoom" && super::animated_zoom(&app.session.prefs);
    }
    app.session.tool_wants_ticks() || app.canvas.touch_hold.landed.as_ref().is_none_or(|l| l.drawing || l.step != newest_step(app))
}

/// Closes the Context widget: Escape does. Whether it was open.
pub(crate) fn close(app: &mut VectorcraftApp) -> bool {
    showing(app) && app.canvas.touch_hold.widget.take().is_some()
}

/// Watches the canvas's own press for a touch held still. The hold takes the press from the tool, which drops it as it
/// drops one a second finger cancels, so nothing is drawn or moved. Returns the point of the hold in the pass that
/// ended the press; a hold whose press ended out of sight (in Presentation Mode, or on another view's canvas) is
/// dropped. A press no tool took (a color pick), one the tool keeps ([`keeps_press`]), one under a dialog or a menu, and
/// a finger or palm that only navigates because a pen has been seen are left alone. A panel that an icon column shows
/// beside it is no dialog: the Touch workspace opens one.
pub(super) fn held(app: &mut VectorcraftApp, ui: &Ui, canvas: egui::Id, press: PressPhase) -> Option<Pos2> {
    let held = app.canvas.touch_hold.held.take();
    let uid = app.session.active()?.uid;
    if !press.button_down() {
        app.canvas.touch_hold.landed = None;
        let (of, held) = held?;
        let ended = matches!(press, PressPhase::Cancel { start, reason: PressCancel::Host, .. } if start == held);
        return (ended && of == uid && !app.dialog_has_keys()).then_some(held.origin);
    }
    let (PressPhase::Held { start, pos, .. } | PressPhase::DragStart { start, pos, .. }) = press else { return None };
    let (touched, now) = ui.input(|i| (i.any_touches(), i.time));
    if !touched
        || start.button != PointerButton::Primary
        || pos.distance(start.origin) > craft::ui::runtime::pointer::frame(ui.ctx()).slop.max(STILL)
        || !app.session.prefs.touch_gestures
        || crate::touch::finger_navigates_only()
        || app.dialog_has_keys()
        || !ToolHost::in_gesture(ui.ctx(), canvas)
        || keeps_press(app)
    {
        return None;
    }
    let left = MAX_CLICK_TIME - (now - start.time);
    if left > 0.0 {
        ui.ctx().request_repaint_after_secs(left as f32);
        return None;
    }
    app.canvas.touch_hold.held = Some((uid, start));
    cancel_press_of(ui.ctx(), canvas);
    ui.ctx().request_repaint();
    None
}

/// Opens what a hold at screen point `at` is for: the Context widget for the object there, which it selects, or the
/// context menu, whose request it returns. The Artboard tool, the Intertwine tool and type being edited keep the
/// context menu, which has their own rows.
pub(super) fn open(app: &mut VectorcraftApp, ui: &Ui, space: &CanvasSpace, at: Pos2) -> Option<context_menu::Request> {
    app.canvas.touch_hold.widget = None;
    let p = space.view.to_doc(at);
    let tool = app.session.tool_id();
    let for_object = crate::workspaces::is_current(&app.ui, crate::workspaces::TOUCH)
        && !matches!(tool, "artboard" | "intertwine")
        && !app.session.tool_wants_text()
        && context_menu::select_at(app, p, space.view.zoom);
    if for_object && let Some(st) = app.session.active() {
        app.canvas.touch_hold.widget = Some(Widget { at: p, uid: st.uid, doc: Arc::downgrade(&st.doc), selection: st.selection.clone(), tool });
        ui.ctx().request_repaint();
        return None;
    }
    Some(context_menu::Request { at, key: false })
}

/// Whether the Context widget is open for the document, selection and tool as they are. One that is not closes.
pub(super) fn showing(app: &mut VectorcraftApp) -> bool {
    let fits = app.canvas.touch_hold.widget.as_ref().is_some_and(|w| {
        w.tool == app.session.tool_id()
            && crate::workspaces::is_current(&app.ui, crate::workspaces::TOUCH)
            && app
                .session
                .active()
                .is_some_and(|st| st.uid == w.uid && std::ptr::eq(w.doc.as_ptr(), Arc::as_ptr(&st.doc)) && st.selection == w.selection)
    });
    if !fits {
        app.canvas.touch_hold.widget = None;
    }
    fits
}

/// Whether the bar offers `command` for the selection, by the context menu's rule: Group for several objects and Ungroup
/// for a group, though both commands run for any selection, and every other command while it can run.
fn offers(app: &VectorcraftApp, command: &str) -> bool {
    let Some(st) = app.session.active() else { return false };
    let objects = &st.selection.objects;
    let fits = match command {
        "object.group" => objects.len() > 1,
        "object.ungroup" => objects.iter().any(|id| st.doc.node(*id).is_some_and(|n| matches!(n.kind, NodeKind::Group { clip: false, .. }))),
        _ => true,
    };
    fits && crate::menus::enabled(app, command)
}

/// Shows the Context widget while it is open. An action, a press outside it and Escape ([`close`]) close it. Returns
/// where More Options asks for the canvas context menu.
pub(super) fn show(app: &mut VectorcraftApp, ui: &mut Ui, space: &CanvasSpace) -> Option<Pos2> {
    if !showing(app) {
        return None;
    }
    let at = app.canvas.touch_hold.widget.as_ref()?.at;
    let actions: Vec<_> = ACTIONS.into_iter().filter(|(.., command)| offers(app, command)).collect();
    crate::custom_toolbars::icons::register_for(ACTIONS.iter().map(|(.., command)| *command));
    let area = super::bar_area(app, ui, space.view.rect);
    let (mut picked, mut more) = (None, false);
    let shown = TaskBar::selection(tl!("Context Widget"), &[at])
        .member_gap(Gap::Item)
        .hang_gap(TaskBarHang::ClearOfHandles)
        .edge(BarEdge::Accent)
        .show(ui, area, |ui, _| {
            for &(label, icon, command) in &actions {
                if IconButton::new(IconSpec::svg(IconId::new(icon))).label(crate::i18n::t(label)).show(ui).clicked() {
                    picked = Some(command);
                }
            }
            more |= IconButton::new(IconSpec::svg(IconId::new("more"))).label(tl!("More Options")).show(ui).clicked();
        });
    // A canvas too small for the bar shows none, and the context menu opens in its place.
    more |= shown.inner.is_none() && !shown.output.closed && !craft::ui::runtime::measure::active(ui.ctx());
    if picked.is_some() || more || shown.output.closed {
        app.canvas.touch_hold.widget = None;
        ui.ctx().request_repaint();
    }
    if let Some(command) = picked {
        crate::menus::invoke(app, command, json!({}));
    }
    more.then(|| space.view.to_screen(at))
}
