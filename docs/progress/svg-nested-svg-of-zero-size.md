SVG import [shows nothing for a nested `<svg>` of zero size](svg-zero-size-use-and-large-filters.md), with these exceptions:

- It is shown, with a warning, when it is in an XML entity.
- It may be shown, with a warning, when an `!important` `display` rule applies to it in a style sheet that can't be moved into the elements.

What an `<svg>` of zero size defines can still be used, except in a copy whose elements nest too deeply. That copy is left out with a warning.
