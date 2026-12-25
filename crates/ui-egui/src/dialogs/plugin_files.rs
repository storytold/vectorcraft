//! The file rows of a plug-in filter's dialog, or of the dialog of a plug-in's command: a parameter
//! of type `file` shows the files a person chose for the run, a button that asks for them in the
//! app's own file dialog, and Clear.
//!
//! [`FileRows`] holds the open files while the dialog is open, for the installation of the plug-in
//! that was there when it opened. A row's value is only the list of names it shows, never a path or
//! an open file. OK hands the files to the run it starts ([`FileRows::for_run`]) and to no other one.
//!
//! Only the person at the keyboard chooses files and starts a run with them: a control request and
//! its injected input can do neither.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use craft::host::{PickRequest, Picked};
use craft::theme::variant::Tone;
use craft::ui::buttons::Button;
use craft::ui::contract::{Politeness, Props as _, Show as _, ShowContainer as _};
use craft::ui::dialog::DialogId;
use craft::ui::display::{Elide, Shade, Text};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::notices::{Notice, NoticeLayout};
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param};
use craft::ui::runtime::env::Label;
use serde_json::{Map, Value, json};
use vectorcraft_engine::cmd::plugin_files::PickError;
use vectorcraft_plugins::manifest::ParamSpec;
use vectorcraft_plugins::picked::{PickedFile, PickedFiles, shown_name};
use vectorcraft_plugins::{Manifest, Plugin, permissions, registry};

use crate::VectorcraftApp;
use crate::file_asks::{self, Owner};
use crate::i18n::{LangExt as _, fmt};

/// The requests of a row's buttons, each followed by the row's key.
const CHOOSE: &str = "files.choose:";
const CLEAR: &str = "files.clear:";

/// The field, followed by a row's key, that says why the files last chosen for the row were refused.
const REFUSED: &str = "__files:";

/// Most file names a row lists.
const LISTED: usize = 5;

/// The row of file parameter `key`, which holds several files or one.
pub(super) fn row(key: &str, name: Label, several: bool) -> Param {
    let owned = key.to_owned();
    Param::custom(key, name, move |ui, fields, cx| {
        let names = listed(fields.get(&owned));
        let refused = fields.text(&format!("{REFUSED}{owned}")).map(str::to_owned);
        let mut pressed = None;
        let shown = Stack::new().show(ui, |ui, _| {
            Row::new().show(ui, |ui, _| {
                let choose = if several { tl!("Choose Files…") } else { tl!("Choose File…") };
                if Button::new(choose).id_salt((CHOOSE, owned.as_str())).show(ui).clicks > 0 {
                    pressed = Some(CHOOSE);
                }
                if !names.is_empty() && Button::new(tl!("Clear")).id_salt((CLEAR, owned.as_str())).show(ui).clicks > 0 {
                    pressed = Some(CLEAR);
                }
            });
            for name in names.iter().take(LISTED) {
                Text::new(name.clone()).elide(Elide::Middle).show(ui);
            }
            if let Some(more) = names.len().checked_sub(LISTED).filter(|more| *more > 0) {
                Text::new(fmt(tl!("and {n} more"), &[("n", &more.to_string())])).shade(Shade::Muted).show(ui);
            }
            if let Some(why) = &refused {
                Notice::new(Tone::Bad, why.clone()).layout(NoticeLayout::Inline).announce(Politeness::Assertive).show(ui);
            }
        });
        if let Some(action) = pressed {
            cx.request_action(format!("{action}{owned}"));
        }
        shown.output
    })
    .opens_with(FieldValue::Json(json!([])))
    .on_set(set_from_outside)
}

/// The names a row's value lists.
fn listed(value: Option<&FieldValue>) -> Vec<String> {
    match value {
        Some(FieldValue::Json(Value::Array(names))) => names.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
        _ => Vec::new(),
    }
}

/// A value set from outside the row (`ui.dialog.set`): only the empty list, which clears the row.
fn set_from_outside(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    if value.as_array().is_none_or(|names| !names.is_empty()) {
        return Err(format!("`{key}`: a person chooses its files in the dialog; only [] can be set, which clears them"));
    }
    fields.set(key, FieldValue::Json(value));
    Ok(())
}

/// What the row or the status bar says when automation asks for files or for a run with them.
fn person_only() -> &'static str {
    tl!("Only the person at the keyboard can choose files for a plug-in and run it with them")
}

