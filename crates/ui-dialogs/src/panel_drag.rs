//! What the dialogs and panels of this crate use of the app's `panel_drag`.

use serde_json::{Value, json};
use vectorcraft_color::Paint;

/// What panels drag onto art and onto each other. One payload type, so the canvas has one drop
/// handler for all of them (`canvas::panel_drop`); a chip of a dragged paint follows the pointer.
/// Lists whose rows drag their own key (styles, symbols, brushes, libraries) carry a `ListDrag`
/// instead.
#[derive(Clone, Debug, PartialEq)]
pub enum PanelDrag {
    /// A paint: Swatches panel tiles, a Fill/Stroke proxy, a Recent Colors chip, a Color Guide
    /// color or the Gradient panel's thumbnail. Art it is dropped on takes `params` (`{swatch}`,
    /// `{color}`, `{gradient}`…; null for a colour group, which paints nothing) through the active
    /// proxy's `paint.setFill`/`paint.setStroke`; a Swatches panel pattern swatch dropped where
    /// there is no art places a copy of its tile art there (`pattern.placeArt`); the Gradient
    /// panel's ramp takes its colour as a stop; the Swatches panel moves `rows`, or makes a swatch of a paint dragged from elsewhere.
    /// `library`: the Libraries panel colour it is (library id, colour name), which that panel
    /// moves to where it is dropped.
    /// `source`: the uid and the revert count of the document whose swatches the paint's links name, when it has
    /// any; in another document the paint drops with its colors and without those links, and a pattern is added
    /// there (`run_with_pattern`).
    Paint {
        /// The color, pattern or gradient dragged.
        paint: Paint,
        /// The params that `paint.setFill` and `paint.setStroke` take for it.
        params: serde_json::Value,
        /// The Swatches panel's rows the drag moves.
        rows: Option<SwatchRows>,
        /// The Libraries panel's color it is.
        library: Option<Box<(String, String)>>,
        /// The uid and the revert count of the document its links name.
        source: Option<(u64, u64)>,
    },
    /// The Appearance panel's thumbnail: art it is dropped on takes object `0`'s appearance
    /// (`appearance.copyFrom`); the Graphic Styles panel makes a style of it, or with Alt held
    /// replaces the style it is dropped on with it (`graphicStyle.redefine`). `document` is the uid of the
    /// document it came from and `reverts` identifies the contents it came from.
    Appearance {
        /// The document's uid.
        document: u64,
        /// The document's revert count.
        reverts: u64,
        /// The object whose appearance is dragged.
        source: vectorcraft_doc::NodeId,
    },
    /// The selected art, dragged off the canvas with the Selection tool (`document`: the uid of the
    /// document it came from): the Graphic Styles panel makes a style of the first object
    /// (`graphicStyle.new`), or with Alt held replaces the style it is dropped on with that
    /// object's look (`graphicStyle.redefine`), the Symbols panel a symbol of it all
    /// (`symbol.new`), the Swatches panel a pattern swatch of a copy (`object.pattern.make`) and
    /// the Brushes panel an Art brush (`brush.new`). `reverts` identifies the contents it came from.
    Art {
        /// The document's uid.
        document: u64,
        /// The document's revert count.
        reverts: u64,
        /// The objects dragged.
        ids: Vec<vectorcraft_doc::NodeId>,
    },
    /// A Libraries panel graphic (`item`: its id in `library`): the canvas places a copy centred
    /// where it is dropped (`library.use`); the panel moves it to where it is dropped.
    LibraryGraphic {
        /// The library's id.
        library: String,
        /// The graphic's id.
        item: String,
    },
    /// Another Libraries panel item (`item`: its name in `library`), which the panel moves to where
    /// it is dropped. A text item dropped on type on the canvas goes into its text at the character
    /// under the pointer; elsewhere the canvas places a copy, as of a graphic.
    LibraryItem {
        /// The library's id.
        library: String,
        /// What the item is.
        kind: vectorcraft_engine::cmd::library::ItemKind,
        /// The item's name.
        item: String,
    },
}

