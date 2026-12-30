//! Dynamic symbols. The dictionary after a symbol's art marks the symbol as dynamic
//! (`1 /Bool (AI19SymbolAppearanceOverride) ,`), and each object of the art has an id in its own
//! dictionary (`(id) /String (AI19SymbolIDKey) ,`). An instance's dictionary holds the changes of
//! that instance: `/Dictionary :`, then for each changed object the art style it has there
//! (`/GObjRef : (style) /ArtStyle ; (id) ,`), then `; (AI19SymbolAppearanceMap) ,`.

use super::document::slot_of;
use super::ops::appearance_from_art_style;
use super::types::{INSTANCE_CHANGES_LEFT_OUT, line_width};
use super::{
    Appearance, AppearanceItem, Arc, BlendMode, CustomArrowhead, FillLayer, HashMap, HashSet, Knockout, Node, NodeId, NodeKind, Obj, Paint, Reader,
    V, is_look_slot,
};
use crate::import::ai::style::{ArtStyle, StyleItem};
use vectorcraft_doc::{MAX_DEPTH, SymbolOverride, symbol_overrides};

const DYNAMIC: &str = "AI19SymbolAppearanceOverride";
const PART_ID: &str = "AI19SymbolIDKey";
/// An instance's changes to its symbol's parts.
const CHANGES: &str = "AI19SymbolAppearanceMap";
/// Symbols that stand in for the ones nested in the art, for one instance.
const REPLACED: &str = "AI19SymbolOverriddenSymbolMap";

/// The objects of a symbol's art by their ids in the file: each one's path, as
/// [`SymbolOverride::path`] gives it (`None` for an id that several objects have).
pub(super) type Parts = HashMap<String, Option<Vec<u32>>>;

/// The changes of one instance, as [`Reader::overrides_of`] reads them.
#[derive(Default)]
struct Changes {
    list: Vec<SymbolOverride>,
    /// The paths of the parts the file gives a style there, read or not.
    named: HashSet<Vec<u32>>,
    /// The paths of the text slots `list` gives a fill.
    type_fills: Vec<Vec<u32>>,
    /// `list` is all of the changes.
    whole: bool,
}

/// The paths in symbol art `art` of the objects `ids` names. An object no path reaches is left out.
/// A text slot has one, and so have the objects after it: one object takes its place in a dynamic symbol,
/// an empty group where it gets no type. Art nested deeper than [`MAX_DEPTH`], whose deepest groups the
/// import merges, has no paths.
pub(super) fn part_paths(art: &Node, ids: Vec<(NodeId, String)>) -> Parts {
    /// Whether the groups of `n` stay as they are nested.
    fn walk(n: &Node, path: &mut Vec<u32>, ids: &HashMap<NodeId, String>, out: &mut Parts) -> bool {
        if let Some(id) = ids.get(&n.id) {
            out.insert(id.clone(), Some(path.clone()));
        }
        if !matches!(n.kind, NodeKind::Group { .. }) {
            return true;
        }
        for (i, c) in (0u32..).zip(n.children().into_iter().flatten()) {
            if path.len() + 1 >= MAX_DEPTH {
                return false;
            }
            path.push(i);
            let kept = walk(c, path, ids, out);
            path.pop();
            if !kept {
                return false;
            }
        }
        true
    }
    let ids: HashMap<NodeId, String> = ids.into_iter().collect();
    let mut out = Parts::new();
    if !walk(art, &mut vec![], &ids, &mut out) {
        return Parts::new();
    }
    // An object without a path (in a compound path or an opacity mask) counts as one that has the id too.
    let mut owners: HashMap<&str, usize> = HashMap::new();
    let mut todo = vec![art];
    while let Some(n) = todo.pop() {
        if let Some(id) = ids.get(&n.id) {
            *owners.entry(id.as_str()).or_default() += 1;
        }
        todo.extend(n.children().into_iter().flatten().map(Arc::as_ref));
        todo.extend(n.extras().mask.as_ref().map(|m| m.art.as_ref()));
    }
    for (id, path) in &mut out {
        if owners.get(id.as_str()).is_some_and(|n| *n > 1) {
            *path = None;
        }
    }
    out
}

/// Is the object at `path` in `art` type with a drawn look that shows right before it, in `looks`
/// ([`Reader::looks_beside`])?
fn has_look_beside(art: &Node, path: &[u32], looks: &HashMap<NodeId, NodeId>) -> bool {
    let Some((&at, group)) = path.split_last() else { return false };
    let Some(before) = at.checked_sub(1) else { return false };
    let siblings = symbol_overrides::part(art, group).and_then(|n| n.children());
    let Some([look, object]) = siblings.and_then(|s| s.get(before as usize..=at as usize)) else { return false };
    looks.get(&object.id) == Some(&look.id) && look.visible && super::ops::draws_shown(look)
}

