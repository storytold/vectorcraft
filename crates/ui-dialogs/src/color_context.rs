//! Color contexts of dialogs bound to a drawing: the opening context for drafts whose numeric colors must not
//! outlive their interpretation, and the profiles an open dialog shows its colors through.

use std::sync::{Arc, PoisonError, RwLock};

use craft::color_ui::ui::Gamut;
use craft::theme::{Channel, ColorModel, DefaultOn, MAX_CHANNELS, ModelValues, Srgba};
use vectorcraft_color::cms;

use crate::panels::color::{WorkingRgb, active_printable};

/// The profiles a dialog bound to a drawing shows that drawing's colors through, whichever drawing is in front.
/// The dialog's rows and the app hold clones of one handle: the app sets it as the owner's profiles change
/// ([`super::color_picker`]), and the rows draw inside [`OwnerProfiles::scoped`].
#[derive(Clone, Default)]
pub struct OwnerProfiles(Arc<RwLock<Option<Arc<cms::Cms>>>>);

impl OwnerProfiles {
    /// The profiles of the active drawing, for a dialog that opens on it.
    pub fn of_active(app: &crate::VectorcraftApp) -> Self {
        Self::new(app.session().active().map(|st| vectorcraft_engine::cmd::colormgmt::doc_cms(&st.doc)))
    }

    /// Starts with the supplied profiles.
    pub fn new(profiles: Option<Arc<cms::Cms>>) -> Self {
        Self(Arc::new(RwLock::new(profiles)))
    }

    /// Takes the profiles of `owner`. A closed owner (`None`) leaves the profiles it had.
    pub fn follow(&self, owner: Option<&vectorcraft_doc::Document>) {
        if let Some(owner) = owner {
            *self.0.write().unwrap_or_else(PoisonError::into_inner) = Some(vectorcraft_engine::cmd::colormgmt::doc_cms(owner));
        }
    }

    /// Runs `f` with the owner's profiles as the active ones, so [`crate::panels::srgba`], [`vectorcraft_color::Color::to_hex`]
    /// and the display conversions in it read the owner's colors.
    pub fn scoped<R>(&self, f: impl FnOnce() -> R) -> R {
        match self.last_known() {
            Some(profiles) => cms::with_active(profiles, f),
            None => f(),
        }
    }

    /// The owner's profiles as of its last change, also once it has closed. `None`: the dialog opened with no drawing.
    pub fn last_known(&self) -> Option<Arc<cms::Cms>> {
        self.0.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The printable test of [`crate::panels::color::gamut`] in the owner's CMYK space.
    pub fn gamut(&self) -> Gamut<'static> {
        let profiles = self.clone();
        Gamut::new(move |c| profiles.scoped(|| active_printable(c)))
    }
}

/// RGB in the working space of the drawing a Color Picker opened on, 0 to 255: the numbers [`WorkingRgb`] gives while
/// that drawing is in front.
pub struct OwnerRgb(pub OwnerProfiles);

impl ColorModel for OwnerRgb {
    fn id(&self) -> &'static str {
        WorkingRgb.id()
    }
    fn name(&self) -> &'static str {
        WorkingRgb.name()
    }
    fn channels(&self) -> &[Channel] {
        static RGB: WorkingRgb = WorkingRgb;
        RGB.channels()
    }
    fn from_srgb(&self, c: Srgba) -> ModelValues {
        self.0.scoped(|| WorkingRgb.from_srgb(c))
    }
    fn to_srgb(&self, v: &[f32; MAX_CHANNELS]) -> Srgba {
        self.0.scoped(|| WorkingRgb.to_srgb(v))
    }
    fn default_on(&self) -> DefaultOn {
        WorkingRgb.default_on()
    }
}

/// The color profiles a dialog's draft was made with.
#[derive(Clone, Debug)]
pub struct ColorContext {
    /// The document's profiles.
    pub profiles: Arc<cms::Cms>,
    generation: u64,
}

impl ColorContext {
    /// The context of `doc`.
    pub fn new(doc: &vectorcraft_doc::Document) -> Self {
        // Read the generation first so a registry change during profile lookup invalidates the draft.
        let generation = cms::profiles_generation();
        Self { profiles: vectorcraft_engine::cmd::colormgmt::doc_cms(doc), generation }
    }

    /// Compare the owner, even while another document is active. Registry changes also invalidate
    /// the draft because a profile can be replaced under the same name.
    pub fn validate(&self, doc: &vectorcraft_doc::Document) -> Result<(), String> {
        if self.generation != cms::profiles_generation() || self.profiles.settings() != vectorcraft_engine::cmd::colormgmt::doc_cms(doc).settings() {
            return Err(tl!("The color settings changed. Reopen this dialog to continue.").to_owned());
        }
        Ok(())
    }
}
