//! Sample Color from Screen (`ui.sampleScreenColor`): the platform's screen capture
//! (`craft::platform::screen`, through the framework's [`ScreenPick`]) picks a color anywhere on the
//! screen. The command answers at once; the color arrives in a later frame ([`tick`]) and becomes
//! the fill or the stroke through `paint.setFill` / `paint.setStroke` (one undo step), or the open
//! Color Picker's color. When the person cancels, the colors stay as they were.
//!
//! A press of the Eyedropper on the canvas, let go outside the window, runs the same pick
//! ([`released_outside`]): nothing is captured before the release, and the color goes where the tool
//! said then ([`vectorcraft_engine::Session::tool_screen_sample`]).
//!
//! The capture answers in sRGB. [`sampled`] converts that into the working RGB space, so when the
//! working space is not sRGB, a color inside sRGB looks as it did on the screen.

use std::hash::{Hash, Hasher};

use craft::color_ui::ui::{ScreenColorPicker, ScreenPickGesture, ScreenPickerWords};
use craft::theme::Srgba;
use craft::ui::runtime::env::Env;
use craft::ui::runtime::windows::WindowHost;
use serde_json::{Value, json};
use vectorcraft_color::Color;
use vectorcraft_color::cms::{self, Cms};

use crate::VectorcraftApp;
use crate::menus::opt_bool;

/// The owner of a pick for the fill.
const FILL: &str = "fill";
/// The owner of a pick for the stroke.
const STROKE: &str = "stroke";
/// The owner of a pick for the canvas tool whose press was let go outside the window.
const TOOL: &str = "tool";

/// What a pick on a system without screen capture answers.
const NO_SAMPLER: &str = "this system has no screen color sampler";

/// The window a pick belongs to: a pick whose window changed is cancelled.
pub(crate) fn target(ctx: &egui::Context) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    ctx.viewport_id().hash(&mut hasher);
    hasher.finish()
}

/// Where the document active when the pick started is kept until its color arrives.
fn doc_key() -> egui::Id {
    egui::Id::unique("screen-color-doc")
}

/// The uid and revert count of the active document: Revert replaces its content and keeps its uid.
pub(crate) fn active_doc(app: &VectorcraftApp) -> Option<(u64, u64)> {
    app.session.active().map(|d| (d.uid, d.reverts))
}

fn remember_doc(app: &VectorcraftApp, ctx: &egui::Context) {
    let doc = active_doc(app);
    ctx.data_mut(|d| d.insert_temp(doc_key(), doc));
}

/// Where the owner of the running pick is kept, as a hash of its key.
fn owner_key() -> egui::Id {
    egui::Id::unique("screen-color-owner")
}

fn owner_hash(owner: impl Hash) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    owner.hash(&mut hasher);
    hasher.finish()
}

fn remember_owner(ctx: &egui::Context, owner: impl Hash) {
    let key = owner_hash(owner);
    ctx.data_mut(|d| d.insert_temp(owner_key(), key));
}

/// Ends the running pick when `owner` started it, and drops a color `owner` has not taken yet; a
/// pick another owner started keeps running. The next pass finishes a capture the cancel ends.
pub(crate) fn cancel_for(app: &mut VectorcraftApp, ctx: &egui::Context, owner: impl Hash) {
    let started_by = ctx.data(|d| d.get_temp::<u64>(owner_key()));
    if app.screen_pick.busy() && started_by == Some(owner_hash(&owner)) {
        app.screen_pick.cancel();
        ctx.request_repaint();
    }
    let _ = app.screen_pick.take(owner);
}

/// The platform can capture the screen: the shell's capabilities say so and no capture has said it
/// cannot. Without a window there is nothing to capture.
pub fn available(app: &VectorcraftApp) -> bool {
    let Some(ctx) = app.ui_ctx.as_ref() else { return false };
    app.screen_pick.available(Env::of_root(ctx).view().shell().caps)
}

/// `ui.sampleScreenColor {stroke?, picker?}`: start a pick for the fill, the stroke (default: the
/// proxy in front) or, with `picker`, the open Color Picker.
pub fn start(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let stroke = opt_bool(p, "stroke")?.unwrap_or(!app.session.fill_active);
    let picker = if opt_bool(p, "picker")?.unwrap_or(false) {
        Some(crate::dialogs::color_picker::open_picker(app).ok_or("the Color Picker is not open")?)
    } else {
        None
    };
    if app.screen_pick.busy() {
        return Err("the screen color sampler is already open".into());
    }
    if !available(app) {
        return Err(NO_SAMPLER.into());
    }
    if let Some(ctx) = app.ui_ctx.clone() {
        remember_doc(app, &ctx);
        match picker {
            Some(id) => remember_owner(&ctx, crate::dialogs::color_picker::owner(id)),
            None => remember_owner(&ctx, if stroke { STROKE } else { FILL }),
        }
    }
    match picker {
        Some(id) => app.screen_pick.start(crate::dialogs::color_picker::owner(id)),
        None => app.screen_pick.start(if stroke { STROKE } else { FILL }),
    }
    Ok(Value::Null)
}

