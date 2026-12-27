//! The records of the app that the dialogs and panels of this crate read and change.

/// The app's records, each with a way to read it and a way to change it.
pub trait HostRecords {
    /// `artboard_thumbs` of the app, to change.
    fn canvas_artboard_thumbs_mut(&mut self) -> &mut Option<crate::caches::ArtboardThumbsCache>;

    /// `char_style_preview` of the app, to change.
    fn char_style_preview_mut(&mut self) -> &mut crate::char_style_options::Preview;

    /// `balance` of the app, to change.
    fn color_dialogs_balance_mut(&mut self) -> &mut Option<crate::color_balance::Open>;

    /// `saturate` of the app, to change.
    fn color_dialogs_saturate_mut(&mut self) -> &mut Option<crate::saturate::Open>;

    /// `halftone` of the app.
    fn effect_dialogs_halftone(&self) -> &Option<crate::halftone::Open>;

    /// `halftone` of the app, to change.
    fn effect_dialogs_halftone_mut(&mut self) -> &mut Option<crate::halftone::Open>;

    /// `open` of the app.
    fn flatten_dialog_open(&self) -> &Option<crate::flatten::Open>;

    /// `open` of the app, to change.
    fn flatten_dialog_open_mut(&mut self) -> &mut Option<crate::flatten::Open>;

    /// `each` of the app.
    fn object_dialogs_each(&self) -> &Option<crate::transform_each::Open>;

    /// `each` of the app, to change.
    fn object_dialogs_each_mut(&mut self) -> &mut Option<crate::transform_each::Open>;

    /// `flare` of the app.
    fn object_dialogs_flare(&self) -> &Option<crate::flare_options::Open>;

    /// `flare` of the app, to change.
    fn object_dialogs_flare_mut(&mut self) -> &mut Option<crate::flare_options::Open>;

    /// `step` of the app.
    fn object_dialogs_step(&self) -> &Option<crate::step_repeat::Open>;

    /// `step` of the app, to change.
    fn object_dialogs_step_mut(&mut self) -> &mut Option<crate::step_repeat::Open>;

    /// `transform` of the app.
    fn object_dialogs_transform(&self) -> &Option<crate::transform::Open>;

    /// `transform` of the app, to change.
    fn object_dialogs_transform_mut(&mut self) -> &mut Option<crate::transform::Open>;

    /// `action_playback` of the app.
    fn action_playback(&self) -> &crate::panels::actions::PlaybackOptions;

    /// `action_set` of the app.
    fn action_set(&self) -> &Option<String>;

    /// `actions` of the app.
    fn actions(&self) -> &craft::automation::actions::ActionList;

    /// `layers_panel` of the app.
    fn layers_panel(&self) -> &crate::panels::layers::PanelOptions;

    /// `layers_panel` of the app, to change.
    fn layers_panel_mut(&mut self) -> &mut crate::panels::layers::PanelOptions;

    /// The filter of the Layers panel, to change.
    fn layers_filter_mut(&mut self) -> &mut craft::layers::ui::filter::LayerFilter;

    /// `para_style_preview` of the app, to change.
    fn para_style_preview_mut(&mut self) -> &mut crate::char_style_options::Preview;

    /// `recording` of the app.
    fn recording(&self) -> &Option<(usize, String, usize)>;

    /// `status` of the app, to change.
    fn status_text_mut(&mut self) -> &mut String;

    /// `svg_options_generation` of the app.
    fn svg_options_generation(&self) -> &u64;

    /// Whether View › Snap to Glyph is on.
    fn snaps_to_glyph(&self) -> bool;

    /// Whether View › Snap to Pixel is on.
    fn snaps_to_pixel(&self) -> bool;
}
