mod flatpak_updates;

mod tests {
    include!("../../ui-egui/src/tests/support/updates_ui/tests.rs");

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn mac_updates_select_the_native_vectorcraft_installer() {
        use craft::update::{Arch, Asset, Os, PackageKind, Platform, pick_asset};

        let mut release = release_99();
        let universal = "vectorcraft-99.0.0-macos-universal.dmg";
        let intel = "vectorcraft-99.0.0-macos-x86_64.dmg";
        let silicon = "vectorcraft-99.0.0-macos-aarch64.dmg";
        release.assets = [universal, intel, silicon].map(|name| Asset { name: name.into(), ..Default::default() }).into();
        let stems: Vec<_> = crate::UPDATE_APP.stems().collect();
        for (arch, expected) in [(Arch::X64, intel), (Arch::Arm64, silicon)] {
            let selected = pick_asset(&release, &stems, Platform { os: Os::MacOs, arch }, &[PackageKind::Dmg]);
            assert_eq!(selected.map(|(asset, _)| asset.name.as_str()), Some(expected));
        }
    }
}
