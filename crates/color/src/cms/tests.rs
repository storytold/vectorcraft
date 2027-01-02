use super::*;

fn cms() -> Cms {
    Cms::new(&ColorSettings::default()).unwrap()
}

/// Without black-point compensation, relative colorimetric reproduces in-gamut colours exactly.
fn cms_no_bpc() -> Cms {
    Cms::new(&ColorSettings { bpc: false, ..Default::default() }).unwrap()
}

#[test]
fn os_opt_out_reconciles_only_unavailable_working_models() {
    // Synthetic profiles stay in this test's memory. The local availability condition models
    // clearing installed profiles without touching folders, global registries or the opt-out.
    let rgb = IccProfile::from_bytes(Some("Reconciliation RGB".into()), &icc::builtin_rgb_bytes(DISPLAY_P3).unwrap()).unwrap();
    let press = GenericCmyk::new(generic::swop_like());
    let separate = |l| press.from_lab(l, Intent::RelativeColorimetric, false);
    let cmyk_bytes = icc::encode(
        &icc::cmyk_profile("Reconciliation CMYK", press.paper_xyz(), icc::NO_COPYRIGHT, |c| press.to_lab_rel(c), separate, separate).unwrap(),
    );
    let cmyk = IccProfile::from_bytes(None, &cmyk_bytes).unwrap();
    let settings = ColorSettings {
        rgb: rgb.name.clone(),
        cmyk: cmyk.name.clone(),
        intent: Intent::Saturation,
        bpc: false,
        rgb_policy: Policy::Convert,
        cmyk_policy: Policy::PreserveNumbers,
        ask_mismatch_open: true,
        ask_mismatch_paste: true,
        ask_missing_open: true,
    };
    for (keep_rgb, keep_cmyk) in [(true, true), (false, true), (true, false), (false, false)] {
        let available = |name: &str, kind| {
            (keep_rgb && name == rgb.name && kind == rgb.kind)
                || (keep_cmyk && name == cmyk.name && kind == cmyk.kind)
                || (name == SRGB && kind == ProfileKind::Rgb)
                || (name == GENERIC_CMYK && kind == ProfileKind::Cmyk)
        };
        assert_eq!(reconcile_working_settings(&settings, false, available), settings, "ordinary lookup failures retain the working settings");
        let defaults = ColorSettings::default();
        assert_eq!(reconcile_working_settings(&defaults, true, available), defaults, "disabled startup keeps the built-in defaults");
        let expected = ColorSettings {
            rgb: if keep_rgb { rgb.name.clone() } else { SRGB.into() },
            cmyk: if keep_cmyk { cmyk.name.clone() } else { GENERIC_CMYK.into() },
            ..settings.clone()
        };
        let reconciled = reconcile_working_settings(&settings, true, available);
        assert_eq!(reconciled, expected);
        assert_eq!(reconcile_working_settings(&reconciled, true, available), expected, "repeated reconciliation preserves valid settings");
    }
}

fn de(a: [f32; 3], b: [f32; 3]) -> f32 {
    delta_e2000(lab::srgb_to_lab(a), lab::srgb_to_lab(b))
}

#[test]
fn intents_parse_and_name() {
    // The id settings save and the label the menu shows both read back, in any case and spacing.
    assert_eq!(Intent::RelativeColorimetric.id(), "relative");
    assert_eq!(Intent::parse("relative"), Some(Intent::RelativeColorimetric));
    assert_eq!(Intent::parse("Relative Colorimetric"), Some(Intent::RelativeColorimetric));
    assert_eq!(Intent::parse("absolute_colorimetric"), Some(Intent::AbsoluteColorimetric));
    assert_eq!(Intent::parse("PERCEPTUAL"), Some(Intent::Perceptual));
    assert_eq!(Intent::parse("bogus"), None);
    assert_eq!(Intent::parse(""), None);
}

#[test]
fn srgb_via_craft_cms_matches_analytic() {
    // The built-in sRGB ICC profile through craft-cms agrees with our analytic sRGB maths.
    let p = icc::builtin_rgb(SRGB).unwrap();
    for rgb in [[0.2, 0.5, 0.8], [1.0, 0.0, 0.0], [0.5, 0.5, 0.5]] {
        let out = p.to_srgb(&rgb, Intent::RelativeColorimetric).unwrap();
        assert!(de(out, rgb) < 0.5, "{rgb:?} → {out:?}");
    }
}

#[test]
fn paper_white_and_rich_black() {
    let c = cms();
    assert_eq!(c.srgb_to_cmyk([1.0, 1.0, 1.0], Intent::RelativeColorimetric), [0.0; 4]);
    let k = c.srgb_to_cmyk([0.0, 0.0, 0.0], Intent::RelativeColorimetric);
    assert!(k[3] > 0.8, "black generation puts most of the black in K: {k:?}");
    assert!(k.iter().sum::<f32>() <= 3.0 + 1e-3, "TAC limit: {k:?}");
    assert!(k[0] > 0.3 && k[1] > 0.3 && k[2] > 0.3, "rich black: {k:?}");
    assert_eq!(c.cmyk_to_srgb([0.0; 4], false), [1.0, 1.0, 1.0]);
}

#[test]
fn rgb_cmyk_rgb_roundtrip_in_gamut() {
    let c = cms_no_bpc();
    for rgb in [[0.8, 0.6, 0.5], [0.5, 0.5, 0.5], [0.3, 0.45, 0.35], [0.9, 0.85, 0.3], [0.55, 0.4, 0.6], [0.35, 0.55, 0.7], [0.75, 0.75, 0.75]] {
        let cmyk = c.srgb_to_cmyk(rgb, Intent::RelativeColorimetric);
        let back = c.cmyk_to_srgb(cmyk, false);
        assert!(de(rgb, back) < 1.5, "{rgb:?} → {cmyk:?} → {back:?} ΔE {}", de(rgb, back));
    }
}

#[test]
fn cmyk_lab_cmyk_roundtrip() {
    let c = cms_no_bpc();
    for cmyk in [[0.2, 0.4, 0.6, 0.1], [0.0, 0.0, 0.0, 0.5], [0.5, 0.1, 0.0, 0.0], [0.1, 0.7, 0.3, 0.2]] {
        let l = c.cmyk_to_lab(cmyk);
        // Lab here is media-relative, i.e. what relative colorimetric reproduces exactly.
        let back = c.lab_to_cmyk(l, Intent::RelativeColorimetric);
        let l2 = c.cmyk_to_lab(back);
        assert!(delta_e2000(l, l2) < 1.0, "{cmyk:?} → {l:?} → {back:?} → {l2:?}");
    }
}

#[test]
fn gcr_puts_grey_into_black() {
    let k = cms().srgb_to_cmyk([0.4, 0.4, 0.4], Intent::RelativeColorimetric);
    assert!(k[3] > 0.2, "{k:?}");
    let spread = k[0].max(k[1]).max(k[2]) - k[0].min(k[1]).min(k[2]);
    assert!(spread < 0.2, "neutral stays balanced: {k:?}");
}

