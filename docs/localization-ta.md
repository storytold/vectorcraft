# Tamil interface terminology and verification

The `ta` catalog (`crates/ui-egui/src/i18n/ta.tsv`, interface name **தமிழ்**) has 11,493 rows:
4,081 `@msg`, 56 `@msgplural` and 54 `@plural` (2027-01-02). It has every row that the German,
French, Spanish and Italian catalogs all have (2026-12-08), and the rows `main`'s translation
tests ask for. The 167 rows the European catalogs gained were reviewed by a native speaker on
2026-12-08, and so were the 13 rows `main`'s tests asked for. The 31 Language Packs rows were
reviewed by a native speaker (25 on 2026-12-08, 6 on 2026-12-19).

## Provenance

- 5,194 rows reuse this project's Tamil in [craft-i18n](https://github.com/storytold/craft-i18n):
  `locales/ta/vectorcraft.tsv` (4,125 rows) and `locales/ta/common.tsv` (924), written by
  @newsbaba24x7 with AI assistance, plus 145 rows whose
  English the other Tamil Craft catalogs already translate.
- The other 4,285 rows (mostly status and error messages) are AI-assisted translations from
  the plain meaning of the English, clean room, using VectorCraft's source to tell what each
  string means on screen. No other product's localisation or string table was consulted.
- Radhika and Mohan Raj, native speakers, reviewed the catalog in the running app (2026-11-15);
  coverage tests alone do not establish translation quality.
- 1,275 rows were added on 2026-11-22 for the strings main gained: 28 reuse the Tamil this
  catalog or craft-i18n already has for the same English, and 1,247 are AI-assisted translations
  written the same clean-room way. Native review of these rows was completed on 2026-11-22.
- On 2026-12-12 a native speaker chose new words for Arc, Arch, Bow, Curve, Fold, processor,
  app, desktop app and desktop version (87 rows changed), and one `@id` row gives the Fold
  command its own word. The same words are in craft-i18n.
- 200 rows were added on 2027-01-02 for menu labels that still showed in English, with the names of
  the Essentials and Touch workspaces; 26 of them repeat a label without its “…”. They are
  AI-assisted translations written the same clean-room way. Radhika and Mohan Raj reviewed them in a
  list the same day, not in the running app, and chose the words of the 133 older rows that changed
  to match (106 of them for Script). The same rows are in craft-i18n, except that the message about
  reading the Scripts folder keeps the folder's name here.

## Style

- Commands and buttons use the plain imperative (சேமி, திற, நீக்கு); option labels and headings
  are noun phrases; messages addressed to the user are polite Tamil.
- Product and format names, file extensions, keyboard keys, units, digits (0–9), placeholders,
  command ids, parameter names and enum values stay exactly as in English.
- Hint-bar fragments keep the English leading and trailing spaces, since the hint bar assembles
  sentences from separately translated pieces.
- The workspace names Essentials and Touch and the commands that reset a workspace are in Tamil in the
  Window menu and in Manage Workspaces; the application bar shows workspace names in English. The
  other built-in workspace names and the perspective preset names stay in English, as in the other
  catalogs.
- Tamil counts use `one` for 1 and `other` for everything else (craft-i18n's plural rule for `ta`); `@plural`
  and `@msgplural` rows have two forms.

## Terminology

| English | Tamil |
|---|---|
| Artboard / Artboards | கலைப்பலகை / கலைப்பலகைகள் |
| Canvas | வரைபரப்பு |
| Path / Anchor point | பாதை / நங்கூரப் புள்ளி |
| Fill / Stroke | நிரப்பு / தீற்று (கோடு is Line) |
| Gradient | சாய்வு |
| Symbol (reusable art) / symbol (character) | சின்னம் / குறியீடு |
| Layer / Layers | அடுக்கு / அடுக்குகள் |
| Selection | தேர்வு |
| Preview | முன்காட்சி |
| Toolbar / Toolbars | கருவிப்பட்டி / கருவிப்பட்டிகள் |
| Attributes (panel) / Properties | பண்புக்கூறுகள் / பண்புகள் |
| Revolve… / Rotate… | சுழற்றி உருவாக்கு… / சுழற்று… |
| Arc / Arch / Bow | வில்வளைவு / வளைவமைப்பு / வில்வடிவம் |
| Curve / Bend | வளைவுக்கோடு / வளை |
| Fold (command) / Fold (Fold Preview amount) | மடி / மடிப்பு |
| Processor / graphics processor | செயலாக்கி / வரைகலைச் செயலாக்கி |
| App / desktop app / desktop version | செயலி / கணினிச் செயலி / கணினிப் பதிப்பு ("On the desktop" is கணினிப் பதிப்பில்) |
| Leading / Tracking / Kerning | வரியிடைவெளி / எழுத்துவரிசை இடைவெளி / எழுத்திடைவெளி |
| Dash (bullet, length) / dash lengths / dashes | இடைக்கோடு / துண்டு நீளங்கள் / துண்டுகள் |
| Scale | அளவுகோல் (tool, drawing scale), அளவிடு (command), அளவிடல் (messages) |
| Spot colour | புள்ளி நிறம் |
| Mask | முகமூடி |
| Pattern / Patterns | வடிவமாதிரி / வடிவமாதிரிகள் (வடிவம் is Shape); Dash Pattern துண்டு வடிவமாதிரி |
| Trace / Image Trace / Tracing Presets | தடமறி / படத் தடமறிதல் / தடமறிதல் முன்னமைவுகள் |
| Snap / Snapping | பொருத்து / பொருத்துதல் |
| Label / Studio | பெயர்க்குறி / கூடம் |
| Script (code) / Script Console | நிரல்தொடர் / நிரல்தொடர் முனையம் (a writing system is எழுத்துமுறை) |
| Missing link | விடுபட்ட இணைப்பு (a missing font is காணாத எழுத்துரு) |
| Find / Locate / Detect | கண்டுபிடி / இருப்பிடத்தைக் கண்டறி / கண்டறி ("not found" is கிடைக்கவில்லை) |

## Fonts

- Desktop: Tamil falls back to an installed Tamil face, trying Nirmala UI, Tamil Sangam MN,
  Tamil MN, Noto Sans Tamil, Noto Sans Tamil UI, Lohit Tamil and Latha first
  (`crates/text/src/fontdb/names.rs`).
- Builds with craft-fonts (the revision the workflows pin has Noto Sans Tamil, craft-fonts#21)
  hand its `Taml` face to the interface font stack (`ui_fonts()`).
- Web: Noto Sans Tamil is a `demand` face in `crates/text/web-fonts.txt`, like the Devanagari and
  Gujarati faces: the interface font stack fetches it when the interface language or the
  interface's own text needs Tamil, and the app fetches it when type in a document needs it
  ([what needs it](development.md#arabic-fonts-and-the-web-build)).

## Verification

- `strings_the_ui_shows_are_in_every_complete_catalog` and `messages_translate_in_every_complete_language`
  check that the catalog has every string and message the interface shows;
  `embedded_names_are_each_catalogs_language_name_row` checks that it names itself தமிழ்.
- `menu_items_side_by_side_have_different_labels` checks that no two items of one menu
  and no two tools of one toolbar group share a name.
- `bundled_catalogs_are_consistent` checks escapes and placeholders.
- `web_serves_a_face_for_every_offered_language` checks that the web build serves Noto Sans Tamil.
- `tamil_prefers_fonts_made_for_it` checks the desktop Tamil font order.
