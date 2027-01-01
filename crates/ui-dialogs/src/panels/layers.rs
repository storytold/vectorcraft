//! What the dialogs and panels of this crate use of the app's `panels::layers`.

pub mod cells;
/// The panel's footer, menu and Filter.
pub mod controls;
/// The rows the panel lists.
pub mod model;
pub mod rows;
/// The pictures of the rows.
pub mod thumbs;

pub(crate) use crate::panels::layers::controls::new_layer_unlisted;
pub use crate::panels::layers::thumbs::{LINK_THUMBS, NodeThumb, NodeThumbs, link_thumbnails};

use crate::{HostApp, VectorcraftApp};
use craft::layers::ui::options::LayersSettings;
use craft::layers::ui::thumbs::ThumbContents;
use craft::ui::contract::PlainData;
use craft::ui::list::{ThumbPoints, ThumbSize};
use egui::{Color32, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::Arc;
use vectorcraft_doc::{Document, LiveShape, Node, NodeId, NodeKind};

/// Layers panel options (≡ › Panel Options…), kept with the UI state.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, PlainData)]
#[serde(default, rename_all = "camelCase")]
pub struct PanelOptions {
    /// Show Layers Only: no rows for groups and objects.
    pub layers_only: bool,
    /// Locate Selected Objects (off by default): when the last selected object changes outside the
    /// panel, on the canvas or by a command, the panel opens the rows around it and scrolls to its
    /// row, as after Locate Object, without highlighting the row. When Show Layers Only, a search or
    /// the filter leaves the object without a row, the panel opens no rows for it.
    pub locate_selected: bool,
    /// Row Size: the thumbnail size, which sets the rows' requested height.
    #[serde(deserialize_with = "saved_row_size")]
    pub row_size: RowSize,
    /// The requested row height in points for [`RowSize::Other`], 12 to 100 ([`ThumbPoints`]).
    /// Rows stay at least as tall as the theme's label line.
    #[serde(deserialize_with = "saved_other_size")]
    pub other_size: u16,
    /// Thumbnails on layer, group and object rows.
    pub thumb_layers: bool,
    /// Thumbnails on group rows.
    pub thumb_groups: bool,
    /// Thumbnails on object rows.
    pub thumb_objects: bool,
    /// Show Opacity in the panel's menu (off by default): an Opacity slider and field under Search All.
    pub show_opacity: bool,
}

impl Default for PanelOptions {
    fn default() -> Self {
        Self {
            layers_only: false,
            locate_selected: false,
            row_size: RowSize::Medium,
            other_size: OTHER_SIZE,
            thumb_layers: true,
            thumb_groups: true,
            thumb_objects: true,
            show_opacity: false,
        }
    }
}

/// The default requested Other row height, in points.
pub const OTHER_SIZE: u16 = 26;

/// Panel Options › Row Size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, PlainData)]
#[serde(rename_all = "camelCase")]
pub enum RowSize {
    /// Small rows.
    Small,
    /// Medium rows.
    #[default]
    Medium,
    /// Large rows.
    Large,
    /// Rows [`PanelOptions::other_size`] points high, at least the theme's label height.
    Other,
}

/// A saved Row Size: its name, or the row height in points that options saved before Row Size had
/// names hold (up to 23 Small, up to 33 Medium, above Large). Anything else loads as Medium, so the
/// rest of the saved options still load.
fn saved_row_size<'de, D: serde::Deserializer<'de>>(d: D) -> Result<RowSize, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Saved {
        Name(RowSize),
        Points(f64),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Saved::deserialize(d)? {
        Saved::Name(size) => size,
        Saved::Points(points) if points.is_finite() && points <= 23.0 => RowSize::Small,
        Saved::Points(points) if points.is_finite() && points > 33.0 => RowSize::Large,
        Saved::Points(_) | Saved::Other(_) => RowSize::Medium,
    })
}

/// A saved Other row height: a number, brought to the nearest whole height in the range. Anything else
/// loads as the default, so the rest of the saved options still load.
fn saved_other_size<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    let points = Value::deserialize(d)?.as_f64().unwrap_or(f64::from(OTHER_SIZE));
    Ok(points.round().clamp(f64::from(ThumbPoints::MIN), f64::from(ThumbPoints::MAX)) as u16)
}

impl PanelOptions {
    /// The rows' thumbnail size, which sets their requested height.
    pub fn thumb_size(&self) -> ThumbSize {
        match self.row_size {
            RowSize::Small => ThumbSize::Small,
            RowSize::Medium => ThumbSize::Medium,
            RowSize::Large => ThumbSize::Large,
            RowSize::Other => ThumbSize::Custom(ThumbPoints::new(self.other_size)),
        }
    }

    /// Whether `n`'s row shows a thumbnail.
    fn thumb(&self, n: &Node) -> bool {
        match n.kind {
            NodeKind::Layer { .. } => self.thumb_layers,
            NodeKind::Group { .. } => self.thumb_groups,
            _ => self.thumb_objects,
        }
    }

    /// The settings the panel shows its rows with: the thumbnails frame each row's own art.
    pub fn settings(&self) -> LayersSettings {
        let mut settings = LayersSettings::default();
        settings.options.thumbnail_size = self.thumb_size();
        settings.options.thumbnail_contents = ThumbContents::LayerBounds;
        settings.show_filters = true;
        settings
    }
}

/// Runs `f`, a change the Layers panel makes itself, which reveals nothing: the rows it changes are
/// in view, and Locate Selected Objects follows selections made on the canvas or by a command. The
/// request `f` raised is dropped; one pending before stands.
pub fn unrevealed<A: HostApp + ?Sized, T>(app: &mut A, f: impl FnOnce(&mut A) -> T) -> T {
    let before = app.session().active().map(|st| (st.uid, st.layers_reveal));
    let r = f(app);
    if let Some(st) = app.session_mut().active_mut()
        && let Some((_, request)) = before.filter(|(uid, _)| *uid == st.uid)
    {
        st.layers_reveal = request;
    }
    r
}
