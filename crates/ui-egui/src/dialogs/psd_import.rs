//! PSD Import Options appears when opening a PSD or PSB file with two or more layers, slices,
//! or layer comps (including unreadable comps), or when placing such a file without Link. The
//! dialog asks whether layers become objects or one flat image and whether hidden layers come
//! in. It offers Layer Comp with comments when the file lists comps and Import Slices when the
//! file has slices
//! (<https://helpx.adobe.com/illustrator/desktop/add-and-import-files/import-from-other-apps/photoshop-import-options.html>).
//! A linked file shows its flat image, so placing with Link doesn't ask. The two-layer threshold,
//! the starting choices, Last Document State as the first Layer Comp entry and the starting one,
//! Layer Comp applying to Convert Layers to Objects only, Import Slices applying to both
//! conversions and remembering the choices are VectorCraft's own.
//! When the comps can't be read, a note says that the layers come in as the file stores them.
//!
//! Fields: `layerComp` (`""` for Last Document State, else a comp's id), `convert` (`objects` |
//! `flatten`), `hiddenLayers` and `importSlices`, and `hasSlices`, which no row shows and which
//! enables Import Slices. The file, its name and path and the other `file.place` params stay with
//! the dialog's OK, which opens or places the file with `layers`, `hiddenLayers`, (for a comp)
//! `layerComp` and (for a file with slices) `importSlices`, and remembers the choices but the comp
//! for the next file; errors keep the dialog open.
//!
//! PLAN: no `pump`: `open_held`'s `ok` closure runs the import, so fl.A9's `psd_import::pump`
//! line has no work to call.

use std::sync::Arc;

use craft::ui::contract::{Bind, Politeness, Show as _, announce};
use craft::ui::display::Text;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::Label;
use serde_json::{Value, json};
use vectorcraft_doc::source::Source as FileSource;
use vectorcraft_engine::cmd::fileio::{self, FileBytes, OpenFile, PsdLayerComp, PsdSource};

use super::host::open_held;
use super::import_opens::Held;
use super::import_pdf::{PlaceSource, next_token, other_place_params, place_source, with_file};
use crate::placing::{ReadOrigin, on_disk_to_ask};
use crate::{VectorcraftApp, io};

pub const KIND: &str = "psdImport";

/// The fewest layers a file has for the dialog to ask.
const MIN_LAYERS: usize = 2;

/// What the dialog's OK needs besides its values.
struct Source {
    name: String,
    path: Option<String>,
    target: Target,
    has_slices: bool,
}

/// What the dialog's OK does with its file.
enum Target {
    /// Opens the bytes of the file.
    Open(Arc<Vec<u8>>),
    /// Opens the file that was left on disk.
    OpenOnDisk(Arc<OpenFile>),
    /// Places the file, which was this when it was read or opened, with these `file.place` params.
    Place(Value, Held, ReadOrigin),
}

/// The rows of the dialog, over the `summary` line of the file's size and layer count, with Layer
/// Comp and the chosen comp's comments for a file that lists `comps`.
fn params(summary: &str, comps: &Arc<[PsdLayerComp]>, comps_error: bool, token: u64) -> Vec<Param> {
    let option = |id: &str, label: &'static str| (id.to_string(), label.into());
    let entries = std::iter::once(option("", tl!("Last Document State")))
        .chain(comps.iter().map(|c| (c.id.to_string(), Label::from(c.name.clone()))))
        .collect();
    let has_comps = !comps.is_empty();
    let comps = Arc::clone(comps);
    vec![
        Param::read_only_text("summary", "", summary.to_string()).full_width(),
        Param::read_only_text("compsError", "", tl!("This file's layer comps can't be read: its layers come in as the file stores them."))
            .full_width()
            .shown(comps_error),
        Param::new("layerComp", tl!("Layer Comp"), ParamKind::choice(entries, Some(String::new())))
            .enabled_when("convert", "objects")
            .shown(has_comps),
        Param::custom("compComments", tl!("Comments"), move |ui, fields, _| {
            let chosen = fields.text("layerComp").unwrap_or_default();
            let comment = chosen.parse::<i64>().ok().and_then(|id| comps.iter().find(|c| c.id == id)).map_or("", |c| c.comment.as_str());
            // The comments change while the focus stays on Layer Comp, so a change is announced.
            let shown_for = egui::Id::unique(("psdImport.compComments", token));
            let before = ui.ctx().data(|d| d.get_temp::<String>(shown_for));
            // A measuring pass draws without announcing, so it leaves the change to the pass that shows it.
            if before.as_deref() != Some(chosen) && !craft::ui::runtime::measure::active(ui.ctx()) {
                if before.is_some() {
                    let message = if comment.is_empty() { tl!("No comments") } else { comment };
                    announce(ui.ctx(), message, Politeness::Polite);
                }
                ui.ctx().data_mut(|d| d.insert_temp(shown_for, chosen.to_string()));
            }
            Text::new(comment.to_string()).show(ui)
        })
        .on_set(|_, _, _| Err("the comments are read from the file".into()))
        .shown(has_comps),
        Param::new(
            "convert",
            tl!("Layers"),
            ParamKind::radio(
                vec![option("objects", tl!("Convert Layers to Objects")), option("flatten", tl!("Flatten Layers to a Single Image"))],
                Some("objects".into()),
            ),
        ),
        Param::new("hiddenLayers", tl!("Import Hidden Layers"), ParamKind::bool(false)).enabled_when("convert", "objects"),
        // Offered only for a file with slices, with either conversion.
        Param::new("importSlices", tl!("Import Slices"), ParamKind::bool(true)).enabled_when("hasSlices", true),
    ]
}

