use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use vectorcraft_flatten::{Targets, flattenable, flattens_whole, report_targets, whole_document};
use vectorcraft_render::effects::stroke::{trims_inner_lobes, with_trim_inner_lobes};

use super::{
    Document, FlattenOptions, FlattenReport, Highlight, Node, NodeId, Overprints, Result, Session, Value, bad, named_ids, outermost, roots_of,
    switch_or, targets,
};
use crate::cmd::recorded_text;

/// The top-level objects among `ids` (or the selection), in paint order: a layer with transparency
/// of its own is one object ([`flattens_whole`]), other layers stand for their contents, those of
/// their sublayers included; hidden and locked objects and clipping paths are left alone. A layer
/// with transparency of its own that is targeted in the Layers panel counts with the selection while
/// all of its art is selected.
pub(super) fn target_roots(s: &Session, p: &Value) -> Result<Targets> {
    // Ruler guides are not art: they stay where they are.
    fn objects(d: &Document, n: &Node, layers: &mut HashSet<NodeId>, whole: &mut Vec<NodeId>, out: &mut Vec<NodeId>) {
        if !n.is_layer() {
            if !n.is_ruler_guide() {
                out.push(n.id);
            }
            return;
        }
        if !layers.insert(n.id) {
            return;
        }
        if flattens_whole(d, n) {
            whole.push(n.id);
        } else {
            n.children().into_iter().flatten().for_each(|c| objects(d, c, layers, whole, out));
        }
    }
    let st = s.doc()?;
    let d = &st.doc;
    let mut named = targets(s, p)?;
    if named_ids(p)?.is_none()
        && let Some(layer) = st.selection.target.and_then(|id| d.node(id)).filter(|n| n.is_layer() && flattens_whole(d, n))
    {
        let selected: HashSet<NodeId> = named.iter().copied().collect();
        // Paths made into guides leave the selection while guides are locked.
        if layer.layer_art(true).iter().all(|id| selected.contains(id) || d.node(*id).is_some_and(Node::is_guide)) {
            named.push(layer.id);
        }
    }
    let (mut layers, mut whole, mut ids) = (HashSet::new(), vec![], vec![]);
    for id in named {
        if let Some(n) = d.node(id) {
            objects(d, n, &mut layers, &mut whole, &mut ids);
        }
    }
    let mut keyed: Vec<(Vec<usize>, NodeId)> = ids.into_iter().filter_map(|id| d.index_path(id).map(|p| (p, id))).collect();
    keyed.sort();
    keyed.dedup();
    let mut roots = roots_of(d, keyed.into_iter().map(|(_, id)| id).collect());
    if !whole.is_empty() {
        roots.append(&mut whole);
        roots = outermost(d, roots);
        roots.sort_by_key(|id| d.index_path(*id));
    }
    Ok(flattenable(d, roots))
}

impl Session {
    /// What flattening would do with the options `p` asks for (as `flattener.preview`): the
    /// options and the report.
    pub fn flattener_report(&self, p: &Value) -> Result<(FlattenOptions, FlattenReport)> {
        const C: &str = "flattener.preview";
        let trim = switch_or(p, "trimInnerStrokeLobes", trims_inner_lobes(), C)?;
        let mut o = self.flatten_options(p).map_err(|m| bad(C, m))?;
        if let Some(v) = recorded_text(p, "overprints", C)? {
            let ov = Overprints::parse(v).ok_or_else(|| bad(C, format!("unknown overprints `{v}` (preserve, simulate or discard)")))?;
            o.discards_overprints = o.preserve_overprints && ov == Overprints::Discard;
            o.preserve_overprints = ov == Overprints::Preserve;
        }
        let doc = &*self.doc()?.doc;
        // Objects given by id flatten as Object › Flatten Transparency flattens them. The whole
        // document flattens as an export flattens it, without its template layers.
        o.in_layers = named_ids(p)?.is_some();
        o.prints_overprints = o.preserve_overprints && !o.in_layers;
        let r = with_trim_inner_lobes(trim, || -> Result<FlattenReport> {
            let (targets, groups, art) = match o.in_layers {
                true => (target_roots(self, p)?, HashMap::new(), Cow::Borrowed(doc)),
                false => whole_document(doc, &o),
            };
            let mut r = report_targets(&art, targets, &groups, &o)?;
            // The highlight and its bounds leave out the template layers too.
            if let Cow::Owned(art) = art {
                r.prepared.get_or_insert(art);
            }
            Ok(r)
        })?;
        Ok((o, r))
    }
}

pub(super) fn preview(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "flattener.preview";
    let h = match recorded_text(p, "highlight", C)? {
        Some(v) => Highlight::parse(v).ok_or_else(|| bad(C, format!("unknown highlight `{v}`")))?,
        None => Highlight::None,
    };
    let (o, r) = s.flattener_report(p)?;
    let trim = switch_or(p, "trimInnerStrokeLobes", trims_inner_lobes(), C)?;
    let doc = &s.doc()?.doc;
    let mut out = with_trim_inner_lobes(trim, || r.to_json(doc, h));
    out["options"] = serde_json::to_value(&o).unwrap_or_default();
    Ok(out)
}
