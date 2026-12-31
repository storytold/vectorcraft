//! The font file formats: each compiled or source format from one design.

use crate::design::{Letters, compile};

use craft_geom::{BezPath, PathEl, Point, Rect, Shape, kurbo::QuadBez};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use write_fonts::tables::glyf::Bbox;

impl Letters {
    /// Checks that the known `format` keeps the features of this font. It does not check the name of the format.
    pub fn check_format(&self, format: &str) -> Result<(), String> {
        self.plan.anchors.validate_export()?;
        if format == "svg" && !self.named_glyphs.is_empty() {
            return Err("Choose a font format other than SVG to preserve named glyphs.".into());
        }
        match format {
            "svg" | "ufoz" if self.plan.anchors.positions_marks() => Err("Use a binary font format to preserve mark positioning.".into()),
            "svg" if self.plan.font_metrics.line_gap != 0 => Err("Set line gap to zero or choose a font format that stores line gap.".into()),
            "svg" if self.plan.vertical_writing.as_ref().is_some_and(|vertical| vertical.line_gap != 0) => {
                Err("Set vertical line gap to zero or choose a font format that stores it.".into())
            }
            "svg" | "ufoz" if !self.plan.is_empty() => Err("Use a binary font format to preserve OpenType features.".into()),
            _ => Ok(()),
        }
    }
}

/// The font file in `format`, as [`export_with_warnings`] writes it. A warning is an error here.
pub fn export(letters: &Letters, family: &str, pairs: &str, format: &str) -> Result<Vec<u8>, String> {
    export_at(letters, family, pairs, format, vectorcraft_doc::metadata::output_time())
}

/// [`export`] with `timestamp`, in seconds since the Unix epoch, as the font's dates.
pub fn export_at(letters: &Letters, family: &str, pairs: &str, format: &str, timestamp: Option<i64>) -> Result<Vec<u8>, String> {
    let (bytes, warnings) = export_with_warnings_at(letters, family, pairs, format, timestamp)?;
    if let Some(warning) = warnings.first() {
        return Err((*warning).to_owned());
    }
    Ok(bytes)
}

/// The font that a proof or a preview is drawn from: the TTF file without the SVG glyphs, which proofs do not read.
pub fn proof_font(letters: &Letters, family: &str, pairs: &str) -> Result<Vec<u8>, String> {
    check_glyphs(letters, "ttf")?;
    crate::design::compile_proof(letters, family.trim(), pairs)
}

/// Checks that `format` keeps the features of this font and that every glyph is filled.
fn check_glyphs(letters: &Letters, format: &str) -> Result<(), String> {
    letters.check_format(format)?;
    letters.iter().try_for_each(|(ch, (path, _))| check_filled(ch, path))?;
    letters.named_glyphs.iter().try_for_each(|(name, (path, _))| check_filled(name, path))
}

/// Checks that the outline `path` of the glyph `name` is filled.
fn check_filled(name: impl std::fmt::Display, path: &BezPath) -> Result<(), String> {
    if !path.is_finite() || (path.area() == 0. && !crate::design::has_fill(path).map_err(|error| format!("{error}\n{name}"))?) {
        return Err(crate::design::empty_glyph(name));
    }
    Ok(())
}

/// The font file in `format`, with a warning for the metrics and the localized names that the format cannot hold and
/// that were left out. A font feature that the format would lose is an error.
pub fn export_with_warnings(letters: &Letters, family: &str, pairs: &str, format: &str) -> Result<(Vec<u8>, Vec<&'static str>), String> {
    export_with_warnings_at(letters, family, pairs, format, vectorcraft_doc::metadata::output_time())
}

/// [`export_with_warnings`] with `timestamp`, in seconds since the Unix epoch, as the font's dates.
/// Without one they are the Unix epoch.
pub fn export_with_warnings_at(
    letters: &Letters,
    family: &str,
    pairs: &str,
    format: &str,
    timestamp: Option<i64>,
) -> Result<(Vec<u8>, Vec<&'static str>), String> {
    check_glyphs(letters, format)?;
    let family = family.trim();
    let mut warnings = Vec::new();
    let bytes = match format {
        "ttf" => compile(letters, family, pairs, timestamp),
        "woff2" => crate::design::compile_woff2(letters, family, pairs, timestamp),
        "woff" => woff(&compile(letters, family, pairs, timestamp)?, letters.plan.metadata.version_parts()?),
        "otf" if !letters.plan.is_variable() && letters.len() + letters.named_glyphs.len() > 64609 => {
            Err("Use at most 64,609 mapped glyphs for OTF export.".into())
        }
        "otf" => crate::design::compile_otf(letters, family, pairs, timestamp),
        "svg" | "ufoz" => {
            crate::design::validate_settings(letters, family, pairs)?;
            source(letters, family, pairs, format, &mut warnings)
        }
        _ => Err("Unknown font format.".into()),
    }?;
    Ok((bytes, warnings))
}

/// A compiled TTF with the WOFF2 and WOFF files that the `woff2` and `woff` formats write.
pub struct WebFonts {
    /// The compiled TrueType file.
    pub ttf: Vec<u8>,
    /// The WOFF2 file, which is compiled on its own.
    pub woff2: Vec<u8>,
    /// `ttf` wrapped as WOFF.
    pub woff: Vec<u8>,
}

/// Compiles the TTF once and wraps it as WOFF, and compiles the WOFF2 file.
pub fn web_fonts(letters: &Letters, family: &str, pairs: &str, timestamp: Option<i64>) -> Result<WebFonts, String> {
    let ttf = export_at(letters, family, pairs, "ttf", timestamp)?;
    let woff = woff(&ttf, letters.plan.metadata.version_parts()?)?;
    let woff2 = crate::design::compile_woff2(letters, family.trim(), pairs, timestamp)?;
    Ok(WebFonts { ttf, woff2, woff })
}

