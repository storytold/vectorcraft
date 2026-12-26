//! `cargo xtask cursors-kit [out]`: write a proposed unified cursor art set.
//!
//! The set is generated from one design language: 24-unit box, 1.5-unit round ink
//! (`stroke-linecap` and `stroke-linejoin` round everywhere) — the weight and shape grammar of the
//! app's nav icons — no baked halo (the app's cursor service adds the halo), and a small corner
//! badge. The app's nav icons are used directly for pointer and tool glyphs, normalized into
//! that language; the pen nib reuses the stemless arrow pointer's tip angles and outer sides,
//! and the remaining cursor shapes are drawn here. Every cursor's geometry is uniformly fitted
//! inside a safe inset so black ink keeps a full stroke width of clear space to the 24-unit
//! cursor edge, leaving room for the white underlay inside the cursor area.
//!
//! Output (default `target/cursor-kit`, ignored by git):
//! - `cursors/cursor-<kebab id>.svg`: one complete vector cursor per drawn variation;
//! - `raster/1x/cursor-<kebab id>.png`: normal 24 × 24 raster for each drawn variation;
//! - `raster/2x/cursor-<kebab id>.png`: retina 48 × 48 raster for each drawn variation;
//! - `map.toml`: a proposed art map with every drawn variation pointing at its icon and hotspot;
//! - `sheet.svg`: a grouped review sheet showing all variations and their hotspots;
//! - `index.html`: the same set as a self-contained gallery on a mid-gray ground (inline SVGs,
//!   no server needed);
//! - `action.html`: an interactive page that applies each raster cursor as a real cursor over
//!   light, mid-gray, dark, gradient and patterned grounds, with 1×/2× resolution switching.
//!
//! Each icon carries a white underlay: its strokes and fills are expanded to filled outlines and
//! offset outward by one final-raster pixel (one unit of the 24-unit box at 24×24), painted under
//! the black ink. The review sheet and gallery sit each cursor on a mid-gray cell so both the
//! dark ink and light underlay read.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use kurbo::Stroke as KurboStroke;
use kurbo::{BezPath, Cap, Join, Shape};
use kurbo::{Diagonal2, expand_path};

use crate::cursors;

pub const OUT: &str = "target/cursor-kit";
const ICON: f32 = 24.0;
const INK: f32 = 1.5;
/// Every cursor's ink keeps one full stroke width of clear space to the cursor box edge, so the
/// white underlay still fits inside the cursor area. Bounds used for fitting are geometry bounds,
/// which keep half a stroke inside that clearance; the small slack absorbs rounding.
const EDGE_CLEARANCE: f32 = INK;
const SAFE_MIN: f32 = EDGE_CLEARANCE + INK / 2.0 + 0.02;
const SAFE_MAX: f32 = ICON - SAFE_MIN;
/// The white underlay extends one final-raster pixel outside the black ink. The final cursor
/// raster is 24 × 24, matching the 24-unit box, so one raster pixel is one unit here.
const UNDERLAY_OFFSET: f32 = 1.0;
/// Raster sizes: the normal 1× cursor at the 24-unit box size, and the retina 2× set at twice it.
const NORMAL_RASTER: u32 = 24;
const RETINA_RASTER: u32 = 48;
/// The stemless arrowhead pointer: the selection arrow with its tail removed, keeping the
/// original angles — vertical left edge (2, 2)–(2, 18), 45° inner edge to (7, 13), horizontal
/// right wing to (14, 13), and the slanted edge back to the tip at the hotspot (2, 2). The two
/// bottom edges meet in a point, with no bridge. The pen nib keeps the same tip angles and outer
/// sides but bridges its bottom corners so its slit and breather hole fit.
const ARROW_POINTER: &str = "M2 2L2 18L7 13L14 13Z";
/// The pen nib's outer contour: the arrow's tip angles and outer sides, keeping the bridge between
/// its bottom corners. The bottom bridge sits a little deeper than the arrow's point so the
/// breather hole can sit toward the bottom lines with clear whitespace around it.
const PEN_NIB_CONTOUR: &str = "M2 2L2 18L6 15.5L8.6 14.4L14 13Z";
/// Where a badge sits beside an arrow or tool pointer, and its half size.
const BADGE_X: f32 = 18.75;
const BADGE_Y: f32 = 19.25;
const BADGE_HALF: f32 = 3.5;

struct Spec {
    id: String,
    group: String,
    art: String,
    hotspot: [f32; 2],
    system: bool,
}

struct Row {
    icon: Option<String>,
    pointer: Option<String>,
    badge: Option<String>,
    hotspot: Option<[f32; 2]>,
}

pub fn run(root: &Path, out: Option<&Path>) -> Result<(), String> {
    let out = out.map(Path::to_path_buf).unwrap_or_else(|| root.join(OUT));
    let enum_src = read(root, cursors::ENUM_FILE)?;
    let manifest = read(root, cursors::MANIFEST)?;
    let map_src = read(root, cursors::MAP)?;
    let ids = design_ids(&enum_src);
    let (groups, order) = groups(&manifest, &ids)?;
    let rows = rows(&map_src);
    let mut specs = Vec::new();
    for id in &order {
        let group = groups.get(id).cloned().unwrap_or_else(|| "Other".to_string());
        let spec = build(root, id, group, rows.get(id), &map_src)?;
        specs.push(spec);
    }
    fit_to_safe_box(&mut specs)?;
    add_underlays(&mut specs)?;
    let dir = out.join("cursors");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let raster_1x = out.join("raster/1x");
    let raster_2x = out.join("raster/2x");
    for raster_dir in [&raster_1x, &raster_2x] {
        std::fs::create_dir_all(raster_dir).map_err(|e| format!("{}: {e}", raster_dir.display()))?;
    }
    let mut rasters: Vec<RasterCursor> = Vec::new();
    let mut drawn = 0usize;
    let mut map = String::from(
        "# Proposed complete cursor art for every drawn `Cursor` variation.\n\
         # Generated by `cargo xtask cursors-kit`: every row points at one complete\n\
         # `cursor-<kebab id>.svg` with no badge or pointer wrapper.\n\n",
    );
    for spec in &specs {
        if spec.system {
            continue;
        }
        drawn += 1;
        let file = out.join("cursors").join(format!("cursor-{}.svg", kebab(&spec.id)));
        let svg = cursor_svg(&spec.art);
        std::fs::write(&file, &svg).map_err(|e| format!("{}: {e}", file.display()))?;
        let one = rasterize_cursor(&svg, NORMAL_RASTER)?;
        let two = rasterize_cursor(&svg, RETINA_RASTER)?;
        let stem = format!("cursor-{}.png", kebab(&spec.id));
        let path1 = raster_1x.join(&stem);
        let path2 = raster_2x.join(&stem);
        let one_png = write_png(&path1, NORMAL_RASTER, &one)?;
        let two_png = write_png(&path2, RETINA_RASTER, &two)?;
        rasters.push(RasterCursor {
            id: spec.id.clone(),
            group: spec.group.clone(),
            one: one_png,
            two: two_png,
            hotspot1: pixel_hotspot(spec.hotspot, NORMAL_RASTER),
            hotspot2: pixel_hotspot(spec.hotspot, RETINA_RASTER),
        });
        let _ = writeln!(
            map,
            "[[cursor]]\nid = \"{}\"\nicon = \"cursor-{}\"\nhotspot = [{}, {}]\n",
            spec.id,
            kebab(&spec.id),
            num(spec.hotspot[0]),
            num(spec.hotspot[1])
        );
    }
    std::fs::write(out.join("map.toml"), map).map_err(|e| format!("{}: {e}", out.join("map.toml").display()))?;
    let sheet = sheet(&specs)?;
    std::fs::write(out.join("sheet.svg"), sheet).map_err(|e| format!("{}: {e}", out.join("sheet.svg").display()))?;
    let preview = preview_html(&specs);
    std::fs::write(out.join("index.html"), preview).map_err(|e| format!("{}: {e}", out.join("index.html").display()))?;
    let action = action_html(&rasters);
    std::fs::write(out.join("action.html"), action).map_err(|e| format!("{}: {e}", out.join("action.html").display()))?;
    println!("cursors-kit: {drawn} vector cursors, {} system, {} variations", specs.len() - drawn, specs.len());
    println!("  {}", out.join("cursors").display());
    println!("  {} ({}x{} px)", raster_1x.display(), NORMAL_RASTER, NORMAL_RASTER);
    println!("  {} ({}x{} px)", raster_2x.display(), RETINA_RASTER, RETINA_RASTER);
    println!("  {}", out.join("map.toml").display());
    println!("  {}", out.join("sheet.svg").display());
    println!("  {}", out.join("index.html").display());
    println!("  {}", out.join("action.html").display());
    Ok(())
}

fn read(root: &Path, path: &str) -> Result<String, String> {
    std::fs::read_to_string(root.join(path)).map_err(|e| format!("{path}: {e}"))
}

/// The design ids the enum has, with `RotateToward` expanded to its eight octants.
fn design_ids(enum_src: &str) -> Vec<String> {
    let mut out = Vec::new();
    for v in cursors::variants(enum_src) {
        if v.name == "RotateToward" {
            out.extend((0..8).map(|o| format!("RotateToward{o}")));
        } else {
            out.push(v.name);
        }
    }
    out
}

