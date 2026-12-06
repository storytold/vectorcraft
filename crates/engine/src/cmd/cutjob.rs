//! Cutter output: `cut.preview` and `cut.export` lay the selected paths out on a cutter's media
//! ([`vectorcraft_cut`]), and give the toolpaths with their length and time, or the program in a
//! cutter language. Neither changes the document.

use std::collections::HashSet;

use serde_json::{Value, json};
use vectorcraft_cut::{Language, Layout, Limits, Options, Origin, Plan};
use vectorcraft_doc::Node;

use super::{CommandSpec, Result, Session, bad, checked_ids_or_selection, cmd, finite_numbers, has_doc, index_opt, number_or, switch_or, text_param};

/// The time estimate's speed by default, mm per second.
const DEFAULT_SPEED: f64 = 100.0;
/// The speeds the time estimate takes, mm per second.
const SPEED: std::ops::RangeInclusive<f64> = 1.0..=10_000.0;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "cut.preview",
            "Preview Cut",
            [],
            None,
            "{ids?: [object ids] (default: the selection), tolerance?: mm (0.05; from 0.005 to 1; how far a flattened curve may lie from the curve on the media), origin?: \"corner\"|\"center\" (corner; the point of the laid-out design's box that position places), position?: [x, y] mm from the media's top-left corner (x right and y down; default [0, 0]), scale?: 1 (from 0.01 to 100), rotation?: degrees clockwise (0; from -360 to 360), mirrorHorizontal?: false, mirrorVertical?: false, copies?: 1 (from 1 to 1000), columns?: copies in a row (default: every copy in one row; from 1 to 1000), spacing?: mm between copies (5; from 0 to 10000), passes?: 1 (from 1 to 10), overcut?: mm past sharp corners (0; from 0 to 2), mediaWidth?: mm (from 1 to 100000; unchecked when left out), mediaLength?: mm (as mediaWidth), maxPasses?: the most passes the machine takes (from 1 to 10; unchecked when left out), maxOvercut?: the largest overcut the machine takes in mm (from 0 to 2; unchecked when left out), language?: \"hpgl\"|\"gpgl\" (hpgl; travel starts at the language's origin, the bottom-left corner for hpgl and the top-left for gpgl, and gpgl ends with a head-up move below the cut, counted in travel), speed?: mm per second for the time estimate (100; from 1 to 10000)} how the visible paths among the objects would be cut, laid out on the media; changes nothing → {paths: [[[x, y]…]…] the toolpaths in cut order (document points; each pass and the overcut included), travel: [[[x, y], [x, y]]…] the head-up moves (document points), pathCount, cutLength: mm, travelLength: mm, seconds, bounds: [x0, y0, x1, y1] media mm, warnings}",
            has_doc,
            preview
        ),
        cmd!(
            "cut.export",
            "Export Cut File",
            [],
            None,
            "{path?: the file to write (without it the bytes come back as dataBase64), language?: \"hpgl\"|\"gpgl\" (hpgl), …the layout and cutting keys of cut.preview} writes the cut of the visible paths among the objects as a cutter program, refusing a job whose coordinates, rounded to the language's units, fall outside mediaWidth or mediaLength; changes nothing in the document → {path?, dataBase64?, language, bytes, pathCount, cutLength: mm, seconds, warnings}",
            has_doc,
            export
        ),
    ]
}

fn preview(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "cut.preview";
    let language = language(p, C)?;
    let (plan, speed) = planned(s, p, C)?;
    let to_doc = |&(x, y): &(f64, f64)| {
        let q = plan.to_document * vectorcraft_geom::Point::new(x, y);
        json!([round(q.x), round(q.y)])
    };
    let paths: Vec<Value> = plan.toolpaths.iter().map(|path| Value::Array(path.iter().map(to_doc).collect())).collect();
    let travel: Vec<Value> = plan.travel_in(language).iter().map(|m| json!([to_doc(&m[0]), to_doc(&m[1])])).collect();
    Ok(json!({
        "paths": paths,
        "travel": travel,
        "pathCount": plan.path_count,
        "cutLength": round(plan.cut_length_mm),
        "travelLength": round(plan.travel_length_in(language)),
        "seconds": round(plan.estimated_seconds(speed, language)),
        "bounds": plan.bounds_mm.map(round),
        "warnings": plan.warnings,
    }))
}

fn export(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "cut.export";
    let language = language(p, C)?;
    let path = text_param(p, "path", C)?;
    if path.is_some_and(str::is_empty) {
        return Err(bad(C, "`path` is empty"));
    }
    let (mut plan, speed) = planned(s, p, C)?;
    let (bytes, warnings) = vectorcraft_cut::encode(&plan, language).map_err(|e| bad(C, e.to_string()))?;
    for warning in warnings {
        if !plan.warnings.contains(&warning) {
            plan.warnings.push(warning);
        }
    }
    let mut out = json!({
        "language": language.id(),
        "bytes": bytes.len(),
        "pathCount": plan.path_count,
        "cutLength": round(plan.cut_length_mm),
        "seconds": round(plan.estimated_seconds(speed, language)),
        "warnings": plan.warnings,
    });
    match path {
        Some(path) => {
            super::fileio::write_file_with(path, &mut |w| w.write_all(&bytes))?;
            out["path"] = json!(path);
        }
        None => out["dataBase64"] = json!(vectorcraft_format::base64_encode(&bytes)),
    }
    Ok(out)
}

