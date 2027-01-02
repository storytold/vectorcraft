//! The editing copy of the art that a PDF-compatible `.ai` file carries in its pages'
//! `PieceInfo` ([`vectorcraft_pdf::PrivateData`]): the document's layers, sublayers, groups, paths,
//! colors, swatches and artboards in the form [`crate::import`]'s `.ai` reader reads, so that apps
//! that open `.ai` files from that copy get them as editable objects.
//!
//! The form is the one the published specification documents (Adobe Illustrator File Format
//! Specification, version 7.0, see [`crate::legacy_ai`]) for paths (§5.3), colors (§5.4),
//! groups and compound paths (§5.3.5), guides (§6) and layers (§9), with the newer forms the reader
//! reads from files users sent:
//!
//! - Header comments: `%%Creator` (naming the format's app, see [`CREATOR_TEXT`]), `%%For` (the
//!   document's author), `%%Canvassize`, `%%BoundingBox`,
//!   `%%HiResBoundingBox`, `%AI5_FileFormat 14.0`, `%AI7_ImageSettings`, the first artboard as
//!   `%AI3_Cropmarks` and `%AI3_TileBox`, the canvas's center as `%AI3_TemplateBox`,
//!   `%AI5_ArtSize 14400 14400`, `%AI5_RulerUnits`, `%AI24_LargeCanvasScale` (1, or 10 when the
//!   artboards together don't fit on the canvas: the art, boxes and artboards are then written at
//!   1/10 of their size), `%AI9_ColorModel` (1 RGB, 2 CMYK),
//!   `%AI5_ArtFlags`, `%AI5_TargetResolution`, `%AI5_NumLayers`, `%AI5_OpenViewLayers` (a digit for
//!   each layer, 7 shown and 6 hidden, when a line of 255 characters holds them),
//!   `%AI7_GridSettings` (§2.1.1), and the version comment `%%AI8_CreatorVersion`
//!   ([`CREATOR_VERSION`]); with patterns, `%%VectorCraftPatternRasterSpace: CanvasOrigin`
//!   ([`PATTERN_RASTER_CANVAS`]); in an EPS, `%%VectorCraftTemplateLayers: Flagged`
//!   ([`TEMPLATE_LAYERS_FLAGGED`]); with a text document, `%%VectorCraftLastLines: Direction`
//!   ([`LAST_LINES_BY_DIRECTION`]); with a Scribble, `%%VectorCraftScribbleAngles: Counterclockwise`
//!   ([`SCRIBBLE_ANGLES`]); with a linked image's preview, `%%VectorCraftPlacedPreviews: StraightAlpha`
//!   ([`STRAIGHT_PREVIEWS`]).
//! - Setup: the gradients the art uses as `n Bn` and a definition of each (§3.5: `%AI5_BeginGradient:
//!   (name)`, `(name) type stops Bd`, `[`, each stop on a `%_` line as `color style opacity 6 midpoint
//!   rampPoint Bs`, `BD`, `%AI5_EndGradient`), those only the swatches use in a non-printing block
//!   (§14: `%AI5_Begin_NonPrinting`, `Np`, `%AI5_End_NonPrinting--`); the patterns the same way
//!   (§3.4: `%AI3_BeginPattern: (name)`, `(name) llx lly urx ury`, the tile's art on `%_` lines, `E`,
//!   `%AI3_EndPattern`); the swatches (`%AI5_BeginPalette`, `0 0 Pb`, the Registration swatch, each
//!   swatch's color operator, gradient instance or pattern operator (its matrix is where the swatch
//!   itself places the pattern, in the tile's space) and `(name) Pc`, a color group as
//!   `0 (name) count Pg` before its swatches, `PB`), then in the `/Document` dictionary's `/Recorded`
//!   part, on `%_` lines, Document Raster Effects Settings (`AI Auto Rasterize`), the artboards as the
//!   `ArtboardArray` and the canvas size as `AIDocumentCanvasSize`.
//! - Variables (`writer::variables`): after the canvas size, the variable library as XML nodes
//!   (`/XMLNode`: `xmlnode-nodename`, `xmlnode-nodevalue`, `xmlnode-nodetype`, `xmlnode-children`,
//!   `xmlnode-attributes`) of an XML document `#document`: a `metadata` element holding
//!   `variableSets`, one `variableSet` (`locked`: `none`, or `variableAndTypes` when the variables
//!   are locked), its `variables` (a `variable` element with `varName` and `trait`: `textcontent`,
//!   `visibility`, `fileref` or `graphdata`, none for a variable of unknown kind; a variable bound to
//!   objects or layers declared once for each, its `docRef` the XML id of the object or layer,
//!   `/XMLUIDREF`) and its
//!   `v:sampleDataSets` (`i:activeDataSet`, the data set shown) of `v:sampleDataSet` elements
//!   (`dataSetName`), each holding an element named after each variable it gives a value: a `p`
//!   element for each line of a text value, a `/Bool` text whether the objects show, a linked file's
//!   `file://` URL or path, or a graph's `data` element (`numDataColumns`) as a saved variable library
//!   has it: a `propertyRow` of a corner cell and the series names, and `values` of `row`s, each a
//!   `value` with the `key` `name` for the category and a `value` for each number, with text for its
//!   content and the `type` `string` for a label that isn't a number. An object bound to a variable
//!   without a name gets an XML id and an empty `AIArtName`. An object with Crop Marks is written in a group with its marks: the group is bound
//!   to its visibility variables, and the type, image or graph in it to its other ones. Bindings to
//!   type written as outlines, to graphs written as their art and to linked images written as other
//!   objects, and graph values without rows or series, values that don't fit their variable, linked files
//!   that aren't absolute paths, paths from the root that the reader reads as other paths (`/`
//!   alone, `/C:…`), drive and network paths with white space at either end, values of variables
//!   whose names have a colon, and a data set shown that isn't written, are left out, as is what
//!   the reader leaves out
//!   (variables and data sets whose names are empty, repeated, longer than 255 characters or start
//!   or end with white space, variables past 256, data sets past 1,000, bindings past 100,000 or to XML ids longer than
//!   255 characters, names and values past 8,388,608 bytes in all, and graph values of more than
//!   10,000 rows, 256 series or 262,144 bytes, or past 8,388,608 bytes of their own), values past
//!   200,000 text lines and values in all, and graph values past 300,000 XML nodes in all.
//! - Layers: `%AI5_BeginLayer`, `visible preview unlocked printing dimmed 0 1 colorIndex r g b
//!   template dimPercent clipping Lb` (14 operands; a color that isn't one of the preset layer colors
//!   has the index -1; `template` is 1 for a template layer, which is written as not printing and
//!   dimmed, or in an EPS with its own Print and Dim Images settings; `clipping` is 1 for a clipping
//!   layer), `(name) Ln`, the layer's name as an XML id in an `/ArtDictionary`, its art and
//!   sublayers, `LB`, `%AI5_EndLayer--`.
//! - Colors: `g` gray, `k` CMYK, `c m y k r g b Xa` RGB (Lab is written as RGB); a spot color
//!   `c m y k (name) tint x` (CMYK) or `c m y k r g b|L a b (name) tint 1|2 Xx` (RGB or Lab); a
//!   global process color `… (name) tint model Xk`; Registration `1 1 1 1 ([Registration]) tint
//!   Xs`; a pattern `(name) 0 0 1 1 0 0 0 0 0 [matrix] p` (`P`), the matrix taking the pattern's
//!   space (its tile's lower left corner the origin) to art space. Upper case paints the stroke.
//! - Gradients (§3.5.3): around the painting operator of a path (of a compound path's last path),
//!   `Bb` (`1 Bb` for the stroke), a radial gradient's focal point `x y angle fraction Bh`, then
//!   `flag (name) x y angle length a b c d tx ty 1 Bg`, which places the gradient on the path: a
//!   linear one with the identity matrix, `x` the start and `length` the length as fractions of the
//!   path's extent along `angle`; a radial one with the matrix taking the unit circle onto its
//!   extent ellipse, `x` and `y` its center as fractions of the path's bounds there and `length` its
//!   radius as a multiple of the one the bounds give (`writer::paints::placement`). The imaging data
//!   follows (a linear gradient's `a b c d tx ty Xm`, its caps `Bc` and a `Bm` for each pair of
//!   stops; a radial one's `Bm`), then the operator and `0 BB` (`2 BB` or `1 BB` when the path is
//!   stroked too; a fill's instance ends `2 BB` before a stroke's). In a pattern's tile the matrices
//!   are in the canvas's space (y down, from art space's origin there).
//! - State before each object: locked `A`, hidden `Xw` (`1` or `0`). An object's name follows it as
//!   an `/ArtDictionary` whose `AI10_ArtUID` is the name as an XML id. Guides are the path
//!   followed by `(N) *` (`(n) *` when closed), without the `(N) *` that §6 also puts before it.
//! - Transparency: `mode opacity isolate knockout shape Xy` (the blending mode's number, Knockout
//!   Group 0 off, 1 on, 2 neutral), written when it changes: in a path's paint after its colors,
//!   before a guide, and after a group's end (`U` or `Q`) followed by `0 0 Xd` and `6 () XW`; a
//!   group without transparency of its own ends `9 () XW`. A layer's comes after its art: `Xy`,
//!   `0 0 Xd`, `7 () XW`, before `LB`.
//! - Compound paths: `*u`, the subpaths, `*U` (§5.3.5). Clipping groups: `q`, the art, the clipping
//!   path last with `h` (or `H` when open) and `W` before its painting operator, `Q` (§5.6.2); a
//!   clipping layer's clipping path is written the same way, last in the layer.
//! - Opacity masks: an `AI9_Mask` entry in the object's `/ArtDictionary`, a `/Mask` dictionary
//!   holding the mask's art between `X=` and `X+` on `%_` lines, `(Art) ,`, and `Clipping`,
//!   `Inverted`, `Disabled` and `Linked` as `/Bool` entries. A layer's goes on one group that holds
//!   all the layer's art, whose dictionary has `VectorCraftLayerMask` (`/Bool`, 1): the reader gives
//!   the layer the mask and the art back, and other apps draw the masked group. The sublayers in that
//!   group are groups with their layer settings in `VectorCraftSublayer` (`/String`), with a warning.
//!   Both are entries of the format's own that others leave out.
//! - Embedded images (§8): `%AI5_File:`, `%AI5_BeginRaster`, `() 1 XG`, the color space
//!   (`/DeviceGray`, `/DeviceRGB` or `/DeviceCMYK`) with `XN`, `[matrix] w h 0 Xh`, `[matrix] 0 0
//!   w h w h 8 type alpha flags 1 0 4 4 0 0` (type 1 gray, 3 RGB, 4 CMYK; alpha 1 with an alpha
//!   channel; flags 0 gray, 1 RGB, 2 CMYK, 16 more with an alpha channel), `%%BeginData:` counting
//!   `XI`, its line end and the color samples, `XI`, the samples in binary (8 bits, rows from the
//!   top, CMYK images with their ink amounts, RGB images as numbers in the document's RGB profile
//!   when the data holds one, and gray samples as the levels they show in sRGB)
//!   followed by the alpha channel, `%%EndData`, `XH`,
//!   `%AI5_EndRaster`, `N`. The matrix (to ten decimals) is an art-space matrix applied to the
//!   pixels with their rows running downwards; in a pattern's tile, it is in the canvas's space
//!   turned y up about art space's origin, as the reader takes it. In a part on `%_` lines, `XI`
//!   and the samples are not, and `%_%%EndData` ends them.
//!   An image with equal RGB samples in every pixel uses gray samples when its profile keeps the
//!   levels neutral within one step of rounding. If the profile gives them a tint, it uses RGB samples.
//!   An image colorized with a spot ink or Registration is in that ink's Separation space
//!   instead: `0 O` or `1 O` (its color's overprint), then `1 [c m y k /DeviceCMYK (name)
//!   /Separation] XC` (`r g b /DeviceRGB` for an ink that isn't CMYK) in place of `XN`, the
//!   samples the ink's tints (255 at 100 %, scaled by the paint's tint) and 3 for the `Xh` flag
//!   and the number after the encoding, as in the files users sent whose samples are tints; when
//!   its white pixels knock out, an `/ArtDictionary` after it holds `VectorCraftOpaqueInk` (`/Int`,
//!   1, or 2 when they are clear on the canvas), an entry of the format's own that others leave out. A
//!   black-and-white one (each pixel shows all of the color or none of it, clear pixels included)
//!   colorized with another color is an image mask (§8.1): that color as the
//!   fill and `0 O` or `1 O` before it, 1 bit a pixel (0 where the color paints, each row padded to
//!   a whole byte), 1 for the number after the encoding, and `F` in place of the last `N`. One that
//!   shows part of the color anywhere is written in the color, how much of it each pixel shows as the alpha channel, and one
//!   whose white pixels knock out in opaque tints of the color, each with a warning. A linked
//!   one's preview keeps its file's colors, with a warning.
//! - Linked images (version 7 specification §16, with the newer sections): `%AI5_BeginPlace`,
//!   `%%FileType: 1`, `[matrix] llx lly urx ury 4 4 0` and `(path)` with `` ` ``, `%%IncludeFile:`,
//!   the folder relative to the document's between `%AI28_BeginPlacedRelativePath` and its end,
//!   a preview of at most 256 pixels a side between `%AI26_BeginPlacedObjectPreview` and its end
//!   (`w h rowBytes 32 17 `, then rows of ARGB with straight alpha), each in versioned content, `~`,
//!   `%AI5_EndPlace`. The box is the file's pixels at art space's origin on the canvas; the matrix
//!   takes it into art space. In opacity masks, pattern tiles and symbols, linked images are
//!   embedded.
//! - Type: a text object `/AI11Text :` naming its story and frame (`/StoryIndex`, `/FrameIndex`),
//!   for area type and type on a path with its frame's path (`/Art :` … `; /ConfiningPath ,`), and
//!   the text document after the document data (`%AI11_BeginTextDocument`, see
//!   `writer::texts`), in the form the reader's `ate.rs` reads: the characters, the fonts, sizes,
//!   leading, tracking, kerning, language, baseline shift, scales, solid, pattern and gradient fills
//!   and strokes and capitals of each run (a pattern or gradient as black that names an art style of
//!   one paint, `/SimpleStyle :`, which holds the pattern or gradient and its place in the document,
//!   a pattern's in the symbol the type is in), the alignment, indents, spacing, hyphenation,
//!   justification options, tab stops and direction of each paragraph, and the frame:
//!   point type's point and matrix, area type's frame, rows, columns, gutters, inset and first baseline,
//!   type on a path's path and span, vertical type, and the frames a threaded story flows through.
//! - Symbols, as the reader reads them ([`crate::import`]'s `.ai` reader, `read.rs`): every symbol
//!   of the document defined in the setup after the patterns, in a non-printing block
//!   (`%AI14_BeginSymbol`, `(name)`, `0 A`, `0 Xw`, `0 Ae`, the art in the symbol's space with y
//!   down, the registration point as `AI13PatternRegistrationType` 1 to 9 from the top left, row by
//!   row (VectorCraft's numbering, in the order the scripting reference lists the points), in the
//!   art's dictionary with the export type when it is Graphic (`AI13PatternExportType`, 1) and the
//!   9-slice guides (`AI13PatternEnableGuides` and their places in
//!   `AI13Pattern9SliceScalingGridKey`, in points on the art at its natural size),
//!   `%AI10_EndSymbol`), each after those its art uses; the symbol
//!   list after the palette (`%AI24_BeginSymbolList`, the names in the Symbols panel's order,
//!   `%AI24_EndSymbolList`); each instance as `/SymbolInstance :`, `(name) /SymbolRef ,`, the
//!   matrix taking the art to art space as `a b c d tx ty /RTransformMatrix`, `;`, then its name
//!   and opacity mask and a state block as a group's with its opacity and blending mode (an
//!   instance with isolation, knockout or knockout shape of its own is written as its art). A
//!   dynamic symbol's art dictionary also holds `VectorCraftDynamicSymbol` (`/Int`, 1), and the
//!   dictionary of an instance with changes of its own (`symbol_overrides`) holds
//!   `VectorCraftSymbolOverrides`, a `/String` of the changes as hex-coded JSON; the symbol an
//!   instance with nested symbols of its own draws holds `VectorCraftSymbolVariant`, a `/String` of
//!   its base symbol and the replacements as hex-coded JSON: the format's own
//!   entries, as other apps' editing data is not documented, read back by this reader and left out by
//!   others. The
//!   definitions are at most the reader's 4,096. In a symbol's art, an instance's matrix and
//!   a gradient's take the art to the canvas's space turned y up about art space's origin there,
//!   and a gradient mesh's corners are in that space; an envelope's contents in its dictionary are
//!   in the canvas's space with y down.
//! - Art styles, as the reader reads them (`style.rs`, `read/ops.rs`): a path, compound path,
//!   group, clipping group, symbol instance, gradient mesh, blend or envelope (not in a graph,
//!   nor in a symbol's art when it is an instance; the last three when they are written live,
//!   and a group holding any of the last four when all of them are) with live effects or linked to a
//!   graphic style is written as its drawn look (`u`, its vector art as its geometry effects leave it,
//!   `U`, its transparency, `0 0 Xd`, `6 () XW`; with [`AiEditingOptions::effect_pixels`], what the
//!   shadows, glows, feathers and blurs of a path, group or type draw, as images and opacity
//!   masks), then the
//!   object itself on `%_` lines (its points painted with nothing, or with its bottom gradient fill; a
//!   group with its members; an instance's, mesh's, blend's or envelope's record) with its name and opacity
//!   mask, then `1 (style) XW`. So is a path or compound path without either that has several fills
//!   or strokes, or a fill or stroke with an opacity or a blending mode of its own (in its filter's
//!   blend filter), when their paint is solid colors and shown gradient fills, each of a gradient of
//!   its own: the reader places each where the look has the gradient of its name. One with a stroke
//!   whose dashes are aligned to corners has such a style too. So has one with a Warp, or with geometry
//!   effects on a fill or stroke (in its filter's chain, in their order), where it draws as its drawn
//!   look, by the comparison the reader makes.
//!   So is an image whose appearance is one Warp, its bent pieces as the drawn look, or Drop Shadow,
//!   Inner Glow, Outer Glow, Feather and Gaussian Blur effects alone, the image without them as the
//!   drawn look, or Transforms alone or with those, or one Warp with those, the images it makes or its
//!   bent pieces as the drawn look, where the image draws with them as that look; the image itself
//!   follows with its pixels, or as a placed file with its link.
//!   Type on the layers, or in a symbol's art outside its opacity masks, with fills, strokes or live
//!   effects of its own, or linked to a graphic style, is written the same way: its outlines as the
//!   drawn look, then its text object on `%_` lines. Type on the layers under a Warp, outside threads,
//!   is written so where it draws as those outlines, by the comparison the reader makes. The style holds its gradients, on fills and within strokes
//!   (`1 Bb`), as linear and radial ones, which the reader places as the drawn look has them,
//!   by their names. It holds the patterns of type (`p`, `P` for a stroke) by the names of their
//!   definitions, each with its matrix, which places a pattern that the drawn look doesn't have.
//!   A stroke whose dashes are aligned to corners and path ends has `BSDashAdj` in its filter: a path,
//!   a compound path or type outside threads has such a style where it draws as its drawn look, by the
//!   comparison the reader makes, for as many objects in all as the reader checks.
//!   On a large canvas the objects on the layers and in their opacity masks have art styles, their
//!   strokes and effects at the canvas's scale, and those of the definitions of symbols and patterns
//!   have theirs at the definition's own size, but symbol instances, gradient meshes, blends,
//!   envelopes, objects with several fills, a gradient among them, and those with a Warp, dashes
//!   aligned to corners, or type with gradients, patterns or brushes, have none.
//!   The styles are written in a non-printing block after the symbols
//!   (`%AI9_BeginArtStyles`, each `/KnownStyle :` with its name and a filter tree: a chain of the
//!   stack of fills and strokes with the contents among them, the effects and the blend filter; an
//!   effect's or a brush's filter names the plug-in that draws it, `/PluginFileName` and `/Title`), the
//!   Graphic Styles panel's first, apart from those with pattern fills; the panel's order follows the
//!   palette (`%AI9_BeginArtStyleList`). A panel style's gradient fill names its definition at the
//!   style's angle (`2 (name) 0 0 angle 1 1 0 0 1 0 0 1 Bg`), and its pattern fill is a pattern's `p`.
//!   A fill filter fills by its object's rule (`UseEvenOdd`), which the object's own `XR` holds
//!   too; the panel's styles fill by the non-zero rule, so an object filled by the even-odd rule
//!   is written with a style of its own, without its link to a graphic style. A Pathfinder effect
//!   on a group is its operation's `Command` number with its Pathfinder Options; one that the reader
//!   doesn't read, such as Trap, is written as its drawn look. That look has the group's hidden members
//!   beside the pieces the operation makes, hidden ([`bake_keeping_hidden`]), and a style of the
//!   group's other effects when the reader reads them back
//!   (`writer::styles::Writer::applied_style`). A style is written only when the reader reads
//!   it back as the object's appearance (or the graphic style's).
//! - Brushes, as the reader reads them (`brush.rs`, `style.rs`): the Brushes panel's brushes as
//!   plug-in objects in a non-printing block after the symbols (`%AI8_BeginPluginObject`, the
//!   plug-in's name, the brush's name, its parameters in strings that `-` continues and `.` ends),
//!   after the brush manager's order of them; the art of Scatter and Art brushes in a non-printing
//!   block before the symbols (`%AI8_BeginBrushPattern`, its name, a group of an unpainted frame at
//!   the art's bounds and the art, or the art alone when it has no width or height), when the
//!   document has brushes of its own or an object is written with one.
//!   A path or compound path with a brush the reader reads live is written with an art style whose
//!   stroke is the brush's filter (`writer::brushes`), with the settings the path gives the brush and
//!   the width profile an Art brush follows, for as many such paths as one import checks, and so is
//!   type on the layers, with an Art brush where the reader finds that the type draws as its drawn look
//!   ([`crate::import::draws_as_look`]). A brush is written only when the reader reads it back with
//!   its settings.
//! - Graphs, as the reader reads them (`read/graph.rs`): a graph on the layers whose records the
//!   reader reads back as the same graph ([`crate::ai_graph`]) is written as its group between
//!   `%_Gs`, its functional records and `%_GS`, each series' group tagged `Go` right after its end;
//!   any other graph, and a graph with art left out, as its art, with a warning. The column and marker
//!   designs it uses are pattern definitions after the patterns ([`crate::ai_graph`]), except on a large
//!   canvas and for a design with the name of a pattern, whose graphs are written as their art.
//! - Objects on Path groups, as the reader reads them (`read/on_path.rs`): the group as any other,
//!   its members' `/ArtDictionary`s with their `Persistent ID` and their part in it (`KeyPath`, or
//!   `ConstraintArtOrderId` and `BBAccumRotation`), and a record naming them, with Pivot and Rotate,
//!   in the `/Document` dictionary's `Constraint Data` (`writer::on_path`). One the reader would
//!   leave plain has no record, with a warning.
//! - Gradient meshes, as the reader reads them (`mesh.rs`): `/Mesh X!`, `2 /Version`, the grid's type
//!   and size, `/Data` (the reader passes over the version and `/Data`), and each patch's place, color
//!   space and four corners (color, opacity, point and handles) as `X#` entries on `%_` lines,
//!   `/End X!`; the mesh's transparency before it, its name and opacity mask after it
//!   (`writer::meshes`). A point in a Lab color is written in RGB. A mesh is written as a mesh only
//!   when the reader reads it back so (a reflected mesh's columns are written in reverse order), when
//!   it has no point in a Lab spot color or in a Lab swatch's color that RGB can't show and isn't
//!   folded and mostly turned over, and outside pattern tiles. In art cut to a clipping object it is
//!   written whole in a clipping group of the region it is cut to; on a large canvas, at the canvas's
//!   scale.
//! - Blends, as the reader reads them (`blend.rs`): the blend's key objects and spine as a group on
//!   `%_` lines, each key's `/ArtDictionary` naming it a key and its id and the spine's naming it the
//!   spine (written when the blend has a spine of its own); its steps drawn, a group;
//!   the blend plugin's `1 0 n XP` line and the blend's record of its spacing, orientation and keys as hex
//!   on `%` lines; its name and transparency as a group's after its end (`writer::blends`). A blend is
//!   written live only when the reader reads it back with its settings.
//!
//! Lines end in CR LF. Strings are written in UTF-8. Art space is ruler space: y up, its origin at
//! the first artboard's top-left corner. On the canvas ([`CANVAS_SIZE`] points square, y down) the
//! artboards together are centered; each artboard's `RulerOrigin` is its top-left corner there, and
//! `%AI3_TemplateBox` holds the canvas's center in art space. What the form above can't hold is written as plain filled and stroked paths, each such
//! loss a warning: type the text document can't hold (threaded in opacity masks, there or in pattern tiles with
//! attributes the text document doesn't hold, in the opacity masks of symbols' art, in a large canvas's
//! pattern tiles, in patterns that an envelope distorts and in art cut to a clipping object, mirrored, turned or unevenly scaled area type
//! and type on a path, inline graphics, ruby, gradient paint in a symbol's definition, a pattern's tile or an envelope's
//! contents, pattern paint in a pattern's tile, paint of a pattern that can't be written as a pattern or of a gradient that can't be
//! written as a gradient, an appearance of its own that no art style holds or
//! that is on type in perspective, a blend, an opacity mask, a pattern's tile or an instance's art on a large canvas, a thread with
//! such a frame) as its outlines and its inline graphics'
//! art, the character and paragraph attributes the text document doesn't hold, freeform gradients as
//! gradient meshes clipped to the shape, gradients along or across a stroke as pieces of the stroke
//! filled with linear gradients and clipped to its outline, freeform gradients on a large canvas, in
//! art cut to a clipping object and on brushed strokes, those that overprint, those with see-through
//! points in version 14 data and those past 262,144 mesh patches in all, gradients along or across
//! brushed strokes, strokes of more than 4,096 pieces (256 in art cut to a clipping object) or
//! strokes whose pieces show more than 65,536 stops (1,048,576 in all) or, beside a bend, more than
//! 256 in one piece, both kinds on clipping paths
//! with an opacity mask, in pattern tiles, live envelopes and blends and where the object limit has no
//! room for the whole mesh or all the pieces, and gradients without stops, with more than 256 stops or without extent as their average color
//! (gradients that dither are written without dither's noise, Perceptual gradients and gradients
//! mixed around the hue wheel as the stops on their curve in process colors, at most 256, and
//! gradient stops linked to global process colors as their colors), patterns whose tiles aren't a grid or
//! whose art reaches past the tile as one period of their tiling, cut at its edge (a definition's
//! tiles make a grid and its box cuts off its art), without the opaque copies another copy hides,
//! pattern fills in another pattern's tile, in large-canvas symbols or of a period of more than
//! 20,000 objects as their tiles cut to the shape, clipping groups and clipping layers whose clipping object isn't a path,
//! and the clipping groups inside them, as their art cut to that object (its fill cut too, its
//! stroke not; an image or a gradient mesh in a clipping group of the region it is cut to), art that cannot
//! be cut to a clipping object left out, images that can't be
//! decoded or have more than 33,554,432 pixels as their outlines filled mid gray, images of 16 bits
//! a channel at 8 bits, copies of images past 512 MB of image data in all left out, linked images in opacity masks, pattern tiles and symbols as embedded images,
//! symbol instances with a fill, appearance changes, isolation, knockout or knockout shape of their
//! own, instances of symbols with pattern paint, instances in pattern tiles, in the brush art of
//! overprinting strokes or in art cut to a clipping object, instances scaled almost flat, instances that turn, mirror or scale symbols whose
//! 9-slice guides are left out, that have such guides and freeform gradients, or that hold type, live objects, effects that change their shape,
//! instances written as their art, shapes with rounded live corners or strokes written as outlines or brush art,
//! instances that scale their symbol or the part between its 9-slice guides more than 100 times,
//! instances that stretch symbols painted with freeform gradients or turn them by other than quarter
//! turns, instances on the layers of a large canvas,
//! instances in copies of art without room for their changes or their symbol's name and instances of
//! symbols past 4,096 as their art (symbol art past [`vectorcraft_doc::MAX_SYMBOL_NODES`] objects
//! in all left out), instances of symbols the document doesn't have as empty groups, the 9-slice
//! guides of symbols whose art has no width, no height, brushed strokes or live effects that change
//! its shape left out, gradient meshes the reader wouldn't read back as
//! they are, folded meshes mostly turned over, meshes that mix two spot colors, meshes with a point in
//! Registration, in a Lab spot color or in a Lab swatch's color that RGB can't show, and meshes in
//! pattern tiles as their drawn look,
//! blends the reader wouldn't read back live and blends that make another number of steps at a large
//! canvas's scale as their steps, other live objects (placed
//! documents included) as their art, strokes a plain line can't draw and the object's art style doesn't hold
//! as their filled outlines, several fills or strokes, and a fill or stroke with an opacity or a
//! blending mode of its own beside another, as a group of a path for each with its transparency, freeform
//! gradient swatches, gradient swatches of more than 256 stops, swatches of patterns written as
//! tiles and the placement of pattern swatches that flatten their pattern or whose numbers are too
//! large or too small, opacity masks nested too deep, and, on objects written without an art style, live
//! effects other than geometry effects left out; graphic styles the reader wouldn't read, links to
//! graphic styles on objects not written with them, and brushes the reader wouldn't read back are left
//! out; art past
//! [`crate::import::MAX_EDITING_OBJECTS`] objects in all (the most the reader reads), counted as the
//! reader counts them, is left out, and so are copies of the art of symbols, brushes and patterns
//! (written for an instance, a brushed stroke or a fill that isn't written live) and the copies that
//! Transform effects, repeats and blends make past 4,000,000 anchors, bytes of text and gradient stops
//! in all, and the names of the objects in those copies past 4,000,000 bytes in all.
//!
//! The data streams hold the program compressed with Zstandard after `%AI24_ZStandard_Data`, with
//! the version numbers of the newest files users sent ([`private_data`]). An image written
//! several times, its copies at most 64 MB apart, mostly takes the space of its samples once.
//!
//! [`AiVersion::V14`], [`AiVersion::V15`] and [`AiVersion::V16`] write the older form of the files of
//! those versions, which the reader reads too:
//!
//! - The streams hold the program compressed with zlib after `%AI12_CompressedData`, with the
//!   version numbers of those files.
//! - The creator line ends in the version number (`14.0`), which `%%AI8_CreatorVersion` holds too,
//!   `%AI5_FileFormat` is 10.0 (11.0 and 12.0 in versions 15 and 16), and there is no
//!   `%AI24_LargeCanvasScale`: artboards that don't fit on the canvas together are an error.
//! - The symbol list is `%AI10_BeginSymbolList`, and there is no `Ae` or versioned content. Linked
//!   images, whose preview is versioned content, are embedded.
//! - An Art brush's parameters have no field before the last two ([`AiVersion::V14`] has no Art
//!   brushes: their strokes are written as the brush's art).
//! - Before version 16, gradient strokes are written as their filled outlines.
//!
//! Version 14 also lacks what version 15 added:
//!
//! - The artboards are the `CropAreaArray` of the `/Document` dictionary ([`crop_areas`]), which
//!   holds no names.
//! - There is no `/TextAntialiasing`.
//! - Mesh corners have no opacity (`1 /Version`), in an envelope's grid too: a gradient mesh with a
//!   see-through point is written as its drawn look.
//! - Strokes with a width profile are written as their filled outlines.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