/// Each design id's group and the presentation order `cursors.toml` gives.
fn groups(manifest: &str, ids: &[String]) -> Result<(BTreeMap<String, String>, Vec<String>), String> {
    let mut groups = BTreeMap::new();
    let mut order = Vec::new();
    let mut id: Option<String> = None;
    let mut group: Option<String> = None;
    let flush = |id: &mut Option<String>, group: &mut Option<String>, groups: &mut BTreeMap<String, String>, order: &mut Vec<String>| {
        if let Some(name) = id.take() {
            let group = group.take().unwrap_or_else(|| "Other".to_string());
            if name == "RotateToward" {
                for o in 0..8 {
                    let id = format!("RotateToward{o}");
                    groups.insert(id.clone(), group.clone());
                    order.push(id);
                }
            } else {
                groups.insert(name.clone(), group);
                order.push(name);
            }
        }
        *group = None;
    };
    for raw in manifest.lines() {
        let line = raw.trim();
        if line == "[[cursor]]" {
            flush(&mut id, &mut group, &mut groups, &mut order);
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim().trim_matches('"');
        match key.trim() {
            "id" => id = Some(value.to_string()),
            "group" => group = Some(value.to_string()),
            _ => {}
        }
    }
    flush(&mut id, &mut group, &mut groups, &mut order);
    let known: std::collections::BTreeSet<&str> = ids.iter().map(String::as_str).collect();
    let have: std::collections::BTreeSet<&str> = order.iter().map(String::as_str).collect();
    if known != have {
        let missing: Vec<String> = known.difference(&have).map(|s| (*s).to_string()).collect();
        return Err(format!("cursors.toml is missing design ids: {}", missing.join(", ")));
    }
    Ok((groups, order))
}

fn rows(map_src: &str) -> BTreeMap<String, Row> {
    let mut out = BTreeMap::new();
    for e in cursors::entries(map_src) {
        let Some(id) = e.id else { continue };
        let hotspot = e.hotspot.as_deref().and_then(pair);
        out.insert(id, Row { icon: e.icon, pointer: e.pointer, badge: e.badge, hotspot });
    }
    out
}

fn pair(value: &str) -> Option<[f32; 2]> {
    let inner = value.trim().strip_prefix('[')?.strip_suffix(']')?;
    let (x, y) = inner.split_once(',')?;
    let x = x.trim().parse::<f32>().ok()?;
    let y = y.trim().parse::<f32>().ok()?;
    (x.is_finite() && y.is_finite()).then_some([x, y])
}

fn build(root: &Path, id: &str, group: String, row: Option<&Row>, map_src: &str) -> Result<Spec, String> {
    if id == "Busy" {
        return Ok(Spec { id: id.to_string(), group, art: String::new(), hotspot: [12.0, 12.0], system: true });
    }
    if let Some(octant) = id.strip_prefix("RotateToward").and_then(|o| o.parse::<u8>().ok()) {
        let art = format!("<g transform=\"rotate({} 12 12)\">{}</g>", u32::from(octant) * 45, rotate_toward_glyph());
        return Ok(Spec { id: id.to_string(), group, art, hotspot: [12.0, 12.0], system: false });
    }
    if let Some(chip) = match id {
        "Pen" => Some(Some("NewPath")),
        "PenDrawing" => Some(None),
        "PenAdd" => Some(Some("Add")),
        "PenDelete" => Some(Some("Subtract")),
        "PenClose" => Some(Some("Close")),
        "PenContinue" => Some(Some("Continue")),
        "PenJoin" => Some(Some("Join")),
        "PenConvert" => Some(Some("Convert")),
        "Curvature" => Some(Some("Curve")),
        "SmartPen" => Some(Some("Sparkle")),
        _ => None,
    } {
        let mut art = pen_nib();
        if let Some(kind) = chip {
            art.push_str(&badge_chip(kind));
        }
        return Ok(Spec { id: id.to_string(), group, art, hotspot: [2.0, 2.0], system: false });
    }
    if id == "Scissors" {
        return Ok(Spec { id: id.to_string(), group, art: scissors_glyph(1.0), hotspot: [9.5, 9.5], system: false });
    }
    if id == "ScissorsNotAllowed" {
        let art = format!("{}{}", scissors_glyph(0.80), badge_chip_at("NotAllowed", 19.8, 20.2, 2.9));
        return Ok(Spec { id: id.to_string(), group, art, hotspot: [9.5, 9.5], system: false });
    }
    if id == "MagicWand" {
        // The wand-sparkles nav icon, mirrored so its tip sits on the top-left hotspot.
        let src = read(root, "assets/icons/wand-sparkles.svg")?;
        let wand = normalized_icon_inner(&src)?;
        let art = format!("<g transform=\"translate(24 0) scale(-1 1)\">{wand}</g>");
        return Ok(Spec { id: id.to_string(), group, art, hotspot: [2.5, 2.5], system: false });
    }
    if id == "PencilNew" {
        let art = format!("{}{}", glyph_full(root, "cursor-pencil")?, badge_chip("NewPath"));
        return Ok(Spec { id: id.to_string(), group, art, hotspot: [2.0, 22.0], system: false });
    }
    if id == "Width" {
        let art = format!("{}{}", compact_arrow(true), glyph_tile(root, "width-mark", 18.0, 18.0, 9.5)?);
        return Ok(Spec { id: id.to_string(), group, art, hotspot: [2.0, 2.0], system: false });
    }
    if id == "WidthAdd" || id == "WidthPoint" {
        let mut art = compact_arrow(true);
        art.push_str(&glyph_tile(root, "width-mark", 18.4, 11.4, 7.0)?);
        if id == "WidthAdd" {
            art.push_str(&badge_chip_at("Add", 19.0, 19.3, 3.2));
        } else {
            art.push_str(&path("M18.8 16.95L21.35 19.5L18.8 22.05L16.25 19.5Z", "#000", "none"));
        }
        return Ok(Spec { id: id.to_string(), group, art, hotspot: [2.0, 2.0], system: false });
    }
    if id == "ReshapeSegment" {
        let art = format!(
            "{}{}{}{}",
            compact_arrow(false),
            path("M12 19.5C14.5 11 18 11 21 19.5", "none", "#000"),
            r##"<rect x="10.5" y="18" width="3" height="3" rx="0.8" fill="#000" stroke="none"/>"##,
            r##"<rect x="19.5" y="18" width="3" height="3" rx="0.8" fill="#000" stroke="none"/>"##
        );
        return Ok(Spec { id: id.to_string(), group, art, hotspot: [2.0, 2.0], system: false });
    }
    if id == "SelectByPath" {
        let art = format!("{}{}", compact_arrow(false), path("M12 17C14 10.5 17.8 11.2 21 17.5", "none", "#000"));
        return Ok(Spec { id: id.to_string(), group, art, hotspot: [2.0, 2.0], system: false });
    }
    if let Some(art) = line_icon(root, id)? {
        return Ok(Spec { id: id.to_string(), group, art, hotspot: [12.0, 12.0], system: false });
    }
    if let Some(row) = row
        && row.icon.as_deref() == Some("cursor-type-vertical")
    {
        let art = match id {
            "TypeAreaVertical" => format!("<g transform=\"rotate(90 12 12)\">{}</g>", type_area_art()),
            "TypeOnPathVertical" => format!("<g transform=\"rotate(90 12 12)\">{}</g>", type_on_path_art()),
            _ => vertical_i_beam(),
        };
        return Ok(Spec { id: id.to_string(), group, art, hotspot: [12.0, 12.0], system: false });
    }
    if let Some(row) = row {
        let (art, hotspot) = mapped(root, row, map_src)?;
        return Ok(Spec { id: id.to_string(), group, art, hotspot, system: false });
    }
    let (art, hotspot) = custom(root, id)?;
    Ok(Spec { id: id.to_string(), group, art, hotspot, system: false })
}

fn mapped(root: &Path, row: &Row, map_src: &str) -> Result<(String, [f32; 2]), String> {
    if let Some(icon) = &row.icon {
        if let Some(pointer) = &row.pointer {
            let mut art = pointer_chassis(pointer, true)?;
            let hotspot = if pointer == "Crosshair" { [6.0, 6.0] } else { [2.0, 2.0] };
            if let Some(badge) = &row.badge {
                // A pointer, a tool glyph and a badge: the glyph sits up top-right, the badge below it.
                art.push_str(&glyph_tile(root, icon, 17.0, 7.25, 8.5)?);
                art.push_str(&badge_chip(badge));
            } else {
                let (cx, cy, target) = if pointer == "Crosshair" { (17.5, 17.5, 10.5) } else { (18.0, 18.0, 9.5) };
                art.push_str(&glyph_tile(root, icon, cx, cy, target)?);
            }
            return Ok((art, hotspot));
        }
        let mut art = glyph_full(root, icon)?;
        if let Some(badge) = &row.badge {
            art.push_str(&badge_chip(badge));
        }
        let _ = map_src;
        let hotspot = row.hotspot.unwrap_or([12.0, 12.0]);
        return Ok((art, hotspot));
    }
    if let Some(badge) = &row.badge {
        let mut art = pointer_chassis("Arrow", true)?;
        art.push_str(&badge_chip(badge));
        return Ok((art, [2.0, 2.0]));
    }
    Err("empty map row".to_string())
}

fn type_area_art() -> String {
    format!("{}<ellipse cx=\"12\" cy=\"12\" rx=\"8.2\" ry=\"6.2\" fill=\"none\" stroke=\"#000\" stroke-dasharray=\"2 2.5\"/>", i_beam_tight())
}

fn type_on_path_art() -> String {
    format!("{}{}", i_beam_tight(), path("M2.5 12C5 8.5 7.5 15.5 10 12S14.5 8.5 17 12S20 15.5 21.5 12", "none", "#000"))
}

fn loaded_text(root: &Path, link: bool) -> Result<String, String> {
    let mut art = format!(
        "{}{}{}",
        "<rect x=\"2\" y=\"2\" width=\"14\" height=\"11.5\" rx=\"1.4\" fill=\"none\" stroke=\"#000\"/>",
        path("M5.5 6.2H12.5", "none", "#000"),
        path("M5.5 9.6H10.5", "none", "#000")
    );
    if link {
        // The nav link icon as the linked-text mark, in the same corner slot as other badges.
        art.push_str(&glyph_tile(root, "link", 17.5, 17.5, 10.0)?);
    }
    Ok(art)
}

fn mark_edge() -> String {
    format!(
        "{}{}{}",
        path("M5 19L19 5", "none", "#000"),
        "<rect x=\"2\" y=\"16.5\" width=\"5\" height=\"5\" rx=\"0.8\" fill=\"#000\" stroke=\"none\"/>",
        "<rect x=\"17\" y=\"2.5\" width=\"5\" height=\"5\" rx=\"0.8\" fill=\"#000\" stroke=\"none\"/>"
    )
}

fn width_mark() -> String {
    // A stroke width profile: a lens that swells in the middle and tapers to both ends.
    path("M2.5 12C6.5 5.7 17.5 5.7 21.5 12C17.5 18.3 6.5 18.3 2.5 12Z", "none", "#000")
}

fn join_mark() -> String {
    // Two path ends joining at an anchor node with the combined path continuing below.
    format!("{}{}", path("M12.8 13.4L17.5 16.8L22.2 13.4M17.5 16.8V21.8", "none", "#000"), solid_circle(17.5, 16.8, 1.7))
}

fn objects_on_path_mark() -> String {
    // Three objects distributed along a curved path.
    format!(
        "{}{}{}{}",
        path("M12.5 21.2C15 16.4 19.6 16.4 22.4 19.8", "none", "#000"),
        solid_circle(14.2, 14.6, 1.4),
        solid_circle(17.3, 13.5, 1.4),
        solid_circle(20.5, 14.6, 1.4)
    )
}

fn print_tiling_mark() -> String {
    // A page divided into four tiles.
    format!(
        "{}{}",
        "<rect x=\"12.7\" y=\"12.7\" width=\"9.6\" height=\"9.6\" rx=\"1.2\" fill=\"none\" stroke=\"#000\"/>",
        path("M17.5 12.7V22.3M12.7 17.5H22.3", "none", "#000")
    )
}

fn mesh_mark() -> String {
    // A warped four-patch mesh.
    format!(
        "{}{}",
        "<rect x=\"12.5\" y=\"12.5\" width=\"10\" height=\"10\" rx=\"1.2\" fill=\"none\" stroke=\"#000\"/>",
        path("M12.5 17.5C15 15.6 20 19.4 22.5 17.5M17.5 12.5C15.6 15 19.4 20 17.5 22.5", "none", "#000")
    )
}

fn screener_mark() -> String {
    // Halftone dots tapering off across a screen.
    format!("{}{}{}{}", solid_circle(14.3, 14.3, 1.9), solid_circle(19.9, 14.3, 1.0), solid_circle(14.3, 19.9, 1.0), solid_circle(19.9, 19.9, 1.9))
}

fn scruncher_mark() -> String {
    // Two inward chevrons squeezing a point.
    format!("{}{}", path("M12.5 14.3L14.9 17.5L12.5 20.7M22.5 14.3L20.1 17.5L22.5 20.7", "none", "#000"), solid_circle(17.5, 17.5, 1.35))
}

fn styler_mark() -> String {
    // A styled swatch ring with a sparkle.
    format!(
        "{}{}{}",
        "<circle cx=\"15.8\" cy=\"18\" r=\"3\" fill=\"none\" stroke=\"#000\"/>",
        solid_circle(15.8, 18.0, 1.1),
        path("M20.6 11.6V14.8M19 13.2H22.2", "none", "#000")
    )
}

fn sizer_mark() -> String {
    // A large and a small object: scaling a symbol instance.
    format!("{}{}", "<circle cx=\"18\" cy=\"15.9\" r=\"3\" fill=\"none\" stroke=\"#000\"/>", solid_circle(13.3, 20.9, 1.4))
}

fn shifter_mark() -> String {
    // A column of points sliding out to the right.
    format!(
        "{}{}{}{}",
        solid_circle(14.1, 13.9, 1.35),
        solid_circle(13.5, 17.7, 1.35),
        solid_circle(14.1, 21.5, 1.35),
        path("M17.1 17.7H22.1M19.8 15.4L22.2 17.7L19.8 20", "none", "#000")
    )
}

fn parametric_mark() -> String {
    // A hexagonal parametric shape with its centre handle.
    format!(
        "{}{}",
        "<polygon points=\"17.5 12.7 21.66 15.1 21.66 19.9 17.5 22.3 13.34 19.9 13.34 15.1\" fill=\"none\" stroke=\"#000\"/>",
        solid_circle(17.5, 17.5, 1.7)
    )
}

fn slide_anchor_mark() -> String {
    // An anchor node with a double arrow: sliding a point along a path.
    format!(
        "{}{}",
        path("M13.4 17.5H21.6M15 15.4L13.2 17.5L15 19.6M20 15.4L21.8 17.5L20 19.6", "none", "#000"),
        "<rect x=\"16.1\" y=\"16.1\" width=\"2.8\" height=\"2.8\" rx=\"0.5\" fill=\"#000\" stroke=\"none\"/>"
    )
}

fn measure_inspect_mark() -> String {
    // A magnifier beside a vertical ruler: measuring while inspecting.
    format!(
        "{}{}{}",
        "<circle cx=\"17.4\" cy=\"14.4\" r=\"2.9\" fill=\"none\" stroke=\"#000\"/>",
        path("M19.45 16.45L22.1 19.1", "none", "#000"),
        path("M12.3 11.6V22M10.4 12.4H12.3M10.4 15.5H12.3M10.4 18.6H12.3M10.4 21.6H12.3", "none", "#000")
    )
}

fn extend_path_mark() -> String {
    // An arrow extending a path end.
    path("M12.5 13.4V22M15.4 17.8H21.3M19 15.5L21.5 17.8L19 20.1", "none", "#000")
}

fn anchor_eraser_mark() -> String {
    // A path with a cross: removing a point from a path.
    path("M12.4 16.8C14.2 13.4 15.8 17.8 17.4 14.6M18.3 17.5L22.1 21.3M22.1 17.5L18.3 21.3", "none", "#000")
}

fn solid_circle(cx: f32, cy: f32, r: f32) -> String {
    format!("<circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"#000\" stroke=\"none\"/>", num(cx), num(cy), num(r))
}

fn scissors_glyph(scale: f32) -> String {
    let art = format!(
        "{}{}{}{}",
        path("M2.8 6.4L16.3 12.63", "none", "#000"),
        path("M6.4 2.8L12.63 16.3", "none", "#000"),
        "<circle cx=\"19.2\" cy=\"13.97\" r=\"2.5\" fill=\"none\" stroke=\"#000\"/>",
        "<circle cx=\"13.97\" cy=\"19.2\" r=\"2.5\" fill=\"none\" stroke=\"#000\"/>"
    );
    if (scale - 1.0).abs() < f32::EPSILON {
        art
    } else {
        format!("<g transform=\"translate(9.5 9.5) scale({}) translate(-9.5 -9.5)\">{art}</g>", prec(scale))
    }
}

fn pointer_chassis(pointer: &str, compact: bool) -> Result<String, String> {
    Ok(match pointer {
        "Arrow" => {
            if compact {
                compact_arrow(true)
            } else {
                arrow_pointer(true)
            }
        }
        "Crosshair" => crosshair_pointer(),
        other => return Err(format!("unknown pointer {other:?}")),
    })
}

fn glyph_full(root: &Path, icon: &str) -> Result<String, String> {
    match icon {
        "cursor-loaded-text" => return loaded_text(root, false),
        "cursor-loaded-text-link" => return loaded_text(root, true),
        "cursor-mark-edge" => return Ok(mark_edge()),
        "width-mark" => return Ok(width_mark()),
        "dc-join" => return Ok(join_mark()),
        "dc-objects-on-path" => return Ok(objects_on_path_mark()),
        "dc-print-tiling" => return Ok(print_tiling_mark()),
        "dc-mesh" => return Ok(mesh_mark()),
        "dc-symbol-screener" => return Ok(screener_mark()),
        "dc-symbol-scruncher" => return Ok(scruncher_mark()),
        "dc-symbol-styler" => return Ok(styler_mark()),
        "dc-symbol-sizer" => return Ok(sizer_mark()),
        "dc-symbol-shifter" => return Ok(shifter_mark()),
        "dc-parametric-shape" => return Ok(parametric_mark()),
        "dc-slide-anchor" => return Ok(slide_anchor_mark()),
        "dc-measure-inspect" => return Ok(measure_inspect_mark()),
        "dc-arrow-extend" => return Ok(extend_path_mark()),
        "dc-remove-brush" => return Ok(anchor_eraser_mark()),
        _ => {}
    }
    if icon.starts_with("cursor-") {
        let src = read(root, &format!("assets/cursors/{icon}.svg"))?;
        canonical_cursor_mark(&src)
    } else {
        let src = read(root, &format!("assets/icons/{icon}.svg"))?;
        normalized_icon_inner(&src)
    }
}

fn glyph_tile(root: &Path, icon: &str, cx: f32, cy: f32, target: f32) -> Result<String, String> {
    let inner = glyph_full(root, icon)?;
    let bounds = markup_bounds(&inner).unwrap_or(Bounds { min_x: 2.0, min_y: 2.0, max_x: 22.0, max_y: 22.0 });
    let (w, h) = (bounds.width(), bounds.height());
    let scale = if w.max(h) > 0.0 { target / w.max(h) } else { 1.0 };
    let tx = cx - (bounds.min_x + bounds.max_x) / 2.0 * scale;
    let ty = cy - (bounds.min_y + bounds.max_y) / 2.0 * scale;
    Ok(format!(
        "<g transform=\"translate({},{}) scale({})\" stroke-width=\"{}\" fill=\"none\" stroke=\"#000\">{inner}</g>",
        prec(tx),
        prec(ty),
        prec(scale),
        prec(INK / scale)
    ))
}

#[derive(Clone, Copy)]
struct Bounds {
    min_x: f32,
    min_y: f32,
    max_x: f32,
    max_y: f32,
}

impl Bounds {
    fn point(x: f32, y: f32) -> Self {
        Self { min_x: x, min_y: y, max_x: x, max_y: y }
    }
    fn add(&mut self, x: f32, y: f32) {
        self.min_x = self.min_x.min(x);
        self.min_y = self.min_y.min(y);
        self.max_x = self.max_x.max(x);
        self.max_y = self.max_y.max(y);
    }
    fn merge(&mut self, other: Self) {
        self.add(other.min_x, other.min_y);
        self.add(other.max_x, other.max_y);
    }
    fn width(self) -> f32 {
        self.max_x - self.min_x
    }
    fn height(self) -> f32 {
        self.max_y - self.min_y
    }
}

#[derive(Clone, Copy)]
struct Affine {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    f: f32,
}

impl Affine {
    const IDENTITY: Self = Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    fn mul(self, other: Self) -> Self {
        Self {
            a: self.a * other.a + self.b * other.c,
            b: self.a * other.b + self.b * other.d,
            c: self.c * other.a + self.d * other.c,
            d: self.c * other.b + self.d * other.d,
            e: self.a * other.e + self.b * other.f + self.e,
            f: self.c * other.e + self.d * other.f + self.f,
        }
    }

    fn apply(self, x: f32, y: f32) -> (f32, f32) {
        (self.a * x + self.b * y + self.e, self.c * x + self.d * y + self.f)
    }

    fn bounds(self, b: Bounds) -> Bounds {
        let corners = [(b.min_x, b.min_y), (b.max_x, b.min_y), (b.max_x, b.max_y), (b.min_x, b.max_y)];
        let (x, y) = self.apply(corners[0].0, corners[0].1);
        let mut out = Bounds::point(x, y);
        for &(x, y) in &corners[1..] {
            let (x, y) = self.apply(x, y);
            out.add(x, y);
        }
        out
    }

    fn scale_factor(self) -> f32 {
        (self.a * self.d - self.b * self.c).abs().sqrt()
    }

    fn is_identity(self) -> bool {
        (self.a - 1.0).abs() < 1e-5
            && self.b.abs() < 1e-5
            && self.c.abs() < 1e-5
            && (self.d - 1.0).abs() < 1e-5
            && self.e.abs() < 1e-5
            && self.f.abs() < 1e-5
    }

    fn svg_matrix(self) -> String {
        format!("matrix({} {} {} {} {} {})", num(self.a), num(self.c), num(self.b), num(self.d), num(self.e), num(self.f))
    }

    fn to_kurbo(self) -> kurbo::Affine {
        kurbo::Affine::new([f64::from(self.a), f64::from(self.c), f64::from(self.b), f64::from(self.d), f64::from(self.e), f64::from(self.f)])
    }
}

fn parse_transform(src: &str) -> Affine {
    let bytes = src.as_bytes();
    let mut out = Affine::IDENTITY;
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
            i += 1;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
            i += 1;
        }
        if i == start {
            i += 1;
            continue;
        }
        let name = &src[start..i];
        while i < bytes.len() && bytes[i] != b'(' {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        i += 1;
        let arg_start = i;
        while i < bytes.len() && bytes[i] != b')' {
            i += 1;
        }
        let args: Vec<f32> =
            src[arg_start..i].split(|c: char| c == ',' || c.is_ascii_whitespace()).filter(|s| !s.is_empty()).filter_map(|s| s.parse().ok()).collect();
        if i < bytes.len() {
            i += 1;
        }
        let m = match name {
            "translate" => match args.first().copied() {
                Some(tx) => Affine { e: tx, f: args.get(1).copied().unwrap_or(0.0), ..Affine::IDENTITY },
                None => Affine::IDENTITY,
            },
            "scale" => match args.first().copied() {
                Some(sx) => {
                    let sy = args.get(1).copied().unwrap_or(sx);
                    Affine { a: sx, d: sy, ..Affine::IDENTITY }
                }
                None => Affine::IDENTITY,
            },
            "rotate" => match args.first().copied() {
                Some(degrees) => {
                    let (sin, cos) = degrees.to_radians().sin_cos();
                    let (cx, cy) = (args.get(1).copied().unwrap_or(0.0), args.get(2).copied().unwrap_or(0.0));
                    let e = cx - cos * cx + sin * cy;
                    let f = cy - sin * cx - cos * cy;
                    Affine { a: cos, b: -sin, c: sin, d: cos, e, f }
                }
                None => Affine::IDENTITY,
            },
            "matrix" if args.len() >= 6 => Affine { a: args[0], b: args[2], c: args[1], d: args[3], e: args[4], f: args[5] },
            _ => Affine::IDENTITY,
        };
        out = out.mul(m);
    }
    out
}

fn shape_bounds(tag: &str) -> Option<Bounds> {
    match tag_name(tag) {
        "path" => attr(tag, "d").and_then(|d| path_bounds(&d)),
        "circle" => {
            let cx = attr(tag, "cx").and_then(|v| v.parse::<f32>().ok());
            let cy = attr(tag, "cy").and_then(|v| v.parse::<f32>().ok());
            let r = attr(tag, "r").and_then(|v| v.parse::<f32>().ok());
            match (cx, cy, r) {
                (Some(cx), Some(cy), Some(r)) => Some(Bounds::point(cx - r, cy - r)).map(|mut b| {
                    b.add(cx + r, cy + r);
                    b
                }),
                _ => None,
            }
        }
        "ellipse" => {
            let cx = attr(tag, "cx").and_then(|v| v.parse::<f32>().ok());
            let cy = attr(tag, "cy").and_then(|v| v.parse::<f32>().ok());
            let rx = attr(tag, "rx").and_then(|v| v.parse::<f32>().ok());
            let ry = attr(tag, "ry").and_then(|v| v.parse::<f32>().ok());
            match (cx, cy, rx, ry) {
                (Some(cx), Some(cy), Some(rx), Some(ry)) => Some(Bounds::point(cx - rx, cy - ry)).map(|mut b| {
                    b.add(cx + rx, cy + ry);
                    b
                }),
                _ => None,
            }
        }
        "rect" => {
            let x = attr(tag, "x").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
            let y = attr(tag, "y").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
            let w = attr(tag, "width").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
            let h = attr(tag, "height").and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
            Some(Bounds::point(x, y)).map(|mut b| {
                b.add(x + w, y + h);
                b
            })
        }
        "line" => {
            let v = |k: &str| attr(tag, k).and_then(|n| n.parse::<f32>().ok());
            match (v("x1"), v("y1"), v("x2"), v("y2")) {
                (Some(x1), Some(y1), Some(x2), Some(y2)) => Some(Bounds::point(x1, y1)).map(|mut b| {
                    b.add(x2, y2);
                    b
                }),
                _ => None,
            }
        }
        "polygon" | "polyline" => attr(tag, "points").and_then(|pts| points_bounds(&pts)),
        _ => None,
    }
}

fn markup_bounds(markup: &str) -> Option<Bounds> {
    let mut out: Option<Bounds> = None;
    let mut stack = vec![Affine::IDENTITY];
    let mut at = 0;
    while let Some(rel) = markup[at..].find('<') {
        let lt = at + rel;
        if markup[lt..].starts_with("<!--") {
            at = markup[lt..].find("-->").map(|i| lt + i + 3).unwrap_or(markup.len());
            continue;
        }
        let Some(end) = tag_end(markup, lt) else { break };
        let tag = &markup[lt..end];
        at = end;
        if tag.starts_with("</") {
            if tag_name(tag) == "g" && stack.len() > 1 {
                stack.pop();
            }
            continue;
        }
        if tag.starts_with("<!") || tag.starts_with("<?") {
            continue;
        }
        let name = tag_name(tag);
        if name == "g" {
            let local = attr(tag, "transform").map(|s| parse_transform(&s)).unwrap_or(Affine::IDENTITY);
            let parent = stack.last().copied().unwrap_or(Affine::IDENTITY);
            stack.push(parent.mul(local));
            continue;
        }
        let Some(b) = shape_bounds(tag) else { continue };
        let ancestor = stack.last().copied().unwrap_or(Affine::IDENTITY);
        let own = attr(tag, "transform").map(|s| parse_transform(&s)).unwrap_or(Affine::IDENTITY);
        let transformed = ancestor.mul(own).bounds(b);
        match &mut out {
            Some(all) => all.merge(transformed),
            None => out = Some(transformed),
        }
    }
    out.filter(|b| b.min_x.is_finite() && b.min_y.is_finite() && b.max_x.is_finite() && b.max_y.is_finite())
}

fn points_bounds(pts: &str) -> Option<Bounds> {
    let nums: Vec<f32> = pts.split(|c: char| c == ',' || c.is_ascii_whitespace()).filter_map(|v| v.trim().parse().ok()).collect();
    if nums.len() < 2 {
        return None;
    }
    let mut b = Bounds::point(nums[0], nums[1]);
    for pair in nums[2..].as_chunks::<2>().0 {
        b.add(pair[0], pair[1]);
    }
    Some(b)
}

#[derive(Clone, Copy)]
enum PathTok {
    Cmd(char),
    Num(f32),
}

fn path_tokens(d: &str) -> Vec<PathTok> {
    let mut out = Vec::new();
    let bytes = d.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i] as char;
        if c.is_ascii_whitespace() || c == ',' {
            i += 1;
            continue;
        }
        if c.is_ascii_alphabetic() && c != 'e' && c != 'E' {
            out.push(PathTok::Cmd(c));
            i += 1;
            continue;
        }
        let start = i;
        if bytes[i] == b'+' || bytes[i] == b'-' {
            i += 1;
        }
        let mut digits = 0;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
            digits += 1;
        }
        if i < bytes.len() && bytes[i] == b'.' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
                digits += 1;
            }
        }
        if digits > 0 && i < bytes.len() && (bytes[i] == b'e' || bytes[i] == b'E') {
            let save = i;
            i += 1;
            if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
                i += 1;
            }
            let exp_start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i == exp_start {
                i = save;
            }
        }
        if digits == 0 {
            if i == start {
                i += 1;
            }
            continue;
        }
        if let Ok(v) = d[start..i].parse::<f32>() {
            out.push(PathTok::Num(v));
        }
    }
    out
}

