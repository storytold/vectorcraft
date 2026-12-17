use std::collections::HashMap;

use vectorcraft_doc::appearance::AppearanceItem;
use vectorcraft_doc::overprint::{DiscardWhite, image_overprints_whole};

use super::super::pathops::with_trim_param;
use super::super::rasterfx;
use super::analysis::{draws_image, reach};
use super::apply::{apply, plan};
use super::presets::{FlattenerPreset, saved_preset};
use super::report::target_roots;
use super::{
    BTreeSet, Color, Deserialize, Document, EngineError, Node, NodeId, NodeKind, Paint, Rect, Result, Serialize, Session, Value, bad, effects, json,
    str_param,
};

/// Object → Flatten Transparency settings: a preset's, adjusted by the command's params.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FlattenOptions {
    /// Raster/vector balance, 0–100: 0 rasterizes all flattened art; 100 keeps everything vector
    /// that can be; in between, groups that split into more regions than it allows are rasterized.
    pub balance: f64,
    /// Resolution (ppi) of rasterized art.
    pub line_art_ppi: f64,
    /// Resolution (ppi) of rasterized areas that only gradients and meshes reach.
    pub gradient_ppi: f64,
    /// Outline all type, also where it isn't transparent.
    pub text_to_outlines: bool,
    /// Outline all strokes, also where they aren't transparent.
    pub strokes_to_outlines: bool,
    /// Clip rasterized areas to their region outlines (else they are rectangles).
    pub clip_complex_regions: bool,
    /// Smooth the edges of rasterized areas.
    pub anti_alias: bool,
    /// Keep the art's own alpha: composite over nothing instead of over white.
    pub preserve_alpha: bool,
    /// Areas showing a single paint keep it (spot and process colours, swatches) with its
    /// overprint; off, the flattened objects lose their overprints.
    pub preserve_overprints: bool,
    /// Flattening for files without any transparency (PDF/X-1a, PDF/X-3): images with
    /// see-through pixels (these keys, [`see_through_images`]) count as transparency, and
    /// rasterized areas clipped to their regions are opaque (in a CMYK document, images of ink
    /// amounts). `None` for ordinary flattening. Not a preset option.
    #[serde(skip)]
    pub no_transparency: Option<BTreeSet<String>>,
    /// The file writes a colorized image in its colorize paint (EPS), so a colorize paint by
    /// itself doesn't count as transparency. Not a preset option.
    #[serde(skip)]
    pub keeps_colorize: bool,
    /// The colorized images among the objects being flattened that Preserve Overprints keeps
    /// ([`Self::keeps_overprinting_colorize`]), each id with its image key: their colorize paint
    /// doesn't count as transparency, and those left out of every flattened group become opaque.
    /// Art drawn from a placed document can carry the same ids, but its image keys are renamed,
    /// so the key tells the two apart. Filled in when the flattening is planned, which replaces
    /// any value set here. Not a preset option.
    #[serde(skip)]
    pub overprinting_colorize: HashMap<NodeId, String>,
    /// The output converts process colors to another CMYK profile or to RGB (PDF export's
    /// destination, or the printer profile of composite printing), so a process color can print on
    /// any process plate once it is written. Not a preset option.
    #[serde(skip)]
    pub converts_process: bool,
    /// The spot inks the output puts on the process plates (separations that convert them to
    /// process). Not a preset option.
    #[serde(skip)]
    pub converted_spots: BTreeSet<String>,
}

impl Default for FlattenOptions {
    fn default() -> Self {
        Self::builtin("medium")
    }
}

impl FlattenOptions {
    /// Preset ids, finest first.
    pub const PRESETS: [&'static str; 3] = ["high", "medium", "low"];

    /// Display name of a preset id.
    pub fn preset_label(id: &str) -> Option<&'static str> {
        Some(match id {
            "high" => "High Resolution",
            "medium" => "Medium Resolution",
            "low" => "Low Resolution",
            _ => return None,
        })
    }

    /// A preset by id or display name, any case.
    pub fn preset(name: &str) -> Option<Self> {
        let key = name.trim().to_ascii_lowercase();
        let id = Self::PRESETS.into_iter().find(|id| key == *id || Self::preset_label(id).is_some_and(|l| l.eq_ignore_ascii_case(&key)))?;
        Some(Self::builtin(id))
    }

