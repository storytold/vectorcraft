//! Panel inputs that can change without a document edit.

use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use egui::Context;
use serde_json::Value;

use crate::{VectorcraftApp, panels};

/// Keep a typed reading per viewport. Compare every read, since an earlier body in the same pass
/// can edit the inputs of a later one. A fresh generation also distinguishes a recreated reading.
pub(crate) fn generation<T: PartialEq + Send + Sync + 'static>(ctx: &Context, salt: &str, value: T) -> u64 {
    keep(ctx, salt, value, |previous, value| previous == value, |value| value)
}

fn borrowed<T: Clone + PartialEq + Send + Sync + 'static>(ctx: &Context, salt: &str, value: &T) -> u64 {
    keep(ctx, salt, value, |previous, value| previous == *value, T::clone)
}

fn keep<T: Send + Sync + 'static, V>(ctx: &Context, salt: &str, value: V, same: impl FnOnce(&T, &V) -> bool, read: impl FnOnce(V) -> T) -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = egui::Id::unique(("vectorcraft-inputs", salt, ctx.viewport_id()));
    ctx.data_mut(|data| {
        if let Some(previous) = data.get_temp::<Arc<(T, u64)>>(id)
            && same(&previous.0, &value)
        {
            return previous.1;
        }
        let generation = NEXT.fetch_add(1, Ordering::Relaxed);
        data.insert_temp(id, Arc::new((read(value), generation)));
        generation
    })
}

/// Refresh a derived reading only when its source changes. Feed the reading's generation to
/// the body so equal results can replay even after a refresh.
pub(crate) fn derived<T: PartialEq + Send + Sync + 'static, G: PartialEq + Send + Sync + 'static>(
    ctx: &Context,
    salt: &str,
    gate: G,
    read: impl FnOnce() -> T,
) -> u64 {
    let id = egui::Id::unique(("vectorcraft-derived", salt, ctx.viewport_id()));
    if let Some(previous) = ctx.data(|data| data.get_temp::<Arc<(G, u64)>>(id))
        && previous.0 == gate
    {
        return previous.1;
    }
    let version = generation(ctx, salt, read());
    ctx.data_mut(|data| data.insert_temp(id, Arc::new((gate, version))));
    version
}

/// What the last reading of the installed color profiles could not read. The folders can change
/// without a command, so an old listing is read again first, which changes the profiles' generation
/// when the list did.
fn installed_profile_warnings() -> Vec<String> {
    vectorcraft_color::cms::installed::listing_and_warnings(false).1
}

/// Share encoding while the actual tool options compare equal, including across reads in one pass.
pub(crate) fn tool_options(app: &VectorcraftApp, ctx: &Context) -> u64 {
    let options = app.session.tool_options();
    let id = egui::Id::unique(("dock-tool-options", ctx.viewport_id()));
    ctx.data_mut(|data| {
        if let Some(kept) = data.get_temp::<Arc<(Value, u64)>>(id)
            && kept.0 == options
        {
            return kept.1;
        }
        #[cfg(any(test, feature = "testing"))]
        super::counts::count_tool_options_key();
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        options.to_string().hash(&mut hash);
        let key = hash.finish();
        data.insert_temp(id, Arc::new((options, key)));
        key
    })
}

