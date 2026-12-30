//! `cut.exportPdfs` writes two PDFs of the same artboards from one document revision: the artwork to
//! print and the lines to cut, both with the same registration marks.
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use craft_geom::{Rect, union_opt};
use serde_json::{Value, json};
use unicode_normalization::UnicodeNormalization;
use vectorcraft_doc::{Appearance, AppearanceItem, Document, Node, NodeId, NodeKind, SymbolBoxes, coverage};
use vectorcraft_render::effects::preview;

use super::addons::{Role, RoleTable};
use super::links::LinkBase;
use super::{CommandSpec, Result, Session, bad, cmd, cutjob, fileio, given, has_doc, text_param};
use crate::EngineError;

/// The paired PDF export command id.
pub const CMD: &str = "cut.exportPdfs";

/// Registers the paired PDF export command.
pub fn specs() -> Vec<CommandSpec> {
    vec![cmd!(
        "cut.exportPdfs",
        "Export Print and Cut PDFs…",
        ["Object", "Cutting"],
        None,
        "{folder: absolute path of a folder (created when missing), name: job name (surrounding spaces and a lowercase .pdf ending are removed; control characters are refused), cut?: top-level layer id (default: the only layer of nothing but Cut and fold lines that has Cut lines, or when no layer has Cut lines the only one of nothing but fold lines), marks?: top-level layer id or null for none (default: the layer cut.marks made), printSuffix?: \"_print\", cutSuffix?: \"_cut\"} write <name><printSuffix>.pdf, the visible printing layers and the marks with the cut layer hidden and set not to print, and <name><cutSuffix>.pdf, only the cut layer, with any artwork on it, and the marks. The cut layer, the marks layer and the artwork must each draw something on an artboard, inside the clipping paths around it. Both have every artboard and no editing data. A role counts only on a visible top stroke with positive width and opacity. Objects with cut or fold lines on other layers are in neither file, including their fills. A warning names each layer. A blend, envelope, repeat, or Intertwine object on a printing artwork layer that mixes role lines with other artwork must be separated into distinct objects before exporting. Such an object's own paint (Crop Marks, say) and the own paint of a clipping path, a group or a layer count as artwork. An error when several cut layers fit and none is given, and when either file exists: neither is written then → {print, cut, warnings}",
        has_doc,
        export
    )]
}

/// The top-level layers of a document that can be the cut layer or the registration layer without
/// being named. Template layers, which no file has, are left out.
#[derive(Default)]
pub struct Candidates {
    /// The layers with a line of the Cut role.
    pub cut: Vec<u64>,
    /// The layers whose lines all have another role: Crease, Partial Cut or Perforation.
    pub folds: Vec<u64>,
    /// The layers in `cut` and `folds` that hold nothing else, and the layers that hold nothing.
    only_lines: Vec<u64>,
    /// The layers `cut.marks` made.
    pub marks: Vec<u64>,
}

impl Candidates {
    /// Layers that draw only role lines, preferring Cut lines and excluding marks layers.
    pub fn suggested_cut(&self) -> Vec<u64> {
        let ordinary = |id: &u64| !self.marks.contains(id);
        let from = if self.cut.iter().any(ordinary) { &self.cut } else { &self.folds };
        from.iter().copied().filter(ordinary).filter(|id| self.only_lines.contains(id)).collect()
    }

    /// Whether layer `id` has a line of any role.
    pub fn has_lines(&self, id: u64) -> bool {
        self.cut.contains(&id) || self.folds.contains(&id)
    }
}

/// Whether `n` is a layer that a file can have: any but a template.
pub fn can_export(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Layer { template: false, .. })
}

/// The [`Candidates`] of `d`, by the swatches its role table names now.
pub fn candidates(d: &Document) -> Candidates {
    let roles = RoleTable::of(d);
    let mut found = Candidates::default();
    for layer in d.layers.iter().filter(|l| can_export(l)) {
        let id = layer.id.0;
        if cutjob::marks_value(layer).is_some() {
            found.marks.push(id);
        }
        let mut contents = Contents::default();
        for object in output_objects(layer) {
            contents.add(object.contents(d, &roles));
        }
        if contents.role == Some(Role::Cut) {
            found.cut.push(id);
        } else if contents.role.is_some() {
            found.folds.push(id);
        }
        if !contents.artwork {
            found.only_lines.push(id);
        }
    }
    found
}

/// What a layer or an object draws.
#[derive(Default)]
struct Contents {
    /// The role of its lines: Cut when one of them has it, else that of any other line.
    role: Option<Role>,
    /// Whether it draws anything that is not a line with a role.
    artwork: bool,
}

impl Contents {
    fn add(&mut self, part: Self) {
        if self.role != Some(Role::Cut) {
            self.role = part.role.or(self.role);
        }
        self.artwork |= part.artwork;
    }

    /// Whether the contents draw artwork or a role stroke.
    fn draws(&self) -> bool {
        self.artwork || self.role.is_some()
    }
}

/// An object that output draws.
struct OutputObject<'a> {
    node: &'a Node,
    /// Whether it is the clipping path of its group or layer, which can't have a role.
    clipping: bool,
    /// The clipping paths of the groups and layers around it, which can hide it.
    clips: Vec<&'a Node>,
    /// The groups and layers around it whose own fills and strokes draw along it. Those of a group with
    /// a clipping path draw along that path, not along the members it clips.
    painters: Vec<&'a Node>,
}

/// The boxes of the regions that clipping paths clip to, by the path: `None` for one that hides
/// everything. The copies that an effect makes of a path share its id, not its place.
type ClipBoxes = HashMap<*const Node, Option<Rect>>;

/// The box of the region `mask` clips to, with its live effects.
fn clip_box(mask: &Node, known: &mut ClipBoxes) -> Option<Rect> {
    *known.entry(std::ptr::from_ref(mask)).or_insert_with(|| preview::clip_region_box(mask))
}

/// `look` without the fills and strokes that draw nothing, so that they don't add to the bounds.
fn drawn_paint(look: &Appearance) -> Cow<'_, Appearance> {
    if look.items.iter().all(item_draws) {
        return Cow::Borrowed(look);
    }
    let mut drawn = look.clone();
    drawn.items.retain(item_draws);
    Cow::Owned(drawn)
}

/// `n` with its [`drawn_paint`].
fn with_drawn_paint(n: &Node) -> Cow<'_, Node> {
    match drawn_paint(&n.appearance) {
        Cow::Borrowed(_) => Cow::Borrowed(n),
        Cow::Owned(look) => {
            let mut drawn = n.clone();
            drawn.appearance = look.into();
            Cow::Owned(drawn)
        }
    }
}

impl OutputObject<'_> {
    /// The box of what the object and the groups around it draw along it: with its strokes and live
    /// effects, and only where the clipping paths around it can show it. `None` when nothing draws.
    /// `symbols` measures the symbols of the document `d`.
    fn drawn_box(&self, d: &Document, symbols: &SymbolBoxes, roles: &RoleTable, clips: &mut ClipBoxes) -> Option<Rect> {
        let node = with_drawn_paint(self.node);
        let draws = self.contents(d, roles).draws() || (is_live(self.node) && self.node.appearance.items.iter().any(item_draws));
        let mut drawn = if draws { preview::visual_bounds(symbols, &node) } else { None };
        for painter in &self.painters {
            let paint = drawn_paint(&painter.appearance);
            let along = match &self.node.kind {
                _ if self.clipping => {
                    let reach = paint.outset();
                    clip_box(self.node, clips).map(|b| b.inflate(reach, reach))
                }
                // A group's paint draws nothing along these.
                NodeKind::Image(_) | NodeKind::SymbolInstance { .. } => None,
                NodeKind::Path { .. } | NodeKind::Compound { .. } => {
                    let mut painted = self.node.clone();
                    painted.appearance.items.clone_from(&paint.items);
                    preview::visual_bounds(symbols, &painted)
                }
                _ => union_opt(node.geometric_bounds(), node.painted_by_container(&paint, Some(symbols))),
            };
            drawn = union_opt(drawn, along);
        }
        self.clips.iter().try_fold(drawn?, |b, mask| {
            let clip = clip_box(mask, clips)?;
            let shown = Rect::new(b.x0.max(clip.x0), b.y0.max(clip.y0), b.x1.min(clip.x1), b.y1.min(clip.y1));
            (shown.x0 <= shown.x1 && shown.y0 <= shown.y1).then_some(shown)
        })
    }

    /// The object's own role, when the stroke that gives it draws.
    fn role(&self, roles: &RoleTable) -> Option<Role> {
        if self.clipping {
            return None;
        }
        roles.drawn_role_of(self.node)
    }

    /// What a collected leaf draws.
    fn leaf_contents(&self, roles: &RoleTable) -> Contents {
        let role = self.role(roles);
        Contents { role, artwork: role.is_none() && if self.clipping { draws_clip_paint(self.node) } else { draws_artwork(self.node) } }
    }

    /// What the object of `d` draws: for a live object ([`is_live`]), what its members draw.
    fn contents(&self, d: &Document, roles: &RoleTable) -> Contents {
        if self.clipping || !is_live(self.node) {
            return self.leaf_contents(roles);
        }
        let mut contents = Contents::default();
        for member in collect_output(self.node, Some(d)) {
            contents.add(member.leaf_contents(roles));
            if contents.role == Some(Role::Cut) && contents.artwork {
                break;
            }
        }
        contents
    }
}

