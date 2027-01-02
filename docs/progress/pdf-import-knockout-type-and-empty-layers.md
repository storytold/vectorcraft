# PDF import matches strokes with the type they draw over, and keeps the order of empty layers

- In a text object with text knockout on, PDF import takes the strokes of type to reach as far as the type's matrix stretches them, and counts a stroke of the whole object too. See-through type over such a stroke comes in one knockout group with it. See-through type after a line with painted glyphs of a Type 3 font does too, as the art of those glyphs may be anywhere.
- A see-through stroke in replacement text whose fill is on another layer comes in on its own with the warning that the fill may show through it.
- A space of a Type 3 font that replacement text draws again over itself with other art counts as art when the text is divided over its lines. When such a space comes after as much text as an import holds back for one replacement text, the import reads whether it paints, and warns if it does.
- A glyph of a left-side vowel sign with a nukta, drawn before its consonant, no longer counts as text in reading order. Its line comes in as outlines where no certain order draws as the file does.
- Layers without art keep their order in the file, at the top level and in other layers, also where the layers with art are drawn in another order.
- A form with external data that a pattern cell, a soft mask or a glyph draws in clips without area gives no warning, as on a page. The widths of very wide strokes are exact where the import tells whether two objects overlap.
