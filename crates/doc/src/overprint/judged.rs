//! Overprints in the art of symbols whose instances give it paints of their own: each overprinting fill
//! and stroke overprints or knocks out by the paint that the instance draws it with.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use vectorcraft_color::{BlendMode, Color, Paint};

use super::{DiscardWhite, any_overprints};
use crate::symbol_overrides::recolors_art;
use crate::{AppearanceItem, Document, Node, NodeId, NodeKind, StrokeLayer};

/// On an object whose art Separations Preview makes in the object's own colors and separates afterward: what
/// happens to the overprinting paints of that art that put no ink on the visible plates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InklessOverprints {
    /// They are left out. With `follows_strokes`, an effect around the art follows its strokes, so a stroke that
    /// is left out is still measured.
    LeftOut { follows_strokes: bool },
    /// They stay, because the object is in a knockout group, where they knock out what is below them.
    KnockOut,
}

/// How the overprints in the art of a symbol were prepared for drawing. The root of the art has it
/// ([`crate::NodeExtras::overprint_judge`]).
#[derive(Clone, Debug, PartialEq)]
pub enum OverprintJudge {
    /// They are drawn with Darken ([`super::darken_overprints`]) in their own colors. Art that an instance
    /// repaints is judged again by its new paints ([`judge_again`]).
    Paints(Arc<PaintJudge>),
    /// The paints show what some plates print of them. The art of an instance that repaints it is made in
    /// the document's own colors and separated afterward.
    Plates,
}

/// What decides whether a paint that overprints is drawn with Darken or knocks out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaintJudge {
    white: DiscardWhite,
    /// The overprinting strokes, by their object and their place among its strokes, whose brush has marks with ink
    /// under a white paint. An instance can add a fill to an object, which leaves that place as it is. Those marks decide by themselves. Any other stroke knocks out with a white paint.
    marked: HashSet<(NodeId, usize)>,
    /// The art is for output whose overprints are drawn with Darken alone ([`Self::keep_in_output`]).
    output: bool,
}

impl PaintJudge {
    /// The judge of symbol art `art` with Discard White Overprint as `white` says. `by_marks` is as in
    /// [`super::darken_overprints`]. It is asked about each overprinting brushed stroke in a white paint.
    pub fn of(art: &Node, white: DiscardWhite, by_marks: impl Fn(&Node, &StrokeLayer) -> bool) -> Self {
        let mut marked = HashSet::new();
        if white.on {
            art.walk(&mut |n| {
                let frame = match &n.kind {
                    NodeKind::Text(t) => t.type_path_paint.as_deref(),
                    _ => None,
                };
                let strokes = n.appearance.items.iter().chain(frame.into_iter().flat_map(|a| &a.items)).filter(|item| !item.is_fill());
                for (i, item) in strokes.enumerate() {
                    if let AppearanceItem::Stroke(s) = item
                        && s.overprint
                        && s.brush.is_some()
                    {
                        let painted = StrokeLayer { paint: Paint::solid(Color::cmyk(0.0, 0.0, 0.0, 0.0)), ..s.clone() };
                        if by_marks(n, &painted) {
                            marked.insert((n.id, i));
                        }
                    }
                }
            });
        }
        Self { white, marked, output: false }
    }

    /// Keep this judge on `art`, symbol art that [`super::darken_overprints`] has changed for output that draws
    /// overprints with Darken alone. The flags of its fills, strokes and images are cleared, as
    /// [`super::clear_appearance_overprints`] does. Only a white that knocks out keeps its flag, which has no effect
    /// with Discard White Overprint on, so that it can overprint in the paint of an instance.
    pub fn keep_in_output(self, art: &mut Arc<Node>) {
        clear_drawn(art);
        Arc::make_mut(art).extras_mut().overprint_judge = Some(OverprintJudge::Paints(Arc::new(Self { output: true, ..self })));
    }

