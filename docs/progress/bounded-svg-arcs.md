- SVG path creation and text-path import bound path conversion. Positive radii
  grow to span their endpoints when needed. Arcs use up to four cubic segments
  and end at the supplied point. Path creation rejects invalid or oversized
  data, and SVG import keeps the text with a warning (#11424, #11447).