/// Does dictionary `o` hold something under `key`, other than an empty dictionary?
fn holds(o: &Obj, key: &str) -> bool {
    o.get(key).is_some_and(|v| !matches!(v, [V::Obj(d)] if d.entries.is_empty() && d.content.is_empty()))
}

impl Reader<'_> {
    /// In a symbol's art, the dynamic symbol entries of an object's dictionary `o`.
    pub(super) fn dynamic_entries(&mut self, o: &Obj) {
        let (outermost, most) = (self.frames.len() == 1, self.node_room.most);
        let id = o.text(PART_ID).and_then(|key| Some((self.last_object()?.id, key)));
        let Some(head) = self.symbol.as_mut() else { return };
        if outermost && o.nums(DYNAMIC).first().is_some_and(|v| *v != 0.0) {
            head.dynamic = true;
        }
        if let Some(id) = id.filter(|_| head.parts.len() < most) {
            head.parts.push(id);
        }
    }

    /// Keep the paths of the objects `ids` names in `art`, the art of symbol `name` as its own reader read it, and which
    /// of them are type with a drawn look beside it: `looks` is that reader's [`Reader::looks_beside`].
    pub(super) fn keep_symbol_parts(&mut self, name: &str, art: &Node, ids: Vec<(NodeId, String)>, looks: &HashMap<NodeId, NodeId>) {
        if ids.is_empty() {
            return;
        }
        let parts = part_paths(art, ids);
        let beside: HashSet<Vec<u32>> = parts.values().flatten().filter(|path| has_look_beside(art, path, looks)).cloned().collect();
        if !beside.is_empty() {
            self.symbol_type_looks.insert(name.to_string(), beside);
        }
        self.symbol_parts.insert(name.to_string(), parts);
    }

    /// The changes that dictionary `o` gives the symbol instance just read. The instance leaves out
    /// a change that isn't read, with a note ([`INSTANCE_CHANGES_LEFT_OUT`]). A change it already has
    /// from the entry VectorCraft writes goes only when `o` is known to give its part a style: it
    /// stays when `o` can't be read or gives a style to an id whose part isn't known.
    pub(super) fn instance_changes(&mut self, o: &Obj) {
        let (changed, replaced) = (holds(o, CHANGES), holds(o, REPLACED));
        if !changed && !replaced {
            return;
        }
        let Some(NodeKind::SymbolInstance { symbol, xf }) = self.last_object().map(|n| n.kind.clone()) else { return };
        let mut all = !replaced;
        if changed {
            let k = xf.determinant().abs().sqrt() / self.space_scale();
            // The symbols are all read once the layers start, so an instance in a symbol's art
            // can't be matched to its symbol's parts yet.
            let read = o.obj(CHANGES).filter(|_| self.symbol.is_none()).and_then(|map| self.overrides_of(map, &symbol, k));
            let Changes { list, named, type_fills, whole } = read.unwrap_or_default();
            all &= whole;
            if let Some(n) = self.last_object() {
                if !list.is_empty() || !n.extras().symbol_overrides.is_empty() {
                    let kept = &mut n.extras_mut().symbol_overrides;
                    kept.retain(|c| !named.contains(&c.path));
                    kept.extend(list);
                }
                let id = n.id;
                if !named.is_empty() {
                    // Only the trailing entries belong to the instance just read.
                    let start = self.type_fills.iter().rposition(|(owner, _)| *owner != id).map_or(0, |i| i + 1);
                    let given = self.type_fills.split_off(start);
                    self.type_fills.extend(given.into_iter().filter(|(_, path)| !named.contains(path)));
                }
                self.type_fills.extend(type_fills.into_iter().map(|path| (id, path)));
            }
        }
        if !all {
            self.warn(INSTANCE_CHANGES_LEFT_OUT);
        }
    }

    /// The overrides that `map` ([`CHANGES`]) gives an instance of `symbol` scaled `k` times.
    /// `None` when none of it is read. No change to type with a drawn look beside it is: the look is an
    /// object of its own, which would show without the change.
    fn overrides_of(&self, map: &Obj, symbol: &str, k: f64) -> Option<Changes> {
        if !k.is_finite() || k <= 0.0 {
            return None;
        }
        let art = &self.doc.symbols.iter().find(|s| s.name == symbol).filter(|s| s.dynamic)?.art;
        let parts = self.symbol_parts.get(symbol)?;
        let looks = self.symbol_type_looks.get(symbol);
        let read = |path: &Vec<u32>, value: &[V]| {
            if looks.is_some_and(|looks| looks.contains(path)) {
                return None;
            }
            let [V::Obj(style)] = value else { return None };
            let name = style.get("ArtStyle")?.iter().find_map(|v| if let V::Str(s) = v { Some(self.names.quiet(s)) } else { None })?;
            let change = part_change(symbol_overrides::part(art, path)?, self.styles.get(&name)?, &self.arrowheads, k)?;
            Some(SymbolOverride { path: path.clone(), ..change })
        };
        let mut out = Changes { whole: map.content.is_empty(), ..Changes::default() };
        for (key, value) in &map.entries {
            // The first entry of a part listed again stays.
            let path = key.as_deref().and_then(|key| parts.get(key)?.as_ref()).filter(|path| out.named.insert(path.to_vec()));
            match path.and_then(|path| read(path, value)) {
                Some(change) if change.is_empty() => {}
                Some(change) => {
                    let filled = change.fill.as_ref().is_some_and(|p| !p.is_none());
                    if filled && symbol_overrides::part(art, &change.path).is_some_and(|n| slot_of(n.name.as_deref()).is_some()) {
                        out.type_fills.push(change.path.clone());
                    }
                    out.list.push(change);
                }
                None => out.whole = false,
            }
        }
        Some(out)
    }
}

