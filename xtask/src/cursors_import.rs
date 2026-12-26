//! `cargo xtask cursors-import DIR`: import polished cursor art back into the app.
//!
//! `DIR` is an export dir (`ui.cursors.export` wrote `sheet.svg` and `manifest.toml` there) or a
//! directory of `<design id>.svg` files. Every frame whose `<g data-icon>` holds art becomes a
//! `cursor-<id>.svg` under `assets/cursors`, gets its row in `assets/cursors/map.toml` upserted
//! (icon + hotspot; an imported drawing is a complete cursor, so any `badge` or `pointer`
//! wrapper the old row had is removed) and is attributed in `ASSETS.md`. A frame still holding
//! only its export reference is skipped, so a round trip changes nothing that wasn't redrawn.

use std::path::{Path, PathBuf};

use crate::cursors;

pub const MAP: &str = "assets/cursors/map.toml";
pub const ASSETS: &str = "assets/cursors";
pub const ATTRIBUTION: &str = "ASSETS.md";

/// The side of the 24-unit icon box the app draws cursor icons in.
const ICON: f32 = 24.0;
/// The side of a sheet frame's art square, in sheet units.
const CELL: f32 = 112.0;

/// One imported cursor icon: the art in its 24-unit box and the hotspot the click lands on, in
/// those units.
struct Imported {
    id: String,
    icon: String,
    inner: String,
    hotspot: [f32; 2],
    /// Presentation attributes to keep on the written `<svg>` root, when the sheet carried them.
    attrs: Option<String>,
}

pub fn run(root: &Path, dir: &Path) -> Result<(), String> {
    let enum_src = std::fs::read_to_string(root.join(cursors::ENUM_FILE)).map_err(|e| format!("{}: {e}", cursors::ENUM_FILE))?;
    let ids = design_ids(&enum_src);
    let map_path = root.join(MAP);
    let map_src = std::fs::read_to_string(&map_path).map_err(|e| format!("{MAP}: {e}"))?;
    let mut imported = collect(dir, &ids, &map_src)?;
    if imported.is_empty() {
        println!("cursors-import: nothing to import from {}", dir.display());
        return Ok(());
    }
    resolve_shared_icons(&mut imported);
    let mut map = map_src;
    let mut attribution = std::fs::read_to_string(root.join(ATTRIBUTION)).map_err(|e| format!("{ATTRIBUTION}: {e}"))?;
    let mut wrote = 0;
    for art in &imported {
        let path = root.join(ASSETS).join(format!("{}.svg", art.icon));
        let root_attrs = root_attrs_markup(art);
        let file =
            format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\"{root_attrs}>{}</svg>\n", art.inner);
        let unchanged = std::fs::read_to_string(&path).is_ok_and(|old| {
            old == file
                || (svg_root_attrs(&old).as_deref() == Some(root_attrs.trim_start())
                    && svg_inner(&old).is_some_and(|existing| existing.trim() == art.inner.trim()))
        });
        if unchanged {
            println!("  {}: unchanged", art.icon);
        } else {
            std::fs::write(&path, &file).map_err(|e| format!("{}: {e}", path.display()))?;
            println!("  {}: wrote {} (hotspot {} {})", art.icon, path.display(), art.hotspot[0], art.hotspot[1]);
            wrote += 1;
        }
        upsert_map(&mut map, art);
        attribution = attribute(attribution, &art.icon);
    }
    std::fs::write(&map_path, map).map_err(|e| format!("{MAP}: {e}"))?;
    std::fs::write(root.join(ATTRIBUTION), attribution).map_err(|e| format!("{ATTRIBUTION}: {e}"))?;
    println!("cursors-import: {} cursor(s), {wrote} file(s) written", imported.len());
    Ok(())
}

/// The design ids the app knows: the `Cursor` variants, with `RotateToward` expanded to its
/// octants (`RotateToward0`…`RotateToward7`).
fn design_ids(enum_src: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for v in cursors::variants(enum_src) {
        if v.name == "RotateToward" {
            out.extend((0..8).map(|o| format!("RotateToward{o}")));
        } else {
            out.push(v.name);
        }
    }
    out
}

/// Every variation's imported art from `dir`: the frames of its `sheet.svg` when it has one,
/// else each `<design id>.svg` it holds (or `dir` itself when it is one such file).
fn collect(dir: &Path, ids: &[String], map_src: &str) -> Result<Vec<Imported>, String> {
    if dir.is_file() {
        let id = dir.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let src = std::fs::read_to_string(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        return Ok(standalone(&src, &id, ids, map_src).into_iter().collect());
    }
    let sheet = dir.join("sheet.svg");
    if sheet.is_file() {
        let src = std::fs::read_to_string(&sheet).map_err(|e| format!("{}: {e}", sheet.display()))?;
        return Ok(sheet_frames(&src, ids, map_src));
    }
    let mut files: Vec<PathBuf> = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|x| x == "svg") {
            files.push(path);
        }
    }
    files.sort();
    let mut out: Vec<Imported> = Vec::new();
    for file in files {
        let id = file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let src = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        match standalone(&src, &id, ids, map_src) {
            Some(art) => out.push(art),
            None if ids.contains(&id) => eprintln!("warning: {}: no icon art, skipped", file.display()),
            None => eprintln!("warning: {}: not a cursor design id, skipped", file.display()),
        }
    }
    Ok(out)
}

/// Every frame in a `sheet.svg` whose id names a `Cursor` variation, anywhere in the tree (an
/// editor may wrap the frames in layers). The first frame for an id wins.
fn sheet_frames(src: &str, ids: &[String], map_src: &str) -> Vec<Imported> {
    let mut out: Vec<Imported> = Vec::new();
    let mut at = 0;
    while let Some((open, end)) = next_open_tag(src, at) {
        let tag = &src[open..end];
        if tag_name(tag) == "g"
            && let Some(id) = attr(tag, "id")
            && ids.contains(&id)
        {
            if out.iter().any(|art| art.id == id) {
                at = end;
                continue;
            }
            if let Some(((inner_start, inner_end), after)) = group_inner(src, open)
                && let Some(art) = frame(&src[inner_start..inner_end], &id, ids, map_src)
            {
                out.push(art);
                at = after;
                continue;
            }
        }
        at = end;
    }
    out
}

