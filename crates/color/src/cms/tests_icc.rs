use super::*;

fn parse(bytes: &[u8]) -> moxcms::ColorProfile {
    moxcms::ColorProfile::new_from_slice(bytes).unwrap()
}

#[test]
fn builtin_rgb_spaces_encode_under_their_names() {
    for name in BUILTIN_RGB {
        let p = IccProfile::from_bytes(None, &icc_bytes(name).unwrap()).unwrap();
        assert_eq!((p.name.as_str(), p.kind), (name, ProfileKind::Rgb));
    }
    // Legacy names find today's profile.
    assert_eq!(icc_bytes(LEGACY_NAMES[0].0).unwrap(), icc_bytes(WIDE_GAMUT_RGB).unwrap());
    assert!(matches!(icc_bytes("No Such Profile"), Err(CmsError::UnknownProfile(_))));
}

#[test]
fn cmyk_profiles_convert_like_the_cms() {
    for name in BUILTIN_CMYK {
        let bytes = icc_bytes(name).unwrap();
        assert_eq!(parse(&bytes).color_space, moxcms::DataColorSpace::Cmyk);
        let p = IccProfile::from_bytes(None, &bytes).unwrap();
        assert_eq!((p.name.as_str(), p.kind), (name, ProfileKind::Cmyk));
        // The encoded profile converts without black-point compensation, so compare without it.
        let cms = Cms::new(&ColorSettings { cmyk: name.into(), bpc: false, ..Default::default() }).unwrap();
        for cmyk in [[0.0; 4], [1.0, 0.0, 0.0, 0.0], [0.2, 0.7, 0.1, 0.3], [0.0, 0.0, 0.0, 1.0], [0.5, 0.5, 0.5, 0.0]] {
            let want = cms.cmyk_to_srgb(cmyk, false);
            let got = p.to_srgb(&cmyk, Intent::RelativeColorimetric).unwrap();
            let de = delta_e2000(lab::srgb_to_lab(want), lab::srgb_to_lab(got));
            assert!(de < 2.5, "{name} {cmyk:?}: {want:?} vs {got:?} (ΔE {de})");
        }
        // And back: in-gamut colours separate to inks that print them. The Lab → CMYK table is
        // the colorimetric inverse of the CMYK → Lab table, with no black-point compensation.
        for inks in [
            [0.1, 0.6, 0.8, 0.0],
            [0.5, 0.1, 0.3, 0.1],
            [0.3, 0.3, 0.3, 0.2],
            [0.05, 0.05, 0.4, 0.0],
            [0.4, 0.3, 0.3, 0.6],
            [0.6, 0.5, 0.5, 0.4],
            [0.2, 0.2, 0.2, 0.8],
            [0.0, 0.0, 0.0, 0.5],
        ] {
            let srgb = cms.cmyk_to_srgb(inks, false);
            let back = p.from_srgb(srgb, Intent::RelativeColorimetric).unwrap();
            let again = cms.cmyk_to_srgb([back[0], back[1], back[2], back[3]], false);
            let de = delta_e2000(lab::srgb_to_lab(srgb), lab::srgb_to_lab(again));
            assert!(de < 1.5, "{name} {inks:?}: {srgb:?} -> {back:?} -> {again:?} (ΔE {de})");
        }
        // The perceptual table keeps black-point compensation: source black separates to inks
        // that print the press's black point, as the CMS separates it with compensation.
        let compensated = Cms::new(&ColorSettings { cmyk: name.into(), bpc: true, ..Default::default() }).unwrap();
        let want = compensated.srgb_to_cmyk([0.0; 3], Intent::RelativeColorimetric);
        let got = p.from_srgb([0.0; 3], Intent::Perceptual).unwrap();
        let printed = |inks: &[f32]| cms.cmyk_to_lab([inks[0], inks[1], inks[2], inks[3]]);
        let de = delta_e2000(printed(&want), printed(&got));
        assert!(de < 1.5, "{name}: perceptual black {got:?} prints {:?}, want {want:?} ({:?})", printed(&got), printed(&want));
    }
}

#[test]
fn cmyk_profiles_separate_saturated_inks_back_without_clipping_to_srgb() {
    // CMYK → PCS → CMYK through the profile's own colorimetric tables, by way of linear ProPhoto
    // RGB, which holds every color these profiles print, so no display gamut clips the inks.
    // Inks that print outside sRGB come back to inks that print the same color.
    for name in BUILTIN_CMYK {
        let p = IccProfile::from_bytes(None, &icc_bytes(name).unwrap()).unwrap();
        let cms = Cms::new(&ColorSettings { cmyk: name.into(), bpc: false, ..Default::default() }).unwrap();
        for inks in
            [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [1.0, 1.0, 0.0, 0.0], [0.0, 1.0, 1.0, 0.0], [1.0, 0.0, 1.0, 0.0]]
        {
            let back = p.to_same_model_of(&p, &inks, Intent::RelativeColorimetric, false).unwrap();
            let de = delta_e2000(cms.cmyk_to_lab(inks), cms.cmyk_to_lab([back[0], back[1], back[2], back[3]]));
            // Within the ΔE of 3 that the gamut tag counts as reproduced.
            assert!(de <= 3.0, "{name} {inks:?} -> {back:?} (ΔE {de})");
        }
    }
}

#[test]
fn cmyk_profiles_carry_their_paper_as_the_media_white() {
    let generic = generic::swop_like();
    let p = parse(&icc_bytes(GENERIC_CMYK).unwrap());
    let white = p.media_white_point.unwrap();
    let paper = lab::lab_to_xyz(generic.paper);
    for (got, want) in [white.x, white.y, white.z].iter().zip(paper) {
        assert!((*got - f64::from(want)).abs() < 2e-3, "{white:?} vs {paper:?}");
    }
}

#[test]
fn gray_is_srgb_toned() {
    let p = IccProfile::from_bytes(None, &icc_bytes(GRAY).unwrap()).unwrap();
    assert_eq!((p.name.as_str(), p.kind), (GRAY, ProfileKind::Gray));
    for v in [0.0f32, 0.25, 0.5, 1.0] {
        let got = p.to_srgb(&[v], Intent::RelativeColorimetric).unwrap();
        assert!(got.iter().all(|c| (c - v).abs() < 0.01), "{v} → {got:?}");
    }
}

