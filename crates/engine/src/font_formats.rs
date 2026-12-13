use crate::font_design::{Letters, compile};

use craft_geom::{BezPath, PathEl, Point, Rect, Shape, kurbo::QuadBez};
use std::fmt::Write as _;
use write_fonts::tables::glyf::Bbox;

impl Letters {
    pub fn check_format(&self, format: &str) -> Result<(), String> {
        match format {
            "otf" if !self.plan.masters.is_empty() => Err("Choose TTF, WOFF or WOFF2 for variable weights.".into()),
            "svg" if self.plan.font_metrics.line_gap != 0 => Err("Set line gap to zero or choose a font format that stores line gap.".into()),
            "svg" | "ufoz" if !self.plan.is_empty() => Err("Use a binary font format to preserve OpenType features.".into()),
            _ => Ok(()),
        }
    }
}

pub(crate) fn export(letters: &Letters, family: &str, pairs: &str, format: &str) -> Result<Vec<u8>, String> {
    let (bytes, warnings) = export_with_warnings(letters, family, pairs, format)?;
    if let Some(warning) = warnings.first() {
        return Err((*warning).to_owned());
    }
    Ok(bytes)
}

pub fn export_with_warnings(letters: &Letters, family: &str, pairs: &str, format: &str) -> Result<(Vec<u8>, Vec<&'static str>), String> {
    letters.check_format(format)?;
    let family = family.trim();
    for (&ch, (path, _)) in letters.iter() {
        if !path.is_finite() || path.area() == 0. {
            return Err(format!("Draw a closed path with a nonzero fill area on each mapped artboard.\n{ch}"));
        }
    }
    let mut warnings = Vec::new();
    let bytes = match format {
        "ttf" => compile(letters, family, pairs),
        "woff2" => crate::font_design::compile_woff2(letters, family, pairs),
        "woff" => woff(&compile(letters, family, pairs)?),
        "otf" if letters.len() > 64609 => Err("Use at most 64,609 mapped glyphs for OTF export.".into()),
        "otf" => crate::font_design::compile_otf(letters, family, pairs),
        "svg" | "ufoz" => {
            crate::font_design::validate_settings(letters, family, pairs)?;
            source(letters, family, pairs, format, &mut warnings)
        }
        _ => Err("Unknown font format.".into()),
    }?;
    Ok((bytes, warnings))
}

fn woff(ttf: &[u8]) -> Result<Vec<u8>, String> {
    let face = ttf_parser::RawFace::parse(ttf, 0).map_err(|e| e.to_string())?;
    let mut out = vec![0; 44 + 20 * usize::from(face.table_records.len())];
    out[..4].copy_from_slice(b"wOFF");
    out[4..8].copy_from_slice(&ttf[..4]);
    out[12..14].copy_from_slice(&face.table_records.len().to_be_bytes());
    out[16..20].copy_from_slice(&(ttf.len() as u32).to_be_bytes());
    out[21] = 1;
    let mut tables: Vec<_> = face.table_records.into_iter().enumerate().collect();
    tables.sort_unstable_by_key(|(_, row)| row.offset);
    for (i, row) in tables {
        let data = face.table(row.tag).ok_or("Missing font table.")?;
        let offset = u32::try_from(out.len()).map_err(|_| "The font exceeds the WOFF size limit.")?;
        let pos = 44 + 20 * i;
        for (dst, value) in out[pos..pos + 20].as_chunks_mut::<4>().0.iter_mut().zip([row.tag.0, offset, row.length, row.length, row.check_sum]) {
            *dst = value.to_be_bytes();
        }
        out.extend_from_slice(data);
        out.resize(out.len().next_multiple_of(4), 0);
    }
    let size = u32::try_from(out.len()).map_err(|_| "The font exceeds the WOFF size limit.")?;
    out[8..12].copy_from_slice(&size.to_be_bytes());
    Ok(out)
}

fn index(items: &[Vec<u8>]) -> Result<Vec<u8>, String> {
    let mut out = (items.len() as u16).to_be_bytes().to_vec();
    out.push(4);
    let mut offset = 1u32;
    out.extend(offset.to_be_bytes());
    for data in items {
        offset = offset.checked_add(u32::try_from(data.len()).map_err(|_| "Glyph too large.")?).ok_or("CFF index too large.")?;
        out.extend(offset.to_be_bytes());
    }
    for data in items {
        out.extend(data);
    }
    Ok(out)
}

