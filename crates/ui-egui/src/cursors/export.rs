//! The cursor design sheet `ui.cursors.export` writes: every [`Cursor`] variation as a named
//! frame of `sheet.svg`, plus `manifest.toml` with each variation's context from `cursors.toml`
//! and its resolved look from `map.toml`.
//!
//! A frame shows the cursor's real art — a raster reference for painted cursors, the editable
//! source vector for app `cursor-*` icons, a label for cursors the OS draws — with a marker on
//! the hotspot, so whoever edits the sheet edits what the app draws. Only art drawn inside a
//! frame's `<g data-icon>` is imported: the reference art of painted and system cursors sits
//! outside the empty box, so an unedited sheet round-trips without changing them. `cargo xtask
//! cursors-import` reads the same frames back.

use craft::behavior as cb;
use craft::ui::primitives::painted_image;
use craft::ui::runtime::env::Env;
use egui::Context;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use vectorcraft_tools::Cursor;

use super::{CURSOR_ICONS, map, tool_cursor};

/// Cell layout of the sheet, in pixels: the square the cursor's art is centred in, the label
/// strip below it, the columns of each group's grid and the header a group opens with.
const CELL: f32 = 112.0;
const ART: f32 = 112.0;
const LABEL: f32 = 16.0;
const COLS: usize = 6;
const GROUP_HEAD: f32 = 22.0;
/// The pixels per point painted reference images rasterise at; uniform over the sheet, so cells
/// compare truthfully and the image is sharp at the sheet's box size.
const RASTER: f32 = 4.0;
/// Sheet pixels kept clear around the widest painted reference.
const IMAGE_MARGIN: f32 = 4.0;

/// The writer `export` puts `sheet.svg` and `manifest.toml` through (the control channel's file
/// sink).
type SheetWrite<'a> = dyn FnMut(&str, &[u8]) -> Result<(), String> + 'a;

/// The `ui.cursors.export` request: writes `{dir}/sheet.svg` and `{dir}/manifest.toml` through
/// `write`, and answers with what was written.
pub(crate) fn export(ctx: &Context, dir: &str, write: &mut SheetWrite<'_>) -> Result<Value, String> {
    let env = Env::of_root(ctx);
    let docs = docs();
    // One scale for every painted cursor: sheet pixels per raster pixel, the widest painted
    // bitmap fitted inside the box margin — the cells keep the cursors' relative sizes and
    // nothing spills.
    let fit = fit_scale(&env);
    let mut cells: Vec<String> = Vec::new();
    let mut counts = Counts::default();
    // Manifest order keeps a group together and shows variations the way the manifest presents
    // them; a variation with no entry goes last under its own group.
    let mut order: Vec<(String, Vec<Cursor>)> = Vec::new();
    for c in Cursor::all_variations() {
        let group = docs.get(&variant(c)).map(|d| d.group.clone()).unwrap_or_else(|| "Other".to_string());
        match order.iter_mut().find(|(g, _)| *g == group) {
            Some((_, list)) => list.push(c),
            None => order.push((group, vec![c])),
        }
    }
    order.sort_by_key(|(_, list)| list.iter().map(|c| docs.get(&variant(*c)).map_or(usize::MAX, |d| d.index)).min().unwrap_or(usize::MAX));
    let mut y = 8.0;
    for (group, list) in &order {
        cells.push(format!("<g class=\"group\"><text x=\"8\" y=\"{:.0}\" class=\"ghead\">{}</text>", y + 13.0, esc(group)));
        let mut at = 0;
        for c in list {
            let x = 8.0 + (at % COLS) as f32 * CELL;
            let cy = y + GROUP_HEAD + (at / COLS) as f32 * (CELL + LABEL);
            cells.push(cell(&env, *c, fit, x, cy, &mut counts));
            at += 1;
        }
        y += GROUP_HEAD + (at.div_ceil(COLS)) as f32 * (CELL + LABEL) + 8.0;
        cells.push("</g>".to_string());
    }
    let width = 8.0 * 2.0 + COLS as f32 * CELL;
    let sheet = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" width=\"{width:.0}\" height=\"{y:.0}\" font-family=\"sans-serif\">\
        <style>text{{font-size:9px;fill:#333}}.ghead{{font-size:12px;font-weight:bold}}\
        .cell{{fill:#fff;stroke:#ddd}}.box{{fill:none;stroke:#bbb;stroke-dasharray:3 2}}.hot{{stroke:#e0f;stroke-width:1;fill:none}}\
        .sys{{font-size:10px;fill:#777}}</style>\
        <rect width=\"100%\" height=\"100%\" fill=\"#f7f7f7\"/>{}</svg>",
        cells.concat()
    );
    let manifest = manifest(&docs);
    let sheet_path = std::path::Path::new(dir).join("sheet.svg").to_string_lossy().into_owned();
    let manifest_path = std::path::Path::new(dir).join("manifest.toml").to_string_lossy().into_owned();
    write(&sheet_path, sheet.as_bytes())?;
    write(&manifest_path, manifest.as_bytes())?;
    Ok(json!({
        "sheet": sheet_path,
        "manifest": manifest_path,
        "cursors": counts.total(),
        "painted": counts.painted,
        "inline": counts.inline,
        "system": counts.system,
        "unrendered": counts.unrendered,
    }))
}

