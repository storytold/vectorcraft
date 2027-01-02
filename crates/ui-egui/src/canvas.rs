//! The document canvas: the framework `Canvas` host, its view and the screen controls around it.
//! Everything drawn on or over the document is a seam of its own module; this file builds the
//! canvas, runs the seams in order and copies the view back to the document's `View`.

use std::cell::{Cell, RefCell};

use craft::behavior::{CanvasView, PressPhase, ZoomScheme};
use craft::keymap::Mods;
use craft::ui::canvas::{
    Canvas, CanvasScrollbars, CanvasSpace, ContextSource, MomentaryTool, RotateView, ShownBars, ToolHost, ToolHostResponse, ToolPass, ViewCommands,
    ViewRequest, ViewTarget, canvas_space, tool_pass, with_canvas_space,
};
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft::ui::primitives::PaintSlot;
use craft::ui::runtime::env::{Env, with_env};
use craft::ui::runtime::focus::NudgeMods;
use craft::ui::style::StyleCx;
use craft_geom::{Rect, Size};
use egui::Ui;
use serde_json::json;
use vectorcraft_doc::CanvasKind;
pub(crate) use vectorcraft_ui_dialogs::canvas::canvas_id;

use crate::VectorcraftApp;
use crate::doc_windows::{self, Win};
use crate::state::ViewMove;

mod accessibility;
mod alternates_bar;
mod artboards;
pub(crate) mod bar_place;
mod context_menu;
pub(crate) mod context_widget;
pub(crate) mod contour_bar;
mod cursor;
pub(crate) mod drag_out;
mod drops;
mod fill;
pub(crate) mod font_comparison;
mod grid;
mod guides;
mod hide_grid;
mod home;
pub(crate) mod marks;
mod outline;
mod overlays;
pub(crate) mod panes;
pub(crate) mod plugin_overlays;
mod quick_pen_bar;
mod quick_pen_wheel;
mod raster;
pub(crate) mod rulers;
pub(crate) mod selection;
mod selection_widgets;
pub(crate) mod task_bar;
mod text_highlight;
pub(crate) mod tool_adapter;
pub(crate) mod value_box;
mod widgets;

pub(crate) use accessibility::SelectionDescription;
pub(crate) use artboards::{shows_transparency_grid, transparency_grid_preview};
pub use cursor::{HOVER_STILL_SECS, INKS_RETRY_SECS, STILL_SECS, ViewKey};
pub use fill::Fill;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use home::RecentPreviews;
use home::home;
pub use panes::{Layout as TileLayout, Panes};
pub(crate) use panes::{consolidate, pane, tile, tiled_area};
pub(crate) use raster::{IsolationFrame, KeptFrame, color_image_owned, frame_ppp, render_job};
#[cfg(test)]
pub(crate) use raster::{TEST_STACK_BUDGET, assert_handed_over, clear_handed_over};
pub(crate) use rulers::{general_lengths, stroke_lengths};
pub use selection::HoverObjectKey;
pub(crate) use task_bar::{TASK_BAR_ACTIONS, TASK_BAR_CHIPS, has_colors, is_task_bar_action, read_hidden_task_bar_actions};
pub use text_highlight::InvertTriangles;
pub(crate) use tool_adapter::{
    RotateViewCanvasTool, ScreenPress, busy_tool, canvas_has_keys, drop_press, edit_in_progress, end_picks, in_gesture, pose_on_page, press_held,
    press_in_progress, tool_enter, view_tool_held, window_arrow,
};
pub use tool_adapter::{apply_requests, dispatch, mods};

/// Which body a document's canvas runs: the current window's interactive one, or a display-only
/// pane of a tiled or floating window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BodyKind {
    /// Rulers, scroll bars, bars, tools and drops.
    Live,
    /// The picture, the page marks and nothing that takes a press.
    Pane,
}

/// Whether window `win` shows the current document. Another view of that document does too.
pub(crate) fn shows_current(app: &VectorcraftApp, win: Win) -> bool {
    app.session.active_index() == Some(win.0)
}

/// Notes where bars over the current window's canvas show in this pass, for `ui.inspect`. The pass starts with none of them
/// ([`show_document_body`]). A measuring run shows no bar, so what the last run on screen noted stands.
fn note_bars(app: &mut VectorcraftApp, ctx: &egui::Context, note: impl FnOnce(&mut crate::caches::ShownBars)) {
    if !craft::ui::runtime::measure::active(ctx) {
        note(&mut app.canvas.bars);
    }
}

/// Performance › Animated Zoom, which needs GPU Performance.
pub(crate) fn animated_zoom(p: &vectorcraft_engine::Prefs) -> bool {
    p.animated_zoom && p.gpu_performance
}

/// Whether a 3D effect is edited in its dialog: the selection's marks and widgets give way to the dialog's gizmo.
pub(crate) fn revolve_editing(app: &VectorcraftApp) -> bool {
    crate::dialogs::three_d::editing_current_drawing(app)
}

/// Whether `tool`'s widgets include a Repeater's handles for the selection. The Home screen shows no widgets.
pub(crate) fn repeater_handles_shown(app: &VectorcraftApp, tool: &str) -> bool {
    !crate::menus::home_showing(app)
        && app.ui.view.bounding_box
        && selection_widgets::shown(app, tool).selecting
        && app.session.active().is_some_and(|st| vectorcraft_tools::repeater::RepeaterHandles::offered(&st.doc, &st.selection))
}

/// The arrows the canvas takes with nothing in the window focused, as it takes every arrow while it has the focus:
/// each modifier combination. A plain arrow nudges, Shift ten times as far, Alt nudges a copy, and an arrow an app
/// command is bound to runs it ([`tool_adapter`]).
const ARROWS: NudgeMods = {
    let mut arrows = NudgeMods::NONE;
    let mut held = 0;
    while held < 16 {
        arrows = arrows.with(Mods { cmd: held & 1 != 0, ctrl: held & 2 != 0, alt: held & 4 != 0, shift: held & 8 != 0 });
        held += 1;
    }
    arrows
};