    /// Draw overprinting `item` with Darken, or let it knock out, as its paint says. One with a blend mode
    /// of its own keeps it. `marked` tells whether the marks of its brush decide, and not a white paint.
    fn judge(&self, item: &mut AppearanceItem, marked: bool) {
        let white = self.white.discards(item.paint());
        let settled = if item.darkened() && white && !marked {
            (BlendMode::Normal, false)
        } else if !white && item.blend() == BlendMode::Normal {
            (BlendMode::Darken, true)
        } else {
            return;
        };
        match item {
            AppearanceItem::Fill(l) => (l.blend, l.darkened) = settled,
            AppearanceItem::Stroke(l) => (l.blend, l.darkened) = settled,
        }
        if self.output {
            *item.overprint_mut() = !item.darkened();
        }
    }

    /// [`Self::judge`] for the overprinting fills and strokes of `n` and its members.
    fn judge_art(&self, n: &mut Node) {
        let id = n.id;
        let frame = match &mut n.kind {
            NodeKind::Text(t) => t.type_path_paint.as_deref_mut(),
            _ => None,
        };
        let rows = n.appearance.items.iter_mut().chain(frame.into_iter().flat_map(|a| &mut a.items));
        let mut strokes = 0;
        for item in rows {
            let marked = !item.is_fill() && self.marked.contains(&(id, strokes));
            strokes += usize::from(!item.is_fill());
            if overprinting(item) {
                self.judge(item, marked);
            }
        }
        for c in n.children_mut().into_iter().flatten().filter(|c| holds_judged(c)) {
            self.judge_art(Arc::make_mut(c));
        }
    }
}

/// Whether `item` was set to overprint before its art was prepared.
fn overprinting(item: &AppearanceItem) -> bool {
    item.overprint() || item.darkened()
}

/// Whether `n` or one of its members has a fill or stroke that is judged.
fn holds_judged(n: &Node) -> bool {
    let frame = match &n.kind {
        NodeKind::Text(t) => t.type_path_paint.as_deref(),
        _ => None,
    };
    n.appearance.items.iter().chain(frame.into_iter().flat_map(|a| &a.items)).any(overprinting)
        || n.children().is_some_and(|c| c.iter().any(|c| holds_judged(c)))
}

/// Clear the overprint flags of the images in `a`'s subtree, and of its fills and strokes that have a blend mode.
fn clear_drawn(a: &mut Arc<Node>) {
    if !a.has_overprint() {
        return;
    }
    let n = Arc::make_mut(a);
    let frame = match &mut n.kind {
        NodeKind::Text(t) => t.type_path_paint.as_deref_mut(),
        _ => None,
    };
    for item in n.appearance.items.iter_mut().chain(frame.into_iter().flat_map(|a| &mut a.items)) {
        if item.blend() != BlendMode::Normal {
            *item.overprint_mut() = false;
        }
    }
    if n.extras().colorize_overprint {
        n.extras_mut().colorize_overprint = false;
    }
    n.children_mut().into_iter().flatten().for_each(clear_drawn);
}

/// Judge the overprinting fills and strokes of `art`, the art of a symbol with the paints of an instance
/// on it, by the paints they have now. Changes nothing in a document whose overprints were not prepared
/// for drawing. The text renderer judges characters as it draws them, and a colorized image
/// keeps how the symbol's art draws it, because an instance does not change its color.
pub(crate) fn judge_again(art: &mut Node) {
    if let Some(OverprintJudge::Paints(judge)) = art.extras().overprint_judge.clone()
        && holds_judged(art)
    {
        judge.judge_art(art);
    }
}

/// The names of the symbols whose art holds anything set to overprint ([`any_overprints`]), in it or in
/// the symbols that the instances in it show. The first symbol of a name counts.
pub fn overprinting_symbols(doc: &Document) -> BTreeSet<String> {
    RecoloredOverprints::of(doc.symbols.iter().map(|s| (s.name.as_str(), &*s.art))).overprinting
}

/// The symbols that overprint, and those whose art shows them in other colors.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RecoloredOverprints {
    /// The symbols of [`overprinting_symbols`].
    overprinting: BTreeSet<String>,
    /// The symbols whose art has an instance that changes the colors of one of `overprinting`
    /// ([`recolors_art`]), in it or in the symbols that the instances in it show.
    holders: BTreeSet<String>,
}

