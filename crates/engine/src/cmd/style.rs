//! The Graphic Styles panel: new, apply (replace or add), link, redefine, break link, rename,
//! delete, duplicate, sort and list.
//!
//! Applying a style links the targeted objects to it ([`Node::graphic_style`]). An object stays
//! linked while it keeps the style's look; editing its appearance or transparency breaks the link
//! ([`in_sync`]), and Redefine Graphic Style updates only the objects still linked.
//!
//! Styles keep placed gradients relative to the unit box ([`GraphicStyle::unit_box`]): a new or
//! redefined style stores them relative to its source's bounds, and each object a style is applied
//! to gets them at the same place relative to its own.
//!
//! With Override Character Color on ([`crate::Prefs::override_char_color`]), type a style is applied
//! to loses its characters' own fill (stroke) when the style has fills (strokes), so the style's
//! paint shows instead of the character colour under it.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::{Appearance, DEFAULT_GRAPHIC_STYLE, Document, GraphicStyle, Node, NodeId, NodeKind, Shared, TransformedMasks};
use vectorcraft_render::effects;

use super::paint::expands;
use super::{
    CommandSpec, Result, Session, always, bad, cmd, has_doc, index_opt, object_param, ok, recorded_switch_or, str_param, switch_or, unique_name,
};
use crate::EngineError;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "graphicStyle.apply",
            "Apply Graphic Style",
            ["Window", "Graphic Styles"],
            None,
            "{name, add?: bool, ids?|id? (layers too), target?: \"object\"|\"contents\"} give the objects (default: the selection; a group or layer itself, its fills and strokes painting its members and its effects applying to them as one piece; target contents: the objects inside instead) the style's appearance, opacity, blend mode, isolate and knockout, and link them to it (placed gradients land at the same place relative to each object's bounds); add: true (Alt-click) adds its fills, strokes and effects on top of the existing appearance instead and unlinks. In the contents of a Live Paint group, each face takes only the style's fills and each edge only its strokes, and neither is linked. On a path directly in a graph series (a series group's id stands for those paths), the graph also stores the paint, weight, opacity, blend mode and overprint of the topmost visible fill and stroke (with `add`: of the kinds of row the style shows) and, without `add`, the object's opacity and blend mode (exceptions, and the art of a graph design in a series, which is left out: docs/mcp.md); on a graph label, or a graph's axis line, tick mark or radar ring (a graph's Axes group stands for the lines and labels directly in it, its Legend group for the labels), the graph stores that object's topmost visible fill and stroke rows (with `add`: of the kinds of row the style shows) and, without `add`, its object opacity and blend mode for every label or line of its kind. With nothing selected (and no ids) the next object drawn takes the style instead (see appearance.newArt) → {newArt: true}",
            has_doc,
            style_apply
        ),
        cmd!(
            "graphicStyle.new",
            "New Graphic Style",
            ["Window", "Graphic Styles"],
            None,
            "{name?, id?} a style from object `id` or the selection's style source (requires selected objects): the targeted object or layer, else the first selected object's appearance owner or its outermost selected ancestor. Captures its appearance, opacity, blend mode, isolate and knockout (a group without fills or strokes of its own lends its topmost object's, type its characters'; a graph series group with no fill, stroke, effect, opacity, blend mode, isolation, knockout or style link of its own stands for the topmost path directly in it, and a graph's Axes or Legend group with none of these for its topmost line or label; placed gradients are kept relative to its bounds); links the object, unless it is the art of a graph design in a series. Names are made unique → {name}",
            has_doc,
            style_new
        ),
        cmd!(
            "graphicStyle.delete",
            "Delete Graphic Style",
            ["Window", "Graphic Styles"],
            None,
            "{name} | {names: [name…]} delete styles; their objects keep their look but are unlinked",
            has_doc,
            style_delete
        ),
        cmd!(
            "graphicStyle.duplicate",
            "Duplicate Graphic Style",
            ["Window", "Graphic Styles"],
            None,
            "{name} a copy of the style at the end of the list, named `<name> copy` (`<name> copy 2`… when that is taken); no object is linked to it → {name}",
            has_doc,
            style_duplicate
        ),
        cmd!(
            query "graphicStyle.list",
            "List Graphic Styles",
            [],
            None,
            "{} → {styles: [{id, name, fill, stroke, strokeWidth, fills, strokes, effects: [effect id…], opacity: 0..100, blend, isolate, knockout: \"on\"|\"off\"|\"neutral\", linked: [object ids]}], selected: the style the selection's style source is linked to (see graphicStyle.new), or null, overrideCharColor}",
            has_doc,
            style_list
        ),
        cmd!(
            "graphicStyle.redefine",
            "Redefine Graphic Style",
            ["Window", "Appearance"],
            None,
            "{name?, id?} | {name, from} replace the style (default: the one the object was last linked to) with the look of object `id` or the selection's style source (see graphicStyle.new) (a graph series group with no fill, stroke, effect, opacity, blend mode, isolation, knockout or style link of its own: the topmost path directly in it; a graph's Axes or Legend group: its topmost line or label); the objects still linked to it update, and that object becomes linked. With `from`, the style takes the look of the style named `from` (its fills, strokes, effects, opacity, blend mode, isolate and knockout) and keeps its own name and place; `from` and the objects linked to it stay as they are, `from` naming the style itself or a style with the same look changes nothing, and `from` with `id` is an error. The art of a graph design in a series keeps its look and is unlinked, as the source or as a linked object. A linked graph series group passes the style to the paths directly in it, a linked Axes group to its lines and labels and a linked Legend group to its labels, other than the source, paths linked to the style whose look was edited and members linked to another style, and is left cleared (as appearance.clear) and unlinked. On a linked path directly in a graph series, the graph also stores the paint, weight, opacity, blend mode and overprint of the topmost visible fill and stroke and the object's opacity and blend mode (exceptions: docs/mcp.md); on a graph label, or a graph's axis line, tick mark or radar ring (a graph's Axes group stands for the lines and labels directly in it, its Legend group for the labels), the graph stores that object's topmost visible fill and stroke rows and object opacity and blend mode for every label or line of its kind → {name}",
            has_doc,
            style_redefine
        ),
        cmd!(
            "graphicStyle.breakLink",
            "Break Link to Graphic Style",
            ["Window", "Graphic Styles"],
            None,
            "{ids?|id?, target?: \"object\"|\"contents\"} unlink the objects (default: the selection) from their graphic style; they keep their look. A graph series group's id stands for the group and the paths directly in it, a graph's Axes group for the group and its lines and labels, and its Legend group for the group and its labels",
            has_doc,
            style_break_link
        ),
        cmd!(
            "graphicStyle.rename",
            "Rename Graphic Style",
            ["Window", "Graphic Styles"],
            None,
            "{name, to} (Graphic Style Options; names are unique and linked objects stay linked; the name the style has changes nothing) → {name}",
            has_doc,
            style_rename
        ),
        cmd!(
            query "graphicStyle.unused",
            "Select All Unused",
            ["Window", "Graphic Styles"],
            None,
            "{} → {names: [the styles no object is linked to]} (the panel selects them); objects in opacity masks, symbols, graph designs, pattern tiles and brush art count",
            has_doc,
            style_unused
        ),
        cmd!(
            "graphicStyle.sortByName",
            "Sort by Name",
            ["Window", "Graphic Styles"],
            None,
            "{} sort the styles by name (the Default Graphic Style stays first)",
            has_doc,
            style_sort
        ),
        cmd!(
            "graphicStyle.merge",
            "Merge Graphic Styles",
            ["Window", "Graphic Styles"],
            None,
            "{names: [name…] (two or more), name?} add a style combining the styles' fills, strokes and effects (each style's on top of the ones before it) with the first one's opacity, blend mode, isolate and knockout → {name}",
            has_doc,
            style_merge
        ),
        cmd!(
            "graphicStyle.move",
            "Move Graphic Style",
            [],
            None,
            "{name, to: index} move the style to position `to` of the list (0 = first, clamped), as dragging it in the Graphic Styles panel does",
            has_doc,
            style_move
        ),
        cmd!(
            query "graphicStyle.setOptions",
            "Graphic Styles Options",
            [],
            None,
            "{overrideCharColor?: bool} Override Character Color (the preference `overrideCharColor`, on by default): applying a style to type replaces its characters' fill and stroke with the style's fills and strokes → {overrideCharColor}",
            always,
            style_set_options
        ),
    ]
}