fn path_bounds(d: &str) -> Option<Bounds> {
    let toks = path_tokens(d);
    let mut bounds: Option<Bounds> = None;
    let include = |b: &mut Option<Bounds>, x: f32, y: f32| {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        match b {
            Some(all) => all.add(x, y),
            None => *b = Some(Bounds::point(x, y)),
        }
    };
    let mut cur = (0.0f32, 0.0f32);
    let mut start = (0.0f32, 0.0f32);
    let mut last_ctrl = cur;
    let mut last_quad = cur;
    let mut last_cmd = ' ';
    let mut cmd: Option<char> = None;
    let mut i = 0;
    let nums = |i: &mut usize, count: usize| -> Option<Vec<f32>> {
        let mut out = Vec::with_capacity(count);
        while out.len() < count {
            match toks.get(*i) {
                Some(PathTok::Num(v)) => {
                    out.push(*v);
                    *i += 1;
                }
                _ => return None,
            }
        }
        Some(out)
    };
    while i < toks.len() {
        if let PathTok::Cmd(c) = toks[i] {
            cmd = Some(c);
            i += 1;
            if c == 'Z' || c == 'z' {
                cur = start;
                last_cmd = c;
                continue;
            }
        }
        let Some(c) = cmd else { break };
        let rel = c.is_ascii_lowercase();
        let uc = c.to_ascii_uppercase();
        match uc {
            'M' => {
                let Some(v) = nums(&mut i, 2) else { break };
                let (x, y) = if rel { (cur.0 + v[0], cur.1 + v[1]) } else { (v[0], v[1]) };
                cur = (x, y);
                start = cur;
                include(&mut bounds, x, y);
                last_ctrl = cur;
                last_quad = cur;
                cmd = Some(if rel { 'l' } else { 'L' });
                last_cmd = 'M';
            }
            'L' => {
                let Some(v) = nums(&mut i, 2) else { break };
                let (x, y) = if rel { (cur.0 + v[0], cur.1 + v[1]) } else { (v[0], v[1]) };
                cur = (x, y);
                include(&mut bounds, x, y);
                last_ctrl = cur;
                last_quad = cur;
                last_cmd = 'L';
            }
            'H' => {
                let Some(v) = nums(&mut i, 1) else { break };
                let x = if rel { cur.0 + v[0] } else { v[0] };
                cur = (x, cur.1);
                include(&mut bounds, cur.0, cur.1);
                last_ctrl = cur;
                last_quad = cur;
                last_cmd = 'H';
            }
            'V' => {
                let Some(v) = nums(&mut i, 1) else { break };
                let y = if rel { cur.1 + v[0] } else { v[0] };
                cur = (cur.0, y);
                include(&mut bounds, cur.0, cur.1);
                last_ctrl = cur;
                last_quad = cur;
                last_cmd = 'V';
            }
            'C' => {
                let Some(v) = nums(&mut i, 6) else { break };
                let p0 = cur;
                let p1 = if rel { (cur.0 + v[0], cur.1 + v[1]) } else { (v[0], v[1]) };
                let p2 = if rel { (cur.0 + v[2], cur.1 + v[3]) } else { (v[2], v[3]) };
                let p3 = if rel { (cur.0 + v[4], cur.1 + v[5]) } else { (v[4], v[5]) };
                for step in 0..=8 {
                    let t = step as f32 / 8.0;
                    let mt = 1.0 - t;
                    let x = mt * mt * mt * p0.0 + 3.0 * mt * mt * t * p1.0 + 3.0 * mt * t * t * p2.0 + t * t * t * p3.0;
                    let y = mt * mt * mt * p0.1 + 3.0 * mt * mt * t * p1.1 + 3.0 * mt * t * t * p2.1 + t * t * t * p3.1;
                    include(&mut bounds, x, y);
                }
                last_ctrl = p2;
                cur = p3;
                last_cmd = 'C';
            }
            'S' => {
                let Some(v) = nums(&mut i, 4) else { break };
                let p0 = cur;
                let p1 = if matches!(last_cmd, 'C' | 'S') { (2.0 * cur.0 - last_ctrl.0, 2.0 * cur.1 - last_ctrl.1) } else { cur };
                let p2 = if rel { (cur.0 + v[0], cur.1 + v[1]) } else { (v[0], v[1]) };
                let p3 = if rel { (cur.0 + v[2], cur.1 + v[3]) } else { (v[2], v[3]) };
                for step in 0..=8 {
                    let t = step as f32 / 8.0;
                    let mt = 1.0 - t;
                    let x = mt * mt * mt * p0.0 + 3.0 * mt * mt * t * p1.0 + 3.0 * mt * t * t * p2.0 + t * t * t * p3.0;
                    let y = mt * mt * mt * p0.1 + 3.0 * mt * mt * t * p1.1 + 3.0 * mt * t * t * p2.1 + t * t * t * p3.1;
                    include(&mut bounds, x, y);
                }
                last_ctrl = p2;
                cur = p3;
                last_cmd = 'S';
            }
            'Q' => {
                let Some(v) = nums(&mut i, 4) else { break };
                let p0 = cur;
                let p1 = if rel { (cur.0 + v[0], cur.1 + v[1]) } else { (v[0], v[1]) };
                let p2 = if rel { (cur.0 + v[2], cur.1 + v[3]) } else { (v[2], v[3]) };
                for step in 0..=8 {
                    let t = step as f32 / 8.0;
                    let mt = 1.0 - t;
                    let x = mt * mt * p0.0 + 2.0 * mt * t * p1.0 + t * t * p2.0;
                    let y = mt * mt * p0.1 + 2.0 * mt * t * p1.1 + t * t * p2.1;
                    include(&mut bounds, x, y);
                }
                last_quad = p1;
                cur = p2;
                last_cmd = 'Q';
            }
            'T' => {
                let Some(v) = nums(&mut i, 2) else { break };
                let p0 = cur;
                let p1 = if matches!(last_cmd, 'Q' | 'T') { (2.0 * cur.0 - last_quad.0, 2.0 * cur.1 - last_quad.1) } else { cur };
                let p2 = if rel { (cur.0 + v[0], cur.1 + v[1]) } else { (v[0], v[1]) };
                for step in 0..=8 {
                    let t = step as f32 / 8.0;
                    let mt = 1.0 - t;
                    let x = mt * mt * p0.0 + 2.0 * mt * t * p1.0 + t * t * p2.0;
                    let y = mt * mt * p0.1 + 2.0 * mt * t * p1.1 + t * t * p2.1;
                    include(&mut bounds, x, y);
                }
                last_quad = p1;
                cur = p2;
                last_cmd = 'T';
            }
            'A' => {
                let Some(v) = nums(&mut i, 7) else { break };
                let end = if rel { (cur.0 + v[5], cur.1 + v[6]) } else { (v[5], v[6]) };
                for (x, y) in arc_points(cur, v[0].abs(), v[1].abs(), v[2], v[3] != 0.0, v[4] != 0.0, end) {
                    include(&mut bounds, x, y);
                }
                cur = end;
                last_ctrl = cur;
                last_quad = cur;
                last_cmd = 'A';
            }
            _ => break,
        }
    }
    bounds
}

