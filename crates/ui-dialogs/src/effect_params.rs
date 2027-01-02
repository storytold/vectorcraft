//! The rows of an effect's dialog: [`effect_params`] dispatches to the effect's own builder or to
//! [`generic`], and the tables of the values the rows pick from live here.

use std::ops::RangeInclusive;

use craft::ui::patterns::form_dialogs::{DialogFields, Param, ParamKind};
use craft::ui::runtime::env::{LengthUnits, UnitKind};
use craft::ui::value_drag::SliderScale;
use serde_json::{Map, Value};
use vectorcraft_color::Color;
use vectorcraft_color::value::hex_with_alpha;
use vectorcraft_doc::appearance::ON_ART;

use super::color_context::OwnerProfiles;
use super::{duotone, effect_adjust, effect_rows, form, free_distort, halftone, raster_effects, warp_effect};
use crate::VectorcraftApp;
use crate::canvas::general_lengths;

/// What an effect's rows need from the app, built once for the dialog, the gallery catalog and
/// the Appearance panel's inline editor.
#[derive(Clone)]
pub struct EffectCx {
    /// The effect's id.
    pub id: String,
    /// The document's general unit and the unit the user sees.
    pub lengths: LengthUnits,
    /// Whether the document is in CMYK (Rasterize's Color Model names it).
    pub cmyk: bool,
    /// Whether the rows edit an applied effect rather than add one.
    pub editing: bool,
    /// The width over the height of the selection (Free Distort's box).
    pub aspect: f64,
    /// The global swatches a Duotone tone can be: (name, color, whether it is a spot ink).
    pub swatches: Vec<(String, Color, bool)>,
    /// The profiles the rows show the document's colors through.
    pub profiles: OwnerProfiles,
    /// The `onArt` that the Apply to Fills and Strokes box ([`on_art_row`]) stands for unchanged: a new effect's
    /// default, or an applied effect's own. The dialog's first values can set the box otherwise. None leaves it out.
    pub on_art: Option<bool>,
}

impl EffectCx {
    /// The context of effect `id` in the active document, without the Apply to Fills and Strokes box.
    pub fn new(app: &VectorcraftApp, id: &str, editing: bool) -> EffectCx {
        let swatches = app
            .session()
            .active()
            .map(|st| st.doc.swatches_iter().filter_map(|w| Some((w.name.clone(), st.doc.global_color(&w.name)?, w.spot))).collect())
            .unwrap_or_default();
        EffectCx {
            id: id.to_string(),
            lengths: general_lengths(app),
            cmyk: app.session().active().is_some_and(|s| s.doc.color_mode == vectorcraft_doc::ColorMode::Cmyk),
            editing,
            aspect: f64::from(free_distort::aspect(app)),
            swatches,
            profiles: OwnerProfiles::of_active(app),
            on_art: None,
        }
    }
}

/// The Glass effect (Effect › Distort › Glass…).
pub(crate) const GLASS: &str = "distort.glass";
/// The Texturizer effect (Effect › Texture › Texturizer…).
pub(crate) const TEXTURIZER: &str = "texture.texturizer";
/// The Rough Pastels effect (Effect › Artistic › Rough Pastels…).
pub(crate) const ROUGH_PASTELS: &str = "artistic.roughPastels";

/// Does effect `id` have Load Texture…? Its `texturePath` row is the dialog's and no parameter of the effect: any other
/// effect's `texturePath` (a plug-in's) is a parameter like its others.
pub fn loads_texture(id: &str) -> bool {
    matches!(id, GLASS | TEXTURIZER | ROUGH_PASTELS)
}

