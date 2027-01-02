//! Window → Attributes: overprint, centre point display, image map, URL and note
//! (`attributes.set`), the fill rule (`path.setFillRule`) and, through `path.reverse`, the path
//! direction. The panel reads everything back with `attributes.info` ([`super::overprint`]).

use std::collections::BTreeSet;

use craft_geom::FillRule;
use serde_json::{Value, json};
use vectorcraft_doc::{Document, ImageMap, Node, NodeKind, ObjectAttributes};

use super::overprint::{AttributesInfo, OverprintJobs, apply_overprint, edit_counted, overprint_jobs};
use super::path::paths_in;
use super::{CommandSpec, NodeId, Result, Session, bad, cmd, has_doc, str_param, targets};

/// How many URLs the Attributes panel's recent list keeps: the most its Panel Options lets the
/// URL menu list.
pub const RECENT_URLS: usize = 30;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "attributes.set",
            "Attributes",
            [],
            None,
            "{overprintFill?: bool, overprintStroke?: bool (aimed as object.setOverprint's fill and stroke: with only type paths selected they change the type paths, and the other values the type objects), showCenter?: bool (the canvas shows the selected object's centre point), imageMap?: \"none\"|\"rectangle\"|\"polygon\", url?: string (\"\" removes it; SVG, PDF and .ai export link the object), note?: string, ids?|id?, item?: appearance item index|null, aligned?: bool, typePaths?: bool (both as object.setOverprint, for the overprint values), target?: \"object\"|\"contents\"} set the Attributes panel's values on ids or the selection, as one undo step (while an object of a dynamic symbol instance's art is selected, without ids or id: imageMap, url and note change the instance's, and overprintFill, overprintStroke and showCenter are refused); a URL given joins the recent URLs (attributes.info, newest first, at most 30) → {changed: objects}",
            has_doc,
            set
        ),
        cmd!(
            "path.setFillRule",
            "Fill Rule",
            [],
            None,
            "{rule: \"nonZero\"|\"evenOdd\", ids?|id?} the fill rule of the paths and compound paths in ids or the selection (groups: those inside), as one undo step → {changed}",
            has_doc,
            set_fill_rule
        ),
    ]
}

/// A fill rule as the commands name it.
pub(super) fn rule_name(r: FillRule) -> &'static str {
    match r {
        FillRule::NonZero => "nonZero",
        FillRule::EvenOdd => "evenOdd",
    }
}

fn parse_rule(s: &str) -> Option<FillRule> {
    match s.to_ascii_lowercase().replace(['-', ' ', '_'], "").as_str() {
        "nonzero" | "nonzerowinding" => Some(FillRule::NonZero),
        "evenodd" => Some(FillRule::EvenOdd),
        _ => None,
    }
}

/// The one value every item of `it` shares, if any.
fn same<T: PartialEq>(mut it: impl Iterator<Item = T>) -> Option<T> {
    let first = it.next()?;
    it.all(|v| v == first).then_some(first)
}

/// The paths and compound paths in `n`'s subtree that have a fill rule of their own with it (not a
/// compound path's members, which fill with its rule).
fn ruled<'a>(n: &'a Node, out: &mut Vec<(&'a Node, FillRule)>) {
    match &n.kind {
        NodeKind::Path { rule, guide: false, .. } | NodeKind::Compound { rule, .. } => out.push((n, *rule)),
        _ => n.children().into_iter().flatten().for_each(|c| ruled(c, out)),
    }
}

/// A directly selected compound member fills with its compound's rule. Its other attributes
/// and path direction still belong to the member itself.
fn fill_rule_owner(d: &Document, id: NodeId) -> Option<&Node> {
    let n = d.node(id)?;
    match d.parent_of(id).and_then(|parent| d.node(parent)) {
        Some(parent) if matches!(parent.kind, NodeKind::Compound { .. }) => Some(parent),
        _ => Some(n),
    }
}

/// The Attributes panel's values of `info.ids` beyond overprinting.
pub(super) fn fill_info(d: &Document, info: &mut AttributesInfo) {
    let nodes: Vec<&Node> = info.ids.iter().filter_map(|id| d.node(*id)).collect();
    let attrs = || nodes.iter().map(|n| n.extras().attrs.as_deref().cloned().unwrap_or_default());
    info.show_center = same(nodes.iter().map(|n| n.shows_center()));
    info.image_map = same(attrs().map(|a| a.image_map));
    info.url = same(attrs().map(|a| a.url));
    info.note = same(attrs().map(|a| a.note));
    let mut all = vec![];
    nodes.iter().filter_map(|n| fill_rule_owner(d, n.id)).for_each(|n| ruled(n, &mut all));
    info.fill_rule = same(all.into_iter().map(|(_, r)| r));
    let paths = paths_in(d, &info.ids);
    let subpaths = paths.iter().filter_map(|id| d.node(*id)?.path_data()).flat_map(|p| &p.subpaths);
    info.reversed = same(subpaths.map(|sp| sp.signed_area() < 0.0));
}

/// The attribute edits `p` asks for, applied to `a`.
#[derive(Default)]
struct Edits {
    show_center: Option<bool>,
    image_map: Option<ImageMap>,
    url: Option<String>,
    note: Option<String>,
}