/// Paint the current window's document canvas, or the Home screen, or an empty window.
pub(crate) fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    // A press in the frame that ends a stale pick is the pick's, not the restored tool's, whichever of the frame's
    // passes the tool host gives it in.
    let ended = crate::panels::image_trace::refresh_ignore_sampler(app);
    app.ui.trace_pick_stale = (ended || app.ui.trace_pick_stale) && ui.input(|i| i.pointer.primary_pressed());
    end_released_trace_hold(app, ui.ctx());
    app.clear_stale_home();
    // Before drawing Home or the empty window.
    if app.session.active().is_none() {
        release_document_marks(app, ui);
    }
    let full = ui.available_rect_before_wrap();
    if crate::menus::home_showing(app) {
        app.canvas.bars = crate::caches::ShownBars::default();
        crate::panels::retain_task_bar_paint_popover(app, ui, false, false);
        // No type editor shows to lose the keys: the marked text stays as typed.
        crate::type_editing::keep_marked_text(app);
        // The canvas is not drawn, so the release of a press it gave the tool never reaches the tool.
        if app.canvas.grab.is_some() && !ui.input(|i| i.pointer.any_down()) {
            drop_press(app);
        }
        home(app, ui, full);
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    pause_home_previews(app, ui);
    // A document opened straight through the session has no view yet.
    app.sync_views();
    let Some(win) = doc_windows::current(app).filter(|_| app.session.active().is_some()) else {
        crate::type_editing::keep_marked_text(app);
        // No document and Show The Home Screen When No Documents Are Open off: an empty window.
        let env = Env::of(ui);
        let fill = StyleCx::of_env(ui.ctx(), &env).color(env.tokens.color.surface.canvas);
        ui.painter().rect_filled(full, 0.0, fill.egui());
        return;
    };
    show_document(app, ui, win, BodyKind::Live);
}

/// Pause preview probes when the main window draws its document or empty area.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn pause_home_previews(app: &mut VectorcraftApp, ui: &Ui) {
    if let Some(previews) = &mut app.home_previews
        && ui.ctx().viewport_id() == egui::ViewportId::ROOT
    {
        previews.pause();
    }
}

/// Releases the marks of the closed document, for a pass with no document open.
pub(crate) fn release_document_marks(app: &mut VectorcraftApp, ui: &Ui) {
    app.canvas.selection_marks = None;
    app.canvas.object_centers = None;
    app.canvas.pane_memos.clear();
    app.canvas.window_memos.clear();
    marks::release_text_marks(app);
    crate::panels::retain_task_bar_paint_popover(app, ui, false, false);
}

/// End the Image Trace panel's eye-button hold once the primary button is up, also when the panel
/// is no longer drawn, so a later press elsewhere does not show the source image. The button is
/// read in the window the hold started in ([`crate::state::UiState::trace_hold_viewport`]): a
/// floating panel's window has a pointer of its own, which the main window does not see. The
/// document area calls it every frame, tiled and floating documents included.
pub(crate) fn end_released_trace_hold(app: &mut VectorcraftApp, ctx: &egui::Context) {
    if app.ui.trace_hold_source.is_some() && !ctx.input_for(app.ui.trace_hold_viewport, |i| i.pointer.primary_down()) {
        app.ui.trace_hold_source = None;
    }
}

/// What the body of one pass hands back to the host.
#[derive(Default)]
struct Body {
    reply: Option<ToolHostResponse>,
    context_at: Option<egui::Pos2>,
    /// The pasteboard's `context_at` answers the Menu key or Shift+F10, not a secondary click.
    context_key: bool,
    /// A view a compass or scroll bar edit made this pass.
    edited: Option<CanvasView>,
    /// The body already painted an absolute view from a Hand drag.
    hand_pan: bool,
    /// The Quick Pen tool took this pass's wheel for its arc size ([`quick_pen_wheel::arc_size`]).
    arc_view: Option<CanvasView>,
    /// What this pass's pan by whole device pixels left ([`pan_on_device_pixels`]).
    pan: Option<PanRest>,
}

/// Window `win`'s document in the framework canvas, filling the rest of `ui`. True when the canvas
/// background got a press this pass, which asks for a pane's window to become the current one.
pub(crate) fn show_document(app: &mut VectorcraftApp, ui: &mut Ui, win: Win, kind: BodyKind) -> bool {
    #[cfg(test)]
    app.caught.fail("canvas", win);
    let t0 = craft::platform::clock::monotonic_ms();
    // Each window zooms by its own document's canvas and display, whichever window is current: the
    // root's zoom scheme is the current window's.
    let native_ppp = ui.ctx().pixels_per_point() / ui.ctx().zoom_factor();
    let canvas_kind = app.canvas_of(Some(win));
    let large = !canvas_kind.is_infinite() && app.session.documents().get(win.0).is_some_and(|st| st.doc.is_large_canvas());
    let scheme = crate::app::view::zoom_scheme(app.print_ppi_of(Some(win)), native_ppp, canvas_kind, large);
    let pressed = with_env(ui, |o| _ = o.values.set(scheme), |ui| show_document_body(app, ui, win, kind));
    let ctx = ui.ctx();
    app.spans.add_canvas(ctx.viewport_id(), ctx.cumulative_pass_nr(), craft::platform::clock::monotonic_ms() - t0);
    pressed
}

