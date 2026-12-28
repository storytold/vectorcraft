//! Window › Generate Image: makes a picture from a description with ArtCraft credits and places it in the drawing.
//!
//! The panel shows the price before the person presses Generate, and one press sends one request. The picture is a file on
//! this computer before it is placed, so closing the panel, the drawing or the app does not lose it. Only the description
//! and the chosen settings are sent, never the drawing.
//!
//! Only the person at the keyboard makes, places or answers for a picture. `window.panel` shows and hides the panel, and
//! no command, script, action, plug-in or control request presses anything in it. `ui.find` does not describe its
//! controls, which hold the descriptions.
//!
//! The panel uses the account of Preferences › ArtCraft Account ([`crate::artcraft_account`]) and goes with its setting.
//! Turning the setting off stops a request that has not gone out. Pictures that were paid for are still finished, also
//! after the next start, and the status bar tells what came of them.
//! The web build makes no pictures: the panel leads to the desktop app.

use egui::Ui;

use crate::VectorcraftApp;

#[cfg(not(target_arch = "wasm32"))]
mod convert;
#[cfg(not(target_arch = "wasm32"))]
mod desktop;
#[cfg(not(target_arch = "wasm32"))]
mod place;

#[cfg(not(target_arch = "wasm32"))]
pub use desktop::Runtime;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use desktop::tests::open_sample;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use desktop::{
    asks_to_quit, context_replaced, finishing, forbid, forget_description, forget_pictures, hidden_in, leaves_visible, permission, pump, read_again,
    tick, turn_off, unfinished,
};

/// The panel's id.
pub const ID: &str = "generateImage";

/// Whether the Window menu and the command search list the panel: always on the web, and on the desktop while the app uses
/// ArtCraft.
pub(crate) fn listed(app: &VectorcraftApp) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    return crate::artcraft_account::host(app).is_some();
    #[cfg(target_arch = "wasm32")]
    crate::artcraft_account::available(app)
}

/// Draws the panel.
pub(crate) fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    #[cfg(not(target_arch = "wasm32"))]
    desktop::show(app, ui);
    #[cfg(target_arch = "wasm32")]
    {
        use craft::ui::contract::{Props as _, ShowContainer as _};
        craft::ui::sections::Panel::new(tl!("Generate Image")).id_salt("generate image").show(ui, |ui, _| {
            crate::artcraft_account::web_page(app, ui);
        });
    }
}
