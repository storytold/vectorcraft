- SVG import warns about art it leaves out: `<use>` elements that link to another
  file, with how many there are, and images that a filter links to rather than
  holds. An image in a filter kept as an effect whose pixels can't be read gives
  the warning that such an image elsewhere in the SVG gives.
