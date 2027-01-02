//! Swatch lookups across colour groups and the walks over the paints that link to swatches.
//!
//! A swatch lives either in `Document::swatches` or in one of `Document::swatch_groups`; every
//! lookup here covers both. Solid paints and gradient stops link to a global swatch by name, at a
//! tint (`Paint::Solid.swatch` / `.tint`, `GradientStop.swatch` / `.tint`), and so do gradient
//! mesh points (`MeshPoint.swatch` / `.tint`); a tint swatch is a swatch whose own paint links to its base that way. [`Document::map_solid_paints`] rewrites
//! those links (and colours) wherever art and swatches hold them, copying only the nodes that
//! change; [`Document::map_paints`] replaces whole paints of any kind in the same places.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::ControlFlow;
use std::sync::Arc;

use vectorcraft_color::gradient::TintSource;
use vectorcraft_color::swatch::{InkColor, REGISTRATION};
use vectorcraft_color::{Color, Gradient, GradientStop, Paint, Swatch, tint_percent};

use crate::{AppearanceItem, Document, Node, NodeId, NodeKind};

#[cfg(any(test, feature = "swatch-scans"))]
thread_local! {
    /// How many swatches and color groups [`Document::swatch`], [`Document::swatches_named`] and
    /// [`Document::swatch_name_taken`] have compared by name on this thread.
    static SWATCH_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many swatches and color groups [`Document::swatch`], [`Document::swatches_named`] and
/// [`Document::swatch_name_taken`] have compared by name on this thread, for other crates' tests that count how much
/// work their lookups by name do (the `swatch-scans` feature, dev-dependencies only). A lookup compares the swatches
/// up to the one it finds (the last one, for several names), or all of them for a name the document does not hold.
#[cfg(any(test, feature = "swatch-scans"))]
#[doc(hidden)]
pub fn swatch_scans() -> usize {
    SWATCH_SCANS.with(std::cell::Cell::get)
}

impl Document {
    /// Every swatch: the ungrouped ones first, then each colour group's in order.
    pub fn swatches_iter(&self) -> impl Iterator<Item = &Swatch> {
        self.swatches.iter().chain(self.swatch_groups.iter().flat_map(|g| g.swatches.iter()))
    }
    pub fn swatches_iter_mut(&mut self) -> impl Iterator<Item = &mut Swatch> {
        self.swatches.iter_mut().chain(self.swatch_groups.iter_mut().flat_map(|g| g.swatches.iter_mut()))
    }
    /// Swatch `name`, the built-in Registration swatch ([`vectorcraft_color::swatch::registration`])
    /// included.
    pub fn swatch(&self, name: &str) -> Option<&Swatch> {
        let found = self.swatches_iter().find(|s| {
            #[cfg(any(test, feature = "swatch-scans"))]
            SWATCH_SCANS.with(|c| c.set(c.get() + 1));
            s.name == name
        });
        found.or_else(|| (name == REGISTRATION).then(vectorcraft_color::swatch::registration))
    }
    /// [`Document::swatch`] for each of `names`, found in one pass over the swatches that ends once
    /// each has been found; it reads them all when the document holds no swatch of one of the names.
    /// A name [`Document::swatch`] finds nothing for is left out.
    pub fn swatches_named<'n>(&self, names: impl IntoIterator<Item = &'n str>) -> HashMap<&str, &Swatch> {
        let mut wanted: HashSet<&str> = names.into_iter().collect();
        let mut found: HashMap<&str, &Swatch> = HashMap::new();
        let mut swatches = self.swatches_iter();
        while !wanted.is_empty()
            && let Some(w) = swatches.next()
        {
            #[cfg(any(test, feature = "swatch-scans"))]
            SWATCH_SCANS.with(|c| c.set(c.get() + 1));
            // Only the first swatch of a name is found by it.
            if wanted.remove(w.name.as_str()) {
                found.insert(w.name.as_str(), w);
            }
        }
        if wanted.contains(REGISTRATION) {
            found.insert(REGISTRATION, vectorcraft_color::swatch::registration());
        }
        found
    }
    pub fn swatch_mut(&mut self, name: &str) -> Option<&mut Swatch> {
        self.swatches_iter_mut().find(|s| s.name == name)
    }
    /// The colour of global (or spot) swatch `name`, which its tints scale ([`Document::linked_color`]
    /// of its own); `None` when `name` isn't a global solid colour of its own (a tint swatch isn't).
    pub fn global_color(&self, name: &str) -> Option<Color> {
        self.own_color(self.swatch(name)?)
    }
    /// [`Document::global_color`] for `w`, a swatch of this document.
    pub fn own_color(&self, w: &Swatch) -> Option<Color> {
        if !w.global {
            return None;
        }
        match &w.paint {
            Paint::Solid { color, swatch: None, .. } => Some(self.linked_color(*color, w.spot)),
            _ => None,
        }
    }
    /// [`Document::own_ink`] of the swatch `name`; `None` where [`Document::global_color`] is.
    pub fn ink_color(&self, name: &str) -> Option<InkColor> {
        self.own_ink(self.swatch(name)?)
    }
    /// [`Document::own_color`] of `w`, a swatch of this document, with the RGB color its tints are mixed
    /// from. Only an RGB source counts, for a spot swatch in a CMYK document that still has the
    /// color the source was given with.
    pub fn own_ink(&self, w: &Swatch) -> Option<InkColor> {
        let color = self.own_color(w)?;
        let source = self
            .tint_sources
            .get(&w.name)
            .filter(|s| w.spot && self.color_mode == crate::ColorMode::Cmyk && s.shown == color && matches!(s.ink, Color::Rgb { .. }));
        Some(InkColor { color, tints: source.map(|s| s.ink) })
    }
    /// Mix the tints of the spot swatch `name` from the RGB color `ink` for as long as the swatch keeps
    /// the color it has now. Only a spot swatch with its own color and an RGB source qualifies: returns
    /// false and changes nothing for any other.
    pub fn set_tint_source(&mut self, name: &str, ink: Color) -> bool {
        if !matches!(ink, Color::Rgb { .. }) {
            return false;
        }
        let Some(shown) = self.swatch(name).filter(|w| w.spot).and_then(|w| self.own_color(w)) else { return false };
        self.tint_sources.insert(name.to_string(), TintSource { shown, ink });
        true
    }
    /// Give each stop of `g` the source of its swatch's tints ([`InkColor::stop_source`]), or none where
    /// its color is not the swatch's at its tint. Returns whether a stop changed.
    pub fn source_stops(&self, g: &mut Gradient) -> bool {
        if self.tint_sources.is_empty() && g.stops.iter().all(|s| s.tints.is_none()) {
            return false;
        }
        let mut changed = false;
        for s in &mut g.stops {
            let source = self.stop_source(s);
            changed |= s.tints != source;
            s.tints = source;
        }
        changed
    }
    /// The source of the tints of gradient stop `s` that [`Document::source_stops`] gives it.
    pub fn stop_source(&self, s: &GradientStop) -> Option<TintSource> {
        self.ink_color(s.swatch.as_deref()?)?.stop_source(s)
    }
    /// The colour art linked to a swatch of `color` shows and prints from: a Lab spot colour is
    /// its working-CMYK equivalent when the Spot Colors options use CMYK values
    /// ([`Document::spot_use_lab`] off); any other colour is itself.
    pub fn linked_color(&self, color: Color, spot: bool) -> Color {
        match color {
            Color::Lab { .. } if spot && !self.spot_use_lab => Self::cmyk_ink(color),
            _ => color,
        }
    }
    /// The working-CMYK equivalent of spot color `color`, which art shows when [`Document::spot_use_lab`] is off.
    pub fn cmyk_ink(color: Color) -> Color {
        let cms = vectorcraft_color::cms::active();
        cms.convert(&color, vectorcraft_color::cms::Model::Cmyk, cms.settings().intent)
    }
    /// The link a colour taken from swatch `name` gets: a global solid colour links to itself at
    /// 100 %, a tint swatch to its base at its tint; `None` for other swatches.
    pub fn swatch_link(&self, name: &str) -> Option<(String, f32)> {
        let w = self.swatch(name)?;
        match (w.tint_of(), &w.paint) {
            (Some((base, tint)), _) => Some((base.to_string(), tint)),
            (None, Paint::Solid { .. }) if w.global => Some((name.to_string(), 1.0)),
            _ => None,
        }
    }
    /// Tint `tint` (0..1) of global swatch `name` as a solid paint linked to it.
    pub fn tint_paint(&self, name: &str, tint: f32) -> Option<Paint> {
        let tint = tint.clamp(0.0, 1.0);
        Some(Paint::Solid { color: self.ink_color(name)?.tinted(tint), swatch: Some(name.to_string()), tint })
    }
    /// Index of the colour group holding swatch `name` (`None` when ungrouped or missing). Several
    /// swatches can have one name in an opened file; the name stands for the first, as in
    /// [`Document::swatch`], so it is ungrouped when one outside the groups has it.
    pub fn swatch_group_of(&self, name: &str) -> Option<usize> {
        if self.swatches.iter().any(|s| s.name == name) {
            return None;
        }
        self.swatch_groups.iter().position(|g| g.swatches.iter().any(|s| s.name == name))
    }
    /// Is `name` used by a swatch or a colour group (they share one namespace)?
    pub fn swatch_name_taken(&self, name: &str) -> bool {
        self.swatch(name).is_some()
            || self.swatch_groups.iter().any(|g| {
                #[cfg(any(test, feature = "swatch-scans"))]
                SWATCH_SCANS.with(|c| c.set(c.get() + 1));
                g.name == name
            })
    }
    /// `base`, or the first of "base 2", "base 3"… no swatch or colour group uses.
    pub fn free_swatch_name(&self, base: &str) -> String {
        if !self.swatch_name_taken(base) {
            return base.to_string();
        }
        self.numbered_swatch_name(base, 2)
    }
    /// The first of "base `from`", "base `from + 1`"… no swatch or colour group uses.
    fn numbered_swatch_name(&self, base: &str, from: usize) -> String {
        (from..).map(|i| format!("{base} {i}")).find(|n| !self.swatch_name_taken(n)).unwrap_or_else(|| base.to_string())
    }
    /// Names for several new swatches: [`FreeSwatchNames::take`] gives what
    /// [`Document::free_swatch_name`] gives once the swatches named before it are added.
    pub fn free_swatch_names(&self) -> FreeSwatchNames {
        let taken = self.swatches_iter().map(|s| s.name.clone()).chain(self.swatch_groups.iter().map(|g| g.name.clone()));
        FreeSwatchNames { taken: taken.chain([REGISTRATION.to_string()]).collect(), next: HashMap::new() }
    }
    /// The name a new swatch of `paint` gets by default, unused in the document: a colour's values
    /// ([`color_name`], made free like [`Document::free_swatch_name`]), or "New Gradient Swatch 1",
    /// "New Pattern Swatch 1"…
    pub fn new_swatch_name(&self, paint: &Paint) -> String {
        let base = match paint {
            Paint::Solid { swatch: Some(n), tint, .. } if *tint < 1.0 => return self.free_swatch_name(&format!("{n} {}%", tint_percent(*tint))),
            Paint::Solid { color, .. } => return self.free_swatch_name(&color_name(*color)),
            Paint::Gradient(_) => "New Gradient Swatch",
            _ => "New Pattern Swatch",
        };
        self.numbered_swatch_name(base, 1)
    }
    /// Remove swatch `name` from wherever it lives.
    pub fn remove_swatch(&mut self, name: &str) -> Option<Swatch> {
        if let Some(i) = self.swatches.iter().position(|s| s.name == name) {
            return Some(self.swatches.remove(i));
        }
        let g = self.swatch_group_of(name)?;
        let list = &mut self.swatch_groups[g].swatches;
        let i = list.iter().position(|s| s.name == name)?;
        Some(list.remove(i))
    }

    /// Visit every color that can link to a swatch (solid paints and gradient stops of fills,
    /// strokes and text runs, and the gradient mesh points that do link to one) in the art (opacity masks included), symbol definitions, graph
    /// designs, pattern tiles and the tile that pattern editing's Cancel puts back, graphic styles,
    /// character styles' fill and stroke, those paragraph styles give their characters, and the
    /// swatches themselves (tint swatches, gradient swatches' stops).
    /// `f(colour, link, tint)` may change them and returns true when it did
    /// ([`Paint::map_links`]). Only nodes holding a changed paint (and the paths to them) are
    /// copied. Returns the number of changed paints.
    pub fn map_solid_paints(&mut self, f: &mut LinkFn) -> usize {
        let mut n = self.map_art_paints(&mut relink(f));
        for gs in &mut self.graphic_styles {
            for it in &mut gs.appearance.items {
                n += usize::from(item_paint_mut(it).map_links(f));
            }
        }
        for w in self.swatches_iter_mut() {
            n += usize::from(w.paint.map_links(f));
        }
        n + self.map_style_paints(&mut relink(f))
    }

    /// Apply `f` to the fill and stroke of the character styles, and to those the paragraph styles
    /// give their characters. Returns the number of changed paints.
    fn map_style_paints(&mut self, f: &mut PaintFn) -> usize {
        let mut n = 0;
        // Paragraph styles without character attributes stay shared with other copies.
        let held = self.para_styles.iter().any(|s| !s.char_attrs.is_empty());
        let paras: &mut [crate::TextStyleDef] = if held { &mut self.para_styles } else { &mut [] };
        for attrs in self.char_styles.iter_mut().map(|s| &mut s.attrs).chain(paras.iter_mut().map(|s| &mut s.char_attrs)) {
            for key in ["fill", "stroke"] {
                n += usize::from(map_style_paint(attrs, key, f));
            }
        }
        n
    }

    /// Visit every paint in the places [`Document::map_solid_paints`] visits (fills, strokes, text
    /// runs, image colorize paints, dynamic symbol instances' own paints and graphs' stored series and
    /// label paints in the art, opacity masks included, symbol definitions, graph designs, pattern tiles and the tile that pattern
    /// editing's Cancel puts back; graphic styles; the swatches; character and paragraph styles'
    /// fill and stroke), whatever its kind, and the color of each gradient mesh point linked to a swatch as a
    /// solid paint. `f(paint)` gives the paint to put in its place (a mesh point takes a solid one
    /// only), or `None` to keep it. Only nodes holding a changed paint (and the paths to them) are copied. Returns the number
    /// of changed paints.
    pub fn map_paints(&mut self, f: &mut PaintFn) -> usize {
        let mut n = self.map_art_paints(f);
        for gs in &mut self.graphic_styles {
            for it in &mut gs.appearance.items {
                n += usize::from(replace_paint(item_paint_mut(it), f));
            }
        }
        for w in self.swatches_iter_mut() {
            n += usize::from(replace_paint(&mut w.paint, f));
        }
        n + self.map_style_paints(f)
    }

    /// Limits how many swatches the paints that [`Document::map_paints`] visits link to, the art's
    /// first: the first `max` linked keep their links, and a paint, gradient stop or gradient linked
    /// to another keeps its color without the link. Links to Registration stay and don't count.
    /// Returns the names still linked and the names of the links removed.
    pub fn limit_linked_swatches(&mut self, max: usize) -> (HashSet<String>, HashSet<String>) {
        let (mut kept, mut cut) = (HashSet::new(), HashSet::new());
        let mut limit = |link: &mut Option<String>| {
            let Some(name) = link.as_deref() else { return false };
            if name == REGISTRATION || kept.contains(name) {
                return false;
            }
            if kept.len() < max {
                kept.insert(name.to_string());
                return false;
            }
            cut.extend(link.take());
            true
        };
        self.map_paints(&mut |p| {
            let mut p = p.clone();
            let mut changed = p.map_links(&mut |_, link, _| limit(link));
            if let Paint::Gradient(g) = &mut p {
                changed |= limit(&mut g.swatch);
            }
            changed.then_some(p)
        });
        (kept, cut)
    }

    /// [`Document::map_paints`] limited to the node trees: the art, symbol definitions, graph
    /// designs, pattern tiles and the tile that pattern editing's Cancel puts back.
    fn map_art_paints(&mut self, f: &mut PaintFn) -> usize {
        let mut n = map_trees(&mut self.layers, f);
        for s in &mut self.symbols {
            n += map_tree(&mut s.art, f);
        }
        for g in &mut self.graph_designs {
            n += map_tree(&mut g.art, f);
        }
        for p in self.patterns.iter_mut().chain(self.pattern_edit.iter_mut().filter_map(|pe| pe.original.as_mut())) {
            n += map_trees(&mut p.art, f);
        }
        n
    }

    /// [`Document::map_solid_paints`] limited to the art in the subtrees of `ids` (each paint
    /// visited once even when an id is inside another).
    pub fn map_solid_paints_in(&mut self, ids: &[NodeId], f: &mut LinkFn) -> usize {
        let listed: HashSet<NodeId> = ids.iter().copied().collect();
        let roots: Vec<NodeId> =
            ids.iter().copied().filter(|id| !self.ancestry(*id).is_some_and(|a| a[..a.len() - 1].iter().any(|p| listed.contains(p)))).collect();
        let mut n = 0;
        let mut g = relink(f);
        for id in roots {
            let Some(node) = self.node(id) else { continue };
            if let Some((new, count)) = map_node(node, &mut g)
                && let Some(slot) = self.node_mut(id)
            {
                *slot = new;
                n += count;
            }
        }
        n
    }
}

