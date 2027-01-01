use super::control_bar::SnapMenu;
use super::{ROTATE_VIEW_ANGLES, Ui, VectorcraftApp, json};
use craft::behavior::kurbo::{Point, Size};
use craft::behavior::{CanvasView, IconId};
use craft::i18n::{DateFormat, DateStyle, DateTime, TimeZone};
use craft::ui::bars::{Bar, BarBackgroundPress, BarKind, StatusMessage, StatusProgress};
use craft::ui::buttons::{Button, IconButton};
use craft::ui::contract::{
    Bind, BodyCx, Entry, Gap, LabelKind, LiveRoom, MemoProps, MemoView, Outbox, Outcome as _, Props as _, Show as _, ShowContainer as _, SideLabel,
    Trigger,
};
use craft::ui::display::{Divider, Elide, Shade, Text};
use craft::ui::form::Field;
use craft::ui::layout_components::Row;
use craft::ui::menu::{Menu, MenuItem, entry_rows};
use craft::ui::pickers::{Select, SelectLook};
use craft::ui::runtime::env::{Env, UnitKind};
use craft::ui::style::TypeRole;
use craft::ui::text::ZoomField;
use vectorcraft_engine::doc::CanvasKind;

/// The navigation controls' displayed values and their conversion inputs.
#[derive(PartialEq)]
pub(super) struct Navigation {
    cur: usize,
    zoom: Option<f64>,
    document: Size,
    scaling: f32,
    print: Option<f64>,
    shown_zoom: Option<f64>,
    canvas: CanvasKind,
    is_large: bool,
    has_view: bool,
    turned: usize,
    degrees: f64,
    print_size: bool,
}

impl Navigation {
    pub(super) fn of(app: &VectorcraftApp) -> Self {
        let st = app.session.active();
        let count = st.map_or(0, |d| d.doc.artboards.len());
        let cur = crate::panels::artboards::selected(app, count);
        let view = app.view();
        let rotation = view.map_or(0.0, |v| v.rotation);
        let print = app.print_ppi();
        Self {
            cur,
            zoom: app.canvas_view().map(|v| v.zoom),
            document: st.and_then(|d| d.doc.artboards.get(cur)).map_or(Size::new(1.0, 1.0), |a| Size::new(a.rect.width(), a.rect.height())),
            scaling: app.ui_scaling(),
            print,
            shown_zoom: view.map(|v| crate::state::zoom_display_percent(v.zoom, print)),
            canvas: app.canvas_of(None),
            is_large: st.is_some_and(|d| !d.doc.canvas.is_infinite() && d.doc.is_large_canvas()),
            has_view: view.is_some(),
            turned: ROTATE_VIEW_ANGLES.iter().position(|(_, a)| (rotation - a).abs() < 1e-9).unwrap_or(usize::MAX),
            // Adding 0.0 turns the -0 of a small negative angle into 0.
            degrees: rotation.round() + 0.0,
            print_size: app.session.prefs.display_print_size,
        }
    }

    /// Whether the active document has a view the controls act on.
    pub(super) fn has_view(&self) -> bool {
        self.has_view
    }

    /// The Zoom field and the Zoom Presets menu, as the memoized view `id`, in the status bar's look or as a framed
    /// field (`framed`). What they choose goes to `picks` ([`run_picks`]).
    pub(super) fn show_zoom(&self, id: &'static str, framed: bool, picks: &mut Vec<NavigationPick>, ui: &mut Ui) {
        let zoom = ZoomControls {
            zoom: self.zoom,
            document: self.document,
            scaling: self.scaling,
            print: self.print,
            shown_zoom: self.shown_zoom,
            canvas: self.canvas,
            is_large: self.is_large,
            has_view: self.has_view,
            print_size: self.print_size,
            framed,
            lang: crate::i18n::current(),
            picked: Outbox::new(picks),
        };
        let _ = MemoView::new(id, zoom, show_zoom).show(ui);
    }

    /// The artboard navigator, as the memoized view `id`. What it chooses goes to `picks` ([`run_picks`]).
    pub(super) fn show_artboards(&self, id: &'static str, app: &VectorcraftApp, picks: &mut Vec<NavigationPick>, ui: &mut Ui) {
        let navigator = ArtboardNavigator {
            cur: self.cur,
            artboards: app.session.active().map_or(&[][..], |d| d.doc.artboards.as_slice()),
            names_version: artboard_names_version(app, ui.ctx()),
            lang: crate::i18n::current(),
            picked: Outbox::new(picks),
        };
        let _ = MemoView::new(id, navigator, show_artboards).show(ui);
    }
}

/// Runs the command of the last choice of each kind in `picks`, as the controls report one choice of each in a pass.
pub(super) fn run_picks(app: &mut VectorcraftApp, picks: Vec<NavigationPick>) {
    let (mut zoom_to, mut invalid_zoom, mut preset_pick, mut rotate_to, mut go) = (None, None, None, None, None);
    let mut print_size = false;
    for pick in picks {
        match pick {
            NavigationPick::Zoom(zoom) => zoom_to = Some(zoom),
            NavigationPick::InvalidZoom(message) => invalid_zoom = Some(message),
            NavigationPick::Preset(preset) => preset_pick = Some(preset),
            NavigationPick::PrintSize => print_size = true,
            NavigationPick::Rotate(i) => rotate_to = Some(i),
            NavigationPick::Artboard(to) => go = Some(to),
        }
    }
    // It fails only without a document, when there is no view to turn or zoom.
    if let Some(zoom) = zoom_to {
        app.run("view.setZoom", json!({"zoom": zoom})).ok();
    }
    match preset_pick {
        Some(ZoomPreset::Percent(zoom)) => {
            app.run("view.setZoom", json!({ "zoom": zoom })).ok();
        }
        Some(ZoomPreset::FitOnScreen) => {
            app.run("view.fitArtboard", json!({})).ok();
        }
        Some(ZoomPreset::FitAll) => {
            app.run("view.fitAll", json!({})).ok();
        }
        None => {}
    }
    if print_size {
        crate::menus::invoke(app, "view.printSize", json!({}));
    }
    if let Some(&(_, angle)) = rotate_to.and_then(|i| ROTATE_VIEW_ANGLES.get(i)) {
        app.run("view.rotate", json!({"angle": angle})).ok();
    }
    if let Some(to) = go
        && let Err(e) = app.run("view.goToArtboard", json!({ "index": to }))
    {
        app.status(e);
    }
    if let Some(message) = invalid_zoom {
        app.status(message);
    }
}

fn readout_format(app: &VectorcraftApp) -> std::sync::Arc<craft::i18n::Format> {
    app.host.i18n().map_or_else(|| crate::i18n::shared().format(), craft::i18n::I18n::format)
}

fn pointer_readout(app: &VectorcraftApp, format: &craft::i18n::Format) -> ([String; 2], &'static str) {
    let unit = app.session.general_unit();
    let origin = app.ruler_origin();
    let pointer = [("X", app.hover_doc.map(|p| p.x - origin.x)), ("Y", app.hover_doc.map(|p| p.y - origin.y))]
        .map(|(axis, value)| value.map(|v| format!("{axis}: {} {}", format.number_ungrouped(unit.from_pt(v), 2), unit.suffix())).unwrap_or_default());
    (pointer, unit.suffix())
}

fn timing_readout(app: &VectorcraftApp, format: &craft::i18n::Format, render: &str, ui_name: &str) -> [String; 3] {
    let fps = if app.perf.fps > 0.0 { format!("{} fps", format.number_ungrouped(app.perf.fps, 0)) } else { "\u{2013} fps".into() };
    [
        format!("{render} {} ms", format.number_ungrouped(app.perf.render_ms, 1)),
        format!("{ui_name} {} ms", format.number_ungrouped(app.perf.frame_ms, 1)),
        fps,
    ]
}

/// The navigators and the slots around them share the reading of the artboard names.
pub(super) fn artboard_names_version(app: &VectorcraftApp, ctx: &egui::Context) -> u64 {
    crate::dock::inputs::derived(ctx, "status-artboard-names", app.session.active().map(|d| (d.uid, d.reverts, d.revision)), || {
        app.session.active().map(|d| d.doc.artboards.iter().map(|a| a.name.clone()).collect::<Vec<_>>())
    })
}

/// Sample at the status slot's turn. Clock repaint scheduling and crash-log acknowledgement
/// happen in the body, so those passes must run it.
pub(crate) fn status_version(app: &VectorcraftApp, ctx: &egui::Context) -> Option<u64> {
    let busy = busy_labels(app);
    let message = bar_message(app, &busy);
    if app.ui.status_bar_show == StatusBarShow::DateTime || message.as_ref().is_some_and(|message| message.crash_notice) {
        return None;
    }
    let held = crate::canvas::held_mods_for(app, ctx);
    let lang = crate::i18n::current();
    let artboards = artboard_names_version(app, ctx);
    Some(crate::dock::inputs::generation(
        ctx,
        "status-slot",
        (
            (Navigation::of(app), app.session.prefs.constrain_angle, crate::theme::panel_rules(&app.session.prefs)),
            artboards,
            (app.ui.status_bar, app.files_outside_folders()),
            // The readouts show in their own rooms (`status_readouts`), so a new time or pointer position replays the
            // bar. Language and number format changes can resize their reserved rooms.
            lang,
            readout_format(app).generation(),
            (super::control_bar::SnapChecks::of(app), app.session.prefs.hide_status_bar_snapping, app.session.prefs.show_status_bar_timings),
            app.ui.status_bar_show,
            info_text(app, &held).0,
            app.session.script_running(),
            busy.first().map(|label| crate::i18n::msg_job(label)),
            busy.len(),
            message,
        ),
    ))
}

/// The room the status bar leaves for its pointer position readout.
fn pointer_room() -> LiveRoom {
    LiveRoom::new("status-bar-pointer")
}

/// The room the status bar leaves for its timings.
fn timings_room() -> LiveRoom {
    LiveRoom::new("status-bar-timings")
}

/// Shows the status bar's pointer position readout and timings in the rooms the bar left for them in this pass. Call
/// it after the window's shell, outside the status slot, so the slot replays while only these readouts change.
pub fn status_readouts(app: &VectorcraftApp, ui: &mut Ui) {
    let format = readout_format(app);
    pointer_room().show(ui, |ui| pointer_content(app, &format, ui));
    timings_room().show(ui, |ui| timings_content(app, &format, ui));
}

/// The pointer position readout in its room.
fn pointer_content(app: &VectorcraftApp, format: &craft::i18n::Format, ui: &mut Ui) {
    // With no hover point the axes stay empty and keep their width.
    let (pointer, suffix) = pointer_readout(app, format);
    Row::new().gap(Gap::Item).show(ui, |ui, _| {
        let pointer = PointerReadout { texts: &pointer, suffix, format_version: format.generation(), format };
        let _ = MemoView::new("status-bar-pointer", pointer, show_pointer).show(ui);
    });
}

/// The timings in their room.
fn timings_content(app: &VectorcraftApp, format: &craft::i18n::Format, ui: &mut Ui) {
    let lang = crate::i18n::current();
    let render = crate::i18n::tr_ctx(lang, "diagnostics", "render");
    let ui_name = crate::i18n::tr_ctx(lang, "diagnostics", "ui");
    let times = timing_readout(app, format, render, ui_name);
    Row::new().gap(Gap::Item).show(ui, |ui, _| {
        let timings = Timings { times: &times, render_name: render, ui_name, format_version: format.generation(), format };
        let _ = MemoView::new("status-bar-timings", timings, show_timings).show(ui);
    });
}

/// The button that shows Constrain Angle's `angle` (degrees) with up to two decimals while it is not 0. An angle nearer to
/// 0 than 0.01° shows as 0.01° or -0.01°, never as 0°. Returns whether it was clicked, which sets the angle back to 0
/// (`view.resetConstrainAngle`).
fn constrain_angle_button(angle: f64, ui: &mut Ui) -> bool {
    let shown = Env::of(ui).units().text(UnitKind::Degrees, angle.abs().max(0.01).copysign(angle), 0..=2);
    Button::new(format!("{shown} {}", tl!("Constrain Angle")))
        .painted(shown)
        .icon(IconId::new("dc-constrain-angle"))
        .tooltip(tl!("Shift and the arrow keys follow Constrain Angle. Click to set it to 0°."))
        .show(ui)
        .response()
        .clicked()
}

/// The button that shows while “Let agents use files outside their folders” is on. Returns whether it was clicked, which
/// opens Preferences › AI Integrations (`prefs.agents`).
fn agent_files_button(ui: &mut Ui) -> bool {
    Button::new(tl!("Agents Can Use All Your Files"))
        .icon(IconId::new("dc-prefs-integrations"))
        .tooltip(tl!(
            "“Let agents use files outside their folders” is on: an agent can open, change and replace any file that you can. Click to open Preferences › AI Integrations."
        ))
        .show(ui)
        .response()
        .clicked()
}

/// The bar in place of the hidden status bar while “Let agents use files outside their folders” is on: only its button.
pub(crate) fn agent_files_bar(app: &mut VectorcraftApp, ui: &mut Ui) {
    let rules = crate::theme::panel_rules(&app.session.prefs);
    let mut clicked = false;
    Bar::new(tl!("AI Agents"), BarKind::Status).rules(rules).background_press(BarBackgroundPress::Absorb).show(ui, |ui, _| {
        clicked = agent_files_button(ui);
    });
    if clicked {
        crate::menus::invoke(app, "prefs.agents", json!({}));
    }
}

/// The context menu on the bar's empty space, outside the rects in `occupied`: Hide Status Bar, and the check that
/// shows or hides the timings (`showStatusBarTimings`), which this saves. Returns whether Hide Status Bar was chosen.
fn empty_space_menu(app: &mut VectorcraftApp, ui: &mut Ui, bar: &egui::Response, occupied: &[egui::Rect]) -> bool {
    let timings = app.session.prefs.show_status_bar_timings;
    let ran = super::bar_menu(ui, bar, tl!("Status Bar"), occupied, |ui| {
        let hide = MenuItem::new(tl!("Hide Status Bar")).show(ui).ran;
        (hide, MenuItem::new(tl!("Show Render Times in the Status Bar")).check(timings).show(ui).ran)
    });
    let (hide, switch) = ran.unwrap_or_default();
    if switch && let Err(e) = crate::prefs_dialog::save_switch(app, "showStatusBarTimings", !timings) {
        app.status(e);
    }
    hide
}

