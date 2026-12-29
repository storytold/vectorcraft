# Effects parity

> **Last reviewed:** 2026-12-23 · **Last updated:** 2026-12-23 · **Change:** minor (3D and depth figures from the scored pass of 2026-12-23; previously: 3D summary: what's left names base and Substance materials and shadows from lights after the first, and no longer lists angular cut caps, which Revolve's Cap closes, #8312; scores and estimates unchanged; previously: Twist: a strongly twisted path joins its pieces without kinks, #7069; scores and estimates unchanged; previously: Extrude & Bevel, Inflate and Rotate seams have round joins under a white light and in the 3D (Classic) effects too, no longer reaching past the solid as thorns; previously: Effect Gallery: a thumbnail for each filter and an in-dialog preview on an original drawing; the 1–2 h for those is done; Extrude & Bevel, Inflate and Rotate merge contours that cross, touch or overlap, as type often draws a glyph, before building a solid; previously: Extrude & Bevel, Inflate and Rotate apply to groups and layers, their objects turning about one shared axis (#4506); the Transform effect's copies of a path with a fill and a stroke (or several fills and strokes, an even-odd fill, or a partly transparent one) are drawn each above the one before, as Expand Appearance makes them (#5920); Expand Appearance makes each copy of a path's Transform effect an object of its own (#5612); previously: Pixelate › Color Halftone: Max Radius in pixels of the Document Raster Effects resolution, 4–127 px, with older documents converted on opening and radii written back in points for older app versions (#3260); Effect dialogs clamp bounded length inputs immediately on commit and flash rejection on invalid input (#4638); previously: Drop Shadow Darkness uses fixed RGB subtraction and CMYK black addition; scores unchanged; Pathfinder › Trap: the Pathfinder panel's Trap… and Effect › Pathfinder › Trap… add an overprinting strip of the lighter colour where two solid colours meet; recounted with Hard Mix (#3061) and Soft Mix already in the catalogue: Pathfinder 13/13, Illustrator effects 49/50) · **Target:** Adobe Illustrator 2026 (30.x)

Every entry of Illustrator's Effect menu, by its public feature name, against VectorCraft's effects catalogue
(`effect_catalog()` in `crates/effects/src/lib.rs`) and the Effect menu built from it
(`crates/ui-egui/src/menus.rs`). Counts are **measured** from the catalogue; "depth" notes are estimated.
Part of [target-app-parity.md](target-app-parity.md); open work is in [gaps.md](gaps.md).

## Summary

| Group | Illustrator | VectorCraft | % | Remaining (h) |
|---|---:|---:|---:|---:|
| Illustrator effects (vector and stylize) | 50 | 50 | 100% | — |
| Photoshop effects (raster, Effect Gallery) | 57 | 57 | 100% | — |
| 3D and Materials | 4 (+3 Classic) | 4 (+3 Classic; initial: Extrude & Bevel, Revolve, Inflate, Rotate, Extrude & Bevel (Classic), Revolve (Classic), Rotate (Classic)) | 74% (depth) | 20–37 |
| Beyond Illustrator: Effect › Color Adjustments (6), effect plug-ins (WebAssembly) | — | 6 + plug-ins | — | — |

## Current implementation (2026-12-21)

The catalogue counts above describe named menu entries. By depth, in the scored pass of 2026-12-28, live vector effects are at 99.9% (2–5 h left) and the raster effects at 85% (4–10 h left). The look of 42 of the 57 filters has been reworked (#14095, #14101, #14109, #14110, #14118, #14285, #14720), and a second pass followed (#15783, #15790, #15798, #15888, and the open pull requests #15792 and #15795). Colored Pencil, Charcoal and Radial Blur need another pass ([target-app-parity.md](target-app-parity.md#feature-areas)). The following changes are present on the main branch.

- **Effect Gallery and Appearance.** The Gallery uses separate preview, filter-folder and settings columns (#10980). The Effect menu and Gallery respect an Appearance-targeted layer (#11673, #12068). Editing a matching effect on multiple selected objects leaves other effects in place (#12601), and inline Warp and Rasterize editors apply their changes (#10982).
- **Raster effects and output.** Preserve Spot Colors keeps spot inks in raster effect images (#11734). A transparent bitmap Rasterize retains black and clear pixels (#12206), including through Flatten Transparency (#12854). Large Rasterize images can export in bands on their own pixel grid within the band planner limits, including up to 64 million pixels and 32,768 pixels wide (#12619). When those limits or the available band work are exceeded, export uses the surrounding drawing resolution and reports a warning. In a legacy `.ai` symbol instance, bands past the pixels that symbol expansions may render leave the instance without its art's effects, with a warning. Use Preview Bounds measures the painted extent of shadows, glows, blurs, raster effects and group effects (#12452, #12835).
- **Effects and clipping.** Flatten Transparency, Expand and outlined clipping type preserve clipping by the glyphs and the geometry effects on those outlines (#12891, #12961, #13277). Flatten Transparency finds translucency in a symbol definition drawn by a pattern tile and checks visible pattern-painted clipping-path appearances (#13244).
- **Performance.** Live-effect fills and strokes draw within the visible viewport guard band (#13247, #13251). Unchanged stroke outlines and measured fill-effect geometry can be reused (#13228, #13085). No new timing estimate is available.

### Pending changes and remaining work

- Round Corners retains its existing outline geometry. The curve-to-line corner fix is merged (#2281), and the circular-arc proposal (#2266) was closed to preserve existing artwork. Live Corners supplies true arcs. The clipping-effect bounds fix for grouped separated type paint is merged (#13325). Opacity or blending on an instance of an otherwise opaque symbol in an ordinary pattern tile, including a group containing only such instances, needs separate regression coverage.
- The 3D and Materials catalogue has all named object types. Material library and rendered-mode depth are described in [3D and Materials](three-d.md). The desktop Materials panel supports optional AmbientCG catalogue access (#13072). Named rotation presets through CLI and MCP remain in open PR #11910. Ray tracing remains a separate gap.

## Illustrator effects

| Submenu | Items | Ours | Missing |
|---|---|---:|---|
| Convert to Shape | Rectangle, Rounded Rectangle, Ellipse | 3/3 | — |
| Crop Marks | Crop Marks | 1/1 | — |
| Distort & Transform | Free Distort, Pucker & Bloat, Roughen, Transform, Tweak, Twist, Zig Zag | 7/7 | Free Distort's dialog has a handle on each corner of the object's bounds, moved by dragging or with the arrow keys; Zig Zag's ridges are evenly spaced along each segment (#1558), the ridge on a corner between straight sides stands square to the line between the points one step before and after it (a curved side counts with its direction at the corner), and Smooth points make a continuous wave whose peaks and valleys have handles along the path (#2343), half a step long on straight segments; Roughen with Smooth keeps turn-backs smooth instead of cusps that draw as spikes (#1646); Expand Appearance of a path whose Transform effect makes copies gives a group of one object per copy, each painted as the path, and a second Transform effect's copies nest in a group per copy of the first (#5612); drawn, each copy of a path with a fill and a stroke (or several, an even-odd fill or a partly transparent one) paints below the one before, the fills above covering the strokes of the copies below, instead of one path of every copy (#5920), and a group's copies each hold all its members except guides, the original group on top (#6316); a clipping group, a group with a fill or stroke of its own, a group whose type is kept as type, and a group with a member that carries a geometry, Pathfinder or 3D effect copy each member in its place; Twist's handles follow the rotation's derivative, so a strongly twisted path is a smooth spiral without kinks where its pieces join (#7069, `twist_joins_its_pieces_smoothly`). |
| Path | Offset Path, Outline Object, Outline Stroke | 3/3 | — |
| Pathfinder | Add, Intersect, Exclude, Subtract, Minus Back, Divide, Trim, Merge, Crop, Outline, Hard Mix, Soft Mix, Trap | 13/13 | Trap traps solid, gradient and pattern fills (freeform and contour gradients hide what is below them but don't trap) and spreads each colour's visible area as a whole; the public page gives no default values, so Trap's 0.25 pt, 100% and 40% are VectorCraft's own; Trim, Merge and Crop remove the members' strokes, and Merge joins members with the same fill, as the Pathfinder panel does ([Pathfinder panel overview](https://helpx.adobe.com/illustrator/desktop/manage-objects/reshape-transform-objects/pathfinder-panel-overview.html)); Hard Mix and Soft Mix mix in the color model of the members' fills, by VectorCraft's own formula for Mixing Rate; each of the other Pathfinder effects keeps its own Precision, Remove Redundant Points and Divide and Outline Will Remove Unpainted Artwork, taken from Pathfinder Options when applied and edited in Pathfinder Options opened from its Appearance panel row ([Pathfinder effects](https://helpx.adobe.com/illustrator/desktop/manage-objects/reshape-transform-objects/combine-objects-using-pathfinder-effects.html)) |
| Rasterize | Rasterize… (as a live effect) | 1/1 | — |
| Stylize | Drop Shadow, Feather, Inner Glow, Outer Glow, Round Corners, Scribble | 6/6 | Wide Feather keeps art with an outline sharp and fades corners and narrow parts more than straight sides, matching the drawn look in `.ai` files. A new Feather has `wide` off. The `.ai`, PDF, and EPS editing data stores only the radius, so Feather read from that data has `wide` on. SVG export approximates the wide fade with a filter that fades less than the canvas does around holes or gaps narrower than the radius. When read from SVG markup, the exported wide fade opens as an SVG filter effect. An embedded native document restores Feather with its saved `wide` setting. |
| SVG Filters | Apply SVG Filter… and the filter list | 1/1 | The submenu lists 14 default filters and then the document's own; the public page names no default set, so the set, names and values are VectorCraft's own, and a default is copied into the document when it is applied or edited. A filter that is the object's last effect is written to SVG as a `<filter>` element; otherwise SVG export draws the object as an image. A filter on a turned, skewed or unevenly scaled object in an imported SVG is kept and runs in that object's user space, and SVG export writes it back under the same transform. A blur or drop shadow that blurs more in one direction than another in the document (two different standard deviations, or one in a skewed or unevenly scaled user space) is kept as this effect rather than opened as an even Gaussian Blur or Drop Shadow |
| Warp | Arc, Arc Lower, Arc Upper, Arch, Bulge, Shell Lower, Shell Upper, Flag, Wave, Fish, Rise, Fisheye, Inflate, Squeeze, Twist | 15/15 | each style bends the bounds as one Bézier patch (`version` 1), so Arc's edges are cubic curves close to concentric arcs; warps saved without a version keep the earlier map, where Arc is a circular arc in the object's own proportions (#1578); `strokeBounds` measures a path with its strokes, for Twist too, and `.ai` import sets it where the stored look was made that way |

Document Raster Effects Settings exists. When the 64 million pixel cap on an effect image, or the
32,768 pixel limit on each of its sides, lowers its resolution, PDF export warns once per object with
that limit and the requested and the achieved ppi of the image reduced the most. The requested ppi is
the document's, or that of a finer Rasterize effect
(`crates/engine-tests-files/src/tests/pdfraster.rs`).

## Photoshop effects

| Submenu | Items | Ours | Missing |
|---|---|---:|---|
| Artistic | Colored Pencil, Cutout, Dry Brush, Film Grain, Fresco, Neon Glow, Paint Daubs, Palette Knife, Plastic Wrap, Poster Edges, Rough Pastels, Smudge Stick, Sponge, Underpainting, Watercolor | 15/15 (approximate Colored Pencil, Cutout, Dry Brush, Film Grain, Fresco, Neon Glow, Paint Daubs, Palette Knife, Plastic Wrap, Poster Edges, Rough Pastels, Smudge Stick, Sponge, Underpainting, Watercolor) | — |
| Blur | Gaussian Blur, Radial Blur, Smart Blur | 3/3 | — |
| Brush Strokes | Accented Edges, Angled Strokes, Crosshatch, Dark Strokes, Ink Outlines, Spatter, Sprayed Strokes, Sumi-e | 8/8 | — |
| Distort | Diffuse Glow, Glass, Ocean Ripple | 3/3 | — |
| Pixelate | Color Halftone, Crystallize, Mezzotint, Pointillize | 4/4 | — |
| Sharpen | Unsharp Mask | 1/1 | — |
| Sketch | Bas Relief, Chalk & Charcoal, Charcoal, Chrome, Conté Crayon, Graphic Pen, Halftone Pattern, Note Paper, Photocopy, Plaster, Reticulation, Stamp, Torn Edges, Water Paper | 14/14 (approximate Bas Relief, Chalk & Charcoal, Charcoal, Chrome, Conté Crayon, Graphic Pen, Halftone Pattern, Note Paper, Photocopy, Plaster, Reticulation, Stamp, Torn Edges, Water Paper; Chalk & Charcoal, Conté Crayon, Graphic Pen, Note Paper and Water Paper defaults unverified) | — |
| Stylize | Glowing Edges | 1/1 | — |
| Texture | Craquelure, Grain, Mosaic Tiles, Patchwork, Stained Glass, Texturizer | 6/6 | — |
| Video | De-Interlace, NTSC Colors | 2/2 | — |
| Effect Gallery | the combined browser and stack dialog | 1/1 (Effect › Effect Gallery…, #2883: six categories, per-filter settings, ordered stack with add/reorder/hide/remove, live canvas preview, one undo step; a thumbnail for each filter and a preview area inside the dialog, both an original landscape drawing passed through the filter, [Filter Gallery overview](https://helpx.adobe.com/photoshop/desktop/effects-filters/get-started-with-filters/filter-gallery.html); `dialogs::effect_gallery::tests::stack_ok_is_one_undo_step`, `stack_preview_is_one_interaction`, `gallery_shows_thumbnails_and_an_in_dialog_preview`) | — |

The pixel-filter pipeline (`vectorcraft_effects::pixel`) is in place: each new filter is one function, a
catalogue row, a menu entry and translations. Measured throughput: 0.7–1.2 agent hours per filter
(see [calibration](target-app-parity.md#calibration)). Every Photoshop-style filter is in the catalogue, and the Effect
Gallery dialog shipped (#2883), with a thumbnail for each filter and a preview area inside the dialog. Both use an original landscape drawing passed through the filter; the canvas preview and the one-undo OK are unchanged.

Film Grain (`artistic.filmGrain`, Effect › Artistic) adds stable monochrome noise to shadows and
midtones, with Grain, Highlight Area and Intensity sliders, live preview and appearance editing.
Its smooth grain field follows translations, preserves transparency and stays in document units;
zoomed-out rendering uses bounded approximate footprint filtering. Changing the bounds shifts
the pattern. Command exports bake it to an image in SVG and PDF, while the native document keeps the effect editable. Behaviour is an original visual
approximation based on [Illustrator's public effects reference](https://helpx.adobe.com/illustrator/using/summary-effects.html)
and the [public Artistic filters guide](https://helpx.adobe.com/photoshop-elements/using/artistic-filters.html),
not a pixel-identical proprietary implementation. Intensity is interpreted as highlight strength and
quieter highlight grain. Grain strength stays even across shadows and midtones and rolls off above
mid-grey to a quarter-strength floor at full Intensity before highlight headroom; cream retains
soft grain, black takes light speckles and white stays clean. The tonal curve and endpoint behaviour
are interpretations, not verified proprietary behaviour. Saturated colour channels may clip. The parameter
ranges and defaults are chosen for VectorCraft, not asserted as measured proprietary defaults.

Cutout (`artistic.cutout`) follows the same two public references, with the `craft-cutout` crate of craft-libs. It
splits the object's tones (the mean of red, green and blue) into Number of Levels steps and makes each connected
area of one step a flat piece in the average color of that area. Colors of one tone that touch share a piece,
whatever their hue. Parts that are separate on the traced copy keep their own colors, except in art such as many
rings in one another, which is traced together. A single covered raster pixel covers a cell, so parts less than
two points apart can count as touching on a one-point grid. Pieces below the Edge Simplicity area join a neighbor.
The area is measured in pixels of the traced copy. At the default it is 100 square points when the object's raster
covers up to about 2 million square points, and more for a larger raster. The outlines are straight-sided, simpler
with Edge Simplicity and closer to the art with Edge Fidelity. The traced copy has one pixel per point, or fewer
for larger rasters, and the pieces are filled at the raster's own size. Their edges are sharp, and the sizes are
the same at any zoom and Document Raster Effects resolution. At fewer than two raster pixels per point, a blend
along a straight edge can remain as a line a point wide. In a CMYK document the pieces are cut once from the screen
colors and the result is separated, so all the plates hold the same shapes, and black ink alone can come out as a
mix of inks. Cutout keeps coverage and uses the generic effect dialog with live preview. Art below about 6% opacity
stays as it is only where it does not run on from more opaque art.
Ranges and defaults are chosen for VectorCraft. Evidence: `crates/effects/src/pixel/cutout.rs`,
the `artistic_*` and `cutout_*` tests in `crates/effects/src/pixel/tests.rs`, and
`artistic_settings_survive_a_save_and_open` in `crates/engine-tests-paint/src/tests/rasterfilters.rs`.

Colored Pencil, Neon Glow, Plastic Wrap, Poster Edges, Rough Pastels and Underpainting (`artistic.coloredPencil`,
`artistic.neonGlow`, `artistic.plasticWrap`, `artistic.posterEdges`, `artistic.roughPastels`,
`artistic.underpainting`) draw the object again from its tones and edges, with original algorithms and ranges and
defaults chosen for VectorCraft. They keep coverage, paint nothing outside the object, and work in document units
at any Document Raster Effects resolution.
- Colored Pencil (Pencil Width 1–24, default 4; Stroke Pressure 0–15, default 8; Paper Brightness 0–50, default
  25): crossed diagonal lines on the dark side of edges and in busy areas. Strokes are left out over colors that are
  lighter than those around them. An outline inside the object's bounds is an edge; the sides of an image are not. The
  bands along edges widen with Pencil Width, and more paper shows through them at a lower Stroke Pressure. Flat areas
  stay as gray paper, from black at Paper Brightness 0 to white at 50.
- Neon Glow (Glow Size -24–24, default 5; Glow Brightness 0–50, default 15; Color, default blue): the object
  in grays. From size 0 up the light areas glow around darker ones and go dark farther in; below 0 the dark areas
  glow.
- Plastic Wrap (Highlight Strength 0–20, default 15; Detail 0–15, default 9; Smoothness 1–15, default 7): a shiny
  film that bulges over the middle of the object and folds along its edges. It is white where it shines and grays
  the colors beside its highlights. Detail lets fainter edges fold it, and Smoothness widens the folds. An
  object's outline does not fold it.
- Poster Edges (Edge Thickness 0–10, default 2; Edge Intensity 0–10, default 1; Posterization 0–6, default 2):
  2^(Posterization + 1) even steps of tone above black, in the object's own hues, with black lines on the darker
  side of its edges and inside its outline. A tone is a color's largest channel, so pure hues and white meet
  without a line.
- Rough Pastels (Stroke Length 0–40, default 6; Stroke Detail 1–20, default 4; Relief 0–50, default 20; Light
  Direction, default Bottom): colors dragged up to the right in strokes that the surface breaks up: its raised parts
  keep the object's own colors. White paper is dragged in from the parts of the object's bounds that it does not
  cover. Stroke Detail sets how much each stroke stands out from those beside it, and Relief how sharply the surface
  breaks them up. Flat areas show the surface only faintly.
- Underpainting (Brush Size 0–40, default 6; Texture Coverage 0–40, default 16; Relief 0–50, default 4): soft
  brushwork that leaves out narrow marks lighter or darker than what is around them, and lets a mark that differs only
  in hue run into its ground. Only what the object covers counts, so a thin line by
  itself keeps its color. The surface shows within the brush's reach of an edge between two tones (a color's largest
  channel), and not between two hues that are as light as each other. At a high Relief it breaks the edge up into light
  and dark dashes.

Tests: `pixel::tests_drawn::*` and `tests_rasterfilters`.

Dry Brush, Fresco, Paint Daubs and Palette Knife (`artistic.dryBrush`, `artistic.fresco`,
`artistic.paintDaubs`, `artistic.paletteKnife`) repaint the object in flat patches, with original
algorithms and ranges and defaults chosen for VectorCraft. They keep coverage and read only pixels the object
covers. Art below about 6% opacity is too faint to repaint and stays as it is, unless other art lies beside it.
The tone of a color is its largest channel, so Fresco and Watercolor draw no dark border between white and a
pure color. Both spread the tones of the whole object, so a zoomed-in view draws them from a raster of all of
it, as with Cutout. In a CMYK document they leave the tones of the black ink unspread, except in Separations
Preview, which filters screen colors.
- Dry Brush (Brush Size 1–10, default 2; Brush Detail 0–10, default 8; Texture 1–3, default 1): small dabs
  that meet at crisp borders, wider with Brush Size and narrower with Brush Detail. Texture strengthens their
  colours.
- Fresco (Brush Size 1–10, default 2; Brush Detail 0–10, default 8; Texture 1–3, default 1): short, coarse
  dabs on dark plaster. The darkest fifth of the object's tones turns black and the lightest fifth white, and
  busy areas darken, more with Texture. A tone that fills over four fifths of the object stays.
- Paint Daubs (Brush Size 1–50, default 8; Sharpness 0–40, default 7; Brush Type): thick dabs in which lighter
  paint covers darker. The two rough brushes add light or dark bristle marks, the two wide ones paint flatter,
  wider dabs, which become square as the view is rotated towards the diagonal, and Sparkle adds bright specks
  on light areas.
- Palette Knife (Stroke Size 1–50, default 25; Stroke Detail 1–3, default 3; Softness 0–10, default 0): broad
  patches, each of the commonest tone around it, their hues blended over as wide a window. Less Stroke Detail
  rounds their outlines and Softness blurs them.

Tests: `pixel::tests_patches::*` and `tests_rasterfilters`.

Smudge Stick (`artistic.smudgeStick`), Sponge (`artistic.sponge`) and Watercolor (`artistic.watercolor`),
Effect › Artistic, are original visual approximations from the public descriptions in
[Illustrator's effects reference](https://helpx.adobe.com/illustrator/using/summary-effects.html) and the
[public Artistic filters guide](https://helpx.adobe.com/photoshop-elements/using/artistic-filters.html), not
pixel-identical copies. Each has live preview, appearance editing, document-unit patterns that follow the
object, bounded work per pixel and kept coverage (they paint nothing outside the object), and bakes to an
image in SVG and PDF. Ranges and defaults are chosen for VectorCraft, not asserted as measured.
- Smudge Stick (Stroke Length 0–10, Highlight Area 0–20, Intensity 0–10): dark areas smudged along short
  diagonal strokes; light areas smudged with strokes twice as long and lightened towards white.
- Sponge (Brush Size 0–10, Definition 0–25, Smoothness 1–15): flat, crisp-edged blobs a little lighter and
  darker than the object's colours, in the same hue. Definition sets their contrast. A larger Brush Size or
  Smoothness makes the blobs larger or simpler and keeps less detail.
- Watercolor (Brush Detail 1–14, Shadow Intensity 0–10, Texture 1–3): flat, round washes with darker borders,
  larger as Brush Detail falls, the object's tones spread from black to white. Shadow Intensity turns more of
  the dark tones black. Texture above 1 draws tide lines beside the edges and brightens the paper there. An
  object of a single color keeps it.

Tests: `pixel::tests_paint::*`, `tests_rasterfilters`, `dialogs::tests::raster_filter_dialogs_*`,
`tests_labels::effect_menu_lists_the_artistic_filters_*` and the `command_sweep` structured junk.

Near white, highlight headroom can limit grain equally at every Intensity; highlight lift still
depends on Intensity when Highlight Area is nonzero.
The two rotated, variance-normalised noise layers can leave a faint diagonal weave at high
magnification. Removing that remaining direction would require a more expensive field; the
current implementation keeps bounded per-pixel work. Film Grain is still slower than Texture
Grain (Regular), particularly when its wider footprint needs four samples.
Calibration on uniform grey at Grain 20, using 32×32 fine samples per coarse pixel, measured
grain standard deviation within about 15% of the dense area average at pixel widths of 2, 4
and 8 document units (ratios 1.13, 0.89, 0.85). This is evidence for the bounded approximation,
not an accuracy guarantee for arbitrary artwork. Tests: `pixel::tests::film_grain_*`,
`tests_rasterfilters`, `tests_adjust::film_grain_dialog_*` and `tests_labels::effect_menu_lists_the_artistic_filters_*`.

Smudge Stick (`artistic.smudgeStick`), Sponge (`artistic.sponge`) and Watercolor (`artistic.watercolor`),
Effect › Artistic, are original visual approximations from the public descriptions in
[Illustrator's effects reference](https://helpx.adobe.com/illustrator/using/summary-effects.html) and the
[public Artistic filters guide](https://helpx.adobe.com/photoshop-elements/using/artistic-filters.html), not
pixel-identical copies. Each has live preview, appearance editing, document-unit patterns that follow the
object, bounded work per pixel and kept coverage (they paint nothing outside the object), and bakes to an
image in SVG and PDF. Ranges and defaults are chosen for VectorCraft, not asserted as measured.
- Smudge Stick (Stroke Length 0–10, Highlight Area 0–20, Intensity 0–10): dark areas smudged along short
  diagonal strokes; light areas smudged with strokes twice as long and lightened towards white.
- Sponge (Brush Size 0–10, Definition 0–25, Smoothness 1–15): flat, crisp-edged blobs a little lighter and
  darker than the object's colours, in the same hue. Definition sets their contrast. A larger Brush Size or
  Smoothness makes the blobs larger or simpler and keeps less detail.
- Watercolor (Brush Detail 1–14, Shadow Intensity 0–10, Texture 1–3): flat, round washes with darker borders,
  larger as Brush Detail falls, the object's tones spread from black to white. Shadow Intensity turns more of
  the dark tones black. Texture above 1 draws tide lines beside the edges and brightens the paper there. An
  object of a single color keeps it.

Tests: `pixel::tests_paint::*`, `tests_rasterfilters`, `dialogs::tests::raster_filter_dialogs_*`,
`tests_labels::effect_menu_lists_the_artistic_filters_*` and the `command_sweep` structured junk.

Bas Relief, Chrome, Note Paper, Plaster and Torn Edges (`sketch.basRelief`, `sketch.chrome`,
`sketch.notePaper`, `sketch.plaster`, `sketch.tornEdges`, Effect › Sketch; `pixel/sketch_relief.rs`) redraw
the object in grays and keep its coverage. Bas Relief carves it in low relief lit from one of eight
directions: flat areas run from white near the light to black, and the edges have white and black rims
(Detail, Smoothness, Light Direction). Chrome treats its tones as a polished surface whose slopes mirror
other parts of the object (Detail, Smoothness). Note Paper cuts it from a light and a dark grainy paper,
embossed and lit from the top (Image Balance, Graininess, Relief). Plaster raises the dark areas as black
shapes with a lit slope on one side and a dark one on the other, on plaster that runs from white to black
(Image Balance, Smoothness, Light Direction). Torn Edges draws it in black and white with ragged edges (Image
Balance, Smoothness, Contrast). Image Balance is the tone the object is split at: the higher it is, the more
is dark. Sizes are in document points at any Document Raster Effects resolution. The filters are original
visual approximations based on
[Illustrator's public effects reference](https://helpx.adobe.com/illustrator/using/summary-effects.html)
and the [public Sketch filters guide](https://helpx.adobe.com/photoshop-elements/using/sketch-filters.html),
which give no numbers for the ranges and defaults; those are VectorCraft's own. Tests:
`pixel::tests_relief::*`.

Charcoal, Photocopy and Stamp (`sketch.charcoal`, `sketch.photocopy`,
`sketch.stamp`, Effect › Sketch; `pixel/sketch_ink.rs`) redraw the object in black ink on white paper
and keep its coverage. Charcoal hatches dark areas full of detail along both diagonals, with thin
lines around the strokes; flat areas stay paper, outlined where their edge rises to the right and, above
Thickness 1, all the way round inside dark ones beside lighter art (Thickness, Detail, Light/Dark Balance).
Photocopy prints where a pixel is darker than its surroundings, so large dark areas copy darkest along
their edges and fade to paper inside (Detail widens the surroundings, Darkness sets the density of the
black). Stamp reduces the object to solid black and white: the darkest areas print whole and lighter ones
where they are darker than their surroundings, so a large even area beside lighter art prints as an outline (Light/Dark Balance,
Smoothness). Neither filter compares the object with what is transparent around it. Sizes are in document points at any Document Raster Effects
resolution, strokes and noise lie in document space around the object's centre, and all three preview
live. Behaviour is an original visual approximation based on
[Illustrator's public effects reference](https://helpx.adobe.com/illustrator/using/summary-effects.html)
and the [public Sketch filters guide](https://helpx.adobe.com/photoshop-elements/using/sketch-filters.html),
not a pixel-identical proprietary implementation; the parameter ranges and defaults are chosen for
VectorCraft, not asserted as measured proprietary defaults. Tests: `pixel::tests_sketch::*`,
`pixel::tests_ink::*`, `tests_rasterfilters`, `command_sweep`, `dialogs::tests::raster_filter_dialogs_preview_and_apply` and
`tests_labels::effect_menu_lists_the_sketch_filters_*`.

Effect › Sketch › Chalk & Charcoal, Graphic Pen, Reticulation and Water Paper (`sketch.chalkCharcoal`,
`sketch.graphicPen`, `sketch.reticulation`, `sketch.waterPaper`; `pixel/sketch.rs` and
`pixel/brushstrokes.rs`) keep the object's coverage and draw nothing beyond it. Chalk & Charcoal draws the
light areas in strokes of white chalk that rise to the right and the dark areas in strokes of black
charcoal that fall to the right, on mid-gray paper. Graphic Pen fills the dark areas with black ink, leaves
the light ones white and breaks the midtones into fine lines. Reticulation breaks the shadows into dark
clumps between darker cracks and leaves light areas lightly speckled; at the default levels an object of nearly
even dark or middle tones stays dark.
Water Paper blends the object's colors into each other, and the white of what it leaves open within its bounds
into them, farther along its horizontal and vertical fibers than across them. The dark ones creep farthest along two
rows of fibers in four, which leaves a regular grid of threads. Sizes are in document
points at any Document Raster Effects resolution. The filters are original visual approximations guided by
the same public pages; the ranges and defaults are VectorCraft's own. Tests: `pixel::tests_ink::*`.

Effect › Sketch › Halftone Pattern (`sketch.halftonePattern`) redraws the object in grays under a soft
screen of dots, lines or rings, with its darkest tones black and its lightest white (what it leaves open within
its bounds counts as white; an object of nearly even tones keeps them); the marks repeat every 4 × Size + 2 points and Contrast 50 draws pure black and white. It is an original filter guided by [Illustrator's public Sketch effects summary](https://helpx.adobe.com/illustrator/using/summary-effects.html)
and [effects overview](https://helpx.adobe.com/illustrator/using/effects.html) (at any Document Raster Effects resolution).
The public help pages name each control but publish no numeric defaults or slider limits; VectorCraft's ranges
follow those control names and the halftone behaviour described there, while dialog defaults are chosen
for VectorCraft and are not verified against proprietary defaults. Evidence: `crates/effects/src/pixel/sketch.rs`,
`halftone_*` in `crates/effects/src/pixel/tests.rs`, `SKETCH` and
`halftone_pattern_settings_survive_a_save_and_open` in `crates/engine-tests-paint/src/tests/rasterfilters.rs`, and
`tests_labels::effect_menu_lists_the_sketch_filters_between_sharpen_and_stylize`.

Effect › Sketch › Conté Crayon (`sketch.conteCrayon`; `pixel/sketch.rs`) redraws the object in a dense
black crayon where it is dark and a pure white crayon where it is light, on mid-gray paper, as
[Illustrator's public effects summary](https://helpx.adobe.com/illustrator/using/summary-effects.html) describes
(black for dark areas, white for light areas). Its controls follow the public
[Photoshop filter reference](https://helpx.adobe.com/photoshop/using/filter-effects-reference.html) and the
[Photoshop Elements Sketch filters guide](https://helpx.adobe.com/photoshop-elements/using/sketch-filters.html)
(foreground and background levels, texture options): Foreground Level and Background Level (0–20) set how far
each crayon reaches into the midtones; Texture (Brick, Burlap, Canvas, Sandstone, the surfaces Texturizer
draws), Scaling, Relief, Light Direction and Invert make the paper's tooth: the slopes facing the light take
more white and those behind them more black, in long marks across the light. The public pages publish no
slider ranges or defaults, so those are VectorCraft's own; an original approximation. Tests:
`pixel::tests_sketch::conte_crayon_*`, `pixel::tests_ink::*`, `tests_rasterfilters`, `command_sweep`,
`dialogs::tests::raster_filter_dialogs_preview_and_apply` and
`tests_labels::effect_menu_lists_the_sketch_filters_between_sharpen_and_stylize`.

## 3D and Materials

| Item | Ours |
|---|---|
| Revolve | initial: live, editable profile, rotation presets in the dialog and panel, rotation and light gizmos, default-on Cap with continuous curved rims that also closes a partial sweep's cut sides, smooth vector shading and round seam joins, overlapping faces drawn in the order of their depths where they overlap, a ring of them broken at one of its own faces, SVG/PDF output, Expand Appearance ([revolve.md](revolve.md), #846) |
| Extrude & Bevel, Inflate, Rotate | initial: live, round seam joins, a ring of overlapping faces broken at one of its own faces (Extrude & Bevel and Inflate), depth, twist, taper, solid or hollow caps, five original bevel shapes and custom bevels drawn as open paths in the bevels file ([add custom bevel paths](https://helpx.adobe.com/illustrator/desktop/special-effects-styles/create-3d-graphics/add-custom-bevel-paths.html), [three-d.md](three-d.md#custom-bevels)), Inflate volume, both sides, twist, taper and cap, Rotate of every fill and stroke, groups and layers turned about one shared axis (#4506), contours that cross, touch or overlap merged first ([three-d.md](three-d.md)), Position presets, rotation and light gizmos, SVG/PDF output, Expand Appearance ([three-d.md](three-d.md)) |
| Materials panel, lighting, ray-traced render | Window › 3D and Materials panel with the object types (Plane, Extrude, Revolve, Inflate) and the Object, Rotation and Lighting settings of the applied effect, Render Settings › Wireframe, which draws the live effect as the edges of its faces, Render Settings › Rendered with Low, Medium and High Quality and Raster Settings…, which draws the solid as one lit image with a depth buffer and, with Shadows on, the shadows of every light with an Intensity above 0, and Quick Actions › Expand as Wireframes ([three-d.md](three-d.md#3d-and-materials-panel)); one to ten directional lights with per-light Color (opaque RGB, white by default), Intensity, Rotation, Height, Softness and neutral Ambient Light, seven computed environments for the surface to reflect with their rotation and intensity ([three-d.md](three-d.md#environment)), Revolve and colored Inflate use smooth vector shading; Extrude & Bevel and Rotate retain planar shading; original Standard, Diffuse, Top Left and Right lighting rigs; in the shaded faces, shadows behind or below the object from the first light, blurred by its Softness ([three-d.md](three-d.md#shadows)), and in Rendered from every light; the Materials tab's Graphics, document symbols mapped onto Extrude & Bevel's caps and onto a plane, moved with an artboard handle, and wrapped around Extrude & Bevel's walls and bevels and around Revolve's side, and carried onto Inflate's puffed front and back ([three-d.md](three-d.md#graphics)); the Materials tab's Properties, Roughness and Metallic from 0 to 1, shaded with glTF 2.0's metallic-roughness BRDF and written into glTF and USD exports ([three-d.md](three-d.md#material-properties)); document and local material libraries with import, apply, delete and export of PBR texture sets, MaterialX and glTF/GLB, and texture sampling in Rendered mode ([three-d.md](three-d.md#material-library)); ray tracing remains a separate gap |
| 3D (Classic): Extrude & Bevel, Revolve, Rotate | Extrude & Bevel (Classic) initial: live, round seam joins, Extrude Depth, Cap, five original bevel shapes and the custom bevels with Height and Bevel Extent In or Out, Position presets and rotation gizmo, Perspective, Wireframe, No Shading, Diffuse and Plastic surfaces with one to ten lights, Light Intensity, Ambient Light, Highlight Intensity and Size, Blend Steps, Black, Custom, Black Overprint or no Shading Color ([Black Overprint](https://web.archive.org/web/20210601162814/https://helpx.adobe.com/pdf/illustrator_reference.pdf#page=188)), Draw Hidden Faces ([create 3D objects](https://helpx.adobe.com/illustrator/desktop/special-effects-styles/create-3d-graphics/create-3d-objects.html)); Revolve (Classic) initial: live, round seam joins, Angle, Cap, Offset from the left or right edge, Position presets and rotation gizmo, Perspective, the same four surfaces, lights, highlight, Blend Steps and Shading Color, groups and layers revolved about one shared axis (same page); Rotate (Classic) initial: live, round seam joins, every fill and stroke turned as one plane, Position presets and rotation gizmo, Perspective, No Shading and Diffuse surfaces with lights, Ambient Light, Blend Steps and Shading Color ([rotate objects in 3D](https://helpx.adobe.com/illustrator/desktop/special-effects-styles/create-3d-graphics/rotate-objects-in-3d.html)); Preserve Spot Colors in all three, unavailable with a Custom Shading Color ([Preserve Spot Color](https://help.adobe.com/archive/en_US/illustrator/cs5/illustrator_cs5_help.pdf#page=260)); all three: a lighting sphere on the Lighting tab whose lights drag, move to the back or front, and are added at the front center or deleted down to one ([lighting options](https://help.adobe.com/archive/en_US/illustrator/cs5/illustrator_cs5_help.pdf#page=272)); all three: the track cube (face, edge, Shift and ring drags, keyboard steps; [three-d.md](three-d.md#track-cube)); Map Art for Extrude & Bevel (Classic) and Revolve (Classic): one document symbol on each numbered surface, surface navigation with visible and hidden marks and a red outline on the artboard, move, scale and rotate on the surface laid out flat, Scale to Fit, Clear, Clear All, Shade Artwork, Invisible Geometry, kept by Expand Appearance and exports, `threeD.mapArt` ([map artwork to a 3D object](https://web.archive.org/web/20210601162814/https://helpx.adobe.com/pdf/illustrator_reference.pdf#page=189)) |
| Turntable (30.0 beta) | none. Future work depends on the shared AI capability and provider integration; no model selection is established. |
| Export 3D objects (OBJ, USDA, glTF) | initial: Asset Export's Export 3D Object, and the 3D and Materials panel's Export 3D Object button (which then shows Asset Export with the new assets selected, [three-d.md](three-d.md#3d-and-materials-panel)), collect an object with Extrude & Bevel, Revolve, Inflate or Rotate as a 3D asset, and Export writes its solids as a USDA (the default), USDZ, glTF or OBJ mesh with a material in each solid's paint color, or a PNG texture of its gradient or pattern (some, such as a contour gradient or a gradient along a stroke, are exported in one color; [mcp.md](mcp.md#3d-assets) lists them) (`assets.add3D`, `assets.set3DFormat`, `assets.export3D`); graphics mapped onto a plane or Extrude & Bevel's caps are exported as PNG textures of those faces, flat and unlit, and the graphics on Revolve's side and on Extrude & Bevel's side as a texture of the side unrolled; the Map Art of Extrude & Bevel (Classic) and Revolve (Classic) is a texture of each mapped surface ([three-d.md](three-d.md#map-art)); every corner carries texture coordinates and a normal, smoothed across a curved bevel and over Inflate's puff ([three-d.md](three-d.md#3d-meshes)); glTF and USD carry each solid's Roughness and Metallic as its roughness and metallic factors ([three-d.md](three-d.md#material-properties)); all four formats carry the textures and factors of library materials, but OBJ leaves out ambient occlusion maps ([three-d.md](three-d.md#material-library)); lighting is not exported ([3D export help](https://helpx.adobe.com/illustrator/desktop/special-effects-styles/create-3d-graphics/export-3d-vector-artwork.html)) |

The `three-d` crate (depends on `geom` and `pathops`, with no UI or GPU dependencies) builds, rotates, projects, shades and depth-sorts the surfaces;
the effects crate turns them into art. Remaining depth includes Substance materials,
ray-traced rendering, exact visibility in the shaded view, the gradients and patterns that 3D export writes in one color, and Render Settings › Rendered for gradients, patterns, mapped graphics and group masks:
20–37 h (estimated 2026-12-22).
Turntable is counted with the generative AI features. In the shaded view, only the first light casts a shadow.

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-11-20 | minor | 3D summary: what's left names base and Substance materials and shadows from lights after the first, as three-d.md documents, and no longer lists angular cut caps, which Revolve's Cap closes ([revolve.md](revolve.md)) (#8312); scores and estimates unchanged |
| 2026-11-17 | minor | Distort & Transform › Twist: handles follow the rotation's derivative, so a strongly twisted path is a smooth spiral instead of pieces meeting at kinks (#7069; `twist_joins_its_pieces_smoothly` in `crates/effects/src/tests.rs`). Scores and estimates unchanged. |
| 2026-11-12 | minor | The seams of Extrude & Bevel, Inflate and Rotate under a white light, and of the faces of Extrude & Bevel (Classic), Revolve (Classic) and Rotate (Classic), went from miter to round joins (the seams of Revolve and of colored lights, and 3D (Classic) Wireframe edges, were already round): no thorns on edge-on facets, and facets with no neighbor now have rounded convex corners ([three-d.md](three-d.md#seams)); scores and estimates unchanged |
| 2026-11-10 | minor | Effect Gallery: each filter has a thumbnail, and the dialog has a preview of the visible stack (or the browsed filter when the stack is empty). Both are an original landscape drawing passed through the filter ([Filter Gallery overview](https://helpx.adobe.com/photoshop/desktop/effects-filters/get-started-with-filters/filter-gallery.html)). The canvas preview and one-undo OK are unchanged. Remaining hours for the gallery's thumbnails and in-dialog preview: 1–2 → none. Counts unchanged (57/57). |
| 2026-11-08 | minor | Extrude & Bevel, Inflate and Rotate merge contours that cross, touch or overlap (a glyph's arm across its stem) before building a solid, so the solid follows the shape as it is filled; others are built as drawn ([three-d.md](three-d.md)); scores and estimates unchanged |
| 2026-11-06 | minor | Extrude & Bevel, Inflate and Rotate apply to a group or layer: a solid for every path, compound path and type in it, all turned about one shared axis as the public documentation describes for groups ([three-d.md](three-d.md#groups), #4506); scores and estimates unchanged |
| 2026-11-06 | minor | The Transform effect's copies of a path or compound path whose fills and strokes stack (a fill and a stroke, several of either, an even-odd fill, or a partly transparent or blended one) are drawn each as an object of its own above the one before, as Expand Appearance makes them, instead of one path of every copy whose fill lay under every copy's stroke (#5920). A single opaque stroke or nonzero fill still draws as one path. Counts unchanged. |
| 2026-11-04 | minor | Expand Appearance of a path or compound path whose Transform effect makes copies gives a group of one object per copy, each with the path's fills and strokes, instead of one compound path of every copy; copies of copies nest (#5612). Counts unchanged. |
| 2026-10-30 | minor | Pixelate › Color Halftone: Max Radius is in pixels of the Document Raster Effects resolution, 4–127 px, as the [filter effects reference](https://helpx.adobe.com/photoshop/using/filter-effects-reference.html) gives it, instead of points (#3260): fine screens are possible at print resolutions (4 px at 300 ppi ≈ 0.96 pt). The dialog and the Appearance panel show it in px whatever the document units; documents saved before (document versions 1 and 2) open with each radius converted, so their dots stay the same size, and a file saved for an older app version (native versions before today's) holds them in points again. Scores unchanged. Tests: `vectorcraft_effects` `color_halftone_sizes_its_dots_in_pixels_of_the_raster_effects_resolution` and `color_halftones_radius_is_in_raster_pixels_not_a_distance`, `vectorcraft_doc` `halftone_radii::tests`, `vectorcraft_format` `halftone_radii_of_older_documents_open_in_pixels`, `vectorcraft_engine` `a_preserve_editing_pdf_opens_with_its_halftone_radius_in_pixels`, `dialogs::tests::color_halftones_max_radius_stays_in_pixels_whatever_the_units`. |
| 2026-10-30 | minor | Effect dialogs: bounded length fields (Color Halftone Max Radius) clamp on commit and visibly reject invalid input (#4638); scores unchanged. |
| 2026-10-23 | minor | Pathfinder › Trap ([trapping](https://helpx.adobe.com/illustrator/using/trapping.html)): the Pathfinder panel's Trap… (`object.pathfinder.trap`, one undo step, the traps grouped above the topmost selected object and selected) and Effect › Pathfinder › Trap… (`pathfinder.trap`, live on groups) add an overprinting strip of the lighter colour inside the darker one where two solid colours meet (Reverse Traps: the darker into the lighter, but not a rich black), with Thickness, Height/Width, Tint Reduction and Traps with Process Color; the effect also has Precision and Remove Redundant Points. Recounted: Hard Mix (#3061) and Soft Mix had shipped, so Pathfinder 11/13 → 13/13 and Illustrator effects 46/50 → 49/50 (SVG Filters remains); remaining 6–10 → 4–8 h. Tests: `vectorcraft_pathops` `trap::tests`, `vectorcraft_effects` `trap::tests` and `group::tests::trap_effect_adds_an_overprinting_strip_above_the_members`, `vectorcraft_engine` `tests_trap`, `panels::pathfinder::tests::trap_opens_its_options_and_ok_traps_the_selection`. |
| 2026-10-22 | minor | The Transform effect has Transform Objects, Transform Patterns and Scale Strokes & Effects, with visible checkboxes (#885); on a fill's or stroke's own Transform effect the last two are still missing. Counts unchanged. |
| 2026-10-22 | minor | G2: the Effect Gallery shipped (#2883): Effect › Effect Gallery… browses the Artistic, Brush Strokes, Distort, Sketch, Stylize and Texture filters, edits each filter's settings, builds an ordered stack (add, reorder, hide, remove) with a live canvas preview, and OK applies it as separate appearance effects in one undo step; remaining: filter thumbnails and a preview area inside the dialog; G2 estimate 4–6 → 1–2 h; Raster effects 82% → 85% (power-user view 49% → 52%), estimated, a modest move because the named missing dialog landed without thumbnails or an in-dialog preview. |
| 2026-10-22 | minor | Stacked geometry effects make at most 2 million anchors of a path (of a type, symbol or image art's paths together) and about 8 million lines to draw: Roughen spaces its points further apart, Zig Zag makes fewer ridges a segment, Free Distort, Twist and the warps split into longer pieces, a result drawn with too many lines is built again with fewer points, and an effect that would still pass either is left out (#3578). Scores unchanged (estimated) |
| 2026-10-22 | minor | G2: Effect › Sketch › Conté Crayon (Foreground Level, Background Level, Texture, Scaling, Relief, Light Direction, Invert; a black crayon in the dark areas and a white one in the light areas on textured mid-grey paper; ranges and defaults unverified VectorCraft choices); measured Photoshop-style filters 57/57, the Effect Gallery remains (4–6 h); Sketch 14/14. |
| 2026-10-21 | minor | 3D: original Standard, Diffuse, Top Left and Right lighting presets; command access, effective-setting recognition and preview/history; scores and estimates unchanged |
| 2026-10-20 | minor | G2: Effect › Sketch › Water Paper (Fiber Length, Brightness, Contrast; colours flow on damp fibrous paper, defaults unverified, #2955); measured Photoshop filters 47/57, Sketch 12/14. |
| 2026-10-20 | minor | G2: Effect › Sketch › Note Paper (Image Balance, Graininess, Relief; embossed tones on fibrous paper); Halftone Pattern and Note Paper parameter ranges follow public control names, numeric defaults are unverified VectorCraft choices (public help gives no numbers); measured Photoshop filters 46/57, Sketch 11/14. |
| 2026-10-19 | minor | Sketch › Chalk & Charcoal, Graphic Pen and Reticulation and Artistic › Plastic Wrap landed (#2972, #2967, #2976, #3034): 36/57 Photoshop effects (estimated; defaults unverified) |
| 2026-10-16 | minor | Zig Zag with Smooth points draws a continuous wave: every peak and valley is a smooth point with handles along the path, a third of the way to the next ridge, so each span follows a half cosine through the path instead of a straight diagonal with rounded tips, also at the ends of open paths and for ridges much taller than they are apart (#2343); score unchanged (estimated) |
| 2026-10-16 | minor | G2: Effect › Artistic › Smudge Stick, Sponge and Watercolor (live, with their documented options; original approximations); measured Photoshop filters 36/57 with Cutout, Neon Glow and Poster Edges, 21 remaining (19–31 h). |
| 2026-10-16 | minor | G2: Effect › Sketch › Bas Relief, Charcoal, Photocopy and Stamp (black ink on white paper, sizes in points at any Document Raster Effects resolution, live preview); measured Photoshop filters 37/57 with Cutout, Neon Glow and Poster Edges, 20 remaining (18–30 h). |
| 2026-10-16 | minor | G2: Effect › Sketch › Halftone Pattern (Size, Contrast, Pattern Type Circle, Dot or Line; black ink on white paper, Size in points at any Document Raster Effects resolution); measured Photoshop filters 30/57, 27 remaining (22–38 h). |
| 2026-10-17 | minor | Colored Inflate: shared membrane normals and smooth RGB vector ramps replace flat polygon bands; channel groups are batched per solid-fill surface. White-light Inflate retains its original polygons, paint composition and seam joins; the 0.05 seam minimum is restored. Scores and hour estimates unchanged. |
| 2026-10-16 | minor | 3D lighting: one to ten directional lights, a selectable light list, Add Light and Delete Light, independent settings and artboard gestures; ambient applied once and smooth RGB vector export; scores and hour estimates unchanged |
| 2026-10-16 | minor | 3D lighting: opaque RGB Color for the shared directional light, with neutral ambient, preview/reset controls and smooth vector Revolve shading; scores and hour estimates unchanged |
| 2026-10-15 | minor | Round Corners rounds corners whose anchor carries a handle (where a curve meets a line, or two curves meet) with the round cut Live Corners uses (#1144), reaching `radius` along each side; before, they were left sharp. Corners between handle-less anchors are rounded as before; score unchanged (estimated) |
| 2026-10-14 | minor | Revolve: automatic smooth vector shading, default-on Cap with continuous curved rims, and bounded seam joins; angular cut sides remain open. Scores and hour estimates unchanged at this rounding |
| 2026-10-14 | minor | Wide drop shadows and glows at high zoom render within the raster budget (#1706); stacked Transform effects are bounded (#1705); 3D effects keep the area a nonzero compound path fills (#1724); pattern tiles redraw when a symbol, pattern or image their art shows changes (#1723) (all #1864). Scores unchanged (estimated) |
| 2026-10-14 | minor | Roughen with Smooth keeps turn-backs smooth instead of making cusps that draw as spikes (#1646, #1643); Scribble draws one zig-zag per region, with no lines across holes and notches; convex shapes are unchanged (#1651, #1648); scores unchanged (estimated) |
| 2026-10-13 | minor | Zig Zag spaces its ridges evenly along each segment, so lines and curves get a regular wave in Corner and Smooth (#1558); Warp › Arc (the effect and Envelope › Make with Warp) bends in the object's real proportions: a circular arc with concentric edges and no fold-over at 100%, so Arc on art that isn't square draws differently from before (#1581, fixes #1578); `effect.apply` and `effect.setParams` give an error for a misspelt or wrongly typed effect parameter instead of running the effect with its default (#1623, #1592); scores unchanged (estimated) |
| 2026-10-13 | minor | 3D lighting takes the documented Intensity, Rotation, Height, Softness and Ambient Light (to 200 %), and a light behind the object; earlier lights read as the same ([three-d.md](three-d.md#lighting)); 3D stays ~25%, 25–45 h |
| 2026-10-13 | minor | 3D Perspective is the documented 0°–160° angle, earlier strengths read as the same view ([three-d.md](three-d.md#perspective)); 3D stays ~25%, 25–45 h |
| 2026-10-13 | minor | Raster effects (blur, shadow, glow, grain) drawn after a pattern, radial or freeform gradient fill export at their place and size (#1541, fixes #1536); scores unchanged (estimated) |
| 2026-10-13 | minor | 3D and Materials: outlined words and other shapes of many small curves take Rotate, Extrude & Bevel and Inflate (curves are sampled by a tolerance; Rotate takes up to 65,536 outline points; #1481); Extrude & Bevel's Twist runs 0° to 360° as the public panel reference gives it, a negative value drawing untwisted (#1524); a twisted extrusion keeps its walls, which were dropped from about 45° (#1525); details in [three-d.md](three-d.md); 3D stays ~25%, 25–45 h (estimated) |
| 2026-10-13 | minor | Inflate takes Twist, Taper and Cap ([three-d.md](three-d.md)); 3D stays ~25%, 25–45 h: materials, lights and shadows are the bulk of what remains |
| 2026-10-12 | minor | Extrude & Bevel, Inflate and Rotate (initial, [three-d.md](three-d.md)); 3D ~8% → ~25%, 45–75 → 25–45 h |
| 2026-10-12 | minor | G2: Artistic › Film Grain added with live controls and raster exports; measured Photoshop filters 29/57, 28 remaining (23–39 h). |
| 2026-10-11 | minor | PDF cap warnings identify original objects after appearance splitting and report the lowest achieved ppi; cap/rendering and scores unchanged |
| 2026-10-11 | minor | Zig Zag's dialog: Size and Ridges per segment sliders, Points as Smooth / Corner radio buttons (#1133) |
| 2026-10-11 | minor | Brush Strokes landed (8 filters): 28/57 Photoshop effects |
| 2026-10-10 | minor | Initial Revolve landed (#846) |
| 2026-10-10 | major | First checklist, counted from the effects catalogue (20/57 Photoshop effects, 44/50 Illustrator effects) |
| 2026-10-28 | minor | Drop Shadow Darkness subtracts the normalized amount from RGB source channels or adds it to CMYK/Gray black before profile conversion and blur; near-100% becomes gray black, with shadow opacity separate. SVG keeps live filters for uniform sRGB sources and renders shadows for other RGB profiles, source models and gradients. Gradient-stop adjustment is an application rule; spot/custom colors and composite-source parity remain open. Scores and estimates unchanged. |
