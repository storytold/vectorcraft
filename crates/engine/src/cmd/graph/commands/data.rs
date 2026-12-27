//! Object › Graph › Data…, and the data that a `Graph Data` variable gives a graph.

use serde_json::{Value, json};
use vectorcraft_doc::graph::parse_csv;
use vectorcraft_doc::{Document, GraphKind, GraphSpec, NodeId};
use vectorcraft_graph::{
    drop_empty_rows, graph_data_from_grid, graph_data_text, graph_grid_from_text, keep_right_series, regenerate, switch_xy, transpose,
};

use super::edit::{spec_of, target};
use crate::cmd::{bad, switch_or, text_param};
use crate::{EngineError, Result, Session};

/// The graph value (the CSV form [`apply_csv`] reads) of a graph data file's bytes, read as Graph
/// Data's Import Data reads the file into its sheet and Apply sends the sheet: so applying the
/// value gives a graph the data that Import Data and Apply give it.
pub(crate) fn graph_csv_from_file(bytes: &[u8]) -> Result<String> {
    let data = graph_data_from_grid(&graph_grid_from_text(&graph_data_text(bytes)));
    let mut spec = GraphSpec::default();
    apply_data(&mut spec, &data, "dataset.import")?;
    Ok(spec.to_csv())
}

/// Apply CSV graph data to the graph root `id` and rebuild its art (Variables data merge), as `graph.setData` with
/// `csv` does. Data the graph already holds leaves the graph as it is.
pub(crate) fn apply_csv(d: &mut Document, id: NodeId, csv: &str) -> Result<()> {
    let Some(node) = d.node(id) else {
        return Err(EngineError::NoNode(id));
    };
    let Some(current) = node.extras().graph.as_deref() else {
        return Err(bad("graph.applyCsv", format!("node {} is not a graph", id.0)));
    };
    let mut spec = current.clone();
    apply_data(&mut spec, &json!({ "csv": csv }), "graph.applyCsv")?;
    keep_right_series(&mut spec);
    if spec == *current {
        return Ok(());
    }
    regenerate(d, id, spec)
}

/// Apply the data `p` gives (`csv`, `series`, `categories`, `rows`) to `g`; true when it gave any. A null is read as a
/// key left out. A `csv` that is not a string, a `series` or `categories` that is not a list, and `rows` that are not
/// lists of numbers and nulls are errors, and `g` is left as it was.
pub(super) fn apply_data(g: &mut GraphSpec, p: &Value, cmd: &str) -> Result<bool> {
    let list = |key: &str| -> Result<Option<&Vec<Value>>> {
        match p.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Array(a)) => Ok(Some(a)),
            Some(v) => Err(bad(cmd, format!("`{key}` must be a list, not {v}"))),
        }
    };
    let csv = text_param(p, "csv", cmd)?;
    let strings = |a: &Vec<Value>| a.iter().map(|x| x.as_str().map(str::to_string).unwrap_or_else(|| x.to_string())).collect::<Vec<_>>();
    let series = list("series")?.map(strings);
    let categories = list("categories")?.map(strings);
    // A null is a blank cell.
    let rows = list("rows")?
        .map(|rows| {
            rows.iter()
                .map(|r| {
                    let bad_row = || bad(cmd, format!("`rows` must be lists of numbers or nulls, not {r}"));
                    r.as_array()
                        .ok_or_else(bad_row)?
                        .iter()
                        .map(|v| if v.is_null() { Ok(None) } else { v.as_f64().map(|v| Some(v).filter(|v| v.is_finite())).ok_or_else(bad_row) })
                        .collect::<Result<Vec<_>>>()
                })
                .collect::<Result<Vec<_>>>()
        })
        .transpose()?;
    let mut changed = false;
    if let Some(csv) = csv {
        let (s, c, r) = parse_csv(csv);
        g.series = s;
        // Series labels up to the last one given, as Graph Data's sheet keeps them
        // ([`graph_data_from_grid`]): `to_csv` writes a blank label for each series without one.
        while g.series.last().is_some_and(String::is_empty) {
            g.series.pop();
        }
        g.categories = c;
        g.set_cells(r);
        changed = true;
    }
    if let Some(s) = series {
        g.series = s;
        changed = true;
    }
    if let Some(c) = categories {
        g.categories = c;
        changed = true;
    }
    if let Some(rows) = rows {
        g.set_cells(rows);
        changed = true;
    }
    drop_empty_rows(g);
    Ok(changed)
}

pub(super) fn set_data(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "graph.setData";
    let id = target(s, p, C)?;
    let mut spec = spec_of(s, id)?;
    let flip = switch_or(p, "transpose", false, C)?;
    let swap = switch_or(p, "switchXY", false, C)?;
    if swap && spec.kind != GraphKind::Scatter {
        return Err(bad(C, "Switch x/y is for scatter graphs"));
    }
    // Transpose and Switch x/y act after any new data in the same call.
    let changed = apply_data(&mut spec, p, C)?;
    if flip {
        // The categories become series: at most as many as a graph has series.
        if spec.cells().len() > vectorcraft_doc::MAX_GRAPH_SERIES {
            return Err(bad(
                C,
                format!("a graph has at most {} series, so it transposes with at most that many categories", vectorcraft_doc::MAX_GRAPH_SERIES),
            ));
        }
        transpose(&mut spec);
        drop_empty_rows(&mut spec);
    }
    if swap {
        switch_xy(&mut spec);
    }
    if !(changed || flip || swap) {
        // Blank cells come back as null, so the rows can be edited and sent back as they are.
        return Ok(json!({ "csv": spec.to_csv(), "series": spec.series, "categories": spec.categories, "rows": spec.cells() }));
    }
    keep_right_series(&mut spec);
    s.edit("Graph Data", |d, _| regenerate(d, id, spec))?;
    Ok(json!({ "id": id.0 }))
}
