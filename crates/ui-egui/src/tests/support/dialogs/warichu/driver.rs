/// Steps a focused number field up once and clicks the dialog's OK button.
pub fn step_number_and_ok(panel: &mut crate::tests::panel_harness::Panel, label: &str) {
    panel.frame();
    let field = panel.rect_role(label, craft::ui::contract::Role::SPIN_BUTTON).center();
    panel.click_at(field);
    panel.key(egui::Key::ArrowUp, egui::Modifiers::NONE);
    panel.key(egui::Key::Tab, egui::Modifiers::NONE);
    panel.click("OK");
}