impl Document {
    /// Visit every paint held by the art (opacity masks included), symbol definitions, pattern
    /// tiles and graphic styles (fills, strokes and text runs), and the colour of every
    /// gradient-mesh point as a solid paint. A graph's default black legend fill is left out.
    pub fn visit_paints(&self, f: &mut dyn FnMut(&Paint)) {
        self.layers
            .iter()
            .chain(self.symbols.iter().map(|s| &s.art))
            .chain(self.graph_designs.iter().map(|g| &g.art))
            .chain(self.patterns.iter().flat_map(|p| &p.art))
            .for_each(|n| visit_node_paints(n, f));
        self.graphic_styles.iter().flat_map(|gs| &gs.appearance.items).for_each(|it| f(item_paint(it)));
    }
}

/// [`Document::visit_paints`] for art a document keeps outside its trees, such as the art of a
/// brush: every paint of `n` and its subtree (opacity masks included).
pub fn visit_node_paints(n: &Node, f: &mut dyn FnMut(&Paint)) {
    walk_with_masks(n, &mut |m| {
        node_paints(m).chain(override_paints(m)).for_each(&mut *f);
        let default_legend = default_legend_fill(m);
        graph_paints(m).enumerate().filter(|(i, _)| Some(*i) != default_legend).for_each(|(_, p)| f(p));
        if let NodeKind::Mesh(mesh) = &m.kind {
            mesh.points.iter().for_each(|p| f(&p.paint()));
        }
    });
}

/// Can `paint` colorize a grayscale image with an alpha channel: a color linked to a spot swatch
/// of `d`, black or white?
pub fn colorizes_transparency(d: &Document, paint: &Paint) -> bool {
    colorizes_transparency_with(paint, |name| d.swatch(name).is_some_and(|w| w.spot))
}

/// [`colorizes_transparency`] for a document in which `spot` says whether a name is a spot swatch's.
pub fn colorizes_transparency_with(paint: &Paint, spot: impl FnOnce(&str) -> bool) -> bool {
    match paint {
        Paint::Solid { color, swatch, .. } => swatch.as_deref().is_some_and(spot) || black_or_white(color),
        _ => true,
    }
}

/// Is `c` black or white (white, or black alone at 100%)?
fn black_or_white(c: &Color) -> bool {
    let none = |v: f32| v <= 0.0;
    is_process_black(*c)
        || match *c {
            Color::Gray { k } => none(k),
            Color::Cmyk { c, m, y, k } => [c, m, y, k].into_iter().all(none),
            Color::Rgb { r, g, b } => [r, g, b].into_iter().all(|v| v >= 1.0),
            Color::Lab { .. } => false,
        }
}

/// Whether the color is black in RGB, Gray, or on the black CMYK plate alone.
pub fn is_process_black(color: Color) -> bool {
    let none = |v: f32| v <= 0.0;
    match color {
        Color::Gray { k } => k >= 1.0,
        Color::Cmyk { c, m, y, k } => [c, m, y].into_iter().all(none) && k >= 1.0,
        Color::Rgb { r, g, b } => [r, g, b].into_iter().all(none),
        Color::Lab { .. } => false,
    }
}

/// The default name of a solid swatch: its values in its own colour model ("C=10 M=20 Y=30 K=0",
/// "R=255 G=128 B=0", "Gray K=40", "L=52 a=70 b=-30").
pub fn color_name(c: Color) -> String {
    let values = color_channels(c).into_iter().map(|(channel, value)| format!("{channel}={value}")).collect::<Vec<_>>().join(" ");
    if matches!(c, Color::Gray { .. }) { format!("Gray {values}") } else { values }
}

/// The channels of `c` in its own colour model, as [`color_name`] writes them: CMYK and gray in
/// whole percent, RGB in whole steps of 0..255 and Lab in whole units, each rounded half away from
/// zero.
pub fn color_channels(c: Color) -> Vec<(&'static str, f32)> {
    // Clamped first, so a conversion's tiny negative never reads "-0". `clamp` keeps a -0.0, so
    // `+ 0.0` turns it into 0.
    let pct = |v: f32| (v.clamp(0.0, 1.0) * 100.0).round() + 0.0;
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() + 0.0;
    match c {
        Color::Cmyk { c, m, y, k } => vec![("C", pct(c)), ("M", pct(m)), ("Y", pct(y)), ("K", pct(k))],
        Color::Rgb { r, g, b } => vec![("R", byte(r)), ("G", byte(g)), ("B", byte(b))],
        Color::Gray { k } => vec![("K", pct(k))],
        // `+ 0.0` turns a rounded -0 into 0.
        Color::Lab { l, a, b } => vec![("L", l.round() + 0.0), ("a", a.round() + 0.0), ("b", b.round() + 0.0)],
    }
}

/// The swatch and color group names of a document ([`Document::free_swatch_names`]) and the names
/// handed out since, for naming many new swatches without searching the document for each name.
#[derive(Clone, Debug)]
pub struct FreeSwatchNames {
    taken: HashSet<String>,
    /// For each base and first number already numbered, the number its next numbered name is
    /// looked for from: names are only ever added, so the numbers below it stay taken.
    next: HashMap<(String, usize), usize>,
}