/// Whether `n` draws art made from its members.
fn is_live(n: &Node) -> bool {
    matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. })
}

/// Whether `n` of `d` is a live object ([`is_live`]) that draws lines with a role and nothing else.
pub(super) fn is_live_of_lines(d: &Document, n: &Node, roles: &RoleTable) -> bool {
    if !is_live(n) {
        return false;
    }
    let contents = OutputObject { node: n, clipping: false, clips: vec![], painters: vec![] }.contents(d, roles);
    contents.role.is_some() && !contents.artwork
}

/// Whether `n` paints anything. Only paths and compound paths can be without paint.
fn draws_artwork(n: &Node) -> bool {
    if !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
        return true;
    }
    draws_appearance(n)
}

/// Whether the appearance of `n` itself paints anything: a fill, a stroke, or an effect such as Crop Marks.
fn draws_appearance(n: &Node) -> bool {
    n.appearance.has_crop_marks()
        || n.appearance.effects.iter().any(|effect| effect.paints_without_input())
        || n.appearance.items.iter().any(item_draws)
}

fn item_draws(item: &AppearanceItem) -> bool {
    let has_width = !matches!(item, AppearanceItem::Stroke(s) if s.width <= 0.0);
    item.visible() && item.opacity() > 0.0 && (item.paints_without_input() || (has_width && coverage::draws_color(item.paint())))
}

/// Whether a clipping path has paint of its own.
fn draws_clip_paint(clip: &Node) -> bool {
    let paint = clip.clip_paint();
    [paint.background, paint.fill, paint.stroke].iter().flatten().any(clip_part_draws)
}

fn clip_part_draws(part: &Node) -> bool {
    if !part.visible || part.opacity <= 0.0 {
        return false;
    }
    if matches!(part.kind, NodeKind::Group { .. }) {
        return part.appearance.items.iter().any(item_draws) || part.drawn_children().any(|child| clip_part_draws(child));
    }
    draws_artwork(part)
}

/// Whether a sublayer prints. True for anything else.
fn sublayer_prints(n: &Node) -> bool {
    !matches!(n.kind, NodeKind::Layer { template: true, .. } | NodeKind::Layer { printable: false, .. })
}

/// The objects that `layer` puts on a page once it is visible and prints, those of its sublayers and
/// groups included. A group keeps its bounds when its members are hidden, so its members are listed.
fn output_objects(layer: &Node) -> Vec<OutputObject<'_>> {
    collect_output(layer, None)
}

/// Removes the sublayers of `n` that are hidden, templates or do not print, which the files leave out.
fn drop_unprinted_sublayers(n: &mut Node) {
    let Some(children) = n.children_mut() else { return };
    children.retain(|c| !c.is_layer() || (c.visible && sublayer_prints(c)));
    for c in children.iter_mut().filter(|c| matches!(c.kind, NodeKind::Layer { .. } | NodeKind::Group { .. })) {
        drop_unprinted_sublayers(Arc::make_mut(c));
    }
}

/// `n` with each group and layer that has geometry effects, at any depth, replaced by the art that those
/// make of its members, so that the members and the clipping paths are where output draws them. `None`
/// when nothing in `n` has one. A group or layer stays when its art is past four times the limit on
/// generated objects, as [`vectorcraft_render::bounds_within_limit`] has it.
fn with_container_effects(d: &Document, n: &Node) -> Option<Node> {
    use vectorcraft_doc::live::{max_generated, with_inner_placement_work};
    use vectorcraft_render::effects::{evaluate_container, has_geometry, measuring_effects};

    if !matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) {
        return None;
    }
    if has_geometry(&n.appearance.effects) {
        let mut shown = n.clone();
        shown.visible = true;
        drop_unprinted_sublayers(&mut shown);
        let mut left = max_generated().saturating_mul(4);
        return with_inner_placement_work(&mut left, || (measuring_effects(|| evaluate_container(Some(d), &shown)), 0))?.0;
    }
    let clip = n.clipping_path_index();
    let mut out = None;
    for (i, c) in n.children().into_iter().flatten().enumerate().filter(|(i, c)| clip != Some(*i) && c.visible) {
        let Some(art) = with_container_effects(d, c) else { continue };
        let members = out.get_or_insert_with(|| n.clone()).children_mut();
        if let Some(member) = members.and_then(|members| members.get_mut(i)) {
            *member = Arc::new(art);
        }
    }
    out
}

/// Whether `layer` of `d` draws anything on an artboard.
fn has_output(d: &Document, layer: &Node, roles: &RoleTable) -> bool {
    let moved = with_container_effects(d, layer);
    let layer = moved.as_ref().unwrap_or(layer);
    let on_page = |b: Rect| d.artboards.iter().any(|a| b.x0 <= a.rect.x1 && b.x1 >= a.rect.x0 && b.y0 <= a.rect.y1 && b.y1 >= a.rect.y0);
    let (symbols, mut clips) = (d.symbol_boxes(), ClipBoxes::new());
    output_objects(layer).iter().any(|object| object.drawn_box(d, &symbols, roles, &mut clips).is_some_and(on_page))
}

/// The members of `n` that output draws. A blend draws its hidden members too. `doc` names the symbols
/// a Template Repeater places by name.
fn drawn_members<'a>(n: &'a Node, doc: Option<&Document>) -> Vec<&'a Arc<Node>> {
    match &n.kind {
        NodeKind::Blend { children, .. } => children.iter().collect(),
        NodeKind::Repeat(spec) => {
            let art = spec.drawn_art(doc);
            let drawn: HashSet<_> = art.iter().map(Arc::as_ptr).collect();
            spec.repeated().iter().filter(|c| drawn.contains(&Arc::as_ptr(c)) && c.visible && sublayer_prints(c)).collect()
        }
        _ => n.drawn_children().filter(|c| sublayer_prints(c)).collect(),
    }
}

/// The objects that `root` draws, a clipping path when it or a group around it has paint. With `live`,
/// the document of `root`, the members of live objects ([`is_live`]) are listed in their place, after
/// the object itself when it has paint of its own.
fn collect_output<'a>(root: &'a Node, live: Option<&Document>) -> Vec<OutputObject<'a>> {
    let mut out = vec![];
    let mut stack = vec![OutputObject { node: root, clipping: root.is_clipping_path(), clips: vec![], painters: vec![] }];
    while let Some(object) = stack.pop() {
        let node = object.node;
        if node.is_guide() || node.opacity <= 0.0 {
            continue;
        }
        if object.clipping {
            if draws_clip_paint(node) || !object.painters.is_empty() {
                out.push(object);
            }
        } else if matches!(node.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) || (live.is_some() && is_live(node)) {
            if live.is_some() && draws_appearance(node) {
                out.push(OutputObject { node, clipping: false, clips: object.clips.clone(), painters: object.painters.clone() });
            }
            let clip = node.clipping_path();
            // A group that still has geometry effects here makes too much art to measure
            // ([`with_container_effects`]), so its members are measured without them. The effects can move
            // them into a clipping path further out, or what this one shows onto an artboard, so then no
            // clipping path counts.
            let moved = vectorcraft_render::effects::has_geometry(&node.appearance.effects);
            let (around, mut painters) = (if moved { vec![] } else { object.clips }, object.painters);
            let mut clips = around.clone();
            clips.extend(clip.filter(|_| !moved).map(Arc::as_ref));
            if !is_live(node) && node.appearance.items.iter().any(item_draws) {
                painters.push(node);
            }
            stack.extend(drawn_members(node, live).into_iter().map(|c| {
                let clipping = c.is_clipping_path() || clip.is_some_and(|mask| Arc::ptr_eq(mask, c));
                // A clipping path doesn't clip its own paint, and takes that of the groups around it.
                let clips = if clipping { &around } else { &clips };
                let painters = if clipping || clip.is_none() { painters.clone() } else { vec![] };
                OutputObject { node: c, clipping, clips: clips.clone(), painters }
            }));
        } else if node.geometric_bounds().is_some() {
            out.push(object);
        }
    }
    out
}

