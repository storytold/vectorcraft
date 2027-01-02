use super::*;

fn parse(bytes: &[u8]) -> craft_cms::Profile {
    craft_cms::Profile::parse(bytes).unwrap()
}

#[test]
fn embedded_cmyk_proof_uses_its_own_cached_transform() {
    let parent = Cms::new(&ColorSettings { cmyk: DEVICE_CMYK.into(), ..Default::default() }).unwrap();
    let press = icc_bytes(GENERIC_CMYK).unwrap();
    let local = parent.with_cmyk_icc(&press).unwrap();
    assert!(local.has_cmyk_icc(&press));
    assert!(!local.has_cmyk_icc(&icc_bytes(DEVICE_CMYK).unwrap()));
    let proof = ProofSetup { target: ProofTarget::Cmyk(DEVICE_CMYK.into()), preserve_numbers: true, ..Default::default() };
    let rgb = [0.25, 0.5, 0.75];
    let expected = local.proof_srgb(rgb, &proof);
    assert!(delta_e2000(lab::srgb_to_lab(expected), lab::srgb_to_lab(parent.proof_srgb(rgb, &proof))) > 2.0);
    let parent_sample = parent.proof_lut(&proof).apply(rgb);
    let got = local.proof_lut(&proof).apply(rgb);
    assert_ne!(parent_sample, got);
    assert!(delta_e2000(lab::srgb_to_lab(got), lab::srgb_to_lab(expected)) < 0.1, "{got:?} vs {expected:?}");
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
        assert_eq!(parse(&bytes).color_space, craft_cms::ColorSpace::Cmyk);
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
    let white = p.white_point;
    let paper = lab::lab_to_xyz(generic.paper);
    for (got, want) in white.iter().zip(paper) {
        assert!((*got - f64::from(want)).abs() < 2e-3, "{white:?} vs {paper:?}");
    }
}

#[test]
fn gray_is_srgb_toned() {
    let p = IccProfile::from_bytes(None, &icc_bytes(GRAY).unwrap()).unwrap();
    assert_eq!((p.name.as_str(), p.kind), (GRAY, ProfileKind::Gray));
    for v in [0.0f32, 0.25, 0.5, 1.0] {
        let got: [f32; 3] = p.to_srgb(&[v], Intent::RelativeColorimetric).unwrap();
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
            // test-lint: allow all-unguarded the slice holds 3 values and one is [f32; 3]
            assert!(dst[i * 3..i * 3 + 3].iter().zip(one).all(|(a, b)| (a - b).abs() < 1e-5), "{intent:?} {rgb:?}: {dst:?} vs {one:?}");
        }
    }
    // Lengths that aren't whole pixels, or a destination of another size, are refused.
    assert!(p.to_srgb_pixels(&[0.5; 4], &mut [0.0; 3], Intent::Perceptual).is_none());
    assert!(p.to_srgb_pixels(&[0.5; 3], &mut [0.0; 6], Intent::Perceptual).is_none());
    let gray = IccProfile::from_bytes(None, &icc_bytes(GRAY).unwrap()).unwrap();
    let mut dst = [0.0; 6];
    gray.to_srgb_pixels(&[0.25, 0.75], &mut dst, Intent::RelativeColorimetric).unwrap();
    // test-lint: allow all-unguarded both sides are arrays of 6 values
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
        // test-lint: allow all-unguarded d and h are [f32; 3]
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
    // test-lint: allow all-unguarded off is [f32; 3]
    assert!(off.iter().all(|v| *v > 0.1), "without: {off:?}");
    // test-lint: allow all-unguarded on and off are [f32; 3]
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
    let white: [f32; 3] = icc_cmyk(true).cmyk_to_rgb([0.0; 4], Intent::RelativeColorimetric);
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
    // test-lint: allow all-unguarded plain and working are [f32; 3]
    assert!(plain.iter().zip(working).all(|(a, b)| (a - b).abs() < 0.01), "device {plain:?}, working {working:?}");
    let black = c.proof_cmyk_to_srgb(k100, &ProofSetup { simulate_black: true, ..device.clone() });
    // test-lint: allow all-unguarded plain and black are [f32; 3]
    assert!(plain.iter().zip(black).all(|(a, b)| b > a + 0.03), "black ink {black:?}, without {plain:?}");
    // Without black-point compensation the device shows the darkest ink as the press prints it.
    let off = icc_cmyk(false);
    let plain_off = off.proof_cmyk_to_srgb(k100, &ProofSetup { target: ProofTarget::Cmyk(off.settings().cmyk.clone()), ..Default::default() });
    // test-lint: allow all-unguarded plain_off and black are [f32; 3]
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
        let back = parse(&icc);
        if name == super::SRGB {
            assert_eq!(back.matrix, craft_cms::builtin::srgb().matrix);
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
        assert!(p.a2b[2].is_some() && p.b2a[2].is_some() && p.gamut.is_some(), "{name}");
    }
}

/// A profile whose localized-name records all point at one long string is refused, as a reader that
/// copies each of them would need far more memory than the file takes; a few short names pass.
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
/// refused, as which one counts depends on the reader; distinct tags pass.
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
    IccProfile::from_profile(None, raised_black_tables(3).with_encoded_bytes()).unwrap()
}

/// An RGB or gray profile with a table for each intent, which show its black as the sRGB grays 0.45
/// (perceptual), 0.35 (colorimetric) and 0.55 (saturation), and with none from Lab.
fn raised_black_tables(channels: usize) -> craft_cms::Profile {
    use craft_cms::pipeline::Stage;
    use craft_cms::profile::{Lut, LutKind};

    // Each intent has a different black point, so reusing another intent's measurement is visible.
    let table = |black| {
        let clut = (0..(1 << channels))
            .flat_map(|i| {
                let bits = if channels == 1 { [0; 3] } else { [2, 1, 0] };
                let rgb = bits.map(|bit| if (i >> bit) & 1 == 0 { black } else { 1.0 });
                let lab = lab::srgb_to_lab(rgb);
                [lab.l / 100.0, (lab.a + 128.0) / 255.0, (lab.b + 128.0) / 255.0]
            })
            .collect();
        let clut = craft_cms::Clut::new(vec![2; channels], 3, clut).unwrap();
        let identity = |n| Stage::Curves(vec![craft_cms::Curve::Identity; n]);
        Some(Lut { kind: LutKind::Ab, inputs: channels, outputs: 3, stages: vec![identity(channels), Stage::Clut(clut), identity(3)] })
    };
    let mut profile = craft_cms::builtin::srgb().clone();
    profile.class = craft_cms::ProfileClass::Input;
    if channels == 1 {
        profile.color_space = craft_cms::ColorSpace::Gray;
    }
    profile.pcs = craft_cms::Pcs::Lab;
    (profile.matrix, profile.trc) = (None, None);
    profile.a2b = [table(0.45), table(0.35), table(0.55)];
    profile
}

/// Images and tagged colors in a profile without a table for the intent asked for convert with its
/// perceptual table, and not at all with a saturation table alone.
#[test]
fn a_profile_without_a_table_for_the_intent_converts_with_its_perceptual_one() {
    // With every table, or with one alone.
    let with = |channels: usize, kept: Option<usize>| {
        let mut profile = raised_black_tables(channels);
        for (_, table) in profile.a2b.iter_mut().enumerate().filter(|(i, _)| kept.is_some_and(|kept| kept != *i)) {
            *table = None;
        }
        IccProfile::from_profile(None, profile.with_encoded_bytes()).unwrap()
    };
    let asked = [Intent::Perceptual, Intent::RelativeColorimetric, Intent::Saturation];
    for channels in [1, 3] {
        let sample = &[0.0; 3][..channels];
        let shown = |profile: IccProfile| asked.map(|intent| profile.to_srgb(sample, intent).map(|[red, ..]| (red * 100.0).round() as u8));
        assert_eq!(shown(with(channels, None)), [Some(45), Some(35), Some(55)]);
        assert_eq!(shown(with(channels, Some(0))), [Some(45); 3]);
        assert_eq!(shown(with(channels, Some(2))), [None, None, Some(55)]);
    }
    let [red, green, blue] = with(1, Some(0)).to_srgb(&[0.5], Intent::RelativeColorimetric).unwrap();
    assert!(red.min(green).min(blue) > 0.6, "the gray table lightens the midtone: {red}, {green}, {blue}");

    let (every, perceptual, saturation) = (raised_black_rgb(), with(3, Some(0)), with(3, Some(2)));
    // The red, in hundredths, that black shows as in an image, and in a tagged color and a tagged
    // pixel with the intent of the settings.
    let black = |profile: &IccProfile, intent| {
        let cms = Cms::new(&ColorSettings { intent, bpc: false, ..ColorSettings::default() }).unwrap();
        let (mut image, mut pixel) = ([0.0; 3], [0.0; 3]);
        cms.rgb_pixels_to_rgb(Some(profile), &[0.0; 3], &mut image)?;
        cms.tagged_to_rgb_pixels(profile, &[0.0; 3], &mut pixel)?;
        Some([image, cms.tagged_to_rgb(profile, &[0.0; 3])?, pixel].map(|[red, ..]| (red * 100.0).round() as u8))
    };
    assert_eq!(black(&every, Intent::Saturation), Some([35, 55, 55]));
    assert_eq!(black(&perceptual, Intent::Saturation), Some([45; 3]));
    assert_eq!(black(&saturation, Intent::RelativeColorimetric), None);

    // A color space converts out of its profile and into it, with the perceptual table where it has no
    // colorimetric one, and not with a saturation table alone.
    let mut space = raised_black_tables(3);
    space.b2a = space.a2b.clone();
    let usable = |space: &craft_cms::Profile| IccProfile::from_profile(None, space.clone().with_encoded_bytes()).unwrap().usable();
    assert!(usable(&space));
    (space.a2b[1], space.b2a[1]) = (None, None);
    assert!(usable(&space));
    let mut saturation_out = space.clone();
    saturation_out.a2b[0] = None;
    space.b2a[0] = None;
    assert_eq!([&saturation_out, &space].map(usable), [false; 2], "a saturation table alone out of the profile, and into it");
}