/// A `sheet.svg` frame (`<g id="X">…</g>` inner markup) as an imported icon: the children of its
/// `<g data-icon>` are the icon's art in the 24-unit box; the `.hot` path's cross records the
/// hotspot. Frames with no new art import nothing.
fn frame(inner: &str, id: &str, ids: &[String], map_src: &str) -> Option<Imported> {
    if !ids.iter().any(|known| known == id) {
        return None;
    }
    let marker = marker(inner);
    if let Some(group) = icon_group(inner) {
        let art = inner[group.inner_start..group.inner_end].trim();
        if !art.is_empty() {
            let tag = &inner[group.tag_start..group.tag_end];
            return normalize(art, tag, marker, id, map_src, Some(CELL), "");
        }
    }
    // Art drawn directly in the frame (or a frame redrawn without its data-icon group): the
    // art region (the 112-unit square around the marker) is the icon box. The export reference
    // and chrome are stripped, and an empty data-icon box contributes nothing.
    let art = chrome_free(inner);
    if art.is_empty() {
        return None;
    }
    let hotspot =
        marker.map(|(mx, my)| [round(mx * ICON / CELL), round(my * ICON / CELL)]).or_else(|| hotspot_of(id, map_src)).unwrap_or([12.0, 12.0]);
    let inner = format!("<g transform=\"scale({:.6})\">{}</g>", ICON / CELL, art);
    Some(Imported { id: id.to_string(), icon: icon_of(id, map_src), inner, hotspot, attrs: None })
}

/// A standalone `<id>.svg` file's art: the children of its `<g data-icon>` if it has one (a
/// re-exported frame), else the whole drawing. The file's `viewBox` maps onto the icon's 24-unit
/// box; its `.hot` marker, when present, is the hotspot in the file's own units.
fn standalone(src: &str, id: &str, ids: &[String], map_src: &str) -> Option<Imported> {
    if !ids.iter().any(|known| known == id) {
        return None;
    }
    let marker = marker(src);
    let art_region = view_box(src).map(|(_, _, w, _)| w).filter(|w| *w > 0.0);
    if let Some(group) = icon_group(src) {
        let art = src[group.inner_start..group.inner_end].trim();
        if !art.is_empty() {
            let tag = &src[group.tag_start..group.tag_end];
            return normalize(art, tag, marker, id, map_src, art_region, &root_attrs_of_svg(src));
        }
    }
    let inner = svg_inner(src)?;
    let art = chrome_free(&inner);
    if art.is_empty() {
        return None;
    }
    let (min_x, min_y, w, _) = view_box(src).unwrap_or((0.0, 0.0, ICON, ICON));
    let (inner, hotspot) = if (w - ICON).abs() < f32::EPSILON && min_x == 0.0 && min_y == 0.0 {
        (art, marker.map(|(mx, my)| [round(mx), round(my)]))
    } else if w > 0.0 {
        let s = ICON / w;
        let inner = format!("<g transform=\"translate({:.6},{:.6}) scale({s:.6})\">{art}</g>", -min_x * s, -min_y * s);
        (inner, marker.map(|(mx, my)| [round((mx - min_x) * s), round((my - min_y) * s)]))
    } else {
        (art, marker.map(|(mx, my)| [round(mx), round(my)]))
    };
    let hotspot = hotspot.or_else(|| hotspot_of(id, map_src)).unwrap_or([12.0, 12.0]);
    Some(Imported { id: id.to_string(), icon: icon_of(id, map_src), inner, hotspot, attrs: Some(root_attrs_of_svg(src)) })
}

/// Keeps `art` in the icon's 24-unit box, converting from the editor's geometry when needed.
/// `region` is the side of the sheet's art square (`None` when the file has no viewBox); a
/// group with no linear transform has had its transform applied to the geometry by the editor, so
/// the geometry is in that square's units and must be scaled down; otherwise the group's transform
/// maps the 24-unit art box onto the sheet and only the hotspot needs its inverse. A current
/// export also stores its placement in `data-place` on a nested `data-icon` group: the group's
/// own transform is then designer artwork to preserve, and only the placement is undone from the
/// marker.
fn normalize(
    art: &str,
    tag: &str,
    marker: Option<(f32, f32)>,
    id: &str,
    map_src: &str,
    region: Option<f32>,
    fallback_root_attrs: &str,
) -> Option<Imported> {
    let xf = match attr(tag, "transform") {
        Some(t) => parse_transform(&t).unwrap_or(Affine::IDENTITY),
        None => Affine::IDENTITY,
    };
    let (inner, hotspot) = if let Some(place) = attr(tag, "data-place").and_then(|t| parse_transform(&t)) {
        let inner = match attr(tag, "transform") {
            Some(local) if parse_transform(&local).is_some_and(|t| !t.is_identity()) => {
                format!("<g transform=\"{}\">{art}</g>", escape_attr(&local))
            }
            _ => art.to_string(),
        };
        let inverse = place.inverse()?;
        let hotspot = marker.map(|(mx, my)| {
            let (hx, hy) = inverse.apply(mx, my);
            [round(hx), round(hy)]
        });
        (inner, hotspot)
    } else if xf.linear_is_identity() {
        let region = region.filter(|r| *r > 0.0)?;
        let s = ICON / region;
        let inner = format!("<g transform=\"scale({s:.6})\">{art}</g>");
        let hotspot = marker.map(|(mx, my)| [round(mx * s), round(my * s)]);
        (inner, hotspot)
    } else {
        let inverse = xf.inverse()?;
        let hotspot = marker.map(|(mx, my)| {
            let (hx, hy) = inverse.apply(mx, my);
            [round(hx), round(hy)]
        });
        (art.to_string(), hotspot)
    };
    let hotspot = hotspot.or_else(|| hotspot_of(id, map_src)).unwrap_or([12.0, 12.0]);
    let attrs = presentation_attrs(tag, fallback_root_attrs);
    Some(Imported { id: id.to_string(), icon: icon_of(id, map_src), inner, hotspot, attrs: Some(attrs) })
}