#[test]
fn many_pixels_convert_as_each_one_does() {
    let p = IccProfile::from_bytes(None, &icc_bytes(DISPLAY_P3).unwrap()).unwrap();
    let px = [[1.0f32, 0.0, 0.0], [0.2, 0.6, 0.9], [0.5, 0.5, 0.5], [0.0, 1.0, 0.0]];
    for intent in Intent::ALL {
        let v: Vec<f32> = px.iter().flatten().copied().collect();
        let mut dst = vec![0.0; v.len()];
        p.to_srgb_pixels(&v, &mut dst, intent).unwrap();
        for (i, rgb) in px.iter().enumerate() {
            let one = p.to_srgb(rgb, intent).unwrap();
            assert!(dst[i * 3..i * 3 + 3].iter().zip(one).all(|(a, b)| (a - b).abs() < 1e-5), "{intent:?} {rgb:?}: {dst:?} vs {one:?}");
        }
    }
    // Lengths that aren't whole pixels, or a destination of another size, are refused.
    assert!(p.to_srgb_pixels(&[0.5; 4], &mut [0.0; 3], Intent::Perceptual).is_none());
    assert!(p.to_srgb_pixels(&[0.5; 3], &mut [0.0; 6], Intent::Perceptual).is_none());
    let gray = IccProfile::from_bytes(None, &icc_bytes(GRAY).unwrap()).unwrap();
    let mut dst = [0.0; 6];
    gray.to_srgb_pixels(&[0.25, 0.75], &mut dst, Intent::RelativeColorimetric).unwrap();
    assert!(dst.iter().zip([0.25, 0.25, 0.25, 0.75, 0.75, 0.75]).all(|(a, b)| (a - b).abs() < 0.01), "{dst:?}");
}

#[test]
fn encoded_profiles_are_reproducible() {
    assert_eq!(icc::builtin_rgb_bytes(DISPLAY_P3).unwrap(), icc::builtin_rgb_bytes(DISPLAY_P3).unwrap());
}

#[test]
fn a_loaded_profile_is_embedded_as_loaded() {
    let mut bytes = icc::builtin_rgb_bytes(PROPHOTO_RGB).unwrap();
    // A byte the parser ignores (in the reserved header area) marks the file as this one.
    bytes[100] = 7;
    register_icc(&bytes, Some("Embedded As Loaded RGB".into())).unwrap();
    assert_eq!(&*icc_bytes("Embedded As Loaded RGB").unwrap(), &bytes[..]);
}

/// Settings with an ICC CMYK profile (Generic CMYK's, loaded as a file is) and Wide Gamut RGB.
fn icc_cmyk(bpc: bool) -> Cms {
    let name = register_icc(&icc_bytes(GENERIC_CMYK).unwrap(), Some("Test ICC CMYK".into())).unwrap().name;
    Cms::new(&ColorSettings { rgb: WIDE_GAMUT_RGB.into(), cmyk: name, bpc, ..ColorSettings::default() }).unwrap()
}

#[test]
fn icc_cmyk_converts_into_a_wide_rgb_space_directly_without_clipping_to_srgb() {
    let wide = icc_cmyk(true);
    let cyan = [1.0, 0.0, 0.0, 0.0];
    let direct = wide.cmyk_to_rgb(cyan, Intent::RelativeColorimetric);
    // Through sRGB, cyan clips to sRGB's gamut first: in the wider space that reads as a red
    // channel well above zero.
    let hub = wide.srgb_to_rgb(wide.cmyk_to_srgb(cyan, false));
    assert!(direct[0] + 0.15 < hub[0], "direct {direct:?}, through sRGB {hub:?}");
    // Same colour either way where sRGB holds it: a mid grey and paper white.
    for inks in [[0.0, 0.0, 0.0, 0.5], [0.0; 4]] {
        let (d, h) = (wide.cmyk_to_rgb(inks, Intent::RelativeColorimetric), wide.srgb_to_rgb(wide.cmyk_to_srgb(inks, false)));
        assert!(d.iter().zip(h).all(|(a, b)| (a - b).abs() < 0.02), "{inks:?}: direct {d:?}, through sRGB {h:?}");
    }
    // Cms::convert takes the direct route for CMYK.
    let Color::Rgb { r, .. } = wide.convert(&Color::Cmyk { c: 1.0, m: 0.0, y: 0.0, k: 0.0 }, Model::Rgb, Intent::RelativeColorimetric) else {
        panic!("RGB")
    };
    assert!((r - direct[0]).abs() < 1e-6);
}

#[test]
fn black_point_compensation_maps_the_darkest_ink_to_rgb_black() {
    let rich = [0.75, 0.68, 0.67, 0.9];
    let (on, off) = (icc_cmyk(true).cmyk_to_rgb(rich, Intent::RelativeColorimetric), icc_cmyk(false).cmyk_to_rgb(rich, Intent::RelativeColorimetric));
    // Without compensation the profile's black is a dark grey; with it, rich black goes most of
    // the way to RGB black (not all: it isn't quite the darkest ink the profile prints, and the
    // profile's Lab → CMYK table carries no compensation of its own).
    assert!(off.iter().all(|v| *v > 0.1), "without: {off:?}");
    assert!(on.iter().zip(off).all(|(a, b)| *a < 0.09 && *a < b * 0.55), "with: {on:?}, without: {off:?}");
    // The screen shows what an sRGB conversion writes, compensated alike.
    let srgb = |bpc| {
        let c = icc_cmyk(bpc);
        Cms::new(&ColorSettings { rgb: SRGB.into(), ..c.settings().clone() }).unwrap()
    };
    for bpc in [true, false] {
        let c = srgb(bpc);
        assert_eq!(c.cmyk_to_srgb(rich, false), c.cmyk_to_rgb(rich, Intent::RelativeColorimetric), "bpc {bpc}");
    }
    // White is untouched, and absolute colorimetric never compensates.
    let white = icc_cmyk(true).cmyk_to_rgb([0.0; 4], Intent::RelativeColorimetric);
    assert!(white.iter().all(|v| *v > 0.99), "{white:?}");
    let abs = |bpc| icc_cmyk(bpc).cmyk_to_rgb(rich, Intent::AbsoluteColorimetric);
    assert_eq!(abs(true), abs(false));
}

