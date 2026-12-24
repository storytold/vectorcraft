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
