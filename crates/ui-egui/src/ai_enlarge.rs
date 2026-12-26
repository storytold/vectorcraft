//! AI Enlarge in the app: what Image Trace enlarges a small picture with before it traces it.
//!
//! The host gives the model ([`Services::enlarger`](crate::Services::enlarger)). It runs on this computer and uses no
//! credits, and it is there for a person signed in to ArtCraft ([`crate::artcraft_account`]). A trace never waits for a
//! sign-in: signed out, the picture is traced at its own size.
//!
//! The model's file is downloaded when a person's trace first needs it, with a progress window. After a download that
//! failed or was canceled, traces use the picture as it is until the person asks again ([`try_again`]). A trace that a
//! command, a script or a control request makes uses the model when its file is there and somebody is signed in. It
//! downloads nothing.
//!
//! The web build has neither a model nor a sign-in, so there it is not offered.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};
use vectorcraft_engine::cmd::{EnlargeFault, TraceEnlarger, TraceImage};

use crate::VectorcraftApp;

/// What enlarges a picture on this computer ([`Services::enlarger`](crate::Services::enlarger)).
pub trait PictureEnlarger: Send + Sync {
    /// `picture` a whole number of times larger, as straight RGBA. Without the model's file it downloads the file when
    /// it `may_download`. It tells `report` how far it has got, and stops once `report` answers `false`. It blocks, and
    /// can be called on several threads at once.
    fn enlarge(&self, picture: &TraceImage, may_download: bool, report: &(dyn Fn(EnlargeStep) -> bool + Sync)) -> Result<TraceImage, EnlargeError>;
}

/// How far a [`PictureEnlarger`] has got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnlargeStep {
    /// Bytes of the model's file, and how many it has.
    Downloading { done: u64, total: u64 },
    /// Parts of the picture, and how many it has. 0 in all while the model is read.
    Enlarging { done: u64, total: u64 },
}

/// Why a [`PictureEnlarger`] gave no larger picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnlargeError {
    /// `report` stopped it.
    Stopped,
    /// The model's file is not on this computer and could not be downloaded, or it can't be used.
    NoModel,
    /// This picture could not be enlarged.
    Failed,
}

/// Whether somebody is signed in to ArtCraft. On the web nobody ever is.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
#[derive(Clone, Default)]
pub(crate) enum Access {
    #[default]
    SignedOut,
    /// Asked for each picture, since another Craft app can sign in or out at any time. The question looks at the shared
    /// list of accounts, which asks the person for nothing.
    Ask(Arc<dyn Fn() -> bool + Send + Sync>),
}

/// The picture enlarged last, and what it became.
type Last = (TraceImage, TraceImage);

/// What every trace that enlarges shares.
#[derive(Default)]
struct Shared {
    access: Mutex<Access>,
    /// The next trace of the same picture, with other settings, takes it from here.
    last: Mutex<Option<Last>>,
    /// The model's file could not be had, or the person canceled its download.
    gave_up: AtomicBool,
}

impl Shared {
    fn signed_in(&self) -> bool {
        // Asked without the lock, since the list is a file.
        let access = self.access.lock().unwrap_or_else(PoisonError::into_inner).clone();
        match access {
            Access::SignedOut => false,
            Access::Ask(ask) => ask(),
        }
    }

    fn enlarged(&self, picture: &TraceImage) -> Option<TraceImage> {
        let last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        last.as_ref().filter(|(of, _)| of == picture).map(|(_, large)| large.clone())
    }
}

/// The window's AI Enlarge state.
#[derive(Default)]
pub struct Runtime(Arc<Shared>);

/// What a trace that enlarges is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stage {
    Downloading,
    Enlarging,
}

/// How far the enlarging for one trace has got, written on the trace's thread.
#[derive(Default)]
pub(crate) struct Progress {
    /// 0 for neither, 1 downloading, 2 enlarging.
    stage: AtomicU8,
    done: AtomicU64,
    total: AtomicU64,
    /// The person canceled the download: the picture is traced as it is.
    skip: AtomicBool,
}