impl Edits {
    fn parse(p: &Value) -> Result<Self> {
        const C: &str = "attributes.set";
        let text = |k: &str| -> Result<Option<String>> {
            p.get(k).map(|v| v.as_str().map(|s| s.trim().to_string()).ok_or_else(|| bad(C, format!("`{k}` must be a string")))).transpose()
        };
        Ok(Self {
            show_center: p.get("showCenter").map(|v| v.as_bool().ok_or_else(|| bad(C, "`showCenter` must be true or false"))).transpose()?,
            image_map: text("imageMap")?
                .map(|s| ImageMap::parse(&s).ok_or_else(|| bad(C, "`imageMap` must be none, rectangle or polygon")))
                .transpose()?,
            url: text("url")?,
            note: text("note")?,
        })
    }

    fn is_empty(&self) -> bool {
        self.show_center.is_none() && self.image_map.is_none() && self.url.is_none() && self.note.is_none()
    }

    /// `n`'s attributes with the edits applied (Show Center kept only where it isn't the default).
    fn apply(&self, n: &Node) -> ObjectAttributes {
        let mut a = n.extras().attrs.as_deref().cloned().unwrap_or_default();
        if let Some(v) = self.show_center {
            a.show_center = (v != n.shows_center_by_default()).then_some(v);
        }
        if let Some(v) = self.image_map {
            a.image_map = v;
        }
        if let Some(v) = &self.url {
            a.url.clone_from(v);
        }
        if let Some(v) = &self.note {
            a.note.clone_from(v);
        }
        a
    }
}

/// The instance whose art holds the object selected with Direct Selection
/// ([`super::brushsym::selected_part`]) when `p` names no objects: its note, URL and image map are the ones the
/// Attributes panel shows and changes.
/// The `item` and `target` params are checked as with any other selection, though they aim nothing here.
pub(super) fn picked_instance(s: &Session, p: &Value, cmd: &str) -> Result<Option<NodeId>> {
    if super::named_ids(p)?.is_some() {
        return Ok(None);
    }
    let Some((instance, _)) = super::brushsym::selected_part(s)? else { return Ok(None) };
    super::appearance::item_target(s, p, cmd)?;
    Ok(Some(instance))
}

fn set(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "attributes.set";
    let part = picked_instance(s, p, C)?;
    // Overprint and Show Center belong to the picked object itself, which only its paint changes for.
    if part.is_some() && ["overprintFill", "overprintStroke", "showCenter"].iter().any(|k| p.get(*k).is_some()) {
        return Err(super::brushsym::part_only());
    }
    // `typePaths` needs named type objects, with an overprint value or without.
    if super::typepath::names_type_paths(p)? {
        super::typepath::named_targets(s, p)?;
    }
    let jobs = if part.is_some() { OverprintJobs::default() } else { overprint_jobs(s, p, C, ["overprintFill", "overprintStroke"])? };
    let edits = Edits::parse(p)?;
    if jobs.is_empty() && edits.is_empty() {
        return Err(bad(C, "give overprintFill, overprintStroke, showCenter, imageMap, url or note"));
    }
    let ids = match part {
        Some(instance) => vec![instance],
        None => targets(s, p)?,
    };
    let mut changed = BTreeSet::new();
    edit_counted(s, "Attributes", |d| {
        let kept = apply_overprint(d, &jobs, C, &mut changed)?;
        if !edits.is_empty() {
            for id in &ids {
                let Some(n) = d.node(*id) else { continue };
                let new = edits.apply(n);
                if new != n.extras().attrs.as_deref().cloned().unwrap_or_default()
                    && let Some(n) = d.node_mut(*id)
                {
                    n.edit_attrs(|a| *a = new);
                    changed.insert(*id);
                }
            }
        }
        Ok(changed.len() + usize::from(kept))
    })?;
    if let Some(url) = edits.url.filter(|u| !u.is_empty() && !ids.is_empty()) {
        s.recent_urls.retain(|u| *u != url);
        s.recent_urls.insert(0, url);
        s.recent_urls.truncate(RECENT_URLS);
    }
    Ok(json!({ "changed": changed.len() }))
}

fn set_fill_rule(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "path.setFillRule";
    let rule = str_param(p, "rule").and_then(parse_rule).ok_or_else(|| bad(C, "`rule` must be nonZero or evenOdd"))?;
    let ids = targets(s, p)?;
    let changed = edit_counted(s, "Fill Rule", |d| {
        let mut all = vec![];
        ids.iter().filter_map(|id| fill_rule_owner(d, *id)).for_each(|n| ruled(n, &mut all));
        let todo: BTreeSet<_> = all.into_iter().filter(|(_, r)| *r != rule).map(|(n, _)| n.id).collect();
        for id in &todo {
            if let Some(NodeKind::Path { rule: r, .. } | NodeKind::Compound { rule: r, .. }) = d.node_mut(*id).map(|n| &mut n.kind) {
                *r = rule;
            }
        }
        Ok(todo.len())
    })?;
    Ok(json!({ "changed": changed }))
}
