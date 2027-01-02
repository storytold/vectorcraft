//! Overprinting (Attributes panel → Overprint Fill / Overprint Stroke, Edit → Edit Colors →
//! Overprint Black): each fill and stroke, and each character's fill and stroke, can overprint
//! ([`vectorcraft_doc::FillLayer::overprint`]). Overprint Preview and Separations Preview show it.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use craft_geom::FillRule;
use serde_json::{Value, json};
use vectorcraft_doc::overprint::OverprintBlack;
use vectorcraft_doc::{Document, ImageMap, Node, NodeId, NodeKind};

use super::appearance::{ItemTarget, item_target};
use super::edit::selected_roots;
use super::graph::RowWrites;
use super::{CommandSpec, Result, Session, bad, cmd, has_doc, ids_param, number_in, switch_or, targets};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "object.setOverprint",
            "Overprint",
            [],
            None,
            "{fill?: bool, stroke?: bool, item?: appearance item index|null, aligned?: bool (as appearance.setItem), ids?|id?, typePaths?: bool (requires ids or id: the fills and strokes of the type paths of that area type or type on a path, not its characters'; type that is hidden or locked is an error; item is then a row of the type path), target?: \"object\"|\"contents\"} make fills and/or strokes overprint (Overprint Preview, Separations Preview) or knock out: item's, else every fill or stroke of the painted objects (groups: their contents; type: its characters too; a grayscale or 1-bit image colorized by paint.setFill: without item, the fill flags set whether its color overprints). Without item and ids, the Appearance panel's active item stands in when it is of that kind. With only type paths selected and no ids or id, the type paths' own fills and strokes change, not the characters'; item is then a row of the type path. A whole Live Paint group (also its contents with `item`) takes the fill flags on its faces and the stroke flags on its edges, and its hidden source paths keep theirs. A graph keeps the overprint of a series' marks, its axis lines and its labels when it is drawn again → {changed: objects}",
            has_doc,
            set_overprint
        ),
        cmd!(
            query "attributes.info",
            "Attributes",
            [],
            None,
            "{ids?|id?, typePaths?: bool (as object.setOverprint, for the overprint values), item?, aligned?: bool, target?: \"object\"|\"contents\"} → {ids, overprintFill, overprintStroke, showCenter, imageMap: \"none\"|\"rectangle\"|\"polygon\", url, note, fillRule: \"nonZero\"|\"evenOdd\" (of the paths and compound paths in them), reversed (their subpaths run counter-clockwise on screen: Reverse Path Direction On), recentUrls: [newest first, at most 30], symbolPart: bool} the Attributes panel's values for `ids` or the selection, overprint aimed as object.setOverprint aims; a value is null where they differ (or nothing has a fill, stroke or path). While an object of a dynamic symbol instance's art is selected, without ids or id, symbolPart is true, ids is the instance, imageMap, url and note are the instance's (attributes.set changes them), overprintFill and overprintStroke are the selected object's own (attributes.set refuses them), and showCenter, fillRule and reversed are null",
            has_doc,
            |s, p| Ok(attributes(s, p)?.to_json())
        ),
    ]
}

/// The Attributes panel's values ([`Session::attributes_info`], `attributes.info`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AttributesInfo {
    /// The targets (the selection by default).
    pub ids: Vec<NodeId>,
    /// Overprint Fill; `None` where the targets differ or have no fill.
    pub overprint_fill: Option<bool>,
    /// Overprint Stroke; `None` where the targets differ or have no stroke.
    pub overprint_stroke: Option<bool>,
    /// Whether the targets' Overprint Fill values differ; `false` when they have no fill.
    pub overprint_fill_differs: bool,
    /// Whether the targets' Overprint Stroke values differ; `false` when they have no stroke.
    pub overprint_stroke_differs: bool,
    /// The rest of the panel ([`super::attributes`]); `None` where the targets differ.
    pub show_center: Option<bool>,
    pub image_map: Option<ImageMap>,
    pub url: Option<String>,
    pub note: Option<String>,
    /// Fill rule of the paths and compound paths in the targets.
    pub fill_rule: Option<FillRule>,
    /// Whether their subpaths run counter-clockwise on screen (Reverse Path Direction On).
    pub reversed: Option<bool>,
    /// [`Session::recent_urls`].
    pub recent_urls: Vec<String>,
    /// An object of a dynamic symbol instance's art is selected ([`super::brushsym::selected_part`]): the targets
    /// are its instance, whose image map, URL and note these are. The overprint values are the selected object's
    /// own, and Show Center, the fill rule and the path direction are `None`.
    pub symbol_part: bool,
}