use craft_geom::{Affine, Rect};
use vectorcraft_color::Paint;
use vectorcraft_doc::{AppearanceItem, ChangedMasks, Document, Node, NodeId, NodeKind, Unit};
use vectorcraft_pdf::PrivateData;

use crate::ps;

mod program;
mod read_symbols;
mod writer;
mod zstd;
pub(crate) use vectorcraft_eps_read::ai_editing::{
    COMPACT_UNLINKED_MASK, CREATOR_TEXT, IMAGES_IN_PROFILE, LAST_LINES_BY_DIRECTION, LAYER_DIM_ALL_ART_KEY, LAYER_MASK_KEY, PATTERN_RASTER_CANVAS,
    SCRIBBLE_ANGLES, STRAIGHT_PREVIEWS, SUBLAYER_KEY, TEMPLATE_LAYERS_FLAGGED,
};
pub(crate) use writer::walk_placed;

use program::Program;
use writer::Writer;

/// The version comment's value: the creator version of the newest files users sent.
pub const CREATOR_VERSION: &str = "30.7.0";
/// The `PieceInfo` numbers that go with Zstandard-compressed data: container 12, creator 30,
/// round trip 24, stream type 2.
const CONTAINER_VERSION: u32 = 12;
const CREATOR: u32 = 30;
const ROUNDTRIP_VERSION: u32 = 24;
const ROUNDTRIP_STREAM_TYPE: u32 = 2;
/// What starts the data streams of Zstandard-compressed data.
const ZSTD_MARKER: &[u8] = b"%AI24_ZStandard_Data";
/// The `PieceInfo` numbers of the older versions' files beside the version itself (the creator and
/// round trip numbers): container 11, stream type 1.
const CONTAINER_VERSION_OLDER: u32 = 11;
const ROUNDTRIP_STREAM_TYPE_OLDER: u32 = 1;
/// What starts the data streams of zlib-compressed data.
const ZLIB_MARKER: &[u8] = b"%AI12_CompressedData";
/// The most artboards in a document of an older version: the range that the scripting references of
/// [version 14] and [version 15] give, which version 16 keeps.
///
/// [version 14]: https://web.archive.org/web/20091122192732/https://www.adobe.com/devnet/illustrator/pdfs/illustrator_scripting_reference_javascript.pdf
/// [version 15]: https://web.archive.org/web/20101008161843/https://www.adobe.com/content/dam/Adobe/en/devnet/pdf/illustrator/scripting/illustrator_scripting_reference_vbscript_cs5.pdf
const MAX_ARTBOARDS_OLDER: usize = 100;
/// The warning for artboard names in version 14 data.
const ARTBOARD_NAMES_14: &str = "artboard names are left out of the editing data for other apps: version 14 files don't hold them";
/// The warning for the Bitmap color model of Document Raster Effects Settings ([`raster_colors`]).
const RASTER_BITMAP: &str = "the Bitmap color model of Document Raster Effects Settings is left out of the editing data for other apps: the document's color model is written";
/// The warning for Document Raster Effects Settings' white background with Grayscale
/// ([`raster_colors`]).
const RASTER_GRAY_WHITE: &str = "the white background of Document Raster Effects Settings is left out of the editing data for other apps: with Grayscale, a transparent one is written";
/// The warning for a resolution of Document Raster Effects Settings that isn't whole.
const RASTER_WHOLE_PPI: &str =
    "the resolution of Document Raster Effects Settings is rounded to a whole number of pixels an inch in the editing data for other apps";
