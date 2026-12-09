//! Build-time channel is distinct from a launch selector. A runtime environment cannot promote a
//! stable build, and a nightly build self-isolates into its canonical nightly profile root (or the
//! profile root supplied by ArtCraft Launcher).

pub use craft_nightly::BuildFlavor;

pub const COMPILED: BuildFlavor = if cfg!(vectorcraft_nightly_v1) { BuildFlavor::NightlyV1 } else { BuildFlavor::Stable };

/// An exact plain version query, before resolving any profile or environment paths.
pub fn version_query(args: &[std::ffi::OsString]) -> bool {
    matches!(args, [arg] if arg == "--version" || arg == "-V")
}

pub fn version(flavor: BuildFlavor, stable: &str) -> String {
    match flavor {
        BuildFlavor::Stable => stable.to_string(),
        BuildFlavor::NightlyV1 => format!("{stable} (nightly-v1)"),
    }
}

#[cfg(test)]
mod tests {
    use super::{BuildFlavor, version, version_query};

    #[test]
    fn plain_version_query_is_exact() {
        assert!(version_query(&["--version".into()]));
        assert!(version_query(&["-V".into()]));
        assert!(!version_query(&["--".into(), "--version".into()]));
        assert!(!version_query(&[]));
    }

    #[test]
    fn version_labels_nightly_without_changing_stable() {
        assert_eq!(version(BuildFlavor::Stable, "0.24.1"), "0.24.1");
        assert_eq!(version(BuildFlavor::NightlyV1, "0.24.1"), "0.24.1 (nightly-v1)");
    }
}