#[test]
fn gamut_warning() {
    let c = cms();
    assert!(c.out_of_gamut(&Color::rgb(0.0, 0.0, 1.0)), "sRGB blue is outside SWOP-like CMYK");
    assert!(c.out_of_gamut(&Color::rgb(0.0, 1.0, 0.0)), "sRGB green is outside");
    assert!(!c.out_of_gamut(&Color::rgb(0.8, 0.6, 0.5)), "skin tone is printable");
    assert!(!c.out_of_gamut(&Color::rgb(0.5, 0.5, 0.5)));
    assert!(!c.out_of_gamut(&Color::cmyk(1.0, 0.0, 0.0, 0.0)), "CMYK colours are in gamut by definition");
    // The uncalibrated device space has no gamut limits.
    let dev = Cms::new(&ColorSettings { cmyk: DEVICE_CMYK.into(), ..Default::default() }).unwrap();
    assert!(!dev.out_of_gamut(&Color::rgb(0.0, 0.0, 1.0)));
}

#[test]
fn intents_differ() {
    let c = cms();
    let blue = [0.0, 0.0, 1.0];
    let res: Vec<[f32; 4]> = Intent::ALL.iter().map(|i| c.srgb_to_cmyk(blue, *i)).collect();
    let dist = |a: [f32; 4], b: [f32; 4]| (0..4).map(|i| (a[i] - b[i]).abs()).sum::<f32>();
    assert!(dist(res[0], res[1]) > 0.02, "perceptual vs relative: {res:?}");
    assert!(dist(res[2], res[1]) > 0.02, "saturation vs relative: {res:?}");
    // Absolute colorimetry keeps the source white brighter than paper → less ink on light greys.
    let g = [0.88, 0.88, 0.88];
    let rel = c.srgb_to_cmyk(g, Intent::RelativeColorimetric);
    let abs = c.srgb_to_cmyk(g, Intent::AbsoluteColorimetric);
    assert!(rel.iter().sum::<f32>() > abs.iter().sum::<f32>() + 0.02, "{rel:?} vs {abs:?}");
    // Perceptual compresses in-gamut saturated colours too (relative leaves them alone).
    let red = lab::srgb_to_lab([0.8, 0.25, 0.25]);
    let pr = c.cmyk_to_lab(c.srgb_to_cmyk([0.8, 0.25, 0.25], Intent::Perceptual));
    let rr = c.cmyk_to_lab(c.srgb_to_cmyk([0.8, 0.25, 0.25], Intent::RelativeColorimetric));
    assert!(delta_e2000(rr, red) < delta_e2000(pr, red), "relative is closer for in-gamut colours");
}

/// Light tints of every hue print as light tints, and white prints as the bare paper.
#[test]
fn compressing_intents_keep_light_tints() {
    for press in [GENERIC_CMYK].into_iter().chain(measured::CONDITIONS.map(|c| c.name)) {
        let c = Cms::new(&ColorSettings { cmyk: press.into(), ..Default::default() }).unwrap();
        for intent in [Intent::Perceptual, Intent::Saturation] {
            assert_eq!(c.srgb_to_cmyk([1.0; 3], intent), [0.0; 4], "{press} {intent:?}");
            for (saturation, limit) in [(0.02, 2.0), (0.05, 4.5), (0.1, 9.0)] {
                for hue in 0..24u8 {
                    // Red, green and blue of the HSB color with full brightness.
                    let tint = [5.0, 3.0, 1.0].map(|n: f32| {
                        let k = (n + f32::from(hue) / 4.0) % 6.0;
                        1.0 - saturation * k.min(4.0 - k).clamp(0.0, 1.0)
                    });
                    let shown = c.cmyk_display_lab(c.srgb_to_cmyk(tint, intent));
                    let off = delta_e2000(shown, lab::srgb_to_lab(tint));
                    assert!(off < limit, "{press} {intent:?}: {tint:?} prints as {shown:?}, ΔE2000 {off:.1}");
                }
            }
        }
    }
}

/// Colors on fine ramps to white and to black change evenly, also from colors of a wide space.
#[test]
fn compressing_intents_have_no_steps_on_ramps_to_white_and_black() {
    let strong = [[0.0, 0.0, 1.0], [0.5, 0.0, 1.0], [1.0, 0.0, 1.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0], [0.0, 1.0, 1.0]];
    for press in [GENERIC_CMYK].into_iter().chain(measured::CONDITIONS.map(|c| c.name)) {
        for space in [SRGB, PROPHOTO_RGB] {
            let c = Cms::new(&ColorSettings { rgb: space.into(), cmyk: press.into(), ..Default::default() }).unwrap();
            for intent in [Intent::Perceptual, Intent::Saturation] {
                for (from, to) in strong.into_iter().flat_map(|from| [(from, 1.0), (from, 0.0)]) {
                    let shown = |i: u16| {
                        let [r, g, b] = from.map(|v: f32| v + (to - v) * f32::from(i) / 1024.0);
                        c.cmyk_display_lab(c.lab_to_cmyk(c.lab(&Color::rgb(r, g, b)), intent))
                    };
                    let shown: Vec<_> = (0..=1024).map(shown).collect();
                    let step = shown.windows(2).map(|w| delta_e76(w[0], w[1])).fold(0.0, f32::max);
                    assert!(step < 2.5, "{press} {intent:?}: ΔE {step:.1} from {from:?} to {to} in {space}");
                }
            }
        }
    }
}

#[test]
fn simulate_paper_tints_white() {
    let c = cms();
    let rel = c.cmyk_to_srgb([0.0; 4], false);
    let abs = c.cmyk_to_srgb([0.0; 4], true);
    assert_eq!(rel, [1.0; 3]);
    assert!(abs[0] < 0.98 && abs[2] < abs[0], "paper is darker and slightly warm: {abs:?}");
}

#[test]
fn device_cmyk_keeps_legacy_numbers() {
    let dev = Cms::new(&ColorSettings { cmyk: DEVICE_CMYK.into(), ..Default::default() }).unwrap();
    assert_eq!(dev.cmyk_to_srgb([1.0, 0.0, 0.0, 0.0], false), [0.0, 1.0, 1.0]);
    assert_eq!(dev.srgb_to_cmyk([1.0, 0.0, 0.0], Intent::Perceptual), [0.0, 1.0, 1.0, 0.0]);
}