/// The `<g data-icon>` element of `src`, if it has one: its open tag and inner content ranges.
struct IconGroup {
    tag_start: usize,
    tag_end: usize,
    inner_start: usize,
    inner_end: usize,
}

fn icon_group(src: &str) -> Option<IconGroup> {
    let mut at = 0;
    while let Some((open, end)) = next_open_tag(src, at) {
        let tag = &src[open..end];
        if tag_name(tag) == "g" && attr(tag, "data-icon").is_some() {
            if is_self_closing(tag) {
                return Some(IconGroup { tag_start: open, tag_end: end, inner_start: end, inner_end: end });
            }
            let ((start, stop), _) = group_inner(src, open)?;
            return Some(IconGroup { tag_start: open, tag_end: end, inner_start: start, inner_end: stop });
        }
        at = end;
    }
    None
}

/// The `<g>` opened at `open` (the index of its `<`): its inner content's range and the offset
/// after its `</g>`. A self-closing `<g …/>` has no inner.
fn group_inner(src: &str, open: usize) -> Option<((usize, usize), usize)> {
    let open_end = tag_end(src, open)?;
    if is_self_closing(&src[open..open_end]) {
        return Some(((open_end, open_end), open_end));
    }
    let mut depth = 1;
    let mut at = open_end;
    while let Some(lt) = src[at..].find('<').map(|i| at + i) {
        if src[lt..].starts_with("<!--") {
            at = src[lt..].find("-->").map(|i| lt + i + 3)?;
            continue;
        }
        if src[lt..].starts_with("<![CDATA[") {
            at = src[lt..].find("]]>").map(|i| lt + i + 3)?;
            continue;
        }
        let end = tag_end(src, lt)?;
        let tag = &src[lt..end];
        if tag.starts_with("</") {
            if tag_name(tag) == "g" {
                depth -= 1;
                if depth == 0 {
                    return Some(((open_end, lt), end));
                }
            }
        } else if tag_name(tag) == "g" && !is_self_closing(tag) {
            depth += 1;
        }
        at = end;
    }
    None
}

/// The offset after the tag that opens at `at`, quotes respected.
fn tag_end(src: &str, at: usize) -> Option<usize> {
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

/// The next opening tag (`<name …>`, not a closing tag, comment or declaration) from `from`:
/// its start and the offset after its `>`.
fn next_open_tag(src: &str, from: usize) -> Option<(usize, usize)> {
    let mut at = from;
    while let Some(lt) = src[at..].find('<').map(|i| at + i) {
        if src[lt..].starts_with("<!--") {
            at = src[lt..].find("-->").map(|i| lt + i + 3)?;
            continue;
        }
        if src[lt..].starts_with("<![CDATA[") {
            at = src[lt..].find("]]>").map(|i| lt + i + 3)?;
            continue;
        }
        let rest = &src[lt..];
        if rest.starts_with("</") || rest.starts_with("<?") || rest.starts_with("<!") {
            at = tag_end(src, lt)?;
            continue;
        }
        let end = tag_end(src, lt)?;
        if rest.as_bytes().get(1).is_some_and(|b| b.is_ascii_alphabetic()) {
            return Some((lt, end));
        }
        at = end;
    }
    None
}

/// Whether the tag slice `<…>` ends with `/>`.
fn is_self_closing(tag: &str) -> bool {
    tag.trim_end().ends_with("/>")
}

/// The element name of a tag slice (`<path …>` or `</path>`), empty when absent.
fn tag_name(tag: &str) -> &str {
    let rest = tag.strip_prefix('<').unwrap_or(tag);
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    let end = rest.find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>').unwrap_or(rest.len());
    &rest[..end]
}

/// Attribute `name` of the open tag slice `tag`, with XML entities decoded.
fn attr(tag: &str, name: &str) -> Option<String> {
    let bytes = tag.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i] != b'<' {
        i += 1;
    }
    i += 1;
    // Skip the element name.
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' && bytes[i] != b'/' {
        i += 1;
    }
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
            if key == name {
                return Some(String::new());
            }
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let Some(&quote) = bytes.get(i) else { break };
        let value = if quote == b'"' || quote == b'\'' {
            i += 1;
            let start = i;
            let end = tag[i..].find(quote as char).map(|o| i + o)?;
            i = end + 1;
            &tag[start..end]
        } else {
            let start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                i += 1;
            }
            &tag[start..i]
        };
        if key == name {
            return Some(unescape(value));
        }
    }
    None
}

/// XML entities in an attribute value, decoded.
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let Some(semi) = tail.find(';') else {
            out.push_str(tail);
            return out;
        };
        let entity = &tail[1..semi];
        match entity {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ => {
                out.push('&');
                out.push_str(entity);
                out.push(';');
            }
        }
        rest = &tail[semi + 1..];
    }
    out.push_str(rest);
    out
}

/// An affine transform `matrix(a b c d e f)`: `x' = a x + c y + e`, `y' = b x + d y + f`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Affine {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    f: f32,
}

