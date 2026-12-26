//! Placed documents among the objects without transparency: what Convert All Text to Outlines and
//! Convert All Strokes to Outlines find in the files they show, and those files' art put in the
//! document as editable art so that [`super::apply`] can outline it.

use std::collections::{HashMap, HashSet};

use vectorcraft_doc::placed_document::MAX_DEPTH;
use vectorcraft_doc::symbol_overrides::dynamic_art;

use super::analysis::draws_nothing_at_opacity;
use super::apply::{EFFECT_INCOMPLETE, stroked};
use super::options::FlattenOptions;
use super::{Document, EngineError, Node, NodeId, NodeKind, PlacedDocument, Result, effects};
use crate::cmd::brushsym::{MAX_EXPAND_NODES, expand_drawn_instance, expands_as_drawn};
use crate::cmd::place::document::{box_nodes, expand_read};

const C: &str = "object.flattenTransparency";

/// What the visible art of a placed document or a symbol holds, the symbols and placed documents
/// in it included.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Holds {
    /// Type that the type option outlines.
    pub(super) text: bool,
    /// Type anywhere in the art: what flattening the art itself outlines.
    pub(super) any_text: bool,
    /// Stroked shapes that only groups and layers hold, which the stroke option outlines.
    pub(super) strokes: bool,
    /// Stroked shapes anywhere in the art, those in live objects included: what flattening the art
    /// itself outlines.
    pub(super) any_strokes: bool,
    /// How many placed documents stay with art that can hold type or strokes: those whose file, or
    /// a file placed in it, can't be read or changed since it was read, and those in the instances
    /// [`Files::instance`] leaves.
    pub(super) unread: usize,
}

/// What the symbols of one document hold, by name. An instance that changes strokes of its symbol
/// has an entry of its own, with its id.
type Symbols = HashMap<(String, Option<NodeId>), Holds>;

/// The placed documents one flattening looks at and replaces by their art.
pub(super) struct Files {
    /// What each file read holds, by its key, its path (one copy of a file can be missing where
    /// another is there) and by how many files it was looked at inside: at [`MAX_DEPTH`], the files
    /// in it are not looked at.
    placed: HashMap<(String, String, usize), Holds>,
    /// What each of the document's symbols that a file's art shows holds, by how many files that art
    /// is in.
    symbols: HashMap<usize, Symbols>,
    /// How many files are being looked at inside one another.
    depth: usize,
    /// The placed documents replaced by their art, each with the keys of the files it was in and
    /// its own.
    opened: HashMap<NodeId, Vec<String>>,
    /// Placed documents and symbol instances that could not be replaced.
    stay: HashSet<NodeId>,
    /// How many more objects the files' art may make.
    left: u64,
}

impl Files {
    pub(super) fn new() -> Self {
        Self {
            placed: HashMap::new(),
            symbols: HashMap::new(),
            depth: 0,
            opened: HashMap::new(),
            stay: HashSet::new(),
            left: MAX_EXPAND_NODES as u64,
        }
    }

    /// Whether `id` is art of a file that took the place of its placed document.
    pub(super) fn is_opened(&self, id: NodeId) -> bool {
        self.opened.contains_key(&id)
    }

    /// How many placed documents were replaced.
    pub(super) fn opened(&self) -> usize {
        self.opened.len()
    }

    /// Whether placed document `id` showing the file `key`, in the art of the opened `file`, can be
    /// replaced: not when that art is in the same file, or in [`MAX_DEPTH`] files.
    pub(super) fn opens(&self, file: Option<NodeId>, id: NodeId, key: &str) -> bool {
        let within = self.within(file);
        !self.stay.contains(&id) && within.len() < MAX_DEPTH && !within.iter().any(|k| k == key)
    }

    /// The keys of the files that the art of the opened `file` is in.
    fn within(&self, file: Option<NodeId>) -> &[String] {
        file.and_then(|f| self.opened.get(&f)).map_or(&[], Vec::as_slice)
    }

    /// Whether placed document or symbol instance `id` could not be replaced.
    pub(super) fn stays(&self, id: NodeId) -> bool {
        self.stay.contains(&id)
    }