/// The outermost sublayers of `layer` that are hidden, templates or do not print.
fn unprinted_sublayers(layer: &Node) -> Vec<NodeId> {
    let mut out = vec![];
    let mut stack = vec![layer];
    while let Some(node) = stack.pop() {
        for child in node.children().into_iter().flatten() {
            if child.is_layer() && (!child.visible || !sublayer_prints(child)) {
                out.push(child.id);
            } else if matches!(child.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) {
                stack.push(child);
            }
        }
    }
    out
}

/// The layer `value` names, or with none the only one of `ids`. `what` names the layer in errors.
fn choose(d: &Document, value: Option<&Value>, what: &str, ids: &[u64]) -> Result<NodeId> {
    let id = match (value, ids) {
        (Some(value), _) => value.as_u64().ok_or_else(|| bad(CMD, format!("`{what}` must be a layer id")))?,
        (None, [only]) => *only,
        (None, []) => return Err(bad(CMD, format!("no layer is known as the {what} layer: give its id in `{what}`"))),
        (None, _) => return Err(bad(CMD, format!("several layers can be the {what} layer: give the id of one in `{what}`"))),
    };
    let layer = d.layers.iter().find(|l| l.id.0 == id && can_export(l));
    layer.map(|l| l.id).ok_or_else(|| bad(CMD, format!("`{what}` must be a top-level layer that is not a template")))
}

/// The layers of `d` that a job uses besides the artwork.
struct Picked {
    cut: NodeId,
    marks: Option<NodeId>,
}

impl Picked {
    fn of(d: &Document, p: &Value, found: &Candidates) -> Result<Self> {
        if cutjob::has_nested_marks(d) {
            return Err(bad(CMD, cutjob::NESTED_MARKS));
        }
        let cut = choose(d, given(p, "cut"), "cut", &found.suggested_cut())?;
        let marks = match p.get("marks") {
            Some(Value::Null) => None,
            None if found.marks.is_empty() => None,
            value => Some(choose(d, value, "marks", &found.marks)?),
        };
        if marks == Some(cut) || found.marks.contains(&cut.0) {
            return Err(bad(CMD, "`cut` and `marks` must be separate layers: one with the lines to cut, one with the registration marks"));
        }
        if marks.is_some_and(|id| found.has_lines(id.0)) {
            return Err(bad(CMD, "the `marks` layer must not contain cut or fold lines"));
        }
        let picked = Self { cut, marks };
        let roles = RoleTable::of(d);
        if d.layers.iter().any(|l| picked.has(l) && !has_output(d, l, &roles)) {
            return Err(bad(CMD, "the cut layer and the registration layer must each hold visible objects on an artboard"));
        }
        Ok(picked)
    }

    fn has(&self, layer: &Node) -> bool {
        layer.id == self.cut || Some(layer.id) == self.marks
    }

    /// The document of the print file: the layers of `source` that print, without any cut or fold line,
    /// the marks, and the cut layer hidden and set not to print. An error when nothing but marks prints.
    fn print(&self, source: &Document, found: &Candidates) -> Result<Document> {
        let mut d = source.clone();
        let prints = |l: &Node| l.visible && can_export(l) && matches!(l.kind, NodeKind::Layer { printable: true, .. });
        d.layers.retain(|l| self.has(l) || (prints(l) && !found.marks.contains(&l.id.0)));
        d.drop_lookup_cache();
        let artwork = || d.layers.iter().filter(|l| !self.has(l));
        // A PDF with layers keeps the ones that do not show or print, so those sublayers are taken out.
        let sublayers: Vec<NodeId> = d.layers.iter().flat_map(|l| unprinted_sublayers(l)).collect();
        let roles = RoleTable::of(source);
        let lines = omitted_lines(source, artwork().map(Arc::as_ref), &roles)?;
        d.remove_many(&sublayers)?;
        for id in lines {
            if let Some(line) = d.node_mut(id) {
                line.visible = false;
            }
        }
        if !d.layers.iter().any(|l| !self.has(l) && has_output(&d, l, &roles)) {
            return Err(bad(
                CMD,
                "there is no artwork to print: put it on an artboard and on a visible layer that prints, apart from the cut lines and the marks",
            ));
        }
        self.show(&mut d, false);
        Ok(d)
    }

    /// The document of the cut file: the cut layer and the marks of `source`.
    fn cut(&self, source: &Document) -> Result<Document> {
        let mut d = source.clone();
        d.layers.retain(|l| self.has(l));
        self.show(&mut d, true);
        let sublayers: Vec<NodeId> = d.layers.iter().flat_map(|l| unprinted_sublayers(l)).collect();
        d.remove_many(&sublayers)?;
        Ok(d)
    }

    /// Makes the marks layer of `d` visible and printing, and the cut layer too when `cut` is set, else
    /// neither.
    fn show(&self, d: &mut Document, cut: bool) {
        for layer in d.layers.iter_mut().filter(|l| self.has(l)) {
            let layer = Arc::make_mut(layer);
            let shown = cut || layer.id != self.cut;
            layer.visible = shown;
            if let NodeKind::Layer { printable, .. } = &mut layer.kind {
                *printable = shown;
            }
        }
        d.drop_lookup_cache();
    }

    /// A warning for each layer of `d` whose lines or marks are in neither file.
    fn left_out(&self, d: &Document, found: &Candidates) -> Vec<String> {
        let left = d.layers.iter().filter(|l| !self.has(l)).filter_map(|l| {
            let what = if found.has_lines(l.id.0) {
                "objects with cut or fold lines"
            } else if self.marks.is_some() && found.marks.contains(&l.id.0) {
                "registration marks"
            } else {
                return None;
            };
            Some(format!("The {what} on layer \"{}\" (id {}) are in neither file.", l.name.as_deref().unwrap_or("Layer"), l.id.0))
        });
        left.collect()
    }
}

/// The objects of the layers `artwork` of `d` that draw lines with a role, which the print file leaves
/// out. An error when one of them is made from artwork too.
fn omitted_lines<'a>(d: &Document, artwork: impl Iterator<Item = &'a Node>, roles: &RoleTable) -> Result<Vec<NodeId>> {
    let mut lines = vec![];
    for layer in artwork {
        for object in output_objects(layer) {
            let contents = object.contents(d, roles);
            if contents.role.is_none() {
                continue;
            }
            if contents.artwork {
                let name = layer.name.as_deref().unwrap_or("Layer");
                let id = object.node.id.0;
                return Err(bad(
                    CMD,
                    format!("Object {id} on layer {name:?} mixes cut or fold lines with other artwork. Put them in separate objects."),
                ));
            }
            lines.push(object.node.id);
        }
    }
    Ok(lines)
}

