//! Cutter output: `cut.preview`, `cut.dryRun` and `cut.export` lay the selected paths out on a
//! cutter's media ([`vectorcraft_cut`]), and give the toolpaths with their length and time, the
//! program as text, or the program in a cutter language; `cut.machines` lists the machines a job
//! can be set up for. None of them changes the document or talks to a device. [`program`] gives the
//! Cut dialog the program it sends.

use std::collections::HashSet;

use serde_json::{Value, json};
use vectorcraft_cut::{Language, Layout, Limits, MACHINES, Machine, Options, Origin, Plan, Program, Tool, Tooling};
use vectorcraft_doc::Node;

use super::{
    CommandSpec, Result, Session, always, bad, checked_ids_or_selection, cmd, finite_numbers, has_doc, index_opt, number_or, switch_or, text_param,
};

/// The time estimate's speed by default, mm per second.
const DEFAULT_SPEED: f64 = 100.0;
/// The speeds the time estimate takes, mm per second.
const SPEED: std::ops::RangeInclusive<f64> = 1.0..=10_000.0;
/// The most program lines `cut.dryRun` gives back.
const MAX_TRANSCRIPT_LINES: usize = 10_000;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "cut.machines",
            "Cutting Machines",
            [],
            None,
            "{} the machines a cut job can be set up for (`machine` in cut.preview, cut.dryRun and cut.export); none of them has been checked on the machine itself → {machines: [{id, name, languages: [language ids, the default first], mediaWidth?: mm, mediaLength?: mm, steps: {language id: mm per program step}, speed?: [min, max] the machine's own steps (absent: set on its panel), force?: [min, max] (as speed), holders: the number of tool holders, tools: [tool ids, the default first], usb?: [vendor, product], verified: false, notes}], tools: [{id, name, pen}], languages: [{id, name, extension, setsSpeed, setsForce, setsBladeOffset}]}",
            always,
            machines
        ),
        cmd!(
            query "cut.preview",
            "Preview Cut",
            [],
            None,
            "{ids?: [object ids] (default: the selection), machine?: a cut.machines id (its languages, tools, speed and force ranges are checked, and its media size is used where mediaWidth or mediaLength is left out), language?: \"hpgl\"|\"gpgl\"|\"silhouetteLegacy\"|\"silhouetteCameo3\"|\"silhouetteCameo4\" (the machine's first, else hpgl; travel starts at the language's origin, the bottom-left corner for hpgl and the top-left for the others, and gpgl and the Silhouette languages end with a head-up move below the cut, counted in travel), tool?: \"blade\"|\"ratchet\"|\"autoblade\"|\"deepCut\"|\"kraft\"|\"rotary\"|\"punch\"|\"pen\" (the machine's first, else blade; with a machine, only its listed tools for holder 1), toolSpeed?: the machine's own speed steps (GP-GL languages only; within the machine's range, else from 1 to 255; left out: set on the panel), toolForce?: force steps (Silhouette languages only; as toolSpeed), bladeOffset?: mm (Silhouette languages only, not with a pen; from 0 to 2; default 0.9), tolerance?: mm (0.05; from 0.005 to 1; how far a flattened curve may lie from the curve on the media), origin?: \"corner\"|\"center\" (corner; the point of the laid-out design's box that position places), position?: [x, y] mm from the media's top-left corner (x right and y down; default [0, 0]), scale?: 1 (from 0.01 to 100), rotation?: degrees clockwise (0; from -360 to 360), mirrorHorizontal?: false, mirrorVertical?: false, copies?: 1 (from 1 to 1000), columns?: copies in a row (default: every copy in one row; from 1 to 1000), spacing?: mm between copies (5; from 0 to 10000), passes?: 1 (from 1 to 10), overcut?: mm past sharp corners (0; from 0 to 2), mediaWidth?: mm (from 1 to 100000, at most the machine's; unchecked when left out without a machine), mediaLength?: mm (as mediaWidth), maxPasses?: the most passes the machine takes (from 1 to 10; unchecked when left out), maxOvercut?: the largest overcut the machine takes in mm (from 0 to 2; unchecked when left out), speed?: mm per second for the time estimate (100; from 1 to 10000)} how the visible paths among the objects would be cut, laid out on the media; changes nothing → {paths: [[[x, y]…]…] the toolpaths in cut order (document points; each pass and the overcut included), travel: [[[x, y], [x, y]]…] the head-up moves (document points), mediaPaths and mediaTravel: the same in media mm, pathCount, cutLength: mm, travelLength: mm, seconds, bounds: [x0, y0, x1, y1] media mm, mediaWidth?: mm, mediaLength?: mm (given, or the machine's), language, warnings}",
            has_doc,
            preview
        ),
        cmd!(
            query "cut.dryRun",
            "Dry Run Cut",
            [],
            None,
            "{…the keys of cut.preview} the program cut.export would write for the visible paths among the objects, as text, one command per line; nothing is written or sent → {language, transcript: [lines] (at most 10,000), lines: the program's line count, bytes, pathCount, cutLength: mm, seconds, warnings}",
            has_doc,
            dry_run
        ),
        cmd!(
            "cut.export",
            "Export Cut File",
            [],
            None,
            "{path?: the file to write (without it the bytes come back as dataBase64), acknowledgeLoss?: bool (with path: write over the file the document was read from although reading it left things out), …the keys of cut.preview} writes the cut of the visible paths among the objects as a cutter program in its language, refusing a job whose coordinates, rounded to the language's units, fall outside the media's width or length; changes nothing in the document → {path?, dataBase64?, language, bytes, pathCount, cutLength: mm, seconds, warnings}",
            has_doc,
            export
        ),
    ]
}