/// A loaded ICC CMYK profile as Proof Setup's device shows its darkest ink with the settings'
/// black-point compensation, as the working CMYK proof of the same profile does, and Simulate
/// Black Ink shows it as the lighter gray the press prints.
#[test]
fn simulate_black_ink_shows_a_loaded_cmyk_profiles_black_as_gray() {
    let c = icc_cmyk(true);
    let k100 = [0.0, 0.0, 0.0, 1.0];
    let device = ProofSetup { target: ProofTarget::Cmyk(c.settings().cmyk.clone()), ..Default::default() };
    let plain = c.proof_cmyk_to_srgb(k100, &device);
    let working = c.proof_cmyk_to_srgb(k100, &ProofSetup { target: ProofTarget::WorkingCmyk, ..Default::default() });
    assert!(plain.iter().zip(working).all(|(a, b)| (a - b).abs() < 0.01), "device {plain:?}, working {working:?}");
    let black = c.proof_cmyk_to_srgb(k100, &ProofSetup { simulate_black: true, ..device.clone() });
    assert!(plain.iter().zip(black).all(|(a, b)| b > a + 0.03), "black ink {black:?}, without {plain:?}");
    // Without black-point compensation the device shows the darkest ink as the press prints it.
    let off = icc_cmyk(false);
    let plain_off = off.proof_cmyk_to_srgb(k100, &ProofSetup { target: ProofTarget::Cmyk(off.settings().cmyk.clone()), ..Default::default() });
    assert!(plain_off.iter().zip(black).all(|(a, b)| (a - b).abs() < 0.02), "without compensation {plain_off:?}, black ink {black:?}");
}

/// #1584: every built-in profile (RGB, CMYK and gray) has each tag on a 4-byte boundary and a size
/// that is a multiple of 4 (ICC.1 §7.1.2), and still reads back as the same space.
#[test]
fn builtin_profiles_align_their_sizes_and_tags() {
    for name in BUILTIN_RGB.into_iter().chain(BUILTIN_CMYK).chain([GRAY]) {
        let icc = super::icc_bytes(name).unwrap();
        let be = |at: usize| u32::from_be_bytes([icc[at], icc[at + 1], icc[at + 2], icc[at + 3]]) as usize;
        assert_eq!(be(0), icc.len(), "{name}: header size");
        assert_eq!(icc.len() % 4, 0, "{name}: {} bytes", icc.len());
        let n = be(128);
        for i in 0..n {
            let (off, size) = (be(132 + 12 * i + 4), be(132 + 12 * i + 8));
            assert_eq!(off % 4, 0, "{name}: tag {i} at {off}");
            assert!(off + size <= icc.len());
        }
        let back = moxcms::ColorProfile::new_from_slice(&icc).unwrap();
        let orig = moxcms::ColorProfile::new_srgb();
        if name == super::SRGB {
            assert_eq!((back.red_colorant, back.green_colorant, back.blue_colorant), (orig.red_colorant, orig.green_colorant, orig.blue_colorant));
        }
    }
}

/// #2707: the CMYK profiles written here carry every tag ICC.1 requires of an output profile (the
/// tables of all three intents and the gamut tag): Windows rejects one without them, and Photos
/// then can't show a CMYK TIFF that embeds it.
#[test]
fn cmyk_profiles_have_the_tags_of_an_output_profile() {
    for name in BUILTIN_CMYK {
        let icc = icc_bytes(name).unwrap();
        let be = |at: usize| u32::from_be_bytes([icc[at], icc[at + 1], icc[at + 2], icc[at + 3]]) as usize;
        let tags: Vec<&[u8]> = (0..be(128)).map(|i| &icc[132 + 12 * i..136 + 12 * i]).collect();
        for want in [b"desc", b"cprt", b"wtpt", b"A2B0", b"A2B1", b"A2B2", b"B2A0", b"B2A1", b"B2A2", b"gamt"] {
            assert!(tags.contains(&&want[..]), "{name}: no {}", String::from_utf8_lossy(want));
        }
        let p = parse(&icc);
        assert!(p.lut_a_to_b_saturation.is_some() && p.lut_b_to_a_saturation.is_some() && p.gamut.is_some(), "{name}");
    }
}

/// A profile whose localized-name records all point at one long string is refused before moxcms
/// copies each of them; a few short names pass.
#[test]
fn aliased_localized_names_are_refused() {
    let profile = |records: u32, length: u32| {
        let mut b = vec![0u8; 128];
        b.extend(1u32.to_be_bytes());
        let tag_at = 128 + 4 + 12;
        let size = 16 + 12 * records + length;
        b.extend(b"desc");
        b.extend((tag_at as u32).to_be_bytes());
        b.extend(size.to_be_bytes());
        b.extend(b"mluc");
        b.extend([0; 4]);
        b.extend(records.to_be_bytes());
        b.extend(12u32.to_be_bytes());
        for _ in 0..records {
            b.extend(b"enUS");
            b.extend(length.to_be_bytes());
            b.extend((16 + 12 * records).to_be_bytes());
        }
        b.extend(vec![0u8; length as usize]);
        b
    };
    assert!(super::icc::localized_text_fits(&profile(3, 64)));
    assert!(!super::icc::localized_text_fits(&profile(4096, 64 << 10)));
}

/// A tag table that lists one tag many times, every entry pointing at the same long text, is
/// refused before moxcms decodes the text once per entry; distinct tags pass.
#[test]
fn repeated_tags_are_refused() {
    let profile = |sigs: &[&[u8; 4]], text: usize| {
        let mut b = vec![0u8; 128];
        b.extend((sigs.len() as u32).to_be_bytes());
        let tag_at = 128 + 4 + 12 * sigs.len();
        let size = 8 + text;
        for sig in sigs {
            b.extend(*sig);
            b.extend((tag_at as u32).to_be_bytes());
            b.extend((size as u32).to_be_bytes());
        }
        b.extend(b"text");
        b.extend([0; 4]);
        b.extend(vec![b'a'; text]);
        b
    };
    assert_eq!(super::icc::repeated_tag(&profile(&[b"desc", b"cprt", b"dmdd"], 64)), None);
    let many: Vec<&[u8; 4]> = std::iter::repeat_n(b"desc", 4096).collect();
    let bytes = profile(&many, 256 << 10);
    assert_eq!(super::icc::repeated_tag(&bytes), Some(u32::from_be_bytes(*b"desc")));
    assert!(matches!(super::icc::IccProfile::from_bytes(None, &bytes), Err(super::CmsError::BadProfile(_))));
}

