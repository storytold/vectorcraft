use super::*;
use crate::{Gradient, GradientPaint, GradientStop};
use proptest::prelude::*;

const ASE_COLOR: u16 = 0x0001;
const ASE_GROUP_END: u16 = 0xC002;

#[test]
fn gpl_blank_name_keeps_fallback() {
    let blank = "GIMP Palette\nName: \nColumns: 0\n#\n  1   2   3\tx\n";
    assert_eq!(read(blank, "fallback").unwrap().name, "fallback");
    let named = "GIMP Palette\nName: Warm\n  1   2   3\tx\n";
    assert_eq!(read(named, "fallback").unwrap().name, "Warm");
}

/// A color book's string: a `u32` count of UTF-16 code units, then the units.
fn acb_str(out: &mut Vec<u8>, s: &str) {
    let units: Vec<u16> = s.encode_utf16().collect();
    out.extend((units.len() as u32).to_be_bytes());
    units.iter().for_each(|u| out.extend(u.to_be_bytes()));
}

/// A color book in `space` (0 RGB, 2 CMYK, 7 Lab) with `colors` (name, components) and an
/// optional spot/process marker.
fn acb(space: u16, colors: &[(&str, &[u8])], marker: &[u8]) -> Vec<u8> {
    let mut b = b"8BCB".to_vec();
    b.extend(1u16.to_be_bytes());
    b.extend(3000u16.to_be_bytes());
    for s in ["$$$/colorbook/Test/title=Test Book^R", "TEST ", " C", "a book"] {
        acb_str(&mut b, s);
    }
    b.extend((colors.len() as u16).to_be_bytes());
    b.extend(7u16.to_be_bytes());
    b.extend(0u16.to_be_bytes());
    b.extend(space.to_be_bytes());
    for (name, comps) in colors {
        acb_str(&mut b, name);
        b.extend(b"TST001");
        b.extend(*comps);
    }
    b.extend(marker);
    b
}

/// #831: color books (`.acb`) are read: their colors in RGB, CMYK or Lab, named with the book's
/// prefix and suffix, spot unless the book says process; page padding is left out.
#[test]
fn color_books_are_read() {
    let lib = read_bytes(&acb(0, &[("185", &[228, 0, 43]), ("", &[0, 0, 0]), ("Red 032", &[239, 51, 64])], b"spflspot"), "fallback").unwrap();
    assert_eq!(lib.name, "Test Book®");
    let names: Vec<&str> = lib.swatches.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["TEST 185 C", "TEST Red 032 C"]);
    assert!(lib.swatches.iter().all(|s| s.spot && s.global));
    assert_eq!(lib.swatches[0].paint.color(), Some(Color::rgb8(228, 0, 43)));
    // CMYK ink is stored inverted; a book marked process gives process colors.
    let lib = read_bytes(&acb(2, &[("Cyan", &[0, 255, 255, 255])], b"spflproc"), "x").unwrap();
    assert_eq!(lib.swatches[0].paint.color(), Some(Color::cmyk(1.0, 0.0, 0.0, 0.0)));
    assert!(!lib.swatches[0].spot && !lib.swatches[0].global);
    // Lab: lightness 0..255 for 0..100, a and b offset by 128; no marker: spot.
    let lib = read_bytes(&acb(7, &[("Grey", &[255, 128, 128])], b""), "x").unwrap();
    assert_eq!(lib.swatches[0].paint.color(), Some(Color::lab(100.0, 0.0, 0.0)));
    assert!(lib.swatches[0].spot);
    assert!(sniff_bytes(&acb(0, &[], b"")));
    // Unsupported versions and color spaces, and short files, are errors.
    let mut v2 = acb(0, &[], b"");
    v2[5] = 2;
    assert!(read_bytes(&v2, "x").is_err());
    assert!(read_bytes(&acb(1, &[("x", &[1, 2, 3])], b""), "x").is_err());
    let full = acb(0, &[("185", &[228, 0, 43])], b"");
    for cut in 4..full.len() {
        assert!(read_bytes(&full[..cut], "x").is_err(), "{cut} bytes");
    }
    let mut huge = b"8BCB\0\x01\0\x01".to_vec();
    huge.extend(u32::MAX.to_be_bytes());
    assert!(read_bytes(&huge, "x").is_err(), "a string longer than the file");
}

fn sample() -> SwatchLibrary {
    let grad = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(
        GradientKind::Linear,
        vec![
            GradientStop { midpoint: 0.4, ..GradientStop::new(0.0, Color::cmyk(0.1, 0.2, 0.3, 0.0)) },
            GradientStop { opacity: 0.5, ..GradientStop::new(1.0, Color::rgb8(255, 0, 0)) },
        ],
    ))));
    SwatchLibrary {
        name: "Brand */ Colours".into(),
        swatches: vec![
            Swatch { name: "Ink".into(), paint: Paint::solid(Color::cmyk(1.0, 0.5, 0.0, 0.2)), global: true, spot: true },
            Swatch { name: "Fade".into(), paint: grad, global: false, spot: false },
            Swatch { name: "Tiles".into(), paint: Paint::Pattern { pattern: "Dots".into(), xf: Default::default() }, global: false, spot: false },
        ],
        groups: vec![SwatchGroup {
            name: "Neutrals".into(),
            swatches: vec![
                Swatch { name: "R=255 G=0 B=0".into(), paint: Paint::solid(Color::rgb8(255, 0, 0)), global: false, spot: false },
                Swatch { name: "Mist".into(), paint: Paint::solid(Color::gray(0.25)), global: true, spot: false },
            ],
        }],
    }
}

/// `lib` written as text format `f`.
fn written(lib: &SwatchLibrary, f: PaletteFormat) -> String {
    String::from_utf8(write(lib, f).unwrap()).unwrap()
}

#[test]
fn native_round_trip_keeps_cmyk_spot_and_groups() {
    let lib = sample();
    let text = written(&lib, PaletteFormat::Native);
    assert!(sniff(&text));
    let back = read(&text, "fallback").unwrap();
    let mut expected = lib.clone();
    expected.swatches.retain(|w| !matches!(w.paint, Paint::Pattern { .. }));
    assert_eq!(back, expected, "everything but the pattern comes back exactly");
    assert!(back.swatches[0].spot && back.swatches[0].global);
    assert_eq!(back.swatches[0].paint.color(), Some(Color::cmyk(1.0, 0.5, 0.0, 0.2)));
    assert!(read("{\"format\": \"other\", \"version\": 1, \"name\": \"x\"}", "x").is_err());
}

