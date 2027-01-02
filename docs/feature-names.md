# Feature names

The checks behind VectorCraft's user-visible feature names, as rule 4 of storytold's naming standard
([standards/naming.md](https://github.com/storytold/craft-contrib/blob/main/standards/naming.md)) asks: the
owner's trademark list, the trademark registers, and descriptive use by unrelated products. This is a naming
record, not trademark clearance; finding nothing doesn't mean a name is free.

## Align by Optical Center

General preference (`alignOpticalCenters`) and Align panel menu item. Center alignment and center distribution use the area centroid of supported artwork.

- Checked on December 15, 2026.
- Adobe's published trademark list contains no entry for “Optical Center.” [Adobe Trademark List](https://www.adobe.com/cc-shared/assets/pdf/legal/documents/adobe-trademark-database-external.pdf)
- Searches of indexed USPTO, EUIPO and WIPO results found no entry matching “Align by Optical Center” or “Optical Center Alignment.” Direct register searches remain open.
- Esri uses “optical center” for visually balanced placement in a composition, Lemma defines it in a design glossary, and Tool Bison uses it for a tool that measures centers of images. [Esri](https://content.esri.com/mappingcenter2007/resources/workshops/makingbettermaps_2008_cartographicdesignprinciples.pdf#page=3), [Lemma](https://lemmadesign.com/terms/optical-center/), [Tool Bison](https://www.tbison.com/t/color-and-design/optical-center/)
- The feature uses the descriptive action label “Align by Optical Center.”

## Keep Handle Angles When Reshaping Segments

Selection & Anchor Display › Selection preference (`reshapeKeepsHandleAngles`): dragging a curved segment keeps both of its handles'
directions and only changes their lengths. A handle pushed through its anchor makes that anchor a corner. Shift-drag
overrides this with perpendicular bending.

- **Date:** 2026-11-30.
- **Owner's trademark list:** Adobe Trademark List for General Distribution (as of May 21, 2026,
  <https://www.adobe.com/cc-shared/assets/pdf/legal/documents/adobe-trademark-database-external.pdf>): no mark
  contains "Keep", "Handle", "Angle", "Reshape" or "Segment".
- **Registers:** web searches for "Keep Handle Angles", "Keep Handle Angle", "Preserve Handle Angles" and
  "Handle Angles" as trademarks found no such mark, only unrelated marks sharing one word (ANGLE, ANGLES, KEEP,
  HANDLEBEND). The USPTO Trademark Search, TMview and EUIPO eSearch and the WIPO Global Brand Database need a
  browser session (JavaScript, a CAPTCHA), so they were reached only through web searches, not searched
  directly: their direct search is still open.
- **Descriptive use by unrelated products:** Sketch's vector editing help describes changing a handle's distance
  "without changing its angle" (<https://www.sketch.com/docs/vector-editing/>); Rive's Edit Vertices help
  describes handles that "share the same angle" with lengths of their own
  (<https://rive.app/docs/editor/fundamentals/edit-vertices.md>); Astute Graphics' PathScribe help describes a
  segment drag that "constrains the angles of the handles to their original values"
  (<https://docs.astutegraphics.com/vectorscribe/pathscribe-overview/pathscribe-tool/path-segment-operations>).
  Adobe's Photoshop names its own option for this behaviour Constrained Path Dragging (seen in search results of
  its community pages); our name shares none of its words.
- **Decision:** keep the name. It describes what the option does in ordinary words, and no conflict was found.
  The direct register searches above remain open.

## Bend Segments Most Near the Pointer

Selection & Anchor Display › Selection preference (`reshapeBendsNearPointer`): dragging a curved segment moves the handle
nearer the pointer more than the other one.

- **Date:** 2026-12-22.
- **Owner's trademark list:** Adobe Trademark List for General Distribution (as of May 21, 2026,
  <https://www.adobe.com/cc-shared/assets/pdf/legal/documents/adobe-trademark-database-external.pdf>): no mark
  contains the word "Bend", "Segment", "Near" or "Pointer".
- **Registers:** a web search for "Bend Segment" and "Bend Segments" as trademarks found only marks sharing the word
  "bend" (BEND3D, BENDWORKS, BENDTERM), none for vector editing. The USPTO, TMview, EUIPO and WIPO registers were not
  searched directly: that is still open.
- **Descriptive use by unrelated products:** Sketch's vector editing help describes dragging a segment to bend it
  (<https://www.sketch.com/docs/vector-editing/>), Figma's has a Bend tool for a vector's curves
  (<https://help.figma.com/hc/en-us/articles/360039957634>), and SketchUp LayOut's describes bending lines and shapes
  (<https://help.sketchup.com/en/layout/bending-lines-and-shapes-paths-and-points>).
- **Decision:** keep the name. It describes what the option does in ordinary words, and no conflict was found.

## Save Changes to File Automatically

File Handling › Saving preference (`saveToFileAutomatically`, with `saveToFileInterval`): the desktop app saves the
document in front to its own `.vectorcraft` file every few minutes while it has unsaved changes.

- **Date:** 2026-12-13.
- **Choice:** a sentence of plain descriptive words, in the style of the existing Automatically Save Recovery Data
  preference. It deliberately avoids the one-word names that office and operating-system vendors give their own
  versions of this feature.
- **Registers:** not searched yet. The USPTO, TMview, EUIPO and WIPO searches still need to be run; per rule 5 the
  label is open to a maintainer's call on the pull request.

## Contour Gradient

Checked on 2026-12-15. The name describes a color ramp that follows an artwork outline. The
same phrase describes an edge effect, an outline option, and a gradient fill category in three
unrelated products. [AbsentMotion effect guide](https://absentmotion.com/effects/contourgradient),
[Graphite Outline node](https://www.graphite.art/learn/node-catalog/raster-effect/outline/),
[eDesigner Gradient Fill](https://efab.de/products/edesigner/).

The Adobe trademark list contains no exact match for the phrase. An exact-phrase web search
returned descriptive uses. Direct searches in trademark registers remain open.
[Adobe Trademark List for General Distribution](https://www.adobe.com/cc-shared/assets/pdf/legal/documents/adobe-trademark-database-external.pdf).

## Balanced Composer

Middle Eastern & South Asian Balanced Composer and Standard Balanced Composer (Paragraph panel menu, paragraph
styles, `text.setFormat {composer}`): area type broken over the whole paragraph with the lines of ragged text as
close to the same length as they can be.

- **Date:** 2026-11-30; owner's list checked 2026-12-18.
- **Owner's trademark list:** Adobe Trademark List for General Distribution (as of May 21, 2026,
  <https://www.adobe.com/cc-shared/assets/pdf/legal/documents/adobe-trademark-database-external.pdf>): no mark
  contains "Balanced" or "Composer".
- **Registers:** not searched directly (USPTO, EUIPO, WIPO); a web search for "Balanced Composer" found no product
  using the name.
- **Descriptive use by unrelated products:** "Balanced" describes even line lengths in
  [Android's `LineBreak.Strategy.Balanced`](https://developer.android.com/jetpack/compose/text/style-paragraph) and
  [CSS `text-wrap: balance`](https://developer.chrome.com/docs/css-ui/css-text-wrap-balance) (Chrome, Firefox,
  Safari). Adobe InDesign names its feature differently ("Balance Ragged Lines").
- **Decision:** use the name, following the app's existing composer names. The direct register searches remain
  open.
