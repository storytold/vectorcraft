//! The Free Transform widget (#598): while the Free Transform tool is active, a small floating box
//! at the canvas's top left with Constrain (as holding Shift: proportional scaling, moves and
//! rotations in steps, and Free Distort corners kept on their diagonal) over the tool's three modes,
//! Free Transform, Perspective Distort and Free Distort. It sets the tool's options through `tool.setOption` (`constrain`, `mode`), as agents
//! do; the modifier keys keep working while dragging. The Contextual Task Bar shows the same buttons under the selection.
//! Constrained rotation uses the step set by `rotationShiftStep`.

use craft::behavior::IconId;
use craft::ui::bars::{Bar, BarKind};
use craft::ui::buttons::ToggleButton;
use craft::ui::canvas::CanvasSpace;
use craft::ui::contract::overlay::Overlay;
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::Divider;
use craft::ui::popover::Popover;
use craft::ui::runtime::env::Env;
use craft::ui::style::SurfaceKind;
use egui::{Ui, Vec2};
use serde_json::{Value, json};
use std::num::NonZeroU8;

use crate::VectorcraftApp;

/// The tool the widget belongs to.
const TOOL: &str = "freeTransform";

/// The tool's modes as its `mode` option names them, with their icons and tooltips.
fn modes() -> [(&'static str, &'static str, &'static str); 3] {
    [
        ("free", "dc-free-transform", tl!("Free Transform")),
        ("perspective", "dc-perspective", tl!("Perspective Distort")),
        ("distort", "dc-free-distort", tl!("Free Distort")),
    ]
}

/// The tool's mode and whether Constrain is on, while the Free Transform tool is active.
pub(crate) fn options(app: &VectorcraftApp) -> Option<(String, bool)> {
    if app.session.tool_id() != TOOL {
        return None;
    }
    let opts = app.session.tool_options();
    Some((opts["mode"].as_str().unwrap_or("free").to_owned(), opts["constrain"].as_bool().unwrap_or(false)))
}

/// The Constrain button, on while `on`: returns the value a click asks for. Constrain shapes what the Free Transform
/// and Free Distort modes do, so it is dimmed while `mode` is Perspective Distort.
pub(crate) fn constrain_toggle(ui: &mut Ui, on: bool, mode: &str) -> Option<bool> {
    ToggleButton::new(tl!("Constrain"), Bind::given(on))
        .icon(IconId::new("link"))
        .icon_only()
        .tooltip(tl!("Constrain"))
        .enabled(mode != "perspective")
        .show(ui)
        .events
        .committed()
        .copied()
}

/// The buttons of the tool's three modes, the one of `mode` on: returns the mode a click asks for.
pub(crate) fn mode_buttons(ui: &mut Ui, mode: &str) -> Option<&'static str> {
    let mut picked = None;
    for (name, icon, tip) in modes() {
        let button = ToggleButton::new(tip, Bind::given(mode == name)).icon(IconId::new(icon)).icon_only().tooltip(tip).show(ui);
        // A click on the mode that is on turns it off in the button; the option stays.
        if button.events.committed() == Some(&true) && mode != name {
            picked = Some(name);
        }
    }
    picked
}

/// Show the widget at the top left of the canvas while the Free Transform tool is active. Returns the widget's rect on
/// screen when it showed.
pub(crate) fn show(app: &mut VectorcraftApp, ui: &mut Ui, space: &CanvasSpace) -> Option<egui::Rect> {
    let (mode, constrain) = options(app)?;
    let canvas = crate::canvas::clear_of_scroll_bars(app, ui, space.view.rect);
    // A canvas this small has no room for the toolbar.
    if !canvas.is_positive() {
        return None;
    }
    let at = canvas.min + Vec2::splat(Env::of(ui).tokens.space.gap.section);
    let mut set: Option<(&str, Value)> = None;
    let mut shown_at = None;
    let _ = Popover::new(tl!("Free Transform"), Bind::given(true))
        .content_surface()
        .overlay(|_| Overlay::floating().modeless().bounds(canvas).placed_at(at))
        .show(ui, |ui, _| {
            let bar = Bar::new(tl!("Free Transform"), BarKind::Tool).surface(SurfaceKind::Floating).rows(NonZeroU8::MIN.saturating_add(3)).show(
                ui,
                |ui, _| {
                    if let Some(on) = constrain_toggle(ui, constrain, &mode) {
                        set = Some(("constrain", json!(on)));
                    }
                    let _ = Divider::horizontal().show(ui);
                    if let Some(picked) = mode_buttons(ui, &mode) {
                        set = Some(("mode", json!(picked)));
                    }
                },
            );
            shown_at = Some(bar.output.response.rect);
        });
    if let Some((key, value)) = set
        && let Err(e) = app.run("tool.setOption", json!({ "key": key, "value": value }))
    {
        app.status(e);
    }
    shown_at
}