/// `%%Canvassize`: the side of the canvas in points, as the files users sent have it.
const CANVAS_SIZE: u32 = 16383;
/// The scale of a large canvas: its sides are ten times the canvas's, as the format's large canvas
/// documents have them (2270 inches square).
const LARGE_CANVAS_SCALE: f64 = 10.0;
/// `%AI5_ArtSize`, as the files users sent have it.
const ART_SIZE: u32 = 14400;
/// `%AI5_ArtFlags` (§2.1.1, Table 4), as the files users sent have them: page setup, print tiles,
/// placed images, preview patterns, split long paths, tile full pages, printer's default
/// screens, auto default screens, compatible gradient printing.
const ART_FLAGS: &str = "0 0 0 1 0 0 1 0 0";
/// `%AI5_TargetResolution` (§2.1.1).
const TARGET_RESOLUTION: u32 = 800;
/// The gridlines' gray: VectorCraft's default grid color (200 of 255).
const GRID_GRAY: f64 = 200.0 / 255.0;

/// The first line of a PostScript file (the DSC version comment).
const PS_HEADER: &str = "%!PS-Adobe-3.0"; // brand-ok: the PostScript header comment

/// Which `.ai` files' form the editing data takes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AiVersion {
    /// The newest files' ([`CREATOR_VERSION`]).
    #[default]
    Current,
    /// Version 14's, for apps that don't read a newer one.
    V14,
    /// Version 15's, which adds artboard names, width profiles, Art brushes and see-through mesh
    /// points to version 14's.
    V15,
    /// Version 16's, which adds gradient strokes to version 15's.
    V16,
}

impl AiVersion {
    /// The older versions, the ones [`Self::number`] numbers.
    pub const OLDER: [Self; 3] = [Self::V14, Self::V15, Self::V16];

    /// The number of an older version; `None` for the newest files.
    pub fn number(self) -> Option<u32> {
        match self {
            Self::Current => None,
            Self::V14 => Some(14),
            Self::V15 => Some(15),
            Self::V16 => Some(16),
        }
    }

    /// Do files of this version hold what version `added` added?
    fn holds(self, added: u32) -> bool {
        self.number().is_none_or(|n| n >= added)
    }

    /// An error when files of this version can't hold `doc`'s artboards.
    pub fn check_artboards(self, doc: &Document) -> Result<(), String> {
        match self.number() {
            Some(n) if canvas_scale(doc) != 1.0 || doc.artboards.len() > MAX_ARTBOARDS_OLDER => {
                Err(format!("version {n} files hold at most {MAX_ARTBOARDS_OLDER} artboards, together within 16,381 pt by 16,381 pt"))
            }
            _ => Ok(()),
        }
    }
}

/// What to write in the header, and the form of the data.
#[derive(Clone, Debug, Default)]
pub struct AiEditingOptions {
    /// `%%Title`.
    pub title: String,
    /// `%%CreationDate`, Unix seconds.
    pub created: Option<i64>,
    /// The form of the data (an EPS always has the newest).
    pub version: AiVersion,
    /// Carry the ICC profile assigned to the document for its color mode. A document without an
    /// assigned profile gets none. The pixels of RGB images are converted to an RGB profile, as
    /// they show; other colors are written as they are without it.
    pub embed_profiles: bool,
    /// Draw the shadows, glows, feathers and blurs of paths, groups and type into their drawn looks,
    /// which other apps show until the object is edited. Without it the looks lack them.
    pub effect_pixels: bool,
}

/// The editing data and what it couldn't hold.
#[derive(Clone, Debug, Default)]
pub struct AiEditingOutput {
    /// The program: header comments, setup, layers, trailer.
    pub program: Vec<u8>,
    /// Its header comments, up to `%%EndComments`.
    pub header: Vec<u8>,
    pub warnings: Vec<String>,
}

/// Write `doc` as the editing data of a `.ai` file: every artboard and layer.
pub fn export_ai_editing(doc: &Document, o: &AiEditingOptions) -> Result<AiEditingOutput, String> {
    export_within(doc, o, crate::import::MAX_EDITING_OBJECTS)
}

/// [`export_ai_editing`] writing at most `max_objects` objects, counted as the reader counts them.
fn export_within(doc: &Document, o: &AiEditingOptions, max_objects: usize) -> Result<AiEditingOutput, String> {
    let Written { program, header, warnings } = export_held(doc, o, max_objects, true, None)?;
    Ok(AiEditingOutput { program: program.to_vec().map_err(|e| e.to_string())?, header, warnings })
}

/// [`AiEditingOutput`] before its program is one run of bytes.
struct Written {
    program: Program,
    header: Vec<u8>,
    warnings: Vec<String>,
}

/// [`export_within`]; with `keep_wraps`, wrapped area type the reader wraps the same is written as
/// type ([`writer::wraps_held`]). When such type is written and art is left out at the object
/// limit, the wrap objects above it may be among what is left out, and the document is written
/// again with that type as its outlines. When a graph's designs are defined and art is left out, it is
/// written again with the graphs drawn with designs as their art, so that the definitions take no room
/// from the art. The data holds one brush library, which the brushes of placed files join
/// ([`vectorcraft_brush::carry_placed_brushes`]). When the copies that all the clipping paths make do not
/// fit in the limit on generated objects, the clipping paths are written without them. A stroke that
/// the characters of type have inside or outside their outlines is written as the type object's own where
/// an art style holds it ([`writer::with_own_strokes`]). Type made of a frame of a thread, such as that in a
/// symbol's art, is written as type that shows the same on its own ([`writer::with_frames_apart`]). The data that
/// objects keep ([`crate::object_data`]) is left out with a warning.
fn export_held(source: &Document, o: &AiEditingOptions, max_objects: usize, keep_wraps: bool, eps_page: Option<Rect>) -> Result<Written, String> {
    use vectorcraft_effects::stroke::{STROKE_OUTLINE_LOBES, with_lobe_fallback};

    let live = (keep_wraps, true, writer::ImageEffects::All, writer::ImagesCrowded::default());
    let source = vectorcraft_brush::carry_placed_brushes(source, false);
    let object_data = crate::object_data::has_object_data(&source);
    // The writer holds the region of each clip group.
    let fits = vectorcraft_effects::measured_without_clip_copies(&source);
    let source = fits.as_ref().unwrap_or(&source);
    let apart = writer::with_frames_apart(source);
    let source = apart.as_ref().unwrap_or(source);
    let own_strokes = writer::with_own_strokes(source);
    let (source, own_strokes) = own_strokes.as_ref().map_or((source, None), |(doc, ids)| (doc, Some(ids)));
    let refused = Refused { own_strokes: own_strokes.cloned().unwrap_or_default(), ..Refused::default() };
    let (out, fallback) = with_lobe_fallback(|| export_held_inner(source, o, max_objects, live, eps_page, &refused));
    let (mut out, _) = out?;
    if fallback {
        out.warnings.push(STROKE_OUTLINE_LOBES.into());
    }
    if fits.is_some() && !out.warnings.iter().any(|w| w == writer::OBJECT_LIMIT) {
        out.warnings.push(writer::OBJECT_LIMIT.into());
    }
    if object_data {
        out.warnings.push(crate::object_data::NOT_IN_EDITING_DATA.into());
    }
    Ok(out)
}

/// The graphic styles the data is written again without ([`export_held_inner`]): the names whose
/// styles with pattern fills are left out, the names of the styles past those the list holds, which
/// objects are written without, and how many times names were added. `own_strokes` is the same each
/// time: the type whose characters' stroke is the object's own ([`writer::with_own_strokes`]).
#[derive(Default)]
struct Refused {
    names: HashSet<String>,
    past: HashSet<String>,
    times: usize,
    pattern_links: Option<PatternLinkPlan>,
    own_strokes: HashSet<NodeId>,
}

#[derive(Clone)]
struct PatternLinkPlan {
    ids: HashSet<u32>,
    listed: Vec<usize>,
}

impl Refused {
    /// What to write the data again without, `None` when it isn't written again: the names in `late`
    /// too when the art is `whole`, those in `past` too when some was left out
    /// ([`writer::Writer::patterned_panel_styles`]). Names already here change nothing, and the
    /// objects linked to the styles of those in [`Self::past`] stay without their links.
    fn again(&self, whole: bool, late: HashSet<String>, past: HashSet<String>) -> Option<Self> {
        let mut again = Self {
            names: self.names.clone(),
            past: self.past.clone(),
            times: self.times + 1,
            pattern_links: self.pattern_links.clone(),
            own_strokes: self.own_strokes.clone(),
        };
        let (names, mut added) = if whole { (&mut again.names, late) } else { (&mut again.past, past) };
        added.retain(|name| !names.contains(name) && !self.past.contains(name));
        let any = !added.is_empty();
        names.extend(added);
        (any && self.times < MAX_LINK_RETRIES).then_some(again)
    }
}

/// The most times the data is written again for objects' links to graphic styles
/// ([`export_held_inner`]).
const MAX_LINK_RETRIES: usize = 8;

/// Weigh the paths with a Warp that `w` may write live, once it holds the objects with art styles, and
/// warn of the art without one: `unstyled_warps` ([`writer::unstyled_warps`]) and `unstyled_distorts`
/// ([`writer::unstyled_distorts`]). The writer warns of the others where it writes them.
fn weigh_warps(w: &mut Writer, unstyled_warps: bool, unstyled_distorts: bool) {
    if w.canvas_scale == 1.0 {
        w.weigh_warped_paths();
        if unstyled_warps {
            w.warnings.push(writer::WARPED_PATHS.to_string());
        }
        if unstyled_distorts {
            w.warnings.push(writer::DISTORTED_PATHS.to_string());
        }
    } else if unstyled_warps || unstyled_distorts {
        w.warnings.push(writer::LARGE_CANVAS_STYLES.to_string());
    }
    w.weigh_masked();
}

