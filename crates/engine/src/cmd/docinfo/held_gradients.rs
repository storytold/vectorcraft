//! The gradients that an object on the layers contains in art outside the layers: the art of its
//! opacity mask, and the art of the symbols it shows as an instance or as inline graphics in type.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use vectorcraft_doc::symbol_overrides::{apply, part};
use vectorcraft_doc::{Document, Node, NodeKind, SymbolOverride};

use super::{draws, object_paints};

/// The names of some gradients ([`super::gradient_label`]) and where they come from
/// ([`super::gradient_source`]), each once.
#[derive(Default)]
pub(super) struct Gradients {
    pub names: Vec<String>,
    pub sources: Vec<String>,
}

impl Gradients {
    fn extend(&mut self, more: Self) {
        self.names.extend(more.names);
        self.sources.extend(more.sources);
    }
}

/// The objects of a symbol's art that an instance changes, as it shows them, by the address of the
/// object in the art.
type Changes = HashMap<*const Node, Node>;

/// The names and the sources found so far.
#[derive(Default)]
struct Seen {
    names: HashSet<String>,
    sources: HashSet<String>,
}

impl Seen {
    /// Those of `more` not found before, which count as found from now on.
    fn new_in(&mut self, more: &Gradients) -> Gradients {
        Gradients {
            names: more.names.iter().filter(|n| self.names.insert((*n).clone())).cloned().collect(),
            sources: more.sources.iter().filter(|s| self.sources.insert((*s).clone())).cloned().collect(),
        }
    }
}

/// The art of a symbol of the document, as an instance that changes no part of it shows it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct SymbolArt<'a> {
    name: &'a str,
    /// Whether a Repeater paints the art in one solid color. The opacity masks in it still apply.
    colored: bool,
}

/// An object, or the art of a symbol, still to be read.
enum Pending<'a> {
    Object {
        node: &'a Node,
        changes: Option<Rc<Changes>>,
        /// The root of a mask's or a symbol's art, which draws even when it is hidden.
        root: bool,
        /// Whether a Repeater paints the object in one solid color. Its opacity mask still applies.
        colored: bool,
    },
    Symbol(SymbolArt<'a>),
}

/// A part of some art, in paint order.
#[derive(Clone)]
enum Part<'a> {
    /// The gradients an object paints that no object before it in the art does.
    Own(Rc<Gradients>),
    /// A symbol the art shows.
    Symbol(SymbolArt<'a>),
}

#[cfg(test)]
thread_local! {
    /// Tests: how many objects [`HeldGradients::parts`] read on this thread.
    static OBJECTS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The members of `n`, an object of `d`, that draw what they contain, as `changes` shows them. A compound path and a
/// compound shape draw the outlines inside them in their own paint, a Repeater does not draw its
/// boundary or a source that no area of its template names, and a clipping path without paint only
/// clips.
fn drawn_members<'a>(d: &Document, n: &'a Node, changes: Option<&Changes>) -> Vec<&'a Node> {
    if matches!(n.kind, NodeKind::Compound { .. }) || n.is_compound_shape() {
        return vec![];
    }
    if let NodeKind::Repeat(spec) = &n.kind {
        // A Template does not draw the sources that match none of its areas.
        let drawn: HashSet<_> = spec.drawn_art(Some(d)).iter().map(Arc::as_ptr).collect();
        return spec.repeated().iter().filter(|c| drawn.contains(&Arc::as_ptr(c))).map(|c| &**c).collect();
    }
    let members = n.children().map_or(&[][..], |c| c.as_slice());
    let skipped = members.first().is_some_and(|clip| {
        n.clips() && {
            let paint = changes.and_then(|c| c.get(&Arc::as_ptr(clip))).unwrap_or(clip).clip_paint();
            paint.background.is_none() && paint.fill.is_none() && paint.stroke.is_none()
        }
    });
    members.iter().skip(usize::from(skipped)).map(|c| &**c).collect()
}

/// Whether `n` is a Repeater that paints its copies in the solid colors it samples.
fn colors_members(n: &Node) -> bool {
    matches!(&n.kind, NodeKind::Repeat(spec) if spec.samples_colors())
}

