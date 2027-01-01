# Parity with Adobe Illustrator

Window menu paths on this page are those of the default layout. With Window › Show All Panels in One List on, the panels, bars and libraries are in Window itself, except the type panels other than Fonts and Retype, which stay in Window › Type ([where each one is](progress/window-menu-submenus.md)).

Native saves on Unix flush the destination directory after writing or replacing a file. If the directory cannot be flushed, the save returns an error stating that the file was written. A flush that has not answered after two seconds does not hold the save, which is then reported as done although a power failure or system crash can still undo it; a later error from the flush is not reported. If the system cannot start a thread for the flush, the save waits for as long as the flush takes.

> Status-bar snapping quick access (#8687, #8779): the bottom right offers Smart Guides, Snap to Point and Snap to Grid toggles plus the same live Snapping menu as the Control bar. Both use existing commands. Framework fit ranks omit the direct group first, then the dropdown, before the existing readouts or core status content narrow. The native buttons expose their current selected state. Scores and estimates are unchanged.
> **Assessment last reviewed:** 2026-12-23 (feature areas; the other dimensions 2026-10-10) · [Progress notes](progress/) · [Feature revisions](#feature-revisions) · [Revision history](#revision-history)

> Panel readout copy (#8432, #8826): Info values and paint names, Links information, and named Document Info rows with no separate value follow the guarded immediate-copy policy landed in #9353. A plain first click copies the full value and reports "Copied the value"; accessible activation copies it too. Selectable readouts retain word selection on double-click, Shift/drag selection and keyboard Copy/Cut. Links Location retains #9521's path fitting and full-path tooltip as static text, with the same full-value primary/accessible copy and a native Copy Location button for keyboard use. Scores and estimates are unchanged.
>
> Outline Stroke is available in the canvas context menu when the selection has an outlinable stroke (#5267), excluding the command's protected linked dimensions and plain butt-capped paths that paint no area. Painting round and square caps remain eligible. Scores and estimates unchanged.
>
> Tech Circuit update (2026-11-14): three original procedural brushes; ten built-in brush libraries (G5).
>
> Oversized artboard import update (2026-11-12): Explicit editing-data import retains a single artboard beyond a capped 14,400 pt PDF page (#6865).
>
> Glyphs update (#5514): Alternates for Current Selection applies a variant's OpenType feature to that letter alone (`salt=2`) so an Arabic word stays joined; Entire Font lists unencoded glyphs. A positional variant no supported feature draws can be applied as a glyph choice (#6084). Entire Font uses the selection's font version and variable axes, and the default cell remains available after an unlisted choice even without GSUB alternates. Only Arabic presentation-form characters insert their joining base letter. Scores and estimates unchanged.
>
> SVG physical dimensions update (#5450): explicit SVG Options write width and height in mm, cm, in or pt (#4462), retaining scale independently of coordinate precision, including tiny sizes. Commands accept flat `units` or nested `svg.units`; nested values win and explicit null is rejected. Without an override, export retains the document's units (#864). Responsive omits dimensions; explicit Pixels keeps bare numbers and CSS pixels are 96/in. Scores and estimates unchanged.
>
> **File-font integration status (2026-11-19, #4569):** 56 focused integration tests passed, including wrapped carried-font paragraphs and conflicting glyphs through native reopen. Full workspace CI and other hardening paths remain pending. Type core and file-format scores and estimates unchanged. See [file-font ownership evidence](file-format-parity.md#file-font-ownership-hardening-4569).
>
> Live Paint Bucket update (2026-11-12): one drag fills the faces crossed in the same group (#6373).
>
> Selection update (2026-11-11): path and compound-path interiors follow enabled non-None fill rows, including lower fills beneath a top None row (#6625). Hidden-only interiors miss; zero-opacity fills remain selectable. Cap/join follow-up (2026-11-12): hidden-fill and no-fill stroke hits must respect cap and join geometry; focused cap/join CPU regressions passed. Scores and estimates unchanged.
>
> Vector Halftone preview update (2026-11-10): temporary dot selection marks are hidden, and the bounding box stays available (#6369).
>
> **Text thread overlay update (2026-11-11):** repeated selection lookups share an index when needed (#6543); four focused output controls passed; scores and estimates unchanged.
>
> **Eraser fill update (2026-11-11):** filled open paths without a visible painted stroke retain fill outside the sweep or Alt-drag marquee (#6582); stroked paths retain main behavior; scores and estimates unchanged.
>
> **Flyout update:** 2026-11-06 — resizable icon-strip flyouts and bottom-aligned panel footers (#5713); scores and estimates unchanged.

> Scissors snapping update (2026-11-11): with Alt released, hover and cuts use the Pen's path, alignment, intersection and anchor snaps (#6470). Scores and estimates unchanged.

> **PDF import status (2026-11-14, #6957):** Outlined Indic glyphs retain their full stroke properties; translucent glyphs stay separate, and a soft mask attaches to each glyph separately. Scores and estimates unchanged.

> Blend redraw update (#5179): renderer bounds include spine-placed keys and steps; both focused CPU regressions pass. Scores and estimates unchanged.

> **Gujarati status (2026-11-14, #6613):** 4,673 catalog rows: the original 4,286 remain unchanged; all 387 additions are contributor-reviewed and approved, with 11 wording corrections. Status and error messages: 4,946 `@msg` and 56 `@msgplural` rows (2026-12-02); with 155 menu, label and undo rows added the same day the catalog has 10,890 rows; all machine-assisted, native review pending; `gu` is in `COMPLETE_MESSAGES`. The pinned CI/release fonts include Noto Sans Gujarati as an optional `Gujr` fallback, and since 2026-12-02 the web build fetches it when the interface needs it (`crates/text/web-fonts.txt`, `demand`), so a web build made with `CRAFT_FONTS_DIR` pointing at a craft-fonts checkout that has Noto Sans Gujarati offers Gujarati; a web build without it does not. Scores and estimates unchanged.

The authoritative parity assessment. [`ROADMAP.md`](../ROADMAP.md) summarizes it; [`gaps.md`](gaps.md) is
the work list made from it. Deep areas have their own checklists: [UI and interaction](ui-parity.md),
[file formats](file-format-parity.md), [hardware](hardware-parity.md), [languages](localization-parity.md),
[effects](effects-parity.md) and [type](type-parity.md).

## Feature submission evidence

[Feature submissions](target-app-parity-submissions.md)

### Feature revisions

[Feature revision evidence](target-app-parity-submissions.md#feature-revisions)

<a id="current-status-review-2026-12-22"></a>

<a id="current-status-review-2026-12-28"></a>

## Current status review (2026-12-31)

This review records the main branch of 2026-12-31, open pull requests, and work being built for 0.28.0.
The release-candidate results below keep the dates of their tests.
A merge makes a behavior part of main. Release availability and successful
runtime validation need their own evidence.

### Requested feature cohort

Eight of the following nine tracked reports are closed (**8 of 9, 88.9%**).
Seven closed reports name their merged implementation directly. The eighth,
timed Hold shortcuts, is present in the current shortcut controls and
[command documentation](mcp.md). One report remains open with a partial
implementation.

| Request | Status on main | Remaining scope |
|---|---|---|
| [#11238](https://github.com/storytold/vectorcraft/issues/11238), Blend Options and Make Blend | Merged [#11297](https://github.com/storytold/vectorcraft/pull/11297), closed | Blend opens the options with a live preview and OK makes the blend. |
| [#11075](https://github.com/storytold/vectorcraft/issues/11075), solo separation ink color | Merged [#11711](https://github.com/storytold/vectorcraft/pull/11711), closed | A single ink appears in its own color. |
| [#10857](https://github.com/storytold/vectorcraft/issues/10857), app-wide transparency grid | Merged [#11977](https://github.com/storytold/vectorcraft/pull/11977) and [#10358](https://github.com/storytold/vectorcraft/pull/10358), closed | Preferences set the grid's appearance for every document, and whether documents without a saved choice show it. |
| [#11180](https://github.com/storytold/vectorcraft/issues/11180), Select by Path | Merged [#11304](https://github.com/storytold/vectorcraft/pull/11304), closed | Select by Path tool exists. |
| [#10724](https://github.com/storytold/vectorcraft/issues/10724), circle pie angle guide | Merged [#11621](https://github.com/storytold/vectorcraft/pull/11621), closed | A dragged pie widget shows angle ticks and snaps to them. |
| [#10485](https://github.com/storytold/vectorcraft/issues/10485), timed Hold shortcuts | Closed; current implementation and [#11985](https://github.com/storytold/vectorcraft/pull/11985) documentation | Preference enables timed Hold shortcuts alongside ordinary key mappings. |
| [#9180](https://github.com/storytold/vectorcraft/issues/9180), polygon and star edge length | Merged [#11643](https://github.com/storytold/vectorcraft/pull/11643), closed | Polygon and star size can be specified by edge length. |
| [#8255](https://github.com/storytold/vectorcraft/issues/8255), smart connectors | Merged [#11968](https://github.com/storytold/vectorcraft/pull/11968), closed | Connectors attach to shapes and symbol instances. |
| [#6410](https://github.com/storytold/vectorcraft/issues/6410), live SVG and XML editor | Partial, [#11963](https://github.com/storytold/vectorcraft/pull/11963) and [#12940](https://github.com/storytold/vectorcraft/pull/12940) merged | The SVG Source panel edits IDs, classes, ordinary path geometry and opacity. Broader native document editing through XML remains to be designed. |

This closure rate measures these nine requests only. The headline breadth,
depth and readiness figures below use different denominators. Breadth comes from the
scored pass of 2026-12-23. The 2026-12-31 depth score uses the full feature-area table.
[Readiness](#ready-for-real-work) uses 16 areas with discounts for mainstream work and weighted
dimensions for full Illustrator use. Requests like these nine do not change the scores.

### Current built-in inventory

The current built-in tool catalog contains **115 entries** (104 in toolbar
groups and 11 in separate add-on groups). The built-in effect catalog contains
**135 definitions**, of which 56 appear in its pixel-effect classification.
These counts include VectorCraft-specific add-ons and omit installed plug-in
entries. They measure current catalog coverage. Matching the corresponding
reference workflows and validating their interactions and output requires a
separate assessment.

### Release-candidate behavior review (0.28.0 RC20, 2026-12-22)

[VectorCraft 0.28.0 RC20](https://github.com/blamejs/next.vectorcraft.cloud/releases/tag/v0.28.0-rc.20)
exposes **1,772 built-in command entries**. The effect catalog reports 134
entries, of which 63 carry its runtime raster flag. This flag counts a different
property from the 56 pixel-classified definitions in the source inventory above.
These inventories measure availability. The following representative workflows
record behavior observed in the candidate, independently of newer changes on main
and pending pull requests.

Twenty of the 23 feature-area rows below have at least one observed
command or output result. Three rows have no runtime sample. The coverage is
uneven across areas and does not establish a comparative depth score.

| Feature area | Observed behavior in RC20 | Coverage still required |
|---|---|---|
| Selection, transform and align | Moving a rectangle 40 pt right and 10 pt up preserves its 100 × 60 pt size and places it at (50, 10). | Selection hits, modifiers, align and distribute interactions. |
| Drawing tools | Polygon and Star accept edge lengths of 30 and 24 pt respectively, with the expected six and ten edges. A cubic path translates with all points preserved. Draw Behind places a new ellipse behind existing artwork, and Draw Normal places the next rectangle on top. SVG paint order matches this order. | Pen handle gestures, freehand drawing, Shaper and tool modifiers. |
| Path operations | Unite combines overlapping rectangles into one 120 × 60 pt outline. Joining open paths retains the first path and its paint. | Shape Builder, Live Paint, complex Pathfinder inputs and native gestures. |
| Color, swatches, gradients, patterns and mesh | A linear fill retains three gradient stops and the specified gradient vector. | Color management, patterns, mesh and Recolor Artwork. |
| Strokes, brushes and width profiles | Variable width retains the requested asymmetric factors on a 4 pt stroke and its closed-path start. Outline export succeeds. | Brush behavior, stroke caps and joins, Width tool gestures and complex paths. |
| Appearance, transparency, graphic styles and masks | A named style captures a blue fill and applies it to a second rectangle. Both exported SVG rectangles have the same fill. | Mixed appearance stacks, transparency, masking and Properties interactions. |
| Type core | A text object changes from 18 to 24 pt, with its bounds increasing in proportion. The SVG preserves the text, size, underline and chosen fill. | Shaping, bidirectional text, threaded stories and native text interactions. |
| Advanced type | English spelling flags a misspelled word and accepts its correction. Arial exposes populated glyph categories and two alternates for a selected letter. Applying an alternate preserves the text, undo restores the default, and redo and reopen retain the choice. Ruby text, vertical orientation and custom Kinsoku settings persist through native reopen with identical PNG output. | Native Glyphs, spelling and East Asian controls, visual CJK typography, font variation and broader language coverage. |
| Symbols, blends, envelopes, Repeat and perspective | A static symbol has two placed instances and retains its centered registration. A two-object blend reports four specified steps and page orientation. | The combined Blend dialog, symbol marks, envelope editing, Repeat, and perspective interactions. |
| Image Trace, graphs and image tools | A column graph accepts new data on the existing object and exports SVG. A three-color trace ignoring white yields two colored paths with eight anchors. Expand retains two paths and Release restores the source image. | Graph geometry, labels, advanced tracing, and image fidelity. |
| Live vector effects | Arc Warp can be applied and removed from a rectangle. Its effect entry exists until removal. | Effect settings, appearance-stack ordering and visual fidelity. |
| 3D and Materials | Extrude & Bevel can be added as a visible live effect. | Render geometry, materials, lighting, ray tracing and Turntable. |
| Raster effects | Gaussian Blur can be applied and removed from a rectangle. Its effect entry exists until removal. | Pixel output, parameter ranges, resolution-dependent behavior and the Effect Gallery. |
| Layers, artboards and document setup | A nested layer retains its ellipse and the default layer retains its rectangle. Two different-size artboards retain their names and positions. | Layer selection, isolation, artboard interactions and document setup combinations. |
| View and navigation | No navigation workflow measured in this candidate pass. | Native zoom, pan, fit, display modes and navigation interaction fidelity. |
| File formats | A simple SVG rectangle retains its coordinates and size through import and re-export. Native reopen preserves the sample's object order; PDF and PNG export succeed. | Real-file corpus, editable PDF and AI fidelity, color and round-trip appearance. |
| Guides, grids, smart guides, snapping and rulers | A vertical guide created at 72 pt is listed at 72 pt. | Interactive rulers, guide edits, snapping thresholds and grid display. |
| Export for Screens, Asset Export, slices and Save for Web | A 120 × 80 pt sample exports to native, SVG, PDF and PNG. The PNG is 120 × 80 pixels. | Multiple assets, preset and scale combinations, slices and Save for Web interactions. |
| Print, color management and separations | Turning on Separations Preview for Cyan alone reports just that plate visible and single-plate ink color enabled. | Visual ink color, proofing, overprint, flattening and printer output. |
| Automation | A sequence of document edits and exports completes successfully. | Actions recording and playback, Variables data sets, and batch interaction workflows. |
| User interface chrome | No native panel interaction assessment in this candidate pass. | Panels, menus, workspaces, accessibility and preferences. |
| Libraries, Links and Package | A symbol library saved from one document opens in another. Its placed symbol retains the static type and original registration. | Linked resources, packaging, panel interactions and libraries containing complex resources. |
| Generative AI | No generation workflow measured in this candidate pass. | Shared provider capabilities and verified generation workflows. |

The corresponding product workflows for [symbol creation and placement](https://helpx.adobe.com/in/illustrator/desktop/manage-objects/traces-mockups-symbols/create-and-place-symbols.html),
[graph creation](https://helpx.adobe.com/in/illustrator/desktop/automate-visualize-data/visualize-data/create-graphs.html),
and [editable effects](https://helpx.adobe.com/illustrator/desktop/special-effects-styles/apply-filter-effects/apply-and-modify-effects.html)
provide useful behavioral expectations. These sample results establish individual
command and output behavior. They are not part of the weighted depth score below,
and the interaction-fidelity estimate retains its historical assessment date
until the remaining workflows receive comparable coverage.

### Release-candidate follow-up (0.28.0 RC21, 2026-12-22)

[VectorCraft 0.28.0 RC21](https://github.com/blamejs/next.vectorcraft.cloud/releases/tag/v0.28.0-rc.21)
exposes 1,773 built-in command entries, including the new Add Font Files command
for a browser session. The following additional behavior has been verified.

| Workflow | Observed behavior in RC21 |
|---|---|
| Drawing, Pathfinder, Join and paint | Polygon and Star edge lengths, a translated cubic path, Unite, joined paths, asymmetric width profiles and a three-stop linear gradient retain their geometry and paint through native save and reopen. The exported drawing geometry matches RC20. |
| Repeat and Blend | Grid, radial and mirror repeats retain six, four and two copies respectively, their editable kinds and their bounds through native reopen. A blend with inside and centered strokes has a 280 × 94 pt visual marked extent that moves by the same (300, 100) pt translation as the blend. |
| Type and Image Trace | Vertical Japanese type, Ruby, Kinsoku membership, spelling and raster tracing retain their representative RC20 results. Raster Retype ranks Source Sans 3 Bold first for a sample drawn in that font, without altering the selected image. |
| Variable CFF2 font export | A two-master cubic weight family exports an OTF with a 400–900 weight axis and the drawn master extents. Reimport yields an editable closed cubic outline and reports that variable-axis and layout information is omitted in that outline import. |
| Browser session fonts | Type › Add Font Files accepts a bundled Noto Sans Gujarati font and reports nine faces added for the session. Its variable family appears in the Character picker, applies to point text, and renders the Gujarati sample at 36 pt. |

In two 50,000-path comparisons, the 400% zoom render takes 19.18–21.82 ms
in RC21 against a 16 ms budget. Native document opening takes 322.82–336.43 ms
against 300 ms. Fit and pan meet their 100 ms budgets at the lower measured
load and exceed them at the higher load. RC20 also exceeds the zoom and open
budgets in both comparisons. Further performance profiling remains necessary.

For the same 50,000-path document, the RC21 median native save with default
PDF and preview options is 1,174 ms, with reopen at 407 ms. Disabling both
PDF and preview reduces save time to 130 ms, with reopen at 369 ms. Compressed
native files also reopen above 300 ms. RC20 has the same native payload sizes
for each option and also exceeds the open budget. The native save and open
measurements were taken at different system loads across the two releases, so
the differences require further measurement.

A complete runtime and interaction-fidelity assessment still requires
native gestures and view navigation, broader visual fidelity, accessibility,
dialog behavior, and generative-provider workflows. Persistence of added browser
fonts across browser reloads is also outstanding.

### Other changes now on main

- The object context menu includes Expand and Expand Appearance
  ([#13419](https://github.com/storytold/vectorcraft/pull/13419)). Its available
  actions follow selection eligibility.
- Quick Actions has a separate dockable panel
  ([#13351](https://github.com/storytold/vectorcraft/pull/13351)), and menu
  toggles can use fixed labels with checkmarks
  ([#13343](https://github.com/storytold/vectorcraft/pull/13343)). Artboard
  Properties exposes Guide Label color
  ([#13454](https://github.com/storytold/vectorcraft/pull/13454)).
- Retype can open its panel from the Type and context menus
  ([#13461](https://github.com/storytold/vectorcraft/pull/13461)) and rank
  installed fonts for readable raster lettering
  ([#13471](https://github.com/storytold/vectorcraft/pull/13471)). The ranking
  feature uses the existing matching workflow.
- Settings exports include the date in suggested filenames
  ([#13331](https://github.com/storytold/vectorcraft/pull/13331)); a web user can
  add font files for the current browser session
  ([#13217](https://github.com/storytold/vectorcraft/pull/13217)).
- The Attributes flyout activation
  ([#13423](https://github.com/storytold/vectorcraft/pull/13423)) and shortcut
  editor compact layout ([#13485](https://github.com/storytold/vectorcraft/pull/13485))
  have corrective commits on main. The Locate Object offscreen regression
  ([#13466](https://github.com/storytold/vectorcraft/pull/13466),
  [#13492](https://github.com/storytold/vectorcraft/pull/13492)) is also present;
  the original user report is closed.

### Area-by-area review (2026-12-31)

All 23 feature areas have a current status entry. The middle column gives
examples of merged work or existing behavior. The last column names what is in
open pull requests or being built for 0.28.0, and the documented features that
are still missing, in the short form of each area's "Main gaps" list under
[Feature-area details](#feature-area-details).
Performance changes count as improvements to existing workflows.

| Area | Current main or existing workflow | Remaining work |
|---|---|---|
| Selection, transform and align | A preference selects blends and envelopes only where their artwork paints ([#13099](https://github.com/storytold/vectorcraft/pull/13099)); flips and the Scale and Reflect tools follow the page while the bounding box is turned, and an option keeps the box square to the page ([#15190](https://github.com/storytold/vectorcraft/pull/15190), [#15786](https://github.com/storytold/vectorcraft/pull/15786)); options let the arrow keys move picked direction handles ([#16109](https://github.com/storytold/vectorcraft/pull/16109)) and set the Shift step of a rotation ([#16322](https://github.com/storytold/vectorcraft/pull/16322)); Use Preview Bounds, Align by Optical Center and Align to Glyph Bounds from the Properties panel and the Control bar ([#16084](https://github.com/storytold/vectorcraft/pull/16084)) | No missing feature is known. In open pull requests: a Transform Each switch that transforms each selected object about its own center while a key object is set ([#16942](https://github.com/storytold/vectorcraft/pull/16942)), and Transform Again for moved or copied artboards ([#17079](https://github.com/storytold/vectorcraft/pull/17079)) |
| Drawing tools | Polygon and star edge lengths ([#11643](https://github.com/storytold/vectorcraft/pull/11643)); the Pen changes the length of the outgoing handle alone with Cmd/Ctrl ([#14418](https://github.com/storytold/vectorcraft/pull/14418)); the Blob Brush's Angle, Roundness and Size vary at random or with the pen ([#14183](https://github.com/storytold/vectorcraft/pull/14183)); an option for the Line Segment, Arc, Pencil and Paintbrush tools to continue and join open paths ([#16043](https://github.com/storytold/vectorcraft/pull/16043)); with precise cursors, the Blob Brush and the Eraser show the outline of the brush around the crosshair ([#16870](https://github.com/storytold/vectorcraft/pull/16870)) | No missing feature is known |
| Path operations | Live Paint Bucket and Selection options in the Properties panel ([#13694](https://github.com/storytold/vectorcraft/pull/13694)); Live Paint places gradients and swatches on each face and edge ([#15484](https://github.com/storytold/vectorcraft/pull/15484)); Divide, Trim, Merge and Crop follow the raised areas of an Intertwine group ([#15322](https://github.com/storytold/vectorcraft/pull/15322)); Join makes one closed path of two paths that meet at both ends ([#16036](https://github.com/storytold/vectorcraft/pull/16036)); a Parallel Offset tool and panel offset a path to one side ([#15590](https://github.com/storytold/vectorcraft/pull/15590)); the Shared Points tool adds and deletes anchors on every overlapping path ([#16152](https://github.com/storytold/vectorcraft/pull/16152)) | No missing feature is known |
| Color, swatches, gradients, patterns and mesh | Dithered and many-stop spot gradients keep their plate in PDF ([#15442](https://github.com/storytold/vectorcraft/pull/15442)), and spot gradients along and across strokes keep their inks between the stops in PDF and EPS ([#16959](https://github.com/storytold/vectorcraft/pull/16959)); the Eyedropper samples a color outside the window ([#14158](https://github.com/storytold/vectorcraft/pull/14158)); gradient midpoints can mix along a smooth curve ([#15236](https://github.com/storytold/vectorcraft/pull/15236)); the Fill and Stroke popovers have an eyedropper button ([#15845](https://github.com/storytold/vectorcraft/pull/15845)); the Advanced Find & Replace Art panel finds art by its colors and other attributes and changes it ([#16191](https://github.com/storytold/vectorcraft/pull/16191)) | Missing: spot plates in some PDF gradients, freeform and mixed spot gradients in SVG. In open pull requests: the Eyedropper's Sampling Ring ([#1934](https://github.com/storytold/vectorcraft/pull/1934)), lines of a freeform gradient that join existing points ([#15261](https://github.com/storytold/vectorcraft/pull/15261)), and gradients that keep their spot inks in Expand and Outline Stroke ([#17078](https://github.com/storytold/vectorcraft/pull/17078)) |
| Strokes, brushes and width profiles | Art, Pattern and Calligraphic brush strokes follow the Width tool and width profiles ([#13629](https://github.com/storytold/vectorcraft/pull/13629), [#14452](https://github.com/storytold/vectorcraft/pull/14452)); Bristle brush opacity from the number keys ([#14113](https://github.com/storytold/vectorcraft/pull/14113)); deleting a brush in use offers Expand Strokes ([#14587](https://github.com/storytold/vectorcraft/pull/14587)) | No missing feature is known. In open pull requests: Pattern brush corner, start and end tiles made from the selected artwork in Brush Options ([#12610](https://github.com/storytold/vectorcraft/pull/12610)), and width points and handles that snap to nearby paths ([#13067](https://github.com/storytold/vectorcraft/pull/13067)) |
| Appearance, transparency, styles and masks | Use Preview Bounds measures raster effects in live objects and type frames ([#14199](https://github.com/storytold/vectorcraft/pull/14199)); Flatten Transparency uses a layer's own opacity, blend mode and mask ([#14102](https://github.com/storytold/vectorcraft/pull/14102)); an optional Opacity control in the Layers panel ([#15909](https://github.com/storytold/vectorcraft/pull/15909)); a Gradient Mask button in the Transparency panel gives an image an editable opacity mask ([#12361](https://github.com/storytold/vectorcraft/pull/12361)); a clipping path stays on top of the art it clips, and moving it out or deleting it releases the clip ([#14494](https://github.com/storytold/vectorcraft/pull/14494)) | No missing feature is known |
| Type core | Fonts panel with online fonts ([#14444](https://github.com/storytold/vectorcraft/pull/14444)), and downloads for missing fonts from every font source ([#16176](https://github.com/storytold/vectorcraft/pull/16176)); more hyphenation languages ([#14195](https://github.com/storytold/vectorcraft/pull/14195), [#15196](https://github.com/storytold/vectorcraft/pull/15196)); split caret on type on a path ([#15946](https://github.com/storytold/vectorcraft/pull/15946)); a double-click in the Glyphs panel inserts a glyph that has no Unicode value ([#16170](https://github.com/storytold/vectorcraft/pull/16170)); Fit Text to Path ([#15580](https://github.com/storytold/vectorcraft/pull/15580)) | In open pull requests: new type takes the font, style and size last set on a selection ([#2057](https://github.com/storytold/vectorcraft/pull/2057)), area type frames edited as paths ([#11453](https://github.com/storytold/vectorcraft/pull/11453)). Missing: hyphenation without a Language pack for some languages, some color font glyphs, split caret at warichu boundaries, the Standard Composers and diacritic positions in `.ai` and EPS files, composer choice and diacritic positions in PDF files |
| Advanced type | Mojikumi Settings dialog ([#15791](https://github.com/storytold/vectorcraft/pull/15791)) with import and export of `.mjk` files ([#15808](https://github.com/storytold/vectorcraft/pull/15808)); Retype scan mode on the canvas ([#14184](https://github.com/storytold/vectorcraft/pull/14184)); Retype reads touching and united letters ([#15472](https://github.com/storytold/vectorcraft/pull/15472), [#15521](https://github.com/storytold/vectorcraft/pull/15521)), also turned united letters and stroked letters whose glyph has overlapping contours ([#16490](https://github.com/storytold/vectorcraft/pull/16490)) | In an open pull request: Retype finds stroked letters in installed fonts that are not loaded ([#16938](https://github.com/storytold/vectorcraft/pull/16938)). Missing: Retype of deeply overlapping united letters and of Japanese glyphs in separate paths, Retype panel ranking for compound outlined words and near matches for outlines in installed fonts that are not loaded, some spacing of `.mjk` files |
| Symbols, blends, envelopes, Repeat and perspective | A nested symbol is replaced in one dynamic instance ([#14196](https://github.com/storytold/vectorcraft/pull/14196)); a blend's Specified Distance counts steps from edge to edge ([#16149](https://github.com/storytold/vectorcraft/pull/16149)); text and images can be the boundary of a Repeater ([#16161](https://github.com/storytold/vectorcraft/pull/16161)), whose options are in its panel and one Repeat Options dialog ([#16934](https://github.com/storytold/vectorcraft/pull/16934)); live objects inside a symbol instance follow the perspective plane ([#16630](https://github.com/storytold/vectorcraft/pull/16630)) | Missing: brush interpolation in blends |
| Image Trace, graphs and image tools | The Mockup panel lays artwork on a surface of a photo and keeps it editable ([#15782](https://github.com/storytold/vectorcraft/pull/15782)); a traced stroke can keep the varying widths of its line ([#14625](https://github.com/storytold/vectorcraft/pull/14625)); graph series keep their stroke settings ([#14541](https://github.com/storytold/vectorcraft/pull/14541)); more graphs stay live in `.ai` files, such as those with unfilled columns or a line in its own color ([#16621](https://github.com/storytold/vectorcraft/pull/16621)) | In open pull requests: preview of an untraced image on the desktop ([#10319](https://github.com/storytold/vectorcraft/pull/10319)). Missing: Mockup surfaces found automatically, Mockup image templates, preview of an untraced image in the web app |
| Live vector effects | Trap for gradient and pattern fills ([#14743](https://github.com/storytold/vectorcraft/pull/14743)); Vector Bevel ([#15127](https://github.com/storytold/vectorcraft/pull/15127)); shadows, glows, blurs and feathers follow the listed order ([#15856](https://github.com/storytold/vectorcraft/pull/15856)); geometry effects on a group reshape its type, images, live objects and symbol instances ([#16313](https://github.com/storytold/vectorcraft/pull/16313)) | Missing: Pathfinder Trap for freeform and contour gradients |
| 3D and Materials | 3D export writes gradients, patterns and Map Art as textures ([#14205](https://github.com/storytold/vectorcraft/pull/14205), [#14538](https://github.com/storytold/vectorcraft/pull/14538)), now also freeform gradients that an effect moves or reshapes before the 3D effect ([#16790](https://github.com/storytold/vectorcraft/pull/16790)); a choice of the environment a surface reflects ([#14445](https://github.com/storytold/vectorcraft/pull/14445)); an object type keeps its settings while another type is tried ([#14917](https://github.com/storytold/vectorcraft/pull/14917)); material catalog ([#13072](https://github.com/storytold/vectorcraft/pull/13072)) | Missing: ray tracing, Substance materials, gradients, patterns, mapped graphics and group masks in Rendered mode, some gradients and patterns in 3D export, overlapping solids in the shaded view |
| Raster effects | Second pass over the look of the filters: Ink Outlines, Crosshatch and Sumi-e ([#15783](https://github.com/storytold/vectorcraft/pull/15783)), six Sketch filters ([#15798](https://github.com/storytold/vectorcraft/pull/15798)), Stained Glass, Crystallize and Smart Blur ([#15790](https://github.com/storytold/vectorcraft/pull/15790)), Cutout ([#15888](https://github.com/storytold/vectorcraft/pull/15888)), Film Grain, Smudge Stick, Fresco, Watercolor and Sponge ([#15792](https://github.com/storytold/vectorcraft/pull/15792)), Plastic Wrap, Rough Pastels, Colored Pencil and Underpainting ([#15795](https://github.com/storytold/vectorcraft/pull/15795)); the strokes, surfaces and grids of more filters turn with a Transform listed after them ([#16802](https://github.com/storytold/vectorcraft/pull/16802), [#16904](https://github.com/storytold/vectorcraft/pull/16904)) | Missing: a closer look for Colored Pencil, Charcoal and Radial Blur |
| Layers, artboards and document setup | Convert to Artboards with an offset, and a Preview in Rearrange All Artboards ([#14278](https://github.com/storytold/vectorcraft/pull/14278), [#14270](https://github.com/storytold/vectorcraft/pull/14270)); resizing an artboard by dragging anywhere along an edge ([#14312](https://github.com/storytold/vectorcraft/pull/14312)); a name typed in the Artboards panel goes to every selected artboard ([#16279](https://github.com/storytold/vectorcraft/pull/16279)); a Dim others control sets how strongly isolation mode dims the art around the isolated object ([#15975](https://github.com/storytold/vectorcraft/pull/15975)) | No missing feature is known. In open pull requests: Expand All and Collapse All in the Layers panel ([#15509](https://github.com/storytold/vectorcraft/pull/15509)), Transform Again for a move or copy of artboards ([#17079](https://github.com/storytold/vectorcraft/pull/17079)), and copying an artboard by dragging its title with Alt ([#16949](https://github.com/storytold/vectorcraft/pull/16949)) |
| View and navigation | A drawing area of 16,383 pt on a side, or 163,830 pt for large canvases, which edits, guides and Fit All keep to ([#16046](https://github.com/storytold/vectorcraft/pull/16046), [#16294](https://github.com/storytold/vectorcraft/pull/16294)); a preference shows the transparency grid in documents without a saved choice ([#10358](https://github.com/storytold/vectorcraft/pull/10358)); View › Show Object Centers marks the centers of shapes while nothing is selected ([#16935](https://github.com/storytold/vectorcraft/pull/16935)); render times in the status bar are hidden by default, with an option to show them ([#16263](https://github.com/storytold/vectorcraft/pull/16263)) | In open pull requests: Zoom to Selection in the View menu ([#5767](https://github.com/storytold/vectorcraft/pull/5767)), Split View for comparing two view modes on one canvas ([#8211](https://github.com/storytold/vectorcraft/pull/8211)). Missing: floating document windows outside the main window on Wayland and the web, scroll bars over the fixed canvas |
| File formats | `.ai` files keep more live objects: Image Trace objects ([#14460](https://github.com/storytold/vectorcraft/pull/14460)), more blends, warps and type envelopes ([#15807](https://github.com/storytold/vectorcraft/pull/15807)), Live Paint groups ([#15842](https://github.com/storytold/vectorcraft/pull/15842)), gradient strokes of graphic styles on paths ([#16726](https://github.com/storytold/vectorcraft/pull/16726)) and Transform copies of paths with arrowheads ([#16282](https://github.com/storytold/vectorcraft/pull/16282)) on open, and strokes inside or outside the path on save ([#16856](https://github.com/storytold/vectorcraft/pull/16856), [#16863](https://github.com/storytold/vectorcraft/pull/16863)); Word `.doc` files keep their list numbers and bullets ([#16627](https://github.com/storytold/vectorcraft/pull/16627)); named inks of 8-bit Multichannel PSD files keep their plates ([#16153](https://github.com/storytold/vectorcraft/pull/16153)); CDR blends open as live blends ([#15895](https://github.com/storytold/vectorcraft/pull/15895)) | In open pull requests: blends of gradient fills stay live in saved `.ai` files, and brushed paths with Transform copies open live ([#16928](https://github.com/storytold/vectorcraft/pull/16928)); geometry effects on paths without a graphic style stay live on save, and envelopes around symbol instances open live ([#16969](https://github.com/storytold/vectorcraft/pull/16969)); a line of Arabic in a PDF opens as one object that reads in order ([#17085](https://github.com/storytold/vectorcraft/pull/17085)). Missing: `.ai` save and `.ai`/EPS open of the other live constructs, the rest of FreeHand, PDF paragraphs of mixed direction, older `.ai` versions, comments and linked pictures of Word documents, spot plates of 16-bit Multichannel PSD |
| Guides, grids and snapping | Level guides while rotating ([#13147](https://github.com/storytold/vectorcraft/pull/13147)); moved objects land tangent to other paths ([#14038](https://github.com/storytold/vectorcraft/pull/14038)); a Smart Guides menu in the Control bar, the status bar and View ([#15205](https://github.com/storytold/vectorcraft/pull/15205)); the Shift step and the angle tick step of a rotation can be set ([#16322](https://github.com/storytold/vectorcraft/pull/16322)) | No missing feature is known. In open pull requests: a Guide Grid dialog that makes guides from columns, rows, gutters and margins ([#16946](https://github.com/storytold/vectorcraft/pull/16946)), an option to snap to the painted edges of strokes ([#11507](https://github.com/storytold/vectorcraft/pull/11507)) |
| Export | Artboards export as lossless JPEG XL ([#15013](https://github.com/storytold/vectorcraft/pull/15013)); names are edited in the Export for Screens grid ([#14413](https://github.com/storytold/vectorcraft/pull/14413)); Export for Screens keeps its options ([#16041](https://github.com/storytold/vectorcraft/pull/16041)); All Slices in Save for Web saves a file for each slice ([#16014](https://github.com/storytold/vectorcraft/pull/16014)) | In open pull requests: All Assets and All Layers check boxes in Export for Screens ([#17103](https://github.com/storytold/vectorcraft/pull/17103)), the estimated file size in the raster export options ([#4291](https://github.com/storytold/vectorcraft/pull/4291)). Missing: tables, image maps and settings files in Save for Web's Output Settings |
| Print and color management | In-RIP Separations, also for the spot plates of placed DCS files ([#14174](https://github.com/storytold/vectorcraft/pull/14174), [#15308](https://github.com/storytold/vectorcraft/pull/15308)); overprinting freeform and contour gradients keep the inks below them in In-RIP Separations ([#16772](https://github.com/storytold/vectorcraft/pull/16772)); Gray colors print with black ink only in PDF/X-4 and PDF/X-3 files ([#16015](https://github.com/storytold/vectorcraft/pull/16015)); jobs can go to PostScript printers as PostScript ([#10492](https://github.com/storytold/vectorcraft/pull/10492)) | In open pull requests: the Apple RGB and ColorMatch RGB working spaces ([#16840](https://github.com/storytold/vectorcraft/pull/16840)), overprinting brush art in Separations Preview ([#17088](https://github.com/storytold/vectorcraft/pull/17088)). Missing: In-RIP Separations of placed DCS spot plates at Level 2, without a spot swatch of their ink, or beyond 28 in an image |
| Automation | AppleScript opens, saves, exports and closes documents and runs scripts ([#14477](https://github.com/storytold/vectorcraft/pull/14477)); Load Actions reads recorded values from `.aia` files ([#14237](https://github.com/storytold/vectorcraft/pull/14237)); an action step can ask for new values as it plays ([#14153](https://github.com/storytold/vectorcraft/pull/14153)); scripts set the rotation, scale, shear, reflection and shift of a pattern color ([#16500](https://github.com/storytold/vectorcraft/pull/16500)) | Missing: the remaining script members, AppleScript inside a document, VBScript, more `.aia` steps with values, and `.aia` steps that open their dialog during playback |
| UI chrome | The Properties panel shows the settings of the Arc, Line Segment, Ellipse, grid, Flare, Blend, Dimension and Perspective Grid tools ([#16115](https://github.com/storytold/vectorcraft/pull/16115)), after those of Shape Builder, the freehand and Liquify tools and others ([#16071](https://github.com/storytold/vectorcraft/pull/16071)), Symbolism ([#13675](https://github.com/storytold/vectorcraft/pull/13675)) and Live Paint ([#13694](https://github.com/storytold/vectorcraft/pull/13694)); a right click on a toolbar button offers the tool's settings ([#16337](https://github.com/storytold/vectorcraft/pull/16337)); specialized panels are grouped in submenus of the Window menu ([#15906](https://github.com/storytold/vectorcraft/pull/15906)); shortcuts can toggle a preference, or invert a setting while the key is held ([#15691](https://github.com/storytold/vectorcraft/pull/15691)) | In open pull requests: Workspace Options for the General unit, Keyboard Increment, snapping, grid and shortcut set ([#16937](https://github.com/storytold/vectorcraft/pull/16937)), a Reset button in tool options windows ([#17041](https://github.com/storytold/vectorcraft/pull/17041)). Missing: context menus in the remaining panels, Discover articles, Quick Actions and preferences |
| Libraries, Links and Package | Place Linked for graphics, which then follow the library ([#15987](https://github.com/storytold/vectorcraft/pull/15987)); color themes and text items in libraries ([#14152](https://github.com/storytold/vectorcraft/pull/14152), [#14176](https://github.com/storytold/vectorcraft/pull/14176)); a stored graphic opens for editing and Save puts it back ([#14181](https://github.com/storytold/vectorcraft/pull/14181)); small, medium and large thumbnails in the Libraries panel ([#16896](https://github.com/storytold/vectorcraft/pull/16896)) | In open pull requests: editing and renaming stored colors ([#12625](https://github.com/storytold/vectorcraft/pull/12625)), choosing the page or artboard when a placed document is relinked ([#10349](https://github.com/storytold/vectorcraft/pull/10349)). Missing: linking a library graphic by dragging it into the document, and relinking a placed link to a library graphic |
| Generative AI | None yet, tools are being built; Concept to Vector makes offline styles without a generative model | Missing: Turntable ([#6319](https://github.com/storytold/vectorcraft/issues/6319)) |

The application still builds its local `vectorcraft-trace` crate. Adoption of
shared trace improvements requires a separate integration and output validation
pass. See [architecture.md](architecture.md) and [image-trace-quality.md](image-trace-quality.md)
for implementation and quality guidance.


### In progress

The [roadmap's open work snapshot](roadmap.md#open-work-snapshot-2026-12-22-utc)
lists open first-party PRs separately from merged behavior. They do not increase
the measured cohort. The scores count the documented features among them, and those
being built for 0.28.0, by the rule in [How this was measured](#how-this-was-measured-2026-10-10).

## Headline

Breadth comes from the scored pass of 2026-12-23 and depth from the one of 2026-12-31, by the rule in
[How this was measured](#how-this-was-measured-2026-10-10), and leave generative
AI out. The mainstream readiness applies the depth of 16 everyday areas to the
discounts of 2026-10-10. The full readiness applies the depth with generative AI
and the scores of the other dimensions. The essentials figure and the hours to
beta are unchanged from 2026-10-10. See the
[current status review](#current-status-review-2026-12-31) for the latest
inventory and remaining feature work.

| Number | Value | Kind |
|---|---|---|
| 2026-10-22 | minor | PDF import: function-based shadings that change along one axis become linear gradients with hard stops, others their average colour, instead of a flat grey (#3621); regressions for both. Scores and hours unchanged. |
| 2026-10-22 | minor | PDF import: a gap between glyphs of two sizes reads as a space measured against the smaller size (#3623); mixed-size regression. Scores and hours unchanged. |
| 2026-10-21 | minor | PDF import: letter-spaced type keeps its word spaces and gains none between letters; synthetic Tc and glyph-by-glyph regressions. Scores and hours unchanged. |
| 2026-10-15 | minor | Image Trace retains nonzero positioned boundaries when a fixed-end returning piece has fewer than two fitted cubics. Source-generated tests check survival, winding, shared-edge reversal and Noise controls; see `image-trace-quality.md`. Scores and hours unchanged. |
| **Feature breadth** (does each Illustrator menu item, tool, effect and format exist?) | **~99%** (98.9%) | measured in part: menu tree 816 of 816 items wired at the count of 2026-12-10, including Effect › 3D and Materials › Materials…, with no unfinished item since; tools 92 of 92 (100%), with Touch Type and Dimension, which were missing at the count of 2026-10-10, vector effects 50 of 50 (100%), Photoshop-style effects 57 of 57 (100%), 3D 4 of 4 (Extrude & Bevel, Revolve, Inflate, Rotate) plus 3 of 3 Classic; blended by the area weights below (presence per area × weight / 103) |
| **Feature depth** (each area scored by behaviour, weighted) | **~98%** (97.7%) | estimated, area table below; ~97% with generative AI at 50%. The scores count named missing features only, so 100% means that no missing documented feature is known |
| **Ready for real work, mainstream illustrator** | **~75%** (70–80%) | estimated, see [Ready for real work](#ready-for-real-work) |
| **Ready for real work, full Illustrator** (decides the stage) | **~77%** (72–82%) | estimated: additive weighted sum over the dimensions, see [Ready for real work](#ready-for-real-work) |
| **Ready for real work, essentials user** (core features only, see [Essentials user](#essentials-user)) | **~77%** (72–82%) | estimated |
| **Remaining to beta** | **~170–270 h** one agent | estimated, [gaps.md](gaps.md) beta list |
| **Remaining to full parity** | **~250–440 h** one agent · ~65–125 h wall clock with 4–6 agents | estimated, sum of the area table + fidelity pass + hardening; Turntable views have no estimate |

All hours are **Opus 5.5 agent wall-clock hours**: one agent session working sequentially, including builds,
tests and the CI gate. See [Calibration](#calibration).

## How this was measured (2026-10-10)

The scores follow this rule since 2026-12-23. The bullets after it describe the counts of 2026-10-10.

- **What counts as a gap.** A gap is a feature or an option that the public documentation describes and VectorCraft
  does not have. A fault in a feature that works, a request, or a report in the issue tracker does not lower a
  score, and neither does behavior where VectorCraft follows its own rule.
- **What counts as finished.** A documented feature counts as finished when its code is written, also while its pull
  request is still open, and when it is being built for 0.28.0. The area review names the open and unfinished ones. A
  build can therefore lack a feature that these pages count as finished.
- **100% is what is known.** Every point below 100% stands for a feature named in the area's "Main gaps" list, or for the
  measured look of the raster filters. Scores before 2026-12-28 also held about 6 points from earlier estimates that no
  named feature stood behind. A gap that nobody has found yet does not lower a score.
- **Left out.** Generative AI, Turntable views included, has its own row and is not part of the 97.7%. Since 2026-12-31 its row is at
  50%. This is an estimate of work under way and does not follow the rule above: tools that use AI models are being built on
  the shared craft-libs crates, and VectorCraft has none of them yet.

- **Target version.** Illustrator 2026, the 30.x line. Feature set from Adobe's public documentation and release
  announcements: 30.0 (October 2025: font browser, gradient dither and perceptual blending, tangent and
  perpendicular snapping, artboard locking and colours, Turntable beta, Firefly integration), 30.2 (TIFF in
  Export for Screens), 30.3, 30.5 (Concept to Vector, Prompt to Edit, Rewrite Text) and 30.7 (Blend panel with
  ease in/out). Sources: the [30.0 announcement](https://community.adobe.com/questions-652/illustrator-2026-v30-0-font-browser-color-snapping-artboards-enhancements-turntable-and-more-1546612),
  the [30.7 announcement](https://community.adobe.com/announcements-651/illustrator-30-7-new-blend-panel-ease-in-out-blends-generate-artwork-with-firefly-bug-fixes-and-more-1635245)
  and helpx feature pages.
- **The installed Illustrator was not inspected.** Illustrator 2026 is installed on the owner's Mac, but this
  repo's clean-room rule ([`AGENTS.md`](../AGENTS.md), from the project owner) forbids reading anything inside an
  Adobe install, its `Info.plist` and `.lproj` folders included, and forbids launching or measuring it. So
  nothing here is a menu dump or a side-by-side measurement: the numbers come from our own code against
  Illustrator's public documentation.
- **From the code (measured, origin/main `01e165af`; the menu tree at `957397e7`):**
  - Menu tree (`crates/ui-egui/src/menus/tree.rs` and `submenus.rs`, laid out in Illustrator's menu order): walking
    `menu_tree()` at `957397e7` finds 717 items bound to commands and 2 stubs (`todo(…)`), so 99.7% of menu items do
    something. The two stubs are Effect › 3D and Materials › Materials and Help › VectorCraft Help; Edit › Spelling ›
    Check Spelling opens its dialog. The count includes the Effect entries built from the effect catalog. It leaves
    out 239 entries in the recent-file, recent-font, saved-selection and saved-view slots and in the Open With,
    Scripts, Plug-ins, Type › Font, Effect › SVG Filters and View › Perspective Grid preset submenus, some of which
    also hold built-in commands. Earlier counts covered fewer entries: 348 items and 26 stubs (`todo(…)`/`todos(…)`), 93.0%, at `01e165af` and
    after Snap to Glyph shipped in #3124; 348 and 27 after the Revolve merge; 350 and 25, 93.3%, after Graph › Design
    and Marker; 353 and 22, 94.1%, after Extrude & Bevel, Inflate and Rotate.
  - Engine commands: ~710 ids registered with `cmd!` across `crates/engine/src/cmd` (plus macro-generated
    families), and 85 UI-only commands (`UI_COMMANDS`).
  - Tools: 91 in `crates/tools/src/catalog.rs`; Touch Type was listed but not implemented, and the Dimension
    tool (added in Illustrator 28.x) was absent; both have since shipped (#8387).
  - Effects catalogue (`crates/effects/src/lib.rs`): see [effects-parity.md](effects-parity.md).
  - Tests: 4,924 `#[test]` functions plus 40 property-test blocks (was "~2,840" in the last estimate).
    ~354k lines of Rust (was ~221k on 2026-10-07).
  - Formats: the `FORMATS` table in `crates/engine/src/cmd/fileio/formats.rs`, see
    [file-format-parity.md](file-format-parity.md).
  - Languages: row counts of `crates/ui-egui/src/i18n/*.tsv`, see [localization-parity.md](localization-parity.md).
- **From users:** the 71 open GitHub issues on 2026-10-10, which show what real users hit first (Illustrator
  `.ai` files opening with the wrong layer structure #951/#868, guides lost from `.ai` #779, Shape Builder
  region detection #937/#893, launch failures on some Windows and Linux machines #858/#964/#620, pen pressure on
  macOS #852, Preferences options that do nothing #394).
- **Presence is not parity.** Each area is scored by behaviour against the public documentation, and an area is
  100% when no missing documented feature in it is known. On 2026-10-10 the scores were set by the agents that
  built the features and lowered where open issues contradicted them. Since 2026-12-23 issues no longer lower them.

## Feature areas

Weights are the share of Illustrator users' everyday work each area represents (drawing, paths, paint and type
dominate; 3D, graphs and automation are specialist). They sum to 103, and to 105 with generative AI. Feature
depth = Σ weight × score / Σ weight. "Done" follows the counting rule in
[How this was measured](#how-this-was-measured-2026-10-10).

| Area | Weight | Done | Main gaps | One agent (h) | Kind |
|---|---:|---:|---|---:|---|
| Selection, transform & align tools | 6 | 100% | [Main gaps](#parity-area-selection-transform-align-tools) | 3–6.5 | [Estimated](#parity-area-selection-transform-align-tools-basis) |
| Drawing tools (Pen, Curvature, Pencil, shapes, Shaper) | 7 | 100% | [Main gaps](#parity-area-drawing-tools-pen-curvature-pencil-shapes-shaper) | 6–11 | [Estimated](#parity-area-drawing-tools-pen-curvature-pencil-shapes-shaper-basis) |
| Path operations, Pathfinder, Shape Builder, Live Paint | 5 | 100% | [Main gaps](#parity-area-path-operations-pathfinder-shape-builder-live-paint) | 4–8.5 | [Estimated](#parity-area-path-operations-pathfinder-shape-builder-live-paint-basis) |
| Colour, swatches, gradients, patterns, mesh, recolor | 7 | 98.6% | [Main gaps](#parity-area-colour-swatches-gradients-patterns-mesh-recolor) | 4–7.5 | [Estimated](#parity-area-colour-swatches-gradients-patterns-mesh-recolor-basis) |
| Strokes, brushes, width profiles | 5 | 100% | [Main gaps](#parity-area-strokes-brushes-width-profiles) | 4–9 | [Estimated](#parity-area-strokes-brushes-width-profiles-basis) |
| Appearance, transparency, graphic styles, masks | 5 | 100% | [Main gaps](#parity-area-appearance-transparency-graphic-styles-masks) | 1.5–3.5 | [Estimated](#parity-area-appearance-transparency-graphic-styles-masks-basis) |
| Type core | 9 | 99% | [Main gaps](#parity-area-type-core) | 9–15 | [Estimated](#parity-area-type-core-basis) |
| Type advanced (CJK, spelling, Touch Type, Retype) | 4 | 98.8% | [Main gaps](#parity-area-type-advanced-cjk-spelling-touch-type-retype) | 11–20 | [Estimated](#parity-area-type-advanced-cjk-spelling-touch-type-retype-basis) |
| Symbols, blends, envelopes, Repeat, perspective | 5 | 99.5% | [Main gaps](#parity-area-symbols-blends-envelopes-repeat-perspective) | 3–7 | [Estimated](#parity-area-symbols-blends-envelopes-repeat-perspective-basis) |
| Image Trace, graphs, image tools | 3 | 95.5% | [Main gaps](#parity-area-image-trace-graphs-image-tools) | 6–13 | [Estimated](#parity-area-image-trace-graphs-image-tools-basis) |
| Live vector effects | 5 | 99.9% | [Main gaps](#parity-area-live-vector-effects) | 2–5 | [Measured count, estimated depth](#parity-area-live-vector-effects-basis) |
| 3D and Materials | 4 | 80.6% | [Main gaps](#parity-area-3d-and-materials-and-turntable) | 20–37 | [Estimated](#parity-area-3d-and-materials-and-turntable-basis) |
| Raster effects (Effect Gallery) | 4 | 85% | [Main gaps](#parity-area-raster-effects-effect-gallery) | 4–10 | [Estimated](#parity-area-raster-effects-effect-gallery-basis) |
| Layers, artboards, document setup | 5 | 100% | [Main gaps](#parity-area-layers-artboards-document-setup) | 3–6 | [Estimated](#parity-area-layers-artboards-document-setup-basis) |
| View & navigation | 3 | 99.3% | [Main gaps](#parity-area-view-navigation) | 5–9 | [Estimated](#parity-area-view-navigation-basis) |
| File formats | 6 | 95% | [Main gaps](#parity-area-file-formats) | 10–19 | [Estimated](#parity-area-file-formats-basis) |
| Guides, grids, smart guides, snapping, rulers | 3 | 100% | [Main gaps](#parity-area-guides-grids-smart-guides-snapping-rulers) | 2.5–4.5 | [Estimated](#parity-area-guides-grids-smart-guides-snapping-rulers-basis) |
| Export for Screens, Asset Export, slices, Save for Web | 3 | 99.7% | [Main gaps](#parity-area-export-for-screens-asset-export-slices-save-for-web) | 4–9 | [Estimated](#parity-area-export-for-screens-asset-export-slices-save-for-web-basis) |
| Print, colour management, separations, flattener | 3 | 99.8% | [Main gaps](#parity-area-print-colour-management-separations-flattener) | 8–17 | [Estimated](#parity-area-print-colour-management-separations-flattener-basis) |
| Automation (Actions, Variables, scripting, batch) | 3 | 97% | [Main gaps](#parity-area-automation-actions-variables-scripting-batch) | 12–24 | [Estimated](#parity-area-automation-actions-variables-scripting-batch-basis) |
| UI chrome (panels, Properties, workspaces, preferences) | 6 | 97% | [Main gaps](#parity-area-ui-chrome-panels-properties-workspaces-preferences) | 11–17 | [Estimated](#parity-area-ui-chrome-panels-properties-workspaces-preferences-basis) |
| Libraries, Links, Package | 2 | 99% | [Main gaps](#parity-area-libraries-links-package) | 5–9 | [Estimated](#parity-area-libraries-links-package-basis) |
| Generative AI (Text to Vector, Generative Recolor, Shape Fill, Concept to Vector, Prompt to Edit, Rewrite Text) | 2 | 50% | [Main gaps](#parity-area-generative-ai-text-to-vector-generative-recolor-shape-fill-concept-to-vector-prompt-to-edit-rewrite-text) | not estimated | [Estimated, work under way](#parity-area-generative-ai-text-to-vector-generative-recolor-shape-fill-concept-to-vector-prompt-to-edit-rewrite-text-basis) |
| **Feature depth, generative AI apart** | **103** | **~98%** (97.7%) | | **~138–268** | |
| Feature depth with the generative AI row | 105 | ~97% (96.8%) | | ~138–268 | |
| Interaction-fidelity pass (every tool's modifiers, cursors, Properties per context) | | | [ui-parity.md](ui-parity.md) | 60–90 | estimated |
| Hardening (real-file corpus, cross-platform and browser QA, launch failures, performance budgets) | | | [gaps.md](gaps.md) | 50–80 | estimated; PngSuite fetch integrity and size budgets regression-tested (#1729) |
| **Full parity** | | **~58%** (2026-10-10, not rescored) | | **~250–440** | |

The scores date from 2026-12-31. The raster effects score is the average grade of how close each of the 57 filters looks, so it stays
below 100% although no filter is missing. The hours of raster effects were lowered from 25–30 h to 4–10 h on 2026-12-27. The other
areas' hours were estimated on 2026-12-22, before gaps were counted by the rule in
[How this was measured](#how-this-was-measured-2026-10-10), so they still hold time for features finished since.
Turntable views have no estimate and are not in the totals. The interaction-fidelity pass and the hardening row date from 2026-10-10. With 4–6 agents on disjoint
crates, wall-clock time divides by about 3.5–4 (shared files such as `menus.rs` and the i18n catalogs serialize
some work): ~65–125 h to full parity.

**Why the 2026-10-10 totals (~360–590 h) moved up from ~320–500 h (2026-10-05):** the target moved (30.x added gradient dither,
perceptual blending, new snaps, artboard locking, the Blend panel, Turntable), open issues lowered three areas,
the raster-effects row was re-counted bottom-up from measured filter throughput, and generative AI is now
counted. Work that landed since (Variables, Distort/Pixelate/Texture filters, Object Mosaic, German, placed
documents) moved other rows up.

## Feature-area details

Each item records one gap, shipped behavior, or piece of assessment evidence. Items stay separated by a blank line so that edits to neighbouring items merge independently.

<a id="parity-area-selection-transform-align-tools"></a>

### Selection, transform & align tools

**Main gaps**

- no missing documented feature is known

<a id="parity-area-selection-transform-align-tools-basis"></a>

**Assessment basis**

- Direct Selection segment click/Delete corrected (#1278);

- deletion splits an ordinary contour into selected sibling objects with bounds-fitted gradients kept in place (#3380, deletion only; `crates/engine/tests/it/delete_path_pieces.rs`);

- open-path anchor Delete keeps gaps;

- Select › Start Global Edit finds the paths, compound paths and symbol instances of the selected object's shape (Appearance, Size and artboard options) and gives an edit of one to all of them in proportion, as one undo step (#3521), and on a group the groups like it, an edit inside one reaching the same object in the others (#4939), and a Shift-click on a highlighted match leaves it out;

- the Align panel menu's Align to Glyph Bounds › Point Text and Area Text measure type by its glyphs' ink for Align and Distribute (#4231);

- transform nuances: no-op anchor Align history is regression-tested (#1180 follow-up);

- estimated;

- fill-stack selection regression-tested (`crates/engine/tests/it/path_fill_hits.rs`, #6625);

- cap/join follow-up CPU regressions passed;

- Global Edit regression-tested (`crates/engine/src/tests/globaledit.rs`; Quick Action, menu label and Escape in `panels::properties::tests::start_global_edit_quick_action_and_escape`)

<a id="parity-area-drawing-tools-pen-curvature-pencil-shapes-shaper"></a>

### Drawing tools (Pen, Curvature, Pencil, shapes, Shaper)

**Main gaps**

- no missing documented feature is known

<a id="parity-area-drawing-tools-pen-curvature-pencil-shapes-shaper-basis"></a>

**Assessment basis**

- Press Ctrl/Cmd after pulling out a smooth anchor's handles to keep the incoming handle fixed and change only the outgoing handle's length. Holding Ctrl/Cmd from the start keeps the handles mirrored ([#14418](https://github.com/storytold/vectorcraft/pull/14418)).

- the Shaper construction widget is done;

- Touch Type (#2469), the Dimension tool (#1788) and the Blob Brush options (#2367) are done;

- see [ui-parity.md](ui-parity.md) for each tool's behavior;

- estimated;

- Curvature point display regression-tested (#1236, in part);

- Polygon/Star exact-size count persistence regression-covered;

- Live Corners' Relative rounding done (#3091), score unchanged;

- Copy and Cut with the Pen or Curvature tool take the anchors a Cmd/Ctrl-lent Direct Selection picked (#6123), score and hours unchanged;

- the Pen, Smart Pen and Curvature tool show the measurement readout with the rubber band off (#7043), score, gaps and hours unchanged;

- Scissors shares the Pen's path/align/intersect/anchor snaps (#6470), source and headless regressions below;

- Eraser preserves fill-only open-path area outside fixed and varied tip sweeps and Alt-drag marquees, including compound holes;

- clipping masks keep their remaining contours and empty-mask role;

- ordinary Group/Layer paints and evaluated gradient placements are preserved when the stored paint reproduces their appearance;

- replacement-art effects, plug-ins/Rasterize, along/across-stroke gradients and placements that cannot be reproduced keep their existing fitting;

- stroked open paths retain main behavior and result structure (#6582; `crates/engine/tests/it/eraser_open_fill.rs`), score and hours unchanged;

- Scissors cut-point preview covered in tool and Session regressions (#8655), scores and hours unchanged

<a id="parity-area-path-operations-pathfinder-shape-builder-live-paint"></a>

### Path operations, Pathfinder, Shape Builder, Live Paint

**Main gaps**

- no missing documented feature is known

<a id="parity-area-path-operations-pathfinder-shape-builder-live-paint-basis"></a>

**Assessment basis**

- the Shape Builder cuts art past 4,096 segments by lines again (#937);

- estimated;

- Shape Builder Gap Detection shares Live Paint’s spatial gap finder and temporary merge bridges (#2526);

- Custom takes up to 72 pt, VectorCraft's own limit; the [options page](https://helpx.adobe.com/illustrator/desktop/draw-shapes-and-paths/draw-shapes/shape-builder-tool-options.html) names none;

- compound attributes regression-tested (#1197);

- single-result source names survive SVG export/import (#1293), with [SVG ID semantics](https://www.w3.org/TR/SVG2/struct.html#IDAttribute) and original-shape tests;

- Simplify component selection and preview regression-tested (#1272);

- Simplify of a Direct Selection part of a path regression-tested (`tests/simplify_part.rs`);

- Divide open-cutting-path geometry and appearance regression-tested (#1307);

- the Shape Builder's edge-source grid is bounded in memory and files a segment once per cell (`planar.rs` test `rect_index_holds_a_bounded_number_of_references`);

- live compound shapes (Make, Alt-click, member Shape Modes, Release, Expand, saved and exported) regression-tested (#4522);
- the Properties panel's Pathfinder buttons and Unite Quick Action and the Contextual Task Bar's Unite take Alt-click, the Compound Shapes setting and selected members as the Pathfinder panel's Shape Mode buttons do (#6333);

- Live Paint Bucket face drags, including narrow faces and one Undo, regression-tested (#6373)

<a id="parity-area-colour-swatches-gradients-patterns-mesh-recolor"></a>

### Colour, swatches, gradients, patterns, mesh, recolor

**Main gaps**

- PDF gradients use process colors when they exceed the DeviceN limit of 8 inks in PDF 1.3 and 1.4 or 32 in later versions. When a gradient along or across a stroke exceeds it, the limit applies to the inks of the stops around each slice. Spot gradient images use process colors when the gradient is a freeform or contour gradient, it mixes around the hue wheel, its curve exceeds 65,536 stops, the samples of its own inks and its opacity need more than 512 MiB in the web app, or the image is in PDF/A, opacity mask art, a composite print job, or a gradient along or across a stroke. Gradients that mix spot ink with colors other than paper white lose the spot plate in PDF/A. In opacity mask art and composite print jobs, gradient shadings lose the spot plate when they have a color other than paper white that the file writes in RGB or Lab. The same rule applies to individual slices along or across a stroke.

- SVG writes freeform gradients as images or approximates them with simpler gradients. Vector gradients with mixed spot and process stops keep their stops in sRGB and lose their spot ink identities.

<a id="parity-area-colour-swatches-gradients-patterns-mesh-recolor-basis"></a>

**Assessment basis**

- the Eyedropper samples a color outside the window (#14158), not counted as a gap where the system limits it: a press let go outside the window samples the color under the release only where VectorCraft can capture the screen; on Wayland and in browsers with an EyeDropper the color is picked again in the system's picker, and the BSDs and other browsers have no sampler;

- the Eyedropper's Sampling Ring previews the sampled color while Shift is held: written in the open pull request [#1934](https://github.com/storytold/vectorcraft/pull/1934), not in `main` yet;

- Picker Lab entry, picker libraries and Assign-row menus complete the deferred #4028 UI paths (#8031);

- Eyedropper copies effective character dimensions across text transforms (#6404);

- 30.0's gradient additions are done (dither, perceptual blending, presets);

- estimated;

- Recolor model selection is available through the engine and MCP (#2520), and the dialog's color sliders (HSB, RGB, CMYK, Lab, Tint for a spot color) edit the selected row's new color in its mode, and the Edit tab's Global Adjust sliders (Saturation, Brightness, Temperature, Luminosity, -100% to 100%) change every recolored color at once (lowered from 96%: target moved);

- unpainted zero-width stroke restoration fixed (#1253), score and hours unchanged;

- Eyedropper source reads regression-tested (#1251);

- screen-bounded Recolor Edit chip list (#3416), score and hours unchanged;

- a point on a gradient mesh's outline locates on its edge on every side (#7006: `mesh_locate_takes_a_point_on_any_side_of_the_outline`, `mesh_add_line_exactly_on_the_edge_needs_no_tolerance`), score and hours unchanged;

- Color panel spectrum grows with the resized panel (#8005);

- the Color Wheel panel's Show Opacity sets the opacity of the fill, stroke, gradient stop or freeform point it edits (part of #978), score and hours unchanged;

- expanded gradients and outlined gradient strokes keep their spot inks on their plates, with a warning where they can't (`printplates.rs`: `an_expanded_gradient_prints_on_its_own_plates`, `an_outlined_stroke_gradient_prints_on_its_own_plates`, `expand_says_what_it_does_to_the_inks_of_a_gradient`), score and hours unchanged;

- gradient stop editor color-mode menu (#7918)

<a id="parity-area-strokes-brushes-width-profiles"></a>

### Strokes, brushes, width profiles

**Main gaps**

- no missing documented feature is known

<a id="parity-area-strokes-brushes-width-profiles-basis"></a>

**Assessment basis**

- Bristle brush: a document with more than 30 bristle strokes warns when it is saved, printed or flattened (#14148), and the number keys set the paint opacity (#14113);

- Shift-double-click adjoining adjustment is implemented;

- brush libraries are done (twenty-one generated libraries including Tech Circuit, Decorative, Engraving, Arrows, Stipple, Pressure Sensitive, Ink and Wash, Bristle Brushes, Game Trails, Energy Beams, Dry Media and Impact Bursts, User Defined, Other Library…, Save Brushes);

- Art brush Overlap and Pattern brush auto corners are done;

- not checked on hardware, and not counted as gaps: pen pressure on macOS, and web pen tilt, bearing and rotation (the stylus wheel is read under X11, XWayland and native Wayland, on macOS, on Windows through Wintab and in the web build);

- estimated;

- width-point creation and adjoining adjustment regression-tested;

- dialog layout reviewed;

- evidence below;

- finite-arithmetic follow-up regressions and full CI passed (evidence below)

<a id="parity-area-appearance-transparency-graphic-styles-masks"></a>

### Appearance, transparency, graphic styles, masks

**Main gaps**

- no missing documented feature is known

<a id="parity-area-appearance-transparency-graphic-styles-masks-basis"></a>

**Assessment basis**

- Use Preview Bounds measures raster effects in repeats, blends and envelopes and on area type frames (#14199, [measured cases](progress/preview-bounds-raster-effects.md));

- estimated;

- Appearance panel row context menus (Duplicate, Delete, Hide/Show, Edit Effect…, Clear Appearance, Reduce to Basic Appearance) with unselected-row targeting, Transform typing, sliders, preview, and undo are covered in `crates/ui-egui/src/panels/tests_appearance.rs`

<a id="parity-area-type-core"></a>

### Type core

**Main gaps**

- automatic hyphenation needs an installed Language pack with patterns in some languages, Catalan, Swedish, Norwegian, Czech, Croatian and Serbian among them;

- color fonts: CPAL palette variables, some bitmap glyph types, and color glyphs in ruby;

- Middle Eastern type: the split caret is not shown at warichu boundaries, `.ai` and EPS files keep the Single-line and Every-line Composers but not the Standard ones (#15812), PDF files carry no composer choice, and none of these files carry diacritic positions

<a id="parity-area-type-core-basis"></a>

**Assessment basis**

- character settings chosen with no type selected apply to new type (#14132);

- Auto-leading style resets are implemented;

- Hyphenation… and Justification… options are done (#2310, #2755), and a paragraph's Auto Leading also sets the Character panel's Leading, the Alt+↑/↓ leading nudge and Fill with Placeholder Text;

- Optical Margin Alignment is done for point and area type and type on a path, right-to-left paragraphs included;

- the Middle Eastern & South Asian and Standard composers are done per paragraph (#4935), and `.ai` and EPS files keep the Single-line or Every-line choice (#15812);

- the split caret where left-to-right and right-to-left text meet is done (#13321), on type on a path too (#15946);

- new type takes the font, style and size last set on a selection: written in the open pull request [#2057](https://github.com/storytold/vectorcraft/pull/2057), not in `main` yet;

- an area type frame edits as a path: direction handles, live corners, and anchors added or removed with the Pen: written in the open pull request [#11453](https://github.com/storytold/vectorcraft/pull/11453), not in `main` yet;

- Type on a path has the Gravity effect, which points the vertical edges at the path's center. A glyph that does not join stands as with Rainbow when the middle of its baseline is at the center or the line from the center runs along the path or nearly so. Every effect keeps the joined letters on one part of the path together. In horizontal type, Rainbow, Skew and Gravity bend each joined letter along the path, and 3D Ribbon and Stair Step place each joined word in one block, or in one block for each separate part of a compound path that it runs over. The middle of the block's baseline is on the path when Align to Path is Baseline; the other settings move the block off it. Under Gravity, a joined letter's vertical edges point at the center all along the letter. They stand across the path where it runs straight through the center and lie along the path where a curve passes through the center. On a circle, Gravity looks like Rainbow. See `crates/text/src/tests/path_effects.rs`.

- keeping font sizes when a group is scaled is a request, not a documented feature, and is not counted;

- transformed character controls fixed (#1034), see [type-parity.md](type-parity.md);

- estimated;

- eleven-language pattern hyphenation in both composers, with grapheme and shaping-cluster protection (#4947, `hyphen::tests` and `layout::wrapping_tests`);

- hyphenation between orthographic syllables in Sanskrit, Nepali, Konkani, Maithili, Bhojpuri and Kashmiri, written in Devanagari;

- recent-font groups in font pickers (#3515);

- full-name font matches regression-tested (#1258);

- mixed paragraph alignment indication implemented;

- headless regressions, full integration CI and visual review pass;

- localized legacy family-name fallback with loaded/catalog regressions (#2208), and Type › Font labels in the interface language for fonts named in several languages;

- Fractional Widths per type object regression-tested;

- color emoji fonts with bitmap glyphs (`sbix`, `CBDT`) draw and export;

- threading ports: every selected area type and type on a path shows its in and out ports (empty, arrow, red "+"), and the Selection tool and the Type tools ([public source](https://helpx.adobe.com/illustrator/desktop/design-with-text/add-manage-text/create-text-threads-between-objects.html); `text::tests::a_click_on_a_port_ends_the_editing_and_loads_the_text`) thread from either, the in port into a frame before it, and a double-click on a threaded port breaks the thread there (`threads::tests::break_splits_the_thread_and_the_story_flows_into_the_first_part`, `select::tests::a_double_click_on_a_threaded_port_breaks_the_thread`, `canvas::tests::a_double_click_on_a_threaded_out_port_breaks_the_thread`) (#2572; `select::tests::a_click_on_the_in_port_threads_into_a_frame_before_it`, `text::tests::selected_type_shows_its_ports_in_each_state`, `threads::tests::add_before_threads_the_story_from_the_new_frame_into_the_clicked_one`, live screenshot);

- the Glyphs panel highlights and scrolls to the character selected with the Type tool (#4908, `panels::glyphs` tests);

- the OpenType panel lists only `ss01`–`ss20` sets present in the selected font and uses its custom names when supplied;

- Type-range desktop Copy publishes styled art and keeps font family, size and color on canvas Paste after editing (#5636);

- paint-only Arabic harakat keep joining with conditional GDEF-mark ownership and Insert Kashidas base-letter paint (`tests::harakat`)

<a id="parity-area-type-advanced-cjk-spelling-touch-type-retype"></a>

### Type advanced (CJK, spelling, Touch Type, Retype)

**Main gaps**

- Retype recognition: deeply overlapping letters, Japanese glyphs whose parts are separate paths, compound outlined words in the panel's list, and near matches of outlines in installed fonts that are not loaded in the panel's list (see [type-parity.md](type-parity.md));

- some spacing of `.mjk` Mojikumi files: the space for only the first line of a paragraph, separate spacing of small kana, and spacing of symbols and full-width digits that no built-in set has

<a id="parity-area-type-advanced-cjk-spelling-touch-type-retype-basis"></a>

**Assessment basis**

- limits that are not counted as gaps: ruby text is written as outlines in standard SVG and PDF artwork (see [type-parity.md](type-parity.md)), and Touch Type does not move a character along the baseline when no logical character comes immediately before it on the same line in the same direction (baseline shift still works);

- estimated;

- Retype (`type.retype`, exact and tolerance-based outline matches, #4934), its scan mode on the canvas (#14184), its Script menu (#14147) and light lettering on a dark background (#14192) are done, and so are letters that just touch in an image (#15472), letters united into one contour, upright (#15521) or turned (#16490), stroked letters whose glyph has overlapping contours, in loaded fonts (#16490), dark and light lettering in one image (#15524), and the search of installed fonts that are not loaded for the text of an image (#15474);

- the GyomatsuYakumonoZenkakuOrHankaku, TsumeGumi and BetaGumi Mojikumi sets are done (#14162), and so are the Mojikumi Settings dialog for custom sets (#15791) and the import and export of `.mjk` files (#15808);

- No Break suppresses automatic breaks within the marked run (a forced line break still breaks);

- upright fallback for fullwidth `！` / `？` regression-tested

<a id="parity-area-symbols-blends-envelopes-repeat-perspective"></a>

### Symbols, blends, envelopes, Repeat, perspective

**Main gaps**

- blends switch brushes halfway instead of interpolating them

<a id="parity-area-symbols-blends-envelopes-repeat-perspective-basis"></a>

**Assessment basis**

- counted under File formats or not counted: other apps ignore dynamic symbol instance overrides in the `.ai` editing copy, and VectorCraft restores them on instances the copy keeps live, within the limits the File formats row lists (fill and stroke changes to type are not reproduced, none of an instance's changes is written when they take more than 1 MiB together, and a change can apply to a different part when the copy leaves out an earlier one), further built-in symbol libraries (Basic Shapes, UI Frames with default 9-slice, Map Markers, Inventory Icons, Skill Icons, Weather Icons and Media Controls are done), envelope Anti-Alias/Preserve Shape, 9-slice guide settings in the standard SVG data (the scaled appearance is kept, and SVG saves that embed the VectorCraft document reopen with editable guides when the embedded document is current and readable);

- a symbol nested in a dynamic symbol is replaced for one instance alone (#14196);

- Symbol Options › Registration, Export Type (Graphic / Movie Clip) and 9-slice guides (drawn and draggable during symbol editing, #5280) and Symbol Type (dynamic on-canvas fill/stroke including gradient/pattern, opacity and blend, #4938) are done;

- estimated;

- Blend panel Type and Ramp control step easing with a separate color Shift (#2539);

- Blend Options retains spacing and orientation;

- polynomial curves are original approximations;

- interactive selected mirror axis implemented;

- bounding-box handles take priority over the axis line (focused regression and native checks passed; full CI blocked by an unrelated text test);

- #2544 spine Anchor Point conversion and picking regression-tested;

- #5179 curved-spine redraw bounds include rotated keys and steps (two focused CPU regressions)

<a id="parity-area-image-trace-graphs-image-tools"></a>

### Image Trace, graphs, image tools

**Main gaps**

- the Mockup panel finds no surface by itself: its corners are set by hand, and the photo's folds or a depth picture only add relief to it (`docs/progress/mockup-artwork-on-a-photo.md`);

- the Mockup panel has no image templates and no preview of the selected art on them;

- Image Trace preview of an untraced image in the web app

<a id="parity-area-image-trace-graphs-image-tools-basis"></a>

**Assessment basis**

- the Image Trace panel previews a selected image before it is traced on the desktop: written in the open pull request [#10319](https://github.com/storytold/vectorcraft/pull/10319), not in `main` yet;

- Image Trace details (Create Object Mosaic is done; junction-returning piece survival has source-generated regressions in `image-trace-quality.md`; simpler contour walk, identical output; an edge's sub-pixel shift is the same from either side; notches read only their own piece; collapsed loops keep few segments, so Paths is monotone on the code-drawn sweep; large images trace with a warning or are downsampled, and images beyond the size and decode limits in `crates/trace/src/raster.rs` are rejected; Auto Color keeps rare distinct colors in coherent regions when the Automatic palette classifies the image as flat artwork);

- estimated;

- quick presets reveal adjustment controls, Properties reopens them;

- Live trace result bounds and selection highlights exclude the retained bitmap except in source-image views (scores/hours unchanged);

- Ignore Color canvas sampling reads the original pixels without changing View, keeps a missed pick armed, and retains the manual picker and Preview controls (#8068; scores, gaps and hours unchanged);

- Create Object Mosaic's dialog with New Size, Constrain Ratio, Resize Using Percentages and Use Ratio is covered by `dialogs::object_mosaic::tests` (score, gaps and hours unchanged);

- High Fidelity Photo traces in Full Tone with abutting shapes, summed mean pixel difference over 19 test images 80.5 to 65.6 levels ([quality notes](image-trace-quality.md#high-fidelity-photo-in-full-tone)), score, gaps and hours unchanged Sampler-owned release/Zoom regression source uses the native canvas and covers ordinary navigation, dock rejection, accepted sampling, unchanged non-view state and no idle replay (#8744; runtime pending).

<a id="parity-area-live-vector-effects"></a>

### Live vector effects

**Main gaps**

- Pathfinder Trap leaves freeform and contour gradients without traps; solid, gradient and pattern fills trap

<a id="parity-area-live-vector-effects-basis"></a>

**Assessment basis**

- measured count 50/50 (Pathfinder 13/13 with Trap), depth estimated;

- Warp Options controls verified by focused checks and original-image review

<a id="parity-area-3d-and-materials-and-turntable"></a>

### 3D and Materials

**Main gaps**

- ray tracing;

- Substance materials;

- Render Settings › Rendered falls back to shaded faces for gradients, patterns, mapped graphics and group masks;

- paint in 3D export: contour gradients and gradients along or across a stroke on art that an effect other than a move, a turn or an even scale reshapes after a clipping path cuts it or whose outlines pass the drawing limits, contour gradients on the characters of stretched or sheared type, freeform gradients on art that any effect reshapes after a clipping path cuts it, on type in perspective with a 3D effect of its own, on the characters of stretched or sheared type, or on type that an effect reshapes or that is in perspective in a group when its type path is painted or the paint is that of characters in several styles, the gradients and moved patterns of a Transform effect's copies that stay one solid, and the gradient or pattern under a library material without a base color of its own are exported in one color;

- concave or crossing solids can overlap wrongly in the shaded view

<a id="parity-area-3d-and-materials-and-turntable-basis"></a>

**Assessment basis**

- the built-in base materials and the material catalog are done; Delete Graphic, which removes a graphic from the 3D and Materials panel, is done ([#14031](https://github.com/storytold/vectorcraft/pull/14031)); Remove Graphic takes a mapped graphic off the object;

- Turntable is counted under [Generative AI](#parity-area-generative-ai-text-to-vector-generative-recolor-shape-fill-concept-to-vector-prompt-to-edit-rewrite-text);

- live Revolve with automatic smooth vector shading and default-on continuous circular caps, Extrude & Bevel (twist, taper, caps, five bevel shapes), Inflate and Rotate with Position presets (colored Inflate uses smooth membrane lighting; white-light Inflate retains its existing shading; Extrude & Bevel and Rotate retain planar shading; one to ten colored lights, shared neutral ambient, original lighting presets, painter visibility), Revolve (Classic) with Angle, Cap, Offset and the Plastic, Diffuse, No Shading and Wireframe surfaces, the Quick Actions › Expand as Wireframes command (#6354), the Render Settings › Wireframe mode on Extrude & Bevel, Revolve, Inflate and Rotate;

- limits that are not counted as gaps: the Classic effects cast no shadows, and unless Render Settings › Rendered draws its image rather than the shaded fallback, only the first light can cast a shadow in Revolve, Extrude & Bevel, Inflate and Rotate;

- estimated (Extrude & Bevel, Inflate and Rotate added 2026-10-12);

- Map Art on Extrude & Bevel (Classic) and Revolve (Classic) is covered by `crates/effects/src/solids/tests_map_art.rs` and `crates/engine-tests-paint/src/cmd/effectcmd/map_art_tests.rs` (score and hours unchanged);

- inline graphics in the type of a symbol mapped onto a 3D object are covered by the tests after `type_showing` in `crates/effects/src/solids/tests_graphics.rs` (score, gaps and hours unchanged);

- Revolve (Classic) is covered by the `revolve::classic` tests;

- `a_3d_row_sets_its_param_previews_and_applies_in_one_step` in `crates/ui-egui-tests-dialogs/src/dialogs/revolve/tests.rs` checks its Angle preview, OK, Cancel and single-step undo;

- Expand as Wireframes is covered by `crates/effects/src/solids/wireframe/tests.rs` and `crates/engine/src/cmd/wireframe/tests.rs`, and Render Settings › Wireframe by `crates/effects/src/solids/wireframe/tests.rs` and `crates/ui-egui/src/panels/tests_three_d.rs` (score, gaps and hours unchanged);

- every 3D seam has round joins (2026-11-12, [three-d.md](three-d.md#seams)), score, gaps and hours unchanged

<a id="parity-area-raster-effects-effect-gallery"></a>

### Raster effects (Effect Gallery)

**Main gaps**

- all 57 filters are there; the look of three needs another pass: Colored Pencil, Charcoal and Radial Blur, which still fades out past the object's edge

<a id="parity-area-raster-effects-effect-gallery-basis"></a>

**Assessment basis**

- done before the 40% score of 2026-12-23: the Effect Gallery (its filter thumbnails and in-dialog preview, an original landscape drawing passed through each filter, [Filter Gallery overview](https://helpx.adobe.com/photoshop/desktop/effects-filters/get-started-with-filters/filter-gallery.html), `dialogs::effect_gallery::tests::gallery_layout_puts_preview_folders_and_settings_side_by_side`; the gallery itself shipped in #2883, six categories, per-filter settings, ordered stack, live canvas preview, one undo step, `stack_ok_is_one_undo_step`, `stack_preview_is_one_interaction`);

- measured count 57/57 (Artistic complete with Colored Pencil, Fresco, Paint Daubs, Palette Knife, Rough Pastels and Underpainting; Sketch complete with Torn Edges and Conté Crayon, `pixel::tests_sketch::conte_crayon_*`);

- texture redraw distances optimized (#1257), pixels verified;

- the score is an estimate of the filters' look. It is up from 40% because the look of 42 filters has been reworked (#14095, #14101, #14109, #14110, #14118, #14285, #14720) and a second pass followed (#15783, #15790, #15792, #15795, #15798, #15888). All 57 filters were scored together on 2026-12-27, and most filters of the second pass were scored again after their change;

- depth estimated

<a id="parity-area-layers-artboards-document-setup"></a>

### Layers, artboards, document setup

**Main gaps**

- no missing documented feature is known

<a id="parity-area-layers-artboards-document-setup-basis"></a>

**Assessment basis**

- Selected-artboard deletion is consistent across panel actions (all-selected retains artboard 1);

- history prunes removed indices while preserving valid multiselection;

- managing artboards from the canvas is done: artboard locking and colors (#2532, #2403), Layers row menus, blend spine row menus and guide row menus, and click-to-fit objects (#1227); dragging inward or outward from near an edge of the active artboard, away from handles, resizes that side unless a neighboring artboard or a modifier takes the press ([#14312](https://github.com/storytold/vectorcraft/pull/14312));

- estimated;

- Artboard deletion keys keep artwork and the first of an all-selected set;

- Fit to Artwork Bounds holds the brush art of brushed strokes ([Fit to Artwork Bounds and brush art](progress/fit-artboard-holds-brush-art.md)), score unchanged;

- Artboard Options' Show Center Mark and Show Cross Hairs draw on the canvas only (exports and print leave them out), regression-tested;

- Artboard Options' Show Video Safe Areas and Video Ruler Pixel Aspect Ratio (per artboard, native format) are done ([video display options](#evidence-what-ships-today-by-area)), score unchanged;

- with the Artboard tool, the Properties panel has these settings and Artboard Options' two Global checkboxes, regression-tested ([Artboard Options in Properties](progress/properties-artboard-options.md)), score unchanged

<a id="parity-area-view-navigation"></a>

### View & navigation

**Main gaps**

- floating document windows stay inside the main window on Wayland and in the web app;

- the scroll bars span the art and the artboards with half a window around them instead of the fixed canvas

<a id="parity-area-view-navigation-basis"></a>

**Assessment basis**

- a standard document has a drawing area of 16,383 pt (about 227 in) on a side, or 163,830 pt for a large canvas ([#2295](https://github.com/storytold/vectorcraft/pull/2295)); an infinite canvas reaches 1,000,000,000 pt from the origin;

- estimated;

- Window › Arrange › Tile and Consolidate All Windows done (score/hours unchanged);

- document-tab artwork hover/copy and lossless transfer tested (2026-10-22; score/hours unchanged);

- cached canvas reprojection preserves scale during resize, rotation and DPI changes (regression and contributor original-file evidence below; scores/hours unchanged);

- cached canvas dimensions match the renderer limit before cache-key creation, view construction and worker submission (regression evidence below)

<a id="parity-area-file-formats"></a>

### File formats

**Main gaps**

- `.ai` save: many constructs are written as drawn art or left out of the editing copy: live effects on objects other than qualifying paths, compound paths, groups, type, images, symbol instances, gradient meshes, blends and envelopes; Pattern and Bristle brushes; styles with gradient or pattern strokes; bar, stacked bar and radar graphs, stacked pies, and other graphs with settings or art the version 7 records don't give; Repeat, 3D and other live objects; styles on symbol instances, gradient meshes, blends and envelopes on a large canvas;

- `.ai` and EPS open: some live constructs come in as their drawn look: Scatter, Pattern and Bristle brushes and several kinds of Art brush on paths; a Calligraphic angle measured from the path; strokes of graphic styles with a gradient across them, or with a radial or angled gradient along them; Repeat objects; live shapes, which come in as plain paths; Live Paint groups whose rebuilt faces and edges don't match the file's drawn art; and graphs of the types and with the settings, customizations or art that a live graph doesn't keep, such as bar, stacked bar and radar graphs ([conditions](file-format-parity.md)). Dynamic symbol changes from other apps other than solid paints, opacity and blend are left out with a note;

- FreeHand import is partial: arrowheads drawn as an outline and brushes are left out, text on a path is laid out again from the start of its path, versions before 8 are refused, and files with text effects and version 8 and 9 files with a contour gradient fail;

- PDF editable import: general mixed-direction paragraphs are approximate, and in a span with replacement text the letters after a path or an image drawn inside it get no text;

- Save As for older `.ai` versions: the versions between 7 and the current form, apart from 14, 15 and 16;

- Word import leaves out comments and pictures that are only linked;

- the spot channels of 16-bit Multichannel PSD and PSB files, and of 8-bit ones without channel names or with an ink whose display color is not RGB, HSB, CMYK, Lab or grayscale, come in printed together as one RGB image, without plates of their own, 32-bit Multichannel files are refused, and EPS CIDFonts that the file doesn't carry are not drawn when neither a predefined CMap nor a known character collection gives their characters

<a id="parity-area-file-formats-basis"></a>

**Assessment basis**

- AVIF images open and place in native builds (the web app refuses them);

- Without a layer comp, Open and Place merge layers to keep named spot channels as spot plates in opaque 8-bit RGB, grayscale, or CMYK PSD and PSB files, even with `layers: true` ([#11014](https://github.com/storytold/vectorcraft/pull/11014)). Every spot channel needs an RGB, HSB, CMYK, Lab or grayscale display color; otherwise the spot plates are dropped, and `layers: true` keeps editable layers where they can be read. A named `layerComp`, which Place accepts only with `layers: true`, keeps editable layers and drops the spot plates.

- `.ai` saves can write the editing copy in the form of versions 14, 15 and 16;

- `.ai` and EPS files open with groups that have their own fill or stroke live where that paint can be rebuilt over the group's members, and as their drawn look otherwise ([#14396](https://github.com/storytold/vectorcraft/pull/14396)); qualifying gradient strokes in art styles stay live on editable type and on paths and compound paths ([#16726](https://github.com/storytold/vectorcraft/pull/16726), [conditions](progress/ai-gradient-strokes-of-styles.md));

- faults reported in the issue tracker, such as a wrong layer structure in some `.ai` files (#951), do not lower the score;

- Include Editing Data for Other Apps writes an editing copy into the saved `.ai` file. VectorCraft reopens the
  embedded VectorCraft document when it is current and readable, unless `document.open` chooses pages or sets
  `linkPages: true` or `editingData: false`.
  The editing copy keeps live effects on qualifying type and images. It also keeps them on paths, compound paths,
  groups and, outside a large canvas, symbol instances, gradient meshes, blends, and envelopes when they have at most
  one fill and one stroke, use the nonzero fill rule when filled, and have appearance and effects the art-style
  writer supports.
  The `.ai` reader reopens grouped column, stacked column, line, area, pie, and scatter graphs, qualifying Objects on
  Path groups, envelopes, blends, symbols and their instances, and gradient meshes with their settings and drawn
  appearance, subject to the limits below. Qualifying Image Trace objects open live too ([#14460](https://github.com/storytold/vectorcraft/pull/14460), [conditions](progress/ai-image-trace-objects.md)), and so do Live Paint groups where the rebuilt faces and edges match the file's drawn art ([#15842](https://github.com/storytold/vectorcraft/pull/15842)). Other live objects reopen as drawn art (#868).
  The writer warns when it saves a symbol instance as drawn art. Symbols keep their export type and 9-slice guides.
  The writer leaves out the guides with a warning if the symbol art has no width, no height, brushed strokes, or
  live effects that change its shape. A qualifying dynamic symbol instance stays live with its parts' fill, stroke,
  opacity, and blend changes in VectorCraft only, if the changes fit in 1 MiB. Fill and stroke changes to type held
  as outlines are lost. If the copy leaves out a changed part or a part before it, such as an empty path, the
  instance is saved as drawn art.
  Meshes lose their settings if they mix two spot colors, have a point in Registration, a Lab spot color, or a Lab
  swatch color outside the RGB gamut, have more than 256 rows or columns, are folded and mostly turned over, would
  reopen with a different appearance, are in pattern tiles, or are far from the region cut out by a clipping
  object other than a path;

- limits that are not counted as gaps: DWG import in the web build and of R1.x and R2.x drawings (both say to save the drawing as DXF);

- paint in 3D export is counted under [3D and Materials](#parity-area-3d-and-materials-and-turntable);

- see [file-format-parity.md](file-format-parity.md);

- EPS legacy mesh/opacity-mask and raster comparison follow-up verified  PDF marked-text batching covered by M4 evidence (#6309);

- mixed-direction ActualText layout (#6165) remains, and replacement text goes only to the glyphs before the first path or image drawn in its span. It is divided over the lines and styles those glyphs cover ([#14257](https://github.com/storytold/vectorcraft/pull/14257), [#15424](https://github.com/storytold/vectorcraft/pull/15424));

- estimated;

- DXF control-point SPLINE import closure regression-tested (#1299 follow-up after #1320);

- DXF export's Include Placed Images and Include Fill Hatches options, off in CNC / CAM (`images_and_hatches_are_left_out_independently_and_the_cnc_preset_leaves_out_both`; score, gaps and hours unchanged);

- PDF writer metadata, reader streaming and immutable backend checks in `crates/pdf/src/tests.rs`, `crates/pdf/src/tests/reader_streaming.rs` and `xtask/src/pdf_deps.rs`;

- PDF Place and clipboard paste retain live text (synthetic regressions);

- SVG CSS classes survive export and repeated import in all four styling modes (#2480);

- current-main integration retains event attributes and scripts;

- EPS ordinary Save retains the page frame and editable document (2026-10-26);

- `.ai`/EPS editing data checked against a user's files (2026-10-30): case setting (`ate::tests`, `tests_native::type_from_the_text_document_keeps_its_case_setting`), placed-file placements (`tests_native::a_small_placed_file_goes_where_it_draws_closer_to_the_page`), pages cropped to the art (`tests_native::type_on_the_copies_of_a_page_cropped_to_the_art_is_read_once`), mesh corner weights and state (`ai::mesh::tests::corners_with_handle_weights_of_zero_are_read`, `ai::tests::a_gradient_mesh_takes_the_transparency_written_after_it`), type on a path spacing (`tests_native::type_round_a_circle_is_spaced_as_the_file_lays_it_out`; aligned type lies as far from its path as the file lays it out (`tests_native::aligned_type_lies_as_far_from_its_path_as_the_file_lays_it_out`); the fit under Gravity does not reproduce the file's layout), blend state (`ai::tests::a_blends_transparency_follows_its_record`);

- scores and estimates unchanged.

- Graphs saved to `.ai` in either form open again as live graphs (`ai_editing::tests::graphs_are_written_with_their_records_and_open_live`, `legacy_ai::tests::graphs_are_written_with_their_records_and_open_live`, `cmd::graph::tests::a_drawn_graph_saved_as_ai_opens_as_a_graph_unless_the_save_warns`);

- other graphs are still written as their art (`graphs_the_records_cant_keep_are_written_as_their_art`);

- score and hours unchanged.

- PDF ActualText preserved in editable import (#6165; bounded synthetic coverage below);

- score/hours unchanged.  Save refusal continuation (#6146): `READ_ONLY_LOCATION`, Save As on ordinary UI Save only;

- regression execution pending;

- score/hours unchanged.

- Legacy `.ai` type keeps its manual kerning pairs (`Tk`, `TK`), discretionary hyphens (`T+`, `T-`) and hyphenation language (`XL`) when it opens, and legacy `.ai` saves write manual kerning as `Tk` and soft hyphens as `T+` (`import::ai::tests::legacy_manual_pair_kerning_is_kept`, `legacy_ai::tests::manual_kerning_and_soft_hyphens_are_written_and_read_back`);

- score, gaps and hours unchanged.

- PDF import: stroked type (text rendering modes 1, 2, 5 and 6) keeps the file's line cap, line join and miter limit, as paths do (#7741, `imported_stroked_type_keeps_the_files_cap_join_and_miter_limit` in `crates/pdf/src/tests/textstroke.rs`);

- score, gaps and hours unchanged. `.ai` and EPS import: a path whose Art brush colors its art with Tints of a stroke color linked to a swatch comes in brushed, its tints linked to the swatch (#8200, `an_art_brush_tinting_with_a_spot_color_comes_in_brushed_in_tints_of_it` in `crates/eps-read/src/import/ai/tests.rs`);

- score, gaps and hours unchanged. `.ai` and EPS import: clipping paths grouped in a compound path are the compound path's subpaths, so the compound clipping path clips its clipping group instead of coming in as nested clipping groups (#8128, `clipping_paths_grouped_in_a_compound_path_are_its_subpaths` in `crates/eps-read/src/import/ai/tests.rs`);

- score, gaps and hours unchanged.

- PDF import: type filled and stroked by one text-showing operator (rendering modes 2 and 6) comes in as one type object, filled and stroked, not a stroked copy over a filled one (#8015, `a_word_filled_then_stroked_imports_as_one_filled_and_stroked_type` in `crates/pdf/src/tests/textstroke.rs`);

- at less than full opacity it is one type object too, at the file's opacity when fill and stroke share one, else with the file's opacities on its own fill and stroke, where one object looks as the file does; a see-through stroke that replaces a fill at another opacity is an object over the filled one in a knockout group (`translucent_fill_and_stroke_text_is_one_object_with_an_opacity_for_each`);

- score and hours unchanged.

- PDF import: type filled and stroked by a `TJ` whose kerning starts a new line part way through comes in filled and stroked, a type object for each part, also where it draws a glyph again where it drew one, in an `ActualText` span too, where the parts share the replacement text, or the first part that shows something keeps all of it when the glyphs go back along their line, or when they draw other characters than the text has and it has fewer words than parts;

- a `TJ` over more than 65 lines (the 64 its fill pass finished, kept back, and the open one) stays a filled object and a stroked one for each part (#8543, `a_tj_whose_kerning_starts_a_new_line_is_filled_and_stroked`);

- score and hours unchanged.

- PDF import: a glyph filled only after a glyph filled and stroked comes in filled only, not stroked (#8300, `a_glyph_filled_only_after_one_filled_and_stroked_is_not_stroked` in `crates/pdf/src/tests/textstroke.rs`);

- score and hours unchanged. `.ai` import: type from the text document whose font record keeps no version is set in the installed copy of its font that sets the characters at the widths the file's PDF part gives them, where copies of one PostScript name, family and style differ only in their widths (#8087, `type_from_the_text_document_takes_the_copy_that_sets_the_pages_widths` in `crates/eps-read/src/import/tests_native.rs`);

- score, gaps and hours unchanged.

<a id="parity-area-guides-grids-smart-guides-snapping-rulers"></a>

### Guides, grids, smart guides, snapping, rulers

**Main gaps**

- no missing documented feature is known

<a id="parity-area-guides-grids-smart-guides-snapping-rulers-basis"></a>

**Assessment basis**

- "intersect" smart guides are done for drawn points, dragged anchors (#1658) and a selection moved by an anchor or an edge;

- estimated;

- View › Snapping groups Allow Snapping, Snap to Point/Grid/Pixel/Glyph, Snapping Scope, Presets, Pixel Snapping Options… and Snap to Glyph Options… (G13), retaining top-level commands and shortcuts;

- the Control bar's Snapping and Smart Guides menus have the controls that the [public description of the snapping quick access panel](https://community.adobe.com/announcements-651/snapping-enhancements-in-illustrator-1546614) names: Snap to Grid, Snap to Pixel, Snap to Point, Smart Guides, Alignment Guides and Snap to Glyph (#6164, [#15205](https://github.com/storytold/vectorcraft/pull/15205));

- new ruler-guide Alt orientation implemented;

- global/artboard ruler modes (`view.globalRulers`) and video rulers (View › Rulers › Show Video Rulers, #2849) done;

- status-bar X/Y uses the active ruler origin and General units;

- score unchanged

<a id="parity-area-export-for-screens-asset-export-slices-save-for-web"></a>

### Export for Screens, Asset Export, slices, Save for Web

**Main gaps**

- in Save for Web's Output Settings: tables instead of CSS for the slices, image maps, and saving and loading the settings as files

<a id="parity-area-export-for-screens-asset-export-slices-save-for-web-basis"></a>

**Assessment basis**

- the Assets tab of Export for Screens holds 3D assets and exports them as mesh files with the pictures ([#14035](https://github.com/storytold/vectorcraft/pull/14035)), as the Asset Export panel does;

- Export for Screens and Asset Export write TIFF, DXF, PLT, EMF, WMF, PICT, and CMX. Builds with DWG output also write DWG. TIFF has its own Format Settings.

- anti-aliasing ghost borders are fixed (#983);

- estimated;

- depth not measured

<a id="parity-area-print-colour-management-separations-flattener"></a>

### Print, colour management, separations, flattener

**Main gaps**

- In-RIP Separations: the spot plates of placed DCS files print in process colors at Level 2, without a spot swatch of their ink, or when an image has more than 28 of them

<a id="parity-area-print-colour-management-separations-flattener-basis"></a>

**Assessment basis**

- Production Preflight available;

- estimated

<a id="parity-area-automation-actions-variables-scripting-batch"></a>

### Automation (Actions, Variables, scripting, batch)

**Main gaps**

- script object model: members that report "not available yet", such as `loadAction`, `windowCapture`, the character and paragraph attributes of text that runs through two or more frames, some print and rasterize options, and assigning some color classes to a spot's `color`;

- AppleScript opens, saves, exports and closes documents and runs scripts, but it does not reach the art inside a document, and there is no VBScript host;

- action sets loaded from `.aia` files leave out steps recorded with values that no published source explains, steps set to open their dialog during playback, and menu items VectorCraft has no menu command for

<a id="parity-area-automation-actions-variables-scripting-batch-basis"></a>

**Assessment basis**

- scripting (#9019), Batch (#1938) with Place Object in Same Document (#14145) and Log Errors to File (#14120), and image and graph variables are done;

- scripts in named engines share values and functions with `export` and `import`;

- estimated;

- MCP `add_text` exposes existing vertical type

<a id="parity-area-ui-chrome-panels-properties-workspaces-preferences"></a>

### UI chrome (panels, Properties, workspaces, preferences)

**Main gaps**

- context menus in the remaining panels that have none;

- the Discover panel's articles, Quick Actions and preferences

<a id="parity-area-ui-chrome-panels-properties-workspaces-preferences-basis"></a>

**Assessment basis**

- Document Info Selection Only (`ui.docInfo.selectionOnly`) counts the selection through `document.info`, and with no artwork selected it shows (No artwork selected) and artboards the Artboard tool has selected still show (`panels::doc_info::tests::test_doc_info_counts_entire_document`, `test_doc_info_selection_only_toggles_and_filters_counts`, `test_doc_info_selection_only_keeps_selected_artboard`, `test_doc_info_panel_menu_toggles_state`);

- Properties Quick Actions offer Ungroup for any selected group (with General › Ungroup Keeps Clipping Masks on, any selected group that is neither a clip group nor the clipping path of a clip group or clipping layer), Isolate Group only for one group, and Unite only for selections of at least two objects, each a non-guide path or a compound path (`panels::properties::tests::two_groups_offer_ungroup_without_isolate_group`, `one_group_offers_ungroup_and_isolate_group`, `several_paths_offer_group_clipping_mask_and_unite`, `ungroup_keeps_clipping_masks_hides_ungroup_for_a_clip_group`);

- Asset Export item context menus implemented (G12);

- History rows have a context menu (#8845);

- limits that are not counted as gaps: 2 Preferences options stored but unused (#394, audited 2026-10-30: Scratch Disks, legacy vector clipboard), and accessibility, which [ui-parity.md](ui-parity.md) assesses;

- estimated;

- floating panels in OS windows of their own on the desktop (#4135), score and hours unchanged;

- macOS save Format menu implemented (#866), score and hours unchanged;

- Eyedropper cursor and precise setting checked (#1269), OS visual QA unverified;

- the line under the Preferences fields describes each General, Selection & Anchor Display, Guides & Grid, Smart Guides, Slices, Hyphenation, Plug-ins & Scratch Disks, User Interface, Performance, File Handling, Clipboard Handling, Appearance of Black and Devices setting on hover and keyboard focus (#8199, #8223, #8248, #8264, #8360, #8376, #8402, #8429, #8453, #8475, #8483, #8498), score and hours unchanged;

- numeric-field focus and normal text drags regression-tested (#1326);

- a focus click released more than 1 pt from its press keeps the caret and a tap within 1 pt selects all (#6659);

- artboard navigation synchronizes the tool selection before destructive actions;

- status messages and readouts use stable responsive allocations sized for localized labels and ordinary coordinates (sample widths cached by language/unit/DPI; regression and contributor original-file evidence below; scores/hours unchanged);

- effect dialogs' colour fields show a swatch that opens the Color Picker (#5365), score and hours unchanged;

- icon-strip flyouts retain user sizes (#5713);

- floating tab groups collapse into the side icon rail and opened rail panels fold back into it (#5925, in part), scores and hours unchanged ;

- interim macOS cursor delivery (#2292), headless coverage only;

- native validation pending, score and hours unchanged;

- Swatches item context menus have focused regressions and rendered-layout evidence below;

- Character Styles and Paragraph Styles item context menus have focused regressions (panels::text_styles::tests::right_click_context_menu_*);

- scores and estimates unchanged;

- History row context menus have snapshot, pending-edit, typing and clear-history headless regressions (panels::history::tests, #8845);

- swatches dropped on New Swatch or Delete Swatch carry the selected swatches the find field or kind filter hides (#8620);

- scores and estimates unchanged;

- the Artboards panel's list fills the panel, so it resizes with the window (#6085), score and hours unchanged;

- Layers appearance marker uses a hollow diamond and tooltip separate from targeting and selected art (#8710), based on Hassan1305's #8757;

- focused Layers coverage, runtime validation pending;

- scores and hours unchanged;

- Tools toolbar Search entry and retained customization covered in `crates/ui-egui/src/toolbar/tests.rs` (#8758), scores and hours unchanged

<a id="parity-area-libraries-links-package"></a>

### Libraries, Links, Package

**Main gaps**

- a library graphic dragged into the document is placed as a copy, not as a linked item, and a placed link cannot be relinked to a graphic of a library

<a id="parity-area-libraries-links-package-basis"></a>

**Assessment basis**

- graphics, gradients, patterns and paragraph styles are renamed from their menu in the panel (#14121);

- a graphic is placed linked with Place Linked in its menu (scores and hours unchanged);

- library items are colors, color themes, gradients, patterns, character styles, paragraph styles, text items and graphics; Edit… and Rename… for stored colors in the panel are written in the open pull request [#12625](https://github.com/storytold/vectorcraft/pull/12625), not in `main` yet;

- shared cloud libraries are left out by design and are not counted as a gap;

- estimated;

- #5804: private native-picked raster editor (scores unchanged);

- #5547: missing-link canvas outlines and badges, View/Links toggles and command API (score and hours unchanged)

<a id="parity-area-generative-ai-text-to-vector-generative-recolor-shape-fill-concept-to-vector-prompt-to-edit-rewrite-text"></a>

### Generative AI (Text to Vector, Generative Recolor, Shape Fill, Concept to Vector, Prompt to Edit, Rewrite Text)

**Main gaps**

- Turntable views ([#6319](https://github.com/storytold/vectorcraft/issues/6319))

<a id="parity-area-generative-ai-text-to-vector-generative-recolor-shape-fill-concept-to-vector-prompt-to-edit-rewrite-text-basis"></a>

**Assessment basis**

- VectorCraft has no generative AI features yet; tools that use AI models are being built on the shared craft-libs crates, and the row counts them as half done;

- Window › Images › Concept to Vector makes five offline styles of an image, without a generative model;

- VectorCraft does not have Text to Vector Graphic, Generative Recolor, Generative Shape Fill, Generative Expand, Concept to Vector's prompt-led generation and raster output, Prompt to Edit or Rewrite Text. They are not listed as gaps one by one;

- estimated on 2026-12-31: work under way, not a count of features

## Ready for real work

Three audiences, each with its own readiness and its own hours to ~95%. Essentials ⊂ mainstream ⊂ full, so the
hours nest. Hours are calibrated as in [Calibration](#calibration). They divide by about 3.5–4 across 4–6 agents
for the feature and fidelity work; stability on users' hardware, the real-file corpus and native-language
review parallelize less and need humans. The hours in this table date from 2026-10-10 and predate the lower
hours in the area table, except that the full row was lowered on 2026-12-27 for the finished raster effects work and
no longer holds generative AI. The percentages were scored again on 2026-12-31. The hours named under "Work that dominates" are for all of that work. The totals stop
at ~95%, so the named hours can add up to more.

| Audience | Ready % | Opus 5.5 agent hours to ~95% (one agent) | With 4–6 agents | Work that dominates |
|---|---:|---:|---:|---|
| **Full Illustrator** (ready for real work; decides the stage) | **~77%** (72–82%) | **~290–470 h** | ~80–135 h | the mainstream work below, plus 3D (50–85 h), raster effects (4–10 h), advanced type (20–28 h), localization (50–85 h) and ecosystem. The 3D and advanced type hours are the 2026-10-10 estimates. The [area table](#feature-areas) has lower ones. |
| **Mainstream illustrator** | **~75%** (70–80%) | **~230–380 h** | ~65–110 h | the interaction-fidelity pass (60–90 h), hardening and QA (30–50 h), stability (20–35 h), performance budgets (15–25 h), `.ai` exchange (10–20 h), the remaining depth of the everyday areas |
| **Essentials user** | **~77%** (72–82%) | **~60–105 h** | ~25–45 h | launch and stability on Windows (20–35 h), the Windows print crashes (#8021, #9261), help articles and onboarding (8–15 h), basic QA (10–15 h), Shape Builder depth (4–8 h; #937's reproduced case is fixed, unconfirmed on the reporter's file), UI polish |

### Full Illustrator: additive weighted sum over the dimensions

The method: a weighted **sum** over the dimensions, with written weights.
Values are from [By dimension](#by-dimension).

| Dimension | Weight | Value | Contribution |
|---|---:|---:|---:|
| Features (depth, with generative AI) | 35 | 96.8% | 33.9 |
| UI/UX fidelity | 15 | 60% | 9.0 |
| File formats | 12 | 95% | 11.4 |
| Stability | 10 | 55% | 5.5 |
| Performance | 8 | 60% | 4.8 |
| Platforms | 5 | 82% | 4.1 |
| Hardware | 4 | 45% | 1.8 |
| Localization | 4 | 87% | 3.5 |
| Ecosystem and plug-ins | 4 | 30% | 1.2 |
| AI features | 3 | 50% | 1.5 |
| **Ready for real work** | **100** | | **~77%** |

The weights put most of the number on what professionals use daily (features, interaction, files, stability).
Generative AI also sits inside the features row at weight 2 of 105, so it is counted slightly twice. Counting it at 50% instead of 0% raises the number by about 2 points.

### Mainstream illustrator and essentials user

Both start from feature depth over the areas concerned. **Mainstream:** ~99% over 16 areas (weight 83 of 105:
selection, drawing, path operations, colour, strokes, appearance, live effects, type core, symbols and blends,
layers and artboards, view, guides, file formats, Export for Screens, UI chrome, print). That is discounted
×0.9 for interaction fidelity, ×0.92 for stability on real machines and ×0.92 for Illustrator-file exchange
(99.1 × 0.9 × 0.92 × 0.92 ≈ 75). The dimensions a typical illustrator rarely hits (plug-in ecosystem,
generative AI, pen tilt, languages beyond their own) are left out. **Essentials:** see [Essentials user](#essentials-user).

The discounts, with the evidence:

- **Illustrator's own files (×0.92).** `.ai` and EPS open as editable art by reading their PDF/PostScript and the
  structure of the editing data. Users do open legacy files a lot: 28 of the 350 issues measured on 2026-10-10 (8%, ~22 people) are
  about `.ai`/EPS, the most common single format theme. 20 of the 28 are fixed (often the same day). The 8 open
  ones are about structure, not missing art: layers flattened or multiplied (#951: 109 layers instead of 14;
  #868), guides lost (#779), slower opening (#758), live effects, brushes and symbols as their drawn look
  (#637). VectorCraft's PDF-compatible `.ai` carries an editing copy of the art (layers, groups, paths, colors,
  gradients, patterns, images, transparency, opacity masks, clipping, type as text and symbols), with live effects kept only
  on paths, compound paths, groups and, except on a large canvas, symbol instances, gradient meshes, blends and envelopes that qualify (at most a fill and a stroke, a non-zero fill rule when filled) and whose appearance and effects the art-style writer supports, and on qualifying type and images, other objects' effects other than geometry
  effects left out, and live objects written as their art, except the graphs, envelopes, blends, symbol instances and gradient meshes that qualify (the File formats row and the editing-copy evidence below give the limits); the legacy `.ai` of version 7 it also writes keeps layers, groups and type as text (one
  artboard per file, no transparency) but hasn't been tested by users yet (#868). That blocks beta (the main-format rule) for people who hand files back to Illustrator users,
  but it doesn't stop someone opening and reworking their own archive.
- **Interaction fidelity (×0.9).** Pen, Direct Selection, smart guides and snapping are deep
  ([ui-parity.md](ui-parity.md)), and there has never been a side-by-side session. The issue tracker says the
  details mostly hold: 79 issues are about core drawing (pen, paths, selection, snapping, transform), 68 of them
  (86%) closed, 11 open (#991, #975, #955, #973 among them). One practitioner wrote "0 learning curve from
  pretty heavy AI use over last 20+ years" (#541).
- **Stability on real machines (×0.92).** The code never panics by design, and the main platform (macOS) starts
  reliably, but 26 issues mention a crash, freeze or failed launch (8 open: #858, #964 fixed the day of this
  review, #620, #818, #905 on Windows 7, #834). There is no field record and no real-world file corpus yet.
- **Performance unverified.** Budgets (`vectorcraft-cli perf`) were all met at 25k paths on 2026-10-11; runs of
  0.10.0 on Linux with 4 logical CPUs, reported in #1172 on 2026-10-13, missed all three render budgets at 20k
  paths. Performance is not discounted separately. Open user reports of slowness in mainstream work include #575
  (Linux AppImage), #758 (`.ai` open time), #1097 (zoom and pan in 0.9.0) and #1731 (a drag that stutters as it
  starts).
- **Missing subsystems** a minority need (ray tracing and Substance materials in 3D, automatic Mockup surfaces, AppleScript inside a document and
  VBScript, Turntable) lower the full number more than the mainstream one.

### Essentials user

A beginner or casual user who touches only the core features, at their default settings. Excluded: advanced
options, pro workflows, file-exchange edge cases, and everything the mainstream number already leaves out.
Depth here is "does the basic use work", not the area's full score.

| Core feature | Weight | Depth | Evidence |
|---|---:|---:|---|
| New, open and save documents | 8 | 95% | New Document presets, Open for SVG/PDF/`.ai`/images, lossless native save, Data Recovery |
| Shape tools (rectangle, ellipse, polygon, star, line) | 9 | 95% | all shape tools, Live Corners |
| Selection, move, scale, rotate | 9 | 92% | bounding box, smart guides, transform tools |
| Pen and Pencil, basic use | 7 | 88% | [ui-parity.md](ui-parity.md); no missing documented Pencil or Curvature option is known |
| Fill, stroke, colour, swatches | 9 | 95% | M3 done; Color spectrum fills a resized panel (#8005); transform-aware Eyedropper character dimensions (#6404); highlighted-text Eyedropper font/paint and source/target transparency refusal regression-tested; scores and hours unchanged |
| Gradients, basic | 4 | 90% | Gradient panel and on-canvas annotator |
| Type: point and area text, font, size | 8 | 88% | font menu with previews; Hyphenation… and Justification… options per paragraph (#2310, #2755) |
| Align, group, arrange | 6 | 95% | |
| Layers, basic | 4 | 90% | Layers panel rework; selected guide rows keep their highlight (#7344); row context menus offer Options, Duplicate, Delete, Lock and Hide Others, Locate and Collect for Export |
| Shape Builder | 5 | 78% | beginners lean on it; region detection failed on art of thousands of segments (#937's reproduced case, fixed, and its edge-source grid is bounded in memory; unconfirmed on the reporter's file) |
| Pathfinder | 4 | 95% | exact booleans |
| Place images, Image Trace | 4 | 85% | 13 trace presets |
| Export PNG/JPG/SVG/PDF, print | 8 | 88% | Art Optimized supersample closes Asset Export ghost borders (#983 / #1037); printing crashes on some Windows machines (#8021, #9261) |
| Undo and redo | 4 | 100% | unlimited, property-tested |
| Zoom, pan, fit | 4 | 95% | |
| Artboards, basic | 4 | 88% | |
| **Weighted depth** | **97** | **~91%** | |

The discounts a beginner actually hits:

- **Launch and stability, ×0.93:** fine on macOS, but some Windows machines fail to start (#858, #620, #818).
- **Discoverability and UI clarity, ×0.95:** the layout follows Illustrator's and comes in 11 languages;
  Help › VectorCraft Help… (F1) searches tools, menu commands and tutorials, and Window › Learn has 12
  tutorials, but there are no help articles, and a newcomer
  meets Illustrator's density without Illustrator's learning material.
- **Opening files people send them, ×0.96:** PDF, SVG, images and most `.ai` files open as editable art.
  Layer-structure problems (#951) matter less to a beginner.

91 × 0.93 × 0.95 × 0.96 ≈ 77: **~77% (72–82%), estimated.**

### User sentiment (measured 2026-10-10)

All 350 issues and 964 issue comments on GitHub (Discussions are off), authors other than the maintainers:

- **Praise:** 17 issue threads from 15 people ("Great work on this. It's kind of amazing" #954; "really great
  job" #841; "I really love this project" #620; "0 learning curve from pretty heavy AI use over last 20+ years"
  #541).
- **"Replacing Illustrator" reports:** none found in the tracker. Praise is for the app as it is, not reports
  of having switched on paid work. Owner reports from practitioners outside GitHub aren't counted here.
- **Themes of the 350 issues:** core drawing 79 (11 open), import/export 59 (17 open), launch/crash/platform/
  performance 51 (12 open), UI chrome and layers 46 (10 open), type 28 (4 open), colour 12 (5 open), other and
  requests 75 (24 open). 35 are titled as feature requests. The open set is mostly core-path bugs and
  file-exchange problems, not niche features.

**Stage: alpha.** All six core workflows pass the core-workflow gate end to end on macOS with save and reopen
([roadmap.md › Alpha gate](roadmap.md#alpha-gate)); file exchange with Illustrator users is partial, which is
what keeps it from beta, not from alpha.

## By dimension

| Dimension | % | One agent (h) | Kind | Doc |
|---|---:|---:|---|---|
| Features (depth, weighted, generative AI apart) | 98% (97% with it) | 138–268 | estimated, 2026-12-31 | this file |
| UI/UX fidelity (look ~80%, interaction ~50%) | 60% | 70–110 | estimated | [ui-parity.md](ui-parity.md); Tools sits inside left-side panels beside the canvas (layout choice; no rescoring); held spinner arrows keep stepping (#6307); Vector Halftone Preview keeps the selection box without the dot marks (#6369) |
| File formats | 95% | 10–19 | estimated, 2026-12-31 | [file-format-parity.md](file-format-parity.md) |
| Hardware (GPU, pen, touch, displays) | 45% | 25–45 | estimated | [hardware-parity.md](hardware-parity.md) |
| Localization (the 12 key languages, equally weighted) | 87% | 50–85 | measured from catalogs | [localization-parity.md](localization-parity.md) |
| Performance | ~60% | 15–25 | estimated (unverified budgets; measured long-path hits, large-selection nudges and text thread filtering) | [gaps.md](gaps.md) |
| Stability | ~55% | 30–50 | estimated | [gaps.md](gaps.md) |
| Platforms (macOS, Windows x64/arm64, Linux, FreeBSD, web) | 82% | 15–25 | estimated | [gaps.md](gaps.md) |
| Ecosystem and plug-ins (scripting, third-party plug-ins) | 30% | 30–60 | estimated | [gaps.md](gaps.md) |
| AI features (generative) | 50% (none in the app yet) | not estimated | estimated, 2026-12-31: work under way | [gaps.md](gaps.md) |
| Agent automation (MCP, CLI, control channel) | beyond Illustrator | — | measured | [mcp.md](mcp.md) |

The dimension hours overlap (the feature rows already hold some UI, format and AI work), so they don't add up
to the full-parity total.

## Calibration

Hours come from this repo's own history (git log and merged-PR timestamps, `gh pr list`):

- **Raster filters**, one agent working serially on [gap 2](gaps.md): Pixelate (4 filters, merged 2026-10-10
  08:47), Texture (6, 12:44), Distort (3, 16:24). About 4 h per batch, **0.7–1.2 h per Photoshop-style
  filter** including dialog, catalogue row, menus and translations into 11 languages.
- **M3 (paint and appearance):** a 92-task plan whose packages were planned at 5–11 h each took about
  1–1.5 agent hours each, on 2026-10-04/05 with 6–8 agents.
- **Medium features:** about 0.8 h each (Text Wrap, Graphs, Effect › Pathfinder…: ~20 in ~16 h on 2026-10-02).
- **Whole repo:** 1,671 commits and 592 merged PRs from 2026-09-30 to 2026-10-10, with several agents in
  parallel and a dozen community contributors.

Large subsystems (3D, CJK composition) have no comparable history and are counted bottom-up,
with a wider range. What needs a human: native-speaker review of the translations, real Illustrator files that users own (used locally, never committed), and Wacom/pen
hardware for tilt and rotation.

## Where we already beat Illustrator

Exact curve booleans, off-thread multithreaded rendering, unlimited undo, lossless SVG/PDF export of live effects,
a documented JSON format, Affinity 1–3 import, the same app on the web and on Linux/FreeBSD, scrubby numeric fields,
sandboxed WebAssembly plug-ins, and every command, gesture and dialog drivable by agents (MCP, CLI, control channel).

## Out of scope (by design or by law)

- **Adobe cloud services** (Libraries sync, Adobe Fonts, Projects, Express templates, Firefly): pluggable
  provider APIs at most, never built in.
- **Adobe's bundled assets** (swatch, brush, symbol libraries, presets, icons): ours are original.
- **Illustrator's private editing data, beyond its structure:** see
  [file-format-parity.md](file-format-parity.md#illustrators-private-editing-data).

Film Grain (G2, 2026-10-12) is the first Artistic filter: deterministic document-space monochrome
grain, transparency-preserving tone controls, a bounded live dialog, undo and appearance editing,
with PNG rendering and SVG/PDF raster baking. Evidence: `crates/effects/src/pixel/artistic.rs`,
its `film_grain_*` tests and the canvas/export cases in `crates/engine-tests-paint/src/tests/rasterfilters.rs`.
This raises the measured Photoshop filter count to 29/57; the depth estimate is conservatively 49%.
The full feature/readiness headline remains unchanged at its existing rounding.

Cutout, Neon Glow and Poster Edges (G2, 2026-10-16) follow as original Artistic filters with live
preview, undo, appearance editing and save/reopen, keeping coverage at any Document Raster Effects
resolution. Evidence: `crates/effects/src/pixel/cutout.rs` and `drawn.rs`, the `cutout_*`, `neon_glow_*` and
`poster_edges_*` tests, and `artistic_settings_survive_a_save_and_open` in
`crates/engine-tests-paint/src/tests/rasterfilters.rs`. Smudge Stick, Sponge and Watercolor follow (G2, 2026-10-16) as original Artistic filters with the same
live preview, undo, appearance editing and save/reopen; evidence: `crates/effects/src/pixel/paint.rs`,
its `pixel::tests_paint::*` tests and `tests_rasterfilters`. Measured Photoshop filter count 36/57; depth unchanged.
`crates/engine-tests-paint/src/tests/rasterfilters.rs`. Bas Relief, Charcoal, Photocopy and Stamp (G2, 2026-10-16, #2527) follow as original Sketch filters
(`crates/effects/src/pixel/sketch_ink.rs`, `pixel::tests_sketch::*`). Measured Photoshop filter count 37/57; depth unchanged.

## Detailed missing items per area (2026-10-05 table, kept as history; the "Main gaps" lists above are current)

> **Duplicated rows (2026-10-14):** this table lists "Selection, transform & align tools" three times and "Drawing tools"
> twice, each time with different text, as merges that each edited the table left them. Which text is current needs the
> owner's judgement, so the rows are kept as they are.

The previous estimate's per-area missing lists, kept as evidence. Scores in it are superseded by the table above.

_Method (2026-10-02; M3 rows re-derived 2026-10-04, file, export, print, links and UI-chrome rows after M4 on 2026-10-05):_ Illustrator's feature surface is split into 22 areas, weighted by how much of the app (and of
real users' work) each represents. Each area is scored by depth of behaviour, not by presence of a menu item: an area
is 100% only when every feature in it behaves like Illustrator. Feature parity = Σ weight × score / Σ weight. Remaining
time is counted per area from what is missing, calibrated on measured throughput: in the last session one agent landed
about 20 medium features (Text Wrap, Graphs, Effect → Pathfinder, export baking…) in ~16 h wall clock including builds
and CI on a heavily loaded machine — about 0.8 h per medium feature; large subsystems (3D, raster filters, vertical type)
are counted bottom-up. The M3 rows (colour, strokes, appearance) come from a detailed 92-task M3 plan whose review
found more missing depth than the first estimate; all 92 tasks landed on 2026-10-04 and 2026-10-05 with 6–8 agents in parallel; its packages, planned at 5–11 h each, took
about 1–1.5 agent-hours each, so the other rows (estimated on the older scale) are likely high.

| Area | Weight | Done | Missing (main items) | One agent (h) |
|---|---:|---:|---|---:|
| Selection, transform & align tools | 6 | 85% | Free Transform/Scale/Reflect along a rotated box, Global Edit of similar groups, transform nuances (the rotated persistent bounding box is done) | 4–6 |
| Drawing tools | 7 | 85% | rough-square Shaper recognition and orientation steps corrected; editable Shaper Groups landed; the freehand Tool Options' Keep selected (#2246), Alt to the Smooth tool (#2685), Blob Brush Merge Only with Selection (#2367), Touch Type (#2469) and Live Corners' Relative rounding (#3091) are done; remaining: Shaper construction widget/gesture refinements, pencil and the remaining pen modifier nuances (Curvature point display improved, #1236 in part) | 8–13 |
| Selection, transform & align tools | 6 | 85% | Free Transform/Scale/Reflect along a rotated box, Global Edit of similar groups, transform nuances (the rotated persistent bounding box is done; no-op anchor Align history regression-tested, #1180 follow-up) | 4–6 |
| Selection, transform & align tools | 6 | 85% | Direct Selection segment click/Delete corrected (#1278); remaining: Free Transform/Scale/Reflect along a rotated box, transform nuances (the rotated persistent bounding box and Global Edit of similar groups, #4983, are done) | 4–6 |
| Drawing tools | 7 | 86% | Eraser preserves fill when cutting fill-only open paths with fixed or varied tips or Alt-drag marquees; painted-stroke paths retain main behavior and clipping masks keep their remaining contours or empty geometry, with reproducible evaluated gradient placement preserved on ordinary paths, compounds, groups and layers (#6582); replacement-art effects, plug-ins/Rasterize, along/across strokes and placements that cannot be reproduced retain fitting; rough-square Shaper recognition and orientation steps corrected; editable Shaper Groups landed; Pencil: Alt key toggles to Smooth Tool (#2001); remaining: Shaper construction widget/gesture refinements, pencil and the remaining pen modifier nuances, Blob Brush Merge Only with Selection, Touch Type, Live Corners' Relative rounding | 7–12 |
| Path operations, Pathfinder, Shape Builder, Live Paint | 5 | 86% | Live Paint gap options, Shape Builder gap detection, options (Tool Options dialog, clicking a stroke in merge mode) and Shift-drag marquee | 3–6 |
| Colour, swatches, gradients, patterns, mesh, recolor | 7 | 96% | Picker Lab entry, picker libraries and Assign-row menus complete the deferred #4028 UI paths (#8031); scores and estimates unchanged; Library panels' lists (swatch, Color Book, brush, symbol and graphic style libraries) fill a taller panel above its footer (#2992; scores and estimates unchanged); Swatches list fills a taller panel above its footer (#1638; `the_list_fills_a_tall_panel_above_its_footer`; scores and estimates unchanged); freeform gradients in SVG/PDF and mixed spot/process gradients in SVG (exported as stops; PDF export keeps the spot inks in a DeviceN shading, except in PDF/A, where a shading needs more than 8 inks in a PDF 1.3 or 1.4 file or 32 in a later version, process inks included, and next to colors other than paper white that the file writes in RGB or Lab in opacity mask art, along or across a stroke and in a composite print job; dithered fills, and Perceptual gradients with more than 4,096 stops on their curve but for those along or across a stroke, are written as images that keep the spot inks, except in PDF/A, opacity mask art and a composite print job, with more than 65,536 stops on the curve, with more inks than a shading can hold, and in the web app when the samples of the gradient's own inks and its opacity need more than 512 MiB; gradients mixed around the hue wheel, but for those along or across a stroke, are written as images in process colors), pattern fills in Expand | 2–4; Eyedropper source reads regression-tested (#1251) |
| Strokes, brushes, width profiles | 5 | 90% | more built-in brush libraries (twenty-one generated in code including Tech Circuit, Decorative, Engraving, Arrows, Stipple, Pressure Sensitive, Ink and Wash, Bristle Brushes, Game Trails, Energy Beams, Dry Media and Impact Bursts are done; Art brush Overlap and Pattern brush auto corners are done), a hardware check of pen pressure on macOS, physical-device verification of web pen tilt, bearing and rotation | 8–15 |
| Appearance, transparency, graphic styles, masks | 5 | 98% | Graphic Styles list fills a taller panel above its footer (#2992; scores and estimates unchanged); raster effect reach in preview bounds (flattener presets apply in PDF, EPS and print) | 1–2 |
| Live vector effects | 5 | 85% | Outline Object, Pathfinder Hard/Soft Mix and Trap (since done: #3061, #3063, #3785), SVG Filters, Transform Patterns and Scale Strokes & Effects on a fill's or stroke's own Transform effect | 6–10 |
| 3D and Materials | 4 | ~25% | Initial Revolve, Extrude & Bevel, Inflate and Rotate, with simple lighting; materials, light presets, shadows, ray tracing, Rotate (Classic), Map Art and more complete visibility remain | 25–45 |
| Type advanced | 4 | 50% | CJK composition for vertical type (ruby, mojikumi beyond Line-end Punctuation Half Width — the other sets (and their paragraph-start bracket and indent rules), custom kinsoku sets (beyond Hard, Soft and None) and the Mojikumi Settings dialog —, manual tate-chu-yoko), tab leaders, Touch Type, Retype beyond exact matches of available fonts (phase 1, #4934); vertical point/area/path type and Type Orientation have initial support (beyond parity, not scored: inline symbols in text) | 20–28 |
| Raster effects (Effect Gallery, Document Raster Effects Settings) | 4 | 35% | ~36 Photoshop-style filters (Artistic, Brush Strokes, Sketch, Stylize) and Texturizer's Load Texture (since done, see the area table above, as is the Effect Gallery, #2883); Document Raster Effects Settings, raster effects in PDF, the pixel-filter pipeline, Radial Blur, Smart Blur (Normal, Edge Only and Overlay Edge), Unsharp Mask, Glowing Edges, Distort (Diffuse Glow, Glass, Ocean Ripple), Pixelate (Color Halftone, Crystallize, Mezzotint, Pointillize), Texture (Craquelure, Grain, Mosaic Tiles, Patchwork, Stained Glass, Texturizer) and Video (De-Interlace, NTSC Colors) are done | 8–14 |
| 3D and Materials | 4 | ~25% | Initial Revolve, Extrude & Bevel, Inflate and Rotate, with simple lighting and four original lighting presets; materials, shadows, ray tracing, Rotate (Classic), Map Art and more complete visibility remain | 25–45 |
| Type advanced | 4 | 50% | CJK composition for vertical type (mojikumi beyond Line-end Punctuation Half Width — the other sets (and their paragraph-start bracket and indent rules), custom kinsoku sets (beyond Hard, Soft and None) and the Mojikumi Settings dialog —, manual tate-chu-yoko is done, its up/down settings remain; No Break is done), tab leaders, Touch Type, Retype beyond exact matches of available fonts (phase 1, #4934); vertical point/area/path type and Type Orientation have initial support (beyond parity, not scored: inline symbols in text) | 20–28 |
| Type core | 9 | 80% | Middle Eastern features beyond bidi layout, Paragraph Direction, digit types and Kashidas (editable bidirectional SVG text on a path, on justified lines and with letter spacing, a split caret where directions meet; the Middle Eastern & South Asian composers are done, #4935, but `.ai`/EPS/PDF files carry no composer); paint-only harakat keep joining with conditional GDEF-mark colour ownership, but fonts without GDEF mark classes and some AAT/`morx` ligatures can still leave marks painted as their letters; Every-line Composer fidelity for justified and ragged text (available per object; mixed type sizes in a paragraph still break single-line in non-rectangular area type and with text wrap), Optical Margin Alignment, paragraph spacing limit for vertically justified area type, paragraph attributes in the Type tool's copy and paste (the characters keep their styles, the paragraphs take the destination's), mixed-value display in the Paragraph panel for a selection across differing paragraphs, partial selection of type-area anchors by marquee, optional font-size preservation during group scaling (scaled character controls fixed in #1034). Hyphenation and Justification options, Fractional Widths, System Layout, styled Type-range canvas Paste (#5636), and pattern hyphenation for eleven Indian languages with grapheme/cluster protection (#4947) are done; Sanskrit automatic patterns remain pending an allowlisted source | 14–19 |
| Symbols, blends, envelopes, Repeat, perspective | 5 | 90% | further built-in symbol libraries (Basic Shapes, UI Frames with default 9-slice, Map Markers, Inventory Icons, Skill Icons, Weather Icons and Media Controls are done), dynamic symbols' `.ai` round trip, envelope Anti-Alias/Preserve Shape output and warp point editing, brush interpolation in blends (M8 fidelity pass done); Symbol Options › Registration and Export Type and on-canvas dynamic part paint (gradient/pattern, opacity, blend) are done; symbol editing shows draggable 9-slice guides (#5280), while guides outside the artwork remain unsupported; double-click entry to live blend isolation is available (#6618) | 4–7 |
| Image Trace, graphs, image tools | 3 | 72% | graph Column designs (Graph Design, Marker designs and series colours set with Group Selection are done), Create Object Mosaic, per-feature stroke/fill choice in Image Trace's Create Strokes (Vector Halftone and the Image Trace View modes, Palette and Create Strokes are done) | 6–10 |
| Layers, artboards, document setup | 5 | 82% | Layers panel: a confirmation before deleting layers that hold art, row menu commands beyond Collect for Export (now on every layer, sublayer, group, object and guide row), menus on blend spine rows, the Layer Options dialog for several rows with mixed values, Paste Remembers Layers for sublayers; artboard preset polish (artboard escape routing and document setup modal handoff done; Move Artwork for artboard X/Y edits, Rearrange All Artboards, Document Setup, New Document and the rest of the Layers panel are done) | 4–7 |
| View & navigation | 3 | 70% | New View/Edit Views, multiple windows/arrange, Snap to Pixel/Glyph (print tiling is done) | 9–14 |
| Guides, grids, smart guides, snapping, rulers | 3 | 85% | global/video rulers, Spacing Guides' distance readouts and spacing for resized or drawn art, Alt swapping a ruler guide's orientation, ruler guides selected together with art (marquee, Shift-click), ruler guides as Layers rows with their own lock and hide (#451: Lock Guides locks them all; Make Guides paths are Layers rows already; a marquee leaves locked or hidden guide paths out inside groups too, #8538) (dragging existing guides is done, #414; new guides snapping to side midpoints and artboards, and artboard guides, #451; the drawing tools snapping, with Construction Guides, #506; Spacing Guides for moves, #394; moves snapping to the grid, #740; ruler guides pulling drawn points with Smart Guides on, and "center" and "anchor" labels while hovering with the Selection tool, #812; distance and angle labels while drawing, #2983) | 2–4; status-bar X/Y uses the active ruler origin and General units |
| File formats | 6 | 85% | `.ai` import: type whose font record keeps no version is set in the installed copy of its font that sets the characters at the widths the file's PDF part gives them (#8087, follows #6983; scores and estimates unchanged); `.ai` and EPS import: an Art brush in Tints of a swatch's color comes in brushed (#8200; scores and estimates unchanged); `.ai` and EPS import: clipping paths grouped in a compound path are its subpaths, so the compound clipping path clips its clipping group (#8128; scores and estimates unchanged); PDF import: a glyph filled only after a glyph filled and stroked comes in filled only, not stroked (#8300; scores and estimates unchanged); PDF import: type filled and stroked by one text-showing operator comes in as one filled and stroked type object (#8015; not yet for type filled and stroked at less than full opacity, or a `TJ` whose kerning starts a new line part way through, which still come in as a filled object and a stroked one; scores and estimates unchanged); PDF import: stroked type keeps the file's line cap, line join and miter limit (#7741; scores and estimates unchanged); PDF import: glyphs inside a marked-content span with an empty `ActualText` come in as outlines in their fill and stroke, adding no text (#6971; scores and estimates unchanged); Explicit editing-data oversized single-artboard import fixed (#6865); scores and estimates unchanged. Legacy `.ai` files that name but omit their prolog open with their layers, or with their art on one layer when the format has no layers; graph data and settings in these files still come in only as drawn art. Affinity export, and the rest of Affinity import (adjustments, blur and bevel effects, brushes, live symbol instances, text threading), DWG in the web build and on FreeBSD for aarch64, R1.x and R2.x DWG drawings, and DWG export before version 2000 (the desktop app and `vectorcraft-cli` open and place other DWG drawings and export DWG 2000 to 2018 through the `--dwg-worker` copy of the app), PSD placement as layers (Photoshop Import Options; the merged image is done), EPS checked against more real files users send (Inkscape files open as vectors; other generators' constructs are tested with programs written from the PostScript Language Reference only; CID-keyed CJK type and `CCITTFaxDecode` images not read), the rest of Illustrator's editing data (appearances and live effects, symbols, pattern fills, brushes, placed files: #637), the remaining fidelity polish; EPS, DXF, EMF/WMF, TIFF, BMP, Targa, PSD export, SVGZ, PDF security, PDF/X, PDF layers, presets and Affinity import are done | 6–10 (existing scope; Affinity export unestimated) |
| Export for Screens, Asset Export, slices, Save for Web | 3 | 85% | polish only (all four are done) | 2–4 |
| Print, colour management, separations, flattener | 3 | 80% | Production Preflight available; print preview fidelity remains (flattener presets in PDF and print, overprint in PDF and composite print, Print dialog, presets, the printer driver's options (paper tray, media type…, macOS and Linux, #9236), PostScript, marks, separations, Print Tiling, print overprint/flattener/bitmap options and printer profile are done, as are the Japanese papers in its Media list: JIS B4/B5/B6, はがき, 往復はがき, 封筒 長形3号/長形4号/角形2号/角形3号 and 四六判, beside the ISO B4/B5 that settings saved before them keep) | 1–2 |
| Automation | 3 | 65% | scripting surface, batch (MCP drops malformed app replies without replay; Variables: text/visibility variables bound to objects, an object may carry several, dataset rows applied in one undo step, panel and Window › Web and Scripting › Variables with dialogs; image/graph kinds and dataset import/export open) | 6–10 |
| UI chrome (panels, contextual Properties, workspaces, prefs) | 6 | 80% | macOS native menu dismissal fixed (M14.8); Variables, Links, Asset Export, CSS Properties, Attributes, the canvas context menu, Consolidate All Windows (#5216) and docking panels into any dock group by dragging (as tabs, a top/bottom split or icons) are done; remaining: Properties per context, floating panels outside the app window, context menus in the panels that have none, about 13 Preferences options stored but not yet acted on (#394: Open Documents As Tabs, Real-time Drawing, hyphenation language, devices…) | 13–20 |
| UI chrome (panels, contextual Properties, workspaces, prefs) | 6 | 80% | macOS native menu dismissal fixed (M14.8); Variables, Links, Asset Export, CSS Properties, Attributes, the canvas context menu, Consolidate All Windows (#5216) and docking panels into any dock group by dragging (as tabs, a top/bottom split or icons) are done; remaining: Properties per context, floating panels outside the app window, context menus in the panels that have none, about 14 Preferences options stored but not yet acted on (#394: Highlight Alternate Glyphs, Open Documents As Tabs, Real-time Drawing, hyphenation language, devices…) | 13–20 |
| Libraries, Links, Package | 2 | 82% | the Libraries panel is local only (no cloud by design: libraries are files on this machine) and has no shared libraries; its graphics, also placed linked from their menu, gradients and patterns, colours and text styles (#745), its search, groups and library export/import as `.vclibrary` files (#926), a list that scrolls, with items and groups reordered by dragging and items dragged into and out of groups, art and swatches dragged in added where they are dropped, and items shown as icons or in a list with their names, are done; Links and Package are done; placed VectorCraft documents are done (linked by default, vectors in every output, previews, Break Link, Expand, Edit Original, refresh on save) | 2–3 |
| **Feature parity** | **103** | **~75%** | | **~210–330** |
| Interaction-fidelity pass (side by side with Illustrator: every tool modifier, cursor, dialog, Properties context) | | | | 60–90 |
| Hardening (big-file corpus, fuzzing, cross-platform and browser QA, accessibility, packaging) | | | Bounded control socket waits (#1726); PngSuite pinned-file integrity and download budgets verified (#1729); RPM runtime capabilities and glibc floor checked (#1275); titled PDF exports ask viewers to display the document title (#3646); PDF exports give the document language as the catalog's `/Lang` (#3644); real-distro installation/start-up QA pending | 50–80 |
| **Full parity** | | **~56%** | | **~320–500** |

_Inventories (2026-10-07):_ 13 menu items still stubbed (`todo(…)` in `crates/ui-egui/src/menus.rs`); every tool
implemented except Touch Type; 51 panel modules; Illustrator-style live
effects ~44/54, Photoshop-style raster effects ~4/56, 3D 0/5; ~2,840 tests; ~221k lines of Rust.

## Honest assessment by dimension (2026-10-05)

The previous assessment's evidence per dimension, kept as it was; the [By dimension](#by-dimension) table above supersedes its numbers.

**In one line:** about two-thirds to three-quarters of Illustrator's features exist and work, and for everyday
vector illustration (drawing, paths, paint and appearance, SVG/PDF/print) VectorCraft is close to usable. Measured
against "a power user can't tell the difference", it is closer to 40–55%. What stands between here and "anyone can
switch" is a handful of large subsystems plus a fidelity pass, not a long tail of small fixes.

**How much to trust the numbers:** area scores are graded by the agents that built the features, from behaviour docs
(`plan/illustrator/`) and tests, not by side-by-side use of Illustrator. Treat them as upper bounds. Look & feel is
the only dimension measured against the reference app. Performance budgets haven't been re-run on an idle machine
since 2026-10-01.

| Dimension | Estimate | Evidence and what's missing |
|---|---|---|
| **Breadth:** menus, tools and panels exist | ~90% | 13 menu items still stubbed; every tool implemented except Touch Type; 51 panel modules |
| **Depth:** each feature behaves like Illustrator | ~69–75% | Strong: paint, appearance and colour (M3), Pathfinder and booleans, selection, drawing, files (M4). Weak: advanced type (~45%; inline symbols in text are beyond parity and don't raise it), brushes and symbols (in progress), raster effects (~20%; since 57/57 filters and the Effect Gallery, #2883, see the area table above) |
| **Large missing subsystems** | 0–20% | 3D & Materials (~25%, initial 3D types without materials), SVG Filters (Photoshop-style raster effects (57/57) and the Effect Gallery (#2883) have since shipped), CJK composition (vertical type with kinsoku, tate-chu-yoko and the font's vertical metrics; mojikumi sets, their settings dialog and `.mjk` files have since shipped, #14162, #15791 and #15808), scripting |
| **Interaction fidelity:** modifiers, cursors, small behaviours | ~30–40% | The dedicated pass hasn't started, and there has been no side-by-side session with Illustrator yet. A power user notices this first |
| **Look & feel** | ~75–80% | Measured against Illustrator 2026 screenshots (2026-10-02); the panels added since haven't been re-measured |
| **File interop** | ~85% | SVG/SVGZ, PDF and PDF-compatible `.ai` (and legacy version 7 `.ai` out, keeping layers, groups and type as text), EPS, DXF, EMF/WMF, raster formats, PSD export and PSD/PSB placement (merged image), Place and Links, Package, Print, clipboard flavours. Affinity documents (Affinity 1–3) open natively as editable art, checked against 51 pinned public files (33 current `.af`), with selected saved-thumbnail comparisons and every-board native/SVG/PDF/PSD checks for current files; Affinity export is missing and effects, adjustments and brushes don't import. Affinity isn't an Illustrator feature, so this doesn't raise the parity score. The editing copy inside an Illustrator EPS or `.ai` is read for its structure: layers, groups, names, hidden objects and type, colours, gradients, transparency, images and every artboard (see Out of scope for what it doesn't read yet); DWG has no open spec |
| **Bundled content:** brush, symbol, style and swatch libraries | ~46% | Ours are original and generated in code, and far fewer than Illustrator ships; symbol libraries have six (Basic Shapes, UI Frames with default 9-slice, Map Markers, Inventory Icons, Skill Icons, Weather Icons), graphic style libraries eleven (including Game HUD, Status Effects and Neon & Glow) and brush libraries fifteen (Art Ribbons, Ink and Wash, Calligraphic Nibs, Pressure Sensitive, Bristle Brushes, Pattern Borders, Decorative, Scatter Shapes, Stipple, Game Trails, Energy Beams, Dry Media, Tech Circuit, Engraving, Arrows) beside User Defined and Other Library… |
| **Performance** | unverified | Multithreaded, off-thread rendering and caches are in place. The last budget run (2026-10-01, loaded machine) measured 290 ms for a 50k-path fit against a 16 ms budget. Re-run `vectorcraft-cli perf` on an idle machine |
| **Robustness** | good, new | ~2,840 tests, property tests, no panics in shipped code (lints, the `guard` safety net, import fuzzing), Data Recovery. Missing: a corpus of real-world files, Windows/Linux/browser QA |
| **Platforms and 1.0 polish** | ~60% | The macOS app and the web build work, and Finder opens every readable format with the macOS app (#295, #354); on macOS the menus are in the system menu bar, laid out as a Mac app's, with the in-window menus as a fallback (`--in-window-menus`; verified on Windows and by cross-compilation, not yet by hand on a Mac); hybrid-graphics laptops render on the power-saving GPU by default on Windows and macOS (#306), and Windows starts on Direct3D 12, falling back to OpenGL, and loads no Vulkan driver unless `WGPU_BACKEND` asks for it (#545: Vulkan flickered black on an Intel GPU, DX12 and OpenGL didn't; #806: a faulty Vulkan driver crashed the app before its window appeared; verified by unit tests and the reporter's runs with `WGPU_BACKEND`), and Linux on the GPU the desktop runs on, since a Wayland compositor may refuse frames from the other one; a window that fails on its GPU while starting up starts again on the next one instead of crashing (#502; the dual-GPU Wayland case is verified by unit tests and cross-compilation, not on such hardware); web drops land in the document they were dropped on (#359); desktop drops carry no pointer position (winit 0.30), so a dropped document opens as a tab of its own and a picture or text is placed in the middle of the view, while the web places anything dropped on the canvas and opens what is dropped off it, as Illustrator does (#472); a web page that loses its WebGPU device or WebGL context restarts its graphics with the same documents (#369); on Linux/Wayland the clipboard reads the compositor's own (data-control) and copied image files paste, but files can't be dropped on the window under native Wayland until eframe moves to winit 0.31 (#398; the Wayland side is verified by compilation only), so Preferences › User Interface › Window › Linux Display Server › X11 (XWayland) opens the window through XWayland, where drops work (#1151; verified by unit tests and cross-compilation, not on a Wayland desktop); on Linux the Paste menu checks the system clipboard on a background thread, so a clipboard owner that never answers no longer freezes the window, while Windows and macOS keep their quick in-line check (#510; the X11 hang verified by the contributor, here by headless tests); on native Wayland the app reads pens and pen displays through the compositor's tablet v2 protocol on the window's own connection, since winit 0.30 has no Wayland tablet input, and a compositor without that protocol leaves the pen to its own pointer (#491, not verified on hardware); Windows/Linux packaging and accessibility are pending |
| **Agent automation** | beyond Illustrator | Every command, gesture and dialog is drivable over MCP, the CLI and the control channel; synthetic-input counts, pending events and per-frame control requests are bounded (#1709); what an agent reads and writes on disk can be confined to chosen folders (`--automation-read-root` / `--automation-write-root`, as in PhotoCraft, #832) |
| **Scrubby numeric fields** | beyond Illustrator | As in Photoshop, dragging a numeric field's label (`W:`, `Opacity:`, the Character panel's icons) left or right steps its value live; one undo step per drag, Escape cancels (#400) |
| **Align Stroke on live type** | beyond Illustrator | The Stroke panel's Align Stroke works on type's character stroke: inside or outside the glyphs without Create Outlines, the type staying editable (as InDesign does; users have asked Illustrator for it since 2010, e.g. [redd.it/1dwhos6](https://redd.it/1dwhos6)). Canvas, PDF and EPS clip it to its side of the glyphs; SVG keeps the text live and draws the stroke on the glyph outlines (#2294) |
| **Contour add-on** | beyond Illustrator | Drag away from a selected shape's edge to grow a live copy of it, or toward the inside to shrink it (Shift: whole points); the copy carries a live Offset Path effect so it stays editable, with its own fill and stroke, until Bake (Expand Appearance). A second drag on a selected Contour changes it instead of nesting another; Escape cancels. A floating bar above the selection sets the distance and the corners (Sharp, Round, Square); `addon.contour.set` makes or changes one over MCP and the control channel. The tool is in Object › Plug-ins › Contour and under its own heading in All Tools, with no default shortcut or toolbar slot. Two Contours baked and combined with Minus Front give a border with a gap. Paths, shapes and compound paths only; type isn't offset. Tests: `crates/engine-tests-draw/src/cmd/addons/contour/tests.rs`, `crates/ui-egui/src/canvas/tests.rs` |
| **Compound Shapes add-on** | beyond Illustrator | Object › Plug-ins › Compound Shapes puts Make, Release and Expand Compound Shape in the menus, and holds a setting (off by default) that swaps the Pathfinder panel's Shape Mode buttons: a click makes a compound shape and Alt-click gives the permanent result. Selected members of a compound shape always take the clicked mode; the setting is kept with the preferences. Tests: `panels::pathfinder::tests` in `crates/ui-egui/src/panels/pathfinder.rs` |

## Evidence: what ships today, by area

- [Import, drawing, guides, and artboards](target-app-parity-evidence-1.md)
- [Automation, command validation, and pattern options](target-app-parity-evidence-2.md)
- [Interface, panels, and workspaces](target-app-parity-evidence-3.md)
- [Drawing tools, geometry effects, and typography](target-app-parity-evidence-4.md)
- [Text layout, Image Trace, paint, and appearance](target-app-parity-evidence-5.md)
- [File formats, fonts, and Rasterize](target-app-parity-evidence-6.md)
- [SVG filters, rendering, plug-ins, and corpus checks](target-app-parity-evidence-7.md)

<a id="text-thread-overlay-filtering"></a>

[Text thread overlay filtering](target-app-parity-evidence-6.md#text-thread-overlay-filtering)

### Corpus integrity evidence

[Corpus integrity evidence](target-app-parity-evidence-7.md#corpus-integrity-evidence)

## Eyedropper character dimensions (2026-11-11)

`appearance.copyFrom` reads the source's effective character dimensions and converts them into each target's local text space, preserving target placement, rotation, shear and reflection (#6404). Point and area text, grouped text, highlighted ranges, reverse and remembered sampling, attribute opt-outs, Undo/Redo and native-file round trips are regression-tested. Picks with unrepresentable dimensions or text that would extend beyond the canvas leave the document, paint defaults and remembered sample intact. Paint-only copying remains available. Tests: `crates/engine/src/tests/eyedropper.rs` (`scaled_type_pick_*`). Scores and estimates unchanged.

## Highlighted-text Eyedropper (2026-10-21)

Type/Eyedropper switches preserve highlighted characters; sampling changes only their enabled
font/paint attributes. Enabled non-neutral source or target object transparency is refused
atomically; disable Transparency to preserve object transparency while sampling the range.
`tests/eyedropper.rs` covers ranges, Unicode, history and transparency; tool tests cover brush-key
sampling coexistence. Scores and estimates unchanged. See [development.md](development.md#highlighted-text-eyedropper-2026-10-21).

## Drag artwork between document tabs (2026-10-22)

Selection drags activate another visible document tab after 400 ms, then copy editable artwork
on canvas release with the original grab point. Source and clipboard preservation, resource
rendering, swatch conflicts, cancellation, rotated/zoomed views and target Undo/Redo have regression
coverage (`tests_document_drag`, `tests_clipboard`). Under Window › Arrange › Tile, a release over
another document's pane copies the artwork into that document as well, and a release over another
view of the source document moves it (`canvas::panes` tests). A release over a floating document
window, whether an OS window of its own or drawn inside the main window, or over the main window's
pane while the current document floats, does the same, between displays of different pixel density
too (`doc_windows` tests). Overflow-menu drag remains separate. Scores and hours unchanged. [Behavior and command details](development.md#drag-artwork-between-document-tabs-2026-10-22).

## Gradient dither (2026-10-22)

Illustrator 30.0's gradient Dither ([public documentation](https://helpx.adobe.com/illustrator/desktop/paint-and-fill/create-and-edit-gradients/control-dither-in-gradients.html)): the Gradient panel's Dither box sets
`dither` on the gradient (`paint.editGradient`, `paint.setFill`'s `gradient`, swatches, the native file; written only
when on, so older files open unchanged). A dithered linear or radial fill is drawn as pixels, a cell per device pixel,
each colour channel given seeded noise of up to a level before rounding: the same pixels on every render, banding
hidden, colours unchanged on average. SVG and PDF write it as an image at the Document Raster Effects resolution
(the documentation: the gradient converted to pixels with subtle noise, at that resolution); PDF with Preserve Editing
keeps the gradient editable. Strokes and freeform gradients ignore it (the documentation: fills only). Tests:
`render::tests_dither`, `engine::tests_gradient::dither_is_a_fill_gradient_option_that_saves_and_loads`,
`svg/tests/it/raster_paints.rs`, `pdf::tests::dithered_gradient_fills_export_as_images_and_strokes_as_shadings` and the
Gradient panel's `the_dither_box_dithers_the_gradient_fill_and_is_off_for_strokes`. Scores and hours unchanged.

## Gradient Method: Classic and Perceptual (2026-10-22)

Illustrator 30.0's gradient Method ([public documentation](https://helpx.adobe.com/illustrator/desktop/paint-and-fill/create-and-edit-gradients/control-perceptual-interpolation-in-gradients.html)): the Gradient panel's Method menu sets
`method` on the gradient, Classic or Perceptual (`paint.editGradient`, `paint.setFill`'s `gradient`, swatches, the native
file; written only when Perceptual, so older files open as Classic). The documentation describes perceptual interpolation
as colour transitions matched to how the eye perceives differences between colours; VectorCraft mixes a Perceptual
gradient's colours in OKLab (lightness steps even, blue to yellow through a light blue-grey rather than mid grey), and
renderers that mix linearly draw it through stops placed on that curve, more where it bends, within half a colour level.
As documented, SVG and PDF exports rasterise it: fills and strokes are written as images at the Document Raster Effects
resolution, clipped to what they paint (a gradient along or across a stroke as slices through the curve's stops). Classic
gradients draw exactly as before. Freeform gradients mix their own way. With Dither, a Perceptual fill is the perceptual
mix with dither's noise, on the canvas and in the SVG and PDF images; a Perceptual stroke's image has no noise (dither
applies to fills). Tests: `color::gradient::tests` (perceptual midpoint, expansion, Classic unchanged, save format),
`engine::tests_gradient::method_is_a_gradient_option_that_saves_and_loads`, `render::tests_dither`,
`svg/tests/it/raster_paints.rs`, `pdf::tests::perceptual_gradients_export_as_images_and_classic_ones_as_shadings`,
`pdf::tests::dithered_perceptual_gradients_export_as_images_with_noise_on_the_fill` and the Gradient panel's
`the_method_menu_makes_the_gradient_perceptual`. Scores and hours unchanged.

A saved `.ai`'s editing data writes a Perceptual gradient, in the art and in the Swatches panel, as a classic gradient of
the stops on its curve in process colors (at most 256, the stops VectorCraft's reader reads), as it writes a gradient
mixed around the hue wheel, so the file opens with the colors between the stops it had; a gradient definition's stops
there hold no interpolation method (`crates/eps-read/src/import/ai/paint.rs:193-245` reads each `Bs` stop's color, opacity,
midpoint and ramp point). The warning names Perceptual gradients, and a stop linked to a global process color reports
its lost link; Dither's noise is reported as its own loss (VectorCraft's own rules). Test:
`ai_editing::tests::perceptual_gradients_are_written_with_the_stops_on_their_curve`.

PDF export writes a Perceptual linear or radial gradient whose stops are tints of one spot color (and paper white) as a Separation shading in that ink instead of an image, so the ink keeps its plate ([swatches](https://helpx.adobe.com/illustrator/using/using-creating-swatches.html); [separations](https://helpx.adobe.com/illustrator/using/printing-color-separations.html)). Its tints follow the curve's stops, each the tint with the OKLab lightness of the color there (VectorCraft's own rule). A Perceptual gradient that mixes spot colors with each other or with other colors is written as a DeviceN shading of its inks: at each stop on the curve, the inks of the two stops on either side are mixed at the weight where the two colors mixed in display RGB have the OKLab lightness of the color there, or at the stop's mix position between the two colors when that mix's lightness turns back on the way from one color to the other, as from red to blue (VectorCraft's own rule). Dithered fills and Perceptual gradients whose expanded curve has more than 4,096 stops can keep their inks as images for curves of up to 65,536 stops. In PDF/A, opacity mask art, composite print jobs, and gradients along or across strokes, spot gradient images use process colors with a warning. So does a gradient, or a slice of one, that draws with more than 8 inks in a PDF 1.3 or 1.4 file, or more than 32 in a later version, process inks included. A freeform gradient is an image in process colors, and so is a Perceptual gradient that mixes a spot color with colors other than paper white in a PDF/A file, or with a stop other than paper white that the file writes in RGB or Lab, or one that mixes a spot swatch named exactly Cyan, Magenta, Yellow or Black with other inks, in opacity mask art or a composite print job; the export warns that their spot colors are written in process colors. Along or across a stroke, a gradient is written as slices of linear gradients instead of an image; a slice leaves the spot ink out when it has a color other than paper white that the file writes in RGB or Lab or mixes a swatch of those four names with other inks, and in a PDF/A file when it has any other color than the ink and paper white. RGB and Lab stops of a DeviceN shading are written in their CMYK amounts. Tests: `color::gradient::tests::ink_tints_follow_the_perceptual_curve`, `ink_mixes_follow_the_perceptual_curve` and `ink_mixes_use_the_mix_position_when_the_lightness_turns_back`, `engine::tests::linked_stops::perceptual_spot_gradients_export_as_separation_shadings`, `perceptual_spot_gradients_mixed_with_other_inks_export_as_device_n_shadings`, `perceptual_spot_gradients_with_rgb_stops_in_a_cmyk_document_export_as_device_n_shadings` and `spot_gradients_drawn_as_images_keep_the_ink`.

In these Separation and DeviceN shadings, a white stop linked to a swatch that is not a spot color (a global White swatch, for example) is paper white, 0% of the ink, as an unlinked white stop is, so a gradient of one spot ink and such a stop stays a Separation shading; a stop linked to a white spot color stays a stop of that ink (VectorCraft's own rule). Test: `engine::tests::linked_stops::white_stops_linked_to_process_swatches_are_paper_in_spot_gradients`.

Legacy `.ai` export writes a Perceptual gradient as it writes a gradient mixed around the hue wheel: the colors on its curve become stops of their own, in process colors, at most 256, in a gradient definition of their own rather than the gradient swatch's, with a warning. In a legacy `.ai` gradient definition, each color stop holds only its color, midpoint and position (`colorSpec colorStyle midPoint rampPoint %_Bs`, [File Format Specification §3.5.2](https://web.archive.org/web/20050126105313/https://partners.adobe.com/public/developer/en/illustrator/sdk/AI7FileFormat.pdf#page=41)). VectorCraft's legacy `.ai` reader opens such a gradient as a Classic gradient and mixes the stop colors directly. Spot color stops lose their inks, as they do in EPS (VectorCraft's own rule). Test: `eps::legacy_ai::tests::perceptual_gradients_are_written_with_the_stops_on_their_curve`.

## Artwork Cleanup add-on (2026-10-30)

A VectorCraft addition, not a feature of the reference app, so no area score moves. Object › Plug-ins › Artwork Cleanup and its
panel run `addon.cleanup.*`: Simplify Anchors (Keep Shape) on the shared kernel
`craft_pathops::addons::keep_shape`, a health check of 16 kinds of issue on the selection or the document with
Show, Fix Selected and Fix All (each one undo step), Deep Ungroup and Rejoin Path Pieces. Tests: `addons::` in
`craft-pathops`, `cmd::addons::cleanup::tests` in `vectorcraft-engine` (each kind found, fixed and clean art left
alone; Fix All as one step; scopes; rejoin within the gap only) and `addons::cleanup::tests` in `vectorcraft-ui-egui`
(the submenu opens the panel; Check lists what it finds). A result row's context menu shows the artwork for that
finding or fixes the selected findings. Opening the menu on a selected row keeps the other selected rows.
Commands: `docs/mcp.md` › Artwork Cleanup add-on.

The add-on's text tools (2026-10-31) work on the shared text layout: Break Text into lines, paragraphs, words or glyphs
and Split Text at Cursor make point type pieces placed by the glyph of their first character, Combine Point Text merges
one-line point type back with every glyph where it was (tracking and spaces, checked against the layout), Join Point
Text stacks one-line pieces into one object of paragraphs that keep their baselines (#4826), and Remove
Line / Paragraph Breaks, Set Alignment, Keep Position, Reset Text Transform and Replace Missing Fonts. Tests:
`cmd::addons::cleanup::text::tests` in `vectorcraft-engine` (glyphs kept in place, styles kept, one undo step,
refusals), `addons::cleanup::tests` in `vectorcraft-ui-egui` (the submenu and the panel's Text row run them) and
`cleanup_text_tools_with_junk_editing_ranges` in the command sweep.

With `ids`, the text tools act on the type the ids name even when it, or its group or layer, is locked or hidden, as
`text.convertListToText` does; from the selection they still take only type that can be edited (VectorCraft's own
rule). Tests: `named_locked_and_hidden_type`, `remove_breaks_named_locked_and_hidden_type` and
`remove_breaks_named_story_with_a_locked_frame` in `cmd::addons::cleanup::text::tests`.

With `ids`, Simplify Anchors, Deep Ungroup and Rejoin Path Pieces act the same way on the locked and hidden paths and
groups the ids name, and on those in the groups and layers they name, but not on art on a locked artboard; from the
selection they still take only art that can be edited (VectorCraft's own rule). Rejoin Path Pieces joins only pieces
alike in being hidden and in being locked, and the objects of a group Deep Ungroup takes apart keep its hidden or locked
state. Tests: `simplify_named_locked_and_hidden_paths`, `deep_ungroup_named_locked_and_hidden_groups` and
`rejoin_named_locked_and_hidden_pieces` in `cmd::addons::cleanup::tests`.

Release All Containers… (`addon.cleanup.releaseAll`) takes apart the groups, clipping groups and compound paths of the
kinds asked for in the selection, the objects named or the whole document, at every level of nesting, as one undo step;
layers stay, and stop clipping when clipping groups are released unless their clipping path or clipped artwork overlaps
a locked artboard; paths of several subpaths split into one path per subpath. Objects with an opacity mask, groups with
fill or stroke rows of their own, live objects, paths with Live Corners and artwork on a locked artboard stay whole. Its dialog previews on the canvas and picks
where to release and which kinds (VectorCraft's own tool). Tests: `cmd::addons::cleanup::release::tests` in
`vectorcraft-engine` and `addons::cleanup::release::tests` in `vectorcraft-ui-egui`.

## Path Precision Tools add-on (2026-10-30)

A VectorCraft addition, not a feature of the reference app, so no area score moves. Object › Plug-ins › Path Precision Tools,
its Anchor Inspector panel and three tools kept out of the shipped toolbars (listed in the All Tools drawer) run
`addon.pathtools.*`: an Anchor Eraser Brush on the shared keep-shape kernel, an Extend Path tool (straight, stretched
curve or arc; shortening back along the path), a Measure & Inspect tool with hover readouts (lengths, area, curvature,
angles), the Anchor Inspector's numeric anchor and handle fields with Make Smooth (auto-smooth rule), Make Corner,
Equalize Handles, Remove Points Keep Shape, Add Points and three ways to close, and Add Points at / Split at Crossings.
Kernels in `craft_pathops::addons::pathtools`. Tests: `addons::pathtools` in `craft-pathops`,
`vectorcraft-tools` and `vectorcraft-ui-egui`, `cmd::addons::pathtools::tests` in `vectorcraft-engine` (each command one
undo step, bad params refused, the brush's stroke one step) and `edit_toolbar::tests::addon_tools_are_in_the_drawer_not_the_toolbars`.
Commands: `docs/mcp.md` › Path Precision Tools add-on.

The add-on's live Path Effects (2026-10-31, Effect › Path Effects, `addon.path.*`) are geometry effects, so they draw,
measure, export and expand as the others do: Dashes to Geometry (up to five dash and gap pairs, offset, fitted to corners
and ends), Add Anchors (all, curved or straight segments, by count or distance, capped per segment), Extend Path (each
end by length and percent, shortening when negative, straight or arc), Close Path (straight or smooth), Smooth Anchors,
Retract Handles (all or the short ones), Reverse Direction, Simplify Anchors and Split at Anchors. Code in
`vectorcraft_effects::addons::path` on the kernels above. Tests: `addons::path::tests` in `vectorcraft-effects` (geometry,
caps, junk params and paths), `cmd::addons::pathtools::effect_tests` in `vectorcraft-engine` (drawn live, Expand
Appearance matches the outline and the pixels, saves keep it, a file's junk params), `addons::pathtools::tests` in
`craft-pathops` and `vectorcraft-ui-egui`, and the command sweep's junk rows.

The add-on's Parametric Shape Tool (2026-10-30) draws ten kinds of shape that stay editable as numbers (rectangle,
ellipse, polygon and star with 3 to 1,000 sides or points, ring, arrow, cross, heart, gear, speech bubble; corner radius
limited to the middle of a side; the rectangle, ellipse, polygon and star cut as a slice between a start and an end
angle that returns through the center, and the ring as a slice that returns along its hole): a drag from the centre
sizes and turns one, the arrow keys change its count and values while dragging, handles edit a selected one, a
double-click places one with the last settings, and its panel edits the numbers (its W and
H keep the point chosen in the shared reference point locator in place, and the center when anchors are
direct-selected). The slice angles are set with `sliceStart` and `sliceEnd` on `addon.pathtools.shape.create` and
`addon.pathtools.shape.set`, and `sliceOpen` (Open Slice in the panel) draws a slice as an open path without the straight edges to the center. Reverse Slice swaps a slice’s start and end. Duplicate and Reverse Slice adds a copy holding the rest of the shape. A shape is a plain path
whose numbers and outline fingerprint sit in one object-data entry that SVG export
leaves out; moving, rotating or scaling it keeps it editable, editing its anchors makes it a plain path. Convert to
Parametric Shape recognises plain rectangles, ellipses and regular polygons. Geometry in
`craft_pathops::addons::pathtools::shapes`. Tests: `shapes` in `craft-pathops` (each kind, ranges,
recovery after transforms, recognition), `addons::parametric_shape` in `vectorcraft-tools` (drag, keys, handles,
stored data), `cmd::addons::pathtools::tests` in `vectorcraft-engine` (each command one undo step, bad params refused,
anchor edits and transforms, the SVG export filter, the tool's gestures), `addons::pathtools::tests` in
`vectorcraft-ui-egui` (submenu and panel) and `command_sweep`.

For shapes that support slicing, Slice Start and Slice End in the panel edit the selected shape or set the next shape's angles. The angles run 0–360° clockwise from the top of the shape, regardless of its rotation. Drag either slice handle to adjust its angle. Shift snaps to 45° increments, and double-click resets both angles.

The 3D Box and shapes add-on's commands (`addon.shapes.*`, 2026-11-13) refuse a value outside its range with an error
that names the parameter and the range, and draw or change nothing: polygon sides and star points are whole numbers
from 3 to 1,000 ([the help page](https://helpx.adobe.com/illustrator/desktop/draw-shapes-and-paths/modify-live-shapes/live-shape-properties.html)),
sizes and corner radii are not negative, a star's inner radius is 0.01 to 1 times its outer radius, and rounding,
randomizing, spoke ratio, spiral turns, divergence and inner radius keep VectorCraft's own ranges; `arcMode` takes
only the names it lists. `addon.shapes.configure` checks every value before it changes any selected shape and records
no undo step when nothing changes. Tests: `cmd::addons::shapes::tests` in `vectorcraft-engine`. Commands:
`docs/mcp.md` › 3D Box and shapes add-on.

The add-on's Corner Tool (2026-10-31) edits the Live Corners every path already keeps (no second corner store): hover
shows an anchor that can take a corner, a click cuts one with the tool's radius and kind (round, inverted, chamfer), a
drag sizes it (Shift: whole values), a cut corner's marker selects it and loads its values, resizes it, and removes it
at 0 or on a double-click, a corner never grows past what fits, and an Alt-marquee cuts every eligible anchor inside. A
Corners section in the Anchor Inspector sets the radius and kind, counts the selected corners and applies to them.
Set Corners… (in the submenu and the Corners section) sets the radius and kind with Preview, on all the chosen anchors
or only the odd- or even-numbered ones (`every`, #5546), and only the corners whose angle is in a range
(`minAngle`/`maxAngle`, #5545).
`cornerSet` and `cornerRemove` refuse an `items` member key other than `id` and `anchors`, and `items` given with `ids`;
saved steps still play (`corner_commands_refuse_an_unknown_item_key`, `corner_commands_refuse_items_with_ids`,
`saved_corner_steps_with_older_item_keys_still_play`).
Slide Anchor Along Path drags an anchor along its curve, the two segments beside it refitted by the keep-shape kernel
(Shift: where the tangent is a multiple of 45°). Commands `addon.pathtools.cornerSet`, `cornerRemove` and `slideAnchor`,
each one undo step; `craft_pathops::addons::pathtools::slide_anchor`. Tests: `addons::pathtools` in
`craft-pathops` (the outline stays within 0.05 pt on a circle, straight runs, ends, stops), `addons::corner_tool`
and `addons::slide_anchor` in `vectorcraft-tools`, `cmd::addons::pathtools::tests` in `vectorcraft-engine` (each command
one undo step, bad params refused, the tools' gestures), `addons::pathtools::tests` in `vectorcraft-ui-egui` (submenu,
panel section), `edit_toolbar::tests` and `command_sweep`.

The add-on's Shared Edge Merge Tool (2026-10-31) works on any two editable paths under its round brush. Where they touch
at two coincident anchors (tolerance 0 to 3 pt), hovering shows both stretches and the merged edge, and a click replaces
both with it, half way between them, or following the upper (Shift) or lower (Alt) path; anchors either stretch has inside
are matched on the other, both paths stay closed or open, and it is one undo step. Near anchors meet on a click and an
anchor one path lacks is added to match. Keep Shared Points Together, an option in the Anchor Inspector, makes Slide Anchor
Along Path, Extend Path and Set Anchor take coincident anchors along; nothing else in the app changes. Commands
`addon.pathtools.mergeEdge` and `movePointsTogether`; `craft_pathops::addons::pathtools::apply_merge`. Not yet:
growing to adjacent stretches, preview preferences, cycling three candidates, pairs at crossings without anchors, the
tool's Alt-click cut and delete, and shared segments reshaping together. Tests: `addons::pathtools::shared_edge` in
`craft-pathops` (the merged edge lies half way, topology, unequal anchors, stretches over a closed path's start,
ends), `addons::shared_edge` in `vectorcraft-tools`, `cmd::addons::pathtools::shared_edge::tests` in `vectorcraft-engine`
(one undo step, bad params refused, the tool's click, the option), `addons::pathtools::tests` in `vectorcraft-ui-egui`
(submenu, panel section), `edit_toolbar::tests` and `command_sweep`.

## Smart Pen add-on (2026-10-30)

A VectorCraft addition, not a feature of the reference app, so no area score moves. Object › Plug-ins › Smart Pen selects the
Smart Pen Tool (in the Pen tool's group in both shipped toolbars, after the Quick Pen, and under Draw in the All Tools
drawer; a toolbar edited before keeps its saved layout until Reset Toolbar; no shortcut) and opens its panel. The
tool draws with a straight or curved next segment (a curve after a straight segment leaves it tangent), smooth drags
with Alt, Shift and Space, Tab to switch a segment, a rubber band, closing, joining and continuing open ends; and edits
without switching tools: point select, move, Alt-click remove keeping shape, Shift+Alt-click plain delete, double-click
smooth/corner, handle drags (Shift 45°, Alt keeps the angle), segment drags (free, keep angles, symmetric) and Alt-click
insert. The panel sets the next segment and runs Remove Points Keep Shape, Make Smooth, Make Corner, Retract Handles and
Close or Join. Kernels: `craft_pathops::addons::pen` and the shared `addons::segment_reshape`. Tests:
`addons::pen` and `addons::segment_reshape` in `craft-pathops`, `addons::smart_pen` in `vectorcraft-tools`,
`cmd::addons::pen::tests` in `vectorcraft-engine` (each command one undo step, bad params refused, the tool's gestures
through the session), `addons::pen::tests` in `vectorcraft-ui-egui` (the submenu, the panel), and for the toolbars
`smart_pen_is_in_the_pen_flyout`, `a_saved_toolbar_without_smart_pen_keeps_its_layout` and
`a_torn_off_pen_group_shows_smart_pen` in `edit_toolbar::tests`
in `vectorcraft-ui-egui`, `smart_pen_is_in_the_pen_group_once` in `addons::tests` in `vectorcraft-tools` and
`headless_backend_methods` in `vectorcraft-mcp`. Commands: `docs/mcp.md`
› Smart Pen add-on.

## Color Effects add-on (2026-10-30)

A VectorCraft addition, not a feature of the reference app, so no area score moves. Effect › Color Effects adds live Exposure
(stops of linear light, offset and gamma), Desaturate and Invert Colors as colour adjustments evaluated with those of
Effect › Color Adjustments (`vectorcraft_effects::addons::color`), and `addon.color.filter` applies any colour adjustment
to the colours themselves through the Edit Colors pass. Object › Plug-ins › Color Effects and its panel reach them.
Tests: `addons::color` in `vectorcraft-effects` (exposure in stops, desaturate keeps lightness, invert twice is
identity), `cmd::addons::color::tests` in `vectorcraft-engine` (drawn live without changing the colours; a filter as one
undo step, with any adjustment and its params; bad requests refused) and `addons::color::tests` in
`vectorcraft-ui-egui` (the menus and the panel). Select by Color Kind (`addon.color.select`) selects the objects that use
spot colours, carry a colour adjustment, or are RGB, CMYK or grayscale images
(`select_by_color_kind_finds_spot_colours_effects_and_image_models`). Vector Halftone (`addon.color.halftone`) draws the
object as the dots Object › Vector Halftone makes, live: the screens and dots are shared
(`vectorcraft_effects::addons::halftone`), the renderer samples the art and keeps the dots while it doesn't change
(`vectorcraft_render::addons::halftone`), and Expand Appearance and the SVG, PDF, EPS and AI exporters write the paths.
Tests: `addons::halftone` in `vectorcraft-effects` (settings, tone, caps), `addons::halftone::tests` in
`vectorcraft-render` (drawn as dots, settings change them, unchanged art not sampled again, too many cells draw the
object as it is), `expand_appearance_gives_the_dots_object_vector_halftone_makes`,
`exports_write_the_dots_as_paths` and `a_halftone_past_the_caps_leaves_the_object_as_it_is` in `vectorcraft-engine`,
and `the_halftone_effect_dialog_has_the_command_fields_and_edits_the_effect` in `vectorcraft-ui-egui-tests-canvas`. Duotone
(`addon.color.duotone`) maps each colour's tone through one to four inks with their curves, a tint of a lone tone's
swatch (linked, so a spot tone separates on its plate) or the multiplied CMYK of several, live and through
`addon.color.filter`; Print Ink Fixes (`addon.color.printFixes`) limits total ink, removes white overprint and sets
black overprint in a CMYK document as one undo step. Tests: `addons::duotone::tests` in `vectorcraft-effects` (spot
tints, curves, multiplied inks, skip spot), `duotone_*` and `cmd::addons::color::print_fixes::tests` in
`vectorcraft-engine` (drawn and expanded, filter equals live then expand, ink limit, overprint, one undo step, bad
params and RGB documents refused), and `the_duotone_dialog_has_a_row_per_tone_and_the_curve_of_one` and
`print_ink_fixes_opens_its_options_and_runs_on_ok` in `vectorcraft-ui-egui`. Commands: `docs/mcp.md` › Color Effects
add-on.

## Color Effects add-on: Randomize Fill Colors (2026-11-29)

A VectorCraft addition, so no area score moves. Object › Plug-ins › Color Effects › Randomize Fill Colors… gives each selected filled path, compound path and live compound shape, and each one inside the selected groups and clipping groups, its own top fill color, picked at random and evenly: any color in the document's color mode, a linked tint of a global or spot swatch, or a gray, the tints and grays between a minimum and a maximum percent. Compound paths and live compound shapes take one color and keep their members' fills. An id naming a nested member targets the outermost compound. A seed repeats a result exactly, and the dialog starts with a new one whenever the document has changed. Objects without a fill, clipping paths, hidden and locked objects, objects inside hidden or locked groups and layers or on a locked artboard, generated graph design art, type, images, symbol instances, blends and envelopes keep their fills. A user compound path or live compound shape directly inside a graph series group takes a color unless that series is set to draw a compound design: a marker design while it draws markers, or a column design while it draws columns. New art made on a locked artboard takes a color while it is still selected. The command records one undo step when a fill changes and rejects bad params without a change. Tests: `a_user_compound_in_a_column_series_naming_an_undrawn_compound_marker_takes_a_color`, `cmd::addons::color::random_fill::tests` in `vectorcraft-engine` (each scheme and its range, the seed, groups, compound paths, live compound shapes and clipping groups entered, unfilled, hidden and locked objects left alone, CMYK documents, one undo step or none, bad params refused), `addons::color::random_fill::tests` and the add-on dialog family test in `vectorcraft-ui-egui` (typed values preview, OK and Cancel, the Swatch choice), and `command_sweep`. Commands: `docs/mcp.md` › Color Effects add-on.

## Arrange Tools add-on (2026-10-31)

A VectorCraft addition, not a feature of the reference app, so no area score moves. Object › Plug-ins › Arrange Tools: Arrange in
Grid… lays the top-level selected objects out in their stacking order from the back, in rows and columns (⌈√count⌉ by
default), one row or one column, each centred in a cell as wide as its column's widest object and as tall as its row's
tallest (visual bounds), with horizontal and vertical gaps, from the selection's top-left or centred on the artboard;
Swap Objects swaps the bounds centres of two objects, and Swap Objects and Sizes their widths and heights too; Replace
with Top Object… puts a copy of the topmost selected object centred on each of the others, in its stacking place, at its
own size, the replaced object's size or fitted inside it in proportion, deleting or keeping the replaced objects; Set
Size of Each… gives every object an exact width and/or height (one side may follow in proportion) about one of the nine
reference points; Zoom to Selection fits the active view to the selection. Sizes and places are measured as
`object.setBounds` measures them (Use Preview Bounds), strokes and effects scale as Scale Strokes & Effects says, each
command is one undo step, and the three dialogs preview on the canvas. Tests: `cmd::addons::arrange::tests` in
`vectorcraft-engine` (grid, row, column and artboard centring, visual bounds, swap with and without sizes and stroke
scaling, replace with each fit and kept originals in stacking order, size with proportions and reference points, one
undo step, off states, bad params refused), `addons::arrange::tests` in `vectorcraft-ui-egui` (the submenu, the
dialogs, Preview and Cancel, Zoom to Selection) and `command_sweep`. Commands: `docs/mcp.md` › Arrange Tools add-on.

## Arrange Tools add-on: Match Objects (2026-11-29)

A VectorCraft addition, not a feature of the reference app, so no area score moves. Object › Plug-ins › Arrange Tools › Match Objects… makes the other top-level selected objects (at most 20000) match one of them, the source: the key object, or the top or the bottom selected object. Each can take the source's width (the height following in proportion), its height (the width following), or both, measured as `object.setBounds` measures them (Use Preview Bounds) in each object's own bounding-box frame; its bounding-box angle; and its stacking place, directly above the source in its layer or group, in the order they had (targets already there keep their places; otherwise a clipping path keeps its place, so a match that would move one is refused, as is one that would move a target into or out of a locked layer or group, out of the blend input it is in, among a blend's inputs or into, out of or within a Live Paint group). Sizing and turning keep each object's reference point in place; with Use Preview Bounds, for an object the match turns that carries a visible geometry or 3D effect or a live compound shape on itself or on art inside it, or a visible geometry or 3D effect in the art of a symbol it places, the match is refused when pixel snapping would move that object's reference point or change a dimension it was asked to match. The same refusal applies, with or without Use Preview Bounds, to a turned object that is pixel-aligned, is a path of a pixel-aligned compound path, or holds pixel-aligned art or an instance of a pixel-aligned symbol. Strokes, effects and pattern tiles follow Scale Strokes & Effects and Transform Pattern Tiles. The source stays as it is, the dialog previews on the canvas, and OK is one undo step; no step when nothing changes. Places are matched with Align to Key Object (`object.align {to: "key"}`). Tests: `match_*` in `cmd::addons::arrange::tests` in `vectorcraft-engine` (each size, the key, top and bottom sources, angles about the center, stacking within and across layers, no step when matched, bad params), `real_match_keyboard_edits_preview_confirm_and_cancel` in `vectorcraft-ui-egui-tests-canvas` and `command_sweep`. Commands: `docs/mcp.md` › Arrange Tools add-on.

## Arrange Tools add-on: Group Overlapping Objects (2026-11-01)

A VectorCraft addition, not a feature of the reference app, so no area score moves. Object › Plug-ins › Arrange Tools › Group Overlapping Objects groups the top-level selected objects wherever their visual bounds overlap or touch, chains included (A overlapping B and B overlapping C makes one group of three), only among objects of the same layer or group; objects that overlap nothing stay as they are, each new group takes its frontmost member's place in the stacking order, and the groups and the loose objects stay selected. One undo step; at most 20000 objects, compared by a sweep along x with union-find. Tests: `group_overlapping_*` in `cmd::addons::arrange::tests` in `vectorcraft-engine` (chains, loners, stacking order, layers kept apart, visual bounds, no step when nothing overlaps, many objects), `group_overlapping_objects_runs_directly` in `vectorcraft-ui-egui` and `command_sweep`. Commands: `docs/mcp.md` › Arrange Tools add-on.

## Arrange Tools add-on: Randomize Opacity (2026-11-01)

A VectorCraft addition, not a feature of the reference app, so no area score moves. Object › Plug-ins › Arrange Tools › Randomize Opacity… gives each top-level selected object (or each of `ids`) its own object opacity, picked at random and evenly between a minimum and a maximum percent (30 to 100 by default); a seed (0 by default; the dialog starts with a new one whenever the document has changed) repeats a result exactly. A group takes one opacity of its own and the objects inside keep theirs. One undo step; a minimum above the maximum, a percent outside 0 to 100 or a seed that is not a whole number is refused without a change. Tests: `randomize_opacity_*` in `cmd::addons::arrange::tests` in `vectorcraft-engine` (range, one undo step, same and different seeds, defaults, `ids`, groups, bad params), `randomize_opacity_opens_its_dialog_and_runs_on_ok` in `vectorcraft-ui-egui` and `command_sweep`. Commands: `docs/mcp.md` › Arrange Tools add-on.

## Arrange Tools add-on: Sort Objects (2026-11-01)

A VectorCraft addition, not a feature of the reference app, so no area score moves. Object › Plug-ins › Arrange Tools › Sort Objects… sorts the top-level selected objects (or `ids`, at most 20000) by one attribute (width, height, area, x or y position, opacity or stacking order; small to large, large to small, or a random order from a seed) and gives them another in that order, the first the smallest value: the objects trade the values they have, or with Distribute Evenly the values step evenly from the smallest to the largest. Lining objects up left to right by size, restacking them so the largest is at the back, or giving them heights that step with their x position are each one run. Sizes and places are measured and set as `object.setBounds` measures them (Use Preview Bounds); a width, height or area changes about each object's centre (an area in proportion), and stacking order trades places only among objects of the same layer or group. One undo step; no step when nothing changes. Tests: `sort_*` in `cmd::addons::arrange::tests` in `vectorcraft-engine` (each attribute sorted by and applied, both directions, distribute, layers kept apart, the seeded random order, `ids`, no step when in order, bad params), `sort_objects_opens_its_dialog_and_runs_on_ok` in `vectorcraft-ui-egui` and `command_sweep`. Commands: `docs/mcp.md` › Arrange Tools add-on.

## Arrange Tools add-on: Add Artboard Guides (2026-11-29)

A VectorCraft addition, so no area score moves. Object › Plug-ins › Arrange Tools › Add Artboard Guides… adds a rectangular guide around the active artboard, or around every artboard, at the Offset typed: more than 0 puts it outside the artboard (a bleed line), less than 0 inside it (a safe-area line). The guides go on a top-level layer named Artboard Guides, made above the others the first time and reused after that with its lock and visibility as they are; a guide already anywhere in that layer with the same rectangle, from whichever corner and in whichever direction its path runs, is not added again. The dialog acts on the artboard the view shows. One undo step; no step when nothing is added. The dialog does not open, and `ui.menuDialog` returns an error, when the document has no artboards. An inset that leaves an artboard no width or no height is refused. `addon.arrange.artboardGuides` also takes a list of artboards. Tests: `cmd::addons::arrange::artboard_guides::tests` in `vectorcraft-engine` (outside and inside offsets, the active artboard and the one the journal records, every artboard and listed ones, the layer reused with its lock and visibility, no repeat and no step, a guide grouped inside the layer, a guide drawn from another corner or the other way round, Release Guides, bad params and too large an inset refused, off without artboards), `real_artboard_guide_edits_reach_the_preview_and_ok_adds_one_undo_step`, `add_artboard_guides_puts_one_around_every_artboard_and_refuses_too_large_an_inset`, `add_artboard_guides_does_not_open_without_artboards` and `add_artboard_guides_uses_the_artboard_the_view_shows` in `vectorcraft-ui-egui`, and `command_sweep`. Commands: `docs/mcp.md` › Arrange Tools add-on.

## Arrange Tools add-on: Offset Objects (2026-11-29)

A VectorCraft addition, so no area score moves. Object › Plug-ins › Arrange Tools › Offset Objects… chains the top-level selected objects one after another in a row (left to right) or a column (top to bottom) with a gap of −1000000 to 1000000 pt (10 by default; a negative gap overlaps them). The order is the stacking order from the back, or the position (left edges in a row, top edges in a column), and Reverse Order runs it the other way. The first object stays where it is; each later one moves only along the row or column so that it starts the gap past the end of the one before it, and keeps its place across it. An object aligned to the pixel grid snaps to it after it moves, so the gap before it can differ from the requested gap, and the next one starts from where it snapped. An Objects on Path group is measured with its members put back on the path after it moves. Objects are measured by their visual bounds, a clipping group by its mask. One undo step; no step when nothing moves. Tests: `offset_*` in `cmd::addons::arrange::tests` in `vectorcraft-engine` (row and column, both orders and reversed, a negative gap, strokes and clipping groups, no step, locked objects left out, bad params), `real_offset_*` in `vectorcraft-ui-egui` and `command_sweep`. Commands: `docs/mcp.md` › Arrange Tools add-on.

## Arrange Tools add-on: Mark Bounds of Each (2026-11-29)

A VectorCraft addition, so no area score moves. Object › Plug-ins › Arrange Tools › Mark Bounds of Each… draws marks on each top-level selected object's bounds (at most 20000 objects), rather than around the whole selection. Draw is Corner Marks by default (four inward L-shaped marks in a group named Corner Marks), or Rectangle (one closed path named Bounds). Bounds is Geometric Bounds by default (strokes not counted), or Visual Bounds (strokes, brush art and effects as drawn). Length is 0.001 to 1000000 pt (10 by default), with each corner leg capped at half the side it runs along; Length is off in the dialog for Rectangle. Weight is 0.01 to 1000 pt (1 by default), and Color defaults to red (`#ff0000`); an RGB color takes the document's color mode. The marks have no fill and the stroke given. Each goes directly above its object, or above the outermost clip group, clipping sublayer or live object (a blend, compound path, compound shape, Shaper group, Objects on Path group, Live Paint group, dimension, graph, flare, envelope, mesh, repeat, intertwine, Image Trace group, generated art group, graph series, graph design copy or clipping pieces group) that holds it; a clipping top-level layer keeps the marks inside it. In isolation mode, marks that would go outside the isolated art are an error with no undo step. Selected parts of compound paths, envelopes, meshes, repeats, Shaper groups and blends with a stored spine or Align to Path, and hidden Image Trace sources, are measured as the outermost such live object, with one set of marks per object. Other blend keys and compound shape operands keep their own bounds. Clip groups are measured by their clipping path, other groups by their members together. For flat objects, corner marks become lines along their nonzero side; an object whose sides are too short for any leg gets no corner marks. Guides and objects without bounds, such as empty groups, are skipped; nothing to mark is an error with no undo step. The new marks become selected, in one undo step. The dialog has Preview; OK keeps the marks and Cancel removes the preview. Tests: `each_object_gets_inward_corner_marks_above_it_in_one_step`, `length_weight_color_and_the_rectangle_style`, `a_leg_is_at_most_half_the_side_it_runs_along_vertically`, `geometric_bounds_leave_strokes_out_and_visual_bounds_count_them`, `visual_bounds_enclose_a_drop_shadow_and_geometric_bounds_leave_it_out`, `visual_bounds_enclose_brush_art_on_paths_and_in_groups`, `groups_by_their_members_and_clip_groups_by_the_clipping_path`, `marks_go_outside_a_clipping_sublayer_but_stay_in_a_clipping_top_layer`, `marks_on_envelope_sources_follow_the_drawn_bounds_once_per_live_object`, `marks_on_a_blend_key_or_compound_shape_operand_go_above_the_live_object`, `marks_on_a_dimension_part_go_above_the_live_object`, `marks_on_an_image_trace_part_go_above_the_live_object`, `marks_on_an_outlined_glyph_stay_directly_above_it_inside_the_outlines_group`, `flat_objects_get_lines_and_guides_and_empty_groups_none`, `an_object_too_small_for_corner_legs_gets_no_empty_group` and `bad_params_are_refused_and_it_is_off_without_a_selection` in `cmd::addons::arrange::marks::tests` in `vectorcraft-engine`; `real_mark_bounds_edits_reach_the_preview_ok_keeps_them_and_cancel_drops_them` and `mark_bounds_sends_the_dialog_values_to_its_command` in `crates/ui-egui-tests-canvas/src/addons/arrange/tests.rs` in `vectorcraft-ui-egui`; and `command_sweep`. Commands: `docs/mcp.md` › Arrange Tools add-on.

## Arrange Tools add-on: Group by Row (2026-11-29)

A VectorCraft addition, so no area score moves. Object › Plug-ins › Arrange Tools › Group by Row… puts the top-level selected objects (at most 20000) into one group for each row: an object joins a row when its visual bounds, a clipping group's by its mask, overlap the row from top to bottom. Group By Columns does the same from left to right. Extents that only touch stay apart, an object that overlaps two rows joins them, and only objects in the same layer or group and on the same artboard share a row; an object alone in its row stays as it is. Each new group takes its frontmost member's place in the stacking order, and the groups and the objects left alone stay selected. One undo step; no step when no row holds two objects. Tests: `group_rows_*` in `cmd::addons::arrange::tests` in `vectorcraft-engine` (rows and loners, columns, an object spanning two rows, layers and artboards kept apart, strokes and clipping groups, locked objects left out, bad params, 20000 objects), `real_group_by_row_*` in `vectorcraft-ui-egui` and `command_sweep`. Commands: `docs/mcp.md` › Arrange Tools add-on.

## Type Tools add-on: Text Tweaker (2026-11-03)

A VectorCraft addition, not a feature of the reference app, so no area score moves. Object › Plug-ins › Type Tools › Text Tweaker… gives one character attribute (size, baseline shift, character rotation, horizontal or vertical scale, tracking, leading or stroke weight) to the selected characters letter by letter, from a start value to an end value along a straight ramp, an ease in and out, a bow, a spike or at random with a seed, while the text stays live and editable (#4924). With Block enabled, a leading ramp sets Line Gap from the first changed character instead of varying leading across the text. Values are set as the Character panel sets them, in its units and ranges, so scaled type takes the sizes shown; spaces and line breaks are skipped unless asked for, each type object gets its own ramp, the range is the Type tool's selection or all the text of the selected type objects, and the run is one undo step from a dialog with Preview. Tests: `cmd::addons::typetools::tests` in `vectorcraft-engine` (each shape, each attribute, skipped spaces, ranges, one ramp per object, seeded random values, scaled type, one undo step, bad params refused), `addons::typetools::tests` in `vectorcraft-ui-egui` (the submenu, the dialog, Preview and Cancel, OK) and `command_sweep`. Commands: `docs/mcp.md` › Type Tools add-on.

## Type Tools add-on: Release Type on a Path (2026-11-05)

A VectorCraft addition, not a feature of the reference app (it has no command for this), so no area score moves. Object › Plug-ins › Type Tools › Release Type on a Path… splits each selected type on a path into point type holding the same text and the plain path it was set on, or keeps only one of them (#5532). The path keeps its exact shape (open or closed, anchors and handles, the object's transform), layer and place in the stacking order, with no fill and no stroke since type paths carry no paint of their own. The text keeps its runs, character and paragraph attributes and becomes point type on one straight line whose baseline starts where the first character sat on the path; Type on a Path Options don't apply to point type and are dropped. Keep Original leaves the type on a path and adds the released objects above it. Other objects are left alone and a selection with no type on a path makes no undo step; otherwise the run is one undo step, the released objects are selected, and the dialog's Preview works as Type on a Path Options' does (#5360). Tests: `cmd::addons::typetools::tests::release` in `vectorcraft-engine` (each mode, Keep Original, mixed and empty selections, closed, open, curved and flipped paths, transformed and grouped type, multi-style and unicode text with a centred paragraph, empty type, undo and redo, preview, cancel and commit, bad params refused), `release_type_on_a_path_previews_cancels_and_runs_on_ok` in `vectorcraft-ui-egui` and `command_sweep`. Commands: `docs/mcp.md` › Type Tools add-on › Release Type on a Path.

## Type Tools add-on: Create Font Sheet (2026-11-29)

A VectorCraft addition, so no area score moves. Object › Plug-ins › Type Tools › Create Font Sheet… sets a line of sample text once in each font family the font menus list, or in the families whose name contains a filter, each entry labeled with its font's name unless labels are switched off, as point type flowed down columns on the active artboard (or the one `artboard` names; the journal records the active one, so a replay uses the same artboard). Every line is aligned left, right-to-left samples too, so each starts at its column's left edge. When the artboard is full, Add Artboards When Full (on by default) adds new artboards of the same size to its right for the rest; with it off, the rest is laid out in the same places to the right without artboards. Every Style gives each style of a family its own entry; families whose font can't be loaded, and composite fonts whose part setting the sample can't, are left out, listed in `skipped` and named in `warning`. Entries whose font lacks a glyph needed by the sample stay on the sheet, are listed in `fallback` and named in `warning`. Each row is as tall as the tallest laid-out entry, so a composite font that enlarges the sample does not overlap. The sheet is one selected group made in one undo step, from a dialog whose Preview starts off (`addon.type.fontSheet`); its preview and OK set the sheet on the artboard active in the view when it opens, and while it is open, Delete Artboard, Cut Artboard, Delete Empty Artboards and Artwork Cleanup's Empty Artboards return an error when they would delete that artboard, also when a running script calls them through `vc.run`. Tests: `cmd::addons::typetools::font_sheet::tests` in `vectorcraft-engine` (labels, columns and margins, new artboards and none, the filter, every style, fonts and styles that don't load, composite fonts' row heights and missing parts, undo, a locked layer, bad params refused), `addons::typetools::font_sheet::tests` (including the artboard active when the dialog opens) and the Create Font Sheet row of `add_on_dialogs_preview_cancel_and_run_their_command` in `vectorcraft-ui-egui-tests-canvas`. Commands: `docs/mcp.md` › Type Tools add-on › Create Font Sheet.

## Type Tools add-on: Make Numbers Sequence (2026-12-01)

A VectorCraft addition, so no area score moves. Object › Plug-ins › Type Tools › Make Numbers Sequence… numbers the selected type objects from a start value by a step, optionally stopping at an end value, and each number replaces the whole text, every number in it, or every `{%n}` placeholder (#10448). The objects are taken in stacking order, by rows or by columns, or in a seeded random order, with optional leading and trailing zeros, and the objects past the end can be deleted. When numbers or placeholders are replaced, an unthreaded object that holds none, and a threaded frame whose whole story holds none, are skipped before the ordering, so they take no number and are never deleted. A threaded frame is checked once per thread, against its whole story. Locked and hidden type is left alone, a clipping mask is not deleted, and bad parameters are refused. Any other threaded type is refused. A run that changes the document is one undo step, and a run that changes nothing makes none. The dialog has Preview. It is based on Sergey Osokin's MIT-licensed MakeNumbersSequence script. Tests: `cmd::addons::typetools::numbers::tests` in `vectorcraft-engine`, `addons::typetools::numbers::tests` in `vectorcraft-ui-egui` and `command_sweep`. Commands: `docs/mcp.md` › Type Tools add-on.

## Unit Converter add-on (2026-11-14)

A VectorCraft addition, so no area score moves. Object › Plug-ins › Unit Converter opens a panel with one number field per unit of Preferences › Units › East Asian Type (pt, picas, in, mm, cm, px, ft & in, m, yd, ft, Q, Ha), as proposed in #5528. A length typed in any field, with units and arithmetic as every number field reads them, updates the others as it is typed; text that does not read leaves them as they were. From Selection reads the selection's width and height as the Transform panel measures them, Width or Height picks which one the fields show, and Apply sets that side of the selection through `object.setBounds` as the Transform panel's W or H field does (its reference point, Constrain Width and Height Proportions and its Transform Object Only, Pattern Only or Both choice) as one undo step, with no step when the size is already that length. Each field's copy button copies its value, with its unit when Copy with Units is on. Agents use `addon.units.convert` and `addon.units.selectionSize`, which change nothing in the document (`docs/mcp.md`). Tests: `cmd::addons::units::tests` in `vectorcraft-engine` (every unit, number-field syntax, preview bounds and selected anchors, bad params and unknown keys refused), `addons::units::tests` in `vectorcraft-ui-egui` (typing, From Selection and a changed selection, Apply with the Transform panel's reference point, proportions, pattern choice and a symbol's registration point, copy, screen-reader names) and `command_sweep`.

The `addon.units.convert` command rejects numbers that look like grouped integers even in expressions such as
`1,500+2`. The panel treats separators according to the input locale.

## Cutting Tools add-on: Stencil Bridges (2026-11-12)

A VectorCraft addition, so no area score moves. Object › Plug-ins › Cutting Tools › Stencil Bridges… cuts strips of a set width (0.01 to 1000 pt, 2 by default) out of the selected art so that a stencil cut from it keeps its islands, such as the inside of an O or a hole in a shape, attached to the sheet ([stencil islands and bridges](https://en.wikipedia.org/wiki/Stencil)). Every island is joined to the sheet, directly or through another island, by the shortest crossings that fit, then gets more bridges spread around it up to the count asked for (1 to 16); bridges run vertically, horizontally or along the shortest crossing among 12 directions 15° apart. The art is measured by the area its outlines enclose (hidden objects left out), type by its glyph outlines without converting the type, and becomes one compound path with the gaps cut; the selected objects that make up the art go to a new hidden layer, Stencil Original, or are replaced, and selected objects with no outlines stay where they are. Art with no islands is left as it is with a message and no undo step, islands the cut result still encloses are counted and reported, and the run is one undo step. Tests: `addons::stencil::tests` in `craft-pathops` (an O, two holes, nested islands, curved outlines, width, direction, the shortest crossing at an angle, more bridges per island and their spacing, narrow islands, slivers, outlines that touch at a corner, the curve tolerance, open outlines, limits and the work budget), `cmd::addons::cutting::stencil::tests` in `vectorcraft-engine` (the hidden layer and undo, replacing, width with units, type, hidden group members, objects with no outlines, the result's paint, kind and place in the stacking order, no islands, narrow islands, bad params refused), `stencil_bridges_opens_its_dialog_and_runs_on_ok` in `vectorcraft-ui-egui` and `command_sweep`. Commands: `docs/mcp.md` › Cutting Tools add-on › Stencil Bridges.

## Cutting Tools add-on: Weed Box and Lines (2026-11-12)

A VectorCraft addition, not a feature of the reference app, so no area score moves. Object › Plug-ins › Cutting Tools › Weed Box and Lines… (`addon.cutting.weed`) adds a weed box and weeding lines around the selected art for vinyl cutting ([what a weeding border is](https://help.arlon.com/what-is-a-weeding-border)). The rest is VectorCraft's own: the box is a rectangle at a margin around the art, and the lines run across it horizontally, vertically or both ways, by count or by spacing, and stop at the art's outlines or at a gap from them. The box and the lines are straight paths stroked in a chosen swatch ([Registration] by default), in one group named Weeding on top of the current layer, added as one undo step. The art is measured by the outlines a cutter cuts: compound paths by their fill rule, type by its glyph outlines, clip groups by what shows, images by their frames, placed files by the art they show, symbol instances by their art, and blends and other live objects by the art they draw. The dialog has Preview. Tests: `cmd::addons::cutting::weed::tests` in `vectorcraft-engine`, `weed_box_and_lines_previews_cancels_and_runs_on_ok` in `vectorcraft-ui-egui` and `command_sweep`. Commands: `docs/mcp.md` › Cutting Tools add-on › Weed Box and Lines.

## Cutting Tools add-on: Banner Hems and Grommets (2026-11-13)

A VectorCraft addition, so no area score moves. Object › Plug-ins › Cutting Tools › Banner Hems and Grommets… (`addon.cutting.banner`) marks where a printed banner is hemmed ([hem](https://en.wikipedia.org/wiki/Hem)) and where its grommets go ([grommet](https://en.wikipedia.org/wiki/Grommet)). The rest is VectorCraft's own: the banner is the selected art's bounds or each artboard; each chosen side gets a hem line at a set depth inside its edge (1 in by default) and grommet marks at a set inset (0.5 in), one at each end of the side and the rest spread evenly at most a set spacing apart (24 in), with one grommet at a shared corner. Each grommet mark is a circle with a cross through its center. The marks are stroked in a chosen swatch ([Registration] by default), in one group named Banner Marks per banner on top of the current layer, added as one undo step. The dialog has Preview. Tests: `cmd::addons::cutting::banner::tests` in `vectorcraft-engine`, `banner_hems_and_grommets_previews_cancels_and_runs_on_ok` in `vectorcraft-ui-egui` and `command_sweep`. Commands: `docs/mcp.md` › Cutting Tools add-on › Banner Hems and Grommets.

## Cutting Tools add-on: Nest Shapes (2026-11-14)

A VectorCraft addition, so no area score moves. Object › Plug-ins › Cutting Tools › Nest Shapes… (`addon.cutting.nest`) moves the selected objects close together onto a sheet or a roll of material ([packing problems](https://en.wikipedia.org/wiki/Packing_problems)). The rest is VectorCraft's own: the sheet is an artboard, or a set width and height from its top-left corner, and a roll is a set width with no end; a margin is kept inside the edges and a spacing between objects. Objects are packed by their bounding boxes, with or without strokes and effects (shadows, glows and blurs included), the tallest first, each where its bottom edge is highest and then furthest left; with Rotate an object may turn 90° where that places it higher or where only the turned object fits. Objects that do not fit go in a column to the right of the sheet, in stacking order. The command is one undo step, and its result gives the length of material used. The dialog has Preview. Tests: `cmd::addons::cutting::nest::tests` in `vectorcraft-engine`, `nest_shapes_previews_cancels_and_runs_on_ok` in `vectorcraft-ui-egui` and `command_sweep`. Commands: `docs/mcp.md` › Cutting Tools add-on › Nest Shapes.

## Path Precision Tools add-on: Common Tangents (2026-11-15)

A VectorCraft addition, so no area score moves. Object › Plug-ins › Path Precision Tools › Common Tangents… (`addon.pathtools.commonTangents`) adds the common tangent lines of two convex closed paths ([tangent lines to circles](https://en.wikipedia.org/wiki/Tangent_lines_to_circles)) as separate open paths: external, internal or all, with the line joining the two centers if asked. The rest is VectorCraft's own: an ellipse drawn with the Ellipse tool, turned or scaled, is measured as an exact ellipse, and any other path must be closed, have one outline and bend the same way all around. Each line runs between the points where it touches the two paths. Separate paths have four tangents, overlapping paths only external ones (two for ellipses), and a path inside the other has none, in which case nothing changes and a message says why. Paths that touch, from outside or from inside, share one tangent there instead: a line centered on the point where they touch and as long as the narrower path is wide along it. Since 2026-11-18 one of the two may be a point (a path of one anchor): the lines run from the point to where they touch the path, two from a point outside it, one at a point on its outline, or at most a billionth of the larger of the path's size and the point's distance from its center away from it (centered on the point, or covering the straight side it lies on), and none from a point inside, with a message; the centerline runs from the point to the path's center, and every Tangents choice gives the same lines. The lines take the current stroke and no fill; one undo step. The dialog has Preview. Tests: `addons::pathtools::tangents::tests` in `craft-pathops` (circles against the closed form, turned ellipses against a brute-force scan, nested, overlapping and touching circles, a convex Bézier path, flat sides, squares meeting at a corner, a curve touched beside an anchor, a point outside a turned ellipse, on a circle, inside it, beside a square and at its corner, on a turned outline, within the touching tolerance, refused outlines), `cmd::addons::pathtools::tangents::tests` in `vectorcraft-engine`, `common_tangents_previews_cancels_and_runs_on_ok` and `common_tangents_on_a_point_gives_the_same_lines_for_every_choice` in `vectorcraft-ui-egui-tests-canvas` and `command_sweep`. Commands: `docs/mcp.md` › Path Precision Tools add-on.

## Path Precision Tools add-on: Divide into Dashes (2026-11-01)

A VectorCraft addition, not a feature of the reference app, so no area score moves. Object › Plug-ins › Path Precision Tools › Divide into Dashes… cuts the selected paths into separate open paths along the curve (arc length, not straight distance): each `dash` long (0.01 to 1000000 pt, 10 by default) with `gap` between them (0 by default: the pieces touch); the gap pieces are left out unless Remove Gaps is off. With direct-selected segments (or anchors) only those runs are divided, the pattern running on across segments that follow one another, and the rest of such a path stays as pieces of its own. Fit to Corners and Ends gives every run between corners and ends a whole number of dashes, all stretched or squeezed alike so it starts and ends on a dash (a closed path without corners holds whole periods); otherwise the lengths are exact and each run's last piece is what is left. Every piece keeps the path's appearance and is selected; one undo step; at most 100000 pieces (more is refused). The dialog takes lengths in any unit and previews on the canvas. Tests: `dashes::tests` in `craft-pathops` (exact and fitted lengths, curves measured along them, picked segments on open and closed paths, the piece cap and bad patterns), `divide_into_dashes_*` in `cmd::addons::pathtools::tests` in `vectorcraft-engine` (gaps removed or kept, fitted lengths, the stroke kept, one undo step, selected segments only, bad params and too many pieces refused), `divide_into_dashes_opens_its_dialog_previews_and_runs_on_ok` in `vectorcraft-ui-egui` and `command_sweep`. Commands: `docs/mcp.md` › Path Precision Tools add-on.

## Path Precision Tools add-on: Tangent Circle (2026-11-15)

A VectorCraft addition, so no area score moves. Object › Plug-ins › Path Precision Tools › Tangent Circle… (`addon.pathtools.tangentCircle`) draws the circles that touch two selected paths or compound paths at a set radius, or that touch three of them; for three circles these are the solutions of the [problem of Apollonius](https://en.wikipedia.org/wiki/Problem_of_Apollonius), up to eight. The rest is VectorCraft's own: a circle touches a shape when it meets the outline without crossing it (the whole outline outside the circle or inside it), so it is tangent at a smooth point and passes through a corner or an open end; circles, ellipses at any angle and other closed or open paths all take part, a compound path's members as one outline. Circles are solved in closed form, each answer then moved onto the drawn Bézier outlines; other shapes are searched on a grid and refined with Newton's method on the curves, and with three shapes circles up to 64 times the diagonal of the box around the shapes' anchors and handles are found. The circles are listed by radius, then top to bottom, then left to right; the dialog previews every circle found, or one picked by number, and OK draws them with the current paint as one undo step. No circle, more than 64 (shapes touched along a whole curve) and more than 2000 segments are errors. Tests: `tangent_circle::tests` in `craft-pathops` (three circles: two known circles and eight distinct ones in a steady order; two circles and a radius; the search against the closed form; rotated and skewed ellipses against an independent solve of every combination; two circles close together; squares; a compound path moved far off and scaled; open paths and the errors), `cmd::addons::pathtools::tangent_circle::tests` in `vectorcraft-engine`, `tangent_circle_previews_picks_one_cancels_and_runs_on_ok` in `vectorcraft-ui-egui-tests-canvas` and `command_sweep`. Commands: `docs/mcp.md` › Path Precision Tools add-on.

## Path Precision Tools add-on: Add Bounding Rectangle and Add Bounding Circle (2026-11-17)

A VectorCraft addition, so no area score moves. Object › Plug-ins › Path Precision Tools › Add Bounding Rectangle (`addon.pathtools.boundingRectangle`) draws a live rectangle on the selection's geometric bounding box, and Add Bounding Circle (`addon.pathtools.boundingCircle`) draws the [smallest enclosing circle](https://en.wikipedia.org/wiki/Smallest-circle_problem) of the selected outlines, with curves flattened to within 0.01 pt and the radius 0.01 pt larger, so the circle holds the curves. A curve is split into 1,024 pieces at most. One command makes at most 1,048,576 splits at any depth, and with `each` every shape gets an equal share. A shape that has used up its share splits each further curve into at most 8 pieces, with at most 7,340,032 more splits shared the same way (8,388,608 in all), and then counts each further curve whole. A piece that still bends more counts by the hull of its control points cut down to its bounding box, which can make the circle larger than the smallest one. Before the 0.01 pt is added, the circle around a circle of four curves is less than 0.3% larger when each curve is split into 8 pieces, and about 14% larger when each counts whole. Both use the current paint, go on top of the current layer or the isolated group, and are one undo step; shapes with no size are skipped (#6966). The commands take `each` (one shape per object) and `offset`, and the menu items Add Bounding Rectangle… and Add Bounding Circle… open a dialog with Offset, One per Object and Preview. Tests: `shapes::tests` in `craft-geom` (`enclosing`, `convex_hull`), `cmd::addons::pathtools::bounding::tests` in `vectorcraft-engine` and `addons::pathtools::tests` in `vectorcraft-ui-egui` (`add_bounding_rectangle_and_circle_open_a_dialog_with_offset_and_one_per_object`). Commands: `docs/mcp.md` › Path Precision Tools add-on.

## Path Precision Tools add-on: Add Inscribed Circle (2026-11-22)

A VectorCraft addition, so no area score moves. Object › Plug-ins › Path Precision Tools › Add Inscribed Circle (`addon.pathtools.inscribedCircle`) draws the largest live circle inside each selected closed path or compound path, centered on the shape's [pole of inaccessibility](https://en.wikipedia.org/wiki/Pole_of_inaccessibility). The rest is VectorCraft's own: the shape is first resolved under its fill rule into outer contours and holes, flattened to within 0.005 pt and searched in square cells best first, and the radius is measured from the center to the curves, within 0.02 pt of the largest (when the filled area's box is less than 10 pt across, within a five-hundredth of its narrower side), and the circle is then drawn 0.03% smaller, by as much as its four curves reach past a true circle, so it stays inside. The searches of one command share one work limit. The circles use the current paint, go on top of the current layer or the isolated group (inside an isolated compound path they join it and take its appearance), and are one undo step (#6966). Open paths, other objects, shapes that fill no area, and outlines past 262,144 anchors or flattened pieces or the search's limits are errors. Tests: `addons::pathtools::inscribed::tests` in `craft-pathops` (a square, a concave shape, a ring under both fill rules, overlapping subpaths, a small shape, a shape narrower than 0.01 pt, a hairline hole, a small area left by the fill rule, the edge and work limits, a shared work limit, a long thin shape, a long rectangle, a fill far smaller than the precision, a lens and a bowed strip thinner than the flattening tolerance, the cell limit, no area), `cmd::addons::pathtools::inscribed::tests` in `vectorcraft-engine` and `addons::pathtools::tests` in `vectorcraft-ui-egui` (`add_inscribed_circle_draws_its_circles_without_a_dialog`). Commands: `docs/mcp.md` › Path Precision Tools add-on.

## Path Precision Tools add-on: Expand Dashes into Paths (2026-11-01)

A VectorCraft addition, not a feature of the reference app, so no area score moves. Object › Plug-ins › Path Precision Tools › Expand Dashes into Paths turns the dashed stroke of each selected path and compound path into separate open paths, one per dash, for cutters and plotters that need the centre lines rather than Outline Stroke's filled outlines. The dashes are laid out by the renderer's own dash code, so they match what the canvas draws: the dash pattern, its offset and Align Dashes to Corners and Path Ends, a dash running on through the start of a closed path, a dash all the way round staying closed, and under a round or projecting cap each dot (a dash of no length) as a path on its point. Each dash keeps the path's appearance with the top stroke's dashes and arrowheads off; the path's fills stay on it, below its dashes; a compound path's dashes are plain paths. One undo step; the dashes are selected; at most 100000 (more, or a pattern too fine to draw, is refused). Tests: `expand_dashes_*` in `cmd::addons::pathtools::tests` in `vectorcraft-engine` (the stroke kept with dashes off, the offset, one undo step, the fill kept below, dashes centred on corners when aligned, dots under round and butt caps, compound paths, refusals and the piece cap), `the_plugins_submenu_selects_the_tools_and_opens_the_anchor_inspector` in `vectorcraft-ui-egui` and `command_sweep`. Commands: `docs/mcp.md` › Path Precision Tools add-on.

## Path Precision Tools add-on: Tangent Circle Tool (2026-11-17)

A VectorCraft addition, so no area score moves. The Tangent Circle Tool (`tangentCircle`; Object › Plug-ins › Path Precision Tools and the All Tools drawer) draws a circle on two clicked path segments: tangent to the first at the point clicked (its center on the normal there) and touching the second segment or one beside it on its subpath, the touch nearest the pointer winning. Shift gives the circle the tool's radius, and a drag from the second segment sets the radius to the drag's length (Shift: steps of 1, 2 or 5 times a power of 10 pt, at least 4 screen pixels; Cmd/Ctrl: a tenth of the movement); with a radius the circle may touch the first segment anywhere along it. Before the click the circle shows with its center, radii and radius, or a note says there is none. The circles are found by sampling the distance to the second segments along the first segment's normal (or along the first segment, for a radius) and taking the places where it equals the radius (samples, bisection where it crosses, and a search where it only touches). Left out are circles whose nearest point of the second segments is not on the circle (within a millionth of the radius: where the first segment turns back on itself the distance jumps past the radius without a touch), circles that cross the first segment, circles that touch both segments at one point, circles without a finite radius above 0, circles too small or too large for three of their points to give them back in floating point, and circles that would reach past the canvas; a circle found twice (the same center, touching the first segment at the same point) is kept once. The circle is a new ellipse with the current paint, one undo step; the first segment stays picked until it is drawn, also when drawing fails or the press is canceled, and the circles are looked for again when a live preview, or one that was canceled, changes either segment without an undo step (a changed first segment is forgotten). Tests: `tangent_circle::tests` in `craft-pathops` (parallel and crossing lines, a curved second segment, a corner's fillet, lines twice the radius apart, a touch between the places tried, the ends of a line with its handles on its anchors, a circle that crosses the first segment, a first segment that turns back, no circle), `addons::tangent_circle::tests` in `vectorcraft-tools` (two clicks, Shift and the radius option, a drag with Shift and Cmd/Ctrl, no circle and Escape, a canceled press, a canceled preview, a circle its three points cannot draw, a circle past the canvas), the session test for a failed draw in `vectorcraft-engine` and the Path Precision Tools menu, options, drawer and catalog tests in `vectorcraft-ui-egui`. Commands: `docs/mcp.md` › Path Precision Tools add-on.

Add Points to Existing Paths (2026-11-20): the tool's `addPoints` option (in its options, off to start) also adds an anchor point where the circle touches each of the two segments, splitting them without changing their shape, in the circle's undo step; a touch at an existing anchor adds none. Alt held at the release turns the option the other way for that circle, and a dot beside the pointer shows while it is in effect. Tests: `addons::tangent_circle::tests::add_points_*` in `vectorcraft-tools`, `the_tangent_circle_tool_adds_points_where_the_circle_touches_in_one_step` in `vectorcraft-engine`, and the options dialog test in `vectorcraft-ui-egui`.

The tool's options dialog also sets the preview and how a segment is picked, the options the help page lists (https://docs.astutegraphics.com/subscribe/tangent-circle-tool): Circle Center and Circle Radii Lines (`center`, `radii`) show or hide the center cross and the radii, Color (`color`: red, blue, magenta, green, black or gray) colors the circle, the cross, the radii and the note, Snap Tolerance (`snapTolerance`, screen pixels) is how near the pointer picks a segment with Smart Guides on, the Smart Guides Snapping Tolerance counting when it is larger, and Snap When Smart Guides Are Off (`snapWithoutGuides`) keeps that reach with Smart Guides off; without it the Selection Tolerance applies. Of the segments within reach the nearest is picked. The defaults (both shown, red, 3 px, snapping on) and the 0 to 25 px range are VectorCraft's own; they are kept with the preferences, and `tool.setOption` gives an error for a value an option does not take. Tests: `addons::tangent_circle::tests` in `vectorcraft-tools` (the preview options, the snapping reach, the options' values) and `the_tangent_circle_options_set_the_preview_and_snapping` in `vectorcraft-ui-egui-tests-canvas`.

Ask For Circle Radius and Auto-Update Default (2026-11-20): two options of the tool (`askRadius`, `autoUpdateDefault`, both off to start with). With Ask For Circle Radius on, a click on the second segment that finds a circle, with or without Shift, opens a Tangent Circle dialog at that circle's size instead of drawing; a drag draws at once. The dialog has a Diameter and a Radius, each updating the other. Each size typed previews the circle of that radius nearest the click, a radius with no circle there, an edit to either segment after the click, or another active document, shows the note and leaves OK off, a target layer that is locked or hidden says so and leaves OK off, a radius typed outside 0.01 to 1,000,000 pt (other than the click's own) shows an error and leaves OK off, OK draws the circle in one undo step, with its anchor points when Add Points to Existing Paths was in effect at the click, and Cancel draws nothing and keeps the first segment picked. With Auto-Update Default on, OK also makes the radius given the tool's Shift radius when it is from 0.01 to 1,000,000 pt. Tests: `ask_for_circle_radius_opens_the_dialog_after_a_click_but_not_after_a_drag`, `the_radius_dialog_knows_when_its_segments_changed` and `the_radius_dialog_adds_the_anchors_of_its_circle` in `vectorcraft-tools`, and `the_radius_dialog_previews_says_when_there_is_none_cancels_and_draws_on_ok`, `ok_adds_the_anchor_points_with_the_circle_in_one_undo_step`, `another_document_or_a_segment_changed_after_the_click_gives_no_circle`, `a_failed_ok_keeps_the_preview_for_cancel`, `a_click_found_radius_outside_the_tool_range_can_be_drawn`, `a_circle_the_target_layer_cannot_take_shows_why_and_leaves_ok_off`, `a_switch_to_another_document_leaves_its_interaction_alone`, `a_second_click_replaces_the_open_dialog` and `a_radius_that_is_not_a_number_is_refused_and_keeps_the_circle` in `vectorcraft-ui-egui`.

## Path Precision Tools add-on: Trim at Crossings (2026-11-13)

A VectorCraft addition, not a feature of the reference app, so no area score moves. Object › Plug-ins › Path Precision Tools › Trim at Crossings Tool (also in the Scissors tool's group in both shipped toolbars, after the Knife, since 2026-11-16; a toolbar edited before keeps its saved layout until Reset Toolbar; no shortcut) removes stretches of paths between the places where they are crossed by another path or by themselves, on any path that can be edited, selected or not. A click removes the stretch under the pointer, a drag removes every stretch its freehand line crosses, and an Alt-drag removes every stretch its rectangle touches (until 2026-12-08 a drag drew the rectangle and an Alt-drag the line); each is one undo step, and Escape during a drag removes nothing. A closed path that loses a stretch becomes open, with Join on an open path of only one subpath that loses just one middle stretch becomes two paths with its appearance in its place in the stacking order, and a path that nothing crosses is removed whole. Where a stretch is removed, the adjacent piece ends in an anchor at that crossing. With Join on, no anchor is added where two stretches that stay meet. The tool's Join option (Control bar and Tool Options, on by default, kept with the preferences; `join` on the command) keeps the stretches a path has left side by side as one path; with it off, in a subpath that loses a stretch, each stretch that stays between two crossings or between a crossing and an open end becomes a path of its own, ending in an anchor at each crossing it was divided at, with the path's appearance, in the path's place in the stacking order, or a subpath of its own in a path of several subpaths, still one undo step (2026-12-08; tests `with_join_off_the_tool_leaves_each_stretch_between_crossings_a_path_of_its_own` and `join_false_divides_*` in `vectorcraft-engine`, `the_trim_tool_s_join_checkbox_sets_the_option` in `vectorcraft-ui-egui-tests-canvas`). A subpath that loses no stretch stays whole. Hidden and locked paths, guides and clipping paths are not trimmed and do not count as crossing. Add Points at / Split at Crossings share the crossing search: segments that meet at an anchor now count where they cross again elsewhere, and with Self Crossings a curved segment that loops over itself crosses itself. Command `addon.pathtools.trim`; `craft_pathops::addons::pathtools::{crossings_on, spans, without_spans}`. Hovering shows in red the stretch a click would remove, worked out by the same code the command uses (`vectorcraft_tools::addons::trim::plan`), and a drag that reaches at most 32 paths shows what its release would remove; a preview spends at most a twentieth of the crossing work a click may (2026-11-15; tests `hovering_*`, `in_isolation_mode_*`, `a_path_whose_crossings_*` and `a_small_drag_*` in `addons::trim` in `vectorcraft-tools`, `hovering_with_the_tool_shows_the_stretch_its_click_removes` and `what_the_tool_shows_*` in `vectorcraft-engine`). Not yet: crossings with type, images and symbol instances. Tests: `crossings_on_*`, `segments_*`, `a_segment_that_loops_over_itself_crosses_itself`, `one_work_budget_*`, `spans_divide_*`, `a_subpath_without_*` and `a_slice_*` in `addons::pathtools::tests` in `craft-pathops`, `addons::trim` in `vectorcraft-tools` (click, rectangle, freehand line, Escape), `cmd::addons::pathtools::trim::tests` in `vectorcraft-engine` (a middle and an end stretch, a closed path opening, a rectangle and a line as one undo step, locked and hidden paths, guides and clipping paths, paths nothing crosses, compound path members, the selection, 3,000 other paths, a path too large to search left alone until touched, bad params refused), `edit_toolbar::tests` and `command_sweep`. Commands: `docs/mcp.md` › Path Precision Tools add-on. The tool shows the Knife's cursor, now drawn as a knife with the blade's point on the hotspot (2026-11-16; tests `trim_at_crossings_is_in_the_scissors_flyout` and `a_saved_toolbar_without_trim_at_crossings_keeps_its_layout` in `edit_toolbar::tests`, `trim_at_crossings_is_in_the_scissors_group_once` in `addons::tests`, `headless_backend_methods` in `vectorcraft-mcp`, `the_knife_shows_a_knife_with_its_point_on_the_hotspot` in `cursors::tests` and `drawing_tools_show_their_own_cursor` in `vectorcraft-tools`).

A trim reads the selection through a set and changes it once at the end, instead of going through the selected objects once for each trimmed path and each piece, with the same resulting selection as before. With 2,000 selected lines each split in two, the selection update took 7.7 ms and now takes 0.2 ms (the whole command about 75 ms); with 7,000 lines it took 96 ms and now takes 0.7 ms. The times are wall-clock medians of 7 runs while other builds shared the CPU. Test: `the_selection_after_a_trim_is_the_one_changing_it_one_id_at_a_time_gives` in `cmd::addons::pathtools::trim::tests` in `vectorcraft-engine`.

A plain drag with the Trim at Crossings Tool draws a freehand line, as the Knife does, and on release removes every stretch the line crosses as one undo step; a drag that crosses nothing leaves no undo step. An Alt-drag draws the rectangle that a plain drag drew before (2026-12-08; tests `a_drag_trims_what_its_freehand_line_crosses`, `an_alt_drag_trims_what_its_rectangle_touches_and_escape_drops_it` and `an_alt_drag_that_comes_back_near_the_press_stays_a_rectangle` in `addons::trim` in `vectorcraft-tools`, `the_tool_trims_on_release_as_one_step_and_escape_drops_a_drag` in `cmd::addons::pathtools::trim::tests` in `vectorcraft-engine`).

## Path Precision Tools add-on: Smooth Bridge (2026-11-15)

A VectorCraft addition, so no area score moves. Object › Plug-ins › Path Precision Tools › Smooth Bridge… (`addon.pathtools.bridge`) joins two selected circles into one closed outline, like two drops of liquid pulling apart: the outline goes around each circle on its side away from the other and along two concave arcs, one on each side, each touching both circles from outside, so the outline runs on smoothly from each circle into the bridge and every anchor is smooth. The arcs' radius is a percentage of the smaller circle's radius (1 to 1000%, 100% by default); a larger radius makes a wider, gentler bridge, and circles farther apart make a narrower one. Overlapping and touching circles are joined at every radius; one circle inside the other, or circles too far apart for the radius (the arcs would not reach both circles, or would cross), is refused with a message, which suggests a larger radius only when one up to 1000% would bridge them. The outline replaces the two circles, painted as the upper one, or with Keep Originals goes directly above the upper circle and the circles stay. One undo step; the dialog previews on the canvas. Tests: `bridge::tests` in `craft-pathops` (equal and unequal circles, overlapping and touching ones, unequal ones at large radii, the neck's width, the arcs tangent to both circles at every anchor, far apart and nested circles refused, circles told from other paths), `bridge::tests` in `cmd::addons::pathtools` in `vectorcraft-engine` (the outline in place of the circles or above them, one undo step, the radius, unequal overlapping circles up to the largest radius, refused selections and parameters with and without a larger radius suggested, locked and hidden circles), `smooth_bridge_opens_its_dialog_previews_and_runs_on_ok` in `vectorcraft-ui-egui` and `command_sweep`. Commands: `docs/mcp.md` › Path Precision Tools add-on.

Constant Gap sets the arcs' radius to the smaller circle's radius plus a gap in points (`gap`), so each arc stays that gap from a circle of the smaller circle's size about the arc's center: in a triangular grid of equal circles that gap apart, the channels around an empty place are one width. With three or more circles selected, every two whose outlines are within Reach (`reach`, 10 pt by default) are bridged, the bridges that connect are united into one shape each (holes included, except those smaller than 1% of the smallest circle's area), a pair too far apart for the radius gets no bridge, and a circle bridged to no other stays as it is; at most 2000 circles and 8000 bridges, found through a grid of cells so each circle is compared only with its near neighbors. Reach is unavailable in the dialog with two circles selected, which Reach does not limit; the radius can still be too small to bridge them. Tests: `bridge::tests` in `craft-pathops` (a 3 × 3 grid joined by side neighbors only or with the diagonal ones, a ring of six around an empty place leaving a round hole the gap wider than a circle, each pair's shape the two-circle outline for overlapping, touching and unequal circles, a circle out of reach left alone, a pair too far apart for the arcs left unbridged, the gap form against the percentage form, too many circles or bridges and pairs that can't be bridged refused, the bridge limit counting only the necks left after those too thin for the precision are dropped), `bridge::tests` in `cmd::addons::pathtools` in `vectorcraft-engine` (the grid as one shape in the topmost circle's place with its holes, one undo step, a circle left alone, small circles at the default reach, an id given twice, Keep Originals for several shapes, the gap form, refusals and their messages) and `constant_gap_shows_the_gap_and_bridges_many_circles_within_reach` in `vectorcraft-ui-egui`.

## Document Tools add-on: Save a Timestamped Copy (2026-11-01)

A VectorCraft addition, not a feature of the reference app, so no area score moves. Object › Plug-ins › Document Tools › Save a Timestamped Copy writes a copy of the document named `<name>_YYYY-MM-DD_HH-MM.<ext>` (the date and time in UTC, through chrono; `-2`, `-3`… added when that name is taken) next to the document, or into a folder picked (the folder picker) when it was never saved, in the document's own format or another save format. It writes through File › Save a Copy's save, so the document keeps its path, title and modified state, no undo step is made, and the write stays inside the automation roots in force. It is off on the web, which has no clock. Tests: `cmd::addons::document::tests` in `vectorcraft-engine` (the name and place, numbered names, the document unchanged and its content in the copy, an unsaved document needing a folder, other formats, bad params refused, automation roots), `addons::document::tests` in `vectorcraft-ui-egui` (the submenu, beside the document, the folder picked or cancelled) and `command_sweep`. Commands: `docs/mcp.md` › Document Tools add-on.

## Document Tools add-on: New Symbols from Layers (2026-11-01)

A VectorCraft addition, not a feature of the reference app, so no area score moves. Object › Plug-ins › Document Tools › New Symbols from Layers makes one symbol of each top-level layer's art (the layers given, else those highlighted in the Layers panel when two or more are, else every layer), named after the layer (a number added when a symbol has that name), with New Symbol's own steps: the art normalized to its natural size, registration in the centre, threaded text keeping the text it shows, and sublayers held as groups. Convert Layers to Symbols does the same and puts an instance of each symbol in place of its layer's art, at the same place and size, selecting the instances; locked layers are skipped then. Empty layers are skipped and reported, all in one undo step (none when nothing is made). Tests: `cmd::addons::document::tests` in `vectorcraft-engine` (a symbol per layer, unique names, empty and locked layers reported, replacement in place, the highlighted layers as the default, bad layer ids refused, one undo step), `new_symbols_from_layers_and_convert_layers_to_symbols` in `vectorcraft-ui-egui-tests-canvas` and `command_sweep`. Commands: `docs/mcp.md` › Document Tools add-on.

## Dynamic symbols (2026-11-01)

Symbols area (#4938), from the public symbol documentation ([create and place symbols](https://helpx.adobe.com/illustrator/desktop/manage-objects/traces-mockups-symbols/create-and-place-symbols.html), [edit symbols](https://helpx.adobe.com/illustrator/desktop/manage-objects/traces-mockups-symbols/edit-symbols.html)). Symbol Options has Symbol Type (Dynamic Symbol / Static Symbol; the dialog's default is Dynamic, `symbol.new`'s `type` defaults to static so scripts behave as before). An instance of a dynamic symbol keeps its own opacity and blend for any object of the symbol's art, and its own fill and stroke for an object that draws them, named by a child-index path (`symbol.instance.setAppearance`), and stays an instance: the canvas, SVG, PDF, EPS, legacy `.ai`, EMF/WMF and DXF writers, effects and Expand draw the art with those changes. Redefining the symbol reshapes every instance and keeps each change whose object the new art still has; Break Link bakes the changes into the art; Edit Symbol keeps the instances linked and keeps each change whose object the edited art still has; Reset (`symbol.instance.reset`: the Properties panel's Quick Actions and the Symbols panel menu) and making the symbol static drop them, and Replace Symbol drops them when it gives the instance a different symbol. The type is stored on the symbol and the changes on the instance in the native format, both left out when unset, so documents without them save byte for byte as before. Remaining: on-canvas editing beyond a solid fill and stroke on a path, compound path or type object inside a dynamic instance; reading and writing the type and changes in `.ai` files. Evidence: `crates/engine/src/tests/dynamic_symbols.rs`, `crates/doc/src/symbol_overrides.rs` tests, `crates/engine/src/tests/symboledit.rs`. Score unchanged at 87% (estimated); hours 5–9 → 4–8.

## Document Tools add-on: Export All Open Documents (2026-11-01)

A VectorCraft addition, not a feature of the reference app, so no area score moves. Object › Plug-ins › Document Tools › Export All Open Documents as PDF (or as SVG) asks for a folder and writes a copy of every open document there, each named after its document with `-2`, `-3`… added when a name is taken, so no file is replaced (`addon.document.exportAllOpen {folder, format?}`, #4920). Each copy is written as Save a Copy writes it: the documents keep their paths, titles and modified state, and the active one stays active. A document that can't be written is named in the status bar and the others are still written. Tests: `addons::document::tests::export_all_open_documents_writes_each_to_the_folder_picked` (ui-egui-tests-canvas), `cmd::addons::document::tests::export_all_open_documents_writes_each_and_reports_failures` (engine).

## Document Tools add-on: Batch Trace Folder (2026-11-04)

A VectorCraft addition (it replaces a script some users ran), so no area score moves. Object › Plug-ins › Document Tools › Batch Trace Folder (`addon.document.batchTraceFolder`) asks for a folder of images and a destination folder, traces each image with a preset (optionally expanded) and saves it there under its own name as `.vectorcraft`, `.svg`, `.pdf`, `.ai` or `.eps`, without replacing files, closing each image's document again and reporting the images it couldn't trace (#4921). A folder with more than 1,000 entries is refused rather than traced in part. Optional settings reject null and values of the wrong type before opening images. Tests: `cmd::addons::document::tests::batch_trace_folder_traces_and_saves_each_image`, `batch_trace_folder_refuses_a_folder_it_cannot_list_in_full`, and `batch_trace_folder_rejects_wrong_typed_options` (engine), `addons::document::tests::batch_trace_folder_asks_for_both_folders` (ui-egui-tests-canvas).

## Image Tools add-on: Remove Background (2026-11-11)

A VectorCraft addition, so no area score moves. Object › Plug-ins › Image Tools › Remove Background… (`addon.image.removeBackground`) makes the background of the selected images transparent in their own pixels, in the app with no service or model. The background is the most common edge color (nothing is cleared when the edges hold at least as many clear pixels as pixels of that color), the average of the corners that are not clear, or picked colors. A color picked in the dialog is the one that the image shows, whatever its color profile. In a colorized grayscale image, the color to pick is the gray without the colorize color, and at a tolerance of 0 a picked color matches one stored 8-bit value (`docs/mcp.md` › Remove Background). Contiguous (on by default) clears it only where it reaches in from an edge; off, it is cleared everywhere. Tolerance and Softness (0 to 100, 10 by default, VectorCraft's own values) set how near a color is cleared and the band over which pixels fade out, measured as RGB distance or, with Match set to Each Channel, as the largest difference on one channel. The run is one undo step, and none is recorded when no pixel changes. The image stays an image: a PNG with alpha at its own bit depth, gray or color as it was, with its color profile and resolution, and a linked image is embedded. CMYK images, linked images that show their preview, images that would need more than the decode allowance, results with no pixel left and grayscale images colorized with a process color are refused (the result has an alpha channel, and a process color can't colorize a grayscale image with one: [Convert color modes](https://web.archive.org/web/20251220223850/https://helpx.adobe.com/illustrator/desktop/manage-colors/select-and-adjust-colors/convert-color-modes.html), "Colorize Grayscale or 1-bit images"). The dialog's Preview works as Release Type on a Path's does; its preview steps decode an image once, and the decoded pixels are released when the dialog closes. Tests: `cmd::addons::image::tests` in `vectorcraft-engine` (edge, corner and picked colors, contiguous on and off, a second run, tolerance and softness by distance and by channel, 16-bit and gray images, the color profile and resolution kept, an image read at another size, linked images, refusals and bad params, and decoded pixels reused across preview steps and released at OK and Cancel), `addons::image::tests::remove_background_previews_cancels_and_runs_on_ok` in `vectorcraft-ui-egui` and `command_sweep`. Commands: `docs/mcp.md` › Image Tools add-on. Since 2026-11-12 a selected image also offers Remove Background in the Contextual Task Bar, Properties › Quick Actions and the Control bar, where the reference app offers it (<https://community.adobe.com/announcements-651/ai-powered-image-editing-features-in-illustrator-1624061>); a click runs it at once with the defaults, as one undo step (tests `canvas::tests::the_task_bar_removes_a_selected_images_background` and `addons::image::tests::properties_and_the_control_bar_remove_the_background_at_once`).

## Image Tools add-on: Color Mask (2026-11-12)

A VectorCraft addition, so no area score moves. Object › Plug-ins › Image Tools › Color Mask… (`addon.image.colorMask`) hides colors of the selected images while their pixels stay as they are. It matches colors as Remove Background does (edge, corner or picked colors, Contiguous, Match, Tolerance and Softness, VectorCraft's own values). The mask's settings and the masked pixels are kept with the image object and saved with the document. The canvas (clip groups and white-shape opacity masks included), printing and separations, PDF (PDF/X-1a and PDF/X-3 flatten the hidden pixels), SVG, EPS, PNG, DXF, EMF, WMF, the legacy .ai, the .ai editing data, copy and paste, and placing a document show the masked pixels. A linked image stays linked, and outputs that would refer to its file write the masked pixels instead. A masked grayscale image whose mask hides pixels takes only a spot, black or white colorize color; one whose mask hides no pixels takes a process color too. The dialog opens on the image's mask settings, with the colors as the image shows them. Remove Color Mask takes the mask off, and Apply Color Mask makes it part of the image's pixels. Each is one undo step, and none is recorded when nothing changes. When the image's own pixels are replaced (a link updated or read again on open), the mask is made again for the new pixels. When it can't be and it hid pixels before, a warning says that the pixels it hid show. A recolor, Crop Image and Remove Background keep the hidden pixels hidden, except where `docs/mcp.md` says that the mask is made again (masked pixels that can't be read, a file with an EXIF orientation, an image that was CMYK or too large to mask), and a recolor changes the mask's colors with the image. A recolor is refused when an image is too large for its mask to follow. A click anywhere in the image's frame selects it. Tests: `cmd::addons::image::mask::tests` in `vectorcraft-engine` (hidden colors drawn, pixels kept, edit, report, remove and apply, the outputs listed, save and open, copy and paste, placing a document, a linked image, cropped, recolored and replaced pixels, colorize colors, refusals), `color_mask::tests` and `placed_document::tests` in `vectorcraft-doc`, the separations and CMYK soft-mask tests in `vectorcraft-pdf`, and `addons::image::tests::color_mask_previews_keeps_its_settings_and_comes_off` and `a_picked_color_clears_the_pixels_that_show_it_in_a_tagged_image` in `vectorcraft-ui-egui-tests-canvas`. Commands: `docs/mcp.md` › Image Tools add-on › Color Mask.

## Color Effects add-on: Find Nearest Swatch (2026-11-01)

A VectorCraft addition, not a feature of the reference app, so no area score moves. Object › Plug-ins › Color Effects › Find Nearest Swatch… lists each colour of the selection (fills and strokes, as ticked; solid colours and gradient stops, inside groups and type) with the three swatches of the chosen library closest to it by CIEDE2000 difference, with that difference (`addon.color.nearestSwatch`, #4923). The library is the document's swatches, a built-in library, or a library or colour book the user saved or loaded (no colour book data ships with VectorCraft). Apply gives each colour its nearest swatch as one undo step (`addon.color.applyNearestSwatch`): global and spot swatches link, and a library's swatches the colours take are added to the document first, so a spot colour stays spot. Remaining: typing a colour to look up in the dialog (the command takes `color`), and applying a match other than the nearest. Tests: `cmd::addons::color::nearest::tests` (engine), `addons::color::nearest::tests::find_nearest_swatch_lists_the_matches_and_applies_the_nearest` (ui-egui).
## Create Swatch Legend (2026-11-01)

A VectorCraft addition (it replaces a script some users ran), so no area score moves. Object › Plug-ins › Color Effects › Create Swatch Legend… (`addon.color.swatchLegend`) opens a dialog (columns, chip size, gap, values, selected swatches only, with a preview) and draws a chip per colour swatch (the selected ones, else all) filled with and linked to its swatch, labelled with its name and values (HEX, RGB, CMYK, Lab or Grayscale; by default its own model; spot swatches marked), black on light chips and white on dark ones, in a grid of chosen columns, chip size and spacing, as one selected group in one undo step (#4919). Tests: `cmd::addons::color::legend::tests` (engine), `addons::color::legend::tests::create_swatch_legend_opens_its_dialog_previews_and_runs_on_ok` (ui-egui).

## Create Screen Print Marks (2026-11-29)

A VectorCraft addition, so no area score moves. Object › Plug-ins › Color Effects › Create Screen Print Marks… (`addon.color.screenMarks`) opens a dialog (the eight target positions, size, stroke weight, inset, ink, the spot ink and file lines with their type size, place and alignment, all artboards, with a preview) and draws registration targets (a circle half the target's width with a cross through it) inside the artboard in [Registration] or a spot ink, with an optional line naming the document's spot inks, each in its own ink, and an optional line with the file name and the date and time in UTC. The marks are document art: one group per artboard on a locked "Screen Print Marks" layer made at the bottom of the stack, so they print, separate and export with the rest of the art, where Create Trim Marks draws trim marks only and the PDF export's printer's marks exist only in the exported file. The lines move in past a top or bottom target they would cross. They stay where they are when moving would cross another target or leave the artboard. Marks copied with a duplicated artboard belong to the copy, and another artboard's marks lying on a copied artboard stay with their own artboard. Moving an artboard with its art, by Move Artboard or a new position, takes its own marks, and deleting it makes its marks ordinary art. A paste that makes the deleted marks layer again makes it the marks layer. Running it again replaces that artboard's marks; one undo step, none when the marks come out the same. Remaining: saved presets of the dialog's settings. Tests: `cmd::addons::color::screen_marks::tests` (engine), `addons::color::screen_marks::tests` (ui-egui).

With art enabled, artboard moves and cuts take eligible screen print marks by their recorded owner, including marks outside every artboard. Tests: `overlapping_artboard_copies_keep_one_marks_group_per_owner`, `off_board_marks_follow_artboard_copies_and_cuts_by_owner`, `moving_an_artboard_uses_marks_ownership_instead_of_containment` in `cmd::addons::color::screen_marks::tests`.

## Stroke Weight Up and Down shortcuts (2026-11-06)

Cmd/Ctrl+Alt+. (`stroke.weightUp`) and Cmd/Ctrl+Alt+, (`stroke.weightDown`) raise and lower the weight of each selected stroke from its own weight, with the keys a [public feature request reply](https://illustrator.uservoice.com/forums/333657-illustrator-desktop-feature-requests/suggestions/32307397-increment-decrement-stroke-weight-key-commands) names: a quarter unit of Units › Stroke at a time up to one unit, whole units above it, no lower than a quarter unit and no higher than 1000 pt. Type steps its stroked characters; objects without a stroke are left alone; with nothing selected the weight of the next object drawn steps. Each press is one undo step (#5797). Evidence: `tests::strokeux::stroke_weight_up_and_down_step_each_selected_stroke`, `stroke_weight_up_with_nothing_selected_sets_up_new_art`, `cmd::stroke::tests::weight_steps_follow_units_and_stop_at_their_bounds`. Scores unchanged.

## Keyboard shortcuts for Effect menu items (2026-11-01)

Edit › Keyboard Shortcuts lists every item of the Effect menu under its menu path (Effect › Distort & Transform › Transform…) and gives each one a shortcut of its own (stored as `effect:<id>`; they all run `effect.dialog {effect}`, or `effect.apply` for an effect without options, so a shortcut on the command alone couldn't tell them apart). The menu shows the shortcut, and pressing it opens that effect's dialog for the selection (#3296). Test: `shortcuts::tests::an_effect_menu_item_takes_a_shortcut_of_its_own`.

A live-effect plug-in installed while the app runs gets its Effect › Plug-ins row in Edit › Keyboard Shortcuts, in `shortcuts.list` and in a Keyboard Shortcuts dialog that is already open, and its key runs it. A removed plug-in's row goes away and its key runs nothing; the shortcut stays saved and applies again when a plug-in with the same id is installed, opening the effect's dialog if the new one has options and applying the effect if it has none. Tests: `shortcuts::tests::a_live_effect_plugin_installed_later_takes_a_shortcut_of_its_own`, `shortcut_editor::tests::an_open_dialog_follows_live_effect_plugins`.

Each installed filter plug-in's Object › Plug-ins item has a row of its own (stored as `plugin:<id>`, since every filter runs `plugin.dialog {id}`), with no default shortcut, also when two filters share a name. The menu shows its shortcut, and pressing it does what a click on the item does: it opens the filter's dialog, or runs a filter without parameters at once as one undo step (a heavy filter, and a light one that lists `progress` and no `commandAllowlist`, starts in the background). A removed filter's row goes away and its key runs nothing; the shortcut stays saved and applies again when a plug-in with the same id is installed. With no document open the key does nothing, as the dimmed item does. The command palette has one result per filter, and Import Shortcut Set offers each filter as a target without matching a row to it by name. Plug-in names stay as the plug-in gives them; the menu path is translated. Tests: `shortcuts::tests::each_filter_plugin_takes_a_shortcut_of_its_own`, `shortcuts::tests::a_filter_plugin_keeps_its_shortcut_when_replaced_or_reloaded`, `shortcuts::tests::a_heavy_filter_plugin_runs_from_its_shortcut_as_from_its_menu_item`, `shortcuts::tests::a_filter_plugin_row_translates_its_path_and_not_its_name`, `palette::tests::each_filter_plugin_is_a_result_of_its_own`, `dialogs::tests_shortcut_import::an_imported_shortcut_reaches_a_filter_plugin_picked_as_its_target`.

## Live Corners: arrow keys change the corner kind while dragging (2026-11-01)

While a corner widget is pressed or dragged with the Selection or Direct Selection tool, the Up and Down arrows step the kind of the corners being edited (Round, Inverted Round, Chamfer, in turn, from the pressed corner's), shown live with the radius and kept, with it, as one undo step when the drag ends; a press with an arrow and no drag changes just the kind (#2898). Alt-clicking a widget still cycles it as before. Test: `tests::livecorners::arrows_while_dragging_a_corner_widget_change_the_corner_kind`.

## Blends: enter isolation by double-click (2026-11-12)

With Double Click To Isolate enabled, a Selection-tool double-click on a live blend enters isolation to edit its existing keys (#6618; [isolate objects](https://helpx.adobe.com/illustrator/desktop/manage-objects/select-objects/isolate-objects.html)). A click selects a key independently, Select All takes the keys, and surrounding art cannot be selected. On the default straight spine, moving a key updates the drawn key and intermediate steps and supports Undo/Redo. After Replace Spine, entry and selection are covered, while source-object movement was fixed separately in #6809 and is outside this change. Entry and selection preserve spacing, orientation and a curved spine; double-clicking empty canvas or Exit Isolation Mode leaves the blend selected. Regression coverage: `select::tests::double_click_isolates_a_live_blend_when_enabled` and `crates/engine/tests/it/blend_isolation.rs`. Scores and estimates unchanged.

## Repeat: edit the source art in isolation mode (2026-11-01)

A double-click on a Repeat (Radial, Grid or Mirror) with the Selection tool enters isolation mode on it ([isolate objects](https://helpx.adobe.com/illustrator/desktop/manage-objects/select-objects/isolate-objects.html): a double-click with the Selection tool isolates an object; [repeat patterns overview](https://helpx.adobe.com/illustrator/desktop/paint-and-fill/create-and-edit-patterns/repeat-patterns-overview.html): every instance follows edits to the original object); there the source art is selected and edited as usual (a double-click on type in it switches to the Type tool on that text) and every copy follows, with the repeat's settings kept (#5054). Test: `tests::repeat_edit::a_double_click_on_a_repeat_isolates_it_to_edit_its_text`.

## Spell check engine (2026-11-08)

Edit › Spelling has the commands its Check Spelling dialog uses, as the public documentation describes checking the document's text, suggesting replacements and changing a word ([Check and correct spelling](https://helpx.adobe.com/illustrator/desktop/design-with-text/edit-format-text/check-and-correct-spelling.html)). `text.spelling.check` lists the words the dictionaries don't know in every visible, unlocked type object, or in the ones given by `ids`, in paint order, each run checked in its Character panel Language (English when it has none; nothing in a language without a dictionary). Each word comes with its object and byte range, which `text.editRange` changes as one undo step. `text.spelling.suggest` gives one word's suggestions. Both come from craft-proof in [storytold/craft-libs](https://github.com/storytold/craft-libs), which checks each paragraph on its own. English words come from the first dictionary craft-proof finds: a Hunspell dictionary in the user's dictionaries folder, the SCOWL dictionary for that English built in from craft-i18n, a system Hunspell dictionary, and last the public-domain Moby word list built into craft-proof (#4936; `tests/spelling.rs`). The Check Spelling dialog, Auto Spell Check and Edit Custom Dictionary followed (below; #6341, #6425, #7744).

The custom dictionary and Ignore All followed (2026-11-09), as the same page describes them: Add puts a word in the custom dictionary, which Edit Custom Dictionary adds to, deletes from and changes, and Ignore All skips a word in the current document (#4936). `text.spelling.addWord`, `removeWord` and `changeWord` keep the dictionary in craft-proof, which every language's check reads, and the desktop app saves it to `Custom Dictionary.txt` beside its preferences (none in runs without preferences); `text.spelling.dictionary` lists it. `text.spelling.ignoreAll` keeps a word for the active document while it is open, not saved and not undoable (`tests/spelling.rs`). The dialogs followed (below).

Auto Spell Check followed (2026-11-09): the same page has Edit › Spelling › Auto Spell Check underline potential spelling errors with a red line as you type, and says it isn't available for text with effects applied (#4936). `edit.autoSpellCheck` turns it on and off (off at first, saved with the view settings); the canvas draws a red wavy line under each word `text.spelling.check` would list in the visible type, leaves out type with an effect shown on it or on its fills and strokes, and checks a type object again when it is edited, when the custom dictionary changes and when Ignore All adds a word (`ui-egui/src/canvas/tests.rs`, `auto_spell_check_*`; `tests/spelling.rs`). The dialogs followed (below).

The right-click followed (2026-11-10), as the same page's "Correct spelling errors during Auto Spell Check" describes it: right-click a word with a red underline, then choose a suggested word, Ignore All to skip it in the current document, or Add to Dictionary (#4936). The canvas context menu lists the words `text.spelling.suggest` gives for it in its run's language, each replacing the word with `text.editRange` as one undo step, or No Suggestions; then Ignore All (`text.spelling.ignoreAll`) and Add to Dictionary (`text.spelling.addWord`). It lists nothing for a word that is right, with Auto Spell Check off, or once the word under the right-click has changed (`ui-egui/src/tests/contextmenu.rs`). The dialogs followed (below).

The page's other way to turn Auto Spell Check on followed (2026-11-10): right-click the text and choose Spelling › Auto Spell Check (#4936). A right-click on type (which selects it) has a Spelling submenu with Auto Spell Check, which runs `edit.autoSpellCheck` as Edit › Spelling does. The context menu draws no check marks, its toggles saying what they do (Show Rulers, Hide Guides), but a submenu that holds only toggles shows them, and so does Spelling, so Auto Spell Check is checked while it is on; other art has no Spelling submenu (`right_click_on_type_turns_auto_spell_check_on_and_off`). Check Spelling… followed in the same submenu (2026-11-15), after Auto Spell Check as in Edit › Spelling, as the page also describes opening the Check Spelling dialog from Spelling in the menu of right-clicked text. It runs `ui.checkSpelling` on the selection, which the right-click made the type under the pointer, and a right-click on an underlined word has it too (`right_click_on_type_opens_check_spelling`, `right_click_on_an_underlined_word_also_offers_check_spelling`).

Edit Custom Dictionary followed (2026-11-10), as the same page's "Edit the custom dictionary" describes it: Edit › Edit Custom Dictionary…, then enter a word in the Entry field and Add it, select a word and Delete it, or select a word, edit it in the Entry field and Change it, then Done (#4936). The dialog lists the custom dictionary's words (`text.spelling.dictionary`); picking one puts it in the Entry field. Add and Change take one word that isn't listed yet, kept in lower case as the dictionary keeps it, and Delete and Change need a word picked. Nothing changes until Done, which deletes and adds the words that differ (`text.spelling.removeWord`, `text.spelling.addWord`); Cancel leaves the dictionary as it was (`ui-egui/src/dialogs/custom_dictionary.rs`).

Check Spelling followed (2026-11-15): Edit › Spelling › Check Spelling… (`Cmd+I`, `ui.checkSpelling`) opens a modal dialog displaying the unrecognized word in its sentence context ("Not in Dictionary"), a list of suggestions with selection or double-click to replace into the "Change to" field, and action buttons: "Ignore" (skips current word), "Ignore All" (skips word in active document, `text.spelling.ignoreAll`), "Change" (replaces word in 1-step undo, `text.editRange`), "Change All" (replaces all occurrences in a single undo step via `command.batch`), "Add to Dictionary" (`text.spelling.addWord`), and "Done" / "Cancel". Supports keyboard navigation (Tab between controls, Enter to Change or Done, Escape to close) (#4936; `crates/ui-egui/src/dialogs/check_spelling.rs`). Spell check is complete.

## Retype, phase 1 (2026-11-18)

The public pages describe Retype finding the fonts that match selected outlined text (or text in an image), from the fonts on the device among others, and applying them to live text ([identify fonts](https://helpx.adobe.com/illustrator/desktop/design-with-text/fonts-and-scripts/identify-fonts-using-retype.html), [apply to live text](https://helpx.adobe.com/illustrator/desktop/design-with-text/fonts-and-scripts/apply-retype-suggested-fonts-to-live-text.html)). Phase 1 (#4934) is local and exact: Type › Retype (`type.retype`) compares each selected glyph shape with the glyphs of the loaded fonts, the document's fonts and any families named in `fonts`, the same up to uniform scale, rotation and translation, and sets the matched characters as point text in that font and size at the same baseline, one object per line, in one undo step. Shapes that match no font stay and are reported. The search is bounded, not exhaustive: at most 96 faces (named families first, then the document's fonts, then the other loaded faces), the first 65,536 encoded characters of each, and glyphs of plain-shape characters (box drawing, blocks, geometric shapes, private use) are left out; a glyph outside those limits is reported as matching no font. Exact matching also reads a curve an exporter split in two as a different shape; near matching with a tolerance (below) reads it as the glyph. Tested by round trips through Create Outlines (plain, bold and turned, serif, word spaces), a drawn shape and a mixed selection (`crates/engine/src/cmd/retype_tests.rs`). Text in images is read too (see Retype on images). Installed fonts not yet loaded are compared for outlines and image letters too; loaded faces past the first 96 are compared for outlines and image letters (#8823; see Retype installed fonts).

## Retype near matches (2026-11-18)

The public page orders Retype's matching fonts by how close each is to the text's appearance ([identify fonts](https://helpx.adobe.com/illustrator/desktop/design-with-text/fonts-and-scripts/identify-fonts-using-retype.html)), so outlines can differ from a font's glyphs. `type.retype` takes a `tolerance` (0 to 0.05). When it is omitted, outlines match exactly only, letters traced from an image match within 0.03, and outlined letters united into one contour are read within 0.02. An explicit 0 allows exact matches only for all of them, so united letters are not read. Above 0, a shape of up to 8 contours that is no glyph exactly is read at equal steps of length from any start and in either direction, its contours paired with the glyph's by length, and it becomes the glyph it is closest to when the leftover distance, relative to the shape's size, is at most the tolerance and the glyph's outline and the shape's each lie within three times the tolerance (relative to the shape's size, and at least 0.5%) of the other. A near-matched glyph may differ from its line by the tolerance in size, turn and place; an exact glyph keeps the exact limits unless the line's first glyph, whose size and turn the line takes, is a near match. Each line in the result has a `score` from 1 (exact) to 0. A compound path holding several glyphs (a word made into one compound path) is split into groups of contours and matched in runs of up to three groups, and becomes type only when every glyph does; exact matching of those groups also reads contours that run in the opposite direction, as Make Compound Path leaves them. Exact matches of the whole shape come first, then exact matches of its groups, then near matches. The tolerance, the score and the splitting are VectorCraft's own. Tested with outlines flattened into lines, restarted, reversed and simplified, a curve split in two, contours in another order, turned lines of round glyphs, a word made into one compound path, and a compound with a part that is no glyph (`crates/engine/src/cmd/retype_tests.rs`, `crates/text/src/retype.rs`). The Retype panel's list (below) takes exact matches of whole outlined shapes and tolerance-based matches of traced image letters. Outlined letters united into one contour, turned ones too, are cut apart and read in the loaded fonts (`crates/engine/src/cmd/retype_united.rs`); letters that overlap deeply remain; text in images is read too (see Retype on images), and installed fonts not yet loaded are compared too (#8823, see Retype installed fonts).

## Retype on images (2026-11-19)

The public page has Retype find the matching fonts of text in a selected image as well as of outlined text ([identify fonts](https://helpx.adobe.com/illustrator/desktop/design-with-text/fonts-and-scripts/identify-fonts-using-retype.html)). Setting an image's text as new type is VectorCraft's own. With a placed image selected, `type.retype` traces it in black and white with Image Trace's own steps (`threshold`, default 128), groups the ink parts into letters (the dot of an i or a j, an accent, the parts of a colon, a semicolon, an equals sign, a double quotation mark, an exclamation or a question mark), drops specks of ink far from any letter, and matches each letter whole against the glyphs of the loaded fonts, the document's fonts and the families named in `fonts`, with a tolerance (default 0.03). Named families load on demand; letters no loaded font matches are looked for in the installed fonts not loaded yet (see Retype installed fonts). The image stays, and the matched letters become point type just above it, one object per matched run of a row (an unmatched letter splits the row), in the matched font and size, filled with the mean color of the ink, in one undo step. No model is used: a letter matches only a glyph of a font the app has. It reads dark lettering on a light background, or light lettering on a dark or a transparent one, whose letters stand apart or just touch; letters that overlap deeply trace as one shape and stay in the image, and an image that holds both dark and light text has both read ([retype-both-inks.md](progress/retype-both-inks.md)). Tests: `crates/engine/src/cmd/retype_tests.rs` (text drawn into an image and read back in its font, size and place; dots joining their stems; two-part punctuation; an apostrophe in its row; specks; touching letters; light lettering on a dark and on a transparent background, and dark lettering on a light label in a dark image; hidden, locked, distorted, masked and grouped images; the threshold and tolerance). Find Matching Fonts ranks traced lettering in readable selected placed images using the default threshold and image tolerance.

## Retype panel (2026-11-18)

The identify-fonts page has the Retype panel list ten matching fonts ordered by closeness, with five more on request, previews in one of three text sizes and the user's own sample text ([identify fonts](https://helpx.adobe.com/illustrator/desktop/design-with-text/fonts-and-scripts/identify-fonts-using-retype.html)). Window › Type › Retype shows the Retype panel. Find Matching Fonts (`retype.find`, using `type.retypeScan`) scans selected outlines or readable lettering in placed images. It opens scan mode and first shows the font matches for the group with the largest border. Picking another group updates the list. It compares up to 96 loaded fonts, starting with the document's fonts, and can search installed fonts that are not loaded. Find more font matches adds five. The 96-font limit is VectorCraft's own. The order is VectorCraft's own: by how many shapes each font matches, then by how closely. The sample sizes (Small, Medium, Large) and the 100-character sample text limit are VectorCraft's own too. Each row shows a sample in the font, in the size the panel menu sets and with the text typed in the panel, and a click on a row sets the font on the selected live type. Tested in `crates/engine/src/cmd/retype_fonts_tests.rs` and `crates/ui-egui/src/panels/retype/tests.rs`. The Type menu, the context menu for eligible selections and the Properties panel's Quick Actions open the panel. It can filter by favorites (#13462). The remaining recognition gaps are listed in [Type advanced](#parity-area-type-advanced-cjk-spelling-touch-type-retype).

## Retype tracking (2026-11-19)

#4934 asks Retype to match the tracking of outlined text. `type.retype` now sets a line whose glyphs most gaps space evenly apart with that spacing as tracking, keeps gaps one space wide as word spaces when untracked type draws them, and sets negative tracking only on opaque, Normal lines with a solid fill or none and no stroke. These rules are VectorCraft's own. Each line is laid out and compared with the outlines before it is kept; a line its tracked type would move a glyph of is checked again untracked, and the glyphs after a split take the tracking their own gaps give. Tested by round trips through Create Outlines (a tracked line with a word space; uneven, tight and fractional tracking; kerned pairs in tight tracking; spaced letters that need no tracking; translucent overlapping glyphs) and by the measure's layout budget, in `crates/engine/src/cmd/retype_tests.rs`.

## Retype several lines (2026-11-19)

#4934 asks for area text when outlined text has several lines, with its line spacing. `type.retype` now turns lines that follow each other, stack at one leading and line up at their starts, ends or centers into one area type object with that leading and left, right or center alignment. These rules are VectorCraft's own. Each object is laid out and compared with the outlines before it is kept; when area type would move a glyph, the lines become multi-line point type, and when that also would, the block ends at the line of that glyph and the lines after it join again. Tested by round trips through Create Outlines (three lines with Auto leading; set leading with left, center and right alignment; long blocks at leadings finer than a thousandth of a point; a line tracked apart from the others; tracked lines with word spaces; lines far apart or askew; a shape painted between two lines; translucent, blended, gradient and stroked lines; lines under a Text Wrap object) in `crates/engine/src/cmd/retype_tests.rs`.

## Retype installed fonts (2026-11-20)

The identify-fonts page names the fonts on the device as one of the sources Retype suggests fonts from ([identify fonts](https://helpx.adobe.com/illustrator/desktop/design-with-text/fonts-and-scripts/identify-fonts-using-retype.html)). `type.retype` now compares the shapes no loaded font matches with the installed fonts that are not loaded yet, and `type.retypeFonts` (the Retype panel's list) ranks those fonts with the loaded ones. Each file is read for the search and released, smallest first; only a font whose glyphs match a shape is loaded. `type.retype` matches the installed fonts as it matches the loaded ones: with its `tolerance`, near matches count, and a compound path of several glyphs is split for them too. The letters traced from a selected image are looked for as well, at the image tolerance: the search samples up to 8 letters to choose fonts to load, reads every file within the limits, and loads up to 32 of the fonts that match the most letters most closely. The search fits these fonts to the remaining traced letters within the matching limits. The search leaves out files over 256 MiB and the files and faces past 2 GiB read or 500,000 glyphs drawn, a cancel stops it between files, a plain shape (one contour of up to four straight edges) does not start it, and `installed: false` turns it off. In the app, Type › Retype and Find Matching Fonts run the search on a thread of their own, with a progress window and Cancel (`retype.cancelSearch`), and change nothing when the document or its selection changed meanwhile. These limits and rules are VectorCraft's own. Tested with installed copies of a bundled font in a folder of their own (found and loaded, no match, plain shapes, stopping once every shape matches, a near match and a split compound path, the three limits, a cancel before and between files, the panel's ranking, a search made away from its command) in `crates/engine/src/cmd/retype_installed_tests.rs`, `crates/engine/src/cmd/retype_fonts_tests.rs`, `crates/text/src/fontdb/installed.rs` and `crates/text/src/retype.rs`, and in the app (the background search, Cancel, a changed selection, the panel's list) in `crates/ui-egui/src/tests/retype_runs.rs`.

## Control bar: Paragraph section while type is selected (2026-11-06)

With type selected, the Control bar shows a Paragraph: link and the Align left, Align center and Align right buttons after its Character controls, as the public documentation has the Control panel format paragraphs while the Type tool is in use, with a way to the Paragraph panel ([Paragraph panel overview](https://helpx.adobe.com/illustrator/using/formatting-paragraphs.html)), and its alignment buttons align text as the Paragraph panel's do ([Align text](https://helpx.adobe.com/illustrator/using/align-text.html)). A button aligns the selected type (`text.setStyle {justify}`, one undo step) and the shared alignment shows selected; the link opens the Paragraph panel in a popover under it, as Character: opens the Character panel. Keeping to the three alignments that don't justify is our choice, for the bar's room; the popover has all seven. Short of room the bar leaves out the inline X/Y/W/H fields, then the Distribute and Align buttons, area type's vertical alignment, then these buttons and last the link, keeping room for the Transform link; on a 1536 pt bar with one point type object, the buttons show (pinned by a headless test, #5372).

## Area type: vertical alignment in the Properties and Control panels (2026-11-04)

With area type selected, the Properties panel's Paragraph section and the Control panel show Align Text to Top, Center Text Vertically, Align Text to Bottom and Justify Text Vertically buttons, whose icons show lines of text in a frame, as the public documentation places them ([Align text](https://helpx.adobe.com/illustrator/desktop/design-with-text/edit-format-text/align-text.html)). They set the type's vertical alignment in its frame (`text.areaOptions {verticalAlign}`, as Area Type Options does) on every selected frame in one undo step, each frame keeping its other options; the shared alignment shows selected, none when the frames differ (#3759). As that page limits vertical alignment to area type without rows, columns or threads, the buttons are turned off while a selected frame has rows or columns or is threaded; Area Type Options and `text.areaOptions` still align each row/column cell (a VectorCraft extension, unchanged here). Tests: `panels::properties::tests::vertical_alignment_buttons_align_the_selected_area_type`.

## Copy and paste ruler guides (2026-11-01)

Edit › Copy and Cut put the selected ruler guides on the clipboard, with the selected objects or on their own, so they paste into another artboard or document (#3226). Pasted guides go on the layer new art goes to and are selected; with objects they move as the objects do, and alone they keep their places, while Paste in Place, in Front and in Back put them on the active artboard as they lay on theirs and Paste on All Artboards on every artboard. Guides have no format other apps read, so a Copy of guides alone empties the system clipboard, and the next Paste takes the guides rather than what another app copied before. Tests: `tests::guide_clipboard`, `tests::sysclip_guides` (ui-egui).

- **Live Paint Bucket drag (#6373):** starting on a face, a drag fills every visible face it
  crosses in that group, including faces between pointer events. The existing region-crossing
  calculation is reused; the gesture is one Undo step and Escape cancels it. Selected paths are
  made live by the first press as before. Regression evidence:
  `live_paint_bucket_drag_fills_multiple_faces` and
  `live_paint_bucket_drag_crosses_thin_grid_cells_and_can_cancel` cover sparse pointer events,
  a 0.25 pt grid cell, making selected paths live, deferred drawing, cancellation and Undo;
  `live_paint_bucket_drag_rejects_invalid_points_atomically` covers invalid command input.
  Behaviour source: [Paint with the Live Paint Bucket tool](https://helpx.adobe.com/illustrator/desktop/paint-and-fill/learn-painting-basics/paint-with-the-live-paint-bucket-tool.html).
  Scores and estimates unchanged.
- **Live Paint Bucket stroke drag:** starting on an edge (Shift with Paint Fills alone, or a
  plain press with Paint Strokes on), a drag paints with the current stroke that edge and every
  visible edge of the same group it crosses or touches, including edges between pointer events;
  edges of other groups and hidden edges keep their strokes. The gesture is one Undo step, Escape
  cancels it, and a drag over edges that already have the stroke records no undo step. A drag
  that starts on a face still fills only faces. `livePaint.strokeEdge` takes the drag's `points`
  and `continuation` as `livePaint.fill` does. Regression evidence:
  `live_paint_bucket_drag_strokes_crossed_edges_as_one_undo`,
  `live_paint_bucket_stroke_drag_no_op_keeps_history`,
  `live_paint_stroke_drag_rejects_invalid_points_atomically` and the tool's
  `bucket_edge_drag_previews_points_and_commits_once`,
  `visible_edges_along_finds_crossed_and_near_edges` and
  `bucket_edge_double_click_joins_through_an_edge_the_first_drag_stroked`. The help page describes dragging across
  edges to stroke several at once: [Paint with the Live Paint Bucket tool](https://helpx.adobe.com/illustrator/desktop/paint-and-fill/learn-painting-basics/paint-with-the-live-paint-bucket-tool.html);
  how a drag finds the edges it crosses is VectorCraft's own rule. Scores and estimates unchanged.
- **Live Paint Bucket cursors:** over a face a click fills (of a Live Paint group, or a region of
  the selected paths) the cursor is a filled paint bucket, over an edge it paints it is a brush,
  and where a click paints nothing it is an empty bucket. It follows Paint Fills, Paint Strokes
  and Shift, and shows with Highlight off too; Alt still shows the Eyedropper, and Use Precise
  Cursors shows the crosshair. The drawings are VectorCraft's own. With a Live Paint group and
  ordinary paths selected, a region of the paths outside the group is highlighted and shows the
  filled bucket, as a click there fills it. Tests:
  `bucket_cursor_shows_what_a_click_paints`, `bucket_cursor_fills_a_region_of_the_selected_paths`,
  `bucket_fills_a_region_of_a_selection_that_mixes_a_group_and_paths`,
  `the_live_paint_bucket_shows_a_bucket_or_a_brush`. Behavior source:
  [the help page](https://helpx.adobe.com/illustrator/desktop/paint-and-fill/learn-painting-basics/paint-with-the-live-paint-bucket-tool.html).
  Cursor Swatch Preview shows the active paint above the pointer between the swatches before and after it (#7265). Scores and estimates unchanged.
- **Live Paint Selection cursors:** the pointer changes over a face, over an edge and outside the
  Live Paint groups ([the help page](https://helpx.adobe.com/illustrator/desktop/paint-and-fill/learn-painting-basics/modify-live-paint-groups.html)).
  The cursor is the arrow with a filled square where a click selects a face, with a short line
  where it selects an edge, and with an x where it selects nothing. It follows Select Fills
  and Select Strokes as a click does, turns into the Eyedropper while Alt is held with no drag in progress, shows nothing to select over a locked or hidden group or
  outside the isolated art, keeps its look from the press to the release, and turns into the
  crosshair with Use Precise Cursors. The drawings and these rules are VectorCraft's own. Tests:
  `live_paint_selection_cursor_shows_what_a_click_selects`,
  `live_paint_selection_shows_the_arrow_with_a_face_edge_or_x_badge`. With both options on, a click
  within reach of an edge selects the edge, and Alt-click samples instead of selecting. Scores and estimates unchanged.

## Revision history

[Revision history](target-app-parity-history.md)

## EPS Save evidence (2026-10-26)
Ordinary Save and Save As keep EPS as EPS, with the chosen page frame, transparent margins and the complete editable VectorCraft document. Existing import-loss confirmation and transparency warnings remain; the Save TIFF preview is capped at 1024 pixels, while Export retains 2048. See [file-format-parity.md](file-format-parity.md#eps-save-and-source-protection) for limits and regression evidence. This narrows G9 save-back workflow coverage; native Illustrator editing-data fidelity, parity scores and hour estimates are unchanged. Since 2026-11-12 the EPS Options of Save As show Use Artboards, unchecked by default: unchecked, the bounding box fits the visible art; checked, Save keeps the chosen page frame and margins described here.

> **Historical Swatches proof (2026-11-15):** Item context menus were implemented and covered by headless tests; all 13 CI gates passed on the integration tested then, including the updated panel-view harness. This is not validation of the current merge; parity scores and estimates are unchanged.
