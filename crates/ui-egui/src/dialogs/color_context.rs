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
pub(crate) struct OwnerProfiles(Arc<RwLock<Option<Arc<cms::Cms>>>>);

impl OwnerProfiles {
    /// The profiles of the active drawing, for a dialog that opens on it.
    pub(super) fn of_active(app: &crate::VectorcraftApp) -> Self {
        Self::new(app.session.active().map(|st| vectorcraft_engine::cmd::colormgmt::doc_cms(&st.doc)))
    }

    /// Starts with the supplied profiles.
    pub(super) fn new(profiles: Option<Arc<cms::Cms>>) -> Self {
        Self(Arc::new(RwLock::new(profiles)))
    }

    /// Takes the profiles of `owner`. A closed owner (`None`) leaves the profiles it had.
    pub(super) fn follow(&self, owner: Option<&vectorcraft_doc::Document>) {
        if let Some(owner) = owner {
            *self.0.write().unwrap_or_else(PoisonError::into_inner) = Some(vectorcraft_engine::cmd::colormgmt::doc_cms(owner));
        }
    }

    /// Runs `f` with the owner's profiles as the active ones, so [`crate::panels::srgba`], [`vectorcraft_color::Color::to_hex`]
    /// and the display conversions in it read the owner's colors.
    pub(super) fn scoped<R>(&self, f: impl FnOnce() -> R) -> R {
        match self.last_known() {
            Some(profiles) => cms::with_active(profiles, f),
            None => f(),
        }
    }

    /// The owner's profiles as of its last change, also once it has closed. `None`: the dialog opened with no drawing.
    pub(super) fn last_known(&self) -> Option<Arc<cms::Cms>> {
        self.0.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The printable test of [`crate::panels::color::gamut`] in the owner's CMYK space.
    pub(super) fn gamut(&self) -> Gamut<'static> {
        let profiles = self.clone();
        Gamut::new(move |c| profiles.scoped(|| active_printable(c)))
    }
}

/// RGB in the working space of the drawing a Color Picker opened on, 0 to 255: the numbers [`WorkingRgb`] gives while
/// that drawing is in front.
pub(super) struct OwnerRgb(pub(super) OwnerProfiles);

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

#[derive(Clone, Debug)]
pub(super) struct ColorContext {
    pub(super) profiles: Arc<cms::Cms>,
    generation: u64,
}

impl ColorContext {
    pub(super) fn new(doc: &vectorcraft_doc::Document) -> Self {
        // Read the generation first so a registry change during profile lookup invalidates the draft.
        let generation = cms::profiles_generation();
        Self { profiles: vectorcraft_engine::cmd::colormgmt::doc_cms(doc), generation }
    }

    /// Compare the owner, even while another document is active. Registry changes also invalidate
    /// the draft because a profile can be replaced under the same name.
    pub(super) fn validate(&self, doc: &vectorcraft_doc::Document) -> Result<(), String> {
        if self.generation != cms::profiles_generation() || self.profiles.settings() != vectorcraft_engine::cmd::colormgmt::doc_cms(doc).settings() {
            return Err(tl!("The color settings changed. Reopen this dialog to continue.").to_owned());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dialog shows its colors through its own drawing's profiles while another drawing's are active, also once its
    /// drawing has closed, and through the active ones when it has no drawing.
    #[test]
    fn owner_profiles_outlive_the_drawing() {
        let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
        doc.color_profiles.rgb = Some(cms::DISPLAY_P3.into());
        let color = vectorcraft_color::Color::rgb8(42, 123, 157);
        let own = cms::with_active(vectorcraft_engine::cmd::colormgmt::doc_cms(&doc), || color.to_hex());
        // The active profile is this test's own: other tests change the process's.
        let srgb = cms::ColorSettings { rgb: cms::SRGB.into(), ..Default::default() };
        cms::with_active(Arc::new(cms::Cms::new(&srgb).unwrap()), || {
            let active = color.to_hex();
            assert_ne!(own, active, "the two profiles show the color differently");
            let profiles = OwnerProfiles::default();
            let shown = || profiles.scoped(|| color.to_hex());
            assert_eq!(shown(), active, "with no drawing");
            profiles.follow(Some(&doc));
            assert_eq!(shown(), own, "another drawing's profiles are active");
            profiles.follow(None);
            assert_eq!(shown(), own, "its drawing has closed");
        });
    }

    /// Working settings and same-name profile replacement invalidate drafts even without a document edit.
    /// Global profile registration requires an isolated process.
    #[test]
    fn color_context_tracks_working_settings_and_profile_replacement() {
        if !crate::testing::in_own_process("dialogs::color_context::tests::color_context_tracks_working_settings_and_profile_replacement") {
            return;
        }
        let bytes = cms::icc_bytes(cms::SRGB).unwrap();
        let name = "Draft context test";
        cms::register_icc(&bytes, Some(name.into())).unwrap();
        let mut doc = vectorcraft_doc::Document::new(100.0, 100.0);
        doc.color_profiles.rgb = Some(name.into());
        let context = ColorContext::new(&doc);
        assert!(context.validate(&doc).is_ok());
        cms::register_icc(&cms::icc_bytes(cms::DISPLAY_P3).unwrap(), Some(name.into())).unwrap();
        assert!(context.validate(&doc).is_err(), "same-name replacements invalidate retained transforms");
        assert!(ColorContext::new(&doc).validate(&doc).is_ok());
        cms::unregister_icc(name);
        doc.color_profiles.rgb = None;
        let context = ColorContext::new(&doc);
        cms::set_active(&cms::ColorSettings { rgb: cms::DISPLAY_P3.into(), ..Default::default() }).unwrap();
        assert!(context.validate(&doc).is_err(), "unassigned documents follow changed working settings");
        assert!(ColorContext::new(&doc).validate(&doc).is_ok());
    }
}