    /// What the file `p` of `d` shows holds: nothing when `p` or the file's art has no width or no
    /// height, which draws nothing.
    pub(super) fn placed(&mut self, d: &Document, p: &PlacedDocument) -> Holds {
        if self.depth >= MAX_DEPTH || p.art_xf(p.natural()).is_none() {
            return Holds::default();
        }
        let at = (p.key.clone(), p.link.path.clone(), self.depth);
        if let Some(h) = self.placed.get(&at) {
            return *h;
        }
        let mut h = Holds::default();
        match d.read_placed_file(p) {
            Some(read) if p.art_xf(read.frame).is_none() => {}
            Some(read) => {
                self.depth += 1;
                self.art(&read.doc, &read.art, (true, false), &mut HashMap::new(), &mut h);
                self.depth -= 1;
                // While `p` stays, it is one placed document, whatever its file places.
                h.unread = h.unread.min(1);
            }
            None => h.unread = 1,
        }
        self.placed.insert(at, h);
        h
    }

    /// What the file `p` of `d` shows holds, `p` being in the art of the opened `file` if any: the
    /// files around it count toward [`MAX_DEPTH`].
    pub(super) fn placed_within(&mut self, d: &Document, p: &PlacedDocument, file: Option<NodeId>) -> Holds {
        self.depth = self.within(file).len();
        let h = self.placed(d, p);
        self.depth = 0;
        h
    }

    /// What the art that instance `n` of symbol `name` of `d`, in the art of the opened `file`, shows
    /// holds.
    pub(super) fn instance(&mut self, d: &Document, n: &Node, name: &str, file: Option<NodeId>) -> Holds {
        let depth = self.within(file).len();
        self.depth = depth;
        let mut known = self.symbols.remove(&depth).unwrap_or_default();
        let h = self.instance_in(d, n, name, &mut known);
        self.symbols.insert(depth, known);
        self.depth = 0;
        h
    }

    /// The art drawn for an instance in perspective or with effects on its fills and strokes names
    /// the resources of the files placed in it as the canvas mounts them, which the document does not
    /// hold. Such an instance stays as it is.
    fn instance_in(&mut self, d: &Document, n: &Node, name: &str, known: &mut Symbols) -> Holds {
        let h = self.symbol_in(d, n, name, known);
        if h != Holds::default() && expands_as_drawn(n) && places_files(d, n, &mut HashSet::new()) {
            // The type and strokes can also be the symbol's own: then the warning still says that
            // art stays.
            let unread = self.files_with_art(d, n, false, &mut HashMap::new()).max(1);
            return Holds { any_text: h.any_text, any_strokes: h.any_strokes, unread, ..Holds::default() };
        }
        h
    }

    /// What the art of symbol `name` holds as instance `n` shows it, with the strokes that the
    /// instance adds to it or takes from it.
    fn symbol_in(&mut self, d: &Document, n: &Node, name: &str, known: &mut Symbols) -> Holds {
        let restroked = n.extras().symbol_overrides.iter().any(|o| o.stroke.is_some());
        let key = (name.to_owned(), restroked.then_some(n.id));
        if let Some(h) = known.get(&key) {
            return *h;
        }
        known.insert(key.clone(), Holds::default());
        let mut h = Holds::default();
        if let Some(s) = d.symbols.iter().find(|s| s.name == name) {
            // An instance draws its symbol's art also when that art is marked hidden.
            if restroked {
                self.shown_art(d, &dynamic_art(&s.art, n), (true, false), known, &mut h);
            } else {
                self.shown_art(d, &s.art, (true, false), known, &mut h);
            }
        }
        known.insert(key, h);
        h
    }