/// Bake and write the editing data, retrying with the graphs that use designs as their art, or with
/// type outlined, if needed, and with the effects of fewer images (`image_effects`) where an image, or
/// the shadow, glow, feather or blur of one, was left out for the limit on image data
/// ([`Writer::image_effects_cut`]), or such an effect, other art or a panel's symbol, pattern or brush
/// had no room ([`Writer::image_effects_crowd`], [`Writer::image_effects_crowd_panels`],
/// [`Writer::image_effects_tried`]), with `crowded` for the object limit ([`Writer::images_crowded`]).
/// At the object limit the graphs are written as their art first, which looks the same.
///
/// Whether no art was left out for the limits on objects and image data comes with it, apart from the
/// patterns only graphic styles use; false after such a retry. Graphic styles with pattern fills
/// whose names are in `refused` are left out. When such a style has no room and a later one of its
/// name that an object is linked to is written in its place, the data is written again
/// with the name refused, so that the object keeps its link. When art was left out and objects were
/// written with styles that the list then has no place for, the data is written again without
/// those links, which the reader drops, so that the art takes their room. Both happen up to
/// [`MAX_LINK_RETRIES`] times in all, and what is written again is kept only when it leaves no art
/// out.
fn export_held_inner(
    source: &Document,
    o: &AiEditingOptions,
    max_objects: usize,
    (keep_wraps, designs_live, image_effects, crowded): (bool, bool, writer::ImageEffects, writer::ImagesCrowded),
    eps_page: Option<Rect>,
    refused: &Refused,
) -> Result<(Written, bool), String> {
    let drawn = source.with_open_fills_hidden();
    // A symbol whose art only some of its instances' appearances read has a copy for those, as on the
    // pages, until the document is baked.
    let apart = drawn.read_symbols_apart();
    // Baking copies the names of the objects it copies, so short ones stand for the long ones.
    let (named, stand_ins) = writer::without_long_names(apart.as_ref().map_or(&*drawn, |(apart, _)| apart));
    let doc = &*named;
    let board = doc.artboards.first().ok_or("the document has no artboard")?.rect;
    if !(board.is_finite() && board.width() > 0.0 && board.height() > 0.0) {
        return Err("the document has no artboard".into());
    }
    o.version.check_artboards(doc)?;
    // Artboards that don't fit on the canvas are written on a large canvas, at 1/scale.
    let scale = canvas_scale(doc);
    // The objects that may keep their effects in an art style, as they are before baking. On a large
    // canvas those of the layers and of their opacity masks do at the canvas's scale, and those of the
    // definitions of symbols and patterns at their own size.
    let (mut applied_groups, mut defined_groups) = (writer::applied_groups(doc), writer::defined_groups(doc));
    if scale == 1.0 {
        applied_groups.extend(std::mem::take(&mut defined_groups));
    }
    let styled = writer::styled_objects(doc);
    let (symbol_styled, pattern_styled) = writer::styled_definitions(doc);
    let mut unstyled_warps = writer::unstyled_warps(doc, &styled, &symbol_styled);
    let mut unstyled_distorts = writer::unstyled_distorts(doc, &styled, &symbol_styled);
    let mut warped_patterns = writer::warped_patterns(doc, &pattern_styled);
    let mut distorted_tiles = writer::distorted_tiles(doc, &pattern_styled);
    // The instances on the layers of a large canvas are written as their symbols' art as baking left it.
    let unbaked_type = if scale == 1.0 { writer::unbaked_type(doc) } else { BTreeMap::new() };
    let own_styles = doc.graphic_styles != Document::new(1.0, 1.0).graphic_styles;
    // The blends baking leaves as they are, which may be written live.
    let unbaked_blends = writer::unbaked_blends(doc);
    let symbol_cuts = crate::symbol_guides::cuts(doc);
    let unbaked_on_path = writer::unbaked_on_path(doc);
    // The symbol instances, before baking makes art of those with live effects.
    let instances = writer::instance_ids(doc);
    let before_bake = (styled, symbol_styled, pattern_styled, unbaked_type);
    // Live geometry effects as their result, as the PDF part draws them, in the masks of the objects
    // with art styles too. The copies they make have the room that the writer has for copies.
    let ((art, objects), incomplete) = vectorcraft_effects::noting_incomplete_effects_as_drawn(move || {
        // Each bake starts with fresh copies of the maps.
        let (mut styled, mut symbol_styled, mut pattern_styled, mut unbaked_type) = before_bake.clone();
        let mut hidden_moved = HashSet::new();
        let art = vectorcraft_effects::with_copied_anchor_limit(writer::copied_anchor_limit(), || {
            let in_symbols = symbol_styled.values_mut().flat_map(HashMap::values_mut);
            let in_symbols = in_symbols.chain(unbaked_type.values_mut().flat_map(writer::UnbakedType::values_mut));
            let in_patterns = pattern_styled.values_mut().flat_map(HashMap::values_mut);
            let objects = styled.values_mut().chain(in_symbols).chain(in_patterns);
            (bake_styled_masks(doc, objects, &mut hidden_moved), baked(doc, &mut hidden_moved))
        });
        (art, (styled, symbol_styled, pattern_styled, unbaked_type, hidden_moved))
    });
    let ((mask_images, mut baked), copies) = art;
    let (mut styled, mut symbol_styled, mut pattern_styled, mut unbaked_type, hidden_moved) = objects;
    let expanded = baked.as_ref().map(|baked| ExpandedLive::of(doc, baked)).unwrap_or_default();
    // The type in the art baking made of the instances on the layers. A large canvas has them as their
    // outlines.
    let mut placed_strokes = HashSet::new();
    let (mut expanded_type, incomplete_type) = match &mut baked {
        Some(baked) if scale == 1.0 => writer::type_back(doc, baked, copies, &mut placed_strokes),
        _ => (writer::ExpandedType::new(), false),
    };
    let type_outlined = baked.as_ref().is_some_and(|baked| writer::outlines_instance_type(doc, baked, &expanded_type));
    if let Some(b) = &baked {
        let (copied, patterns) = writer::baked_copies_lose_warp(doc, b, &symbol_styled);
        unstyled_warps |= copied;
        warped_patterns.extend(patterns);
        let (copied, patterns) = writer::baked_copies_lose_distort(doc, b, &symbol_styled);
        unstyled_distorts |= copied;
        distorted_tiles.extend(patterns);
    }
    if !mask_images.is_empty() {
        baked.get_or_insert_with(|| doc.clone()).images.extend(mask_images);
    }
    // The document as it is before baking, with the symbols that are written.
    let mut unbaked = Cow::Borrowed(doc);
    if let Some((_, copies)) = &apart {
        use read_symbols::Tree;
        let put_back = expanded_type.values_mut().flat_map(HashMap::values_mut);
        let on_layers = styled.values_mut().chain(put_back).map(|n| (Tree::Layers, n));
        let in_symbols = symbol_styled.iter_mut().flat_map(|(name, m)| m.values_mut().map(move |n| (Tree::Symbol(name), n)));
        let unbaked_in_symbols = unbaked_type.iter_mut().flat_map(|(name, m)| m.values_mut().map(move |n| (Tree::Symbol(name), n)));
        let in_patterns = pattern_styled.iter_mut().flat_map(|(name, m)| m.values_mut().map(move |n| (Tree::Pattern(name), n)));
        let kept = on_layers.chain(in_symbols).chain(unbaked_in_symbols).chain(in_patterns);
        let left_out = read_symbols::join(baked.get_or_insert_with(|| doc.clone()), &drawn, copies, kept);
        symbol_styled.retain(|name, _| !left_out.contains(name));
        unbaked_type.retain(|name, _| !left_out.contains(name));
        unbaked.to_mut().symbols.retain(|s| !left_out.contains(&s.name));
    }
    // A definition's guides are told by the box of the art it holds, and an instance is placed, and
    // measured, by the box that the canvas cuts: that of the art before baking.
    let outlined = |n: &Node| writer::outlined_stroke(n, o.version);
    let symbol_grids = crate::symbol_guides::grids(baked.as_ref().unwrap_or(doc), &symbol_cuts, &outlined);
    if let Some(baked) = &mut baked {
        baked.keep_slice_boxes_of(doc);
    }
    let links = writer::style_links(&unbaked);
    // The meshes the document holds, before baking copies them.
    let own_meshes = writer::own_meshes(&unbaked);
    let live = doc;
    // The names of its objects, before baking copies them too.
    let brushes = vectorcraft_brush::library(&unbaked);
    let own_names = writer::own_names(&unbaked, &brushes, &stand_ins);
    let doc = baked.as_ref().unwrap_or(doc);
    let reduced = (scale != 1.0).then(|| {
        let mut d = doc.clone();
        // The thinner strokes in the symbols' art leave the layout of type that shows them inline.
        d.keep_inline_sizes_of(doc);
        // The art of an opacity mask that isn't linked to its object is written at its own size, a
        // graph design copy's too: the reader doesn't scale it with the layers. The layers' symbol
        // instances are written as the symbols' art, placed at the reduced scale.
        let mut masks = ChangedMasks::default();
        for n in d.layers.iter_mut().chain(d.symbols.iter_mut().map(|s| &mut s.art)) {
            unmark_design_copies(n, &mut masks);
        }
        crate::import::scale_document(&mut d, 1.0 / scale, true, true);
        // The objects as they are before baking, by the same scale as on the layers. Those in an
        // unlinked mask's art too: the writer brings that art to this scale as it writes it.
        scale_styled(&mut styled, 1.0 / scale);
        // Symbol and pattern art is placed without scaling its strokes, effects and pattern tiles, so
        // they are scaled here. Pattern art written in the pattern's space (a definition, or tiles) is
        // taken from the document at its own size ([`Writer::symbol_doc`]).
        let mut masks = ChangedMasks::default();
        for s in d.symbols.iter_mut() {
            scale_strokes(Arc::make_mut(&mut s.art), 1.0 / scale, &mut masks);
        }
        for p in d.patterns.iter_mut() {
            for a in &mut p.art {
                scale_strokes(Arc::make_mut(a), 1.0 / scale, &mut masks);
            }
        }
        d
    });
    let shaped_symbols = writer::ShapedSymbols::of(live);
    let mut file_blends = writer::FileBlends::default();
    let (mut full_size_symbols, mut full_size) = (HashSet::new(), HashMap::new());
    if scale != 1.0 {
        full_size_symbols = writer::symbols_at_full_size(doc, &shaped_symbols.bakeable().collect(), &mut file_blends);
        full_size = writer::counted_at_full_size(doc, &doc.layers, &full_size_symbols, &mut file_blends, 1.0 / scale);
    }
    // Symbols are defined at their own size, whatever the canvas.
    let symbol_doc = doc;
    let doc = reduced.as_ref().unwrap_or(doc);
    let board = doc.artboards.first().map_or(board, |a| a.rect);
    // The document is y down; art space is ruler space: y up, its origin the first artboard's
    // top-left corner.
    let to_art = Affine::new([1.0, 0.0, 0.0, -1.0, -board.x0, board.y0]);
    let origin = ruler_origin(doc, to_art);
    let mut profile_warnings = vec![];
    let profile = if o.embed_profiles { assigned_profile(doc, &mut profile_warnings) } else { None };
    let mut w = Writer::new(doc, to_art, origin);
    w.images_in_profile = profile.is_some() && doc.color_mode == vectorcraft_doc::ColorMode::Rgb;
    w.version = o.version;
    w.effect_pixels = o.effect_pixels;
    w.template_settings = eps_page.is_some();
    w.eps_page = eps_page.map(|page| page.abs());
    // On a large canvas the layers' symbol instances are written as their art.
    w.symbols_live = scale == 1.0;
    w.designs_live = designs_live && scale == 1.0;
    w.symbols_ahead = designs_live;
    w.meshes_live = scale == 1.0;
    w.canvas_scale = scale;
    w.full_size = full_size;
    w.full_size_symbols = full_size_symbols;
    w.file_blends = file_blends;
    w.unbaked_blends = unbaked_blends;
    w.unbaked_on_path = unbaked_on_path;
    w.hidden_moved = hidden_moved;
    w.marked = writer::marked_objects(source, doc);
    w.own_meshes = own_meshes;
    w.own_names = own_names;
    w.stand_ins = stand_ins.clone();
    w.instances = instances;
    w.take_baked_copies(copies);
    w.symbol_doc = symbol_doc;
    w.live = live;
    w.shaped_symbols = shaped_symbols;
    w.symbol_grids = symbol_grids;
    w.texts.set_para_styles(doc, scale);
    if w.texts.loses_para_styles() {
        w.warnings.push(writer::PARAGRAPH_STYLES.to_string());
    }
    w.max_objects = max_objects;
    (w.warped_patterns, w.distorted_tiles) = (warped_patterns, distorted_tiles);
    w.image_effects = image_effects;
    w.images_crowded = crowded;
    w.warnings.extend((incomplete || incomplete_type).then(|| writer::INCOMPLETE_EFFECTS.to_string()));
    expanded.kinds.iter().for_each(|kind| w.warn(kind));
    if type_outlined {
        w.warn(writer::TYPE);
    }
    w.expanded = expanded.contents;
    w.reserve_swatch_gradients();
    (w.applied_groups, w.defined_groups) = (applied_groups, defined_groups);
    w.styled = styled.clone();
    w.own_strokes = refused.own_strokes.clone();
    w.placed_strokes = placed_strokes;
    if scale == 1.0 {
        w.warped_art = writer::WarpedArt::of(doc, &symbol_styled, &pattern_styled, &w.warped_patterns);
        w.distorted_art = writer::WarpedArt::of_distorts(doc, &symbol_styled, &pattern_styled, &w.distorted_tiles);
    }
    (w.symbol_styled, w.pattern_styled) = (symbol_styled, pattern_styled);
    (w.unbaked_type, w.expanded_type) = (unbaked_type, expanded_type);
    w.distorted_patterns = writer::distorted_patterns(doc);
    w.panel_styles(own_styles, &refused.names, &refused.past, refused.pattern_links.as_ref().map(|plan| &plan.ids));
    weigh_warps(&mut w, unstyled_warps, unstyled_distorts);
    if keep_wraps {
        // The document before baking, which leaves the wrap objects that may be written as they are
        // unchanged. A wrap object's art style is made here as it is made when the object is written:
        // solid fills and strokes have the same style both times. On a large canvas it is that of the
        // object at the canvas's scale.
        let held = writer::wraps_held(source, &styled, &mut |n| {
            let reduced = if scale == 1.0 { None } else { w.styled.get(&n.id).cloned() };
            let n = reduced.as_deref().unwrap_or(n);
            w.object_style(n, n).is_some()
        });
        w.wraps_held = held;
    }
    w.link_type_paints(&[&writer::in_styles(&doc.char_styles, |d| &d.attrs), &writer::in_styles(&doc.para_styles, |d| &d.char_attrs)]);
    w.texts.set_char_styles(doc);
    if w.texts.loses_char_styles() {
        w.warnings.push(writer::CHARACTER_STYLES.to_string());
    }
    w.warnings.extend(w.texts.set_para_characters(doc).then(|| writer::PARAGRAPH_STYLES.to_string()));
    if scale == 1.0 {
        w.typed_patterns();
    }
    w.mask_canvas_scale = scale;
    for layer in &doc.layers {
        w.layer(layer);
    }
    w.mask_canvas_scale = 1.0;
    let retry = |held| export_held_inner(source, o, max_objects, held, eps_page, refused).map(|(out, _)| (out, false));
    // Each retry lets go of this pass's image data before it writes its own.
    if let Some(fewer) = w.image_effects_cut() {
        drop(w);
        return retry((keep_wraps, designs_live, fewer, crowded.after(image_effects, fewer, false)));
    }
    if w.designs_cut_art() {
        drop(w);
        return retry((keep_wraps, false, image_effects, crowded));
    }
    if let Some(fewer) = w.image_effects_crowd() {
        drop(w);
        return retry((keep_wraps, designs_live, fewer, crowded.after(image_effects, fewer, true)));
    }
    if w.wrapped_type_cut() {
        drop(w);
        return retry((false, designs_live, image_effects, crowded));
    }
    // The symbols no instance uses too; their art adds definitions.
    w.symbols();
    // The brushes, once the layers have said whether an object is written with one.
    let (brush_art, brush_objects) = w.brush_blocks();
    // The palette first: its gradient and pattern swatches add definitions.
    let mut palette = String::new();
    w.palette(&mut palette);
    if let Some(fewer) = w.image_effects_cut() {
        drop(w);
        return retry((keep_wraps, designs_live, fewer, crowded.after(image_effects, fewer, false)));
    }
    if w.designs_cut_art() {
        drop(w);
        return retry((keep_wraps, false, image_effects, crowded));
    }
    let fewer = w.image_effects_crowd().or_else(|| w.image_effects_crowd_panels());
    let objects = fewer.is_some() || w.image_effects_crowded > 0;
    if let Some(fewer) = fewer.or_else(|| w.image_effects_tried()) {
        drop(w);
        return retry((keep_wraps, designs_live, fewer, crowded.after(image_effects, fewer, objects)));
    }
    let whole = !w.art_left_out();
    // Styles that use patterns wait until the art and swatches have their resources.
    let (late, past) = w.patterned_panel_styles();
    let whole = whole && refused.pattern_links.as_ref().is_none_or(|plan| w.keeps_pattern_links(&plan.listed));
    let again = refused.again(whole, late, past).or_else(|| {
        if !whole || refused.pattern_links.is_some() || refused.times >= MAX_LINK_RETRIES {
            return None;
        }
        let (ids, listed) = w.plan_pattern_links()?;
        Some(Refused {
            names: refused.names.clone(),
            past: refused.past.clone(),
            times: refused.times + 1,
            pattern_links: Some(PatternLinkPlan { ids, listed }),
            own_strokes: refused.own_strokes.clone(),
        })
    });
    if let Some(refused) = again {
        let held = (keep_wraps, designs_live, image_effects, crowded);
        let (mut out, again_whole) = export_held_inner(source, o, max_objects, held, eps_page, &refused)?;
        if again_whole {
            // Why the styles refused are left out. Without the links to styles past the list, what is
            // written again gives its own reasons.
            for limit in writer::SAVE_LIMITS {
                if whole && w.warnings.iter().any(|x| x == limit) && !out.warnings.iter().any(|x| x == limit) {
                    out.warnings.push(limit.to_string());
                }
            }
            return Ok((out, true));
        }
    }
    w.warn_warped_patterns();
    // Once every definition is written: their opacity masks' art keeps links too.
    w.lost_links(links);
    let library = w.variable_library() + &w.asset_collection() + &w.constraint_data();
    w.lost_type_options();
    let first = to_art.transform_rect_bbox(board);
    let symbols = doc.symbol_boxes();
    let art = match eps_page {
        // The reader aligns the private bounding box with the actual printed EPS page.
        Some(page) => (to_art * Affine::scale(1.0 / scale)).transform_rect_bbox(page.abs()),
        None => doc
            .layers
            .iter()
            .filter(|l| l.visible)
            .filter_map(|l| l.visual_bounds_with(&symbols))
            .map(|b| to_art.transform_rect_bbox(b))
            .filter(|b| b.is_finite())
            .reduce(|a, b| a.union(b))
            .unwrap_or(first),
    };
    let header = header(doc, o, &w, art, first, origin, scale);
    let mut s = header.clone();
    s.push_str("%%BeginProlog\n%%EndProlog\n%%BeginSetup\n");
    w.definitions(&mut s);
    s.push_str(&brush_art);
    w.symbol_definitions(&mut s);
    s.push_str(&brush_objects);
    w.art_styles(&mut s);
    s.push_str(&palette);
    w.art_style_list(&mut s);
    w.symbol_list(&mut s);
    if o.version == AiVersion::V14 && doc.artboards.iter().enumerate().any(|(i, ab)| ab.name != format!("Artboard {}", i + 1)) {
        w.warnings.push(ARTBOARD_NAMES_14.into());
    }
    w.warnings.extend(profile_warnings);
    if let (_, Some(warning)) = raster_colors(doc) {
        w.warnings.push(warning.into());
    }
    if doc.raster_ppi().fract() != 0.0 {
        w.warnings.push(RASTER_WHOLE_PPI.into());
    }
    document_data(&mut s, doc, to_art, origin, &library, o.version, profile.as_deref());
    if !w.texts.is_empty() {
        s.push_str(&w.texts.section(doc));
    }
    s.push_str("%%EndSetup\n");
    let end = "%%PageTrailer\ngsave annotatepage grestore showpage\n%%Trailer\n%%EOF\n".to_string();
    let program = Program { text: vec![s, w.body, end], payloads: w.payloads };
    // Lines end in CR LF, as in the program.
    Ok((Written { program, header: header.replace('\n', "\r\n").into_bytes(), warnings: w.warnings }, whole))
}

/// `doc` with its geometry effects and group paint baked ([`vectorcraft_effects::bake_document`]),
/// in its symbols' art, its patterns' tile art (which instances and pattern fills are written as)
/// and its opacity masks' art too ([`baked_masks`]); `None` when nothing changes. The fills, strokes
/// and effects of layers and groups are baked without their template sublayers
/// ([`Document::without_template_sublayers`]), as the file's pages draw them, and the template
/// sublayers are kept as the effects show them on the canvas, with the layers and groups in them baked
/// the same way ([`with_outer_template_sublayers`]). Those that an effect joins into one shape with the
/// other art, and those in a blend, envelope or repeat that stays live, are left out. The template
/// sublayers of symbols are put back by the places of the symbols, so `doc` has the copies of symbols
/// that the pages show ([`Document::with_read_symbols_apart`]). `moved` gets the containers in the result
/// that [`note_moved_from_hidden`] finds.
fn baked(doc: &Document, moved: &mut HashSet<NodeId>) -> Option<Document> {
    let Cow::Owned(printed) = doc.without_template_sublayers() else { return baked_whole(doc, moved) };
    let mut in_full = HashSet::new();
    let mut full = baked_whole(doc, &mut in_full)?;
    // Each copy holds the template sublayers that the one before it leaves out.
    let mut copies = vec![printed];
    while let Some(next) = copies.last().and_then(|copy| with_outer_template_sublayers(copy, doc)) {
        copies.push(next);
    }
    for copy in copies.into_iter().rev() {
        let mut in_copy = HashSet::new();
        let copy = baked_whole(&copy, &mut in_copy).unwrap_or(copy);
        // The objects of the copy take the place of those of `full`.
        let mut seen = HashSet::new();
        copy.art_roots().for_each(|n| forget_objects(n, &mut seen, &mut in_full));
        in_full.extend(in_copy);
        full = with_template_sublayers(full, copy, doc);
    }
    moved.extend(in_full);
    Some(full)
}

/// Take the ids of the objects in `n`, those in opacity masks included, out of `ids`, but for its emptied
/// template layers ([`Templates::emptied`]), whose art comes from elsewhere. `seen` holds the art of the
/// masks looked at so far, by its address.
fn forget_objects(n: &Node, seen: &mut HashSet<*const Node>, ids: &mut HashSet<NodeId>) {
    if ids.is_empty() || Templates::emptied(n) {
        return;
    }
    ids.remove(&n.id);
    if let Some(mask) = n.extras().mask.as_ref()
        && seen.insert(Arc::as_ptr(&mask.art))
    {
        forget_objects(&mask.art, seen, ids);
    }
    n.children().into_iter().flatten().for_each(|c| forget_objects(c, seen, ids));
}