fn woff(ttf: &[u8], (major, minor): (u16, u16)) -> Result<Vec<u8>, String> {
    let face = ttf_parser::RawFace::parse(ttf, 0).map_err(|e| e.to_string())?;
    let mut out = vec![0; 44 + 20 * usize::from(face.table_records.len())];
    out[..4].copy_from_slice(b"wOFF");
    out[4..8].copy_from_slice(&ttf[..4]);
    out[12..14].copy_from_slice(&face.table_records.len().to_be_bytes());
    out[16..20].copy_from_slice(&(ttf.len() as u32).to_be_bytes());
    out[20..22].copy_from_slice(&major.to_be_bytes());
    out[22..24].copy_from_slice(&minor.to_be_bytes());
    let mut tables: Vec<_> = face.table_records.into_iter().enumerate().collect();
    tables.sort_unstable_by_key(|(_, row)| row.offset);
    for (i, row) in tables {
        let data = face.table(row.tag).ok_or("Missing font table.")?;
        let offset = u32::try_from(out.len()).map_err(|_| "The font exceeds the WOFF size limit.")?;
        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        let compressed = std::io::Write::write_all(&mut encoder, data).and_then(|()| encoder.finish()).map_err(|error| error.to_string())?;
        // A table with two equal lengths is not compressed (<https://www.w3.org/TR/WOFF/#TableDirectory>).
        let (stored, length) = match u32::try_from(compressed.len()) {
            Ok(length) if length < row.length => (compressed.as_slice(), length),
            _ => (data, row.length),
        };
        let pos = 44 + 20 * i;
        for (dst, value) in out[pos..pos + 20].as_chunks_mut::<4>().0.iter_mut().zip([row.tag.0, offset, length, row.length, row.check_sum]) {
            *dst = value.to_be_bytes();
        }
        out.extend_from_slice(stored);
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
    for el in path.iter() {
        let mut delta = |p: Point| {
            for (prev, val) in at.iter_mut().zip([p.x, p.y]) {
                let n = val as i16;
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

pub(crate) fn glyph_name(c: char) -> String {
    if c as u32 <= 65535 { format!("uni{:04X}", c as u32) } else { format!("u{:X}", c as u32) }
}

fn rounded_cubic(path: &BezPath) -> Result<BezPath, String> {
    crate::design::validate_coordinates(path)?;
    if path.is_empty() || !matches!(path.elements().last(), Some(PathEl::ClosePath)) {
        return Err("Use closed outlines for every glyph.".into());
    }
    Ok(cubic_path(path)
        .iter()
        .map(|el| match el {
            PathEl::MoveTo(p) => PathEl::MoveTo(p.round()),
            PathEl::LineTo(p) => PathEl::LineTo(p.round()),
            PathEl::CurveTo(a, b, p) => PathEl::CurveTo(a.round(), b.round(), p.round()),
            other => other,
        })
        .collect())
}

/// The bounds of `path` with its points rounded to font units.
pub fn cubic_bounds(path: &BezPath) -> Result<Bbox, String> {
    cubic_outline_and_bounds(path).map(|(_, bounds)| bounds)
}

/// `path` as cubic curves with its points rounded to font units, and its bounds.
pub fn cubic_outline_and_bounds(path: &BezPath) -> Result<(BezPath, Bbox), String> {
    let outline = rounded_cubic(path)?;
    let bounds = measured_cubic_bounds(&outline)?;
    Ok((outline, bounds))
}

pub(crate) fn transformed_cubic_outline_and_bounds(default: &BezPath, transformed: &BezPath) -> Result<(BezPath, Bbox), String> {
    let rounded = rounded_cubic(transformed)?;
    let mut outline = BezPath::new();
    for (index, ((original, unrounded), contour)) in default.subpaths().zip(transformed.subpaths()).zip(rounded.subpaths()).enumerate() {
        let area = original.area();
        let keeps_winding = |points: &[PathEl]| area == 0. || (area * points.area() > 0.);
        let has_fill = |points: &[PathEl]| crate::design::has_fill(&BezPath::from_vec(points.to_vec()));
        if keeps_winding(contour) && (contour.area() != 0. || !has_fill(original)? || has_fill(contour)?) {
            outline.extend(contour.iter().copied());
            continue;
        }
        // A different rounding phase can retain a contour's fill and winding.
        let unrounded = BezPath::from_vec(unrounded.to_vec());
        let recovered = cubic_rounding_phases(&unrounded)
            .take(32)
            .find_map(|phase| {
                let (outline, _) = cubic_outline_and_bounds(&(craft_geom::Affine::translate((phase, 0.)) * &unrounded)).ok()?;
                if !keeps_winding(outline.elements()) {
                    return None;
                }
                let trial: BezPath = transformed
                    .subpaths()
                    .zip(rounded.subpaths())
                    .enumerate()
                    .flat_map(|(i, (source, target))| {
                        let area = target.area();
                        if i == index {
                            outline.elements()
                        } else if area == 0. || area * source.area() < 0. {
                            source
                        } else {
                            target
                        }
                    })
                    .copied()
                    .collect();
                check_cubic_topology(transformed, &trial).ok()?;
                Some(outline)
            })
            .ok_or("A variable OTF contour cannot preserve its fill or winding on the font grid.")?;
        outline.extend(recovered.iter());
    }
    check_cubic_topology(default, &outline)?;
    let bounds = measured_cubic_bounds(&outline)?;
    Ok((outline, bounds))
}

pub(crate) fn check_cubic_topology(before: &BezPath, after: &BezPath) -> Result<(), String> {
    use craft_geom::{FillRule, PathData};

    if before == after {
        return Ok(());
    }
    let winding_counts = |path: &BezPath| {
        let shape = craft_pathops::try_normalize(&PathData::from_bezpath(path), FillRule::NonZero)
            .map_err(|error| format!("The variable OTF contours could not be checked.\n{error}"))?;
        Ok::<_, String>(shape.to_bezpath().subpaths().fold([0, 0], |mut counts, contour| {
            let area = contour.area();
            if area != 0. {
                counts[usize::from(area < 0.)] += 1;
            }
            counts
        }))
    };
    let changed = || "A variable OTF contour cannot preserve its fill or winding on the font grid.".to_owned();
    // Normalizing orients every fill the same way, so the drawn directions are compared first.
    if crate::design::contours_reverse(before, after)? || winding_counts(before)? != winding_counts(after)? {
        return Err(changed());
    }
    for (before, after) in before.subpaths().zip(after.subpaths()) {
        if before != after && winding_counts(&BezPath::from_vec(before.to_vec()))? != winding_counts(&BezPath::from_vec(after.to_vec()))? {
            return Err(changed());
        }
    }
    Ok(())
}

fn cubic_rounding_phases(path: &BezPath) -> impl Iterator<Item = f64> {
    let mut edges = vec![-0.5, 0., 0.5];
    for element in path.iter() {
        let mut edge = |p: Point| edges.push((-p.x).rem_euclid(1.) - 0.5);
        match element {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => edge(p),
            PathEl::CurveTo(a, b, p) => {
                edge(a);
                edge(b);
                edge(p);
            }
            PathEl::QuadTo(a, p) => {
                edge(a);
                edge(p);
            }
            PathEl::ClosePath => {}
        }
    }
    edges.sort_unstable_by(f64::total_cmp);
    edges.dedup();
    let mut phases: Vec<_> = edges.windows(2).map(|pair| f64::midpoint(pair[0], pair[1])).collect();
    phases.extend(edges);
    phases.sort_by(|a, b| a.abs().total_cmp(&b.abs()));
    phases.into_iter().filter(|phase| *phase != 0.)
}

fn measured_cubic_bounds(path: &BezPath) -> Result<Bbox, String> {
    if !crate::design::has_fill(path)? {
        return Err(crate::design::COLLAPSED.into());
    }
    let b = path.bounding_box().expand();
    Ok(Bbox { x_min: b.x0 as i16, y_min: b.y0 as i16, x_max: b.x1 as i16, y_max: b.y1 as i16 })
}

/// `path` moved `offset` units sideways.
pub fn position_outline(path: &BezPath, offset: i32) -> Result<std::borrow::Cow<'_, BezPath>, String> {
    if offset == 0 {
        return Ok(std::borrow::Cow::Borrowed(path));
    }
    let path = craft_geom::Affine::translate((f64::from(offset), 0.)) * path;
    crate::design::validate_coordinates(&path)?;
    Ok(std::borrow::Cow::Owned(path))
}

/// The bounds and the CFF program of a glyph moved `offset` units sideways.
pub fn cff_glyph(path: &BezPath, width: u16, offset: i32) -> Result<(Bbox, Vec<u8>), String> {
    let (positioned, bounds) = positioned_cubic_outline(path, offset)?;
    Ok((bounds, charstring(&positioned, width)?))
}

pub(crate) fn positioned_cubic_outline(path: &BezPath, offset: i32) -> Result<(BezPath, Bbox), String> {
    // Quantize before translating so crossing the origin preserves the glyph's width.
    let rounded = rounded_cubic(path)?;
    let positioned = if offset == 0 { rounded } else { position_outline(&rounded, offset)?.into_owned() };
    let bounds = measured_cubic_bounds(&positioned)?;
    Ok((positioned, bounds))
}

pub(crate) fn cff_data(glyphs: Vec<(String, Vec<u8>)>, family: &str, bbox: [i16; 4], letters: &Letters) -> Result<Vec<u8>, String> {
    let mut missing = Rect::new(50., 0., 550., 700.).to_path(0.1);
    missing.extend(Rect::new(100., 50., 500., 650.).to_path(0.1).reverse_subpaths());
    let mut programs = vec![charstring(&missing, 600)?, charstring(&BezPath::new(), letters.plan.font_metrics.space_advance)?];
    let mut names = Vec::new();
    let mut charset = vec![0, 0, 1];
    for (name, program) in glyphs {
        charset.extend((391 + names.len() as u16).to_be_bytes());
        names.push(name.into_bytes());
        programs.push(program);
    }
    let strings = index(&names)?;
    let chars = index(&programs)?;
    let mut cff = vec![1, 0, 4, 4];
    cff.extend(index(&[format!("{}-{}", family.replace(' ', ""), letters.plan.style.label().replace(' ', "")).into_bytes()])?);
    let top = |offset: i32| {
        let mut dict = Vec::new();
        if letters.plan.italic_angle != 0 {
            dict.extend([(i16::from(letters.plan.italic_angle) + 139) as u8, 12, 2]);
        }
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
    let outlines = letters.values().chain(letters.named_glyphs.values());
    outlines.fold((f64::from(ascent), -f64::from(descent)), |(above, below), (path, _)| {
        let bounds = cubic_path(path).control_box();
        (above.max(bounds.y1.ceil()), below.max(-bounds.y0.floor()))
    })
}

/// Taken UFO filenames and the next suffix to try per stem, keyed in lower case.
#[derive(Default)]
struct UfoGlyphFiles {
    taken: HashSet<String>,
    next_suffix: HashMap<String, usize>,
}

/// The file of the glyph `name` by the UFO 3 naming convention.
fn ufo_glyph_file(name: &str, files: &mut UfoGlyphFiles) -> String {
    let mut base = String::with_capacity(name.len() + 1);
    for (index, ch) in name.chars().enumerate() {
        match ch {
            '.' if index == 0 => base.push('_'),
            'A'..='Z' => base.extend([ch, '_']),
            'a'..='z' | '0'..='9' | '.' | '_' | '-' => base.push(ch),
            _ => base.push('_'),
        }
    }
    let base = base.split('.').map(|part| if is_device_name(part) { format!("_{part}") } else { part.to_owned() }).collect::<Vec<_>>().join(".");
    let file = format!("{base}.glif");
    if files.taken.insert(file.to_ascii_lowercase()) {
        return file;
    }
    let next = files.next_suffix.entry(base.to_ascii_lowercase()).or_insert(1);
    loop {
        let file = format!("{base}{:015}.glif", *next);
        *next += 1;
        if files.taken.insert(file.to_ascii_lowercase()) {
            return file;
        }
    }
}

/// Whether Windows keeps the file name `part` for a device.
fn is_device_name(part: &str) -> bool {
    let part = part.to_ascii_lowercase();
    let port = |start: &str| part.strip_prefix(start).is_some_and(|number: &str| matches!(number.as_bytes(), [b'1'..=b'9']));
    matches!(part.as_str(), "con" | "prn" | "aux" | "nul" | "clock$") || port("com") || port("lpt")
}

/// The localized names as `openTypeNameRecords` of a UFO, which has a number for each language and no language tags.
fn ufo_name_records(metadata: &crate::metadata::FontMetadata, warnings: &mut Vec<&'static str>) -> String {
    let mut records = String::new();
    let mut left_out = false;
    for name in &metadata.localized_names {
        let Some(language) = name.windows_language_id() else {
            left_out = true;
            continue;
        };
        let encoding = if crate::metadata::is_supplementary(&name.text) { 10 } else { 1 };
        let id = name.field.name_id();
        let text = vectorcraft_svg::xml_escape(&name.text).replace('\r', "&#13;");
        let _ = write!(
            records,
            "<dict><key>nameID</key><integer>{id}</integer><key>platformID</key><integer>3</integer><key>encodingID</key><integer>{encoding}</integer><key>languageID</key><integer>{language}</integer><key>string</key><string>{text}</string></dict>"
        );
    }
    if left_out {
        warnings.push("UFOZ omits localized names in languages without a Windows language ID.");
    }
    if records.is_empty() { records } else { format!("<key>openTypeNameRecords</key><array>{records}</array>") }
}

fn source(letters: &Letters, family: &str, pairs: &str, format: &str, warnings: &mut Vec<&'static str>) -> Result<Vec<u8>, String> {
    let metrics = letters.plan.font_metrics;
    let (ascent, descent) = metrics.vertical(letters.baseline);
    let space = metrics.space_advance;
    let mut kern = std::collections::BTreeMap::<char, Vec<(char, i16)>>::new();
    let mut individual = std::collections::BTreeSet::new();
    for (a, b, n) in crate::design::parse_pairs(pairs)? {
        kern.entry(a).or_default().push((b, n));
        individual.insert((a, b));
    }
    let classes = &letters.plan.kerning_classes;
    let slug = family.replace(' ', "");
    let style = letters.plan.style.label();
    let angle = letters.plan.italic_angle;
    let weight = if letters.plan.style.bold() { 700 } else { 400 };
    let style_map = style.to_ascii_lowercase();
    let metadata = &letters.plan.metadata;
    let (major, minor) = metadata.version_parts()?;
    // The vertical advance and origin of a character or of a glyph without one, when the font has vertical metrics.
    let vertical = |character: Option<char>, width: u16, path: Option<&BezPath>| -> Result<Option<(u16, i16)>, String> {
        let Some(settings) = &letters.plan.vertical_writing else { return Ok(None) };
        let top = character.zip(path).map_or(Ok(None), |(ch, path)| settings.own_top(ch, path))?;
        settings.place(letters.baseline, crate::vertical::Measured { character, width, bounds: None, top }).map(Some)
    };
    if format == "svg" {
        let vertical = |ch: char, width: u16, path: Option<&BezPath>| -> Result<String, String> {
            Ok(vertical(Some(ch), width, path)?.map_or_else(String::new, |(advance, origin)| {
                format!(r#" vert-origin-x="{}" vert-origin-y="{origin}" vert-adv-y="{advance}""#, f64::from(width) / 2.)
            }))
        };
        let descent = -descent;
        let mut heights = String::new();
        for (name, height) in [("cap-height", metrics.cap_height), ("x-height", metrics.x_height)] {
            if let Some(height) = height {
                let _ = write!(heights, r#" {name}="{height}""#);
            }
        }
        let metadata = if metadata.is_empty() {
            String::new()
        } else {
            let mut resolved = metadata.clone();
            resolved.version = format!("{major}.{minor:03}");
            let json = serde_json::to_string(&resolved).map_err(|e| e.to_string())?;
            format!("<metadata id=\"font-metadata\">{}</metadata>", vectorcraft_svg::xml_escape(&json))
        };
        let mut svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg">{metadata}<defs><font id="font-{slug}-{}" horiz-adv-x="600"><font-face font-family="{family}" font-weight="{}" font-style="{}" slope="{angle}" units-per-em="1000" ascent="{ascent}" descent="{descent}"{heights}/><missing-glyph/><glyph unicode=" " glyph-name="space" horiz-adv-x="{space}"{}/>"#,
            style.replace(' ', ""),
            if letters.plan.style.bold() { "bold" } else { "normal" },
            if letters.plan.style.italic() { "italic" } else { "normal" },
            vertical(' ', space, None)?,
        );
        for (&ch, (path, width)) in letters.iter() {
            let path = position_outline(path, letters.plan.bearing_offset(ch))?;
            let _ = write!(
                svg,
                r#"<glyph unicode="&#x{:X};" glyph-name="{}" horiz-adv-x="{width}"{} d="{}"/>"#,
                ch as u32,
                glyph_name(ch),
                vertical(ch, *width, Some(&path))?,
                path.to_svg()
            );
        }
        for (left, entries) in kern {
            for (right, value) in entries {
                let _ = write!(svg, r#"<hkern g1="{}" g2="{}" k="{}"/>"#, glyph_name(left), glyph_name(right), -i32::from(value));
            }
        }
        // SVG names no order for elements that share a pair, so a class pair leaves the individual pairs out.
        let names = |glyphs: Vec<char>| glyphs.into_iter().map(glyph_name).collect::<Vec<_>>().join(",");
        for (left, right, value) in classes.pairs_without(&individual)? {
            let _ = write!(svg, r#"<hkern g1="{}" g2="{}" k="{}"/>"#, names(left), names(right), -i32::from(value));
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
    if let Some(settings) = &letters.plan.vertical_writing {
        for (key, value) in [
            ("openTypeVheaVertTypoAscender", crate::vertical::ASCENDER),
            ("openTypeVheaVertTypoDescender", -crate::vertical::ASCENDER),
            ("openTypeVheaVertTypoLineGap", settings.line_gap),
        ] {
            let _ = write!(vertical_info, "<key>{key}</key><integer>{value}</integer>");
        }
    }
    // A glyph's vertical advance is an attribute of its advance element, and its origin is in its own property list.
    let vertical = |character: Option<char>, width: u16, path: Option<&BezPath>| -> Result<(String, String), String> {
        Ok(vertical(character, width, path)?.map_or_else(Default::default, |(advance, origin)| {
            let origin = format!("<lib><dict><key>public.verticalOrigin</key><integer>{origin}</integer></dict></lib>");
            (format!(r#" height="{advance}""#), origin)
        }))
    };
    let mut properties = format!("<key>versionMajor</key><integer>{major}</integer><key>versionMinor</key><integer>{minor}</integer>");
    for (_, key, value) in metadata.fields().filter(|(_, _, value)| !value.is_empty()) {
        let value = vectorcraft_svg::xml_escape(value).replace('\r', "&#13;");
        let _ = write!(properties, "<key>{key}</key><string>{value}</string>");
    }
    if metadata.fs_type != 0 {
        let bits = (0..16).filter(|bit| metadata.fs_type & (1 << bit) != 0).map(|bit| format!("<integer>{bit}</integer>")).collect::<String>();
        let _ = write!(properties, "<key>openTypeOS2Type</key><array>{bits}</array>");
    }
    properties.push_str(&ufo_name_records(metadata, warnings));
    put(
        "fontinfo.plist",
        plist(&format!(
            "<dict><key>familyName</key><string>{family}</string><key>styleName</key><string>{style}</string><key>styleMapFamilyName</key><string>{family}</string><key>styleMapStyleName</key><string>{style_map}</string><key>openTypeOS2WeightClass</key><integer>{weight}</integer><key>italicAngle</key><integer>{angle}</integer><key>unitsPerEm</key><integer>1000</integer><key>ascender</key><integer>{ascent}</integer><key>descender</key><integer>{descent}</integer>{vertical_info}{properties}</dict>"
        )),
    );
    let (height, origin) = vertical(Some(' '), space, None)?;
    put("glyphs/space.glif", format!(r#"<glyph name="space" format="2"><advance width="{space}"{height}/><unicode hex="0020"/>{origin}</glyph>"#));
    let mut contents = String::from("<dict><key>space</key><string>space.glif</string>");
    let mut order = String::from("<string>space</string>");
    let mut glyph_files = UfoGlyphFiles::default();
    glyph_files.taken.insert("space.glif".to_owned());
    for (&ch, (path, width)) in letters.iter() {
        let path = position_outline(path, letters.plan.bearing_offset(ch))?;
        let name = glyph_name(ch);
        let _ = write!(contents, "<key>{name}</key><string>{name}.glif</string>");
        let _ = write!(order, "<string>{name}</string>");
        glyph_files.taken.insert(format!("{name}.glif").to_ascii_lowercase());
        let (height, origin) = vertical(Some(ch), *width, Some(&path))?;
        put(
            &format!("glyphs/{name}.glif"),
            format!(
                r#"<glyph name="{name}" format="2"><advance width="{width}"{height}/><unicode hex="{:04X}"/><outline>{}</outline>{origin}</glyph>"#,
                ch as u32,
                glif(&path)
            ),
        );
    }
    for (name, (path, width)) in &letters.named_glyphs {
        let file = ufo_glyph_file(name, &mut glyph_files);
        let name = vectorcraft_svg::xml_escape(name);
        let _ = write!(contents, "<key>{name}</key><string>{file}</string>");
        let _ = write!(order, "<string>{name}</string>");
        let (height, origin) = vertical(None, *width, Some(path))?;
        put(
            &format!("glyphs/{file}"),
            format!(r#"<glyph name="{name}" format="2"><advance width="{width}"{height}/><outline>{}</outline>{origin}</glyph>"#, glif(path)),
        );
    }
    contents.push_str("</dict>");
    put("glyphs/contents.plist", plist(&contents));
    put("lib.plist", plist(&format!("<dict><key>public.glyphOrder</key><array>{order}</array></dict>")));
    let mut values = String::from("<dict>");
    for (left, entries) in kern {
        let _ = write!(values, "<key>{}</key><dict>", glyph_name(left));
        for (right, value) in entries {
            let _ = write!(values, "<key>{}</key><integer>{value}</integer>", glyph_name(right));
        }
        values.push_str("</dict>");
    }
    // A pair of two glyphs comes before a pair of groups.
    let (class_pairs, groups) = ufo_kerning_classes(classes);
    values.push_str(&class_pairs);
    values.push_str("</dict>");
    put("kerning.plist", plist(&values));
    if !classes.is_empty() {
        put("groups.plist", plist(&groups));
    }
    vectorcraft_zip::store(&files)
}

/// The entries of `classes` for the kerning of a UFO, and the dictionary of its groups. The prefix of a group makes it a
/// kerning class.
fn ufo_kerning_classes(classes: &crate::kerning::KerningClasses) -> (String, String) {
    let group = |side: u8, name: &str| format!("public.kern{side}.{}", vectorcraft_svg::xml_escape(name));
    let mut class_pairs = std::collections::BTreeMap::<&str, Vec<(&str, i16)>>::new();
    for pair in &classes.pairs {
        class_pairs.entry(pair.left.as_str()).or_default().push((pair.right.as_str(), pair.amount));
    }
    let mut values = String::new();
    for (left, entries) in class_pairs {
        let _ = write!(values, "<key>{}</key><dict>", group(1, left));
        for (right, value) in entries {
            let _ = write!(values, "<key>{}</key><integer>{value}</integer>", group(2, right));
        }
        values.push_str("</dict>");
    }
    let mut groups = String::from("<dict>");
    for (side, classes) in [(1, &classes.left), (2, &classes.right)] {
        for class in classes {
            let _ = write!(groups, "<key>{}</key><array>", group(side, &class.name));
            for ch in class.glyphs.iter().flat_map(|glyph| glyph.chars()) {
                let _ = write!(groups, "<string>{}</string>", glyph_name(ch));
            }
            groups.push_str("</array>");
        }
    }
    groups.push_str("</dict>");
    (values, groups)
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
    fn authored_metadata_is_written_to_binary_and_source_fonts() -> Result<(), String> {
        use crate::{metadata::FontMetadata, opentype::Features};
        let mut letters = sample();
        let metadata = FontMetadata {
            version: "2.125".into(),
            designer: "A & Б".into(),
            license: "Use <conditionally>\r\nWith permission. 🖋".into(),
            ..Default::default()
        };
        Features { metadata, ..Default::default() }.apply(&mut letters)?;
        for format in ["ttf", "otf"] {
            let bytes = export(&letters, "Proof", "", format)?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
            let name = |id| face.names().into_iter().find(|record| record.name_id == id).and_then(|record| record.to_string());
            assert_eq!(name(5).as_deref(), Some("Version 2.125"));
            assert_eq!(name(9).as_deref(), Some("A & Б"));
            assert_eq!(name(13).as_deref(), Some("Use <conditionally>\r\nWith permission. 🖋"));
            let head = face.raw_face().table(ttf_parser::Tag::from_bytes(b"head")).ok_or("Missing head table")?;
            assert_eq!(head.get(4..8), Some(&[0, 2, 32, 0][..]));
        }
        for (format, offset) in [("woff", 20), ("woff2", 24)] {
            let bytes = export(&letters, "Proof", "", format)?;
            assert_eq!(&bytes[offset..offset + 4], &[0, 2, 0, 125]);
        }
        let svg = String::from_utf8(export(&letters, "Proof", "", "svg")?).map_err(|e| e.to_string())?;
        assert!(svg.contains("Use &lt;conditionally&gt;"));
        let ufoz = export(&letters, "Proof", "", "ufoz")?;
        let files = vectorcraft_zip::Archive::open(&ufoz, 20).map_err(|e| format!("{e:?}"))?;
        let info = files.read("Proof.ufo/fontinfo.plist", 8192).map_err(|e| format!("{e:?}"))?.ok_or("Missing font information")?;
        let info = String::from_utf8(info).map_err(|e| e.to_string())?;
        assert!(info.contains("<key>versionMinor</key><integer>125</integer>"));
        assert!(info.contains("<key>openTypeNameDesigner</key><string>A &amp; Б</string>"));
        let plist = craft_xml::Options::default().strict().parse(info.as_bytes()).map_err(|e| e.to_string())?;
        assert!(
            plist.descendants().any(|item| item.is(craft_xml::Local("string")) && item.deep_text() == "Use <conditionally>\r\nWith permission. 🖋")
        );
        assert!(FontMetadata { version: "1.0001".into(), ..Default::default() }.validate().is_err());
        assert!(serde_json::from_value::<Features>(serde_json::json!({"metadata": ["2.125"]})).is_err());
        assert!(FontMetadata { vendor_url: "example.com".into(), ..Default::default() }.validate().is_err());
        assert!(FontMetadata { vendor_url: "https://example.com:abc".into(), ..Default::default() }.validate().is_err());
        assert!(FontMetadata { vendor_url: "https:example.com/path://item".into(), ..Default::default() }.validate().is_err());
        assert!(FontMetadata { vendor_url: "https://example.com/license%ZZ".into(), ..Default::default() }.validate().is_err());
        assert!(FontMetadata { vendor_url: "https://example.com/<license>".into(), ..Default::default() }.validate().is_err());
        assert!(FontMetadata { vendor_url: "https://256.256.256.256/".into(), ..Default::default() }.validate().is_err());
        assert!(FontMetadata { designer_url: "https://example.com:8443/@designer".into(), ..Default::default() }.validate().is_ok());
        Ok(())
    }

    #[test]
    fn localized_names_are_written_beside_the_us_english_names() -> Result<(), String> {
        use crate::{
            metadata::{FontMetadata, LocalizedField, LocalizedName},
            opentype::Features,
        };
        use skrifa::{FontRef, MetadataProvider as _, raw::TableProvider as _, string::StringId};
        let names = [
            ("de-DE", LocalizedField::Family, "Plakat"),
            ("ja-JP", LocalizedField::Family, "𠮷書体"),
            ("fr-FR", LocalizedField::License, "Sous <licence>"),
            ("eo", LocalizedField::Style, "Regula"),
        ];
        let localized_names = names.map(|(language, field, text)| LocalizedName { language: language.into(), field, text: text.into() }).to_vec();
        let mut letters = sample();
        Features { metadata: FontMetadata { localized_names, ..Default::default() }, ..Default::default() }.apply(&mut letters)?;
        for format in ["ttf", "otf"] {
            let bytes = export(&letters, "Proof", "", format)?;
            let font = FontRef::new(&bytes).map_err(|error| error.to_string())?;
            for (language, field, text) in names {
                let id = StringId::new(field.name_id());
                let written = font.localized_strings(id).find(|name| name.language() == Some(language)).map(|name| name.to_string());
                assert_eq!(written.as_deref(), Some(text), "{format} {language}");
            }
            let family = font.localized_strings(StringId::new(LocalizedField::Family.name_id())).english_or_first();
            assert_eq!(family.map(|name| name.to_string()).as_deref(), Some("Proof"), "{format}");
            let cmap = font.cmap().map_err(|error| error.to_string())?;
            assert!(
                cmap.encoding_records().iter().any(|record| (record.platform_id() as u16, record.encoding_id()) == (3, 10)),
                "a name outside of the basic plane needs a full Unicode mapping"
            );
        }

        let svg = String::from_utf8(export(&letters, "Proof", "", "svg")?).map_err(|error| error.to_string())?;
        assert!(svg.contains("localizedNames") && svg.contains("Sous &lt;licence&gt;"));

        let (ufoz, warnings) = export_with_warnings(&letters, "Proof", "", "ufoz")?;
        assert_eq!(warnings, ["UFOZ omits localized names in languages without a Windows language ID."]);
        let files = vectorcraft_zip::Archive::open(&ufoz, 20).map_err(|error| format!("{error:?}"))?;
        let info = files.read("Proof.ufo/fontinfo.plist", 8192).map_err(|error| format!("{error:?}"))?.ok_or("Missing font information")?;
        let info = String::from_utf8(info).map_err(|error| error.to_string())?;
        for record in [
            "<key>nameID</key><integer>1</integer><key>platformID</key><integer>3</integer><key>encodingID</key><integer>10</integer><key>languageID</key><integer>1041</integer>",
            "<key>languageID</key><integer>1036</integer><key>string</key><string>Sous &lt;licence&gt;</string>",
        ] {
            assert!(info.contains(record), "{info}");
        }
        // The style name of the font itself is Regular.
        assert!(!info.contains("<string>Regula</string>"), "{info}");

        let only = LocalizedName { language: "eo".into(), field: LocalizedField::Style, text: "Regula".into() };
        let mut warned = Vec::new();
        let records = ufo_name_records(&FontMetadata { localized_names: vec![only], ..Default::default() }, &mut warned);
        assert_eq!((records.as_str(), warned), ("", warnings), "a source without a name that it can hold has no list");
        Ok(())
    }

    #[test]
    fn cubic_topology_rejects_rounding_away_a_lobe_of_a_crossing_contour() -> Result<(), String> {
        let path = BezPath::from_svg("M0,0 L4,100 L0,100 L0.4,0 Z").map_err(|error| error.to_string())?;
        let rounded = rounded_cubic(&path)?;
        assert!(check_cubic_topology(&path, &rounded).is_err());
        Ok(())
    }

    #[test]
    fn cubic_topology_rejects_a_contour_that_reverses_on_the_grid() -> Result<(), String> {
        for svg in ["M0,0 L1.49,2 L1.51,3 Z", "M0,0 L1.51,3 L1.49,2 Z"] {
            let path = BezPath::from_svg(svg).map_err(|error| error.to_string())?;
            let rounded = rounded_cubic(&path)?;
            assert!(path.area() * rounded.area() < 0., "rounding reverses {svg}");
            let error = check_cubic_topology(&path, &rounded).expect_err("the reversed contour is refused");
            assert!(error.contains("winding"), "{error}");
        }
        Ok(())
    }

    #[test]
    fn a_sliver_that_normalizing_drops_still_reverses() -> Result<(), String> {
        let sliver = |svg| BezPath::from_svg(svg).map_err(|error| error.to_string());
        let (regular, heavy) = (sliver("M0,0 L200,1 L199,1 Z")?, sliver("M0,0 L200,1 L201,1 Z")?);
        assert!(crate::design::contours_reverse(&regular, &heavy)?);
        assert!(!crate::design::contours_reverse(&regular, &regular)?);
        // Normalizing drops one lobe before rounding and the other after it. Neither lobe changes direction.
        let touching = sliver("M0,0 L200,0.51 L199,1.49 L0,0 L-200,1.499 L-199,1.501 Z")?;
        let rounded = rounded_cubic(&touching)?;
        assert!(touching.area() * rounded.area() < 0., "the signed area changes sign");
        assert!(!crate::design::contours_reverse(&touching, &rounded)?);
        Ok(())
    }

    #[test]
    fn cubic_topology_keeps_a_crossing_contour_whose_larger_lobe_changes() -> Result<(), String> {
        // Each lobe keeps its own direction while rounding makes the other one larger.
        let bow = "0.4,0 L10.6,0 L0.6,20 L11.4,20";
        for traces in [1, 20] {
            let svg = format!("M{} Z", vec![bow; traces].join(" L0.4,0 L"));
            let path = BezPath::from_svg(&svg).map_err(|error| error.to_string())?;
            let rounded = rounded_cubic(&path)?;
            assert!(path.area() * rounded.area() < 0., "the signed area changes sign");
            assert!(!crate::design::contours_reverse(&path, &rounded)?, "traced {traces} times");
        }
        let path = BezPath::from_svg(&format!("M{bow} Z")).map_err(|error| error.to_string())?;
        check_cubic_topology(&path, &rounded_cubic(&path)?)
    }

    #[test]
    fn transformed_cubic_rounding_keeps_thin_and_reversing_contours() -> Result<(), String> {
        for triangle in ["M0,0 L1,1 L4,3 Z", "M0,0 L1,2 L3,5 Z"] {
            let path = BezPath::from_svg(triangle).map_err(|error| error.to_string())?;
            let transformed = craft_geom::Affine::scale_non_uniform(0.75, 1.) * &path;
            let (rounded, _) = transformed_cubic_outline_and_bounds(&path, &transformed)?;
            assert!(rounded.area() * path.area() > 0., "the rounded contour keeps its original winding: {triangle}");
        }
        let path = BezPath::from_svg("M0,0 L1,2 L1,3 Z").map_err(|error| error.to_string())?;
        let transformed = craft_geom::Affine::new([1., 0., 12_f64.to_radians().tan(), 1., 0., 0.]) * &path;
        let (rounded, _) = transformed_cubic_outline_and_bounds(&path, &transformed)?;
        assert!(rounded.area() * path.area() > 0., "the slanted contour keeps its original winding");
        Ok(())
    }

    #[test]
    fn transformed_cubic_rounding_refuses_a_counter_that_cannot_reopen() {
        let mut path = Rect::new(1., 0., 4., 100.).to_path(0.1);
        path.extend(Rect::new(2., 10., 3., 90.).to_path(0.1).reverse_subpaths());
        let transformed = craft_geom::Affine::scale_non_uniform(0.75, 1.) * &path;
        assert!(transformed_cubic_outline_and_bounds(&path, &transformed).is_err());
    }

    #[test]
    fn transformed_cubic_rounding_refuses_a_counter_that_touches_the_outer_outline() {
        let mut path = Rect::new(2., 0., 5., 100.).to_path(0.1);
        path.extend(Rect::new(3., 10., 4., 90.).to_path(0.1).reverse_subpaths());
        let transformed = craft_geom::Affine::scale_non_uniform(0.75, 1.) * &path;
        assert!(transformed_cubic_outline_and_bounds(&path, &transformed).is_err());
    }

    #[test]
    fn transformed_cubic_rounding_recovers_an_enclosed_counter() -> Result<(), String> {
        let mut path = Rect::new(0., 0., 20., 100.).to_path(0.1);
        path.extend(Rect::new(2., 10., 3., 90.).to_path(0.1).reverse_subpaths());
        let transformed = craft_geom::Affine::scale_non_uniform(0.75, 1.) * &path;
        let (rounded, _) = transformed_cubic_outline_and_bounds(&path, &transformed)?;
        assert!([1.5, 2.5].into_iter().any(|x| rounded.winding(Point::new(x, 50.)) == 0));
        assert_ne!(rounded.winding(Point::new(10., 50.)), 0);
        Ok(())
    }

    #[test]
    fn transformed_cubic_rounding_refuses_two_components_that_touch() {
        let mut path = Rect::new(0., 0., 2., 100.).to_path(0.1);
        path.extend(Rect::new(3., 0., 10., 100.).to_path(0.1));
        let transformed = craft_geom::Affine::scale_non_uniform(0.75, 1.) * &path;
        assert!(transformed_cubic_outline_and_bounds(&path, &transformed).is_err());
    }

    #[test]
    fn transformed_cubic_rounding_detects_a_split_and_a_join_in_the_same_glyph() -> Result<(), String> {
        let mut path = Rect::new(0., 0., 2., 100.).to_path(0.1);
        path.extend(Rect::new(3., 0., 10., 100.).to_path(0.1));
        path.extend(
            BezPath::from_svg("M0,200 L5,200 L5,250 L3,250 L3,350 L5,350 L5,400 L0,400 L0,350 L2,350 L2,250 L0,250 Z")
                .map_err(|error| error.to_string())?,
        );
        let transformed = craft_geom::Affine::scale_non_uniform(0.75, 1.) * &path;
        assert!(transformed_cubic_outline_and_bounds(&path, &transformed).is_err());
        Ok(())
    }

    #[test]
    fn cff_fractional_outline_keeps_its_width_at_a_custom_bearing() -> Result<(), String> {
        use crate::opentype::{Features, GlyphMetrics};
        use std::collections::BTreeMap;
        let outline = Rect::new(20.5, 0., 120.5, 300.).to_path(0.1);
        for left_bearing in [30, -10] {
            let mut letters = Letters::from([('A', (outline.clone(), 600))]);
            let features = Features {
                glyph_metrics: BTreeMap::from([('A', GlyphMetrics { advance: 600, left_bearing })]),
                true_type_bearings: Some(false),
                ..Default::default()
            };
            features.apply(&mut letters)?;
            let bytes = export(&letters, "Proof", "", "otf")?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|e| e.to_string())?;
            let id = face.glyph_index('A').ok_or("Missing A")?;
            let bounds = face.glyph_bounding_box(id).ok_or("Missing outline")?;
            assert_eq!((face.glyph_hor_side_bearing(id), bounds.x_min, bounds.x_max), (Some(left_bearing), left_bearing, left_bearing + 100));
        }
        Ok(())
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
    /// A, Á, V and W with one class of each side at -80, on which no feature or axis is set.
    fn classed() -> Result<Letters, String> {
        use crate::{kerning::PairAdjustment, opentype::Features};
        let mut letters = sample();
        let glyph = letters[&'A'].clone();
        letters.glyphs.extend("ÁVW".chars().map(|ch| (ch, glyph.clone())));
        let mut features = Features::default();
        features.kerning_classes.add_class(true, "A & Á", "AÁ")?;
        features.kerning_classes.add_class(false, "V", "VW")?;
        features.kerning_classes.pairs.push(PairAdjustment { left: "A & Á".into(), right: "V".into(), amount: -80 });
        features.apply(&mut letters)?;
        Ok(letters)
    }

    /// How much the kerning of the font `bytes` changes the advance of the first glyph of `text`.
    fn kerned(bytes: &[u8], text: &str) -> Result<i32, String> {
        let font = harfrust::FontRef::from_index(bytes, 0).map_err(|error| error.to_string())?;
        let data = harfrust::ShaperData::new(&font);
        let mut buffer = harfrust::UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        let shaped = data.shaper(&font).build().shape(buffer, harfrust::ShapeOptions::new());
        Ok(shaped.glyph_positions().first().ok_or("No glyph was shaped.")?.x_advance - 600)
    }

    #[test]
    fn compiled_fonts_kern_classes_and_let_an_individual_pair_replace_them() -> Result<(), String> {
        use ttf_parser::gpos::{PairAdjustment, PositioningSubtable};

        let letters = classed()?;
        for format in ["ttf", "otf"] {
            let bytes = export(&letters, "Proof", "", format)?;
            for (text, amount) in [("AV", -80), ("ÁW", -80), ("VA", 0), ("AA", 0)] {
                assert_eq!(kerned(&bytes, text)?, amount, "{format} {text}");
            }
            let bytes = export(&letters, "Proof", "AV 0", format)?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
            let gpos = face.tables().gpos.ok_or("Missing GPOS table.")?;
            assert_eq!(gpos.lookups.len(), 1, "{format}");
            let subtables = gpos.lookups.get(0).ok_or("Missing GPOS lookup.")?.subtables;
            assert_eq!(subtables.len(), 2, "{format}");
            assert!(matches!(subtables.get(0), Some(PositioningSubtable::Pair(PairAdjustment::Format1 { .. }))), "{format}");
            assert!(matches!(subtables.get(1), Some(PositioningSubtable::Pair(PairAdjustment::Format2 { .. }))), "{format}");

            // The pairs of A do not take the class adjustment from the other glyphs after A.
            let bytes = export(&letters, "Proof", "AV 0, ÁV -20, VA 15", format)?;
            for (text, amount) in [("AV", 0), ("ÁV", -20), ("AW", -80), ("ÁW", -80), ("VA", 15)] {
                assert_eq!(kerned(&bytes, text)?, amount, "{format} {text} with pairs");
            }
        }
        Ok(())
    }

    /// How far shaping moves the glyphs of `text`, each 600 wide, in reading order: the space it adds before the first
    /// glyph, between each two neighbors, and after the last one.
    fn added_space(bytes: &[u8], text: &str, script: harfrust::Script, direction: harfrust::Direction) -> Result<Vec<i32>, String> {
        let font = harfrust::FontRef::from_index(bytes, 0).map_err(|error| error.to_string())?;
        let data = harfrust::ShaperData::new(&font);
        let mut buffer = harfrust::UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.set_script(script);
        buffer.set_direction(direction);
        let shaped = data.shaper(&font).build().shape(buffer, harfrust::ShapeOptions::new());
        let (mut pen, mut end, mut spaces) = (0, 0, Vec::new());
        for glyph in shaped.glyph_positions() {
            let origin = pen + glyph.x_offset;
            spaces.push(origin - end);
            end = origin + 600;
            pen += glyph.x_advance;
        }
        spaces.push(pen - end);
        if direction == harfrust::Direction::RightToLeft {
            spaces.reverse();
        }
        Ok(spaces)
    }

    fn bidirectional(features: &crate::opentype::Features) -> Result<Letters, String> {
        let mut letters = sample();
        let glyph = letters[&'A'].clone();
        letters.glyphs.extend("Vאבجد.,1".chars().map(|ch| (ch, glyph.clone())));
        features.apply(&mut letters)?;
        Ok(letters)
    }

    /// The space of a pair changes between its two glyphs, also where the second one stands to the left of the first.
    #[test]
    fn kerning_lies_between_the_glyphs_of_a_pair_in_both_directions() -> Result<(), String> {
        use harfrust::{
            Direction::{LeftToRight, RightToLeft},
            script::{ARABIC, HEBREW, LATIN},
        };
        let letters = bidirectional(&Default::default())?;
        for format in ["ttf", "otf"] {
            let bytes = export(&letters, "Proof", "אב -80, جد -70, א. 25, AV -60, ., -50, 11 -30", format)?;
            for (text, script, direction, expected) in [
                ("אב", HEBREW, RightToLeft, vec![0, -80, 0]),
                ("בא", HEBREW, RightToLeft, vec![0, 0, 0]),
                ("א.,ב", HEBREW, RightToLeft, vec![0, 25, -50, 0, 0]),
                ("11", HEBREW, LeftToRight, vec![0, -30, 0]),
                ("جد", ARABIC, RightToLeft, vec![0, -70, 0]),
                ("ج.,د", ARABIC, RightToLeft, vec![0, 0, -50, 0, 0]),
                ("AV", LATIN, LeftToRight, vec![0, -60, 0]),
                ("A.,V", LATIN, LeftToRight, vec![0, 0, -50, 0, 0]),
                ("11", LATIN, LeftToRight, vec![0, -30, 0]),
            ] {
                assert_eq!(added_space(&bytes, text, script, direction)?, expected, "{format} {text}");
            }
            // The older table names the left glyph of a pair first.
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
            let table = face.tables().kern.and_then(|kern| kern.subtables.into_iter().next()).ok_or("Missing kern table.")?;
            let amount = |left, right| table.glyphs_kerning(face.glyph_index(left)?, face.glyph_index(right)?);
            assert_eq!((amount('ב', 'א'), amount('א', 'ב')), (Some(-80), None), "{format}");
            assert_eq!((amount('.', 'א'), amount('.', ','), amount('A', 'V')), (Some(25), Some(-50), Some(-60)), "{format}");
        }
        Ok(())
    }

    /// The classes hold letters of both directions and marks of neither.
    #[test]
    fn kerning_classes_with_letters_of_both_directions_kern_each_in_its_own() -> Result<(), String> {
        use crate::{kerning::PairAdjustment, opentype::Features};
        use harfrust::{
            Direction::{LeftToRight, RightToLeft},
            script::{HEBREW, LATIN},
        };
        let mut features = Features::default();
        features.kerning_classes.add_class(true, "First", "אA.")?;
        features.kerning_classes.add_class(false, "Second", "בV,")?;
        features.kerning_classes.pairs.push(PairAdjustment { left: "First".into(), right: "Second".into(), amount: -40 });
        let letters = bidirectional(&features)?;
        for format in ["ttf", "otf"] {
            let bytes = export(&letters, "Proof", "", format)?;
            for (text, script, direction, expected) in [
                ("אב", HEBREW, RightToLeft, vec![0, -40, 0]),
                ("בא", HEBREW, RightToLeft, vec![0, 0, 0]),
                ("ב.,א", HEBREW, RightToLeft, vec![0, 0, -40, 0, 0]),
                ("AV", LATIN, LeftToRight, vec![0, -40, 0]),
                ("V.,A", LATIN, LeftToRight, vec![0, 0, -40, 0, 0]),
            ] {
                assert_eq!(added_space(&bytes, text, script, direction)?, expected, "{format} {text}");
            }
            let bytes = export(&letters, "Proof", "אב 0", format)?;
            assert_eq!(added_space(&bytes, "אב", HEBREW, RightToLeft)?, [0, 0, 0], "{format}: the pair replaces its classes");
            assert_eq!(added_space(&bytes, "א,", HEBREW, RightToLeft)?, [0, -40, 0], "{format}");
        }
        Ok(())
    }

    /// A bracket takes the glyph of its mirror image in text from right to left, and its kerning goes with the character.
    #[test]
    fn kerning_of_brackets_follows_the_characters_in_both_directions() -> Result<(), String> {
        use crate::{kerning::PairAdjustment, opentype::Features};
        use harfrust::{
            Direction::{LeftToRight, RightToLeft},
            script::{HEBREW, LATIN},
        };
        let mut classed = Features::default();
        classed.kerning_classes.add_class(true, "First", "אA1")?;
        classed.kerning_classes.add_class(false, "Second", "(")?;
        classed.kerning_classes.pairs.push(PairAdjustment { left: "First".into(), right: "Second".into(), amount: -60 });
        // A pair of two punctuation marks gives the scripts of each direction their own kerning.
        for (features, pairs) in [(Features::default(), "א( -60, A( -60, 1( -60"), (classed.clone(), ""), (classed, "., -50")] {
            let mut letters = bidirectional(&Default::default())?;
            let glyph = letters[&'A'].clone();
            letters.glyphs.extend("()".chars().map(|ch| (ch, glyph.clone())));
            features.apply(&mut letters)?;
            for format in ["ttf", "otf"] {
                let bytes = export(&letters, "Proof", pairs, format)?;
                for (text, script, direction, amount) in [
                    ("א(", HEBREW, RightToLeft, -60),
                    ("א)", HEBREW, RightToLeft, 0),
                    ("1(", HEBREW, LeftToRight, -60),
                    ("1)", HEBREW, LeftToRight, 0),
                    ("A(", LATIN, LeftToRight, -60),
                    ("A)", LATIN, LeftToRight, 0),
                ] {
                    assert_eq!(added_space(&bytes, text, script, direction)?, [0, amount, 0], "{format} {pairs} {text}");
                }
            }
            // Text keeps the glyph of the opening bracket when its mirror is missing.
            letters.glyphs.remove(&')');
            for format in ["ttf", "otf"] {
                let bytes = export(&letters, "Proof", pairs, format)?;
                assert_eq!(added_space(&bytes, "א(", HEBREW, RightToLeft)?, [0, -60, 0], "{format} {pairs}");
            }
        }
        Ok(())
    }

    /// Classes that each have letters of both directions make the largest class table of a font.
    #[test]
    fn a_font_holds_the_most_kerning_classes_with_letters_of_both_directions() -> Result<(), String> {
        use crate::kerning::{Direction, MAX_CLASSES, PairAdjustment, direction};
        use harfrust::script::{ARABIC, HAN};
        let glyph = sample().glyphs[&'A'].clone();
        let arabic: Vec<char> =
            ('\u{620}'..'\u{8c8}').filter(|&ch| ch.is_alphabetic() && direction(ch) == Some(Direction::RightToLeft)).take(MAX_CLASSES).collect();
        let han: Vec<char> = ('\u{4e00}'..).take(MAX_CLASSES).collect();
        assert_eq!(arabic.len(), MAX_CLASSES);
        let mut features = crate::opentype::Features::default();
        for (index, (a, b)) in arabic.iter().zip(&han).enumerate() {
            let (name, members) = (index.to_string(), format!("{a}{b}"));
            features.kerning_classes.add_class(true, &name, &members)?;
            features.kerning_classes.add_class(false, &name, &members)?;
            features.kerning_classes.pairs.push(PairAdjustment { left: name.clone(), right: name, amount: -1 - index as i16 });
        }
        let mut letters = Letters::from([]);
        letters.glyphs.extend(arabic.iter().chain(&han).map(|&ch| (ch, glyph.clone())));
        features.apply(&mut letters)?;
        let bytes = export(&letters, "Proof", "", "ttf")?;
        for index in [0, 64, 127] {
            let amount = -1 - index as i32;
            let twice = |ch: char| [ch, ch].iter().collect::<String>();
            let text = twice(arabic[index]);
            assert_eq!(added_space(&bytes, &text, ARABIC, harfrust::Direction::RightToLeft)?, [0, amount, 0], "{text}");
            let text = twice(han[index]);
            assert_eq!(added_space(&bytes, &text, HAN, harfrust::Direction::LeftToRight)?, [0, amount, 0], "{text}");
        }
        Ok(())
    }

    /// The scripts that kerning adds to the font position marks as the other scripts do.
    #[test]
    fn marks_stay_on_their_letters_in_a_font_with_right_to_left_kerning() -> Result<(), String> {
        let mut letters = bidirectional(&Default::default())?;
        let mark = letters[&'A'].clone();
        letters.glyphs.insert('\u{5b7}', mark);
        crate::opentype::Features { base_anchors: "ב=bottom:300:0".into(), mark_anchors: "\u{5b7}=bottom:10:0".into(), ..Default::default() }
            .apply(&mut letters)?;
        for format in ["ttf", "otf"] {
            let bytes = export(&letters, "Proof", "אב -80, ., -50", format)?;
            let font = harfrust::FontRef::from_index(&bytes, 0).map_err(|error| error.to_string())?;
            let data = harfrust::ShaperData::new(&font);
            let mut buffer = harfrust::UnicodeBuffer::new();
            buffer.push_str("אב\u{5b7}");
            buffer.guess_segment_properties();
            let shaped = data.shaper(&font).build().shape(buffer, harfrust::ShapeOptions::new());
            let placed: Vec<_> = shaped.glyph_positions().iter().map(|glyph| (glyph.x_advance, glyph.x_offset)).collect();
            assert_eq!(placed, [(0, 290), (600, 0), (520, -80)], "{format}");
        }
        Ok(())
    }

    #[test]
    fn a_woff_file_compresses_its_tables() -> Result<(), String> {
        let ttf = export(&classed()?, "Proof", "", "ttf")?;
        let woff = woff(&ttf, (1, 0))?;
        assert!(woff.len() < ttf.len(), "{} of {}", woff.len(), ttf.len());
        let face = ttf_parser::RawFace::parse(&ttf, 0).map_err(|error| error.to_string())?;
        let word = |at: usize| u32::from_be_bytes([woff[at], woff[at + 1], woff[at + 2], woff[at + 3]]) as usize;
        let (mut compressed, mut stored) = (0, 0);
        for (index, row) in face.table_records.into_iter().enumerate() {
            let (offset, packed, length) = (word(48 + 20 * index), word(52 + 20 * index), word(56 + 20 * index));
            let table = face.table(row.tag).ok_or("Missing table.")?;
            assert_eq!(length, table.len(), "{}", row.tag);
            let data = &woff[offset..offset + packed];
            // A table that compression does not make smaller is stored as it is.
            if packed == length {
                stored += 1;
                assert_eq!(data, table, "{}", row.tag);
                continue;
            }
            compressed += 1;
            assert!(packed < length, "{}", row.tag);
            let mut read = Vec::new();
            std::io::Read::read_to_end(&mut flate2::read::ZlibDecoder::new(data), &mut read).map_err(|error| error.to_string())?;
            assert_eq!(read, table, "{}", row.tag);
        }
        assert!(compressed > 0 && stored > 0, "{compressed} compressed and {stored} stored");
        Ok(())
    }

    #[test]
    fn source_fonts_keep_kerning_classes_and_their_exceptions() -> Result<(), String> {
        let letters = classed()?;
        let svg = String::from_utf8(export(&letters, "Proof", "AV 0, ÁV -20", "svg")?).map_err(|error| error.to_string())?;
        for kern in [
            r#"<hkern g1="uni0041" g2="uni0056" k="0"/>"#,
            r#"<hkern g1="uni00C1" g2="uni0056" k="20"/>"#,
            r#"<hkern g1="uni0041,uni00C1" g2="uni0057" k="80"/>"#,
        ] {
            assert!(svg.contains(kern), "{kern} in {svg}");
        }
        assert_eq!(svg.matches("<hkern ").count(), 3);

        let data = export(&letters, "Proof", "AV 0", "ufoz")?;
        let files = vectorcraft_zip::entries(&data)?;
        let read = |name: &str| {
            let file = files.iter().find(|(file, _)| file == name).ok_or_else(|| format!("Missing {name}"))?;
            String::from_utf8(file.1.clone()).map_err(|error| error.to_string())
        };
        let groups = read("Proof.ufo/groups.plist")?;
        assert!(groups.contains("<key>public.kern1.A &amp; Á</key><array><string>uni0041</string><string>uni00C1</string></array>"), "{groups}");
        assert!(groups.contains("<key>public.kern2.V</key><array><string>uni0056</string><string>uni0057</string></array>"), "{groups}");
        let kerning = read("Proof.ufo/kerning.plist")?;
        assert!(kerning.contains("<key>uni0041</key><dict><key>uni0056</key><integer>0</integer></dict>"), "{kerning}");
        assert!(kerning.contains("<key>public.kern1.A &amp; Á</key><dict><key>public.kern2.V</key><integer>-80</integer></dict>"), "{kerning}");
        Ok(())
    }

    #[test]
    fn every_format_refuses_classes_with_unmapped_characters_and_positioned_marks() -> Result<(), String> {
        let mut letters = classed()?;
        letters.glyphs.remove(&'W');
        for format in ["ttf", "otf", "woff2", "svg", "ufoz"] {
            assert!(export(&letters, "Proof", "", format).is_err_and(|error| error.ends_with("\nW")), "{format}");
        }
        let mut letters = sample();
        letters.glyphs.insert('\u{301}', letters[&'A'].clone());
        let mut features =
            crate::opentype::Features { base_anchors: "A=top:300:700".into(), mark_anchors: "\u{301}=top:300:0".into(), ..Default::default() };
        features.apply(&mut letters)?;
        assert!(export(&letters, "Proof", "", "ttf").is_ok());
        features.kerning_classes.add_class(true, "Mark", "\u{301}")?;
        features.apply(&mut letters)?;
        assert!(export(&letters, "Proof", "", "ttf").is_err_and(|error| error.contains("mark positioning")));
        Ok(())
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
    fn authored_metrics_report_the_longest_substitution_context() -> Result<(), String> {
        use crate::opentype::{Features, FontMetrics};
        let outline = sample().iter().next().map(|(_, (path, _))| path.clone()).ok_or("Missing sample outline.")?;
        let glyphs = ['A', 'B', 'C', '1', '2', '/', '\u{bd}'].map(|ch| (ch, (outline.clone(), 600)));
        let font_metrics = FontMetrics { cap_height: Some(700), ..Default::default() };
        let max_context = |features: Features| -> Result<Option<u16>, String> {
            let mut letters = Letters::from(glyphs.clone());
            features.apply(&mut letters)?;
            let bytes = export(&letters, "Context", "", "ttf")?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
            let os2 = face.raw_face().table(ttf_parser::Tag::from_bytes(b"OS/2")).ok_or("Missing OS/2 table.")?;
            Ok(os2.get(94..96).map(|bytes| u16::from_be_bytes([bytes[0], bytes[1]])))
        };
        assert_eq!(max_context(Features { font_metrics, ..Default::default() })?, Some(1));
        assert_eq!(max_context(Features { font_metrics, contextual: "ABA=C".into(), ..Default::default() })?, Some(2));
        assert_eq!(max_context(Features { font_metrics, fractions: "1/2=\u{bd}".into(), ..Default::default() })?, Some(4));
        Ok(())
    }

    #[test]
    fn font_metrics_export_with_authored_space_and_height() -> Result<(), String> {
        use crate::opentype::{Features, FontMetrics};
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
        let files = vectorcraft_zip::Archive::open(&ufo, 20).map_err(|error| format!("{error:?}"))?;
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
        let files = vectorcraft_zip::Archive::open(&ufo, 20).map_err(|error| format!("{error:?}"))?;
        let info = files.read("Metrics.ufo/fontinfo.plist", 8192).map_err(|error| format!("{error:?}"))?.ok_or("Missing font information.")?;
        assert!(String::from_utf8_lossy(&info).contains("<key>openTypeOS2WinAscent</key><integer>46667</integer>"));
        let mut large = BezPath::new();
        large.move_to((0., 0.));
        large.quad_to((250., 110_000.), (500., 0.));
        large.close_path();
        let letters = Letters::from([('A', (large, 600))]);
        let (ufo, warnings) = export_with_warnings(&letters, "Metrics", "", "ufoz")?;
        let files = vectorcraft_zip::Archive::open(&ufo, 20).map_err(|error| format!("{error:?}"))?;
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
    fn custom_bearing_moves_the_same_outline_in_each_output() -> Result<(), String> {
        use crate::opentype::{Features, GlyphMetrics};

        let path = BezPath::from_svg("M0,0 L200,0 L200,400 L0,400 Q-100,200 0,0 Z").map_err(|error| error.to_string())?;
        let original = Letters::from([('A', (path.clone(), 600))]);
        let mut features = Features::default();
        let initial = features.default_bearing(&original, 'A')?;
        assert_eq!(initial, -100, "the control point extends beyond the drawn outline");
        let export_left = |letters: &Letters, format: &str| -> Result<i16, String> {
            let bytes = export(letters, "Proof", "", format)?;
            let face = ttf_parser::Face::parse(&bytes, 0).map_err(|error| error.to_string())?;
            face.glyph_index('A').and_then(|id| face.glyph_bounding_box(id)).map(|bounds| bounds.x_min).ok_or("Missing A".into())
        };
        for offset in [0, 24] {
            features.glyph_metrics.insert('A', GlyphMetrics { advance: 600, left_bearing: initial + offset });
            let mut letters = Letters::from([('A', (path.clone(), 600))]);
            features.apply(&mut letters)?;
            for format in ["ttf", "otf"] {
                assert_eq!(export_left(&letters, format)?, export_left(&original, format)? + offset, "{format} shift {offset}");
            }
            let expected = craft_geom::Affine::translate((f64::from(offset), 0.)) * &path;
            let svg = String::from_utf8(export(&letters, "Proof", "", "svg")?).map_err(|error| error.to_string())?;
            assert!(svg.contains(&format!(r#"d="{}""#, expected.to_svg())), "SVG shift {offset}");
            let data = export(&letters, "Proof", "", "ufoz")?;
            let contents = vectorcraft_zip::entries(&data)?;
            let (_, glyph) = contents.into_iter().find(|(name, _)| name == "Proof.ufo/glyphs/uni0041.glif").ok_or("Missing A")?;
            let glyph = String::from_utf8(glyph).map_err(|error| error.to_string())?;
            assert!(glyph.contains(&glif(&expected)), "UFO shift {offset}");
        }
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
        let files = vectorcraft_zip::Archive::open(&data, 20).map_err(|e| format!("{e:?}"))?;
        assert!(files.contains("Proof.ufo/glyphs/uni0041.glif"));
        assert!(bytes("bogus").is_err());
        Ok(())
    }

    #[test]
    fn ufo_glyphs_with_one_lowercase_stem_get_distinct_files() {
        let mut files = UfoGlyphFiles::default();
        assert_eq!(ufo_glyph_file(".A", &mut files), "_A_.glif");
        assert_eq!(ufo_glyph_file("_A", &mut files), "_A_000000000000001.glif");
        assert_eq!(ufo_glyph_file("_a_", &mut files), "_a_000000000000002.glif");
    }

    #[test]
    fn ufoz_writes_vertical_metrics_for_a_named_glyph() -> Result<(), String> {
        let mut letters = sample();
        letters.named_glyphs.insert("a.alt".into(), (Rect::new(0., 0., 200., 100.).to_path(0.1), 600));
        letters.plan.vertical_writing =
            Some(crate::vertical::VerticalWriting { enabled: true, advance: 1200, origin: Some(900), ..Default::default() });
        let ufoz = export(&letters, "Proof", "", "ufoz")?;
        let files = vectorcraft_zip::Archive::open(&ufoz, 20).map_err(|error| format!("{error:?}"))?;
        let bytes = files.read("Proof.ufo/glyphs/a.alt.glif", 65_536).map_err(|error| format!("{error:?}"))?.ok_or("Missing a.alt")?;
        let glyph = String::from_utf8(bytes).map_err(|error| error.to_string())?;
        assert!(glyph.contains(r#"<advance width="600" height="1200"/>"#), "{glyph}");
        assert!(glyph.contains("<key>public.verticalOrigin</key><integer>900</integer>"), "{glyph}");
        Ok(())
    }

    /// Each glyph without a character has a file of its own on a disk that ignores case, a place in the glyph order after the
    /// characters, and no code point.
    #[test]
    fn a_source_font_keeps_glyphs_without_a_character() -> Result<(), String> {
        let mut letters = sample();
        for (name, advance) in [("A.alt", 700), ("a.alt", 300), ("uni00e9", 400), ("aux", 500)] {
            letters.named_glyphs.insert(name.into(), (Rect::new(0., -900., 200., 100.).to_path(0.1), advance));
        }
        letters.glyphs.insert('\u{E9}', (Rect::new(0., 0., 200., 100.).to_path(0.1), 600));
        assert!(export(&letters, "Proof", "", "svg").is_err());
        let ufoz = export(&letters, "Proof", "", "ufoz")?;
        let files = vectorcraft_zip::Archive::open(&ufoz, 20).map_err(|error| format!("{error:?}"))?;
        let text = |name: &str| {
            let bytes = files.read(&format!("Proof.ufo/{name}"), 65_536).map_err(|error| format!("{error:?}"))?.ok_or("Missing file")?;
            String::from_utf8(bytes).map_err(|error| error.to_string())
        };
        let contents = text("glyphs/contents.plist")?;
        for (name, file, advance) in
            [("A.alt", "A_.alt.glif", 700), ("a.alt", "a.alt.glif", 300), ("uni00e9", "uni00e9000000000000001.glif", 400), ("aux", "_aux.glif", 500)]
        {
            assert!(contents.contains(&format!("<key>{name}</key><string>{file}</string>")), "{contents}");
            let glyph = text(&format!("glyphs/{file}"))?;
            assert!(glyph.contains(&format!(r#"<glyph name="{name}" format="2"><advance width="{advance}"/><outline><contour>"#)), "{glyph}");
        }
        let order = ["space", "uni0041", "uni00E9", "A.alt", "a.alt", "aux", "uni00e9"].map(|name| format!("<string>{name}</string>")).concat();
        assert!(text("lib.plist")?.contains(&format!("<key>public.glyphOrder</key><array>{order}</array>")));
        assert!(text("fontinfo.plist")?.contains("<key>openTypeOS2WinDescent</key><integer>900</integer>"));

        letters.named_glyphs.insert("empty".into(), (BezPath::new(), 100));
        assert_eq!(export(&letters, "Proof", "", "ufoz"), Err(crate::design::empty_glyph("empty")));
        Ok(())
    }
}
