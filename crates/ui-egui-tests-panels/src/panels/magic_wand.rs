use vectorcraft_ui_egui::VectorcraftApp;

pub(crate) use vectorcraft_ui_egui::panels::magic_wand::*;

mod tests {
    use super::*;

    #[test]
    fn each_tolerance_field_has_its_own_accessible_name() {
        use craft::ui::contract::Role;
        use craft::ui::testing::Fixture;

        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let mut fixture = Fixture::new(move |ui| show(&mut app, ui));
        fixture.settle();
        let names: Vec<_> = fixture.by_role(Role::SPIN_BUTTON).into_iter().filter_map(|field| fixture.tree().name_of(field.node)).collect();
        assert_eq!(names, ["Tolerance: Fill Color", "Tolerance: Stroke Color", "Tolerance: Stroke Weight", "Tolerance: Opacity"]);
        assert_eq!(fixture.texts().iter().filter(|run| run.text == "Tolerance:").count(), 4);
    }
}
