# Split Into Grid zero-sized cells

`object.path.splitIntoGrid` checks the requested cell space before adding the document origin. Zero row or column sizes are refused consistently at fractional origins, for explicit sizes and total-size inputs, without changing artwork, selection, guides or history.