    /// The built-in preset `id` (one of [`Self::PRESETS`]; anything else is low).
    fn builtin(id: &str) -> Self {
        let (balance, line_art_ppi, gradient_ppi, clip_complex_regions, anti_alias) = match id {
            "high" => (100.0, 1200.0, 300.0, true, false),
            "medium" => (75.0, 300.0, 300.0, false, true),
            _ => (75.0, 300.0, 150.0, false, true),
        };
        Self {
            balance,
            line_art_ppi,
            gradient_ppi,
            text_to_outlines: false,
            strokes_to_outlines: false,
            clip_complex_regions,
            anti_alias,
            preserve_alpha: false,
            preserve_overprints: true,
            no_transparency: None,
            keeps_colorize: false,
            overprinting_colorize: HashMap::new(),
            converts_process: false,
            converted_spots: BTreeSet::new(),
        }
    }

    /// The built-in presets, finest first.
    pub fn builtin_presets() -> Vec<FlattenerPreset> {
        Self::PRESETS
            .into_iter()
            .filter_map(|id| Some(FlattenerPreset { name: Self::preset_label(id)?.into(), options: Self::preset(id)? }))
            .collect()
    }

    /// A built-in preset (by id or display name) or one of `saved` (by name), any case.
    pub fn find_preset(name: &str, saved: &[FlattenerPreset]) -> Option<Self> {
        Self::preset(name).or_else(|| saved_preset(saved, name).map(|p| p.options.clone()))
    }

    /// The options `p` asks for, with the built-in presets only ([`Self::from_params_with`]).
    pub fn from_params(p: &Value) -> std::result::Result<Self, String> {
        Self::from_params_with(p, &[])
    }

    /// The options an export flattens with: preset `name` (built-in or one of `saved`; default
    /// medium) with the export's `flattener` `options` over it.
    pub fn for_export(name: Option<&str>, options: Option<&Value>, saved: &[FlattenerPreset]) -> std::result::Result<Self, String> {
        let mut q = json!({ "options": options.cloned().unwrap_or(Value::Null) });
        if let Some(name) = name {
            q["preset"] = json!(name);
        }
        Self::from_params_with(&q, saved)
    }

    /// The options `p` asks for: `preset` (built-in or one of `saved`; default medium) adjusted by
    /// the option keys given at the top level or in `options`.
    pub fn from_params_with(p: &Value, saved: &[FlattenerPreset]) -> std::result::Result<Self, String> {
        let base = match str_param(p, "preset") {
            Some(name) => Self::find_preset(name, saved)
                .ok_or_else(|| format!("unknown preset `{name}` (high, medium, low or a saved one: see flattener.presets.list)"))?,
            None => Self::default(),
        };
        let mut v = serde_json::to_value(&base).map_err(|e| e.to_string())?;
        for src in [Some(p), p.get("options")].into_iter().flatten().filter_map(Value::as_object) {
            for (k, val) in src {
                if let Some(slot) = v.get_mut(k) {
                    *slot = val.clone();
                }
            }
        }
        let o: Self = serde_json::from_value(v).map_err(|e| e.to_string())?;
        if !(0.0..=100.0).contains(&o.balance) {
            return Err("balance must be between 0 and 100".into());
        }
        if ![o.line_art_ppi, o.gradient_ppi].iter().all(|r| (1.0..=2400.0).contains(r)) {
            return Err("resolutions must be between 1 and 2400 ppi".into());
        }
        Ok(o)
    }

    /// Whether `n`, art of `d`, shows transparency these options flatten
    /// ([`Node::shows_transparency`], colorized images as [`Self::counts_colorize`] says, but for
    /// [`Self::overprinting_colorize`]).
    pub(crate) fn shows_transparency(&self, d: &Document, n: &Node) -> bool {
        n.shows_transparency_with(&|c| self.counts_colorize(d, c) && !self.is_overprinting_colorize(c))
    }

    /// Whether `n` is one of [`Self::overprinting_colorize`]: the same id showing the same image
    /// key.
    pub(crate) fn is_overprinting_colorize(&self, n: &Node) -> bool {
        matches!(&n.kind, NodeKind::Image(im) if self.overprinting_colorize.get(&n.id) == Some(&im.key))
    }