// ---------- links ----------

/// The objects whose appearance a style applied to `n` (`top`: `n` is the target itself) sets: `n`, or
/// its painted contents, as with the paint commands ([`expands`]).
fn painted<'a>(n: &'a Node, top: bool, out: &mut Vec<&'a Node>) {
    match n.children() {
        // A layer's ruler guides have no appearance to set.
        Some(ch) if expands(n, top) => ch.iter().filter(|c| !c.is_ruler_guide()).for_each(|c| painted(c, false, out)),
        _ => out.push(n),
    }
}

/// Does `n` still have style `g`'s look (its transparency, and the style's appearance as its own;
/// a group or layer with no appearance of its own: on every painted object inside it, the look a
/// style made from it captures)? What a placement gave the object's Transform effects, which
/// [`captured`] leaves out of a style, makes no difference. Linked objects that don't are no longer linked.
pub(crate) fn in_sync(n: &Node, g: &GraphicStyle) -> bool {
    if !g.transparency_matches(n) {
        return false;
    }
    if has_style_look(n, g) {
        return true;
    }
    let mut leaves = vec![];
    painted(n, true, &mut leaves);
    n.appearance == Appearance::default() && leaves.iter().all(|l| l.id != n.id && has_style_look(l, g))
}

/// Is `n`'s own appearance the one style `g` gives it, the maps that a placement gave Transform
/// effects aside?
fn has_style_look(n: &Node, g: &GraphicStyle) -> bool {
    let style = g.appearance_on(n);
    if style.is_style_of(&n.appearance) {
        return true;
    }
    if !effects::has_reference_maps(&n.appearance) {
        return false;
    }
    let (mut style, mut look) = (style.into_owned(), (*n.appearance).clone());
    effects::forget_reference_maps(&mut style);
    effects::forget_reference_maps(&mut look);
    style.is_style_of(&look)
}

