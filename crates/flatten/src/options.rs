use std::collections::{HashMap, HashSet};

use vectorcraft_doc::appearance::AppearanceItem;
use vectorcraft_doc::overprint::{DiscardWhite, image_overprints_whole};
use vectorcraft_doc::pattern::uses_pattern;
use vectorcraft_engine_base::params::is_reading_saved_step;

use super::analysis::{draws_image, reach};
use super::apply::hidden_keys_draw;
use super::clear_art::draws_nothing;
use super::presets::{FlattenerPreset, saved_preset};
use super::spots::SpotPlates;
use super::{
    BTreeSet, Color, ColorMode, Deserialize, Document, ImageBlob, ImageObject, Node, NodeId, NodeKind, Paint, Rect, Result, Serialize, Value,
    effects, json,
};

/// The images whose see-through pixels a file without transparency writes over white
/// ([`FlattenOptions::over_white`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OverWhite {
    /// The file leaves fully clear pixels out with a mask (PostScript Level 3), so only
    /// partly transparent ones are written over white.
    masks_clear: bool,
    /// The keys of the images with pixels written over white.
    keys: BTreeSet<String>,
    /// Those of `keys` with grayscale or 1-bit pixels, which a solid colorize paint draws in its ink.
    gray: BTreeSet<String>,
    /// The keys of the images looked at.
    checked: BTreeSet<String>,
}

impl OverWhite {
    /// The images of `doc` for a file that masks fully clear pixels out when `masks_clear`. An
    /// error when the operation is canceled.
    pub fn of(doc: &Document, masks_clear: bool) -> Result<Self> {
        let mut found = Self { masks_clear, ..Self::default() };
        for (key, blob) in &doc.images {
            vectorcraft_doc::cancel::check()?;
            found.look_at(key, blob);
        }
        Ok(found)
    }

    /// Looks at the images of `doc` not looked at yet. Images don't change under their keys.
    pub fn extend(&mut self, doc: &Document) {
        for (key, blob) in &doc.images {
            if !self.checked.contains(key) {
                self.look_at(key, blob);
            }
        }
    }

    /// Whether the image of `key` was looked at.
    pub(super) fn looked_at(&self, key: &str) -> bool {
        self.checked.contains(key)
    }

    /// The same file, with no image looked at yet.
    pub(super) fn unlooked(&self) -> Self {
        Self { masks_clear: self.masks_clear, ..Self::default() }
    }

    /// Looks at the image `blob` of `key`.
    pub(super) fn look_at(&mut self, key: &str, blob: &ImageBlob) {
        self.checked.insert(key.to_owned());
        let whitened = if self.masks_clear { ImageBlob::has_partial_transparency } else { ImageBlob::has_transparency };
        if blob.mime != "image/jpeg" && whitened(blob) {
            self.keys.insert(key.to_owned());
            if blob.gray_source().is_some() {
                self.gray.insert(key.to_owned());
            }
        }
    }

    /// `n` shows one of these images, itself or inside. A grayscale image colorized with a solid
    /// paint isn't counted: the file writes it in its ink.
    fn drawn_by(&self, n: &Node) -> bool {
        if self.keys.is_empty() || !n.visible {
            return false;
        }
        let NodeKind::Image(im) = &n.kind else {
            return n.children().is_some_and(|children| children.iter().any(|c| self.drawn_by(c)));
        };
        // A color mask that applies replaces the pixels.
        let masked = Document::color_mask_of(n).filter(|m| m.made_for(im) && self.checked.contains(&m.key));
        let shown = masked.map_or(&im.key, |m| &m.key);
        let inked = self.gray.contains(shown) && matches!(n.extras().colorize.as_deref(), Some(Paint::Solid { .. }));
        self.keys.contains(shown) && !inked
    }
}

