//! The own rows of Extrude & Bevel (Classic), Revolve (Classic) and Rotate (Classic) in the 3D dialog: the
//! extrude and bevel rows or the revolve rows of the Object page (Rotate (Classic) has none), the Lighting page's
//! surface rows, and the Map Art page with its surface outline on the artboard. Position (presets, rotation,
//! perspective) is the page every 3D effect shares; the classic effects add the track cube to it ([`super::track_cube`]).

use craft::behavior::geometry::quad::{BoxAllow, BoxRules, BoxState, Parts, ScaleRule};
use craft::behavior::kurbo::{BezPath, Point, Rect, Size, Vec2};
use craft::behavior::{CanvasView, Mixed};
use craft::draw::ui::transform::{RotateZone, TransformBox};
use craft::theme::Srgba;
use craft::ui::buttons::{Button, IconButton};
use craft::ui::canvas::Canvas;
use craft::ui::canvas::{CanvasSpace, canvas_space};
use craft::ui::canvas_controls::SelectionOutline;
use craft::ui::choice::Swatch;
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft::ui::dialog::FieldRefusal;
use craft::ui::display::{Picture, Text};
use craft::ui::form::Help;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::list::ThumbAspect;
use craft::ui::patterns::form_dialogs::{CustomContext, DialogFields, FieldValue, HostedParamDialog, Param, ParamKind};
use craft::ui::pickers::Select;
use craft::ui::primitives::ContentPainterCx;
use craft::ui::runtime::env::{Env, Label, LengthUnits, UnitKind};
use craft::ui::sections::{DialogRole, FooterButton};
use craft::ui::style::DataColor;
use craft::ui::text::NumberField;
use craft::ui::value_drag::SliderScale;
use egui::{Color32, Response, Sense, Ui, vec2};
use serde_json::{Value, json};
use vectorcraft_color::Color;
use vectorcraft_doc::Unit;
use vectorcraft_effects::{
    CLASSIC_EXTRUDE, CLASSIC_ROTATE, GRAPHIC_MAX_OFFSET, GRAPHIC_SCALE_RANGE, MAP_ART, MAP_INVISIBLE, MAP_RUNS, MAP_SHADE, MAX_MAPS,
    SIDE_STAYS_WHOLE, SurfaceKind, SurfaceMap,
};

use super::revolve::{
    BLEND_STEPS_RANGE, CLASSIC_BEVEL_HEIGHT_RANGE, CLASSIC_OFFSET_RANGE, DEPTH_RANGE, PERCENT_RANGE, Place, SWEEP_RANGE, bevel_row, c3, cap_row,
    light_editor, parse_rgb_hex,
};
use super::row_color;
use super::set_rules::{outside, set_flag};
use super::three_d::{Data, with_fields};
use super::track_cube::{SHADE_DARK, SHADE_LIGHT};
use crate::VectorcraftApp;

/// The field that holds the number of the surface Map Art shows.
pub const MAP_SURFACE: &str = "__mapSurface";
/// The field Split sets to ask the dialog's pump for the split, which leaves the reason there when the side cannot be
/// split.
pub const MAP_SPLIT: &str = "__mapSplit";
/// The field the dialog's pump keeps: whether the one surface listed is the whole side of Revolve (Classic).
pub const MAP_WHOLE: &str = "__mapWhole";
/// The fields a split writes: the map's X and Y rows show where its art moves to.
pub const SPLIT_KEYS: [&str; 6] = [MAP_ART, MAP_RUNS, MAP_SURFACE, MAP_SPLIT, MAP_KEYS[0], MAP_KEYS[1]];
/// The dialog's page field and the value that shows Map Art.
const PAGE: &str = "__page";
const MAP_PAGE: &str = "mapArt";
/// The field of the custom shading colour, `#rrggbb` text.
pub const SHADING_CUSTOM: &str = "shadingCustom";
/// Keys of the map rows; they hold no value of their own: `set_map_value` writes the number into `mapArt`.
pub const MAP_KEYS: [&str; 5] = ["mapX", "mapY", "mapScaleX", "mapScaleY", "mapRotation"];
const MAP_SYMBOL: &str = "mapSymbol";
/// The Map Art page's rows of the shown surface's map: views of `mapArt`, never effect parameters.
pub const MAP_ROWS: [&str; 6] = [MAP_SYMBOL, MAP_KEYS[0], MAP_KEYS[1], MAP_KEYS[2], MAP_KEYS[3], MAP_KEYS[4]];

/// The lengths of a 3D length row: stored in points and shown in the general `unit` (a pixel is a point, as the rulers
/// count it), a bare number read as Numbers Without Units Are Points (`bare_points`) says.
pub(crate) fn length_units(unit: Unit, bare_points: bool) -> LengthUnits {
    crate::fields::bare_points(LengthUnits::new(UnitKind::Points, crate::canvas::rulers::unit_kind(unit), 72.0), bare_points)
}

/// `row`, a range row of points with no decimals set, as a length shown in `lengths.shown`. Without set decimals the
/// field keeps the shown unit's own places and step, and the points are kept unrounded, so a value typed in
/// millimeters or inches reads back as typed.
pub(crate) fn as_length(row: Param, lengths: LengthUnits) -> Param {
    row.unit(lengths.shown).length(lengths)
}

/// A length row over `range` points with the effect's default, shown as [`as_length`] says.
fn length_row(effect: &str, key: &str, label: &'static str, range: (f64, f64), lengths: LengthUnits) -> Param {
    let default = vectorcraft_effects::default_params(effect).and_then(|p| p.get(key).and_then(Value::as_f64)).unwrap_or(range.0);
    as_length(Param::new(key, label, ParamKind::range(range.0, range.1, default, SliderScale::Linear)).resettable(), lengths)
}