/// The appearance that holds the maps a placement gave the Transform effects of `n`: its own, or,
/// for a group or layer without one, that of the painted objects in it, which were placed with it.
/// `None` when these have different maps, or some have none: they were not placed as one.
fn placed_look(n: &Node) -> Option<&Appearance> {
    let mut looks = vec![];
    if n.appearance == Appearance::default() {
        painted(n, true, &mut looks);
    } else {
        looks.push(n);
    }
    let mut looks = looks.into_iter().map(|n| &*n.appearance);
    let first = looks.next().filter(|look| effects::has_reference_maps(look))?;
    looks.all(|look| effects::same_reference_maps(first, look)).then_some(first)
}

/// The style `n` is linked to (and still looks like).
pub(crate) fn linked_style<'a>(d: &'a Document, n: &Node) -> Option<&'a GraphicStyle> {
    d.graphic_style_by_id(n.extras().graphic_style?).filter(|g| in_sync(n, g))
}

/// Objects anywhere in the art that `f` accepts.
fn objects_where(d: &Document, mut f: impl FnMut(&Node) -> bool) -> Vec<NodeId> {
    let mut ids = vec![];
    for l in &d.layers {
        l.walk(&mut |n| {
            if f(n) {
                ids.push(n.id);
            }
        });
    }
    ids
}

/// The objects linked to each style id.
fn links(d: &Document) -> HashMap<u32, Vec<NodeId>> {
    let mut out: HashMap<u32, Vec<NodeId>> = HashMap::new();
    for l in &d.layers {
        l.walk(&mut |n| {
            if let Some(g) = linked_style(d, n) {
                out.entry(g.id).or_default().push(n.id);
            }
        });
    }
    out
}

/// `ap` with its placed gradients moved from box `from` (an object's bounds) to the unit box.
fn unitized(mut ap: Appearance, from: Option<Rect>) -> Appearance {
    if let Some(b) = from.filter(|_| ap.has_placed_gradient()) {
        ap.rebase_gradients(b, GraphicStyle::UNIT_BOX);
    }
    ap
}

/// The object supplying the fill and stroke rows that [`captured`] takes from `n`.
pub(super) fn capture_source(n: &Node) -> &Node {
    if !n.appearance.items.is_empty() || matches!(n.kind, NodeKind::Text(_)) {
        return n;
    }
    let mut leaves = vec![];
    painted(n, true, &mut leaves);
    leaves.last().copied().unwrap_or(n)
}

/// The appearance a new or redefined style takes from `n`: its own. A group without fills or
/// strokes of its own lends those of its topmost painted object, and type its characters' fill
/// and stroke. Placed gradients come relative to the unit box (from the bounds of the object
/// they're on). The pen pressure of strokes stays with their own path, and what a placement gave the
/// reference points of Transform effects with their own object.
pub(crate) fn captured(n: &Node) -> Appearance {
    let mut ap = (*n.appearance).clone().without_pressure();
    effects::forget_reference_maps(&mut ap);
    if !ap.items.is_empty() {
        return unitized(ap, n.geometric_bounds());
    }
    match &n.kind {
        NodeKind::Text(t) => {
            if let Some(r) = t.runs.first() {
                ap.items = r.style.basic_appearance().items;
                // Type paints its characters in text space.
                ap = unitized(ap, Some(t.local_bounds()));
            }
        }
        _ => {
            let top = capture_source(n);
            if top.id != n.id {
                // The topmost object's own effects apply before the group's.
                let top = captured(top);
                ap.items = top.items;
                ap.effects.splice(0..0, top.effects);
            }
        }
    }
    ap
}

/// Override Character Color: type taking appearance `ap` loses its characters' fill when `ap` has
/// fills, and their stroke when it has strokes.
fn override_chars(n: &mut Node, ap: &Appearance) {
    let NodeKind::Text(t) = &mut n.kind else { return };
    override_text_chars(t, ap, true);
}

/// [`override_chars`] for type `t`; with `fill` false its characters keep their fill.
pub(crate) fn override_text_chars(t: &mut vectorcraft_doc::TextObject, ap: &Appearance, fill: bool) {
    let (fills, strokes) = (fill && ap.items.iter().any(|i| i.is_fill()), ap.items.iter().any(|i| !i.is_fill()));
    for r in &mut t.runs {
        if fills {
            r.style.fill = Paint::None;
            r.style.fill_opacity = 1.0;
        }
        if strokes {
            r.style.stroke = Paint::None;
            r.style.stroke_opacity = 1.0;
        }
    }
}