/// A profile of the colors of `space` whose tables tell which of them converts a color. The level of a
/// table is the L* of the darkest device color, black ink alone in a CMYK profile. From there to
/// white, of L* 100, the lightness is linear in the device values. `a2b` has the levels of the tables
/// out of the profile and `b2a` those of the tables into it, for the perceptual, colorimetric and
/// saturation intents. An intent without a level has no table.
fn leveled(space: craft_cms::ColorSpace, a2b: [Option<f32>; 3], b2a: [Option<f32>; 3]) -> craft_cms::Profile {
    use craft_cms::Curve;
    use craft_cms::pipeline::Stage;
    use craft_cms::profile::{Lut, LutKind};

    let channels = match space {
        craft_cms::ColorSpace::Cmyk => 4,
        craft_cms::ColorSpace::Rgb => 3,
        _ => 1,
    };
    let press = channels == 4;
    let identity = |n| Stage::Curves(vec![Curve::Identity; n]);
    let lut = |inputs, outputs, curves, grid: Vec<f32>| {
        let clut = Stage::Clut(craft_cms::Clut::new(vec![2; inputs], outputs, grid).unwrap());
        Lut { kind: LutKind::Ab, inputs, outputs, stages: vec![curves, clut, identity(outputs)] }
    };
    // The last input changes first in a grid: black ink, or the last of three equal values.
    let out = |level: f32| {
        let corner = |i: usize| [if (i & 1 == 1) == press { level / 100.0 } else { 1.0 }, 128.0 / 255.0, 128.0 / 255.0];
        lut(channels, 3, identity(channels), (0..1 << channels).flat_map(corner).collect())
    };
    // L* is the first of the inputs and changes last. Its curve takes the level, and what is darker, to 0.
    let into = |level: f32| {
        let lightness = Curve::Table((0..=100).map(|l| ((l as f32 - level) / (100.0 - level)).max(0.0)).collect());
        let corner =
            |i: usize| if press { vec![0.0, 0.0, 0.0, if i < 4 { 1.0 } else { 0.0 }] } else { vec![if i < 4 { 0.0 } else { 1.0 }; channels] };
        lut(3, channels, Stage::Curves(vec![lightness, Curve::Identity, Curve::Identity]), (0..8).flat_map(corner).collect())
    };
    let mut profile = craft_cms::builtin::srgb().clone();
    (profile.class, profile.color_space, profile.pcs) = (craft_cms::ProfileClass::Output, space, craft_cms::Pcs::Lab);
    (profile.matrix, profile.trc) = (None, None);
    (profile.a2b, profile.b2a) = (a2b.map(|level| level.map(out)), b2a.map(|level| level.map(into)));
    profile.description = "Leveled".into();
    profile.with_encoded_bytes()
}

/// Each direction of a profile converts with its table for the intent, and without one with its
/// perceptual table: the order of ICC.1:2022, 8.10.2. Absolute colorimetric has the table of relative
/// colorimetric, and no other intent's table is used.
#[test]
fn each_direction_of_a_profile_has_the_table_order_of_the_icc_specification() {
    use craft_cms::ColorSpace::{Cmyk, Gray, Rgb};
    let (p, c, s) = (Some(20.0), Some(10.0), Some(30.0));
    let asked = [Intent::Perceptual, Intent::RelativeColorimetric, Intent::Saturation, Intent::AbsoluteColorimetric];
    // The sRGB gray of L* 50, whose luminance is ((50 + 16) / 116)³.
    let middle = [lab::linear_to_srgb((66.0f32 / 116.0).powi(3)); 3];
    let close = |got: Option<f32>, want: Option<f32>, off: f32| match (got, want) {
        (Some(got), Some(want)) => (got - want).abs() < off,
        (got, want) => got.is_none() && want.is_none(),
    };
    // The levels of a direction's tables, and of the one that converts with each of those intents.
    for (tables, used) in [
        ([p, c, s], [p, c, s, c]),
        ([p, c, None], [p, c, p, c]),
        ([p, None, s], [p, p, s, p]),
        ([p, None, None], [p; 4]),
        ([None, c, None], [None, c, None, c]),
        ([None, None, s], [None, None, s, None]),
        ([None; 3], [None; 4]),
    ] {
        for (space, darkest) in [(Cmyk, &[0.0, 0.0, 0.0, 1.0][..]), (Rgb, &[0.0; 3]), (Gray, &[0.0])] {
            let out = IccProfile::from_profile(None, leveled(space, tables, [None; 3])).unwrap();
            let into = IccProfile::from_profile(None, leveled(space, [None; 3], tables)).unwrap();
            for (intent, level) in asked.into_iter().zip(used) {
                let shown = out.to_srgb(darkest, intent).map(|rgb| lab::srgb_to_lab(rgb).l);
                assert!(close(shown, level, 0.5), "out of {space:?} {tables:?}, {intent:?}: L* {shown:?}, not {level:?}");
                let value = into.from_srgb(middle, intent).and_then(|values| values.last().copied());
                let light = level.map(|level| (50.0 - level) / (100.0 - level));
                let expected = if space == Cmyk { light.map(|v| 1.0 - v) } else { light };
                assert!(close(value, expected, 0.005), "into {space:?} {tables:?}, {intent:?}: {value:?}, not {expected:?}");
            }
        }
    }
}

/// Black-point compensation leaves out the side on which the perceptual table stands in place of the one
/// for the intent, and the black of the other side still counts.
#[test]
fn compensation_leaves_out_a_perceptual_table_in_place_of_another() {
    let cmyk = craft_cms::ColorSpace::Cmyk;
    let tables = |level: f32, own: bool| [Some(level), own.then_some(level), own.then_some(level)];
    let srgb = IccProfile::from_bytes(None, &icc_bytes(SRGB).unwrap()).unwrap();
    let luminance = |lightness: f32| ((lightness + 16.0) / 116.0).powi(3);
    let (rel, black) = (Intent::RelativeColorimetric, [0.0, 0.0, 0.0, 1.0]);
    for (own_source, own_dest) in [(true, true), (true, false), (false, true), (false, false)] {
        let source = IccProfile::from_profile(None, leveled(cmyk, tables(20.0, own_source), tables(20.0, true))).unwrap();
        let dest = IccProfile::from_profile(None, leveled(cmyk, tables(10.0, true), tables(10.0, own_dest))).unwrap();
        // Black ink of 90% has L* 28. Compensation takes the black of the source to that of the destination.
        let (from, to) = (if own_source { luminance(20.0) } else { 0.0 }, if own_dest { luminance(10.0) } else { 0.0 });
        let compensated = (luminance(28.0) - from) * (1.0 - to) / (1.0 - from) + to;
        let expected = (100.0 - (116.0 * compensated.cbrt() - 16.0)) / 90.0;
        let (inks, skipped) = source.to_cmyk_of_with_status(&dest, &[0.0, 0.0, 0.0, 0.9], rel, true).unwrap();
        let case = format!("own table out of the source: {own_source}, into the destination: {own_dest}");
        assert!((inks[3] - expected).abs() < 0.005 && !skipped, "{case}: {inks:?}, not {expected}");

        // On screen and in Lab, only the source has a side.
        for (intent, own) in [(rel, own_source), (Intent::Saturation, own_source), (Intent::Perceptual, true)] {
            let shown = lab::srgb_to_lab(source.to_rgb_of(&srgb, &black, intent, true).unwrap()).l;
            let (lab, skipped) = source.to_d50_lab(&black, intent, true).unwrap();
            let expected = if own { 0.0 } else { 20.0 };
            assert!((shown - expected).abs() < 0.5, "{case}, {intent:?}: L* {shown} on screen, not {expected}");
            assert!((lab.l - expected).abs() < 0.5 && !skipped, "{case}, {intent:?}: L* {}, not {expected}", lab.l);
        }
    }

    let press = |out, into| {
        let mut profile = leveled(cmyk, out, into);
        profile.version = (4, 0x30);
        IccProfile::from_profile(None, profile.with_encoded_bytes()).unwrap()
    };
    let dest = press(tables(10.0, true), tables(10.0, true));
    // The ICC reference medium's black is L* 3.1373. Both source tables give black ink L* 20.
    let reference_black = 3.1373 / (24389.0 / 27.0);
    for own_source in [true, false] {
        let source = press(tables(20.0, own_source), tables(20.0, true));
        let lightness = if own_source {
            20.0
        } else {
            let compensated = luminance(20.0) * (1.0 - reference_black) + reference_black;
            116.0 * compensated.cbrt() - 16.0
        };
        let expected = (100.0 - lightness) / 90.0;
        let (inks, skipped) = source.to_cmyk_of_with_status(&dest, &black, Intent::Saturation, true).unwrap();
        assert!(
            (inks[3] - expected).abs() < 0.005 && !skipped,
            "own saturation table out of the source: {own_source}, {inks:?}, expected {expected}"
        );
    }
}

/// The colors out of a profile are enough to show the inks of an image that embeds it, and a working
/// space converts both ways. A CMYK output profile names the colorimetric tables that it lacks. Colors
/// separate with the intent asked for, or with relative colorimetric when that intent has no table.
#[test]
fn a_cmyk_profile_without_colorimetric_tables_is_used_and_names_them() {
    let (all, perceptual, saturation, none) = ([Some(20.0); 3], [Some(20.0), None, None], [None, None, Some(20.0)], [None; 3]);
    let colorimetric = [None, Some(20.0), None];
    let (asked, relative) = (Some(Intent::Saturation), Some(Intent::RelativeColorimetric));
    for (i, (a2b, b2a, [shows, separates], saturated, missing)) in [
        (perceptual, all, [true; 2], asked, &["A2B1"][..]),
        (all, all, [true; 2], asked, &[]),
        (all, perceptual, [true; 2], asked, &["B2A1"]),
        (all, colorimetric, [true; 2], relative, &[]),
        (all, [None, Some(20.0), Some(20.0)], [true; 2], asked, &[]),
        (perceptual, perceptual, [true; 2], asked, &["A2B1", "B2A1"]),
        (perceptual, none, [true, false], None, &["A2B1", "B2A1"]),
        (all, saturation, [true, false], asked, &["B2A1"]),
        (saturation, all, [false; 2], None, &["A2B1"]),
    ]
    .into_iter()
    .enumerate()
    {
        let mut profile = leveled(craft_cms::ColorSpace::Cmyk, a2b, b2a);
        let bytes = icc::encode(&profile);
        let own = IccProfile::from_bytes(None, &bytes).unwrap();
        let case = format!("{a2b:?} out, {b2a:?} into");
        assert_eq!([own.converts_to_srgb(), own.usable()], [shows, shows && separates], "{case}");
        assert_eq!(own.missing_output_tables(), missing, "{case}");
        let space = Cms::default().with_cmyk_icc(&bytes);
        let used = space.ok().map(|space| {
            let relative = space.can_separate(Intent::RelativeColorimetric);
            let perceptual = if b2a[0].is_some() { Some(Intent::Perceptual) } else { relative.then_some(Intent::RelativeColorimetric) };
            assert_eq!(space.separating_intent(Intent::Perceptual), perceptual, "{case}");
            (relative, space.separating_intent(Intent::Saturation), space.missing_cmyk_tables())
        });
        assert_eq!(used, shows.then(|| (separates, saturated, missing.to_vec())), "{case}");
        let name = format!("Leveled Press {i}");
        let registered = register_icc(&bytes, Some(name.clone())).is_ok();
        assert_eq!([registered, unregister_icc(&name)], [shows && separates; 2], "{case}");

        // An input profile needs only its perceptual table.
        profile.class = craft_cms::ProfileClass::Input;
        let input = IccProfile::from_profile(None, profile.with_encoded_bytes()).unwrap();
        assert!(input.missing_output_tables().is_empty(), "{case}");
    }
    let rgb = IccProfile::from_profile(None, leveled(craft_cms::ColorSpace::Rgb, perceptual, perceptual)).unwrap();
    assert!(rgb.usable() && rgb.missing_output_tables().is_empty());
    assert!(Cms::default().missing_cmyk_tables().is_empty(), "a built-in space");
}

