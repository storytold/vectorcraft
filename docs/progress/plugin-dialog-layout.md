# Generated plug-in dialog layout (#3314)

2026-12-20. Optional parameter `tab` and `besideNext` presentation keys use the
pinned Craft UI parameter dialog tabs and wrapping pairs in filter, command,
exporter and live-effect dialogs. Shared parameters precede the tabs, and
sections gather members within each tab. Pair validation follows rendered
section order and rejects missing partners and chains. Conditional rows retain
their original partners. Preview, reset and confirmation use all tab values,
and existing hosted automation can set inactive tab fields under the existing
field validation rules. Tab translations use the original title as their key,
including in command dialogs.
The Appearance panel keeps a single list of effect parameters with one field
per row and ungrouped fields before the foldable sections.

The 64 ungrouped parameter limit applies to each original tab including shared
ungrouped rows, and the aggregate 256 parameter and 64 KiB manifest limits
still apply. These presentation keys do not change the WASM ABI. Older hosts ignore the new parameter
presentation keys and use their flat grouped list, subject to their original
limits. Older translation validators reject the optional newer-schema
`translations.tabs` key.

Regression fixtures exercise manifest pair and mixed-layout limits,
translation fallback, and whole-window tab ordering, shared rows, conditional
visibility, language changes, wrapping, command-specific fields and live-effect
preview and confirmation across tabs. They use original synthetic text and
geometry; execution results are recorded with the pull request.
