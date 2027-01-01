//! Type › Fit Text to Path and Break Path Text Apart: text that runs along another object's path at a
//! distance from it ([`vectorcraft_doc::fitted_text`]).
//!
//! `type.fitTextToPath` turns a text object into type on a path along a path or compound path, and
//! puts the two in a group with the path at the bottom. The path stays an object of its own with its
//! fill and stroke. Without a path argument, the command fits a selected text and path or loads
//! the preview tool. `type.pathTextDistance` sets how far the text runs from
//! its path, and `type.breakPathText` makes the text point type again and takes the group apart.
//!
//! After every edit, [`refresh`] puts the text of each path that changed back along it.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use craft_geom::Point;
use serde_json::{Value, json};
use vectorcraft_doc::fitted_text::{FittedPath, Refused, contour_after, contours, fitted, nearest_contour, offset_at};
use vectorcraft_doc::{Document, Node, NodeId, NodeKind, TextKind, TextObject, changed_nodes};
use vectorcraft_text::{FitAt, FontDb, fit_to_path};
use vectorcraft_tools::fit_text::{FitTextTool, ID as TOOL, path_refused, text_refused};

use super::typecmd::{edit_if_nodes_changed, refresh_bounds, with_overflow};
use super::typemenu::text_ids;
use super::{CommandSpec, EngineError, Result, Session, bad, checked_id, cmd, finite_numbers, given, given_objects, has_selection, targets};

/// The error of an edit of the anchors of a type path that follows another object's path.
pub(super) const EDIT_ITS_PATH: &str = "this type follows another object's path: edit that path, or use Type › Break Path Text Apart first";

const SELECT_TEXT: &str = "select one text object";
const SELECT_FITTED: &str = "select text placed with Fit Text to Path";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "type.fitTextToPath",
            "Fit Text to Path",
            ["Type"],
            None,
            "{id?|ids?: the one text object (default: the selection), path?: id of the path or compound path (omit all params to fit a selected text and path at distance 0 and start 0, or load the preview tool if there is no such pair), at?: [x, y] (the point the text is placed from: it gives the distance, the contour and where the text goes along it), distance?: points from the path to the text's baseline (above 0 on the side the letters rise to, below 0 on the other side; default: the distance of `at`, else 0), start?: 0-1 (fraction of the text path's length in text space: the start of left-aligned text, the middle of centered text, the end of right-aligned text; default: the point nearest `at`, else 0), contour?: index of the subpath (from 0, counting through the parts of a compound path; default: the one nearest `at`, else 0)} put the text along the path as type on a path, in a group with the path, which keeps its fill and stroke. The text keeps its font, its size as drawn, its paragraphs and its thread. Editing, moving or transforming the path moves the text with it, and the brackets keep their places along it → {id: the group, text, path, distance, overflow?} or {tool}",
            fit_enabled,
            fit
        ),
        cmd!(
            "type.pathTextDistance",
            "Path Text Distance",
            [],
            None,
            "{id?|ids?: text placed with Fit Text to Path or groups with it (default: the selection), distance: points from the path to the text's baseline (above 0 on the side the letters rise to, below 0 on the other side, 0 on the path)} move the text nearer to or farther from the path it follows; refused where the path leaves no room → {ids, distance}",
            has_fitted,
            distance
        ),
        cmd!(
            "type.breakPathText",
            "Break Path Text Apart",
            ["Type"],
            None,
            "{id?|ids?: text placed with Fit Text to Path or groups with it (default: the selection)} make the text point type on a straight line that starts where its first character was, and take the group apart when no other text in it follows the path. The path stays as it is → {ids, texts, paths}",
            has_fitted,
            break_apart
        ),
    ]
}

// ---------- predicates ----------

fn fit_enabled(s: &Session) -> std::result::Result<(), String> {
    has_selection(s)?;
    let st = s.active().ok_or("no document open")?;
    if selected_pair(s).is_some() || text_ids(&st.doc, &st.selection.objects).len() == 1 { Ok(()) } else { Err(SELECT_TEXT.into()) }
}

/// A directly selected text object and a path it can follow.
fn selected_pair(s: &Session) -> Option<(NodeId, NodeId)> {
    let st = s.active()?;
    let &[a, b] = st.selection.objects.as_slice() else { return None };
    let (a, b) = (st.doc.node(a)?, st.doc.node(b)?);
    let (text, path) = if matches!(a.kind, NodeKind::Text(_)) { (a, b) } else { (b, a) };
    (matches!(text.kind, NodeKind::Text(_)) && path_refused(&st.doc, path).is_none()).then_some((text.id, path.id))
}