/// The values of classic 3D effect `effect`'s `key` as the choice rows list them, (value, label).
fn options_of(effect: &str, key: &str) -> Vec<(&'static str, &'static str)> {
    super::effect_params::own_choices(effect, key, false).unwrap_or_default().into_iter().map(|(label, value)| (value, label)).collect()
}

/// `options_of` as the options of a choice row.
fn choice_row(effect: &str, key: &str, label: &'static str) -> Param {
    let options = options_of(effect, key).into_iter().map(|(value, label)| (value.to_string(), label.into())).collect();
    let default = vectorcraft_effects::default_params(effect).and_then(|p| p.get(key).and_then(Value::as_str).map(str::to_string));
    Param::new(key, label, ParamKind::choice(options, default)).resettable()
}

/// A slider row over `range` with the effect's default.
fn range_row(effect: &str, key: &str, label: &'static str, range: (f64, f64), unit: Option<UnitKind>, decimals: u32) -> Param {
    let default = vectorcraft_effects::default_params(effect).and_then(|p| p.get(key).and_then(Value::as_f64)).unwrap_or(range.0);
    let row = Param::new(key, label, ParamKind::range(range.0, range.1, default, SliderScale::Linear)).decimals(decimals).resettable();
    match unit {
        Some(unit) => row.unit(unit),
        None => row,
    }
}

/// A Boolean row with the effect's default.
fn toggle_row(effect: &str, key: &str, label: &'static str) -> Param {
    let default = vectorcraft_effects::default_params(effect).and_then(|p| p.get(key).and_then(Value::as_bool)).unwrap_or(false);
    Param::new(key, label, ParamKind::bool(default)).resettable()
}

/// Map Art…, which shows the Map Art page. The 3D and Materials panel has no such button.
fn map_art_button(place: Place) -> Option<Param> {
    (place == Place::Dialog).then(|| {
        Param::custom("__mapArtOpen", "", |ui, fields, _| {
            let button = Button::new(tl!("Map Art…")).show(ui);
            if button.clicked() {
                fields.set(PAGE, MAP_PAGE);
            }
            button.response
        })
        .full_width()
    })
}

/// Extrude & Bevel (Classic)'s Object page: depth and cap, then the bevel: its shape (a custom one included), its
/// height and whether it is added around the shape or carved into it.
pub(crate) fn object_params(data: &Data, place: Place, effect: &str) -> Vec<Param> {
    let lengths = length_units(data.unit, data.bare_points);
    let shaped: Vec<&str> = options_of(effect, "bevel").into_iter().map(|(value, _)| value).filter(|v| *v != "none").collect();
    let mut rows = vec![
        Param::section(tl!("Object")),
        length_row(effect, "depth", tl!("Depth"), DEPTH_RANGE, lengths),
        cap_row(),
        Param::section(c3("Bevel")),
        bevel_row(data, CLASSIC_EXTRUDE, place),
        length_row(effect, "bevelHeight", tl!("Height"), CLASSIC_BEVEL_HEIGHT_RANGE, lengths).enabled_when_in("bevel", shaped.clone()),
        toggle_row(effect, "bevelInside", tl!("Bevel Inside")).enabled_when_in("bevel", shaped),
    ];
    rows.extend(map_art_button(place));
    rows
}

/// Revolve (Classic)'s angle, cap and offset, and the edge of the profile's bounds the axis is at.
pub(crate) fn revolve_params(data: &Data, place: Place, effect: &str) -> Vec<Param> {
    let mut rows = vec![
        Param::section(tl!("Object")),
        range_row(effect, "angle", tl!("Angle"), SWEEP_RANGE, Some(UnitKind::Degrees), 1),
        cap_row(),
        length_row(effect, "offset", tl!("Offset"), CLASSIC_OFFSET_RANGE, length_units(data.unit, data.bare_points)),
        choice_row(effect, "edge", tl!("Axis side")),
    ];
    rows.extend(map_art_button(place));
    rows
}

/// The surface, then for Diffuse and Plastic the lights, Ambient Light, the highlight (Plastic only, and not for
/// Rotate (Classic), which has no Plastic surface), Blend Steps, Shading Color and Preserve Spot Colors (unavailable
/// while Shading Color is Custom); Draw Hidden Faces last, for Extrude & Bevel (Classic) (Revolve (Classic) draws
/// every face, and Rotate (Classic)'s plane is seen from either side).
pub(crate) fn surface_params(data: &Data, fields: &DialogFields, place: Place, effect: &str) -> Vec<Param> {
    let options = if effect == CLASSIC_ROTATE { CLASSIC_ROTATE } else { CLASSIC_EXTRUDE };
    let lit = ["diffuse", "plastic"];
    let is_lit = fields.text("surface").is_some_and(|s| lit.contains(&s));
    let custom = fields.text("shadingColor") == Some("custom");
    let unlit_off = |row: Param| row.enabled_when_in("surface", lit);
    let percent = |key: &str, label: &'static str| place.lighting_row(range_row(effect, key, label, PERCENT_RANGE, Some(UnitKind::Percent), 1));
    let mut rows =
        vec![choice_row(options, "surface", tl!("Surface")), light_editor(data, place, true), unlit_off(percent("ambient", tl!("Ambient Light")))];
    if effect != CLASSIC_ROTATE {
        rows.push(percent("highlightIntensity", tl!("Highlight Intensity")).enabled_when("surface", "plastic"));
        rows.push(percent("highlightSize", tl!("Highlight Size")).enabled_when("surface", "plastic"));
    }
    rows.push(unlit_off(place.lighting_row(range_row(effect, "blendSteps", tl!("Blend Steps"), BLEND_STEPS_RANGE, None, 0))));
    rows.push(unlit_off(choice_row(options, "shadingColor", tl!("Shading Color"))));
    if custom {
        rows.push(shading_custom());
    }
    // One condition per row: while the surface is flat the row is off whatever the shading colour is.
    let spot = toggle_row(effect, "preserveSpotColors", tl!("Preserve Spot Colors"));
    let not_custom: Vec<&str> = options_of(options, "shadingColor").into_iter().map(|(v, _)| v).filter(|v| *v != "custom").collect();
    rows.push(if is_lit { spot.enabled_when_in("shadingColor", not_custom) } else { spot.enabled_when_in("shadingColor", Vec::<&str>::new()) });
    if effect == CLASSIC_EXTRUDE {
        rows.push(toggle_row(effect, "drawHiddenFaces", tl!("Draw Hidden Faces")));
    }
    rows
}