/// Pattern swatches at the start, side by side, at the end and alone in a group come back in their
/// places, and [`read`] leaves them out.
#[test]
fn native_files_keep_pattern_swatches_in_their_places() {
    let tiles = |name: &str, pattern: &str| Swatch {
        name: name.into(),
        paint: Paint::Pattern { pattern: pattern.into(), xf: Default::default() },
        global: false,
        spot: false,
    };
    let mut lib = sample();
    lib.swatches.splice(0..0, [tiles("A", "Dots"), tiles("B", "Lines")]);
    lib.groups[0].swatches.insert(1, tiles("C", "Lines"));
    lib.groups.push(SwatchGroup { name: "Patterns".into(), swatches: vec![tiles("D", "Dots")] });
    let mut plain = lib.clone();
    plain.swatches.retain(|w| !matches!(w.paint, Paint::Pattern { .. }));
    plain.groups.iter_mut().for_each(|g| g.swatches.retain(|w| !matches!(w.paint, Paint::Pattern { .. })));

    let bytes = write_native(&lib, Some("text"));
    assert_eq!(read_bytes(&bytes, "x").unwrap(), plain);
    let parts = || read_parts(&bytes, "x").unwrap();
    assert_eq!((parts().document.as_deref(), parts().damaged), (Some("text"), false));
    assert_eq!(parts().into_library(|_| true), (lib.clone(), false));
    let (dots, missing) = parts().into_library(|pattern| pattern == "Dots");
    assert_eq!(dots.iter().map(|w| w.name.as_str()).collect::<Vec<_>>(), ["A", "Ink", "Fade", "Tiles", "R=255 G=0 B=0", "Mist", "D"]);
    assert!(missing);
    // The swatches after a missing one keep their order, also when the file holds only its place.
    let want = ["B", "Ink", "Fade", "R=255 G=0 B=0", "C", "Mist"];
    let mut file: Value = serde_json::from_slice(&bytes).unwrap();
    let first = file["patterns"][0].clone();
    for record in [first, serde_json::json!({"at": 0, "swatch": null}), serde_json::json!({"at": 0})] {
        file["patterns"][0] = record;
        let parts = read_parts(file.to_string().as_bytes(), "x").unwrap();
        let (lines, missing) = parts.into_library(|pattern| pattern != "Dots");
        assert_eq!((lines.iter().map(|w| w.name.as_str()).collect::<Vec<_>>(), missing), (want.to_vec(), true));
    }

    // A place that two swatches share, or that is past the end, is damage; every swatch is kept.
    for at in [1, 99] {
        let mut file: Value = serde_json::from_slice(&bytes).unwrap();
        file["patterns"][0]["at"] = at.into();
        let (all, damaged) = read_parts(file.to_string().as_bytes(), "x").unwrap().into_library(|_| true);
        assert_eq!((all.iter().count(), damaged), (lib.iter().count(), true), "{at}");
    }

    // Without the document that holds the patterns, the file is the one of a library without them.
    assert_eq!(write_native(&lib, None), write(&plain, PaletteFormat::Native).unwrap());
}

#[test]
fn gpl_writes_rgb_with_group_headers_and_reads_comments_and_headers() {
    let text = written(&sample(), PaletteFormat::Gpl);
    assert!(text.starts_with("GIMP Palette\nName: Brand */ Colours\n"));
    assert!(text.contains("# Group: Neutrals\n255   0   0\tR=255 G=0 B=0\n"), "{text}");
    assert!(!text.contains("Fade") && !text.contains("Tiles"), "only solid colours");
    let back = read(&text, "x").unwrap();
    assert_eq!(back.name, "Brand */ Colours");
    assert_eq!(back.swatches.len(), 1);
    assert_eq!(back.groups[0].swatches[1].paint.color(), Some(Color::rgb8(191, 191, 191)), "grey as 8-bit RGB");
    // Another tool's palette: comments, a Columns header, blank lines, unnamed and repeated names.
    let other = "GIMP Palette\r\nName: Sunset\r\nColumns: 4\r\n# a comment\r\n\r\n  0 128 255\tSky Blue\r\n10 20 30\r\n0 0 0 Black\r\n1 1 1 Black\r\nbad line\r\n";
    let lib = read(other, "file").unwrap();
    assert_eq!(lib.name, "Sunset");
    let names: Vec<&str> = lib.swatches.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(names, ["Sky Blue", "R=10 G=20 B=30", "Black", "Black 2"]);
    assert_eq!(lib.swatches[0].paint.color(), Some(Color::rgb8(0, 128, 255)));
    assert_eq!(read("GIMP Palette\n1 2 3 x\n", "Fallback").unwrap().name, "Fallback");
    // Colors and groups share names; an unnamed group is "Color Group".
    let lib = read("GIMP Palette\n0 0 0 Black\n# Group: Black\n1 1 1 Black\n# Group:\n", "x").unwrap();
    let groups: Vec<(&str, Vec<&str>)> = lib.groups.iter().map(|g| (g.name.as_str(), g.swatches.iter().map(|w| w.name.as_str()).collect())).collect();
    assert_eq!(groups, [("Black 2", vec!["Black 3"]), ("Color Group", vec![])]);
}

#[test]
fn css_escapes_names_and_writes_gradients() {
    assert_eq!(css_property("Sky Blue"), "--sky-blue");
    assert_eq!(css_property("R=255 G=0 B=0"), "--r\\=255-g\\=0-b\\=0");
    assert_eq!(css_property("#FF00CC"), "--\\#ff00cc");
    assert_eq!(css_property("Café 50%"), "--café-50\\%");
    assert_eq!(css_property("  "), "--swatch");
    let text = written(&sample(), PaletteFormat::Css);
    assert!(text.starts_with("/* Brand * / Colours */\n:root {\n"), "{text}");
    assert!(text.contains("  --ink: #"), "{text}");
    assert!(text.contains("; /* spot */"));
    assert!(text.contains("  --fade: linear-gradient(90deg, #"), "{text}");
    assert!(text.contains("#ff000080 100%)"), "half-transparent stop: {text}");
    assert!(text.contains("  /* Neutrals */\n  --r\\=255-g\\=0-b\\=0: #ff0000;\n"));
    assert!(!text.contains("tiles"));
    // Names that collide once escaped are numbered.
    let lib = SwatchLibrary {
        name: "x".into(),
        swatches: ["Red", "red"].map(|n| Swatch { name: n.into(), paint: Paint::solid(Color::BLACK), global: false, spot: false }).to_vec(),
        groups: vec![],
    };
    let text = written(&lib, PaletteFormat::Css);
    assert!(text.contains("--red: #000000;") && text.contains("--red-2: #000000;"));
    assert!(read(&text, "x").is_err(), "CSS is written only");
}

