//! The options of an add-on tool that a panel holds, as `tool.options` and a double-click on the tool's button show
//! them: the panel comes into view and the first of the tool's options takes the keyboard focus, which scrolls it into
//! view. The Window menu and the add-ons' menu items show the same panels and leave the focus where it is.

use craft::ui::runtime::focus::FocusRequest;
use egui::{Ui, ViewportCommand, ViewportId};
use serde_json::Value;

use crate::{VectorcraftApp, panel_docking};

/// A request for the keyboard focus that the first option of a tool takes once its panel is drawn.
#[derive(Debug)]
pub(crate) struct OptionsFocus {
    /// The tool whose options were asked for.
    tool: &'static str,
    /// The panel that holds them.
    panel: &'static str,
    /// The frame the open flyout of the panel was first drawn in ([`crate::panels::properties::field_ready`]).
    flyout_frame: Option<u64>,
}

impl OptionsFocus {
    /// Whether the request waits for `panel`.
    pub(crate) fn is_for(&self, panel: &str) -> bool {
        self.panel == panel
    }
}

/// Brings `panel` into view ([`panel_docking::reveal_panel`]) and asks for the keyboard focus on the first option of
/// `tool` in it. With no document open the panel has no options to focus.
pub(crate) fn show(app: &mut VectorcraftApp, tool: &'static str, panel: &'static str) -> Result<Value, String> {
    // A refused command must not leave an earlier request waiting for its panel.
    app.addon_panels.options_focus = None;
    let shown = panel_docking::reveal_panel(app, panel)?;
    if app.session.active().is_some() {
        app.addon_panels.options_focus = Some(OptionsFocus { tool, panel, flyout_frame: None });
        // The panel can be drawn already in this pass.
        if let Some(ctx) = &app.ui_ctx {
            ctx.request_repaint();
        }
    }
    Ok(shown)
}

/// The request for the first option of `tool`, given once: the body of the panel that holds it calls this in each pass
/// that draws it.
pub(crate) fn take(app: &mut VectorcraftApp, ui: &Ui, tool: &str) -> Option<FocusRequest> {
    let open = app.ui.open_panel.as_deref();
    let request = app.addon_panels.options_focus.as_mut().filter(|request| request.tool == tool)?;
    let in_flyout = open == Some(request.panel);
    if !crate::panels::properties::field_ready(ui, in_flyout, &mut request.flyout_frame) {
        return None;
    }
    app.addon_panels.options_focus = None;
    focus_main_window(ui.ctx());
    Some(FocusRequest::Take)
}

/// Gives the main window the keyboard when it draws the panel and another window of the app has it, such as the floating
/// Tools panel that was clicked. A panel in a window of its own is raised with the keyboard when it is revealed, and
/// while another app is in front its windows keep the keyboard.
fn focus_main_window(ctx: &egui::Context) {
    let elsewhere = |input: &egui::InputState| input.raw.viewports.iter().any(|(id, info)| *id != ViewportId::ROOT && info.focused == Some(true));
    if ctx.viewport_id() == ViewportId::ROOT && ctx.input(elsewhere) {
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
    }
}

/// Drops a request that the panel cannot meet as the pass left it, out of view or with no document open, so the panel
/// does not take the focus later. The layout changes of the pass's commands apply before this. A panel hidden by Tab or
/// Shift+Tab that a command of the pass showed comes into view in the next pass, and its request waits for that.
pub(crate) fn drop_unmet(app: &mut VectorcraftApp) {
    let Some(request) = &app.addon_panels.options_focus else { return };
    if app.session.active().is_none() || !panel_docking::panel_body_expected(app, request.panel) {
        app.addon_panels.options_focus = None;
    }
}
