//! What Image Trace's AI Enlarge runs ([`PictureEnlarger`]): the enlarging model of the Craft apps, on this computer.
//!
//! Its file is in one of the model folders that the Craft apps share, and is downloaded there once. The model stays in
//! memory after its first use, since reading it is slow.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use craft_ai_client::enlarge::{Enlarger, Picture, Samples};
use craft_ai_client::{FolderDesk, ModelDownloadConfig, ModelDownloader, NativeInstall};
use craft_ai_features::{NativeRoute, enlarge_picture};
use craft_ai_native::shared::SharedStore;
use vectorcraft_engine::cmd::TraceImage;
use vectorcraft_ui_egui::ai_enlarge::{EnlargeError, EnlargeStep, PictureEnlarger};

/// How often a download asks whether to go on.
const ASK_AGAIN: Duration = Duration::from_millis(50);

/// The model's file, and the model once it was read.
pub(crate) struct Model {
    folders: FolderDesk,
    route: NativeRoute,
    kept: Mutex<Option<Arc<Enlarger>>>,
}

/// The model of the Craft apps on this computer. Reads nothing and makes no request. `None` when this computer has no
/// place for the Craft apps' shared settings.
pub(crate) fn enlarger() -> Option<Arc<dyn PictureEnlarger>> {
    match SharedStore::at_default_location() {
        Ok(store) => Some(Arc::new(Model::new(store))),
        Err(error) => {
            log::warn!("no AI Enlarge: {error}");
            None
        }
    }
}

impl Model {
    fn new(store: SharedStore) -> Self {
        Model { folders: FolderDesk::new(store), route: enlarge_picture(), kept: Mutex::new(None) }
    }

    fn loaded(&self) -> Option<Arc<Enlarger>> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Reads the model from `weights` and keeps it. Its checksum is checked on the bytes read.
    fn load(&self, weights: &Path) -> Option<Arc<Enlarger>> {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.is_none() {
            match Enlarger::load(weights, &self.route.weights()?.sha256) {
                Ok(model) => *kept = Some(Arc::new(model)),
                Err(error) => log::warn!("AI Enlarge: the model can't be used: {error}"),
            }
        }
        kept.clone()
    }

    /// The files that have the model's name and size where a download puts it, in the order of the model folders. Any
    /// of them can be damaged. A folder is looked at once its turn comes.
    fn on_this_computer(&self) -> impl Iterator<Item = PathBuf> {
        let file = self.route.weights();
        self.folders.list().unwrap_or_default().into_iter().filter_map(move |folder| {
            let file = file?;
            let path = Path::new(&folder.path).join(&file.folder).join(&file.filename);
            let found = std::fs::metadata(&path).ok()?;
            (found.is_file() && found.len() == file.size_bytes).then_some(path)
        })
    }

    /// The model, from the first folder with a good file. Downloaded first when no folder has one and it `may_download`.
    fn ready(&self, may_download: bool, report: &(dyn Fn(EnlargeStep) -> bool + Sync)) -> Result<Arc<Enlarger>, EnlargeError> {
        let reading = || if report(EnlargeStep::Enlarging { done: 0, total: 0 }) { Ok(()) } else { Err(EnlargeError::Stopped) };
        if let Some(model) = self.loaded() {
            return Ok(model);
        }
        for weights in self.on_this_computer() {
            reading()?;
            if let Some(model) = self.load(&weights) {
                return Ok(model);
            }
        }
        if !may_download {
            return Err(EnlargeError::NoModel);
        }
        let weights = self.download(report)?;
        reading()?;
        self.load(&weights).ok_or(EnlargeError::NoModel)
    }