/// A conic gradient swatch is a CSS conic gradient starting where its angle points (CSS turns
/// clockwise from straight up); a mirrored one, which turns counterclockwise, has its stops mirrored
/// about the seam so each color lies on the same side.
#[test]
fn css_writes_conic_gradient_swatches() {
    let one = |name: &str, g: GradientPaint| SwatchLibrary {
        name: "x".into(),
        swatches: vec![Swatch { name: name.into(), paint: Paint::Gradient(Box::new(g)), global: false, spot: false }],
        groups: vec![],
    };
    let mut conic = GradientPaint::new(Gradient { kind: GradientKind::Conic, ..Gradient::default() });
    conic.angle = 90.0;
    let text = written(&one("Sweep", conic.clone()), PaletteFormat::Css);
    assert!(text.contains("--sweep: conic-gradient(from 0deg, #ffffff 0%, #000000 100%);"), "{text}");
    conic.gradient.stops[0].offset = 0.2;
    conic.geom = Some(crate::GradientGeom { start: kurbo::Point::ZERO, end: kurbo::Point::new(0.0, -10.0), aspect: -1.0, focal: None });
    let text = written(&one("Back", conic), PaletteFormat::Css);
    assert!(text.contains("--back: conic-gradient(from 0deg, #000000 0%, #ffffff 80%);"), "{text}");
}

/// A diamond gradient swatch (CSS has none) is four layered linear gradients, one a quarter of the
/// box running from the center out to its corner, for the `background` shorthand.
#[test]
fn css_writes_diamond_gradient_swatches_as_four_corner_layers() {
    let lib = SwatchLibrary {
        name: "x".into(),
        swatches: vec![Swatch {
            name: "Gem".into(),
            paint: Paint::Gradient(Box::new(GradientPaint::new(Gradient { kind: GradientKind::Diamond, ..Gradient::default() }))),
            global: false,
            spot: false,
        }],
        groups: vec![],
    };
    let text = written(&lib, PaletteFormat::Css);
    // Diagonal angles, not `to <corner>`: on a box that isn't square, `to <corner>` would turn
    // each layer's lines to run through the quarter's other two corners.
    let layer = |corner: &str, deg: u32| format!("linear-gradient({deg}deg, #ffffff 0%, #000000 100%) {corner} / 50% 50% no-repeat");
    let want =
        format!("--gem: {}, {}, {}, {};", layer("top left", 315), layer("top right", 45), layer("bottom right", 135), layer("bottom left", 225));
    assert!(text.contains(&want), "{text}");
    // CSS's gradient line for a diagonal angle on a quarter box w × h is (w + h) / √2 long and
    // starts at the quarter's corner at the box's center: the level at a point x, y from the
    // center is (|x| + |y|) / (w + h), the level the diamond fitted to the whole box has there.
    let (w, h) = (100.0f64, 50.0f64);
    let length = (w + h) / std::f64::consts::SQRT_2;
    let fit = crate::GradientGeom::fit(GradientKind::Diamond, kurbo::Rect::new(-w, -h, w, h), 0.0);
    for (x, y) in [(0.0, -50.0), (-100.0, 0.0), (-30.0, -20.0), (-100.0, -50.0)] {
        // The top-left quarter's layer runs toward (-1, -1).
        let css = (-x - y) / std::f64::consts::SQRT_2 / length;
        let model = fit.param_at(GradientKind::Diamond, kurbo::Point::new(x, y));
        assert!((css - model).abs() < 1e-9, "({x}, {y}): {css} vs {model}");
    }
    // Turned a quarter or a half turn, it is the same diamond; turned 30 degrees, a circle stands
    // in for it.
    let turned = |angle: f64| {
        let mut gp = GradientPaint::new(Gradient { kind: GradientKind::Diamond, ..Gradient::default() });
        gp.angle = angle;
        let lib = SwatchLibrary {
            name: "x".into(),
            swatches: vec![Swatch { name: "Gem".into(), paint: Paint::Gradient(Box::new(gp)), global: false, spot: false }],
            groups: vec![],
        };
        written(&lib, PaletteFormat::Css)
    };
    assert!(turned(90.0).contains(&want) && turned(-180.0).contains(&want), "{}", turned(90.0));
    assert!(turned(30.0).contains("--gem: radial-gradient(circle, #ffffff 0%, #000000 100%);"), "{}", turned(30.0));
}

#[test]
fn css_preserves_fractional_gradient_stop_positions() {
    for kind in [GradientKind::Linear, GradientKind::Radial] {
        let lib = SwatchLibrary {
            name: "Positions".into(),
            swatches: vec![Swatch {
                name: "Ramp".into(),
                paint: Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(
                    kind,
                    vec![
                        GradientStop::new(0.0, Color::BLACK),
                        GradientStop::new(0.125, Color::rgb8(255, 0, 0)),
                        GradientStop::new(0.12890625, Color::WHITE),
                        GradientStop::new(1.0, Color::rgb8(0, 0, 255)),
                    ],
                )))),
                global: false,
                spot: false,
            }],
            groups: vec![],
        };
        let text = written(&lib, PaletteFormat::Css);
        assert!(text.contains("#000000 0%, #ff0000 12.5%, #ffffff 12.890625%, #0000ff 100%"), "{kind:?}: {text}");
    }
}

/// A gradient swatch that repeats or reflects has its stops written that many times across the
/// box, every other run backwards for Reflect.
#[test]
fn css_writes_spread_gradient_swatches_with_their_stops_repeated() {
    for (spread, want) in [
        (crate::GradientSpread::Repeat, "#ffffff 0%, #000000 50%, #ffffff 50%, #000000 100%"),
        (crate::GradientSpread::Reflect, "#ffffff 0%, #000000 50%, #000000 50%, #ffffff 100%"),
    ] {
        let lib = SwatchLibrary {
            name: "x".into(),
            swatches: vec![Swatch {
                name: "Bands".into(),
                paint: Paint::Gradient(Box::new(GradientPaint::new(Gradient { spread, repeats: 2, ..Gradient::default() }))),
                global: false,
                spot: false,
            }],
            groups: vec![],
        };
        let text = written(&lib, PaletteFormat::Css);
        assert!(text.contains(&format!("--bands: linear-gradient(90deg, {want});")), "{spread:?}: {text}");
    }
}