/// [`show_document`]'s work.
fn show_document_body(app: &mut VectorcraftApp, ui: &mut Ui, win: Win, kind: BodyKind) -> bool {
    let area = ui.available_rect_before_wrap();
    let presenting = app.ui.screen_mode == 3;
    let scaling = app.ui_scaling();
    // A measuring run applies no view request: the view, its request and its fit wait for the pass
    // that shows the canvas.
    let measuring = craft::ui::runtime::measure::active(ui.ctx());
    if kind == BodyKind::Live && !measuring {
        // Before the tool takes this pass's drag: a drag the system takes over ends the tool's press in this pass.
        drag_out::follow(app, ui.ctx());
        // Each bar that shows in this pass notes its place ([`note_bars`]).
        app.canvas.bars = crate::caches::ShownBars { window: doc_windows::views::key(app, win), ..Default::default() };
    }
    // Presentation Mode shows the active artboard on the whole screen: it fits again when the screen changes.
    let refits = |v: &crate::state::View| !v.fitted || (presenting && v.rect != area);
    // The view command this pass runs, made for the display the window is on (Display Print Size at 100% Zoom).
    let command = doc_windows::view(app, win)
        .filter(|_| !measuring)
        .and_then(|v| v.request.map(|(r, _)| r.command()).or_else(|| refits(v).then_some(ViewCommands::FitArtboard)));
    // A zoom or turn asked for before the fit is made starts from the fitted view, a fit like any other.
    let fit_first = command.is_some_and(|c| crate::app::view::fits_window(c) != Some(true)) && doc_windows::view(app, win).is_some_and(refits);
    if fit_first {
        app.before_view_command(win, ViewCommands::FitArtboard);
    }
    if let Some(command) = command {
        app.before_view_command(win, command);
    }
    let ppp = ui.ctx().pixels_per_point();
    let native_ppp = ppp / ui.ctx().zoom_factor();
    let canvas_kind = app.canvas_of(Some(win));
    let large = !canvas_kind.is_infinite() && app.session.documents().get(win.0).is_some_and(|st| st.doc.is_large_canvas());
    let scheme = crate::app::view::zoom_scheme(app.print_ppi_of(Some(win)), native_ppp, canvas_kind, large);
    let target = view_target(app, win, &scheme);
    let Some(view) = doc_windows::view_mut(app, win) else { return false };
    // A canvas made standard again brings the view back into the window's zoom range, including Display Print Size.
    if !measuring && view.shown_canvas.is_some_and(|shown| shown != canvas_kind) {
        let device_zoom = view.zoom * f64::from(native_ppp);
        let clamped = scheme.clamp(device_zoom, target.document);
        if clamped != device_zoom {
            view.zoom = CanvasView::points_per_unit(clamped, native_ppp);
        }
    }
    let refit = refits(view);
    let (request, moved) = if measuring {
        (view.request, view.moved)
    } else {
        view.rect = area;
        (view.request.take(), view.moved.take())
    };
    let (mut queued, bounds) = match request {
        Some((request, bounds)) => (vec![request], bounds),
        None => (vec![], None),
    };
    if refit && queued.is_empty() {
        queued.push(ViewRequest::Place(ViewCommands::FitArtboard));
    }
    // A view the app asks for this pass (a fit, a zoom command) keeps its exact center.
    let requested = !queued.is_empty();
    let mut cv = view.canvas(scaling, area);
    // The canvas draws the view inside its rulers.
    let inside = if app.ui.view.rulers && !presenting { rulers::inside(ui, area) } else { area };
    if fit_first {
        fit_inside(&mut cv, inside, |cv| ViewCommands::FitArtboard.apply(cv, &target, None, ppp, &scheme));
    }
    let given = cv;
    // A zoom percentage (Actual Size) counts from the density of the display that shows this
    // window: it runs here with that display's zoom stops, which the canvas's own may not be.
    let mut moved = moved;
    let layers = move || bounds;
    let (handled_fit_all, ease) = apply_queued_fit_on_screen(&mut queued, &mut cv, &target, &layers, ppp, &scheme, |cv| {
        fit_inside(cv, inside, |cv| crate::app::view::fit_all_in_window(app, win, cv, ppp, &scheme))
    });
    if ease {
        moved = Some(ViewMove::Ease(given));
    }
    if !handled_fit_all && let Some(request) = queued.first().copied().filter(|r| crate::app::view::fits_window(r.command()) == Some(false)) {
        if request.command().apply(&mut cv, &target, Some(&layers), ppp, &scheme) && matches!(request, ViewRequest::Command(_)) {
            moved = Some(ViewMove::Ease(given));
        }
        queued.clear();
    }
    let (x, y, zero) = rulers::texts(app, win);
    let strips = if app.ui.view.rulers && !presenting {
        Some(rulers::strips(zero, kind))
    } else {
        rulers::hidden(app, ui.ctx());
        None
    };
    let outline = doc_windows::view(app, win).is_some_and(|view| view.outline);
    let pasteboard = app.session.documents().get(win.0).map(|st| artboards::pasteboard_color(app, st, outline));
    let layers = move || bounds;
    let host_caps_lock = craft::ui::runtime::lock_keys::caps_lock(ui.ctx());
    app.follow_caps_lock(host_caps_lock);
    app.canvas.theme_handle_side = Some(Env::of(ui).tokens.tokens().size.handle.md);
    // Measured on a rect larger than any strip, so that a small pane does not shorten them.
    let roomy = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1.0e4, 1.0e4));
    let clear = clear_of_scroll_bars(app, ui, roomy);
    app.canvas.scroll_bar_strips = (roomy.right() - clear.right(), roomy.bottom() - clear.bottom());
    // The canvas reverses the state it is given while the host's Caps Lock is on: given this, it shows precise
    // cursors while `precise_cursors` is on.
    let precise = app.precise_cursors() != host_caps_lock;
    let before_wheel = cv;
    // The framework uses one target for scrolling and fitting. Fit All and the Hand overview use the content bounds.
    let mut canvas_target = target;
    if let Some(bounds) = infinite_bounds(canvas_kind)
        && !queued.iter().any(|r| matches!(r.command(), ViewCommands::FitOnScreen | ViewCommands::FillScreen))
        && !ui.input(|i| i.pointer.primary_pressed() && i.key_down(egui::Key::H))
    {
        canvas_target.origin = bounds.origin();
        canvas_target.document = bounds.size();
    }
    let navigation = crate::app::view::navigation(&app.session.prefs);
    // The rulers ask where a dragged zero point snaps before the body runs, in the same pass: both use the app.
    let (shared, zero_snapped, pass_ctx) = (RefCell::new(&mut *app), Cell::new(false), ui.ctx().clone());
    let origin_snap = |at: craft_geom::Point, view: &CanvasView| {
        zero_snapped.set(true);
        rulers::snap_zero(&mut shared.borrow_mut(), &pass_ctx, at, view)
    };
    let mut canvas = Canvas::new("Document")
        .id(canvas_id(win))
        .view(Bind::bound(&mut cv))
        .document(canvas_target)
        .layer_bounds(&layers)
        .queued(&queued)
        .navigation(navigation)
        .body_nudges(ARROWS)
        .rulers(x, y)
        .with_rulers(strips.map(|strips| strips.origin_snap(&origin_snap)))
        .precise_cursors(precise);
    if let Some(pasteboard) = pasteboard {
        canvas = canvas.pasteboard(pasteboard);
    }
    canvas = match moved {
        Some(ViewMove::Ease(from)) => canvas.ease_from(from, None),
        Some(ViewMove::Jump) => canvas.jumped(),
        None => canvas,
    };
    let mut body = Body::default();
    let shown = canvas.show(ui, |ui, env| {
        let mut held = shared.borrow_mut();
        let app: &mut VectorcraftApp = &mut held;
        if kind == BodyKind::Live && !measuring && !zero_snapped.get() {
            rulers::drop_zero_guides(app, ui.ctx());
        }
        if let Some(mut space) = canvas_space(&env.env) {
            let mut pass = tool_pass(&env.env);
            let bar_paint = PaintSlot::reserve(ui.painter());
            let mut arc_view = space.target();
            if space.wheel().is_some_and(|w| !w.claimed && quick_pen_wheel::control_turn(app, &w)) {
                arc_view.zoom = before_wheel.zoom;
                arc_view.center = before_wheel.center;
                arc_view.rotation = before_wheel.rotation;
                for request in &queued {
                    request.command().apply(&mut arc_view, &target, Some(&layers), ppp, &scheme);
                }
            }
            let arc_turn = if kind == BodyKind::Live && app.ui.screen_mode < 3 {
                let mut bar_space = space;
                if space.wheel().is_some_and(|w| w.claimed || quick_pen_wheel::control_turn(app, &w)) {
                    bar_space.set_view(arc_view);
                }
                let bar = with_canvas_space(ui, bar_space, |ui| quick_pen_bar::quick_pen_bar(app, ui, &bar_space));
                note_bars(app, ui.ctx(), |bars| bars.quick_pen = bar);
                quick_pen_wheel::arc_size(app, ui.ctx(), &space, bar)
            } else {
                false
            };
            let bar_shapes = bar_paint.take_after(ui.ctx());
            // The framework settles wheel navigation before the body. A claimed share uses the
            // saved view for the controls, painting and tool host, including its first pass.
            if arc_turn {
                space.set_view(arc_view);
                if let Some(pass) = pass.as_mut() {
                    pass.space = Some(space);
                    pass.view = Some(arc_view);
                }
            }
            // The canvas's own pans (the wheel, a middle-button drag, keys) move the view by a step from where it was.
            let pan = (!measuring).then(|| {
                let rest = doc_windows::view(app, win)
                    .filter(|_| !requested)
                    .and_then(|v| v.pan_rest.filter(|rest| rest.kept == Some((v.center, v.zoom, v.rotation))));
                pan_on_device_pixels(rest, ui.ctx().input(|i| i.max_texture_side), &mut space, pass.as_mut())
            });
            let mut tool = pass.as_ref().map(|pass| BodyTool { pass, advanced: None });
            body = with_canvas_space(ui, space, |ui| {
                if let Some(tool) = &mut tool
                    && kind == BodyKind::Live
                    && app.ui.screen_mode != 3
                    && !ui.input(|i| i.pointer.any_pressed())
                    && continuing_hand(app, ui, tool.pass)
                {
                    tool.advanced = Some(tool_adapter::run(app, ui, tool.pass));
                }
                if let Some(BodyTool { advanced: Some((reply, overlays_at)), .. }) = &mut tool
                    && let Some(view) = reply.view.filter(|_| reply.pan.is_some() || reply.cancelled)
                {
                    space.set_view(settled_on_device_pixels(pan, view, false).0);
                    *overlays_at = overlays_at.map(|_| app.view_info());
                    let mut body = with_canvas_space(ui, space, |ui| show_body(app, ui, &space, tool, win, kind, bar_shapes));
                    body.hand_pan = true;
                    return body;
                }
                show_body(app, ui, &space, tool, win, kind, bar_shapes)
            });
            body.arc_view = arc_turn.then_some(arc_view);
            body.pan = pan;
        }
    });
    let output = shown.output;
    if measuring {
        return false;
    }
    if kind == BodyKind::Live
        && let Some(out) = &output.rulers
    {
        rulers::apply(app, ui, out, zero_snapped.get());
    }
    accessibility::describe_canvas(app, win, &output.response, kind == BodyKind::Live);
    let pressed = matches!(output.press.phase, PressPhase::Down { .. });
    let Body { reply, context_at, context_key, edited, hand_pan, arc_view, pan } = body;
    let request = reply
        .as_ref()
        .and_then(|r| r.context.as_ref())
        .map(|c| context_menu::Request { at: c.at, key: c.source == ContextSource::Key })
        .or(context_at.map(|at| context_menu::Request { at, key: context_key }));
    let jumped = edited.is_some();
    // Presentation Mode keeps its view through a drag of the middle button, which the canvas pans on its own, and a
    // wheel turn the Quick Pen tool takes for its arc size leaves other view requests in place.
    let keeps_given = presenting && ui.input(|i| i.pointer.middle_down());
    let pan = pan.filter(|_| !keeps_given);
    let view_now =
        if keeps_given { given } else { edited.or(reply.and_then(|r| r.view)).or(arc_view).or(pan.map(|p| p.view)).or(output.view).unwrap_or(cv) };
    // Pointer drags of the Hand, compass and scroll bars request absolute views without carrying a rounding remainder.
    let absolute_drag = hand_pan
        || (edited.is_some() || app.session.tool_id() == "hand" || tool_adapter::view_tool_held(app))
            && ui.input(|i| i.pointer.any_down() || i.pointer.any_released());
    let (view_now, pan) = settled_on_device_pixels(pan, view_now, !absolute_drag);
    if let Some(view) = doc_windows::view_mut(app, win) {
        view.set_canvas(&view_now, scaling);
        view.shown_canvas = Some(canvas_kind);
        view.pan_rest = pan.map(|rest| PanRest { kept: Some((view.center, view.zoom, view.rotation)), ..rest });
        // Fitted once, the view stays where it is moved.
        view.fitted |= refit;
        // An edit of the compass or a scroll bar reaches the next pass, which stops a running ease.
        view.moved = jumped.then_some(ViewMove::Jump);
    }
    if fit_first {
        app.after_view_command(win, ViewCommands::FitArtboard);
    }
    if let Some(command) = command {
        app.after_view_command(win, command);
    }
    if kind == BodyKind::Pane || presenting {
        return pressed;
    }
    if let Some(space) = output.space.as_ref() {
        let held = context_widget::held(app, ui, canvas_id(win), output.press.phase);
        let request = request.or(held.and_then(|at| context_widget::open(app, ui, space, at)));
        context_menu::show(app, ui, space, &output.response, request);
    }
    if let Some(tap) = output.multi_tap
        && app.session.prefs.touch_gestures
        && let Some(cmd) = crate::touch::tap_command(usize::from(tap.fingers), crate::workspaces::is_current(&app.ui, crate::workspaces::TOUCH))
    {
        crate::menus::invoke(app, cmd, json!({}));
    }
    pressed
}