impl FreeSwatchNames {
    /// `base`, or the first of "base 2", "base 3"… not taken, as [`Document::free_swatch_name`]
    /// gives it; the name is taken from then on.
    pub fn take(&mut self, base: &str) -> String {
        let name = if self.taken.contains(base) { self.numbered(base, 2) } else { base.to_string() };
        self.taken.insert(name.clone());
        name
    }
    /// The name [`Document::new_swatch_name`] gives a new swatch of `paint`; the name is taken
    /// from then on.
    pub fn take_new(&mut self, paint: &Paint) -> String {
        let base = match paint {
            Paint::Solid { swatch: Some(n), tint, .. } if *tint < 1.0 => return self.take(&format!("{n} {}%", tint_percent(*tint))),
            Paint::Solid { color, .. } => return self.take(&color_name(*color)),
            Paint::Gradient(_) => "New Gradient Swatch",
            _ => "New Pattern Swatch",
        };
        let name = self.numbered(base, 1);
        self.taken.insert(name.clone());
        name
    }
    /// Count `name` as taken (a swatch or color group added another way).
    pub fn insert(&mut self, name: &str) {
        self.taken.insert(name.to_string());
    }
    /// The first of "base `from`", "base `from + 1`"… not taken.
    fn numbered(&mut self, base: &str, from: usize) -> String {
        let key = (base.to_string(), from);
        let start = self.next.get(&key).copied().unwrap_or(from);
        let (i, name) =
            (start..).map(|i| (i, format!("{base} {i}"))).find(|(_, n)| !self.taken.contains(n)).unwrap_or_else(|| (start, base.to_string()));
        self.next.insert(key, i + 1);
        name
    }
}

/// What [`Document::map_solid_paints`] applies to each linkable colour: `(colour, link, tint)`,
/// true when it changed them.
pub type LinkFn<'a> = dyn FnMut(&mut Color, &mut Option<String>, &mut f32) -> bool + 'a;

/// What [`Document::map_paints`] applies to each paint: the paint to put in its place, or `None`
/// to keep it.
pub type PaintFn<'a> = dyn FnMut(&Paint) -> Option<Paint> + 'a;

/// `f` as a [`PaintFn`]: a solid or gradient paint with `f` applied ([`Paint::map_links`]) when
/// `f` changed it, `None` for every other paint.
fn relink<'a>(f: &'a mut LinkFn<'_>) -> impl FnMut(&Paint) -> Option<Paint> + 'a {
    move |p| match p {
        Paint::Solid { .. } | Paint::Gradient(_) => {
            let mut q = p.clone();
            q.map_links(f).then_some(q)
        }
        _ => None,
    }
}

/// Put `f(p)` in place of `p` when it gives a paint. True when it did.
fn replace_paint(p: &mut Paint, f: &mut PaintFn) -> bool {
    match f(p) {
        Some(q) => {
            *p = q;
            true
        }
        None => false,
    }
}

/// Apply `f` to the paint a character style's attribute `key` holds and store the result in the
/// attribute. An attribute that is not a paint stays as it is. True when it changed.
fn map_style_paint(attrs: &mut serde_json::Map<String, serde_json::Value>, key: &str, f: &mut PaintFn) -> bool {
    let Some(value) = attrs.get_mut(key) else { return false };
    let Ok(paint) = serde_json::from_value::<Paint>(value.clone()) else { return false };
    let Some(paint) = f(&paint) else { return false };
    match serde_json::to_value(&paint) {
        Ok(changed) => {
            *value = changed;
            true
        }
        Err(_) => false,
    }
}

/// Every colour in the subtree of `n` with the swatch it links to: solid fills, strokes, text runs
/// and gradient stops (with their link), a dynamic symbol instance's own paints
/// ([`override_paints`]), then mesh points, in paint order.
pub fn node_colors(n: &Node, f: &mut dyn FnMut(&Color, Option<&str>)) {
    let _ = try_node_colors::<()>(n, &mut |c, s| {
        f(c, s);
        ControlFlow::Continue(())
    });
}

/// Whether the subtree of `n` holds any color [`node_colors`] visits. It stops at the first one.
pub fn node_has_colors(n: &Node) -> bool {
    try_node_colors(n, &mut |_, _| ControlFlow::Break(())).is_break()
}

/// [`node_colors`] that ends at the first color for which `f` returns [`ControlFlow::Break`]: no
/// paint or node after it is visited.
fn try_node_colors<B>(n: &Node, f: &mut dyn FnMut(&Color, Option<&str>) -> ControlFlow<B>) -> ControlFlow<B> {
    n.try_walk(&mut |m| {
        for p in node_paints(m).chain(override_paints(m)) {
            match p {
                Paint::Solid { color, swatch, .. } => f(color, swatch.as_deref())?,
                Paint::Gradient(g) => {
                    for s in &g.gradient.stops {
                        f(&s.color, s.swatch.as_deref())?;
                    }
                }
                _ => {}
            }
        }
        if let NodeKind::Mesh(mesh) = &m.kind {
            for p in &mesh.points {
                f(&p.color, p.swatch.as_deref())?;
            }
        }
        ControlFlow::Continue(())
    })
}

fn item_paint(it: &AppearanceItem) -> &Paint {
    match it {
        AppearanceItem::Fill(l) => &l.paint,
        AppearanceItem::Stroke(l) => &l.paint,
    }
}

fn item_paint_mut(it: &mut AppearanceItem) -> &mut Paint {
    match it {
        AppearanceItem::Fill(l) => &mut l.paint,
        AppearanceItem::Stroke(l) => &mut l.paint,
    }
}

/// A node's own paints, in order: appearance items, text runs, type path fills and strokes,
/// image colorize paint, and generated Repeater color.
pub fn node_paints(n: &Node) -> impl Iterator<Item = &Paint> {
    let (runs, type_path) = match &n.kind {
        NodeKind::Text(t) => (t.runs.as_slice(), t.type_path_paint.as_deref().map_or(&[][..], |a| a.items.as_slice())),
        _ => (&[][..], &[][..]),
    };
    n.appearance
        .items
        .iter()
        .map(item_paint)
        .chain(runs.iter().flat_map(|r| [&r.style.fill, &r.style.stroke]))
        .chain(type_path.iter().map(item_paint))
        .chain(n.extras().colorize.as_deref())
        .chain(n.extras().repeater_color.as_deref())
}

/// The paints a dynamic symbol instance keeps for objects of its art
/// ([`crate::symbol_overrides`]), which [`node_paints`] leaves out.
pub fn override_paints(n: &Node) -> impl Iterator<Item = &Paint> {
    n.extras().symbol_overrides.iter().flat_map(|o| [o.fill.as_ref(), o.stroke.as_ref()]).flatten()
}

/// Whether symbol instance `n` itself gives its symbol's art a pattern ([`override_paints`]).
pub fn overrides_with_pattern(n: &Node) -> bool {
    override_paints(n).any(|p| matches!(p, Paint::Pattern { .. }))
}

/// How an art traversal treats visibility and opacity.
#[derive(Clone, Copy)]
pub enum ShownArt {
    /// Use the node's visibility and opacity.
    Normally,
    /// A symbol or brush draws its root even when it is hidden.
    Root,
    /// Blend steps can show hidden or transparent keys and group members.
    BlendStep,
}

impl ShownArt {
    /// Whether this node can draw in the current context.
    pub fn includes(self, n: &Node) -> bool {
        self.includes_definition(n) && (n.opacity > 0.0 || matches!(self, Self::BlendStep))
    }

    /// Whether a node can draw, ignoring opacity that an instance may override.
    pub fn includes_definition(self, n: &Node) -> bool {
        (n.visible || !matches!(self, Self::Normally)) && !n.is_template()
    }

    /// The visibility and opacity rules for the node's children.
    pub fn members(self, n: &Node) -> Self {
        if matches!(n.kind, NodeKind::Blend { .. }) || (matches!(self, Self::BlendStep) && matches!(n.kind, NodeKind::Group { .. })) {
            Self::BlendStep
        } else {
            Self::Normally
        }
    }

    /// Visit the source art that can draw, in paint order.
    pub fn walk<'a>(self, n: &'a Node, visit: &mut impl FnMut(&'a Node)) {
        self.walk_where(n, Self::includes, visit);
    }

    /// [`Self::walk`], with `includes` in place of [`Self::includes`].
    pub fn walk_where<'a>(self, n: &'a Node, includes: impl Fn(Self, &Node) -> bool + Copy, visit: &mut impl FnMut(&'a Node)) {
        if includes(self, n) {
            visit(n);
            let shown = self.members(n);
            for c in shown_art_members(n) {
                shown.walk_where(c, includes, visit);
            }
        }
    }
}

/// The source children, excluding the Repeater boundary.
pub fn shown_art_members(n: &Node) -> &[Arc<Node>] {
    match &n.kind {
        NodeKind::Repeat(r) => r.repeated(),
        _ => n.children().map(Vec::as_slice).unwrap_or_default(),
    }
}

/// The names of the `symbols`, each given with its art, whose art holds an instance that gives its symbol's
/// art a pattern ([`overrides_with_pattern`]), at any depth and through the instances of other symbols too.
pub fn symbols_repainted_with_patterns<'a>(symbols: impl IntoIterator<Item = (&'a str, &'a Node)>) -> BTreeSet<String> {
    let mut placed_in = HashMap::<&str, Vec<&str>>::new();
    let mut pending = vec![];
    for (name, art) in symbols {
        ShownArt::Root.walk_where(art, ShownArt::includes_definition, &mut |n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                placed_in.entry(symbol).or_default().push(name);
                if overrides_with_pattern(n) {
                    pending.push(name);
                }
            }
        });
    }
    let mut found = BTreeSet::new();
    while let Some(name) = pending.pop() {
        if found.insert(name.to_owned()) {
            pending.extend(placed_in.get(name).into_iter().flatten());
        }
    }
    found
}

/// The paints a graph keeps for its series, its labels and its lines ([`crate::graph::GraphSpec`]), which
/// its marks, labels and lines take each time it is drawn again and which [`node_paints`] leaves out.
pub fn graph_paints(n: &Node) -> impl Iterator<Item = &Paint> {
    let g = n.extras().graph.as_deref();
    let series = g.into_iter().flat_map(|g| &g.series_paints).flat_map(|s| [s.fill.as_ref(), s.stroke.as_ref(), s.band_fill.as_ref()]).flatten();
    let labels = g.into_iter().flat_map(|g| [&g.label_styles.values, &g.label_styles.categories, &g.label_styles.legend]).flatten();
    let l = g.map(|g| &g.label_styles);
    let rows = l.into_iter().flat_map(|l| [&l.values_rows, &l.categories_rows, &l.legend_rows, &l.axis_rows, &l.ring_rows]).flatten();
    series.chain(labels.flat_map(|st| [&st.fill, &st.stroke])).chain(rows.flat_map(|r| [r.paint.fill.as_ref(), r.paint.stroke.as_ref()]).flatten())
}

/// Mutable [`graph_paints`] of graph `g`, in the same order.
pub fn graph_paints_mut(g: &mut crate::graph::GraphSpec) -> impl Iterator<Item = &mut Paint> {
    let series = g.series_paints.iter_mut().flat_map(|s| [s.fill.as_mut(), s.stroke.as_mut(), s.band_fill.as_mut()]).flatten();
    let l = &mut g.label_styles;
    let labels = [&mut l.values, &mut l.categories, &mut l.legend].into_iter().flatten();
    let rows = [&mut l.values_rows, &mut l.categories_rows, &mut l.legend_rows, &mut l.axis_rows, &mut l.ring_rows].into_iter().flatten();
    series
        .chain(labels.flat_map(|st| [&mut st.fill, &mut st.stroke]))
        .chain(rows.flat_map(|r| [r.paint.fill.as_mut(), r.paint.stroke.as_mut()]).flatten())
}