/// The color and opacity a written CSS gradient value has at `p` (0..1 along its stops), by the
/// CSS rule (https://www.w3.org/TR/css-images-3/#coloring-gradient-line): between two stops the
/// color mixes evenly with premultiplied alpha, in sRGB for hex colors
/// (https://www.w3.org/TR/css-color-4/#interpolation-space); before the first stop and after the
/// last the end colors hold.
fn css_gradient_at(value: &str, p: f64) -> ([f64; 3], f64) {
    let list = value.split_once(", ").map_or("", |(_, rest)| rest).trim_end_matches(')');
    let stops: Vec<([f64; 3], f64, f64)> = list
        .split(", ")
        .map(|stop| {
            let (hex, at) = stop.split_once(' ').unwrap_or_else(|| panic!("stop {stop:?}"));
            let byte = |i: usize| hex.get(1 + 2 * i..3 + 2 * i).map_or(255.0, |h| f64::from(u8::from_str_radix(h, 16).unwrap()));
            let at: f64 = at.trim_end_matches('%').parse().unwrap();
            ([byte(0), byte(1), byte(2)].map(|v| v / 255.0), byte(3) / 255.0, at / 100.0)
        })
        .collect();
    let p = p.clamp(stops[0].2, stops[stops.len() - 1].2);
    let i = stops.windows(2).position(|w| p <= w[1].2).unwrap_or(0);
    let ((c0, a0, p0), (c1, a1, p1)) = (stops[i], stops[i + 1]);
    let w = if p1 > p0 { (p - p0) / (p1 - p0) } else { 1.0 };
    let a = a0 + (a1 - a0) * w;
    let c = std::array::from_fn(|k| if a > 0.0 { (c0[k] * a0 + (c1[k] * a1 - c0[k] * a0) * w) / a } else { 0.0 });
    (c, a)
}

/// A gradient swatch's CSS draws, by the CSS rule, the colors and opacity the swatch has: an
/// off-center midpoint, the curve of a Perceptual or hue gradient and the mix between stops that
/// differ in color and opacity are written as stops of their own, also on a reflected and a mirrored
/// conic swatch.
#[test]
fn css_gradient_swatches_draw_their_midpoints_and_curves() {
    let check = |label: &str, gp: GradientPaint, at: &dyn Fn(f64) -> f64| {
        let lib = SwatchLibrary {
            name: "x".into(),
            swatches: vec![Swatch { name: "x".into(), paint: Paint::Gradient(Box::new(gp.clone())), global: false, spot: false }],
            groups: vec![],
        };
        let text = written(&lib, PaletteFormat::Css);
        let value = text.lines().find_map(|l| l.trim().strip_prefix("--x: ")).unwrap_or_else(|| panic!("{text}")).trim_end_matches(';');
        for i in 0..64 {
            let p = (f64::from(i) + 0.5) / 64.0;
            let (css, css_alpha) = css_gradient_at(value, p);
            let (color, opacity) = gp.gradient.sample(at(p) as f32);
            let want = color.to_rgb();
            // The colors as much as they show: a clear one shows none.
            let alpha = f64::from(opacity);
            let off = (0..3).map(|k| (css[k] * css_alpha - f64::from(want[k]) * alpha).abs()).fold((css_alpha - alpha).abs(), f64::max);
            assert!(off < 2.0 / 255.0, "{label} at {p}: {css:?} {css_alpha} vs {want:?} {opacity}: {value}");
        }
    };
    let ramp = |method| Gradient {
        method,
        ..Gradient::new(
            GradientKind::Linear,
            vec![GradientStop { midpoint: 0.25, ..GradientStop::new(0.0, Color::rgb8(255, 0, 0)) }, GradientStop::new(1.0, Color::rgb8(0, 0, 255))],
        )
    };
    for method in crate::GradientMethod::ALL {
        check(&format!("{method:?}"), GradientPaint::new(ramp(method)), &|p| p);
    }
    // Opacity through an off-center midpoint, on one color and from one color to another.
    for to in [Color::BLACK, Color::rgb8(255, 160, 0)] {
        let fade = Gradient::new(
            GradientKind::Linear,
            vec![
                GradientStop { midpoint: 0.25, ..GradientStop::new(0.0, Color::BLACK) },
                GradientStop { opacity: 0.0, ..GradientStop::new(1.0, to) },
            ],
        );
        check("fade", GradientPaint::new(fade), &|p| p);
    }
    let reflected = Gradient { spread: crate::GradientSpread::Reflect, repeats: 2, ..ramp(crate::GradientMethod::Classic) };
    let spread = reflected.spreader();
    check("reflect", GradientPaint::new(reflected), &spread);
    let mut conic = GradientPaint::new(Gradient { kind: GradientKind::Conic, ..ramp(crate::GradientMethod::HueClockwise) });
    conic.geom = Some(crate::GradientGeom { start: kurbo::Point::ZERO, end: kurbo::Point::new(0.0, -10.0), aspect: -1.0, focal: None });
    check("mirrored conic", conic, &|p| 1.0 - p);
}

/// A gradient swatch whose curve would need more than `MAX_SPREAD_STOPS` stops is written with its
/// own stops.
#[test]
fn css_gradient_swatches_keep_their_stop_count_bounded() {
    let n = 4000;
    let stops = (0..n)
        .map(|i| GradientStop::new(i as f32 / (n - 1) as f32, if i % 2 == 0 { Color::rgb8(255, 0, 0) } else { Color::rgb8(0, 255, 255) }))
        .collect();
    let g = Gradient { method: crate::GradientMethod::HueClockwise, ..Gradient::new(GradientKind::Linear, stops) };
    assert!(g.expanded().nth(crate::gradient::MAX_SPREAD_STOPS).is_some(), "the curve needs more stops than allowed");
    let lib = SwatchLibrary {
        name: "x".into(),
        swatches: vec![Swatch { name: "x".into(), paint: Paint::Gradient(Box::new(GradientPaint::new(g))), global: false, spot: false }],
        groups: vec![],
    };
    let text = written(&lib, PaletteFormat::Css);
    assert_eq!(text.matches('%').count(), n, "one stop for each of the gradient's own");
}