/// Recoloring inks whose profile has no separation tables separates Lab and image pixels
/// with the active CMYK settings and reports their black-point compensation status.
#[test]
fn recoloring_inks_with_a_one_way_profile_separates_lab_and_pixels_in_the_working_space() {
    let one_way = leveled(craft_cms::ColorSpace::Cmyk, [Some(20.0); 3], [None; 3]);
    let bytes = icc::encode(&one_way);
    let tagged_rgb = raised_black_rgb();
    let tagged_gray = IccProfile::from_bytes(None, &icc_bytes(GRAY).unwrap()).unwrap();
    let rgb = [0.2, 0.5, 0.7];
    let lab = Lab::new(55.0, 80.0, -90.0);
    let intent = Intent::RelativeColorimetric;
    for cmyk in [GENERIC_CMYK, FOGRA51_CMYK] {
        for bpc in [true, false] {
            let settings = Arc::new(Cms::new(&ColorSettings { cmyk: cmyk.into(), intent, bpc, ..ColorSettings::default() }).unwrap());
            let recolor = settings.for_recoloring_inks(&bytes).unwrap();
            let embedded = settings.with_cmyk_icc(&bytes).unwrap();
            let lab_inks = settings.lab_to_cmyk(lab, intent);
            assert_ne!(embedded.lab_to_cmyk(lab, intent), lab_inks, "{cmyk}, BPC {bpc}");
            assert_eq!(recolor.lab_to_cmyk(lab, intent), lab_inks, "{cmyk}, BPC {bpc}");
            let rgb_inks = settings.assumed_srgb_to_cmyk_with_status(rgb, intent);
            assert_ne!(embedded.assumed_srgb_to_cmyk_with_status(rgb, intent), rgb_inks, "{cmyk}, BPC {bpc}");
            assert_eq!(recolor.assumed_srgb_to_cmyk_with_status(rgb, intent), rgb_inks, "{cmyk}, BPC {bpc}");
            for (profile, pixel) in [(&tagged_rgb, rgb.as_slice()), (&tagged_gray, &[0.35][..])] {
                let tagged_inks = settings.profile_to_cmyk_with_status(profile, pixel, intent).unwrap();
                assert_eq!(embedded.profile_to_cmyk_with_status(profile, pixel, intent), None, "{cmyk}, BPC {bpc}");
                assert_eq!(recolor.profile_to_cmyk_with_status(profile, pixel, intent), Some(tagged_inks), "{cmyk}, BPC {bpc}");
            }
        }
    }
}

/// Colors of a profile with a perceptual table alone enter another RGB profile and a press with the
/// intent asked for, so without black-point compensation they convert as those of a profile with that
/// same table for every intent.
#[test]
fn a_perceptual_table_alone_leaves_the_destination_the_intent_asked_for() {
    let source = |every: bool| {
        let mut profile = raised_black_tables(3);
        profile.white_point = [0.8, 0.85, 0.6];
        let perceptual = profile.a2b[0].clone();
        let other = perceptual.clone().filter(|_| every);
        profile.a2b = [perceptual, other.clone(), other];
        IccProfile::from_profile(None, profile.with_encoded_bytes()).unwrap()
    };
    let (alone, every) = (source(false), source(true));
    // An RGB space whose tables differ by intent, read as Lab to RGB.
    let mut tables = parse(&raised_black_rgb().bytes().unwrap());
    tables.class = craft_cms::ProfileClass::Display;
    tables.b2a = tables.a2b.clone();
    let tables = Arc::new(IccProfile::from_profile(None, tables.with_encoded_bytes()).unwrap());
    // A press whose saturation table takes half the ink of its perceptual one.
    let mut press = parse(&icc_bytes(GENERIC_CMYK).unwrap());
    press.description = "Some Press".into();
    let half = craft_cms::Curve::Table(vec![0.0, 0.5]);
    press.b2a[2].as_mut().unwrap().stages.push(craft_cms::pipeline::Stage::Curves(vec![half; 4]));
    let press = Arc::new(IccProfile::from_profile(None, press).unwrap());
    let color = [0.24, 0.71, 0.43];
    // The color in that RGB space, alone and in a run of pixels, and in the inks of a built-in press, of
    // a loaded one and of a device.
    let converted = |source: &IccProfile, intent: Intent| -> [Vec<f32>; 5] {
        let with = |cmyk: &str| Cms::new(&ColorSettings { cmyk: cmyk.into(), intent, bpc: false, ..ColorSettings::default() }).unwrap();
        let (builtin, device) = (with(GENERIC_CMYK), with(DEVICE_CMYK));
        let loaded = builtin.with_cmyk_profile(Arc::clone(&press)).unwrap();
        let rgb = Cms { rgb: RgbSpace::Icc(Arc::clone(&tables)), ..builtin.clone() };
        let mut pixel = vec![0.0; 3];
        rgb.tagged_to_rgb_pixels(source, &color, &mut pixel).unwrap();
        let [builtin, loaded, device] = [builtin, loaded, device].map(|cms| cms.profile_to_cmyk(source, &color, intent).unwrap().to_vec());
        [rgb.tagged_to_rgb(source, &color).unwrap().to_vec(), pixel, builtin, loaded, device]
    };
    let apart = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
    for intent in [Intent::RelativeColorimetric, Intent::Saturation, Intent::AbsoluteColorimetric] {
        for (i, (got, want)) in converted(&alone, intent).iter().zip(&converted(&every, intent)).enumerate() {
            assert_eq!([got.len(), want.len()], [if i < 2 { 3 } else { 4 }; 2], "destination {i}: RGB, then inks");
            assert!(apart(got, want) < 0.005, "{intent:?}, destination {i}: {got:?}, not {want:?}");
        }
    }
    let [perceptual, saturation] = [Intent::Perceptual, Intent::Saturation].map(|intent| converted(&alone, intent));
    for (i, (a, b)) in perceptual.iter().zip(&saturation).enumerate().take(4) {
        assert!(apart(a, b) > 0.005, "destination {i} shows the intents differently");
    }
    let matrix = icc::builtin_rgb(SRGB).unwrap();
    for dest in [&matrix, tables.as_ref()] {
        let [relative, absolute] =
            [Intent::RelativeColorimetric, Intent::AbsoluteColorimetric].map(|intent| alone.to_rgb_of(dest, &color, intent, false).unwrap());
        assert!(apart(&relative, &absolute) > 0.005, "the source media white changes {relative:?} to {absolute:?}");
    }
}

#[test]
fn a_forward_only_rgb_profile_is_a_source_of_tagged_colors() {
    let source = raised_black_rgb();
    assert!(!source.usable());
    let dest = Cms::new(&ColorSettings { rgb: PROPHOTO_RGB.into(), ..ColorSettings::default() }).unwrap();
    assert!(dest.tagged_to_rgb(&source, &[0.6, 0.3, 0.2]).is_some());
}

/// Black-point compensation takes the black of an RGB profile to the black of the document's, for one
/// color and for a run of pixels. Without it, and with the absolute intent, that black stays a gray.
#[test]
fn a_raised_rgb_black_is_compensated_when_asked() {
    let source = raised_black_rgb();
    // Black and white, as a run converts them, and black as one color does.
    let converted = |intent, bpc| {
        let dest = Cms::new(&ColorSettings { rgb: DISPLAY_P3.into(), intent, bpc, ..ColorSettings::default() }).unwrap();
        let mut run = [0.0; 6];
        dest.tagged_to_rgb_pixels(&source, &[0.0, 0.0, 0.0, 1.0, 1.0, 1.0], &mut run).unwrap();
        let [r, g, b, white @ ..] = run;
        ([r, g, b], white, dest.tagged_to_rgb(&source, &[0.0; 3]).unwrap())
    };
    for intent in [Intent::Perceptual, Intent::RelativeColorimetric, Intent::Saturation] {
        for bpc in [true, false] {
            let (black, white, one) = converted(intent, bpc);
            let as_asked = |v| if bpc { v < 0.02 } else { v > 0.3 };
            for [r, g, b] in [black, one] {
                assert!(as_asked(r) && as_asked(g) && as_asked(b), "{intent:?}, {bpc}: {r} {g} {b}");
            }
            let [r, g, b] = white;
            assert!(r > 0.98 && g > 0.98 && b > 0.98, "{intent:?}, {bpc}: {white:?}");
        }
    }
    let absolute = Intent::AbsoluteColorimetric;
    assert_eq!(converted(absolute, true), converted(absolute, false));
}

#[test]
fn a_run_of_tagged_pixels_converts_as_each_color_does() {
    let source = IccProfile::from_bytes(None, &icc_bytes(WIDE_GAMUT_RGB).unwrap()).unwrap();
    let colors = [[0.6, 0.3, 0.2], [0.0, 1.0, 0.0], [1.0, 1.0, 1.0], [0.0, 0.0, 0.0], [0.12, 0.4, 0.9]];
    for name in [SRGB, DISPLAY_P3] {
        let dest = Cms::new(&ColorSettings { rgb: name.into(), ..ColorSettings::default() }).unwrap();
        let mut out = [0.0; 15];
        dest.tagged_to_rgb_pixels(&source, colors.as_flattened(), &mut out).unwrap();
        for (color, got) in colors.iter().zip(out.as_chunks::<3>().0) {
            let want = dest.tagged_to_rgb(&source, color).unwrap();
            for (a, b) in want.iter().zip(got) {
                assert!((a - b).abs() < 0.002, "{name} {color:?}: {got:?}, not {want:?}");
            }
        }
        assert!(dest.tagged_to_rgb_pixels(&source, &[0.5; 4], &mut [0.0; 3]).is_none(), "part of a pixel");
        assert!(dest.tagged_to_rgb_pixels(&source, &[0.5; 6], &mut [0.0; 3]).is_none(), "no room for the second pixel");
        assert_eq!(dest.rgb_icc_bytes().unwrap(), icc_bytes(name).unwrap());
    }
}

#[test]
fn untagged_srgb_converts_with_the_destination_intent_as_tagged_srgb_does() {
    // Tables that differ by intent, read as Lab to RGB.
    let mut profile = parse(&raised_black_rgb().bytes().unwrap());
    profile.class = craft_cms::ProfileClass::Display;
    profile.b2a = profile.a2b.clone();
    let profile = profile.with_encoded_bytes();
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
    profile.b2a = Default::default();
    let profile = profile.with_encoded_bytes();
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
    // Another creator signature: the same description and tables in a different file, as another
    // version of the app writes it.
    let mut edited = builtin.to_vec();
    edited[80] ^= 1;
    // Another press's tables under this one's name.
    let mut renamed = parse(&icc_bytes(FOGRA51_CMYK).unwrap());
    renamed.description = GENERIC_CMYK.into();
    let renamed = icc::encode(&renamed.with_encoded_bytes());
    let read = |bytes: &[u8]| IccProfile::from_bytes(None, bytes).unwrap();
    let cases = [
        ("the press's own file", read(&builtin), 1, true),
        ("another file of the same tables", read(&edited), 1, true),
        ("a profile made in memory", IccProfile::from_profile(None, parse(&edited)).unwrap(), 1, true),
        ("other tables of the same name", read(&renamed), 1, false),
        ("another press", read(&icc_bytes(DEVICE_CMYK).unwrap()), 0, false),
    ];
    for (case, profile, comparisons, keeps) in cases {
        let profile = Arc::new(profile);
        icc::PRESS_COMPARISONS.set(0);
        for inks in [[0.4, 0.3, 0.2, 0.8], [0.1, 0.6, 0.8, 0.0], [0.5, 0.1, 0.3, 0.1]] {
            let [c, m, y, k] = if keeps {
                inks
            } else {
                let (lab, bpc_skipped) = profile.to_d50_lab(&inks, intent, bpc).unwrap();
                press.from_lab(lab, intent, bpc && !bpc_skipped)
            };
            assert_eq!(dest.tagged_cmyk(&profile, inks), Some(Color::cmyk(c, m, y, k)), "{case}: {inks:?}");
        }
        assert_eq!(icc::PRESS_COMPARISONS.get(), comparisons, "{case}");
    }
}