#[test]
fn convert_between_models() {
    let c = cms();
    let red = Color::rgb(0.9, 0.2, 0.2);
    let cmyk = c.convert(&red, Model::Cmyk, Intent::RelativeColorimetric);
    assert!(matches!(cmyk, Color::Cmyk { .. }));
    assert_eq!(c.convert(&cmyk, Model::Cmyk, Intent::Perceptual), cmyk, "idempotent");
    let back = c.convert(&cmyk, Model::Rgb, Intent::RelativeColorimetric);
    assert!(de(back.to_rgb_uncalibrated(), [0.9, 0.2, 0.2]) < 6.0, "{back:?}");
    let g = c.convert(&Color::rgb(0.5, 0.5, 0.5), Model::Gray, Intent::RelativeColorimetric);
    let Color::Gray { k } = g else { panic!() };
    assert!((k - 0.5).abs() < 0.01, "{k}");
}

#[test]
fn wide_gamut_working_space() {
    let c = Cms::new(&ColorSettings { rgb: WIDE_GAMUT_RGB.into(), ..Default::default() }).unwrap();
    assert!(!c.rgb_is_srgb());
    let grey = c.rgb_to_srgb([0.5, 0.5, 0.5]);
    assert!(de(grey, [0.5, 0.5, 0.5]) < 1.5, "{grey:?}");
    // Wide-gamut green is outside sRGB: it clips to (nearly) full sRGB green.
    let g = c.rgb_to_srgb([0.0, 1.0, 0.0]);
    assert!(g[1] > 0.95 && g[0] < 0.1, "{g:?}");
    let back = c.srgb_to_rgb(c.rgb_to_srgb([0.4, 0.5, 0.3]));
    assert!(de(back, [0.4, 0.5, 0.3]) < 1.0);
    assert!(matches!(Cms::new(&ColorSettings { rgb: "Nope".into(), ..Default::default() }), Err(CmsError::UnknownProfile(_))));
}

#[test]
fn legacy_profile_name_resolves() {
    let (old, _) = LEGACY_NAMES[0];
    assert_eq!(canonical_name(old), WIDE_GAMUT_RGB);
    assert_eq!(canonical_name(SRGB), SRGB);
    assert_eq!(profile(old).map(|p| (p.name, p.kind, p.builtin)), Some((WIDE_GAMUT_RGB.to_string(), ProfileKind::Rgb, true)));
    assert!(profile("Nope").is_none());
    assert!(profiles().iter().all(|p| p.name != old), "only the current name is listed");
    // Settings saved with the old name load as the current profile, under its current name.
    let c = Cms::new(&ColorSettings { rgb: old.into(), ..Default::default() }).unwrap();
    assert_eq!(c.settings().rgb, WIDE_GAMUT_RGB);
    let same = Cms::new(&ColorSettings { rgb: WIDE_GAMUT_RGB.into(), ..Default::default() }).unwrap();
    assert_eq!(c.rgb_to_srgb([0.0, 1.0, 0.0]), same.rgb_to_srgb([0.0, 1.0, 0.0]));
}

#[test]
fn proof_lut_matches_direct_proof() {
    let c = cms();
    let p = ProofSetup::default();
    let lut = c.proof_lut(&p);
    for rgb in [[0.8, 0.6, 0.5], [0.0, 0.0, 1.0], [0.3, 0.9, 0.2]] {
        let direct = c.proof_srgb(rgb, &p);
        let via_lut = lut.apply(rgb);
        assert!(de(direct, via_lut) < 2.5, "{rgb:?}: {direct:?} vs {via_lut:?}");
    }
    // Out-of-gamut blue gets visibly duller in the proof.
    let b = c.proof_srgb([0.0, 0.0, 1.0], &p);
    assert!(de(b, [0.0, 0.0, 1.0]) > 5.0, "{b:?}");
}

#[test]
fn colour_blindness_proofs() {
    let c = cms();
    let p = ProofSetup { target: ProofTarget::Protanopia, ..Default::default() };
    let red = c.proof_srgb([0.9, 0.1, 0.1], &p);
    let green = c.proof_srgb([0.1, 0.6, 0.1], &p);
    assert!(de(red, green) < de([0.9, 0.1, 0.1], [0.1, 0.6, 0.1]) * 0.5, "red/green confusion");
    let d = ProofSetup { target: ProofTarget::Deuteranopia, ..Default::default() };
    assert_ne!(c.proof_srgb([0.9, 0.1, 0.1], &d), [0.9, 0.1, 0.1]);
    let m = ProofSetup { target: ProofTarget::MonitorRgb, ..Default::default() };
    assert_eq!(c.proof_srgb([0.2, 0.3, 0.4], &m), [0.2, 0.3, 0.4]);
    assert_eq!(ProofTarget::parse(&ProofTarget::Cmyk("X".into()).id()), Some(ProofTarget::Cmyk("X".into())));
}

/// Proof Setup › Customize: Simulate Black Ink shows the press black of a CMYK device as the dark
/// gray it prints, where the proof otherwise shows it as black; Simulate Paper Color shows it so
/// as well, on the paper's color.
#[test]
fn simulate_black_ink_shows_the_press_black_as_gray() {
    let c = cms();
    let device = ProofSetup { target: ProofTarget::Cmyk(GENERIC_CMYK.into()), ..Default::default() };
    let black = ProofSetup { simulate_black: true, ..device.clone() };
    let paper = ProofSetup { simulate_paper: true, ..device.clone() };
    let plain: [f32; 3] = c.proof_srgb([0.0; 3], &device);
    let gray: [f32; 3] = c.proof_srgb([0.0; 3], &black);
    assert!(plain.iter().all(|v| *v < 0.02), "black stays black: {plain:?}");
    assert!(gray.iter().all(|v| *v > 0.05), "the press black shows as a gray: {gray:?}");
    assert_eq!(c.proof_srgb([1.0; 3], &black), [1.0; 3], "the paper stays white");
    assert!(c.proof_srgb([0.0; 3], &paper).iter().all(|v| *v > 0.05));
    // The working CMYK target, and the inks Separations Preview shows, follow it too.
    let working = ProofSetup { target: ProofTarget::WorkingCmyk, simulate_black: true, ..Default::default() };
    assert_eq!(c.proof_srgb([0.0; 3], &working), gray);
    assert!(c.proof_cmyk_to_srgb([0.0, 0.0, 0.0, 1.0], &black)[0] > c.proof_cmyk_to_srgb([0.0, 0.0, 0.0, 1.0], &device)[0] + 0.05);
    // The table the canvas draws through is made for each setting.
    assert!(de(c.proof_lut(&black).apply([0.0; 3]), gray) < 2.5);
    assert!(de(c.proof_lut(&device).apply([0.0; 3]), plain) < 2.5);
}

