//! The callbacks and combined steps that the dialogs and panels of `vectorcraft-ui-dialogs` have the app do.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use craft::host::{PickRequest, Picked};
use craft::ui::dialog::DialogId;
use craft::ui::patterns::form_dialogs::HostedParamDialog;
use serde_json::Value;
use vectorcraft_effects::MapSurface;
use vectorcraft_ui_dialogs::action_insert_menu_item::{Row, RowsKey};
use vectorcraft_ui_dialogs::color_context::OwnerProfiles;
use vectorcraft_ui_dialogs::file_asks::Owner;
use vectorcraft_ui_dialogs::preset_manager::{Detail, ManagerEvent};
use vectorcraft_ui_dialogs::{HostHooks, ThenPath, ThenPicked};

use crate::i18n::{Lang, LangExt};
use crate::{VectorcraftApp, file_asks, io, menus};

impl HostHooks for VectorcraftApp {
    fn ask_files(&mut self, request: PickRequest, owner: Owner, then: ThenPicked) -> Value {
        file_asks::ask(self, request, owner, move |app, picked: Picked| then(app, picked))
    }

    fn with_three_d_fields(&mut self, f: &mut dyn FnMut(&mut HostedParamDialog)) {
        super::three_d::with_fields(self, |dialog| f(dialog));
    }

    fn shown_three_d_surfaces(&self) -> Option<Arc<Vec<MapSurface>>> {
        self.three_d_dialog.as_ref().and_then(|s| s.data.read().ok().and_then(|d| d.surfaces.clone()))
    }

    fn type_paste_conflict_target(&self, command: &str, params: &Value) -> Option<Value> {
        use crate::panels::character::{TYPE_PASTE, type_paste_into};

        (command == TYPE_PASTE).then(|| type_paste_into(params))
    }

    fn save_command_output_named_then(&mut self, id: &str, name: &str, params: Value, then: ThenPath) -> Result<Value, String> {
        io::export::save_command_output_named(self, id, name, params, move |app, path| then(app, path))
    }

    fn insertable_rows(&self) -> Vec<Row> {
        insertable_rows(crate::i18n::current(), self.session.prefs.font_names_in_english, &menus::Listed::of(self))
    }

    fn insertable_rows_key(&self) -> RowsKey {
        let db = vectorcraft_text::FontDb::global();
        // Read before building, as the Font menu does: fonts that load meanwhile build the rows again.
        let (cataloged, generation) = (db.installed_fonts_ready(), db.generation());
        (
            crate::i18n::current().code(),
            menus::plugin_revision(),
            self.session.prefs.font_names_in_english,
            generation,
            cataloged,
            super::proof_setup::saved_revision(),
            {
                let mut h = DefaultHasher::new();
                menus::Listed::of(self).hash(&mut h);
                h.finish()
            },
        )
    }

    fn bind_color_dialog(&mut self, id: DialogId, owner: u64, profiles: OwnerProfiles) {
        self.color_dialogs.bind(id, owner, profiles);
    }

    fn print_preset_detail(&self, name: &str) -> Vec<Detail> {
        super::print_presets::detail(self, name)
    }

    fn run_print_preset(&mut self, event: &ManagerEvent, current: &str) -> Result<Option<String>, String> {
        super::print_presets::run(self, event, current)
    }

    fn page_reference_origin(&mut self) -> Value {
        crate::panels::transform::page_reference_origin(self)
    }
}

/// The rows of Insert Menu Item in `lang`, for menus that name fonts in English when `english_names` is set and list the `listed`
/// names.
pub(crate) fn insertable_rows(lang: Lang, english_names: bool, listed: &menus::Listed) -> Vec<Row> {
    menus::insertable_items(english_names, listed)
        .into_iter()
        .map(|item| {
            let english = item.path.iter().chain(std::iter::once(&item.label)).map(String::as_str).collect::<Vec<_>>().join(" › ");
            let shown = item.shown(lang);
            Row::new(item.command, item.params, &english, shown)
        })
        .collect()
}
