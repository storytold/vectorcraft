//! Object › Graph › Marker….

use serde_json::{Value, json};
use vectorcraft_graph::{design_names, markers_fit, regenerate};

use super::designs::{bring_in_for, from_library, libraries_json};
use super::edit::{spec_of, target};
use super::series::{picked_series, reselect_series};
use crate::cmd::bad;
use crate::{Result, Session};

pub(super) fn set_marker(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "graph.marker";
    let id = target(s, p, C)?;
    let mut spec = spec_of(s, id)?;
    let count = spec.rows.iter().map(Vec::len).max().unwrap_or(0).min(vectorcraft_doc::MAX_GRAPH_SERIES);
    let picked = picked_series(s, p, id, count, C)?;
    let mut names = design_names(&s.doc()?.doc);
    let Some(v) = p.get("design") else {
        // The design the picked series (all of them with none picked) share, or null.
        let all: Vec<usize> = if picked.is_empty() { (0..count).collect() } else { picked };
        // A design deleted since doesn't count: those series draw the default marker.
        let used: Vec<Option<&String>> =
            all.iter().map(|i| spec.series_markers.get(*i).and_then(Option::as_ref).filter(|n| names.contains(n))).collect();
        let shared = used.first().copied().flatten().filter(|d| used.iter().all(|x| *x == Some(*d)));
        let mut out = json!({ "designs": names, "design": shared });
        if let Some(libs) = libraries_json(s) {
            out["libraries"] = libs;
        }
        return Ok(out);
    };
    // A design of a loaded library comes into the document in the same undo step.
    let library = from_library(s, p, C)?;
    names.extend(library.as_ref().map(|(_, n)| n.clone()));
    let design = match v {
        Value::Null => None,
        Value::String(n) if names.contains(n) => Some(n.clone()),
        Value::String(n) => return Err(bad(C, format!("no design named `{n}`"))),
        _ => return Err(bad(C, "`design` is a design name, or null for the default marker")),
    };
    let reselect: Vec<u32> = if p.get("seriesIndexes").is_none() { picked.iter().filter_map(|i| u32::try_from(*i).ok()).collect() } else { vec![] };
    let targets: Vec<usize> = if picked.is_empty() { (0..count).collect() } else { picked };
    spec.series_markers.truncate(count);
    spec.series_markers.resize(count, None);
    for i in targets {
        if let Some(m) = spec.series_markers.get_mut(i) {
            *m = design.clone();
        }
    }
    while spec.series_markers.last().is_some_and(Option::is_none) {
        spec.series_markers.pop();
    }
    let fits = match &library {
        Some((lib, name)) => {
            let mut probe = (*s.doc()?.doc).clone();
            bring_in_for(&mut probe, lib, name, id, &mut spec)?;
            markers_fit(&probe, &spec)
        }
        None => markers_fit(&s.doc()?.doc, &spec),
    };
    if !fits {
        return Err(bad(C, "the design is too big to draw at every data point of this graph"));
    }
    let warnings = s.edit("Graph Marker", |d, sel| {
        let warnings = match &library {
            Some((lib, name)) => bring_in_for(d, lib, name, id, &mut spec)?,
            None => vec![],
        };
        regenerate(d, id, spec)?;
        if !reselect.is_empty() {
            reselect_series(d, sel, id, &reselect);
        }
        Ok(warnings)
    })?;
    let mut out = json!({ "id": id.0 });
    crate::cmd::clipboard::resources::Imported::warn(&warnings, &mut out);
    Ok(out)
}
