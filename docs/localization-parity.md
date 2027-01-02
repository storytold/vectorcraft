# Localization parity

> **Last reviewed:** 2026-12-23 · **Last updated:** 2026-12-23 · **Change:** minor (tutorials and status-bar formats from #13529, #13536 and #13539; percentages unchanged; previously: Tamil (`ta`) catalog complete under the translation tests, AI-assisted, reviewed by native speakers; the web build fetches Noto Sans Tamil when the interface needs it; previously: number fields and command parameters read Devanagari, Gujarati and other Unicode digits, one digit set per number; previously patch: Arabic (`ar`): preparatory registration and 6-form CLDR plural routing; UI not exposed pending upstream `storytold/craft-i18n` catalog; Hindi catalog draft complete under the translation tests; contributor loanword terminology reviewed; wider proofreading welcome; Brazilian Portuguese: 154 rows for the strings the sibling catalogs translate — smart-filter and print presets, dimension lines, swatches, canvas messages; previously minor: Bosnian (`bs`): complete catalog; previously minor: Vietnamese text: stacked diacritics tested and attach in every form, #4491; previously: Catalan (`ca`) catalog added, complete under the tests)

Per-language status of VectorCraft's interface. How the catalogs work and how to add a language:
[`development.md` › Localisation](development.md#localisation). Part of
[target-app-parity.md](target-app-parity.md).

**How it is measured:** rows with a translation in each `crates/ui-egui/src/i18n/<code>.tsv`, counted on
origin/main `01e165af`, except the rows that give a count date: those were counted on the `main` commit named in the row (the rows dated 2026-10-21 on `main` at `cb0a7d9`).
The percentages (Spanish's, and the historical score below) use the French catalog on `01e165af` as the reference, which was complete when counted: 3,416 interface
strings (menus, command labels, `tl!` literals: panels, dialogs, tooltips, Preferences) plus 604 `@msg` status and
error messages, 4,020 in all. A language's % is its rows over 4,020 (capped at 100% per part); today's catalogs are
larger, so the row counts dated 2026-11-17 give no percentage, and the untranslated report's count for a language
includes the strings it lists under "every language". A missing
translation never fails a test or a build: the interface shows the English text until a translator adds the row.
`cargo xtask ci` prints the untranslated report (`cargo xtask i18n-report` alone), which lists per language the
strings missing from each catalog with the `complete_menus` flag and the messages missing from each language in
the `COMPLETE_MESSAGES` list. Every non-English language marked "full" has the flag, and all of them except
Bosnian are in the list. Discover presents translated tool and command labels where the interface catalog has them. Home, Learn and Discover take the built-in tutorial titles, skill paths and steps from the interface catalog, which has all 50 unique tutorial strings in Spanish (#13529). The docs are English. Other languages keep the English fallback until their catalog rows are translated.

**Native review:** every catalog was written clean-room from the English meaning, most of it by agents
(`bflatastic`), with community contributors adding or correcting (German by `dwetscher`, Japanese and Traditional
Chinese by `imachus`). Georgian and the original Gujarati catalog are recorded as reviewed by native speakers; the contributor approved all 387 later Gujarati additions on 2026-11-14.

> **Gujarati status (2026-11-14, #6613):** 4,673 catalog rows: the original 4,286 remain unchanged; all 387 additions are contributor-reviewed and approved, with 11 wording corrections. Status and error messages: 4,946 `@msg` and 56 `@msgplural` rows (2026-12-02); with 155 menu, label and undo rows added the same day the catalog has 10,890 rows; all machine-assisted, native review pending; `gu` is in `COMPLETE_MESSAGES`. The pinned CI/release fonts include Noto Sans Gujarati as an optional `Gujr` fallback, and since 2026-12-02 the web build fetches it when the interface needs it (`crates/text/web-fonts.txt`, `demand`), so a web build made with `CRAFT_FONTS_DIR` pointing at a craft-fonts checkout that has Noto Sans Gujarati offers Gujarati; a web build without it does not. Scores and estimates unchanged.

## Current catalog inventory (2026-12-22 UTC)

The 32 app-local non-English TSV catalogs on main at `b7b35a61d17` contain the following nonempty translation rows. Comments and blank rows are excluded. Each plural record counts as one row, regardless of how many forms it contains. Total includes other contexts such as ordinary labels and command identifiers. These figures measure catalog size. The untranslated report is required to establish the current missing-string denominator. The historical coverage and native-review measurements below remain as recorded.

| Language code | Total rows | `@msg` | `@msgplural` | `@plural` |
|---|---:|---:|---:|---:|
| `ar` | 12,867 | 5,643 | 56 | 50 |
| `bg` | 9,010 | 2,161 | 56 | 49 |
| `bs` | 8,080 | 1,262 | 51 | 48 |
| `ca` | 9,171 | 2,288 | 56 | 49 |
| `cs` | 10,893 | 4,064 | 56 | 49 |
| `da` | 11,034 | 4,140 | 56 | 49 |
| `de` | 10,558 | 4,064 | 56 | 48 |
| `el` | 9,137 | 2,304 | 56 | 49 |
| `es` | 10,850 | 4,059 | 61 | 49 |
| `fa` | 12,357 | 5,365 | 56 | 49 |
| `fi` | 9,208 | 2,307 | 56 | 49 |
| `fr` | 10,915 | 4,069 | 61 | 48 |
| `gu` | 10,891 | 4,946 | 56 | 18 |
| `he` | 13,578 | 5,828 | 56 | 49 |
| `hi` | 10,627 | 3,692 | 56 | 49 |
| `hu` | 10,900 | 4,064 | 56 | 49 |
| `id` | 9,165 | 2,271 | 56 | 49 |
| `it` | 10,579 | 4,063 | 56 | 48 |
| `ja` | 10,636 | 4,059 | 56 | 48 |
| `ka` | 11,276 | 4,256 | 56 | 49 |
| `ko` | 10,570 | 4,061 | 56 | 48 |
| `nl` | 10,974 | 4,069 | 56 | 49 |
| `pl` | 10,784 | 4,064 | 56 | 49 |
| `pt-br` | 10,993 | 4,067 | 56 | 49 |
| `ru` | 11,303 | 4,269 | 56 | 49 |
| `sv` | 13,595 | 5,743 | 56 | 50 |
| `ta` | 11,075 | 4,075 | 56 | 49 |
| `tr` | 10,909 | 4,067 | 56 | 49 |
| `uk` | 10,576 | 4,061 | 56 | 48 |
| `vi` | 8,826 | 2,300 | 56 | 48 |
| `zh-hans` | 11,136 | 4,058 | 56 | 48 |
| `zh-hant` | 10,948 | 4,057 | 56 | 48 |

The previously cited translation PRs #7116, #7211, #7330, #7378 and #7405 have merged. The missing-message figures in their historical language rows were recorded at different dates and should not be read as a current audit. PR #13441 (translated swatch and keyboard shortcut set names) and contributor PR #6170 (Norwegian Bokmål) are open as of this snapshot and are excluded from the counts above.

Current interface direction follows the language by default, with explicit Left to Right and Right to Left overrides under Preferences › User Interface › Direction. The whole-app regression `direction_follows_the_language_unless_set` checks Arabic, Persian, Hebrew and English, including the common widget layout. The earlier STD-I18N-001 shell-mirroring gap is now partially addressed. Native review and per-surface layout verification remain necessary.

## The thirteen key languages

| Language | Code | UI strings translated | Dialogs / tooltips / messages | Script support | Native review | Status | To `full` (h) |
|---|---|---|---|---|---|---|---|
| English | `en` | source, 100% | all | Latin | — | full | — |
| Simplified Chinese (Mandarin) | `zh-hans` | 9,625 rows, 3,735 of them `@msg` and 51 `@msgplural` (counted 2026-11-17 on `main` at `ee60c51fd9`) | all (the untranslated report lists 237 messages without a row for it) | CJK UI font from craft-fonts (Noto Sans CJK SC first, then BIZ UDPGothic) when the build has it, else a system font; the web fetches Noto Sans CJK SC when the interface needs it, for Traditional Chinese too; IME with marked text at the caret; vertical type partial ([type-parity.md](type-parity.md)) | no | full | — (review) |
| Spanish | `es` | 4,009 / 4,020 (99.7%) | all (3,770 `@msg` and 55 `@msgplural` rows, counted 2026-11-18: the untranslated report lists 269 messages without a Spanish row, 236 in its own section and 33 that all 24 checked languages lack) | Latin | no | full | — (review) |
| Hindi | `hi` | 8,782 rows (2026-11-13): 3,014 `@msg`, 47 `@msgplural`, 41 `@plural`; the untranslated report on main `f793044f83` (2026-11-14) lists 676 missing rows for it: 608 in its own section and 68 that every checked language lacks | menus, dialogs, tooltips and scanned messages; contributor-approved loanword terminology; agent wording pass | UI and document text shape with HarfRust; installed desktop Devanagari fallback, or a `Deva` craft-fonts face; the web fetches Noto Sans Devanagari when the interface needs it | contributor terminology review; 2026-11-13 wording pass on messages and longer labels, and a word-sense pass on short labels, with a glossary-term test; wider proofread welcome | complete catalog, machine-assisted draft | reported missing rows, native review and layout |
| Gujarati | `gu` | 4,673 rows (2026-11-14): original 4,286 unchanged; all 387 additions contributor-reviewed and approved | menus, dialogs, status and error messages (messages machine-assisted, review pending) | installed Gujarati fonts on desktop; optional `Gujr` craft-fonts fallback (Noto Sans Gujarati, in the pinned CI/release fonts); the web fetches Noto Sans Gujarati when the interface needs it | original catalog reviewed by a native speaker; all 387 later additions approved by the contributor, with 11 wording corrections | original rows and the 387 additions contributor-reviewed; the 2026-12-02 messages and labels machine-assisted, native review pending | native review of the messages |
| Tamil | `ta` | 11,106 rows (2026-12-19): 4,081 `@msg`, 56 `@msgplural`, 49 `@plural`; every row the German, French, Spanish and Italian catalogs all have (2026-12-08) | menus, dialogs, tooltips and scanned messages; 5,194 rows from the craft-i18n Tamil catalogs, the rest AI-assisted ([notes](localization-ta.md)) | installed Tamil fonts on desktop; optional `Taml` craft-fonts fallback (Noto Sans Tamil, in the pinned CI/release fonts); the web fetches Noto Sans Tamil when the interface needs it | reviewed in the running app by native speakers (Radhika and Mohan Raj); the 1,275 rows added on 2026-11-22 were reviewed the same day; the 167 rows the European catalogs gained were reviewed by a native speaker on 2026-12-08, and so were the 13 rows main's tests asked for; a native speaker revised the words for Arc, Arch, Bow, Curve, Fold, processor and app on 2026-12-12; the 31 Language Packs rows were reviewed by a native speaker (2026-12-08 and 2026-12-19) | complete catalog, AI-assisted | — |
| Arabic | `ar` | 12,865 rows (counted 2026-12-06 on `main` at `b4eaab3759`): 5,643 `@msg`, 56 `@msgplural` and 50 `@plural` rows with the six CLDR forms; the rows of `storytold/craft-i18n`'s `locales/ar/common.tsv` and `locales/ar/vectorcraft.tsv`, plus the `@msgplural` rows and rows for interface text that catalog does not list yet; in `COMPLETE_MESSAGES` | menus, dialogs, tooltips, status and error messages | labels shape with HarfRust and order each label's text by the Unicode bidirectional algorithm; the root layout follows the language's direction by default, with an explicit Left to Right or Right to Left override (STD-I18N-001); installed desktop Arabic fallback, or the `Arab` craft-fonts face (Noto Sans Arabic); the web fetches Noto Sans Arabic before the first frame, and a web build without it does not offer Arabic; document text: existing bidirectional layout and paragraph direction | no | complete catalog, not reviewed by a native speaker | native review and per-surface right-to-left layout checks |
| French | `fr` | 9,166 rows, 3,436 of them `@msg` and 48 `@msgplural` (counted 2026-11-13): the untranslated report lists 178 missing messages for it | all | Latin | no | full | — (review) |
| Portuguese | `pt-br` | 9,378 rows, 3,563 of them `@msg` and 48 `@msgplural` (counted 2026-11-13): the untranslated report lists 55 missing messages for it, with subsequent merged PRs #7116, #7211, #7330, #7378 and #7405 referenced in the historical record; one/other plurals | all | Latin | contributor is a Brazilian Portuguese speaker; further native review welcome | full | — (review) |
| Indonesian | `id` | 7,553 rows, 1,682 of them `@msg` and 49 `@msgplural` (counted 2026-11-15 on `main` at `df984b2a02`): in `COMPLETE_MESSAGES`, and the untranslated report lists 50 missing menu strings, 35 `tl!` literals, 11 undo labels and 1,929 messages for it, the same sets as for Danish; one plural form | most dialogs and tooltips; status and error messages partial | Latin | no | full | — (review) |
| Japanese | `ja` | 4,004 / 4,020 (99.6%) | partial (3,562 `@msg` and 49 `@msgplural` rows, counted 2026-11-14: the untranslated report lists 98 messages without a Japanese row, 77 of which every complete-message language lacks; merged #7116 and #7211 addressed 35 of them) | CJK UI font as above; Japanese IME; vertical type partial; Japanese crop marks and composition settings | no | full | — (review) |
| German | `de` | 3,952 / 4,020 (98%; menus, literals and messages complete when counted) | all (3,563 `@msg` and 48 `@msgplural` rows, counted 2026-11-13: the untranslated report lists 52 missing messages for it, with subsequent merged PRs #7116, #7211 and #7378 referenced in the historical record) | Latin | contributor-written, not reviewed | full | — (review) |
| Korean | `ko` | 4,870 rows (counted 2026-10-21): menus, `tl!` literals and messages complete when counted; one plural form | all (3,438 `@msg` and 48 `@msgplural` rows, counted 2026-11-13: the untranslated report lists 39 missing messages for it) | Hangul from an installed system font on the desktop (Apple SD Gothic Neo, Malgun Gothic, Noto Sans CJK KR…); the web build fetches NanumGothic from craft-fonts in the background for documents, and earlier when the interface needs it; IME path exists | no (AI-drafted) | full | — (review) |
| Vietnamese | `vi` | 7,654 rows, 1,968 of them `@msg` and 51 `@msgplural` (counted 2026-11-17 on `main` at `ee60c51fd9`); one plural form | dialogs and tooltips all; messages partial (the untranslated report lists 1,974 messages without a Vietnamese row) | Latin with Vietnamese diacritics (stacked marks attach in precomposed, decomposed and keyboard forms, #4491; glyph tests pass) | contributor is a Vietnamese speaker; AI-assisted draft, further native review welcome | full | — (review) |

**Historical 12-language score: ~82%** (equal weights: 100 + 85 + 100 + 0 + 0 + 100 + 100 + 100 + 100 + 98 + 100 + 100, over 12).
**To `full` for the twelve in that score: ~50–85 h** (historical estimate, not re-scored here). Hindi now has
a catalog that the tests count as complete, and UI shaping; its remaining work is the rows the
untranslated report lists for it, native review and layout checking. Arabic has a catalog that the tests count as complete; it still needs native review and per-surface right-to-left layout checks. Each new Latin-script catalog is ~4,000 rows; the existing ones were written in a few agent hours each
plus review. Native-speaker review is human work and isn't in the hours.

## Other shipped languages

| Language | Code | Translated | Status |
|---|---|---|---|
| Traditional Chinese (Taiwan) | `zh-hant` | 9,428 rows, 3,735 of them `@msg` and 51 `@msgplural` (counted 2026-11-17 on `main` at `ee60c51fd9`): the untranslated report lists 237 missing messages for it; menus, `tl!` literals and messages were complete when counted on 2026-10-21 (80% overall) | partial |
| Italian | `it` | 9,415 rows, 3,740 of them `@msg` and 51 `@msgplural` (counted 2026-11-17 on `main` at `ee60c51fd9`): the untranslated report lists 237 missing messages for it | full |
| Dutch | `nl` | 9,848 rows, 3,747 of them `@msg` and 51 `@msgplural` (counted 2026-11-17 on `main` at `ee60c51fd9`): in `COMPLETE_MESSAGES`, and the untranslated report lists 235 missing messages for it; one/other plurals | full |
| Danish | `da` | 9,928 rows, 3,838 of them `@msg` and 51 `@msgplural` (counted 2026-11-17 on `main` at `ee60c51fd9`): in `COMPLETE_MESSAGES`, and the untranslated report lists 118 missing messages for it, 15 of them missing in every language; one/other plurals | full |
| Russian | `ru` | 9,866 rows, 3,742 of them `@msg` and 51 `@msgplural` (counted 2026-11-17 on `main` at `ee60c51fd9`): in `COMPLETE_MESSAGES`; the untranslated report lists 242 messages, 72 menu strings, 34 `tl!` literals and 16 undo labels as missing | full |
| Ukrainian | `uk` | 9,412 rows, 3,738 of them `@msg` and 51 `@msgplural` (counted 2026-11-17 on `main` at `ee60c51fd9`); one/few/many plurals | full |
| Hungarian | `hu` | 9,774 rows, 3,743 of them `@msg` and 51 `@msgplural` (counted 2026-11-17 on `main` at `ee60c51fd9`): the untranslated report lists 236 missing messages for it, and lists 73 menu strings, 38 `tl!` strings, 16 undo labels and 45 swatch names without a row; one plural form | full |
| Polish | `pl` | 9,650 rows, 3,736 of them `@msg` and 51 `@msgplural` (counted 2026-11-17 on `main` at `ee60c51fd9`): the untranslated report lists 242 missing messages for it, and 73 menu strings, 39 `tl!` literals, 16 undo labels and 45 swatch names; one/few/many plurals | full; native review pending |
| Finnish | `fi` | 8,074 rows, 1,975 of them `@msg` and 51 `@msgplural` (counted 2026-11-17 on `main` at `ee60c51fd9`): the untranslated report lists 1,974 missing messages for it; one/other plurals | full; AI-assisted, native proofreading pending |
| Czech | `cs` | 9,761 rows, 3,742 of them `@msg` and 51 `@msgplural` (counted 2026-11-17 on `main` at `ee60c51fd9`): the untranslated report lists 222 missing Czech messages, and 15 messages that no checked language has a row for | catalog complete; render-site gaps reduced; native review pending |
| Bosnian | `bs` | 7,227 rows, 1,205 of them `@msg` and 47 `@msgplural` (counted 2026-11-17 on `main` at `ee60c51fd9`): the untranslated report lists 113 missing menu strings, 66 `tl!` literals and 30 undo labels for it; not in `COMPLETE_MESSAGES`, so the report does not check its messages; one/few/other plurals | full; AI-assisted, native review pending |
| Swedish | `sv` | 13,597 rows, including 5,749 `@msg` and 56 `@msgplural` rows. The catalog incorporates the Swedish VectorCraft translations from craft-i18n, starting with [#748](https://github.com/storytold/craft-i18n/pull/748); one/other plurals | full; native review welcome |
| Bulgarian | `bg` | 8,940 rows, 2,143 of them `@msg` and 56 `@msgplural` (counted 2026-11-25 on `main` at `9d050d2b01`): in `COMPLETE_MESSAGES`, and the untranslated report lists 71 menu strings, 41 `tl!` literals, 13 undo labels, 45 swatch names and 1,933 messages for it; its messages are partial | full; AI-drafted, native review pending |
| Greek | `el` | 8,003 rows, 1,972 of them `@msg` and 51 `@msgplural` (counted 2026-11-17 on `main` at `ee60c51fd9`): the untranslated report lists 1,974 missing messages for it | full; native review welcome |
| Georgian | `ka` | 9,758 rows, 3,740 of them `@msg` and 49 `@msgplural` (counted 2026-11-15): menus, panels, dialogs and plurals (one count-neutral form); the untranslated report lists 1 missing Georgian message; reviewed by a native speaker | full |
| Turkish | `tr` | 9,784 rows, 3,746 of them `@msg` and 51 `@msgplural` (counted 2026-11-17 on `main` at `ee60c51fd9`); 235 messages, 79 menu strings, 39 `tl!` literals, 16 undo labels and the default swatch names still fall back to English | full |
| Catalan | `ca` | 8,036 rows, 1,956 of them `@msg` and 51 `@msgplural` (counted 2026-11-17 on `main` at `ee60c51fd9`): the untranslated report lists 1,990 missing messages for it; one/other plurals; every `ca-*` locale resolves here | full; AI-drafted, native review welcome |
| Persian | `fa` | 12,356 rows, 5,365 of them `@msg` and 56 `@msgplural` (counted 2026-12-06 with this catalog added on top of `main` at `b4eaab3759`): in `COMPLETE_MESSAGES`, and the untranslated report lists 2 missing messages for it besides the strings it lists under "every language"; one/other plurals; every `fa-*` locale resolves here. Noto Sans Arabic from craft-fonts draws it on the desktop and the web; the interface layout stays left to right | full; written from the English meaning, clean-room, native review pending |
| Hebrew | `he` | 13,577 rows, 5,828 of them `@msg`, 56 `@msgplural` and 49 `@plural` (counted 2026-12-12 with this catalog added on top of `main` at `693cbf6958`): the rows of `storytold/craft-i18n`'s `locales/he/common.tsv` and `locales/he/vectorcraft.tsv`, plus the `@msgplural` rows and the RTF message that format cannot hold, and rows for interface text that catalog does not list yet; in `COMPLETE_MESSAGES`; one/two/other plurals; every `he-*` locale resolves here. On the desktop the `Hebr` craft-fonts face (Noto Sans Hebrew) or an installed Hebrew font draws it; the web fetches Noto Sans Hebrew when the interface needs it, and a web build without it does not offer Hebrew; User Interface › Direction on its default (Language) gives the interface Hebrew's right-to-left direction | full; written from the English meaning, clean-room, native review pending |
| Slovak | `sk` | 14,030 rows, including 5,879 `@msg`, 61 `@msgplural` and 51 `@plural` (counted 2026-12-17 with this catalog added on top of `main` at `dbca48e90c`). Slovak uses one/few/other plural forms. `sk` is not in `COMPLETE_MESSAGES`. | AI-assisted, native review pending |
| Norwegian (Bokmål) | `nb` | 6,557 rows, 1,446 of them `@msg`, 9 `@msgplural` and 5 `@plural` (counted 2026-12-22 with this catalog added on top of `main` at `b1dcbfe0b1`): menus, tools, panels and the most common dialogs; not in `COMPLETE_MESSAGES`; one/other plurals | partial: text and messages without a row show in English; further native review welcome |
| Lao | `lo` | 4,361 rows, 644 of them `@msg`, 26 `@msgplural` and 30 `@plural` (counted 2026-12-23 with this catalog added on top of `main` at `df15e4d10c`): menus, tools, panels, the most common dialogs and some of the status and error messages; not in `COMPLETE_MESSAGES`; one plural form. Noto Sans Lao from craft-fonts draws it on the web | partial: text and messages without a row show in English; written and reviewed by a native speaker; the 12 added rows and the later corrections its header names still need that review |

Thirty-four non-English catalogs in all (registry count, 2026-12-23). Illustrator, as its public documentation lists, ships around two dozen
interface languages (including Polish, Dutch, Turkish, the Nordic languages, Hungarian, and Middle East
editions with Arabic and Hebrew); it doesn't ship Hindi, Indonesian or Vietnamese.

## Czech render-site follow-up

The desktop and web file pickers look up filter labels at assignment time; format names and
extensions stay unchanged. Diagnostics retain numeric values and units. New Document's suggested
preset name uses `Preset {number}`. Contributor tooltips use named placeholders and Czech plurals;
handles and chosen names remain unchanged. Gradient descriptions reuse `{kind} Gradient` with a
contextual radial adjective. PDF/Print mark styles use `mark-style`, so `Japanese` displays as
`Japonské` while the language name stays `Japonština`; their Summary uses the same context.

The search placeholder, Home screen, toolbar/panel tooltips and Preferences already use lookups.
No new `tl!("literal")` keys were needed: only `cs.tsv` adds 19 AI-draft rows and revises the gradient
template. Every other complete catalog (`complete_menus`) has the same rows and a `Roman` row for the
other mark style; the untranslated report lists a catalog that lacks one of them.
Native review is still needed, and catalog coverage does not prove that every variable in the UI is
translated.

## Number input

Number fields and command parameters given as text (MCP, the control channel, `addon.units.convert`) read the
decimal digits of Unicode 16 (Devanagari `१२ mm`, Gujarati `૪૫*૨`, Bengali, Arabic-Indic, full-width). Units, arithmetic and the decimal
comma work as they do with ASCII digits. One number mixing digit sets (`1२`) is refused. Both readers take their digits
from craft-i18n (storytold/craft-libs#198 track 5): the dialog fields and parameters VectorCraft reads itself through
`vectorcraft_doc::units` use `craft_i18n::ascii_digits`, and fields on the shared craft number field (the panels, and
dialog rows such as Character Style Options › Tsume) use the shared reader (storytold/craft-libs#4872).

## Not done in any language

The status-bar date and time follow the shared formatting region, in local time on the desktop and in UTC on the web (#13536). #13539 applies regional number formatting to status-bar coordinates, timings, FPS and Undo/Redo counts, preserving document units, precision and readout width samples. Formatting coverage for other display surfaces remains outstanding. Learn and Discover tutorials can be translated and have a Spanish catalog (#13529); the translations into the other languages remain outstanding. The tool and command search labels already use the interface catalog. Full per-surface right-to-left layout verification and Traditional Chinese web font coverage remain open. Track CJK coverage with #2689. Native review requirements remain as recorded for each language.

## Revision history

| Date | Change | Summary |
|---|---|---|
| 2026-12-08 | minor | Tamil (`ta`): 11,075-row catalog (5,194 rows from the craft-i18n Tamil catalogs, the rest AI-assisted), reviewed in the running app by native speakers, with the 167 rows the European catalogs gained and the 13 rows main's tests asked for reviewed by a native speaker on 2026-12-08; Tamil font names in the desktop font list; the web fetches Noto Sans Tamil when the interface needs it; scores and estimates unchanged |
| 2026-12-05 | minor | Number input: number fields and command parameters given as text read Devanagari, Gujarati and other Unicode 16 decimal digits, with units, arithmetic and the decimal comma as for ASCII digits; a number mixing digit sets is refused. `vectorcraft_doc::units` uses `craft_i18n::ascii_digits`, and the shared craft number field reads the same digits after storytold/craft-libs#4872 (storytold/craft-libs#198 track 5); scores and estimates unchanged |
| 2026-12-02 | minor | Gujarati: status and error messages translated (4,926 new `@msg`/`@msgplural` rows, machine-assisted draft, native review pending); `gu` joins `COMPLETE_MESSAGES`. Scores and estimates unchanged. |
| 2026-12-02 | minor | Gujarati (`gu`): Web: Gujarati can be selected as the interface language; the web fetches Noto Sans Gujarati when the interface needs it (`crates/text/web-fonts.txt`, `demand`), as it does Noto Sans Devanagari for Hindi. Status/error messages remain partial. Scores and estimates unchanged. |
| 2026-11-25 | patch | Arabic (`ar`): preparatory registration and 6-form CLDR plural routing; kept unavailable to users pending upstream `storytold/craft-i18n` catalog |
| 2026-11-14 | minor | Gujarati (#6613): contributor proofreading completed for all 387 additions, with 11 wording corrections; 4,673 reviewed catalog rows. Status/error messages remain partial; web selection requires a bundled Gujarati face. Scores and estimates unchanged. |
| 2026-11-12 | minor | Gujarati (`gu`): reviewed by a native speaker; zero/one singular plurals (CLDR); Gujarati craft-fonts faces join the UI fonts; strings added on main since branching translated (4,286 rows) |
| 2026-11-11 | minor | Gujarati (`gu`): 4,235-row machine-assisted interface catalog, one/other plurals, desktop Gujarati font fallback and a glyph-coverage filter; status and error messages not yet translated; native review pending |
| 2026-11-06 | minor | Hindi (`hi`): 7,877-row machine-assisted catalog, zero/one singular plurals, desktop font fallback and optional Devanagari craft-fonts fallback; all 55 translation tests pass; native review and a web font remain; scores and estimates unchanged |
| 2026-10-30 | minor | Bosnian (`bs`, Latin, Ijekavian): complete catalog of 5,841 rows, every `bs-*` locale, one/few/other plurals; AI-assisted, not yet native-reviewed |
| 2026-10-29 | minor | Vietnamese text: letters with two marks (Ể, Ứ, Ự) attach in precomposed, decomposed and keyboard forms, and a font lacking the marks falls back for the whole letter (#4491); scores unchanged |
| 2026-10-28 | minor | Catalan (`ca`): complete catalog under the tests (menus, literals, messages; one/other plurals); every `ca-*` locale resolves here; AI-drafted, native review welcome. Added the Turkish and Indonesian rows the table was missing. Scores and estimates unchanged |
| 2026-10-23 | patch | A missing translation never fails a test or a build; one untranslated report, printed by `cargo xtask ci` and `cargo xtask i18n-report`, lists the missing strings per language; scores unchanged |
| 2026-10-16 | minor | Bulgarian (`bg`, #1909) and Greek (`el`, #2076) catalogs added, complete under the tests; Swedish (#2139) and Finnish (#1994) rows for strings added since; eighteen non-English catalogs |
| 2026-10-16 | minor | Finnish (`fi`) catalog added, complete under the tests (menus, literals, messages; one/other plurals); AI-assisted, native proofreading pending |
| 2026-10-15 | minor | Swedish (`sv`) catalog added, complete under the tests (menus, literals, messages; one/other plurals); every `sv-*` locale resolves to it; AI-drafted, native review welcome; scores and estimates unchanged |
| 2026-10-14 | minor | Brazilian Portuguese (`pt-br`, #1914): catalog completed under the tests (menus, literals, messages); 12-language score 71% → 74%, hours 55–90 → 50–85 |
| 2026-10-13 | minor | The Polish translator confirmed the Polish rows the maintainers had added after the catalog was written (#1614); Tool flyouts are as wide as their longest translated name and shortcut need, so names no longer run into shortcuts in Spanish and other languages (#1650, fixes #1616); scores and estimates unchanged |
| 2026-10-13 | minor | Polish (`pl`, #1498): the row count is corrected to the 4,510 rows in `pl.tsv` (it said 4,492), 654 of them `@msg` rows; AI-drafted, contributor loanword terminology reviewed; wider proofreading welcome; scores and estimates unchanged |
| 2026-10-13 | minor | French: the 423 strings added since the catalog was last complete are translated, and 188 entries are reworded to the feature names French users know (#1511); Hungarian: one message uses the informal address like the rest of the interface (#1474); the entry counts in the tables are the earlier measurements; native review still pending; scores and estimates unchanged |
| 2026-10-12 | minor | Vietnamese (`vi`) catalog added, complete under the tests (menus, literals, messages; one plural form); 12-language score 63% → 71%, hours 60–100 → 55–90 |
| 2026-10-13 | minor | Czech: 128 more strings translated (tool names, PDF and Image Trace presets, pie graph options and others added since the catalog was completed; #1461); the entry count in the table is the 2026-10-11 measurement; native review still pending; scores and estimates unchanged |
)
| 2026-10-12 | minor | Korean (`ko`) catalog added, complete under the tests (menus, literals, messages); 12-language score 54% → 63%, hours 70–110 → 60–100 |
| 2026-10-12 | minor | Polish (`pl`) catalog added, complete under the tests (menus, literals, messages; one/few/many plurals) |
| 2026-10-12 | minor | Hungarian (`hu`) catalog added, complete under the tests |
| 2026-10-12 | minor | Georgian (`ka`) catalog, complete |
| 2026-10-11 | minor | Czech render-site follow-up: file-dialog filters, diagnostics, preset numbering, contributor tooltips/plurals, gradient grammar and contextual printer mark styles; estimates unchanged |
| 2026-10-10 | major | First per-language table, measured from the catalog row counts against the complete French catalog |
