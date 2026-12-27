# Snapping presets

View › Snapping › Presets offers four named combinations of the existing View snapping settings.

| Preset | Smart Guides | Snap to Point | Grid | Pixel | Glyph |
|---|---|---|---|---|---|
| Default | On | On | Off | Off | Off |
| Grid | Off | Off | On | Off | Off |
| Pixel | Off | Off | Off | On | Off |
| Glyph | On | Off | Off | Off | On |

When the five switches do not match a preset, the read-only Custom row is checked. Changing an individual switch updates the checked preset. Applying a preset first settles any pending tool edit, as other UI commands do. The preset changes only the five switches and preserves grid visibility, guide visibility, and all other preferences.

The `view.snappingPreset` command applies the named preset or, with no parameters, returns the current combination's name.

On a toolbar made with New Toolbar, a click on the Snapping Preset button opens a list of the presets with the one in use checked. Picking Snapping Preset in the Command Palette opens a dialog with a Preset menu: it starts on the preset in use, and OK applies the one chosen. When the switches match no preset it starts on Custom, which cannot be applied, and OK keeps the dialog open until a preset is chosen.