fn has_fitted(s: &Session) -> std::result::Result<(), String> {
    has_selection(s)?;
    let st = s.active().ok_or("no document open")?;
    let any = text_ids(&st.doc, &st.selection.objects).into_iter().any(|id| source_of(&st.doc, id).is_some());
    if any { Ok(()) } else { Err(SELECT_FITTED.into()) }
}

/// Does `n` hold text that follows another object's path?
pub(super) fn follows(n: &Node) -> bool {
    fitted(n).is_some()
}

/// The object whose path text `id` follows: the one its record names, beside it in a group.
fn source_of(d: &Document, id: NodeId) -> Option<&Node> {
    let (_, record) = fitted(d.node(id)?)?;
    let group = d.node(d.parent_of(id)?)?;
    source_in(group, record.path).map(|n| &**n)
}

/// The child `path` of `group`, when text in the group can follow it.
fn source_in(group: &Node, path: NodeId) -> Option<&Arc<Node>> {
    let NodeKind::Group { children, .. } = &group.kind else { return None };
    children.iter().find(|n| n.id == path && is_path_source(n))
}

fn is_path_source(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. })
}

/// The texts that follow a path among the objects a command acts on.
fn fitted_targets(s: &Session, p: &Value, command: &str) -> Result<Vec<NodeId>> {
    let ids = match given_objects(s, p, command)? {
        Some(ids) => ids,
        None => targets(s, p)?,
    };
    let d = &s.doc()?.doc;
    let ids: Vec<NodeId> = text_ids(d, &ids).into_iter().filter(|id| source_of(d, *id).is_some()).collect();
    if ids.is_empty() {
        return Err(bad(command, SELECT_FITTED));
    }
    if let Some(id) = ids.iter().find(|id| !d.is_editable(**id)) {
        return Err(bad(command, format!("the text {id} is hidden or locked")));
    }
    Ok(ids)
}

/// The number `key` of `p`, checked.
fn number(p: &Value, key: &str, command: &str) -> Result<Option<f64>> {
    let Some(v) = given(p, key).filter(|v| !v.is_null()) else { return Ok(None) };
    v.as_f64()
        .filter(|n| n.is_finite() && n.abs() <= crate::coord_limit())
        .map(Some)
        .ok_or_else(|| bad(command, format!("`{key}` must be a number within the canvas, not {v}")))
}

fn why(refused: Refused) -> &'static str {
    match refused {
        Refused::NoRoom => "the path has no room for text at that distance",
        Refused::TooComplex => "the path has too many anchor points for text to follow it",
    }
}

// ---------- Fit Text to Path ----------