/// The change that makes `part` look as art style `st` says on an instance scaled `k` times, with
/// the file's `arrowheads`. The style's strokes are at the instance's scale. `None` when the style
/// differs from the part in more than its top fill's and stroke's paints, its opacity and its
/// blending mode, when it paints with a gradient, a pattern or a brush, and when either of them
/// overprints. A text slot changes as [`slot_paints`] says.
fn part_change(part: &Node, st: &ArtStyle, arrowheads: &HashMap<String, Option<Arc<CustomArrowhead>>>, k: f64) -> Option<SymbolOverride> {
    let unpainted = |ap: &Appearance| ap.items.iter().all(|i| i.paint().is_none());
    let mut look = appearance_from_art_style(st, &HashMap::new(), arrowheads, |_, _, _| None)?;
    let slot = slot_of(part.name.as_deref()).is_some();
    match part.kind {
        _ if slot => {}
        NodeKind::Path { .. } | NodeKind::Compound { .. } => {}
        NodeKind::Group { .. } if unpainted(&look) && unpainted(&part.appearance) => {}
        _ => return None,
    }
    // Effects are written at the instance's scale as strokes are, an item's own ones too.
    let effects = |ap: &Appearance| !ap.effects.is_empty() || ap.items.iter().any(|i| !i.effects().is_empty());
    let scaled = (k - 1.0).abs() > 1e-6;
    if part.appearance.effects != look.effects || (scaled && (effects(&look) || effects(&part.appearance))) {
        return None;
    }
    // Symbol overrides cannot change overprint or the knockout shape.
    if st.knockout_shape != part.knockout_shape || st.overprint || part.appearance.items.iter().any(AppearanceItem::overprint) {
        return None;
    }
    look.scale_strokes(1.0 / k);
    // A stroke of no width is a hairline at any scale.
    let items = st.one_paint.as_ref().and_then(|one| one.as_ref().ok()).unwrap_or(&st.items);
    for (layer, item) in look.items.iter_mut().zip(items) {
        if let (AppearanceItem::Stroke(s), StyleItem::Stroke { width, .. }) = (layer, item)
            && *width <= 0.0
        {
            s.width = line_width(*width);
        }
    }
    let (opacity, blend, isolate, _) = st.transparency.unwrap_or((1.0, BlendMode::Normal, false, Knockout::Off));
    // The reader keeps these two on groups only: they don't change how one path paints. A style
    // without transparency doesn't tell a group's Off from its Neutral.
    let knockout = st.transparency.map_or(part.knockout != Knockout::On, |(.., knockout)| knockout == part.knockout);
    if (slot || matches!(part.kind, NodeKind::Group { .. })) && (isolate != part.isolate || !knockout) {
        return None;
    }
    let change =
        SymbolOverride { opacity: (opacity != part.opacity).then_some(opacity), blend: (blend != part.blend).then_some(blend), ..Default::default() };
    if slot {
        let [fill, stroke] = slot_paints(part, st, &look)?;
        return Some(SymbolOverride { fill, stroke, ..change });
    }
    let paints = |ap: &Appearance| {
        let of = |p: Option<&Paint>| p.cloned().unwrap_or(Paint::None);
        (of(ap.fill().map(|f| &f.paint)), of(ap.stroke().map(|s| &s.paint)))
    };
    let ((fill, stroke), (old_fill, old_stroke)) = (paints(&look), paints(&part.appearance));
    let change = SymbolOverride { fill: (fill != old_fill).then_some(fill), stroke: (stroke != old_stroke).then_some(stroke), ..change };
    // The part's paint alone, with the change on it, has to be the style's.
    let mut alone = Node::group(part.id, vec![]);
    alone.appearance = part.appearance.clone();
    symbol_overrides::apply(&mut alone, std::slice::from_ref(&change));
    same_paint(&alone.appearance, &look).then_some(change)
}

