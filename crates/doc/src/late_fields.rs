//! A check that each setting VectorCraft 0.28 added to what version 5 files hold has a save warning or
//! a written reason to have none.

use std::cell::Cell;

use serde::de::{Error, Visitor};
use serde::{Deserialize, Deserializer, forward_to_deserialize_any};
use vectorcraft_color::contour::ContourGradient;
use vectorcraft_color::{Gradient, GradientPaint, GradientStop};

use crate::live::EnvelopeOptions;
use crate::repeater::RepeaterGrid;
use crate::text::TextStyleDef;
use crate::{BlendSpec, CharStyle, FillLayer, GraphSpec, LabelStyles, Node, SeriesPaint, StrokeLayer, SymbolOverride, TextObject};
use crate::{late_type, late_values};

/// Takes the saved names of a struct's fields from its `Deserialize`.
struct FieldNames<'a>(&'a Cell<&'static [&'static str]>);

impl<'de> Deserializer<'de> for FieldNames<'_> {
    type Error = serde::de::value::Error;

    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
        Err(Error::custom("not a struct"))
    }

    fn deserialize_struct<V: Visitor<'de>>(self, _: &'static str, fields: &'static [&'static str], _: V) -> Result<V::Value, Self::Error> {
        self.0.set(fields);
        Err(Error::custom("only the names are read"))
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf option unit unit_struct
        newtype_struct seq tuple tuple_struct map enum identifier ignored_any
    }
}

/// The saved names of the fields of `T`.
fn saved_names<'de, T: Deserialize<'de>>() -> &'static [&'static str] {
    let names: Cell<&'static [&'static str]> = Cell::new(&[]);
    assert!(T::deserialize(FieldNames(&names)).is_err(), "only the names are read");
    names.get()
}

/// A kind of thing that files hold.
struct Kind {
    name: &'static str,
    /// The names of its settings in the files of this version.
    saved: &'static [&'static str],
    /// The names of its settings in files of VectorCraft 0.27, apart by spaces.
    in_0_27: &'static str,
    /// Newer settings that a save for VectorCraft 0.27 does not report, each with what it does without.
    unreported: &'static [(&'static str, &'static str)],
}

