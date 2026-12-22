//! Color contexts of dialogs bound to a drawing: the opening context for drafts whose numeric colors must not
//! outlive their interpretation, and the profiles an open dialog shows its colors through.

use std::sync::{Arc, PoisonError, RwLock};

use vectorcraft_color::cms;

/// The profiles a dialog bound to a drawing shows that drawing's colors through while another drawing is in front.
/// The dialog's rows and the app hold clones of one handle: the app sets it as the front drawing or the owner's
/// profiles change ([`super::color_picker`]), and the rows draw inside [`OwnerProfiles::scoped`].
#[derive(Clone, Default)]
pub(crate) struct OwnerProfiles(Arc<RwLock<Followed>>);

/// The profiles of the drawing a dialog opened on, as of its last change.
#[derive(Clone, Default)]
struct Followed {
    profiles: Option<Arc<cms::Cms>>,
    /// Whether that drawing is in front, where the active profiles are its own.
    in_front: bool,
}

impl OwnerProfiles {
    /// Takes the profiles of `owner`, which is in front with `in_front`. A closed owner (`None`) leaves the profiles it
    /// had.
    pub(super) fn follow(&self, owner: Option<&vectorcraft_doc::Document>, in_front: bool) {
        let mut followed = self.0.write().unwrap_or_else(PoisonError::into_inner);
        if let Some(owner) = owner {
            followed.profiles = Some(vectorcraft_engine::cmd::colormgmt::doc_cms(owner));
        }
        followed.in_front = in_front;
    }

    /// Runs `f` with the owner's profiles as the active ones, so [`crate::panels::srgba`], [`vectorcraft_color::Color::to_hex`]
    /// and the display conversions in it read the owner's colors.
    pub(super) fn scoped<R>(&self, f: impl FnOnce() -> R) -> R {
        let followed = self.0.read().unwrap_or_else(PoisonError::into_inner).clone();
        match followed.profiles {
            Some(profiles) if !followed.in_front => cms::with_active(profiles, f),
            _ => f(),
        }
    }

    /// The owner's profiles as of its last change, also once it has closed. `None` before they are known.
    pub(super) fn last_known(&self) -> Option<Arc<cms::Cms>> {
        self.0.read().unwrap_or_else(PoisonError::into_inner).profiles.clone()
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

    /// A dialog shows its colors through the active profiles while its drawing is in front, and through that drawing's
    /// own while another one is, also once its drawing has closed.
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
            assert_eq!(shown(), active, "before its drawing's profiles are known");
            profiles.follow(Some(&doc), true);
            assert_eq!(shown(), active, "in front");
            profiles.follow(None, false);
            assert_eq!(shown(), own, "closed while it was in front");
            profiles.follow(Some(&doc), false);
            assert_eq!(shown(), own, "behind another drawing");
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