    /// Whether Preserve Overprints keeps colorized image `n`, art of `d`, in its ink where nothing
    /// else makes it part of the transparency: its colorize paint counts as transparency
    /// ([`Self::counts_colorize`]), it is a solid color drawn overprinting as a whole under
    /// `white`, the document's Discard White Overprint ([`image_overprints_whole`]), on grayscale
    /// or 1-bit pixels that take it, and the image is not opaque ([`Node::colorize_opaque`]) yet.
    /// Made opaque, its white pixels put down no ink and, overprinting, leave the inks below on
    /// every plate but its own. With Preserve Alpha the image stays transparency. `pixels` keeps
    /// the pixel check of each image key, for images without pixels of their own.
    pub(crate) fn keeps_overprinting_colorize(&self, d: &Document, n: &Node, white: &DiscardWhite, pixels: &mut HashMap<String, bool>) -> bool {
        let NodeKind::Image(im) = &n.kind else { return false };
        if !self.preserve_overprints
            || self.preserve_alpha
            || !image_overprints_whole(n, white, &d.images)
            || n.colorize_opaque()
            || !matches!(n.extras().colorize.as_deref(), Some(Paint::Solid { .. }))
            || !self.counts_colorize(d, n)
        {
            return false;
        }
        // Pixels with alpha stay see-through when the image is made opaque, so they are flattened.
        let shown = d.shown_image(n, im);
        let check = || d.image_blob(&shown).is_some_and(|b| b.takes_colorize() && b.gray_source().is_some() && !b.has_transparency());
        if shown.pixels.is_some() || shown.link.is_some() {
            return check();
        }
        *pixels.entry(shown.key.clone()).or_insert_with(check)
    }

    /// The visible images under object `root` of `d` (itself included) that
    /// [`Self::keeps_overprinting_colorize`] accepts under `white`, added to `out` with their image
    /// keys. Hidden objects and everything inside them are left out, and so are images inside a
    /// knockout group or a clip group or clipping layer, the groups and layers around `root`
    /// included: those stay transparency, which knocks out and clips as the groups do. `pixels`:
    /// as [`Self::keeps_overprinting_colorize`] says.
    pub(crate) fn overprinting_colorize_of(
        &self,
        d: &Document,
        root: NodeId,
        white: &DiscardWhite,
        pixels: &mut HashMap<String, bool>,
        out: &mut HashMap<NodeId, String>,
    ) {
        let Some(n) = d.node(root) else { return };
        let ancestry = d.ancestry(root).unwrap_or_default();
        let (mut knockout, mut inside) = (false, false);
        for a in ancestry.iter().take(ancestry.len().saturating_sub(1)).filter_map(|id| d.node(*id)) {
            knockout = a.knocks_out(knockout);
            inside |= knockout || a.clips();
        }
        self.overprinting_colorize_under(d, n, white, (knockout, inside), pixels, out);
    }

    /// [`Self::overprinting_colorize_of`] for `n`, inside a group whose children knock each other
    /// out when `knockout`, and inside a knockout group, clip group or clipping layer when
    /// `inside`.
    fn overprinting_colorize_under(
        &self,
        d: &Document,
        n: &Node,
        white: &DiscardWhite,
        (knockout, inside): (bool, bool),
        pixels: &mut HashMap<String, bool>,
        out: &mut HashMap<NodeId, String>,
    ) {
        if !n.visible {
            return;
        }
        if let NodeKind::Image(im) = &n.kind
            && !inside
            && self.keeps_overprinting_colorize(d, n, white, pixels)
        {
            out.insert(n.id, im.key.clone());
        }
        let knockout = n.knocks_out(knockout);
        let inside = inside || knockout || n.clips();
        for c in n.children().into_iter().flatten() {
            self.overprinting_colorize_under(d, c, white, (knockout, inside), pixels, out);
        }
    }

    /// Whether colorized image `n`, art of `d`, counts as transparency by itself. With
    /// [`Self::keeps_colorize`], an image colorized with a solid paint whose pixels are grayscale
    /// or 1-bit doesn't: the EPS writer draws it in that paint. An image whose pixels don't take
    /// the paint ([`vectorcraft_doc::ImageBlob::takes_colorize`]) never counts: it draws uncolorized.
    pub(crate) fn counts_colorize(&self, d: &Document, n: &Node) -> bool {
        let NodeKind::Image(im) = &n.kind else { return true };
        let shown = d.shown_image(n, im);
        let blob = d.image_blob(&shown);
        if blob.is_some_and(|b| !b.takes_colorize()) {
            return false;
        }
        let solid = matches!(n.extras().colorize.as_deref(), Some(Paint::Solid { .. }));
        !self.keeps_colorize || !solid || blob.is_some_and(|b| b.gray_source().is_none())
    }