/// The sheet pixels per raster pixel that fits the widest painted bitmap inside the box margin,
/// uniform over the variations, so the cells compare truthfully and nothing spills.
fn fit_scale(env: &Env) -> f32 {
    let mut widest = 0u32;
    for c in Cursor::all_variations() {
        if let cb::Cursor::Painted(painted) = tool_cursor(c)
            && let Some(bitmap) = painted_image(env, &painted, RASTER)
            && let Some(crop) = crop(&bitmap.rgba, bitmap.size, bitmap.hotspot)
        {
            widest = widest.max(crop.width).max(crop.height);
        }
    }
    if widest == 0 { 1.0 } else { (ART - 2.0 * IMAGE_MARGIN) / widest as f32 }
}

/// A painted cursor bitmap cropped to its visible pixels, with the hotspot's offset in the crop.
struct Cropped {
    width: u32,
    height: u32,
    hotspot: [u32; 2],
    rgba: Vec<u8>,
}

/// `rgba` (straight RGBA, `size` pixels) cropped to the pixels with any alpha; `None` when the
/// image is malformed or completely transparent.
fn crop(rgba: &[u8], size: [u16; 2], hotspot: [u16; 2]) -> Option<Cropped> {
    let (width, height) = (usize::from(size[0]), usize::from(size[1]));
    if width == 0 || height == 0 || rgba.len() < width * height * 4 {
        return None;
    }
    // Keep the hotspot in the crop even when it lies outside the ink (a badge beside a system
    // pointer has the hotspot where the pointer's tip would be), so the marker shows where the
    // hotspot sits relative to the art.
    let hot_x = usize::from(hotspot[0]).min(width - 1);
    let hot_y = usize::from(hotspot[1]).min(height - 1);
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (hot_x, hot_y, hot_x, hot_y);
    let mut any = false;
    for y in 0..height {
        for x in 0..width {
            if rgba[(y * width + x) * 4 + 3] != 0 {
                any = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if !any {
        return None;
    }
    let (out_w, out_h) = (max_x - min_x + 1, max_y - min_y + 1);
    let mut out = Vec::with_capacity(out_w * out_h * 4);
    for y in min_y..=max_y {
        let start = (y * width + min_x) * 4;
        out.extend_from_slice(&rgba[start..start + out_w * 4]);
    }
    let hot = [(hot_x - min_x) as u32, (hot_y - min_y) as u32];
    Some(Cropped { width: out_w as u32, height: out_h as u32, hotspot: hot, rgba: out })
}

/// `rgba` (straight RGBA, row by row) as PNG bytes, base64 encoded.
fn png(rgba: &[u8], w: u32, h: u32) -> Option<String> {
    let img =
        craft_image_codecs::Image::from_raw(w, h, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, rgba.to_vec()).ok()?;
    craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
        .ok()
        .map(|png| vectorcraft_svg::base64_encode(&png))
}

#[derive(Default)]
struct Counts {
    painted: usize,
    inline: usize,
    system: usize,
    unrendered: usize,
}

impl Counts {
    fn total(&self) -> usize {
        self.painted + self.inline + self.system + self.unrendered
    }
}

/// One frame of the sheet at (`x`, `y`): the cell's art centred on `cy`'s hotspot cross and its
/// label below.
fn cell(env: &Env, c: Cursor, fit: f32, x: f32, y: f32, counts: &mut Counts) -> String {
    let id = c.design_id();
    // The marker sits on the hotspot wherever the art puts it — not necessarily the cell's
    // centre, so the box can stay centred in its cell and corner-hotspot art doesn't spill.
    let mut out = format!("<g id=\"{id}\" transform=\"translate({x:.1},{y:.1})\"><rect class=\"cell\" width=\"{CELL:.0}\" height=\"{ART:.0}\"/>");
    let (art, hot) = content(env, c, fit, CELL / 2.0, ART / 2.0, counts);
    out.push_str(&art);
    let _ = write!(
        out,
        "<path class=\"hot\" d=\"M{:.1},{:.1} m-6,0 h12 m-6,-6 v12\"/><text class=\"lbl\" x=\"{:.0}\" y=\"{:.0}\" text-anchor=\"middle\">{}</text></g>",
        hot[0],
        hot[1],
        CELL / 2.0,
        ART + LABEL - 4.0,
        esc(&id)
    );
    out
}

/// A cell's art inside its `<g data-icon>` frame: the group's children are the cursor's icon in
/// its 24-unit box, which `xtask cursors-import` reads back. The `cursor-*` icons keep their
/// vector art inside the group (`data-hotspot` records their hotspot in icon units); the
/// cursors whose art is not an app icon carry a raster reference or label outside the group,
/// and the group is left empty for the new art. `<image data-role="ref">` and the system text
/// are dropped on import.
fn content(env: &Env, c: Cursor, fit: f32, cx: f32, cy: f32, counts: &mut Counts) -> (String, [f32; 2]) {
    let k = ART / 24.0;
    // The box centred in the cell; the hotspot sits `hotspot` into it, wherever that is.
    let (bx, by) = (cx - 12.0 * k, cy - 12.0 * k);
    if let Some(map::Art::Tool { icon, hotspot, badge: None }) = map::find(&c.design_id())
        && icon.starts_with("cursor-")
        && let Some((attrs, inner)) = asset_svg(icon)
    {
        counts.inline += 1;
        let root = if attrs.is_empty() { String::new() } else { format!(" {attrs}") };
        let place = format!("translate({bx:.2},{by:.2}) scale({k:.4})");
        let art = format!(
            "<rect class=\"box\" x=\"{bx:.1}\" y=\"{by:.1}\" width=\"{ART:.0}\" height=\"{ART:.0}\"/><g transform=\"{place}\"><g data-icon=\"\" data-hotspot=\"{} {}\" data-root-attrs=\"{}\" data-place=\"{place}\"{root}>{inner}</g></g>",
            hotspot.x,
            hotspot.y,
            esc(&attrs),
        );
        return (art, [bx + hotspot.x * k, by + hotspot.y * k]);
    }
    let mut out = String::new();
    let mut ref_hot: Option<[f32; 2]> = None;
    match tool_cursor(c) {
        cb::Cursor::Painted(painted) => {
            let rendered = painted_image(env, &painted, RASTER).and_then(|bitmap| {
                let cropped = crop(&bitmap.rgba, bitmap.size, bitmap.hotspot)?;
                let data = png(&cropped.rgba, cropped.width, cropped.height)?;
                Some((cropped, data))
            });
            match rendered {
                Some((cropped, data)) => {
                    counts.painted += 1;
                    let w = cropped.width as f32 * fit;
                    let h = cropped.height as f32 * fit;
                    let (ix, iy) = (bx + (ART - w) / 2.0, by + (ART - h) / 2.0);
                    // Reference art stays outside the icon group: only art drawn inside the
                    // group is imported, so re-saving an unedited sheet leaves it alone.
                    let _ = write!(
                        out,
                        "<image data-role=\"ref\" xlink:href=\"data:image/png;base64,{data}\" x=\"{ix:.1}\" y=\"{iy:.1}\" width=\"{w:.1}\" height=\"{h:.1}\"/>"
                    );
                    ref_hot = Some([ix + cropped.hotspot[0] as f32 * fit, iy + cropped.hotspot[1] as f32 * fit]);
                }
                None => {
                    counts.unrendered += 1;
                    let _ = write!(out, "<text class=\"sys\" x=\"{cx:.0}\" y=\"{cy:.0}\" text-anchor=\"middle\">unrendered</text>");
                }
            }
        }
        cb::Cursor::System(icon) => {
            counts.system += 1;
            let _ = write!(out, "<text class=\"sys\" x=\"{cx:.0}\" y=\"{cy:.0}\" text-anchor=\"middle\">OS: {icon:?}</text>");
        }
        _ => {
            counts.unrendered += 1;
            let _ = write!(out, "<text class=\"sys\" x=\"{cx:.0}\" y=\"{cy:.0}\" text-anchor=\"middle\">unrendered</text>");
        }
    }
    // The icon box the new art goes in: the cell's art square as the 24-unit icon box, centered
    // in the cell. Import maps the group's children back to icon units and reads the marker,
    // which sits on the art's hotspot wherever the art puts it.
    let _ = write!(out, "<rect class=\"box\" x=\"{bx:.1}\" y=\"{by:.1}\" width=\"{ART:.0}\" height=\"{ART:.0}\"/>");
    let _ = write!(out, "<g data-icon=\"\" transform=\"translate({bx:.2},{by:.2}) scale({k:.4})\"></g>");
    let hs = ref_hot.unwrap_or([bx + 12.0 * k, by + 12.0 * k]);
    (out, hs)
}

/// The `cursor-*` asset `icon` (registered from `assets/cursors`) as its presentation root
/// attributes (`fill="none" stroke-linecap="round"` …) and inner SVG markup, which a `<g>` then
/// carries. Keeping the root attributes lets re-importing an edited cursor preserve its paint.
fn asset_svg(icon: &str) -> Option<(String, String)> {
    let (_, bytes) = CURSOR_ICONS.icons.iter().find(|(name, _)| *name == icon)?;
    let svg = std::str::from_utf8(bytes).ok()?;
    svg_parts(svg)
}

/// The root `<svg>` tag's presentation attributes and the inner markup before `</svg>`, skipping
/// XML declarations or comments ahead of the root element.
fn svg_parts(svg: &str) -> Option<(String, String)> {
    let open = svg.find("<svg")?;
    let open_end = svg_tag_end(svg, open)?;
    let close = svg.rfind("</svg>")?;
    if close <= open_end {
        return None;
    }
    let attrs = root_attrs(&svg[open..open_end]);
    let inner = svg[open_end..close].trim_end_matches('\n').to_string();
    Some((attrs, inner))
}

/// The offset after the `>` of the tag opened at `at`, respecting quoted attribute values.
fn svg_tag_end(src: &str, at: usize) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (i, c) in src[at..].char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '>') => return Some(at + i + 1),
            _ => {}
        }
    }
    None
}