impl AttributesInfo {
    /// Sets the Overprint Fill (`fill`) or Overprint Stroke values from the targets' `flags`.
    fn set_overprint(&mut self, fill: bool, flags: impl IntoIterator<Item = bool>) {
        let mut flags = flags.into_iter();
        let first = flags.next();
        let differs = first.is_some_and(|first| flags.any(|on| on != first));
        let same = first.filter(|_| !differs);
        if fill {
            (self.overprint_fill, self.overprint_fill_differs) = (same, differs);
        } else {
            (self.overprint_stroke, self.overprint_stroke_differs) = (same, differs);
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "ids": self.ids.iter().map(|id| id.0).collect::<Vec<_>>(),
            "overprintFill": self.overprint_fill,
            "overprintStroke": self.overprint_stroke,
            "showCenter": self.show_center,
            "imageMap": self.image_map,
            "url": self.url,
            "note": self.note,
            "fillRule": self.fill_rule.map(super::attributes::rule_name),
            "reversed": self.reversed,
            "recentUrls": self.recent_urls,
            "symbolPart": self.symbol_part,
        })
    }
}

impl Session {
    /// The Attributes panel's values for the selection.
    pub fn attributes_info(&self) -> AttributesInfo {
        attributes(self, &Value::Null).unwrap_or_default()
    }
}

/// The overprint flags of `n` a fill (`fill`) or stroke edit aimed at item `index` covers: that
/// item's, or (`None`) every fill's or stroke's and, on type, its characters'.
fn flags(n: &Node, fill: bool, index: Option<usize>) -> Vec<bool> {
    let mut v: Vec<bool> = n
        .appearance
        .items
        .iter()
        .enumerate()
        .filter(|(i, it)| index.map_or(it.is_fill() == fill, |x| x == *i))
        .map(|(_, it)| it.overprint())
        .collect();
    if let (None, NodeKind::Text(t)) = (index, &n.kind) {
        v.extend(t.runs.iter().map(|r| if fill { r.style.overprint_fill } else { r.style.overprint_stroke }));
    }
    if fill && index.is_none() && colorized(n) {
        v.push(n.extras().colorize_overprint);
    }
    v
}

/// Is `n` an image colorized with a color, whose fill overprint is its color's
/// ([`vectorcraft_doc::NodeExtras::colorize_overprint`])?
fn colorized(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Image(_)) && n.extras().colorize.as_deref().is_some_and(|p| !p.is_none())
}

/// [`flags`], to change.
fn flags_mut(n: &mut Node, fill: bool, index: Option<usize>) -> Vec<&mut bool> {
    let mut v: Vec<&mut bool> = n
        .appearance
        .items
        .iter_mut()
        .enumerate()
        .filter(|(i, it)| index.map_or(it.is_fill() == fill, |x| x == *i))
        .map(|(_, it)| it.overprint_mut())
        .collect();
    if let (None, NodeKind::Text(t)) = (index, &mut n.kind) {
        v.extend(t.runs.iter_mut().map(|r| if fill { &mut r.style.overprint_fill } else { &mut r.style.overprint_stroke }));
    }
    v
}

/// The fill and stroke overprint params given under `keys` (fill's, stroke's): (fill?, on).
fn kinds(p: &Value, cmd: &str, keys: [&str; 2]) -> Result<Vec<(bool, bool)>> {
    [(true, keys[0]), (false, keys[1])]
        .into_iter()
        .filter_map(|(fill, key)| {
            p.get(key).map(|v| v.as_bool().map(|on| (fill, on)).ok_or_else(|| bad(cmd, format!("`{key}` must be true or false"))))
        })
        .collect()
}

/// Each kind's objects and resolved item targets. With `edit`, the art of graph designs drawn in graph series
/// is left out, and an explicit item that the art left out has no row of that kind for is an error, as when the edit
/// resolves it on the other objects. Without it, the art is read with the other objects.
type OverprintTargets = (bool, Vec<(NodeId, ItemTarget)>);