fn arc_points(p0: (f32, f32), rx: f32, ry: f32, rotation: f32, large: bool, sweep: bool, p1: (f32, f32)) -> Vec<(f32, f32)> {
    if rx <= 0.0 || ry <= 0.0 || (p0.0, p0.1) == (p1.0, p1.1) {
        return vec![p1];
    }
    let phi = rotation.to_radians();
    let (sin_phi, cos_phi) = phi.sin_cos();
    let dx = (p0.0 - p1.0) / 2.0;
    let dy = (p0.1 - p1.1) / 2.0;
    let x1p = cos_phi * dx + sin_phi * dy;
    let y1p = -sin_phi * dx + cos_phi * dy;
    let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    let (rx, ry) = if lambda > 1.0 { (rx * lambda.sqrt(), ry * lambda.sqrt()) } else { (rx, ry) };
    let num = (rx * rx * ry * ry - rx * rx * y1p * y1p - ry * ry * x1p * x1p).max(0.0);
    let den = rx * rx * y1p * y1p + ry * ry * x1p * x1p;
    let coef = if den > 0.0 { (num / den).sqrt() * if large == sweep { -1.0 } else { 1.0 } } else { 0.0 };
    let cxp = coef * rx * y1p / ry;
    let cyp = -coef * ry * x1p / rx;
    let cx = cos_phi * cxp - sin_phi * cyp + (p0.0 + p1.0) / 2.0;
    let cy = sin_phi * cxp + cos_phi * cyp + (p0.1 + p1.1) / 2.0;
    let angle = |ux: f32, uy: f32, vx: f32, vy: f32| -> f32 {
        let cross = ux * vy - uy * vx;
        let dot = ux * vx + uy * vy;
        cross.atan2(dot)
    };
    let ux = (x1p - cxp) / rx;
    let uy = (y1p - cyp) / ry;
    let vx = (-x1p - cxp) / rx;
    let vy = (-y1p - cyp) / ry;
    let theta = angle(1.0, 0.0, ux, uy);
    let mut delta = angle(ux, uy, vx, vy);
    if !sweep && delta > 0.0 {
        delta -= std::f32::consts::TAU;
    } else if sweep && delta < 0.0 {
        delta += std::f32::consts::TAU;
    }
    let mut out = Vec::new();
    for step in 0..=16 {
        let a = theta + delta * step as f32 / 16.0;
        let x = cx + cos_phi * rx * a.cos() - sin_phi * ry * a.sin();
        let y = cy + sin_phi * rx * a.cos() + cos_phi * ry * a.sin();
        out.push((x, y));
    }
    out
}