/// A machine as `cut.machines` lists it.
fn machine_json(m: &Machine) -> Value {
    let mut out = json!({
        "id": m.id,
        "name": m.name,
        "languages": m.languages.iter().map(|l| l.id()).collect::<Vec<_>>(),
        "steps": m.languages.iter().map(|l| (l.id().to_string(), json!(l.step_mm()))).collect::<serde_json::Map<_, _>>(),
        "tools": m.tools.iter().map(|t| t.id()).collect::<Vec<_>>(),
        "holders": m.holders,
        "verified": m.verified,
        "notes": m.notes,
    });
    let range = |r: &std::ops::RangeInclusive<u32>| json!([r.start(), r.end()]);
    for (key, value) in [
        ("mediaWidth", m.media_width_mm.map(|v| json!(v))),
        ("mediaLength", m.media_length_mm.map(|v| json!(v))),
        ("speed", m.speed.as_ref().map(range)),
        ("force", m.force.as_ref().map(range)),
        ("usb", m.usb.map(|(v, p)| json!([v, p]))),
    ] {
        if let Some(value) = value {
            out[key] = value;
        }
    }
    out
}

fn machines(_: &mut Session, _: &Value) -> Result<Value> {
    let tools: Vec<Value> = Tool::ALL.iter().map(|t| json!({"id": t.id(), "name": t.name(), "pen": t.is_pen()})).collect();
    let languages: Vec<Value> = Language::ALL
        .iter()
        .map(|l| {
            json!({
                "id": l.id(),
                "name": l.name(),
                "extension": l.extension(),
                "setsSpeed": l.sets_speed(),
                "setsForce": l.sets_force(),
                "setsBladeOffset": l.sets_blade_offset(),
            })
        })
        .collect();
    Ok(json!({"machines": MACHINES.iter().map(machine_json).collect::<Vec<_>>(), "tools": tools, "languages": languages}))
}

fn preview(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "cut.preview";
    let (plan, speed) = planned(s, p, C)?;
    let to_doc = |&(x, y): &(f64, f64)| {
        let q = plan.to_document * vectorcraft_geom::Point::new(x, y);
        json!([round(q.x), round(q.y)])
    };
    let on_media = |&(x, y): &(f64, f64)| json!([round(x), round(y)]);
    let paths: Vec<Value> = plan.toolpaths.iter().map(|path| Value::Array(path.iter().map(to_doc).collect())).collect();
    let moves = plan.travel_in(plan.language);
    let travel: Vec<Value> = moves.iter().map(|m| json!([to_doc(&m[0]), to_doc(&m[1])])).collect();
    let media_paths: Vec<Value> = plan.toolpaths.iter().map(|path| Value::Array(path.iter().map(on_media).collect())).collect();
    let media_travel: Vec<Value> = moves.iter().map(|m| json!([on_media(&m[0]), on_media(&m[1])])).collect();
    let mut out = json!({
        "paths": paths,
        "travel": travel,
        "mediaPaths": media_paths,
        "mediaTravel": media_travel,
        "pathCount": plan.path_count,
        "cutLength": round(plan.cut_length_mm),
        "travelLength": round(plan.travel_length_in(plan.language)),
        "seconds": round(plan.estimated_seconds(speed, plan.language)),
        "bounds": plan.bounds_mm.map(round),
        "language": plan.language.id(),
        "warnings": plan.warnings,
    });
    if let Some(w) = plan.media_width_mm {
        out["mediaWidth"] = json!(w);
    }
    if let Some(l) = plan.media_length_mm {
        out["mediaLength"] = json!(l);
    }
    Ok(out)
}