impl Affine {
    const IDENTITY: Affine = Affine { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    fn apply(self, x: f32, y: f32) -> (f32, f32) {
        (self.a * x + self.c * y + self.e, self.b * x + self.d * y + self.f)
    }

    /// `self` after `o`: `(self ∘ o)(p) = self(o(p))`.
    fn mul(self, o: Affine) -> Affine {
        Affine {
            a: self.a * o.a + self.c * o.b,
            b: self.b * o.a + self.d * o.b,
            c: self.a * o.c + self.c * o.d,
            d: self.b * o.c + self.d * o.d,
            e: self.a * o.e + self.c * o.f + self.e,
            f: self.b * o.e + self.d * o.f + self.f,
        }
    }

    fn inverse(self) -> Option<Affine> {
        let det = self.a * self.d - self.b * self.c;
        if !det.is_finite() || det.abs() < 1e-9 {
            return None;
        }
        let a = self.d / det;
        let b = -self.b / det;
        let c = -self.c / det;
        let d = self.a / det;
        Some(Affine { a, b, c, d, e: -(a * self.e + c * self.f), f: -(b * self.e + d * self.f) })
    }

    /// Whether the linear part is the identity (translation aside): an editor that applied the
    /// group's transform to its geometry leaves no scale here.
    fn linear_is_identity(self) -> bool {
        (self.a - 1.0).abs() < 1e-4 && self.b.abs() < 1e-4 && self.c.abs() < 1e-4 && (self.d - 1.0).abs() < 1e-4
    }

    fn is_identity(self) -> bool {
        self.linear_is_identity() && self.e.abs() < 1e-4 && self.f.abs() < 1e-4
    }
}

/// `translate`, `scale`, `matrix`, `rotate`, `skewX` and `skewY` transform lists composed left to
/// right, as SVG draws them. `None` when a function is malformed.
fn parse_transform(src: &str) -> Option<Affine> {
    let mut out = Affine::IDENTITY;
    let mut rest = src.trim();
    while !rest.is_empty() {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
        if rest.is_empty() {
            break;
        }
        let name_end = rest.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(rest.len());
        let name = &rest[..name_end];
        let after = rest[name_end..].trim_start();
        let args = after.strip_prefix('(')?;
        let close = args.find(')')?;
        let nums: Vec<f32> = args[..close]
            .split(|c: char| c.is_ascii_whitespace() || c == ',')
            .filter(|part| !part.is_empty())
            .filter_map(|part| part.parse::<f32>().ok())
            .collect();
        let next = match name {
            "translate" => match nums[..] {
                [x] => Affine { e: x, ..Affine::IDENTITY },
                [x, y, ..] => Affine { e: x, f: y, ..Affine::IDENTITY },
                _ => return None,
            },
            "scale" => match nums[..] {
                [s] => Affine { a: s, d: s, ..Affine::IDENTITY },
                [sx, sy, ..] => Affine { a: sx, d: sy, ..Affine::IDENTITY },
                _ => return None,
            },
            "matrix" => match nums[..] {
                [a, b, c, d, e, f, ..] => Affine { a, b, c, d, e, f },
                _ => return None,
            },
            "rotate" => match nums[..] {
                [angle] => rotation(angle),
                [angle, cx, cy, ..] => {
                    let t1 = Affine { e: cx, f: cy, ..Affine::IDENTITY };
                    let t2 = Affine { e: -cx, f: -cy, ..Affine::IDENTITY };
                    t1.mul(rotation(angle)).mul(t2)
                }
                _ => return None,
            },
            "skewX" => match nums[..] {
                [angle] => Affine { c: angle.to_radians().tan(), ..Affine::IDENTITY },
                _ => return None,
            },
            "skewY" => match nums[..] {
                [angle] => Affine { b: angle.to_radians().tan(), ..Affine::IDENTITY },
                _ => return None,
            },
            _ => return None,
        };
        out = out.mul(next);
        rest = &args[close + 1..];
    }
    Some(out)
}

fn rotation(deg: f32) -> Affine {
    let (sin, cos) = deg.to_radians().sin_cos();
    Affine { a: cos, b: sin, c: -sin, d: cos, e: 0.0, f: 0.0 }
}

/// The `.hot` path's cross centre inside `src` (the hotspot marker the export draws), or `None`
/// when there is none. The path's own transform (if an editor moved it with one) is applied.
fn marker(src: &str) -> Option<(f32, f32)> {
    let mut at = 0;
    while let Some((open, end)) = next_open_tag(src, at) {
        let tag = &src[open..end];
        if attr(tag, "class").is_some_and(|c| c.split_whitespace().any(|word| word == "hot"))
            && let Some(d) = attr(tag, "d")
            && let Some(point) = marker_point(&d)
        {
            let xf = match attr(tag, "transform") {
                Some(t) => parse_transform(&t).unwrap_or(Affine::IDENTITY),
                None => Affine::IDENTITY,
            };
            return Some(xf.apply(point.0, point.1));
        }
        at = end;
    }
    None
}

/// The first coordinate pair of a path `d` starting with `M`. Numbers are scanned out of the
/// path data so minified paths (`M56,56l-6,0…`) parse the same as spaced ones.
fn marker_point(d: &str) -> Option<(f32, f32)> {
    let rest = d.trim_start().strip_prefix(['M', 'm'])?;
    let mut nums: Vec<f32> = Vec::new();
    let mut token = String::new();
    for ch in rest.chars() {
        let number_char = ch.is_ascii_digit() || matches!(ch, '.' | '+' | '-');
        let exponent = !token.is_empty() && matches!(ch, 'e' | 'E') && !token.contains(['e', 'E']);
        if number_char || exponent {
            token.push(ch);
        } else if !token.is_empty() {
            if let Ok(n) = token.parse::<f32>() {
                nums.push(n);
                if nums.len() == 2 {
                    break;
                }
            }
            token.clear();
        }
    }
    if nums.len() < 2
        && let Ok(n) = token.parse::<f32>()
    {
        nums.push(n);
    }
    let [x, y, ..] = nums[..] else {
        return None;
    };
    (x.is_finite() && y.is_finite()).then_some((x, y))
}

/// `src` minus the export's chrome: the `.cell` and `.box` frames, the `.hot` marker, labels,
/// system texts, the `data-role="ref"` reference art and comments — none of it is icon art.
fn chrome_free(src: &str) -> String {
    strip_elements(src, |tag| {
        attr(tag, "data-role").is_some_and(|role| role == "ref")
            || attr(tag, "data-icon").is_some()
            || attr(tag, "class")
                .is_some_and(|class| class.split_whitespace().any(|word| matches!(word, "cell" | "box" | "hot" | "sys" | "ghead" | "lbl")))
    })
    .trim()
    .to_string()
}

/// `src` minus every element whose open tag `drop` accepts (paired or self-closing) and every
/// comment.
fn strip_elements(src: &str, drop: impl Fn(&str) -> bool) -> String {
    let mut out = String::new();
    let mut at = 0;
    while at < src.len() {
        let Some(rel) = src[at..].find('<') else {
            out.push_str(&src[at..]);
            break;
        };
        let lt = at + rel;
        out.push_str(&src[at..lt]);
        if src[lt..].starts_with("<!--") {
            at = src[lt..].find("-->").map(|i| lt + i + 3).unwrap_or(src.len());
            continue;
        }
        if src[lt..].starts_with("<![CDATA[") {
            if let Some(end) = src[lt..].find("]]>").map(|i| lt + i + 3) {
                out.push_str(&src[lt..end]);
                at = end;
            } else {
                out.push_str(&src[lt..]);
                break;
            }
            continue;
        }
        let Some(end) = tag_end(src, lt) else {
            out.push_str(&src[lt..]);
            break;
        };
        let tag = &src[lt..end];
        if drop(tag) {
            if is_self_closing(tag) {
                at = end;
            } else if let Some(after) = skip_element(src, lt, end) {
                at = after;
            } else {
                at = end;
            }
            continue;
        }
        out.push_str(tag);
        at = end;
    }
    out
}

/// The offset after the element opened at `open` (whose tag ends at `end`) closes, matching
/// nesting of the same element name.
fn skip_element(src: &str, open: usize, end: usize) -> Option<usize> {
    let tag = &src[open..end];
    if is_self_closing(tag) {
        return Some(end);
    }
    let name = tag_name(tag).to_string();
    let mut depth = 1usize;
    let mut at = end;
    while let Some(lt) = src[at..].find('<').map(|i| at + i) {
        if src[lt..].starts_with("<!--") {
            at = src[lt..].find("-->").map(|i| lt + i + 3)?;
            continue;
        }
        if src[lt..].starts_with("<![CDATA[") {
            at = src[lt..].find("]]>").map(|i| lt + i + 3)?;
            continue;
        }
        let tag_end_at = tag_end(src, lt)?;
        let tag = &src[lt..tag_end_at];
        if tag.starts_with("</") {
            if tag_name(tag) == name {
                depth -= 1;
                if depth == 0 {
                    return Some(tag_end_at);
                }
            }
        } else if tag_name(tag) == name && !is_self_closing(tag) {
            depth += 1;
        }
        at = tag_end_at;
    }
    None
}

/// The `<svg>` element's inner content, or `None` without one.
fn svg_inner(src: &str) -> Option<String> {
    let open = src.find("<svg")?;
    let start = tag_end(src, open)?;
    let end = src.rfind("</svg")?;
    (end > start).then(|| src[start..end].to_string())
}

/// The root `<svg>`'s `viewBox` (minimum x and y, width and height), `None` without one.
fn view_box(src: &str) -> Option<(f32, f32, f32, f32)> {
    let open = src.find("<svg")?;
    let end = tag_end(src, open)?;
    let vb = attr(&src[open..end], "viewBox")?;
    let nums: Vec<f32> =
        vb.split(|c: char| c.is_ascii_whitespace() || c == ',').filter(|part| !part.is_empty()).filter_map(|part| part.parse::<f32>().ok()).collect();
    if let [x, y, w, h, ..] = nums[..] { Some((x, y, w, h)) } else { None }
}

/// The icon name `map.toml`'s row for `id` uses when it is an app asset, else
/// `cursor-<kebab id>`.
fn icon_of(id: &str, map_src: &str) -> String {
    row(map_src, id).and_then(|r| field(&r, "icon")).filter(|icon| icon.starts_with("cursor-")).unwrap_or_else(|| format!("cursor-{}", kebab(id)))
}

/// The hotspot `map.toml`'s row for `id` sets, when it sets one.
fn hotspot_of(id: &str, map_src: &str) -> Option<[f32; 2]> {
    let value = field(&row(map_src, id)?, "hotspot")?;
    let nums: Vec<f32> = value.trim_matches(['[', ']']).split(',').filter_map(|n| n.trim().parse().ok()).collect();
    if let [x, y, ..] = nums[..] { Some([x, y]) } else { None }
}

/// The `[[cursor]]` block of `map_src` whose `id` is `id` (the block's lines, for rewriting).
fn row(map_src: &str, id: &str) -> Option<String> {
    let mut block = String::new();
    let mut inside = false;
    for line in map_src.lines() {
        if line.trim() == "[[cursor]]" {
            if inside && field(&block, "id").as_deref() == Some(id) {
                return Some(block);
            }
            inside = true;
            block.clear();
            continue;
        }
        if inside {
            block.push_str(line);
            block.push('\n');
        }
    }
    (inside && field(&block, "id").as_deref() == Some(id)).then_some(block)
}

/// `name`'s unquoted value in a `[[cursor]]` block's text.
fn field(block: &str, name: &str) -> Option<String> {
    for line in block.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        if key.trim() == name {
            return Some(value.trim().trim_matches('"').to_string());
        }
    }
    None
}