    /// `n` shows an image whose see-through pixels count as transparency.
    pub(super) fn draws_see_through_image(&self, n: &Node) -> bool {
        self.no_transparency.as_ref().is_some_and(|keys| draws_image(n, keys))
    }

    /// Whether a group that splits into `regions` atomic regions is rasterized whole.
    pub(crate) fn rasterize_all(&self, regions: usize) -> bool {
        self.balance <= 0.0 || (self.balance < 100.0 && regions as f64 > 10f64.powf(self.balance / 20.0))
    }

    /// The most atomic regions a group can split into without being rasterized whole, when a group
    /// with more needs none of its regions: `None` at a balance of 0 or 100, and with Clip Complex
    /// Regions (a group rasterized whole is clipped to all of its regions).
    pub(crate) fn region_limit(&self) -> Option<usize> {
        (!self.clip_complex_regions && self.balance > 0.0 && self.balance < 100.0).then(|| 10f64.powf(self.balance / 20.0).floor() as usize)
    }
}

pub(super) fn flatten(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "object.flattenTransparency";
    let o = s.flatten_options(p).map_err(|m| bad(C, m))?;
    let roots = target_roots(s, p)?;
    if roots.is_empty() {
        return Err(EngineError::Other("Flatten Transparency: select objects to flatten".into()));
    }
    let revision = s.doc()?.revision;
    let mut out = with_trim_param(s, p, C, |s| flatten_roots(s, roots, o))?;
    // Planning can encounter a fallback even when there is no edit to apply.
    if s.doc()?.revision == revision
        && let Some(fields) = out.as_object_mut()
    {
        fields.remove("warning");
        fields.remove("warningDetails");
    }
    Ok(out)
}

/// Plan and apply the flattening using the current trimming setting.
fn flatten_roots(s: &mut Session, roots: Vec<NodeId>, o: FlattenOptions) -> Result<Value> {
    let src = s.doc()?.doc.clone();
    let failed = vectorcraft_render::decode_failures();
    let band_fallbacks = vectorcraft_render::rasterize_band_fallbacks();
    let plan = plan(&src, &roots, &o, true, None)?;
    let warnings: Vec<_> = [rasterfx::undecoded_warning(failed), rasterfx::rasterize_band_warning(band_fallbacks)].into_iter().flatten().collect();
    let options = serde_json::to_value(&o).unwrap_or_default();
    if plan.flat.is_empty() && !plan.work.iter().any(|k| k.changes) {
        return Ok(json!({ "ids": roots.iter().map(|i| i.0).collect::<Vec<_>>(), "rasterized": 0, "vector": 0, "options": options }));
    }
    let (ids, vector, rasterized) = s.edit("Flatten Transparency", |d, sel| {
        let threaded = crate::cmd::threads::frames(d);
        let out = apply(d, sel, plan, &o)?;
        // Frames of threaded text that were outlined or flattened leave their threads with the
        // text they show.
        crate::cmd::threads::leave_threads(d, &threaded);
        Ok(out)
    })?;
    let mut out = json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "rasterized": rasterized, "vector": vector, "options": options });
    if !warnings.is_empty() {
        out["warning"] = json!(warnings.join("; "));
        out["warningDetails"] = json!(warnings);
    }
    Ok(out)
}

/// The plates of [`plates`]: C, M, Y and K bits and a spot ink name; `None` for any plate.
type Plates = Option<(u8, Option<String>)>;

/// One object of [`Painters`]: its id, where it can paint and the plates of each of its paints.
type Painter = (NodeId, Rect, Vec<Plates>);