/// Finds the gradients objects contain in masks and symbols. The art of a symbol is read once for all
/// the instances that change no part of it, whatever masks they have and wherever they are.
pub(super) struct HeldGradients<'a> {
    d: &'a Document,
    spots: &'a HashSet<&'a str>,
    /// The members of the compound paths on the layers.
    members: &'a HashSet<*const Node>,
    /// The objects on the layers that draw what they contain ([`drawn_members`]), with whether a
    /// Repeater around them paints them in one solid color.
    drawn: HashMap<*const Node, bool>,
    /// Each symbol's art by name: the first of two symbols with one name, as [`Document::symbol`].
    symbols: HashMap<&'a str, &'a Node>,
    /// The gradients of each object read so far, as the document has it.
    own: HashMap<*const Node, Rc<Gradients>>,
    /// The symbols each type object read so far shows inline.
    inline: HashMap<*const Node, Rc<[&'a str]>>,
    changes: HashMap<*const Node, Rc<Changes>>,
    /// The parts of each symbol's art read so far ([`Self::parts`]).
    art: HashMap<SymbolArt<'a>, Rc<[Part<'a>]>>,
    /// The gradients in the art of each symbol that an object on the layers shows, those of the
    /// symbols in that art included.
    whole: HashMap<SymbolArt<'a>, Rc<Gradients>>,
}

impl<'a> HeldGradients<'a> {
    pub fn new(d: &'a Document, spots: &'a HashSet<&'a str>, members: &'a HashSet<*const Node>) -> Self {
        let mut symbols: HashMap<&str, &Node> = HashMap::new();
        for s in d.symbols.iter() {
            symbols.entry(s.name.as_str()).or_insert(&*s.art);
        }
        let mut drawn = HashMap::new();
        let mut pending: Vec<(&Node, bool)> = d.layers.iter().map(|l| (&**l, false)).collect();
        while let Some((n, colored)) = pending.pop() {
            drawn.insert(std::ptr::from_ref(n), colored);
            pending.extend(drawn_members(d, n, None).into_iter().map(|c| (c, colored || colors_members(n))));
        }
        Self {
            d,
            spots,
            members,
            drawn,
            symbols,
            own: HashMap::new(),
            inline: HashMap::new(),
            changes: HashMap::new(),
            art: HashMap::new(),
            whole: HashMap::new(),
        }
    }

    /// Adds to `names` and `sources`, the gradients object `n` paints itself, those it contains
    /// ([`Self::of`]), each once. `n` is an object that draws.
    pub fn add_to(&mut self, n: &'a Node, names: &mut Vec<String>, sources: &mut Vec<String>) {
        let Some(&colored) = self.drawn.get(&std::ptr::from_ref(n)) else { return };
        let held = self.of(n, colored);
        for (used, held) in [(names, &held.names), (sources, &held.sources)] {
            let own = used.len();
            for name in held {
                if !used[..own].contains(name) {
                    used.push(name.clone());
                }
            }
        }
    }

    /// The gradients that `n` contains in its opacity mask and in the art of the symbols it shows,
    /// those nested in that art included. A Repeater around `n` paints it in one solid color when
    /// `colored`.
    fn of(&mut self, n: &'a Node, colored: bool) -> Gradients {
        let mut pending = vec![];
        self.push_held(n, colored, &mut pending);
        let (mut found, mut seen) = (Gradients::default(), Seen::default());
        for part in self.parts(pending) {
            let more = match part {
                Part::Own(own) => own,
                Part::Symbol(s) => self.whole(s),
            };
            found.extend(seen.new_in(&more));
        }
        found
    }

    /// The gradients in the art of symbol `s` and of the symbols in it, in paint order. A symbol that
    /// shows itself is taken once.
    fn whole(&mut self, s: SymbolArt<'a>) -> Rc<Gradients> {
        if let Some(found) = self.whole.get(&s) {
            return found.clone();
        }
        let (mut found, mut seen) = (Gradients::default(), Seen::default());
        let mut taken = HashSet::new();
        let mut pending = vec![Part::Symbol(s)];
        while let Some(part) = pending.pop() {
            match part {
                Part::Own(own) => found.extend(seen.new_in(&own)),
                Part::Symbol(s) if taken.insert(s) => pending.extend(self.art_parts(s).iter().rev().cloned()),
                Part::Symbol(_) => {}
            }
        }
        let found = Rc::new(found);
        self.whole.insert(s, found.clone());
        found
    }