/// Shows the status bar: zoom, rotation, Constrain Angle while it is not 0, the button that says agents can use all files
/// while they can, artboard navigator, the info field with its
/// Show menu, Stop, the background-work progress and the message. While work runs, the start's notices and any new
/// message show after the progress. The bar ends with the pointer position, the timings while Show Render Times in the
/// Status Bar is on, and the snapping controls, which leave a narrow bar before the message is elided.
pub fn status_bar(app: &mut VectorcraftApp, ui: &mut Ui) {
    // A replay audit's run of the body checks a replay: it is not a run of the pass.
    #[cfg(test)]
    if !craft::ui::testing::in_audit_run(ui.ctx()) {
        tests::BAR_RUNS.with(|n| n.set(n.get() + 1));
    }
    let held = crate::canvas::held_mods_for(app, ui.ctx());
    let (info, next) = info_text(app, &held);
    if let Some(secs) = next {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(secs));
    }
    let nav = Navigation::of(app);
    let lang = crate::i18n::current();
    let mut picks = Vec::new();
    let shows: Vec<Entry<StatusBarShow>> =
        StatusBarShow::ALL.into_iter().map(|s| Entry::new(s, s.label()).checked(app.ui.status_bar_show == s)).collect();
    let busy = busy_labels(app);

    let (mut show_pick, mut stop, mut reset_angle, mut open_agents) = (None, false, false, false);
    let agent_files = app.files_outside_folders();
    let constrain_angle = app.session.prefs.constrain_angle;
    let mut snapping = Vec::new();
    let checks = super::control_bar::SnapChecks::of(app);
    // Convenience controls leave first: direct toggles, then the Smart Guides menu, then the Snapping menu. The timings
    // and pointer position leave after them, and all trailing groups leave before the navigation, info field or message
    // narrows.
    // Each group's row stays outside its memoized view, so the bar sees the row's rank. The pointer position and the
    // timings change in nearly every frame: their rows leave a room each, which `status_readouts` fills after the
    // bar, so the bar replays while only they change.
    let shown: &VectorcraftApp = app;
    let timings_shown = shown.session.prefs.show_status_bar_timings;
    let format = readout_format(shown);
    let mut occupied = Vec::new();
    let mut body_rect = None;
    let readouts = |ui: &mut Ui, _: &mut BodyCx<'_>| {
        let sizing = ui.is_sizing_pass();
        if !sizing {
            occupied.clear();
        }
        let mut mark = |rect: egui::Rect| {
            if !sizing && rect.width() > 0.0 && rect.height() > 0.0 {
                occupied.push(rect);
            }
        };
        let row = Row::new().gap(Gap::Item).fit_rank(5).show(ui, |ui, _| {
            let _ = pointer_room().reserve(ui, |ui| pointer_content(shown, &format, ui));
        });
        mark(row.output.rect);
        // Preferences › User Interface › Show Render Times in the Status Bar.
        if timings_shown {
            let row = Row::new().gap(Gap::Item).fit_rank(4).show(ui, |ui, _| {
                let _ = timings_room().reserve(ui, |ui| timings_content(shown, &format, ui));
            });
            mark(row.output.rect);
        }
        // Preferences › User Interface › Hide Snapping Controls in the Status Bar.
        if shown.session.prefs.hide_status_bar_snapping {
            return;
        }
        let row = Row::new().gap(Gap::Item).fit_rank(1).show(ui, |ui, _| {
            let toggles = Snapping { checks, lang, picked: Outbox::new(&mut snapping) };
            let _ = MemoView::new("status-bar-snap-toggles", toggles, show_snap_toggles).show(ui);
        });
        mark(row.output.rect);
        let row = Row::new().fit_rank(2).show(ui, |ui, _| {
            let menu = Snapping { checks, lang, picked: Outbox::new(&mut snapping) };
            let _ = MemoView::new("status-bar-smart-guides-menu", menu, show_smart_guides_menu).show(ui);
        });
        mark(row.output.rect);
        let row = Row::new().fit_rank(3).show(ui, |ui, _| {
            let menu = Snapping { checks, lang, picked: Outbox::new(&mut snapping) };
            let _ = MemoView::new("status-bar-snapping-menu", menu, show_snapping_menu).show(ui);
        });
        mark(row.output.rect);
    };
    // PLAN: assumed VectorcraftApp::canvas_view() -> Option<CanvasView> (cv.S4) and the label msgid "Status Bar".
    let rules = crate::theme::panel_rules(&app.session.prefs);
    let bar = Bar::new(tl!("Status Bar"), BarKind::Status).rules(rules).background_press(BarBackgroundPress::Absorb).trailing(readouts);
    let bar = bar.show(ui, |ui, _| {
        let body_start = ui.cursor().min;
        nav.show_zoom("status-bar-zoom", false, &mut picks, ui);
        let rotation = Rotation { has_view: nav.has_view, turned: nav.turned, degrees: nav.degrees, lang, picked: Outbox::new(&mut picks) };
        let _ = MemoView::new("status-bar-rotation", rotation, show_rotation).show(ui);
        if constrain_angle != 0.0 {
            reset_angle = constrain_angle_button(constrain_angle, ui);
        }
        if agent_files {
            open_agents = agent_files_button(ui);
        }
        // The rule is a member of the bar, outside the memoized views, so each view is one control tall and the bar
        // centers it on its line.
        Divider::vertical().show(ui);
        nav.show_artboards("status-bar-artboards", app, &mut picks, ui);
        Divider::vertical().show(ui);
        // An empty readout shows a dash.
        let shown = if info.is_empty() { "\u{2013}" } else { info.as_str() };
        Text::new(shown.to_owned()).shade(Shade::Muted).elide(Elide::End).show(ui);
        let more = IconButton::new(IconId::new("chevron_down")).label(tl!("Show")).show(ui);
        let mut body_end = more.response().rect;
        show_pick = Menu::new(tl!("Show")).values().opened_by(more.response(), Trigger::Press).pick(ui, &shows).picked;
        if app.session.script_running() {
            let btn = Button::new(tl!("Stop")).show(ui);
            body_end = body_end.union(btn.response().rect);
            stop = btn.response().clicked();
        }
        if let Some(job) = busy.first() {
            let label = crate::i18n::msg_job(job);
            let text = match busy.len() - 1 {
                0 => format!("{label}\u{2026}"),
                more => format!("{label}\u{2026} (+{more})"),
            };
            // The message's rule, so the work shows where the message was. A new message follows it after its own.
            Divider::vertical().show(ui);
            let prog = StatusProgress::new(text, None).show(ui);
            body_end = body_end.union(prog.response.rect);
        }
        body_end = body_end.union(show_bar_message(app, &busy, ui));
        if !ui.is_sizing_pass() {
            let min_x = body_start.x.min(body_end.left());
            let max_x = body_start.x.max(body_end.right());
            body_rect = Some(egui::Rect::from_min_max(egui::pos2(min_x, body_end.top()), egui::pos2(max_x, body_end.bottom())));
        }
    });
    occupied.extend(body_rect);
    let hide = empty_space_menu(app, ui, &bar.output.response, &occupied);
    // Which groups the bar leaves out follows the sizes of these rooms, also in a run that keeps the groups' earlier
    // measures and runs none of them: the bar reads the sizes in every run.
    for room in [Some(pointer_room()), timings_shown.then(timings_room)].into_iter().flatten() {
        room.size(ui.ctx());
    }

    if hide {
        super::hide_bar(app, "window.statusBar", tl!("Status Bar hidden. You can show it again from the Window menu."));
    }
    if stop {
        app.session.script_interrupt().set();
    }
    if reset_angle {
        crate::menus::invoke(app, "view.resetConstrainAngle", json!({}));
    }
    if open_agents {
        crate::menus::invoke(app, "prefs.agents", json!({}));
    }
    // The menu reports after the toggles, and the last choice counts.
    if let Some((id, params)) = snapping.pop() {
        crate::menus::invoke(app, id, params);
    }
    if let Some(show) = show_pick
        && let Err(e) = app.run("view.statusBarShow", json!({ "show": show.param() }))
    {
        app.status(e);
    }
    run_picks(app, picks);
}

/// What the status bar's Zoom field and Zoom Presets menu read. The bar replays them while these hold still and
/// nothing reaches them (`MemoView`). The canvas view's center is not among them, so a pan replays them.
#[derive(MemoProps)]
struct ZoomControls<'a> {
    /// The canvas view's zoom (`CanvasView::zoom`), which the Zoom field shows and edits.
    zoom: Option<f64>,
    /// The size of the artboard the navigator shows, which the Zoom field fits.
    document: Size,
    /// UI Scaling, which divides the canvas view's zoom.
    scaling: f32,
    /// The density zoom percentages count from ([`VectorcraftApp::print_ppi`]).
    print: Option<f64>,
    /// The view's zoom percentage, which the Zoom Presets menu checks.
    shown_zoom: Option<f64>,
    /// The active document's canvas, whose zoom range the Zoom Presets menu lists stops within.
    #[memo_props(hash = "a canvas kind: standard or infinite")]
    canvas: CanvasKind,
    /// Whether the active standard document is in Large Canvas mode.
    is_large: bool,
    /// Whether the active document has a view to zoom.
    has_view: bool,
    /// Display Print Size at 100% Zoom is on, which the menu's last row checks.
    print_size: bool,
    /// The Zoom field has a field's own frame and size instead of the status bar's look.
    framed: bool,
    #[memo_props(hash = "an interface language: an index into the languages offered")]
    lang: crate::i18n::Lang,
    /// What the controls chose in the pass.
    picked: Outbox<'a, NavigationPick>,
}

/// The Zoom field and the Zoom Presets menu of the status bar, from [`ZoomControls`].
fn show_zoom(p: &mut ZoomControls<'_>, ui: &mut Ui) {
    #[cfg(test)]
    tests::ZOOM_RUNS.with(|n| n.set(n.get() + 1));
    // The field reads only the view's zoom, and the bar reads only the zoom of the view it commits.
    let view = p.zoom.map(|zoom| CanvasView::new(egui::Rect::ZERO, Point::ZERO, zoom));
    let document = p.document;
    let framed = p.framed;
    let zoom = Field::new(tl!("Zoom")).side(SideLabel::new().kind(LabelKind::Hidden)).show(ui, |ui, _| {
        let field = ZoomField::new(tl!("Zoom"), view, document).scrub(true);
        if framed { field.show(ui) } else { field.status_bar().show(ui) }
    });
    // The field edits the canvas view, whose zoom is divided by UI Scaling; `view.setZoom` takes the view's zoom.
    if let Some(zoom) = zoom.inner {
        if let Some(view) = zoom.view.committed() {
            let percent = crate::state::zoom_display_percent(crate::state::View::zoom_of_canvas(view, p.scaling), p.print);
            p.picked.send(NavigationPick::Zoom(percent));
        }
        if let Some(invalid) = zoom.invalid_zoom {
            p.picked.send(NavigationPick::InvalidZoom(invalid.message(&Env::of(ui))));
        }
    }
    let presets = zoom_presets(p.shown_zoom, p.print, p.canvas, p.is_large);
    let open_presets = IconButton::new(IconId::new("chevron_down")).label(tl!("Zoom Presets")).enabled(p.has_view).show(ui);
    // Print Size is a switch beside the zooms, so its row shows a check mark, not the radio mark of a value menu's entry.
    Menu::new(tl!("Zoom Presets")).values().opened_by(open_presets.response(), Trigger::Press).show(ui, |ui, _| {
        if let Some(preset) = entry_rows(ui, &presets).and_then(|at| presets.get(at)).and_then(Entry::value) {
            p.picked.send(NavigationPick::Preset(*preset));
        }
        Divider::horizontal().show(ui);
        let mut print_size = MenuItem::new(tl!("Print Size at 100%")).check(p.print_size);
        // What Preferences says of the setting, which names the size used where the display reports none.
        if let Some(about) = crate::prefs_dialog::description("displayPrintSize") {
            print_size = print_size.tooltip(tl!(about)).description(tl!(about));
        }
        if print_size.show(ui).ran {
            p.picked.send(NavigationPick::PrintSize);
        }
    });
}

/// What the status bar's Rotation menu reads. The bar replays it while these hold still and nothing reaches it
/// (`MemoView`), as most frames only move the readouts, and a pan or a zoom leaves it alone.
#[derive(MemoProps)]
struct Rotation<'a> {
    /// Whether the active document has a view to turn.
    has_view: bool,
    /// The Rotate View preset the view is turned to, else `usize::MAX`.
    turned: usize,
    /// The view's angle in whole degrees, shown when it is between the presets.
    degrees: f64,
    #[memo_props(hash = "an interface language: an index into the languages offered")]
    lang: crate::i18n::Lang,
    /// What the menu chose in the pass.
    picked: Outbox<'a, NavigationPick>,
}

/// What the status bar's artboard navigator reads. The bar replays it while these hold still and nothing reaches it
/// (`MemoView`), as most frames only move the readouts, and a pan or a zoom leaves it alone.
#[derive(MemoProps)]
struct ArtboardNavigator<'a> {
    /// The artboard the navigator shows.
    cur: usize,
    /// The names of the active document's artboards, in order, which the navigator lists. Edits that leave them
    /// alone, such as the frames of a drag, replay the controls.
    #[memo_props(covered_by = "names_version", reason = "the artboard names and their order are sampled for this version")]
    artboards: &'a [vectorcraft_doc::Artboard],
    names_version: u64,
    #[memo_props(hash = "an interface language: an index into the languages offered")]
    lang: crate::i18n::Lang,
    /// What the controls chose in the pass.
    picked: Outbox<'a, NavigationPick>,
}

/// A choice made in the status bar's zoom and navigation controls ([`ZoomControls`], [`Rotation`] and
/// [`ArtboardNavigator`]), here and in the Document Bar.
pub(super) enum NavigationPick {
    /// The view's zoom percentage the Zoom field committed (`view.setZoom`).
    Zoom(f64),
    /// The message of a zoom the Zoom field could not read.
    InvalidZoom(String),
    /// The entry chosen in the Zoom Presets menu.
    Preset(ZoomPreset),
    /// Print Size at 100%, the check row under the entries of the Zoom Presets menu (`view.printSize`).
    PrintSize,
    /// The Rotate View preset chosen (an index into [`ROTATE_VIEW_ANGLES`]).
    Rotate(usize),
    /// The `index` of `view.goToArtboard`: an artboard's index, or first, previous, next or last.
    Artboard(serde_json::Value),
}

/// The Rotation menu of the status bar, from [`Rotation`].
fn show_rotation(p: &mut Rotation<'_>, ui: &mut Ui) {
    #[cfg(test)]
    tests::NAVIGATION_RUNS.with(|n| n.set(n.get() + 1));
    let angles: Vec<Entry<usize>> = ROTATE_VIEW_ANGLES.iter().enumerate().map(|(i, (label, _))| Entry::new(i, *label)).collect();
    let (turned, angle, has_view) = (p.turned, format!("{}°", p.degrees), p.has_view);
    let mut rotate_to = None;
    Field::new(tl!("Rotation")).side(SideLabel::new().kind(LabelKind::Hidden)).show(ui, |ui, _| {
        // Entries are keyed by index: an angle is not a hashable value.
        rotate_to = Select::new(tl!("Rotation"), Bind::given(turned), &angles)
            .placeholder(angle.clone())
            .look(SelectLook::Filled)
            .enabled(has_view)
            .show(ui)
            .events
            .committed()
            .copied();
    });
    if let Some(i) = rotate_to {
        p.picked.send(NavigationPick::Rotate(i));
    }
}