fn fit(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "type.fitTextToPath";
    let (path, ids) = if let Some(path) = p.get("path").filter(|v| !v.is_null()) {
        let path = checked_id(s, path, C)?;
        let ids = match given_objects(s, p, C)? {
            Some(ids) => ids,
            None => targets(s, p)?,
        };
        (path, ids)
    } else {
        if let Some(key) = ["id", "ids", "at", "start", "distance", "contour"].into_iter().find(|k| given(p, k).is_some()) {
            // `id` is `ids` of one, so both have one message.
            let key = if matches!(key, "id" | "ids") { "`id` or `ids`".to_string() } else { format!("`{key}`") };
            return Err(bad(C, format!("{key} needs `path`")));
        }
        if let Some((text, path)) = selected_pair(s) {
            (path, vec![text])
        } else {
            fit_enabled(s).map_err(|e| bad(C, e))?;
            // Choosing the tool again keeps the tool to return to.
            let prev = Some(s.tool_id()).filter(|t| *t != TOOL);
            let view = s.last_view;
            s.select_tool(TOOL, view)?;
            if let Some(prev) = prev {
                s.set_tool_option(FitTextTool::PREVIOUS, &json!(prev));
            }
            return Ok(json!({ "tool": TOOL }));
        }
    };
    let at = match given(p, "at").filter(|v| !v.is_null()) {
        None => None,
        Some(v) => Some(finite_numbers::<2>(v).map(|[x, y]| Point::new(x, y)).ok_or_else(|| bad(C, "`at` must be a point: [x, y]"))?),
    };
    let distance = number(p, "distance", C)?;
    let start = number(p, "start", C)?;
    if start.is_some_and(|f| !(0.0..=1.0).contains(&f)) {
        return Err(bad(C, "`start` must be from 0 to 1"));
    }
    let d = &s.doc()?.doc;
    let source = d.node(compound_around(d, path)).ok_or(EngineError::NoNode(path))?;
    if let Some(why) = path_refused(d, source) {
        return Err(bad(C, why));
    }
    let texts = text_ids(d, &ids);
    let &[id] = texts.as_slice() else { return Err(bad(C, SELECT_TEXT)) };
    let node = d.node(id).ok_or(EngineError::NoNode(id))?;
    let NodeKind::Text(t) = &node.kind else { return Err(bad(C, SELECT_TEXT)) };
    if let Some(why) = text_refused(d, node) {
        return Err(bad(C, why));
    }
    let all = contours(source);
    let contour = match given(p, "contour").filter(|v| !v.is_null()) {
        Some(v) => v
            .as_u64()
            .and_then(|i| usize::try_from(i).ok())
            .filter(|i| *i < all.len())
            .ok_or_else(|| bad(C, format!("`contour` must be from 0 to {}", all.len().saturating_sub(1))))?,
        None => at.and_then(|p| nearest_contour(&all, p)).unwrap_or(0),
    };
    let side = if t.xf.determinant() < 0.0 { -1.0 } else { 1.0 };
    let away = at.zip(all.get(contour)).and_then(|(p, c)| offset_at(c, p)).map(|o| o.left * side);
    let distance = distance.or(away).unwrap_or(0.0);
    let from = match (start, at) {
        (Some(f), _) => FitAt::Fraction(f),
        (None, Some(p)) => FitAt::Point(p),
        (None, None) => FitAt::Fraction(0.0),
    };
    let mut placed = fit_to_path(FontDb::global(), t, source, contour, distance, from).map_err(|r| bad(C, why(r)))?;
    refresh_bounds(&mut placed);
    let source = source.id;
    let group = place(s, id, source, placed)?;
    Ok(with_overflow(s, &[id], json!({ "id": group.0, "text": id.0, "path": source.0, "distance": distance })))
}

/// The compound path around `id` with all of its parts, or `id` itself.
fn compound_around(d: &Document, id: NodeId) -> NodeId {
    let compound = |a: &NodeId| d.node(*a).is_some_and(|n| matches!(n.kind, NodeKind::Compound { .. }));
    d.ancestry(id).unwrap_or_default().into_iter().find(compound).unwrap_or(id)
}

/// Puts `text`, set along `source`, in the document as object `id`, in a group with `source`: the
/// group it is in with `source` already, the group of other text that follows `source`, or a new one
/// in the place of `source`. Selects and returns the group.
fn place(s: &mut Session, id: NodeId, source: NodeId, text: TextObject) -> Result<NodeId> {
    const LABEL: &str = "Fit Text to Path";
    let d = &s.doc()?.doc;
    let home = d.parent_of(source).filter(|g| {
        let children = d.node(*g).filter(|n| matches!(n.kind, NodeKind::Group { .. })).and_then(Node::children);
        children.is_some_and(|c| c.iter().any(|n| fitted(n).is_some_and(|(_, record)| record.path == source)))
    });
    let left = d.parent_of(id);
    if let Some(group) = home.filter(|_| left == home) {
        edit_if_nodes_changed(s, LABEL, &[id], |d| {
            set_text(d, id, text)?;
            Ok(((), false))
        })?;
        if s.doc()?.selection.objects != [group] {
            s.select(|_, sel| sel.set([group]))?;
        }
        return Ok(group);
    }
    // The group of the path the text followed before, which has only that path left in it.
    let emptied = left.filter(|g| source_of(d, id).is_some() && d.children(Some(*g)).is_some_and(|c| c.len() == 2));
    let into = match home {
        Some(group) => Some((group, super::layer::NodeMove::plan(d, id, home, usize::MAX, "type.fitTextToPath")?)),
        None => None,
    };
    s.edit(LABEL, |d, sel| {
        set_text(d, id, text)?;
        let group = match into {
            Some((group, moved)) => {
                moved.apply(d, sel)?;
                group
            }
            None => {
                let group = d.alloc_id();
                d.wrap(&[id, source], |mut children| {
                    // The path at the bottom.
                    children.reverse();
                    Node::new(group, NodeKind::Group { children, clip: false })
                })?
            }
        };
        if let Some(old) = emptied.filter(|g| *g != group) {
            ungroup(d, old)?;
        }
        sel.set([group]);
        Ok(group)
    })
}