impl RecoloredOverprints {
    /// Those among `symbols`, each given by its name and its art. The first symbol of a name counts.
    pub fn of<'a>(symbols: impl IntoIterator<Item = (&'a str, &'a Node)>) -> Self {
        let mut seen = HashSet::new();
        let mut shown_in: HashMap<&str, Vec<&str>> = HashMap::new();
        let (mut overprinting, mut recolored) = (vec![], vec![]);
        for (name, art) in symbols.into_iter().filter(|(name, _)| seen.insert(*name)) {
            // Preparing the art for plates can take the overprint off a character.
            if any_overprints(art) || art.extras().overprint_judge.is_some() {
                overprinting.push(name);
            }
            art.walk(&mut |n| {
                if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                    shown_in.entry(symbol).or_default().push(name);
                    if recolors_art(n) {
                        recolored.push((symbol.as_str(), name));
                    }
                }
            });
        }
        let with_those_around = |mut next: Vec<&'a str>| {
            let mut found = BTreeSet::new();
            while let Some(name) = next.pop() {
                if found.insert(name.to_owned()) {
                    next.extend(shown_in.get(name).into_iter().flatten().copied());
                }
            }
            found
        };
        let overprinting = with_those_around(overprinting);
        let holders = recolored.into_iter().filter(|(symbol, _)| overprinting.contains(*symbol)).map(|(_, holder)| holder).collect();
        Self { holders: with_those_around(holders), overprinting }
    }

    /// Whether the art of the symbol named `name` overprints, in it or in the symbols it shows.
    pub fn overprints(&self, name: &str) -> bool {
        self.overprinting.contains(name)
    }

    /// Whether the art of the symbol named `name` shows overprinting art that an instance in it, or in the
    /// symbols it shows, recolors.
    pub fn held_by(&self, name: &str) -> bool {
        self.holders.contains(name)
    }

    /// Whether `n` is an instance that recolors overprinting art, or one of a symbol that shows such an
    /// instance ([`Self::held_by`]).
    pub fn drawn_by(&self, n: &Node) -> bool {
        matches!(&n.kind, NodeKind::SymbolInstance { symbol, .. } if self.held_by(symbol) || (self.overprints(symbol) && recolors_art(n)))
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_color::Swatch;

    use super::*;
    use crate::overprint::darken_overprints;
    use crate::symbol_overrides::instance_art;
    use crate::{Appearance, CharStyle, Symbol, SymbolOverride, TextObject};

    const WHITE: Color = Color::Cmyk { c: 0.0, m: 0.0, y: 0.0, k: 0.0 };
    const MAGENTA: Color = Color::Cmyk { c: 0.0, m: 1.0, y: 0.0, k: 0.0 };

    /// A document with the spot color "White Ink", and its Discard White Overprint, which is on.
    fn discards() -> DiscardWhite {
        let mut d = Document::new(10.0, 10.0);
        assert!(d.setup.discard_white_overprint, "on by default");
        d.swatches.push(Swatch { name: "White Ink".into(), paint: Paint::solid(WHITE), global: true, spot: true });
        DiscardWhite::of(&d)
    }

    /// A square with a fill and a stroke of `paint` that overprint, or only the latter with the brush `brush`.
    fn square(paint: &Paint, brush: Option<&str>) -> Node {
        let fill = if brush.is_some() { Paint::None } else { paint.clone() };
        let mut n = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(fill, paint.clone(), 1.0));
        n.appearance.items.iter_mut().for_each(|i| *i.overprint_mut() = true);
        n.appearance.stroke_mut().unwrap().brush = brush.map(Into::into);
        n
    }

    fn instance(symbol: &str) -> Node {
        Node::new(NodeId(2), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY })
    }

    /// `art` prepared for Overprint Preview, where only the brush "Marks" has art of its own.
    fn prepared(art: Node) -> Node {
        let mut made = Arc::new(art.clone());
        darken_overprints(&mut made, &discards(), &Default::default(), &|_, s| s.brush.as_deref() == Some("Marks"));
        let judge = PaintJudge::of(&art, discards(), |_, s| s.brush.as_deref() == Some("Marks"));
        Arc::make_mut(&mut made).extras_mut().overprint_judge = Some(OverprintJudge::Paints(Arc::new(judge)));
        Arc::unwrap_or_clone(made)
    }

    /// The blend modes of the fill and the stroke of `n` that have a paint, and whether overprints made them.
    fn blends(n: &Node) -> Vec<(BlendMode, bool)> {
        n.appearance.items.iter().filter(|i| !i.paint().is_none()).map(|i| (i.blend(), i.darkened())).collect()
    }

    /// The fill and stroke of an instance's own, and its stain, decide in prepared art, in a group too. A
    /// blend mode of the art stays, and so does art that was not prepared.
    #[test]
    fn overprints_follow_the_paints_of_the_instance() {
        let [white, magenta] = [WHITE, MAGENTA].map(Paint::solid);
        let white_ink = Paint::Solid { color: WHITE, swatch: Some("White Ink".into()), tint: 1.0 };
        let (darkens, knocks_out) = ((BlendMode::Darken, true), (BlendMode::Normal, false));
        for (own, given, kept, recolored) in [
            (&white, &magenta, knocks_out, darkens),
            (&magenta, &white, darkens, knocks_out),
            (&magenta, &white_ink, darkens, darkens),
            (&white, &white, knocks_out, knocks_out),
        ] {
            let art = prepared(Node::group(NodeId(3), vec![Arc::new(square(own, None))]));
            let member = |inst: &Node| blends(&instance_art(&art, inst).children().unwrap()[0]);
            let mut inst = instance("Mark");
            assert_eq!(member(&inst), [kept; 2], "{own:?}");
            let paint = || Some(given.clone());
            inst.extras_mut().symbol_overrides = vec![SymbolOverride { path: vec![0], fill: paint(), stroke: paint(), ..Default::default() }];
            assert_eq!(member(&inst), [recolored; 2], "{own:?} painted {given:?}");
            // A stain over the paints of the instance decides last. A full one gives its swatch too.
            inst.appearance.set_fill(own.clone());
            assert_eq!(member(&inst), [kept; 2], "{own:?} painted {given:?} and stained back");
            // The color that a Repeater samples for the instance replaces every other.
            inst.extras_mut().repeater_color = Some(Box::new(given.clone()));
            assert_eq!(member(&inst), [recolored; 2], "{own:?} in the sampled {given:?}");
        }
        let mut stained = instance("Mark");
        stained.appearance.set_fill(white);
        let mut multiplied = square(&magenta, None);
        multiplied.appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
        let shown = blends(&instance_art(&prepared(multiplied), &stained));
        assert_eq!(shown, [(BlendMode::Multiply, false), knocks_out], "the fill keeps its blend mode");
        assert_eq!(blends(&instance_art(&square(&magenta, None), &stained)), [knocks_out; 2], "the document's own art");
    }

    /// In art kept for output, no fill or stroke that is drawn with Darken keeps its flag, also after an instance
    /// gives it another paint. One that does not overprint stays as it is.
    #[test]
    fn art_kept_for_output_has_no_flag_on_what_darkens() {
        let [white, magenta] = [WHITE, MAGENTA].map(Paint::solid);
        for (own, given, darkened) in [(&white, &magenta, true), (&magenta, &white, false), (&magenta, &magenta, true)] {
            let source = square(own, None);
            let mut plain = square(own, None);
            plain.id = NodeId(6);
            plain.appearance.items.iter_mut().for_each(|i| *i.overprint_mut() = false);
            let mut art = Arc::new(Node::group(NodeId(3), vec![Arc::new(source), Arc::new(plain)]));
            let judge = PaintJudge::of(&art, discards(), |_, _| false);
            darken_overprints(&mut art, &discards(), &Default::default(), &|_, _| false);
            judge.keep_in_output(&mut art);
            let mut inst = instance("Mark");
            for stains in [false, true] {
                if stains {
                    inst.appearance.set_fill(given.clone());
                }
                let shown = instance_art(&art, &inst);
                let members = shown.children().unwrap();
                assert!(members[0].appearance.items.iter().all(|i| !(i.darkened() && i.overprint())), "{own:?} given {given:?}");
                let expected = if stains { darkened } else { own == &magenta };
                assert!(members[0].appearance.items.iter().all(|i| i.darkened() == expected), "{own:?} given {given:?}, stains {stains}");
                assert!(members[1].appearance.items.iter().all(|i| !i.darkened() && i.blend() == BlendMode::Normal), "the plain square");
            }
        }
    }

    /// A stroke whose brush draws in its paint knocks out with a white that the instance gives it. The marks of
    /// another brush decide by themselves.
    #[test]
    fn a_brush_with_art_of_its_own_decides_under_an_instances_white() {
        let [white, magenta] = [WHITE, MAGENTA].map(Paint::solid);
        for (own, given, brush, darkened) in
            [(&magenta, &white, "Pen", false), (&white, &magenta, "Pen", true), (&magenta, &white, "Marks", true), (&white, &magenta, "Marks", true)]
        {
            let mut inst = instance("Mark");
            inst.extras_mut().symbol_overrides = vec![SymbolOverride { stroke: Some(given.clone()), ..Default::default() }];
            let art = instance_art(&prepared(square(own, Some(brush))), &inst);
            assert_eq!(art.appearance.stroke().unwrap().darkened, darkened, "{brush}: {own:?} painted {given:?}");
            // An object without a fill gets one from the instance.
            let mut line = square(own, Some(brush));
            line.appearance.items.retain(|i| !i.is_fill());
            inst.extras_mut().symbol_overrides[0].fill = Some(magenta.clone());
            let art = instance_art(&prepared(line), &inst);
            assert_eq!(art.appearance.stroke().unwrap().darkened, darkened, "{brush} with a new fill: {own:?} painted {given:?}");
        }
    }

    /// The symbols around one that overprints count, also where symbols hold each other. Characters count, and
    /// only the first symbol of a name does.
    #[test]
    fn symbols_that_show_overprinting_art_overprint() {
        let mut d = Document::new(10.0, 10.0);
        let plain = || Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let style = CharStyle { overprint_stroke: true, ..Default::default() };
        let ink = square(&Paint::solid(MAGENTA), None);
        for (name, members) in [
            ("Around both", vec![instance("Around"), plain()]),
            ("Around", vec![instance("Ink")]),
            ("Ink", vec![plain(), ink.clone()]),
            ("Plain", vec![plain()]),
            ("Plain", vec![ink]),
            ("Around plain", vec![instance("Plain"), instance("Missing")]),
            ("Type", vec![Node::new(NodeId(4), NodeKind::Text(Box::new(TextObject::point(Default::default(), "A", style))))]),
            ("Loop", vec![instance("Loop back")]),
            ("Loop back", vec![instance("Loop"), instance("Type")]),
        ] {
            let art = Arc::new(Node::group(NodeId(5), members.into_iter().map(Arc::new).collect()));
            d.symbols.push(Symbol { dynamic: true, name: name.into(), art });
        }
        let found = overprinting_symbols(&d);
        assert_eq!(found.iter().map(String::as_str).collect::<Vec<_>>(), ["Around", "Around both", "Ink", "Loop", "Loop back", "Type"]);
    }

    /// An instance that recolors a symbol counts when that symbol overprints, and so does each symbol around it.
    #[test]
    fn symbols_that_show_recolored_overprinting_art_are_found() {
        let recolored = |symbol: &str| {
            let mut n = instance(symbol);
            n.appearance.set_fill(Paint::solid(MAGENTA));
            n
        };
        let plain = Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        let arts = [
            ("Ink", square(&Paint::solid(WHITE), None)),
            ("Plain", plain),
            ("Shows", instance("Ink")),
            ("Recolors", recolored("Ink")),
            ("Around", instance("Recolors")),
            ("Recolors plain", recolored("Plain")),
        ]
        .map(|(name, art)| (name, Node::group(NodeId(5), vec![Arc::new(art)])));
        let found = RecoloredOverprints::of(arts.iter().map(|(name, art)| (*name, art)));
        assert_eq!(found.holders.iter().map(String::as_str).collect::<Vec<_>>(), ["Around", "Recolors"]);
        for (n, drawn) in [
            (instance("Ink"), false),
            (recolored("Ink"), true),
            (recolored("Shows"), true),
            (recolored("Plain"), false),
            (instance("Around"), true),
            (instance("Missing"), false),
        ] {
            assert_eq!(found.drawn_by(&n), drawn, "{:?}", n.kind);
        }
    }
}