/// `copy`, which is `doc` with some of its template sublayers emptied, with the art of these layers
/// back, but for the template sublayers in them that a fill, stroke or effect inside them reads; `None`
/// when they hold none of those. A layer inside an object with an effect gets all its art back: the
/// box of that art can decide where the effect puts it.
fn with_outer_template_sublayers(copy: &Document, doc: &Document) -> Option<Document> {
    // `placed`: an effect of an object that holds `whole` can move it.
    fn filled(copy: &Arc<Node>, whole: &Arc<Node>, placed: bool, nested: &mut bool) -> Option<Arc<Node>> {
        if Arc::ptr_eq(copy, whole) {
            return None;
        }
        if Templates::emptied(copy) && !Templates::keeps_art(copy, whole) {
            let mut layer = whole.clone();
            if !placed {
                Document::empty_template_sublayers(std::slice::from_mut(&mut layer));
            }
            *nested |= !Arc::ptr_eq(&layer, whole);
            return Some(layer);
        }
        let placed = placed || whole.appearance.effects.iter().any(|e| e.visible);
        let mut new = Node::clone(copy);
        for (c, whole) in new.children_mut()?.iter_mut().zip(whole.children()?) {
            if let Some(layer) = filled(c, whole, placed, nested) {
                *c = layer;
            }
        }
        Some(Arc::new(new))
    }
    let (mut next, mut nested) = (copy.clone(), false);
    for (root, whole) in next.art_roots_mut().zip(doc.art_roots()) {
        if let Some(new) = filled(root, whole, false, &mut nested) {
            *root = new;
        }
    }
    nested.then_some(next)
}

/// [`baked`], with what a layer's own fills, strokes and effects make of its template sublayers.
fn baked_whole(doc: &Document, moved: &mut HashSet<NodeId>) -> Option<Document> {
    vectorcraft_effects::bake_copies_again();
    let art = baked_art(doc, moved);
    baked_masks(art.as_ref().unwrap_or(doc), true, moved).or(art)
}

/// The template layers of an art tree before and after its baking, to put back into the tree baked
/// without their art.
struct Templates<'a> {
    /// The document that gives new ids.
    doc: &'a mut Document,
    /// The template layers by id.
    layers: HashMap<NodeId, Arc<Node>>,
    /// The ids in use.
    seen: HashSet<NodeId>,
}

impl Templates<'_> {
    /// Is `n` a template layer without art, as [`Document::without_template_sublayers`] leaves one:
    /// hidden and empty, or, in the art of a symbol with 9-slice guides, with a guide path alone?
    fn emptied(n: &Node) -> bool {
        n.is_template()
            && match n.children().map_or(&[][..], Vec::as_slice) {
                [] => !n.visible,
                [only] => only.is_guide() && !only.is_ruler_guide(),
                _ => false,
            }
    }

    /// Does `copy` still hold the art of `whole`, the layer it is a copy of, but for the opacity masks
    /// in it? A layer that was hidden and empty, or held one guide path, passes for an emptied one
    /// ([`Self::emptied`]). The guide path of an emptied layer has the id of an object of `whole` that
    /// is not the only guide path there.
    fn keeps_art(copy: &Node, whole: &Node) -> bool {
        let (held, art) = (copy.children().map_or(&[][..], Vec::as_slice), whole.children().map_or(&[][..], Vec::as_slice));
        let same = |(a, b): (&Arc<Node>, &Arc<Node>)| a.id == b.id && a.is_guide() == b.is_guide();
        copy.visible == whole.visible && held.len() == art.len() && held.iter().zip(art).all(same)
    }

    /// Keep the template layers in `n`, also inside others, that have an id under `end`: baking
    /// gives the copies an effect makes ids from there on. The steps of a blend can share the id 0,
    /// which names none of them.
    fn find(&mut self, n: &Arc<Node>, end: u64) {
        if n.is_template() && n.id != NodeId(0) && n.id.0 < end {
            self.layers.entry(n.id).or_insert_with(|| Self::without_template_copies(n, end).unwrap_or_else(|| n.clone()));
        }
        if let NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } | NodeKind::Intertwine { children } = &n.kind {
            for c in children {
                self.find(c, end);
            }
        }
    }

    /// Remove copied template layers from the kept subtree, cloning only changed containers.
    fn without_template_copies(n: &Node, end: u64) -> Option<Arc<Node>> {
        let (NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } | NodeKind::Intertwine { children }) = &n.kind else {
            return None;
        };
        let mut held = None;
        for (i, c) in children.iter().enumerate() {
            if c.is_template() && c.id != NodeId(0) && c.id.0 >= end {
                held.get_or_insert_with(|| children[..i].to_vec());
            } else if let Some(new) = Self::without_template_copies(c, end) {
                held.get_or_insert_with(|| children[..i].to_vec()).push(new);
            } else if let Some(held) = &mut held {
                held.push(c.clone());
            }
        }
        let held = held?;
        let mut new = n.clone();
        *new.children_mut()? = held;
        Some(Arc::new(new))
    }

    /// Note the ids in `n`, other than those of its emptied template layers.
    fn note_ids(&mut self, n: &Node) {
        if Self::emptied(n) {
            return;
        }
        self.seen.insert(n.id);
        for c in n.children().into_iter().flatten() {
            self.note_ids(c);
        }
    }

    /// `n` with each emptied template layer in it replaced by the layer kept under its id, and
    /// without the others; `None` when it holds none. Another template layer keeps its art, which
    /// can hold emptied ones. Those in a live blend, envelope or repeat stay empty: with their art,
    /// the object would place its steps and copies otherwise than the pages do.
    fn put_back(&mut self, n: &Node) -> Option<Arc<Node>> {
        let (NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } | NodeKind::Intertwine { children }) = &n.kind else {
            return None;
        };
        let mut any = false;
        let mut held = Vec::with_capacity(children.len());
        for c in children {
            if Self::emptied(c) {
                any = true;
                if let Some(mut layer) = self.layers.remove(&c.id) {
                    vectorcraft_effects::fresh_ids(self.doc, Arc::make_mut(&mut layer), &mut self.seen);
                    held.push(layer);
                }
            } else if let Some(new) = self.put_back(c) {
                any = true;
                held.push(new);
            } else {
                held.push(c.clone());
            }
        }
        if !any {
            return None;
        }
        let mut new = n.clone();
        if let Some(children) = new.children_mut() {
            *children = held;
        }
        Some(Arc::new(new))
    }
}

/// `printed`, which is `doc` without the art of its template sublayers, baked, with the template
/// sublayers of `full`, which is `doc` baked with their art, in their places. Of the copies that an
/// effect makes of a template layer none is kept, only the original
/// ([`vectorcraft_doc::NodeExtras::effect_copy`]).
fn with_template_sublayers(mut full: Document, mut printed: Document, doc: &Document) -> Document {
    // The template sublayers left out of a symbol's art count in the size that type gives the symbol.
    full.keep_inline_sizes_of(doc);
    // `full` has the resources of all the placed art; the art of `printed` can add images.
    for (key, image) in std::mem::take(&mut printed.images) {
        full.images.entry(key).or_insert(image);
    }
    full.raise_next_id(printed.peek_next_id());
    let end = doc.peek_next_id();
    let put = |full: &mut Document, from: &[Arc<Node>], to: &mut [Arc<Node>]| {
        let mut templates = Templates { doc: full, layers: HashMap::new(), seen: HashSet::new() };
        from.iter().for_each(|n| templates.find(n, end));
        if templates.layers.is_empty() {
            return;
        }
        to.iter().for_each(|n| templates.note_ids(n));
        for n in to {
            if let Some(new) = templates.put_back(n) {
                *n = new;
            }
        }
    };
    let from = std::mem::take(&mut full.layers);
    let mut to = std::mem::take(&mut printed.layers);
    put(&mut full, &from, &mut to);
    full.layers = to;
    // The symbols and patterns of placed art come after the document's own.
    for (i, symbol) in printed.symbols.iter_mut().enumerate().take(doc.symbols.len()) {
        let Some(from) = full.symbols.get(i).map(|s| s.art.clone()) else { break };
        put(&mut full, std::slice::from_ref(&from), std::slice::from_mut(&mut symbol.art));
        if let Some(s) = full.symbols.get_mut(i) {
            s.art = symbol.art.clone();
        }
    }
    for (i, pattern) in printed.patterns.iter_mut().enumerate().take(doc.patterns.len()) {
        let Some(from) = full.patterns.get(i).map(|p| p.art.clone()) else { break };
        put(&mut full, &from, &mut pattern.art);
        if let Some(p) = full.patterns.get_mut(i) {
            p.art = std::mem::take(&mut pattern.art);
        }
    }
    full
}

/// Where the hidden members of a group, layer or compound shape that draws other art in place of its
/// members ([`vectorcraft_effects::remakes_members`]) are in the list [`hidden_members`] makes.
struct HiddenMembers {
    /// Those below its first shown member.
    below: std::ops::Range<usize>,
    /// The others.
    above: std::ops::Range<usize>,
    /// The container has Crop Marks around its whole art, which baking makes a group of it and its
    /// marks for. Marks that its copies carry are in the copies.
    marked: bool,
}

/// Room for a definition's art wherever it is: [`hidden_in`]'s `room` in symbols and masks.
const ANYWHERE: Rect = Rect::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::INFINITY);

/// May hidden member `n` be kept in the art of a symbol, or of a pattern with the tile `room`, without
/// a change to how the symbol's instances and the pattern's fills are written: is it paths, compound
/// paths and groups of them within `room`, painted with colors and plain lines, without effects,
/// opacity masks, clipping, live corners and brushes?
fn fits_definition(n: &Node, room: Rect) -> bool {
    let plain = |i: &AppearanceItem| {
        i.effects().is_empty()
            && match i {
                AppearanceItem::Fill(f) => matches!(f.paint, Paint::Solid { .. } | Paint::None),
                AppearanceItem::Stroke(s) => s.paint.is_none() || (matches!(s.paint, Paint::Solid { .. }) && crate::ai_ops::plain_stroke(s)),
            }
    };
    let shape = match n.kind {
        NodeKind::Path { .. } | NodeKind::Compound { .. } => n.visual_bounds().is_none_or(|b| room.contains_rect(b)),
        NodeKind::Group { clip: false, .. } => !n.is_compound_shape() && n.appearance.items.is_empty() && n.extras().graph.is_none(),
        _ => false,
    };
    shape
        && n.appearance.effects.is_empty()
        && n.appearance.items.iter().all(plain)
        && n.extras().mask.is_none()
        && !writer::redrawn(n)
        && n.children().is_none_or(|c| c.iter().all(|c| fits_definition(c, room)))
}

/// The hidden members of `n`, a member of a container that draws other art in place of its members:
/// `n` itself when it is hidden, else a hidden copy of the group or layer `n` that holds only
/// the hidden ones in it, with its name, lock, transparency, opacity mask and clipping path, without
/// its effects, fills and strokes. The copies have new ids, which `doc` gives. `None` when `n` holds
/// none. In the art of a symbol or a pattern, which `room` is given for, those that don't fit it
/// ([`fits_definition`]), and those in clipping groups and groups with opacity masks, are left out.
/// Ruler guides stay in their layer, and template layers have rules of their own
/// ([`with_template_sublayers`]).
fn hidden_in(n: &Arc<Node>, doc: &mut Document, room: Option<Rect>) -> Option<Arc<Node>> {
    if n.is_ruler_guide() || n.is_template() {
        return None;
    }
    if !n.visible {
        return room.is_none_or(|r| fits_definition(n, r)).then(|| n.clone());
    }
    if !matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) || room.is_some() && (n.clips() || n.extras().mask.is_some()) {
        return None;
    }
    let members = n.children_over_clipping_path().skip(usize::from(n.clips()));
    let hidden: Vec<Arc<Node>> = members.filter_map(|c| hidden_in(c, doc, room)).collect();
    if hidden.is_empty() {
        return None;
    }
    let mut held: Vec<Arc<Node>> = n.clipping_path().cloned().into_iter().collect();
    for c in &mut held {
        let mut seen = HashSet::new();
        c.walk(&mut |c| {
            seen.insert(c.id);
        });
        vectorcraft_effects::fresh_ids(doc, Arc::make_mut(c), &mut seen);
    }
    held.extend(hidden);
    let mut copy = (**n).clone();
    (copy.id, copy.visible, copy.appearance) = (doc.alloc_id(), false, Default::default());
    {
        let mut extras = copy.extras_mut();
        extras.graph = None;
        extras.graphic_style = None;
        extras.compound_shape = false;
    }
    *copy.children_mut()? = held;
    Some(Arc::new(copy))
}

/// Note the hidden members that baking `n`, or a group or layer in it, loses: those of each container
/// that draws other art in place of its members ([`vectorcraft_effects::remakes_members`]), at any
/// depth of the groups and layers shown in it ([`hidden_in`]). They are added to `lost`, in order, and
/// `held` has their places by the container's id. What a hidden member holds is not looked into.
/// `room`: [`hidden_in`]'s, for the art of a symbol or a pattern.
fn hidden_members(n: &Node, doc: &mut Document, room: Option<Rect>, lost: &mut Vec<Arc<Node>>, held: &mut HashMap<NodeId, HiddenMembers>) {
    let (NodeKind::Layer { children, .. } | NodeKind::Group { children, .. }) = &n.kind else { return };
    if room.is_some() && n.clips() {
        return;
    }
    if !vectorcraft_effects::remakes_members(Some(&*doc), n) {
        children.iter().for_each(|c| hidden_members(c, doc, room, lost, held));
        return;
    }
    let shown = children.iter().position(|c| c.visible && !c.is_ruler_guide()).unwrap_or(children.len());
    let (below, above) = children.split_at(shown);
    let start = lost.len();
    lost.extend(below.iter().filter_map(|c| hidden_in(c, doc, room)));
    let middle = lost.len();
    lost.extend(above.iter().filter_map(|c| hidden_in(c, doc, room)));
    if lost.len() > start {
        let marked = vectorcraft_effects::has_outer_crop_marks(n);
        held.insert(n.id, HiddenMembers { below: start..middle, above: middle..lost.len(), marked });
    }
}

/// How many visible effects of `n` move or reshape the art of its members when it is baked: geometry
/// effects, 3D effects, Vector Halftones and Vector Bevels.
fn moving_effects(n: &Node) -> usize {
    use vectorcraft_effects::{VECTOR_BEVEL, addons::halftone::HALFTONE, is_geometry, is_three_d};
    let moves = |id: &str| is_geometry(id) || is_three_d(id) || id == HALFTONE || id == VECTOR_BEVEL;
    n.appearance.effects.iter().filter(|e| e.visible && moves(&e.id)).count()
}

/// Add to `moved` the containers in `n`, by id, whose hidden members [`with_hidden_members`] keeps without
/// an effect that moved or reshaped their other members ([`moving_effects`]: one of the container, of a
/// group or layer around it, or of one in it around the hidden member), or that [`hidden_in`] leaves out
/// of a symbol's or a pattern's art. `made` is what baking made of `n`, before the hidden members are put
/// back. An effect that it left on its container moved nothing: a 3D effect stays on art that it can't
/// take, and on art past its limits. `doc` has the symbols. `room`: [`hidden_in`]'s. Opacity masks are not
/// looked into, as their art is baked on its own.
fn note_moved_from_hidden(n: &Node, made: &Node, doc: &Document, room: Option<Rect>, moved: &mut HashSet<NodeId>) {
    // Most art has no hidden objects.
    let mut hidden = false;
    n.walk(&mut |c| hidden |= !c.visible);
    if !hidden {
        return;
    }
    let mut left = HashMap::new();
    made.walk(&mut |c| {
        left.insert(c.id, c);
    });
    MovedFromHidden { doc, room, left, moved }.look_in(n, false, None);
}

/// What [`note_moved_from_hidden`] looks for the containers with.
struct MovedFromHidden<'a> {
    doc: &'a Document,
    room: Option<Rect>,
    /// The objects in the baked tree, by id.
    left: HashMap<NodeId, &'a Node>,
    /// The containers found.
    moved: &'a mut HashSet<NodeId>,
}

impl MovedFromHidden<'_> {
    /// How many of its [`moving_effects`] container `n` still has in the baked tree: on the object beside its
    /// Crop Marks where they are drawn.
    fn still_on(&self, n: &Node) -> usize {
        let Some(&made) = self.left.get(&n.id) else { return 0 };
        let marked = object_and_marks(made, vectorcraft_effects::has_outer_crop_marks(n));
        moving_effects(marked.map_or(made, |[object, _]| object))
    }

    /// `apart`: a hidden member here is without an effect that moved the other art, or is left out of a
    /// definition. `cut`: the container that draws other art in place of `n`, a member of it.
    fn look_in(&mut self, n: &Node, mut apart: bool, mut cut: Option<NodeId>) {
        // The template layers in such a container have rules of their own.
        if n.is_ruler_guide() || (cut.is_some() && n.is_template()) {
            return;
        }
        if !n.visible
            && let Some(container) = cut.take()
        {
            if !self.left.contains_key(&n.id) {
                if apart || self.room.is_some_and(|r| !fits_definition(n, r)) {
                    self.moved.insert(container);
                }
                // It is baked on its own.
                return;
            }
            // It is still in its place, where the hidden members that effects in it leave out are not put back.
            apart = true;
        }
        let (NodeKind::Layer { children, .. } | NodeKind::Group { children, .. }) = &n.kind else { return };
        // The hidden copy of a group in the container has none of the group's effects.
        let still = if cut.is_some() { 0 } else { self.still_on(n) };
        apart |= moving_effects(n) > still;
        apart |= self.room.is_some() && (n.clips() || (cut.is_some() && n.extras().mask.is_some()));
        if cut.is_none() && vectorcraft_effects::remakes_members(Some(self.doc), n) {
            cut = Some(n.id);
        }
        children.iter().for_each(|c| self.look_in(c, apart, cut));
    }
}