fn prec(v: f32) -> String {
    let s = format!("{v:.4}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Uniformly fit every drawn cursor into the safe box, keeping one stroke width of clear space
/// between the black ink and the 24-unit cursor edge for the white underlay. One shared transform
/// preserves all relative sizes, alignments and hotspots (Arrow/Pen, pointer/glyph, badges and
/// rotated octants stay in step) instead of fitting each cursor separately.
fn fit_to_safe_box(specs: &mut [Spec]) -> Result<(), String> {
    let mut union: Option<Bounds> = None;
    for spec in specs.iter().filter(|s| !s.system) {
        let bounds = markup_bounds(&spec.art).ok_or_else(|| format!("{}: art has no bounds", spec.id))?;
        match &mut union {
            Some(all) => all.merge(bounds),
            None => union = Some(bounds),
        }
    }
    let Some(union) = union else { return Ok(()) };
    let span = SAFE_MAX - SAFE_MIN;
    let width = union.width().max(f32::EPSILON);
    let height = union.height().max(f32::EPSILON);
    let round = |v: f32| (v * 10000.0).round() / 10000.0;
    let scale = round((span / width).min(span / height).min(1.0));
    let centre_x = (union.min_x + union.max_x) / 2.0;
    let centre_y = (union.min_y + union.max_y) / 2.0;
    let tx = round(ICON / 2.0 - centre_x * scale);
    let ty = round(ICON / 2.0 - centre_y * scale);
    for spec in specs.iter_mut().filter(|s| !s.system) {
        let (art, shift) = snap_pixel_centers(&spec.art, scale, tx, ty);
        if let Some([dx, dy]) = shift {
            spec.hotspot[0] += dx;
            spec.hotspot[1] += dy;
        }
        spec.hotspot = [spec.hotspot[0] * scale + tx, spec.hotspot[1] * scale + ty];
        let art = scale_stroke_widths(&art, 1.0 / scale);
        spec.art = format!(
            "<g transform=\"translate({} {}) scale({})\" stroke-width=\"{}\">{}</g>",
            prec(tx),
            prec(ty),
            prec(scale),
            prec(INK / scale),
            art
        );
    }
    Ok(())
}

/// Shift each `<g data-pixel-snap="cx, cy">` group so its centre lands on a whole-pixel centre in
/// the 24-unit raster after the shared fit, and report the raw shift for its hotspot. This keeps
/// thin horizontal and vertical crosshair pips on one full-opacity pixel column and row instead of
/// splitting them across the antialiased gap between pixels.
fn snap_pixel_centers(art: &str, scale: f32, tx: f32, ty: f32) -> (String, Option<[f32; 2]>) {
    const NEEDLE: &str = "<g data-pixel-snap=\"";
    let Some(start) = art.find(NEEDLE) else { return (art.to_string(), None) };
    let value_start = start + NEEDLE.len();
    let Some(quote) = art[value_start..].find('"') else { return (art.to_string(), None) };
    let value_end = value_start + quote;
    let value = &art[value_start..value_end];
    let mut numbers = value.split(|c: char| c == ',' || c.is_ascii_whitespace()).filter(|part| !part.is_empty());
    let (Some(cx), Some(cy)) = (numbers.next().and_then(|v| v.parse::<f32>().ok()), numbers.next().and_then(|v| v.parse::<f32>().ok())) else {
        return (art.to_string(), None);
    };
    let Some(close) = art[value_end + 1..].find('>').map(|at| value_end + 1 + at + 1) else { return (art.to_string(), None) };
    let final_x = cx * scale + tx;
    let final_y = cy * scale + ty;
    let snap = |v: f32| (v - 0.5).round() + 0.5;
    let dx = (snap(final_x) - final_x) / scale;
    let dy = (snap(final_y) - final_y) / scale;
    let mut out = String::with_capacity(art.len() + 24);
    out.push_str(&art[..start]);
    out.push_str(&format!("<g transform=\"translate({} {})\">", prec(dx), prec(dy)));
    out.push_str(&art[close..]);
    (out, Some([dx, dy]))
}

/// Scale explicit `stroke-width` attributes inside art by `factor`, so wrapper transforms can
/// shrink geometry without thinning the ink.
fn scale_stroke_widths(markup: &str, factor: f32) -> String {
    let mut out = String::with_capacity(markup.len());
    let mut rest = markup;
    const NEEDLE: &str = "stroke-width=\"";
    while let Some(i) = rest.find(NEEDLE) {
        let start = i + NEEDLE.len();
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let Some(end) = tail.find('"') else {
            out.push_str(tail);
            return out;
        };
        let value = &tail[..end];
        match value.parse::<f32>() {
            Ok(v) => out.push_str(&prec(v * factor)),
            Err(_) => out.push_str(value),
        }
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

#[derive(Clone, Copy)]
struct ArtStyle {
    fill: bool,
    stroke: bool,
    stroke_width: f32,
}

fn apply_art_style(style: &mut ArtStyle, tag: &str) {
    for (key, value) in attrs(tag) {
        match key.as_str() {
            "fill" => style.fill = !value.is_empty() && value != "none" && value != "transparent",
            "stroke" => style.stroke = !value.is_empty() && value != "none" && value != "transparent",
            "stroke-width" => {
                if let Ok(width) = value.parse::<f32>() {
                    style.stroke_width = width;
                }
            }
            _ => {}
        }
    }
}

fn shape_bez_path(tag: &str) -> Option<BezPath> {
    let num = |key: &str| attr(tag, key).and_then(|value| value.parse::<f64>().ok());
    match tag_name(tag) {
        "path" => attr(tag, "d").and_then(|d| BezPath::from_svg(&d).ok()),
        "circle" => {
            let (Some(cx), Some(cy), Some(r)) = (num("cx"), num("cy"), num("r")) else {
                return None;
            };
            (r > 0.0).then(|| kurbo::Circle::new(kurbo::Point::new(cx, cy), r).to_path(0.01))
        }
        "ellipse" => {
            let (Some(cx), Some(cy), Some(rx), Some(ry)) = (num("cx"), num("cy"), num("rx"), num("ry")) else {
                return None;
            };
            (rx > 0.0 && ry > 0.0).then(|| kurbo::Ellipse::new(kurbo::Point::new(cx, cy), kurbo::Vec2::new(rx, ry), 0.0).to_path(0.01))
        }
        "rect" => {
            let x = num("x").unwrap_or(0.0);
            let y = num("y").unwrap_or(0.0);
            let w = num("width").unwrap_or(0.0);
            let h = num("height").unwrap_or(0.0);
            if w <= 0.0 || h <= 0.0 {
                return None;
            }
            let r = num("rx").or_else(|| num("ry")).unwrap_or(0.0);
            Some(if r > 0.0 {
                kurbo::RoundedRect::new(x, y, x + w, y + h, r).to_path(0.01)
            } else {
                kurbo::Rect::new(x, y, x + w, y + h).to_path(0.01)
            })
        }
        "line" => {
            let (Some(x1), Some(y1), Some(x2), Some(y2)) = (num("x1"), num("y1"), num("x2"), num("y2")) else {
                return None;
            };
            let mut path = BezPath::new();
            path.move_to((x1, y1));
            path.line_to((x2, y2));
            Some(path)
        }
        "polygon" | "polyline" => {
            let values: Vec<f64> = attr(tag, "points")?
                .split(|c: char| c == ',' || c.is_ascii_whitespace())
                .filter(|s| !s.is_empty())
                .filter_map(|s| s.parse().ok())
                .collect();
            if values.len() < 2 {
                return None;
            }
            let mut path = BezPath::new();
            path.move_to((values[0], values[1]));
            for pair in values[2..].as_chunks::<2>().0 {
                path.line_to((pair[0], pair[1]));
            }
            if tag_name(tag) == "polygon" {
                path.close_path();
            }
            Some(path)
        }
        _ => None,
    }
}

/// Build the white underlay for `art`: every stroked element is expanded to its filled outline
/// (with round caps and joins) and every filled element is expanded as a fill, both offset
/// outward by one final-raster pixel, then painted white beneath the black marks.
fn underlay_markup(art: &str) -> String {
    let mut stack = vec![(Affine::IDENTITY, ArtStyle { fill: false, stroke: true, stroke_width: INK })];
    let mut paths: Vec<String> = Vec::new();
    let mut at = 0;
    while let Some(rel) = art[at..].find('<') {
        let lt = at + rel;
        if art[lt..].starts_with("<!--") {
            at = art[lt..].find("-->").map(|i| lt + i + 3).unwrap_or(art.len());
            continue;
        }
        let Some(end) = tag_end(art, lt) else { break };
        let tag = &art[lt..end];
        at = end;
        if tag.starts_with("</") {
            if tag_name(tag) == "g" && stack.len() > 1 {
                stack.pop();
            }
            continue;
        }
        if tag.starts_with("<!") || tag.starts_with("<?") {
            continue;
        }
        if tag_name(tag) == "g" {
            let parent_affine = stack.last().map(|(a, _)| *a).unwrap_or(Affine::IDENTITY);
            let mut style = stack.last().map(|(_, s)| *s).unwrap_or(ArtStyle { fill: false, stroke: true, stroke_width: INK });
            apply_art_style(&mut style, tag);
            let local = attr(tag, "transform").map(|s| parse_transform(&s)).unwrap_or(Affine::IDENTITY);
            stack.push((parent_affine.mul(local), style));
            continue;
        }
        let Some(local_path) = shape_bez_path(tag) else { continue };
        let Some(&(ancestor, inherited)) = stack.last() else { continue };
        let own = attr(tag, "transform").map(|s| parse_transform(&s)).unwrap_or(Affine::IDENTITY);
        let affine = ancestor.mul(own);
        let mut style = inherited;
        apply_art_style(&mut style, tag);
        let scale = affine.scale_factor().max(f32::EPSILON);
        let local_offset = f64::from(UNDERLAY_OFFSET / scale);
        let transform = affine.to_kurbo();
        if style.fill {
            let mut expanded = expand_path(local_path.clone(), Diagonal2::new(local_offset, local_offset), Join::Round, 4.0, 0.01);
            expanded.apply_affine(transform);
            if !expanded.is_empty() {
                paths.push(expanded.to_svg());
            }
        }
        if style.stroke && style.stroke_width > 0.0 {
            let stroke = KurboStroke {
                width: f64::from(style.stroke_width) + 2.0 * local_offset,
                join: Join::Round,
                start_cap: Cap::Round,
                end_cap: Cap::Round,
                ..KurboStroke::default()
            };
            let mut expanded = kurbo::stroke(local_path.iter(), &stroke, &Default::default(), 0.01);
            expanded.apply_affine(transform);
            if !expanded.is_empty() {
                paths.push(expanded.to_svg());
            }
        }
    }
    let mut out = String::from("<g class=\"cursor-underlay\" fill=\"#fff\" stroke=\"none\" fill-rule=\"nonzero\">");
    for d in paths {
        let _ = write!(out, "<path d=\"{}\"/>", esc_attr(&d));
    }
    out.push_str("</g>");
    out
}

fn add_underlays(specs: &mut [Spec]) -> Result<(), String> {
    for spec in specs.iter_mut().filter(|s| !s.system) {
        let underlay = underlay_markup(&spec.art);
        let art = std::mem::take(&mut spec.art);
        spec.art = format!("{underlay}{art}");
    }
    Ok(())
}

fn custom(root: &Path, id: &str) -> Result<(String, [f32; 2]), String> {
    Ok(match id {
        "Arrow" => (arrow_pointer(true), [2.0, 2.0]),
        "ArrowHollow" => (arrow_pointer(false), [2.0, 2.0]),
        "DirectAnchor" => (format!("{}{}", compact_arrow(false), square_mark(17.0, 17.0, false)), [2.0, 2.0]),
        "DirectAnchorSelected" => (format!("{}{}", compact_arrow(false), square_mark(17.0, 17.0, true)), [2.0, 2.0]),
        "Crosshair" => (crosshair_full(), [12.0, 12.0]),
        "ShearH" => (shear_h(), [12.0, 12.0]),
        "ShearV" => (format!("<g transform=\"rotate(90 12 12)\">{}</g>", shear_h()), [12.0, 12.0]),
        "Rotate" => (glyph_glyph(root, "rotate-cw")?, [12.0, 12.0]),
        "Text" => (i_beam(), [12.0, 12.0]),
        "TypeArea" => (type_area_art(), [12.0, 12.0]),
        "TypeOnPath" => (type_on_path_art(), [12.0, 12.0]),
        "Hand" => (glyph_glyph(root, "hand")?, [12.0, 12.0]),
        "HandGrab" => (glyph_glyph(root, "hand-grab")?, [12.0, 12.0]),
        "ZoomIn" => (glyph_glyph(root, "zoom-in")?, [11.0, 11.0]),
        "ZoomOut" => (zoom_out(), [11.0, 11.0]),
        "BlobBrush" | "Eraser" => ("<circle cx=\"12\" cy=\"12\" r=\"1.5\" fill=\"#000\" stroke=\"none\"/>".to_string(), [12.0, 12.0]),
        other => return Err(format!("no design for cursor {other}")),
    })
}

/// A glyph drawn from the icon set (or inline fallback for special shapes).
fn glyph_glyph(root: &Path, name: &str) -> Result<String, String> {
    match name {
        "hand-grab" => Ok(hand_grab()),
        _ => glyph_full(root, name),
    }
}

fn cursor_svg(art: &str) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"#000\" stroke-width=\"{}\" stroke-linecap=\"round\" stroke-linejoin=\"round\">{art}</svg>\n",
        num(INK)
    )
}

fn path(d: &str, fill: &str, stroke: &str) -> String {
    format!("<path d=\"{d}\" fill=\"{fill}\" stroke=\"{stroke}\"/>")
}

fn arrow_pointer(solid: bool) -> String {
    path(ARROW_POINTER, if solid { "#000" } else { "none" }, "#000")
}

/// The same stemless arrow scaled to 82 % around its tip, preserving every angle, so it leaves
/// room for a secondary glyph or badge while keeping the same 1.5-unit stroke weight.
fn compact_arrow(solid: bool) -> String {
    let d = "M2 2L2 15.12L6.1 11.02L11.84 11.02Z";
    path(d, if solid { "#000" } else { "none" }, "#000")
}

/// A pen nib using the arrow pointer's tip angles and outer sides, keeping the bridge between
/// its bottom corners, with a slit and breather hole fitted toward the bottom lines so both have
/// clear whitespace around them at small sizes. The bottom-right corner stays free for a status
/// badge.
fn pen_nib() -> String {
    format!(
        "{}{}{}",
        path(PEN_NIB_CONTOUR, "none", "#000"),
        path("M2.28 2.64L5.26 9.41", "none", "#000"),
        "<circle cx=\"6.03\" cy=\"11.15\" r=\"1.7\" fill=\"none\" stroke=\"#000\"/>"
    )
}

fn line_icon(root: &Path, id: &str) -> Result<Option<String>, String> {
    let art = match id {
        "Move" => glyph_glyph(root, "move")?,
        "ResizeH" => path("M2 12H22M6 8L2 12L6 16M18 8L22 12L18 16", "none", "#000"),
        "ResizeV" => format!("<g transform=\"rotate(90 12 12)\">{}</g>", path("M2 12H22M6 8L2 12L6 16M18 8L22 12L18 16", "none", "#000")),
        "ResizeNwSe" => glyph_glyph(root, "move-diagonal-2")?,
        "ResizeNeSw" => format!("<g transform=\"translate(24 0) scale(-1 1)\">{}</g>", glyph_glyph(root, "move-diagonal-2")?),
        "NotAllowed" => {
            format!("{}{}", "<circle cx=\"12\" cy=\"12\" r=\"10\" fill=\"none\" stroke=\"#000\"/>", path("M4.9 4.9L19.1 19.1", "none", "#000"))
        }
        _ => return Ok(None),
    };
    Ok(Some(art))
}

fn square_mark(cx: f32, cy: f32, filled: bool) -> String {
    let (side, fill, stroke) = if filled { (6.0, "#000", "none") } else { (5.0, "none", "#000") };
    let (x, y) = (cx - side / 2.0, cy - side / 2.0);
    format!("<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"1\" fill=\"{fill}\" stroke=\"{stroke}\"/>", num(x), num(y), num(side), num(side),)
}

fn crosshair_pointer() -> String {
    // Four ticks with a centre gap, so it reads as the full crosshair at reduced size. The centre
    // is marked for pixel snapping after the shared fit.
    format!("<g data-pixel-snap=\"6, 6\">{}</g>", path("M6 2V3.8M6 8.2V10M2 6H3.8M8.2 6H10", "none", "#000"))
}

fn crosshair_full() -> String {
    format!("<g data-pixel-snap=\"12, 12\">{}</g>", path("M12 2V10.5M12 13.5V22M2 12H10.5M13.5 12H22", "none", "#000"))
}

fn shear_h() -> String {
    format!("{}{}", path("M4 9H20M16 5L20 9L16 13", "none", "#000"), path("M4 15H20M8 11L4 15L8 19", "none", "#000"))
}

/// The RotateToward pointer: a quarter-circle arc with 90° arrowheads at its endpoints, its
/// midpoint on the hotspot at (12, 12) and bent around the corner toward the box, matching the
/// original painted turn pointer. Each arrowhead is centred on its endpoint tangent, tilted 2°
/// outward to balance the whitespace between the two arms and the curving path while keeping
/// the axis-aligned octants crisp at cursor size. It is turned in 45° steps for the eight corners.
fn rotate_toward_glyph() -> String {
    format!(
        "{}{}{}",
        path("M5.52 14.55A9.5 9.5 0 0 1 18.48 14.55", "none", "#000"),
        path("M5.70 12.01L5.52 14.55L8.06 14.73", "none", "#000"),
        path("M15.94 14.73L18.48 14.55L18.30 12.01", "none", "#000")
    )
}

fn i_beam() -> String {
    path("M12 4V20M9 4H15M9 20H15", "none", "#000")
}

fn i_beam_tight() -> String {
    path("M12 6V18M10 6H14M10 18H14", "none", "#000")
}

fn vertical_i_beam() -> String {
    path("M4 12H20M8 8V16M16 8V16", "none", "#000")
}

fn zoom_out() -> String {
    // The zoom-in nav glyph with its plus reduced to a minus.
    format!(
        "{}{}{}",
        "<circle cx=\"11\" cy=\"11\" r=\"8\" fill=\"none\" stroke=\"#000\"/>",
        path("M21 21L16.65 16.65", "none", "#000"),
        path("M8 11H14", "none", "#000")
    )
}

fn hand_grab() -> String {
    // A closed hand: a rounded palm silhouette with finger joints, in the same line language.
    path(
        "M7.5 11.5V7.2a1.6 1.6 0 0 1 3.2 0v3.6M10.7 10.8V5.9a1.6 1.6 0 0 1 3.2 0v4.9M13.9 10.8V6.8a1.6 1.6 0 0 1 3.2 0v5.4M17.1 12.2V9.6a1.6 1.6 0 0 1 3.2 0v4.6c0 4.2-3.6 6.2-7.2 6.2h-1.5c-2.4 0-4.1-.8-5.4-2.1l-3.6-3.6a1.7 1.7 0 0 1 2.4-2.4l2.5 2.5",
        "none",
        "#000",
    )
}

fn badge_chip(kind: &str) -> String {
    badge_chip_at(kind, BADGE_X, BADGE_Y, BADGE_HALF)
}

fn badge_chip_at(kind: &str, cx: f32, cy: f32, h: f32) -> String {
    let s = prec(h / 3.5);
    let mark = match kind {
        "Add" | "CountAdd" => path("M-3.5 0H3.5M0 -3.5V3.5", "none", "#000"),
        "Subtract" | "CountDelete" => path("M-3.5 0H3.5", "none", "#000"),
        "Close" => "<circle cx=\"0\" cy=\"0\" r=\"3.25\" fill=\"none\" stroke=\"#000\"/>".to_string(),
        "Continue" => path("M-2 -3.5L1.85 0L-2 3.5", "none", "#000"),
        "Move" | "CountMove" => path("M-3.5 0H3.5M0.5 -3L3.5 0L0.5 3", "none", "#000"),
        "Copy" => "<path d=\"M-3.5 -0.5V-3.5H0.5\" fill=\"none\" stroke=\"#000\"/><rect x=\"-0.75\" y=\"-0.75\" width=\"4.25\" height=\"4.25\" rx=\"0.6\" fill=\"none\" stroke=\"#000\"/>".to_string(),
        "NotAllowed" => "<circle cx=\"0\" cy=\"0\" r=\"3.25\" fill=\"none\" stroke=\"#000\"/><path d=\"M-2.2 2.2L2.2 -2.2\" fill=\"none\" stroke=\"#000\"/>".to_string(),
        "Corner" => path("M-3.5 3.5V0A3.5 3.5 0 0 1 0 -3.5H3.5", "none", "#000"),
        "Arrow" => path("M-3.5 -3L3.5 0L-3.5 3Z", "none", "#000"),
        "Target" => format!(
            "{}<circle cx=\"0\" cy=\"0\" r=\"1.5\" fill=\"#000\" stroke=\"none\"/>",
            path("M0 -3.5V3.5M-3.5 0H3.5", "none", "#000")
        ),
        "Intersect" => path("M-3 -3L3 3M-3 3L3 -3", "none", "#000"),
        "Scissors" => path("M-3 -3L3 3M-3 3L3 -3", "none", "#000"),
        "NewPath" => "<path d=\"M0 -3.8C0.5 -1.4 1.4 -0.5 3.8 0C1.4 0.5 0.5 1.4 0 3.8C-0.5 1.4 -1.4 0.5 -3.8 0C-1.4 -0.5 -0.5 -1.4 0 -3.8Z\" fill=\"#000\" stroke=\"none\"/>".to_string(),
        "Join" => path("M-3.5 3.5L-1 0H0M3.5 3.5L1 0H0M0 0V-3.5", "none", "#000"),
        "Convert" => path("M-3.5 3.5L0 -3.5L3.5 3.5", "none", "#000"),
        "Curve" => path("M-3.5 3.5A4.8 4.8 0 0 1 3.5 -3.5", "none", "#000"),
        "Sparkle" => path("M0 -3.5L0.9 -0.9L3.5 0L0.9 0.9L0 3.5L-0.9 0.9L-3.5 0L-0.9 -0.9Z", "none", "#000"),
        _ => path("M-3.5 0H3.5", "none", "#000"),
    };
    if (h - 3.5).abs() < f32::EPSILON {
        format!("<g transform=\"translate({},{})\">{mark}</g>", num(cx), num(cy))
    } else {
        format!("<g transform=\"translate({},{}) scale({s})\">{mark}</g>", num(cx), num(cy))
    }
}

/// Existing original cursor marks normalized to the kit: white halo strokes are dropped, ink
/// strokes and fills keep their geometry, and every element inherits the root stroke width.
fn canonical_cursor_mark(svg: &str) -> Result<String, String> {
    let open = svg.find("<svg").ok_or("no <svg>")?;
    let root_end = tag_end(svg, open).ok_or("unterminated <svg>")?;
    let root = &svg[open..root_end];
    let root_fill = attr(root, "fill").unwrap_or_else(|| "none".to_string());
    let inner = svg_inner(svg).ok_or("no svg content")?;
    let mut out = String::new();
    let mut transforms = vec![Affine::IDENTITY];
    let mut at = 0;
    while let Some(rel) = inner[at..].find('<') {
        let lt = at + rel;
        if inner[lt..].starts_with("<!--") {
            at = inner[lt..].find("-->").map(|i| lt + i + 3).unwrap_or(inner.len());
            continue;
        }
        let Some(end) = tag_end(&inner, lt) else { break };
        let tag = &inner[lt..end];
        at = end;
        if tag.starts_with("</") {
            if tag_name(tag) == "g" && transforms.len() > 1 {
                transforms.pop();
            }
            continue;
        }
        if tag.starts_with("<?") || tag.starts_with("<!") {
            continue;
        }
        let name = tag_name(tag);
        if name == "g" {
            let parent = transforms.last().copied().unwrap_or(Affine::IDENTITY);
            let local = attr(tag, "transform").map(|s| parse_transform(&s)).unwrap_or(Affine::IDENTITY);
            transforms.push(parent.mul(local));
            continue;
        }
        if !matches!(name, "path" | "circle" | "rect" | "line" | "polygon" | "polyline" | "ellipse") {
            continue;
        }
        let ancestor = transforms.last().copied().unwrap_or(Affine::IDENTITY);
        let own = attr(tag, "transform").map(|s| parse_transform(&s)).unwrap_or(Affine::IDENTITY);
        let total = ancestor.mul(own);
        let fill = attr(tag, "fill").unwrap_or_else(|| root_fill.clone());
        let stroke = attr(tag, "stroke");
        if stroke.as_deref() == Some("#fff") || stroke.as_deref() == Some("#ffffff") {
            continue;
        }
        let white_detail = fill == "#fff" && (stroke.is_none() || stroke.as_deref() == Some("none"));
        if white_detail {
            continue;
        }
        let small_dot = name == "circle" && attr(tag, "r").and_then(|r| r.parse::<f32>().ok()).is_some_and(|r| r <= 1.8);
        let (out_fill, out_stroke) = if fill == "none" && stroke.is_none() {
            continue;
        } else if fill == "#000" && small_dot {
            ("#000".to_string(), "none".to_string())
        } else {
            ("none".to_string(), "#000".to_string())
        };
        let geom = rewrite_tag(name, tag, &out_fill, &out_stroke, total);
        out.push_str(&geom);
    }
    if out.is_empty() {
        return Err("cursor mark has no ink".to_string());
    }
    Ok(out)
}

fn rewrite_tag(name: &str, tag: &str, fill: &str, stroke: &str, transform: Affine) -> String {
    let mut tag_out = format!("<{name}");
    for (key, value) in attrs(tag) {
        if matches!(key.as_str(), "fill" | "stroke" | "stroke-width" | "stroke-linecap" | "stroke-linejoin" | "transform") {
            continue;
        }
        let _ = write!(tag_out, " {key}=\"{}\"", esc_attr(&value));
    }
    if !transform.is_identity() {
        let _ = write!(tag_out, " transform=\"{}\"", transform.svg_matrix());
    }
    let _ = write!(tag_out, " fill=\"{fill}\" stroke=\"{stroke}\"/>");
    tag_out
}

/// Normalize a Lucide/custom icon inner into the kit's ink-only grammar: currentColor becomes
/// black, explicit stroke widths are dropped so `glyph_tile` can set the 1.5-unit weight after
/// scaling, and filled areas are drawn as outlines except for small dots.
fn normalized_icon_inner(svg: &str) -> Result<String, String> {
    let mut inner = svg_inner(svg).ok_or("no svg content")?;
    inner = strip_comments(&inner);
    inner = replace_all(&inner, "currentColor", "#000");
    inner = replace_all(&inner, "fill=\"white\"", "fill=\"none\"");
    inner = replace_all(&inner, "stroke=\"white\"", "stroke=\"#fff\"");
    inner = replace_all(&inner, "fill=\"black\"", "fill=\"#000\"");
    inner = replace_all(&inner, "stroke=\"black\"", "stroke=\"#000\"");
    inner = replace_all(&inner, "fill=\"#fff\"", "fill=\"none\"");
    inner = strip_attribute(&inner, "stroke-width");
    inner = strip_attribute(&inner, "class");
    inner = outline_fills(&inner);
    inner = inner.trim().to_string();
    if inner.is_empty() {
        return Err("icon has no content".to_string());
    }
    Ok(inner)
}

/// Convert filled shapes to outlines so icons made for thin strokes keep the kit's line language at
/// 1.5-unit ink; tiny filled dots stay solid.
fn outline_fills(markup: &str) -> String {
    let mut out = String::with_capacity(markup.len());
    let mut at = 0;
    while let Some(rel) = markup[at..].find('<') {
        let lt = at + rel;
        out.push_str(&markup[at..lt]);
        let Some(end) = tag_end(markup, lt) else {
            out.push_str(&markup[lt..]);
            return out;
        };
        let tag = &markup[lt..end];
        at = end;
        if tag.starts_with("</") || tag.starts_with("<!") || tag.starts_with("<?") {
            out.push_str(tag);
            continue;
        }
        let name = tag_name(tag);
        if !matches!(name, "path" | "circle" | "rect" | "ellipse" | "line" | "polygon" | "polyline") {
            out.push_str(tag);
            continue;
        }
        let original: Vec<(String, String)> = attrs(tag);
        let fill = original.iter().find(|(k, _)| k == "fill").map(|(_, v)| v.as_str());
        let Some(fill) = fill.filter(|f| *f != "none") else {
            out.push_str(tag);
            continue;
        };
        let _ = fill;
        let small_dot = match name {
            "circle" => original.iter().find(|(k, _)| k == "r").and_then(|(_, v)| v.parse::<f32>().ok()).is_some_and(|r| r <= 2.05),
            "rect" => {
                let w = original.iter().find(|(k, _)| k == "width").and_then(|(_, v)| v.parse::<f32>().ok()).unwrap_or(99.0);
                let h = original.iter().find(|(k, _)| k == "height").and_then(|(_, v)| v.parse::<f32>().ok()).unwrap_or(99.0);
                w <= 3.8 && h <= 3.8
            }
            _ => false,
        };
        let mut parts: Vec<(String, String)> = Vec::new();
        for (key, value) in original {
            if key == "fill" || key == "stroke" || key == "fill-opacity" {
                continue;
            }
            parts.push((key, value));
        }
        if small_dot {
            parts.push(("fill".to_string(), "#000".to_string()));
            parts.push(("stroke".to_string(), "none".to_string()));
        } else {
            parts.push(("fill".to_string(), "none".to_string()));
            parts.push(("stroke".to_string(), "#000".to_string()));
        }
        let mut rebuilt = format!("<{name}");
        for (key, value) in parts {
            let _ = write!(rebuilt, " {key}=\"{}\"", esc_attr(&value));
        }
        rebuilt.push_str("/>");
        out.push_str(&rebuilt);
    }
    out.push_str(&markup[at..]);
    out
}

fn strip_comments(src: &str) -> String {
    let mut out = String::new();
    let mut at = 0;
    while let Some(rel) = src[at..].find("<!--") {
        let lt = at + rel;
        out.push_str(&src[at..lt]);
        at = src[lt..].find("-->").map(|i| lt + i + 3).unwrap_or(src.len());
    }
    out.push_str(&src[at..]);
    out
}

fn strip_attribute(src: &str, name: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut at = 0;
    while let Some(rel) = src[at..].find('<') {
        let lt = at + rel;
        out.push_str(&src[at..lt]);
        let Some(end) = tag_end(src, lt) else {
            out.push_str(&src[lt..]);
            return out;
        };
        let tag = &src[lt..end];
        if tag.starts_with("</") || tag.starts_with("<!--") {
            out.push_str(tag);
        } else {
            let mut clean = String::from("<");
            clean.push_str(tag_name(tag));
            for (key, value) in attrs(tag) {
                if key == name {
                    continue;
                }
                let _ = write!(clean, " {key}=\"{}\"", esc_attr(&value));
            }
            if tag.trim_end().ends_with("/>") {
                clean.push_str("/>");
            } else {
                clean.push('>');
            }
            out.push_str(&clean);
        }
        at = end;
    }
    out.push_str(&src[at..]);
    out
}

fn replace_all(src: &str, from: &str, to: &str) -> String {
    src.replace(from, to)
}

fn svg_inner(src: &str) -> Option<String> {
    let open = src.find("<svg")?;
    let start = tag_end(src, open)?;
    let end = src.rfind("</svg")?;
    (end > start).then(|| src[start..end].to_string())
}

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

fn tag_name(tag: &str) -> &str {
    let rest = tag.strip_prefix('<').unwrap_or(tag);
    let rest = rest.strip_prefix('/').unwrap_or(rest);
    let end = rest.find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>').unwrap_or(rest.len());
    &rest[..end]
}

fn attrs(tag: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let bytes = tag.as_bytes();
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
        let ks = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' && bytes[i] != b'>' && bytes[i] != b'/' {
            i += 1;
        }
        let key = &tag[ks..i];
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
        let Some(&q) = bytes.get(i) else { break };
        if q != b'"' && q != b'\'' {
            continue;
        }
        i += 1;
        let vs = i;
        let Some(rel) = tag[i..].find(q as char) else { break };
        i += rel;
        out.push((key.to_string(), tag[vs..i].to_string()));
        i += 1;
    }
    out
}