/// The Transform effect (Effect › Distort & Transform › Transform…).
pub(crate) const TRANSFORM: &str = "distort.transform";
/// Scribble (Effect › Stylize › Scribble…).
pub(crate) const SCRIBBLE: &str = "stylize.scribble";
/// Vector Bevel (Effect › Stylize › Vector Bevel…).
pub(crate) const VECTOR_BEVEL: &str = vectorcraft_effects::VECTOR_BEVEL;
/// The Zig Zag effect (Effect › Distort & Transform › Zig Zag…).
pub(crate) const ZIG_ZAG: &str = "distort.zigZag";
/// The Roughen effect (Effect › Distort & Transform › Roughen…).
pub(crate) const ROUGHEN: &str = "distort.roughen";
/// The Pucker & Bloat effect (Effect › Distort & Transform › Pucker & Bloat…).
pub(crate) const PUCKER_BLOAT: &str = "distort.puckerBloat";
/// The Tweak effect (Effect › Distort & Transform › Tweak…).
pub(crate) const TWEAK: &str = "distort.tweak";
/// Drop Shadow (Effect › Stylize › Drop Shadow…).
pub(crate) const DROP_SHADOW: &str = "stylize.dropShadow";
/// The Gaussian Blur effect (Effect › Blur › Gaussian Blur…).
pub(crate) const GAUSSIAN_BLUR: &str = "blur.gaussian";
/// The radii of Gaussian Blur's slider, in points.
const GAUSSIAN_BLUR_TRACK: RangeInclusive<f64> = 0.1..=250.0;
/// The Radial Blur effect (Effect › Blur › Radial Blur…).
pub const RADIAL_BLUR: &str = "blur.radial";
/// The Smart Blur effect (Effect › Blur › Smart Blur…).
pub(crate) const SMART_BLUR: &str = "blur.smart";
/// Film Grain (Effect › Artistic › Film Grain…).
const FILM_GRAIN: &str = "artistic.filmGrain";

/// The rows of effect `cx.id`'s dialog, in the order the effect's own builder gives them. A 3D
/// effect never reaches this from the dialog.
pub fn effect_params(cx: &EffectCx, fields: &DialogFields) -> Vec<Param> {
    let id = cx.id.as_str();
    if warp_effect::is_warp(id) {
        return warp_effect::params(cx, fields);
    }
    if let Some(plugin) = vectorcraft_plugins::effect::installed(id) {
        // With no rows every key passes through: the values the manifest's visibility reads.
        return form::plugin_params(plugin.manifest(), &form::json_of(&[], fields));
    }
    let mut rows = own_params(cx, fields);
    rows.extend(cx.on_art.filter(|_| vectorcraft_effects::takes_on_art(id)).map(on_art_row));
    form::paired(rows, pairs(id))
}

/// The Apply to Fills and Strokes box of an effect that takes `onArt`, which opens at `on`.
pub fn on_art_row(on: bool) -> Param {
    Param::new(ON_ART, tl!("Apply to Fills and Strokes"), ParamKind::bool(on))
}

/// The rows of the effects that share a line ([`form::paired`]).
fn pairs(id: &str) -> &'static [(&'static str, &'static str)] {
    match id {
        "convertToShape.rectangle" | "convertToShape.roundedRectangle" | "convertToShape.ellipse" => &[("extraW", "extraH"), ("width", "height")],
        "pixelate.colorHalftone" => &[("channel1", "channel2"), ("channel3", "channel4")],
        vectorcraft_effects::addons::path::DASHES => &[("dash1", "gap1"), ("dash2", "gap2"), ("dash3", "gap3"), ("dash4", "gap4"), ("dash5", "gap5")],
        SCRIBBLE => &[("overlap", "overlapVariation"), ("curviness", "curvinessVariation"), ("spacing", "spacingVariation")],
        TRANSFORM => &[("reflectX", "reflectY")],
        DROP_SHADOW => &[("x", "y")],
        _ => &[],
    }
}