/// The stored custom shading color, whose text holds numbers of the working RGB space; black when it is missing or
/// malformed.
pub fn parse_shading_color(stored: Option<&str>) -> Color {
    stored.and_then(parse_rgb_hex).map_or(Color::BLACK, |c| Color::rgb(c.r, c.g, c.b))
}

/// The display color of the stored custom shading color ([`parse_shading_color`]).
pub fn shown_shading_color(stored: Option<&str>) -> Srgba {
    Srgba::from_rgb_array(row_color::shown(&parse_shading_color(stored)))
}

/// Whether the stored custom shading color shows as the display color `rgb`. A malformed one does not, although it shades
/// with black.
pub fn shading_shows_as(stored: &str, rgb: [f32; 3]) -> bool {
    parse_rgb_hex(stored).is_some() && row_color::same_color(shown_shading_color(Some(stored)).to_rgb_array(), rgb)
}

/// The custom shading color: a swatch button over the host's color picker. The swatch draws the rows' drawn color.
fn shading_custom() -> Param {
    Param::custom(SHADING_CUSTOM, tl!("Color"), |ui, fields, cx: &mut CustomContext| {
        let picked = row_color::take_picked(fields, SHADING_CUSTOM);
        if let Some(rgb) = picked.filter(|rgb| fields.text(SHADING_CUSTOM).is_none_or(|stored| !shading_shows_as(stored, *rgb))) {
            fields.set(SHADING_CUSTOM, row_color::stored_text(rgb));
        }
        let stored = fields.text(SHADING_CUSTOM);
        let color = shown_shading_color(stored);
        let fill = if fields.is_mixed(SHADING_CUSTOM) { Mixed::Mixed } else { Mixed::Same(color) };
        let swatch = Swatch::new(tl!("Color"), fill).drawn(cx.drawn_color(color)).show(ui);
        if swatch.clicked {
            let held = stored.and_then(parse_rgb_hex).map(|_| color.to_rgb_array());
            cx.pick_color(&row_color::ask_key(SHADING_CUSTOM, held), color);
        }
        swatch.response
    })
    .opens_with("#000000")
    .on_set(set_shading_custom)
}

/// Sets the custom shading color from outside its swatch on every page. It takes `#rrggbb` text in the working RGB
/// space or a display color as three numbers from 0 to 1. A `null` value removes the field and restores the default.
pub(crate) fn set_shading_custom(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    if value.is_null() {
        fields.remove(key);
        return Ok(());
    }
    if let Some(text) = value.as_str().filter(|text| parse_rgb_hex(text).is_some()) {
        fields.set(key, text);
        return Ok(());
    }
    if let Some([r, g, b]) = value.as_array().map(Vec::as_slice)
        && let [Some(r), Some(g), Some(b)] = [r, g, b].map(|v| v.as_f64().filter(|n| (0.0..=1.0).contains(n)))
    {
        fields.set(key, row_color::stored_text([r as f32, g as f32, b as f32]));
        return Ok(());
    }
    Err(format!("{}: it takes #rrggbb or three display sRGB numbers from 0 to 1", FieldRefusal::Rejects(&value).message(key)))
}

/// The dialog's maps, read as the effect reads them.
fn maps_of(fields: &DialogFields) -> Vec<SurfaceMap> {
    vectorcraft_effects::surface_maps(&json!({ MAP_ART: json_field(fields, MAP_ART) }))
}

/// The JSON a field holds, null when it has none.
fn json_field(fields: &DialogFields, key: &str) -> Value {
    match fields.get(key) {
        Some(FieldValue::Json(value)) => value.clone(),
        _ => Value::Null,
    }
}

/// Whether the dialog's maps lie around the whole side of Revolve (Classic), as those of a drawing saved before the parts
/// of its profile were numbered do.
pub fn whole_side(fields: &DialogFields) -> bool {
    fields.bool(MAP_RUNS).is_some_and(|runs| !vectorcraft_effects::maps_runs(&json!({ MAP_ART: json_field(fields, MAP_ART), MAP_RUNS: runs })))
}

/// The surface number Map Art shows, from 1.
fn surface_number(fields: &DialogFields) -> usize {
    fields.number(MAP_SURFACE).unwrap_or(1.0).round().max(1.0) as usize
}

/// The surface Map Art shows, from 1, among `count` surfaces.
fn shown_surface(fields: &DialogFields, count: usize) -> usize {
    surface_number(fields).min(count.max(1))
}

/// Whether a surface can take a map: with every map the object takes in use, one without a map cannot get one.
fn has_room(maps: &[SurfaceMap], has_map: bool) -> bool {
    has_map || maps.len() < MAX_MAPS
}

/// Writes `map` as surface `surface`'s map (none clears it) into the dialog's `mapArt`, and in the dialog of an effect
/// with `mapRuns` what the maps are placed on: a first map on the whole side, listed because the profile has too many
/// parts, stays around it when the profile gets fewer.
fn store_map(fields: &mut DialogFields, surface: usize, map: Option<&SurfaceMap>) {
    let on_side = maps_of(fields).is_empty() && fields.bool(MAP_WHOLE) == Some(true);
    let mut raw = json!({ MAP_ART: json_field(fields, MAP_ART) });
    if let Some(runs) = fields.bool(MAP_RUNS) {
        raw[MAP_RUNS] = json!(runs);
    }
    let next = vectorcraft_effects::with_surface_map(&raw, surface, map);
    fields.set(MAP_ART, FieldValue::Json(next.get(MAP_ART).cloned().unwrap_or_else(|| json!([]))));
    if let Some(runs) = next.get(MAP_RUNS).and_then(Value::as_bool) {
        fields.set(MAP_RUNS, runs && !on_side);
    }
}