/// The visible art of `d` outside template layers that puts down ink, each object with where it
/// can paint and the plates of each of its paints (`spots`: the document's spot ink names;
/// `converts`: process colors are converted on output, so each can print on every process plate;
/// `converted_spots`: the spot inks that print on every process plate as well as their own).
/// Groups and layers are listed for their own fills and strokes only, and their members one by
/// one. Members of a clip group or clipping layer count only inside its clipping path's bounds.
pub(super) struct Painters<'a> {
    /// The objects as [`Self::add`] finds them.
    art: Vec<Painter>,
    /// The objects by the width of where each can paint, from [`Self::art`]: each tier holds the
    /// boxes between half its widest box's width and that width (the first tier, those up to 1 pt
    /// wide), with the widest width and the boxes sorted by their left edges.
    tiers: Vec<(f64, Vec<Painter>)>,
    spots: BTreeSet<String>,
    converts: bool,
    converted_spots: &'a BTreeSet<String>,
    symbols: vectorcraft_doc::SymbolBoxes<'a>,
}

impl<'a> Painters<'a> {
    /// The painters of `d`; with `converts`, each process color prints on every process plate,
    /// and so does each spot ink of `converted_spots`. Objects that `transparent` accepts, and
    /// groups and layers with transparency of their own, count as printing on every plate: an
    /// image made opaque would change what they composite with.
    pub(super) fn of(d: &'a Document, converts: bool, converted_spots: &'a BTreeSet<String>, transparent: &dyn Fn(&Node) -> bool) -> Self {
        let spots = d.spot_ink_names();
        let mut out = Painters { art: vec![], tiers: vec![], spots, converts, converted_spots, symbols: d.symbol_boxes().with_brush_art() };
        for layer in &d.layers {
            out.add(layer, transparent, None);
        }
        // Tier k holds the boxes more than 2^(k-1) and at most 2^k points wide.
        let mut tiers: std::collections::BTreeMap<i32, Vec<Painter>> = Default::default();
        for p in std::mem::take(&mut out.art) {
            let w = p.1.x1 - p.1.x0;
            let k = if w > 1.0 { w.log2().ceil().min(1024.0) as i32 } else { 0 };
            tiers.entry(k).or_default().push(p);
        }
        out.tiers = tiers
            .into_values()
            .map(|mut art| {
                art.sort_by(|a, b| a.1.x0.total_cmp(&b.1.x0));
                (art.iter().map(|(_, r, _)| r.x1 - r.x0).fold(0.0, f64::max), art)
            })
            .collect();
        out
    }

    /// Where `n` can paint ([`reach`]), grown by as far as the art of its brushed strokes can
    /// paint past them (`16 × max(width, 1) + 8`, as the renderer culls a brushed path), and for
    /// art drawn from elsewhere (symbol instances and the like) or with effects, where the renderer
    /// draws it, geometry effects included.
    fn reach(&self, n: &Node, drawn_elsewhere: bool) -> Option<Rect> {
        let brush_pad = n
            .appearance
            .items
            .iter()
            .filter(|i| i.visible())
            .filter_map(|i| match i {
                AppearanceItem::Stroke(s) if s.brush.is_some() => Some(16.0 * s.width.max(1.0) + 8.0),
                _ => None,
            })
            .fold(0.0_f64, f64::max);
        let own = reach(n).map(|r| r.inflate(brush_pad, brush_pad));
        let effects = !n.appearance.effects.is_empty() || n.appearance.items.iter().any(|i| !i.effects().is_empty());
        if !drawn_elsewhere && !effects {
            return own;
        }
        let drawn = vectorcraft_render::effect_bounds(&self.symbols, n).map(|b| b.inflate(1.0, 1.0));
        match (own, drawn) {
            (Some(a), Some(b)) => Some(a.union(b)),
            (a, b) => a.or(b),
        }
    }