/// The cut plan `p` asks for, of the objects it names or the selection, and the speed of its time
/// estimate. Every value `p` gives is checked: a malformed or out-of-range one is an error.
fn planned(s: &Session, p: &Value, cmd: &str) -> Result<(Plan, f64)> {
    let options = options(p, cmd)?;
    let speed = number_or(p, "speed", DEFAULT_SPEED, cmd)?;
    if !SPEED.contains(&speed) {
        return Err(bad(cmd, "`speed` must be from 1 to 10000 mm per second"));
    }
    let mut ids = checked_ids_or_selection(s, p, cmd)?;
    let mut seen = HashSet::new();
    ids.retain(|id| seen.insert(*id));
    if ids.is_empty() {
        return Err(bad(cmd, "nothing to cut: select paths or give `ids`"));
    }
    let doc = &s.doc()?.doc;
    // An object inside a hidden group or layer is hidden too.
    let nodes: Vec<&Node> = ids.iter().filter(|&&id| doc.is_visible(id)).filter_map(|&id| doc.node(id)).collect();
    let mut plan = vectorcraft_cut::plan(&nodes, &options).map_err(|e| bad(cmd, e.to_string()))?;
    for node in &nodes {
        // Ancestry includes the layers and the object itself, which collect already checks.
        for id in doc.ancestry(node.id).into_iter().flatten().filter(|&id| id != node.id) {
            if let Some(container) = doc.node(id) {
                for warning in vectorcraft_cut::ignored_appearance(container) {
                    if !plan.warnings.iter().any(|w| w == warning) {
                        plan.warnings.push(warning.to_string());
                    }
                }
            }
        }
    }
    Ok((plan, speed))
}

/// The cutter language `p` names, HP-GL when it names none.
fn language(p: &Value, cmd: &str) -> Result<Language> {
    match text_param(p, "language", cmd)? {
        None => Ok(Language::default()),
        Some(id) => Language::from_id(id).ok_or_else(|| bad(cmd, format!("`language` must be \"hpgl\" or \"gpgl\", not {id:?}"))),
    }
}

/// The cut options `p` gives, its omitted values at their defaults.
fn options(p: &Value, cmd: &str) -> Result<Options> {
    let d = Options::default();
    let l = Layout::default();
    let origin = match text_param(p, "origin", cmd)? {
        None => l.origin,
        Some(id) => Origin::from_id(id).ok_or_else(|| bad(cmd, format!("`origin` must be \"corner\" or \"center\", not {id:?}")))?,
    };
    let position = match p.get("position") {
        None | Some(Value::Null) => l.position_mm,
        Some(v) => finite_numbers::<2>(v).map(|[x, y]| (x, y)).ok_or_else(|| bad(cmd, "`position` must be [x, y] in mm"))?,
    };
    let whole = |key: &str, default: u32| -> Result<u32> { Ok(index_opt(p, key, cmd)?.map_or(default, |n| u32::try_from(n).unwrap_or(u32::MAX))) };
    let small = |key: &str| -> Result<Option<u8>> { Ok(index_opt(p, key, cmd)?.map(|n| u8::try_from(n).unwrap_or(u8::MAX))) };
    let optional = |key: &str| -> Result<Option<f64>> {
        match p.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(_) => number_or(p, key, 0.0, cmd).map(Some),
        }
    };
    let options = Options {
        tolerance_mm: number_or(p, "tolerance", d.tolerance_mm, cmd)?,
        layout: Layout {
            origin,
            position_mm: position,
            scale: number_or(p, "scale", l.scale, cmd)?,
            rotation_deg: number_or(p, "rotation", l.rotation_deg, cmd)?,
            mirror_horizontal: switch_or(p, "mirrorHorizontal", l.mirror_horizontal, cmd)?,
            mirror_vertical: switch_or(p, "mirrorVertical", l.mirror_vertical, cmd)?,
            copies: whole("copies", l.copies)?,
            columns: match index_opt(p, "columns", cmd)? {
                // The layout reads 0 as every copy in one row, so a given 0 is refused here.
                Some(0) => return Err(bad(cmd, "columns must be from 1 to 1,000")),
                _ => whole("columns", l.columns)?,
            },
            spacing_mm: number_or(p, "spacing", l.spacing_mm, cmd)?,
        },
        passes: small("passes")?.unwrap_or(d.passes),
        overcut_mm: number_or(p, "overcut", d.overcut_mm, cmd)?,
        limits: Limits {
            media_width_mm: optional("mediaWidth")?,
            media_length_mm: optional("mediaLength")?,
            max_passes: small("maxPasses")?,
            max_overcut_mm: optional("maxOvercut")?,
        },
    };
    Ok(options)
}

/// `v` to a ten-thousandth, for replies that stay readable.
fn round(v: f64) -> f64 {
    (v * 1e4).round() / 1e4
}