/// Panel inputs that change independently of the document revision, sampled at the body's turn.
pub(super) fn panel(app: &VectorcraftApp, ctx: &Context, id: &str) -> u64 {
    let session = &app.session;
    let ui = &app.ui;
    let prefs = &session.prefs;
    let st = session.active();
    match id {
        "anchorInspector" => {
            let inspector = &app.addon_panels.inspector;
            generation(ctx, id, (inspector.points_per_segment, inspector.angles, app.ruler_origin(), length_format(app)))
        }
        "appearance" => generation(ctx, id, appearance(app, ctx)),
        "assetExport" => generation(
            ctx,
            id,
            (
                st.and_then(|st| ui.asset_export_panel.docs.get(&st.uid)).map(|doc| {
                    (
                        borrowed(ctx, "asset-export-selection", &doc.selection.items),
                        doc.selection.lead,
                        doc.selection.anchor,
                        doc.applied.clone(),
                        doc.saving.clone(),
                        doc.reveal_save,
                        doc.menu,
                    )
                }),
                (
                    borrowed(ctx, "screen-export-presets", &prefs.screen_export_presets),
                    borrowed(ctx, "last-screen-export", &prefs.last_screen_export),
                ),
                session.documents().iter().map(|doc| doc.uid).collect::<Vec<_>>(),
                file_capabilities(app),
                (
                    prefs.export_for_screens_extended,
                    vectorcraft_render::effects::stroke::trim_key(),
                    vectorcraft_ui_dialogs::panels::asset_export::thumb_drops(),
                ),
            ),
        ),
        "attributes" => generation(ctx, id, (ui.attributes_panel.clone(), session.recent_urls.clone())),
        "character" => generation(ctx, id, character(app, ctx)),
        "color" => generation(
            ctx,
            id,
            (
                borrowed(ctx, "recent-colors", &session.recent_colors),
                session.selected_freeform_point(),
                session.shown_stop(),
                session.previews_stop(),
                session.tool_mesh_points().cloned(),
                text_context(app, ctx),
            ),
        ),
        "colorThemes" => {
            let themes = &ui.color_themes_panel;
            generation(
                ctx,
                id,
                (
                    themes.draft.clone(),
                    themes.picked.clone(),
                    themes.tab,
                    themes.show_find,
                    themes.find.clone(),
                    themes.mode,
                    themes.held.clone(),
                    borrowed(ctx, "color-themes", &prefs.color_themes),
                    vectorcraft_color::cms::working_settings(),
                ),
            )
        }
        "cssProperties" => generation(ctx, id, (ui.css_properties_panel.all, ui.css_properties_panel.options.clone(), file_capabilities(app))),
        "glyphs" => generation(
            ctx,
            id,
            (
                borrowed(ctx, "glyphs-panel-settings", &ui.glyphs_panel),
                borrowed(ctx, "glyphs-panel-font", &ui.glyphs_font),
                ui.glyphs_marked,
                session.tool_wants_text(),
                prefs.show_character_alternates,
                prefs.show_east_asian_options,
                text_context(app, ctx),
            ),
        ),
        "gradient" => generation(
            ctx,
            id,
            (
                panels::gradient::memo_inputs(app, ctx),
                borrowed(ctx, "last-gradient", &session.last_gradient),
                borrowed(ctx, "gradient-presets", &prefs.gradient_presets),
            ),
        ),
        "paragraph" => generation(
            ctx,
            id,
            (
                ui.paragraph_hide_options,
                prefs.keep_point_type_in_place,
                prefs.show_indic_options,
                prefs.show_east_asian_options,
                text_context(app, ctx),
                length_format(app),
            ),
        ),
        "separations" => generation(
            ctx,
            id,
            (
                vectorcraft_render::proof::view(),
                installed_profile_warnings(),
                vectorcraft_color::cms::working_settings(),
                vectorcraft_color::cms::profiles_generation(),
                app.host.files().can_pick(),
                app.hover_doc,
                // A placed file read in the background can bring an ink to the plate list.
                session.active().filter(|st| !st.doc.images.is_empty()).map(|_| vectorcraft_doc::placed_document::reads_revision()),
            ),
        ),
        "stroke" => {
            let arrowheads = keep(
                ctx,
                "stroke-arrowheads",
                session.arrowheads.heads(),
                |previous: &Vec<_>, heads| previous.as_slice() == *heads,
                |heads| heads.to_vec(),
            );
            generation(ctx, id, (stroke_profiles(app, ctx), arrowheads, text_context(app, ctx)))
        }
        "layers" => generation(
            ctx,
            id,
            (
                ui.layers_ui.filter.clone(),
                ui.layers_ui.rename,
                ui.layers_ui.target_anchor,
                (ui.layers_ui.handed(), prefs.arrow_keys_nudge_after_layers_click),
                st.map(|st| {
                    (
                        st.reverts,
                        st.layers_open.generation(),
                        st.layers_reveal,
                        borrowed(ctx, "layer-rows", &st.layer_rows),
                        st.active_layer,
                        st.isolation,
                        crate::canvas::shows_transparency_grid(st, app.session.prefs.transparency_grid_by_default),
                        ui.layers_ui.art_anchors.get(&st.uid).copied(),
                    )
                }),
                panels::layers::by_xml_id(app),
                vectorcraft_render::effects::stroke::trim_key(),
                // The Opacity control shows and sets the opacity of picked gradient mesh points.
                panels::layers::opacity_points(app),
            ),
        ),
        "docInfo" => generation(ctx, id, (ui.doc_info.selection_only, ui.doc_info.category.clone())),
        "align" => generation(ctx, id, alignment(app)),
        "transform" => generation(ctx, id, transform(app)),
        "properties" => generation(
            ctx,
            id,
            (
                alignment(app),
                transform(app),
                (
                    ui.view.snap_to_point,
                    ui.view.snap_to_grid,
                    ui.view.rulers,
                    ui.view.grid,
                    ui.view.guides,
                    ui.view.smart_guides,
                    crate::menus::toggle_on(app, "view.transparencyGrid", &Value::Null) == Some(true),
                ),
                (session.keyboard_increment(), prefs.constrain_angle, prefs.hide_properties_snap_options, ui.properties_panel.grid_options_open),
                ui.open_panel.clone(),
                ui.paint_popover,
                (
                    ui.properties_panel.global_edit_open,
                    ui.properties_panel.more_options_open,
                    session.tool_wants_text(),
                    prefs.show_contour_gradient,
                    prefs.override_char_color,
                    prefs.fade_region_outside_artboard,
                    prefs.artboard_update_while_dragging,
                    prefs.convert_to_artboards_offset,
                    prefs.move_locked_with_artboard,
                    // The preferences that the Tool Options section shows.
                    (
                        (session.tool_id() == "eyedropper").then_some(prefs.eyedropper),
                        prefs.paintbrush_click_draws_dot,
                        prefs.measure_curve_normal_divisions,
                        prefs.ease_arc_ends,
                        prefs.keep_ellipse_anchors_live,
                        prefs.blend_options,
                        prefs.perspective_widget,
                    ),
                ),
                (character(app, ctx), stroke_profiles(app, ctx), length_format(app)),
                (file_capabilities(app), crate::place::selection_can_edit_original(app)),
                (panels::properties::memo_quick_actions(app), panels::pathfinder::shortcut_inputs(app, ctx)),
                (session.global_edit_options.clone(), st.is_some_and(|st| st.global_edit.is_some()), session.trace_presets_revision()),
                (vectorcraft_render::effects::stroke::trim_key(), borrowed(ctx, "new-doc-presets", &prefs.new_doc_presets)),
            ),
        ),
        "flattenerPreview" => generation(
            ctx,
            id,
            (
                panels::flattener_preview::memo_inputs(app),
                borrowed(ctx, "flattener-presets", &prefs.flattener_presets),
                ctx.pixels_per_point(),
                ctx.input(|input| input.max_texture_side),
            ),
        ),
        // Browser state itself is in BodyInputs. The recent strip and option link read session state.
        "swatches" => generation(
            ctx,
            id,
            (borrowed(ctx, "recent-colors", &session.recent_colors), ui.swatches_view, ui.swatches_show_recent_colors, ui.paint_popover),
        ),
        _ => 0,
    }
}