fn attr(tag: &str, name: &str) -> Option<String> {
    attrs(tag).into_iter().find(|(k, _)| k == name).map(|(_, v)| v)
}

fn esc_attr(value: &str) -> String {
    value.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

#[derive(Clone)]
struct RasterCursor {
    id: String,
    group: String,
    one: Vec<u8>,
    two: Vec<u8>,
    hotspot1: [u32; 2],
    hotspot2: [u32; 2],
}

fn rasterize_cursor(svg: &str, size: u32) -> Result<image::RgbaImage, String> {
    let tree = craft_svg::tree::parse_text(svg, &craft_svg::tree::Limits::default(), &craft_svg::tree::usvg::Options::default())
        .map_err(|e| format!("parse cursor SVG: {e}"))?;
    let scale = size as f32 / ICON;
    let ts = craft_svg::tree::usvg::Transform::from_scale(scale, scale);
    let pixmap =
        craft_svg::tree::draw::render(&tree, ts, size, size, 0, 64 << 20).map_err(|refusal| format!("render cursor SVG: {}", refusal.message))?;
    let raw = pixmap.take_demultiplied();
    image::RgbaImage::from_raw(size, size, raw).ok_or_else(|| "cursor raster has the wrong byte length".to_string())
}

fn write_png(path: &Path, size: u32, image: &image::RgbaImage) -> Result<Vec<u8>, String> {
    if image.dimensions() != (size, size) {
        return Err(format!("{}: expected {size}x{size}, got {:?}", path.display(), image.dimensions()));
    }
    let mut bytes = Vec::new();
    image.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).map_err(|e| format!("{}: {e}", path.display()))?;
    std::fs::write(path, &bytes).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(bytes)
}

fn pixel_hotspot(hotspot: [f32; 2], size: u32) -> [u32; 2] {
    let scale = size as f32 / ICON;
    let max = size.saturating_sub(1) as i32;
    hotspot.map(|v| ((v * scale).round() as i32).clamp(0, max) as u32)
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let a = u32::from(chunk[0]);
        let b = chunk.get(1).map_or(0, |v| u32::from(*v));
        let c = chunk.get(2).map_or(0, |v| u32::from(*v));
        let n = (a << 16) | (b << 8) | c;
        out.push(char::from(TABLE[((n >> 18) & 63) as usize]));
        out.push(char::from(TABLE[((n >> 12) & 63) as usize]));
        if chunk.len() > 1 {
            out.push(char::from(TABLE[((n >> 6) & 63) as usize]));
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(char::from(TABLE[(n & 63) as usize]));
        } else {
            out.push('=');
        }
    }
    out
}

fn js_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}