    /// Adds `n` and its members, inside `clip` (the bounds of the clipping paths around it) when
    /// given.
    fn add(&mut self, n: &Node, transparent: &dyn Fn(&Node) -> bool, clip: Option<Rect>) {
        if !n.visible || matches!(n.kind, NodeKind::Layer { template: true, .. }) {
            return;
        }
        let container = matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. });
        let see_through = if container { n.shows_own_transparency() } else { transparent(n) };
        let items = n.appearance.items.iter().filter(|i| i.visible());
        // A brush can paint inks of its own art, so its plates are not known.
        let known =
            |i: &AppearanceItem| i.effects().is_empty() && !matches!(i, AppearanceItem::Stroke(s) if s.brush.is_some() || s.plate_source.is_some());
        let mut paints: Vec<Plates> = items.map(|i| if known(i) { self.plates(i.paint()) } else { None }).collect();
        if !n.appearance.effects.is_empty() {
            paints.push(None);
        }
        let mut drawn_elsewhere = false;
        match &n.kind {
            NodeKind::Layer { .. } | NodeKind::Group { .. } => {
                // The members after a clipping path paint only inside its bounds, unless the
                // group's or layer's own effects draw them elsewhere. The clipping path itself is
                // added with the clip around the group.
                let own_effects = !n.appearance.effects.is_empty() || n.appearance.items.iter().any(|i| !i.effects().is_empty());
                let clips = n.clips() && !own_effects;
                let inner = match n.children().and_then(|c| c.first()).filter(|_| clips) {
                    Some(path) => {
                        let bounds = effects::clip_outline(path).map(|(p, _)| craft_geom::kurbo::Shape::bounding_box(&p).inflate(1.0, 1.0));
                        // A clipping path without an outline shows nothing.
                        Some(match (bounds, clip) {
                            (Some(b), Some(c)) => b.intersect(c),
                            (Some(b), None) => b,
                            (None, _) => Rect::ZERO,
                        })
                    }
                    None => clip,
                };
                for (i, c) in n.children().into_iter().flatten().enumerate() {
                    self.add(c, transparent, if clips && i == 0 { clip } else { inner });
                }
            }
            NodeKind::Path { .. } | NodeKind::Compound { .. } => {}
            // An image whose shown pixels don't take its color (a preview of a linked file) draws
            // those pixels as they are.
            NodeKind::Image(im) if n.extras().colorize.is_some() && self.takes_colorize(n, im) => {
                paints.push(n.extras().colorize.as_deref().and_then(|p| self.plates(p)))
            }
            NodeKind::Image(_) => paints.push(None),
            _ => {
                paints.push(None);
                drawn_elsewhere = true;
            }
        }
        if see_through {
            paints.push(None);
        }
        if paints.iter().all(|p| p == &Some((0, None))) {
            return;
        }
        let reach = match (self.reach(n, drawn_elsewhere), clip) {
            (Some(r), Some(c)) => Some(r.intersect(c)).filter(|r| r.area() > 0.0),
            (r, _) => r,
        };
        if let Some(r) = reach {
            self.art.push((n.id, r, paints));
        }
    }

    /// Whether the pixels image `n` shows take its colorize paint.
    fn takes_colorize(&self, n: &Node, im: &vectorcraft_doc::ImageObject) -> bool {
        let d = self.symbols.document();
        d.image_blob(&d.shown_image(n, im)).is_some_and(|b| b.takes_colorize())
    }

    /// [`plates`] of `p`, with a process color on every process plate when [`Self::converts`], and
    /// a spot ink of [`Self::converted_spots`] on them too.
    fn plates(&self, p: &Paint) -> Plates {
        let out = plates(p, &self.spots);
        match out {
            Some((bits, None)) if self.converts && bits != 0 => Some((0b1111, None)),
            Some((_, Some(name))) if self.converted_spots.contains(&name) => Some((0b1111, Some(name))),
            _ => out,
        }
    }

    /// Whether other art that reaches colorized image `n` can put ink on a plate the image's color
    /// prints on. Made opaque, the image's white pixels would print 0% on those plates and hide
    /// that ink. Art whose plates are not known (gradients, patterns, brushes, type, effects, other
    /// images, symbols and blends) counts as reaching every plate.
    pub(super) fn share_plates_with(&self, n: &Node) -> bool {
        let (Some(own), Some(at)) = (n.extras().colorize.as_deref().map(|p| self.plates(p)), self.reach(n, false)) else { return true };
        self.near(at).any(|(id, r, paints)| {
            *id != n.id && at.x0 <= r.x1 && r.y0 <= at.y1 && at.y0 <= r.y1 && paints.iter().any(|p| plates_meet(own.as_ref(), p.as_ref()))
        })
    }

    /// The objects whose boxes start at or left of `at`'s right edge and within their tier's
    /// widest width left of its left edge: the only ones that can reach `at`.
    fn near(&self, at: Rect) -> impl Iterator<Item = &Painter> {
        self.tiers.iter().flat_map(move |(widest, art)| {
            let first = art.partition_point(|(_, r, _)| r.x0 < at.x0 - widest);
            let last = art.partition_point(|(_, r, _)| r.x0 <= at.x1).max(first);
            &art[first..last]
        })
    }
}

