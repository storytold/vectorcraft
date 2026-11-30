//! Panel bodies: what the dock area ([`crate::panel_docking`]) draws inside a docked, floating or
//! flyout panel.

use craft::ui::contract::{Props as _, Scroll, ShowContainer as _};
use craft::ui::layout_components::Stack;
use egui::Ui;

use crate::state::DockTab;
use crate::{VectorcraftApp, panels};

/// Panel `id`'s contents in the room its group gives it; content taller than the group scrolls in
/// the group's body.
pub(crate) fn panel_body(app: &mut VectorcraftApp, ui: &mut Ui, id: &str) {
    match DockTab::from_id(id) {
        Some(DockTab::Properties) => panels::properties::show(app, ui),
        Some(DockTab::Layers) => panels::layers::show(app, ui),
        Some(DockTab::Libraries) => panels::libraries(app, ui),
        None => {
            // The dock clips the group at its assigned height. Keep the panel's own collection
            // viewport bounded while allowing a form that exceeds that height to scroll.
            let height = ui.available_height();
            Stack::new().id_salt(id).fill().scroll(Scroll::vertical()).show(ui, |ui, _| {
                ui.set_max_height(height);
                panels::show_icon_panel(app, ui, id);
            });
        }
    }
}