/// CSS adds stops to a translucent swatch gradient within the stop budget.
#[test]
fn css_gradient_swatches_limit_added_translucent_stops() {
    let n = 3000u16;
    let stops = (0..n)
        .map(|i| {
            let (color, opacity) = if i.is_multiple_of(2) { (Color::BLACK, 1.0) } else { (Color::WHITE, 0.0) };
            GradientStop { opacity, ..GradientStop::new(f32::from(i) / f32::from(n - 1), color) }
        })
        .collect();
    let g = Gradient::new(GradientKind::Linear, stops);
    let lib = SwatchLibrary {
        name: "x".into(),
        swatches: vec![Swatch { name: "x".into(), paint: Paint::Gradient(Box::new(GradientPaint::new(g))), global: false, spot: false }],
        groups: vec![],
    };
    let written = written(&lib, PaletteFormat::Css).matches('%').count();
    assert!((usize::from(n) + 1..=MAX_SPREAD_STOPS).contains(&written), "{written} stops");
}

/// A CSS library names the gradients that the stop limit left stops out of, in and out of color
/// groups: on a curve, between translucent stops and in repeated runs. One with as many stops of
/// its own that needs no others is written whole.
#[test]
fn css_names_the_gradient_swatches_the_stop_limit_cut() {
    let swatch =
        |name: &str, g: Gradient| Swatch { name: name.into(), paint: Paint::Gradient(Box::new(GradientPaint::new(g))), global: false, spot: false };
    let bands = |n: u16, opacity: f32| {
        let stops = (0..n).map(|i| {
            let (color, opacity) = if i.is_multiple_of(2) { (Color::rgb8(255, 0, 0), 1.0) } else { (Color::rgb8(0, 255, 255), opacity) };
            GradientStop { opacity, ..GradientStop::new(f32::from(i) / f32::from(n - 1), color) }
        });
        Gradient::new(GradientKind::Linear, stops.collect())
    };
    let over = u16::try_from(MAX_SPREAD_STOPS + 1).unwrap();
    let mut midpoint = bands(over, 1.0);
    midpoint.stops[0].midpoint = 0.25;
    let curve = Gradient { method: crate::GradientMethod::HueClockwise, ..bands(4000, 1.0) };
    let runs = Gradient { spread: crate::GradientSpread::Repeat, repeats: 100, ..bands(200, 1.0) };
    let lib = SwatchLibrary {
        name: "x".into(),
        swatches: vec![
            swatch("Short", bands(2, 0.0)),
            Swatch { name: "None".into(), paint: Paint::None, global: false, spot: false },
            swatch("Curve", curve),
            swatch("Whole", bands(over, 1.0)),
            swatch("Midpoint", midpoint),
            swatch("Runs", runs),
        ],
        groups: vec![SwatchGroup { name: "Kit".into(), swatches: vec![swatch("Fades", bands(3000, 0.0))] }],
    };
    let css = write_noting(&lib, PaletteFormat::Css).unwrap();
    let swatches: Vec<_> = lib.iter().collect();
    let names: Vec<_> = css.limited.iter().map(|&i| swatches[i].name.as_str()).collect();
    assert_eq!(names, ["Curve", "Midpoint", "Runs", "Fades"]);
    let native = write_noting(&lib, PaletteFormat::Native).unwrap();
    assert!(native.limited.is_empty(), "a lossless file leaves nothing out");
}

#[test]
fn holds_counts_the_swatches_each_format_writes() {
    // `sample()` holds the spot color Ink, the linear gradient Fade, the pattern Tiles and two solid colors in a group.
    let mut lib = sample();
    let Paint::Gradient(mut mesh) = lib.swatches[1].paint.clone() else { panic!("Fade is a gradient") };
    mesh.gradient.kind = GradientKind::Freeform;
    lib.swatches.push(Swatch { name: "Mesh".into(), paint: Paint::Gradient(mesh), global: false, spot: false });
    lib.swatches.push(Swatch { name: "[None]".into(), paint: Paint::None, global: false, spot: false });
    let held = |f: PaletteFormat| lib.iter().filter(|w| f.holds(&w.paint)).count();
    assert_eq!(PaletteFormat::ALL.map(held), [5, 3, 3, 4], "vcswatches, gpl, ase, css");
    for f in [PaletteFormat::Native, PaletteFormat::Gpl, PaletteFormat::Ase] {
        assert_eq!(read_bytes(&write(&lib, f).unwrap(), "x").unwrap().len(), held(f), "{f:?}");
    }
    let css = written(&lib, PaletteFormat::Css);
    assert_eq!(css.lines().filter(|l| l.starts_with("  --")).count(), held(PaletteFormat::Css), "one property each: {css}");
}

/// A swatch exchange file of `blocks` (type, body).
fn ase(blocks: &[(u16, Vec<u8>)]) -> Vec<u8> {
    let mut out = b"ASEF\0\x01\0\0".to_vec();
    out.extend((blocks.len() as u32).to_be_bytes());
    for (kind, body) in blocks {
        out.extend(kind.to_be_bytes());
        out.extend((body.len() as u32).to_be_bytes());
        out.extend(body);
    }
    out
}

/// A name as `.ase` stores it.
fn ase_name(name: &str) -> Vec<u8> {
    let units: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let mut out = (units.len() as u16).to_be_bytes().to_vec();
    out.extend(units.iter().flat_map(|u| u.to_be_bytes()));
    out
}

/// A color block: name, model, components and color type.
fn ase_color(name: &str, model: &[u8; 4], values: &[f32], kind: u16) -> (u16, Vec<u8>) {
    let mut body = ase_name(name);
    body.extend(model);
    body.extend(values.iter().flat_map(|v| v.to_be_bytes()));
    body.extend(kind.to_be_bytes());
    (ASE_COLOR, body)
}

