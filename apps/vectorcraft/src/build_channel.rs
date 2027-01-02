//! The build-time channel and version, shared by the build scripts of the desktop app and
//! `vectorcraft-cli` and by the tests here.

use std::env::VarError;

/// The environment variables [`built_version`] reads that can change between builds.
pub const VARIABLES: [&str; 3] = ["VECTORCRAFT_BUILD_CHANNEL", "VECTORCRAFT_VERSION", "VECTORCRAFT_OVERRIDE_VERSION"];

/// Is this a Nightly build, and the version it reports, from the build script's environment `var`:
/// the package version for a stable build, the feed identity for a Nightly. A Nightly without a
/// valid identity and an unknown channel are errors.
pub fn built_version(var: impl Fn(&str) -> Result<String, VarError>) -> Result<(bool, String), String> {
    match var("VECTORCRAFT_BUILD_CHANNEL").as_deref() {
        Ok("nightly-v1") => {}
        // An empty value (an unset CI input) means the default stable build.
        Ok("stable" | "") | Err(VarError::NotPresent) => {
            return var("CARGO_PKG_VERSION").map(|version| (false, version)).map_err(|e| format!("CARGO_PKG_VERSION: {e}"));
        }
        Ok(other) => return Err(format!("unsupported VECTORCRAFT_BUILD_CHANNEL {other:?} (expected stable or nightly-v1)")),
        Err(VarError::NotUnicode(_)) => return Err("VECTORCRAFT_BUILD_CHANNEL is not valid Unicode".to_string()),
    }
    // The shared nightly workflow sets the first, this app's own packaging scripts the second.
    ["VECTORCRAFT_VERSION", "VECTORCRAFT_OVERRIDE_VERSION"]
        .into_iter()
        .find_map(|name| var(name).ok().filter(|value| !value.is_empty()))
        .filter(|version| is_nightly_version(version))
        .map(|version| (true, version))
        .ok_or_else(|| {
            "nightly-v1 requires an explicit VECTORCRAFT_VERSION feed identity (X.Y.Z-nightly.YYYYMMDD.<run>.<attempt>.g<sha12>)".to_string()
        })
}

/// A nightly feed identity: `X.Y.Z-nightly.YYYYMMDD.<run>.<attempt>.g<sha12>`, exactly.
pub fn is_nightly_version(version: &str) -> bool {
    let Some((base, suffix)) = version.split_once("-nightly.") else { return false };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let base: Vec<_> = base.split('.').collect();
    let parts: Vec<_> = suffix.split('.').collect();
    base.len() == 3
        && base.iter().all(|s| digits(s))
        && parts.len() == 4
        && parts[0].len() == 8
        && digits(parts[0])
        && digits(parts[1])
        && digits(parts[2])
        && parts[3].strip_prefix('g').is_some_and(|sha| sha.len() == 12 && sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

pub fn windows_icon_path(nightly: bool) -> &'static str {
    if nightly { "../../assets/app-icon/vectorcraft-nightly.ico" } else { "../../assets/app-icon/vectorcraft.ico" }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_resource_uses_the_flavor_specific_icon_without_changing_stable() {
        assert_eq!(windows_icon_path(false), "../../assets/app-icon/vectorcraft.ico");
        assert_eq!(windows_icon_path(true), "../../assets/app-icon/vectorcraft-nightly.ico");
    }

    /// [`built_version`] with `set` as the environment, beside the package version 0.24.1. It reads
    /// no other variable than those the build scripts watch.
    fn built(set: &[(&str, &str)]) -> Result<(bool, String), String> {
        let package = ("CARGO_PKG_VERSION", "0.24.1");
        built_version(|name| {
            assert!(name == package.0 || VARIABLES.contains(&name), "{name} is not in VARIABLES");
            set.iter().chain([&package]).find(|(key, _)| *key == name).map(|(_, value)| value.to_string()).ok_or(VarError::NotPresent)
        })
    }

    #[test]
    fn a_nightly_reports_its_feed_identity_and_a_stable_build_its_package_version() {
        const NIGHTLY: &str = "0.25.0-nightly.20261124.17.1.gabcdef012345";
        let nightly = ("VECTORCRAFT_BUILD_CHANNEL", "nightly-v1");
        for name in ["VECTORCRAFT_VERSION", "VECTORCRAFT_OVERRIDE_VERSION"] {
            assert_eq!(built(&[nightly, (name, NIGHTLY)]), Ok((true, NIGHTLY.to_string())), "{name}");
            assert!(built(&[nightly, (name, "0.24.1")]).is_err_and(|e| e.contains("feed identity")), "{name}");
            // Only the channel makes a Nightly.
            assert_eq!(built(&[(name, NIGHTLY)]), Ok((false, "0.24.1".to_string())), "{name}");
        }
        // An empty VECTORCRAFT_VERSION is an unset one.
        assert_eq!(built(&[nightly, ("VECTORCRAFT_VERSION", ""), ("VECTORCRAFT_OVERRIDE_VERSION", NIGHTLY)]), Ok((true, NIGHTLY.to_string())));
        // VECTORCRAFT_VERSION wins over VECTORCRAFT_OVERRIDE_VERSION.
        const OTHER: &str = "0.25.0-nightly.20261125.18.1.gabcdef012345";
        assert_eq!(built(&[nightly, ("VECTORCRAFT_VERSION", NIGHTLY), ("VECTORCRAFT_OVERRIDE_VERSION", OTHER)]), Ok((true, NIGHTLY.to_string())));
        assert!(built(&[nightly]).is_err_and(|e| e.contains("feed identity")));
        let not_unicode = built_version(|_| Err(VarError::NotUnicode("channel".into())));
        assert!(not_unicode.is_err_and(|e| e.contains("not valid Unicode")));
        for stable in ["", "stable"] {
            assert_eq!(built(&[("VECTORCRAFT_BUILD_CHANNEL", stable)]), Ok((false, "0.24.1".to_string())), "{stable:?}");
        }
        assert!(built(&[("VECTORCRAFT_BUILD_CHANNEL", "beta")]).is_err_and(|e| e.contains("beta")));
    }

    #[test]
    fn explicit_feed_identity_is_required_for_a_nightly_build() {
        assert!(is_nightly_version("0.24.1-nightly.20261124.17.1.gabcdef012345"));
        for invalid in [
            "",
            "0.24.1",
            "0.24.1-nightly",
            "0.24.1-nightly.20261124",
            "0.24.1-nightly.20261124.17.1.gABCDEF012345",
            "0.24.1-nightly.20261124.17.1.gabcdef012345\n",
        ] {
            assert!(!is_nightly_version(invalid), "{invalid:?}");
        }
    }

    #[test]
    fn version_cannot_inject_a_path_or_an_extra_build_directive() {
        for invalid in [
            "../0.24.1-nightly.20261124.1.1.gabcdef012345",
            "0.24.1-nightly.20261124.1.1.gabcdef012345/other",
            "0.24.1-nightly.20261124.1.1.gabcdef012345\ncargo:rustc-cfg=other",
        ] {
            assert!(!is_nightly_version(invalid));
        }
    }
}