/// A map with the defaults of a new one.
fn new_map(surface: usize, symbol: String) -> SurfaceMap {
    SurfaceMap { surface, symbol, x: 0.0, y: 0.0, scale_x: 100.0, scale_y: 100.0, rotation: 0.0 }
}

/// `v` rounded to `places` decimals and kept within `lo..=hi`.
fn round_clamp(v: f64, places: i32, lo: f64, hi: f64) -> f64 {
    let f = 10f64.powi(places);
    ((v * f).round() / f).clamp(lo, hi)
}

/// How far past an end of its range a map value may land, from the conversion of the end itself between units.
const UNIT_SLACK: f64 = 1e-6;

/// The values the map row `key` takes; `None` for a key that is no number row of [`MAP_KEYS`].
fn map_range(key: &str) -> Option<(f64, f64)> {
    match key {
        "mapX" | "mapY" => Some((-GRAPHIC_MAX_OFFSET, GRAPHIC_MAX_OFFSET)),
        "mapScaleX" | "mapScaleY" => Some(GRAPHIC_SCALE_RANGE),
        "mapRotation" => Some((-360.0, 360.0)),
        _ => None,
    }
}

/// Sets the maps, or whether they are placed on every listed surface, from outside the rows. The maps are a list the
/// effect takes: at most [`MAX_MAPS`], one for a surface.
fn set_maps(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    match key {
        MAP_RUNS => set_flag(fields, key, &value),
        MAP_ART => {
            let maps = json!({ MAP_ART: value });
            vectorcraft_effects::validate_map_art(fields.text("__effect").unwrap_or_default(), &maps)?;
            fields.set(key, FieldValue::Json(value));
            Ok(())
        }
        _ => Err(FieldRefusal::Unknown.message(key)),
    }
}

/// What a map row or the symbol select sets: the one place a typed value reaches `mapArt`. A number outside its row's
/// range is refused.
fn set_map_value(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
    let surface = surface_number(fields);
    let maps = maps_of(fields);
    let old = maps.iter().find(|m| m.surface == surface).cloned();
    let edited = if key == MAP_SYMBOL {
        match value.as_str().filter(|s| !s.is_empty()) {
            None => None,
            Some(name) if has_room(&maps, old.is_some()) => {
                Some(old.map_or_else(|| new_map(surface, name.to_string()), |m| SurfaceMap { symbol: name.to_string(), ..m }))
            }
            Some(_) => return Err("every map is in use".into()),
        }
    } else {
        let mut m = old.ok_or("the surface has no map")?;
        let range = map_range(key).ok_or_else(|| FieldRefusal::Unknown.message(key))?;
        let n = value.as_f64().filter(|n| (range.0 - UNIT_SLACK..=range.1 + UNIT_SLACK).contains(n));
        let n = n.ok_or_else(|| outside(key, &value, range))?.clamp(range.0, range.1);
        match key {
            // X and Y arrive in points converted from the document's unit: rounding them would move a typed 10 mm.
            "mapX" => m.x = n,
            "mapY" => m.y = n,
            "mapScaleX" => m.scale_x = round_clamp(n, 2, range.0, range.1),
            "mapScaleY" => m.scale_y = round_clamp(n, 2, range.0, range.1),
            _ => m.rotation = n,
        }
        Some(m)
    };
    store_map(fields, surface, edited.as_ref());
    Ok(())
}

/// A step button of the surface navigator.
fn step(ui: &mut Ui, icon: &'static str, tip: &'static str, enabled: bool) -> bool {
    IconButton::new(craft::behavior::IconId::new(icon)).label(tip).tooltip(tip).enabled(enabled).show(ui).clicked()
}

/// The surface navigator: first, previous, the number, next, last, and "Hidden" for a surface the viewer cannot see.
fn navigator(count: usize, seen: Vec<bool>) -> Param {
    Param::custom(MAP_SURFACE, tl!("Surface"), move |ui, fields, _| {
        let current = shown_surface(fields, count);
        let mut next = None;
        let row = Row::new().show(ui, |ui, _| {
            // The row's body may run more than once in a pass: the last run's step applies.
            next = None;
            for (icon, tip, target, enabled) in [
                ("chevrons_left", tl!("First Surface"), 1, current > 1),
                ("chevron_left", tl!("Previous Surface"), current.saturating_sub(1), current > 1),
            ] {
                if step(ui, icon, tip, enabled) {
                    next = Some(target);
                }
            }
            let mut typed = Some(current as f64);
            NumberField::new(tl!("Surface"), Bind::bound(&mut typed)).range(1.0..=count as f64).unit(format!("/ {count}")).show(ui);
            if let Some(n) = typed.filter(|n| n.is_finite()).map(|n| n.round() as usize).filter(|n| *n != current) {
                next = Some(n);
            }
            for (icon, tip, target, enabled) in [
                ("chevron_right", tl!("Next Surface"), current + 1, current < count),
                ("chevrons_right", tl!("Last Surface"), count, current < count),
            ] {
                if step(ui, icon, tip, enabled) {
                    next = Some(target);
                }
            }
            if !seen.get(current - 1).copied().unwrap_or(true) {
                Text::new(tl!("Hidden")).show(ui);
            }
        });
        let shown = next.map_or(current, |n| n.clamp(1, count));
        if fields.number(MAP_SURFACE) != Some(shown as f64) {
            fields.set(MAP_SURFACE, shown as f64);
        }
        row.output
    })
}

/// What the flat view needs of the surface and the art, owned by its row.
#[derive(Clone)]
struct Flat {
    width: f64,
    height: f64,
    visible: bool,
    /// The art's bounds at its own size.
    art: Option<Rect>,
    doc: Option<std::sync::Arc<vectorcraft_doc::Document>>,
    revision: u64,
}