/// The dialog over its values.
fn build<'b>(
    fields: &'b mut DialogFields,
    placing: bool,
    summary: &str,
    comps: &Arc<[PsdLayerComp]>,
    comps_error: bool,
    token: u64,
) -> ParamDialog<'b> {
    let title = if placing { tl!("Place PSD") } else { tl!("PSD Import Options") };
    ParamDialog::new(KIND, title, params(summary, comps, comps_error, token)).values(Bind::bound(fields))
}

/// What the dialog asks about a PSD or PSB file.
struct Question {
    info: fileio::PsdInfo,
    comps: Vec<PsdLayerComp>,
    /// The layer comps can't be read.
    comps_error: bool,
}

/// The question [`offer`] asks about `file`; `None` when there is none, or the file can't be read any
/// further, which opening it reports.
fn question(source: FileSource<'_>) -> Option<Question> {
    let file = PsdSource::from(source);
    let info = fileio::psd_info(&file);
    let comps = fileio::psd_layer_comps(&file);
    file.check().ok()?;
    let info = info.ok()?;
    let (comps, comps_error) = match comps {
        Ok(comps) if info.layers > 0 => (comps, false),
        Err(_) if info.layers > 0 => (vec![], true),
        // A file without layers opens as its merged image, which no comp changes.
        Ok(_) | Err(_) => (vec![], false),
    };
    let asks = info.layers >= MIN_LAYERS || info.slices > 0 || !comps.is_empty() || comps_error;
    let question = asks.then_some(Question { info, comps, comps_error });
    source.finish().ok()?;
    question
}

/// Whether [`offer`] or [`offer_on_disk`] asks about `file`.
pub(super) fn asks(file: FileSource<'_>) -> bool {
    question(file).is_some()
}

/// [`offer`] of `file`, opened at `path` and left on disk, to open it. The dialog's OK reads it.
pub(super) fn offer_on_disk(app: &mut VectorcraftApp, path: &str, file: &Arc<OpenFile>) -> bool {
    let Some(question) = question(FileSource::File(file)) else { return false };
    ask(app, path, Some(path.to_string()), question, Target::OpenOnDisk(Arc::clone(file)))
}

/// Open `file` (or place it with the `file.place` params `place`) through the dialog when it
/// is a PSD or PSB file with [`MIN_LAYERS`] layers or more, with slices or with layers and layer
/// comps, or with unreadable layer comps. Returns false for other files
/// (the loader then opens or places the file, or says why it can't).
pub fn offer(app: &mut VectorcraftApp, name: &str, file: FileBytes<'_>, path: Option<String>, place: Option<&Value>) -> bool {
    offer_read(app, name, file, (path, ReadOrigin::default()), place)
}

/// [`offer`] of a file at `path` that was `origin` when it was read.
fn offer_read(
    app: &mut VectorcraftApp,
    name: &str,
    file: FileBytes<'_>,
    (path, origin): (Option<String>, ReadOrigin),
    place: Option<&Value>,
) -> bool {
    let Some(question) = question(FileSource::Borrowed(file.bytes())) else { return false };
    // Without the memory to hold the file, the loader says why it can't be read.
    let Ok(bytes) = file.try_shared(name) else { return false };
    let target = match place {
        Some(params) => Target::Place(params.clone(), Held::Bytes(bytes), origin),
        None => Target::Open(bytes),
    };
    ask(app, name, path, question, target)
}