fn aims(s: &Session, p: &Value, cmd: &str, kinds: impl IntoIterator<Item = bool>, edit: bool) -> Result<Vec<OverprintTargets>> {
    let item = item_target(s, p, cmd)?;
    kinds
        .into_iter()
        .map(|fill| {
            let it = item.of_kind(s, fill);
            let ids = it.targets_for(s, p, fill)?;
            let rows = it.per_target(s, &ids);
            let kept = if edit {
                Some(super::appearance::drop_design_art_rows(s, ids.clone(), it, fill, cmd)?.into_iter().collect::<BTreeSet<_>>())
            } else {
                None
            };
            let targets = ids
                .into_iter()
                .zip(rows)
                .filter(|(id, _)| kept.as_ref().is_none_or(|kept| kept.contains(id)))
                .filter_map(|(id, row)| Some((id, row?)))
                .collect();
            Ok((fill, targets))
        })
        .collect()
}

/// Run `f` on a copy of the document and commit it as one undo step (`label`) only when `f`
/// reports changes; returns their count.
pub(super) fn edit_counted(s: &mut Session, label: &str, f: impl FnOnce(&mut Document) -> Result<usize>) -> Result<usize> {
    let mut d = (*s.doc()?.doc).clone();
    let n = f(&mut d)?;
    if n > 0 {
        s.edit(label, |doc, _| {
            *doc = d;
            Ok(())
        })?;
    }
    Ok(n)
}

/// One overprint edit with its desired flag.
type OverprintJob = (OverprintTargets, bool);

/// The rows of one kind on type paths, by the type: the one at the index, or (`None`) every row of the kind.
type TypePathRows = HashMap<NodeId, Option<usize>>;

/// The overprint edits a command asks for, each kind with its desired flag.
#[derive(Default)]
pub(super) struct OverprintJobs {
    /// Edits of objects' rows and characters.
    objects: Vec<OverprintJob>,
    /// Edits of the rows (fill?, on, rows) of type paths.
    type_paths: Vec<(bool, bool, TypePathRows)>,
}

impl OverprintJobs {
    pub(super) fn is_empty(&self) -> bool {
        self.objects.is_empty() && self.type_paths.is_empty()
    }
}

/// The overprint edits `p` asks for under `keys` (the fill's and the stroke's), aimed as
/// `object.setOverprint` aims, leaving out the art of graph designs drawn in graph series. They go to
/// the rows of the type paths when only type paths are selected or `p` has `typePaths: true`.
pub(super) fn overprint_jobs(s: &mut Session, p: &Value, cmd: &str, keys: [&str; 2]) -> Result<OverprintJobs> {
    let kinds = kinds(p, cmd, keys)?;
    if !kinds.is_empty() {
        // A null `ids` or `id` is an error here too.
        super::named_ids(p)?;
        let ids = match super::typepath::recorded_targets(s, p, cmd)? {
            Some(ids) => ids,
            None => super::typepath::targets(s, p)?,
        };
        if !ids.is_empty() {
            let type_paths = type_path_jobs(s, p, cmd, &ids, &kinds)?;
            return Ok(OverprintJobs { type_paths, ..Default::default() });
        }
    }
    let objects = aims(s, p, cmd, kinds.iter().map(|k| k.0), true)?.into_iter().zip(kinds.iter().map(|k| k.1)).collect();
    Ok(OverprintJobs { objects, ..Default::default() })
}