/// A hotspot number the way the seeded map writes it: whole numbers keep one decimal (`2.0`), a
/// fraction prints as it is (`2.5`).
fn num(v: f32) -> String {
    if v == v.trunc() { format!("{v:.1}") } else { format!("{v}") }
}

/// Upserts `art`'s `[[cursor]]` row in `map_src`. The imported drawing is a complete cursor, so
/// the row gets `icon` and `hotspot` and loses any `badge` or `pointer` wrapper the old look
/// needed. A row `id` doesn't have is appended.
fn upsert_map(map_src: &mut String, art: &Imported) {
    let lines: Vec<&str> = map_src.split("[[cursor]]").collect();
    let mut out = String::new();
    let mut found = false;
    for (i, piece) in lines.iter().enumerate() {
        if i == 0 {
            out.push_str(piece);
            continue;
        }
        if !found && field(piece, "id").as_deref() == Some(art.id.as_str()) {
            found = true;
            let trailing = piece.chars().rev().take_while(|c| *c == '\n').count();
            let sep = if trailing >= 2 { "\n\n" } else { "\n" };
            out.push_str("[[cursor]]\n");
            out.push_str(&format!("id = \"{}\"\n", art.id));
            out.push_str(&format!("icon = \"{}\"\n", art.icon));
            out.push_str(&format!("hotspot = [{}, {}]{sep}", num(art.hotspot[0]), num(art.hotspot[1])));
        } else {
            out.push_str("[[cursor]]");
            out.push_str(piece);
        }
    }
    if !found {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        if !out.trim().is_empty() && !out.ends_with("\n\n") {
            out.push('\n');
        }
        out.push_str("[[cursor]]\n");
        out.push_str(&format!("id = \"{}\"\n", art.id));
        out.push_str(&format!("icon = \"{}\"\n", art.icon));
        out.push_str(&format!("hotspot = [{}, {}]\n", num(art.hotspot[0]), num(art.hotspot[1])));
    }
    *map_src = out;
}