/// The files `p` names: the print file, then the cut file. This reads only the params.
pub(super) fn files(p: &Value) -> Result<[PathBuf; 2]> {
    let folder = text_param(p, "folder", CMD)?.filter(|s| !s.trim().is_empty()).ok_or_else(|| bad(CMD, "missing `folder`"))?;
    let folder = Path::new(folder);
    if !folder.is_absolute() {
        return Err(bad(CMD, "`folder` must be an absolute folder path"));
    }
    let name = text_param(p, "name", CMD)?.unwrap_or_default();
    if name.chars().any(char::is_control) {
        return Err(bad(CMD, "`name` must not contain control characters"));
    }
    let name = name.trim();
    let name = name.strip_suffix(".pdf").unwrap_or(name);
    let print = text_param(p, "printSuffix", CMD)?.unwrap_or("_print");
    let cut = text_param(p, "cutSuffix", CMD)?.unwrap_or("_cut");
    if [name, print, cut].iter().any(|part| part.trim().is_empty()) {
        return Err(bad(CMD, "`name`, `printSuffix` and `cutSuffix` must not be empty"));
    }
    // Lower case and then upper case: some letters have two lower-case forms.
    let normalized = |suffix: &str| suffix.nfc().collect::<String>().to_lowercase().to_uppercase();
    if normalized(print) == normalized(cut) {
        return Err(bad(CMD, "`printSuffix` and `cutSuffix` must differ after case and Unicode normalization"));
    }
    let file = |suffix: &str| -> Result<PathBuf> {
        let file = format!("{name}{suffix}.pdf");
        if file.chars().any(char::is_control) || fileio::safe_file_name(&file) != file {
            return Err(bad(CMD, format!("{file:?} can't be a file name on every system: leave out / \\ : * ? \" < > | and device names")));
        }
        Ok(folder.join(file))
    };
    Ok([file(print)?, file(cut)?])
}

/// The paths of the print file and the cut file `p` names, neither of which exists.
fn paths(p: &Value) -> Result<(String, String)> {
    let path = |target: &Path| -> Result<String> {
        let path = target.to_str().ok_or_else(|| bad(CMD, "`folder` must be Unicode text"))?;
        // The web app writes no files ([`export`]).
        #[cfg(not(target_arch = "wasm32"))]
        {
            fileio::may_write(path)?;
            match target.symlink_metadata() {
                Ok(_) => return Err(EngineError::Other(format!("{path} already exists: choose another name, suffix or folder"))),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(EngineError::Other(format!("{path}: {e}"))),
            }
        }
        Ok(path.to_string())
    };
    let [print, cut] = files(p)?;
    Ok((path(&print)?, path(&cut)?))
}

fn export(s: &mut Session, p: &Value) -> Result<Value> {
    if cfg!(target_arch = "wasm32") {
        return Err(bad(CMD, "the web app can't write files into a folder"));
    }
    let _output = vectorcraft_doc::placed_document::OutputReads::begin();
    let st = s.doc()?;
    let (print, cut) = paths(p)?;
    let source: Cow<'_, Document> = st.doc.without_edit_modes();
    let found = candidates(&source);
    let picked = Picked::of(&source, p, &found)?;
    // The background colors of the artboards are printed, not cut.
    let encode = |d: &Document, print: bool| {
        let settings = json!({
            "compatibility": "1.6", "createLayers": print, "preserveEditing": false, "includeNonPrinting": false, "includeArtboardFill": print,
        });
        fileio::check_linked_scripts(CMD, "pdf", st, &settings)?;
        fileio::check_linked_images(CMD, "pdf", st, d, &settings)?;
        fileio::pdf::encode_with_base(CMD, d, &settings, LinkBase::of(st))
    };
    // Both are encoded before either is written.
    let (print_bytes, mut notes) = encode(&picked.print(&source, &found)?, true)?;
    let (cut_bytes, cut_notes) = encode(&picked.cut(&source)?, false)?;
    notes.extend(cut_notes);
    let mut warnings = picked.left_out(&source, &found);
    for text in fileio::note_texts(&notes) {
        if !warnings.contains(&text) {
            warnings.push(text);
        }
    }
    if let Some(folder) = Path::new(&print).parent().and_then(Path::to_str) {
        fileio::create_dir(folder)?;
    }
    fileio::write_new_file(&print, &print_bytes)?;
    if let Err(e) = fileio::write_new_file(&cut, &cut_bytes) {
        return Err(EngineError::Other(format!("the print PDF was saved as {print}, but the cut PDF was not: {e}")));
    }
    Ok(json!({"print": print, "cut": cut, "warnings": warnings}))
}

#[cfg(test)]
#[cfg(not(target_arch = "wasm32"))]
mod tests {
    use super::*;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::FillLayer;
    use vectorcraft_testkit::TempDir;

    /// A layer named `name` with one rectangle at `x` that carries `role`; its id.
    fn add_lines(s: &mut Session, name: &str, role: &str, x: f64) -> Value {
        let layer = s.execute("layer.new", &json!({"name": name, "top": true})).unwrap()["id"].clone();
        let id = s.execute("shape.rectangle", &json!({"x": x, "y": 200, "width": 72, "height": 40})).unwrap()["id"].clone();
        s.execute("addon.packaging.setRole", &json!({"ids": [id], "role": role})).unwrap();
        layer
    }