/// Pending work must get another real body pass even if its inputs stay the same.
pub(crate) fn pending(app: &VectorcraftApp, ctx: &Context, id: &str) -> bool {
    let ui = &app.ui;
    match id {
        "anchorInspector" => app.addon_panels.options_focus.is_some(),
        "appearance" => ui.appearance_panel.memo_pending(ctx),
        "assetExport" => app
            .session
            .active()
            .and_then(|st| ui.asset_export_panel.docs.get(&st.uid))
            .is_some_and(|doc| doc.saving.is_some() && (doc.reveal_save.0 || doc.reveal_save.1)),
        "character" => app.character_focus.is_some() || (ui.snap_to_glyph_options && ui.snap_to_glyph_reveal),
        "gradient" => panels::gradient::memo_pending(app),
        "separations" => {
            ui.color_settings_scroll
                || app.session.active().is_some_and(|st| app.plate_reads.reads(st.uid))
                || panels::separations::ink_readout_pending(app, ctx)
        }
        "transform" => panels::transform::memo_pending(app, ctx),
        "properties" => {
            ui.properties_panel.memo_pending()
                || ui.paint_popover.is_some()
                || panels::transform::memo_pending(app, ctx)
                || (ui.properties_panel.memo_measure_pending()
                    && app.session.active().is_some_and(|st| st.interaction.is_none() && st.undo_group.is_none()))
                || (!app.session.interaction_joined_by_tool() && (!app.edit_scopes.is_empty() || !app.edit_previews.is_empty()))
        }
        _ => false,
    }
}

fn character(app: &VectorcraftApp, ctx: &Context) -> impl PartialEq + Send + Sync + use<> {
    let ui = &app.ui;
    let prefs = &app.session.prefs;
    (
        (ui.character_hide_options, ui.character_font_height, ui.snap_to_glyph_options, ui.view.snap_to_glyph),
        (prefs.show_east_asian_options, prefs.show_indic_options, prefs.glyph_snap, app.session.east_asian_type_unit()),
        crate::font_menu::picker_settings(app),
        (ui.font_filters.clone(), crate::font_menu::recently_added_recheck(app), Arc::clone(app.font_library.current())),
        // With no type selected the panel shows the settings chosen for new type, which are no part of the document.
        (text_context(app, ctx), app.session.active().map(|st| st.new_type_attrs.clone())),
    )
}

