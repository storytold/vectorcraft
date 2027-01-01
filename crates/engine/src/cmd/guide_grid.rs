//! Guide grids: ruler guides at the sides of columns and rows inside margins (`guide.grid`), and the
//! presets of their settings (`guide.gridPresets.*`).

mod layout;

pub use layout::{Align, Cells, GuideGrid, MAX_CELLS, MAX_UNITS};

use std::collections::HashSet;

use craft_geom::Rect;
use layout::SAME_PLACE;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use vectorcraft_doc::{Document, Guide};
use vectorcraft_tools::distort::perspective::define::place_of_name;

use super::object::choice;
use super::panelcmds::artboard_at;
use super::pathops::length_given;
use super::{CommandSpec, always, bad, cmd, has_doc, index_opt, switch_or};
use crate::sanity::rect_in_range;
use crate::{DocState, Result, Session};

/// The command that adds the guides.
pub const COMMAND: &str = "guide.grid";
/// The longest preset name, in bytes.
const MAX_NAME_BYTES: usize = 4000;
/// The error for replacing guides while View › Guides › Lock Guides is on.
pub const LOCKED: &str = "the guides are locked: turn off Lock Guides to replace them";

/// The params that are settings of the grid: what a preset keeps.
const SETTINGS: [&str; 14] = [
    "columns",
    "columnWidth",
    "columnGutter",
    "alignColumns",
    "rows",
    "rowHeight",
    "rowGutter",
    "alignRows",
    "marginTop",
    "marginLeft",
    "marginBottom",
    "marginRight",
    "gridUnits",
    "gutterUnits",
];
/// The values of `alignColumns` and `alignRows`, in the order of [`ALIGNS`].
const ALIGN_COLUMNS: [&str; 3] = ["left", "center", "right"];
const ALIGN_ROWS: [&str; 3] = ["top", "center", "bottom"];
const ALIGNS: [Align; 3] = [Align::Start, Align::Center, Align::End];

pub(super) fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "guide.grid",
            "Guide Grid",
            ["View", "Guides"],
            None,
            "{area?: artboard|selection (default artboard; selection: the bounds of the selected art, as Fit to Selected Art measures them), artboard?: index (0-based whole number; default the active artboard, which the journal then records for a replay; ignored for a selection grid on the canvas), scope?: artboard|canvas (whether the guides belong to that artboard or run across the canvas; default artboard for an artboard's grid, canvas for the selection's), columns?: 0..500, columnWidth?: pt at least 0.001, columnGutter?: pt ≥ 0 (default 0), alignColumns?: left|center|right (default left), rows?: 0..500, rowHeight?: pt at least 0.001, rowGutter?: pt ≥ 0 (default 0), alignRows?: top|center|bottom (default top), marginTop?: pt ≥ 0 (default 0), marginLeft?: pt ≥ 0 (default 0), marginBottom?: pt ≥ 0 (default 0), marginRight?: pt ≥ 0 (default 0), gridUnits?: 1..10000, gutterUnits?: 0..gridUnits (default 0), replace?: false} add ruler guides at the margins and at both sides of each column and row, as one undo step. `columns` alone makes that many equal columns between the margins, `columnWidth` alone as many whole columns of that width as fit (an error when more than 500 do), and both together exactly that many of that width; columns with a width are placed by `alignColumns`. With neither, or `columns` 0, there are only the guides at the margins. Rows work the same way. `gridUnits` divides the width, and separately the height, between the margins into that many parts and makes each gutter `gutterUnits` of them; it goes with `columns` and `rows`, not with sizes or gutter lengths. A shown guide at the same position and with the same scope (the same artboard or the canvas) is not added again. `replace: true` first deletes the other shown, unlocked ruler guides of the same scope (that artboard's, or the canvas's), and is an error while Lock Guides is on. New guides go on the current layer. It is an error when the margins leave no room and when the columns or rows do not fit. A run that changes nothing makes no undo step → {added, removed, columns, rows}",
            has_doc,
            guide_grid
        ),
        cmd!(
            query "guide.gridPresets.list",
            "Guide Grid Presets",
            [],
            None,
            "{} → {presets: [{name, builtIn, settings: {the preset's settings as guide.grid takes them}}]} the built-in presets first, then the valid saved presets",
            always,
            presets_list
        ),
        cmd!(
            query "guide.gridPresets.save",
            "Save Guide Grid Preset",
            [],
            None,
            "{name, newName?: rename it, columns?, columnWidth?, columnGutter?, alignColumns?, rows?, rowHeight?, rowGutter?, alignRows?, marginTop?, marginLeft?, marginBottom?, marginRight?, gridUnits?, gutterUnits? (as guide.grid takes them)} save the settings given as a preset, all of them in place of those of a saved preset `name`. Without settings a saved preset keeps its own, and `newName` renames it; a new preset needs at least one. Built-in presets are protected → {name, created}",
            always,
            presets_save
        ),
        cmd!(
            query "guide.gridPresets.delete",
            "Delete Guide Grid Preset",
            [],
            None,
            "{name} delete a saved preset (built-in ones stay) → {deleted: name}",
            always,
            presets_delete
        ),
    ]
}