/// Reloading an RGB profile under the name it had (a new file for "My RGB") changes what CMYK
/// converts to in it: the direct CMYK → RGB transform isn't kept from the old file.
#[test]
fn a_reloaded_rgb_profile_replaces_the_direct_cmyk_transform_into_it() {
    let cmyk = register_icc(&icc_bytes(GENERIC_CMYK).unwrap(), Some("Reload Test CMYK".into())).unwrap().name;
    let rgb = "Reload Test RGB";
    let cyan = [1.0, 0.0, 0.0, 0.0];
    let convert = || {
        let cms = Cms::new(&ColorSettings { rgb: rgb.into(), cmyk: cmyk.clone(), ..ColorSettings::default() }).unwrap();
        cms.cmyk_to_rgb(cyan, Intent::RelativeColorimetric)
    };
    register_icc(&icc::builtin_rgb_bytes(SRGB).unwrap(), Some(rgb.into())).unwrap();
    let in_srgb = convert();
    register_icc(&icc::builtin_rgb_bytes(PROPHOTO_RGB).unwrap(), Some(rgb.into())).unwrap();
    let in_prophoto = convert();
    // What a CMYK profile loaded afresh gives in the new file.
    let fresh = register_icc(&icc_bytes(GENERIC_CMYK).unwrap(), Some("Reload Test CMYK 2".into())).unwrap().name;
    let want = Cms::new(&ColorSettings { rgb: rgb.into(), cmyk: fresh, ..ColorSettings::default() })
        .unwrap()
        .cmyk_to_rgb(cyan, Intent::RelativeColorimetric);
    assert!(in_srgb.iter().zip(want).any(|(a, b)| (a - b).abs() > 0.05), "sRGB {in_srgb:?} vs ProPhoto {want:?}");
    assert!(in_prophoto.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-4), "after the reload {in_prophoto:?}, want {want:?}");
}

/// The app loads a profile and only then switches to the new settings, so the working spaces
/// built before the reload keep converting in between: a CMYK color they convert after it doesn't
/// leave the old RGB file's transform for the settings built afterwards.
#[test]
fn settings_built_before_a_reload_dont_leave_the_old_transform_to_the_new_ones() {
    let cmyk = register_icc(&icc_bytes(GENERIC_CMYK).unwrap(), Some("Stale Test CMYK".into())).unwrap().name;
    let rgb = "Stale Test RGB";
    let cyan = [1.0, 0.0, 0.0, 0.0];
    let settings = ColorSettings { rgb: rgb.into(), cmyk: cmyk.clone(), ..ColorSettings::default() };
    register_icc(&icc::builtin_rgb_bytes(SRGB).unwrap(), Some(rgb.into())).unwrap();
    let old = Cms::new(&settings).unwrap();
    let in_srgb = old.cmyk_to_rgb(cyan, Intent::RelativeColorimetric);
    register_icc(&icc::builtin_rgb_bytes(PROPHOTO_RGB).unwrap(), Some(rgb.into())).unwrap();
    assert_eq!(old.cmyk_to_rgb(cyan, Intent::RelativeColorimetric), in_srgb, "the old settings keep the old file");
    let in_prophoto = Cms::new(&settings).unwrap().cmyk_to_rgb(cyan, Intent::RelativeColorimetric);
    // What a CMYK profile loaded afresh gives in the new file.
    let fresh = register_icc(&icc_bytes(GENERIC_CMYK).unwrap(), Some("Stale Test CMYK 2".into())).unwrap().name;
    let want = Cms::new(&ColorSettings { cmyk: fresh, ..settings }).unwrap().cmyk_to_rgb(cyan, Intent::RelativeColorimetric);
    assert!(in_srgb.iter().zip(want).any(|(a, b)| (a - b).abs() > 0.05), "sRGB {in_srgb:?} vs ProPhoto {want:?}");
    assert!(in_prophoto.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-4), "after the reload {in_prophoto:?}, want {want:?}");
}

/// A CMYK profile converts into another CMYK profile, ink for ink, and refuses a profile
/// of another model or inks of the wrong count.
#[test]
fn cmyk_profiles_convert_into_each_other_directly() {
    let generic = IccProfile::from_bytes(Some("A".into()), &icc_bytes(GENERIC_CMYK).unwrap()).unwrap();
    let device = IccProfile::from_bytes(Some("B".into()), &icc_bytes(DEVICE_CMYK).unwrap()).unwrap();
    let srgb = IccProfile::from_bytes(None, &icc_bytes(SRGB).unwrap()).unwrap();
    let inks = [0.2, 0.4, 0.6, 0.1];
    let out = generic.to_same_model_of(&device, &inks, Intent::RelativeColorimetric, false).unwrap();
    assert_eq!(out.len(), 4);
    assert!(out.iter().zip(inks).any(|(a, b)| (a - b).abs() > 0.01), "{out:?}");
    assert!(generic.to_same_model_of(&srgb, &inks, Intent::RelativeColorimetric, false).is_none());
    assert!(generic.to_same_model_of(&device, &inks[..3], Intent::RelativeColorimetric, false).is_none());
}

#[test]
fn tagged_srgb_uses_the_generic_press_separation_for_each_intent() {
    let cms = Cms::default();
    let srgb = IccProfile::from_bytes(None, &icc_bytes(SRGB).unwrap()).unwrap();
    let rgb = [0.24, 0.71, 0.43];
    let separate = |intent| cms.profile_to_cmyk(&srgb, &rgb, intent).unwrap();
    let perceptual = separate(Intent::Perceptual);
    let saturation = separate(Intent::Saturation);
    assert_ne!(perceptual, saturation);
    for (intent, actual) in [(Intent::Perceptual, perceptual), (Intent::Saturation, saturation)] {
        let expected = cms.srgb_to_cmyk(rgb, intent);
        let [c, m, y, k] = [0, 1, 2, 3].map(|i| (actual[i] - expected[i]).abs());
        assert!(c.max(m).max(y).max(k) < 0.01, "{intent:?}: {actual:?} vs {expected:?}");
    }
}