/// `n`, one of the hidden members that [`hidden_in`] gives, without those in `kept`, the ids that
/// baking left in their container: `None` when they are all kept.
fn without_kept(n: &Arc<Node>, kept: &HashSet<NodeId>) -> Option<Arc<Node>> {
    if kept.contains(&n.id) {
        return None;
    }
    let (NodeKind::Layer { children, .. } | NodeKind::Group { children, .. }) = &n.kind else { return Some(n.clone()) };
    let clip = usize::from(n.clips());
    let left: Vec<Arc<Node>> = children.iter().filter_map(|c| without_kept(c, kept)).collect();
    if left.len() == children.len() {
        // A copy of its own only when a member in it left one out.
        if left.iter().zip(children).all(|(a, b)| Arc::ptr_eq(a, b)) {
            return Some(n.clone());
        }
    } else if left.len() <= clip {
        return None;
    }
    let mut new = (**n).clone();
    *new.children_mut()? = left;
    Some(Arc::new(new))
}

/// `n`, a hidden member of a layer that baked to a group (Vector Halftone makes one of its dots), with
/// each layer in it as a group, also those in groups, as Crop Marks put them. Template layers stay
/// layers: a group would print, and [`Templates`] finds the emptied ones by their setting to put their
/// art back.
fn hidden_sublayer_as_group(mut n: Arc<Node>) -> Arc<Node> {
    if n.is_template() || !matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. }) {
        return n;
    }
    let node = Arc::make_mut(&mut n);
    if let NodeKind::Layer { children, clip, .. } | NodeKind::Group { children, clip } = &mut node.kind {
        let children = std::mem::take(children).into_iter().map(hidden_sublayer_as_group).collect();
        node.kind = NodeKind::Group { children, clip: *clip };
    }
    n
}

/// The object and its marks in `made`, which baking made of an object. `marked`: its Crop Marks go around its
/// whole art ([`vectorcraft_effects::has_outer_crop_marks`]), so that they are beside it there.
fn object_and_marks(made: &Node, marked: bool) -> Option<[&Arc<Node>; 2]> {
    let [object, marks] = made.children().filter(|_| marked)?.as_slice() else { return None };
    Some([object, marks])
}

/// `n`, as baking left it, with the hidden members of the containers in `held` ([`hidden_members`])
/// from `lost` in them again: beside the art drawn in place of the members, below it or above it as they
/// were about the first shown member, all of them above a clipping path, and below a layer's ruler guides.
/// With Crop Marks, they go in the object beside its marks. Members that baking kept (the container's
/// art was past the operation's budget, or its 3D effect can't take it) are not added again. The
/// sublayers added to a layer that baked to a group become groups ([`hidden_sublayer_as_group`]).
/// `None` when nothing in `n` changes.
fn with_hidden_members(n: &Node, held: &mut HashMap<NodeId, HiddenMembers>, lost: &[Arc<Node>]) -> Option<Arc<Node>> {
    if held.is_empty() {
        return None;
    }
    let (NodeKind::Layer { children, .. } | NodeKind::Group { children, .. }) = &n.kind else { return None };
    let members = if let Some(mut h) = held.remove(&n.id) {
        if let Some([object, marks]) = object_and_marks(n, h.marked) {
            h.marked = false;
            let object = with_hidden_members(object, &mut HashMap::from([(object.id, h)]), lost)?;
            let mut new = n.clone();
            *new.children_mut()? = vec![object, marks.clone()];
            return Some(Arc::new(new));
        }
        let mut kept = HashSet::new();
        n.walk(&mut |c| {
            kept.insert(c.id);
        });
        let from = |r: std::ops::Range<usize>| -> Vec<Arc<Node>> {
            lost.get(r)
                .unwrap_or_default()
                .iter()
                .filter_map(|c| without_kept(c, &kept))
                .map(|c| if n.is_layer() { c } else { hidden_sublayer_as_group(c) })
                .collect()
        };
        let end = Node::guide_run_start(children);
        let at = if n.clips() { end } else { 0 };
        let mut members = children.clone();
        members.splice(end..end, from(h.above));
        members.splice(at..at, from(h.below));
        members
    } else {
        let new: Vec<Option<Arc<Node>>> = children.iter().map(|c| with_hidden_members(c, held, lost)).collect();
        if new.iter().all(Option::is_none) {
            return None;
        }
        children.iter().zip(new).map(|(c, new)| new.unwrap_or_else(|| c.clone())).collect()
    };
    let mut new = n.clone();
    *new.children_mut()? = members;
    Some(Arc::new(new))
}

/// [`vectorcraft_effects::bake_document`], keeping the hidden members that a container leaves out of the
/// art it draws in place of its members ([`with_hidden_members`]). They are baked too, all of them
/// together as the layers of a copy of the document, and then the hidden members left out of those, at
/// most `rounds` rounds. Those nested deeper are kept as they are. `rooms`: for each layer that holds
/// a symbol's or a pattern's art, the room for it ([`hidden_in`]); empty when none does. `moved` gets the
/// containers that [`note_moved_from_hidden`] finds.
fn bake_keeping_hidden(doc: &Document, rooms: &[Option<Rect>], rounds: u32, moved: &mut HashSet<NodeId>) -> Option<Document> {
    let mut baked = vectorcraft_effects::bake_document(doc)?;
    for (i, (layer, made)) in doc.layers.iter().zip(&baked.layers).enumerate() {
        note_moved_from_hidden(layer, made, &baked, rooms.get(i).copied().flatten(), moved);
    }
    let mut lost = vec![];
    let mut lost_rooms = vec![];
    let mut held: Vec<HashMap<NodeId, HiddenMembers>> = vec![];
    for (i, layer) in doc.layers.iter().enumerate() {
        let mut in_layer = HashMap::new();
        let room = rooms.get(i).copied().flatten();
        hidden_members(layer, &mut baked, room, &mut lost, &mut in_layer);
        lost_rooms.resize(lost.len(), room);
        held.push(in_layer);
    }
    if lost.is_empty() {
        return Some(baked);
    }
    if rounds > 0 {
        let mut copy = baked.clone();
        copy.layers = std::mem::take(&mut lost);
        let next = {
            let _reads = copy.use_prepared_placed_reads();
            bake_keeping_hidden(&copy, &lost_rooms, rounds - 1, moved)
        };
        lost = match next {
            // The copy keeps what baking adds to the document, and the ids it gave.
            Some(mut next) => {
                let members = std::mem::replace(&mut next.layers, std::mem::take(&mut baked.layers));
                baked = next;
                members
            }
            None => copy.layers,
        };
    }
    for (layer, held) in baked.layers.iter_mut().zip(&mut held) {
        if let Some(n) = with_hidden_members(layer, held, &lost) {
            *layer = n;
        }
    }
    Some(baked)
}

/// The envelopes, blends and repeats of a document that baking replaces by the art they draw, as
/// their contents have effects to bake.
#[derive(Default)]
struct ExpandedLive {
    /// The warnings for them, by kind.
    kinds: Vec<&'static str>,
    /// The ids of the objects in them.
    contents: HashSet<NodeId>,
}

impl ExpandedLive {
    /// Those of `doc`, which bakes to `baked`.
    fn of(doc: &Document, baked: &Document) -> Self {
        // `seen`: the art of the masks looked at so far, by its address, with `inside`.
        fn walk(n: &Node, live: &HashMap<NodeId, bool>, inside: bool, seen: &mut HashSet<(*const Node, bool)>, out: &mut ExpandedLive) {
            if let Some(mask) = n.extras().mask.as_deref()
                && seen.insert((Arc::as_ptr(&mask.art), inside))
            {
                if inside {
                    out.contents.insert(mask.art.id);
                }
                walk(&mask.art, live, inside, seen, out);
            }
            let Some(children) = n.children() else { return };
            let kind = match n.kind {
                NodeKind::Envelope { .. } => Some(writer::ENVELOPES),
                NodeKind::Blend { .. } => Some(writer::BLENDS),
                NodeKind::Repeat(_) => Some(writer::LIVE),
                _ => None,
            };
            let inside = inside || (kind.is_some() && live.get(&n.id) == Some(&false) && children.iter().any(|c| vectorcraft_effects::needs_bake(c)));
            if let Some(kind) = kind.filter(|kind| inside && !out.kinds.contains(kind)) {
                out.kinds.push(kind);
            }
            for c in children {
                if inside {
                    out.contents.insert(c.id);
                }
                walk(c, live, inside, seen, out);
            }
        }
        // Whether the object with each id is live. Copies that live objects make share the id 0.
        let (mut live, mut seen) = (HashMap::new(), HashSet::new());
        for root in baked.art_roots() {
            vectorcraft_doc::swatches::walk_with_masks_once(root, &mut seen, &mut |n| {
                live.insert(n.id, vectorcraft_doc::live::is_live(n));
            });
        }
        live.remove(&NodeId(0));
        let (mut out, mut seen) = (Self::default(), HashSet::new());
        doc.art_roots().for_each(|n| walk(n, &live, false, &mut seen, &mut out));
        out
    }
}

/// Bakes `n` as in [`bake_keeping_hidden`]. The document holds `n` as its sole layer while it is baked.
/// `rounds` is the maximum number of additional rounds for baking the hidden members that it leaves out.
/// `moved` gets the containers that [`note_moved_from_hidden`] finds.
fn bake_art_keeping_hidden(doc: &mut Document, n: &Arc<Node>, rounds: u32, moved: &mut HashSet<NodeId>) -> Option<Arc<Node>> {
    let layers = std::mem::replace(&mut doc.layers, vec![n.clone()]);
    let baked = vectorcraft_effects::bake_art(doc, n);
    doc.layers = layers;
    let baked = baked?;
    note_moved_from_hidden(n, &baked, doc, None, moved);
    let mut lost = vec![];
    let mut held = HashMap::new();
    hidden_members(n, doc, None, &mut lost, &mut held);
    if rounds > 0 && !lost.is_empty() {
        let group = Arc::new(Node::group(NodeId(0), lost.clone()));
        if let Some(baked) = bake_art_keeping_hidden(doc, &group, rounds - 1, moved)
            && let Some(children) = baked.children()
            && children.len() == lost.len()
        {
            lost.clone_from(children);
        }
    }
    Some(with_hidden_members(&baked, &mut held, &lost).unwrap_or_else(|| Arc::new(baked)))
}

/// [`baked_whole`] for the layers, symbols and patterns, leaving opacity masks' art as it is.
fn baked_art(doc: &Document, moved: &mut HashSet<NodeId>) -> Option<Document> {
    let baked = bake_keeping_hidden(doc, &[], writer::MAX_NEST, moved);
    let d = baked.as_ref().unwrap_or(doc);
    let needs = vectorcraft_effects::needs_bake;
    if !d.symbols.iter().any(|s| needs(&s.art)) && !d.patterns.iter().any(|p| p.art.iter().any(|a| needs(a))) {
        return baked;
    }
    // The symbols' art, then each pattern's art, baked as the layers of a copy of the document.
    let mut art = d.clone();
    let symbols = d.symbols.iter().map(|s| Arc::new(Node::group(vectorcraft_doc::NodeId(0), vec![s.art.clone()])));
    let patterns = d.patterns.iter().map(|p| Arc::new(Node::group(vectorcraft_doc::NodeId(0), p.art.clone())));
    art.layers = symbols.chain(patterns).collect();
    let rooms: Vec<Option<Rect>> = d.symbols.iter().map(|_| Some(ANYWHERE)).chain(d.patterns.iter().map(|p| Some(p.tile))).collect();
    // The copy keeps what baking adds to the document (the images color adjustments make).
    let Some(mut out) = ({
        let _reads = art.use_prepared_placed_reads();
        bake_keeping_hidden(&art, &rooms, writer::MAX_NEST, moved)
    }) else {
        return baked;
    };
    // Type that shows a symbol inline keeps the layout it has with the art that is not baked.
    out.keep_inline_sizes_of(d);
    let layers = std::mem::replace(&mut out.layers, d.layers.clone());
    let mut members = layers.iter().map(|l| l.children().cloned().unwrap_or_default());
    for s in out.symbols.iter_mut() {
        if let Some(a) = members.next().and_then(|m| m.first().cloned()) {
            s.art = a;
        }
    }
    for p in out.patterns.iter_mut() {
        if let Some(m) = members.next() {
            p.art = m;
        }
    }
    Some(out)
}

/// `doc` with the art of the opacity masks in its layers' art, and with `definitions` in its
/// symbols' and patterns' art, baked as [`baked_art`] bakes the layers. Each round bakes the art of
/// the outermost masks whose art needs it, and the next round the masks inside that art, at most
/// [`writer::MAX_NEST`] rounds (the writer leaves masks nested deeper out). Baked art keeps its id,
/// by which the writer finds the art as it was before baking ([`writer::styled_objects`]). The objects
/// of the layers that share a mask share its baked art, and so do those of the symbols and patterns.
/// `None` when no mask's art needs baking.
fn baked_masks(doc: &Document, definitions: bool, moved: &mut HashSet<NodeId>) -> Option<Document> {
    let mut out: Option<Document> = None;
    // The masks' art baked so far, by id: it isn't baked again.
    let mut done = HashSet::new();
    for _ in 0..writer::MAX_NEST {
        let d = out.as_ref().unwrap_or(doc);
        let defined = d.symbols.iter().map(|s| &s.art).chain(d.patterns.iter().flat_map(|p| p.art.iter()));
        let (mut arts, mut seen) = (vec![], HashSet::new());
        d.layers.iter().for_each(|n| mask_arts(n, &done, &mut seen, &mut arts));
        let on_layers = arts.len();
        let mut rooms = vec![None; on_layers];
        // The masks' art in symbols and patterns is part of their definitions. It is baked in other room
        // than the layers' art, so a mask that both have is baked for each.
        seen.clear();
        defined.filter(|_| definitions).for_each(|n| mask_arts(n, &done, &mut seen, &mut arts));
        rooms.resize(arts.len(), Some(ANYWHERE));
        if arts.is_empty() {
            break;
        }
        // Each art baked as a layer of a copy of the document, as [`baked_art`] bakes symbols.
        let mut copy = d.clone();
        copy.layers = arts.iter().map(|a| Arc::new(Node::group(vectorcraft_doc::NodeId(0), vec![a.clone()]))).collect();
        let Some(mut next) = ({
            let _reads = copy.use_prepared_placed_reads();
            bake_keeping_hidden(&copy, &rooms, writer::MAX_NEST, moved)
        }) else {
            break;
        };
        let layers = std::mem::replace(&mut next.layers, d.layers.clone());
        let mut baked = arts.iter().map(Arc::as_ptr).zip(layers.iter().map(|l| l.children().and_then(|c| c.first().cloned())));
        let mut of_layers = BakedMasks { done: &done, baked: baked.by_ref().take(on_layers).collect(), known: HashMap::new() };
        for (was, l) in d.layers.iter().zip(next.layers.iter_mut()) {
            of_layers.put_in(was, l);
        }
        if definitions {
            let mut of_definitions = BakedMasks { done: &done, baked: baked.collect(), known: HashMap::new() };
            for (was, s) in d.symbols.iter().zip(next.symbols.iter_mut()) {
                of_definitions.put_in(&was.art, &mut s.art);
            }
            for (was, p) in d.patterns.iter().zip(next.patterns.iter_mut()) {
                for (was, a) in was.art.iter().zip(p.art.iter_mut()) {
                    of_definitions.put_in(was, a);
                }
            }
        }
        done.extend(arts.iter().map(|a| a.id));
        out = Some(next);
    }
    out
}

