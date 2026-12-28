//! The ArtCraft account in the window: Preferences › ArtCraft Account signs in through the browser, shows the credit
//! balance and signs out. Buying credits, plans and everything else happen on ArtCraft's website, which the page links
//! to.
//!
//! The page starts with the one setting, Use ArtCraft in This App ([`UiState::artcraft`](crate::state::UiState)), which
//! is on by default and applies at once. When enabled, opening the page or Generate Image panel reads the balance
//! for a sign-in saved by this or another Craft app. Startup resumes paid pictures even with ArtCraft off. AI Enlarge in
//! Image Trace ([`crate::ai_enlarge`]) asks here whether somebody is signed in, and its Sign In button opens this page.
//!
//! Window › ArtCraft Library shows the pictures of the signed-in account and places one in the document.
//!
//! Only the person at the keyboard acts here. No command, script, action, plug-in or control request signs anyone in or
//! out, opens ArtCraft's website, changes the setting or opens the library, and a press that automation injected does
//! nothing.
//!
//! The web build has no sign-in: its page leads to the desktop app.

use craft::ui::contract::ShowContainer as _;
use craft::ui::dialog::DialogHost;
use craft::ui::layout_components::Stack;
use egui::Ui;
use serde::{Deserialize, Serialize};

use crate::VectorcraftApp;

#[cfg(not(target_arch = "wasm32"))]
mod desktop;

#[cfg(not(target_arch = "wasm32"))]
pub use desktop::{ArtCraftHost, ListedAccount, OpenPage, Runtime, SharedSignIn, SharedStore};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use desktop::{
    Login, Place, Reach, access, act_from_panel, answers, ask_sign_in, by_person, host, in_use, led_by, library_comes_by_automation,
    library_context_replaced, library_reach, not_read, opened_by_person, panels_begin, panels_drawn, read_after_charge, read_anew, read_when_due,
    relays, saved_login, show_library, signed_out, start_reading, tick,
};
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use desktop::{stand_in, turn};

/// The Preferences page's id (its English title), beside the categories of the engine's preference table.
pub const PAGE: &str = "ArtCraft Account";

/// The label of the page's one setting.
#[cfg(not(target_arch = "wasm32"))]
const USE_ARTCRAFT: &str = tl_later!("Use ArtCraft in This App");

/// Where the desktop app is downloaded. The account crate, which has the other addresses, is not in the web build.
const DESKTOP_APP: &str = "https://getartcraft.com/apps/vectorcraft";

/// What the settings file keeps of the page. A file from before the page reads as on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Use ArtCraft in This App.
    pub on: bool,
    /// Which account this app has seen, so that the page says it once when another Craft app signed in: a short digest
    /// of the account's identifier, and empty while nobody is signed in.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub(crate) known: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self { on: true, known: String::new() }
    }
}

/// Whether the window has the page: always on the web, and on the desktop where the host keeps a sign-in.
pub(crate) fn available(app: &VectorcraftApp) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    return app.services.artcraft.is_some();
    #[cfg(target_arch = "wasm32")]
    {
        let _ = app;
        true
    }
}

/// Whether the ArtCraft Library panel can show pictures here: the host keeps a sign-in, and the person has ArtCraft on.
/// Never on the web.
pub(crate) fn library_in_use(app: &VectorcraftApp) -> bool {
    cfg!(not(target_arch = "wasm32")) && available(app) && app.ui.artcraft.on
}

/// The page's settings, in English, for the command search. The web's page has none.
pub(crate) fn setting_names(app: &VectorcraftApp) -> &'static [&'static str] {
    #[cfg(not(target_arch = "wasm32"))]
    if available(app) {
        return &[USE_ARTCRAFT];
    }
    let _ = app;
    &[]
}

/// Once a frame: nothing on the web.
#[cfg(target_arch = "wasm32")]
pub(crate) fn tick(_app: &mut VectorcraftApp, _ctx: &egui::Context) {}

/// Whether this app uses ArtCraft for the person: not on the web.
#[cfg(target_arch = "wasm32")]
pub(crate) fn in_use(_app: &VectorcraftApp) -> bool {
    false
}

/// Who is signed in: nobody on the web.
#[cfg(target_arch = "wasm32")]
pub(crate) fn access(_app: &VectorcraftApp) -> crate::ai_enlarge::Access {
    crate::ai_enlarge::Access::SignedOut
}

/// Whether nobody is signed in: always on the web.
#[cfg(target_arch = "wasm32")]
pub(crate) fn signed_out(_app: &mut VectorcraftApp) -> bool {
    true
}

/// Starts a sign-in: nothing on the web.
#[cfg(target_arch = "wasm32")]
pub(crate) fn ask_sign_in(_app: &mut VectorcraftApp) {}

/// After the Preferences window's dialogs ran: nothing on the web, which opens none.
#[cfg(target_arch = "wasm32")]
pub(crate) fn answers(_app: &mut VectorcraftApp, _nested: &mut DialogHost, _ctx: &egui::Context) {}

/// Draws the page. `nested` is the Preferences window's dialogs. Returns the page the person asked to go to.
pub(crate) fn page(app: &mut VectorcraftApp, nested: &mut DialogHost, ui: &mut Ui) -> Option<&'static str> {
    let mut go_to = None;
    Stack::new().show(ui, |ui, _| {
        #[cfg(not(target_arch = "wasm32"))]
        {
            go_to = desktop::page(app, nested, ui);
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = (&nested, &mut go_to);
            web_page(app, ui);
        }
    });
    go_to
}

/// The web's page, and what the Generate Image panel shows there: a link to the desktop app.
#[cfg(target_arch = "wasm32")]
pub(crate) fn web_page(app: &mut VectorcraftApp, ui: &mut Ui) {
    use craft::artcraft_ui::{Account, AccountAction, AccountNotices, AccountPage, Installation, SignedOut, WebPage};

    let account = Account::SignedOut(SignedOut::ByChoice);
    let mut notices = AccountNotices::default();
    let asked = AccountPage::new(crate::os_window::name(), &account, Installation::Web, &mut notices).show(ui);
    if asked == Some(AccountAction::Open(WebPage::DesktopApp)) {
        app.open_url(DESKTOP_APP);
    }
}