/// The artboard navigator of the status bar, from [`ArtboardNavigator`].
fn show_artboards(p: &mut ArtboardNavigator<'_>, ui: &mut Ui) {
    #[cfg(test)]
    tests::NAVIGATION_RUNS.with(|n| n.set(n.get() + 1));
    let (cur, nab) = (p.cur, p.artboards.len());
    for (icon, to, tip, enabled) in
        [("chevrons_left", "first", tl!("First Artboard"), cur > 0), ("chevron_left", "previous", tl!("Previous Artboard"), cur > 0)]
    {
        if IconButton::new(IconId::new(icon)).label(tip).enabled(enabled).show(ui).clicked() {
            p.picked.send(NavigationPick::Artboard(json!(to)));
        }
    }
    let boards: Vec<Entry<usize>> = p.artboards.iter().enumerate().map(|(i, board)| Entry::new(i, format!("{}  {}", i + 1, board.name))).collect();
    let mut go = None;
    Field::new(tl!("Artboard")).side(SideLabel::new().kind(LabelKind::Hidden)).show(ui, |ui, _| {
        // With no document the navigator shows a dash, as the info readout does.
        go = Select::new(tl!("Artboard"), Bind::given(cur), &boards)
            .placeholder("\u{2013}")
            .look(SelectLook::Filled)
            .enabled(nab > 0)
            .show(ui)
            .events
            .committed()
            .copied();
    });
    if let Some(i) = go {
        p.picked.send(NavigationPick::Artboard(json!(i)));
    }
    for (icon, to, tip, enabled) in
        [("chevron_right", "next", tl!("Next Artboard"), cur + 1 < nab), ("chevrons_right", "last", tl!("Last Artboard"), cur + 1 < nab)]
    {
        if IconButton::new(IconId::new(icon)).label(tip).enabled(enabled).show(ui).clicked() {
            p.picked.send(NavigationPick::Artboard(json!(to)));
        }
    }
}

/// What the status bar's pointer position readout shows. The bar replays it while these hold still and nothing
/// reaches it (`MemoView`): only frames where the pointer moves over the canvas run it.
#[derive(MemoProps)]
struct PointerReadout<'a> {
    /// The X and Y readouts, each empty while the pointer is off the canvas.
    texts: &'a [String; 2],
    /// The General unit's suffix, which sizes each readout's room.
    suffix: &'a str,
    format_version: u64,
    #[memo_props(covered_by = "format_version", reason = "the generation identifies the immutable regional number formatter")]
    format: &'a craft::i18n::Format,
}

/// The formatted numeric sample that reserves space for each pointer coordinate.
pub(super) fn pointer_sample(format: &craft::i18n::Format) -> String {
    format.number_ungrouped(-8888.88, 2)
}

/// The pointer position readout of the status bar, from [`PointerReadout`].
fn show_pointer(p: &mut PointerReadout<'_>, ui: &mut Ui) {
    #[cfg(test)]
    tests::POINTER_RUNS.with(|n| n.set(n.get() + 1));
    let sample = pointer_sample(p.format);
    for (axis, text) in ["X", "Y"].into_iter().zip(p.texts) {
        Text::new(text.clone()).role(TypeRole::Mono).shade(Shade::Muted).sample(format!("{axis}: {sample} {}", p.suffix)).show(ui);
    }
}

/// What the status bar's timings show: the render and UI times and the frame rate, as written. The bar replays them
/// while the written values hold still and nothing reaches them (`MemoView`).
#[derive(MemoProps)]
struct Timings<'a> {
    /// The render time, UI frame time and frame rate readouts.
    times: &'a [String; 3],
    /// The name the render readout starts with, which sizes its room.
    render_name: &'a str,
    /// The name the UI readout starts with, which sizes its room.
    ui_name: &'a str,
    format_version: u64,
    #[memo_props(covered_by = "format_version", reason = "the generation identifies the immutable regional number formatter")]
    format: &'a craft::i18n::Format,
}

/// The timings of the status bar, from [`Timings`].
fn show_timings(p: &mut Timings<'_>, ui: &mut Ui) {
    #[cfg(test)]
    tests::TIMING_RUNS.with(|n| n.set(n.get() + 1));
    let [render, frame, fps] = p.times;
    let readout = |text: &str, sample: String| Text::new(text.to_owned()).shade(Shade::Faint).sample(sample);
    let format = p.format;
    let sample = format.number_ungrouped(8888.8, 1);
    readout(render, format!("{} {sample} ms", p.render_name)).show(ui);
    readout(frame, format!("{} {sample} ms", p.ui_name)).show(ui);
    readout(fps, format!("{} fps", format.number_ungrouped(8888.0, 0))).show(ui);
}

/// What the status bar's snapping toggles and its Smart Guides and Snapping menus read. The bar replays each while these
/// hold still and nothing reaches it (`MemoView`).
#[derive(MemoProps)]
struct Snapping<'a> {
    /// The checks of the snapping commands and preferences.
    checks: super::control_bar::SnapChecks,
    #[memo_props(hash = "an interface language: an index into the languages offered")]
    lang: crate::i18n::Lang,
    /// The command and params of the toggle or menu row chosen in the pass.
    picked: Outbox<'a, (&'static str, serde_json::Value)>,
}

/// The Smart Guides, Snap to Point and Snap to Grid toggles of the status bar, from [`Snapping`].
fn show_snap_toggles(p: &mut Snapping<'_>, ui: &mut Ui) {
    #[cfg(test)]
    tests::SNAPPING_RUNS.with(|n| n.set(n.get() + 1));
    for (icon, label, command, on) in [
        ("sparkles", tl!("Smart Guides"), "view.smartGuides", p.checks.smart_guides),
        ("dc-reference-point", tl!("Snap to Point"), "view.snapToPoint", p.checks.snap_to_point),
        ("grid-3x3", tl!("Snap to Grid"), "view.snapToGrid", p.checks.snap_to_grid),
    ] {
        if IconButton::new(IconId::new(icon)).label(label).selected(on).show(ui).clicked() {
            p.picked.send((command, json!({})));
        }
    }
}

/// The Smart Guides menu of the status bar and the button that opens it, from [`Snapping`].
fn show_smart_guides_menu(p: &mut Snapping<'_>, ui: &mut Ui) {
    show_menu(SnapMenu::SmartGuides, p, ui);
}

/// The Snapping menu of the status bar and the button that opens it, from [`Snapping`].
fn show_snapping_menu(p: &mut Snapping<'_>, ui: &mut Ui) {
    show_menu(SnapMenu::Snapping, p, ui);
}

/// One of the status bar's two menus, from [`Snapping`].
fn show_menu(menu: SnapMenu, p: &mut Snapping<'_>, ui: &mut Ui) {
    #[cfg(test)]
    tests::SNAPPING_RUNS.with(|n| n.set(n.get() + 1));
    if let Some(ran) = menu.show(p.checks, ui) {
        p.picked.send(ran);
    }
}

#[cfg(any(test, feature = "testing"))]
pub(crate) fn test_readout_region(app: &mut VectorcraftApp, tag: &str) {
    use craft::host::{AppInfo, Host};
    use craft::i18n::I18n;
    use std::sync::Arc;
    let (i18n, problems) = I18n::from_owned([], &[]);
    assert!(problems.is_empty(), "{problems:?}");
    i18n.set_format(craft::i18n::Format::from_tag(tag));
    app.host = Arc::new(Host::builder(AppInfo { id: "test", name: "Test", version: "0" }).i18n(Arc::new(i18n)).lang(craft::i18n::Lang::EN).build());
}

/// What the bar shows as work in progress: the running script, then background jobs, the saves and exports queued
/// behind them, opens, drawings being converted and places. The first names the progress; the rest are counted.
fn busy_labels(app: &VectorcraftApp) -> Vec<&str> {
    app.session
        .script_running()
        .then_some("Running a script")
        .into_iter()
        .chain(app.background.jobs.iter().filter(|j| !j.label.is_empty() && !j.cancelled()).map(|j| j.label.as_str()))
        .chain(app.background.queued_labels())
        .chain(app.opening.pending.iter().map(|p| p.label.as_str()))
        .chain(app.opening.converting.iter().map(|c| c.label.as_str()))
        .chain(app.placing.busy().map(|p| p.busy_label()))
        .collect()
}

/// Is the status message still the one from before the work ([`crate::state::UiState::status_before_work`])?
fn same_status(ui: &crate::state::UiState) -> bool {
    ui.status_before_work.as_ref().is_some_and(|(before, sets)| *before == ui.status && *sets == ui.status_sets)
}

/// Keeps the status message of a frame with no work in progress, so that [`message_shows`] can tell a message set
/// while work runs from it. The window calls it in each frame, also while the status bar is hidden.
pub(crate) fn note_status_before_work(app: &mut VectorcraftApp) {
    if busy_labels(app).is_empty() && !same_status(&app.ui) {
        app.ui.status_before_work = Some((app.ui.status.clone(), app.ui.status_sets));
    }
}

/// Does the bar show the status message while the work of `busy` ([`busy_labels`]) runs? Without work it always does.
/// With work, only a message set since the last frame without work, as a refused command's, and not the line of one of
/// the jobs ("Saving Poster.vectorcraft…"), which the progress shows or counts. A result that came in the same frame as
/// the work began has not been shown yet, so it shows.
fn message_shows(ui: &crate::state::UiState, busy: &[&str]) -> bool {
    let new = !same_status(ui);
    let job_line = ui.status.strip_suffix('\u{2026}').is_some_and(|line| busy.contains(&line));
    busy.is_empty() || (new && !job_line)
}

/// What the status bar draws as its message ([`bar_message`]).
#[derive(PartialEq)]
struct BarMessage {
    text: String,
    /// What the hover lists instead of the whole text ([`status_hover`]).
    hover: Option<String>,
    /// Whether the crash log notice comes first and no progress shares the bar. Progress can leave the message little
    /// room, so the notice counts as drawn once the work has ended.
    crash_notice: bool,
}

/// The text and hover that follow the progress, or just the start's notices when progress hides the status text.
fn bar_message(app: &VectorcraftApp, busy: &[&str]) -> Option<BarMessage> {
    use crate::troubleshooting::EARLIER_SESSION_ERROR;

    if message_shows(&app.ui, busy) {
        let notices = crate::start_notices::before_message(&app.ui);
        return Some(BarMessage {
            text: status_message(app),
            hover: status_hover(app),
            crash_notice: busy.is_empty() && app.ui.status_starts_with(notices, EARLIER_SESSION_ERROR),
        });
    }
    let notices = crate::start_notices::beside_progress(&app.ui);
    (!notices.is_empty()).then(|| BarMessage { text: crate::i18n::msg_list(notices), hover: None, crash_notice: false })
}

/// Draws the message ([`bar_message`]), when there is one, and returns the space it takes.
fn show_bar_message(app: &VectorcraftApp, busy: &[&str], ui: &mut Ui) -> egui::Rect {
    let Some(message) = bar_message(app, busy) else { return egui::Rect::NOTHING };
    let mut widget = StatusMessage::new(message.text);
    if let Some(hover) = message.hover {
        widget = widget.tooltip(hover);
    }
    let Some(response) = widget.show(ui) else { return egui::Rect::NOTHING };
    // The desktop app marks the crash log entries reported once this notice is drawn.
    if message.crash_notice && !ui.is_sizing_pass() {
        let notice = crate::troubleshooting::earlier_session_error_drawn();
        ui.ctx().data_mut(|data| data.insert_temp(notice, true));
    }
    response.rect
}

/// An entry of the Zoom Presets menu beside the status bar's zoom field.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ZoomPreset {
    /// A zoom stop, in the percent `view.setZoom` takes.
    Percent(f64),
    /// Fit on Screen (`view.fitArtboard`).
    FitOnScreen,
    /// Fit All (`view.fitAll`).
    FitAll,
}

/// The Zoom Presets menu: the zoom stops from the highest, the one at the `shown` percent checked, then Fit on Screen
/// and Fit All. A stop whose zoom falls outside the zoom range of the view's `canvas` ([`CanvasKind::zoom_range_for`]) at
/// the `print` setting is left out, since `view.setZoom` would set the nearest end of the range instead.
fn zoom_presets(shown: Option<f64>, print: Option<f64>, canvas: CanvasKind, large: bool) -> Vec<Entry<ZoomPreset>> {
    let (min, max) = canvas.zoom_range_for(large);
    let reachable = |pct: &f64| {
        let zoom = crate::state::zoom_from_display_percent(*pct, print);
        zoom >= min * (1.0 - 1e-9) && zoom <= max * (1.0 + 1e-9)
    };
    let stops = crate::state::zoom_stop_percents_for(canvas, large);
    let mut entries: Vec<Entry<ZoomPreset>> = stops
        .rev()
        .filter(reachable)
        .map(|pct| {
            let label = crate::state::zoom_label(crate::state::zoom_from_display_percent(pct, print), print);
            // Within 0.01 percentage points, or 1% of a stop below 1% (an infinite canvas's stops are that close).
            let near = |s: f64| (s - pct).abs() < 0.01_f64.min(pct * 0.01);
            Entry::new(ZoomPreset::Percent(pct), label).checked(shown.is_some_and(near))
        })
        .collect();
    entries.push(Entry::separator());
    entries.push(Entry::new(ZoomPreset::FitOnScreen, tl!("Fit on Screen")));
    entries.push(Entry::new(ZoomPreset::FitAll, tl!("Fit All")));
    entries
}

/// What the status bar's info field shows, chosen from the Show menu that a click on the field
/// opens (`view.statusBarShow`). Kept with the UI state ([`crate::UiState::status_bar_show`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StatusBarShow {
    /// The name of the artboard the navigator shows.
    ArtboardName,
    /// The name of the tool in use.
    #[default]
    CurrentTool,
    /// The date and time.
    DateTime,
    /// How many steps the active document can undo and redo.
    Undos,
    /// The profile the active document's colors use.
    ColorProfile,
    /// How many objects are selected.
    SelectedObjects,
    /// The selected paths' total length and area.
    SelectionPathMetrics,
}

impl StatusBarShow {
    /// Every choice, in the Show menu's order.
    pub const ALL: [StatusBarShow; 7] = [
        StatusBarShow::ArtboardName,
        StatusBarShow::CurrentTool,
        StatusBarShow::DateTime,
        StatusBarShow::Undos,
        StatusBarShow::ColorProfile,
        StatusBarShow::SelectedObjects,
        StatusBarShow::SelectionPathMetrics,
    ];