fn action_html(rasters: &[RasterCursor]) -> String {
    let mut data = String::from("const CURSORS=[");
    for (i, cursor) in rasters.iter().enumerate() {
        if i > 0 {
            data.push(',');
        }
        let _ = write!(
            data,
            "[{},{},\"{}\",\"{}\",[{},{}],[{},{}]]",
            js_string(&cursor.id),
            js_string(&cursor.group),
            base64(&cursor.one),
            base64(&cursor.two),
            cursor.hotspot1[0],
            cursor.hotspot1[1],
            cursor.hotspot2[0],
            cursor.hotspot2[1]
        );
    }
    data.push_str("];");
    let first = rasters.first().map(|c| c.id.as_str()).unwrap_or("cursor");
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
<title>Cursor kit — test in action</title>\n<style>\n\
* {{ box-sizing: border-box; }}\n\
body {{ margin: 0; background: #eef0f3; color: #23272e; font: 13px/1.35 system-ui, -apple-system, sans-serif; }}\n\
header {{ position: sticky; top: 0; z-index: 10; background: #eef0f3; border-bottom: 1px solid #cfd3d9; padding: 12px 18px 10px; }}\n\
h1 {{ margin: 0 0 3px; font-size: 17px; }}\n\
header p {{ margin: 0 0 8px; color: #5b6470; }}\n\
.controls {{ display: flex; gap: 16px; align-items: center; flex-wrap: wrap; margin-bottom: 8px; }}\n\
.controls label {{ display: inline-flex; gap: 5px; align-items: center; cursor: pointer; }}\n\
#selName {{ color: #3d4651; font-weight: 600; }}\n\
.stage {{ display: flex; height: 76px; border-radius: 6px; overflow: hidden; border: 1px solid #8c929a; }}\n\
.band {{ flex: 1; display: flex; align-items: flex-end; justify-content: center; padding: 4px; font-size: 10px; color: #fff; text-shadow: 0 1px 1px #0009; }}\n\
.b1 {{ background: #ffffff; color: #555c66; text-shadow: none; }}\n\
.b2 {{ background: #808080; }}\n\
.b3 {{ background: #17191d; }}\n\
.b4 {{ background: linear-gradient(135deg, #f4b24f, #d9534f 45%, #3f7fd9); }}\n\
.b5 {{ background: repeating-linear-gradient(45deg, #e7e9ec 0 8px, #b9bec6 8px 16px); color: #30343a; text-shadow: none; }}\n\
main {{ padding: 14px 18px 40px; max-width: 1220px; }}\n\
section {{ margin-top: 18px; }}\n\
h2 {{ margin: 0 0 8px; font-size: 13px; color: #3d4651; }}\n\
h2 span {{ font-weight: 400; color: #6c7480; }}\n\
.grid {{ display: grid; grid-template-columns: repeat(auto-fill, minmax(166px, 1fr)); gap: 10px; }}\n\
.card {{ background: #808080; border: 1px solid #62666c; border-radius: 7px; padding: 8px; color: #f2f3f5; cursor: pointer; user-select: none; }}\n\
.card.sel {{ outline: 3px solid #276ef1; outline-offset: 1px; }}\n\
.card .id {{ font-weight: 650; font-size: 12px; text-align: center; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }}\n\
.card .imgs {{ display: flex; align-items: center; justify-content: center; gap: 10px; height: 52px; margin: 3px 0; }}\n\
.card img {{ display: block; }}\n\
.card img.one {{ width: 24px; height: 24px; }}\n\
.card img.two {{ width: 48px; height: 48px; }}\n\
.card .meta {{ font-size: 10px; text-align: center; opacity: 0.88; }}\n\
#ghost {{ position: fixed; left: 0; top: 0; width: 24px; height: 24px; display: none; pointer-events: none; z-index: 1000; will-change: transform; }}\n\
.ghost-on, .ghost-on * {{ cursor: none !important; }}\n\
</style>\n</head>\n<body>\n\
<header>\n<h1>Cursor kit — test in action</h1>\n\
<p>Hover any card to see that cursor; click a card to apply it to the test surface. Cards show the 1× (24×24) and 2× (48×48) rasters at their native sizes; the pointer overlay stays 24×24 CSS px and uses the selected raster at the same size in every browser.</p>\n\
<div class=\"controls\">\n\
<label><input type=\"radio\" name=\"res\" value=\"1x\" checked> 1× raster (24×24)</label>\n\
<label><input type=\"radio\" name=\"res\" value=\"2x\"> Retina 2× (48×48 raster at 24 CSS px)</label>\n\
<span>Selected: <span id=\"selName\">{}</span></span>\n\
<span id=\"device\"></span>\n\
</div>\n\
<div id=\"stage\" class=\"stage\">\n\
<div class=\"band b1\">white</div><div class=\"band b2\">mid gray</div><div class=\"band b3\">dark</div>\n\
<div class=\"band b4\">gradient</div><div class=\"band b5\">pattern</div>\n\
</div>\n</header>\n<main id=\"main\"></main>\n\
<img id=\"ghost\" alt=\"\" aria-hidden=\"true\">\n\
<script>\n{}\n\
const state = {{ res: '1x', sel: 0, hover: null }};\n\
const selName = document.getElementById('selName');\n\
const ghost = document.getElementById('ghost');\n\
const device = document.getElementById('device');\n\
const dpr = window.devicePixelRatio || 1;\n\
device.textContent = dpr > 1.01 ? 'Display ' + dpr + '×: 2× is sharper at the same 24 CSS px size' : 'Display 1×: both rasters draw at 24 CSS px';\n\
const pointer = {{ x: 0, y: 0, inside: false }};\n\
let ghostShown = '';\n\
let ghostVisible = false;\n\
const setGhostVisible = (visible) => {{\n\
  if (ghostVisible === visible) return;\n\
  ghostVisible = visible;\n\
  ghost.style.display = visible ? 'block' : 'none';\n\
  document.body.classList.toggle('ghost-on', visible);\n\
}};\n\
const showGhostCursor = () => {{\n\
  if (!pointer.inside) return;\n\
  const i = state.hover === null ? state.sel : state.hover;\n\
  const c = CURSORS[i];\n\
  const key = state.res + ':' + i;\n\
  if (ghostShown !== key) {{\n\
    ghost.src = 'data:image/png;base64,' + (state.res === '1x' ? c[2] : c[3]);\n\
    ghost.dataset.i = i; ghost.dataset.res = state.res;\n\
    ghostShown = key;\n\
  }}\n\
  const h = state.res === '1x' ? c[4] : [c[5][0] / 2, c[5][1] / 2];\n\
  ghost.style.transform = 'translate3d(' + (pointer.x - h[0]) + 'px,' + (pointer.y - h[1]) + 'px,0)';\n\
  setGhostVisible(true);\n\
}};\n\
const refresh = () => {{\n\
  selName.textContent = CURSORS[state.sel][0];\n\
  showGhostCursor();\n\
}};\n\
const cards = [];\n\
let curGroup = '';\n\
let grid = null;\n\
for (let i = 0; i < CURSORS.length; i++) {{\n\
  const c = CURSORS[i];\n\
  if (c[1] !== curGroup) {{\n\
    curGroup = c[1];\n\
    const section = document.createElement('section');\n\
    const h2 = document.createElement('h2');\n\
    h2.textContent = curGroup;\n\
    grid = document.createElement('div');\n\
    grid.className = 'grid';\n\
    section.appendChild(h2);\n\
    section.appendChild(grid);\n\
    document.getElementById('main').appendChild(section);\n\
  }}\n\
  const card = document.createElement('div');\n\
  card.className = 'card';\n\
  card.dataset.i = i;\n\
  card.addEventListener('pointerenter', (e) => {{\n\
    if (e.pointerType !== 'touch') {{ state.hover = i; showGhostCursor(); }}\n\
  }});\n\
  card.addEventListener('pointerleave', () => {{\n\
    if (state.hover === i) {{ state.hover = null; showGhostCursor(); }}\n\
  }});\n\
  const id = document.createElement('div');\n\
  id.className = 'id'; id.textContent = c[0];\n\
  const imgs = document.createElement('div');\n\
  imgs.className = 'imgs';\n\
  const one = document.createElement('img'); one.className = 'one'; one.width = 24; one.height = 24;\n\
  one.src = 'data:image/png;base64,' + c[2]; one.alt = '';\n\
  const two = document.createElement('img'); two.className = 'two'; two.width = 48; two.height = 48;\n\
  two.src = 'data:image/png;base64,' + c[3]; two.alt = '';\n\
  imgs.appendChild(one); imgs.appendChild(two);\n\
  const meta = document.createElement('div');\n\
  meta.className = 'meta';\n\
  meta.textContent = '1x ' + c[4].join(',') + ' · 2x ' + c[5].join(',');\n\
  card.appendChild(id); card.appendChild(imgs); card.appendChild(meta);\n\
  card.addEventListener('click', () => {{\n\
    state.sel = i;\n\
    cards.forEach((el) => el.classList.remove('sel'));\n\
    card.classList.add('sel');\n\
    refresh();\n\
  }});\n\
  cards.push(card);\n\
  grid.appendChild(card);\n\
}}\n\
const move = (e) => {{\n\
  if (e.pointerType === 'touch') return;\n\
  if (pointer.inside && pointer.x === e.clientX && pointer.y === e.clientY) return;\n\
  pointer.x = e.clientX; pointer.y = e.clientY; pointer.inside = true;\n\
  showGhostCursor();\n\
}};\n\
window.addEventListener('pointerrawupdate', move, {{ passive: true }});\n\
window.addEventListener('pointermove', move, {{ passive: true }});\n\
document.documentElement.addEventListener('pointerleave', () => {{\n\
  pointer.inside = false; state.hover = null;\n\
  setGhostVisible(false);\n\
}});\n\
window.addEventListener('blur', () => {{\n\
  pointer.inside = false; state.hover = null;\n\
  setGhostVisible(false);\n\
}});\n\
document.querySelectorAll('input[name=\"res\"]').forEach((r) => r.addEventListener('change', () => {{\n\
  if (r.checked) {{ state.res = r.value; refresh(); }}\n\
}}));\n\
cards[0].classList.add('sel');\n\
refresh();\n\
</script>\n</body>\n</html>\n",
        esc_attr(first),
        data
    )
}

fn preview_html(specs: &[Spec]) -> String {
    let mut groups: Vec<(String, Vec<&Spec>)> = Vec::new();
    for spec in specs {
        match groups.iter_mut().find(|(g, _)| *g == spec.group) {
            Some((_, list)) => list.push(spec),
            None => groups.push((spec.group.clone(), vec![spec])),
        }
    }
    let drawn = specs.iter().filter(|s| !s.system).count();
    let mut html = String::from(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>Cursor kit proposal</title>\n<style>\n\
         :root { color-scheme: light; }\n\
         * { box-sizing: border-box; }\n\
         body { margin: 0; background: #eef0f3; color: #23272e; font: 13px/1.35 system-ui, -apple-system, sans-serif; }\n\
         header { padding: 20px 24px 8px; }\n\
         h1 { margin: 0 0 4px; font-size: 18px; }\n\
         header p { margin: 0; color: #5b6470; }\n\
         main { padding: 0 24px 32px; max-width: 980px; }\n\
         section { margin-top: 20px; }\n\
         h2 { margin: 0 0 8px; font-size: 13px; font-weight: 650; color: #3d4651; }\n\
         .grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(120px, 1fr)); gap: 10px; }\n\
         figure { margin: 0; background: #808080; border: 1px solid #62666c; border-radius: 6px; padding: 8px 8px 6px; text-align: center; }\n\
         figure > svg { display: block; width: 96px; height: 96px; margin: 0 auto 4px; }\n\
         figcaption { font-size: 11px; color: #f2f3f5; overflow-wrap: anywhere; }\n\
         .system { display: flex; align-items: center; justify-content: center; width: 96px; height: 96px; margin: 0 auto 4px; border: 1px dashed #d5d8dc; border-radius: 4px; color: #f2f3f5; font-size: 11px; }\n\
         </style>\n</head>\n<body>\n<header>\n<h1>Cursor kit proposal</h1>\n",
    );
    let _ = write!(
        html,
        "<p>{} vector cursors + {} OS-drawn variation (Busy). Single-tone for now; the two-tone halo treatment is a separate pass. Open <code>sheet.svg</code> for hotspots.</p>\n</header>\n<main>\n",
        drawn,
        specs.len() - drawn
    );
    for (group, list) in &groups {
        let _ = writeln!(html, "<section>\n<h2>{} <span>({})</span></h2>\n<div class=\"grid\">", esc_attr(group), list.len());
        for spec in list {
            if spec.system {
                let _ = writeln!(html, "<figure><div class=\"system\">OS cursor</div><figcaption>{}</figcaption></figure>", esc_attr(&spec.id));
            } else {
                let art = cursor_svg(&spec.art);
                let _ = writeln!(
                    html,
                    "<figure title=\"hotspot [{}, {}]\">{}<figcaption>{id}</figcaption></figure>",
                    num(spec.hotspot[0]),
                    num(spec.hotspot[1]),
                    art.trim_end(),
                    id = esc_attr(&spec.id)
                );
            }
        }
        html.push_str("</div>\n</section>\n");
    }
    html.push_str("</main>\n</body>\n</html>\n");
    html
}

fn sheet(specs: &[Spec]) -> Result<String, String> {
    let mut groups: Vec<(String, Vec<&Spec>)> = Vec::new();
    for spec in specs {
        match groups.iter_mut().find(|(g, _)| *g == spec.group) {
            Some((_, list)) => list.push(spec),
            None => groups.push((spec.group.clone(), vec![spec])),
        }
    }
    const CELL: f32 = 112.0;
    const ART: f32 = 96.0;
    const COLS: usize = 5;
    const HEAD: f32 = 20.0;
    const LABEL: f32 = 18.0;
    let scale = ART / ICON;
    let mut cells = String::new();
    let mut y = 8.0f32;
    for (group, list) in &groups {
        let _ = write!(cells, "<g class=\"group\"><text x=\"8\" y=\"{}\" class=\"ghead\">{}</text>", num(y + 14.0), esc_attr(group));
        for (i, spec) in list.iter().enumerate() {
            let x = 8.0 + (i % COLS) as f32 * CELL;
            let cy = y + HEAD + (i / COLS) as f32 * (CELL + LABEL);
            let _ = write!(cells, "<g id=\"{}\" transform=\"translate({},{})\">", spec.id, num(x), num(cy));
            let _ = write!(cells, "<rect class=\"cell\" width=\"{0}\" height=\"{0}\" fill=\"#808080\" stroke=\"#62666c\"/>", num(ART));
            if spec.system {
                let _ = write!(
                    cells,
                    "<text class=\"sys\" x=\"{}\" y=\"{}\" text-anchor=\"middle\">OS cursor</text>",
                    num(ART / 2.0),
                    num(ART / 2.0 + 3.0)
                );
            } else {
                let _ = write!(
                    cells,
                    "<g transform=\"scale({})\" fill=\"none\" stroke=\"#000\" stroke-width=\"{}\" stroke-linecap=\"round\" stroke-linejoin=\"round\">{}</g>",
                    num(scale),
                    num(INK),
                    spec.art
                );
                let _ = write!(
                    cells,
                    "<path class=\"hot\" d=\"M{} {} m-6,0 h12 m-6,-6 v12\"/>",
                    num(spec.hotspot[0] * scale),
                    num(spec.hotspot[1] * scale)
                );
            }
            let _ = write!(
                cells,
                "<text class=\"lbl\" x=\"{}\" y=\"{}\" text-anchor=\"middle\">{}</text></g>",
                num(ART / 2.0),
                num(ART + LABEL - 5.0),
                esc_attr(&spec.id)
            );
        }
        cells.push_str("</g>");
        y += HEAD + (list.len().div_ceil(COLS)) as f32 * (CELL + LABEL) + 8.0;
    }
    let width = 8.0 * 2.0 + COLS as f32 * CELL;
    Ok(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\" font-family=\"sans-serif\" shape-rendering=\"geometricPrecision\">\
         <style>text{{font-size:8px;fill:#333}}.ghead{{font-size:11px;font-weight:bold}}.cell{{}}.hot{{stroke:#e0f;stroke-width:1;fill:none}}.sys{{font-size:9px;fill:#f2f3f5}}.lbl{{}}</style>\
         <rect width=\"100%\" height=\"100%\" fill=\"#eef0f3\"/>{cells}</svg>\n",
        num(width),
        num(y)
    ))
}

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

fn num(v: f32) -> String {
    let rounded = (v * 100.0).round() / 100.0;
    if rounded == rounded.trunc() {
        format!("{}", rounded as i32)
    } else {
        let s = format!("{rounded:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_mark_drops_baked_halo_and_stroke_weights() {
        let src = r##"<svg xmlns="http://www.w3.org/2000/svg" fill="none"><path d="M2 2L8 8" stroke="#fff" stroke-width="3"/><path d="M2 2L8 8" stroke="#000" stroke-width="1.2"/><path d="M4 4h6v6H4Z" fill="#000"/><path d="M6 6h4v4H6Z" fill="#fff"/></svg>"##;
        let out = canonical_cursor_mark(src).unwrap_or_default();
        assert!(!out.contains("stroke=\"#fff\""), "{out}");
        assert!(!out.contains("stroke-width") && !out.contains("fill=\"#fff\""), "{out}");
        assert!(!out.contains("fill=\"#000\""), "large solid fills become line outlines: {out}");
        assert_eq!(out.matches("<path").count(), 2, "{out}");
    }

    #[test]
    fn normalized_icon_uses_one_ink_colour_without_weights() {
        let src = r##"<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M2 2L8 8" stroke-width="1.4"/><rect x="4" y="4" width="5" height="5" fill="currentColor" stroke="none"/><circle cx="18" cy="18" r="1.5" fill="currentColor" stroke="none"/></svg>"##;
        let out = normalized_icon_inner(src).unwrap_or_default();
        assert!(out.contains("stroke=\"#000\"") && !out.contains("currentColor"), "{out}");
        assert!(!out.contains("stroke-width"), "{out}");
        assert!(out.contains("fill=\"none\" stroke=\"#000\""), "a large filled shape becomes an outline: {out}");
        assert!(out.contains("fill=\"#000\" stroke=\"none\""), "a small filled dot stays solid: {out}");
    }

    #[test]
    fn glyph_bounds_cover_paths_and_primitives() {
        let b = markup_bounds(r##"<circle cx="12" cy="12" r="3"/><path d="M2 2L8 8"/>"##).unwrap_or(Bounds {
            min_x: 0.0,
            min_y: 0.0,
            max_x: 0.0,
            max_y: 0.0,
        });
        assert!((b.min_x - 2.0).abs() < 0.01 && (b.max_x - 15.0).abs() < 0.01, "{} {} {}", b.min_x, b.max_x, b.max_y);
        assert!((b.min_y - 2.0).abs() < 0.01 && (b.max_y - 15.0).abs() < 0.01, "{} {}", b.min_y, b.max_y);
    }

    #[test]
    fn markup_bounds_follow_group_transforms() {
        let b = markup_bounds(r##"<g transform="translate(4 2) scale(2)"><rect x="1" y="1" width="3" height="3"/></g>"##).unwrap();
        assert!((b.min_x - 6.0).abs() < 0.01 && (b.min_y - 4.0).abs() < 0.01, "{} {} {}", b.min_x, b.min_y, b.max_y);
        assert!((b.max_x - 12.0).abs() < 0.01 && (b.max_y - 10.0).abs() < 0.01, "{} {}", b.max_x, b.max_y);
        let r = markup_bounds(r##"<g transform="rotate(90 12 12)"><rect x="10" y="8" width="4" height="2"/></g>"##).unwrap();
        assert!((r.min_x - 14.0).abs() < 0.01 && (r.max_x - 16.0).abs() < 0.01, "{} {}", r.min_x, r.max_x);
        assert!((r.min_y - 10.0).abs() < 0.01 && (r.max_y - 14.0).abs() < 0.01, "{} {}", r.min_y, r.max_y);
    }

    #[test]
    fn underlay_expands_a_stroke_by_one_unit() {
        let art = r##"<path d="M12 12H18" fill="none" stroke="#000" stroke-width="1.5"/>"##;
        let underlay = underlay_markup(art);
        assert!(underlay.contains("fill=\"#fff\"") && underlay.contains("stroke=\"none\""), "{underlay}");
        // The 1.5-wide stroke becomes 3.5 wide (1 unit over on each side): y spans 10.25..13.75.
        assert!(underlay.contains("10.25") || underlay.contains("10.24"), "{underlay}");
        assert!(underlay.contains("13.75") || underlay.contains("13.76"), "{underlay}");
    }

    #[test]
    fn underlay_expands_a_filled_disc_by_one_unit() {
        let art = r##"<circle cx="12" cy="12" r="2" fill="#000" stroke="none"/>"##;
        let underlay = underlay_markup(art);
        // A filled 2-unit disc becomes a 3-unit disc: the white edge sits at x=9 and x=15.
        assert!(underlay.contains("fill=\"#fff\"") && underlay.contains("stroke=\"none\""), "{underlay}");
        let b = markup_bounds(&underlay).unwrap();
        assert!((b.min_x - 9.0).abs() < 0.05 && (b.max_x - 15.0).abs() < 0.05, "{underlay}");
        assert!((b.min_y - 9.0).abs() < 0.05 && (b.max_y - 15.0).abs() < 0.05, "{underlay}");
    }

    #[test]
    fn rasterizes_normal_and_retina_cursor_sizes() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><rect x="6" y="6" width="12" height="12" fill="#000"/></svg>"##;
        let normal = rasterize_cursor(svg, NORMAL_RASTER).unwrap_or_else(|e| panic!("normal raster: {e}"));
        let retina = rasterize_cursor(svg, RETINA_RASTER).unwrap_or_else(|e| panic!("retina raster: {e}"));
        assert_eq!((normal.width(), normal.height()), (24, 24));
        assert_eq!((retina.width(), retina.height()), (48, 48));
        let drawn = |img: &image::RgbaImage| img.pixels().filter(|px| px[3] > 128).count();
        let (one, two) = (drawn(&normal), drawn(&retina));
        assert!(one > 100, "the normal raster draws the rectangle: {one} opaque pixels");
        assert!(two >= one * 3 && two <= one * 5, "the retina raster covers four times the area: {one} vs {two}");
    }

    #[test]
    fn action_html_is_self_contained() {
        let rasters = vec![RasterCursor {
            id: "Pen".into(),
            group: "Drawing".into(),
            one: vec![0, 1, 2],
            two: vec![3, 4, 5, 6],
            hotspot1: [7, 8],
            hotspot2: [14, 16],
        }];
        let html = action_html(&rasters);
        for external in ["http://", "https://", "<link", "@import", "fetch(", "XMLHttpRequest", "src=\""] {
            assert!(!html.contains(external), "action.html must not reference external content: {external}");
        }
        assert!(html.contains("<style>") && html.contains("<script>"), "CSS and JS stay inline");
        assert!(html.contains("data:image/png;base64,"), "the PNGs use data URLs");
        assert!(html.contains("<img id=\"ghost\""), "the preview uses the inline 24px pointer overlay");
        assert!(html.contains("#ghost { position: fixed; left: 0; top: 0; width: 24px; height: 24px;"), "the pointer overlay stays 24 CSS px");
        assert!(html.contains("ghost.src = 'data:image/png;base64,' + (state.res === '1x' ? c[2] : c[3]);"), "the overlay picks the 1× or 2× raster");
        assert!(html.contains("const h = state.res === '1x' ? c[4] : [c[5][0] / 2, c[5][1] / 2];"), "the hotspot scales with the chosen raster");
        assert!(!html.contains("image-set("), "does not rely on browser cursor image-set scaling");
        assert!(html.contains(".card img.two { width: 48px; height: 48px; }"), "the 2× card preview shows its native 48px size");
        assert!(html.contains("two.width = 48; two.height = 48;"), "the 2× card preview is drawn at 48 CSS px");
        for bytes in [base64(&rasters[0].one), base64(&rasters[0].two)] {
            assert!(html.contains(&bytes), "every raster is embedded as base64 in the inline table");
        }
        for after in html.split("url(").skip(1) {
            assert!(after.starts_with("\"data:image/png;base64,"), "cursor URLs stay inline data: {:.60}", after);
        }
    }

    #[test]
    fn crosshair_centres_snap_to_pixel_centres_after_fit() {
        for (art, center) in [(crosshair_pointer(), 6.0f32), (crosshair_full(), 12.0f32)] {
            let (snapped, shift) = snap_pixel_centers(&art, 0.9157, 0.8966, 0.5406);
            assert!(!snapped.contains("data-pixel-snap"), "{snapped}");
            let [dx, dy] = shift.unwrap_or([0.0, 0.0]);
            let x = (center + dx) * 0.9157 + 0.8966;
            let y = (center + dy) * 0.9157 + 0.5406;
            assert!((x - ((x - 0.5).round() + 0.5)).abs() < 0.001 && (y - ((y - 0.5).round() + 0.5)).abs() < 0.001, "{x} {y}");
        }
    }

    #[test]
    fn groups_expand_rotate_toward_for_every_octant() {
        let manifest = "[[cursor]]\nid = \"RotateToward\"\ngroup = \"Transform and resize\"\n";
        let ids: Vec<String> = (0..8).map(|o| format!("RotateToward{o}")).collect();
        let (groups, order) = groups(manifest, &ids).unwrap_or_default();
        assert_eq!(order.len(), 8);
        for id in ids {
            assert_eq!(groups.get(&id).map(String::as_str), Some("Transform and resize"), "{id}");
        }
    }

    #[test]
    fn markup_bounds_and_underlay_apply_a_shape_transform() {
        let art = r##"<rect x="4" y="4" width="4" height="2" fill="#000" stroke="none" transform="rotate(90 12 12)"/>"##;
        let b = markup_bounds(art).unwrap_or(Bounds { min_x: 0.0, min_y: 0.0, max_x: 0.0, max_y: 0.0 });
        assert!(b.min_x > 17.0 && b.max_x < 21.0 && b.min_y > 3.0 && b.max_y < 9.0, "{} {} {} {}", b.min_x, b.min_y, b.max_x, b.max_y);
        let underlay = underlay_markup(art);
        let u = markup_bounds(&underlay).unwrap_or(Bounds { min_x: 0.0, min_y: 0.0, max_x: 0.0, max_y: 0.0 });
        assert!(u.min_x < b.min_x - 0.9 && u.max_x > b.max_x + 0.9 && u.min_y < b.min_y - 0.9 && u.max_y > b.max_y + 0.9, "{underlay}");
    }

    #[test]
    fn canonical_mark_preserves_group_and_shape_transforms() {
        let src = r##"<svg viewBox="0 0 24 24" fill="none"><g transform="translate(2 3)"><path d="M1 1L3 3" fill="none" stroke="#000" transform="scale(2)"/><g transform="rotate(90 12 12)"><circle cx="12" cy="4" r="1" fill="none" stroke="#000"/></g></g></svg>"##;
        let out = canonical_cursor_mark(src).unwrap_or_default();
        assert!(out.contains("transform=\"matrix(2 0 0 2 2 3)\""), "shape + parent transform: {out}");
        assert!(out.contains("transform=\"matrix(0 1 -1 0 26 3)\""), "nested group transform: {out}");
    }

    #[test]
    fn kebab_names_a_complete_cursor_file() {
        assert_eq!(kebab("PenAdd"), "pen-add");
        assert_eq!(kebab("RotateToward3"), "rotate-toward3");
    }

    #[test]
    fn compact_path_numbers_split_at_second_decimal_point() {
        let nums: Vec<f32> = path_tokens("M7.54.54-7.07-.5")
            .into_iter()
            .filter_map(|tok| match tok {
                PathTok::Num(v) => Some(v),
                PathTok::Cmd(_) => None,
            })
            .collect();
        assert_eq!(nums, vec![7.54, 0.54, -7.07, -0.5]);
    }
}