/// What a canvas pan by whole device pixels ([`pan_step`]) left: the view the canvas settled on, the device pixels a
/// point it was shown at, and the part of a device pixel along each screen axis the pan has not moved yet (at most half
/// a pixel each way).
///
/// Temporary: storytold/craft-libs#5411 moves the canvas's pans and wheel steps by whole device pixels. Remove this,
/// [`crate::state::View::pan_rest`] and their callers with the craft-libs pin bump that brings it in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PanRest {
    view: CanvasView,
    pixels_per_point: f32,
    owed: (f64, f64),
    /// The app's center, zoom and rotation after keeping the settled view.
    kept: Option<(craft_geom::Point, f64, f64)>,
}

impl PanRest {
    /// A rest of nothing after `view`, shown at `pixels_per_point`.
    fn none(view: CanvasView, pixels_per_point: f32) -> Self {
        Self { view, pixels_per_point, owed: (0.0, 0.0), kept: None }
    }
}

/// `view`, when it differs from `from` only in its center: the view that moves the document from where `from` draws it
/// by a whole number of device pixels at `pixels_per_point` along each screen axis, the number nearest to how far
/// `view` moves it plus `owed` device pixels, with what is left of a pixel. Exactly half a pixel left stays owed. None
/// when `view` differs from `from` in more than its center, or `pixels_per_point` or the views are not usable.
pub(crate) fn pan_step(from: CanvasView, view: CanvasView, owed: (f64, f64), pixels_per_point: f32) -> Option<(CanvasView, (f64, f64))> {
    let ppp = f64::from(pixels_per_point);
    let mut moved = from;
    moved.center = view.center;
    if moved != view || !(ppp.is_finite() && ppp > 0.0 && view.zoom.is_finite() && view.zoom > 0.0) {
        return None;
    }
    let (a, b) = (from.affine() * craft_geom::Point::ZERO, view.affine() * craft_geom::Point::ZERO);
    let total = ((b.x - a.x) * ppp + owed.0, (b.y - a.y) * ppp + owed.1);
    let nearest = |t: f64| t.signum() * (t.abs() - 0.5).ceil().max(0.0);
    let whole = (nearest(total.0), nearest(total.1));
    let shift = egui::vec2((a.x + whole.0 / ppp - b.x) as f32, (a.y + whole.1 / ppp - b.y) as f32);
    if !(shift.x.is_finite() && shift.y.is_finite()) {
        return None;
    }
    let mut shown = view;
    if shift != egui::Vec2::ZERO {
        shown.center = view.center - view.unmap_vec(shift);
    }
    (shown.center.x.is_finite() && shown.center.y.is_finite()).then_some((shown, (total.0 - whole.0, total.1 - whole.1)))
}