    /// The `show` param of `view.statusBarShow`.
    pub fn param(self) -> &'static str {
        match self {
            StatusBarShow::ArtboardName => "artboardName",
            StatusBarShow::CurrentTool => "currentTool",
            StatusBarShow::DateTime => "dateTime",
            StatusBarShow::Undos => "undos",
            StatusBarShow::ColorProfile => "colorProfile",
            StatusBarShow::SelectedObjects => "selectedObjects",
            StatusBarShow::SelectionPathMetrics => "selectionPathMetrics",
        }
    }

    /// The choice whose param is `param`.
    pub fn from_param(param: &str) -> Option<StatusBarShow> {
        StatusBarShow::ALL.into_iter().find(|s| s.param() == param)
    }

    /// The Show menu's label, in the interface language.
    pub fn label(self) -> &'static str {
        match self {
            StatusBarShow::ArtboardName => tl!("Artboard Name"),
            StatusBarShow::CurrentTool => tl!("Current Tool"),
            StatusBarShow::DateTime => tl!("Date and Time"),
            StatusBarShow::Undos => tl!("Number of Undos"),
            StatusBarShow::ColorProfile => tl!("Document Color Profile"),
            StatusBarShow::SelectedObjects => tl!("Selected Objects"),
            StatusBarShow::SelectionPathMetrics => tl!("Selection Path Length and Area"),
        }
    }
}

/// Serde reader for the saved choice ([`crate::UiState::status_bar_show`]): a value this version
/// does not know reads as Current Tool.
pub fn deserialize_status_bar_show<'de, D: serde::Deserializer<'de>>(d: D) -> Result<StatusBarShow, D::Error> {
    let v = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
    Ok(v.as_str().and_then(StatusBarShow::from_param).unwrap_or_default())
}

/// `view.statusBarShow {show}`: the info field shows that readout from now on → the choice.
pub fn set_status_bar_show(app: &mut VectorcraftApp, p: &serde_json::Value) -> Result<serde_json::Value, String> {
    let key = "show";
    let Some(show) = p.get(key).and_then(serde_json::Value::as_str).and_then(StatusBarShow::from_param) else {
        let all: Vec<&str> = StatusBarShow::ALL.iter().map(|s| s.param()).collect();
        return Err(format!("`{key}` must be one of {}", all.join(", ")));
    };
    app.ui.status_bar_show = show;
    Ok(json!(show.param()))
}

/// The info field's text for the choice in the Show menu, and for Date and Time the seconds until
/// the minute it shows ends (when the bar draws again). Current Tool names the selection tool Cmd
/// lends while it is held (`held`).
pub(super) fn info_text(app: &VectorcraftApp, held: &vectorcraft_tools::Mods) -> (String, Option<u64>) {
    let st = app.session.active();
    match app.ui.status_bar_show {
        StatusBarShow::CurrentTool => {
            let tool = vectorcraft_tools::tool_info(app.session.shown_tool_id(held))
                .map(|t| crate::i18n::status_tool_name(crate::i18n::current(), t).into_owned())
                .unwrap_or_default();
            (tool, None)
        }
        StatusBarShow::ArtboardName => {
            let name = st.and_then(|d| {
                let n = d.doc.artboards.len();
                d.doc.artboards.get(crate::panels::artboards::selected(app, n)).map(|a| a.name.clone())
            });
            (name.unwrap_or_default(), None)
        }
        StatusBarShow::DateTime => {
            let dates = app.host.i18n().map_or_else(|| crate::i18n::shared().dates(), craft::i18n::I18n::dates);
            let (text, next) = date_time_now(&dates);
            (text, Some(next))
        }
        StatusBarShow::Undos => {
            let (undos, redos) = (crate::i18n::colon(tl!("Undos")), crate::i18n::colon(tl!("Redos")));
            let format = readout_format(app);
            let text = st
                .map(|d| format!("{undos} {}  {redos} {}", format.integer(d.history.undo.len() as u64), format.integer(d.history.redo.len() as u64)));
            (text.unwrap_or_default(), None)
        }
        StatusBarShow::ColorProfile => (st.map(|d| color_profile_name(&d.doc)).unwrap_or_default(), None),
        StatusBarShow::SelectedObjects => (st.map(|d| crate::panels::properties::object_count(d.selection.len())).unwrap_or_default(), None),
        StatusBarShow::SelectionPathMetrics => {
            (app.session.selection_path_metrics().map(|metrics| path_metrics_text(app, metrics)).unwrap_or_default(), None)
        }
    }
}

/// The selected paths' total length and area in the document's units. The area is a dash when the paths enclose none, and
/// says when some or all of it could not be measured.
fn path_metrics_text(app: &VectorcraftApp, metrics: vectorcraft_engine::cmd::PathMetrics) -> String {
    if metrics.paths == 0 {
        return tl!("No selected paths").to_owned();
    }
    let (unit, format) = (app.session.general_unit(), readout_format(app));
    let length = local_number(&format, &unit.format(metrics.length));
    let measured = (metrics.area > 0.0).then(|| local_number(&format, &unit.format_area(metrics.area)));
    let area = match (measured, metrics.unmeasured) {
        (Some(area), 0) => area,
        (Some(area), _) => crate::i18n::fmt(tl!("{area} (incomplete)"), &[("area", &area)]),
        (None, 0) => "\u{2013}".to_owned(),
        (None, _) => tl!("not measured").to_owned(),
    };
    let (length_label, area_label) = (crate::i18n::colon(tl!("Path Length")), crate::i18n::colon(tl!("Path Area")));
    format!("{length_label} {length}  {area_label} {area}")
}

/// A number with its unit (`12.5 mm²`), as the units write it, with the number in `format`'s digits and separators and the
/// same decimals.
fn local_number(format: &craft::i18n::Format, shown: &str) -> String {
    let Some((number, unit)) = shown.split_once(' ') else { return shown.to_owned() };
    let Ok(value) = number.parse::<f64>() else { return shown.to_owned() };
    let decimals = number.split_once('.').map_or(0, |(_, digits)| digits.len());
    format!("{} {unit}", format.number_ungrouped(value, decimals))
}

/// The profile `doc`'s colors use for its color mode, as the context it draws through has it
/// ([`vectorcraft_engine::cmd::colormgmt::doc_cms`]): the one assigned (Edit › Assign Profile), else
/// the working space of that mode (Edit › Color Settings), also when the assigned one is not
/// available.
pub(super) fn color_profile_name(doc: &vectorcraft_doc::Document) -> String {
    let cms = vectorcraft_engine::cmd::colormgmt::doc_cms(doc);
    let settings = cms.settings();
    let name = match doc.color_mode {
        vectorcraft_doc::ColorMode::Rgb => &settings.rgb,
        vectorcraft_doc::ColorMode::Cmyk => &settings.cmyk,
    };
    vectorcraft_color::cms::canonical_name(name).to_string()
}

/// The info field's date and time, in the host's formatting region and to the minute.
pub(super) fn date_time_label(dates: &DateFormat, at: DateTime) -> String {
    dates.format(at, DateStyle::DATE_TIME)
}

/// The local date and time ([`date_time_label`]) and the seconds until the minute ends.
#[cfg(not(target_arch = "wasm32"))]
fn date_time_now(dates: &DateFormat) -> (String, u64) {
    let now = DateTime::from_system(std::time::SystemTime::now(), TimeZone::Local);
    (date_time_label(dates, now), 60 - u64::from(now.second))
}

/// The web build reads no time zone, so it shows the date and time in UTC.
#[cfg(target_arch = "wasm32")]
fn date_time_now(dates: &DateFormat) -> (String, u64) {
    let secs = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let now = DateTime::from_unix(i64::try_from(secs).unwrap_or(i64::MAX), TimeZone::Utc);
    (format!("{} UTC", date_time_label(dates, now)), 60 - u64::from(now.second))
}

/// The status message in the interface language. While it is the error of the last script run
/// and that error's message is text the script supplied, or a plug-in run's notice
/// ([`crate::state::UiState::status_kept`]), that text is shown as it is and only the words around
/// it are translated. The start's notices ([`crate::start_notices::before_message`]) go before it,
/// each translated by itself.
pub(crate) fn status_message(app: &VectorcraftApp) -> String {
    let notices = crate::start_notices::before_message(&app.ui);
    match (notices.is_empty(), app.ui.status.is_empty()) {
        (true, _) => own_message(app),
        (false, true) => crate::i18n::msg_list(notices),
        (false, false) => format!("{}; {}", crate::i18n::msg_list(notices), own_message(app)),
    }
}

/// [`status_message`] without the start's notices before it.
fn own_message(app: &VectorcraftApp) -> String {
    let status = app.ui.status.as_str();
    if let Some(shown) = reveal_status(&app.ui, status) {
        return shown;
    }
    if let Some((original, warnings)) = &app.ui.status_command_warnings
        && original == status
    {
        return crate::i18n::msg_list(warnings);
    }
    if let Some((original, parts)) = &app.ui.status_sentences
        && original == status
    {
        return crate::i18n::msg_sentences(parts);
    }
    if let Some((original, parts)) = &app.ui.status_print_parts
        && original == status
    {
        return crate::i18n::msg_print_parts(parts);
    }
    if let Some((original, error)) = &app.ui.status_font_error
        && original == status
    {
        return crate::i18n::msg_font_error(error);
    }
    if let Some((original, notice)) = &app.ui.status_plugin_event
        && original == status
    {
        use vectorcraft_engine::plugin_events::Failure;
        let text = match &notice.failure {
            Some(Failure::Handler { error }) => crate::i18n::fmt(&crate::i18n::msg(Failure::HANDLER), &[("event", notice.event), ("error", error)]),
            Some(Failure::EventsOff { count }) => {
                let template = if *count == 1 { Failure::EVENTS_OFF_ONE } else { Failure::EVENTS_OFF_OTHER };
                crate::i18n::fmt(&crate::i18n::msg(template), &[("n", &count.to_string())])
            }
            None => notice.text.clone(),
        };
        return format!("{}: {text}", notice.name);
    }
    if !app.ui.status_startup_note_text.is_empty()
        && let Some((original, notes)) = &app.ui.status_notes
        && original == status
        && let Some(index) = notes.iter().position(|note| note == status)
        && let Some(Some(note)) = app.ui.status_startup_note_text.get(index)
    {
        return note.localized(crate::i18n::current(), status);
    }
    let is = |before: &str, kept: &str, after: &str| status.strip_prefix(before).and_then(|rest| rest.strip_suffix(after)) == Some(kept);
    let script_name = app.session.script_report().and_then(|report| report["name"].as_str()).unwrap_or_default();
    if let Some((before, kept, after)) = app.session.script_authored_failure()
        && is(&before, kept, &after)
    {
        return crate::i18n::msg_keeping_script_name(script_name, &before, kept, &after);
    }
    if let Some((before, kept, after)) = &app.ui.status_kept
        && is(before, kept, after)
    {
        return crate::i18n::msg_keeping(before, kept, after);
    }
    let fallback = vectorcraft_engine::LOBE_FALLBACK_WARNING;
    if let Some(warning) = status.strip_suffix(fallback).and_then(|base| base.strip_suffix("; ")) {
        return format!("{}; {}", crate::i18n::msg(warning), crate::i18n::msg(fallback));
    }
    crate::i18n::msg(status)
}

fn reveal_status(ui: &crate::state::UiState, status: &str) -> Option<String> {
    let (base, error) = ui.status_reveal_error.as_ref()?;
    let tail = status.strip_prefix(base)?.strip_prefix(" (")?.strip_suffix(')')?;
    (tail == error.as_str()).then(|| crate::i18n::msg_with_reveal_error(base, error))
}

/// Most notes the status message's hover and access information list.
const MAX_LISTED_NOTES: usize = 30;

/// The notes behind the status message (an open's, a save's or an export's,
/// [`crate::state::UiState::status_notes`]) when there are several and the status bar still shows
/// the message they came with, else none.
fn status_notes(ui: &crate::state::UiState) -> &[String] {
    let notes = ui.status_notes.as_ref().filter(|(status, notes)| *status == ui.status && notes.len() > 1);
    notes.map(|(_, notes)| notes.as_slice()).unwrap_or_default()
}

/// What the status message's hover lists when it has several notes ([`status_notes`]), else none: the hover then shows
/// the whole message. The list takes the place of that line, so the start's notices and a message that is not one of
/// its notes come first. The notices take at most half of the lines.
pub(crate) fn status_hover(app: &VectorcraftApp) -> Option<String> {
    let notes = status_notes(&app.ui);
    if notes.is_empty() {
        return None;
    }
    let notices = crate::start_notices::before_message(&app.ui);
    if notices.is_empty() {
        return Some(listed_notes(&app.ui, notes, MAX_LISTED_NOTES));
    }
    let lang = crate::i18n::current();
    let shown = notices.len().min(MAX_LISTED_NOTES / 2);
    let mut lines: Vec<String> = notices.iter().take(shown).map(|notice| format!("• {}", crate::i18n::note(lang, notice))).collect();
    if notices.len() > shown {
        lines.push(format!("… (+{})", notices.len() - shown));
    }
    if !notes.contains(&app.ui.status) {
        lines.push(format!("• {}", own_message(app)));
    }
    lines.push(listed_notes(&app.ui, notes, MAX_LISTED_NOTES - shown));
    Some(lines.join("\n"))
}

/// `notes` in the interface language, one to a line, with a count of any omitted notes.
/// When the limit would hide skipped black-point compensation, list that warning first.
pub(super) fn listed_notes(ui: &crate::state::UiState, notes: &[String], most: usize) -> String {
    use vectorcraft_engine::cmd::colormgmt::CMYK_BPC_WARNING;

    let lang = crate::i18n::current();
    let most = most.min(MAX_LISTED_NOTES);
    let priority = if most > 0 && notes.len() > most {
        notes.iter().enumerate().find(|(_, note)| note.as_str() == CMYK_BPC_WARNING).filter(|(index, _)| *index >= most)
    } else {
        None
    };
    let ordinary = notes.iter().take(most - usize::from(priority.is_some())).enumerate();
    let mut lines: Vec<String> = priority
        .into_iter()
        .chain(ordinary)
        .map(|(index, note)| {
            let shown = reveal_status(ui, note).unwrap_or_else(|| match ui.status_startup_note_text.get(index).and_then(Option::as_ref) {
                Some(text) => text.localized(lang, note),
                None => crate::i18n::note(lang, note),
            });
            format!("• {shown}")
        })
        .collect();
    if notes.len() > most {
        lines.push(format!("… (+{})", notes.len() - most));
    }
    lines.join("\n")
}