    /// How many placed documents whose files hold type or strokes, or can't be read, are in `n`, art
    /// of `d`, with those in its symbols, its opacity masks and the inline graphics of its type.
    /// Hidden ones count, as they do outside symbols, and those in a clipping path (`clipping`: `n`
    /// is in one) do not. `known`: how many are in the symbols of `d`, by name.
    fn files_with_art(&mut self, d: &Document, n: &Node, clipping: bool, known: &mut HashMap<String, usize>) -> usize {
        let clipping = clipping || n.is_clipping_path();
        let mut count = match &n.kind {
            NodeKind::PlacedDocument(p) if !clipping => usize::from(self.placed(d, p) != Holds::default()),
            NodeKind::SymbolInstance { symbol, .. } if !clipping => self.files_in_symbol(d, symbol, known),
            NodeKind::Text(t) if !clipping => {
                let inline = t.runs.iter().filter_map(|r| r.inline.as_ref());
                inline.fold(0, |sum: usize, i| sum.saturating_add(self.files_in_symbol(d, &i.symbol, known)))
            }
            _ => 0,
        };
        if let Some(mask) = n.extras().mask.as_deref() {
            count = count.saturating_add(self.files_with_art(d, &mask.art, false, known));
        }
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            count = count.saturating_add(self.files_with_art(d, c, clipping || (i == 0 && n.clips()), known));
        }
        count
    }

    fn files_in_symbol(&mut self, d: &Document, name: &str, known: &mut HashMap<String, usize>) -> usize {
        if let Some(count) = known.get(name) {
            return *count;
        }
        known.insert(name.to_owned(), 0);
        let count = d.symbols.iter().find(|s| s.name == name).map_or(0, |s| self.files_with_art(d, &s.art, false, known));
        known.insert(name.to_owned(), count);
        count
    }

    /// Add what `n`, art with the resources of `d`, holds to `h`. `at`: whether only groups and
    /// layers hold it, and whether it is in a clipping path. `symbols`: what the symbols of `d` hold.
    fn art(&mut self, d: &Document, n: &Node, at: (bool, bool), symbols: &mut Symbols, h: &mut Holds) {
        if n.visible {
            self.shown_art(d, n, at, symbols, h);
        }
    }

    fn shown_art(&mut self, d: &Document, n: &Node, (leaf, clipping): (bool, bool), symbols: &mut Symbols, h: &mut Holds) {
        let clipping = clipping || n.is_clipping_path();
        let inner = match &n.kind {
            NodeKind::Text(_) => {
                (h.text, h.any_text) = (true, true);
                return;
            }
            NodeKind::Path { guide: false, clipping: false, .. } | NodeKind::Compound { .. } => {
                h.any_strokes |= stroked(n);
                h.strokes |= leaf && stroked(n);
                return;
            }
            // In a clipping path, these stay as they are.
            NodeKind::SymbolInstance { symbol, .. } if !clipping => self.instance_in(d, n, symbol, symbols),
            NodeKind::PlacedDocument(p) if !clipping => self.placed(d, p),
            _ => Holds::default(),
        };
        h.text |= inner.text;
        h.any_text |= inner.any_text;
        h.any_strokes |= inner.any_strokes;
        h.strokes |= leaf && inner.strokes;
        h.unread = h.unread.saturating_add(inner.unread);
        let leaf = leaf && matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
        for (i, c) in n.children().into_iter().flatten().enumerate() {
            self.art(d, c, (leaf, clipping || (i == 0 && n.clips())), symbols, h);
        }
    }

    /// Replace placed document `id` of `d`, in the art of the opened `file` if any, by its art. One
    /// that stays takes nothing off the limit.
    pub(super) fn open(&mut self, d: &mut Document, id: NodeId, file: Option<NodeId>) -> Result<()> {
        vectorcraft_doc::cancel::check()?;
        let Some(NodeKind::PlacedDocument(p)) = d.node(id).map(|n| n.kind.clone()) else { return Ok(()) };
        let Some(read) = d.read_placed_file(&p) else {
            self.stay.insert(id);
            return Ok(());
        };
        let boxed = is_measured(d, id);
        // The box that the art gets counts too.
        let made = read.art.count_with_masks() as u64 + if boxed { box_nodes(&p, &read) } else { 0 };
        let left = self.left.checked_sub(made).ok_or_else(too_many)?;
        if expand_read(d, id, &read, boxed, C)? {
            self.left = left;
            let mut within = file.and_then(|f| self.opened.get(&f)).cloned().unwrap_or_default();
            within.push(p.key);
            self.opened.insert(id, within);
        } else {
            self.stay.insert(id);
        }
        Ok(())
    }

    /// Replace symbol instance `id` of `d`, in a file's art, by the art it draws. One that stays
    /// takes nothing off the limit. The art drawn for an instance that shows is an error when a geometry
    /// effect in it could not be applied in full, which only counts with
    /// [`FlattenOptions::whole_effects`]; an instance that does not show then stays.
    pub(super) fn open_symbol(&mut self, d: &mut Document, id: NodeId, o: &FlattenOptions) -> Result<()> {
        vectorcraft_doc::cancel::check()?;
        let (mut left, mut incomplete) = (self.left, false);
        let expanded = expand_drawn_instance(d, id, &mut left, o.whole_effects.then_some(&mut incomplete))?;
        // The fill or stroke of a group around it paints no shape of an instance.
        if incomplete && d.is_visible(id) && !draws_nothing_at_opacity(d, id) {
            return Err(EngineError::Other(EFFECT_INCOMPLETE.into()));
        }
        if expanded.ok_or_else(too_many)? {
            self.left = left;
        } else {
            self.stay.insert(id);
        }
        Ok(())
    }
}