#[test]
fn ase_reads_color_models_kinds_and_groups() {
    let bytes = ase(&[
        ase_color("Sky", b"RGB ", &[0.0, 0.5, 1.0], 0),
        ase_color("Ink", b"CMYK", &[1.0, 0.5, 0.0, 0.2], 1),
        (ASE_GROUP_START, ase_name("Neutrals")),
        ase_color("Mist", b"Gray", &[0.75], 2),
        ase_color("Clay", b"LAB ", &[0.5, 20.0, -30.0], 2),
        (ASE_GROUP_END, vec![]),
        ase_color("Paper", b"RGB ", &[1.0, 1.0, 1.0], 2),
    ]);
    assert!(sniff_bytes(&bytes));
    let sw = |name: &str, color, global, spot| Swatch { name: name.into(), paint: Paint::solid(color), global, spot };
    let expected = SwatchLibrary {
        name: "Brand".into(),
        swatches: vec![
            sw("Sky", Color::rgb(0.0, 0.5, 1.0), true, false),
            sw("Ink", Color::cmyk(1.0, 0.5, 0.0, 0.2), true, true),
            sw("Paper", Color::WHITE, false, false),
        ],
        groups: vec![SwatchGroup {
            name: "Neutrals".into(),
            swatches: vec![sw("Mist", Color::gray(0.25), false, false), sw("Clay", Color::lab(50.0, 20.0, -30.0), false, false)],
        }],
    };
    assert_eq!(read_bytes(&bytes, "Brand").unwrap(), expected, "named after the file; 0 global, 1 spot, 2 process");
    // A lightness above 1 is L* itself.
    let deep = read_bytes(&ase(&[ase_color("Deep", b"LAB ", &[53.0, 20.0, -30.0], 2)]), "x").unwrap();
    assert_eq!(deep.swatches[0].paint.color(), Some(Color::lab(53.0, 20.0, -30.0)));
    // Text libraries read through the same call, also when they aren't valid UTF-8.
    assert!(sniff_bytes(b"GIMP Palette\n1 2 3 x\n") && !sniff_bytes(b"ASE") && !sniff_bytes(&[0xff, 0xfe, 0]));
    assert_eq!(read_bytes(b"GIMP Palette\n1 2 3 x\n", "F").unwrap().swatches.len(), 1);
    let latin1 = b"GIMP Palette\n1 2 3 Caf\xe9\n";
    assert!(sniff_bytes(latin1));
    assert_eq!(read_bytes(latin1, "F").unwrap().swatches.len(), 1);
}

#[test]
fn ase_names_unnamed_and_repeated_entries_and_skips_other_blocks() {
    let mut untyped = ase_color("Plain", b"RGB ", &[0.2, 0.4, 0.6], 2);
    untyped.1.truncate(untyped.1.len() - 2);
    let bytes = ase(&[
        ase_color("Café 🎨", b"RGB ", &[1.0, 0.0, 0.0], 2),
        ase_color("", b"CMYK", &[0.1, 0.2, 0.3, 0.0], 2),
        ase_color(" Red ", b"RGB ", &[2.0, -1.0, f32::NAN], 0),
        ase_color("Red", b"Gray", &[0.0], 2),
        untyped,
        ase_color("Hue", b"HSB ", &[0.1, 0.2, 0.3], 2),
        (0x0042, vec![1, 2, 3]),
        (ASE_GROUP_END, vec![]),
        (ASE_GROUP_START, ase_name("")),
        (ASE_GROUP_START, ase_name("Red")),
        ase_color("Red", b"Gray", &[1.0], 2),
    ]);
    let lib = read_bytes(&bytes, "x").unwrap();
    let names: Vec<&str> = lib.swatches.iter().map(|w| w.name.as_str()).collect();
    assert_eq!(names, ["Café 🎨", "C=10 M=20 Y=30 K=0", "Red", "Red 2", "Plain"], "an HSB color and an unknown block are skipped");
    assert_eq!(lib.swatches[2].paint.color(), Some(Color::rgb(1.0, 0.0, 0.0)), "clamped, NaN read as 0");
    assert!(lib.swatches[2].global && !lib.swatches[4].global, "without a color type: process");
    // A group start ends the open group, and groups and colors share names.
    let groups: Vec<(&str, Vec<&str>)> = lib.groups.iter().map(|g| (g.name.as_str(), g.swatches.iter().map(|w| w.name.as_str()).collect())).collect();
    assert_eq!(groups, [("Color Group", vec![]), ("Red 3", vec!["Red 4"])]);
    assert_eq!(lib.groups[1].swatches[0].paint.color(), Some(Color::gray(0.0)), "gray level 1 is white");
}

#[test]
fn damaged_ase_files_are_errors() {
    let good = ase(&[(ASE_GROUP_START, ase_name("G")), ase_color("Sky", b"RGB ", &[0.0, 0.5, 1.0], 0)]);
    assert_eq!(read_bytes(&good, "x").unwrap().len(), 1);
    for n in ASE_SIGNATURE.len()..good.len() {
        assert!(read_bytes(&good[..n], "x").is_err(), "cut at {n}");
    }
    let mut v2 = good.clone();
    v2[5] = 2;
    assert!(read_bytes(&v2, "x").unwrap_err().contains("2.0"), "version 2.0");
    // Too many colors, or too many groups (empty group starts take 6 bytes each).
    let colors: Vec<(u16, Vec<u8>)> = (0..=ASE_MAX_ENTRIES).map(|_| ase_color("Gray", b"Gray", &[0.5], 2)).collect();
    assert!(read_bytes(&ase(&colors), "x").unwrap_err().contains("more than"));
    let groups: Vec<(u16, Vec<u8>)> = (0..=ASE_MAX_ENTRIES).map(|_| (ASE_GROUP_START, vec![])).collect();
    assert!(read_bytes(&ase(&groups), "x").unwrap_err().contains("more than"));
    assert_eq!(read_bytes(&ase(&groups[1..]), "x").unwrap().groups.len(), ASE_MAX_ENTRIES, "up to the limit");
}

#[test]
fn ase_writes_each_model_kind_and_group() {
    let sw = |name: &str, color, global, spot| Swatch { name: name.into(), paint: Paint::solid(color), global, spot };
    let tint = Swatch {
        name: "Ink 40%".into(),
        paint: Paint::Solid { color: Color::cmyk(0.4, 0.2, 0.0, 0.08), swatch: Some("Ink".into()), tint: 0.4 },
        global: false,
        spot: false,
    };
    // `sample()` holds the spot color Ink, the gradient Fade, the pattern Tiles and the group Neutrals.
    let mut lib = sample();
    lib.swatches.insert(0, sw("Sky", Color::rgb(0.0, 0.5, 1.0), true, false));
    lib.swatches.push(tint);
    lib.groups[0].swatches = vec![sw("Mist", Color::gray(0.25), false, false), sw("Clay", Color::lab(50.0, 20.0, -30.0), false, false)];
    lib.groups.push(SwatchGroup { name: "Empty".into(), swatches: vec![] });
    let bytes = write(&lib, PaletteFormat::Ase).unwrap();
    let expected = ase(&[
        ase_color("Sky", b"RGB ", &[0.0, 0.5, 1.0], 0),
        ase_color("Ink", b"CMYK", &[1.0, 0.5, 0.0, 0.2], 1),
        ase_color("Ink 40%", b"CMYK", &[0.4, 0.2, 0.0, 0.08], 2),
        (ASE_GROUP_START, ase_name("Neutrals")),
        ase_color("Mist", b"Gray", &[0.75], 2),
        ase_color("Clay", b"LAB ", &[0.5, 20.0, -30.0], 2),
        (ASE_GROUP_END, vec![]),
        (ASE_GROUP_START, ase_name("Empty")),
        (ASE_GROUP_END, vec![]),
    ]);
    assert_eq!(bytes, expected, "no gradient or pattern; the tint as the process color it shows");
    let back = read_bytes(&bytes, "Brand").unwrap();
    assert_eq!((back.len(), back.groups.len()), (5, 2), "the empty group stays");
    assert_eq!(PaletteFormat::parse(".ASE"), Some(PaletteFormat::Ase));
    assert!(PaletteFormat::Ase.readable() && PaletteFormat::Ase.binary() && !PaletteFormat::Gpl.binary());
}