/// The Swatches panel rows a drag from that panel moves: the swatch, None, Registration or colour
/// group under the pointer when the drag started (`grabbed`) and `names`, the panel selection when
/// the grabbed one is part of it (only colour groups, or only swatches, like the grabbed one), in
/// panel order.
#[derive(Clone, Debug, PartialEq)]
pub struct SwatchRows {
    /// The document whose rows the drag started on.
    pub document: u64,
    /// The document's revert count: rows held across File › Revert name swatches of contents that are gone.
    pub reverts: u64,
    /// The row under the pointer when the drag started.
    pub grabbed: String,
    /// The rows that move, in panel order.
    pub names: Vec<String>,
    /// The names are colour groups.
    pub groups: bool,
    /// Whether the grabbed swatch's paint can travel as an unlinked process color.
    pub unlinked_process_color: bool,
    /// The rows as the document held them when the drag started, which New Swatch and Delete
    /// Swatch check before acting on them.
    pub held: std::sync::Arc<crate::panels::swatches::HeldRows>,
}

impl PanelDrag {
    /// The artwork IDs while the destination still shows the contents the drag came from.
    pub fn artwork_for(&self, uid: u64, reload_count: u64) -> Option<&[vectorcraft_doc::NodeId]> {
        match self {
            Self::Art { document, reverts, ids } if (*document, *reverts) == (uid, reload_count) => Some(ids),
            _ => None,
        }
    }

    /// The object whose appearance is dragged while the destination still shows the contents the drag came from.
    pub fn appearance_for(&self, uid: u64, reload_count: u64) -> Option<vectorcraft_doc::NodeId> {
        match self {
            Self::Appearance { document, reverts, source } if (*document, *reverts) == (uid, reload_count) => Some(*source),
            _ => None,
        }
    }

    /// `paint` dragged from a Fill/Stroke proxy, a Recent Colors chip, a Color Guide color or the
    /// Gradient panel's thumbnail. A gradient carries no vector: it fits the art it lands on, a
    /// radial, conic or diamond one with its aspect ratio (freeform points are placed afresh there,
    /// coloured like the dragged ones). A swatch made from the drag also keeps its focal point.
    pub fn paint(paint: Paint) -> Self {
        Self::paint_from(paint, None)
    }

    /// [`Self::paint`] dragged from document `source` (its uid and revert count), whose swatches the paint's links name.
    pub fn paint_from(mut paint: Paint, source: Option<(u64, u64)>) -> Self {
        if let Paint::Gradient(g) = &mut paint {
            g.shape = g.own_shape();
            g.geom = None;
            g.freeform = None;
        }
        Self::Paint { params: crate::panels::paint_params(&paint), paint, rows: None, library: None, source }
    }

    /// The dragged colour (a solid paint's), which the Gradient panel's ramp takes.
    pub fn color(&self) -> Option<vectorcraft_color::Color> {
        match self {
            Self::Paint { paint, .. } => paint.color(),
            _ => None,
        }
    }

    /// Whether the drag carries swatch rows of `current` (`(uid, reverts)` of the active document) from before
    /// File › Revert: their names may now stand for other swatches, so a drop of them applies nothing.
    pub fn stale_rows(&self, current: Option<(u64, u64)>) -> bool {
        matches!(self, Self::Paint { rows: Some(r), .. } if current.is_some_and(|(uid, reverts)| uid == r.document && reverts != r.reverts))
    }

    /// Returns the params that `paint.setFill` and `paint.setStroke` take for a drop in `destination`.
    /// Named process and gradient swatches apply by name in their own document and carry their captured paint to
    /// another document. A gradient fits its destination instead of carrying the source document's coordinates.
    /// A Registration tint row uses its Registration link and tint in another document.
    /// Returns `None` if the drag carries no paint, is a color group (which has no params), or contains swatch rows
    /// from before File › Revert in their own document.
    pub fn paint_drop_params(&self, destination: Option<(u64, u64)>) -> Option<Value> {
        if self.stale_rows(destination) {
            return None;
        }
        let Self::Paint { paint, params, rows, source, .. } = self else { return None };
        if params.is_null() {
            return None;
        }
        let destination = destination.map(|d| d.0);
        if let Some(rows) = rows
            && destination.is_some_and(|uid| uid != rows.document)
        {
            if paint.is_registration() && rows.grabbed != vectorcraft_color::swatch::REGISTRATION {
                return Some(crate::panels::paint_params(paint));
            }
            if matches!(paint, Paint::Gradient(_)) {
                let mut params = unlinked_params(paint).unwrap_or_else(|| crate::panels::paint_params(paint));
                params["fitGradient"] = json!(true);
                params["keepModel"] = json!(true);
                return Some(params);
            }
        }
        if let Some((source, _)) = source
            && destination.is_some_and(|uid| uid != *source)
            && let Some(unlinked) = unlinked_params(paint)
        {
            return Some(unlinked);
        }
        if let Some(rows) = rows.as_ref().filter(|rows| rows.unlinked_process_color)
            && destination.is_some_and(|uid| uid != rows.document)
            && let Some(color) = paint.color()
        {
            return Some(json!({"color": crate::panels::color_json(&color), "keepModel": true}));
        }
        Some(params.clone())
    }