fn dry_run(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "cut.dryRun";
    let (mut plan, speed) = planned(s, p, C)?;
    let (program, warnings) = vectorcraft_cut::program(&plan).map_err(|e| bad(C, e.to_string()))?;
    add_warnings(&mut plan, warnings);
    let mut transcript = program.transcript();
    let lines = transcript.len();
    transcript.truncate(MAX_TRANSCRIPT_LINES);
    Ok(json!({
        "language": plan.language.id(),
        "transcript": transcript,
        "lines": lines,
        "bytes": program.to_stream().len(),
        "pathCount": plan.path_count,
        "cutLength": round(plan.cut_length_mm),
        "seconds": round(plan.estimated_seconds(speed, plan.language)),
        "warnings": plan.warnings,
    }))
}

fn export(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "cut.export";
    let path = text_param(p, "path", C)?;
    if path.is_some_and(str::is_empty) {
        return Err(bad(C, "`path` is empty"));
    }
    if let Some(path) = path {
        super::fileio::check_not_lossy_overwrite(s.doc()?, path, p, C)?;
    }
    let (mut plan, speed) = planned(s, p, C)?;
    let (bytes, warnings) = vectorcraft_cut::encode(&plan).map_err(|e| bad(C, e.to_string()))?;
    add_warnings(&mut plan, warnings);
    let mut out = json!({
        "language": plan.language.id(),
        "bytes": bytes.len(),
        "pathCount": plan.path_count,
        "cutLength": round(plan.cut_length_mm),
        "seconds": round(plan.estimated_seconds(speed, plan.language)),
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

/// The program `cut.export` writes for `p` (the keys of cut.preview), and its plan with the
/// encoding's warnings added: what the Cut dialog's Send sends. Not a command, so automation can
/// preview and export a cut job but not send one to a machine. When the job goes to `file`, an
/// error if that is the file the document was read from and reading it left things out.
pub fn program(s: &Session, p: &Value, file: Option<&str>) -> Result<(Plan, Program)> {
    const C: &str = "cut.export";
    if let Some(losses) = file.and_then(|file| super::fileio::overwrite_losses(s.doc().ok()?, file, &json!({}))) {
        let what = super::fileio::losses_summary(losses);
        return Err(bad(
            C,
            format!(
                "this is the file the document was read from, and reading it left things out ({what}): sending the job there would lose them for good. Choose another file"
            ),
        ));
    }
    let (mut plan, _) = planned(s, p, C)?;
    let (program, warnings) = vectorcraft_cut::program(&plan).map_err(|e| bad(C, e.to_string()))?;
    add_warnings(&mut plan, warnings);
    Ok((plan, program))
}

/// Adds the encoding's warnings that the plan does not already have.
fn add_warnings(plan: &mut Plan, warnings: Vec<String>) {
    for warning in warnings {
        if !plan.warnings.contains(&warning) {
            plan.warnings.push(warning);
        }
    }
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

/// The cut options `p` gives, its omitted values at their defaults.
fn options(p: &Value, cmd: &str) -> Result<Options> {
    let d = Options::default();
    let l = Layout::default();
    let machine = match text_param(p, "machine", cmd)? {
        None => None,
        Some(id) => Some(vectorcraft_cut::machine(id).ok_or_else(|| bad(cmd, format!("`machine` must be a cut.machines id, not {id:?}")))?),
    };
    let language = match text_param(p, "language", cmd)? {
        None => machine.map_or(d.language, Machine::default_language),
        Some(id) => Language::from_id(id).ok_or_else(|| {
            let ids: Vec<&str> = Language::ALL.iter().map(|l| l.id()).collect();
            bad(cmd, format!("`language` must be one of {}, not {id:?}", ids.join(", ")))
        })?,
    };
    let tool = match text_param(p, "tool", cmd)? {
        None => machine.map_or(d.tooling.tool, Machine::default_tool),
        Some(id) => Tool::from_id(id).ok_or_else(|| {
            let ids: Vec<&str> = Tool::ALL.iter().map(|t| t.id()).collect();
            bad(cmd, format!("`tool` must be one of {}, not {id:?}", ids.join(", ")))
        })?,
    };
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
    let steps = |key: &str| -> Result<Option<u32>> { Ok(index_opt(p, key, cmd)?.map(|n| u32::try_from(n).unwrap_or(u32::MAX))) };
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
            cut_width_mm: None,
            max_passes: small("maxPasses")?,
            max_overcut_mm: optional("maxOvercut")?,
        },
        language,
        tooling: Tooling { tool, speed: steps("toolSpeed")?, force: steps("toolForce")?, blade_offset_mm: optional("bladeOffset")? },
        machine,
    };
    Ok(options)
}

/// `v` to a ten-thousandth, for replies that stay readable.
fn round(v: f64) -> f64 {
    (v * 1e4).round() / 1e4
}