/// Opens the dialog with `question` about the file `name` at `path`; its OK does `target`.
fn ask(app: &mut VectorcraftApp, name: &str, path: Option<String>, question: Question, mut target: Target) -> bool {
    let Question { info, comps, comps_error } = question;
    let comps: Arc<[PsdLayerComp]> = comps.into();
    let (layers, hidden, slices) = last_choices(app);
    let has_slices = info.slices > 0;
    let mut fields = DialogFields::new();
    fields.set("convert", FieldValue::Text(if layers { "objects" } else { "flatten" }.into()));
    fields.set("hiddenLayers", FieldValue::Bool(hidden));
    fields.set("importSlices", FieldValue::Bool(slices));
    fields.set("hasSlices", FieldValue::Bool(has_slices));
    fields.set("layerComp", FieldValue::Text(String::new()));
    let summary = format!("{} × {} px · {} {}", info.width, info.height, crate::i18n::colon(tl!("Layers")), info.layers);
    let (placing, drawing) = match &mut target {
        Target::Place(params, ..) => {
            let drawing = crate::place::import_options_drawing(app, params);
            *params = other_place_params(params, &["layers", "hiddenLayers", "layerComp", "importSlices"]);
            (true, drawing)
        }
        Target::Open(_) | Target::OpenOnDisk(_) => (false, None),
    };
    let token = next_token();
    let source = Source { name: name.to_string(), path, target, has_slices };
    let ctx = app.ui_ctx.clone().unwrap_or_default();
    let dialog = HostedParamDialog::new(&ctx, KIND, fields, move |fields| build(fields, placing, &summary, &comps, comps_error, token)).held_ok();
    open_held(app, dialog, move |app, result| {
        crate::place::check_import_options_drawing(app, drawing)?;
        confirm(app, &source, result)
    })
    .is_some()
}

/// `file.place` with params `p` asks first (true) when they embed a PSD or PSB file (`link: false`,
/// or the file's bytes) and give no `layers`. A large file stays on disk while the dialog asks.
pub fn offer_place(app: &mut VectorcraftApp, p: &Value) -> bool {
    let embedded = p.get("path").is_none() || p.get("link").and_then(Value::as_bool) == Some(false);
    if !embedded || p.get("layers").is_some() {
        return false;
    }
    let wanted = |ext: &str| matches!(ext, "psd" | "pdd" | "psb");
    if p.get("path").and_then(Value::as_str).is_some_and(|path| !wanted(&fileio::extension(path))) {
        return false;
    }
    let is_psd = |name: &str, head: &[u8]| fileio::detect(name, head).is_some_and(|f| wanted(f.id));
    if let Some((path, file, origin)) = on_disk_to_ask(app, p, is_psd) {
        if let Some(question) = question(file.source()) {
            return ask(app, &path, Some(path.clone()), question, Target::Place(p.clone(), file, origin));
        }
        if file.source().finish().is_ok() {
            return false;
        }
    }
    let Some(PlaceSource { name, bytes, path, origin }) = place_source(app, p, wanted) else {
        return false;
    };
    offer_read(app, &name, (&bytes).into(), (path, origin), Some(p))
}

/// The PSD Import Options chosen last (layers, hidden layers, slices), at first Convert Layers to
/// Objects without hidden layers, with Import Slices.
fn last_choices(app: &VectorcraftApp) -> (bool, bool, bool) {
    let last = |k: &str, default: bool| app.ui.psd_import.get(k).and_then(Value::as_bool).unwrap_or(default);
    (last("layers", true), last("hiddenLayers", false), last("importSlices", true))
}

/// Several files placed without Link load the place cursor without asking: the `file.place.queue`
/// params `q` take the PSD Import Options chosen last, which apply to each PSD or PSB file among them.
pub fn queue_options(app: &VectorcraftApp, q: &mut Value) {
    let (layers, hidden, slices) = last_choices(app);
    q["layers"] = json!(layers);
    if layers && hidden {
        q["hiddenLayers"] = json!(true);
    }
    q["importSlices"] = json!(slices);
}

