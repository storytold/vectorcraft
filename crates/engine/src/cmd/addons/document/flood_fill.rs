//! Flood Fill Artboards (`addon.document.floodFillArtboards`): a rectangle exactly the size of each
//! chosen artboard, painted with the current fill or a given color and no stroke, on a layer kept
//! for these rectangles. The rectangles are editable art, unlike an artboard's background color
//! (`artboard.setProps {color}`), which is a property of the artboard.

use serde_json::{Value, json};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, LiveShape, Node, NodeKind};
use vectorcraft_geom::{Affine, FillRule};

use super::super::super::layer::make_layer;
use super::super::super::newart::NewArt;
use super::super::super::panelcmds::listed_artboards;
use super::super::super::{bad, color_value};
use crate::{Result, Session};

const COMMAND: &str = "addon.document.floodFillArtboards";
/// The layer the rectangles go on when `layer` is left out.
const LAYER: &str = "Flood Fill";
/// The longest layer name taken, in characters.
const MAX_NAME: usize = 255;

/// `{artboards?, all?, activeArtboard?, color?, keepModel?, layer?}`: see the command's params text in [`super::specs`].
pub(super) fn flood_fill_artboards(s: &mut Session, p: &Value) -> Result<Value> {
    if !p.is_null() && !p.is_object() {
        return Err(bad(COMMAND, "params must be an object or null"));
    }
    let st = s.doc()?;
    let d = &st.doc;
    if d.symbol_edit.is_some() {
        return Err(bad(COMMAND, "finish editing the symbol before filling artboards"));
    }
    if d.pattern_edit.is_some() {
        return Err(bad(COMMAND, "finish editing the pattern before filling artboards"));
    }
    if st.isolation.is_some() {
        return Err(bad(COMMAND, "exit isolation mode before filling artboards"));
    }
    if d.artboards.is_empty() {
        return Err(bad(COMMAND, "the document has no artboards"));
    }
    if p.get("keepModel").is_some_and(Value::is_null) {
        return Err(bad(COMMAND, "`keepModel` must be true or false"));
    }
    super::super::super::paint::check_keep_model(p, COMMAND)?;
    let all = match p.get("all") {
        None => false,
        Some(v) => v.as_bool().ok_or_else(|| bad(COMMAND, "`all` must be true or false"))?,
    };
    let boards = match p.get("artboards") {
        Some(_) if all => return Err(bad(COMMAND, "give `artboards` or `all`, not both")),
        Some(v) => listed_artboards(d, v, "artboards", COMMAND)?,
        None if all => (0..d.artboards.len()).collect(),
        None => vec![match p.get("activeArtboard") {
            Some(v) => {
                let i = v.as_u64().ok_or_else(|| bad(COMMAND, "`activeArtboard` must be a whole number"))?;
                usize::try_from(i).ok().filter(|i| *i < d.artboards.len()).ok_or_else(|| bad(COMMAND, "no such artboard"))?
            }
            None => active_artboard(st),
        }],
    };
    // In Flood Fill's own preview the current fill is the one the interaction began with: a
    // preview's selected rectangles may have given their color to the new-art paints since. A
    // batch step takes the live fill, as the steps before it left it.
    let current = st.interaction.as_ref().filter(|_| s.previewing && s.batch_stash.is_none()).map_or(&s.paint.fill, |it| &it.paint.fill);
    let fill = match p.get("color") {
        Some(v) => {
            let color = color_value(v).filter(finite).ok_or_else(|| bad(COMMAND, format!("bad color {v}")))?;
            Paint::solid(super::super::super::paint::new_color(s, p, color))
        }
        None => match current {
            Paint::None => return Err(bad(COMMAND, "the current fill is None: pick a fill or give `color`")),
            paint => paint.clone(),
        },
    };
    let name = match p.get("layer") {
        None => LAYER.to_string(),
        Some(v) => {
            let name = v.as_str().map(str::trim).ok_or_else(|| bad(COMMAND, "`layer` must be a string"))?;
            if name.is_empty() {
                return Err(bad(COMMAND, "`layer` must not be empty"));
            }
            if name.chars().count() > MAX_NAME {
                return Err(bad(COMMAND, format!("`layer` must be at most {MAX_NAME} characters")));
            }
            name.to_string()
        }
    };
    let found = d.layers.iter().find(|l| l.is_layer() && l.name.as_deref() == Some(name.as_str()));
    if found.is_some_and(|l| l.clips()) {
        return Err(bad(COMMAND, "the destination layer holds a clipping mask"));
    }
    let found = found.map(|l| l.id);
    let rects: Vec<_> = boards.iter().filter_map(|i| d.artboards.get(*i).map(|a| a.rect)).collect();
    let look = NewArt::plain(Appearance::basic(fill, Paint::None, 0.0));
    let (layer, created, ids) = s.edit("Flood Fill Artboards", |d, sel| {
        let (layer, created) = match found {
            Some(id) => (id, false),
            // A new layer goes below every other, so the rectangles stay behind the art.
            None => {
                let n = make_layer(d, Some(&name));
                (d.insert(None, 0, n)?, true)
            }
        };
        let mut ids = Vec::with_capacity(rects.len());
        for r in &rects {
            let live = LiveShape::Rectangle {
                w: r.width(),
                h: r.height(),
                radii: [0.0; 4],
                kinds: Default::default(),
                radii_relative: false,
                xf: Affine::translate(r.origin().to_vec2()),
            };
            let path = live.to_path();
            let kind = NodeKind::Path { path, rule: FillRule::NonZero, live: Some(Box::new(live)), clipping: false, guide: false };
            let mut n = Node::new(d.alloc_id(), kind);
            look.apply(d, &mut n);
            ids.push(d.insert(Some(layer), usize::MAX, n)?);
        }
        // Rectangles on a locked, hidden or template layer are not selected.
        if d.node(layer).is_some_and(|l| l.visible && !l.locked && !l.is_template()) {
            sel.set(ids.iter().copied());
        }
        Ok((layer, created, ids))
    })?;
    if p.get("artboards").is_none() && !all {
        s.note_journal("activeArtboard", json!(boards[0]));
    }
    Ok(json!({ "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "layer": layer.0, "created": created }))
}

/// Whether every component of `c` is finite: a component too large for `f32` reads as infinite.
fn finite(c: &Color) -> bool {
    match *c {
        Color::Rgb { r, g, b } | Color::Lab { l: r, a: g, b } => [r, g, b].iter().all(|v| v.is_finite()),
        Color::Cmyk { c, m, y, k } => [c, m, y, k].iter().all(|v| v.is_finite()),
        Color::Gray { k } => k.is_finite(),
    }
}

/// The index of the view's active artboard ([`crate::DocState::active_artboard`]): when the
/// document no longer has it, the artboard the document opened on, else the first.
fn active_artboard(st: &crate::DocState) -> usize {
    let at = |id: Option<u32>| id.and_then(|id| st.doc.artboards.iter().position(|a| a.id == id));
    at(st.active_artboard).or_else(|| at(st.doc.opened_artboard)).unwrap_or(0)
}