/// The rows of a built-in effect other than a warp, before [`pairs`] puts some on one line.
fn own_params(cx: &EffectCx, fields: &DialogFields) -> Vec<Param> {
    let id = cx.id.as_str();
    match id {
        _ if vectorcraft_effects::is_adjustment(id) && !vectorcraft_effects::addons::color::is_color_effect(id) => effect_adjust::params(cx, fields),
        vectorcraft_effects::addons::halftone::HALFTONE => halftone::screen_params(true, fields),
        vectorcraft_effects::addons::duotone::DUOTONE => duotone::params(cx, fields),
        GLASS | TEXTURIZER | ROUGH_PASTELS => effect_rows::textured(cx, fields),
        TRANSFORM => effect_rows::transform(cx, fields),
        SCRIBBLE => effect_rows::scribble(cx, fields),
        VECTOR_BEVEL => effect_rows::vector_bevel(cx, fields),
        ZIG_ZAG | ROUGHEN => effect_rows::distort(cx, fields),
        PUCKER_BLOAT => effect_rows::pucker_bloat(cx, fields),
        TWEAK => effect_rows::tweak(cx, fields),
        DROP_SHADOW => effect_rows::drop_shadow(cx, fields),
        FILM_GRAIN => effect_rows::film_grain(cx, fields),
        RADIAL_BLUR => effect_rows::radial_blur(cx, fields),
        free_distort::FREE_DISTORT => free_distort::params(cx, fields),
        vectorcraft_effects::RASTERIZE => raster_effects::params(cx, true),
        _ if vectorcraft_effects::takes_pathfinder_options(id) => effect_rows::pathfinder(cx, fields),
        _ => generic(cx, fields),
    }
}

/// Search labels from the rows [`effect_params`] builds from each effect's default values, outside any document.
pub struct RowNames(EffectCx);

impl RowNames {
    /// The names under the preferences of `app`.
    pub fn new(app: &VectorcraftApp) -> RowNames {
        RowNames(EffectCx {
            id: String::new(),
            lengths: general_lengths(app),
            cmyk: false,
            editing: false,
            aspect: 1.0,
            swatches: Vec::new(),
            profiles: OwnerProfiles::default(),
            on_art: Some(true),
        })
    }

    /// The labels of effect `id`'s dialog in English and in `lang`, including those inside a row that holds several
    /// settings and those of rows shown only for some values, which the dialog may open on.
    /// Unlabeled rows use empty labels. The app uses `three_d::setting_names` for 3D effects.
    /// SVG filters and effects without defaults return an empty list.
    pub fn of(&mut self, lang: crate::i18n::Lang, id: &str) -> Vec<(String, String)> {
        if vectorcraft_effects::is_three_d(id) || id == vectorcraft_effects::SVG_FILTER {
            return Vec::new();
        }
        let Some(Value::Object(defaults)) = vectorcraft_effects::default_params(id) else { return Vec::new() };
        self.0.id = id.to_string();
        let plugin = vectorcraft_plugins::effect::installed(id).is_some();
        let fields = form::fields_of(&effect_params(&self.0, &DialogFields::new()), &defaults);
        let labels = |lang| -> Vec<String> {
            crate::i18n::in_language(lang, || {
                let mut labels = Vec::new();
                for row in effect_params(&self.0, &fields) {
                    // A row with no label is kept, so the two languages' lists pair up.
                    if !row.shown || matches!(row.kind, ParamKind::Section) {
                        continue;
                    }
                    // A plug-in's parameter may have the key of one of the app's own rows.
                    let custom = !plugin && matches!(row.kind, ParamKind::Custom(_));
                    if custom && row.key == effect_adjust::SLIDERS_ROW {
                        labels.extend(effect_adjust::slider_labels(id).map(str::to_owned));
                    } else if custom && let Some(inside) = effect_rows::labels_inside(&row.key) {
                        labels.extend(inside);
                    } else {
                        labels.push(row.label.as_str().to_string());
                    }
                }
                labels
            })
        };
        labels(crate::i18n::Lang::EN).into_iter().zip(labels(lang)).collect()
    }
}