/// Whether `art` of `d`, or a symbol in it that is not in `seen`, holds a placed document, in its
/// opacity masks and the inline graphics of its type too.
fn places_files(d: &Document, art: &Node, seen: &mut HashSet<String>) -> bool {
    fn in_symbol(d: &Document, name: &str, seen: &mut HashSet<String>) -> bool {
        seen.insert(name.to_owned()) && d.symbols.iter().find(|s| s.name == name).is_some_and(|s| places_files(d, &s.art, seen))
    }
    let mut found = false;
    vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| {
        found = found
            || match &n.kind {
                NodeKind::PlacedDocument(_) => true,
                NodeKind::SymbolInstance { symbol, .. } => in_symbol(d, symbol, seen),
                NodeKind::Text(t) => t.runs.iter().filter_map(|r| r.inline.as_ref()).any(|i| in_symbol(d, &i.symbol, seen)),
                _ => false,
            };
    });
    found
}

/// Whether the box of object `id` of `d` is measured, and no object on the way would draw an
/// unpainted path of that box: `id` is in an envelope, which maps its content by the box around it,
/// or area type wraps around it or a group that holds it, and it is held only by envelopes and by
/// groups and layers without effects or paint of their own that are not compound shapes. A Pathfinder
/// effect counts only on a layer or a group that does not clip: on the others it combines nothing.
fn is_measured(d: &Document, id: NodeId) -> bool {
    let changed = |n: &Node| {
        let combines = matches!(n.kind, NodeKind::Group { clip: false, .. } | NodeKind::Layer { .. });
        n.appearance.effects.iter().any(|e| e.visible && (combines || !effects::is_pathfinder(&e.id)))
    };
    let plain = |n: &Node| !n.is_compound_shape() && !changed(n) && !n.appearance.items.iter().any(|i| i.visible() && !i.paint().is_none());
    let Some(path) = d.ancestry(id) else { return false };
    let mut measured = false;
    for n in path.into_iter().filter_map(|holder| d.node(holder)) {
        measured |= n.extras().wrap.is_some() && !n.is_layer();
        if n.id == id {
            return measured && !changed(n);
        }
        match n.kind {
            NodeKind::Envelope { .. } => measured = true,
            NodeKind::Group { .. } | NodeKind::Layer { .. } => {}
            _ => return false,
        }
        if !plain(n) {
            return false;
        }
    }
    false
}

fn too_many() -> EngineError {
    EngineError::Other("Flatten Transparency: outlining the type and strokes of placed files makes too many objects".into())
}