/// Object → Flatten Transparency settings: a preset's, adjusted by the command's params.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FlattenOptions {
    /// Raster/vector balance, 0–100: 0 rasterizes all flattened art; 100 keeps everything vector
    /// that can be. In between, transparent objects whose bounds meet are rasterized with the art under
    /// them when they split it into more regions than it allows. Opaque objects that no transparent
    /// object touches can stay whole.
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
    /// Flattening for a file whose images can't fade (EPS and PostScript): the see-through pixels that the file
    /// writes over white count as transparency where other art is under them. Not a preset option.
    #[serde(skip)]
    pub over_white: Option<OverWhite>,
    /// Rasterized areas of a CMYK document hold its ink amounts, opaque and clipped to the pixels
    /// their art covers, unless [`Self::preserve_alpha`] is on: for print and EPS, which put them on
    /// the plates. Not a preset option.
    #[serde(skip)]
    pub ink_images: bool,
    /// The file holds no spot plates in its images (PostScript Level 2, or a PDF whose colors are
    /// RGB), so rasterized areas are in process inks alone. Not a preset option.
    #[serde(skip)]
    pub process_images: bool,
    /// The file holds an opaque image as it is, with an image of the see-through art over a part of
    /// it, where both have the same colors (PDF export). Not a preset option.
    #[serde(skip)]
    pub keeps_images: bool,
    /// The file's RGB images are in the inks that a rasterized area of a CMYK document has. Only used
    /// with [`Self::keeps_images`]. Not a preset option.
    #[serde(skip)]
    pub separates_images: bool,
    /// The file converts the CMYK images that carry the document's CMYK profile and keeps the ink
    /// amounts of the ones without a profile, such as a rasterized area. Only used with
    /// [`Self::keeps_images`]. Not a preset option.
    #[serde(skip)]
    pub converts_profiled_images: bool,
    /// The file writes images with more than the second number of pixels per inch at the first. Only
    /// used with [`Self::keeps_images`]. Not a preset option.
    #[serde(skip)]
    pub downsamples_images: Option<(f64, f64)>,
    /// The file's colors are RGB, which don't mix with a spot ink on its plates (a PDF whose colors
    /// are converted to RGB), so areas that mix a spot ink with process inks are in process inks
    /// alone. Not a preset option.
    #[serde(skip)]
    pub process_mixes: bool,
    /// Flattening for a file that is printed or exported with [`Self::preserve_overprints`]: in a CMYK
    /// document, art that overprints leaves the ink of the art it flattens with where it has none of
    /// that ink, as [`vectorcraft_doc::overprint`] shows it. Off for Object › Flatten Transparency,
    /// which keeps the look of the canvas. Not a preset option.
    #[serde(skip)]
    pub prints_overprints: bool,
    /// The output discards the overprints that [`Self::preserve_overprints`] would keep, which is
    /// off then: art in spot inks stays in them all the same. Not a preset option.
    #[serde(skip)]
    pub discards_overprints: bool,
    /// The output puts every spot ink on the process plates (Convert All Spot Colors to Process).
    /// Not a preset option.
    #[serde(skip)]
    pub converts_spots: bool,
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
    /// In output that prints a plate for each spot ink of the document but [`Self::converted_spots`]
    /// (separations), so that art in Registration prints on every one of them: the inks that the
    /// job's settings give no plate. Not a preset option.
    #[serde(skip)]
    pub unprinted_plates: Option<BTreeSet<String>>,
    /// The spot plates of such output, which the flattener finds in the document and the files placed
    /// in it.
    #[serde(skip)]
    pub spot_plates: SpotPlates,
    /// The clip groups that hold the art of clipping layers for this flattening. What flattens with
    /// one stays in its layer, as with a clipping layer. Not a preset option.
    #[serde(skip)]
    pub clip_layer_groups: Vec<NodeId>,
    /// The clipping layers whose clipping paths are targets of this flattening.
    #[serde(skip)]
    pub target_clip_layers: Vec<NodeId>,
    /// The flat art of a layer goes in the layer, as Object › Flatten Transparency puts it, so a
    /// layer that paints nothing counts as the objects in it, and one that flattens with
    /// transparency of its own stays out of a layer that prints, shows or is a template where it
    /// differs. Off for exports. Not a preset option.
    #[serde(skip)]
    pub in_layers: bool,
    /// The flat art replaces the objects in the document, so the flattening fails when a geometry
    /// effect of one of them could not be applied in full. Off for exports and the Flattener Preview,
    /// which show the art as the canvas draws it. Not a preset option.
    #[serde(skip)]
    pub whole_effects: bool,
    /// The document is a plate of PostScript separations, in which every color is the gray of one
    /// ink's coverage, or the CMYK page that the plates of the process inks are made from. Overprinting
    /// gradients and images that flatten leave the ink under them where they have none, and flat colors
    /// stay grays or CMYK amounts. Not a preset option.
    #[serde(skip)]
    pub plate: bool,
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
            over_white: None,
            ink_images: false,
            process_images: false,
            keeps_images: false,
            separates_images: false,
            converts_profiled_images: false,
            downsamples_images: None,
            process_mixes: false,
            prints_overprints: false,
            discards_overprints: false,
            converts_spots: false,
            keeps_colorize: false,
            overprinting_colorize: HashMap::new(),
            converts_process: false,
            converted_spots: BTreeSet::new(),
            unprinted_plates: None,
            spot_plates: SpotPlates::default(),
            clip_layer_groups: vec![],
            target_clip_layers: vec![],
            in_layers: false,
            whole_effects: false,
            plate: false,
        }
    }

    /// Discard White Overprint for the overprints that art of `d` flattens with
    /// ([`Self::prints_overprints`]); `None` where they are not composited.
    pub(super) fn composited_overprints(&self, d: &Document) -> Option<DiscardWhite> {
        (self.prints_overprints && self.preserve_overprints && !self.plate && !self.process_mixes && d.color_mode == vectorcraft_doc::ColorMode::Cmyk)
            .then(|| DiscardWhite::printing(d, |ink| !self.converted_spots.contains(ink)))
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
    /// the option keys given at the top level or in `options`. A `preset` that is not a string and
    /// `options` that are neither an object nor null are errors, except in a saved step, where they read
    /// as left out.
    pub fn from_params_with(p: &Value, saved: &[FlattenerPreset]) -> std::result::Result<Self, String> {
        let base = match p.get("preset") {
            Some(Value::String(name)) => Self::find_preset(name, saved)
                .ok_or_else(|| format!("unknown preset `{name}` (high, medium, low or a saved one: see flattener.presets.list)"))?,
            Some(_) if !is_reading_saved_step() => return Err("`preset` must be a string".into()),
            _ => Self::default(),
        };
        let options = match p.get("options") {
            Some(Value::Object(options)) => Some(options),
            Some(v) if !v.is_null() && !is_reading_saved_step() => return Err("`options` must be an object".into()),
            _ => None,
        };
        let mut v = serde_json::to_value(&base).map_err(|e| e.to_string())?;
        for src in [p.as_object(), options].into_iter().flatten() {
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
    /// [`Self::overprinting_colorize`]), or a blend in it can draw some from its hidden keys
    /// ([`hidden_keys_draw`]).
    pub fn shows_transparency(&self, d: &Document, n: &Node) -> bool {
        let colorize = |c: &Node| self.counts_colorize(d, c) && !self.is_overprinting_colorize(c);
        n.shows_transparency_with(&colorize) || hidden_keys_draw(n, &|key| key.shows_transparency_with(&colorize))
    }

    /// Whether `n` is one of [`Self::overprinting_colorize`]: the same id showing the same image
    /// key.
    pub fn is_overprinting_colorize(&self, n: &Node) -> bool {
        matches!(&n.kind, NodeKind::Image(im) if self.overprinting_colorize.get(&n.id) == Some(&im.key))
    }

    /// Whether Preserve Overprints keeps colorized image `n`, art of `d`, in its ink where nothing
    /// else makes it part of the transparency: its colorize paint counts as transparency
    /// ([`Self::counts_colorize`]), it is a solid color drawn overprinting as a whole under
    /// `white`, the document's Discard White Overprint ([`image_overprints_whole`]), on grayscale
    /// or 1-bit pixels that take it, and the image is not opaque ([`Node::colorize_opaque`]) yet.
    /// Made opaque, its white pixels put down no ink and, overprinting, leave the inks below on
    /// every plate but its own. With Preserve Alpha the image stays transparency. Pixels that
    /// can't be decoded, and an image too large for the PDF writer to write in its color
    /// ([`written_fits`]), are flattened. `pixels` keeps the pixel check of each image key, for
    /// images without pixels of their own.
    pub fn keeps_overprinting_colorize(
        &self,
        d: &Document,
        n: &Node,
        white: &DiscardWhite,
        pixels: &mut HashMap<String, Option<(u32, u32)>>,
    ) -> bool {
        let NodeKind::Image(im) = &n.kind else { return false };
        let Some(color @ Paint::Solid { .. }) = n.extras().colorize.as_deref() else { return false };
        if !self.preserve_overprints
            || self.preserve_alpha
            || !image_overprints_whole(n, white, &d.images)
            || n.colorize_opaque()
            || !self.counts_colorize(d, n)
        {
            return false;
        }
        // Pixels with alpha stay see-through when the image is made opaque, so they are flattened.
        let shown = d.shown_image(n, im);
        let check = || d.image_blob(&shown).filter(|b| b.takes_colorize() && b.gray_source().is_some()).and_then(opaque_size);
        let size = if shown.pixels.is_some() || shown.link.is_some() { check() } else { *pixels.entry(shown.key.clone()).or_insert_with(check) };
        size.is_some_and(|(w, h)| written_fits(written_samples(d, color), w, h))
    }

    /// The visible images under object `root` of `d` (itself included) that
    /// [`Self::keeps_overprinting_colorize`] accepts under `white`, added to `out` with their image
    /// keys. Hidden objects, those at 0% opacity and everything inside them are left out, and so are images inside a
    /// knockout group, a blend object whose steps knock each other out, a clip group or a clipping
    /// layer, the groups and layers around `root` included: those stay transparency, which knocks
    /// out and clips as the groups do. `pixels`: as [`Self::keeps_overprinting_colorize`] says.
    pub fn overprinting_colorize_of(
        &self,
        d: &Document,
        root: NodeId,
        white: &DiscardWhite,
        pixels: &mut HashMap<String, Option<(u32, u32)>>,
        out: &mut HashMap<NodeId, String>,
    ) {
        let Some(n) = d.node(root) else { return };
        let ancestry = d.ancestry(root).unwrap_or_default();
        let (mut knockout, mut inside) = (false, false);
        for a in ancestry.iter().take(ancestry.len().saturating_sub(1)).filter_map(|id| d.node(*id)) {
            if a.opacity <= 0.0 {
                return;
            }
            knockout = members_knock_out(a, knockout);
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
        pixels: &mut HashMap<String, Option<(u32, u32)>>,
        out: &mut HashMap<NodeId, String>,
    ) {
        if !n.visible || n.opacity <= 0.0 {
            return;
        }
        if let NodeKind::Image(im) = &n.kind
            && !inside
            && self.keeps_overprinting_colorize(d, n, white, pixels)
        {
            out.insert(n.id, im.key.clone());
        }
        let knockout = members_knock_out(n, knockout);
        let inside = inside || knockout || n.clips();
        for c in n.children().into_iter().flatten() {
            self.overprinting_colorize_under(d, c, white, (knockout, inside), pixels, out);
        }
    }

    /// Whether colorized image `n`, art of `d`, counts as transparency by itself. With
    /// [`Self::keeps_colorize`], an image colorized with a solid paint whose pixels are grayscale
    /// or 1-bit doesn't: the EPS writer draws it in that paint. An image whose pixels don't take
    /// the paint ([`vectorcraft_doc::ImageBlob::takes_colorize`]) never counts: it draws uncolorized.
    pub fn counts_colorize(&self, d: &Document, n: &Node) -> bool {
        let NodeKind::Image(im) = &n.kind else { return true };
        let shown = d.shown_image(n, im);
        let blob = d.image_blob(&shown);
        if blob.is_some_and(|b| !b.takes_colorize()) {
            return false;
        }
        let solid = matches!(n.extras().colorize.as_deref(), Some(Paint::Solid { .. }));
        !self.keeps_colorize || !solid || blob.is_some_and(|b| b.gray_source().is_none())
    }

    /// `n` shows an image whose see-through pixels count as transparency, also in the steps that a
    /// blend in it can draw from its hidden keys ([`hidden_keys_draw`]).
    pub fn draws_see_through_image(&self, n: &Node) -> bool {
        let (keys, over_white) = (self.no_transparency.as_ref(), self.over_white.as_ref());
        if keys.is_none_or(BTreeSet::is_empty) && over_white.is_none_or(|w| w.keys.is_empty()) {
            return false;
        }
        let draws = |n: &Node| keys.is_some_and(|keys| draws_image(n, keys)) || over_white.is_some_and(|w| w.drawn_by(n));
        draws(n) || hidden_keys_draw(n, &draws)
    }

    /// Whether the pixels that image `im` holds itself were looked at for [`Self::over_white`].
    pub fn knows_made_pixels(&self, im: &ImageObject) -> bool {
        im.pixels.is_some() && self.over_white.as_ref().is_some_and(|w| w.looked_at(&im.key))
    }

    /// Whether the file writes fully clear pixels white too ([`Self::over_white`]).
    pub fn whitens_clear_pixels(&self) -> bool {
        self.over_white.as_ref().is_some_and(|w| !w.masks_clear)
    }

    /// The keys of the images whose see-through pixels count as transparency, when they do.
    pub fn see_through_keys(&self) -> Option<&BTreeSet<String>> {
        self.no_transparency.as_ref().or_else(|| self.over_white.as_ref().map(|w| &w.keys))
    }

    /// Whether a group's image is opaque and shaped by a clipping path alone: in a file without
    /// transparency, with Clip Complex Regions on.
    pub fn clips_opaque_images(&self) -> bool {
        self.no_transparency.is_some() && self.clip_complex_regions && !self.preserve_alpha
    }

    /// Whether the images of rasterized areas of `d` are opaque and hold its ink amounts
    /// ([`Self::ink_images`]). One that keeps its alpha can lie over other art, which the file's
    /// writer warns of.
    pub(super) fn makes_ink_images(&self, d: &Document) -> bool {
        self.ink_images && d.color_mode == ColorMode::Cmyk && !self.preserve_alpha
    }

    /// Whether art in spot inks stays in them where it is composited: with Preserve Overprints,
    /// whether or not the output discards those, but for one plate, which has a single ink, and for
    /// output that converts every spot ink.
    pub(super) fn keeps_spots(&self) -> bool {
        (self.preserve_overprints || self.discards_overprints) && !self.converts_spots && !self.plate
    }

    /// Whether flattened art keeps Registration. Separations with Preserve Overprints keep it
    /// even when every spot ink converts to process.
    pub(super) fn keeps_registration(&self) -> bool {
        self.keeps_spots() || (self.unprinted_plates.is_some() && self.converts_spots && !self.plate && self.preserve_overprints)
    }

    /// Whether art that connected transparency splits into `regions` atomic regions is rasterized whole.
    pub fn rasterize_all(&self, regions: usize) -> bool {
        self.balance <= 0.0 || (self.balance < 100.0 && regions as f64 > 10f64.powf(self.balance / 20.0))
    }

    /// The most atomic regions that connected transparency can split art into without the art being
    /// rasterized whole, when art with more needs none of its regions: `None` at a balance of 0 or 100,
    /// and with Clip Complex Regions (art rasterized whole is clipped to all of its regions).
    pub fn region_limit(&self) -> Option<usize> {
        (!self.clip_complex_regions && self.balance > 0.0 && self.balance < 100.0).then(|| 10f64.powf(self.balance / 20.0).floor() as usize)
    }
}

/// Whether the members of `n`, in a group whose members knock each other out when `enclosing`, knock
/// each other out: those of a knockout group, and the steps of a blend object whose knockout shows.
fn members_knock_out(n: &Node, enclosing: bool) -> bool {
    match n.kind {
        NodeKind::Blend { .. } => n.knockout.resolve(enclosing) && vectorcraft_doc::blend::knockout_shows(n),
        _ => n.knocks_out(enclosing),
    }
}

/// The width and height of image `b` when every pixel decodes fully opaque; `None` when a pixel
/// has alpha or the image can't be decoded.
fn opaque_size(b: &vectorcraft_doc::ImageBlob) -> Option<(u32, u32)> {
    b.alpha().filter(|(_, _, alpha)| alpha.iter().all(|&a| a == u8::MAX)).map(|(w, h, _)| (w, h))
}

/// How many color samples a pixel the PDF writer can write for an opaque image of `d` colorized
/// in `color`: a Registration color has one for each process ink and each of the document's spot
/// inks while PDF's DeviceN color space holds them all (32 colorants), any other color at most
/// four.
fn written_samples(d: &Document, color: &Paint) -> usize {
    let inks = 4 + d.swatches_iter().filter(|w| w.spot).count();
    if color.is_registration() && inks <= 32 { inks } else { 4 }
}

/// Whether a `width` × `height` image with `samples` color samples a pixel fits the bytes the PDF
/// writer can write for one image ([`vectorcraft_doc::MAX_RASTER_ALLOC`]).
fn written_fits(samples: usize, width: u32, height: u32) -> bool {
    u64::try_from(samples)
        .ok()
        .and_then(|s| s.checked_mul(u64::from(width) * u64::from(height)))
        .is_some_and(|bytes| bytes <= vectorcraft_doc::MAX_RASTER_ALLOC)
}

/// The plates of [`plates`]: C, M, Y and K bits and a spot ink name; `None` for any plate.
type Plates = Option<(u8, Option<String>)>;

/// One object of [`Painters`]: its id, where it can paint, the plates of each of its paints and
/// whether it shows transparency.
type Painter = (NodeId, Rect, Vec<Plates>, bool);

/// [`Painters`]' index of its objects along one axis: tiers of indexes into its objects by their
/// size along the axis. Each tier holds the objects between half its largest size and that size
/// (the first tier, those up to 1 pt), with that largest size and each object's start along the
/// axis, sorted by those starts.
type Tiers = Vec<(f64, Vec<(f64, usize)>)>;

/// The visible art of `d` outside template layers that puts down ink, each object with where it
/// can paint and the plates of each of its paints (`spots`: the document's spot ink names;
/// `converts`: process colors are converted on output, so each can print on every process plate;
/// `converted_spots`: the spot inks that print on every process plate as well as their own).
/// Groups and layers are listed for their own fills and strokes only, and their members one by
/// one. Members of a clip group or clipping layer count only inside its clipping path's bounds.
pub(super) struct Painters<'a> {
    /// The objects as [`Self::add`] finds them.
    art: Vec<Painter>,
    /// [`Self::art`] by the width of where each can paint, starting at its left edge.
    columns: Tiers,
    /// [`Self::art`] by the height of where each can paint, starting at its top edge.
    rows: Tiers,
    /// [`Self::opaque_pixels`] of each image key.
    opaque: HashMap<String, bool>,
    spots: BTreeSet<String>,
    converts: bool,
    converted_spots: &'a BTreeSet<String>,
    symbols: vectorcraft_doc::SymbolBoxes<'a>,
    brushes: vectorcraft_brush::BrushLookup,
    /// Measures the live effects in brush art.
    brush_effects: effects::BrushArtBaker,
}

impl<'a> Painters<'a> {
    /// The painters of `d`; with `converts`, each process color prints on every process plate,
    /// and so does each spot ink of `converted_spots`. Objects that `transparent` accepts, and
    /// groups and layers with transparency of their own, count as printing on every plate: an
    /// image made opaque would change what they composite with.
    pub(super) fn of(d: &'a Document, converts: bool, converted_spots: &'a BTreeSet<String>, transparent: &dyn Fn(&Node) -> bool) -> Self {
        let spots = d.spot_ink_names();
        let mut out = Painters {
            art: vec![],
            columns: vec![],
            rows: vec![],
            opaque: HashMap::new(),
            spots,
            converts,
            converted_spots,
            symbols: d.symbol_boxes().with_brush_art(vectorcraft_brush::instance_reach),
            brushes: Default::default(),
            brush_effects: Default::default(),
        };
        let knocks = d.layers_in_knockout_page();
        for layer in d.layers.iter().filter(|l| !draws_nothing(l, knocks(l.id))) {
            out.add(layer, transparent, None);
        }
        out.columns = tiers(&out.art, |r| (r.x0, r.x1 - r.x0));
        out.rows = tiers(&out.art, |r| (r.y0, r.y1 - r.y0));
        out
    }

    /// Where `n` can paint ([`reach`]), grown by as far as the art of its brushed strokes can
    /// paint past them ([`vectorcraft_brush::reach`], as the renderer culls a brushed path, and the live
    /// effects in that art), and for art drawn from elsewhere (symbol instances and the like) or with
    /// effects, where the renderer draws it, geometry effects included. The effects of a group or layer draw
    /// the brush art of its members too.
    fn reach(&self, n: &Node, drawn_elsewhere: bool) -> Option<Rect> {
        let effects = !n.appearance.effects.is_empty() || n.appearance.items.iter().any(|i| !i.effects().is_empty());
        let brush_pad = vectorcraft_brush::reach(&self.symbols, n);
        let live = if brush_pad > 0.0 || drawn_elsewhere || effects { self.brush_effects.reach(&self.symbols, &self.brushes, n) } else { 0.0 };
        let own_pad = brush_pad + live;
        let own = reach(n).map(|r| r.inflate(own_pad, own_pad));
        if !drawn_elsewhere && !effects {
            return own;
        }
        let members_pad = if effects { vectorcraft_brush::reach_within(&self.symbols, n) } else { 0.0 };
        let pad = 1.0 + live + members_pad;
        let drawn = vectorcraft_render::effect_bounds(&self.symbols, n).map(|b| b.inflate(pad, pad));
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
                // The members a clipping path clips paint only inside its bounds, unless the
                // group's or layer's own effects draw them elsewhere. The clipping path itself is
                // added with the clip around the group.
                let own_effects = !n.appearance.effects.is_empty() || n.appearance.items.iter().any(|i| !i.effects().is_empty());
                let clip_at = n.clipping_path_index().filter(|_| !own_effects);
                let inner = match clip_at.and_then(|at| n.children()?.get(at)) {
                    Some(path) => {
                        let bounds = effects::preview::clip_region_box(path).map(|b| b.inflate(1.0, 1.0));
                        // A clipping path without an outline, or with an empty one, shows nothing.
                        Some(match (bounds, clip) {
                            (Some(b), Some(c)) => b.intersect(c),
                            (Some(b), None) => b,
                            (None, _) => Rect::ZERO,
                        })
                    }
                    None => clip,
                };
                for (i, c) in n.children().into_iter().flatten().enumerate() {
                    self.add(c, transparent, if clip_at == Some(i) { clip } else { inner });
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
        // An opaque colorized image whose pixels are not all opaque (one relinked to such a file)
        // composites those pixels with the art below it.
        let see_through = see_through || n.colorize_opaque() && !self.opaque_pixels(n);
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
            self.art.push((n.id, r, paints, see_through));
        }
    }

    /// Whether the pixels image `n` shows take its colorize paint.
    fn takes_colorize(&self, n: &Node, im: &vectorcraft_doc::ImageObject) -> bool {
        let d = self.symbols.document();
        d.image_blob(&d.shown_image(n, im)).is_some_and(|b| b.takes_colorize())
    }

    /// Whether every pixel image `n` shows decodes fully opaque ([`opaque_size`]), checked once for
    /// each image key shown by images without pixels of their own.
    fn opaque_pixels(&mut self, n: &Node) -> bool {
        let d = self.symbols.document();
        let NodeKind::Image(im) = &n.kind else { return false };
        let shown = d.shown_image(n, im);
        let check = || d.image_blob(&shown).and_then(opaque_size).is_some();
        if shown.pixels.is_some() || shown.link.is_some() {
            return check();
        }
        *self.opaque.entry(shown.key.clone()).or_insert_with(check)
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
    /// images, symbols and blends) counts as reaching every plate, and art that shows transparency
    /// counts whatever the image's plates are.
    pub(super) fn share_plates_with(&self, n: &Node) -> bool {
        let (Some(own), Some(at)) = (n.extras().colorize.as_deref().map(|p| self.plates(p)), self.reach(n, false)) else { return true };
        self.near(at).any(|(id, r, paints, see_through)| {
            *id != n.id
                && at.x0 <= r.x1
                && r.x0 <= at.x1
                && r.y0 <= at.y1
                && at.y0 <= r.y1
                && (*see_through || paints.iter().any(|p| plates_meet(own.as_ref(), p.as_ref())))
        })
    }

    /// The objects that can reach `at`, from whichever of [`Self::columns`] and [`Self::rows`]
    /// gives fewer: those whose boxes start at or before `at`'s far edge along the axis and within
    /// their tier's largest size before its near edge.
    fn near(&self, at: Rect) -> impl Iterator<Item = &Painter> {
        let columns = slices(&self.columns, at.x0, at.x1);
        let rows = slices(&self.rows, at.y0, at.y1);
        let count = |s: &[&[(f64, usize)]]| s.iter().map(|s| s.len()).sum::<usize>();
        let fewer = if count(&columns) <= count(&rows) { columns } else { rows };
        fewer.into_iter().flatten().map(|(_, i)| &self.art[*i])
    }
}

/// [`Tiers`] of `art` along the axis `extent` gives each box's start and size on.
fn tiers(art: &[Painter], extent: impl Fn(&Rect) -> (f64, f64)) -> Tiers {
    // Tier k holds the boxes more than 2^(k-1) and at most 2^k points in size.
    let mut tiers: std::collections::BTreeMap<i32, Vec<(f64, f64, usize)>> = Default::default();
    for (i, (_, r, _, _)) in art.iter().enumerate() {
        let (start, size) = extent(r);
        let k = if size > 1.0 { size.log2().ceil().min(1024.0) as i32 } else { 0 };
        tiers.entry(k).or_default().push((start, size, i));
    }
    tiers
        .into_values()
        .map(|mut boxes| {
            boxes.sort_by(|a, b| a.0.total_cmp(&b.0));
            (boxes.iter().map(|b| b.1).fold(0.0, f64::max), boxes.into_iter().map(|(start, _, i)| (start, i)).collect())
        })
        .collect()
}

/// The part of each tier of `tiers` that can reach from `from` to `to` along its axis.
fn slices(tiers: &Tiers, from: f64, to: f64) -> Vec<&[(f64, usize)]> {
    tiers
        .iter()
        .map(|(largest, boxes)| {
            let first = boxes.partition_point(|(start, _)| *start < from - largest);
            let last = boxes.partition_point(|(start, _)| *start <= to).max(first);
            &boxes[first..last]
        })
        .collect()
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

/// Whether `n` of `d` can hold a group or layer with an effect of its own, or a compound shape: one of
/// its objects is such a group, or draws art from elsewhere, such as a symbol or a placed document.
/// The art of opacity masks and of the tiles of patterns that paint its objects counts too.
pub fn can_hold_group_effects(d: &Document, n: &Node) -> bool {
    let mut pending = vec![n];
    let mut tiles = HashSet::new();
    while let Some(c) = pending.pop() {
        let holds = match c.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Image(_) => false,
            NodeKind::Group { .. } | NodeKind::Layer { .. } => c.is_compound_shape() || !c.appearance.effects.is_empty(),
            _ => true,
        };
        if holds {
            return true;
        }
        pending.extend(c.children().into_iter().flatten().map(|child| &**child));
        pending.extend(c.extras().mask.as_deref().map(|mask| &*mask.art));
        if uses_pattern(c, None) {
            let used = d.patterns.iter().filter(|p| uses_pattern(c, Some(&p.name)));
            for p in used {
                if tiles.insert(p.name.as_str()) {
                    pending.extend(p.art.iter().map(|art| &**art));
                }
            }
        }
    }
    false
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

    /// A saved step flattens without a `preset` or `options` of the wrong type, as when it was recorded.
    #[test]
    fn a_preset_or_options_of_the_wrong_type_are_left_out_only_in_a_saved_step() {
        use vectorcraft_engine_base::params::reading_saved_step;

        for (p, error) in [
            (json!({"preset": null, "balance": 40}), "`preset` must be a string"),
            (json!({"preset": 5, "balance": 40}), "`preset` must be a string"),
            (json!({"options": 5, "balance": 40}), "`options` must be an object"),
        ] {
            assert_eq!(FlattenOptions::from_params(&p).unwrap_err(), error);
            let saved = reading_saved_step(true, || FlattenOptions::from_params(&p)).unwrap();
            assert!(saved == FlattenOptions { balance: 40.0, ..FlattenOptions::default() }, "{p}: {saved:?}");
        }
    }

    /// Flattening an object draws the tiles of its patterns and its opacity mask, so a group there can
    /// lose its effects too.
    #[test]
    fn group_effects_are_looked_for_in_pattern_tiles_and_masks() {
        use std::sync::Arc;

        use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
        let path = |id, paint| Node::path(NodeId(id), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::basic(paint, Paint::None, 0.0));
        let group = |effects| {
            let mut n = Node::group(NodeId(2), vec![Arc::new(path(1, Paint::solid(Color::BLACK)))]);
            n.appearance.effects = effects;
            n
        };
        let moved = || vec![vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveV": 5}), visible: true }];
        let mut d = Document::new(100.0, 100.0);
        d.patterns.push(PatternDef::new("Plain", vec![Arc::new(group(vec![]))]));
        d.patterns.push(PatternDef::new("Moved", vec![Arc::new(group(moved()))]));
        // One tile painted with another, and one painted with itself.
        d.patterns.push(PatternDef::new("Nested", vec![Arc::new(path(3, pattern_paint("Moved")))]));
        d.patterns.push(PatternDef::new("Itself", vec![Arc::new(path(4, pattern_paint("Itself")))]));
        for (name, holds) in [("Plain", false), ("Moved", true), ("Nested", true), ("Itself", false)] {
            assert_eq!(can_hold_group_effects(&d, &path(5, pattern_paint(name))), holds, "{name}");
        }
        for (art, holds) in [(group(vec![]), false), (group(moved()), true)] {
            let mut n = path(5, Paint::solid(Color::BLACK));
            n.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
            assert_eq!(can_hold_group_effects(&d, &n), holds, "in a mask");
        }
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

    /// Art over the origin in a clip group paints there while Offset Path leaves part of the clipping
    /// path, and nowhere once the effect shrinks the path to nothing.
    #[test]
    fn art_in_a_clipping_path_shrunk_to_nothing_paints_nowhere() {
        use std::sync::Arc;

        for (inset, paints) in [(2.0, true), (20.0, false)] {
            let mut d = Document::new(200.0, 200.0);
            let mut clip = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)), Appearance::default());
            clip.appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: json!({"offset": -inset}), visible: true });
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let art = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(-5.0, -5.0, 5.0, 5.0)), look);
            let id = art.id;
            let group = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(art)], clip: true });
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, group).unwrap();
            let none = BTreeSet::new();
            let painters = Painters::of(&d, false, &none, &|_| false);
            let found: Vec<NodeId> = painters.near(Rect::new(-1.0, -1.0, 1.0, 1.0)).map(|p| p.0).collect();
            assert_eq!(found.contains(&id), paints, "inset by {inset}: {found:?}");
        }
    }

    #[test]
    fn a_stack_of_boxes_with_one_left_edge_is_looked_up_by_rows() {
        let mut d = Document::new(200.0, 200.0);
        for i in 0..1000 {
            let y = 10.0 * f64::from(i);
            filled(&mut d, Rect::new(0.0, y, 5.0, y + 5.0), Color::cmyk(1.0, 0.0, 0.0, 0.0));
        }
        let none = BTreeSet::new();
        let painters = Painters::of(&d, false, &none, &|_| false);
        let near = painters.near(Rect::new(0.0, 5_000.0, 5.0, 5_005.0)).count();
        // The few boxes above and below the query, not the whole column.
        assert!(near <= 4, "{near} candidates");
        let found: Vec<NodeId> = painters.near(Rect::new(0.0, 9_990.0, 5.0, 9_995.0)).map(|p| p.0).collect();
        assert_eq!(found.len(), 1, "the last box");
    }

    /// A line is counted as painting as far as its brush does: 50 pt to each side with a 100 pt nib,
    /// past the 24 pt every brush on a 1 pt stroke is given.
    #[test]
    fn a_brushed_line_paints_as_far_as_its_nib_reaches() {
        let mut d = Document::new(200.0, 200.0);
        let mut lib = vectorcraft_brush::library(&d);
        let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
            panic!("the 3 pt. Round brush")
        };
        c.size = 100.0;
        vectorcraft_brush::store(&mut d, &lib);
        let mut n = Node::path(
            d.alloc_id(),
            shapes::line((100.0, 40.0).into(), (100.0, 60.0).into()),
            Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0),
        );
        n.appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
        let layer = d.layers[0].id;
        let id = d.insert(Some(layer), 0, n).unwrap();
        let none = BTreeSet::new();
        let painters = Painters::of(&d, false, &none, &|_| false);
        let found: Vec<NodeId> = painters.near(Rect::new(55.0, 45.0, 60.0, 55.0)).map(|p| p.0).collect();
        assert_eq!(found, [id], "40 pt left of the line, under its nib");
    }

    /// The shadow of a group reaches as far as the brush art of its members does, with the live effects in that art.
    #[test]
    fn the_shadow_of_a_group_reaches_as_far_as_its_brush_art() {
        use std::sync::Arc;

        use vectorcraft_brush::{Brush, BrushKind, Scatter};
        use vectorcraft_doc::Effect;

        let effect = |id: &str, params| Effect { id: id.into(), params, visible: true };
        for (size, copy, at) in [(10.0, Some(1000), 2100.0), (300.0, None, 1220.0)] {
            let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let mut art = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, size, size)), look);
            art.appearance.effects = copy.map(|dx| effect("distort.transform", json!({"moveH": dx}))).into_iter().collect();
            let mut d = Document::new(200.0, 200.0);
            vectorcraft_brush::store(&mut d, &[Brush { name: "Stamps".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
            let mut line = Node::path(
                d.alloc_id(),
                shapes::line((100.0, 40.0).into(), (100.0, 160.0).into()),
                Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0),
            );
            line.appearance.stroke_mut().unwrap().brush = Some("Stamps".into());
            let mut group = Node::group(d.alloc_id(), vec![Arc::new(line)]);
            group.appearance.effects = vec![effect("stylize.dropShadow", json!({"x": 1000, "y": 0, "blur": 0}))];
            let layer = d.layers[0].id;
            let id = d.insert(Some(layer), 0, group).unwrap();
            let none = BTreeSet::new();
            let painters = Painters::of(&d, false, &none, &|_| false);
            let found = painters.near(Rect::new(at, 90.0, at + 2.0, 110.0)).any(|p| p.0 == id && p.1.x1 >= at);
            assert!(found, "the shadow of {size} pt stamps at {at}");
        }
    }

    #[test]
    fn a_registration_image_too_large_for_the_pdf_writer_does_not_fit() {
        let mut d = Document::new(200.0, 200.0);
        for name in ["A", "B", "C", "D", "E"] {
            d.swatches.push(vectorcraft_color::Swatch {
                name: name.into(),
                paint: Paint::solid(Color::cmyk(0.0, 0.0, 1.0, 0.0)),
                global: true,
                spot: true,
            });
        }
        let samples = written_samples(&d, &Paint::registration());
        assert_eq!(samples, 9, "four process inks and five spot inks");
        // An eighth of the limit in pixels: nine bytes a pixel are over it, four are within it.
        let width = u32::try_from(vectorcraft_doc::MAX_RASTER_ALLOC / 8).unwrap();
        assert!(!written_fits(samples, width, 1), "over the limit");
        assert!(written_fits(written_samples(&d, &Paint::solid(Color::BLACK)), width, 1), "within it");
        for i in 0..24 {
            d.swatches.push(vectorcraft_color::Swatch { name: format!("Spot {i}"), paint: Paint::solid(Color::BLACK), global: true, spot: true });
        }
        assert_eq!(written_samples(&d, &Paint::registration()), 4, "CMYK past DeviceN's 32 colorants");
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
