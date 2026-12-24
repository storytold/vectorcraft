# Swatches in a script's Color Picker

The Color Picker that `app.showColorPicker` opens lists the solid-color swatches of the script's active document, including swatches the script added or changed before the call. It draws them through that document's color profiles, also while the window shows another document. OK on a swatch returns the swatch's own color. In a CMYK document, an RGB swatch is returned as CMYK, separated through that document's profiles.