/// What a row says where plug-ins read no files (the web).
fn unsupported() -> &'static str {
    tl!("Plug-ins can't read files here")
}

/// The files chosen in one open dialog.
pub(crate) struct FileRows {
    /// Which opening of a dialog this is: a dialog's id is used again by the next one of its plug-in.
    opened: u64,
    /// The installation of the plug-in the files are for ([`Plugin::serial`]).
    serial: u64,
    /// The manifest the dialog's rows come from: a command's own for a command's dialog.
    manifest: Box<Manifest>,
    /// Each file with the key of its row, in the order they were chosen.
    picked: Vec<(String, Arc<PickedFile>)>,
}

impl FileRows {
    /// The rows of a dialog for `plugin` with the parameters of `manifest`, or `None` when none is a
    /// file.
    pub(super) fn new(plugin: &Plugin, manifest: &Manifest) -> Option<Self> {
        static OPENED: AtomicU64 = AtomicU64::new(0);
        manifest.file_params().next()?;
        let opened = OPENED.fetch_add(1, Ordering::Relaxed);
        Some(FileRows { opened, serial: plugin.serial(), manifest: Box::new(manifest.clone()), picked: Vec::new() })
    }

    /// Which opening of a dialog this is.
    pub(super) fn opened(&self) -> u64 {
        self.opened
    }

    /// The plug-in the dialog opened for, while that very installation is there.
    pub(super) fn plugin(&self) -> Option<Arc<Plugin>> {
        registry::get(&self.manifest.id).filter(|p| p.serial() == self.serial)
    }

    /// The names row `key` shows for its files.
    fn names(&self, key: &str) -> Value {
        self.picked.iter().filter(|(k, _)| k == key).map(|(_, file)| file.name()).collect()
    }

    /// Drops the files of each row whose value no longer lists them (Reset, or a set from outside),
    /// so the files a run gets are the ones the dialog shows.
    pub(super) fn follow(&mut self, app: &VectorcraftApp, id: DialogId, values: &Map<String, Value>) {
        let changed: Vec<String> = self.manifest.file_params().filter(|key| values.get(*key) != Some(&self.names(key))).map(str::to_owned).collect();
        for key in changed {
            self.put(app, id, &key, Vec::new());
        }
    }

    /// Makes `files` the files of row `key` of dialog `id`, in place of the ones it had.
    fn put(&mut self, app: &VectorcraftApp, id: DialogId, key: &str, files: Vec<Arc<PickedFile>>) {
        self.picked.retain(|(k, _)| k != key);
        self.picked.extend(files.into_iter().map(|file| (key.to_owned(), file)));
        let names = self.names(key);
        with_dialog(app, id, |d| {
            d.set_field(key, FieldValue::Json(names));
            d.clear_field(&format!("{REFUSED}{key}"));
        });
    }

    /// Does what the rows' buttons asked for in dialog `id`.
    pub(super) fn act(&mut self, app: &mut VectorcraftApp, id: DialogId, actions: &[String]) {
        for action in actions {
            if let Some(key) = action.strip_prefix(CLEAR) {
                self.put(app, id, key, Vec::new());
            } else if let Some(key) = action.strip_prefix(CHOOSE) {
                self.choose(app, id, key);
            }
        }
    }

    /// Asks the person for the files of row `key`. The row keeps the files it has until they answer,
    /// and when they cancel.
    fn choose(&self, app: &mut VectorcraftApp, id: DialogId, key: &str) {
        if app.automation_asked() {
            app.status(person_only());
            return;
        }
        if crate::io::is_web(app) || crate::plugin_runs::in_workers(app) {
            refuse(app, id, key, unsupported().into());
            return;
        }
        if app.file_asks.asking() {
            app.status(file_asks::busy());
            return;
        }
        let spec = self.manifest.params.iter().find(|(k, _)| k == key).map(|(_, p)| &p.spec);
        let (Some(ParamSpec::File { extensions, max_files }), Some(plugin)) = (spec, self.plugin()) else { return };
        let (max, several) = (*max_files, *max_files > 1);
        let who = permissions::display_text(&plugin.manifest().shown_name(crate::i18n::current().code()), permissions::MAX_SHOWN_NAME);
        let title = if several { tl!("Choose the files “{name}” may read") } else { tl!("Choose the file “{name}” may read") };
        let request = if several { PickRequest::open_many(PURPOSE) } else { PickRequest::open(PURPOSE) };
        let mut request = request.title(fmt(title, &[("name", &who)]));
        if !extensions.is_empty() {
            let offered: Vec<&str> = extensions.iter().map(String::as_str).collect();
            request = request.filter(offered.join(", ").to_uppercase(), &offered);
        }
        let (opened, key) = (self.opened, key.to_owned());
        let current = move |app: &VectorcraftApp| app.plugin_dialog.as_ref().is_some_and(|d| d.files(opened).is_some_and(|f| f.plugin().is_some()));
        file_asks::ask_while(app, request, Owner::Free, current, move |app, picked| {
            let chosen = match picked {
                Picked::Paths(paths) => open_all(app, max, &paths),
                Picked::Failed(why) => Err(why),
                Picked::Contents(_) => Err(unsupported().into()),
                _ => return Ok(Value::Null),
            };
            answered(app, opened, &key, chosen);
            Ok(Value::Null)
        });
    }

