//! Dynamic symbols. The dictionary after a symbol's art marks the symbol as dynamic
//! (`1 /Bool (AI19SymbolAppearanceOverride) ,`), and each object of the art has an id in its own
//! dictionary (`(id) /String (AI19SymbolIDKey) ,`). An instance's dictionary holds the changes of
//! that instance: `/Dictionary :`, then for each changed object the art style it has there
//! (`/GObjRef : (style) /ArtStyle ; (id) ,`), then `; (AI19SymbolAppearanceMap) ,`.

use super::document::slot_of;
use super::ops::{StyleParts, appearance_from_art_style};
use super::types::{INSTANCE_CHANGES_LEFT_OUT, line_width};
use super::{Appearance, AppearanceItem, Arc, BlendMode, CustomArrowhead, HashMap, HashSet, Knockout, Node, NodeId, NodeKind, Obj, Paint, Reader, V};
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
    /// `list` is all of the changes.
    whole: bool,
}

/// The paths in symbol art `art` of the objects `ids` names. An object no path reaches is left out,
/// and so is one after type in its group or after the type in a group round it: the import takes a
/// text slot that gets no type out, which moves the objects after it. Art nested deeper than
/// [`MAX_DEPTH`], whose deepest groups the import merges, has no paths.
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
            if slot_of(c.name.as_deref()).is_some() {
                break;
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
    // An object without a path (after type, in a compound path or an opacity mask) counts as one
    // that has the id too.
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
            let Changes { list, named, whole } = read.unwrap_or_default();
            all &= whole;
            if let Some(n) = self.last_object().filter(|n| !list.is_empty() || !n.extras().symbol_overrides.is_empty()) {
                let kept = &mut n.extras_mut().symbol_overrides;
                kept.retain(|c| !named.contains(&c.path));
                kept.extend(list);
            }
        }
        if !all {
            self.warn(INSTANCE_CHANGES_LEFT_OUT);
        }
    }

    /// The overrides that `map` ([`CHANGES`]) gives an instance of `symbol` scaled `k` times.
    /// `None` when none of it is read.
    fn overrides_of(&self, map: &Obj, symbol: &str, k: f64) -> Option<Changes> {
        if !k.is_finite() || k <= 0.0 {
            return None;
        }
        let art = &self.doc.symbols.iter().find(|s| s.name == symbol).filter(|s| s.dynamic)?.art;
        let parts = self.symbol_parts.get(symbol)?;
        let read = |path: &Vec<u32>, value: &[V]| {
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
                Some(change) => out.list.push(change),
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
/// overprints.
fn part_change(part: &Node, st: &ArtStyle, arrowheads: &HashMap<String, Option<Arc<CustomArrowhead>>>, k: f64) -> Option<SymbolOverride> {
    let unpainted = |ap: &Appearance| ap.items.iter().all(|i| i.paint().is_none());
    let gradients = HashMap::new();
    let mut parts = StyleParts { gradients: &gradients, arrowheads, pattern: &mut |_, _, _| None, brushes: &[] };
    let mut look = appearance_from_art_style(st, &mut parts)?;
    match part.kind {
        _ if slot_of(part.name.as_deref()).is_some() => return None,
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
    if matches!(part.kind, NodeKind::Group { .. }) && (isolate != part.isolate || !knockout) {
        return None;
    }
    let paints = |ap: &Appearance| {
        let of = |p: Option<&Paint>| p.cloned().unwrap_or(Paint::None);
        (of(ap.fill().map(|f| &f.paint)), of(ap.stroke().map(|s| &s.paint)))
    };
    let ((fill, stroke), (old_fill, old_stroke)) = (paints(&look), paints(&part.appearance));
    let change = SymbolOverride {
        path: vec![],
        fill: (fill != old_fill).then_some(fill),
        stroke: (stroke != old_stroke).then_some(stroke),
        opacity: (opacity != part.opacity).then_some(opacity),
        blend: (blend != part.blend).then_some(blend),
        ..Default::default()
    };
    // The part's paint alone, with the change on it, has to be the style's.
    let mut alone = Node::group(part.id, vec![]);
    alone.appearance = part.appearance.clone();
    symbol_overrides::apply(&mut alone, std::slice::from_ref(&change));
    same_paint(&alone.appearance, &look).then_some(change)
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

    /// The import takes an empty text slot out of its group, so an object after one has no path a
    /// change can count on.
    #[test]
    fn parts_after_type_have_no_path() {
        let node = |id: u32, name: Option<&str>| {
            let mut n = Node::group(NodeId(id.into()), vec![]);
            n.name = name.map(str::to_string);
            Arc::new(n)
        };
        let inner = Node::group(NodeId(10), vec![node(1, None), node(2, Some(TEXT_SLOT)), node(3, None)]);
        let art = Node::group(NodeId(20), vec![Arc::new(inner), node(4, None)]);
        let named = |ids: &[(u64, &str)]| ids.iter().map(|(id, key)| (NodeId(*id), (*key).to_string())).collect();
        let parts = part_paths(&art, named(&[(1, "before"), (3, "after"), (4, "outside")]));
        assert_eq!(parts.get("before"), Some(&Some(vec![0, 0])));
        assert_eq!(parts.get("after"), None);
        assert_eq!(parts.get("outside"), Some(&Some(vec![1])), "its own group holds no type");
        // An object without a path has its id all the same.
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