    /// The parts of the art of symbol `s`; none when the document has no such symbol.
    fn art_parts(&mut self, s: SymbolArt<'a>) -> Rc<[Part<'a>]> {
        if let Some(parts) = self.art.get(&s) {
            return parts.clone();
        }
        let root = self.symbols.get(s.name).map(|&node| Pending::Object { node, changes: None, root: true, colored: s.colored });
        let parts: Rc<[Part<'a>]> = self.parts(root.into_iter().collect()).into();
        self.art.insert(s, parts.clone());
        parts
    }

    /// The parts of `pending` and of everything in it but the art of the symbols it shows unchanged,
    /// in paint order, each gradient and each symbol once. An object that a changed instance shows
    /// inside itself is read once.
    fn parts(&mut self, mut pending: Vec<Pending<'a>>) -> Vec<Part<'a>> {
        let mut parts = vec![];
        let (mut seen, mut symbols) = (Seen::default(), HashSet::new());
        let mut read = HashSet::new();
        while let Some(next) = pending.pop() {
            let (node, changes, root, colored) = match next {
                Pending::Object { node, changes, root, colored } => (node, changes, root, colored),
                Pending::Symbol(s) => {
                    if symbols.insert(s) {
                        parts.push(Part::Symbol(s));
                    }
                    continue;
                }
            };
            let at = std::ptr::from_ref(node);
            if !read.insert((at, changes.as_ref().map(Rc::as_ptr), colored)) {
                continue;
            }
            #[cfg(test)]
            OBJECTS_READ.with(|n| n.set(n.get() + 1));
            let changed = changes.as_ref().and_then(|c| c.get(&at));
            let shown = changed.unwrap_or(node);
            if !draws(shown) && !(root && shown.opacity > 0.0) {
                continue;
            }
            if !colored {
                let own = match changed {
                    Some(n) => Rc::new(self.gradients_of(n)),
                    None => match self.own.get(&at) {
                        Some(own) => own.clone(),
                        None => {
                            let own = Rc::new(self.gradients_of(node));
                            self.own.insert(at, own.clone());
                            own
                        }
                    },
                };
                let own = seen.new_in(&own);
                if !own.names.is_empty() || !own.sources.is_empty() {
                    parts.push(Part::Own(Rc::new(own)));
                }
            }
            for child in drawn_members(self.d, node, changes.as_deref()).into_iter().rev() {
                pending.push(Pending::Object { node: child, changes: changes.clone(), root: false, colored: colored || colors_members(node) });
            }
            self.push_held(node, colored, &mut pending);
        }
        parts
    }

    fn gradients_of(&self, n: &Node) -> Gradients {
        let [_, _, names, sources] = object_paints(self.d, self.spots, self.members, n);
        Gradients { names, sources }
    }

    /// Adds the roots of the art that `n` shows from its opacity mask and its symbols. A guide shows
    /// none, and a disabled mask is not applied. A Repeater that paints `n` in one solid color
    /// (`colored`) paints the art of its symbol in it too, but no mask and no inline graphic.
    fn push_held(&mut self, n: &'a Node, colored: bool, pending: &mut Vec<Pending<'a>>) {
        if n.is_guide() {
            return;
        }
        let extras = n.extras();
        if let Some(mask) = extras.mask.as_deref().filter(|m| !m.disabled) {
            pending.push(Pending::Object { node: &mask.art, changes: None, root: true, colored: false });
        }
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => {
                if let Some(art) = self.symbols.get(symbol.as_str()).copied() {
                    let colored = colored || extras.repeater_color.is_some();
                    pending.push(match self.changes_of(art, n) {
                        Some(changes) => Pending::Object { node: art, changes: Some(changes), root: true, colored },
                        None => Pending::Symbol(SymbolArt { name: symbol, colored }),
                    });
                }
            }
            NodeKind::Text(t) if t.runs.iter().any(|r| r.inline.is_some()) => {
                for &name in self.inline_symbols(n, t).iter().rev() {
                    pending.push(Pending::Symbol(SymbolArt { name, colored: false }));
                }
            }
            _ => {}
        }
    }

    /// The parts of symbol art `art` that `inst` changes, as it shows them.
    fn changes_of(&mut self, art: &'a Node, inst: &'a Node) -> Option<Rc<Changes>> {
        let overrides = &inst.extras().symbol_overrides;
        if overrides.is_empty() {
            return None;
        }
        let changes = self.changes.entry(std::ptr::from_ref(inst)).or_insert_with(|| {
            let mut changes = Changes::new();
            for o in overrides {
                let Some(source) = part(art, &o.path) else { continue };
                let shown = changes.entry(std::ptr::from_ref(source)).or_insert_with(|| source.clone());
                // An empty path names `shown` itself, so several changes to one part add up.
                apply(shown, &[SymbolOverride { path: vec![], ..o.clone() }]);
            }
            Rc::new(changes)
        });
        Some(changes.clone())
    }

    /// The symbols whose art the layout of type object `n` (`t`) places as inline graphics.
    fn inline_symbols(&mut self, n: &'a Node, t: &'a vectorcraft_doc::TextObject) -> Rc<[&'a str]> {
        let d = self.d;
        self.inline
            .entry(std::ptr::from_ref(n))
            .or_insert_with(|| {
                let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &d.inline_resolved(t));
                layout.inlines.iter().filter_map(|g| Some(t.runs.get(g.run)?.inline.as_ref()?.symbol.as_str())).collect()
            })
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use vectorcraft_doc::{NodeId, OpacityMask, SymbolOverride};

    use super::OBJECTS_READ;
    use crate::Session;

    fn ramp(kind: &str) -> Value {
        json!({"kind": kind, "stops": [{"offset": 0, "color": "#000"}, {"offset": 1, "color": "#fff"}]})
    }

    /// A new session with the gradient swatch `Ramp`.
    fn session() -> Session {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 400})).unwrap();
        s.execute("swatch.new", &json!({"name": "Ramp", "gradient": ramp("linear")})).unwrap();
        s
    }

    /// A black square named `name`, without a stroke.
    fn square(s: &mut Session, name: &str) -> NodeId {
        let id = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [id], "color": "#000000"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [id], "none": true})).unwrap();
        s.execute("layer.setProps", &json!({"id": id, "name": name})).unwrap();
        NodeId(id)
    }

    fn fill(s: &mut Session, id: NodeId, kind: &str) {
        s.execute("paint.setFill", &json!({"ids": [id.0], "gradient": ramp(kind)})).unwrap();
    }

    /// Makes object `art` the opacity mask of `owner`.
    fn mask(s: &mut Session, owner: NodeId, art: NodeId) {
        s.edit("Mask", |d, _| {
            let art = d.remove(art)?;
            d.node_mut(owner).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new((*art).clone(), true)));
            Ok(())
        })
        .unwrap();
    }

    /// Makes symbol `name` of `art` → the instance that takes its place.
    fn symbol(s: &mut Session, name: &str, art: NodeId) -> NodeId {
        let id = s.execute("symbol.new", &json!({"name": name, "ids": [art.0]})).unwrap()["id"].as_u64().unwrap();
        s.execute("layer.setProps", &json!({"id": id, "name": name})).unwrap();
        NodeId(id)
    }

    fn info(s: &mut Session, selection_only: bool) -> Value {
        s.execute("document.info", &json!({"selectionOnly": selection_only, "category": "gradients"})).unwrap()
    }

    /// An object whose opacity mask holds art with a gradient is listed with its own gradients and
    /// the mask's, those in the mask of that art included. A disabled mask adds nothing; a mask whose
    /// art is one hidden object still applies, so it adds its gradients.
    #[test]
    fn a_masked_object_lists_the_gradients_of_its_mask() {
        let mut s = session();
        let (masked, art, inner, plain) = (square(&mut s, "Masked"), square(&mut s, "Art"), square(&mut s, "Inner"), square(&mut s, "Plain"));
        s.execute("paint.setFill", &json!({"ids": [masked.0], "swatch": "Ramp"})).unwrap();
        fill(&mut s, art, "radial");
        fill(&mut s, inner, "conic");
        mask(&mut s, art, inner);
        mask(&mut s, masked, art);
        s.execute("select.set", &json!({"ids": [masked.0, plain.0]})).unwrap();
        for selection_only in [false, true] {
            let i = info(&mut s, selection_only);
            let gradients = json!(["Ramp", "Radial gradient", "Conic gradient"]);
            let entry = json!({"id": masked.0, "name": "Masked", "gradients": gradients, "kinds": [null, "radial", "conic"]});
            assert_eq!(i["gradientObjects"], json!([entry]), "selectionOnly {selection_only}");
            assert_eq!(i["gradientNames"], json!(["Conic gradient", "Radial gradient", "Ramp"]));
            assert_eq!(i["objects"]["gradients"], 1);
            assert_eq!(i["sections"][0]["rows"], json!([["Masked", "Ramp, Radial gradient, Conic gradient"]]));
        }
        // The object stays listed while its mask is edited, when a layer holds a copy of the mask's art.
        s.execute("transparency.editOpacityMask", &json!({"id": masked.0})).unwrap();
        let i = info(&mut s, false);
        let listed = i["gradientObjects"].as_array().unwrap().iter().find(|o| o["id"] == masked.0).unwrap();
        assert_eq!(listed["gradients"], json!(["Ramp", "Radial gradient", "Conic gradient"]));
        s.execute("transparency.stopEditingOpacityMask", &json!({})).unwrap();
        let set = |s: &mut Session, disabled: bool, visible: bool| {
            s.edit("Mask", |d, _| {
                let mut extras = d.node_mut(masked).unwrap().extras_mut();
                let mask = extras.mask.as_deref_mut().unwrap();
                mask.disabled = disabled;
                std::sync::Arc::make_mut(&mut mask.art).visible = visible;
                Ok(())
            })
            .unwrap();
            info(s, false)["gradientNames"].clone()
        };
        assert_eq!(set(&mut s, true, true), json!(["Ramp"]));
        assert_eq!(set(&mut s, false, false), json!(["Conic gradient", "Radial gradient", "Ramp"]));
    }

    /// Each instance of a symbol whose art has a gradient is listed, one that shows it through
    /// another symbol or as an inline graphic in type included. A symbol no art shows adds nothing,
    /// and neither does a hidden instance.
    #[test]
    fn an_instance_lists_the_gradients_of_its_symbol() {
        let mut s = session();
        let art = square(&mut s, "Art");
        fill(&mut s, art, "radial");
        let mark = symbol(&mut s, "Mark", art);
        let outer = symbol(&mut s, "Outer", mark);
        let art = square(&mut s, "Unused art");
        fill(&mut s, art, "conic");
        let unused = symbol(&mut s, "Unused", art);
        s.execute("select.set", &json!({"ids": [unused.0]})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
        let placed = NodeId(s.execute("symbol.place", &json!({"name": "Mark", "x": 100, "y": 100})).unwrap()["id"].as_u64().unwrap());
        let word = NodeId(s.execute("text.create", &json!({"x": 0, "y": 200, "text": "Hi"})).unwrap()["id"].as_u64().unwrap());
        s.execute("text.insertInline", &json!({"id": word.0, "at": 1, "symbol": "Mark"})).unwrap();
        let listed = |s: &mut Session| -> Vec<(u64, Value)> {
            let i = info(s, false);
            assert_eq!(i["gradientNames"], json!(["Radial gradient"]));
            i["gradientObjects"].as_array().unwrap().iter().map(|o| (o["id"].as_u64().unwrap(), o["kinds"].clone())).collect()
        };
        let entry = |id: NodeId| (id.0, json!(["radial"]));
        assert_eq!(listed(&mut s), [entry(outer), entry(placed), entry(word)]);
        s.edit("Hide", |d, _| {
            d.node_mut(placed).unwrap().visible = false;
            Ok(())
        })
        .unwrap();
        assert_eq!(listed(&mut s), [entry(outer), entry(word)]);
    }

    /// The art of a symbol is read once for all its instances: those with opacity masks of their own,
    /// a plain one and those in the art of two other symbols.
    #[test]
    fn instances_with_masks_and_other_symbols_read_a_symbol_s_art_once() {
        let objects_read = |squares: usize| {
            let mut s = session();
            let art: Vec<u64> = (0..squares).map(|_| square(&mut s, "Art").0).collect();
            fill(&mut s, NodeId(art[0]), "radial");
            s.execute("select.set", &json!({"ids": art})).unwrap();
            let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
            let mark = symbol(&mut s, "Mark", group);
            symbol(&mut s, "First", mark);
            let place =
                |s: &mut Session| NodeId(s.execute("symbol.place", &json!({"name": "Mark", "x": 100, "y": 100})).unwrap()["id"].as_u64().unwrap());
            let again = place(&mut s);
            symbol(&mut s, "Second", again);
            place(&mut s);
            for _ in 0..3 {
                let (masked, art) = (place(&mut s), square(&mut s, "Mask"));
                fill(&mut s, art, "conic");
                mask(&mut s, masked, art);
            }
            OBJECTS_READ.set(0);
            let i = info(&mut s, false);
            let gradients: Vec<_> = i["gradientObjects"].as_array().unwrap().iter().map(|o| o["gradients"].clone()).collect();
            let (plain, masked) = (json!(["Radial gradient"]), json!(["Radial gradient", "Conic gradient"]));
            assert_eq!(gradients, [plain.clone(), plain.clone(), plain, masked.clone(), masked.clone(), masked]);
            OBJECTS_READ.get()
        };
        assert_eq!(objects_read(6) - objects_read(2), 4);
    }

    /// An instance of a dynamic symbol is listed with the gradients it shows: a part it paints in a
    /// solid color loses its gradient, a part it paints with a gradient gains one, and the other
    /// instances keep the symbol's.
    #[test]
    fn a_dynamic_instance_lists_the_gradients_it_shows() {
        let mut s = session();
        let (first, second) = (square(&mut s, "First"), square(&mut s, "Second"));
        fill(&mut s, first, "radial");
        let conic = square(&mut s, "Conic");
        fill(&mut s, conic, "conic");
        let paint = |s: &Session, id: NodeId| s.doc().unwrap().doc.node(id).unwrap().appearance.fill().unwrap().paint.clone();
        let (solid, gradient) = (paint(&s, second), paint(&s, conic));
        s.execute("select.set", &json!({"ids": [conic.0]})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
        s.execute("select.set", &json!({"ids": [first.0, second.0]})).unwrap();
        let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
        let plain = symbol(&mut s, "Pair", group);
        let own = NodeId(s.execute("symbol.place", &json!({"name": "Pair", "x": 100, "y": 100})).unwrap()["id"].as_u64().unwrap());
        let mut names = |overrides: Vec<SymbolOverride>| -> Vec<(u64, Value)> {
            s.edit("Override", |d, _| {
                d.node_mut(own).unwrap().extras_mut().symbol_overrides = overrides;
                Ok(())
            })
            .unwrap();
            let i = info(&mut s, false);
            i["gradientObjects"].as_array().unwrap().iter().map(|o| (o["id"].as_u64().unwrap(), o["gradients"].clone())).collect()
        };
        let part = |path: u32, paint: &vectorcraft_color::Paint| SymbolOverride { path: vec![path], fill: Some(paint.clone()), ..Default::default() };
        let kept = (plain.0, json!(["Radial gradient"]));
        assert_eq!(names(vec![part(0, &solid)]), std::slice::from_ref(&kept));
        assert_eq!(names(vec![part(0, &solid), part(1, &gradient)]), [kept.clone(), (own.0, json!(["Conic gradient"]))]);
        // Two changes to one part, as a file can hold, add up.
        let faded = SymbolOverride { path: vec![0], opacity: Some(0.5), ..Default::default() };
        assert_eq!(names(vec![part(0, &solid), faded]), std::slice::from_ref(&kept));
        assert_eq!(names(vec![]), [kept, (own.0, json!(["Radial gradient"]))]);
    }

    /// An instance inside a compound shape, which draws in the shape's paint alone, and one colored
    /// by a Repeater show none of their symbol's gradients. Another instance above them is listed.
    #[test]
    fn instances_that_do_not_draw_their_symbol_s_paints_are_not_listed() {
        let mut s = session();
        let art = square(&mut s, "Art");
        fill(&mut s, art, "radial");
        let gradient = s.doc().unwrap().doc.node(art).unwrap().clone();
        let inside = symbol(&mut s, "Mark", art);
        let other = square(&mut s, "Other");
        s.execute("select.set", &json!({"ids": [inside.0, other.0]})).unwrap();
        let shape = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
        let place =
            |s: &mut Session| NodeId(s.execute("symbol.place", &json!({"name": "Mark", "x": 100, "y": 100})).unwrap()["id"].as_u64().unwrap());
        let (colored, plain) = (place(&mut s), place(&mut s));
        let solid = s.doc().unwrap().doc.node(other).unwrap().appearance.fill().unwrap().paint.clone();
        s.edit("Mark", |d, _| {
            d.node_mut(shape).unwrap().extras_mut().compound_shape = true;
            d.node_mut(colored).unwrap().extras_mut().repeater_color = Some(Box::new(solid));
            Ok(())
        })
        .unwrap();
        let i = info(&mut s, false);
        let ids: Vec<_> = i["gradientObjects"].as_array().unwrap().iter().map(|o| o["id"].as_u64().unwrap()).collect();
        assert_eq!(ids, [plain.0]);
        // The mask of an object in the symbol's art still applies to the colored instance.
        s.edit("Mask", |d, _| {
            std::sync::Arc::make_mut(&mut d.symbols[0].art).extras_mut().mask = Some(Box::new(OpacityMask::new(gradient.clone(), true)));
            Ok(())
        })
        .unwrap();
        let i = info(&mut s, false);
        let ids: Vec<_> = i["gradientObjects"].as_array().unwrap().iter().map(|o| o["id"].as_u64().unwrap()).collect();
        assert_eq!(ids, [colored.0, plain.0]);
    }

    /// A clipping path without paint is not listed with the gradient of its mask, which the clip
    /// does not read. With a stroke it is.
    #[test]
    fn a_clipping_path_lists_its_mask_only_when_it_paints() {
        let mut s = session();
        let (under, clip, art) = (square(&mut s, "Under"), square(&mut s, "Clip"), square(&mut s, "Art"));
        fill(&mut s, art, "radial");
        mask(&mut s, clip, art);
        s.execute("select.set", &json!({"ids": [under.0, clip.0]})).unwrap();
        s.execute("object.clippingMask.make", &json!({})).unwrap();
        assert_eq!(info(&mut s, false)["gradientObjects"], json!([]));
        s.execute("paint.setStroke", &json!({"ids": [clip.0], "color": "#000000"})).unwrap();
        let i = info(&mut s, false);
        let ids: Vec<_> = i["gradientObjects"].as_array().unwrap().iter().map(|o| o["id"].as_u64().unwrap()).collect();
        assert_eq!(ids, [clip.0]);
    }

    /// A symbol of a Repeater lists the gradients of the art it copies and not that of its boundary,
    /// which does not draw. A Repeater that samples its colors draws none of them, and an instance in
    /// it none of its symbol's.
    #[test]
    fn a_repeater_lists_the_gradients_its_copies_draw() {
        for (colorizer, gradients) in [(None, vec![json!(["Conic gradient"])]), (Some("backdropContent"), vec![])] {
            let mut s = session();
            let (boundary, art) = (square(&mut s, "Boundary"), square(&mut s, "Art"));
            fill(&mut s, boundary, "radial");
            fill(&mut s, art, "conic");
            let mark = symbol(&mut s, "Mark", art);
            s.execute("select.set", &json!({"ids": [boundary.0, mark.0]})).unwrap();
            let mut params = json!({"boundary": boundary.0});
            if let Some(c) = colorizer {
                params["colorizer"] = json!(c);
            }
            let repeater = NodeId(s.execute("object.repeater.make", &params).unwrap()["id"].as_u64().unwrap());
            let listed = |s: &mut Session, id: NodeId| -> Vec<Value> {
                let i = info(s, false);
                i["gradientObjects"].as_array().unwrap().iter().filter(|o| o["id"] == id.0).map(|o| o["gradients"].clone()).collect()
            };
            assert_eq!(listed(&mut s, mark), gradients, "the instance, {colorizer:?}");
            let whole = symbol(&mut s, "Whole", repeater);
            assert_eq!(listed(&mut s, whole), gradients, "the symbol of the Repeater, {colorizer:?}");
        }
    }

    /// Symbols that show each other end the search, with the gradients of both listed for an
    /// instance of either.
    #[test]
    fn symbols_that_show_each_other_list_the_gradients_of_both() {
        let mut s = session();
        let mut made = vec![];
        for (name, kind) in [("One", "radial"), ("Two", "conic")] {
            let (a, b) = (square(&mut s, name), square(&mut s, name));
            fill(&mut s, a, kind);
            s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
            let group = NodeId(s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap());
            made.push(symbol(&mut s, name, group));
        }
        // The plain square of each symbol becomes an instance of the other, as a damaged file can hold.
        // An edit refuses the loop, so the test writes it into the document.
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let instances: Vec<_> = made.iter().map(|id| d.node(*id).unwrap().clone()).collect();
        for (symbol, instance) in d.symbols.iter_mut().zip(instances.into_iter().rev()) {
            let art = std::sync::Arc::make_mut(&mut symbol.art).children_mut().unwrap();
            art[1] = std::sync::Arc::new(instance);
        }
        let i = info(&mut s, false);
        let gradients: Vec<_> = i["gradientObjects"].as_array().unwrap().iter().map(|o| o["gradients"].clone()).collect();
        assert_eq!(gradients, [json!(["Radial gradient", "Conic gradient"]), json!(["Conic gradient", "Radial gradient"])]);
    }
}