/// One row per default of a built-in effect without a builder: the JSON type of the default decides
/// the kind, labels use the UI language, and the rows follow the effect's parameter documentation.
pub(crate) fn generic(cx: &EffectCx, fields: &DialogFields) -> Vec<Param> {
    let id = cx.id.as_str();
    let Some(info) = vectorcraft_effects::effect_info(id) else { return Vec::new() };
    let relative = fields.contains("relative") && effect_rows::is_relative(fields);
    // With no rows every key passes through, those the effect keeps without a row included.
    let values = Value::Object(form::json_of(&[], fields));
    let mut defaults: Vec<(&String, &Value)> = info.defaults.as_object().into_iter().flatten().collect();
    defaults.sort_by_key(|(key, _)| doc_rank(info.params, key));
    defaults
        .into_iter()
        .filter_map(|(key, default)| {
            let mut row = generic_row(cx, key, default, relative, &values)?;
            row.label = tl!(row.label.as_str()).to_owned().into();
            Some(row)
        })
        .collect()
}

/// One row per stored value of an effect that has no rows of its own (a plug-in no longer
/// installed): the JSON type of each value decides the kind, as for [`generic`].
pub fn stored_params(cx: &EffectCx, values: &Map<String, Value>) -> Vec<Param> {
    let stored = Value::Object(values.clone());
    let relative = vectorcraft_effects::flag(&stored, "relative", false);
    values.iter().filter_map(|(key, value)| generic_row(cx, key, value, relative, &stored)).collect()
}

/// `row` with its number field limited to `range`, or open on both sides when there is no range.
fn with_number_bounds(row: Param, range: Option<RangeInclusive<f64>>) -> Param {
    match range {
        Some(range) => row.bounds(Some(*range.start()), Some(*range.end())),
        None => row,
    }
}

/// The row of parameter `key` whose default is `default`, in the dialog of an effect with parameters `values`; none for
/// a value no control edits.
fn generic_row(cx: &EffectCx, key: &str, default: &Value, relative: bool, values: &Value) -> Option<Param> {
    let id = cx.id.as_str();
    let label = form::humanize(key);
    let label = label.trim_end_matches(':').to_string();
    let options = || {
        own_choices(id, key, cx.cmyk)
            .map(|own| {
                own.into_iter().map(|(label, value)| (value.to_string(), label.into())).collect::<Vec<(String, craft::ui::runtime::env::Label)>>()
            })
            .or_else(|| {
                choices(id, key).map(|list| list.iter().map(|(label, value)| (value.to_string(), form::choice_label(label).into())).collect())
            })
    };
    Some(match default {
        Value::Bool(on) if key == "relative" => effect_rows::relative_radio(label, *on),
        Value::Bool(on) => Param::new(key, label, ParamKind::bool(*on)),
        Value::Number(n) => {
            let n = n.as_f64()?;
            if (id, key) == (GAUSSIAN_BLUR, "radius") {
                blur_radius_row(key, label, n).length(cx.lengths)
            } else if let (RADIAL_BLUR, "amount", Some(track)) = (id, key, vectorcraft_effects::number_range(id, key)) {
                Param::new(key, label, ParamKind::range(*track.start(), *track.end(), n, SliderScale::Linear)).decimals(2).arrow_step(1.0)
            } else if let (SMART_BLUR, "radius", Some(track)) = (id, key, vectorcraft_effects::length_range(id, key)) {
                Param::new(key, label, ParamKind::range(*track.start(), *track.end(), n, SliderScale::Log)).length(cx.lengths)
            } else if let (SMART_BLUR, "threshold", Some(levels)) = (id, key, vectorcraft_effects::level_range(id, key)) {
                // The slider stops at whole levels, counted from its low end; the field takes every level the effect draws.
                Param::new(key, label, ParamKind::range(levels.start().ceil(), *levels.end(), n, SliderScale::Linear))
                    .decimals(2)
                    .arrow_step(1.0)
                    .numeric_range(levels)
            } else if vectorcraft_effects::is_length(id, key, relative) {
                let row = Param::number(key, label, n, 1.0, 2).length(cx.lengths);
                let range = vectorcraft_effects::taken_range(id, key, values).or_else(|| vectorcraft_effects::drawn_length_range(id, key, values));
                with_number_bounds(row, range)
            } else if let Some(range) = vectorcraft_effects::raster_px_range(id, key) {
                Param::number(key, label, n, 1.0, 0).bounds(Some(*range.start()), Some(*range.end())).unit(UnitKind::Pixels)
            } else if let Some(track) = vectorcraft_effects::texture_surface_range(id, key) {
                texture_surface_row(key, label, n, &track)
            } else if default.is_i64() || default.is_u64() {
                let (min, max) = vectorcraft_effects::taken_range(id, key, values)
                    .map_or((None, None), |range| (Some(range.start().ceil() as i64), Some(range.end().floor() as i64)));
                Param::new(key, label, ParamKind::int(min, max, n as i64))
            } else {
                with_number_bounds(Param::number(key, label, n, 1.0, 2), vectorcraft_effects::taken_range(id, key, values))
            }
        }
        // The blend mode the effect draws in: the mode it draws a name in, Normal for one it doesn't know.
        Value::String(text) if vectorcraft_effects::takes_blend_mode(id, key) => {
            let mode = vectorcraft_effects::blend_mode_id(vectorcraft_effects::blend_mode(text));
            Param::new(key, label, ParamKind::blend(crate::fields::effect_blend_modes(), Some(mode)))
        }
        Value::String(text) => match options() {
            Some(list) => Param::new(key, label, ParamKind::choice(list, Some(text.clone()))),
            None if text.starts_with('#') => Param::new(key, label, ParamKind::color(color_numbers(default))),
            None if text.contains('\n') => Param::new(key, label, ParamKind::text(text.clone())).multiline(6),
            None => Param::new(key, label, ParamKind::text(text.clone())),
        },
        Value::Object(_) => Param::new(key, label, ParamKind::color(color_numbers(default))),
        _ => return None,
    })
}

