use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use craft::behavior::{Selection, keyed};
use craft::ui::buttons::Button;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{ActivateOn, Bind, Entry, Props as _, SelectMode, Show as _, ShowCollection as _, ShowContainer as _, Trigger, clicked};
use craft::ui::display::{Shade, Text};
use craft::ui::layout_components::Row;
use craft::ui::list::ThumbAspect;
use craft::ui::menu::Menu;
use craft::ui::text::TextField;
use craft::ui::tile_grid::{ColumnRule, Tile, TileGrid};
use egui::Ui;
use serde_json::json;
use vectorcraft_engine::cmd::materials::ambientcg::{Client, Download, Https, Material, Page, PreparedDownload, prepare_download, variant};

use crate::VectorcraftApp;

#[derive(Default)]
pub(super) struct Model {
    consent: bool,
    query: String,
    submitted: String,
    searched: bool,
    keep: bool,
    next: Option<usize>,
    materials: Vec<Material>,
    selected: Option<String>,
    preview: Option<(String, Arc<Vec<u8>>)>,
    job: Option<Job>,
}

struct Job {
    cancel: Arc<AtomicBool>,
    result: Receiver<Result<Finished, String>>,
    installs_material: bool,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

#[derive(Clone, Copy)]
struct Drawing(u64, u64);

impl Drawing {
    fn active(app: &VectorcraftApp) -> Option<Self> {
        app.session.active().map(|st| Self(st.uid, st.reverts))
    }

