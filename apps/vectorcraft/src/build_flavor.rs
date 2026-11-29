//! Build-time channel is distinct from a launch selector. A runtime environment cannot promote a
//! stable build, and a nightly build self-isolates into its canonical nightly profile root (or the
//! profile root supplied by ArtCraft Launcher).

pub use craft_nightly::BuildFlavor;

pub const COMPILED: BuildFlavor = if cfg!(vectorcraft_nightly_v1) { BuildFlavor::NightlyV1 } else { BuildFlavor::Stable };

pub fn version(flavor: BuildFlavor, stable: &str) -> String {
    match flavor {
        BuildFlavor::Stable => stable.to_string(),
        BuildFlavor::NightlyV1 => format!("{stable} (nightly-v1)"),
    }
}

#[cfg(test)]
mod tests {
    use super::{BuildFlavor, version};

    #[test]
    fn version_labels_nightly_without_changing_stable() {
        assert_eq!(version(BuildFlavor::Stable, "0.24.1"), "0.24.1");
        assert_eq!(version(BuildFlavor::NightlyV1, "0.24.1"), "0.24.1 (nightly-v1)");
    }
}
