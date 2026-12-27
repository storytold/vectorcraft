/// Installed plug-ins are process-wide. Tests that install filter plug-ins under a name another
/// test also installs, or that check how plug-ins sharing a name are told apart, hold this lock
/// while their plug-ins are installed, so each sees only its own plug-ins under that name.
pub(super) static SHARED_PLUGIN_NAMES: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Formats a decimal fixture with the system region used by the UI.
pub(crate) fn regional_text(text: &str) -> String {
    let decimal = craft::i18n::Format::new(&craft::i18n::Region::system(), craft::i18n::Digits::Latin).number_ungrouped(0.1, 1);
    let mark = decimal.strip_prefix('0').unwrap().strip_suffix('1').unwrap();
    text.replace('.', mark)
}