fn set_text(d: &mut Document, id: NodeId, text: TextObject) -> Result<()> {
    d.node_mut(id).ok_or(EngineError::NoNode(id))?.kind = NodeKind::Text(Box::new(text));
    Ok(())
}

/// Puts the members of `group` in its place. A group with an appearance, an opacity or anything else
/// of its own stays. Fails when that leaves a Template Repeater around the group without a source to place.
fn ungroup(d: &mut Document, group: NodeId) -> Result<()> {
    let Some(n) = d.node(group) else { return Ok(()) };
    let NodeKind::Group { children, clip: false } = &n.kind else { return Ok(()) };
    let bare =
        Node { name: n.name.clone(), bbox_angle: n.bbox_angle, ..Node::new(n.id, NodeKind::Group { children: children.clone(), clip: false }) };
    if *n != bare {
        return Ok(());
    }
    let members = children.iter().map(|c| (**c).clone()).collect();
    d.keep_template_sources(&[group], |d| d.insert_beside(vec![(group, members)], true))?;
    Ok(())
}

// ---------- Path Text Distance ----------

fn distance(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "type.pathTextDistance";
    let distance = number(p, "distance", C)?.ok_or_else(|| bad(C, "missing number `distance`"))?;
    let ids = fitted_targets(s, p, C)?;
    let d = &s.doc()?.doc;
    let mut moved = Vec::with_capacity(ids.len());
    for id in &ids {
        let (Some(source), Some((t, record))) = (source_of(d, *id), d.node(*id).and_then(fitted)) else { continue };
        if record.distance == distance {
            // Text without room runs on the path and keeps its distance.
            record.type_path(source, t.xf).map_err(|r| bad(C, why(r)))?;
            continue;
        }
        let mut t = t.clone();
        t.set_fitted_distance(source, distance).map_err(|r| bad(C, why(r)))?;
        refresh_bounds(&mut t);
        moved.push((*id, t));
    }
    if !moved.is_empty() {
        s.edit("Path Text Distance", |d, _| moved.into_iter().try_for_each(|(id, t)| set_text(d, id, t)))?;
    }
    Ok(json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "distance": distance }))
}

// ---------- Break Path Text Apart ----------

fn break_apart(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "type.breakPathText";
    let ids = fitted_targets(s, p, C)?;
    let d = &s.doc()?.doc;
    let (mut texts, mut paths, mut groups) = (Vec::with_capacity(ids.len()), vec![], vec![]);
    let (mut seen_paths, mut seen_groups) = (HashSet::new(), HashSet::new());
    for id in &ids {
        let (Some(source), Some(group), Some((t, _))) = (source_of(d, *id), d.parent_of(*id), d.node(*id).and_then(fitted)) else { continue };
        if let Some(why) = d.node(*id).and_then(|n| text_refused(d, n)) {
            return Err(bad(C, why));
        }
        let text = super::addons::released_text(t).ok_or_else(|| bad(C, format!("object {id} can't be set as point type")))?;
        texts.push((*id, text));
        if seen_paths.insert(source.id) {
            paths.push(source.id);
        }
        if seen_groups.insert(group) {
            groups.push(group);
        }
    }
    s.edit("Break Path Text Apart", |d, sel| {
        for (id, text) in texts {
            set_text(d, id, text)?;
        }
        for group in groups {
            let followed = d.children(Some(group)).is_some_and(|c| c.iter().any(|n| follows(n)));
            if !followed {
                ungroup(d, group)?;
            }
        }
        sel.set(d.paint_order(paths.iter().chain(&ids).copied()));
        Ok(())
    })?;
    let nums = |v: &[NodeId]| v.iter().map(|i| i.0).collect::<Vec<_>>();
    let all: Vec<NodeId> = paths.iter().chain(&ids).copied().collect();
    Ok(json!({ "ids": nums(&all), "texts": nums(&ids), "paths": nums(&paths) }))
}

// ---------- refresh ----------

