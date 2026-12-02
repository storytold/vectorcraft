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
        None if matches!(
            id,
            "align"
                | "attributes"
                | "blend"
                | "character"
                | "color"
                | "docInfo"
                | "magicWand"
                | "openType"
                | "paragraph"
                | "pathfinder"
                | "patternOptions"
                | "stroke"
                | "tabs"
                | "transform"
                | "transparency"
        ) =>
        {
            // These panels lay out forms. Collection panels own their scrolling viewport
            // and reserve their own footer outside it.
            Stack::new().id_salt(id).fill().scroll(Scroll::vertical()).show(ui, |ui, _| panels::show_icon_panel(app, ui, id));
        }
        None => panels::show_icon_panel(app, ui, id),
    }
}
