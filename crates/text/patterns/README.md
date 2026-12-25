# Hyphenation patterns

The sixteen `hyph-*.tex` files are unmodified upstream files from
[hyphenation/tex-hyphen](https://github.com/hyphenation/tex-hyphen/tree/5684c0f51c0b81133db2efbe60a408b4155a3ff5/hyph-utf8/tex/generic/hyph-utf8/patterns/tex),
pinned at commit `5684c0f51c0b81133db2efbe60a408b4155a3ff5`.

## French, Spanish, Dutch, Danish and Finnish

| File | Copyright | License |
|---|---|---|
| `hyph-fr.tex` | 1994-2002 Daniel Flipo, Bernard Gaulle, 2016 Arthur Reutenauer | MIT |
| `hyph-es.tex` | 1993, 1997 Javier Bezos, 2001-2019 Javier Bezos, CervanTeX | MIT |
| `hyph-nl.tex` | 1996 Piet Tutelaers | MIT |
| `hyph-da.tex` | 1994 Frank Jensen | MIT (the LPPL option is not selected) |
| `hyph-fi-x-school.tex` | 2020 Teemu Likonen, Arthur Rosendahl | MIT |

The Dutch and Finnish files name the MIT license without its text, which is in
the repository's `NOTICE`.

`src/hyphen/bundled.rs` reads them with craft-proof's pattern reader, the
exception words of `\hyphenation{…}` included, and keeps two letters on each
side of a break. A word with a letter its language does not use stays whole. In
Dutch there is no break before a letter with a diaeresis, because Dutch spelling
drops the diaeresis there (`coördinatie`, `co-ordinatie`) and a break only adds
a hyphen. The Finnish patterns divide syllables as schools teach them and do not
know where the parts of a compound word meet.

The hyph-utf8 files of these languages in the Language menu are not bundled:

| Language | License in the file |
|---|---|
| Catalan, Swedish, Serbian: Latin | LPPL |
| Serbian: Cyrillic | LPPL or GPL, depending on the file |
| Czech | GPL |
| Croatian | LPPL, or a permission notice of its own |
| Norwegian | a permission notice of its own |

None of these licenses is on the
[allowlist](https://github.com/storytold/craft-contrib/blob/main/standards/licences.md).
The same is true of the general Finnish file, `hyph-fi.tex`.

## Indian languages

Hindi, Marathi, Gujarati, Bengali, Punjabi (Gurmukhi), Tamil, Telugu, Kannada,
Malayalam, Odia and Assamese: copyright (C) 2016 Santhosh Thottingal.
VectorCraft uses these under their **MIT** license option; the full copyright
and permission notice is preserved at the top of each file. The alternative
LGPL/GPL licenses are not selected.

Sanskrit, Nepali, Konkani, Maithili, Bhojpuri and Kashmiri, written in
Devanagari, have no pattern file here. They break between orthographic syllables
(aksharas) by craft-proof's rules, which read no pattern file
(`src/hyphen/proof.rs`). The hyph-utf8 Sanskrit file's custom grant is outside
the repository's license allowlist, as is the LPPL license of CTAN's older
`sanhyph` package (#4947). Neither file is bundled. No language silently falls
back to Hindi or English rules; explicit user exceptions remain available.

The matcher (`src/hyphen/indic.rs`) reads only the contents of the TeX `\patterns{…}` block after
removing comments. Odd maximum weights permit breaks and even weights forbid
them (Liang patterns). Paragraph length limits count Unicode scalar values,
as for the existing English implementation. Automatic points and preferences
exceptions are restricted to whole Unicode graphemes and actual shaping
cluster starts. Both composers consume the same points; their existing
Hyphen Limit and Hyphenation Zone behavior applies.

Breaks after viramas are conservatively suppressed, including Tamil pulli
breaks permitted by the upstream patterns and Unicode grapheme segmentation.
This preserves consonant clusters even when the font subdivides them.