/// After an edit: puts each text whose path changed, or that changed itself, back along its path
/// ([`TextObject::follow_fitted_path`]). Text whose path is no longer beside it in a group, or no
/// longer has the subpath it runs along, stays where it is as ordinary type on a path.
pub(super) fn refresh(before: &Document, doc: &mut Document) {
    let mut changed = vec![];
    changed_texts(&before.layers, &doc.layers, &mut changed);
    for (id, source) in changed {
        let Some(NodeKind::Text(t)) = doc.node(id).map(|n| &n.kind) else { continue };
        let mut t = t.clone();
        let followed = source.zip(t.fitted.as_deref().copied()).and_then(|(source, record)| {
            // A record that is not the one of `before` names a contour of the edited path already: a new
            // fit, or one that an earlier refresh of the same edit renumbered.
            let same_fit = before.node(id).and_then(fitted).is_some_and(|(_, old)| old.path == record.path && old.contour == record.contour);
            let contour = match before.node(source.id).filter(|_| same_fit) {
                Some(was) if !std::ptr::eq(was, &*source) => contour_after(record.contour, was, &source)?,
                _ => record.contour,
            };
            Some((source, FittedPath { contour, ..record }, contour != record.contour))
        });
        match followed {
            None => t.fitted = None,
            Some((source, record, renumbered)) => {
                t.fitted = Some(Box::new(record));
                if t.follow_fitted_path(&source) {
                    refresh_bounds(&mut t);
                } else if !renumbered {
                    continue;
                }
            }
        }
        if let Some(n) = doc.node_mut(id) {
            n.kind = NodeKind::Text(t);
        }
    }
}

/// The texts among the changed parts of `after` that name a path to follow, each with that path when
/// it is beside the text in a group. A text is left out when neither it nor its path changed.
fn changed_texts(before: &[Arc<Node>], after: &[Arc<Node>], out: &mut Vec<(NodeId, Option<Arc<Node>>)>) {
    for (_, a, b) in changed_nodes(before, after) {
        let Some(children) = a.children() else { continue };
        let old = b.and_then(|b| b.children()).map_or(&[][..], Vec::as_slice);
        let mut indexed = None;
        let group = matches!(a.kind, NodeKind::Group { .. });
        for c in children {
            let NodeKind::Text(t) = &c.kind else { continue };
            let Some(record) = t.fitted.as_deref() else { continue };
            let (old_by_id, sources) = indexed.get_or_insert_with(|| {
                let old_by_id: HashMap<_, _> = old.iter().map(|n| (n.id, n)).collect();
                let sources: HashMap<_, _> = children.iter().filter(|n| is_path_source(n)).map(|n| (n.id, n)).collect();
                (old_by_id, sources)
            });
            let same = |n: &Arc<Node>| old_by_id.get(&n.id).is_some_and(|o| Arc::ptr_eq(o, n));
            match sources.get(&record.path).copied().filter(|_| group && matches!(t.kind, TextKind::OnPath { .. })) {
                None => out.push((c.id, None)),
                Some(source) if !(same(c) && same(source)) => out.push((c.id, Some(Arc::clone(source)))),
                Some(_) => {}
            }
        }
        changed_texts(old, children, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_followers_of_changed_or_removed_paths_are_refreshed_after_reordering() {
        let path = |id| Arc::new(Node::path(NodeId(id), Default::default(), Default::default()));
        let follower = |id, path: &Node| {
            let mut text = TextObject::point(Point::ZERO, "Along", Default::default());
            text.kind = TextKind::OnPath { path: Default::default(), start: 0.0, end: None };
            text.fitted = Some(Box::new(FittedPath { path: path.id, contour: 0, distance: 0.0, reversed: false }));
            Arc::new(Node::new(NodeId(id), NodeKind::Text(Box::new(text))))
        };
        let (unchanged, replaced, removed) = (path(1), path(2), path(3));
        let (first, second, third) = (follower(4, &unchanged), follower(5, &replaced), follower(6, &removed));
        let group = |children| Arc::new(Node::group(NodeId(7), children));
        let before = group(vec![Arc::clone(&unchanged), replaced, removed, first.clone(), second.clone(), third.clone()]);
        let changed = path(2);
        let after = group(vec![third, changed.clone(), second, first, unchanged]);
        let mut out = vec![];
        changed_texts(&[before], &[after], &mut out);
        assert_eq!(out, [(NodeId(6), None), (NodeId(5), Some(changed))]);
    }
}
