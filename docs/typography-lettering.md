# Typography and Custom Lettering in VectorCraft

## What you can do

- **Typesetting:** use an available font to create editable text, then adjust its size, style and spacing.
- **Custom lettering:** convert text to vector outlines and reshape the letters for a title or logo.
- **Reusable font files:** Create Font turns character artboards into TTF, OTF and other font formats.

The lettering steps apply to editable type and outlined artwork. Current VectorCraft also supports the Create Font workflow below. Desktop builds use installed system fonts and bundled fonts. For your own font files, use the `Fonts` folder inside the VectorCraft settings folder (for example, `~/.config/vectorcraft/Fonts` on Linux). In portable mode this is `VectorCraftData/Fonts` beside the application when there is no non-empty `VECTORCRAFT_CONFIG_DIR` override and `VECTORCRAFT_NO_PREFS` is unset. A non-empty configuration-directory override uses its `Fonts` subfolder. With `VECTORCRAFT_NO_PREFS` set and no override, the platform settings folder’s `Fonts` subfolder is used. The web app uses deployment fonts and supports adding font files until the page reloads. Add them again after a reload to keep text using those fonts.

## Getting started with the Type Tool

1. Create a document with **File → New…**, or open an existing one.
2. Select **Type Tool** in the toolbar, or press **T** when you are not typing in a text field.
3. Click an empty part of the artboard and type a short heading, such as `MOON`. A click creates
   point text, which grows as you type. To create text that wraps inside a frame, drag a rectangle
   instead. If placeholder text appears selected, typing replaces it.
4. Press **Escape** to finish typing. Select **Selection Tool** (**V**) and click the text object.
   This lets you format the whole heading rather than just characters selected while typing.
5. Open **Window → Type → Character**. Use the font family menu at the top of the panel to search
   for a font and click its name to apply it. The menu below it chooses an available style, such as
   Regular, Bold or Italic; the choices depend on the font. **Type → Font** also lists available fonts.
6. Adjust **Font Size** (the field beside **T**) and **Tracking** (beside **VA↔**) in the Character
   panel. Hover a field's label to see its name. For example, enter `72 pt` for a large heading and
   try tracking `50` to spread its letters slightly. Positive tracking adds space; negative tracking
   tightens it. **Leading** controls the spacing between lines; **Kerning** adjusts pairs.
7. To change only part of the text, select **Type Tool**, click into the text and drag across the
   characters before using the Character panel. Press **Escape** when finished. Keep the text
   editable until its wording, font and spacing are settled.
8. Choose **File → Save As…**, select the **VectorCraft** format, and save the document as
   `lettering-editable.vectorcraft`.

The desktop app scans system fonts and loads faces as needed. If you install a font while it is
open, use **Refresh Font List** in the Character panel's menu if needed. On the web, choose **Type → Add Font Files…** to add TTF, OTF, TTC or OTC files for the current browser session.

## Turning text into editable outlines

Create Outlines replaces text with vector paths. You can reshape those paths, but you can no longer
edit the words or choose a different font for them with the Type Tool.

1. Keep the editable file saved above. Choose **File → Save As…** again, select **VectorCraft**,
   and save as `lettering-outlines.vectorcraft`. Continue in this second file so later saves do not
   overwrite your editable original.
2. With **Selection Tool** (**V**), select the text object you want to convert.
3. Choose **Type → Create Outlines**. The default shortcut is **Ctrl+Shift+O** on Windows and Linux,
   or **Cmd+Shift+O** on macOS.
4. Select **Direct Selection Tool** (**A**) and click a letter's edge to inspect its paths and anchors.
   The text has become a group of paths, one compound path per glyph. A compound path can include
   both a letter's outer edge and its inner holes, such as the middle of an `O`.

Conversion uses the font currently drawn. Resolve missing or substituted fonts before outlining,
or the paths will capture the substitute's shapes.

## Customizing individual letters

Try making the final `N` in `MOON` taller to give the heading a distinctive ending.

1. Select **Direct Selection Tool** (**A**). Click empty canvas to clear the current selection,
   then click an anchor on the outlined `N`. Anchors are the points that define a path's shape;
   Direct Selection can reach paths inside the group without ungrouping the letters.