impl Progress {
    fn set(&self, stage: u8, done: u64, total: u64) {
        self.done.store(done, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
        self.stage.store(stage, Ordering::Relaxed);
    }

    pub(crate) fn stage(&self) -> Option<Stage> {
        match self.stage.load(Ordering::Relaxed) {
            1 => Some(Stage::Downloading),
            2 => Some(Stage::Enlarging),
            _ => None,
        }
    }

    /// The share done, once it is known.
    pub(crate) fn fraction(&self) -> Option<f32> {
        let (done, total) = (self.done.load(Ordering::Relaxed), self.total.load(Ordering::Relaxed));
        (total > 0).then(|| done.min(total) as f32 / total as f32)
    }

    /// Gives up a download under way, so that the trace goes on without it. `false` when none is, or it was given up
    /// before.
    pub(crate) fn skip_download(&self) -> bool {
        self.stage() == Some(Stage::Downloading) && !self.skip.swap(true, Ordering::Relaxed)
    }
}

/// [`TraceEnlarger`] over the host's model.
pub(crate) struct ForTrace {
    enlarger: Arc<dyn PictureEnlarger>,
    shared: Arc<Shared>,
    /// A person made the trace: it may download the model's file.
    person: bool,
    progress: Arc<Progress>,
}

impl TraceEnlarger for ForTrace {
    fn enlarge(&self, image: &TraceImage, go_on: &(dyn Fn() -> bool + Sync)) -> Result<TraceImage, EnlargeFault> {
        let shared = &*self.shared;
        if !shared.signed_in() {
            return Err(EnlargeFault::SignedOut);
        }
        if let Some(large) = shared.enlarged(image) {
            return Ok(large);
        }
        if self.person && shared.gave_up.load(Ordering::Relaxed) {
            return Err(EnlargeFault::FailedBefore);
        }
        let report = |step: EnlargeStep| {
            match step {
                EnlargeStep::Downloading { done, total } => self.progress.set(1, done, total),
                EnlargeStep::Enlarging { done, total } => self.progress.set(2, done, total),
            }
            // A download given up in its last moment is given up too, though the file is there.
            !self.progress.skip.load(Ordering::Relaxed) && go_on()
        };
        let made = self.enlarger.enlarge(image, self.person, &report);
        let stopped_in = self.progress.stage();
        self.progress.set(0, 0, 0);
        match made {
            Ok(large) => {
                *shared.last.lock().unwrap_or_else(PoisonError::into_inner) = Some((image.clone(), large.clone()));
                Ok(large)
            }
            Err(_) if !go_on() => Err(EnlargeFault::Cancelled),
            Err(EnlargeError::Failed) => Err(EnlargeFault::Failed),
            Err(error @ (EnlargeError::Stopped | EnlargeError::NoModel)) => {
                let has_file = error == EnlargeError::Stopped && stopped_in == Some(Stage::Enlarging);
                if self.person && !has_file {
                    shared.gave_up.store(true, Ordering::Relaxed);
                }
                Err(EnlargeFault::Failed)
            }
        }
    }
}

/// Whether the window offers AI Enlarge: the host has the model, and ArtCraft is on in this app.
pub(crate) fn offered(app: &VectorcraftApp) -> bool {
    app.services.enlarger.is_some() && crate::artcraft_account::in_use(app)
}

/// What enlarges the picture of one trace, and how far it has got. `person`: the person at the keyboard made the trace.
pub(crate) fn for_trace(app: &VectorcraftApp, person: bool) -> Option<(ForTrace, Arc<Progress>)> {
    let enlarger = app.services.enlarger.clone().filter(|_| offered(app))?;
    let progress = Arc::new(Progress::default());
    let shared = Arc::clone(&app.ai_enlarge.0);
    Some((ForTrace { enlarger, shared, person, progress: Arc::clone(&progress) }, progress))
}

/// Once a frame, before scripts and control requests run: takes who is signed in, and gives the engine the model for the
/// traces that commands make.
pub(crate) fn tick(app: &mut VectorcraftApp) {
    let offered = offered(app);
    // A trace that waits or runs asks this too, also after ArtCraft was turned off.
    let access = if offered { crate::artcraft_account::access(app) } else { Access::SignedOut };
    *app.ai_enlarge.0.access.lock().unwrap_or_else(PoisonError::into_inner) = access;
    if !offered {
        app.session.trace_enlarger = None;
    } else if app.session.trace_enlarger.is_none() {
        app.session.trace_enlarger = for_trace(app, false).map(|(enlarger, _)| Arc::new(enlarger) as _);
    }
}

/// Whether the model's file could not be had, so that traces leave the picture as it is.
pub(crate) fn gave_up(app: &VectorcraftApp) -> bool {
    app.ai_enlarge.0.gave_up.load(Ordering::Relaxed)
}

/// The person asked for it again: the next trace tries the download once more.
pub(crate) fn try_again(app: &VectorcraftApp) {
    app.ai_enlarge.0.gave_up.store(false, Ordering::Relaxed);
}

/// The params `p` of a trace the person makes, with AI Enlarge as the picture has it: an Image Trace object keeps its
/// own setting, and an image that is not traced yet takes the one in the preferences. A setting in `p` or in the
/// preset it names stays.
pub(crate) fn with_setting(app: &mut VectorcraftApp, mut p: Value) -> Value {
    if !offered(app) || !p["params"]["enlarge"].is_null() {
        return p;
    }
    let presets = crate::panels::image_trace::presets(app);
    let preset = p["preset"].as_str().and_then(|name| crate::panels::image_trace::find_preset(&presets.presets, name));
    if preset.is_some_and(|preset| !preset.1["enlarge"].is_null()) {
        return p;
    }
    let target = vectorcraft_engine::cmd::image_trace_target(&app.session, &p).ok();
    let Some(node) = target.and_then(|id| app.session.active()?.doc.node(id)) else { return p };
    let on = if crate::panels::image_trace::is_trace(node) {
        node.extras().trace.as_deref().is_some_and(|trace| trace["params"]["enlarge"] == true)
    } else {
        app.ui.image_trace_enlarge
    };
    if on && let Some(fields) = p.as_object_mut() {
        let params = fields.entry("params").or_insert(Value::Null);
        if params.is_null() {
            *params = json!({});
        }
        // Params of another type are the command's to refuse.
        if let Some(params) = params.as_object_mut() {
            params.insert("enlarge".into(), json!(true));
        }
    }
    p
}

#[cfg(test)]
pub(crate) mod tests;