#[test]
fn ase_names_lose_nul_and_stop_at_the_reader_limit() {
    let names = ["Re\0d".to_string(), "é".repeat(1030), format!("a{}", "🎨".repeat(600))];
    let swatches = names.iter().map(|n| Swatch { name: n.clone(), paint: Paint::solid(Color::BLACK), global: false, spot: false }).collect();
    let lib = SwatchLibrary { name: "x".into(), swatches, groups: vec![] };
    let back = read_bytes(&write(&lib, PaletteFormat::Ase).unwrap(), "x").unwrap();
    let got: Vec<&str> = back.swatches.iter().map(|w| w.name.as_str()).collect();
    // At most 1024 UTF-16 code units, cut between characters: "a" and 511 two-unit emoji.
    assert_eq!(got, ["Red".to_string(), "é".repeat(1024), format!("a{}", "🎨".repeat(511))]);
}

#[test]
fn ase_clamps_components_and_writes_non_finite_ones_as_zero() {
    let sw = |name: &str, color| Swatch { name: name.into(), paint: Paint::solid(color), global: false, spot: false };
    let swatches = vec![
        sw("Lab", Color::lab(100.5, 300.0, -300.0)),
        sw("Rgb", Color::rgb(2.0, -1.0, f32::NAN)),
        sw("Cmyk", Color::cmyk(1.5, 0.0, 0.0, f32::INFINITY)),
        sw("Gray", Color::gray(1.5)),
    ];
    let bytes = write(&SwatchLibrary { name: "x".into(), swatches, groups: vec![] }, PaletteFormat::Ase).unwrap();
    let expected = ase(&[
        ase_color("Lab", b"LAB ", &[1.0, 127.0, -128.0], 2),
        ase_color("Rgb", b"RGB ", &[1.0, 0.0, 0.0], 2),
        ase_color("Cmyk", b"CMYK", &[1.0, 0.0, 0.0, 0.0], 2),
        ase_color("Gray", b"Gray", &[0.0], 2),
    ]);
    assert_eq!(bytes, expected, "clamped to the ranges .ase holds, a component that isn't finite as 0");
    // Lightness 100.5 is written as 1, which reads back as L* 100.
    let back = read_bytes(&bytes, "x").unwrap();
    assert_eq!(back.swatches[0].paint.color(), Some(Color::lab(100.0, 127.0, -128.0)));
}

#[test]
fn ase_write_refuses_more_entries_than_the_reader_takes() {
    let gray = |i: usize| Swatch { name: format!("G{i}"), paint: Paint::solid(Color::gray(0.5)), global: false, spot: false };
    // The limit counts colors and groups: a group and `ASE_MAX_ENTRIES - 1` colors reach it.
    let mut lib = SwatchLibrary {
        name: "x".into(),
        swatches: (1..ASE_MAX_ENTRIES).map(gray).collect(),
        groups: vec![SwatchGroup { name: "Group".into(), swatches: vec![] }],
    };
    let back = read_bytes(&write(&lib, PaletteFormat::Ase).unwrap(), "x").unwrap();
    assert_eq!((back.len(), back.groups.len()), (ASE_MAX_ENTRIES - 1, 1));
    lib.swatches.push(gray(0));
    let e = write(&lib, PaletteFormat::Ase).unwrap_err();
    assert!(e.contains("reads at most 100000 colors and groups from a swatch exchange file, and this library has 100001"), "{e}");
    // A gradient is left out and is not counted.
    lib.swatches.last_mut().unwrap().paint = sample().swatches[1].paint.clone();
    assert!(write(&lib, PaletteFormat::Ase).is_ok());
}

/// A color in one of the four models, in the ranges `.ase` holds.
fn arb_color() -> impl Strategy<Value = Color> {
    let unit = || 0.0f32..=1.0;
    prop_oneof![
        (unit(), unit(), unit()).prop_map(|(r, g, b)| Color::rgb(r, g, b)),
        (unit(), unit(), unit(), unit()).prop_map(|(c, m, y, k)| Color::cmyk(c, m, y, k)),
        unit().prop_map(Color::gray),
        (0.0f32..=100.0, -128.0f32..=127.0, -128.0f32..=127.0).prop_map(|(l, a, b)| Color::lab(l, a, b)),
    ]
}

/// A swatch's paint with its global and spot flags: a solid color with any flags, a tint swatch
/// (both flags off) or a gradient.
fn arb_paint() -> impl Strategy<Value = (Paint, bool, bool)> {
    prop_oneof![
        4 => (arb_color(), any::<bool>(), any::<bool>()).prop_map(|(c, global, spot)| (Paint::solid(c), global, spot)),
        1 => arb_color().prop_map(|c| (Paint::Solid { color: c, swatch: Some("Base".into()), tint: 0.4 }, false, false)),
        1 => Just((sample().swatches[1].paint.clone(), false, false)),
    ]
}

/// Ungrouped swatches and color groups. A name is a number and up to 12 characters of any script
/// but NUL, trimmed, so swatches and groups have unique names, as in a document.
fn arb_library() -> impl Strategy<Value = SwatchLibrary> {
    let swatches = || prop::collection::vec((arb_paint(), "[^\\x00]{0,12}"), 0..12);
    (swatches(), prop::collection::vec(("[^\\x00]{0,12}", swatches()), 0..4)).prop_map(|(loose, groups)| {
        let mut n = 0;
        let mut name = |prefix: &str, base: &str| {
            n += 1;
            format!("{prefix}{n} {base}").trim().to_string()
        };
        let mut lib = SwatchLibrary { name: "Fuzz".into(), ..Default::default() };
        for ((paint, global, spot), base) in loose {
            lib.swatches.push(Swatch { name: name("", &base), paint, global, spot });
        }
        for (base, list) in groups {
            let mut g = SwatchGroup { name: name("G", &base), swatches: vec![] };
            for ((paint, global, spot), base) in list {
                g.swatches.push(Swatch { name: name("", &base), paint, global, spot });
            }
            lib.groups.push(g);
        }
        lib
    })
}