fn cubic_path(path: &BezPath) -> BezPath {
    let mut result = BezPath::new();
    let mut current = Point::ZERO;
    for el in path.iter() {
        match el {
            PathEl::MoveTo(p) => {
                result.move_to(p);
                current = p;
            }
            PathEl::LineTo(p) => {
                result.line_to(p);
                current = p;
            }
            PathEl::QuadTo(c, p) => {
                let curve = QuadBez::new(current, c, p).raise();
                result.curve_to(curve.p1, curve.p2, p);
                current = p;
            }
            PathEl::CurveTo(a, b, p) => {
                result.curve_to(a, b, p);
                current = p;
            }
            PathEl::ClosePath => result.close_path(),
        }
    }
    result
}

fn charstring(path: &BezPath, width: u16) -> Result<Vec<u8>, String> {
    let mut bytes = vec![28];
    bytes.extend(width.to_be_bytes());
    let mut at = [0i16; 2];
    for el in cubic_path(path).iter() {
        let mut delta = |p: Point| {
            for (prev, val) in at.iter_mut().zip([p.x, p.y]) {
                let n = val.round() as i16;
                bytes.push(28);
                bytes.extend((n - *prev).to_be_bytes());
                *prev = n;
            }
        };
        match el {
            PathEl::MoveTo(p) => {
                delta(p);
                bytes.push(21);
            }
            PathEl::LineTo(p) => {
                delta(p);
                bytes.push(5);
            }
            PathEl::CurveTo(a, b, p) => {
                delta(a);
                delta(b);
                delta(p);
                bytes.push(8);
            }
            PathEl::ClosePath => (),
            _ => return Err("Invalid cubic outline.".into()),
        }
    }
    bytes.push(14);
    if bytes.len() > 65535 {
        return Err("Simplify the outline for CFF export.".into());
    }
    Ok(bytes)
}

fn glyph_name(c: char) -> String {
    if c as u32 <= 65535 { format!("uni{:04X}", c as u32) } else { format!("u{:X}", c as u32) }
}

pub(crate) fn cubic_bounds(path: &BezPath) -> Result<Bbox, String> {
    crate::font_design::validate_coordinates(path)?;
    if path.is_empty() || !matches!(path.elements().last(), Some(PathEl::ClosePath)) {
        return Err("Use closed outlines for every glyph.".into());
    }
    let rounded: BezPath = cubic_path(path)
        .iter()
        .map(|el| match el {
            PathEl::MoveTo(p) => PathEl::MoveTo(p.round()),
            PathEl::LineTo(p) => PathEl::LineTo(p.round()),
            PathEl::CurveTo(a, b, p) => PathEl::CurveTo(a.round(), b.round(), p.round()),
            other => other,
        })
        .collect();
    if !crate::font_design::has_fill(&rounded)? {
        return Err("Remove stray points and collapsed contours.".into());
    }
    let b = rounded.bounding_box().expand();
    Ok(Bbox { x_min: b.x0 as i16, y_min: b.y0 as i16, x_max: b.x1 as i16, y_max: b.y1 as i16 })
}

