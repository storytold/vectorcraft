PDF output uses ZIP for retained native named image plates and reports incompatible `compression.color` choices.
The process image and retained named spot planes use the same pixel grid without interpolation.
PDF 1.3, PDF/X-1a, PDF/X-3, and PDF/A-2b export matching named spot plates as part of the composite.
PDF output keeps the composite fallback for nested warped images with non-Normal blends. Compatible image variants share decoded native plates.
PDF raster preparation counts the native planes present, reuses decoded samples, and releases temporary full-size samples after preparation. Images with a matching grayscale source-grid mask use the composite image with an image-level soft mask. Downsampling weights ink samples by that mask. Other masks retain eligible native plates inside an outer mask.
Composite images and images with masks use allocation identities so repeated placements reuse images without hashing their encoded bytes again. The exporter caches both prepared masked images and failed mask reads.