/// The `ASSETS.md` text with `icon`'s row added (sorted among the other `assets/cursors/` rows)
/// when it has none.
fn attribute(src: String, icon: &str) -> String {
    let path = format!("`assets/cursors/{icon}.svg`");
    if src.contains(&path) {
        return src;
    }
    let row = format!("| {path} | VectorCraft contributors | Original work, drawn for VectorCraft | MIT OR Apache-2.0 | |");
    let mut lines: Vec<String> = src.lines().map(str::to_string).collect();
    // Sorted into the cursors block: before the first `assets/cursors/` row that sorts after it,
    // else after the last one.
    let at = lines
        .iter()
        .position(|l| l.contains("assets/cursors/") && *l > row)
        .or_else(|| lines.iter().rposition(|l| l.contains("assets/cursors/")).map(|i| i + 1));
    match at {
        Some(i) => lines.insert(i, row),
        None => lines.push(row),
    }
    let mut out = lines.join("\n");
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

/// The root presentation attributes to write on an imported asset's `<svg>`.
fn root_attrs_markup(art: &Imported) -> String {
    match &art.attrs {
        Some(attrs) if !attrs.is_empty() => format!(" {attrs}"),
        Some(_) => String::new(),
        None => " fill=\"none\" stroke-linecap=\"round\" stroke-linejoin=\"round\"".to_string(),
    }
}

/// The artwork file the importer writes for `art`, used both for conflict grouping and output.
fn written_art(art: &Imported) -> String {
    let root_attrs = root_attrs_markup(art);
    format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\"{root_attrs}>{}</svg>\n", art.inner)
}

/// Separate destination assets when independently imported variations disagree about shared art.
/// Variations that resolve to the same icon keep sharing it only while their written artwork is
/// identical.
fn resolve_shared_icons(imported: &mut [Imported]) {
    let mut groups: std::collections::BTreeMap<String, Vec<usize>> = std::collections::BTreeMap::new();
    for (i, art) in imported.iter().enumerate() {
        groups.entry(art.icon.clone()).or_default().push(i);
    }
    for indices in groups.values().filter(|indices| indices.len() > 1) {
        let first = written_art(&imported[indices[0]]);
        if indices.iter().all(|&i| written_art(&imported[i]) == first) {
            continue;
        }
        for &i in indices {
            let own = format!("cursor-{}", kebab(&imported[i].id));
            if imported[i].icon != own {
                imported[i].icon = own;
            }
        }
    }
}

/// All attributes of an opening tag, in order, with XML entities decoded.
fn all_attrs(tag: &str) -> Vec<(String, String)> {
    let bytes = tag.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() && bytes[i] != b'<' {
        i += 1;
    }
    i += 1;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' && bytes[i] != b'/' {
        i += 1;
    }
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
        let key = tag[key_start..i].to_string();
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
        let value = if quote == b'"' || quote == b'\'' {
            i += 1;
            let start = i;
            let Some(rel) = tag[i..].find(quote as char) else { break };
            i += rel;
            let value = tag[start..i].to_string();
            i += 1;
            value
        } else {
            let start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                i += 1;
            }
            tag[start..i].to_string()
        };
        out.push((key, unescape(&value)));
    }
    out
}

fn escape_attr(value: &str) -> String {
    value.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;")
}

/// Presentation attributes of an `<svg>` open tag, excluding namespace and viewport size.
fn root_attrs(tag: &str) -> String {
    all_attrs(tag)
        .into_iter()
        .filter(|(key, _)| !matches!(key.as_str(), "xmlns" | "width" | "height" | "viewBox"))
        .map(|(key, value)| format!("{key}=\"{}\"", escape_attr(&value)))
        .collect::<Vec<_>>()
        .join(" ")
}

fn root_attrs_of_svg(src: &str) -> String {
    let Some(open) = src.find("<svg") else { return String::new() };
    let Some(end) = tag_end(src, open) else { return String::new() };
    root_attrs(&src[open..end])
}

fn svg_root_attrs(src: &str) -> Option<String> {
    let open = src.find("<svg")?;
    let end = tag_end(src, open)?;
    Some(root_attrs(&src[open..end]))
}

fn parse_attr_list(list: &str) -> Vec<(String, String)> {
    if list.trim().is_empty() {
        return Vec::new();
    }
    let synthetic = format!("<g {list}>");
    all_attrs(&synthetic)
}

fn merge_attr_pairs(out: &mut Vec<(String, String)>, pairs: Vec<(String, String)>) {
    for (key, value) in pairs {
        if let Some(existing) = out.iter_mut().find(|(known, _)| *known == key) {
            existing.1 = value;
        } else {
            out.push((key, value));
        }
    }
}

fn reserved_group_attr(key: &str) -> bool {
    matches!(
        key,
        "data-icon"
            | "data-hotspot"
            | "data-root-attrs"
            | "data-place"
            | "transform"
            | "id"
            | "class"
            | "xmlns"
            | "width"
            | "height"
            | "viewBox"
            | "version"
    )
}