#[test]
fn assumed_srgb_and_tagged_srgb_match_in_the_shadows_of_a_loaded_press_profile() {
    let press = icc_bytes(GENERIC_CMYK).unwrap();
    let loaded = |bpc| Cms::new(&ColorSettings { rgb: PROPHOTO_RGB.into(), bpc, ..ColorSettings::default() }).unwrap().with_cmyk_icc(&press).unwrap();
    let srgb = IccProfile::from_bytes(None, &icc_bytes(SRGB).unwrap()).unwrap();
    let intent = Intent::RelativeColorimetric;
    let shadow = [0.2; 3];
    let cms = loaded(true);
    let assumed = cms.assumed_srgb_to_cmyk(shadow, intent);
    let tagged = cms.profile_to_cmyk(&srgb, &shadow, intent).unwrap();
    let uncompensated = loaded(false).assumed_srgb_to_cmyk(shadow, intent);
    assert!(assumed.iter().zip(tagged).all(|(a, b)| (a - b).abs() < 0.005), "assumed {assumed:?}, tagged {tagged:?}");
    assert!(assumed.iter().zip(uncompensated).any(|(a, b)| (a - b).abs() > 0.005), "compensated {assumed:?}, uncompensated {uncompensated:?}");
}

fn raised_black_rgb() -> IccProfile {
    use moxcms::{ColorProfile, DataColorSpace, LutMultidimensionalType, LutStore, LutWarehouse, Matrix3d, ProfileClass, ToneReprCurve, Vector3d};

    let mut grid_points = [0; 16];
    grid_points[..3].fill(2);
    // Each intent has a different black point, so reusing another intent's measurement is visible.
    let table = |black| {
        let clut = (0..8)
            .flat_map(|i| {
                let rgb = [2, 1, 0].map(|bit| if (i >> bit) & 1 == 0 { black } else { 1.0 });
                let lab = lab::srgb_to_lab(rgb);
                [lab.l / 100.0, (lab.a + 128.0) / 255.0, (lab.b + 128.0) / 255.0].map(|v| (v * 65_535.0).round() as u16)
            })
            .collect();
        LutWarehouse::Multidimensional(LutMultidimensionalType {
            num_input_channels: 3,
            num_output_channels: 3,
            grid_points,
            clut: Some(LutStore::Store16(clut)),
            a_curves: vec![ToneReprCurve::Parametric(vec![1.0]); 3],
            b_curves: vec![ToneReprCurve::Parametric(vec![1.0]); 3],
            m_curves: vec![],
            matrix: Matrix3d::IDENTITY,
            bias: Vector3d::default(),
        })
    };
    let mut profile = ColorProfile::default();
    profile.profile_class = ProfileClass::InputDevice;
    profile.color_space = DataColorSpace::Rgb;
    profile.pcs = DataColorSpace::Lab;
    profile.white_point = moxcms::WHITE_POINT_D50.to_xyzd();
    profile.lut_a_to_b_colorimetric = Some(table(0.35));
    profile.lut_a_to_b_perceptual = Some(table(0.45));
    profile.lut_a_to_b_saturation = Some(table(0.55));
    IccProfile::from_profile(None, profile).unwrap()
}

#[test]
fn a_forward_only_rgb_profile_is_a_source_of_tagged_colors() {
    let source = raised_black_rgb();
    assert!(!source.usable());
    let dest = Cms::new(&ColorSettings { rgb: PROPHOTO_RGB.into(), ..ColorSettings::default() }).unwrap();
    assert!(dest.tagged_to_rgb(&source, &[0.6, 0.3, 0.2]).is_some());
}

#[test]
fn untagged_srgb_converts_with_the_destination_intent_as_tagged_srgb_does() {
    // Tables that differ by intent, read as Lab to RGB.
    let mut profile = parse(&raised_black_rgb().bytes().unwrap());
    profile.profile_class = moxcms::ProfileClass::DisplayDevice;
    profile.lut_b_to_a_perceptual = profile.lut_a_to_b_perceptual.clone();
    profile.lut_b_to_a_colorimetric = profile.lut_a_to_b_colorimetric.clone();
    profile.lut_b_to_a_saturation = profile.lut_a_to_b_saturation.clone();
    let rgb = RgbSpace::Icc(Arc::new(IccProfile::from_profile(None, profile).unwrap()));
    let dest = Cms { rgb, ..Cms::new(&ColorSettings { intent: Intent::Perceptual, ..ColorSettings::default() }).unwrap() };
    let srgb = builtin_rgb_cache(SRGB).unwrap();
    let numbers = [0.3, 0.2, 0.25];
    let assumed = dest.assumed_srgb_to_rgb(numbers);
    assert_eq!(assumed, dest.tagged_to_rgb(&srgb, &numbers));
    assert_ne!(assumed.unwrap(), dest.srgb_to_rgb(numbers), "the fixture distinguishes the intents");
}

#[test]
fn tagged_inks_outside_srgb_keep_their_color_in_a_builtin_press() {
    let bytes = icc_bytes(FOGRA51_CMYK).unwrap();
    let source = Arc::new(IccProfile::from_bytes(None, &bytes).unwrap());
    let dest = Cms::default();
    let (intent, bpc) = (dest.settings().intent, dest.settings().bpc);
    let cyan = [1.0, 0.0, 0.0, 0.0];
    let appearance = source.to_d50_lab(&cyan, intent, bpc).unwrap().0;
    let error = |inks: Color| delta_e2000(dest.lab(&inks), appearance);
    let direct = error(dest.tagged_cmyk(&source, cyan).unwrap());
    let through_srgb = error(dest.with_cmyk_icc(&bytes).unwrap().convert_into(&dest, &Color::cmyk(1.0, 0.0, 0.0, 0.0), intent));
    assert!(direct < through_srgb, "directly {direct}, through sRGB {through_srgb}");
}

