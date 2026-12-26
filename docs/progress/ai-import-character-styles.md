# Character styles in .ai and EPS editing data

Named character styles open in the Character Styles panel with their supported font, size, scale, spacing and supported solid paint settings. Pattern paints remain on the imported text runs, where their placement is defined. Text keeps the applied style name and any local formatting overrides. Inherited settings are resolved when the document opens, so edits to one imported style do not propagate through the original inheritance chain.

A style keeps the PostScript name the file gives its font. Changing or removing that name in the style updates the linked text that is in the style's font or changes to it with the edit, and choosing another font in Character Style Options removes it. Linked text that changes to the style's font takes the version, PostScript name and Variable Font settings the style gives, also in place of values set on the text for the font it had. When that font is the Normal style's, it takes from Normal those the style leaves out, and text in another font does not. Text with the same name as its style shows no override in the panel.

The behavior follows the public description of [character and paragraph styles](https://helpx.adobe.com/illustrator/desktop/design-with-text/edit-format-text/create-and-edit-character-and-paragraph-styles.html).
