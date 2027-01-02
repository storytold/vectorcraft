//! What panels show in pop-ups: the Control bar's and Properties panel's links and Fill/Stroke chips.
//!
//! A panel's menu sets what the docked or floating panel shows. A pop-up draws the same body inside
//! [`show`], which puts the pop-ups' own settings in place while the body runs. The options that Hide
//! Options and similar rows take away always show there. The Swatches and Graphic Styles pop-ups keep
//! a view of their own, which [`menu_button`] changes with the commands [`command`] marks `popup`.

use std::collections::BTreeSet;
use std::mem::swap;

use craft::behavior::IconId;
use craft::keymap::CommandRef;
use craft::ui::buttons::IconButton;
use craft::ui::contract::{PopupKind, Props as _, Show as _, ShowContainer as _, Trigger};
use craft::ui::menu::{Menu, PanelMenu, PanelRow};
use egui::Ui;
use serde_json::{Value, json};

use super::{graphic_styles, stroke, swatches};
use crate::{UiState, VectorcraftApp};

/// The pop-ups' settings ([`UiState::popup_views`]). Not saved, as the panels' own are not; the Swatches pop-up's Show
/// Recent Colors is saved apart ([`UiState::swatches_popup_show_recent_colors`]).
#[derive(Clone, Debug, Default)]
pub(crate) struct PopupViews {
    hidden_parts: BTreeSet<&'static str>,
    hide_character_options: bool,
    character_font_height: bool,
    snap_to_glyph_options: bool,
    snap_to_glyph_reveal: bool,
    hide_paragraph_options: bool,
    hide_transparency_thumbs: bool,
    hide_transparency_options: bool,
    stroke: stroke::PopupView,
    pub(crate) swatches: swatches::PopupView,
    pub(crate) graphic_styles: graphic_styles::PopupView,
}

impl PopupViews {
    /// Drops what the pop-ups keep about the closed document `uid`.
    pub(crate) fn forget_document(&mut self, uid: u64) {
        self.stroke.forget_document(uid);
    }
}

/// Exchanges the panels' settings with the pop-ups'.
fn exchange(ui: &mut UiState) {
    let popup = &mut ui.popup_views;
    swap(&mut popup.hidden_parts, &mut ui.hidden_parts);
    swap(&mut popup.hide_character_options, &mut ui.character_hide_options);
    swap(&mut popup.character_font_height, &mut ui.character_font_height);
    swap(&mut popup.snap_to_glyph_options, &mut ui.snap_to_glyph_options);
    swap(&mut popup.snap_to_glyph_reveal, &mut ui.snap_to_glyph_reveal);
    swap(&mut popup.hide_paragraph_options, &mut ui.paragraph_hide_options);
    swap(&mut popup.hide_transparency_thumbs, &mut ui.transparency_panel.hide_thumbs);
    swap(&mut popup.hide_transparency_options, &mut ui.transparency_panel.hide_options);
    popup.stroke.exchange(&mut ui.stroke_panel);
    popup.swatches.exchange(&mut ui.swatches_view, &mut ui.swatches_panel);
    swap(&mut ui.swatches_popup_show_recent_colors, &mut ui.swatches_show_recent_colors);
    popup.graphic_styles.exchange(&mut ui.graphic_styles_view, &mut ui.graphic_styles_panel);
}

/// Runs `work` with the pop-ups' settings in place of the panels'.
pub(crate) fn with<R>(app: &mut VectorcraftApp, work: impl FnOnce(&mut VectorcraftApp) -> R) -> R {
    struct RestorePanelView<'a>(&'a mut VectorcraftApp);

    impl Drop for RestorePanelView<'_> {
        fn drop(&mut self) {
            exchange(&mut self.0.ui);
        }
    }

    exchange(&mut app.ui);
    let scope = RestorePanelView(app);
    work(&mut *scope.0)
}

/// Draws the panel `body` in a pop-up.
pub(crate) fn show(app: &mut VectorcraftApp, ui: &mut Ui, body: impl FnOnce(&mut VectorcraftApp, &mut Ui)) {
    with(app, |app| body(app, ui));
}

/// `command` as a pop-up's menu fires it, for the pop-ups' view instead of the panel's.
pub(crate) fn command(mut command: CommandRef) -> CommandRef {
    match &mut command.params {
        Value::Object(params) => {
            params.insert("popup".into(), json!(true));
        }
        params => *params = json!({"popup": true}),
    }
    command
}

/// Runs a command's `work` with the pop-ups' settings in place when its optional param `popup` is true, else with the
/// panels'. A `popup` that is not true, false or null is an error, and `work` does not run.
pub(crate) fn run<R>(app: &mut VectorcraftApp, params: &Value, work: impl FnOnce(&mut VectorcraftApp) -> R) -> Result<R, String> {
    Ok(if crate::menus::opt_bool(params, "popup")? == Some(true) { with(app, work) } else { work(app) })
}

/// The Panel menu button of a pop-up, with the menu `rows`.
pub(crate) fn menu_button(ui: &mut Ui, rows: impl Fn() -> Vec<PanelRow>) {
    let button = IconButton::new(IconId::new("menu")).label(tl!("Panel menu")).popup(PopupKind::Menu).show(ui).response;
    Menu::new(tl!("Panel menu")).opened_by(&button, Trigger::Click).show(ui, |ui, _| {
        PanelMenu::new(rows(), Vec::new()).show(ui);
    });
}

#[cfg(test)]
mod tests;