/// The art's box at 100 %, centred on the surface's centre, which is the flat view's origin.
fn art_rect(art: (f64, f64)) -> Rect {
    Rect::from_center_size(Point::ZERO, Size::new(art.0, art.1))
}

/// The box `map` puts the art in on the flat surface: its scales and turn about the centre, moved by the offset.
/// `Parts::angle` runs clockwise on the screen and the map's rotation counterclockwise.
fn map_box(map: &SurfaceMap, rect: Rect) -> BoxState {
    let parts = Parts::new(map.scale_x / 100.0, map.scale_y / 100.0, -map.rotation, 0.0, 0.0);
    BoxState::from_rect(rect).with_parts(rect, 0.0, parts).moved(Vec2::new(map.x, map.y))
}

/// `base` with the numbers `state` stands for, each kept to its clamp.
fn map_of_box(state: &BoxState, rect: Rect, base: &SurfaceMap) -> SurfaceMap {
    let parts = state.parts(rect, 0.0);
    let centre = state.quad[0].midpoint(state.quad[2]);
    let (lo, hi) = GRAPHIC_SCALE_RANGE;
    SurfaceMap {
        x: round_clamp(centre.x, 2, -GRAPHIC_MAX_OFFSET, GRAPHIC_MAX_OFFSET),
        y: round_clamp(centre.y, 2, -GRAPHIC_MAX_OFFSET, GRAPHIC_MAX_OFFSET),
        scale_x: round_clamp(parts.w * 100.0, 2, lo, hi),
        scale_y: round_clamp(parts.h * 100.0, 2, lo, hi),
        rotation: round_clamp((-parts.angle + 180.0).rem_euclid(360.0) - 180.0, 1, -180.0, 180.0),
        ..base.clone()
    }
}

/// The page's maps (`current`) after a drag of `surface`'s box is canceled. While only the drag has written the maps
/// since the press (`untouched`) and the surface's symbol is the one the press found, they are the maps the press found
/// (`at_press`) as they were stored, keys and order included. Otherwise `current` gets only `surface`'s entry back as
/// the press found it, with a symbol changed since the press kept.
fn restored_maps(current: &Value, at_press: &Value, surface: usize, untouched: bool) -> Value {
    // The entry the maps read for the surface: the first one that parses with its number.
    let of_surface = |entry: &&Value| SurfaceMap::from_value(entry).is_ok_and(|m| m.surface == surface);
    let pressed = at_press.as_array().and_then(|list| list.iter().find(of_surface));
    let list = current.as_array().map(Vec::as_slice).unwrap_or_default();
    let index = list.iter().position(|entry| of_surface(&entry));
    let changed_symbol = index.zip(pressed).and_then(|(i, entry)| {
        let symbol = &list[i]["symbol"];
        (symbol != &entry["symbol"]).then_some(symbol)
    });
    if untouched && changed_symbol.is_none() {
        return at_press.clone();
    }
    let mut list = list.to_vec();
    match (index, pressed.cloned()) {
        (Some(i), Some(mut entry)) => {
            if let Some(symbol) = changed_symbol {
                entry["symbol"] = symbol.clone();
            }
            list[i] = entry;
        }
        (Some(i), None) => {
            list.remove(i);
        }
        (None, Some(entry)) => list.push(entry),
        (None, None) => {}
    }
    Value::Array(list)
}

/// The map a box edit leaves, or none while the box is still the one `map` drew (`drawn`), so a frame without an edit
/// keeps the map's numbers exactly as typed.
fn map_after_edit(state: &BoxState, drawn: &BoxState, rect: Rect, map: &SurfaceMap) -> Option<SurfaceMap> {
    (state != drawn).then(|| map_of_box(state, rect, map)).filter(|moved| moved != map)
}

/// The temporary memory key of the flat view's [`HeldBox`], with the surface's number.
const HELD_BOX: &str = "vectorcraft.mapArt.heldBox";

/// The box of a running press in the flat view, the map it left and the art's box it was measured on. While the
/// stored map is still that map, the view shows this box: one rebuilt from the map's rounded numbers would differ from
/// the box's last proposal, which ends the drag as an outside change.
#[derive(Clone)]
struct HeldBox {
    map: SurfaceMap,
    /// The page's maps as the drag last wrote them.
    maps: Value,
    /// Whether only the drag has written the page's maps since the press.
    untouched: bool,
    rect: Rect,
    state: BoxState,
}

/// The id of Map Art's Done, in the footer as Reset all is on the other pages.
pub const MAP_DONE: &str = "mapDone";

/// Map Art's Done, in the footer so it stays in view however long the page; none on the other pages.
pub fn map_done_button(fields: &DialogFields) -> Option<(String, FooterButton)> {
    (fields.text(PAGE) == Some(MAP_PAGE)).then(|| (MAP_DONE.to_owned(), FooterButton::new(tl!("Done"), DialogRole::Other).stays_open(true)))
}

/// Done's press: back to the effect's first page.
pub fn map_done(dialog: &mut HostedParamDialog, effect: &str) {
    dialog.set_field(PAGE, FieldValue::from(if effect == CLASSIC_ROTATE { "rotation" } else { "object" }));
    dialog.clear_field(MAP_SPLIT);
}