fn kinds() -> Vec<Kind> {
    vec![
        Kind {
            name: "characters",
            saved: saved_names::<CharStyle>(),
            in_0_27: "font_family font_style font_version fontAxes size leading tracking kerning kerningBefore akiLeft akiRight tsume \
                      opticalKerning baseline_shift h_scale v_scale rotation fill stroke stroke_width underline strikethrough all_caps \
                      features style_name overprint_fill overprint_stroke stroke_cap stroke_join stroke_miter_limit stroke_dash \
                      stroke_align position small_caps charAlign charDirection kashidas proportionalMetrics tateChuYoko tcyUpDown \
                      tcyLeftRight standardVerticalRoman warichu warichuLines warichuGap warichuScale warichuAlign digits \
                      diacriticHorizontal diacriticVertical fontHeightReference noBreak language glyphAlternate glyphForm",
            unreported: &[
                ("font_postscript", "the type is set in the same font"),
                ("newType", "the type looks the same: this records what new type starts with"),
            ],
        },
        Kind { name: "a character or paragraph style", saved: saved_names::<TextStyleDef>(), in_0_27: "name attrs", unreported: &[] },
        Kind { name: "a fill", saved: saved_names::<FillLayer>(), in_0_27: "paint opacity blend visible effects overprint", unreported: &[] },
        Kind {
            name: "a stroke",
            saved: saved_names::<StrokeLayer>(),
            in_0_27: "paint width cap join miter_limit align dash start_arrow end_arrow arrow_scale profile profile_start brush \
                      brush_options opacity blend visible effects arrow_align overprint gradient_mode pressure tilt bearing rotation wheel",
            unreported: &[("end_arrow_subpath", "the end arrowhead is on the last subpath")],
        },
        Kind { name: "a gradient", saved: saved_names::<Gradient>(), in_0_27: "kind stops dither method spread repeats", unreported: &[] },
        Kind {
            name: "a gradient stop",
            saved: saved_names::<GradientStop>(),
            in_0_27: "offset color opacity midpoint swatch tint plates",
            unreported: &[("tints", "the tints of a spot ink are mixed from the color of the ink")],
        },
        Kind {
            name: "a gradient on an object",
            saved: saved_names::<GradientPaint>(),
            in_0_27: "gradient geom angle swatch freeform contour",
            unreported: &[("shape", "a gradient that is fitted to its object is round and centered")],
        },
        Kind {
            name: "a contour gradient",
            saved: saved_names::<ContourGradient>(),
            in_0_27: "distance direction",
            unreported: &[("corners", "the corners are round")],
        },
        Kind {
            name: "a blend",
            saved: saved_names::<BlendSpec>(),
            in_0_27: "spacing orientation ease colorShift spine keyAnchors starts noSpine",
            unreported: &[
                ("evenAlongCurves", "the steps are spread by the length of the spine"),
                ("matches", "the contours of the keys are matched again"),
            ],
        },
        Kind {
            name: "an envelope",
            saved: saved_names::<EnvelopeOptions>(),
            in_0_27: "antiAlias preserveShape distortAppearance distortLinearGradients distortPatternFills boundsMargin",
            unreported: &[("boundsShift", "the envelope maps from the bounds of its content and the margins")],
        },
        Kind {
            name: "a Repeater",
            saved: saved_names::<RepeaterGrid>(),
            in_0_27: "geometry pathOptions radialOptions scatterOptions shapeOptions recursionOptions template guideArtAngle \
                      sourceSelection sourceSeed distorted boundaryDistortion extentW extentH spaceX spaceY shiftX shiftY content angle \
                      fixedTileCount reverseRows verticalFirst flips clipped backdrop",
            unreported: &[
                ("boundaryRegion", "a boundary of type or an image has no measured area"),
                ("symbolArt", "the cell fits the square that stands for a symbol"),
                ("copyRotation", "the copies are not turned about their centers"),
                ("resizeChangesCount", "the copies look the same: this decides what a stretch of the Repeater does"),
            ],
        },
        Kind {
            name: "type",
            saved: saved_names::<TextObject>(),
            in_0_27: "vertical kind xf runs ruby para paras area pathEffect pathAlign pathSpacing dynamicText wrap \
                      opticalMarginAlignment antiAlias systemLayout fractionalWidths listCount fileFonts listLevelCounts typePath",
            unreported: &[
                ("firstParaContinues", "the first line of a threaded frame has the indent of a new paragraph"),
                ("firstParaLead", "a repeat mark at the start of a threaded frame is not replaced"),
                ("polytonicEnds", "the paragraphs at the ends of a threaded frame are measured by the part in the frame"),
                ("wholeWidth", "whole advances are multiples of 1 pt"),
                ("sourceLines", "the lines are broken again"),
                ("capHeightLines", "a line in a shape is fitted by the height of the font"),
                ("sourceSpacing", "the characters are spaced again"),
                ("fitted", "the type stays on its path and no longer follows the object"),
            ],
        },
        Kind {
            name: "an override of a symbol instance",
            saved: saved_names::<SymbolOverride>(),
            in_0_27: "path fill stroke opacity blend",
            unreported: &[
                ("tint", "the object takes the color whole"),
                ("tint_inherited", "the object looks the same: this decides what taking back a tint does"),
            ],
        },
        Kind {
            name: "a graph",
            saved: saved_names::<GraphSpec>(),
            in_0_27: "seriesPaints kind seriesKinds rect series categories rows blanks columnWidth clusterWidth legend ticks axisMin \
                      axisMax valueAxis separateScales rightSeries rightTicks rightAxisMin rightAxisMax labelStyles firstRowInFront \
                      firstColumnInFront filledLines lineWidth dropShadow legendAcrossTop pieLegendInWedges piePosition pieSort \
                      seriesMarkers seriesColumns tickLength tickMarks rightTickLength rightTickMarks categoryTickLength \
                      categoryTickMarks ticksBetweenLabels prefix suffix rightPrefix rightSuffix markPoints connectPoints edgeToEdge \
                      placed placedArt angle",
            unreported: &[("shear", "the graph is drawn again without its slant")],
        },
        Kind {
            name: "a series of a graph",
            saved: saved_names::<SeriesPaint>(),
            in_0_27: "fill stroke strokeWidth fillOpacity strokeOpacity fillBlend strokeBlend opacity blend groupOpacity groupBlend \
                      groupIsolate groupKnockout groupKnockoutShape fillUnitBox strokeUnitBox",
            unreported: &[
                ("strokeStyle", "the graph is drawn again with plain caps and joins and no dashes"),
                ("fillOverprint", "the graph is drawn again with fills that knock out"),
                ("strokeOverprint", "the graph is drawn again with strokes that knock out"),
                ("noOutline", "a change of the graph's type gives the series an outline"),
                ("noLine", "a change of the graph's type gives the series a line"),
                ("bandFill", "the graph is drawn again with bands in the color of the series"),
                ("bandUnitBox", "the gradient of the bands is placed on the page"),
                ("bandOverprint", "the outline of the bands overprints as the other strokes do"),
                ("foldAngle", "each path folds at the angle of its role"),
            ],
        },
        Kind {
            name: "the labels and lines of a graph",
            saved: saved_names::<LabelStyles>(),
            in_0_27: "values categories legend legendFillSet valuesPara categoriesPara legendPara valuesAntiAlias categoriesAntiAlias \
                      legendAntiAlias valuesRows categoriesRows legendRows axisRows ringRows",
            unreported: &[
                ("axisFoldAngle", "each line folds at the angle of its role"),
                ("ringFoldAngle", "each ring folds at the angle of its role"),
            ],
        },
        Kind {
            name: "an object",
            saved: saved_names::<Node>(),
            in_0_27: "id name visible locked opacity blend isolate knockout knockout_shape appearance mask trace wrap graph auto_layer_name \
                      eps_page_layer series_index graph_design_art type_outlines pixelated shaper kind graphic_style attrs slice bbox_angle \
                      perspective dimension connector port_frame port_segment_delta flare intertwine intertwine_tiers live_paint_gaps \
                      objects_on_path colorize colorize_overprint colorize_opaque colorize_clear_on_screen compound_shape shape_mode \
                      symbol_overrides repeater_color envelope_edit_margin pixel_aligned color_mask warp_piece clip_pieces clip_intersect \
                      clip_wrapper image_quad embedded_profile generated",
            unreported: &[
                ("graph_axes", "the axes of a graph look the same: this names their group"),
                ("filled_line", "the bands of a graph look the same: this names their paths"),
                ("art_stroke_scale", "the strokes in a symbol instance keep the weight of the symbol"),
                ("warp_outline", "a piece of a warped image is cut along its image"),
                ("clip_paint_bounds", "the bounds of clipping type take in its frame and strokes"),
                ("raised_copy", "a shape effect takes the copies of an Intertwine too"),
                ("instance_art", "a shape effect draws the paths of an expanded symbol with their own opacity"),
                ("copies_together", "raster effects run on each copy of a Transform effect"),
                ("placed_around", "a placed document in editable art takes its scale from its own file"),
            ],
        },
    ]
}