/// The place in [`graph_paints`] of the legend fill graph `n` keeps when it is the default black of a graph that picks
/// its legend labels' fill ([`crate::graph::GraphSpec::picks_legend_fill`]). Other graphs draw the kept fill as it is,
/// so it is visited and mapped.
fn default_legend_fill(n: &Node) -> Option<usize> {
    let g = n.extras().graph.as_deref()?;
    let l = &g.label_styles;
    if l.legend.is_none() || !g.picks_legend_fill() {
        return None;
    }
    let series = g.series_paints.iter().flat_map(|s| [&s.fill, &s.stroke, &s.band_fill]).flatten().count();
    Some(series + 2 * (usize::from(l.values.is_some()) + usize::from(l.categories.is_some())))
}

/// Mutable [`node_paints`], in the same order.
pub fn node_paints_mut(n: &mut Node) -> impl Iterator<Item = &mut Paint> {
    let (runs, type_path) = match &mut n.kind {
        NodeKind::Text(t) => {
            let t = &mut **t;
            (t.runs.as_mut_slice(), t.type_path_paint.as_deref_mut().map_or(&mut [][..], |a| a.items.as_mut_slice()))
        }
        _ => (&mut [][..], &mut [][..]),
    };
    let (colorize, repeater) = match n.extras.0.as_deref_mut() {
        Some(e) => (e.colorize.as_deref_mut(), e.repeater_color.as_deref_mut()),
        None => (None, None),
    };
    n.appearance
        .items
        .iter_mut()
        .map(item_paint_mut)
        .chain(runs.iter_mut().flat_map(|r| [&mut r.style.fill, &mut r.style.stroke]))
        .chain(type_path.iter_mut().map(item_paint_mut))
        .chain(colorize)
        .chain(repeater)
}

/// `n` with `f` applied to its subtree's paints, or `None` when nothing changed (then nothing was
/// copied). Also returns the number of changed paints.
fn map_node(n: &Node, f: &mut PaintFn) -> Option<(Node, usize)> {
    map_node_in(n, false, &mut |p, _| f(p))
}

/// [`map_node`] with whether each paint belongs to the art of an opacity mask, as `n` does when `in_mask`.
fn map_node_in(n: &Node, in_mask: bool, map: &mut dyn FnMut(&Paint, bool) -> Option<Paint>) -> Option<(Node, usize)> {
    let f = &mut |p: &Paint| map(p, in_mask);
    // `f` gives each own paint's replacement first, so unchanged nodes are never cloned.
    let changes: Vec<(usize, Paint)> = node_paints(n).enumerate().filter_map(|(i, p)| f(p).map(|q| (i, q))).collect();
    let mut count = changes.len();
    let mut out: Option<Node> = None;
    if !changes.is_empty() {
        let mut m = n.clone();
        let mut changes = changes.into_iter().peekable();
        for (i, p) in node_paints_mut(&mut m).enumerate() {
            if changes.peek().is_some_and(|c| c.0 == i)
                && let Some((_, q)) = changes.next()
            {
                *p = q;
            }
        }
        out = Some(m);
    }
    // A dynamic symbol instance's own paints for objects of its art (`symbol_overrides`).
    if !n.extras().symbol_overrides.is_empty() {
        let mut overrides = n.extras().symbol_overrides.clone();
        let mut k = 0;
        for p in overrides.iter_mut().flat_map(|o| [&mut o.fill, &mut o.stroke]).flatten() {
            k += usize::from(replace_paint(p, f));
        }
        if k > 0 {
            out.get_or_insert_with(|| n.clone()).extras_mut().symbol_overrides = overrides;
            count += k;
        }
    }
    // The gradient mesh points linked to a swatch.
    if let NodeKind::Mesh(mesh) = &n.kind {
        let linked = mesh.points.iter().enumerate().filter(|(_, p)| p.swatch.is_some());
        let changes: Vec<(usize, Paint)> =
            linked.filter_map(|(i, p)| f(&p.paint()).filter(|q| matches!(q, Paint::Solid { .. })).map(|q| (i, q))).collect();
        if !changes.is_empty()
            && let NodeKind::Mesh(m) = &mut out.get_or_insert_with(|| n.clone()).kind
        {
            count += changes.len();
            for (i, q) in changes {
                m.points[i].set_paint(&q);
            }
        }
    }
    // A graph's series and label paints, which its marks and labels take when it is drawn again.
    // The default black legend fill, which is not the legend labels' own, stays black.
    let default_legend = default_legend_fill(n);
    let graph: Vec<(usize, Paint)> =
        graph_paints(n).enumerate().filter(|(i, _)| Some(*i) != default_legend).filter_map(|(i, p)| f(p).map(|q| (i, q))).collect();
    if !graph.is_empty() {
        count += graph.len();
        let m = out.get_or_insert_with(|| n.clone());
        if let Some(spec) = m.extras_if_any().and_then(|e| e.graph.as_deref_mut()) {
            // A legend fill of the labels' own stays theirs when the change makes it black.
            spec.label_styles.mark_own_legend_fill();
            let mut graph = graph.into_iter().peekable();
            for (i, p) in graph_paints_mut(spec).enumerate() {
                if graph.peek().is_some_and(|c| c.0 == i)
                    && let Some((_, q)) = graph.next()
                {
                    *p = q;
                }
            }
        }
    }
    if let Some(ch) = n.children() {
        for (i, c) in ch.iter().enumerate() {
            if let Some((new, k)) = map_node_in(c, in_mask, map) {
                let m = out.get_or_insert_with(|| n.clone());
                if let Some(slot) = m.children_mut().and_then(|v| v.get_mut(i)) {
                    *slot = Arc::new(new);
                }
                count += k;
            }
        }
    }
    // Opacity mask art lives outside the tree, but its colours are the object's too (#1735).
    if let Some(mask) = n.extras().mask.as_deref()
        && let Some((new, k)) = map_node_in(&mask.art, true, map)
    {
        let m = out.get_or_insert_with(|| n.clone());
        if let Some(slot) = m.extras_if_any().and_then(|e| e.mask.as_deref_mut()) {
            slot.art = Arc::new(new);
            count += k;
        }
    }
    out.map(|m| (m, count))
}

/// Visit `n` and its subtree, the art of opacity masks included (mask art after the masked
/// object, before its children).
pub fn walk_with_masks<'a>(n: &'a Node, f: &mut dyn FnMut(&'a Node)) {
    f(n);
    if let Some(mask) = n.extras().mask.as_deref() {
        walk_with_masks(&mask.art, f);
    }
    for c in n.children().into_iter().flatten() {
        walk_with_masks(c, f);
    }
}

/// [`walk_with_masks`], with the art of an opacity mask that objects share visited once. `seen` holds the masks
/// visited, for one walk over trees that all stay in memory.
pub fn walk_with_masks_once<'a>(n: &'a Node, seen: &mut HashSet<*const Node>, f: &mut dyn FnMut(&'a Node)) {
    f(n);
    if let Some(mask) = n.extras().mask.as_deref()
        && seen.insert(Arc::as_ptr(&mask.art))
    {
        walk_with_masks_once(&mask.art, seen, f);
    }
    for c in n.children().into_iter().flatten() {
        walk_with_masks_once(c, seen, f);
    }
}

/// Visit each object of `roots` and of the opacity masks in them once, with the number of times that
/// [`walk_with_masks`] visits it from those roots, at most [`usize::MAX`]: the art of a mask that objects share
/// counts for each of them. The art of a mask comes after every object that has it, so this is not the order of
/// [`walk_with_masks`].
pub fn walk_with_mask_uses<'a>(roots: impl IntoIterator<Item = &'a Node>, f: &mut dyn FnMut(&'a Node, usize)) {
    /// Add the art of the masks in `n` to `arts`, each once and after the art of the masks in it.
    fn arts_in<'a>(n: &'a Node, seen: &mut HashSet<*const Node>, arts: &mut Vec<&'a Arc<Node>>) {
        n.walk(&mut |c| {
            if let Some(mask) = c.extras().mask.as_deref()
                && seen.insert(Arc::as_ptr(&mask.art))
            {
                arts_in(&mask.art, seen, arts);
                arts.push(&mask.art);
            }
        });
    }
    /// Visit `n`'s tree for `times` uses of it, which count for the masks in it too.
    fn visit<'a>(n: &'a Node, times: usize, uses: &mut HashMap<*const Node, usize>, f: &mut dyn FnMut(&'a Node, usize)) {
        n.walk(&mut |c| {
            f(c, times);
            if let Some(mask) = c.extras().mask.as_deref() {
                let held = uses.entry(Arc::as_ptr(&mask.art)).or_default();
                *held = held.saturating_add(times);
            }
        });
    }
    let (mut seen, mut arts, mut uses) = (HashSet::new(), vec![], HashMap::new());
    for root in roots {
        arts_in(root, &mut seen, &mut arts);
        visit(root, 1, &mut uses, f);
    }
    // From the last one back, every object that has a mask is visited before the art of the mask.
    for art in arts.into_iter().rev() {
        let times = uses.get(&Arc::as_ptr(art)).copied().unwrap_or_default();
        visit(art, times, &mut uses, f);
    }
}

/// [`Document::map_solid_paints`] for art a document keeps outside its trees, such as the art of a
/// brush: `f` applied to the linkable colors of `n` and its subtree (opacity masks included). Only
/// the nodes holding a changed paint are copied. Returns the number of changed paints.
pub fn map_node_solid_paints(n: &mut Node, f: &mut LinkFn) -> usize {
    map_node_paints(n, &mut relink(f))
}

/// [`map_node_solid_paints`] for a shared node, which stays shared when no paint changes.
pub fn map_shared_solid_paints(n: &mut Arc<Node>, f: &mut LinkFn) -> usize {
    map_tree(n, &mut relink(f))
}

/// [`Document::map_paints`] for art a document keeps outside its trees, such as the art of a brush:
/// `f` applied to every paint of `n` and its subtree (opacity masks included). Only the nodes
/// holding a changed paint are copied. Returns the number of changed paints.
pub fn map_node_paints(n: &mut Node, f: &mut PaintFn) -> usize {
    map_node_paints_in(n, &mut |p, _| f(p))
}

/// Map a node tree's paints, passing whether each paint belongs to an opacity mask.
pub(crate) fn map_node_paints_in(n: &mut Node, f: &mut dyn FnMut(&Paint, bool) -> Option<Paint>) -> usize {
    match map_node_in(n, false, f) {
        Some((new, count)) => {
            *n = new;
            count
        }
        None => 0,
    }
}

/// [`map_node_paints`] for a shared node, which stays shared when no paint changes.
pub fn map_shared_paints(n: &mut Arc<Node>, f: &mut PaintFn) -> usize {
    map_tree(n, f)
}

pub(crate) fn map_tree(n: &mut Arc<Node>, f: &mut PaintFn) -> usize {
    match map_node(n, f) {
        Some((new, count)) => {
            *n = Arc::new(new);
            count
        }
        None => 0,
    }
}

fn map_trees(v: &mut [Arc<Node>], f: &mut PaintFn) -> usize {
    v.iter_mut().map(|n| map_tree(n, f)).sum()
}

#[cfg(test)]
mod tests {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::SwatchGroup;

    use super::*;
    use crate::{Appearance, OpacityMask};