/// The edits of `kinds` (fill?, on) on the type paths of the type `ids`: the `item` row or, without it, the active
/// row where it is of the kind on every type path, else every row of the kind. With `aligned`, `item` is a row of the
/// first type path, each other one's equal row changes ([`super::typepath::row_items`]), and a type path without a
/// matching row stays as it is. The step keeps the type paths and the row, so that it replays on selected type.
fn type_path_jobs(s: &mut Session, p: &Value, cmd: &str, ids: &[NodeId], kinds: &[(bool, bool)]) -> Result<Vec<(bool, bool, TypePathRows)>> {
    super::appearance::targets_contents(p)?;
    let editable = without_design_art(&s.doc()?.doc, ids);
    let first = editable.first().copied();
    // A saved step that sets both kinds names the active row, which is of one of them; it sets every row of the other.
    let saved_kind = p.get(ROW_IS_FILL).and_then(Value::as_bool).filter(|_| s.replaying() && kinds.len() > 1);
    let mut jobs = vec![];
    for (fill, on) in kinds {
        let every = saved_kind.is_some_and(|kind| kind != *fill).then(|| {
            let mut every = p.clone();
            every["item"] = Value::Null;
            every
        });
        jobs.push((*fill, *on, editable_rows(s, every.as_ref().unwrap_or(p), ids, &editable, *fill, cmd)?));
    }
    let row = first.and_then(|id| jobs.iter().find_map(|(fill, _, rows)| Some((*fill, rows.get(&id).copied().flatten()?))));
    super::typepath::note_frame_edit(s, p, row.map(|(_, index)| index), None);
    if let Some((fill, _)) = row.filter(|_| kinds.len() > 1) {
        s.note_journal(ROW_IS_FILL, Value::Bool(fill));
    }
    Ok(jobs)
}

/// The type of `ids` that is not art of a graph design drawn in a graph.
fn without_design_art(d: &Document, ids: &[NodeId]) -> Vec<NodeId> {
    ids.iter().copied().filter(|id| !d.is_graph_design_art(*id)).collect()
}

/// The fill (`fill`) or stroke rows that `p` names on the type paths of `editable`, some of `ids`. An aligned `item` is a
/// row of the first of `ids`.
fn editable_rows(s: &Session, p: &Value, ids: &[NodeId], editable: &[NodeId], fill: bool, cmd: &str) -> Result<TypePathRows> {
    let aligned = switch_or(p, "aligned", false, cmd)? && p.get("item").is_some() && p.get("recordedLiteralTypePathRow").is_none();
    let mut rows = super::typepath::row_items(s, p, if aligned { ids } else { editable }, fill, cmd)?;
    let kept: HashSet<NodeId> = editable.iter().copied().collect();
    rows.retain(|id, _| kept.contains(id));
    Ok(rows)
}

/// The key a saved step that sets the fill's and the stroke's overprint keeps the kind of its `item` row under.
pub(super) const ROW_IS_FILL: &str = "recordedTypePathRowIsFill";

/// Apply `jobs` to the rows of type paths in `d`, adding the type changed to `changed`.
fn apply_to_type_paths(d: &mut Document, jobs: &[(bool, bool, TypePathRows)], changed: &mut BTreeSet<NodeId>) {
    for (fill, on, rows) in jobs {
        for (id, index) in rows {
            let Some(NodeKind::Text(t)) = d.node_mut(*id).map(|n| &mut n.kind) else { continue };
            let items = t.type_path_paint.as_deref_mut().into_iter().flat_map(|ap| ap.items.iter_mut().enumerate());
            for (_, item) in items.filter(|(i, item)| index.map_or(item.is_fill() == *fill, |x| x == *i)) {
                if item.overprint() != *on {
                    *item.overprint_mut() = *on;
                    changed.insert(*id);
                }
            }
        }
    }
}

/// Apply `jobs` to `d`, adding the objects changed to `changed`, and store the overprint they wrote on the graphs whose
/// series marks, lines and labels are among the targets, so that it is there when a graph is drawn again. Returns whether
/// what a graph keeps changed, which it also does when a mark already showed the overprint and its graph kept another.
pub(super) fn apply_overprint(d: &mut Document, jobs: &OverprintJobs, cmd: &str, changed: &mut BTreeSet<NodeId>) -> Result<bool> {
    apply_to_type_paths(d, &jobs.type_paths, changed);
    let mut kept = false;
    for ((fill, targets), on) in &jobs.objects {
        // The objects whose topmost visible row of the kind the job wrote, with the index of that row. A row without paint
        // is left out: every path a graph draws has a fill and a stroke row, and one that draws nothing does not say how
        // the rest of its series overprints.
        let mut written = Vec::new();
        // The type whose characters the job wrote.
        let mut characters = Vec::new();
        for (id, item) in targets {
            let Some(n) = d.node_mut(*id) else { continue };
            let index = item.resolve(&n.appearance, *fill, cmd)?;
            let items = &n.appearance.items;
            let top = items.iter().rposition(|it| it.is_fill() == *fill && it.visible());
            let top = top.filter(|top| items.get(*top).is_some_and(|it| !it.paint().is_none()));
            written.extend(top.filter(|top| index.is_none_or(|i| i == *top)).map(|top| (*id, top)));
            if index.is_none() && matches!(n.kind, NodeKind::Text(_)) {
                characters.push(*id);
            }
            for f in flags_mut(n, *fill, index) {
                if *f != *on {
                    *f = *on;
                    changed.insert(*id);
                }
            }
            if *fill && index.is_none() && colorized(n) && n.extras().colorize_overprint != *on {
                n.extras_mut().colorize_overprint = *on;
                changed.insert(*id);
            }
        }
        kept |= keep_on_graphs(d, *fill, *on, &written, &characters);
    }
    Ok(kept)
}