/// Inks of a press without a table for the intent enter a loaded press, a built-in one and a device
/// with the colors of its perceptual table, as those of a press with that same table for every intent
/// do. Without a perceptual table they don't convert. Absolute colorimetric keeps the color of the paper.
#[test]
fn inks_whose_profile_lacks_the_intent_convert_with_its_perceptual_table() {
    let paper = [0.8, 0.85, 0.6];
    let source = |tables| {
        let mut profile = leveled(craft_cms::ColorSpace::Cmyk, tables, [None; 3]);
        profile.white_point = paper;
        Arc::new(IccProfile::from_profile(None, profile.with_encoded_bytes()).unwrap())
    };
    let level = Some(35.0);
    let (alone, every, colorimetric) = (source([level, None, None]), source([level; 3]), source([None, level, None]));
    let loaded = icc_bytes(GENERIC_CMYK).unwrap();
    let black = [0.0, 0.0, 0.0, 1.0];
    let (rel, abs) = (Intent::RelativeColorimetric, Intent::AbsoluteColorimetric);
    for intent in [Intent::Perceptual, rel, Intent::Saturation, abs] {
        let with = |cmyk: &str| Cms::new(&ColorSettings { cmyk: cmyk.into(), intent, bpc: false, ..ColorSettings::default() }).unwrap();
        let press = with(GENERIC_CMYK);
        for (name, dest) in [("loaded", press.with_cmyk_icc(&loaded).unwrap()), ("built-in", press), ("device", with(DEVICE_CMYK))] {
            let inks = dest.tagged_cmyk(&alone, black);
            assert!(inks.is_some(), "{intent:?} into the {name} press");
            assert_eq!(inks, dest.tagged_cmyk(&every, black), "{intent:?} into the {name} press");
            assert_eq!(dest.tagged_cmyk(&colorimetric, black).is_some(), [rel, abs].contains(&intent), "{intent:?} into the {name} press");
            if intent == rel && name != "device" {
                let printed = dest.lab(&inks.unwrap()).l;
                assert!((printed - 35.0).abs() < 1.5, "the {name} press prints black ink of L* 35 at L* {printed}");
            }
        }
        // The L* of the paper's luminance, 0.85.
        let (shown, expected) = (lab::srgb_to_lab(alone.to_srgb(&[0.0; 4], intent).unwrap()).l, if intent == abs { 93.88 } else { 100.0 });
        assert!((shown - expected).abs() < 0.5, "{intent:?}: paper of L* {shown}, not {expected}");
    }
}