/// The warning for `count` placed documents with art that stays as it is ([`Holds::unread`]).
pub(super) fn unread_warning(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some(
            "1 placed document can still hold type or strokes: its file, or a file placed in it, can't be found, or changed since it was read (relink or update it), or is in a symbol that draws in perspective or with effects on its fills or strokes"
                .into(),
        ),
        n => Some(format!(
            "{n} placed documents can still hold type or strokes: their files, or files placed in them, can't be found, or changed since they were read (relink or update them), or are in symbols that draw in perspective or with effects on their fills or strokes"
        )),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{Affine, Rect, shapes};
    use serde_json::json;
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{Appearance, Effect, Symbol};

    use super::super::FlattenOptions;
    use super::super::apply::{apply, plan};
    use super::*;
    use crate::tests_links::{Folder, session, write};

    /// Art past the limit of one flattening is refused before the document changes.
    #[test]
    fn files_and_symbols_that_make_too_many_objects_are_refused() {
        let dir = Folder::new("flatten-files-limit");
        let src = dir.file("two.vectorcraft");
        let mut file = Document::new(100.0, 50.0);
        file.title = "flatten-files-limit".into();
        for _ in 0..2 {
            let n = Node::path(file.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), Appearance::default());
            file.insert(Some(file.layers[0].id), 0, n).unwrap();
        }
        write(&src, &vectorcraft_format::save_file(&file));
        let mut s = session();
        let placed = s.execute("file.place", &json!({"path": src, "at": [200, 150]})).unwrap()["ids"][0].as_u64().unwrap();
        let mut d = Document::clone(&s.doc().unwrap().doc);
        let art = Node::group(
            d.alloc_id(),
            vec![Arc::new(Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 9.0, 9.0)), Appearance::default()))],
        );
        d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art) });
        let mark = d.alloc_id();
        d.insert(Some(d.layers[0].id), 0, Node::new(mark, NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY })).unwrap();

        let before = d.clone();
        for id in [NodeId(placed), mark] {
            let mut files = Files { left: 1, ..Files::new() };
            let o = FlattenOptions::default();
            let open = |d: &mut Document, files: &mut Files| if id == mark { files.open_symbol(d, id, &o) } else { files.open(d, id, None) };
            assert!(open(&mut d, &mut files).unwrap_err().to_string().contains("too many objects"), "{id:?}");
            assert!(d == before, "a refused file or symbol changes nothing: {id:?}");
            files.left = 100;
            open(&mut d, &mut files).unwrap();
            assert!(matches!(d.node(id).unwrap().kind, NodeKind::Group { .. }), "{id:?}");
            assert!(files.left < 100, "the art counts: {id:?}");
            d = before.clone();
        }
    }

    /// The unpainted path of the box that a file's unclipped art gets in an envelope counts toward
    /// the limit with the art.
    #[test]
    fn the_box_a_file_gets_in_an_envelope_counts_toward_the_limit() {
        let dir = Folder::new("flatten-files-box");
        let src = dir.file("one.vectorcraft");
        let mut file = Document::new(100.0, 50.0);
        file.title = "flatten-files-box".into();
        let look = Appearance::basic(Paint::solid(vectorcraft_color::Color::BLACK), Paint::None, 0.0);
        let n = Node::path(file.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 50.0)), look);
        file.insert(Some(file.layers[0].id), 0, n).unwrap();
        write(&src, &vectorcraft_format::save_file(&file));
        // A turned link clipped to its box also gets a group around the clip group.
        for (crop, angle) in [("bounding", 0), ("bounding", 30), ("artboard", 0), ("artboard", 30)] {
            let case = format!("{crop}, {angle} degrees");
            let mut s = session();
            let mut p = json!({"path": src, "at": [200, 150]});
            if crop == "bounding" {
                p["crop"] = json!(crop);
            }
            let placed = s.execute("file.place", &p).unwrap()["ids"][0].clone();
            let id = NodeId(placed.as_u64().unwrap());
            s.execute("select.set", &json!({"ids": [placed]})).unwrap();
            if angle != 0 {
                s.execute("object.rotate", &json!({"angle": angle, "ids": [placed]})).unwrap();
            }
            s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 20})).unwrap();
            let mut d = Document::clone(&s.doc().unwrap().doc);

            let before = d.clone();
            let mut files = Files { left: 100, ..Files::new() };
            files.open(&mut d, id, None).unwrap();
            let made = d.node(id).unwrap().count_with_masks() as u64;
            assert_eq!(files.left, 100 - made, "{case}: the groups, the box and the art count: {made}");

            d = before.clone();
            let mut files = Files { left: made - 1, ..Files::new() };
            assert!(files.open(&mut d, id, None).unwrap_err().to_string().contains("too many objects"), "{case}");
            assert!(d == before, "{case}: a refused file changes nothing");
        }
    }

    /// A document with a linked file `path` that holds one stroked rectangle, and the link's id.
    fn linked_frame(path: &str, title: &str) -> (Document, NodeId) {
        let mut file = Document::new(100.0, 50.0);
        file.title = title.into();
        let look = Appearance::basic(Paint::None, Paint::solid(vectorcraft_color::Color::BLACK), 4.0);
        let n = Node::path(file.alloc_id(), shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 40.0)), look);
        file.insert(Some(file.layers[0].id), 0, n).unwrap();
        write(path, &vectorcraft_format::save_file(&file));
        let mut s = session();
        let id = s.execute("file.place", &json!({"path": path, "at": [200, 150]})).unwrap()["ids"][0].as_u64().unwrap();
        (Document::clone(&s.doc().unwrap().doc), NodeId(id))
    }

    /// A file that is read when the flattening is planned and can't be read when it is applied
    /// leaves its placed document linked, and the count of those that stay has it.
    #[test]
    fn a_file_lost_after_planning_stays_linked_and_counts() {
        let dir = Folder::new("flatten-files-lost");
        let (mut d, id) = linked_frame(&dir.file("frame.vectorcraft"), "flatten-files-lost");
        let o = FlattenOptions { strokes_to_outlines: true, ..Default::default() };
        let plan = plan(&d, &[id], &o, true, None).unwrap();
        assert!(plan.work.iter().any(|k| k.changes) && plan.work.iter().all(|k| k.unread == 0), "the file is read for the plan");
        d.images.clear();
        let mut unread = 0;
        apply(&mut d, &mut Default::default(), plan, &o, &mut HashSet::new(), &mut unread).unwrap();
        assert!(matches!(d.node(id).unwrap().kind, NodeKind::PlacedDocument(_)));
        assert_eq!(unread, 1);
    }

    /// A Pathfinder effect on a placed document does nothing. The art that takes its place leaves the
    /// visible one off, which would combine that art, and keeps a hidden one listed.
    #[test]
    fn an_opened_file_leaves_out_the_placed_documents_pathfinder_effect() {
        let dir = Folder::new("flatten-files-pathfinder");
        let (mut d, id) = linked_frame(&dir.file("frame.vectorcraft"), "flatten-files-pathfinder");
        let effect = |id: &str, visible| Effect { id: id.into(), params: json!({}), visible };
        let kept = [effect("pathfinder.divide", false), effect("stylize.dropShadow", true)];
        let n = d.node_mut(id).unwrap();
        n.appearance.effects = vec![effect("pathfinder.add", true)];
        n.appearance.effects.extend(kept.clone());
        Files::new().open(&mut d, id, None).unwrap();
        let group = d.node(id).unwrap();
        assert!(matches!(group.kind, NodeKind::Group { .. }));
        assert_eq!(group.appearance.effects, kept);
    }

    /// The art of a file in an envelope gets the box that the envelope measures also when the placed
    /// document or the envelope has a Pathfinder effect, which does nothing there.
    #[test]
    fn a_pathfinder_effect_keeps_the_box_a_file_gets_in_an_envelope() {
        let dir = Folder::new("flatten-files-pathfinder-box");
        let src = dir.file("frame.vectorcraft");
        linked_frame(&src, "flatten-files-pathfinder-box");
        let mut s = session();
        let placed = s.execute("file.place", &json!({"path": src, "at": [200, 150], "crop": "bounding"})).unwrap()["ids"][0].clone();
        let id = NodeId(placed.as_u64().unwrap());
        s.execute("select.set", &json!({"ids": [placed]})).unwrap();
        s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 20})).unwrap();
        let d = Document::clone(&s.doc().unwrap().doc);
        let (envelope, ..) = d.position(id).unwrap();
        let envelope = envelope.unwrap();
        assert!(matches!(d.node(envelope).unwrap().kind, NodeKind::Envelope { .. }));

        let opened = |on: Option<NodeId>| {
            let mut d = d.clone();
            if let Some(on) = on {
                d.node_mut(on).unwrap().appearance.effects.push(Effect { id: "pathfinder.add".into(), params: json!({}), visible: true });
            }
            Files::new().open(&mut d, id, None).unwrap();
            d.node(id).unwrap().clone()
        };
        let plain = opened(None);
        let first = &plain.children().unwrap()[0];
        assert!(matches!(first.kind, NodeKind::Path { .. }), "the box");
        assert!(*first.appearance == Appearance::basic(Paint::None, Paint::None, 0.0), "the box has no paint");
        for on in [id, envelope] {
            assert!(opened(Some(on)) == plain, "{on:?}");
        }
    }

    /// A placed document without a height draws nothing: nothing in its file is outlined, and it
    /// takes nothing off the limit.
    #[test]
    fn a_placed_document_without_a_size_holds_nothing_and_does_not_count_toward_the_limit() {
        let dir = Folder::new("flatten-files-flat");
        let (mut d, id) = linked_frame(&dir.file("frame.vectorcraft"), "flatten-files-flat");
        let link = |d: &Document| match &d.node(id).unwrap().kind {
            NodeKind::PlacedDocument(p) => p.clone(),
            _ => panic!("a placed document"),
        };
        let mut files = Files::new();
        assert!(files.placed(&d, &link(&d)).strokes);
        if let NodeKind::PlacedDocument(p) = &mut d.node_mut(id).unwrap().kind {
            p.height = 0.0;
        }
        assert_eq!(files.placed(&d, &link(&d)), Holds::default());

        let before = d.clone();
        files.left = 100;
        files.open(&mut d, id, None).unwrap();
        assert!(d == before && files.stays(id), "it stays linked");
        assert_eq!(files.left, 100);
    }

    /// The art drawn for a symbol instance with an effect on its fill holds the copies of a Repeat
    /// in the symbol, and each copy counts toward the limit.
    #[test]
    fn the_drawn_copies_of_a_repeat_in_a_symbol_count_toward_the_limit() {
        let mut s = session();
        let tile = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 9, "height": 9})).unwrap()["id"].clone();
        let repeat = s.execute("object.repeat.grid", &json!({"ids": [tile], "rows": 3, "cols": 3})).unwrap()["id"].as_u64().unwrap();
        let mut d = Document::clone(&s.doc().unwrap().doc);
        let art = d.remove(NodeId(repeat)).unwrap();
        d.symbols.push(Symbol { dynamic: false, name: "Tiles".into(), art });
        let id = d.alloc_id();
        let mut n = Node::new(id, NodeKind::SymbolInstance { symbol: "Tiles".into(), xf: Affine::IDENTITY });
        *n.appearance = Appearance::basic(Paint::None, Paint::None, 0.0);
        n.appearance.items[0].effects_mut().push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 3}), visible: true });
        d.insert(Some(d.layers[0].id), 0, n).unwrap();

        let before = d.clone();
        let mut files = Files { left: 100, ..Files::new() };
        files.open_symbol(&mut d, id, &FlattenOptions::default()).unwrap();
        let made = d.node(id).unwrap().count_with_masks() as u64;
        assert!(made > 9, "nine copies: {made}");
        assert_eq!(files.left, 100 - made);

        d = before.clone();
        let mut files = Files { left: made - 1, ..Files::new() };
        assert!(files.open_symbol(&mut d, id, &FlattenOptions::default()).unwrap_err().to_string().contains("too many objects"));
        assert!(d == before, "a refused symbol changes nothing");
    }

    /// A symbol instance whose art has an effect that can't be applied, here in an envelope that the
    /// effect on the instance's fill evaluates, is refused where it shows. A hidden one stays an
    /// instance and takes nothing off the limit. Without [`FlattenOptions::whole_effects`] the art
    /// drawn for it takes its place.
    #[test]
    fn an_instance_with_an_incomplete_effect_is_refused_or_stays() {
        let mut s = session();
        let tile = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 9, "height": 9})).unwrap()["id"].as_u64().unwrap();
        s.edit("Set up", |d, _| {
            let missing = Effect { id: "plugin.test.engine.absent".into(), params: json!({}), visible: true };
            d.node_mut(NodeId(tile)).unwrap().appearance.effects.push(missing);
            Ok(())
        })
        .unwrap();
        let envelope = s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": 20})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.envelope.options", &json!({"distortAppearance": true})).unwrap();
        let mut d = Document::clone(&s.doc().unwrap().doc);
        let art = d.remove(NodeId(envelope)).unwrap();
        d.symbols.push(Symbol { dynamic: false, name: "Bent".into(), art });
        let id = d.alloc_id();
        let mut n = Node::new(id, NodeKind::SymbolInstance { symbol: "Bent".into(), xf: Affine::IDENTITY });
        *n.appearance = Appearance::basic(Paint::None, Paint::None, 0.0);
        n.appearance.items[0].effects_mut().push(Effect { id: "path.offsetPath".into(), params: json!({"offset": 3}), visible: true });
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        let whole = FlattenOptions { whole_effects: true, ..FlattenOptions::default() };

        let shown = d.clone();
        let error = Files::new().open_symbol(&mut d, id, &whole).unwrap_err().to_string();
        assert!(error.contains(EFFECT_INCOMPLETE), "{error}");
        assert!(d == shown, "a refused symbol changes nothing");

        d.node_mut(id).unwrap().visible = false;
        let hidden = d.clone();
        let mut files = Files { left: 100, ..Files::new() };
        files.open_symbol(&mut d, id, &whole).unwrap();
        assert!(d == hidden, "a hidden instance stays");
        assert_eq!(files.left, 100);

        files.open_symbol(&mut d, id, &FlattenOptions::default()).unwrap();
        assert!(matches!(d.node(id).unwrap().kind, NodeKind::Group { .. }), "the drawn art");

        d = shown;
        d.node_mut(id).unwrap().opacity = 0.0;
        let clear = d.clone();
        let mut files = Files { left: 100, ..Files::new() };
        files.open_symbol(&mut d, id, &whole).unwrap();
        assert!(d == clear, "a visible instance at 0% opacity stays");
        assert_eq!(files.left, 100);

        let instance = d.remove(id).unwrap();
        let mut group = Node::group(d.alloc_id(), vec![instance]);
        group.knockout = vectorcraft_doc::Knockout::On;
        d.insert(Some(d.layers[0].id), 0, group).unwrap();
        let knockout = d.clone();
        let error = Files::new().open_symbol(&mut d, id, &whole).unwrap_err().to_string();
        assert!(error.contains(EFFECT_INCOMPLETE), "{error}");
        assert!(d == knockout, "a refused instance in a knockout group changes nothing");
    }

    /// A file looked at as the deepest one read is looked into again when it is placed directly.
    #[test]
    fn a_file_at_the_depth_limit_is_looked_into_again_nearer_the_top() {
        let dir = Folder::new("flatten-files-depth");
        let mut deepest = session();
        let p = json!({"x": 20, "y": 80, "text": "HH", "size": 60, "font": vectorcraft_text::FALLBACK_FAMILY});
        deepest.execute("text.create", &p).unwrap();
        let mut inner = dir.file("deepest.vectorcraft");
        deepest.execute("document.save", &json!({"path": inner})).unwrap();
        let mut chain = vec![];
        for i in 0..=MAX_DEPTH {
            let mut s = session();
            let id = s.execute("file.place", &json!({"path": inner, "at": [200, 150]})).unwrap()["ids"][0].as_u64().unwrap();
            inner = dir.file(&format!("around-{i}.vectorcraft"));
            s.execute("document.save", &json!({"path": inner})).unwrap();
            let d = Document::clone(&s.doc().unwrap().doc);
            let Some(NodeKind::PlacedDocument(p)) = d.node(NodeId(id)).map(|n| n.kind.clone()) else { panic!("a placed document") };
            chain.push((d, p));
        }
        let mut files = Files::new();
        // `chain[i]` places a file that `i` files surround the type in.
        let (d, p) = &chain[MAX_DEPTH];
        assert!(!files.placed(d, p).text, "too deep to be read");
        let (d, p) = &chain[1];
        assert!(files.placed(d, p).text);
        // A file in the art of an opened one is a file deeper than when it is placed directly.
        let (d, p) = &chain[MAX_DEPTH - 1];
        assert!(files.placed_within(d, p, None).text, "the deepest file read");
        files.opened.insert(NodeId(1), vec!["around".into()]);
        assert!(!files.placed_within(d, p, Some(NodeId(1))).text, "too deep in an opened file");
    }

    #[test]
    fn the_unread_warning_counts_placed_documents() {
        assert_eq!(unread_warning(0), None);
        assert!(unread_warning(1).unwrap().starts_with("1 placed document can"));
        assert!(unread_warning(3).unwrap().starts_with("3 placed documents can"));
    }
}