/// The surface laid out flat, as large as fits the row, in a light gray when the viewer sees it and a dark gray when
/// it is hidden, with the box of the mapped art on it: a free transform box that moves, scales and turns the art.
fn flat_view(ui: &mut Ui, fields: &mut DialogFields, flat: &Flat) -> Response {
    let surface = surface_number(fields);
    let map = maps_of(fields).into_iter().find(|m| m.surface == surface);
    let tokens = Env::of(ui).tokens.clone();
    // While the dialog measures its rows, the room offered is the widest the dialog may be: the view asks for its
    // least width there, and fills the row once the dialog has its size.
    let offered = if craft::ui::runtime::measure::active(ui.ctx()) { 0.0 } else { ui.available_width() };
    let size = vec2(offered.max(tokens.size.plot.width), tokens.size.plot.height);
    let (room, response) = ui.allocate_exact_size(size, Sense::hover());
    let (width, height) = (flat.width.max(1e-6), flat.height.max(1e-6));
    let margin = f64::from(tokens.space.gap.item) * 2.0;
    let zoom = ((f64::from(room.width()) - margin) / width).min((f64::from(room.height()) - margin) / height).max(1e-6);
    let view = CanvasView::new(room, Point::ZERO, zoom);
    let rect = flat.art.map(|art| art_rect((art.width(), art.height())));
    let mut edited = map.clone();
    // The page's maps as a press finds them, which a canceled drag puts back as they were.
    let stored = json_field(fields, MAP_ART);
    let mut restored = None;
    Canvas::new(tl!("Surface")).view(view).show_at(ui, room, |ui, body| {
        let corner = |x: f64, y: f64| view.to_screen(Point::new(x, y));
        let page = egui::Rect::from_two_pos(corner(-width / 2.0, -height / 2.0), corner(width / 2.0, height / 2.0));
        let fill = if flat.visible { SHADE_LIGHT } else { SHADE_DARK };
        if let Some(space) = canvas_space(&body.env) {
            space.paint_picture(ui.ctx(), vec![egui::Shape::rect_filled(page, 0.0, fill)]);
        }
        let (Some(m), Some(rect)) = (map.as_ref(), rect) else { return };
        let held_id = egui::Id::unique((HELD_BOX, surface));
        let held = ui.data(|d| d.get_temp::<HeldBox>(held_id));
        let mut state = held.as_ref().filter(|held| held.map == *m && held.rect == rect).map_or_else(|| map_box(m, rect), |held| held.state);
        let drawn = state;
        if m.rotation.abs() < 0.01
            && let (Some(doc), Some(art)) = (flat.doc.as_ref(), flat.art)
        {
            let keys = crate::panels::symbols::document_symbols(doc, flat.revision);
            let quad = map_box(m, rect).quad;
            let at = egui::Rect::from_two_pos(view.to_screen(quad[0]), view.to_screen(quad[2]));
            let paint = |cx: &ContentPainterCx<'_>, rect: egui::Rect| crate::panels::symbols::paint_symbol_art(cx, rect, doc, &keys, &m.symbol, art);
            // Decorative: the Art box below is the surface's accessible control.
            let picture = Picture::painter("", ThumbAspect::SQUARE, paint).show_at(ui, at);
            crate::graphics::note_drawing(ui.ctx(), picture.id);
        }
        let rules = BoxRules::default().with_scale(ScaleRule::Free).with_aspect_linked(false).with_allow(BoxAllow::new(true, false, false));
        let output = TransformBox::new(tl!("Art box"), Bind::bound(&mut state), rect, 0.0)
            .rules(rules)
            .reference_point(false)
            .rotate_zone(RotateZone::border(18.0))
            .press_data(stored.clone())
            .show_at(ui, body.rect);
        // A drag canceled with a restore (Escape while held), or one released with the box where the press found it,
        // puts back the maps the press found, as they were stored, rather than the rounded numbers of the box.
        let restores = output.edit.events.cancel_reason().is_some_and(|reason| !reason.document_moved());
        let commits_press_box = output.edit.events.committed().is_some_and(|committed| {
            output.press_state.as_ref().is_some_and(|pressed| pressed == committed || map_of_box(pressed, rect, m) == map_of_box(committed, rect, m))
        });
        if let Some(at_press) = output.press_data::<Value>().filter(|_| restores || commits_press_box) {
            let untouched = held.as_ref().map_or_else(|| stored == at_press, |held| held.untouched && held.maps == stored);
            restored = Some((at_press, untouched));
        } else if let Some(moved) = map_after_edit(&state, &drawn, rect, m) {
            edited = Some(moved);
        }
        // While the press holds a part and its edit has not ended, the next pass shows the box the drag left rather
        // than one rebuilt from the rounded map, so the box's value is the one it proposed and the drag runs on to its
        // release, past a limit of the map too. A pass that only measures the dialog sees no press, and leaves the
        // held box as it is.
        let next = edited.clone().filter(|_| output.press_state.is_some() && output.held.is_some() && output.edit.events.ended().is_none());
        if !craft::ui::runtime::measure::active(ui.ctx()) {
            ui.data_mut(|d| match next {
                Some(map) => {
                    let untouched = held.as_ref().map_or_else(
                        || output.press_data::<Value>().is_none_or(|at_press| stored == at_press),
                        |held| held.untouched && held.maps == stored,
                    );
                    let maps = if map == *m {
                        held.as_ref().map(|held| held.maps.clone()).or_else(|| output.press_data::<Value>()).unwrap_or_else(|| stored.clone())
                    } else {
                        vectorcraft_effects::with_surface_map(&json!({ MAP_ART: stored }), surface, Some(&map))
                            .get(MAP_ART)
                            .cloned()
                            .unwrap_or_else(|| json!([]))
                    };
                    d.insert_temp(held_id, HeldBox { map, maps, untouched, rect, state });
                }
                None => d.remove::<HeldBox>(held_id),
            });
        }
    });
    if let Some((at_press, untouched)) = restored {
        let maps = restored_maps(&stored, &at_press, surface, untouched);
        if maps != stored {
            fields.set(MAP_ART, FieldValue::Json(maps));
        }
    } else if edited != map {
        store_map(fields, surface, edited.as_ref());
    }
    response
}

