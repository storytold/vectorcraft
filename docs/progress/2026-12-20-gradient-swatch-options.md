# Edit gradient swatches in Swatch Options

Double-click a gradient swatch to edit its name and gradient. The ramp controls add, remove and move stops, edit their color and opacity, and adjust midpoints. A selected stop can use a process or linked color swatch, including Registration, and a linked color keeps its tint. Choosing Custom color detaches a link, leaving the displayed color. Explicit freeform gradients expose their color points, positions, opacity, spread and color with duplicate and remove controls. Coordinates use the document's canvas limit. If the canvas limit changes while the dialog is open, a draft with a point beyond the current limit cannot be previewed or confirmed.

OK updates the swatch and the artwork that uses it in one undo step. Cancel leaves the swatch unchanged. A linked swatch that changes while the gradient editor is open requires reopening the gradient editor. An imported mixed spot/process stop keeps its original mixed display color when its link, tint and color stay unchanged, including during stop movement and opacity edits. A changed tint keeps independent process plates and uses the document's print-equivalent color calculation.

Tests cover the gradient draft, keyboard and pointer controls, linked stop and tint preservation, and freeform positions on standard and infinite canvases. Headline scores remain unchanged.