/// Gaussian Blur's Radius row, in points: a slider over [`GAUSSIAN_BLUR_TRACK`] on a logarithmic scale, whose low end
/// moves by less than a point, and a number field that takes every radius the effect draws.
fn blur_radius_row(key: &str, label: String, default: f64) -> Param {
    let (low, high) = GAUSSIAN_BLUR_TRACK.into_inner();
    Param::new(key, label, ParamKind::range(low, high, default, SliderScale::Log)).numeric_range(0.0..=vectorcraft_effects::GAUSSIAN_BLUR_MAX_RADIUS)
}

/// The Scaling or Relief row of a texture surface: a slider over `track`, the range the effect draws, and a number field
/// that also shows and takes the numbers outside it, which the effect stores.
fn texture_surface_row(key: &str, label: String, default: f64, track: &RangeInclusive<f64>) -> Param {
    let row = Param::new(key, label, ParamKind::range(*track.start(), *track.end(), default, SliderScale::Linear))
        .decimals(2)
        .arrow_step(1.0)
        .numeric_range(f64::MIN..=f64::MAX);
    if key == "scaling" { row.unit(UnitKind::Percent) } else { row }
}

/// The RGB numbers a color row holds for the parameter `value`. A row writes its numbers as `#rrggbb`, so hex text and
/// RGB objects keep theirs under any working RGB space. Other models give the numbers of the RGB color that shows them.
/// `None` for hex text with an alpha part, which a row cannot hold.
pub fn color_numbers(value: &Value) -> Option<[f32; 3]> {
    let color = match value {
        Value::String(hex) if hex_with_alpha(hex) => return None,
        Value::String(hex) => Color::from_hex(hex)?,
        _ => vectorcraft_plugins::manifest::color_value(value)?,
    };
    match color {
        Color::Rgb { r, g, b } => Some([r, g, b]),
        other => Some(vectorcraft_color::cms::active().srgb_to_rgb(other.to_rgb())),
    }
}

/// The title of effect `cx.id`'s dialog.
pub fn heading(cx: &EffectCx) -> String {
    if warp_effect::is_warp(&cx.id) {
        tl!("Warp Options").to_string()
    } else if super::effect::has_only_pathfinder_options(&cx.id) {
        tl!("Pathfinder Options").to_string()
    } else {
        label(&cx.id)
    }
}