/// Store on their graphs the fill's (`fill`) or stroke's overprint that an edit wrote: on the series marks, graph lines
/// and graph labels of `written` (each with its topmost visible row of that kind), as that row shows it, and `on` on the
/// graph labels among `characters`, whose characters took it. The rest of each row stays as the graph keeps it, also
/// where a mark, line or label shows another one until the graph is drawn again. The frontmost mark of a series and the
/// frontmost line of a kind set what the graph keeps. Returns whether what a graph keeps changed.
fn keep_on_graphs(d: &mut Document, fill: bool, on: bool, written: &[(NodeId, usize)], characters: &[NodeId]) -> bool {
    let ids: Vec<NodeId> = written.iter().map(|(id, _)| *id).collect();
    let marks: Vec<(NodeId, bool)> = super::appearance::series_children_in_paint_order(d, &ids).into_iter().map(|id| (id, fill)).collect();
    let series = super::graph::capture_series_overprint(d, &marks);
    let overprint = RowWrites { overprint: true, ..RowWrites::NONE };
    let (on_fill, on_stroke) = if fill { (overprint, RowWrites::NONE) } else { (RowWrites::NONE, overprint) };
    let lines = super::graph::capture_line_row_writes(d, written, on_fill, on_stroke);
    let labels: Vec<(NodeId, bool)> = ids.into_iter().map(|id| (id, fill)).collect();
    let rows = super::graph::capture_label_overprint(d, &labels);
    let text = !characters.is_empty()
        && super::graph::capture_label_styles(d, characters, &|st| {
            *(if fill { &mut st.overprint_fill } else { &mut st.overprint_stroke }) = on;
        });
    series || lines || rows || text
}

/// Run `run` on `d` over `roots`, an edit that sets the overprint of fills and strokes by their paint (it returns how many
/// objects it changed), then store on their graphs the overprint it changed on the series marks, graph lines and graph
/// labels among `roots` and inside them. Only a fill or stroke that shows the paint its graph keeps counts: one that still
/// shows an older paint would give its overprint to a paint the edit did not look at.
pub(super) fn keeping_graph_overprint(d: &mut Document, roots: &[NodeId], run: impl FnOnce(&mut Document) -> usize) -> usize {
    let marks = super::graph::series_marks_in(d, roots);
    let labels = super::graph::labels_in(d, roots);
    let before = (!marks.is_empty() || !labels.is_empty()).then(|| d.clone());
    let n = run(d);
    if let Some(before) = before.filter(|_| n > 0) {
        let marks = super::appearance::series_children_in_paint_order(d, &marks);
        let rows = super::graph::rows_showing_series_paint(d, super::graph::top_overprint_changed(&before, d, &marks));
        super::graph::capture_series_overprint(d, &rows);
        super::graph::capture_label_overprint_changes(before, d, &labels);
    }
    n
}

fn set_overprint(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.setOverprint";
    let jobs = overprint_jobs(s, p, C, ["fill", "stroke"])?;
    if jobs.is_empty() {
        return Err(bad(C, "give `fill` and/or `stroke`"));
    }
    let mut changed = BTreeSet::new();
    edit_counted(s, "Overprint", |d| {
        let kept = apply_overprint(d, &jobs, C, &mut changed)?;
        Ok(changed.len() + usize::from(kept))
    })?;
    Ok(json!({ "changed": changed.len() }))
}