/// Follows a picker's pipette press for `owner`; the colour of a held drag or of a release inside
/// the app comes back at once.
pub(crate) fn hold(app: &mut VectorcraftApp, ctx: &egui::Context, owner: impl Hash, gesture: ScreenPickGesture) -> Option<Srgba> {
    if !app.screen_pick.busy() {
        remember_doc(app, ctx);
        remember_owner(ctx, &owner);
    }
    app.screen_pick.hold(ctx, owner, gesture)
}

/// Whether `at`, in the points of the window `ctx` runs a pass for, lies outside that window. A
/// window that reports no size has no outside.
pub(crate) fn outside_window(ctx: &egui::Context, at: egui::Pos2) -> bool {
    let windows = WindowHost::of(ctx);
    windows.screenshot_facts(windows.current()).is_some_and(|facts| {
        let size = facts.size_points;
        !(at.x >= 0.0 && at.y >= 0.0 && at.x < size.x && at.y < size.y)
    })
}

/// The active tool's press was let go at `at`, outside the window: with `held`, the capture starts
/// and the color under the release goes where the tool puts it now ([`settle`]); without, the status
/// line says that this system has no sampler. A release that automation sent captures nothing: the
/// screen shows other apps too.
pub(crate) fn released_outside(app: &mut VectorcraftApp, ctx: &egui::Context, at: egui::Pos2, held: bool) {
    if app.automation_is_acting() {
        app.status("only the person at the computer can sample the screen");
        return;
    }
    if !held {
        app.status(NO_SAMPLER);
        return;
    }
    if app.screen_pick.busy() {
        app.status("the screen color sampler is already open");
        return;
    }
    match app.session.tool_screen_sample(app.view_info()) {
        Ok(target) => {
            app.canvas.screen_sample = Some(target);
            hold(app, ctx, TOOL, ScreenPickGesture::released(at));
            ctx.request_repaint();
        }
        Err(e) => app.status(e.to_string()),
    }
}

/// Runs `paint.sampleColor` with `color` for the press that started the pick. Nothing takes the
/// color once the mesh points or characters it was meant for are no longer the picked ones.
fn give_sample(app: &mut VectorcraftApp, color: &Color) {
    let Some(target) = app.canvas.screen_sample.take() else { return };
    let Some(mut params) = app.session.screen_sample_params(&target) else {
        app.status("The picked mesh points or characters changed while the screen color sampler was open");
        return;
    };
    params["color"] = crate::panels::color_json(color);
    if let Err(e) = app.run("paint.sampleColor", params) {
        app.status(e);
    }
}

/// The color a display sRGB value stands for in `cms`'s working RGB space: it shows as that sRGB
/// value. Components outside 0 to 1 are clamped, and a component that is not a number reads as 0.
pub fn sampled(cms: &Cms, srgb: [f32; 3]) -> Color {
    let [r, g, b] = cms.srgb_to_rgb(srgb.map(|v| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }));
    Color::rgb(r, g, b)
}

/// The color `owner` picked, once. One that arrives while another document is active, or after the
/// document was reverted, is dropped, and the status line says why.
pub(crate) fn take(app: &mut VectorcraftApp, ctx: &egui::Context, owner: impl Hash) -> Option<Srgba> {
    let color = app.screen_pick.take(owner)?;
    let doc = ctx.data(|d| d.get_temp::<Option<(u64, u64)>>(doc_key())).flatten();
    if active_doc(app) != doc {
        app.status(tl!("The active document changed while the screen color sampler was open"));
        return None;
    }
    Some(color)
}

/// Each pass after the UI: runs the pick and settles what finished.
pub(crate) fn tick(app: &mut VectorcraftApp, ctx: &egui::Context) {
    app.screen_pick.tick(ctx, target(ctx));
    settle(app, ctx);
}

/// The capture windows of a running pick; the last thing the app's UI shows in a pass.
pub(crate) fn show(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    ScreenColorPicker::new(&mut app.screen_pick, "VectorCraft").show(ui);
}

/// Applies the fill's, the stroke's and the canvas tool's color, and reports a failed capture. A
/// Color Picker takes its own in its pass ([`crate::dialogs::color_picker::pump`]).
fn settle(app: &mut VectorcraftApp, ctx: &egui::Context) {
    if let Some(c) = take(app, ctx, TOOL) {
        give_sample(app, &sampled(&cms::active(), [c.r, c.g, c.b]));
    }
    for (owner, cmd) in [(FILL, "paint.setFill"), (STROKE, "paint.setStroke")] {
        if let Some(c) = take(app, ctx, owner) {
            let color = crate::panels::color_json(&sampled(&cms::active(), [c.r, c.g, c.b]));
            if let Err(e) = app.run(cmd, json!({ "color": color })) {
                app.status(e);
            }
        }
    }
    if let Some(message) = app.screen_pick.take_status(&ScreenPickerWords::default()) {
        app.status(message.text.as_str().to_owned());
    }
}

#[cfg(test)]
mod tests;
