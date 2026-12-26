pub(crate) use vectorcraft_ui_egui::os_window::*;

mod tests {
    use super::*;

    #[test]
    fn the_nightly_identity_is_distinct_and_never_enables_stable_services() {
        assert_eq!(id_for(LaunchIdentity::Stable), APP_ID);
        assert_ne!(id_for(LaunchIdentity::NightlyV1), APP_ID);
        assert_ne!(name_for(LaunchIdentity::Stable), name_for(LaunchIdentity::NightlyV1));
        assert!(stable_services_for(LaunchIdentity::Stable));
        assert!(!stable_services_for(LaunchIdentity::NightlyV1));
    }

    #[test]
    fn the_two_nightly_ids_are_the_contract_ones() {
        // The package and bundle identity ends in `.nightly`; the window and AUMID in `.nightly-v1`.
        assert_eq!(id_for(LaunchIdentity::NightlyV1), NIGHTLY_APP_ID);
        assert!(NIGHTLY_PACKAGE_ID.ends_with(".nightly"), "{NIGHTLY_PACKAGE_ID}");
        assert_eq!(NIGHTLY_APP_ID.strip_suffix("-v1"), Some(NIGHTLY_PACKAGE_ID), "the window id is the package id plus -v1");
        // The packaging publishes the same package id.
        let plist = include_str!("../../../packaging/macos/nightly_plist.py");
        assert_eq!(assigned(plist, "IDENTIFIER", false), Some(NIGHTLY_PACKAGE_ID), "nightly_plist.py");
        let lib = include_str!("../../../packaging/macos/nightly-lib.sh");
        assert_eq!(assigned(lib, "MAC_NIGHTLY_ID", true), Some(NIGHTLY_PACKAGE_ID), "nightly-lib.sh");
    }

    /// The value of the last uncommented top-level `name = value` or `name=value` line, with one pair of
    /// single or double quotes removed and a trailing `#` comment after the value ignored. With `shell`, a `#`
    /// after a closing quote starts a comment only when whitespace comes before it; Python needs no whitespace.
    fn assigned<'a>(source: &'a str, name: &str, shell: bool) -> Option<&'a str> {
        source
            .lines()
            .filter_map(|line| {
                let rest = line.strip_prefix(name)?.trim_start().strip_prefix('=')?.trim();
                let quoted = ['\'', '"'].iter().find_map(|q| {
                    let inner = rest.strip_prefix(*q)?;
                    let end = inner.find(*q)?;
                    let after = &inner[end + 1..];
                    let comment = (!shell || after.starts_with(char::is_whitespace)) && after.trim_start().starts_with('#');
                    (after.trim().is_empty() || comment).then(|| &inner[..end])
                });
                let bare = rest.split_once(" #").map_or(rest, |(value, _)| value.trim_end());
                Some(quoted.unwrap_or(bare))
            })
            .next_back()
    }

    #[test]
    fn assigned_reads_the_active_line_in_either_quote_style() {
        for shell in [false, true] {
            assert_eq!(assigned("# ID='old'\nID=\"new\"\n", "ID", shell), Some("new"));
            assert_eq!(assigned("ID = 'a'\n", "ID", shell), Some("a"));
            assert_eq!(assigned("IDX='a'\n", "ID", shell), None);
            assert_eq!(assigned("ID = 'a'  # bundle ID\n", "ID", shell), Some("a"));
            assert_eq!(assigned("ID=\"a\" # bundle ID\n", "ID", shell), Some("a"));
            assert_eq!(assigned("ID=a # bundle ID\n", "ID", shell), Some("a"));
        }
        // In Python a `#` right after the closing quote starts a comment; in a shell it is part of the word.
        assert_eq!(assigned("ID='a'#b\n", "ID", false), Some("a"));
        assert_eq!(assigned("ID='a'#b\n", "ID", true), Some("'a'#b"));
    }

    #[test]
    fn the_settings_app_id_is_neither_the_window_id_nor_channel_specific() {
        assert_eq!(SETTINGS_APP_ID, "vectorcraft");
        assert_ne!(SETTINGS_APP_ID, APP_ID);
        assert_ne!(SETTINGS_APP_ID, id_for(LaunchIdentity::NightlyV1));
    }

    #[test]
    fn unselected_windows_carry_the_stable_app_id() {
        assert_eq!(builder().app_id.as_deref(), Some(APP_ID));
    }

    #[test]
    fn only_a_non_empty_version_is_kept() {
        assert!(set_version("").is_err());
    }
}