/// Are `got` and `want` in the same model, with every component within 1e-4? Lab lightness and
/// gray read back within `f32` rounding.
fn close(got: Color, want: Color) -> bool {
    let near = |a: f32, b: f32| (a - b).abs() < 1e-4;
    match (got, want) {
        (Color::Rgb { r, g, b }, Color::Rgb { r: r2, g: g2, b: b2 }) => near(r, r2) && near(g, g2) && near(b, b2),
        (Color::Cmyk { c, m, y, k }, Color::Cmyk { c: c2, m: m2, y: y2, k: k2 }) => near(c, c2) && near(m, m2) && near(y, y2) && near(k, k2),
        (Color::Gray { k }, Color::Gray { k: k2 }) => near(k, k2),
        (Color::Lab { l, a, b }, Color::Lab { l: l2, a: a2, b: b2 }) => near(l, l2) && near(a, a2) && near(b, b2),
        _ => false,
    }
}

/// The swatches of `list` as an `.ase` file reads them back: solid colors only, unlinked, spot
/// colors global.
fn ase_expected(list: &[Swatch]) -> Vec<Swatch> {
    list.iter()
        .filter_map(|w| Some(Swatch { name: w.name.clone(), paint: Paint::solid(w.paint.color()?), global: w.global || w.spot, spot: w.spot }))
        .collect()
}

/// Do swatches `got` have the names, flags and unlinked colors (within 1e-4) of `want`?
fn same_swatches(got: &[Swatch], want: &[Swatch]) -> bool {
    got.len() == want.len()
        && got.iter().zip(want).all(|(g, w)| {
            let color = match (&g.paint, w.paint.color()) {
                (Paint::Solid { color, swatch: None, .. }, Some(c)) => close(*color, c),
                _ => false,
            };
            g.name == w.name && g.global == w.global && g.spot == w.spot && color
        })
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    /// A written `.ase` file reads back as the library's solid colors in their own model, with
    /// their names, kinds and color groups.
    #[test]
    fn ase_round_trip_keeps_models_kinds_and_groups(lib in arb_library()) {
        let bytes = write(&lib, PaletteFormat::Ase).unwrap();
        prop_assert!(sniff_bytes(&bytes));
        let back = read_bytes(&bytes, &lib.name).unwrap();
        prop_assert_eq!(&back.name, &lib.name);
        prop_assert!(same_swatches(&back.swatches, &ase_expected(&lib.swatches)), "{:?}", back.swatches);
        prop_assert_eq!(back.groups.len(), lib.groups.len());
        for (g, want) in back.groups.iter().zip(&lib.groups) {
            prop_assert_eq!(&g.name, &want.name);
            prop_assert!(same_swatches(&g.swatches, &ase_expected(&want.swatches)), "{}: {:?}", g.name, g.swatches);
        }
    }

    /// A written `.vcswatches`, `.gpl` or `.ase` file reads back with as many swatches as
    /// [`PaletteFormat::holds`] counts.
    #[test]
    fn written_files_read_back_with_the_swatches_holds_counts(lib in arb_library()) {
        for f in [PaletteFormat::Native, PaletteFormat::Gpl, PaletteFormat::Ase] {
            let back = read_bytes(&write(&lib, f).unwrap(), &lib.name).unwrap();
            prop_assert_eq!(back.len(), lib.iter().filter(|w| f.holds(&w.paint)).count(), "{:?}", f);
        }
    }
}

#[test]
fn shared_gpl_adapter_uses_app_color_conversion() {
    let colors = [Color::cmyk(0.2, 0.4, 0.6, 0.1), Color::lab(55.0, 30.0, -25.0), Color::gray(0.3)];
    let lib = SwatchLibrary {
        name: "Managed".into(),
        swatches: colors
            .iter()
            .enumerate()
            .map(|(i, &color)| Swatch { name: format!("Color {i}"), paint: Paint::solid(color), global: false, spot: false })
            .collect(),
        groups: vec![],
    };
    let mut expected = String::from("GIMP Palette\nName: Managed\nColumns: 0\n#\n");
    for (i, color) in colors.iter().enumerate() {
        let [r, g, b, _] = color.to_rgba8(1.0);
        expected.push_str(&format!("{r:3} {g:3} {b:3}\tColor {i}\n"));
    }
    assert_eq!(write(&lib, PaletteFormat::Gpl).unwrap(), expected.as_bytes());
    assert!(to_cms_palette(&lib, true).swatches.iter().all(|w| matches!(w.color, PaletteColor::Rgb { .. })));
    assert!(matches!(to_cms_palette(&lib, false).swatches[0].color, PaletteColor::Cmyk { .. }));
    assert!(matches!(to_cms_palette(&lib, false).swatches[1].color, PaletteColor::Lab { .. }));
}

#[test]
fn typed_palette_errors_keep_app_wording() {
    let cases = [
        (PaletteError::UnsupportedFormat, "not a supported palette (.gpl, .ase, or .acb)"),
        (PaletteError::TruncatedAse, "the swatch exchange file is cut short"),
        (PaletteError::TruncatedAcb, "the color book is cut short"),
        (
            PaletteError::AseWriteEntryLimit { limit: 3, entries: 4 },
            "VectorCraft reads at most 3 colors and groups from a swatch exchange file, and this library has 4",
        ),
        (PaletteError::AseReadEntryLimit { limit: 3 }, "the swatch exchange file holds more than 3 colors and groups"),
        (PaletteError::AseBlockCount, "too many swatch exchange blocks"),
        (PaletteError::AseBlockLength, "a swatch exchange block is too long"),
        (PaletteError::AseNameLength, "a swatch exchange name is too long"),
        (PaletteError::AseVersion { major: 2, minor: 3 }, "swatch exchange version 2.3 isn't supported (only 1.x)"),
        (PaletteError::AcbVersion { version: 2 }, "color book version 2 isn't supported (only 1)"),
        (PaletteError::AcbEntryLimit { limit: 3 }, "the color book holds more than 3 colors"),
        (PaletteError::AcbColorSpace { space: 5 }, "color books in color space 5 aren't supported (only RGB, CMYK and Lab)"),
        (PaletteError::AcbNameBytes { limit: 64 << 20 }, "the color book's names take more than 64 MB"),
    ];
    for (error, expected) in cases {
        assert_eq!(palette_error(error), expected);
    }
    assert_eq!(read_bytes(b"8BCB\0\x01\0\0\0\0\0\x03\0x", "fallback").unwrap_err(), "the color book is cut short");
}