    /// The files of the run that OK starts with `values`, whose file rows are emptied: the run is
    /// given the files themselves. A row that is hidden gives none. `None`: the run gets no file.
    pub(super) fn for_run(&self, app: &VectorcraftApp, values: &mut Map<String, Value>) -> Result<Option<Arc<PickedFiles>>, String> {
        for key in self.manifest.file_params() {
            values.insert(key.to_owned(), json!([]));
        }
        let visible = self.manifest.visible(values);
        let files: Vec<_> = self.picked.iter().filter(|(key, _)| visible.contains(key.as_str())).cloned().collect();
        if files.is_empty() {
            return Ok(None);
        }
        if app.automation_asked() {
            return Err(person_only().into());
        }
        let plugin = self.plugin().ok_or_else(|| format!("no plug-in {:?} is installed", self.manifest.id))?;
        PickedFiles::new(&plugin, &self.manifest, files).map(|files| Some(Arc::new(files))).map_err(|e| e.to_string())
    }
}

/// The file dialog's remembered folder is one for all plug-ins.
const PURPOSE: &str = "plugin-files";

fn with_dialog(app: &VectorcraftApp, id: DialogId, f: impl FnOnce(&mut HostedParamDialog)) {
    let Some(dialogs) = app.dialogs() else { return };
    dialogs.with(|host| {
        if let Some(d) = host.get_mut_by_id::<HostedParamDialog>(id) {
            f(d);
        }
    });
}

/// Says under row `key` of dialog `id` why its files were refused.
fn refuse(app: &VectorcraftApp, id: DialogId, key: &str, why: String) {
    with_dialog(app, id, |d| d.set_field(format!("{REFUSED}{key}"), FieldValue::Text(why)));
}

/// The person's answer for row `key` of opening `opened`: the files, or why they are refused, which
/// leaves the row's files as they were.
fn answered(app: &mut VectorcraftApp, opened: u64, key: &str, chosen: Result<Vec<Arc<PickedFile>>, String>) {
    let Some(mut dialog) = app.plugin_dialog.take() else { return };
    let id = dialog.id();
    if let Some(files) = dialog.files_mut(opened) {
        match chosen {
            Ok(chosen) => files.put(app, id, key, chosen),
            Err(why) => refuse(app, id, key, why),
        }
    }
    app.plugin_dialog = Some(dialog);
}

/// Opens the chosen `paths`, at most `max`. One that is refused refuses them all.
fn open_all(app: &VectorcraftApp, max: usize, paths: &[PathBuf]) -> Result<Vec<Arc<PickedFile>>, String> {
    if paths.len() > max {
        return Err(fmt(tl!("Choose at most {n} files"), &[("n", &max.to_string())]));
    }
    let open = |path: &PathBuf| {
        app.session.open_plugin_file(path).map(Arc::new).map_err(|e| {
            let name = shown_name(&path.file_name().unwrap_or_default().to_string_lossy());
            fmt(tl!("“{name}” can't be chosen: {why}"), &[("name", &name), ("why", &why(&e))])
        })
    };
    paths.iter().map(open).collect()
}

/// Why a file isn't given to a plug-in, in the UI language.
fn why(e: &PickError) -> String {
    match e {
        PickError::NotPlain => tl!("only a plain file can be chosen, not a folder, a link or a device").into(),
        PickError::OwnData => tl!("it is one of VectorCraft's own files, which plug-ins can't read").into(),
        PickError::Unsupported => unsupported().into(),
        PickError::Unverified(why) => fmt(tl!("it can't be checked: {why}"), &[("why", why)]),
        PickError::Access(why) | PickError::Io(why) => why.clone(),
    }
}