/// `file.place` params `p` placed without asking (Show Import Options off) that embed a PSD or PSB
/// file and give no `layers` take the PSD Import Options chosen last; `hiddenLayers` and
/// `importSlices` that the params give are kept.
pub fn last_options(app: &VectorcraftApp, p: &mut Value) {
    let embedded = p.get("path").is_none() || p.get("link").and_then(Value::as_bool) == Some(false);
    let name = p.get("path").or_else(|| p.get("name")).and_then(Value::as_str).unwrap_or_default();
    if embedded && p.get("layers").is_none() && matches!(fileio::extension(name).as_str(), "psd" | "pdd" | "psb") {
        let (layers, hidden, slices) = last_choices(app);
        p["layers"] = json!(layers);
        if layers && hidden && p.get("hiddenLayers").is_none() {
            p["hiddenLayers"] = json!(true);
        }
        if p.get("importSlices").is_none() {
            p["importSlices"] = json!(slices);
        }
        if p.get("path").is_none() {
            // A file from bytes has no file to link to; it may carry the Place dialog's Link.
            p["link"] = json!(false);
        }
    }
}

/// OK: open or place the file with the choices; an error keeps the dialog open.
fn confirm(app: &mut VectorcraftApp, source: &Source, result: &ParamResult) -> Result<(), String> {
    let fields = &result.fields;
    let layers = fields.text("convert") != Some("flatten");
    let import_hidden = fields.bool("hiddenLayers").unwrap_or(false);
    let hidden = layers && import_hidden;
    // The comp chosen, with Convert Layers to Objects; Last Document State gives none.
    let comp = fields.text("layerComp").filter(|id| layers && !id.is_empty()).and_then(|id| id.parse::<i64>().ok());
    // Import Slices is a choice only for a file with slices; otherwise the one made last stays.
    let has_slices = source.has_slices;
    let slices = if has_slices { fields.bool("importSlices").unwrap_or(true) } else { last_choices(app).2 };
    app.ui.psd_import = json!({ "layers": layers, "hiddenLayers": import_hidden, "importSlices": slices });
    let open_params = || {
        let mut p = json!({ "layers": layers, "hiddenLayers": hidden });
        if let Some(comp) = comp {
            p["layerComp"] = json!(comp);
        }
        if has_slices {
            p["importSlices"] = json!(slices);
        }
        p
    };
    match &source.target {
        Target::Place(place, file, origin) => {
            // A file on disk has a path.
            let mut p = with_file(place, source.path.as_deref(), &source.name, file.source().head());
            p["layers"] = json!(layers);
            if layers || has_slices {
                // Layers and slices are always embedded; a file from bytes may carry the Place dialog's
                // Link.
                p["link"] = json!(false);
            }
            if hidden {
                p["hiddenLayers"] = json!(true);
            }
            if let Some(comp) = comp {
                p["layerComp"] = json!(comp);
            }
            if has_slices {
                p["importSlices"] = json!(slices);
            }
            crate::place::run_from_dialog(app, &p, source.path.as_deref(), file.clone(), origin)
        }
        Target::OpenOnDisk(file) => io::open_document_on_disk(app, &source.name, file, &open_params()).map(|_| ()),
        Target::Open(bytes) => io::open_document(app, &source.name, bytes, source.path.clone(), &open_params()).map(|_| ()),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use vectorcraft_engine::Session;
    use vectorcraft_engine::doc::NodeKind;

    use super::super::text_import::test_support as host;
    use super::*;

    include!("../tests/support/dialogs/psd_import/tests.rs");

    /// The options of a Place dialog that places without Link or with it.
    fn place_options(link: bool, show_import_options: bool) -> crate::place::PlaceOptions {
        crate::place::PlaceOptions { link, template: false, replace: false, show_import_options }
    }

    /// OK places the layers of the file the dialog read, also when the file was replaced since.
    #[test]
    fn ok_places_the_file_the_dialog_read_when_it_was_replaced() {
        let dir = vectorcraft_testkit::TempDir::new("psd-import-replaced");
        let path = dir.join("a.psd").to_string_lossy().into_owned();
        std::fs::write(&path, layered()).unwrap();
        let mut app = host::app();
        app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        crate::place::run_for_user(&mut app, &json!({"path": path, "link": false})).unwrap();
        assert!(host::is_open(&app, KIND));
        std::fs::write(&path, b"another file").unwrap();
        host::confirm(&mut app, KIND).unwrap();
        let st = app.session.doc().unwrap();
        let [id] = st.selection.objects[..] else { panic!("one object is placed") };
        assert_eq!(st.doc.node(id).unwrap().children().unwrap().len(), 2, "the two visible layers");
    }

    /// A file larger than the dialog holds in memory asks and is placed from disk, and is never read whole. One
    /// that changes while its dialog is open is not placed.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_large_file_is_placed_from_disk() {
        let dir = vectorcraft_testkit::TempDir::new("psd-import-large");
        // The reader stops at the end of the merged image, before the bytes that make the file large.
        let mut large = layered();
        large.resize(crate::placing::MAX_HELD as usize + 1, 0);
        let path = dir.join("a.psd").to_string_lossy().into_owned();
        std::fs::write(&path, &large).unwrap();
        let mut app = host::app();
        app.services.read = Some(Box::new(|_| panic!("the file is read in parts")));
        app.services.open_source = Some(Box::new(|p| OpenFile::open(std::path::Path::new(p))));
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        let place = json!({"path": path, "link": false});
        crate::place::run_for_user(&mut app, &place).unwrap();
        host::confirm(&mut app, KIND).unwrap();
        let st = app.session.doc().unwrap();
        let [id] = st.selection.objects[..] else { panic!("one object is placed") };
        assert_eq!(st.doc.node(id).unwrap().children().unwrap().len(), 2, "the two visible layers");
        let placed = st.doc.node_count();

        crate::place::run_for_user(&mut app, &place).unwrap();
        std::fs::write(&path, layered()).unwrap();
        let changed = vectorcraft_doc::source::SourceError::Changed.to_string();
        let refused = host::confirm(&mut app, KIND).err();
        assert!(refused.unwrap_or_else(|| app.ui.status.clone()).contains(&changed), "{}", app.ui.status);
        assert_eq!(app.session.doc().unwrap().doc.node_count(), placed);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn placing_a_large_psd_that_was_replaced_asks_about_the_replacement() {
        let dir = vectorcraft_testkit::TempDir::new("psd-import-replaced-on-disk");
        let path = dir.join("a.psd").to_string_lossy().into_owned();
        let replacement = dir.join("replacement.psd");
        let original = dir.join("original.psd");
        let mut large = layered();
        large.resize(crate::placing::MAX_HELD as usize + 1, 0);
        std::fs::write(&path, &large).unwrap();
        std::fs::write(&replacement, layered()).unwrap();
        let mut app = host::app();
        app.services.open_source = Some(Box::new(move |p| {
            let file = OpenFile::open(std::path::Path::new(p)).unwrap();
            std::fs::rename(p, &original).unwrap();
            std::fs::rename(&replacement, p).unwrap();
            Ok(file)
        }));
        app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        crate::place::run_for_user(&mut app, &json!({"path": path, "link": false})).unwrap();
        assert!(host::is_open(&app, KIND));
    }

    #[test]
    fn several_files_placed_without_link_take_the_last_choices() {
        let dir = std::env::temp_dir().join(format!("vc-psd-import-queue-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let paths: Vec<String> = ["a.psd", "b.psd"]
            .iter()
            .map(|n| {
                let p = dir.join(n);
                std::fs::write(&p, layered()).unwrap();
                p.to_string_lossy().into_owned()
            })
            .collect();
        // Place both through the Place dialog, then click the cursor once for each: what was placed.
        let place_two = |app: &mut VectorcraftApp, link: bool| -> Vec<vectorcraft_engine::doc::Node> {
            let files: Vec<Value> = paths.iter().map(|p| json!({ "path": p })).collect();
            crate::place::confirm(app, files, place_options(link, false)).unwrap();
            assert!(!host::is_open(app, KIND), "the cursor loads without asking");
            let view = vectorcraft_engine::ViewInfo::default();
            (0..2)
                .map(|_| {
                    for kind in [vectorcraft_tools::PointerKind::Down, vectorcraft_tools::PointerKind::Up] {
                        for r in app.session.pointer(&vectorcraft_tools::PointerEvent::new(kind, 10.0, 10.0), view).unwrap() {
                            if let vectorcraft_engine::UiRequest::Place(p) = r {
                                crate::place::place_from_cursor(app, &p);
                            }
                        }
                    }
                    let st = app.session.doc().unwrap();
                    let [id] = st.selection.objects[..] else { panic!("one object is placed") };
                    st.doc.node(id).unwrap().clone()
                })
                .collect()
        };
        let visible = |n: &vectorcraft_engine::doc::Node| -> Vec<bool> { n.children().unwrap().iter().map(|c| c.visible).collect() };
        let mut app = host::app();
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        // At first, Convert Layers to Objects without hidden layers.
        for n in place_two(&mut app, false) {
            assert!(matches!(n.kind, NodeKind::Group { .. }));
            assert_eq!(visible(&n), [true, true]);
        }
        // Then the choices made last.
        app.ui.psd_import = json!({"layers": true, "hiddenLayers": true});
        for n in place_two(&mut app, false) {
            assert_eq!(visible(&n), [true, false, true]);
        }
        app.ui.psd_import = json!({"layers": false, "hiddenLayers": true});
        let placed = place_two(&mut app, false);
        assert_eq!(placed.len(), 2);
        assert!(placed.iter().all(|n| matches!(n.kind, NodeKind::Image(_))));
        // Placed with Link, the files keep their flat images.
        app.ui.psd_import = json!({"layers": true, "hiddenLayers": false});
        let linked = place_two(&mut app, true);
        assert_eq!(linked.len(), 2);
        assert!(linked.iter().all(|n| matches!(n.kind, NodeKind::Image(_))));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn files_from_bytes_placed_with_link_take_the_last_choices() {
        let files: Vec<Value> = ["a.psd", "b.psd"].iter().map(|n| json!({ "name": n })).collect();
        let mut app = host::app();
        for n in ["a.psd", "b.psd"] {
            app.place.picked.push((n.to_string(), sliced(&layered())));
        }
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        // The dialog's Link is on, but files from bytes have no file to link to.
        crate::place::confirm(&mut app, files, place_options(true, false)).unwrap();
        assert!(!host::is_open(&app, KIND), "the cursor loads without asking");
        let view = vectorcraft_engine::ViewInfo::default();
        for kind in [vectorcraft_tools::PointerKind::Down, vectorcraft_tools::PointerKind::Up] {
            for r in app.session.pointer(&vectorcraft_tools::PointerEvent::new(kind, 10.0, 10.0), view).unwrap() {
                if let vectorcraft_engine::UiRequest::Place(p) = r {
                    crate::place::place_from_cursor(&mut app, &p);
                }
            }
        }
        let st = app.session.doc().unwrap();
        let [id] = st.selection.objects[..] else { panic!("one object is placed") };
        // At first, Convert Layers to Objects with Import Slices.
        assert!(matches!(st.doc.node(id).unwrap().kind, NodeKind::Group { .. }));
        assert_eq!(st.doc.slices.len(), 1);
    }

    #[test]
    fn a_cursor_loaded_with_show_import_options_on_asks_for_each_psd_file() {
        let dir = std::env::temp_dir().join(format!("vc-psd-import-asks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let paths: Vec<String> = ["a.psd", "b.psd"]
            .iter()
            .map(|n| {
                let p = dir.join(n);
                std::fs::write(&p, layered()).unwrap();
                p.to_string_lossy().into_owned()
            })
            .collect();
        let files: Vec<Value> = paths.iter().map(|p| json!({ "path": p })).collect();
        let services = crate::Services { read: Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string()))), ..Default::default() };
        let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), services));
        app.session.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
        // The choices made last would place the layers without asking with Show Import Options off.
        app.ui.psd_import = json!({"layers": true, "importSlices": true});
        crate::place::confirm(&mut app, files, place_options(false, true)).unwrap();
        assert!(!host::is_open(&app, KIND), "the cursor loads without asking");
        assert_eq!(app.session.tool_options()["count"], 2);
        // A click on the canvas: the file the cursor's request names asks.
        let view = vectorcraft_engine::ViewInfo::default();
        for kind in [vectorcraft_tools::PointerKind::Down, vectorcraft_tools::PointerKind::Up] {
            for r in app.session.pointer(&vectorcraft_tools::PointerEvent::new(kind, 10.0, 10.0), view).unwrap() {
                if let vectorcraft_engine::UiRequest::Place(p) = r {
                    crate::place::place_from_cursor(&mut app, &p);
                }
            }
        }
        assert!(host::is_open(&app, KIND), "the clicked file asks");
        std::fs::remove_dir_all(&dir).ok();
    }
}