/// Scale to Fit, Clear and Clear All.
fn map_actions(flat_surface: Option<(Flat, bool)>, any_map: bool) -> Param {
    Param::custom("__mapActions", "", move |ui, fields, _| {
        let surface = surface_number(fields);
        let map = maps_of(fields).into_iter().find(|m| m.surface == surface);
        // The row's body may run more than once in a pass: it reports the presses, which apply after it.
        let (mut fit, mut clear, mut clear_all) = (false, false, false);
        let row = Row::new().show(ui, |ui, _| {
            if let Some((flat, has_map)) = &flat_surface {
                fit = Button::new(tl!("Scale to Fit")).enabled(*has_map && flat.art.is_some()).show(ui).clicked();
                clear = Button::new(tl!("Clear")).enabled(*has_map).show(ui).clicked();
            }
            clear_all = Button::new(tl!("Clear All")).enabled(any_map).show(ui).clicked();
        });
        if fit
            && let (Some(m), Some((flat, _))) = (map.as_ref(), &flat_surface)
            && let Some(art) = flat.art
        {
            let (scale_x, scale_y) = m.fitting_scales(art, (flat.width, flat.height)).unwrap_or((m.scale_x, m.scale_y));
            store_map(fields, surface, Some(&SurfaceMap { x: 0.0, y: 0.0, scale_x, scale_y, ..m.clone() }));
        }
        if clear {
            store_map(fields, surface, None);
        }
        if clear_all {
            fields.set(MAP_ART, FieldValue::Json(json!([])));
        }
        row.output
    })
    .full_width()
    // The page's maps: automation sets them whole, as the rows above edit them one surface at a time.
    .companions([MAP_ART, MAP_RUNS])
    .on_set(set_maps)
}

/// Why Revolve (Classic) lists its whole side as one surface: the profile has too many parts, or the maps are of a
/// drawing saved before the parts were numbered, which Split changes.
fn whole_side_rows(fields: &DialogFields) -> Vec<Param> {
    let note = |text: String| Param::read_only_text("__mapWholeSide", "", text).full_width();
    if !whole_side(fields) {
        return vec![note(crate::i18n::message(crate::i18n::current(), SIDE_STAYS_WHOLE))];
    }
    let text = match fields.text(MAP_SPLIT) {
        Some(refused) => crate::i18n::message(crate::i18n::current(), refused),
        None => tl!(
            "The art is mapped around the whole side. Split the side to give each part of the profile its own surface. The art can look different after the split."
        )
        .to_owned(),
    };
    let split = Param::custom(MAP_SPLIT, "", |ui, fields, _| {
        let button = Button::new(tl!("Split into Surfaces")).show(ui);
        if button.clicked() {
            fields.set(MAP_SPLIT, true);
        }
        button.response
    });
    vec![note(text), split.full_width()]
}

/// Map Art: the surface (first, previous, its number, next, last, and whether the viewer sees it), the symbol mapped
/// onto it, the surface laid out flat with the art's box to move, scale and rotate, the same values as numbers, Scale
/// to Fit, Clear, Clear All, Shade Artwork and Invisible Geometry. While Revolve (Classic) lists its whole side as one
/// surface, a note says why, with Split where the side can be split ([`whole_side_rows`]). The rows edit the effect's
/// `mapArt`, `mapRuns`, `mapShade` and `mapInvisible`, which the dialog previews and applies with its other settings; the
/// footer's Done ([`map_done_button`]) goes back to the effect's first page. The number rows list only while the shown
/// surface has a map. While the document lists no symbol, a line under the Symbol select says how to add one.
pub(crate) fn map_art_params(data: &Data, fields: &DialogFields, effect: &str) -> Vec<Param> {
    if !vectorcraft_effects::takes_map_art(effect) {
        return Vec::new();
    }
    let maps = maps_of(fields);
    if let Some(why) = &data.surface_error {
        let note = crate::i18n::message(crate::i18n::current(), why);
        let mut rows = vec![Param::read_only_text("__mapSurfaceError", "", note).full_width()];
        if !maps.is_empty() {
            rows.push(map_actions(None, true));
        }
        return rows;
    }
    let mut rows = Vec::new();
    let Some(listed) = data.surfaces.as_ref().filter(|s| !s.is_empty()) else {
        if !maps.is_empty() {
            rows.push(map_actions(None, true));
        }
        return rows;
    };
    let count = listed.len();
    let current = shown_surface(fields, count);
    let Some(surface) = listed.get(current - 1) else { return rows };
    rows.push(navigator(count, listed.iter().map(|s| s.visible).collect()));
    if surface.kind == SurfaceKind::Side {
        rows.extend(whole_side_rows(fields));
    }
    let map = maps.iter().find(|m| m.surface == current).cloned();
    let names: Vec<String> = data.doc.as_ref().map(|d| d.listed_symbols().map(|s| s.name.clone()).collect()).unwrap_or_default();
    if has_room(&maps, map.is_some()) {
        let hint = names.is_empty().then(|| tl!("Add artwork to the Symbols panel to map it here."));
        let entries: Vec<Entry<String>> =
            std::iter::once(Entry::new(String::new(), tl!("None"))).chain(names.into_iter().map(|n| Entry::new(n.clone(), n))).collect();
        let shown = map.as_ref().map(|m| m.symbol.clone()).unwrap_or_default();
        // A custom row, so a pick and automation both write the map through `set_map_value`.
        let symbol = Param::custom(MAP_SYMBOL, tl!("Symbol"), move |ui, fields, _| {
            let mut picked = None;
            let mut select = |ui: &mut Ui| {
                let select = Select::new(tl!("Symbol"), Bind::given(shown.clone()), &entries).id_salt(MAP_SYMBOL);
                // A screen reader reads the line under the select as its description.
                let edit = select.described_by(|_| hint.map(Label::from)).show(ui);
                picked = edit.events.committed().cloned();
                edit.response
            };
            let response = match hint {
                Some(hint) => {
                    let row = Stack::new().fill_width().show(ui, |ui, _| {
                        select(ui);
                        Help::Text(hint.into()).text().show(ui);
                    });
                    row.output
                }
                None => select(ui),
            };
            if let Some(name) = picked {
                // The select lists only what the map takes: a refusal cannot come from it.
                let _ = set_map_value(fields, MAP_SYMBOL, json!(name));
            }
            response
        });
        rows.push(symbol.on_set(set_map_value));
    } else {
        rows.push(Param::read_only_text(MAP_SYMBOL, tl!("Symbol"), tl!("None")));
    }
    let art = map.as_ref().and_then(|m| data.doc.as_ref().and_then(|d| vectorcraft_effects::graphic_bounds(d, &m.symbol)));
    let flat = Flat { width: surface.width, height: surface.height, visible: surface.visible, art, doc: data.doc.clone(), revision: data.revision };
    let flat_row = flat.clone();
    rows.push(Param::custom("__mapFlat", "", move |ui, fields, _| flat_view(ui, fields, &flat_row)).full_width());
    if let Some(m) = &map {
        let lengths = length_units(data.unit, data.bare_points);
        let values = [m.x, m.y, m.scale_x, m.scale_y, m.rotation];
        let labels = ["X", "Y", tl!("Horizontal Scale"), tl!("Vertical Scale"), tl!("Rotation")];
        let bounds = MAP_KEYS.map(|key| map_range(key).unwrap_or_default());
        let x_track = surface.width.clamp(1.0, GRAPHIC_MAX_OFFSET);
        let y_track = surface.height.clamp(1.0, GRAPHIC_MAX_OFFSET);
        let tracks = [(-x_track, x_track), (-y_track, y_track), (GRAPHIC_SCALE_RANGE.0, 400.0), (GRAPHIC_SCALE_RANGE.0, 400.0), bounds[4]];
        // X and Y are lengths in points; the scales are shares and the rotation an angle.
        let kinds = [None, None, Some(UnitKind::Percent), Some(UnitKind::Percent), Some(UnitKind::Degrees)];
        for i in 0..MAP_KEYS.len() {
            let (min, max) = tracks[i];
            let row = Param::new(MAP_KEYS[i], labels[i], ParamKind::range(min, max, values[i], SliderScale::Linear))
                .numeric_range(bounds[i].0..=bounds[i].1)
                .on_set(set_map_value);
            rows.push(match kinds[i] {
                Some(kind) => row.decimals(2).unit(kind),
                None => as_length(row, lengths),
            });
        }
    }
    rows.push(map_actions(Some((flat, map.is_some())), !maps.is_empty()));
    rows.push(toggle_row(effect, MAP_SHADE, tl!("Shade Artwork")));
    rows.push(toggle_row(effect, MAP_INVISIBLE, tl!("Invisible Geometry")));
    rows
}