/// The root presentation attributes for an edited icon group: root defaults (`fallback`), then
/// the export's stored attributes, then the group's current presentation attributes overriding
/// either where the editor changed them.
fn presentation_attrs(tag: &str, fallback: &str) -> String {
    let mut out = parse_attr_list(fallback);
    if let Some(stored) = attr(tag, "data-root-attrs") {
        merge_attr_pairs(&mut out, parse_attr_list(&stored));
    }
    let current = all_attrs(tag).into_iter().filter(|(key, _)| !reserved_group_attr(key)).collect();
    merge_attr_pairs(&mut out, current);
    out.into_iter().map(|(key, value)| format!("{key}=\"{}\"", escape_attr(&value))).collect::<Vec<_>>().join(" ")
}

/// `id` in kebab case (`PenAdd` → `pen-add`, `RotateToward3` → `rotate-toward3`).
fn kebab(id: &str) -> String {
    let mut out = String::new();
    for c in id.chars() {
        if c.is_ascii_uppercase() {
            if !out.is_empty() {
                out.push('-');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// `v` rounded to a tenth of a unit.
fn round(v: f32) -> f32 {
    (v * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENUM: &str = "pub enum Cursor {\n    #[default]\n    Arrow,\n    RotateToward(u8),\n    PenAdd,\n    Lasso,\n}\n";

    #[test]
    fn design_ids_expand_rotate_toward() {
        let ids = design_ids(ENUM);
        assert!(ids.iter().any(|id| id == "RotateToward3") && ids.iter().any(|id| id == "PenAdd"), "{ids:?}");
    }

    #[test]
    fn frame_reads_data_icon_children_and_marker_hotspot() {
        let ids = design_ids(ENUM);
        let inner = "<rect class=\"cell\" width=\"112\" height=\"112\"/><g data-icon data-hotspot=\"2 2\" transform=\"translate(40.0,40.0) scale(4.667)\"><path d=\"M2 2L8 8\"/></g><path class=\"hot\" d=\"M56.0,56.0 m-6,0 h12 m-6,-6 v12\"/>";
        let art = frame(inner, "PenAdd", &ids, "").unwrap();
        assert_eq!(art.inner, "<path d=\"M2 2L8 8\"/>");
        assert_eq!(art.icon, "cursor-pen-add");
        // marker (56,56) in a box translated (40,40) scaled 4.667 → (56-40)/4.667 ≈ 3.4
        assert!((art.hotspot[0] - 3.4).abs() < 0.15, "{:?}", art.hotspot);
    }

    #[test]
    fn empty_data_icon_frames_import_nothing() {
        let ids = design_ids(ENUM);
        let inner = "<rect class=\"cell\"/><image data-role=\"ref\" xlink:href=\"data:image/png;base64,AAAA\"/><g data-role=\"ref\"><path d=\"M0 0\"/></g><text class=\"lbl\">PenAdd</text><g data-icon transform=\"translate(0,0) scale(4.667)\"></g>";
        assert!(frame(inner, "PenAdd", &ids, "").is_none());
    }

    #[test]
    fn self_closing_nested_groups_do_not_break_art() {
        let ids = design_ids(ENUM);
        let inner = "<g data-icon=\"\" transform=\"translate(0,0) scale(4.667)\"><g transform=\"translate(1,1)\"/><path d=\"M2 2L8 8\"/></g><path class=\"hot\" d=\"M9.3,9.3 m-1,0 h2\"/>";
        let art = frame(inner, "PenAdd", &ids, "").expect("art");
        assert!(art.inner.contains("<g transform=\"translate(1,1)\"/>") && art.inner.contains("M2 2L8 8"), "{}", art.inner);
        assert_eq!(art.hotspot, [2.0, 2.0]);
    }

    #[test]
    fn marker_is_found_before_class_and_under_a_matrix() {
        let ids = design_ids(ENUM);
        let inner =
            "<g data-icon=\"\" transform=\"matrix(4.667,0,0,4.667,0,0)\"><path d=\"M2 2L8 8\"/></g><path d=\"M9.3,9.3 m-1,0 h2\" class=\"hot\"/>";
        let art = frame(inner, "PenAdd", &ids, "").expect("art");
        assert_eq!(art.hotspot, [2.0, 2.0]);
        let marker = marker("<path d=\"M10,14\" class=\"hot\" transform=\"translate(2,1)\"/>").expect("marker");
        assert_eq!(marker, (12.0, 15.0));
        assert_eq!(marker_point("M9.3,9.3l1,2m-1,-1"), Some((9.3, 9.3)));
        assert_eq!(marker_point("M1e1 2e1"), Some((10.0, 20.0)));
    }

    #[test]
    fn fallback_frame_drops_self_closing_chrome_without_eating_art() {
        let ids = design_ids(ENUM);
        let inner = "<rect class=\"cell\" width=\"112\" height=\"112\"/><rect class=\"box\" width=\"112\" height=\"112\"/><rect x=\"10\" y=\"10\" width=\"5\" height=\"5\"></rect><path class=\"hot\" d=\"M56,56 m-1,0 h2\"/>";
        let art = frame(inner, "PenAdd", &ids, "").expect("art");
        assert!(art.inner.contains("x=\"10\""), "{}", art.inner);
        assert!(!art.inner.contains("class=\"cell\"") && !art.inner.contains("class=\"box\""), "{}", art.inner);
        assert_eq!(art.hotspot, [12.0, 12.0]);
    }

    #[test]
    fn art_drawn_over_the_reference_is_imported_from_the_frame() {
        let ids = design_ids(ENUM);
        let inner = "<rect class=\"cell\" width=\"112\" height=\"112\"/><rect class=\"box\" width=\"112\" height=\"112\"/><g data-role=\"ref\"><circle cx=\"50\" cy=\"50\" r=\"9\"/></g><g data-icon=\"\" transform=\"translate(0,0) scale(4.667)\"></g><rect x=\"42\" y=\"42\" width=\"20\" height=\"20\" fill=\"#000\"/><path class=\"hot\" d=\"M56,56 m-1,0 h2\"/>";
        let art = frame(inner, "PenAdd", &ids, "").expect("drawn art");
        assert!(art.inner.contains("x=\"42\""), "{}", art.inner);
        assert!(!art.inner.contains("data-role=\"ref\"") && !art.inner.contains("data-icon"), "{}", art.inner);
        assert_eq!(art.hotspot, [12.0, 12.0]);
    }

    #[test]
    fn upsert_replaces_icon_and_hotspot_and_clears_the_old_wrapper() {
        let mut map =
            "[[cursor]]\nid = \"PenAdd\"\nicon = \"pen-tool\"\nhotspot = [2.0, 2.0]\nbadge = \"Add\"\n\n[[cursor]]\nid = \"Arrow\"\n".to_string();
        upsert_map(
            &mut map,
            &Imported { id: "PenAdd".into(), icon: "cursor-pen-add".into(), inner: String::new(), hotspot: [3.0, 4.0], attrs: None },
        );
        assert!(map.contains("icon = \"cursor-pen-add\""), "{map}");
        assert!(map.contains("hotspot = [3.0, 4.0]"), "{map}");
        assert!(!map.contains("badge = \"Add\""), "{map}");
        assert!(map.contains("id = \"Arrow\""), "{map}");
    }

    #[test]
    fn upsert_appends_a_row_for_an_id_the_map_lacks() {
        let mut map = "[[cursor]]\nid = \"Arrow\"\nicon = \"a\"\nhotspot = [1, 1]\n".to_string();
        upsert_map(&mut map, &Imported { id: "Lasso".into(), icon: "cursor-lasso".into(), inner: String::new(), hotspot: [12.0, 12.0], attrs: None });
        assert!(map.contains("id = \"Lasso\"\nicon = \"cursor-lasso\"\nhotspot = [12.0, 12.0]"), "{map}");
    }

    #[test]
    fn attribute_adds_a_row_once() {
        let src = "| `assets/cursors/cursor-pen-new.svg` | A | B | C | |\n".to_string();
        let out = attribute(src, "cursor-pen-add");
        assert!(out.contains("cursor-pen-add.svg"), "{out}");
        assert_eq!(out, attribute(out.clone(), "cursor-pen-add"));
    }

    #[test]
    fn standalone_svg_keeps_root_paint_attributes() {
        let ids = design_ids(ENUM);
        let src = "<svg viewBox=\"0 0 24 24\" fill=\"#000\"><path d=\"M2 2h20v20H2Z\"/></svg>";
        let art = standalone(src, "PenAdd", &ids, "").expect("art");
        assert_eq!(art.attrs.as_deref(), Some("fill=\"#000\""));
    }

    #[test]
    fn nested_data_icon_keeps_designer_transform_and_placement_maps_marker() {
        let ids = design_ids(ENUM);
        let inner = "<g transform=\"translate(40,40) scale(4.667)\"><g data-icon=\"\" data-root-attrs=\"fill=&quot;none&quot;\" data-place=\"translate(40,40) scale(4.667)\" transform=\"rotate(35 12 12)\"><path d=\"M2 2L8 8\"/></g></g><path class=\"hot\" d=\"M56,56 m-1,0 h2\"/>";
        let art = frame(inner, "PenAdd", &ids, "").expect("art");
        assert!(art.inner.contains("transform=\"rotate(35 12 12)\""), "{}", art.inner);
        assert!((art.hotspot[0] - 3.4).abs() < 0.15 && (art.hotspot[1] - 3.4).abs() < 0.15, "{:?}", art.hotspot);
        assert_eq!(art.attrs.as_deref(), Some("fill=\"none\""));
    }

    #[test]
    fn presentation_uses_edited_group_attributes_over_stored_root() {
        let ids = design_ids(ENUM);
        let inner = "<g data-icon=\"\" data-root-attrs=\"fill=&quot;#000&quot;\" data-place=\"scale(1)\" fill=\"none\" stroke=\"#000\"><path d=\"M2 2L8 8\"/></g><path class=\"hot\" d=\"M2,2 m-1,0 h2\"/>";
        let art = frame(inner, "PenAdd", &ids, "").expect("art");
        assert_eq!(art.attrs.as_deref(), Some("fill=\"none\" stroke=\"#000\""));
    }

    #[test]
    fn shared_icon_destinations_split_only_when_imported_art_differs() {
        let base = |id: &str, inner: &str| Imported {
            id: id.into(),
            icon: "cursor-type-vertical".into(),
            inner: inner.into(),
            hotspot: [12.0, 12.0],
            attrs: Some("fill=\"none\"".into()),
        };
        let mut same = vec![base("TypeVertical", "<path d=\"M1 1\"/>"), base("TypeAreaVertical", "<path d=\"M1 1\"/>")];
        resolve_shared_icons(&mut same);
        assert_eq!(same.len(), 2);
        assert!(same.iter().all(|art| art.icon == "cursor-type-vertical"));
        let mut differing = vec![base("TypeVertical", "<path d=\"M1 1\"/>"), base("TypeAreaVertical", "<path d=\"M2 2\"/>")];
        resolve_shared_icons(&mut differing);
        assert_eq!(differing[0].icon, "cursor-type-vertical");
        assert_eq!(differing[1].icon, "cursor-type-area-vertical");
    }

    #[test]
    fn unchanged_check_includes_root_attributes() {
        let old =
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"#000\"><path d=\"M2 2L8 8\"/></svg>\n";
        let attrs = "fill=\"none\" stroke=\"#000\"";
        let unchanged = old
            == "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#000\"><path d=\"M2 2L8 8\"/></svg>\n"
            || (svg_root_attrs(old).as_deref() == Some(attrs) && svg_inner(old).is_some_and(|existing| existing.trim() == "<path d=\"M2 2L8 8\"/>"));
        assert!(!unchanged);
    }
}