/// Give `n` style `g`: its appearance (a group or layer too: its own, above its contents; type its
/// characters' colour too with `chars`, Override Character Color) and transparency. Objects that
/// take `g`'s appearance as it is share one copy of it, made in `shared` the first time; an object
/// whose placed gradients land on its own bounds gets its own.
fn style_node(n: &mut Node, g: &GraphicStyle, shared: &mut Option<Shared<Appearance>>, chars: bool) {
    let look: Shared<Appearance> = match g.appearance_on(n) {
        Cow::Borrowed(ap) => shared.get_or_insert_with(|| Shared::new(ap.clone())).clone(),
        Cow::Owned(ap) => ap.into(),
    };
    n.replace_look(look);
    if chars {
        override_chars(n, &g.appearance);
    }
    g.apply_transparency(n);
}

/// Give `id` style `g` ([`style_node`]) and link it. `masks` is for all the objects of the edit.
fn apply_style(d: &mut Document, id: NodeId, g: &GraphicStyle, shared: &mut Option<Shared<Appearance>>, chars: bool, masks: &mut TransformedMasks) {
    if let Some(n) = d.node_mut(id) {
        style_node(n, g, shared, chars);
        n.extras_mut().graphic_style = Some(g.id);
        super::object::snap_if_aligned_with(n, masks);
    }
}

fn set_link(d: &mut Document, ids: &[NodeId], link: Option<u32>) {
    for id in ids {
        if let Some(n) = d.node_mut(*id) {
            n.extras_mut().graphic_style = link;
        }
    }
}

fn style_index(d: &Document, name: &str) -> Result<usize> {
    d.graphic_style_index(name).ok_or_else(|| EngineError::Other(format!("no graphic style `{name}`")))
}

/// The object a style is made from: `id`, or the selection's style source.
fn source<'a>(s: &'a Session, p: &Value, cmd: &str) -> Result<&'a Node> {
    if let Some(id) = object_param(p, "id", cmd)? {
        return s.doc()?.doc.node(id).ok_or_else(|| bad(cmd, format!("no object {}", id.0)));
    }
    if super::edit::selected_roots(s)?.is_empty() {
        return Err(bad(cmd, "select an object (or pass `id`)"));
    }
    s.selection_style_source().ok_or_else(|| bad(cmd, "select an object (or pass `id`)"))
}

impl Session {
    /// The first appearance subject, or the outermost selected ancestor that takes style edits for it.
    fn selection_style_source(&self) -> Option<&Node> {
        let st = self.active()?;
        let first = self.first_appearance_subject()?;
        if st.selection.subjects().len() == 1 {
            return Some(first);
        }
        let ancestor = st.doc.ancestry(first.id)?.into_iter().find(|id| st.selection.objects.contains(id));
        Some(ancestor.and_then(|id| st.doc.node(id)).unwrap_or(first))
    }

    /// The style last linked to the selection's style source, and whether the
    /// object still has that style's look. A graph series group that holds nothing of its own stands
    /// for the topmost path directly inside it, which a style applied to the group links.
    pub fn selection_graphic_style(&self) -> Option<(&GraphicStyle, bool)> {
        self.graphic_style_of(self.selection_style_source()?.id)
    }

    /// The graphic style of object `id` of the active document, as [`Self::selection_graphic_style`]
    /// gives it for the selection's style source.
    pub fn graphic_style_of(&self, id: NodeId) -> Option<(&GraphicStyle, bool)> {
        let st = self.active()?;
        let n = super::appearance::look_holder(&st.doc, st.doc.node(id)?);
        let g = st.doc.graphic_style_by_id(n.extras().graphic_style?)?;
        Some((g, in_sync(n, g)))
    }
}

/// A copy of `n` with style `g` applied as `graphicStyle.apply` applies it, type's characters too
/// with `override_char_color` (the preference Override Character Color): the Graphic Styles
/// panel's previews.
pub fn styled_node(n: &Node, g: &GraphicStyle, override_char_color: bool) -> Node {
    let mut n = n.clone();
    style_node(&mut n, g, &mut None, override_char_color);
    n
}

// ---------- commands ----------