/// Preserve CMYK Numbers sends the color's CMYK numbers in the document's space to the simulated
/// device unchanged: with Device CMYK as the working space, K50 shows as the simulated press
/// prints K50 (darker, with its dot gain). Without it the color is converted into the device's
/// space with the intent, and the gray looks as it does on screen.
#[test]
fn preserve_cmyk_numbers_sends_the_numbers_unchanged() {
    let dev = Cms::new(&ColorSettings { cmyk: DEVICE_CMYK.into(), ..Default::default() }).unwrap();
    let press = Cms::new(&ColorSettings::default()).unwrap();
    let k50 = [0.0, 0.0, 0.0, 0.5];
    let gray = dev.cmyk_to_srgb(k50, false);
    let device = ProofSetup { target: ProofTarget::Cmyk(GENERIC_CMYK.into()), ..Default::default() };
    let preserved = dev.proof_srgb(gray, &ProofSetup { preserve_numbers: true, ..device.clone() });
    let want = press.cmyk_to_srgb(k50, false);
    assert!(de(preserved, want) < 0.5, "{preserved:?} vs {want:?}");
    let converted = dev.proof_srgb(gray, &device);
    assert!(de(converted, gray) < 1.5, "{converted:?} vs {gray:?}");
    assert!(de(converted, preserved) > 3.0, "{converted:?} vs {preserved:?}");
    // With the numbers preserved the intent is not used.
    let perceptual = ProofSetup { intent: Intent::Perceptual, preserve_numbers: true, ..device };
    assert_eq!(dev.proof_srgb(gray, &perceptual), preserved);
}

/// An RGB profile as the device to simulate: with Preserve RGB Numbers the document's RGB numbers
/// show as that device shows them (sRGB numbers on a Display P3 device look more saturated);
/// without it a color the device can show looks the same, and one it can't show is clipped.
#[test]
fn rgb_device_proofs_show_the_device_numbers() {
    let c = cms();
    let p3 = ProofSetup { target: ProofTarget::Rgb(DISPLAY_P3.into()), ..Default::default() };
    assert_eq!(ProofTarget::parse(&p3.target.id()), Some(p3.target.clone()));
    assert_eq!(p3.target.id(), format!("rgb:{DISPLAY_P3}"));
    assert!(!p3.target.is_cmyk());
    let red = [0.7, 0.3, 0.25];
    let converted = c.proof_srgb(red, &p3);
    assert!(de(converted, red) < 1.0, "{converted:?}");
    let preserved = c.proof_srgb(red, &ProofSetup { preserve_numbers: true, ..p3.clone() });
    assert!(preserved[0] > red[0] + 0.02 && preserved[1] < red[1] - 0.02, "{preserved:?}");
    // An RGB color's own numbers give the same proof.
    let own = c.proof_color(&Color::rgb(red[0], red[1], red[2]), &ProofSetup { preserve_numbers: true, ..p3.clone() });
    assert!(de(own, preserved) < 0.01, "{own:?} vs {preserved:?}");
    // sRGB numbers on an sRGB device: as they are either way.
    let srgb = ProofSetup { target: ProofTarget::Rgb(SRGB.into()), preserve_numbers: true, ..Default::default() };
    assert!(de(c.proof_srgb(red, &srgb), red) < 0.01);
    // A wider working space's numbers on an sRGB device: its green clips to sRGB green.
    let wide = Cms::new(&ColorSettings { rgb: WIDE_GAMUT_RGB.into(), ..Default::default() }).unwrap();
    let green = wide.rgb_to_srgb([0.2, 0.8, 0.2]);
    let shown = wide.proof_srgb(green, &srgb);
    assert!(de(shown, green) > 3.0, "the wide space's numbers show as sRGB numbers: {shown:?}");
    // A profile that is gone leaves the colors as they are.
    let gone = ProofSetup { target: ProofTarget::Rgb("Nope".into()), ..Default::default() };
    assert_eq!(c.proof_srgb(red, &gone), red);
}

/// A CMYK device whose profile is not loaded leaves a color as the screen shows it, with Preserve
/// CMYK Numbers on as well as off, the same as for a pixel of that color.
#[test]
fn missing_cmyk_device_leaves_colors_as_they_are() {
    let c = cms();
    let gone = ProofSetup { target: ProofTarget::Cmyk("Nope".into()), preserve_numbers: true, ..Default::default() };
    let blue = Color::rgb(0.0, 0.0, 1.0);
    let shown = c.display_rgb(&blue);
    assert_eq!(c.proof_color(&blue, &gone), shown);
    assert_eq!(c.proof_srgb(shown, &gone), shown);
    let off = ProofSetup { preserve_numbers: false, ..gone.clone() };
    assert_eq!(c.proof_color(&blue, &off), shown);
    // A CMYK color keeps its inks' display color.
    let ink = Color::Cmyk { c: 0.2, m: 0.7, y: 0.1, k: 0.05 };
    assert!(de(c.proof_color(&ink, &gone), c.display_rgb(&ink)) < 0.01);
}

/// The expected colors were computed separately with NumPy from the same published inputs (linear
/// sRGB to XYZ from IEC 61966-2-1, Smith & Pokorny's XYZ to LMS, Judd-Vos XYZ at 485 nm and 660 nm),
/// following Brettel, Viénot & Mollon (1997) with the display's white as the neutral axis.
#[test]
fn tritanopia_proof_follows_brettel_1997() {
    let c = cms();
    let t = ProofSetup { target: ProofTarget::Tritanopia, ..Default::default() };
    assert_eq!(ProofTarget::parse("tritanopia"), Some(ProofTarget::Tritanopia));
    assert_eq!(ProofTarget::Tritanopia.id(), "tritanopia");
    for g in [0.0, 0.25, 0.5, 0.75, 1.0] {
        let out: [f32; 3] = c.proof_srgb([g; 3], &t);
        assert!(out.iter().all(|v| (v - g).abs() < 1e-4), "gray {g} stays gray: {out:?}");
    }
    let cases = [
        // The 660 nm half-plane.
        ([1.0, 0.0, 0.0], [1.0, 0.0, 0.299_231]),
        ([1.0, 0.0, 1.0], [0.934_206, 0.388_351, 0.467_178]),
        ([0.9, 0.6, 0.1], [0.926_825, 0.557_667, 0.599_649]),
        // The 485 nm half-plane.
        ([0.0, 0.0, 1.0], [0.0, 0.377_268, 0.519_933]),
        ([0.0, 1.0, 0.0], [0.480_503, 0.920_568, 1.0]),
        ([0.2, 0.4, 0.8], [0.0, 0.464_73, 0.563_516]),
    ];
    for (rgb, want) in cases {
        let got = c.proof_srgb(rgb, &t);
        // test-lint: allow all-unguarded got and want are [f32; 3]
        assert!(got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-3), "{rgb:?}: {got:?}, expected {want:?}");
    }
}

#[test]
fn bad_icc_rejected() {
    assert!(matches!(register_icc(b"not a profile", None), Err(CmsError::BadProfile(_))));
}