/// Moves the view the canvas settled on in this pass (`space`'s target) from `rest.view` by whole pixels of the art's
/// frame ([`pan_step`], [`raster::frame_ppp`] with the display's largest texture side `max_side`), adding the part of a
/// pixel `rest` owes, and gives the tool host the same view in `pass`. The render worker then moves the frame it kept
/// ([`raster::render_job`]) instead of rendering the whole canvas for a pan by part of a pixel. Nothing is rounded while
/// a zoom eases, when the app changed the view since `rest`, or when the app asks for a view this pass (`rest` is None).
/// Returns the rest to keep.
fn pan_on_device_pixels(rest: Option<PanRest>, max_side: usize, space: &mut CanvasSpace, pass: Option<&mut ToolPass>) -> PanRest {
    let target = space.target();
    // The pixels of the art's frame, which are fewer than the device's when the frame would be wider than `max_side`.
    let ppp = raster::frame_ppp(target.rect.size(), space.pixels_per_point, max_side);
    let step = rest.filter(|rest| !space.easing() && rest.pixels_per_point == ppp).and_then(|rest| {
        let mut from = rest.view;
        // Match zooms separated only by the UI scaling round trip.
        if (from.zoom - target.zoom).abs() <= 1e-12 * from.zoom.abs().max(target.zoom.abs()) {
            from.zoom = target.zoom;
        }
        pan_step(from, target, rest.owed, ppp)
    });
    let Some((view, owed)) = step else {
        return PanRest::none(target, ppp);
    };
    if view != target {
        space.set_view(view);
        if let Some(pass) = pass {
            pass.space = Some(*space);
            pass.view = Some(view);
        }
    }
    PanRest { view, pixels_per_point: ppp, owed, kept: None }
}

/// `view`, the view the app keeps after this pass, moved from the view of `rest` by whole device pixels when it differs
/// from it in its center alone (a tool, a scroll bar or the compass panned it after [`pan_on_device_pixels`]), and the
/// rest to keep. Without `carry` (an absolute drag) the rest neither adds nor keeps a part of a pixel.
fn settled_on_device_pixels(rest: Option<PanRest>, view: CanvasView, carry: bool) -> (CanvasView, Option<PanRest>) {
    let Some(rest) = rest else { return (view, None) };
    if rest.view == view {
        return (view, Some(PanRest { owed: if carry { rest.owed } else { (0.0, 0.0) }, ..rest }));
    }
    let ppp = rest.pixels_per_point;
    match pan_step(rest.view, view, if carry { rest.owed } else { (0.0, 0.0) }, ppp) {
        Some((view, owed)) => (view, Some(PanRest { view, owed: if carry { owed } else { (0.0, 0.0) }, ..rest })),
        None => (view, Some(PanRest::none(view, ppp))),
    }
}

struct BodyTool<'a> {
    pass: &'a ToolPass,
    /// A Hand drag may apply its input before the body paints its overlays.
    advanced: Option<(ToolHostResponse, Option<vectorcraft_engine::ViewInfo>)>,
}

/// A Hand gesture that already owns its press can settle its view before drawing the body.
fn continuing_hand(app: &mut VectorcraftApp, ui: &Ui, pass: &ToolPass) -> bool {
    if !ToolHost::in_gesture(ui.ctx(), pass.id) {
        return false;
    }
    // A grabbed tool stays latched even if the Space key comes up before the mouse.
    match app.canvas.momentary.as_mut().and_then(|tools| tools.tool(Mods::default(), true)) {
        Some(tool) => tool == MomentaryTool::Hand,
        None => app.session.tool_id() == "hand",
    }
}

