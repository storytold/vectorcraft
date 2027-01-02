//! Finds the pieces of expanded gradient meshes whose inks the plates of a separation cannot print.

use std::collections::{BTreeMap, BTreeSet};

use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_doc::inks::spot_color;
use vectorcraft_doc::swatches::ShownArt;
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeKind};

use super::plates::{MaskBrushes, converted_spots, document_inks};
use super::tiles::{brushed_strokes, drawn_patterns};
use super::{OutputMode, PrintSettings, layout};

/// The warning for expanded mesh pieces that print without a spot ink that the mesh mixes.
pub(crate) const MESH_INKS_LOST: &str = "expanded gradient meshes that mix a spot color with other colors are exported without the spot ink there";

/// Whether art that `doc`, prepared for separations with `set`, prints comes from a gradient mesh
/// that mixes an ink with a plate of its own, and is without that ink: a piece in another color
/// than the mesh gave it ([`vectorcraft_doc::MeshInks::of`]), or art made of such pieces
/// ([`vectorcraft_doc::NodeExtras::mesh_ink_sources`]). Art outside the artboards that print and
/// their bleed doesn't count, and neither do art at 0% opacity and inks whose plates are set not to print.
/// For In-RIP Separations, the writers report the paths themselves, and only other art counts here.
pub(super) fn loses_mesh_inks(doc: &Document, set: &PrintSettings) -> bool {
    let converted = converted_spots(doc, set);
    let mut plated: BTreeSet<String> = doc.spot_ink_names().into_iter().filter(|name| !converted.contains(name)).collect();
    if set.output.mode == OutputMode::Separations {
        // The plate of an ink that is set not to print is left out of the job.
        for ink in document_inks(doc, set).0.iter().filter(|ink| !ink.print) {
            plated.remove(&ink.name);
        }
    }
    if plated.is_empty() {
        return false;
    }
    if plated.iter().any(|name| spot_color(doc, name).is_some()) {
        plated.insert(REGISTRATION.to_string());
    }
    let brushes = MaskBrushes::new(doc);
    let placed = brushes.used_placed_art(doc);
    let find = Losses { doc, brushes: &brushes, plated, paths: set.output.mode == OutputMode::Separations };
    let objects = find.objects(&find.definitions(&placed));
    !objects.is_empty() && layout::any_prints(doc, set, &objects)
}

/// What an object draws by name or key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Definition {
    Symbol,
    Pattern,
    Placed,
    /// By its [`MaskBrushes::key`].
    Brush,
}

/// The names of the definitions that art draws with.
type Uses = BTreeSet<(Definition, String)>;

struct Losses<'a> {
    doc: &'a Document,
    brushes: &'a MaskBrushes,
    /// The inks with a plate of their own.
    plated: BTreeSet<String>,
    /// Do paths count?
    paths: bool,
}

impl<'a> Losses<'a> {
    /// The definitions of the document, and the art `placed` of its placed files, that are without one of their inks,
    /// themselves or in a definition that they draw with.
    fn definitions(&self, placed: &[(String, std::sync::Arc<Node>)]) -> Uses {
        let mut names = Uses::new();
        let mut users: BTreeMap<(Definition, String), Vec<(Definition, String)>> = BTreeMap::new();
        let mut waiting = vec![];
        // An instance draws the art of its symbol whether or not the root of the art is shown.
        let symbols = self.doc.symbols.iter().map(|s| ((Definition::Symbol, s.name.clone()), vec![&*s.art]));
        let shown = |art: &'a [std::sync::Arc<Node>]| art.iter().map(|n| &**n).filter(|n| ShownArt::Normally.includes(n)).collect();
        let patterns = self.doc.patterns.iter().map(|p| ((Definition::Pattern, p.name.clone()), shown(&p.art)));
        let files = placed.iter().map(|(key, art)| {
            let drawn = Some(&**art).filter(|n| ShownArt::Normally.includes(n));
            ((Definition::Placed, key.clone()), drawn.into_iter().collect())
        });
        let mut note = |name: (Definition, String), art: Vec<&Node>| {
            let mut uses = Uses::new();
            let mut loses = false;
            // An instance can show what is clear in the art of its symbol.
            let clear = name.0 == Definition::Symbol;
            for n in art {
                loses |= self.art_loses(n, clear, &mut uses);
            }
            if loses {
                waiting.push(name.clone());
            }
            for used in uses {
                // No stroke in the art of a brush draws with a brush.
                if (name.0, used.0) != (Definition::Brush, Definition::Brush) {
                    users.entry(used).or_default().push(name.clone());
                }
            }
        };
        for (name, art) in symbols.chain(patterns).chain(files) {
            note(name, art);
        }
        for (key, art) in self.brushes.keyed_art() {
            let tiles: Vec<Node> = art.into_iter().filter_map(|tile| vectorcraft_brush::drawn_tile(self.doc, tile)).collect();
            note((Definition::Brush, key), tiles.iter().filter(|tile| ShownArt::Root.includes(tile)).collect());
        }
        while let Some(name) = waiting.pop() {
            if names.insert(name.clone()) {
                waiting.extend(users.get(&name).into_iter().flatten().cloned());
            }
        }
        names
    }