/// Presentation attributes of an `<svg …>` open tag, excluding its namespace and viewport size.
fn root_attrs(tag: &str) -> String {
    let bytes = tag.as_bytes();
    let mut out = Vec::new();
    let mut i = tag.find("<svg").map(|i| i + 4).unwrap_or(0);
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'>' || bytes[i] == b'/' {
            break;
        }
        let key_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' && bytes[i] != b'>' && bytes[i] != b'/' {
            i += 1;
        }
        let key = &tag[key_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let Some(&quote) = bytes.get(i) else { break };
        if quote != b'"' && quote != b'\'' {
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                i += 1;
            }
            continue;
        }
        i += 1;
        let value_start = i;
        let Some(rel) = tag[i..].find(quote as char) else { break };
        i += rel;
        let value = &tag[value_start..i];
        i += 1;
        if !matches!(key, "xmlns" | "width" | "height" | "viewBox") {
            out.push(format!("{key}=\"{value}\""));
        }
    }
    out.join(" ")
}

/// The `Cursor` variant's name without `RotateToward`'s payload (`RotateToward(3)` →
/// `RotateToward`), which keys a `cursors.toml` entry.
fn variant(c: Cursor) -> String {
    let debug = format!("{c:?}");
    debug.chars().take_while(|c| c.is_ascii_alphanumeric()).collect()
}