#[test]
fn forward_only_inks_reach_device_cmyk_with_the_chosen_intent() {
    let mut profile = parse(&icc_bytes(GENERIC_CMYK).unwrap());
    profile.lut_b_to_a_perceptual = None;
    profile.lut_b_to_a_colorimetric = None;
    profile.lut_b_to_a_saturation = None;
    let source = Arc::new(IccProfile::from_profile(None, profile).unwrap());
    let srgb = builtin_rgb_cache(SRGB).unwrap();
    let inks = [0.3, 0.2, 0.1, 0.2];
    for intent in [Intent::AbsoluteColorimetric, Intent::Perceptual, Intent::Saturation] {
        let dest = Cms::new(&ColorSettings { cmyk: DEVICE_CMYK.into(), intent, bpc: true, ..ColorSettings::default() }).unwrap();
        let [c, m, y, k] = naive_rgb_to_cmyk(source.to_rgb_of(&srgb, &inks, intent, false).unwrap());
        assert_eq!(dest.tagged_cmyk(&source, inks), Some(Color::cmyk(c, m, y, k)), "{intent:?}");
    }
}

#[test]
fn many_inks_of_one_carried_profile_compare_it_with_the_builtin_press_once() {
    let dest = Cms::new(&ColorSettings::default()).unwrap();
    let CmykSpace::Generic(press) = &dest.cmyk else { panic!("the default press is built in") };
    let (intent, bpc) = (dest.settings().intent, dest.settings().bpc);
    let builtin = icc_bytes(GENERIC_CMYK).unwrap();
    // Another creator signature: the same description and tables in a different file.
    let mut edited = builtin.to_vec();
    edited[80] ^= 1;
    let read = |bytes: &[u8]| IccProfile::from_bytes(None, bytes).unwrap();
    let cases = [
        ("the press's own file", read(&builtin), 1),
        ("another file of the same name", read(&edited), 1),
        ("a profile made in memory", IccProfile::from_profile(None, parse(&edited)).unwrap(), 1),
        ("another press", read(&icc_bytes(DEVICE_CMYK).unwrap()), 0),
    ];
    for (case, profile, comparisons) in cases {
        let keeps = profile.bytes().unwrap()[..] == builtin[..];
        let profile = Arc::new(profile);
        icc::SOURCE_COMPARISONS.set(0);
        for inks in [[0.4, 0.3, 0.2, 0.8], [0.1, 0.6, 0.8, 0.0], [0.5, 0.1, 0.3, 0.1]] {
            let [c, m, y, k] = if keeps {
                inks
            } else {
                let (lab, bpc_skipped) = profile.to_d50_lab(&inks, intent, bpc).unwrap();
                press.from_lab(lab, intent, bpc && !bpc_skipped)
            };
            assert_eq!(dest.tagged_cmyk(&profile, inks), Some(Color::cmyk(c, m, y, k)), "{case}: {inks:?}");
        }
        assert_eq!(icc::SOURCE_COMPARISONS.get(), comparisons, "{case}");
    }
}

#[test]
fn inks_whose_profile_lacks_the_intent_do_not_convert() {
    let mut profile = parse(&icc_bytes(FOGRA51_CMYK).unwrap());
    profile.lut_a_to_b_saturation = None;
    let source = Arc::new(IccProfile::from_profile(None, profile).unwrap());
    let loaded = icc_bytes(GENERIC_CMYK).unwrap();
    for (intent, converts) in [(Intent::RelativeColorimetric, true), (Intent::Saturation, false)] {
        let press = Cms::new(&ColorSettings { intent, ..ColorSettings::default() }).unwrap();
        let device = Cms::new(&ColorSettings { cmyk: DEVICE_CMYK.into(), intent, ..ColorSettings::default() }).unwrap();
        for dest in [press.with_cmyk_icc(&loaded).unwrap(), press, device] {
            assert_eq!(dest.tagged_cmyk(&source, [0.3, 0.2, 0.1, 0.2]).is_some(), converts, "{intent:?} into {}", dest.settings().cmyk);
        }
    }
}

#[test]
fn a_forward_only_rgb_profiles_device_black_maps_to_the_press_black_with_bpc() {
    let source = raised_black_rgb();
    let dest = IccProfile::from_bytes(None, &icc_bytes(GENERIC_CMYK).unwrap()).unwrap();
    let intent = Intent::RelativeColorimetric;
    let black = [0.0; 3];
    assert!(source.from_srgb(black, intent).is_none());
    let lightness = |inks: &[f32]| lab::srgb_to_lab(dest.to_srgb(inks, intent).unwrap()).l;
    let press_black = lightness(&dest.from_srgb(black, intent).unwrap());
    let separate = |bpc| lightness(&source.to_cmyk_of(&dest, &black, intent, bpc).unwrap());
    let (on, off) = (separate(true), separate(false));
    assert!(off > press_black + 1.0 && (on - press_black).abs() < (off - press_black) * 0.5, "with {on}, without {off}, press black {press_black}");
}

#[test]
fn tagged_raised_black_maps_to_builtin_press_black_with_intent_specific_bpc() {
    let source = raised_black_rgb();
    let srgb = IccProfile::from_bytes(None, &icc_bytes(SRGB).unwrap()).unwrap();
    let with_bpc = Cms::default();
    let without_bpc = Cms::new(&ColorSettings { bpc: false, ..ColorSettings::default() }).unwrap();
    let rel = Intent::RelativeColorimetric;
    let black = [0.0; 3];
    let separate = |cms: &Cms, intent| cms.profile_to_cmyk(&source, &black, intent).unwrap();
    let lightness = |inks| with_bpc.cmyk_to_lab(inks).l;
    let mut previous_off = 0.0;
    for intent in [rel, Intent::Perceptual, Intent::Saturation] {
        let press_black = lightness(with_bpc.srgb_to_cmyk(black, intent));
        let compensated = separate(&with_bpc, intent);
        let on = lightness(compensated);
        let off = lightness(separate(&without_bpc, intent));
        assert!((on - press_black).abs() < 0.5 && off > press_black + 1.0, "{intent:?}: with {on}, without {off}, press black {press_black}");
        assert!(off > previous_off + 1.0, "{intent:?}: the fixture should use a higher black point for each intent");
        assert!(with_bpc.profile_to_cmyk(&source, &black[..2], intent).is_none());
        assert_eq!(separate(&with_bpc, intent), compensated, "{intent:?}: reuse the measured black");
        previous_off = off;
    }
    assert_eq!(separate(&with_bpc, Intent::AbsoluteColorimetric), separate(&without_bpc, Intent::AbsoluteColorimetric));
    let shadow = [0.2; 3];
    let tagged = with_bpc.profile_to_cmyk(&srgb, &shadow, rel).unwrap();
    let assumed = with_bpc.srgb_to_cmyk(shadow, rel);
    let [c, m, y, k] = [0, 1, 2, 3].map(|i| (tagged[i] - assumed[i]).abs());
    assert!(c.max(m).max(y).max(k) < 0.005, "tagged {tagged:?}, sRGB {assumed:?}");
}