/// A profile file is read and registered as its bytes are: a missing file is an I/O error naming
/// the path, a file that is not a profile is refused as one, and a file holding a built-in
/// profile is refused for its name.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn loads_icc_files_and_refuses_bad_ones() {
    let dir = std::env::temp_dir().join(format!("vectorcraft-color-icc-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let missing = dir.join("missing.icc");
    match load_icc_file(&missing) {
        Err(CmsError::Io(e)) => assert!(e.contains("missing.icc"), "{e}"),
        other => panic!("{other:?}"),
    }
    let junk = dir.join("junk.icc");
    std::fs::write(&junk, b"not a profile").unwrap();
    assert!(matches!(load_icc_file(&junk), Err(CmsError::BadProfile(_))));
    let builtin = dir.join("generic.icc");
    std::fs::write(&builtin, &*icc_bytes(GENERIC_CMYK).unwrap()).unwrap();
    match load_icc_file(&builtin) {
        Err(CmsError::Unsupported(e)) => assert!(e.contains("built-in"), "{e}"),
        other => panic!("{other:?}"),
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// With black-point compensation, sRGB black separates to the press's black point and that black
/// displays as black again (hex 000000 -> C75 M68 Y67 K90 -> 000000, not a dark gray).
#[test]
fn generic_cmyk_black_round_trips_with_bpc() {
    let c = cms();
    let cmyk = c.srgb_to_cmyk([0.0; 3], Intent::RelativeColorimetric);
    let back = c.cmyk_to_srgb(cmyk, false).map(|v| (v * 255.0).round() as u8);
    assert_eq!(back, [0, 0, 0], "{cmyk:?}");
    // The paper still shows as white, and without compensation the press black stays a dark grey.
    assert_eq!(c.cmyk_to_srgb([0.0; 4], false), [1.0, 1.0, 1.0]);
    let raw: [f32; 3] = cms_no_bpc().cmyk_to_srgb(cmyk, false);
    assert!(raw.iter().all(|v| *v > 0.05), "{raw:?}");
}

/// Each ink's 40% and 50% tints gain like CGATS TR 001 (SWOP): the colorimetric tone value increase
/// (Murray–Davies on X for cyan, Y for magenta and black, Z for yellow) is C 20.0, M 17.6, Y 16.8 and
/// K 21.6 points at 50%, and C 20.0, M 17.3, Y 16.7 and K 21.9 points at 40%.
#[test]
fn generic_cmyk_tints_gain_like_tr001() {
    let g = generic();
    let tvi = |ink: usize, a: f32| {
        let ch = [0, 1, 2, 1][ink];
        let mut cmyk = [0.0f32; 4];
        cmyk[ink] = a;
        let tint = g.to_xyz_rel(cmyk)[ch];
        cmyk[ink] = 1.0;
        let solid = g.to_xyz_rel(cmyk)[ch];
        let paper = g.to_xyz_rel([0.0; 4])[ch];
        (paper - tint) / (paper - solid) - a
    };
    for (ink, (at50, at40)) in [(0.200, 0.200), (0.176, 0.173), (0.168, 0.167), (0.216, 0.219)].into_iter().enumerate() {
        assert!((tvi(ink, 0.5) - at50).abs() < 0.002, "ink {ink} at 50%: {}", tvi(ink, 0.5));
        assert!((tvi(ink, 0.4) - at40).abs() < 0.002, "ink {ink} at 40%: {}", tvi(ink, 0.4));
    }
}

/// More of any ink never makes a Generic CMYK color lighter, in any XYZ channel: on a 10% grid of
/// builds within the 300% ink limit, adding 10% of one ink keeps X, Y and Z or lowers them.
#[test]
fn generic_cmyk_more_ink_is_never_lighter() {
    let g = generic();
    let steps = (0..=10).map(|i| i as f32 / 10.0);
    for c in steps.clone() {
        for m in steps.clone() {
            for y in steps.clone() {
                for k in steps.clone() {
                    let base = [c, m, y, k];
                    if base.iter().sum::<f32>() > 3.0 - 0.1 + 1e-4 {
                        continue;
                    }
                    let x0 = g.to_xyz_rel(base);
                    for ink in 0..4 {
                        if base[ink] >= 1.0 {
                            continue;
                        }
                        let mut more = base;
                        more[ink] += 0.1;
                        let x1 = g.to_xyz_rel(more);
                        assert!((0..3).all(|ch| x1[ch] <= x0[ch] + 1e-5), "{base:?} plus ink {ink}: {x0:?} to {x1:?}");
                    }
                }
            }
        }
    }
}

/// sRGB black separates to 90% black under neutral CMY that fills the 300% ink limit, light grays
/// carry no black, and black rises steadily from the light end of the gray ramp to the dark end.
#[test]
fn generic_cmyk_black_generation_follows_the_black_curve() {
    let c = cms();
    let black = c.srgb_to_cmyk([0.0; 3], Intent::RelativeColorimetric);
    assert!((black[3] - 0.9).abs() < 0.005, "{black:?}");
    assert!((black.iter().sum::<f32>() - 3.0).abs() < 0.01, "{black:?}");
    let lab = c.cmyk_to_lab(black);
    assert!(lab.a.abs() < 0.05 && lab.b.abs() < 0.05, "neutral: {lab:?}");
    let light = c.srgb_to_cmyk([0.7; 3], Intent::RelativeColorimetric);
    assert_eq!(light[3], 0.0, "{light:?}");
    let mut prev = 0.0;
    for v in (0..=50).rev().map(|i| i as f32 / 50.0) {
        let k = c.srgb_to_cmyk([v; 3], Intent::RelativeColorimetric)[3];
        assert!(k >= prev - 1e-4, "gray {v}: K {k} after {prev}");
        prev = k;
    }
}

/// A color whose solve holds an ink at a bound separates to the same inks when its values change by
/// a few float steps: hex f01482 (cyan held at 0) and hex ed1e79 (magenta held at 100%), each with
/// its red stepped one `f32` at a time over 4,001 values (about 0.00024 in all), stay within 0.001
/// on every ink.
#[test]
fn generic_cmyk_separates_nearby_colors_at_the_gamut_edge_alike() {
    let c = cms();
    let spread = |pink: [f32; 3]| {
        let (mut lo, mut hi) = ([f32::MAX; 4], [f32::MIN; 4]);
        for step in -2000i32..=2000 {
            let mut rgb = pink;
            rgb[0] = f32::from_bits(pink[0].to_bits().wrapping_add_signed(step));
            let ink = c.srgb_to_cmyk(rgb, Intent::RelativeColorimetric);
            for i in 0..4 {
                lo[i] = lo[i].min(ink[i]);
                hi[i] = hi[i].max(ink[i]);
            }
        }
        (lo, hi)
    };
    let (lo, hi) = spread([240.0f32 / 255.0, 20.0 / 255.0, 130.0 / 255.0]);
    assert!((0..4).all(|i| hi[i] - lo[i] < 1e-3), "{lo:?} to {hi:?}");
    assert_eq!(lo[0], 0.0, "{lo:?}");
    let (lo, hi) = spread([237.0f32 / 255.0, 30.0 / 255.0, 121.0 / 255.0]);
    assert!((0..4).all(|i| hi[i] - lo[i] < 1e-3), "{lo:?} to {hi:?}");
    assert_eq!(hi[1], 1.0, "{hi:?}");
}

/// A color whose solve holds cyan and magenta at 1 separates to the same inks when its values change
/// by a few float steps: sRGB (0, 0, 0.25) with its blue stepped one `f32` at a time over 121 values
/// stays within 0.001 on every ink.
#[test]
fn generic_cmyk_separates_nearby_colors_with_inks_at_full_alike() {
    let c = cms();
    let (mut lo, mut hi) = ([f32::MAX; 4], [f32::MIN; 4]);
    for step in -60i32..=60 {
        let blue = f32::from_bits(0.25f32.to_bits().wrapping_add_signed(step));
        let ink = c.srgb_to_cmyk([0.0, 0.0, blue], Intent::RelativeColorimetric);
        for i in 0..4 {
            lo[i] = lo[i].min(ink[i]);
            hi[i] = hi[i].max(ink[i]);
        }
    }
    assert!((0..4).all(|i| hi[i] - lo[i] < 1e-3), "{lo:?} to {hi:?}");
    assert_eq!((lo[0], lo[1]), (1.0, 1.0), "{lo:?}");
}

#[test]
fn lab_colours_round_trip_through_the_cms() {
    let c = cms_no_bpc();
    let ri = Intent::RelativeColorimetric;
    // In-gamut Lab colours separate into working CMYK and come back within a small ΔE.
    for (l, a, b) in [(60.0, 20.0, 30.0), (50.0, -20.0, -10.0), (75.0, 5.0, 40.0), (40.0, 30.0, -25.0)] {
        let lab = Color::lab(l, a, b);
        assert_eq!(c.lab(&lab), Lab::new(l, a, b), "Lab passes through");
        assert_eq!(c.convert(&lab, Model::Lab, ri), lab, "already Lab: unchanged");
        let ink = c.convert(&lab, Model::Cmyk, ri);
        let Color::Cmyk { c: cc, m, y, k } = ink else { panic!("CMYK") };
        assert_eq!([cc, m, y, k], c.to_cmyk(&lab, ri), "separation = conversion");
        let back = c.lab(&ink);
        assert!(delta_e2000(back, Lab::new(l, a, b)) < 1.5, "{l} {a} {b} → {ink:?} → {back:?}");
        assert!(!c.out_of_gamut(&lab), "{l} {a} {b} is printable");
        // Through RGB and back to Lab.
        let rgb = c.convert(&lab, Model::Rgb, ri);
        let Color::Lab { l: l2, a: a2, b: b2 } = c.convert(&rgb, Model::Lab, ri) else { panic!("Lab") };
        assert!(delta_e76(Lab::new(l2, a2, b2), Lab::new(l, a, b)) < 0.05, "{l} {a} {b} → {rgb:?} → {l2} {a2} {b2}");
    }
    // A saturated Lab blue no press reaches is out of gamut; Lab grey converts to a neutral.
    assert!(c.out_of_gamut(&Color::lab(30.0, 60.0, -100.0)));
    let Color::Gray { k } = c.convert(&Color::lab(50.0, 0.0, 0.0), Model::Gray, ri) else { panic!("Gray") };
    assert!((k - 0.53).abs() < 0.01, "{k}");
}

#[test]
fn with_active_puts_settings_in_place_on_this_thread_only() {
    let p3 = Arc::new(Cms::new(&ColorSettings { rgb: DISPLAY_P3.into(), cmyk: DEVICE_CMYK.into(), ..Default::default() }).unwrap());
    let (rgb, ink) = (Color::Rgb { r: 0.2, g: 0.6, b: 0.4 }, Color::Cmyk { c: 0.2, m: 0.3, y: 0.4, k: 0.1 });
    let before = (rgb.to_rgb(), ink.to_rgb());
    let (inside, ink_inside, other_thread, nested) = with_active(p3.clone(), || {
        let other = std::thread::spawn(move || rgb.to_rgb()).join().unwrap();
        let nested = with_active(Arc::new(cms()), || rgb.to_rgb());
        (rgb.to_rgb(), ink.to_rgb(), other, nested)
    });
    assert_eq!(inside, p3.display_rgb(&rgb), "RGB is drawn through the settings given");
    assert_ne!(inside, before.0);
    assert_eq!(ink_inside, naive_cmyk_to_rgb([0.2, 0.3, 0.4, 0.1]), "CMYK takes the device formula of the settings given");
    assert_eq!(other_thread, before.0, "another thread keeps the active settings");
    assert_eq!(nested, before.0, "an inner call puts its own settings in place");
    assert_eq!((rgb.to_rgb(), ink.to_rgb()), before, "the active settings come back after");
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| with_active(p3.clone(), || panic!("unwinds"))));
    assert!(unwound.is_err());
    assert_eq!((rgb.to_rgb(), ink.to_rgb()), before, "the active settings come back after a panic");
}

#[test]
fn with_active_keeps_its_working_settings_while_another_thread_sets_them() {
    let before = working_settings();
    let p3 = Arc::new(Cms::new(&ColorSettings { rgb: DISPLAY_P3.into(), cmyk: DEVICE_CMYK.into(), ..Default::default() }).unwrap());
    let (inside, after_other, other) = with_active(p3.clone(), || {
        let inside = working();
        // The same settings again, so other tests in this binary see the same values.
        let again = before.clone();
        let other = std::thread::spawn(move || {
            set_active(&again).unwrap();
            working()
        })
        .join()
        .unwrap();
        (inside, working(), other)
    });
    assert!(Arc::ptr_eq(&inside, &p3), "settings made from no others are their own working settings");
    assert!(Arc::ptr_eq(&after_other, &p3), "a set_active on another thread leaves this thread's working settings");
    assert!(!Arc::ptr_eq(&other, &p3), "the other thread has the settings it set");
    assert_eq!(working_settings(), before, "the working settings come back after");
    // A document's context keeps the working settings it was made from.
    let doc = for_document(Some(DISPLAY_P3), None);
    let (active, working) = with_active(doc, || (active_settings(), working_settings()));
    assert_eq!(active.rgb, DISPLAY_P3, "the document's profile is active");
    assert_eq!(working, before, "the working RGB space stays the working one");
}

#[test]
fn repeated_document_sync_preserves_context_until_settings_or_profiles_change() {
    const CHILD: &str = "VC_COLOR_CONTEXT_REUSE_CHILD";
    const TEST: &str = "cms::tests::repeated_document_sync_preserves_context_until_settings_or_profiles_change";
    if std::env::var_os(CHILD).is_none() {
        // Active settings and profile generations are process-wide.
        let child = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", TEST]).env(CHILD, "1").output().unwrap();
        let stdout = String::from_utf8_lossy(&child.stdout);
        assert!(child.status.success() && stdout.contains("1 passed"), "{stdout}\n{}", String::from_utf8_lossy(&child.stderr));
        return;
    }
    set_active(&ColorSettings::default()).unwrap();
    assert!(use_document_profiles(Some(DISPLAY_P3), Some(DEVICE_CMYK)));
    let first = active();
    assert!(!use_document_profiles(Some(DISPLAY_P3), Some(DEVICE_CMYK)));
    assert!(Arc::ptr_eq(&first, &active()), "command syncs preserve ink and proof cache identity");
    assert!(Arc::ptr_eq(&first, &document_context(Some(DISPLAY_P3), Some(DEVICE_CMYK))), "selection reuses the active context before construction");
    assert!(Arc::ptr_eq(&first, &for_document(Some(DISPLAY_P3), Some(DEVICE_CMYK))));

    assert!(use_document_profiles(Some(PROPHOTO_RGB), Some(DEVICE_CMYK)));
    let changed = active();
    assert!(!Arc::ptr_eq(&first, &changed), "changed assignments replace the context");
    let bytes = icc::builtin_rgb_bytes(DISPLAY_P3).unwrap();
    let profile = register_icc(&bytes, Some("Context reuse generation".into())).unwrap();
    assert!(!use_document_profiles(Some(PROPHOTO_RGB), Some(DEVICE_CMYK)));
    let refreshed = active();
    assert!(!Arc::ptr_eq(&changed, &refreshed), "a new profile generation invalidates the context");
    assert_eq!(refreshed.generation, profiles_generation());
    assert!(!use_document_profiles(Some(PROPHOTO_RGB), Some(DEVICE_CMYK)));
    assert!(Arc::ptr_eq(&refreshed, &active()), "the refreshed context can be reused");
    assert!(unregister_icc(&profile.name));
}

/// A thread that finds an earlier version of a profile leaves the contexts the other threads share
/// on the version the app has now.
#[test]
fn a_retained_profile_stays_out_of_the_shared_contexts() {
    const CHILD: &str = "VC_COLOR_RETAINED_PROFILE_CHILD";
    const TEST: &str = "cms::tests::a_retained_profile_stays_out_of_the_shared_contexts";
    if std::env::var_os(CHILD).is_none() {
        // Working settings and profile generations are process-wide.
        let child = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", TEST]).env(CHILD, "1").output().unwrap();
        let stdout = String::from_utf8_lossy(&child.stdout);
        assert!(child.status.success() && stdout.contains("1 passed"), "{stdout}\n{}", String::from_utf8_lossy(&child.stderr));
        return;
    }
    let register = |builtin, name: &str| drop(register_icc(&icc::builtin_rgb_bytes(builtin).unwrap(), Some(name.into())).unwrap());
    let is = |cms: &Cms, profile: &IccProfile| matches!(&cms.rgb, RgbSpace::Icc(p) if std::ptr::eq(p.as_ref(), profile));
    let (work, assigned) = ("Retained working RGB", "Retained document RGB");
    register(DISPLAY_P3, work);
    register(DISPLAY_P3, assigned);
    set_active(&ColorSettings { rgb: work.into(), ..Default::default() }).unwrap();
    let old = [work, assigned].map(|name| RetainedProfile::resolve(name).unwrap());
    let old_assigned = old[1].icc.clone();
    register(PROPHOTO_RGB, work);
    register(PROPHOTO_RGB, assigned);

    let on_thread = RetainedProfile::with_lookups(old.into(), || {
        working();
        active();
        for_document(Some(assigned), None)
    });
    assert!(is(&on_thread, &old_assigned), "the thread's own context has the version it retained");
    let now = |name| loaded_or_carried(name).unwrap();
    assert!(is(&working(), &now(work)));
    assert!(is(&active(), &now(work)));
    assert!(is(&for_document(Some(assigned), None), &now(assigned)));
}

#[test]
fn a_document_gets_the_same_context_for_the_same_profiles() {
    // Other tests load profiles meanwhile, and a load makes the contexts again: try until one pair
    // of calls sees none.
    let same = (0..100).any(|_| {
        let generation = profiles_generation();
        let (a, b) = (for_document(Some(DISPLAY_P3), None), for_document(Some(DISPLAY_P3), None));
        profiles_generation() == generation && Arc::ptr_eq(&a, &b)
    });
    assert!(same, "the same profiles give the same context");
    let p3 = for_document(Some(DISPLAY_P3), None);
    assert_eq!(p3.settings().rgb, DISPLAY_P3);
    assert_eq!(p3.settings().cmyk, working_settings().cmyk, "the working CMYK space stays");
    assert_eq!(for_document(None, None).settings(), &working_settings(), "no profiles: the working settings");
    let unknown = for_document(Some("no such profile"), Some(SRGB));
    assert_eq!(unknown.settings(), &working_settings(), "an unknown profile or one of the other model leaves the working space");
}

/// The color management policies parse from their ids, Preserve Numbers is a CMYK policy only, and
/// settings saved before the policies existed read with the default policy.
#[test]
fn policies_parse_and_default_in_saved_settings() {
    assert_eq!(Policy::parse("preserveNumbers"), Some(Policy::PreserveNumbers));
    assert_eq!(Policy::parse("convert"), Some(Policy::Convert));
    assert_eq!(Policy::parse("bogus"), None);
    assert_eq!(Policy::parse("Preserve Numbers"), None, "only ids parse");
    assert!(!Policy::RGB.contains(&Policy::PreserveNumbers));
    let old: ColorSettings =
        serde_json::from_str(r#"{"rgb": "sRGB IEC61966-2.1", "cmyk": "Device CMYK (uncalibrated)", "intent": "perceptual", "bpc": false}"#).unwrap();
    assert_eq!((old.rgb_policy, old.cmyk_policy), (Policy::PreserveEmbedded, Policy::PreserveEmbedded));
    let saved = serde_json::to_value(ColorSettings { cmyk_policy: Policy::PreserveNumbers, ..Default::default() }).unwrap();
    assert_eq!((saved["rgbPolicy"].as_str(), saved["cmykPolicy"].as_str()), (Some("preserveEmbedded"), Some("preserveNumbers")));
}

/// The three Ask boxes are off by default and in settings saved before they existed, and save
/// under their own keys.
#[test]
fn ask_boxes_default_off_and_save() {
    let old: ColorSettings =
        serde_json::from_str(r#"{"rgb": "sRGB IEC61966-2.1", "cmyk": "Device CMYK (uncalibrated)", "intent": "perceptual", "bpc": false}"#).unwrap();
    assert!(!old.ask_mismatch_open && !old.ask_mismatch_paste && !old.ask_missing_open);
    let st = ColorSettings::default();
    assert!(!st.ask_mismatch_open && !st.ask_mismatch_paste && !st.ask_missing_open);
    let saved = serde_json::to_value(ColorSettings { ask_mismatch_paste: true, ..Default::default() }).unwrap();
    assert_eq!(saved["askMismatchOpen"], false);
    assert_eq!(saved["askMismatchPaste"], true);
    assert_eq!(saved["askMissingOpen"], false);
    let back: ColorSettings = serde_json::from_value(saved).unwrap();
    assert!(back.ask_mismatch_paste);
}

/// Convert to Working Space keeps a color's appearance: an RGB color of a wide space converts into
/// sRGB, and a CMYK color of one CMYK space into another, with numbers that look the same. Grey and
/// Lab colors stay as they are.
#[test]
fn convert_into_keeps_the_appearance() {
    let wide = Cms::new(&ColorSettings { rgb: WIDE_GAMUT_RGB.into(), cmyk: DEVICE_CMYK.into(), ..Default::default() }).unwrap();
    let working = cms();
    let rgb = Color::Rgb { r: 0.25, g: 0.4, b: 0.6 };
    let moved = wide.convert_into(&working, &rgb, Intent::RelativeColorimetric);
    assert_ne!(moved, rgb, "the numbers change");
    assert!(de(wide.display_rgb(&rgb), working.display_rgb(&moved)) < 1.0, "{rgb:?} → {moved:?}");
    let ink = Color::Cmyk { c: 0.2, m: 0.4, y: 0.6, k: 0.1 };
    let moved = wide.convert_into(&working, &ink, Intent::RelativeColorimetric);
    assert!(matches!(moved, Color::Cmyk { .. }) && moved != ink, "{ink:?} → {moved:?}");
    assert!(delta_e2000(wide.lab(&ink), working.lab(&moved)) < 3.0, "{ink:?} → {moved:?}");
    for c in [Color::Gray { k: 0.3 }, Color::Lab { l: 50.0, a: 10.0, b: -20.0 }] {
        assert_eq!(wide.convert_into(&working, &c, Intent::RelativeColorimetric), c);
    }
}

/// With black-point compensation on, Generic CMYK displays its press black as black, so dark inks
/// converted out of it keep that appearance: into Device CMYK, and into another document whose
/// CMYK space is also Generic CMYK.
#[test]
fn convert_into_keeps_compensated_dark_inks() {
    let generic = cms();
    let device = Cms::new(&ColorSettings { cmyk: DEVICE_CMYK.into(), ..Default::default() }).unwrap();
    let other_generic = Cms::new(&ColorSettings { rgb: WIDE_GAMUT_RGB.into(), ..Default::default() }).unwrap();
    for ink in [
        Color::Cmyk { c: 0.6, m: 0.5, y: 0.5, k: 0.9 },
        Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 1.0 },
        Color::Cmyk { c: 0.3, m: 0.2, y: 0.2, k: 0.75 },
    ] {
        for dest in [&device, &other_generic] {
            let moved = generic.convert_into(dest, &ink, Intent::RelativeColorimetric);
            assert!(matches!(moved, Color::Cmyk { .. }), "{ink:?} → {moved:?}");
            let d = delta_e2000(generic.lab(&ink), dest.lab(&moved));
            assert!(d < 2.0, "{ink:?} → {moved:?}: ΔE {d}");
        }
    }
}

/// Absolute Colorimetric converts CMYK out of Generic CMYK from the inks' absolute Lab (paper color
/// included, no black-point compensation): into another document whose CMYK space is also Generic
/// CMYK, the paper, dark inks and mid tones keep their absolute appearance.
#[test]
fn absolute_cmyk_conversion_keeps_the_absolute_appearance() {
    let generic = cms();
    let other_generic = Cms::new(&ColorSettings { rgb: WIDE_GAMUT_RGB.into(), ..Default::default() }).unwrap();
    let absolute = |c: &Cms, ink: &Color| match (&c.cmyk, ink) {
        (CmykSpace::Generic(g), Color::Cmyk { c, m, y, k }) => g.to_lab_abs([*c, *m, *y, *k]),
        _ => panic!("Generic CMYK inks expected, not {ink:?}"),
    };
    for ink in [
        Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 0.0 },
        Color::Cmyk { c: 0.6, m: 0.5, y: 0.5, k: 0.9 },
        Color::Cmyk { c: 0.3, m: 0.2, y: 0.2, k: 0.75 },
        Color::Cmyk { c: 0.4, m: 0.1, y: 0.6, k: 0.1 },
    ] {
        let moved = generic.convert_into(&other_generic, &ink, Intent::AbsoluteColorimetric);
        let d = delta_e2000(absolute(&generic, &ink), absolute(&other_generic, &moved));
        assert!(d < 2.0, "{ink:?} → {moved:?}: ΔE {d}");
    }
}

#[test]
fn tagged_builtin_cmyk_keeps_its_ink_values() {
    let values = [0.4, 0.3, 0.2, 0.8];
    for name in BUILTIN_CMYK {
        let destination = Cms::new(&ColorSettings { cmyk: name.into(), ..Default::default() }).unwrap();
        let profile = IccProfile::from_bytes(None, &builtin_icc_bytes(name).unwrap()).unwrap();
        assert_eq!(destination.tagged_cmyk(&Arc::new(profile), values), Some(Color::cmyk(values[0], values[1], values[2], values[3])));
    }
}

/// RGB numbers tagged with the file written for a built-in space keep their values in that space, and
/// convert into the other ones.
#[test]
fn tagged_builtin_rgb_keeps_its_values() {
    let values = [32.0 / 255.0, 224.0 / 255.0, 48.0 / 255.0];
    for name in BUILTIN_RGB {
        let destination = Cms::new(&ColorSettings { rgb: name.into(), ..Default::default() }).unwrap();
        for source in BUILTIN_RGB {
            let profile = IccProfile::from_bytes(None, &builtin_icc_bytes(source).unwrap()).unwrap();
            let same = source == name;
            assert_eq!(destination.uses_rgb_icc(&profile), same && name != SRGB, "{source} in {name}");
            assert_eq!(destination.tagged_to_rgb(&profile, &values).unwrap() == values, same, "{source} in {name}");
        }
    }
}

#[test]
fn retained_sources_use_the_current_conversion_options() {
    let source = Cms::new(&ColorSettings { cmyk: GENERIC_CMYK.into(), bpc: true, ..Default::default() }).unwrap();
    let destination = Cms::new(&ColorSettings { cmyk: DEVICE_CMYK.into(), bpc: false, ..Default::default() }).unwrap();
    let retained = destination.with_source_profiles(&source);
    let expected = Cms::new(&ColorSettings { bpc: destination.settings().bpc, ..source.settings().clone() }).unwrap();
    let sample = Color::cmyk(0.4, 0.3, 0.2, 0.8);
    let intent = destination.settings().intent;
    let wanted = expected.convert_into(&destination, &sample, intent);
    assert_ne!(wanted, source.convert_into(&destination, &sample, intent), "the fixture distinguishes changed black-point options");
    assert_eq!(retained.convert_into(&destination, &sample, intent), wanted, "retaining profiles must not freeze conversion options");
    assert!(retained.same_source_profile(&source, ProfileKind::Cmyk));
}
