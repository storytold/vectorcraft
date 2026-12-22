# Norwegian Bokmal (nb) interface language - progress

## 2026-12-22

Follow-up to the Swedish-mixed rows fix. This pass:

- restored 51 rows whose translations had been moved onto the wrong
  English keys by the bulk rewrite (mispairing found in review)
- restored `Slett` in four rows that a mechanical `ett` -> `et` replace
  had truncated (`Slet mønster`, `Slet tema`, ...)
- translated 306 rows that were still identical with the Swedish
  catalog, plus the 89 remaining after the first pass (Saved
  Selection/Saved View series, symbol tools, API messages)
- added the four rows the tests ask for: `Toolbar`,
  `{toolbar}, in the {tool} group`, `No menu item` (plain) and the
  `@msg` row `({note}) ({more})`
- terminology per the file header: artboard is `monteringsflate`
  (was `tegneflate`/`Montasjebrett`), preset is `forhåndsvalg`
  (was `forhåndsinnstilling`); fixed `trekpunktperspektiv` and
  `Klikkkoordinatene` typos

Counts after this pass: nb.tsv holds 6457 data rows (1444 `@msg`,
9 `@msgplural`). The interface strings are complete; the status and
error messages are partial, matching `COMPLETE_MESSAGES` in the i18n
tests: `nb` is not listed there.


## 2026-12-22 (second pass)

- 6457 data rows (1444 @msg, 9 @msgplural) after this pass.