    /// The shown objects of the layers that are without one of their inks, themselves or in the definitions `losing` that
    /// they draw with. What a group or layer holds counts apart, unless it clips.
    fn objects(&self, losing: &Uses) -> Vec<&'a Node> {
        let mut found = vec![];
        let mut waiting: Vec<&Node> = self.doc.layers.iter().map(|n| &**n).collect();
        while let Some(n) = waiting.pop() {
            if !ShownArt::Normally.includes(n) {
                continue;
            }
            let mut uses = Uses::new();
            let loses = if let NodeKind::Layer { children, .. } | NodeKind::Group { children, clip: false } = &n.kind {
                waiting.extend(children.iter().map(|c| &**c));
                self.itself_loses(n, false, &mut uses)
            } else {
                self.art_loses(n, false, &mut uses)
            };
            if loses || !uses.is_disjoint(losing) {
                found.push(n);
            }
        }
        found
    }

    /// Whether `n`, shown or not, or a shown object in it is without one of its inks. Adds to `uses` what they draw with.
    /// Objects in `n` at 0% opacity count only with `clear`. The steps of a blend can show its hidden and clear keys.
    fn art_loses(&self, n: &Node, clear: bool, uses: &mut Uses) -> bool {
        let mut loses = false;
        let mut waiting = vec![(ShownArt::Root, n)];
        while let Some((shown, n)) = waiting.pop() {
            loses |= self.itself_loses(n, matches!(shown, ShownArt::BlendStep), uses);
            let members = shown.members(n);
            let drawn = |c: &&Node| if clear { members.includes_definition(c) } else { members.includes(c) };
            waiting.extend(n.children().into_iter().flatten().map(|c| &**c).filter(drawn).map(|c| (members, c)));
        }
        loses
    }

    /// [`Self::art_loses`] without the objects in `n`. Its fills and strokes at 0% opacity count only with `clear`.
    fn itself_loses(&self, n: &Node, clear: bool, uses: &mut Uses) -> bool {
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => {
                uses.insert((Definition::Symbol, symbol.clone()));
            }
            NodeKind::PlacedDocument(p) => {
                uses.insert((Definition::Placed, p.key.clone()));
            }
            NodeKind::Text(t) => {
                uses.extend(t.runs.iter().filter_map(|r| r.inline.as_ref()).map(|art| (Definition::Symbol, art.symbol.clone())));
            }
            _ => {}
        }
        for stroke in brushed_strokes(n).filter(|stroke| (clear || stroke.opacity > 0.0) && !stroke.paint.is_none()) {
            let file = stroke.brush_placement.as_deref();
            uses.extend(stroke.brush.as_deref().map(|name| (Definition::Brush, self.brushes.key(file, name))));
        }
        let patterns = drawn_patterns(n, clear, |name| self.doc.symbol(name).map(|s| &*s.art));
        uses.extend(patterns.into_iter().map(|name| (Definition::Pattern, name)));
        (self.paths || !matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })) && loses(n, clear, &self.plated)
    }
}

/// Whether `n` itself is without one of the inks `plated` that its mesh mixes. Its fills at 0% opacity count only
/// with `clear`.
fn loses(n: &Node, clear: bool, plated: &BTreeSet<String>) -> bool {
    let mut kept = false;
    for item in &n.appearance.items {
        let AppearanceItem::Fill(fill) = item else { continue };
        let Some(inks) = fill.mesh_inks.as_ref().filter(|_| fill.visible && (clear || fill.opacity > 0.0)) else { continue };
        if inks.of(&fill.paint).is_some() {
            kept = true;
        } else if inks.links(|name| plated.contains(name)) {
            return true;
        }
    }
    !kept && n.extras().mesh_ink_sources.iter().flat_map(|s| s.iter()).any(|(_, name)| name.as_ref().is_some_and(|name| plated.contains(name)))
}