    /// The art of a mask that objects share is visited once, also when it is nested in another shared mask.
    #[test]
    fn a_shared_opacity_mask_is_visited_once() {
        let masked = |id: u64, mask: &OpacityMask| Arc::new(Node::group(NodeId(id), vec![]).with_mask(Some(Box::new(mask.clone()))));
        let inner = OpacityMask::new(Node::group(NodeId(1), vec![]), true);
        let outer = OpacityMask::new(Node::group(NodeId(2), vec![masked(3, &inner), masked(4, &inner)]), true);
        let (mut seen, mut visited) = (HashSet::new(), vec![]);
        let roots = [masked(5, &outer), masked(6, &outer)];
        for root in &roots {
            walk_with_masks_once(root, &mut seen, &mut |n| visited.push(n.id.0));
        }
        assert_eq!(visited, [5, 2, 3, 1, 4, 6]);
    }

    /// A group of two objects that share an opacity mask, whose art is such a group too, and so on through `levels`
    /// masks. The art of the innermost mask is an empty group.
    fn nested_shared_masks(doc: &mut Document, levels: usize) -> Node {
        let mut art = Node::group(doc.alloc_id(), vec![]);
        for _ in 0..levels {
            let mask = OpacityMask::new(art, true);
            let mut masked = || Arc::new(Node::group(doc.alloc_id(), vec![]).with_mask(Some(Box::new(mask.clone()))));
            let pair = vec![masked(), masked()];
            art = Node::group(doc.alloc_id(), pair);
        }
        art
    }

    /// An edit of a document changes each object of a shared mask once, and the objects that share the mask share
    /// the changed art.
    #[test]
    fn an_edit_changes_shared_nested_masks_once_and_keeps_them_shared() {
        let levels = 24;
        let mut doc = Document::new(100.0, 100.0);
        let group = Arc::new(nested_shared_masks(&mut doc, levels));
        doc.layers = vec![group.clone()];
        let mut edited = vec![];
        doc.edit_nodes_where(
            |_| true,
            |n| {
                edited.push(n.id);
                n.name = Some("Edited".into());
            },
        );
        // Each level has a group and its two members, and the innermost mask has one group.
        assert_eq!(edited.len(), 3 * levels + 1);
        assert_eq!(edited.iter().collect::<HashSet<_>>().len(), edited.len());

        let mask_of = |n: &Node| n.extras().mask.as_ref().map(|m| m.art.clone()).unwrap();
        let members = doc.layers[0].children().unwrap();
        let (first, second) = (mask_of(&members[0]), mask_of(&members[1]));
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(first.name.as_deref(), Some("Edited"));
        assert_eq!(mask_of(&group.children().unwrap()[0]).name, None, "the art before the edit stays as it was");
    }

    /// The art of a shared mask counts for each object that has it. Counting it takes one look at each mask, so masks
    /// in one another do not double the work, and a total too large to count stays at the largest count.
    #[test]
    fn the_count_with_masks_looks_at_a_shared_mask_once() {
        use std::cell::Cell;

        let levels = 24;
        let mut doc = Document::new(100.0, 100.0);
        let art = nested_shared_masks(&mut doc, levels);
        let looks = Cell::new(0);
        let counted = art.total_with_masks(&|_| {
            looks.set(looks.get() + 1);
            1
        });
        assert_eq!(looks.get(), 3 * levels + 1);
        // Each level has three objects of its own and the art of its mask twice.
        let expected = (0..levels).fold(1, |inside, _| 3 + 2 * inside);
        assert_eq!(counted, expected);
        assert_eq!(art.count_with_masks(), expected);

        let past_the_largest = nested_shared_masks(&mut doc, usize::BITS as usize + 1);
        assert_eq!(past_the_largest.count_with_masks(), usize::MAX);
    }