fn style_apply(s: &mut Session, p: &Value) -> Result<Value> {
    let name = str_param(p, "name").ok_or_else(|| bad("graphicStyle.apply", "missing name"))?;
    let i = style_index(&s.doc()?.doc, name)?;
    let add = switch_or(p, "add", false, "graphicStyle.apply")?;
    let chars = s.prefs.override_char_color;
    let own = super::appearance::edit_targets(s, p, "graphicStyle.apply")?;
    let ids = super::appearance::rowless_series_marks(&s.doc()?.doc, &own);
    // The series groups their paths stand for: a style that replaces the appearance clears what they hold themselves,
    // and a style added on top unlinks them.
    let groups = super::appearance::stood_for(&own, &ids);
    // In the contents of a Live Paint group, a face takes the style's fills and an edge its strokes.
    let (faces, edges) = super::appearance::contents_parts(s, p)?;
    let part = |id: &NodeId| (faces.contains(id) || edges.contains(id)).then(|| faces.contains(id));
    if ids.is_empty() {
        if p.get("ids").is_some() || p.get("id").is_some() {
            return Err(bad("graphicStyle.apply", "no such objects"));
        }
        // Nothing selected: the next object drawn takes the style.
        let g = s.doc()?.doc.graphic_styles[i].clone();
        s.new_art_style(&g, add);
        return Ok(json!({ "newArt": true }));
    }
    let before = s.doc()?.doc.clone();
    // An apply that changes nothing (a fill-only style added to edges only) records no undo step.
    super::overprint::edit_counted(s, "Apply Graphic Style", |d| {
        if add {
            let g = d.graphic_styles[i].clone();
            for id in &ids {
                if let Some(n) = d.node_mut(*id) {
                    let ap = g.appearance_on(n).into_owned();
                    let kind = part(id);
                    let rows: Vec<_> = ap.items.into_iter().filter(|it| kind.is_none_or(|fill| it.is_fill() == fill)).collect();
                    // A face or edge the style adds nothing to keeps its appearance and its link.
                    if kind.is_some() && rows.is_empty() && ap.effects.is_empty() {
                        continue;
                    }
                    n.appearance.items.extend(rows);
                    n.appearance.effects.extend(ap.effects);
                    n.extras_mut().graphic_style = None;
                }
            }
            // The series groups their paths stand for are unlinked with them.
            set_link(d, &groups, None);
            // The graph stores the rows of the kinds the style shows, now on top of each stack.
            let shows = |kind: bool| g.appearance.items.iter().any(|it| it.is_fill() == kind && it.visible());
            let kinds = (shows(true), shows(false));
            super::appearance::capture_series_writes(&before, d, &ids, kinds, kinds, false, false);
            // A label or graph line keeps its new rows of those kinds for its kind. The other kind, the object opacity and
            // the blend mode stay as the kind keeps them.
            super::graph::capture_label_kind_rows(d, &ids, kinds, false);
        } else {
            d.graphic_style_id(i);
            let g = d.graphic_styles[i].clone();
            let (mut shared, mut masks) = (None, TransformedMasks::default());
            for id in &ids {
                apply_style(d, *id, &g, &mut shared, chars, &mut masks);
                // A face or edge that keeps only the rows of its kind no longer has the style's look, so it is not linked.
                if let (Some(fill), Some(n)) = (part(id), d.node_mut(*id)) {
                    super::appearance::keep_rows_of_kind(n, fill);
                    n.extras_mut().graphic_style = None;
                }
            }
            super::appearance::clear_stood_for(d, &groups);
            super::appearance::capture_series_writes(&before, d, &ids, (true, true), (true, true), false, true);
            // A label or graph line keeps its new rows for its kind.
            super::graph::capture_label_rows(d, &ids);
        }
        Ok(usize::from(*d != *before))
    })?;
    if !add {
        s.note_replaced_looks(&ids);
    }
    ok()
}

fn style_new(s: &mut Session, p: &Value) -> Result<Value> {
    let given = super::trimmed_param(p, "name", "graphicStyle.new")?;
    let n = source(s, p, "graphicStyle.new")?;
    let d = &s.doc()?.doc;
    // A series group that holds nothing of its own shows the look of its paths: the style is made from the topmost.
    let n = super::appearance::look_holder(d, n);
    let src = n.id;
    let name = match given {
        Some(n) => unique_name(n, |x| d.graphic_style(x).is_some()),
        None => d.new_graphic_style_name(),
    };
    let g = GraphicStyle { id: d.next_graphic_style_id(), ..GraphicStyle::of(name.clone(), captured(n), n) };
    // The art of a graph design in a series is not linked: the graph draws it again from the design.
    let link = (!super::graph::is_design_art(d, src)).then_some(g.id);
    s.edit("New Graphic Style", |d, _| {
        set_link(d, &[src], link);
        d.graphic_styles.push(g);
        Ok(())
    })?;
    Ok(json!({ "name": name }))
}

fn style_delete(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "graphicStyle.delete";
    let names: Vec<String> = match (super::recorded_texts(p, "names", C)?, super::recorded_text(p, "name", C)?) {
        (Some(names), _) => names.into_iter().map(str::to_string).collect(),
        (None, Some(n)) => vec![n.to_string()],
        (None, None) => return Err(bad(C, "missing name")),
    };
    s.edit(if names.len() > 1 { "Delete Graphic Styles" } else { "Delete Graphic Style" }, |d, _| {
        for name in &names {
            let i = style_index(d, name)?;
            let id = d.graphic_styles.remove(i).id;
            if id != 0 {
                let ids = objects_where(d, |n| n.extras().graphic_style == Some(id));
                set_link(d, &ids, None);
            }
        }
        Ok(())
    })?;
    ok()
}