    /// Downloads the file. Another trace, or another Craft app, that downloads it already is waited for.
    fn download(&self, report: &(dyn Fn(EnlargeStep) -> bool + Sync)) -> Result<PathBuf, EnlargeError> {
        let total = self.route.weights().map_or(0, |file| file.size_bytes);
        let step = Mutex::new(EnlargeStep::Downloading { done: 0, total });
        let cancel = AtomicBool::new(false);
        let ask = || {
            let now = *step.lock().unwrap_or_else(PoisonError::into_inner);
            if !report(now) {
                cancel.store(true, Ordering::Relaxed);
            }
        };
        ask();
        let made = std::thread::scope(|scope| {
            // The download tells nothing while it connects, so a thread asks whether to go on. It ends once
            // `_downloading` is dropped.
            let (_downloading, ended) = channel::<()>();
            let asking = move || {
                while ended.recv_timeout(ASK_AGAIN) == Err(RecvTimeoutError::Timeout) {
                    ask();
                }
            };
            if let Err(error) = std::thread::Builder::new().name("ai-enlarge-download".into()).spawn_scoped(scope, asking) {
                log::warn!("AI Enlarge: Cancel can't stop this download: {error}");
            }
            let request = NativeInstall {
                downloader: &ModelDownloader::new(ModelDownloadConfig::default()),
                token: None,
                licences_accepted: false,
                cancel: &cancel,
                progress: &mut |_, now| {
                    *step.lock().unwrap_or_else(PoisonError::into_inner) = EnlargeStep::Downloading { done: now.done, total: now.total };
                },
            };
            self.folders.ready_native(&self.route, request)
        });
        made.map_err(|error| {
            if cancel.load(Ordering::Relaxed) {
                return EnlargeError::Stopped;
            }
            log::warn!("AI Enlarge: the model was not downloaded: {error}");
            EnlargeError::NoModel
        })
    }
}

impl PictureEnlarger for Model {
    fn enlarge(&self, picture: &TraceImage, may_download: bool, report: &(dyn Fn(EnlargeStep) -> bool + Sync)) -> Result<TraceImage, EnlargeError> {
        let model = self.ready(may_download, report)?;
        let cancel = AtomicBool::new(false);
        let tell = |done: usize, total: usize| {
            if !report(EnlargeStep::Enlarging { done: done as u64, total: total as u64 }) {
                cancel.store(true, Ordering::Relaxed);
            }
        };
        let small =
            Picture { width: picture.width as usize, height: picture.height as usize, channels: 4, samples: Samples::Eight(picture.rgba.clone()) };
        let made = model.enlarge(&small, &cancel, &mut |step| tell(step.done, step.total));
        finished(made, cancel.load(Ordering::Relaxed))
    }
}

/// What the model `made`, unless a report asked to stop: the last one can, after which the model still hands over its
/// picture.
fn finished<E: std::fmt::Display>(made: Result<Picture, E>, stopped: bool) -> Result<TraceImage, EnlargeError> {
    if stopped {
        return Err(EnlargeError::Stopped);
    }
    match made {
        Ok(large) => image(large).ok_or(EnlargeError::Failed),
        Err(error) => {
            log::warn!("AI Enlarge: the picture was not enlarged: {error}");
            Err(EnlargeError::Failed)
        }
    }
}

