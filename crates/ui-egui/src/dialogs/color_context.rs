//! Opening color context for drafts whose numeric colors must not outlive their interpretation.

use std::sync::Arc;

use vectorcraft_color::cms;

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