fn style_duplicate(s: &mut Session, p: &Value) -> Result<Value> {
    let name = str_param(p, "name").ok_or_else(|| bad("graphicStyle.duplicate", "missing name"))?.to_string();
    let new = s.edit("Duplicate Graphic Style", |d, _| {
        let pos = style_index(d, &name)?;
        let nm = unique_name(&format!("{name} copy"), |n| d.graphic_style(n).is_some());
        let g = GraphicStyle { name: nm.clone(), id: d.next_graphic_style_id(), ..d.graphic_styles[pos].clone() };
        d.graphic_styles.push(g);
        Ok(nm)
    })?;
    Ok(json!({"name": new}))
}

fn style_list(s: &mut Session, _: &Value) -> Result<Value> {
    let d = &s.doc()?.doc;
    let links = links(d);
    let styles: Vec<Value> = d
        .graphic_styles
        .iter()
        .map(|g| {
            let mut v = style_json(g);
            v["id"] = json!(g.id);
            v["linked"] = json!(links.get(&g.id).map(|v| v.iter().map(|i| i.0).collect::<Vec<_>>()).unwrap_or_default());
            v
        })
        .collect();
    let selected = s.selection_graphic_style().filter(|(_, linked)| *linked).map(|(g, _)| g.name.clone());
    Ok(json!({ "styles": styles, "selected": selected, "overrideCharColor": s.prefs.override_char_color }))
}

/// Style `g` described as `graphicStyle.list` lists it (without `id` and `linked`).
pub(crate) fn style_json(g: &GraphicStyle) -> Value {
    let ap = &g.appearance;
    let count = |fill: bool| ap.items.iter().filter(|i| i.is_fill() == fill).count();
    json!({
        "name": g.name,
        "fill": ap.fill_paint().label(),
        "stroke": ap.stroke_paint().label(),
        "strokeWidth": ap.stroke_width(),
        "fills": count(true),
        "strokes": count(false),
        "effects": ap.effects.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        "opacity": (g.opacity * 100.0).round(),
        "blend": g.blend.label(),
        "isolate": g.isolate,
        "knockout": g.knockout.label(),
    })
}

fn style_redefine(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "graphicStyle.redefine";
    // The style to replace, its new look, and the object that look comes from (none for another style's look).
    let (i, look, src) = match p.get("from") {
        Some(from) => {
            let from = from.as_str().ok_or_else(|| bad(cmd, "`from` must be a graphic style name"))?;
            if p.get("id").is_some() {
                return Err(bad(cmd, "pass `id` or `from`, not both"));
            }
            let name = str_param(p, "name").ok_or_else(|| bad(cmd, "missing name (the style `from` replaces)"))?;
            let d = &s.doc()?.doc;
            let (i, j) = (style_index(d, name)?, style_index(d, from)?);
            // A style dropped on itself, or on a style with the same look, stays as it is.
            let target = &d.graphic_styles[i];
            let look = GraphicStyle { name: target.name.clone(), id: target.id, ..d.graphic_styles[j].clone() };
            if i == j || look == *target {
                return Ok(json!({ "name": name }));
            }
            (i, look, None)
        }
        None => {
            let n = source(s, p, cmd)?;
            let d = &s.doc()?.doc;
            // A series group that holds nothing of its own is redefined from the topmost of its paths, which a style links.
            let n = super::appearance::look_holder(d, n);
            let i = match super::recorded_text(p, "name", cmd)? {
                Some(name) => style_index(d, name)?,
                None => n
                    .extras()
                    .graphic_style
                    .and_then(|id| d.graphic_style_by_id(id))
                    .and_then(|g| d.graphic_style_index(&g.name))
                    .ok_or_else(|| bad(cmd, "the object has no graphic style (pass `name`)"))?,
            };
            (i, GraphicStyle::of(String::new(), captured(n), n), Some(n.id))
        }
    };
    let name = s.doc()?.doc.graphic_styles[i].name.clone();
    let chars = s.prefs.override_char_color;
    let before = s.doc()?.doc.clone();
    let followed = s.edit_named("Redefine Graphic Style “{name}”", &name, false, |d, _| Ok(redefine_in(d, &before, i, look, src, chars)))?;
    s.note_replaced_looks(&followed);
    Ok(json!({ "name": name }))
}