    /// A search of a document asks about each object of a shared mask once, also when masks nest in one another, and
    /// asks about no object after the one it finds.
    #[test]
    fn any_node_checks_shared_nested_masks_once_and_stops_on_a_match() {
        use std::cell::Cell;

        let mut doc = Document::new(100.0, 100.0);
        let masked = |id, mask: &OpacityMask| Arc::new(Node::group(id, vec![]).with_mask(Some(Box::new(mask.clone()))));
        let levels = 3;
        let mut mask = OpacityMask::new(Node::group(doc.alloc_id(), vec![]), true);
        for _ in 1..levels {
            let children = vec![masked(doc.alloc_id(), &mask), masked(doc.alloc_id(), &mask)];
            mask = OpacityMask::new(Node::group(doc.alloc_id(), children), true);
        }
        doc.add_layer(None);
        let top = [masked(doc.alloc_id(), &mask), masked(doc.alloc_id(), &mask)];
        for (layer, object) in doc.layers.iter_mut().zip(top) {
            Arc::make_mut(layer).children_mut().unwrap().push(object);
        }

        let nodes_per_level = 1 + 2; // The mask's art root and the two objects that use it.
        let calls = Cell::new(0);
        assert!(!doc.any_node(|_| {
            calls.set(calls.get() + 1);
            false
        }));
        assert_eq!(calls.get(), doc.layers.len() + levels * nodes_per_level);

        calls.set(0);
        assert!(doc.any_node(|_| {
            calls.set(calls.get() + 1);
            true
        }));
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn pattern_overrides_count_only_in_art_that_can_draw() {
        let mut instance = Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: "Inner".into(), xf: craft_geom::Affine::IDENTITY });
        let other_instance = Arc::new(instance.clone());
        let fill = Some(crate::pattern::pattern_paint("Tile"));
        instance.extras_mut().symbol_overrides.push(crate::SymbolOverride { fill, ..Default::default() });
        let mut hidden = Node::group(NodeId(2), vec![Arc::new(instance)]);
        hidden.visible = false;
        let nested_hidden = Node::group(NodeId(3), vec![Arc::new(hidden.clone())]);
        let clear_root = Node { opacity: 0.0, ..hidden.clone() };
        let nan_group = Node::group(NodeId(4), vec![Arc::new(Node { visible: true, opacity: f32::NAN, ..hidden.clone() })]);
        let mut clear_key = clear_root.clone();
        Arc::make_mut(&mut clear_key.children_mut().unwrap()[0]).visible = false;
        let other_key = Node::group(NodeId(5), vec![other_instance]);
        let blend = Node::new(NodeId(6), NodeKind::Blend { children: vec![Arc::new(clear_key), Arc::new(other_key)], spec: Box::default() });
        let symbols =
            [("Nested hidden", &nested_hidden), ("Hidden root", &hidden), ("Clear root", &clear_root), ("NaN group", &nan_group), ("Blend", &blend)];
        assert_eq!(
            symbols_repainted_with_patterns(symbols),
            BTreeSet::from(["Blend".into(), "Clear root".into(), "Hidden root".into(), "NaN group".into()])
        );
    }

    fn linked(color: Color, name: &str) -> Paint {
        linked_at(color, name, 1.0)
    }

    fn linked_at(color: Color, name: &str, tint: f32) -> Paint {
        Paint::Solid { color, swatch: Some(name.into()), tint }
    }

    /// The tints of a spot swatch are mixed from its RGB color only in a CMYK document and while the
    /// swatch is a spot color in the color the RGB one was given with.
    #[test]
    fn a_tint_source_counts_only_for_the_spot_color_it_was_given_with() {
        let (cmyk, rgb) = (Color::cmyk(0.8, 0.3, 0.0, 0.1), Color::rgb(0.1, 0.4, 0.9));
        let mut d = Document::new_with_mode(100.0, 100.0, crate::ColorMode::Cmyk);
        for (name, spot) in [("Harbor", true), ("House", false)] {
            d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(cmyk), global: true, spot });
            assert_eq!(d.set_tint_source(name, rgb), spot, "{name}");
        }
        assert!(!d.set_tint_source("Missing", rgb));
        assert!(!d.set_tint_source("Harbor", Color::lab(50.0, 20.0, 10.0)), "the RGB source stays");
        assert_eq!(d.tint_sources.keys().collect::<Vec<_>>(), ["Harbor"], "a process color takes none");
        assert_eq!(d.tint_paint("Harbor", 0.5).unwrap(), linked_at(rgb.tinted(0.5), "Harbor", 0.5));
        assert_eq!(d.tint_paint("Harbor", 1.0).unwrap(), linked(cmyk, "Harbor"), "the full ink stays in CMYK");
        assert_eq!(d.tint_paint("House", 0.5).unwrap(), linked_at(cmyk.tinted(0.5), "House", 0.5));

        let scaled = Some(cmyk.tinted(0.5));
        let half = |d: &Document| d.tint_paint("Harbor", 0.5).unwrap().color();
        let mut in_rgb = d.clone();
        in_rgb.color_mode = crate::ColorMode::Rgb;
        assert_eq!(half(&in_rgb), scaled, "an RGB document");
        let mut process = d.clone();
        process.swatch_mut("Harbor").unwrap().spot = false;
        assert_eq!(half(&process), scaled, "a process color");
        let green = Color::cmyk(0.6, 0.0, 0.9, 0.0);
        d.swatch_mut("Harbor").unwrap().paint = Paint::solid(green);
        assert_eq!(half(&d), Some(green.tinted(0.5)), "another color");
    }

    #[test]
    fn a_non_rgb_tint_source_is_ignored() {
        let cmyk = Color::cmyk(0.8, 0.3, 0.0, 0.1);
        let ink = Color::lab(50.0, 20.0, 10.0);
        let mut d = Document::new_with_mode(100.0, 100.0, crate::ColorMode::Cmyk);
        d.swatches.push(Swatch { name: "Harbor".into(), paint: Paint::solid(cmyk), global: true, spot: true });
        d.set_tint_source("Harbor", ink);
        assert!(d.tint_sources.is_empty());
        d.tint_sources.insert("Harbor".into(), TintSource { shown: cmyk, ink });
        assert_eq!(d.tint_paint("Harbor", 0.5), Some(linked_at(cmyk.tinted(0.5), "Harbor", 0.5)));
    }

    /// Stops take the source of their swatch's tints where they show the swatch's color at their tint.
    #[test]
    fn stops_take_the_source_of_their_swatch() {
        use vectorcraft_color::{GradientKind, GradientStop};

        let (cmyk, rgb) = (Color::cmyk(0.8, 0.3, 0.0, 0.1), Color::rgb(0.1, 0.4, 0.9));
        let mut d = Document::new_with_mode(100.0, 100.0, crate::ColorMode::Cmyk);
        d.swatches.push(Swatch { name: "Harbor".into(), paint: Paint::solid(cmyk), global: true, spot: true });
        let stop = |at, color, tint| GradientStop { swatch: Some("Harbor".into()), tint, ..GradientStop::new(at, color) };
        let mut g =
            Gradient::new(GradientKind::Linear, vec![stop(0.0, cmyk, 1.0), stop(0.5, rgb.tinted(0.5), 0.5), stop(1.0, cmyk.tinted(0.2), 0.2)]);
        assert!(!d.source_stops(&mut g), "without a source");
        d.set_tint_source("Harbor", rgb);
        assert!(d.source_stops(&mut g));
        assert_eq!(g.stops.iter().map(GradientStop::tint_source).collect::<Vec<_>>(), [Some(rgb), Some(rgb), None], "a stop in another color");
        assert!(!d.source_stops(&mut g), "nothing more to change");
        d.tint_sources = Default::default();
        assert!(d.source_stops(&mut g));
        assert_eq!(g.stops.len(), 3);
        assert!(g.stops.iter().all(|s| s.tints.is_none()), "the source is gone");
    }

    /// A name stands for its first swatch, which is an ungrouped one before one in a color group.
    #[test]
    fn a_name_is_in_the_group_of_its_first_swatch() {
        let named = |name: &str| Swatch { name: name.into(), paint: Paint::solid(Color::BLACK), global: true, spot: false };
        let mut d = Document::new(100.0, 100.0);
        d.swatches.push(named("Twin"));
        for (group, swatches) in [("First", vec![named("Twin"), named("Pair")]), ("Second", vec![named("Pair")])] {
            d.swatch_groups.push(SwatchGroup { name: group.into(), swatches });
        }
        let group = |d: &Document, name: &str| d.swatch_group_of(name).map(|g| d.swatch_groups[g].name.clone());
        assert_eq!((group(&d, "Twin"), group(&d, "Pair"), group(&d, "None")), (None, Some("First".into()), None));
        d.remove_swatch("Twin").unwrap();
        assert_eq!(group(&d, "Twin"), Some("First".into()), "the grouped one is left");
    }

    /// The first swatches linked keep their links, Registration's always, and a swatch linked again
    /// counts once. Past the limit a paint, a gradient stop and a gradient keep their colors only.
    #[test]
    fn swatch_links_past_the_limit_are_removed() {
        let red = Color::rgb(1.0, 0.0, 0.0);
        let mut stops = vec![vectorcraft_color::GradientStop::new(0.0, red), vectorcraft_color::GradientStop::new(1.0, red)];
        stops[0].swatch = Some("A".into());
        stops[1].swatch = Some("D".into());
        let mut gradient = vectorcraft_color::GradientPaint::new(vectorcraft_color::Gradient::new(vectorcraft_color::GradientKind::Linear, stops));
        gradient.swatch = Some("Fade".into());
        let half = Paint::Solid { color: red, swatch: Some("C".into()), tint: 0.5 };
        let mut d = Document::new(100.0, 100.0);
        let layer = d.layers[0].id;
        let mut ids = vec![];
        for paint in [
            linked(red, "A"),
            linked(red, REGISTRATION),
            linked(red, "A"),
            linked(red, "B"),
            half,
            Paint::Gradient(Box::new(gradient)),
            linked(red, "B"),
        ] {
            let id = d.alloc_id();
            let r = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
            d.insert(Some(layer), usize::MAX, Node::path(id, r, Appearance::basic(paint, Paint::None, 0.0))).unwrap();
            ids.push(id);
        }

        let (kept, cut) = d.limit_linked_swatches(2);
        assert_eq!(kept, HashSet::from(["A", "B"].map(String::from)));
        assert_eq!(cut, HashSet::from(["C", "D", "Fade"].map(String::from)));
        let paint = |i: usize| node_paints(d.node(ids[i]).unwrap()).next().unwrap().clone();
        let links = [(0, "A"), (1, REGISTRATION), (2, "A"), (3, "B"), (6, "B")];
        assert!(links.iter().all(|(i, name)| paint(*i) == linked(red, name)));
        assert_eq!(paint(4), Paint::solid(red));
        let Paint::Gradient(g) = paint(5) else { panic!("{:?}", paint(5)) };
        assert_eq!(g.swatch, None);
        assert_eq!(g.gradient.stops.iter().map(|s| s.swatch.as_deref()).collect::<Vec<_>>(), [Some("A"), None]);
    }

    /// A document with a grouped global swatch "Brand", a rectangle filled with it and an unlinked one.
    fn doc() -> (Document, NodeId, NodeId) {
        let mut d = Document::new(100.0, 100.0);
        let red = Color::rgb(1.0, 0.0, 0.0);
        d.swatch_groups.push(SwatchGroup {
            name: "Mine".into(),
            swatches: vec![Swatch { name: "Brand".into(), paint: Paint::solid(red), global: true, spot: false }],
        });
        let layer = d.layers[0].id;
        let mut ids = vec![];
        for paint in [linked(red, "Brand"), Paint::solid(red)] {
            let id = d.alloc_id();
            let r = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
            d.insert(Some(layer), usize::MAX, Node::path(id, r, Appearance::basic(paint, Paint::None, 0.0))).unwrap();
            ids.push(id);
        }
        (d, ids[0], ids[1])
    }

    #[test]
    fn lookups_cover_colour_groups() {
        let (mut d, _, _) = doc();
        let total = d.swatches.len() + d.swatch_groups.iter().map(|g| g.swatches.len()).sum::<usize>();
        assert_eq!(d.swatches_iter().count(), total);
        assert!(d.swatch("Brand").is_some_and(|s| s.global));
        assert_eq!(d.swatch_group_of("Brand").map(|g| d.swatch_groups[g].name.as_str()), Some("Mine"));
        d.swatch_mut("Brand").unwrap().spot = true;
        assert!(d.swatch("Brand").unwrap().spot);
        assert!(d.swatch_name_taken("Mine") && d.swatch_name_taken("Brand") && !d.swatch_name_taken("Nope"));
        assert_eq!(d.remove_swatch("Brand").map(|s| s.name), Some("Brand".into()));
        assert!(d.swatch("Brand").is_none() && d.remove_swatch("Brand").is_none());
    }

    /// Several names at once give what [`Document::swatch`] gives for each: the first swatch of a
    /// name held twice, one in a color group, and the built-in Registration swatch. The swatches are
    /// read once for all the names, and no further than the last one looked for.
    #[test]
    fn swatches_named_finds_what_swatch_finds() {
        let (mut d, _, _) = doc();
        let ink = |k: f32| Swatch { name: "Ink".into(), paint: Paint::solid(Color::gray(k)), global: true, spot: true };
        let before_ink = d.swatches.len();
        d.swatches.extend([ink(0.2), ink(0.8)]);
        let names = ["Ink", "Brand", REGISTRATION, "Nope"];
        let before = swatch_scans();
        let found = d.swatches_named(names);
        assert_eq!(swatch_scans() - before, d.swatches_iter().count());
        assert_eq!(found.len(), 3);
        assert_eq!(found.get("Ink").copied(), Some(&ink(0.2)));
        for name in names {
            assert_eq!(found.get(name).copied(), d.swatch(name), "{name}");
        }

        let before = swatch_scans();
        assert!(d.swatches_named([]).is_empty());
        assert_eq!(swatch_scans() - before, 0);
        let one = d.swatches_named(["Ink"]);
        assert_eq!(swatch_scans() - before, before_ink + 1);
        assert_eq!(one, HashMap::from([("Ink", &ink(0.2))]));
    }

    #[test]
    fn default_names_follow_the_colour_model() {
        assert_eq!(color_name(Color::cmyk(0.1, 0.2, 0.3, -1e-7)), "C=10 M=20 Y=30 K=0");
        assert_eq!(color_name(Color::rgb(1.0, 0.5, -1e-7)), "R=255 G=128 B=0");
        assert_eq!(color_name(Color::Gray { k: 0.4 }), "Gray K=40");
        let (d, _, _) = doc();
        assert_eq!(d.free_swatch_name("Brand"), "Brand 2");
        assert_eq!(d.free_swatch_name("Mine"), "Mine 2", "colour groups share the namespace");
        assert_eq!(d.new_swatch_name(&Paint::solid(Color::rgb(1.0, 0.0, 0.0))), "R=255 G=0 B=0");
    }

    #[test]
    fn default_names_read_negative_zero_as_zero() {
        assert_eq!(color_name(Color::Rgb { r: -0.0, g: 0.5, b: -0.0 }), "R=0 G=128 B=0");
        assert_eq!(color_name(Color::Cmyk { c: -0.0, m: 0.2, y: 0.3, k: -0.0 }), "C=0 M=20 Y=30 K=0");
        assert_eq!(color_name(Color::Gray { k: -0.0 }), "Gray K=0");
        assert_eq!(color_name(Color::Lab { l: 50.0, a: -0.4, b: -0.0 }), "L=50 a=0 b=0");
    }

    #[test]
    fn default_names_round_halves_away_from_zero() {
        assert_eq!(color_name(Color::Lab { l: 52.5, a: -30.5, b: 0.5 }), "L=53 a=-31 b=1");
        assert_eq!(color_name(Color::cmyk(0.125, 0.0, 0.0, 0.0)), "C=13 M=0 Y=0 K=0");
        assert_eq!(color_name(Color::Gray { k: 0.125 }), "Gray K=13");
        assert_eq!(color_channels(Color::Lab { l: 52.4, a: -30.4, b: 0.0 }), [("L", 52.0), ("a", -30.0), ("b", 0.0)]);
    }

    #[test]
    fn free_swatch_names_match_naming_each_swatch_as_it_is_added() {
        let (mut d, _, _) = doc();
        let mut names = d.free_swatch_names();
        for base in ["Brand", "Brand", "Mine", "Fresh", "Fresh", "Brand 2", "Brand", REGISTRATION, "Fresh 3", "Fresh", "Mine 2"] {
            let want = d.free_swatch_name(base);
            assert_eq!(names.take(base), want, "{base}");
            d.swatches.push(Swatch { name: want, paint: Paint::solid(Color::BLACK), global: false, spot: false });
        }
        let added: Vec<&str> = d.swatches.iter().rev().take(11).rev().map(|w| w.name.as_str()).collect();
        assert_eq!(
            added,
            ["Brand 2", "Brand 3", "Mine 2", "Fresh", "Fresh 2", "Brand 2 2", "Brand 4", "[Registration] 2", "Fresh 3", "Fresh 4", "Mine 2 2"]
        );
    }

    #[test]
    fn free_swatch_names_match_new_swatch_names_as_swatches_are_added() {
        let (mut d, _, _) = doc();
        let red = Color::rgb(1.0, 0.0, 0.0);
        d.swatches.push(Swatch { name: "New Gradient Swatch 2".into(), paint: Paint::solid(red), global: false, spot: false });
        let mut names = d.free_swatch_names();
        // A name taken another way (a group made alongside) counts for both.
        names.insert("R=255 G=0 B=0 3");
        d.swatch_groups.push(SwatchGroup { name: "R=255 G=0 B=0 3".into(), swatches: vec![] });
        let tint = Paint::Solid { color: red, swatch: Some("Brand".into()), tint: 0.4 };
        let gradient = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(Default::default())));
        let paints = [Paint::solid(red), Paint::solid(red), gradient.clone(), tint.clone(), Paint::solid(red), gradient.clone(), tint, gradient];
        let mut added = vec![];
        for paint in paints {
            let want = d.new_swatch_name(&paint);
            assert_eq!(names.take_new(&paint), want);
            d.swatches.push(Swatch { name: want.clone(), paint, global: false, spot: false });
            added.push(want);
        }
        assert_eq!(
            added,
            [
                "R=255 G=0 B=0",
                "R=255 G=0 B=0 2",
                "New Gradient Swatch 1",
                "Brand 40%",
                "R=255 G=0 B=0 4",
                "New Gradient Swatch 3",
                "Brand 40% 2",
                "New Gradient Swatch 4"
            ]
        );
    }

    #[test]
    fn mapping_copies_only_changed_nodes() {
        let (mut d, a, b) = doc();
        let before = d.clone();
        let blue = Color::rgb(0.0, 0.0, 1.0);
        let n = d.map_solid_paints(&mut |c, s, _| {
            if s.as_deref() != Some("Brand") {
                return false;
            }
            *c = blue;
            true
        });
        assert_eq!(n, 1);
        assert_eq!(d.node(a).unwrap().appearance.fill_paint(), linked(blue, "Brand"));
        assert_eq!(d.node(b).unwrap().appearance.fill_paint(), Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        let unchanged = |d: &Document| d.layers[0].children().unwrap()[1].clone();
        assert!(Arc::ptr_eq(&unchanged(&d), &unchanged(&before)), "the unlinked rectangle is shared, not copied");
        // Nothing to change: the tree is untouched.
        let again = d.clone();
        assert_eq!(d.map_solid_paints(&mut |_, _, _| false), 0);
        assert!(Arc::ptr_eq(&d.layers[0], &again.layers[0]));
    }

    #[test]
    fn mapping_reaches_graph_designs_and_the_tile_that_pattern_cancel_puts_back() {
        let (mut d, a, _) = doc();
        let art = d.node_arc(a).cloned().unwrap();
        d.graph_designs.push(crate::GraphDesign { name: "Bar".into(), art: art.clone() });
        d.pattern_edit =
            Some(crate::PatternEdit { pattern: "Tile".into(), layer: NodeId(0), original: Some(crate::PatternDef::new("Tile", vec![art])) });
        let mut loose = d.node(a).unwrap().clone();
        let blue = Color::rgb(0.0, 0.0, 1.0);
        let mut to_blue = |c: &mut Color, s: &mut Option<String>, _: &mut f32| s.as_deref() == Some("Brand") && std::mem::replace(c, blue) != blue;
        assert_eq!(d.map_solid_paints(&mut to_blue), 3, "the layer's rectangle, the design and the Cancel tile");
        assert_eq!(d.graph_designs[0].art.appearance.fill_paint(), linked(blue, "Brand"));
        let tile = &d.pattern_edit.as_ref().unwrap().original.as_ref().unwrap().art[0];
        assert_eq!(tile.appearance.fill_paint(), linked(blue, "Brand"));
        assert_eq!(map_node_solid_paints(&mut loose, &mut to_blue), 1);
        assert_eq!(loose.appearance.fill_paint(), linked(blue, "Brand"));
        assert_eq!(map_node_solid_paints(&mut loose, &mut to_blue), 0, "nothing left to change");
    }

    #[test]
    fn mapping_reaches_the_series_and_label_paints_a_graph_keeps() {
        let (mut d, a, _) = doc();
        let red = linked(Color::rgb(1.0, 0.0, 0.0), "Brand");
        let spec = crate::graph::GraphSpec {
            series_paints: vec![crate::SeriesPaint {
                fill: Some(red.clone()),
                stroke: Some(red.clone()),
                band_fill: Some(red.clone()),
                ..Default::default()
            }],
            label_styles: crate::graph::LabelStyles {
                legend: Some(crate::CharStyle { fill: red.clone(), stroke: Paint::None, ..Default::default() }),
                values_rows: Some(crate::LabelRows {
                    paint: crate::SeriesPaint { fill: Some(red.clone()), ..Default::default() },
                    ..Default::default()
                }),
                axis_rows: Some(crate::LabelRows {
                    paint: crate::SeriesPaint { stroke: Some(red.clone()), ..Default::default() },
                    ..Default::default()
                }),
                ring_rows: Some(crate::LabelRows {
                    paint: crate::SeriesPaint { stroke: Some(red.clone()), ..Default::default() },
                    ..Default::default()
                }),
                ..Default::default()
            },
            ..Default::default()
        };
        d.node_mut(a).unwrap().extras_mut().graph = Some(Box::new(spec));
        let mut seen = 0;
        d.visit_paints(&mut |p| seen += usize::from(*p == red));
        assert_eq!(seen, 8, "the fill, and the graph's series fill, stroke and band fill, legend fill, value fill row, axis and ring stroke rows");
        let blue = Color::rgb(0.0, 0.0, 1.0);
        let mut to_blue = |c: &mut Color, s: &mut Option<String>, _: &mut f32| s.as_deref() == Some("Brand") && std::mem::replace(c, blue) != blue;
        assert_eq!(d.map_solid_paints(&mut to_blue), 8);
        let g = d.node(a).unwrap().extras().graph.clone().unwrap();
        assert_eq!(g.series_paints[0].fill, Some(linked(blue, "Brand")));
        assert_eq!(g.series_paints[0].stroke, Some(linked(blue, "Brand")));
        assert_eq!(g.series_paints[0].band_fill, Some(linked(blue, "Brand")));
        let legend = g.label_styles.legend.unwrap();
        assert_eq!((legend.fill, legend.stroke), (linked(blue, "Brand"), Paint::None));
        assert_eq!(g.label_styles.values_rows.unwrap().paint.fill, Some(linked(blue, "Brand")));
        assert_eq!(g.label_styles.axis_rows.unwrap().paint.stroke, Some(linked(blue, "Brand")));
        assert_eq!(g.label_styles.ring_rows.unwrap().paint.stroke, Some(linked(blue, "Brand")));
        let mut cleared = |p: &Paint| (*p == linked(blue, "Brand")).then_some(Paint::None);
        assert_eq!(d.map_paints(&mut cleared), 8, "the fill and the graph's seven");
        assert_eq!(graph_paints(d.node(a).unwrap()).count(), 8, "the graph's seven and the legend's stroke");
        assert!(graph_paints(d.node(a).unwrap()).all(Paint::is_none));
    }

    #[test]
    fn a_legend_fill_mapped_to_black_stays_the_labels_own() {
        let (mut d, a, _) = doc();
        let red = linked(Color::rgb(1.0, 0.0, 0.0), "Brand");
        let spec = crate::graph::GraphSpec {
            label_styles: crate::graph::LabelStyles { legend: Some(crate::CharStyle { fill: red, ..Default::default() }), ..Default::default() },
            ..Default::default()
        };
        assert!(spec.label_styles.legend_fill_is_own() && !spec.label_styles.legend_fill_set, "not black, saved without the mark");
        d.node_mut(a).unwrap().extras_mut().graph = Some(Box::new(spec));
        let mut to_black = |c: &mut Color, s: &mut Option<String>, _: &mut f32| {
            s.as_deref() == Some("Brand") && {
                *c = Color::BLACK;
                *s = None;
                true
            }
        };
        assert_eq!(d.map_solid_paints(&mut to_black), 2, "the rectangle's fill and the legend fill");
        let styles = d.node(a).unwrap().extras().graph.clone().unwrap().label_styles;
        assert_eq!(styles.legend.unwrap().fill, Paint::solid(Color::BLACK));
        assert!(styles.legend_fill_set, "the black fill is still the labels' own");
    }

    #[test]
    fn the_default_black_legend_fill_is_left_as_it_is() {
        use crate::graph::GraphKind;
        // Only a pie with Legends in Wedges picks its legend labels' fill; the other graphs draw the kept black.
        for (kind, in_wedges, picks) in [(GraphKind::Pie, true, true), (GraphKind::Pie, false, false), (GraphKind::Column, true, false)] {
            let (mut d, a, _) = doc();
            let black = || crate::CharStyle { fill: Paint::solid(Color::BLACK), size: 11.0, ..Default::default() };
            let spec = crate::graph::GraphSpec {
                kind,
                legend: true,
                pie_legend_in_wedges: in_wedges,
                series_paints: vec![crate::SeriesPaint { fill: Some(Paint::solid(Color::BLACK)), ..Default::default() }],
                label_styles: crate::graph::LabelStyles { values: Some(black()), legend: Some(black()), ..Default::default() },
                ..Default::default()
            };
            let blacks = |d: &Document| {
                let mut seen = 0;
                d.visit_paints(&mut |p| seen += usize::from(*p == Paint::solid(Color::BLACK)));
                seen
            };
            let before = blacks(&d);
            d.node_mut(a).unwrap().extras_mut().graph = Some(Box::new(spec));
            let want = if picks { 2 } else { 3 };
            assert_eq!(blacks(&d) - before, want, "{kind:?}, in wedges {in_wedges}: the series, value labels' and legend fills visited");
            let mut link_black = |c: &mut Color, s: &mut Option<String>, _: &mut f32| *c == Color::BLACK && s.replace("Black".into()).is_none();
            assert_eq!(d.map_solid_paints_in(&[a], &mut link_black), want, "{kind:?}, in wedges {in_wedges}");
            let styles = d.node(a).unwrap().extras().graph.clone().unwrap().label_styles;
            let legend = if picks { Paint::solid(Color::BLACK) } else { linked(Color::BLACK, "Black") };
            assert_eq!(styles.legend.unwrap().fill, legend, "{kind:?}, in wedges {in_wedges}: linked unless the pie picks the fill");
            assert_eq!(styles.values.unwrap().fill, linked(Color::BLACK, "Black"));
        }
    }

    #[test]
    fn mapping_within_ids_visits_each_paint_once() {
        let (mut d, a, b) = doc();
        let layer = d.layers[0].id;
        let mut seen = 0;
        let n = d.map_solid_paints_in(&[layer, a], &mut |_, s, _| {
            seen += 1;
            s.take().is_some()
        });
        assert_eq!((n, seen), (1, 2), "the layer covers `a`: each fill is visited once");
        assert_eq!(d.node(a).unwrap().appearance.fill_paint(), Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        let mut colors = vec![];
        node_colors(d.node(b).unwrap(), &mut |c, s| colors.push((*c, s.map(str::to_string))));
        assert_eq!(colors, [(Color::rgb(1.0, 0.0, 0.0), None)]);
    }

    /// [`Document::map_solid_paints_in`] with each ancestor searched for in `ids` rather than looked up in a set.
    fn map_solid_paints_in_by_search(d: &mut Document, ids: &[NodeId], f: &mut LinkFn) -> usize {
        let roots: Vec<NodeId> =
            ids.iter().copied().filter(|id| !d.ancestry(*id).is_some_and(|a| a[..a.len() - 1].iter().any(|p| ids.contains(p)))).collect();
        let mut n = 0;
        let mut g = relink(f);
        for id in roots {
            let Some(node) = d.node(id) else { continue };
            if let Some((new, count)) = map_node(node, &mut g)
                && let Some(slot) = d.node_mut(id)
            {
                *slot = new;
                n += count;
            }
        }
        n
    }

    #[test]
    fn mapping_within_ids_matches_a_search_of_the_ids() {
        // Two layers: the first holds group `outer` (group `inner` with two rectangles, and a
        // rectangle) and a rectangle; the second holds a rectangle. Each rectangle has its own color.
        let mut d = Document::new(100.0, 100.0);
        let first = d.layers[0].id;
        let second = d.alloc_id();
        d.insert(None, usize::MAX, Node::layer(second, "Second", crate::LayerColor::Preset(1))).unwrap();
        let rect = |d: &mut Document, i: u8| {
            let id = d.alloc_id();
            let r = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
            let color = Color::rgb(f32::from(i) / 8.0, 0.0, 0.0);
            (id, Arc::new(Node::path(id, r, Appearance::basic(Paint::solid(color), Paint::solid(color), 1.0))))
        };
        let (r1, n1) = rect(&mut d, 1);
        let (r2, n2) = rect(&mut d, 2);
        let (r3, n3) = rect(&mut d, 3);
        let (r4, n4) = rect(&mut d, 4);
        let (r5, n5) = rect(&mut d, 5);
        let (inner, outer) = (d.alloc_id(), d.alloc_id());
        let outer_node = Node::group(outer, vec![Arc::new(Node::group(inner, vec![n1, n2])), n3]);
        d.insert(Some(first), usize::MAX, outer_node).unwrap();
        d.insert(Some(first), usize::MAX, Arc::unwrap_or_clone(n4)).unwrap();
        d.insert(Some(second), usize::MAX, Arc::unwrap_or_clone(n5)).unwrap();
        let missing = NodeId(u64::MAX);
        let all = [first, second, outer, inner, r1, r2, r3, r4, r5, missing];
        // Every list of up to three of them: nested ids in both orders, duplicates, a missing id and none.
        let mut lists: Vec<Vec<NodeId>> = vec![vec![]];
        let mut shorter: Vec<Vec<NodeId>> = vec![vec![]];
        for _ in 0..3 {
            shorter = shorter.iter().flat_map(|l| all.map(|id| [l.as_slice(), &[id]].concat())).collect();
            lists.extend(shorter.iter().cloned());
        }
        assert_eq!(lists.len(), 1 + 10 + 100 + 1000);
        for ids in &lists {
            // A callback that changes every paint it visits, so a paint visited twice counts twice.
            let run = |map: &dyn Fn(&mut Document, &[NodeId], &mut LinkFn) -> usize| {
                let mut d = d.clone();
                let mut visits = vec![];
                let n = map(&mut d, ids, &mut |c, s, t| {
                    visits.push((*c, s.clone(), *t));
                    *s = Some(format!("{}", visits.len()));
                    *t *= 0.5;
                    true
                });
                (n, visits, d.layers)
            };
            let by_set = run(&|d, ids, f| d.map_solid_paints_in(ids, f));
            let by_search = run(&|d, ids, f| map_solid_paints_in_by_search(d, ids, f));
            assert_eq!(by_set, by_search, "{ids:?}");
        }
    }

    /// The colors [`node_colors`] visits, in its order, by a [`Node::walk`] that reads the whole subtree.
    fn full_walk(n: &Node, f: &mut dyn FnMut(&Color, Option<&str>)) {
        n.walk(&mut |m| {
            for p in node_paints(m).chain(override_paints(m)) {
                match p {
                    Paint::Solid { color, swatch, .. } => f(color, swatch.as_deref()),
                    Paint::Gradient(g) => g.gradient.stops.iter().for_each(|s| f(&s.color, s.swatch.as_deref())),
                    _ => {}
                }
            }
            if let NodeKind::Mesh(mesh) = &m.kind {
                mesh.points.iter().for_each(|p| f(&p.color, p.swatch.as_deref()));
            }
        });
    }

    /// Whether [`full_walk`] finds a color in `n`.
    fn full_walk_has_colors(n: &Node) -> bool {
        let mut found = false;
        full_walk(n, &mut |_, _| found = true);
        found
    }

    /// The colors of `n` by [`full_walk`], in order.
    fn full_walk_colors(n: &Node) -> Vec<(Color, Option<String>)> {
        let mut out = vec![];
        full_walk(n, &mut |c, s| out.push((*c, s.map(str::to_string))));
        out
    }

    fn square(id: u64, fill: Paint, stroke: Paint) -> Node {
        Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(fill, stroke, 1.0))
    }

    fn holder(id: u64, kind: fn(Vec<Arc<Node>>) -> NodeKind, children: Vec<Node>) -> Node {
        Node::new(NodeId(id), kind(children.into_iter().map(Arc::new).collect()))
    }

    /// One node of each kind of paint [`node_colors`] reads or skips, with whether it shows a color.
    fn color_cases() -> Vec<(&'static str, Node, bool)> {
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let gradient = |stops: usize| {
            let mut g = vectorcraft_color::Gradient::default();
            g.stops.truncate(stops);
            Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(g)))
        };
        let pattern = Paint::Pattern { pattern: "Dots".into(), xf: craft_geom::Affine::IDENTITY };
        let area = shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0));
        let mesh = crate::GradientMesh::for_path_with(&area, 2, 2, &|_| (Color::BLACK, 1.0)).unwrap();
        let mut empty_mesh = mesh.clone();
        empty_mesh.points.clear();
        let text = |fill: Paint| {
            let style = crate::CharStyle { fill, stroke: Paint::None, ..Default::default() };
            let mut n = Node::new(NodeId(20), NodeKind::Text(Box::new(crate::TextObject::point(craft_geom::Point::new(0.0, 0.0), "Hi", style))));
            n.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
            n
        };
        let image = |colorize: Option<Paint>| {
            let im = crate::ImageObject {
                key: "k".into(),
                width: 2,
                height: 2,
                xf: craft_geom::Affine::IDENTITY,
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            let mut n = Node::new(NodeId(21), NodeKind::Image(Box::new(im)));
            n.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
            n.extras_mut().colorize = colorize.map(Box::new);
            n
        };
        let overridden = |fill: Option<Paint>| {
            let mut n = square(22, Paint::None, Paint::None);
            n.extras_mut().symbol_overrides = vec![crate::SymbolOverride { path: vec![0], fill, ..Default::default() }];
            n
        };
        let masked = {
            let mut n = square(23, Paint::None, Paint::None);
            n.extras_mut().mask = Some(Box::new(crate::OpacityMask::new(square(24, red.clone(), Paint::None), true)));
            n
        };
        let group = |children| NodeKind::Group { children, clip: false };
        let clip = |children| NodeKind::Group { children, clip: true };
        let compound = |children| NodeKind::Compound { children, rule: Default::default() };
        let blend = |children| NodeKind::Blend { children, spec: Default::default() };
        let blank = |id| square(id, Paint::None, Paint::None);
        vec![
            ("no paint", blank(1), false),
            ("solid fill", square(2, red.clone(), Paint::None), true),
            ("solid stroke", square(3, Paint::None, red.clone()), true),
            ("pattern only", square(4, pattern.clone(), pattern.clone()), false),
            ("gradient without stops", square(5, gradient(0), Paint::None), false),
            ("gradient with stops", square(6, gradient(2), Paint::None), true),
            ("mesh with points", Node::new(NodeId(7), NodeKind::Mesh(mesh)), true),
            ("mesh without points", Node::new(NodeId(8), NodeKind::Mesh(empty_mesh)), false),
            ("text run fill", text(red.clone()), true),
            ("text without paint", text(Paint::None), false),
            ("image colorize", image(Some(red.clone())), true),
            ("image without colorize", image(None), false),
            ("image with a pattern colorize", image(Some(pattern.clone())), false),
            ("symbol override fill", overridden(Some(red.clone())), true),
            ("symbol override without paint", overridden(None), false),
            ("color only in the opacity mask", masked, false),
            ("group, color first", holder(30, group, vec![square(31, red.clone(), Paint::None), blank(32), blank(33)]), true),
            ("group, color last", holder(34, group, vec![blank(35), blank(36), square(37, red.clone(), Paint::None)]), true),
            ("group without color", holder(38, group, vec![blank(39), blank(40)]), false),
            ("clip group", holder(41, clip, vec![blank(42), square(43, red.clone(), Paint::None)]), true),
            ("compound shape", holder(44, compound, vec![blank(45), square(46, gradient(3), Paint::None)]), true),
            ("blend", holder(47, blend, vec![blank(48), blank(49)]), false),
            (
                "nested groups, color deepest",
                holder(50, group, vec![blank(51), holder(52, group, vec![holder(53, group, vec![blank(54), square(55, red.clone(), Paint::None)])])]),
                true,
            ),
        ]
    }

    #[test]
    fn has_colors_matches_the_full_walk() {
        for (label, n, expected) in color_cases() {
            let all = full_walk_colors(&n);
            assert_eq!(node_has_colors(&n), full_walk_has_colors(&n), "{label}");
            assert_eq!(full_walk_has_colors(&n), !all.is_empty(), "{label}");
            assert_eq!(node_has_colors(&n), expected, "{label}");
            let mut listed = vec![];
            node_colors(&n, &mut |c, s| listed.push((*c, s.map(str::to_string))));
            assert_eq!(listed, all, "{label}: node_colors lists the same colors in the same order");
        }
    }

    #[test]
    fn has_colors_stops_at_the_first_color() {
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let mut stops = vectorcraft_color::Gradient::default();
        stops.stops.push(stops.stops[0].clone());
        let gradient = Paint::Gradient(Box::new(vectorcraft_color::GradientPaint::new(stops)));
        let mut later = vec![square(2, gradient, red.clone())];
        later.extend((3..100).map(|id| square(id, red.clone(), red.clone())));
        let n = holder(1, |children| NodeKind::Group { children, clip: false }, later);
        let (mut colors, mut nodes) = (0, 0);
        let flow = try_node_colors(&n, &mut |_, _| {
            colors += 1;
            ControlFlow::Break(())
        });
        assert!(flow.is_break());
        assert_eq!(colors, 1, "the first gradient stop ends the walk: no later stop, stroke or object is read");
        let flow = n.try_walk(&mut |m| {
            nodes += 1;
            if node_paints(m).next().is_some() { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
        });
        assert!(flow.is_break());
        assert_eq!(nodes, 2, "the group, then its first member: none of the 97 after it");
    }

    /// Times [`node_has_colors`] against the full walk it replaces on one group of 100,000 paths, alternating the two in
    /// one process: `cargo test --release -p vectorcraft-doc --lib -- --ignored --nocapture has_colors_timing`.
    #[test]
    #[ignore = "a timing, not a check"]
    fn has_colors_timing() {
        /// This thread's CPU time in nanoseconds on Linux; the elapsed time since `start` elsewhere.
        fn clock(start: std::time::Instant) -> u128 {
            let cpu = std::fs::read_to_string("/proc/thread-self/schedstat").ok();
            cpu.and_then(|s| s.split_whitespace().next()?.parse().ok()).unwrap_or_else(|| start.elapsed().as_nanos())
        }
        let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
        let count = 100_000u64;
        let group = |colored: &dyn Fn(u64) -> bool| {
            let children =
                (0..count).map(|i| if colored(i) { square(i + 1, red.clone(), Paint::None) } else { square(i + 1, Paint::None, Paint::None) });
            holder(0, |children| NodeKind::Group { children, clip: false }, children.collect())
        };
        let cases = [
            ("every path filled", group(&|_| true)),
            ("only the last path filled", group(&|i| i == count - 1)),
            ("no path filled", group(&|_| false)),
        ];
        let start = std::time::Instant::now();
        println!("clock: {}", if std::fs::metadata("/proc/thread-self/schedstat").is_ok() { "thread CPU time" } else { "wall clock" });
        // The time per call of `f` on `n`: batches of calls double until one takes at least 100 ms.
        let per_call = |f: fn(&Node) -> bool, n: &Node| {
            let mut calls = 1u32;
            loop {
                let t = clock(start);
                for _ in 0..calls {
                    std::hint::black_box(f(std::hint::black_box(n)));
                }
                let spent = clock(start) - t;
                if spent >= 100_000_000 || calls >= 1 << 30 {
                    return (spent as f64 / f64::from(calls), calls);
                }
                calls *= 2;
            }
        };
        for (label, n) in &cases {
            assert_eq!(full_walk_has_colors(n), node_has_colors(n), "{label}");
            let (mut old, mut new) = (vec![], vec![]);
            for _ in 0..7 {
                old.push(per_call(full_walk_has_colors, n));
                new.push(per_call(node_has_colors, n));
            }
            old.sort_by(|a, b| a.0.total_cmp(&b.0));
            new.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (o, nw) = (old[3], new[3]);
            println!(
                "{label}: full walk {:.1} ns per call ({} calls), node_has_colors {:.1} ns per call ({} calls), median of 7 runs",
                o.0, o.1, nw.0, nw.1
            );
        }
    }
}
