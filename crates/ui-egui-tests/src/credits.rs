pub(crate) use vectorcraft_ui_egui::credits::*;

mod tests {
    use super::*;

    /// build.rs bakes a display or real name only for a login whose people.toml entry is verified;
    /// this keeps that rule from silently loosening.
    #[test]
    fn every_baked_name_has_its_owners_consent() {
        let json: serde_json::Value = serde_json::from_str(include_str!("../../../contributors/contributors.json")).unwrap();
        let people = include_str!("../../../contributors/people.toml");
        let rows = json["contributors"].as_array().cloned().unwrap_or_default();
        for c in CONTRIBUTORS.iter().filter(|c| c.display_name.is_some() || c.real_name.is_some()) {
            let verified = rows.iter().any(|r| r["login"] == c.login && r["people_entry"] == true);
            assert!(verified, "{} has a baked name without a verified entry", c.login);
            let header = people.contains(&format!("[people.{}]", c.login)) || people.contains(&format!("[people.\"{}\"]", c.login));
            assert!(header, "{} has no [people.{}] entry", c.login, c.login);
        }
    }
}