/// Replace graphic style `i` of `d` with the fills, strokes, effects and transparency of `look`,
/// keeping its name and id, as Redefine Graphic Style does: the objects still linked to it follow
/// the new definition, edited ones are unlinked and keep their look, and object `src` (the one the
/// look comes from, if any) becomes linked. `before` is `d` before the edit; `chars` is Override
/// Character Color. Returns the objects that took the new definition.
pub(crate) fn redefine_in(d: &mut Document, before: &Document, i: usize, look: GraphicStyle, src: Option<NodeId>, chars: bool) -> Vec<NodeId> {
    let id = d.graphic_style_id(i);
    let name = d.graphic_styles[i].name.clone();
    let old = std::mem::replace(&mut d.graphic_styles[i], GraphicStyle { name, id, ..look });
    // Objects still linked follow the new definition; edited ones are unlinked (they keep their look), and the
    // source keeps its own. The art of a graph design in a series is unlinked and keeps its look too, as the
    // source or as a linked object: the graph draws it again from the design.
    let linked = objects_where(d, |n| n.extras().graphic_style == Some(id) && Some(n.id) != src);
    let (follow, edited): (Vec<NodeId>, Vec<NodeId>) =
        linked.into_iter().partition(|nid| !super::graph::is_design_art(d, *nid) && d.node(*nid).is_some_and(|n| in_sync(n, &old)));
    set_link(d, &edited, None);
    // A linked graph series group passes the style to the paths directly inside it, so the graph stores it, and
    // goes back to the empty appearance the graph draws it with; a linked Axes or Legend group does the same with its
    // lines and labels. The source and the edited paths keep their look, and a member linked to another style keeps
    // its look and its link.
    let mut follow_marks = super::graph::series_group_marks(d, &follow);
    let edited: HashSet<NodeId> = edited.into_iter().collect();
    let takes_style = |nid: NodeId| d.node(nid).is_some_and(|n| n.extras().graphic_style.is_none_or(|g| g == id));
    follow_marks.retain(|nid| Some(*nid) != src && !edited.contains(nid) && takes_style(*nid));
    let groups = super::appearance::stood_for(&follow, &follow_marks);
    super::appearance::clear_stood_for(d, &groups);
    // The Transform effects that a group passes on were placed with the group. A member with its own link to the
    // style has effects of its own.
    let group_looks: HashMap<NodeId, &Appearance> =
        groups.iter().filter_map(|nid| Some((*nid, &*before.node(*nid)?.appearance))).filter(|(_, look)| effects::has_reference_maps(look)).collect();
    let group_look = |nid: NodeId| {
        if group_looks.is_empty() || before.node(nid)?.extras().graphic_style.is_some() {
            return None;
        }
        group_looks.get(&before.parent_of(nid)?).copied()
    };
    let g = d.graphic_styles[i].clone();
    let (mut shared, mut masks) = (None, TransformedMasks::default());
    for nid in &follow_marks {
        let was = group_look(*nid).or_else(|| d.node(*nid).and_then(placed_look)).cloned();
        apply_style(d, *nid, &g, &mut shared, chars, &mut masks);
        // The object is still placed as it was.
        if let Some((was, n)) = was.zip(d.node_mut(*nid)) {
            effects::keep_reference_maps(&was, &mut n.appearance);
        }
    }
    super::appearance::capture_series_writes(before, d, &follow_marks, (true, true), (true, true), false, true);
    super::graph::capture_label_rows(d, &follow_marks);
    if let Some(src) = src {
        let link = (!super::graph::is_design_art(d, src)).then_some(id);
        set_link(d, &[src], link);
    }
    follow_marks
}

fn style_break_link(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = super::appearance::whole_targets(s, p, "graphicStyle.breakLink")?;
    s.edit("Break Link to Graphic Style", |d, _| {
        set_link(d, &ids, None);
        Ok(())
    })?;
    ok()
}

fn style_rename(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "graphicStyle.rename";
    let name = str_param(p, "name").ok_or_else(|| bad(cmd, "missing name"))?.to_string();
    let given = str_param(p, "to").filter(|t| !t.trim().is_empty()).ok_or_else(|| bad(cmd, "missing `to`"))?;
    let to = given.trim().to_string();
    // A style from a library can have spaces around its name; its own name given back keeps them.
    if given == name || to == name {
        style_index(&s.doc()?.doc, &name)?;
        return Ok(json!({ "name": name }));
    }
    s.edit("Graphic Style Options", |d, _| {
        let i = style_index(d, &name)?;
        if d.graphic_style(&to).is_some() {
            return Err(EngineError::Other(format!("a graphic style named `{to}` already exists")));
        }
        d.graphic_styles[i].name = to.clone();
        Ok(())
    })?;
    Ok(json!({ "name": to }))
}

fn style_unused(s: &mut Session, _: &Value) -> Result<Value> {
    let d = &s.doc()?.doc;
    let used = used_styles(d);
    let names: Vec<&str> = d.graphic_styles.iter().filter(|g| !used.contains(&g.id)).map(|g| g.name.as_str()).collect();
    Ok(json!({ "names": names }))
}

