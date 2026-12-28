//! Object › Graph › Column….

use serde_json::{Value, json};
use vectorcraft_doc::{ColumnDesign, ColumnType, Fractions};
use vectorcraft_graph::{column_designs_fit, design_names, regenerate};

use super::designs::{bring_in_for, from_library, libraries_json};
use super::edit::{spec_of, target};
use super::series::{picked_series, reselect_series};
use crate::cmd::bad;
use crate::{Result, Session};

pub(super) fn set_column(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "graph.column";
    let id = target(s, p, C)?;
    let mut spec = spec_of(s, id)?;
    let count = spec.rows.iter().map(Vec::len).max().unwrap_or(0).min(vectorcraft_doc::MAX_GRAPH_SERIES);
    let picked = picked_series(s, p, id, count, C)?;
    let mut names = design_names(&s.doc()?.doc);
    let all: Vec<usize> = if picked.is_empty() { (0..count).collect() } else { picked.clone() };
    // The column design the picked series (all of them with none picked) share; a design deleted since doesn't count,
    // as those series draw plain columns.
    let used: Vec<Option<&ColumnDesign>> =
        all.iter().map(|i| spec.series_columns.get(*i).and_then(Option::as_ref).filter(|c| names.contains(&c.design))).collect();
    let shared = used.first().copied().flatten().filter(|c| used.iter().all(|x| *x == Some(*c))).cloned();
    let Some(v) = p.get("design") else {
        let options = shared.clone().unwrap_or_default();
        let mut out = json!({
            "designs": names,
            "design": shared.map(|c| c.design),
            "columnType": options.column_type.id(),
            "each": options.each,
            "fractions": options.fractions.id(),
        });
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
        _ => return Err(bad(C, "`design` is a design name, or null for plain columns")),
    };
    let mut options = shared.unwrap_or_default();
    if let Some(t) = p.get("columnType") {
        options.column_type =
            t.as_str().and_then(ColumnType::parse).ok_or_else(|| bad(C, "`columnType` is vertical, uniform, repeating or sliding"))?;
    }
    if let Some(e) = p.get("each") {
        options.each =
            e.as_f64().filter(|e| e.is_finite() && *e > 0.0).ok_or_else(|| bad(C, "`each` is the value one design stands for, more than 0"))?;
    }
    if let Some(f) = p.get("fractions") {
        options.fractions = f.as_str().and_then(Fractions::parse).ok_or_else(|| bad(C, "`fractions` is chop or scale"))?;
    }
    let reselect: Vec<u32> = if p.get("seriesIndexes").is_none() { picked.iter().filter_map(|i| u32::try_from(*i).ok()).collect() } else { vec![] };
    spec.series_columns.truncate(count);
    spec.series_columns.resize(count, None);
    for i in all {
        if let Some(c) = spec.series_columns.get_mut(i) {
            *c = design.clone().map(|design| ColumnDesign { design, ..options.clone() });
        }
    }
    while spec.series_columns.last().is_some_and(Option::is_none) {
        spec.series_columns.pop();
    }
    // Drawn once on a copy of the document, to refuse designs past the budget before the edit.
    let mut probe = (*s.doc()?.doc).clone();
    if let Some((lib, name)) = &library {
        bring_in_for(&mut probe, lib, name, id, &mut spec)?;
    }
    if !column_designs_fit(&mut probe, &spec) {
        return Err(bad(C, "the design is too big to draw in every column of this graph"));
    }
    let warnings = s.edit("Graph Column", |d, sel| {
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