fn appearance(app: &VectorcraftApp, ctx: &Context) -> impl PartialEq + Send + Sync + use<> {
    let ui = &app.ui;
    (
        ui.appearance_panel.memo_inputs(),
        ui.transient_panel.clone(),
        ui.paint_popover,
        ctx.input(|input| input.modifiers.alt),
        vectorcraft_render::effects::stroke::trim_key(),
        text_context(app, ctx),
    )
}

fn new_art(app: &VectorcraftApp, ctx: &Context) -> (bool, u64) {
    // These are the inputs of Session::new_art and new_art_transparency. Keep the actual
    // template without rebuilding its fills, strokes and effects on every idle pass.
    (app.session.prefs.new_art_basic, borrowed(ctx, "new-art", &app.session.paint))
}

fn file_capabilities(app: &VectorcraftApp) -> (bool, bool, bool, bool, bool, bool) {
    let host = app.files_host();
    let files = host.files();
    let services = &app.services;
    (files.can_pick(), files.browser_saves(), crate::io::is_web(app), services.write.is_some(), services.download.is_some(), services.host_bridge)
}

fn length_format(app: &VectorcraftApp) -> craft::ui::runtime::env::LengthUnits {
    crate::canvas::rulers::general_lengths(app)
}

/// Resolve the Type tool's actual range against the current and preview-base stories once per
/// changed document or tool-options value. A raw options change can happen within one pass.
pub(crate) fn text_context(app: &VectorcraftApp, ctx: &Context) -> u64 {
    derived(
        ctx,
        "dock-text-context",
        (
            app.session.active().map(|st| (st.uid, st.reverts, st.revision)),
            app.session.tool_id(),
            app.session.tool_has_text_selection(),
            tool_options(app, ctx),
            crate::font_menu::owns_preview(app).then(|| app.session.preview_count()),
        ),
        || (panels::character::text_editing_shown(app), panels::character::text_editing(app)),
    )
}

pub(crate) fn selection(app: &VectorcraftApp, ctx: &Context) -> Option<u64> {
    app.session.active().map(|st| borrowed(ctx, "dock-selection", &st.selection))
}

pub(crate) fn alignment(app: &VectorcraftApp) -> impl PartialEq + Send + Sync + use<> {
    let prefs = &app.session.prefs;
    (
        app.ui.align_to,
        app.ui.align_spacing,
        panels::part_hidden(app, "align-hide-options"),
        prefs.use_preview_bounds,
        prefs.align_glyph_bounds_point,
        prefs.align_glyph_bounds_area,
        prefs.align_optical_centers,
        prefs.align_outside_edges,
        prefs.align_push_together,
    )
}

pub(crate) fn transform(app: &VectorcraftApp) -> impl PartialEq + Send + Sync + use<> {
    let prefs = &app.session.prefs;
    (
        (app.ui.transform_panel.reference_point, app.ui.transform_panel.size_unit, app.ui.transform_panel.artboard_size_unit),
        app.ui.transform_panel.popover,
        (app.ruler_origin(), app.view().map(|v| v.artboard), app.session.active().and_then(|st| st.isolation)),
        app.ui.screen_mode,
        panels::part_hidden(app, "xf-hide-options"),
        prefs.use_registration_point_for_symbol,
        (prefs.constrain_proportions, prefs.transform_unit_steps, prefs.size_unit_menu),
        prefs.transform_panel_patterns.clone(),
        prefs.transform_pattern_tiles,
        (prefs.scale_corners, prefs.scale_strokes, prefs.show_on_shape_creation),
        prefs.use_preview_bounds,
        (prefs.type_glyph_bounds, prefs.bounding_box_stays_square),
    )
}

/// Keep the same exact profile and order readings for all their displays in this viewport.
pub(crate) fn stroke_profiles(app: &VectorcraftApp, ctx: &Context) -> (bool, u64, u64) {
    let prefs = &app.session.prefs;
    (
        prefs.new_art_basic,
        borrowed(ctx, "stroke-width-profiles", &prefs.width_profiles),
        borrowed(ctx, "stroke-width-profile-order", &prefs.width_profile_order),
    )
}

/// Paint, selection and units can change independently of the document revision. Keeping these
/// values needs no walk of the selected art, including when there is no document.
pub(crate) fn editing(app: &VectorcraftApp, ctx: &Context) -> impl PartialEq + Send + Sync + use<> {
    let session = &app.session;
    (
        new_art(app, ctx),
        session.appearance_item(),
        (session.tool_paints(false), session.tool_paints(true)),
        (session.general_unit(), session.stroke_unit(), session.type_unit(), session.prefs.numbers_without_units_are_points),
    )
}