/// The effect's name in the UI language as the Effect menu shows it ([`crate::i18n::effect_name`]).
/// A plug-in effect's name is the plug-in's in the UI language
/// ([`super::plugin::effect_name`]).
pub fn label(id: &str) -> String {
    let name = vectorcraft_effects::effect_info(id).map(|i| i.label.trim_end_matches('…').to_string()).unwrap_or_else(|| id.to_string());
    if vectorcraft_plugins::effect::plugin_id(id).is_some() {
        return super::plugin::effect_name(id).unwrap_or(name);
    }
    crate::i18n::effect_name(crate::i18n::current(), id).unwrap_or(name)
}

/// Film Grain's bounded, whole-number controls, in the same order as its parameter docs.
pub const FILM_GRAIN_FIELDS: [(&str, &str, f64); 3] =
    [("grain", "Grain", 20.0), ("highlightArea", "Highlight Area", 20.0), ("intensity", "Intensity", 10.0)];

/// Paint Daubs › Brush Type labels ([`vectorcraft_effects::pixel::PAINT_DAUB_BRUSH_TYPES`]); extend
/// `menus::menu_strings` with these like [`FILM_GRAIN_FIELDS`].
pub const PAINT_DAUB_BRUSH_TYPE_LABELS: [&str; 6] = ["Simple", "Light Rough", "Dark Rough", "Wide Sharp", "Wide Blurry", "Sparkle"];

/// What Drop Shadow's shadow takes its color from (`shade`), as (label, value).
pub(crate) const SHADES: form::Choices = &[("Color", "color"), ("Darkness", "darkness")];

/// Glass's Texture menu, ending with Loaded Texture once a texture is `loaded`.
pub(crate) fn glass_textures(loaded: bool) -> form::Choices {
    use vectorcraft_effects::pixel::{GLASS_TEXTURES, GLASS_TEXTURES_LOADED};
    if loaded { &GLASS_TEXTURES_LOADED } else { &GLASS_TEXTURES }
}

/// Texturizer's and Rough Pastels' Texture menu, ending with Loaded Texture once a texture is
/// `loaded`.
pub(crate) fn texturizer_textures(loaded: bool) -> form::Choices {
    use vectorcraft_effects::pixel::{TEXTURES, TEXTURES_LOADED};
    if loaded { &TEXTURES_LOADED } else { &TEXTURES }
}

/// The parameters of the effect dialogs that pick one of some values, as (label, value).
pub(crate) fn choices(effect: &str, key: &str) -> Option<form::Choices> {
    match (effect, key) {
        ("blur.radial", "method") => Some(&[("Spin", "spin"), ("Zoom", "zoom")]),
        ("blur.radial", "quality") => Some(&[("Draft", "draft"), ("Good", "good"), ("Best", "best")]),
        ("blur.smart", "quality") => Some(&[("Low", "low"), ("Medium", "medium"), ("High", "high")]),
        ("blur.smart", "blurMode") => Some(&vectorcraft_effects::pixel::SMART_BLUR_MODES),
        ("brushStrokes.sprayedStrokes", "strokeDirection") => Some(&vectorcraft_effects::pixel::STROKE_DIRECTIONS),
        ("distort.glass", "texture") => Some(&vectorcraft_effects::pixel::GLASS_TEXTURES),
        ("pixelate.mezzotint", "type") => Some(&vectorcraft_effects::pixel::MEZZOTINT_TYPES),
        ("artistic.paintDaubs", "brushType") => Some(&vectorcraft_effects::pixel::PAINT_DAUB_BRUSH_TYPES),
        ("sketch.graphicPen", "strokeDirection") => Some(&vectorcraft_effects::pixel::STROKE_DIRECTIONS),
        ("sketch.halftonePattern", "patternType") => Some(&vectorcraft_effects::pixel::HALFTONE_TYPES),
        ("sketch.plaster", "lightDirection") => Some(&vectorcraft_effects::pixel::LIGHT_DIRECTIONS),
        ("texture.grain", "grainType") => Some(&vectorcraft_effects::pixel::GRAIN_TYPES),
        ("texture.texturizer" | "artistic.underpainting" | "artistic.roughPastels" | "sketch.conteCrayon", "texture") => {
            Some(&vectorcraft_effects::pixel::TEXTURES)
        }
        ("sketch.basRelief" | "texture.texturizer" | "artistic.underpainting" | "artistic.roughPastels" | "sketch.conteCrayon", "lightDirection") => {
            Some(&vectorcraft_effects::pixel::LIGHT_DIRECTIONS)
        }
        ("video.deinterlace", "eliminate") => Some(&[("Odd Fields", "odd"), ("Even Fields", "even")]),
        ("video.deinterlace", "create") => Some(&[("Duplication", "duplication"), ("Interpolation", "interpolation")]),
        ("stylize.innerGlow", "source") => Some(&[("Center", "center"), ("Edge", "edge")]),
        ("stylize.vectorBevel", "direction") => Some(&[("To Inside", "inside"), ("To Outside", "outside")]),
        ("stylize.vectorBevel", "join") => Some(&[("Miter", "miter"), ("Round", "round"), ("Bevel", "bevel")]),
        ("stylize.dropShadow", "shade") => Some(SHADES),
        ("path.offsetPath", "joins") => Some(&[("Miter", "miter"), ("Round", "round"), ("Bevel", "bevel")]),
        ("distort.roughen" | "distort.zigZag", "points") => Some(&[("Smooth", "smooth"), ("Corner", "corner")]),
        ("distort.transform", "stackOrder") => Some(&[("Below", "below"), ("Above", "above")]),
        _ => crate::addons::pathtools::effect_choices(effect, key),
    }
}

