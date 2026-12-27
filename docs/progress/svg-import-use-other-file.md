- SVG import reads the art a `<use>` links to in another SVG file
  (`icons.svg#leaf`, <https://www.w3.org/TR/SVG2/struct.html#UseElement>), with
  the gradients, patterns, clip paths, masks and symbols it needs. The ids and
  style sheets of each file keep to that file. A link in that file back to the
  imported SVG shows the SVG's own element. A `<use>` whose art can't be read, or
  leads back to art around it, is left out with a warning.
