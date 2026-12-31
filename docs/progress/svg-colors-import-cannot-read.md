- **SVG colors import can't read (#14048):** a declaration with a `color()`, `lab()` or `oklch()` value is
  passed over, as CSS does with a value it doesn't understand
  (<https://www.w3.org/TR/css-syntax-3/#error-handling>), so the sRGB color before it paints fills, strokes,
  gradient stops, filters and type; a color with no other is named in a warning. A `var()` that gives such a
  color counts as one without a value
  (<https://www.w3.org/TR/css-variables-1/#invalid-at-computed-value-time>): the inherited or initial color
  applies, and the warning names the color. An attribute stays as it is written when changing it would change
  what a style sheet's attribute selector matches. `rgb()` and `hsl()` with a slash or a percentage alpha,
  `hwb()` and `currentcolor` in any case are read. Measured by `svg/tests/it/unreadable_colors.rs`,
  `svg/tests/it/css_variables.rs` and `import::colors::tests`. Headline numbers unchanged.