/// The fill and stroke that make the characters of text slot `part` look as art style `st` says, whose
/// paints are those of `look`: none where the style hides the characters, and its solid fill where that
/// alone paints them instead. Both stay as they are (`None`) where the style shows the characters under the
/// paints the slot has. `None` for any other style: what it paints over the characters depends on their own
/// paints. `None` also for type that a look draws.
fn slot_paints(part: &Node, st: &ArtStyle, look: &Appearance) -> Option<[Option<Paint>; 2]> {
    let painted = |ap: &Appearance| ap.items.iter().any(|i| !i.paint().is_none());
    if is_look_slot(part.name.as_deref()) {
        return None;
    }
    if !st.contents_hidden {
        let alike = same_paint(&part.appearance, look) && (!painted(look) || part.appearance.contents_index == look.contents_index);
        return alike.then_some([None, None]);
    }
    if painted(&part.appearance) || matches!(part.kind, NodeKind::Text(_)) {
        return None;
    }
    let mut paints = look.items.iter().filter(|i| !i.paint().is_none());
    let fill = match (paints.next(), paints.next()) {
        (None, _) => Paint::None,
        (Some(AppearanceItem::Fill(f)), None) if matches!(f.paint, Paint::Solid { .. }) && *f == FillLayer::new(f.paint.clone()) => f.paint.clone(),
        _ => return None,
    };
    Some([Some(fill), Some(Paint::None)])
}

/// Do `a` and `b` paint alike, whatever the fills and strokes without paint in them? Stroke weights
/// and dashes may differ by the rounding of the file's numbers.
fn same_paint(a: &Appearance, b: &Appearance) -> bool {
    let near = |x: f64, y: f64| (x - y).abs() <= 1e-3 * x.abs().max(y.abs()).max(1.0);
    let same = |a: &AppearanceItem, b: &AppearanceItem| {
        let (AppearanceItem::Stroke(s), AppearanceItem::Stroke(t)) = (a, b) else { return a == b };
        let mut t = t.clone();
        if near(s.width, t.width) {
            t.width = s.width;
        }
        if let (Some(d), Some(e)) = (&s.dash, &mut t.dash)
            && d.pattern.len() == e.pattern.len()
            && d.pattern.iter().zip(&e.pattern).all(|(x, y)| near(*x, *y))
            && near(d.offset, e.offset)
        {
            e.pattern.clone_from(&d.pattern);
            e.offset = d.offset;
        }
        *s == t
    };
    let painted = |i: &&AppearanceItem| !i.paint().is_none();
    let (a, b): (Vec<_>, Vec<_>) = (a.items.iter().filter(painted).collect(), b.items.iter().filter(painted).collect());
    a.len() == b.len() && a.into_iter().zip(b).all(|(a, b)| same(a, b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::ai::read::document::TEXT_SLOT;

    /// One object takes the place of a text slot, so a slot and the objects after it have paths.
    #[test]
    fn type_and_the_parts_after_it_have_paths() {
        let node = |id: u32, name: Option<&str>| {
            let mut n = Node::group(NodeId(id.into()), vec![]);
            n.name = name.map(str::to_string);
            Arc::new(n)
        };
        let inner = Node::group(NodeId(10), vec![node(1, None), node(2, Some(TEXT_SLOT)), node(3, None)]);
        let art = Node::group(NodeId(20), vec![Arc::new(inner), node(4, None)]);
        let named = |ids: &[(u64, &str)]| ids.iter().map(|(id, key)| (NodeId(*id), (*key).to_string())).collect();
        let parts = part_paths(&art, named(&[(1, "before"), (2, "type"), (3, "after"), (4, "outside")]));
        for (id, path) in [("before", vec![0, 0]), ("type", vec![0, 1]), ("after", vec![0, 2]), ("outside", vec![1])] {
            assert_eq!(parts.get(id), Some(&Some(path)), "{id}");
        }
        let parts = part_paths(&art, named(&[(1, "twice"), (3, "twice"), (4, "outside")]));
        assert_eq!(parts.get("twice"), Some(&None), "one id before and after type");
        assert_eq!(parts.get("outside"), Some(&Some(vec![1])));
    }

    /// The import merges the groups past the deepest level it keeps, which moves the objects in them.
    #[test]
    fn art_past_the_deepest_level_has_no_paths() {
        let nested =
            |levels: usize| (1..levels).fold(Node::group(NodeId(1), vec![]), |inner, i| Node::group(NodeId(i as u64 + 1), vec![Arc::new(inner)]));
        let part = || vec![(NodeId(1), "A".to_string())];
        assert_eq!(part_paths(&nested(MAX_DEPTH), part()).get("A"), Some(&Some(vec![0; MAX_DEPTH - 1])));
        assert!(part_paths(&nested(MAX_DEPTH + 1), part()).is_empty());
    }
}