/// The body's controls take any new press before the tool host. The selection's marks and
/// display-only widgets are drawn after it, with the picture last.
fn show_body(
    app: &mut VectorcraftApp,
    ui: &mut Ui,
    space: &CanvasSpace,
    tool: Option<BodyTool<'_>>,
    win: Win,
    kind: BodyKind,
    bar_shapes: Vec<egui::Shape>,
) -> Body {
    let live = kind == BodyKind::Live;
    let presenting = app.ui.screen_mode == 3;
    let background = space.background();
    let mut out = Body {
        context_at: artboards::show(app, ui, space, win, kind).map(|p| space.view.to_screen(p)),
        context_key: background.context.is_none() && background.context_key,
        ..Body::default()
    };
    grids(app, ui, space, win);
    if live {
        find_shown_tool(app, ui.ctx(), space);
    }
    marks::with_memos_of(app, win, |app| marks::show(app, ui, space, win));
    // Invert the artwork and page marks before painting the canvas controls.
    let text_inversion = PaintSlot::reserve(&ui.painter().with_clip_rect(space.view.rect));
    if !presenting {
        if shows_current(app, win) {
            crate::panels::tabs::stop_guide(app, ui, space);
        }
        if live {
            crate::dialogs::simplify_slider::show(app, ui, &space.view);
        }
    }
    guides::show(app, ui, space, win, kind);
    // The hollow Live Corners, the selection's marks, and the bounding box, Live Corners and shape widgets paint here
    // in that order, under the 3D handles and the bars. All of them are display only and are drawn after the tool host
    // has taken this frame's pointer event, from the document as the event leaves it.
    let hollow = PaintSlot::reserve(ui.painter());
    let marks = PaintSlot::reserve(ui.painter());
    let shown_widgets = PaintSlot::reserve(ui.painter());
    if live && !presenting && !revolve_editing(app) {
        crate::panels::three_d::handles::show(app, ui, space);
    }
    if live {
        if !presenting {
            crate::dialogs::revolve_gizmo::show(app, ui, space);
        }
        selection_widgets::show(app, ui, space, win, kind);
        let cross = PaintSlot::reserve(ui.painter());
        out.edited = compass(app, ui, space).or_else(|| scroll_bars(app, ui, space, win));
        let bar_visibility = ui.scope_id().with("task-bar-visible");
        // The last pass that showed the bar. A pass that shows Home runs no body, so the bar appears again after it.
        let pass = ui.ctx().cumulative_pass_nr();
        let was_visible = ui.data(|data| data.get_temp::<u64>(bar_visibility)).is_some_and(|shown| shown + 1 >= pass);
        let mut task_bar_visible = false;
        let (mut task_bar_at, mut free_transform_at) = (None, None);
        if !app.ui.presenting() {
            let strip = crate::dialogs::simplify_slider::showing(app) || crate::dialogs::smooth_slider::showing(app);
            // The bars give way to a drag, not to a click.
            let dragging = in_gesture(app, ui.ctx()) && ui.input(|i| i.pointer.is_decidedly_dragging());
            let comparing = font_comparison::active(app);
            // The bar could cover a word that Retype's scan mode borders.
            let scanning = crate::panels::retype::scan::runs_on_canvas(app);
            // The Context widget takes the task bar's place.
            let context_widget = context_widget::showing(app);
            if let Some(at) = context_widget::show(app, ui, space) {
                (out.context_at, out.context_key) = (Some(at), false);
            }
            let task_bar = app.ui.task_bar && !revolve_editing(app) && !strip && !comparing && !scanning && !dragging && !context_widget;
            let task_bar = task_bar.then(|| task_bar::task_bar(app, ui, space, !was_visible)).flatten();
            task_bar_visible = task_bar.is_some();
            task_bar_at = task_bar;
            PaintSlot::reserve(ui.painter()).extend(ui.ctx(), bar_shapes);
            contour_bar::contour_bar(app, ui, space);
            font_comparison::show(app, ui, space);
            // After the task bar, which the row of character alternates keeps clear of.
            alternates_bar::alternates_bar(app, ui, space, task_bar);
            free_transform_at = crate::free_transform::show(app, ui, space);
            let area = clear_of_scroll_bars(app, ui, space.view.rect);
            if area.is_positive() {
                crate::dialogs::dimension::floating(app, ui, area);
            }
        }
        note_bars(app, ui.ctx(), |bars| (bars.task, bars.free_transform) = (task_bar_at, free_transform_at));
        if !task_bar_visible {
            crate::panels::retain_task_bar_paint_popover(app, ui, false, false);
        }
        // A measuring run never shows the bar, so what the last run on screen kept stands.
        if !craft::ui::runtime::measure::active(ui.ctx()) {
            if task_bar_visible {
                ui.data_mut(|data| data.insert_temp(bar_visibility, pass));
            } else {
                ui.data_mut(|data| data.remove_temp::<u64>(bar_visibility));
            }
            // Only the loaded Place cursor needs the old bar's hit area cleared in this frame. An extra pass during
            // selection gestures can interrupt the held-back presses that complete a double-click.
            if was_visible && !task_bar_visible && app.session.tool_id() == "place" {
                ui.ctx().request_discard("canvas task bar hidden");
            }
        }
        let view = app.view_info();
        let edited = app.session.tool_ime_target(view);
        let focused = ui.ctx().memory(|m| m.focused());
        let editor = crate::type_editing::show(app, ui, tool.as_ref().map(|tool| tool.pass.id));
        app.canvas.type_editor = editor;
        // The edit takes the keys of a pass whose focus stays on its editor (`menus::model::last_press`).
        if editor.is_some_and(|id| craft::ui::runtime::focus::has(ui.ctx(), id)) && ui.ctx().memory(|m| m.focused()) == focused {
            app.canvas.type_keys_at = Some(crate::menus::model::input_pass(ui.ctx()));
        }
        if let Some(BodyTool { pass, advanced }) = tool {
            let (reply, overlays_at) = advanced.unwrap_or_else(|| tool_adapter::run(app, ui, pass));
            if let Some(view_info) = overlays_at {
                tool_adapter::show_overlays(app, ui, space, view_info, text_inversion);
                hide_grid::show(app, ui, space, win, view_info);
            }
            out.reply = Some(reply);
            if let Some(editor) = editor {
                crate::type_editing::keep_keys(app, ui.ctx(), pass.id, editor, pass.press.phase);
            }
        }
        // An edit the tool host started (a double-click on type, a press in other type during an edit) shows its editor in
        // the same pass, so the keys of the next frame are the edit's.
        let view = app.view_info();
        if app.session.tool_ime_target(view) != edited {
            app.canvas.type_editor = crate::type_editing::show(app, ui, None);
        }
        paint_into(ui, cross, |ui| rotated_view_cross(app, ui, space));
    }
    paint_into(ui, hollow, |ui| widgets::show_hollow_corners(app, ui, space, kind));
    paint_into(ui, marks, |ui| {
        marks::with_memos_of(app, win, |app| {
            selection::show_outline_registrations(app, ui, space, win);
            selection::show_object_centers(app, ui, space, win, kind);
            selection::show(app, ui, space, win, kind);
        });
    });
    paint_into(ui, shown_widgets, |ui| widgets::show(app, ui, space, win, kind));
    drops::show(app, ui, win, kind);
    vectorcraft_render::placed_document::end_due_pauses();
    let bitmaps = vectorcraft_render::placed_document::generation();
    raster::picture(app, ui, space, win, kind);
    // A placed file that could not be read is tried again by the frame drawn after its pause.
    if let Some(left) = vectorcraft_render::placed_document::next_pause_end() {
        ui.ctx().request_repaint_after(left);
    }
    raster::show_bitmaps_made(ui.ctx(), bitmaps, vectorcraft_render::placed_document::generation());
    out
}

