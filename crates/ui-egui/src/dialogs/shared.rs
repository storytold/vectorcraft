//! The app as the dialogs of `vectorcraft-ui-dialogs` see it.

use std::borrow::Cow;

use craft::color_ui::ui::ColorPickerDialog;
use craft::ui::dialog::DialogId;
use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_engine::Session;
use vectorcraft_ui_dialogs::host::{HeldHost, Holds, Record};
use vectorcraft_ui_dialogs::{HostApp, OpenDialogs, i18n::Catalog};

use crate::VectorcraftApp;
use crate::addons::dialogs::with_opening_artboard;
use crate::i18n::{self, Lang, LangExt as _};

/// Gives the dialogs of `vectorcraft-ui-dialogs` this crate's language catalogs.
pub(crate) fn install_catalogs() {
    vectorcraft_ui_dialogs::i18n::install(&Catalogs);
}

/// The interface's language catalogs ([`crate::i18n`]).
struct Catalogs;

impl Catalog for Catalogs {
    fn current(&self) -> Lang {
        i18n::current()
    }

    fn code(&self, lang: Lang) -> &'static str {
        lang.code()
    }

    fn tr<'a>(&self, lang: Lang, s: &'a str) -> &'a str {
        i18n::tr(lang, s)
    }

    fn tr_ctx<'a>(&self, lang: Lang, context: &str, s: &'a str) -> &'a str {
        i18n::tr_ctx(lang, context, s)
    }

    fn message(&self, lang: Lang, s: &str) -> String {
        i18n::message(lang, s)
    }

    fn msg(&self, s: &str) -> String {
        i18n::msg(s)
    }

    fn reason(&self, why: &str) -> String {
        i18n::reason(why)
    }

    fn trn(&self, lang: Lang, n: u64, one: &str, other: &str) -> String {
        i18n::trn(lang, n, one, other)
    }

    fn effect_name(&self, lang: Lang, id: &str) -> Option<String> {
        i18n::effect_name(lang, id)
    }

    fn numbered_label<'a>(&self, lang: Lang, s: &'a str) -> Cow<'a, str> {
        i18n::numbered_label(lang, s)
    }

    fn in_language(&self, lang: Lang, f: &mut dyn FnMut()) {
        i18n::in_language(lang, f);
    }
}

impl HeldHost for VectorcraftApp {
    fn ui_ctx(&self) -> Option<egui::Context> {
        self.ui_ctx.clone()
    }

    fn reopened(&self, id: DialogId) -> bool {
        self.held.reopened(id)
    }

    fn retire_other_contexts(&mut self) {
        super::host::retire_other_contexts(self);
    }

    fn refusal(&mut self, id: DialogId, why: String) -> String {
        self.refusal(id, why)
    }
}

impl Holds for VectorcraftApp {
    fn hold(&mut self, record: Record<Self>) {
        self.held.hold(record);
    }
}

impl HostApp for VectorcraftApp {
    fn session(&self) -> &Session {
        &self.session
    }

    fn session_mut(&mut self) -> &mut Session {
        &mut self.session
    }

    fn open_dialogs(&self) -> &OpenDialogs {
        &self.object_dialogs.shared
    }

    fn open_dialogs_mut(&mut self) -> &mut OpenDialogs {
        &mut self.object_dialogs.shared
    }

    fn set_guides_visible(&mut self, visible: bool) -> bool {
        let was_visible = std::mem::replace(&mut self.ui.view.guides, visible);
        if !visible {
            crate::menus::run::deselect_hidden_guides(self);
        }
        was_visible
    }

    fn run(&mut self, id: &str, params: Value) -> Result<Value, String> {
        self.run(id, params)
    }

    fn set_status(&mut self, text: String) {
        self.status(text);
    }

    fn begin_interaction(&mut self, label: &str) -> Result<(), String> {
        self.begin_interaction(label)
    }

    fn keep_typing(&mut self) -> Result<(), String> {
        self.keep_typing()
    }

    fn preview_on_opening_artboard(&mut self, cmd: &str, params: &Value) -> vectorcraft_engine::Result<Value> {
        with_opening_artboard(self, cmd, |app| app.session.preview(cmd, params))
    }

    fn run_on_opening_artboard(&mut self, cmd: &str, params: Value) -> Result<Value, String> {
        with_opening_artboard(self, cmd, |app| app.run(cmd, params))
    }

    fn show_answer(&mut self, cmd: &str, answer: &Value) {
        if let Some(warnings) = crate::panels::command_warnings(answer) {
            self.status_with_command_warnings(&warnings);
        }
        crate::plugin_runs::show_notice(self, cmd, answer);
    }

    fn status_with_warnings(&mut self, text: String, answer: &Value) {
        let warnings = crate::io::notes_of(answer);
        let parts: Vec<&str> = std::iter::once(text.as_str()).chain(warnings.iter().map(String::as_str)).collect();
        self.status_with_command_warnings(&parts);
    }

    fn save_command_output(&mut self, cmd: &str, name: &str, params: Value) -> Result<Value, String> {
        crate::io::save_command_output_named(self, cmd, name, params, |_, path| Ok(json!({ "path": path })))
    }

    fn tell(&mut self, message: &str, detail: &str) {
        super::confirm::tell(self, message, detail);
    }

    fn open_url(&mut self, url: &str) {
        self.open_url(url);
    }

    fn refuse_automation(&self, id: &str) -> Result<(), String> {
        self.refuse_automation(id)
    }

    fn selection_bounds(&mut self) -> Option<Rect> {
        self.selection_bounds()
    }

    fn preview_canvas(&self) -> Option<egui::Id> {
        super::host::preview_canvas(self)
    }

    fn with_picker_swatches(&self, picker: ColorPickerDialog) -> ColorPickerDialog {
        super::color_picker::with_screen_swatches(self, picker)
    }

    fn open_simplify_options(&mut self, tolerance: f64) {
        super::path_ops::open_simplify(self, tolerance);
    }

    fn hold_shared(&mut self, record: Record<dyn HostApp>) {
        let Record { id, context, mut drain, cancel } = record;
        self.held.hold(Record {
            id,
            context,
            drain: Box::new(move |app| drain(app)),
            cancel: cancel.map(|cancel| -> super::host::Cancel { Box::new(move |app| cancel(app)) }),
        });
    }
}
