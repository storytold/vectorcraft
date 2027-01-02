/// Every test here reads or changes the process-wide proof view or colour settings: one at a time.
/// Tests that switch the Color Settings away from the defaults live in `tests/it/color_settings.rs`
/// (their own process): every colour shown or rendered goes through them, so no lock could cover
/// all the tests that would see the change. A unit test that assigns its front document a profile
/// other than the working space changes the active settings the same way until another document
/// comes to the front: it starts with `crate::tests::in_own_process`, which runs it again in a
/// child process.
pub static GLOBAL: Mutex<()> = Mutex::new(());

/// Sets the default proof view when made and again when dropped, also after a failed assertion,
/// so the next test starts from the default view.
pub struct DefaultView;

impl DefaultView {
    pub fn new() -> Self {
        vectorcraft_render::proof::set_view(Default::default());
        DefaultView
    }
}

impl Drop for DefaultView {
    fn drop(&mut self) {
        vectorcraft_render::proof::set_view(Default::default());
    }
}