/// Runs `draw` now and moves the shapes it paints on `ui`'s layer to `slot`, their place in the paint order.
fn paint_into(ui: &mut Ui, slot: PaintSlot, draw: impl FnOnce(&mut Ui)) {
    let after = PaintSlot::reserve(ui.painter());
    draw(ui);
    slot.extend(ui.ctx(), after.take_after(ui.ctx()));
}

/// The keys held now, as the engine's tools read them, with `space` set while Space is down.
pub(crate) fn held_mods(ctx: &egui::Context) -> vectorcraft_tools::Mods {
    let (m, space) = ctx.input(|i| (i.modifiers, i.key_down(egui::Key::Space)));
    tool_adapter::held_tool_mods(m, craft::keymap::egui::platform(ctx), space)
}

/// The keys held now for the app's active tool, matching the modifiers a press hands it
/// ([`tool_adapter::pointer_event`]): with Rotate's Ctrl axis lock active, off macOS Ctrl is folded into Cmd by the
/// keymap, so Cmd is cleared as it is for the press. With the pref or Smart Guides off, Cmd stays and Ctrl still
/// borrows the last-used selection tool.
pub(crate) fn held_mods_for(app: &VectorcraftApp, ctx: &egui::Context) -> vectorcraft_tools::Mods {
    let mut mods = held_mods(ctx);
    let view = app.view_info();
    if mods.ctrl && tool_adapter::uses_physical_ctrl(app.session.tool_id(), &app.session.prefs, &view) && !craft::keymap::egui::platform(ctx).is_mac()
    {
        mods.cmd = false;
    }
    mods
}

/// The tool whose marks and widgets the canvas draws with the keys held now: while Cmd is held, the selection tool
/// a press at the pointer borrows ([`find_shown_tool`]), else the active tool. The Hand, which has none, while the
/// Retype panel's scan mode takes the presses.
pub(crate) fn shown_tool(app: &VectorcraftApp, ctx: &egui::Context) -> &'static str {
    if crate::panels::retype::scan::runs_on_canvas(app) {
        return "hand";
    }
    app.session.hover_tool_id(&held_mods_for(app, ctx))
}

/// Finds the tool whose marks and widgets the canvas draws this frame for the pointer where it is now
/// ([`vectorcraft_engine::Session::hover_tool_at`]), which [`shown_tool`] then answers. While the view moves, the art
/// under the pointer is not hit-tested again (#2452), and the last answer stays.
fn find_shown_tool(app: &mut VectorcraftApp, ctx: &egui::Context, space: &CanvasSpace) {
    let wait = cursor::hover_wait(&mut app.canvas.view_moved, ViewKey::of(&space.view), craft::ui::runtime::frame::clock(ctx));
    if wait.is_some() {
        return;
    }
    let held = held_mods_for(app, ctx);
    let named = app.session.shown_tool_id(&held);
    let at = ctx.input(|i| i.pointer.hover_pos()).filter(|p| space.view.rect.contains(*p)).map(|p| space.view.to_doc(p));
    let view = app.view_info();
    app.session.hover_tool_at(at, &held, view);
    // The status bar and the help bar are drawn before the canvas: when the tool they name changes with this
    // frame's pointer, they are drawn again.
    if app.session.shown_tool_id(&held) != named {
        ctx.request_repaint();
    }
}

/// The document grid, in the picture slot under the art when Grids In Back is on and over it
/// otherwise, and the pixel grid over the art.
fn grids(app: &VectorcraftApp, ui: &mut Ui, space: &CanvasSpace, win: Win) {
    if let Some((grid, in_back)) = app.session.documents().get(win.0).and_then(|st| grid::document_grid(app, st)) {
        let _ = if in_back { grid.picture() } else { grid }.show_at(ui, space.view.rect);
    }
    if let Some(grid) = grid::pixel_grid(app, app.print_ppi_of(Some(win))) {
        let _ = grid.show_at(ui, space.view.rect);
    }
}

/// While `rotatedViewCrossGuide` is on and the user is actively dragging with the Rotate View tool
/// (not in Presentation Mode), draws a screen-aligned red cross (+) guide centered on the view's
/// rotation pivot (`space.view.rect.center()`), clipped clear of the scroll bars. Latches for the
/// whole drag so releasing Shift or Space while holding the left mouse button keeps the guide
/// visible until the button is released.
fn rotated_view_cross(app: &mut VectorcraftApp, ui: &Ui, space: &CanvasSpace) {
    let key = ui.scope_id().with("rotated-view-cross-active");
    let drag_key = key.with("dragging");
    let was_active = ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
    let was_dragging = ui.data(|d| d.get_temp::<bool>(drag_key)).unwrap_or(false);
    let dragging = in_gesture(app, ui.ctx()) && ui.input(|i| i.pointer.primary_down());
    let rotating = match app.canvas.momentary.as_mut().and_then(|m| m.tool(Mods::default(), true)) {
        Some(tool) => tool == MomentaryTool::RotateView,
        None => app.canvas.rotate_view_ran,
    };
    let new_press = ui.input(|i| i.pointer.primary_pressed());
    let active = dragging && rotating && (was_active || new_press || !was_dragging);
    ui.data_mut(|d| {
        d.insert_temp(key, active);
        d.insert_temp(drag_key, dragging);
    });
    if !active || !app.session.prefs.rotated_view_cross_guide || app.ui.screen_mode >= 3 {
        return;
    }
    let clip = clear_of_scroll_bars(app, ui, space.view.rect);
    let center = space.view.rect.center();
    let painter = ui.painter().with_clip_rect(clip);
    let env = Env::of(ui);
    let style = craft::ui::style::StyleCx::of_env(ui.ctx(), &env);
    let red = egui::Stroke::new(style.tokens.stroke.thin, style.color(style.tokens.color.data.red).egui());
    painter.line_segment([egui::pos2(clip.left(), center.y), egui::pos2(clip.right(), center.y)], red);
    painter.line_segment([egui::pos2(center.x, clip.top()), egui::pos2(center.x, clip.bottom())], red);
}