/// `what` for XML text and attribute values.
fn esc(what: &str) -> String {
    what.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// `what` for a TOML basic string's content.
fn esc_toml(what: &str) -> String {
    what.replace('\\', "\\\\").replace('"', "\\\"")
}

/// What `cursors.toml` says about a cursor, for the exported manifest; `index` is the entry's
/// position in file order, which sorts the sheet's groups by first appearance.
#[derive(Default)]
struct Doc {
    index: usize,
    group: String,
    designer: bool,
    shown_when: Vec<String>,
    hotspot: String,
    look: Option<String>,
}

/// The `cursors.toml` entries by cursor id.
fn docs() -> BTreeMap<String, Doc> {
    let mut out: BTreeMap<String, Doc> = BTreeMap::new();
    let mut doc: Option<(String, Doc)> = None;
    let mut in_list = false;
    for raw in include_str!("../../../tools/src/cursors.toml").lines() {
        let line = raw.trim();
        if let Some((_, d)) = doc.as_mut()
            && in_list
        {
            if line.starts_with(']') {
                in_list = false;
            } else if let Some(item) = line.strip_prefix('"').and_then(|l| l.trim_end_matches(',').strip_suffix('"')) {
                d.shown_when.push(item.replace("\\\"", "\""));
            }
            continue;
        }
        if line == "[[cursor]]" {
            if let Some((id, d)) = doc.take() {
                out.insert(id, d);
            }
            let index = out.len();
            doc = Some((String::new(), Doc { index, designer: true, ..Doc::default() }));
            continue;
        }
        let (Some((id, d)), Some((key, value))) = (doc.as_mut(), line.split_once('=')) else { continue };
        let value = value.trim();
        match key.trim() {
            "id" => *id = value.trim_matches('"').to_string(),
            "group" => d.group = value.trim_matches('"').to_string(),
            "hotspot" => d.hotspot = value.trim_matches('"').to_string(),
            "look" => d.look = Some(value.trim_matches('"').to_string()),
            "designer" => d.designer = value != "false",
            "shown_when" => {
                if value.starts_with('[') && value.ends_with(']') {
                    d.shown_when = value[1..value.len() - 1]
                        .split("\",")
                        .filter_map(|i| i.trim().trim_start_matches('"').strip_suffix('"').map(str::to_string))
                        .collect();
                } else {
                    in_list = true;
                }
            }
            _ => {}
        }
    }
    if let Some((id, d)) = doc {
        out.insert(id, d);
    }
    out
}

/// The exported `manifest.toml`: each frame's `cursors.toml` context plus the look `map.toml`
/// resolved for it.
fn manifest(docs: &BTreeMap<String, Doc>) -> String {
    let mut out = String::from(
        "# Written by `ui.cursors.export`: the context of each frame of sheet.svg. Do not edit —\n\
        # it is regenerated on every export.\n\napp = \"VectorCraft\"\n",
    );
    for c in Cursor::all_variations() {
        let id = c.design_id();
        let doc = docs.get(&variant(c));
        let _ = writeln!(out, "\n[[cursor]]\nid = \"{id}\"");
        if let Some(d) = doc {
            let _ = writeln!(out, "group = \"{}\"\ndesigner = {}", esc_toml(&d.group), d.designer);
            if !d.shown_when.is_empty() {
                out.push_str("shown_when = [\n");
                for s in &d.shown_when {
                    let _ = writeln!(out, "    \"{}\",", esc_toml(s));
                }
                out.push_str("]\n");
            }
            let _ = writeln!(out, "hotspot = \"{}\"", esc_toml(&d.hotspot));
            if let Some(look) = &d.look {
                let _ = writeln!(out, "look = \"{}\"", esc_toml(look));
            }
        }
        match (map::find(&id), tool_cursor(c)) {
            (Some(map::Art::Tool { icon, hotspot, badge }), _) => {
                let _ = writeln!(out, "art = \"tool\"\nicon = \"{icon}\"\nicon_hotspot = [{}, {}]", hotspot.x, hotspot.y);
                if let Some(b) = badge {
                    let _ = writeln!(out, "badge = \"{b:?}\"");
                }
            }
            (Some(map::Art::Pointer { pointer, icon, badge }), _) => {
                let _ = writeln!(out, "art = \"pointer\"\npointer = \"{pointer:?}\"\nicon = \"{icon}\"");
                if let Some(b) = badge {
                    let _ = writeln!(out, "badge = \"{b:?}\"");
                }
            }
            (Some(map::Art::Badged { badge }), _) => {
                let _ = writeln!(out, "art = \"badged\"\nbadge = \"{badge:?}\"");
            }
            (None, cb::Cursor::System(icon)) => {
                let _ = writeln!(out, "art = \"system\"\nsystem = \"{icon:?}\"");
            }
            (None, cb::Cursor::Painted(_)) => {
                out.push_str("art = \"painted\"\n");
            }
            (None, _) => {
                out.push_str("art = \"unknown\"\n");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_parts_skips_xml_declaration_before_the_root() {
        let svg = "<?xml version=\"1.0\"?>\n<!-- icon -->\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#000\"><path d=\"M2 2H22\"/></svg>\n";
        let (attrs, inner) = svg_parts(svg).unwrap_or_default();
        assert_eq!(attrs, "fill=\"none\" stroke=\"#000\"");
        assert_eq!(inner.trim(), "<path d=\"M2 2H22\"/>");
    }
}