/// The settings that a save for VectorCraft 0.27 reports, each with the kind of thing that has it.
const REPORTED: &[(&str, &str)] = &[
    ("characters", "fill_opacity"),
    ("characters", "stroke_opacity"),
    ("characters", "warichuCharsBefore"),
    ("characters", "warichuCharsAfter"),
    ("a gradient", "midpoints"),
    ("a stroke", "brush_uses_width_profile"),
    ("an envelope", "keepStrokeWeight"),
    ("a blend", "rings"),
    ("a blend", "strokeEdges"),
    ("a Repeater", "hex"),
    ("an object", "mockup"),
    ("a character or paragraph style", "char_attrs"),
];

/// A setting that VectorCraft 0.27 does not know needs a save warning ([`crate::LateType`],
/// [`crate::LateValues`]), a newer file version, or a reason in [`Kind::unreported`].
#[test]
fn every_setting_newer_than_0_27_is_reported_or_has_a_reason() {
    let looked_for: Vec<&str> = late_type::LATE.into_iter().chain(late_values::LATE).chain([late_values::LATE_STYLE]).collect();
    assert_eq!(REPORTED.iter().map(|(_, name)| *name).collect::<Vec<_>>(), looked_for, "the names that the save looks for");
    let kinds = kinds();
    for (owner, name) in REPORTED {
        assert!(kinds.iter().any(|kind| kind.name == *owner), "`{name}` belongs to {owner}, which is no kind");
    }
    for kind in kinds {
        let known = kind.in_0_27.split_whitespace();
        let reported = REPORTED.iter().filter(|(owner, _)| *owner == kind.name).map(|(_, name)| *name);
        let mut listed: Vec<&str> = known.chain(reported).chain(kind.unreported.iter().map(|(name, _)| *name)).collect();
        let mut saved = kind.saved.to_vec();
        listed.sort_unstable();
        saved.sort_unstable();
        assert_eq!(saved, listed, "{}: give a new setting a save warning, a file version or a reason", kind.name);
    }
}