#[test]
fn missing_cmyk_saturation_readback_preserves_wide_gamut_conversion() {
    let source_bytes = icc_bytes(FOGRA51_CMYK).unwrap();
    let mut profile = parse(&icc_bytes(GENERIC_CMYK).unwrap());
    profile.lut_a_to_b_saturation = None;
    let dest_bytes = icc::encode(&profile).unwrap();
    let loaded = |bytes, bpc| Cms::new(&ColorSettings { bpc, ..ColorSettings::default() }).unwrap().with_cmyk_icc(bytes).unwrap();
    let source = loaded(&source_bytes, true);
    let dest = loaded(&dest_bytes, true);
    let uncompensated = loaded(&source_bytes, false);
    let intent = Intent::Saturation;
    let color = Color::cmyk(1.0, 0.0, 0.0, 0.0);
    let inks = [1.0, 0.0, 0.0, 0.0];
    let direct = uncompensated.convert_into(&dest, &color, intent);
    let [c, m, y, k] = dest.lab_to_cmyk(source.cmyk_display_lab(inks), intent);
    assert_ne!(direct, Color::cmyk(c, m, y, k), "the fixture distinguishes the display fallback");
    assert_eq!(source.convert_into_with_status(&dest, &color, intent), (direct, true));
    assert_eq!(source.convert_into(&dest, &color, intent), direct);
    assert_eq!(uncompensated.convert_into_with_status(&dest, &color, intent), (direct, false));
    for intent in [Intent::RelativeColorimetric, Intent::AbsoluteColorimetric] {
        assert!(!source.convert_into_with_status(&dest, &color, intent).1);
    }
}

#[test]
fn cmyk_conversion_keeps_the_direct_result_when_source_black_cannot_be_measured() {
    let bytes = icc_bytes(GENERIC_CMYK).unwrap();
    let mut forward_only = parse(&bytes);
    forward_only.lut_b_to_a_perceptual = None;
    forward_only.lut_b_to_a_colorimetric = None;
    forward_only.lut_b_to_a_saturation = None;
    let source = IccProfile::from_profile(None, forward_only).unwrap();
    let dest = IccProfile::from_bytes(None, &bytes).unwrap();
    let rel = Intent::RelativeColorimetric;
    let inks = [0.0, 0.0, 0.0, 0.5];
    assert!(source.from_srgb([0.0; 3], rel).is_none());
    let expected = source.to_cmyk_of(&dest, &inks, rel, false).unwrap();
    for _ in 0..2 {
        assert_eq!(source.to_cmyk_of_with_status(&dest, &inks, rel, true), Some((expected, true)));
    }
    assert!(source.to_cmyk_of_with_status(&dest, &inks[..3], rel, true).is_none());
}

#[test]
fn reloaded_generated_press_tables_map_tagged_black_without_a_second_destination_remap() {
    let bytes = icc_bytes(GENERIC_CMYK).unwrap();
    let with_bpc = Cms::default().with_cmyk_icc(&bytes).unwrap();
    let without_bpc = Cms::new(&ColorSettings { bpc: false, ..ColorSettings::default() }).unwrap().with_cmyk_icc(&bytes).unwrap();
    let press = IccProfile::from_bytes(None, &bytes).unwrap();
    let srgb = IccProfile::from_bytes(None, &icc_bytes(SRGB).unwrap()).unwrap();
    let raised = raised_black_rgb();
    let black = [0.0; 3];
    let printed = |inks: &[f32]| lab::srgb_to_lab(press.to_srgb(inks, Intent::RelativeColorimetric).unwrap());
    for intent in [Intent::Perceptual, Intent::Saturation] {
        let expected = printed(&without_bpc.profile_to_cmyk(&srgb, &black, intent).unwrap());
        let raised_uncompensated = printed(&without_bpc.profile_to_cmyk(&raised, &black, intent).unwrap());
        assert!(raised_uncompensated.l > expected.l + 1.0, "{intent:?}: raised {raised_uncompensated:?}, press black {expected:?}");
        for source in [&srgb, &raised] {
            let actual = printed(&with_bpc.profile_to_cmyk(source, &black, intent).unwrap());
            assert!(delta_e2000(actual, expected) < 0.5, "{intent:?}: {actual:?}, press black {expected:?}");
        }
    }
}

#[test]
fn a_cmyk_description_alone_does_not_disable_destination_compensation() {
    let mut profile = parse(&icc_bytes(GENERIC_CMYK).unwrap());
    profile.lut_b_to_a_perceptual = profile.lut_b_to_a_colorimetric.clone();
    profile.lut_b_to_a_saturation = profile.lut_b_to_a_colorimetric.clone();
    let bytes = icc::encode(&profile).unwrap();
    let loaded = |bpc| Cms::new(&ColorSettings { bpc, ..ColorSettings::default() }).unwrap().with_cmyk_icc(&bytes).unwrap();
    let srgb = IccProfile::from_bytes(None, &icc_bytes(SRGB).unwrap()).unwrap();
    let (with_bpc, without_bpc) = (loaded(true), loaded(false));
    for intent in [Intent::Perceptual, Intent::Saturation] {
        let sample = [0.2; 3];
        let on = with_bpc.profile_to_cmyk(&srgb, &sample, intent).unwrap();
        let off = without_bpc.profile_to_cmyk(&srgb, &sample, intent).unwrap();
        assert!(on.into_iter().zip(off).any(|(a, b)| (a - b).abs() > 0.005), "{intent:?}: with {on:?}, without {off:?}");
    }
}