/// The overprint flags of the fills (`fill`) or strokes of the type paths of `ids` that an edit with params `p` covers,
/// as [`type_path_jobs`] finds them: none when `item` names no row of the kind.
fn type_path_flags(s: &Session, p: &Value, ids: &[NodeId], fill: bool, cmd: &str) -> Result<Vec<bool>> {
    let d = &s.doc()?.doc;
    let editable = without_design_art(d, ids);
    // Type paths that are all art of graph designs are read, though edits leave them out.
    let editable = if editable.is_empty() { ids } else { &editable };
    let Ok(rows) = editable_rows(s, p, ids, editable, fill, cmd) else { return Ok(vec![]) };
    let mut flags = vec![];
    for (id, index) in rows {
        let items = d.node(id).map_or(&[][..], super::typepath::stored_items).iter().enumerate();
        flags.extend(items.filter(|(i, it)| index.map_or(it.is_fill() == fill, |x| x == *i)).map(|(_, it)| it.overprint()));
    }
    Ok(flags)
}

fn attributes(s: &Session, p: &Value) -> Result<AttributesInfo> {
    const C: &str = "attributes.info";
    let d = &s.doc()?.doc;
    if let Some(instance) = super::attributes::picked_instance(s, p, C)? {
        let mut info = AttributesInfo { ids: vec![instance], recent_urls: s.recent_urls.clone(), symbol_part: true, ..Default::default() };
        super::attributes::fill_info(d, &mut info);
        (info.show_center, info.fill_rule, info.reversed) = (None, None, None);
        if let Some(part) = s.active().and_then(crate::DocState::selected_symbol_part) {
            // The Appearance panel's active row is of the instance's own stack, so only a given `item` aims at a row.
            let item = if p.get("item").is_some() { item_target(s, p, C)? } else { ItemTarget::Top };
            for fill in [true, false] {
                if let Ok(index) = item.resolve(&part.appearance, fill, C) {
                    info.set_overprint(fill, flags(&part, fill, index));
                }
            }
        }
        return Ok(info);
    }
    let mut info = AttributesInfo { ids: targets(s, p)?, recent_urls: s.recent_urls.clone(), ..Default::default() };
    super::attributes::fill_info(d, &mut info);
    let type_paths = super::typepath::targets(s, p)?;
    if !type_paths.is_empty() {
        // `item`, `aligned` and `target` are checked as for objects.
        item_target(s, p, C)?;
        for fill in [true, false] {
            info.set_overprint(fill, type_path_flags(s, p, &type_paths, fill, C)?);
        }
        return Ok(info);
    }
    for (fill, targets) in aims(s, p, C, [true, false], false)? {
        let all = targets.into_iter().filter_map(|(id, item)| {
            let n = d.node(id)?;
            Some(flags(n, fill, item.resolve(&n.appearance, fill, C).ok()?))
        });
        info.set_overprint(fill, all.flatten());
    }
    Ok(info)
}

/// Overprint Black on `n` and its descendants; returns the objects changed.
fn overprint_black_tree(n: &mut Node, op: &OverprintBlack, spots: &[String]) -> usize {
    let mut changed = usize::from(op.apply(n, spots));
    for c in n.children_mut().into_iter().flatten().filter(|c| !c.is_ruler_guide()) {
        changed += overprint_black_tree(Arc::make_mut(c), op, spots);
    }
    changed
}

pub(crate) fn overprint_black(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "edit.colors.overprintBlack";
    let op = OverprintBlack {
        remove: switch_or(p, "remove", false, C)?,
        min_k: (number_in(p, "percentage", 100.0, (0.0, 100.0), C)? / 100.0) as f32,
        fill: switch_or(p, "fill", true, C)?,
        stroke: switch_or(p, "stroke", true, C)?,
        rich: switch_or(p, "includeCmyBlacks", false, C)?,
        spot: switch_or(p, "includeSpotBlacks", false, C)?,
    };
    let ids = match ids_param(p, "ids", C)? {
        Some(v) => v,
        None => selected_roots(s)?,
    };
    let changed = edit_counted(s, "Overprint Black", |d| {
        let spots = d.spot_names();
        Ok(keeping_graph_overprint(d, &ids, |d| ids.iter().map(|id| d.node_mut(*id).map_or(0, |n| overprint_black_tree(n, &op, &spots))).sum()))
    })?;
    Ok(json!({ "changed": changed }))
}
