# Previews show pure CMYK black as the canvas does

The previews of art follow Preferences › Appearance of Black › On Screen (`blackOnScreen`), as the canvas does. With Display All Blacks as Rich Black, the default, they show pure CMYK black (black ink alone at 100%) as RGB black. With Display All Blacks Accurately, they show it in the color that the CMYK profile gives it. A preview on screen is drawn again when the setting changes. Only the picture beside a loaded place cursor keeps the black that it had when the cursor was loaded.

This covers Navigator, the bookmarks in History, the rows of Layers and Links, Transparency, Symbols, Brushes, Graphic Styles, pattern swatches, Artboards, Asset Export, Export for Screens, Flattener Preview, graph designs, the pages in the PDF import options, the fold preview of packaging, and placed files that hold art.

The preview that a document stores for a placed file records which black it shows. When that is not the black of the setting, the canvas reads the placed file again. It shows the stored preview until the file is read, or when the file can't be found. A preview stored by an earlier version has no such record and counts as showing the color of the CMYK profile. Saving the document replaces a preview that records the other black when the contents of the placed file are in memory, as those of an embedded file always are. With rich black on screen, saving also replaces a preview without a record, but only while the canvas keeps its read of the file.

The picture of the document that is saved in its file, and the thumbnail saved with a library item, keep the black they were saved with. Exports follow Printing / Exporting (`blackOutput`).
