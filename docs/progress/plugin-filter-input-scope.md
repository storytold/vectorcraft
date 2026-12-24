API 7 filters can declare `activeLayer` or `document` input scope. Pass explicit object IDs to limit a run to specific objects.
Layer and document scopes exclude artwork on locked artboards. Last Filter and its recorded action steps use the current selection.
Switching documents closes the Last Filter dialog and any layer- or document-scoped filter dialog.
Older saved filter steps without target IDs and saved steps with `ids: null` use the current selection. Newly recorded broad runs keep their scope.
Background filters discard results if their targets become ineligible.
