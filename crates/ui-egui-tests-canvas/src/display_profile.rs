use craft::cms::Profile;

pub(crate) use vectorcraft_ui_egui::display_profile::*;

pub(crate) mod tests {
    use super::*;

    include!("../../ui-egui/src/tests/support/display_profile/tests.rs");

    fn reading(found: Found) -> Reading {
        Reading { display: Some("DP-1".into()), found }
    }

    #[test]
    fn a_display_profile_is_converted_into_while_the_preference_is_on() {
        let d = DisplayProfile::default();
        assert_eq!(d.status(true)["source"], "unsupported");
        assert!(d.transform(true).is_none() && d.key(true) == 0);
        d.pending();
        assert_eq!(d.status(true)["source"], "pending");
        assert!(d.report(reading(Found::Profile { icc: p3(), from: "colord".into() })));
        let st = d.status(true);
        let name = Profile::parse(&p3()).unwrap().description;
        assert_eq!((st["source"].as_str(), st["applied"].as_bool(), st["profile"].as_str()), (Some("profile"), Some(true), Some(name.as_str())));
        assert_eq!((st["display"].as_str(), st["from"].as_str(), st["osManaged"].as_bool()), (Some("DP-1"), Some("colord"), Some(false)));
        assert!(d.transform(true).is_some());
        let key = d.key(true);
        assert_ne!(key, 0);
        // Off: nothing is converted, and frames don't depend on the profile.
        assert!(d.transform(false).is_none());
        assert_eq!((d.key(false), d.status(false)["applied"].as_bool()), (0, Some(false)));
        // The same profile again changes nothing.
        assert!(!d.report(reading(Found::Profile { icc: p3(), from: "colord".into() })));
        assert_eq!(d.key(true), key);
        // The system takes over: nothing is converted.
        assert!(d.report(reading(Found::System("Windows manages this display's colors".into()))));
        let st = d.status(true);
        assert_eq!((st["source"].as_str(), st["applied"].as_bool(), st["osManaged"].as_bool()), (Some("system"), Some(false), Some(true)));
        assert_eq!(d.key(true), 0);
        // The profile back: a new key, so frames drawn before are drawn again.
        d.report(reading(Found::Profile { icc: p3(), from: "colord".into() }));
        assert!(d.key(true) > key);
    }

    #[test]
    fn a_reading_is_requested_only_with_the_preference_on_and_a_reader() {
        let d = DisplayProfile::default();
        assert_eq!(d.request_read(true).unwrap_err(), "this build doesn't read display profiles");
        d.attach_reader();
        assert_eq!(d.request_read(false).unwrap_err(), "turn on Use Monitor Profile for Canvas first");
        assert!(!d.read_requested() && !d.take_request(), "a refused request is not queued");
        d.request_read(true).unwrap();
        d.request_read(true).unwrap();
        assert_eq!(d.status(true)["readRequested"].as_bool(), Some(true));
        // Two requests before the reading starts make one reading.
        assert!(d.take_request());
        assert!(!d.take_request());
        assert_eq!(d.status(true)["readRequested"].as_bool(), Some(false));
    }

    #[test]
    fn a_profile_that_can_t_be_used_leaves_the_canvas_srgb_and_says_why() {
        let d = DisplayProfile::default();
        let cmyk = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::GENERIC_CMYK).unwrap().to_vec();
        assert!(d.report(reading(Found::Profile { icc: cmyk, from: "printer.icc".into() })));
        let st = d.status(true);
        assert_eq!((st["source"].as_str(), st["applied"].as_bool()), (Some("none"), Some(false)));
        assert!(st["reason"].as_str().is_some_and(|r| r.starts_with("printer.icc: ")), "{st}");
        assert!(d.transform(true).is_none());
        d.report(reading(Found::Profile { icc: vec![1, 2, 3], from: "broken.icc".into() }));
        let st = d.status(true);
        assert_eq!((st["source"].as_str(), st["applied"].as_bool()), (Some("none"), Some(false)));
        assert!(st["reason"].as_str().is_some_and(|r| r.starts_with("broken.icc: ")), "{st}");
        // An sRGB display profile converts nothing.
        let mut srgb = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::SRGB).unwrap().to_vec();
        srgb[12..16].copy_from_slice(b"mntr");
        d.report(reading(Found::Profile { icc: srgb, from: "sRGB.icc".into() }));
        assert_eq!((d.status(true)["source"].as_str(), d.status(true)["applied"].as_bool()), (Some("srgbProfile"), Some(false)));
        assert!(d.transform(true).is_none());
    }
}
