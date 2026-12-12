PDF output uses ZIP for retained native named image plates and reports incompatible `compression.color` choices.
Canceled print planning returns an error before PDF or PostScript output.
PDF output keeps the composite fallback for nested warped images with non-Normal blends. Compatible image variants share decoded native plates.
PDF raster preparation counts the native planes present and releases uncharged full-size samples after preparation.
Composite images and images with masks use allocation identities so repeated placements reuse images without hashing their encoded bytes again.