/// With black-point compensation, a CMYK profile's darkest ink converts into an ink as dark as a
/// darker profile's darkest ink, and a dark grey of a darker profile converts lighter into a
/// profile whose black is lighter; absolute colorimetric never compensates.
#[test]
fn cmyk_to_cmyk_compensates_the_black_point() {
    let generic = IccProfile::from_bytes(Some("A".into()), &icc_bytes(GENERIC_CMYK).unwrap()).unwrap();
    let device = IccProfile::from_bytes(Some("B".into()), &icc_bytes(DEVICE_CMYK).unwrap()).unwrap();
    let rel = Intent::RelativeColorimetric;
    let lightness = |p: &IccProfile, inks: &[f32]| lab::srgb_to_lab(p.to_srgb(inks, rel).unwrap()).l;
    let black = |p: &IccProfile| p.from_srgb([0.0; 3], rel).unwrap();
    // Generic CMYK's black is a dark grey, the uncalibrated profile's is black.
    let (light, dark) = (lightness(&generic, &black(&generic)), lightness(&device, &black(&device)));
    assert!(light > dark + 5.0, "{light} vs {dark}");
    let into_device = |bpc| lightness(&device, &generic.to_same_model_of(&device, &black(&generic), rel, bpc).unwrap());
    let (on, off) = (into_device(true), into_device(false));
    assert!((on - dark).abs() < 1.5 && off > dark + 5.0, "with {on}, without {off}, the black {dark}");
    let grey = device.from_srgb([0.2; 3], rel).unwrap();
    let into_generic = |bpc| lightness(&generic, &device.to_same_model_of(&generic, &grey, rel, bpc).unwrap());
    let (on, off) = (into_generic(true), into_generic(false));
    assert!(on > off + 1.0, "with {on}, without {off}");
    for (from, to, inks) in [(&generic, &device, black(&generic)), (&device, &generic, grey)] {
        let abs = |bpc| from.to_same_model_of(to, &inks, Intent::AbsoluteColorimetric, bpc).unwrap();
        assert_eq!(abs(true), abs(false));
    }
    // Convert to Working Space (Cms::convert_into) compensates as Color Settings say.
    let device_name = register_icc(&icc_bytes(DEVICE_CMYK).unwrap(), Some("Test ICC Device CMYK".into())).unwrap().name;
    let rich = Color::Cmyk { c: 0.9, m: 0.8, y: 0.8, k: 1.0 };
    let convert = |bpc| {
        let dest = Cms::new(&ColorSettings { cmyk: device_name.clone(), bpc, ..ColorSettings::default() }).unwrap();
        icc_cmyk(bpc).convert_into(&dest, &rich, rel)
    };
    assert_ne!(convert(true), convert(false));
    // White is untouched.
    let white = generic.to_same_model_of(&device, &[0.0; 4], rel, true).unwrap();
    assert!(white.len() == 4 && white.iter().all(|v| *v < 0.01), "{white:?}");
}

/// A CMYK profile taken from bytes (an image's embedded profile) shows CMYK as that profile does
/// as a loaded working space, without registering it; other profiles are refused.
#[test]
fn a_cmyk_profile_from_bytes_converts_as_a_loaded_one_without_registering() {
    let bytes = icc_bytes(FOGRA52_CMYK).unwrap();
    let working = Cms::new(&ColorSettings::default()).unwrap();
    let own = working.with_cmyk_icc(&bytes).unwrap();
    let registered = || USER.read().unwrap_or_else(|e| e.into_inner()).iter().any(|p| p.bytes().is_ok_and(|b| b[..] == bytes[..]));
    assert!(!registered(), "nothing registered");
    let name = register_icc(&bytes, Some("Embedded Source Test CMYK".into())).unwrap().name;
    let loaded = Cms::new(&ColorSettings { cmyk: name, ..ColorSettings::default() }).unwrap();
    let magenta = [0.0, 1.0, 0.0, 0.0];
    assert_eq!(own.cmyk_to_srgb(magenta, false), loaded.cmyk_to_srgb(magenta, false));
    assert_eq!(own.cmyk_display_lab(magenta), loaded.cmyk_display_lab(magenta));
    // The working CMYK shows the same inks differently: the profile is in use.
    let de = delta_e2000(lab::srgb_to_lab(own.cmyk_to_srgb(magenta, false)), lab::srgb_to_lab(working.cmyk_to_srgb(magenta, false)));
    assert!(de > 3.0, "ΔE {de}");
    // The settings themselves are kept.
    assert_eq!(own.settings(), working.settings());
    let rgb = icc::builtin_rgb_bytes(PROPHOTO_RGB).unwrap();
    assert!(matches!(working.with_cmyk_icc(&rgb), Err(CmsError::Unsupported(_))));
    assert!(matches!(working.with_cmyk_icc(b"not a profile"), Err(CmsError::BadProfile(_))));
}

/// Black-point compensation applies to sRGB → CMYK through a loaded output profile, not only to
/// CMYK → RGB: the same blue separates with less ink when compensation is on.
#[test]
fn black_point_compensation_applies_to_rgb_separation_through_a_loaded_cmyk_profile() {
    let bytes = craft_cms::Builtin::CoatedFogra39.profile().to_bytes();
    let load = |bpc| Cms::new(&ColorSettings { bpc, ..ColorSettings::default() }).unwrap().with_cmyk_icc(&bytes).unwrap();
    let (on, off) = (load(true), load(false));
    let separate = |c: &Cms| c.srgb_to_cmyk([0.0, 0.0, 1.0], Intent::RelativeColorimetric);
    let (with, without) = (separate(&on), separate(&off));
    assert_ne!(with, without, "BPC changes how sRGB blue separates");
    assert!(with.iter().sum::<f32>() < without.iter().sum::<f32>(), "BPC separates sRGB blue with less total ink: {with:?} vs {without:?}");
}