/// The parameters whose dialogs list their values in their own bodies, as (label, value), each
/// label as that dialog passes it to its dropdown or radio buttons, which translate it into the UI
/// language: the edge of both Revolves, the bevel of both Extrude & Bevels (Rounded translated in
/// the "3d" context first), the shadow position and environment of the other 3D effects, the surface
/// and shading color of the classic ones, every Warp style's orientation, Rasterize's Color Model (its `document` value labeled
/// CMYK when `cmyk`, for a document in CMYK, and RGB otherwise), Background and Anti-aliasing, and
/// the channel of Levels and Curves.
pub(crate) fn own_choices(effect: &str, key: &str, cmyk: bool) -> Option<Vec<(&'static str, &'static str)>> {
    let c3 = |s: &'static str| crate::i18n::tr_ctx(crate::i18n::current(), "3d", s);
    Some(match (effect, key) {
        (vectorcraft_effects::REVOLVE | vectorcraft_effects::CLASSIC_REVOLVE, "edge") => vec![(tl!("Left"), "left"), (tl!("Right"), "right")],
        (vectorcraft_effects::VECTOR_BEVEL, "profile") => {
            vectorcraft_effects::vector_bevel::PROFILES.iter().map(|(id, label)| (tl!(*label), *id)).collect()
        }
        (
            vectorcraft_effects::REVOLVE | vectorcraft_effects::EXTRUDE | vectorcraft_effects::INFLATE | vectorcraft_effects::ROTATE,
            "shadowPosition",
        ) => {
            vec![(tl!("Behind Object"), "behind"), (tl!("Below Object"), "below")]
        }
        (vectorcraft_effects::REVOLVE | vectorcraft_effects::EXTRUDE | vectorcraft_effects::INFLATE | vectorcraft_effects::ROTATE, "environment") => {
            vec![
                (tl!("Studio"), "studio"),
                (tl!("Studio Soft"), "studioSoft"),
                (tl!("Studio Contrast"), "studioContrast"),
                (tl!("Overcast"), "overcast"),
                (tl!("Sunset"), "sunset"),
                (tl!("Warehouse"), "warehouse"),
                (tl!("Night"), "night"),
            ]
        }
        (vectorcraft_effects::CLASSIC_EXTRUDE | vectorcraft_effects::CLASSIC_REVOLVE, "surface") => {
            vec![(tl!("Wireframe"), "wireframe"), (tl!("No Shading"), "none"), (tl!("Diffuse"), "diffuse"), (tl!("Plastic"), "plastic")]
        }
        (vectorcraft_effects::CLASSIC_ROTATE, "surface") => vec![(tl!("No Shading"), "none"), (tl!("Diffuse"), "diffuse")],
        (vectorcraft_effects::CLASSIC_EXTRUDE | vectorcraft_effects::CLASSIC_REVOLVE | vectorcraft_effects::CLASSIC_ROTATE, "shadingColor") => {
            vec![(tl!("Black"), "black"), (tl!("Custom"), "custom"), (tl!("None"), "none"), (tl!("Black Overprint"), "blackOverprint")]
        }
        (vectorcraft_effects::EXTRUDE | vectorcraft_effects::CLASSIC_EXTRUDE, "bevel") => vec![
            (tl!("None"), "none"),
            (tl!("Classic"), "classic"),
            (c3("Rounded"), "rounded"),
            (tl!("Cove"), "cove"),
            (tl!("Step"), "step"),
            (tl!("Ogee"), "ogee"),
        ],
        (_, "orientation") if super::warp_effect::is_warp(effect) => vec![(tl!("Horizontal"), "horizontal"), (tl!("Vertical"), "vertical")],
        (vectorcraft_effects::RASTERIZE, "colorModel") => {
            vec![(if cmyk { "CMYK" } else { "RGB" }, "document"), (tl!("Grayscale"), "grayscale"), (tl!("Bitmap"), "bitmap")]
        }
        (vectorcraft_effects::RASTERIZE, "background") => vec![(tl!("White"), "white"), (tl!("Transparent"), "transparent")],
        (vectorcraft_effects::RASTERIZE, "antiAlias") => vectorcraft_render::AntiAlias::ALL.iter().map(|a| (tl!(a.label()), a.id())).collect(),
        ("adjust.levels" | "adjust.curves", "channel") => vec![("RGB", "rgb"), (tl!("Red"), "red"), (tl!("Green"), "green"), (tl!("Blue"), "blue")],
        _ => return None,
    })
}