    /// The paint a drop in document `destination` (its uid) takes: in a document other than `source`, the colors
    /// the paint shows without the links to the source document's swatches (see [`unlinked_paint`]).
    pub fn paint_in(&self, destination: u64) -> Option<Paint> {
        let Self::Paint { paint, source, .. } = self else { return None };
        let unlinked = source.filter(|(uid, _)| *uid != destination).and_then(|_| unlinked_paint(paint));
        Some(unlinked.unwrap_or_else(|| paint.clone()))
    }

    /// The pattern a drop in document `destination` (its uid) finds or adds there first (`run_with_pattern`): a
    /// pattern paint from a Fill/Stroke proxy, or a pattern swatch dragged from another document's Swatches panel.
    /// Like a gradient from a proxy, a proxy's pattern carries no placement ([`Self::paint`]); a swatch keeps its own.
    /// None for the other paints and for the destination's own swatch rows, which apply by name.
    pub fn pattern_to_bring(&self, destination: Option<u64>) -> Option<DraggedPattern> {
        let Self::Paint { paint: Paint::Pattern { pattern, .. }, rows, source, .. } = self else { return None };
        let destination = destination?;
        match rows {
            Some(rows) if rows.document == destination => None,
            Some(rows) => Some(DraggedPattern { document: rows.document, reverts: Some(rows.reverts), swatch: true, name: rows.grabbed.clone() }),
            None => {
                let (document, reverts) = source.map_or((destination, None), |(uid, reverts)| (uid, Some(reverts)));
                Some(DraggedPattern { document, reverts, swatch: false, name: pattern.clone() })
            }
        }
    }
}

/// A dragged pattern of the open document `document` (its uid): pattern `name`, or for swatch rows the pattern
/// `swatch` of that name, with that document's revert count (`reverts`) when the drag started.
#[derive(Clone, Debug, PartialEq)]
pub struct DraggedPattern {
    /// The document's uid.
    pub document: u64,
    /// The document's revert count when the drag started.
    pub reverts: Option<u64>,
    /// Whether `name` is a swatch's name.
    pub swatch: bool,
    /// The pattern's name, or its swatch's.
    pub name: String,
}

/// The params of `paint` without the swatch links that name the source document's swatches, keeping the colors
/// they show (see [`unlinked_paint`]). None when nothing needs unlinking.
pub fn unlinked_params(paint: &Paint) -> Option<Value> {
    let mut v = crate::panels::paint_params(&unlinked_paint(paint)?);
    v["keepModel"] = json!(true);
    Some(v)
}

/// `paint` without the swatch links that name the source document's swatches, keeping the colors they show: a
/// linked solid becomes its color, and a gradient's stops and the gradient itself lose their swatch names.
/// Registration, which every document has, stays linked. None when nothing needs unlinking.
fn unlinked_paint(paint: &Paint) -> Option<Paint> {
    let local = |s: &Option<String>| s.as_deref().is_some_and(|n| n != vectorcraft_color::swatch::REGISTRATION);
    match paint {
        Paint::Solid { swatch, color, .. } if local(swatch) => Some(Paint::solid(*color)),
        Paint::Gradient(g) if g.swatch.is_some() || g.gradient.stops.iter().any(|s| local(&s.swatch)) => {
            let mut g = g.clone();
            g.swatch = None;
            for s in g.gradient.stops.iter_mut().filter(|s| local(&s.swatch)) {
                s.swatch = None;
                s.tint = 1.0;
                s.plates = None;
            }
            Some(Paint::Gradient(g))
        }
        _ => None,
    }
}