/// The plates paint `p` puts ink on, as C, M, Y and K bits and the spot ink of `spots` it is
/// linked to; `None` when that is not known (any plate).
fn plates(p: &Paint, spots: &BTreeSet<String>) -> Plates {
    let Paint::Solid { color, swatch, tint } = p else { return p.is_none().then_some((0, None)) };
    if p.is_registration() {
        return None;
    }
    if let Some(name) = swatch.as_ref().filter(|s| spots.contains(*s)) {
        // A tint of 0 (or not a number) puts down no ink.
        if tint.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
            return Some((0, None));
        }
        // A spot ink named like a process plate prints on that plate.
        let process = vectorcraft_color::cms::PROCESS_PLATES.iter().position(|p| p == name).map_or(0, |i| 1u8 << i);
        return Some((process, Some(name.clone())));
    }
    if vectorcraft_doc::overprint::is_white(p) {
        return Some((0, None));
    }
    match color {
        Color::Cmyk { c, m, y, k } => Some((u8::from(*c > 0.0) | u8::from(*m > 0.0) << 1 | u8::from(*y > 0.0) << 2 | u8::from(*k > 0.0) << 3, None)),
        Color::Gray { k } => Some((u8::from(*k > 0.0) << 3, None)),
        _ => Some((0b1111, None)),
    }
}

/// Whether plates `a` and `b` ([`plates`]) share one.
fn plates_meet(a: Option<&(u8, Option<String>)>, b: Option<&(u8, Option<String>)>) -> bool {
    match (a, b) {
        (Some((pa, sa)), Some((pb, sb))) => pa & pb != 0 || sa.is_some() && sa == sb,
        (Some((0, None)), None) | (None, Some((0, None))) => false,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::shapes;
    use vectorcraft_doc::Appearance;

    use super::*;

    fn filled(d: &mut Document, r: Rect, color: Color) {
        let n = Node::path(d.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(color), Paint::None, 0.0));
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, n).unwrap();
    }

    #[test]
    fn a_wide_box_does_not_widen_the_lookup_of_narrow_ones() {
        let mut d = Document::new(200.0, 200.0);
        filled(&mut d, Rect::new(-10_000.0, 0.0, 10_000.0, 5.0), Color::BLACK);
        for i in 0..1000 {
            let x = 10.0 * f64::from(i);
            filled(&mut d, Rect::new(x, 0.0, x + 5.0, 5.0), Color::cmyk(1.0, 0.0, 0.0, 0.0));
        }
        let none = BTreeSet::new();
        let painters = Painters::of(&d, false, &none, &|_| false);
        let near = painters.near(Rect::new(5_000.0, 0.0, 5_005.0, 5.0)).count();
        // The wide box and the few narrow boxes around the query.
        assert!(near <= 4, "{near} candidates");
        let found: Vec<NodeId> = painters.near(Rect::new(-9_000.0, 0.0, -8_990.0, 5.0)).map(|p| p.0).collect();
        assert_eq!(found.len(), 1, "the wide box reaches far left");
    }

    #[test]
    fn a_spot_ink_named_like_a_process_plate_prints_on_that_plate() {
        let spots: BTreeSet<String> = ["Cyan".to_string(), "Gold".to_string()].into();
        let spot = |name: &str, tint: f32| Paint::Solid { color: Color::cmyk(1.0, 0.3, 0.0, 0.1), swatch: Some(name.into()), tint };
        let cyan = plates(&spot("Cyan", 0.5), &spots);
        assert_eq!(cyan, Some((0b0001, Some("Cyan".to_string()))));
        assert!(plates_meet(cyan.as_ref(), plates(&Paint::solid(Color::cmyk(1.0, 0.0, 0.0, 0.0)), &spots).as_ref()), "meets process cyan");
        assert_eq!(plates(&spot("Gold", 0.5), &spots), Some((0, Some("Gold".to_string()))));
        assert_eq!(plates(&spot("Cyan", 0.0), &spots), Some((0, None)), "no ink at 0%");
        assert_eq!(plates(&spot("Cyan", f32::NAN), &spots), Some((0, None)), "no ink at a tint that is not a number");
    }
}