    fn matches(self, app: &VectorcraftApp) -> bool {
        Self::active(app).is_some_and(|other| self.0 == other.0 && self.1 == other.1)
    }
}

enum Finished {
    Search { query: String, page: Page },
    Preview { id: String, image: Option<Vec<u8>> },
    Download { drawing: Drawing, id: String, variant: &'static str, prepared: Box<PreparedDownload>, keep: bool },
}

impl Model {
    fn launch(
        &mut self,
        ui: &Ui,
        installs_material: bool,
        work: impl FnOnce(&AtomicBool) -> Result<Finished, String> + Send + 'static,
    ) -> Result<(), String> {
        if self.job.is_some() || !self.consent {
            return Err(tl!("Material search is unavailable while another request is running.").into());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let (tx, result) = channel();
        let ctx = ui.ctx().clone();
        std::thread::Builder::new()
            .name("vectorcraft-material-source".into())
            .spawn(move || {
                let value = work(&worker_cancel);
                let _ = tx.send(value);
                ctx.request_repaint();
            })
            .map_err(|e| e.to_string())?;
        self.job = Some(Job { cancel, result, installs_material });
        Ok(())
    }

    fn search(&mut self, ui: &Ui, query: String, offset: usize) -> Result<(), String> {
        self.launch(ui, false, move |cancel| {
            let page = Client::new(Https::default()).search(&query, offset, cancel).map_err(|e| e.to_string())?;
            Ok(Finished::Search { query, page })
        })
    }

    fn request_preview(&mut self, ui: &Ui, material: Material) -> Result<(), String> {
        self.launch(ui, false, move |cancel| {
            let image = Client::new(Https::default()).preview(&material, cancel).map_err(|e| e.to_string())?;
            Ok(Finished::Preview { id: material.id().into(), image })
        })
    }

    fn download(&mut self, ui: &Ui, material: Material, download: Download, drawing: Drawing) -> Result<(), String> {
        let keep = self.keep;
        self.launch(ui, true, move |cancel| {
            let prepared = prepare_download(&material, &download, cancel)?;
            Ok(Finished::Download { drawing, id: material.id().into(), variant: variant(&download), prepared: Box::new(prepared), keep })
        })
    }

    fn poll(&mut self, app: &mut VectorcraftApp) {
        let Some(job) = &self.job else { return };
        let cancelled = job.cancel.load(Ordering::Relaxed);
        // A completed material belongs in its own edit, after the user's current gesture.
        if job.installs_material && !cancelled && self.consent && crate::canvas::edit_in_progress(app) {
            return;
        }
        let result = match job.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(tl!("The material request ended unexpectedly.").into()),
        };
        self.job = None;
        if cancelled || !self.consent {
            return;
        }
        match result {
            Ok(Finished::Search { query, page }) => {
                self.submitted = query;
                self.searched = true;
                self.next = page.next_offset;
                self.materials = page.materials;
                self.selected = None;
                self.preview = None;
            }
            Ok(Finished::Preview { id, image }) => {
                if self.selected.as_deref() == Some(id.as_str()) {
                    self.preview = image.map(|image| (id, Arc::new(image)));
                }
            }
            Ok(Finished::Download { drawing, id, variant, prepared, keep }) => {
                if !drawing.matches(app) {
                    app.status("The drawing changed while downloading the material. Please add it again to the current drawing.");
                    return;
                }
                super::finish(app);
                app.session.prepared_material_source = Some(*prepared);
                let result = app.run("material.source.install", json!({"assetId":id,"variant":variant,"consent":true}));
                app.session.prepared_material_source = None;
                match result {
                    Ok(result) => {
                        if let Some(name) = result["name"].as_str() {
                            super::material_library::select_imported(app, name);
                            if keep {
                                match app.run("material.library.save", json!({"name":name})) {
                                    Ok(_) => {
                                        super::material_library::refresh(app);
                                        app.status("Material added to the drawing and User Library.");
                                    }
                                    Err(error) => {
                                        app.status(format!("Material added to the drawing. Could not save it to the User Library. {error}"));
                                    }
                                }
                            } else {
                                app.status("Material added to the drawing. Use Add to Library to keep it for other drawings.");
                            }
                        }
                        if let Some(warnings) = result["warnings"].as_array().filter(|warnings| !warnings.is_empty()) {
                            app.status(warnings.iter().filter_map(serde_json::Value::as_str).collect::<Vec<_>>().join("; "));
                        }
                    }
                    Err(error) => app.status(error),
                }
            }
            Err(error) => app.status(error),
        }
    }
}

fn status(app: &mut VectorcraftApp, result: Result<(), String>) {
    if let Err(error) = result {
        app.status(error);
    }
}

/// Complete catalog and download jobs even when the Materials panel is hidden.
pub(super) fn poll(app: &mut VectorcraftApp) {
    if app.three_d.library.source.job.is_some() {
        let mut model = std::mem::take(&mut app.three_d.library.source);
        model.poll(app);
        app.three_d.library.source = model;
    }
}

pub(super) fn show(app: &mut VectorcraftApp, ui: &mut Ui) {
    // Keep one in-flight job even while cancellation is pending. Repeated cancel/retry clicks
    // cannot leave unbounded network workers running.
    let mut model = std::mem::take(&mut app.three_d.library.source);
    panel(app, ui, &mut model);
    app.three_d.library.source = model;
}

fn panel(app: &mut VectorcraftApp, ui: &mut Ui, model: &mut Model) {
    Text::new(tl!("AmbientCG Materials")).show(ui);
    if !model.consent {
        Text::new(tl!("Search and download CC0 materials from ambientCG. Your search terms and network requests go to this external service."))
            .shade(Shade::Faint)
            .show(ui);
        if clicked(&Button::new(tl!("Connect to AmbientCG")).enabled(model.job.is_none()).show(ui)) {
            model.consent = true;
        }
        return;
    }
    if clicked(&Button::new(tl!("Disconnect")).show(ui)) {
        model.consent = false;
        model.materials.clear();
        model.selected = None;
        model.preview = None;
        model.next = None;
        model.searched = false;
        if let Some(job) = &model.job {
            job.cancel.store(true, Ordering::Relaxed);
        }
        return;
    }
    let busy = model.job.is_some();
    let local_library = app.session.material_library_dir.is_some();
    if !local_library {
        model.keep = false;
    }
    Checkbox::new(Bind::bound(&mut model.keep)).label(tl!("Also save to User Library")).enabled(local_library && !busy).show(ui);
    TextField::new(tl!("Search materials"), Bind::bound(&mut model.query)).show(ui);
    Row::new().show(ui, |ui, _| {
        if clicked(&Button::new(tl!("Search")).enabled(!busy).show(ui)) {
            status(app, model.search(ui, model.query.clone(), 0));
        }
        if let Some(offset) = model.next
            && clicked(&Button::new(tl!("Next Page")).enabled(!busy).show(ui))
        {
            status(app, model.search(ui, model.submitted.clone(), offset));
        }
        if let Some(job) = &model.job {
            let cancelling = job.cancel.load(Ordering::Relaxed);
            if clicked(&Button::new(if cancelling { tl!("Cancelling…") } else { tl!("Cancel") }).enabled(!cancelling).show(ui)) {
                job.cancel.store(true, Ordering::Relaxed);
            }
        }
    });
    if model.materials.is_empty() && !busy {
        Text::new(if model.searched { tl!("No downloadable materials found.") } else { tl!("Search to find available material texture sets.") })
            .shade(Shade::Faint)
            .show(ui);
    }
    let mut selection = model.selected.clone().map_or_else(Selection::default, Selection::single);
    {
        let source =
            keyed(&model.materials[..], |material: &Material| material.id().to_owned()).with_text(|material| Cow::Borrowed(material.title()));
        let _ = TileGrid::new(tl!("AmbientCG results"))
            .select(SelectMode::Single)
            .activate(ActivateOn::Click)
            .max_rows(3)
            .column_rule(ColumnRule::FillRow)
            .thumb_size(super::material_library::tile_size(ui))
            .selection(Bind::bound(&mut selection))
            .show_items(ui, &source, &mut |key, _| {
                let Some(material) = model.materials.iter().find(|material| material.id() == key) else { return Tile::new(key.clone()) };
                let tile = Tile::new(material.title().to_owned());
                if let Some((id, bytes)) = &model.preview
                    && id == key
                {
                    let (id, bytes) = (id.clone(), bytes.clone());
                    tile.thumb(ThumbAspect::new(1, 1), move |cx, bounds| super::material_library::paint_source_preview(cx, bounds, &id, &bytes))
                } else {
                    tile
                }
            });
    }
    if model.selected != selection.lead {
        model.preview = None;
    }
    model.selected = selection.lead;
    let Some(material) = model.selected.as_deref().and_then(|id| model.materials.iter().find(|material| material.id() == id)).cloned() else {
        return;
    };
    Text::new(format!("{} · CC0", material.title())).show(ui);
    if clicked(&Button::new(tl!("Preview")).enabled(!busy && material.has_preview()).show(ui)) {
        status(app, model.request_preview(ui, material.clone()));
    }
    let opener = Button::new(tl!("Download and Add…")).enabled(!busy).show(ui);
    let entries: Vec<_> = material
        .downloads()
        .iter()
        .enumerate()
        .map(|(index, download)| Entry::new(index, format!("{} · {:.1} MB", variant(download), download.size() as f64 / 1_000_000.0)))
        .collect();
    if let Some(index) = Menu::new(tl!("Texture resolution")).values().opened_by(&opener, Trigger::Press).pick(ui, &entries).picked
        && let Some(download) = material.downloads().get(index).cloned()
        && let Some(drawing) = Drawing::active(app)
    {
        status(app, model.download(ui, material, download, drawing));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Services;
    use vectorcraft_engine::Session;

    #[test]
    fn the_material_source_can_opt_into_saving_a_download_to_the_user_library() {
        let dir = vectorcraft_testkit::TempDir::new("ambientcg-library-choice");
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.session.material_library_dir = Some(dir.to_string_lossy().into_owned());
        app.three_d.library.source.consent = true;
        let mut panel = crate::tests::panel_harness::Panel::new(app, show);
        assert!(panel.shows("Also save to User Library"), "the optional library save needs a visible control");
        assert!(!panel.app().three_d.library.source.keep);
        panel.click("Also save to User Library");
        assert!(panel.app().three_d.library.source.keep);
        panel.click("Also save to User Library");
        assert!(!panel.app().three_d.library.source.keep);
        panel.click("Also save to User Library");
        assert!(panel.app().three_d.library.source.keep);
        panel.app().session.material_library_dir = None;
        panel.frame();
        assert!(!panel.enabled("Also save to User Library"));
        assert!(!panel.app().three_d.library.source.keep);
    }

    #[test]
    fn a_cancelled_or_disconnected_catalog_result_cannot_update_the_panel() {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        for (consent, cancelled) in [(true, true), (false, false)] {
            let (tx, result) = channel();
            tx.send(Ok(Finished::Search { query: "clay".into(), page: Page { materials: vec![], next_offset: Some(1) } })).unwrap();
            let mut model = Model {
                consent,
                job: Some(Job { cancel: Arc::new(AtomicBool::new(cancelled)), result, installs_material: false }),
                ..Default::default()
            };
            model.poll(&mut app);
            assert!(model.job.is_none());
            assert!(model.next.is_none());
            assert!(!model.searched);
        }
    }

    #[test]
    fn material_source_completion_is_applied_without_showing_its_panel() {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        let (tx, result) = channel();
        tx.send(Ok(Finished::Search { query: "clay".into(), page: Page { materials: vec![], next_offset: Some(1) } })).unwrap();
        app.three_d.library.source = Model {
            consent: true,
            job: Some(Job { cancel: Arc::new(AtomicBool::new(false)), result, installs_material: false }),
            ..Default::default()
        };
        app.poll_finished_work();
        let source = &app.three_d.library.source;
        assert!(source.job.is_none());
        assert!(source.searched);
        assert_eq!(source.next, Some(1));
        assert_eq!(source.submitted, "clay");
    }

    #[test]
    fn material_download_owner_is_the_drawing_that_started_the_request() {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.run("file.new", json!({"width":100,"height":100})).unwrap();
        let first = Drawing::active(&app).unwrap();
        app.run("file.new", json!({"width":100,"height":100})).unwrap();
        assert!(!first.matches(&app));
        assert!(app.session.set_active(0));
        assert!(first.matches(&app));
    }

    #[test]
    fn material_install_completion_waits_for_an_unrelated_interaction() {
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.run("file.new", json!({"width":100,"height":100})).unwrap();
        app.session.begin_interaction("Opacity").unwrap();
        let (tx, result) = channel();
        tx.send(Err("Download failed".into())).unwrap();
        let mut model = Model {
            consent: true,
            job: Some(Job { cancel: Arc::new(AtomicBool::new(false)), result, installs_material: true }),
            ..Default::default()
        };
        model.poll(&mut app);
        assert!(model.job.is_some());
        assert!(app.session.in_interaction());
        app.session.cancel_interaction().unwrap();
        model.poll(&mut app);
        assert!(model.job.is_none());
    }

    #[test]
    fn material_install_completion_waits_for_a_marquee_press() {
        use vectorcraft_tools::{PointerEvent, PointerKind};
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.run("file.new", json!({"width":800,"height":600})).unwrap();
        app.select_tool("selection");
        let view = app.view_info();
        for (kind, x, y) in [(PointerKind::Down, 350.0, 250.0), (PointerKind::Drag, 380.0, 270.0)] {
            crate::canvas::dispatch(&mut app, &PointerEvent::new(kind, x, y), view);
        }
        assert!(!app.session.in_interaction());
        assert!(app.session.tool_busy() && app.session.pointer_held());
        let (tx, result) = channel();
        tx.send(Err("Download failed".into())).unwrap();
        let mut model = Model {
            consent: true,
            job: Some(Job { cancel: Arc::new(AtomicBool::new(false)), result, installs_material: true }),
            ..Default::default()
        };
        model.poll(&mut app);
        assert!(model.job.is_some());
        crate::canvas::dispatch(&mut app, &PointerEvent::new(PointerKind::Up, 380.0, 270.0), view);
        model.poll(&mut app);
        assert!(model.job.is_none());
    }
}