/// A named guide grid configuration. The area, scope, and replacement choice are set per run.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GuideGridPreset {
    /// The name shown in the preset list.
    pub name: String,
    /// The column, row, gutter, and margin settings.
    #[serde(flatten)]
    pub grid: GuideGrid,
}

/// The parts the Gerstner grids divide an area into, and those of each gutter: 58 less the gutters
/// divides evenly by two to six columns.
const GERSTNER: (usize, usize) = (58, 2);

/// A built-in preset: a name, how many columns and rows, and the grid and gutter units.
type BuiltIn = (&'static str, usize, usize, Option<(usize, usize)>);

/// The presets every session has.
const BUILT_IN: [BuiltIn; 9] = [
    ("Rule of Thirds", 3, 3, None),
    ("2 Columns", 2, 0, None),
    ("3 Columns", 3, 0, None),
    ("12 Columns", 12, 0, None),
    ("Gerstner Grid 2×2", 2, 2, Some(GERSTNER)),
    ("Gerstner Grid 3×3", 3, 3, Some(GERSTNER)),
    ("Gerstner Grid 4×4", 4, 4, Some(GERSTNER)),
    ("Gerstner Grid 5×5", 5, 5, Some(GERSTNER)),
    ("Gerstner Grid 6×6", 6, 6, Some(GERSTNER)),
];
/// The gutter of the built-in column presets, in points.
const COLUMN_GUTTER: f64 = 12.0;

fn built_in() -> impl Iterator<Item = GuideGridPreset> {
    BUILT_IN.iter().map(|&(name, columns, rows, units)| {
        let gutter = if units.is_none() && rows == 0 { COLUMN_GUTTER } else { 0.0 };
        let grid = GuideGrid {
            columns: Cells { count: Some(columns), gutter, ..Cells::default() },
            rows: Cells { count: Some(rows), ..Cells::default() },
            grid_units: units.map(|(grid, _)| grid),
            gutter_units: units.map(|(_, gutter)| gutter),
            ..GuideGrid::default()
        };
        GuideGridPreset { name: name.into(), grid }
    })
}

/// Whether `name` is a built-in preset's, in any case.
pub fn is_builtin(name: &str) -> bool {
    place_of_name(BUILT_IN.iter().map(|b| b.0), name.trim()).is_some()
}

impl Session {
    /// The built-in presets, followed by the saved presets with a name that can be saved and
    /// settings that pass [`GuideGrid::check`].
    pub fn guide_grid_presets(&self) -> Vec<GuideGridPreset> {
        built_in().chain(self.valid_saved_guide_grids().cloned()).collect()
    }

    /// Whether a listed preset has the name `name`, in any case.
    pub fn has_guide_grid_preset(&self, name: &str) -> bool {
        is_builtin(name) || place_of_name(self.valid_saved_guide_grids().map(|p| p.name.as_str()), name.trim()).is_some()
    }

    /// The saved presets that can be listed.
    fn valid_saved_guide_grids(&self) -> impl Iterator<Item = &GuideGridPreset> + Clone {
        self.prefs.guide_grid_presets.iter().filter(|p| check_name(&p.name, "name").is_ok() && p.grid.check().is_ok())
    }

    /// The index of the saved preset `name`: an exact match first, then one in any case.
    fn saved_guide_grid(&self, name: &str) -> Option<usize> {
        place_of_name(self.prefs.guide_grid_presets.iter().map(|p| p.name.as_str()), name.trim())
    }
}

impl GuideGrid {
    /// The settings as `guide.grid` takes them.
    pub fn params(&self) -> Map<String, Value> {
        let mut out = Map::new();
        let mut set = |key: &str, v: Option<Value>| {
            if let Some(v) = v {
                out.insert(key.into(), v);
            }
        };
        for (cells, [count, size, gutter, align], names) in [
            (self.columns, ["columns", "columnWidth", "columnGutter", "alignColumns"], ALIGN_COLUMNS),
            (self.rows, ["rows", "rowHeight", "rowGutter", "alignRows"], ALIGN_ROWS),
        ] {
            set(count, cells.count.map(|n| json!(n)));
            set(size, cells.size.map(|v| json!(v)));
            // The units set the gutters.
            set(gutter, self.grid_units.is_none().then(|| json!(cells.gutter)));
            set(align, ALIGNS.iter().position(|a| *a == cells.align).and_then(|i| names.get(i)).map(|name| json!(name)));
        }
        set("marginTop", Some(json!(self.margin_top)));
        set("marginLeft", Some(json!(self.margin_left)));
        set("marginBottom", Some(json!(self.margin_bottom)));
        set("marginRight", Some(json!(self.margin_right)));
        set("gridUnits", self.grid_units.map(|n| json!(n)));
        set("gutterUnits", self.gutter_units.map(|n| json!(n)));
        out
    }

    /// The settings `p` gives `cmd`, or `None` when it gives none.
    fn given(p: &Value, cmd: &str) -> Result<Option<Self>> {
        if !SETTINGS.iter().any(|key| super::given(p, key).is_some()) {
            return Ok(None);
        }
        let align = |key: &str, names: &[&str]| -> Result<Align> {
            let at = choice(p, cmd, key, names)?.and_then(|given| names.iter().position(|name| *name == given));
            Ok(at.and_then(|i| ALIGNS.get(i)).copied().unwrap_or_default())
        };
        let length = |key: &str| length_given(p, key, cmd);
        let both_units = super::given(p, "gridUnits").is_some();
        for key in ["columnGutter", "rowGutter"] {
            if both_units && super::given(p, key).is_some() {
                return Err(bad(cmd, format!("give `gridUnits` or `{key}`, not both")));
            }
        }
        let grid = Self {
            columns: Cells {
                count: index_opt(p, "columns", cmd)?,
                size: length("columnWidth")?,
                gutter: length("columnGutter")?.unwrap_or(0.0),
                align: align("alignColumns", &ALIGN_COLUMNS)?,
            },
            rows: Cells {
                count: index_opt(p, "rows", cmd)?,
                size: length("rowHeight")?,
                gutter: length("rowGutter")?.unwrap_or(0.0),
                align: align("alignRows", &ALIGN_ROWS)?,
            },
            margin_top: length("marginTop")?.unwrap_or(0.0),
            margin_left: length("marginLeft")?.unwrap_or(0.0),
            margin_bottom: length("marginBottom")?.unwrap_or(0.0),
            margin_right: length("marginRight")?.unwrap_or(0.0),
            grid_units: index_opt(p, "gridUnits", cmd)?,
            gutter_units: index_opt(p, "gutterUnits", cmd)?,
        };
        grid.check().map_err(|e| bad(cmd, e))?;
        Ok(Some(grid))
    }
}

/// The id of the artboard `guide.grid` uses when it is given none: the active one. `None` in a
/// document without artboards.
pub fn default_artboard(st: &DocState) -> Option<u32> {
    st.doc.artboards.get(super::cutjob::active_artboard(st)).map(|a| a.id)
}

/// The area `p` gives `guide.grid`, and the id of the artboard its guides belong to (`None`: the
/// canvas).
fn place(s: &mut Session, p: &Value) -> Result<(Rect, Option<u32>)> {
    const C: &str = COMMAND;
    let selection = choice(p, C, "area", &["artboard", "selection"])? == Some("selection");
    let on_artboard = choice(p, C, "scope", &["artboard", "canvas"])?.map_or(!selection, |scope| scope == "artboard");
    let st = s.doc()?;
    let d = &st.doc;
    let mut given = None;
    let mut board = None;
    if on_artboard || !selection {
        given = artboard_at(d, p, "artboard", C)?;
        let i = given.unwrap_or_else(|| super::cutjob::active_artboard(st));
        let a = d.artboards.get(i).ok_or_else(|| bad(C, "the document has no artboards"))?;
        board = Some((i, a.id, a.rect));
    }
    let art = selection.then(|| st.selected_art_bounds());
    if let (None, Some((i, ..))) = (given, board) {
        s.note_journal("artboard", json!(i));
    }
    let area = match (art, board) {
        (Some(bounds), _) => bounds.ok_or_else(|| bad(C, "select the art to make the grid on"))?,
        (None, Some((.., rect))) => rect,
        (None, None) => return Err(bad(C, "the document has no artboards")),
    };
    if !rect_in_range(area) {
        return Err(bad(C, "the area reaches past the edge of the canvas"));
    }
    Ok((area, board.filter(|_| on_artboard).map(|(_, id, _)| id)))
}

/// Whether `g`, a vertical or horizontal guide, stands at one of `places` (ascending).
fn stands_at(places: &[f64], pos: f64) -> bool {
    let i = places.partition_point(|v| *v < pos - SAME_PLACE);
    places.get(i).is_some_and(|v| *v <= pos + SAME_PLACE)
}

fn guide_grid(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = COMMAND;
    let replace = switch_or(p, "replace", false, C)?;
    let grid = GuideGrid::given(p, C)?.unwrap_or_default();
    let (area, artboard) = place(s, p)?;
    let lines = grid.lines(area).map_err(|e| bad(C, e))?;
    if replace && s.menu.guides_locked {
        return Err(bad(C, LOCKED));
    }
    let st = s.doc()?;
    let in_grid = |g: &Guide| g.slant().is_none() && stands_at(if g.vertical { &lines.vertical } else { &lines.horizontal }, g.pos);
    let goes = |d: &Document, g: &Guide| replace && g.artboard == artboard && !in_grid(g) && d.guide_editable(g);
    let guides = st.doc.ruler_guides();
    let gone: HashSet<_> = guides.iter().filter(|g| goes(&st.doc, g)).filter_map(|g| g.id).collect();
    let shown = |vertical: bool| {
        let here = guides.iter().filter(|g| g.vertical == vertical && g.slant().is_none() && g.artboard == artboard && st.doc.guide_shown(g));
        let mut at: Vec<f64> = here.map(|g| g.pos).collect();
        at.sort_by(f64::total_cmp);
        at
    };
    let mut new = Vec::new();
    for (vertical, places) in [(true, &lines.vertical), (false, &lines.horizontal)] {
        let there = shown(vertical);
        new.extend(places.iter().filter(|pos| !stands_at(&there, **pos)).map(|pos| (vertical, *pos)));
    }
    let answer = json!({ "added": new.len(), "removed": gone.len(), "columns": lines.columns, "rows": lines.rows });
    if new.is_empty() && gone.is_empty() {
        return Ok(answer);
    }
    let layer = if new.is_empty() { None } else { super::docmenu::new_guide_layer(st)? };
    s.edit("Guide Grid", |d, sel| {
        d.retain_guides(sel, |g| !g.id.is_some_and(|id| gone.contains(&id)));
        for (vertical, pos) in new {
            d.add_ruler_guide(&Guide { artboard, layer, ..Guide::new(vertical, pos) });
        }
        Ok(())
    })?;
    Ok(answer)
}

fn presets_list(s: &mut Session, _: &Value) -> Result<Value> {
    let row = |q: GuideGridPreset| json!({ "name": q.name, "builtIn": is_builtin(&q.name), "settings": q.grid.params() });
    Ok(json!({ "presets": s.guide_grid_presets().into_iter().map(row).collect::<Vec<_>>() }))
}

/// Refuses a name that no saved preset can have; `key` is the parameter that gives it.
fn check_name(name: &str, key: &str) -> std::result::Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(format!("`{key}` is empty"));
    }
    if name.len() > MAX_NAME_BYTES {
        return Err(format!("a preset's name is longer than {MAX_NAME_BYTES} bytes"));
    }
    if is_builtin(name) {
        return Err(format!("`{name}` is a built-in preset and stays as it is"));
    }
    Ok(())
}