2. Drag the anchor a short distance to change that part of the letter. To move several anchors
   together, Shift-click them before dragging, or drag a selection rectangle around them from
   empty canvas. For the taller `N`, select its top anchors and move them up slightly.
3. On a curved letter such as `O`, select an anchor on a curve. Drag the end of a visible direction
   handle to change the curve's bend. These Bézier handles control how the curve leaves or enters
   the anchor. Straight corners may have no handles to drag.
4. Switch to **Selection Tool** (**V**) to inspect the whole heading. Use **Edit → Undo** if a change
   distorts the letter or closes an inner hole, then try a smaller adjustment.

These changes affect the artwork in this document. They do not change the installed font or other
text using it. A glyph is not always one typed character: for example, a font may join letters into
a ligature, which becomes a single glyph outline.

## Saving and exporting your artwork

- **Keep the project:** use **File → Save** to save `lettering-outlines.vectorcraft`. Retain
  `lettering-editable.vectorcraft` separately for future wording or font changes. A native file keeps
  editable text only where you have left text objects unconverted.
- **Export vector artwork:** choose **File → Export → Export As…**, select **SVG** or **PDF**, and
  continue through the export options. The outlined letters are vector shapes in the output, not
  keyboard-editable text. Check **Use Artboards** if you want the artboard bounds rather than the
  bounds of the visible artwork.
- **Create an installable font:** SVG and PDF exports are artwork, not TTF/OTF files. Renaming their
  extension does not turn them into fonts.

## Can VectorCraft create a font file?

Yes. Choose **Type → Create Font…** to author and export a font from character artboards, or to import existing TTF, OTF, WOFF or WOFF2 outlines into an editable drawing.

1. Prepare an artboard for each glyph. Use closed, filled vector paths for the letter outlines. Expand live effects and flatten masks before exporting, and keep your original artwork in a separate drawing.
2. In Create Font, assign the artboards to characters using their names or a character sequence in artboard order. Set the font family, style, baseline, advances and side bearings. Use the spacing and kerning controls to define spacing in the font itself.
3. Preview sample text. Check the glyph outlines and coverage for the character sets you want to support.
4. Export the font as TTF, OTF, WOFF or WOFF2. The dialog also supports SVG fonts, UFOZ archives, family collections, web font packages and printable PDF specimens. For TTC and OTC family collections, keep the two to four drawings you intend to include open and choose **Save Settings** in the **More font actions** menu in each. Each needs a distinct family style. The editor includes all open drawings with the active drawing’s saved family name. Close unwanted drawings of that family before exporting. An unsaved family-name change can leave a drawing out.

Choose **Save Settings** in that menu, then save the VectorCraft document to keep the font family, metrics and other choices. Exporting uses the current settings without saving them in the document. Create Font also supports color glyph layers and palettes, variable axes, OpenType features and metadata. Export a variable OpenType font as OTF to keep its cubic CFF2 outlines and authored variation axes. See [Type parity](type-parity.md) for the current feature scope.

Character panel spacing formats the selected text in your drawing. Set font-wide glyph metrics and kerning in Create Font.

## Troubleshooting

- **I cannot find my font.** On desktop, check that it is installed, clear the font menu's search
  and filters, then choose **Refresh Font List** from the Character panel menu. **Type → Find Font…**
  lists fonts used by the document and marks missing ones; it can replace them with available fonts.
  A missing family, style or character may use a fallback, so check the result before outlining.
  On the web, use **Type → Add Font Files…** to choose font files for this browser session.
- **I cannot change the words after Create Outlines.** The result is paths, not text. Use
  **Edit → Undo** if the conversion is still in the undo history, or reopen your editable original.
- **I cannot install my modified letters as a font.** Assign the vector outlines to glyph artboards and export a font using [Create Font](#can-vectorcraft-create-a-font-file). An SVG or PDF artwork export is still a drawing.
- **How do I keep text editable?** Save the text in a native `.vectorcraft` file before outlining,
  then use a different file name for the outlined version. Saving paths in the native format does
  not turn them back into text.