/// An RGBA picture of 8 bits as the trace takes it.
fn image(picture: Picture) -> Option<TraceImage> {
    let Samples::Eight(rgba) = picture.samples else { return None };
    let image = TraceImage { width: picture.width.try_into().ok()?, height: picture.height.try_into().ok()?, rgba };
    (picture.channels == 4 && image.rgba.len() == picture.width * picture.height * 4).then_some(image)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;

    /// A model over its own list of folders, with one empty folder in it.
    fn model() -> (Model, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let model = Model::new(SharedStore::new(dir.path().join("connections.json")));
        model.folders.ensure_default_at(&dir.path().join("models")).unwrap();
        (model, dir)
    }

    #[test]
    fn a_trace_that_may_not_download_makes_no_folder_and_asks_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let model = Model::new(SharedStore::new(dir.path().join("connections.json")));
        let picture = TraceImage { width: 1, height: 1, rgba: vec![0; 4] };
        let asked = AtomicUsize::new(0);
        let report = |_| {
            asked.fetch_add(1, Ordering::Relaxed);
            true
        };
        assert_eq!(model.enlarge(&picture, false, &report), Err(EnlargeError::NoModel));
        assert_eq!(asked.into_inner(), 0);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_download_canceled_before_it_starts_is_stopped() {
        let (model, _dir) = model();
        let picture = TraceImage { width: 1, height: 1, rgba: vec![0; 4] };
        let steps = Mutex::new(vec![]);
        let report = |step| {
            steps.lock().unwrap().push(step);
            false
        };
        assert_eq!(model.enlarge(&picture, true, &report), Err(EnlargeError::Stopped));
        assert_eq!(steps.lock().unwrap().first(), Some(&EnlargeStep::Downloading { done: 0, total: 18_905_524 }));
    }

    /// Only a whole file is the model's, and one with other bytes in it is refused when it is read.
    #[test]
    fn the_file_is_found_by_its_size_and_refused_by_its_checksum() {
        let (model, _dir) = model();
        let file = model.route.weights().unwrap().clone();
        let folder = PathBuf::from(&model.folders.list().unwrap()[0].path).join(&file.folder);
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join(&file.filename);
        let made = std::fs::File::create(&path).unwrap();
        made.set_len(file.size_bytes - 1).unwrap();
        assert_eq!(model.on_this_computer().next(), None);
        made.set_len(file.size_bytes).unwrap();
        assert_eq!(model.on_this_computer().collect::<Vec<_>>(), [path]);
        assert!(matches!(model.ready(false, &|_| true), Err(EnlargeError::NoModel)));
    }

    /// A damaged file does not hide the file of a later folder: each is read until one is good.
    #[test]
    fn the_file_of_a_later_folder_is_read_after_a_damaged_one() {
        let (model, dir) = model();
        let second = dir.path().join("second");
        std::fs::create_dir(&second).unwrap();
        model.folders.add(&second, None).unwrap();
        let file = model.route.weights().unwrap().clone();
        let mut paths = vec![];
        for folder in model.folders.list().unwrap() {
            let folder = PathBuf::from(&folder.path).join(&file.folder);
            std::fs::create_dir_all(&folder).unwrap();
            let path = folder.join(&file.filename);
            std::fs::File::create(&path).unwrap().set_len(file.size_bytes).unwrap();
            paths.push(path);
        }
        assert_eq!(paths.len(), 2);
        assert_eq!(model.on_this_computer().collect::<Vec<_>>(), paths);
        let read = AtomicUsize::new(0);
        let report = |step| {
            assert_eq!(step, EnlargeStep::Enlarging { done: 0, total: 0 });
            read.fetch_add(1, Ordering::Relaxed);
            true
        };
        assert!(matches!(model.ready(false, &report), Err(EnlargeError::NoModel)));
        assert_eq!(read.into_inner(), 2);
    }

    /// The last progress report can ask to stop after the model has made its picture.
    #[test]
    fn a_picture_made_after_the_cancel_is_not_taken() {
        let made = || Ok::<_, String>(Picture { width: 1, height: 1, channels: 4, samples: Samples::Eight(vec![7; 4]) });
        assert_eq!(finished(made(), true), Err(EnlargeError::Stopped));
        assert_eq!(finished(made(), false), Ok(TraceImage { width: 1, height: 1, rgba: vec![7; 4] }));
        assert_eq!(finished(Err("stopped"), true), Err(EnlargeError::Stopped));
        assert_eq!(finished(Err("broken"), false), Err(EnlargeError::Failed));
    }

    #[test]
    fn only_rgba_of_the_size_it_names_is_an_image() {
        let picture = |channels: usize, len: usize| Picture { width: 2, height: 3, channels, samples: Samples::Eight(vec![7; len]) };
        assert_eq!(image(picture(4, 24)), Some(TraceImage { width: 2, height: 3, rgba: vec![7; 24] }));
        assert_eq!(image(picture(3, 18)), None);
        assert_eq!(image(picture(4, 23)), None);
    }
}