pub(crate) fn cff_data(letters: &Letters, family: &str, bbox: [i16; 4]) -> Result<Vec<u8>, String> {
    let mut missing = Rect::new(50., 0., 550., 700.).to_path(0.1);
    missing.extend(Rect::new(100., 50., 500., 650.).to_path(0.1).reverse_subpaths());
    let mut programs = vec![charstring(&missing, 600)?, charstring(&BezPath::new(), letters.plan.font_metrics.space_advance)?];
    let mut names = Vec::new();
    let mut charset = vec![0, 0, 1];
    for (&ch, (p, w)) in letters.iter() {
        charset.extend((391 + names.len() as u16).to_be_bytes());
        names.push(glyph_name(ch).into_bytes());
        programs.push(charstring(p, *w).map_err(|e| format!("{e}\n{ch}"))?);
    }
    let strings = index(&names)?;
    let chars = index(&programs)?;
    let mut cff = vec![1, 0, 4, 4];
    cff.extend(index(&[format!("{}-Regular", family.replace(' ', "")).into_bytes()])?);
    let top = |offset: i32| {
        let mut dict = Vec::new();
        for n in bbox {
            dict.push(28);
            dict.extend(n.to_be_bytes());
        }
        dict.push(5);
        let start = offset + charset.len() as i32;
        for (val, op) in [(offset, 15), (start, 17), (start + chars.len() as i32, 18)] {
            if op == 18 {
                dict.push(139);
            }
            dict.push(29);
            dict.extend(val.to_be_bytes());
            dict.push(op);
        }
        index(&[dict])
    };
    if chars.len() > i32::MAX as usize / 2 {
        return Err("The CFF data exceeds the size limit.".into());
    }
    let offset = cff.len() + top(0)?.len() + strings.len() + 2;
    cff.extend(top(offset as i32)?);
    cff.extend(strings);
    cff.extend([0, 0]);
    cff.extend(charset);
    cff.extend(chars);
    Ok(cff)
}
fn glif(path: &BezPath) -> String {
    let mut out = String::new();
    let point = |text: &mut String, p: Point, kind: &str| {
        let _ = write!(text, r#"<point x="{}" y="{}"{kind}/>"#, p.x, p.y);
    };
    for el in cubic_path(path).iter() {
        match el {
            PathEl::MoveTo(p) => {
                out.push_str("<contour>");
                point(&mut out, p, r#" type="line""#);
            }
            PathEl::LineTo(p) => point(&mut out, p, r#" type="line""#),
            PathEl::CurveTo(a, b, p) => {
                point(&mut out, a, "");
                point(&mut out, b, "");
                point(&mut out, p, r#" type="curve""#);
            }
            PathEl::ClosePath => out.push_str("</contour>"),
            _ => (),
        }
    }
    out
}

fn ufo_windows_extents(letters: &Letters, ascent: i16, descent: i16) -> (f64, f64) {
    letters.iter().fold((f64::from(ascent), -f64::from(descent)), |(above, below), (_, (path, _))| {
        let bounds = cubic_path(path).control_box();
        (above.max(bounds.y1.ceil()), below.max(-bounds.y0.floor()))
    })
}

fn source(letters: &Letters, family: &str, pairs: &str, format: &str, warnings: &mut Vec<&'static str>) -> Result<Vec<u8>, String> {
    let metrics = letters.plan.font_metrics;
    let (ascent, descent) = metrics.vertical(letters.baseline);
    let space = metrics.space_advance;
    let mut kern = std::collections::BTreeMap::<char, Vec<(char, i16)>>::new();
    for (a, b, n) in crate::font_design::parse_pairs(pairs)? {
        kern.entry(a).or_default().push((b, n));
    }
    let slug = family.replace(' ', "");
    if format == "svg" {
        let descent = -descent;
        let mut heights = String::new();
        for (name, height) in [("cap-height", metrics.cap_height), ("x-height", metrics.x_height)] {
            if let Some(height) = height {
                let _ = write!(heights, r#" {name}="{height}""#);
            }
        }
        let mut svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><defs><font id="font-{slug}-Regular" horiz-adv-x="600"><font-face font-family="{family}" units-per-em="1000" ascent="{ascent}" descent="{descent}"{heights}/><missing-glyph/><glyph unicode=" " glyph-name="space" horiz-adv-x="{space}"/>"#
        );
        for (&ch, (path, width)) in letters.iter() {
            let _ =
                write!(svg, r#"<glyph unicode="&#x{:X};" glyph-name="{}" horiz-adv-x="{width}" d="{}"/>"#, ch as u32, glyph_name(ch), path.to_svg());
        }
        for (left, entries) in kern {
            for (right, value) in entries {
                let _ = write!(svg, r#"<hkern g1="{}" g2="{}" k="{}"/>"#, glyph_name(left), glyph_name(right), -i32::from(value));
            }
        }
        svg.push_str("</font></defs></svg>");
        return Ok(svg.into_bytes());
    }
    let mut files = Vec::new();
    let mut put = |name: &str, text: String| files.push((format!("{slug}.ufo/{name}"), text.into_bytes()));
    let plist = |body: &str| format!(r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0">{body}</plist>"#);
    put("metainfo.plist", plist("<dict><key>formatVersion</key><integer>3</integer></dict>"));
    put("layercontents.plist", plist("<array><array><string>public.default</string><string>glyphs</string></array></array>"));
    let (win_ascent, win_descent) = ufo_windows_extents(letters, ascent, descent);
    let mut vertical_info = String::new();
    for (key, value, warning) in [
        ("openTypeOS2WinAscent", win_ascent, "UFOZ omits Windows ascent above 65,535 font units."),
        ("openTypeOS2WinDescent", win_descent, "UFOZ omits Windows descent above 65,535 font units."),
    ] {
        if value <= f64::from(u16::MAX) {
            let _ = write!(vertical_info, "<key>{key}</key><integer>{}</integer>", value as u16);
        } else {
            warnings.push(warning);
        }
    }
    if metrics.has_typographic_override() {
        vertical_info.push_str("<key>openTypeOS2Selection</key><array><integer>7</integer></array>");
    }
    for (key, value) in [
        ("capHeight", metrics.cap_height),
        ("xHeight", metrics.x_height),
        ("openTypeHheaAscender", Some(ascent)),
        ("openTypeHheaDescender", Some(descent)),
        ("openTypeHheaLineGap", Some(metrics.line_gap)),
        ("openTypeOS2TypoAscender", Some(ascent)),
        ("openTypeOS2TypoDescender", Some(descent)),
        ("openTypeOS2TypoLineGap", Some(metrics.line_gap)),
    ] {
        if let Some(value) = value {
            let _ = write!(vertical_info, "<key>{key}</key><integer>{value}</integer>");
        }
    }
    put(
        "fontinfo.plist",
        plist(&format!(
            "<dict><key>familyName</key><string>{family}</string><key>styleName</key><string>Regular</string><key>unitsPerEm</key><integer>1000</integer><key>ascender</key><integer>{ascent}</integer><key>descender</key><integer>{descent}</integer>{vertical_info}</dict>"
        )),
    );
    put("glyphs/space.glif", format!(r#"<glyph name="space" format="2"><advance width="{space}"/><unicode hex="0020"/></glyph>"#));
    let mut contents = String::from("<dict><key>space</key><string>space.glif</string>");
    for (&ch, (path, width)) in letters.iter() {
        let name = glyph_name(ch);
        let _ = write!(contents, "<key>{name}</key><string>{name}.glif</string>");
        put(
            &format!("glyphs/{name}.glif"),
            format!(
                r#"<glyph name="{name}" format="2"><advance width="{width}"/><unicode hex="{:04X}"/><outline>{}</outline></glyph>"#,
                ch as u32,
                glif(path)
            ),
        );
    }
    contents.push_str("</dict>");
    put("glyphs/contents.plist", plist(&contents));
    let mut values = String::from("<dict>");
    for (left, entries) in kern {
        let _ = write!(values, "<key>{}</key><dict>", glyph_name(left));
        for (right, value) in entries {
            let _ = write!(values, "<key>{}</key><integer>{value}</integer>", glyph_name(right));
        }
        values.push_str("</dict>");
    }
    values.push_str("</dict>");
    put("kerning.plist", plist(&values));
    crate::cmd::fileio::zip::store(&files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_geom::BezPath;
    fn sample() -> Letters {
        let mut p = BezPath::new();
        p.move_to((0., 0.));
        p.curve_to((0., 900.), (550., 900.), (550., 0.));
        p.close_path();
        Letters::from([('A', (p, 600))])
    }
    #[test]
    fn disjoint_rounded_contours_keep_their_fill() -> Result<(), String> {
        let mut path = Rect::new(20., 0., 100., 100.).to_path(0.1);
        path.extend(Rect::new(200., 0., 280.25, 100.).to_path(0.1).reverse_subpaths());
        let letters = Letters::from([('A', (path, 500))]);
        let bytes = export(&letters, "Proof", "", "otf")?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
        let bounds = face.glyph_index('A').and_then(|id| face.glyph_bounding_box(id)).ok_or("Missing A")?;
        assert_eq!((bounds.x_min, bounds.x_max), (20, 280));
        Ok(())
    }

    #[test]
    fn tiny_outlines_fail_after_point_rounding() {
        let mut path = Rect::new(20., 0., 100., 100.).to_path(0.1);
        path.extend(Rect::new(20., 0., 100.25, 100.).to_path(0.1).reverse_subpaths());
        let canceled = Letters::from([('A', (path, 500))]);
        for format in ["ttf", "woff", "woff2"] {
            assert!(export(&canceled, "Proof", "", format).is_err(), "{format}");
        }
        let letters = Letters::from([('A', (Rect::new(10.1, 10.1, 10.4, 10.4).to_path(0.1), 500))]);
        for format in ["ttf", "otf", "woff", "woff2"] {
            assert!(export(&letters, "Proof", "", format).is_err(), "{format}");
        }
    }
    #[test]
    fn kerning_requires_two_mapped_characters() {
        for format in ["ttf", "otf", "woff", "woff2", "svg", "ufoz"] {
            assert!(export(&sample(), "Proof", "A  -20", format).is_err(), "{format}");
        }
    }
    #[test]
    fn sparse_character_map_returns_an_error() {
        let mut letters = sample();
        let glyph = letters[&'A'].clone();
        letters.glyphs = (0..8188).filter_map(|n| char::from_u32(0x3400 + 2 * n)).map(|ch| (ch, glyph.clone())).collect();
        assert!(export(&letters, "Proof", "", "ttf").is_err());
    }
    #[test]
    fn commas_can_be_kerned_on_either_side() -> Result<(), String> {
        let mut letters = sample();
        letters.glyphs.insert(',', letters[&'A'].clone());
        for format in ["otf", "ttf", "svg", "ufoz"] {
            export(&letters, "Proof", "A, -10, ,A -20, ,, 15", format)?;
            for invalid in ["A, 1,", ",A1", "A, 7, A, 8"] {
                assert!(export(&letters, "Proof", invalid, format).is_err());
            }
        }
        Ok(())
    }
    #[test]
    fn collapsed_glyph_cannot_export() {
        let mut path = BezPath::new();
        path.move_to((0., 0.));
        path.line_to((200., 200.));
        path.line_to((400., 400.));
        path.close_path();
        let letters = Letters::from([('A', (path, 500))]);
        for format in ["otf", "ttf", "svg", "ufoz", "woff", "woff2"] {
            assert!(export(&letters, "Proof", "", format).is_err(), "{format}");
        }
    }
    #[test]
    fn font_metrics_export_with_authored_space_and_height() -> Result<(), String> {
        use crate::font_opentype::{Features, FontMetrics};
        let mut letters = sample();
        assert!(serde_json::from_value::<Features>(serde_json::json!({"fontMetrics": [950, -250, 90, 720, 490, 420]})).is_err());
        let font_metrics =
            FontMetrics { ascent: Some(950), descent: Some(-250), line_gap: 90, cap_height: Some(720), x_height: Some(490), space_advance: 420 };
        Features { font_metrics, ..Default::default() }.apply(&mut letters)?;
        for format in ["ttf", "otf"] {
            let bytes = export(&letters, "Metrics", "", format)?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
            assert_eq!((face.ascender(), face.descender(), face.line_gap()), (950, -250, 90));
            assert_eq!(face.capital_height(), Some(720));
            assert_eq!(face.x_height(), Some(490));
            assert_eq!(face.glyph_index(' ').and_then(|id| face.glyph_hor_advance(id)), Some(420));
            assert_eq!(face.glyph_index('\u{a0}'), face.glyph_index(' '));
            let os2 = face.raw_face().table(ttf_parser::Tag::from_bytes(b"OS/2")).ok_or("Missing OS/2 table.")?;
            assert_eq!(os2.get(66..68), Some(&[0, 0xa0][..]));
        }
        assert!(export(&letters, "Metrics", "", "svg").is_err());
        let ufo = export(&letters, "Metrics", "", "ufoz")?;
        let files = crate::cmd::fileio::zip::Archive::open(&ufo, 20).map_err(|error| format!("{error:?}"))?;
        let info = files.read("Metrics.ufo/fontinfo.plist", 8192).map_err(|error| format!("{error:?}"))?.ok_or("Missing font information.")?;
        assert!(String::from_utf8_lossy(&info).contains("<key>openTypeHheaLineGap</key><integer>90</integer>"));
        let zero_ascent = FontMetrics { ascent: Some(0), line_gap: 0, ..font_metrics };
        Features { font_metrics: zero_ascent, ..Default::default() }.apply(&mut letters)?;
        let bytes = export(&letters, "Metrics", "", "ttf")?;
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
        assert_eq!((face.ascender(), face.descender()), (0, -250));
        let svg = String::from_utf8(export(&letters, "Metrics", "", "svg")?).map_err(|error| error.to_string())?;
        assert!(svg.contains(r#"ascent="0" descent="250" cap-height="720" x-height="490""#));
        assert!(svg.contains(r#"glyph-name="space" horiz-adv-x="420""#));
        assert!(Features { font_metrics: FontMetrics { ascent: Some(-1), ..font_metrics }, ..Default::default() }.apply(&mut letters).is_err());
        Ok(())
    }

    #[test]
    fn ufo_metrics_use_the_written_cubic_controls() -> Result<(), String> {
        let mut path = BezPath::new();
        path.move_to((0., 0.));
        path.quad_to((250., 70_000.), (500., 0.));
        path.close_path();
        let letters = Letters::from([('A', (path, 600))]);
        let ufo = export(&letters, "Metrics", "", "ufoz")?;
        let files = crate::cmd::fileio::zip::Archive::open(&ufo, 20).map_err(|error| format!("{error:?}"))?;
        let info = files.read("Metrics.ufo/fontinfo.plist", 8192).map_err(|error| format!("{error:?}"))?.ok_or("Missing font information.")?;
        assert!(String::from_utf8_lossy(&info).contains("<key>openTypeOS2WinAscent</key><integer>46667</integer>"));
        let mut large = BezPath::new();
        large.move_to((0., 0.));
        large.quad_to((250., 110_000.), (500., 0.));
        large.close_path();
        let letters = Letters::from([('A', (large, 600))]);
        let (ufo, warnings) = export_with_warnings(&letters, "Metrics", "", "ufoz")?;
        let files = crate::cmd::fileio::zip::Archive::open(&ufo, 20).map_err(|error| format!("{error:?}"))?;
        let info = files.read("Metrics.ufo/fontinfo.plist", 8192).map_err(|error| format!("{error:?}"))?.ok_or("Missing font information.")?;
        assert!(!String::from_utf8_lossy(&info).contains("openTypeOS2WinAscent"));
        assert_eq!(warnings, ["UFOZ omits Windows ascent above 65,535 font units."]);
        assert!(export(&letters, "Metrics", "", "ufoz").is_err());
        Ok(())
    }

    #[test]
    fn opentype_uses_cubic_charstrings() -> Result<(), String> {
        let bytes = export(&sample(), "Proof", "AA -20", "otf")?;
        assert_eq!(&bytes[..4], b"OTTO");
        let face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
        let id = face.glyph_index('A').ok_or("Missing A")?;
        assert!(face.tables().cff.is_some() && face.tables().glyf.is_none());
        assert_eq!(face.glyph_bounding_box(id).map(|b| b.y_max), Some(900));
        Ok(())
    }
    #[test]
    fn web_and_source_formats_preserve_glyphs() -> Result<(), String> {
        let bytes = |ext| export(&sample(), "Proof", "AA -20", ext);
        assert_eq!(&bytes("woff")?[..4], b"wOFF");
        let svg = String::from_utf8(bytes("svg")?).map_err(|e| e.to_string())?;
        assert!(svg.contains("<glyph ") && svg.contains("<hkern "));
        assert!(svg.contains(r#"descent="200""#));
        let data = bytes("ufoz")?;
        let files = crate::cmd::fileio::zip::Archive::open(&data, 20).map_err(|e| format!("{e:?}"))?;
        assert!(files.contains("Proof.ufo/glyphs/uni0041.glif"));
        assert!(bytes("bogus").is_err());
        Ok(())
    }
}