/// The preset name `p` gives `cmd` for `key`, or `None` when it is left out. A value that is not text
/// is refused in a replay too.
fn name_given(p: &Value, key: &str, cmd: &str) -> Result<Option<String>> {
    let Some(name) = super::given(p, key) else { return Ok(None) };
    let name = name.as_str().ok_or_else(|| bad(cmd, format!("`{key}` must be text")))?;
    check_name(name, key).map_err(|why| bad(cmd, why))?;
    Ok(Some(name.trim().to_string()))
}

fn presets_save(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "guide.gridPresets.save";
    let name = name_given(p, "name", C)?.ok_or_else(|| bad(C, "missing `name`"))?;
    let new_name = name_given(p, "newName", C)?;
    let grid = GuideGrid::given(p, C)?;
    let at = s.saved_guide_grid(&name);
    if let Some(taken) = new_name.as_deref().filter(|n| s.saved_guide_grid(n).is_some_and(|i| Some(i) != at)) {
        return Err(bad(C, format!("a preset named `{taken}` exists")));
    }
    let saved = at.and_then(|i| s.prefs.guide_grid_presets.get_mut(i));
    let created = saved.is_none();
    let name = match (saved, grid) {
        (Some(saved), grid) => {
            saved.grid = grid.unwrap_or(saved.grid);
            saved.name = new_name.unwrap_or_else(|| saved.name.clone());
            saved.name.clone()
        }
        (None, Some(grid)) => {
            let name = new_name.unwrap_or(name);
            s.prefs.guide_grid_presets.push(GuideGridPreset { name: name.clone(), grid });
            name
        }
        (None, None) => return Err(bad(C, format!("no saved preset named `{name}`: give the settings of a new one"))),
    };
    Ok(json!({ "name": name, "created": created }))
}

fn presets_delete(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "guide.gridPresets.delete";
    let name = name_given(p, "name", C)?.ok_or_else(|| bad(C, "missing `name`"))?;
    let i = s.saved_guide_grid(&name).ok_or_else(|| bad(C, format!("no saved preset named `{name}`")))?;
    Ok(json!({ "deleted": s.prefs.guide_grid_presets.remove(i).name }))
}