    /// Artwork at x 120 on the first layer.
    fn artwork() -> Session {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 120, "y": 100, "width": 60, "height": 30})).unwrap();
        s
    }

    /// [`artwork`], cut lines at x 320 on the layer Knife, and registration marks.
    fn job() -> Session {
        let mut s = artwork();
        add_lines(&mut s, "Knife", "cut", 320.0);
        s.execute("cut.marks", &json!({})).unwrap();
        s
    }

    /// Exports `s` to `dir` as Panel with `more` params → the reply and the two files.
    fn pair(s: &mut Session, dir: &TempDir, more: Value) -> (Value, Vec<u8>, Vec<u8>) {
        let mut p = json!({"folder": dir.to_string_lossy(), "name": "Panel"});
        for (k, v) in more.as_object().unwrap() {
            p[k] = v.clone();
        }
        let reply = s.execute(CMD, &p).unwrap();
        let read = |key: &str| std::fs::read(reply[key].as_str().unwrap()).unwrap();
        let (print, cut) = (read("print"), read("cut"));
        (reply, print, cut)
    }

    /// The error of a job that must fail, which leaves no file in the folder.
    fn refused(s: &mut Session, more: Value) -> String {
        let dir = TempDir::new("paired-refused");
        let mut p = json!({"folder": dir.to_string_lossy(), "name": "Panel"});
        for (k, v) in more.as_object().unwrap() {
            p[k] = v.clone();
        }
        let e = s.execute(CMD, &p).unwrap_err().to_string();
        assert_eq!(std::fs::read_dir(dir.as_path()).unwrap().count(), 0, "{e}");
        e
    }

    /// The boxes of the paths of `doc`, on its visible layers only with `visible`.
    fn boxes(mut doc: Document, visible: bool) -> Vec<craft_geom::Rect> {
        doc.layers.retain(|l| l.visible || !visible);
        let mut out = vec![];
        doc.walk(|n| {
            if !n.is_clipping_path()
                && let NodeKind::Path { path, .. } = &n.kind
            {
                out.extend(path.bounds());
            }
        });
        out
    }

    /// Whether a path that shows in the PDF starts at `x`.
    fn shows(pdf: &[u8], x: f64) -> bool {
        starts_at(&boxes(vectorcraft_pdf::import(pdf).unwrap(), true), x)
    }

    fn starts_at(boxes: &[craft_geom::Rect], x: f64) -> bool {
        boxes.iter().any(|r| (r.x0 - x).abs() < 0.01)
    }

    #[test]
    fn both_files_have_the_same_pages_and_marks_and_only_the_print_file_hides_the_cut_lines() {
        let mut s = job();
        let original = Arc::clone(&s.doc().unwrap().doc);
        let dir = TempDir::new("paired-pdf");
        let (reply, print, cut) = pair(&mut s, &dir, json!({}));
        assert_eq!(reply["print"].as_str(), dir.join("Panel_print.pdf").to_str());
        assert_eq!(reply["cut"].as_str(), dir.join("Panel_cut.pdf").to_str());
        assert!(Arc::ptr_eq(&original, &s.doc().unwrap().doc), "the document did not change");
        assert_eq!(s.journal.last().map(|(id, _)| id.as_str()), Some(CMD), "an action can record the export");
        let page = |bytes: &[u8]| vectorcraft_pdf::info(bytes, None).unwrap().pages[0].boxes.clone();
        assert!(!page(&print).is_empty());
        assert_eq!(page(&print), page(&cut));
        for file in [&print, &cut] {
            assert!(!String::from_utf8_lossy(file).contains("/EmbeddedFiles"), "no editing data");
        }
        let reopened = vectorcraft_pdf::import(&print).unwrap();
        let knife = reopened.layers.iter().find(|l| l.name.as_deref() == Some("Knife")).unwrap();
        assert!(!knife.visible);
        assert!(matches!(knife.kind, NodeKind::Layer { printable: false, .. }));
        assert!(starts_at(&boxes(reopened, false), 320.0), "the lines are in the hidden layer");
        assert!(shows(&print, 120.0) && !shows(&print, 320.0));
        // Every path of the cut file, hidden ones too.
        let lines = boxes(vectorcraft_pdf::import(&cut).unwrap(), false);
        assert!(starts_at(&lines, 320.0) && !starts_at(&lines, 120.0), "{lines:?}");
        let marks = |v: Vec<craft_geom::Rect>| v.into_iter().filter(|r| r.x1 < 100.0 || r.x0 > 700.0).collect::<Vec<_>>();
        let printed = marks(boxes(vectorcraft_pdf::import(&print).unwrap(), true));
        assert!(printed.len() >= 3, "{printed:?}");
        assert_eq!(printed, marks(lines));
    }

    #[test]
    fn a_name_that_is_taken_or_not_portable_leaves_no_file() {
        let mut s = job();
        let dir = TempDir::new("paired-collision");
        let taken = dir.join("Panel_corte.pdf");
        std::fs::write(&taken, b"previous").unwrap();
        s.execute(CMD, &json!({"folder": dir.to_string_lossy(), "name": "Panel", "cutSuffix": "_corte"})).unwrap_err();
        assert!(!dir.join("Panel_print.pdf").exists());
        assert_eq!(std::fs::read(taken).unwrap(), b"previous");
        for more in [
            json!({"cutSuffix": "_PRINT"}),
            json!({"printSuffix": "_caf\u{e9}", "cutSuffix": "_cafe\u{301}"}),
            json!({"printSuffix": "_\u{3c3}", "cutSuffix": "_\u{3c2}"}),
            json!({"cutSuffix": "/other"}),
            json!({"cutSuffix": " "}),
            json!({"name": ""}),
            json!({"name": "CON", "printSuffix": ".a"}),
        ] {
            refused(&mut s, more);
        }
        assert!(refused(&mut s, json!({"name": "\tPanel\n"})).contains("control characters"));
    }

    /// A dangling link at the cut file name prevents the print write.
    #[cfg(unix)]
    #[test]
    fn a_dangling_destination_link_prevents_both_writes() {
        let mut s = job();
        let dir = TempDir::new("paired-dangling-link");
        let cut = dir.join("Panel_cut.pdf");
        let missing = dir.join("missing.pdf");
        std::os::unix::fs::symlink(&missing, &cut).unwrap();
        let error = s.execute(CMD, &json!({"folder": dir.to_string_lossy(), "name": "Panel"})).unwrap_err().to_string();
        assert!(error.contains("Panel_cut.pdf") && error.contains("already exists"), "{error}");
        assert!(!dir.join("Panel_print.pdf").exists() && !missing.exists());
        assert_eq!(std::fs::read_link(cut).unwrap(), missing);
    }

    /// A write veto triggered after the print file appears preserves that file.
    #[test]
    fn the_second_write_can_fail_after_the_first_is_saved() {
        let mut s = job();
        let dir = TempDir::new("paired-second-write");
        let print = dir.join("Panel_print.pdf");
        let saved = print.clone();
        let guard = std::rc::Rc::new(
            move |path: &Path| {
                if path.ends_with("Panel_cut.pdf") && saved.is_file() { Err("cut write refused".to_owned()) } else { Ok(()) }
            },
        );
        let error = crate::file_access::with_write_guard(guard, || s.execute(CMD, &json!({"folder": dir.to_string_lossy(), "name": "Panel"})))
            .unwrap_err()
            .to_string();
        assert!(error.contains(print.to_str().unwrap()) && error.contains("cut write refused"), "{error}");
        assert!(std::fs::read(print).unwrap().starts_with(b"%PDF-"));
        assert!(!dir.join("Panel_cut.pdf").exists());
    }

    /// Invalid layer and folder parameters leave the output directory empty.
    #[test]
    fn invalid_layers_and_folders_are_refused() {
        let mut s = job();
        let cut = candidates(&s.doc().unwrap().doc).cut[0];
        assert!(refused(&mut s, json!({"cut": cut, "marks": cut})).contains("must be separate layers"));
        assert!(refused(&mut s, json!({"cut": "invalid"})).contains("`cut` must be a layer id"));
        assert!(refused(&mut s, json!({"folder": "relative"})).contains("must be an absolute folder path"));
        let dir = TempDir::new("paired-missing-folder");
        let missing = dir.join("missing");
        s.execute(CMD, &json!({"folder": missing, "name": "Panel", "cut": "invalid"})).unwrap_err();
        assert!(!missing.exists(), "a refused export makes no folder");
        s.execute(CMD, &json!({"folder": missing, "name": "Panel"})).unwrap();
        assert!(missing.join("Panel_cut.pdf").is_file());
    }

    /// The background color of an artboard is in the print file only.
    #[test]
    fn the_cut_file_leaves_out_artboard_backgrounds() {
        let mut s = job();
        s.edit("Color the artboard", |d, _| {
            d.artboards[0].color = Some(Color::BLACK);
            Ok(())
        })
        .unwrap();
        let dir = TempDir::new("paired-background");
        let (_, print, cut) = pair(&mut s, &dir, json!({}));
        let filled = |pdf: &[u8]| boxes(vectorcraft_pdf::import(pdf).unwrap(), false).iter().any(|r| r.width() > 799.0);
        assert!(filled(&print) && !filled(&cut));
    }

    /// A cut layer whose lines are all beside the artboards would give a file without lines.
    #[test]
    fn lines_beside_every_artboard_are_refused() {
        let mut s = artwork();
        add_lines(&mut s, "Knife", "cut", 2000.0);
        assert!(refused(&mut s, json!({})).contains("on an artboard"));
        s.execute("artboard.new", &json!({"x": 1900, "y": 0, "width": 400, "height": 600})).unwrap();
        let dir = TempDir::new("paired-second-artboard");
        let (_, print, cut) = pair(&mut s, &dir, json!({}));
        let sizes = |pdf: &[u8]| vectorcraft_pdf::info(pdf, None).unwrap().pages.iter().map(|p| p.boxes.clone()).collect::<Vec<_>>();
        assert_eq!(sizes(&print).len(), 2);
        assert_eq!(sizes(&print), sizes(&cut));
    }

    /// Of two layers with marks, the caller names one, and a warning tells of the other.
    #[test]
    fn two_marks_layers_need_a_choice() {
        let mut s = job();
        let marks = candidates(&s.doc().unwrap().doc).marks[0];
        s.execute("layer.duplicate", &json!({"id": marks})).unwrap();
        assert_eq!(candidates(&s.doc().unwrap().doc).marks.len(), 2);
        assert!(refused(&mut s, json!({})).contains("several layers can be the marks layer"));
        let dir = TempDir::new("paired-two-marks");
        let (reply, ..) = pair(&mut s, &dir, json!({"marks": marks}));
        let warnings = reply["warnings"].as_array().unwrap();
        assert_eq!(warnings.iter().filter(|w| w.as_str().unwrap().contains("registration marks")).count(), 1, "{warnings:?}");
    }

    /// Explicitly omitting marks removes generated marks from both PDFs.
    #[test]
    fn null_marks_excludes_generated_marks_from_both_files() {
        let mut s = job();
        let dir = TempDir::new("paired-no-marks");
        let (reply, print, cut) = pair(&mut s, &dir, json!({"marks": null, "name": "  Panel.pdf  "}));
        assert_eq!(reply["print"].as_str(), dir.join("Panel_print.pdf").to_str());
        for file in [&print, &cut] {
            let paths = boxes(vectorcraft_pdf::import(file).unwrap(), false);
            assert!(!paths.is_empty() && paths.iter().all(|r| r.x0 > 100.0 && r.x1 < 700.0), "{paths:?}");
        }
    }

    /// A generated marks layer with a role stroke stays a marks candidate and is refused.
    #[test]
    fn role_lines_on_generated_marks_are_rejected_as_marks() {
        let mut s = job();
        let found = candidates(&s.doc().unwrap().doc);
        let (marks, knife) = (found.marks[0], found.cut[0]);
        s.execute("layer.setProps", &json!({"id": marks, "locked": false})).unwrap();
        let layer = s.doc().unwrap().doc.node(NodeId(marks)).unwrap();
        let ids: Vec<_> = layer.children().unwrap().iter().map(|mark| mark.id.0).collect();
        s.execute("addon.packaging.setRole", &json!({"ids": ids, "role": "cut"})).unwrap();
        let found = candidates(&s.doc().unwrap().doc);
        assert_eq!(found.marks, [marks]);
        assert!(found.has_lines(marks));
        assert_eq!(found.suggested_cut(), [knife]);
        assert!(refused(&mut s, json!({})).contains("`marks` layer must not contain cut or fold lines"));
    }

    /// The cut and marks layers keep only sublayers that show and print.
    #[test]
    fn both_files_drop_unprinted_sublayers_of_cut_and_marks() {
        let mut s = job();
        let found = candidates(&s.doc().unwrap().doc);
        let (knife, marks) = (found.cut[0], found.marks[0]);
        s.execute("layer.setProps", &json!({"id": marks, "locked": false})).unwrap();
        for (parent, start) in [(knife, 400), (marks, 500)] {
            for (i, props) in [json!({"visible": false}), json!({"template": true}), json!({"printable": false})].into_iter().enumerate() {
                let id = s.execute("layer.newSublayer", &json!({"parent": parent})).unwrap()["id"].clone();
                let x = start + i * 30;
                s.execute("shape.rectangle", &json!({"x": x, "y": 250, "width": 20, "height": 20})).unwrap();
                let mut props = props;
                props["id"] = id;
                s.execute("layer.setProps", &props).unwrap();
            }
        }
        let dir = TempDir::new("paired-unprinted-sublayers");
        let (_, print, cut) = pair(&mut s, &dir, json!({}));
        for file in [&print, &cut] {
            let paths = boxes(vectorcraft_pdf::import(file).unwrap(), false);
            assert!([400., 430., 460., 500., 530., 560.].into_iter().all(|x| !starts_at(&paths, x)), "{paths:?}");
        }
    }

    /// A Repeater of role strokes stays a cut candidate with a painted boundary.
    #[test]
    fn a_painted_repeater_boundary_is_not_printing_artwork() {
        let mut s = artwork();
        let knife = add_lines(&mut s, "Repeater", "cut", 320.0).as_u64().unwrap();
        let line = s.doc().unwrap().doc.node(NodeId(knife)).unwrap().children().unwrap()[0].id.0;
        let boundary = s.execute("shape.rectangle", &json!({"x": 300, "y": 180, "width": 200, "height": 180})).unwrap()["id"].as_u64().unwrap();
        s.edit("Paint boundary", |d, _| {
            d.node_mut(NodeId(boundary)).unwrap().appearance.set_fill(Paint::solid(Color::BLACK));
            Ok(())
        })
        .unwrap();
        s.execute("object.repeater.make", &json!({"ids": [line, boundary], "boundary": boundary})).unwrap();
        assert_eq!(candidates(&s.doc().unwrap().doc).suggested_cut(), [knife]);
        let dir = TempDir::new("paired-repeater");
        pair(&mut s, &dir, json!({}));
    }

    /// Unpainted paths cannot satisfy the output guards or disqualify a cut candidate.
    #[test]
    fn unpainted_paths_do_not_count_as_output() {
        let mut s = artwork();
        let art = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
        let knife = add_lines(&mut s, "Knife", "cut", 320.0).as_u64().unwrap();
        let line = s.doc().unwrap().doc.node(NodeId(knife)).unwrap().children().unwrap()[0].id;
        let plain = s.execute("shape.rectangle", &json!({"x": 420, "y": 200, "width": 60, "height": 30})).unwrap()["id"].as_u64().unwrap();
        let clear = |s: &mut Session, ids: &[NodeId]| {
            s.edit("Clear paint", |d, _| {
                for &id in ids {
                    d.node_mut(id).unwrap().appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
                }
                Ok(())
            })
            .unwrap();
        };
        clear(&mut s, &[art, NodeId(plain)]);
        assert_eq!(candidates(&s.doc().unwrap().doc).suggested_cut(), [knife]);
        assert!(refused(&mut s, json!({})).contains("no artwork to print"));
        clear(&mut s, &[line]);
        assert!(refused(&mut s, json!({"cut": knife})).contains("must each hold visible objects"));
    }

    /// The first object on layer `layer`.
    fn first_on(s: &Session, layer: u64) -> NodeId {
        s.doc().unwrap().doc.node(NodeId(layer)).unwrap().children().unwrap()[0].id
    }

    /// A line beside the artboard whose stroke reaches onto it is on the artboard.
    #[test]
    fn a_stroke_that_reaches_onto_the_artboard_is_output() {
        let mut s = artwork();
        // From x -73 to -1.
        let knife = add_lines(&mut s, "Knife", "cut", -73.0).as_u64().unwrap();
        let line = first_on(&s, knife);
        let widen = |s: &mut Session, width: f64| {
            s.edit("Stroke weight", |d, _| {
                d.node_mut(line).unwrap().appearance.stroke_mut().unwrap().width = width;
                Ok(())
            })
            .unwrap();
        };
        widen(&mut s, 1.0);
        assert!(refused(&mut s, json!({})).contains("must each hold visible objects"));
        // A wide row at 0% opacity below it draws nothing there.
        s.edit("Add a clear stroke", |d, _| {
            let look = &mut d.node_mut(line).unwrap().appearance;
            let mut clear = look.stroke().unwrap().clone();
            (clear.width, clear.opacity) = (40.0, 0.0);
            look.items.insert(0, AppearanceItem::Stroke(clear));
            Ok(())
        })
        .unwrap();
        assert!(refused(&mut s, json!({})).contains("must each hold visible objects"));
        widen(&mut s, 4.0);
        let dir = TempDir::new("paired-stroke-reach");
        let (_, _, cut) = pair(&mut s, &dir, json!({}));
        assert!(shows(&cut, -73.0));
    }

    /// Lines on an artboard that a clipping path beside every artboard hides are not on it.
    #[test]
    fn lines_that_a_clipping_path_hides_are_not_output() {
        // Where the lines and the clipping path are, what a Transform effect then moves and how far, and
        // where the lines are in the cut file.
        for (from, x, moved, at) in [
            (320.0, 300, None, 320.0),
            (320.0, 2000, Some(("mask", -1700)), 320.0),
            (320.0, 500, Some(("line", 200)), 520.0),
            // Lines from 780 to 852, shown past the artboard, which ends at 800.
            (780.0, 810, Some(("group", -300)), 480.0),
        ] {
            let mut s = artwork();
            let knife = add_lines(&mut s, "Knife", "cut", from).as_u64().unwrap();
            let line = first_on(&s, knife);
            let mask = s.execute("shape.rectangle", &json!({"x": x, "y": 180, "width": 200, "height": 100})).unwrap()["id"].as_u64().unwrap();
            s.execute("select.set", &json!({"ids": [line.0, mask]})).unwrap();
            s.execute("object.clippingMask.make", &json!({})).unwrap();
            if let Some((what, by)) = moved {
                assert!(refused(&mut s, json!({"cut": knife})).contains("must each hold visible objects"));
                s.edit("Move by an effect", |d, _| {
                    let onto = vectorcraft_render::effects::new_effect("distort.transform", &json!({"moveH": by})).unwrap();
                    let id = match what {
                        "mask" => NodeId(mask),
                        "line" => line,
                        _ => d.node(NodeId(knife)).unwrap().children().unwrap()[0].id,
                    };
                    d.node_mut(id).unwrap().appearance.effects.push(onto);
                    Ok(())
                })
                .unwrap();
            }
            let dir = TempDir::new("paired-clipped-lines");
            let (_, _, cut) = pair(&mut s, &dir, json!({"cut": knife}));
            assert!(shows(&cut, at), "{moved:?}");
        }
    }

    /// Lines count where the effects on them and then those of the group or layer around them put them.
    #[test]
    fn lines_count_where_the_effects_around_them_put_them() {
        for (on_layer, line_by, around_by, output) in
            [(false, 2000, -2000, true), (true, 2000, -2000, true), (false, 0, 2000, false), (true, 0, 2000, false)]
        {
            let mut s = artwork();
            let knife = add_lines(&mut s, "Knife", "cut", 320.0).as_u64().unwrap();
            let line = first_on(&s, knife);
            let around = if on_layer {
                NodeId(knife)
            } else {
                s.execute("select.set", &json!({"ids": [line.0]})).unwrap();
                s.execute("object.group", &json!({})).unwrap();
                first_on(&s, knife)
            };
            s.edit("Move by effects", |d, _| {
                for (id, by) in [(line, line_by), (around, around_by)] {
                    let effect = vectorcraft_render::effects::new_effect("distort.transform", &json!({"moveH": by})).unwrap();
                    d.node_mut(id).unwrap().appearance.effects.push(effect);
                }
                Ok(())
            })
            .unwrap();
            let case = format!("on the layer: {on_layer}, by {line_by} and {around_by}");
            if output {
                let dir = TempDir::new("paired-effects-around");
                let (_, _, cut) = pair(&mut s, &dir, json!({"cut": knife}));
                assert!(shows(&cut, 320.0), "{case}");
            } else {
                assert!(refused(&mut s, json!({"cut": knife})).contains("must each hold visible objects"), "{case}");
            }
        }
    }

    /// The fill of a clip group draws in the area of its clipping path, wherever the clipped art is.
    #[test]
    fn the_own_paint_of_a_clip_group_is_artwork_where_its_clipping_path_is() {
        for (x, printed) in [(110, true), (2000, false)] {
            let mut s = artwork();
            let layer = s.doc().unwrap().doc.layers[0].id;
            let art = first_on(&s, layer.0);
            let mask = s.execute("shape.rectangle", &json!({"x": x, "y": 90, "width": 100, "height": 60})).unwrap()["id"].as_u64().unwrap();
            s.execute("select.set", &json!({"ids": [art.0, mask]})).unwrap();
            s.execute("object.clippingMask.make", &json!({})).unwrap();
            let group = first_on(&s, layer.0);
            s.edit("Paint the group", |d, _| {
                d.node_mut(art).unwrap().appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
                d.node_mut(group).unwrap().appearance.items = vec![AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK)))];
                Ok(())
            })
            .unwrap();
            add_lines(&mut s, "Knife", "cut", 320.0);
            if printed {
                let dir = TempDir::new("paired-clip-group-paint");
                let (_, print, _) = pair(&mut s, &dir, json!({}));
                assert!(shows(&print, f64::from(x)));
            } else {
                assert!(refused(&mut s, json!({})).contains("no artwork to print"));
            }
        }
    }

    /// The fill of a group or a layer draws in its members without paint, so they are artwork to print.
    #[test]
    fn the_own_paint_of_a_group_or_layer_is_artwork() {
        for in_group in [true, false] {
            let mut s = artwork();
            let layer = s.doc().unwrap().doc.layers[0].id;
            let art = first_on(&s, layer.0);
            let container = if in_group {
                s.execute("select.set", &json!({"ids": [art.0]})).unwrap();
                s.execute("object.group", &json!({})).unwrap();
                first_on(&s, layer.0)
            } else {
                layer
            };
            add_lines(&mut s, "Knife", "cut", 320.0);
            let paint = |s: &mut Session, opacity: f32| {
                s.edit("Paint the container", |d, _| {
                    d.node_mut(art).unwrap().appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
                    let fill = FillLayer { opacity, ..FillLayer::new(Paint::solid(Color::BLACK)) };
                    d.node_mut(container).unwrap().appearance.items = vec![AppearanceItem::Fill(fill)];
                    Ok(())
                })
                .unwrap();
            };
            paint(&mut s, 0.0);
            assert!(refused(&mut s, json!({})).contains("no artwork to print"), "in a group: {in_group}");
            paint(&mut s, 1.0);
            let dir = TempDir::new("paired-container-paint");
            let (_, print, _) = pair(&mut s, &dir, json!({}));
            assert!(shows(&print, 120.0), "in a group: {in_group}");
        }
    }

    #[test]
    fn lines_of_a_layer_that_is_not_the_cut_layer_are_in_neither_file_with_a_warning() {
        let mut s = job();
        let other = add_lines(&mut s, "Second Knife", "cut", 520.0);
        refused(&mut s, json!({}));
        let cut = candidates(&s.doc().unwrap().doc).cut[0];
        assert_ne!(json!(cut), other);
        let dir = TempDir::new("paired-choice");
        let (reply, print, cut) = pair(&mut s, &dir, json!({"cut": cut, "printSuffix": "-art", "cutSuffix": "_corte"}));
        assert_eq!(reply["print"].as_str(), dir.join("Panel-art.pdf").to_str());
        for (file, x) in [(&print, 320.0), (&print, 520.0), (&cut, 520.0)] {
            assert!(!shows(file, x), "{x}");
        }
        assert!(shows(&cut, 320.0));
        let warnings = reply["warnings"].as_array().unwrap();
        assert!(warnings.iter().any(|w| w.as_str().unwrap().contains("objects with cut or fold lines on layer \"Second Knife\"")), "{warnings:?}");
    }

    #[test]
    fn a_fold_line_does_not_print_and_the_artwork_on_its_layer_does() {
        let mut s = artwork();
        let line = s.execute("shape.rectangle", &json!({"x": 420, "y": 200, "width": 72, "height": 40})).unwrap()["id"].clone();
        s.execute("addon.packaging.setRole", &json!({"ids": [line], "role": "crease"})).unwrap();
        // Lines on a sublayer that does not print are not in the PDF as a layer that can be shown.
        let art = s.doc().unwrap().doc.layers[0].id.0;
        s.execute("layer.newSublayer", &json!({"parent": art, "name": "Old Lines", "printable": false})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 520, "y": 200, "width": 72, "height": 40})).unwrap();
        add_lines(&mut s, "Knife", "cut", 320.0);
        let dir = TempDir::new("paired-fold");
        let (_, print, cut) = pair(&mut s, &dir, json!({}));
        assert!(!starts_at(&boxes(vectorcraft_pdf::import(&print).unwrap(), false), 520.0));
        assert!(shows(&print, 120.0) && !shows(&print, 420.0) && !shows(&print, 320.0));
        assert!(shows(&cut, 320.0) && !shows(&cut, 420.0));
    }

    #[test]
    fn a_blend_of_cut_lines_does_not_print() {
        let mut s = artwork();
        let line = |s: &mut Session, y: f64| {
            let id = s.execute("shape.rectangle", &json!({"x": 420, "y": y, "width": 72, "height": 20})).unwrap()["id"].clone();
            s.execute("addon.packaging.setRole", &json!({"ids": [id], "role": "cut"})).unwrap();
            id
        };
        let ends = [line(&mut s, 200.0), line(&mut s, 400.0)];
        s.execute("select.set", &json!({"ids": ends})).unwrap();
        let blend = s.execute("object.blend.make", &json!({})).unwrap()["id"].as_u64().unwrap();
        add_lines(&mut s, "Knife", "cut", 320.0);
        let dir = TempDir::new("paired-blend");
        let (_, print, _) = pair(&mut s, &dir, json!({}));
        assert!(shows(&print, 120.0) && !shows(&print, 420.0));
        // Crop Marks on the blend itself are artwork.
        s.edit("Add crop marks", |d, _| {
            let marks = vectorcraft_doc::Effect { id: "cropMarks".into(), params: json!({}), visible: true };
            d.node_mut(NodeId(blend)).unwrap().appearance.effects.push(marks);
            Ok(())
        })
        .unwrap();
        assert!(refused(&mut s, json!({})).contains(&format!("Object {blend} on layer")));
    }

    /// A Template Repeater does not draw a source that shares no name with an area, so a role on that
    /// source does not mix lines with the artwork the Repeater draws.
    #[test]
    fn an_undrawn_template_source_with_a_role_does_not_stop_the_export() {
        let mut s = artwork();
        let mut rect = |x: f64, name: &str| {
            let id = s.execute("shape.rectangle", &json!({"x": x, "y": 200, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
            s.edit("Name", |d, _| {
                d.node_mut(NodeId(id)).unwrap().name = Some(name.into());
                Ok(())
            })
            .unwrap();
            id
        };
        let [boundary, tile, unused, area] =
            [(420.0, "Boundary"), (460.0, "Tile"), (500.0, "Unused"), (540.0, "Tile")].map(|(x, name)| rect(x, name));
        s.execute("addon.packaging.setRole", &json!({"ids": [unused], "role": "cut"})).unwrap();
        let template = s.execute("object.group", &json!({"ids": [area]})).unwrap()["id"].as_u64().unwrap();
        let params = json!({
            "ids": [boundary, tile, unused, template], "boundary": boundary, "geometry": "template", "templateId": template, "clipped": false,
        });
        let repeater = s.execute("object.repeater.make", &params).unwrap()["id"].as_u64().unwrap();
        let d = &s.doc().unwrap().doc;
        let NodeKind::Repeat(spec) = &d.node(NodeId(repeater)).unwrap().kind else { panic!("a Repeater") };
        let ids = |art: &[Arc<Node>]| art.iter().map(|n| n.id.0).collect::<Vec<_>>();
        assert!(ids(spec.repeated()).contains(&unused) && !ids(&spec.drawn_art(Some(d))).contains(&unused));
        assert!(!candidates(d).has_lines(d.layers[0].id.0));
        add_lines(&mut s, "Knife", "cut", 320.0);
        let dir = TempDir::new("paired-template");
        let (reply, ..) = pair(&mut s, &dir, json!({}));
        assert_eq!(reply["warnings"], json!([]), "{reply}");
    }

    #[test]
    fn a_blend_of_lines_and_artwork_must_be_separated() {
        let mut s = artwork();
        let mixed = add_lines(&mut s, "Mixed", "cut", 420.0).as_u64().unwrap();
        let line = s.doc().unwrap().doc.node(NodeId(mixed)).unwrap().children().unwrap()[0].id.0;
        let art = s.execute("shape.rectangle", &json!({"x": 420, "y": 400, "width": 72, "height": 40})).unwrap()["id"].clone();
        s.execute("object.blend.make", &json!({"ids": [line, art]})).unwrap();
        let knife = add_lines(&mut s, "Knife", "cut", 320.0).as_u64().unwrap();
        let found = candidates(&s.doc().unwrap().doc);
        assert!(found.has_lines(mixed));
        assert_eq!(found.suggested_cut(), vec![knife]);
        let error = refused(&mut s, json!({}));
        assert!(error.contains("Mixed") && error.contains("separate objects"), "{error}");
        let dir = TempDir::new("paired-mixed-cut");
        pair(&mut s, &dir, json!({"cut": mixed}));
    }

    #[test]
    fn filled_objects_print_only_when_their_role_stroke_does_not_draw() {
        let mut s = artwork();
        let layer = s.execute("layer.new", &json!({"name": "Fills", "top": true})).unwrap()["id"].as_u64().unwrap();
        for (x, role, visible, width, opacity) in
            [(420, "cut", false, 1.0, 1.0), (520, "cut", true, 0.0, 1.0), (620, "cut", true, 1.0, 0.0), (720, "crease", true, 1.0, 1.0)]
        {
            let id = s.execute("shape.rectangle", &json!({"x": x, "y": 200, "width": 72, "height": 40})).unwrap()["id"].as_u64().unwrap();
            s.execute("addon.packaging.setRole", &json!({"ids": [id], "role": role})).unwrap();
            s.edit("Paint fill and stroke", |d, _| {
                let n = d.node_mut(NodeId(id)).unwrap();
                n.appearance.set_fill(Paint::solid(Color::BLACK));
                let stroke = n.appearance.stroke_mut().unwrap();
                (stroke.visible, stroke.width, stroke.opacity) = (visible, width, opacity);
                Ok(())
            })
            .unwrap();
        }
        let found = candidates(&s.doc().unwrap().doc);
        assert!(found.cut.is_empty());
        assert_eq!(found.folds, vec![layer]);
        add_lines(&mut s, "Knife", "cut", 320.0);
        let dir = TempDir::new("paired-role-stroke");
        let (reply, print, cut) = pair(&mut s, &dir, json!({}));
        assert!([420.0, 520.0, 620.0].into_iter().all(|x| shows(&print, x)));
        assert!(!shows(&print, 720.0) && !shows(&cut, 720.0));
        let warnings = reply["warnings"].as_array().unwrap();
        assert!(warnings.iter().any(|w| w.as_str().unwrap().contains("objects with cut or fold lines on layer \"Fills\"")));
    }

    #[test]
    fn a_painted_clipping_path_counts_as_artwork() {
        let mut s = artwork();
        let art = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
        let mask = s.execute("shape.rectangle", &json!({"x": 110, "y": 90, "width": 100, "height": 60})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [art.0, mask]})).unwrap();
        s.execute("object.clippingMask.make", &json!({})).unwrap();
        s.edit("Hide clipped art", |d, _| {
            d.node_mut(art).unwrap().visible = false;
            Ok(())
        })
        .unwrap();
        let art_layer = s.doc().unwrap().doc.layers[0].id.0;
        let knife = add_lines(&mut s, "Knife", "cut", 320.0).as_u64().unwrap();
        assert!(refused(&mut s, json!({})).contains("no artwork to print"));

        let d = &s.doc().unwrap().doc;
        let role_stroke = d.node(NodeId(knife)).unwrap().children().unwrap()[0].appearance.stroke().unwrap().paint.clone();
        let black = Paint::solid(Color::BLACK);
        for appearance in [Appearance::basic(black, Paint::None, 0.0), Appearance::basic(Paint::None, role_stroke, 1.0)] {
            s.edit("Paint clipping path", |d, _| {
                let mask = d.node_mut(NodeId(mask)).unwrap();
                mask.appearance = appearance.into();
                // The first child still clips the group.
                mask.set_clipping_path(false);
                Ok(())
            })
            .unwrap();
            assert!(!candidates(&s.doc().unwrap().doc).has_lines(art_layer));
            let dir = TempDir::new("paired-painted-clip");
            pair(&mut s, &dir, json!({}));
        }
    }

    #[test]
    fn a_layer_of_partial_cuts_is_the_cut_layer_when_no_layer_has_cut_lines() {
        let mut s = artwork();
        // A layer that holds artwork beside a fold line is not taken for it.
        add_lines(&mut s, "Box", "crease", 520.0);
        s.execute("shape.rectangle", &json!({"x": 620, "y": 100, "width": 60, "height": 30})).unwrap();
        assert!(candidates(&s.doc().unwrap().doc).suggested_cut().is_empty());
        refused(&mut s, json!({}));
        add_lines(&mut s, "Kiss Cut", "partialCut", 320.0);
        let dir = TempDir::new("paired-partial");
        let (reply, print, cut) = pair(&mut s, &dir, json!({}));
        assert!(shows(&cut, 320.0) && !shows(&print, 320.0), "{reply}");
    }

    #[test]
    fn lines_with_nothing_to_show_and_layers_with_nothing_to_print_are_refused() {
        // All the lines are on a sublayer that does not print.
        let mut s = artwork();
        let layer = s.execute("layer.new", &json!({"name": "Knife"})).unwrap()["id"].clone();
        s.execute("layer.newSublayer", &json!({"parent": layer, "name": "Off", "printable": false})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 320, "y": 200, "width": 72, "height": 40})).unwrap();
        assert!(refused(&mut s, json!({"cut": layer})).contains("must each hold visible objects"));
        // The artwork shares the layer of the cut lines.
        let mut s = artwork();
        let line = s.execute("shape.rectangle", &json!({"x": 320, "y": 200, "width": 72, "height": 40})).unwrap()["id"].clone();
        s.execute("addon.packaging.setRole", &json!({"ids": [line], "role": "cut"})).unwrap();
        assert!(refused(&mut s, json!({})).contains("no layer is known as the cut layer"));
        let shared = s.doc().unwrap().doc.layers[0].id.0;
        assert!(refused(&mut s, json!({"cut": shared})).contains("no artwork to print"));
    }

    #[test]
    fn marks_inside_another_layer_are_refused_and_a_template_is_no_candidate() {
        let mut s = job();
        let found = candidates(&s.doc().unwrap().doc);
        let marks = NodeId(found.marks[0]);
        s.execute("layer.setProps", &json!({"ids": [found.cut[0]], "template": true})).unwrap();
        assert!(candidates(&s.doc().unwrap().doc).cut.is_empty());
        refused(&mut s, json!({"cut": found.cut[0]}));
        s.execute("layer.setProps", &json!({"ids": [found.cut[0]], "template": false})).unwrap();
        s.edit("Nest", |d, _| {
            let layer = d.remove_many(&[marks])?;
            d.node_mut(NodeId(found.cut[0])).and_then(Node::children_mut).unwrap().extend(layer);
            d.drop_lookup_cache();
            Ok(())
        })
        .unwrap();
        assert!(refused(&mut s, json!({})).contains(cutjob::NESTED_MARKS));
    }
}
