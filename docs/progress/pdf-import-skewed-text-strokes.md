# PDF import of stroked text

When a PDF slants editable text but draws its uniform opaque stroke with a round pen, the glyphs stay slanted and the stroke keeps its original shape. The stroke becomes an appearance item on the text object. A PDF that shears the pen through its drawing transform can still draw that sheared pen.

When one operation fills and strokes a word over an identical earlier word, the stroke goes with the fill from the same operation. Each word keeps its place in the stacking order.