/// While Map Art is shown with Preview on, the surface it shows, outlined in red on the artboard.
pub(crate) fn show_outline(app: &mut VectorcraftApp, ui: &mut Ui, space: &CanvasSpace) {
    let Some(surfaces) = app.shown_three_d_surfaces() else { return };
    let Some(current) = with_fields(app, |dialog| {
        let fields = dialog.fields();
        (fields.text(PAGE) == Some(MAP_PAGE) && dialog.is_previewing()).then(|| shown_surface(fields, surfaces.len()))
    })
    .flatten() else {
        return;
    };
    let Some(surface) = surfaces.get(current.saturating_sub(1)) else { return };
    let mut path = BezPath::new();
    for [a, b] in &surface.outline {
        path.move_to((a.x, a.y));
        path.line_to((b.x, b.y));
    }
    let paths = [path];
    SelectionOutline::solid(tl!("Map Art surface"), &paths).color(DataColor::new(Color32::RED)).show_at(ui, space.view.rect);
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::{BoxState, Data, DialogFields, Param, Rect, SurfaceMap, Value};

    /// `MAP_PAGE` of this module.
    pub const MAP_PAGE: &str = super::MAP_PAGE;

    /// `MAP_SYMBOL` of this module.
    pub const MAP_SYMBOL: &str = super::MAP_SYMBOL;

    /// `PAGE` of this module.
    pub const PAGE: &str = super::PAGE;

    /// `art_rect` of this module.
    pub fn art_rect(art: (f64, f64)) -> Rect {
        super::art_rect(art)
    }

    /// `json_field` of this module.
    pub fn json_field(fields: &DialogFields, key: &str) -> Value {
        super::json_field(fields, key)
    }

    /// `map_art_params` of this module.
    pub fn map_art_params(data: &Data, fields: &DialogFields, effect: &str) -> Vec<Param> {
        super::map_art_params(data, fields, effect)
    }

    /// `map_after_edit` of this module.
    pub fn map_after_edit(state: &BoxState, drawn: &BoxState, rect: Rect, map: &SurfaceMap) -> Option<SurfaceMap> {
        super::map_after_edit(state, drawn, rect, map)
    }

    /// `map_box` of this module.
    pub fn map_box(map: &SurfaceMap, rect: Rect) -> BoxState {
        super::map_box(map, rect)
    }

    /// `map_of_box` of this module.
    pub fn map_of_box(state: &BoxState, rect: Rect, base: &SurfaceMap) -> SurfaceMap {
        super::map_of_box(state, rect, base)
    }

    /// `maps_of` of this module.
    pub fn maps_of(fields: &DialogFields) -> Vec<SurfaceMap> {
        super::maps_of(fields)
    }

    /// `restored_maps` of this module.
    pub fn restored_maps(current: &Value, at_press: &Value, surface: usize, untouched: bool) -> Value {
        super::restored_maps(current, at_press, surface, untouched)
    }

    /// `set_map_value` of this module.
    pub fn set_map_value(fields: &mut DialogFields, key: &str, value: Value) -> Result<(), String> {
        super::set_map_value(fields, key, value)
    }

    /// `store_map` of this module.
    pub fn store_map(fields: &mut DialogFields, surface: usize, map: Option<&SurfaceMap>) {
        super::store_map(fields, surface, map)
    }
}
