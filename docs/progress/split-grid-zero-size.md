# Split Into Grid zero-sized cells

`object.path.splitIntoGrid` checks the requested cell space before adding the document origin, then checks that every row and column still has a size at the coordinates where it lies. Zero row or column sizes, and sizes lost when the coordinates are rounded, are refused for explicit sizes and total-size inputs, without changing artwork, selection, guides or history.
