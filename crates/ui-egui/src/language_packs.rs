//! Language packs in the window (#4936): Preferences › Language Packs lists the packs that spell-check, and in some
//! languages hyphenate, languages other than English, with Install and Remove, and the missing-pack bar over the canvas
//! offers the pack for a language the document's type is in. The engine does the work ([`vectorcraft_engine::packs`]):
//! installs run on its thread, and the buttons go through `proof.installPack`, `proof.removePack` and
//! `proof.packs {refresh}`, as an agent's would.
//!
//! The one step no command takes is turning on the font store's downloading (RFC-0011): the person's own click on
//! Install, Get Language Pack or Refresh List is their consent, and it turns downloading on for every Craft app. A
//! click the control channel injected never does; an agent can install once the person has turned it on.
//!
//! The web build has no font store yet (storytold/craft-libs#745): the page says so and the bar never shows.

#[cfg(target_arch = "wasm32")]
use craft::theme::variant::Tone;
use craft::ui::contract::{Show as _, ShowContainer as _};
use craft::ui::display::Text;
use craft::ui::layout_components::Stack;
#[cfg(target_arch = "wasm32")]
use craft::ui::notices::Notice;
use egui::Ui;

use crate::VectorcraftApp;

#[cfg(not(target_arch = "wasm32"))]
mod desktop;

#[cfg(not(target_arch = "wasm32"))]
pub use desktop::Runtime;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use desktop::{bar, tick};

/// The Preferences page's id (its English title), beside the categories of the engine's preference table.
pub const PAGE: &str = "Language Packs";

/// The page's controls apart from the languages it lists, in English: Refresh List where the page can install packs.
pub(crate) fn setting_names() -> &'static [&'static str] {
    #[cfg(not(target_arch = "wasm32"))]
    if vectorcraft_engine::packs::backend().is_some() {
        return &[tl_later!("Refresh List")];
    }
    &[]
}

/// Once a frame: nothing on the web.
#[cfg(target_arch = "wasm32")]
pub(crate) fn tick(_app: &mut VectorcraftApp, _ctx: &egui::Context) {}

/// The missing-pack bar: never on the web, which can't install packs.
#[cfg(target_arch = "wasm32")]
pub(crate) fn bar(_app: &mut VectorcraftApp, _ui: &mut Ui, _area: egui::Rect) {}

/// Preferences › Language Packs: what packs are, then (on the desktop) whether downloading is on, the installed packs
/// with Remove, and the packs of the list with Install, each with its progress or its last failure.
pub(crate) fn page(app: &mut VectorcraftApp, ui: &mut Ui) {
    Stack::new().show(ui, |ui, _| {
        Text::new(tl!(
            "Language packs add spelling for languages other than English, and hyphenation for some of them. They are shared with the other Craft apps."
        ))
        .show(ui);
        #[cfg(target_arch = "wasm32")]
        {
            let _ = &app;
            Notice::new(Tone::Info, tl!("Language packs can't be installed in the browser yet: only English is spell-checked here.")).show(ui);
        }
        #[cfg(not(target_arch = "wasm32"))]
        desktop::page(app, ui);
    });
}