/// The ids of the styles objects are linked to: an object in the layers while it still has the
/// style's look, and any object that names the style in an opacity mask, a symbol, a graph design, a
/// pattern tile (those that pattern editing's Cancel puts back included) or the art of a brush.
fn used_styles(d: &Document) -> HashSet<u32> {
    fn named(n: &Node, out: &mut HashSet<u32>) {
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |m| out.extend(m.extras().graphic_style));
    }
    let mut used: HashSet<u32> = links(d).into_keys().collect();
    for l in &d.layers {
        l.walk(&mut |n| {
            if let Some(mask) = &n.extras().mask {
                named(&mask.art, &mut used);
            }
        });
    }
    let patterns = d.patterns.iter().chain(d.pattern_edit.iter().filter_map(|pe| pe.original.as_ref()));
    let trees = d.symbols.iter().map(|s| &s.art).chain(d.graph_designs.iter().map(|g| &g.art)).chain(patterns.flat_map(|p| &p.art));
    trees.for_each(|n| named(n, &mut used));
    vectorcraft_brush::library(d).iter().flat_map(|b| b.art()).for_each(|n| named(n, &mut used));
    used
}

/// Delete the styles no object is linked to ([`style_unused`]) except the Default Graphic Style,
/// which the panel never deletes → how many went. An object whose look was edited away from a
/// deleted style forgets it.
pub(super) fn delete_unused_styles(d: &mut Document) -> usize {
    let used = used_styles(d);
    let unused = |g: &GraphicStyle| g.name != DEFAULT_GRAPHIC_STYLE && !used.contains(&g.id);
    let gone: Vec<u32> = d.graphic_styles.iter().filter(|g| unused(g)).map(|g| g.id).collect();
    if !gone.is_empty() {
        d.graphic_styles.retain(|g| !unused(g));
        let ids: HashSet<u32> = gone.iter().copied().filter(|id| *id != 0).collect();
        let edited = objects_where(d, |n| n.extras().graphic_style.is_some_and(|id| ids.contains(&id)));
        set_link(d, &edited, None);
    }
    gone.len()
}

fn style_sort(s: &mut Session, _: &Value) -> Result<Value> {
    s.edit("Sort by Name", |d, _| {
        d.graphic_styles.sort_by_cached_key(|g| (g.name != DEFAULT_GRAPHIC_STYLE, g.name.to_lowercase()));
        Ok(())
    })?;
    ok()
}

fn style_merge(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "graphicStyle.merge";
    let names = super::recorded_texts(p, "names", cmd)?.unwrap_or_default();
    if names.len() < 2 {
        return Err(bad(cmd, "give two or more style `names`"));
    }
    let d = &s.doc()?.doc;
    let styles = names.iter().map(|n| style_index(d, n).map(|i| &d.graphic_styles[i])).collect::<Result<Vec<_>>>()?;
    let name = match super::trimmed_param(p, "name", cmd)? {
        Some(n) => unique_name(n, |x| d.graphic_style(x).is_some()),
        None => d.new_graphic_style_name(),
    };
    // The first style's contents slot (groups and type) stays where it was in its stack.
    let mut ap = styles[0].appearance.clone();
    for g in &styles[1..] {
        ap.items.extend(g.appearance.items.iter().cloned());
        ap.effects.extend(g.appearance.effects.iter().cloned());
    }
    // Styles saved before unit-box styles keep their placed gradients in document coordinates.
    let unit_box = styles.iter().filter(|g| g.appearance.has_placed_gradient()).all(|g| g.unit_box);
    let g = GraphicStyle { name: name.clone(), appearance: ap, id: d.next_graphic_style_id(), unit_box, ..styles[0].clone() };
    s.edit("Merge Graphic Styles", |d, _| {
        d.graphic_styles.push(g);
        Ok(())
    })?;
    Ok(json!({ "name": name }))
}

fn style_move(s: &mut Session, p: &Value) -> Result<Value> {
    let cmd = "graphicStyle.move";
    let name = str_param(p, "name").ok_or_else(|| bad(cmd, "missing name"))?;
    let to = index_opt(p, "to", cmd)?.ok_or_else(|| bad(cmd, "missing `to` (an index)"))?;
    let d = &s.doc()?.doc;
    let from = style_index(d, name)?;
    let to = to.min(d.graphic_styles.len() - 1);
    if from == to {
        return ok();
    }
    s.edit("Move Graphic Style", |d, _| {
        let g = d.graphic_styles.remove(from);
        d.graphic_styles.insert(to, g);
        Ok(())
    })?;
    ok()
}

fn style_set_options(s: &mut Session, p: &Value) -> Result<Value> {
    s.prefs.override_char_color = recorded_switch_or(p, "overrideCharColor", s.prefs.override_char_color, "graphicStyle.setOptions")?;
    Ok(json!({ "overrideCharColor": s.prefs.override_char_color }))
}