/// Bakes the art of the opacity masks of the objects in `styled` and of their members
/// ([`baked_masks`]), which are otherwise as they are before baking: an object written with an art
/// style, and each member of a group written so, has its mask where it was before the object's own
/// effects, which can move a linked mask, and that mask draws its art's effects even when no art
/// style holds them. Returns the images that color adjustments make for the masks and `doc` doesn't
/// hold, by key: a group's Pathfinder effect removes its members' masks from the baked document,
/// which then lacks their images. `moved` gets the containers that [`note_moved_from_hidden`] finds.
fn bake_styled_masks<'a>(
    doc: &Document,
    styled: impl Iterator<Item = &'a mut Arc<Node>>,
    moved: &mut HashSet<NodeId>,
) -> BTreeMap<String, vectorcraft_doc::ImageBlob> {
    /// Adds to `out` the masks of `n` and of its members, each on an empty group in the place of
    /// its object. `seen` holds the objects looked at, and `arts` the masks' art: a group's member
    /// can be in `styled` itself too, and so can a mask's art.
    fn own_masks(n: &Arc<Node>, seen: &mut HashSet<*const Node>, arts: &mut HashSet<*const Node>, out: &mut Vec<Arc<Node>>) {
        if !seen.insert(Arc::as_ptr(n)) {
            return;
        }
        if let Some(m) = n.extras().mask.as_ref()
            && arts.insert(Arc::as_ptr(&m.art))
        {
            let mut g = Node::group(NodeId(0), vec![]);
            g.extras_mut().mask = Some(m.clone());
            out.push(Arc::new(g));
        }
        for c in n.children().into_iter().flatten() {
            own_masks(c, seen, arts, out);
        }
    }
    /// `n` with each mask's art, on `n` and on its members, replaced by the baked art that `baked`
    /// has for it; `None` when nothing changes. `known` holds the answers so far.
    fn with_art(n: &Arc<Node>, baked: &HashMap<*const Node, Arc<Node>>, known: &mut HashMap<*const Node, Option<Arc<Node>>>) -> Option<Arc<Node>> {
        if let Some(new) = known.get(&Arc::as_ptr(n)) {
            return new.clone();
        }
        let art = n.extras().mask.as_ref().and_then(|m| baked.get(&Arc::as_ptr(&m.art)).cloned());
        let members = n.children().into_iter().flatten().map(|c| with_art(c, baked, known)).collect();
        let new = with_parts(n, art, members);
        known.insert(Arc::as_ptr(n), new.clone());
        new
    }
    let mut objects: Vec<&mut Arc<Node>> = styled.collect();
    // The order of the ids, as a map's own order changes from one save to the next. The sort is
    // stable: objects with one id, in the art of several definitions, keep the order of `styled`.
    objects.sort_by_key(|n| n.id.0);
    let (mut seen, mut arts, mut held) = (HashSet::new(), HashSet::new(), vec![]);
    for n in &objects {
        own_masks(n, &mut seen, &mut arts, &mut held);
    }
    let nothing_done = HashSet::new();
    held.retain(|g| {
        let mut arts = vec![];
        mask_arts(g, &nothing_done, &mut HashSet::new(), &mut arts);
        !arts.is_empty()
    });
    // The baked art by the art it takes the place of, which `doc` and `objects` keep meanwhile.
    let (mut baked, mut images) = (HashMap::new(), BTreeMap::new());
    // Baking tells masks' art apart by id, and the mask of an object in another's mask is in both:
    // each round takes masks that share no art, one round for each level of nesting.
    while !held.is_empty() {
        let (mut round, mut later, mut taken) = (vec![], vec![], HashSet::new());
        for g in held {
            let mut ids = vec![];
            if let Some(m) = g.extras().mask.as_ref() {
                vectorcraft_doc::swatches::walk_with_masks_once(&m.art, &mut HashSet::new(), &mut |n| ids.push(n.id));
            }
            if ids.iter().any(|id| taken.contains(id)) {
                later.push(g);
            } else {
                taken.extend(ids);
                round.push(g);
            }
        }
        let mut copy = doc.clone();
        copy.layers = round;
        // A mask in another's art was baked in it before, and is baked with the document again.
        vectorcraft_effects::bake_copies_again();
        if let Some(new) = baked_masks(&copy, false, moved) {
            for (was, new) in copy.layers.iter().zip(&new.layers) {
                if let (Some(was), Some(new)) = (was.extras().mask.as_ref(), new.extras().mask.as_ref()) {
                    baked.insert(Arc::as_ptr(&was.art), new.art.clone());
                }
            }
            images.extend(new.images.into_iter().filter(|(key, _)| !doc.images.contains_key(key)));
        }
        held = later;
    }
    let mut known = HashMap::new();
    let new: Vec<_> = objects.iter().map(|n| with_art(n, &baked, &mut known)).collect();
    for (n, new) in objects.into_iter().zip(new) {
        if let Some(new) = new {
            *n = new;
        }
    }
    images
}

/// Does [`baked_masks`] bake the art of mask `m` in this round?
fn bakes_mask_art(m: &vectorcraft_doc::OpacityMask, done: &HashSet<vectorcraft_doc::NodeId>) -> bool {
    !done.contains(&m.art.id) && vectorcraft_effects::needs_bake(&m.art)
}

/// The art of the opacity masks in `n` that [`baked_masks`] bakes in this round: a mask's art before the
/// object's members, and the masks inside art that isn't baked. Art that several masks share is listed
/// once: `seen` holds the art looked at so far, by its address.
fn mask_arts(n: &Node, done: &HashSet<vectorcraft_doc::NodeId>, seen: &mut HashSet<*const Node>, out: &mut Vec<Arc<Node>>) {
    if let Some(m) = n.extras().mask.as_ref()
        && seen.insert(Arc::as_ptr(&m.art))
    {
        if bakes_mask_art(m, done) {
            out.push(m.art.clone());
        } else {
            mask_arts(&m.art, done, seen, out);
        }
    }
    for c in n.children().into_iter().flatten() {
        mask_arts(c, done, seen, out);
    }
}

/// Mask art by its address in the document of a round and in the result, with the art in the result and what
/// [`BakedMasks::within`] made of it.
type MasksWithin = HashMap<[*const Node; 2], (Arc<Node>, Option<Arc<Node>>)>;

/// The masks' art that one round of [`baked_masks`] has baked. It serves while the document of the round
/// is in memory and unchanged, as it finds art by its address.
struct BakedMasks<'a> {
    /// The masks' art that the rounds before have baked, by id.
    done: &'a HashSet<NodeId>,
    /// The baked art by the address of the art it takes the place of; `None` for art that baking left out.
    baked: HashMap<*const Node, Option<Arc<Node>>>,
    /// The masks' art that isn't baked in this round.
    known: MasksWithin,
}

impl BakedMasks<'_> {
    /// Puts the baked art in the opacity masks of `n` and of what it holds. `was` is `n` in the document
    /// of the round.
    fn put_in(&mut self, was: &Node, n: &mut Arc<Node>) {
        if let Some(new) = self.within(was, n) {
            *n = new;
        }
    }

    /// `n` with the baked art in its opacity masks; `None` when nothing in it changes.
    fn within(&mut self, was: &Node, n: &Arc<Node>) -> Option<Arc<Node>> {
        let masks = was.extras().mask.as_deref().zip(n.extras().mask.as_deref());
        let art =
            masks.and_then(
                |(was, m)| if bakes_mask_art(was, self.done) { self.baked.get(&Arc::as_ptr(&was.art))?.clone() } else { self.art(&was.art, &m.art) },
            );
        let (was, members) = (was.children().into_iter().flatten(), n.children().into_iter().flatten());
        let members = was.zip(members).map(|(was, c)| self.within(was, c)).collect();
        with_parts(n, art, members)
    }

    /// [`Self::within`] of a mask's `art`, once for all the objects that share it.
    fn art(&mut self, was: &Arc<Node>, art: &Arc<Node>) -> Option<Arc<Node>> {
        let at = [Arc::as_ptr(was), Arc::as_ptr(art)];
        if let Some((_, new)) = self.known.get(&at) {
            return new.clone();
        }
        let new = self.within(was, art);
        self.known.insert(at, (art.clone(), new.clone()));
        new
    }
}

/// `n` with `art` as its opacity mask's art and each of `members` in place of its member, those
/// that are `None` left as they are; `None` when all are.
fn with_parts(n: &Node, art: Option<Arc<Node>>, members: Vec<Option<Arc<Node>>>) -> Option<Arc<Node>> {
    if art.is_none() && members.iter().all(Option::is_none) {
        return None;
    }
    let mut m = n.clone();
    if let Some(a) = art
        && let Some(mask) = m.extras_if_any().and_then(|e| e.mask.as_mut())
    {
        mask.art = a;
    }
    if let Some(children) = m.children_mut() {
        for (c, new) in children.iter_mut().zip(members) {
            if let Some(new) = new {
                *c = new;
            }
        }
    }
    Some(Arc::new(m))
}

/// The editing data of `doc` as a `.ai` file's pages carry it: the program compressed with
/// Zstandard after `%AI24_ZStandard_Data` (with zlib after `%AI12_CompressedData` in an older
/// version's files), its header as the `AIMetaData`, and the version numbers that go with that form; and what
/// it couldn't hold.
pub fn private_data(doc: &Document, o: &AiEditingOptions) -> Result<(PrivateData, Vec<String>), String> {
    let Written { program, header, warnings } = export_held(doc, o, crate::import::MAX_EDITING_OBJECTS, true, None)?;
    let program = program.reader();
    let p = match o.version.number() {
        None => PrivateData {
            data: zstd::compress(program, ZSTD_MARKER.to_vec()).map_err(|e| e.to_string())?,
            metadata: header,
            container_version: CONTAINER_VERSION,
            creator_version: CREATOR,
            roundtrip_version: ROUNDTRIP_VERSION,
            roundtrip_stream_type: ROUNDTRIP_STREAM_TYPE,
            editable_pdf: false,
            active_artboard: active_artboard(doc),
        },
        Some(number) => PrivateData {
            data: zlib_data(program).map_err(|e| e.to_string())?,
            metadata: header,
            container_version: CONTAINER_VERSION_OLDER,
            creator_version: number,
            roundtrip_version: number,
            roundtrip_stream_type: ROUNDTRIP_STREAM_TYPE_OLDER,
            editable_pdf: false,
            active_artboard: active_artboard(doc),
        },
    };
    Ok((p, warnings))
}

/// `program` compressed with zlib after [`ZLIB_MARKER`].
fn zlib_data(mut program: impl std::io::Read) -> std::io::Result<Vec<u8>> {
    let mut z = flate2::write::ZlibEncoder::new(ZLIB_MARKER.to_vec(), flate2::Compression::default());
    std::io::copy(&mut program, &mut z)?;
    z.finish()
}

/// A reader that ends where `inner` fails, and why it did: the Zstandard encoder panics on a
/// source that fails.
struct EndsAtError<'a, R> {
    inner: R,
    error: &'a mut Option<std::io::Error>,
}

impl<R: std::io::Read> std::io::Read for EndsAtError<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.error.is_some() {
            return Ok(0);
        }
        self.inner.read(buf).or_else(|e| {
            *self.error = Some(e);
            Ok(0)
        })
    }
}

/// The editing section of an EPS, encoded as PostScript comments.
#[derive(Clone, Debug)]
pub struct EpsEditingData(pub(crate) String);

/// Write the editing program for an EPS printed over `page`, in document coordinates.
pub fn eps_editing_data(doc: &Document, options: &AiEditingOptions, page: Rect) -> Result<(EpsEditingData, Vec<String>), String> {
    use std::io::Read as _;

    let options = AiEditingOptions { version: AiVersion::Current, ..options.clone() };
    let out = export_held(doc, &options, crate::import::MAX_EDITING_OBJECTS, true, Some(page))?;
    let bounding_box = b"\n%%BoundingBox:";
    let split = out.header.windows(bounding_box.len()).position(|line| line == bounding_box).ok_or("editing data has no bounding box")? + 1;
    let mut program = out.program.reader();
    let mut header = vec![0; split];
    program.read_exact(&mut header).map_err(|e| e.to_string())?;
    let header = std::str::from_utf8(&header).map_err(|_| "editing data has an invalid header")?;
    let header = header.strip_prefix(PS_HEADER).ok_or("editing data has an invalid version line")?;
    let mut error = None;
    let compressed =
        ruzstd::encoding::compress_to_vec(EndsAtError { inner: program, error: &mut error }, ruzstd::encoding::CompressionLevel::Fastest);
    if let Some(e) = error {
        return Err(e.to_string());
    }
    let mut section = String::from("%AI9_PrivateDataBegin\n%!PS-Adobe-3.0 EPSF-3.0"); // brand-ok: DSC EPS header
    section.push_str(header);
    section.push_str("%AI24_DataStream\n");
    for line in ps::ascii85(&compressed).lines() {
        section.push('%');
        section.push_str(line);
        section.push('\n');
    }
    section.push_str("%AI9_PrivateDataEnd\n");
    Ok((EpsEditingData(section), out.warnings))
}

/// Where art space's origin lies on the canvas (y down, [`CANVAS_SIZE`] points square): the
/// artboards together centered on the canvas's center, on whole points, as the files users sent
/// place them.
fn ruler_origin(doc: &Document, to_art: Affine) -> (f64, f64) {
    let all = doc.artboards.iter().map(|ab| to_art.transform_rect_bbox(ab.rect)).filter(|r| r.is_finite()).reduce(|a, b| a.union(b));
    let c = all.map_or((0.0, 0.0), |r| (r.center().x, r.center().y));
    let mid = canvas_center();
    ((mid - c.0).floor(), (mid + c.1).floor())
}

/// `%AI24_LargeCanvasScale`: 1 when the artboards together fit on the canvas, with a point to
/// spare on each side for the rounding of [`ruler_origin`], else [`LARGE_CANVAS_SCALE`]: then the
/// art, boxes and artboards are written at 1/[`LARGE_CANVAS_SCALE`] of their size.
fn canvas_scale(doc: &Document) -> f64 {
    if doc.large_canvas {
        return LARGE_CANVAS_SCALE;
    }
    let all = doc.artboards.iter().map(|ab| ab.rect).filter(|r| r.is_finite()).reduce(|a, b| a.union(b));
    let room = f64::from(CANVAS_SIZE) - 2.0;
    if all.is_some_and(|r| r.width() > room || r.height() > room) { LARGE_CANVAS_SCALE } else { 1.0 }
}

/// Takes the mark of a graph design's copy ([`vectorcraft_doc::NodeExtras::graph_design_art`]) off
/// `n` and the objects in it, opacity masks' art included: a transform of a graph in `n` then leaves
/// the copies' unlinked opacity masks in place, as it leaves other objects'. Only the objects on the
/// way to a marked one are copied. Objects that share a mask share the changed one: `masks` holds those
/// that one pass over some trees has changed.
fn unmark_design_copies(n: &mut Arc<Node>, masks: &mut ChangedMasks) {
    fn unmarked(n: &Arc<Node>, masks: &mut ChangedMasks) -> Option<Arc<Node>> {
        let art = n.extras().mask.as_ref().and_then(|m| masks.changed(&m.art, unmarked));
        let members = n.children().into_iter().flatten().map(|c| unmarked(c, masks)).collect();
        let marked = n.extras().graph_design_art;
        let mut new = with_parts(n, art, members).or_else(|| marked.then(|| n.clone()))?;
        if marked && let Some(e) = Arc::make_mut(&mut new).extras_if_any() {
            e.graph_design_art = false;
        }
        Some(new)
    }
    if let Some(new) = unmarked(n, masks) {
        *n = new;
    }
}

/// The objects `styled`, `k` times as large ([`crate::import::scale_art`]) and without the marks of
/// graph designs' copies ([`unmark_design_copies`]). One that is in another of them, in its groups and
/// layers, is scaled with that one, and both share it.
fn scale_styled(styled: &mut writer::StyledMap, k: f64) {
    /// The objects that a transform of `n` transforms as it would each alone. Those of a graph aren't.
    fn members(n: &Node) -> &[Arc<Node>] {
        match &n.kind {
            NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } if n.extras().graph.is_none() => children,
            _ => &[],
        }
    }
    fn note_members(n: &Node, inside: &mut HashSet<*const Node>) {
        for c in members(n) {
            if inside.insert(Arc::as_ptr(c)) {
                note_members(c, inside);
            }
        }
    }
    /// Each object of `n` in `wanted`, by its address, as it is in `new`, which is `n` scaled.
    fn pair(n: &Arc<Node>, new: &Arc<Node>, wanted: &HashSet<*const Node>, scaled: &mut HashMap<*const Node, Arc<Node>>) {
        if wanted.contains(&Arc::as_ptr(n)) {
            scaled.insert(Arc::as_ptr(n), new.clone());
        }
        for (c, new) in members(n).iter().zip(members(new)) {
            pair(c, new, wanted, scaled);
        }
    }
    let (mut wanted, mut inside, mut scaled) = (HashSet::new(), HashSet::new(), HashMap::new());
    for n in styled.values() {
        wanted.insert(Arc::as_ptr(n));
        note_members(n, &mut inside);
    }
    let mut masks = ChangedMasks::default();
    for n in styled.values().filter(|n| !inside.contains(&Arc::as_ptr(n))) {
        let mut new = n.clone();
        unmark_design_copies(&mut new, &mut masks);
        crate::import::scale_art(Arc::make_mut(&mut new), k, true);
        pair(n, &new, &wanted, &mut scaled);
    }
    for n in styled.values_mut() {
        if let Some(new) = scaled.get(&Arc::as_ptr(n)) {
            *n = new.clone();
        }
    }
}