#[test]
fn destination_perceptual_table_fallback_keeps_absolute_white_handling() {
    let paper = [0.8, 0.85, 0.6];
    let destination = |tables| {
        let mut profile = leveled(craft_cms::ColorSpace::Cmyk, [None; 3], tables);
        profile.white_point = paper;
        IccProfile::from_profile(None, profile.with_encoded_bytes()).unwrap()
    };
    let level = Some(20.0);
    let (alone, every) = (destination([level, None, None]), destination([level; 3]));
    let gray = [lab::linear_to_srgb((66.0f32 / 116.0).powi(3)); 3];
    let absolute_lightness = (66.0 / paper[1].cbrt() - 16.0) as f32;
    for (intent, lightness) in [(Intent::RelativeColorimetric, 50.0), (Intent::AbsoluteColorimetric, absolute_lightness)] {
        let inks = alone.from_srgb(gray, intent).unwrap();
        assert_eq!(inks, every.from_srgb(gray, intent).unwrap(), "{intent:?}");
        let expected = 1.0 - (lightness - 20.0) / 80.0;
        assert!((inks[3] - expected).abs() < 0.005, "{intent:?}: black ink {}, expected {expected}", inks[3]);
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

/// The destination's black is read back colorimetrically, so a profile without a table that reads
/// saturation inks back converts as the complete one does.
#[test]
fn missing_cmyk_saturation_readback_preserves_wide_gamut_conversion() {
    let source_bytes = icc_bytes(FOGRA51_CMYK).unwrap();
    let mut profile = parse(&icc_bytes(GENERIC_CMYK).unwrap());
    profile.a2b[2] = None;
    let profile = profile.with_encoded_bytes();
    let dest_bytes = icc::encode(&profile);
    let loaded = |bytes, bpc| Cms::new(&ColorSettings { bpc, ..ColorSettings::default() }).unwrap().with_cmyk_icc(bytes).unwrap();
    let source = loaded(&source_bytes, true);
    let dest = loaded(&dest_bytes, true);
    let uncompensated = loaded(&source_bytes, false);
    let intent = Intent::Saturation;
    let color = Color::cmyk(1.0, 0.0, 0.0, 0.0);
    let inks = [1.0, 0.0, 0.0, 0.0];
    let direct = uncompensated.convert_into(&dest, &color, intent);
    let complete = Cms::default().with_cmyk_icc(&icc_bytes(GENERIC_CMYK).unwrap()).unwrap();
    let compensated = source.convert_into(&complete, &color, intent);
    let [c, m, y, k] = dest.lab_to_cmyk(source.cmyk_display_lab(inks), intent);
    assert_ne!(compensated, Color::cmyk(c, m, y, k), "the fixture distinguishes the display fallback");
    assert_eq!(source.convert_into_with_status(&dest, &color, intent), (compensated, false));
    assert_eq!(uncompensated.convert_into_with_status(&dest, &color, intent), (direct, false));
    for intent in [Intent::RelativeColorimetric, Intent::AbsoluteColorimetric] {
        assert!(!source.convert_into_with_status(&dest, &color, intent).1);
    }
}

#[test]
fn cmyk_conversion_keeps_the_direct_result_when_source_black_cannot_be_measured() {
    let bytes = icc_bytes(GENERIC_CMYK).unwrap();
    let mut forward_only = parse(&bytes);
    forward_only.b2a = Default::default();
    let forward_only = forward_only.with_encoded_bytes();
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
    let colorimetric = profile.b2a[1].clone();
    profile.b2a = [colorimetric.clone(), colorimetric.clone(), colorimetric];
    let profile = profile.with_encoded_bytes();
    let bytes = icc::encode(&profile);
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

/// With Perceptual and Saturation, black becomes the inks for the black that the profile's table is
/// made for, which is not the darkest ink it prints: the reference medium's in a version 4 profile,
/// and in an earlier one where the shadows start.
#[test]
fn compressing_intents_map_black_to_the_black_of_the_table() {
    let mut profile = parse(&icc_bytes(GENERIC_CMYK).unwrap());
    profile.description = "Some Press".into();
    let mapped = profile.b2a.clone();
    let colorimetric = std::array::from_fn(|_| profile.b2a[1].clone());
    // The luminance of black: LittleCMS 2.20 finds the same in files with these tables. The mapped
    // tables compress the shadows from L* 0 on, the colorimetric one clips them at L* 12.45.
    for (version, tables, black) in [((4, 0x30), &mapped, 0.003_473_1f32), ((2, 0x40), &mapped, 0.0), ((2, 0x40), &colorimetric, 0.014_752_4)] {
        (profile.version, profile.b2a) = (version, tables.clone());
        let press = IccProfile::from_profile(None, profile.clone().with_encoded_bytes()).unwrap();
        for intent in [Intent::Perceptual, Intent::Saturation] {
            let inks = press.from_srgb_with_bpc([0.0; 3], intent, true).unwrap();
            let expected = press.from_srgb([lab::linear_to_srgb(black); 3], intent).unwrap();
            assert_eq!((inks.len(), expected.len()), (4, 4));
            assert!(inks.iter().zip(&expected).all(|(a, b)| (a - b).abs() < 0.002), "{version:?} {intent:?}: {inks:?}, not {expected:?}");
        }
    }
}

/// The tables of version 4 presses share one black, so compensation leaves inks converted between
/// two of them with Perceptual or Saturation as they are, and dark ones don't clip.
#[test]
fn compressing_intents_keep_the_black_between_version_4_presses() {
    let press = |name| IccProfile::from_bytes(None, &icc_bytes(name).unwrap()).unwrap();
    let (source, dest) = (press(FOGRA51_CMYK), press(GENERIC_CMYK));
    let black = source.from_srgb([0.0; 3], Intent::RelativeColorimetric).unwrap();
    for intent in [Intent::Perceptual, Intent::Saturation] {
        let convert = |bpc| source.to_cmyk_of(&dest, &black, intent, bpc).unwrap();
        let (on, off) = (convert(true), convert(false));
        assert_eq!((on.len(), off.len()), (4, 4));
        assert!(on.iter().zip(&off).all(|(a, b)| (a - b).abs() < 0.002), "{intent:?}: with {on:?}, without {off:?}");
    }
}

/// A table that prints every gray alike has no black to measure: colors separate without
/// compensation, and the status says so.
#[test]
fn a_table_that_prints_every_gray_alike_has_no_black() {
    let srgb = IccProfile::from_bytes(None, &icc_bytes(SRGB).unwrap()).unwrap();
    for (table, intent) in [(0, Intent::Perceptual), (1, Intent::RelativeColorimetric)] {
        let mut profile = parse(&icc_bytes(GENERIC_CMYK).unwrap());
        (profile.version, profile.description) = ((2, 0x40), "Flat".into());
        let full = craft_cms::Curve::Table(vec![1.0; 2]);
        profile.b2a[table].as_mut().unwrap().stages.push(craft_cms::pipeline::Stage::Curves(vec![full; 4]));
        let press = IccProfile::from_profile(None, profile).unwrap();
        let separate = |intent, bpc| srgb.to_cmyk_of_with_status(&press, &[0.2, 0.5, 0.7], intent, bpc).unwrap();
        assert_eq!(separate(intent, true), (separate(intent, false).0, true), "{intent:?}");
        assert!(!separate(Intent::Saturation, true).1, "the saturation table is as it was");
    }
}

/// With Relative Colorimetric, black becomes the black of the perceptual table, which the press is
/// meant to print, and not the darker one that the colorimetric table goes on to. Those inks show as
/// black again.
#[test]
fn relative_colorimetric_maps_black_to_the_black_of_the_perceptual_table() {
    let rel = Intent::RelativeColorimetric;
    let srgb = IccProfile::from_bytes(None, &icc_bytes(SRGB).unwrap()).unwrap();
    let mut profile = parse(&icc_bytes(GENERIC_CMYK).unwrap());
    profile.description = "Some Press".into();
    // The L* of black that LittleCMS 2.20 finds in files with these tables. The colorimetric table's
    // is 12.69.
    for (version, black) in [((4, 0x30), 16.788f32), ((2, 0x40), 15.283)] {
        profile.version = version;
        let press = IccProfile::from_profile(None, profile.clone().with_encoded_bytes()).unwrap();
        let [_, luminance, _] = lab::lab_to_xyz(lab::Lab::new(black, 0.0, 0.0));
        let expected = press.from_srgb([lab::linear_to_srgb(luminance); 3], rel).unwrap();
        for inks in [press.from_srgb_with_bpc([0.0; 3], rel, true).unwrap(), srgb.to_cmyk_of(&press, &[0.0; 3], rel, true).unwrap().to_vec()] {
            assert_eq!((inks.len(), expected.len()), (4, 4));
            assert!(inks.iter().zip(&expected).all(|(a, b)| (a - b).abs() < 0.002), "{version:?}: {inks:?}, not {expected:?}");
        }
        for intent in [rel, Intent::Perceptual, Intent::Saturation] {
            let shown = |bpc| lab::srgb_to_lab(press.to_rgb_of(&srgb, &expected, intent, bpc).unwrap()).l;
            assert!(shown(true) < 1.0 && shown(false) > 10.0, "{version:?}, {intent:?}: with {}, without {}", shown(true), shown(false));
        }
        let (lab, skipped) = press.to_d50_lab(&expected, rel, true).unwrap();
        assert!(lab.l < 1.0 && !skipped, "{version:?}: {lab:?}");
        // Darker inks are no darker than black.
        let (lab, _) = press.to_d50_lab(&press.from_srgb([0.0; 3], rel).unwrap(), rel, true).unwrap();
        assert!(lab.l.abs() < 0.01, "{version:?}: {lab:?}");
    }
}

/// The file of a built-in press has the black of that press, though its version 4 tables start at
/// zero and not at the reference medium's black. So has a file whose inks show as somewhat different
/// colors, which is not recognized as that press.
#[test]
fn the_file_of_a_builtin_press_keeps_its_black() {
    let rel = Intent::RelativeColorimetric;
    let current = parse(&icc_bytes(GENERIC_CMYK).unwrap());
    let mut similar = current.clone();
    let slightly = craft_cms::Curve::Gamma(1.001);
    similar.a2b[2].as_mut().unwrap().stages.push(craft_cms::pipeline::Stage::Curves(vec![slightly; 3]));
    for (file, profile, same) in [("current", current, true), ("similar", similar, false)] {
        let press = IccProfile::from_profile(None, profile).unwrap();
        assert_eq!(press.builtin_cmyk().is_some(), same, "{file}");
        let printed = |inks: &[f32]| lab::srgb_to_lab(press.to_srgb(inks, rel).unwrap()).l;
        let builtin = printed(&Cms::default().srgb_to_cmyk([0.0; 3], rel));
        let own = printed(&press.from_srgb_with_bpc([0.0; 3], rel, true).unwrap());
        assert!((own - builtin).abs() < 0.8, "{file}: L* {own}, built-in L* {builtin}");
    }
}

/// A colorimetric table that lightens or darkens the midtones starts where a curve fitted to its
/// shadows does, not at the black of the perceptual table.
#[test]
fn a_colorimetric_table_with_bent_midtones_has_its_own_black() {
    let rel = Intent::RelativeColorimetric;
    // The L* of black that LittleCMS 2.20 finds with L* raised to these powers before the table.
    for (gamma, black) in [(0.8, 6.793f32), (1.3, 20.575)] {
        let mut profile = parse(&icc_bytes(GENERIC_CMYK).unwrap());
        profile.description = "Bent".into();
        let [l, a, b] = [gamma, 1.0, 1.0].map(craft_cms::Curve::Gamma);
        profile.b2a[1].as_mut().unwrap().stages.insert(0, craft_cms::pipeline::Stage::Curves(vec![l, a, b]));
        let press = IccProfile::from_profile(None, profile).unwrap();
        let [_, luminance, _] = lab::lab_to_xyz(lab::Lab::new(black, 0.0, 0.0));
        let expected = press.from_srgb([lab::linear_to_srgb(luminance); 3], rel).unwrap();
        let inks = press.from_srgb_with_bpc([0.0; 3], rel, true).unwrap();
        assert_eq!((inks.len(), expected.len()), (4, 4));
        assert!(inks.iter().zip(&expected).all(|(a, b)| (a - b).abs() < 0.003), "{gamma}: {inks:?}, not {expected:?}");
    }
}

/// Inks converted between two spaces with one profile stay as they are, though the profile's
/// colorimetric table starts at another black than the one its inks are read with. The two contexts
/// hold the profile as documents do that name it differently.
#[test]
fn inks_stay_as_they_are_between_spaces_with_one_profile() {
    for gamma in [0.8, 1.3] {
        let mut profile = parse(&icc_bytes(GENERIC_CMYK).unwrap());
        profile.description = "Bent".into();
        // Bent in the table's own input curves: a file has no room for curves before them.
        let table = profile.b2a[1].as_mut().unwrap();
        let Some(craft_cms::pipeline::Stage::Curves(curves)) = table.stages.first_mut() else { panic!("{:?}", table.kind) };
        let lightness = curves[0].clone();
        curves[0] = craft_cms::Curve::Table((0..4096).map(|i| lightness.eval((i as f32 / 4095.0).powf(gamma))).collect());
        let bytes = IccProfile::from_profile(None, profile.with_encoded_bytes()).unwrap().bytes().unwrap();
        let loaded = || Cms::new(&ColorSettings { bpc: true, ..ColorSettings::default() }).unwrap().with_cmyk_icc(&bytes).unwrap();
        let (source, dest) = (loaded(), loaded());
        for color in [Color::cmyk(0.0, 0.0, 0.0, 1.0), Color::cmyk(0.6, 0.5, 0.5, 0.9), Color::cmyk(0.2, 0.4, 0.6, 0.1)] {
            for intent in [Intent::Perceptual, Intent::RelativeColorimetric, Intent::Saturation, Intent::AbsoluteColorimetric] {
                assert_eq!(source.convert_into_with_status(&dest, &color, intent), (color, false), "{gamma}, {intent:?}");
            }
        }
    }
}

/// A colorimetric table with hardly any grays between black and white has no shadows to fit a curve
/// to, and one that gives some gray no number has no ramp. Both keep the black of the perceptual table.
#[test]
fn a_colorimetric_table_without_a_ramp_keeps_compensation() {
    let srgb = IccProfile::from_bytes(None, &icc_bytes(SRGB).unwrap()).unwrap();
    let plain = || craft_cms::Curve::Gamma(1.0);
    let step = craft_cms::Curve::Table((0..4096).map(|i| if i < 2048 { 0.0 } else { 1.0 }).collect());
    // No number for black ink from 20 to 30%, which grays lighter than black take.
    let gap = craft_cms::Curve::Table((0..=100).map(|i| if (20..30).contains(&i) { f32::NAN } else { i as f32 / 100.0 }).collect());
    let mut posterized = parse(&icc_bytes(GENERIC_CMYK).unwrap());
    let mut malformed = posterized.clone();
    let table = posterized.b2a[1].as_mut().unwrap();
    table.stages.insert(0, craft_cms::pipeline::Stage::Curves(vec![step, plain(), plain()]));
    let table = malformed.b2a[1].as_mut().unwrap();
    table.stages.push(craft_cms::pipeline::Stage::Curves(vec![plain(), plain(), plain(), gap]));
    for (name, mut profile) in [("posterized", posterized), ("malformed", malformed)] {
        profile.description = name.into();
        let press = IccProfile::from_profile(None, profile).unwrap();
        assert!(!srgb.to_cmyk_of_with_status(&press, &[0.0; 3], Intent::RelativeColorimetric, true).unwrap().1, "{name}");
    }
}

/// Relative Colorimetric takes black from the colorimetric table when the perceptual one gives no
/// number for it, or no ink.
#[test]
fn a_malformed_perceptual_table_leaves_the_colorimetric_black() {
    let rel = Intent::RelativeColorimetric;
    let srgb = IccProfile::from_bytes(None, &icc_bytes(SRGB).unwrap()).unwrap();
    for ink in [f32::NAN, 0.0] {
        let mut profile = parse(&icc_bytes(GENERIC_CMYK).unwrap());
        profile.description = "Malformed".into();
        let all = craft_cms::Curve::Table(vec![ink; 2]);
        profile.b2a[0].as_mut().unwrap().stages.push(craft_cms::pipeline::Stage::Curves(vec![all; 4]));
        let press = IccProfile::from_profile(None, profile).unwrap();
        let (inks, skipped) = srgb.to_cmyk_of_with_status(&press, &[0.0; 3], rel, true).unwrap();
        assert!(!skipped, "{ink}");
        let printed = |inks: &[f32]| lab::srgb_to_lab(press.to_srgb(inks, rel).unwrap()).l;
        let darkest = printed(&press.from_srgb([0.0; 3], rel).unwrap());
        assert!((printed(&inks) - darkest).abs() < 0.8, "{ink}: L* {}, darkest L* {darkest}", printed(&inks));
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

/// Every dark gray separates to inks of its own. A lookup that quantizes its position on a
/// linear-light axis gives neighbouring shadows the same inks, so a photo's darks print as bands.
#[test]
fn dark_grays_separate_to_distinct_inks() {
    let bytes = craft_cms::Builtin::CoatedFogra39.profile().to_bytes();
    let press = IccProfile::from_bytes(None, &bytes).unwrap();
    let inks: std::collections::HashSet<[u8; 4]> = (0..=48u8)
        .map(|level| {
            let out = press.from_srgb_with_bpc([f32::from(level) / 255.0; 3], Intent::RelativeColorimetric, true).unwrap();
            [0, 1, 2, 3].map(|i| (out[i] * 255.0).round() as u8)
        })
        .collect();
    assert_eq!(inks.len(), 49, "sRGB grays 0 to 48 share inks");
}

/// Inks carried with a built-in press's profile stay as they are when another version of the app
/// wrote the file: the same tables, with curves around them that change nothing, or tables that
/// separate colors into other inks. K alone must not become four inks.
#[test]
fn inks_of_a_builtin_press_written_by_another_version_are_kept() {
    let black = [0.0, 0.0, 0.0, 1.0];
    let kept = Some(Color::cmyk(0.0, 0.0, 0.0, 1.0));
    for name in BUILTIN_CMYK {
        let current = icc_bytes(name).unwrap();
        let mut written = current.to_vec();
        // The creator signature, in the header.
        written[80] ^= 1;
        let mut written = parse(&written);
        for lut in written.a2b.iter_mut().chain(&mut written.b2a).flatten() {
            let line = craft_cms::Curve::Gamma(1.0);
            lut.stages.insert(0, craft_cms::pipeline::Stage::Curves(vec![line; lut.inputs]));
        }
        for lut in written.b2a.iter_mut().flatten() {
            let bend = craft_cms::Curve::Gamma(1.1);
            lut.stages.push(craft_cms::pipeline::Stage::Curves(vec![bend; 4]));
        }
        let written = Arc::new(IccProfile::from_profile(None, written).unwrap());
        let dest = Cms::new(&ColorSettings { cmyk: name.into(), ..ColorSettings::default() }).unwrap();
        assert_eq!(dest.tagged_cmyk(&written, black), kept, "{name}");
        let current = Arc::new(IccProfile::from_bytes(None, &current).unwrap());
        assert_ne!(written.identity(), current.identity());
        let same = Cms { cmyk: CmykSpace::Icc(written), ..Cms::default() };
        assert_eq!(same.tagged_cmyk(&current, black), kept, "into {name}");
    }
}

/// A profile is a built-in press only with that press's own tables, read the same way.
#[test]
fn a_builtin_press_is_known_by_its_tables_and_connection_space() {
    let generic = icc_bytes(GENERIC_CMYK).unwrap();
    let mut other_creator = generic.to_vec();
    other_creator[80] ^= 1;
    assert!(same_cmyk_profile(&generic, &other_creator));
    assert!(same_cmyk_profile(&other_creator, &generic));

    let mut other_space = generic.to_vec();
    other_space[20..24].copy_from_slice(b"XYZ ");
    let mut renamed = parse(&icc_bytes(FOGRA51_CMYK).unwrap());
    renamed.description = GENERIC_CMYK.into();
    let renamed = icc::encode(&renamed.with_encoded_bytes());
    for other in [&other_space, &renamed, &icc_bytes(FOGRA51_CMYK).unwrap().to_vec(), &Vec::new()] {
        assert!(!same_cmyk_profile(&generic, other));
        assert!(!same_cmyk_profile(other, &generic));
    }
}

/// `icc` with tags `sigs`, which all point at `data`, added.
fn with_tags(icc: &[u8], sigs: &[&[u8; 4]], data: &[u8]) -> Vec<u8> {
    let n = u32::from_be_bytes(icc[128..132].try_into().unwrap());
    let table = 132 + n as usize * 12;
    let added = sigs.len() as u32 * 12;
    let mut out = icc[..128].to_vec();
    out.extend((n + sigs.len() as u32).to_be_bytes());
    for entry in icc[132..table].as_chunks::<12>().0 {
        let offset = u32::from_be_bytes(entry[4..8].try_into().unwrap()) + added;
        out.extend([&entry[..4], &offset.to_be_bytes(), &entry[8..]].concat());
    }
    for sig in sigs {
        out.extend([sig.as_slice(), &(icc.len() as u32 + added).to_be_bytes(), &(data.len() as u32).to_be_bytes()].concat());
    }
    out.extend([&icc[table..], data].concat());
    let len = out.len() as u32;
    out[..4].copy_from_slice(&len.to_be_bytes());
    out
}

fn with_tag(icc: &[u8], sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
    with_tags(icc, &[sig], data)
}

/// A `cicp` tag names the transfer curve of a display profile, over the curves the file carries.
#[test]
fn a_cicp_tag_names_the_tone_curve() {
    let srgb = icc_bytes(SRGB).unwrap();
    let near = |[r, g, b]: [f32; 3], v: f32| [r, g, b].map(|x| (x - v).abs() < 1e-3) == [true; 3];
    let gray = |icc: &[u8]| IccProfile::from_bytes(None, icc).unwrap().to_srgb(&[0.5; 3], Intent::RelativeColorimetric).unwrap();
    let tagged = |transfer: u8| with_tag(&srgb, b"cicp", &[b"cicp\0\0\0\0".as_slice(), &[1, transfer, 0, 1]].concat());
    // Linear light 0.5 is 0.7354 in sRGB.
    assert!(near(gray(&tagged(8)), 0.7354), "{:?}", gray(&tagged(8)));
    assert!(near(gray(&tagged(13)), 0.5));
    // PQ and HLG light goes past white: the file's own curves count.
    for hdr in [16, 18] {
        assert_eq!(gray(&tagged(hdr)), gray(&srgb));
    }
    // So they do when the tag is cut short, or past the end the file declares.
    assert_eq!(gray(&with_tag(&srgb, b"cicp", b"cicp\0\0\0\0\x01\x08")), gray(&srgb));
    let mut past = tagged(8);
    let len = past.len() as u32 - 12;
    past[..4].copy_from_slice(&len.to_be_bytes());
    assert_eq!(gray(&past), gray(&srgb));
    // The file itself is kept as it was.
    let linear = tagged(8);
    assert_eq!(IccProfile::from_bytes(None, &linear).unwrap().bytes().unwrap(), linear);
    // The tag has no meaning in an output profile.
    let mut output = linear.clone();
    output[12..16].copy_from_slice(b"prtr");
    assert_eq!(gray(&output), gray(&srgb));
}

/// White stays white under absolute colorimetry for a display profile that names D65 as its media
/// white, as earlier versions wrote them.
#[test]
fn a_display_profile_naming_d65_keeps_white_in_absolute_colorimetric() {
    for name in [SRGB, DISPLAY_P3] {
        let mut p = parse(&icc_bytes(name).unwrap());
        p.white_point = [0.9505, 1.0, 1.0891];
        let bytes = icc::encode(&p.with_encoded_bytes());
        assert_eq!(parse(&bytes).version.0, 4);
        let white = IccProfile::from_bytes(None, &bytes).unwrap().to_srgb(&[1.0; 3], Intent::AbsoluteColorimetric).unwrap();
        assert_eq!(white.map(|v| (v - 1.0).abs() < 1e-3), [true; 3], "{name}: {white:?}");
    }
}

#[test]
fn a_header_the_engine_cannot_convert_with_is_refused() {
    let srgb = icc_bytes(SRGB).unwrap();
    let with = |at: usize, value: &[u8]| {
        let mut icc = srgb.to_vec();
        icc[at..at + value.len()].copy_from_slice(value);
        IccProfile::from_bytes(None, &icc)
    };
    assert!(with(8, &[2]).is_ok());
    for (at, value) in [(8, [5].as_slice()), (8, &[0]), (12, b"junk"), (20, b"junk")] {
        assert!(matches!(with(at, value), Err(CmsError::BadProfile(_))), "{value:?} at {at}");
    }
}

/// A profile file longer than its header says is cut to that size, and one shorter gets its own size
/// in the header. A padded file is the profile it pads, with its bytes kept.
#[test]
fn a_profile_is_read_at_the_size_its_header_gives() {
    let icc = icc_bytes(DISPLAY_P3).unwrap().to_vec();
    let padded = [&icc[..], &[0; 3]].concat();
    let with_size = |size: usize| [&u32::try_from(size).unwrap().to_be_bytes()[..], &icc[4..]].concat();
    for (what, file) in [("right", icc.clone()), ("padded", padded.clone()), ("larger", with_size(icc.len() + 3)), ("too small", with_size(0))] {
        assert!(icc::sized(&file)[..] == icc, "{what}");
    }
    let [read, whole] = [&padded, &icc].map(|file| IccProfile::from_bytes(None, file).unwrap());
    assert_eq!(read.identity(), whole.identity());
    assert!(read.bytes().unwrap() == padded);
}

/// Neither a large file nor a small one whose tags share a large table may take much memory.
#[test]
fn oversized_profiles_are_refused() {
    let mut padded = icc_bytes(SRGB).unwrap().to_vec();
    padded.resize((10 << 20) - 1, 0);
    assert!(IccProfile::from_bytes(None, &padded).is_ok());
    padded.push(0);
    assert!(matches!(IccProfile::from_bytes(None, &padded), Err(CmsError::BadProfile(_))));

    // An 8-bit table that the tags of all three intents share: of 33⁴ colors (3.6 million values),
    // and of 40⁴ (7.7 million).
    let read = |grid: usize| {
        let mut lut = [b"mft1\0\0\0\0".as_slice(), &[4, 3, grid as u8, 0]].concat();
        for v in [1i32, 0, 0, 0, 1, 0, 0, 0, 1] {
            lut.extend((v << 16).to_be_bytes());
        }
        let ramp: Vec<u8> = (0..=255).collect();
        lut.extend(ramp.repeat(4));
        lut.resize(lut.len() + grid.pow(4) * 3, 128);
        lut.extend(ramp.repeat(3));
        let mut icc = icc_bytes(SRGB).unwrap().to_vec();
        icc[12..24].copy_from_slice(b"prtrCMYKLab ");
        let icc = with_tags(&icc, &[b"A2B0", b"A2B1", b"A2B2"], &lut);
        assert!(icc.len() < 10 << 20);
        IccProfile::from_bytes(None, &icc)
    };
    read(33).unwrap();
    let error = read(40).unwrap_err();
    assert!(error.to_string().contains("tables are too large"), "{error}");
}

/// The name of a v2 profile whose ASCII description is empty is its Unicode one.
#[test]
fn a_unicode_only_description_names_the_profile() {
    let mut icc = icc_bytes(SRGB).unwrap().to_vec();
    let tags = u32::from_be_bytes(icc[128..132].try_into().unwrap()) as usize;
    let entry = (0..tags).map(|i| 132 + i * 12).find(|at| icc[*at..].starts_with(b"desc")).unwrap();
    icc[entry..entry + 4].copy_from_slice(b"zzzz");
    let name: Vec<u8> = "Druck Größe\0".encode_utf16().flat_map(u16::to_be_bytes).collect();
    let desc = |units: u32| [b"desc\0\0\0\0\0\0\0\x01\0".as_slice(), &[0; 4], &units.to_be_bytes(), &name].concat();
    let named = IccProfile::from_bytes(None, &with_tag(&icc, b"desc", &desc(name.len() as u32 / 2))).unwrap();
    assert_eq!(named.name, "Druck Größe");
    assert!(named.described());
    // A length past the end of the tag leaves it without a name.
    assert!(!IccProfile::from_bytes(None, &with_tag(&icc, b"desc", &desc(u32::MAX))).unwrap().described());
}

/// Colors enter an RGB destination with a table for another intent, and without a perceptual one,
/// through its colorants and curves, whichever way they reach it.
#[test]
fn an_rgb_destination_without_a_table_for_the_intent_converts_with_its_colorants() {
    let plain = IccProfile::from_bytes(None, &icc_bytes(DISPLAY_P3).unwrap()).unwrap();
    let mut p = parse(&icc_bytes(DISPLAY_P3).unwrap());
    let press = parse(&icc_bytes(GENERIC_CMYK).unwrap());
    let table = craft_cms::Clut::sample(vec![5; 3], 3, |i, o| o.copy_from_slice(i)).unwrap();
    let mut lut = press.b2a[1].clone().unwrap();
    lut.outputs = 3;
    lut.stages = vec![craft_cms::pipeline::Stage::Clut(table)];
    p.b2a[1] = Some(lut.clone());
    // The black of a version 4 table is that of the reference medium.
    p.version.0 = 4;
    let mut saturation = p.clone();
    saturation.b2a = [None, None, Some(lut)];
    (p.pcs, saturation.pcs) = (press.pcs, press.pcs);
    let [dest, saturation] = [p, saturation].map(|p| IccProfile::from_profile(None, p).unwrap());
    let source = IccProfile::from_bytes(None, &icc_bytes(PROPHOTO_RGB).unwrap()).unwrap();
    let color = [0.2, 0.5, 0.7];
    let apart = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
    let (per, rel, sat) = (Intent::Perceptual, Intent::RelativeColorimetric, Intent::Saturation);
    for (dest, by_table, by_colorants) in [(&dest, rel, sat), (&dest, rel, per), (&saturation, sat, rel), (&saturation, sat, per)] {
        for bpc in [false, true] {
            let reached = |to: &IccProfile, intent| source.to_rgb_of(to, &color, intent, bpc).unwrap();
            let [colorants, expected] = [dest, &plain].map(|to| reached(to, by_colorants));
            assert!(apart(&colorants, &expected) < 0.002, "{by_colorants:?}: {colorants:?}, not {expected:?}");
            assert!(apart(&reached(dest, by_table), &expected) > 0.02, "{by_table:?}: the table tells itself from the colorants");
        }
        let [colorants, expected] = [dest, &plain].map(|to| to.from_srgb(color, by_colorants).unwrap());
        assert_eq!((colorants.len(), expected.len()), (3, 3));
        assert!(apart(&colorants, &expected) < 0.002, "{by_colorants:?}: {colorants:?}, not {expected:?}");
        // The colorants take black-point compensation as those of a profile without tables do.
        let black = raised_black_rgb().to_rgb_of(dest, &[0.0; 3], by_colorants, true).unwrap();
        assert!(apart(&black, &[0.0; 3]) < 0.02, "{by_colorants:?}: {black:?}");
        // Compensation ends at the black of the colorants, not at the one that a table gives.
        let same_model = source.to_same_model_of(dest, &[0.0; 3], by_colorants, true).unwrap();
        let from_srgb = dest.from_srgb_with_bpc([0.0; 3], by_colorants, true).unwrap();
        for black in [same_model, from_srgb] {
            assert_eq!(black.len(), 3);
            assert!(apart(&black, &[0.0; 3]) < 0.002, "{by_colorants:?}: {black:?}");
        }
    }
    // Colors leave these profiles through the colorants with every intent, and the black that
    // compensation starts from is theirs too.
    for from in [&dest, &saturation] {
        for intent in [per, rel, sat] {
            let [got, expected] = [from, &plain].map(|from| from.to_rgb_of(&source, &color, intent, true).unwrap());
            assert!(apart(&got, &expected) < 0.002, "{intent:?}: {got:?}, not {expected:?}");
            let [got, expected] = [from, &plain].map(|from| from.to_same_model_of(&source, &color, intent, true).unwrap());
            assert_eq!((got.len(), expected.len()), (3, 3));
            assert!(apart(&got, &expected) < 0.002, "{intent:?}: {got:?}, not {expected:?}");
        }
    }
    // With a table for it, the color is the table's alone, not put through the curves as well.
    let srgb = IccProfile::from_bytes(None, &icc_bytes(SRGB).unwrap()).unwrap();
    let through = srgb.to_rgb_of(&dest, &color, Intent::RelativeColorimetric, true).unwrap();
    let table = <[f32; 3]>::try_from(dest.from_srgb(color, Intent::RelativeColorimetric).unwrap()).unwrap();
    assert_eq!([0, 1, 2].map(|i| (through[i] - table[i]).abs() < 1e-3), [true; 3], "{through:?} {table:?}");
}

/// Many pixels convert to another RGB space as each one does alone, sRGB pixels without a profile
/// included. A color outside sRGB keeps its place in a space that holds it.
#[test]
fn many_pixels_convert_to_an_rgb_space_as_each_one_does() {
    let wide = IccProfile::from_bytes(None, &icc_bytes(PROPHOTO_RGB).unwrap()).unwrap();
    let srgb = IccProfile::from_bytes(None, &icc_bytes(SRGB).unwrap()).unwrap();
    let dest = IccProfile::from_bytes(None, &icc_bytes(DISPLAY_P3).unwrap()).unwrap();
    let p3 = Cms::new(&ColorSettings { rgb: DISPLAY_P3.into(), ..Default::default() }).unwrap();
    let px = [[0.4f32, 0.7, 0.3], [0.2, 0.6, 0.9], [0.5, 0.5, 0.5], [f32::NAN, 1.5, -1.0]];
    for (given, source) in [(Some(&wide), &wide), (None, &srgb)] {
        let mut dst = [0.0; 12];
        p3.rgb_pixels_to_rgb(given, px.as_flattened(), &mut dst).unwrap();
        for (got, v) in dst.as_chunks::<3>().0.iter().zip(px) {
            let one = source.to_rgb_of(&dest, &v, Intent::RelativeColorimetric, false).unwrap();
            assert_eq!([0, 1, 2].map(|i| (got[i] - one[i]).abs() < 1e-3), [true; 3], "{} {v:?}: {got:?}, {one:?}", source.name);
        }
    }
    // Display P3's own green, which sRGB can't hold.
    let green = dest.to_rgb_of(&wide, &[0.0, 1.0, 0.0], Intent::RelativeColorimetric, false).unwrap();
    let mut back = [0.0; 3];
    p3.rgb_pixels_to_rgb(Some(&wide), &green, &mut back).unwrap();
    assert_eq!([0, 1, 2].map(|i| (back[i] - [0.0, 1.0, 0.0][i]).abs() < 0.03), [true; 3], "{back:?}");
    // Lengths that aren't whole pixels, a destination of another size and a gray profile are refused.
    assert!(p3.rgb_pixels_to_rgb(None, &[0.5; 4], &mut [0.0; 3]).is_none());
    assert!(p3.rgb_pixels_to_rgb(None, &[0.5; 3], &mut [0.0; 6]).is_none());
    let gray = IccProfile::from_bytes(None, &icc_bytes(GRAY).unwrap()).unwrap();
    assert!(p3.rgb_pixels_to_rgb(Some(&gray), &[0.5; 3], &mut [0.0; 9]).is_none());
}

/// Values outside 0..1 convert as the nearest within, and one that is not a number as 0, whatever
/// the other channels hold and however many pixels convert at once.
#[test]
fn device_values_are_limited_before_they_convert() {
    for name in [DISPLAY_P3, GENERIC_CMYK] {
        let p = IccProfile::from_bytes(None, &icc_bytes(name).unwrap()).unwrap();
        let n = if name == GENERIC_CMYK { 4 } else { 3 };
        for (odd, plain) in [([f32::NAN, 0.5, 0.6, 0.1], 0.0), ([1.5, 0.5, 0.6, 0.1], 1.0), ([f32::NEG_INFINITY, 0.5, 0.6, 0.1], 0.0)] {
            let within = [plain, odd[1], odd[2], odd[3]];
            for intent in [Intent::RelativeColorimetric, Intent::AbsoluteColorimetric] {
                assert_eq!(p.to_srgb(&odd[..n], intent), p.to_srgb(&within[..n], intent), "{name}: {odd:?}");
                let [mut a, mut b] = [[0.0; 3]; 2];
                p.to_srgb_pixels(&odd[..n], &mut a, intent).unwrap();
                p.to_srgb_pixels(&within[..n], &mut b, intent).unwrap();
                assert_eq!(a, b, "{name}: {odd:?}");
                let rgb = |v: [f32; 4]| p.from_srgb_with_bpc([v[0], v[1], v[2]], intent, true).unwrap();
                assert_eq!(rgb(odd), rgb(within), "{name}: {odd:?}");
            }
        }
    }
}

/// The sRGB file that versions 0.11 to 0.27 embedded, byte for byte.
const EARLIER_SRGB: &str = "0000027c00000000043000006d6e74725247422058595a2007ea0001000100000000000061637370000000000000000000000000000000\
    000000000000000000000000000000f6c3000100000000d323000000000000000000000000000000000000000000000000000000000000\
    0000000000000000000000000000000000000000000b7258595a00000108000000146758595a0000011c000000146258595a0000013000\
    00001463686164000001440000002c72545243000001700000002067545243000001900000002062545243000001b00000002077747074\
    000001d00000001463696370000001e40000000c64657363000001f00000003e63707274000002300000004c58595a200000000000006f\
    93000038ed0000039158595a2000000000000062a40000b78f000018df58595a2000000000000024a000000f830000b6cf736633320000\
    00000000e52500004433ffffd6aeffff3ff30001b6a800000965000009f5ffffee77000107947061726100000000000300000002666600\
    00f2a700000d59000013d000000a5b706172610000000000030000000266660000f2a700000d59000013d000000a5b7061726100000000\
    00030000000266660000f2a700000d59000013d000000a5b58595a20000000000000f33d00010000000116986369637000000000010d01\
    006d6c756300000000000000010000000c656e5553000000220000001c0073005200470042002000490045004300360031003900360036\
    002d0032002e003100006d6c756300000000000000010000000c656e5553000000300000001c004e006f00200063006f00700079007200\
    69006700680074002c002000750073006500200066007200650065006c0079";

/// `icc` with each tag's data right after the one before, as versions up to 0.10 wrote files.
fn without_padding(icc: &[u8]) -> Vec<u8> {
    let be = |b: &[u8]| u32::from_be_bytes(b.try_into().unwrap()) as usize;
    let table = 132 + be(&icc[128..132]) * 12;
    let mut out = icc[..table].to_vec();
    for entry in (132..table).step_by(12) {
        let (offset, size) = (be(&icc[entry + 4..entry + 8]), be(&icc[entry + 8..entry + 12]));
        let at = out.len() as u32;
        out[entry + 4..entry + 8].copy_from_slice(&at.to_be_bytes());
        out.extend(&icc[offset..offset + size]);
    }
    let len = out.len() as u32;
    out[..4].copy_from_slice(&len.to_be_bytes());
    out
}

/// An image tagged by an earlier version with a built-in space is in that space as it is now: its
/// numbers don't change, and the file it carries stays as it was.
#[test]
fn a_builtin_space_file_of_an_earlier_version_is_that_space() {
    let digits = EARLIER_SRGB.as_bytes().as_chunks::<2>().0;
    let file: Vec<u8> = digits.iter().map(|d| u8::from_str_radix(std::str::from_utf8(d).unwrap(), 16).unwrap()).collect();
    let packed = without_padding(&file);
    assert_ne!(packed, file);
    let now = IccProfile::from_bytes(None, &icc_bytes(SRGB).unwrap()).unwrap();
    for file in [file, packed] {
        let earlier = IccProfile::from_bytes(None, &file).unwrap();
        assert_eq!(earlier.identity(), now.identity());
        assert_eq!(earlier.bytes().unwrap(), file);
        let ([mut a, mut b], v) = ([[0.0; 3]; 2], [0.0, 1.0, 0.0]);
        earlier.to_srgb_pixels(&v, &mut a, Intent::RelativeColorimetric).unwrap();
        now.to_srgb_pixels(&v, &mut b, Intent::RelativeColorimetric).unwrap();
        assert_eq!(a, b);
    }
}

/// The Wide Gamut RGB working space of versions up to 0.27, byte for byte.
const EARLIER_WORKING_SPACE: &str = "0000021800000000044000006d6e74725247422058595a2007ea0001000100000000000061637370000000000000000000000000000000\
    000000000000000000000000000000f6c3000100000000d323000000000000000000000000000000000000000000000000000000000000\
    0000000000000000000000000000000000000000000a7258595a000000fc000000146758595a00000110000000146258595a0000012400\
    00001463686164000001380000002c72545243000001640000000e67545243000001740000000e62545243000001840000000e77747074\
    000001940000001464657363000001a80000003863707274000001e00000003658595a200000000000009c0f00004fa0000004fd58595a\
    2000000000000034950000a03200000f9858595a2000000000000026320000102e0000beab73663332000000000000e52500004433ffff\
    d6aeffff3ff30001b6a800000965000009f5ffffee77000107946375727600000000000000010233000063757276000000000000000102\
    3300006375727600000000000000010233000058595a20000000000000f33d00010000000116986d6c756300000000000000010000000c\
    656e55530000001c0000001c00410064006f006200650020005200470042002000310039003900386d6c75630000000000000001000000\
    0c656e55530000001a0000001c005000750062006c0069006300200044006f006d00610069006e0000";

/// #13965: a built-in working space's exported file is that space, and so is the file earlier
/// versions held it as, which keeps its name. Other primaries under the space's name are not.
#[test]
fn a_builtin_working_space_is_the_space_of_its_files() {
    let read = |file: &[u8]| IccProfile::from_bytes(None, file).unwrap();
    let working = |name: &str| Cms::new(&ColorSettings { rgb: name.into(), ..ColorSettings::default() }).unwrap();
    for name in [DISPLAY_P3, PROPHOTO_RGB, WIDE_GAMUT_RGB] {
        let mut file = icc_bytes(name).unwrap().to_vec();
        for other in [DISPLAY_P3, PROPHOTO_RGB, WIDE_GAMUT_RGB] {
            assert_eq!(working(other).uses_rgb_icc(&read(&file)), name == other, "{name} in {other}");
        }
        let tags = file[132..].as_chunks::<12>().0;
        let red = tags.iter().find(|tag| tag.starts_with(b"rXYZ")).unwrap();
        let at = u32::from_be_bytes(red[4..8].try_into().unwrap()) as usize;
        file[at + 10] ^= 1;
        let changed = read(&file);
        assert_eq!(changed.name, name);
        assert!(!working(name).uses_rgb_icc(&changed), "{name} with another red");
    }
    let digits = EARLIER_WORKING_SPACE.as_bytes().as_chunks::<2>().0;
    let file: Vec<u8> = digits.iter().map(|d| u8::from_str_radix(std::str::from_utf8(d).unwrap(), 16).unwrap()).collect();
    let earlier = read(&file);
    assert!(working(WIDE_GAMUT_RGB).uses_rgb_icc(&earlier));
    assert_eq!((earlier.name.as_str(), earlier.bytes().unwrap()), ("Adobe RGB 1998", file));
}

/// An image in a press's inks matches a fill of the same inks, also where a channel is near 0 and
/// a table over the whole conversion would be several steps off.
#[test]
fn cmyk_pixels_match_the_same_inks_as_a_color() {
    let press = IccProfile::from_bytes(None, &craft_cms::Builtin::CoatedFogra39.profile().to_bytes()).unwrap();
    let inks = [201.0, 0.0, 178.0, 0.0].map(|v: f32| v / 255.0);
    let mut pixel = [0.0; 3];
    press.to_srgb_pixels(&inks, &mut pixel, Intent::RelativeColorimetric).unwrap();
    let color = press.to_srgb(&inks, Intent::RelativeColorimetric).unwrap();
    assert_eq!(pixel, color);
    assert!((color[0] * 255.0 - 2.4).abs() < 0.5, "{color:?}");
}

/// A tone curve with more samples than craft-cms's own tables keeps its steps.
#[test]
fn a_finely_sampled_tone_curve_converts_exactly() {
    let mut p = parse(&icc_bytes(SRGB).unwrap());
    let step = craft_cms::Curve::Table((0..8193).map(|i| if i > 256 { 1.0 } else { 0.0 }).collect());
    p.trc = Some([step.clone(), step.clone(), step]);
    let p = IccProfile::from_profile(None, p).unwrap();
    // The position is 257.004 of 8,192: past the step.
    let white = p.to_srgb(&[8.0 / 255.0; 3], Intent::RelativeColorimetric).unwrap();
    assert_eq!(white.map(|v| v > 0.999), [true; 3], "{white:?}");
}

/// A press table that gives three inks is refused rather than read as one without black.
#[test]
fn a_table_with_another_number_of_channels_has_no_transform() {
    let mut p = parse(&icc_bytes(GENERIC_CMYK).unwrap());
    let table = craft_cms::Clut::sample(vec![2; 3], 3, |_, o| o.fill(0.0)).unwrap();
    p.b2a[1].as_mut().unwrap().stages = vec![craft_cms::pipeline::Stage::Clut(table)];
    let p = IccProfile::from_profile(None, p).unwrap();
    assert_eq!(p.from_srgb([0.0; 3], Intent::RelativeColorimetric), None);
    assert!(!p.usable());
}

/// Black that a malformed table gives no number for can't be measured: colors separate without
/// compensation, and the status says so.
#[test]
fn black_that_is_not_a_number_is_not_a_measurement() {
    let mut p = parse(&icc_bytes(FOGRA51_CMYK).unwrap());
    // Saturation darkens, so that it is told from relative colorimetric.
    let darker = craft_cms::pipeline::Stage::Curves(vec![craft_cms::Curve::Gamma(0.5); 4]);
    p.a2b[2].as_mut().unwrap().stages.insert(0, darker);
    let lut = p.b2a[1].as_mut().unwrap();
    let no_number = craft_cms::Curve::Table(vec![f32::NAN; 2]);
    lut.stages.push(craft_cms::pipeline::Stage::Curves(vec![no_number; 4]));
    p.description = "Malformed".into();
    let press = IccProfile::from_profile(None, p).unwrap();
    let source = IccProfile::from_bytes(None, &icc_bytes(DISPLAY_P3).unwrap()).unwrap();
    let color = [0.2, 0.5, 0.7];
    let rel = Intent::RelativeColorimetric;
    let (inks, skipped) = source.to_cmyk_of_with_status(&press, &color, rel, true).unwrap();
    assert!(skipped);
    assert_eq!(Some(inks), source.to_cmyk_of(&press, &color, rel, false));
    // The saturation table is sound, and so is its black.
    assert!(!source.to_cmyk_of_with_status(&press, &color, Intent::Saturation, true).unwrap().1);
    // Into RGB as well, still with the intent asked for.
    let rgb = |bpc| press.to_rgb_of(&source, &[0.1, 0.2, 0.3, 0.4], Intent::Saturation, bpc);
    assert!(rgb(true).is_some());
    assert_eq!(rgb(true), rgb(false));
    assert_ne!(rgb(true), press.to_rgb_of(&source, &[0.1, 0.2, 0.3, 0.4], Intent::RelativeColorimetric, false));
}

/// A press table whose matrix, for three channels, comes before the table of its four inks is
/// refused: run as it is, it would drop the black ink.
#[test]
fn a_table_whose_parts_do_not_fit_is_refused() {
    // Unchanged ink curves, then the matrix with its curves, then a 2⁴ table: white, or black
    // where there is black ink.
    let read = |matrix: bool, points: u8| {
        let line = b"curv\0\0\0\0\0\0\0\0";
        let at = |v: u32| v.to_be_bytes();
        let (matrix_at, curves_at) = if matrix { (80, 128) } else { (0, 0) };
        let mut lut = [b"mBA \0\0\0\0\x04\x03\0\0".as_slice(), &at(32), &at(matrix_at), &at(curves_at), &at(176), &at(244)].concat();
        lut.extend(line.repeat(4));
        for v in [1i32, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0] {
            lut.extend((v << 16).to_be_bytes());
        }
        lut.extend(line.repeat(4));
        lut.extend([2, 2, 2, points, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0]);
        lut.extend([[255, 128, 128], [0, 128, 128]].concat().repeat(8));
        lut.extend(line.repeat(3));
        let mut icc = icc_bytes(SRGB).unwrap().to_vec();
        icc[12..24].copy_from_slice(b"prtrCMYKLab ");
        IccProfile::from_bytes(None, &with_tag(&icc, b"A2B1", &lut))
    };
    let black = read(false, 2).unwrap().to_srgb(&[0.0, 0.0, 0.0, 1.0], Intent::RelativeColorimetric).unwrap();
    assert_eq!(black.map(|v| v < 0.01), [true; 3], "{black:?}");
    // As is one with a single point for the black ink, which it would then ignore.
    for (error, reason) in [(read(true, 2).unwrap_err(), "matrix on 4 channels"), (read(false, 1).unwrap_err(), "1 grid points in dimension 3")] {
        assert!(error.to_string().contains(reason), "{error}");
    }
}

/// A tone curve with a negative gamma makes black infinite: its profile is refused.
#[test]
fn a_tone_curve_without_a_positive_gamma_is_refused() {
    let read = |kind: u8, gamma: i32| {
        let mut icc = icc_bytes(SRGB).unwrap().to_vec();
        let tags = u32::from_be_bytes(icc[128..132].try_into().unwrap()) as usize;
        let entry = (0..tags).map(|i| 132 + i * 12).find(|at| icc[*at..].starts_with(b"rTRC")).unwrap();
        let curve = u32::from_be_bytes(icc[entry + 4..entry + 8].try_into().unwrap()) as usize;
        assert!(icc[curve..].starts_with(b"para\0\0\0\0\0\x03"));
        icc[curve + 9] = kind;
        icc[curve + 12..curve + 16].copy_from_slice(&(gamma << 16).to_be_bytes());
        IccProfile::from_bytes(None, &icc)
    };
    for kind in [0, 3] {
        read(kind, 2).unwrap();
        for gamma in [0, -1] {
            let error = read(kind, gamma).unwrap_err();
            assert!(error.to_string().contains(&format!("curve with gamma {gamma}")), "{error}");
        }
    }
}

/// The copy keeps the primaries, chromatic adaptation, and media white. A different white or
/// different primaries require a copy. Ink profiles and profiles with noninvertible colorants have no copy.
#[test]
fn a_profile_with_srgbs_curve_keeps_its_primaries() {
    let srgb = parse(&icc_bytes(SRGB).unwrap());
    let copy = |p: &craft_cms::Profile| IccProfile::from_profile(None, p.clone().with_encoded_bytes()).unwrap().with_srgb_curve().map(|b| parse(&b));
    for (name, adapted) in [(DISPLAY_P3, true), (PROPHOTO_RGB, false)] {
        let source = parse(&icc_bytes(name).unwrap());
        let made = copy(&source).unwrap();
        assert_eq!((made.matrix, made.chad), (source.matrix, source.chad), "{name}");
        assert_eq!((made.trc, made.chad.is_some()), (srgb.trc.clone(), adapted), "{name}");
    }
    assert!(copy(&srgb).is_none());
    let assert_white = |made: &craft_cms::Profile, source: &craft_cms::Profile| {
        for (i, (actual, expected)) in made.white_point.into_iter().zip(source.white_point).enumerate() {
            assert!((actual - expected).abs() < 1e-4, "media white component {i}: expected {expected}, got {actual}");
        }
    };
    let mut input = srgb.clone();
    input.class = craft_cms::ProfileClass::Input;
    input.white_point = [0.9505, 1.0, 1.0891];
    let made = copy(&input).unwrap();
    assert_eq!(made.class, input.class);
    assert_white(&made, &input);
    let mut output = input.clone();
    output.class = craft_cms::ProfileClass::Output;
    output.pcs = craft_cms::Pcs::Lab;
    let made = copy(&output).unwrap();
    assert_eq!(made.class, craft_cms::ProfileClass::Input);
    assert_eq!(made.pcs, craft_cms::Pcs::Xyz);
    assert_white(&made, &output);
    let mut near = srgb.clone();
    let mut matrix = near.matrix.unwrap();
    for row in &mut matrix {
        row[0] += 0.0025 * row[1];
    }
    near.matrix = Some(matrix);
    assert!(copy(&near).is_some());
    let mut singular = srgb.clone();
    singular.matrix = Some([[0.0; 3]; 3]);
    assert!(copy(&singular).is_none());
    singular.matrix = Some(srgb.matrix.unwrap().map(|[r, _, b]| [r, r, b]));
    assert!(copy(&singular).is_none());
    let press = IccProfile::from_bytes(None, &icc_bytes(GENERIC_CMYK).unwrap()).unwrap();
    assert!(press.with_srgb_curve().is_none());
}

/// A tone curve whose inverse is infinite at black measures no black, though it is straight over the
/// values a device has.
#[test]
fn an_infinite_inverse_of_black_is_not_a_measurement() {
    let mut p = parse(&icc_bytes(SRGB).unwrap());
    let curve = craft_cms::Curve::Parametric { kind: 4, p: [1.0 / 2048.0, 1.0, 0.0, 1.0, 2.0, -2.0, 0.0] };
    p.trc = Some([curve.clone(), curve.clone(), curve]);
    let source = IccProfile::from_profile(None, p).unwrap();
    let press = IccProfile::from_bytes(None, &icc_bytes(GENERIC_CMYK).unwrap()).unwrap();
    let separate = |bpc| source.to_cmyk_of_with_status(&press, &[0.75; 3], Intent::RelativeColorimetric, bpc).unwrap();
    assert_eq!(separate(true), (separate(false).0, true));
}