/// The hint of the Zoom tool with Performance › Animated Zoom on.
pub(super) const ANIMATED_ZOOM_HINT: &str = "zoom.animated";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::panel_harness::Panel;
    use craft::ui::canvas::ViewCommands;
    use craft::ui::contract::Role;

    #[test]
    fn canceling_artboard_choices_keeps_the_active_artboard_and_view() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        app.run("artboard.new", json!({"x": 400, "y": 50, "width": 100, "height": 80, "name": "Back"})).unwrap();
        app.run("view.goToArtboard", json!({"index": 0})).unwrap();
        app.view_mut().unwrap().rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0));
        let original = {
            let view = app.view().unwrap();
            (view.artboard, view.center, view.zoom, view.rotation)
        };
        let document = app.session.active().unwrap().doc.clone();
        let undo = app.session.active().unwrap().history.undo.len();
        let mut panel = Panel::new(app, status_bar);
        panel.room(egui::vec2(1200.0, 300.0));
        panel.click_role("Artboard", Role::COMBO_BOX);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        assert_eq!(panel.app().view().unwrap().artboard, 0, "highlighting another board does not navigate");
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        {
            let app = panel.app();
            let view = app.view().unwrap();
            assert_eq!((view.artboard, view.center, view.zoom, view.rotation), original);
            assert_eq!(app.session.active().unwrap().doc, document);
            assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        }
        panel.click_role("Artboard", Role::COMBO_BOX);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(panel.app().view().unwrap().artboard, 1, "an accepted choice navigates to the board");
        assert_eq!(panel.app().session.active().unwrap().history.undo.len(), undo);
    }

    #[test]
    fn canceling_rotation_choices_keeps_an_unlisted_view_angle() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        app.view_mut().unwrap().rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0));
        app.run("view.rotate", json!({"angle": 17})).unwrap();
        let original = {
            let view = app.view().unwrap();
            (view.rotation, view.center, view.zoom)
        };
        let document = app.session.active().unwrap().doc.clone();
        let undo = app.session.active().unwrap().history.undo.len();
        let mut panel = Panel::new(app, status_bar);
        panel.room(egui::vec2(1200.0, 300.0));
        panel.click_role("Rotation", Role::COMBO_BOX);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        assert_eq!(panel.app().view().unwrap().rotation, 17.0, "highlighting a preset does not rotate the canvas");
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        {
            let app = panel.app();
            let view = app.view().unwrap();
            assert_eq!((view.rotation, view.center, view.zoom), original, "Escape keeps the arbitrary opening view");
            assert_eq!(app.session.active().unwrap().doc, document);
            assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        }
        panel.click_role("Rotation", Role::COMBO_BOX);
        panel.click("30°");
        {
            let app = panel.app();
            let view = app.view().unwrap();
            assert_eq!(view.rotation, 30.0, "a deliberate choice rotates the view");
            assert_eq!((view.center, view.zoom), (original.1, original.2));
            assert_eq!(app.session.active().unwrap().doc, document);
            assert_eq!(app.session.active().unwrap().history.undo.len(), undo);
        }
    }

    #[test]
    fn drawing_the_crash_log_notice_marks_it_drawn() {
        let drawn = |panel: &Panel| panel.ctx().data_mut(|d| d.remove_temp::<bool>(crate::troubleshooting::earlier_session_error_drawn()));
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.status("Something else");
        let mut panel = Panel::new(app, status_bar);
        panel.room(egui::vec2(1200.0, 300.0));
        panel.frame();
        assert_eq!(drawn(&panel), None, "another message is not the notice");
        crate::troubleshooting::earlier_session_error(&mut panel.app());
        panel.frame();
        assert_eq!(drawn(&panel), Some(true));
        // A notice before the message of a file the start opened also counts.
        crate::start_notices::keep(&mut panel.app());
        panel.app().status("Something else");
        crate::start_notices::files_asked(&mut panel.app());
        crate::start_notices::poll(&mut panel.app());
        assert_eq!(status_message(&panel.app()), format!("{}; Something else", crate::troubleshooting::EARLIER_SESSION_ERROR));
        panel.frame();
        assert_eq!(drawn(&panel), Some(true));
        crate::troubleshooting::earlier_session_error(&mut panel.app());
        panel.app().status_first("Another notice");
        panel.frame();
        assert_eq!(drawn(&panel), None);
    }

    /// Sentences added to the warnings that the bar shows keep each of them apart, so each one is translated, also after
    /// a notice goes before them. The next message takes their place.
    #[test]
    fn each_sentence_of_a_message_is_translated() {
        let ru = crate::i18n::tests::lang("ru");
        let texts = ["No unused symbols", "Copied finding", "The Action Studio entry is no longer available"];
        let russian = texts.map(|text| crate::i18n::tr(ru, text));
        for (english, shown) in texts.iter().zip(russian) {
            assert_ne!(*english, shown);
        }
        let shown = |app: &VectorcraftApp| crate::i18n::in_language(ru, || status_message(app));
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.status_with_command_warnings(&texts[..2]);
        let mut parts = app.status_parts();
        parts.push(texts[2].to_owned());
        app.status_with_sentences(parts);
        assert_eq!(app.ui.status, texts.join(". "));
        assert_eq!(shown(&app), russian.join(". "));
        app.status_first(texts[0]);
        assert_eq!(app.ui.status, [texts[0], texts[0], texts[1], texts[2]].join("; "));
        assert_eq!(shown(&app), [russian[0], russian[0], russian[1], russian[2]].join("; "));
        app.status(texts[1]);
        assert_eq!(shown(&app), russian[1]);
    }

    /// Draws each set of notices once beside progress, including when a script leaves the status text alone.
    #[test]
    fn the_start_notices_are_drawn_after_progress() {
        use crate::troubleshooting::{EARLIER_SESSION_ERROR, earlier_session_error_drawn};

        crate::opening::tests::with_threads(|| {
            for (opens_file, first, last) in [
                (true, "Startup notice", EARLIER_SESSION_ERROR),
                (true, EARLIER_SESSION_ERROR, "Startup notice"),
                (false, EARLIER_SESSION_ERROR, "Startup notice"),
            ] {
                let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
                let bytes = vectorcraft_format::save(&vectorcraft_doc::Document::new(120.0, 80.0), false);
                app.services.read = Some(Box::new(move |_: &str| Ok(bytes.clone())));
                app.status(last);
                app.status_first(first);
                let notices = crate::i18n::msg_list(&app.status_parts());
                crate::start_notices::keep(&mut app);
                let mut panel = Panel::new(app, shell_status_bar);
                panel.room(egui::vec2(1600.0, 300.0));
                panel.frame();
                let drawn = |panel: &Panel| panel.ctx().data_mut(|d| d.remove_temp::<bool>(earlier_session_error_drawn()));
                let expected_drawn = (first == EARLIER_SESSION_ERROR).then_some(true);
                assert_eq!(drawn(&panel), expected_drawn);
                assert!(same_status(&panel.app().ui));

                let progress = if opens_file {
                    crate::io::open_reporting(&mut panel.app(), "/art/first.vectorcraft").unwrap();
                    "Opening first.vectorcraft…"
                } else {
                    panel.app().session.script_frames = true;
                    panel.app().run("script.run", json!({"source": "1", "name": "startup.js"})).unwrap();
                    assert!(same_status(&panel.app().ui));
                    "Running a script…"
                };
                crate::start_notices::files_asked(&mut panel.app());
                panel.frame();

                let work = panel.painted(progress);
                let shown = panel.painted(&notices);
                assert_eq!(work.len(), 1, "{:?}", panel.texts());
                assert_eq!(shown.len(), 1, "{:?}", panel.texts());
                assert!(work[0].right() <= shown[0].left());
                assert_eq!(drawn(&panel), None, "beside progress the crash log notice waits");

                panel.app().ui.start_notices = None;
                panel.frame();
                assert_eq!(panel.painted(progress).len(), 1);
                assert!(panel.painted(&notices).is_empty());
                assert_eq!(drawn(&panel), None);
            }
        });
    }

    /// A command's message that follows the crash log notice while a script runs has the progress beside it, so the
    /// notice counts as drawn once the script has ended.
    #[test]
    fn the_crash_log_notice_before_a_message_waits_for_the_script() {
        use crate::troubleshooting::{EARLIER_SESSION_ERROR, earlier_session_error, earlier_session_error_drawn};

        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        earlier_session_error(&mut app);
        crate::start_notices::keep(&mut app);
        note_status_before_work(&mut app);
        app.session.script_frames = true;
        app.run("script.run", json!({"source": "1", "name": "startup.js"})).unwrap();
        app.status("A command's message");
        crate::start_notices::files_asked(&mut app);
        let crash_notice = |app: &VectorcraftApp, busy: &[&str]| {
            let message = bar_message(app, busy).expect("a message");
            assert_eq!(message.text, format!("{EARLIER_SESSION_ERROR}; A command's message"));
            message.crash_notice
        };
        let busy = busy_labels(&app);
        assert_eq!(busy.len(), 1, "{busy:?}");
        assert!(!crash_notice(&app, &busy), "beside the script's progress");
        assert!(crash_notice(&app, &[]), "after the script");

        let mut panel = Panel::new(app, shell_status_bar);
        panel.room(egui::vec2(1600.0, 300.0));
        panel.frame();
        assert_eq!(panel.painted("Running a script…").len(), 1, "{:?}", panel.texts());
        assert_eq!(panel.ctx().data_mut(|d| d.remove_temp::<bool>(earlier_session_error_drawn())), None);
    }

    thread_local! {
        /// How many times this thread ran the status bar's navigation controls ([`show_rotation`] and
        /// [`show_artboards`]).
        pub(super) static NAVIGATION_RUNS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        /// How many times this thread ran the status bar's Zoom field and Zoom Presets menu ([`show_zoom`]).
        pub(super) static ZOOM_RUNS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        /// How many times this thread ran the status bar's pointer position readout ([`show_pointer`]).
        pub(super) static POINTER_RUNS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        /// How many times this thread ran the status bar's timings ([`show_timings`]).
        pub(super) static TIMING_RUNS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        /// How many times this thread ran the status bar's snapping toggles and menus ([`show_snap_toggles`] and
        /// [`show_menu`]).
        pub(super) static SNAPPING_RUNS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        /// How many times this thread ran the status bar's body ([`status_bar`]).
        pub(super) static BAR_RUNS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }

    /// The status bar as the window shows it: in the shell's status slot, versioned by [`status_version`], with its
    /// pointer position and timings filled in after the shell.
    fn shell_status_bar(app: &mut VectorcraftApp, ui: &mut Ui) {
        use craft::ui::runtime::env::WindowKey;
        use craft::ui::shell::AppShell;
        let ctx = ui.ctx().clone();
        note_status_before_work(app);
        let _ = AppShell::new(WindowKey::main())
            .status(true, |app| status_version(app, &ctx), |ui, _, app: &mut VectorcraftApp| status_bar(app, ui))
            .body(|_, _, _| {})
            .show(ui, app);
        status_readouts(app, ui);
    }

    /// How many times this thread ran the status bar's body.
    fn bar_runs() -> u64 {
        BAR_RUNS.with(std::cell::Cell::get)
    }

    /// What screen readers read of the status bar over a new document with the pointer at 7, 5 and the timings 1.5 ms,
    /// 4.2 ms and 60 fps, as the bar read with the readouts drawn inside it.
    const BAR_READ_OUT: &[&str] = &[
        "0 Some(Node(Status)) Status Bar",
        "1 Some(Node(Group)) ",
        "2 Some(Node(SpinButton)) Zoom",
        "3 Some(Node(TextRun)) ",
        "1 Some(Node(Button)) Zoom Presets",
        "1 Some(Node(Group)) ",
        "2 Some(Node(ComboBox)) Rotation",
        "1 Some(Node(Button)) First Artboard",
        "1 Some(Node(Button)) Previous Artboard",
        "1 Some(Node(Group)) ",
        "2 Some(Node(ComboBox)) Artboard",
        "1 Some(Node(Button)) Next Artboard",
        "1 Some(Node(Button)) Last Artboard",
        "1 Some(Node(Label)) Selection",
        "1 Some(Node(Button)) Show",
        "1 Some(Node(Label)) X: 7.00 pt",
        "1 Some(Node(Label)) Y: 5.00 pt",
        "1 Some(Node(Label)) render 1.5 ms",
        "1 Some(Node(Label)) ui 4.2 ms",
        "1 Some(Node(Label)) 60 fps",
        "1 Some(Node(Button)) Smart Guides",
        "1 Some(Node(Button)) Snap to Point",
        "1 Some(Node(Button)) Snap to Grid",
        "1 Some(Node(Button)) Smart Guides Options",
        "1 Some(Node(Button)) Snapping",
    ];

    /// What screen readers read of the status bar in `panel`'s latest frame, from the bar's node on, each entry's
    /// depth counted from the bar.
    fn bar_read_out(panel: &Panel) -> Vec<String> {
        let all = panel.read_out();
        let depth = |entry: &str| entry.split(' ').next().and_then(|d| d.parse::<usize>().ok()).unwrap_or(0);
        let Some(start) = all.iter().position(|entry| entry.ends_with(" Status Bar")) else { return Vec::new() };
        let top = depth(&all[start]);
        all[start..]
            .iter()
            .take_while(|entry| *entry == &all[start] || depth(entry) > top)
            .map(|entry| format!("{}{}", depth(entry) - top, &entry[entry.find(' ').unwrap_or(0)..]))
            .collect()
    }

    /// How many times this thread ran the status bar's pointer readout, timings and snapping controls.
    fn readout_runs() -> (u64, u64, u64) {
        (POINTER_RUNS.with(std::cell::Cell::get), TIMING_RUNS.with(std::cell::Cell::get), SNAPPING_RUNS.with(std::cell::Cell::get))
    }

    /// A status bar with its timings over a new 300 by 200 point document, settled.
    fn settled_status_bar() -> Panel {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.prefs.show_status_bar_timings = true;
        test_readout_region(&mut app, "en-US");
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        app.view_mut().unwrap().rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0));
        let mut panel = Panel::new(app, shell_status_bar);
        panel.room(egui::vec2(1600.0, 300.0));
        panel.frame();
        panel.frame();
        panel
    }

    /// Selects the objects with these ids.
    fn select(panel: &Panel, ids: &[&serde_json::Value]) {
        panel.app().run("select.set", json!({ "ids": ids })).unwrap();
    }

    /// The id of the object that `command` makes.
    fn made(panel: &Panel, command: &str, params: serde_json::Value) -> serde_json::Value {
        panel.app().run(command, params).unwrap()["id"].clone()
    }

    /// Draws a frame and checks that the status bar painted `want`.
    #[track_caller]
    fn assert_painted(panel: &mut Panel, want: &str) {
        panel.frame();
        let texts = panel.texts();
        assert!(texts.iter().any(|(text, _)| text == want), "{want:?} was not painted: {texts:?}");
    }

    /// Selected Objects counts a group as one object and updates after selection commands and Undo.
    #[test]
    fn selected_objects_counts_the_selection() {
        let mut panel = settled_status_bar();
        let a = made(&panel, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 10}));
        let b = made(&panel, "shape.rectangle", json!({"x": 70, "y": 10, "width": 30, "height": 20}));
        select(&panel, &[&a, &b]);
        panel.frame();
        assert!(!panel.texts().iter().any(|(text, _)| text == "2 Objects"), "the default readout names the tool");

        panel.app().run("view.statusBarShow", json!({"show": "selectedObjects"})).unwrap();
        assert_painted(&mut panel, "2 Objects");
        select(&panel, &[&a]);
        assert_painted(&mut panel, "1 Object");
        panel.app().run("select.none", json!({})).unwrap();
        assert_painted(&mut panel, "0 Objects");
        select(&panel, &[&a, &b]);
        panel.app().run("object.group", json!({})).unwrap();
        assert_painted(&mut panel, "1 Object");
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_painted(&mut panel, "2 Objects");

        let guide = panel.app().run("guide.add", json!({"vertical": true, "pos": 50})).unwrap();
        let picked = panel.app().run("guide.select", json!({"indexes": [guide["index"]]})).unwrap();
        assert_eq!(picked["selected"], json!([guide["index"]]));
        assert_painted(&mut panel, "0 Objects");
    }

    #[test]
    fn selection_readouts_are_empty_without_a_document() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        for show in ["selectedObjects", "selectionPathMetrics"] {
            app.run("view.statusBarShow", json!({"show": show})).unwrap();
            assert_eq!(info_text(&app, &vectorcraft_tools::Mods::default()), (String::new(), None), "{show}");
        }
    }

    /// The path readout gives the length and area of the selected paths, a dash for the area of open paths, and names a
    /// selection without paths. An edit of the selected path and its Undo show at once.
    #[test]
    fn the_path_readout_follows_the_selection_and_its_edits() {
        let mut panel = settled_status_bar();
        let rect = made(&panel, "shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 10}));
        let line = made(&panel, "shape.line", json!({"x1": 0, "y1": 0, "x2": 30.5, "y2": 0}));
        let text = made(&panel, "text.create", json!({"x": 0, "y": 60, "text": "Label"}));
        panel.app().run("view.statusBarShow", json!({"show": "selectionPathMetrics"})).unwrap();
        for (ids, want) in [
            (&[&rect][..], "Path Length: 60 pt  Path Area: 200 pt²"),
            (&[&line][..], "Path Length: 30.5 pt  Path Area: –"),
            (&[&rect, &line, &text][..], "Path Length: 90.5 pt  Path Area: 200 pt²"),
            (&[&text][..], "No selected paths"),
        ] {
            select(&panel, ids);
            assert_painted(&mut panel, want);
        }
        panel.app().run("select.none", json!({})).unwrap();
        assert_painted(&mut panel, "No selected paths");

        select(&panel, &[&rect]);
        panel.app().run("object.scale", json!({"sx": 200, "sy": 200})).unwrap();
        assert_painted(&mut panel, "Path Length: 120 pt  Path Area: 800 pt²");
        panel.app().run("edit.undo", json!({})).unwrap();
        assert_painted(&mut panel, "Path Length: 60 pt  Path Area: 200 pt²");

        panel.frame();
        let settled = bar_runs();
        panel.frame();
        panel.frame();
        assert_eq!(bar_runs(), settled, "frames that change nothing replay the bar");
    }

    /// An area that could not be measured is not shown as a dash or as the whole area.
    #[test]
    fn the_path_readout_says_when_an_area_is_not_measured() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        test_readout_region(&mut app, "de-DE");
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        let metrics = vectorcraft_engine::cmd::PathMetrics { paths: 2, length: 60.25, area: 200.5, unmeasured: 1 };
        assert_eq!(path_metrics_text(&app, metrics), "Path Length: 60,25 pt  Path Area: 200,5 pt² (incomplete)");
        let metrics = vectorcraft_engine::cmd::PathMetrics { area: 0.0, ..metrics };
        assert_eq!(path_metrics_text(&app, metrics), "Path Length: 60,25 pt  Path Area: not measured");
    }

    /// Frames that change nothing the trailing readouts show replay the pointer readout, the timings and the snapping
    /// controls.
    #[test]
    fn idle_frames_replay_the_trailing_readouts() {
        let mut panel = settled_status_bar();
        let before = readout_runs();
        for _ in 0..10 {
            panel.frame();
        }
        assert_eq!(readout_runs(), before, "idle frames run none of the trailing readouts");
        assert!(panel.shows("Smart Guides") && panel.shows("Snapping"), "the replayed controls still show");
    }

    /// A pointer move over the canvas runs the pointer readout alone, and the readout shows the new position. The bar
    /// replays.
    #[test]
    fn a_pointer_move_runs_only_the_pointer_readout() {
        let mut panel = settled_status_bar();
        let (before, bar) = (readout_runs(), bar_runs());
        panel.app().hover_doc = Some(craft_geom::Point::new(7.0, 5.0));
        panel.frame();
        let after = readout_runs();
        assert!(after.0 > before.0, "the pointer readout runs");
        assert_eq!((after.1, after.2), (before.1, before.2), "the timings and the snapping controls replay");
        assert_eq!(bar_runs(), bar, "the bar replays");
        assert!(panel.texts().iter().any(|(text, _)| text.starts_with("X: 7")), "the readout shows the new X: {:?}", panel.texts());
        panel.app().hover_doc = None;
        panel.frame();
        assert!(!panel.texts().iter().any(|(text, _)| text.starts_with("X:")), "leaving the canvas empties the readout");
    }

    /// A new written time runs the timings alone and shows it, and the bar replays; a time that writes as before
    /// replays the timings too.
    #[test]
    fn a_new_time_runs_only_the_timings() {
        let mut panel = settled_status_bar();
        panel.app().perf.frame_ms = 4.71;
        panel.frame();
        let (before, bar) = (readout_runs(), bar_runs());
        panel.app().perf.frame_ms = 4.74;
        panel.frame();
        assert_eq!(readout_runs(), before, "4.74 ms writes as 4.7 ms, as 4.71 ms does");
        panel.app().perf.frame_ms = 12.5;
        panel.frame();
        let after = readout_runs();
        assert!(after.1 > before.1, "a new time runs the timings");
        assert_eq!((after.0, after.2), (before.0, before.2), "the pointer readout and the snapping controls replay");
        assert_eq!(bar_runs(), bar, "the bar replays while only the time changes");
        assert!(panel.texts().iter().any(|(text, _)| text.ends_with(" 12.5 ms")), "the timings show it: {:?}", panel.texts());
    }

    /// Thirty frames that each write a new frame time run the bar's body in none of them, and each shows its time.
    #[test]
    fn frames_that_change_only_the_frame_time_replay_the_bar() {
        let mut panel = settled_status_bar();
        let bar = bar_runs();
        for frame in 0..30_u32 {
            let ms = 4.0 + f64::from(frame) * 0.5;
            panel.app().perf.frame_ms = ms;
            panel.frame();
            let shown = format!(" {ms:.1} ms");
            assert!(panel.texts().iter().any(|(text, _)| text.ends_with(&shown)), "frame {frame} shows{shown}: {:?}", panel.texts());
        }
        assert_eq!(bar_runs(), bar, "the bar's body runs in none of the 30 frames");
    }

    /// At every width, with room for the readouts or none, the replayed bar is what a fresh run of it shows and reads,
    /// also after a run that changed only its message: the replay audit panics at the first difference.
    #[test]
    fn a_bar_of_any_width_replays_as_a_fresh_run() {
        use craft::ui::testing::audit_replays;
        let mut panel = settled_status_bar();
        let mut left_out = 0;
        for width in [1600.0_f32, 1300.0, 1100.0, 900.0, 700.0, 500.0] {
            panel.room(egui::vec2(width, 300.0));
            for lang in ["de", "en"] {
                panel.app().run("prefs.set", json!({"key": "interfaceLanguage", "value": lang})).unwrap();
                panel.frame();
                panel.frame();
                panel.app().status(format!("{lang} at {width}"));
                panel.frame();
                panel.frame();
                audit_replays(panel.ctx(), true);
                panel.frame();
                panel.frame();
                audit_replays(panel.ctx(), false);
            }
            left_out += usize::from(!panel.texts().iter().any(|(text, _)| text.ends_with(" fps")));
        }
        assert!((1..6).contains(&left_out), "some of the widths leave the timings out: {left_out}");
    }

    /// The readouts stand where the bar draws what is inside it: their middles on the middle of the trailing group's
    /// snapping toggles, in order between the Show button and those toggles.
    #[test]
    fn the_readouts_stand_where_the_bar_drew_them() {
        let mut panel = settled_status_bar();
        panel.app().hover_doc = Some(craft_geom::Point::new(7.0, 5.0));
        panel.frame();
        panel.frame();
        let texts = panel.texts();
        let (show, guides) = (panel.rect("Show"), panel.rect("Smart Guides"));
        let mut left = show.right();
        for prefix in ["X: 7", "Y: 5", "render ", "ui ", "\u{2013} fps"] {
            let at = texts.iter().find(|(shown, _)| shown.starts_with(prefix)).map(|(_, at)| *at).unwrap_or_else(|| panic!("no {prefix}: {texts:?}"));
            assert!((at.center().y - guides.center().y).abs() < 0.5, "{prefix} stands at {at:?}, its middle on the middle of {guides:?}");
            assert!(at.left() >= left, "{prefix} at {at:?} follows what stands before it");
            left = at.right();
        }
        assert!(left <= guides.left(), "the readouts stand before the snapping toggles");
    }

    /// Screen readers read the status bar with its readouts as before: the readouts' nodes stand inside the bar's live
    /// region, in the bar's order, with the same roles and names.
    #[test]
    fn the_readouts_read_in_the_bar_as_before() {
        let mut panel = settled_status_bar();
        panel.app().hover_doc = Some(craft_geom::Point::new(7.0, 5.0));
        panel.app().perf.frame_ms = 4.2;
        panel.app().perf.render_ms = 1.5;
        panel.app().perf.fps = 60.0;
        panel.frame();
        panel.frame();
        assert_eq!(bar_read_out(&panel), BAR_READ_OUT, "what screen readers read of the status bar");
    }

    /// A snapping toggle or preference changed elsewhere runs the snapping controls, and they show it: the toggle's
    /// pressed state and the menu's check.
    #[test]
    fn a_snapping_change_runs_the_snapping_controls() {
        let mut panel = settled_status_bar();
        let on = panel.app().ui.view.smart_guides;
        let before = readout_runs();
        panel.app().run("view.smartGuides", json!({})).unwrap();
        panel.frame();
        let after = readout_runs();
        assert!(after.2 > before.2, "a new Smart Guides state runs the snapping controls");
        assert_eq!((after.0, after.1), (before.0, before.1), "the pointer readout and the timings replay");
        assert_eq!(panel.app().ui.view.smart_guides, !on);
        assert_eq!(panel.toggled("Smart Guides"), Some(craft::behavior::Mixed::Same(!on)), "the toggle shows it");
        let tangent = panel.app().session.prefs.snap_tangent;
        panel.frame();
        let before = readout_runs();
        panel.app().session.prefs.snap_tangent = !tangent;
        panel.frame();
        assert!(readout_runs().2 > before.2, "a new Snap to Tangent preference runs the snapping controls");
        panel.click("Snapping");
        panel.click_role("Snap to Tangent", Role::MENU_ITEM_CHECK_BOX);
        assert_eq!(panel.app().session.prefs.snap_tangent, tangent, "the menu's row flips the preference it shows");
    }

    /// The Snapping menu marks and clears a size reference without a row for its preference. Clear Size Reference is
    /// dimmed while resizes snap to no marked size, also after a reset of the preferences. The snap that Mark turns on
    /// is saved with the preferences.
    #[test]
    fn the_snapping_menu_marks_and_clears_a_size_reference() {
        let mut panel = settled_status_bar();
        // Tall enough for every row of the menu.
        panel.room(egui::vec2(1600.0, 900.0));
        panel.app().run("shape.rectangle", json!({"x": 10, "y": 10, "width": 60, "height": 50})).unwrap();
        panel.frame();
        panel.frame();
        panel.click("Snapping");
        assert!(!panel.shows("Snap to Size Reference"), "marking a size turns its snap on, so the menu has no row for it");
        assert!(!panel.menu_item_enabled("Clear Size Reference"), "there is no marked size to clear");
        panel.click_menu_item("Mark Size Reference");
        {
            let mut app = panel.app();
            assert!(app.session.active().unwrap().has_size_reference());
            crate::prefs_dialog::snapshot(&mut app);
            assert_eq!(app.ui.engine_prefs["snapToSizeReference"], json!(true), "the preferences to save have the snap on");
        }
        panel.frame();
        panel.click("Snapping");
        assert!(panel.menu_item_enabled("Clear Size Reference"), "a marked size can be cleared");
        panel.app().run("prefs.reset", json!({"category": "Smart Guides"})).unwrap();
        panel.frame();
        panel.frame();
        assert!(!panel.menu_item_enabled("Clear Size Reference"), "the reset turned the snap off, and the open menu shows it");
        panel.click_menu_item("Mark Size Reference");
        panel.frame();
        panel.click("Snapping");
        assert!(panel.menu_item_enabled("Clear Size Reference"), "marking the size again turns the snap back on");
        panel.click_menu_item("Clear Size Reference");
        let app = panel.app();
        assert!(!app.session.active().unwrap().has_size_reference());
        assert!(!app.session.prefs.snap_to_size_reference);
    }

    /// The Smart Guides menu turns a choice on by the command of its row, and stays apart from the Smart Guides toggle:
    /// the choice leaves Smart Guides off.
    #[test]
    fn the_smart_guides_menu_flips_the_preference_of_its_row() {
        let mut panel = settled_status_bar();
        panel.room(egui::vec2(1600.0, 900.0));
        panel.app().ui.view.smart_guides = false;
        panel.app().session.prefs.rotation_angle_ticks = false;
        panel.frame();
        panel.frame();
        panel.click("Smart Guides Options");
        panel.click_role("Angle Ticks While Rotating", Role::MENU_ITEM_CHECK_BOX);
        let app = panel.app();
        assert!(app.session.prefs.rotation_angle_ticks);
        assert!(!app.ui.view.smart_guides, "Smart Guides keeps its own switch");
        assert_eq!(app.ui.engine_prefs["rotationAngleTicks"], json!(true), "the preferences to save hold the choice");
    }

    /// In another language too, the Smart Guides menu's button is named by the label it shows and a word more, which tells
    /// it from the Smart Guides toggle.
    #[test]
    fn the_smart_guides_menu_s_name_starts_with_its_label_in_german() {
        use crate::i18n::LangExt as _;
        crate::i18n::set_current(crate::i18n::Lang::from_code("de").unwrap());
        let label = tl!("Smart Guides");
        let panel = settled_status_bar();
        let names: Vec<String> =
            panel.read_out().iter().filter_map(|entry| entry.split_once("(Button)) ")).map(|(_, name)| name.to_owned()).collect();
        crate::i18n::set_current(crate::i18n::Lang::EN);
        assert_ne!(label, "Smart Guides", "the label is translated");
        assert_eq!(names.iter().filter(|name| *name == label).count(), 1, "the toggle: {names:?}");
        assert_eq!(names.iter().filter(|name| name.starts_with(&format!("{label} "))).count(), 1, "the menu's button: {names:?}");
    }

    /// Angle Tick Step in the Smart Guides menu is dimmed while Angle Ticks While Rotating is off. On, it opens a submenu
    /// with the step in use checked, and a row of it sets the preference.
    #[test]
    fn the_smart_guides_menu_sets_the_angle_tick_step() {
        use craft::behavior::Mixed;
        let mut panel = settled_status_bar();
        panel.room(egui::vec2(1600.0, 900.0));
        panel.app().session.prefs.rotation_angle_ticks = false;
        panel.frame();
        panel.frame();
        panel.click("Smart Guides Options");
        assert!(!panel.menu_item_enabled("Angle Tick Step"));
        assert!(panel.menu_item_enabled("Shift Step While Rotating"));
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);

        panel.app().session.prefs.rotation_angle_ticks = true;
        panel.frame();
        panel.frame();
        panel.click("Smart Guides Options");
        panel.click_menu_item("Angle Tick Step");
        panel.frame();
        panel.frame();
        assert_eq!(panel.toggled("5°"), Some(Mixed::Same(true)));
        assert_eq!(panel.toggled("15°"), Some(Mixed::Same(false)));
        panel.click_role("15°", Role::MENU_ITEM_CHECK_BOX);
        assert_eq!(panel.app().session.prefs.rotation_tick_step, 15.0);
        assert_eq!(panel.app().session.prefs.rotation_shift_step, 45.0, "Shift's step is its own");
    }

    /// Turning angle ticks off dims the open submenu, and Other Angle Tick Step opens the dialog when enabled.
    #[test]
    fn the_angle_tick_step_submenu_dims_and_opens_the_custom_dialog() {
        let mut panel = settled_status_bar();
        panel.room(egui::vec2(1600.0, 900.0));
        panel.app().session.prefs.rotation_angle_ticks = true;
        panel.frame();
        panel.frame();
        panel.click("Smart Guides Options");
        panel.click_menu_item("Angle Tick Step");
        panel.frame();
        panel.frame();
        panel.hover("15°");
        assert!(panel.menu_item_enabled("15°"));
        assert!(panel.menu_item_enabled("Other Angle Tick Step…"));
        panel.app().session.prefs.rotation_angle_ticks = false;
        panel.frame();
        assert!(!panel.menu_item_enabled("15°"));
        assert!(!panel.menu_item_enabled("Other Angle Tick Step…"));

        // The submenu of a dimmed row closes, so it is opened again.
        panel.frame();
        panel.app().session.prefs.rotation_angle_ticks = true;
        panel.frame();
        panel.frame();
        panel.click_menu_item("Angle Tick Step");
        panel.frame();
        panel.frame();
        panel.click_menu_item("Other Angle Tick Step…");
        let dialog = crate::tests::picks::open_dialogs(&panel.app()).pop().expect("the angle tick step dialog");
        assert_eq!(dialog.key.as_deref(), Some(crate::menus::smart_guides::TICK_STEP));
    }

    /// Construction Guide Angles in the Smart Guides menu opens a submenu with the set in use checked, and a row of it sets
    /// the preference. Its row is dimmed while Construction Guides is off.
    #[test]
    fn the_smart_guides_menu_sets_the_construction_guide_angles() {
        use craft::behavior::Mixed;
        let mut panel = settled_status_bar();
        panel.room(egui::vec2(1600.0, 900.0));
        {
            let mut app = panel.app();
            app.session.prefs.construction_guides = true;
            app.session.prefs.construction_angles = "60° Angles".into();
        }
        panel.frame();
        panel.frame();
        panel.click("Smart Guides Options");
        assert!(panel.menu_item_enabled("Construction Guide Angles"));
        panel.click_menu_item("Construction Guide Angles");
        panel.frame();
        panel.frame();
        assert_eq!(panel.toggled("60° Angles"), Some(Mixed::Same(true)));
        assert_eq!(panel.toggled("90° & 45° Angles"), Some(Mixed::Same(false)), "the row is named in full, `&` included");
        panel.click_role("90° & 45° Angles", Role::MENU_ITEM_CHECK_BOX);
        assert_eq!(panel.app().session.prefs.construction_angles, "90° & 45° Angles");
        assert_eq!(panel.app().ui.engine_prefs["constructionAngles"], json!("90° & 45° Angles"), "the preferences to save hold it");

        panel.app().session.prefs.construction_guides = false;
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        panel.frame();
        panel.click("Smart Guides Options");
        assert!(!panel.menu_item_enabled("Construction Guide Angles"));

        // Construction Guides goes off while the submenu is open: its rows are dimmed at once.
        panel.app().session.prefs.construction_guides = true;
        panel.frame();
        panel.click_menu_item("Construction Guide Angles");
        panel.frame();
        panel.frame();
        panel.hover("45° Angles");
        assert!(panel.menu_item_enabled("45° Angles"));
        panel.app().session.prefs.construction_guides = false;
        panel.frame();
        assert!(!panel.menu_item_enabled("45° Angles"));
    }

    /// Hide Snapping Controls in the Status Bar takes the three snapping buttons and the Smart Guides and Snapping menus
    /// out of the bar in the next frames and leaves the rest of the bar and the snapping itself as they were. Turned off, it brings
    /// them back. Hide Snap Options in the Properties Panel leaves the bar alone.
    #[test]
    fn hiding_the_snapping_controls_removes_only_them_from_the_bar() {
        const SNAPPING: [&str; 5] = ["Smart Guides", "Snap to Point", "Snap to Grid", "Smart Guides Options", "Snapping"];
        let mut panel = settled_status_bar();
        let set = |panel: &mut Panel, key: &str, value: bool| {
            panel.app().run("prefs.set", json!({"key": key, "value": value})).unwrap();
            panel.frame();
            panel.frame();
        };
        let snaps = |panel: &Panel| crate::chrome::control_bar::SnapChecks::of(&panel.app());
        let (shown, before) = (bar_read_out(&panel), snaps(&panel));
        for name in SNAPPING {
            assert!(panel.shows(name), "the bar shows {name} by default");
        }
        set(&mut panel, "hidePropertiesSnapOptions", true);
        assert_eq!(bar_read_out(&panel), shown, "the Properties panel's setting leaves the bar alone");

        set(&mut panel, "hideStatusBarSnapping", true);
        let rest: Vec<String> = shown.iter().filter(|entry| !SNAPPING.iter().any(|name| entry.ends_with(&format!(" {name}")))).cloned().collect();
        assert_eq!(rest.len() + SNAPPING.len(), shown.len(), "each snapping control is one entry of the bar");
        assert_eq!(bar_read_out(&panel), rest, "only the snapping controls leave the bar");
        assert!(snaps(&panel) == before, "hiding the controls changes no snapping");

        set(&mut panel, "hideStatusBarSnapping", false);
        assert_eq!(bar_read_out(&panel), shown, "the controls come back");
    }

    /// With Show Render Times in the Status Bar off, the bar leaves out the three timings alone, gives their room back and
    /// runs nothing for a new time. The check in the menu of the bar's empty space brings them back and takes them out
    /// again, and the preferences to save hold the choice.
    #[test]
    fn the_timings_show_only_while_their_setting_is_on() {
        const SETTING: &str = "Show Render Times in the Status Bar";
        const KEY: &str = "showStatusBarTimings";
        const POINTER: &str = "X: 7.00 pt";
        let right_click = |panel: &mut Panel, at: egui::Pos2| {
            let button =
                |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Secondary, pressed, modifiers: egui::Modifiers::NONE };
            panel.frame_with(vec![egui::Event::PointerMoved(at)]);
            panel.frame_with(vec![button(true)]);
            panel.frame_with(vec![button(false)]);
            panel.frame();
        };
        let open_menu = |panel: &mut Panel| {
            let at = egui::pos2(panel.rect(POINTER).left() - 100.0, panel.rect("Status Bar").center().y);
            right_click(panel, at);
        };
        let pick = |panel: &mut Panel| {
            panel.app().take_prefs_changed();
            panel.click_menu_item(SETTING);
            assert!(panel.app().take_prefs_changed(), "the app is asked to save the choice");
            // The menu closes.
            panel.advance(1.0);
            panel.frame();
            panel.frame();
        };
        let mut panel = settled_status_bar();
        panel.app().hover_doc = Some(craft_geom::Point::new(7.0, 5.0));
        panel.frame();
        panel.frame();
        let (shown, pointer) = (bar_read_out(&panel), panel.rect(POINTER));
        let fps = panel.rect("\u{2013} fps").center();
        right_click(&mut panel, fps);
        assert_eq!(panel.count_named(SETTING), 0, "a right-click on a timing opens no menu");
        // The pointer position moves to where the timings were. A readout under the mouse pointer runs in every frame, so
        // the mouse leaves the bar first.
        panel.frame_with(vec![egui::Event::PointerGone]);

        panel.app().run("prefs.set", json!({"key": KEY, "value": false})).unwrap();
        panel.frame();
        panel.frame();
        let timing = |entry: &&String| entry.contains(" render ") || entry.contains(" ui ") || entry.ends_with(" fps");
        let rest: Vec<String> = shown.iter().filter(|entry| !timing(entry)).cloned().collect();
        assert_eq!(rest.len() + 3, shown.len(), "each timing is one entry of the bar: {shown:?}");
        assert_eq!(bar_read_out(&panel), rest, "only the timings leave the bar");
        assert!(panel.rect(POINTER).left() > pointer.left(), "the pointer position takes the room they had");
        let before = readout_runs();
        panel.app().perf.frame_ms += 12.5;
        panel.frame();
        assert_eq!(readout_runs(), before, "a new time runs nothing");

        open_menu(&mut panel);
        assert_eq!(panel.toggled(SETTING), Some(craft::behavior::Mixed::Same(false)), "the menu shows that the timings are off");
        pick(&mut panel);
        assert_eq!(panel.app().ui.engine_prefs[KEY], json!(true));
        assert!(panel.texts().iter().any(|(text, _)| text.ends_with(" fps")), "the timings come back: {:?}", panel.texts());

        open_menu(&mut panel);
        assert_eq!(panel.toggled(SETTING), Some(craft::behavior::Mixed::Same(true)), "the menu shows that the timings are on");
        pick(&mut panel);
        assert_eq!(panel.app().ui.engine_prefs[KEY], json!(false));
        assert_eq!(bar_read_out(&panel), rest, "the timings leave the bar again");
        assert!(panel.app().ui.status_bar, "the bar itself stays");
    }

    /// Frames that change nothing the zoom and navigation controls show replay them instead of laying them out again;
    /// a new zoom or a new artboard runs them once, and they show it.
    #[test]
    fn idle_frames_replay_the_navigation_controls() {
        let runs = || ZOOM_RUNS.with(std::cell::Cell::get) + NAVIGATION_RUNS.with(std::cell::Cell::get);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        app.view_mut().unwrap().rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0));
        let mut panel = Panel::new(app, status_bar);
        panel.room(egui::vec2(1200.0, 300.0));
        panel.frame();
        panel.frame();
        let before = runs();
        for _ in 0..10 {
            panel.frame();
        }
        assert_eq!(runs() - before, 0, "idle frames run the navigation controls no more");
        panel.app().run("view.setZoom", json!({"zoom": 200})).unwrap();
        panel.frame();
        panel.frame();
        assert!(runs() > before, "a new zoom runs them again");
        assert_eq!(panel.value("Zoom").as_deref(), Some("200%"), "and the field shows it");
        panel.app().run("artboard.new", json!({"x": 400, "y": 50, "width": 100, "height": 80, "name": "Back"})).unwrap();
        panel.frame();
        panel.frame();
        let before = runs();
        for _ in 0..10 {
            panel.frame();
        }
        assert_eq!(runs() - before, 0, "idle frames after an edit run them no more");
        assert!(panel.enabled("Next Artboard") || panel.enabled("Previous Artboard"), "the navigator counts the new artboard");
    }

    /// Edits that leave the artboards' names alone, such as the steps of a drag, replay the Rotation menu and the
    /// artboard navigator; renaming an artboard runs them, and the navigator shows the new name.
    #[test]
    fn edits_that_keep_the_artboard_names_replay_the_navigation_controls() {
        let runs = || NAVIGATION_RUNS.with(std::cell::Cell::get);
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        app.view_mut().unwrap().rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0));
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let mut panel = Panel::new(app, status_bar);
        panel.room(egui::vec2(1200.0, 300.0));
        panel.frame();
        panel.frame();
        let (before, revision) = (runs(), panel.app().session.active().unwrap().revision);
        for _ in 0..10 {
            panel.app().run("object.move", json!({"dx": 1, "dy": 0})).unwrap();
            panel.frame();
        }
        assert!(panel.app().session.active().unwrap().revision > revision, "each move is an edit of the document");
        assert_eq!(runs(), before, "moves do not run the navigation controls");
        panel.app().run("artboard.rename", json!({"indices": [0], "name": "Front"})).unwrap();
        panel.frame();
        panel.frame();
        assert!(runs() > before, "a rename runs them again");
        assert_eq!(panel.value("Artboard").as_deref(), Some("1  Front"), "and the navigator shows the new name");
    }

    /// Scrolling the view moves its center and nothing the navigation controls show, so frames of a wheel pan replay
    /// them; a new zoom runs only the Zoom field and its presets, not the Rotation menu and the artboard navigator.
    #[test]
    fn wheel_frames_run_only_the_controls_that_show_what_changed() {
        let runs = || (ZOOM_RUNS.with(std::cell::Cell::get), NAVIGATION_RUNS.with(std::cell::Cell::get));
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        app.view_mut().unwrap().rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0));
        let mut panel = Panel::new(app, status_bar);
        panel.room(egui::vec2(1200.0, 300.0));
        panel.frame();
        panel.frame();
        let before = runs();
        for i in 0..10 {
            panel.app().view_mut().unwrap().center.y += if i % 2 == 0 { 40.0 } else { -25.0 };
            panel.frame();
        }
        assert_eq!(runs(), before, "a pan runs neither the zoom controls nor the navigation controls");
        for i in 0..4 {
            panel.app().run("view.setZoom", json!({"zoom": 150 + 25 * i})).unwrap();
            panel.frame();
        }
        let after = runs();
        assert!(after.0 > before.0, "a new zoom runs the zoom controls");
        assert_eq!(after.1, before.1, "a new zoom does not run the Rotation menu and the artboard navigator");
        assert_eq!(panel.value("Zoom").as_deref(), Some("225%"), "the field shows the last zoom");
    }

    #[test]
    fn the_zoom_presets_menu_sets_a_stop_and_fits_the_view() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        app.view_mut().unwrap().rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0));
        app.run("view.setZoom", json!({"zoom": 800})).unwrap();
        app.view_mut().unwrap().request = None;
        // The canvas applies a fit on its next frame; the status bar alone leaves the request queued.
        let requested = |panel: &Panel| panel.app().view().and_then(|v| v.request.map(|(r, _)| r.command()));
        let document = app.session.active().unwrap().doc.clone();
        let undo = app.session.active().unwrap().history.undo.len();
        let mut panel = Panel::new(app, status_bar);
        // Room for the whole menu, so the entries at its foot are on screen.
        panel.room(egui::vec2(1200.0, 1600.0));

        panel.click_role("Zoom Presets", Role::BUTTON);
        panel.click_role("200%", Role::MENU_ITEM_RADIO);
        let print = panel.app().print_ppi();
        assert!((crate::state::zoom_display_percent(panel.app().view().unwrap().zoom, print) - 200.0).abs() < 1e-6, "a stop sets its zoom");

        panel.click_role("Zoom Presets", Role::BUTTON);
        panel.click_role("Fit on Screen", Role::MENU_ITEM_RADIO);
        assert_eq!(requested(&panel), Some(ViewCommands::FitArtboard), "Fit on Screen runs view.fitArtboard");
        panel.app().view_mut().unwrap().request = None;

        panel.click_role("Zoom Presets", Role::BUTTON);
        panel.click_role("Fit All", Role::MENU_ITEM_RADIO);
        assert_eq!(requested(&panel), Some(ViewCommands::FitOnScreen), "Fit All runs view.fitAll");

        let app = panel.app();
        assert_eq!(app.session.active().unwrap().doc, document);
        assert_eq!(app.session.active().unwrap().history.undo.len(), undo, "zooming records no undo step");
    }

    /// Constrain Angle shows as a button while it is not 0, in the bar the window replays, and a click on it sets the
    /// angle back to 0, which takes the button away. Its name starts with the angle it shows, and an angle too small for
    /// two decimals does not show as 0.
    #[test]
    fn the_constrain_angle_button_shows_while_the_angle_is_not_0_and_resets_it() {
        let mut panel = settled_status_bar();
        // Only buttons count: the status node keeps the announcement of the reset for a moment.
        let buttons = |panel: &Panel| panel.read_out().into_iter().filter(|node| node.contains("Button") && node.contains("Constrain Angle")).count();
        assert_eq!(buttons(&panel), 0, "an angle of 0 takes no room");
        for (angle, name) in [
            (15.0, "15\u{b0} Constrain Angle"),
            (0.001, "0.01\u{b0} Constrain Angle"),
            (-0.001, "-0.01\u{b0} Constrain Angle"),
            (-22.5, "-22.5\u{b0} Constrain Angle"),
        ] {
            panel.app().run("prefs.set", json!({"key": "constrainAngle", "value": angle})).unwrap();
            panel.frame();
            assert!(panel.shows_role(name, Role::BUTTON), "{angle}: {:?}", panel.read_out());
        }
        let document = panel.app().session.active().unwrap().doc.clone();
        let resets_said = |panel: &mut Panel| panel.take_said().into_iter().filter(|said| said == "Constrain Angle set to 0\u{b0}.").count();
        assert_eq!(resets_said(&mut panel), 0);
        panel.click_role("-22.5\u{b0} Constrain Angle", Role::BUTTON);
        panel.frame();
        assert_eq!(panel.app().session.prefs.constrain_angle, 0.0, "the click resets the angle");
        assert_eq!(resets_said(&mut panel), 1, "a screen reader hears the reset once");
        // The command, as a shortcut runs it, announces the reset too, and at 0 it has nothing to say.
        for (angle, times) in [(30.0, 1), (0.0, 0)] {
            panel.app().run("prefs.set", json!({"key": "constrainAngle", "value": angle})).unwrap();
            panel.frame();
            panel.app().run("view.resetConstrainAngle", json!({})).unwrap();
            panel.frame();
            assert_eq!(resets_said(&mut panel), times, "{angle}");
        }
        assert_eq!(buttons(&panel), 0, "and the button leaves");
        assert_eq!(panel.app().session.active().unwrap().doc, document, "the document stays as it was");
    }

    /// Print Size at 100%, the check row of the Zoom Presets menu, turns Display Print Size at 100% Zoom off and on and
    /// shows a change made elsewhere. It is a check box beside the radio rows of the zooms, and a click on it leaves the
    /// view's zoom request alone.
    #[test]
    fn the_print_size_row_of_the_zoom_presets_menu_toggles_the_preference() {
        const ROW: &str = "Print Size at 100%";
        for bar in [shell_status_bar as fn(&mut VectorcraftApp, &mut Ui), super::super::document_bar::document_bar] {
            let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
            app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
            app.view_mut().unwrap().request = None;
            let mut panel = Panel::new(app, bar);
            // Room for the whole menu, so the row at its foot is on screen.
            panel.room(egui::vec2(1600.0, 1600.0));
            panel.frame();
            let checked = |panel: &mut Panel| {
                panel.click_role("Zoom Presets", Role::BUTTON);
                assert!(panel.shows_role(ROW, Role::MENU_ITEM_CHECK_BOX), "the row is a check box");
                let about = panel.description(ROW);
                assert!(
                    about.as_deref().is_some_and(|text| text.contains("96 screen points")),
                    "the row says what a display without a size gets: {about:?}"
                );
                panel.toggled(ROW)
            };
            assert_eq!(checked(&mut panel), Some(craft::behavior::Mixed::Same(true)), "print size is on to start with");
            panel.click_menu_item(ROW);
            assert!(!panel.app().session.prefs.display_print_size, "a click turns it off");
            assert!(panel.app().view().unwrap().request.is_none(), "and asks for no fit");
            assert_eq!(checked(&mut panel), Some(craft::behavior::Mixed::Same(false)));
            panel.click_menu_item(ROW);
            assert!(panel.app().session.prefs.display_print_size, "the next click turns it on");
            panel.app().run("prefs.set", json!({"key": "displayPrintSize", "value": false})).unwrap();
            panel.frame();
            assert_eq!(checked(&mut panel), Some(craft::behavior::Mixed::Same(false)), "a change made in Preferences shows");
        }
    }

    #[test]
    fn the_zoom_presets_list_the_stops_from_the_highest_and_check_the_shown_zoom() {
        let presets = zoom_presets(Some(200.0), None, CanvasKind::Standard, false);
        let labels: Vec<String> = presets.iter().filter(|e| e.is_item()).map(|e| e.label().as_str().to_owned()).collect();
        assert_eq!(labels.first().map(String::as_str), Some("64000%"));
        assert_eq!(labels.iter().rev().take(3).rev().map(String::as_str).collect::<Vec<_>>(), ["3.13%", "Fit on Screen", "Fit All"]);
        let checked: Vec<_> = presets.iter().filter(|e| e.is_checked()).filter_map(|e| e.value().copied()).collect();
        assert_eq!(checked, [ZoomPreset::Percent(200.0)]);
        assert!(zoom_presets(None, None, CanvasKind::Standard, false).iter().all(|e| !e.is_checked()), "without a view no stop is checked");

        let large_presets = zoom_presets(None, None, CanvasKind::Standard, true);
        let large_labels: Vec<String> = large_presets.iter().filter(|e| e.is_item()).map(|e| e.label().as_str().to_owned()).collect();
        assert_eq!(large_labels.iter().rev().take(3).rev().map(String::as_str).collect::<Vec<_>>(), ["0.313%", "Fit on Screen", "Fit All"]);
    }

    /// With Display Print Size on, 100% is more or less than one screen point per document point, so the stops at
    /// the ends of the list can fall outside the view's zoom range; the menu lists only the stops a pick sets exactly.
    #[test]
    fn the_zoom_presets_leave_out_stops_outside_the_zoom_range_at_print_size() {
        let on = |print: Option<f64>, canvas: CanvasKind, large: bool| -> Vec<f64> {
            zoom_presets(None, print, canvas, large)
                .iter()
                .filter_map(|e| match e.value() {
                    Some(ZoomPreset::Percent(pct)) => Some(*pct),
                    _ => None,
                })
                .collect()
        };
        let percents = |print: Option<f64>| on(print, CanvasKind::Standard, false);
        let stops: Vec<f64> = crate::state::zoom_stop_percents_for(CanvasKind::Standard, false).collect();
        let n = stops.len();
        assert_eq!(percents(None).len(), n, "at 1:1 every stop is in range");
        let dense = crate::state::print_ppi(true, Some(96.0));
        assert_eq!(percents(dense).first(), Some(&stops[n - 2]), "64000% at 96 PPI is past the highest zoom, 25600% is not");
        assert_eq!(percents(dense).last(), Some(&stops[0]), "3.13% at 96 PPI is in range");
        let sparse = crate::state::print_ppi(true, Some(40.0));
        assert_eq!(percents(sparse).first(), Some(&stops[n - 1]), "64000% at 40 PPI is in range");
        assert_eq!(percents(sparse).last(), Some(&stops[2]), "3.13% and 4.17% at 40 PPI are below the lowest zoom, 6.25% is not");
        // An infinite canvas lists its own stops, further both ways, and a standard canvas's stops are among them.
        let infinite = on(None, CanvasKind::Infinite, false);
        assert_eq!(infinite.first(), Some(&10_000_000.0), "{infinite:?}");
        assert!(infinite.last().is_some_and(|p| (p - 0.0001).abs() < 1e-12), "{infinite:?}");
        // Close low stops are told apart: only the shown one is checked.
        let low_zoom = infinite[infinite.len() - 2];
        let low = zoom_presets(Some(low_zoom), None, CanvasKind::Infinite, false);
        let checked: Vec<_> = low.iter().filter(|e| e.is_checked()).filter_map(|e| e.value().copied()).collect();
        assert_eq!(checked, [ZoomPreset::Percent(low_zoom)]);
        assert!(stops.iter().all(|s| infinite.contains(s)), "{infinite:?}");
        assert!(on(sparse, CanvasKind::Infinite, false).contains(&stops[0]), "3.13% at 40 PPI is in an infinite canvas's range");
        let (min, max) = CanvasKind::Standard.zoom_range();
        for print in [None, dense, sparse] {
            for pct in percents(print) {
                let zoom = crate::state::zoom_from_display_percent(pct, print);
                let set = crate::state::zoom_display_percent(zoom.clamp(min, max), print);
                assert!((set - pct).abs() < 1e-6, "{pct}% at {print:?} sets {set}%");
            }
        }
    }

    /// The Zoom field draws in the status bar's look: no outline while it does not have the focus.
    #[test]
    fn the_zoom_field_draws_in_the_status_bars_look() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        app.view_mut().unwrap().rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 400.0));
        let mut panel = Panel::new(app, status_bar);
        panel.room(egui::vec2(1200.0, 300.0));
        panel.frame();
        let field = panel.rect("Zoom");
        let (shapes, _) = panel.paint_at(1.0);
        let outlines = shapes
            .iter()
            .filter(|shape| match shape {
                egui::Shape::Rect(rect) => rect.stroke.width > 0.0 && rect.stroke.color.a() > 0 && rect.rect.intersects(field),
                _ => false,
            })
            .count();
        assert_eq!(outlines, 0, "the status bar's Zoom field draws no outline");
    }

    /// While a script runs, the message from before it leaves the bar to the progress, and the refusal of a command that
    /// came meanwhile shows after the progress, also once later frames replay the bar.
    #[test]
    fn a_command_refused_while_a_script_runs_shows_after_the_progress() {
        let mut panel = settled_status_bar();
        let left = |panel: &Panel, start: &str| panel.texts().into_iter().find(|(text, _)| text.starts_with(start)).map(|(_, rect)| rect.left());
        panel.app().status("Ran earlier.js");
        panel.frame();
        panel.frame();
        assert!(left(&panel, "Ran earlier.js").is_some(), "{:?}", panel.texts());
        panel.app().session.script_frames = true;
        panel.app().run("script.run", json!({"source": "1", "name": "later.js"})).unwrap();
        assert!(panel.app().session.script_running());
        panel.frame();
        panel.frame();
        assert!(left(&panel, "Running a script").is_some(), "{:?}", panel.texts());
        assert_eq!(left(&panel, "Ran earlier.js"), None, "the message is from before the script");
        let refused = panel.app().run("shape.rectangle", json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap_err();
        assert_eq!(refused, vectorcraft_engine::SCRIPT_BUSY);
        for _ in 0..3 {
            panel.frame();
            let (progress, message) = (left(&panel, "Running a script"), left(&panel, "a script is running"));
            assert!(progress.is_some() && message > progress, "{progress:?}, {message:?}: {:?}", panel.texts());
        }
    }

    /// A message from before a script is told from a new one also when the window drew no status bar, and an error that
    /// repeats the message from before the script is new.
    #[test]
    fn a_message_from_before_a_script_is_known_while_the_status_bar_is_hidden() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 300, "height": 200})).unwrap();
        app.ui.status_bar = false;
        let fails = |app: &mut VectorcraftApp| app.run("document.node", json!({"id": 999_999})).unwrap_err();
        let error = fails(&mut app);
        assert_eq!(app.ui.status, error);
        let ctx = crate::testing::ui_context();
        let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 1000.0)));
        crate::testing::app_frame(&mut app, &ctx, egui::RawInput { screen_rect, ..Default::default() });
        assert_eq!(app.ui.status, error);
        app.session.script_frames = true;
        app.run("script.run", json!({"source": "1", "name": "later.js"})).unwrap();
        assert!(app.session.script_running());
        assert!(!message_shows(&app.ui, &busy_labels(&app)), "the message is from before the script");
        assert_eq!(fails(&mut app), error, "a query runs during a script");
        assert!(message_shows(&app.ui, &busy_labels(&app)), "the error is new");
    }

    #[test]
    fn with_no_document_the_artboard_navigator_shows_a_dash() {
        let app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let mut panel = Panel::new(app, status_bar);
        panel.room(egui::vec2(1200.0, 300.0));
        panel.frame();
        assert_eq!(panel.value_role("Artboard", Role::COMBO_BOX).as_deref(), Some("\u{2013}"), "the empty navigator reads as a dash");
    }
}