/// Where parameter `key` comes in the effect's parameter documentation `doc` (`{radius: …,
/// threshold: …}`), which lists them in its dialog's order; the end when it isn't there.
pub(crate) fn doc_rank(doc: &str, key: &str) -> usize {
    let starts = |at: usize| doc.get(..at).and_then(|s| s.chars().last()).is_some_and(|c| c == '{' || c == ' ');
    doc.match_indices(key)
        .map(|(at, _)| at)
        .find(|at| starts(*at) && doc.get(at + key.len()..).is_some_and(|rest| rest.starts_with(':') || rest.starts_with("?:")))
        .unwrap_or(usize::MAX)
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::form;

    /// `DROP_SHADOW` of this module.
    pub const DROP_SHADOW: &str = super::DROP_SHADOW;

    /// `GAUSSIAN_BLUR` of this module.
    pub const GAUSSIAN_BLUR: &str = super::GAUSSIAN_BLUR;

    /// `GLASS` of this module.
    pub const GLASS: &str = super::GLASS;

    /// `ROUGH_PASTELS` of this module.
    pub const ROUGH_PASTELS: &str = super::ROUGH_PASTELS;

    /// `SCRIBBLE` of this module.
    pub const SCRIBBLE: &str = super::SCRIBBLE;

    /// `SMART_BLUR` of this module.
    pub const SMART_BLUR: &str = super::SMART_BLUR;

    /// `TEXTURIZER` of this module.
    pub const TEXTURIZER: &str = super::TEXTURIZER;

    /// `choices` of this module.
    pub fn choices(effect: &str, key: &str) -> Option<form::Choices> {
        super::choices(effect, key)
    }

    /// `doc_rank` of this module.
    pub fn doc_rank(doc: &str, key: &str) -> usize {
        super::doc_rank(doc, key)
    }

    /// `own_choices` of this module.
    pub fn own_choices(effect: &str, key: &str, cmyk: bool) -> Option<Vec<(&'static str, &'static str)>> {
        super::own_choices(effect, key, cmyk)
    }
}

#[cfg(test)]
mod tests;