/// The strokes, effects and pattern tiles of `n` and of what it holds, those of the paths that type
/// is on too, `k` times as large. Characters' strokes and patterns follow the transform of their type,
/// and the art of an opacity mask that isn't linked to its object stays at its own size. Objects that
/// share a linked mask share the scaled one: `masks` holds those that one pass has scaled by `k`.
fn scale_strokes(n: &mut Node, k: f64, masks: &mut ChangedMasks) {
    n.appearance.scale_strokes(k);
    n.appearance.scale_effects(k, vectorcraft_effects::scale_effect);
    if let NodeKind::Text(t) = &mut n.kind
        && let Some(path) = t.type_path_paint.as_deref_mut()
    {
        path.scale_strokes(k);
        path.scale_effects(k, vectorcraft_effects::scale_effect);
    }
    vectorcraft_doc::pattern::transform_pattern_paints(n, Affine::scale(k));
    if let Some(mask) = n.extras_if_any().and_then(|e| e.mask.as_mut()).filter(|m| m.linked) {
        let scaled = masks.changed(&mask.art, |art, masks| {
            let mut art = (**art).clone();
            scale_strokes(&mut art, k, masks);
            Some(Arc::new(art))
        });
        mask.art = scaled.unwrap_or_else(|| mask.art.clone());
    }
    if let Some(children) = n.children_mut() {
        for c in children {
            scale_strokes(Arc::make_mut(c), k, masks);
        }
    }
}

/// The canvas's center, on its own axes and in both directions.
fn canvas_center() -> f64 {
    f64::from(CANVAS_SIZE) / 2.0
}

/// The header comments, through `%%EndComments`. `art`: the visible art's bounds, `first` the first
/// artboard, in art space; `origin` art space's origin on the canvas ([`ruler_origin`]); `scale`
/// the large canvas scale ([`canvas_scale`]).
fn header(doc: &Document, o: &AiEditingOptions, w: &Writer, art: Rect, first: Rect, origin: (f64, f64), scale: f64) -> String {
    let mut s = String::new();
    s.push_str(PS_HEADER);
    s.push('\n');
    let older = o.version.number();
    let _ = match older {
        // Apps that read version 14's form take the artboards from its `CropAreaArray` only when the
        // creator line ends in a number.
        Some(n) => writeln!(s, "%%Creator: {CREATOR_TEXT} {n}.0\n%%AI8_CreatorVersion: {n}.0.0"),
        None => writeln!(s, "%%Creator: {CREATOR_TEXT}\n%%AI8_CreatorVersion: {CREATOR_VERSION}"),
    };
    if !doc.patterns.is_empty() {
        let _ = writeln!(s, "%{PATTERN_RASTER_CANVAS}");
    }
    if w.template_settings {
        let _ = writeln!(s, "%{TEMPLATE_LAYERS_FLAGGED}");
    }
    if !w.texts.is_empty() {
        let _ = writeln!(s, "%{LAST_LINES_BY_DIRECTION}");
    }
    if w.scribbles {
        let _ = writeln!(s, "%{SCRIBBLE_ANGLES}");
    }
    if w.places_files() {
        let _ = writeln!(s, "%{STRAIGHT_PREVIEWS}");
    }
    // The user and the organization (§2.1.1).
    ps::push_comment(&mut s, "%%For: ", &format!("{} ()", ps::bytes(doc.metadata.author.as_bytes())));
    ps::push_comment(&mut s, "%%Title: ", &ps::bytes(o.title.as_bytes()));
    if let Some(t) = o.created {
        let [y, mo, d, h, mi, _] = vectorcraft_doc::metadata::civil(t);
        let _ = writeln!(s, "%%CreationDate: ({mo}/{d}/{y:04}) ({h:02}:{mi:02})");
    }
    let _ = writeln!(s, "%%Canvassize: {CANVAS_SIZE}");
    let _ = writeln!(s, "%%BoundingBox: {} {} {} {}", art.x0.floor() as i64, art.y0.floor() as i64, art.x1.ceil() as i64, art.y1.ceil() as i64);
    s.push_str("%%HiResBoundingBox: ");
    ps::push_nums(&mut s, &[art.x0, art.y0, art.x1, art.y1]);
    s.pop();
    s.push('\n');
    s.push_str("%%DocumentProcessColors: Cyan Magenta Yellow Black\n");
    s.push_str(match o.version {
        AiVersion::V14 => "%AI5_FileFormat 10.0\n",
        AiVersion::V15 => "%AI5_FileFormat 11.0\n",
        AiVersion::V16 => "%AI5_FileFormat 12.0\n",
        AiVersion::Current => "%AI5_FileFormat 14.0\n",
    });
    s.push_str("%AI3_ColorUsage: Color\n");
    // Linked files aren't included (their previews are).
    s.push_str("%AI7_ImageSettings: 0\n");
    let spots = w.spot_swatches();
    for (i, (name, _)) in spots.iter().enumerate() {
        ps::push_comment(&mut s, if i == 0 { "%%DocumentCustomColors: " } else { ps::MORE }, &ps::bytes(name.as_bytes()));
    }
    for (i, (name, cmyk)) in spots.iter().enumerate() {
        let mut color = String::new();
        ps::push_nums(&mut color, &cmyk.map(f64::from));
        color.push_str(&ps::bytes(name.as_bytes()));
        ps::push_comment(&mut s, if i == 0 { "%%CMYKCustomColor: " } else { ps::MORE }, &color);
    }
    // The first artboard, left, bottom, right, top.
    let mut board = String::new();
    ps::push_nums(&mut board, &[first.x0, first.y0, first.x1, first.y1]);
    board.pop();
    let _ = writeln!(s, "%AI3_Cropmarks: {board}");
    // The canvas's center in art space.
    let (cx, cy) = (ps::num(canvas_center() - origin.0), ps::num(origin.1 - canvas_center()));
    let _ = writeln!(s, "%AI3_TemplateBox: {cx} {cy} {cx} {cy}");
    let _ = writeln!(s, "%AI3_TileBox: {board}");
    s.push_str("%AI3_DocumentPreview: None\n");
    let _ = writeln!(s, "%AI5_ArtSize: {ART_SIZE} {ART_SIZE}");
    let _ = writeln!(s, "%AI5_RulerUnits: {}", ruler_units(doc.units));
    if older.is_none() {
        let _ = writeln!(s, "%AI24_LargeCanvasScale: {}", ps::num(scale));
    }
    let model = if doc.color_mode == vectorcraft_doc::ColorMode::Cmyk { 2 } else { 1 };
    let _ = writeln!(s, "%AI9_ColorModel: {model}");
    let _ = writeln!(s, "%AI5_ArtFlags: {ART_FLAGS}");
    let _ = writeln!(s, "%AI5_TargetResolution: {TARGET_RESOLUTION}");
    let _ = writeln!(s, "%AI5_NumLayers: {}", doc.layers.len());
    // A digit for each layer: 7 shown, 6 hidden. The layers themselves say it too, so the comment is
    // left out when the line can't hold them all.
    const VIEWS: &str = "%AI5_OpenViewLayers: ";
    if (1..=ps::MAX_LINE - VIEWS.len()).contains(&doc.layers.len()) {
        let views: String = doc.layers.iter().map(|l| if l.visible { '7' } else { '6' }).collect();
        let _ = writeln!(s, "{VIEWS}{views}");
    }
    // Gridlines and subdivisions (§2.1.1, Table 6): in back, lines, in VectorCraft's grid gray.
    let (space, subdiv) = (ps::num(doc.grid.spacing), doc.grid.subdivisions);
    let gray = ps::num(GRID_GRAY);
    let _ = writeln!(s, "%AI7_GridSettings: {space} {subdiv} {space} {subdiv} 1 0 {gray} {gray} {gray} {gray} {gray} {gray}");
    s.push_str("%%EndComments\n");
    s
}

/// `%AI5_RulerUnits` of `u` (as the reader reads it; units it has no number for are points).
fn ruler_units(u: Unit) -> u8 {
    match u {
        Unit::Inches => 0,
        Unit::Millimeters => 1,
        Unit::Picas => 3,
        Unit::Centimeters => 4,
        Unit::Pixels => 6,
        Unit::Points | Unit::FeetInches | Unit::Meters | Unit::Yards | Unit::Feet | Unit::Q | Unit::Ha => 2,
    }
}

/// The index of the artboard the editing data of `doc` names as its active one: the one
/// [`Document::opened_artboard`] names, else the first.
fn active_artboard(doc: &Document) -> usize {
    doc.opened_artboard.and_then(|id| doc.artboards.iter().position(|a| a.id == id)).unwrap_or(0)
}

/// The `colr` number of the color model and background of `doc`'s raster effects: the document's
/// model on white (0 RGB, 1 CMYK) or transparent (4 RGB, 5 CMYK), 6 grayscale, transparent. The
/// numbers of the others aren't known: Bitmap is written as the document's model on its background
/// and Grayscale on white as transparent, each with the warning that says so.
fn raster_colors(doc: &Document) -> (u8, Option<&'static str>) {
    use vectorcraft_doc::{Background, ColorMode, RasterColorModel};
    let model = u8::from(doc.color_mode == ColorMode::Cmyk);
    let white = doc.raster_effects.background == Background::White;
    let number = if white { model } else { 4 + model };
    match doc.raster_effects.color_model {
        RasterColorModel::Document => (number, None),
        RasterColorModel::Bitmap => (number, Some(RASTER_BITMAP)),
        RasterColorModel::Grayscale => (6, white.then_some(RASTER_GRAY_WHITE)),
    }
}

/// Document Raster Effects Settings, which shadows, glows and feathers are drawn with, as the
/// `/Document` dictionary's `AI Auto Rasterize`: the resolution in whole pixels an inch (`dpi.`),
/// Preserve Spot Colors (`spot`), the color model and background (`colr`, [`raster_colors`]),
/// anti-aliasing (`alis`), the clipping mask (`mask`) and the room added around the object in points
/// (`padd`).
fn raster_settings(s: &mut String, doc: &Document) {
    let r = &doc.raster_effects;
    s.push_str("%_/Dictionary :\n");
    let _ = writeln!(s, "%_{} /Bool (spot) ,", u8::from(r.preserve_spot_colors));
    let _ = writeln!(s, "%_{} /Int (dpi.) ,", doc.raster_ppi().round());
    let _ = writeln!(s, "%_{} /Int (colr) ,", raster_colors(doc).0);
    let _ = writeln!(s, "%_{} /Bool (alis) ,", u8::from(r.anti_alias));
    let _ = writeln!(s, "%_{} /Bool (mask) ,", u8::from(r.clipping_mask));
    let around = if r.add_around.is_finite() { r.add_around.clamp(0.0, vectorcraft_doc::rastersettings::MAX_ADD_AROUND) } else { 0.0 };
    let _ = writeln!(s, "%_{} /Real (padd) ,\n%_; (AI Auto Rasterize) ,", ps::num(around));
}

/// The `/Document` dictionary: Document Raster Effects Settings ([`raster_settings`]), the artboards
/// ([`artboards`], or in version 14 data [`crop_areas`]), then the index of the active artboard
/// (`CropAreaActive`, [`active_artboard`]), the canvas's size
/// and the `library` of variables, with the entries of the Asset Export collection and the Objects on
/// Path groups after it. They are written in the `/Recorded` part of the dictionary, followed by the
/// `/NotRecorded` part, which holds the document's ICC `profile`, if any ([`assigned_profile`]).
/// Beside an RGB one, an entry says that the samples of the RGB images are numbers in it
/// ([`IMAGES_IN_PROFILE`], [`Writer::image`]).
fn document_data(s: &mut String, doc: &Document, to_art: Affine, origin: (f64, f64), library: &str, version: AiVersion, profile: Option<&[u8]>) {
    let active = active_artboard(doc);
    s.push_str("%AI9_BeginDocumentData\n%_/Document :\n%_/Dictionary :\n");
    raster_settings(s, doc);
    s.push_str("%_/Array :\n");
    match version {
        AiVersion::V14 => crop_areas(s, doc, to_art),
        AiVersion::V15 | AiVersion::V16 | AiVersion::Current => artboards(s, doc, to_art, origin, active),
    }
    let _ = writeln!(s, "%_{active} /Int (CropAreaActive) ,");
    let _ = writeln!(s, "%_{CANVAS_SIZE} /Int (AIDocumentCanvasSize) ,");
    // The variable library, after the canvas size.
    s.push_str(library);
    if profile.is_some() {
        let which = if doc.color_mode == vectorcraft_doc::ColorMode::Cmyk { 2 } else { 1 };
        let _ = writeln!(s, "%_1 /Int (kAIParametersEmbedProfileKey) ,\n%_{which} /Int (kAIParametersWhichProfileKey) ,");
    }
    s.push_str("%_; /Recorded ,\n%_/Dictionary : /NotRecorded ,\n");
    // The profile's bytes as a `/Binary` entry in comment lines, then their count.
    if let Some(bytes) = profile {
        s.push_str("%_/Binary : /ASCII85Decode ,\n");
        ps::push_ascii85_comments(s, bytes);
        let _ = writeln!(s, "%_; (AI12 Document Profile Data) ,\n%_{} /Int (AI12 Document Profile Size) ,", bytes.len());
        if doc.color_mode == vectorcraft_doc::ColorMode::Rgb {
            let _ = writeln!(s, "%_1 /Int ({IMAGES_IN_PROFILE}) ,");
        }
    }
    s.push_str("%_; /NotRecorded ,\n%_;\n%AI9_EndDocumentData\n");
}

/// The pixel aspect ratio of `ab`'s video ruler.
fn pixel_aspect_ratio(ab: &vectorcraft_doc::Artboard) -> f64 {
    let par = ab.video_ruler_pixel_aspect_ratio;
    if par.is_finite() && par > 0.0 { par } else { 1.0 }
}

/// The artboards as the `CropAreaArray` of version 14 files: for each, a `/String` of numbers: 0,
/// whether it shows video safe areas, cross hairs and the center mark (0 or 1), 0, the pixel aspect
/// ratio, and its left, top, right and bottom in art space.
fn crop_areas(s: &mut String, doc: &Document, to_art: Affine) {
    for ab in &doc.artboards {
        let r = to_art.transform_rect_bbox(ab.rect);
        let [safe, cross, center] = [ab.show_video_safe_areas, ab.show_cross_hairs, ab.show_center_mark].map(u8::from);
        let par = pixel_aspect_ratio(ab);
        let _ = writeln!(s, "%_(0 {safe} {cross} {center} 0 {par:.6} {:.6} {:.6} {:.6} {:.6}) /String ,", r.x0, r.y1, r.x1, r.y0);
    }
    s.push_str("%_; (CropAreaArray) ,\n");
}

/// The bytes of the ICC profile assigned to `doc` for its color mode, as the profile's file holds
/// them; `None` when it has none (a working space isn't one), or with a warning when the profile
/// isn't available or holds colors of another mode.
fn assigned_profile(doc: &Document, warnings: &mut Vec<String>) -> Option<Arc<[u8]>> {
    let (name, space) = match doc.color_mode {
        vectorcraft_doc::ColorMode::Cmyk => (&doc.color_profiles.cmyk, *b"CMYK"),
        vectorcraft_doc::ColorMode::Rgb => (&doc.color_profiles.rgb, *b"RGB "),
    };
    let name = name.as_deref()?;
    let why = match vectorcraft_color::cms::icc_bytes(name) {
        // A loaded profile can be replaced under the same name by one of another color space.
        Ok(bytes) if vectorcraft_doc::cmyk::icc_color_space(&bytes) == Some(space) => return Some(bytes),
        Ok(_) => "its color space isn't the document's".to_string(),
        Err(e) => e.to_string(),
    };
    warnings.push(format!("the assigned color profile “{name}” is left out of the editing data for other apps: {why}"));
    None
}

/// The artboards as the `ArtboardArray` of the `/Document` dictionary: each one's top-left and
/// bottom-right corners in art space (`PositionPoint1`, `PositionPoint2`), its top-left corner on
/// the canvas (`RulerOrigin`, `origin` being art space's origin there), its pixel aspect ratio
/// (`PAR`), its display marks (`DisplayMark`), whether it is the selected one (the `active` one) and
/// its name. Every record holds all of these entries.
fn artboards(s: &mut String, doc: &Document, to_art: Affine, origin: (f64, f64), active: usize) {
    for (i, ab) in doc.artboards.iter().enumerate() {
        let r = to_art.transform_rect_bbox(ab.rect);
        s.push_str("%_/Dictionary :\n%_");
        ps::push_nums(s, &[r.x0, r.y1]);
        s.push_str("/RealPointRelToROrigin\n%_ (PositionPoint1) ,\n%_");
        ps::push_nums(s, &[r.x1, r.y0]);
        s.push_str("/RealPointRelToROrigin\n%_ (PositionPoint2) ,\n%_");
        ps::push_nums(s, &[origin.0 + r.x0, origin.1 - r.y1]);
        s.push_str("/RealPoint\n%_ (RulerOrigin) ,\n%_");
        ps::push_num(s, pixel_aspect_ratio(ab));
        // Display marks: 1 the center mark, 2 cross hairs, 4 video safe areas.
        let mark = u8::from(ab.show_center_mark) | u8::from(ab.show_cross_hairs) << 1 | u8::from(ab.show_video_safe_areas) << 2;
        let _ = writeln!(s, " /Real (PAR) ,\n%_{mark} /Int (DisplayMark) ,\n%_{} /Bool (IsArtboardSelected) ,", u8::from(i == active));
        let _ = writeln!(s, "%_{} /UnicodeString (Name) ,\n%_; ,", ps::bytes(ab.name.as_bytes()));
    }
    s.push_str("%_; (ArtboardArray) ,\n");
}

#[cfg(test)]
mod tests;