/// The Rotate View compass while the view is turned: the view with the angle the user set.
fn compass(app: &VectorcraftApp, ui: &mut Ui, space: &CanvasSpace) -> Option<CanvasView> {
    if app.ui.screen_mode >= 3 || !RotateView::visible(space.view.rotation) {
        return None;
    }
    let mut turn = space.view.rotation;
    let rect = RotateView::compass_rect(ui, clear_of_scroll_bars(app, ui, space.view.rect));
    RotateView::new(tl!("Rotate View"), Bind::bound(&mut turn), false).show_at(ui, rect);
    (turn != space.view.rotation).then(|| {
        let mut view = space.view;
        view.rotation = turn;
        view
    })
}

/// `rect` without the strips the scroll bars take, in the screen modes that show them ([`scroll_bars`]).
pub(crate) fn clear_of_scroll_bars(app: &VectorcraftApp, ui: &Ui, rect: egui::Rect) -> egui::Rect {
    if app.ui.screen_mode >= 2 {
        return rect;
    }
    CanvasScrollbars::clear_of(ui, rect, false, ShownBars::Both)
}

/// Where the canvas's floating bars may go: `rect` clear of the scroll bars ([`clear_of_scroll_bars`]) and a section
/// gap in from each edge.
fn bar_area(app: &VectorcraftApp, ui: &Ui, rect: egui::Rect) -> egui::Rect {
    clear_of_scroll_bars(app, ui, rect).shrink(Env::of(ui).tokens.space.gap.section)
}

/// The scroll bars along the right and bottom edges (Normal and Full Screen with Menu Bar): the view
/// a thumb drag or page press moved.
fn scroll_bars(app: &mut VectorcraftApp, ui: &mut Ui, space: &CanvasSpace, win: Win) -> Option<CanvasView> {
    if app.ui.screen_mode >= 2 {
        return None;
    }
    let visible = space.view.visible();
    let bounds = infinite_bounds(app.canvas_of(Some(win))).or_else(|| app.content_bounds())?;
    let extent = bounds.inflate(visible.width() / 2.0, visible.height() / 2.0);
    let mut bar_view = space.view;
    CanvasScrollbars::new(tl!("Scroll"), Bind::bound(&mut bar_view), extent).show_at(ui, space.view.rect);
    (bar_view != space.view).then_some(bar_view)
}

fn infinite_bounds(canvas: CanvasKind) -> Option<Rect> {
    let limit = canvas.coord_limit();
    canvas.is_infinite().then(|| Rect::new(-limit, -limit, limit, limit))
}

/// The bounds of the art and the artboards together, and the artboard Fit Artboard shows (the view's,
/// the first when it has gone). The bounds are measured once per document revision ([`VectorcraftApp::content_bounds_of`]).
/// Fit All in Window zooms up to the greatest zoom of `scheme`, as Fit Artboard does.
pub(crate) fn view_target(app: &mut VectorcraftApp, win: Win, scheme: &ZoomScheme) -> ViewTarget {
    let all = app.content_bounds_of(win.0);
    let (Some(st), Some(view)) = (app.session.documents().get(win.0), doc_windows::view(app, win)) else {
        return ViewTarget::new(Size::new(1.0, 1.0));
    };
    let target = ViewTarget::over(document_bounds(all)).fit_ceiling(scheme.max_device());
    match st.doc.artboards.get(view.artboard).or(st.doc.artboards.first()) {
        Some(a) => target.artboard(a.rect),
        None => target,
    }
}

/// The bounds the view fits: the art and the artboards together (`all`), at least 1 × 1.
/// They start wherever the topmost and leftmost of those are, which may be above or left of the first artboard.
pub(crate) fn document_bounds(all: Option<Rect>) -> Rect {
    all.map_or(Rect::new(0.0, 0.0, 1.0, 1.0), |r| Rect::from_origin_size(r.origin(), (r.width().max(1.0), r.height().max(1.0))))
}

/// Runs `fit` on `cv` in `inside`, the part of the canvas inside its rulers, and gives `cv` its own
/// rectangle back. Returns what `fit` returns.
fn fit_inside(cv: &mut CanvasView, inside: egui::Rect, fit: impl FnOnce(&mut CanvasView) -> bool) -> bool {
    let area = std::mem::replace(&mut cv.rect, inside);
    let fitted = fit(cv);
    cv.rect = area;
    fitted
}

/// Applies queued `FitOnScreen` requests in exact queue order (running any earlier queued
/// requests first so a later `FitOnScreen` wins over an earlier `FitArtboard`). Leaves a
/// `FitOnScreen` request unconsumed when `fit_all` returns `false`.
pub(crate) fn apply_queued_fit_on_screen(
    queued: &mut Vec<ViewRequest>,
    cv: &mut CanvasView,
    target: &ViewTarget,
    layers: &dyn Fn() -> Option<Rect>,
    ppp: f32,
    scheme: &craft::behavior::ZoomScheme,
    mut fit_all: impl FnMut(&mut CanvasView) -> bool,
) -> (bool, bool) {
    let mut handled = false;
    let mut ease = false;
    let mut i = 0;
    while i < queued.len() {
        let request = queued[i];
        if request.command() == ViewCommands::FitOnScreen {
            for earlier in queued.drain(..i) {
                if earlier.command().apply(cv, target, Some(&layers), ppp, scheme) && matches!(earlier, ViewRequest::Command(_)) {
                    ease = true;
                }
            }
            if fit_all(cv) {
                queued.remove(0);
                if matches!(request, ViewRequest::Command(_)) {
                    ease = true;
                }
                handled = true;
                i = 0;
                continue;
            }
            i = 1;
            continue;
        }
        i += 1;
    }
    (handled, ease)
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_ui_scaling;
